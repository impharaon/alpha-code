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
use codepuppy_workspace::{MemoryEntryId, MemoryError, MemoryProjection, MemoryScope};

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

/// [`run`], and what engines read of the memory follows it. A write they would not hear of did not
/// work for the user: a memory that was removed would still be told. A read shows what is stored.
fn run_and_carry(memory: &DesktopMemory, context: Option<&MemoryContext>, seq: u64, job: MemoryJob) -> MemoryDone {
    let mut done = run(memory, seq, job);
    let untold = context.and_then(|context| context.refresh().err());
    if let Some(failure) = untold
        && matches!(done.purpose, MemoryPurpose::Write(_))
        && done.result.is_ok()
    {
        done.result = Err(MemoryError::WriteFailed(Some(failure)).into());
    }
    done
}

/// The host's handle on the background memory worker.
pub struct MemoryWorker {
    /// Each accepted job is kept as what it becomes if the worker ends before it. Bringing the
    /// files of the engines up to date is nobody's job and ends in nothing.
    lane: SerialLane<Option<MemoryDone>, Option<MemoryDone>>,
    memory: Arc<DesktopMemory>,
    /// What engines read; `None` until the composition connects the data root's.
    context: Option<Arc<MemoryContext>>,
    /// When the worker was last asked to look for memory files other programs changed.
    looked: Option<Instant>,
    /// Refusals of jobs the lane did not accept.
    local: Vec<MemoryDone>,
    /// The number of the last job handed over.
    seq: u64,
}

impl MemoryWorker {
    /// Starts the worker on the memory that lies behind `writes`.
    pub fn start(memory: Arc<DesktopMemory>, writes: Arc<WriteGate>) -> MemoryWorker {
        let lane = SerialLane::start_behind("codepuppy-memory-worker", QUEUE_CAPACITY, Some(writes));
        MemoryWorker { lane, memory, context: None, looked: None, local: Vec::new(), seq: 0 }
    }

    pub fn service(&self) -> Arc<DesktopMemory> {
        Arc::clone(&self.memory)
    }

    /// Keeps `context` up to date from now on. Nothing is read or written here.
    pub fn connect(&mut self, context: Arc<MemoryContext>) {
        self.context = Some(context);
    }

    /// Queues a refresh of what engines read when the settings or the open projects changed, and a look
    /// at the memory files themselves every [`TICK_EVERY`]. A lane that is full or busy has jobs before
    /// it that refresh as well. Nothing is read or written here. The host asks for it whenever it takes the
    /// results, but not while a clear removes what this would write.
    pub fn follow(&mut self) {
        let Some(context) = self.context.clone() else { return };
        let due = context.take_due();
        let rested = self.lane.pending() == 0 && self.looked.is_none_or(|looked| looked.elapsed() >= TICK_EVERY);
        if !due && !rested {
            return;
        }
        self.looked = Some(Instant::now());
        let refresh = move || {
            // Every later job tries again; the window that changed a setting was told by the writer.
            if due { context.refresh() } else { context.refresh_if_edited() }.ok();
            None
        };
        self.lane.submit(None, refresh).ok();
    }

    /// Queues `job`. Never reads or writes the file itself; a full or stopped worker refuses.
    pub fn submit(&mut self, job: MemoryJob) {
        self.seq += 1;
        let (memory, context, seq) = (Arc::clone(&self.memory), self.context.clone(), self.seq);
        let interrupted = MemoryDone::interrupted(seq, job.clone());
        let run = move || Some(run_and_carry(&memory, context.as_deref(), seq, job));
        if let Err(refused) = self.lane.submit(Some(interrupted), run) {
            let (meta, reason) = (refused.meta, refused.reason);
            self.local.extend(meta.map(|done| done.not_begun(reason)));
        }
    }

    fn settled(&mut self, ended: Vec<LaneOutcome<Option<MemoryDone>, Option<MemoryDone>>>) -> Vec<MemoryDone> {
        let mut ready = std::mem::take(&mut self.local);
        ready.extend(ended.into_iter().filter_map(|outcome| match outcome {
            LaneOutcome::Completed { result, .. } => result,
            LaneOutcome::Aborted { meta: interrupted } => interrupted,
            LaneOutcome::NotBegun { meta } => meta.map(|done| done.not_begun(TaskSubmitError::WorkerStopped)),
        }));
        ready.sort_by_key(|done| done.seq);
        ready
    }

    /// Results that are ready now, in submission order. Never waits.
    pub fn drain(&mut self) -> Vec<MemoryDone> {
        let ended = self.lane.drain();
        self.settled(ended)
    }

    /// Waits for every queued job and returns all results. Off the frame path only: tests, the
    /// headless smoke run, a data clear and shutdown.
    pub fn finish(&mut self) -> Vec<MemoryDone> {
        let ended = self.lane.finish();
        self.settled(ended)
    }

    /// [`Self::finish`] for as long as `deadline` allows. For the end of the application.
    pub fn finish_until(&mut self, deadline: Instant) -> Vec<MemoryDone> {
        let ended = self.lane.finish_until(deadline);
        self.settled(ended)
    }

    /// How every job ended that is left once the worker was stopped, counted in `left`.
    pub fn end(&mut self, left: &mut LeftWork) -> Vec<MemoryDone> {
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
        self.lane.pending() + self.local.len()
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
        let read = worker.finish();
        let projection = read[0].result.clone().unwrap();
        worker.submit(MemoryJob {
            purpose: MemoryPurpose::Write(window),
            scope: MemoryScope::UserPrivate,
            request: MemoryRequest::Edit { expected: projection.revision, text: String::from("- [x] tea") },
        });
        let written = worker.finish();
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
            let done = worker.finish();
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
        assert!(worker.finish()[0].result.is_err());
        assert_eq!(
            [0, 1, 2].map(|at: usize| files.text(&scopes[at])),
            ["- [x] mine", "- [x] changed by hand", "- [x] of two"]
        );
    }
}
