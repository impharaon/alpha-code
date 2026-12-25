//! Host-code supervisor (writer `host-code-supervisor`): crash attribution, quarantine and the
//! sleep/wake grace window, mirroring `packages/ui-mac/src/main/host-code-supervisor.ts`.
//!
//! The supervisor owns every checkpoint; no timer inside a plugin is trusted. It is a pure state
//! machine over [`ClockPort`]: callers feed it engine and attempt events and act on the returned
//! [`SupervisorEvent`]s (persist a quarantine, stop a failed engine generation). Rules:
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
//!   re-enables it or a new version replaces it.
//! * Code that does not return holds up everything of its engine, which gives no sign of life any more.
//!   After a while that counts like a crash of the engine. Only an engine the host runs is judged so.
//! * While the system sleeps nothing is judged; after wake every deadline is extended past a
//!   grace window so a closed lid never looks like a stalled import or a lost heartbeat. A host that
//!   did not look for as long as an engine may be silent slept too, whether or not it was told.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{EngineGeneration, HostCodeAttemptId, PackageId};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::UtcTimestamp;

/// Closed set of reasons a host-code attempt fails or a package is quarantined.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TripReason {
    ImportCrash,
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
    pub heartbeat_stall_ms: i64,
    pub healthy_after_ms: i64,
    pub resume_grace_ms: i64,
    pub crash_window_ms: i64,
    pub crash_threshold: u32,
}

impl Default for SupervisorPolicy {
    fn default() -> Self {
        Self {
            handshake_timeout_ms: 60_000,
            heartbeat_stall_ms: 30_000,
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
    pub package_id: PackageId,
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
    pub package: PackageId,
    pub generation: EngineGeneration,
    pub phase: AttemptPhase,
    pub started_at: UtcTimestamp,
    pub import_deadline: UtcTimestamp,
    pub active_since: Option<UtcTimestamp>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct GenerationRecord {
    last_heartbeat: UtcTimestamp,
    /// How often it gave a sign of life by the last look; none for one that does not run, or not yet.
    beats: Option<u64>,
    planned: bool,
    failed: bool,
}

/// What the caller must act on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SupervisorEvent {
    AttemptFailed {
        attempt: HostCodeAttemptId,
        package: PackageId,
        reason: TripReason,
    },
    AttemptHealthy {
        attempt: HostCodeAttemptId,
    },
    /// Persist this quarantine; the next runtime snapshot must exclude the package.
    PackageQuarantined {
        package: PackageId,
        state: QuarantineState,
    },
    /// Stop this engine generation and start a new one without quarantined packages.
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
    crashes: BTreeMap<PackageId, Vec<UtcTimestamp>>,
    quarantine: BTreeMap<PackageId, QuarantineState>,
    suspended: bool,
    grace_until: Option<UtcTimestamp>,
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
            crashes: BTreeMap::new(),
            quarantine: BTreeMap::new(),
            suspended: false,
            grace_until: None,
            looked_at: None,
        }
    }

    /// Restores quarantines recorded in the ledger.
    pub fn with_quarantines(mut self, quarantines: impl IntoIterator<Item = (PackageId, QuarantineState)>) -> Self {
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

    pub fn quarantine_state(&self, package: &PackageId) -> QuarantineState {
        self.quarantine.get(package).copied().unwrap_or_default()
    }

    /// Packages every new engine generation must leave out.
    pub fn excluded_packages(&self) -> BTreeSet<PackageId> {
        self.quarantine.keys().cloned().collect()
    }

    /// Records that an engine generation started; its heartbeat clock starts now.
    pub fn engine_started(&mut self, generation: EngineGeneration, clock: &dyn ClockPort) {
        let now = clock.now_utc();
        self.generations.entry(generation).or_insert(GenerationRecord {
            last_heartbeat: now,
            beats: Some(0),
            planned: false,
            failed: false,
        });
    }

    pub fn begin_attempt(&mut self, command: BeginAttempt) -> Result<(), SupervisorError> {
        if self.quarantine.contains_key(&command.package_id) {
            return Err(SupervisorError::Quarantined);
        }
        if self.attempts.contains_key(&command.attempt_id) {
            return Err(SupervisorError::DuplicateAttempt);
        }
        let generation = self.generations.entry(command.generation).or_insert(GenerationRecord {
            last_heartbeat: command.started_at,
            beats: None,
            planned: false,
            failed: false,
        });
        if generation.planned || generation.failed {
            return Err(SupervisorError::GenerationUnavailable);
        }
        self.import(command);
        Ok(())
    }

    fn import(&mut self, command: BeginAttempt) {
        let import_deadline = after(command.started_at, self.policy.handshake_timeout_ms);
        self.attempts.insert(
            command.attempt_id,
            AttemptRecord {
                package: command.package_id,
                generation: command.generation,
                phase: AttemptPhase::Importing,
                started_at: command.started_at,
                import_deadline,
                active_since: None,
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
            self.import(left);
            self.fail_attempt(attempt, TripReason::IncompleteStart, now, &mut events);
        }
        events
    }

    /// The plugin finished importing and setting up: `Importing → Active`.
    pub fn import_settled(
        &mut self,
        attempt: &HostCodeAttemptId,
        clock: &dyn ClockPort,
    ) -> Result<(), SupervisorError> {
        let record = self.attempts.get_mut(attempt).ok_or(SupervisorError::UnknownAttempt)?;
        if record.phase != AttemptPhase::Importing {
            return Err(SupervisorError::InvalidTransition);
        }
        record.phase = AttemptPhase::Active;
        record.active_since = Some(clock.now_utc());
        Ok(())
    }

    /// An engine heartbeat. During the grace window the heartbeat basis stays at its end.
    pub fn heartbeat(&mut self, generation: EngineGeneration, clock: &dyn ClockPort) {
        if self.suspended {
            return;
        }
        let now = clock.now_utc();
        let basis = self.grace_until.map_or(now, |grace| later(now, grace));
        if let Some(record) = self.generations.get_mut(&generation)
            && !record.planned
            && !record.failed
        {
            record.last_heartbeat = basis;
        }
    }

    /// A planned stop of a generation: every live attempt ends without penalty, and until it has stopped it begins no
    /// other, whether or not it had begun any so far.
    pub fn planned_stop(&mut self, generation: EngineGeneration) {
        let unknown = GenerationRecord {
            last_heartbeat: UtcTimestamp::from_epoch_millis(0),
            beats: None,
            planned: true,
            failed: false,
        };
        self.generations.entry(generation).or_insert(unknown).planned = true;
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
        if generation.planned || generation.failed {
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

    /// The host looks at the engines that run, each with how often it gave a sign of life so far, and does so
    /// again and again. One that it looks at for the first time has lived until now.
    pub fn look(&mut self, engines: &BTreeMap<EngineGeneration, u64>, clock: &dyn ClockPort) -> Vec<SupervisorEvent> {
        let now = clock.now_utc();
        let unseen = |before: UtcTimestamp| now.epoch_millis().saturating_sub(before.epoch_millis());
        if self.looked_at.replace(now).is_some_and(|before| unseen(before) >= self.policy.heartbeat_stall_ms) {
            self.notify_system_wake(clock);
        }
        let mut alive = Vec::new();
        for (generation, record) in &mut self.generations {
            let beats = engines.get(generation).copied();
            if beats.is_some() && beats != record.beats {
                alive.push(*generation);
            }
            record.beats = beats;
        }
        for generation in alive {
            self.heartbeat(generation, clock);
        }
        self.tick(clock)
    }

    /// Evaluates the deadlines of the engines that run. Nothing is judged while suspended; after wake every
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
            if record.planned || record.failed || record.beats.is_none() {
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
            let has_code = self.attempts.values().any(|item| item.generation == generation && item.phase.live());
            let silence = now.epoch_millis().saturating_sub(record.last_heartbeat.epoch_millis());
            if has_code && silence >= self.policy.heartbeat_stall_ms {
                self.fail_generation(generation, TripReason::HeartbeatStall, now, &mut events);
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
    /// window, heartbeats and the healthy timer are measured from the end of the grace window.
    pub fn notify_system_wake(&mut self, clock: &dyn ClockPort) {
        let now = clock.now_utc();
        let grace = after(now, self.policy.resume_grace_ms);
        self.suspended = false;
        self.grace_until = Some(grace);
        for record in self.generations.values_mut() {
            record.last_heartbeat = later(record.last_heartbeat, grace);
        }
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
    pub fn reenable(&mut self, package: &PackageId) -> Result<(), SupervisorError> {
        self.quarantine.remove(package).ok_or(SupervisorError::NotQuarantined)?;
        self.crashes.remove(package);
        Ok(())
    }

    /// A new version replaced the package: the old version's quarantine and history no longer apply.
    pub fn package_upgraded(&mut self, package: &PackageId) {
        self.quarantine.remove(package);
        self.crashes.remove(package);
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
            record.failed = true;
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
            record.failed = true;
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
        let package = record.package.clone();
        events.push(SupervisorEvent::AttemptFailed { attempt, package: package.clone(), reason });
        if self.quarantine.contains_key(&package) {
            return;
        }
        let state = if importing || reason == TripReason::ImportCrash {
            self.crashes.remove(&package);
            Some(QuarantineState::Tripped { reason, tripped_at: now, attempts: 1 })
        } else {
            let window_start = now.epoch_millis().saturating_sub(self.policy.crash_window_ms);
            let history = self.crashes.entry(package.clone()).or_default();
            history.retain(|at| at.epoch_millis() > window_start);
            history.push(now);
            let count = u32::try_from(history.len()).unwrap_or(u32::MAX);
            (count >= self.policy.crash_threshold).then(|| {
                self.crashes.remove(&package);
                QuarantineState::Tripped {
                    reason: TripReason::RepeatedCrashThreshold,
                    tripped_at: now,
                    attempts: count,
                }
            })
        };
        if let Some(state) = state {
            self.quarantine.insert(package.clone(), state);
            events.push(SupervisorEvent::PackageQuarantined { package, state });
        }
    }
}

#[cfg(test)]
mod tests;
