//! Customization Center binding: the extensions ledger (`packages.db`), its startup recovery, the
//! one runtime projection every channel reads, the engine's `ExtensionRuntimeSnapshotV1` (AC-14),
//! and the host-code supervisor's quarantine.
//!
//! - An install is admitted before the ledger is touched: the extensions domain runs its definition
//!   through the `PluginPackageV2` validator and derives the ledger row (digest, components,
//!   grants) from the validated definition rather than taking it from the caller. This binding
//!   only carries the ledger's types to it and back.
//! - Every ledger change runs as one committed transaction; the runtime snapshot is derived from the
//!   committed rows by the ledger and published before the transaction is finished, so a crash
//!   between the two is replayed by the next startup's recovery and never leaves the engine reading
//!   uncommitted rows. A ledger that cannot be read publishes nothing: the last good snapshot and
//!   the last rows read stay.
//! - A quarantine is a ledger change too: it survives a restart and keeps the package's host code
//!   out of the snapshot until the user lets it back in.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use codepuppy_contracts::entities::{
    CanonicalDirectory, ContentDigest, EngineGeneration, EnginePurpose, HostCodeAttemptId, InstallScope, PackageId,
    ProjectId,
};
use codepuppy_contracts::layout::{DataRoot, DataRootLayout, EngineStorageRoots, LayoutKey};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_extensions::InstalledPackage;
pub use codepuppy_extensions::admission::InstallRefusal;
use codepuppy_extensions::admission::{
    self, ClaimedComponent, ClaimedGrant, ClaimedMaterialization, HOST_CODE_CAPABILITY, LedgerEntryKind,
    PackageAdmissionInput,
};
use codepuppy_extensions::governance::{
    ConnectorHealth, ExtensionRuntimeProjection, LedgerCommit as RowCommit, McpSkillConsentState, PackageRuntimeInputs,
    PackageRuntimeState, ProjectTrustState, project_runtime,
};
use codepuppy_extensions::supervisor::{
    BeginAttempt, CrashReport, HostCodeSupervisor, QuarantineState, SupervisorError, SupervisorEvent, SupervisorPolicy,
    TripReason,
};
use codepuppy_storage::packages_db::{
    ComponentRecord, GrantRecord, HostCodeQuarantine, HostCodeTripReason, LedgerComponentKind, LedgerPackage,
    Materialization, PackageInstall, PackageKey, ProjectTrustRecord, TrustDecision,
};
use codepuppy_storage::{
    CommittedTx, EngineStorageInput, ExtensionRuntimeSnapshotStore, ExtensionRuntimeSnapshotV1, LedgerCommit,
    PackagesDb, PackagesDbError, RuntimeScope, RuntimeSnapshotInputs, TxOp, relative_path, resolve_data_layout,
    resolve_engine_storage_paths,
};
use feature_customization::{
    CatalogItemCard, ConnectorRowView, ConnectorTransport, CustomizationChannel, ItemRef, QuarantineBannerView,
    QuarantinedEntry, RuntimeStatus, ViewProps,
};

/// Version of the project trust prompt this host asks; older answers are not carried.
const TRUST_PROMPT_VERSION: u32 = 1;

/// Why a Customization Center action did not take effect. Every case leaves the ledger as it was.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CustomizationError {
    #[error("the extensions ledger could not be opened")]
    LedgerUnavailable(PackagesDbError),
    #[error(transparent)]
    Ledger(#[from] PackagesDbError),
    #[error("the runtime snapshot could not be published")]
    SnapshotUnpublished,
    #[error("the package was refused before the ledger was touched")]
    Refused(InstallRefusal),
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
    /// The ledger exists but could not be opened, recovered or first read; it is reported, never
    /// treated as empty or recreated over.
    Unavailable(PackagesDbError),
}

/// The extensions ledger of one data root and what gates each package.
pub struct ExtensionsHost {
    ledger: Ledger,
    create: Box<dyn Fn() -> Result<PackagesDb, PackagesDbError>>,
    snapshot: ExtensionRuntimeSnapshotStore,
    /// The engine data home the snapshot names as every package's plugin data root; `None` when the
    /// snapshot store lies outside a data root layout, and then nothing is published.
    plugin_data: Option<PathBuf>,
    supervisor: HostCodeSupervisor,
    /// Quarantines the supervisor tripped that the ledger has not recorded yet; retried before the
    /// next change so a crashing package never stays live in the snapshot by accident.
    unsaved: Vec<HostCodeQuarantine>,
    /// The latest time this host was told, for changes asked for without one.
    last_seen: UtcTimestamp,
    /// Content each package's committed row had when the current engine generation loaded it.
    loaded: HashMap<PackageKey, ContentDigest>,
    connectors: BTreeMap<PackageId, ConnectorFacts>,
    /// The committed rows and their runtime snapshot as last read after a recovery or a commit.
    /// Pages and projections read this copy, so drawing a frame never queries the database (R5).
    committed: Committed,
    recovery: LedgerRecovery,
}

/// Committed package rows, the trust decisions of their projects and the runtime snapshot the
/// ledger derives from them.
#[derive(Clone, Debug, Default)]
struct Committed {
    packages: Vec<LedgerPackage>,
    trust: BTreeMap<ProjectId, TrustDecision>,
    /// Packages whose host code the user granted for their installed definition.
    host_code_granted: HashSet<PackageKey>,
    snapshot: Option<ExtensionRuntimeSnapshotV1>,
}

fn content_of(package: &LedgerPackage) -> ContentDigest {
    package.content.unwrap_or_else(|| ContentDigest::new(package.manifest_digest))
}

/// The engine data home of the data root `snapshot` belongs to, in the storage the desktop
/// composes (isolated under the data root).
fn engine_data_home(snapshot: &ExtensionRuntimeSnapshotStore) -> Option<PathBuf> {
    let relative = Path::new(relative_path(LayoutKey::RuntimeSnapshot));
    let path = snapshot.path();
    if !path.ends_with(relative) {
        return None;
    }
    let root = path.ancestors().nth(relative.components().count())?;
    let layout = DataRootLayout { channel: crate::BUILD_CHANNEL, root: DataRoot::new(root.to_path_buf()).ok()? };
    let layout = resolve_data_layout(&layout).ok()?;
    let input = EngineStorageInput {
        layout: &layout,
        purpose: EnginePurpose::Interactive,
        roots: &EngineStorageRoots::IsolatedUnderDataRoot,
        database_override: None,
    };
    resolve_engine_storage_paths(&input).ok().map(|paths| paths.data_home)
}

/// The ledger's name for a supervisor trip.
const fn ledger_reason(reason: TripReason) -> HostCodeTripReason {
    match reason {
        TripReason::ImportCrash => HostCodeTripReason::LoadFailed,
        TripReason::HandshakeTimeout => HostCodeTripReason::StartupStall,
        TripReason::HeartbeatStall => HostCodeTripReason::HeartbeatLost,
        TripReason::UncaughtException | TripReason::SidecarUnexpectedExit | TripReason::RepeatedCrashThreshold => {
            HostCodeTripReason::EngineExit
        }
    }
}

/// The supervisor's name for a trip the ledger recorded.
const fn supervisor_reason(reason: HostCodeTripReason) -> TripReason {
    match reason {
        HostCodeTripReason::LoadFailed | HostCodeTripReason::IncompleteStart | HostCodeTripReason::ReservedId => {
            TripReason::ImportCrash
        }
        HostCodeTripReason::StartupStall => TripReason::HandshakeTimeout,
        HostCodeTripReason::HeartbeatLost => TripReason::HeartbeatStall,
        HostCodeTripReason::EngineExit => TripReason::SidecarUnexpectedExit,
    }
}

impl ExtensionsHost {
    /// Opens the ledger's runtime view: interrupted transactions are rolled back, quarantines the
    /// ledger recorded are restored, and every committed transaction republishes the runtime
    /// snapshot before it is finished. A ledger that could not be opened stays reported; nothing
    /// pretends it is empty.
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
        let plugin_data = engine_data_home(&snapshot);
        let now = clock.now_utc();
        let mut host = Self {
            ledger,
            create,
            snapshot,
            plugin_data,
            supervisor,
            unsaved: Vec::new(),
            last_seen: now,
            loaded: HashMap::new(),
            connectors: BTreeMap::new(),
            committed: Committed::default(),
            recovery: LedgerRecovery::default(),
        };
        host.recover(now, true);
        host
    }

    fn observe(&mut self, at: UtcTimestamp) {
        if at > self.last_seen {
            self.last_seen = at;
        }
    }

    /// Reads the committed rows and the runtime snapshot they derive.
    fn read_committed(&self, db: &PackagesDb) -> Result<Committed, PackagesDbError> {
        let packages = db.installed_packages()?;
        let mut trust = BTreeMap::new();
        for package in &packages {
            if let InstallScope::Project { project_id } = &package.key.scope
                && let Some(record) = db.project_trust(project_id)?
            {
                trust.insert(project_id.clone(), record.decision);
            }
        }
        // A store outside any data root layout has no engine data home to name.
        let plugin_data = self.plugin_data.as_deref().ok_or(PackagesDbError::InvalidInput)?;
        let unavailable = HashSet::new();
        let snapshot = db.runtime_snapshot(&RuntimeSnapshotInputs {
            plugin_data,
            // Only per-platform trees depend on the host, and admission refuses them.
            platform: None,
            trust_prompt_version: TRUST_PROMPT_VERSION,
            unavailable_entries: &unavailable,
        })?;
        let mut host_code_granted = HashSet::new();
        for package in
            snapshot.packages.iter().filter(|package| package.grants.iter().any(|grant| grant == HOST_CODE_CAPABILITY))
        {
            let id = PackageId::new(package.package_id.clone()).map_err(|_| PackagesDbError::Integrity)?;
            let scope = match &package.scope {
                RuntimeScope::Global => InstallScope::Global,
                RuntimeScope::Project { scope_key, .. } => InstallScope::Project {
                    project_id: ProjectId::new(scope_key.clone()).map_err(|_| PackagesDbError::Integrity)?,
                },
            };
            host_code_granted.insert(PackageKey { id, scope });
        }
        Ok(Committed { packages, trust, host_code_granted, snapshot: Some(snapshot) })
    }

    /// Reads the committed rows again. A ledger that cannot be read is reported and the rows read
    /// before stay: a read failure is never shown, or published, as an empty ledger.
    fn reload(&mut self) -> Result<(), CustomizationError> {
        let Ledger::Open(db) = &self.ledger else { return Ok(()) };
        self.committed = self.read_committed(db)?;
        Ok(())
    }

    /// Rolls back interrupted transactions and republishes-then-finishes committed ones. The
    /// startup pass also restores recorded quarantines and republishes the snapshot from the
    /// recovered ledger first.
    fn recover(&mut self, now: UtcTimestamp, startup: bool) {
        let report = match &self.ledger {
            Ledger::Open(db) => db.recover_incomplete_transactions(now),
            Ledger::NotCreated | Ledger::Unavailable(_) => return,
        };
        let report = match report {
            Ok(report) => report,
            Err(error) => {
                self.ledger = Ledger::Unavailable(error);
                return;
            }
        };
        self.recovery.aborted += report.aborted.len();
        let first_read = match &self.ledger {
            Ledger::Open(db) => self.read_committed(db).and_then(|committed| {
                let quarantined = if startup { db.load_quarantined_packages()? } else { Vec::new() };
                Ok((committed, quarantined))
            }),
            Ledger::NotCreated | Ledger::Unavailable(_) => return,
        };
        let (committed, quarantined) = match first_read {
            Ok(read) => read,
            Err(error) => {
                // Nothing was read before to keep: the ledger is reported, never shown as empty.
                self.ledger = Ledger::Unavailable(error);
                return;
            }
        };
        self.committed = committed;
        if startup {
            let restored = quarantined.into_iter().map(|quarantined| {
                let state = QuarantineState::Tripped {
                    reason: supervisor_reason(quarantined.reason),
                    tripped_at: quarantined.tripped_at,
                    attempts: quarantined.crash_count,
                };
                (quarantined.package.id, state)
            });
            self.supervisor = std::mem::take(&mut self.supervisor).with_quarantines(restored);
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

    /// What the package's validated definition asks the user to consent to: running host code. It
    /// waits until the user granted it for the installed definition.
    fn consent_of(&self, package: &LedgerPackage) -> McpSkillConsentState {
        let host_code = package.components.iter().any(|component| component.kind == LedgerComponentKind::HostPlugin);
        match (host_code, self.committed.host_code_granted.contains(&package.key)) {
            (false, _) => McpSkillConsentState::NotRequired,
            (true, true) => McpSkillConsentState::Granted,
            (true, false) => McpSkillConsentState::Pending,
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
            consent: self.consent_of(package),
            quarantine: self.supervisor.quarantine_state(&package.key.id),
            connector,
            loaded: self.loaded.get(&package.key).copied(),
        }
    }

    /// The one runtime projection every channel reads.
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

    /// Writes the runtime snapshot the ledger derived from the rows last read, which `proof` shows
    /// are committed.
    fn publish(&self, proof: &LedgerCommit) -> Result<(), CustomizationError> {
        let snapshot = self.committed.snapshot.as_ref().ok_or(CustomizationError::SnapshotUnpublished)?;
        self.snapshot.publish_typed(proof, snapshot).map_err(|_| CustomizationError::SnapshotUnpublished)
    }

    /// Republishes from `committed` and finishes it. A read or publication that fails leaves the
    /// transaction committed and the last good snapshot in place: the next startup's recovery
    /// republishes it.
    fn settle(&mut self, committed: CommittedTx, at: UtcTimestamp) -> Result<(), CustomizationError> {
        self.reload()?;
        self.publish(committed.proof())?;
        self.db(at)?.finish(committed, at)?;
        Ok(())
    }

    /// Records the quarantines the ledger does not hold yet, republishing after each.
    fn save_quarantines(&mut self, at: UtcTimestamp) -> Result<(), CustomizationError> {
        while let Some(quarantine) = self.unsaved.first().cloned() {
            let committed = self.db(at)?.record_host_code_quarantine_tx(&quarantine)?;
            self.unsaved.remove(0);
            self.settle(committed, at)?;
        }
        Ok(())
    }

    /// Installs (or updates) one package in a single transaction. The package is admitted first:
    /// its definition must pass `PluginPackageV2` admission and the row is derived from it, so a
    /// refused package never reaches, or creates, the ledger.
    pub fn install(&mut self, install: &PackageInstall, at: UtcTimestamp) -> Result<(), CustomizationError> {
        self.observe(at);
        let record = admit(install).map_err(CustomizationError::Refused)?;
        self.save_quarantines(at).ok();
        let db = self.db(at)?;
        let prepared = db.begin(TxOp::Install, at)?;
        let committed = match db.install_package_tx(&prepared, &record, at) {
            Ok(committed) => committed,
            Err(error) => {
                // The prepared entry is rolled back; nothing it would have written is visible.
                db.abort(&prepared, at).ok();
                return Err(error.into());
            }
        };
        // The new rows carry no trip: the replaced version's quarantine no longer applies.
        self.supervisor.package_upgraded(&record.package_id);
        self.settle(committed, at)
    }

    pub fn set_enabled(&mut self, key: &PackageKey, enabled: bool, at: UtcTimestamp) -> Result<(), CustomizationError> {
        self.observe(at);
        self.save_quarantines(at).ok();
        let committed = self.db(at)?.set_package_enabled_tx(key, enabled, at)?;
        self.settle(committed, at)
    }

    /// Uninstalls a package; a preinstalled one leaves a tombstone so it is never reinstalled
    /// behind the user's back.
    pub fn uninstall(&mut self, key: &PackageKey, at: UtcTimestamp) -> Result<(), CustomizationError> {
        self.observe(at);
        self.save_quarantines(at).ok();
        let committed = self.db(at)?.uninstall_package_tx(key, at)?;
        self.settle(committed, at)
    }

    pub fn grant_project_trust(
        &mut self,
        project: ProjectId,
        path: CanonicalDirectory,
        at: UtcTimestamp,
    ) -> Result<(), CustomizationError> {
        self.observe(at);
        self.save_quarantines(at).ok();
        let record = ProjectTrustRecord {
            project,
            path,
            decision: TrustDecision::Trusted,
            prompt_version: TRUST_PROMPT_VERSION,
            decided_at: at,
        };
        let committed = self.db(at)?.record_project_trust_tx(&record)?;
        self.settle(committed, at)
    }

    /// Starts one host-code load attempt of a package.
    pub fn begin_host_code(&mut self, attempt: BeginAttempt) -> Result<(), CustomizationError> {
        self.observe(attempt.started_at);
        Ok(self.supervisor.begin_attempt(attempt)?)
    }

    /// Committed rows of `package` that carry host code, the rows a quarantine applies to.
    fn host_code_keys(&self, package: &PackageId) -> Vec<PackageKey> {
        self.committed
            .packages
            .iter()
            .filter(|row| {
                &row.key.id == package
                    && row.components.iter().any(|component| component.kind == LedgerComponentKind::HostPlugin)
            })
            .map(|row| row.key.clone())
            .collect()
    }

    /// A host-code crash the engine adapter observed; repeated crashes quarantine the package. A
    /// quarantine is recorded in the ledger and the snapshot republished at once, so the engine
    /// stops loading the package now and after a restart.
    pub fn host_code_crashed(&mut self, report: &CrashReport, clock: &dyn ClockPort) -> Vec<SupervisorEvent> {
        let at = clock.now_utc();
        self.observe(at);
        let events = self.supervisor.report_crash(report, clock);
        for event in &events {
            let SupervisorEvent::PackageQuarantined {
                package,
                state: QuarantineState::Tripped { reason, tripped_at, .. },
            } = event
            else {
                continue;
            };
            let attempts: Vec<HostCodeAttemptId> = events
                .iter()
                .filter_map(|event| match event {
                    SupervisorEvent::AttemptFailed { attempt, package: failed, .. } if failed == package => {
                        Some(attempt.clone())
                    }
                    _ => None,
                })
                .collect();
            for key in self.host_code_keys(package) {
                self.unsaved.push(HostCodeQuarantine {
                    package: key,
                    reason: ledger_reason(*reason),
                    attempts: attempts.clone(),
                    at: *tripped_at,
                });
            }
        }
        // A quarantine the ledger refuses now stays queued and is retried before the next change.
        self.save_quarantines(at).ok();
        events
    }

    /// Lets a quarantined package load again: the ledger clears the trip and the engine reads the
    /// package from the snapshot republished with it.
    pub fn reset_quarantine(&mut self, id: &PackageId) -> Result<(), CustomizationError> {
        if !matches!(self.supervisor.quarantine_state(id), QuarantineState::Tripped { .. }) {
            return Err(SupervisorError::NotQuarantined.into());
        }
        let at = self.last_seen;
        self.unsaved.retain(|quarantine| &quarantine.package.id != id);
        for key in self.host_code_keys(id) {
            let committed = self.db(at)?.clear_host_code_quarantine_tx(&key, at)?;
            self.settle(committed, at)?;
        }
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

// ── admission ────────────────────────────────────────────────────────────────────────────
//
// The extensions domain admits a package and derives its row; this binding only carries the
// ledger's types to it and back. Kinds map one to one.

const fn entry_kind(kind: LedgerComponentKind) -> LedgerEntryKind {
    match kind {
        LedgerComponentKind::Skill => LedgerEntryKind::Skill,
        LedgerComponentKind::Agent => LedgerEntryKind::Agent,
        LedgerComponentKind::Command => LedgerEntryKind::Command,
        LedgerComponentKind::Mcp => LedgerEntryKind::Mcp,
        LedgerComponentKind::Hook => LedgerEntryKind::Hook,
        LedgerComponentKind::Lsp => LedgerEntryKind::Lsp,
        LedgerComponentKind::Monitor => LedgerEntryKind::Monitor,
        LedgerComponentKind::OutputStyle => LedgerEntryKind::OutputStyle,
        LedgerComponentKind::HostPlugin => LedgerEntryKind::HostPlugin,
        LedgerComponentKind::Cloud => LedgerEntryKind::Cloud,
    }
}

const fn ledger_kind(kind: LedgerEntryKind) -> LedgerComponentKind {
    match kind {
        LedgerEntryKind::Skill => LedgerComponentKind::Skill,
        LedgerEntryKind::Agent => LedgerComponentKind::Agent,
        LedgerEntryKind::Command => LedgerComponentKind::Command,
        LedgerEntryKind::Mcp => LedgerComponentKind::Mcp,
        LedgerEntryKind::Hook => LedgerComponentKind::Hook,
        LedgerEntryKind::Lsp => LedgerComponentKind::Lsp,
        LedgerEntryKind::Monitor => LedgerComponentKind::Monitor,
        LedgerEntryKind::OutputStyle => LedgerComponentKind::OutputStyle,
        LedgerEntryKind::HostPlugin => LedgerComponentKind::HostPlugin,
        LedgerEntryKind::Cloud => LedgerComponentKind::Cloud,
    }
}

/// Admits `install` through the extensions domain and returns the row it derived, with the fields
/// admission passes through unchanged taken from `install`.
fn admit(install: &PackageInstall) -> Result<PackageInstall, InstallRefusal> {
    let admitted = admission::admit(&PackageAdmissionInput {
        package_id: install.package_id.clone(),
        target_scope: install.scope.install_scope(),
        manifest_json: &install.manifest_json,
        manifest_digest: install.manifest_digest,
        materialization: match &install.materialization {
            Materialization::Copy { content } => ClaimedMaterialization::Copy { content: *content },
            Materialization::Link { .. } => ClaimedMaterialization::Link,
        },
        source_key: install.source_key.as_deref(),
        components: install
            .components
            .iter()
            .map(|component| ClaimedComponent {
                entry_id: &component.entry_id,
                kind: entry_kind(component.kind),
                runtime: component.runtime,
            })
            .collect(),
        grants: install
            .grants
            .iter()
            .map(|grant| ClaimedGrant { capability: &grant.capability, source_key: grant.source_key.as_deref() })
            .collect(),
    })?;
    Ok(PackageInstall {
        package_id: install.package_id.clone(),
        scope: install.scope.clone(),
        manifest_json: admitted.manifest_json,
        manifest_digest: admitted.manifest_digest,
        materialization: install.materialization.clone(),
        desired_state: install.desired_state,
        source_key: admitted.source_key,
        install_metadata_json: install.install_metadata_json.clone(),
        preinstalled: install.preinstalled,
        components: admitted
            .components
            .into_iter()
            .map(|component| ComponentRecord {
                kind: ledger_kind(component.kind),
                name: component.name,
                entry_id: component.entry_id,
                component_digest: component.component_digest,
                enabled: component.enabled,
                policy_resources_json: component.policy_resources_json,
                runtime: component.runtime,
            })
            .collect(),
        grants: admitted
            .grants
            .into_iter()
            .map(|grant| GrantRecord { capability: grant.capability, source_key: grant.source_key })
            .collect(),
    })
}
