//! The one-click data clear (`ClearLevel::Data`): removes every entry inside the data root and
//! nothing outside it. Links inside the root are removed as links; what they point at is never
//! followed, so a link to a folder elsewhere leaves that folder as it is. The root directory
//! itself stays, empty, so the next start finds a first run.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_workspace::{ClearLevel, WipeAuthorization};

use crate::io::WriteHardening;

/// Why a data wipe did not finish.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DataWipeError {
    /// The authorization is for a credentials clear; it does not cover the data root.
    #[error("the clear does not authorize wiping the data root")]
    NotAuthorized,
    /// The data root is a file-system root; nothing is removed.
    #[error("the data root is not a removable directory")]
    UnsafeRoot,
    /// These entries could not be removed; everything else is gone.
    #[error("{} entries of the data root could not be removed", remaining.len())]
    Incomplete { remaining: Vec<PathBuf> },
}

/// Removes the contents of one channel data root.
#[derive(Clone)]
pub struct DataRootWiper {
    root: PathBuf,
    /// Where the keys of the installed packages are.
    package_keys: PathBuf,
    hardening: Arc<dyn WriteHardening>,
}

impl std::fmt::Debug for DataRootWiper {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DataRootWiper").field("root", &self.root).finish_non_exhaustive()
    }
}

impl DataRootWiper {
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        let package_keys = layout.path(LayoutKey::PackageSecrets).to_path_buf();
        Self { root: layout.root().to_path_buf(), package_keys, hardening }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// How many bytes [`Self::wipe`] would remove now. A link counts for nothing, like what cannot be read.
    pub fn bytes(&self) -> u64 {
        bytes_in(&self.root)
    }

    /// Removes the keys of the installed packages and their connectors, with whatever else is in their folder.
    /// They are credentials, so a clear of either level may do it.
    pub fn wipe_package_keys(&self, _: &WipeAuthorization) -> Result<(), DataWipeError> {
        // The folder may be a link: it goes, and what it leads to stays.
        let gone = match fs::symlink_metadata(&self.package_keys) {
            Ok(found) if found.is_dir() => fs::remove_dir_all(&self.package_keys),
            Ok(_) => fs::remove_file(&self.package_keys),
            Err(error) => Err(error),
        };
        match gone {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(DataWipeError::Incomplete { remaining: vec![self.package_keys.clone()] })
            }
            _ => {
                if let Some(folder) = self.package_keys.parent() {
                    let _ = self.hardening.sync_directory(folder);
                }
                Ok(())
            }
        }
    }

    /// Removes every entry directly inside the root (directories with all they hold, files and
    /// links as themselves). Returns how many entries went. A missing root is already clear.
    pub fn wipe(&self, authorization: &WipeAuthorization) -> Result<usize, DataWipeError> {
        if authorization.level() != ClearLevel::Data {
            return Err(DataWipeError::NotAuthorized);
        }
        if self.root.parent().is_none() {
            return Err(DataWipeError::UnsafeRoot);
        }
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(_) => return Err(DataWipeError::Incomplete { remaining: vec![self.root.clone()] }),
        };
        let mut removed = 0usize;
        let mut remaining = Vec::new();
        for entry in entries {
            let Ok(entry) = entry else {
                remaining.push(self.root.clone());
                continue;
            };
            let path = self.root.join(entry.file_name());
            // `file_type` does not follow links: a link to a directory is removed as a file.
            let gone = match entry.file_type() {
                Ok(kind) if kind.is_dir() => fs::remove_dir_all(&path),
                Ok(_) => fs::remove_file(&path),
                Err(error) => Err(error),
            };
            match gone {
                Ok(()) => removed += 1,
                Err(_) => remaining.push(path),
            }
        }
        // The removals are durable once the root's own entry list is.
        let _ = self.hardening.sync_directory(&self.root);
        if remaining.is_empty() { Ok(removed) } else { Err(DataWipeError::Incomplete { remaining }) }
    }
}

fn bytes_in(folder: &Path) -> u64 {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => bytes_in(&entry.path()),
            Ok(kind) if kind.is_file() => entry.metadata().map_or(0, |file| file.len()),
            _ => 0,
        })
        .sum()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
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
        assert_eq!(wiper.bytes(), 11);
        assert_eq!(wiper.wipe(&authorize(ClearLevel::Credentials)), Err(DataWipeError::NotAuthorized));
        for _ in 0..2 {
            assert_eq!(wiper.wipe_package_keys(&authorize(ClearLevel::Credentials)), Ok(()));
            assert!(!layout.path(LayoutKey::PackageSecrets).exists(), "also when there is none");
        }
        assert!(root.0.join("settings.json").exists(), "a credentials clear does not reach the data root");
        assert_eq!((wiper.wipe(&authorize(ClearLevel::Data)), wiper.bytes()), (Ok(3), 0));
        assert!(root.0.is_dir(), "the root itself stays");
        assert_eq!(fs::read_dir(&root.0).unwrap().count(), 0);
        assert_eq!(fs::read(neighbour.join("keep.txt")).unwrap(), b"keep");
        assert_eq!(wiper.wipe(&authorize(ClearLevel::Data)), Ok(0), "an empty root is already clear");
        fs::remove_dir_all(&neighbour).unwrap();
    }
}
