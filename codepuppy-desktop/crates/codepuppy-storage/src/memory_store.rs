//! The user-readable long-term memory files (ADR-025#workspace): one markdown file per scope in one
//! memory directory. The composition root decides where that directory is; this store only names
//! the files inside it. Owner-only, atomic, with a file and a directory sync, and a commit lands
//! only while the file is still the revision it was based on.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::primitives::{MutationFailure, RevisionToken};
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome};
use codepuppy_workspace::{MemoryCommitError, MemoryPorts, MemoryScope, memory_revision};

use crate::io::{WriteHardening, read_raw, write_durable};

/// Name of the memory directory inside the user's visible workspace directory.
const MEMORY_DIR: &str = "Memory";
/// Name of the memory directory inside the data root's state.
const STATE_MEMORY_DIR: &str = "memory";
const USER_PRIVATE_FILE: &str = "user-private.md";
const PROJECT_PREFIX: &str = "project-";
const SUFFIX: &str = ".md";

/// The memory directory inside the user's visible workspace directory.
pub fn user_memory_dir(user_workspace: &Path) -> PathBuf {
    user_workspace.join(MEMORY_DIR)
}

/// The memory directory inside the data root (`state/memory`): a data clear takes it with the rest.
pub fn data_root_memory_dir(layout: &ResolvedDataLayout) -> PathBuf {
    layout.path(LayoutKey::State).join(STATE_MEMORY_DIR)
}

/// The memory files of one user. Clones share one commit queue.
#[derive(Clone)]
pub struct MemoryFileStore {
    dir: PathBuf,
    hardening: Arc<dyn WriteHardening>,
    queue: Arc<Mutex<()>>,
}

impl std::fmt::Debug for MemoryFileStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryFileStore").field("dir", &self.dir).finish_non_exhaustive()
    }
}

impl MemoryFileStore {
    pub fn new(dir: PathBuf, hardening: Arc<dyn WriteHardening>) -> Self {
        Self { dir, hardening, queue: Arc::new(Mutex::new(())) }
    }

    /// The directory holding the files.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The file holding `scope`. A project id is already restricted to a safe file name segment;
    /// any byte outside `[A-Za-z0-9_-]` is replaced so no id can name a path outside the directory.
    pub fn path(&self, scope: &MemoryScope) -> PathBuf {
        match scope {
            MemoryScope::UserPrivate => self.dir.join(USER_PRIVATE_FILE),
            MemoryScope::Project(project) => {
                let safe: String = project
                    .as_str()
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
                    .collect();
                self.dir.join(format!("{PROJECT_PREFIX}{safe}{SUFFIX}"))
            }
        }
    }
}

impl MemoryPorts for MemoryFileStore {
    fn read_memory(&self, scope: &MemoryScope) -> Result<RawReadOutcome, codepuppy_contracts::storage::StorageFailure> {
        read_raw(&self.path(scope))
    }

    /// Re-reads the file under the store's queue and writes only when it is still `expected`.
    fn commit_memory(
        &self,
        scope: &MemoryScope,
        expected: Option<&RevisionToken>,
        bytes: &[u8],
    ) -> Result<(), MutationFailure<MemoryCommitError>> {
        let _serial = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        let path = self.path(scope);
        if let Some(expected) = expected {
            let stored =
                read_raw(&path).map_err(|failure| MutationFailure::definite(MemoryCommitError::Storage(failure)))?;
            if memory_revision(&stored) != *expected {
                return Err(MutationFailure::definite(MemoryCommitError::RevisionConflict));
            }
        }
        write_durable(&path, bytes, Confidentiality::OwnerOnly, self.hardening.as_ref()).map_err(
            |failure| match failure {
                MutationFailure::Definite { error } => MutationFailure::definite(MemoryCommitError::Storage(error)),
                MutationFailure::Ambiguous { correlation_id, cause } => {
                    MutationFailure::Ambiguous { correlation_id, cause }
                }
            },
        )
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::ProjectId;

    use super::*;
    use crate::test_support::root;

    #[test]
    fn each_scope_has_its_own_owner_only_file_inside_the_directory() {
        let (root, _, hardening) = root("memory");
        let dir = user_memory_dir(&root.0);
        let store = MemoryFileStore::new(dir.clone(), hardening.clone());
        let project = MemoryScope::Project(ProjectId::new("proj-1").unwrap());
        assert_eq!(store.read_memory(&project), Ok(RawReadOutcome::Missing));
        store.commit_memory(&MemoryScope::UserPrivate, None, b"- [x] one").unwrap();
        store.commit_memory(&project, None, b"- [x] two").unwrap();
        assert_eq!(store.read_memory(&MemoryScope::UserPrivate), Ok(RawReadOutcome::Bytes(b"- [x] one".to_vec())));
        assert_eq!(store.read_memory(&project), Ok(RawReadOutcome::Bytes(b"- [x] two".to_vec())));
        assert_eq!(hardening.restricted(), 2);
        assert!(store.path(&project).starts_with(&dir));
    }

    #[test]
    fn a_commit_based_on_a_revision_that_is_gone_writes_nothing() {
        let (root, layout, hardening) = root("memory-cas");
        let dir = data_root_memory_dir(&layout);
        assert!(dir.starts_with(&root.0), "the memory lives inside the data root");
        let store = MemoryFileStore::new(dir, hardening);
        let scope = MemoryScope::UserPrivate;
        let missing = memory_revision(&RawReadOutcome::Missing);
        store.commit_memory(&scope, Some(&missing), b"- [x] one\n").unwrap();
        let first = memory_revision(&store.read_memory(&scope).unwrap());
        // The user's editor saves the file after the desktop read it.
        std::fs::write(store.path(&scope), b"- [x] one\n- [x] by hand\n").unwrap();
        assert_eq!(
            store.commit_memory(&scope, Some(&first), b"- [x] two\n"),
            Err(MutationFailure::definite(MemoryCommitError::RevisionConflict))
        );
        assert_eq!(std::fs::read(store.path(&scope)).unwrap(), b"- [x] one\n- [x] by hand\n");
        let now = memory_revision(&store.read_memory(&scope).unwrap());
        store.commit_memory(&scope, Some(&now), b"- [x] two\n").unwrap();
        assert_eq!(store.read_memory(&scope).unwrap(), RawReadOutcome::Bytes(b"- [x] two\n".to_vec()));
    }
}
