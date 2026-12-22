//! Bounded, supervised background lanes (ADR-059, design §4.9 RT-13/14).
//!
//! A lane is one worker thread behind a bounded queue. Work handed to it runs in submission order
//! and its results come back, in the same order, when the host drains the lane. Submitting never
//! waits and never runs the work on the submitting thread: a full queue or a lane without a worker
//! returns a [`TaskSubmitError`] at once, so the caller can keep the user's input and say why it was
//! not accepted. Only off-frame callers (programmatic calls, tests and shutdown) wait for a lane.

use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};
use std::thread::JoinHandle;

/// Work items one lane holds at once before it refuses more.
pub const DEFAULT_CAPACITY: usize = 64;

/// Why a lane did not accept work. Nothing ran and nothing was queued.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TaskSubmitError {
    /// The lane already holds as much work as it accepts; the caller keeps its input.
    #[error("the background queue is full; nothing was accepted")]
    QueueFull,
    /// The lane has no worker: it never started, stopped or its worker ended.
    #[error("the background worker is not running; nothing was accepted")]
    WorkerStopped,
}

type Work<T> = Box<dyn FnOnce() -> T + Send>;

/// One serial background lane: a bounded queue in front of one worker thread.
pub struct SerialLane<T: Send + 'static> {
    /// `None` once the lane has no worker to hand work to.
    jobs: Option<SyncSender<Work<T>>>,
    thread: Option<JoinHandle<()>>,
    done: Receiver<T>,
    /// Work accepted whose result has not been drained.
    in_flight: usize,
}

impl<T: Send + 'static> SerialLane<T> {
    /// Starts the lane's worker. A worker that cannot be started leaves a lane that refuses every
    /// submission with [`TaskSubmitError::WorkerStopped`]; it never falls back to running work on
    /// the caller's thread.
    pub fn start(name: &str, capacity: usize) -> SerialLane<T> {
        let (jobs, inbox) = mpsc::sync_channel::<Work<T>>(capacity);
        let (results, done) = mpsc::channel::<T>();
        let spawned = std::thread::Builder::new().name(name.to_owned()).spawn(move || {
            for work in inbox {
                if results.send(work()).is_err() {
                    break;
                }
            }
        });
        match spawned {
            Ok(handle) => SerialLane { jobs: Some(jobs), thread: Some(handle), done, in_flight: 0 },
            Err(_) => SerialLane { jobs: None, thread: None, done, in_flight: 0 },
        }
    }

    /// Hands `work` to the worker. Returns at once: the work is either queued or refused, and a
    /// refused work item is dropped without running.
    pub fn submit(&mut self, work: impl FnOnce() -> T + Send + 'static) -> Result<(), TaskSubmitError> {
        let jobs = self.jobs.as_ref().ok_or(TaskSubmitError::WorkerStopped)?;
        match jobs.try_send(Box::new(work)) {
            Ok(()) => {
                self.in_flight += 1;
                Ok(())
            }
            Err(TrySendError::Full(_)) => Err(TaskSubmitError::QueueFull),
            Err(TrySendError::Disconnected(_)) => {
                self.jobs = None;
                Err(TaskSubmitError::WorkerStopped)
            }
        }
    }

    /// Results ready now, in submission order. Never waits.
    pub fn drain(&mut self) -> Vec<T> {
        let mut ready = Vec::new();
        loop {
            match self.done.try_recv() {
                Ok(done) => {
                    self.in_flight = self.in_flight.saturating_sub(1);
                    ready.push(done);
                }
                Err(TryRecvError::Empty) => break,
                // The worker ended: nothing more will come and nothing more is accepted.
                Err(TryRecvError::Disconnected) => {
                    self.in_flight = 0;
                    self.jobs = None;
                    break;
                }
            }
        }
        ready
    }

    /// Waits for every accepted work item and returns all results. Off the frame and input path
    /// only: programmatic calls, tests, a data clear and shutdown.
    pub fn finish(&mut self) -> Vec<T> {
        let mut ready = self.drain();
        while self.in_flight > 0 {
            match self.done.recv() {
                Ok(done) => {
                    self.in_flight -= 1;
                    ready.push(done);
                }
                // The worker ended; nothing more will come.
                Err(_) => {
                    self.in_flight = 0;
                    self.jobs = None;
                }
            }
        }
        ready
    }

    /// Work accepted and not yet drained.
    pub fn pending(&self) -> usize {
        self.in_flight
    }

    /// Whether the lane still accepts work.
    pub fn is_running(&self) -> bool {
        self.jobs.is_some()
    }

    /// Stops accepting work and waits for the worker to finish what it accepted. The results stay
    /// drainable.
    pub fn stop(&mut self) {
        self.jobs = None;
        if let Some(thread) = self.thread.take() {
            // A worker that ended abnormally has nothing left to finish.
            thread.join().ok();
        }
    }
}

impl<T: Send + 'static> Drop for SerialLane<T> {
    /// Accepted work still runs: closing the queue lets the worker finish it first.
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread::ThreadId;

    use super::*;

    /// A gate the first work item waits on, so the worker stays busy while the queue fills.
    fn gate() -> (mpsc::Sender<()>, Arc<std::sync::Mutex<mpsc::Receiver<()>>>) {
        let (open, wait) = mpsc::channel::<()>();
        (open, Arc::new(std::sync::Mutex::new(wait)))
    }

    #[test]
    fn work_runs_off_the_submitting_thread_and_results_keep_their_order() {
        let mut lane: SerialLane<(usize, ThreadId)> = SerialLane::start("test-lane-order", 4);
        let (open, wait) = gate();
        // The first item waits for the submitter: if submit ran it inline, this test would hang.
        lane.submit(move || {
            wait.lock().unwrap().recv().ok();
            (0, std::thread::current().id())
        })
        .unwrap();
        lane.submit(|| (1, std::thread::current().id())).unwrap();
        assert_eq!(lane.pending(), 2, "both are queued and neither has finished");
        open.send(()).unwrap();
        let done = lane.finish();
        assert_eq!(done.iter().map(|done| done.0).collect::<Vec<_>>(), [0, 1]);
        assert!(done.iter().all(|done| done.1 != std::thread::current().id()), "the worker ran them");
        assert_eq!(lane.pending(), 0);
    }

    #[test]
    fn a_full_queue_refuses_at_once_and_never_runs_the_refused_work_inline() {
        // One item runs and waits, one item fills the single queue slot: the third has no room.
        let mut lane: SerialLane<usize> = SerialLane::start("test-lane-full", 1);
        let (open, wait) = gate();
        let (started_tx, started_rx) = mpsc::channel::<()>();
        lane.submit(move || {
            started_tx.send(()).ok();
            wait.lock().unwrap().recv().ok();
            0
        })
        .unwrap();
        // The worker took the first item, so the queue slot is free for exactly one more.
        started_rx.recv().unwrap();
        lane.submit(|| 1).unwrap();
        let ran = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&ran);
        let submitter = std::thread::current().id();
        let refused = lane.submit(move || {
            flag.store(true, Ordering::SeqCst);
            assert_ne!(std::thread::current().id(), submitter, "refused work never runs on the submitter");
            2
        });
        assert_eq!(refused, Err(TaskSubmitError::QueueFull));
        assert!(!ran.load(Ordering::SeqCst), "the refused work did not run on the submitting thread");
        assert_eq!(lane.pending(), 2, "only accepted work counts");
        open.send(()).unwrap();
        assert_eq!(lane.finish(), [0, 1], "accepted work lands in order; the refused item never does");
        assert!(!ran.load(Ordering::SeqCst), "the refused work never ran at all");
        // With room again the lane accepts work.
        lane.submit(|| 3).unwrap();
        assert_eq!(lane.finish(), [3]);
    }

    #[test]
    fn a_stopped_lane_refuses_by_name_and_keeps_what_it_accepted_drainable() {
        let mut lane: SerialLane<&'static str> = SerialLane::start("test-lane-stop", 4);
        lane.submit(|| "before").unwrap();
        lane.stop();
        assert!(!lane.is_running());
        assert_eq!(lane.submit(|| "after"), Err(TaskSubmitError::WorkerStopped));
        assert_eq!(lane.finish(), ["before"], "work accepted before the stop still lands");
        assert_eq!(lane.pending(), 0);
    }

    #[test]
    fn draining_never_waits_for_running_work() {
        let mut lane: SerialLane<u8> = SerialLane::start("test-lane-drain", 2);
        let (open, wait) = gate();
        lane.submit(move || {
            wait.lock().unwrap().recv().ok();
            7
        })
        .unwrap();
        assert!(lane.drain().is_empty(), "nothing finished yet and drain did not wait");
        assert_eq!(lane.pending(), 1);
        open.send(()).unwrap();
        assert_eq!(lane.finish(), [7]);
    }
}
