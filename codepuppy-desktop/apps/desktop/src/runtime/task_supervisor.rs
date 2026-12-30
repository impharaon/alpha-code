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
//! A worker that ends inside an item is replaced: that item and those behind it end as aborted, none of
//! them is run again, and the lane goes on with what it is given next.
//!
//! A lane that writes to a data root has the [`WriteGate`] of it in front of every item: one that comes to a shut
//! gate is not begun yet, and the gauge says so.
//!
//! Nothing at the end of the application waits without a limit. [`SerialLane::finish_until`] and
//! [`SerialLane::stop_until`] take the moment the caller has to be done. A worker that does not return by
//! then is left behind instead of waited for, and begins nothing more; [`SerialLane::end`] says of
//! everything else that was accepted whether it was begun.
//!
//! What waits for somebody outside for as long as that takes would hold up a lane: it is done beside the lanes, by a
//! [`Crew`], which is bounded, told to end and waited for like them.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::lock;
use super::write_gate::WriteGate;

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
    /// The lane has no worker: it was stopped, or none can be started.
    #[error("the background worker is not running; nothing was accepted")]
    WorkerStopped,
    /// It is work nobody pressed for, and a clear empties the data root. It is offered again once that is over.
    #[error("what is stored is being cleared; nothing was accepted")]
    Clearing,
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
    /// The lane was stopped before the work was begun: nothing of it ran, and nothing ever will.
    NotBegun { meta: M },
}

impl<T, M> LaneOutcome<T, M> {
    pub const fn meta(&self) -> &M {
        match self {
            Self::Completed { meta, .. } | Self::Aborted { meta } | Self::NotBegun { meta } => meta,
        }
    }
}

/// What the lanes had left when the application quit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LeftWork {
    /// Begun and not come back: what it did is not known.
    pub unconfirmed: usize,
    pub not_begun: usize,
}

impl LeftWork {
    pub fn count<T, M>(&mut self, ended: &[LaneOutcome<T, M>]) {
        for outcome in ended {
            match outcome {
                LaneOutcome::Completed { .. } => {}
                LaneOutcome::Aborted { .. } => self.unconfirmed += 1,
                LaneOutcome::NotBegun { .. } => self.not_begun += 1,
            }
        }
    }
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
    /// Its next item waits for a data clear to be over with the disk.
    pub is_held: bool,
}

impl LaneLoad {
    /// Everything the lane accepted and nobody took back.
    pub const fn held(&self) -> usize {
        self.waiting + self.running + self.unread
    }
}

/// Has whoever takes the results look at them now. Until it is told how, nobody is woken: what ended waits
/// for the next look.
#[derive(Clone, Default)]
pub struct Waker(Arc<OnceLock<Box<dyn Fn() + Send + Sync>>>);

impl std::fmt::Debug for Waker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Waker").field(&self.0.get().is_some()).finish()
    }
}

impl Waker {
    /// `wake` is called from now on, on whichever thread has news. The first one stays.
    pub fn wakes(&self, wake: impl Fn() + Send + Sync + 'static) {
        self.0.set(Box::new(wake)).ok();
    }

    pub fn wake(&self) {
        if let Some(wake) = self.0.get() {
            wake();
        }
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
    /// The next item is at a shut gate.
    is_held: AtomicBool,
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
        let is_held = self.is_held.load(Ordering::SeqCst);
        LaneLoad { waiting: held - unread - running, running, unread, capacity: self.capacity, is_held }
    }
}

/// The thread of a lane.
struct Worker<T> {
    /// `None` once it is handed no more work. It never holds more than the capacity.
    jobs: Option<Sender<LaneWork<T>>>,
    /// `None` once it was seen to end, or was left behind.
    thread: Option<JoinHandle<()>>,
    done: Receiver<T>,
    /// Never carries anything: it disconnects when the worker ends, however that happens.
    ended: Receiver<()>,
    /// Whether it may not begin another item. It looks and counts the item it begins under the lock.
    is_stopped: Arc<Mutex<bool>>,
}

impl<T: Send + 'static> Worker<T> {
    /// A worker that cannot be started takes no work.
    fn start(name: &str, gauge: &Arc<LaneGauge>, gate: Option<&Arc<WriteGate>>, waker: &Waker) -> Self {
        let (jobs, inbox) = mpsc::channel::<LaneWork<T>>();
        // The worker never waits for whoever takes the results: the places of the lane bound both.
        let (results, done) = mpsc::channel::<T>();
        let (alive, ended) = mpsc::channel::<()>();
        let (counts, is_stopped) = (Arc::clone(gauge), Arc::new(Mutex::new(false)));
        let (stopped, gate, waker) = (Arc::clone(&is_stopped), gate.cloned(), waker.clone());
        let spawned = std::thread::Builder::new().name(name.to_owned()).spawn(move || {
            let _alive = alive;
            for work in inbox {
                let held = |is_held| counts.is_held.store(is_held, Ordering::SeqCst);
                let writing = gate.as_ref().map(|gate| gate.enter(held));
                {
                    let stopped = stopped.lock().unwrap_or_else(PoisonError::into_inner);
                    if *stopped {
                        break;
                    }
                    counts.steps.fetch_add(1, Ordering::SeqCst);
                }
                let result = work();
                // What becomes of the result has nothing to do with the disk any more.
                drop(writing);
                counts.steps.fetch_add(1, Ordering::SeqCst);
                if results.send(result).is_err() {
                    break;
                }
                waker.wake();
            }
        });
        let (jobs, thread) = match spawned {
            Ok(handle) => (Some(jobs), Some(handle)),
            Err(_) => (None, None),
        };
        Self { jobs, thread, done, ended, is_stopped }
    }

    /// Hands `work` back when there is no worker for it.
    fn take(&self, work: LaneWork<T>) -> Result<(), LaneWork<T>> {
        let Some(jobs) = &self.jobs else { return Err(work) };
        jobs.send(work).map_err(|mpsc::SendError(work)| work)
    }

    fn has_ended(&self) -> bool {
        self.ended.try_recv() == Err(TryRecvError::Disconnected)
    }
}

/// One serial background lane: a bounded queue in front of one worker thread. `T` is what the work
/// returns, `M` what the submitter needs to settle an item however it ends.
pub struct SerialLane<T: Send + 'static, M> {
    name: String,
    worker: Worker<T>,
    /// The gate of what its work writes to, if it writes to something others may empty.
    gate: Option<Arc<WriteGate>>,
    /// Whether the lane takes work. For as long as it does, a worker that ended is replaced.
    is_open: bool,
    /// The metadata of every accepted item that has not ended yet as far as this side knows, oldest first.
    accepted: VecDeque<M>,
    /// How the items before those ended, for whoever takes it back.
    unread: Vec<LaneOutcome<T, M>>,
    gauge: Arc<LaneGauge>,
    waker: Waker,
    /// The places [`Self::submit`] leaves for [`Self::submit_kept`].
    kept: usize,
}

impl<T: Send + 'static, M> SerialLane<T, M> {
    /// Starts the lane's worker. While none can be started the lane refuses every submission with
    /// [`TaskSubmitError::WorkerStopped`]; it never falls back to running work on the caller's thread.
    pub fn start(name: &str, capacity: usize) -> SerialLane<T, M> {
        Self::start_behind(name, capacity, None)
    }

    /// [`Self::start`] for work that passes `gate`, each item of it.
    pub fn start_behind(name: &str, capacity: usize, gate: Option<Arc<WriteGate>>) -> SerialLane<T, M> {
        Self::start_waking(name, capacity, gate, &Waker::default())
    }

    /// [`Self::start_behind`] of a lane that wakes `waker` whenever work of it came back.
    pub fn start_waking(name: &str, capacity: usize, gate: Option<Arc<WriteGate>>, waker: &Waker) -> SerialLane<T, M> {
        let gauge = Arc::new(LaneGauge { capacity, ..LaneGauge::default() });
        let worker = Worker::start(name, &gauge, gate.as_ref(), waker);
        let (accepted, unread) = (VecDeque::new(), Vec::new());
        let (name, waker) = (name.to_owned(), waker.clone());
        SerialLane { name, worker, gate, is_open: true, accepted, unread, gauge, waker, kept: 0 }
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
        mut work: LaneWork<T>,
    ) -> Result<(), Box<Refused<T, M>>> {
        let refused = |meta, work, reason| Err(Box::new(Refused { meta, work, reason }));
        if let Err(reason) = room {
            return refused(meta, work, reason);
        }
        if self.worker.has_ended() {
            self.worker_ended();
        }
        // The worker may end right now: the one after it takes the work.
        for _ in 0..2 {
            // Counted before the worker can begin it.
            self.gauge.accepted.fetch_add(1, Ordering::SeqCst);
            match self.worker.take(work) {
                Ok(()) => {
                    self.accepted.push_back(meta);
                    return Ok(());
                }
                Err(back) => work = back,
            }
            self.gauge.accepted.fetch_sub(1, Ordering::SeqCst);
            self.worker_ended();
        }
        refused(meta, work, TaskSubmitError::WorkerStopped)
    }

    /// Whether the next submission finds a place, for a caller that changes something before it has
    /// the work to hand over. Only this side submits, so nobody takes the room.
    pub fn has_room(&self) -> Result<(), TaskSubmitError> {
        self.room_within(self.gauge.capacity.saturating_sub(self.kept))
    }

    /// [`Self::has_room`] for [`Self::submit_kept`].
    pub fn has_kept_room(&self) -> Result<(), TaskSubmitError> {
        self.room_within(self.gauge.capacity)
    }

    fn room_within(&self, places: usize) -> Result<(), TaskSubmitError> {
        if !self.is_open {
            return Err(TaskSubmitError::WorkerStopped);
        }
        if self.pending() < places { Ok(()) } else { Err(TaskSubmitError::QueueFull) }
    }

    /// Where the lane's work is, for the diagnostics.
    pub fn gauge(&self) -> Arc<LaneGauge> {
        Arc::clone(&self.gauge)
    }

    /// The items that have ended by now, in submission order. Never waits.
    pub fn drain(&mut self) -> Vec<LaneOutcome<T, M>> {
        loop {
            match self.worker.done.try_recv() {
                Ok(result) => self.complete(result),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.worker_ended();
                    break;
                }
            }
        }
        self.take_back()
    }

    /// Waits for every accepted work item and returns how each ended. Off the frame and input path
    /// only: programmatic calls, tests, a data clear and shutdown.
    pub fn finish(&mut self) -> Vec<LaneOutcome<T, M>> {
        while !self.accepted.is_empty() {
            match self.worker.done.recv() {
                Ok(result) => self.complete(result),
                Err(_) => self.worker_ended(),
            }
        }
        self.take_back()
    }

    /// Waits for the accepted work until `deadline` and returns how what ended did. The rest stays
    /// accepted. Results that are there are taken even when the deadline has passed. For the end of the
    /// application.
    pub fn finish_until(&mut self, deadline: Instant) -> Vec<LaneOutcome<T, M>> {
        while !self.accepted.is_empty() {
            match self.worker.done.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(result) => self.complete(result),
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => self.worker_ended(),
            }
        }
        self.take_back()
    }

    /// The worker runs one item at a time in submission order, so a result is the oldest item's.
    fn complete(&mut self, result: T) {
        if let Some(meta) = self.accepted.pop_front() {
            self.unread.push(LaneOutcome::Completed { meta, result });
        }
    }

    /// The worker ended, or is about to: nothing more comes from it. Everything it had accepted and not
    /// finished ends here, by name, and a lane that is open goes on with another worker.
    fn worker_ended(&mut self) {
        // It is past its last item, so this does not wait.
        while let Ok(result) = self.worker.done.recv() {
            self.complete(result);
        }
        self.end_rest();
        self.gauge.steps.store(2 * self.gauge.accepted.load(Ordering::SeqCst), Ordering::SeqCst);
        if self.is_open {
            self.worker = Worker::start(&self.name, &self.gauge, self.gate.as_ref(), &self.waker);
        }
    }

    /// No result comes of what is still accepted.
    fn end_rest(&mut self) {
        let accepted = self.gauge.accepted.load(Ordering::SeqCst);
        let is_stopped = *self.worker.is_stopped.lock().unwrap_or_else(PoisonError::into_inner);
        let begun = self.gauge.steps.load(Ordering::SeqCst).div_ceil(2);
        let ended = accepted.saturating_sub(self.accepted.len());
        for (at, meta) in self.accepted.drain(..).enumerate() {
            // One that a worker may still have taken as it ended is not known to be untouched.
            let is_untouched = is_stopped && ended + at >= begun;
            let end = if is_untouched { LaneOutcome::NotBegun { meta } } else { LaneOutcome::Aborted { meta } };
            self.unread.push(end);
        }
    }

    fn take_back(&mut self) -> Vec<LaneOutcome<T, M>> {
        self.gauge.taken.fetch_add(self.unread.len(), Ordering::SeqCst);
        std::mem::take(&mut self.unread)
    }

    /// Work accepted whose end has not been taken back.
    pub fn pending(&self) -> usize {
        self.accepted.len() + self.unread.len()
    }

    /// Whether the lane still accepts work.
    pub const fn is_running(&self) -> bool {
        self.is_open
    }

    /// Stops accepting work without waiting. The worker still finishes what it accepted.
    pub fn close(&mut self) {
        self.is_open = false;
        self.worker.jobs = None;
    }

    /// Stops accepting work and waits until `deadline` for the worker to finish what it accepted.
    /// Returns whether it ended. A worker that did not is left behind and never waited for again:
    /// it borrows nothing of the caller, begins nothing more, and the end of the process ends it.
    pub fn stop_until(&mut self, deadline: Instant) -> bool {
        self.close();
        let left = match self.worker.thread {
            Some(_) => deadline.saturating_duration_since(Instant::now()),
            None => Duration::ZERO,
        };
        let ended = !matches!(self.worker.ended.recv_timeout(left), Err(RecvTimeoutError::Timeout));
        *self.worker.is_stopped.lock().unwrap_or_else(PoisonError::into_inner) = true;
        if let Some(thread) = self.worker.thread.take()
            && ended
        {
            // Its last act is over, so this does not wait; one that ended abnormally has nothing left.
            thread.join().ok();
        }
        ended
    }

    /// How everything ended that was accepted and not taken back, once the lane was stopped. Never waits:
    /// the item a worker was left behind with is aborted, and what is behind that one was not begun.
    pub fn end(&mut self) -> Vec<LaneOutcome<T, M>> {
        self.stop_until(Instant::now());
        while let Ok(result) = self.worker.done.try_recv() {
            self.complete(result);
        }
        self.end_rest();
        self.take_back()
    }
}

impl<T: Send + 'static, M> Drop for SerialLane<T, M> {
    /// Accepted work still runs: closing the queue lets the worker finish it first, for as long as
    /// [`DROP_GRACE`].
    fn drop(&mut self) {
        self.stop_until(Instant::now() + DROP_GRACE);
    }
}

/// Why nobody did, or nobody finished, what was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Undone {
    /// Nothing of it ran, and nothing ever will.
    Refused(TaskSubmitError),
    /// It ended inside its work: it may have done a part of it.
    BrokeOff,
}

/// Work that waits for somebody outside, each for as long as that takes: for an engine, a service, the user. On a
/// [`SerialLane`] everything behind it would wait as well, so here each item has a thread of its own, for as many at once
/// as there are places. One more is refused and never waits for a place: whoever asked looks again anyway.
///
/// While there is nothing to do there is no thread. All clones are the same crew.
#[derive(Clone)]
pub struct Crew(Arc<CrewShared>);

struct CrewShared {
    name: String,
    places: usize,
    state: Mutex<CrewState>,
    /// One of them came back, or all of them are to.
    moved: Condvar,
}

#[derive(Default)]
struct CrewState {
    at_work: usize,
    is_closed: bool,
}

impl std::fmt::Debug for Crew {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Crew").field("at_work", &self.at_work()).finish_non_exhaustive()
    }
}

/// The place of one item, given back when it is gone.
struct CrewPlace(Arc<CrewShared>);

impl Drop for CrewPlace {
    fn drop(&mut self) {
        let mut state = lock(&self.0.state);
        // One that was left behind has none any more.
        state.at_work = state.at_work.saturating_sub(1);
        drop(state);
        self.0.moved.notify_all();
    }
}

/// Tells whoever asked that nobody does it, unless it was done before this is gone.
struct Asked<F: FnOnce(Undone)> {
    undone: Option<F>,
    why: Undone,
}

impl<F: FnOnce(Undone)> Drop for Asked<F> {
    fn drop(&mut self) {
        if let Some(undone) = self.undone.take() {
            undone(self.why);
        }
    }
}

impl Crew {
    pub fn new(name: &str, places: usize) -> Self {
        let (state, moved) = (Mutex::default(), Condvar::new());
        Self(Arc::new(CrewShared { name: name.to_owned(), places, state, moved }))
    }

    /// Has `work` done beside the caller, who neither waits for it nor ever does it. Where nobody does, or it breaks off,
    /// `undone` hears why: there whoever counted it as asked for takes that back or tells the user, so nobody can miss a
    /// refusal. That comes before this returns, on this thread, so nothing is held here that `undone` takes. Returns
    /// whether somebody is at it.
    pub fn begin(&self, work: impl FnOnce() + Send + 'static, undone: impl FnOnce(Undone) + Send + 'static) -> bool {
        let mut asked = Asked { undone: Some(undone), why: Undone::Refused(TaskSubmitError::WorkerStopped) };
        let place = match self.place() {
            Ok(place) => place,
            Err(why) => {
                asked.why = Undone::Refused(why);
                return false;
            }
        };
        let runs = move || {
            // Given back last: whoever waits for it finds everything done and everything it had let go.
            let _place = place;
            let mut asked = asked;
            asked.why = Undone::BrokeOff;
            work();
            asked.undone = None;
        };
        // Without a thread all of it is dropped here as it is, and `undone` hears that it was refused.
        std::thread::Builder::new().name(self.0.name.clone()).spawn(runs).is_ok()
    }

    fn place(&self) -> Result<CrewPlace, TaskSubmitError> {
        let mut state = lock(&self.0.state);
        if state.is_closed {
            return Err(TaskSubmitError::WorkerStopped);
        }
        if state.at_work >= self.0.places {
            return Err(TaskSubmitError::QueueFull);
        }
        state.at_work += 1;
        Ok(CrewPlace(Arc::clone(&self.0)))
    }

    /// How many items are at work.
    pub fn at_work(&self) -> usize {
        lock(&self.0.state).at_work
    }

    /// For the work itself: waits for `time` before it tries again. `false`, and at once, when it is to end.
    pub fn rest(&self, time: Duration) -> bool {
        let state = lock(&self.0.state);
        let rested = self.0.moved.wait_timeout_while(state, time, |state| !state.is_closed);
        !rested.unwrap_or_else(PoisonError::into_inner).0.is_closed
    }

    /// For the work itself: whether it is to end.
    pub fn is_closed(&self) -> bool {
        lock(&self.0.state).is_closed
    }

    /// Takes nothing more and has what is at work end, without waiting.
    pub fn close(&self) {
        lock(&self.0.state).is_closed = true;
        self.0.moved.notify_all();
    }

    /// [`Self::close`], and waits until `deadline` for what is at work. Returns how much of it did not come back: that is
    /// left behind and never waited for again.
    pub fn stop_until(&self, deadline: Instant) -> usize {
        self.close();
        let left = deadline.saturating_duration_since(Instant::now());
        let state = lock(&self.0.state);
        let waited = self.0.moved.wait_timeout_while(state, left, |state| state.at_work > 0);
        std::mem::take(&mut waited.unwrap_or_else(PoisonError::into_inner).0.at_work)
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
        LaneLoad { waiting, running, unread, capacity, is_held: false }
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
    fn whoever_takes_the_results_is_woken_once_each_of_them_can_be_taken() {
        let (waker, (wake, woken)) = (Waker::default(), mpsc::channel());
        let mut lane: SerialLane<u32, ()> = SerialLane::start_waking("test-waking", 4, None, &waker);
        lane.submit((), || 1).unwrap();
        assert_eq!(lane.finish(), [completed((), 1)], "nobody has to be woken");
        waker.wakes(move || wake.send(()).unwrap());
        for result in [2, 3] {
            lane.submit((), move || result).unwrap();
            // The wake of an earlier one may come late, and finds nothing: its own comes when it can be taken.
            let taken = std::iter::repeat_with(|| {
                woken.recv_timeout(Duration::from_secs(20)).unwrap();
                lane.drain()
            });
            assert_eq!(taken.take(2).find(|taken| !taken.is_empty()), Some(vec![completed((), result)]));
        }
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
        let deadline = Instant::now() + Duration::from_secs(30);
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
        assert!(lane.stop_until(Instant::now() + Duration::from_secs(30)), "its worker ended");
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
        assert_eq!((lane.pending(), lane.is_running()), (0, true));
        assert_eq!(lane.gauge().load(), load(0, 0, 0, 4), "none of its places is lost with it");
        assert!(lane.drain().is_empty(), "each item ends once");

        // Another worker takes what comes next, and the lane counts on as before.
        lane.submit("late", || 3).unwrap();
        assert_eq!(lane.finish(), [completed("late", 3)]);
        assert_eq!(lane.gauge().load(), load(0, 0, 0, 4));
    }

    #[test]
    fn work_for_a_worker_that_just_died_goes_to_the_next_one_and_what_it_left_ends_first() {
        let mut lane: SerialLane<u8, u8> = SerialLane::start("test-lane-restart", 3);
        for turn in 0..32 {
            lane.submit(0, move || turn).unwrap();
            lane.submit(1, || panic!("the worker ends inside this item")).unwrap();
            while !lane.worker.has_ended() {
                std::thread::yield_now();
            }
            // Nobody took back what the dead one left: it still has its places.
            lane.submit(2, || 9).unwrap();
            assert_eq!((lane.pending(), lane.gauge().load().held()), (3, 3));
            assert_eq!(refusal(lane.submit(3, || 9)), TaskSubmitError::QueueFull);
            assert_eq!(lane.finish(), [completed(0, turn), LaneOutcome::Aborted { meta: 1 }, completed(2, 9)]);
            assert_eq!(lane.gauge().load(), load(0, 0, 0, 3));
        }
        assert!(lane.stop_until(Instant::now() + Duration::from_secs(60)));
        assert_eq!(refusal(lane.submit(4, || 9)), TaskSubmitError::WorkerStopped, "a stopped lane stays stopped");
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
        assert_eq!(lane.finish_until(begun + Duration::from_millis(20)), [completed("done", 1)]);
        assert_eq!(lane.pending(), 2);
        assert!(!lane.stop_until(begun + Duration::from_millis(40)), "its worker is still at it");
        assert_eq!(refusal(lane.submit("late", || 4)), TaskSubmitError::WorkerStopped);
        let ended = lane.end();
        assert_eq!(
            ended,
            [LaneOutcome::Aborted { meta: "wedged" }, LaneOutcome::NotBegun { meta: "behind it" }],
            "each of them ends by name"
        );
        assert!(lane.end().is_empty(), "and once");
        assert_eq!((lane.pending(), lane.gauge().load().held()), (0, 0));
        assert!(!lane.stop_until(begun + Duration::from_secs(60)), "it is not waited for a second time");
        assert!(begun.elapsed() < DROP_GRACE, "nothing waited for the worker");

        // Left behind it comes to the end of what it began, and of nothing else.
        open.send(()).unwrap();
        assert!(lane.worker.done.recv().is_ok_and(|late| late == 2));
        assert!(lane.worker.done.recv().is_err(), "what was behind it was never begun");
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
        if let Some(thread) = lane.worker.thread.take() {
            assert!(thread.join().is_err(), "the worker ended in the item's panic");
        }
        assert_eq!(lane.drain(), [LaneOutcome::Aborted { meta: 0 }]);
        assert_eq!((lane.pending(), lane.is_running()), (0, true));
    }

    /// What `undone` hears of an item, for a case that waits for it.
    fn hears() -> (impl FnOnce(Undone) + Send + 'static, mpsc::Receiver<Undone>) {
        let (says, said) = mpsc::channel();
        (move |why| says.send(why).unwrap(), said)
    }

    /// Red without [`Crew`]: a start on a thread nobody counts takes the third item, and nobody hears of one refused.
    #[test]
    fn a_crew_does_its_items_beside_each_other_and_says_of_one_more_that_it_is_refused() {
        const LONG: Duration = Duration::from_secs(20);
        let crew = Crew::new("test-crew", 2);
        let (begun, begins) = mpsc::channel();
        let opens: [mpsc::Sender<()>; 2] = std::array::from_fn(|at| {
            let ((open, wait), begun) = (mpsc::channel::<()>(), begun.clone());
            let work = move || {
                begun.send(at).unwrap();
                wait.recv().ok();
            };
            crew.begin(work, |why| panic!("it is done: {why:?}"));
            open
        });
        // Neither waits for the other: both are at it before any of them may end.
        let mut both = [(); 2].map(|()| begins.recv_timeout(LONG).unwrap());
        both.sort_unstable();
        assert_eq!((both, crew.at_work()), ([0, 1], 2));
        let (undone, said) = hears();
        crew.begin(|| panic!("there is no place for it"), undone);
        assert_eq!(said.try_recv(), Ok(Undone::Refused(TaskSubmitError::QueueFull)), "before the caller goes on");

        // A place that is free again takes what was refused.
        opens[0].send(()).unwrap();
        let state = lock(&crew.0.state);
        let freed = crew.0.moved.wait_timeout_while(state, LONG, |state| state.at_work == 2).unwrap();
        assert!(!freed.1.timed_out());
        drop(freed);
        let (ends, ended) = mpsc::channel();
        crew.begin(move || ends.send(()).unwrap(), |why| panic!("there is a place: {why:?}"));
        ended.recv_timeout(LONG).unwrap();
        opens[1].send(()).unwrap();
        assert_eq!(crew.stop_until(Instant::now() + LONG), 0);
    }

    /// Red where only a refusal is told of: whoever counted the item as asked for would count it so for good.
    #[test]
    fn an_item_that_breaks_off_says_so_and_gives_its_place_back() {
        let crew = Crew::new("test-crew-breaks", 1);
        let (undone, said) = hears();
        crew.begin(|| panic!("it ends inside this item"), undone);
        assert_eq!(said.recv_timeout(Duration::from_secs(20)), Ok(Undone::BrokeOff));
        assert_eq!(crew.stop_until(Instant::now() + Duration::from_secs(20)), 0);
        let (undone, said) = hears();
        crew.begin(|| panic!("it was closed"), undone);
        assert_eq!(said.try_recv(), Ok(Undone::Refused(TaskSubmitError::WorkerStopped)));
    }

    /// Red without the end of a crew: what rests before it tries again would rest on for a minute, and nobody waits for it.
    #[test]
    fn the_end_of_a_crew_wakes_what_rests_waits_for_it_and_leaves_behind_what_does_not_return() {
        let crew = Crew::new("test-crew-ends", 2);
        let (rests, came) = (crew.clone(), Arc::new(AtomicBool::new(false)));
        let comes = Arc::clone(&came);
        let work = move || {
            assert!(!rests.rest(Duration::from_secs(60)) && rests.is_closed());
            comes.store(true, Ordering::SeqCst);
        };
        crew.begin(work, |why| panic!("{why:?}"));
        let begun = Instant::now();
        assert_eq!(crew.stop_until(begun + Duration::from_secs(30)), 0);
        assert!(came.load(Ordering::SeqCst), "it came to its end before anybody went on");
        assert!(begun.elapsed() < Duration::from_secs(30));

        let crew = Crew::new("test-crew-wedged", 1);
        let (open, wait) = mpsc::channel::<()>();
        let work = move || {
            wait.recv().ok();
        };
        crew.begin(work, |why| panic!("{why:?}"));
        assert_eq!(crew.stop_until(Instant::now()), 1, "it is left behind");
        assert_eq!(crew.stop_until(Instant::now() + Duration::from_secs(60)), 0, "and not waited for again");
        open.send(()).unwrap();
    }
}
