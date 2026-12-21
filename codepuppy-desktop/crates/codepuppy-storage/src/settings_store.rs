//! File-backed implementation of the settings domain ports for one channel data root.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};

use crate::io::{WriteHardening, classify, read_raw, write_durable};

/// Middle part of a quarantined copy's name: `<settings stem>.corrupt-<seq>.bak`.
const QUARANTINE_INFIX: &str = ".corrupt-";
const QUARANTINE_SUFFIX: &str = ".bak";

/// The preferences document of one data root, committed owner-only and atomically. An
/// explicit repair first keeps the unusable bytes under the backups directory.
#[derive(Clone)]
pub struct SettingsFileStore {
    path: PathBuf,
    backups: PathBuf,
    hardening: Arc<dyn WriteHardening>,
}

impl SettingsFileStore {
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        Self {
            path: layout.path(LayoutKey::Settings).to_path_buf(),
            backups: layout.path(LayoutKey::Backups).to_path_buf(),
            hardening,
        }
    }

    fn quarantine_prefix(&self) -> String {
        let stem = self.path.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default();
        format!("{stem}{QUARANTINE_INFIX}")
    }

    /// Quarantined copies in sequence order.
    pub fn quarantined(&self) -> Result<Vec<PathBuf>, StorageFailure> {
        let mut copies = self.quarantined_with_seq()?;
        copies.sort_by_key(|(seq, _)| *seq);
        Ok(copies.into_iter().map(|(_, path)| path).collect())
    }

    fn quarantined_with_seq(&self) -> Result<Vec<(u64, PathBuf)>, StorageFailure> {
        let entries = match fs::read_dir(&self.backups) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(classify(&error)),
            Ok(entries) => entries,
        };
        let prefix = self.quarantine_prefix();
        let mut copies = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| classify(&error))?;
            let name = entry.file_name();
            let seq = name
                .to_str()
                .and_then(|name| name.strip_prefix(prefix.as_str()))
                .and_then(|rest| rest.strip_suffix(QUARANTINE_SUFFIX))
                .and_then(|digits| digits.parse::<u64>().ok());
            if let Some(seq) = seq {
                copies.push((seq, entry.path()));
            }
        }
        Ok(copies)
    }

    fn next_quarantine_path(&self) -> Result<PathBuf, StorageFailure> {
        let next =
            self.quarantined_with_seq()?.iter().map(|(seq, _)| *seq).max().map_or(Some(1), |last| last.checked_add(1));
        let next = next.ok_or(StorageFailure::Other)?;
        Ok(self.backups.join(format!("{}{next}{QUARANTINE_SUFFIX}", self.quarantine_prefix())))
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

    /// Writes `raw` durably and owner-only as the next `<stem>.corrupt-<seq>.bak` under the
    /// backups directory. Only a confirmed durable copy lets the repair replace the document;
    /// an unconfirmed one refuses, so the original bytes are never the only casualty.
    fn quarantine_corrupt(&self, raw: &[u8]) -> Result<(), StorageFailure> {
        let path = self.next_quarantine_path()?;
        match write_durable(&path, raw, Confidentiality::OwnerOnly, self.hardening.as_ref()) {
            Ok(()) => Ok(()),
            Err(MutationFailure::Definite { error }) => Err(error),
            Err(MutationFailure::Ambiguous { .. }) => Err(StorageFailure::Other),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::io;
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
        assert!(copies.iter().all(|path| path.starts_with(&store.backups)));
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
