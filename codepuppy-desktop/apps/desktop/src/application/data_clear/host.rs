//! Host integration for [`codepuppy_storage::data_clear::DataClearState`]: takes user presses,
//! carries out [`ClearEffect`]s, and delivers outcomes to an open or next settings window.

use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use codepuppy_storage::data_clear::ClearFailure;
use codepuppy_workspace::{ClearAbortReason, WipeAuthorization};

use super::steps::{ClearedDomains, ClearedRoot, Running, forget_account, run_quiesce, run_wipe};
use super::{
    Around, CLEAR_WITHIN, ClearDone, ClearEffect, ClearScope, ClearTicket, ClearWriterKind, DesktopClearEffect,
    DesktopClearReceipt, Left, TERMINALS_WITHIN, clear_abort_reason, went,
};
use crate::application::*;
use crate::bindings::dialog::ClearQuestion;
use crate::runtime::ResourceKind;

impl Own<'_, ClearScope> {
    pub(in crate::application) fn ask_what_to_clear(&mut self, window: WindowId) -> Result<(), HostError> {
        self.question(window, Some(ClearQuestion::What))
    }

    pub(in crate::application) fn clear_nothing(&mut self, window: WindowId) -> Result<(), HostError> {
        self.question(window, None)
    }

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

    fn press_clear(&mut self, window: WindowId, level: ClearLevel) -> Result<(), HostError> {
        self.kernel.lanes.engine.has_room()?;
        if level == ClearLevel::Data {
            self.runtimes.stop();
        }
        let answers = (level == ClearLevel::Data).then(|| self.cloud.answering().shut());
        let mut running = self.running(level);
        running.answers = answers;
        let step =
            self.data_clear.clear.press(window, level, running, (self.kernel.clock.monotonic(), Instant::now()))?;
        self.take_back_sends(|_| true);
        self.kernel.redraw();
        self.do_for_clear(vec![step]);
        Ok(())
    }

    fn running(&self, level: ClearLevel) -> Running {
        let is_data = level == ClearLevel::Data;
        Running {
            level,
            engine: self.server.engine().cloned(),
            ownership: self.kernel.root_ownership(),
            pty: self.workspace.terminals().cloned().filter(|_| is_data),
            answers: None,
            runtimes: is_data.then(|| self.runtimes.handle()).flatten(),
            gate: Some(Arc::clone(self.data_clear.clear.gate())),
            log: is_data.then(|| self.kernel.diagnostics.log().cloned()).flatten(),
            log_held: AtomicBool::new(false),
        }
    }

    fn clear_step_ended(&mut self, receipt: DesktopClearReceipt) {
        let around = Around {
            host_unstopped: self.host_unstopped_writers(),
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
            self.models_known();
            self.register_when_due();
        }
    }

    fn do_for_clear(&mut self, effects: Vec<DesktopClearEffect>) {
        for effect in effects {
            match effect {
                ClearEffect::Quiesce(step) => self.queue_clear(step.ticket, move || run_quiesce(step)),
                ClearEffect::Leave { again } => self.leave_data_root(again),
                ClearEffect::Return => self.return_to_data_root(),
                ClearEffect::Wipe(step) => {
                    let mut alone = true;
                    if step.level == ClearLevel::Data {
                        self.release_terminals();
                        alone = self.host_unstopped_writers().is_empty();
                    }
                    let (ticket, root, writes) = (step.ticket, self.cleared_root(), Arc::clone(&self.kernel.writes));
                    self.queue_clear(ticket, move || run_wipe(step, &root, &writes));
                    self.data_clear.clear.wipe_queued(ticket, alone.then_some(self.kernel.submitted));
                }
                ClearEffect::WipeHere { leave, running } => {
                    if running.end(Instant::now()).is_empty() {
                        if let Some(account) = self.account.service() {
                            forget_account(account, leave.level());
                        }
                        self.clear_here(leave, Err(ClearAbortReason::WipeFailed), &running.log_held).ok();
                    } else {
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
                ClearEffect::DeliverOutcome { asked_window } => {
                    let target = self
                        .windows
                        .contains_key(&asked_window)
                        .then_some(asked_window)
                        .or_else(|| self.windows.on_page(Surface::Settings).into_iter().next());
                    if let Some(window) = target
                        && let Some(error) = self.data_clear.take_unshown_error()
                    {
                        self.windows.tell(window, error);
                    }
                }
            }
        }
    }

    fn queue_clear(&mut self, ticket: ClearTicket, step: impl FnOnce() -> DesktopClearReceipt + Send + 'static) {
        let step = move || -> Settle<ClearScope> {
            let receipt = step();
            Box::new(move |_, _, effects| {
                effects.settle(ClearDone::Step(receipt));
                None
            })
        };
        let step = Job::on(LaneName::Engine, step).asked_in(ticket.window()).within(&[]).lost_untold();
        let queued =
            self.submit(step.if_lost(move |_, _, effects| {
                effects.settle(ClearDone::Step(ticket.lost(Some(HostError::Interrupted))))
            }));
        if queued.is_err() {
            self.clear_step_ended(ticket.lost(None));
        }
    }

    fn host_unstopped_writers(&mut self) -> BTreeSet<ClearWriterKind> {
        self.absorb_settings();
        let mut unstopped = BTreeSet::new();
        if self.settings.pending() > 0 || self.kernel.holds_up_a_clear() {
            unstopped.insert(ClearWriterKind::Storage);
        }
        if self.conversation.is_starting()
            || self.server.engine().is_some_and(|engine| !engine.registry().is_dormant(ResourceKind::Engine))
        {
            unstopped.insert(ClearWriterKind::Engine);
        }
        unstopped
    }

    fn clear_here(
        &mut self,
        leave: WipeAuthorization,
        is_done: Result<(), ClearAbortReason>,
        log_held: &AtomicBool,
    ) -> Result<ClearPhase, HostError> {
        let writes = Arc::clone(&self.kernel.writes);
        let (done, domains) = if leave.level() == ClearLevel::Credentials {
            let root = self.cleared_root();
            let forgotten = [root.forget_keys(&leave), root.forget_wallets()] == [true, true];
            self.extensions_cleared(root.look());
            (is_done.and(went(forgotten)), None)
        } else if let Some(_alone) = writes.shut(Instant::now()) {
            self.leave_data_root(true);
            self.reopen_extensions(self.extensions.source().unopened());
            let emptied = self.cleared_root().empty(&leave, log_held);
            if emptied.foreign_root {
                self.return_to_data_root();
                self.data_clear.clear.record_unshown(ClearFailure::ForeignRoot);
                let phase = self.data_clear.clear.finish(leave, Err(ClearAbortReason::WipeFailed))?;
                self.data_clear.answer_again();
                return Ok(phase);
            }
            let left = ClearLeftBehind {
                data: !emptied.data_gone,
                credentials: is_done.is_err(),
                connectors: !emptied.connectors_gone,
                wallet: !emptied.wallets_gone,
                wakes: !emptied.wakes_gone,
            };
            (clear_abort_reason(left), emptied.domains)
        } else {
            (Err(ClearAbortReason::WipeFailed), Some(self.cleared_root().read()))
        };
        let phase = self.data_clear.clear.finish(leave, done)?;
        self.show_what_is_left(domains);
        Ok(phase)
    }

    fn show_what_is_left(&mut self, domains: Option<Box<ClearedDomains>>) {
        self.data_clear.left = None;
        self.workspace.unsaved_is_uncertain();
        self.sign_in_cleared();
        if let Some(domains) = domains {
            self.show_cleared(*domains);
        }
        self.kernel.redraw();
        self.publish_account();
        self.data_clear.answer_again();
    }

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
        let ownership = self.kernel.root_ownership();
        let wiper = self
            .data_clear
            .wiper
            .clone()
            .with_wiper(Arc::new(crate::composition::local::PlatformOwnedRootWiper(ownership.clone())));
        ClearedRoot {
            wiper,
            ownership,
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
    pub fn clear_as_asked(&self, window: WindowId, level: ClearLevel) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        core.own::<ClearScope>().clear_nothing(window)?;
        core.press_clear(window, level)
    }

    pub fn clear_phase(&self) -> ClearPhase {
        self.core.borrow().data_clear.clear.phase().clone()
    }

    pub fn begin_clear(&self, level: ClearLevel, deadline_ms: u64) -> Result<ClearGeneration, HostError> {
        let until = Instant::now() + Duration::from_millis(deadline_ms);
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let now = core.kernel.clock.monotonic();
        let generation = core.data_clear.clear.begin_direct(level, now, deadline_ms, until)?;
        let shut = (level == ClearLevel::Data).then(|| core.cloud.answering().shut());
        if level == ClearLevel::Data {
            core.runtimes.stop();
            let mut unstopped = BTreeSet::new();
            if let Some(runtimes) = core.runtimes.handle()
                && !runtimes.stop_and_wait(until.saturating_duration_since(Instant::now()))
            {
                unstopped.insert(ClearWriterKind::Download);
            }
            unstopped.extend(core.data_clear.clear.gate().wait_for_scope(ClearLevel::Data, until));
            if !unstopped.is_empty() {
                let now = core.kernel.clock.monotonic();
                core.data_clear.clear.report_direct(generation, ClearSubsystem::BackgroundWriters, false, now)?;
                core.kernel.redraw();
                return Err(HostError::ClearNotStopped(unstopped));
            }
        }
        if !shut.as_ref().is_none_or(|shut| shut.drained(until)) {
            let now = core.kernel.clock.monotonic();
            core.data_clear.clear.report_direct(generation, ClearSubsystem::EngineSidecars, false, now)?;
            core.kernel.redraw();
            return Err(HostError::ClearNotStopped(BTreeSet::from([ClearWriterKind::Engine])));
        }
        core.data_clear.answers_shut = shut;
        core.finish_settings();
        core.stop_calls();
        core.finish_all();
        let now = core.kernel.clock.monotonic();
        let reported =
            core.data_clear.clear.report_direct(generation, ClearSubsystem::BackgroundWriters, true, now).map(|_| ());
        core.data_clear.answer_again();
        core.kernel.redraw();
        reported?;
        Ok(generation)
    }

    pub fn report_clear(
        &self,
        generation: ClearGeneration,
        subsystem: ClearSubsystem,
        drained: bool,
    ) -> Result<ClearPhase, HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let now = core.kernel.clock.monotonic();
        let reported = core.data_clear.clear.report_direct(generation, subsystem, drained, now)?;
        core.data_clear.answer_again();
        core.kernel.redraw();
        Ok(reported)
    }

    pub fn complete_clear(&self, generation: ClearGeneration) -> Result<ClearPhase, HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let direct_until = core.data_clear.clear.direct_deadline();
        let now = core.kernel.clock.monotonic();
        let authorized = core.data_clear.clear.authorize_direct(generation, now);
        core.data_clear.answer_again();
        let authorization = authorized?;
        if authorization.level() == ClearLevel::Data {
            core.finish_settings();
            core.stop_calls();
            core.finish_all();
        }
        let level = authorization.level();
        let signed_out = match level {
            ClearLevel::Credentials => {
                core.cleared_root().sign_out_of_connectors(core.server.engine().map(AsRef::as_ref))
            }
            ClearLevel::Data => None,
        };
        let until = if signed_out.is_some() {
            Instant::now() + CLEAR_WITHIN
        } else if let Some(until) = direct_until {
            until
        } else {
            Instant::now() + TERMINALS_WITHIN
        };
        let running = core.running(level);
        if !running.end(until).is_empty() {
            let phase = if signed_out.is_some() {
                core.data_clear.clear.finish(authorization, Err(ClearAbortReason::WipeFailed))
            } else {
                core.data_clear.clear.stopped_direct(authorization, ClearSubsystem::EngineSidecars)
            };
            core.data_clear.answer_again();
            core.kernel.redraw();
            return Ok(phase?);
        }
        let credentials_gone = core.account.service().is_some_and(|account| forget_account(account, level));
        if authorization.level() == ClearLevel::Data {
            if let Some(shut) = &core.data_clear.answers_shut {
                shut.data_root_emptied();
            }
            core.leave_data_root(false);
        }
        core.clear_here(authorization, went(credentials_gone && signed_out.unwrap_or(true)), &running.log_held)
    }
}
