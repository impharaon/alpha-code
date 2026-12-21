//! App-shell state (`AppStateV1`) of one channel data root, committed atomically with a file and
//! a directory sync and guarded by the revision of the bytes the change was based on.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::primitives::{MutationFailure, RevisionToken};
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};
use codepuppy_workspace::{AppStateCommand, AppStateDocument, AppStateV1, decode_app_state, encode_app_state};

use crate::io::{WriteHardening, read_raw, write_durable};

/// Why an app-state change was not committed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AppStateWriteError {
    #[error("the app state changed since it was read")]
    Conflict,
    #[error("the stored app state is unusable; it is kept as is")]
    Corrupt,
    #[error("the app state could not be read")]
    Read(StorageFailure),
    #[error("the app state could not be written")]
    Write(MutationFailure<StorageFailure>),
}

/// The app-shell state file.
#[derive(Clone)]
pub struct AppStateFileStore {
    path: PathBuf,
    hardening: Arc<dyn WriteHardening>,
    queue: Arc<Mutex<()>>,
}

impl std::fmt::Debug for AppStateFileStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppStateFileStore").field("path", &self.path).finish_non_exhaustive()
    }
}

/// The revision of the state a change was based on: `None` for a first run without a file.
pub fn app_state_revision(document: &AppStateDocument) -> Option<&RevisionToken> {
    match document {
        AppStateDocument::Missing { .. } => None,
        AppStateDocument::Valid { revision, .. } | AppStateDocument::Corrupt { revision } => Some(revision),
    }
}

impl AppStateFileStore {
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        Self { path: layout.path(LayoutKey::App).to_path_buf(), hardening, queue: Arc::new(Mutex::new(())) }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Reads and classifies the file. Nothing is created, renamed or repaired.
    pub fn read(&self) -> Result<AppStateDocument, StorageFailure> {
        read_raw(&self.path).map(|raw| decode_app_state(&raw))
    }

    /// Applies `command` to the state read under `expected` and commits it. Another writer's
    /// change in between is a conflict, and a corrupt file is never overwritten implicitly.
    pub fn apply(
        &self,
        expected: Option<&RevisionToken>,
        command: AppStateCommand,
    ) -> Result<AppStateV1, AppStateWriteError> {
        let _serial = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        let current = read_raw(&self.path).map_err(AppStateWriteError::Read)?;
        let document = decode_app_state(&current);
        if app_state_revision(&document) != expected {
            return Err(AppStateWriteError::Conflict);
        }
        let state = match document {
            AppStateDocument::Corrupt { .. } => return Err(AppStateWriteError::Corrupt),
            AppStateDocument::Missing { state } | AppStateDocument::Valid { state, .. } => state,
        };
        let next = state.apply(command);
        if matches!(current, RawReadOutcome::Bytes(_)) && next == state {
            return Ok(next);
        }
        let bytes = encode_app_state(&next)
            .map_err(|_| AppStateWriteError::Write(MutationFailure::definite(StorageFailure::Other)))?;
        write_durable(&self.path, &bytes, Confidentiality::Ordinary, self.hardening.as_ref())
            .map_err(AppStateWriteError::Write)?;
        Ok(next)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::fs;

    use codepuppy_contracts::entities::CanonicalDirectory;

    use super::*;
    use crate::test_support::root;

    #[test]
    fn a_first_run_reads_missing_and_the_first_change_needs_no_revision() {
        let (root, layout, hardening) = root("app-first");
        let store = AppStateFileStore::new(&layout, hardening);
        assert!(matches!(store.read().unwrap(), AppStateDocument::Missing { .. }));
        assert!(!root.0.join("state").exists(), "a read creates nothing");
        let next = store.apply(None, AppStateCommand::CompleteOnboarding).unwrap();
        assert!(next.onboarding_completed);
        let document = store.read().unwrap();
        assert_eq!(document.state(), next);
        let directory = CanonicalDirectory::new("/Users/a/project").unwrap();
        let revision = app_state_revision(&document).cloned();
        let after =
            store.apply(revision.as_ref(), AppStateCommand::SetLastActiveWorkspace(Some(directory.clone()))).unwrap();
        assert_eq!(after.last_active_workspace, Some(directory));
        assert!(after.onboarding_completed, "the earlier change is kept");
    }

    #[test]
    fn a_stale_revision_conflicts_and_a_corrupt_file_is_never_overwritten() {
        let (root, layout, hardening) = root("app-guard");
        let store = AppStateFileStore::new(&layout, hardening);
        store.apply(None, AppStateCommand::CompleteOnboarding).unwrap();
        assert_eq!(store.apply(None, AppStateCommand::SetSurfaceDiagnostics(true)), Err(AppStateWriteError::Conflict));
        let path = root.0.join("state").join("app.json");
        fs::write(&path, b"{\"v\":1,\"pendingRuns\":[]}").unwrap();
        let document = store.read().unwrap();
        assert!(matches!(document, AppStateDocument::Corrupt { .. }));
        let revision = app_state_revision(&document).cloned();
        assert_eq!(
            store.apply(revision.as_ref(), AppStateCommand::CompleteOnboarding),
            Err(AppStateWriteError::Corrupt)
        );
        assert_eq!(fs::read(&path).unwrap(), b"{\"v\":1,\"pendingRuns\":[]}");
    }
}
