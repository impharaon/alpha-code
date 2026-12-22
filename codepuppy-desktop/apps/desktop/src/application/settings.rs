//! Settings use cases: settings writes, the memory editor, app-shell state and the data clear.

use super::*;

impl HostCore {
    pub(super) fn settings_props(
        &self,
        state: &WindowState,
        settings: &SettingsSnapshot,
    ) -> feature_settings::ViewProps {
        let window = WindowSettings {
            section: state.section,
            theme: state.summary.theme,
            last_error: state.settings_error.error().copied(),
            memory: settings_binding::memory_view(&state.memory),
            text_drafts: state.text_drafts.clone(),
            composing: state.composing.clone(),
        };
        settings_binding::props(settings, self.models.snapshot(), window)
    }

    /// Rebuilds every domain after the data root was wiped, from what is on disk now: settings,
    /// models, account (by the caller's publish), cloud, session, permissions, extensions,
    /// workspace, preview and automation. Nothing held from before the clear is written back.
    pub(super) fn reset_after_data_clear(&mut self) {
        // A missing document reads as the defaults; a read failure leaves it unread and says so.
        let settings = self.settings.reload().unwrap_or_else(|_| self.settings.snapshot());
        // Models: a fresh domain over the same registrations; the custom endpoint file is gone.
        let epoch = self.account.published_epoch;
        let mut models = ModelsService::new(Box::new(SharedRegistration(Arc::clone(&self.registration))), epoch);
        // Facts of an earlier epoch are refused; the publish after the clear brings the current ones.
        models.apply(ModelsCommand::AccountFactsArrived(self.start_account.clone())).ok();
        models.apply(ModelsCommand::CatalogChanged(self.catalog.clone())).ok();
        // Missing engine facts are reported by the snapshot itself.
        models.refresh().ok();
        self.models = models;
        self.published_preference = None;
        self.sync_preference(&settings);
        self.custom.pending = None;
        self.custom.error = None;
        self.load_custom_providers();
        // Session: drafts, timelines, submissions and scroll positions all go.
        self.session = SessionService::new();
        if let Some(bindings) = self.trusted.clone() {
            self.session.apply(codepuppy_session::Command::SetTrustedToolBindings { bindings }).ok();
        }
        // Permissions: no pending request or receipt survives.
        let desk = ApprovalDesk::new(self.fence(), Some(self.approvals.journal.clone()));
        self.approvals.view = ApprovalsView::of(&desk);
        self.approvals.desk = Arc::new(Mutex::new(desk));
        self.approvals.fence_due = None;
        // Extensions: the ledger opens clean.
        self.reopen_extensions(self.extensions.source.open());
        // Automation and cloud read their (now empty) ledgers again.
        let view = {
            let mut host = self.automations();
            host.reload();
            host.view()
        };
        self.automation.view = view;
        self.cloud.service = Some(codepuppy_cloud::CloudJobService::load(self.cloud.storage.as_ref()));
        self.cloud.consents = codepuppy_cloud::UploadConsentLedger::new();
        self.cloud.recovery = None;
        // Workspace and preview: facts, local listings, terminals and open previews go.
        self.workspace.facts.clear();
        self.workspace.running_terminals.clear();
        // Reads and views asked for before the clear are dropped; the closes below are kept so the
        // native views go.
        self.previews.effects.clear();
        let windows: Vec<WindowId> = self.windows.ids();
        for window in &windows {
            // A window with nothing open has nothing to close.
            self.preview(codepuppy_preview::Command::Close { window: *window }).ok();
        }
        for state in self.windows.values_mut() {
            state.reset_after_data_clear();
        }
        self.observe_memory(None);
        self.generation += 1;
    }
}

impl DesktopHost {
    /// Re-reads the settings document (after a background requester committed) and republishes.
    pub fn reload_settings(&self) -> Result<SettingsSnapshot, SettingsError> {
        let mut core = self.core.borrow_mut();
        let snapshot = core.settings.reload()?;
        core.sync_preference(&snapshot);
        core.generation += 1;
        Ok(snapshot)
    }

    /// The window's unsaved memory text, typed by the user.
    pub fn set_memory_draft(&self, window: WindowId, text: &str) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        let state = core.windows.get_mut(&window).ok_or(HostError::UnknownWindow)?;
        if state.memory.base.is_none() {
            return Err(HostError::MemoryUnavailable);
        }
        state.memory.draft = Some(text.to_owned());
        core.generation += 1;
        Ok(())
    }

    /// Re-reads the memory after it changed outside the desktop (the user edited the file). A
    /// window without a draft shows the new text; one with a draft is told it changed.
    pub fn refresh_memory(&self) {
        self.core.borrow_mut().observe_memory(None);
    }

    /// Queues `request` as `window`'s own memory write, guarded by the revision it showed.
    pub(super) fn write_memory(
        &self,
        window: WindowId,
        request: impl FnOnce(RevisionToken) -> MemoryRequest,
    ) -> Result<(), HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let state = core.windows.get_mut(&window).ok_or(HostError::UnknownWindow)?;
        let revision =
            state.memory.base.as_ref().map(|base| base.revision.clone()).ok_or(HostError::MemoryUnavailable)?;
        let request = request(revision);
        if let MemoryRequest::Edit { text, .. } = &request {
            // The window keeps showing what it saves until the write lands.
            state.memory.draft = Some(text.clone());
        }
        state.memory.writing += 1;
        state.memory.refused.clear();
        core.submit_memory(MemoryPurpose::Write(window), request);
        core.generation += 1;
        Ok(())
    }

    /// The last memory write of `window` refused for a reason other than a conflict.
    pub fn memory_refusal(&self, window: WindowId) -> Option<codepuppy_workspace::MemoryError> {
        self.core.borrow().windows.get(&window).and_then(|state| state.memory.refused.error().cloned())
    }

    /// The app-shell state as stored.
    pub fn app_state(&self) -> Result<AppStateDocument, codepuppy_contracts::storage::StorageFailure> {
        self.core.borrow().app.app_state.read()
    }

    /// Applies an app-shell state change against what is stored now.
    pub fn apply_app_state(&self, command: AppStateCommand) -> Result<(), HostError> {
        let core = self.core.borrow();
        let store = &core.app.app_state;
        let document = store.read().map_err(|failure| HostError::AppState(AppStateWriteError::Read(failure)))?;
        store.apply(app_state_revision(&document), command)?;
        Ok(())
    }

    /// Where the data clear is.
    pub fn clear_phase(&self) -> ClearPhase {
        self.core.borrow().app.clear.phase().clone()
    }

    /// Starts a clear of `level`. The host's own background writers (settings and memory) are
    /// drained here; the engine and the package store report for themselves before `deadline_ms`.
    pub fn begin_clear(&self, level: ClearLevel, deadline_ms: u64) -> Result<ClearGeneration, HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let generation = core.app.clear.begin(level, core.clock.monotonic(), deadline_ms)?;
        // Every queued settings, memory, policy, approval, automation, extensions and endpoint
        // write lands before the writers count as drained, and every accepted prompt has been
        // handed to the engine, which reports for itself.
        let ready = core.settings_writer.finish();
        core.absorb(ready);
        let ready = core.app.memory.finish();
        core.absorb_memory(ready);
        core.finish_all();
        core.app.clear.report_drained(generation, ClearSubsystem::BackgroundWriters, core.clock.monotonic())?;
        core.generation += 1;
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
        let now = core.clock.monotonic();
        let phase = if drained {
            core.app.clear.report_drained(generation, subsystem, now)?.clone()
        } else {
            core.app.clear.report_failed(generation, subsystem)?.clone()
        };
        core.generation += 1;
        Ok(phase)
    }

    /// Wipes once every writer drained: the clear refuses before that. A credentials clear drops
    /// every credential in memory and on disk and starts a new account epoch. A data clear also
    /// removes everything inside the data root, and nothing outside it, then shows every window
    /// the first-run state: default settings, no memory, no typed drafts.
    pub fn complete_clear(&self, generation: ClearGeneration) -> Result<ClearPhase, HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let now = core.clock.monotonic();
        core.app.clear.check_deadline(now);
        let authorization = core.app.clear.authorize_wipe(generation)?;
        let credentials_gone = match &core.account.host {
            Some(account) => account.service.forget_all_credentials().persisted.is_ok(),
            None => false,
        };
        if let Some(account) = core.account.host.as_mut() {
            account.pending_nonce = None;
        }
        let wiped = match authorization.level() {
            ClearLevel::Credentials => credentials_gone,
            ClearLevel::Data => {
                // Nothing the windows queued since the clear began may land after the wipe.
                let ready = core.settings_writer.finish();
                core.absorb(ready);
                let ready = core.app.memory.finish();
                core.absorb_memory(ready);
                core.finish_all();
                // The extensions ledger is a database the host holds open: it is closed before the
                // wipe, so nothing of it survives or is written back, and opened clean after.
                core.reopen_extensions(core.extensions.source.unopened());
                let removed = core.app.wiper.wipe(&authorization).is_ok();
                core.reset_after_data_clear();
                removed
            }
        };
        let phase = core.app.clear.finish(authorization, wiped)?.clone();
        core.publish_account();
        Ok(phase)
    }

    /// A press on the settings page.
    pub fn settings_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let action = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            let settings = core.settings.shared_snapshot();
            feature_settings::intent_action(&core.settings_props(state, &settings), intent)
        };
        match action {
            Some(action) => self.settings_action(window, action),
            None => Ok(()),
        }
    }

    /// Forwards a settings page action: the theme and the section stay in the window, the memory
    /// text and the memory candidates go to the memory worker, everything else to the settings
    /// writer.
    pub fn settings_action(&self, window: WindowId, action: SettingsAction) -> Result<(), HostError> {
        let action = match action {
            SettingsAction::SaveMemory(text) => {
                return self.write_memory(window, |expected| MemoryRequest::Edit { expected, text });
            }
            SettingsAction::ConfirmMemoryCandidate(id) => {
                let id = MemoryEntryId::new(id).ok_or(HostError::MemoryUnavailable)?;
                return self.write_memory(window, |expected| MemoryRequest::Confirm { expected, id });
            }
            SettingsAction::DismissMemoryCandidate(id) => {
                let id = MemoryEntryId::new(id).ok_or(HostError::MemoryUnavailable)?;
                return self.write_memory(window, |expected| MemoryRequest::Dismiss { expected, id });
            }
            other => other,
        };
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        core.mark(StartupMilestone::InputReady);
        let current = core.settings.shared_snapshot();
        let state = core.windows.get_mut(&window).ok_or(HostError::UnknownWindow)?;
        match action {
            // The theme is the window's own choice; nothing is written.
            SettingsAction::SetTheme(choice) => {
                state.summary.theme = choice;
                core.generation += 1;
                return Ok(());
            }
            SettingsAction::SelectSection(section) => {
                state.section = section;
                if section == SettingsSectionTab::Memory {
                    core.observe_memory(Some(window));
                }
                core.generation += 1;
                return Ok(());
            }
            SettingsAction::ReloadMemory => {
                core.submit_memory(MemoryPurpose::Reload(window), MemoryRequest::Read);
                core.generation += 1;
                return Ok(());
            }
            // The size field shows the size at once and until it lands, so the next step goes on
            // from it.
            SettingsAction::SetFontSize(size) => {
                state.text_drafts.insert(SettingsTextField::FontSize, size.to_string());
                core.generation += 1;
            }
            _ => {}
        }
        // The window edits what it showed; before its first frame that is the current value.
        let base = match &state.presented {
            Some(presented) => presented.settings.clone(),
            None => current.ui.clone(),
        };
        // The commit runs on the writer; the window shows its result once the host absorbs it.
        core.settings_writer.submit(WriteJob { window, base, action });
        let ready = core.settings_writer.drain();
        core.absorb(ready);
        Ok(())
    }
}
