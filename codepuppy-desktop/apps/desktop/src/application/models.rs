//! Models use cases: drafts and sends from the models page, the picker, custom endpoints and the
//! platform catalog.
//!
//! An endpoint the user saves goes to two places, one after the other: its document on the host lane,
//! then its key into the account's key table on the account lane, behind the restore of the stored
//! keys. The window's form stays open until both are stored, so nothing typed is lost before that.

use std::path::PathBuf;

use codepuppy_contracts::entities::EnginePurpose;
use codepuppy_contracts::models::{PreflightBlockReason, ProviderId, SendBlockReason};
use codepuppy_contracts::runtime::{ActivationPolicy, ActivationReason};
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};
use codepuppy_models::{PlatformCatalogV4, decode_model_catalog_v4};
use codepuppy_ui::Message;
use feature_models::{CustomProviderField, CustomProviderForm, FormProblem};

use super::*;
use crate::composition::PlatformWriteHardening;
use crate::composition::engine::EngineDemand;
use crate::runtime::ResourceKey;

/// The endpoint list a save put on disk, or why it is not known to be there.
type WrittenCustomList = Result<CustomProvidersV1, MutationFailure<CustomProvidersDocumentError>>;

/// The save of what `window` typed into its form, as save `seq` of the endpoint document.
#[derive(Clone)]
struct FormSave {
    window: WindowId,
    seq: u64,
    provider: ProviderId,
}

/// Reads `bytes` as the platform catalog, whether they were just fetched or kept by an earlier run.
/// Only `ModelCatalogV4` is one.
fn platform_catalog(bytes: &[u8]) -> Result<PlatformCatalogV4, HostError> {
    let decoded = std::str::from_utf8(bytes).ok().and_then(|text| decode_model_catalog_v4(text).ok());
    decoded.ok_or(HostError::Models(ModelsError::Catalog(CatalogError::Invalid)))
}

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
            if stopped == Some(SendNotice::Blocked(SendBlockReason::Preflight(PreflightBlockReason::ByokNotRegistered)))
            {
                self.register_own_models(window);
            }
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
            self.retire_outdated_engine();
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

    /// The endpoint list the next change starts from: the one queued for saving, else the models
    /// domain's. A list that could not be read is never replaced.
    fn latest_custom_list(&self) -> Result<CustomProvidersV1, HostError> {
        match (&self.custom.pending, self.custom.list) {
            (Some(pending), _) => Ok(pending.clone()),
            (None, CustomListState::NotRead | CustomListState::StoredUnread | CustomListState::Unreadable) => {
                Err(HostError::CustomProvidersUnreadable)
            }
            (None, CustomListState::Loaded) => Ok(self.models.snapshot().custom_providers.clone().unwrap_or_default()),
            // The first endpoint creates the document.
            (None, CustomListState::NotStored) => Ok(CustomProvidersV1::default()),
        }
    }

    /// The write of `next` as the endpoint document. It belongs on the host lane.
    fn custom_write(&self, next: &CustomProvidersV1) -> impl FnOnce() -> WrittenCustomList + Send + use<> {
        let (store, document, next) = (self.custom.store.clone(), models_binding::document_of(next), next.clone());
        move || store.write_document(&document).map(|()| next)
    }

    /// `next` is on its way to the disk as save `seq`: the next change builds on it.
    fn custom_queued(&mut self, seq: u64, next: CustomProvidersV1) {
        self.custom.pending = Some(next);
        self.custom.error = None;
        self.custom.seq = seq;
    }

    /// Validates `edit` against the latest list and queues the save of the result. A refused edit writes
    /// nothing; the models domain takes the list once it is on disk.
    pub(super) fn submit_custom_edit(
        &mut self,
        window: Option<WindowId>,
        edit: CustomProviderEdit,
    ) -> Result<(), HostError> {
        let refused = |error| HostError::Models(ModelsError::CustomProvider(error));
        let next = self.latest_custom_list()?.apply(edit).map_err(refused)?;
        let (seq, write) = (self.custom.seq + 1, self.custom_write(&next));
        // A refused save changes nothing: the list stays as it was and the edit can be made again.
        self.submit_job(window, HostJob::CustomProviders { seq }, move || HostOutcome::CustomProviders {
            seq,
            written: write(),
        })?;
        self.custom_queued(seq, next);
        Ok(())
    }

    fn custom_form(&mut self, window: WindowId) -> Option<&mut CustomProviderForm> {
        self.windows.get_mut(&window)?.custom_provider_form.as_mut()
    }

    /// Opens the form of `window` with the stored endpoint `provider`. A form that is open for it
    /// already keeps what was typed.
    fn edit_custom_form(&mut self, window: WindowId, provider: &ProviderId) -> Result<(), HostError> {
        let list = self.latest_custom_list()?;
        // Removed since the row was drawn.
        let Some(entry) = list.get(provider) else { return Ok(()) };
        if let Some(state) = self.windows.get_mut(&window) {
            let open = state.custom_provider_form.as_ref().and_then(|form| form.editing.as_ref());
            if open != Some(provider) {
                state.custom_provider_form = Some(models_binding::form_of(entry));
            }
        }
        Ok(())
    }

    /// Saves what `window` typed into its form: the endpoint, then its key when one was typed. A field
    /// the models domain does not admit is named and nothing is written.
    fn save_custom_form(&mut self, window: WindowId) -> Result<(), HostError> {
        let Some(form) = self.custom_form(window).cloned().filter(|form| form.saving.is_none()) else {
            return Ok(());
        };
        let list = self.latest_custom_list()?;
        let (provider, next) = match models_binding::list_with(&list, &form) {
            Ok(accepted) => accepted,
            Err(field) => return Err(self.refuse_custom_form(window, field)),
        };
        let (seq, write) = (self.custom.seq + 1, self.custom_write(&next));
        let save = FormSave { window, seq, provider: provider.clone() };
        let (aborted, key) = (save.clone(), models_binding::typed_key(&form));
        self.submit_lane_work_or(
            Some(window),
            LaneName::Host,
            move |core, _| {
                let unknown = MutationFailure::Ambiguous {
                    correlation_id: String::new(),
                    cause: codepuppy_contracts::primitives::AmbiguousCause::DurabilityUnconfirmed,
                };
                core.custom_form_written(&aborted, None, Err(unknown));
            },
            move || {
                let written = write();
                Box::new(move |core, _, _| core.custom_form_written(&save, key, written))
            },
        )?;
        self.custom_queued(seq, next);
        if let Some(form) = self.custom_form(window) {
            form.saving = Some(seq);
            form.problem = None;
            // From here on the endpoint exists: what is typed next changes it.
            form.editing = Some(provider);
        }
        Ok(())
    }

    fn refuse_custom_form(&mut self, window: WindowId, field: CustomProviderField) -> HostError {
        if let Some(form) = self.custom_form(window) {
            form.problem = Some(FormProblem::Refused(field));
        }
        HostError::OperationRefused(Message::SettingsErrorInvalidInput)
    }

    /// The document of a form save was written, or not. Its key follows the endpoint.
    fn custom_form_written(
        &mut self,
        save: &FormSave,
        key: Option<Redacted<String>>,
        written: WrittenCustomList,
    ) -> Option<HostError> {
        let stored = self.custom_saved(save.seq, written);
        let queued = match (stored, key) {
            (Ok(()), Some(key)) => self.store_custom_key(save, key),
            (stored, _) => return self.custom_form_ended(save, stored),
        };
        queued.err().and_then(|error| self.custom_form_ended(save, Err(error)))
    }

    /// Puts the key of a saved endpoint into the account's key table.
    fn store_custom_key(&mut self, save: &FormSave, api_key: Redacted<String>) -> Result<(), HostError> {
        let account = self.account.host.as_ref().ok_or(HostError::AccountUnavailable)?;
        let (service, provider) = (Arc::clone(&account.service), save.provider.clone());
        let (aborted, save) = (save.clone(), save.clone());
        self.submit_lane_work_or(
            Some(save.window),
            LaneName::Account,
            move |core, _| {
                core.custom_form_ended(&aborted, Err(HostError::Interrupted));
            },
            move || {
                let stored = service.apply(codepuppy_account::Command::SetByokKey { provider, api_key });
                Box::new(move |core, _, _| {
                    // Why a key store failed is not something the window can say in more detail.
                    let refused = |_| HostError::OperationRefused(Message::SettingsErrorWriteFailed);
                    core.custom_form_ended(&save, stored.map(|_| ()).map_err(refused))
                })
            },
        )?;
        Ok(())
    }

    /// A form save is over. The form closes once everything typed into it is stored; text typed since
    /// keeps it open, and so does a failure.
    fn custom_form_ended(&mut self, save: &FormSave, ended: Result<(), HostError>) -> Option<HostError> {
        self.sync_custom_credentials();
        let exists = self.latest_custom_list().is_ok_and(|list| list.contains(&save.provider));
        if let Some(state) = self.windows.get_mut(&save.window) {
            let form = state.custom_provider_form.take();
            state.custom_provider_form = form.filter(|form| ended.is_err() || form.saving != Some(save.seq));
            if let (Err(_), Some(form)) = (&ended, state.custom_provider_form.as_mut()) {
                if form.saving == Some(save.seq) {
                    form.saving = None;
                    form.problem = Some(FormProblem::NotSaved);
                }
                if !exists && form.editing.as_ref() == Some(&save.provider) {
                    form.editing = None;
                }
            }
        }
        match ended {
            Ok(()) => {
                self.register_own_models(save.window);
                None
            }
            Err(error) => Some(error),
        }
    }

    /// Forgets the key of every endpoint of `before` that `now` no longer has. The newest window says
    /// when a key could not be removed.
    fn forget_removed_keys(&mut self, before: &CustomProvidersV1, now: &CustomProvidersV1) {
        let keyed = self.keyed_providers();
        let gone = before.entries().iter().map(|entry| &entry.provider_id);
        let gone: Vec<ProviderId> = gone.filter(|id| !now.contains(id) && keyed.contains(id)).cloned().collect();
        let Some(service) = self.account.host.as_ref().map(|account| Arc::clone(&account.service)) else { return };
        if gone.is_empty() {
            return;
        }
        let window = self.windows.ids().last().copied();
        let queued = self.submit_lane_work(window, LaneName::Account, move || {
            let remove = |provider| service.apply(codepuppy_account::Command::RemoveByokKey { provider });
            let failed = gone.into_iter().map(remove).filter(Result::is_err).count() > 0;
            Box::new(move |_, _, _| failed.then_some(HostError::OperationRefused(Message::SettingsErrorWriteFailed)))
        });
        if let (Err(error), Some(state)) = (queued, window.and_then(|window| self.windows.get_mut(&window))) {
            state.job_error = Some(error.into());
        }
    }

    /// The interactive engine as the registry knows it, starting or running.
    fn interactive_engine(&self) -> Option<(ResourceKey, LeaseGeneration)> {
        let engine = self.server.engine.as_ref()?;
        let key = engine.key(EnginePurpose::Interactive).ok()?;
        let generation = engine.registry().view(&key)?.generation;
        Some((key, generation))
    }

    /// Whether the engine has work of the user it must not lose.
    fn engine_at_work(&self) -> bool {
        let turns = self.server.engine.as_ref().is_some_and(|engine| !engine.running_turns().is_empty());
        turns || self.prompts.pending() > 0 || !self.server.starting.is_empty()
    }

    /// Stops the engine when it still has the custom endpoints as they were before the user changed
    /// them, so that the request at hand starts one that has them as they are. An engine at work goes
    /// on; the first request after its work replaces it.
    fn retire_outdated_engine(&self) {
        let (Some(engine), Some(outdated)) = (&self.server.engine, self.models.outdated_engine()) else { return };
        if self.engine_at_work() {
            return;
        }
        if let Some((key, _)) = self.interactive_engine() {
            // Does nothing when that engine is not the one that runs any more.
            engine.registry().retire(&key, outdated);
        }
    }

    /// Asks for an engine that was started with the user's own endpoints and keys as they are now, so
    /// that it registers their models. What it registered arrives with [`Self::follow_engine`]. While
    /// the engine works nothing is asked: replacing it would end that work.
    fn register_own_models(&mut self, window: WindowId) {
        let Some(engine) = self.server.engine.clone() else { return };
        if self.engine_at_work() {
            return;
        }
        self.retire_outdated_engine();
        let demand = EngineDemand {
            policy: ActivationPolicy::OnEvent,
            reason: ActivationReason::CapabilityDiscovery,
            ..EngineDemand::user("models.register")
        };
        let asked = self.submit_lane_work(Some(window), LaneName::Engine, move || {
            let started = engine.request_blocking(LeaseOwner::Application, demand).map(|held| engine.give_back(held));
            let offline = started.is_err();
            Box::new(move |_, _, _| offline.then_some(HostError::Control(ControlFailure::EngineOffline)))
        });
        // A lane that takes nothing now is asked again by the next send on such a model.
        asked.ok();
    }

    /// Switches a custom endpoint on or off. The endpoint document has no switch, so this lasts
    /// until the app quits; an endpoint starts switched on.
    pub(super) fn toggle_custom(&mut self, provider_id: ProviderId, enabled: bool) -> Result<(), HostError> {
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
    pub(super) fn custom_saved(&mut self, seq: u64, written: WrittenCustomList) -> Result<(), HostError> {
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
                self.take_custom_list(saved);
                self.sync_custom_credentials();
                return Ok(());
            }
            Err(MutationFailure::Definite { error }) => HostError::CustomProvidersNotSaved(Some(error)),
            Err(MutationFailure::Ambiguous { .. }) => {
                self.read_custom_providers();
                HostError::CustomProvidersNotSaved(None)
            }
        };
        self.custom.pending = None;
        self.custom.error = Some(failure.clone());
        Err(failure)
    }

    /// Makes `list`, which is on disk, the models domain's. The keys of the endpoints it no longer has
    /// go, and an engine that read the list before is out of date.
    fn take_custom_list(&mut self, list: CustomProvidersV1) {
        let before = self.models.snapshot().custom_providers.clone().unwrap_or_default();
        // What the start reads changes nothing: an engine that runs already read the same document.
        let known = std::mem::replace(&mut self.custom.list, CustomListState::Loaded) != CustomListState::NotRead;
        if known {
            self.forget_removed_keys(&before, &list);
            if models_binding::document_of(&before) != models_binding::document_of(&list) {
                let engine = self.interactive_engine().map(|(_, generation)| generation);
                self.models.endpoints_saved_after(engine);
            }
        }
        // A validated list always replaces the one before.
        self.models.apply(ModelsCommand::CustomProvidersChanged(list)).ok();
    }

    /// Reads what is stored about models here: the custom endpoint document and the platform catalog.
    pub(super) fn load_custom_providers(&mut self) {
        self.read_custom_providers();
        let stored = codepuppy_storage::read_raw(&self.platform_catalog_path());
        self.take_stored_catalog(stored);
    }

    /// Reads the custom endpoint document into the models domain. A missing document leaves the
    /// engine's registrations in charge; a document that cannot be read or admitted is reported and
    /// left as it is (see [`CustomListState`]).
    fn read_custom_providers(&mut self) {
        self.diagnostics.frame().note_blocking();
        self.take_custom_document(self.custom.store.read_document());
    }

    /// Where the platform catalog is kept between runs, as the platform sent it. The engine's own
    /// snapshot of it is another file with another format.
    fn platform_catalog_path(&self) -> PathBuf {
        self.app.wiper.root().join(codepuppy_storage::relative_path(LayoutKey::LiveModels))
    }

    /// Takes the platform catalog an earlier run kept. Without one, or with one this build does not
    /// read, the next fetch brings it; the file is left as it is.
    fn take_stored_catalog(&mut self, stored: Result<RawReadOutcome, StorageFailure>) {
        if let Ok(RawReadOutcome::Bytes(bytes)) = stored
            && let Ok(platform) = platform_catalog(&bytes)
        {
            self.take_platform_catalog(platform);
        }
    }

    /// Makes `platform` the platform catalog of the models domain, and of the one a data clear builds.
    fn take_platform_catalog(&mut self, platform: PlatformCatalogV4) {
        self.catalog = self.catalog.with_platform(&platform);
        // A decoded catalog only replaces facts; the domain refuses none.
        self.models.apply(ModelsCommand::PlatformCatalogArrived(platform)).ok();
    }

    /// Reads the kept platform catalog back on the host lane. One that is fetched meanwhile is newer.
    fn restore_platform_catalog(&mut self) {
        let (path, before) = (self.platform_catalog_path(), self.catalog.clone());
        let job = HostJob::Work { lane: LaneName::Host, on_abort: None };
        let queued = self.queue_job(None, job, move || {
            let stored = codepuppy_storage::read_raw(&path);
            HostOutcome::Apply(Box::new(move |core, _, _| {
                if core.catalog == before {
                    core.take_stored_catalog(stored);
                }
                None
            }))
        });
        // The next fetch brings what a full lane does not read.
        queued.ok();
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
        self.restore_platform_catalog();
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
                Ok(list) => return self.take_custom_list(list),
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
        props.picker = state.summary.picker_open.then(|| feature_models::PickerProps {
            form: state.custom_provider_form.clone(),
            ..models_binding::picker_props(models, &state.picker_query)
        });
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

    /// Takes `bytes`, a platform catalog as `GET /v1/models` answers it (`ModelCatalogV4`), into use and
    /// keeps it for the next start, which reads it back the same way. Anything else is refused by name
    /// and changes nothing. A model the catalog no longer has stays chosen in the windows that chose
    /// it: they say why it cannot run.
    pub fn apply_platform_catalog_bytes(&self, bytes: &[u8]) -> Result<ModelsSnapshot, HostError> {
        let platform = platform_catalog(bytes)?;
        let mut core = self.core.borrow_mut();
        let (path, bytes) = (core.platform_catalog_path(), bytes.to_vec());
        core.submit_lane_work(None, LaneName::Host, move || {
            // A catalog that could not be kept is fetched again; the file before stays whole.
            codepuppy_storage::write_durable(&path, &bytes, Confidentiality::Ordinary, &PlatformWriteHardening).ok();
            Box::new(|_, _, _| None)
        })?;
        core.take_platform_catalog(platform);
        core.generation += 1;
        Ok(core.models.snapshot().clone())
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
        if let Some(action) = action {
            return self.models_action(window, action);
        }
        // Signing in and paying are the account page's: a blocked send leads there, and the draft and
        // the chosen model wait here.
        if let Some(Command::AccountSignIn | Command::SurfaceAccount) = intent.command() {
            self.set_surface(window, Surface::Account);
        }
        Ok(())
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
            PickerAction::AddCustomProvider => {
                // A form that is open already keeps what was typed.
                state.custom_provider_form.get_or_insert_default();
                state.summary.picker_open = true;
                core.switch_surface(window, Surface::Models);
            }
            PickerAction::EditCustomProvider(provider_id) => core.edit_custom_form(window, &provider_id)?,
            PickerAction::SetCustomProviderProtocol(protocol) => {
                if let Some(form) = state.custom_provider_form.as_mut() {
                    form.set_protocol(protocol);
                }
            }
            PickerAction::SaveCustomProvider => core.save_custom_form(window)?,
            PickerAction::CancelCustomProvider => state.custom_provider_form = None,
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
