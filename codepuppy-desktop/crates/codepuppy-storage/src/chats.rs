//! The database of the chats. The engine writes it; here it is looked at before an engine opens it, copied
//! whole into the backups folder or to a place of the user's, and put back from the newest copy. The rules are
//! those of the released client (`packages/ui-mac/src/main/db-safety.ts`).

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_contracts::storage::StorageFailure;
use rusqlite::{Connection, ErrorCode, OpenFlags, params};
use serde::Deserialize;

use crate::io::{WriteHardening, classify, names_in};

/// How many copies stay in the backups folder.
const KEEP: usize = 5;
const PREFIX: &str = "opencode-backup-";
const SUFFIX: &str = ".db";
/// What SQLite keeps beside a database.
const SIDES: [&str; 2] = ["-wal", "-shm"];

/// The migrations an engine runs, from the list that is packaged beside it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct EngineMigrations {
    ids: BTreeSet<String>,
}

impl EngineMigrations {
    /// The list at `path`; `None` without a usable one, and then nothing is concluded from the migrations.
    pub fn read(path: &Path) -> Option<Self> {
        let list: Self = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        (!list.ids.is_empty()).then_some(list)
    }
}

/// How the database of the chats stands to the engine of this build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatsStanding {
    /// There is none yet, it is this engine's, or nobody can tell. An engine opens it.
    Usable,
    /// The engine will change it as it starts, so a copy is made before.
    Older,
    /// A newer application wrote it.
    Newer,
    /// It is no database any more.
    Damaged,
}

/// Why a copy was not made or not put back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ChatsError {
    #[error("there is no database of the chats")]
    Nothing,
    /// SQLite refused, or the copy did not pass its check. It is not kept.
    #[error("the copy is not whole")]
    NotWhole,
    /// Something came to the place since the user chose it, and stays.
    #[error("the place is taken")]
    Taken,
    #[error(transparent)]
    Storage(#[from] StorageFailure),
}

fn io_error(error: &std::io::Error) -> ChatsError {
    ChatsError::Storage(classify(error))
}

/// The database of the chats of one data root, and its copies.
#[derive(Clone)]
pub struct ChatsDatabase {
    database: PathBuf,
    backups: PathBuf,
    hardening: Arc<dyn WriteHardening>,
}

/// `path` with `more` at the end of its name.
fn beside(path: &Path, more: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(more);
    PathBuf::from(name)
}

fn remove(path: &Path) -> Result<(), ChatsError> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(io_error(&error)),
        _ => Ok(()),
    }
}

/// Opens `path`, which is there. A database with a write-ahead log cannot be read without writing beside it,
/// so this is no read-only connection; nobody is waited for.
fn open(path: &Path) -> rusqlite::Result<Connection> {
    let connection =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    connection.busy_timeout(Duration::ZERO)?;
    Ok(connection)
}

/// How many tables and the like a database has.
fn parts(connection: &Connection) -> rusqlite::Result<i64> {
    connection.query_row("SELECT COUNT(*) FROM sqlite_master", [], |row| row.get(0))
}

/// The migrations that ran on the database at `path`; `None` for one nothing was ever written to. One from
/// before the engine kept a table of them has none.
fn ran_on(path: &Path) -> rusqlite::Result<Option<BTreeSet<String>>> {
    let connection = open(path)?;
    connection.pragma_update(None, "query_only", true)?;
    if parts(&connection)? == 0 {
        return Ok(None);
    }
    let kept = "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'migration')";
    if !connection.query_row(kept, [], |row| row.get(0))? {
        return Ok(Some(BTreeSet::new()));
    }
    let mut rows = connection.prepare("SELECT id FROM migration")?;
    rows.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<_>>().map(Some)
}

/// `at` as the name of a file says it, in the time of this computer.
fn stamp(at: UtcTimestamp) -> Result<String, ChatsError> {
    let clock = Connection::open_in_memory().map_err(|_| ChatsError::NotWhole)?;
    let sql = "SELECT strftime('%Y%m%d-%H%M%S', ?1, 'unixepoch', 'localtime')";
    clock.query_row(sql, [at.epoch_millis() / 1000], |row| row.get(0)).map_err(|_| ChatsError::NotWhole)
}

/// Which of all the copies that were made the one called `name` is; `None` when that is none. The clock of the computer
/// may be set back, so its name says so beside the time. One that does not say it is older than those that do.
fn count_of(name: &str) -> Option<u64> {
    let made = name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    Some(made.splitn(3, '-').nth(2).and_then(|count| count.parse().ok()).unwrap_or_default())
}

impl ChatsDatabase {
    pub fn new(database: PathBuf, backups: PathBuf, hardening: Arc<dyn WriteHardening>) -> Self {
        Self { database, backups, hardening }
    }

    /// The folder of the copies.
    pub fn backups(&self) -> &Path {
        &self.backups
    }

    /// [`Self::backups`], which is there afterwards also when nothing was ever copied.
    pub fn backups_folder(&self) -> Result<&Path, ChatsError> {
        fs::create_dir_all(&self.backups).map_err(|error| io_error(&error))?;
        Ok(&self.backups)
    }

    pub fn exists(&self) -> bool {
        self.database.is_file()
    }

    /// How it stands to an engine that knows the migrations `known`. What cannot be read for another reason
    /// than damage is left to the engine.
    pub fn standing(&self, known: Option<&EngineMigrations>) -> ChatsStanding {
        if !self.exists() {
            return ChatsStanding::Usable;
        }
        let ran = match ran_on(&self.database) {
            Ok(Some(ran)) => ran,
            Err(error) if error.sqlite_error_code() == Some(ErrorCode::NotADatabase) => return ChatsStanding::Damaged,
            Ok(None) | Err(_) => return ChatsStanding::Usable,
        };
        let Some(known) = known else { return ChatsStanding::Usable };
        if ran.iter().any(|id| !known.ids.contains(id)) {
            ChatsStanding::Newer
        } else if known.ids.is_subset(&ran) {
            ChatsStanding::Usable
        } else {
            ChatsStanding::Older
        }
    }

    /// Copies it into the backups folder, under the time `at`, and returns the copy. Only the newest ones stay.
    pub fn back_up(&self, at: UtcTimestamp) -> Result<PathBuf, ChatsError> {
        // One whole list decides both: which number the new copy gets and which copies go.
        let mut copies = self.copies()?;
        let count = copies.last().map_or(0, |(count, _)| *count).saturating_add(1);
        let copy = self.backups_folder()?.join(format!("{PREFIX}{}-{count}{SUFFIX}", stamp(at)?));
        self.copy_to(&copy, true, || Ok(true))?;
        copies.push((count, copy.clone()));
        for (_, old) in copies.iter().rev().skip(KEEP) {
            remove(old)?;
        }
        self.hardening.sync_directory(&self.backups).map_err(|error| io_error(&error))?;
        Ok(copy)
    }

    /// Copies it to `target`, which the user chose. Whether the copy `replaces` what is there is asked once it is whole,
    /// which may take a while.
    pub fn export(&self, target: &Path, replaces: impl FnOnce() -> Result<bool, ChatsError>) -> Result<(), ChatsError> {
        self.copy_to(target, false, replaces)
    }

    /// Writes a whole copy to `target`: SQLite writes it beside, under a name nobody else uses, and it takes the
    /// place only when it passes its check.
    fn copy_to(
        &self,
        target: &Path,
        is_own: bool,
        replaces: impl FnOnce() -> Result<bool, ChatsError>,
    ) -> Result<(), ChatsError> {
        if !self.exists() {
            return Err(ChatsError::Nothing);
        }
        let name = target.file_name().unwrap_or_default().to_string_lossy();
        let unfinished = target.with_file_name(format!(".codepuppy-{}-{name}.tmp", std::process::id()));
        remove(&unfinished)?;
        let copied = self.copy_whole(&unfinished).and_then(|()| {
            if is_own {
                self.hardening.restrict_to_owner(&unfinished).map_err(|error| io_error(&error))?;
            }
            let may_replace = replaces()?;
            if !may_replace {
                // A rename asks nobody, so the name is taken first.
                File::create_new(target).map_err(|error| match error.kind() {
                    ErrorKind::AlreadyExists => ChatsError::Taken,
                    _ => io_error(&error),
                })?;
            }
            let named = fs::rename(&unfinished, target).map_err(|error| io_error(&error));
            if named.is_err() && !may_replace {
                remove(target).ok();
            }
            named
        });
        if copied.is_err() {
            remove(&unfinished).ok();
        }
        copied
    }

    fn copy_whole(&self, target: &Path) -> Result<(), ChatsError> {
        let path = target.to_str().ok_or(StorageFailure::Other)?;
        let source = open(&self.database).map_err(|_| ChatsError::NotWhole)?;
        source.busy_timeout(Duration::from_secs(5)).map_err(|_| ChatsError::NotWhole)?;
        source.execute("VACUUM INTO ?1", params![path]).map_err(|error| match error.sqlite_error_code() {
            Some(ErrorCode::DiskFull) => ChatsError::Storage(StorageFailure::StorageFull),
            _ => ChatsError::NotWhole,
        })?;
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let check = || -> rusqlite::Result<bool> {
            let copy = Connection::open_with_flags(target, flags)?;
            let says: String = copy.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
            Ok(says == "ok" && parts(&copy)? == parts(&source)?)
        };
        check().ok().filter(|is_whole| *is_whole).map(|_| ()).ok_or(ChatsError::NotWhole)
    }

    /// The copies in the backups folder, the oldest first, each with [which it is](count_of).
    fn copies(&self) -> Result<Vec<(u64, PathBuf)>, ChatsError> {
        let names = names_in(&self.backups)?;
        let copies = names.iter().filter_map(|name| Some((name.to_str().and_then(count_of)?, self.backups.join(name))));
        let mut copies: Vec<_> = copies.collect();
        copies.sort();
        Ok(copies)
    }

    /// The copy [`Self::restore_newest`] puts back, if there is one. It fails when nobody can tell for now.
    pub fn newest_backup(&self) -> Result<Option<PathBuf>, ChatsError> {
        Ok(self.copies()?.pop().map(|(_, copy)| copy))
    }

    /// Puts the newest copy in the place of the database, which is kept beside it, and returns where. No engine
    /// may have it open. One that was interrupted can be done again.
    pub fn restore_newest(&self, at: UtcTimestamp) -> Result<PathBuf, ChatsError> {
        let copy = self.newest_backup()?.ok_or(ChatsError::Nothing)?;
        let kept = beside(&self.database, &format!(".corrupt-{}", stamp(at)?));
        // What stands in its log would be written into the copy, so it goes along.
        for side in std::iter::once("").chain(SIDES) {
            match fs::rename(beside(&self.database, side), beside(&kept, side)) {
                Err(error) if error.kind() != ErrorKind::NotFound => return Err(io_error(&error)),
                _ => {}
            }
        }
        // The place is empty or has a whole copy, whenever this ends.
        let unfinished = beside(&self.database, ".restore-tmp");
        fs::copy(&copy, &unfinished).map_err(|error| io_error(&error))?;
        self.hardening.restrict_to_owner(&unfinished).map_err(|error| io_error(&error))?;
        fs::rename(&unfinished, &self.database).map_err(|error| io_error(&error))?;
        if let Some(folder) = self.database.parent() {
            self.hardening.sync_directory(folder).map_err(|error| io_error(&error))?;
        }
        Ok(kept)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
