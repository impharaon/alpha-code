//! Unified state and scoped writer gate for one-click data and credentials clear.
//!
//! [`DataClearState`] holds a clear from the user's press (or programmatic `begin_direct`) until a
//! settings window has shown its outcome: the clear's [`ClearLevel`] scope, the [`ClearGate`] where
//! every background writer registers its [`ClearWriterKind`] and scope, one deadline for stopping
//! them, the set of [`ClearPart`]s not yet confirmed gone across retry passes, and any unshown
//! [`ClearFailure`] waiting for a settings window.

mod pass;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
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
/// Grace period for terminals once a data clear closed them.
pub const TERMINALS_WITHIN: Duration = Duration::from_secs(3);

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

    pub fn from_set(parts: &BTreeSet<ClearPart>) -> Self {
        Self {
            data: parts.contains(&ClearPart::Data),
            credentials: parts.contains(&ClearPart::Credentials),
            connectors: parts.contains(&ClearPart::Connectors),
            wallet: parts.contains(&ClearPart::Wallet),
            wakes: parts.contains(&ClearPart::Wakes),
        }
    }

    pub fn to_set(self) -> BTreeSet<ClearPart> {
        self.parts().into_iter().collect()
    }
}

/// Abort reason for [`DataClearCoordinator`]: `WakesLeft` holds only when data, credentials,
/// connectors and wallets all went.
pub const fn clear_abort_reason(left: ClearLeftBehind) -> Result<(), ClearAbortReason> {
    if left.is_empty() {
        Ok(())
    } else if !left.data && !left.credentials && !left.connectors && !left.wallet && left.wakes {
        Err(ClearAbortReason::WakesLeft)
    } else {
        Err(ClearAbortReason::WipeFailed)
    }
}

/// Converts a boolean removal flag to a [`ClearAbortReason`] result.
pub const fn went(is_gone: bool) -> Result<(), ClearAbortReason> {
    if is_gone { Ok(()) } else { Err(ClearAbortReason::WipeFailed) }
}

/// Takes the held [`WipeAuthorization`] out of `held` once.
pub fn take_held(held: &HeldWipe) -> Option<WipeAuthorization> {
    held.lock().unwrap_or_else(PoisonError::into_inner).take()
}

/// Typed failure of a clear, kept in [`DataClearState`] until a settings window shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClearFailure<Err> {
    /// Another directory stood at the data root path; nothing was deleted.
    ForeignRoot,
    /// Nothing was deleted because these writers did not stop within the deadline.
    NotStopped(BTreeSet<ClearWriterKind>),
    /// Deletion ran, and these parts stayed behind on this computer.
    Stayed(ClearLeftBehind),
    /// Coordinator aborted without specific writers or parts named.
    StoppedAt(ClearAbortReason),
    /// Worker or submission failure outside the clear itself.
    Other(Err),
}

/// Ticket identifying one pressed clear attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClearTicket {
    pub window: WindowId,
    pub generation: ClearGeneration,
}

impl ClearTicket {
    pub const fn window(self) -> WindowId {
        self.window
    }

    pub const fn lost<D, X, Err>(self, err: Option<Err>) -> ClearReceipt<D, X, Err> {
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

/// Background wipe step requested by [`DataClearState`].
pub struct WipeStep<R> {
    pub ticket: ClearTicket,
    pub level: ClearLevel,
    pub again: bool,
    pub until: Instant,
    pub pause: Duration,
    pub running: Arc<R>,
    pub held: HeldWipe,
}

/// Outcome of a credentials-only clear.
pub struct ForgottenOutcome<X> {
    pub account: bool,
    pub connectors: bool,
    pub wallets: bool,
    pub extensions: X,
}

impl<X> ForgottenOutcome<X> {
    pub const fn stays(&self) -> Option<ClearLeftBehind> {
        let left = ClearLeftBehind {
            data: false,
            credentials: !self.account,
            connectors: !self.connectors,
            wallet: !self.wallets,
            wakes: false,
        };
        if left.is_empty() { None } else { Some(left) }
    }
}

/// Outcome of emptying the data root.
pub struct EmptiedOutcome<D> {
    pub foreign_root: bool,
    pub data_gone: bool,
    pub connectors_gone: bool,
    pub wallets_gone: bool,
    pub wakes_gone: bool,
    pub domains: Option<D>,
}

/// How one background step of a pressed clear ended.
pub enum StepEnded<D, X, Err> {
    Quiesced { unstopped: BTreeSet<ClearWriterKind> },
    Kept { subsystem: ClearSubsystem, unstopped: BTreeSet<ClearWriterKind>, domains: Option<D> },
    Forgotten(Box<ForgottenOutcome<X>>),
    Wiped { credentials_gone: bool, emptied: EmptiedOutcome<D> },
    Lost(Option<Err>),
}

/// Receipt delivered back to [`DataClearState::settle`].
pub struct ClearReceipt<D, X, Err> {
    pub ticket: ClearTicket,
    pub ended: StepEnded<D, X, Err>,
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
pub enum ClearEffect<R, D, X> {
    Quiesce(QuiesceStep<R>),
    Leave { again: bool },
    Return,
    Wipe(WipeStep<R>),
    WipeHere { leave: WipeAuthorization, running: Arc<R> },
    ShowExtensions(X),
    Show { domains: Option<D>, running: Arc<R> },
    DeliverOutcome { asked_window: WindowId },
}

struct ActiveClear<R> {
    window: WindowId,
    generation: ClearGeneration,
    level: ClearLevel,
    until: Instant,
    running: Arc<R>,
    held: HeldWipe,
    is_emptied: bool,
    wiped_at: Option<u64>,
    stayed: BTreeSet<ClearPart>,
}

impl<R> ActiveClear<R> {
    const fn ticket(&self) -> ClearTicket {
        ClearTicket { window: self.window, generation: self.generation }
    }
}

fn make_quiesce<R, D, X>(active: &ActiveClear<R>, pause: Duration) -> ClearEffect<R, D, X> {
    ClearEffect::Quiesce(QuiesceStep {
        ticket: active.ticket(),
        level: active.level,
        running: Arc::clone(&active.running),
        until: active.until,
        pause,
    })
}

fn make_wipe<R, D, X>(active: &ActiveClear<R>, pause: Duration) -> ClearEffect<R, D, X> {
    ClearEffect::Wipe(WipeStep {
        ticket: active.ticket(),
        level: active.level,
        again: active.is_emptied,
        until: active.until,
        pause,
        running: Arc::clone(&active.running),
        held: Arc::clone(&active.held),
    })
}

fn sync_part(stayed: &mut BTreeSet<ClearPart>, part: ClearPart, is_gone: bool) {
    if is_gone {
        stayed.remove(&part);
    } else {
        stayed.insert(part);
    }
}

/// Single owner of a clear's lifecycle, scoped writer gate, deadline, stayed-parts set, and
/// unshown window outcome.
pub struct DataClearState<R, D, X, Err> {
    coordinator: DataClearCoordinator,
    gate: Arc<ClearGate>,
    active: Option<ActiveClear<R>>,
    direct_until: Option<Instant>,
    unshown: Option<ClearFailure<Err>>,
    _phantom: std::marker::PhantomData<(D, X)>,
}

impl<R, D, X, Err> Default for DataClearState<R, D, X, Err> {
    fn default() -> Self {
        Self::new()
    }
}

impl<R, D, X, Err> DataClearState<R, D, X, Err> {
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

    pub const fn direct_deadline(&self) -> Option<Instant> {
        self.direct_until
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

    pub fn authorize_direct(
        &mut self,
        generation: ClearGeneration,
        now: MonotonicInstant,
    ) -> Result<WipeAuthorization, ClearError> {
        self.coordinator.check_deadline(now);
        let authorized = self.coordinator.authorize_wipe(generation);
        self.sync_gate_end();
        authorized
    }

    pub fn stopped_direct(
        &mut self,
        leave: WipeAuthorization,
        subsystem: ClearSubsystem,
    ) -> Result<ClearPhase, ClearError> {
        let phase = self.coordinator.stopped(leave, subsystem).cloned();
        self.sync_gate_end();
        phase
    }

    pub fn finish(
        &mut self,
        leave: WipeAuthorization,
        done: Result<(), ClearAbortReason>,
    ) -> Result<ClearPhase, ClearError> {
        let phase = self.coordinator.finish(leave, done).cloned();
        self.sync_gate_end();
        phase
    }

    pub fn phase_failure(&self) -> ClearFailure<Err> {
        let reason = match self.phase() {
            ClearPhase::Aborted { reason, .. } => reason.clone(),
            _ => ClearAbortReason::Cancelled,
        };
        ClearFailure::StoppedAt(reason)
    }

    pub const fn has_unshown(&self) -> bool {
        self.unshown.is_some()
    }

    pub fn take_unshown(&mut self) -> Option<ClearFailure<Err>> {
        self.unshown.take()
    }

    pub fn record_unshown(&mut self, failure: ClearFailure<Err>) {
        self.unshown = Some(failure);
    }

    /// Starts the clear of `level` pressed in `window`. Closes scoped admission immediately.
    pub fn press(
        &mut self,
        window: WindowId,
        level: ClearLevel,
        running: R,
        (now, at): (MonotonicInstant, Instant),
    ) -> Result<ClearEffect<R, D, X>, ClearError> {
        let within = u64::try_from(CLEAR_WITHIN.as_millis()).unwrap_or(u64::MAX);
        let generation = self.coordinator.begin(level, now, within)?;
        self.gate.begin_scope(level);
        self.unshown = None;
        let active = self.active.insert(ActiveClear {
            window,
            generation,
            level,
            until: at + CLEAR_WITHIN,
            running: Arc::new(running),
            held: HeldWipe::default(),
            is_emptied: false,
            wiped_at: None,
            stayed: BTreeSet::new(),
        });
        Ok(make_quiesce(active, Duration::ZERO))
    }

    pub fn wipe_queued(&mut self, ticket: ClearTicket, alone: Option<u64>) {
        if let Some(active) = self.active.as_mut().filter(|active| active.ticket() == ticket) {
            active.wiped_at = alone;
        }
    }

    pub fn settle(
        &mut self,
        receipt: ClearReceipt<D, X, Err>,
        around: &Around,
        effects: &mut Vec<ClearEffect<R, D, X>>,
    ) {
        let ClearReceipt { ticket, ended } = receipt;
        let Some(mut active) = self.active.take_if(|active| active.ticket() == ticket) else { return };
        match ended {
            StepEnded::Quiesced { unstopped } => self.quiesced(active, unstopped, around, effects),
            StepEnded::Kept { domains, .. } if active.is_emptied => {
                active.stayed.insert(ClearPart::Data);
                let left = ClearLeftBehind::from_set(&active.stayed);
                self.end(active, Err(ClearAbortReason::WipeFailed), Some(ClearFailure::Stayed(left)), domains, effects);
            }
            StepEnded::Kept { subsystem, unstopped, .. } => {
                if let Some(leave) = take_held(&active.held) {
                    self.coordinator.stopped(leave, subsystem).ok();
                }
                self.sync_gate_end();
                let failure =
                    if unstopped.is_empty() { self.phase_failure() } else { ClearFailure::NotStopped(unstopped) };
                self.unshown = Some(failure);
                effects.extend([ClearEffect::Return, ClearEffect::DeliverOutcome { asked_window: ticket.window }]);
            }
            StepEnded::Forgotten(forgotten) => {
                let stays = forgotten.stays();
                effects.push(ClearEffect::ShowExtensions(forgotten.extensions));
                self.end(active, went(stays.is_none()), stays.map(ClearFailure::Stayed), None, effects);
            }
            StepEnded::Wiped { credentials_gone, emptied } => {
                self.emptied(active, credentials_gone, emptied, around, effects);
            }
            StepEnded::Lost(error) => {
                match take_held(&active.held) {
                    Some(leave) => effects.push(ClearEffect::WipeHere { leave, running: active.running }),
                    None => {
                        self.coordinator.report_failed(ticket.generation, ClearSubsystem::EngineSidecars).ok();
                    }
                }
                self.sync_gate_end();
                self.unshown = Some(error.map_or_else(|| self.phase_failure(), ClearFailure::Other));
                effects.push(ClearEffect::DeliverOutcome { asked_window: ticket.window });
            }
        }
    }

    fn quiesced(
        &mut self,
        mut active: ActiveClear<R>,
        step_unstopped: BTreeSet<ClearWriterKind>,
        around: &Around,
        effects: &mut Vec<ClearEffect<R, D, X>>,
    ) {
        if step_unstopped.is_empty() && !around.host_unstopped.is_empty() && around.at < active.until {
            effects.push(make_quiesce(&active, CLEAR_RECHECK));
            self.active = Some(active);
            return;
        }
        let mut unstopped = step_unstopped.clone();
        unstopped.extend(&around.host_unstopped);
        let generation = active.generation;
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
            self.unshown =
                Some(if unstopped.is_empty() { self.phase_failure() } else { ClearFailure::NotStopped(unstopped) });
            effects.push(ClearEffect::DeliverOutcome { asked_window: active.window });
            return;
        };
        active.until = around.at + CLEAR_WITHIN;
        active.held = Arc::new(Mutex::new(Some(leave)));
        if active.level == ClearLevel::Data {
            effects.push(ClearEffect::Leave { again: false });
        }
        effects.push(make_wipe(&active, Duration::ZERO));
        self.active = Some(active);
    }

    fn emptied(
        &mut self,
        mut active: ActiveClear<R>,
        credentials_gone: bool,
        emptied: EmptiedOutcome<D>,
        around: &Around,
        effects: &mut Vec<ClearEffect<R, D, X>>,
    ) {
        if emptied.foreign_root {
            if let Some(leave) = take_held(&active.held) {
                let _ = self.finish(leave, Err(ClearAbortReason::WipeFailed));
            } else {
                self.sync_gate_end();
            }
            self.unshown = Some(ClearFailure::ForeignRoot);
            effects.extend([ClearEffect::Return, ClearEffect::DeliverOutcome { asked_window: active.window }]);
            return;
        }
        sync_part(&mut active.stayed, ClearPart::Data, emptied.data_gone);
        sync_part(&mut active.stayed, ClearPart::Credentials, credentials_gone);
        sync_part(&mut active.stayed, ClearPart::Connectors, emptied.connectors_gone);
        sync_part(&mut active.stayed, ClearPart::Wallet, emptied.wallets_gone);
        sync_part(&mut active.stayed, ClearPart::Wakes, emptied.wakes_gone);

        let alone = around.host_unstopped.is_empty() && !around.terminals && active.wiped_at == Some(around.submitted);
        active.is_emptied = true;
        if !alone && around.at < active.until {
            effects.push(ClearEffect::Leave { again: true });
            effects.push(make_wipe(&active, CLEAR_RECHECK));
            self.active = Some(active);
            return;
        }
        if !alone {
            active.stayed.insert(ClearPart::Data);
        }
        let left = ClearLeftBehind::from_set(&active.stayed);
        let failure = (!left.is_empty()).then_some(ClearFailure::Stayed(left));
        self.end(active, clear_abort_reason(left), failure, emptied.domains, effects);
    }

    fn end(
        &mut self,
        active: ActiveClear<R>,
        done: Result<(), ClearAbortReason>,
        failure: Option<ClearFailure<Err>>,
        domains: Option<D>,
        effects: &mut Vec<ClearEffect<R, D, X>>,
    ) {
        let finished_ok = done.is_ok() & take_held(&active.held).is_some_and(|leave| self.finish(leave, done).is_ok());
        self.sync_gate_end();
        effects.push(ClearEffect::Show { domains, running: active.running });
        if !finished_ok {
            self.unshown = Some(failure.unwrap_or_else(|| self.phase_failure()));
            effects.push(ClearEffect::DeliverOutcome { asked_window: active.window });
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests;
