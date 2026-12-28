//! App-shell state (`AppStateV1`) of one channel data root, committed atomically with a file and
//! a directory sync. This store is the sole writer in this process: updates run one after the
//! other under one lock, re-read if another process changes the file meanwhile, and carry any
//! deferred silent changes forward into the next successful commit.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError, TryLockError as MutexTryLockError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::ports::{ClockPort, MonotonicInstant};
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, RevisionToken, UtcTimestamp};
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};
use codepuppy_workspace::{
    AppStateCommand, AppStateDocument, AppStateV1, CommitKind, CommitOutcome, CommitSource, ExpectedTarget,
    FileCommitRequest, FileFailure, FileReplacePort, LayoutChange, RecoveryVerdict, UnknownCommit, decode_app_state,
    encode_app_state,
};

use crate::io::{WriteHardening, classify, read_raw};
use crate::workspace_files::{NoPlatformFacts, WorkspaceFileStore};

/// Maximum times an update re-reads when an unlocked external editor changes the file during the commit.
const EXTERNAL_ATTEMPTS: usize = 64;
const APP_STATE_LOCK_FILE: &str = "app-state.lock";
const DOCUMENT_LOCK_TIMEOUT_NANOS: u64 = 5_000_000_000;
const DOCUMENT_LOCK_POLL: Duration = Duration::from_millis(10);

struct SteadyClock(Instant);

impl ClockPort for SteadyClock {
    fn now_utc(&self) -> UtcTimestamp {
        let millis = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
        UtcTimestamp::from_epoch_millis(i64::try_from(millis).unwrap_or(i64::MAX))
    }

    fn monotonic(&self) -> MonotonicInstant {
        MonotonicInstant::from_nanos(u64::try_from(self.0.elapsed().as_nanos()).unwrap_or(u64::MAX))
    }
}

enum LockError {
    Busy,
    Io(StorageFailure),
}

static APP_DOC_LOCKS: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn shared_doc_lock(path: &Path) -> Arc<Mutex<()>> {
    let mut locks = APP_DOC_LOCKS.lock().unwrap_or_else(PoisonError::into_inner);
    locks.entry(path.to_path_buf()).or_insert_with(|| Arc::new(Mutex::new(()))).clone()
}

struct DocumentHold<'a> {
    _in_process: MutexGuard<'a, ()>,
    os_file: Option<File>,
}

impl Drop for DocumentHold<'_> {
    fn drop(&mut self) {
        if let Some(file) = &self.os_file {
            let _ = file.unlock();
        }
    }
}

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
    lock_path: PathBuf,
    commits: WorkspaceFileStore,
    clock: Arc<dyn ClockPort>,
    doc_lock: Arc<Mutex<()>>,
    /// Holds silent changes whose earlier write failed so the next successful write commits them together.
    queue: Arc<Mutex<Vec<AppStateCommand>>>,
}

impl std::fmt::Debug for AppStateFileStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppStateFileStore").field("path", &self.path).finish_non_exhaustive()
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
        let path = layout.path(LayoutKey::App).to_path_buf();
        let lock_path = layout.path(LayoutKey::Cache).join(APP_STATE_LOCK_FILE);
        let commits = WorkspaceFileStore::new(layout, hardening, |_, _| Ok(()));
        let doc_lock = shared_doc_lock(&path);
        Self {
            path,
            lock_path,
            commits,
            clock: Arc::new(SteadyClock(Instant::now())),
            doc_lock,
            queue: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Injects the monotonic clock used to bound waiting on the cross-process document lock.
    pub fn with_clock(mut self, clock: Arc<dyn ClockPort>) -> Self {
        self.clock = clock;
        self
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn acquire_in_process_lock(&self, started: MonotonicInstant) -> Result<MutexGuard<'_, ()>, LockError> {
        loop {
            match self.doc_lock.try_lock() {
                Ok(guard) => return Ok(guard),
                Err(MutexTryLockError::Poisoned(poisoned)) => return Ok(poisoned.into_inner()),
                Err(MutexTryLockError::WouldBlock) => {
                    if self.clock.monotonic().saturating_elapsed_since(started) >= DOCUMENT_LOCK_TIMEOUT_NANOS {
                        return Err(LockError::Busy);
                    }
                    std::thread::sleep(DOCUMENT_LOCK_POLL);
                }
            }
        }
    }

    fn acquire_os_lock(&self, file: &File, started: MonotonicInstant) -> Result<(), LockError> {
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(()),
                Err(TryLockError::WouldBlock) => {
                    if self.clock.monotonic().saturating_elapsed_since(started) >= DOCUMENT_LOCK_TIMEOUT_NANOS {
                        return Err(LockError::Busy);
                    }
                    std::thread::sleep(DOCUMENT_LOCK_POLL);
                }
                Err(TryLockError::Error(err)) => return Err(LockError::Io(classify(&err))),
            }
        }
    }

    fn lock_document(&self, create_os_lock: bool) -> Result<DocumentHold<'_>, LockError> {
        let started = self.clock.monotonic();
        let in_process = self.acquire_in_process_lock(started)?;
        let os_file = if create_os_lock {
            if let Some(parent) = self.lock_path.parent() {
                fs::create_dir_all(parent).map_err(|err| LockError::Io(classify(&err)))?;
            }
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(&self.lock_path)
                .map_err(|err| LockError::Io(classify(&err)))?;
            self.acquire_os_lock(&file, started)?;
            Some(file)
        } else if self.lock_path.exists() {
            match OpenOptions::new().read(true).write(true).open(&self.lock_path) {
                Ok(file) => {
                    self.acquire_os_lock(&file, started)?;
                    Some(file)
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
                Err(err) => return Err(LockError::Io(classify(&err))),
            }
        } else {
            None
        };
        Ok(DocumentHold { _in_process: in_process, os_file })
    }

    fn state_root_and_name(&self, create_parent: bool) -> Result<Option<(CanonicalDirectory, &str)>, StorageFailure> {
        let parent = self.path.parent().ok_or(StorageFailure::NotAFile)?;
        let name = self.path.file_name().and_then(|n| n.to_str()).ok_or(StorageFailure::NotAFile)?;
        if !parent.exists() {
            if !create_parent {
                return Ok(None);
            }
            fs::create_dir_all(parent).map_err(|err| classify(&err))?;
        }
        let canonical = fs::canonicalize(parent).map_err(|err| classify(&err))?;
        let text = canonical.to_str().ok_or(StorageFailure::Other)?;
        let dir = CanonicalDirectory::new(text).map_err(|_| StorageFailure::Other)?;
        Ok(Some((dir, name)))
    }

    fn recover_if_pending(&self) -> Result<(), StorageFailure> {
        if !self.commits.has_records() {
            return Ok(());
        }
        let Some((state_root, _)) = self.state_root_and_name(false)? else {
            return Ok(());
        };
        let verdicts = self.commits.recover_pending_for(&state_root, &NoPlatformFacts, &|_| false);
        if verdicts.contains(&RecoveryVerdict::LeftUncertain) && !self.path.exists() {
            return Err(StorageFailure::Other);
        }
        Ok(())
    }

    /// Reads and classifies the file under the shared document lock, recovering any interrupted
    /// data-root commit record for `app.json` first. On a fresh data root nothing is created.
    pub fn read(&self) -> Result<AppStateDocument, StorageFailure> {
        let _hold = self.lock_document(false).map_err(|err| match err {
            LockError::Busy => StorageFailure::Interrupted,
            LockError::Io(failure) => failure,
        })?;
        self.recover_if_pending()?;
        read_raw(&self.path).map(|raw| decode_app_state(&raw))
    }

    /// The state as it is stored; `None` while nobody can say, because the file cannot be read or is corrupt.
    pub fn known(&self) -> Option<AppStateV1> {
        match self.read().ok()? {
            AppStateDocument::Missing { state } | AppStateDocument::Valid { state, .. } => Some(state),
            AppStateDocument::Corrupt { .. } => None,
        }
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
        let result = (|| -> Result<AppStateV1, AppStateWriteError> {
            let _hold = self.lock_document(true).map_err(|err| match err {
                LockError::Busy => AppStateWriteError::Conflict,
                LockError::Io(failure) => AppStateWriteError::Read(failure),
            })?;
            self.recover_if_pending().map_err(AppStateWriteError::Read)?;
            self.commit_with_pending(&pending, commands)
        })();
        match result {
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

    fn replace(&self, bytes: &[u8], expected: Option<&[u8]>) -> Result<(), MutationFailure<PutError>> {
        if let Ok(meta) = fs::symlink_metadata(&self.path)
            && !meta.is_file()
        {
            return Err(MutationFailure::definite(PutError::Storage(StorageFailure::NotAFile)));
        }
        let (state_root, file_name) = match self.state_root_and_name(true) {
            Ok(Some(pair)) => pair,
            Ok(None) => return Err(MutationFailure::definite(PutError::Storage(StorageFailure::NotAFile))),
            Err(failure) => return Err(MutationFailure::definite(PutError::Storage(failure))),
        };
        let expected_target = match expected {
            Some(exp) => ExpectedTarget::present_digest(RevisionToken::of_bytes(exp), None),
            None => ExpectedTarget::Absent,
        };
        let mut request = FileCommitRequest {
            root: &state_root,
            place: file_name,
            kind: CommitKind::Save,
            expected: expected_target,
            source: CommitSource::Bytes { bytes, expected_bytes: expected },
        };
        let (outcome, location) = self.commits.commit_file_with_location(&mut request, &NoPlatformFacts);
        match outcome {
            CommitOutcome::Saved { .. } => Ok(()),
            CommitOutcome::Changed { .. } => Err(MutationFailure::definite(PutError::Changed)),
            CommitOutcome::Failed(failure) => Err(MutationFailure::definite(PutError::Storage(match failure {
                FileFailure::NoPermission => StorageFailure::PermissionDenied,
                FileFailure::NotAFile => StorageFailure::NotAFile,
                FileFailure::Outside => StorageFailure::OutsideDataRoot,
                FileFailure::Full => StorageFailure::StorageFull,
                FileFailure::Missing | FileFailure::Device | FileFailure::Changed => StorageFailure::Other,
            }))),
            CommitOutcome::Unknown(UnknownCommit::DurabilityUnconfirmed) => Err(MutationFailure::Ambiguous {
                correlation_id: self.path.display().to_string(),
                cause: AmbiguousCause::DurabilityUnconfirmed,
            }),
            CommitOutcome::Unknown(
                UnknownCommit::ExchangeUncertain { .. } | UnknownCommit::RollbackUnconfirmed { .. },
            ) => Err(MutationFailure::Ambiguous {
                correlation_id: location.as_deref().unwrap_or(&self.path).display().to_string(),
                cause: AmbiguousCause::DurabilityUnconfirmed,
            }),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::fs;
    use std::io::{self, ErrorKind};
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicBool, Ordering};

    use codepuppy_contracts::entities::CanonicalDirectory;
    use codepuppy_contracts::models::{ModelId, ModelKey, ModelSource, ProviderId};
    use codepuppy_workspace::{InterfaceLanguage, LayoutChange};

    use super::*;
    use crate::test_support::{out_of_reach, root};

    fn model(name: &str) -> ModelKey {
        ModelKey {
            source: ModelSource::Platform,
            provider_id: ProviderId::new("codepuppy").unwrap(),
            model_id: ModelId::new(name).unwrap(),
        }
    }

    #[test]
    fn a_first_run_reads_missing_and_updates_keep_earlier_changes() {
        let (root, layout, hardening) = root("app-first");
        let store = AppStateFileStore::new(&layout, hardening);
        assert!(matches!(store.read().unwrap(), AppStateDocument::Missing { .. }));
        assert_eq!(store.known(), Some(AppStateV1::default()), "nothing was said so far");
        assert!(!root.0.join("state").exists(), "a read creates nothing");
        let next = store.update(AppStateCommand::CompleteOnboarding).unwrap();
        assert!(next.onboarding_completed);
        let document = store.read().unwrap();
        assert_eq!(document.state(), next);
        let directory = CanonicalDirectory::new("/Users/a/project").unwrap();
        let after = store.update(AppStateCommand::SetLastActiveWorkspace(Some(directory.clone()))).unwrap();
        assert_eq!(after.last_active_workspace, Some(directory));
        assert!(after.onboarding_completed, "the earlier change is kept");
    }

    #[test]
    fn unending_external_contention_reports_conflict_and_a_corrupt_file_is_never_overwritten() {
        use std::sync::atomic::AtomicUsize;

        struct AlwaysReplaced(AtomicUsize);

        impl WriteHardening for AlwaysReplaced {
            fn restrict_to_owner(&self, _path: &Path) -> io::Result<()> {
                Ok(())
            }

            fn sync_directory(&self, _directory: &Path) -> io::Result<()> {
                Ok(())
            }

            fn exchange(&self, one: &Path, other: &Path) -> io::Result<()> {
                let is_forward = fs::read(other)
                    .ok()
                    .map(|bytes| decode_app_state(&RawReadOutcome::Bytes(bytes)).state())
                    .is_none_or(|state| !state.surface_diagnostics_opt_in);
                if is_forward {
                    let n = self.0.fetch_add(1, Ordering::SeqCst);
                    let state = AppStateV1::default().apply(AppStateCommand::SetLastVersion(format!("ext-{n}")));
                    let external = other.with_extension("other-process");
                    fs::write(&external, encode_app_state(&state).unwrap())?;
                    fs::rename(&external, other)?;
                }
                let aside = other.with_extension("aside");
                fs::rename(other, &aside)?;
                fs::rename(one, other)?;
                fs::rename(aside, one)
            }
        }

        let (root, layout, hardening) = root("app-guard");
        let store = AppStateFileStore::new(&layout, hardening);
        store.update(AppStateCommand::CompleteOnboarding).unwrap();
        let contending = AppStateFileStore::new(&layout, Arc::new(AlwaysReplaced(AtomicUsize::new(0))));
        assert_eq!(contending.update(AppStateCommand::SetSurfaceDiagnostics(true)), Err(AppStateWriteError::Conflict));

        let path = root.0.join("state").join("app.json");
        fs::write(&path, b"{\"v\":1,\"pendingRuns\":[]}").unwrap();
        let document = store.read().unwrap();
        assert!(matches!(document, AppStateDocument::Corrupt { .. }));
        assert_eq!(store.known(), None, "it may have said anything");
        assert_eq!(store.update(AppStateCommand::CompleteOnboarding), Err(AppStateWriteError::Corrupt));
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
        assert_eq!(
            hardening.synced.load(Ordering::SeqCst),
            3,
            "all changes committed in one journaled durable write (record-begin + target + record-clear)"
        );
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

    #[test]
    fn repro_app_store_1_rollback_plain_rename_must_not_erase_third_write() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::mpsc::{self, SyncSender};
        use std::time::Duration;

        struct InterleavedTwoStores {
            calls: AtomicUsize,
            pre_tx: SyncSender<()>,
            pre_rx: Mutex<mpsc::Receiver<()>>,
            post_tx: SyncSender<()>,
            post_rx: Mutex<mpsc::Receiver<()>>,
        }
        impl WriteHardening for InterleavedTwoStores {
            fn restrict_to_owner(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn sync_directory(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn exchange(&self, one: &Path, other: &Path) -> io::Result<()> {
                let n = self.calls.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    let _ = self.pre_tx.send(());
                    let _ = self.pre_rx.lock().unwrap().recv_timeout(Duration::from_millis(80));
                }
                let aside = other.with_extension("swap");
                fs::rename(other, &aside)?;
                fs::rename(one, other)?;
                fs::rename(&aside, one)?;
                if n == 0 {
                    let _ = self.post_tx.send(());
                    let _ = self.post_rx.lock().unwrap().recv_timeout(Duration::from_millis(80));
                }
                Ok(())
            }
        }

        let (_root, layout, hardening) = root("app-repro-1");
        let store_a = AppStateFileStore::new(&layout, hardening.clone());
        store_a.update(AppStateCommand::CompleteOnboarding).unwrap();
        let (pre_tx, pre_wait) = mpsc::sync_channel(1);
        let (pre_done_tx, pre_rx) = mpsc::sync_channel(1);
        let (post_tx, post_wait) = mpsc::sync_channel(1);
        let (post_done_tx, post_rx) = mpsc::sync_channel(1);
        let hook = Arc::new(InterleavedTwoStores {
            calls: AtomicUsize::new(0),
            pre_tx,
            pre_rx: Mutex::new(pre_rx),
            post_tx,
            post_rx: Mutex::new(post_rx),
        });
        let store_b = AppStateFileStore::new(&layout, hook);
        let chosen = model("fable");
        let chosen_b = chosen.clone();
        std::thread::scope(|scope| {
            let b = scope.spawn(move || store_b.update(AppStateCommand::SetSelectedModel(Some(chosen_b))).unwrap());
            let a = scope.spawn(move || {
                let _ = pre_wait.recv_timeout(Duration::from_secs(2));
                store_a.update(AppStateCommand::SetLanguage(InterfaceLanguage::English)).unwrap();
                let _ = pre_done_tx.send(());
                let _ = post_wait.recv_timeout(Duration::from_secs(2));
                store_a.update(AppStateCommand::ChangeSidebar(LayoutChange::CloseSidebar(true))).unwrap();
                let _ = post_done_tx.send(());
            });
            b.join().unwrap();
            a.join().unwrap();
        });

        let final_state = AppStateFileStore::new(&layout, hardening).read().unwrap().state();
        assert_eq!(final_state.language, Some(InterfaceLanguage::English), "A's language must stand");
        assert!(final_state.sidebar.is_closed, "A's sidebar saved through real update must stand");
        assert_eq!(final_state.window.selected_model, Some(chosen), "B's model must stand");
    }

    #[test]
    fn repro_app_store_2_windows_unsupported_exchange_two_stores_must_not_overwrite() {
        use std::sync::atomic::AtomicUsize;
        use std::time::{Duration, Instant};

        // Windows port simulation (`ReplaceFileW` with sibling backup reclaimed into `one`, matching
        // `codepuppy-platform/src/hardening.rs::windows_replace::exchange`). Unverified on Windows.
        struct SpinSyncedWindowsReplacePort {
            arrived: AtomicUsize,
            fs_lock: Mutex<()>,
        }
        impl WriteHardening for SpinSyncedWindowsReplacePort {
            fn restrict_to_owner(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn sync_directory(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn exchange(&self, one: &Path, other: &Path) -> io::Result<()> {
                let n = self.arrived.fetch_add(1, Ordering::SeqCst) + 1;
                let target = if n % 2 == 1 { n + 1 } else { n };
                let deadline = Instant::now() + Duration::from_millis(50);
                while self.arrived.load(Ordering::SeqCst) < target && Instant::now() < deadline {
                    std::hint::spin_loop();
                }
                let _g = self.fs_lock.lock().unwrap();
                let backup = one.with_file_name(format!(
                    "{}{}",
                    codepuppy_workspace::COMMIT_WINBAK_PREFIX,
                    one.file_name().unwrap().to_str().unwrap()
                ));
                fs::rename(other, &backup)?;
                fs::rename(one, other)?;
                fs::rename(&backup, one)
            }
        }

        let (_root, layout, hardening) = root("app-repro-2");
        let shared = Arc::new(SpinSyncedWindowsReplacePort { arrived: AtomicUsize::new(0), fs_lock: Mutex::new(()) });
        let chosen = model("fable");
        for round in 0..40 {
            let seed = AppStateFileStore::new(&layout, hardening.clone());
            let _ = fs::remove_file(seed.path());
            seed.update(AppStateCommand::CompleteOnboarding).unwrap();
            let store_a = AppStateFileStore::new(&layout, shared.clone());
            let store_b = AppStateFileStore::new(&layout, shared.clone());
            let chosen_b = chosen.clone();
            std::thread::scope(|scope| {
                let a = scope.spawn(move || store_a.update(AppStateCommand::SetLanguage(InterfaceLanguage::English)));
                let b = scope.spawn(move || store_b.update(AppStateCommand::SetSelectedModel(Some(chosen_b))));
                a.join().unwrap().unwrap();
                b.join().unwrap().unwrap();
            });
            let state = seed.read().unwrap().state();
            assert_eq!(
                (state.onboarding_completed, state.language, state.window.selected_model),
                (true, Some(InterfaceLanguage::English), Some(chosen.clone())),
                "round {round}: two stores on Windows ReplaceFileW port must keep all writes"
            );
        }
    }

    #[test]
    fn repro_app_store_3_failed_rollback_must_keep_original_and_report_unknown_with_place() {
        use std::sync::atomic::AtomicUsize;

        struct LockDirAfterFirstSwap {
            calls: AtomicUsize,
            damaged: Vec<u8>,
        }
        impl WriteHardening for LockDirAfterFirstSwap {
            fn restrict_to_owner(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn sync_directory(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn exchange(&self, one: &Path, other: &Path) -> io::Result<()> {
                let n = self.calls.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    fs::write(other, &self.damaged)?;
                    let aside = other.with_extension("swap");
                    fs::rename(other, &aside)?;
                    fs::rename(one, other)?;
                    fs::rename(&aside, one)?;
                    let parent = other.parent().unwrap();
                    let mut perms = fs::metadata(parent).unwrap().permissions();
                    perms.set_readonly(true);
                    fs::set_permissions(parent, perms)?;
                    return Ok(());
                }
                Err(io::Error::from(ErrorKind::PermissionDenied))
            }
        }

        let (_root, layout, hardening) = root("app-repro-3");
        let seed = AppStateFileStore::new(&layout, hardening);
        seed.update(AppStateCommand::CompleteOnboarding).unwrap();
        let damaged = b"{corrupt-original-must-survive".to_vec();
        let parent = seed.path().parent().unwrap().to_path_buf();
        let failing = AppStateFileStore::new(
            &layout,
            Arc::new(LockDirAfterFirstSwap { calls: AtomicUsize::new(0), damaged: damaged.clone() }),
        );
        let result = failing.update(AppStateCommand::SetLanguage(InterfaceLanguage::Chinese));
        let mut perms = fs::metadata(&parent).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        fs::set_permissions(&parent, perms).unwrap();

        match result {
            Err(AppStateWriteError::Write(MutationFailure::Ambiguous { correlation_id, .. })) => {
                assert_eq!(
                    fs::read(&correlation_id).unwrap(),
                    damaged,
                    "original swapped into temp must be kept at the reported place: {correlation_id}"
                );
            }
            other => panic!("failed rollback must report Unknown/Ambiguous with temp place, got: {other:?}"),
        }
    }

    #[test]
    fn repro_app_store_4_non_unsupported_exchange_errnos_must_fall_back() {
        struct RawErrnoExchange(i32);
        impl WriteHardening for RawErrnoExchange {
            fn restrict_to_owner(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn sync_directory(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn exchange(&self, _: &Path, _: &Path) -> io::Result<()> {
                Err(io::Error::from_raw_os_error(self.0))
            }
        }

        let (_root, layout, hardening) = root("app-repro-4");
        let seed = AppStateFileStore::new(&layout, hardening);
        seed.update(AppStateCommand::CompleteOnboarding).unwrap();
        // EINVAL=22, Linux ENOSYS=38, Darwin ENOTSUP=45, Darwin ENOSYS=78, Linux EOPNOTSUPP=95, Darwin EOPNOTSUPP=102.
        for (i, errno) in [22, 38, 45, 78, 95, 102].into_iter().enumerate() {
            let store = AppStateFileStore::new(&layout, Arc::new(RawErrnoExchange(errno)));
            let version = format!("0.5.{i}");
            let saved = store
                .update(AppStateCommand::SetLastVersion(version.clone()))
                .unwrap_or_else(|err| panic!("exchange errno {errno} must fall back, got: {err:?}"));
            assert_eq!(saved.last_version.as_deref(), Some(version.as_str()));
        }
        assert_eq!(fs::read_dir(seed.path().parent().unwrap()).unwrap().count(), 1, "no temporary file remains");
    }

    #[test]
    fn repro_codex_1_three_real_updates_across_two_stores_keep_language_model_and_sidebar() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::mpsc::{self, SyncSender};
        use std::time::Duration;

        struct RealThreeSavesHook {
            calls: AtomicUsize,
            pre_swap_tx: SyncSender<()>,
            a1_done_rx: Mutex<mpsc::Receiver<()>>,
            post_swap_tx: SyncSender<()>,
            a2_done_rx: Mutex<mpsc::Receiver<()>>,
        }
        impl WriteHardening for RealThreeSavesHook {
            fn restrict_to_owner(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn sync_directory(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn exchange(&self, one: &Path, other: &Path) -> io::Result<()> {
                let n = self.calls.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    // Cross-process OS lock on `<data root>/cache/app-state.lock` must be held while B commits.
                    let lock_file = other.parent().unwrap().parent().unwrap().join("cache").join("app-state.lock");
                    let second_handle = OpenOptions::new().read(true).write(true).open(&lock_file).unwrap();
                    assert!(
                        matches!(second_handle.try_lock(), Err(std::fs::TryLockError::WouldBlock)),
                        "cross-process file lock must block a second open handle during commit"
                    );
                    let _ = self.pre_swap_tx.send(());
                    let _ = self.a1_done_rx.lock().unwrap().recv_timeout(Duration::from_millis(80));
                }
                let aside = other.with_extension("swap");
                fs::rename(other, &aside)?;
                fs::rename(one, other)?;
                fs::rename(&aside, one)?;
                if n == 0 {
                    let _ = self.post_swap_tx.send(());
                    let _ = self.a2_done_rx.lock().unwrap().recv_timeout(Duration::from_millis(80));
                }
                Ok(())
            }
        }

        let (_root, layout, hardening) = root("app-codex-1");
        let store_a = AppStateFileStore::new(&layout, hardening.clone());
        store_a.update(AppStateCommand::CompleteOnboarding).unwrap();

        let (pre_swap_tx, pre_swap_rx) = mpsc::sync_channel(1);
        let (a1_done_tx, a1_done_rx) = mpsc::sync_channel(1);
        let (post_swap_tx, post_swap_rx) = mpsc::sync_channel(1);
        let (a2_done_tx, a2_done_rx) = mpsc::sync_channel(1);
        let hook = Arc::new(RealThreeSavesHook {
            calls: AtomicUsize::new(0),
            pre_swap_tx,
            a1_done_rx: Mutex::new(a1_done_rx),
            post_swap_tx,
            a2_done_rx: Mutex::new(a2_done_rx),
        });
        let store_b = AppStateFileStore::new(&layout, hook);
        let chosen = model("fable");
        let chosen_b = chosen.clone();

        std::thread::scope(|scope| {
            let b = scope.spawn(move || store_b.update(AppStateCommand::SetSelectedModel(Some(chosen_b))).unwrap());
            let a = scope.spawn(move || {
                let _ = pre_swap_rx.recv_timeout(Duration::from_secs(2));
                store_a.update(AppStateCommand::SetLanguage(InterfaceLanguage::English)).unwrap();
                let _ = a1_done_tx.send(());
                let _ = post_swap_rx.recv_timeout(Duration::from_secs(2));
                store_a.update(AppStateCommand::ChangeSidebar(LayoutChange::CloseSidebar(true))).unwrap();
                let _ = a2_done_tx.send(());
            });
            b.join().unwrap();
            a.join().unwrap();
        });

        let final_bytes = fs::read(layout.path(LayoutKey::App)).unwrap();
        let final_state = decode_app_state(&RawReadOutcome::Bytes(final_bytes)).state();
        assert_eq!(
            final_state.language,
            Some(InterfaceLanguage::English),
            "acknowledged English save must never be lost"
        );
        assert!(final_state.sidebar.is_closed, "real sidebar update must stand");
        assert_eq!(final_state.window.selected_model, Some(chosen), "B's model save must stand");
    }

    fn interrupt_non_exchange_between_moves(
        tag: &str,
    ) -> (
        crate::test_support::Root,
        ResolvedDataLayout,
        Arc<crate::test_support::Counting>,
        Vec<u8>,
        Result<AppStateV1, AppStateWriteError>,
    ) {
        use std::time::{Duration, Instant};

        struct LockAfterMoveAside {
            armed: AtomicBool,
        }
        impl WriteHardening for LockAfterMoveAside {
            fn restrict_to_owner(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn sync_directory(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn exchange(&self, _one: &Path, other: &Path) -> io::Result<()> {
                if self.armed.swap(false, Ordering::SeqCst) {
                    let target = other.to_path_buf();
                    let parent = target.parent().unwrap().to_path_buf();
                    std::thread::spawn(move || {
                        let deadline = Instant::now() + Duration::from_secs(2);
                        while target.exists() && Instant::now() < deadline {
                            std::hint::spin_loop();
                        }
                        if !target.exists()
                            && let Ok(meta) = fs::metadata(&parent)
                        {
                            let mut perms = meta.permissions();
                            perms.set_readonly(true);
                            let _ = fs::set_permissions(&parent, perms);
                        }
                    });
                }
                Err(io::Error::from(ErrorKind::Unsupported))
            }
        }

        let (scratch, layout, hardening) = root(tag);
        let seed = AppStateFileStore::new(&layout, hardening.clone());
        let chosen = model("fable");
        let padded_ver = "0.".to_owned() + &"9".repeat(16 * 1024 * 1024);
        seed.update_many(&[
            AppStateCommand::CompleteOnboarding,
            AppStateCommand::SetLanguage(InterfaceLanguage::English),
            AppStateCommand::SetSelectedModel(Some(chosen)),
            AppStateCommand::SetLastVersion(padded_ver),
        ])
        .unwrap();
        let original_bytes = fs::read(seed.path()).unwrap();
        let parent = seed.path().parent().unwrap().to_path_buf();
        let interrupted =
            AppStateFileStore::new(&layout, Arc::new(LockAfterMoveAside { armed: AtomicBool::new(true) }));
        let res = interrupted.update(AppStateCommand::ChangeSidebar(LayoutChange::CloseSidebar(true)));

        let mut perms = fs::metadata(&parent).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        fs::set_permissions(&parent, perms).unwrap();
        (scratch, layout, hardening, original_bytes, res)
    }

    #[test]
    fn repro_codex_2_non_exchange_mid_save_crash_recovers_existing_user_app_state() {
        let (_root, layout, hardening, _original_bytes, _res) = interrupt_non_exchange_between_moves("app-codex-2");
        assert!(!layout.path(LayoutKey::App).exists(), "crash state between the two moves has app.json absent");

        let restarted = AppStateFileStore::new(&layout, hardening);
        let recovered_doc = restarted.read().unwrap();
        assert!(
            matches!(recovered_doc, AppStateDocument::Valid { .. }),
            "Finding 2: existing user must not come back as Missing/first-time user after interrupted non-exchange save"
        );
        let recovered = recovered_doc.state();
        assert!(recovered.onboarding_completed);
        assert_eq!(recovered.language, Some(InterfaceLanguage::English));
        assert_eq!(recovered.window.selected_model, Some(model("fable")));

        let updated = restarted.update(AppStateCommand::ChangeSidebar(LayoutChange::Zoom(110))).unwrap();
        assert_eq!(updated.language, Some(InterfaceLanguage::English));
        assert_eq!(updated.window.selected_model, Some(model("fable")));
        assert_eq!(updated.sidebar.zoom, Some(110));
        let parent = layout.path(LayoutKey::App).parent().unwrap();
        assert_eq!(fs::read_dir(parent).unwrap().count(), 1, "only app.json remains after recovery and save");
    }

    /// The record says where the settings of the user are. While it cannot be read, their absence is no first start.
    #[test]
    fn an_app_state_whose_record_cannot_be_read_for_now_is_not_a_first_start() {
        let (_root, layout, hardening, _, _) = interrupt_non_exchange_between_moves("app-closed-record");
        let open = out_of_reach(&layout.path(LayoutKey::State).join("file-commits.json"));
        let store = AppStateFileStore::new(&layout, hardening);
        assert!(store.read().is_err(), "nobody can say what the user chose");
        let refused = store.update(AppStateCommand::ChangeSidebar(LayoutChange::Zoom(110)));
        assert!(matches!(refused, Err(AppStateWriteError::Read(_))), "{refused:?}");
        open();
        let state = store.update(AppStateCommand::ChangeSidebar(LayoutChange::Zoom(110))).unwrap();
        assert_eq!((state.language, state.sidebar.zoom), (Some(InterfaceLanguage::English), Some(110)));
    }

    #[test]
    fn repro_codex_3_non_exchange_failed_rollback_reports_real_aside_location() {
        let (_root, _layout, _hardening, original_bytes, res) = interrupt_non_exchange_between_moves("app-codex-3");
        let reported_place = match res {
            Err(AppStateWriteError::Write(MutationFailure::Ambiguous { correlation_id, .. })) => correlation_id,
            other => panic!("expected Ambiguous outcome when non-exchange move/restore cannot finish, got: {other:?}"),
        };
        assert!(
            fs::read(&reported_place).ok().as_deref() == Some(original_bytes.as_slice()),
            "Finding 3: reported place must hold the displaced original bytes, got path: {reported_place}"
        );
    }

    #[test]
    fn repro_gap_1_stuck_other_process_lock_times_out_defers_and_retries() {
        use std::io::{BufRead, BufReader};
        use std::process::{Child, Command, Stdio};
        use std::sync::mpsc;
        use std::time::Duration;

        struct LockedChild(Child);
        impl Drop for LockedChild {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        let (_root, layout, hardening) = root("app-gap-1-lock-timeout");
        let seed = AppStateFileStore::new(&layout, hardening.clone());
        seed.update(AppStateCommand::CompleteOnboarding).unwrap();
        let before_bytes = fs::read(seed.path()).unwrap();
        let lock_path = layout.path(LayoutKey::Cache).join(APP_STATE_LOCK_FILE);
        assert!(lock_path.exists());

        // Real second OS process acquires exclusive flock on app-state.lock and stands still.
        let mut child = Command::new("python3")
            .args([
                "-c",
                "import fcntl, sys, time; f = open(sys.argv[1], 'r+b'); fcntl.flock(f, fcntl.LOCK_EX); sys.stdout.write('LOCKED\\n'); sys.stdout.flush(); time.sleep(30)",
            ])
            .arg(&lock_path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn python3 lock holder");
        let stdout = child.stdout.take().unwrap();
        let mut holder = Some(LockedChild(child));
        let (ready_tx, ready_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(stdout).read_line(&mut line);
            let _ = ready_tx.send(line);
        });
        let ready = ready_rx.recv_timeout(Duration::from_secs(5)).expect("lock holder did not acquire lock in time");
        assert_eq!(ready.trim(), "LOCKED");

        let clock = Arc::new(codepuppy_contracts::ports::ManualClock::default());
        let store = AppStateFileStore::new(&layout, hardening).with_clock(Arc::clone(&clock) as Arc<dyn ClockPort>);
        let store_bg = store.clone();
        let clock_bg = Arc::clone(&clock);
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let res = store_bg.update_or_defer(AppStateCommand::ChangeSidebar(LayoutChange::CloseSidebar(true)));
            let _ = tx.send(res);
        });
        // Before 5 seconds elapse on the injected clock, the store keeps polling; once 5 seconds elapse it returns Conflict.
        std::thread::sleep(Duration::from_millis(30));
        clock_bg.advance_millis(4_900);
        assert!(matches!(rx.recv_timeout(Duration::from_millis(30)), Err(mpsc::RecvTimeoutError::Timeout)));
        clock_bg.advance_millis(200);
        let got = rx.recv_timeout(Duration::from_secs(2));
        // Startup `read()` also respects the 5-second bound and never hangs.
        let store_read = store.clone();
        let clock_read = Arc::clone(&clock);
        let (read_tx, read_rx) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            let _ = read_tx.send(store_read.read());
        });
        std::thread::sleep(Duration::from_millis(20));
        clock_read.advance_millis(5_100);
        let read_got = read_rx.recv_timeout(Duration::from_secs(2));
        // Always release the second process before asserting so workers never leak on failure.
        holder.take();
        let _ = worker.join();
        let _ = reader.join();
        let err = got.expect("update_or_defer must not hang indefinitely when another process holds the lock");
        assert_eq!(err, Err(AppStateWriteError::Conflict));
        assert_eq!(read_got.expect("read must not hang indefinitely"), Err(StorageFailure::Interrupted));
        assert_eq!(fs::read(seed.path()).unwrap(), before_bytes, "nothing may be written while locked");

        // Once the other process is gone, the deferred change lands with the next update.
        let after = store.update(AppStateCommand::SetLanguage(InterfaceLanguage::English)).unwrap();
        assert!(after.sidebar.is_closed, "deferred change must stay waiting and land on retry");
        assert_eq!(after.language, Some(InterfaceLanguage::English));
    }
}
