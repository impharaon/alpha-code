//! Background work on the memories. What a window asks for is queued on a bounded lane and run by one worker thread
//! against the memory domain, so no memory file is read or written inside a frame or an input handler. Results come back,
//! in submission order, on a second channel the host drains when a window polls.
//!
//! The worker also tells the list whenever a file was written, changed or removed, by whoever, and keeps the files a
//! running engine reads its memories from up to date ([`MemoryContext`]). It looks for that after every job, when the
//! settings changed, and as often as the application looks at its background work.

use std::sync::Arc;
use std::time::Instant;

use codepuppy_contracts::entities::WindowId;
use codepuppy_settings::DomainError as SettingsError;
use codepuppy_workspace::{
    MemoryBatchRecord, MemoryDoneRecord, MemoryJobRecord, MemoryListing, MemorySyncRecord, MemoryWorkerState,
    NumberedRefresh, SettledMemoryItem,
};

use super::HostError;
use super::background::TICK_EVERY;
use crate::composition::local::{DesktopMemory, MemoryContext};
use crate::runtime::{LaneGauge, LaneOutcome, LeftWork, SerialLane, TaskSubmitError, WriteGate};

/// Memory jobs that can wait for the worker at once; a full queue refuses instead of blocking.
pub const QUEUE_CAPACITY: usize = 64;

/// What a window asked for.
pub type MemoryJob = MemoryJobRecord<WindowId>;
pub type MemoryDone = MemoryDoneRecord<WindowId, HostError>;
pub type MemorySyncOutcome = MemorySyncRecord<HostError>;
pub type MemoryBatch = MemoryBatchRecord<WindowId, HostError>;

pub(super) fn sync_outcome((seq, result): NumberedRefresh) -> MemorySyncOutcome {
    MemorySyncOutcome { seq, result: result.map_err(|failure| SettingsError::Unwritten(failure).into()) }
}

/// What one job of the lane found; `done` is what a window asked for, if one did.
struct Looked {
    done: Option<MemoryDone>,
    listing: Option<Result<MemoryListing, HostError>>,
    sync: Option<MemorySyncOutcome>,
}

/// The host's handle on the background memory worker.
pub struct MemoryWorker {
    /// Each job with how what a window asked for ends when the job does not.
    lane: SerialLane<Looked, Option<MemoryDone>>,
    memory: Arc<DesktopMemory>,
    /// What engines read; `None` until the composition connects the data root's.
    context: Option<Arc<MemoryContext>>,
    /// When the worker was last asked to look for memory files other programs changed.
    looked: Option<Instant>,
    state: MemoryWorkerState<WindowId, HostError>,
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

    /// What the worker does: `job`, if there is one, and a look at what is stored after it.
    fn work(&self, job: Option<(u64, MemoryJob)>) -> impl FnOnce() -> Looked + Send + 'static {
        let (memory, context) = (Arc::clone(&self.memory), self.context.clone());
        move || {
            let done = job.map(|(seq, job)| {
                let result = memory.apply(job.request.clone()).map_err(HostError::Memory);
                job.ended(seq, result)
            });
            let listing = memory.news().map(|news| news.map_err(HostError::Memory));
            let sync = context.and_then(|context| context.refresh_if_changed()).map(sync_outcome);
            Looked { done, listing, sync }
        }
    }

    /// Queues a look at the memory files when the settings changed, and every [`TICK_EVERY`]. Nothing is read or
    /// written here.
    pub fn follow(&mut self) {
        let rested = self.lane.pending() == 0 && self.looked.is_none_or(|looked| looked.elapsed() >= TICK_EVERY);
        if !self.state.looks(self.context.as_ref().is_some_and(|context| context.is_due()), rested) {
            return;
        }
        match self.lane.submit(None, self.work(None)) {
            Ok(()) => {
                self.looked = Some(Instant::now());
                self.state.note_refresh_queued();
            }
            Err(refused) => self.state.note_refresh_refused(self.next_seq(), refused.reason.into()),
        }
    }

    fn next_seq(&self) -> u64 {
        self.context.as_ref().map_or(u64::MAX, |context| context.next_seq())
    }

    /// The number of the next job.
    pub const fn number_job(&mut self) -> u64 {
        self.state.next_job_seq()
    }

    /// Queues `job` as number `seq`. Never reads or writes a file itself; a full or stopped worker refuses.
    pub fn submit(&mut self, seq: u64, job: MemoryJob) {
        let interrupted = job.clone().ended(seq, Err(HostError::Interrupted));
        let work = self.work(Some((seq, job)));
        if let Err(refused) = self.lane.submit(Some(interrupted), work)
            && let Some(done) = refused.meta
        {
            self.state.note_job_refused(MemoryDone { result: Err(refused.reason.into()), ..done });
        }
    }

    fn settled(&mut self, ended: Vec<LaneOutcome<Looked, Option<MemoryDone>>>) -> MemoryBatch {
        // A look that did not happen leaves what engines read as it was, for this reason.
        let lost = |why: HostError| MemorySyncOutcome { seq: self.next_seq(), result: Err(why) };
        let items: Vec<_> = ended
            .into_iter()
            .map(|outcome| match outcome {
                LaneOutcome::Completed { result: Looked { done, listing, sync }, .. } => {
                    SettledMemoryItem { done, listing, sync }
                }
                LaneOutcome::Aborted { meta } => {
                    let sync = meta.is_none().then(|| lost(HostError::Interrupted));
                    SettledMemoryItem { done: meta, listing: None, sync }
                }
                LaneOutcome::NotBegun { meta } => {
                    let why = || HostError::from(TaskSubmitError::WorkerStopped);
                    let sync = meta.is_none().then(|| lost(why()));
                    let done = meta.map(|done| MemoryDone { result: Err(why()), ..done });
                    SettledMemoryItem { done, listing: None, sync }
                }
            })
            .collect();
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
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::time::Duration;

    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_contracts::primitives::{MutationFailure, RevisionToken};
    use codepuppy_contracts::storage::StorageFailure;
    use codepuppy_platform::SystemClock;
    use codepuppy_settings::SettingsService;
    use codepuppy_workspace::{
        MemoryCommitError, MemoryFile, MemoryId, MemoryInput, MemoryMark, MemoryPorts, MemoryRequest, MemoryScope,
    };

    use super::*;
    use crate::composition::SettingsPortsBox;
    use crate::composition::local::SharedClock;

    /// Tells that a job is at the files, and lets it go on once told.
    type Held = (Sender<()>, Receiver<()>);

    /// A folder without memories that takes every new one. It notes which thread touched it, and can be `held`.
    #[derive(Clone, Default)]
    struct Noting {
        threads: Arc<Mutex<Vec<Option<String>>>>,
        held: Arc<Mutex<Option<Held>>>,
    }

    impl Noting {
        fn note(&self) {
            self.threads.lock().unwrap().push(std::thread::current().name().map(str::to_owned));
            let held = self.held.lock().unwrap().take();
            if let Some((entered, release)) = held {
                entered.send(()).unwrap();
                release.recv_timeout(Duration::from_secs(30)).unwrap();
            }
        }
    }

    impl MemoryPorts for Noting {
        fn files(&self) -> Result<Vec<MemoryFile>, StorageFailure> {
            self.note();
            Ok(Vec::new())
        }

        fn marks(&self) -> Result<Vec<MemoryMark>, StorageFailure> {
            self.note();
            Ok(Vec::new())
        }

        fn commit(
            &self,
            _: &str,
            _: Option<&RevisionToken>,
            _: &[u8],
        ) -> Result<(), MutationFailure<MemoryCommitError>> {
            self.note();
            Ok(())
        }

        fn remove(&self, _: &str, _: &RevisionToken) -> Result<(), MutationFailure<MemoryCommitError>> {
            self.note();
            Ok(())
        }

        fn folder(&self) -> Result<PathBuf, StorageFailure> {
            Err(StorageFailure::Other)
        }
    }

    /// A worker on `files` with what engines read in a data root of its own, which goes with it.
    struct World {
        worker: MemoryWorker,
        context: Arc<MemoryContext>,
        settings: Arc<SettingsService<SettingsPortsBox>>,
        dir: PathBuf,
    }

    impl World {
        fn new(name: &str, files: &Noting) -> Self {
            let own = crate::HostEnvironment::system(|_| None).ids.mint_request_id().unwrap();
            let dir = std::env::temp_dir().join(format!("cp-mem-worker-{name}-{}", own.as_str()));
            let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(dir.clone()).unwrap() };
            let composed = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
            let settings = Arc::new(SettingsService::new(SettingsPortsBox::new(Box::new(composed.settings))));
            settings.reload().unwrap();
            let clock = SharedClock(Arc::new(SystemClock::new()));
            let memory = Arc::new(DesktopMemory::new(Box::new(files.clone()), clock));
            let context = Arc::new(MemoryContext::new(&dir, Arc::clone(&settings), Arc::clone(&memory)));
            let mut worker = MemoryWorker::start(memory, Arc::default());
            worker.connect(Arc::clone(&context));
            Self { worker, context, settings, dir }
        }

        fn ask(&mut self, request: MemoryRequest) -> u64 {
            let seq = self.worker.number_job();
            self.worker.submit(seq, MemoryJob { purpose: WindowId::new(1), request });
            seq
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            self.worker.finish();
            codepuppy_platform::own_files::remove_folder(&self.dir).unwrap();
        }
    }

    fn new(title: &str) -> MemoryRequest {
        let (title, body) = (title.to_owned(), String::new());
        MemoryRequest::Save(MemoryInput { of: None, title, body, scope: MemoryScope::UserPrivate })
    }

    const FULL: Result<(), HostError> = Err(HostError::Busy(TaskSubmitError::QueueFull));

    #[test]
    fn the_memory_files_are_read_and_written_on_the_worker_never_by_the_caller() {
        let files = Noting::default();
        let mut world = World::new("threads", &files);
        world.worker.follow();
        assert!(matches!(world.worker.finish().listing, Some(Ok(_))), "the first look tells the list");
        let seq = world.ask(new("tea"));
        let done = world.worker.finish();
        assert!(done.jobs.len() == 1 && done.jobs[0].seq == seq && done.jobs[0].result.is_ok(), "{done:?}");
        assert_eq!((done.listing, world.worker.pending()), (None, 0), "nothing changed in this folder");

        let threads = files.threads.lock().unwrap().clone();
        assert!(!threads.is_empty());
        assert!(
            threads.iter().all(|name| name.as_deref() == Some("codepuppy-memory-worker")),
            "every read and write ran on the worker: {threads:?}"
        );
    }

    #[test]
    fn a_full_queue_does_not_swallow_a_due_context_refresh() {
        let files = Noting::default();
        let ((entered, is_in), (release, released)) = (channel(), channel());
        *files.held.lock().unwrap() = Some((entered, released));
        let mut world = World::new("full", &files);

        // Hold job #1 on the worker thread, then fill the bounded queue to capacity.
        world.ask(MemoryRequest::Open(MemoryId::shown_as("none")));
        is_in.recv_timeout(Duration::from_secs(30)).expect("worker entered first job");
        for _ in 0..QUEUE_CAPACITY {
            world.ask(MemoryRequest::Open(MemoryId::shown_as("none")));
        }
        assert!(world.context.is_due());
        world.worker.follow();
        assert!(world.context.is_due(), "queue-full refusal must not advance followed");
        let refused = world.worker.drain().context_sync.map(|sync| sync.result);
        assert_eq!(refused, Some(FULL), "full queue must be reported instead of swallowed");

        release.send(()).unwrap();
        let finished = world.worker.finish();
        assert_eq!(finished.context_sync.map(|sync| sync.result), Some(Ok(())));
        assert!(!world.context.is_due());
    }

    #[test]
    fn completed_unread_jobs_do_not_hide_a_newer_queue_full_refusal() {
        let mut world = World::new("unread", &Noting::default());
        // Fill capacity with jobs and wait until the worker finishes running all of them without draining.
        for _ in 0..QUEUE_CAPACITY {
            world.ask(MemoryRequest::Open(MemoryId::shown_as("none")));
        }
        let deadline = Instant::now() + Duration::from_secs(30);
        while world.worker.gauge().load().unread < QUEUE_CAPACITY {
            assert!(Instant::now() < deadline, "all jobs end: {:?}", world.worker.gauge().load());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!world.context.is_due(), "all jobs completed and refreshed context");

        // Settings change so a newer refresh becomes due while the unread outcomes still occupy capacity.
        let seen = world.settings.read_ui().unwrap();
        let mut next = seen.value.clone();
        next.memory.max_items = 11;
        world.settings.submit_ui(Some(&seen.value), &seen.revision, next).unwrap();
        assert!(world.context.is_due());
        world.worker.follow();
        let sync = world.worker.drain().context_sync.map(|sync| sync.result);
        assert_eq!(sync, Some(FULL), "newer QueueFull refusal must not be overwritten by older unread completions");
    }
}
