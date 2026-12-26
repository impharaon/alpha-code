//! What a clear asks of the host, and the clear itself for callers off the frame.
//!
//! [`DesktopHost::begin_clear`], [`DesktopHost::report_clear`] and [`DesktopHost::complete_clear`] go
//! through the same state as a clear a window presses for, and may wait.
//!
//! The question of a window is of the clear alone ([`Own`]), and so is which step comes next. Doing a step is the
//! host's: every use case ends its work, gives up what it has of the data root and shows what is left of it.

use std::time::{Duration, Instant};

use codepuppy_workspace::{ClearAbortReason, WipeAuthorization};

use super::steps::{ClearedDomains, ClearedRoot, Emptied, Running, clear_abort_reason, forget_account};
use super::{
    Around, CLEAR_WITHIN, ClearDone, ClearEffect, ClearReceipt, ClearScope, ClearTicket, Left, StepEnded,
    TERMINALS_WITHIN, went,
};
use crate::application::*;
use crate::bindings::dialog::ClearQuestion;
use crate::runtime::ResourceKind;

impl Own<'_, ClearScope> {
    /// Asks in `window` what is to be cleared.
    pub(in crate::application) fn ask_what_to_clear(&mut self, window: WindowId) -> Result<(), HostError> {
        self.question(window, Some(ClearQuestion::What))
    }

    /// Closes the question of `window`. Nothing is cleared.
    pub(in crate::application) fn clear_nothing(&mut self, window: WindowId) -> Result<(), HostError> {
        self.question(window, None)
    }

    /// Asks in `window` whether what `level` covers is to be cleared. Returns what counts how much that is, where the
    /// question says it.
    fn ask_to_clear(&mut self, window: WindowId, level: ClearLevel) -> Result<Option<Job<ClearScope>>, HostError> {
        self.question(window, Some(ClearQuestion::about(level)))?;
        if level != ClearLevel::Data {
            return Ok(None);
        }
        let wiper = self.wiper.clone();
        let count = move || -> Settle<ClearScope> {
            let bytes = wiper.bytes();
            Box::new(move |own, _, _| {
                let asked = own.window(window).and_then(|part| part.question.as_mut());
                if let Some(ClearQuestion::Data(much)) = asked {
                    *much = Some(bytes);
                }
                None
            })
        };
        Ok(Some(Job::on(LaneName::Files, count).asked_in(window).within(&[]).lost_untold()))
    }

    fn question(&mut self, window: WindowId, question: Option<ClearQuestion>) -> Result<(), HostError> {
        self.window(window).ok_or(HostError::UnknownWindow)?.question = question;
        self.redraw(window);
        Ok(())
    }
}

impl HostCore {
    pub(in crate::application) fn clear_effect(&mut self, done: ClearDone) -> Result<(), HostError> {
        match done {
            ClearDone::Step(receipt) => self.clear_step_ended(receipt),
        }
        Ok(())
    }

    /// Asks in `window` whether what `level` covers is to be cleared. How much that is follows once it was counted;
    /// where it cannot be, the question says that all of it goes.
    pub(in crate::application) fn ask_to_clear(
        &mut self,
        window: WindowId,
        level: ClearLevel,
    ) -> Result<(), HostError> {
        if let Some(count) = self.own::<ClearScope>().ask_to_clear(window, level)? {
            self.submit(count).ok();
        }
        Ok(())
    }

    /// Starts the clear `window` pressed for and returns at once.
    fn press_clear(&mut self, window: WindowId, level: ClearLevel) -> Result<(), HostError> {
        self.kernel.lanes.engine.has_room()?;
        if level == ClearLevel::Data {
            self.runtimes.stop();
            crate::composition::local::cancel_root_writes(self.data_clear.root());
        }
        let answers = (level == ClearLevel::Data).then(|| self.cloud.answering().shut());
        let running = Running { answers, ..self.running(level) };
        let step =
            self.data_clear.clear.press(window, level, running, (self.kernel.clock.monotonic(), Instant::now()))?;
        // A message that waits is not sent: its draft stays, and no engine is held for it.
        self.take_back_sends(|_| true);
        self.kernel.redraw();
        self.do_for_clear(vec![step]);
        Ok(())
    }

    /// What may write to the data root and has to end before a clear of `level` removes anything.
    fn running(&self, level: ClearLevel) -> Running {
        Running {
            engine: self.server.engine().cloned(),
            ownership: self.kernel.root_ownership(),
            pty: self.workspace.terminals().cloned().filter(|_| level == ClearLevel::Data),
            answers: None,
            runtimes: (level == ClearLevel::Data).then(|| self.runtimes.handle()).flatten(),
            root_writes: (level == ClearLevel::Data).then(|| self.data_clear.root().to_path_buf()),
        }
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
        if !self.data_clear.is_running() {
            // What waited for the end of the clear goes on.
            self.models_known();
            self.register_when_due();
        }
    }

    fn do_for_clear(&mut self, effects: Vec<ClearEffect>) {
        for effect in effects {
            match effect {
                ClearEffect::Quiesce(step) => self.queue_clear(step.ticket, move || step.run()),
                ClearEffect::Leave { again } => self.leave_data_root(again),
                ClearEffect::Return => self.return_to_data_root(),
                ClearEffect::Wipe(step) => {
                    let mut alone = true;
                    if step.level == ClearLevel::Data {
                        // The terminals have ended: one that runs after this was opened since.
                        self.release_terminals();
                        alone = !self.is_writing();
                    }
                    let (ticket, root, writes) = (step.ticket, self.cleared_root(), Arc::clone(&self.kernel.writes));
                    self.queue_clear(ticket, move || step.run(&root, &writes));
                    self.data_clear.clear.wipe_queued(ticket, alone.then_some(self.kernel.submitted));
                }
                ClearEffect::WipeHere { leave, running } => {
                    if running.end(Instant::now()) {
                        // Whoever is still signed in goes with the files, and what other lanes did for them
                        // is not shown any more once it arrives.
                        if let Some(account) = self.account.service() {
                            forget_account(account, leave.level());
                        }
                        self.clear_here(leave, Err(ClearAbortReason::WipeFailed)).ok();
                    } else {
                        // Part of it may be gone already, and the rest stays while something may write.
                        self.data_clear.clear.finish(leave, Err(ClearAbortReason::WipeFailed)).ok();
                        let left = self.cleared_root().read();
                        self.show_what_is_left(Some(left));
                    }
                    drop(running);
                }
                ClearEffect::ShowExtensions(look) => self.extensions_cleared(*look),
                ClearEffect::Show { domains, running } => {
                    self.show_what_is_left(domains);
                    drop(running);
                }
                ClearEffect::Tell(window, error) => {
                    // Said whoever is signed in by now: the clear was asked for by the window.
                    let error = error.unwrap_or_else(|| self.data_clear.clear.failure());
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
            self.clear_step_ended(ClearReceipt { ticket, ended: StepEnded::Lost(None) });
        }
    }

    /// Whether anything of this host still runs that could write to the data root.
    fn is_writing(&mut self) -> bool {
        self.absorb_settings();
        self.settings.pending() > 0
            || self.conversation.is_starting()
            || self.kernel.holds_up_a_clear()
            || self.server.engine().is_some_and(|engine| !engine.registry().is_dormant(ResourceKind::Engine))
    }

    /// Does on this thread what `leave` allows, once nothing could write any more. `is_done` is whether the
    /// clear is over with that: whether the credentials went that are not removed here, those of the account and
    /// the sign-ins engines keep, and nobody lost sight of it before. Waits for nobody: what is still written
    /// stays, and the clear is not done. Off the frame only, or without a worker to do it.
    fn clear_here(
        &mut self,
        leave: WipeAuthorization,
        is_done: Result<(), ClearAbortReason>,
    ) -> Result<ClearPhase, HostError> {
        let writes = Arc::clone(&self.kernel.writes);
        let (done, domains) = if leave.level() == ClearLevel::Credentials {
            let root = self.cleared_root();
            let forgotten = [root.forget_keys(&leave), root.forget_wallets()] == [true, true];
            self.extensions_cleared(root.look());
            (is_done.and(went(forgotten)), None)
        } else if let Some(_alone) = writes.shut(Instant::now()) {
            // What was begun since the windows forgot the rest.
            self.leave_data_root(true);
            self.reopen_extensions(self.extensions.source().unopened());
            let Emptied { files_gone, wallets_gone, wakes_gone, domains } = self.cleared_root().empty(&leave);
            let left = ClearLeftBehind {
                data: !files_gone,
                credentials: is_done.is_err(),
                connectors: false,
                wallet: !wallets_gone,
                wakes: !wakes_gone,
            };
            (clear_abort_reason(left), Some(domains))
        } else {
            (Err(ClearAbortReason::WipeFailed), Some(self.cleared_root().read()))
        };
        let phase = self.data_clear.clear.finish(leave, done)?;
        self.show_what_is_left(domains);
        Ok(phase)
    }

    /// Shows every window what a clear left and tells every subscriber of the account. Reads and writes
    /// no file.
    fn show_what_is_left(&mut self, domains: Option<Box<ClearedDomains>>) {
        self.data_clear.left = None;
        self.workspace.unsaved_is_uncertain();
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
        let chats = self.conversation.cleared(again);
        self.data_clear.left = if again {
            self.windows.values_mut().for_each(WindowState::leave_session);
            None
        } else {
            self.workspaces_cleared();
            self.arrangement_cleared();
            self.language_cleared();
            let ids = self.windows.ids();
            let windows = self.windows.values_mut().map(WindowState::reset_for_data_clear);
            Some(Left { chats, windows: ids.into_iter().zip(windows).collect() })
        };
        self.kernel.redraw();
    }

    /// Nothing of the data root was removed after [`Self::leave_data_root`]: its windows and chats go on.
    fn return_to_data_root(&mut self) {
        let Some(Left { chats, windows }) = self.data_clear.left.take() else { return };
        self.workspaces_returned();
        self.workspace.unsaved_is_uncertain();
        self.arrangement_returned();
        self.language_returned();
        for (window, left) in windows {
            let writes = self.draft_key(window).is_some_and(|key| !self.message_written(&key).is_empty());
            if let Some(state) = self.windows.get_mut(&window) {
                if let Some((folder, page)) = left.other_folder(state.chat.as_ref()) {
                    self.workspace.park_again(window, folder, page);
                }
                state.return_after_data_clear(left, writes);
            }
        }
        self.conversation.returned(chats);
        self.kernel.redraw();
    }

    fn cleared_root(&self) -> ClearedRoot {
        ClearedRoot {
            wiper: self.data_clear.wiper.clone(),
            app_state: self.workspace.app_state(),
            engine_database: self.data_clear.engine_database.clone(),
            settings: self.settings.store(),
            registration: Arc::clone(self.models.registration()),
            custom: self.models.endpoint_store().clone(),
            fence: self.fence(),
            journal: self.approvals.journal().clone(),
            egress: self.account.egress().cloned(),
            account: self.account.service().cloned(),
            web_surfaces: self.account.web_surfaces().cloned(),
            extensions: Arc::clone(self.extensions.shared()),
            packages: self.extensions.source().clone(),
            runtime_snapshot: self.extensions.runtime_snapshot().clone(),
            automations: Arc::clone(self.automation.shared()),
            wakes: self.wakes(),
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
        self.workspace.forget_last_folder();
        self.conversation.chats_erased();
        self.models_cleared(engine, custom);
        self.approvals_cleared(approvals);
        self.extensions_cleared(extensions);
        self.automations_cleared(automation);
        self.settings_cleared();
        self.look_at_runtimes().ok();
        self.kernel.redraw();
    }
}

impl DesktopHost {
    /// Starts the clear the question of `window` was about.
    pub fn clear_as_asked(&self, window: WindowId, level: ClearLevel) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        core.own::<ClearScope>().clear_nothing(window)?;
        core.press_clear(window, level)
    }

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
        let shut = (level == ClearLevel::Data).then(|| core.cloud.answering().shut());
        if level == ClearLevel::Data {
            core.runtimes.stop();
            crate::composition::local::cancel_root_writes(core.data_clear.root());
            let runtimes_done = core
                .runtimes
                .handle()
                .is_none_or(|runtimes| runtimes.stop_and_wait(until.saturating_duration_since(Instant::now())));
            let writers_done = crate::composition::local::wait_root_writes(core.data_clear.root(), until);
            if !runtimes_done || !writers_done {
                core.data_clear.clear.coordinator.report_failed(generation, ClearSubsystem::BackgroundWriters)?;
                core.kernel.redraw();
                return Err(core.data_clear.clear.failure());
            }
        }
        if !shut.as_ref().is_none_or(|shut| shut.drained(until)) {
            core.data_clear.clear.coordinator.report_failed(generation, ClearSubsystem::EngineSidecars)?;
            core.kernel.redraw();
            return Err(core.data_clear.clear.failure());
        }
        core.data_clear.clear.answers_shut = shut;
        // Every queued settings, memory, policy, approval, automation, extensions and endpoint
        // write lands before the writers count as drained, and every accepted prompt has been
        // handed to the engine, which reports for itself.
        core.finish_settings();
        core.stop_calls();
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
    /// every credential in memory and on disk, those of the connectors and of the wallet pages too, and starts a
    /// new account epoch. A data clear also removes everything inside the data root, and nothing outside it, then
    /// shows every window the first-run state: default settings, no memory, no typed drafts. Nothing goes while an
    /// engine or a terminal still runs.
    pub fn complete_clear(&self, generation: ClearGeneration) -> Result<ClearPhase, HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let now = core.kernel.clock.monotonic();
        core.data_clear.clear.coordinator.check_deadline(now);
        let authorized = core.data_clear.clear.coordinator.authorize_wipe(generation);
        core.data_clear.clear.answer_again();
        let authorization = authorized?;
        if authorization.level() == ClearLevel::Data {
            // Nothing the windows queued since the clear began may land after the wipe.
            core.finish_settings();
            core.stop_calls();
            core.finish_all();
        }
        let level = authorization.level();
        // An engine starts for whoever is signed in, so before that account goes.
        let signed_out = match level {
            ClearLevel::Credentials => {
                core.cleared_root().sign_out_of_connectors(core.server.engine().map(AsRef::as_ref))
            }
            ClearLevel::Data => None,
        };
        // Whatever runs by now ends first. When an engine just signed out connectors, give it the full
        // clear budget and never report "nothing was cleared" if it fails to stop after removing them.
        let wait_for = if signed_out.is_some() { CLEAR_WITHIN } else { TERMINALS_WITHIN };
        if !core.running(level).end(Instant::now() + wait_for) {
            let phase = if signed_out.is_some() {
                core.data_clear.clear.finish(authorization, Err(ClearAbortReason::WipeFailed))
            } else {
                core.data_clear.clear.coordinator.stopped(authorization, ClearSubsystem::EngineSidecars).cloned()
            };
            core.data_clear.clear.answer_again();
            core.kernel.redraw();
            return Ok(phase?);
        }
        let credentials_gone = core.account.service().is_some_and(|account| forget_account(account, level));
        if authorization.level() == ClearLevel::Data {
            if let Some(shut) = &core.data_clear.clear.answers_shut {
                shut.data_root_emptied();
            }
            core.leave_data_root(false);
        }
        core.clear_here(authorization, went(credentials_gone && signed_out.unwrap_or(true)))
    }
}
