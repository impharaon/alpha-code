//! Host-code supervisor (writer `host-code-supervisor`): crash attribution, quarantine and the
//! sleep/wake grace window, mirroring `packages/ui-mac/src/main/host-code-supervisor.ts`.
//!
//! The supervisor owns every checkpoint; no timer inside a plugin is trusted. It is a pure state
//! machine over [`ClockPort`]: callers feed it engine and attempt events, act on the returned
//! [`SupervisorEvent`]s (stop a failed engine generation) and [record](HostCodeSupervisor::record) what became of
//! the attempts. Rules:
//!
//! * A crash while an attempt is still importing is attributed to that package with certainty
//!   and quarantines it at once, as does an explicit [`TripReason::ImportCrash`].
//! * A crash after the package became active counts toward a rolling window; reaching the
//!   threshold quarantines it with [`TripReason::RepeatedCrashThreshold`].
//! * A planned stop (restart, generation drain, user disable) never counts as a crash, and
//!   attempts stopped as collateral of another package's failure are planned stops too.
//! * An attempt the last run of the host left under way quarantines its package at once
//!   ([`TripReason::IncompleteStart`]): that run went without ending its engine.
//! * A quarantined package stays excluded from every later engine generation until the user
//!   re-enables it or a new version replaces it. What the old version does after that, in an engine that still has
//!   it, is not held against the new one. Installed for two it is two packages ([`PackageKey`]), as it is in the
//!   ledger: what the code of one did is not held against the other, nor does what lets one off let off the other.
//! * How an attempt went and what was tripped waits here until it is recorded, and counts from the start: only a host
//!   that goes before that finds the attempt under way. What ends a quarantine before that ends its trip as well.
//! * Code that does not return holds up everything of its engine, which gives no sign of life any more.
//!   Whoever looks after the engine ends it for that, and it counts here like a crash of the engine
//!   ([`TripReason::HeartbeatStall`]).
//! * While the system sleeps nothing is judged; after wake every deadline is extended past a
//!   grace window so a closed lid never looks like a stalled import. A host that did not look for as
//!   long as that window slept too, whether or not it was told.

use std::collections::{BTreeMap, HashMap, HashSet};

use codepuppy_contracts::entities::{EngineGeneration, HostCodeAttemptId};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::UtcTimestamp;

use crate::key::PackageKey;

/// Closed set of reasons a host-code attempt fails or a package is quarantined.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TripReason {
    ImportCrash,
    /// It could not be loaded as it calls itself by an id of the product.
    ReservedId,
    /// The host went while it was under way ([`HostCodeSupervisor::left_under_way`]).
    IncompleteStart,
    UncaughtException,
    SidecarUnexpectedExit,
    HandshakeTimeout,
    HeartbeatStall,
    RepeatedCrashThreshold,
}

/// Lifecycle of one attempt: `Importing → Active → Healthy`, ending in `PlannedStop` or
/// `Failed`. `Healthy` means the package survived the healthy period; its engine can still fail
/// afterwards, and such a failure is counted like any post-activation crash.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AttemptPhase {
    Importing,
    Active,
    Healthy,
    PlannedStop,
    Failed { trip_reason: TripReason },
}

impl AttemptPhase {
    pub const fn live(&self) -> bool {
        matches!(self, Self::Importing | Self::Active | Self::Healthy)
    }

    /// The code is in its engine.
    pub const fn runs(&self) -> bool {
        matches!(self, Self::Active | Self::Healthy)
    }
}

/// Whether a package may run in new engine generations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum QuarantineState {
    #[default]
    Clear,
    Tripped {
        reason: TripReason,
        tripped_at: UtcTimestamp,
        /// Crashes counted toward the trip.
        attempts: u32,
    },
}

/// Timing and threshold policy, in milliseconds. Defaults mirror `HOST_CODE_TIMING`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SupervisorPolicy {
    pub handshake_timeout_ms: i64,
    pub healthy_after_ms: i64,
    pub resume_grace_ms: i64,
    pub crash_window_ms: i64,
    pub crash_threshold: u32,
}

impl Default for SupervisorPolicy {
    fn default() -> Self {
        Self {
            handshake_timeout_ms: 60_000,
            healthy_after_ms: 60_000,
            resume_grace_ms: 30_000,
            crash_window_ms: 600_000,
            crash_threshold: 2,
        }
    }
}

/// Starts one attempt to load a package's host code in an engine generation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BeginAttempt {
    pub attempt_id: HostCodeAttemptId,
    pub package: PackageKey,
    pub generation: EngineGeneration,
    pub started_at: UtcTimestamp,
}

/// A failure observed by the composition root. `attempt: None` blames the whole generation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrashReport {
    pub generation: EngineGeneration,
    pub attempt: Option<HostCodeAttemptId>,
    pub reason: TripReason,
}

/// One attempt's record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttemptRecord {
    pub package: PackageKey,
    pub generation: EngineGeneration,
    pub phase: AttemptPhase,
    pub started_at: UtcTimestamp,
    pub import_deadline: UtcTimestamp,
    pub active_since: Option<UtcTimestamp>,
    /// Another version took the place of the one it loaded, which stays in its engine until that ends.
    pub is_replaced: bool,
    /// Its package was removed.
    is_removed: bool,
    /// The phase that is on record.
    recorded: AttemptPhase,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct GenerationRecord {
    /// Nothing is asked of one that does not run, or not yet.
    runs: bool,
    planned: bool,
    failed: Option<TripReason>,
}

/// A package that is held back, for the ledger to keep.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trip {
    pub package: PackageKey,
    pub reason: TripReason,
    pub at: UtcTimestamp,
    /// The loads of this package that failed with it.
    pub attempts: Vec<HostCodeAttemptId>,
}

/// What the ledger does not have yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unrecorded<'a> {
    Trip(&'a Trip),
    /// An attempt that was begun is in this phase now.
    Attempt(&'a HostCodeAttemptId, AttemptPhase),
}

/// What the caller must act on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SupervisorEvent {
    AttemptFailed {
        attempt: HostCodeAttemptId,
        package: PackageKey,
        reason: TripReason,
    },
    AttemptHealthy {
        attempt: HostCodeAttemptId,
    },
    /// The next runtime snapshot must exclude the package ([`HostCodeSupervisor::record`]).
    PackageQuarantined {
        package: PackageKey,
        state: QuarantineState,
    },
    /// Stop this engine generation and start a new one without quarantined packages. Said again with every look for as
    /// long as that engine runs.
    GenerationFailed {
        generation: EngineGeneration,
        reason: TripReason,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SupervisorError {
    #[error("the package is quarantined")]
    Quarantined,
    #[error("the engine generation is stopping or failed")]
    GenerationUnavailable,
    #[error("an attempt with this id already exists")]
    DuplicateAttempt,
    #[error("no such attempt")]
    UnknownAttempt,
    #[error("the attempt is not in a phase that allows this transition")]
    InvalidTransition,
    #[error("the package is not quarantined")]
    NotQuarantined,
}

fn after(at: UtcTimestamp, millis: i64) -> UtcTimestamp {
    at.checked_add_millis(millis).unwrap_or(UtcTimestamp::from_epoch_millis(i64::MAX))
}

fn later(left: UtcTimestamp, right: UtcTimestamp) -> UtcTimestamp {
    if left >= right { left } else { right }
}

/// Supervisor state. Single writer: callers serialise access.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostCodeSupervisor {
    policy: SupervisorPolicy,
    attempts: BTreeMap<HostCodeAttemptId, AttemptRecord>,
    generations: BTreeMap<EngineGeneration, GenerationRecord>,
    crashes: HashMap<PackageKey, Vec<UtcTimestamp>>,
    quarantine: HashMap<PackageKey, QuarantineState>,
    /// The trips that are not on record yet, in their order.
    unrecorded: Vec<Trip>,
    suspended: bool,
    /// When the host looked last ([`Self::look`]).
    looked_at: Option<UtcTimestamp>,
}

impl Default for HostCodeSupervisor {
    fn default() -> Self {
        Self::new(SupervisorPolicy::default())
    }
}

impl HostCodeSupervisor {
    pub fn new(mut policy: SupervisorPolicy) -> Self {
        policy.crash_threshold = policy.crash_threshold.max(1);
        Self {
            policy,
            attempts: BTreeMap::new(),
            generations: BTreeMap::new(),
            crashes: HashMap::new(),
            quarantine: HashMap::new(),
            unrecorded: Vec::new(),
            suspended: false,
            looked_at: None,
        }
    }

    /// Restores quarantines recorded in the ledger.
    pub fn with_quarantines(mut self, quarantines: impl IntoIterator<Item = (PackageKey, QuarantineState)>) -> Self {
        for (package, state) in quarantines {
            if matches!(state, QuarantineState::Tripped { .. }) {
                self.quarantine.insert(package, state);
            }
        }
        self
    }

    pub fn attempt(&self, id: &HostCodeAttemptId) -> Option<&AttemptRecord> {
        self.attempts.get(id)
    }

    pub fn quarantine_state(&self, package: &PackageKey) -> QuarantineState {
        self.quarantine.get(package).copied().unwrap_or_default()
    }

    /// Packages every new engine generation must leave out.
    pub fn excluded_packages(&self) -> HashSet<PackageKey> {
        self.quarantine.keys().cloned().collect()
    }

    /// Has `keep` record what is not on record yet, up to what it refuses: that and all after it is told again with the
    /// next call. The trips come first: with an attempt on record as failed and not the trip it led to, the next run of
    /// the host would load that code again. Returns whether a trip was recorded.
    pub fn record(&mut self, mut keep: impl FnMut(Unrecorded<'_>) -> bool) -> bool {
        let kept = self.unrecorded.iter().take_while(|trip| keep(Unrecorded::Trip(trip))).count();
        self.unrecorded.drain(..kept);
        if self.unrecorded.is_empty() {
            for (id, attempt) in self.attempts.iter_mut().filter(|(_, attempt)| attempt.phase != attempt.recorded) {
                if !keep(Unrecorded::Attempt(id, attempt.phase)) {
                    break;
                }
                attempt.recorded = attempt.phase;
            }
        }
        kept > 0
    }

    /// Whether everything is on record.
    pub fn is_recorded(&self) -> bool {
        self.unrecorded.is_empty() && self.attempts.values().all(|attempt| attempt.phase == attempt.recorded)
    }

    /// Whether the engine of `generation` has code of a package in it, or is loading some.
    pub fn runs_code(&self, generation: EngineGeneration) -> bool {
        self.attempts.values().any(|item| item.generation == generation && item.phase.live())
    }

    /// Records that an engine generation started.
    pub fn engine_started(&mut self, generation: EngineGeneration) {
        self.generations.entry(generation).or_insert(GenerationRecord { runs: true, ..GenerationRecord::default() });
    }

    /// Begins an attempt that is on record as importing. One that is refused ends as planned.
    pub fn begin_attempt(&mut self, command: BeginAttempt) -> Result<(), SupervisorError> {
        if self.attempts.contains_key(&command.attempt_id) {
            return Err(SupervisorError::DuplicateAttempt);
        }
        let begun = if self.quarantine.contains_key(&command.package) {
            Err(SupervisorError::Quarantined)
        } else {
            let generation = self.generations.entry(command.generation).or_default();
            if generation.planned || generation.failed.is_some() {
                Err(SupervisorError::GenerationUnavailable)
            } else {
                Ok(())
            }
        };
        self.import(command, if begun.is_ok() { AttemptPhase::Importing } else { AttemptPhase::PlannedStop });
        begun
    }

    fn import(&mut self, command: BeginAttempt, phase: AttemptPhase) {
        let import_deadline = after(command.started_at, self.policy.handshake_timeout_ms);
        self.attempts.insert(
            command.attempt_id,
            AttemptRecord {
                package: command.package,
                generation: command.generation,
                phase,
                started_at: command.started_at,
                import_deadline,
                active_since: None,
                is_replaced: false,
                is_removed: false,
                recorded: AttemptPhase::Importing,
            },
        );
    }

    /// The attempts the last run of the host left under way, importing or not healthy yet. Of an engine it has end the
    /// host says that this was planned ([`Self::planned_stop`]), so that run went without a word and nobody knows what
    /// broke: their packages are held back like one that breaks while it is imported.
    pub fn left_under_way(
        &mut self,
        attempts: impl IntoIterator<Item = BeginAttempt>,
        now: UtcTimestamp,
    ) -> Vec<SupervisorEvent> {
        let mut events = Vec::new();
        for left in attempts {
            let attempt = left.attempt_id.clone();
            self.import(left, AttemptPhase::Importing);
            self.fail_attempt(attempt, TripReason::IncompleteStart, now, &mut events);
        }
        events
    }

    /// The plugin finished importing and setting up: `Importing → Active`. Refused, it is not to stay in its engine:
    /// so is one whose package is gone, which ends as planned.
    pub fn import_settled(
        &mut self,
        attempt: &HostCodeAttemptId,
        clock: &dyn ClockPort,
    ) -> Result<(), SupervisorError> {
        let record = self.attempts.get_mut(attempt).ok_or(SupervisorError::UnknownAttempt)?;
        if record.phase != AttemptPhase::Importing {
            return Err(SupervisorError::InvalidTransition);
        }
        if record.is_removed {
            record.phase = AttemptPhase::PlannedStop;
            return Err(SupervisorError::InvalidTransition);
        }
        record.phase = AttemptPhase::Active;
        record.active_since = Some(clock.now_utc());
        Ok(())
    }

    /// A planned stop of a generation: every live attempt ends without penalty, and until it has stopped it begins no
    /// other, whether or not it had begun any so far.
    pub fn planned_stop(&mut self, generation: EngineGeneration) {
        self.generations.entry(generation).or_default().planned = true;
        for record in self.attempts.values_mut() {
            if record.generation == generation && record.phase.live() {
                record.phase = AttemptPhase::PlannedStop;
            }
        }
    }

    /// Applies one crash report. Reports for a planned or already failed generation are ignored.
    pub fn report_crash(&mut self, report: &CrashReport, clock: &dyn ClockPort) -> Vec<SupervisorEvent> {
        let now = clock.now_utc();
        let Some(generation) = self.generations.get(&report.generation).copied() else {
            return Vec::new();
        };
        if generation.planned || generation.failed.is_some() {
            return Vec::new();
        }
        let mut events = Vec::new();
        match &report.attempt {
            Some(attempt) => {
                let matches = self
                    .attempts
                    .get(attempt)
                    .is_some_and(|record| record.generation == report.generation && record.phase.live());
                if matches {
                    self.fail_attempt(attempt.clone(), report.reason, now, &mut events);
                }
            }
            None => self.fail_generation(report.generation, report.reason, now, &mut events),
        }
        events
    }

    /// The host looks at the packages in the engine that is `running`, and does so again and again.
    pub fn look(&mut self, running: Option<EngineGeneration>, clock: &dyn ClockPort) -> Vec<SupervisorEvent> {
        let now = clock.now_utc();
        let unseen = |before: UtcTimestamp| now.epoch_millis().saturating_sub(before.epoch_millis());
        if self.looked_at.replace(now).is_some_and(|before| unseen(before) >= self.policy.resume_grace_ms) {
            self.notify_system_wake(clock);
        }
        for (generation, record) in &mut self.generations {
            record.runs = running == Some(*generation);
        }
        let stays = self.generations.iter().filter(|(_, record)| record.runs && !record.planned);
        let mut events: Vec<_> = stays
            .filter_map(|(at, record)| Some((*at, record.failed?)))
            .map(|(generation, reason)| SupervisorEvent::GenerationFailed { generation, reason })
            .collect();
        events.extend(self.tick(clock));
        events
    }

    /// Evaluates the deadlines of the engine that runs. Nothing is judged while suspended; after wake every
    /// deadline already lies past the grace window (see [`Self::notify_system_wake`]).
    pub fn tick(&mut self, clock: &dyn ClockPort) -> Vec<SupervisorEvent> {
        let now = clock.now_utc();
        if self.suspended {
            return Vec::new();
        }
        let mut events = Vec::new();
        let generations: Vec<(EngineGeneration, GenerationRecord)> =
            self.generations.iter().map(|(generation, record)| (*generation, *record)).collect();
        for (generation, record) in generations {
            if record.planned || record.failed.is_some() || !record.runs {
                continue;
            }
            let stalled_imports: Vec<HostCodeAttemptId> = self
                .attempts
                .iter()
                .filter(|(_, item)| {
                    item.generation == generation
                        && item.phase == AttemptPhase::Importing
                        && now >= item.import_deadline
                })
                .map(|(id, _)| id.clone())
                .collect();
            if !stalled_imports.is_empty() {
                for attempt in stalled_imports {
                    self.fail_attempt(attempt, TripReason::HandshakeTimeout, now, &mut events);
                }
                self.stop_collateral(generation, TripReason::HandshakeTimeout, &mut events);
                continue;
            }
            for (id, item) in &mut self.attempts {
                if item.generation == generation
                    && item.phase == AttemptPhase::Active
                    && item.active_since.is_some_and(|since| now >= after(since, self.policy.healthy_after_ms))
                {
                    item.phase = AttemptPhase::Healthy;
                    events.push(SupervisorEvent::AttemptHealthy { attempt: id.clone() });
                }
            }
        }
        events
    }

    /// The system is going to sleep: stop judging deadlines.
    pub fn notify_system_sleep(&mut self) {
        self.suspended = true;
    }

    /// The system woke: resume judging after a grace window. Imports restart their handshake
    /// window, the healthy timer is measured from the end of the grace window.
    pub fn notify_system_wake(&mut self, clock: &dyn ClockPort) {
        let now = clock.now_utc();
        let grace = after(now, self.policy.resume_grace_ms);
        self.suspended = false;
        for record in self.attempts.values_mut() {
            match record.phase {
                AttemptPhase::Importing => {
                    record.import_deadline =
                        later(record.import_deadline, after(now, self.policy.handshake_timeout_ms));
                }
                AttemptPhase::Active => record.active_since = record.active_since.map(|since| later(since, grace)),
                _ => {}
            }
        }
    }

    /// The user explicitly re-enabled a quarantined package: clear the trip and its history.
    pub fn reenable(&mut self, package: &PackageKey) -> Result<(), SupervisorError> {
        self.quarantine.remove(package).ok_or(SupervisorError::NotQuarantined)?;
        self.forget_crashes(package);
        Ok(())
    }

    fn forget_crashes(&mut self, package: &PackageKey) {
        self.crashes.remove(package);
        self.unrecorded.retain(|trip| trip.package != *package);
    }

    /// A new version replaced the package: the old version's quarantine and history no longer apply, nor does what
    /// the old one still does in an engine that has it.
    pub fn package_upgraded(&mut self, package: &PackageKey) {
        self.quarantine.remove(package);
        self.forget_crashes(package);
        for record in self.attempts.values_mut().filter(|record| record.package == *package) {
            record.is_replaced = true;
        }
    }

    /// The package was removed. What its code still does in an engine that has it is held against nothing that is
    /// installed after that.
    pub fn package_removed(&mut self, package: &PackageKey) {
        self.package_upgraded(package);
        for record in self.attempts.values_mut().filter(|record| record.package == *package) {
            record.is_removed = true;
        }
    }

    fn fail_generation(
        &mut self,
        generation: EngineGeneration,
        reason: TripReason,
        now: UtcTimestamp,
        events: &mut Vec<SupervisorEvent>,
    ) {
        let live: Vec<HostCodeAttemptId> = self
            .attempts
            .iter()
            .filter(|(_, item)| item.generation == generation && item.phase.live())
            .map(|(id, _)| id.clone())
            .collect();
        for attempt in live {
            self.fail_attempt(attempt, reason, now, events);
        }
        if let Some(record) = self.generations.get_mut(&generation) {
            record.failed = Some(reason);
        }
        events.push(SupervisorEvent::GenerationFailed { generation, reason });
    }

    /// The generation is stopped because of another attempt: the remaining live attempts end as
    /// planned stops and are never counted against their packages.
    fn stop_collateral(&mut self, generation: EngineGeneration, reason: TripReason, events: &mut Vec<SupervisorEvent>) {
        for record in self.attempts.values_mut() {
            if record.generation == generation && record.phase.live() {
                record.phase = AttemptPhase::PlannedStop;
            }
        }
        if let Some(record) = self.generations.get_mut(&generation) {
            record.failed = Some(reason);
        }
        events.push(SupervisorEvent::GenerationFailed { generation, reason });
    }

    fn fail_attempt(
        &mut self,
        attempt: HostCodeAttemptId,
        reason: TripReason,
        now: UtcTimestamp,
        events: &mut Vec<SupervisorEvent>,
    ) {
        let Some(record) = self.attempts.get_mut(&attempt) else {
            return;
        };
        let importing = record.phase == AttemptPhase::Importing;
        record.phase = AttemptPhase::Failed { trip_reason: reason };
        let (package, is_replaced) = (record.package.clone(), record.is_replaced);
        events.push(SupervisorEvent::AttemptFailed { attempt: attempt.clone(), package: package.clone(), reason });
        if is_replaced {
            return;
        }
        if self.quarantine.contains_key(&package) {
            if let Some(trip) = self.unrecorded.iter_mut().find(|trip| trip.package == package) {
                trip.attempts.push(attempt);
            }
            return;
        }
        let tripped = if importing || matches!(reason, TripReason::ImportCrash | TripReason::ReservedId) {
            self.crashes.remove(&package);
            Some((reason, 1))
        } else {
            let window_start = now.epoch_millis().saturating_sub(self.policy.crash_window_ms);
            let history = self.crashes.entry(package.clone()).or_default();
            history.retain(|at| at.epoch_millis() > window_start);
            history.push(now);
            let count = u32::try_from(history.len()).unwrap_or(u32::MAX);
            (count >= self.policy.crash_threshold).then(|| {
                self.crashes.remove(&package);
                (TripReason::RepeatedCrashThreshold, count)
            })
        };
        if let Some((reason, attempts)) = tripped {
            let state = QuarantineState::Tripped { reason, tripped_at: now, attempts };
            self.unrecorded.push(Trip { package: package.clone(), reason, at: now, attempts: vec![attempt] });
            self.quarantine.insert(package.clone(), state);
            events.push(SupervisorEvent::PackageQuarantined { package, state });
        }
    }
}

#[cfg(test)]
mod tests;
