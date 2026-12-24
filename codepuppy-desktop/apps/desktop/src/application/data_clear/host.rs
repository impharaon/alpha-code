//! What a clear asks of the host, and the clear itself for callers off the frame.
//!
//! [`DesktopHost::begin_clear`], [`DesktopHost::report_clear`] and [`DesktopHost::complete_clear`] go
//! through the same state as a clear a window presses for, and may wait.

use std::time::{Duration, Instant};

use codepuppy_workspace::WipeAuthorization;

use super::steps::{ClearedDomains, ClearedRoot, Emptied, Running};
use super::{Around, CLEAR_FAILED, ClearEffect, ClearReceipt, ClearTicket, StepEnded, TERMINALS_WITHIN};
use crate::application::*;
use crate::runtime::ResourceKind;

impl HostCore {
    /// Starts the clear `window` pressed for and returns at once.
    pub(in crate::application) fn press_clear(&mut self, window: WindowId, level: ClearLevel) -> Result<(), HostError> {
        self.lane(LaneName::Engine).has_room()?;
        let data = level == ClearLevel::Data;
        let running = Running {
            engine: self.server.engine.clone(),
            pty: self.workspace.pty.clone().filter(|_| data),
            answers: data.then(|| self.cloud.answering.shut()),
        };
        let step =
            self.data_clear.clear.press(window, level, running, (self.kernel.clock.monotonic(), Instant::now()))?;
        // A prompt that waits for an engine is not sent: its draft stays, and no engine is held for it.
        self.conversation.starting.clear();
        self.kernel.generation += 1;
        self.do_for_clear(vec![step]);
        Ok(())
    }

    /// A step of a pressed clear ended, or its worker did.
    pub(in crate::application) fn clear_step_ended(&mut self, receipt: ClearReceipt) {
        let around = Around {
            writing: self.is_writing(),
            terminals: !self.workspace.running_terminals.is_empty(),
            submitted: self.kernel.submitted,
            now: self.kernel.clock.monotonic(),
            at: Instant::now(),
        };
        let mut effects = Vec::new();
        self.data_clear.clear.settle(receipt, &around, &mut effects);
        self.kernel.generation += 1;
        self.do_for_clear(effects);
    }

    fn do_for_clear(&mut self, effects: Vec<ClearEffect>) {
        for effect in effects {
            match effect {
                ClearEffect::Quiesce(step) => self.queue_clear(step.ticket, move || step.run()),
                ClearEffect::Wipe(step) => {
                    let mut alone = true;
                    if step.level == ClearLevel::Data {
                        // The terminals have ended: one that runs after this was opened since.
                        self.release_terminals();
                        alone = !self.is_writing();
                    }
                    let account = self.account.host.as_ref().map(|account| Arc::clone(&account.service));
                    let (ticket, root) = (step.ticket, self.cleared_root());
                    self.queue_clear(ticket, move || step.run(account, &root));
                    self.data_clear.clear.wipe_queued(ticket, alone.then_some(self.kernel.submitted));
                }
                ClearEffect::WipeHere { leave, running } => {
                    // Whoever is still signed in goes with the files, and what other lanes did for them
                    // is not shown any more once it arrives.
                    if let Some(account) = &self.account.host {
                        account.service.forget_all_credentials();
                    }
                    self.clear_here(leave, false, false).ok();
                    drop(running);
                }
                ClearEffect::Show { domains, running } => {
                    self.show_what_is_left(domains);
                    drop(running);
                }
                ClearEffect::Tell(window, error) => {
                    // Said whoever is signed in by now: the clear was asked for by the window.
                    if let Some(state) = self.windows.get_mut(&window) {
                        state.job_error = Some(error);
                    }
                }
            }
        }
    }

    /// Does a step of a clear on the engine lane. What another lane has finished and no poll has read yet
    /// still counts as under way ([`Self::is_writing`]), whichever of the two a poll reads first.
    fn queue_clear(&mut self, ticket: ClearTicket, step: impl FnOnce() -> ClearReceipt + Send + 'static) {
        let queued =
            self.submit_job(Some(ticket.window()), HostJob::DataClear(ticket), move || HostOutcome::DataClear(step()));
        if queued.is_err() {
            self.clear_step_ended(ClearReceipt { ticket, ended: StepEnded::Lost(CLEAR_FAILED) });
        }
    }

    /// Whether anything of this host still runs that could write to the data root.
    fn is_writing(&mut self) -> bool {
        let ready = self.settings.writer.drain();
        self.absorb(ready);
        let ready = self.settings.memory.drain();
        self.absorb_memory(ready);
        self.settings.writer.pending() + self.settings.memory.pending() > 0
            || !self.conversation.starting.is_empty()
            || LaneName::ALL.into_iter().any(|lane| self.lane(lane).pending() > 0)
            || self.server.engine.as_ref().is_some_and(|engine| !engine.registry().is_dormant(ResourceKind::Engine))
    }

    /// Does on this thread what `leave` allows. `credentials_gone` is whether the credentials went,
    /// `quiet` whether nothing could write any more; only then are terminals waited for. Off the frame
    /// only, or without a worker to do it.
    fn clear_here(
        &mut self,
        leave: WipeAuthorization,
        credentials_gone: bool,
        quiet: bool,
    ) -> Result<ClearPhase, HostError> {
        let (done, domains) = if leave.level() == ClearLevel::Credentials {
            (credentials_gone, None)
        } else {
            let until = Instant::now() + if quiet { TERMINALS_WITHIN } else { Duration::ZERO };
            let terminals_ended = self.workspace.pty.as_ref().is_none_or(|pty| pty.shutdown(until) == 0);
            self.reopen_extensions(self.extensions.source.unopened());
            let Emptied { removed, domains } = self.cleared_root().empty(&leave);
            (removed && terminals_ended && quiet, Some(domains))
        };
        let phase = self.data_clear.clear.finish(leave, done)?;
        self.show_what_is_left(domains);
        Ok(phase)
    }

    /// Shows every window what a clear left and tells every subscriber of the account. Reads and writes
    /// no file.
    fn show_what_is_left(&mut self, domains: Option<Box<ClearedDomains>>) {
        if let Some(account) = self.account.host.as_mut() {
            account.pending_nonce = None;
        }
        if let Some(domains) = domains {
            self.show_cleared(*domains);
        }
        self.kernel.generation += 1;
        self.publish_account();
        self.data_clear.clear.answer_again();
    }

    /// Gives back the terminals of every window, each ending what runs in it.
    fn release_terminals(&mut self) {
        for window in self.windows.ids() {
            for held in self.windows.leases_of(window) {
                let release = WorkspaceCommand::ReleaseLease {
                    workspace: held.workspace,
                    lease: held.lease.lease_id,
                    generation: held.lease.generation,
                };
                // A session that could not be released is still the supervisor's, which ends it.
                self.workspace.service.handle(release).ok();
                self.windows.lease_released(&held.lease);
            }
        }
        self.workspace.running_terminals.clear();
    }

    fn cleared_root(&self) -> ClearedRoot {
        ClearedRoot {
            wiper: self.data_clear.wiper.clone(),
            settings: Arc::clone(&self.settings.store),
            registration: Arc::clone(&self.models.registration),
            custom: self.models.custom.store.clone(),
            fence: self.fence(),
            journal: self.approvals.journal.clone(),
            egress: self.account.egress.clone(),
            extensions: Arc::clone(&self.extensions.host),
            packages: self.extensions.source.clone(),
            runtime_snapshot: self.extensions.runtime_snapshot.clone(),
            automations: Arc::clone(&self.automation.host),
            cloud: Arc::clone(&self.cloud.host),
            clock: Arc::clone(&self.kernel.clock),
            diagnostics: Arc::clone(&self.kernel.diagnostics),
        }
    }

    /// Takes the domains of the emptied data root into use: settings, models, account (by the caller's
    /// publish), cloud, session, permissions, extensions, workspace, preview and automation. Nothing held
    /// from before the clear is written back.
    fn show_cleared(&mut self, domains: ClearedDomains) {
        let ClearedDomains { engine, custom, approvals, extensions, automation } = domains;
        self.release_terminals();
        // Models: a fresh domain over the same registrations; the custom endpoint file is gone.
        let epoch = self.account.published_epoch;
        let mut models = ModelsService::new(Box::new(SharedRegistration(Arc::clone(&self.models.registration))), epoch);
        // Facts of an earlier epoch are refused; the publish after the clear brings the current ones.
        models.apply(ModelsCommand::AccountFactsArrived(self.models.start_account.clone())).ok();
        models.apply(ModelsCommand::CatalogChanged(self.models.catalog.clone())).ok();
        self.models.service = models;
        self.models.published_preference = None;
        let settings = self.settings.shared_snapshot();
        self.sync_preference(&settings);
        self.models.custom.pending = None;
        self.models.custom.error = None;
        // Missing engine facts are reported by the snapshot itself.
        self.models_restored(engine, custom);
        // Session: drafts, timelines, submissions and scroll positions all go.
        self.conversation.session = SessionService::new();
        if let Some(bindings) = self.conversation.trusted.clone() {
            self.conversation.session.apply(codepuppy_session::Command::SetTrustedToolBindings { bindings }).ok();
        }
        // Permissions: no pending request or receipt survives.
        self.approvals.view = ApprovalsView::of(&approvals);
        self.approvals.desk = Arc::new(Mutex::new(approvals));
        self.approvals.fence_due = None;
        self.show_extensions(extensions);
        self.automation.view = automation;
        self.automation.reports.clear();
        // Workspace and preview: facts, local listings and open previews go.
        self.workspace.facts.clear();
        // Reads and views asked for before the clear are dropped; the closes below are kept so the
        // native views go.
        self.workspace.previews.effects.clear();
        let windows: Vec<WindowId> = self.windows.ids();
        for window in &windows {
            // A window with nothing open has nothing to close.
            self.preview(codepuppy_preview::Command::Close { window: *window }).ok();
        }
        for state in self.windows.values_mut() {
            state.reset_after_data_clear();
        }
        self.observe_memory(None);
        self.settings.writer.capability.reset();
        if self.windows.values().any(|state| state.section == SettingsSectionTab::Permissions) {
            self.observe_capability();
        }
        self.kernel.generation += 1;
    }
}

impl DesktopHost {
    /// Where the data clear is.
    pub fn clear_phase(&self) -> ClearPhase {
        self.core.borrow().data_clear.clear.phase().clone()
    }

    /// Starts a clear of `level`. The host's own background writers (settings and memory) are
    /// drained here; the engine and the package store report for themselves before `deadline_ms`. What
    /// an engine asked before a data clear is answered first: an answer that is not given before
    /// `deadline_ms` may still write, so the clear ends there with nothing removed.
    pub fn begin_clear(&self, level: ClearLevel, deadline_ms: u64) -> Result<ClearGeneration, HostError> {
        let until = Instant::now() + Duration::from_millis(deadline_ms);
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let generation = core.data_clear.clear.coordinator.begin(level, core.kernel.clock.monotonic(), deadline_ms)?;
        if level == ClearLevel::Data {
            let shut = core.cloud.answering.shut();
            if !shut.drained(until) {
                core.data_clear.clear.coordinator.report_failed(generation, ClearSubsystem::EngineSidecars)?;
                core.kernel.generation += 1;
                return Err(CLEAR_FAILED);
            }
            core.data_clear.clear.answers_shut = Some(shut);
        }
        // Every queued settings, memory, policy, approval, automation, extensions and endpoint
        // write lands before the writers count as drained, and every accepted prompt has been
        // handed to the engine, which reports for itself.
        let ready = core.settings.writer.finish();
        core.absorb(ready);
        let ready = core.settings.memory.finish();
        core.absorb_memory(ready);
        core.finish_all();
        let now = core.kernel.clock.monotonic();
        let reported = core
            .data_clear
            .clear
            .coordinator
            .report_drained(generation, ClearSubsystem::BackgroundWriters, now)
            .map(|_| ());
        core.data_clear.clear.answer_again();
        core.kernel.generation += 1;
        reported?;
        Ok(generation)
    }

    /// A subsystem's quiesce report for `generation`.
    pub fn report_clear(
        &self,
        generation: ClearGeneration,
        subsystem: ClearSubsystem,
        drained: bool,
    ) -> Result<ClearPhase, HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let now = core.kernel.clock.monotonic();
        let reported = if drained {
            core.data_clear.clear.coordinator.report_drained(generation, subsystem, now)
        } else {
            core.data_clear.clear.coordinator.report_failed(generation, subsystem)
        };
        let reported = reported.cloned();
        core.data_clear.clear.answer_again();
        core.kernel.generation += 1;
        Ok(reported?)
    }

    /// Wipes once every writer drained: the clear refuses before that. A credentials clear drops
    /// every credential in memory and on disk and starts a new account epoch. A data clear also
    /// removes everything inside the data root, and nothing outside it, then shows every window
    /// the first-run state: default settings, no memory, no typed drafts.
    pub fn complete_clear(&self, generation: ClearGeneration) -> Result<ClearPhase, HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let now = core.kernel.clock.monotonic();
        core.data_clear.clear.coordinator.check_deadline(now);
        let authorized = core.data_clear.clear.coordinator.authorize_wipe(generation);
        core.data_clear.clear.answer_again();
        let authorization = authorized?;
        let credentials_gone = match &core.account.host {
            Some(account) => account.service.forget_all_credentials().persisted.is_ok(),
            None => false,
        };
        if authorization.level() == ClearLevel::Data {
            // Nothing the windows queued since the clear began may land after the wipe.
            let ready = core.settings.writer.finish();
            core.absorb(ready);
            let ready = core.settings.memory.finish();
            core.absorb_memory(ready);
            core.finish_all();
            if let Some(shut) = &core.data_clear.clear.answers_shut {
                shut.data_root_emptied();
            }
        }
        core.clear_here(authorization, credentials_gone, true)
    }
}
