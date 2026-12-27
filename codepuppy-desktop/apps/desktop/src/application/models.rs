//! Models use cases: drafts and sends from the models page, the picker, custom endpoints and the
//! platform catalog.

use std::path::{Path, PathBuf};
use std::time::Duration;

use codepuppy_account::{ByokKeyStatus, PlatformPurposeScope, ServiceAt, TokenPurpose};
use codepuppy_contracts::entities::EnginePurpose;
use codepuppy_contracts::models::ProviderId;
use codepuppy_contracts::primitives::{Sha256Digest, UtcTimestamp};
use codepuppy_contracts::runtime::{ActivationPolicy, ActivationReason};
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};
use codepuppy_models::custom_providers::{CustomProviderEntryV1, CustomProviderError};
use codepuppy_models::{
    ChatChoice, CustomSaveOutcome, EndpointDraft, EndpointField, EndpointPart, EndpointsReadTicket,
    Event as ModelsEvent, Outcome as ModelsOutcome, PlatformFetchTicket, ProviderFetchTicket, RegistrationTicket,
    SavedDefault, ServiceKeySettlement, StoredCatalogTicket, StoredModels, StoredModelsTicket,
};
use codepuppy_platform::CatalogFetchError;
use codepuppy_session::ModelPick;
use codepuppy_storage::CustomProvidersInvalid;
use codepuppy_ui::Message;
use feature_models::{CustomProviderField, CustomProviderForm, EndpointProtocol, FormProblem, FormSeen};

use super::account::AccountEffect;
use super::cloud::renewed;
use super::engine_events::not_started;
use super::receipts::nothing;
use super::*;
use crate::composition::PlatformWriteHardening;
use crate::composition::engine::EngineDemand;
use crate::windows::PresentedPage;

mod providers;

pub(crate) use self::providers::ServiceTest;
use self::providers::{ProvidersWindow, fetch_failure};
pub use codepuppy_models::CustomListState;

pub(super) const DISCOVERY: EngineDemand = EngineDemand {
    policy: ActivationPolicy::OnEvent,
    reason: ActivationReason::CapabilityDiscovery,
    ..EngineDemand::user("models.discover")
};

fn models_job(lane: LaneName, work: impl FnOnce() -> Settle<ModelsScope> + Send + 'static) -> Job<ModelsScope> {
    Job::on(lane, work).draws_what_it_says()
}

const fn endpoint_field(field: CustomProviderField) -> EndpointField {
    match field {
        CustomProviderField::Id => EndpointField::Id,
        CustomProviderField::Name => EndpointField::Part(EndpointPart::Name),
        CustomProviderField::BaseUrl => EndpointField::Part(EndpointPart::BaseUrl),
        CustomProviderField::Model => EndpointField::Part(EndpointPart::Models),
        CustomProviderField::ApiKey => EndpointField::ApiKey,
    }
}

pub(super) struct ModelsScope {
    service: ModelsService,
    registration: Arc<dyn RegistrationSource>,
    catalog_feed: Option<Arc<dyn CatalogFeedPort>>,
    start_account: AccountFacts,
    start_catalog: CatalogFacts,
    endpoint_store: codepuppy_storage::CustomProvidersFileStore,
    app_state: AppStateFileStore,
    keys: ByokKeyStatus,
    registers: Option<WindowId>,
    custom_error: Option<HostError>,
    is_asked: bool,
}

pub(super) struct ModelsStart {
    pub(super) registration: Arc<dyn RegistrationSource>,
    pub(super) catalog: CatalogFacts,
    pub(super) catalog_feed: Option<Arc<dyn CatalogFeedPort>>,
    pub(super) account: AccountFacts,
    pub(super) endpoints: codepuppy_storage::CustomProvidersFileStore,
    pub(super) app_state: AppStateFileStore,
    pub(super) is_staged: bool,
}

#[derive(Default)]
pub(crate) struct ModelsWindow {
    early_pick: Option<ModelPick>,
    picker_query: String,
    form: Option<CustomProviderForm>,
    draft: EndpointDraft,
    providers: ProvidersWindow,
}

impl WindowPart for ModelsWindow {
    fn forget(&mut self) -> Self {
        std::mem::replace(self, Self { providers: self.providers.emptied(), ..Self::default() })
    }

    fn take_back(&mut self, left: Self, _: bool) {
        self.early_pick = self.early_pick.take().or(left.early_pick);
        if self.form.is_none() {
            (self.form, self.draft) = (left.form, left.draft);
        }
        put_back(&mut self.picker_query, left.picker_query);
    }
}

impl ModelsWindow {
    pub(crate) const fn picker_query(&self) -> &str {
        self.picker_query.as_str()
    }

    pub(crate) const fn form(&self) -> Option<&CustomProviderForm> {
        self.form.as_ref()
    }

    fn open_form(&mut self, form: Option<CustomProviderForm>) {
        self.open_form_over(None, form);
    }

    fn open_form_over(&mut self, read: Option<CustomProviderEntryV1>, form: Option<CustomProviderForm>) {
        (self.form, self.draft) = (form, EndpointDraft::over(read));
        self.providers.dialog_changed();
    }

    fn sync_dirty(&mut self) {
        if let Some(form) = self.form.as_ref() {
            self.draft.sync_dirty_flags(form.dirty_flags(self.draft.read().map(models_binding::form_of).as_ref()));
        }
    }

    fn type_text(&mut self, field: CustomProviderField, text: String) {
        let base = self.draft.read().map(models_binding::form_of);
        if let Some(differs) = self.form.as_mut().and_then(|f| f.accept_text_edit(field, text, base.as_ref())) {
            self.draft.record(endpoint_field(field), differs);
            self.providers.dialog_changed();
        }
    }

    pub(super) fn set_protocol(&mut self, protocol: EndpointProtocol) {
        if let Some(form) = self.form.as_mut() {
            form.set_protocol(protocol);
            let differs = self.draft.read().is_none_or(|e| models_binding::form_of(e).protocol != protocol);
            self.draft.record(EndpointField::Part(EndpointPart::Protocol), differs);
            self.providers.dialog_changed();
        }
    }

    pub(super) fn set_images(&mut self, on: bool) {
        if let Some(form) = self.form.as_mut() {
            form.set_images(on);
            let differs = self.draft.read().is_none_or(|e| models_binding::form_of(e).images != form.images);
            self.draft.record(EndpointField::Part(EndpointPart::Images), differs);
            self.providers.dialog_changed();
        }
    }

    pub(super) fn choose_provider(&mut self, provider: Option<ProviderId>) {
        if let Some(form) = self.form.as_mut() {
            form.choose(provider);
            self.draft.reset_edits();
            self.providers.dialog_changed();
        }
    }

    fn apply_parts(&mut self, now: &CustomProviderEntryV1, allow: [bool; 5]) -> bool {
        let Some(form) = self.form.as_mut().filter(|f| f.editing.as_ref() == Some(&now.provider_id)) else {
            return false;
        };
        let (changed, probe_stale) = form.apply_parts_from(models_binding::form_of(now), allow);
        if probe_stale {
            self.providers.dialog_changed();
        }
        self.sync_dirty();
        changed
    }

    fn follow(&mut self, now: &CustomProviderEntryV1) -> bool {
        if self.form.as_ref().and_then(|f| f.editing.as_ref()) != Some(&now.provider_id) {
            return false;
        }
        self.draft.follow_external(now).is_some_and(|allow| self.apply_parts(now, allow))
    }

    fn on_own_save_committed(&mut self, now: &CustomProviderEntryV1, pressed_rev: u64) {
        let allow = self.draft.commit_own_save(now, pressed_rev);
        self.apply_parts(now, allow);
    }
}

pub(super) enum ModelsEffect {
    FetchCatalog,
    CatalogFetched(PlatformFetchTicket, Result<Vec<u8>, CatalogFetchError>),
    StoredCatalogRead { ticket: StoredCatalogTicket, bytes: Option<Vec<u8>>, written_at: Option<UtcTimestamp> },
    WantProviders,
    ProvidersFetched(ProviderFetchTicket, Result<Vec<u8>, CatalogFetchError>),
    Unreached,
    ListSaved { removed: Option<ProviderId>, written: WrittenCustomList },
    FormKeyed { save: Box<FormSave>, stored: Result<(), HostError> },
    FormWritten { save: Box<FormSave>, written: WrittenCustomList },
    FormCommitted { save: Box<FormSave>, saved: CustomProvidersV1 },
    LooseKeys,
    KeysChanged { changed: bool, register: bool },
    KeyEdited { edit: KeyEdit, stored: Result<(), HostError> },
    SwitchStored(Option<BTreeSet<ProviderId>>),
    Restored((EndpointsReadTicket, Option<StoredCatalogTicket>), Option<BTreeSet<ProviderId>>, StoredCustomProviders),
    EndpointsRead { ticket: EndpointsReadTicket, custom: StoredCustomProviders },
    StoredModelsRead { ticket: StoredModelsTicket, stored: Option<Box<StoredModels>>, last_used: Option<ModelKey> },
    RestoreLost,
    RegistrationRead { ticket: RegistrationTicket, found: Registered },
}

pub(super) type StoredCustomProviders = Result<Option<CustomProvidersDocumentV1>, CustomProvidersDocumentError>;
type Registered = Result<EngineModelsSnapshot, CatalogError>;
type WrittenCustomList = (CustomSaveOutcome, Result<(), HostError>);

#[derive(Clone)]
pub(super) struct FormSave {
    window: WindowId,
    seq: u64,
    op: u64,
    pressed_rev: u64,
    typed: CustomProviderEntryV1,
    read: Option<CustomProviderEntryV1>,
    service: ServiceAt,
    staged_key: bool,
    changed_key: bool,
}

#[derive(Clone)]
pub(super) struct KeyEdit {
    window: WindowId,
    provider: ProviderId,
    save: Option<u64>,
}

fn read_stored_catalog(path: &Path) -> (Option<Vec<u8>>, Option<UtcTimestamp>) {
    let bytes = codepuppy_storage::read_raw(path).ok().and_then(|r| match r {
        RawReadOutcome::Bytes(b) => Some(b),
        _ => None,
    });
    (bytes, codepuppy_storage::written_at(path))
}

fn catalog_path(root: &Path, key: LayoutKey) -> PathBuf {
    root.join(codepuppy_storage::relative_path(key))
}

fn switched_off(left: &AppStateFileStore) -> Option<BTreeSet<ProviderId>> {
    match left.read().ok()? {
        AppStateDocument::Missing { state } | AppStateDocument::Valid { state, .. } => Some(state.services_off),
        AppStateDocument::Corrupt { .. } => None,
    }
}

fn unheard() -> WrittenCustomList {
    (CustomSaveOutcome::AmbiguousFailure, Err(HostError::CustomProvidersNotSaved(None)))
}

fn list_in(
    stored: &StoredCustomProviders,
    keyed: &BTreeSet<ServiceAt>,
) -> Result<Option<CustomProvidersV1>, CustomListState> {
    match stored {
        Ok(None) => Ok(None),
        Ok(Some(doc)) => models_binding::custom_list_of(doc, keyed).map(Some).map_err(|_| CustomListState::Damaged),
        Err(
            CustomProvidersDocumentError::Storage(_)
            | CustomProvidersDocumentError::Invalid(CustomProvidersInvalid::UnsupportedVersion),
        ) => Err(CustomListState::Unreadable),
        Err(CustomProvidersDocumentError::Invalid(_)) => Err(CustomListState::Damaged),
    }
}

fn problem_after(error: &HostError) -> FormProblem {
    match error {
        HostError::Interrupted
        | HostError::CustomProvidersNotSaved(None)
        | HostError::Account(AccountError::CredentialStore(MutationFailure::Ambiguous { .. })) => {
            FormProblem::Unconfirmed
        }
        HostError::Models(ModelsError::CustomProvider(CustomProviderError::DuplicateProvider(_))) => {
            FormProblem::Refused(CustomProviderField::Id)
        }
        HostError::Models(ModelsError::CustomProvider(CustomProviderError::Changed(clash))) => {
            FormProblem::Changed(models_binding::changed_elsewhere(clash))
        }
        error => FormProblem::NotSaved(crate::bindings::status::window_error(error)),
    }
}

const fn custom_refused(error: CustomProviderError) -> HostError {
    HostError::Models(ModelsError::CustomProvider(error))
}

impl std::ops::Deref for ModelsScope {
    type Target = ModelsService;
    fn deref(&self) -> &ModelsService {
        &self.service
    }
}

impl std::ops::DerefMut for ModelsScope {
    fn deref_mut(&mut self) -> &mut ModelsService {
        &mut self.service
    }
}

impl ModelsScope {
    pub(super) fn start(parts: ModelsStart, epoch: AccountEpoch) -> Self {
        let ModelsStart { registration, catalog, catalog_feed, account, endpoints, app_state, is_staged } = parts;
        let mut service = Self::domain(&registration, &account, &catalog, epoch, catalog_feed.is_some(), is_staged);
        if !is_staged {
            service.refresh().ok();
        }
        Self {
            service,
            registration,
            catalog_feed,
            start_account: account,
            start_catalog: catalog,
            endpoint_store: endpoints,
            app_state,
            keys: ByokKeyStatus::default(),
            registers: None,
            custom_error: None,
            is_asked: false,
        }
    }

    fn domain(
        registration: &Arc<dyn RegistrationSource>,
        account: &AccountFacts,
        catalog: &CatalogFacts,
        epoch: AccountEpoch,
        has_catalog_feed: bool,
        is_staged: bool,
    ) -> ModelsService {
        let src = Box::new(SharedRegistration(Arc::clone(registration)));
        ModelsService::started(src, epoch, account, catalog, has_catalog_feed, is_staged)
    }

    pub(super) const fn registration(&self) -> &Arc<dyn RegistrationSource> {
        &self.registration
    }

    pub(super) const fn endpoint_store(&self) -> &codepuppy_storage::CustomProvidersFileStore {
        &self.endpoint_store
    }

    pub(super) const fn ask_again(&mut self) {
        self.is_asked = true;
    }

    pub(super) fn byok_rows(&self, is_account_known: bool) -> Vec<feature_models::ByokProviderRow> {
        if is_account_known { models_binding::byok_rows(&self.local_keyed_byok_providers()) } else { Vec::new() }
    }

    fn active_service_keys(&self) -> Option<BTreeMap<ServiceAt, Sha256Digest>> {
        Some(
            self.active_service_digests()?
                .into_iter()
                .map(|((provider, address), d)| (ServiceAt { provider, address }, d))
                .collect(),
        )
    }

    pub(super) fn stored_key(
        &self,
        account: Option<&Arc<codepuppy_account::AccountService>>,
        part: &ModelsWindow,
        form: &CustomProviderForm,
    ) -> Option<(ServiceAt, Option<Redacted<String>>)> {
        let (provider, address, allow) =
            self.readable_service_address(form.editing.as_ref(), &form.base_url, &part.draft)?;
        let service = ServiceAt { provider, address };
        Some((service.clone(), account.and_then(|a| a.service_key(&service)).filter(|_| allow)))
    }

    fn custom_write<C>(&self, change: C) -> impl FnOnce() -> WrittenCustomList + Send + use<C>
    where
        C: FnOnce(&CustomProvidersV1) -> Result<CustomProvidersV1, CustomProviderError> + Send,
    {
        let store = self.endpoint_store.clone();
        move || {
            let read = store.read_document();
            let stored = match list_in(&read, &BTreeSet::new()) {
                Ok(stored) => stored,
                Err(_) if matches!(read, Err(CustomProvidersDocumentError::Storage(StorageFailure::NotAFile))) => {
                    let err = CustomProvidersDocumentError::Storage(StorageFailure::NotAFile);
                    return (CustomSaveOutcome::DefiniteFailure, Err(HostError::CustomProvidersNotSaved(Some(err))));
                }
                Err(state) => return (CustomSaveOutcome::Unread(state), Err(custom_refused(state.unread_error()))),
            };
            let next = match change(stored.as_ref().unwrap_or(&CustomProvidersV1::default())) {
                Ok(next) => next,
                Err(e) => return (CustomSaveOutcome::Refused(e.clone(), stored), Err(custom_refused(e))),
            };
            match store.write_document(&models_binding::document_of(&next)) {
                Ok(()) => (CustomSaveOutcome::Saved(next), Ok(())),
                Err(MutationFailure::Definite { error }) => {
                    (CustomSaveOutcome::DefiniteFailure, Err(HostError::CustomProvidersNotSaved(Some(error))))
                }
                Err(MutationFailure::Ambiguous { .. }) => unheard(),
            }
        }
    }

    fn form_write(&self, save: FormSave) -> Job<ModelsScope> {
        let FormSave { window, typed, read, changed_key, .. } = save.clone();
        let write = self.custom_write(move |stored| {
            if changed_key { stored.with_its_key(read.as_ref(), typed) } else { stored.with(read.as_ref(), typed) }
        });
        let (save, lost) = (Box::new(save.clone()), Box::new(save));
        models_job(LaneName::Host, move || -> Settle<ModelsScope> {
            let written = write();
            Box::new(move |_, _, effects| {
                effects.settle(ModelsEffect::FormWritten { save, written });
                None
            })
        })
        .asked_in(window)
        .within(&[Scope::Account])
        .if_lost(move |_, _, effects| {
            effects.settle(ModelsEffect::FormWritten { save: lost, written: unheard() });
        })
    }

    pub(super) fn stored_catalog_job(&self, root: &Path, ticket: StoredCatalogTicket) -> Job<ModelsScope> {
        let path = catalog_path(root, LayoutKey::LiveModels);
        models_job(LaneName::Host, move || -> Settle<ModelsScope> {
            let (bytes, written_at) = read_stored_catalog(&path);
            Box::new(move |_, _, effects| {
                effects.look_again(ModelsEffect::StoredCatalogRead { ticket, bytes, written_at });
                None
            })
        })
    }
}

impl Own<'_, ModelsScope> {
    pub(super) fn in_window(&mut self, window: WindowId, f: impl FnOnce(&mut ModelsWindow)) {
        if let Some(part) = self.window(window) {
            f(part);
        }
    }

    pub(super) fn redraw_if_models(&mut self, window: WindowId) {
        if self.shows(window, Surface::Models) {
            self.redraw(window);
        }
    }

    pub(super) fn redraw_viewers(&mut self) {
        for window in self.windows() {
            if self.shows(window, Surface::Models)
                || self.shows(window, Surface::Conversation)
                || self.shows(window, Surface::Automations)
            {
                self.redraw(window);
            }
        }
    }

    pub(super) fn follow_custom(&mut self, list: &CustomProvidersV1) {
        for window in self.windows() {
            let changed = self.window(window).is_some_and(|part| {
                let editing = part.form.as_ref().and_then(|form| form.editing.as_ref()).cloned();
                editing.and_then(|id| list.get(&id)).is_some_and(|now| part.follow(now))
            });
            if changed {
                self.redraw_if_models(window);
            }
        }
    }

    fn mark_forms_behind(&mut self, provider: &ProviderId, except: WindowId) {
        for window in self.windows() {
            if window != except
                && let Some(part) = self.window(window)
                && let Some(form) = part.form.as_mut().filter(|form| form.editing.as_ref() == Some(provider))
            {
                part.draft.note_key_changed();
                form.note_key_behind();
                part.providers.dialog_changed();
                self.redraw_if_models(window);
            }
        }
    }

    pub(super) fn edit_custom_form(&mut self, window: WindowId, provider: &ProviderId) -> Result<(), HostError> {
        let list = self.latest_custom_list().map_err(custom_refused)?;
        let Some(entry) = list.get(provider) else { return Ok(()) };
        if let Some(part) = self.window(window)
            && part.form.as_ref().and_then(|form| form.editing.as_ref()) != Some(provider)
        {
            part.open_form_over(Some(entry.clone()), Some(models_binding::form_of(entry)));
            self.redraw(window);
        }
        Ok(())
    }

    pub(super) fn type_in_form(&mut self, window: WindowId, field: CustomProviderField, text: String) {
        if let Some(part) = self.window(window) {
            part.type_text(field, text);
            self.redraw(window);
        }
    }

    fn refuse_form(&mut self, window: WindowId, field: CustomProviderField) -> HostError {
        if let Some(form) = self.form_mut(window) {
            form.problem = Some(FormProblem::Refused(field));
            self.redraw(window);
        }
        HostError::OperationRefused(Message::SettingsErrorInvalidInput)
    }

    pub(super) fn form(&mut self, window: WindowId) -> Option<&CustomProviderForm> {
        self.window(window)?.form.as_ref()
    }

    fn form_mut(&mut self, window: WindowId) -> Option<&mut CustomProviderForm> {
        self.window(window)?.form.as_mut()
    }
}

impl HostCore {
    pub(super) fn apply_models_event(&mut self, event: ModelsEvent) {
        if let Ok(outcome) = self.models.handle(event) {
            self.carry_models_outcome(outcome).ok();
        }
    }

    fn carry_models_outcome(&mut self, outcome: ModelsOutcome) -> Result<(), HostError> {
        if let Some(list) = &outcome.follow_custom {
            self.own::<ModelsScope>().follow_custom(list);
            self.sync_custom_credentials_only();
        }
        if outcome.reread_custom {
            self.kernel.diagnostics.frame().note_blocking();
            let ticket = self.models.endpoints_restore_ticket();
            let document = list_in(&self.models.endpoint_store.read_document(), &self.account.keyed_services());
            self.apply_models_event(ModelsEvent::CustomEndpointsRestored { ticket, switches_off: None, document });
        }
        if let Some(bytes) = outcome.keep_byok_bytes {
            self.keep_catalog_file(LayoutKey::ByokCatalog, bytes, true).ok();
        }
        let persist =
            outcome.keep_platform_bytes.map_or(Ok(()), |b| self.keep_catalog_file(LayoutKey::LiveModels, b, false));
        if outcome.catalog_trouble_changed && self.account.signed_in().is_some() {
            self.kernel.redraw();
        } else if outcome.changed {
            self.own::<ModelsScope>().redraw_viewers();
        }
        if outcome.became_known {
            self.models_known();
        } else if outcome.changed {
            self.wake_waiting_sends(outcome.follow_custom.is_some());
        }
        if let Some(ticket) = outcome.fetch_platform {
            self.fetch_platform_catalog(ticket);
        }
        if let Some(ticket) = outcome.fetch_providers {
            self.fetch_provider_list(ticket);
        }
        persist
    }

    pub(super) fn models_effect(&mut self, effect: ModelsEffect) -> Result<(), HostError> {
        let (epoch, now) = (self.account.epoch(), self.kernel.clock.monotonic());
        match effect {
            ModelsEffect::FetchCatalog => self.apply_models_event(ModelsEvent::BeginPlatformList { epoch, now }),
            ModelsEffect::CatalogFetched(ticket, found) => {
                let now_utc = self.kernel.clock.now_utc();
                let ev =
                    ModelsEvent::PlatformCatalogFetched { ticket, now, now_utc, result: found.map_err(fetch_failure) };
                let outcome = self.models.handle(ev)?;
                if self.carry_models_outcome(outcome).is_err() {
                    if self.models.platform_persist_failed(now) && self.account.signed_in().is_some() {
                        self.kernel.redraw();
                    } else {
                        self.own::<ModelsScope>().redraw_viewers();
                    }
                }
            }
            ModelsEffect::StoredCatalogRead { ticket, bytes, written_at } => {
                self.apply_models_event(ModelsEvent::StoredPlatformCatalogRead { ticket, bytes, written_at });
            }
            ModelsEffect::Unreached => self.apply_models_event(ModelsEvent::PlatformListUnreached { epoch, now }),
            ModelsEffect::WantProviders => self.apply_models_event(ModelsEvent::BeginProviderList { now }),
            ModelsEffect::ProvidersFetched(ticket, found) => {
                self.apply_models_event(ModelsEvent::ProvidersCatalogFetched {
                    ticket,
                    now,
                    result: found.map_err(fetch_failure),
                });
            }
            ModelsEffect::ListSaved { removed, written } => {
                let saved = self.settle_custom_save(written);
                if let Some(p) =
                    removed.filter(|p| self.models.snapshot().custom_providers.as_ref().is_none_or(|l| !l.contains(p)))
                {
                    if let Some(before) = self.models.forget_switch(&p)
                        && self.submit_switch(None, p.clone(), true).is_err()
                    {
                        self.models.revert_switches(before);
                    }
                    self.own::<ModelsScope>().forget_tests(&p);
                }
                return saved;
            }
            ModelsEffect::FormKeyed { save, stored } => return self.custom_form_keyed(*save, stored),
            ModelsEffect::FormWritten { save, written } => return self.custom_form_written(*save, written),
            ModelsEffect::FormCommitted { save, saved } => {
                self.apply_models_event(ModelsEvent::ServicePairCommitted { saved });
                let ended = self.custom_form_ended(&save, Ok(()));
                self.forget_loose_keys();
                return ended;
            }
            ModelsEffect::LooseKeys => self.forget_loose_keys(),
            ModelsEffect::KeysChanged { changed, register } => {
                if changed {
                    self.sync_keys_to_models(true);
                }
                if register {
                    self.register_when_due();
                }
            }
            ModelsEffect::KeyEdited { edit, stored } => return self.provider_key_edited(&edit, stored),
            ModelsEffect::SwitchStored(off) => self.apply_models_event(ModelsEvent::SwitchStored(off)),
            ModelsEffect::Restored((ticket, catalog), switches_off, custom) => {
                let document = list_in(&custom, &self.account.keyed_services());
                self.apply_models_event(ModelsEvent::CustomEndpointsRestored { ticket, switches_off, document });
                if self.start.account_known() {
                    self.forget_loose_keys();
                }
                if let Some(cat) = catalog {
                    self.queue(self.models.stored_catalog_job(self.data_clear.root(), cat)).ok();
                }
            }
            ModelsEffect::EndpointsRead { ticket, custom } => {
                let document = list_in(&custom, &self.account.keyed_services());
                self.apply_models_event(ModelsEvent::CustomEndpointsRead { ticket, document });
            }
            ModelsEffect::StoredModelsRead { ticket, stored, last_used } => {
                self.apply_models_event(ModelsEvent::StoredModelsRead { ticket, stored, last_used });
            }
            ModelsEffect::RegistrationRead { ticket, found } => {
                let current_seen = self.server.registrations();
                self.apply_models_event(ModelsEvent::RegistrationRead { ticket, current_seen, found });
            }
            ModelsEffect::RestoreLost => self.apply_models_event(ModelsEvent::CustomRestoreLost),
        }
        Ok(())
    }

    pub(super) fn take_account_facts(&mut self, facts: AccountFacts) -> Result<(), ModelsError> {
        self.models.apply(ModelsCommand::AccountFactsArrived(facts)).map(|_| ())
    }

    pub(super) fn models_cleared(&mut self, engine: Registered, custom: StoredCustomProviders) {
        let (epoch, now) = (self.account.epoch(), self.kernel.clock.monotonic());
        self.models.service = ModelsScope::domain(
            &self.models.registration,
            &self.models.start_account,
            &self.models.start_catalog,
            epoch,
            self.models.catalog_feed.is_some(),
            false,
        );
        (self.models.custom_error, self.models.registers) = (None, None);
        self.models.keys = ByokKeyStatus::default();
        let (ticket, cat) = (self.models.endpoints_restore_ticket(), self.models.stored_catalog_ticket());
        let document = list_in(&custom, &self.account.keyed_services());
        self.apply_models_event(ModelsEvent::CustomEndpointsRestored {
            ticket,
            switches_off: Some(BTreeSet::new()),
            document,
        });
        self.queue(self.models.stored_catalog_job(self.data_clear.root(), cat)).ok();
        self.apply_models_event(ModelsEvent::EngineRegistered { epoch, found: engine });
        self.apply_models_event(ModelsEvent::KeepProviderList { now });
        self.models_known();
    }

    pub(super) fn read_stored_endpoints(&mut self) -> Result<(), TaskSubmitError> {
        let (ticket, cat) = (self.models.endpoints_restore_ticket(), self.models.stored_catalog_ticket());
        let (custom, left) = (self.models.endpoint_store.clone(), self.models.app_state.clone());
        let read = models_job(LaneName::Host, move || -> Settle<ModelsScope> {
            let (custom, switches_off) = (custom.read_document(), switched_off(&left));
            Box::new(move |_, _, effects| {
                effects.look_again(ModelsEffect::Restored((ticket, Some(cat)), switches_off, custom));
                None
            })
        });
        self.queue(read.if_lost(|_, _, effects| effects.look_again(ModelsEffect::RestoreLost)))
    }

    pub(super) fn look_up_registration(&mut self) {
        let Some(ticket) = self.models.begin_registration_lookup(
            self.account.epoch(),
            self.start.account_known(),
            self.server.engine().is_some(),
            self.server.registrations(),
        ) else {
            return;
        };
        let registration = Arc::clone(&self.models.registration);
        let read = models_job(LaneName::Host, move || -> Settle<ModelsScope> {
            let found = registration.snapshot();
            Box::new(move |_, _, effects| {
                effects.raise(ModelsEffect::RegistrationRead { ticket, found });
                None
            })
        })
        .within(&[Scope::Account])
        .if_lost(move |_, _, effects| {
            effects.raise(ModelsEffect::RegistrationRead { ticket, found: Err(CatalogError::Unavailable) });
        });
        if self.queue(read).is_err() {
            let (current_seen, found) = (self.server.registrations(), Err(CatalogError::Unavailable));
            self.apply_models_event(ModelsEvent::RegistrationRead { ticket, current_seen, found });
        }
    }

    pub(super) fn engine_registered(&mut self) {
        if self.server.engine().is_some_and(|engine| engine.registration().is_none()) {
            return;
        }
        let epoch = self.account.epoch();
        self.apply_models_event(ModelsEvent::EngineRegistered { epoch, found: self.models.registration.snapshot() });
        let registration = Arc::clone(&self.models.registration);
        let keep = models_job(LaneName::Host, move || {
            registration.keep().ok();
            nothing::<ModelsScope>()
        });
        self.queue(keep.lost_untold().by_itself()).ok();
    }

    pub(super) fn type_in_form(&mut self, window: WindowId, field: CustomProviderField, text: String) {
        self.own::<ModelsScope>().type_in_form(window, field, text);
    }

    fn fetch_platform_catalog(&mut self, ticket: PlatformFetchTicket) {
        let (Some(feed), Some((service, gateway))) = (self.models.catalog_feed.clone(), self.account.connection())
        else {
            return self.apply_models_event(ModelsEvent::EndPlatformList);
        };
        let (epoch, held) = (ticket.epoch, service.snapshot().credential_generation);
        let fetch = models_job(LaneName::Cloud, move || -> Settle<ModelsScope> {
            let used = service.snapshot().credential_generation;
            let purpose = TokenPurpose::platform(PlatformPurposeScope::AccountRead);
            let found = match feed.fetch(epoch) {
                Err(CatalogFetchError::Unauthorized) if renewed(&service, gateway.as_ref(), epoch, purpose, used) => {
                    feed.fetch(epoch)
                }
                found => found,
            };
            Box::new(move |_, _, effects| {
                effects.look_again(AccountEffect::CredentialsUsed(Some(held)));
                effects.raise(ModelsEffect::CatalogFetched(ticket, found));
                None
            })
        })
        .within(&[Scope::Account])
        .if_lost(move |_, _, effects| {
            effects.raise(ModelsEffect::CatalogFetched(ticket, Err(CatalogFetchError::Unavailable)));
        });
        if self.submit(fetch).is_err() {
            let (now, now_utc) = (self.kernel.clock.monotonic(), self.kernel.clock.now_utc());
            let result = Err(fetch_failure(CatalogFetchError::Unavailable));
            self.apply_models_event(ModelsEvent::PlatformCatalogFetched { ticket, now, now_utc, result });
        }
    }

    /// What the chat of `key` brings to the resolution of its model, with the default `settings` have. A message that
    /// came back brings the one it was sent with, which is who pays for it.
    pub(super) fn chat_choice(&self, key: &DraftKey, settings: &SettingsSnapshot) -> ChatChoice {
        let session = self.conversation.snapshot();
        let bound = session.next_model(key);
        let pick = session.picked_models.get(key).map(|p| (&p.model, p.variant.as_ref()));
        ChatChoice::for_chat(pick, bound, key.session.is_some(), saved_default(settings))
    }

    pub(super) fn window_models(&self, window: WindowId, settings: &SettingsSnapshot) -> ModelsSnapshot {
        let choice = match self.draft_key(window) {
            Some(key) => self.chat_choice(&key, settings),
            None => {
                let early: Option<ModelPick> =
                    self.windows.get(&window).and_then(|s| s.parts.models().early_pick.clone());
                let pick = early.as_ref().map(|p| (&p.model, p.variant.as_ref()));
                ChatChoice::for_chat(pick, None, false, saved_default(settings))
            }
        };
        self.models.snapshot_for(&choice)
    }

    fn choose_model(&mut self, window: WindowId, model: ModelKey) -> Result<(), HostError> {
        let settings = self.settings.shared_snapshot();
        let mut asked = match self.draft_key(window) {
            Some(key) => self.chat_choice(&key, &settings),
            None => ChatChoice { saved: Some(saved_default(&settings)), ..ChatChoice::default() },
        };
        asked.explicit = Some(model.clone());
        let variant = self.models.snapshot_for(&asked).variant;
        self.pick_model(window, ModelPick { model: model.clone(), variant });
        self.windows.show_picker(window, false);
        let store = self.models.app_state.clone();
        let keep = models_job(LaneName::Host, move || -> Settle<ModelsScope> {
            let kept = store.update(AppStateCommand::SetSelectedModel(Some(model)));
            Box::new(move |_, _, _| kept.err().map(HostError::AppState))
        });
        self.submit(keep.asked_in(window).across_engine()).map_err(HostError::from)
    }

    fn pick_model(&mut self, window: WindowId, pick: ModelPick) {
        if let Some(key) = self.draft_key(window) {
            if let Some(session) = &key.session {
                self.windows.redraw_chat(session);
            }
            self.conversation.pick_for_chat(key, pick);
        } else {
            self.own::<ModelsScope>().in_window(window, |p| p.early_pick = Some(pick));
        }
        self.windows.redraw(window);
    }

    pub(super) fn take_early_pick(&mut self, window: WindowId) {
        let Some(chat) = self.windows.get(&window).and_then(|state| state.chat.as_ref()) else { return };
        let key = DraftKey { window, workspace: chat.workspace.clone(), session: None };
        if let Some(pick) = self.own::<ModelsScope>().window(window).and_then(|part| part.early_pick.take()) {
            self.conversation.pick_for_chat(key, pick);
        }
    }

    pub(super) fn sync_provider_keys(&mut self) {
        if !self.start.account_known() {
            return;
        }
        let Some(account) = self.account.service() else { return };
        self.models.keys = account.byok_status();
        if self.server.engine().is_some() {
            let configured = self.models.keys.configured.clone();
            self.models.apply(ModelsCommand::ConfiguredByokChanged(configured)).ok();
        }
    }

    fn sync_custom_credentials_only(&mut self) {
        let keyed = self.account.keyed_services().into_iter().map(|at| (at.provider, at.address)).collect();
        self.models.sync_custom_credentials(&keyed);
    }

    pub(super) fn sync_custom_credentials(&mut self) {
        self.sync_custom_credentials_only();
        if self.start.account_known() {
            self.forget_loose_keys();
        }
    }

    fn wake_waiting_sends(&mut self, reset_answered: bool) {
        if reset_answered {
            self.conversation.models_changed();
        }
        if self.models.is_known() {
            self.follow_waiting_sends();
        }
    }

    fn sync_keys_to_models(&mut self, push_to_engine: bool) {
        self.sync_provider_keys();
        self.sync_custom_credentials_only();
        if let Some(engine) = self.server.engine() {
            engine.refresh_models();
        }
        if push_to_engine {
            self.hand_over_keys();
        }
        self.own::<ModelsScope>().redraw_viewers();
        self.wake_waiting_sends(true);
    }

    pub(super) fn save_provider_key(&mut self, window: WindowId, seen: Option<FormSeen>) -> Result<(), HostError> {
        let Some(form) = self.own::<ModelsScope>().form(window).cloned().filter(|form| form.saving.is_none()) else {
            return Ok(());
        };
        if seen.is_some_and(|seen| seen != form.seen) {
            self.windows.redraw(window);
            return Ok(());
        }
        let Some(provider) = form.built_in.clone() else { return Ok(()) };
        let Some(api_key) = models_binding::typed_key(&form) else {
            return Err(self.own::<ModelsScope>().refuse_form(window, CustomProviderField::ApiKey));
        };
        let seq = self.kernel.submitted;
        self.edit_provider_key(
            KeyEdit { window, provider: provider.clone(), save: Some(seq) },
            codepuppy_account::Command::SetByokKey { provider, api_key },
        )?;
        if let Some(form) = self.own::<ModelsScope>().form_mut(window) {
            (form.saving, form.problem) = (Some(seq), None);
        }
        Ok(())
    }

    pub(super) fn remove_provider_key(&mut self, window: WindowId, provider: ProviderId) -> Result<(), HostError> {
        self.edit_provider_key(
            KeyEdit { window, provider: provider.clone(), save: None },
            codepuppy_account::Command::RemoveByokKey { provider },
        )
    }

    fn edit_provider_key(&mut self, edit: KeyEdit, command: codepuppy_account::Command) -> Result<(), HostError> {
        let service = self.account.service().cloned().ok_or(HostError::AccountUnavailable)?;
        let (window, unheard) = (edit.window, edit.clone());
        let store = models_job(LaneName::Account, move || -> Settle<ModelsScope> {
            let stored = service.apply(command).map(|_| ()).map_err(HostError::Account);
            Box::new(move |_, _, effects| {
                effects.look_again(ModelsEffect::KeyEdited { edit, stored });
                None
            })
        })
        .asked_in(window)
        .if_lost(move |_, _, effects| {
            effects.look_again(ModelsEffect::KeyEdited { edit: unheard, stored: Err(HostError::Interrupted) });
        });
        Ok(self.submit(store.for_its_account())?)
    }

    fn provider_key_edited(&mut self, edit: &KeyEdit, ended: Result<(), HostError>) -> Result<(), HostError> {
        if ended.is_ok() {
            self.own::<ModelsScope>().forget_tests(&edit.provider);
        }
        self.sync_keys_to_models(true);
        if let Some(part) = self.own::<ModelsScope>().window(edit.window) {
            part.form = CustomProviderForm::finish_key_save(
                part.form.take(),
                &edit.provider,
                edit.save,
                ended.as_ref().err().map(problem_after),
            );
        }
        if ended.is_err() || self.windows.get(&edit.window).is_some_and(|s| s.shows(Surface::Models)) {
            self.windows.redraw(edit.window);
        }
        if ended.is_ok() && edit.save.is_some() {
            self.register_own_models(edit.window);
        }
        ended
    }

    fn hand_over_keys(&mut self) {
        if self.server.interactive().is_some()
            && let Some(engine) = self.server.engine().cloned()
        {
            self.submit(models_job(LaneName::Engine, move || {
                engine.push_credentials(EnginePurpose::Interactive, Duration::ZERO);
                nothing::<ModelsScope>()
            }))
            .ok();
        }
    }

    pub(super) fn submit_custom_edit(
        &mut self,
        window: Option<WindowId>,
        edit: CustomProviderEdit,
    ) -> Result<(), HostError> {
        let known = self.models.latest_custom_list().map_err(custom_refused)?;
        let _ = known.apply(edit.clone()).map_err(custom_refused)?;
        let removed = if let CustomProviderEdit::Remove(p) = &edit { Some(p.clone()) } else { None };
        let write = self.models.custom_write(move |stored| match edit {
            CustomProviderEdit::Remove(p) if !stored.contains(&p) => Ok(stored.clone()),
            CustomProviderEdit::Replace(typed) => stored.with(known.get(&typed.provider_id), typed),
            edit => stored.apply(edit),
        });
        let unheard_of = removed.clone();
        let save = models_job(LaneName::Host, move || -> Settle<ModelsScope> {
            let written = write();
            Box::new(move |_, _, effects| {
                effects.look_again(ModelsEffect::ListSaved { removed, written });
                effects.look_again(ModelsEffect::LooseKeys);
                None
            })
        })
        .asked_in(window)
        .lost_untold()
        .if_lost(move |_, _, effects| {
            effects.look_again(ModelsEffect::ListSaved { removed: unheard_of, written: unheard() });
            effects.look_again(ModelsEffect::LooseKeys);
        });
        self.submit(save)?;
        self.models.custom_error = None;
        self.models.begin_list_edit();
        Ok(())
    }

    pub(super) fn repair_endpoints(&mut self, window: WindowId) -> Result<(), HostError> {
        let (ticket, store) = (self.models.endpoints_restore_ticket(), self.models.endpoint_store.clone());
        let repair = models_job(LaneName::Host, move || -> Settle<ModelsScope> {
            let is_damaged = list_in(&store.read_document(), &BTreeSet::new()) == Err(CustomListState::Damaged);
            let aside = if is_damaged { store.set_aside() } else { Ok(()) };
            let custom = store.read_document();
            Box::new(move |_, _, effects| {
                effects.look_again(ModelsEffect::Restored((ticket, None), None, custom));
                aside.err().map(|e| HostError::CustomProvidersNotSaved(Some(CustomProvidersDocumentError::Storage(e))))
            })
        });
        Ok(self.submit(repair.asked_in(window))?)
    }

    pub(super) fn save_custom_form(&mut self, window: WindowId, seen: Option<FormSeen>) -> Result<(), HostError> {
        let (known, taken) = (self.models.latest_custom_list().unwrap_or_default(), self.models.taken_provider_ids());
        let mut own = self.own::<ModelsScope>();
        let Some(part) = own.window(window) else { return Ok(()) };
        let Some(form) = part.form.clone().filter(|form| form.saving.is_none()) else { return Ok(()) };
        if seen.is_some_and(|seen| seen != form.seen) {
            own.redraw(window);
            return Ok(());
        }
        let (read, draft) = (part.draft.read().cloned(), part.draft.clone());
        let typed = match models_binding::endpoint_in(&known, &taken, read.as_ref(), &form) {
            Ok(typed) => typed,
            Err(field) => return Err(own.refuse_form(window, field)),
        };
        let (service, typed_key) = (models_binding::place_of(&typed), models_binding::typed_key(&form));
        let (pending, move_from) = self.models.plan_service_save(
            form.editing.as_ref(),
            service.provider.clone(),
            service.address.clone(),
            typed_key.is_some(),
            &draft,
        );
        let move_from = move_from.map(|(provider, address)| ServiceAt { provider, address });
        let seq = self.kernel.submitted;
        let pressed_rev = self.own::<ModelsScope>().window(window).map_or(0, |open| {
            if let Some(f) = open.form.as_mut() {
                f.editing = Some(service.provider.clone());
                (f.saving, f.problem) = (Some(seq), None);
            }
            open.draft.begin_save(seq)
        });
        let (op, staged_key, changed_key) = (pending.op, pending.staged_key, pending.changed_key);
        let save = FormSave { window, seq, op, pressed_rev, typed, read, service, staged_key, changed_key };
        let begun = if staged_key {
            self.store_form_key(save.clone(), typed_key, move_from)
        } else {
            self.submit(self.models.form_write(save.clone()))
                .inspect(|_| self.models.custom_error = None)
                .map_err(HostError::from)
        };
        begun.or_else(|error| {
            let aborted = self.models.abort_unwritten_service_save(save.op);
            self.abort_staged_op(aborted);
            self.custom_form_ended(&save, Err(error))
        })
    }

    fn store_form_key(
        &mut self,
        save: FormSave,
        api_key: Option<Redacted<String>>,
        move_from: Option<ServiceAt>,
    ) -> Result<(), HostError> {
        let account = self.account.service().cloned().ok_or(HostError::AccountUnavailable)?;
        let (window, op, service, fingerprint) = (save.window, save.op, save.service.clone(), save.typed.pair_digest());
        let (boxed, lost) = (Box::new(save.clone()), Box::new(save));
        let store = models_job(LaneName::Account, move || -> Settle<ModelsScope> {
            let cmd = codepuppy_account::Command::StageServiceKey { op, service, fingerprint, api_key, move_from };
            let stored = account.apply(cmd).map(|_| ()).map_err(HostError::Account);
            Box::new(move |_, _, effects| {
                effects.settle(ModelsEffect::FormKeyed { save: boxed, stored });
                None
            })
        })
        .asked_in(window)
        .within(&[Scope::Account])
        .for_its_account()
        .if_lost(move |_, _, effects| {
            effects.settle(ModelsEffect::FormKeyed { save: lost, stored: Err(HostError::Interrupted) });
        });
        self.submit(store)?;
        Ok(())
    }

    fn custom_form_keyed(&mut self, save: FormSave, stored: Result<(), HostError>) -> Result<(), HostError> {
        if let Err(error) = stored {
            let aborted = self.models.abort_unwritten_service_save(save.op);
            self.abort_staged_op(aborted);
            return self.custom_form_ended(&save, Err(error));
        }
        let write = self.models.form_write(save);
        self.models.custom_error = None;
        self.go_on(write)
    }

    fn custom_form_written(&mut self, save: FormSave, (outcome, result): WrittenCustomList) -> Result<(), HostError> {
        let (models_out, settlement) = self.models.settle_service_save(save.op, outcome);
        self.carry_models_outcome(models_out).ok();
        if let Err(failure) = &result {
            self.models.custom_error = Some(failure.clone());
        }
        match settlement {
            ServiceKeySettlement::Commit { op, replaced_address, saved, .. } => {
                let replaced =
                    replaced_address.map(|address| ServiceAt { provider: save.service.provider.clone(), address });
                if let Some(account) = self.account.service().cloned() {
                    let ((b1, b2), (s1, s2)) =
                        ((Box::new(save.clone()), Box::new(save.clone())), (saved.clone(), saved.clone()));
                    let commit = models_job(LaneName::Account, move || -> Settle<ModelsScope> {
                        account.apply(codepuppy_account::Command::CommitStagedServiceKey { op, replaced }).ok();
                        Box::new(move |_, _, effects| {
                            effects.settle(ModelsEffect::FormCommitted { save: b1, saved: s1 });
                            None
                        })
                    })
                    .within(&[Scope::Root])
                    .if_lost(move |_, _, effects| effects.settle(ModelsEffect::FormCommitted { save: b2, saved: s2 }));
                    if self.go_on(commit).is_ok() {
                        return Ok(());
                    }
                }
                self.apply_models_event(ModelsEvent::ServicePairCommitted { saved });
                let ended = self.custom_form_ended(&save, Ok(()));
                self.forget_loose_keys();
                ended
            }
            ServiceKeySettlement::Abort { op } => {
                self.abort_staged_op(ServiceKeySettlement::Abort { op });
                self.custom_form_ended(&save, result)
            }
            ServiceKeySettlement::Reconcile | ServiceKeySettlement::None => {
                let ended = self.custom_form_ended(&save, result);
                self.forget_loose_keys();
                ended
            }
        }
    }

    fn abort_staged_op(&mut self, settlement: ServiceKeySettlement) {
        let ServiceKeySettlement::Abort { op } = settlement else { return };
        let Some(account) = self.account.service().cloned() else { return };
        self.submit(models_job(LaneName::Account, move || -> Settle<ModelsScope> {
            account.apply(codepuppy_account::Command::AbortStagedServiceKey { op }).ok();
            nothing()
        }))
        .ok();
    }

    fn custom_form_ended(&mut self, save: &FormSave, ended: Result<(), HostError>) -> Result<(), HostError> {
        self.sync_keys_to_models(ended.is_ok() && save.staged_key);
        let (provider, known) = (&save.service.provider, self.models.latest_custom_list().unwrap_or_default());
        let mut is_id_taken = false;
        if let Some(part) = self.own::<ModelsScope>().window(save.window) {
            part.draft.end_save(save.seq);
            part.form = part.form.take().filter(|f| ended.is_err() || !f.is_saving(None, save.seq));
            if ended.is_ok()
                && part.form.is_some()
                && let Some(now) = known.get(provider)
            {
                part.on_own_save_committed(now, save.pressed_rev);
            }
            if let (Err(error), Some(form)) = (&ended, part.form.as_mut()) {
                if let HostError::CustomProvidersNotSaved(None) = error {
                    part.draft.set_read(known.get(provider).cloned());
                }
                let clashed = match error {
                    HostError::Models(ModelsError::CustomProvider(CustomProviderError::Changed(c)))
                        if form.is_saving(None, save.seq) =>
                    {
                        part.draft.set_read(c.stored.clone());
                        Some(models_binding::form_of(&c.typed))
                    }
                    _ => None,
                };
                let is_dup = matches!(
                    error,
                    HostError::Models(ModelsError::CustomProvider(CustomProviderError::DuplicateProvider(_)))
                );
                is_id_taken = form.fail_custom_save(
                    save.seq,
                    problem_after(error),
                    clashed,
                    is_dup,
                    part.draft.read().is_some(),
                    provider,
                );
                part.sync_dirty();
            }
        }
        if ended.is_err() || self.windows.get(&save.window).is_some_and(|s| s.shows(Surface::Models)) {
            self.windows.redraw(save.window);
        }
        if is_id_taken {
            return self.save_custom_form(save.window, None);
        }
        if ended.is_ok() {
            if save.changed_key {
                self.own::<ModelsScope>().mark_forms_behind(provider, save.window);
            }
            self.own::<ModelsScope>().forget_tests(provider);
            self.models.registers = Some(save.window);
        }
        ended
    }

    fn forget_loose_keys(&mut self) {
        let Some(active) = self.models.active_service_keys() else {
            return self.register_when_due();
        };
        let Some(service) = self.account.service().cloned().filter(|s| s.needs_service_reconcile(&active)) else {
            return self.register_when_due();
        };
        let window = self.models.registers.or_else(|| self.windows.newest());
        let forget = models_job(LaneName::Account, move || -> Settle<ModelsScope> {
            let before_rev = service.byok_status().revision;
            let gone = service.apply(codepuppy_account::Command::ReconcileServiceKeys(active));
            let changed = service.byok_status().revision != before_rev;
            Box::new(move |_, _, effects| {
                effects.look_again(ModelsEffect::KeysChanged { changed, register: true });
                gone.err().map(HostError::Account)
            })
        })
        .asked_in(window)
        .if_lost(|_, _, effects| effects.look_again(ModelsEffect::KeysChanged { changed: false, register: true }));
        if let (Err(error), Some(window)) = (self.submit(forget), window) {
            self.windows.tell(window, error.into());
            self.register_when_due();
        }
    }

    pub(super) fn register_when_due(&mut self) {
        if let Some(window) = self.models.registers.take() {
            self.register_own_models(window);
        }
    }

    fn engine_at_work(&self) -> bool {
        let turns = self.server.engine().is_some_and(|engine| !engine.running_turns().is_empty());
        let lanes = &self.kernel.lanes;
        let sends = std::iter::once(&lanes.prompt).chain(&lanes.command).any(|lane| lane.pending() > 0);
        turns || sends || self.conversation.is_starting()
    }

    pub(super) fn retire_outdated_engine(&self) {
        if let Some(engine) = self.server.engine().filter(|_| !self.engine_at_work()) {
            engine.renew_for_files();
        }
    }

    fn register_own_models(&mut self, window: WindowId) {
        if self.may_begin().is_err() {
            self.models.registers = Some(window);
            return;
        }
        let Some(engine) = self.server.engine().cloned().filter(|_| !self.engine_at_work()) else { return };
        self.retire_outdated_engine();
        let demand = EngineDemand { subject: "models.register", ..DISCOVERY };
        let register = models_job(LaneName::Engine, move || -> Settle<ModelsScope> {
            let started = engine.request_blocking(LeaseOwner::Application, demand).map(|held| engine.give_back(held));
            Box::new(move |_, _, _| started.err().map(|error| not_started(&error)))
        });
        self.submit(register.asked_in(window)).ok();
    }

    pub(super) fn toggle_custom(
        &mut self,
        window: Option<WindowId>,
        provider_id: ProviderId,
        enabled: bool,
    ) -> Result<(), HostError> {
        let changed = self.models.toggle_custom(provider_id.clone(), enabled)?;
        self.own::<ModelsScope>().redraw_viewers();
        let Some(before) = changed else { return Ok(()) };
        if let Err(error) = self.submit_switch(window, provider_id, enabled) {
            self.models.revert_switches(before);
            self.own::<ModelsScope>().redraw_viewers();
            return Err(error);
        }
        self.wake_waiting_sends(true);
        Ok(())
    }

    fn submit_switch(&mut self, window: Option<WindowId>, service: ProviderId, enabled: bool) -> Result<(), HostError> {
        let store = self.models.app_state.clone();
        let keep = models_job(LaneName::Host, move || -> Settle<ModelsScope> {
            let kept = store.update(AppStateCommand::SetServiceOff { service, is_off: !enabled });
            let off = kept.as_ref().ok().map(|state| state.services_off.clone()).or_else(|| switched_off(&store));
            Box::new(move |_, _, effects| {
                effects.settle(ModelsEffect::SwitchStored(off));
                kept.err().map(HostError::AppState)
            })
        })
        .asked_in(window)
        .across_engine()
        .if_lost(|_, _, effects| effects.settle(ModelsEffect::SwitchStored(None)));
        self.submit(keep).map_err(HostError::from)
    }

    fn settle_custom_save(&mut self, (outcome, result): WrittenCustomList) -> Result<(), HostError> {
        self.apply_models_event(ModelsEvent::CustomSaveSettled { outcome });
        if let Err(failure) = &result {
            self.models.custom_error = Some(failure.clone());
        }
        result
    }

    pub(super) fn load_custom_providers(&mut self) {
        let switches_off = switched_off(&self.models.app_state);
        self.kernel.diagnostics.frame().note_blocking();
        let ep_ticket = self.models.endpoints_restore_ticket();
        let document = list_in(&self.models.endpoint_store.read_document(), &self.account.keyed_services());
        self.apply_models_event(ModelsEvent::CustomEndpointsRestored { ticket: ep_ticket, switches_off, document });
        let ticket = self.models.stored_catalog_ticket();
        let (bytes, written_at) = read_stored_catalog(&catalog_path(self.data_clear.root(), LayoutKey::LiveModels));
        self.apply_models_event(ModelsEvent::StoredPlatformCatalogRead { ticket, bytes, written_at });
        self.sync_provider_keys();
        self.sync_custom_credentials();
        if let Some(engine) = self.server.engine().cloned() {
            let ticket = self.models.stored_models_ticket();
            let stored = Some(Box::new(engine.stored_models()));
            self.apply_models_event(ModelsEvent::StoredModelsRead { ticket, stored, last_used: None });
        }
    }

    pub(super) fn restore_stored_models(&mut self) {
        let (ticket, engine, left) =
            (self.models.stored_models_ticket(), self.server.engine().cloned(), self.models.app_state.clone());
        let read = models_job(LaneName::Host, move || -> Settle<ModelsScope> {
            let stored = engine.map(|engine| Box::new(engine.stored_models()));
            let last_used = left.read().ok().and_then(|document| document.state().window.selected_model);
            Box::new(move |_, _, effects| {
                effects.look_again(ModelsEffect::StoredModelsRead { ticket, stored, last_used });
                effects.look_again(ModelsEffect::WantProviders);
                None
            })
        });
        if self.queue(read).is_err() {
            let now = self.kernel.clock.monotonic();
            self.apply_models_event(ModelsEvent::BeginProviderList { now });
        }
    }

    fn keep_catalog_file(&mut self, key: LayoutKey, bytes: Vec<u8>, check_unchanged: bool) -> Result<(), HostError> {
        let (path, engine) = (catalog_path(self.data_clear.root(), key), self.server.engine().cloned());
        let keep = move || -> Settle<ModelsScope> {
            let same = !check_unchanged
                && matches!(codepuppy_storage::read_raw(&path), Ok(RawReadOutcome::Bytes(kept)) if kept == bytes);
            let ok =
                codepuppy_storage::write_durable(&path, &bytes, Confidentiality::Ordinary, &PlatformWriteHardening)
                    .is_ok();
            if let Some(engine) = engine.filter(|_| !same && ok) {
                engine.list_kept();
            }
            nothing()
        };
        let job = if check_unchanged {
            models_job(LaneName::Host, keep).within(&[Scope::Root]).lost_untold()
        } else {
            models_job(LaneName::Host, keep)
        };
        self.submit(job).map_err(HostError::from)
    }

    pub(super) fn models_known(&mut self) {
        if !self.models.is_known() {
            return;
        }
        if std::mem::take(&mut self.models.is_asked) {
            self.discover_models();
        }
        self.follow_waiting_sends();
    }

    fn discover_models(&mut self) {
        let is_known = self.models.is_known() && self.may_begin().is_ok();
        self.models.is_asked |= self.models.is_unknown() && !is_known;
        if self.models.is_unknown()
            && is_known
            && let Some(engine) = self.server.engine()
        {
            engine.prewarm(DISCOVERY).ok();
        }
    }

    pub(super) fn look_at_endpoints(&mut self) {
        let Some(ticket) = self.models.begin_endpoints_read() else { return };
        let store = self.models.endpoint_store.clone();
        let read = models_job(LaneName::Host, move || -> Settle<ModelsScope> {
            let custom = store.read_document();
            Box::new(move |_, _, effects| {
                effects.look_again(ModelsEffect::EndpointsRead { ticket, custom });
                None
            })
        });
        self.submit(read.within(&[Scope::Root])).ok();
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
            self.conversation.snapshot(),
            key.as_ref(),
            followup(settings),
            state.summary.picker_open,
            state.parts.conversation().preedit(key.as_ref()).map(str::to_owned),
            match self.waiting_send(window) {
                Some(true) => Some(SendNotice::Follows),
                Some(false) => Some(SendNotice::Held),
                None => self.stopped_send(window, models),
            },
        );
        props.picker = state.summary.picker_open.then(|| feature_models::PickerProps {
            byok_providers: self.models.byok_rows(self.start.account_known()),
            form: state.parts.models().form.clone(),
            is_custom_damaged: self.models.custom_list() == CustomListState::Damaged,
            ..models_binding::picker_props(models, &state.parts.models().picker_query)
        });
        props
    }

    pub(super) fn stopped_send(&self, window: WindowId, models: &ModelsSnapshot) -> Option<SendNotice> {
        match self.conversation.unsent(&self.draft_key(window)?)? {
            Unsent::Stopped(SendNotice::Blocked(reason)) if models.send_block != Some(*reason) => None,
            Unsent::Stopped(notice) => Some(*notice),
            Unsent::Refused(_) => None,
        }
    }
}

pub(super) fn saved_default(settings: &SettingsSnapshot) -> SavedDefault {
    settings.ui.as_ref().and_then(|ui| codepuppy_models::saved_default(&ui.value.models))
}

impl DesktopHost {
    pub fn refresh_models(&self) -> Result<ModelsSnapshot, ModelsError> {
        let mut core = self.core.borrow_mut();
        core.own::<ModelsScope>().redraw_viewers();
        core.models.refresh().cloned()
    }

    pub fn replace_registration(&self, source: Box<dyn RegistrationSource>) -> Result<ModelsSnapshot, ModelsError> {
        let mut core = self.core.borrow_mut();
        core.own::<ModelsScope>().redraw_viewers();
        let source: Arc<dyn RegistrationSource> = Arc::from(source);
        core.models.registration = Arc::clone(&source);
        core.models.replace_source(Box::new(SharedRegistration(source))).cloned()
    }

    pub fn apply_platform_catalog_bytes(&self, bytes: &[u8]) -> Result<ModelsSnapshot, HostError> {
        let mut core = self.core.borrow_mut();
        let outcome = core.models.handle(ModelsEvent::PlatformCatalogApplied { bytes: bytes.to_vec() })?;
        core.carry_models_outcome(outcome)?;
        Ok(core.models.snapshot().clone())
    }

    pub fn models_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let mut stale = false;
        let action = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            let settings = core.settings.shared_snapshot();
            match state.pressed(|drawn| drawn.page.as_ref()) {
                Some(PresentedPage::Providers(drawn)) => feature_models::providers::intent_action(drawn, intent),
                Some(PresentedPage::Models(drawn)) => {
                    let act = feature_models::intent_action(drawn, intent);
                    stale = feature_models::is_stale_picker_save(drawn, state.parts.models().form(), act.as_ref());
                    act
                }
                _ if state.parts.models().shows_providers() => {
                    let models = core.window_models(window, &settings);
                    feature_models::providers::intent_action(&core.providers_props(state, &settings, &models), intent)
                }
                _ => {
                    let models = core.window_models(window, &settings);
                    feature_models::intent_action(&core.models_props(window, state, &settings, &models), intent)
                }
            }
        };
        if stale {
            self.core.borrow_mut().windows.redraw(window);
            return Ok(());
        }
        if let Some(action) = action {
            return self.models_action(window, action);
        }
        if let Some(Command::AccountSignIn | Command::SurfaceAccount) = intent.command() {
            self.set_surface(window, Surface::Account);
        }
        Ok(())
    }

    pub fn picker_action(&self, window: WindowId, action: PickerAction) -> Result<(), HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        if !core.windows.contains_key(&window) {
            return Err(HostError::UnknownWindow);
        }
        core.windows.redraw(window);
        match action {
            PickerAction::SetSearchQuery(q) => core.own::<ModelsScope>().in_window(window, |p| p.picker_query = q),
            PickerAction::Select(model) => core.choose_model(window, model)?,
            PickerAction::SelectVariant(variant) => {
                let settings = core.settings.shared_snapshot();
                if let Some(model) = core.window_models(window, &settings).chat_model().cloned() {
                    core.pick_model(window, ModelPick { model, variant });
                }
            }
            PickerAction::ToggleCustomProvider { provider_id, enabled } => {
                core.toggle_custom(Some(window), provider_id, enabled)?;
            }
            PickerAction::RemoveCustomProvider(provider_id) => {
                core.submit_custom_edit(Some(window), CustomProviderEdit::Remove(provider_id))?;
            }
            PickerAction::AddCustomProvider => {
                core.own::<ModelsScope>().in_window(window, |part| {
                    if part.form.as_ref().is_none_or(|form| form.built_in.is_some()) {
                        part.open_form(Some(CustomProviderForm::default()));
                    }
                });
                core.switch_surface(window, Surface::Models);
                core.windows.show_picker(window, true);
            }
            PickerAction::EditCustomProvider(id) => core.own::<ModelsScope>().edit_custom_form(window, &id)?,
            PickerAction::SetCustomProviderProtocol(p) => {
                core.own::<ModelsScope>().in_window(window, |w| w.set_protocol(p))
            }
            PickerAction::SaveCustomProvider => core.save_custom_form(window, None)?,
            PickerAction::CancelCustomProvider => core.own::<ModelsScope>().in_window(window, |w| w.open_form(None)),
            PickerAction::RepairCustomProviders => core.repair_endpoints(window)?,
            PickerAction::EditByokKey(provider) => {
                core.own::<ModelsScope>().in_window(window, |part| {
                    if part.form.as_ref().is_none_or(|form| form.built_in.as_ref() != Some(&provider)) {
                        part.open_form(Some(CustomProviderForm::for_key_of(provider)));
                    }
                });
            }
            PickerAction::SaveByokKey => core.save_provider_key(window, None)?,
            PickerAction::RemoveByokKey(provider) => core.edit_provider_key(
                KeyEdit { window, provider: provider.clone(), save: None },
                codepuppy_account::Command::RemoveByokKey { provider },
            )?,
        }
        Ok(())
    }

    pub fn edit_custom_providers(&self, edit: CustomProviderEdit) -> Result<ModelsSnapshot, HostError> {
        let mut core = self.core.borrow_mut();
        core.own::<ModelsScope>().redraw_viewers();
        core.finish_endpoints()?;
        match edit {
            CustomProviderEdit::SetEnabled { provider_id, enabled } => {
                core.toggle_custom(None, provider_id, enabled)?
            }
            CustomProviderEdit::SetCredential { .. } => return Err(custom_refused(CustomProviderError::NotLoaded)),
            edit => {
                core.submit_custom_edit(None, edit)?;
                core.finish_jobs();
                if let Some(error) = core.models.custom_error.clone() {
                    return Err(error);
                }
            }
        }
        Ok(core.models.snapshot().clone())
    }

    pub fn custom_providers_error(&self) -> Option<HostError> {
        self.core.borrow().models.custom_error.clone()
    }

    pub fn models_action(&self, window: WindowId, action: ModelsAction) -> Result<(), HostError> {
        let action = match action {
            ModelsAction::Picker(action) => return self.picker_action(window, action),
            ModelsAction::Providers(action) => return self.providers_action(window, action),
            other => other,
        };
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        if !core.windows.contains_key(&window) {
            return Err(HostError::UnknownWindow);
        }
        core.mark(StartupMilestone::InputReady);
        core.windows.redraw(window);
        match action {
            ModelsAction::TogglePicker => {
                let is_open = core.windows.get(&window).is_some_and(|state| state.summary.picks_model());
                core.windows.show_picker(window, !is_open);
                core.discover_models();
                return Ok(());
            }
            ModelsAction::Select(model) => return core.choose_model(window, model),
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
            ModelsAction::TogglePicker
            | ModelsAction::Select(_)
            | ModelsAction::Picker(_)
            | ModelsAction::Providers(_) => return Ok(()),
            ModelsAction::AppendDraft(typed) => {
                core.conversation.append_draft(&key, &typed)?;
                core.composer_typed(window);
                return Ok(());
            }
            ModelsAction::DeleteBackward => {
                core.conversation.delete_backward(&key)?;
                core.composer_typed(window);
                return Ok(());
            }
            ModelsAction::Reconcile => return core.submit_reconcile(window, key),
            ModelsAction::Send => followup(&settings),
            ModelsAction::SendWith(delivery) => delivery,
        };
        core.submit_prompt(None, key, directory, delivery)
    }

    pub fn custom_list(&self) -> CustomListState {
        self.core.borrow().models.custom_list()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::path::Path;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use codepuppy_account::{CredentialSealer, SealError};
    use codepuppy_automation::{EngineRefusal, StageRequest, StagedProbe};
    use codepuppy_contracts::entities::{ServerOwner, StagedPromptRef};
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_contracts::models::{
        EngineModelFacts, EngineModelRef, ModelId, ModelSource, PreflightBlockReason, SelectedInvalidReason,
        SendBlockReason,
    };
    use codepuppy_contracts::primitives::AmbiguousCause;
    use codepuppy_contracts::session::PromptAdmission;
    use codepuppy_models::resolve::ModelCatalog;
    use codepuppy_models::{EngineModelsSnapshot, ListFailure};
    use codepuppy_platform::{InMemoryMasterKeyStore, SystemBrowserOpener, SystemHttpClient};
    use codepuppy_session::{PromptReconcilePort, PromptTransportPort, ReconcileOutcome};
    use codepuppy_ui::host::{Env, Ime, Key, KeyEvent, Mods, Runtime};
    use codepuppy_workspace::{ClearLevel, ClearSubsystem};
    use serde_json::Value;

    use super::*;
    use crate::application::UserFiles;
    use crate::composition::account_link::AccountLink;
    use crate::composition::engine::{
        Aspect, EngineActivatorPort, EngineInstanceId, EngineLivePort, EngineRuntimePorts, EngineSite, EngineStart,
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
        /// No engine can be started, as if there were none: nothing it could say is known.
        is_away: AtomicBool,
        starts: AtomicUsize,
        stops: AtomicUsize,
        sent: Mutex<Vec<String>>,
        /// Which providers had a key each time a running engine was handed the credentials.
        handed: Mutex<Vec<Vec<String>>>,
        /// What each start read: the endpoint document and which keys there were.
        read: Mutex<Vec<StartRead>>,
    }

    struct StartRead {
        account_epoch: AccountEpoch,
        document: Option<Vec<u8>>,
        keys: ByokKeyStatus,
        service_keys: Vec<(ServiceAt, String)>,
        stopped: bool,
    }

    impl Engine {
        fn over(root: &Root, platform: &[&str]) -> Arc<Engine> {
            Arc::new(Engine {
                document: root.document_path(),
                platform: platform.iter().map(|model| reference(PLATFORM, model)).collect(),
                account: Mutex::default(),
                is_away: AtomicBool::new(false),
                starts: AtomicUsize::new(0),
                stops: AtomicUsize::new(0),
                sent: Mutex::default(),
                handed: Mutex::default(),
                read: Mutex::default(),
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

        /// Own services `(id, base_url, models, api_key)` actually registered and keyed on the currently active engine.
        fn registered_keyed_services(&self) -> Vec<(String, String, Vec<String>, String)> {
            let reads = self.read.lock().unwrap();
            let Some(last) = reads.last().filter(|r| !r.stopped) else { return Vec::new() };
            let Some(bytes) = last.document.as_deref() else { return Vec::new() };
            providers(bytes)
                .into_iter()
                .filter_map(|entry| {
                    let id = entry["id"].as_str()?.to_owned();
                    let url = entry["baseURL"].as_str()?.to_owned();
                    let models: Vec<String> =
                        entry["models"].as_array()?.iter().filter_map(|m| m.as_str().map(str::to_owned)).collect();
                    let key = last
                        .service_keys
                        .iter()
                        .find(|(at, _)| at.provider.as_str() == id && at.address == url)
                        .map(|(_, k)| k.clone())?;
                    Some((id, url, models, key))
                })
                .collect()
        }
    }

    impl EngineActivatorPort for Handle {
        fn engine_owner(&self) -> ServerOwner {
            ServerOwner::Managed
        }

        fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
            if self.0.is_away.load(Ordering::SeqCst) {
                return Err(StartFailure::clean("engine-exited"));
            }
            let instance = EngineInstanceId(self.0.starts.fetch_add(1, Ordering::SeqCst) as u64 + 1);
            let link = Arc::clone(&self.0.account.lock().unwrap());
            let keys = link.byok_status();
            let service_keys = link
                .model_access(start.account_epoch)
                .map(|a| a.service_keys.into_iter().map(|(at, k)| (at, k.expose_secret().clone())).collect())
                .unwrap_or_default();
            let doc = read(&self.0.document);
            self.0.read.lock().unwrap().push(StartRead {
                account_epoch: start.account_epoch,
                document: doc.clone(),
                keys,
                service_keys,
                stopped: false,
            });
            let mut models = self.0.platform.clone();
            for entry in doc.map_or_else(Vec::new, |bytes| providers(&bytes)) {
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

        fn deactivate_engine(&self, instance: EngineInstanceId, _: u32) -> StopReport {
            let mut reads = self.0.read.lock().unwrap();
            if let Some(read) = instance.0.checked_sub(1).and_then(|at| reads.get_mut(at as usize)) {
                read.stopped = true;
            }
            drop(reads);
            self.0.stops.fetch_add(1, Ordering::SeqCst);
            StopReport::Released
        }

        fn disconnect_engine(&self, _: EngineInstanceId) {}

        fn is_behind(&self, instance: EngineInstanceId, aspect: Aspect) -> bool {
            let started = self.0.read.lock().unwrap();
            let Some(StartRead { document, keys, .. }) =
                instance.0.checked_sub(1).and_then(|at| started.get(at as usize))
            else {
                return false;
            };
            match aspect {
                Aspect::Account => {
                    let now = self.0.account.lock().unwrap().byok_status();
                    (&keys.marks, &keys.services) != (&now.marks, &now.services)
                }
                Aspect::Files => {
                    let on_disk = match codepuppy_storage::read_raw(&self.0.document) {
                        Ok(RawReadOutcome::Bytes(bytes)) => Some(bytes),
                        _ => None,
                    };
                    *document != on_disk
                }
                Aspect::Folders | Aspect::Packages | Aspect::Projects => false,
            }
        }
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

        fn folder_viewed(&self, _: &CanonicalDirectory) -> bool {
            true
        }

        fn push_credentials(&self, _: std::time::Duration) -> codepuppy_engine::managed::RevisionDelivery {
            let link = Arc::clone(&self.0.account.lock().unwrap());
            self.0.handed.lock().unwrap().push(self.0.keyed());
            if let Some(last) = self.0.read.lock().unwrap().last_mut()
                && let Some(access) = link.model_access(last.account_epoch)
            {
                last.service_keys =
                    access.service_keys.into_iter().map(|(at, k)| (at, k.expose_secret().clone())).collect();
            }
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
        let sealed: Arc<dyn codepuppy_storage::CredentialSealer> = Arc::new(Reversible);
        let composition =
            compose_with_sealer(&root.layout(), &EngineStorageRoots::IsolatedUnderDataRoot, sealed.clone())
                .unwrap()
                .with_package_sealer(sealed);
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

    /// Nothing that was typed or answered there survives a clear of the data, and the window stays where it is.
    #[test]
    fn a_clear_leaves_a_window_on_the_page_of_the_providers() {
        let root = Root::new();
        let composition = compose(&root.layout(), &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let host = crate::desktop_host(&composition, None).unwrap();
        let window = host.open_window(Surface::Settings).window();
        let mut core = host.core.borrow_mut();
        core.show_providers(window);
        core.search_platform(window, "flash".to_owned());
        drop(core.own::<ModelsScope>().window(window).unwrap().forget());
        let page = core.windows.get(&window).unwrap().parts.models();
        assert_eq!((page.shows_providers(), page.platform_query()), (true, ""));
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
            self.host.core.borrow().windows.get(&self.window).unwrap().parts.models().form().cloned()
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
            self.host.window_models(self.window)
        }

        fn draft(&self) -> String {
            let core = self.host.core.borrow();
            let key = core.draft_key(self.window).unwrap();
            models_binding::draft_text(core.conversation.snapshot(), &key).to_owned()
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
        let keyed = host.account_service().unwrap().snapshot().byok_providers;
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
        let release = host.core.borrow_mut().hold_lane(LaneName::Host);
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
        let steps = [
            ("", "", Name),
            ("models/custom-id", "codepuppy", Id),
            ("models/custom-id", "-lab", Name),
            ("models/custom-name", "Lab", BaseUrl),
        ];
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
        let blocked = FormProblem::NotSaved(codepuppy_ui::Message::AppDataBlocked);
        assert_eq!((form.problem, form.editing.clone()), (Some(blocked), None));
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
        let locked = FormProblem::NotSaved(codepuppy_ui::Message::AppKeychainUnavailable);
        assert_eq!((form.problem, root.stored().len()), (Some(locked), 0), "no endpoint without its key");
        assert_eq!((form.id.as_str(), form.editing.clone()), ("my-lab", None));
        assert_eq!(form.api_key.expose_secret(), API_KEY);
        assert!(host.job_error(page.window).is_some() && !page.said.contains(API_KEY));
    }

    /// Each save adds to what is stored as it runs. One that failed is told, and takes none of those behind it
    /// away from the next one.
    #[test]
    fn a_save_that_fails_loses_nothing_of_the_saves_behind_it() {
        let root = Root::new();
        let host = start(&root, &Engine::over(&root, &[]), account(false, false, false), StartOrder::BeforeFirstFrame);
        let page = Page::open(&host);
        let add = |id: &str| {
            let entry = codepuppy_models::custom_providers::CustomProviderEntryV1 {
                provider_id: ProviderId::new(id).unwrap(),
                display_name: id.to_owned(),
                protocol: codepuppy_models::catalog_wire::ProviderProtocol::OpenAiCompatible,
                base_url: String::from("https://lab.example.com/v1"),
                models: vec![codepuppy_models::custom_providers::CustomModelEntryV1 {
                    id: ModelId::new("lab-large").unwrap(),
                    image_input: false,
                }],
                enabled: true,
                has_credential: false,
            };
            let mut core = host.core.borrow_mut();
            core.submit_custom_edit(Some(page.window), CustomProviderEdit::Add(entry)).unwrap();
        };
        let hold = || host.core.borrow_mut().hold_lane(LaneName::Host);
        write(&root.document_path().join("in-the-way"), b"");
        let first = hold();
        add("lab-a");
        let second = hold();
        add("lab-b");
        drop(first);
        // The second hold is what the lane is at: the first save failed, and the next one was not begun.
        while host.job_error(page.window).is_none() {
            host.poll_background();
        }
        root.clear();
        add("lab-c");
        drop(second);
        host.flush_background();
        let stored: Vec<String> = root.stored().iter().map(|entry| entry["id"].as_str().unwrap().to_owned()).collect();
        assert_eq!(stored, ["lab-b", "lab-c"], "what is told not to be stored is not");
        assert_eq!(page.models().custom_providers.unwrap().entries().len(), 2);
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
        assert!(!host.core.borrow().server.engine().unwrap().running_turns().is_empty());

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
        let sessions = host.core.borrow().server.engine().unwrap().running_turns();
        let running = host.core.borrow().server.engine().unwrap().running_generation().unwrap();
        for session in sessions {
            host.core.borrow().server.engine().unwrap().turn_ended_in(&session, running);
        }
        page.press("models/picker-option-custom");
        page.type_into(feature_models::DRAFT_KEY, "再来");
        host.models_action(page.window, ModelsAction::Send).unwrap();
        page.settle();
        assert_eq!((engine.starts(), engine.stops.load(Ordering::SeqCst)), (2, 1));
        assert_eq!(*engine.sent.lock().unwrap(), [PLATFORM, "my-lab"], "one press sent it there");
        assert_eq!(host.draft(page.window), "");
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
        host.core.borrow().server.engine().cloned().unwrap()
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
        let release = host.core.borrow_mut().hold_lane(LaneName::Account);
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
        let locked = FormProblem::NotSaved(codepuppy_ui::Message::AppKeychainUnavailable);
        assert_eq!((form.problem, form.saving), (Some(locked), None));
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
            engine.is_away.store(true, Ordering::SeqCst);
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
                environment_keys: Vec::new(),
                user_files: UserFiles::default(),
                system: crate::application::system::SystemPorts::default(),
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
        engine.is_away.store(true, Ordering::SeqCst);
        let host = run();
        let mut page = Page::open(&host);
        host.core.borrow_mut().windows.get_mut(&page.window).unwrap().summary.picker_open = true;
        page.settle();
        assert_eq!(listed(&page, "models/byok-configured"), ["deepseek"]);
        assert_eq!(row(&page, &model_key(ModelSource::Byok, BYOK, "deepseek-v4-pro")), Some(None));
        assert_eq!(engine.starts(), earlier, "no engine had to say it");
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
        engine.is_away.store(true, Ordering::SeqCst);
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
        let release = host.core.borrow_mut().hold_lane(LaneName::Host);
        let shell = host.open_window(Surface::Models);
        let window = shell.window();
        let mut rt = shell.headless((960.0, 4000.0), Env::new(false, 2.0));
        rt.frame(0.0);
        host.schedule_l2_restore();
        let direct = |host: &DesktopHost| {
            let choices = host.window_models(window).choices;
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
            ..CatalogFacts::default()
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

    /// What the page of the providers offers as the model of new chats.
    fn settings_list(page: &Page) -> Vec<String> {
        let core = page.host.core.borrow();
        let settings = core.settings.shared_snapshot();
        let props = core.providers_props(core.windows.get(&page.window).unwrap(), &settings, &page.models());
        props.new_chat.options.into_iter().map(|option| option.reference).collect()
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
        let (choices, facts) = (page.models().choices, host.core.borrow().models.service.catalog_facts().clone());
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
            assert_eq!(host.core.borrow().models.service.catalog_facts(), &facts, "{order:?}");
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
        let before = (host.core.borrow().models.service.catalog_facts().clone(), host.models_snapshot());
        for bytes in [v3.as_slice(), b"{}", b"", b"\xff\xfe"] {
            let refused = Err(HostError::Models(ModelsError::Catalog(CatalogError::Invalid)));
            assert_eq!(host.apply_platform_catalog_bytes(bytes), refused);
            host.flush_background();
            assert_eq!((host.core.borrow().models.service.catalog_facts().clone(), host.models_snapshot()), before);
            assert_eq!(read(&root.catalog_path()).unwrap(), catalog_bytes(&["glm-5.3"]));
        }
        drop(host);

        write(&root.catalog_path(), &v3);
        for order in [StartOrder::BeforeFirstFrame, StartOrder::AfterFirstFrame] {
            let host = start(&root, &engine, known.clone(), order);
            let page = Page::open(&host);
            assert_eq!(host.core.borrow().models.service.catalog_facts(), &CatalogFacts::default(), "{order:?}");
            assert!(page.shows("models/picker"));
        }
        assert_eq!(read(&root.catalog_path()).unwrap(), v3, "the file is left as it is");
    }

    /// `catalog-problem-watcher.tsx`: it is a problem only as long as there is none at all.
    #[test]
    fn only_a_platform_without_any_catalog_is_a_problem_and_the_first_that_comes_solves_it() {
        let root = Root::new();
        let engine = Engine::over(&root, &["glm-5.3"]);
        let host = start(&root, &engine, account(true, true, true), StartOrder::BeforeFirstFrame);
        let happens = |found: Result<Vec<u8>, CatalogFetchError>| {
            let mut core = host.core.borrow_mut();
            let epoch = core.account.epoch();
            let ticket = core.models.service.ensure_platform_ticket(epoch);
            core.models_effect(ModelsEffect::CatalogFetched(ticket, found)).unwrap();
            core.without_catalog()
        };
        assert_eq!(happens(Err(CatalogFetchError::Unreachable)), Some(ListFailure::Network));
        assert_eq!(happens(Ok(b"{}".to_vec())), Some(ListFailure::NeedsUpdate));
        assert_eq!(happens(Ok(catalog_bytes(&["glm-5.3"]))), None);
        assert_eq!(happens(Err(CatalogFetchError::Unavailable)), None, "the kept one is used");
        assert_eq!(happens(Ok(b"{}".to_vec())), None);
    }

    #[test]
    fn a_catalog_that_arrived_is_not_replaced_by_the_kept_one_read_late() {
        let root = Root::new();
        write(&root.catalog_path(), &catalog_bytes(&["glm-5.3"]));
        let engine = Engine::over(&root, &["glm-5.3"]);
        let host = start(&root, &engine, account(true, true, true), StartOrder::BeforeFirstFrame);
        {
            let mut core = host.core.borrow_mut();
            let cat = core.models.stored_catalog_ticket();
            let job = core.models.stored_catalog_job(core.data_clear.root(), cat);
            core.queue(job).unwrap();
        }
        host.apply_platform_catalog_bytes(&catalog_bytes(&["qwen4-max"])).unwrap();
        host.flush_background();
        let catalog = host.core.borrow().models.service.catalog_facts().catalog.clone().unwrap();
        let ids: Vec<&str> = catalog.platform_models.iter().map(|model| model.id.as_str()).collect();
        assert_eq!(ids, ["qwen4-max"]);
    }

    #[test]
    fn a_model_or_switch_save_failure_is_still_reported_after_engine_replacement() {
        let root = Root::new();
        let engine = Engine::over(&root, &["glm-5.3"]);
        let host = start(&root, &engine, account(true, true, true), StartOrder::BeforeFirstFrame);
        let entry = codepuppy_models::custom_providers::CustomProviderEntryV1 {
            provider_id: ProviderId::new("lab").unwrap(),
            display_name: String::from("Lab"),
            protocol: codepuppy_models::catalog_wire::ProviderProtocol::OpenAiCompatible,
            base_url: String::from("https://lab.example.com/v1"),
            models: vec![codepuppy_models::custom_providers::CustomModelEntryV1 {
                id: ModelId::new("lab-large").unwrap(),
                image_input: false,
            }],
            enabled: true,
            has_credential: false,
        };
        host.edit_custom_providers(CustomProviderEdit::Add(entry)).unwrap();

        let app_path = root.0.join(codepuppy_storage::relative_path(LayoutKey::App));
        write(&app_path, b"{not valid json");
        let expected = Some(HostError::AppState(AppStateWriteError::Corrupt));

        // 1. Model choice write fails after the engine generation advances: the original window hears of it.
        let mut page = Page::open(&host);
        let release = host.core.borrow_mut().hold_lane(LaneName::Host);
        let model = model_key(ModelSource::Platform, PLATFORM, "glm-5.3");
        host.models_action(page.window, ModelsAction::Select(model.clone())).unwrap();
        let next_gen = EngineGeneration::new(host.core.borrow().server.generation().get() + 1);
        host.session_stream_reconnected(next_gen);
        drop(release);
        page.settle();
        assert_eq!(host.job_error(page.window), expected, "model choice failure survives engine replacement");

        // 2. Service switch write fails after the engine generation advances: the original window hears of it.
        let mut page2 = Page::open(&host);
        let release = host.core.borrow_mut().hold_lane(LaneName::Host);
        host.picker_action(
            page2.window,
            PickerAction::ToggleCustomProvider { provider_id: ProviderId::new("lab").unwrap(), enabled: false },
        )
        .unwrap();
        let next_gen = EngineGeneration::new(host.core.borrow().server.generation().get() + 1);
        host.session_stream_reconnected(next_gen);
        drop(release);
        page2.settle();
        assert_eq!(host.job_error(page2.window), expected, "service switch failure survives engine replacement");

        // 3. An account change still suppresses stale failures.
        let mut page3 = Page::open(&host);
        let release = host.core.borrow_mut().hold_lane(LaneName::Host);
        host.models_action(page3.window, ModelsAction::Select(model)).unwrap();
        host.core.borrow_mut().account.set_epoch(AccountEpoch::new(99));
        drop(release);
        page3.settle();
        assert_eq!(host.job_error(page3.window), None, "account change still suppresses stale failure");
    }

    #[test]
    fn a6_forms_keep_touched_revisions_and_redraw_only_viewers() {
        use feature_models::providers::ProvidersAction;

        let root = Root::new();
        let engine = Engine::over(&root, &[]);
        let host = start(&root, &engine, account(false, false, true), StartOrder::BeforeFirstFrame);
        let lab = ProviderId::new("my-lab").unwrap();

        let mut p1 = Page::open(&host);
        p1.press("models/picker");
        p1.press("models/custom-add");
        p1.fill_in();
        p1.press("models/custom-save");

        let w2_shell = host.open_window(Surface::Models);
        let w2 = w2_shell.window();
        let mut rt2 = w2_shell.headless((960.0, 4000.0), Env::new(false, 2.0));
        host.core.borrow_mut().show_providers(w2);
        rt2.invalidate();
        rt2.frame(0.0);

        let w3_shell = host.open_window(Surface::Settings);
        let w3 = w3_shell.window();
        let mut rt3 = w3_shell.headless((960.0, 4000.0), Env::new(false, 2.0));
        rt3.invalidate();
        rt3.frame(0.0);

        host.core.borrow_mut().show_providers(p1.window);
        p1.settle();
        rt2.invalidate();
        rt2.frame(0.0);
        rt3.invalidate();
        rt3.frame(0.0);
        assert!(!host.is_stale(w2) && !host.is_stale(w3));

        // Window 1 opens Edit("my-lab"), touches Name and Images, and leaves Model untouched.
        host.providers_action(p1.window, ProvidersAction::Edit(lab.clone())).unwrap();
        host.core.borrow_mut().type_in_form(p1.window, CustomProviderField::Name, String::from("我的实验室二号"));
        host.providers_action(p1.window, ProvidersAction::SetImages(true)).unwrap();
        assert!(!host.is_stale(w3), "editing a form in w1 must not redraw Settings window w3");

        // Window 2 edits Name and Model, saves, and flips the switch: w1 and w2 redraw, w3 does not.
        host.providers_action(w2, ProvidersAction::Edit(lab.clone())).unwrap();
        host.core.borrow_mut().type_in_form(w2, CustomProviderField::Name, String::from("别人的实验室"));
        host.core.borrow_mut().type_in_form(w2, CustomProviderField::Model, String::from("lab-large, lab-small"));
        host.providers_action(w2, ProvidersAction::Save(FormSeen::default())).unwrap();
        host.flush_background();
        host.poll_background();

        let form1 = p1.form().unwrap();
        assert_eq!(form1.name, "我的实验室二号", "touched Name must not be overwritten");
        assert_eq!(
            form1.model, "lab-large, lab-small",
            "untouched Model must follow external update even when Images was touched"
        );

        p1.draw();
        rt2.invalidate();
        rt2.frame(0.0);
        rt3.invalidate();
        rt3.frame(0.0);
        assert!(!host.is_stale(w2) && !host.is_stale(w3));

        // Window 1 toggles the service switch on Providers page: w2 (viewer) becomes stale, w3 (Settings) stays clean.
        host.providers_action(p1.window, ProvidersAction::Switch { id: lab, is_on: false }).unwrap();
        host.flush_background();
        host.poll_background();
        assert!(host.is_stale(w2), "viewer window w2 must redraw when w1 switches a service");
        assert!(!host.is_stale(w3), "unrelated Settings window w3 must not redraw");
    }

    #[test]
    fn a6_address_and_key_stay_atomic_across_crash_between_stores() {
        use feature_models::providers::ProvidersAction;

        let root = Root::new();
        let engine = Engine::over(&root, &[]);
        let host = start(&root, &engine, account(false, false, true), StartOrder::BeforeFirstFrame);
        let lab = ProviderId::new("my-lab").unwrap();

        let mut p1 = Page::open(&host);
        p1.press("models/picker");
        p1.press("models/custom-add");
        p1.fill_in();
        p1.press("models/custom-save");
        assert_eq!(host.account_service().unwrap().byok_status().services.len(), 1);

        // Begin saving a new address + new key, let the key store finish on Account lane while Host lane is held, then crash.
        host.core.borrow_mut().show_providers(p1.window);
        host.providers_action(p1.window, ProvidersAction::Edit(lab)).unwrap();
        host.core.borrow_mut().type_in_form(
            p1.window,
            CustomProviderField::BaseUrl,
            String::from("https://moved.example.com/v1"),
        );
        host.core.borrow_mut().type_in_form(p1.window, CustomProviderField::ApiKey, String::from("sk-moved-9999"));
        let hold_host = host.core.borrow_mut().hold_lane(LaneName::Host);
        let seen = p1.form().unwrap().seen;
        host.providers_action(p1.window, ProvidersAction::Save(seen)).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while host.core.borrow().kernel.lanes.account.pending() > 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(host.account_service().unwrap().byok_status().services.len(), 1);
        // Simulate abrupt crash before custom_providers.json write executes: drop host before releasing hold_host.
        drop((p1, host));
        drop(hold_host);

        // Restart on the same data root: state BEFORE must be intact AND no orphan key left that nobody uses.
        let restarted = start(&root, &engine, account(false, false, true), StartOrder::BeforeFirstFrame);
        let mut p2 = Page::open(&restarted);
        p2.settle();
        assert_eq!(root.stored()[0]["baseURL"], serde_json::json!("https://lab.example.com/v1"));
        let services: Vec<_> = restarted
            .account_service()
            .unwrap()
            .byok_status()
            .services
            .keys()
            .map(|at| (at.provider.as_str().to_owned(), at.address.clone()))
            .collect();
        assert_eq!(
            services,
            vec![(String::from("my-lab"), String::from("https://lab.example.com/v1"))],
            "crash between stores must leave no unused service key"
        );
    }

    #[test]
    fn a6_late_or_wrong_account_refresh_changes_nothing() {
        let root = Root::new();
        let engine = Engine::over(&root, &["glm-5.3", "qwen4-max"]);
        let host = start(&root, &engine, account(true, true, true), StartOrder::BeforeFirstFrame);

        // 1. Late stored platform catalog read started before an account change must not populate the new account.
        write(&root.catalog_path(), &catalog_bytes(&["glm-5.3"]));
        let hold = host.core.borrow_mut().hold_lane(LaneName::Host);
        let epoch2 = AccountEpoch::new(2);
        {
            let mut core = host.core.borrow_mut();
            let cat = core.models.stored_catalog_ticket();
            let job = core.models.stored_catalog_job(core.data_clear.root(), cat);
            core.queue(job).unwrap();
        }
        host.core.borrow_mut().account.set_epoch(epoch2);
        host.account_facts_arrived(AccountFacts {
            epoch: epoch2,
            logged_in: false,
            account_usable: false,
            verified: true,
        })
        .unwrap();
        drop(hold);
        host.flush_background();
        host.poll_background();

        assert!(
            host.core.borrow().models.service.catalog_facts().platform_list.is_none(),
            "a late catalog restore from before an account change must not populate the signed-out account"
        );
    }

    #[test]
    fn a6_table_over_answer_orders_and_own_service_scenarios() {
        use codepuppy_ui::components::Checked;
        use feature_models::providers::ProvidersAction;

        #[derive(Clone, Copy, Debug)]
        enum AnswerOrder {
            Direct,
            Interleaved,
        }

        #[derive(Clone, Copy, Debug)]
        enum Scenario {
            OwnSaveOk,
            StoreFailed,
            KeyStoreLocked,
            CrashBetween,
            SecondWindowEditsSameService,
            ServiceDeletedMeanwhile,
            RefreshLate,
        }

        struct LockableSealer {
            locked: AtomicBool,
        }
        impl CredentialSealer for LockableSealer {
            fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, SealError> {
                if self.locked.load(Ordering::SeqCst) {
                    return Err(SealError::Unavailable);
                }
                Ok(plaintext.iter().map(|byte| byte ^ 0x5a).collect())
            }
            fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, SealError> {
                self.seal(sealed)
            }
        }

        #[inline(never)]
        fn start_with_sealer(
            root: &Root,
            engine: &Arc<Engine>,
            sealer: Arc<LockableSealer>,
            facts: AccountFacts,
            order: StartOrder,
        ) -> DesktopHost {
            let sealed: Arc<dyn codepuppy_storage::CredentialSealer> = sealer;
            let composition =
                compose_with_sealer(&root.layout(), &EngineStorageRoots::IsolatedUnderDataRoot, sealed.clone())
                    .unwrap()
                    .with_package_sealer(sealed);
            composition.desktop_host(config(root, facts, CatalogFacts::default()), environment(root, engine, order))
        }

        fn settle_all(host: &DesktopHost) {
            for _ in 0..4 {
                host.flush_background();
                host.poll_background();
            }
        }

        type RawDiskState = (Vec<(String, String, Vec<String>)>, Vec<(String, String, String)>, bool);

        /// Reads raw endpoint & credential files directly off disk BEFORE any host restart or cleanup runs.
        fn raw_disk_state(root: &Root, sealer: &Arc<LockableSealer>) -> RawDiskState {
            let raw_entries = match codepuppy_storage::read_raw(&root.document_path()) {
                Ok(RawReadOutcome::Bytes(bytes)) => providers(&bytes),
                _ => Vec::new(),
            };
            let endpoints = raw_entries
                .into_iter()
                .map(|entry| {
                    let id = entry["id"].as_str().unwrap().to_owned();
                    let url = entry["baseURL"].as_str().unwrap().to_owned();
                    let models =
                        entry["models"].as_array().unwrap().iter().map(|m| m.as_str().unwrap().to_owned()).collect();
                    (id, url, models)
                })
                .collect();
            let layout = codepuppy_storage::resolve_data_layout(&root.layout()).unwrap();
            let store = codepuppy_storage::CredentialFileStore::new(
                &layout,
                Arc::new(PlatformWriteHardening),
                Arc::clone(sealer) as Arc<dyn codepuppy_storage::CredentialSealer>,
            );
            let table = store.read_keys().unwrap();
            let has_staged = table.has_staged();
            let active_keys = table
                .services()
                .map(|(at, k)| (at.provider.as_str().to_owned(), at.address.clone(), k.expose_secret().clone()))
                .collect();
            (endpoints, active_keys, has_staged)
        }

        #[inline(never)]
        fn disk_keys_after_restart(root: &Root, sealer: &Arc<LockableSealer>) -> Vec<(String, String, String)> {
            let engine = Engine::over(root, &[]);
            let probe = start_with_sealer(
                root,
                &engine,
                Arc::clone(sealer),
                account(false, false, true),
                StartOrder::BeforeFirstFrame,
            );
            settle_all(&probe);
            drop(probe);
            let (_, active_keys, has_staged) = raw_disk_state(root, sealer);
            assert!(!has_staged, "restart must leave no staged credential residue");
            active_keys
        }

        fn window_form(host: &DesktopHost, window: WindowId) -> Option<CustomProviderForm> {
            host.core.borrow().windows.get(&window).unwrap().parts.models().form().cloned()
        }

        fn hold_quiet(host: &DesktopHost, lane: LaneName) -> std::sync::mpsc::Sender<()> {
            let (release, held) = std::sync::mpsc::channel();
            let job = models_job(lane, move || {
                held.recv_timeout(Duration::from_secs(10)).ok();
                nothing::<ModelsScope>()
            })
            .within(&[]);
            host.core.borrow_mut().queue(job).unwrap();
            release
        }

        /// Interleaves background answers by holding `Account` or `Host` while concurrent reads/refreshes are queued.
        fn hold_interleaved_answers(
            host: &DesktopHost,
            order: AnswerOrder,
        ) -> Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Sender<()>)> {
            match order {
                AnswerOrder::Direct => None,
                AnswerOrder::Interleaved => {
                    host.core.borrow_mut().look_at_endpoints();
                    host.core.borrow_mut().ask_for_lists();
                    let hold_account = hold_quiet(host, LaneName::Account);
                    let hold_host = hold_quiet(host, LaneName::Host);
                    Some((hold_account, hold_host))
                }
            }
        }

        fn has_outstanding_work(host: &DesktopHost) -> bool {
            host.pending_background_jobs() > 0 || host.pending_settings_writes() > 0 || host.pending_memory_jobs() > 0
        }

        /// Waits by exact count of outstanding work until all background lanes, settings writes, and memory
        /// jobs are idle, then draws `rt` and ensures the frame poll left no new work in flight.
        fn draw_when_idle(host: &DesktopHost, rt: &mut Runtime<WindowShell>) {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                while has_outstanding_work(host) && std::time::Instant::now() < deadline {
                    host.poll_background();
                    std::thread::yield_now();
                }
                rt.invalidate();
                rt.frame(0.0);
                if !has_outstanding_work(host) || std::time::Instant::now() >= deadline {
                    break;
                }
            }
        }

        fn drain_account_lane(host: &DesktopHost) {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while host.core.borrow().kernel.lanes.account.pending() > 0 && std::time::Instant::now() < deadline {
                host.poll_background();
                std::thread::yield_now();
            }
        }

        fn drain_non_engine_work(host: &DesktopHost) {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                host.poll_background();
                let busy = {
                    let mut core = host.core.borrow_mut();
                    LaneName::ALL
                        .into_iter()
                        .filter(|lane| *lane != LaneName::Engine)
                        .any(|lane| core.kernel.lane(lane).pending() > 0)
                } || host.pending_settings_writes() > 0
                    || host.pending_memory_jobs() > 0;
                if !busy || std::time::Instant::now() >= deadline {
                    break;
                }
                std::thread::yield_now();
            }
        }

        fn release_interleaved_answers(
            host: &DesktopHost,
            held: Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Sender<()>)>,
        ) {
            if let Some((hold_account, hold_host)) = held {
                // Release Account first while Host stays held, polling intermediate receipts before releasing Host.
                drop(hold_account);
                drain_account_lane(host);
                drop(hold_host);
            }
            settle_all(host);
        }

        const OLD_URL: &str = "https://lab.example.com/v1";
        const NEW_URL: &str = "https://moved.example.com/v1";
        const NEW_KEY: &str = "sk-moved-9999";

        let scenarios = [
            Scenario::OwnSaveOk,
            Scenario::StoreFailed,
            Scenario::KeyStoreLocked,
            Scenario::CrashBetween,
            Scenario::SecondWindowEditsSameService,
            Scenario::ServiceDeletedMeanwhile,
            Scenario::RefreshLate,
        ];

        std::thread::Builder::new()
            .name(String::from("a6-proof-table"))
            .stack_size(16 * 1024 * 1024)
            .spawn(move || {
                for order in [AnswerOrder::Direct, AnswerOrder::Interleaved] {
                    for scenario in scenarios {
                        let root = Root::new();
                        let engine = Engine::over(&root, &["glm-5.3", "qwen4-max"]);
                        let sealer = Arc::new(LockableSealer { locked: AtomicBool::new(false) });
                        let host = start_with_sealer(
                            &root,
                            &engine,
                            Arc::clone(&sealer),
                            account(true, true, true),
                            StartOrder::BeforeFirstFrame,
                        );
                        let lab = ProviderId::new("my-lab").unwrap();

                        // Seed initial own service ("my-lab", OLD_URL, API_KEY) and open viewer w2 + unrelated Settings w3.
                        let mut p1 = Page::open(&host);
                        p1.press("models/picker");
                        p1.press("models/custom-add");
                        p1.fill_in();
                        p1.press("models/custom-save");
                        settle_all(&host);

                        let w2_shell = host.open_window(Surface::Models);
                        let w2 = w2_shell.window();
                        let mut rt2 = w2_shell.headless((960.0, 4000.0), Env::new(false, 2.0));
                        host.core.borrow_mut().show_providers(w2);
                        host.core.borrow_mut().show_providers(p1.window);

                        let w3_shell = host.open_window(Surface::Settings);
                        let w3 = w3_shell.window();
                        let mut rt3 = w3_shell.headless((960.0, 4000.0), Env::new(false, 2.0));

                        settle_all(&host);
                        p1.settle();
                        draw_when_idle(&host, &mut rt2);
                        draw_when_idle(&host, &mut rt3);
                        assert!(!host.is_stale(w2) && !host.is_stale(w3), "{order:?} {scenario:?}");

                        match scenario {
                            Scenario::OwnSaveOk => {
                                host.providers_action(w2, ProvidersAction::Edit(lab.clone())).unwrap();
                                draw_when_idle(&host, &mut rt2);
                                draw_when_idle(&host, &mut rt3);

                                host.providers_action(p1.window, ProvidersAction::Edit(lab.clone())).unwrap();
                                host.core.borrow_mut().type_in_form(
                                    p1.window,
                                    CustomProviderField::BaseUrl,
                                    NEW_URL.to_owned(),
                                );
                                host.core.borrow_mut().type_in_form(
                                    p1.window,
                                    CustomProviderField::ApiKey,
                                    NEW_KEY.to_owned(),
                                );
                                let held = hold_interleaved_answers(&host, order);
                                let seen = p1.form().unwrap().seen;
                                host.providers_action(p1.window, ProvidersAction::Save(seen)).unwrap();
                                release_interleaved_answers(&host, held);

                                assert!(host.is_stale(w2), "{order:?} {scenario:?}");
                                draw_when_idle(&host, &mut rt2);
                                draw_when_idle(&host, &mut rt3);
                                host.providers_action(
                                    p1.window,
                                    ProvidersAction::Switch { id: lab.clone(), is_on: false },
                                )
                                .unwrap();
                                settle_all(&host);
                                assert!(host.is_stale(w2) && !host.is_stale(w3), "{order:?} {scenario:?}");
                                assert_eq!(
                                    engine.registered_keyed_services(),
                                    vec![(
                                        String::from("my-lab"),
                                        NEW_URL.to_owned(),
                                        vec![String::from("lab-large")],
                                        NEW_KEY.to_owned(),
                                    )],
                                    "engine {order:?} {scenario:?}"
                                );
                                let (raw_eps, raw_keys, has_staged) = raw_disk_state(&root, &sealer);
                                assert_eq!(
                                    (raw_eps, raw_keys.clone(), has_staged),
                                    (
                                        vec![(
                                            String::from("my-lab"),
                                            NEW_URL.to_owned(),
                                            vec![String::from("lab-large")],
                                        )],
                                        vec![(String::from("my-lab"), NEW_URL.to_owned(), NEW_KEY.to_owned())],
                                        false,
                                    ),
                                    "raw disk before restart {order:?} {scenario:?}"
                                );
                                assert_eq!(window_form(&host, p1.window), None, "form1 {order:?} {scenario:?}");
                                let f2 = window_form(&host, w2).unwrap();
                                assert_eq!(
                                    (f2.base_url.as_str(), f2.is_behind),
                                    (NEW_URL, true),
                                    "form2 {order:?} {scenario:?}"
                                );
                                drop((p1, rt2, rt3, host));
                                assert_eq!(
                                    disk_keys_after_restart(&root, &sealer),
                                    raw_keys,
                                    "disk after restart {order:?} {scenario:?}"
                                );
                            }
                            Scenario::StoreFailed => {
                                host.providers_action(w2, ProvidersAction::Edit(lab.clone())).unwrap();
                                host.providers_action(p1.window, ProvidersAction::Edit(lab)).unwrap();
                                host.core.borrow_mut().type_in_form(
                                    p1.window,
                                    CustomProviderField::BaseUrl,
                                    NEW_URL.to_owned(),
                                );
                                host.core.borrow_mut().type_in_form(
                                    p1.window,
                                    CustomProviderField::ApiKey,
                                    NEW_KEY.to_owned(),
                                );
                                host.core.borrow().models.endpoint_store().set_aside().unwrap();
                                write(&root.document_path().join("in-the-way"), b"");
                                let held = hold_interleaved_answers(&host, order);
                                let seen = p1.form().unwrap().seen;
                                host.providers_action(p1.window, ProvidersAction::Save(seen)).unwrap();
                                release_interleaved_answers(&host, held);

                                assert_eq!(
                                    engine.registered_keyed_services(),
                                    vec![(
                                        String::from("my-lab"),
                                        OLD_URL.to_owned(),
                                        vec![String::from("lab-large")],
                                        API_KEY.to_owned(),
                                    )],
                                    "engine rolled back {order:?} {scenario:?}"
                                );
                                assert_eq!(
                                    host.models_snapshot().custom_providers.unwrap().entries()[0].base_url,
                                    OLD_URL
                                );
                                let f1 = window_form(&host, p1.window).unwrap();
                                assert_eq!(
                                    (f1.base_url.as_str(), f1.api_key.expose_secret().as_str(), f1.problem),
                                    (NEW_URL, NEW_KEY, Some(FormProblem::NotSaved(Message::AppDataBlocked))),
                                    "form1 {order:?} {scenario:?}"
                                );
                                assert_eq!(window_form(&host, w2).unwrap().base_url, OLD_URL);
                                let (_, raw_keys, has_staged) = raw_disk_state(&root, &sealer);
                                assert_eq!(
                                    (raw_keys.clone(), has_staged),
                                    (vec![(String::from("my-lab"), OLD_URL.to_owned(), API_KEY.to_owned())], false),
                                    "raw disk before restart {order:?} {scenario:?}"
                                );
                                drop((p1, rt2, rt3, host));
                                assert_eq!(disk_keys_after_restart(&root, &sealer), raw_keys);
                            }
                            Scenario::KeyStoreLocked => {
                                host.providers_action(w2, ProvidersAction::Edit(lab.clone())).unwrap();
                                host.providers_action(p1.window, ProvidersAction::Edit(lab)).unwrap();
                                host.core.borrow_mut().type_in_form(
                                    p1.window,
                                    CustomProviderField::BaseUrl,
                                    NEW_URL.to_owned(),
                                );
                                // First attempt with blank key (moving existing key), second with typed NEW_KEY — both while locked.
                                for typed_key in ["", NEW_KEY] {
                                    host.core.borrow_mut().type_in_form(
                                        p1.window,
                                        CustomProviderField::ApiKey,
                                        typed_key.to_owned(),
                                    );
                                    sealer.locked.store(true, Ordering::SeqCst);
                                    let held = hold_interleaved_answers(&host, order);
                                    let seen = p1.form().unwrap().seen;
                                    host.providers_action(p1.window, ProvidersAction::Save(seen)).unwrap();
                                    release_interleaved_answers(&host, held);
                                    sealer.locked.store(false, Ordering::SeqCst);

                                    let f1 = window_form(&host, p1.window).unwrap();
                                    assert_eq!(
                                        (f1.base_url.as_str(), f1.problem),
                                        (NEW_URL, Some(FormProblem::NotSaved(Message::AppKeychainUnavailable))),
                                        "form1 {order:?} {scenario:?} key={typed_key}"
                                    );
                                }

                                assert_eq!(
                                    engine.registered_keyed_services(),
                                    vec![(
                                        String::from("my-lab"),
                                        OLD_URL.to_owned(),
                                        vec![String::from("lab-large")],
                                        API_KEY.to_owned(),
                                    )],
                                    "engine {order:?} {scenario:?}"
                                );
                                let (raw_eps, raw_keys, has_staged) = raw_disk_state(&root, &sealer);
                                assert_eq!(
                                    (raw_eps, raw_keys.clone(), has_staged),
                                    (
                                        vec![(
                                            String::from("my-lab"),
                                            OLD_URL.to_owned(),
                                            vec![String::from("lab-large")],
                                        )],
                                        vec![(String::from("my-lab"), OLD_URL.to_owned(), API_KEY.to_owned())],
                                        false,
                                    ),
                                    "raw disk before restart {order:?} {scenario:?}"
                                );
                                assert_eq!(window_form(&host, w2).unwrap().base_url, OLD_URL);
                                drop((p1, rt2, rt3, host));
                                assert_eq!(disk_keys_after_restart(&root, &sealer), raw_keys);
                            }
                            Scenario::CrashBetween => {
                                host.providers_action(p1.window, ProvidersAction::Edit(lab.clone())).unwrap();
                                // Test both URL+key move and same-URL models+key rotation crashing mid-flight.
                                let target_url = match order {
                                    AnswerOrder::Direct => NEW_URL,
                                    AnswerOrder::Interleaved => OLD_URL,
                                };
                                host.core.borrow_mut().type_in_form(
                                    p1.window,
                                    CustomProviderField::BaseUrl,
                                    target_url.to_owned(),
                                );
                                host.core.borrow_mut().type_in_form(
                                    p1.window,
                                    CustomProviderField::Model,
                                    String::from("lab-v2"),
                                );
                                host.core.borrow_mut().type_in_form(
                                    p1.window,
                                    CustomProviderField::ApiKey,
                                    NEW_KEY.to_owned(),
                                );
                                if matches!(order, AnswerOrder::Interleaved) {
                                    host.core.borrow_mut().look_at_endpoints();
                                }
                                let seen = p1.form().unwrap().seen;
                                host.providers_action(p1.window, ProvidersAction::Save(seen)).unwrap();
                                let account_gauge = host.core.borrow().kernel.lanes.account.gauge();
                                let host_gauge = host.core.borrow().kernel.lanes.host.gauge();
                                let deadline = std::time::Instant::now() + Duration::from_secs(5);
                                while {
                                    let (a, h) = (account_gauge.load(), host_gauge.load());
                                    a.waiting + a.running > 0 || h.waiting + h.running > 0
                                } && std::time::Instant::now() < deadline
                                {
                                    std::thread::yield_now();
                                }

                                // Inspect engine AND raw disk BEFORE restart cleans up!
                                assert_eq!(
                                    engine.registered_keyed_services(),
                                    vec![(
                                        String::from("my-lab"),
                                        OLD_URL.to_owned(),
                                        vec![String::from("lab-large")],
                                        API_KEY.to_owned(),
                                    )],
                                    "engine before crash {order:?}"
                                );
                                let (pre_eps, pre_keys, pre_staged) = raw_disk_state(&root, &sealer);
                                assert_eq!(
                                    (pre_eps, pre_keys, pre_staged),
                                    (
                                        vec![(
                                            String::from("my-lab"),
                                            OLD_URL.to_owned(),
                                            vec![String::from("lab-large")],
                                        )],
                                        vec![(String::from("my-lab"), OLD_URL.to_owned(), API_KEY.to_owned())],
                                        true,
                                    ),
                                    "raw disk BEFORE restart {order:?}"
                                );

                                drop((p1, rt2, rt3, host));

                                let engine2 = Engine::over(&root, &["glm-5.3", "qwen4-max"]);
                                let restarted = start_with_sealer(
                                    &root,
                                    &engine2,
                                    Arc::clone(&sealer),
                                    account(true, true, true),
                                    StartOrder::BeforeFirstFrame,
                                );
                                let mut pr = Page::open(&restarted);
                                pr.press("models/picker");
                                settle_all(&restarted);
                                restarted.core.borrow_mut().show_providers(pr.window);
                                pr.settle();
                                restarted.providers_action(pr.window, ProvidersAction::Edit(lab)).unwrap();

                                assert_eq!(
                                    engine2.registered_keyed_services(),
                                    vec![(
                                        String::from("my-lab"),
                                        OLD_URL.to_owned(),
                                        vec![String::from("lab-large")],
                                        API_KEY.to_owned(),
                                    )],
                                    "engine after crash {order:?}"
                                );
                                assert_eq!(window_form(&restarted, pr.window).unwrap().base_url, OLD_URL);
                                let (post_eps, post_keys, post_staged) = raw_disk_state(&root, &sealer);
                                assert_eq!(
                                    (post_eps, post_keys.clone(), post_staged),
                                    (
                                        vec![(
                                            String::from("my-lab"),
                                            OLD_URL.to_owned(),
                                            vec![String::from("lab-large")],
                                        )],
                                        vec![(String::from("my-lab"), OLD_URL.to_owned(), API_KEY.to_owned())],
                                        false,
                                    ),
                                    "raw disk AFTER restart {order:?}"
                                );
                                drop((pr, restarted));
                                assert_eq!(disk_keys_after_restart(&root, &sealer), post_keys);
                            }
                            Scenario::SecondWindowEditsSameService => {
                                host.providers_action(p1.window, ProvidersAction::Edit(lab.clone())).unwrap();
                                host.core.borrow_mut().type_in_form(
                                    p1.window,
                                    CustomProviderField::Name,
                                    String::from("我的实验室二号"),
                                );
                                host.providers_action(p1.window, ProvidersAction::SetImages(true)).unwrap();
                                // Hold the `WorkspaceScope::report_viewed_folders` (`LaneName::Engine`) answer back
                                // until the Settings window `w3` was drawn, then settle outstanding work by count
                                // before measuring `ModelsScope`'s own-service save.
                                let held_viewed = matches!(order, AnswerOrder::Interleaved).then(|| {
                                    let held = hold_quiet(&host, LaneName::Engine);
                                    host.core.borrow().workspace.service().views_unknown();
                                    held
                                });
                                rt3.invalidate();
                                rt3.frame(0.0);
                                drop(held_viewed);
                                draw_when_idle(&host, &mut rt3);

                                host.providers_action(w2, ProvidersAction::Edit(lab)).unwrap();
                                host.core.borrow_mut().type_in_form(
                                    w2,
                                    CustomProviderField::Name,
                                    String::from("二窗实验室"),
                                );
                                host.core.borrow_mut().type_in_form(
                                    w2,
                                    CustomProviderField::BaseUrl,
                                    NEW_URL.to_owned(),
                                );
                                host.core.borrow_mut().type_in_form(
                                    w2,
                                    CustomProviderField::Model,
                                    String::from("lab-large, lab-small"),
                                );
                                host.core.borrow_mut().type_in_form(
                                    w2,
                                    CustomProviderField::ApiKey,
                                    NEW_KEY.to_owned(),
                                );
                                let hold_engine = hold_quiet(&host, LaneName::Engine);
                                let held = hold_interleaved_answers(&host, order);
                                let seen2 = window_form(&host, w2).unwrap().seen;
                                host.providers_action(w2, ProvidersAction::Save(seen2)).unwrap();
                                if let Some((hold_account, hold_host)) = held {
                                    drop(hold_account);
                                    drain_account_lane(&host);
                                    drop(hold_host);
                                }
                                drain_non_engine_work(&host);

                                assert!(host.is_stale(p1.window), "viewer p1 must redraw {order:?}");
                                assert!(
                                    !host.is_stale(w3),
                                    "Settings window must not redraw {order:?}: {}",
                                    host.stale_facts(w3)
                                );
                                drop(hold_engine);
                                settle_all(&host);
                                assert_eq!(
                                    engine.registered_keyed_services(),
                                    vec![(
                                        String::from("my-lab"),
                                        NEW_URL.to_owned(),
                                        vec![String::from("lab-large"), String::from("lab-small")],
                                        NEW_KEY.to_owned(),
                                    )],
                                    "engine {order:?}"
                                );
                                assert_eq!(root.stored()[0]["name"], serde_json::json!("二窗实验室"));
                                assert_eq!(root.stored()[0]["baseURL"], serde_json::json!(NEW_URL));
                                assert_eq!(window_form(&host, w2), None);
                                let f1 = window_form(&host, p1.window).unwrap();
                                assert_eq!(
                                    (
                                        f1.name.as_str(),
                                        f1.base_url.as_str(),
                                        f1.model.as_str(),
                                        f1.images,
                                        f1.is_behind
                                    ),
                                    ("我的实验室二号", NEW_URL, "lab-large, lab-small", Checked::On, true),
                                    "form1 {order:?}"
                                );
                                // Blank key after seeing NEW_URL: first press surfaces the 3-way Name clash and rolls back staged key,
                                // second press confirms the clash and atomically moves NEW_KEY to a third address.
                                host.core.borrow_mut().type_in_form(
                                    p1.window,
                                    CustomProviderField::BaseUrl,
                                    String::from("https://third.example.com/v1"),
                                );
                                let seen = p1.form().unwrap().seen;
                                host.providers_action(p1.window, ProvidersAction::Save(seen)).unwrap();
                                settle_all(&host);
                                assert_eq!(
                                    window_form(&host, p1.window).and_then(|f| f.problem),
                                    Some(FormProblem::Changed(vec![feature_models::StoredPart::Name(String::from(
                                        "二窗实验室"
                                    ))])),
                                    "clash surfaced {order:?}"
                                );
                                assert_eq!(
                                    engine.registered_keyed_services(),
                                    vec![(
                                        String::from("my-lab"),
                                        NEW_URL.to_owned(),
                                        vec![String::from("lab-large"), String::from("lab-small")],
                                        NEW_KEY.to_owned()
                                    )],
                                    "clash rolled back staged key {order:?}"
                                );
                                let seen = p1.form().unwrap().seen;
                                host.providers_action(p1.window, ProvidersAction::Save(seen)).unwrap();
                                settle_all(&host);
                                assert_eq!(
                                    engine.registered_keyed_services(),
                                    vec![(
                                        String::from("my-lab"),
                                        String::from("https://third.example.com/v1"),
                                        vec![String::from("lab-large"), String::from("lab-small")],
                                        NEW_KEY.to_owned()
                                    )],
                                    "key moved along {order:?}"
                                );
                                let (raw_eps, raw_keys, has_staged) = raw_disk_state(&root, &sealer);
                                assert_eq!(
                                    (raw_eps.len(), raw_keys.clone(), has_staged),
                                    (
                                        1,
                                        vec![(
                                            String::from("my-lab"),
                                            String::from("https://third.example.com/v1"),
                                            NEW_KEY.to_owned(),
                                        )],
                                        false,
                                    ),
                                    "raw disk before restart {order:?}"
                                );
                                drop((p1, rt2, rt3, host));
                                assert_eq!(disk_keys_after_restart(&root, &sealer), raw_keys);
                            }
                            Scenario::ServiceDeletedMeanwhile => {
                                host.providers_action(p1.window, ProvidersAction::Edit(lab.clone())).unwrap();
                                host.core.borrow_mut().type_in_form(
                                    p1.window,
                                    CustomProviderField::Model,
                                    String::from("lab-next"),
                                );
                                host.core.borrow_mut().type_in_form(
                                    p1.window,
                                    CustomProviderField::ApiKey,
                                    NEW_KEY.to_owned(),
                                );

                                host.providers_action(w2, ProvidersAction::Remove(lab)).unwrap();
                                settle_all(&host);

                                let held = hold_interleaved_answers(&host, order);
                                let seen = p1.form().unwrap().seen;
                                host.providers_action(p1.window, ProvidersAction::Save(seen)).unwrap();
                                release_interleaved_answers(&host, held);

                                assert!(engine.registered_keyed_services().is_empty(), "engine has no key {order:?}");
                                let (raw_eps, raw_keys, has_staged) = raw_disk_state(&root, &sealer);
                                assert_eq!(
                                    (raw_eps, raw_keys, has_staged),
                                    (Vec::new(), Vec::new(), false),
                                    "raw disk before restart {order:?}"
                                );
                                let f1 = window_form(&host, p1.window).unwrap();
                                assert_eq!(
                                    (f1.editing, f1.id.as_str(), f1.model.as_str(), f1.problem),
                                    (None, "my-lab", "lab-next", Some(FormProblem::Changed(Vec::new()))),
                                    "form1 {order:?}"
                                );
                                assert_eq!(window_form(&host, w2), None);
                                drop((p1, rt2, rt3, host));
                                assert!(
                                    disk_keys_after_restart(&root, &sealer).is_empty(),
                                    "cold disk has no key {order:?}"
                                );
                            }
                            Scenario::RefreshLate => {
                                write(&root.catalog_path(), &catalog_bytes(&["glm-5.3"]));
                                let (stale_fetch, stale_provider, stale_reg, stale_read) = {
                                    let mut core = host.core.borrow_mut();
                                    let e1 = core.account.epoch();
                                    let pf = core.models.service.ensure_platform_ticket(e1);
                                    let pr = codepuppy_models::ProviderFetchTicket { seq: 999 };
                                    let rg = codepuppy_models::RegistrationTicket { epoch: e1, seen: 0 };
                                    let er = core.models.service.begin_endpoints_read().unwrap();
                                    (pf, pr, rg, er)
                                };
                                let old_doc = host.core.borrow().models.endpoint_store.read_document();

                                // Queue a disk catalog read before moving to epoch 2 + applying newer catalog + saving endpoint move.
                                let held = hold_interleaved_answers(&host, order);
                                {
                                    let mut core = host.core.borrow_mut();
                                    let cat = core.models.stored_catalog_ticket();
                                    let job = core.models.stored_catalog_job(core.data_clear.root(), cat);
                                    core.queue(job).unwrap();
                                }
                                let applied = host.account_service().unwrap().sign_out();
                                host.account_changed();
                                let epoch2 = applied.snapshot.epoch;
                                host.account_facts_arrived(AccountFacts {
                                    epoch: epoch2,
                                    logged_in: true,
                                    account_usable: true,
                                    verified: true,
                                })
                                .unwrap();
                                host.apply_platform_catalog_bytes(&catalog_bytes(&["qwen4-max"])).unwrap();

                                host.providers_action(p1.window, ProvidersAction::Edit(lab.clone())).unwrap();
                                host.core.borrow_mut().type_in_form(
                                    p1.window,
                                    CustomProviderField::BaseUrl,
                                    NEW_URL.to_owned(),
                                );
                                host.core.borrow_mut().type_in_form(
                                    p1.window,
                                    CustomProviderField::ApiKey,
                                    NEW_KEY.to_owned(),
                                );
                                let seen = p1.form().unwrap().seen;
                                host.providers_action(p1.window, ProvidersAction::Save(seen)).unwrap();
                                release_interleaved_answers(&host, held);

                                // Re-open form on NEW_URL and deliver every late refresh/read from before.
                                host.providers_action(p1.window, ProvidersAction::Edit(lab)).unwrap();
                                {
                                    let mut core = host.core.borrow_mut();
                                    core.models_effect(ModelsEffect::CatalogFetched(
                                        stale_fetch,
                                        Ok(catalog_bytes(&["glm-5.3"])),
                                    ))
                                    .unwrap();
                                    core.models_effect(ModelsEffect::ProvidersFetched(
                                        stale_provider,
                                        Err(CatalogFetchError::Unreachable),
                                    ))
                                    .unwrap();
                                    core.models_effect(ModelsEffect::RegistrationRead {
                                        ticket: stale_reg,
                                        found: Err(CatalogError::Unavailable),
                                    })
                                    .unwrap();
                                    core.models_effect(ModelsEffect::EndpointsRead {
                                        ticket: stale_read,
                                        custom: old_doc,
                                    })
                                    .unwrap();
                                }
                                settle_all(&host);

                                let ids: Vec<String> = host
                                    .core
                                    .borrow()
                                    .models
                                    .service
                                    .catalog_facts()
                                    .catalog
                                    .as_ref()
                                    .unwrap()
                                    .platform_models
                                    .iter()
                                    .map(|m| m.id.as_str().to_owned())
                                    .collect();
                                assert_eq!(ids, ["qwen4-max"], "catalog {order:?}");
                                assert_eq!(
                                    engine.registered_keyed_services(),
                                    vec![(
                                        String::from("my-lab"),
                                        NEW_URL.to_owned(),
                                        vec![String::from("lab-large")],
                                        NEW_KEY.to_owned(),
                                    )],
                                    "engine {order:?}"
                                );
                                let (raw_eps, raw_keys, has_staged) = raw_disk_state(&root, &sealer);
                                assert_eq!(
                                    (raw_eps, raw_keys.clone(), has_staged),
                                    (
                                        vec![(
                                            String::from("my-lab"),
                                            NEW_URL.to_owned(),
                                            vec![String::from("lab-large")],
                                        )],
                                        vec![(String::from("my-lab"), NEW_URL.to_owned(), NEW_KEY.to_owned())],
                                        false,
                                    ),
                                    "raw disk before restart {order:?}"
                                );
                                assert_eq!(read(&root.catalog_path()).unwrap(), catalog_bytes(&["qwen4-max"]));
                                assert_eq!(window_form(&host, p1.window).unwrap().base_url, NEW_URL, "form1 {order:?}");
                                drop((p1, rt2, rt3, host));
                                assert_eq!(disk_keys_after_restart(&root, &sealer), raw_keys);
                            }
                        }
                    }
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }

    struct TestLockableSealer {
        locked: AtomicBool,
    }

    impl CredentialSealer for TestLockableSealer {
        fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, SealError> {
            if self.locked.load(Ordering::SeqCst) {
                return Err(SealError::Unavailable);
            }
            Ok(plaintext.iter().map(|byte| byte ^ 0x5a).collect())
        }
        fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, SealError> {
            self.seal(sealed)
        }
    }

    fn start_sealer_host(
        root: &Root,
        engine: &Arc<Engine>,
        sealer: Arc<TestLockableSealer>,
        facts: AccountFacts,
        order: StartOrder,
    ) -> DesktopHost {
        let sealed: Arc<dyn codepuppy_storage::CredentialSealer> = sealer;
        let composition =
            compose_with_sealer(&root.layout(), &EngineStorageRoots::IsolatedUnderDataRoot, sealed.clone())
                .unwrap()
                .with_package_sealer(sealed);
        composition.desktop_host(config(root, facts, CatalogFacts::default()), environment(root, engine, order))
    }

    fn raw_disk_service_keys(root: &Root, sealer: &Arc<TestLockableSealer>) -> Vec<(String, String, String)> {
        let layout = codepuppy_storage::resolve_data_layout(&root.layout()).unwrap();
        let sealed: Arc<dyn codepuppy_storage::CredentialSealer> = Arc::clone(sealer) as _;
        let store = codepuppy_storage::CredentialFileStore::new(&layout, Arc::new(PlatformWriteHardening), sealed);
        store
            .read_keys()
            .unwrap()
            .services()
            .map(|(at, key)| (at.provider.as_str().to_owned(), at.address.clone(), key.expose_secret().clone()))
            .collect()
    }

    #[test]
    fn a6_repair_a_unread_or_locked_keystore_keeps_address_key_and_draft() {
        use feature_models::providers::ProvidersAction;

        const OLD_URL: &str = "https://lab.example.com/v1";
        const NEW_URL: &str = "https://moved.example.com/v1";

        let root = Root::new();
        let sealer = Arc::new(TestLockableSealer { locked: AtomicBool::new(false) });
        let engine = Engine::over(&root, &[]);
        let host = start_sealer_host(
            &root,
            &engine,
            Arc::clone(&sealer),
            account(false, false, true),
            StartOrder::BeforeFirstFrame,
        );
        let mut p1 = Page::open(&host);
        p1.press("models/picker");
        p1.press("models/custom-add");
        p1.fill_in();
        p1.press("models/custom-save");
        drop((p1, host));

        // Cold restart while the key store is locked: keys cannot be read at startup.
        sealer.locked.store(true, Ordering::SeqCst);
        let engine2 = Engine::over(&root, &[]);
        let host2 = start_sealer_host(
            &root,
            &engine2,
            Arc::clone(&sealer),
            account(false, false, true),
            StartOrder::BeforeFirstFrame,
        );
        let lab = ProviderId::new("my-lab").unwrap();
        let mut p2 = Page::open(&host2);
        host2.core.borrow_mut().show_providers(p2.window);
        p2.settle();
        host2.providers_action(p2.window, ProvidersAction::Edit(lab)).unwrap();
        p2.draw();
        host2.core.borrow_mut().type_in_form(p2.window, CustomProviderField::BaseUrl, NEW_URL.to_owned());
        p2.draw();
        p2.press("models/provider-save");

        let locked_problem = p2.form().and_then(|f| f.problem);
        let locked_draft_url = p2.form().map(|f| f.base_url);
        let disk_url_while_locked = root.stored()[0]["baseURL"].as_str().unwrap().to_owned();
        drop((p2, host2));

        // Unlock and restart: original (OLD_URL, API_KEY) must still be intact.
        sealer.locked.store(false, Ordering::SeqCst);
        let engine3 = Engine::over(&root, &[]);
        let host3 = start_sealer_host(
            &root,
            &engine3,
            Arc::clone(&sealer),
            account(false, false, true),
            StartOrder::BeforeFirstFrame,
        );
        let mut p3 = Page::open(&host3);
        p3.settle();
        let keys_after_unlock = raw_disk_service_keys(&root, &sealer);
        drop((p3, host3));

        assert_eq!(
            (disk_url_while_locked.as_str(), locked_draft_url.as_deref(), locked_problem, keys_after_unlock),
            (
                OLD_URL,
                Some(NEW_URL),
                Some(FormProblem::NotSaved(codepuppy_ui::Message::AppKeychainUnavailable)),
                vec![(String::from("my-lab"), OLD_URL.to_owned(), API_KEY.to_owned())],
            )
        );
    }

    struct ProbeRecorder {
        asked: Mutex<Vec<(String, String, String)>>,
        gate: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    }

    impl ProbeRecorder {
        fn new() -> Arc<Self> {
            Arc::new(Self { asked: Mutex::default(), gate: Mutex::default() })
        }

        fn take_asked(&self) -> Vec<(String, String, String)> {
            std::mem::take(&mut *self.asked.lock().unwrap())
        }
    }

    impl CatalogFeedPort for ProbeRecorder {
        fn fetch(&self, _: AccountEpoch) -> Result<Vec<u8>, CatalogFetchError> {
            Err(CatalogFetchError::Unavailable)
        }
        fn fetch_providers(&self) -> Result<Vec<u8>, CatalogFetchError> {
            Err(CatalogFetchError::Unavailable)
        }
        fn ask_service(
            &self,
            target: codepuppy_platform::ProbeTarget,
        ) -> Result<Duration, codepuppy_platform::ProbeFailure> {
            self.asked.lock().unwrap().push((target.base_url, target.model, target.key.expose_secret().clone()));
            let wait = self.gate.lock().unwrap().take();
            if let Some(rx) = wait {
                rx.recv_timeout(Duration::from_secs(5)).ok();
            }
            Ok(Duration::from_millis(12))
        }
    }

    fn start_probe_host(
        root: &Root,
        engine: &Arc<Engine>,
        sealer: Arc<TestLockableSealer>,
        probe: Option<Arc<ProbeRecorder>>,
        facts: AccountFacts,
        order: StartOrder,
    ) -> DesktopHost {
        let sealed: Arc<dyn codepuppy_storage::CredentialSealer> = sealer;
        let composition =
            compose_with_sealer(&root.layout(), &EngineStorageRoots::IsolatedUnderDataRoot, sealed.clone())
                .unwrap()
                .with_package_sealer(sealed);
        let mut env = environment(root, engine, order);
        if let Some(feed) = probe {
            env.catalog_feed = Some(feed);
        }
        composition.desktop_host(config(root, facts, CatalogFacts::default()), env)
    }

    #[test]
    fn a6_repair_b_pending_pair_atomic_unseen_operation_undo_and_blank_key_after_seen_move() {
        use feature_models::providers::ProvidersAction;

        const OLD_URL: &str = "https://lab.example.com/v1";
        const NEW_URL: &str = "https://moved.example.com/v1";
        const THIRD_URL: &str = "https://third.example.com/v1";
        const NEW_KEY: &str = "sk-moved-9999";

        // 1. Finding 3: same-address A/M1/K1 -> A/M2/K2 stays unseen before both stores finish and across crash.
        let root1 = Root::new();
        let sealer1 = Arc::new(TestLockableSealer { locked: AtomicBool::new(false) });
        let probe1 = ProbeRecorder::new();
        let engine1 = Engine::over(&root1, &[]);
        let host1 = start_probe_host(
            &root1,
            &engine1,
            Arc::clone(&sealer1),
            Some(Arc::clone(&probe1)),
            account(false, false, true),
            StartOrder::BeforeFirstFrame,
        );
        let lab = ProviderId::new("my-lab").unwrap();
        let mut p1 = Page::open(&host1);
        p1.press("models/picker");
        p1.press("models/custom-add");
        p1.fill_in();
        p1.press("models/custom-save");

        let mut p2 = Page::open(&host1);
        host1.core.borrow_mut().show_providers(p1.window);
        host1.core.borrow_mut().show_providers(p2.window);
        p1.settle();
        p2.settle();

        host1.providers_action(p1.window, ProvidersAction::Edit(lab.clone())).unwrap();
        p1.draw();
        host1.core.borrow_mut().type_in_form(p1.window, CustomProviderField::Model, String::from("lab-v2"));
        host1.core.borrow_mut().type_in_form(p1.window, CustomProviderField::ApiKey, NEW_KEY.to_owned());
        p1.draw();

        let hold_host = host1.core.borrow_mut().hold_lane(LaneName::Host);
        p1.click("models/provider-save");
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while host1.core.borrow().kernel.lanes.account.pending() > 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(20));
        host1.poll_background();

        // Another window probing the stored service before Host writes must see (lab-large, API_KEY), never mixed (lab-large, NEW_KEY).
        host1.providers_action(p2.window, ProvidersAction::Test(lab.clone())).unwrap();
        while host1.core.borrow().kernel.lanes.models.pending() > 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(20));
        host1.poll_background();
        let in_flight_probed = probe1.take_asked();
        let in_flight_pair = in_flight_probed.first().map(|(_, m, k)| (m.clone(), k.clone())).unwrap_or_default();

        // Crash before Host writes custom-providers.json; restart must yield M1/K1, never mixed M1/K2.
        drop((p1, p2, host1));
        drop(hold_host);
        let engine1b = Engine::over(&root1, &[]);
        let restarted = start_probe_host(
            &root1,
            &engine1b,
            Arc::clone(&sealer1),
            None,
            account(false, false, true),
            StartOrder::BeforeFirstFrame,
        );
        let mut pr = Page::open(&restarted);
        pr.settle();
        let crashed_model = root1.stored()[0]["models"][0].as_str().unwrap().to_owned();
        let crashed_key = raw_disk_service_keys(&root1, &sealer1)[0].2.clone();
        drop((pr, restarted));

        // 2. Finding 4: removing another service Q while P's key save fails on Host must still roll P back to API_KEY.
        let root2 = Root::new();
        let sealer2 = Arc::new(TestLockableSealer { locked: AtomicBool::new(false) });
        let engine2 = Engine::over(&root2, &[]);
        let host2 = start_probe_host(
            &root2,
            &engine2,
            Arc::clone(&sealer2),
            None,
            account(false, false, true),
            StartOrder::BeforeFirstFrame,
        );
        let mut q1 = Page::open(&host2);
        q1.press("models/picker");
        q1.press("models/custom-add");
        q1.fill_in();
        q1.press("models/custom-save");
        let second = ProviderId::new("second-lab").unwrap();
        host2
            .edit_custom_providers(CustomProviderEdit::Add(CustomProviderEntryV1 {
                provider_id: second.clone(),
                display_name: String::from("第二服务"),
                protocol: codepuppy_models::catalog_wire::ProviderProtocol::OpenAiCompatible,
                base_url: String::from("https://second.example.com/v1"),
                models: vec![codepuppy_models::custom_providers::CustomModelEntryV1 {
                    id: ModelId::new("sec-1").unwrap(),
                    image_input: false,
                }],
                enabled: true,
                has_credential: false,
            }))
            .unwrap();
        let mut q2 = Page::open(&host2);
        host2.core.borrow_mut().show_providers(q1.window);
        host2.core.borrow_mut().show_providers(q2.window);
        q1.settle();
        q2.settle();

        host2.providers_action(q1.window, ProvidersAction::Edit(lab.clone())).unwrap();
        q1.draw();
        host2.core.borrow_mut().type_in_form(q1.window, CustomProviderField::ApiKey, NEW_KEY.to_owned());
        q1.draw();
        host2.core.borrow().models.endpoint_store().set_aside().unwrap();
        write(&root2.document_path().join("in-the-way"), b"");
        let hold_host2 = host2.core.borrow_mut().hold_lane(LaneName::Host);
        q1.click("models/provider-save");
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while host2.core.borrow().kernel.lanes.account.pending() > 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(20));
        host2.poll_background();
        host2.providers_action(q2.window, ProvidersAction::Remove(second)).unwrap();
        drop(hold_host2);
        host2.flush_background();
        host2.poll_background();
        let concurrent_fail_key = host2
            .account_service()
            .unwrap()
            .service_key(&ServiceAt { provider: lab.clone(), address: OLD_URL.to_owned() })
            .map(|k| k.expose_secret().clone())
            .unwrap_or_default();
        drop((q1, q2, host2));

        // 3. OBS models.rs:1063: blank key keeps the key after an address move the user has seen.
        let root3 = Root::new();
        let sealer3 = Arc::new(TestLockableSealer { locked: AtomicBool::new(false) });
        let engine3 = Engine::over(&root3, &[]);
        let host3 = start_probe_host(
            &root3,
            &engine3,
            Arc::clone(&sealer3),
            None,
            account(false, false, true),
            StartOrder::BeforeFirstFrame,
        );
        let mut r1 = Page::open(&host3);
        r1.press("models/picker");
        r1.press("models/custom-add");
        r1.fill_in();
        r1.press("models/custom-save");
        let mut r2 = Page::open(&host3);
        host3.core.borrow_mut().show_providers(r1.window);
        host3.core.borrow_mut().show_providers(r2.window);
        r1.settle();
        r2.settle();
        host3.providers_action(r1.window, ProvidersAction::Edit(lab.clone())).unwrap();
        host3.providers_action(r2.window, ProvidersAction::Edit(lab)).unwrap();
        r1.draw();
        r2.draw();
        host3.core.borrow_mut().type_in_form(r2.window, CustomProviderField::BaseUrl, NEW_URL.to_owned());
        r2.draw();
        r2.press("models/provider-save");
        r1.settle();
        host3.core.borrow_mut().type_in_form(r1.window, CustomProviderField::BaseUrl, THIRD_URL.to_owned());
        r1.draw();
        r1.press("models/provider-save");
        let third_url = root3.stored()[0]["baseURL"].as_str().unwrap().to_owned();
        let third_keys = raw_disk_service_keys(&root3, &sealer3);
        drop((r1, r2, host3));

        assert_eq!(
            (
                (in_flight_pair.0.as_str(), in_flight_pair.1.as_str()),
                (crashed_model.as_str(), crashed_key.as_str()),
                concurrent_fail_key.as_str(),
                (third_url.as_str(), third_keys),
            ),
            (
                ("lab-large", API_KEY),
                ("lab-large", API_KEY),
                API_KEY,
                (THIRD_URL, vec![(String::from("my-lab"), THIRD_URL.to_owned(), API_KEY.to_owned())]),
            )
        );
    }

    #[test]
    fn a6_repair_c_stale_drawn_press_blocks_and_every_key_change_voids_old_test() {
        use feature_models::providers::ProvidersAction;

        const NEW_URL: &str = "https://moved.example.com/v1";
        const KEY_FOR_OLD: &str = "sk-typed-for-old";
        const NEW_KEY: &str = "sk-moved-9999";

        let root = Root::new();
        let sealer = Arc::new(TestLockableSealer { locked: AtomicBool::new(false) });
        let probe = ProbeRecorder::new();
        let engine = Engine::over(&root, &[]);
        let host = start_probe_host(
            &root,
            &engine,
            Arc::clone(&sealer),
            Some(Arc::clone(&probe)),
            account(false, false, true),
            StartOrder::BeforeFirstFrame,
        );
        let lab = ProviderId::new("my-lab").unwrap();
        let mut p1 = Page::open(&host);
        p1.press("models/picker");
        p1.press("models/custom-add");
        p1.fill_in();
        p1.press("models/custom-save");

        let mut p2 = Page::open(&host);
        host.core.borrow_mut().show_providers(p1.window);
        host.core.borrow_mut().show_providers(p2.window);
        p1.settle();
        p2.settle();

        // p1 opens Edit(lab) showing OLD_URL, types KEY_FOR_OLD, and draws that frame.
        host.providers_action(p1.window, ProvidersAction::Edit(lab.clone())).unwrap();
        p1.draw();
        host.core.borrow_mut().type_in_form(p1.window, CustomProviderField::ApiKey, KEY_FOR_OLD.to_owned());
        p1.draw();

        // w2 saves (NEW_URL, NEW_KEY); receipt lands in host BEFORE p1 redraws!
        host.providers_action(p2.window, ProvidersAction::Edit(lab.clone())).unwrap();
        p2.draw();
        host.core.borrow_mut().type_in_form(p2.window, CustomProviderField::BaseUrl, NEW_URL.to_owned());
        host.core.borrow_mut().type_in_form(p2.window, CustomProviderField::ApiKey, NEW_KEY.to_owned());
        p2.draw();
        p2.press("models/provider-save");

        // p1 clicks Test and Save on its STILL-OLD drawn frame (which showed OLD_URL): nothing may leave the machine!
        let (tx, ty) = p1.rt.find("models/provider-test").unwrap();
        p1.rt.pointer_down(tx, ty);
        p1.rt.pointer_up(tx, ty);
        host.flush_background();
        host.poll_background();
        let stale_probes = probe.take_asked();
        p1.draw();
        let shown_after = p1.form().map(|f| (f.base_url, f.api_key.expose_secret().clone()));

        // OBS models.rs:524: second key change while form already has is_behind == true voids an in-flight test of the 1st key.
        host.core.borrow_mut().type_in_form(p1.window, CustomProviderField::ApiKey, String::new());
        p1.draw();
        let (gate_tx, gate_rx) = std::sync::mpsc::channel();
        *probe.gate.lock().unwrap() = Some(gate_rx);
        p1.click("models/provider-test");

        host.providers_action(p2.window, ProvidersAction::Edit(lab)).unwrap();
        p2.draw();
        host.core.borrow_mut().type_in_form(p2.window, CustomProviderField::ApiKey, String::from("sk-third-3333"));
        p2.draw();
        p2.click("models/provider-save");
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while {
            let core = host.core.borrow();
            core.kernel.lanes.account.pending() > 0 || core.kernel.lanes.host.pending() > 0
        } && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(5));
            host.poll_background();
        }
        std::thread::sleep(Duration::from_millis(20));
        host.poll_background();

        gate_tx.send(()).ok();
        host.flush_background();
        host.poll_background();
        p1.draw();
        let dialog_test_after_second_key_change = {
            let core = host.core.borrow();
            let state = core.windows.get(&p1.window).unwrap();
            let settings = core.settings.shared_snapshot();
            let models = core.window_models(p1.window, &settings);
            core.providers_props(state, &settings, &models).dialog.unwrap().test
        };

        assert_eq!(
            (stale_probes, shown_after, dialog_test_after_second_key_change),
            (Vec::new(), Some((NEW_URL.to_owned(), KEY_FOR_OLD.to_owned())), None)
        );
    }

    #[test]
    fn a6_repair_d_input_back_to_old_value_after_save_press_stays_in_draft() {
        use feature_models::providers::ProvidersAction;

        let root = Root::new();
        let engine = Engine::over(&root, &[]);
        let host = start(&root, &engine, account(false, false, true), StartOrder::BeforeFirstFrame);
        let lab = ProviderId::new("my-lab").unwrap();
        let mut p1 = Page::open(&host);
        p1.press("models/picker");
        p1.press("models/custom-add");
        p1.fill_in();
        p1.press("models/custom-save");

        host.core.borrow_mut().show_providers(p1.window);
        p1.settle();
        host.providers_action(p1.window, ProvidersAction::Edit(lab)).unwrap();
        p1.draw();
        let orig_name = p1.form().unwrap().name;

        let hold = host.core.borrow_mut().hold_lane(LaneName::Host);
        host.core.borrow_mut().type_in_form(p1.window, CustomProviderField::Name, format!("{orig_name}2"));
        p1.draw();
        p1.click("models/provider-save");
        // Before save settles, user edits Name back to orig_name.
        host.core.borrow_mut().type_in_form(p1.window, CustomProviderField::Name, orig_name.clone());
        p1.draw();

        drop(hold);
        host.flush_background();
        host.poll_background();

        let disk_name = root.stored()[0]["name"].as_str().unwrap().to_owned();
        let draft_name = p1.form().map(|f| f.name);
        assert_eq!((disk_name, draft_name), (format!("{orig_name}2"), Some(orig_name)));
    }

    #[test]
    fn a6_repair_e_late_startup_stored_models_via_account_link_respects_epoch_and_order() {
        let root = Root::new();
        let sealer = Arc::new(TestLockableSealer { locked: AtomicBool::new(false) });
        write(&root.catalog_path(), &catalog_bytes(&["glm-5.3"]));
        let engine = Engine::over(&root, &["glm-5.3"]);
        let host =
            start_probe_host(&root, &engine, sealer, None, account(true, true, true), StartOrder::AfterFirstFrame);
        let shell = host.open_window(Surface::Models);
        let mut rt = shell.headless((960.0, 800.0), Env::new(false, 2.0));
        rt.frame(0.0);

        let hold_host = host.core.borrow_mut().hold_lane(LaneName::Host);
        host.schedule_l2_restore();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while host.core.borrow().kernel.lanes.account.pending() > 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(20));
        // Poll absorbs AccountDone::Restored, which queues restore_stored_models (account_link.rs:145) behind hold_host.
        host.poll_background();

        // Sign out to a new account epoch before the delayed restore_stored_models runs.
        let applied = host.account_service().unwrap().sign_out();
        host.account_changed();
        host.account_facts_arrived(AccountFacts {
            epoch: applied.snapshot.epoch,
            logged_in: false,
            account_usable: false,
            verified: true,
        })
        .unwrap();

        drop(hold_host);
        host.flush_background();
        host.poll_background();

        let platform_ids: Vec<String> = host
            .core
            .borrow()
            .models
            .service
            .catalog_facts()
            .catalog
            .as_ref()
            .map(|c| c.platform_models.iter().map(|m| m.id.as_str().to_owned()).collect())
            .unwrap_or_default();
        assert_eq!(platform_ids, Vec::<String>::new());
    }

    #[test]
    fn a6_repair_f_window_off_models_page_keeps_form_updated_without_redraw() {
        use feature_models::providers::ProvidersAction;

        const NEW_URL: &str = "https://moved.example.com/v1";
        let root = Root::new();
        let engine = Engine::over(&root, &[]);
        let host = start(&root, &engine, account(false, false, true), StartOrder::BeforeFirstFrame);
        let lab = ProviderId::new("my-lab").unwrap();
        let mut p1 = Page::open(&host);
        let mut p2 = Page::open(&host);
        p1.press("models/picker");
        p1.press("models/custom-add");
        p1.fill_in();
        p1.press("models/custom-save");

        host.core.borrow_mut().show_providers(p1.window);
        host.core.borrow_mut().show_providers(p2.window);
        p1.settle();
        p2.settle();
        host.providers_action(p1.window, ProvidersAction::Edit(lab.clone())).unwrap();
        host.providers_action(p2.window, ProvidersAction::Edit(lab)).unwrap();
        p1.draw();
        p2.draw();

        // Window 1 leaves Models for Settings and settles its frame.
        host.set_surface(p1.window, Surface::Settings);
        p1.settle();
        assert!(!host.is_stale(p1.window));

        // Window 2 changes name, address and key and saves; hold Engine lane so engine takeover redraw stays apart.
        let hold_engine = host.core.borrow_mut().hold_lane(LaneName::Engine);
        host.core.borrow_mut().type_in_form(p2.window, CustomProviderField::Name, String::from("二窗实验室"));
        host.core.borrow_mut().type_in_form(p2.window, CustomProviderField::BaseUrl, NEW_URL.to_owned());
        host.core.borrow_mut().type_in_form(p2.window, CustomProviderField::ApiKey, String::from("sk-moved-9999"));
        p2.draw();
        p2.click("models/provider-save");
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while {
            let core = host.core.borrow();
            core.kernel.lanes.account.pending() > 0 || core.kernel.lanes.host.pending() > 0
        } && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(5));
            host.poll_background();
        }
        std::thread::sleep(Duration::from_millis(20));
        host.poll_background();

        let redrew_off_page = host.is_stale(p1.window);
        let form = host.core.borrow().windows.get(&p1.window).unwrap().parts.models().form().cloned().unwrap();
        drop(hold_engine);
        host.flush_background();
        host.poll_background();
        assert_eq!(
            (redrew_off_page, form.name.as_str(), form.base_url.as_str(), form.is_behind),
            (false, "二窗实验室", NEW_URL, true)
        );
    }

    #[test]
    fn a6_repair_g_proof_observes_registered_engine_and_raw_disk_before_restart() {
        use feature_models::providers::ProvidersAction;

        const OLD_URL: &str = "https://lab.example.com/v1";
        const NEW_URL: &str = "https://moved.example.com/v1";
        const NEW_KEY: &str = "sk-moved-9999";

        let root = Root::new();
        let sealer = Arc::new(TestLockableSealer { locked: AtomicBool::new(false) });
        let engine = Engine::over(&root, &[]);
        let host = start_sealer_host(
            &root,
            &engine,
            Arc::clone(&sealer),
            account(true, true, true),
            StartOrder::BeforeFirstFrame,
        );
        let lab = ProviderId::new("my-lab").unwrap();

        let mut p1 = Page::open(&host);
        p1.press("models/picker");
        p1.press("models/custom-add");
        p1.fill_in();
        p1.press("models/custom-save");
        for _ in 0..4 {
            host.flush_background();
            host.poll_background();
        }
        assert_eq!(
            engine.registered_keyed_services(),
            vec![(String::from("my-lab"), OLD_URL.to_owned(), vec![String::from("lab-large")], API_KEY.to_owned())]
        );

        // 1. If the engine is unavailable during a save, registered_keyed_services does NOT falsely report NEW_URL.
        engine.is_away.store(true, Ordering::SeqCst);
        host.core.borrow_mut().show_providers(p1.window);
        p1.settle();
        host.providers_action(p1.window, ProvidersAction::Edit(lab.clone())).unwrap();
        p1.draw();
        host.core.borrow_mut().type_in_form(
            p1.window,
            CustomProviderField::BaseUrl,
            String::from("https://mid.example.com/v1"),
        );
        p1.draw();
        p1.press("models/provider-save");
        for _ in 0..4 {
            host.flush_background();
            host.poll_background();
        }
        assert_eq!(engine.registered_keyed_services(), Vec::new(), "unregistered save must not pass engine check");
        engine.is_away.store(false, Ordering::SeqCst);

        // Restore (OLD_URL, API_KEY) with active engine, then verify raw disk BEFORE restart during an interrupted save.
        host.providers_action(p1.window, ProvidersAction::Edit(lab.clone())).unwrap();
        p1.draw();
        host.core.borrow_mut().type_in_form(p1.window, CustomProviderField::BaseUrl, OLD_URL.to_owned());
        p1.draw();
        p1.press("models/provider-save");
        for _ in 0..4 {
            host.flush_background();
            host.poll_background();
        }

        host.providers_action(p1.window, ProvidersAction::Edit(lab)).unwrap();
        p1.draw();
        host.core.borrow_mut().type_in_form(p1.window, CustomProviderField::BaseUrl, NEW_URL.to_owned());
        host.core.borrow_mut().type_in_form(p1.window, CustomProviderField::ApiKey, NEW_KEY.to_owned());
        p1.draw();

        let hold_host = host.core.borrow_mut().hold_lane(LaneName::Host);
        p1.click("models/provider-save");
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while host.core.borrow().kernel.lanes.account.pending() > 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(20));

        let layout = codepuppy_storage::resolve_data_layout(&root.layout()).unwrap();
        let raw_store = codepuppy_storage::CredentialFileStore::new(
            &layout,
            Arc::new(PlatformWriteHardening),
            Arc::clone(&sealer) as Arc<dyn codepuppy_storage::CredentialSealer>,
        );
        let raw_active_before_restart: Vec<(String, String, String)> = raw_store
            .read_keys()
            .unwrap()
            .services()
            .map(|(at, k)| (at.provider.as_str().to_owned(), at.address.clone(), k.expose_secret().clone()))
            .collect();

        drop((p1, host));
        drop(hold_host);

        assert_eq!(raw_active_before_restart, vec![(String::from("my-lab"), OLD_URL.to_owned(), API_KEY.to_owned())]);
    }

    #[test]
    fn waiting_message_after_key_change_neither_leaks_to_another_address_nor_hangs() {
        use feature_models::providers::ProvidersAction;

        const OLD_URL: &str = "https://lab.example.com/v1";
        const NEW_URL: &str = "https://moved.example.com/v1";
        const KEY_2: &str = "sk-rotated-2222";
        const KEY_3: &str = "sk-moved-3333";

        let root = Root::new();
        let engine = Engine::over(&root, &[]);
        let host = start(&root, &engine, account(false, false, true), StartOrder::BeforeFirstFrame);
        let lab = ProviderId::new("my-lab").unwrap();
        let mut p1 = Page::open(&host);
        let mut p2 = Page::open(&host);
        p1.press("models/picker");
        p1.press("models/custom-add");
        p1.fill_in();
        p1.press("models/custom-save");
        for _ in 0..4 {
            host.flush_background();
            host.poll_background();
        }
        assert_eq!(
            engine.registered_keyed_services(),
            vec![(String::from("my-lab"), OLD_URL.to_owned(), vec![String::from("lab-large")], API_KEY.to_owned())]
        );

        // Both windows open the edit dialog on OLD_URL. p1 types NEW_URL (blank key); p2 rotates the key to KEY_2.
        host.core.borrow_mut().show_providers(p1.window);
        host.core.borrow_mut().show_providers(p2.window);
        p1.settle();
        p2.settle();
        host.providers_action(p1.window, ProvidersAction::Edit(lab.clone())).unwrap();
        host.providers_action(p2.window, ProvidersAction::Edit(lab.clone())).unwrap();
        p1.draw();
        p2.draw();
        host.core.borrow_mut().type_in_form(p1.window, CustomProviderField::BaseUrl, NEW_URL.to_owned());
        p1.draw();

        // Hold Host lane so an outgoing message on `my-lab` waits in `Here` (before its pre-send disk save completes).
        let chat_win = host.open_window(Surface::Conversation).window();
        host.models_action(chat_win, ModelsAction::Select(model_key(ModelSource::Custom, "my-lab", "lab-large")))
            .unwrap();
        host.conversation_action(chat_win, ConversationAction::EditDraft(String::from("waiting while key moves")))
            .unwrap();
        let hold_host = host.core.borrow_mut().hold_lane(LaneName::Host);
        host.models_action(chat_win, ModelsAction::Send).unwrap();
        assert_eq!(host.session_snapshot().outgoing.len(), 1);
        assert!(engine.sent.lock().unwrap().is_empty());

        // p2 saves KEY_2 for OLD_URL, then p1 saves NEW_URL (blank key) so KEY_2 must NOT migrate to NEW_URL.
        host.core.borrow_mut().type_in_form(p2.window, CustomProviderField::ApiKey, KEY_2.to_owned());
        host.providers_action(p2.window, ProvidersAction::Save(p2.form().unwrap().seen)).unwrap();
        drop(hold_host);
        for _ in 0..4 {
            host.flush_background();
            host.poll_background();
        }

        // First send succeeded on `(OLD_URL, KEY_2)` via a fresh engine (never sent to another address, never hung).
        assert_eq!(engine.sent.lock().unwrap().as_slice(), ["my-lab"]);
        assert_eq!(
            engine.registered_keyed_services(),
            vec![(String::from("my-lab"), OLD_URL.to_owned(), vec![String::from("lab-large")], KEY_2.to_owned())]
        );

        // p1 draws the key-behind notice from p2's save before pressing Save on NEW_URL (blank key):
        // KEY_2 must NOT migrate to NEW_URL, and a waiting message must immediately return to draft without hanging!
        p1.draw();
        host.conversation_action(chat_win, ConversationAction::EditDraft(String::from("must not go to new url")))
            .unwrap();
        let hold_host = host.core.borrow_mut().hold_lane(LaneName::Host);
        host.providers_action(p1.window, ProvidersAction::Save(p1.form().unwrap().seen)).unwrap();
        host.models_action(chat_win, ModelsAction::Send).unwrap();
        let second_waiting = || {
            host.session_snapshot().outgoing.values().filter(|r| r.submission.text == "must not go to new url").count()
        };
        assert_eq!(second_waiting(), 1);
        drop(hold_host);
        for _ in 0..4 {
            host.flush_background();
            host.poll_background();
        }

        assert_eq!(second_waiting(), 0, "waiting message must not hang");
        assert_eq!(engine.sent.lock().unwrap().len(), 1, "nothing sent to NEW_URL with KEY_2");
        let draft_key = host.core.borrow().draft_key(chat_win).unwrap();
        assert_eq!(models_binding::draft_text(&host.session_snapshot(), &draft_key), "must not go to new url");
        assert_eq!(
            host.window_models(chat_win).send_block,
            Some(codepuppy_contracts::models::SendBlockReason::Selected(
                codepuppy_contracts::models::SelectedInvalidReason::ProviderGone,
            ))
        );

        // Once the first turn ends, giving NEW_URL its own key KEY_3 and pressing Send runs on a fresh engine.
        let sessions = host.core.borrow().server.engine().unwrap().running_turns();
        let running = host.core.borrow().server.engine().unwrap().running_generation().unwrap();
        for session in sessions {
            host.core.borrow().server.engine().unwrap().turn_ended_in(&session, running);
        }
        host.providers_action(p1.window, ProvidersAction::Edit(lab)).unwrap();
        p1.draw();
        host.core.borrow_mut().type_in_form(p1.window, CustomProviderField::ApiKey, KEY_3.to_owned());
        p1.draw();
        host.providers_action(p1.window, ProvidersAction::Save(p1.form().unwrap().seen)).unwrap();
        for _ in 0..4 {
            host.flush_background();
            host.poll_background();
        }
        host.models_action(chat_win, ModelsAction::Send).unwrap();
        for _ in 0..4 {
            host.flush_background();
            host.poll_background();
        }
        assert_eq!(engine.sent.lock().unwrap().as_slice(), ["my-lab", "my-lab"]);
        assert_eq!(
            engine.registered_keyed_services(),
            vec![(String::from("my-lab"), NEW_URL.to_owned(), vec![String::from("lab-large")], KEY_3.to_owned())]
        );
    }
}
