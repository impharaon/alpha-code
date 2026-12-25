//! App-shell state (`AppStateV1`) of one channel data root, committed atomically with a file and
//! a directory sync. This store is the sole writer in this process: updates run one after the
//! other under one lock, re-read if another process changes the file meanwhile, and carry any
//! deferred silent changes forward into the next successful commit.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::primitives::{MutationFailure, RevisionToken};
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};
use codepuppy_workspace::{
    AppStateCommand, AppStateDocument, AppStateV1, LayoutChange, decode_app_state, encode_app_state,
};

use crate::io::{WriteHardening, classify, read_raw, write_durable_by};

/// Maximum times an update re-reads when another process changes the file during the commit.
const EXTERNAL_ATTEMPTS: usize = 64;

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

enum PutError {
    Changed,
    Storage(StorageFailure),
}

impl From<StorageFailure> for PutError {
    fn from(failure: StorageFailure) -> Self {
        Self::Storage(failure)
    }
}

/// The app-shell state file.
#[derive(Clone)]
pub struct AppStateFileStore {
    path: PathBuf,
    hardening: Arc<dyn WriteHardening>,
    /// Serializes writes in this process and holds silent changes whose earlier write failed so
    /// the next successful write commits them together.
    queue: Arc<Mutex<Vec<AppStateCommand>>>,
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

fn push_deferred(pending: &mut Vec<AppStateCommand>, command: AppStateCommand) {
    pending.retain(|earlier| {
        !matches!(
            (earlier, &command),
            (AppStateCommand::SetLastVersion(_), AppStateCommand::SetLastVersion(_))
                | (
                    AppStateCommand::ChangeSidebar(LayoutChange::ResizeSidebar(_)),
                    AppStateCommand::ChangeSidebar(LayoutChange::ResizeSidebar(_)),
                )
                | (
                    AppStateCommand::ChangeSidebar(LayoutChange::CloseSidebar(_)),
                    AppStateCommand::ChangeSidebar(LayoutChange::CloseSidebar(_)),
                )
                | (
                    AppStateCommand::ChangeSidebar(LayoutChange::Zoom(_)),
                    AppStateCommand::ChangeSidebar(LayoutChange::Zoom(_)),
                )
        )
    });
    pending.push(command);
}

impl AppStateFileStore {
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        Self { path: layout.path(LayoutKey::App).to_path_buf(), hardening, queue: Arc::new(Mutex::new(Vec::new())) }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Reads and classifies the file without taking the write lock. Nothing is created, renamed or repaired.
    pub fn read(&self) -> Result<AppStateDocument, StorageFailure> {
        read_raw(&self.path).map(|raw| decode_app_state(&raw))
    }

    /// Applies `command` to what is stored now (along with any earlier deferred silent changes) and
    /// commits the result. On failure `command` is not deferred.
    pub fn update(&self, command: AppStateCommand) -> Result<AppStateV1, AppStateWriteError> {
        self.commit_commands(std::slice::from_ref(&command), false)
    }

    /// Applies `commands` in order to what is stored now (along with any earlier deferred silent
    /// changes) in one atomic commit. On failure `commands` are not deferred.
    pub fn update_many(&self, commands: &[AppStateCommand]) -> Result<AppStateV1, AppStateWriteError> {
        self.commit_commands(commands, false)
    }

    /// Like [`Self::update`], but keeps `command` if the write fails so the next successful update
    /// writes it along with itself. For silent updates (sidebar layout, last version).
    pub fn update_or_defer(&self, command: AppStateCommand) -> Result<AppStateV1, AppStateWriteError> {
        self.commit_commands(std::slice::from_ref(&command), true)
    }

    /// Like [`Self::update_many`], but keeps `commands` if the write fails so the next successful
    /// update writes them along with itself. For silent updates (sidebar layout, last version).
    pub fn update_many_or_defer(&self, commands: &[AppStateCommand]) -> Result<AppStateV1, AppStateWriteError> {
        self.commit_commands(commands, true)
    }

    /// Drops deferred changes that have not reached disk (used when the data root is cleared).
    pub fn forget_pending(&self) {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }

    fn commit_commands(
        &self,
        commands: &[AppStateCommand],
        defer_on_failure: bool,
    ) -> Result<AppStateV1, AppStateWriteError> {
        let mut pending = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        match self.commit_with_pending(&pending, commands) {
            Ok(state) => {
                pending.clear();
                Ok(state)
            }
            Err(error) => {
                if defer_on_failure {
                    for command in commands {
                        push_deferred(&mut pending, command.clone());
                    }
                }
                Err(error)
            }
        }
    }

    fn commit_with_pending(
        &self,
        pending: &[AppStateCommand],
        commands: &[AppStateCommand],
    ) -> Result<AppStateV1, AppStateWriteError> {
        for _ in 0..EXTERNAL_ATTEMPTS {
            let current = read_raw(&self.path).map_err(AppStateWriteError::Read)?;
            let document = decode_app_state(&current);
            let state = match document {
                AppStateDocument::Corrupt { .. } => return Err(AppStateWriteError::Corrupt),
                AppStateDocument::Missing { state } | AppStateDocument::Valid { state, .. } => state,
            };
            let next = pending.iter().chain(commands).fold(state.clone(), |acc, command| acc.apply(command.clone()));
            if next == state {
                return Ok(next);
            }
            let bytes = encode_app_state(&next)
                .map_err(|_| AppStateWriteError::Write(MutationFailure::definite(StorageFailure::Other)))?;
            let expected = match &current {
                RawReadOutcome::Missing => None,
                RawReadOutcome::Bytes(bytes) => Some(bytes.as_slice()),
            };
            match self.replace(&bytes, expected) {
                Ok(()) => return Ok(next),
                Err(MutationFailure::Definite { error: PutError::Changed }) => std::thread::yield_now(),
                Err(MutationFailure::Definite { error: PutError::Storage(failure) }) => {
                    return Err(AppStateWriteError::Write(MutationFailure::definite(failure)));
                }
                Err(MutationFailure::Ambiguous { correlation_id, cause }) => {
                    return Err(AppStateWriteError::Write(MutationFailure::Ambiguous { correlation_id, cause }));
                }
            }
        }
        Err(AppStateWriteError::Conflict)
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
        let expected_bytes = match &current {
            RawReadOutcome::Missing => None,
            RawReadOutcome::Bytes(bytes) => Some(bytes.as_slice()),
        };
        match self.replace(&bytes, expected_bytes) {
            Ok(()) => Ok(next),
            Err(MutationFailure::Definite { error: PutError::Changed }) => Err(AppStateWriteError::Conflict),
            Err(MutationFailure::Definite { error: PutError::Storage(failure) }) => {
                Err(AppStateWriteError::Write(MutationFailure::definite(failure)))
            }
            Err(MutationFailure::Ambiguous { correlation_id, cause }) => {
                Err(AppStateWriteError::Write(MutationFailure::Ambiguous { correlation_id, cause }))
            }
        }
    }

    fn replace(&self, bytes: &[u8], expected: Option<&[u8]>) -> Result<(), MutationFailure<PutError>> {
        write_durable_by(&self.path, bytes, Confidentiality::Ordinary, self.hardening.as_ref(), |new| {
            self.put(new, expected)
        })
    }

    /// Atomically places `new` at `self.path` only while it still holds `expected`. A change made by
    /// another process in between leaves that process's bytes in place and returns `PutError::Changed`.
    fn put(&self, new: &Path, expected: Option<&[u8]>) -> Result<(), PutError> {
        let failed = |error: io::Error| PutError::Storage(classify(&error));
        let now = match read_raw(&self.path) {
            Ok(RawReadOutcome::Missing) => None,
            Ok(RawReadOutcome::Bytes(bytes)) => Some(bytes),
            Err(failure) => return Err(PutError::Storage(failure)),
        };
        if now.as_deref() != expected {
            return Err(PutError::Changed);
        }
        let placed =
            if expected.is_some() { self.hardening.exchange(new, &self.path) } else { fs::hard_link(new, &self.path) };
        match (placed, expected) {
            (Ok(()), Some(expected)) => {
                if fs::read(new).is_ok_and(|was| was == expected) {
                    let _ = fs::remove_file(new);
                    Ok(())
                } else {
                    fs::rename(new, &self.path).map_err(failed)?;
                    Err(PutError::Changed)
                }
            }
            (Ok(()), None) => {
                let _ = fs::remove_file(new);
                Ok(())
            }
            (Err(error), Some(_)) if error.kind() == ErrorKind::NotFound => Err(PutError::Changed),
            (Err(error), None) if error.kind() == ErrorKind::AlreadyExists => Err(PutError::Changed),
            (Err(error), _) if error.kind() == ErrorKind::Unsupported => {
                let now = match read_raw(&self.path) {
                    Ok(RawReadOutcome::Missing) => None,
                    Ok(RawReadOutcome::Bytes(bytes)) => Some(bytes),
                    Err(failure) => return Err(PutError::Storage(failure)),
                };
                if now.as_deref() != expected {
                    return Err(PutError::Changed);
                }
                fs::rename(new, &self.path).map_err(failed)
            }
            (Err(error), _) => Err(failed(error)),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::fs;
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicBool, Ordering};

    use codepuppy_contracts::entities::CanonicalDirectory;
    use codepuppy_contracts::models::{ModelId, ModelKey, ModelSource, ProviderId};
    use codepuppy_workspace::{InterfaceLanguage, LayoutChange};

    use super::*;
    use crate::test_support::root;

    fn model(name: &str) -> ModelKey {
        ModelKey {
            source: ModelSource::Platform,
            provider_id: ProviderId::new("codepuppy").unwrap(),
            model_id: ModelId::new(name).unwrap(),
        }
    }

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

    #[test]
    fn many_threads_updating_different_fields_simultaneously_keep_every_change_after_restart() {
        let (_root, layout, hardening) = root("app-concurrent");
        let store = AppStateFileStore::new(&layout, hardening.clone());
        let together = Barrier::new(8);
        for round in 0..10 {
            let folder = CanonicalDirectory::new(format!("/work/round-{round}")).unwrap();
            let chosen = model(&format!("fable-{round}"));
            let service = ProviderId::new(format!("svc-{round}")).unwrap();
            let language = if round % 2 == 0 { InterfaceLanguage::Chinese } else { InterfaceLanguage::English };
            let width = 240 + round as u16;
            let version = format!("0.4.{round}");
            let commands = [
                AppStateCommand::CompleteOnboarding,
                AppStateCommand::SetSurfaceDiagnostics(round % 2 == 1),
                AppStateCommand::ChangeSidebar(LayoutChange::ResizeSidebar(width)),
                AppStateCommand::SetLanguage(language),
                AppStateCommand::SetLastActiveWorkspace(Some(folder.clone())),
                AppStateCommand::SetSelectedModel(Some(chosen.clone())),
                AppStateCommand::SetServiceOff { service: service.clone(), is_off: true },
                AppStateCommand::SetLastVersion(version.clone()),
            ];
            std::thread::scope(|scope| {
                for command in commands {
                    let (store, together) = (store.clone(), &together);
                    scope.spawn(move || {
                        together.wait();
                        store.update(command).unwrap();
                    });
                }
            });
            let restarted = AppStateFileStore::new(&layout, hardening.clone());
            let state = restarted.read().unwrap().state();
            assert!(state.onboarding_completed, "round {round}");
            assert_eq!(state.surface_diagnostics_opt_in, round % 2 == 1, "round {round}");
            assert_eq!(state.sidebar.width, Some(width), "round {round}");
            assert_eq!(state.language, Some(language), "round {round}");
            assert_eq!(state.last_active_workspace, Some(folder), "round {round}");
            assert_eq!(state.window.selected_model, Some(chosen), "round {round}");
            assert!(state.services_off.contains(&service), "round {round}");
            assert_eq!(state.last_version, Some(version), "round {round}");
        }
    }

    /// Simulates another process replacing `app.json` at the exact instant our swap runs, once.
    struct ReplacedOnce {
        injected: AtomicBool,
        replacement: Vec<u8>,
    }

    impl WriteHardening for ReplacedOnce {
        fn restrict_to_owner(&self, _path: &Path) -> io::Result<()> {
            Ok(())
        }

        fn sync_directory(&self, _directory: &Path) -> io::Result<()> {
            Ok(())
        }

        fn exchange(&self, one: &Path, other: &Path) -> io::Result<()> {
            if !self.injected.swap(true, Ordering::SeqCst) {
                let external = other.with_extension("other-process");
                fs::write(&external, &self.replacement)?;
                fs::rename(&external, other)?;
            }
            let aside = other.with_extension("aside");
            fs::rename(other, &aside)?;
            fs::rename(one, other)?;
            fs::rename(aside, one)
        }
    }

    #[test]
    fn a_change_from_another_process_meanwhile_is_read_again_and_kept() {
        let (_root, layout, hardening) = root("app-other-process");
        let seed = AppStateFileStore::new(&layout, hardening.clone());
        let initial = seed.update(AppStateCommand::CompleteOnboarding).unwrap();
        let external_state = initial.apply(AppStateCommand::SetLanguage(InterfaceLanguage::English));
        let external_bytes = encode_app_state(&external_state).unwrap();

        let store = AppStateFileStore::new(
            &layout,
            Arc::new(ReplacedOnce { injected: AtomicBool::new(false), replacement: external_bytes }),
        );
        let chosen = model("fable");
        let after = store.update(AppStateCommand::SetSelectedModel(Some(chosen.clone()))).unwrap();
        assert_eq!(after.language, Some(InterfaceLanguage::English), "other process's change stays");
        assert_eq!(after.window.selected_model, Some(chosen.clone()), "our change stays");

        let restarted = AppStateFileStore::new(&layout, hardening);
        let state = restarted.read().unwrap().state();
        assert_eq!(state, after);
        assert_eq!(fs::read_dir(store.path().parent().unwrap()).unwrap().count(), 1, "no temporary file remains");
    }

    #[test]
    fn a_corrupt_or_unreadable_file_is_kept_as_it_is_including_after_external_corruption() {
        let (_root, layout, hardening) = root("app-corrupt-kept");
        let store = AppStateFileStore::new(&layout, hardening.clone());
        let path = store.path().to_path_buf();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let damaged = b"{not valid json";
        fs::write(&path, damaged).unwrap();

        // Even a no-op command on default state reports Corrupt and touches nothing.
        assert_eq!(store.update(AppStateCommand::SetLastActiveWorkspace(None)), Err(AppStateWriteError::Corrupt));
        assert_eq!(store.update(AppStateCommand::CompleteOnboarding), Err(AppStateWriteError::Corrupt));
        assert_eq!(fs::read(&path).unwrap(), damaged);

        // If another process corrupts the file during our swap, those bytes are put back and kept.
        let valid = encode_app_state(&AppStateV1::default().apply(AppStateCommand::CompleteOnboarding)).unwrap();
        fs::write(&path, &valid).unwrap();
        let corrupting = AppStateFileStore::new(
            &layout,
            Arc::new(ReplacedOnce { injected: AtomicBool::new(false), replacement: damaged.to_vec() }),
        );
        assert_eq!(
            corrupting.update(AppStateCommand::SetLanguage(InterfaceLanguage::Chinese)),
            Err(AppStateWriteError::Corrupt)
        );
        assert_eq!(fs::read(&path).unwrap(), damaged);

        // An unreadable target (directory in place of the file) reports Read failure and stays untouched.
        fs::remove_file(&path).unwrap();
        fs::create_dir_all(&path).unwrap();
        assert_eq!(
            store.update(AppStateCommand::CompleteOnboarding),
            Err(AppStateWriteError::Read(StorageFailure::NotAFile))
        );
        assert!(path.is_dir());
    }

    struct FailingDisk(ErrorKind);

    impl WriteHardening for FailingDisk {
        fn restrict_to_owner(&self, _path: &Path) -> io::Result<()> {
            Ok(())
        }

        fn sync_directory(&self, _directory: &Path) -> io::Result<()> {
            Ok(())
        }

        fn exchange(&self, _one: &Path, _other: &Path) -> io::Result<()> {
            Err(io::Error::from(self.0))
        }
    }

    #[test]
    fn real_disk_failures_are_returned_without_corrupting_existing_state() {
        let (_root, layout, hardening) = root("app-disk-fail");
        let seed = AppStateFileStore::new(&layout, hardening.clone());
        let before = seed.update(AppStateCommand::CompleteOnboarding).unwrap();
        for (kind, expected) in [
            (ErrorKind::StorageFull, StorageFailure::StorageFull),
            (ErrorKind::PermissionDenied, StorageFailure::PermissionDenied),
        ] {
            let failing = AppStateFileStore::new(&layout, Arc::new(FailingDisk(kind)));
            assert_eq!(
                failing.update(AppStateCommand::SetLanguage(InterfaceLanguage::Chinese)),
                Err(AppStateWriteError::Write(MutationFailure::definite(expected)))
            );
            assert_eq!(seed.read().unwrap().state(), before, "existing state is intact for {kind:?}");
        }
        assert_eq!(fs::read_dir(seed.path().parent().unwrap()).unwrap().count(), 1, "no temporary file remains");
    }

    #[test]
    fn update_many_applies_multiple_changes_in_one_atomic_commit() {
        let (_root, layout, hardening) = root("app-batch");
        let store = AppStateFileStore::new(&layout, hardening.clone());
        let state = store
            .update_many(&[
                AppStateCommand::ChangeSidebar(LayoutChange::CloseSidebar(true)),
                AppStateCommand::ChangeSidebar(LayoutChange::ResizeSidebar(312)),
                AppStateCommand::ChangeSidebar(LayoutChange::Zoom(120)),
            ])
            .unwrap();
        assert!(state.sidebar.is_closed);
        assert_eq!(state.sidebar.width, Some(312));
        assert_eq!(state.sidebar.zoom, Some(120));
        assert_eq!(hardening.synced.load(Ordering::SeqCst), 1, "all changes committed in one durable write");
        let restarted = AppStateFileStore::new(&layout, hardening);
        assert_eq!(restarted.read().unwrap().state(), state);
    }

    #[test]
    fn deferred_silent_updates_land_with_the_next_successful_update_and_clear_on_forget() {
        struct ToggleDisk {
            fail: AtomicBool,
        }

        impl WriteHardening for ToggleDisk {
            fn restrict_to_owner(&self, _path: &Path) -> io::Result<()> {
                Ok(())
            }

            fn sync_directory(&self, _directory: &Path) -> io::Result<()> {
                Ok(())
            }

            fn exchange(&self, _one: &Path, _other: &Path) -> io::Result<()> {
                if self.fail.load(Ordering::SeqCst) {
                    Err(io::Error::from(ErrorKind::PermissionDenied))
                } else {
                    Err(io::Error::from(ErrorKind::Unsupported))
                }
            }
        }

        let (_root, layout, hardening) = root("app-deferred");
        let disk = Arc::new(ToggleDisk { fail: AtomicBool::new(false) });
        let store = AppStateFileStore::new(&layout, disk.clone());
        store.update(AppStateCommand::SetLastVersion(String::from("0.4.0"))).unwrap();

        disk.fail.store(true, Ordering::SeqCst);
        assert!(store.update_or_defer(AppStateCommand::SetLastVersion(String::from("0.5.0"))).is_err());
        assert!(
            store.update_many_or_defer(&[AppStateCommand::ChangeSidebar(LayoutChange::CloseSidebar(true))]).is_err()
        );

        disk.fail.store(false, Ordering::SeqCst);
        let after = store.update(AppStateCommand::SetLanguage(InterfaceLanguage::Chinese)).unwrap();
        assert_eq!(after.last_version.as_deref(), Some("0.5.0"));
        assert!(after.sidebar.is_closed);
        assert_eq!(after.language, Some(InterfaceLanguage::Chinese));
        assert_eq!(AppStateFileStore::new(&layout, hardening.clone()).read().unwrap().state(), after);

        // `forget_pending` drops deferred updates before the next successful write.
        disk.fail.store(true, Ordering::SeqCst);
        assert!(store.update_or_defer(AppStateCommand::SetLastVersion(String::from("0.6.0"))).is_err());
        store.forget_pending();
        disk.fail.store(false, Ordering::SeqCst);
        let kept = store.update(AppStateCommand::SetLanguage(InterfaceLanguage::English)).unwrap();
        assert_eq!(kept.last_version.as_deref(), Some("0.5.0"));
        assert_eq!(kept.language, Some(InterfaceLanguage::English));
    }
}
