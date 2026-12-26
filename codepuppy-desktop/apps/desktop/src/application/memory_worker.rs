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
use codepuppy_contracts::primitives::RevisionToken;
use codepuppy_settings::DomainError as SettingsError;
use codepuppy_workspace::{MemoryEntryId, MemoryProjection, MemoryScope};

use super::HostError;
use super::background::TICK_EVERY;
use crate::composition::local::{DesktopMemory, MemoryContext};
use crate::runtime::{LaneGauge, LaneOutcome, LeftWork, SerialLane, TaskSubmitError, WriteGate};

/// Memory jobs that can wait for the worker at once; a full queue refuses instead of blocking.
pub const QUEUE_CAPACITY: usize = 64;

/// What the worker is asked to do with one scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemoryRequest {
    /// Read the scope as stored now. Never writes.
    Read,
    /// Apply a window's edited text against the revision it read.
    Edit { expected: RevisionToken, text: String },
    /// Confirm one candidate against the revision the window showed.
    Confirm { expected: RevisionToken, id: MemoryEntryId },
    /// Dismiss one candidate, deleting it, against the revision the window showed.
    Dismiss { expected: RevisionToken, id: MemoryEntryId },
}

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

/// One queued memory job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryJob {
    pub purpose: MemoryPurpose,
    pub scope: MemoryScope,
    pub request: MemoryRequest,
}

/// What a queued job did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryDone {
    pub purpose: MemoryPurpose,
    /// The job's place among every job handed to the worker, refused ones included.
    pub seq: u64,
    pub scope: MemoryScope,
    /// The text an edit wrote, so the window can tell whether it typed more meanwhile.
    pub saved_text: Option<String>,
    /// The projection after the job, at the revision it names.
    pub result: Result<MemoryProjection, HostError>,
}

impl MemoryDone {
    /// A job the worker ended on: nobody can say what became of it. A write is guarded by the revision it
    /// named, so making it again never overwrites one that did land.
    fn interrupted(seq: u64, job: MemoryJob) -> MemoryDone {
        let saved_text = match job.request {
            MemoryRequest::Edit { text, .. } => Some(text),
            MemoryRequest::Read | MemoryRequest::Confirm { .. } | MemoryRequest::Dismiss { .. } => None,
        };
        MemoryDone { purpose: job.purpose, seq, scope: job.scope, saved_text, result: Err(HostError::Interrupted) }
    }

    /// The same job, which never began.
    fn not_begun(self, reason: TaskSubmitError) -> MemoryDone {
        MemoryDone { result: Err(reason.into()), ..self }
    }
}

fn run(memory: &DesktopMemory, seq: u64, job: MemoryJob) -> MemoryDone {
    let MemoryJob { purpose, scope, request } = job;
    let (saved_text, result) = match request {
        MemoryRequest::Read => (None, memory.read(&scope)),
        MemoryRequest::Edit { expected, text } => {
            let result = memory.edit(&scope, &expected, &text).map(|outcome| outcome.projection);
            (Some(text), result)
        }
        MemoryRequest::Confirm { expected, id } => {
            (None, memory.confirm(&scope, &expected, &id).map(|outcome| outcome.projection))
        }
        MemoryRequest::Dismiss { expected, id } => {
            (None, memory.delete(&scope, &expected, &[id]).map(|outcome| outcome.projection))
        }
    };
    MemoryDone { purpose, seq, scope, saved_text, result: result.map_err(HostError::Memory) }
}

/// Numbered `memory-context/` refresh result so older unread results never overwrite newer ones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemorySyncOutcome {
    pub seq: u64,
    pub result: Result<(), HostError>,
}

/// Finished memory jobs together with the latest outcome of refreshing what running engines read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemoryBatch {
    pub jobs: Vec<MemoryDone>,
    pub context_sync: Option<MemorySyncOutcome>,
}

enum LaneMeta {
    Job(MemoryDone),
    ContextRefresh,
}

enum LaneResult {
    Job { done: MemoryDone, context_sync: Option<MemorySyncOutcome> },
    ContextRefresh(Option<MemorySyncOutcome>),
}

/// [`run`], and what engines read of the memory follows it. Saved memory text and the refreshed
/// engine copy (`memory-context/`) are reported separately so a saved edit is shown as saved while
/// any `memory-context/` sync failure is surfaced on the memory injection rows.
fn run_and_carry(
    memory: &DesktopMemory,
    context: Option<&MemoryContext>,
    seq: u64,
    job: MemoryJob,
) -> (MemoryDone, Option<MemorySyncOutcome>) {
    let done = run(memory, seq, job);
    let sync = context.map(|context| {
        let (sync_seq, res) = context.refresh_numbered();
        MemorySyncOutcome { seq: sync_seq, result: res.map_err(|failure| SettingsError::Unwritten(failure).into()) }
    });
    (done, sync)
}

/// The host's handle on the background memory worker.
pub struct MemoryWorker {
    /// Each accepted job is kept as what it becomes if the worker ends before it; background context
    /// refreshes report their outcome back so stale sync errors clear once their cause is gone.
    lane: SerialLane<LaneResult, LaneMeta>,
    memory: Arc<DesktopMemory>,
    /// What engines read; `None` until the composition connects the data root's.
    context: Option<Arc<MemoryContext>>,
    /// When the worker was last asked to look for memory files other programs changed.
    looked: Option<Instant>,
    /// Whether a background `follow()` refresh is already queued or running on the lane.
    refresh_in_flight: bool,
    /// Whether the most recent context refresh failed (retries wait `TICK_EVERY` instead of spinning).
    refresh_failed: bool,
    /// Refusals of jobs the lane did not accept.
    local: Vec<MemoryDone>,
    /// Refusal of a background context refresh the lane did not accept (e.g. `QueueFull`).
    local_sync: Option<MemorySyncOutcome>,
    /// The number of the last job handed over.
    seq: u64,
}

impl MemoryWorker {
    /// Starts the worker on the memory that lies behind `writes`.
    pub fn start(memory: Arc<DesktopMemory>, writes: Arc<WriteGate>) -> MemoryWorker {
        let lane = SerialLane::start_behind("codepuppy-memory-worker", QUEUE_CAPACITY, Some(writes));
        MemoryWorker {
            lane,
            memory,
            context: None,
            looked: None,
            refresh_in_flight: false,
            refresh_failed: false,
            local: Vec::new(),
            local_sync: None,
            seq: 0,
        }
    }

    pub fn service(&self) -> Arc<DesktopMemory> {
        Arc::clone(&self.memory)
    }

    /// Keeps `context` up to date from now on. Nothing is read or written here.
    pub fn connect(&mut self, context: Arc<MemoryContext>) {
        self.context = Some(context);
    }

    /// Queues a refresh of what engines read when the settings or the open projects changed, and a look
    /// at the memory files themselves every [`TICK_EVERY`]. Nothing is read or written here. The outcome
    /// comes back via [`MemoryBatch::context_sync`], including when the lane is full.
    pub fn follow(&mut self) {
        let Some(context) = self.context.clone() else { return };
        if self.refresh_in_flight {
            return;
        }
        let due = context.is_due();
        let rested = self.lane.pending() == 0 && self.looked.is_none_or(|looked| looked.elapsed() >= TICK_EVERY);
        let retry_due = due && !self.refresh_failed;
        if !retry_due && !rested {
            return;
        }
        let sync_context = Arc::clone(&context);
        let refresh = move || {
            let outcome =
                if due { Some(sync_context.refresh_numbered()) } else { sync_context.refresh_if_edited_numbered() };
            LaneResult::ContextRefresh(outcome.map(|(seq, res)| MemorySyncOutcome {
                seq,
                result: res.map_err(|failure| SettingsError::Unwritten(failure).into()),
            }))
        };
        match self.lane.submit(LaneMeta::ContextRefresh, refresh) {
            Ok(()) => {
                self.looked = Some(Instant::now());
                self.refresh_in_flight = true;
            }
            Err(refused) => {
                self.refresh_failed = true;
                self.local_sync =
                    Some(MemorySyncOutcome { seq: context.next_sync_seq(), result: Err(refused.reason.into()) });
            }
        }
    }

    /// Queues `job`. Never reads or writes the file itself; a full or stopped worker refuses.
    pub fn submit(&mut self, job: MemoryJob) {
        self.seq += 1;
        let (memory, context, seq) = (Arc::clone(&self.memory), self.context.clone(), self.seq);
        let interrupted = MemoryDone::interrupted(seq, job.clone());
        let run = move || {
            let (done, context_sync) = run_and_carry(&memory, context.as_deref(), seq, job);
            LaneResult::Job { done, context_sync }
        };
        if let Err(refused) = self.lane.submit(LaneMeta::Job(interrupted), run)
            && let LaneMeta::Job(done) = refused.meta
        {
            self.local.push(done.not_begun(refused.reason));
        }
    }

    fn settled(&mut self, ended: Vec<LaneOutcome<LaneResult, LaneMeta>>) -> MemoryBatch {
        let mut jobs = std::mem::take(&mut self.local);
        let mut context_sync = self.local_sync.take();
        let mut keep_newest = |candidate: MemorySyncOutcome| {
            if context_sync.as_ref().is_none_or(|existing| candidate.seq >= existing.seq) {
                context_sync = Some(candidate);
            }
        };
        for outcome in ended {
            match outcome {
                LaneOutcome::Completed { result: LaneResult::Job { done, context_sync: sync }, .. } => {
                    jobs.push(done);
                    if let Some(sync) = sync {
                        keep_newest(sync);
                    }
                }
                LaneOutcome::Completed { result: LaneResult::ContextRefresh(sync), .. } => {
                    self.refresh_in_flight = false;
                    if let Some(sync) = sync {
                        keep_newest(sync);
                    }
                }
                LaneOutcome::Aborted { meta: LaneMeta::Job(interrupted) } => jobs.push(interrupted),
                LaneOutcome::Aborted { meta: LaneMeta::ContextRefresh } => {
                    self.refresh_in_flight = false;
                    let seq = self.context.as_ref().map_or(u64::MAX, |ctx| ctx.next_sync_seq());
                    keep_newest(MemorySyncOutcome { seq, result: Err(HostError::Interrupted) });
                }
                LaneOutcome::NotBegun { meta: LaneMeta::Job(done) } => {
                    jobs.push(done.not_begun(TaskSubmitError::WorkerStopped));
                }
                LaneOutcome::NotBegun { meta: LaneMeta::ContextRefresh } => {
                    self.refresh_in_flight = false;
                    let seq = self.context.as_ref().map_or(u64::MAX, |ctx| ctx.next_sync_seq());
                    keep_newest(MemorySyncOutcome { seq, result: Err(TaskSubmitError::WorkerStopped.into()) });
                }
            }
        }
        if let Some(newest) = &context_sync {
            self.refresh_failed = newest.result.is_err();
        }
        jobs.sort_by_key(|done| done.seq);
        MemoryBatch { jobs, context_sync }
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
        self.lane.pending() + self.local.len() + usize::from(self.local_sync.is_some())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use codepuppy_contracts::entities::ProjectId;
    use codepuppy_contracts::primitives::MutationFailure;
    use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};
    use codepuppy_platform::SystemClock;
    use codepuppy_workspace::{MemoryCommitError, MemoryPorts};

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
