//! Background host writes (R5). A press that writes a file (an approval decision with its policy
//! rule and journal, a custom endpoint document, an automation ledger change) or reads a preview
//! file hands a job to one serial worker thread and returns at once; the host takes the result when
//! a window polls. Every result carries the window and the identity fence it was asked under, so the
//! host can tell whose result it is and whether the identity changed meanwhile.
//!
//! Jobs run in submission order. The host never mutates a domain the worker owns from the UI thread
//! without finishing the worker first, so nothing it does can overtake a queued job.

use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::thread::JoinHandle;

use codepuppy_contracts::entities::WindowId;
use codepuppy_contracts::primitives::EpochFence;

/// Jobs that can wait for the worker at once. A full queue runs the job where it was submitted:
/// a user decision is slowed down under overload, never dropped.
pub const QUEUE_CAPACITY: usize = 64;

/// Who asked for a job and under which identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobTag {
    /// The window whose press queued the job; `None` for host-level work.
    pub window: Option<WindowId>,
    /// The account epoch and engine generation the job was asked under.
    pub fence: EpochFence,
}

/// A finished job and who it is for.
#[derive(Debug)]
pub struct Done<T> {
    pub tag: JobTag,
    pub outcome: T,
}

type Work<T> = Box<dyn FnOnce() -> T + Send>;

enum Mode<T> {
    Thread(SyncSender<(JobTag, Work<T>)>),
    /// No thread could be started: jobs run when they are submitted.
    Inline,
    /// Shutting down.
    Stopped,
}

/// The host's handle on the serial background worker.
pub struct HostWorker<T: Send + 'static> {
    mode: Mode<T>,
    thread: Option<JoinHandle<()>>,
    done: Receiver<Done<T>>,
    /// Results of jobs that ran where they were submitted.
    local: Vec<Done<T>>,
    in_flight: usize,
}

impl<T: Send + 'static> HostWorker<T> {
    pub fn start(name: &str) -> HostWorker<T> {
        let (jobs, inbox) = mpsc::sync_channel::<(JobTag, Work<T>)>(QUEUE_CAPACITY);
        let (results, done) = mpsc::channel::<Done<T>>();
        let spawned = std::thread::Builder::new().name(name.to_owned()).spawn(move || {
            for (tag, work) in inbox {
                if results.send(Done { tag, outcome: work() }).is_err() {
                    break;
                }
            }
        });
        let (mode, thread) = match spawned {
            Ok(handle) => (Mode::Thread(jobs), Some(handle)),
            Err(_) => (Mode::Inline, None),
        };
        HostWorker { mode, thread, done, local: Vec::new(), in_flight: 0 }
    }

    /// Queues `work` for `tag`. Never waits for the work itself unless the queue is full.
    pub fn submit(&mut self, tag: JobTag, work: impl FnOnce() -> T + Send + 'static) {
        let work: Work<T> = Box::new(work);
        match &self.mode {
            Mode::Thread(jobs) => match jobs.try_send((tag, work)) {
                Ok(()) => self.in_flight += 1,
                Err(TrySendError::Full((tag, work)) | TrySendError::Disconnected((tag, work))) => {
                    // Everything queued before it lands first, so the order still holds.
                    let earlier = self.finish();
                    self.local.extend(earlier);
                    self.local.push(Done { tag, outcome: work() });
                }
            },
            Mode::Inline | Mode::Stopped => self.local.push(Done { tag, outcome: work() }),
        }
    }

    /// Results ready now, in submission order. Never waits.
    pub fn drain(&mut self) -> Vec<Done<T>> {
        let mut ready = std::mem::take(&mut self.local);
        while let Ok(done) = self.done.try_recv() {
            self.in_flight = self.in_flight.saturating_sub(1);
            ready.push(done);
        }
        ready
    }

    /// Waits for every queued job and returns all results. Off the press path only: tests,
    /// programmatic calls, a data clear and shutdown.
    pub fn finish(&mut self) -> Vec<Done<T>> {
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

impl<T: Send + 'static> Drop for HostWorker<T> {
    /// Queued jobs still run: closing the queue lets the worker finish them first.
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
    use std::sync::{Arc, Barrier};

    use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration};

    use super::*;

    fn tag() -> JobTag {
        JobTag {
            window: None,
            fence: EpochFence {
                account_epoch: AccountEpoch::new(1),
                engine_generation: EngineGeneration::new(1),
                workspace_id: None,
            },
        }
    }

    #[test]
    fn a_submitted_job_does_not_run_on_the_submitting_thread_and_results_keep_their_order() {
        let mut worker: HostWorker<(usize, std::thread::ThreadId)> = HostWorker::start("test-host-worker");
        let gate = Arc::new(Barrier::new(2));
        let held = Arc::clone(&gate);
        // The first job waits for the submitter: if submit ran it inline, this test would hang.
        worker.submit(tag(), move || {
            held.wait();
            (0, std::thread::current().id())
        });
        worker.submit(tag(), || (1, std::thread::current().id()));
        assert_eq!(worker.pending(), 2, "both jobs are queued, neither has finished");
        gate.wait();
        let done = worker.finish();
        let order: Vec<usize> = done.iter().map(|done| done.outcome.0).collect();
        assert_eq!(order, [0, 1]);
        assert!(done.iter().all(|done| done.outcome.1 != std::thread::current().id()), "the worker ran them");
        assert_eq!(worker.pending(), 0);
    }
}
