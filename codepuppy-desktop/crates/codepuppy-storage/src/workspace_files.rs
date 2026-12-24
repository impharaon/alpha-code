//! Writes the files the user edits in an open folder: whole, as one step and made durable, with the
//! permissions the file had. What may be written, and over what, the workspace domain decided before.

use std::io::{self, ErrorKind};
use std::path::Path;
use std::sync::Arc;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::Confidentiality;
use codepuppy_workspace::{FileFailure, FileReplacePort};

use crate::io::{WriteHardening, classify, write_durable_if};

/// Gives the second file the permissions of the first, and refuses when nobody may write that one.
pub type KeepPermissions = fn(&Path, &Path) -> io::Result<()>;

#[derive(Clone)]
pub struct WorkspaceFileStore {
    hardening: Arc<dyn WriteHardening>,
    keep_permissions: KeepPermissions,
}

impl std::fmt::Debug for WorkspaceFileStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkspaceFileStore").finish_non_exhaustive()
    }
}

impl WorkspaceFileStore {
    pub fn new(hardening: Arc<dyn WriteHardening>, keep_permissions: KeepPermissions) -> Self {
        Self { hardening, keep_permissions }
    }
}

/// Lets a file that is written anew keep the permissions of the one it takes the place of.
struct InPlaceOf<'a> {
    original: &'a Path,
    store: &'a WorkspaceFileStore,
}

impl WriteHardening for InPlaceOf<'_> {
    fn restrict_to_owner(&self, path: &Path) -> io::Result<()> {
        (self.store.keep_permissions)(self.original, path)
    }

    fn sync_directory(&self, directory: &Path) -> io::Result<()> {
        self.store.hardening.sync_directory(directory)
    }
}

impl FileReplacePort for WorkspaceFileStore {
    fn replace(
        &self,
        root: &CanonicalDirectory,
        place: &str,
        expected: Option<&[u8]>,
        bytes: &[u8],
    ) -> Result<(), MutationFailure<FileFailure>> {
        let file = Path::new(root.as_str()).join(place);
        // `OwnerOnly` hands the new file over before anything is in it; it then gets what the old one had.
        let permissions = if file.exists() { Confidentiality::OwnerOnly } else { Confidentiality::Ordinary };
        let as_expected = || {
            let now = match std::fs::read(&file) {
                Err(error) if error.kind() == ErrorKind::NotFound => None,
                read => Some(read.map_err(|error| classify(&error))?),
            };
            if now.as_deref() == expected { Ok(()) } else { Err(FileFailure::Changed) }
        };
        write_durable_if(&file, bytes, permissions, &InPlaceOf { original: &file, store: self }, as_expected)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::fs;
    use std::sync::atomic::Ordering;

    use super::*;
    use crate::test_support::{Counting, root};

    #[test]
    fn a_file_takes_the_permissions_of_the_one_it_replaces_and_a_new_one_has_none_to_take() {
        let (scratch, _, hardening) = root("workspace-files");
        fs::create_dir_all(&scratch.0).unwrap();
        let folder = CanonicalDirectory::new(scratch.0.to_str().unwrap()).unwrap();
        fs::write(scratch.0.join("a.txt"), "one").unwrap();

        // Stands for the platform's own, which another crate tests: marks the copy, or refuses.
        let marks: KeepPermissions = |original, copy| {
            assert!(original.ends_with("a.txt"));
            fs::write(copy.with_file_name("asked"), "")
        };
        let store = WorkspaceFileStore::new(Arc::clone(&hardening) as Arc<dyn WriteHardening>, marks);
        store.replace(&folder, "deep/new.txt", None, b"new").unwrap();
        assert_eq!(fs::read(scratch.0.join("deep/new.txt")).unwrap(), b"new");
        assert!(!scratch.0.join("deep/asked").exists());
        store.replace(&folder, "a.txt", Some(b"one"), b"two").unwrap();
        assert!(scratch.0.join("asked").exists());
        assert_eq!(fs::read(scratch.0.join("a.txt")).unwrap(), b"two");
        assert_eq!((hardening.restricted(), hardening.synced.load(Ordering::SeqCst)), (0, 2));

        let refuses: KeepPermissions = |_, _| Err(io::Error::from(ErrorKind::PermissionDenied));
        let store = WorkspaceFileStore::new(Arc::new(Counting::default()), refuses);
        assert_eq!(
            store.replace(&folder, "a.txt", Some(b"two"), b"three"),
            Err(MutationFailure::definite(FileFailure::NoPermission))
        );
        assert_eq!(fs::read(scratch.0.join("a.txt")).unwrap(), b"two", "it is as it was");
    }
    #[test]
    fn a_change_that_comes_while_the_new_file_is_prepared_is_not_written_over() {
        let (scratch, _, hardening) = root("workspace-files-meanwhile");
        fs::create_dir_all(&scratch.0).unwrap();
        let folder = CanonicalDirectory::new(scratch.0.to_str().unwrap()).unwrap();
        let file = scratch.0.join("a.txt");
        fs::write(&file, "one").unwrap();
        // The last thing asked about the original before the new file takes its place.
        let writes: KeepPermissions = |original, _| fs::write(original, "theirs");
        let store = WorkspaceFileStore::new(Arc::clone(&hardening) as Arc<dyn WriteHardening>, writes);
        let changed = Err(MutationFailure::definite(FileFailure::Changed));
        assert_eq!(store.replace(&folder, "a.txt", Some(b"one"), b"two"), changed);
        assert_eq!(fs::read_to_string(&file).unwrap(), "theirs");
        assert_eq!(store.replace(&folder, "a.txt", None, b"two"), changed, "one that was gone is there again");
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1, "nothing is left of what was prepared");
        fs::remove_file(&file).unwrap();
        assert_eq!(store.replace(&folder, "a.txt", Some(b"theirs"), b"two"), changed);
        assert!(!file.exists());
    }
}
