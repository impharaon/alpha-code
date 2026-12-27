//! Background memory reads and writes. A window's memory read, edit or candidate decision is
//! queued on a bounded lane and run by one worker thread against the memory domain, so reading
//! and writing the memory file never runs inside a frame or an input handler. Results come back,
//! in submission order, on a second channel the host drains when a window polls; each names the
//! window that asked, the scope and the revision the result is at.
//!
//! The worker also keeps the files a running engine reads its memories from up to date
//! ([`MemoryContext`]): after every job, when the settings or the open projects changed, and when a
//! memory file was edited or removed by another program, which it looks for as often as the application
//! looks at its background work.

use std::sync::Arc;
use std::time::Instant;

use codepuppy_contracts::entities::WindowId;
use codepuppy_settings::DomainError as SettingsError;
pub use codepuppy_workspace::MemoryRequest;
use codepuppy_workspace::{
    MemoryBatchRecord, MemoryDoneRecord, MemoryJobRecord, MemoryRefreshKind, MemorySyncRecord, MemoryWorkerState,
    SettledMemoryItem,
};

use super::HostError;
use super::background::TICK_EVERY;
use crate::composition::local::{DesktopMemory, MemoryContext};
use crate::runtime::{LaneGauge, LaneOutcome, LeftWork, SerialLane, TaskSubmitError, WriteGate};

/// Memory jobs that can wait for the worker at once; a full queue refuses instead of blocking.
pub const QUEUE_CAPACITY: usize = 64;

/// Who asked, and what the result is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryPurpose {
    /// A fresh read for every window (`None`) or for one.
    Observe(Option<WindowId>),
    /// One window throws its draft away for the text as stored.
    Reload(WindowId),
    /// One window's own write.
    Write(WindowId),
}

pub type MemoryJob = MemoryJobRecord<MemoryPurpose>;
pub type MemoryDone = MemoryDoneRecord<MemoryPurpose, HostError>;
pub type MemorySyncOutcome = MemorySyncRecord<HostError>;
pub type MemoryBatch = MemoryBatchRecord<MemoryPurpose, HostError>;

fn sync_outcome(
    (seq, res): (
        u64,
        Result<(), codepuppy_contracts::primitives::MutationFailure<codepuppy_contracts::storage::StorageFailure>>,
    ),
) -> MemorySyncOutcome {
    MemorySyncOutcome { seq, result: res.map_err(|failure| SettingsError::Unwritten(failure).into()) }
}

enum LaneMeta {
    Job(MemoryDone),
    ContextRefresh,
}

enum LaneResult {
    Job { done: MemoryDone, context_sync: Option<MemorySyncOutcome> },
    ContextRefresh(Option<MemorySyncOutcome>),
}

/// Executes `job` on `memory` and refreshes what engines read (`memory-context/`), reporting saved
/// memory text and engine-copy sync separately.
fn run_and_carry(
    memory: &DesktopMemory,
    context: Option<&MemoryContext>,
    seq: u64,
    job: MemoryJob,
) -> (MemoryDone, Option<MemorySyncOutcome>) {
    let MemoryJob { purpose, scope, request } = job;
    let (saved_text, result) = memory.apply(&scope, request);
    let done = MemoryDone { purpose, seq, scope, saved_text, result: result.map_err(HostError::Memory) };
    (done, context.map(|ctx| sync_outcome(ctx.refresh_numbered())))
}

/// The host's handle on the background memory worker.
pub struct MemoryWorker {
    lane: SerialLane<LaneResult, LaneMeta>,
    memory: Arc<DesktopMemory>,
    /// What engines read; `None` until the composition connects the data root's.
    context: Option<Arc<MemoryContext>>,
    /// When the worker was last asked to look for memory files other programs changed.
    looked: Option<Instant>,
    state: MemoryWorkerState<MemoryPurpose, HostError>,
}

impl MemoryWorker {
    /// Starts the worker on the memory that lies behind `writes`.
    pub fn start(memory: Arc<DesktopMemory>, writes: Arc<WriteGate>) -> MemoryWorker {
        let lane = SerialLane::start_behind("codepuppy-memory-worker", QUEUE_CAPACITY, Some(writes));
        MemoryWorker { lane, memory, context: None, looked: None, state: MemoryWorkerState::new() }
    }

    pub fn service(&self) -> Arc<DesktopMemory> {
        Arc::clone(&self.memory)
    }

    /// Keeps `context` up to date from now on. Nothing is read or written here.
    pub fn connect(&mut self, context: Arc<MemoryContext>) {
        self.context = Some(context);
    }

    /// Queues a refresh of what engines read when the settings or the open projects changed, and a look
    /// at the memory files themselves every [`TICK_EVERY`]. Nothing is read or written here.
    pub fn follow(&mut self) {
        let Some(context) = self.context.clone() else { return };
        let rested = self.lane.pending() == 0 && self.looked.is_none_or(|looked| looked.elapsed() >= TICK_EVERY);
        let Some(kind) = self.state.decide_refresh(context.is_due(), rested) else { return };
        let sync_context = Arc::clone(&context);
        let refresh = move || {
            let outcome = match kind {
                MemoryRefreshKind::Due => Some(sync_context.refresh_numbered()),
                MemoryRefreshKind::IfEdited => sync_context.refresh_if_edited_numbered(),
            };
            LaneResult::ContextRefresh(outcome.map(sync_outcome))
        };
        match self.lane.submit(LaneMeta::ContextRefresh, refresh) {
            Ok(()) => {
                self.looked = Some(Instant::now());
                self.state.note_refresh_queued();
            }
            Err(refused) => self.state.note_refresh_refused(context.next_sync_seq(), refused.reason.into()),
        }
    }

    /// Queues `job`. Never reads or writes the file itself; a full or stopped worker refuses.
    pub fn submit(&mut self, job: MemoryJob) {
        let seq = self.state.next_job_seq();
        let (memory, context) = (Arc::clone(&self.memory), self.context.clone());
        let interrupted = MemoryDone::failed(seq, job.clone(), HostError::Interrupted);
        let run = move || {
            let (done, context_sync) = run_and_carry(&memory, context.as_deref(), seq, job);
            LaneResult::Job { done, context_sync }
        };
        if let Err(refused) = self.lane.submit(LaneMeta::Job(interrupted), run)
            && let LaneMeta::Job(done) = refused.meta
        {
            self.state.note_job_refused(done.with_error(refused.reason.into()));
        }
    }

    fn settled(&mut self, ended: Vec<LaneOutcome<LaneResult, LaneMeta>>) -> MemoryBatch {
        let next_seq = || self.context.as_ref().map_or(u64::MAX, |ctx| ctx.next_sync_seq());
        let items = ended.into_iter().map(|outcome| match outcome {
            LaneOutcome::Completed { result: LaneResult::Job { done, context_sync }, .. } => {
                SettledMemoryItem::Job { done, sync: context_sync }
            }
            LaneOutcome::Completed { result: LaneResult::ContextRefresh(sync), .. } => SettledMemoryItem::Refresh(sync),
            LaneOutcome::Aborted { meta: LaneMeta::Job(interrupted) } => {
                SettledMemoryItem::Job { done: interrupted, sync: None }
            }
            LaneOutcome::Aborted { meta: LaneMeta::ContextRefresh } => {
                SettledMemoryItem::RefreshFailed(MemorySyncOutcome {
                    seq: next_seq(),
                    result: Err(HostError::Interrupted),
                })
            }
            LaneOutcome::NotBegun { meta: LaneMeta::Job(done) } => {
                SettledMemoryItem::Job { done: done.with_error(TaskSubmitError::WorkerStopped.into()), sync: None }
            }
            LaneOutcome::NotBegun { meta: LaneMeta::ContextRefresh } => {
                SettledMemoryItem::RefreshFailed(MemorySyncOutcome {
                    seq: next_seq(),
                    result: Err(TaskSubmitError::WorkerStopped.into()),
                })
            }
        });
        self.state.settle(items)
    }

    /// Results that are ready now, in submission order. Never waits.
    pub fn drain(&mut self) -> MemoryBatch {
        let ended = self.lane.drain();
        self.settled(ended)
    }

    /// Waits for every queued job and returns all results. Off the frame path only: tests, the
    /// headless smoke run, a data clear and shutdown.
    pub fn finish(&mut self) -> MemoryBatch {
        let ended = self.lane.finish();
        self.settled(ended)
    }

    /// [`Self::finish`] for as long as `deadline` allows. For the end of the application.
    pub fn finish_until(&mut self, deadline: Instant) -> MemoryBatch {
        let ended = self.lane.finish_until(deadline);
        self.settled(ended)
    }

    /// How every job ended that is left once the worker was stopped, counted in `left`.
    pub fn end(&mut self, left: &mut LeftWork) -> MemoryBatch {
        let ended = self.lane.end();
        left.count(&ended);
        self.settled(ended)
    }

    /// Accepts nothing more; what was accepted still runs.
    pub fn close(&mut self) {
        self.lane.close();
    }

    /// Waits until `deadline` for the worker to end and leaves it behind if it does not.
    pub fn stop_until(&mut self, deadline: Instant) -> bool {
        self.lane.stop_until(deadline)
    }

    /// Where the worker's jobs are, for the diagnostics.
    pub fn gauge(&self) -> Arc<LaneGauge> {
        self.lane.gauge()
    }

    /// Jobs queued and not yet drained.
    pub fn pending(&self) -> usize {
        self.lane.pending() + self.state.local_pending()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use codepuppy_contracts::entities::ProjectId;
    use codepuppy_contracts::primitives::{MutationFailure, RevisionToken};
    use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};
    use codepuppy_platform::SystemClock;
    use codepuppy_workspace::{MemoryCommitError, MemoryPorts, MemoryScope};

    use super::*;
    use crate::composition::local::{MemoryPortsBox, SharedClock};

    /// Memory storage in memory that notes which thread touched it.
    #[derive(Clone, Default)]
    struct ThreadNotingStore {
        threads: Arc<Mutex<Vec<Option<String>>>>,
        bytes: Arc<Mutex<Option<Vec<u8>>>>,
    }

    impl ThreadNotingStore {
        fn note(&self) {
            self.threads.lock().unwrap().push(std::thread::current().name().map(str::to_owned));
        }
    }

    impl MemoryPorts for ThreadNotingStore {
        fn read_memory(&self, _scope: &MemoryScope) -> Result<RawReadOutcome, StorageFailure> {
            self.note();
            Ok(self.bytes.lock().unwrap().clone().map_or(RawReadOutcome::Missing, RawReadOutcome::Bytes))
        }

        fn commit_memory(
            &self,
            _scope: &MemoryScope,
            _expected: Option<&RevisionToken>,
            bytes: &[u8],
        ) -> Result<(), MutationFailure<MemoryCommitError>> {
            self.note();
            *self.bytes.lock().unwrap() = Some(bytes.to_vec());
            Ok(())
        }
    }

    #[test]
    fn the_memory_file_is_read_and_written_on_the_worker_never_by_the_caller() {
        let store = ThreadNotingStore::default();
        let memory =
            DesktopMemory::new(MemoryPortsBox(Box::new(store.clone())), SharedClock(Arc::new(SystemClock::new())));
        let mut worker = MemoryWorker::start(Arc::new(memory), Arc::default());
        let window = WindowId::new(1);
        let read = MemoryJob {
            purpose: MemoryPurpose::Observe(None),
            scope: MemoryScope::UserPrivate,
            request: MemoryRequest::Read,
        };
        worker.submit(read);
        let read = worker.finish().jobs;
        let projection = read[0].result.clone().unwrap();
        worker.submit(MemoryJob {
            purpose: MemoryPurpose::Write(window),
            scope: MemoryScope::UserPrivate,
            request: MemoryRequest::Edit { expected: projection.revision, text: String::from("- [x] tea") },
        });
        let written = worker.finish().jobs;
        assert_eq!(written.len(), 1);
        assert!(written[0].result.is_ok(), "{written:?}");
        assert_eq!(worker.pending(), 0);

        let threads = store.threads.lock().unwrap().clone();
        assert!(!threads.is_empty());
        assert!(
            threads.iter().all(|name| name.as_deref() == Some("codepuppy-memory-worker")),
            "every read and write ran on the worker: {threads:?}"
        );
    }

    /// Memory files by scope, which the user edits outside the desktop too.
    #[derive(Clone, Default)]
    struct Files(Arc<Mutex<BTreeMap<String, Vec<u8>>>>);

    impl Files {
        fn write_by_hand(&self, scope: &MemoryScope, text: &str) {
            self.0.lock().unwrap().insert(format!("{scope:?}"), text.as_bytes().to_vec());
        }

        fn text(&self, scope: &MemoryScope) -> String {
            String::from_utf8(self.0.lock().unwrap()[&format!("{scope:?}")].clone()).unwrap()
        }
    }

    impl MemoryPorts for Files {
        fn read_memory(&self, scope: &MemoryScope) -> Result<RawReadOutcome, StorageFailure> {
            let files = self.0.lock().unwrap();
            Ok(files.get(&format!("{scope:?}")).cloned().map_or(RawReadOutcome::Missing, RawReadOutcome::Bytes))
        }

        fn commit_memory(
            &self,
            scope: &MemoryScope,
            _expected: Option<&RevisionToken>,
            bytes: &[u8],
        ) -> Result<(), MutationFailure<MemoryCommitError>> {
            self.0.lock().unwrap().insert(format!("{scope:?}"), bytes.to_vec());
            Ok(())
        }
    }

    #[test]
    fn a_file_changed_outside_is_read_again_for_its_own_scope_and_reaches_no_other_project() {
        let files = Files::default();
        let memory =
            DesktopMemory::new(MemoryPortsBox(Box::new(files.clone())), SharedClock(Arc::new(SystemClock::new())));
        let mut worker = MemoryWorker::start(Arc::new(memory), Arc::default());
        let project = |id| MemoryScope::Project(ProjectId::new(id).unwrap());
        let scopes = [MemoryScope::UserPrivate, project("one"), project("two")];
        for (scope, text) in scopes.iter().zip(["- [x] mine", "- [x] of one", "- [x] of two"]) {
            files.write_by_hand(scope, text);
        }
        // What every scope holds now, each answer naming the scope it is of.
        let mut read = || {
            for scope in &scopes {
                let purpose = MemoryPurpose::Observe(None);
                worker.submit(MemoryJob { purpose, scope: scope.clone(), request: MemoryRequest::Read });
            }
            let done = worker.finish().jobs;
            assert_eq!(done.iter().map(|done| &done.scope).collect::<Vec<_>>(), scopes.iter().collect::<Vec<_>>());
            done.into_iter().map(|done| done.result.unwrap()).collect::<Vec<_>>()
        };
        let before = read();

        // Only the project whose file changed reads differently, and it holds nothing of the others.
        files.write_by_hand(&scopes[1], "- [x] changed by hand");
        let after = read();
        assert_eq!((&after[0], &after[2]), (&before[0], &before[2]));
        assert_ne!(after[1].revision, before[1].revision);
        assert_eq!(
            [0, 1, 2].map(|at: usize| after[at].text.as_str()),
            ["- mine\n", "- changed by hand\n", "- of two\n"]
        );

        // An edit over what the file held before is refused and changes no file.
        worker.submit(MemoryJob {
            purpose: MemoryPurpose::Write(WindowId::new(1)),
            scope: scopes[1].clone(),
            request: MemoryRequest::Edit { expected: before[1].revision.clone(), text: String::from("- [x] stale") },
        });
        assert!(worker.finish().jobs[0].result.is_err());
        assert_eq!(
            [0, 1, 2].map(|at: usize| files.text(&scopes[at])),
            ["- [x] mine", "- [x] changed by hand", "- [x] of two"]
        );
    }

    #[test]
    fn a_full_queue_does_not_swallow_a_due_context_refresh() {
        use std::sync::mpsc;
        use std::time::Duration;

        use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
        use codepuppy_settings::SettingsService;

        use crate::composition::SettingsPortsBox;
        use crate::composition::local::{DesktopWorkspaces, HostWorkspaces, LexicalWorkspaces};

        struct BlockingStore {
            entered: Mutex<Option<mpsc::Sender<()>>>,
            release: Mutex<Option<mpsc::Receiver<()>>>,
        }

        impl MemoryPorts for BlockingStore {
            fn read_memory(&self, _scope: &MemoryScope) -> Result<RawReadOutcome, StorageFailure> {
                if let Some(entered) = self.entered.lock().unwrap().take() {
                    entered.send(()).ok();
                }
                if let Some(release) = self.release.lock().unwrap().take() {
                    release.recv_timeout(Duration::from_secs(5)).expect("release barrier");
                }
                Ok(RawReadOutcome::Missing)
            }

            fn commit_memory(
                &self,
                _scope: &MemoryScope,
                _expected: Option<&RevisionToken>,
                _bytes: &[u8],
            ) -> Result<(), MutationFailure<MemoryCommitError>> {
                Ok(())
            }
        }

        let own = crate::HostEnvironment::system(|_| None).ids.mint_request_id().unwrap();
        let stamp = own.as_str();
        let dir = std::env::temp_dir().join(format!("cp-mem-worker-full-{stamp}"));
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(dir.clone()).unwrap() };
        let composed = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let settings = Arc::new(SettingsService::new(SettingsPortsBox::new(Box::new(composed.settings))));
        settings.reload().unwrap();
        let ctx_memory = Arc::new(DesktopMemory::new(
            MemoryPortsBox(Box::new(composed.memory)),
            SharedClock(Arc::new(SystemClock::new())),
        ));
        let workspaces = Arc::new(DesktopWorkspaces::new(
            HostWorkspaces { folders: Arc::new(LexicalWorkspaces), pty: None },
            codepuppy_workspace::IdentityOptions::default(),
        ));
        let context = Arc::new(MemoryContext::new(&dir, settings, ctx_memory, workspaces));

        let (tx_entered, rx_entered) = mpsc::channel();
        let (tx_release, rx_release) = mpsc::channel();
        let blocking = BlockingStore { entered: Mutex::new(Some(tx_entered)), release: Mutex::new(Some(rx_release)) };
        let worker_memory =
            DesktopMemory::new(MemoryPortsBox(Box::new(blocking)), SharedClock(Arc::new(SystemClock::new())));
        let mut worker = MemoryWorker::start(Arc::new(worker_memory), Arc::default());
        worker.connect(Arc::clone(&context));

        // Hold job #1 on the worker thread, then fill the bounded queue to capacity.
        let read_job = || MemoryJob {
            purpose: MemoryPurpose::Observe(None),
            scope: MemoryScope::UserPrivate,
            request: MemoryRequest::Read,
        };
        worker.submit(read_job());
        rx_entered.recv_timeout(Duration::from_secs(5)).expect("worker entered first job");
        for _ in 0..QUEUE_CAPACITY {
            worker.submit(read_job());
        }

        assert!(context.is_due());
        worker.follow();
        assert!(context.is_due(), "queue-full refusal must not advance followed");
        let drained = worker.drain();
        assert_eq!(
            drained.context_sync.map(|s| s.result),
            Some(Err(HostError::Busy(TaskSubmitError::QueueFull))),
            "full queue must be reported instead of swallowed"
        );

        tx_release.send(()).unwrap();
        let finished = worker.finish();
        assert_eq!(finished.context_sync.map(|s| s.result), Some(Ok(())));
        assert!(!context.is_due());
    }

    #[test]
    fn completed_unread_jobs_do_not_hide_a_newer_queue_full_refusal() {
        use std::time::Duration;

        use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
        use codepuppy_settings::SettingsService;

        use crate::composition::SettingsPortsBox;
        use crate::composition::local::{DesktopWorkspaces, HostWorkspaces, LexicalWorkspaces};

        let own = crate::HostEnvironment::system(|_| None).ids.mint_request_id().unwrap();
        let stamp = own.as_str();
        let dir = std::env::temp_dir().join(format!("cp-mem-worker-unread-full-{stamp}"));
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(dir.clone()).unwrap() };
        let composed = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let settings = Arc::new(SettingsService::new(SettingsPortsBox::new(Box::new(composed.settings))));
        settings.reload().unwrap();
        let ctx_memory = Arc::new(DesktopMemory::new(
            MemoryPortsBox(Box::new(composed.memory)),
            SharedClock(Arc::new(SystemClock::new())),
        ));
        let workspaces = Arc::new(DesktopWorkspaces::new(
            HostWorkspaces { folders: Arc::new(LexicalWorkspaces), pty: None },
            codepuppy_workspace::IdentityOptions::default(),
        ));
        let context = Arc::new(MemoryContext::new(&dir, Arc::clone(&settings), ctx_memory, workspaces));

        let files = Files::default();
        let worker_memory =
            DesktopMemory::new(MemoryPortsBox(Box::new(files)), SharedClock(Arc::new(SystemClock::new())));
        let mut worker = MemoryWorker::start(Arc::new(worker_memory), Arc::default());
        worker.connect(Arc::clone(&context));

        // Fill capacity with 64 fast Read jobs and wait until the worker finishes running all 64 without draining.
        for _ in 0..QUEUE_CAPACITY {
            worker.submit(MemoryJob {
                purpose: MemoryPurpose::Observe(None),
                scope: MemoryScope::UserPrivate,
                request: MemoryRequest::Read,
            });
        }
        let deadline = Instant::now() + Duration::from_secs(30);
        while worker.lane.gauge().load().unread < QUEUE_CAPACITY {
            assert!(Instant::now() < deadline, "all 64 jobs end: {:?}", worker.lane.gauge().load());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!context.is_due(), "all 64 jobs completed and refreshed context");

        // Mutate settings so a newer refresh becomes due while all 64 unread outcomes still occupy capacity.
        let seen = settings.read_ui().unwrap();
        let mut next = seen.value.clone();
        next.memory.max_items = 11;
        settings.submit_ui(Some(&seen.value), &seen.revision, next).unwrap();
        assert!(context.is_due());

        worker.follow();
        let drained = worker.drain();
        assert_eq!(
            drained.context_sync.map(|s| s.result),
            Some(Err(HostError::Busy(TaskSubmitError::QueueFull))),
            "newer QueueFull refusal must not be overwritten by older unread completions"
        );
    }
}
