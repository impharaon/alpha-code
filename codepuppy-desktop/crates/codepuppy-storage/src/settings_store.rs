//! File-backed implementation of the settings domain ports for one channel data root.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};

use crate::io::{WriteHardening, read_raw, write_durable};
use crate::quarantine::Quarantine;

/// The preferences document of one data root, committed owner-only and atomically. An
/// explicit repair first keeps the unusable bytes under the backups directory.
#[derive(Clone)]
pub struct SettingsFileStore {
    path: PathBuf,
    quarantine: Quarantine,
    hardening: Arc<dyn WriteHardening>,
}

impl SettingsFileStore {
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        let path = layout.path(LayoutKey::Settings).to_path_buf();
        Self { quarantine: Quarantine::new(layout.path(LayoutKey::Backups), &path), path, hardening }
    }

    /// Quarantined copies in sequence order.
    pub fn quarantined(&self) -> Result<Vec<PathBuf>, StorageFailure> {
        self.quarantine.copies()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl std::fmt::Debug for SettingsFileStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingsFileStore").field("path", &self.path).finish_non_exhaustive()
    }
}

impl codepuppy_settings::Ports for SettingsFileStore {
    fn read_document(&self) -> Result<RawReadOutcome, StorageFailure> {
        read_raw(&self.path)
    }

    fn commit_document(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        write_durable(&self.path, bytes, Confidentiality::OwnerOnly, self.hardening.as_ref())
    }

    fn quarantine_corrupt(&self, raw: &[u8]) -> Result<(), StorageFailure> {
        self.quarantine.keep(raw, self.hardening.as_ref())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::fs;
    use std::io::{self, ErrorKind};
    use std::sync::atomic::{AtomicBool, Ordering};

    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout};
    use codepuppy_settings::Ports;

    use super::*;
    use crate::resolve_data_layout;

    #[derive(Default)]
    struct Hardening {
        fail_sync: AtomicBool,
    }

    impl WriteHardening for Hardening {
        fn restrict_to_owner(&self, _path: &Path) -> io::Result<()> {
            Ok(())
        }

        fn sync_directory(&self, _directory: &Path) -> io::Result<()> {
            if self.fail_sync.load(Ordering::SeqCst) { Err(io::Error::from(ErrorKind::Other)) } else { Ok(()) }
        }
    }

    struct Root(PathBuf);

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn store(name: &str, hardening: Arc<Hardening>) -> (SettingsFileStore, Root) {
        let root = std::env::temp_dir().join(format!("cp-quarantine-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let layout = resolve_data_layout(&DataRootLayout {
            channel: BuildChannel::Dev,
            root: DataRoot::new(root.clone()).unwrap(),
        })
        .unwrap();
        (SettingsFileStore::new(&layout, hardening), Root(root))
    }

    #[test]
    fn quarantine_keeps_each_unusable_document_as_the_next_numbered_backup() {
        let (store, root) = store("seq", Arc::new(Hardening::default()));
        assert_eq!(store.quarantined().unwrap(), Vec::<PathBuf>::new());
        assert!(!root.0.exists(), "listing creates nothing");
        store.quarantine_corrupt(b"{\"v\":1,").unwrap();
        store.quarantine_corrupt(b"{\"v\":1,\"ui\":7}").unwrap();
        let copies = store.quarantined().unwrap();
        let names: Vec<String> =
            copies.iter().map(|path| path.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["settings.corrupt-1.bak", "settings.corrupt-2.bak"]);
        assert_eq!(fs::read(&copies[0]).unwrap(), b"{\"v\":1,");
        assert_eq!(fs::read(&copies[1]).unwrap(), b"{\"v\":1,\"ui\":7}");
        assert!(copies.iter().all(|path| path.parent() == Some(root.0.join("state/backups").as_path())));
        assert!(!store.path().exists(), "the live document is not touched");
    }

    #[test]
    fn an_unconfirmed_backup_refuses_the_repair() {
        let hardening = Arc::new(Hardening::default());
        let (store, _root) = store("ambiguous", Arc::clone(&hardening));
        hardening.fail_sync.store(true, Ordering::SeqCst);
        assert_eq!(store.quarantine_corrupt(b"broken"), Err(StorageFailure::Other));
    }
}
