//! The user-readable long-term memory files (ADR-025/031): one markdown file per scope in the
//! user's own memory directory. The composition root decides where that directory is; this store
//! only names the files inside it. Owner-only, atomic, with a file and a directory sync.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};
use codepuppy_workspace::{MemoryPorts, MemoryScope};

use crate::io::{WriteHardening, read_raw, write_durable};

/// Name of the memory directory inside the user's visible workspace directory.
const MEMORY_DIR: &str = "Memory";
const USER_PRIVATE_FILE: &str = "user-private.md";
const PROJECT_PREFIX: &str = "project-";
const SUFFIX: &str = ".md";

/// The memory directory inside the user's visible workspace directory.
pub fn user_memory_dir(user_workspace: &Path) -> PathBuf {
    user_workspace.join(MEMORY_DIR)
}

/// The memory files of one user.
#[derive(Clone)]
pub struct MemoryFileStore {
    dir: PathBuf,
    hardening: Arc<dyn WriteHardening>,
}

impl std::fmt::Debug for MemoryFileStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryFileStore").field("dir", &self.dir).finish_non_exhaustive()
    }
}

impl MemoryFileStore {
    pub fn new(dir: PathBuf, hardening: Arc<dyn WriteHardening>) -> Self {
        Self { dir, hardening }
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
    fn read_memory(&self, scope: &MemoryScope) -> Result<RawReadOutcome, StorageFailure> {
        read_raw(&self.path(scope))
    }

    fn commit_memory(&self, scope: &MemoryScope, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        write_durable(&self.path(scope), bytes, Confidentiality::OwnerOnly, self.hardening.as_ref())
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
        store.commit_memory(&MemoryScope::UserPrivate, b"- [x] one").unwrap();
        store.commit_memory(&project, b"- [x] two").unwrap();
        assert_eq!(store.read_memory(&MemoryScope::UserPrivate), Ok(RawReadOutcome::Bytes(b"- [x] one".to_vec())));
        assert_eq!(store.read_memory(&project), Ok(RawReadOutcome::Bytes(b"- [x] two".to_vec())));
        assert_eq!(hardening.restricted(), 2);
        assert!(store.path(&project).starts_with(&dir));
    }
}
