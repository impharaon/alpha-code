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
        self.session.bind_submissions(sent_from, &session);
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
            self.drain_session_effects(None).ok();
        }
        self.generation += 1;
    }

    /// The models domain's facts resolved for the choice `window` made: what its pages show, its
    /// status bar says and its sends run on. A window without a choice of its own is on the default.
    pub(super) fn window_models(&self, window: WindowId) -> ModelsSnapshot {
        let state = self.windows.get(&window);
        let selected = state.and_then(|state| state.selected_model.as_ref());
        let variant = state.and_then(|state| state.selected_variant.as_ref());
        self.models.snapshot_for(selected, variant)
    }

    /// `window` picked `model`. A reasoning variant it asked for before stays only if the new model
    /// lists it. The models domain hears of the last pick of any window.
    fn choose_model(&mut self, window: WindowId, model: ModelKey) {
        let Some(state) = self.windows.get_mut(&window) else { return };
        state.summary.picker_open = false;
        if state.selected_model.as_ref() != Some(&model) {
            state.selected_variant = self.models.snapshot_for(Some(&model), state.selected_variant.as_ref()).variant;
            state.selected_model = Some(model.clone());
        }
        // Selecting only replaces the explicit choice; it cannot fail.
        self.models.apply(ModelsCommand::Select(model)).ok();
    }

    /// Sends the draft of `key` on the model `window` shows. What stops it is decided here and
    /// nothing is queued then; the engine itself is called on the prompt lane, once. The draft stays
    /// until the engine admitted it, so a full or stopped lane loses nothing.
    pub(super) fn submit_prompt(
        &mut self,
        window: WindowId,
        key: DraftKey,
        directory: CanonicalDirectory,
        delivery: PromptDelivery,
    ) -> Result<(), HostError> {
        let HeldSend { window, key, directory, delivery } =
            match self.start.hold(HeldSend { window, key, directory, delivery }) {
                Ok(()) => return Ok(()),
                Err(send) => send,
            };
        let models = self.window_models(window);
        let draft = models_binding::draft_text(self.session.snapshot(), &key);
        let checked = models_binding::check_send(&models, draft);
        let stopped = match (&checked, &self.server.prompts) {
            (SendCheck::Nothing, _) => return Ok(()),
            (SendCheck::Blocked(reason), _) => Some(SendNotice::Blocked(*reason)),
            (SendCheck::Ready { .. }, None) => Some(SendNotice::EngineOffline),
            (SendCheck::Ready { .. }, Some(_)) => None,
        };
        if let Some(state) = self.windows.get_mut(&window) {
            state.transient = stopped;
        }
        let (SendCheck::Ready { model, variant }, Some(prompts)) = (checked, self.server.prompts.clone()) else {
            self.discover_models();
            return Ok(());
        };
        self.session.apply(codepuppy_session::Command::SetDraftModel {
            key: key.clone(),
            model: Some(model),
            variant,
        })?;
        if self.is_waiting_to_send(&key, delivery) {
            return Ok(());
        }
        let origin = PromptOrigin::for_followup(delivery);
        let prepared = self.session.prepare_prompt_submission(&key, directory.clone(), origin, self.ids.as_ref());
        let prepared = match prepared {
            Ok(prepared) => prepared,
            // Pressed again while this very prompt is on its way.
            Err(SessionError::SubmissionInFlight) => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        if let Some(engine) = self.server.engine.clone() {
            return self.send_on_demand(engine, window, key, directory, prepared);
        }
        self.capabilities_for_send(window);
        let submission = prepared.submission().clone();
        let message_id = submission.message_id.clone();
        let job = HostJob::Prompt { key: key.clone(), message_id: message_id.clone() };
        self.submit_job(Some(window), job, move || HostOutcome::Prompt {
            key,
            message_id,
            receipt: codepuppy_session::send_prepared(prompts.as_ref(), &submission),
        })?;
        self.session.begin_prompt_submission(prepared);
        Ok(())
    }

    /// Checks the last submission of `key` read-only, on the prompt lane. Never resends.
    fn submit_reconcile(&mut self, window: WindowId, key: DraftKey) -> Result<(), HostError> {
        let Some(prompts) = self.server.prompts.clone() else { return Ok(()) };
        let Some(record) = self.session.snapshot().latest_submission(&key) else { return Ok(()) };
        let submission = record.submission.clone();
        let message_id = submission.message_id.clone();
        // A check whose worker ended first leaves the prompt as unconfirmed as before; it can be
        // checked again.
        self.submit_lane_work(Some(window), LaneName::Prompt, move || {
            let outcome = codepuppy_session::probe_submission(prompts.as_ref(), &submission);
            Box::new(move |core, tag, _| {
                core.reconcile_ended(tag, &key, &message_id, outcome);
                None
            })
        })?;
        Ok(())
    }

    /// Settles the prompt `message_id` by what its send came back with. The answer counts for the
    /// account it was sent under, whichever engine generation runs now. After an account change only
    /// a definite refusal is taken as it is; anything else leaves the outcome open for the read-only
    /// check, and nothing is sent again.
    pub(super) fn prompt_ended(
        &mut self,
        tag: &ReceiptTag,
        key: &DraftKey,
        message_id: &MessageId,
        receipt: PromptReceipt,
    ) {
        let same_account = tag.fence.account_epoch == self.fence().account_epoch;
        let receipt = if same_account || receipt.definitely_refused() { receipt } else { PromptReceipt::unanswered() };
        // A submission the session domain no longer holds went with a data clear.
        let Ok(outcome) = self.session.settle_prompt_submission(message_id, receipt) else { return };
        match outcome {
            SubmitOutcome::Admitted { .. } => self.prompt_admitted(tag.window, key, message_id),
            SubmitOutcome::Rejected { error, .. } => {
                // The draft it left from has been replaced, so no page still holds this refusal.
                let unseen = !self.session.snapshot().submissions.contains_key(message_id);
                let state = tag.window.and_then(|window| self.windows.get_mut(&window));
                if unseen
                    && same_account
                    && let Some(state) = state
                {
                    state.job_error = Some(HostError::PromptRefused(error));
                }
            }
            SubmitOutcome::Unconfirmed { .. } => {
                if !self.windows.contains_key(&key.window) {
                    self.give_up_unconfirmed(key.window);
                }
            }
        }
    }

    /// Only the window a prompt was sent from can look for it. Once `window` closed, a prompt whose
    /// outcome is unknown keeps no engine any more.
    pub(super) fn give_up_unconfirmed(&self, window: WindowId) {
        let Some(engine) = &self.server.engine else { return };
        let of_window = self.session.snapshot().submissions.values().filter(|record| record.key.window == window);
        for record in
            of_window.filter(|record| matches!(record.state, codepuppy_session::SubmissionState::Unconfirmed { .. }))
        {
            if let Some(session) = &record.submission.session_id {
                engine.prompt_given_up(session, &record.submission.message_id);
            }
        }
    }

    /// Settles the prompt `message_id` by what its read-only check found under the same account.
    fn reconcile_ended(&mut self, tag: &ReceiptTag, key: &DraftKey, message_id: &MessageId, outcome: ReconcileOutcome) {
        if tag.fence.account_epoch != self.fence().account_epoch {
            return;
        }
        if self.session.settle_reconcile_probe(message_id, outcome) == Ok(ReconcileOutcome::Accepted) {
            self.prompt_admitted(tag.window, key, message_id);
        }
    }

    /// The engine admitted `message_id`, sent from the draft of `key`: the first send of a new chat
    /// started its session, and the window it was sent from now shows it.
    fn prompt_admitted(&mut self, window: Option<WindowId>, key: &DraftKey, message_id: &MessageId) {
        self.mark(StartupMilestone::FirstMessageAdmitted);
        let session = self.session.snapshot().admitted_in(message_id).cloned();
        if let (Some(window), Some(session)) = (window, session) {
            self.bind_new_session(window, key, session);
        }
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
            (None, CustomListState::NotRead | CustomListState::StoredUnread | CustomListState::Unreadable) => {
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
        self.submit_job(window, HostJob::CustomProviders { seq }, move || HostOutcome::CustomProviders {
            seq,
            written: store.write_document(&document).map(|()| queued),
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
    /// write is read back, so the list is never ahead of or behind the file. Returns why the save is
    /// not known to have worked.
    pub(super) fn custom_saved(
        &mut self,
        seq: u64,
        written: Result<CustomProvidersV1, MutationFailure<CustomProvidersDocumentError>>,
    ) -> Result<(), HostError> {
        // The switches the user set last: the list still queued, else the models domain's.
        let switches = self.custom.pending.clone().or_else(|| self.models.snapshot().custom_providers.clone());
        if seq == self.custom.seq {
            self.custom.pending = None;
        }
        let failure = match written {
            // Keys and switches are not part of the document; the ones in memory stay.
            Ok(mut saved) => {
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
                return Ok(());
            }
            Err(MutationFailure::Definite { error }) => HostError::CustomProvidersNotSaved(Some(error)),
            Err(MutationFailure::Ambiguous { .. }) => {
                self.load_custom_providers();
                HostError::CustomProvidersNotSaved(None)
            }
        };
        self.custom.pending = None;
        self.custom.error = Some(failure.clone());
        Err(failure)
    }

    /// Reads the custom endpoint document into the models domain. A missing document leaves the
    /// engine's registrations in charge; a document that cannot be read or admitted is reported and
    /// left as it is (see [`CustomListState`]).
    pub(super) fn load_custom_providers(&mut self) {
        self.diagnostics.frame().note_blocking();
        self.take_custom_document(self.custom.store.read_document());
    }

    /// Takes what the start read of the last run. Models an engine registered meanwhile are newer.
    pub(super) fn models_restored(
        &mut self,
        engine: Result<EngineModelsSnapshot, CatalogError>,
        custom: StoredCustomProviders,
    ) {
        if self.models_unknown()
            && let Ok(engine) = engine
        {
            // Facts of an older engine than the last one that ran are refused.
            self.models.apply(ModelsCommand::EngineFactsArrived(engine)).ok();
        }
        self.take_custom_document(custom);
        self.models_known();
    }

    /// What is stored is known, or it is known that it cannot be read. Whoever asked for models or
    /// sent on one before gets the answer now.
    pub(super) fn models_known(&mut self) {
        let (asked, held) = self.start.models_restored();
        if asked {
            self.discover_models();
        }
        for HeldSend { window, key, directory, delivery } in held {
            if let Err(error) = self.submit_prompt(window, key, directory, delivery)
                && let Some(state) = self.windows.get_mut(&window)
            {
                state.job_error = Some(error);
            }
        }
    }

    pub(super) fn models_unknown(&self) -> bool {
        matches!(self.models.snapshot().engine.facts, codepuppy_contracts::models::EngineModelFacts::NotReady)
    }

    fn take_custom_document(&mut self, stored: StoredCustomProviders) {
        let keyed = self.keyed_providers();
        self.custom.list = match stored {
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
        models: &ModelsSnapshot,
    ) -> feature_models::ViewProps {
        let key = self.draft_key(window);
        // A blocked-send notice is shown only while the models domain still blocks for it.
        let transient = state.transient.filter(|notice| match notice {
            SendNotice::Blocked(reason) => models.send_block == Some(*reason),
            _ => true,
        });
        let mut props = models_binding::props(
            models,
            self.session.snapshot(),
            key.as_ref(),
            followup(settings),
            state.summary.picker_open,
            state.preedit.clone(),
            transient,
        );
        // The picker searches with the window's query.
        props.picker = state.summary.picker_open.then(|| models_binding::picker_props(models, &state.picker_query));
        props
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

    /// A press on the models page, its open picker included.
    pub fn models_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let action = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            let settings = core.settings.shared_snapshot();
            let props = core.models_props(window, state, &settings, &core.window_models(window));
            feature_models::intent_action(&props, intent)
        };
        action.map_or(Ok(()), |action| self.models_action(window, action))
    }

    /// Applies a model picker action. The search text and the choice stay in the window, and the
    /// models domain hears of the choice; custom endpoints are the models domain's.
    pub fn picker_action(&self, window: WindowId, action: PickerAction) -> Result<(), HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let state = core.windows.get_mut(&window).ok_or(HostError::UnknownWindow)?;
        core.generation += 1;
        match action {
            PickerAction::SetSearchQuery(query) => state.picker_query = query,
            PickerAction::Select(model) => core.choose_model(window, model),
            PickerAction::SelectVariant(variant) => {
                state.selected_variant.clone_from(&variant);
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
        // The edit changes the stored list, so that is read first.
        core.finish_models()?;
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
        if let ModelsAction::Picker(action) = action {
            return self.picker_action(window, action);
        }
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
                core.discover_models();
                return Ok(());
            }
            ModelsAction::Select(model) => {
                core.choose_model(window, model);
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
            ModelsAction::TogglePicker | ModelsAction::Select(_) | ModelsAction::Picker(_) => return Ok(()),
            ModelsAction::AppendDraft(typed) => {
                return Ok(models_binding::append_draft(&mut core.session, &key, &typed)?);
            }
            ModelsAction::DeleteBackward => return Ok(models_binding::delete_backward(&mut core.session, &key)?),
            ModelsAction::Reconcile => return core.submit_reconcile(window, key),
            ModelsAction::Send => followup(&settings),
            ModelsAction::SendWith(delivery) => delivery,
        };
        core.submit_prompt(window, key, directory, delivery)
    }

    /// What the start found in the custom endpoint document.
    pub fn custom_list(&self) -> CustomListState {
        self.core.borrow().custom.list
    }
}
