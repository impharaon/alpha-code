//! The code of the installed packages in the engines: which of it one may load, how each load went, and what a
//! package whose code broke an engine is kept from.

use super::*;

impl ExtensionsHost {
    /// Records the quarantines the ledger does not hold yet, republishing after each.
    pub(super) fn save_quarantines(&mut self, at: UtcTimestamp) -> Result<(), CustomizationError> {
        while let Some(quarantine) = self.unsaved.first().cloned() {
            let committed = self.db(at)?.record_host_code_quarantine_tx(&quarantine)?;
            self.unsaved.remove(0);
            self.settle(committed, at)?;
        }
        Ok(())
    }

    /// Starts one host-code load attempt of a package.
    pub fn begin_host_code(&mut self, attempt: BeginAttempt) -> Result<(), CustomizationError> {
        self.observe(attempt.started_at);
        Ok(self.supervisor.begin_attempt(attempt)?)
    }

    /// Committed rows of `package` that carry host code, the rows a quarantine applies to.
    fn host_code_keys(&self, package: &PackageId) -> Vec<PackageKey> {
        self.committed
            .packages
            .iter()
            .filter(|row| {
                &row.key.id == package
                    && row.components.iter().any(|component| component.kind == LedgerComponentKind::HostPlugin)
            })
            .map(|row| row.key.clone())
            .collect()
    }

    /// A host-code crash the engine adapter observed; repeated crashes quarantine the package. A
    /// quarantine is recorded in the ledger and the snapshot republished at once, so the engine
    /// stops loading the package now and after a restart.
    pub fn host_code_crashed(&mut self, report: &CrashReport, clock: &dyn ClockPort) -> Vec<SupervisorEvent> {
        self.record_crash(report, clock, None)
    }

    /// The host has the engine of `generation` end: that is how the loads end that are still in it.
    pub(in crate::application) fn host_code_let_go(&mut self, generation: EngineGeneration) {
        self.supervisor.planned_stop(generation);
        self.end_loads_of(generation);
    }

    /// Records that the loads the engine of `generation` still has end with it as planned.
    fn end_loads_of(&mut self, generation: EngineGeneration) {
        let of_it = self.attempts.iter().filter(|(_, load)| load.generation == generation);
        let loads: Vec<HostCodeAttemptId> = of_it.map(|(load, _)| load.clone()).collect();
        for load in loads {
            self.record_phase(&load, HostCodePhase::PlannedStop).ok();
        }
    }

    /// The computer goes to sleep: the code of a package is not held to what it does not do meanwhile.
    pub fn system_sleeps(&mut self) {
        self.supervisor.notify_system_sleep();
    }

    /// The computer woke, and the code of the packages has some time to find its feet.
    pub fn system_woke(&mut self, clock: &dyn ClockPort) {
        self.supervisor.notify_system_wake(clock);
    }

    /// What the supervisor makes of the code of the packages in the engine that is `running`. It is for
    /// [`Self::record`] to keep, which needs the disk.
    pub(in crate::application) fn look_at_code(
        &mut self,
        running: Option<EngineGeneration>,
        clock: &dyn ClockPort,
    ) -> Vec<SupervisorEvent> {
        self.supervisor.look(running, clock)
    }

    /// Whether the engine of `generation` has code of a package in it.
    pub(in crate::application) fn runs_code(&self, generation: EngineGeneration) -> bool {
        self.supervisor.runs_code(generation)
    }

    /// [`Self::host_code_crashed`], recorded as `reason` when the engine named it itself.
    fn record_crash(
        &mut self,
        report: &CrashReport,
        clock: &dyn ClockPort,
        reason_given: Option<HostCodeTripReason>,
    ) -> Vec<SupervisorEvent> {
        let events = self.supervisor.report_crash(report, clock);
        self.record(&events, clock.now_utc(), reason_given);
        events
    }

    /// Records what the supervisor found `at` that time.
    pub(in crate::application) fn record(
        &mut self,
        events: &[SupervisorEvent],
        at: UtcTimestamp,
        reason_given: Option<HostCodeTripReason>,
    ) {
        self.observe(at);
        for event in events {
            match event {
                SupervisorEvent::AttemptFailed { attempt, .. } => {
                    self.record_phase(attempt, HostCodePhase::Failed).ok();
                }
                SupervisorEvent::AttemptHealthy { attempt } => {
                    self.record_phase(attempt, HostCodePhase::Healthy).ok();
                }
                // It ends for one of them, and so do the others that are in it.
                SupervisorEvent::GenerationFailed { generation, .. } => self.end_loads_of(*generation),
                SupervisorEvent::PackageQuarantined { .. } => {}
            }
        }
        for event in events {
            let SupervisorEvent::PackageQuarantined {
                package,
                state: QuarantineState::Tripped { reason, tripped_at, .. },
            } = event
            else {
                continue;
            };
            let attempts: Vec<HostCodeAttemptId> = events
                .iter()
                .filter_map(|event| match event {
                    SupervisorEvent::AttemptFailed { attempt, package: failed, .. } if failed == package => {
                        Some(attempt.clone())
                    }
                    _ => None,
                })
                .collect();
            self.end_connectors(|key, _| key.id == *package);
            for key in self.host_code_keys(package) {
                self.unsaved.push(HostCodeQuarantine {
                    package: key,
                    reason: reason_given.unwrap_or(ledger_reason(*reason)),
                    attempts: attempts.clone(),
                    at: *tripped_at,
                });
            }
        }
        // A quarantine the ledger refuses now stays queued and is retried before the next change. It counts
        // all the same.
        self.save_quarantines(at).ok();
        self.note_turned();
    }

    /// Lets a quarantined package load again: clears host-code quarantine in the ledger or
    /// republishes committed rows so a repaired skill file returns to the snapshot.
    pub fn reset_quarantine(&mut self, id: &PackageId) -> Result<(), CustomizationError> {
        let is_supervisor_tripped = matches!(self.supervisor.quarantine_state(id), QuarantineState::Tripped { .. });
        let is_skill_quarantined = self.store.quarantined_skills().iter().any(|(pkg, _)| pkg == id);
        if !is_supervisor_tripped && !is_skill_quarantined {
            return Err(SupervisorError::NotQuarantined.into());
        }
        let at = self.last_seen;
        if is_supervisor_tripped {
            self.unsaved.retain(|quarantine| &quarantine.package.id != id);
            for key in self.host_code_keys(id) {
                let committed = self.db(at)?.clear_host_code_quarantine_tx(&key, at)?;
                self.settle(committed, at)?;
            }
            self.supervisor.reenable(id)?;
        } else {
            self.reload()?;
            if let Some(snapshot) = self.committed.snapshot.clone() {
                let outcome = self.store.republish(&snapshot)?;
                self.committed.snapshot = Some(outcome.snapshot);
                self.load_noted();
            }
        }
        self.note_turned();
        Ok(())
    }

    /// Admits one load of a package's host code, or says why not, and records the attempt so a crash
    /// can be put down to it.
    pub fn host_code_begin(
        &mut self,
        generation: EngineGeneration,
        request: &HostCodeBeginRequest,
        at: UtcTimestamp,
    ) -> HostCodeBeginReply {
        self.observe(at);
        match self.admit_host_code(generation, request, at) {
            Ok(attempt) => HostCodeBeginReply::admitted(attempt),
            Err(reason) => {
                self.code_refused(generation, (&request.package_id, &request.scope_key, &request.entry_id), reason);
                HostCodeBeginReply::refused(reason)
            }
        }
    }

    /// Takes in that the engine of `generation` does not run the code `entry` of the package it calls by this id and
    /// scope, and why. What the user did not agree to, and what broke, is known here already; anything else keeps that
    /// engine from code that may run. Returns whether it is news.
    pub fn code_refused(
        &mut self,
        generation: EngineGeneration,
        (package, scope_key, entry): (&PackageId, &str, &str),
        reason: HostCodeError,
    ) -> bool {
        let is_held = matches!(
            reason,
            HostCodeError::ConsentRequired | HostCodeError::ProjectUntrusted | HostCodeError::Quarantined
        );
        let code = || {
            let package = self.package_called(package, scope_key)?;
            let code = package.entries.iter().find(|known| id_of(known) == Some(entry)).and_then(code_of)?;
            Some((key_of(package)?, code))
        };
        let Some((key, revision)) = code().filter(|_| !is_held) else { return false };
        self.hear(&key, entry, Seen { by: Some(generation), revision, works: Works::NotLoaded })
    }

    /// The installed package the engine calls by this id and scope.
    fn package_called(&self, id: &PackageId, scope_key: &str) -> Option<&RuntimePackage> {
        let mut packages = self.committed.snapshot.iter().flat_map(|snapshot| &snapshot.packages);
        packages.find(|package| {
            package.package_id == id.as_str() && package.scope.engine_key().unwrap_or_default() == scope_key
        })
    }

    fn admit_host_code(
        &mut self,
        generation: EngineGeneration,
        request: &HostCodeBeginRequest,
        at: UtcTimestamp,
    ) -> Result<HostCodeAttemptId, HostCodeError> {
        let unagreed = HostCodeError::ConsentRequired;
        // Only code the user granted for the installed definition is in the snapshot at all.
        let package = self.package_called(&request.package_id, &request.scope_key).ok_or(unagreed)?;
        let key = key_of(package).ok_or(unagreed)?;
        let row = self.committed.packages.iter().find(|row| row.key == key).ok_or(unagreed)?;
        let entry = package.entries.iter().find(|entry| id_of(entry) == Some(request.entry_id.as_str()));
        let entry = entry.ok_or(unagreed)?;
        let binding = entry.host_code.as_ref().ok_or(unagreed)?;
        match self.committed.allows(row, self.supervisor.quarantine_state(&key.id)) {
            Err(Held::Broken(_)) => return Err(HostCodeError::Quarantined),
            _ if entry.tripped => return Err(HostCodeError::Quarantined),
            _ if !entry.enabled => return Err(unagreed),
            Err(Held::Unagreed(Unagreed::Code)) => return Err(unagreed),
            Err(Held::Unagreed(Unagreed::Project | Unagreed::ProjectDenied)) => {
                return Err(HostCodeError::ProjectUntrusted);
            }
            Ok(()) if !counts_in(row.project_path.as_ref(), &request.directory) => {
                return Err(HostCodeError::ProjectUntrusted);
            }
            Ok(()) => {}
        }
        let runtime = match (binding, &request.digest) {
            (
                HostCodeBinding::Copy { runtime_digest, load_target, .. },
                HostCodeDigest::Pinned { runtime_digest: asked },
            ) if runtime_digest == asked
                && matches!(read_raw(&Path::new(load_target).join(LOAD_SHIM)), Ok(RawReadOutcome::Bytes(_))) =>
            {
                *asked
            }
            (HostCodeBinding::Copy { .. }, _) => return Err(HostCodeError::IntegrityMismatch),
            (HostCodeBinding::Link { .. }, HostCodeDigest::Observed { entry_digest }) => *entry_digest,
            (HostCodeBinding::Link { .. }, HostCodeDigest::Pinned { .. }) => return Err(HostCodeError::SourceChanged),
        };
        let identity = json!([
            generation.get(),
            request.request_id.as_str(),
            request.package_id.as_str(),
            request.scope_key,
            request.entry_id,
            at.epoch_millis()
        ]);
        let attempt = format!("hca_{}", Sha256Digest::hash_bytes(identity.to_string().as_bytes()).to_hex());
        let attempt = HostCodeAttemptId::new(attempt).map_err(|_| HostCodeError::RuntimeUnavailable)?;
        let record = HostCodeAttemptRecord {
            attempt: attempt.clone(),
            package: key.clone(),
            entry_id: request.entry_id.clone(),
            directory: request.directory.clone(),
            generation,
            runtime: ContentDigest::new(runtime),
            started_at: at,
            phase: HostCodePhase::Importing,
        };
        self.save_quarantines(at).ok();
        let db = self.db(at).map_err(|_| HostCodeError::TransactionFailed)?;
        db.record_host_code_attempt_tx(&record).map_err(|_| HostCodeError::TransactionFailed)?;
        self.attempts.insert(attempt.clone(), record);
        let begun = BeginAttempt { attempt_id: attempt.clone(), package_id: key.id, generation, started_at: at };
        if let Err(refused) = self.supervisor.begin_attempt(begun) {
            self.record_phase(&attempt, HostCodePhase::PlannedStop).ok();
            return Err(match refused {
                SupervisorError::Quarantined => HostCodeError::Quarantined,
                _ => HostCodeError::RuntimeUnavailable,
            });
        }
        Ok(attempt)
    }

    /// Records the next phase of an attempt the engine asked for.
    fn record_phase(&mut self, attempt: &HostCodeAttemptId, phase: HostCodePhase) -> Result<(), CustomizationError> {
        let Some(mut record) = self.attempts.get(attempt).cloned() else { return Ok(()) };
        record.phase = phase;
        let at = self.last_seen;
        self.db(at)?.record_host_code_attempt_tx(&record)?;
        if matches!(phase, HostCodePhase::Failed | HostCodePhase::PlannedStop) {
            self.attempts.remove(attempt);
        } else {
            self.attempts.insert(attempt.clone(), record);
        }
        Ok(())
    }

    /// The engine of `attempt` runs the code it was started for, which counts for the package while that is what is
    /// installed.
    fn see_loaded(&mut self, attempt: &HostCodeAttemptId) {
        let Some(HostCodeAttemptRecord { package, entry_id, generation, runtime, .. }) =
            self.attempts.get(attempt).cloned()
        else {
            return;
        };
        let entries = self.runtime_package(&package).map(|package| &package.entries[..]).unwrap_or_default();
        let entry = entries.iter().find(|entry| id_of(entry) == Some(entry_id.as_str()));
        let is_it = |entry: &&RuntimeEntry| match &entry.host_code {
            Some(HostCodeBinding::Copy { runtime_digest, .. }) => runtime_digest == runtime.digest(),
            // A file of the user, of which there is no other copy.
            Some(HostCodeBinding::Link { .. }) => true,
            None => false,
        };
        if let Some(revision) = entry.filter(is_it).and_then(code_of) {
            self.hear(&package, &entry_id, Seen { by: Some(generation), revision, works: Works::Yes });
        }
    }

    /// How a load ended, as the engine reports it. A load that failed quarantines the package at
    /// once; `ok` is whether the outcome was taken.
    pub fn host_code_settle(
        &mut self,
        generation: EngineGeneration,
        request: &HostCodeSettleRequest,
        clock: &dyn ClockPort,
    ) -> HostCodeSettleReply {
        self.observe(clock.now_utc());
        let attempt = &request.attempt_id;
        if self.attempts.get(attempt).is_none_or(|record| record.generation != generation) {
            return HostCodeSettleReply { ok: false };
        }
        let ok = match &request.outcome {
            HostCodeOutcome::SetupComplete => {
                self.see_loaded(attempt);
                self.supervisor.import_settled(attempt, clock).is_ok()
                    && self.record_phase(attempt, HostCodePhase::Active).is_ok()
            }
            HostCodeOutcome::LoadFailed { reason, .. } => {
                let reason = match reason {
                    HostCodeLoadFailure::LoadFailed => HostCodeTripReason::LoadFailed,
                    HostCodeLoadFailure::ReservedId => HostCodeTripReason::ReservedId,
                };
                let report =
                    CrashReport { generation, attempt: Some(attempt.clone()), reason: TripReason::ImportCrash };
                !self.record_crash(&report, clock, Some(reason)).is_empty() && self.unsaved.is_empty()
            }
        };
        HostCodeSettleReply { ok }
    }
}

/// The ledger's name for a supervisor trip.
const fn ledger_reason(reason: TripReason) -> HostCodeTripReason {
    match reason {
        TripReason::ImportCrash => HostCodeTripReason::LoadFailed,
        TripReason::IncompleteStart => HostCodeTripReason::IncompleteStart,
        TripReason::HandshakeTimeout => HostCodeTripReason::StartupStall,
        TripReason::HeartbeatStall => HostCodeTripReason::HeartbeatLost,
        TripReason::UncaughtException | TripReason::SidecarUnexpectedExit | TripReason::RepeatedCrashThreshold => {
            HostCodeTripReason::EngineExit
        }
    }
}

/// The supervisor's name for a trip the ledger recorded.
pub(super) const fn supervisor_reason(reason: HostCodeTripReason) -> TripReason {
    match reason {
        HostCodeTripReason::LoadFailed | HostCodeTripReason::ReservedId => TripReason::ImportCrash,
        HostCodeTripReason::IncompleteStart => TripReason::IncompleteStart,
        HostCodeTripReason::StartupStall => TripReason::HandshakeTimeout,
        HostCodeTripReason::HeartbeatLost => TripReason::HeartbeatStall,
        HostCodeTripReason::EngineExit => TripReason::SidecarUnexpectedExit,
    }
}
