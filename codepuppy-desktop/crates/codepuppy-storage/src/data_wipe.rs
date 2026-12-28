//! The one-click data clear (`ClearLevel::Data`): removes every entry inside the data root and
//! nothing outside it. Links inside the root are removed as links; what they point at is never
//! followed, so a link to a folder elsewhere leaves that folder as it is. The root directory
//! itself stays, empty, so the next start finds a first run.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::{fs, io};

use codepuppy_account::{CredentialSlot, Persisted};
use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::StorageFailure;
use codepuppy_workspace::{ClearLevel, WipeAuthorization};

use crate::account_store::{key_of, over_note};
use crate::io::{WriteHardening, is_gone};
use crate::kept::files_of;
use crate::layout::relative_path;

/// Outcome of an opened-root wipe performed by [`RootWipePort`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RootWipeOutcome {
    /// `removed` top-level entries went; `remaining` relative paths below the root stayed.
    Wiped { removed: usize, remaining: Vec<PathBuf> },
    /// Another directory stands at the data root path; nothing was deleted.
    ForeignRoot,
}

impl RootWipeOutcome {
    /// Both, one after the other.
    fn and(self, next: Self) -> Self {
        match (self, next) {
            (Self::Wiped { removed, mut remaining }, Self::Wiped { removed: more, remaining: left }) => {
                remaining.extend(left);
                Self::Wiped { removed: removed + more, remaining }
            }
            _ => Self::ForeignRoot,
        }
    }
}

/// Platform-backed directory wiper that verifies data-root ownership right before opening the root
/// handle and deletes entries strictly relative to that opened handle.
pub trait RootWipePort: Send + Sync {
    /// Removes everything but `keeps` and what leads to it, which is not named.
    fn wipe_root(&self, root: &Path, keeps: Option<&Path>) -> RootWipeOutcome;
    /// Removes `relative`, a link as itself. What is only reached through one stays, and is named.
    fn wipe_subpath(&self, root: &Path, relative: &Path) -> RootWipeOutcome;
}

/// Classified report of a data-root wipe.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WipeReport {
    pub removed: usize,
    pub data_stayed: bool,
    pub connectors_stayed: bool,
}

/// Why a data wipe did not finish.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DataWipeError {
    /// The authorization is for a credentials clear; it does not cover the data root.
    #[error("the clear does not authorize wiping the data root")]
    NotAuthorized,
    /// The data root is a file-system root; nothing is removed.
    #[error("the data root is not a removable directory")]
    UnsafeRoot,
    /// Another directory stands at the data root path; nothing is removed.
    #[error("another directory stands at the data root path")]
    ForeignRoot,
    /// These entries could not be removed; everything else is gone.
    #[error("{} entries of the data root could not be removed", remaining.len())]
    Incomplete { remaining: Vec<PathBuf> },
}

/// Removes the contents of one channel data root.
#[derive(Clone)]
pub struct DataRootWiper {
    root: PathBuf,
    /// Where the keys of the installed packages are.
    package_keys_rel: PathBuf,
    /// Where the engine keeps what the connectors signed in with.
    engine_database: Option<PathBuf>,
    hardening: Arc<dyn WriteHardening>,
    wiper: Option<Arc<dyn RootWipePort>>,
}

impl std::fmt::Debug for DataRootWiper {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DataRootWiper").field("root", &self.root).finish_non_exhaustive()
    }
}

impl DataRootWiper {
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        let package_keys_rel = PathBuf::from(relative_path(LayoutKey::PackageSecrets));
        let root = layout.root().to_path_buf();
        Self { root, package_keys_rel, engine_database: None, hardening, wiper: None }
    }

    /// Names the `database` of the engine, which lies in the data root.
    #[must_use]
    pub fn with_engine_database(mut self, database: &Path) -> Self {
        self.engine_database = database.strip_prefix(&self.root).ok().map(Path::to_path_buf);
        self
    }

    /// Attaches a platform opened-root wiper bound to the claimed data-root ownership.
    #[must_use]
    pub fn with_wiper(mut self, wiper: Arc<dyn RootWipePort>) -> Self {
        self.wiper = Some(wiper);
        self
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// How many bytes [`Self::wipe`] would remove now, or `None` where a part of it cannot be looked at. A link counts
    /// for nothing.
    pub fn bytes(&self) -> Option<u64> {
        bytes_in(&self.root).ok()
    }

    /// Whether there is no data root any more, which nobody can say of one he cannot look at.
    pub fn is_root_gone(&self) -> bool {
        is_gone(&self.root)
    }

    /// Whether the database of the engine is in the data root itself, or may be where nobody can look; `None` as long
    /// as there is none. One behind a link is not of this application, whatever is in it.
    pub fn holds_engine_database(&self) -> Option<bool> {
        let database = self.engine_database.as_deref().filter(|database| self.may_be_there(database))?;
        Some(!database.ancestors().any(|part| part != Path::new("") && is_link(&self.root.join(part))))
    }

    /// Removes the keys of the installed packages and their connectors, with whatever else is in their folder.
    /// They are credentials, so a clear of either level may do it.
    pub fn wipe_package_keys(&self, _: &WipeAuthorization) -> Result<(), DataWipeError> {
        self.wipe_of_credentials(&self.package_keys_rel)
    }

    /// Removes the file of the credential `slot`. A clear of either level may do it.
    pub fn wipe_credential(&self, _: &WipeAuthorization, slot: CredentialSlot) -> Persisted {
        let file = Path::new(relative_path(key_of(slot)));
        let mut ended = self.wipe_of_credentials(file);
        if slot == CredentialSlot::ByokKeys {
            // Keys lie in further files as long as one of them cannot be read.
            let files = files_of(&self.root.join(file)).map_err(MutationFailure::definite)?;
            ended = files.iter().map(|one| self.wipe_of_credentials(&one.path(file))).fold(ended, Result::and);
        }
        ended.map_err(|error| {
            MutationFailure::definite(match error {
                DataWipeError::ForeignRoot => StorageFailure::OutsideDataRoot,
                _ => StorageFailure::Other,
            })
        })?;
        if slot == CredentialSlot::Auth {
            // One that stays is about no later sign-in.
            self.wipe_subpath(&over_note());
        }
        Ok(())
    }

    /// Whether a stored sign-in is still there, or may be.
    fn holds_sign_in(&self) -> bool {
        self.may_be_there(Path::new(relative_path(LayoutKey::Auth)))
    }

    fn may_be_there(&self, relative: &Path) -> bool {
        !is_gone(&self.root.join(relative))
    }

    /// Whether what stayed at `left` has something of `whole`: it is in it, is one of the logs a database has beside
    /// it, or is a folder that `whole` may still be in.
    fn may_have(&self, left: &Path, whole: &Path) -> bool {
        let [stayed, name] = [left, whole].map(|path| path.as_os_str().as_encoded_bytes());
        stayed.starts_with(name) || (whole.starts_with(left) && self.may_be_there(whole))
    }

    /// Removes `relative` from the folder of the credentials. Where a link stands in the place of that folder, the
    /// link goes, and with it whatever it had the data root hold.
    fn wipe_of_credentials(&self, relative: &Path) -> Result<(), DataWipeError> {
        let folder = Path::new(relative_path(LayoutKey::Credentials));
        let mut outcome = self.wipe_subpath(relative);
        if matches!(&outcome, RootWipeOutcome::Wiped { remaining, .. } if !remaining.is_empty())
            && is_link(&self.root.join(folder))
        {
            outcome = self.wipe_subpath(folder);
        }
        match outcome {
            RootWipeOutcome::ForeignRoot => Err(DataWipeError::ForeignRoot),
            RootWipeOutcome::Wiped { remaining, .. } if remaining.is_empty() => {
                let _ = self.hardening.sync_directory(&self.root.join(folder));
                Ok(())
            }
            RootWipeOutcome::Wiped { remaining, .. } => Err(DataWipeError::Incomplete {
                remaining: remaining.into_iter().map(|rel| self.root.join(rel)).collect(),
            }),
        }
    }

    fn wipe_subpath(&self, relative: &Path) -> RootWipeOutcome {
        match &self.wiper {
            Some(wiper) => wiper.wipe_subpath(&self.root, relative),
            None => fallback_wipe_subpath(&self.root, relative),
        }
    }

    /// Removes every entry inside the root and classifies any remaining entries between connector
    /// credentials (`credentials/packages`, the database of the engine) and general app data. The note that a stored
    /// sign-in is over goes no sooner than that sign-in.
    pub fn wipe_classified(
        &self,
        authorization: &WipeAuthorization,
    ) -> Result<(WipeReport, Vec<PathBuf>), DataWipeError> {
        if authorization.level() != ClearLevel::Data {
            return Err(DataWipeError::NotAuthorized);
        }
        if self.root.parent().is_none() {
            return Err(DataWipeError::UnsafeRoot);
        }
        let note = over_note();
        let keeps = self.holds_sign_in().then_some(note.as_path());
        let mut outcome = match &self.wiper {
            Some(wiper) => wiper.wipe_root(&self.root, keeps),
            None => fallback_wipe_root(&self.root, keeps),
        };
        if keeps.is_some() && !self.holds_sign_in() {
            outcome = outcome.and(self.wipe_subpath(Path::new(relative_path(LayoutKey::State))));
        }
        let (removed, remaining) = match outcome {
            RootWipeOutcome::ForeignRoot => return Err(DataWipeError::ForeignRoot),
            RootWipeOutcome::Wiped { removed, remaining } => (removed, remaining),
        };
        let _ = self.hardening.sync_directory(&self.root);
        let mut sign_ins = [Some(&self.package_keys_rel), self.engine_database.as_ref()].into_iter().flatten();
        let connectors_stayed = sign_ins.any(|of| remaining.iter().any(|left| self.may_have(left, of)));
        let data_stayed = remaining.iter().any(|rel| !rel.starts_with(&self.package_keys_rel));
        Ok((WipeReport { removed, data_stayed, connectors_stayed }, remaining))
    }

    /// Removes every entry directly inside the root (directories with all they hold, files and
    /// links as themselves). Returns how many entries went. A missing root is already clear.
    pub fn wipe(&self, authorization: &WipeAuthorization) -> Result<usize, DataWipeError> {
        let (report, remaining) = self.wipe_classified(authorization)?;
        if remaining.is_empty() {
            Ok(report.removed)
        } else {
            Err(DataWipeError::Incomplete { remaining: remaining.into_iter().map(|rel| self.root.join(rel)).collect() })
        }
    }
}

fn fallback_remove_relative(base: &Path, rel: &Path, keeps: Option<&Path>, remaining: &mut Vec<PathBuf>) -> bool {
    let full = base.join(rel);
    let meta = match fs::symlink_metadata(&full) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return true,
        Err(_) => {
            remaining.push(rel.to_path_buf());
            return false;
        }
    };
    if meta.file_type().is_dir() {
        let children: Vec<_> = match fs::read_dir(&full).and_then(Iterator::collect) {
            Ok(children) => children,
            Err(_) => {
                remaining.push(rel.to_path_buf());
                return false;
            }
        };
        let gone = |child: fs::DirEntry| fallback_remove_relative(base, &rel.join(child.file_name()), keeps, remaining);
        // Each is tried, whatever became of the one before.
        if children.into_iter().map(gone).filter(|is_gone| !is_gone).count() > 0 {
            return false;
        }
        if fs::remove_dir(&full).is_ok() {
            true
        } else {
            remaining.push(rel.to_path_buf());
            false
        }
    } else if keeps.is_some_and(|keeps| keeps.starts_with(rel)) {
        false
    } else if fs::remove_file(&full).is_ok() {
        true
    } else {
        remaining.push(rel.to_path_buf());
        false
    }
}

fn fallback_wipe_root(root: &Path, keeps: Option<&Path>) -> RootWipeOutcome {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return RootWipeOutcome::Wiped { removed: 0, remaining: Vec::new() };
        }
        Err(_) => return RootWipeOutcome::Wiped { removed: 0, remaining: vec![PathBuf::new()] },
    };
    let mut removed = 0usize;
    let mut remaining = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => {
                let rel = PathBuf::from(entry.file_name());
                if fallback_remove_relative(root, &rel, keeps, &mut remaining) {
                    removed += 1;
                }
            }
            Err(_) => remaining.push(PathBuf::new()),
        }
    }
    RootWipeOutcome::Wiped { removed, remaining }
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|found| found.file_type().is_symlink())
}

fn fallback_wipe_subpath(root: &Path, relative: &Path) -> RootWipeOutcome {
    let mut remaining = Vec::new();
    let full = root.join(relative);
    if relative.ancestors().skip(1).any(|folder| folder != Path::new("") && is_link(&root.join(folder))) {
        return RootWipeOutcome::Wiped { removed: 0, remaining: vec![relative.to_path_buf()] };
    }
    match fs::symlink_metadata(&full) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return RootWipeOutcome::Wiped { removed: 0, remaining: Vec::new() };
        }
        _ => {}
    }
    let removed = usize::from(fallback_remove_relative(root, relative, None, &mut remaining));
    RootWipeOutcome::Wiped { removed, remaining }
}

/// The bytes of all files below `folder`. What went away meanwhile has none.
fn bytes_in(folder: &Path) -> io::Result<u64> {
    let unless_gone = |path: &Path, error| if is_gone(path) { Ok(0) } else { Err(error) };
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) => return unless_gone(folder, error),
    };
    let bytes = |entry: fs::DirEntry| match entry.file_type()? {
        kind if kind.is_dir() => bytes_in(&entry.path()),
        kind if kind.is_file() => {
            entry.metadata().map(|file| file.len()).or_else(|error| unless_gone(&entry.path(), error))
        }
        _ => Ok(0),
    };
    entries.map(|entry| entry.and_then(bytes)).sum()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::process::Command;

    use codepuppy_contracts::ports::{ClockPort, ManualClock};
    use codepuppy_contracts::primitives::UtcTimestamp;
    use codepuppy_workspace::{ClearSubsystem, DataClearCoordinator};

    use super::*;
    use crate::test_support::root;

    fn authorize(level: ClearLevel) -> WipeAuthorization {
        let clock = ManualClock::starting_at(UtcTimestamp::from_epoch_millis(0));
        let mut coordinator = DataClearCoordinator::default();
        let generation = coordinator.begin(level, clock.monotonic(), 5_000).unwrap();
        for subsystem in ClearSubsystem::ALL {
            coordinator.report_drained(generation, subsystem, clock.monotonic()).unwrap();
        }
        coordinator.authorize_wipe(generation).unwrap()
    }

    #[test]
    fn a_data_clear_empties_the_root_and_keeps_its_neighbours() {
        let (root, layout, hardening) = root("wipe");
        let neighbour = root.0.with_file_name(format!("{}-neighbour", root.0.file_name().unwrap().to_string_lossy()));
        fs::create_dir_all(&neighbour).unwrap();
        fs::write(neighbour.join("keep.txt"), b"keep").unwrap();
        fs::create_dir_all(root.0.join("state/memory")).unwrap();
        fs::write(root.0.join("state/memory/user-private.md"), b"- [x] one").unwrap();
        fs::write(root.0.join("settings.json"), b"{}").unwrap();
        let key = layout.path(LayoutKey::PackageSecrets).join("package/tx-1/TOKEN");
        fs::create_dir_all(key.parent().unwrap()).unwrap();
        fs::write(&key, b"").unwrap();
        let wiper = DataRootWiper::new(&layout, hardening);
        assert_eq!(wiper.bytes(), Some(11));
        // What cannot be looked into now may go all the same.
        let allow = |mode: &str| {
            let closed = Command::new("/bin/chmod").arg(mode).arg(root.0.join("state/memory")).status();
            assert!(closed.unwrap().success());
        };
        allow("000");
        let unseen = wiper.bytes();
        allow("700");
        assert_eq!(unseen, None);
        assert_eq!(wiper.wipe(&authorize(ClearLevel::Credentials)), Err(DataWipeError::NotAuthorized));
        for _ in 0..2 {
            assert_eq!(wiper.wipe_package_keys(&authorize(ClearLevel::Credentials)), Ok(()));
            assert!(!layout.path(LayoutKey::PackageSecrets).exists(), "also when there is none");
        }
        assert!(root.0.join("settings.json").exists(), "a credentials clear does not reach the data root");
        assert_eq!((wiper.wipe(&authorize(ClearLevel::Data)), wiper.bytes()), (Ok(3), Some(0)));
        assert!(root.0.is_dir(), "the root itself stays");
        assert_eq!(fs::read_dir(&root.0).unwrap().count(), 0);
        assert_eq!(fs::read(neighbour.join("keep.txt")).unwrap(), b"keep");
        assert_eq!(wiper.wipe(&authorize(ClearLevel::Data)), Ok(0), "an empty root is already clear");
        fs::remove_dir_all(&neighbour).unwrap();
    }

    /// A system that does not remove the files `.0`, wherever they are, and everything else.
    struct Holds(Vec<PathBuf>);

    impl RootWipePort for Holds {
        fn wipe_root(&self, root: &Path, keeps: Option<&Path>) -> RootWipeOutcome {
            let held = || self.0.iter().filter(|held| root.join(held).exists()).cloned();
            let remaining: Vec<_> = held().collect();
            let wiped = fallback_wipe_root(root, keeps);
            remaining.iter().for_each(|held| write(&root.join(held)));
            wiped.and(RootWipeOutcome::Wiped { removed: 0, remaining })
        }

        fn wipe_subpath(&self, root: &Path, relative: &Path) -> RootWipeOutcome {
            if self.0.iter().any(|held| held == relative) {
                return RootWipeOutcome::Wiped { removed: 0, remaining: vec![relative.to_path_buf()] };
            }
            fallback_wipe_subpath(root, relative)
        }
    }

    /// One that says what it left and touches nothing.
    struct Says(PathBuf);

    impl RootWipePort for Says {
        fn wipe_root(&self, _: &Path, _: Option<&Path>) -> RootWipeOutcome {
            RootWipeOutcome::Wiped { removed: 0, remaining: vec![self.0.clone()] }
        }

        fn wipe_subpath(&self, _: &Path, _: &Path) -> RootWipeOutcome {
            RootWipeOutcome::Wiped { removed: 0, remaining: vec![self.0.clone()] }
        }
    }

    fn write(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"{}").unwrap();
    }

    /// The engine keeps what the connectors signed in with in its database, and in the logs beside it.
    #[test]
    fn a_database_of_the_engine_that_stays_keeps_the_connectors_signed_in() {
        let (root, layout, hardening) = root("wipe-engine");
        let roots = codepuppy_contracts::layout::EngineStorageRoots::IsolatedUnderDataRoot;
        let input = crate::EngineStorageInput { layout: &layout, roots: &roots, database_override: None };
        let database = crate::resolve_engine_storage_paths(&input).unwrap().database;
        let wiper = DataRootWiper::new(&layout, hardening).with_engine_database(&database);
        let folder = database.parent().unwrap();
        for (left, is_there, connectors_stayed) in [
            (database.clone(), true, true),
            (folder.join("opencode.db-wal"), false, true),
            (folder.join("log/engine.log"), false, false),
            // Nobody can look into its folder: what that has is not known to be gone.
            (folder.to_path_buf(), true, true),
            (folder.to_path_buf(), false, false),
        ] {
            fs::remove_file(&database).ok();
            if is_there {
                write(&database);
            }
            let left = left.strip_prefix(&root.0).unwrap().to_path_buf();
            let wiper = wiper.clone().with_wiper(Arc::new(Says(left.clone())));
            let (report, _) = wiper.wipe_classified(&authorize(ClearLevel::Data)).unwrap();
            assert_eq!(
                (report.connectors_stayed, report.data_stayed),
                (connectors_stayed, true),
                "{left:?} {is_there}"
            );
        }
    }

    /// A sign-in that cannot be removed is over only as long as the note says so: that one goes behind it.
    #[test]
    fn the_note_that_a_sign_in_is_over_stays_as_long_as_the_sign_in_does() {
        let (root, layout, hardening) = root("wipe-noted");
        let wiper = DataRootWiper::new(&layout, hardening);
        let (login, note) = (layout.path(LayoutKey::Auth), root.0.join("state/signed-out.json"));
        [login, &note, &root.0.join("state/app.json")].into_iter().for_each(write);
        let held = wiper.clone().with_wiper(Arc::new(Holds(vec![relative_path(LayoutKey::Auth).into()])));
        let stays = Err(DataWipeError::Incomplete { remaining: vec![login.to_path_buf()] });
        assert_eq!(held.wipe(&authorize(ClearLevel::Data)), stays);
        assert!(note.exists() && !root.0.join("state/app.json").exists(), "the note is all that is kept");
        assert!(held.wipe_credential(&authorize(ClearLevel::Data), CredentialSlot::Auth).is_err() && note.exists());

        wiper.wipe_credential(&authorize(ClearLevel::Credentials), CredentialSlot::Auth).unwrap();
        assert!(!login.exists() && !note.exists());
        // It goes in one step where the sign-in does.
        [login, &note].into_iter().for_each(write);
        assert_eq!((wiper.wipe(&authorize(ClearLevel::Data)), fs::read_dir(&root.0).unwrap().count()), (Ok(2), 0));
    }
}
