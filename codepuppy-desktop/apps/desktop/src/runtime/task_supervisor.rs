//! Bounded, supervised background lanes (ADR-059, design §4.9 RT-13/14).
//!
//! A lane is one worker thread behind a bounded queue. Work handed to it runs in submission order
//! and its results come back, in the same order, when the host drains the lane. Submitting never
//! waits and never runs the work on the submitting thread: a full lane or one without a worker hands
//! the work back at once ([`Refused`]), so the caller can keep the user's input and say why it was not
//! accepted. Only off-frame callers (programmatic calls, tests and shutdown) wait for a lane.
//!
//! The lane keeps the metadata of everything it accepted on the submitting side, so every accepted
//! item ends in exactly one [`LaneOutcome`], in submission order: its result, or
//! [`LaneOutcome::Aborted`] when the worker ended first. An item takes one of the lane's places from
//! the moment it is accepted until its end is taken back, whether it waits, runs or has ended by then:
//! a host that takes nothing back is refused more, and what it left unread never grows without limit.
//! [`LaneGauge`] says where the places are.
//!
//! Nothing at the end of the application waits without a limit. [`SerialLane::finish_until`] and
//! [`SerialLane::stop_until`] take the moment the caller has to be done; what is not confirmed by
//! then is reported as that, and a worker that does not return is left behind instead of waited for.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Work items one lane holds at once before it refuses more: those that wait, the one that runs and
/// those whose end nobody took back.
pub const DEFAULT_CAPACITY: usize = 64;

/// How long a lane nobody stopped is given to finish what it accepted when it is dropped.
pub const DROP_GRACE: Duration = Duration::from_secs(1);

/// Why a lane did not accept work. Nothing ran and nothing was queued.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TaskSubmitError {
    /// The lane already holds as much work as it accepts; the caller keeps its input.
    #[error("the background queue is full; nothing was accepted")]
    QueueFull,
    /// The lane has no worker: it never started, stopped or its worker ended.
    #[error("the background worker is not running; nothing was accepted")]
    WorkerStopped,
    /// The account or the data root the work was for is gone.
    #[error("what the work was for is over; nothing was accepted")]
    Superseded,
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

/// What ended while a lane was given a limited time, and how much of its work is not confirmed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrainOutcome<O> {
    pub ended: Vec<O>,
    /// Accepted work whose end is not known. It may still land, or never.
    pub unconfirmed: usize,
}

/// What a lane runs.
pub type LaneWork<T> = Box<dyn FnOnce() -> T + Send>;

/// Work a lane did not accept, handed back as it came: nothing ran and nothing was queued.
pub struct Refused<T, M> {
    pub meta: M,
    pub work: LaneWork<T>,
    pub reason: TaskSubmitError,
}

impl<T, M> std::fmt::Debug for Refused<T, M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Refused").field("reason", &self.reason).finish_non_exhaustive()
    }
}

/// Where the places of a lane are at one moment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LaneLoad {
    pub waiting: usize,
    /// One at most: a lane has one worker.
    pub running: usize,
    /// Ended, and not taken back yet.
    pub unread: usize,
    pub capacity: usize,
}

impl LaneLoad {
    /// Everything the lane accepted and nobody took back.
    pub const fn held(&self) -> usize {
        self.waiting + self.running + self.unread
    }
}

/// Counts where the work of one lane is, readable on any thread without the lane.
#[derive(Debug, Default)]
pub struct LaneGauge {
    capacity: usize,
    accepted: AtomicUsize,
    /// Two for each item that ended, and one for the item that runs.
    steps: AtomicUsize,
    taken: AtomicUsize,
}

impl LaneGauge {
    pub fn load(&self) -> LaneLoad {
        // What is counted later was accepted, begun and ended before, so it is read last.
        let taken = self.taken.load(Ordering::SeqCst);
        let steps = self.steps.load(Ordering::SeqCst);
        let held = self.accepted.load(Ordering::SeqCst).saturating_sub(taken);
        // A worker that died left its item running for good; once that was taken back none is held.
        let unread = (steps / 2).saturating_sub(taken).min(held);
        let running = (steps % 2).min(held - unread);
        LaneLoad { waiting: held - unread - running, running, unread, capacity: self.capacity }
    }
}

/// One serial background lane: a bounded queue in front of one worker thread. `T` is what the work
/// returns, `M` what the submitter needs to settle an item however it ends.
pub struct SerialLane<T: Send + 'static, M> {
    /// `None` once the lane has no worker to hand work to. It never holds more than the capacity.
    jobs: Option<Sender<LaneWork<T>>>,
    /// `None` once the worker was seen to end, or was left behind.
    thread: Option<JoinHandle<()>>,
    done: Receiver<T>,
    /// Never carries anything: it disconnects when the worker ends, however that happens.
    ended: Receiver<()>,
    /// The metadata of every accepted item whose end was not taken back yet, oldest first.
    accepted: VecDeque<M>,
    gauge: Arc<LaneGauge>,
    /// The places [`Self::submit`] leaves for [`Self::submit_kept`].
    kept: usize,
}

impl<T: Send + 'static, M> SerialLane<T, M> {
    /// Starts the lane's worker. A worker that cannot be started leaves a lane that refuses every
    /// submission with [`TaskSubmitError::WorkerStopped`]; it never falls back to running work on
    /// the caller's thread.
    pub fn start(name: &str, capacity: usize) -> SerialLane<T, M> {
        let (jobs, inbox) = mpsc::channel::<LaneWork<T>>();
        // The worker never waits for whoever takes the results: the places of the lane bound both.
        let (results, done) = mpsc::channel::<T>();
        let (alive, ended) = mpsc::channel::<()>();
        let gauge = Arc::new(LaneGauge { capacity, ..LaneGauge::default() });
        let counts = Arc::clone(&gauge);
        let spawned = std::thread::Builder::new().name(name.to_owned()).spawn(move || {
            let _alive = alive;
            for work in inbox {
                counts.steps.fetch_add(1, Ordering::SeqCst);
                let result = work();
                counts.steps.fetch_add(1, Ordering::SeqCst);
                if results.send(result).is_err() {
                    break;
                }
            }
        });
        let (jobs, thread) = match spawned {
            Ok(handle) => (Some(jobs), Some(handle)),
            Err(_) => (None, None),
        };
        SerialLane { jobs, thread, done, ended, accepted: VecDeque::new(), gauge, kept: 0 }
    }

    /// The same lane with `kept` of its places set aside for [`Self::submit_kept`].
    pub const fn keeping(mut self, kept: usize) -> Self {
        self.kept = kept;
        self
    }

    /// Hands `work` to the worker and keeps `meta` until its end is taken back. Returns at once: the
    /// work is either queued, or refused and handed back without having run.
    pub fn submit(&mut self, meta: M, work: impl FnOnce() -> T + Send + 'static) -> Result<(), Box<Refused<T, M>>> {
        self.submit_if(self.has_room(), meta, Box::new(work))
    }

    /// [`Self::submit`] for work that must get through while the lane is full of other work: it also
    /// takes the places kept for it.
    pub fn submit_kept(
        &mut self,
        meta: M,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Result<(), Box<Refused<T, M>>> {
        self.submit_if(self.has_kept_room(), meta, Box::new(work))
    }

    fn submit_if(
        &mut self,
        room: Result<(), TaskSubmitError>,
        meta: M,
        work: LaneWork<T>,
    ) -> Result<(), Box<Refused<T, M>>> {
        let refused = |meta, work, reason| Err(Box::new(Refused { meta, work, reason }));
        let jobs = match (room, &self.jobs) {
            (Ok(()), Some(jobs)) => jobs,
            (room, _) => return refused(meta, work, room.err().unwrap_or(TaskSubmitError::WorkerStopped)),
        };
        // Counted before the worker can begin it.
        self.gauge.accepted.fetch_add(1, Ordering::SeqCst);
        if let Err(mpsc::SendError(work)) = jobs.send(work) {
            self.gauge.accepted.fetch_sub(1, Ordering::SeqCst);
            self.jobs = None;
            return refused(meta, work, TaskSubmitError::WorkerStopped);
        }
        self.accepted.push_back(meta);
        Ok(())
    }

    /// Whether the next submission finds a place, for a caller that changes something before it has
    /// the work to hand over. Only this side submits, so nobody takes the room; a worker that ended
    /// meanwhile still refuses it.
    pub fn has_room(&self) -> Result<(), TaskSubmitError> {
        self.room_within(self.gauge.capacity.saturating_sub(self.kept))
    }

    /// [`Self::has_room`] for [`Self::submit_kept`].
    pub fn has_kept_room(&self) -> Result<(), TaskSubmitError> {
        self.room_within(self.gauge.capacity)
    }

    fn room_within(&self, places: usize) -> Result<(), TaskSubmitError> {
        if self.jobs.is_none() {
            return Err(TaskSubmitError::WorkerStopped);
        }
        if self.accepted.len() < places { Ok(()) } else { Err(TaskSubmitError::QueueFull) }
    }

    /// Where the lane's work is, for the diagnostics.
    pub fn gauge(&self) -> Arc<LaneGauge> {
        Arc::clone(&self.gauge)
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

    /// Waits for the accepted work until `deadline` and returns how what ended did. The rest stays
    /// accepted and is counted as unconfirmed. Results that are there are taken even when the
    /// deadline has passed. For the end of the application.
    pub fn finish_until(&mut self, deadline: Instant) -> DrainOutcome<LaneOutcome<T, M>> {
        let mut ended = Vec::new();
        while !self.accepted.is_empty() {
            match self.done.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(result) => self.complete(result, &mut ended),
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => self.abort_rest(&mut ended),
            }
        }
        DrainOutcome { ended, unconfirmed: self.accepted.len() }
    }

    /// The worker runs one item at a time in submission order, so a result is the oldest item's.
    fn complete(&mut self, result: T, ended: &mut Vec<LaneOutcome<T, M>>) {
        if let Some(meta) = self.accepted.pop_front() {
            self.gauge.taken.fetch_add(1, Ordering::SeqCst);
            ended.push(LaneOutcome::Completed { meta, result });
        }
    }

    /// The worker ended: nothing more will come and nothing more is accepted. Everything it had
    /// accepted and not finished ends here, by name.
    fn abort_rest(&mut self, ended: &mut Vec<LaneOutcome<T, M>>) {
        self.jobs = None;
        self.gauge.taken.fetch_add(self.accepted.len(), Ordering::SeqCst);
        ended.extend(self.accepted.drain(..).map(|meta| LaneOutcome::Aborted { meta }));
    }

    /// Work accepted whose end has not been taken back.
    pub fn pending(&self) -> usize {
        self.accepted.len()
    }

    /// Whether the lane still accepts work.
    pub fn is_running(&self) -> bool {
        self.jobs.is_some()
    }

    /// Stops accepting work without waiting. The worker still finishes what it accepted.
    pub fn close(&mut self) {
        self.jobs = None;
    }

    /// Stops accepting work and waits until `deadline` for the worker to finish what it accepted.
    /// Returns whether it ended. A worker that did not is left behind and never waited for again:
    /// it borrows nothing of the caller, and the end of the process ends it. The results stay
    /// drainable either way.
    pub fn stop_until(&mut self, deadline: Instant) -> bool {
        self.close();
        let left = match self.thread {
            Some(_) => deadline.saturating_duration_since(Instant::now()),
            None => Duration::ZERO,
        };
        let ended = !matches!(self.ended.recv_timeout(left), Err(RecvTimeoutError::Timeout));
        if let Some(thread) = self.thread.take()
            && ended
        {
            // Its last act is over, so this does not wait; one that ended abnormally has nothing left.
            thread.join().ok();
        }
        ended
    }
}

impl<T: Send + 'static, M> Drop for SerialLane<T, M> {
    /// Accepted work still runs: closing the queue lets the worker finish it first, for as long as
    /// [`DROP_GRACE`].
    fn drop(&mut self) {
        self.stop_until(Instant::now() + DROP_GRACE);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::atomic::AtomicBool;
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

    fn load(waiting: usize, running: usize, unread: usize, capacity: usize) -> LaneLoad {
        LaneLoad { waiting, running, unread, capacity }
    }

    /// Why `submitted` was refused.
    fn refusal<T, M>(submitted: Result<(), Box<Refused<T, M>>>) -> TaskSubmitError {
        submitted.unwrap_err().reason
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
        // One item runs and one waits behind it: the third has no room.
        let mut lane: SerialLane<usize, &'static str> = SerialLane::start("test-lane-full", 2);
        let (open, wait) = gate();
        let (started_tx, started_rx) = mpsc::channel::<()>();
        lane.submit("runs", move || {
            started_tx.send(()).ok();
            wait.lock().unwrap().recv().ok();
            0
        })
        .unwrap();
        started_rx.recv().unwrap();
        lane.submit("waits", || 1).unwrap();
        assert_eq!(lane.gauge().load(), load(1, 1, 0, 2));
        let ran = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&ran);
        let submitter = std::thread::current().id();
        let refused = lane.submit("refused", move || {
            flag.store(true, Ordering::SeqCst);
            assert_ne!(std::thread::current().id(), submitter, "refused work never runs on the submitter");
            2
        });
        let refused = refused.unwrap_err();
        assert_eq!((refused.meta, refused.reason), ("refused", TaskSubmitError::QueueFull));
        assert!(!ran.load(Ordering::SeqCst), "the refused work did not run on the submitting thread");
        assert_eq!(lane.pending(), 2, "only accepted work counts");
        open.send(()).unwrap();
        assert_eq!(
            lane.finish(),
            [completed("runs", 0), completed("waits", 1)],
            "accepted work lands in order; the refused item never does"
        );
        assert!(!ran.load(Ordering::SeqCst), "the refused work never ran at all");
        // With room again the lane accepts what it handed back.
        lane.submit(refused.meta, refused.work).unwrap();
        assert_eq!(lane.finish(), [completed("refused", 2)]);
        assert!(ran.load(Ordering::SeqCst));
    }

    /// Everything a lane accepted counts until its end was taken back, however fast the worker is.
    #[test]
    fn what_ended_and_was_not_taken_back_still_takes_a_place() {
        let mut lane: SerialLane<usize, usize> = SerialLane::start("test-lane-unread", 8);
        let mut accepted = 0;
        for item in 0..1_024 {
            // Nobody takes a result back, and the worker is done with each before the next is offered.
            if lane.submit(item, move || item).is_ok() {
                accepted += 1;
            }
            assert_eq!(lane.has_room().is_ok(), lane.pending() < 8);
            assert_eq!(lane.gauge().load().held(), lane.pending());
        }
        assert_eq!((accepted, lane.pending()), (8, 8), "no more than the capacity waits, runs or is unread");
        let deadline = Instant::now() + Duration::from_secs(10);
        while lane.gauge().load() != load(0, 0, 8, 8) {
            assert!(Instant::now() < deadline, "the worker ends them all: {:?}", lane.gauge().load());
            std::thread::yield_now();
        }
        assert_eq!(lane.has_room(), Err(TaskSubmitError::QueueFull), "both answers are the same");
        // Taking the ends back gives the places back.
        let ended = lane.finish();
        assert_eq!(ended, (0..8).map(|item| completed(item, item)).collect::<Vec<_>>());
        assert_eq!(lane.has_room(), Ok(()));
        lane.submit(8, || 8).unwrap();
        assert_eq!(lane.finish(), [completed(8, 8)]);
    }

    /// What takes something back gets through while the lane is full of what was asked.
    #[test]
    fn a_kept_place_is_for_what_must_get_through() {
        let mut lane: SerialLane<u8, u8> = SerialLane::start("test-lane-kept", 3).keeping(1);
        let (open, wait) = gate();
        lane.submit(0, move || {
            wait.lock().unwrap().recv().ok();
            0
        })
        .unwrap();
        lane.submit(1, || 1).unwrap();
        assert_eq!((lane.has_room(), lane.has_kept_room()), (Err(TaskSubmitError::QueueFull), Ok(())));
        assert_eq!(refusal(lane.submit(2, || 2)), TaskSubmitError::QueueFull);
        lane.submit_kept(3, || 3).unwrap();
        assert_eq!(lane.has_kept_room(), Err(TaskSubmitError::QueueFull), "the lane has an end all the same");
        assert_eq!(refusal(lane.submit_kept(4, || 4)), TaskSubmitError::QueueFull);
        open.send(()).unwrap();
        assert_eq!(lane.finish(), [completed(0, 0), completed(1, 1), completed(3, 3)]);
    }

    #[test]
    fn a_stopped_lane_refuses_by_name_and_keeps_what_it_accepted_drainable() {
        let mut lane: SerialLane<&'static str, u8> = SerialLane::start("test-lane-stop", 4);
        lane.submit(1, || "before").unwrap();
        assert!(lane.stop_until(Instant::now() + Duration::from_secs(10)), "its worker ended");
        assert!(!lane.is_running());
        assert_eq!(refusal(lane.submit(2, || "after")), TaskSubmitError::WorkerStopped);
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
        assert_eq!(lane.gauge().load(), load(0, 0, 0, 4), "none of its places is lost with it");
        assert_eq!(refusal(lane.submit("late", || 3)), TaskSubmitError::WorkerStopped);
        assert!(lane.drain().is_empty(), "each item ends once");
    }

    #[test]
    fn a_worker_that_does_not_return_is_reported_and_left_behind_at_the_deadline() {
        let mut lane: SerialLane<u8, &'static str> = SerialLane::start("test-lane-wedged", 4);
        let (open, wait) = gate();
        let (started_tx, started_rx) = mpsc::channel::<()>();
        lane.submit("done", || 1).unwrap();
        lane.submit("wedged", move || {
            started_tx.send(()).ok();
            wait.lock().unwrap().recv().ok();
            2
        })
        .unwrap();
        lane.submit("behind it", || 3).unwrap();
        started_rx.recv().unwrap();
        let begun = Instant::now();
        let drained = lane.finish_until(begun + Duration::from_millis(20));
        assert_eq!(drained, DrainOutcome { ended: vec![completed("done", 1)], unconfirmed: 2 });
        assert!(!lane.stop_until(begun + Duration::from_millis(40)), "its worker is still at it");
        assert_eq!(refusal(lane.submit("late", || 4)), TaskSubmitError::WorkerStopped);
        let again = lane.finish_until(Instant::now());
        assert_eq!((again.ended.len(), again.unconfirmed), (0, 2), "asking again reports the same");
        assert!(begun.elapsed() < DROP_GRACE, "nothing waited for the worker");

        assert!(!lane.stop_until(begun + Duration::from_secs(60)), "it is not waited for a second time");
        assert!(begun.elapsed() < DROP_GRACE);

        // Left behind is not cut off: what it finishes later can still be taken.
        open.send(()).unwrap();
        assert_eq!(lane.finish(), [completed("wedged", 2), completed("behind it", 3)]);
    }

    #[test]
    fn dropping_a_lane_lets_healthy_work_land_and_does_not_wait_for_a_worker_that_never_returns() {
        let landed = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&landed);
        let mut healthy: SerialLane<(), ()> = SerialLane::start("test-lane-drop", 2);
        let slow = move || {
            std::thread::sleep(Duration::from_millis(20));
            flag.store(true, Ordering::SeqCst);
        };
        healthy.submit((), slow).unwrap();
        drop(healthy);
        assert!(landed.load(Ordering::SeqCst), "accepted work ran before the drop returned");

        let (open, wait) = gate();
        let mut wedged: SerialLane<(), ()> = SerialLane::start("test-lane-drop-wedged", 2);
        wedged
            .submit((), move || {
                wait.lock().unwrap().recv_timeout(Duration::from_secs(10)).ok();
            })
            .unwrap();
        let begun = Instant::now();
        drop(wedged);
        assert!(begun.elapsed() < DROP_GRACE * 3, "the drop took {:?}", begun.elapsed());
        open.send(()).ok();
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
