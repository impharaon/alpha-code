//! Lifecycle, reading, backup, snapshot publication and crash recovery of one data root's
//! extensions ledger (`packages.db` + `extension-runtime-snapshot.json`).
//!
//! Owns the storage state machine (`NotCreated` / `Open` / `Unavailable`) so application hosts
//! never hold raw SQLite handles or duplicate recovery/read/publish plumbing.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;

use codepuppy_contracts::entities::{EngineGeneration, InstallScope, PackageId, ProjectId};
use codepuppy_contracts::primitives::{MutationFailure, UtcTimestamp};
use codepuppy_contracts::storage::StorageFailure;
use codepuppy_extensions::recovery::{
    SkillPublishDecision, StoredQuarantine, UnreadableSkill, decide_skill_publication,
};
use codepuppy_settings::storage::{KeptContent, StorageFound, StorageStep};

use super::files::exclude_unreadable_skills;
use super::{
    ConnectionRecord, HostCodeAttemptRecord, LedgerPackage, MissingSkill, PackagesDb, PackagesDbError,
    RuntimeSnapshotInputs, TrustDecision, TxId,
};
use crate::domain_stores::ExtensionRuntimeSnapshotStore;
use crate::runtime_snapshot::{ExtensionRuntimeSnapshotV1, RuntimePackage};

/// What startup recovery found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LedgerRecovery {
    /// Interrupted transactions rolled back; none of their rows ever became visible.
    pub aborted: usize,
    /// Committed transactions whose runtime snapshot was republished and then finished.
    pub republished: usize,
}

/// Raw rows read from the ledger in one pass for domain projection.
#[derive(Clone, Debug)]
pub struct CommittedLedgerRead {
    pub packages: Vec<LedgerPackage>,
    pub trust: BTreeMap<ProjectId, TrustDecision>,
    pub snapshot: ExtensionRuntimeSnapshotV1,
    pub connections: Vec<ConnectionRecord>,
    pub builtin_json: Option<String>,
}

/// What storage recovered and read on startup or lazy creation, handed to the domain to interpret. What the last run
/// committed and did not publish is finished by the next [`PackagesLedgerStore::publish`].
#[derive(Debug)]
pub struct RecoveredLedger {
    pub read: CommittedLedgerRead,
    pub quarantined: Vec<StoredQuarantine>,
    pub left_attempts: Vec<HostCodeAttemptRecord>,
}

/// Distinguishes a ledger that failed to open/recover from a subsequent ledger query failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LedgerStoreError {
    Unavailable(PackagesDbError),
    Ledger(PackagesDbError),
}

/// Why publishing the runtime snapshot and projecting live skills did not succeed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PublishError {
    FilesUnwritten(MutationFailure<StorageFailure>),
    SnapshotUnpublished,
    /// The journal of the changes could not be read or closed.
    Ledger(PackagesDbError),
}

impl From<PackagesDbError> for PublishError {
    fn from(error: PackagesDbError) -> Self {
        Self::Ledger(error)
    }
}

/// Outcome of publishing a runtime snapshot: all readable packages are published, while any
/// unreadable skill entries were excluded and their packages held as quarantined by the domain.
#[derive(Clone, Debug, PartialEq)]
pub struct PublishOutcome {
    pub snapshot: ExtensionRuntimeSnapshotV1,
    pub quarantined_packages: Vec<(PackageId, InstallScope)>,
    pub unreadable_skills: Vec<MissingSkill>,
}

enum Ledger {
    NotCreated,
    Open(Box<PackagesDb>),
    Unavailable(PackagesDbError),
}

/// Storage-owned handle over one data root's `packages.db` and runtime snapshot store.
pub struct PackagesLedgerStore {
    ledger: Ledger,
    create: Box<dyn Fn() -> Result<PackagesDb, PackagesDbError> + Send>,
    snapshot: ExtensionRuntimeSnapshotStore,
    plugin_data: Option<PathBuf>,
    recovery: LedgerRecovery,
    /// What the run before this one committed and did not publish.
    left_by_last_run: Vec<TxId>,
    /// The list the engines read, as far as this run wrote it.
    published: Option<ExtensionRuntimeSnapshotV1>,
    manifest_scans: Cell<u64>,
    quarantined_skills: Vec<(PackageId, InstallScope)>,
    unreadable_skills: Vec<MissingSkill>,
}

impl PackagesLedgerStore {
    /// Wraps an already-probed ledger handle and its lazy creation closure.
    pub fn open(
        existing: Result<Option<PackagesDb>, PackagesDbError>,
        create: Box<dyn Fn() -> Result<PackagesDb, PackagesDbError> + Send>,
        snapshot: ExtensionRuntimeSnapshotStore,
        plugin_data: Option<PathBuf>,
    ) -> Self {
        let ledger = match existing {
            Ok(Some(db)) => Ledger::Open(Box::new(db)),
            Ok(None) => Ledger::NotCreated,
            Err(error) => Ledger::Unavailable(error),
        };
        Self {
            ledger,
            create,
            snapshot,
            plugin_data,
            recovery: LedgerRecovery::default(),
            left_by_last_run: Vec::new(),
            published: None,
            manifest_scans: Cell::new(0),
            quarantined_skills: Vec::new(),
            unreadable_skills: Vec::new(),
        }
    }

    /// `engines` says from now on which engines are there, those that still start or end among them: what one has read
    /// of stays until it has ended, whichever ledger is open by then.
    pub fn go_by(&self, engines: impl Fn() -> Vec<EngineGeneration> + Send + Sync + 'static) {
        self.snapshot.go_by(engines);
    }

    pub const fn is_unreadable(&self) -> bool {
        matches!(self.ledger, Ledger::Unavailable(_))
    }

    pub const fn unavailable_error(&self) -> Option<PackagesDbError> {
        match self.ledger {
            Ledger::Unavailable(error) => Some(error),
            Ledger::NotCreated | Ledger::Open(_) => None,
        }
    }

    pub fn mark_unavailable(&mut self, error: PackagesDbError) {
        self.ledger = Ledger::Unavailable(error);
    }

    pub const fn recovery(&self) -> LedgerRecovery {
        self.recovery
    }

    pub const fn manifest_scans(&self) -> u64 {
        self.manifest_scans.get()
    }

    /// Packages currently held as quarantined by the extensions domain because one or more of
    /// their live skill files could not be read at the latest publication.
    pub fn quarantined_skills(&self) -> &[(PackageId, InstallScope)] {
        &self.quarantined_skills
    }

    /// Detailed storage facts for the unreadable skills excluded at the latest publication.
    pub fn unreadable_skills(&self) -> &[MissingSkill] {
        &self.unreadable_skills
    }

    /// The open ledger, or `None` when this data root has none yet.
    pub fn existing(&self) -> Result<Option<&PackagesDb>, PackagesDbError> {
        match &self.ledger {
            Ledger::Open(db) => Ok(Some(db)),
            Ledger::NotCreated => Ok(None),
            Ledger::Unavailable(error) => Err(*error),
        }
    }

    /// Creates and recovers the ledger on the first write when `NotCreated`, returning the initial
    /// [`RecoveredLedger`] if creation occurred so the caller can align domain state.
    pub fn ensure_open(
        &mut self,
        at: UtcTimestamp,
        trust_prompt_version: u32,
    ) -> Result<Option<RecoveredLedger>, PackagesDbError> {
        if matches!(self.ledger, Ledger::NotCreated) {
            self.ledger = Ledger::Open(Box::new((self.create)()?));
            if let Some(recovered) = self.recover(at, false, trust_prompt_version) {
                return Ok(Some(recovered));
            }
        }
        match &self.ledger {
            Ledger::Open(_) => Ok(None),
            Ledger::NotCreated => Err(PackagesDbError::InvalidInput),
            Ledger::Unavailable(error) => Err(*error),
        }
    }

    /// How far `document` of the catalog had gone by the ledger, or `None` where it knows of none yet.
    pub fn mark_of(&self, document: &str) -> Result<Option<u64>, PackagesDbError> {
        let mark = self.existing()?.map(|db| db.channel_state(document)).transpose()?;
        Ok(mark.flatten().map(|mark| mark.sequence))
    }

    /// Whether `id` was preinstalled and later uninstalled by the user.
    pub fn is_tombstoned(&self, id: &PackageId) -> Result<bool, LedgerStoreError> {
        let Some(db) = self.existing().map_err(LedgerStoreError::Unavailable)? else { return Ok(false) };
        db.is_tombstoned(id).map_err(LedgerStoreError::Ledger)
    }

    /// Writes a consistent online copy of the open ledger into the backups directory, or `None`
    /// when no ledger exists yet.
    pub fn back_up(&self, at: UtcTimestamp) -> Result<Option<PathBuf>, LedgerStoreError> {
        let Some(db) = self.existing().map_err(LedgerStoreError::Unavailable)? else { return Ok(None) };
        db.backup(at).map(Some).map_err(LedgerStoreError::Ledger)
    }

    /// Reads the committed rows and the runtime snapshot they derive, or `None` if no ledger is open.
    pub fn read_committed(&self, trust_prompt_version: u32) -> Result<Option<CommittedLedgerRead>, PackagesDbError> {
        let Ledger::Open(db) = &self.ledger else { return Ok(None) };
        self.read_from(db, trust_prompt_version).map(Some)
    }

    fn read_from(&self, db: &PackagesDb, trust_prompt_version: u32) -> Result<CommittedLedgerRead, PackagesDbError> {
        let packages = db.installed_packages()?;
        self.manifest_scans.set(self.manifest_scans.get() + packages.len() as u64);
        let mut trust = BTreeMap::new();
        for package in &packages {
            if let InstallScope::Project { project_id } = &package.key.scope
                && let Some(record) = db.project_trust(project_id)?
            {
                trust.insert(project_id.clone(), record.decision);
            }
        }
        let plugin_data = self.plugin_data.as_deref().ok_or(PackagesDbError::InvalidInput)?;
        let unavailable = HashSet::new();
        let snapshot = db.runtime_snapshot(&RuntimeSnapshotInputs {
            plugin_data,
            // Only per-platform trees depend on the host, and admission refuses them.
            platform: None,
            trust_prompt_version,
            unavailable_entries: &unavailable,
        })?;
        let connections = db.connections()?;
        let builtin_json = db.builtin_policy()?;
        Ok(CommittedLedgerRead { packages, trust, snapshot, connections, builtin_json })
    }

    /// Runs ledger crash recovery and reads the committed rows plus (on `startup`) persisted
    /// quarantines and host-code attempts left under way. Transitions to `Unavailable` on failure.
    pub fn recover(&mut self, at: UtcTimestamp, startup: bool, trust_prompt_version: u32) -> Option<RecoveredLedger> {
        let report = match &self.ledger {
            Ledger::Open(db) => {
                self.hold(db);
                db.recover_incomplete_transactions(at)
            }
            Ledger::NotCreated | Ledger::Unavailable(_) => return None,
        };
        let report = match report {
            Ok(report) => report,
            Err(error) => {
                self.ledger = Ledger::Unavailable(error);
                return None;
            }
        };
        self.recovery.aborted += report.aborted.len();
        let first_read = match &self.ledger {
            Ledger::Open(db) => self.read_from(db, trust_prompt_version).and_then(|read| {
                let (quarantined, left_attempts) = if startup {
                    (db.load_quarantined_packages()?, db.host_code_attempts_under_way()?)
                } else {
                    Default::default()
                };
                Ok((read, quarantined, left_attempts))
            }),
            Ledger::NotCreated | Ledger::Unavailable(_) => return None,
        };
        let (read, quarantined, left_attempts) = match first_read {
            Ok(read) => read,
            Err(error) => {
                self.ledger = Ledger::Unavailable(error);
                return None;
            }
        };
        self.left_by_last_run = report.pending.iter().map(|committed| committed.tx_id().clone()).collect();
        Some(RecoveredLedger { read, quarantined, left_attempts })
    }

    /// Whether something is committed that no engine can know of yet, as the list they read could not be written: for
    /// a change of this run, or for what it found when it began.
    pub fn owes(&self) -> Result<bool, PackagesDbError> {
        let Some(db) = self.existing()? else { return Ok(false) };
        Ok(self.published.is_none() || !db.owed()?.is_empty())
    }

    /// Has `db` keep the contents somebody goes by whatever the rows say: an engine by a list that another took the place
    /// of since, and as long as the last changes are in none, whoever reads the one that is there. Returns whether
    /// anybody can say which these are; if not, all stay.
    fn hold(&self, db: &PackagesDb) -> bool {
        // One that says what the rows say names nothing they do not.
        let listed = if self.owes() == Ok(false) { Some(BTreeSet::new()) } else { self.snapshot.listed() };
        let held = self.snapshot.read_before().zip(listed).map(|(before, listed)| &before | &listed);
        let is_known = held.is_some();
        db.hold(held);
        is_known
    }

    /// Whether the engines read `package` as it is.
    pub fn has_published(&self, package: &RuntimePackage) -> bool {
        self.published.iter().flat_map(|list| &list.packages).any(|own| own == package)
    }

    /// Publishes `snapshot`, which the committed rows say, and finishes every change that waited for it: what one could
    /// not publish the next one does, whatever it changes, and the next start at the latest.
    ///
    /// Projects readable live skills, asks the extensions domain how to exclude any unreadable ones, and sweeps stale
    /// skill dirs (including any old projection of an excluded skill).
    pub fn publish(
        &mut self,
        snapshot: &ExtensionRuntimeSnapshotV1,
        at: UtcTimestamp,
    ) -> Result<PublishOutcome, PublishError> {
        let Ledger::Open(db) = &self.ledger else { return Err(PublishError::SnapshotUnpublished) };
        let (owed, proof) = (db.owed()?, db.recovered_proof()?);
        let report = db.project_skills(snapshot).map_err(PublishError::FilesUnwritten)?;
        let unreadable: Vec<UnreadableSkill> = report.missing.iter().map(MissingSkill::to_domain).collect();
        let (published, quarantined) = match decide_skill_publication(&unreadable, None) {
            SkillPublishDecision::PublishAll => (snapshot.clone(), Vec::new()),
            SkillPublishDecision::PublishExcluding { quarantined, entries } => {
                (exclude_unreadable_skills(snapshot, &entries), quarantined)
            }
            SkillPublishDecision::RefuseChange { .. } => return Err(PublishError::SnapshotUnpublished),
        };
        self.snapshot.publish_typed(&proof, &published).map_err(|_| PublishError::SnapshotUnpublished)?;
        db.sweep_skills(&published);
        self.quarantined_skills = quarantined.clone();
        self.unreadable_skills = report.missing.clone();
        self.published = Some(published.clone());
        self.hold(db);
        for committed in owed {
            let is_left = self.left_by_last_run.contains(committed.tx_id());
            db.finish(committed, at)?;
            self.recovery.republished += usize::from(is_left);
        }
        Ok(PublishOutcome { snapshot: published, quarantined_packages: quarantined, unreadable_skills: report.missing })
    }

    /// Publishes an empty snapshot when no ledger has been created yet.
    pub fn tell_nothing_installed(&self) {
        if matches!(self.ledger, Ledger::NotCreated) {
            self.snapshot.publish_nothing_installed().ok();
        }
    }

    /// Does `step` with the contents of the packages. Without a ledger there are none, and what an engine still goes by
    /// is none that can go.
    pub fn review_content(&self, step: StorageStep) -> StorageFound {
        let db = match &self.ledger {
            Ledger::NotCreated => return StorageFound::Counted { content: KeptContent::default(), freed: None },
            Ledger::Unavailable(_) => return StorageFound::Unreadable,
            Ledger::Open(db) => db,
        };
        if !self.hold(db) {
            return StorageFound::Unreadable;
        }
        let (before, frees) = (db.kept_content(), step == StorageStep::Free);
        let now = if frees { before.and_then(|_| db.free_content()) } else { before };
        match (before, now) {
            (Ok(Some(before)), Ok(Some(content))) => {
                StorageFound::Counted { content, freed: frees.then(|| before.all.saturating_sub(content.all)) }
            }
            (Err(_), _) | (_, Err(_)) => StorageFound::Unreadable,
            _ => StorageFound::Changing,
        }
    }

    /// Sweeps files unpacked for an install that did not commit.
    pub fn sweep_uncommitted(&self, at: UtcTimestamp) {
        if let Ledger::Open(db) = &self.ledger {
            self.hold(db);
            db.recover_incomplete_transactions(at).ok();
        }
    }
}
