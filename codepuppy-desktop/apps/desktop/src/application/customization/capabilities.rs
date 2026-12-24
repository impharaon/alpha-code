//! The capability snapshot of a send (#2000): what the installed packages offer, read from the rows
//! the extensions host last committed. A send takes the snapshot that is there; a change of the
//! ledger, the account, the engine or the settings costs only the part it concerns.

use codepuppy_contracts::entities::{InstallScope, ProjectId};
use codepuppy_contracts::runtime::{ActivationPolicy, AuthorizationState};
use codepuppy_extensions::governance::PackageRuntimeState;
use codepuppy_storage::packages_db::{LedgerComponentKind, PackageKey};

use super::super::extensions_host::PackageView;
use super::*;
use crate::runtime::capability_cache::{
    CapabilityReadError, PackageMetadata, PackageStamp, PackageStanding, ToolMetadata,
};
use crate::runtime::resource_registry::CredentialEpoch;
use crate::runtime::{CapabilitySource, InvalidateReason, SnapshotVersions};

/// The committed rows as the snapshot reads them, for the project of one chat.
struct CommittedRows<'a> {
    view: &'a ExtensionsView,
    project: Option<&'a ProjectId>,
}

impl CommittedRows<'_> {
    fn row(&self, key: &PackageKey) -> Option<&PackageView> {
        self.view.packages.iter().find(|row| &row.package.key == key)
    }
}

/// When the component behind a tool may start: host code when the engine loads its hooks, the rest
/// when the tool is used.
const fn activation_of(kind: LedgerComponentKind) -> ActivationPolicy {
    match kind {
        LedgerComponentKind::HostPlugin | LedgerComponentKind::Hook => ActivationPolicy::OnEvent,
        _ => ActivationPolicy::OnDemand,
    }
}

impl CapabilitySource for CommittedRows<'_> {
    fn committed_packages(&self) -> Result<Vec<PackageStamp>, CapabilityReadError> {
        let stamp = |row: &PackageView| {
            let installed = row.package.installed_package();
            PackageStamp { key: row.package.key.clone(), digest: installed.content, enabled: installed.enabled }
        };
        Ok(self.view.packages.iter().map(stamp).collect())
    }

    fn read_metadata(&self, package: &PackageKey) -> Result<PackageMetadata, CapabilityReadError> {
        let row = self.row(package).ok_or(CapabilityReadError::MetadataUnavailable)?;
        let tools = row.package.components.iter().map(|component| ToolMetadata {
            tool_id: component.entry_id.clone(),
            // The ledger row states neither; the definition of the package does.
            description: None,
            schema_ref: None,
            permissions: Vec::new(),
            activation: activation_of(component.kind),
            enabled: component.enabled,
        });
        Ok(PackageMetadata { version: None, tools: tools.collect() })
    }

    fn standing(&self, package: &PackageKey, _versions: &SnapshotVersions) -> PackageStanding {
        let authorization = match self.row(package).map(|row| row.state) {
            Some(PackageRuntimeState::NeedsAuth | PackageRuntimeState::NeedsConsent) => AuthorizationState::Required,
            Some(PackageRuntimeState::Quarantined(_)) | None => AuthorizationState::Revoked,
            Some(_) => AuthorizationState::NotRequired,
        };
        let in_scope = match &package.scope {
            InstallScope::Global => true,
            InstallScope::Project { project_id } => self.project == Some(project_id),
        };
        PackageStanding { authorization, in_scope }
    }
}

impl ExtensionsScope {
    /// Shows what a look at the host found, unless a later one is shown already. The capability snapshot
    /// forgets exactly the packages that differ from the ones shown before.
    pub(super) fn show(&mut self, look: ExtensionsLook) {
        let ExtensionsLook { number, view } = look;
        if number <= self.seen {
            return;
        }
        self.seen = number;
        let before = std::mem::replace(&mut self.view, view);
        let now = &self.view;
        for row in &now.packages {
            match before.packages.iter().find(|old| old.package.key == row.package.key) {
                Some(old) if old.package != row.package => {
                    self.capabilities.invalidate(&InvalidateReason::PackageDigest(row.package.key.clone()));
                }
                Some(old) if old.state != row.state => {
                    self.capabilities.invalidate(&InvalidateReason::Authorization(row.package.key.clone()));
                }
                Some(_) => {}
                None => self.capabilities.invalidate(&InvalidateReason::PackageDigest(row.package.key.clone())),
            }
        }
        for old in &before.packages {
            if !now.packages.iter().any(|row| row.package.key == old.package.key) {
                self.capabilities.invalidate(&InvalidateReason::PackageDigest(old.package.key.clone()));
            }
        }
        // Read ahead of the first send. The rows are in memory, so this cannot wait for the ledger.
        self.capabilities.warm(&CommittedRows { view: now, project: None }).ok();
    }
}

impl HostCore {
    /// Takes the capability snapshot of a send from `window`'s chat. It never holds up the send: the
    /// engine reads the published runtime snapshot itself.
    pub(in crate::application) fn capabilities_for_send(&mut self, window: WindowId) {
        let lookup = self.kernel.clock.monotonic();
        let account = self.account.service().map(|account| account.snapshot());
        let chat = self.chat_project(window);
        let versions = SnapshotVersions {
            account_epoch: self.account.epoch(),
            credential_epoch: CredentialEpoch(account.map_or(0, |account| account.credential_generation.get())),
            engine_generation: self.server.generation(),
            config_revision: self.settings.shared_snapshot().ui.as_ref().map(|ui| ui.revision.clone()),
            policy_revision: None,
            registration: self.server.registrations(),
            workspace: chat.as_ref().map(|(_, workspace, _)| (workspace.clone(), true)),
        };
        let project = chat.as_ref().map(|(project, ..)| project);
        let rows = CommittedRows { view: &self.extensions.view, project };
        self.extensions.capabilities.snapshot_for_send(&versions, &rows).ok();
        self.kernel.diagnostics.record_permission_context(lookup, self.kernel.clock.monotonic());
    }
}
