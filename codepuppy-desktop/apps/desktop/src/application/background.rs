//! Background lanes of the host: settings writes, memory jobs and the lanes of [`LaneName`]. What waits
//! for a disk, an engine or the network holds up only the work of its own lane. Results are applied only
//! when a window polls (or an off-frame caller waits).
//!
//! What becomes of a job, and what its end may still change, is in [`super::receipts`]. After a change of the
//! identity each ledger is looked at once more, on its own lane behind every older job, and that publishes
//! what those were not allowed to: the desk by the fence advance itself, the automations and the extensions
//! by [`HostCore::reread_ledgers`].

use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::JoinHandle;
use std::time::Duration;

use super::kernel::HostLane;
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
    pub(super) const fn lane(&mut self, name: LaneName) -> &mut HostLane {
        match name {
            LaneName::Host => &mut self.kernel.lanes.host,
            LaneName::Request(at) => &mut self.kernel.lanes.request[at as usize],
            LaneName::Decision => &mut self.kernel.lanes.decision,
            LaneName::Automation => &mut self.kernel.lanes.automation,
            LaneName::Prompt => &mut self.kernel.lanes.prompt,
            LaneName::Command(at) => &mut self.kernel.lanes.command[at as usize],
            LaneName::Control => &mut self.kernel.lanes.control,
            LaneName::Account => &mut self.kernel.lanes.account,
            LaneName::Cloud => &mut self.kernel.lanes.cloud,
            LaneName::Files => &mut self.kernel.lanes.files,
            LaneName::Folder => &mut self.kernel.lanes.folder,
            LaneName::Terminal => &mut self.kernel.lanes.terminal,
            LaneName::Engine => &mut self.kernel.lanes.engine,
            LaneName::ConnectorSignIn => &mut self.kernel.lanes.connector_sign_in,
            LaneName::ExtensionIo => &mut self.kernel.lanes.extension_io,
            LaneName::Models => &mut self.kernel.lanes.models,
            LaneName::Update => &mut self.kernel.lanes.update,
        }
    }

    /// Whether anything of the account is on its way, or what came of it is not kept yet.
    pub(super) fn is_fetching(&self) -> bool {
        let lanes = &self.kernel.lanes;
        [&lanes.account, &lanes.cloud, &lanes.host].into_iter().any(|lane| lane.pending() > 0)
    }

    /// Whether a lane has work that may write something. A look-up does not, however long it takes, nor does
    /// what draws the screens of the terminals or asks a provider of models, and an update writes nowhere near the
    /// data root.
    pub(super) fn has_writes(&mut self) -> bool {
        let writes = |lane: &LaneName| {
            !matches!(lane, LaneName::Request(_) | LaneName::Terminal | LaneName::Models | LaneName::Update)
        };
        LaneName::ALL.into_iter().filter(writes).any(|lane| self.lane(lane).pending() > 0)
    }

    /// Waits for every prompt on its way, then for every other queued job and for what the start
    /// still restores. For a data clear, tests and shutdown: engine events use
    /// [`Self::finish_jobs`], so a slow prompt never holds them up.
    pub(super) fn finish_all(&mut self) {
        self.finish_awaited(|_| true);
    }

    /// [`Self::finish_all`] for the lanes that are `awaited`.
    fn finish_awaited(&mut self, awaited: fn(&LaneName) -> bool) {
        self.finish_folders();
        // Sends that wait for the stored models go out before the ones on their way are waited for.
        self.finish_models().ok();
        self.finish_waiting_sends();
        self.finish_warm_up();
        let sends = [LaneName::Prompt].into_iter().chain(LaneName::COMMANDS).chain([LaneName::Control]);
        for lane in sends.filter(awaited) {
            let ended = self.lane(lane).finish();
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
        self.unsent_is_due();
        // The cloud lane, what a job that ended handed to another lane, and what a message waited for.
        let awaited = || LaneName::ALL.into_iter().filter(awaited);
        while self.finish_waiting_sends() || self.store_unsent() || awaited().any(|lane| self.lane(lane).pending() > 0)
        {
            for lane in awaited() {
                let ended = self.lane(lane).finish();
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
                let ended = self.lane(lane).finish();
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
        // What nobody asks for just now waits while a clear removes what is stored: it may write there.
        if !core.data_clear.is_running() {
            core.restore_after_frame();
            // What a lane refused earlier is offered again first: a fence advance and the wipe of ended epochs.
            core.submit_due_fence();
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
        for lane in LaneName::ALL {
            let ended = core.lane(lane).drain();
            changed |= core.absorb_jobs(ended);
        }
        core.begin_look_ups();
        core.poll_workspaces();
        changed |= !core.data_clear.is_running() && core.sweep_connectors();
        if !core.data_clear.is_running() {
            core.follow_plugin_code();
        }
        changed |= core.show_answered();
        changed |= core.forget_copied();
        changed |= core.follow_engine();
        changed |= core.follow_shell();
        changed |= core.follow_updates();
        core.tell_of_approvals();
        core.tell_of_jobs();
        core.forget_outcomes();
        changed |= core.follow_runtimes();
        core.follow_palette();
        core.follow_preview_views();
        core.store_unsent();
        changed
    }

    /// What `window` has the system do now.
    pub(crate) fn take_asks(&self, window: WindowId) -> Vec<SystemAsk> {
        let mut core = self.core.borrow_mut();
        core.windows.get_mut(&window).map(|state| std::mem::take(&mut state.asks)).unwrap_or_default()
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
    /// work until the user answers it. Never called from a frame: tests, the headless smoke run and shutdown use it.
    pub fn flush_background(&self) {
        self.flush_settings();
        self.flush_memory();
        self.core.borrow_mut().finish_awaited(|lane| !matches!(lane, LaneName::Command(_)));
    }

    /// Jobs of every host lane accepted and not yet absorbed, prompts waiting for the engine and
    /// what it reported that no lane took yet.
    pub fn pending_background_jobs(&self) -> usize {
        let core = self.core.borrow();
        let kept = [
            &core.kernel.lanes.host,
            &core.kernel.lanes.decision,
            &core.kernel.lanes.automation,
            &core.kernel.lanes.account,
        ];
        let engine = [&core.kernel.lanes.prompt, &core.kernel.lanes.control, &core.kernel.lanes.engine];
        let outside = [
            &core.kernel.lanes.cloud,
            &core.kernel.lanes.files,
            &core.kernel.lanes.folder,
            &core.kernel.lanes.terminal,
            &core.kernel.lanes.connector_sign_in,
            &core.kernel.lanes.extension_io,
            &core.kernel.lanes.models,
            &core.kernel.lanes.update,
        ];
        let several = core.kernel.lanes.command.iter().chain(&core.kernel.lanes.request);
        let queued: usize = kept.into_iter().chain(engine).chain(outside).chain(several).map(SerialLane::pending).sum();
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
