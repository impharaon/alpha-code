//! What a clear asks of the host, and the clear itself for callers off the frame.
//!
//! [`DesktopHost::begin_clear`], [`DesktopHost::report_clear`] and [`DesktopHost::complete_clear`] go
//! through the same state as a clear a window presses for, and may wait.

use std::time::{Duration, Instant};

use codepuppy_workspace::WipeAuthorization;

use super::steps::{ClearedDomains, ClearedRoot, Emptied, Running};
use super::{
    Around, CLEAR_FAILED, ClearDone, ClearEffect, ClearReceipt, ClearScope, ClearTicket, StepEnded, TERMINALS_WITHIN,
};
use crate::application::*;
use crate::runtime::ResourceKind;

impl HostCore {
    pub(in crate::application) fn clear_effect(&mut self, done: ClearDone) -> Result<(), HostError> {
        match done {
            ClearDone::Step(receipt) => self.clear_step_ended(receipt),
        }
        Ok(())
    }

    /// Starts the clear `window` pressed for and returns at once.
    pub(in crate::application) fn press_clear(&mut self, window: WindowId, level: ClearLevel) -> Result<(), HostError> {
        self.lane(LaneName::Engine).has_room()?;
        let data = level == ClearLevel::Data;
        let running = Running {
            engine: self.server.engine().cloned(),
            pty: self.workspace.terminals().cloned().filter(|_| data),
            answers: data.then(|| self.cloud.answering().shut()),
        };
        let step =
            self.data_clear.clear.press(window, level, running, (self.kernel.clock.monotonic(), Instant::now()))?;
        // A prompt that waits for an engine is not sent: its draft stays, and no engine is held for it.
        self.conversation.drop_starting();
        self.kernel.redraw();
        self.do_for_clear(vec![step]);
        Ok(())
    }

    /// A step of a pressed clear ended, or its worker did.
    fn clear_step_ended(&mut self, receipt: ClearReceipt) {
        let around = Around {
            writing: self.is_writing(),
            terminals: self.workspace.has_running_terminals(),
            submitted: self.kernel.submitted,
            now: self.kernel.clock.monotonic(),
            at: Instant::now(),
        };
        let mut effects = Vec::new();
        self.data_clear.clear.settle(receipt, &around, &mut effects);
        self.kernel.redraw();
        self.do_for_clear(effects);
    }

    fn do_for_clear(&mut self, effects: Vec<ClearEffect>) {
        for effect in effects {
            match effect {
                ClearEffect::Quiesce(step) => self.queue_clear(step.ticket, move || step.run()),
                ClearEffect::Leave { again } => self.leave_data_root(again),
                ClearEffect::Wipe(step) => {
                    let mut alone = true;
                    if step.level == ClearLevel::Data {
                        // The terminals have ended: one that runs after this was opened since.
                        self.release_terminals();
                        alone = !self.is_writing();
                    }
                    let account = self.account.service().cloned();
                    let (ticket, root) = (step.ticket, self.cleared_root());
                    self.queue_clear(ticket, move || step.run(account, &root));
                    self.data_clear.clear.wipe_queued(ticket, alone.then_some(self.kernel.submitted));
                }
                ClearEffect::WipeHere { leave, running } => {
                    // Whoever is still signed in goes with the files, and what other lanes did for them
                    // is not shown any more once it arrives.
                    if let Some(account) = self.account.service() {
                        account.forget_all_credentials();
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
                    self.windows.tell(window, error);
                }
            }
        }
    }

    /// Does a step of a clear on the engine lane. What another lane has finished and no poll has read yet
    /// still counts as under way ([`Self::is_writing`]), whichever of the two a poll reads first.
    fn queue_clear(&mut self, ticket: ClearTicket, step: impl FnOnce() -> ClearReceipt + Send + 'static) {
        let step = move || -> Settle<ClearScope> {
            let receipt = step();
            Box::new(move |_, _, effects| {
                effects.settle(ClearDone::Step(receipt));
                None
            })
        };
        let step = Job::on(LaneName::Engine, step).asked_in(ticket.window()).within(&[]).lost_untold();
        let queued = self.submit(step.if_lost(move |_, _, effects| effects.settle(ClearDone::Step(ticket.lost()))));
        if queued.is_err() {
            self.clear_step_ended(ClearReceipt { ticket, ended: StepEnded::Lost(CLEAR_FAILED) });
        }
    }

    /// Whether anything of this host still runs that could write to the data root.
    fn is_writing(&mut self) -> bool {
        self.absorb_settings();
        self.settings.pending() > 0
            || self.conversation.is_starting()
            || LaneName::ALL.into_iter().any(|lane| self.lane(lane).pending() > 0)
            || self.server.engine().is_some_and(|engine| !engine.registry().is_dormant(ResourceKind::Engine))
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
            // What was begun since the windows forgot the rest.
            self.leave_data_root(true);
            let until = Instant::now() + if quiet { TERMINALS_WITHIN } else { Duration::ZERO };
            let terminals_ended = self.workspace.terminals().is_none_or(|pty| pty.shutdown(until) == 0);
            self.reopen_extensions(self.extensions.source().unopened());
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
        self.sign_in_cleared();
        if let Some(domains) = domains {
            self.show_cleared(*domains);
        }
        self.kernel.redraw();
        self.publish_account();
        self.data_clear.clear.answer_again();
    }

    /// Forgets what the windows typed, chose and were told, the chats and the previews: all of it is of the
    /// data root that is emptied next. What comes afterwards stays; when the data root is emptied `again` for
    /// what was written beside, the chats of that go with it and nothing that was typed.
    fn leave_data_root(&mut self, again: bool) {
        self.kernel.root_emptied();
        self.conversation.cleared(again);
        if again {
            self.windows.values_mut().for_each(WindowState::leave_session);
        } else {
            self.workspaces_cleared();
            self.windows.values_mut().for_each(WindowState::reset_after_data_clear);
        }
        self.kernel.redraw();
    }

    fn cleared_root(&self) -> ClearedRoot {
        ClearedRoot {
            wiper: self.data_clear.wiper.clone(),
            settings: self.settings.store(),
            registration: Arc::clone(self.models.registration()),
            custom: self.models.endpoint_store().clone(),
            fence: self.fence(),
            journal: self.approvals.journal().clone(),
            egress: self.account.egress().cloned(),
            extensions: Arc::clone(self.extensions.shared()),
            packages: self.extensions.source().clone(),
            runtime_snapshot: self.extensions.runtime_snapshot().clone(),
            automations: Arc::clone(self.automation.shared()),
            cloud: Arc::clone(self.cloud.host()),
            clock: Arc::clone(&self.kernel.clock),
            diagnostics: Arc::clone(&self.kernel.diagnostics),
        }
    }

    /// Takes the domains of the emptied data root into use, as they were read after it was emptied: models,
    /// permissions, extensions, automations and settings. The account follows by the caller's publish. What
    /// the windows hold went before ([`Self::leave_data_root`]).
    fn show_cleared(&mut self, domains: ClearedDomains) {
        let ClearedDomains { engine, custom, approvals, extensions, automation } = domains;
        self.release_terminals();
        self.models_cleared(engine, custom);
        self.approvals_cleared(approvals);
        self.extensions_cleared(extensions);
        self.automations_cleared(automation);
        self.settings_cleared();
        self.kernel.redraw();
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
            let shut = core.cloud.answering().shut();
            if !shut.drained(until) {
                core.data_clear.clear.coordinator.report_failed(generation, ClearSubsystem::EngineSidecars)?;
                core.kernel.redraw();
                return Err(CLEAR_FAILED);
            }
            core.data_clear.clear.answers_shut = Some(shut);
        }
        // Every queued settings, memory, policy, approval, automation, extensions and endpoint
        // write lands before the writers count as drained, and every accepted prompt has been
        // handed to the engine, which reports for itself.
        core.finish_settings();
        core.finish_all();
        let now = core.kernel.clock.monotonic();
        let reported = core
            .data_clear
            .clear
            .coordinator
            .report_drained(generation, ClearSubsystem::BackgroundWriters, now)
            .map(|_| ());
        core.data_clear.clear.answer_again();
        core.kernel.redraw();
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
        core.kernel.redraw();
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
        let credentials_gone =
            core.account.service().is_some_and(|account| account.forget_all_credentials().persisted.is_ok());
        if authorization.level() == ClearLevel::Data {
            // Nothing the windows queued since the clear began may land after the wipe.
            core.finish_settings();
            core.finish_all();
            if let Some(shut) = &core.data_clear.clear.answers_shut {
                shut.data_root_emptied();
            }
            core.leave_data_root(false);
        }
        core.clear_here(authorization, credentials_gone, true)
    }
}
