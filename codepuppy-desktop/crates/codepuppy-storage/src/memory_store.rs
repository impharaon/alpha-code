//! The folder of the user's memories (ADR-025#workspace): `Memory` in the folder they work in while they have no project,
//! where version 0.3.10 keeps them too. The files are the user's: they lie open beside whatever else the user puts there,
//! and nothing here touches one that is no memory. The composition root decides where that folder is.
//!
//! What engines read of them is a copy in the data root ([`MemoryContextStore`]).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, RevisionToken, UtcTimestamp};
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};
use codepuppy_workspace::{
    MEMORY_CONTEXT_DIR, MemoryCommitError, MemoryContextPorts, MemoryFile, MemoryMark, MemoryPorts, ReadContext,
};

use crate::io::{WriteHardening, classify, names_in, read_files, read_raw, write_durable};

/// Name of the memory directory inside the user's visible workspace directory.
const MEMORY_DIR: &str = "Memory";
const SUFFIX: &str = ".md";

/// The memory directory inside the user's visible workspace directory.
fn user_memory_dir(user_workspace: &Path) -> PathBuf {
    user_workspace.join(MEMORY_DIR)
}

/// The memory files of one user. Clones share one commit queue.
#[derive(Clone)]
pub struct MemoryFileStore {
    /// `None` where the user has no folder: there are no memories then, and none can be stored.
    dir: Option<PathBuf>,
    hardening: Arc<dyn WriteHardening>,
    queue: Arc<Mutex<()>>,
}

impl std::fmt::Debug for MemoryFileStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryFileStore").field("dir", &self.dir).finish_non_exhaustive()
    }
}

impl MemoryFileStore {
    /// The files below `user_folder`, the one they work in while they have no project.
    pub fn new(user_folder: Option<&Path>, hardening: Arc<dyn WriteHardening>) -> Self {
        Self { dir: user_folder.map(user_memory_dir), hardening, queue: Arc::new(Mutex::new(())) }
    }

    fn dir(&self) -> Result<&Path, StorageFailure> {
        self.dir.as_deref().ok_or(StorageFailure::Other)
    }

    /// The paths of the memory files by their names, with what the disk says of them. A folder or a link of such a name
    /// is none.
    fn listed(&self) -> Result<Vec<(String, PathBuf, std::fs::Metadata)>, StorageFailure> {
        let Some(dir) = &self.dir else { return Ok(Vec::new()) };
        let names = names_in(dir)?.into_iter().filter_map(|name| name.into_string().ok());
        let names = names.filter(|name| name.ends_with(SUFFIX) && !name.starts_with('.'));
        let of = |name: String| {
            let path = dir.join(&name);
            let file = std::fs::symlink_metadata(&path).ok()?;
            file.is_file().then_some((name, path, file))
        };
        Ok(names.filter_map(of).collect())
    }

    /// Where the memory file `name` is. A name that leads anywhere else is none.
    fn path(&self, name: &str) -> Result<PathBuf, MutationFailure<MemoryCommitError>> {
        let is_name = Path::new(name).file_name().is_some_and(|own| own == name);
        let dir = self.dir().map_err(refused)?;
        is_name.then(|| dir.join(name)).ok_or_else(|| refused(StorageFailure::OutsideDataRoot))
    }

    /// `Ok` while the file at `path` is still at `expected`. Asked under the queue.
    fn is_at(path: &Path, expected: Option<&RevisionToken>) -> Result<(), MutationFailure<MemoryCommitError>> {
        let stored = match read_raw(path).map_err(refused)? {
            RawReadOutcome::Missing => None,
            RawReadOutcome::Bytes(bytes) => Some(RevisionToken::of_bytes(&bytes)),
        };
        (stored.as_ref() == expected)
            .then_some(())
            .ok_or(MutationFailure::definite(MemoryCommitError::RevisionConflict))
    }
}

const fn refused(failure: StorageFailure) -> MutationFailure<MemoryCommitError> {
    MutationFailure::Definite { error: MemoryCommitError::Storage(failure) }
}

fn changed_at(file: &std::fs::Metadata) -> UtcTimestamp {
    let since = file.modified().ok().and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok());
    let millis = since.and_then(|since| i64::try_from(since.as_millis()).ok());
    millis.map_or(UtcTimestamp::UNIX_EPOCH, UtcTimestamp::from_epoch_millis)
}

impl MemoryPorts for MemoryFileStore {
    fn files(&self) -> Result<Vec<MemoryFile>, StorageFailure> {
        let read = |(name, path, file): (String, PathBuf, std::fs::Metadata)| {
            let bytes = match read_raw(&path) {
                // It went between the two looks.
                Ok(RawReadOutcome::Missing) => return None,
                Ok(RawReadOutcome::Bytes(bytes)) => Ok(bytes),
                Err(failure) => Err(failure),
            };
            Some(MemoryFile { updated_at: changed_at(&file), name, bytes })
        };
        Ok(self.listed()?.into_iter().filter_map(read).collect())
    }

    fn marks(&self) -> Result<Vec<MemoryMark>, StorageFailure> {
        let mark = |(name, _, file): (String, PathBuf, std::fs::Metadata)| {
            let (written, len) = (file.modified().ok(), file.len());
            MemoryMark { name, written, len }
        };
        let mut marks: Vec<_> = self.listed()?.into_iter().map(mark).collect();
        marks.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(marks)
    }

    fn commit(
        &self,
        name: &str,
        expected: Option<&RevisionToken>,
        bytes: &[u8],
    ) -> Result<(), MutationFailure<MemoryCommitError>> {
        let path = self.path(name)?;
        let _serial = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        Self::is_at(&path, expected)?;
        write_durable(&path, bytes, Confidentiality::OwnerOnly, self.hardening.as_ref()).map_err(
            |failure| match failure {
                MutationFailure::Definite { error } => refused(error),
                MutationFailure::Ambiguous { correlation_id, cause } => {
                    MutationFailure::Ambiguous { correlation_id, cause }
                }
            },
        )
    }

    fn remove(&self, name: &str, expected: &RevisionToken) -> Result<(), MutationFailure<MemoryCommitError>> {
        let path = self.path(name)?;
        let _serial = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        Self::is_at(&path, Some(expected))?;
        std::fs::remove_file(&path).map_err(|error| refused(classify(&error)))?;
        let synced = self.dir().map_or(Ok(()), |dir| self.hardening.sync_directory(dir));
        synced.map_err(|_| MutationFailure::Ambiguous {
            correlation_id: name.to_owned(),
            cause: AmbiguousCause::DurabilityUnconfirmed,
        })
    }

    fn folder(&self) -> Result<PathBuf, StorageFailure> {
        let dir = self.dir()?;
        std::fs::create_dir_all(dir).map_err(|error| classify(&error))?;
        Ok(dir.to_owned())
    }
}

/// The files of the data root a running engine reads the memories from.
pub struct MemoryContextStore {
    folder: PathBuf,
    hardening: Arc<dyn WriteHardening>,
}

impl MemoryContextStore {
    /// Those of the data root `root`.
    pub fn new(root: &Path, hardening: Arc<dyn WriteHardening>) -> Self {
        Self { folder: root.join(MEMORY_CONTEXT_DIR), hardening }
    }
}

impl MemoryContextPorts for MemoryContextStore {
    fn written(&self) -> Result<Option<Vec<ReadContext>>, StorageFailure> {
        read_files(&self.folder)
    }

    fn put(&self, name: &str, text: &str) -> Result<(), MutationFailure<StorageFailure>> {
        let path = self.folder.join(name);
        let says_so = || matches!(read_raw(&path), Ok(RawReadOutcome::Bytes(kept)) if kept == text.as_bytes());
        if says_so() {
            return Ok(());
        }
        let written = write_durable(&path, text.as_bytes(), Confidentiality::OwnerOnly, self.hardening.as_ref());
        // An engine reads what is there, also when nobody could confirm that it survives a power cut.
        if says_so() { Ok(()) } else { written }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::fs;
    use std::process::Command;

    use super::*;
    use crate::test_support::root;

    fn at(bytes: &[u8]) -> RevisionToken {
        RevisionToken::of_bytes(bytes)
    }

    const CHANGED: Result<(), MutationFailure<MemoryCommitError>> =
        Err(MutationFailure::Definite { error: MemoryCommitError::RevisionConflict });

    #[test]
    fn only_the_markdown_files_that_lie_in_the_folder_are_memories() {
        let (root, _, hardening) = root("memory-names");
        let store = MemoryFileStore::new(Some(&root.0.join("code-puppy")), hardening.clone());
        let dir = root.0.join("code-puppy").join("Memory");
        assert_eq!((store.files(), store.marks()), (Ok(Vec::new()), Ok(Vec::new())), "there is no folder yet");
        assert!(!dir.exists(), "a look makes none");
        assert_eq!(store.folder().unwrap(), dir);

        fs::write(dir.join("one.md"), b"one").unwrap();
        fs::write(dir.join(".hidden.md"), b"x").unwrap();
        fs::write(dir.join("picture.png"), b"x").unwrap();
        fs::create_dir(dir.join("folder.md")).unwrap();
        // Where the system has no such program there is no link either.
        let _ = Command::new("/bin/ln").arg("-s").arg(root.0.join("elsewhere")).arg(dir.join("link.md")).status();
        let files = store.files().unwrap();
        assert_eq!(
            files.iter().map(|file| (file.name.as_str(), file.bytes.clone())).collect::<Vec<_>>(),
            [("one.md", Ok(b"one".to_vec()))]
        );
        assert!(files[0].updated_at > UtcTimestamp::UNIX_EPOCH);
        assert_eq!(store.marks().unwrap().iter().map(|mark| mark.len).collect::<Vec<_>>(), [3]);
        // A name that leads out of the folder is no memory.
        let outside = store.commit("../out.md", None, b"x");
        assert_eq!(outside, Err(refused(StorageFailure::OutsideDataRoot)));
        assert_eq!(store.remove("../code-puppy", &at(b"")), outside);
        assert!(!root.0.join("code-puppy").join("out.md").exists());

        // Without a folder of the user there are none, and nothing is written anywhere.
        let nowhere = MemoryFileStore::new(None, hardening);
        assert_eq!((nowhere.files(), nowhere.marks()), (Ok(Vec::new()), Ok(Vec::new())));
        assert_eq!(nowhere.commit("one.md", None, b"x"), Err(refused(StorageFailure::Other)));
        assert_eq!(nowhere.folder(), Err(StorageFailure::Other));
    }

    #[test]
    fn a_change_goes_by_what_is_stored_and_touches_no_other_file() {
        let (root, _, hardening) = root("memory-cas");
        let store = MemoryFileStore::new(Some(&root.0), hardening.clone());
        let dir = root.0.join("Memory");
        store.commit("one.md", None, b"one").unwrap();
        assert_eq!(hardening.restricted(), 1, "it is the user's alone");
        fs::write(dir.join("notes.txt"), b"mine").unwrap();
        assert_eq!(store.commit("one.md", None, b"another"), CHANGED, "a new one takes nobody's place");
        let first = store.marks().unwrap();

        // The user's editor saves the file after the desktop read it.
        fs::write(dir.join("one.md"), b"by hand").unwrap();
        assert_ne!(store.marks().unwrap(), first);
        assert_eq!(store.commit("one.md", Some(&at(b"one")), b"two"), CHANGED);
        assert_eq!(store.remove("one.md", &at(b"one")), CHANGED);
        assert_eq!(fs::read(dir.join("one.md")).unwrap(), b"by hand");
        store.commit("one.md", Some(&at(b"by hand")), b"two").unwrap();
        store.remove("one.md", &at(b"two")).unwrap();
        assert_eq!(store.remove("one.md", &at(b"two")), CHANGED);
        assert_eq!(fs::read(dir.join("notes.txt")).unwrap(), b"mine");
        assert_eq!(store.files(), Ok(Vec::new()));
    }
}
