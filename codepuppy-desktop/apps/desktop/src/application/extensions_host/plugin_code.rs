//! The code of the installed packages in the engines: which of it one may load, how each load went, and what a
//! package whose code broke an engine is kept from.

use codepuppy_engine::sidecar_wire::PluginRefusal;

use super::*;

impl ExtensionsHost {
    /// Records what became of the code that was loaded, as far as that is not on record yet, and has the engines go by
    /// what broke. What the ledger refuses now is tried again before the next change and at the next look, and counts
    /// all the same.
    pub(super) fn save_loads(&mut self, at: UtcTimestamp) {
        let Ok(Some(ledger)) = self.store.existing() else { return };
        let has_tripped = self.supervisor.record(|what| match what {
            Unrecorded::Trip(trip) => ledger.record_host_code_quarantine_tx(trip).is_ok(),
            // What is not installed any more is not in there either.
            Unrecorded::Attempt(load, phase) => matches!(
                ledger.record_host_code_phase_tx(load, phase.into(), at),
                Ok(()) | Err(PackagesDbError::NotInstalled)
            ),
        });
        if has_tripped {
            self.settle(at).ok();
        }
    }

    /// Starts one host-code load attempt of a package.
    pub fn begin_host_code(&mut self, attempt: BeginAttempt) -> Result<(), CustomizationError> {
        self.observe(attempt.started_at);
        Ok(self.supervisor.begin_attempt(attempt)?)
    }

    /// A host-code crash the engine adapter observed; repeated crashes quarantine the package. A
    /// quarantine is recorded in the ledger and the snapshot republished at once, so the engine
    /// stops loading the package now and after a restart.
    pub fn host_code_crashed(&mut self, report: &CrashReport, clock: &dyn ClockPort) -> Vec<SupervisorEvent> {
        let events = self.supervisor.report_crash(report, clock);
        self.record(clock.now_utc());
        events
    }

    /// The host has the engine of `generation` end: that is how the loads end that are still in it.
    pub(in crate::application) fn host_code_let_go(&mut self, generation: EngineGeneration) {
        self.supervisor.planned_stop(generation);
        self.save_loads(self.last_seen);
    }

    /// The computer goes to sleep: the code of a package is not held to what it does not do meanwhile.
    pub fn system_sleeps(&mut self) {
        self.supervisor.notify_system_sleep();
    }

    /// The computer woke, and the code of the packages has some time to find its feet.
    pub fn system_woke(&mut self, clock: &dyn ClockPort) {
        self.supervisor.notify_system_wake(clock);
    }

    /// What the supervisor makes of the code of the packages in the engine that is `running`, while there is anything
    /// to do about it: that engine is to go, or [`Self::record`] has something to keep, which needs the disk.
    pub(in crate::application) fn look_at_code(
        &mut self,
        running: Option<EngineGeneration>,
        clock: &dyn ClockPort,
    ) -> Option<Vec<SupervisorEvent>> {
        let found = self.supervisor.look(running, clock);
        (!found.is_empty() || !self.supervisor.is_recorded()).then_some(found)
    }

    /// Whether the engine of `generation` has code of a package in it.
    pub(in crate::application) fn runs_code(&self, generation: EngineGeneration) -> bool {
        self.supervisor.runs_code(generation)
    }

    /// Records what the supervisor found `at` that time.
    pub(in crate::application) fn record(&mut self, at: UtcTimestamp) {
        self.observe(at);
        self.save_loads(at);
        self.note_turned();
    }

    /// Lets a quarantined package load again: clears host-code quarantine in the ledger or
    /// republishes committed rows so a repaired skill file returns to the snapshot.
    pub fn reset_quarantine(&mut self, key: &PackageKey) -> Result<(), CustomizationError> {
        let is_supervisor_tripped = matches!(self.supervisor.quarantine_state(key), QuarantineState::Tripped { .. });
        let mut unreadable = self.store.quarantined_skills().iter();
        let is_skill_quarantined = unreadable.any(|(id, scope)| (id, scope) == (&key.id, &key.scope));
        if !is_supervisor_tripped && !is_skill_quarantined {
            return Err(SupervisorError::NotQuarantined.into());
        }
        let at = self.last_seen;
        if is_supervisor_tripped {
            self.db(at)?.clear_host_code_quarantine_tx(key, at)?;
            // It is so from here on, whether the engines can be told now or with the next change.
            self.supervisor.reenable(key)?;
        }
        self.go_by_committed(at)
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
        let admitted = self.admit_host_code(generation, request, at);
        let folder = &request.directory;
        match (&admitted, self.code_called(&request.package_id, &request.scope_key, &request.entry_id)) {
            (Ok(_), Some((part, _))) => self.heard.let_in(generation, part, folder.clone()),
            (Err(reason), Some((part, revision))) if !reason.is_held() => {
                self.heard.kept_out(generation, part, folder.clone(), revision);
            }
            (_, _) => {}
        }
        admitted.map_or_else(HostCodeBeginReply::refused, HostCodeBeginReply::admitted)
    }

    /// Takes in which plugins the engine of `generation` does not run in some folder, `now` that it says so. Returns
    /// whether that is news.
    pub fn code_refused_now(&mut self, generation: EngineGeneration, now: &[PluginRefusal]) -> bool {
        let may_run = now.iter().filter(|one| !one.code.is_held());
        let code = may_run.filter_map(|one| self.code_called(&one.package_id, &one.scope_key, &one.entry_id)).collect();
        self.heard.listed(generation, code, self.present())
    }

    /// The code `entry` of the package an engine calls by this id and scope, with what stands for it as it is installed.
    fn code_called(&self, id: &PackageId, scope_key: &str, entry: &str) -> Option<(PartKey, Sha256Digest)> {
        let package = self.package_called(id, scope_key)?;
        let code = package.entries.iter().find(|known| known.id() == Some(entry)).and_then(RuntimeEntry::code)?;
        Some(((package.key()?, entry.to_owned()), code))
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
        let key = package.key().ok_or(unagreed)?;
        let row = self.committed.packages.iter().find(|row| row.key == key).ok_or(unagreed)?;
        let entry = package.entries.iter().find(|entry| entry.id() == Some(request.entry_id.as_str()));
        let entry = entry.ok_or(unagreed)?;
        let binding = entry.host_code.as_ref().ok_or(unagreed)?;
        match self.committed.allows(row, self.supervisor.quarantine_state(&key)) {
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
            package: key,
            entry_id: request.entry_id.clone(),
            directory: request.directory.clone(),
            generation,
            runtime: ContentDigest::new(runtime),
            started_at: at,
            phase: HostCodePhase::Importing,
        };
        self.save_loads(at);
        let db = self.db(at).map_err(|_| HostCodeError::TransactionFailed)?;
        db.record_host_code_attempt_tx(&record).map_err(|_| HostCodeError::TransactionFailed)?;
        if let Err(refused) = self.supervisor.begin_attempt(record.begun()) {
            self.save_loads(at);
            return Err(match refused {
                SupervisorError::Quarantined => HostCodeError::Quarantined,
                _ => HostCodeError::RuntimeUnavailable,
            });
        }
        self.attempts.insert(attempt.clone(), record);
        Ok(attempt)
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
        let entry = entries.iter().find(|entry| entry.id() == Some(entry_id.as_str()));
        let is_it = |entry: &&RuntimeEntry| match &entry.host_code {
            Some(HostCodeBinding::Copy { runtime_digest, .. }) => runtime_digest == runtime.digest(),
            // A file of the user, of which there is no other copy.
            Some(HostCodeBinding::Link { .. }) => true,
            None => false,
        };
        if let Some(revision) = entry.filter(is_it).and_then(RuntimeEntry::code) {
            let seen = Seen { by: Some(generation), revision, works: Works::Yes };
            self.heard.hear((package, entry_id), seen, self.present());
        }
    }

    /// How a load ended, as the engine reports it. A load that failed quarantines the package at
    /// once; `ok` is whether the outcome was taken. The engine takes back code whose outcome was not, so that waits for
    /// no ledger.
    pub fn host_code_settle(
        &mut self,
        generation: EngineGeneration,
        request: &HostCodeSettleRequest,
        clock: &dyn ClockPort,
    ) -> HostCodeSettleReply {
        let at = clock.now_utc();
        self.observe(at);
        let attempt = &request.attempt_id;
        if self.supervisor.attempt(attempt).is_none_or(|load| load.generation != generation) {
            return HostCodeSettleReply { ok: false };
        }
        let ok = match &request.outcome {
            HostCodeOutcome::SetupComplete => {
                let is_taken = self.supervisor.import_settled(attempt, clock).is_ok();
                if is_taken {
                    self.see_loaded(attempt);
                }
                self.save_loads(at);
                is_taken
            }
            HostCodeOutcome::LoadFailed { reason, .. } => {
                let reason = match reason {
                    HostCodeLoadFailure::LoadFailed => TripReason::ImportCrash,
                    HostCodeLoadFailure::ReservedId => TripReason::ReservedId,
                };
                let report = CrashReport { generation, attempt: Some(attempt.clone()), reason };
                !self.host_code_crashed(&report, clock).is_empty()
            }
        };
        HostCodeSettleReply { ok }
    }
}
