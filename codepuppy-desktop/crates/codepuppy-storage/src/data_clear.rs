//! Unified state and scoped writer gate for one-click data and credentials clear.
//!
//! [`DataClearState`] holds a clear from the user's press (or programmatic `begin_direct`) until a
//! settings window has shown its outcome: the clear's [`ClearLevel`] scope, the [`ClearGate`] where
//! every background writer registers its [`ClearWriterKind`] and scope, one deadline for stopping
//! them, the [`ClearPart`]s not yet confirmed gone across retry passes, and any unshown
//! [`ClearFailure`] waiting for a settings window. What one pass ends and removes, and in which order,
//! is said by its [`ClearPass`].

mod pass;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::WindowId;
use codepuppy_contracts::ports::MonotonicInstant;
use codepuppy_workspace::{
    ClearAbortReason, ClearError, ClearGeneration, ClearLevel, ClearPhase, ClearSubsystem, DataClearCoordinator,
    WipeAuthorization,
};

pub use pass::{ClearPass, PassEnd, PassFact, PassStep};

/// How long a pressed clear waits for writers to stop before giving up with nothing removed, and
/// again for writers started during a wipe pass.
pub const CLEAR_WITHIN: Duration = Duration::from_secs(20);
/// Pause between two checks while draining host work.
pub const CLEAR_RECHECK: Duration = Duration::from_millis(20);

/// Shared authorization slot between the background wipe job and the host's receipt handler.
pub type HeldWipe = Arc<Mutex<Option<WipeAuthorization>>>;

/// Named background writer registered against [`ClearGate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ClearWriterKind {
    Download,
    Shell,
    Engine,
    Terminal,
    Log,
    Storage,
}

impl ClearWriterKind {
    /// Every kind, in the order a clear ends them. The log is last: the others still write to it as they end.
    const IN_ORDER: [Self; 6] = [Self::Engine, Self::Terminal, Self::Download, Self::Shell, Self::Storage, Self::Log];

    /// The writers a clear of `level` ends, one after the other.
    pub fn ended_by(level: ClearLevel) -> impl Iterator<Item = Self> {
        Self::IN_ORDER.into_iter().filter(move |kind| kind.applies_to(level))
    }

    /// Whether a clear of `level` requires this writer to stop and blocks new work of this kind.
    pub const fn applies_to(self, level: ClearLevel) -> bool {
        match self {
            Self::Engine | Self::Storage => true,
            Self::Download | Self::Shell | Self::Terminal | Self::Log => matches!(level, ClearLevel::Data),
        }
    }
}

#[derive(Default)]
struct GateInner {
    active_clear: Option<ClearLevel>,
    data_epoch: u64,
    all_epoch: u64,
    counts: BTreeMap<ClearWriterKind, usize>,
}

impl GateInner {
    const fn epoch_for(&self, kind: ClearWriterKind) -> u64 {
        if kind.applies_to(ClearLevel::Credentials) { self.all_epoch } else { self.data_epoch }
    }

    fn bump(&mut self, level: ClearLevel) {
        self.all_epoch = self.all_epoch.saturating_add(1);
        if level == ClearLevel::Data {
            self.data_epoch = self.data_epoch.saturating_add(1);
        }
    }

    fn running_of(&self, is_waited_for: impl Fn(ClearWriterKind) -> bool) -> BTreeSet<ClearWriterKind> {
        self.counts.iter().filter(|(kind, count)| **count > 0 && is_waited_for(**kind)).map(|(kind, _)| *kind).collect()
    }
}

/// Scoped admission and cancellation gate for writers targeting one data root.
#[derive(Default)]
pub struct ClearGate {
    inner: Mutex<GateInner>,
    idle: Condvar,
}

impl std::fmt::Debug for ClearGate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClearGate").finish_non_exhaustive()
    }
}

impl ClearGate {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Whether new work of `kind` may start right now.
    pub fn allows(&self, kind: ClearWriterKind) -> bool {
        let inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        !inner.active_clear.is_some_and(|level| kind.applies_to(level))
    }

    /// Admits one active writer of `kind`, or returns `None` while an active clear covers `kind`.
    pub fn enter(self: &Arc<Self>, kind: ClearWriterKind) -> Option<ClearWriterGuard> {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if inner.active_clear.is_some_and(|level| kind.applies_to(level)) {
            return None;
        }
        let epoch = inner.epoch_for(kind);
        *inner.counts.entry(kind).or_default() += 1;
        Some(ClearWriterGuard { gate: Arc::clone(self), kind, epoch })
    }

    /// Closes admission for writers covered by `level` and invalidates in-flight guards of `level`.
    pub fn begin_scope(&self, level: ClearLevel) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.active_clear = Some(level);
        inner.bump(level);
        self.idle.notify_all();
    }

    /// Invalidates in-flight guards covered by `level` without changing admission state.
    pub fn cancel_scope(&self, level: ClearLevel) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.bump(level);
        self.idle.notify_all();
    }

    /// Reopens admission after the active clear has ended.
    pub fn end_scope(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.active_clear = None;
        self.idle.notify_all();
    }

    /// Waits until `until` for all active writers covered by `level` to drop, returning any kinds
    /// still running when the deadline expires.
    pub fn wait_for_scope(&self, level: ClearLevel, until: Instant) -> BTreeSet<ClearWriterKind> {
        self.wait_for(|kind| kind.applies_to(level), until)
    }

    /// Waits until `until` for the active writers of `kind` to drop. Returns whether none is left.
    pub fn has_ended(&self, kind: ClearWriterKind, until: Instant) -> bool {
        self.wait_for(|running| running == kind, until).is_empty()
    }

    fn wait_for(&self, is_waited_for: impl Fn(ClearWriterKind) -> bool, until: Instant) -> BTreeSet<ClearWriterKind> {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            let running = inner.running_of(&is_waited_for);
            if running.is_empty() {
                return running;
            }
            let now = Instant::now();
            if now >= until {
                return running;
            }
            let (next, _) = self
                .idle
                .wait_timeout(inner, until.saturating_duration_since(now))
                .unwrap_or_else(PoisonError::into_inner);
            inner = next;
        }
    }
}

/// Guard held by an active background writer for the duration of its work.
pub struct ClearWriterGuard {
    gate: Arc<ClearGate>,
    kind: ClearWriterKind,
    epoch: u64,
}

impl ClearWriterGuard {
    /// Whether no clear covering this writer's scope has started since it entered.
    pub fn is_current(&self) -> bool {
        let inner = self.gate.inner.lock().unwrap_or_else(PoisonError::into_inner);
        !inner.active_clear.is_some_and(|level| self.kind.applies_to(level)) && inner.epoch_for(self.kind) == self.epoch
    }

    /// Runs `work` only if this writer is still current; returns `None` if a clear covering its
    /// scope began meanwhile.
    pub fn run_if_current<T>(&self, work: impl FnOnce() -> T) -> Option<T> {
        if !self.is_current() {
            return None;
        }
        let out = work();
        self.is_current().then_some(out)
    }
}

impl Drop for ClearWriterGuard {
    fn drop(&mut self) {
        let mut inner = self.gate.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = inner.counts.get_mut(&self.kind) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                inner.counts.remove(&self.kind);
            }
        }
        self.gate.idle.notify_all();
    }
}

/// One independent part of what a clear removes, when it stayed on this computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ClearPart {
    Data,
    Credentials,
    Connectors,
    Wallet,
    Wakes,
}

/// Every part that stayed behind after an attempted clear, one flag per part so none hides another.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClearLeftBehind {
    pub data: bool,
    pub credentials: bool,
    pub connectors: bool,
    pub wallet: bool,
    pub wakes: bool,
}

impl ClearLeftBehind {
    pub const fn is_empty(self) -> bool {
        !(self.data || self.credentials || self.connectors || self.wallet || self.wakes)
    }

    pub fn parts(self) -> Vec<ClearPart> {
        [
            (self.data, ClearPart::Data),
            (self.credentials, ClearPart::Credentials),
            (self.connectors, ClearPart::Connectors),
            (self.wallet, ClearPart::Wallet),
            (self.wakes, ClearPart::Wakes),
        ]
        .into_iter()
        .filter_map(|(stayed, part)| stayed.then_some(part))
        .collect()
    }
}

/// Abort reason for [`DataClearCoordinator`]: `WakesLeft` holds only when data, credentials,
/// connectors and wallets all went.
const fn clear_abort_reason(left: ClearLeftBehind) -> Result<(), ClearAbortReason> {
    if left.is_empty() {
        Ok(())
    } else if !left.data && !left.credentials && !left.connectors && !left.wallet && left.wakes {
        Err(ClearAbortReason::WakesLeft)
    } else {
        Err(ClearAbortReason::WipeFailed)
    }
}

/// Takes the held [`WipeAuthorization`] out of `held` once. Nobody waits for it: a thread that removes right now
/// ([`StillRemoving`]) keeps it for as long as that takes.
fn take_held(held: &HeldWipe) -> Result<Option<WipeAuthorization>, StillRemoving> {
    match held.try_lock() {
        Ok(mut held) => Ok(held.take()),
        Err(TryLockError::Poisoned(held)) => Ok(held.into_inner().take()),
        Err(TryLockError::WouldBlock) => Err(StillRemoving),
    }
}

struct StillRemoving;

/// Typed failure of a clear, kept in [`DataClearState`] until a settings window shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClearFailure<Err> {
    /// Another directory stood at the data root path; nothing was deleted.
    ForeignRoot,
    /// Nothing was deleted because these writers did not stop within the deadline.
    NotStopped(BTreeSet<ClearWriterKind>),
    /// Deletion ran, and these parts stayed behind on this computer.
    Stayed(ClearLeftBehind),
    /// The same after a failure that is told in any case.
    StayedAfter(Box<Self>, ClearLeftBehind),
    /// Coordinator aborted without specific writers or parts named.
    StoppedAt(ClearAbortReason),
    /// Worker or submission failure outside the clear itself.
    Other(Err),
}

/// Ticket identifying one clear attempt; no window pressed for one that was begun directly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClearTicket {
    pub window: Option<WindowId>,
    pub generation: ClearGeneration,
}

impl ClearTicket {
    pub const fn lost<D, Err>(self, err: Option<Err>) -> ClearReceipt<D, Err> {
        ClearReceipt { ticket: self, ended: StepEnded::Lost(err) }
    }
}

/// Background quiesce step requested by [`DataClearState`].
pub struct QuiesceStep<R> {
    pub ticket: ClearTicket,
    pub level: ClearLevel,
    pub running: Arc<R>,
    pub until: Instant,
    pub pause: Duration,
}

/// Wipe step requested by [`DataClearState`]: `pass` says what is done.
pub struct WipeStep<R> {
    pub ticket: ClearTicket,
    pub pass: ClearPass,
    pub pause: Duration,
    pub running: Arc<R>,
    pub held: HeldWipe,
}

/// How one step of a clear ended. `D` is what the windows show from now on, when it was read again.
pub enum StepEnded<D, Err> {
    Quiesced { unstopped: BTreeSet<ClearWriterKind> },
    Passed { end: PassEnd, shown: Option<D> },
    Lost(Option<Err>),
}

/// Receipt delivered back to [`DataClearState::settle`].
pub struct ClearReceipt<D, Err> {
    pub ticket: ClearTicket,
    pub ended: StepEnded<D, Err>,
}

/// Snapshot of host activity observed when settling a [`ClearReceipt`].
#[derive(Clone, Debug)]
pub struct Around {
    pub host_unstopped: BTreeSet<ClearWriterKind>,
    pub terminals: bool,
    pub submitted: u64,
    pub now: MonotonicInstant,
    pub at: Instant,
}

/// Command emitted by [`DataClearState`] for the host to carry out.
pub enum ClearEffect<R, D> {
    Quiesce(QuiesceStep<R>),
    Leave {
        again: bool,
    },
    Return,
    /// Off the frame.
    Wipe(WipeStep<R>),
    /// Right now, before anything else happens; its receipt is settled like that of any other.
    WipeHere(WipeStep<R>),
    Show {
        shown: Option<D>,
        running: Arc<R>,
    },
    DeliverOutcome {
        asked_window: Option<WindowId>,
    },
}

struct ActiveClear<R, Err> {
    ticket: ClearTicket,
    level: ClearLevel,
    until: Instant,
    running: Arc<R>,
    held: HeldWipe,
    /// A pass removed something already, or may have: the last one itself says so.
    removed: Arc<AtomicBool>,
    /// Nothing else happens while a pass runs: it is done on the thread that draws.
    is_here: bool,
    wiped_at: Option<u64>,
    stayed: ClearLeftBehind,
    /// What is told in any case, because a step was lost.
    lost: Option<ClearFailure<Err>>,
}

impl<R, Err> ActiveClear<R, Err> {
    fn begin(ticket: ClearTicket, level: ClearLevel, until: Instant, running: Arc<R>) -> Self {
        Self {
            ticket,
            level,
            until,
            running,
            held: HeldWipe::default(),
            removed: Arc::default(),
            is_here: false,
            wiped_at: None,
            stayed: ClearLeftBehind::default(),
            lost: None,
        }
    }

    fn quiesce(&self, pause: Duration) -> QuiesceStep<R> {
        QuiesceStep {
            ticket: self.ticket,
            level: self.level,
            running: Arc::clone(&self.running),
            until: self.until,
            pause,
        }
    }

    fn has_removed(&self) -> bool {
        self.removed.load(Ordering::SeqCst)
    }

    fn wipe(&mut self, pass: ClearPass, pause: Duration) -> WipeStep<R> {
        self.removed = Arc::clone(pass.removed());
        let (running, held) = (Arc::clone(&self.running), Arc::clone(&self.held));
        WipeStep { ticket: self.ticket, pass, pause, running, held }
    }

    /// The first pass, and what the windows do before it.
    fn first_wipe<D>(&mut self, leave: WipeAuthorization) -> (Option<ClearEffect<R, D>>, WipeStep<R>) {
        self.held = Arc::new(Mutex::new(Some(leave)));
        let leaves = (self.level == ClearLevel::Data).then_some(ClearEffect::Leave { again: false });
        (leaves, self.wipe(ClearPass::new(self.level, false, self.until), Duration::ZERO))
    }
}

/// Which report of a clear `writers` hold up, when they write again beside a pass.
fn held_up_by(writers: &BTreeSet<ClearWriterKind>) -> ClearSubsystem {
    if writers.iter().eq([&ClearWriterKind::Storage]) {
        ClearSubsystem::BackgroundWriters
    } else {
        ClearSubsystem::EngineSidecars
    }
}

/// Single owner of a clear's lifecycle, scoped writer gate, deadline, stayed parts, and unshown
/// window outcome. `R` is what a step ends, `D` what the windows show once it was read again.
pub struct DataClearState<R, D, Err> {
    coordinator: DataClearCoordinator,
    gate: Arc<ClearGate>,
    active: Option<ActiveClear<R, Err>>,
    direct_until: Option<Instant>,
    unshown: Option<ClearFailure<Err>>,
    _phantom: std::marker::PhantomData<D>,
}

impl<R, D, Err> Default for DataClearState<R, D, Err> {
    fn default() -> Self {
        Self::new()
    }
}

impl<R, D, Err> DataClearState<R, D, Err> {
    pub fn new() -> Self {
        Self {
            coordinator: DataClearCoordinator::default(),
            gate: ClearGate::new(),
            active: None,
            direct_until: None,
            unshown: None,
            _phantom: std::marker::PhantomData,
        }
    }

    pub fn gate(&self) -> &Arc<ClearGate> {
        &self.gate
    }

    pub fn allows_writer(&self, kind: ClearWriterKind) -> bool {
        self.gate.allows(kind)
    }

    pub fn phase(&self) -> &ClearPhase {
        self.coordinator.phase()
    }

    pub fn running_level(&self) -> Option<ClearLevel> {
        match self.phase() {
            ClearPhase::Quiescing { level, .. }
            | ClearPhase::ReadyToWipe { level, .. }
            | ClearPhase::Wiping { level, .. } => Some(*level),
            _ => None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.running_level().is_some()
    }

    fn sync_gate_end(&mut self) {
        if !self.is_running() {
            self.direct_until = None;
            self.gate.end_scope();
        }
    }

    pub fn begin_direct(
        &mut self,
        level: ClearLevel,
        now: MonotonicInstant,
        deadline_ms: u64,
        until: Instant,
    ) -> Result<ClearGeneration, ClearError> {
        let generation = self.coordinator.begin(level, now, deadline_ms)?;
        self.gate.begin_scope(level);
        self.direct_until = Some(until);
        self.unshown = None;
        Ok(generation)
    }

    pub fn report_direct(
        &mut self,
        generation: ClearGeneration,
        subsystem: ClearSubsystem,
        drained: bool,
        now: MonotonicInstant,
    ) -> Result<ClearPhase, ClearError> {
        let reported = if drained {
            self.coordinator.report_drained(generation, subsystem, now)
        } else {
            self.coordinator.report_failed(generation, subsystem)
        }
        .cloned();
        self.sync_gate_end();
        reported
    }

    /// Goes on with the clear [`Self::begin_direct`] began, once every subsystem has reported: its one pass is
    /// carried out where this is called and settled like that of a pressed clear.
    pub fn wipe_direct(
        &mut self,
        generation: ClearGeneration,
        running: Arc<R>,
        (now, at): (MonotonicInstant, Instant),
        effects: &mut Vec<ClearEffect<R, D>>,
    ) -> Result<(), ClearError> {
        self.coordinator.check_deadline(now);
        let authorized = self.coordinator.authorize_wipe(generation);
        let until = self.direct_until.unwrap_or(at);
        self.sync_gate_end();
        let leave = authorized?;
        let ticket = ClearTicket { window: None, generation };
        let mut active = ActiveClear::begin(ticket, leave.level(), until, running);
        active.is_here = true;
        let (leaves, step) = active.first_wipe(leave);
        effects.extend(leaves);
        effects.push(ClearEffect::WipeHere(step));
        self.active = Some(active);
        Ok(())
    }

    fn finish(&mut self, held: &HeldWipe, done: Result<(), ClearAbortReason>) -> bool {
        let leave = take_held(held).ok().flatten();
        let is_finished = leave.is_some_and(|leave| self.coordinator.finish(leave, done).is_ok());
        self.sync_gate_end();
        is_finished
    }

    fn phase_failure(&self) -> ClearFailure<Err> {
        let reason = match self.phase() {
            ClearPhase::Aborted { reason, .. } => reason.clone(),
            _ => ClearAbortReason::Cancelled,
        };
        ClearFailure::StoppedAt(reason)
    }

    pub fn take_unshown(&mut self) -> Option<ClearFailure<Err>> {
        self.unshown.take()
    }

    fn tell(&mut self, ticket: ClearTicket, failure: ClearFailure<Err>, effects: &mut Vec<ClearEffect<R, D>>) {
        self.unshown = Some(failure);
        effects.push(ClearEffect::DeliverOutcome { asked_window: ticket.window });
    }

    /// Starts the clear of `level` pressed in `window`. Closes scoped admission immediately.
    pub fn press(
        &mut self,
        window: WindowId,
        level: ClearLevel,
        running: R,
        (now, at): (MonotonicInstant, Instant),
    ) -> Result<ClearEffect<R, D>, ClearError> {
        let within = u64::try_from(CLEAR_WITHIN.as_millis()).unwrap_or(u64::MAX);
        let generation = self.coordinator.begin(level, now, within)?;
        self.gate.begin_scope(level);
        self.unshown = None;
        let ticket = ClearTicket { window: Some(window), generation };
        let active = self.active.insert(ActiveClear::begin(ticket, level, at + CLEAR_WITHIN, Arc::new(running)));
        Ok(ClearEffect::Quiesce(active.quiesce(Duration::ZERO)))
    }

    pub fn wipe_queued(&mut self, ticket: ClearTicket, alone: Option<u64>) {
        if let Some(active) = self.active.as_mut().filter(|active| active.ticket == ticket) {
            active.wiped_at = alone;
        }
    }

    pub fn settle(&mut self, receipt: ClearReceipt<D, Err>, around: &Around, effects: &mut Vec<ClearEffect<R, D>>) {
        let ClearReceipt { ticket, ended } = receipt;
        let Some(active) = self.active.take_if(|active| active.ticket == ticket) else { return };
        match ended {
            StepEnded::Quiesced { unstopped } => self.quiesced(active, unstopped, around, effects),
            StepEnded::Passed { end, shown } => self.passed(active, end, shown, around, effects),
            StepEnded::Lost(error) => self.lost(active, error, around.at, effects),
        }
    }

    fn quiesced(
        &mut self,
        mut active: ActiveClear<R, Err>,
        step_unstopped: BTreeSet<ClearWriterKind>,
        around: &Around,
        effects: &mut Vec<ClearEffect<R, D>>,
    ) {
        if step_unstopped.is_empty() && !around.host_unstopped.is_empty() && around.at < active.until {
            effects.push(ClearEffect::Quiesce(active.quiesce(CLEAR_RECHECK)));
            self.active = Some(active);
            return;
        }
        let mut unstopped = step_unstopped.clone();
        unstopped.extend(&around.host_unstopped);
        let generation = active.ticket.generation;
        let sidecars_ok = step_unstopped.is_empty();
        let writers_ok = around.host_unstopped.is_empty();
        for (subsystem, drained) in [
            (ClearSubsystem::EngineSidecars, sidecars_ok),
            (ClearSubsystem::PackageStore, writers_ok),
            (ClearSubsystem::BackgroundWriters, writers_ok),
        ] {
            if !drained {
                self.coordinator.report_failed(generation, subsystem).ok();
                break;
            }
            self.coordinator.report_drained(generation, subsystem, around.now).ok();
        }
        let Ok(leave) = self.coordinator.authorize_wipe(generation) else {
            self.sync_gate_end();
            self.tell(active.ticket, self.not_stopped(unstopped), effects);
            return;
        };
        active.until = around.at + CLEAR_WITHIN;
        let (leaves, step) = active.first_wipe(leave);
        effects.extend(leaves);
        effects.push(ClearEffect::Wipe(step));
        self.active = Some(active);
    }

    fn not_stopped(&self, writers: BTreeSet<ClearWriterKind>) -> ClearFailure<Err> {
        if writers.is_empty() { self.phase_failure() } else { ClearFailure::NotStopped(writers) }
    }

    /// What is left goes at once, whether part of it is gone already or none; the loss is told in any case. While the
    /// thread still removes, as it may when the application ends, what comes of the clear stays unconfirmed.
    fn lost(
        &mut self,
        mut active: ActiveClear<R, Err>,
        error: Option<Err>,
        at: Instant,
        effects: &mut Vec<ClearEffect<R, D>>,
    ) {
        let Ok(leave) = take_held(&active.held) else {
            self.active = Some(active);
            return;
        };
        let Some(leave) = leave else {
            self.coordinator.report_failed(active.ticket.generation, ClearSubsystem::EngineSidecars).ok();
            self.sync_gate_end();
            let failure = error.map_or_else(|| self.phase_failure(), ClearFailure::Other);
            self.tell(active.ticket, failure, effects);
            return;
        };
        active.lost = Some(error.map_or_else(|| self.phase_failure(), ClearFailure::Other));
        active.held = Arc::new(Mutex::new(Some(leave)));
        active.is_here = true;
        let pass = ClearPass::after_a_lost_one(active.level, active.has_removed(), at);
        effects.push(ClearEffect::WipeHere(active.wipe(pass, Duration::ZERO)));
        self.active = Some(active);
    }

    fn passed(
        &mut self,
        mut active: ActiveClear<R, Err>,
        end: PassEnd,
        shown: Option<D>,
        around: &Around,
        effects: &mut Vec<ClearEffect<R, D>>,
    ) {
        match end {
            PassEnd::ForeignRoot => {
                self.finish(&active.held, Err(ClearAbortReason::WipeFailed));
                effects.push(ClearEffect::Return);
                self.tell(active.ticket, ClearFailure::ForeignRoot, effects);
            }
            PassEnd::Kept(writers) if !active.has_removed() => {
                if let Ok(Some(leave)) = take_held(&active.held) {
                    self.coordinator.stopped(leave, held_up_by(&writers)).ok();
                }
                self.sync_gate_end();
                effects.push(ClearEffect::Return);
                let failure = active.lost.unwrap_or_else(|| self.not_stopped(writers));
                self.tell(active.ticket, failure, effects);
            }
            PassEnd::Kept(_) => {
                active.stayed.data = true;
                self.end(active, shown, effects);
            }
            PassEnd::Removed(left) => {
                active.stayed = left;
                if active.level == ClearLevel::Data {
                    let is_alone = active.is_here
                        || (around.host_unstopped.is_empty()
                            && !around.terminals
                            && active.wiped_at == Some(around.submitted));
                    active.removed.store(true, Ordering::SeqCst);
                    if !is_alone && around.at < active.until {
                        effects.push(ClearEffect::Leave { again: true });
                        let pass = ClearPass::new(active.level, true, active.until);
                        effects.push(ClearEffect::Wipe(active.wipe(pass, CLEAR_RECHECK)));
                        self.active = Some(active);
                        return;
                    }
                    active.stayed.data |= !is_alone;
                    // Between the lost pass and this one the windows went on.
                    effects.extend(active.lost.is_some().then_some(ClearEffect::Leave { again: true }));
                }
                self.end(active, shown, effects);
            }
        }
    }

    fn end(&mut self, active: ActiveClear<R, Err>, shown: Option<D>, effects: &mut Vec<ClearEffect<R, D>>) {
        let ActiveClear { ticket, running, held, stayed, lost, .. } = active;
        let done = if lost.is_some() { Err(ClearAbortReason::WipeFailed) } else { clear_abort_reason(stayed) };
        let is_done = done.is_ok();
        let is_finished = self.finish(&held, done) && is_done;
        effects.push(ClearEffect::Show { shown, running });
        if !is_finished {
            let failure = match lost {
                Some(why) if stayed.is_empty() => why,
                Some(why) => ClearFailure::StayedAfter(Box::new(why), stayed),
                None if stayed.is_empty() => self.phase_failure(),
                None => ClearFailure::Stayed(stayed),
            };
            self.tell(ticket, failure, effects);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests;
