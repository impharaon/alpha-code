//! Background lanes of the host: settings writes, memory jobs and the lanes of [`LaneName`]. What waits
//! for a disk, an engine or the network holds up only the work of its own lane. Results are applied only
//! when a window polls (or an off-frame caller waits).
//!
//! What becomes of a job, and what its end may still change, is in [`super::receipts`]. After a change of the
//! identity each ledger is looked at once more, on its own lane behind every older job, and that publishes
//! what those were not allowed to: the desk by the fence advance itself, the automations and the extensions
//! by [`HostCore::reread_ledgers`].
//!
//! A lane by itself is the kernel's ([`Kernel::lane`]). What waits here for all of them is the host's: what a use case
//! hands on once its job ended is work for another lane.

use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::JoinHandle;
use std::time::Duration;

use super::*;
use crate::shell::SystemAsk;

/// How often a live application looks at its schedule and its background work while no window draws.
/// A slot starts on time to the second, and two looks a second are nothing to a computer at rest.
pub(crate) const TICK_EVERY: Duration = Duration::from_millis(500);

/// The clock of a live application. The host lives on one thread and works only when something calls
/// it, and a window that draws nothing calls nothing: this thread wakes the host's thread at a fixed
/// pace, whether or not a window is open. It holds nothing of the host and ends when it is dropped.
pub(super) struct ScheduleTicker {
    /// Dropped to end the thread, which is waiting on the other end.
    stop: Option<mpsc::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl ScheduleTicker {
    fn start(every: Duration, wake: impl Fn() + Send + 'static) -> std::io::Result<Self> {
        let (stop, stopped) = mpsc::channel::<()>();
        let thread = std::thread::Builder::new().name("codepuppy-schedule-ticker".to_owned()).spawn(move || {
            while stopped.recv_timeout(every) == Err(RecvTimeoutError::Timeout) {
                wake();
            }
        })?;
        Ok(Self { stop: Some(stop), thread: Some(thread) })
    }
}

impl Drop for ScheduleTicker {
    /// Ends the thread and waits for it. It is either waiting, which ends at once, or handing over one
    /// wake, which waits for nothing.
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
    }
}

impl HostCore {
    #[cfg(test)]
    pub(super) fn finish_all(&mut self) {
        self.finish_awaited(|_| true);
    }

    /// Ends what the closing of a dialog began in `window`, which says so when that did not go.
    pub(super) fn end_with(&mut self, window: WindowId, done: Result<(), HostError>) {
        if let Err(error) = done {
            self.windows.tell(window, error);
        }
        self.kernel.redraw();
    }

    /// Waits for every prompt on its way in a lane that is `awaited`, then for every other queued job and for what
    /// the start still restores. Engine events use [`Self::finish_jobs`], so a slow prompt never holds them up.
    fn finish_awaited(&mut self, awaited: fn(&LaneName) -> bool) {
        self.finish_folders();
        // Sends that wait for the stored models go out before the ones on their way are waited for.
        self.finish_models().ok();
        self.finish_waiting_sends();
        self.finish_warm_up();
        let sends = [LaneName::Prompt].into_iter().chain(LaneName::COMMANDS).chain([LaneName::Control]);
        for lane in sends.filter(awaited) {
            let ended = self.kernel.lane(lane).finish();
            self.absorb_jobs(ended);
        }
        self.finish_engine_reads();
        self.finish_jobs();
        self.finish_start();
        let ended = self.kernel.lanes.account.finish();
        self.absorb_jobs(ended);
        // What an account change handed to the lanes above.
        self.finish_jobs();
        self.show_answered();
        self.kept_is_due();
        // The cloud lane, what a job that ended handed to another lane, and what a message waited for.
        let awaited = || LaneName::all().filter(awaited);
        while self.finish_waiting_sends()
            || self.store_kept()
            || awaited().any(|lane| self.kernel.lane(lane).pending() > 0)
        {
            for lane in awaited() {
                let ended = self.kernel.lane(lane).finish();
                self.absorb_jobs(ended);
            }
            self.finish_jobs();
        }
    }

    /// Waits until every window opened what it was asked to.
    fn finish_folders(&mut self) {
        loop {
            for window in self.windows.ids() {
                self.open_waiting(window);
            }
            let ended = self.kernel.lanes.folder.finish();
            if !self.absorb_jobs(ended) {
                return;
            }
        }
    }

    /// Waits for every queued change of what this computer keeps (the host, decision and automation
    /// lanes) and applies the results. Never from a press handler: programmatic calls, a data clear,
    /// tests and shutdown use it, so nothing they do can overtake a queued job.
    pub(super) fn finish_jobs(&mut self) {
        self.finish_ledgers();
        self.finish_decisions();
        // A lane that was full takes the look it owes once it was emptied.
        for _ in 0..2 {
            let owed = self.reread_ledgers();
            for lane in [LaneName::Automation, LaneName::Host] {
                let ended = self.kernel.lane(lane).finish();
                self.absorb_jobs(ended);
            }
            if !owed {
                return;
            }
        }
        // Its worker is gone: this path is off the frame, so the look is taken here.
        self.read_ledgers_here();
    }

    /// Waits for every queued decision and a fence advance that is due, and for nothing else.
    pub(super) fn finish_decisions(&mut self) {
        self.submit_due_fence();
        let ended = self.kernel.lanes.decision.finish();
        self.absorb_jobs(ended);
        // A fence advance the lane could not take is applied here: this path is off the frame.
        self.advance_fence_here();
    }
}

impl DesktopHost {
    /// Absorbs finished settings writes and memory jobs, without waiting. Returns whether any
    /// finished. A window's poll calls it every frame.
    pub fn poll_background(&self) -> bool {
        let mut core = self.core.borrow_mut();
        core.windows.values_mut().for_each(WindowState::frame_begins);
        // What nobody asks for just now waits while a clear removes what is stored: it may write there. At the end of
        // the application none of it begins either.
        if core.may_begin().is_ok() {
            core.restore_after_frame();
            // What a lane refused earlier is offered again first.
            core.submit_due_fence();
            core.look_for_lost();
            core.stop_calls_of_gone_chats();
            core.tell_again();
            core.keep_guide_left();
            core.offer_models_again();
            core.follow_seen_account();
            core.offer_ended_turns();
            core.open_taken_folders();
            core.follow_tool_rules();
            core.follow_calls();
            core.follow_sites();
            core.follow_data_root();
            core.wipe_ended_epochs();
            core.follow_lists();
            core.follow_renewal();
            for window in core.windows.ids() {
                if core.windows.get(&window).is_some_and(|state| state.links_ready) {
                    core.open_waiting(window);
                }
            }
        }
        let mut changed = core.absorb_settings();
        if LaneName::all().fold(false, |d, l| {
            let jobs = core.kernel.lane(l).drain();
            d | core.absorb_jobs(jobs)
        }) {
            core.conversation.wake_outgoing_backoff(true);
            changed = true;
        }
        core.begin_look_ups();
        let may_begin = core.may_begin().is_ok();
        if may_begin {
            core.read_recent_folders();
            core.begin_in_a_folder();
        }
        core.poll_workspaces();
        changed |= may_begin && core.sweep_connectors();
        if may_begin {
            core.follow_plugin_code();
        }
        changed |= core.show_answered();
        changed |= core.workspace.follow_connector_apps();
        changed |= core.forget_copied();
        changed |= core.follow_cloud_tasks();
        changed |= core.follow_engine();
        changed |= core.follow_shell();
        changed |= core.follow_updates();
        core.tell_of_approvals();
        core.tell_of_jobs();
        core.tell_plugins();
        core.own::<SystemScope>().forget_outcomes();
        changed |= core.follow_runtimes();
        changed |= core.follow_activity();
        core.follow_pictures();
        core.follow_palette();
        core.follow_connector_views();
        core.follow_preview_views();
        core.store_kept();
        changed
    }

    /// What `window` has the system do now.
    pub(crate) fn take_asks(&self, window: WindowId) -> Vec<SystemAsk> {
        let mut core = self.core.borrow_mut();
        let active = !core.kernel.is_ending && !core.kernel.has_ended;
        let quit = active && core.own::<SystemScope>().take_quit_for(window);
        let mut asks = core.windows.get_mut(&window).map(|state| std::mem::take(&mut state.asks)).unwrap_or_default();
        if quit {
            asks.push(SystemAsk::Quit);
        }
        asks
    }

    /// Keeps the host going without a window: every `every`, until [`Self::shutdown`], `wake` is called
    /// on a thread of its own, and has [`Self::run_due_work`] called on the thread of this host. Only a
    /// live application starts it, so a host on a manual clock moves when it is told to. A second call
    /// replaces the first ticker.
    pub fn start_background_schedule_ticker(
        &self,
        every: Duration,
        wake: impl Fn() + Send + 'static,
    ) -> std::io::Result<()> {
        // The one before ends first, so there is never a second thread.
        self.core.borrow_mut().kernel.ticker = None;
        let ticker = ScheduleTicker::start(every, wake)?;
        self.core.borrow_mut().kernel.ticker = Some(ticker);
        Ok(())
    }

    /// Whether [`Self::start_background_schedule_ticker`] has a thread running.
    pub fn is_ticking(&self) -> bool {
        let core = self.core.borrow();
        core.kernel
            .ticker
            .as_ref()
            .and_then(|ticker| ticker.thread.as_ref())
            .is_some_and(|thread| !thread.is_finished())
    }

    /// One turn of the host, with or without a window: starts what the schedule has due, noticing by
    /// itself that the computer slept, and takes in the background work that ended. It waits for
    /// nothing. Returns whether anything was started or changed.
    pub fn run_due_work(&self) -> bool {
        self.poll_automation_schedule() | self.poll_background()
    }

    /// Waits for every queued settings write, memory job, host job and prompt, and for no command: one may be at
    /// work until the user answers it. Nor for slides that are drawn, which nobody waits for. Never called from a
    /// frame: tests, the headless smoke run and shutdown use it.
    pub fn flush_background(&self) {
        self.flush_settings();
        self.flush_memory();
        self.core.borrow_mut().finish_awaited(|lane| !matches!(lane, LaneName::Command(_) | LaneName::Slides));
    }

    /// Jobs of every host lane accepted and not yet absorbed, prompts waiting for the engine and
    /// what it reported that no lane took yet.
    pub fn pending_background_jobs(&self) -> usize {
        let mut core = self.core.borrow_mut();
        let queued: usize = LaneName::all().map(|lane| core.kernel.lane(lane).pending()).sum();
        let starting = core.conversation.waiting() + usize::from(core.start.is_warming_up());
        queued + core.kernel.look_ups.waiting() + starting + core.server.waiting()
    }

    /// Keeps how a press of `window` was taken: a refused one is shown in the window that made it
    /// until a later press is accepted. The press itself changed nothing.
    pub(crate) fn record_intent_result(&self, window: WindowId, result: Result<(), HostError>) {
        self.core.borrow_mut().windows.answer(window, result);
    }

    /// Why the last press of `window`, or the background work it queued, failed; `None` once a later
    /// press was accepted.
    pub fn job_error(&self, window: WindowId) -> Option<HostError> {
        self.core.borrow().windows.get(&window).and_then(|state| state.job_error.clone())
    }
}
