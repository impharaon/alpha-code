//! Bounded, supervised background lanes (ADR-059, design §4.9 RT-13/14).
//!
//! A lane is one worker thread behind a bounded queue. Work handed to it runs in submission order
//! and its results come back, in the same order, when the host drains the lane. Submitting never
//! waits and never runs the work on the submitting thread: a full queue or a lane without a worker
//! returns a [`TaskSubmitError`] at once, so the caller can keep the user's input and say why it was
//! not accepted. Only off-frame callers (programmatic calls, tests and shutdown) wait for a lane.
//!
//! The lane keeps the metadata of everything it accepted on the submitting side, so every accepted
//! item ends in exactly one [`LaneOutcome`], in submission order: its result, or
//! [`LaneOutcome::Aborted`] when the worker ended first. [`SerialLane::pending`] counts the items
//! that have not ended yet.

use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TryRecvError, TrySendError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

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

/// How one accepted work item ended. `meta` is what the submitter handed over with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LaneOutcome<T, M> {
    /// The work ran to its end.
    Completed { meta: M, result: T },
    /// The worker ended before the work did: it may have run in part, or not at all, and no result
    /// will ever come. Whoever submitted it reads the facts back instead of assuming either.
    Aborted { meta: M },
}

type Work<T> = Box<dyn FnOnce() -> T + Send>;

/// One serial background lane: a bounded queue in front of one worker thread. `T` is what the work
/// returns, `M` what the submitter needs to settle an item however it ends.
pub struct SerialLane<T: Send + 'static, M> {
    /// `None` once the lane has no worker to hand work to.
    jobs: Option<SyncSender<Work<T>>>,
    thread: Option<JoinHandle<()>>,
    done: Receiver<T>,
    /// The metadata of every accepted item that has not ended yet, oldest first.
    accepted: VecDeque<M>,
    capacity: usize,
}

impl<T: Send + 'static, M> SerialLane<T, M> {
    /// Starts the lane's worker. A worker that cannot be started leaves a lane that refuses every
    /// submission with [`TaskSubmitError::WorkerStopped`]; it never falls back to running work on
    /// the caller's thread.
    pub fn start(name: &str, capacity: usize) -> SerialLane<T, M> {
        let (jobs, inbox) = mpsc::sync_channel::<Work<T>>(capacity);
        let (results, done) = mpsc::channel::<T>();
        let spawned = std::thread::Builder::new().name(name.to_owned()).spawn(move || {
            for work in inbox {
                if results.send(work()).is_err() {
                    break;
                }
            }
        });
        let (jobs, thread) = match spawned {
            Ok(handle) => (Some(jobs), Some(handle)),
            Err(_) => (None, None),
        };
        SerialLane { jobs, thread, done, accepted: VecDeque::new(), capacity }
    }

    /// Hands `work` to the worker and keeps `meta` until the work ends. Returns at once: the work is
    /// either queued or refused, and a refused work item is dropped without running.
    pub fn submit(&mut self, meta: M, work: impl FnOnce() -> T + Send + 'static) -> Result<(), TaskSubmitError> {
        let jobs = self.jobs.as_ref().ok_or(TaskSubmitError::WorkerStopped)?;
        match jobs.try_send(Box::new(work)) {
            Ok(()) => {
                self.accepted.push_back(meta);
                Ok(())
            }
            Err(TrySendError::Full(_)) => Err(TaskSubmitError::QueueFull),
            Err(TrySendError::Disconnected(_)) => {
                self.jobs = None;
                Err(TaskSubmitError::WorkerStopped)
            }
        }
    }

    /// Whether the next submission is certain to be accepted, for a caller that changes something
    /// before it has the work to hand over. Only this side submits, so nobody takes the room.
    pub fn has_room(&self) -> Result<(), TaskSubmitError> {
        if self.jobs.is_none() {
            return Err(TaskSubmitError::WorkerStopped);
        }
        if self.accepted.len() < self.capacity { Ok(()) } else { Err(TaskSubmitError::QueueFull) }
    }

    /// The items that have ended by now, in submission order. Never waits.
    pub fn drain(&mut self) -> Vec<LaneOutcome<T, M>> {
        let mut ended = Vec::new();
        loop {
            match self.done.try_recv() {
                Ok(result) => self.complete(result, &mut ended),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.abort_rest(&mut ended);
                    break;
                }
            }
        }
        ended
    }

    /// Waits for every accepted work item and returns how each ended. Off the frame and input path
    /// only: programmatic calls, tests, a data clear and shutdown.
    pub fn finish(&mut self) -> Vec<LaneOutcome<T, M>> {
        let mut ended = Vec::new();
        while !self.accepted.is_empty() {
            match self.done.recv() {
                Ok(result) => self.complete(result, &mut ended),
                Err(_) => self.abort_rest(&mut ended),
            }
        }
        ended
    }

    /// Waits at most `within` for the accepted work and returns how what ended did. The rest stays
    /// accepted. For the end of the application.
    pub fn finish_within(&mut self, within: Duration) -> Vec<LaneOutcome<T, M>> {
        let deadline = Instant::now() + within;
        let mut ended = Vec::new();
        while !self.accepted.is_empty() {
            match self.done.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(result) => self.complete(result, &mut ended),
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => self.abort_rest(&mut ended),
            }
        }
        ended
    }

    /// The worker runs one item at a time in submission order, so a result is the oldest item's.
    fn complete(&mut self, result: T, ended: &mut Vec<LaneOutcome<T, M>>) {
        if let Some(meta) = self.accepted.pop_front() {
            ended.push(LaneOutcome::Completed { meta, result });
        }
    }

    /// The worker ended: nothing more will come and nothing more is accepted. Everything it had
    /// accepted and not finished ends here, by name.
    fn abort_rest(&mut self, ended: &mut Vec<LaneOutcome<T, M>>) {
        self.jobs = None;
        ended.extend(self.accepted.drain(..).map(|meta| LaneOutcome::Aborted { meta }));
    }

    /// Work accepted whose end has not been drained.
    pub fn pending(&self) -> usize {
        self.accepted.len()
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

impl<T: Send + 'static, M> Drop for SerialLane<T, M> {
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

    fn completed<T, M>(meta: M, result: T) -> LaneOutcome<T, M> {
        LaneOutcome::Completed { meta, result }
    }

    #[test]
    fn work_runs_off_the_submitting_thread_and_results_keep_their_order() {
        let mut lane: SerialLane<ThreadId, usize> = SerialLane::start("test-lane-order", 4);
        let (open, wait) = gate();
        // The first item waits for the submitter: if submit ran it inline, this test would hang.
        lane.submit(0, move || {
            wait.lock().unwrap().recv().ok();
            std::thread::current().id()
        })
        .unwrap();
        lane.submit(1, || std::thread::current().id()).unwrap();
        assert_eq!(lane.pending(), 2, "both are queued and neither has finished");
        open.send(()).unwrap();
        let done = lane.finish();
        let [LaneOutcome::Completed { meta: 0, result: first }, LaneOutcome::Completed { meta: 1, result: second }] =
            done.as_slice()
        else {
            panic!("both end in submission order: {done:?}");
        };
        assert_eq!(first, second, "one worker ran them");
        assert_ne!(*first, std::thread::current().id(), "off the submitting thread");
        assert_eq!(lane.pending(), 0);
    }

    #[test]
    fn a_full_queue_refuses_at_once_and_never_runs_the_refused_work_inline() {
        // One item runs and waits, one item fills the single queue slot: the third has no room.
        let mut lane: SerialLane<usize, &'static str> = SerialLane::start("test-lane-full", 1);
        let (open, wait) = gate();
        let (started_tx, started_rx) = mpsc::channel::<()>();
        lane.submit("runs", move || {
            started_tx.send(()).ok();
            wait.lock().unwrap().recv().ok();
            0
        })
        .unwrap();
        // The worker took the first item, so the queue slot is free for exactly one more.
        started_rx.recv().unwrap();
        lane.submit("waits", || 1).unwrap();
        let ran = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&ran);
        let submitter = std::thread::current().id();
        let refused = lane.submit("refused", move || {
            flag.store(true, Ordering::SeqCst);
            assert_ne!(std::thread::current().id(), submitter, "refused work never runs on the submitter");
            2
        });
        assert_eq!(refused, Err(TaskSubmitError::QueueFull));
        assert!(!ran.load(Ordering::SeqCst), "the refused work did not run on the submitting thread");
        assert_eq!(lane.pending(), 2, "only accepted work counts");
        open.send(()).unwrap();
        assert_eq!(
            lane.finish(),
            [completed("runs", 0), completed("waits", 1)],
            "accepted work lands in order; the refused item never does"
        );
        assert!(!ran.load(Ordering::SeqCst), "the refused work never ran at all");
        // With room again the lane accepts work.
        lane.submit("later", || 3).unwrap();
        assert_eq!(lane.finish(), [completed("later", 3)]);
    }

    #[test]
    fn a_stopped_lane_refuses_by_name_and_keeps_what_it_accepted_drainable() {
        let mut lane: SerialLane<&'static str, u8> = SerialLane::start("test-lane-stop", 4);
        lane.submit(1, || "before").unwrap();
        lane.stop();
        assert!(!lane.is_running());
        assert_eq!(lane.submit(2, || "after"), Err(TaskSubmitError::WorkerStopped));
        assert_eq!(lane.finish(), [completed(1, "before")], "work accepted before the stop still lands");
        assert_eq!(lane.pending(), 0);
    }

    #[test]
    fn draining_never_waits_for_running_work() {
        let mut lane: SerialLane<u8, ()> = SerialLane::start("test-lane-drain", 2);
        let (open, wait) = gate();
        lane.submit((), move || {
            wait.lock().unwrap().recv().ok();
            7
        })
        .unwrap();
        assert!(lane.drain().is_empty(), "nothing finished yet and drain did not wait");
        assert_eq!(lane.pending(), 1);
        open.send(()).unwrap();
        assert_eq!(lane.finish(), [completed((), 7)]);
    }
    #[test]
    fn work_a_dying_worker_leaves_behind_ends_by_name_in_submission_order() {
        let mut lane: SerialLane<u8, &'static str> = SerialLane::start("test-lane-abort", 4);
        lane.submit("done", || 1).unwrap();
        let (open, wait) = gate();
        lane.submit("running", move || {
            wait.lock().unwrap().recv().ok();
            panic!("the worker ends inside this item")
        })
        .unwrap();
        lane.submit("queued", || 2).unwrap();
        assert_eq!(lane.pending(), 3);
        open.send(()).unwrap();
        // Neither the item that ended the worker nor the one behind it is lost without a word.
        let aborted = [LaneOutcome::Aborted { meta: "running" }, LaneOutcome::Aborted { meta: "queued" }];
        let ended = lane.finish();
        assert_eq!(ended[0], completed("done", 1));
        assert_eq!(ended[1..], aborted);
        assert_eq!((lane.pending(), lane.is_running()), (0, false));
        assert_eq!(lane.submit("late", || 3), Err(TaskSubmitError::WorkerStopped));
        assert!(lane.drain().is_empty(), "each item ends once");
    }

    #[test]
    fn draining_after_the_worker_died_ends_what_it_left_without_waiting() {
        let mut lane: SerialLane<u8, u8> = SerialLane::start("test-lane-abort-drain", 4);
        lane.submit(0, || panic!("the worker ends inside this item")).unwrap();
        // The queue may already be closed; an item it took is ended like the first.
        let queued = lane.submit(1, || 1).is_ok();
        if let Some(thread) = lane.thread.take() {
            assert!(thread.join().is_err(), "the worker ended in the item's panic");
        }
        let mut expected = vec![LaneOutcome::Aborted { meta: 0 }];
        expected.extend(queued.then_some(LaneOutcome::Aborted { meta: 1 }));
        assert_eq!(lane.drain(), expected);
        assert_eq!((lane.pending(), lane.is_running()), (0, false));
    }
}
