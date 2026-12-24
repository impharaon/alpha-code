//! Background lanes of the host: settings writes, memory jobs and the lanes of [`LaneName`]. What waits
//! for a disk, an engine or the network holds up only the work of its own lane. Results are applied only
//! when a window polls (or an off-frame caller waits), each under the window and fence it was asked for.
//!
//! One rule holds for every receipt: what it says about an identity (approval requests, an answer, a
//! window's failure) and the views it read are taken only while the fence it was asked under is still the
//! current one. After a change of the fence each ledger is looked at once more, on its own lane behind
//! every older job, and that publishes what those were not allowed to: the desk by the fence advance
//! itself, the automations and the extensions by [`HostCore::reread_ledgers`]. A prompt is settled by its
//! message id under the account it was sent for: an engine that restarted since does not lose its answer.

use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::JoinHandle;
use std::time::Duration;

use super::*;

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

/// The change finished lane work makes to the host, on the thread that owns it. It is told what the
/// work was asked under and whether that is still the current fence: when it is not, it takes back
/// what was marked as on its way and shows nothing it found. The window it was asked for may have
/// closed. A failure it returns shows in that window while the fence is current.
pub(super) type HostApply = Box<dyn FnOnce(&mut HostCore, &ReceiptTag, bool) -> Option<HostError> + Send>;

/// Puts back what was marked as on its way when the worker ended before the work did.
pub(super) type HostAbort = Box<dyn FnOnce(&mut HostCore, &ReceiptTag) + Send>;

impl HostCore {
    /// Queues a memory job of this host's scope.
    pub(super) fn submit_memory(&mut self, purpose: MemoryPurpose, request: MemoryRequest) {
        let job = MemoryJob { purpose, scope: self.settings.memory_scope.clone(), request };
        self.kernel.submitted += 1;
        self.settings.memory.submit(job);
    }

    /// Applies finished memory jobs to the windows they are for. Results of another scope are not
    /// this host's and are dropped.
    pub(super) fn absorb_memory(&mut self, ready: Vec<MemoryDone>) -> bool {
        if ready.is_empty() {
            return false;
        }
        for MemoryDone { purpose, seq, scope, saved_text, result } in ready {
            if scope != self.settings.memory_scope {
                continue;
            }
            match purpose {
                MemoryPurpose::Observe(only) => {
                    for (window, state) in self.windows.iter_mut() {
                        if only.is_none_or(|only| only == *window) {
                            state.memory.observe(result.clone());
                        }
                    }
                }
                MemoryPurpose::Reload(window) => {
                    if let Some(state) = self.windows.get_mut(&window) {
                        state.memory.reload(result);
                    }
                }
                MemoryPurpose::Write(window) => {
                    // Every other window adopts what the write left, whatever the outcome.
                    let stored = match &result {
                        Ok(projection) => Some(projection.clone()),
                        Err(codepuppy_workspace::MemoryError::RevisionConflict { current }) => {
                            Some((**current).clone())
                        }
                        Err(_) => None,
                    };
                    for (other, state) in self.windows.iter_mut() {
                        if *other == window {
                            state.memory.written(seq, saved_text.as_deref(), result.clone());
                        } else if let Some(stored) = &stored {
                            state.memory.observe(Ok(stored.clone()));
                        }
                    }
                }
            }
        }
        self.kernel.generation += 1;
        true
    }

    /// Applies finished settings writes to the windows that asked for them.
    pub(super) fn absorb(&mut self, ready: Vec<WriteDone>) -> bool {
        if ready.is_empty() {
            return false;
        }
        let published = self.settings.shared_snapshot();
        for WriteDone { window, seq, effect } in ready {
            let Some(state) = self.windows.get_mut(&window) else { continue };
            match effect {
                SettingsEffect::Committed { .. } => {
                    // An older edit landing after a newer one was refused does not answer for it.
                    state.settings_error.committed(seq);
                    state.scheme_saved(seq);
                    // The window now shows its own commit; its next edit is based on it.
                    if let Some(presented) = state.presented.as_mut() {
                        presented.settings.clone_from(&published.ui);
                    }
                    // A typed value that is now the committed one is no longer a draft.
                    let ui = published.ui.as_ref().map(|authority| &authority.value);
                    let endpoints = published.endpoints.as_ref();
                    state.text_drafts.retain(|field, draft| {
                        field.committed(ui, endpoints).is_none_or(|committed| !field.settled(draft, &committed))
                    });
                }
                // The page says it beside the control, once: the scheme holds for this window, unsaved.
                SettingsEffect::Refused(_) if published.ui.is_none() && state.scheme_unsaved(seq) => {}
                SettingsEffect::Refused(code) => state.settings_error.refused(seq, code),
            }
        }
        self.sync_preference(&published);
        self.kernel.generation += 1;
        true
    }

    /// Hands `work` to the lane of `job`, tagged with `window` and the current fence, after whatever
    /// the start still has to restore on that lane. A full or stopped lane refuses at once; the work
    /// never runs on this thread.
    pub(super) fn submit_job(
        &mut self,
        window: Option<WindowId>,
        job: HostJob,
        work: impl FnOnce() -> HostOutcome + Send + 'static,
    ) -> Result<(), TaskSubmitError> {
        self.restore_before(job.lane())?;
        self.queue_job(window, job, work)
    }

    /// Runs `work` on `lane`, off the frame, and applies what it returns when the lane is drained: a
    /// use case settles its own background work here, in its own module. Refused at once, with
    /// nothing run, by a lane that is full or stopped. Work whose worker ended first tells its window
    /// [`HostError::Interrupted`]. What a change queues again without an end is waited for without
    /// one ([`Self::finish_all`]).
    pub(super) fn submit_lane_work(
        &mut self,
        window: Option<WindowId>,
        lane: LaneName,
        work: impl FnOnce() -> HostApply + Send + 'static,
    ) -> Result<(), TaskSubmitError> {
        self.submit_job(window, HostJob::Work { lane, on_abort: None }, move || HostOutcome::Apply(work()))
    }

    /// [`Self::submit_lane_work`] for work whose use case marked something as on its way: `on_abort`
    /// puts that back when the worker ended first.
    pub(super) fn submit_lane_work_or(
        &mut self,
        window: Option<WindowId>,
        lane: LaneName,
        on_abort: impl FnOnce(&mut HostCore, &ReceiptTag) + Send + 'static,
        work: impl FnOnce() -> HostApply + Send + 'static,
    ) -> Result<(), TaskSubmitError> {
        let job = HostJob::Work { lane, on_abort: Some(Box::new(on_abort)) };
        self.submit_job(window, job, move || HostOutcome::Apply(work()))
    }

    /// Hands `work` to the lane of `job` as it is.
    pub(super) fn queue_job(
        &mut self,
        window: Option<WindowId>,
        job: HostJob,
        work: impl FnOnce() -> HostOutcome + Send + 'static,
    ) -> Result<(), TaskSubmitError> {
        let tag = ReceiptTag { window, fence: self.fence() };
        self.kernel.submitted += 1;
        let stops = job.stops_a_turn();
        let lane = self.lane(job.lane());
        let queued = if stops { lane.submit_kept((tag, job), work) } else { lane.submit((tag, job), work) };
        queued.map_err(|refused| refused.reason)
    }

    pub(super) const fn lane(&mut self, name: LaneName) -> &mut SerialLane<HostOutcome, JobTicket> {
        match name {
            LaneName::Host => &mut self.kernel.lanes.host,
            LaneName::Decision => &mut self.kernel.lanes.decision,
            LaneName::Automation => &mut self.kernel.lanes.automation,
            LaneName::Prompt => &mut self.kernel.lanes.prompt,
            LaneName::Control => &mut self.kernel.lanes.control,
            LaneName::Account => &mut self.kernel.lanes.account,
            LaneName::Cloud => &mut self.kernel.lanes.cloud,
            LaneName::Files => &mut self.kernel.lanes.files,
            LaneName::Folder => &mut self.kernel.lanes.folder,
            LaneName::Engine => &mut self.kernel.lanes.engine,
            LaneName::ConnectorSignIn => &mut self.kernel.lanes.connector_sign_in,
            LaneName::ExtensionIo => &mut self.kernel.lanes.extension_io,
        }
    }

    /// Applies the background jobs that ended, in submission order. Returns whether any did.
    pub(super) fn absorb_jobs(&mut self, ended: Vec<LaneOutcome<HostOutcome, JobTicket>>) -> bool {
        if ended.is_empty() {
            return false;
        }
        for outcome in ended {
            let receipt = match outcome {
                LaneOutcome::Completed { meta: (tag, _), result } => Receipt { tag, outcome: result },
                LaneOutcome::Aborted { meta: (tag, job) } => Receipt { tag, outcome: HostOutcome::Aborted(job) },
            };
            self.absorb_job(receipt);
        }
        self.kernel.generation += 1;
        true
    }

    fn absorb_job(&mut self, receipt: Receipt<HostOutcome>) {
        let current = receipt.is_current(&self.fence());
        // Until the desk itself is under the current fence, nothing it says is the current identity's.
        let desk_current = current && self.approvals.fence_due.is_none();
        let Receipt { tag, outcome } = receipt;
        let failure = match outcome {
            // The endpoint document belongs to the data root, not to an account: what is on disk is
            // always the models domain's list.
            HostOutcome::CustomProviders { seq, written } => self.custom_saved(seq, written).err(),
            HostOutcome::Approval { result, view } => {
                if !desk_current {
                    return;
                }
                self.approvals.view = *view;
                let failure = result.as_ref().err().cloned().map(HostError::from);
                if let Some(state) = tag.window.and_then(|window| self.windows.get_mut(&window)) {
                    state.approval_outcome = Some(result);
                }
                failure
            }
            HostOutcome::FenceAdvanced(view) => {
                if desk_current {
                    self.approvals.view = *view;
                }
                None
            }
            HostOutcome::Automation { result, view } => {
                if !current {
                    return;
                }
                self.automation.view = view;
                result.err().map(HostError::from)
            }
            HostOutcome::Extensions { result, removed, view } => {
                let window = tag.window.and_then(|window| self.windows.get_mut(&window));
                if let (Some(removed), Some(state)) = (removed, window)
                    && state.customization.selected.as_ref() == Some(&removed)
                {
                    state.customization.selected = None;
                }
                if !current {
                    return;
                }
                self.show_extensions(view);
                result.err().map(HostError::from)
            }
            HostOutcome::PreviewRead { window, request, read } => {
                // The fence change asked for its own read; this one is awaited by no pane.
                if current {
                    self.deliver_read(window, request, read);
                }
                None
            }
            HostOutcome::Prompt { key, message_id, receipt } => {
                self.prompt_ended(&tag, &key, &message_id, receipt);
                None
            }
            HostOutcome::Control { control, result } => self.control_ended(control, result, current),
            HostOutcome::Account(ended) => {
                self.start.account_restored();
                if let Err(error) = self.account_ended(ended) {
                    // A callback belongs to no window: the newest one says why the sign-in failed.
                    let window = tag.window.or_else(|| self.windows.ids().last().copied());
                    if let Some(state) = window.and_then(|window| self.windows.get_mut(&window)) {
                        state.job_error = Some(error);
                    }
                }
                self.restore_cloud();
                None
            }
            HostOutcome::Cloud { service, recovery, epoch } => {
                self.cloud.host.restored((*service, recovery));
                if epoch != self.account.published_epoch {
                    // The account changed while they were read.
                    self.fence_cloud(self.account.published_epoch);
                }
                None
            }
            HostOutcome::Models { engine, custom } => {
                self.models_restored(engine, custom);
                None
            }
            HostOutcome::Folder(found) => {
                if let Some(window) = tag.window {
                    self.folder_found(window, found);
                }
                None
            }
            HostOutcome::SessionRead { session, read } => {
                self.session_read(session, current.then_some(read).flatten().map(|read| *read));
                None
            }
            HostOutcome::DataClear(receipt) => {
                self.clear_step_ended(receipt);
                None
            }
            HostOutcome::Apply(apply) => apply(self, &tag, current),
            HostOutcome::Aborted(job) => self.job_aborted(&tag, job, desk_current),
        };
        // A failure is shown until a later press of the window is accepted: older work finishing
        // well says nothing about it. An identity that has gone reports nothing.
        if current
            && let Some(error) = failure
            && let Some(state) = tag.window.and_then(|window| self.windows.get_mut(&window))
        {
            state.job_error = Some(error);
        }
    }

    /// The worker ended before `job` did. What the job changed is read back from where it writes;
    /// nothing is run again.
    fn job_aborted(&mut self, tag: &ReceiptTag, job: HostJob, desk_current: bool) -> Option<HostError> {
        match job {
            HostJob::CustomProviders { seq } => {
                let unknown = MutationFailure::Ambiguous {
                    correlation_id: String::new(),
                    cause: codepuppy_contracts::primitives::AmbiguousCause::DurabilityUnconfirmed,
                };
                return self.custom_saved(seq, Err(unknown)).err();
            }
            HostJob::Approval if desk_current => self.publish_approvals(),
            HostJob::Approval => {}
            // The desk still has to move on; the next poll or off-frame caller sees to it.
            HostJob::FenceAdvance => {
                self.approvals.fence_due = Some(self.fence());
                return None;
            }
            HostJob::Automation => {
                let view = self.automations().view();
                self.automation.view = view;
            }
            HostJob::Extensions => {
                let view = self.extensions_host().view();
                self.show_extensions(view);
            }
            HostJob::PreviewRead { window, request } => {
                // A read the pane no longer waits for is refused by the preview domain itself.
                self.preview(codepuppy_preview::Command::FetchFailed { window, request }).ok();
                return None;
            }
            // It may have reached the engine: the composer offers the read-only check.
            HostJob::Prompt { key, message_id } => {
                self.prompt_ended(tag, &key, &message_id, PromptReceipt::unanswered());
                return None;
            }
            HostJob::Control(control) => {
                let current = tag.fence == self.fence();
                self.control_ended(control, Err(ControlFailure::Unconfirmed), current);
            }
            // What the account domain holds is what happened, and no other restore would say more.
            HostJob::Account => {
                self.start.account_restored();
                self.publish_account();
            }
            // The runs stay unread, and a dispatch says that the cloud is not available.
            HostJob::Cloud => {}
            // The stored endpoints are not known, so no edit may replace them.
            HostJob::Models => {
                self.models.custom.list = CustomListState::Unreadable;
                self.models_known();
            }
            HostJob::Folder => {
                if let Some(window) = tag.window {
                    self.folder_found(window, Err(HostError::Interrupted));
                }
                return None;
            }
            HostJob::SessionRead { session } => {
                self.session_read(session, None);
                return None;
            }
            HostJob::DataClear(ticket) => {
                self.clear_step_ended(ticket.lost());
                return None;
            }
            HostJob::Work { on_abort, .. } => {
                if let Some(put_back) = on_abort {
                    put_back(self, tag);
                }
            }
        }
        Some(HostError::Interrupted)
    }

    /// Hands the preview domain the bytes a read delivered. A read the pane no longer waits for is
    /// refused by the preview domain itself.
    fn deliver_read(
        &mut self,
        window: WindowId,
        request: codepuppy_preview::PreviewRequestId,
        read: Result<Vec<Vec<u8>>, codepuppy_preview::PreviewReadError>,
    ) {
        let Ok(chunks) = read else {
            self.preview(codepuppy_preview::Command::FetchFailed { window, request }).ok();
            return;
        };
        for (index, bytes) in chunks.into_iter().enumerate() {
            let Ok(index) = u32::try_from(index) else { break };
            if self.preview(codepuppy_preview::Command::ChunkArrived { window, request, index, bytes }).is_err() {
                break;
            }
        }
        self.preview(codepuppy_preview::Command::FetchFinished { window, request }).ok();
    }

    /// Waits for every prompt on its way, then for every other queued job and for what the start
    /// still restores. For a data clear, tests and shutdown: engine events use
    /// [`Self::finish_jobs`], so a slow prompt never holds them up.
    pub(super) fn finish_all(&mut self) {
        self.finish_folders();
        // Sends that wait for the stored models go out before the ones on their way are waited for.
        self.finish_models().ok();
        self.finish_starting_sends();
        for lane in [LaneName::Prompt, LaneName::Control] {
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
        // The cloud lane, and what a job that ended handed to another lane.
        while LaneName::ALL.into_iter().any(|lane| self.lane(lane).pending() > 0) {
            for lane in LaneName::ALL {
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
        if self.approvals.fence_due.is_some() {
            let view = self.fence_advance()();
            self.approvals.fence_due = None;
            self.approvals.view = view;
        }
    }

    /// Asks for a fresh read of the memory for every window (or only `only`); the windows take it
    /// when it arrives.
    pub(super) fn observe_memory(&mut self, only: Option<WindowId>) {
        self.submit_memory(MemoryPurpose::Observe(only), MemoryRequest::Read);
    }
}

impl DesktopHost {
    /// Absorbs settings writes that have finished, without waiting. Returns whether any did.
    pub fn poll_settings(&self) -> bool {
        let mut core = self.core.borrow_mut();
        let ready = core.settings.writer.drain();
        core.absorb(ready)
    }

    /// Waits for every queued settings write and absorbs the results. Never called from a frame:
    /// tests, the headless smoke run and shutdown use it.
    pub fn flush_settings(&self) {
        let mut core = self.core.borrow_mut();
        let ready = core.settings.writer.finish();
        core.absorb(ready);
    }

    /// Settings writes queued and not yet absorbed.
    pub fn pending_settings_writes(&self) -> usize {
        self.core.borrow().settings.writer.pending()
    }

    /// Absorbs finished settings writes and memory jobs, without waiting. Returns whether any
    /// finished. A window's poll calls it every frame.
    pub fn poll_background(&self) -> bool {
        let mut core = self.core.borrow_mut();
        core.restore_after_frame();
        // What a lane refused earlier is offered again first: a fence advance and the wipe of ended epochs.
        core.submit_due_fence();
        core.wipe_ended_epochs();
        for window in core.windows.ids() {
            if core.windows.get(&window).is_some_and(|state| state.links_ready) {
                core.open_waiting(window);
            }
        }
        let ready = core.settings.writer.drain();
        let settings = core.absorb(ready);
        let ready = core.settings.memory.drain();
        let memory = core.absorb_memory(ready);
        let mut changed = settings | memory;
        for lane in LaneName::ALL {
            let ended = core.lane(lane).drain();
            changed |= core.absorb_jobs(ended);
        }
        changed |= core.poll_workspaces();
        changed |= core.sweep_connectors();
        changed |= core.show_answered();
        changed |= core.follow_engine();
        core.follow_preview_views();
        changed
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

    /// Waits for every queued memory job and absorbs the results. Never called from a frame.
    pub fn flush_memory(&self) {
        let mut core = self.core.borrow_mut();
        let ready = core.settings.memory.finish();
        core.absorb_memory(ready);
    }

    /// Waits for every queued settings write, memory job, host job and prompt. Never called from a
    /// frame: tests, the headless smoke run and shutdown use it.
    pub fn flush_background(&self) {
        self.flush_settings();
        self.flush_memory();
        self.core.borrow_mut().finish_all();
    }

    /// Memory jobs queued and not yet absorbed.
    pub fn pending_memory_jobs(&self) -> usize {
        self.core.borrow().settings.memory.pending()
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
            &core.kernel.lanes.connector_sign_in,
            &core.kernel.lanes.extension_io,
        ];
        let queued: usize = kept.into_iter().chain(engine).chain(outside).map(SerialLane::pending).sum();
        queued + core.conversation.starting.len() + core.server.news.waiting()
    }

    /// Keeps how a press of `window` was taken: a refused one is shown in the window that made it
    /// until a later press is accepted. The press itself changed nothing.
    pub(crate) fn record_intent_result(&self, window: WindowId, result: Result<(), HostError>) {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let Some(state) = core.windows.get_mut(&window) else { return };
        let error = result.err();
        if state.job_error != error {
            state.job_error = error;
            core.kernel.generation += 1;
        }
    }

    /// Why the last press of `window`, or the background work it queued, failed; `None` once a later
    /// press was accepted.
    pub fn job_error(&self, window: WindowId) -> Option<HostError> {
        self.core.borrow().windows.get(&window).and_then(|state| state.job_error.clone())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_ui::Message;

    use super::*;

    const REFUSED: HostError = HostError::OperationRefused(Message::WorkspaceAuthorizationRequired);

    /// A host over a data root that these tests never write.
    fn host(name: &str) -> DesktopHost {
        let root = std::env::temp_dir().join(format!("cp-lane-work-{name}"));
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root).unwrap() };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        crate::desktop_host(&composition, None).unwrap()
    }

    fn note(core: &mut HostCore, window: WindowId, text: &str) {
        core.windows.get_mut(&window).unwrap().attachment_input.push_str(text);
    }

    fn noted(host: &DesktopHost, window: WindowId) -> String {
        host.core.borrow().windows.get(&window).unwrap().attachment_input.clone()
    }

    #[test]
    fn lane_work_runs_off_the_host_thread_and_settles_on_it_on_every_lane() {
        for lane in LaneName::ALL {
            let host = host("applied");
            let (window, other) =
                (host.open_window(Surface::Workspace).window(), host.open_window(Surface::Workspace).window());
            let owner = std::thread::current().id();
            let work = move || -> HostApply {
                let worker = std::thread::current().id();
                Box::new(move |core, tag, current| {
                    assert!(current && worker != owner && std::thread::current().id() == owner);
                    note(core, tag.window.unwrap(), "found");
                    Some(REFUSED)
                })
            };
            host.core.borrow_mut().submit_lane_work(Some(window), lane, work).unwrap();
            assert_eq!((host.pending_background_jobs(), noted(&host, window)), (1, String::new()), "{lane:?}");

            host.flush_background();
            assert_eq!((host.pending_background_jobs(), noted(&host, window).as_str()), (0, "found"), "{lane:?}");
            assert_eq!((host.job_error(window), host.job_error(other)), (Some(REFUSED), None), "{lane:?}");
        }
    }

    #[test]
    fn lane_work_of_a_fence_that_has_gone_is_told_so_and_shows_no_failure() {
        let host = host("stale");
        let window = host.open_window(Surface::Workspace).window();
        let mut core = host.core.borrow_mut();
        let work = move || -> HostApply {
            Box::new(move |core, _, current| {
                note(core, window, if current { "current" } else { "stale" });
                Some(REFUSED)
            })
        };
        core.submit_lane_work(Some(window), LaneName::Engine, work).unwrap();
        core.server.engine_generation = EngineGeneration::new(9);
        drop(core);

        host.flush_background();
        assert_eq!((noted(&host, window).as_str(), host.job_error(window)), ("stale", None));
    }

    #[test]
    fn lane_work_whose_worker_ended_first_is_put_back_and_its_window_says_so() {
        let host = host("aborted");
        let window = host.open_window(Surface::Workspace).window();
        let mut core = host.core.borrow_mut();
        let put_back = move |core: &mut HostCore, tag: &ReceiptTag| note(core, tag.window.unwrap(), "put back");
        let work = || -> HostApply { panic!("the worker of this test ends here") };
        core.submit_lane_work_or(Some(window), LaneName::Folder, put_back, work).unwrap();
        drop(core);

        host.flush_background();
        assert_eq!(noted(&host, window), "put back");
        assert_eq!(host.job_error(window), Some(HostError::Interrupted));
        // The lane has no worker any more: more work is refused by name and never runs.
        let again = host.core.borrow_mut().submit_lane_work(Some(window), LaneName::Folder, || panic!("never runs"));
        assert_eq!(again, Err(TaskSubmitError::WorkerStopped));
    }

    #[test]
    fn a_flush_also_waits_for_what_settled_work_hands_to_another_lane() {
        let host = host("chained");
        let window = host.open_window(Surface::Workspace).window();
        let last = move || -> HostApply {
            Box::new(move |core, _, _| {
                note(core, window, "last");
                None
            })
        };
        let first = move || -> HostApply {
            Box::new(move |core, _, _| {
                core.submit_lane_work(Some(window), LaneName::Folder, last).err().map(Into::into)
            })
        };
        host.core.borrow_mut().submit_lane_work(Some(window), LaneName::Cloud, first).unwrap();
        host.flush_background();
        assert_eq!((host.pending_background_jobs(), noted(&host, window).as_str()), (0, "last"));
    }
}
