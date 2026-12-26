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
use crate::layout::relative_path;

/// Outcome of an opened-root wipe performed by [`RootWipePort`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RootWipeOutcome {
    /// `removed` top-level entries went; `remaining` relative paths below the root stayed.
    Wiped { removed: usize, remaining: Vec<PathBuf> },
    /// Another directory stands at the data root path; nothing was deleted.
    ForeignRoot,
}

/// Platform-backed directory wiper that verifies data-root ownership right before opening the root
/// handle and deletes entries strictly relative to that opened handle.
pub trait RootWipePort: Send + Sync {
    fn wipe_root(&self, root: &Path) -> RootWipeOutcome;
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
    package_keys: PathBuf,
    package_keys_rel: PathBuf,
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
        let package_keys = layout.path(LayoutKey::PackageSecrets).to_path_buf();
        let package_keys_rel = PathBuf::from(relative_path(LayoutKey::PackageSecrets));
        Self { root: layout.root().to_path_buf(), package_keys, package_keys_rel, hardening, wiper: None }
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

    /// How many bytes [`Self::wipe`] would remove now. A link counts for nothing, like what cannot be read.
    pub fn bytes(&self) -> u64 {
        bytes_in(&self.root)
    }

    /// Removes the keys of the installed packages and their connectors, with whatever else is in their folder.
    /// They are credentials, so a clear of either level may do it.
    pub fn wipe_package_keys(&self, _: &WipeAuthorization) -> Result<(), DataWipeError> {
        let outcome = match &self.wiper {
            Some(wiper) => wiper.wipe_subpath(&self.root, &self.package_keys_rel),
            None => fallback_wipe_subpath(&self.root, &self.package_keys_rel),
        };
        match outcome {
            RootWipeOutcome::ForeignRoot => Err(DataWipeError::ForeignRoot),
            RootWipeOutcome::Wiped { remaining, .. } if remaining.is_empty() => {
                if let Some(folder) = self.package_keys.parent() {
                    let _ = self.hardening.sync_directory(folder);
                }
                Ok(())
            }
            RootWipeOutcome::Wiped { remaining, .. } => Err(DataWipeError::Incomplete {
                remaining: remaining.into_iter().map(|rel| self.root.join(rel)).collect(),
            }),
        }
    }

    /// Removes every entry inside the root and classifies any remaining entries between connector
    /// credentials (`credentials/packages`, `opencode.db`) and general app data.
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
        let outcome = match &self.wiper {
            Some(wiper) => wiper.wipe_root(&self.root),
            None => fallback_wipe_root(&self.root),
        };
        let (removed, remaining) = match outcome {
            RootWipeOutcome::ForeignRoot => return Err(DataWipeError::ForeignRoot),
            RootWipeOutcome::Wiped { removed, remaining } => (removed, remaining),
        };
        let _ = self.hardening.sync_directory(&self.root);
        let connectors_stayed =
            remaining.iter().any(|rel| rel.starts_with(&self.package_keys_rel) || rel == Path::new("opencode.db"));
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

fn fallback_remove_relative(base: &Path, rel: &Path, remaining: &mut Vec<PathBuf>) -> bool {
    let full = base.join(rel);
    let meta = match fs::symlink_metadata(&full) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return true,
        Err(_) => {
            remaining.push(rel.to_path_buf());
            return false;
        }
    };
    if meta.file_type().is_dir() {
        let before = remaining.len();
        match fs::read_dir(&full) {
            Ok(entries) => {
                for entry in entries {
                    match entry {
                        Ok(entry) => {
                            let child = rel.join(entry.file_name());
                            fallback_remove_relative(base, &child, remaining);
                        }
                        Err(_) => remaining.push(rel.to_path_buf()),
                    }
                }
            }
            Err(_) => remaining.push(rel.to_path_buf()),
        }
        if remaining.len() > before {
            return false;
        }
        if fs::remove_dir(&full).is_ok() {
            true
        } else {
            remaining.push(rel.to_path_buf());
            false
        }
    } else if fs::remove_file(&full).is_ok() {
        true
    } else {
        remaining.push(rel.to_path_buf());
        false
    }
}

fn fallback_wipe_root(root: &Path) -> RootWipeOutcome {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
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
                if fallback_remove_relative(root, &rel, &mut remaining) {
                    removed += 1;
                }
            }
            Err(_) => remaining.push(PathBuf::new()),
        }
    }
    RootWipeOutcome::Wiped { removed, remaining }
}

fn fallback_wipe_subpath(root: &Path, relative: &Path) -> RootWipeOutcome {
    let mut remaining = Vec::new();
    let full = root.join(relative);
    match fs::symlink_metadata(&full) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return RootWipeOutcome::Wiped { removed: 0, remaining: Vec::new() };
        }
        _ => {}
    }
    let removed = usize::from(fallback_remove_relative(root, relative, &mut remaining));
    RootWipeOutcome::Wiped { removed, remaining }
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
