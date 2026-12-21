//! Customization Center binding: the extensions ledger (`packages.db`), its startup recovery, the
//! one runtime projection every channel and the engine snapshot read (AC-14), and the host-code
//! supervisor's quarantine.
//!
//! Every ledger change runs as one committed transaction; the runtime snapshot is republished from
//! that commit before the transaction is finished, so a crash between the two is replayed by the
//! next startup's recovery and never leaves the engine reading uncommitted rows.

use std::collections::{BTreeMap, HashMap};

use codepuppy_contracts::entities::{
    CanonicalDirectory, ContentDigest, EngineGeneration, InstallScope, PackageId, ProjectId,
};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_extensions::InstalledPackage;
use codepuppy_extensions::governance::{
    ConnectorHealth, ExtensionRuntimeProjection, LedgerCommit as RowCommit, McpSkillConsentState, PackageRuntimeInputs,
    PackageRuntimeState, ProjectTrustState, project_runtime,
};
use codepuppy_extensions::supervisor::{
    BeginAttempt, CrashReport, HostCodeSupervisor, QuarantineState, SupervisorError, SupervisorEvent, SupervisorPolicy,
};
use codepuppy_storage::packages_db::{
    LedgerComponentKind, LedgerPackage, PackageInstall, PackageKey, ProjectTrustRecord, TrustDecision,
};
use codepuppy_storage::{CommittedTx, ExtensionRuntimeSnapshotStore, LedgerCommit, PackagesDb, PackagesDbError, TxOp};
use feature_customization::{
    CatalogItemCard, ConnectorRowView, ConnectorTransport, CustomizationChannel, ItemRef, QuarantineBannerView,
    QuarantinedEntry, RuntimeStatus, ViewProps,
};

/// Why a Customization Center action did not take effect. Every case leaves the ledger as it was.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CustomizationError {
    #[error("the extensions ledger could not be opened")]
    LedgerUnavailable(PackagesDbError),
    #[error(transparent)]
    Ledger(#[from] PackagesDbError),
    #[error("the runtime snapshot could not be published")]
    SnapshotUnpublished,
    #[error(transparent)]
    Supervisor(#[from] SupervisorError),
}

/// What startup recovery found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LedgerRecovery {
    /// Interrupted transactions rolled back; none of their rows ever became visible.
    pub aborted: usize,
    /// Committed transactions whose runtime snapshot was republished and then finished.
    pub republished: usize,
}

/// The window-local choices of the Customization Center.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CustomizationWindow {
    pub channel: CustomizationChannel,
    pub selected: Option<ItemRef>,
}

/// What the engine adapter reported about one connector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConnectorFacts {
    pub transport: ConnectorTransport,
    pub health: ConnectorHealth,
}

/// Where the extensions ledger of the data root stands.
enum Ledger {
    /// Nobody has installed into this data root yet: no rows, nothing to recover.
    NotCreated,
    Open(Box<PackagesDb>),
    /// The ledger exists but could not be opened or recovered; it is reported, never treated as
    /// empty or recreated over.
    Unavailable(PackagesDbError),
}

/// The extensions ledger of one data root and what gates each package.
pub struct ExtensionsHost {
    ledger: Ledger,
    create: Box<dyn Fn() -> Result<PackagesDb, PackagesDbError>>,
    snapshot: ExtensionRuntimeSnapshotStore,
    supervisor: HostCodeSupervisor,
    /// Content each package's committed row had when the current engine generation loaded it.
    loaded: HashMap<PackageKey, ContentDigest>,
    connectors: BTreeMap<PackageId, ConnectorFacts>,
    /// The committed rows as last read after a recovery or a commit. Pages and projections read
    /// this copy, so drawing a frame never queries the database (R5).
    committed: Committed,
    revision: u64,
    recovery: LedgerRecovery,
}

/// Committed package rows and the trust decisions of their projects.
#[derive(Clone, Debug, Default)]
struct Committed {
    packages: Vec<LedgerPackage>,
    trust: BTreeMap<ProjectId, TrustDecision>,
}

#[derive(serde::Serialize)]
struct SnapshotPackage<'a> {
    id: &'a str,
    scope: &'a str,
    #[serde(rename = "projectId", skip_serializing_if = "Option::is_none")]
    project_id: Option<&'a str>,
    content: ContentDigest,
}

#[derive(serde::Serialize)]
struct RuntimeSnapshotWire<'a> {
    v: u32,
    revision: u64,
    packages: Vec<SnapshotPackage<'a>>,
}

fn content_of(package: &LedgerPackage) -> ContentDigest {
    package.content.unwrap_or_else(|| ContentDigest::new(package.manifest_digest))
}

impl ExtensionsHost {
    /// Opens the ledger's runtime view: interrupted transactions are rolled back and every
    /// committed one republishes the runtime snapshot before it is finished. A ledger that could
    /// not be opened stays reported; nothing pretends it is empty.
    pub fn open(
        ledger: crate::composition::PackagesLedger,
        snapshot: ExtensionRuntimeSnapshotStore,
        generation: EngineGeneration,
        clock: &dyn ClockPort,
    ) -> Self {
        let mut supervisor = HostCodeSupervisor::new(SupervisorPolicy::default());
        supervisor.engine_started(generation, clock);
        let crate::composition::PackagesLedger { existing, create } = ledger;
        let ledger = match existing {
            Ok(Some(db)) => Ledger::Open(Box::new(db)),
            Ok(None) => Ledger::NotCreated,
            Err(error) => Ledger::Unavailable(error),
        };
        let mut host = Self {
            ledger,
            create,
            snapshot,
            supervisor,
            loaded: HashMap::new(),
            connectors: BTreeMap::new(),
            committed: Committed::default(),
            revision: 0,
            recovery: LedgerRecovery::default(),
        };
        host.recover(clock.now_utc(), true);
        host
    }

    /// Reads the committed rows again. A ledger that cannot be read is reported, never shown as
    /// empty.
    fn reload(&mut self) {
        let Ledger::Open(db) = &self.ledger else {
            self.committed = Committed::default();
            return;
        };
        let read = db.installed_packages().and_then(|packages| {
            let mut trust = BTreeMap::new();
            for package in &packages {
                if let InstallScope::Project { project_id } = &package.key.scope
                    && let Some(record) = db.project_trust(project_id)?
                {
                    trust.insert(project_id.clone(), record.decision);
                }
            }
            Ok(Committed { packages, trust })
        });
        match read {
            Ok(committed) => self.committed = committed,
            Err(error) => {
                self.committed = Committed::default();
                self.ledger = Ledger::Unavailable(error);
            }
        }
    }

    /// Rolls back interrupted transactions and republishes-then-finishes committed ones. The
    /// startup pass also republishes the snapshot from the recovered ledger first.
    fn recover(&mut self, now: UtcTimestamp, startup: bool) {
        let report = match &self.ledger {
            Ledger::Open(db) => db.recover_incomplete_transactions(now),
            Ledger::NotCreated | Ledger::Unavailable(_) => return,
        };
        match report {
            Ok(report) => {
                self.recovery.aborted += report.aborted.len();
                self.reload();
                if startup {
                    self.publish(report.proof()).ok();
                }
                for committed in report.pending {
                    if self.publish(committed.proof()).is_ok()
                        && let Ledger::Open(db) = &self.ledger
                        && db.finish(committed, now).is_ok()
                    {
                        self.recovery.republished += 1;
                    }
                }
            }
            Err(error) => self.ledger = Ledger::Unavailable(error),
        }
    }

    pub const fn recovery(&self) -> LedgerRecovery {
        self.recovery
    }

    /// The open ledger, or `None` when this data root has none yet.
    fn existing(&self) -> Result<Option<&PackagesDb>, CustomizationError> {
        match &self.ledger {
            Ledger::Open(db) => Ok(Some(db)),
            Ledger::NotCreated => Ok(None),
            Ledger::Unavailable(error) => Err(CustomizationError::LedgerUnavailable(*error)),
        }
    }

    /// The ledger a change writes to, created (and recovered) on the first change.
    fn db(&mut self, at: UtcTimestamp) -> Result<&PackagesDb, CustomizationError> {
        if matches!(self.ledger, Ledger::NotCreated) {
            self.ledger = match (self.create)() {
                Ok(db) => Ledger::Open(Box::new(db)),
                Err(error) => return Err(CustomizationError::LedgerUnavailable(error)),
            };
            self.recover(at, false);
        }
        match &self.ledger {
            Ledger::Open(db) => Ok(db),
            Ledger::NotCreated => Err(CustomizationError::SnapshotUnpublished),
            Ledger::Unavailable(error) => Err(CustomizationError::LedgerUnavailable(*error)),
        }
    }

    /// Every committed package row, as last read.
    pub fn installed(&self) -> Result<Vec<LedgerPackage>, CustomizationError> {
        self.existing()?;
        Ok(self.committed.packages.clone())
    }

    pub fn is_tombstoned(&self, id: &PackageId) -> Result<bool, CustomizationError> {
        Ok(self.existing()?.map(|db| db.is_tombstoned(id)).transpose()?.unwrap_or(false))
    }

    fn trust_of(&self, package: &LedgerPackage) -> ProjectTrustState {
        let InstallScope::Project { project_id } = &package.key.scope else { return ProjectTrustState::NotRequired };
        match self.committed.trust.get(project_id) {
            Some(TrustDecision::Trusted) => ProjectTrustState::Trusted,
            Some(_) => ProjectTrustState::Denied,
            None => ProjectTrustState::Undecided,
        }
    }

    fn inputs(&self, package: &LedgerPackage) -> PackageRuntimeInputs {
        let has_connector = package.components.iter().any(|component| component.kind == LedgerComponentKind::Mcp);
        let connector = if has_connector {
            self.connectors.get(&package.key.id).map_or(ConnectorHealth::Starting, |facts| facts.health)
        } else {
            ConnectorHealth::NotApplicable
        };
        PackageRuntimeInputs {
            package: InstalledPackage {
                id: package.key.id.clone(),
                scope: package.key.scope.clone(),
                content: content_of(package),
                enabled: package.enabled,
            },
            commit: RowCommit::Committed,
            trust: self.trust_of(package),
            consent: McpSkillConsentState::NotRequired,
            quarantine: self.supervisor.quarantine_state(&package.key.id),
            connector,
            loaded: self.loaded.get(&package.key).copied(),
        }
    }

    /// The one runtime projection every channel and the engine snapshot read.
    pub fn projection(&self) -> ExtensionRuntimeProjection {
        let rows: Vec<PackageRuntimeInputs> =
            self.installed().unwrap_or_default().iter().map(|package| self.inputs(package)).collect();
        project_runtime(&rows)
    }

    /// The effective state of one package, as every reader shows it.
    pub fn state_of(&self, id: &PackageId, scope: &InstallScope) -> Option<PackageRuntimeState> {
        self.projection()
            .packages
            .into_iter()
            .find(|row| &row.package.id == id && &row.package.scope == scope)
            .map(|row| row.state)
    }

    /// Writes the runtime snapshot from committed rows only.
    fn publish(&mut self, proof: &LedgerCommit) -> Result<(), CustomizationError> {
        let projection = self.projection();
        let runtime = projection.runtime_packages();
        let packages = runtime
            .iter()
            .map(|package| {
                let (scope, project_id) = match &package.scope {
                    InstallScope::Global => ("global", None),
                    InstallScope::Project { project_id } => ("project", Some(project_id.as_str())),
                };
                SnapshotPackage { id: package.id.as_str(), scope, project_id, content: package.content }
            })
            .collect();
        let wire = RuntimeSnapshotWire { v: 1, revision: self.revision + 1, packages };
        let bytes = serde_json::to_vec(&wire).map_err(|_| CustomizationError::SnapshotUnpublished)?;
        self.snapshot.publish(proof, &bytes).map_err(|_| CustomizationError::SnapshotUnpublished)?;
        self.revision += 1;
        Ok(())
    }

    /// Republishes from `committed` and finishes it. A publication that fails leaves the
    /// transaction committed: the next startup's recovery republishes it.
    fn settle(&mut self, committed: CommittedTx, at: UtcTimestamp) -> Result<(), CustomizationError> {
        self.reload();
        self.publish(committed.proof())?;
        self.db(at)?.finish(committed, at)?;
        Ok(())
    }

    /// Installs (or updates) one package in a single transaction.
    pub fn install(&mut self, install: &PackageInstall, at: UtcTimestamp) -> Result<(), CustomizationError> {
        let db = self.db(at)?;
        let prepared = db.begin(TxOp::Install, at)?;
        let committed = match db.install_package_tx(&prepared, install, at) {
            Ok(committed) => committed,
            Err(error) => {
                // The prepared entry is rolled back; nothing it would have written is visible.
                db.abort(&prepared, at).ok();
                return Err(error.into());
            }
        };
        self.settle(committed, at)
    }

    pub fn set_enabled(&mut self, key: &PackageKey, enabled: bool, at: UtcTimestamp) -> Result<(), CustomizationError> {
        let committed = self.db(at)?.set_package_enabled_tx(key, enabled, at)?;
        self.settle(committed, at)
    }

    /// Uninstalls a package; a preinstalled one leaves a tombstone so it is never reinstalled
    /// behind the user's back.
    pub fn uninstall(&mut self, key: &PackageKey, at: UtcTimestamp) -> Result<(), CustomizationError> {
        let committed = self.db(at)?.uninstall_package_tx(key, at)?;
        self.settle(committed, at)
    }

    pub fn grant_project_trust(
        &mut self,
        project: ProjectId,
        path: CanonicalDirectory,
        at: UtcTimestamp,
    ) -> Result<(), CustomizationError> {
        let record =
            ProjectTrustRecord { project, path, decision: TrustDecision::Trusted, prompt_version: 1, decided_at: at };
        let committed = self.db(at)?.record_project_trust_tx(&record)?;
        self.settle(committed, at)
    }

    /// Starts one host-code load attempt of a package.
    pub fn begin_host_code(&mut self, attempt: BeginAttempt) -> Result<(), CustomizationError> {
        Ok(self.supervisor.begin_attempt(attempt)?)
    }

    /// A host-code crash the engine adapter observed; repeated crashes quarantine the package.
    pub fn host_code_crashed(&mut self, report: &CrashReport, clock: &dyn ClockPort) -> Vec<SupervisorEvent> {
        self.supervisor.report_crash(report, clock)
    }

    /// Lets a quarantined package load again. The engine reads it from the next snapshot a ledger
    /// commit publishes.
    pub fn reset_quarantine(&mut self, id: &PackageId) -> Result<(), CustomizationError> {
        Ok(self.supervisor.reenable(id)?)
    }

    /// What the current engine generation loaded, by package.
    pub fn engine_loaded(&mut self, loaded: HashMap<PackageKey, ContentDigest>) {
        self.loaded = loaded;
    }

    pub fn report_connector(&mut self, id: PackageId, facts: ConnectorFacts) {
        self.connectors.insert(id, facts);
    }

    /// The Customization Center of `window`, for the project open in its chat.
    pub fn props(&self, window: &CustomizationWindow, project: Option<&ProjectId>) -> ViewProps {
        let installed = self.installed().unwrap_or_default();
        let projection = self.projection();
        let status_of = |package: &LedgerPackage| {
            projection
                .packages
                .iter()
                .find(|row| row.package.id == package.key.id && row.package.scope == package.key.scope)
                .map_or(RuntimeStatus::Disabled, |row| status(row.state))
        };
        let item = |package: &LedgerPackage| ItemRef { id: package.key.id.clone(), scope: package.key.scope.clone() };
        let wanted = |package: &LedgerPackage| {
            let kind = match window.channel {
                CustomizationChannel::Skills => LedgerComponentKind::Skill,
                CustomizationChannel::Agents => LedgerComponentKind::Agent,
                CustomizationChannel::Connectors => LedgerComponentKind::Mcp,
                CustomizationChannel::Packages => return true,
            };
            package.components.iter().any(|component| component.kind == kind)
        };
        let describe = |package: &LedgerPackage| {
            package.components.iter().map(|component| component.name.as_str()).collect::<Vec<_>>().join(" · ")
        };
        let mut props =
            ViewProps { channel: window.channel, selected: window.selected.clone(), ..ViewProps::default() };
        for package in installed.iter().filter(|package| wanted(package)) {
            if window.channel == CustomizationChannel::Connectors {
                let transport =
                    self.connectors.get(&package.key.id).map_or(ConnectorTransport::Stdio, |facts| facts.transport);
                props.connectors.push(ConnectorRowView {
                    item: item(package),
                    name: package.key.id.as_str().to_owned(),
                    description: describe(package),
                    transport,
                    status: status_of(package),
                });
            } else {
                props.installed.push(CatalogItemCard {
                    item: item(package),
                    name: package.key.id.as_str().to_owned(),
                    description: describe(package),
                    status: status_of(package),
                });
            }
        }
        props.quarantine = QuarantineBannerView {
            entries: installed
                .iter()
                .filter(|package| {
                    matches!(self.supervisor.quarantine_state(&package.key.id), QuarantineState::Tripped { .. })
                })
                .map(|package| QuarantinedEntry { item: item(package), name: package.key.id.as_str().to_owned() })
                .collect(),
        };
        props.project_trust = project
            .filter(|project| {
                installed.iter().any(|package| {
                    matches!(&package.key.scope, InstallScope::Project { project_id } if project_id == *project)
                        && self.trust_of(package) == ProjectTrustState::Undecided
                })
            })
            .cloned();
        props
    }
}

const fn status(state: PackageRuntimeState) -> RuntimeStatus {
    match state {
        PackageRuntimeState::Active => RuntimeStatus::Enabled,
        PackageRuntimeState::Disabled => RuntimeStatus::Disabled,
        PackageRuntimeState::NeedsAuth => RuntimeStatus::NeedsAuth,
        PackageRuntimeState::NeedsConsent => RuntimeStatus::NeedsProjectTrust,
        PackageRuntimeState::Quarantined(_) => RuntimeStatus::Quarantined,
        PackageRuntimeState::PendingReload => RuntimeStatus::PendingReload,
    }
}
