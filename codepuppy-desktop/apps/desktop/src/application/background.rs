//! Background lanes of the host: settings writes, memory jobs, the host lane for approvals, custom
//! endpoint saves, automation and extensions ledger changes and preview reads, and the prompt lane
//! for sends and their read-only checks. Results are applied only when a window polls (or an
//! off-frame caller waits), each under the window and fence it was asked for.
//!
//! One rule holds for every host lane receipt: what it says about an identity (approval requests,
//! an answer, a window's failure) and the views it read are taken only while the fence it was asked
//! under is still the current one. The fence advance itself runs on the same lane, after every
//! older job, and publishes what those were not allowed to. A prompt is settled by its message id
//! under the account it was sent for: an engine that restarted since does not lose its answer.

use super::*;

impl HostCore {
    /// Queues a memory job of this host's scope.
    pub(super) fn submit_memory(&mut self, purpose: MemoryPurpose, request: MemoryRequest) {
        let job = MemoryJob { purpose, scope: self.app.memory_scope.clone(), request };
        self.app.memory.submit(job);
    }

    /// Applies finished memory jobs to the windows they are for. Results of another scope are not
    /// this host's and are dropped.
    pub(super) fn absorb_memory(&mut self, ready: Vec<MemoryDone>) -> bool {
        if ready.is_empty() {
            return false;
        }
        for MemoryDone { purpose, seq, scope, saved_text, result } in ready {
            if scope != self.app.memory_scope {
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
        self.generation += 1;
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
                SettingsEffect::Theme(choice) => state.summary.theme = choice,
                SettingsEffect::Committed { .. } => {
                    // An older edit landing after a newer one was refused does not answer for it.
                    state.settings_error.committed(seq);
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
                SettingsEffect::Refused(code) => state.settings_error.refused(seq, code),
            }
        }
        self.sync_preference(&published);
        self.generation += 1;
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

    /// Hands `work` to the lane of `job` as it is.
    pub(super) fn queue_job(
        &mut self,
        window: Option<WindowId>,
        job: HostJob,
        work: impl FnOnce() -> HostOutcome + Send + 'static,
    ) -> Result<(), TaskSubmitError> {
        let tag = ReceiptTag { window, fence: self.fence() };
        self.lane(job.lane()).submit((tag, job), work)
    }

    pub(super) const fn lane(&mut self, name: LaneName) -> &mut SerialLane<HostOutcome, JobTicket> {
        match name {
            LaneName::Host => &mut self.tasks,
            LaneName::Prompt => &mut self.prompts,
            LaneName::Control => &mut self.controls,
            LaneName::Account => &mut self.accounts,
            LaneName::Cloud => &mut self.clouds,
            LaneName::Folder => &mut self.folders,
            LaneName::Engine => &mut self.engine_reads,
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
        self.generation += 1;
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
            HostOutcome::FenceAdvanced(views) => {
                if desk_current {
                    self.publish_views(*views);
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
            HostOutcome::Reconcile { key, message_id, outcome } => {
                self.reconcile_ended(&tag, &key, &message_id, outcome);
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
                self.cloud.service = Some(*service);
                self.cloud.recovery = recovery;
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
            HostOutcome::Registration => {
                self.registration_read(current);
                None
            }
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
            // The prompt is as unconfirmed as before; it can be checked again.
            HostJob::Reconcile => {}
            HostJob::Control(control) => {
                let current = tag.fence == self.fence();
                self.control_ended(control, Err(ControlFailure::Unconfirmed), current);
            }
            // What the account domain holds is what happened.
            HostJob::Account => self.publish_account(),
            // The runs stay unread, and a dispatch says that the cloud is not available.
            HostJob::Cloud => {}
            // The stored endpoints are not known, so no edit may replace them.
            HostJob::Models => {
                self.custom.list = CustomListState::Unreadable;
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
            HostJob::Registration => {
                self.registration_read(false);
                return None;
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

    pub(super) fn publish_views(&mut self, views: HostViews) {
        let HostViews { approvals, automation, extensions } = views;
        self.approvals.view = approvals;
        self.automation.view = automation;
        self.show_extensions(extensions);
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
        let ended = self.accounts.finish();
        self.absorb_jobs(ended);
        // What an account change handed to the host lane.
        self.finish_jobs();
    }

    /// Waits until every window opened what it was asked to.
    fn finish_folders(&mut self) {
        loop {
            for window in self.windows.ids() {
                self.open_waiting(window);
            }
            let ended = self.folders.finish();
            if !self.absorb_jobs(ended) {
                return;
            }
        }
    }

    /// Waits for every queued job of the host lane and applies the results. Never from a press
    /// handler: programmatic calls, engine events, a data clear, tests and shutdown use it, so
    /// nothing they do can overtake a queued job.
    pub(super) fn finish_jobs(&mut self) {
        self.finish_ledgers();
        self.submit_due_fence();
        let ended = self.tasks.finish();
        self.absorb_jobs(ended);
        // A fence advance the lane could not take is applied here: this path is off the frame.
        if self.approvals.fence_due.is_some() {
            let views = self.fence_advance()();
            self.approvals.fence_due = None;
            self.publish_views(views);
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
        let ready = core.settings_writer.drain();
        core.absorb(ready)
    }

    /// Waits for every queued settings write and absorbs the results. Never called from a frame:
    /// tests, the headless smoke run and shutdown use it.
    pub fn flush_settings(&self) {
        let mut core = self.core.borrow_mut();
        let ready = core.settings_writer.finish();
        core.absorb(ready);
    }

    /// Settings writes queued and not yet absorbed.
    pub fn pending_settings_writes(&self) -> usize {
        self.core.borrow().settings_writer.pending()
    }

    /// Absorbs finished settings writes and memory jobs, without waiting. Returns whether any
    /// finished. A window's poll calls it every frame.
    pub fn poll_background(&self) -> bool {
        let mut core = self.core.borrow_mut();
        core.restore_after_frame();
        // A fence advance the lane refused earlier is offered again first.
        core.submit_due_fence();
        for window in core.windows.ids() {
            if core.windows.get(&window).is_some_and(|state| state.links_ready) {
                core.open_waiting(window);
            }
        }
        let ready = core.settings_writer.drain();
        let settings = core.absorb(ready);
        let ready = core.app.memory.drain();
        let memory = core.absorb_memory(ready);
        let mut changed = settings | memory;
        for lane in LaneName::ALL {
            let ended = core.lane(lane).drain();
            changed |= core.absorb_jobs(ended);
        }
        core.follow_engine() | changed
    }

    /// Waits for every queued memory job and absorbs the results. Never called from a frame.
    pub fn flush_memory(&self) {
        let mut core = self.core.borrow_mut();
        let ready = core.app.memory.finish();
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
        self.core.borrow().app.memory.pending()
    }

    /// Jobs of every host lane accepted and not yet absorbed, prompts waiting for the engine and
    /// what it reported that no lane took yet.
    pub fn pending_background_jobs(&self) -> usize {
        let core = self.core.borrow();
        let host = [&core.tasks, &core.folders, &core.engine_reads];
        let lanes = [&core.prompts, &core.controls, &core.accounts, &core.clouds].into_iter().chain(host);
        let queued: usize = lanes.map(SerialLane::pending).sum();
        queued + core.server.starting.len() + core.server.news.waiting()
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
            core.generation += 1;
        }
    }

    /// Why the last press of `window`, or the background work it queued, failed; `None` once a later
    /// press was accepted.
    pub fn job_error(&self, window: WindowId) -> Option<HostError> {
        self.core.borrow().windows.get(&window).and_then(|state| state.job_error.clone())
    }
}
