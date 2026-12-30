//! The extensions ledger `packages.db` (ADR-052 §2, T19, AC-14): one main-owned SQLite WAL database for
//! packages, components, grants, project trust, remote skill consents, connector records, catalog channel
//! marks and the `tx_log` that makes every package change recoverable.
//!
//! A package row becomes visible only inside the same SQLite transaction that marks its `tx_log` entry
//! `committed`. A change interrupted before that point leaves a `prepared` entry and staged files only;
//! [`PackagesDb::recover_incomplete_transactions`] removes those and marks the entry `aborted`, so no reader
//! ever sees a half-installed package. A committed entry stays `committed` until the projections it owes
//! (the runtime snapshot) are published and [`PackagesDb::finish`] marks it `done`.

mod files;
mod ledger;
mod ports;
mod records;
mod schema;
mod skills;
mod snapshot;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use codepuppy_account::{CredentialSealer, SealError, UnavailableSealer};
use codepuppy_contracts::entities::{
    CanonicalDirectory, ContentDigest, EngineGeneration, HostCodeAttemptId, InstallScope, PackageId, ProjectId,
};
use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::primitives::{MutationFailure, Redacted, Sha256Digest, UtcTimestamp};
use codepuppy_contracts::storage::{Confidentiality, StorageFailure};
use codepuppy_extensions::connection::{ConnectionRecordV1, Connections};
use codepuppy_extensions::definition::PackageTexts;
use codepuppy_extensions::facts::PackageFacts;
use codepuppy_extensions::giving_way::{PartName, Renamed, void};
use codepuppy_extensions::key::package_folder;
use codepuppy_extensions::published::Contents;
use codepuppy_extensions::receiver::goes_to_the_same;
use codepuppy_extensions::recovery::{IncompleteTxState, LeftOverAction, StoredQuarantine, decide_left_over_tx};
use codepuppy_extensions::secrets::{MAX_SECRET_BYTES, PackageCredential, SecretNeed, SecretOutcome};
use codepuppy_extensions::supervisor::Trip;
use codepuppy_settings::storage::KeptContent;
use rusqlite::backup::{Backup, Progress};
use rusqlite::{
    Connection, DatabaseName, ErrorCode, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};

pub use files::{
    MissingSkill, MissingSkillReason, PackageCommitError, PackageTree, SkillProjectionReport, project_skills,
    write_tree,
};
pub use ledger::{
    CommittedLedgerRead, LedgerRecovery, LedgerStoreError, PackagesLedgerStore, PublishError, PublishOutcome,
    RecoveredLedger,
};
pub use ports::{LedgerConsents, LedgerMarks};
pub use records::{
    ChannelStateRecord, ChannelTarget, ChannelUpdate, ComponentRecord, ConnectionRecord, ConsentScope, DesiredState,
    GrantRecord, HostCodeAttemptRecord, HostCodePhase, LedgerComponent, LedgerComponentKind, LedgerPackage,
    LedgerScope, Materialization, PackageConfig, PackageInstall, PackageKey, ProjectTrustRecord, SealedConfig,
    SkillConsentKey, TrustDecision, content_of,
};
pub use schema::PACKAGES_TABLES;
pub use snapshot::{EntryKey, RuntimeSnapshotInputs};

use crate::io::{WriteHardening, classify, is_gone, write_durable};
use records::{scope_columns, trip_column, trip_from_column};
use schema::{PACKAGES_DB_VERSION, PACKAGES_SCHEMA};

const BUSY_TIMEOUT: Duration = Duration::from_millis(5_000);
/// A backup copies every page in one step, under one read transaction: a writer on another connection
/// neither waits for it nor makes it start over.
const BACKUP_PAGES_PER_STEP: i32 = i32::MAX;
const BACKUP_PREFIX: &str = "packages-";
const BACKUP_SUFFIX: &str = ".sqlite";
/// Longest transaction id accepted back from the ledger.
const MAX_TX_ID: usize = 64;
/// Version of the sealed package-secret envelope on disk.
const SECRET_ENVELOPE_VERSION: u64 = 1;
/// Purpose tag binding sealed package credentials to the package-secret store.
const SECRET_ENVELOPE_PURPOSE: &str = "package-secret";
/// Largest raw package credential value accepted (64 KiB, counted before sealing).
pub const MAX_PACKAGE_SECRET_BYTES: usize = MAX_SECRET_BYTES;
/// Largest sealed credential file read from disk: accommodates a 64 KiB raw secret even under
/// worst-case JSON escaping plus authenticated envelope and base64 overhead.
const CREDENTIAL_CAP: u64 = 576 * 1024;

/// Why a ledger operation did not happen. No variant carries a path, an SQL text or a stored value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
pub enum PackagesDbError {
    #[error("the extension database is busy")]
    Busy,
    #[error("the extension database failed its integrity check")]
    Integrity,
    #[error("the extension database has an unsupported version")]
    UnsupportedVersion,
    #[error("the extension database must recover interrupted changes before it changes again")]
    NotRecovered,
    #[error("another package already owns a component with this name")]
    ComponentConflict,
    #[error("the package is not installed in this scope")]
    NotInstalled,
    #[error("the user removed this preinstalled package; it is not seeded again")]
    Tombstoned,
    #[error("the transaction is not in the state this step needs")]
    TransactionState,
    #[error("the catalog mark would move backwards or change at the same sequence")]
    ChannelRollback,
    #[error("a ledger value is invalid")]
    InvalidInput,
    #[error("a ledger constraint was violated")]
    Constraint,
    #[error("the extension database storage failed")]
    Storage(StorageFailure),
}

fn sql_error(error: rusqlite::Error) -> PackagesDbError {
    match error {
        rusqlite::Error::SqliteFailure(failure, _) => match failure.code {
            ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked => PackagesDbError::Busy,
            ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase => PackagesDbError::Integrity,
            ErrorCode::ConstraintViolation => PackagesDbError::Constraint,
            ErrorCode::DiskFull => PackagesDbError::Storage(StorageFailure::StorageFull),
            ErrorCode::PermissionDenied | ErrorCode::ReadOnly => {
                PackagesDbError::Storage(StorageFailure::PermissionDenied)
            }
            ErrorCode::OperationInterrupted => PackagesDbError::Storage(StorageFailure::Interrupted),
            _ => PackagesDbError::Storage(StorageFailure::Other),
        },
        rusqlite::Error::FromSqlConversionFailure(..)
        | rusqlite::Error::IntegralValueOutOfRange(..)
        | rusqlite::Error::InvalidColumnType(..) => PackagesDbError::Integrity,
        _ => PackagesDbError::Storage(StorageFailure::Other),
    }
}

impl From<rusqlite::Error> for PackagesDbError {
    fn from(error: rusqlite::Error) -> Self {
        sql_error(error)
    }
}

impl PackagesDbError {
    /// The storage contract's class of this failure. Conditions of the ledger itself (busy, not
    /// installed, not recovered) have no class of their own there.
    const fn storage_failure(self) -> StorageFailure {
        match self {
            Self::Storage(failure) => failure,
            _ => StorageFailure::Other,
        }
    }
}

fn io_error(error: &io::Error) -> PackagesDbError {
    PackagesDbError::Storage(classify(error))
}

/// `tx_log.op`: the closed set the schema accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TxOp {
    Install,
    Update,
    Uninstall,
    SetState,
    SaveConfig,
    HostCodeAttempt,
    HostCodeQuarantine,
    HostCodeRetry,
}

impl TxOp {
    const fn column(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Update => "update",
            Self::Uninstall => "uninstall",
            Self::SetState => "set-state",
            Self::SaveConfig => "save-config",
            Self::HostCodeAttempt => "host-code-attempt",
            Self::HostCodeQuarantine => "host-code-quarantine",
            Self::HostCodeRetry => "host-code-retry",
        }
    }
}

/// Identifier of one ledger transaction, drawn from SQLite's random source.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TxId(String);

impl TxId {
    /// Accepts only a single safe path segment, because a prepared transaction stages under its id.
    fn parse(text: String) -> Result<Self, PackagesDbError> {
        let valid = !text.is_empty()
            && text.len() <= MAX_TX_ID
            && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
        if valid { Ok(Self(text)) } else { Err(PackagesDbError::Integrity) }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Proof that the ledger rows a projection reads are committed. Only a committed transaction or a
/// completed recovery produces one, so a runtime snapshot can never be published from uncommitted rows.
#[derive(Debug, PartialEq, Eq)]
pub struct LedgerCommit(());

/// Projections a committed transaction still owes before it is `done`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct AfterCommit {
    /// The engine's runtime snapshot must be republished from the committed rows.
    pub runtime_snapshot: bool,
    /// Content trees no committed row references may be removed.
    pub collect_garbage: bool,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct AfterCommitWire {
    kind: String,
}

const AFTER_RUNTIME_SNAPSHOT: &str = "runtime-snapshot";
const AFTER_GC: &str = "gc";

impl AfterCommit {
    const PACKAGE_CHANGE: Self = Self { runtime_snapshot: true, collect_garbage: true };
    const SNAPSHOT_ONLY: Self = Self { runtime_snapshot: true, collect_garbage: false };

    fn encode(self) -> Result<String, PackagesDbError> {
        let mut kinds = Vec::new();
        if self.runtime_snapshot {
            kinds.push(AfterCommitWire { kind: AFTER_RUNTIME_SNAPSHOT.to_owned() });
        }
        if self.collect_garbage {
            kinds.push(AfterCommitWire { kind: AFTER_GC.to_owned() });
        }
        serde_json::to_string(&kinds).map_err(|_| PackagesDbError::InvalidInput)
    }

    /// Reads the journal's list; projections this desktop derives from the runtime snapshot (engine and
    /// project projections, reloads) all count as a runtime snapshot republication.
    fn decode(text: &str) -> Result<Self, PackagesDbError> {
        let kinds: Vec<AfterCommitWire> = serde_json::from_str(text).map_err(|_| PackagesDbError::Integrity)?;
        Ok(kinds.iter().fold(Self::default(), |after, wire| match wire.kind.as_str() {
            AFTER_GC => Self { collect_garbage: true, ..after },
            "credential-push" => after,
            _ => Self { runtime_snapshot: true, ..after },
        }))
    }
}

/// A transaction whose `tx_log` entry is `prepared`: files may be staged under [`PreparedTx::staging_dir`],
/// and nothing it changes is visible yet.
#[derive(Debug, PartialEq, Eq)]
pub struct PreparedTx {
    tx_id: TxId,
    staging: PathBuf,
}

impl PreparedTx {
    pub fn tx_id(&self) -> &TxId {
        &self.tx_id
    }

    /// Private staging directory of this transaction, inside the layout's staging root.
    pub fn staging_dir(&self) -> &Path {
        &self.staging
    }
}

/// A transaction whose rows are committed but whose projections are not yet published.
#[derive(Debug, PartialEq, Eq)]
pub struct CommittedTx {
    tx_id: TxId,
    staging: Option<PathBuf>,
    after: AfterCommit,
    proof: LedgerCommit,
}

impl CommittedTx {
    pub fn tx_id(&self) -> &TxId {
        &self.tx_id
    }

    pub const fn after_commit(&self) -> AfterCommit {
        self.after
    }

    pub const fn proof(&self) -> &LedgerCommit {
        &self.proof
    }
}

/// A journal entry that is not done.
enum LeftOverTx {
    Prepared(PreparedTx),
    Committed(CommittedTx),
}

/// Directories a cleanup removed, and those it could not remove now (left for the next recovery).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cleanup {
    pub removed: Vec<PathBuf>,
    pub deferred: Vec<PathBuf>,
}

impl Cleanup {
    fn absorb(&mut self, other: Cleanup) {
        self.removed.extend(other.removed);
        self.deferred.extend(other.deferred);
    }
}

/// What lies here that nobody needs any more, all of it looked up before any of it goes: what could not be read takes
/// nothing with it.
struct Unneeded {
    /// How many content trees there are.
    all: usize,
    content: Vec<PathBuf>,
    /// What changes that are over left in the staging folder, and credentials.
    beside: Vec<PathBuf>,
}

impl Unneeded {
    /// Removes it and says what is left of the contents.
    fn remove(self) -> (KeptContent, Cleanup) {
        let mut cleanup = Cleanup::default();
        self.beside.iter().chain(&self.content).for_each(|entry| remove_tree(entry, &mut cleanup));
        let unneeded = self.content.iter().filter(|entry| cleanup.deferred.contains(entry)).count();
        (KeptContent { all: self.all - self.content.len() + unneeded, unneeded }, cleanup)
    }
}

/// Outcome of startup recovery.
#[derive(Debug, PartialEq, Eq)]
pub struct RecoveryReport {
    /// Interrupted transactions rolled back; none of their rows ever became visible.
    pub aborted: Vec<TxId>,
    /// Committed transactions whose projections must be republished, then [`PackagesDb::finish`]ed.
    pub pending: Vec<CommittedTx>,
    pub cleanup: Cleanup,
    proof: LedgerCommit,
}

impl RecoveryReport {
    /// The ledger is fully recovered; the startup runtime snapshot may be published from it.
    pub const fn proof(&self) -> &LedgerCommit {
        &self.proof
    }
}

/// What a case looks at right before the rows are committed: the secrets as they stand there.
#[cfg(test)]
type SeenBeforeCommit<'a> = dyn Fn(&[(String, String)]) + 'a;

/// Test-only commit-boundary hooks used by crash-recovery tests to pause inside the real
/// install path right after staging files/secrets and right after SQLite commits.
#[cfg(test)]
pub(super) struct CommitHooks<'a> {
    pub before_commit: Option<&'a SeenBeforeCommit<'a>>,
    pub after_commit: Option<&'a dyn Fn(&CommittedTx)>,
}

/// Exclusive in-process claim on one `prepared` transaction while it stages files and commits.
struct PreparedTxClaim<'a> {
    in_flight: &'a Mutex<HashSet<String>>,
    tx_id: String,
}

impl Drop for PreparedTxClaim<'_> {
    fn drop(&mut self) {
        self.in_flight.lock().unwrap_or_else(PoisonError::into_inner).remove(&self.tx_id);
    }
}

/// The open extensions ledger of one data root. The main process owns the only connection.
pub struct PackagesDb {
    connection: Mutex<Connection>,
    in_flight_tx: Mutex<HashSet<String>>,
    path: PathBuf,
    staging: PathBuf,
    packages: PathBuf,
    runtime: PathBuf,
    backups: PathBuf,
    /// Where live skills are projected for the engine (named in the runtime snapshot).
    engine_skills: PathBuf,
    /// Credentials of package secrets; a reference under it is preferred in the runtime snapshot.
    package_secrets: PathBuf,
    hardening: Arc<dyn WriteHardening>,
    /// Seals package credentials before they reach the disk and authenticates them on read.
    sealer: Arc<dyn CredentialSealer>,
    recovered: AtomicBool,
    /// The contents that stay though no committed row references them.
    held: Mutex<Contents>,
}

impl std::fmt::Debug for PackagesDb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PackagesDb").field("path", &self.path).finish_non_exhaustive()
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn path_text(path: &Path) -> Result<&str, PackagesDbError> {
    path.to_str().ok_or(PackagesDbError::InvalidInput)
}

fn digest_text(digest: &Sha256Digest) -> String {
    format!("sha256:{}", digest.to_hex())
}

fn parse_digest(text: &str) -> Result<Sha256Digest, PackagesDbError> {
    Sha256Digest::parse_prefixed(text).map_err(|_| PackagesDbError::Integrity)
}

fn require_json(text: &str) -> Result<(), PackagesDbError> {
    serde_json::from_str::<serde::de::IgnoredAny>(text).map(|_| ()).map_err(|_| PackagesDbError::InvalidInput)
}

fn require_text(text: &str) -> Result<(), PackagesDbError> {
    if text.trim().is_empty() || text.chars().any(char::is_control) {
        Err(PackagesDbError::InvalidInput)
    } else {
        Ok(())
    }
}

fn to_i64(value: u64) -> Result<i64, PackagesDbError> {
    i64::try_from(value).map_err(|_| PackagesDbError::InvalidInput)
}

fn user_version(connection: &Connection) -> Result<i64, PackagesDbError> {
    Ok(connection.query_row("PRAGMA user_version", [], |row| row.get(0))?)
}

fn require_supported(version: i64) -> Result<(), PackagesDbError> {
    if (0..=PACKAGES_DB_VERSION).contains(&version) { Ok(()) } else { Err(PackagesDbError::UnsupportedVersion) }
}

/// The structure of every table, without the work of comparing them with their indexes.
const QUICK_CHECK: &str = "PRAGMA quick_check";
/// Everything `quick_check` looks at, and that every index says what its table says.
const INTEGRITY_CHECK: &str = "PRAGMA integrity_check";

fn check_on(connection: &Connection, check: &'static str) -> Result<(), PackagesDbError> {
    let mut statement = connection.prepare(check)?;
    let rows: Vec<String> = statement.query_map([], |row| row.get(0))?.collect::<Result<_, _>>()?;
    if rows.len() == 1 && rows.first().is_some_and(|row| row == "ok") {
        Ok(())
    } else {
        Err(PackagesDbError::Integrity)
    }
}

/// Brings a supported database to the terminal schema in one transaction: a failed step keeps the
/// previous version, and a new database gets every table at once.
fn migrate(connection: &mut Connection, version: i64) -> Result<(), PackagesDbError> {
    if version >= PACKAGES_DB_VERSION {
        return Ok(());
    }
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if version == 0 {
        transaction.execute_batch(PACKAGES_SCHEMA)?;
    }
    for step in version.max(1)..PACKAGES_DB_VERSION {
        schema::migrate_step(&transaction, step)?;
        transaction.pragma_update(None, "user_version", step + 1)?;
    }
    transaction.commit()?;
    Ok(())
}

fn new_tx_id(transaction: &Transaction<'_>) -> Result<TxId, PackagesDbError> {
    TxId::parse(transaction.query_row("SELECT lower(hex(randomblob(16)))", [], |row| row.get(0))?)
}

fn package_row(connection: &Connection, key: &PackageKey) -> Result<Option<(i64, bool)>, PackagesDbError> {
    let (scope, scope_key) = scope_columns(&key.scope);
    Ok(connection
        .query_row(
            "SELECT pkg, preinstalled FROM packages WHERE package_id = ?1 AND scope = ?2 AND scope_key = ?3",
            params![key.id.as_str(), scope, scope_key],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)? == 1)),
        )
        .optional()?)
}

fn require_package(transaction: &Transaction<'_>, key: &PackageKey) -> Result<i64, PackagesDbError> {
    package_row(transaction, key)?.map(|(pkg, _)| pkg).ok_or(PackagesDbError::NotInstalled)
}

/// Every connector authorization record, ordered by id.
fn read_connections(connection: &Connection) -> Result<Vec<ConnectionRecord>, PackagesDbError> {
    let mut statement = connection.prepare(
        "SELECT c.connection_id, c.record_json, p.package_id, p.scope, p.scope_key
         FROM connections c LEFT JOIN packages p ON p.pkg = c.pkg ORDER BY c.connection_id",
    )?;
    type Row = (String, String, Option<String>, Option<String>, Option<String>);
    let rows: Vec<Row> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)))?
        .collect::<Result<_, _>>()?;
    rows.into_iter()
        .map(|(connection_id, record_json, id, scope, scope_key)| {
            let package = match (id, scope, scope_key) {
                (Some(id), Some(scope), Some(scope_key)) => Some(PackageKey {
                    id: PackageId::new(id).map_err(|_| PackagesDbError::Integrity)?,
                    scope: install_scope(&scope, scope_key)?,
                }),
                _ => None,
            };
            Ok(ConnectionRecord { connection_id, package, record_json })
        })
        .collect()
}

/// What the user is connected with as the ledger has it at this point of `transaction`.
fn connected(transaction: &Transaction<'_>) -> Result<Connections, PackagesDbError> {
    Ok(Connections::read(read_connections(transaction)?.into_iter().map(|row| (row.package, row.record_json))))
}

/// Inserts `record` for the package of the row `pkg`, or puts it in the place of the one that is there of the same
/// connection. Without a row it is of a package that was removed.
fn put_connection(
    transaction: &Transaction<'_>,
    pkg: Option<i64>,
    record: &ConnectionRecordV1,
) -> Result<(), PackagesDbError> {
    transaction.execute(
        "INSERT INTO connections (connection_id, pkg, record_json) VALUES (?1, ?2, ?3)
         ON CONFLICT (connection_id) DO UPDATE SET pkg = excluded.pkg, record_json = excluded.record_json",
        params![record.id(), pkg, record.to_json()],
    )?;
    Ok(())
}

/// What the parts of the package of the row `pkg` go by.
fn names_of(transaction: &Transaction<'_>, pkg: i64) -> Result<Vec<PartName>, PackagesDbError> {
    let mut statement = transaction.prepare("SELECT entry_id, name FROM components WHERE pkg = ?1")?;
    let names = statement.query_map(params![pkg], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(names.collect::<Result<_, _>>()?)
}

/// Every change after which a part of `package` may go by another name, or be gone, ends with this: it `were` called so
/// before. Without a row the package was removed.
fn void_former_names(
    transaction: &Transaction<'_>,
    (package, pkg): (&PackageKey, Option<i64>),
    were: &[PartName],
    at: UtcTimestamp,
) -> Result<(), PackagesDbError> {
    let now = pkg.map(|pkg| names_of(transaction, pkg)).transpose()?.unwrap_or_default();
    let void = void(package, (were, &now), &connected(transaction)?, at);
    void.iter().try_for_each(|record| put_connection(transaction, pkg, record))
}

fn tombstoned(connection: &Connection, id: &PackageId) -> Result<bool, PackagesDbError> {
    Ok(connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM preinstalled_tombstones WHERE package_id = ?1)",
        params![id.as_str()],
        |row| row.get(0),
    )?)
}

/// Two packages may not own the same component name in one scope with different contents.
fn check_component_conflicts(transaction: &Transaction<'_>) -> Result<(), PackagesDbError> {
    let conflict: bool = transaction.query_row(
        "SELECT EXISTS (SELECT 1 FROM components a JOIN components b
           ON a.scope = b.scope AND a.scope_key = b.scope_key AND a.kind = b.kind AND a.name = b.name AND a.pkg <> b.pkg
           WHERE a.component_digest <> b.component_digest)",
        [],
        |row| row.get(0),
    )?;
    if conflict { Err(PackagesDbError::ComponentConflict) } else { Ok(()) }
}

/// File rows of content no package or host plugin references any more.
fn sweep_package_files(transaction: &Transaction<'_>) -> Result<(), PackagesDbError> {
    transaction.execute(
        "DELETE FROM package_files WHERE content_digest NOT IN (
           SELECT content_digest FROM packages WHERE content_digest IS NOT NULL
           UNION SELECT runtime_digest FROM components WHERE runtime_digest IS NOT NULL)",
        [],
    )?;
    Ok(())
}

fn validate_config(config: &SealedConfig) -> Result<(), PackagesDbError> {
    config.options.values().try_for_each(|value| require_json(value))?;
    config.options.keys().chain(config.secrets.ids()).try_for_each(|name| require_text(name))?;
    Ok(())
}

fn write_config(
    transaction: &Transaction<'_>,
    pkg: i64,
    config: &SealedConfig,
    written: &[(String, String)],
    tx: &str,
) -> Result<(), PackagesDbError> {
    for (key, value) in &config.options {
        transaction.execute(
            "INSERT INTO package_options (pkg, key, value_json) VALUES (?1, ?2, ?3)
             ON CONFLICT (pkg, key) DO UPDATE SET value_json = excluded.value_json",
            params![pkg, key, value],
        )?;
    }
    for (id, path) in written {
        transaction.execute("DELETE FROM package_secrets WHERE pkg = ?1 AND secret_id = ?2", params![pkg, id])?;
        transaction.execute(
            "INSERT INTO package_secrets (pkg, secret_id, credential_path, tx_id) VALUES (?1, ?2, ?3, ?4)",
            params![pkg, id, path, tx],
        )?;
    }
    Ok(())
}

fn declared_secret_ids(manifest_json: &str) -> Result<Option<HashSet<String>>, PackagesDbError> {
    let manifest: serde_json::Value = serde_json::from_str(manifest_json).map_err(|_| PackagesDbError::InvalidInput)?;
    let Some(secrets) = manifest.get("secrets") else { return Ok(None) };
    let serde_json::Value::Array(items) = secrets else { return Err(PackagesDbError::InvalidInput) };
    let mut ids = HashSet::with_capacity(items.len());
    for item in items {
        let id = item.get("id").and_then(serde_json::Value::as_str).ok_or(PackagesDbError::InvalidInput)?;
        require_text(id)?;
        ids.insert(id.to_owned());
    }
    Ok(Some(ids))
}

/// Removes the credentials of the package `pkg` that the version it has from now on does not `keep`.
fn prune_secrets(
    transaction: &Transaction<'_>,
    pkg: i64,
    keep: impl Fn(&String) -> bool,
) -> Result<(), PackagesDbError> {
    let mut statement = transaction.prepare("SELECT DISTINCT secret_id FROM package_secrets WHERE pkg = ?1")?;
    let stored: Vec<String> = statement.query_map(params![pkg], |row| row.get(0))?.collect::<Result<_, _>>()?;
    drop(statement);
    for id in stored.iter().filter(|id| !keep(id)) {
        transaction.execute("DELETE FROM package_secrets WHERE pkg = ?1 AND secret_id = ?2", params![pkg, id])?;
    }
    Ok(())
}

fn validate_install(install: &PackageInstall) -> Result<(), PackagesDbError> {
    require_json(&install.manifest_json)?;
    install.install_metadata_json.as_deref().map_or(Ok(()), require_json)?;
    install.source_key.as_deref().map_or(Ok(()), require_text)?;
    for component in &install.components {
        require_text(&component.name)?;
        require_text(&component.entry_id)?;
        component.policy_resources_json.as_deref().map_or(Ok(()), require_json)?;
    }
    for grant in &install.grants {
        require_text(&grant.capability)?;
        grant.source_key.as_deref().map_or(Ok(()), require_text)?;
    }
    Ok(())
}

/// Removes `path` without following a link it is; a failure other than absence is deferred.
fn remove_tree(path: &Path, cleanup: &mut Cleanup) {
    let result = match fs::symlink_metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return,
        Err(error) => Err(error),
        Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
    };
    match result {
        Ok(()) => cleanup.removed.push(path.to_path_buf()),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => cleanup.deferred.push(path.to_path_buf()),
    }
}

/// Whether a change is under way that no row says anything of yet.
fn is_prepared(connection: &Connection) -> Result<bool, PackagesDbError> {
    let asked = "SELECT EXISTS (SELECT 1 FROM tx_log WHERE state = 'prepared')";
    Ok(connection.query_row(asked, [], |row| row.get(0))?)
}

/// Entries of `dir` (absent reads as empty).
fn entries(dir: &Path) -> Result<Vec<PathBuf>, PackagesDbError> {
    let listing = match fs::read_dir(dir) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(io_error(&error)),
        Ok(listing) => listing,
    };
    listing.map(|entry| entry.map(|entry| entry.path()).map_err(|error| io_error(&error))).collect()
}

/// The name of the file the credential `id` is kept in, as the published store names it
/// (`encodeURIComponent`, and no dot).
fn credential_file(id: &str) -> String {
    let kept = |byte: u8| byte.is_ascii_alphanumeric() || b"-_!~*'()".contains(&byte);
    let named = |byte: u8| if kept(byte) { char::from(byte).to_string() } else { format!("%{byte:02X}") };
    id.bytes().map(named).collect()
}

impl PackagesDb {
    /// Opens (creating owner-only when absent) the ledger of `layout` without a key store:
    /// saving or opening package credentials fails closed with [`StorageFailure::KeyStoreUnavailable`]
    /// / [`SealError::Unavailable`]. Prefer [`open_with_sealer`](Self::open_with_sealer) wherever
    /// package credentials are saved or read.
    pub fn open(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Result<Self, PackagesDbError> {
        Self::open_with_sealer(layout, hardening, Arc::new(UnavailableSealer))
    }

    /// Opens (creating owner-only when absent) the ledger of `layout` with `sealer` for package
    /// credentials, checks an existing database's version and integrity before changing it, switches
    /// it to WAL with full synchronous commits and enforced foreign keys, and brings it to the
    /// published schema.
    ///
    /// The ledger must then [`recover_incomplete_transactions`](Self::recover_incomplete_transactions)
    /// before any change.
    pub fn open_with_sealer(
        layout: &ResolvedDataLayout,
        hardening: Arc<dyn WriteHardening>,
        sealer: Arc<dyn CredentialSealer>,
    ) -> Result<Self, PackagesDbError> {
        let path = layout.path(LayoutKey::PackagesDb).to_path_buf();
        let parent = path.parent().ok_or(PackagesDbError::Storage(StorageFailure::NotAFile))?;
        fs::create_dir_all(parent).map_err(|error| io_error(&error))?;
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => {
                drop(file);
                hardening.restrict_to_owner(&path).map_err(|error| io_error(&error))?;
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(io_error(&error)),
        }
        if !fs::symlink_metadata(&path).map_err(|error| io_error(&error))?.is_file() {
            return Err(PackagesDbError::Storage(StorageFailure::NotAFile));
        }
        let mut connection =
            Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        connection.busy_timeout(BUSY_TIMEOUT)?;
        let version = user_version(&connection)?;
        require_supported(version)?;
        if version > 0 {
            check_on(&connection, QUICK_CHECK)?;
        }
        let mode: String = connection.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(PackagesDbError::Storage(StorageFailure::Other));
        }
        connection.execute_batch("PRAGMA foreign_keys = ON; PRAGMA synchronous = FULL;")?;
        migrate(&mut connection, version)?;
        let db = Self {
            connection: Mutex::new(connection),
            in_flight_tx: Mutex::new(HashSet::new()),
            path,
            staging: layout.path(LayoutKey::Staging).to_path_buf(),
            packages: layout.path(LayoutKey::Packages).to_path_buf(),
            runtime: layout.path(LayoutKey::Runtime).to_path_buf(),
            backups: layout.path(LayoutKey::Backups).to_path_buf(),
            engine_skills: layout.path(LayoutKey::EngineSkills).to_path_buf(),
            package_secrets: layout.path(LayoutKey::PackageSecrets).to_path_buf(),
            hardening,
            sealer,
            recovered: AtomicBool::new(false),
            held: Mutex::new(Some(BTreeSet::new())),
        };
        db.secure_files()?;
        Ok(db)
    }

    /// Opens the ledger of `layout` only when it already exists, without a key store.
    pub fn open_existing(
        layout: &ResolvedDataLayout,
        hardening: Arc<dyn WriteHardening>,
    ) -> Result<Option<Self>, PackagesDbError> {
        Self::open_existing_with_sealer(layout, hardening, Arc::new(UnavailableSealer))
    }

    /// Opens the ledger of `layout` with `sealer` only when it already exists. A data root nobody
    /// has installed into yet has no ledger and nothing to recover; it is created by the first
    /// change ([`open_with_sealer`](Self::open_with_sealer)), so reading a fresh data root writes
    /// nothing.
    pub fn open_existing_with_sealer(
        layout: &ResolvedDataLayout,
        hardening: Arc<dyn WriteHardening>,
        sealer: Arc<dyn CredentialSealer>,
    ) -> Result<Option<Self>, PackagesDbError> {
        match fs::symlink_metadata(layout.path(LayoutKey::PackagesDb)) {
            Ok(_) => Self::open_with_sealer(layout, hardening, sealer).map(Some),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(io_error(&error)),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.connection.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps the database and its WAL companions readable by the current user only.
    fn secure_files(&self) -> Result<(), PackagesDbError> {
        for file in [self.path.clone(), with_suffix(&self.path, "-wal"), with_suffix(&self.path, "-shm")] {
            if file.exists() {
                self.hardening.restrict_to_owner(&file).map_err(|error| io_error(&error))?;
            }
        }
        Ok(())
    }

    fn require_recovered(&self) -> Result<(), PackagesDbError> {
        if self.recovered.load(Ordering::SeqCst) { Ok(()) } else { Err(PackagesDbError::NotRecovered) }
    }

    /// Proof for republishing committed rows from an already-recovered ledger.
    pub(super) fn recovered_proof(&self) -> Result<LedgerCommit, PackagesDbError> {
        self.require_recovered()?;
        Ok(LedgerCommit(()))
    }

    /// Exclusively claims `prepared` and verifies its `tx_log` row is still `prepared` before any
    /// file is sealed or written. A concurrent caller or a reused/committed/aborted handle is
    /// refused with [`PackagesDbError::TransactionState`] without touching the disk.
    fn claim_prepared(&self, prepared: &PreparedTx) -> Result<PreparedTxClaim<'_>, PackagesDbError> {
        let tx_id = prepared.tx_id.as_str().to_owned();
        {
            let mut active = self.in_flight_tx.lock().unwrap_or_else(PoisonError::into_inner);
            if !active.insert(tx_id.clone()) {
                return Err(PackagesDbError::TransactionState);
            }
        }
        let claim = PreparedTxClaim { in_flight: &self.in_flight_tx, tx_id };
        self.immediate(|transaction| {
            let state: Option<String> = transaction
                .query_row("SELECT state FROM tx_log WHERE tx_id = ?1", params![prepared.tx_id.as_str()], |row| {
                    row.get(0)
                })
                .optional()?;
            if state.as_deref() != Some("prepared") {
                return Err(PackagesDbError::TransactionState);
            }
            Ok(())
        })?;
        Ok(claim)
    }

    /// Runs `change` in one `BEGIN IMMEDIATE` transaction; any error rolls everything back.
    fn immediate<T>(
        &self,
        change: impl FnOnce(&Transaction<'_>) -> Result<T, PackagesDbError>,
    ) -> Result<T, PackagesDbError> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let value = change(&transaction)?;
        transaction.commit()?;
        Ok(value)
    }

    /// Commits `change` together with a `committed` journal entry that owes `after`.
    fn commit_with_projection(
        &self,
        op: TxOp,
        after: AfterCommit,
        at: UtcTimestamp,
        change: impl FnOnce(&Transaction<'_>) -> Result<(), PackagesDbError>,
    ) -> Result<CommittedTx, PackagesDbError> {
        self.require_recovered()?;
        let after_json = after.encode()?;
        let tx_id = self.immediate(|transaction| {
            let tx_id = new_tx_id(transaction)?;
            change(transaction)?;
            check_component_conflicts(transaction)?;
            sweep_package_files(transaction)?;
            transaction.execute(
                "INSERT INTO tx_log (tx_id, op, state, after_commit_json, created_at) VALUES (?1, ?2, 'committed', ?3, ?4)",
                params![tx_id.as_str(), op.column(), after_json, iso_utc(at)],
            )?;
            Ok(tx_id)
        })?;
        Ok(CommittedTx { tx_id, staging: None, after, proof: LedgerCommit(()) })
    }

    /// Commits a row-only `change` that owes no projection, journaled directly as `done`.
    fn commit_done<T>(
        &self,
        op: TxOp,
        at: UtcTimestamp,
        change: impl FnOnce(&Transaction<'_>) -> Result<T, PackagesDbError>,
    ) -> Result<T, PackagesDbError> {
        self.require_recovered()?;
        self.immediate(|transaction| {
            let tx_id = new_tx_id(transaction)?;
            let value = change(transaction)?;
            let at = iso_utc(at);
            transaction.execute(
                "INSERT INTO tx_log (tx_id, op, state, created_at, finished_at) VALUES (?1, ?2, 'done', ?3, ?3)",
                params![tx_id.as_str(), op.column(), at],
            )?;
            Ok(value)
        })
    }

    /// Journals a `prepared` transaction and creates its private staging directory. Nothing it will
    /// change is visible until [`install_package_tx`](Self::install_package_tx) commits it.
    pub fn begin(&self, op: TxOp, at: UtcTimestamp) -> Result<PreparedTx, PackagesDbError> {
        self.require_recovered()?;
        let staging_root = self.staging.clone();
        let prepared = self.immediate(|transaction| {
            let tx_id = new_tx_id(transaction)?;
            let staging = staging_root.join(tx_id.as_str());
            transaction.execute(
                "INSERT INTO tx_log (tx_id, op, state, staging_dir, created_at) VALUES (?1, ?2, 'prepared', ?3, ?4)",
                params![tx_id.as_str(), op.column(), path_text(&staging)?, iso_utc(at)],
            )?;
            Ok(PreparedTx { tx_id, staging })
        })?;
        if let Err(error) = fs::create_dir_all(&prepared.staging) {
            self.abort(&prepared, at)?;
            return Err(io_error(&error));
        }
        Ok(prepared)
    }

    /// Commits one install or update in a single `BEGIN IMMEDIATE` transaction: the package row (a
    /// new generation of an existing row), its components and grants, and the journal entry moving to
    /// `committed`. Any failure, including a schema check or a component conflict, rolls all of it back
    /// and leaves the entry `prepared`.
    pub fn install_package_tx(
        &self,
        prepared: &PreparedTx,
        install: &PackageInstall,
        at: UtcTimestamp,
    ) -> Result<CommittedTx, PackagesDbError> {
        self.install_package_with_config_tx(prepared, install, None, at)
    }

    /// Commits one install or update together with optional initial/updated options and sealed
    /// secrets in a single atomic transaction, for a caller nobody waits for: its secrets are sealed here.
    ///
    /// Every secret is written durably into a journaled secret directory before SQLite is
    /// modified, then the package row, components, grants, options, secret references and `tx_log`
    /// commit together in one `BEGIN IMMEDIATE` transaction. A failure or process kill at any step
    /// leaves either both the package and its secrets committed, or neither (and an existing package
    /// untouched with its previous secrets).
    pub fn install_package_with_config_tx(
        &self,
        prepared: &PreparedTx,
        install: &PackageInstall,
        config: Option<&PackageConfig>,
        at: UtcTimestamp,
    ) -> Result<CommittedTx, PackagesDbError> {
        let key = PackageKey { id: install.package_id.clone(), scope: install.scope.install_scope() };
        let config = config.map(|config| self.sealed(&key, config)).transpose()?;
        self.install_package_with_config_tx_inner(
            prepared,
            install,
            config.as_ref(),
            at,
            #[cfg(test)]
            None,
        )
    }

    pub(super) fn install_package_with_config_tx_inner(
        &self,
        prepared: &PreparedTx,
        install: &PackageInstall,
        config: Option<&SealedConfig>,
        at: UtcTimestamp,
        #[cfg(test)] hooks: Option<CommitHooks<'_>>,
    ) -> Result<CommittedTx, PackagesDbError> {
        self.require_recovered()?;
        let _claim = self.claim_prepared(prepared)?;
        validate_install(install)?;
        let declared_secrets = declared_secret_ids(&install.manifest_json)?;
        if let Some(cfg) = config {
            validate_config(cfg)?;
            if let Some(declared) = &declared_secrets
                && cfg.secrets.ids().any(|id| !declared.contains(id))
            {
                return Err(PackagesDbError::InvalidInput);
            }
        }
        if install.preinstalled && tombstoned(&self.lock(), &install.package_id)? {
            return Err(PackagesDbError::Tombstoned);
        }
        let package_key = PackageKey { id: install.package_id.clone(), scope: install.scope.install_scope() };
        let written = match config {
            Some(cfg) => self.stage_secrets(prepared, &package_key, &cfg.secrets)?,
            None => Vec::new(),
        };
        #[cfg(test)]
        if let Some(before) = hooks.as_ref().and_then(|hooks| hooks.before_commit) {
            before(&written);
        }
        let after = AfterCommit::PACKAGE_CHANGE;
        let after_json = after.encode()?;
        let tx = prepared.tx_id.as_str();
        let now = iso_utc(at);
        self.immediate(|transaction| {
            let state: Option<String> = transaction
                .query_row("SELECT state FROM tx_log WHERE tx_id = ?1", params![tx], |row| row.get(0))
                .optional()?;
            if state.as_deref() != Some("prepared") {
                return Err(PackagesDbError::TransactionState);
            }
            if install.preinstalled && tombstoned(transaction, &install.package_id)? {
                return Err(PackagesDbError::Tombstoned);
            }
            let before = definition_of(transaction, install)?;
            let installed = package_row(transaction, &package_key)?;
            let were = installed.map(|(pkg, _)| names_of(transaction, pkg)).transpose()?.unwrap_or_default();
            let pkg = write_package(transaction, install, &now)?;
            write_components(transaction, pkg, install, &now)?;
            check_component_conflicts(transaction)?;
            void_former_names(transaction, (&package_key, Some(pkg)), &were, at)?;
            sweep_package_files(transaction)?;
            if let Some(declared) = &declared_secrets {
                // What the user typed was for who got it then. What comes with this change is for who gets it now.
                let is_now = serde_json::from_str(&install.manifest_json).map_err(|_| PackagesDbError::InvalidInput)?;
                prune_secrets(transaction, pkg, |id| declared.contains(id) && goes_to_the_same(id, &before, &is_now))?;
            }
            if let Some(cfg) = config {
                write_config(transaction, pkg, cfg, &written, tx)?;
            }
            let changed = transaction.execute(
                "UPDATE tx_log SET state = 'committed', after_commit_json = ?2 WHERE tx_id = ?1 AND state = 'prepared'",
                params![tx, after_json],
            )?;
            if changed == 0 {
                return Err(PackagesDbError::TransactionState);
            }
            Ok(())
        })?;
        let committed = CommittedTx {
            tx_id: prepared.tx_id.clone(),
            staging: Some(prepared.staging.clone()),
            after,
            proof: LedgerCommit(()),
        };
        #[cfg(test)]
        if let Some(after_hook) = hooks.as_ref().and_then(|hooks| hooks.after_commit) {
            after_hook(&committed);
        }
        Ok(committed)
    }

    /// Rolls back a prepared transaction: marks it `aborted` before removing its staging and
    /// prepared secret directories, so reusing an already-committed handle touches nothing.
    pub fn abort(&self, prepared: &PreparedTx, at: UtcTimestamp) -> Result<Cleanup, PackagesDbError> {
        let _claim = self.claim_prepared(prepared)?;
        let changed = self.immediate(|transaction| {
            Ok(transaction.execute(
                "UPDATE tx_log SET state = 'aborted', finished_at = ?2 WHERE tx_id = ?1 AND state = 'prepared'",
                params![prepared.tx_id.as_str(), iso_utc(at)],
            )?)
        })?;
        if changed == 0 {
            return Err(PackagesDbError::TransactionState);
        }
        let mut cleanup = Cleanup::default();
        remove_tree(&prepared.staging, &mut cleanup);
        for dir in self.prepared_secrets(&prepared.tx_id)? {
            remove_tree(&dir, &mut cleanup);
        }
        Ok(cleanup)
    }

    /// The folders `tx` was going to write credentials to. One that is not the packages' own is none.
    fn prepared_secrets(&self, tx: &TxId) -> Result<Vec<PathBuf>, PackagesDbError> {
        let named: String = self.lock().query_row(
            "SELECT prepared_secret_dirs_json FROM tx_log WHERE tx_id = ?1",
            params![tx.as_str()],
            |row| row.get(0),
        )?;
        let named: Vec<PathBuf> = serde_json::from_str(&named).map_err(|_| PackagesDbError::Integrity)?;
        let own = |dir: &PathBuf| {
            dir.parent().and_then(Path::parent) == Some(&self.package_secrets) && dir.ends_with(tx.as_str())
        };
        Ok(named.into_iter().filter(own).collect())
    }

    /// Saves what the user set for an installed package, all of it or nothing. What `config` does not name
    /// stays as it is. Its credentials go into a folder of their own, which the journal names before the
    /// first is written: a save that did not commit leaves none behind, and those a save replaced go when
    /// it is [finished](Self::finish). For a caller nobody waits for: its secrets are sealed here.
    pub fn save_package_config(
        &self,
        package: &PackageKey,
        config: &PackageConfig,
        at: UtcTimestamp,
    ) -> Result<CommittedTx, PackagesDbError> {
        self.save_sealed_config(package, &self.sealed(package, config)?, at)
    }

    fn sealed(&self, package: &PackageKey, config: &PackageConfig) -> Result<SealedConfig, PackagesDbError> {
        let secrets = self.secret_seal_plan(package.clone(), config.secrets.clone()).run()?;
        Ok(SealedConfig { options: config.options.clone(), secrets })
    }

    /// [`Self::save_package_config`] of what is sealed already: it asks nobody.
    pub fn save_sealed_config(
        &self,
        package: &PackageKey,
        config: &SealedConfig,
        at: UtcTimestamp,
    ) -> Result<CommittedTx, PackagesDbError> {
        validate_config(config)?;
        let prepared = self.begin(TxOp::SaveConfig, at)?;
        let saved = self.save_prepared_config(&prepared, package, config, at);
        if saved.is_err() {
            self.abort(&prepared, at)?;
        }
        saved
    }

    /// Prepares a lock-free batch that reads and opens `items` from this ledger's package-secret
    /// store under its sealer without holding the extensions host lock.
    pub fn secret_open_plan(&self, items: Vec<SecretNeed>) -> SecretOpenPlan {
        SecretOpenPlan { sealer: Arc::clone(&self.sealer), store: self.package_secrets.clone(), items }
    }

    /// The other way round: prepares `secrets`, which `package` is given, to be sealed under its sealer without
    /// holding the extensions host lock.
    pub fn secret_seal_plan(&self, package: PackageKey, secrets: BTreeMap<String, Redacted<String>>) -> SecretSealPlan {
        SecretSealPlan { sealer: Arc::clone(&self.sealer), package, secrets }
    }

    /// Opens a sealed package credential file, checking that the authenticated payload belongs to
    /// `package` (id and scope) and `secret_id` under the package-secret purpose. Unsealed bytes,
    /// foreign envelopes (account, wallet, another package, scope or entry), and tampered envelopes
    /// fail closed with [`SealError::Unreadable`].
    pub fn open_secret(
        &self,
        package: &PackageKey,
        secret_id: &str,
        bytes: &[u8],
    ) -> Result<Redacted<String>, SealError> {
        open_secrets_with(self.sealer.as_ref(), &[(package, secret_id, bytes)])?
            .into_iter()
            .next()
            .unwrap_or(Err(SealError::Unreadable))
    }

    /// Journals the prepared secret folder in `tx_log` and writes every file of `secrets`, which were sealed for
    /// `package` and no other, durably before SQLite commits. A crash after this step leaves only sealed
    /// bytes on disk, which recovery cleans up without disturbing any earlier committed state.
    fn stage_secrets(
        &self,
        prepared: &PreparedTx,
        package: &PackageKey,
        secrets: &SealedSecrets,
    ) -> Result<Vec<(String, String)>, PackagesDbError> {
        if secrets.is_empty() {
            return Ok(Vec::new());
        }
        if secrets.package.as_ref() != Some(package) {
            return Err(PackagesDbError::InvalidInput);
        }
        let tx = prepared.tx_id.as_str();
        let own = self.package_secrets.join(package_folder(package.project(), package.id.as_str())).join(tx);
        let dirs = serde_json::to_string(&[path_text(&own)?]).map_err(|_| PackagesDbError::InvalidInput)?;
        let changed = self.immediate(|transaction| {
            Ok(transaction.execute(
                "UPDATE tx_log SET prepared_secret_dirs_json = ?2 WHERE tx_id = ?1 AND state = 'prepared'",
                params![tx, dirs],
            )?)
        })?;
        if changed == 0 {
            return Err(PackagesDbError::TransactionState);
        }
        let mut written = Vec::with_capacity(secrets.secrets.len());
        for (id, secret) in &secrets.secrets {
            let file = own.join(credential_file(id));
            write_durable(&file, &secret.file, Confidentiality::OwnerOnly, self.hardening.as_ref()).map_err(
                |failure| {
                    PackagesDbError::Storage(match failure {
                        MutationFailure::Definite { error } => error,
                        // Nothing names the file yet, so it is written anew under the next save.
                        MutationFailure::Ambiguous { .. } => StorageFailure::Other,
                    })
                },
            )?;
            written.push((id.clone(), path_text(&file)?.to_owned()));
        }
        Ok(written)
    }

    /// Stages the sealed secret files of a prepared config save for an already-installed package.
    fn stage_prepared_config(
        &self,
        prepared: &PreparedTx,
        package: &PackageKey,
        config: &SealedConfig,
    ) -> Result<Vec<(String, String)>, PackagesDbError> {
        if package_row(&self.lock(), package)?.is_none() {
            return Err(PackagesDbError::NotInstalled);
        }
        self.stage_secrets(prepared, package, &config.secrets)
    }

    fn save_prepared_config(
        &self,
        prepared: &PreparedTx,
        package: &PackageKey,
        config: &SealedConfig,
        at: UtcTimestamp,
    ) -> Result<CommittedTx, PackagesDbError> {
        let _claim = self.claim_prepared(prepared)?;
        let tx = prepared.tx_id.as_str();
        let written = self.stage_prepared_config(prepared, package, config)?;
        let after = AfterCommit::PACKAGE_CHANGE;
        let after_json = after.encode()?;
        self.immediate(|transaction| {
            let pkg = require_package(transaction, package)?;
            write_config(transaction, pkg, config, &written, tx)?;
            transaction.execute("UPDATE packages SET updated_at = ?2 WHERE pkg = ?1", params![pkg, iso_utc(at)])?;
            let changed = transaction.execute(
                "UPDATE tx_log SET state = 'committed', after_commit_json = ?2 WHERE tx_id = ?1 AND state = 'prepared'",
                params![tx, after_json],
            )?;
            if changed == 0 { Err(PackagesDbError::TransactionState) } else { Ok(()) }
        })?;
        let (tx_id, staging) = (prepared.tx_id.clone(), Some(prepared.staging.clone()));
        Ok(CommittedTx { tx_id, staging, after, proof: LedgerCommit(()) })
    }

    /// Marks a committed transaction `done` once its projections are published, removes its staging
    /// directory and, when it owes it, unreferenced content.
    pub fn finish(&self, committed: CommittedTx, at: UtcTimestamp) -> Result<Cleanup, PackagesDbError> {
        let changed = self.immediate(|transaction| {
            Ok(transaction.execute(
                "UPDATE tx_log SET state = 'done', finished_at = ?2 WHERE tx_id = ?1 AND state = 'committed'",
                params![committed.tx_id.as_str(), iso_utc(at)],
            )?)
        })?;
        if changed == 0 {
            return Err(PackagesDbError::TransactionState);
        }
        let mut cleanup = Cleanup::default();
        if let Some(staging) = &committed.staging {
            remove_tree(staging, &mut cleanup);
        }
        if committed.after.collect_garbage {
            cleanup.absorb(self.collect_garbage()?);
        }
        Ok(cleanup)
    }

    /// Startup recovery (AC-14): every `prepared` entry is rolled back (its staging removed, the entry
    /// `aborted`), every `committed` entry is returned to republish its projections, and staging or
    /// content directories no live entry or committed row references are removed. Changes are refused
    /// until this has run.
    pub fn recover_incomplete_transactions(&self, at: UtcTimestamp) -> Result<RecoveryReport, PackagesDbError> {
        let mut aborted = Vec::new();
        let mut pending = Vec::new();
        let mut cleanup = Cleanup::default();
        for left in self.left_over()? {
            match left {
                LeftOverTx::Prepared(prepared) => {
                    cleanup.absorb(self.abort(&prepared, at)?);
                    aborted.push(prepared.tx_id);
                }
                LeftOverTx::Committed(committed) => pending.push(committed),
            }
        }
        cleanup.absorb(self.collect_garbage()?);
        self.secure_files()?;
        self.recovered.store(true, Ordering::SeqCst);
        Ok(RecoveryReport { aborted, pending, cleanup, proof: LedgerCommit(()) })
    }

    /// The changes that are committed while what they are published in is not: the journal is where that is kept, for
    /// the next publication as for the next start.
    pub(super) fn owed(&self) -> Result<Vec<CommittedTx>, PackagesDbError> {
        let left = self.left_over()?.into_iter();
        Ok(left
            .filter_map(|left| match left {
                LeftOverTx::Committed(committed) => Some(committed),
                LeftOverTx::Prepared(_) => None,
            })
            .collect())
    }

    /// The journal entries that are not done, the oldest first.
    fn left_over(&self) -> Result<Vec<LeftOverTx>, PackagesDbError> {
        let rows: Vec<(String, String, Option<String>, String)> = {
            let connection = self.lock();
            let mut statement = connection.prepare(
                "SELECT tx_id, state, staging_dir, after_commit_json FROM tx_log
                 WHERE state IN ('prepared', 'committed') ORDER BY rowid",
            )?;
            statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))?
                .collect::<Result<_, _>>()?
        };
        let mut found = Vec::new();
        for (id, state, staging_dir, after_json) in rows {
            let tx_id = TxId::parse(id)?;
            let expected = self.staging.join(tx_id.as_str());
            if staging_dir.as_deref().is_some_and(|dir| Path::new(dir) != expected) {
                return Err(PackagesDbError::Integrity);
            }
            let tx_state = if state == "prepared" {
                IncompleteTxState::Prepared
            } else {
                let after = AfterCommit::decode(&after_json)?;
                IncompleteTxState::Committed {
                    runtime_snapshot: after.runtime_snapshot,
                    collect_garbage: after.collect_garbage,
                }
            };
            found.push(match decide_left_over_tx(tx_state) {
                LeftOverAction::Undo => LeftOverTx::Prepared(PreparedTx { tx_id, staging: expected }),
                LeftOverAction::Finish { republish, sweep } => LeftOverTx::Committed(CommittedTx {
                    tx_id,
                    staging: staging_dir.map(PathBuf::from),
                    after: AfterCommit { runtime_snapshot: republish, collect_garbage: sweep },
                    proof: LedgerCommit(()),
                }),
            });
        }
        Ok(found)
    }

    /// `contents` stay from now on though no row references them, as somebody still goes by them.
    pub(super) fn hold(&self, contents: Contents) {
        *self.held.lock().unwrap_or_else(PoisonError::into_inner) = contents;
    }

    /// What lies here of packages; `None` while a change is prepared, whose content no row names yet.
    pub fn kept_content(&self) -> Result<Option<KeptContent>, PackagesDbError> {
        let found = self.unneeded(&self.lock())?;
        Ok(found.map(|found| KeptContent { all: found.all, unneeded: found.content.len() }))
    }

    /// Removes what no package needs any more, and says what is left.
    pub fn free_content(&self) -> Result<Option<KeptContent>, PackagesDbError> {
        let connection = self.lock();
        Ok(self.unneeded(&connection)?.map(|found| found.remove().0))
    }

    /// Removes staging directories of no live transaction, and content trees and credentials no committed row
    /// references. Skipped while any transaction is prepared, because its staged content is not yet
    /// referenced by a committed row.
    fn collect_garbage(&self) -> Result<Cleanup, PackagesDbError> {
        let connection = self.lock();
        Ok(self.unneeded(&connection)?.map(|found| found.remove().1).unwrap_or_default())
    }

    /// What nobody needs of what lies here; `None` while a change is prepared.
    fn unneeded(&self, connection: &Connection) -> Result<Option<Unneeded>, PackagesDbError> {
        if is_prepared(connection)? {
            return Ok(None);
        }
        let (all, content) = self.content(connection)?;
        let beside = [self.left_staging(connection)?, self.left_credentials(connection)?].concat();
        Ok(Some(Unneeded { all, content, beside }))
    }

    /// How many content trees there are, and those that no committed row references and nobody still goes by.
    fn content(&self, connection: &Connection) -> Result<(usize, Vec<PathBuf>), PackagesDbError> {
        let live_content: Vec<String> = connection
            .prepare(
                "SELECT content_digest FROM packages WHERE content_digest IS NOT NULL
                 UNION SELECT runtime_digest FROM components WHERE runtime_digest IS NOT NULL",
            )?
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let live_hex: Vec<String> = live_content
            .iter()
            .map(|digest| parse_digest(digest).map(|digest| digest.to_hex()))
            .collect::<Result<_, _>>()?;
        let held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut all, mut unneeded) = (0, Vec::new());
        for root in [&self.packages, &self.runtime] {
            for entry in entries(root)? {
                all += 1;
                let name = entry.file_name().and_then(|name| name.to_str()).unwrap_or_default();
                let is_held = held.as_ref().is_none_or(|held| held.contains(name));
                if !is_held && !live_hex.iter().any(|hex| hex == name) {
                    unneeded.push(entry);
                }
            }
        }
        Ok((all, unneeded))
    }

    /// The staging directories of no live transaction.
    fn left_staging(&self, connection: &Connection) -> Result<Vec<PathBuf>, PackagesDbError> {
        let live: Vec<String> = connection
            .prepare("SELECT staging_dir FROM tx_log WHERE state = 'committed' AND staging_dir IS NOT NULL")?
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut left = entries(&self.staging)?;
        left.retain(|entry| !live.iter().any(|dir| Path::new(dir) == entry));
        Ok(left)
    }

    /// The credentials no committed row references. A key that was replaced or removed goes at once, whoever still has
    /// the package it was for.
    fn left_credentials(&self, connection: &Connection) -> Result<Vec<PathBuf>, PackagesDbError> {
        let live_secrets: Vec<String> = connection
            .prepare("SELECT credential_path FROM package_secrets")?
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let live: HashSet<&Path> = live_secrets.iter().map(Path::new).collect();
        let is_folder = |path: &Path| fs::symlink_metadata(path).is_ok_and(|found| found.is_dir());
        let mut left = Vec::new();
        for package in entries(&self.package_secrets)?.iter().filter(|package| is_folder(package)) {
            for entry in entries(package)? {
                if !live.iter().any(|path| path.starts_with(&entry)) {
                    left.push(entry);
                } else if is_folder(&entry) {
                    left.extend(entries(&entry)?.into_iter().filter(|file| !live.contains(file.as_path())));
                }
            }
        }
        Ok(left)
    }

    /// Turns a package on or off; the runtime snapshot must then be republished.
    pub fn set_package_enabled_tx(
        &self,
        package: &PackageKey,
        enabled: bool,
        at: UtcTimestamp,
    ) -> Result<CommittedTx, PackagesDbError> {
        self.commit_with_projection(TxOp::SetState, AfterCommit::SNAPSHOT_ONLY, at, |transaction| {
            let (scope, scope_key) = scope_columns(&package.scope);
            let changed = transaction.execute(
                "UPDATE packages SET desired_state = ?4, updated_at = ?5
                 WHERE package_id = ?1 AND scope = ?2 AND scope_key = ?3",
                params![
                    package.id.as_str(),
                    scope,
                    scope_key,
                    DesiredState::from_enabled(enabled).column(),
                    iso_utc(at)
                ],
            )?;
            if changed == 0 { Err(PackagesDbError::NotInstalled) } else { Ok(()) }
        })
    }

    /// Turns the component `entry` of a package on or off, and the package as `package_enabled` says. Host code
    /// follows its consent and its crashes: it goes on here only with both in order.
    pub fn set_component_enabled_tx(
        &self,
        package: &PackageKey,
        entry: &str,
        enabled: bool,
        package_enabled: bool,
        at: UtcTimestamp,
    ) -> Result<CommittedTx, PackagesDbError> {
        self.commit_with_projection(TxOp::SetState, AfterCommit::SNAPSHOT_ONLY, at, |transaction| {
            let (pkg, _) = package_row(transaction, package)?.ok_or(PackagesDbError::NotInstalled)?;
            let changed = transaction.execute(
                "UPDATE components SET enabled = ?3 WHERE pkg = ?1 AND entry_id = ?2
                 AND (?3 = 0 OR tripped_at IS NULL)
                 AND (?3 = 0 OR kind <> 'opencode-plugin' OR EXISTS (
                   SELECT 1 FROM grants WHERE grants.pkg = ?1 AND capability = 'host-code'))",
                params![pkg, entry, i64::from(enabled)],
            )?;
            if changed == 0 {
                return Err(PackagesDbError::NotInstalled);
            }
            let state = DesiredState::from_enabled(package_enabled).column();
            let set = "UPDATE packages SET desired_state = ?2, updated_at = ?3 WHERE pkg = ?1 AND desired_state <> ?2";
            transaction.execute(set, params![pkg, state, iso_utc(at)])?;
            Ok(())
        })
    }

    /// Has each of the `renamed` components go by its other name from now on, whichever packages they are of, with
    /// nobody signed in to them. All of it is there after that, or nothing.
    pub fn rename_components_tx(&self, renamed: &[Renamed], at: UtcTimestamp) -> Result<CommittedTx, PackagesDbError> {
        self.commit_with_projection(TxOp::SetState, AfterCommit::SNAPSHOT_ONLY, at, |transaction| {
            for renamed in renamed.chunk_by(|one, next| one.package == next.package) {
                let package = &renamed[0].package;
                let pkg = require_package(transaction, package)?;
                let were = names_of(transaction, pkg)?;
                for Renamed { part, name, .. } in renamed {
                    let set = "UPDATE components SET name = ?3 WHERE pkg = ?1 AND entry_id = ?2";
                    if transaction.execute(set, params![pkg, part, name])? == 0 {
                        return Err(PackagesDbError::NotInstalled);
                    }
                }
                transaction.execute("UPDATE packages SET updated_at = ?2 WHERE pkg = ?1", params![pkg, iso_utc(at)])?;
                void_former_names(transaction, (package, Some(pkg)), &were, at)?;
            }
            Ok(())
        })
    }

    /// Removes a package with its components, grants, options, secret references and attempts, and ends the sign-ins
    /// with its connectors. A preinstalled package leaves a tombstone so a later seed or upgrade does not install it
    /// again.
    pub fn uninstall_package_tx(&self, package: &PackageKey, at: UtcTimestamp) -> Result<CommittedTx, PackagesDbError> {
        self.commit_with_projection(TxOp::Uninstall, AfterCommit::PACKAGE_CHANGE, at, |transaction| {
            let (pkg, preinstalled) = package_row(transaction, package)?.ok_or(PackagesDbError::NotInstalled)?;
            let were = names_of(transaction, pkg)?;
            transaction.execute("DELETE FROM packages WHERE pkg = ?1", params![pkg])?;
            void_former_names(transaction, (package, None), &were, at)?;
            if preinstalled {
                transaction.execute(
                    "INSERT INTO preinstalled_tombstones (package_id, uninstalled_at) VALUES (?1, ?2)
                     ON CONFLICT (package_id) DO UPDATE SET uninstalled_at = excluded.uninstalled_at",
                    params![package.id.as_str(), iso_utc(at)],
                )?;
            }
            Ok(())
        })
    }

    /// Records the user's decision about a project's own extensions; the runtime snapshot carries trust.
    pub fn record_project_trust_tx(&self, trust: &ProjectTrustRecord) -> Result<CommittedTx, PackagesDbError> {
        self.commit_with_projection(TxOp::SaveConfig, AfterCommit::SNAPSHOT_ONLY, trust.decided_at, |transaction| {
            transaction.execute(
                "INSERT INTO project_trust (scope_key, project_path, decision, decided_at, prompt_version)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (scope_key) DO UPDATE SET project_path = excluded.project_path,
                   decision = excluded.decision, decided_at = excluded.decided_at,
                   prompt_version = excluded.prompt_version",
                params![
                    trust.project.as_str(),
                    trust.path.as_str(),
                    trust.decision.column(),
                    iso_utc(trust.decided_at),
                    trust.prompt_version
                ],
            )?;
            Ok(())
        })
    }

    /// Records consent to a remote MCP skill's exact content. A row-only ledger write without a journal
    /// entry, like the published store's consent writes.
    pub fn record_mcp_skill_consent_tx(
        &self,
        key: &SkillConsentKey,
        content: &Sha256Digest,
        at: UtcTimestamp,
    ) -> Result<(), PackagesDbError> {
        self.require_recovered()?;
        require_text(&key.server_key)?;
        require_text(&key.skill_id)?;
        let (scope, scope_key) = key.scope.columns();
        self.immediate(|transaction| {
            transaction.execute(
                "INSERT INTO mcp_skill_consents (scope, scope_key, server_key, skill_id, content_sha256, granted_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (scope, scope_key, server_key, skill_id) DO UPDATE SET
                   content_sha256 = excluded.content_sha256, granted_at = excluded.granted_at",
                params![scope, scope_key, key.server_key, key.skill_id, content.to_hex(), iso_utc(at)],
            )?;
            Ok(())
        })
    }

    /// Stores what `change` makes of the user's connections, all of it or nothing. It is given those the ledger has in
    /// this very transaction, with what the `part` of `package` is called there, if that is installed: what somebody read
    /// before says nothing of either. A record outlives the package it is of.
    pub fn change_connections_tx(
        &self,
        (package, part): (&PackageKey, &str),
        at: UtcTimestamp,
        change: impl FnOnce(&Connections, Option<&str>) -> Vec<ConnectionRecordV1>,
    ) -> Result<(), PackagesDbError> {
        self.commit_done(TxOp::SaveConfig, at, |transaction| {
            let pkg = package_row(transaction, package)?.map(|(pkg, _)| pkg);
            let names = pkg.map(|pkg| names_of(transaction, pkg)).transpose()?.unwrap_or_default();
            let named = names.iter().find(|(own, _)| own == part).map(|(_, name)| name.as_str());
            let changed = change(&connected(transaction)?, named);
            changed.iter().try_for_each(|record| put_connection(transaction, pkg, record))
        })
    }

    /// Takes back every credential the packages were given and every authorization of their connectors. The
    /// packages and what else is set for them stay. The files of the credentials go when it is
    /// [finished](Self::finish).
    pub fn forget_credentials_tx(&self, at: UtcTimestamp) -> Result<CommittedTx, PackagesDbError> {
        self.commit_with_projection(TxOp::SaveConfig, AfterCommit::PACKAGE_CHANGE, at, |transaction| {
            transaction.execute("DELETE FROM package_secrets", [])?;
            transaction.execute("DELETE FROM connections", [])?;
            Ok(())
        })
    }

    /// Saves what the user changed about the abilities of the engine, a JSON document of the extensions domain.
    pub fn save_builtin_policy_tx(&self, policy_json: &str, at: UtcTimestamp) -> Result<(), PackagesDbError> {
        require_json(policy_json)?;
        self.commit_done(TxOp::SaveConfig, at, |transaction| {
            transaction.execute(
                "INSERT INTO builtin_governance (id, policy_json, updated_at) VALUES (1, ?1, ?2)
                 ON CONFLICT (id) DO UPDATE SET policy_json = excluded.policy_json, updated_at = excluded.updated_at",
                params![policy_json, iso_utc(at)],
            )?;
            Ok(())
        })
    }

    /// Records that a host-code attempt began.
    pub fn record_host_code_attempt_tx(&self, attempt: &HostCodeAttemptRecord) -> Result<(), PackagesDbError> {
        require_text(&attempt.entry_id)?;
        let generation = to_i64(attempt.generation.get())?;
        self.commit_done(TxOp::HostCodeAttempt, attempt.started_at, |transaction| {
            let pkg = require_package(transaction, &attempt.package)?;
            transaction.execute(
                "INSERT INTO host_code_attempts
                   (attempt_id, pkg, entry_id, directory, engine_generation, runtime_digest, started_at, phase)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    attempt.attempt.as_str(),
                    pkg,
                    attempt.entry_id,
                    attempt.directory.as_str(),
                    generation,
                    digest_text(attempt.runtime.digest()),
                    iso_utc(attempt.started_at),
                    attempt.phase.column()
                ],
            )?;
            Ok(())
        })
    }

    /// Records the next phase of an attempt that began. One that has ended stays so, and one whose package was removed
    /// is of nothing that is installed, not even where the package is there again.
    pub fn record_host_code_phase_tx(
        &self,
        attempt: &HostCodeAttemptId,
        phase: HostCodePhase,
        at: UtcTimestamp,
    ) -> Result<(), PackagesDbError> {
        self.commit_done(TxOp::HostCodeAttempt, at, |transaction| {
            let known = transaction.execute(
                "UPDATE host_code_attempts
                 SET phase = CASE WHEN phase IN ('importing','active','healthy') THEN ?2 ELSE phase END
                 WHERE attempt_id = ?1",
                params![attempt.as_str(), phase.column()],
            )?;
            if known == 0 { Err(PackagesDbError::NotInstalled) } else { Ok(()) }
        })
    }

    /// The host-code attempts the ledger has under way: still importing, or active and not healthy yet. Those of an
    /// engine that was to end are not among them.
    pub fn host_code_attempts_under_way(&self) -> Result<Vec<HostCodeAttemptRecord>, PackagesDbError> {
        type Package = (String, String, String);
        type Row = (String, Package, String, String, i64, String, String);
        let connection = self.lock();
        let mut statement = connection.prepare(
            "SELECT a.attempt_id, p.package_id, p.scope, p.scope_key, a.entry_id, a.directory, a.engine_generation,
               a.runtime_digest, a.started_at
             FROM host_code_attempts a JOIN packages p ON p.pkg = a.pkg
             WHERE a.phase = ?1 ORDER BY a.started_at, a.attempt_id",
        )?;
        let mut under_way = Vec::new();
        for phase in [HostCodePhase::Importing, HostCodePhase::Active] {
            let rows: Vec<Row> = statement
                .query_map(params![phase.column()], |row| {
                    let package = (row.get(1)?, row.get(2)?, row.get(3)?);
                    Ok((row.get(0)?, package, row.get(4)?, row.get(5)?, row.get(6)?, row.get(7)?, row.get(8)?))
                })?
                .collect::<Result<_, _>>()?;
            for (attempt, (id, scope, scope_key), entry_id, directory, generation, runtime, started_at) in rows {
                let generation = u64::try_from(generation).map_err(|_| PackagesDbError::Integrity)?;
                under_way.push(HostCodeAttemptRecord {
                    attempt: HostCodeAttemptId::new(attempt).map_err(|_| PackagesDbError::Integrity)?,
                    package: PackageKey {
                        id: PackageId::new(id).map_err(|_| PackagesDbError::Integrity)?,
                        scope: install_scope(&scope, scope_key)?,
                    },
                    entry_id,
                    directory: CanonicalDirectory::new(directory).map_err(|_| PackagesDbError::Integrity)?,
                    generation: EngineGeneration::new(generation),
                    runtime: ContentDigest::new(parse_digest(&runtime)?),
                    started_at: parse_iso_utc(&started_at).ok_or(PackagesDbError::Integrity)?,
                    phase,
                });
            }
        }
        Ok(under_way)
    }

    /// Quarantines a package's host code durably, mirroring the published supervisor: its host plugin
    /// components are tripped (reason, time, one more counted crash) and disabled, and the named attempts
    /// still live are marked `failed`. A component already tripped keeps its first trip. The runtime
    /// snapshot must then be republished, so the engine stops loading it; after a restart
    /// [`load_quarantined_packages`](Self::load_quarantined_packages) reads the same set back. `None` when
    /// there is nothing to hold back: the package is gone, or what is installed by now runs no code.
    pub fn record_host_code_quarantine_tx(&self, trip: &Trip) -> Result<Option<CommittedTx>, PackagesDbError> {
        let host_plugin = LedgerComponentKind::HostPlugin.word();
        let (op, after) = (TxOp::HostCodeQuarantine, AfterCommit::SNAPSHOT_ONLY);
        let held = self.commit_with_projection(op, after, trip.at, |transaction| {
            let pkg = require_package(transaction, &trip.package)?;
            let has_host_code: bool = transaction.query_row(
                "SELECT EXISTS (SELECT 1 FROM components WHERE pkg = ?1 AND kind = ?2)",
                params![pkg, host_plugin],
                |row| row.get(0),
            )?;
            if !has_host_code {
                return Err(PackagesDbError::NotInstalled);
            }
            transaction.execute(
                "UPDATE components SET enabled = 0, tripped_at = ?3, trip_reason = ?4, crash_count = crash_count + 1
                 WHERE pkg = ?1 AND kind = ?2 AND tripped_at IS NULL",
                params![pkg, host_plugin, iso_utc(trip.at), trip_column(trip.reason)],
            )?;
            for attempt in &trip.attempts {
                transaction.execute(
                    "UPDATE host_code_attempts SET phase = 'failed'
                     WHERE attempt_id = ?1 AND pkg = ?2 AND phase IN ('importing','active','healthy')",
                    params![attempt.as_str(), pkg],
                )?;
            }
            Ok(())
        });
        match held {
            Err(PackagesDbError::NotInstalled) => Ok(None),
            held => held.map(Some),
        }
    }

    /// Lets a quarantined package's host code load again (the published retry): its host plugin
    /// components are untripped and enabled, and the package is enabled. The crash count is kept.
    pub fn clear_host_code_quarantine_tx(
        &self,
        package: &PackageKey,
        at: UtcTimestamp,
    ) -> Result<CommittedTx, PackagesDbError> {
        let host_plugin = LedgerComponentKind::HostPlugin.word();
        self.commit_with_projection(TxOp::HostCodeRetry, AfterCommit::SNAPSHOT_ONLY, at, |transaction| {
            let pkg = require_package(transaction, package)?;
            transaction.execute(
                "UPDATE components SET tripped_at = NULL, trip_reason = NULL, enabled = 1 WHERE pkg = ?1 AND kind = ?2",
                params![pkg, host_plugin],
            )?;
            transaction.execute(
                "UPDATE packages SET desired_state = ?2, updated_at = ?3 WHERE pkg = ?1",
                params![pkg, DesiredState::Enabled.column(), iso_utc(at)],
            )?;
            Ok(())
        })
    }

    /// Every package whose host code is quarantined, in install order: the set a restarted supervisor
    /// starts from. A package is quarantined while any of its host plugin components is tripped; its
    /// earliest trip is reported.
    pub fn load_quarantined_packages(&self) -> Result<Vec<StoredQuarantine>, PackagesDbError> {
        let connection = self.lock();
        let mut statement = connection.prepare(
            "SELECT p.package_id, p.scope, p.scope_key, c.trip_reason, c.tripped_at, c.crash_count
             FROM packages p JOIN components c ON c.pkg = p.pkg
             WHERE c.kind = ?1 AND c.tripped_at IS NOT NULL
             ORDER BY p.pkg, c.tripped_at, c.entry_id",
        )?;
        type Row = (String, String, String, String, String, i64);
        let rows: Vec<Row> = statement
            .query_map(params![LedgerComponentKind::HostPlugin.word()], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?))
            })?
            .collect::<Result<_, _>>()?;
        let mut quarantined: Vec<StoredQuarantine> = Vec::new();
        for (id, scope, scope_key, reason, tripped_at, crash_count) in rows {
            let package = PackageKey {
                id: PackageId::new(id).map_err(|_| PackagesDbError::Integrity)?,
                scope: install_scope(&scope, scope_key)?,
            };
            if quarantined.iter().any(|known| known.package == package) {
                continue;
            }
            quarantined.push(StoredQuarantine {
                package,
                reason: trip_from_column(&reason).ok_or(PackagesDbError::Integrity)?,
                tripped_at: parse_iso_utc(&tripped_at).ok_or(PackagesDbError::Integrity)?,
                crash_count: u32::try_from(crash_count).map_err(|_| PackagesDbError::Integrity)?,
            });
        }
        Ok(quarantined)
    }

    /// Records the durable high-water mark of a verified catalog trust document. A lower sequence, or the
    /// same sequence with other bytes, is a rollback and writes nothing; the same signed bytes verified
    /// again keep their first durable receipt.
    pub fn update_channel_state_tx(&self, record: &ChannelStateRecord) -> Result<ChannelUpdate, PackagesDbError> {
        require_text(&record.document)?;
        if record.document.starts_with("channel:") != record.target.is_some() {
            return Err(PackagesDbError::InvalidInput);
        }
        if let Some(target) = &record.target {
            require_text(&target.catalog_version)?;
        }
        let sequence = to_i64(record.sequence)?;
        let sha256 = record.sha256.to_hex();
        let expires = iso_utc(record.expires);
        let target_version = record.target.as_ref().map(|target| target.catalog_version.clone());
        let target_sha = record.target.as_ref().map(|target| target.sha256.to_hex());
        self.require_recovered()?;
        self.immediate(|transaction| {
            type Prior = (i64, String, String, Option<String>, Option<String>);
            let prior: Option<Prior> = transaction
                .query_row(
                    "SELECT sequence, sha256, expires, catalog_version, target_sha256 FROM channel_state WHERE document = ?1",
                    params![record.document],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
                )
                .optional()?;
            if let Some((prior_sequence, prior_sha, prior_expires, prior_version, prior_target)) = &prior {
                if sequence < *prior_sequence || (sequence == *prior_sequence && sha256 != *prior_sha) {
                    return Err(PackagesDbError::ChannelRollback);
                }
                if sequence == *prior_sequence
                    && expires == *prior_expires
                    && target_version == *prior_version
                    && target_sha == *prior_target
                {
                    return Ok(ChannelUpdate::Unchanged);
                }
            }
            transaction.execute(
                "INSERT INTO channel_state (document, sequence, sha256, expires, verified_at, catalog_version, target_sha256)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT (document) DO UPDATE SET sequence = excluded.sequence, sha256 = excluded.sha256,
                   expires = excluded.expires, verified_at = excluded.verified_at,
                   catalog_version = excluded.catalog_version, target_sha256 = excluded.target_sha256",
                params![
                    record.document,
                    sequence,
                    sha256,
                    expires,
                    iso_utc(record.verified_at),
                    target_version,
                    target_sha
                ],
            )?;
            Ok(ChannelUpdate::Advanced)
        })
    }

    /// Every committed package with its components, in install order.
    pub fn installed_packages(&self) -> Result<Vec<LedgerPackage>, PackagesDbError> {
        let connection = self.lock();
        read_packages(&connection)
    }

    /// The extensions domain's snapshot of every committed package, in install order.
    pub fn extension_snapshot(&self) -> Result<codepuppy_extensions::Snapshot, PackagesDbError> {
        let installed = self.installed_packages()?.iter().map(LedgerPackage::installed_package).collect();
        Ok(codepuppy_extensions::Snapshot { installed })
    }

    /// Whether the user removed the preinstalled package `id`.
    pub fn is_tombstoned(&self, id: &PackageId) -> Result<bool, PackagesDbError> {
        tombstoned(&self.lock(), id)
    }

    /// The version of the installed `package`, which is empty for one that names none. `None` for one that is not
    /// installed.
    pub fn installed_version(&self, package: &PackageKey) -> Result<Option<String>, PackagesDbError> {
        Ok(self.definition_text(package, "$.version")?.map(Option::unwrap_or_default))
    }

    /// The text at `path` in the definition of the installed `package`, if it is installed and has one there.
    fn definition_text(&self, package: &PackageKey, path: &str) -> Result<Option<Option<String>>, PackagesDbError> {
        let connection = self.lock();
        let Some((pkg, _)) = package_row(&connection, package)? else { return Ok(None) };
        let text = "SELECT json_extract(manifest_json, ?2) FROM packages WHERE pkg = ?1";
        Ok(Some(connection.query_row(text, params![pkg, path], |row| row.get(0))?))
    }

    /// The programs of the user the installed `package` says it needs. None for one that is not installed.
    pub fn programs_needed_by(&self, package: &PackageKey) -> Result<Vec<String>, PackagesDbError> {
        let named = self.definition_text(package, "$.presentation.runtimeDep")?.flatten().unwrap_or_default();
        let programs = named.split(|c: char| c == ',' || c.is_whitespace()).filter(|program| !program.is_empty());
        Ok(programs.map(str::to_owned).collect())
    }

    /// The recorded decision about a project's own extensions.
    pub fn project_trust(&self, project: &ProjectId) -> Result<Option<ProjectTrustRecord>, PackagesDbError> {
        let connection = self.lock();
        let row: Option<(String, String, String, u32)> = connection
            .query_row(
                "SELECT project_path, decision, decided_at, prompt_version FROM project_trust WHERE scope_key = ?1",
                params![project.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        row.map(|(path, decision, decided_at, prompt_version)| {
            Ok(ProjectTrustRecord {
                project: project.clone(),
                path: CanonicalDirectory::new(path).map_err(|_| PackagesDbError::Integrity)?,
                decision: TrustDecision::from_column(&decision).ok_or(PackagesDbError::Integrity)?,
                prompt_version,
                decided_at: parse_iso_utc(&decided_at).ok_or(PackagesDbError::Integrity)?,
            })
        })
        .transpose()
    }

    /// What was saved last with [`Self::save_builtin_policy_tx`].
    pub fn builtin_policy(&self) -> Result<Option<String>, PackagesDbError> {
        let connection = self.lock();
        let read =
            connection.query_row("SELECT policy_json FROM builtin_governance WHERE id = 1", [], |row| row.get(0));
        Ok(read.optional()?)
    }

    /// The content digest the user consented to for a remote skill.
    pub fn mcp_skill_consent(&self, key: &SkillConsentKey) -> Result<Option<Sha256Digest>, PackagesDbError> {
        let (scope, scope_key) = key.scope.columns();
        let hex: Option<String> = self
            .lock()
            .query_row(
                "SELECT content_sha256 FROM mcp_skill_consents
                 WHERE scope = ?1 AND scope_key = ?2 AND server_key = ?3 AND skill_id = ?4",
                params![scope, scope_key, key.server_key, key.skill_id],
                |row| row.get(0),
            )
            .optional()?;
        hex.map(|hex| Sha256Digest::parse_hex(&hex).map_err(|_| PackagesDbError::Integrity)).transpose()
    }

    /// Every connector authorization record, ordered by id.
    pub fn connections(&self) -> Result<Vec<ConnectionRecord>, PackagesDbError> {
        read_connections(&self.lock())
    }

    /// The durable mark of one catalog trust document.
    pub fn channel_state(&self, document: &str) -> Result<Option<ChannelStateRecord>, PackagesDbError> {
        type Row = (i64, String, String, String, Option<String>, Option<String>);
        let row: Option<Row> = self
            .lock()
            .query_row(
                "SELECT sequence, sha256, expires, verified_at, catalog_version, target_sha256
                 FROM channel_state WHERE document = ?1",
                params![document],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?)),
            )
            .optional()?;
        row.map(|(sequence, sha256, expires, verified_at, version, target)| {
            let hex = |text: &str| Sha256Digest::parse_hex(text).map_err(|_| PackagesDbError::Integrity);
            let target = match (version, target) {
                (Some(catalog_version), Some(sha)) => Some(ChannelTarget { catalog_version, sha256: hex(&sha)? }),
                (None, None) => None,
                _ => return Err(PackagesDbError::Integrity),
            };
            Ok(ChannelStateRecord {
                document: document.to_owned(),
                sequence: u64::try_from(sequence).map_err(|_| PackagesDbError::Integrity)?,
                sha256: hex(&sha256)?,
                expires: parse_iso_utc(&expires).ok_or(PackagesDbError::Integrity)?,
                verified_at: parse_iso_utc(&verified_at).ok_or(PackagesDbError::Integrity)?,
                target,
            })
        })
        .transpose()
    }

    /// The check every open makes: the structure of the live ledger, without its indexes.
    pub fn quick_check(&self) -> Result<(), PackagesDbError> {
        check_on(&self.lock(), QUICK_CHECK)
    }

    /// The full integrity preflight of the live ledger, its indexes included.
    pub fn integrity_check(&self) -> Result<(), PackagesDbError> {
        check_on(&self.lock(), INTEGRITY_CHECK)
    }

    /// Moves the write-ahead log into the database file and empties it. `false` says that a reader or
    /// writer on another connection kept part of it back, which loses nothing.
    pub fn checkpoint(&self) -> Result<bool, PackagesDbError> {
        let blocked: bool = self.lock().query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
        Ok(!blocked)
    }

    /// Writes a consistent online copy of the ledger, owner-only, under the backups directory and
    /// returns its path. A ledger that fails its integrity check is not copied, and the copy passes the
    /// same check before it is reported. SQLite itself does all of it, on every system alike (E2).
    pub fn backup(&self, at: UtcTimestamp) -> Result<PathBuf, PackagesDbError> {
        self.integrity_check()?;
        fs::create_dir_all(&self.backups).map_err(|error| io_error(&error))?;
        let target = self.exclusive_backup_path(at)?;
        let copied = self.copy_into(&target);
        if let Err(error) = copied {
            let _ = fs::remove_file(&target);
            return Err(error);
        }
        self.hardening.sync_directory(&self.backups).map_err(|error| io_error(&error))?;
        Ok(target)
    }

    fn exclusive_backup_path(&self, at: UtcTimestamp) -> Result<PathBuf, PackagesDbError> {
        for attempt in 0_u32..64 {
            let name = match attempt {
                0 => format!("{BACKUP_PREFIX}{}{BACKUP_SUFFIX}", at.epoch_millis()),
                n => format!("{BACKUP_PREFIX}{}-{n}{BACKUP_SUFFIX}", at.epoch_millis()),
            };
            let candidate = self.backups.join(name);
            match OpenOptions::new().write(true).create_new(true).open(&candidate) {
                Ok(file) => {
                    drop(file);
                    self.hardening.restrict_to_owner(&candidate).map_err(|error| io_error(&error))?;
                    return Ok(candidate);
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(io_error(&error)),
            }
        }
        Err(PackagesDbError::Storage(StorageFailure::Other))
    }

    fn copy_into(&self, target: &Path) -> Result<(), PackagesDbError> {
        let source = self.lock();
        // Moves what no other connection reads; the copy reads the rest from the log.
        source.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()))?;
        let mut destination =
            Connection::open_with_flags(target, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        {
            let backup = Backup::new(&source, &mut destination)?;
            backup.run_to_completion(BACKUP_PAGES_PER_STEP, Duration::ZERO, None::<fn(Progress)>)?;
        }
        check_on(&destination, INTEGRITY_CHECK)
    }

    /// Replaces the live ledger with a backup taken by [`backup`](Self::backup). The backup must lie in
    /// the backups directory, pass its integrity check and carry a supported version; the restore is
    /// refused while a transaction is in flight. Recovery must run again afterwards.
    pub fn restore_from_backup(&self, backup: &Path) -> Result<(), PackagesDbError> {
        if backup.parent() != Some(self.backups.as_path()) {
            return Err(PackagesDbError::Storage(StorageFailure::OutsideDataRoot));
        }
        if !fs::symlink_metadata(backup).map_err(|error| io_error(&error))?.is_file() {
            return Err(PackagesDbError::Storage(StorageFailure::NotAFile));
        }
        let version = {
            let probe = Connection::open_with_flags(
                backup,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )?;
            let version = user_version(&probe)?;
            require_supported(version)?;
            check_on(&probe, INTEGRITY_CHECK)?;
            version
        };
        let mut connection = self.lock();
        let in_flight: bool = connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM tx_log WHERE state IN ('prepared', 'committed'))",
            [],
            |row| row.get(0),
        )?;
        if in_flight {
            return Err(PackagesDbError::Busy);
        }
        connection.restore(DatabaseName::Main, backup, None::<fn(Progress)>)?;
        migrate(&mut connection, version)?;
        self.recovered.store(false, Ordering::SeqCst);
        drop(connection);
        self.secure_files()
    }

    #[cfg(test)]
    fn with_connection<T>(&self, read: impl FnOnce(&Connection) -> T) -> T {
        read(&self.lock())
    }
}

/// The extensions domain's ledger transactions.
impl codepuppy_extensions::Ports for PackagesDb {
    /// [`set_package_enabled_tx`](PackagesDb::set_package_enabled_tx) at the current time. A failure
    /// is definite: the transaction was rolled back. The journal entry stays `committed`, because the
    /// runtime snapshot it owes is not published here: the next recovery hands it out, and a caller
    /// that publishes at once uses the transaction itself, which returns the proof publishing needs.
    fn commit_enabled(
        &self,
        id: &PackageId,
        scope: &InstallScope,
        enabled: bool,
    ) -> Result<(), MutationFailure<StorageFailure>> {
        let package = PackageKey { id: id.clone(), scope: scope.clone() };
        self.set_package_enabled_tx(&package, enabled, now())
            .map(|_owed| ())
            .map_err(|error| MutationFailure::definite(error.storage_failure()))
    }

    /// [`set_component_enabled_tx`](PackagesDb::set_component_enabled_tx), as [`Self::commit_enabled`] is of its.
    fn commit_component_enabled(
        &self,
        id: &PackageId,
        scope: &InstallScope,
        entry: &str,
        enabled: bool,
        package_enabled: bool,
    ) -> Result<(), MutationFailure<StorageFailure>> {
        let package = PackageKey { id: id.clone(), scope: scope.clone() };
        self.set_component_enabled_tx(&package, entry, enabled, package_enabled, now())
            .map(|_owed| ())
            .map_err(|error| MutationFailure::definite(error.storage_failure()))
    }
}

/// The wall clock, for a port that carries no time; one set before the epoch reads as the epoch.
fn now() -> UtcTimestamp {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    UtcTimestamp::from_epoch_millis(i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
}

/// The definition the package `install` is of has until now; null for one that is not there, or not to be read.
fn definition_of(
    transaction: &Transaction<'_>,
    install: &PackageInstall,
) -> Result<serde_json::Value, PackagesDbError> {
    let written: Option<String> = transaction
        .query_row(
            "SELECT manifest_json FROM packages WHERE package_id = ?1 AND scope = ?2 AND scope_key = ?3",
            params![install.package_id.as_str(), install.scope.kind(), install.scope.key()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(written.and_then(|written| serde_json::from_str(&written).ok()).unwrap_or_default())
}

fn write_package(transaction: &Transaction<'_>, install: &PackageInstall, now: &str) -> Result<i64, PackagesDbError> {
    let scope = &install.scope;
    let (content, link) = match &install.materialization {
        Materialization::Copy { content } => (Some(digest_text(content.digest())), None),
        Materialization::Link { root } => (None, Some(root.as_str())),
    };
    let materialization = match install.materialization {
        Materialization::Copy { .. } => "copy",
        Materialization::Link { .. } => "link",
    };
    let existing: Option<(i64, String, i64)> = transaction
        .query_row(
            "SELECT pkg, manifest_digest, generation FROM packages WHERE package_id = ?1 AND scope = ?2 AND scope_key = ?3",
            params![install.package_id.as_str(), scope.kind(), scope.key()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let manifest_digest = digest_text(&install.manifest_digest);
    let state = install.desired_state.column();
    let preinstalled = i64::from(install.preinstalled);
    match existing {
        Some((pkg, previous, generation)) => {
            let generation = generation.checked_add(1).ok_or(PackagesDbError::Integrity)?;
            transaction.execute(
                "UPDATE packages SET project_path = ?2, manifest_json = ?3, manifest_digest = ?4, materialization = ?5,
                   content_digest = ?6, link_root = ?7, generation = ?8, previous_digest = ?9, desired_state = ?10,
                   updated_at = ?11, source_key = ?12, install_metadata_json = ?13,
                   preinstalled = MAX(preinstalled, ?14)
                 WHERE pkg = ?1",
                params![
                    pkg,
                    scope.path(),
                    install.manifest_json,
                    manifest_digest,
                    materialization,
                    content,
                    link,
                    generation,
                    previous,
                    state,
                    now,
                    install.source_key,
                    install.install_metadata_json,
                    preinstalled
                ],
            )?;
            transaction.execute("DELETE FROM components WHERE pkg = ?1", params![pkg])?;
            transaction.execute("DELETE FROM grants WHERE pkg = ?1", params![pkg])?;
            // Whatever the code of the version before still does in an engine is not told of this one.
            transaction.execute(
                "UPDATE host_code_attempts SET phase = 'planned-stop'
                 WHERE pkg = ?1 AND phase IN ('importing','active','healthy')",
                params![pkg],
            )?;
            Ok(pkg)
        }
        None => {
            transaction.execute(
                "INSERT INTO packages (package_id, scope, scope_key, project_path, manifest_json, manifest_digest,
                   materialization, content_digest, link_root, generation, previous_digest, desired_state,
                   installed_at, updated_at, source_key, install_metadata_json, preinstalled)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1, NULL, ?10, ?11, ?11, ?12, ?13, ?14)",
                params![
                    install.package_id.as_str(),
                    scope.kind(),
                    scope.key(),
                    scope.path(),
                    install.manifest_json,
                    manifest_digest,
                    materialization,
                    content,
                    link,
                    state,
                    now,
                    install.source_key,
                    install.install_metadata_json,
                    preinstalled
                ],
            )?;
            Ok(transaction.last_insert_rowid())
        }
    }
}

fn write_components(
    transaction: &Transaction<'_>,
    pkg: i64,
    install: &PackageInstall,
    now: &str,
) -> Result<(), PackagesDbError> {
    let scope = &install.scope;
    for component in &install.components {
        transaction.execute(
            "INSERT INTO components (pkg, scope, scope_key, kind, name, entry_id, component_digest, enabled,
               policy_resources_json, runtime_digest)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                pkg,
                scope.kind(),
                scope.key(),
                component.kind.word(),
                component.name,
                component.entry_id,
                digest_text(&component.component_digest),
                i64::from(component.enabled),
                component.policy_resources_json,
                component.runtime.as_ref().map(|runtime| digest_text(runtime.digest()))
            ],
        )?;
    }
    let manifest_digest = digest_text(&install.manifest_digest);
    for grant in &install.grants {
        transaction.execute(
            "INSERT INTO grants (pkg, capability, granted_at, manifest_digest, source_key) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![pkg, grant.capability, now, manifest_digest, grant.source_key],
        )?;
    }
    Ok(())
}

fn install_scope(scope: &str, scope_key: String) -> Result<InstallScope, PackagesDbError> {
    match scope {
        "global" => Ok(InstallScope::Global),
        "project" => {
            Ok(InstallScope::Project { project_id: ProjectId::new(scope_key).map_err(|_| PackagesDbError::Integrity)? })
        }
        _ => Err(PackagesDbError::Integrity),
    }
}

fn read_packages(connection: &Connection) -> Result<Vec<LedgerPackage>, PackagesDbError> {
    type Digests = (String, Option<String>, Option<String>);
    type Texts = (String, Option<String>);
    type Row = (i64, String, String, String, Option<String>, Digests, i64, String, i64, Texts);
    let mut statement = connection.prepare(
        "SELECT pkg, package_id, scope, scope_key, project_path, manifest_digest, content_digest, previous_digest,
           generation, desired_state, preinstalled, manifest_json, install_metadata_json
         FROM packages ORDER BY pkg",
    )?;
    let rows: Vec<Row> = statement
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                (row.get(5)?, row.get(6)?, row.get(7)?),
                row.get(8)?,
                row.get(9)?,
                row.get(10)?,
                (row.get(11)?, row.get(12)?),
            ))
        })?
        .collect::<Result<_, _>>()?;
    let mut components = connection
        .prepare("SELECT kind, name, entry_id, enabled FROM components WHERE pkg = ?1 ORDER BY kind, name, entry_id")?;
    rows.into_iter()
        .map(|(pkg, id, scope, scope_key, path, digests, generation, state, preinstalled, (definition, metadata))| {
            let (manifest, content, previous) = digests;
            let read = |json: &str| serde_json::from_str::<serde_json::Value>(json).unwrap_or_default();
            let (definition, metadata) = (read(&definition), read(&metadata.unwrap_or_default()));
            let parts: Vec<(String, String, String, i64)> = components
                .query_map(params![pkg], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))?
                .collect::<Result<_, _>>()?;
            Ok(LedgerPackage {
                key: PackageKey {
                    id: PackageId::new(id).map_err(|_| PackagesDbError::Integrity)?,
                    scope: install_scope(&scope, scope_key)?,
                },
                project_path: path
                    .map(|path| CanonicalDirectory::new(path).map_err(|_| PackagesDbError::Integrity))
                    .transpose()?,
                manifest_digest: parse_digest(&manifest)?,
                content: content.map(|text| parse_digest(&text).map(ContentDigest::new)).transpose()?,
                generation: u64::try_from(generation).map_err(|_| PackagesDbError::Integrity)?,
                previous_digest: previous.map(|text| parse_digest(&text)).transpose()?,
                enabled: state == DesiredState::Enabled.column(),
                preinstalled: preinstalled == 1,
                texts: PackageTexts::of(&definition),
                facts: Arc::new(PackageFacts::of(&definition)),
                is_from_catalog: preinstalled == 1 || metadata["installChannel"]["kind"] == "catalog",
                components: parts
                    .into_iter()
                    .map(|(kind, name, entry_id, enabled)| {
                        Ok(LedgerComponent {
                            kind: LedgerComponentKind::of_word(&kind).ok_or(PackagesDbError::Integrity)?,
                            name,
                            entry_id,
                            enabled: enabled == 1,
                        })
                    })
                    .collect::<Result<_, PackagesDbError>>()?,
            })
        })
        .collect()
}

const MILLIS_PER_DAY: i64 = 86_400_000;

/// `YYYY-MM-DDTHH:MM:SS.mmmZ`, the form the published store writes (`Date.prototype.toISOString`).
pub(crate) fn iso_utc(at: UtcTimestamp) -> String {
    let millis = at.epoch_millis();
    let (year, month, day) = civil_from_days(millis.div_euclid(MILLIS_PER_DAY));
    let of_day = millis.rem_euclid(MILLIS_PER_DAY);
    let (hour, minute, second, milli) =
        (of_day / 3_600_000, (of_day / 60_000) % 60, (of_day / 1_000) % 60, of_day % 1_000);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{milli:03}Z")
}

/// Parses exactly the form [`iso_utc`] writes.
pub(crate) fn parse_iso_utc(text: &str) -> Option<UtcTimestamp> {
    let bytes = text.as_bytes();
    if bytes.len() != 24
        || bytes.get(4) != Some(&b'-')
        || bytes.get(7) != Some(&b'-')
        || bytes.get(10) != Some(&b'T')
        || bytes.get(13) != Some(&b':')
        || bytes.get(16) != Some(&b':')
        || bytes.get(19) != Some(&b'.')
        || bytes.get(23) != Some(&b'Z')
    {
        return None;
    }
    let number = |range: std::ops::Range<usize>| -> Option<i64> {
        let digits = text.get(range)?;
        if digits.bytes().all(|byte| byte.is_ascii_digit()) { digits.parse().ok() } else { None }
    };
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second, milli) = (number(11..13)?, number(14..16)?, number(17..19)?, number(20..23)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let parsed = days * MILLIS_PER_DAY + hour * 3_600_000 + minute * 60_000 + second * 1_000 + milli;
    let at = UtcTimestamp::from_epoch_millis(parsed);
    (iso_utc(at) == text).then_some(at)
}

/// Proleptic Gregorian date of a day count since 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let month_index = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Reads the raw sealed bytes `reference` names for the package `key`, whose credentials live
/// below `store`. A file that is there and cannot be read for now is an error, not nothing.
///
/// Only the package's own file counts, spelled as it is there: a path that leaves the folder and
/// comes back, one that is relative or has something to expand, one through a link and one in
/// other letters name nothing here, and what they lead to is not opened.
pub(crate) fn own_credential_bytes(
    store: &Path,
    key: &PackageKey,
    reference: &str,
) -> Result<Option<(String, String, Vec<u8>)>, StorageFailure> {
    let path = reference.strip_prefix("{file:").and_then(|path| path.strip_suffix('}')).unwrap_or_default();
    let package = package_folder(key.project(), key.id.as_str());
    let own = store.join(&package);
    let Ok(below) = Path::new(path).strip_prefix(&own) else { return Ok(None) };
    let plain = |part: Component<'_>| matches!(part, Component::Normal(_));
    let spelled: PathBuf = own.components().chain(below.components()).collect();
    if below.as_os_str().is_empty() || !below.components().all(plain) || spelled.to_str() != Some(path) {
        return Ok(None);
    }
    match credential_at(store, &Path::new(&package).join(below)) {
        Ok(bytes) => Ok(bytes.map(|bytes| (path.to_owned(), package, bytes))),
        Err(_) if is_gone(Path::new(path)) => Ok(None),
        Err(error) => Err(classify(&error)),
    }
}

/// The bytes of the file `inside` of `store`, unless a link leads to it, it is no file or larger than any credential.
fn credential_at(store: &Path, inside: &Path) -> io::Result<Option<Vec<u8>>> {
    // The store itself may be reached through a link of the system; nothing in it may.
    let root = fs::canonicalize(store)?;
    let target = root.join(inside);
    let file = fs::canonicalize(&target)?;
    if file == root || !file.starts_with(&root) || file != target || !fs::symlink_metadata(&file)?.is_file() {
        return Ok(None);
    }
    let handle = fs::File::open(&file)?;
    if !handle.metadata()?.is_file() || fs::canonicalize(&target)? != file {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    handle.take(CREDENTIAL_CAP.saturating_add(1)).read_to_end(&mut bytes)?;
    Ok(u64::try_from(bytes.len()).is_ok_and(|size| size <= CREDENTIAL_CAP).then_some(bytes))
}

/// A lock-free batch of package secret opens prepared from [`PackagesDb`] and executed without
/// holding the extensions host lock.
pub struct SecretOpenPlan {
    sealer: Arc<dyn CredentialSealer>,
    store: PathBuf,
    items: Vec<SecretNeed>,
}

impl SecretOpenPlan {
    /// Reads files and opens every valid sealed envelope in one pass against the key store.
    pub fn run(self) -> SecretOutcome {
        open_package_secrets(&self.store, self.sealer.as_ref(), &self.items)
    }
}

/// The credentials a package is given, prepared from [`PackagesDb`] and sealed without holding the extensions host lock.
pub struct SecretSealPlan {
    sealer: Arc<dyn CredentialSealer>,
    package: PackageKey,
    secrets: BTreeMap<String, Redacted<String>>,
}

impl SecretSealPlan {
    /// Whether there is nothing to seal: then nobody is asked.
    pub fn is_empty(&self) -> bool {
        self.secrets.is_empty()
    }

    /// Seals all of them or none: a missing or failing key store leaves nothing that could be saved.
    pub fn run(self) -> Result<SealedSecrets, PackagesDbError> {
        let Self { sealer, package, secrets } = self;
        let sealed = secrets.into_iter().map(|(id, value)| {
            let file = seal_secret(sealer.as_ref(), &package, &id, &value)?;
            Ok((id, SealedSecret { file, value }))
        });
        let secrets = sealed.collect::<Result<_, PackagesDbError>>()?;
        Ok(SealedSecrets { package: Some(package), secrets })
    }
}

/// Credentials that are sealed for the one package they are given to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SealedSecrets {
    package: Option<PackageKey>,
    secrets: BTreeMap<String, SealedSecret>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SealedSecret {
    file: Vec<u8>,
    value: Redacted<String>,
}

impl SealedSecrets {
    pub fn is_empty(&self) -> bool {
        self.secrets.is_empty()
    }

    /// The ids the definition of the package gives them.
    pub fn ids(&self) -> impl Iterator<Item = &String> {
        self.secrets.keys()
    }

    /// What became of them where the package has the committed `refs`: whoever sealed them has them open, and asks the
    /// key store for none of them.
    pub fn opened(&self, refs: &BTreeMap<String, String>) -> SecretOutcome {
        let opened = self.package.iter().flat_map(|key| {
            let package = package_folder(key.project(), key.id.as_str());
            self.secrets.iter().filter_map(move |(entry, secret)| {
                let reference = refs.get(entry)?;
                let path = reference.strip_prefix("{file:")?.strip_suffix('}')?.to_owned();
                let need = SecretNeed { key: key.clone(), entry: entry.clone(), reference: reference.clone() };
                Some((need, PackageCredential { path, package: package.clone(), value: secret.value.clone() }))
            })
        });
        SecretOutcome { opened: opened.collect(), ..SecretOutcome::default() }
    }
}

/// Seals a package credential with its purpose, package, scope and entry authenticated inside
/// the envelope. Refuses values over [`MAX_PACKAGE_SECRET_BYTES`] or when no key store is
/// available; never falls back to plaintext.
fn seal_secret(
    sealer: &dyn CredentialSealer,
    package: &PackageKey,
    secret_id: &str,
    value: &Redacted<String>,
) -> Result<Vec<u8>, PackagesDbError> {
    if value.expose_secret().len() > MAX_PACKAGE_SECRET_BYTES {
        return Err(PackagesDbError::InvalidInput);
    }
    let (scope, scope_key) = scope_columns(&package.scope);
    let payload = serde_json::json!({
        "v": SECRET_ENVELOPE_VERSION,
        "purpose": SECRET_ENVELOPE_PURPOSE,
        "package": package.id.as_str(),
        "scope": scope,
        "scope_key": scope_key,
        "entry": secret_id,
        "value": value.expose_secret(),
    });
    let bytes = serde_json::to_vec(&payload).map_err(|_| PackagesDbError::InvalidInput)?;
    let sealed = sealer.seal(&bytes).map_err(|_| PackagesDbError::Storage(StorageFailure::KeyStoreUnavailable))?;
    let envelope = serde_json::json!({
        "v": SECRET_ENVELOPE_VERSION,
        "purpose": SECRET_ENVELOPE_PURPOSE,
        "enc": encode_base64(&sealed),
    });
    serde_json::to_vec(&envelope).map_err(|_| PackagesDbError::Storage(StorageFailure::Other))
}

/// Reads and opens a batch of enabled package credentials from `store` using at most one
/// `sealer.open_many` pass.
///
/// Entries failing path, link, case or size checks are marked unreadable without touching the key
/// store, and one whose file cannot be read for now is closed. If any well-formed sealed envelope
/// requires an unavailable key store, those that were read are waiting, so already-opened entries
/// stay in use.
pub fn open_package_secrets(store: &Path, sealer: &dyn CredentialSealer, items: &[SecretNeed]) -> SecretOutcome {
    let mut outcome = SecretOutcome::default();
    let mut candidates = Vec::new();
    for item in items {
        match own_credential_bytes(store, &item.key, &item.reference) {
            Ok(Some((path, package, bytes))) => candidates.push((item, path, package, bytes)),
            Ok(None) => outcome.unreadable.push(item.clone()),
            Err(_) => outcome.closed.push(item.clone()),
        }
    }
    let inputs: Vec<(&PackageKey, &str, &[u8])> =
        candidates.iter().map(|(item, _, _, bytes)| (&item.key, item.entry.as_str(), bytes.as_slice())).collect();
    let opened = open_secrets_with(sealer, &inputs);
    let read = candidates.into_iter().map(|(item, path, package, _)| (item.clone(), path, package));
    match opened {
        Ok(values) => {
            for ((item, path, package), value) in read.zip(values) {
                match value {
                    Ok(value) => outcome.opened.push((item, PackageCredential { path, package, value })),
                    Err(_) => outcome.unreadable.push(item),
                }
            }
        }
        Err(SealError::Unavailable | SealError::NotAsked) => outcome.waiting.extend(read.map(|(item, ..)| item)),
        Err(SealError::Unreadable) => outcome.unreadable.extend(read.map(|(item, ..)| item)),
    }
    outcome
}

/// Opens a batch of sealed package credential files with a single `sealer.open_many` pass,
/// checking envelope shape before touching the key store and authenticating `(purpose, package,
/// scope, scope_key, entry)` on each opened payload. Returns `Err(SealError::Unavailable)` when
/// at least one well-formed sealed envelope requires a key store that is currently unavailable.
pub fn open_secrets_with(
    sealer: &dyn CredentialSealer,
    entries: &[(&PackageKey, &str, &[u8])],
) -> Result<Vec<Result<Redacted<String>, SealError>>, SealError> {
    let mut results: Vec<Result<Redacted<String>, SealError>> = vec![Err(SealError::Unreadable); entries.len()];
    let mut valid_indices = Vec::new();
    let mut sealed_payloads = Vec::new();
    for (index, (_, _, bytes)) in entries.iter().enumerate() {
        let Ok(envelope) = serde_json::from_slice::<serde_json::Value>(bytes) else { continue };
        let is_ours = envelope.get("v").and_then(serde_json::Value::as_u64) == Some(SECRET_ENVELOPE_VERSION)
            && envelope.get("purpose").and_then(serde_json::Value::as_str) == Some(SECRET_ENVELOPE_PURPOSE);
        let Some(sealed) =
            envelope.get("enc").filter(|_| is_ours).and_then(serde_json::Value::as_str).and_then(decode_base64)
        else {
            continue;
        };
        valid_indices.push(index);
        sealed_payloads.push(sealed);
    }
    if sealed_payloads.is_empty() {
        return Ok(results);
    }
    let opened = sealer.open_many(&sealed_payloads)?;
    for (index, decrypted) in valid_indices.into_iter().zip(opened) {
        let Ok(plaintext) = decrypted else { continue };
        let Ok(payload) = serde_json::from_slice::<serde_json::Value>(&plaintext) else { continue };
        let (package, secret_id, _) = entries[index];
        let (expected_scope, expected_scope_key) = scope_columns(&package.scope);
        let matches_binding = payload.get("v").and_then(serde_json::Value::as_u64) == Some(SECRET_ENVELOPE_VERSION)
            && payload.get("purpose").and_then(serde_json::Value::as_str) == Some(SECRET_ENVELOPE_PURPOSE)
            && payload.get("package").and_then(serde_json::Value::as_str) == Some(package.id.as_str())
            && payload.get("scope").and_then(serde_json::Value::as_str) == Some(expected_scope)
            && payload.get("scope_key").and_then(serde_json::Value::as_str) == Some(expected_scope_key)
            && payload.get("entry").and_then(serde_json::Value::as_str) == Some(secret_id);
        if !matches_binding {
            continue;
        }
        let Some(value) = payload.get("value").and_then(serde_json::Value::as_str) else { continue };
        if value.len() <= MAX_PACKAGE_SECRET_BYTES {
            results[index] = Ok(Redacted::new(value.to_owned()));
        }
    }
    Ok(results)
}

fn encode_base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], chunk.get(1).copied().unwrap_or(0), chunk.get(2).copied().unwrap_or(0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (index, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if index <= chunk.len() {
                out.push(char::from(BASE64[((n >> shift) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let trimmed = text.trim_end_matches('=');
    if !text.len().is_multiple_of(4) || text.len() - trimmed.len() > 2 {
        return None;
    }
    let mut out = Vec::with_capacity(trimmed.len() * 3 / 4);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for byte in trimmed.bytes() {
        let value = BASE64.iter().position(|candidate| *candidate == byte)?;
        buffer = (buffer << 6) | u32::try_from(value).ok()?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((buffer >> bits) & 0xff).ok()?);
        }
    }
    Some(out)
}
