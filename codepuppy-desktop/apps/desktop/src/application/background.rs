//! Background lanes of the host: settings writes, memory jobs and the host lane for approvals,
//! custom endpoint saves, automation changes and preview reads. Results are applied only when a
//! window polls (or an off-frame caller waits), each under the window and fence it was asked for.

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
        for MemoryDone { purpose, scope, saved_text, result } in ready {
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
                            state.memory.written(saved_text.as_deref(), result.clone());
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
        for WriteDone { window, effect } in ready {
            let Some(state) = self.windows.get_mut(&window) else { continue };
            match effect {
                SettingsEffect::Theme(choice) => state.summary.theme = choice,
                SettingsEffect::Committed { .. } => {
                    state.settings_error = None;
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
                SettingsEffect::Refused(code) => state.settings_error = Some(code),
            }
        }
        self.sync_preference(&published);
        self.generation += 1;
        true
    }

    /// Hands `work` to the background lane, tagged with `window` and the current fence. A full or
    /// stopped lane refuses at once; the work never runs on this thread.
    pub(super) fn submit_job(
        &mut self,
        window: Option<WindowId>,
        work: impl FnOnce() -> HostOutcome + Send + 'static,
    ) -> Result<(), TaskSubmitError> {
        let tag = ReceiptTag { window, fence: self.fence() };
        self.tasks.submit(move || Receipt { tag, outcome: work() })
    }

    /// Applies finished background jobs, in submission order. Returns whether any finished.
    pub(super) fn absorb_jobs(&mut self, ready: Vec<Receipt<HostOutcome>>) -> bool {
        if ready.is_empty() {
            return false;
        }
        for receipt in ready {
            // A receipt asked under an identity that has gone is never shown as the current one's.
            let current = receipt.is_current(&self.fence());
            let Receipt { tag, outcome } = receipt;
            match outcome {
                HostOutcome::CustomProviders { seq, candidate, written } => self.custom_saved(seq, candidate, written),
                HostOutcome::Approval { result, view } => {
                    self.approvals.view = *view;
                    if let (Some(result), Some(window)) = (result, tag.window)
                        && let Some(state) = self.windows.get_mut(&window)
                    {
                        // An answer given under an identity that has gone is not shown as this one's.
                        state.job_error = result.as_ref().err().filter(|_| current).cloned().map(HostError::from);
                        state.approval_outcome = Some(result);
                    }
                }
                HostOutcome::Automation { result, view } => {
                    self.automation.view = view;
                    if let Some(state) = tag.window.and_then(|window| self.windows.get_mut(&window)) {
                        state.job_error = result.err().filter(|_| current).map(HostError::from);
                    }
                }
                HostOutcome::PreviewRead { window, request, read } => {
                    // A read the pane no longer waits for is refused by the preview domain itself.
                    match read {
                        Ok(chunks) => {
                            for (index, bytes) in chunks.into_iter().enumerate() {
                                let Ok(index) = u32::try_from(index) else { break };
                                let chunk = codepuppy_preview::Command::ChunkArrived { window, request, index, bytes };
                                if self.preview(chunk).is_err() {
                                    break;
                                }
                            }
                            self.preview(codepuppy_preview::Command::FetchFinished { window, request }).ok();
                        }
                        Err(_) => {
                            self.preview(codepuppy_preview::Command::FetchFailed { window, request }).ok();
                        }
                    }
                }
            }
        }
        self.generation += 1;
        true
    }

    /// Waits for every queued background job and applies the results. Never from a press handler:
    /// programmatic calls, engine events, a data clear, tests and shutdown use it, so nothing they
    /// do can overtake a queued job.
    pub(super) fn finish_jobs(&mut self) {
        self.submit_due_fence();
        let ready = self.tasks.finish();
        self.absorb_jobs(ready);
        // A fence advance the lane could not take is applied here: this path is off the frame.
        if let Some(fence) = self.approvals.fence_due.take() {
            let desk = Arc::clone(&self.approvals.desk);
            let mut desk = desk.lock().unwrap_or_else(PoisonError::into_inner);
            desk.fence_advanced(fence, self.clock.as_ref());
            self.approvals.view = ApprovalsView::of(&desk);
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
        // A fence advance the lane refused earlier is offered again first.
        core.submit_due_fence();
        let ready = core.settings_writer.drain();
        let settings = core.absorb(ready);
        let ready = core.app.memory.drain();
        let memory = core.absorb_memory(ready);
        let ready = core.tasks.drain();
        core.absorb_jobs(ready) || memory || settings
    }

    /// Waits for every queued memory job and absorbs the results. Never called from a frame.
    pub fn flush_memory(&self) {
        let mut core = self.core.borrow_mut();
        let ready = core.app.memory.finish();
        core.absorb_memory(ready);
    }

    /// Waits for every queued settings write and memory job. Never called from a frame: tests,
    /// the headless smoke run and shutdown use it.
    pub fn flush_background(&self) {
        self.flush_settings();
        self.flush_memory();
        self.core.borrow_mut().finish_jobs();
    }

    /// Memory jobs queued and not yet absorbed.
    pub fn pending_memory_jobs(&self) -> usize {
        self.core.borrow().app.memory.pending()
    }

    /// Policy, approval, automation, custom endpoint and preview jobs queued and not yet absorbed.
    pub fn pending_background_jobs(&self) -> usize {
        self.core.borrow().tasks.pending()
    }

    /// Why the last background job of `window`'s press failed, if it did.
    pub fn job_error(&self, window: WindowId) -> Option<HostError> {
        self.core.borrow().windows.get(&window).and_then(|state| state.job_error.clone())
    }
}
