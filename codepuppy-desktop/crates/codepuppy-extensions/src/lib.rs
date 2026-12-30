//! Extensions domain: package admission, the packages ledger, MCP governance and the
//! host-code supervisor (writers `package-admission`, `packages-ledger`,
//! `mcp-governance`, `host-code-supervisor`). Design §4.5.
//!
//! * [`decoder`]: the `PluginPackageV2` grammar, rule for rule the kernel's (T08).
//! * [`package_validator`]: what this host requires of a package beside it (T08).
//! * [`admission`]: the ledger row an install may commit, derived from its validated definition.
//! * [`catalog_trust`]: TUF-lite signed catalog verification with anti-rollback.
//! * [`key`]: what an installed package is known by, for the ledger, the engine and whoever reads either.
//! * [`published`]: the list of the installed packages as the engine is given it.
//! * [`definition`], [`catalog`], [`archive`]: what an installer reads of a package, of the
//!   published catalog and of a package's ZIP payload.
//! * [`builtin`]: what the user changed about the abilities the engine brings itself.
//! * [`known`]: what holds of a value while it cannot be read, which is not that there is nothing.
//! * [`kept_catalog`]: the publication that is there without the network.
//! * [`preinstalled`]: the packages an app comes with, and which of them are due.
//! * [`facts`]: what a page tells of a package and its parts.
//! * [`host_names`]: what the parts of a package are called on this computer.
//! * [`giving_way`]: what becomes of such a part once the user gives its name to a connector of their own.
//! * [`provenance`]: where a package came from, what of it does not run here and which others are the same.
//! * [`connection`]: a connector's authorization record, apart from whether an instance runs.
//! * [`sign_in`]: one sign-in with the service of a connector, from the press to its end, and what a window shows of it.
//! * [`connector_accounts`]: what the user asks of their accounts with those services, and what the ledger hears of it.
//! * [`called`]: which connector a step of a chat means that came to nothing, and whether a sign-in helps there.
//! * [`in_use`]: what is on of the connectors, and whether what was begun of one is about that still.
//! * [`connector_failure`]: what the engine says a connector failed at.
//! * [`connector_tools`]: what a page says of a tool of a connector.
//! * [`connector_verdict`]: what a connector that was tested says of itself.
//! * [`conversion`]: an external file made a package, and what must hold of any converted one (T08).
//! * [`own_connector`]: a connector the user types themselves, as a package of their own.
//! * [`own_plugin`]: a plugin the assistant makes for the user in a chat, as a package of their own.
//! * [`declared`]: what only whoever installs a connector can say that it needs.
//! * [`to_install`]: what is about to be installed, and its place among what is there.
//! * [`foreign`]: reading and translating existing Claude Code and Codex setups (MCP servers,
//!   agents, commands) with immediate secret separation (U-37).
//! * [`foreign_import`]: pure naming, fingerprinting, idempotency, batch-failure and retry rules
//!   for foreign-setup takeover imports (U-37).
//! * [`settings`]: what a package lets the user set, and what of the typed fits it.
//! * [`receiver`]: who gets a key the user typed.
//! * [`process`]: what a connector is started as on this computer.
//! * [`container`]: a connector that is a container image, as Docker is asked for it.
//! * [`local_app`]: what a connector that works in an application of this computer finds of it.
//! * [`mirrors`]: where connectors download their packages from while the application speaks Chinese.
//! * [`project_extensions`]: what a project brings along that waits for the user, and when they are asked.
//! * [`project_plugin`]: a plugin of a project as the package the ledger has of it.
//! * [`reach`]: which services a connector that is on opens the way to.
//! * [`recovery`]: pure rules for settling interrupted ledger transactions and unfinished loads.
//! * [`secrets`]: custody state of sealed package credentials (I-44).
//! * [`asked`]: what keys are for that the key store was asked to seal, and whether that is there still.
//! * [`host_code`]: the source a host-code consent is bound to and the runtime tree it loads from.
//! * [`sources`]: extensions from outside the catalogue, by an address, a folder or the list of a marketplace.
//! * [`skill_consent`]: the user's consent to the exact content of a connector's skill.
//! * [`supervisor`]: host-code crash quarantine and the sleep/wake grace window.
//! * [`governance`]: what becomes of an install that is asked for.
//! * [`assistant`]: what the assistant finds in the catalog, and what an install of it brings along.
//! * [`chat_install`]: the installs the assistant asks for, what the user agreed to and what became of them.
//! * [`install_desk`]: the installs that wait for the user or are on their way, one of each at a time.
//! * [`wants`]: what an installed package wants of the user, and whether it has it.
//! * [`standing`]: whether an installed package is on, allowed and works (AC-14).
//! * [`heard`]: what the engines said of its parts, and which of them they do not run.
//! * [`change`]: what a change of the installed packages asks of the engines that run.
//! * [`language_service`]: what the engines say of the language services packages bring along.
//! * [`call_log`]: the calls of a package's connectors, as far back as its page shows them.
//! * [`presses`]: what a window waits for, and where its page says so.
//! * [`rounds`]: when what runs is looked at again without anybody pressing for it.
//! * [`start`]: the start of a connector on this computer: how far it is, what it stopped at and what helps then.
//! * [`written`]: the connectors the user wrote into the configuration themselves, and what engines say of them.
//!
//! [`apply_command`] is the only way a [`Command`] changes the installed packages: it checks the
//! command against the [`Snapshot`], commits through [`Ports`] and shows what was committed.
#![forbid(unsafe_code)]

pub mod admission;
pub mod archive;
pub mod asked;
pub mod assistant;
pub mod builtin;
pub mod call_log;
pub mod called;
pub mod catalog;
pub mod catalog_files;
pub mod catalog_shelf;
pub mod catalog_trust;
pub mod change;
pub mod chat_install;
pub mod connection;
pub mod connector_accounts;
pub mod connector_failure;
pub mod connector_tools;
pub mod connector_verdict;
pub mod container;
pub mod conversion;
pub mod declared;
pub mod decoder;
pub mod definition;
pub mod encoding;
pub mod facts;
pub mod foreign;
pub mod foreign_import;
pub mod giving_way;
pub mod governance;
pub mod heard;
pub mod host_code;
pub mod host_names;
pub mod in_use;
pub mod install_desk;
pub mod kept_catalog;
pub mod key;
pub mod known;
pub mod language_service;
pub mod local_app;
pub mod mirrors;
pub mod own_connector;
pub mod own_plugin;
pub mod package_validator;
pub mod preinstalled;
pub mod presses;
pub mod process;
pub mod programs;
pub mod project_extensions;
pub mod project_plugin;
pub mod provenance;
pub mod published;
pub mod reach;
pub mod receiver;
pub mod recovery;
pub mod rounds;
pub mod secrets;
pub mod settings;
mod sha256;
pub mod sign_in;
pub mod skill_consent;
pub mod sources;
pub mod standing;
pub mod start;
pub mod supervisor;
pub mod to_install;
pub mod wants;
pub mod written;

use codepuppy_contracts::entities::{ContentDigest, HostCodeAttemptId, InstallScope, PackageId};
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, Sha256Digest};
use codepuppy_contracts::storage::StorageFailure;

use crate::catalog_shelf::CatalogShelf;

/// One installed package as recorded in the ledger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledPackage {
    pub id: PackageId,
    pub scope: InstallScope,
    pub content: ContentDigest,
    /// Digests of its files, by which the catalog may take it back.
    pub files: Vec<Sha256Digest>,
    pub enabled: bool,
}

/// Immutable view published to windows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub installed: Vec<InstalledPackage>,
}

impl Snapshot {
    /// The package that is switched `on` or off, or a part of it. One that `catalog` took back is not put to work
    /// again: it goes on where it is on, and can always be switched off.
    fn switched(
        &mut self,
        id: &PackageId,
        scope: &InstallScope,
        on: bool,
        catalog: &CatalogShelf,
    ) -> Result<&mut InstalledPackage, DomainError> {
        let mut installed = self.installed.iter_mut();
        let package = installed.find(|package| package.id == *id && package.scope == *scope);
        let package = package.ok_or(DomainError::NotInstalled)?;
        if on && catalog.denies(&package.id, &package.content, &package.files) {
            return Err(DomainError::Withdrawn);
        }
        Ok(package)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    SetEnabled {
        id: PackageId,
        scope: InstallScope,
        enabled: bool,
    },
    /// Switches one component of a package, by its id in the definition. One that goes on takes its package
    /// with it.
    SetComponentEnabled {
        id: PackageId,
        scope: InstallScope,
        entry: String,
        enabled: bool,
    },
    HostCodeSettled {
        attempt: HostCodeAttemptId,
        crashed: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error("the package is not installed in this scope")]
    NotInstalled,
    #[error("the catalog took the package back")]
    Withdrawn,
    /// The ledger refused the transaction; nothing was written.
    #[error("the ledger transaction failed")]
    Ledger(StorageFailure),
    /// The transaction may or may not have been written. The ledger is read back to find out; the
    /// change is never sent again blindly.
    #[error("the ledger transaction is not confirmed")]
    LedgerUnconfirmed { correlation_id: String, cause: AmbiguousCause },
    /// Host-code attempts are recorded by [`supervisor::HostCodeSupervisor`], not in the ledger's
    /// installed rows.
    #[error("host-code attempts are settled by the host-code supervisor")]
    HostCodeSupervised,
}

impl From<MutationFailure<StorageFailure>> for DomainError {
    fn from(value: MutationFailure<StorageFailure>) -> Self {
        match value {
            MutationFailure::Definite { error } => Self::Ledger(error),
            MutationFailure::Ambiguous { correlation_id, cause } => Self::LedgerUnconfirmed { correlation_id, cause },
        }
    }
}

/// Ledger transactions.
pub trait Ports: Send + Sync {
    fn commit_enabled(
        &self,
        id: &PackageId,
        scope: &InstallScope,
        enabled: bool,
    ) -> Result<(), MutationFailure<StorageFailure>>;

    /// Switches the component `entry` of an installed package, and the package as `package_enabled` says.
    fn commit_component_enabled(
        &self,
        id: &PackageId,
        scope: &InstallScope,
        entry: &str,
        enabled: bool,
        package_enabled: bool,
    ) -> Result<(), MutationFailure<StorageFailure>>;
}

/// Carries out `command` on the installed packages of `snapshot`.
///
/// A package that is not installed in the named scope is refused before the ledger is asked, and so is
/// one that is switched on although `catalog` took it back. The snapshot changes only once the ledger
/// confirmed the commit, so after a refused or unconfirmed one it still shows the last confirmed state.
pub fn apply_command(
    snapshot: &mut Snapshot,
    command: Command,
    catalog: &CatalogShelf,
    ports: &dyn Ports,
) -> Result<(), DomainError> {
    match command {
        Command::SetEnabled { id, scope, enabled } => {
            let package = snapshot.switched(&id, &scope, enabled, catalog)?;
            ports.commit_enabled(&id, &scope, enabled)?;
            package.enabled = enabled;
            Ok(())
        }
        Command::SetComponentEnabled { id, scope, entry, enabled } => {
            let package = snapshot.switched(&id, &scope, enabled, catalog)?;
            // A part that is switched on switches its package on.
            let package_enabled = package.enabled || enabled;
            ports.commit_component_enabled(&id, &scope, &entry, enabled, package_enabled)?;
            package.enabled = package_enabled;
            Ok(())
        }
        Command::HostCodeSettled { .. } => Err(DomainError::HostCodeSupervised),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    pub(crate) mod corpus;

    use std::sync::Mutex;

    use codepuppy_contracts::entities::ProjectId;

    use super::*;

    /// A ledger that records every commit it is asked for and answers `result`.
    pub(crate) struct Ledger {
        result: Result<(), MutationFailure<StorageFailure>>,
        commits: Mutex<Vec<(PackageId, InstallScope, bool)>>,
    }

    impl Ledger {
        pub(crate) fn answering(result: Result<(), MutationFailure<StorageFailure>>) -> Self {
            Self { result, commits: Mutex::new(Vec::new()) }
        }

        pub(crate) fn commits(&self) -> Vec<(PackageId, InstallScope, bool)> {
            self.commits.lock().unwrap().clone()
        }
    }

    impl Ports for Ledger {
        fn commit_enabled(
            &self,
            id: &PackageId,
            scope: &InstallScope,
            enabled: bool,
        ) -> Result<(), MutationFailure<StorageFailure>> {
            self.commits.lock().unwrap().push((id.clone(), scope.clone(), enabled));
            self.result.clone()
        }

        fn commit_component_enabled(
            &self,
            id: &PackageId,
            scope: &InstallScope,
            entry: &str,
            _: bool,
            package_enabled: bool,
        ) -> Result<(), MutationFailure<StorageFailure>> {
            assert_eq!(entry, "skill:slides");
            self.commit_enabled(id, scope, package_enabled)
        }
    }

    fn id(name: &str) -> PackageId {
        PackageId::new(name).unwrap()
    }

    fn project(name: &str) -> InstallScope {
        InstallScope::Project { project_id: ProjectId::new(name).unwrap() }
    }

    /// `codepuppy:office` switched on both globally and in one project.
    fn installed() -> Snapshot {
        let package = |scope| InstalledPackage {
            id: id("codepuppy:office"),
            scope,
            content: ContentDigest::new(Sha256Digest::from_bytes([7; 32])),
            files: Vec::new(),
            enabled: true,
        };
        Snapshot { installed: vec![package(InstallScope::Global), package(project("prj_1"))] }
    }

    fn set_enabled(name: &str, scope: InstallScope, enabled: bool) -> Command {
        Command::SetEnabled { id: id(name), scope, enabled }
    }

    /// Carries out `command` on a computer that never had a catalog: that takes nothing back.
    fn apply_command(snapshot: &mut Snapshot, command: Command, ledger: &Ledger) -> Result<(), DomainError> {
        super::apply_command(snapshot, command, &CatalogShelf::default(), ledger)
    }

    #[test]
    fn snapshot_starts_empty() {
        assert!(Snapshot::default().installed.is_empty());
    }

    #[test]
    fn a_confirmed_commit_switches_only_the_package_of_the_named_scope() {
        let ledger = Ledger::answering(Ok(()));
        let mut snapshot = installed();
        let command = set_enabled("codepuppy:office", project("prj_1"), false);
        assert_eq!(apply_command(&mut snapshot, command, &ledger), Ok(()));
        assert_eq!(ledger.commits(), [(id("codepuppy:office"), project("prj_1"), false)]);
        let mut expected = installed();
        expected.installed[1].enabled = false;
        assert_eq!(snapshot, expected, "the global install of the same package stays on");
    }

    #[test]
    fn a_component_is_switched_in_the_ledger_with_what_becomes_of_its_package() {
        let ledger = Ledger::answering(Ok(()));
        let mut snapshot = installed();
        let scope = project("prj_1");
        let switch = |enabled| {
            let (scope, entry) = (scope.clone(), String::from("skill:slides"));
            Command::SetComponentEnabled { id: id("codepuppy:office"), scope, entry, enabled }
        };
        for (package, part, becomes) in [(true, false, true), (false, false, false), (false, true, true)] {
            snapshot.installed[1].enabled = package;
            assert_eq!(apply_command(&mut snapshot, switch(part), &ledger), Ok(()));
            let told = ledger.commits().pop();
            assert_eq!(told, Some((id("codepuppy:office"), project("prj_1"), becomes)), "{package} {part}");
            assert_eq!(snapshot.installed[1].enabled, becomes, "one that goes on takes its package with it");
        }
        assert_eq!(snapshot, installed());
    }

    #[test]
    fn a_package_not_installed_in_the_scope_never_reaches_the_ledger() {
        for command in [
            Command::SetComponentEnabled {
                id: id("codepuppy:unknown"),
                scope: InstallScope::Global,
                entry: String::from("skill:slides"),
                enabled: false,
            },
            set_enabled("codepuppy:unknown", InstallScope::Global, false),
            set_enabled("codepuppy:office", project("prj_2"), false),
        ] {
            let ledger = Ledger::answering(Ok(()));
            let mut snapshot = installed();
            assert_eq!(apply_command(&mut snapshot, command, &ledger), Err(DomainError::NotInstalled));
            assert!(ledger.commits().is_empty());
            assert_eq!(snapshot, installed());
        }
    }

    #[test]
    fn a_failed_or_unconfirmed_commit_keeps_its_cause_and_the_last_confirmed_snapshot() {
        let unconfirmed = MutationFailure::Ambiguous {
            correlation_id: String::from("tx-9"),
            cause: AmbiguousCause::DurabilityUnconfirmed,
        };
        for (failure, error) in [
            (MutationFailure::definite(StorageFailure::StorageFull), DomainError::Ledger(StorageFailure::StorageFull)),
            (
                unconfirmed,
                DomainError::LedgerUnconfirmed {
                    correlation_id: String::from("tx-9"),
                    cause: AmbiguousCause::DurabilityUnconfirmed,
                },
            ),
        ] {
            let ledger = Ledger::answering(Err(failure));
            let mut snapshot = installed();
            let command = set_enabled("codepuppy:office", InstallScope::Global, false);
            assert_eq!(apply_command(&mut snapshot, command, &ledger), Err(error));
            assert_eq!(ledger.commits().len(), 1, "asked once, never sent again");
            assert_eq!(snapshot, installed());
        }
    }

    #[test]
    fn a_host_code_settlement_is_refused_by_name_instead_of_being_dropped() {
        let ledger = Ledger::answering(Ok(()));
        let mut snapshot = installed();
        let command = Command::HostCodeSettled { attempt: HostCodeAttemptId::new("attempt-1").unwrap(), crashed: true };
        assert_eq!(apply_command(&mut snapshot, command, &ledger), Err(DomainError::HostCodeSupervised));
        assert!(ledger.commits().is_empty());
        assert_eq!(snapshot, installed());
    }
}
