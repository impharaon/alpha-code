//! Models use cases: drafts and sends from the models page, the picker, custom endpoints and the
//! platform catalog.
//!
//! An endpoint the user saves goes to two places, one after the other: its document on the host lane,
//! then its key into the account's key table on the account lane, behind the restore of the stored
//! keys. The window's form stays open until both are stored, so nothing typed is lost before that. The key
//! of a built-in provider takes the second way alone.
//!
//! Which providers have a key is the account domain's to say. The catalog facts of the host name them for
//! the pages, so no frame asks the account while it seals one.

use std::path::PathBuf;
use std::time::Duration;

use codepuppy_contracts::entities::EnginePurpose;
use codepuppy_contracts::models::{PreflightBlockReason, ProviderId, ReasoningVariantId, SendBlockReason};
use codepuppy_contracts::runtime::{ActivationPolicy, ActivationReason};
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};
use codepuppy_models::{ChatChoice, PlatformCatalogV4, SessionBinding, decode_model_catalog_v4, keyed_byok_providers};
use codepuppy_session::{ModelPick, StartedChat};
use codepuppy_ui::Message;
use feature_models::{CustomProviderField, CustomProviderForm, FormProblem};

use super::workspace::store_app_state;
use super::*;
use crate::composition::PlatformWriteHardening;
use crate::composition::engine::EngineDemand;
use crate::runtime::ResourceKey;

/// The custom endpoint document (`CustomProvidersDocumentV1`, the published truth file) as the host
/// holds it. A document that is read becomes the models domain's list; one that cannot be read or
/// admitted is reported and never overwritten.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CustomListState {
    /// The start has not read the document yet.
    NotRead,
    /// No document: the engine's registrations decide which custom endpoints are offered until the
    /// first one is added, which creates it.
    #[default]
    NotStored,
    /// The document was read and is the models domain's list.
    Loaded,
    /// A document exists that this build cannot accept (it fails the published reader's checks, or
    /// an endpoint is not admitted); it is left untouched and edits are refused.
    StoredUnread,
    /// The document could not be read at all; edits are refused.
    Unreadable,
}

/// The custom endpoint document and the saves queued for it.
pub(super) struct CustomEndpoints {
    pub(super) store: codepuppy_storage::CustomProvidersFileStore,
    /// What the custom endpoint document holds.
    pub(super) list: CustomListState,
    /// The latest list queued for saving and not yet saved; the next edit builds on it.
    pub(super) pending: Option<CustomProvidersV1>,
    /// Counts accepted saves; only the latest one clears `pending`.
    pub(super) seq: u64,
    /// Why the last save failed.
    pub(super) error: Option<HostError>,
}

/// The models domain and what it is told.
pub(super) struct ModelsScope {
    pub(super) service: ModelsService,
    /// What the models domain reads its registrations from; a data clear rebuilds the domain over it.
    pub(super) registration: Arc<dyn RegistrationSource>,
    /// The catalog and start account facts the models domain is rebuilt with.
    pub(super) catalog: CatalogFacts,
    /// Where the platform's own catalog is read from.
    pub(super) catalog_feed: Option<Arc<dyn CatalogFeedPort>>,
    pub(super) start_account: AccountFacts,
    pub(super) published_preference: Option<Option<EngineModelRef>>,
    pub(super) custom: CustomEndpoints,
    /// Keeps the model used last for the next run.
    pub(super) app_state: AppStateFileStore,
}

/// The endpoint list a save put on disk, or why it is not known to be there.
type WrittenCustomList = Result<CustomProvidersV1, MutationFailure<CustomProvidersDocumentError>>;

/// The save of what `window` typed into its form, as save `seq` of the endpoint document.
#[derive(Clone)]
struct FormSave {
    window: WindowId,
    seq: u64,
    provider: ProviderId,
}

/// A change of the key of the built-in provider `provider`, asked for in `window`: the save `save` of its
/// form, or the removal when there is none.
#[derive(Clone)]
struct KeyEdit {
    window: WindowId,
    provider: ProviderId,
    save: Option<u64>,
}

/// Reads `bytes` as the platform catalog, whether they were just fetched or kept by an earlier run.
/// Only `ModelCatalogV4` is one.
fn platform_catalog(bytes: &[u8]) -> Result<PlatformCatalogV4, HostError> {
    let decoded = std::str::from_utf8(bytes).ok().and_then(|text| decode_model_catalog_v4(text).ok());
    decoded.ok_or(HostError::Models(ModelsError::Catalog(CatalogError::Invalid)))
}

impl HostCore {
    /// A window whose new chat became a session shows that session from now on, so its timeline, stop and
    /// follow-ups address it. What the slot had is the session's already. A window that went to another
    /// chat meanwhile stays there.
    pub(super) fn follow_started_chats(&mut self) {
        for StartedChat { slot, session } in self.conversation.session.take_started_chats() {
            self.kernel.generation += 1;
            if self.draft_key(slot.window).as_ref() == Some(&slot)
                && let Some(chat) = self.windows.get_mut(&slot.window).and_then(|state| state.chat.as_mut())
            {
                chat.session = Some(session);
            }
        }
    }

    /// `window` begins another new chat in `workspace`. One it started there before that has no answer yet,
    /// or waits for the engine to start, leaves the slot to it.
    pub(super) fn leave_started_chat(&mut self, window: WindowId, workspace: WorkspaceId) {
        let slot = DraftKey { window, workspace, session: None };
        self.leave_waiting_send(&slot);
        self.conversation.session.leave_unanswered_chat(&slot);
    }

    /// What the chat of `key` brings to the resolution of its model.
    fn chat_choice(&self, key: &DraftKey) -> ChatChoice {
        let session = self.conversation.session.snapshot();
        let bound = session.bound_model(key);
        let pick = session.picked_models.get(key);
        ChatChoice {
            explicit: pick.map(|pick| pick.model.clone()),
            variant: pick.map_or_else(|| bound.and_then(|(_, variant)| variant.cloned()), |pick| pick.variant.clone()),
            session: match bound {
                Some((model, _)) => Some(SessionBinding::Model(model.clone())),
                None => key.session.as_ref().map(|_| SessionBinding::Unknown),
            },
        }
    }

    /// What the chat `window` shows brings to the resolution of its model, or the window without one.
    fn window_choice(&self, window: WindowId) -> ChatChoice {
        if let Some(key) = self.draft_key(window) {
            return self.chat_choice(&key);
        }
        let early = self.windows.get(&window).and_then(|state| state.early_pick.clone());
        early.map_or_else(ChatChoice::default, |ModelPick { model, variant }| ChatChoice {
            explicit: Some(model),
            variant,
            ..ChatChoice::default()
        })
    }

    /// The models domain's facts resolved for the chat `window` shows: what its pages show, its status bar
    /// says and its sends run on.
    pub(super) fn window_models(&self, window: WindowId) -> ModelsSnapshot {
        self.models.service.snapshot_for(&self.window_choice(window))
    }

    /// The user picked `model` for the chat `window` shows, and for no other. A reasoning variant the chat
    /// had stays only if the model lists it.
    fn choose_model(&mut self, window: WindowId, model: ModelKey) {
        let asked = ChatChoice { explicit: Some(model.clone()), ..self.window_choice(window) };
        let variant = self.models.service.snapshot_for(&asked).variant;
        self.pick_model(window, ModelPick { model: model.clone(), variant });
        if let Some(state) = self.windows.get_mut(&window) {
            state.summary.picker_open = false;
        }
        self.keep_last_used(model);
    }

    /// The user asked for `variant` of the model the chat of `window` is on, which picks the two together.
    fn choose_variant(&mut self, window: WindowId, variant: Option<ReasoningVariantId>) {
        if let Some(model) = self.window_models(window).chat_model().cloned() {
            self.pick_model(window, ModelPick { model, variant });
        }
    }

    fn pick_model(&mut self, window: WindowId, pick: ModelPick) {
        if let Some(key) = self.draft_key(window) {
            // A pick only replaces the one before; it cannot fail.
            self.conversation.session.apply(codepuppy_session::Command::PickModel { key, pick }).ok();
        } else if let Some(state) = self.windows.get_mut(&window) {
            state.early_pick = Some(pick);
        }
    }

    /// What was picked in `window` before it had a chat is for the new chat it has now.
    pub(super) fn take_early_pick(&mut self, window: WindowId) {
        let Some(state) = self.windows.get_mut(&window) else { return };
        let Some(chat) = &state.chat else { return };
        let key = DraftKey { window, workspace: chat.workspace.clone(), session: None };
        if let Some(pick) = state.early_pick.take() {
            self.conversation.session.apply(codepuppy_session::Command::PickModel { key, pick }).ok();
        }
    }

    /// Writes `model` down on the host lane as the one used last, for the list of the next run. A disk that
    /// refuses it changes nothing in this run.
    fn keep_last_used(&mut self, model: ModelKey) {
        let store = self.models.app_state.clone();
        let kept = self.submit_lane_work(None, LaneName::Host, move || -> HostApply {
            store_app_state(&store, &AppStateCommand::SetSelectedModel(Some(model)));
            Box::new(|_, _, _| None)
        });
        kept.ok();
    }

    /// Sends the draft of `key` on the model its chat is on, which its page shows. What stops it is decided here and
    /// nothing is queued then; the engine itself is called on the prompt lane, once. The draft stays
    /// until the engine admitted it, so a full or stopped lane loses nothing.
    pub(super) fn submit_prompt(
        &mut self,
        window: WindowId,
        key: DraftKey,
        directory: CanonicalDirectory,
        delivery: PromptDelivery,
    ) -> Result<(), HostError> {
        self.draft_passes(&key)?;
        let HeldSend { window, key, directory, delivery } =
            match self.start.hold(HeldSend { window, key, directory, delivery }) {
                Ok(()) => return Ok(()),
                Err(send) => send,
            };
        let models = self.models.service.snapshot_for(&self.chat_choice(&key));
        let draft = models_binding::draft_text(self.conversation.session.snapshot(), &key);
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
        self.conversation.session.apply(codepuppy_session::Command::SetDraftModel {
            key: key.clone(),
            model,
            variant,
        })?;
        if self.is_waiting_to_send(&key, delivery) {
            return Ok(());
        }
        let origin = PromptOrigin::for_followup(delivery);
        let prepared = self.conversation.session.prepare_prompt_submission(
            &key,
            directory.clone(),
            origin,
            self.kernel.ids.as_ref(),
        );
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
        self.conversation.session.begin_prompt_submission(prepared);
        Ok(())
    }

    /// Checks the last submission of `key` read-only, on the prompt lane. Never resends.
    fn submit_reconcile(&mut self, window: WindowId, key: DraftKey) -> Result<(), HostError> {
        let Some(prompts) = self.server.prompts.clone() else { return Ok(()) };
        let Some(record) = self.conversation.session.snapshot().latest_submission(&key) else { return Ok(()) };
        let submission = record.submission.clone();
        let message_id = submission.message_id.clone();
        // A check whose worker ended first leaves the prompt as unconfirmed as before; it can be
        // checked again.
        self.submit_lane_work(Some(window), LaneName::Prompt, move || {
            let outcome = codepuppy_session::probe_submission(prompts.as_ref(), &submission);
            Box::new(move |core, tag, _| {
                core.reconcile_ended(tag, &message_id, outcome);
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
        let Ok(outcome) = self.conversation.session.settle_prompt_submission(message_id, receipt) else { return };
        match outcome {
            SubmitOutcome::Admitted { .. } => self.prompt_admitted(),
            SubmitOutcome::Rejected { error, .. } => {
                // The draft it left from has been replaced, so no page still holds this refusal.
                let unseen = !self.conversation.session.snapshot().submissions.contains_key(message_id);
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
        let of_window =
            self.conversation.session.snapshot().submissions.values().filter(|record| record.key.window == window);
        for record in
            of_window.filter(|record| matches!(record.state, codepuppy_session::SubmissionState::Unconfirmed { .. }))
        {
            if let Some(session) = &record.submission.session_id {
                engine.prompt_given_up(session, &record.submission.message_id);
            }
        }
    }

    /// Settles the prompt `message_id` by what its read-only check found under the same account.
    fn reconcile_ended(&mut self, tag: &ReceiptTag, message_id: &MessageId, outcome: ReconcileOutcome) {
        if tag.fence.account_epoch != self.fence().account_epoch {
            return;
        }
        if self.conversation.session.settle_reconcile_probe(message_id, outcome) == Ok(ReconcileOutcome::Accepted) {
            self.prompt_admitted();
        }
    }

    /// The engine admitted a prompt. The first one of a new chat started its session, and the window it was
    /// sent from now shows it.
    fn prompt_admitted(&mut self) {
        self.mark(StartupMilestone::FirstMessageAdmitted);
        self.follow_started_chats();
    }

    /// Takes over from the account which built-in providers have a key: the pages list them by it, and the
    /// models domain judges by it. Before the stored keys are read nobody knows. A host without an engine
    /// of its own has the ones its catalog facts name.
    pub(super) fn sync_provider_keys(&mut self) {
        if !self.start.account_known() || self.server.engine.is_none() {
            return;
        }
        let Some(account) = self.account.host.as_ref() else { return };
        let configured = account.service.byok_status().configured;
        self.models.catalog.local_keyed_byok_providers = keyed_byok_providers(&configured, None);
        // It only replaces what was known.
        self.models.service.apply(ModelsCommand::ConfiguredByokChanged(configured)).ok();
    }

    /// Saves the key `window` typed for a built-in provider.
    fn save_provider_key(&mut self, window: WindowId) -> Result<(), HostError> {
        let Some(form) = self.custom_form(window).cloned().filter(|form| form.saving.is_none()) else {
            return Ok(());
        };
        let Some(provider) = form.built_in.clone() else { return Ok(()) };
        let Some(api_key) = models_binding::typed_key(&form) else {
            return Err(self.refuse_custom_form(window, CustomProviderField::ApiKey));
        };
        // Every job counts, so no other save has this number.
        let seq = self.kernel.submitted;
        let edit = KeyEdit { window, provider: provider.clone(), save: Some(seq) };
        self.edit_provider_key(edit, codepuppy_account::Command::SetByokKey { provider, api_key })?;
        if let Some(form) = self.custom_form(window) {
            form.saving = Some(seq);
            form.problem = None;
        }
        Ok(())
    }

    fn remove_provider_key(&mut self, window: WindowId, provider: ProviderId) -> Result<(), HostError> {
        let edit = KeyEdit { window, provider: provider.clone(), save: None };
        self.edit_provider_key(edit, codepuppy_account::Command::RemoveByokKey { provider })
    }

    /// Hands `command`, the change `edit` makes to the key table, to the account lane.
    fn edit_provider_key(&mut self, edit: KeyEdit, command: codepuppy_account::Command) -> Result<(), HostError> {
        let account = self.account.host.as_ref().ok_or(HostError::AccountUnavailable)?;
        let (service, aborted) = (Arc::clone(&account.service), edit.clone());
        self.submit_lane_work_or(
            Some(edit.window),
            LaneName::Account,
            move |core, _| {
                core.provider_key_edited(&aborted, Err(HostError::Interrupted));
            },
            move || {
                let stored = service.apply(command);
                Box::new(move |core, _, _| {
                    // Why a key store failed is not something the window can say in more detail.
                    let refused = |_| HostError::OperationRefused(Message::SettingsErrorWriteFailed);
                    core.provider_key_edited(&edit, stored.map(|_| ()).map_err(refused))
                })
            },
        )?;
        Ok(())
    }

    /// The key table was changed, or not. From here on the pages, the checks before a send and the engine
    /// go by what it holds. A form that still has what was saved closes; a failure keeps it open.
    fn provider_key_edited(&mut self, edit: &KeyEdit, ended: Result<(), HostError>) -> Option<HostError> {
        if ended.is_ok() {
            self.outdate_engine();
        }
        self.publish_account();
        self.hand_over_keys();
        if let Some(state) = self.windows.get_mut(&edit.window) {
            let saved =
                |form: &CustomProviderForm| edit.save.is_some_and(|seq| form.is_saving(Some(&edit.provider), seq));
            state.custom_provider_form = match state.custom_provider_form.take() {
                Some(form) if saved(&form) => ended.is_err().then_some(CustomProviderForm {
                    saving: None,
                    problem: Some(FormProblem::NotSaved),
                    ..form
                }),
                open => open,
            };
        }
        if ended.is_ok() && edit.save.is_some() {
            self.register_own_models(edit.window);
        }
        ended.err()
    }

    /// Hands an engine that runs the credentials as they are now. Nobody waits for its word: whatever it
    /// says, the first request that finds it without work gets an engine that was started with them.
    fn hand_over_keys(&mut self) {
        if self.interactive_engine().is_none() {
            return;
        }
        let Some(engine) = self.server.engine.clone() else { return };
        let handed = self.submit_lane_work(None, LaneName::Engine, move || {
            engine.push_credentials(EnginePurpose::Interactive, Duration::ZERO);
            Box::new(|_, _, _| None)
        });
        handed.ok();
    }

    /// Keeps each custom endpoint's key flag in step with the BYOK key table.
    pub(super) fn sync_custom_credentials(&mut self) {
        let keyed = self.keyed_providers();
        let Some(list) = self.models.service.snapshot().custom_providers.clone() else { return };
        for entry in list.entries() {
            let has_credential = keyed.contains(&entry.provider_id);
            if entry.has_credential != has_credential {
                let edit = CustomProviderEdit::SetCredential { provider_id: entry.provider_id.clone(), has_credential };
                // The endpoint exists, so changing its key flag cannot fail.
                self.models.service.apply(ModelsCommand::EditCustomProviders(edit)).ok();
            }
        }
    }

    /// The endpoint list the next change starts from: the one queued for saving, else the models
    /// domain's. A list that could not be read is never replaced.
    fn latest_custom_list(&self) -> Result<CustomProvidersV1, HostError> {
        match (&self.models.custom.pending, self.models.custom.list) {
            (Some(pending), _) => Ok(pending.clone()),
            (None, CustomListState::NotRead | CustomListState::StoredUnread | CustomListState::Unreadable) => {
                Err(HostError::CustomProvidersUnreadable)
            }
            (None, CustomListState::Loaded) => {
                Ok(self.models.service.snapshot().custom_providers.clone().unwrap_or_default())
            }
            // The first endpoint creates the document.
            (None, CustomListState::NotStored) => Ok(CustomProvidersV1::default()),
        }
    }

    /// The write of `next` as the endpoint document. It belongs on the host lane.
    fn custom_write(&self, next: &CustomProvidersV1) -> impl FnOnce() -> WrittenCustomList + Send + use<> {
        let (store, document, next) =
            (self.models.custom.store.clone(), models_binding::document_of(next), next.clone());
        move || store.write_document(&document).map(|()| next)
    }

    /// `next` is on its way to the disk as save `seq`: the next change builds on it.
    fn custom_queued(&mut self, seq: u64, next: CustomProvidersV1) {
        self.models.custom.pending = Some(next);
        self.models.custom.error = None;
        self.models.custom.seq = seq;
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
        let (seq, write) = (self.models.custom.seq + 1, self.custom_write(&next));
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
        let (seq, write) = (self.models.custom.seq + 1, self.custom_write(&next));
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
            state.custom_provider_form = form.filter(|form| ended.is_err() || !form.is_saving(None, save.seq));
            if let (Err(_), Some(form)) = (&ended, state.custom_provider_form.as_mut()) {
                if form.is_saving(None, save.seq) {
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
        turns || self.kernel.lanes.prompt.pending() > 0 || !self.conversation.starting.is_empty()
    }

    /// Stops the engine when it still has the models as they were before the user changed the custom
    /// endpoints or the platform its offer, so that the request at hand starts one that has them as they
    /// are. An engine at work goes on; the first request after its work replaces it.
    fn retire_outdated_engine(&self) {
        let (Some(engine), Some(outdated)) = (&self.server.engine, self.models.service.outdated_engine()) else {
            return;
        };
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
            self.models.service.snapshot().custom_providers.as_ref().is_some_and(|list| list.contains(&provider_id));
        let pending = self.models.custom.pending.as_ref().filter(|pending| pending.contains(&provider_id));
        let edit = CustomProviderEdit::SetEnabled { provider_id, enabled };
        if let Some(pending) = pending {
            // An endpoint queued for saving takes its switch along when it is saved.
            self.models.custom.pending = Some(pending.apply(edit.clone()).map_err(refused)?);
            if !in_models {
                return Ok(());
            }
        }
        self.models.service.apply(ModelsCommand::EditCustomProviders(edit))?;
        Ok(())
    }

    /// A custom endpoint save finished: what is on disk is the models domain's list. An unconfirmed
    /// write is read back, so the list is never ahead of or behind the file. Returns why the save is
    /// not known to have worked.
    pub(super) fn custom_saved(&mut self, seq: u64, written: WrittenCustomList) -> Result<(), HostError> {
        // The switches the user set last: the list still queued, else the models domain's.
        let switches =
            self.models.custom.pending.clone().or_else(|| self.models.service.snapshot().custom_providers.clone());
        if seq == self.models.custom.seq {
            self.models.custom.pending = None;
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
        self.models.custom.pending = None;
        self.models.custom.error = Some(failure.clone());
        Err(failure)
    }

    /// Makes `list`, which is on disk, the models domain's. The keys of the endpoints it no longer has
    /// go, and an engine that read the list before is out of date.
    fn take_custom_list(&mut self, list: CustomProvidersV1) {
        let before = self.models.service.snapshot().custom_providers.clone().unwrap_or_default();
        // What the start reads changes nothing: an engine that runs already read the same document.
        let known =
            std::mem::replace(&mut self.models.custom.list, CustomListState::Loaded) != CustomListState::NotRead;
        if known {
            self.forget_removed_keys(&before, &list);
            if models_binding::document_of(&before) != models_binding::document_of(&list) {
                self.outdate_engine();
            }
        }
        // A validated list always replaces the one before.
        self.models.service.apply(ModelsCommand::CustomProvidersChanged(list)).ok();
    }

    /// The models on disk are others than those an engine that runs now has read.
    fn outdate_engine(&mut self) {
        let engine = self.interactive_engine().map(|(_, generation)| generation);
        self.models.service.models_saved_after(engine);
    }

    /// Reads what is stored about models here: the custom endpoint document, the platform catalog and
    /// what else an earlier run left, with the keys there are.
    pub(super) fn load_custom_providers(&mut self) {
        self.read_custom_providers();
        let stored = codepuppy_storage::read_raw(&self.platform_catalog_path());
        self.take_stored_catalog(stored);
        self.sync_provider_keys();
        if let Some(engine) = self.server.engine.clone() {
            self.models.service.apply(ModelsCommand::StoredModelsArrived(engine.stored_models())).ok();
        }
    }

    /// Reads on the host lane what an earlier run left of the models, now that it is known which providers
    /// have a key. The pages show them from then on and say what each lacks; no engine is started for it.
    pub(super) fn restore_stored_models(&mut self) {
        let (engine, left) = (self.server.engine.clone(), self.models.app_state.clone());
        let job = HostJob::Work { lane: LaneName::Host, on_abort: None };
        let queued = self.queue_job(None, job, move || {
            let stored = engine.map(|engine| engine.stored_models());
            let last_used = left.read().ok().and_then(|document| document.state().window.selected_model);
            HostOutcome::Apply(Box::new(move |core, _, _| {
                // It fills in only what this run does not know yet.
                if let Some(stored) = stored {
                    core.models.service.apply(ModelsCommand::StoredModelsArrived(stored)).ok();
                }
                if let Some(model) = last_used {
                    core.models.service.apply(ModelsCommand::LastUsed(model)).ok();
                }
                core.kernel.generation += 1;
                None
            }))
        });
        // An engine tells what a full lane does not read.
        queued.ok();
    }

    /// Reads the custom endpoint document into the models domain. A missing document leaves the
    /// engine's registrations in charge; a document that cannot be read or admitted is reported and
    /// left as it is (see [`CustomListState`]).
    fn read_custom_providers(&mut self) {
        self.kernel.diagnostics.frame().note_blocking();
        self.take_custom_document(self.models.custom.store.read_document());
    }

    /// Where the platform catalog is kept between runs, as the platform sent it. What an engine reads
    /// of it is another file, which its activator writes as it starts.
    fn platform_catalog_path(&self) -> PathBuf {
        self.data_clear.wiper.root().join(codepuppy_storage::relative_path(LayoutKey::LiveModels))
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
        self.models.catalog = self.models.catalog.with_platform(&platform);
        // A decoded catalog only replaces facts; the domain refuses none.
        self.models.service.apply(ModelsCommand::PlatformCatalogArrived(platform)).ok();
    }

    /// Takes `bytes`, a platform catalog as `GET /v1/models` answers it, into use and keeps it for the
    /// next start, which reads it back the same way. Anything else is refused and changes nothing.
    pub(super) fn platform_catalog_arrived(&mut self, bytes: &[u8]) -> Result<(), HostError> {
        let platform = platform_catalog(bytes)?;
        let (path, bytes) = (self.platform_catalog_path(), bytes.to_vec());
        self.submit_lane_work(None, LaneName::Host, move || {
            let kept = matches!(codepuppy_storage::read_raw(&path), Ok(RawReadOutcome::Bytes(kept)) if kept == bytes);
            // A catalog that could not be kept is fetched again; the file before stays whole.
            let written = !kept
                && codepuppy_storage::write_durable(&path, &bytes, Confidentiality::Ordinary, &PlatformWriteHardening)
                    .is_ok();
            Box::new(move |core, _, _| {
                if written {
                    core.outdate_engine();
                }
                None
            })
        })?;
        self.take_platform_catalog(platform);
        self.kernel.generation += 1;
        Ok(())
    }

    /// Reads the kept platform catalog back on the host lane. One that is fetched meanwhile is newer.
    fn restore_platform_catalog(&mut self) {
        let (path, before) = (self.platform_catalog_path(), self.models.catalog.catalog.clone());
        let job = HostJob::Work { lane: LaneName::Host, on_abort: None };
        let queued = self.queue_job(None, job, move || {
            let stored = codepuppy_storage::read_raw(&path);
            HostOutcome::Apply(Box::new(move |core, _, _| {
                if core.models.catalog.catalog == before {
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
            self.models.service.apply(ModelsCommand::EngineFactsArrived(engine)).ok();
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
        matches!(self.models.service.snapshot().engine.facts, codepuppy_contracts::models::EngineModelFacts::NotReady)
    }

    fn take_custom_document(&mut self, stored: StoredCustomProviders) {
        let keyed = self.keyed_providers();
        self.models.custom.list = match stored {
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
        let mut props = models_binding::props(
            models,
            self.conversation.session.snapshot(),
            key.as_ref(),
            followup(settings),
            state.summary.picker_open,
            state.preedit.clone(),
            stopped_send(state, models),
        );
        // The picker searches with the window's query.
        let keyed = self.start.account_known().then_some(&self.models.catalog.local_keyed_byok_providers);
        props.picker = state.summary.picker_open.then(|| feature_models::PickerProps {
            byok_providers: keyed.map(|keyed| models_binding::byok_rows(keyed)).unwrap_or_default(),
            form: state.custom_provider_form.clone(),
            ..models_binding::picker_props(models, &state.picker_query)
        });
        props
    }
}

/// Why the last send of a window stopped before the engine. A blocked one says so only while the models
/// domain still blocks for it.
pub(super) fn stopped_send(state: &WindowState, models: &ModelsSnapshot) -> Option<SendNotice> {
    state.transient.filter(|notice| match notice {
        SendNotice::Blocked(reason) => models.send_block == Some(*reason),
        _ => true,
    })
}

impl DesktopHost {
    /// Re-reads the engine registration facts from the current source.
    pub fn refresh_models(&self) -> Result<ModelsSnapshot, ModelsError> {
        let mut core = self.core.borrow_mut();
        core.kernel.generation += 1;
        core.models.service.refresh().cloned()
    }

    /// Swaps the registration source (replay or file) and reads it.
    pub fn replace_registration(&self, source: Box<dyn RegistrationSource>) -> Result<ModelsSnapshot, ModelsError> {
        let mut core = self.core.borrow_mut();
        core.kernel.generation += 1;
        let source: Arc<dyn RegistrationSource> = Arc::from(source);
        core.models.registration = Arc::clone(&source);
        core.models.service.replace_source(Box::new(SharedRegistration(source))).cloned()
    }

    /// Takes `bytes`, a platform catalog as `GET /v1/models` answers it (`ModelCatalogV4`), into use and
    /// keeps it for the next start, which reads it back the same way. Anything else is refused by name
    /// and changes nothing. A model the catalog no longer has stays chosen in the chats it was
    /// picked for: they say why it cannot run.
    pub fn apply_platform_catalog_bytes(&self, bytes: &[u8]) -> Result<ModelsSnapshot, HostError> {
        let mut core = self.core.borrow_mut();
        core.platform_catalog_arrived(bytes)?;
        Ok(core.models.service.snapshot().clone())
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

    /// Applies a model picker action. The search text stays in the window and a pick in its chat; custom
    /// endpoints are the models domain's.
    pub fn picker_action(&self, window: WindowId, action: PickerAction) -> Result<(), HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let state = core.windows.get_mut(&window).ok_or(HostError::UnknownWindow)?;
        core.kernel.generation += 1;
        match action {
            PickerAction::SetSearchQuery(query) => state.picker_query = query,
            PickerAction::Select(model) => core.choose_model(window, model),
            PickerAction::SelectVariant(variant) => core.choose_variant(window, variant),
            PickerAction::ToggleCustomProvider { provider_id, enabled } => core.toggle_custom(provider_id, enabled)?,
            // The removal is saved on the background worker; the models list follows the saved file.
            PickerAction::RemoveCustomProvider(provider_id) => {
                core.submit_custom_edit(Some(window), CustomProviderEdit::Remove(provider_id))?;
            }
            PickerAction::AddCustomProvider => {
                // A form that is open for an endpoint already keeps what was typed.
                let open = state.custom_provider_form.take().filter(|form| form.built_in.is_none());
                state.custom_provider_form = Some(open.unwrap_or_default());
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
            PickerAction::EditByokKey(provider) => {
                let open = state.custom_provider_form.take();
                let open = open.filter(|form| form.built_in.as_ref() == Some(&provider));
                state.custom_provider_form = Some(open.unwrap_or_else(|| CustomProviderForm::for_key_of(provider)));
            }
            PickerAction::SaveByokKey => core.save_provider_key(window)?,
            PickerAction::RemoveByokKey(provider) => core.remove_provider_key(window, provider)?,
        }
        Ok(())
    }

    /// Adds, replaces, removes or switches a custom endpoint and waits until the endpoint document
    /// is saved: the models domain only takes a list that is on disk. A refused edit writes nothing.
    pub fn edit_custom_providers(&self, edit: CustomProviderEdit) -> Result<ModelsSnapshot, HostError> {
        let mut core = self.core.borrow_mut();
        core.kernel.generation += 1;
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
                if let Some(error) = core.models.custom.error.clone() {
                    return Err(error);
                }
            }
        }
        Ok(core.models.service.snapshot().clone())
    }

    /// Why the last custom endpoint save failed, if it did.
    pub fn custom_providers_error(&self) -> Option<HostError> {
        self.core.borrow().models.custom.error.clone()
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
        core.kernel.generation += 1;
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
                return Ok(models_binding::append_draft(&mut core.conversation.session, &key, &typed)?);
            }
            ModelsAction::DeleteBackward => {
                return Ok(models_binding::delete_backward(&mut core.conversation.session, &key)?);
            }
            ModelsAction::Reconcile => return core.submit_reconcile(window, key),
            ModelsAction::Send => followup(&settings),
            ModelsAction::SendWith(delivery) => delivery,
        };
        core.submit_prompt(window, key, directory, delivery)
    }

    /// What the start found in the custom endpoint document.
    pub fn custom_list(&self) -> CustomListState {
        self.core.borrow().models.custom.list
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::path::Path;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use codepuppy_account::{CredentialSealer, SealError};
    use codepuppy_automation::{EngineRefusal, StageRequest, StagedProbe};
    use codepuppy_contracts::entities::{ServerOwner, StagedPromptRef};
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_contracts::models::{EngineModelFacts, EngineModelRef, ModelId, ModelSource, SelectedInvalidReason};
    use codepuppy_contracts::primitives::AmbiguousCause;
    use codepuppy_contracts::session::PromptAdmission;
    use codepuppy_models::EngineModelsSnapshot;
    use codepuppy_models::resolve::ModelCatalog;
    use codepuppy_platform::{InMemoryMasterKeyStore, SystemBrowserOpener, SystemHttpClient};
    use codepuppy_session::{PromptReconcilePort, PromptTransportPort, ReconcileOutcome};
    use codepuppy_ui::host::{Env, Ime, Key, KeyEvent, Mods, Runtime};
    use codepuppy_workspace::{ClearLevel, ClearSubsystem};
    use serde_json::Value;

    use super::*;
    use crate::composition::account_link::AccountLink;
    use crate::composition::engine::{
        EngineActivatorPort, EngineInstanceId, EngineLivePort, EngineRuntimePorts, EngineSite, EngineStart,
        LazyRegistration,
    };
    use crate::composition::production::HostSeams;
    use crate::composition::profiles::{CompositionProfile, compose_for_profile};
    use crate::composition::{HostConfig, HostEnvironment, StartOrder, compose, compose_with_sealer};
    use crate::runtime::resource_registry::DataRootKey;
    use crate::runtime::{StartFailure, StopReport};
    use crate::shell::WindowShell;

    const EPOCH: AccountEpoch = AccountEpoch::new(1);
    const GENERATION: EngineGeneration = EngineGeneration::new(1);
    const API_KEY: &str = "sk-very-secret-4711";
    const PLATFORM: &str = "codepuppy";
    /// The engine's id of the direct provider `deepseek`.
    const BYOK: &str = "deepseek-byok";

    // ── outside the host ─────────────────────────────────────────────────────────────────────

    /// A data root of its own for each test, gone with it.
    struct Root(PathBuf);

    impl Root {
        fn new() -> Root {
            // Unique across runs: seeded with the time and a random nonce.
            let name = HostEnvironment::system(|_| None).ids.mint_request_id().unwrap();
            Root(std::env::temp_dir().join(format!("cp-models-{}", name.as_str())))
        }

        fn layout(&self) -> DataRootLayout {
            DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(self.0.clone()).unwrap() }
        }

        fn document_path(&self) -> PathBuf {
            self.0.join(codepuppy_storage::relative_path(LayoutKey::CustomProviders))
        }

        fn catalog_path(&self) -> PathBuf {
            self.0.join(codepuppy_storage::relative_path(LayoutKey::LiveModels))
        }

        /// The endpoints on disk, or nothing when there is no document.
        fn stored(&self) -> Vec<Value> {
            read(&self.document_path()).map_or_else(Vec::new, |bytes| providers(&bytes))
        }

        /// Takes everything out of the data root.
        fn clear(&self) {
            let composition = compose(&self.layout(), &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
            let now = HostEnvironment::system(|_| None).clock.monotonic();
            let mut clear = DataClearCoordinator::default();
            let generation = clear.begin(ClearLevel::Data, now, 5_000).unwrap();
            for subsystem in ClearSubsystem::ALL {
                clear.report_drained(generation, subsystem, now).unwrap();
            }
            composition.wiper.wipe(&clear.authorize_wipe(generation).unwrap()).unwrap();
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            self.clear();
        }
    }

    fn read(path: &Path) -> Option<Vec<u8>> {
        match codepuppy_storage::read_raw(path).unwrap() {
            RawReadOutcome::Bytes(bytes) => Some(bytes),
            RawReadOutcome::Missing => None,
        }
    }

    fn write(path: &Path, bytes: &[u8]) {
        codepuppy_storage::write_durable(path, bytes, Confidentiality::Ordinary, &PlatformWriteHardening).unwrap();
    }

    fn providers(document: &[u8]) -> Vec<Value> {
        serde_json::from_slice::<Value>(document).unwrap()["providers"].as_array().unwrap().clone()
    }

    /// Stands in for the operating system's key store. Not encryption.
    struct Reversible;

    impl CredentialSealer for Reversible {
        fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, SealError> {
            Ok(plaintext.iter().map(|byte| byte ^ 0x5a).collect())
        }

        fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, SealError> {
            self.seal(sealed)
        }
    }

    /// An engine that registers what the endpoint document says when it starts, as the real one does,
    /// and the platform's models it is told. It admits every prompt and never ends a turn.
    struct Engine {
        document: PathBuf,
        platform: Vec<EngineModelRef>,
        /// The account of the host that runs now: a start registers a model of each provider with a key.
        account: Mutex<Arc<AccountLink>>,
        starts: AtomicUsize,
        stops: AtomicUsize,
        sent: Mutex<Vec<String>>,
        /// Which providers had a key each time a running engine was handed the credentials.
        handed: Mutex<Vec<Vec<String>>>,
    }

    impl Engine {
        fn over(root: &Root, platform: &[&str]) -> Arc<Engine> {
            Arc::new(Engine {
                document: root.document_path(),
                platform: platform.iter().map(|model| reference(PLATFORM, model)).collect(),
                account: Mutex::default(),
                starts: AtomicUsize::new(0),
                stops: AtomicUsize::new(0),
                sent: Mutex::default(),
                handed: Mutex::default(),
            })
        }

        /// The providers the account of the host that runs now has a key of.
        fn keyed(&self) -> Vec<String> {
            let configured = self.account.lock().unwrap().byok_status().configured;
            configured.iter().map(|provider| provider.as_str().to_owned()).collect()
        }

        fn starts(&self) -> usize {
            self.starts.load(Ordering::SeqCst)
        }
    }

    impl EngineActivatorPort for Handle {
        fn engine_owner(&self) -> ServerOwner {
            ServerOwner::Managed
        }

        fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
            let instance = EngineInstanceId(self.0.starts.fetch_add(1, Ordering::SeqCst) as u64 + 1);
            let mut models = self.0.platform.clone();
            for entry in read(&self.0.document).map_or_else(Vec::new, |bytes| providers(&bytes)) {
                let provider = entry["id"].as_str().unwrap();
                let ids = entry["models"].as_array().unwrap().iter().map(|model| model.as_str().unwrap());
                models.extend(ids.map(|model| reference(provider, model)));
            }
            let direct = self.0.keyed().into_iter().filter(|id| codepuppy_models::byok_adapter(id).is_some());
            models.extend(direct.map(|id| reference(&format!("{id}-byok"), &format!("{id}-chat"))));
            let facts = EngineModelFacts::Ready(models);
            let ports = Arc::new(Handle(Arc::clone(&self.0)));
            Ok(EngineRuntimePorts {
                instance,
                generation: start.generation,
                prompts: ports.clone(),
                control: ports.clone(),
                approvals: ports.clone(),
                registration: Arc::new(Registered(EngineModelsSnapshot { generation: start.generation, facts })),
                automation: ports.clone(),
                live: ports,
            })
        }

        fn deactivate_engine(&self, _: EngineInstanceId, _: u32) -> StopReport {
            self.0.stops.fetch_add(1, Ordering::SeqCst);
            StopReport::Released
        }

        fn disconnect_engine(&self, _: EngineInstanceId) {}
    }

    struct Handle(Arc<Engine>);

    struct Registered(EngineModelsSnapshot);

    impl RegistrationSource for Registered {
        fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
            Ok(self.0.clone())
        }
    }

    impl PromptTransportPort for Handle {
        fn submit(&self, submission: &codepuppy_contracts::session::PromptSubmissionSnapshot) -> PromptAdmission {
            let model = submission.model.as_ref().map(|model| model.provider_id.as_str().to_owned());
            self.0.sent.lock().unwrap().push(model.unwrap_or_default());
            PromptAdmission::Admitted
        }
    }

    impl PromptReconcilePort for Handle {
        fn probe_admitted(&self, _: &SessionId, _: &MessageId) -> ReconcileOutcome {
            ReconcileOutcome::StillUnknown
        }
    }

    impl EngineControlPort for Handle {
        fn control(&self, _: &EngineControl) -> Result<(), ControlFailure> {
            Err(ControlFailure::EngineOffline)
        }
    }

    impl ApprovalReplyPort for Handle {
        fn reply_once(
            &self,
            _: &ApprovalRequestId,
            _: &EpochFence,
        ) -> Result<(), MutationFailure<codepuppy_permissions::DomainError>> {
            Err(unanswered())
        }

        fn reply_reject(
            &self,
            _: &ApprovalRequestId,
            _: &EpochFence,
        ) -> Result<(), MutationFailure<codepuppy_permissions::DomainError>> {
            Err(unanswered())
        }
    }

    fn unanswered<E>() -> MutationFailure<E> {
        MutationFailure::Ambiguous { correlation_id: String::new(), cause: AmbiguousCause::Transport }
    }

    impl codepuppy_automation::AutomationEnginePort for Handle {
        fn stage(&self, _: &StageRequest) -> Result<(), MutationFailure<EngineRefusal>> {
            Err(unanswered())
        }

        fn steer(&self, _: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
            Err(unanswered())
        }

        fn cancel(&self, _: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
            Err(unanswered())
        }

        fn probe(&self, _: &StagedPromptRef) -> StagedProbe {
            StagedProbe::Unreachable { cause: AmbiguousCause::Transport }
        }
    }

    impl EngineLivePort for Handle {
        fn next_notification(&self) -> Option<codepuppy_engine::EngineLiveNotification> {
            None
        }

        fn history(
            &self,
            _: &SessionId,
        ) -> Result<codepuppy_session::HistorySnapshot, codepuppy_engine::EngineReadError> {
            Err(codepuppy_engine::EngineReadError::SessionNotFound)
        }

        fn pending_approvals(
            &self,
            _: &SessionId,
        ) -> Result<Vec<codepuppy_engine::EngineApproval>, codepuppy_engine::EngineReadError> {
            Ok(Vec::new())
        }

        fn push_credentials(&self, _: std::time::Duration) -> codepuppy_engine::managed::RevisionDelivery {
            self.0.handed.lock().unwrap().push(self.0.keyed());
            codepuppy_engine::managed::RevisionDelivery::Applied
        }
    }

    // ── the host and its window ──────────────────────────────────────────────────────────────

    fn reference(provider: &str, model: &str) -> EngineModelRef {
        EngineModelRef { provider_id: ProviderId::new(provider).unwrap(), model_id: ModelId::new(model).unwrap() }
    }

    fn model_key(source: ModelSource, provider: &str, model: &str) -> ModelKey {
        let EngineModelRef { provider_id, model_id } = reference(provider, model);
        ModelKey { source, provider_id, model_id }
    }

    fn account(logged_in: bool, account_usable: bool, verified: bool) -> AccountFacts {
        AccountFacts { epoch: EPOCH, logged_in, account_usable, verified }
    }

    fn config(root: &Root, account: AccountFacts, catalog: CatalogFacts) -> HostConfig {
        let workspace = CanonicalDirectory::new(root.0.to_str().unwrap()).unwrap();
        HostConfig { workspace: Some(workspace), account, catalog, locale: Locale::ZhCn }
    }

    /// A host whose engine starts on demand, over what `root` holds.
    fn start(root: &Root, engine: &Arc<Engine>, account: AccountFacts, start: StartOrder) -> DesktopHost {
        let sealed = Arc::new(Reversible);
        let composition =
            compose_with_sealer(&root.layout(), &EngineStorageRoots::IsolatedUnderDataRoot, sealed).unwrap();
        composition.desktop_host(config(root, account, CatalogFacts::default()), environment(root, engine, start))
    }

    fn environment(root: &Root, engine: &Arc<Engine>, start: StartOrder) -> HostEnvironment {
        let environment = HostEnvironment::system(|_| None);
        let site = EngineSite {
            channel: BuildChannel::Dev,
            data_root: DataRootKey::of_path(&root.0),
            account_epoch: EPOCH,
            generation: GENERATION,
        };
        let (clock, ids) = (Arc::clone(&environment.clock), Arc::clone(&environment.ids));
        let activator = Arc::new(Handle(Arc::clone(engine)));
        let link = Arc::new(AccountLink::default());
        *engine.account.lock().unwrap() = Arc::clone(&link);
        let layout = codepuppy_storage::resolve_data_layout(&root.layout()).unwrap();
        let engine = LazyEngine::new(activator, site, clock, ids, Arc::clone(&environment.diagnostics));
        let engine = Arc::new(engine.with_models_at_rest(Arc::clone(&link), layout));
        let unread = EngineModelsSnapshot { generation: GENERATION, facts: EngineModelFacts::NotReady };
        HostEnvironment {
            registration: Some(Box::new(LazyRegistration::new(Arc::clone(&engine), Box::new(Registered(unread))))),
            prompts: Some(engine.clone()),
            engine: Some(engine),
            account_link: Some(link),
            start,
            ..environment
        }
    }

    /// A window of `host` that shows the models page.
    struct Page {
        host: DesktopHost,
        window: WindowId,
        rt: Runtime<WindowShell>,
        /// Everything any frame said, to look for what must never be drawn.
        said: String,
    }

    impl Page {
        fn open(host: &DesktopHost) -> Page {
            let shell = host.open_window(Surface::Models);
            let window = shell.window();
            let mut rt = shell.headless((960.0, 4000.0), Env::new(false, 2.0));
            rt.frame(0.0);
            let mut page = Page { host: host.clone(), window, rt, said: String::new() };
            page.settle();
            page
        }

        /// Everything queued lands and the window draws it, as its poll does.
        fn settle(&mut self) {
            for _ in 0..3 {
                self.host.schedule_l2_restore();
                self.host.flush_background();
                self.host.poll_background();
            }
            self.draw();
        }

        fn draw(&mut self) {
            self.rt.invalidate();
            self.rt.frame(1.0 / 60.0);
            self.rt.settle_all();
            self.rt.frame(0.0);
            for info in self.rt.elements() {
                for said in [info.text, info.label, info.accessible_name].into_iter().flatten() {
                    self.said.push_str(&said);
                    self.said.push('\n');
                }
            }
            for (_, node) in self.rt.accessibility_tree().nodes {
                self.said.push_str(&format!("{node:?}\n"));
            }
        }

        fn shows(&self, key: &str) -> bool {
            self.rt.find(key).is_some()
        }

        /// Clicks what is drawn as `key` and draws the next frame.
        fn click(&mut self, key: &str) {
            let (x, y) = self.rt.find(key).unwrap_or_else(|| panic!("{key} is not drawn"));
            self.rt.pointer_down(x, y);
            self.rt.pointer_up(x, y);
            self.draw();
        }

        fn press(&mut self, key: &str) {
            self.click(key);
            self.settle();
        }

        /// Types `text` into `field` with the keyboard.
        fn type_into(&mut self, field: &str, text: &str) {
            self.click(field);
            self.rt.key(KeyEvent { key: Key::Text(text.to_owned()), mods: Mods::NONE });
            self.draw();
        }

        /// Writes `text` into `field` with an input method.
        fn compose_into(&mut self, field: &str, text: &str) {
            self.click(field);
            self.rt.ime(Ime::Preedit(String::from("zhong"), None, Vec::new()));
            self.rt.ime(Ime::Preedit(String::new(), None, Vec::new()));
            self.rt.ime(Ime::Commit(text.to_owned()));
            self.draw();
        }

        fn erase(&mut self, field: &str, count: usize) {
            self.click(field);
            for _ in 0..count {
                self.rt.key(KeyEvent { key: Key::Backspace, mods: Mods::NONE });
            }
            self.draw();
        }

        fn form(&self) -> Option<CustomProviderForm> {
            self.host.core.borrow().windows.get(&self.window).unwrap().custom_provider_form.clone()
        }

        /// Opens the form of the built-in provider listed at `row`, types `key` and saves it.
        fn save_key(&mut self, row: &str, key: &str) {
            self.press(&format!("{row}:edit"));
            self.type_into("models/custom-key", key);
            self.press("models/byok-save");
        }

        fn surface(&self) -> Surface {
            self.host.core.borrow().windows.get(&self.window).unwrap().summary.surface
        }

        fn models(&self) -> ModelsSnapshot {
            self.host.core.borrow().window_models(self.window)
        }

        fn draft(&self) -> String {
            let core = self.host.core.borrow();
            let key = core.draft_key(self.window).unwrap();
            models_binding::draft_text(core.conversation.session.snapshot(), &key).to_owned()
        }

        /// What a send of the typed draft would do now.
        fn check(&self) -> SendCheck {
            models_binding::check_send(&self.models(), &self.draft())
        }

        /// Whether each endpoint of the user is switched on, in their order.
        fn switches(&self) -> Vec<bool> {
            let list = self.models().custom_providers.unwrap_or_default();
            list.entries().iter().map(|entry| entry.enabled).collect()
        }

        /// Fills the open form of a new endpoint in.
        fn fill_in(&mut self) {
            self.type_into("models/custom-id", "my-lab");
            self.compose_into("models/custom-name", "我的实验室");
            self.type_into("models/custom-url", "https://lab.example.com/v1");
            self.type_into("models/custom-model", "lab-large");
            self.type_into("models/custom-key", API_KEY);
        }
    }

    fn keyed(host: &DesktopHost) -> Vec<String> {
        let keyed = host.core.borrow().keyed_providers();
        keyed.iter().map(|provider| provider.as_str().to_owned()).collect()
    }

    // ── own endpoints ────────────────────────────────────────────────────────────────────────

    #[test]
    fn t14_an_endpoint_is_added_chosen_and_edited_by_clicks_and_typing_and_survives_a_cold_start() {
        let root = Root::new();
        let engine = Engine::over(&root, &[]);
        let nobody = account(false, false, false);
        let lab = model_key(ModelSource::Custom, "my-lab", "lab-large");

        let host = start(&root, &engine, nobody.clone(), StartOrder::BeforeFirstFrame);
        let mut page = Page::open(&host);
        page.press("models/picker");
        page.press("models/custom-add");
        page.fill_in();
        // While the lane that writes is held up, the click is taken and the window goes on drawing.
        let (release, held) = std::sync::mpsc::channel::<()>();
        let hold = move || -> HostApply {
            held.recv().ok();
            Box::new(|_, _, _| None)
        };
        host.core.borrow_mut().submit_lane_work(Some(page.window), LaneName::Host, hold).unwrap();
        page.click("models/custom-save");
        assert!(page.form().unwrap().saving.is_some() && page.shows("models/custom-save"));
        assert!(root.stored().is_empty() && page.switches().is_empty(), "it is no endpoint before it is on disk");
        release.send(()).unwrap();
        page.settle();

        let stored = root.stored();
        assert_eq!(stored.len(), 1);
        assert_eq!((&stored[0]["id"], &stored[0]["name"]), (&"my-lab".into(), &"我的实验室".into()));
        assert_eq!((page.form(), keyed(&host)), (None, vec![String::from("my-lab")]));
        assert!(page.shows("models/custom-add") && page.shows("models/custom-enabled#0:edit"));

        // Its model is offered because an engine was started that has it.
        page.press("models/picker-option-custom");
        assert_eq!(page.models().selected, Some(lab.clone()));
        page.type_into(feature_models::DRAFT_KEY, "你好");
        assert_eq!(page.check(), SendCheck::Ready { model: Some(lab.engine_ref()), variant: None });
        let mut said = std::mem::take(&mut page.said);
        host.shutdown(std::time::Duration::from_secs(5));
        drop((page, host));

        // A new process over the same data root.
        let host = start(&root, &engine, nobody, StartOrder::AfterFirstFrame);
        let mut page = Page::open(&host);
        assert_eq!(keyed(&host), ["my-lab"]);
        page.press("models/picker");
        page.press("models/custom-enabled#0:edit");
        let form = page.form().unwrap();
        assert_eq!((form.id.as_str(), form.name.as_str(), form.model.as_str()), ("my-lab", "我的实验室", "lab-large"));
        assert_eq!(form.api_key.expose_secret(), "", "a stored key is never read back into the form");
        page.compose_into("models/custom-name", "二号");
        page.erase("models/custom-url", 1);
        page.type_into("models/custom-url", "2");
        page.press("models/custom-save");

        let stored = root.stored();
        assert_eq!(stored.len(), 1, "the edit replaced the endpoint");
        assert_eq!(stored[0]["name"], "我的实验室二号");
        assert!(stored[0].to_string().contains("https://lab.example.com/v2"), "{}", stored[0]);
        assert_eq!(keyed(&host), ["my-lab"], "a blank key keeps the stored one");
        page.press("models/picker-option-custom");
        page.type_into(feature_models::DRAFT_KEY, "你好");
        assert_eq!((page.models().selected, page.models().selected_invalid), (Some(lab.clone()), None));
        assert_eq!(page.check(), SendCheck::Ready { model: Some(lab.engine_ref()), variant: None });

        // The key was typed, saved and used, and no frame, no node and no document ever held it.
        said.push_str(&page.said);
        assert!(said.contains("我的实验室二号") && said.contains('•'), "the frames were looked at");
        assert!(!said.contains(API_KEY) && !said.contains("very-secret"));
        assert!(!root.stored().iter().any(|entry| entry.to_string().contains("secret")));
    }

    #[test]
    fn t14_an_endpoint_is_switched_and_removed_by_clicks_and_its_key_goes_with_it() {
        let root = Root::new();
        let engine = Engine::over(&root, &[]);
        let host = start(&root, &engine, account(false, false, false), StartOrder::BeforeFirstFrame);
        let mut page = Page::open(&host);
        page.press("models/picker");
        page.press("models/custom-add");
        page.fill_in();
        page.press("models/custom-save");

        page.press("models/custom-enabled#0:toggle");
        assert_eq!((page.switches(), keyed(&host).len()), (vec![false], 1));
        // Editing an endpoint that is off leaves it off.
        page.press("models/custom-disabled#0:edit");
        page.type_into("models/custom-model", ", lab-small");
        page.press("models/custom-save");
        assert_eq!(page.switches(), [false]);
        assert_eq!(root.stored()[0]["models"], serde_json::json!(["lab-large", "lab-small"]));
        page.press("models/custom-disabled#0:toggle");
        assert_eq!(page.switches(), [true]);

        page.press("models/custom-enabled#0:remove");
        assert_eq!((root.stored().len(), keyed(&host).len()), (0, 0));
        assert!(!page.shows("models/custom-enabled#0:edit"));
        drop((page, host));
        let host = start(&root, &engine, account(false, false, false), StartOrder::BeforeFirstFrame);
        assert!(keyed(&host).is_empty(), "the key is gone from the disk too");
    }

    #[test]
    fn t14_a_field_that_is_not_admitted_is_named_and_everything_typed_stays() {
        use CustomProviderField::{BaseUrl, Id, Model, Name};
        let root = Root::new();
        let engine = Engine::over(&root, &[]);
        let host = start(&root, &engine, account(false, false, false), StartOrder::BeforeFirstFrame);
        let mut page = Page::open(&host);
        page.press("models/picker");
        page.press("models/custom-add");
        // Each step fills in what the one before was refused for.
        let steps = [("", "", Id), ("models/custom-id", "my-lab", Name), ("models/custom-name", "Lab", BaseUrl)];
        for (field, text, refused) in steps {
            if !field.is_empty() {
                page.type_into(field, text);
            }
            page.press("models/custom-save");
            assert_eq!(page.form().unwrap().problem, Some(FormProblem::Refused(refused)));
            assert!(page.shows("models/custom-problem") && read(&root.document_path()).is_none());
        }
        page.type_into("models/custom-url", "https://lab.example.com/v1");
        page.press("models/custom-save");
        assert_eq!(page.form().unwrap().problem, Some(FormProblem::Refused(Model)));
        page.type_into("models/custom-model", "lab-large");
        assert!(!page.shows("models/custom-problem"), "typing takes the complaint back");
        page.press("models/custom-save");
        assert_eq!((page.form(), root.stored().len()), (None, 1), "without a key it is saved all the same");

        page.press("models/custom-add");
        page.type_into("models/custom-id", "other");
        page.press("models/custom-cancel");
        assert_eq!((page.form(), root.stored().len()), (None, 1));
    }

    #[test]
    fn t14_what_could_not_be_stored_stays_in_the_form_and_can_be_saved_again() {
        // The document cannot be written.
        let root = Root::new();
        let engine = Engine::over(&root, &[]);
        let host = start(&root, &engine, account(false, false, false), StartOrder::BeforeFirstFrame);
        let mut page = Page::open(&host);
        page.press("models/picker");
        page.press("models/custom-add");
        page.fill_in();
        // A directory is where the document belongs.
        write(&root.document_path().join("in-the-way"), b"");
        page.press("models/custom-save");
        let form = page.form().unwrap();
        assert_eq!((form.problem, form.editing.clone()), (Some(FormProblem::NotSaved), None));
        assert_eq!((form.id.as_str(), form.api_key.expose_secret().as_str()), ("my-lab", API_KEY));
        assert!(keyed(&host).is_empty(), "no key without its endpoint");
        root.clear();
        page.press("models/custom-save");
        assert_eq!((page.form(), root.stored().len(), keyed(&host).len()), (None, 1, 1));

        // The document can, the key cannot: this build has no key store.
        let root = Root::new();
        let engine = Engine::over(&root, &[]);
        let composition = compose(&root.layout(), &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let config = config(&root, account(false, false, false), CatalogFacts::default());
        let host = composition.desktop_host(config, environment(&root, &engine, StartOrder::BeforeFirstFrame));
        let mut page = Page::open(&host);
        page.press("models/picker");
        page.press("models/custom-add");
        page.fill_in();
        page.press("models/custom-save");
        let form = page.form().unwrap();
        assert_eq!((form.problem, root.stored().len()), (Some(FormProblem::NotSaved), 1));
        assert_eq!(form.editing, Some(ProviderId::new("my-lab").unwrap()), "the endpoint exists by now");
        assert_eq!(form.api_key.expose_secret(), API_KEY);
        assert!(host.job_error(page.window).is_some() && !page.said.contains(API_KEY));
    }

    #[test]
    fn t14_an_engine_that_works_is_replaced_only_after_its_work() {
        let root = Root::new();
        let engine = Engine::over(&root, &["glm-5.3"]);
        let host = start(&root, &engine, account(true, true, true), StartOrder::BeforeFirstFrame);
        host.apply_platform_catalog_bytes(&catalog_bytes(&["glm-5.3"])).unwrap();
        let mut page = Page::open(&host);
        page.press("models/picker");
        assert_eq!(engine.starts(), 1, "it was asked which models it has");
        page.press("models/picker-option-platform");
        page.type_into(feature_models::DRAFT_KEY, "你好");
        host.models_action(page.window, ModelsAction::Send).unwrap();
        page.settle();
        assert_eq!(*engine.sent.lock().unwrap(), [PLATFORM]);
        assert!(!host.core.borrow().server.engine.as_ref().unwrap().running_turns().is_empty());

        page.press("models/picker");
        page.press("models/custom-add");
        page.fill_in();
        page.press("models/custom-save");
        assert_eq!((page.form(), root.stored().len()), (None, 1), "the endpoint itself is saved");
        assert_eq!((engine.starts(), engine.stops.load(Ordering::SeqCst)), (1, 0), "the turn goes on");
        assert_eq!(
            page.models().choices.iter().filter(|choice| choice.key.source == ModelSource::Custom).count(),
            1,
            "it is listed meanwhile"
        );

        // The turn is over: the next request gets an engine that has the endpoint.
        let sessions = host.core.borrow().server.engine.as_ref().unwrap().running_turns();
        let running = host.core.borrow().server.engine.as_ref().unwrap().running_generation().unwrap();
        for session in sessions {
            host.core.borrow().server.engine.as_ref().unwrap().turn_ended_in(&session, running);
        }
        page.press("models/picker-option-custom");
        page.type_into(feature_models::DRAFT_KEY, "再来");
        host.models_action(page.window, ModelsAction::Send).unwrap();
        page.settle();
        assert_eq!((engine.starts(), engine.stops.load(Ordering::SeqCst)), (2, 1));
        assert_eq!(page.check(), SendCheck::Ready { model: Some(reference("my-lab", "lab-large")), variant: None });
    }

    // ── the keys of the built-in providers (EP-06) ───────────────────────────────────────────

    /// The providers the open picker lists as `list`.
    fn listed(page: &Page, list: &str) -> Vec<String> {
        match page.host.page(page.window).unwrap().find(list) {
            Some(Node::ActionList { entries, .. }) => entries.clone(),
            _ => Vec::new(),
        }
    }

    fn running_engine(host: &DesktopHost) -> Arc<LazyEngine> {
        host.core.borrow().server.engine.clone().unwrap()
    }

    #[test]
    fn ep06_a_built_in_key_is_typed_on_the_page_kept_off_the_frame_and_its_models_run_at_once() {
        let root = Root::new();
        let engine = Engine::over(&root, &[]);
        let nobody = account(false, false, true);
        let host = start(&root, &engine, nobody.clone(), StartOrder::AfterFirstFrame);
        let mut page = Page::open(&host);
        page.press("models/picker");
        assert_eq!(listed(&page, "models/byok-configured"), [""; 0]);
        assert_eq!(listed(&page, "models/byok-missing"), ["deepseek", "zhipuai", "minimax", "alibaba", "moonshot"]);
        assert!(!page.shows("models/picker-option-byok"));

        page.press("models/byok-missing#0:edit");
        page.press("models/byok-save");
        let refused = Some(FormProblem::Refused(CustomProviderField::ApiKey));
        assert_eq!(page.form().unwrap().problem, refused, "there is no key to save");
        page.type_into("models/custom-key", API_KEY);
        // While the lane that seals it is held up, the click is taken and the window goes on drawing.
        let (release, held) = std::sync::mpsc::channel::<()>();
        let hold = move || -> HostApply {
            held.recv().ok();
            Box::new(|_, _, _| None)
        };
        host.core.borrow_mut().submit_lane_work(Some(page.window), LaneName::Account, hold).unwrap();
        page.click("models/byok-save");
        assert!(page.form().unwrap().saving.is_some() && keyed(&host).is_empty());
        release.send(()).unwrap();
        page.settle();

        assert_eq!((page.form(), keyed(&host)), (None, vec![String::from("deepseek")]));
        assert_eq!(listed(&page, "models/byok-configured"), ["deepseek"]);
        assert_eq!(listed(&page, "models/byok-missing"), ["zhipuai", "minimax", "alibaba", "moonshot"]);
        page.press("models/picker-option-byok");
        page.type_into(feature_models::DRAFT_KEY, "你好");
        let own = model_key(ModelSource::Byok, BYOK, "deepseek-chat");
        assert_eq!(page.check(), SendCheck::Ready { model: Some(own.engine_ref()), variant: None });
        let mut said = std::mem::take(&mut page.said);
        host.shutdown(std::time::Duration::from_secs(5));
        drop((page, host));

        // A new process: the key is there, and only that it is there is shown.
        let host = start(&root, &engine, nobody, StartOrder::AfterFirstFrame);
        let mut page = Page::open(&host);
        page.press("models/picker");
        assert_eq!(listed(&page, "models/byok-configured"), ["deepseek"]);
        page.press("models/byok-configured#0:edit");
        assert_eq!(page.form().unwrap().api_key.expose_secret(), "", "a stored key is never read back into the form");
        page.press("models/byok-cancel");
        page.press("models/byok-configured#0:remove");
        assert_eq!((keyed(&host), listed(&page, "models/byok-configured")), (Vec::new(), Vec::new()));
        said.push_str(&page.said);
        assert!(said.contains('•') && !said.contains(API_KEY) && !said.contains("very-secret"));
    }

    #[test]
    fn ep06_a_running_engine_is_handed_every_change_of_a_key_and_replaced_after_its_work() {
        let root = Root::new();
        let engine = Engine::over(&root, &[]);
        let host = start(&root, &engine, account(false, false, true), StartOrder::BeforeFirstFrame);
        let mut page = Page::open(&host);
        page.press("models/picker");
        page.save_key("models/byok-missing#0", API_KEY);
        page.press("models/picker-option-byok");
        page.type_into(feature_models::DRAFT_KEY, "你好");
        host.models_action(page.window, ModelsAction::Send).unwrap();
        page.settle();
        assert_eq!(*engine.sent.lock().unwrap(), [BYOK]);
        let (starts, turns) = (engine.starts(), running_engine(&host).running_turns());
        assert_eq!(turns.len(), 1);
        engine.handed.lock().unwrap().clear();

        // Replaced, another one added and the first removed, each while the turn runs.
        page.press("models/picker");
        page.save_key("models/byok-configured#0", "sk-second-4712");
        page.save_key("models/byok-missing#0", "sk-other-4713");
        page.press("models/byok-configured#0:remove");
        let handed = engine.handed.lock().unwrap().clone();
        assert_eq!(handed, [vec!["deepseek"], vec!["deepseek", "zhipuai"], vec!["zhipuai"]]);
        assert_eq!((engine.starts(), engine.stops.load(Ordering::SeqCst)), (starts, starts - 1), "the turn goes on");

        // The engine still has the provider registered. Nothing is sent with a key that is gone.
        page.type_into(feature_models::DRAFT_KEY, "再来");
        let gone = SendBlockReason::Selected(SelectedInvalidReason::ProviderGone);
        assert_eq!(page.check(), SendCheck::Blocked(gone));
        let models = page.models();
        assert_eq!(models.missing_key, Some(ProviderId::new("deepseek").unwrap()));
        assert_eq!(models.selected, Some(model_key(ModelSource::Byok, BYOK, "deepseek-chat")), "the pick stays");

        // Its work is over: the next request gets an engine that was started with the keys there are.
        for session in turns {
            let running = running_engine(&host).running_generation().unwrap();
            running_engine(&host).turn_ended_in(&session, running);
        }
        page.save_key("models/byok-missing#0", API_KEY);
        assert_eq!(engine.starts(), starts + 1);
        assert_eq!(page.check(), SendCheck::Ready { model: Some(reference(BYOK, "deepseek-chat")), variant: None });
    }

    #[test]
    fn ep06_a_key_that_could_not_be_sealed_stays_in_the_form_and_blocks_as_before() {
        // This build has no key store.
        let root = Root::new();
        let engine = Engine::over(&root, &[]);
        let composition = compose(&root.layout(), &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let config = config(&root, account(false, false, true), CatalogFacts::default());
        let host = composition.desktop_host(config, environment(&root, &engine, StartOrder::BeforeFirstFrame));
        let mut page = Page::open(&host);
        page.press("models/picker");
        page.save_key("models/byok-missing#0", API_KEY);
        let form = page.form().unwrap();
        assert_eq!((form.problem, form.saving), (Some(FormProblem::NotSaved), None));
        assert_eq!(form.api_key.expose_secret(), API_KEY, "it can be saved again");
        assert!(host.job_error(page.window).is_some() && page.shows("models/custom-problem"));
        assert!(keyed(&host).is_empty() && listed(&page, "models/byok-configured").is_empty());
        assert!(!page.said.contains(API_KEY));
        assert_eq!(engine.stops.load(Ordering::SeqCst), 0, "nothing changed for the engine that runs");
    }

    #[test]
    fn the_open_form_gives_way_to_the_other_kind_and_a_late_save_closes_only_its_own() {
        let root = Root::new();
        let engine = Engine::over(&root, &[]);
        let host = start(&root, &engine, account(false, false, true), StartOrder::BeforeFirstFrame);
        let mut page = Page::open(&host);
        page.press("models/picker");
        page.press("models/byok-missing#1:edit");
        page.type_into("models/custom-key", API_KEY);
        page.press("models/custom-add");
        assert_eq!(page.form(), Some(CustomProviderForm::default()), "a key is not carried over to an endpoint");

        // The key is on its way while the user opens the form of an endpoint and starts to type.
        page.press("models/byok-missing#1:edit");
        page.type_into("models/custom-key", API_KEY);
        page.click("models/byok-save");
        host.picker_action(page.window, PickerAction::AddCustomProvider).unwrap();
        page.draw();
        page.type_into("models/custom-id", "my-lab");
        page.settle();
        assert_eq!(keyed(&host), ["zhipuai"]);
        assert_eq!(page.form().map(|form| form.id), Some(String::from("my-lab")));
    }

    // ── a start without an engine (RT-01, AC-07) ─────────────────────────────────────────────

    /// What alpha-platform's own serializer writes for the direct providers.
    fn direct_catalog() -> Vec<u8> {
        const PRODUCER: &str = include_str!(
            "../../../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v2/fixtures/producer/byok-catalog.json"
        );
        serde_json::from_str::<Value>(PRODUCER).unwrap()["value"].take().to_string().into_bytes()
    }

    #[test]
    fn rt01_a_cold_start_shows_the_stored_models_and_what_each_lacks_and_starts_no_engine() {
        let root = Root::new();
        let known = account(true, true, true);
        // The run before had the catalogs and saved a key.
        let earlier = Engine::over(&root, &[]);
        let host = start(&root, &earlier, known.clone(), StartOrder::BeforeFirstFrame);
        let mut page = Page::open(&host);
        page.press("models/picker");
        page.save_key("models/byok-missing#0", API_KEY);
        host.shutdown(std::time::Duration::from_secs(5));
        drop((page, host));
        write(&root.catalog_path(), &catalog_bytes(&["glm-5.3"]));
        write(&root.0.join(codepuppy_storage::relative_path(LayoutKey::ByokCatalog)), &direct_catalog());

        for order in [StartOrder::BeforeFirstFrame, StartOrder::AfterFirstFrame] {
            let engine = Engine::over(&root, &[]);
            let host = start(&root, &engine, known.clone(), order);
            let mut page = Page::open(&host);
            host.account_facts_arrived(known.clone()).unwrap();
            // Drawn without the press that asks an engine which models it has.
            host.core.borrow_mut().windows.get_mut(&page.window).unwrap().summary.picker_open = true;
            page.settle();
            assert!(page.shows("models/picker-option-platform") && !page.shows("models/picker-loading"), "{order:?}");
            let own = model_key(ModelSource::Byok, BYOK, "deepseek-v4-pro");
            assert_eq!(row(&page, &own), Some(None), "{order:?}");
            assert_eq!(listed(&page, "models/byok-configured"), ["deepseek"], "{order:?}");

            page.type_into(feature_models::DRAFT_KEY, "你好");
            let (keyless, waits) = (
                model_key(ModelSource::Byok, "zhipuai-byok", "glm-5.3"),
                SendBlockReason::Preflight(PreflightBlockReason::NotReady),
            );
            host.models_action(page.window, ModelsAction::Select(own.clone())).unwrap();
            assert_eq!((page.check(), page.models().selected), (SendCheck::Blocked(waits), Some(own)), "{order:?}");
            host.models_action(page.window, ModelsAction::Select(keyless.clone())).unwrap();
            page.settle();
            let models = page.models();
            assert_eq!(models.missing_key, Some(ProviderId::new("zhipuai").unwrap()), "{order:?}");
            let gone = SendBlockReason::Selected(SelectedInvalidReason::ProviderGone);
            assert_eq!((page.check(), models.selected), (SendCheck::Blocked(gone), Some(keyless)), "{order:?}");
            assert!(page.shows("models/selected-invalid"), "{order:?}");
            assert_eq!(engine.starts(), 0, "{order:?}");
        }
    }

    #[test]
    fn rt01_the_composed_application_shows_the_stored_models_of_a_saved_key_and_starts_no_engine() {
        let root = Root::new();
        let engine = Engine::over(&root, &[]);
        let keys: Arc<InMemoryMasterKeyStore> = Arc::default();
        // Wired as the binary is, but for the operating system's key store and the network.
        let run = || {
            let system = HostEnvironment::system(|_| None);
            let seams = HostSeams {
                clock: system.clock,
                ids: system.ids,
                secrets: system.secrets,
                key_store: keys.clone(),
                http: Arc::new(SystemHttpClient::default()),
                browser: Arc::new(SystemBrowserOpener::default()),
                engine: Some(Arc::new(Handle(Arc::clone(&engine)))),
                egress_listener: None,
                process_endpoints: system.process_endpoints,
            };
            let roots = EngineStorageRoots::IsolatedUnderDataRoot;
            codepuppy_platform::prepare_channel_root(&root.layout()).unwrap();
            let claim = codepuppy_platform::claim_instance(&root.0, &Default::default(), Duration::ZERO).unwrap();
            let codepuppy_platform::InstanceClaim::First(instance) = claim else { panic!("another host runs") };
            let mut composed =
                compose_for_profile(CompositionProfile::Production, &root.layout(), &roots, seams, instance).unwrap();
            composed.environment.catalog_feed = None;
            composed.environment.cloud_transport = None;
            composed.desktop_host(config(&root, account(false, false, true), CatalogFacts::default()))
        };
        let host = run();
        let mut page = Page::open(&host);
        host.core.borrow_mut().windows.get_mut(&page.window).unwrap().summary.picker_open = true;
        page.settle();
        page.save_key("models/byok-missing#0", API_KEY);
        assert_eq!(listed(&page, "models/byok-configured"), ["deepseek"]);
        host.shutdown(std::time::Duration::from_secs(5));
        drop((page, host));
        write(&root.0.join(codepuppy_storage::relative_path(LayoutKey::ByokCatalog)), &direct_catalog());

        let earlier = engine.starts();
        let host = run();
        let mut page = Page::open(&host);
        host.core.borrow_mut().windows.get_mut(&page.window).unwrap().summary.picker_open = true;
        page.settle();
        assert_eq!(listed(&page, "models/byok-configured"), ["deepseek"]);
        assert_eq!(row(&page, &model_key(ModelSource::Byok, BYOK, "deepseek-v4-pro")), Some(None));
        assert_eq!(engine.starts(), earlier, "nobody asked an engine for it");
    }

    /// The model used last is history: the next run offers it first and chooses it for nobody.
    #[test]
    fn ac07_the_model_a_window_was_left_on_is_there_after_a_restart_before_any_engine_runs() {
        let root = Root::new();
        let nobody = account(false, false, true);
        let engine = Engine::over(&root, &[]);
        let host = start(&root, &engine, nobody.clone(), StartOrder::AfterFirstFrame);
        let page = Page::open(&host);
        let service = host.account_service().unwrap();
        let api_key = Redacted::new(String::from(API_KEY));
        service
            .apply(codepuppy_account::Command::SetByokKey { provider: ProviderId::new("deepseek").unwrap(), api_key })
            .unwrap();
        host.account_changed();
        let own = model_key(ModelSource::Byok, BYOK, "deepseek-v4-pro");
        host.models_action(page.window, ModelsAction::Select(own.clone())).unwrap();
        host.shutdown(std::time::Duration::from_secs(5));
        drop((page, host));

        write(&root.0.join(codepuppy_storage::relative_path(LayoutKey::ByokCatalog)), &direct_catalog());
        let starts = engine.starts();
        let host = start(&root, &engine, nobody, StartOrder::AfterFirstFrame);
        let mut page = Page::open(&host);
        let models = page.models();
        assert_eq!(models.choices.first().map(|choice| &choice.key), Some(&own), "it leads the list");
        assert_eq!((models.selected, models.source), (None, None), "and nobody chose it in this run");
        page.type_into(feature_models::DRAFT_KEY, "你好");
        let waits = SendBlockReason::Preflight(PreflightBlockReason::NotReady);
        assert_eq!(page.check(), SendCheck::Blocked(waits));
        assert_eq!(engine.starts(), starts);
    }

    #[test]
    fn rt01_a_disk_that_does_not_answer_holds_up_the_stored_models_and_not_the_window() {
        let root = Root::new();
        write(&root.0.join(codepuppy_storage::relative_path(LayoutKey::ByokCatalog)), &direct_catalog());
        let engine = Engine::over(&root, &[]);
        let nobody = account(false, false, true);
        let earlier = start(&root, &engine, nobody.clone(), StartOrder::BeforeFirstFrame);
        let deepseek = ProviderId::new("deepseek").unwrap();
        let command = codepuppy_account::Command::SetByokKey {
            provider: deepseek,
            api_key: Redacted::new(String::from(API_KEY)),
        };
        earlier.account_service().unwrap().apply(command).unwrap();
        drop(earlier);

        let host = start(&root, &engine, nobody, StartOrder::AfterFirstFrame);
        let (release, held) = std::sync::mpsc::channel::<()>();
        let job = HostJob::Work { lane: LaneName::Host, on_abort: None };
        let hold = move || {
            held.recv().ok();
            HostOutcome::Apply(Box::new(|_, _, _| None))
        };
        host.core.borrow_mut().queue_job(None, job, hold).unwrap();
        let shell = host.open_window(Surface::Models);
        let window = shell.window();
        let mut rt = shell.headless((960.0, 4000.0), Env::new(false, 2.0));
        rt.frame(0.0);
        host.schedule_l2_restore();
        let direct = |host: &DesktopHost| {
            let choices = host.core.borrow().window_models(window).choices;
            choices.iter().filter(|choice| choice.key.source == ModelSource::Byok).count()
        };
        let patience = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while keyed(&host).is_empty() && std::time::Instant::now() < patience {
            host.poll_background();
            rt.invalidate();
            rt.frame(1.0 / 60.0);
        }
        assert_eq!((keyed(&host), direct(&host)), (vec![String::from("deepseek")], 0));
        release.send(()).unwrap();
        host.flush_background();
        assert!(direct(&host) > 0, "what is stored of its models is there now");
        assert_eq!(engine.starts(), 0);
    }

    // ── one verdict everywhere ───────────────────────────────────────────────────────────────

    /// A host with facts instead of an engine: the platform's `fable` and `opus`, and the direct
    /// provider `deepseek` with its key.
    fn facts_host(root: &Root, account: AccountFacts, registered: &[(&str, &str)]) -> DesktopHost {
        use codepuppy_models::resolve::{ByokCatalogProvider, ByokModelMeta, CatalogModel};
        let id = |model: &str| ModelId::new(model).unwrap();
        let platform = |model: &str| CatalogModel { id: id(model), name: model.to_owned(), variants: Vec::new() };
        let catalog = CatalogFacts {
            platform_provider_id: Some(ProviderId::new(PLATFORM).unwrap()),
            catalog: Some(ModelCatalog {
                default_platform_model: Some(id("fable")),
                platform_models: vec![platform("fable"), platform("opus")],
                byok_providers: vec![ByokCatalogProvider {
                    id: ProviderId::new("deepseek").unwrap(),
                    model_meta: [(id("deepseek-chat"), ByokModelMeta::default())].into(),
                }],
            }),
            configured_providers: Vec::new(),
            local_keyed_byok_providers: vec![ProviderId::new(BYOK).unwrap()],
        };
        let models = registered.iter().map(|(provider, model)| reference(provider, model)).collect();
        let facts = EngineModelsSnapshot { generation: GENERATION, facts: EngineModelFacts::Ready(models) };
        let composition = compose(&root.layout(), &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let engine = Engine::over(root, &[]);
        let environment = HostEnvironment {
            registration: Some(Box::new(Registered(facts))),
            prompts: Some(Arc::new(Handle(engine))),
            ..HostEnvironment::system(|_| None)
        };
        composition.desktop_host(config(root, account, catalog), environment)
    }

    /// What the settings page offers as the model of new chats.
    fn settings_list(page: &Page) -> Vec<String> {
        let core = page.host.core.borrow();
        let settings = core.settings.shared_snapshot();
        let props = core.settings_props(core.windows.get(&page.window).unwrap(), &settings, &page.models());
        props.new_chat_options.into_iter().map(|option| option.reference).collect()
    }

    /// The picker row of `key` in `page`: whether it has one, and why it cannot be chosen.
    fn row(page: &Page, key: &ModelKey) -> Option<Option<SelectedInvalidReason>> {
        let rows = models_binding::picker_props(&page.models(), "").rows;
        rows.into_iter().find(|row| &row.key == key).map(|row| row.unavailable)
    }

    #[test]
    fn ac07_an_account_that_is_not_known_yet_refuses_nothing_by_name_anywhere() {
        let root = Root::new();
        let host = facts_host(&root, account(false, false, false), &[(PLATFORM, "fable"), (PLATFORM, "opus")]);
        let mut page = Page::open(&host);
        let fable = model_key(ModelSource::Platform, PLATFORM, "fable");
        host.models_action(page.window, ModelsAction::Select(fable.clone())).unwrap();
        page.type_into(feature_models::DRAFT_KEY, "你好");

        assert_eq!(row(&page, &fable), Some(None));
        assert!(settings_list(&page).contains(&String::from("codepuppy/fable")));
        assert_eq!(page.check(), SendCheck::Blocked(SendBlockReason::Preflight(PreflightBlockReason::NotReady)));
        assert_eq!((page.models().selected, page.models().selected_invalid), (Some(fable), None));
    }

    #[test]
    fn ac07_a_keyed_model_the_engine_did_not_register_is_offered_and_blocked_by_its_own_name() {
        let root = Root::new();
        let host = facts_host(&root, account(true, true, true), &[(PLATFORM, "fable")]);
        let mut page = Page::open(&host);
        let chat = model_key(ModelSource::Byok, BYOK, "deepseek-chat");
        host.models_action(page.window, ModelsAction::Select(chat.clone())).unwrap();
        page.type_into(feature_models::DRAFT_KEY, "你好");

        assert_eq!(row(&page, &chat), Some(None));
        assert!(settings_list(&page).contains(&format!("{BYOK}/deepseek-chat")));
        let blocked = SendBlockReason::Preflight(PreflightBlockReason::ByokNotRegistered);
        assert_eq!(page.check(), SendCheck::Blocked(blocked));
        assert_eq!(models_binding::picker_props(&page.models(), "").send_block, Some(blocked));
        assert_eq!(page.models().selected, Some(chat));
    }

    /// The vendored producer fixture of `GET /v1/models` with only `models` left.
    fn catalog_bytes(models: &[&str]) -> Vec<u8> {
        const PRODUCER: &str = include_str!(
            "../../../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v4/fixtures/producer/model-catalog.json"
        );
        let mut catalog = serde_json::from_str::<Value>(PRODUCER).unwrap()["value"].take();
        catalog["data"].as_array_mut().unwrap().retain(|model| models.contains(&model["id"].as_str().unwrap()));
        assert_eq!(catalog["data"].as_array().unwrap().len(), models.len());
        catalog.to_string().into_bytes()
    }

    #[test]
    fn ac07_a_refresh_that_drops_the_chosen_model_keeps_the_choice_and_says_why_it_cannot_run() {
        let root = Root::new();
        let (kept, dropped) = ("deepseek-v4-flash", "deepseek-v4-pro");
        let host = facts_host(&root, account(true, true, true), &[(PLATFORM, kept), (PLATFORM, dropped)]);
        host.apply_platform_catalog_bytes(&catalog_bytes(&[kept, dropped])).unwrap();
        let mut page = Page::open(&host);
        page.press("models/picker");
        let chosen = model_key(ModelSource::Platform, PLATFORM, dropped);
        host.models_action(page.window, ModelsAction::Select(chosen.clone())).unwrap();
        page.type_into(feature_models::DRAFT_KEY, "你好");
        assert_eq!(page.check(), SendCheck::Ready { model: Some(chosen.engine_ref()), variant: None });

        host.apply_platform_catalog_bytes(&catalog_bytes(&[kept])).unwrap();
        page.settle();
        let gone = SendBlockReason::Selected(SelectedInvalidReason::ProviderGone);
        assert_eq!(page.models().selected, Some(chosen.clone()));
        assert_eq!((page.check(), page.models().executable_target), (SendCheck::Blocked(gone), None));
        assert_eq!(models_binding::picker_props(&page.models(), "").send_block, Some(gone));
        assert_ne!(row(&page, &chosen), Some(None), "it is not offered as if it could run");
        assert_eq!(settings_list(&page).contains(&format!("{PLATFORM}/{dropped}")), row(&page, &chosen).is_some());
        host.models_action(page.window, ModelsAction::Send).unwrap();
        page.settle();
        assert_eq!((page.draft().as_str(), page.models().selected), ("你好", Some(chosen.clone())));

        // The other reasons a refresh of the account can bring; the choice stays through each of them.
        host.apply_platform_catalog_bytes(&catalog_bytes(&[kept, dropped])).unwrap();
        for (facts, reason) in [
            (account(true, false, true), SelectedInvalidReason::NeedsCredit),
            (account(false, false, true), SelectedInvalidReason::NeedsLogin),
        ] {
            host.account_facts_arrived(facts).unwrap();
            assert_eq!(page.check(), SendCheck::Blocked(SendBlockReason::Selected(reason)));
            assert_eq!((page.models().selected, row(&page, &chosen)), (Some(chosen.clone()), Some(Some(reason))));
        }
    }

    #[test]
    fn a_blocked_send_leads_to_the_account_page_and_keeps_the_draft_and_the_choice() {
        for (facts, reason) in [
            (account(false, false, true), SelectedInvalidReason::NeedsLogin),
            (account(true, false, true), SelectedInvalidReason::NeedsCredit),
        ] {
            for (open_picker, button) in [(false, "models/recovery"), (true, "models/picker-recovery")] {
                let root = Root::new();
                let host = facts_host(&root, facts.clone(), &[(PLATFORM, "fable")]);
                let mut page = Page::open(&host);
                let fable = model_key(ModelSource::Platform, PLATFORM, "fable");
                host.models_action(page.window, ModelsAction::Select(fable.clone())).unwrap();
                page.type_into(feature_models::DRAFT_KEY, "你好");
                host.models_action(page.window, ModelsAction::Send).unwrap();
                page.settle();
                assert_eq!(page.check(), SendCheck::Blocked(SendBlockReason::Selected(reason)));
                if open_picker {
                    page.press("models/picker");
                }
                page.press(button);
                assert_eq!(page.surface(), Surface::Account, "{reason:?} by {button}");
                assert_eq!((page.draft().as_str(), page.models().selected), ("你好", Some(fable)));
            }
        }
    }

    // ── the platform catalog ─────────────────────────────────────────────────────────────────

    #[test]
    fn a_fetched_catalog_and_the_next_cold_start_give_the_same_models() {
        let root = Root::new();
        let models = ["deepseek-v4-flash", "deepseek-v4-pro", "glm-5.3"];
        let engine = Engine::over(&root, &models);
        let known = account(true, true, true);
        let host = start(&root, &engine, known.clone(), StartOrder::BeforeFirstFrame);
        let mut page = Page::open(&host);
        page.press("models/picker");
        host.apply_platform_catalog_bytes(&catalog_bytes(&models)).unwrap();
        page.settle();
        let (choices, facts) = (page.models().choices, host.core.borrow().models.catalog.clone());
        assert_eq!(choices.iter().filter(|choice| choice.key.source == ModelSource::Platform).count(), 3);
        assert!(choices.iter().any(|choice| choice.traits.is_some()));
        assert_eq!(read(&root.catalog_path()).unwrap(), catalog_bytes(&models));
        drop((page, host));

        for order in [StartOrder::BeforeFirstFrame, StartOrder::AfterFirstFrame] {
            let host = start(&root, &engine, known.clone(), order);
            let mut page = Page::open(&host);
            // A staged start publishes the sign-in it restored, and nobody is signed in on this disk.
            host.account_facts_arrived(known.clone()).unwrap();
            page.press("models/picker");
            assert_eq!(host.core.borrow().models.catalog, facts, "{order:?}");
            assert_eq!(page.models().choices, choices, "{order:?}");
        }
    }

    #[test]
    fn bytes_that_are_no_v4_catalog_change_nothing_whether_fetched_or_kept() {
        const V3: &str = include_str!(
            "../../../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v4/fixtures/invalid/v3-shaped-catalog.json"
        );
        let v3 = serde_json::from_str::<Value>(V3).unwrap()["value"].to_string().into_bytes();
        let root = Root::new();
        let engine = Engine::over(&root, &["glm-5.3"]);
        let known = account(true, true, true);
        let host = start(&root, &engine, known.clone(), StartOrder::BeforeFirstFrame);
        host.apply_platform_catalog_bytes(&catalog_bytes(&["glm-5.3"])).unwrap();
        host.flush_background();
        let before = (host.core.borrow().models.catalog.clone(), host.models_snapshot());
        for bytes in [v3.as_slice(), b"{}", b"", b"\xff\xfe"] {
            let refused = Err(HostError::Models(ModelsError::Catalog(CatalogError::Invalid)));
            assert_eq!(host.apply_platform_catalog_bytes(bytes), refused);
            host.flush_background();
            assert_eq!((host.core.borrow().models.catalog.clone(), host.models_snapshot()), before);
            assert_eq!(read(&root.catalog_path()).unwrap(), catalog_bytes(&["glm-5.3"]));
        }
        drop(host);

        write(&root.catalog_path(), &v3);
        for order in [StartOrder::BeforeFirstFrame, StartOrder::AfterFirstFrame] {
            let host = start(&root, &engine, known.clone(), order);
            let page = Page::open(&host);
            assert_eq!(host.core.borrow().models.catalog, CatalogFacts::default(), "{order:?}");
            assert!(page.shows("models/picker"));
        }
        assert_eq!(read(&root.catalog_path()).unwrap(), v3, "the file is left as it is");
    }

    #[test]
    fn a_catalog_that_arrived_is_not_replaced_by_the_kept_one_read_late() {
        let root = Root::new();
        write(&root.catalog_path(), &catalog_bytes(&["glm-5.3"]));
        let engine = Engine::over(&root, &["glm-5.3"]);
        let host = start(&root, &engine, account(true, true, true), StartOrder::BeforeFirstFrame);
        host.core.borrow_mut().restore_platform_catalog();
        host.apply_platform_catalog_bytes(&catalog_bytes(&["qwen4-max"])).unwrap();
        host.flush_background();
        let catalog = host.core.borrow().models.catalog.catalog.clone().unwrap();
        let ids: Vec<&str> = catalog.platform_models.iter().map(|model| model.id.as_str()).collect();
        assert_eq!(ids, ["qwen4-max"]);
    }
}
