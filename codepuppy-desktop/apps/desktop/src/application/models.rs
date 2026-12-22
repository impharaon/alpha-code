//! Models use cases: drafts and sends from the models page, the picker and custom endpoints.

use super::*;

impl HostCore {
    /// The first admitted send of a new chat started session `session`: the window's new-chat slot
    /// becomes that session, so its timeline, stop and follow-ups address it. Whatever the window
    /// typed into the slot since the send moves along with it.
    pub(super) fn bind_new_session(&mut self, window: WindowId, sent_from: &DraftKey, session: SessionId) {
        use codepuppy_session::Command as SessionCommand;
        if sent_from.session.is_some() {
            return;
        }
        let Some(chat) = self.windows.get_mut(&window).and_then(|state| state.chat.as_mut()) else { return };
        if chat.session.is_some() || chat.workspace != sent_from.workspace {
            return;
        }
        chat.session = Some(session.clone());
        let bound = DraftKey { session: Some(session), ..sent_from.clone() };
        if let Some(left) = self.session.snapshot().drafts.get(sent_from).cloned() {
            // Moving a draft between keys cannot fail; each step only replaces a field.
            let key = bound;
            self.session.apply(SessionCommand::EditDraft { key: key.clone(), text: left.text }).ok();
            let attachments = left.attachments;
            self.session.apply(SessionCommand::SetDraftAttachments { key: key.clone(), attachments }).ok();
            let (model, variant) = (left.model, left.variant);
            self.session.apply(SessionCommand::SetDraftModel { key: key.clone(), model, variant }).ok();
            self.session.apply(SessionCommand::SetDraftAgent { key, agent: left.agent }).ok();
            self.session.apply(SessionCommand::DiscardDraft { key: sent_from.clone() }).ok();
            self.drain_session_effects();
        }
        self.generation += 1;
    }

    /// Keeps each custom endpoint's key flag in step with the BYOK key table.
    pub(super) fn sync_custom_credentials(&mut self) {
        let keyed = self.keyed_providers();
        let Some(list) = self.models.snapshot().custom_providers.clone() else { return };
        for entry in list.entries() {
            let has_credential = keyed.contains(&entry.provider_id);
            if entry.has_credential != has_credential {
                let edit = CustomProviderEdit::SetCredential { provider_id: entry.provider_id.clone(), has_credential };
                // The endpoint exists, so changing its key flag cannot fail.
                self.models.apply(ModelsCommand::EditCustomProviders(edit)).ok();
            }
        }
    }

    /// Validates `edit` against the latest list (the one queued for saving, else the models domain's)
    /// and queues the save of the result. A refused edit writes nothing; the models domain takes the
    /// list once it is on disk.
    pub(super) fn submit_custom_edit(
        &mut self,
        window: Option<WindowId>,
        edit: CustomProviderEdit,
    ) -> Result<(), HostError> {
        let base = match (&self.custom.pending, self.custom.list) {
            (Some(pending), _) => pending.clone(),
            (None, CustomListState::StoredUnread | CustomListState::Unreadable) => {
                return Err(HostError::CustomProvidersUnreadable);
            }
            (None, CustomListState::Loaded) => self.models.snapshot().custom_providers.clone().unwrap_or_default(),
            // The first endpoint creates the document.
            (None, CustomListState::NotStored) => CustomProvidersV1::default(),
        };
        let candidate = base.apply(edit).map_err(|error| HostError::Models(ModelsError::CustomProvider(error)))?;
        let seq = self.custom.seq + 1;
        let document = models_binding::document_of(&candidate);
        let store = self.custom.store.clone();
        let queued = candidate.clone();
        // A refused save changes nothing: the list stays as it was and the edit can be made again.
        self.submit_job(window, move || HostOutcome::CustomProviders {
            seq,
            candidate: queued,
            written: store.write_document(&document),
        })?;
        self.custom.pending = Some(candidate);
        self.custom.error = None;
        self.custom.seq = seq;
        Ok(())
    }

    /// Switches a custom endpoint on or off. The endpoint document has no switch, so this lasts
    /// until the app quits; an endpoint starts switched on.
    pub(super) fn toggle_custom(
        &mut self,
        provider_id: codepuppy_contracts::models::ProviderId,
        enabled: bool,
    ) -> Result<(), HostError> {
        let refused = |error| HostError::Models(ModelsError::CustomProvider(error));
        let in_models =
            self.models.snapshot().custom_providers.as_ref().is_some_and(|list| list.contains(&provider_id));
        let pending = self.custom.pending.as_ref().filter(|pending| pending.contains(&provider_id));
        let edit = CustomProviderEdit::SetEnabled { provider_id, enabled };
        if let Some(pending) = pending {
            // An endpoint queued for saving takes its switch along when it is saved.
            self.custom.pending = Some(pending.apply(edit.clone()).map_err(refused)?);
            if !in_models {
                return Ok(());
            }
        }
        self.models.apply(ModelsCommand::EditCustomProviders(edit))?;
        Ok(())
    }

    /// A custom endpoint save finished: what is on disk is the models domain's list. An unconfirmed
    /// write is read back, so the list is never ahead of or behind the file.
    pub(super) fn custom_saved(
        &mut self,
        seq: u64,
        candidate: CustomProvidersV1,
        written: Result<(), MutationFailure<CustomProvidersDocumentError>>,
    ) {
        // The switches the user set last: the list still queued, else the models domain's.
        let switches = self.custom.pending.clone().or_else(|| self.models.snapshot().custom_providers.clone());
        if seq == self.custom.seq {
            self.custom.pending = None;
        }
        match written {
            Ok(()) => {
                // Keys and switches are not part of the document; the ones in memory stay.
                let mut saved = candidate;
                if let Some(current) = switches.as_ref() {
                    for entry in current.entries() {
                        let edit = CustomProviderEdit::SetEnabled {
                            provider_id: entry.provider_id.clone(),
                            enabled: entry.enabled,
                        };
                        // An endpoint the save removed has no switch to keep.
                        saved = saved.apply(edit).unwrap_or(saved);
                    }
                }
                self.models.apply(ModelsCommand::CustomProvidersChanged(saved)).ok();
                self.sync_custom_credentials();
                self.custom.list = CustomListState::Loaded;
            }
            Err(MutationFailure::Definite { error }) => {
                self.custom.pending = None;
                self.custom.error = Some(HostError::CustomProvidersNotSaved(Some(error)));
            }
            Err(MutationFailure::Ambiguous { .. }) => {
                self.custom.pending = None;
                self.custom.error = Some(HostError::CustomProvidersNotSaved(None));
                self.load_custom_providers();
            }
        }
    }

    pub(super) fn picker_props(&self, state: &WindowState) -> feature_models::PickerProps {
        models_binding::picker_props(self.models.snapshot(), &state.picker_query)
    }

    /// Reads the custom endpoint document into the models domain. A missing document leaves the
    /// engine's registrations in charge; a document that cannot be read or admitted is reported and
    /// left as it is (see [`CustomListState`]).
    pub(super) fn load_custom_providers(&mut self) {
        let keyed = self.keyed_providers();
        self.custom.list = match self.custom.store.read_document() {
            Ok(None) => CustomListState::NotStored,
            Ok(Some(document)) => match models_binding::custom_list_of(&document, &keyed) {
                Ok(list) => {
                    // A validated list always replaces the stored one.
                    self.models.apply(ModelsCommand::CustomProvidersChanged(list)).ok();
                    CustomListState::Loaded
                }
                Err(_) => CustomListState::StoredUnread,
            },
            Err(CustomProvidersDocumentError::Invalid(_)) => CustomListState::StoredUnread,
            Err(CustomProvidersDocumentError::Storage(_)) => CustomListState::Unreadable,
        };
    }

    pub(super) fn models_props(
        &self,
        window: WindowId,
        state: &WindowState,
        settings: &SettingsSnapshot,
    ) -> feature_models::ViewProps {
        let models = self.models.snapshot();
        let key = self.draft_key(window);
        // A blocked-send notice is shown only while the models domain still blocks for it.
        let transient = state.transient.filter(|notice| match notice {
            SendNotice::Blocked(reason) => models.send_block == Some(*reason),
            _ => true,
        });
        models_binding::props(
            models,
            self.session.snapshot(),
            key.as_ref(),
            followup(settings),
            state.summary.picker_open,
            state.preedit.clone(),
            transient,
        )
    }
}

impl DesktopHost {
    /// Re-reads the engine registration facts from the current source.
    pub fn refresh_models(&self) -> Result<ModelsSnapshot, ModelsError> {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        core.models.refresh().cloned()
    }

    /// Swaps the registration source (replay or file) and reads it.
    pub fn replace_registration(&self, source: Box<dyn RegistrationSource>) -> Result<ModelsSnapshot, ModelsError> {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        let source: Arc<dyn RegistrationSource> = Arc::from(source);
        core.registration = Arc::clone(&source);
        core.models.replace_source(Box::new(SharedRegistration(source))).cloned()
    }

    /// A press on the models page: the open picker's controls first, then the page's own.
    pub fn models_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let (picker, action) = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            let picker = state
                .summary
                .picker_open
                .then(|| feature_models::picker_intent_action(&core.picker_props(state), intent))
                .flatten();
            let settings = core.settings.shared_snapshot();
            (picker, feature_models::intent_action(&core.models_props(window, state, &settings), intent))
        };
        match (picker, action) {
            (Some(picker), _) => self.picker_action(window, picker),
            (None, Some(action)) => self.models_action(window, action),
            (None, None) => Ok(()),
        }
    }

    /// Forwards a model picker action to the models domain; the search text stays in the window.
    pub fn picker_action(&self, window: WindowId, action: PickerAction) -> Result<(), HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let state = core.windows.get_mut(&window).ok_or(HostError::UnknownWindow)?;
        core.generation += 1;
        match action {
            PickerAction::SetSearchQuery(query) => state.picker_query = query,
            PickerAction::Select(model) => {
                state.summary.picker_open = false;
                // Selecting only replaces the explicit choice; it cannot fail.
                core.models.apply(ModelsCommand::Select(model)).ok();
            }
            PickerAction::SelectVariant(variant) => {
                core.models.apply(ModelsCommand::SelectVariant(variant)).ok();
            }
            PickerAction::ToggleCustomProvider { provider_id, enabled } => core.toggle_custom(provider_id, enabled)?,
            // The removal is saved on the background worker; the models list follows the saved file.
            PickerAction::RemoveCustomProvider(provider_id) => {
                core.submit_custom_edit(Some(window), CustomProviderEdit::Remove(provider_id))?;
            }
            // Adding an endpoint needs its editor, which no page offers in this build.
            PickerAction::AddCustomProvider => return Err(HostError::NotConnected(Command::ModelsCustomAdd)),
        }
        Ok(())
    }

    /// Adds, replaces, removes or switches a custom endpoint and waits until the endpoint document
    /// is saved: the models domain only takes a list that is on disk. A refused edit writes nothing.
    pub fn edit_custom_providers(&self, edit: CustomProviderEdit) -> Result<ModelsSnapshot, HostError> {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        match edit {
            CustomProviderEdit::SetEnabled { provider_id, enabled } => core.toggle_custom(provider_id, enabled)?,
            CustomProviderEdit::SetCredential { .. } => {
                // A key flag follows the BYOK key table; it is never edited by hand.
                return Err(HostError::Models(ModelsError::CustomProvider(
                    codepuppy_models::custom_providers::CustomProviderError::NotLoaded,
                )));
            }
            edit => {
                core.submit_custom_edit(None, edit)?;
                core.finish_jobs();
                if let Some(error) = core.custom.error.clone() {
                    return Err(error);
                }
            }
        }
        Ok(core.models.snapshot().clone())
    }

    /// Why the last custom endpoint save failed, if it did.
    pub fn custom_providers_error(&self) -> Option<HostError> {
        self.core.borrow().custom.error.clone()
    }

    /// Forwards a models page action to the models and session domains. Drafts and sends belong
    /// to the chat the window shows: its workspace and session slot.
    pub fn models_action(&self, window: WindowId, action: ModelsAction) -> Result<(), HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        if !core.windows.contains_key(&window) {
            return Err(HostError::UnknownWindow);
        }
        core.mark(StartupMilestone::InputReady);
        core.generation += 1;
        match action {
            ModelsAction::TogglePicker => {
                if let Some(state) = core.windows.get_mut(&window) {
                    state.summary.picker_open = !state.summary.picker_open;
                }
                return Ok(());
            }
            ModelsAction::Select(model) => {
                // Selecting only replaces the explicit choice; it cannot fail.
                core.models.apply(ModelsCommand::Select(model)).ok();
                if let Some(state) = core.windows.get_mut(&window) {
                    state.summary.picker_open = false;
                }
                return Ok(());
            }
            _ => {}
        }
        let key = core.draft_key(window).ok_or(HostError::NoWorkspace)?;
        let directory = core
            .windows
            .get(&window)
            .and_then(|state| state.chat.as_ref())
            .map(|chat| chat.directory.clone())
            .ok_or(HostError::NoWorkspace)?;
        let settings = core.settings.shared_snapshot();
        let delivery = match action {
            ModelsAction::TogglePicker | ModelsAction::Select(_) => return Ok(()),
            ModelsAction::AppendDraft(typed) => {
                return Ok(models_binding::append_draft(&mut core.session, &key, &typed)?);
            }
            ModelsAction::DeleteBackward => return Ok(models_binding::delete_backward(&mut core.session, &key)?),
            ModelsAction::Reconcile => {
                let prompts = core.server.prompts.as_deref();
                if let Some(Reconciled { outcome: ReconcileOutcome::Accepted, session }) =
                    models_binding::reconcile(&mut core.session, &key, prompts)?
                {
                    core.mark(StartupMilestone::FirstMessageAdmitted);
                    if let Some(session) = session {
                        core.bind_new_session(window, &key, session);
                    }
                }
                return Ok(());
            }
            ModelsAction::Send => followup(&settings),
            ModelsAction::SendWith(delivery) => delivery,
        };
        let target = SendTarget { key: &key, directory: &directory, delivery };
        let result = models_binding::send(
            core.models.snapshot(),
            &mut core.session,
            target,
            core.server.prompts.as_deref(),
            core.ids.as_ref(),
        )?;
        match result {
            SendResult::Nothing => {}
            SendResult::Stopped(notice) => {
                if let Some(state) = core.windows.get_mut(&window) {
                    state.transient = Some(notice);
                }
            }
            SendResult::Submitted { admitted } => {
                if let Some(state) = core.windows.get_mut(&window) {
                    state.transient = None;
                }
                if let Some(session) = admitted {
                    core.mark(StartupMilestone::FirstMessageAdmitted);
                    // The first send of a new chat started this session; the window now shows it.
                    core.bind_new_session(window, &key, session);
                }
            }
        }
        Ok(())
    }

    /// What the start found in the custom endpoint document.
    pub fn custom_list(&self) -> CustomListState {
        self.core.borrow().custom.list
    }
}
