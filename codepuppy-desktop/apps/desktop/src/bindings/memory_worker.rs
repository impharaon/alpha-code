//! Background memory reads and writes. A window's memory read, edit or candidate decision is
//! queued on a bounded channel and run by one worker thread against the memory domain, so reading
//! and writing the memory file never runs inside a frame or an input handler. Results come back,
//! in submission order, on a second channel the host drains when a window polls; each names the
//! window that asked, the scope and the revision the result is at.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::thread::JoinHandle;

use codepuppy_contracts::entities::WindowId;
use codepuppy_contracts::primitives::RevisionToken;
use codepuppy_workspace::{MemoryEntryId, MemoryError, MemoryProjection, MemoryScope};

use crate::bindings::workspace::DesktopMemory;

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
    pub scope: MemoryScope,
    /// The text an edit wrote, so the window can tell whether it typed more meanwhile.
    pub saved_text: Option<String>,
    /// The projection after the job, at the revision it names.
    pub result: Result<MemoryProjection, MemoryError>,
}

impl MemoryDone {
    fn refused(job: MemoryJob) -> MemoryDone {
        let error = match job.request {
            MemoryRequest::Read => MemoryError::ReadFailed,
            MemoryRequest::Edit { .. } | MemoryRequest::Confirm { .. } | MemoryRequest::Dismiss { .. } => {
                MemoryError::WriteFailed
            }
        };
        let saved_text = match job.request {
            MemoryRequest::Edit { text, .. } => Some(text),
            _ => None,
        };
        MemoryDone { purpose: job.purpose, scope: job.scope, saved_text, result: Err(error) }
    }
}

fn run(memory: &DesktopMemory, job: MemoryJob) -> MemoryDone {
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
    MemoryDone { purpose, scope, saved_text, result }
}

enum Mode {
    /// The worker thread owns the jobs.
    Thread(SyncSender<MemoryJob>),
    /// No thread could be started: jobs run when they are submitted.
    Inline(Arc<DesktopMemory>),
    /// Shutting down: no further jobs.
    Stopped,
}

/// The host's handle on the background memory worker.
pub struct MemoryWorker {
    mode: Mode,
    thread: Option<JoinHandle<()>>,
    done: Receiver<MemoryDone>,
    /// Inline results, and refusals of jobs that never reached the worker.
    local: Vec<MemoryDone>,
    /// Jobs handed to the worker whose result has not been drained.
    in_flight: usize,
}

impl MemoryWorker {
    pub fn start(memory: Arc<DesktopMemory>) -> MemoryWorker {
        let (jobs, inbox) = mpsc::sync_channel::<MemoryJob>(QUEUE_CAPACITY);
        let (results, done) = mpsc::channel::<MemoryDone>();
        let worker = Arc::clone(&memory);
        let spawned = std::thread::Builder::new().name(String::from("codepuppy-memory-worker")).spawn(move || {
            for job in inbox {
                if results.send(run(&worker, job)).is_err() {
                    break;
                }
            }
        });
        let (mode, thread) = match spawned {
            Ok(handle) => (Mode::Thread(jobs), Some(handle)),
            Err(_) => (Mode::Inline(memory), None),
        };
        MemoryWorker { mode, thread, done, local: Vec::new(), in_flight: 0 }
    }

    /// Queues `job`. Never reads or writes the file itself; a full or stopped worker refuses.
    pub fn submit(&mut self, job: MemoryJob) {
        match &mut self.mode {
            Mode::Thread(jobs) => match jobs.try_send(job) {
                Ok(()) => self.in_flight += 1,
                Err(TrySendError::Full(job) | TrySendError::Disconnected(job)) => {
                    self.local.push(MemoryDone::refused(job));
                }
            },
            Mode::Inline(memory) => self.local.push(run(memory, job)),
            Mode::Stopped => self.local.push(MemoryDone::refused(job)),
        }
    }

    /// Results that are ready now, in submission order. Never waits.
    pub fn drain(&mut self) -> Vec<MemoryDone> {
        let mut ready = std::mem::take(&mut self.local);
        while let Ok(done) = self.done.try_recv() {
            self.in_flight = self.in_flight.saturating_sub(1);
            ready.push(done);
        }
        ready
    }

    /// Waits for every queued job and returns all results. Off the frame path only: tests, the
    /// headless smoke run, a data clear and shutdown.
    pub fn finish(&mut self) -> Vec<MemoryDone> {
        let mut ready = self.drain();
        while self.in_flight > 0 {
            match self.done.recv() {
                Ok(done) => {
                    self.in_flight -= 1;
                    ready.push(done);
                }
                // The worker stopped; nothing more will come.
                Err(_) => self.in_flight = 0,
            }
        }
        ready
    }

    /// Jobs queued and not yet drained.
    pub fn pending(&self) -> usize {
        self.in_flight + self.local.len()
    }
}

impl Drop for MemoryWorker {
    /// Queued writes still land: closing the queue lets the worker finish them first.
    fn drop(&mut self) {
        self.mode = Mode::Stopped;
        if let Some(thread) = self.thread.take() {
            // A worker that panicked has nothing left to finish.
            thread.join().ok();
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::Mutex;

    use codepuppy_contracts::primitives::MutationFailure;
    use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};
    use codepuppy_platform::SystemClock;
    use codepuppy_workspace::{MemoryCommitError, MemoryPorts};

    use super::*;
    use crate::bindings::workspace::{MemoryPortsBox, SharedClock};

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
        let mut worker = MemoryWorker::start(Arc::new(memory));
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
}
