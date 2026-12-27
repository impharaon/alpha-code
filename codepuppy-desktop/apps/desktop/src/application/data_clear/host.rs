//! Host integration for [`codepuppy_storage::data_clear::DataClearState`]: takes user presses,
//! carries out [`ClearEffect`]s, and delivers outcomes to an open or next settings window.

use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use super::steps::{ClearedDomains, ClearedRoot, Running, Shown, run_quiesce, run_wipe};
use super::{
    Around, ClearDone, ClearEffect, ClearScope, ClearTicket, ClearWriterKind, DesktopClearEffect, DesktopClearReceipt,
    Left,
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
        if ClearWriterKind::Download.applies_to(level) {
            self.runtimes.stop();
        }
        let (running, now) = (self.running(level), (self.kernel.clock.monotonic(), Instant::now()));
        let step = self.data_clear.clear.press(window, level, running, now)?;
        self.take_back_sends(|_| true);
        self.kernel.redraw();
        self.do_for_clear(vec![step]);
        Ok(())
    }

    /// Everything that runs now. Which of it a clear ends is said by its level.
    pub(super) fn running(&self, level: ClearLevel) -> Running {
        Running {
            engine: self.server.engine().cloned(),
            ownership: self.kernel.root_ownership(),
            pty: self.workspace.terminals().cloned(),
            answers: (level == ClearLevel::Data).then(|| self.cloud.answering().shut()),
            runtimes: self.runtimes.handle(),
            gate: Arc::clone(self.data_clear.clear.gate()),
            log: self.kernel.diagnostics.log().cloned(),
            log_held: AtomicBool::new(false),
        }
    }

    fn clear_step_ended(&mut self, receipt: DesktopClearReceipt) {
        self.settle_clear(receipt);
        self.clear_may_be_over();
    }

    fn clear_may_be_over(&mut self) {
        if !self.data_clear.is_running() {
            self.data_clear.direct = None;
            self.models_known();
            self.register_when_due();
        }
    }

    fn settle_clear(&mut self, receipt: DesktopClearReceipt) {
        let host_unstopped = self.host_unstopped_writers();
        let (now, at) = (self.kernel.clock.monotonic(), Instant::now());
        let (terminals, submitted) = (self.workspace.has_running_terminals(), self.kernel.submitted);
        let mut effects = Vec::new();
        self.data_clear.clear.settle(receipt, &Around { host_unstopped, terminals, submitted, now, at }, &mut effects);
        self.kernel.redraw();
        self.do_for_clear(effects);
    }

    fn do_for_clear(&mut self, effects: Vec<DesktopClearEffect>) {
        for effect in effects {
            match effect {
                ClearEffect::Quiesce(step) => self.queue_clear(step.ticket, move || run_quiesce(step)),
                ClearEffect::Leave { again } => self.leave_data_root(again),
                ClearEffect::Return => self.return_to_data_root(),
                ClearEffect::Wipe(step) => {
                    let is_alone = self.host_unstopped_writers().is_empty();
                    let (ticket, root, writes) = (step.ticket, self.cleared_root(), Arc::clone(&self.kernel.writes));
                    self.queue_clear(ticket, move || run_wipe(step, &root, &writes));
                    self.data_clear.clear.wipe_queued(ticket, is_alone.then_some(self.kernel.submitted));
                }
                ClearEffect::WipeHere(step) => {
                    let (root, writes) = (self.cleared_root(), Arc::clone(&self.kernel.writes));
                    self.settle_clear(run_wipe(step, &root, &writes));
                }
                ClearEffect::Show { shown, running } => {
                    self.show_what_is_left(shown);
                    drop(running);
                }
                ClearEffect::DeliverOutcome { asked_window } => {
                    let target = asked_window
                        .filter(|window| self.windows.contains_key(window))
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
        let step = Job::on(LaneName::Engine, step).asked_in(ticket.window).within(&[]).lost_untold();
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

    fn show_what_is_left(&mut self, shown: Option<Shown>) {
        self.data_clear.left = None;
        self.workspace.unsaved_is_uncertain();
        self.sign_in_cleared();
        match shown {
            Some(Shown::Everything(domains)) => self.show_cleared(*domains),
            Some(Shown::Extensions(look)) => self.extensions_cleared(*look),
            None => {}
        }
        self.kernel.redraw();
        self.publish_account();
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
        self.release_terminals();
        self.kernel.redraw();
    }

    /// Has the ledger of the packages opened again once the data root is back.
    pub(in crate::application) fn follow_data_root(&mut self) {
        let is_back = |owner: codepuppy_platform::RootOwnership| owner.is_of(self.data_clear.root());
        if self.data_clear.is_ledger_closed && self.kernel.root_ownership().is_none_or(is_back) {
            self.data_clear.is_ledger_closed = self.retry_extensions().is_err();
        }
    }

    fn return_to_data_root(&mut self) {
        let extensions = self.extensions.shared().lock().unwrap_or_else(PoisonError::into_inner);
        self.data_clear.is_ledger_closed = extensions.is_unreadable();
        drop(extensions);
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
        let running = core.running(level);
        // Whoever began it reports the engine.
        let beside = ClearWriterKind::ended_by(level)
            .filter(|kind| matches!(kind, ClearWriterKind::Download | ClearWriterKind::Shell));
        let writing: BTreeSet<_> = beside.filter(|kind| !running.ends(*kind, until)).collect();
        let held_up = if !writing.is_empty() {
            Some((ClearSubsystem::BackgroundWriters, writing))
        } else if !running.has_answered(until) {
            Some((ClearSubsystem::EngineSidecars, BTreeSet::from([ClearWriterKind::Engine])))
        } else {
            None
        };
        let now = core.kernel.clock.monotonic();
        core.kernel.redraw();
        if let Some((subsystem, writing)) = held_up {
            core.data_clear.clear.report_direct(generation, subsystem, false, now)?;
            return Err(HostError::ClearNotStopped(writing));
        }
        core.data_clear.direct = Some(Arc::new(running));
        core.finish_settings();
        core.stop_calls();
        core.finish_all();
        let now = core.kernel.clock.monotonic();
        let reported = core.data_clear.clear.report_direct(generation, ClearSubsystem::BackgroundWriters, true, now);
        core.data_clear.answer_again();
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
        let running = core.data_clear.direct.clone().ok_or(ClearError::WrongPhase)?;
        let (now, mut effects) = ((core.kernel.clock.monotonic(), Instant::now()), Vec::new());
        let begun = core.data_clear.clear.wipe_direct(generation, running, now, &mut effects);
        core.data_clear.answer_again();
        begun?;
        if core.data_clear.running_level() == Some(ClearLevel::Data) {
            core.finish_settings();
            core.stop_calls();
            core.finish_all();
        }
        core.do_for_clear(effects);
        core.clear_may_be_over();
        Ok(core.data_clear.clear.phase().clone())
    }
}
