//! Models use cases: drafts and sends from the models page, the picker, custom endpoints and the
//! platform catalog.
//!
//! An endpoint the user saves goes to two places, one after the other: its key into the account's key table on
//! the account lane, behind the restore of the stored keys, then its document on the host lane. The table keeps a
//! key for each address, so the document decides at one stroke which address an endpoint has and with it which key:
//! until it is written, and whenever it cannot be, the pair before stays in force. The key of an address no endpoint
//! has any more goes after that. The window's form stays open until both are stored, so nothing typed is lost before
//! that. The key of a built-in provider takes the first way alone.
//!
//! Which providers have a key is the account domain's to say. The catalog facts of the host name them for
//! the pages, so no frame asks the account while it seals one.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use codepuppy_account::{ByokKeyStatus, PlatformPurposeScope, ServiceAt, TokenPurpose};
use codepuppy_contracts::entities::EnginePurpose;
use codepuppy_contracts::models::{EngineModelFacts, ModelSource, ProviderId, ReasoningVariantId};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_contracts::runtime::{ActivationPolicy, ActivationReason};
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};
use codepuppy_models::custom_providers::{CustomProviderEntryV1, CustomProviderError};
use codepuppy_models::{
    ChatChoice, PlatformCatalogV4, SavedDefault, SessionBinding, decode_model_catalog_v4, keyed_byok_providers,
};
use codepuppy_platform::CatalogFetchError;
use codepuppy_session::ModelPick;
use codepuppy_storage::CustomProvidersInvalid;
use codepuppy_ui::Message;
use feature_models::{CustomProviderField, CustomProviderForm, FormProblem};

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
use self::providers::{Lists, ProvidersWindow};

/// Asks for the engine to learn which models it offers.
pub(super) const DISCOVERY: EngineDemand = EngineDemand {
    policy: ActivationPolicy::OnEvent,
    reason: ActivationReason::CapabilityDiscovery,
    ..EngineDemand::user("models.discover")
};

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
    /// The document fails the published reader's checks, or an endpoint of it is not admitted. It is left
    /// untouched and edits are refused until the user has it set aside.
    Damaged,
    /// The document could not be read, or is of a later version; edits are refused. A save reads it again.
    Unreadable,
}

/// The custom endpoint document and the saves queued for it.
struct CustomEndpoints {
    store: codepuppy_storage::CustomProvidersFileStore,
    /// What the custom endpoint document holds.
    list: CustomListState,
    /// The latest list queued for saving and not yet saved; the next edit builds on it.
    pending: Option<CustomProvidersV1>,
    /// Those the user switched off, which the document does not say.
    switched_off: BTreeSet<ProviderId>,
    /// The last set of switched-off services confirmed on disk.
    confirmed_switched_off: BTreeSet<ProviderId>,
    /// How many changes of that are on their way to the disk.
    switching: usize,
    /// Counts accepted saves; only the latest one clears `pending`.
    seq: u64,
    /// The endpoints that are being saved with a key, by the save of a form, with its window.
    keyed_saves: BTreeMap<u64, (WindowId, ServiceAt)>,
    /// The window for which an engine is started once the keys no endpoint has any more are gone.
    registers: Option<WindowId>,
    /// Why the last save failed.
    error: Option<HostError>,
}

/// The models domain and what it is told.
pub(super) struct ModelsScope {
    service: ModelsService,
    /// What the models domain reads its registrations from; a data clear rebuilds the domain over it.
    registration: Arc<dyn RegistrationSource>,
    /// The catalog and start account facts the models domain is rebuilt with.
    catalog: CatalogFacts,
    /// Where the platform's own catalog is read from.
    catalog_feed: Option<Arc<dyn CatalogFeedPort>>,
    start_account: AccountFacts,
    /// The catalog this build came with, which a start has until the platform's is known.
    start_catalog: CatalogFacts,
    custom: CustomEndpoints,
    /// When the lists of the platform are asked for.
    lists: Lists,
    /// What may be said of the keys; nothing until they were read.
    keys: ByokKeyStatus,
    /// Keeps the model used last, and which endpoints are switched off, for the next run.
    app_state: AppStateFileStore,
    /// What an engine said it registers for the account that is signed in was looked up, or could not be.
    is_registration_read: bool,
    /// The account that was last looked up for; `None` before it is known who is signed in.
    registration_of: Option<AccountEpoch>,
    /// Somebody asked which models there are before that is known.
    is_asked: bool,
}

/// What the models domain starts from.
pub(super) struct ModelsStart {
    pub(super) registration: Arc<dyn RegistrationSource>,
    pub(super) catalog: CatalogFacts,
    pub(super) catalog_feed: Option<Arc<dyn CatalogFeedPort>>,
    pub(super) account: AccountFacts,
    pub(super) endpoints: codepuppy_storage::CustomProvidersFileStore,
    pub(super) app_state: AppStateFileStore,
    /// What is stored is read later, once a frame was drawn.
    pub(super) is_staged: bool,
}

/// The endpoint a form is typed over: as the user read it, or as the last save of that form has stored it. `None` for
/// one that is added. A save takes it as it runs, so of two that follow each other the later one builds on the other.
#[derive(Clone, Default)]
struct ReadEndpoint(Arc<Mutex<Option<CustomProviderEntryV1>>>);

impl ReadEndpoint {
    fn of(endpoint: Option<CustomProviderEntryV1>) -> Self {
        Self(Arc::new(Mutex::new(endpoint)))
    }

    fn get(&self) -> Option<CustomProviderEntryV1> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn put(&self, stored: Option<&CustomProviderEntryV1>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = stored.cloned();
    }
}

/// What a window keeps of the models page.
#[derive(Default)]
pub(crate) struct ModelsWindow {
    /// The model picked while the window had no chat yet: the first new chat it gets takes it over.
    early_pick: Option<ModelPick>,
    /// What the window typed into the open model picker's search field.
    picker_query: String,
    /// The custom endpoint the window is adding or editing; `None` while its form is closed.
    form: Option<CustomProviderForm>,
    /// The endpoint that form is typed over.
    read: ReadEndpoint,
    /// What it does on the page of the providers.
    providers: ProvidersWindow,
}

impl WindowPart for ModelsWindow {
    /// The window stays on its page.
    fn forget(&mut self) -> Self {
        let kept = Self { providers: self.providers.emptied(), ..Self::default() };
        std::mem::replace(self, kept)
    }

    fn take_back(&mut self, left: Self, _: bool) {
        self.early_pick = self.early_pick.take().or(left.early_pick);
        if self.form.is_none() {
            (self.form, self.read) = (left.form, left.read);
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

    /// Opens `form` in the place of what was typed, or closes it.
    fn open_form(&mut self, form: Option<CustomProviderForm>) {
        self.open_form_over(None, form);
    }

    /// The same for a form that is typed over the endpoint `read`.
    fn open_form_over(&mut self, read: Option<CustomProviderEntryV1>, form: Option<CustomProviderForm>) {
        (self.form, self.read) = (form, ReadEndpoint::of(read));
        self.providers.dialog_changed();
    }

    /// Has the form that is open for the endpoint `now` follow it, wherever nothing is typed.
    fn follow(&mut self, now: &CustomProviderEntryV1) {
        let form = self.form.clone().filter(|form| form.editing.as_ref() == Some(&now.provider_id));
        let (Some(mut form), Some(mut read)) = (form, self.read.get()) else { return };
        models_binding::follow(&mut form, &mut read, now);
        // A save on its way keeps what it was typed over.
        if self.read.get().as_ref() != Some(&read) {
            self.read = ReadEndpoint::of(Some(read));
        }
        if self.form.as_ref() != Some(&form) {
            self.change_form(|open| *open = form);
        }
    }

    /// Changes what is typed into the open form.
    fn change_form(&mut self, change: impl FnOnce(&mut CustomProviderForm)) {
        if let Some(form) = self.form.as_mut() {
            change(form);
            self.providers.dialog_changed();
        }
    }
}

/// What the models do for others, and for their own receipts.
pub(super) enum ModelsEffect {
    /// Asks the platform which models it offers the account.
    FetchCatalog,
    /// The platform answered with this catalog, or did not.
    CatalogFetched(Result<Vec<u8>, CatalogFetchError>),
    /// The list of the providers a user can bring a key of is wanted from now on.
    WantProviders,
    /// The platform answered with that list, or did not.
    ProvidersFetched(Result<Vec<u8>, CatalogFetchError>),
    /// The network gave no answer just before it would have been asked for its catalog.
    Unreached,
    /// Save `seq` of the endpoint document ended, which was to remove the endpoint `removed` or to change another.
    ListSaved { seq: u64, removed: Option<ProviderId>, written: WrittenCustomList },
    /// The key of a form was stored, or not; its endpoint follows.
    FormKeyed { save: Box<FormSave>, stored: Result<(), HostError> },
    /// The endpoint of a form was written, or not.
    FormWritten { save: Box<FormSave>, seq: u64, written: WrittenCustomList },
    /// An endpoint moved, went or did not get there: the keys none has any more go.
    LooseKeys,
    /// They are gone, or could not go.
    LooseKeysGone,
    /// A change of the key of a built-in provider is over.
    KeyEdited { edit: KeyEdit, stored: Result<(), HostError> },
    /// A switch was written down, or not: these are off by what is stored. Nobody may have heard.
    SwitchStored(Option<BTreeSet<ProviderId>>),
    /// The endpoint document was read.
    Restored { custom: StoredCustomProviders },
    /// The endpoint document was read once more: another program may have written it.
    EndpointsRead { custom: StoredCustomProviders },
    /// Nobody heard what is in it.
    RestoreLost,
    /// What an engine registered for this account was looked up, when the engine had said so `seen` times.
    RegistrationRead { found: Registered, seen: u64 },
}

/// The custom endpoint document as it was read.
pub(super) type StoredCustomProviders = Result<Option<CustomProvidersDocumentV1>, CustomProvidersDocumentError>;

/// What an engine said it registers, or why that is not known.
type Registered = Result<EngineModelsSnapshot, CatalogError>;

/// The endpoint list a save put on disk, or why it is not known to be there.
type WrittenCustomList = Result<CustomProvidersV1, NotWritten>;

/// Why a change of the endpoints is not on the disk.
pub(super) enum NotWritten {
    /// What is stored cannot be read, and is not written over.
    Unread(CustomListState),
    /// What is stored, which is this list if there is any, does not take the change.
    Refused(CustomProviderError, Option<CustomProvidersV1>),
    Failed(MutationFailure<CustomProvidersDocumentError>),
}

/// Save `seq` of the form of `window`.
#[derive(Clone)]
pub(super) struct FormSave {
    window: WindowId,
    seq: u64,
    /// The endpoint as it was typed when it was asked for, and the one it was typed over.
    typed: CustomProviderEntryV1,
    read: ReadEndpoint,
    /// `typed`, as its key knows it.
    service: ServiceAt,
    /// The key that was stored for it, and the one that was there before.
    key: Option<(Redacted<String>, Option<Redacted<String>>)>,
}

/// A change of the key of the built-in provider `provider`, asked for in `window`: the save `save` of its
/// form, or the removal when there is none.
#[derive(Clone)]
pub(super) struct KeyEdit {
    window: WindowId,
    provider: ProviderId,
    save: Option<u64>,
}

/// The platform catalog an earlier run kept, as it was read back.
struct StoredCatalog {
    read: Result<RawReadOutcome, StorageFailure>,
    written_at: Option<UtcTimestamp>,
}

impl StoredCatalog {
    fn at(path: &Path) -> Self {
        Self { read: codepuppy_storage::read_raw(path), written_at: codepuppy_storage::written_at(path) }
    }
}

/// Reads `bytes` as the platform catalog, whether they were just fetched or kept by an earlier run.
/// Only `ModelCatalogV4` is one.
fn platform_catalog(bytes: &[u8]) -> Result<PlatformCatalogV4, HostError> {
    let decoded = std::str::from_utf8(bytes).ok().and_then(|text| decode_model_catalog_v4(text).ok());
    decoded.ok_or(HostError::Models(ModelsError::Catalog(CatalogError::Invalid)))
}

/// Why nothing is made of the endpoints that are stored, of which `list` is known.
const fn unread_list(list: CustomListState) -> HostError {
    HostError::Models(ModelsError::CustomProvider(match list {
        CustomListState::Damaged => CustomProviderError::Damaged,
        CustomListState::Unreadable => CustomProviderError::Unreadable,
        CustomListState::NotRead | CustomListState::NotStored | CustomListState::Loaded => {
            CustomProviderError::NotLoaded
        }
    }))
}

/// The endpoints the user switched off on disk; `None` when the file cannot be read or is damaged.
fn switched_off(left: &AppStateFileStore) -> Option<BTreeSet<ProviderId>> {
    match left.read().ok()? {
        AppStateDocument::Missing { state } | AppStateDocument::Valid { state, .. } => Some(state.services_off),
        AppStateDocument::Corrupt { .. } => None,
    }
}

/// Nobody heard how a save ended: what is on the disk is read back.
fn unheard() -> WrittenCustomList {
    Err(NotWritten::Failed(MutationFailure::Ambiguous {
        correlation_id: String::new(),
        cause: codepuppy_contracts::primitives::AmbiguousCause::DurabilityUnconfirmed,
    }))
}

/// The list `stored` holds, with the keys of `keyed`; `None` without a document. Else what is wrong with it.
fn list_in(
    stored: &StoredCustomProviders,
    keyed: &BTreeSet<ServiceAt>,
) -> Result<Option<CustomProvidersV1>, CustomListState> {
    match stored {
        Ok(None) => Ok(None),
        Ok(Some(document)) => {
            models_binding::custom_list_of(document, keyed).map(Some).map_err(|_| CustomListState::Damaged)
        }
        // A document of a later version is whole.
        Err(
            CustomProvidersDocumentError::Storage(_)
            | CustomProvidersDocumentError::Invalid(CustomProvidersInvalid::UnsupportedVersion),
        ) => Err(CustomListState::Unreadable),
        Err(CustomProvidersDocumentError::Invalid(_)) => Err(CustomListState::Damaged),
    }
}

/// What the form says of a save that ended with `error`: that nothing is stored, unless nobody can tell.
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

impl ModelsScope {
    pub(super) fn start(parts: ModelsStart, epoch: AccountEpoch) -> Self {
        let ModelsStart { registration, catalog, catalog_feed, account, endpoints, app_state, is_staged } = parts;
        let mut service = Self::domain(&registration, &account, &catalog, epoch);
        if !is_staged {
            // A catalog failure leaves the facts unknown, which the snapshot already says.
            service.refresh().ok();
        }
        Self {
            service,
            registration,
            catalog_feed,
            start_account: account,
            start_catalog: catalog.clone(),
            catalog,
            custom: CustomEndpoints {
                store: endpoints,
                list: CustomListState::NotRead,
                pending: None,
                switched_off: BTreeSet::new(),
                confirmed_switched_off: BTreeSet::new(),
                switching: 0,
                seq: 0,
                keyed_saves: BTreeMap::new(),
                registers: None,
                error: None,
            },
            lists: Lists::default(),
            keys: ByokKeyStatus::default(),
            app_state,
            is_registration_read: !is_staged,
            registration_of: (!is_staged).then_some(epoch),
            is_asked: false,
        }
    }

    /// Whether the platform is paid for the answers of `model`.
    pub(super) fn is_of_the_platform(&self, model: &EngineModelRef) -> bool {
        self.service.key_of(model).source == ModelSource::Platform
    }

    /// A models domain that was told `account` and `catalog`. Facts of an earlier account than `epoch` are
    /// refused; the current ones follow when the account is published. The model new chats start on is of the
    /// settings: whoever asks brings it ([`ChatChoice::saved`]).
    fn domain(
        registration: &Arc<dyn RegistrationSource>,
        account: &AccountFacts,
        catalog: &CatalogFacts,
        epoch: AccountEpoch,
    ) -> ModelsService {
        let mut service = ModelsService::new(Box::new(SharedRegistration(Arc::clone(registration))), epoch);
        service.apply(ModelsCommand::AccountFactsArrived(account.clone())).ok();
        service.apply(ModelsCommand::CatalogChanged(catalog.clone())).ok();
        service
    }

    pub(super) fn snapshot(&self) -> &ModelsSnapshot {
        self.service.snapshot()
    }

    /// The domain's facts resolved for one chat.
    pub(super) fn resolved_for(&self, choice: &ChatChoice) -> ModelsSnapshot {
        self.service.snapshot_for(choice)
    }

    /// Whether it is known which models there are, or that nothing on the disk says so: the endpoint document
    /// was read, and what an engine registers for whoever is signed in.
    pub(super) fn is_known(&self) -> bool {
        self.is_registration_read && self.custom.list != CustomListState::NotRead
    }

    /// Where the registrations of an emptied data root are read again.
    pub(super) const fn registration(&self) -> &Arc<dyn RegistrationSource> {
        &self.registration
    }

    /// What was found in the custom endpoint document.
    pub(super) const fn custom_list(&self) -> CustomListState {
        self.custom.list
    }

    pub(super) const fn endpoint_store(&self) -> &codepuppy_storage::CustomProvidersFileStore {
        &self.custom.store
    }

    /// Takes what an engine registered in place of what was known before. A failed read leaves the facts
    /// unknown, which the snapshot says.
    fn take_registration(&mut self, found: Registered) {
        let known = self.service.snapshot().engine.generation;
        let (generation, facts) = found.map_or((known, EngineModelFacts::NotReady), |engine| {
            // What is read from the disk is of no engine that ran since.
            (engine.generation.max(known), engine.facts)
        });
        self.service.apply(ModelsCommand::EngineFactsArrived(EngineModelsSnapshot { generation, facts })).ok();
    }

    /// Takes the platform catalog an earlier run kept. Without one, or with one this build does not
    /// read, the next fetch brings it; the file is left as it is.
    fn take_stored_catalog(&mut self, stored: StoredCatalog) {
        if let Ok(RawReadOutcome::Bytes(bytes)) = stored.read
            && let Ok(platform) = platform_catalog(&bytes)
        {
            self.take_platform_catalog(platform);
            self.lists.platform_at = stored.written_at;
        }
    }

    /// Makes `platform` the platform catalog of the models domain, and of the one a data clear builds.
    fn take_platform_catalog(&mut self, platform: PlatformCatalogV4) {
        self.catalog = self.catalog.with_platform(&platform);
        // A decoded catalog only replaces facts; the domain refuses none.
        self.service.apply(ModelsCommand::PlatformCatalogArrived(platform)).ok();
    }

    /// Makes `change` in the endpoints that are stored as it runs, which belongs on the host lane: another program may
    /// have written them since they were read, and what it wrote stays.
    fn custom_write<C>(&self, change: C) -> impl FnOnce() -> WrittenCustomList + Send + use<C>
    where
        C: FnOnce(&CustomProvidersV1) -> Result<CustomProvidersV1, CustomProviderError> + Send,
    {
        let store = self.custom.store.clone();
        move || {
            let read = store.read_document();
            let stored = list_in(&read, &BTreeSet::new()).map_err(|state| match read {
                // Something else lies where the document belongs: there is none to be read.
                Err(blocked @ CustomProvidersDocumentError::Storage(StorageFailure::NotAFile)) => {
                    NotWritten::Failed(MutationFailure::definite(blocked))
                }
                _ => NotWritten::Unread(state),
            })?;
            let next = change(stored.as_ref().unwrap_or(&CustomProvidersV1::default()));
            let next = next.map_err(|refusal| NotWritten::Refused(refusal, stored))?;
            store.write_document(&models_binding::document_of(&next)).map_err(NotWritten::Failed)?;
            Ok(next)
        }
    }

    /// `next` is on its way to the disk as save `seq`: the next change builds on it.
    fn custom_queued(&mut self, seq: u64, next: CustomProvidersV1) {
        self.custom.pending = Some(next);
        self.custom.error = None;
        self.custom.seq = seq;
    }

    /// The endpoint list the next change starts from: the one queued for saving, else the models
    /// domain's. A list that could not be read is never replaced.
    fn latest_custom_list(&self) -> Result<CustomProvidersV1, HostError> {
        if let Some(pending) = &self.custom.pending {
            return Ok(pending.clone());
        }
        match self.custom.list {
            CustomListState::Loaded => Ok(self.service.snapshot().custom_providers.clone().unwrap_or_default()),
            // The first endpoint creates the document.
            CustomListState::NotStored => Ok(CustomProvidersV1::default()),
            unread => Err(unread_list(unread)),
        }
    }

    /// What the pages show of the endpoint document.
    fn known_endpoints(&self) -> (CustomListState, Option<CustomProvidersV1>) {
        (self.custom.list, self.latest_custom_list().ok())
    }

    /// Shows the endpoints in `off` as switched off, and no other.
    fn show_switches(&mut self, off: BTreeSet<ProviderId>) {
        self.custom.pending = self.custom.pending.take().map(|list| list.switched(&off));
        if let Some(list) = self.service.snapshot().custom_providers.clone() {
            let shown = list.clone().switched(&off);
            if shown != list {
                self.service.apply(ModelsCommand::CustomProvidersChanged(shown)).ok();
            }
        }
        self.custom.switched_off = off;
    }

    /// Whether no engine ever said which models it offers.
    pub(super) fn is_unknown(&self) -> bool {
        matches!(self.service.snapshot().engine.facts, EngineModelFacts::NotReady)
    }

    /// Asks which models there are once that was looked up.
    pub(super) const fn ask_again(&mut self) {
        self.is_asked = true;
    }

    /// The built-in providers and whether each has a key; none before the account is known.
    pub(super) fn byok_rows(&self, is_account_known: bool) -> Vec<feature_models::ByokProviderRow> {
        let keyed = is_account_known.then_some(&self.catalog.local_keyed_byok_providers);
        keyed.map(|keyed| models_binding::byok_rows(keyed)).unwrap_or_default()
    }
}

impl Own<'_, ModelsScope> {
    fn refuse_form(&mut self, window: WindowId, field: CustomProviderField) -> HostError {
        if let Some(form) = self.form(window) {
            form.problem = Some(FormProblem::Refused(field));
        }
        HostError::OperationRefused(Message::SettingsErrorInvalidInput)
    }

    fn form(&mut self, window: WindowId) -> Option<&mut CustomProviderForm> {
        self.window(window)?.form.as_mut()
    }
}

impl HostCore {
    pub(super) fn models_effect(&mut self, effect: ModelsEffect) -> Result<(), HostError> {
        match effect {
            ModelsEffect::FetchCatalog => self.begin_platform_list(),
            ModelsEffect::CatalogFetched(Ok(bytes)) => match self.platform_catalog_arrived(&bytes) {
                Ok(()) => self.platform_list_came(true),
                // One this build does not read leaves the one that is kept.
                Err(HostError::Models(_)) => self.platform_list_came(false),
                // Nobody had the time to keep it.
                Err(_) => self.platform_list_missed(CatalogFetchError::Unavailable),
            },
            ModelsEffect::CatalogFetched(Err(error)) => self.platform_list_missed(error),
            ModelsEffect::Unreached => self.platform_list_unreached(),
            ModelsEffect::WantProviders => self.begin_provider_list(),
            ModelsEffect::ProvidersFetched(found) => self.provider_list_came(found),
            ModelsEffect::ListSaved { seq, removed, written } => {
                let saved = self.custom_saved(seq, written);
                self.forget_removed(removed);
                return saved;
            }
            ModelsEffect::FormKeyed { save, stored } => return self.custom_form_keyed(*save, stored),
            ModelsEffect::FormWritten { save, seq, written } => {
                let stored = self.custom_saved(seq, written);
                return self.custom_form_ended(&save, stored);
            }
            ModelsEffect::LooseKeys => self.forget_loose_keys(),
            ModelsEffect::LooseKeysGone => self.register_when_due(),
            ModelsEffect::KeyEdited { edit, stored } => return self.provider_key_edited(&edit, stored),
            ModelsEffect::SwitchStored(off) => {
                let switching = &mut self.models.custom.switching;
                *switching = switching.saturating_sub(1);
                if let Some(confirmed) = &off {
                    self.models.custom.confirmed_switched_off.clone_from(confirmed);
                }
                // Only the last one knows what became of all of them.
                if *switching == 0 {
                    let shown = off.unwrap_or_else(|| self.models.custom.confirmed_switched_off.clone());
                    self.models.show_switches(shown);
                }
            }
            ModelsEffect::Restored { custom } => self.endpoints_restored(custom),
            ModelsEffect::EndpointsRead { custom } => {
                let before = self.models.known_endpoints();
                self.take_custom_document(custom);
                if self.models.known_endpoints() != before {
                    self.kernel.redraw();
                }
            }
            ModelsEffect::RegistrationRead { found, seen } => {
                // What an engine said meanwhile is newer.
                self.registration_read((seen == self.server.registrations()).then_some(found));
            }
            ModelsEffect::RestoreLost => {
                // The stored endpoints are not known, so no edit may replace them.
                self.models.custom.list = CustomListState::Unreadable;
                self.models_known();
            }
        }
        Ok(())
    }

    /// Hands the facts of the account to the models domain, which refuses those of an earlier one.
    pub(super) fn take_account_facts(&mut self, facts: AccountFacts) -> Result<(), ModelsError> {
        self.models.service.apply(ModelsCommand::AccountFactsArrived(facts)).map(|_| ())
    }

    /// The data root was emptied: a fresh domain over the same registrations takes what is stored now, the
    /// custom endpoint file and the platform's catalog being gone.
    pub(super) fn models_cleared(&mut self, engine: Registered, custom: StoredCustomProviders) {
        let epoch = self.account.epoch();
        let models = &mut self.models;
        models.catalog.clone_from(&models.start_catalog);
        models.service = ModelsScope::domain(&models.registration, &models.start_account, &models.catalog, epoch);
        models.custom.pending = None;
        models.custom.error = None;
        models.custom.switched_off.clear();
        models.custom.confirmed_switched_off.clear();
        models.custom.registers = None;
        models.keys = ByokKeyStatus::default();
        models.lists = Lists::default();
        self.endpoints_restored(custom);
        // Missing engine facts are reported by the snapshot itself.
        self.registration_read(Some(engine));
        self.keep_provider_list();
    }

    /// Reads the custom endpoint document on the host lane.
    pub(super) fn read_stored_endpoints(&mut self) -> Result<(), TaskSubmitError> {
        let (custom, left) = (self.models.custom.store.clone(), self.models.app_state.clone());
        let read = move || -> Settle<ModelsScope> {
            let (custom, off) = (custom.read_document(), switched_off(&left));
            Box::new(move |own, _, effects| {
                if let Some(off) = off {
                    own.custom.confirmed_switched_off.clone_from(&off);
                    own.custom.switched_off = off;
                }
                effects.look_again(ModelsEffect::Restored { custom });
                None
            })
        };
        let read = Job::on(LaneName::Host, read);
        self.queue(read.if_lost(|_, _, effects| effects.look_again(ModelsEffect::RestoreLost)))
    }

    /// Looks up on the host lane what an engine registers for whoever is signed in now, once for each: the one
    /// that runs, or what the last one of that account left while a new one would start with the same. What
    /// was known of another account is no answer, so until then it is not known which models there are.
    pub(super) fn look_up_registration(&mut self) {
        let (epoch, before) = (self.account.epoch(), self.models.registration_of);
        // A source that is no engine of this host says the same whoever is signed in.
        let is_fixed = before.is_some() && self.server.engine().is_none();
        if !self.start.account_known() || is_fixed || before == Some(epoch) {
            return;
        }
        self.models.registration_of = Some(epoch);
        self.models.is_registration_read = false;
        let (registration, seen) = (Arc::clone(&self.models.registration), self.server.registrations());
        let read = move || -> Settle<ModelsScope> {
            let found = registration.snapshot();
            Box::new(move |_, _, effects| {
                effects.raise(ModelsEffect::RegistrationRead { found, seen });
                None
            })
        };
        let lost = move |_: &mut Own<'_, ModelsScope>, _, effects: &mut Effects| {
            effects.raise(ModelsEffect::RegistrationRead { found: Err(CatalogError::Unavailable), seen });
        };
        let read = Job::on(LaneName::Host, read).within(&[Scope::Account]).if_lost(lost);
        if self.queue(read).is_err() {
            self.registration_read(Some(Err(CatalogError::Unavailable)));
        }
    }

    /// What an engine registers for whoever is signed in was looked up; `found` is what is not known better by
    /// now.
    fn registration_read(&mut self, found: Option<Registered>) {
        if let Some(found) = found {
            self.models.take_registration(found);
        }
        self.models.registration_of = Some(self.account.epoch());
        self.models.is_registration_read = true;
        self.kernel.redraw();
        self.models_known();
    }

    /// The engine that runs said which models it registered: they are in use from now on, and kept so that the
    /// next run knows them before it has an engine.
    pub(super) fn engine_registered(&mut self) {
        // One that is gone again changes nothing of what the last one said, and what is kept of it is not read
        // on a frame.
        if self.server.engine().is_some_and(|engine| engine.registration().is_none()) {
            return;
        }
        self.models.take_registration(self.models.registration.snapshot());
        let registration = Arc::clone(&self.models.registration);
        let keep = move || {
            // Without it the next run asks an engine again.
            registration.keep().ok();
            nothing::<ModelsScope>()
        };
        self.queue(Job::on(LaneName::Host, keep).lost_untold().by_itself()).ok();
    }

    /// `window` typed `text` in the field `field` of its form.
    pub(super) fn type_in_form(&mut self, window: WindowId, field: CustomProviderField, text: String) {
        if let Some(part) = self.own::<ModelsScope>().window(window) {
            part.change_form(|form| form.set_text(field, text));
        }
    }

    /// Asks the platform which models it offers this account and takes the answer into use, unless the
    /// account changed meanwhile. Without an answer the catalog that is in use stays.
    fn fetch_platform_catalog(&mut self) {
        let (Some(feed), Some((service, gateway))) = (self.models.catalog_feed.clone(), self.account.connection())
        else {
            return self.end_platform_list();
        };
        let (epoch, held) = (self.account.epoch(), service.snapshot().credential_generation);
        let fetch = move || -> Settle<ModelsScope> {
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
                effects.raise(ModelsEffect::CatalogFetched(found));
                None
            })
        };
        let fetch = Job::on(LaneName::Cloud, fetch).within(&[Scope::Account]).if_lost(|_, _, effects| {
            effects.raise(ModelsEffect::CatalogFetched(Err(CatalogFetchError::Unavailable)));
        });
        if self.submit(fetch).is_err() {
            self.platform_list_missed(CatalogFetchError::Unavailable);
        }
    }

    /// What the chat of `key` brings to the resolution of its model, with the default `settings` have. A message that
    /// came back brings the one it was sent with, which is who pays for it.
    pub(super) fn chat_choice(&self, key: &DraftKey, settings: &SettingsSnapshot) -> ChatChoice {
        let session = self.conversation.snapshot();
        let sent_with =
            session.drafts.get(key).filter(|draft| !(draft.text.is_empty() && draft.attachments.is_empty()));
        let sent_with = sent_with.and_then(|draft| Some((draft.model.as_ref()?, draft.variant.as_ref())));
        let bound = sent_with.or_else(|| session.bound_model(key));
        let pick = session.picked_models.get(key);
        ChatChoice {
            explicit: pick.map(|pick| pick.model.clone()),
            variant: pick.map_or_else(|| bound.and_then(|(_, variant)| variant.cloned()), |pick| pick.variant.clone()),
            session: match bound {
                Some((model, _)) => Some(SessionBinding::Model(model.clone())),
                None => key.session.as_ref().map(|_| SessionBinding::Unknown),
            },
            saved: Some(saved_default(settings)),
        }
    }

    /// What the chat `window` shows brings to the resolution of its model, or the window without one.
    fn window_choice(&self, window: WindowId, settings: &SettingsSnapshot) -> ChatChoice {
        if let Some(key) = self.draft_key(window) {
            return self.chat_choice(&key, settings);
        }
        let early: Option<ModelPick> =
            self.windows.get(&window).and_then(|state| state.parts.models().early_pick.clone());
        ChatChoice {
            explicit: early.as_ref().map(|pick| pick.model.clone()),
            variant: early.and_then(|pick| pick.variant),
            saved: Some(saved_default(settings)),
            ..ChatChoice::default()
        }
    }

    /// The models domain's facts resolved for the chat `window` shows by `settings`: what its pages show, its
    /// status bar says and its sends run on, all from the one revision that was committed last.
    pub(super) fn window_models(&self, window: WindowId, settings: &SettingsSnapshot) -> ModelsSnapshot {
        self.models.service.snapshot_for(&self.window_choice(window, settings))
    }

    /// The user picked `model` for the chat `window` shows, and for no other. A reasoning variant the chat
    /// had stays only if the model lists it.
    fn choose_model(&mut self, window: WindowId, model: ModelKey) -> Result<(), HostError> {
        let settings = self.settings.shared_snapshot();
        let asked = ChatChoice { explicit: Some(model.clone()), ..self.window_choice(window, &settings) };
        let variant = self.models.service.snapshot_for(&asked).variant;
        self.pick_model(window, ModelPick { model: model.clone(), variant });
        self.windows.show_picker(window, false);
        self.keep_last_used(window, model)
    }

    /// The user asked for `variant` of the model the chat of `window` is on, which picks the two together.
    fn choose_variant(&mut self, window: WindowId, variant: Option<ReasoningVariantId>) {
        let settings = self.settings.shared_snapshot();
        if let Some(model) = self.window_models(window, &settings).chat_model().cloned() {
            self.pick_model(window, ModelPick { model, variant });
        }
    }

    fn pick_model(&mut self, window: WindowId, pick: ModelPick) {
        if let Some(key) = self.draft_key(window) {
            self.conversation.pick_for_chat(key, pick);
        } else if let Some(part) = self.own::<ModelsScope>().window(window) {
            part.early_pick = Some(pick);
        }
    }

    /// What was picked in `window` before it had a chat is for the new chat it has now.
    pub(super) fn take_early_pick(&mut self, window: WindowId) {
        let Some(chat) = self.windows.get(&window).and_then(|state| state.chat.as_ref()) else { return };
        let key = DraftKey { window, workspace: chat.workspace.clone(), session: None };
        if let Some(pick) = self.own::<ModelsScope>().window(window).and_then(|part| part.early_pick.take()) {
            self.conversation.pick_for_chat(key, pick);
        }
    }

    /// Writes `model` down on the host lane as the one used last, for the list of the next run. A disk that
    /// refuses it changes nothing in this run, and `window` hears why.
    fn keep_last_used(&mut self, window: WindowId, model: ModelKey) -> Result<(), HostError> {
        let store = self.models.app_state.clone();
        let keep = Job::on(LaneName::Host, move || -> Settle<ModelsScope> {
            let kept = store.update(AppStateCommand::SetSelectedModel(Some(model)));
            Box::new(move |_, _, _| kept.err().map(HostError::AppState))
        })
        .asked_in(window)
        .across_engine();
        self.submit(keep).map_err(HostError::from)
    }

    /// Takes over from the account which built-in providers have a key: the pages list them by it, and the
    /// models domain judges by it. Before the stored keys are read nobody knows. A host without an engine
    /// of its own has the ones its catalog facts name.
    pub(super) fn sync_provider_keys(&mut self) {
        if !self.start.account_known() {
            return;
        }
        let Some(account) = self.account.service() else { return };
        self.models.keys = account.byok_status();
        let configured = self.models.keys.configured.clone();
        if self.server.engine().is_none() {
            return;
        }
        self.models.catalog.local_keyed_byok_providers = keyed_byok_providers(&configured, None);
        // It only replaces what was known.
        self.models.service.apply(ModelsCommand::ConfiguredByokChanged(configured)).ok();
    }

    /// Saves the key `window` typed for a built-in provider.
    fn save_provider_key(&mut self, window: WindowId) -> Result<(), HostError> {
        let Some(form) = self.own::<ModelsScope>().form(window).cloned().filter(|form| form.saving.is_none()) else {
            return Ok(());
        };
        let Some(provider) = form.built_in.clone() else { return Ok(()) };
        let Some(api_key) = models_binding::typed_key(&form) else {
            return Err(self.own::<ModelsScope>().refuse_form(window, CustomProviderField::ApiKey));
        };
        // Every job counts, so no other save has this number.
        let seq = self.kernel.submitted;
        let edit = KeyEdit { window, provider: provider.clone(), save: Some(seq) };
        self.edit_provider_key(edit, codepuppy_account::Command::SetByokKey { provider, api_key })?;
        if let Some(form) = self.own::<ModelsScope>().form(window) {
            form.saving = Some(seq);
            form.problem = None;
        }
        Ok(())
    }

    fn remove_provider_key(&mut self, window: WindowId, provider: ProviderId) -> Result<(), HostError> {
        let edit = KeyEdit { window, provider: provider.clone(), save: None };
        self.edit_provider_key(edit, codepuppy_account::Command::RemoveByokKey { provider })
    }

    /// Hands `command`, the change `edit` makes to the key table, to the account lane. It is one of the account that
    /// was there as it was asked for, and comes to nothing once that has gone.
    fn edit_provider_key(&mut self, edit: KeyEdit, command: codepuppy_account::Command) -> Result<(), HostError> {
        let service = self.account.service().cloned().ok_or(HostError::AccountUnavailable)?;
        let (window, unheard) = (edit.window, edit.clone());
        let store = move || -> Settle<ModelsScope> {
            let stored = service.apply(command).map(|_| ()).map_err(HostError::Account);
            Box::new(move |_, _, effects| {
                effects.look_again(ModelsEffect::KeyEdited { edit, stored });
                None
            })
        };
        let store = Job::on(LaneName::Account, store).asked_in(window).if_lost(move |_, _, effects| {
            effects.look_again(ModelsEffect::KeyEdited { edit: unheard, stored: Err(HostError::Interrupted) });
        });
        Ok(self.submit(store.for_its_account())?)
    }

    /// The key table was changed, or not. From here on the pages, the checks before a send and the engine
    /// go by what it holds. A form that still has what was saved closes; a failure keeps it open.
    fn provider_key_edited(&mut self, edit: &KeyEdit, ended: Result<(), HostError>) -> Result<(), HostError> {
        if ended.is_ok() {
            self.forget_tests(&edit.provider);
        }
        self.publish_account();
        self.hand_over_keys();
        if let Some(part) = self.own::<ModelsScope>().window(edit.window) {
            let saved =
                |form: &CustomProviderForm| edit.save.is_some_and(|seq| form.is_saving(Some(&edit.provider), seq));
            part.form = match part.form.take() {
                Some(form) if saved(&form) => ended.as_ref().err().map(|error| CustomProviderForm {
                    saving: None,
                    problem: Some(problem_after(error)),
                    ..form
                }),
                open => open,
            };
        }
        if ended.is_ok() && edit.save.is_some() {
            self.register_own_models(edit.window);
        }
        ended
    }

    /// Hands an engine that runs the credentials as they are now. Nobody waits for its word: whatever it
    /// says, the first request that finds it without work gets an engine that was started with them.
    fn hand_over_keys(&mut self) {
        if self.server.interactive().is_none() {
            return;
        }
        let Some(engine) = self.server.engine().cloned() else { return };
        let hand_over = Job::on(LaneName::Engine, move || {
            engine.push_credentials(EnginePurpose::Interactive, Duration::ZERO);
            nothing::<ModelsScope>()
        });
        self.submit(hand_over).ok();
    }

    /// Keeps each custom endpoint's key flag in step with the BYOK key table.
    pub(super) fn sync_custom_credentials(&mut self) {
        let keyed = self.keyed_services();
        let Some(list) = self.models.service.snapshot().custom_providers.clone() else { return };
        for entry in list.entries() {
            let has_credential = keyed.contains(&models_binding::place_of(entry));
            if entry.has_credential != has_credential {
                let edit = CustomProviderEdit::SetCredential { provider_id: entry.provider_id.clone(), has_credential };
                // The endpoint exists, so changing its key flag cannot fail.
                self.models.service.apply(ModelsCommand::EditCustomProviders(edit)).ok();
            }
        }
    }

    /// Validates `edit` against the latest list and queues the save of the result. A refused edit writes
    /// nothing; the models domain takes the list once it is on disk.
    pub(super) fn submit_custom_edit(
        &mut self,
        window: Option<WindowId>,
        edit: CustomProviderEdit,
    ) -> Result<(), HostError> {
        let refused = |error| HostError::Models(ModelsError::CustomProvider(error));
        let known = self.models.latest_custom_list()?;
        let next = known.apply(edit.clone()).map_err(refused)?;
        let removed = match &edit {
            CustomProviderEdit::Remove(provider) => Some(provider.clone()),
            _ => None,
        };
        let write = self.models.custom_write(move |stored| match edit {
            // It is gone, as was asked for.
            CustomProviderEdit::Remove(provider) if !stored.contains(&provider) => Ok(stored.clone()),
            CustomProviderEdit::Replace(typed) => stored.with(known.get(&typed.provider_id), typed),
            edit => stored.apply(edit),
        });
        let (seq, unheard_of) = (self.models.custom.seq + 1, removed.clone());
        // A refused save changes nothing: the list stays as it was and the edit can be made again.
        let save = move || -> Settle<ModelsScope> {
            let written = write();
            Box::new(move |_, _, effects| {
                effects.look_again(ModelsEffect::ListSaved { seq, removed, written });
                effects.look_again(ModelsEffect::LooseKeys);
                None
            })
        };
        // The endpoint document belongs to the data root, not to an account: what is on disk is always the
        // models domain's list.
        let save = Job::on(LaneName::Host, save).asked_in(window).lost_untold();
        self.submit(save.if_lost(move |_, _, effects| {
            effects.look_again(ModelsEffect::ListSaved { seq, removed: unheard_of, written: unheard() });
            effects.look_again(ModelsEffect::LooseKeys);
        }))?;
        self.models.custom_queued(seq, next);
        Ok(())
    }

    /// Opens the form of `window` with the stored endpoint `provider`. A form that is open for it
    /// already keeps what was typed.
    fn edit_custom_form(&mut self, window: WindowId, provider: &ProviderId) -> Result<(), HostError> {
        let list = self.models.latest_custom_list()?;
        // Removed since the row was drawn.
        let Some(entry) = list.get(provider) else { return Ok(()) };
        if let Some(part) = self.own::<ModelsScope>().window(window) {
            let open = part.form.as_ref().and_then(|form| form.editing.as_ref());
            if open != Some(provider) {
                part.open_form_over(Some(entry.clone()), Some(models_binding::form_of(entry)));
            }
        }
        Ok(())
    }

    /// Has a damaged endpoint document kept as a copy and taken away, so that the next endpoint starts a new
    /// one. What was typed stays in its form.
    fn repair_endpoints(&mut self, window: WindowId) -> Result<(), HostError> {
        let store = self.models.custom.store.clone();
        let repair = move || -> Settle<ModelsScope> {
            // Another window may have done it and saved an endpoint since.
            let is_damaged = list_in(&store.read_document(), &BTreeSet::new()) == Err(CustomListState::Damaged);
            let aside = if is_damaged { store.set_aside() } else { Ok(()) };
            let custom = store.read_document();
            Box::new(move |_, _, effects| {
                effects.look_again(ModelsEffect::Restored { custom });
                let failure = aside.err()?;
                Some(HostError::CustomProvidersNotSaved(Some(CustomProvidersDocumentError::Storage(failure))))
            })
        };
        Ok(self.submit(Job::on(LaneName::Host, repair).asked_in(window))?)
    }

    /// Stores the key that goes with the endpoint `window` typed when there is one, then the endpoint. A field the
    /// models domain does not admit is named and nothing is written. What is stored is read as it is written, so it need
    /// not be known here.
    fn save_custom_form(&mut self, window: WindowId) -> Result<(), HostError> {
        let known = self.models.latest_custom_list().unwrap_or_default();
        let taken = self.models.custom.keyed_saves.values().map(|(_, service)| service.provider.clone()).collect();
        let mut own = self.own::<ModelsScope>();
        let Some(part) = own.window(window) else { return Ok(()) };
        let Some(mut form) = part.form.clone().filter(|form| form.saving.is_none()) else { return Ok(()) };
        let read = part.read.clone();
        let typed = match models_binding::endpoint_in(&known, &taken, read.get().as_ref(), &form) {
            Ok(typed) => typed,
            Err(field) => return Err(own.refuse_form(window, field)),
        };
        let service = models_binding::place_of(&typed);
        // Every job counts, so no other save has this number.
        let seq = self.kernel.submitted;
        // From here on it is this endpoint: what is typed next changes it.
        form.editing = Some(service.provider.clone());
        if let Some(open) = self.own::<ModelsScope>().form(window) {
            open.editing.clone_from(&form.editing);
            open.saving = Some(seq);
            open.problem = None;
        }
        let key = models_binding::typed_key(&form)
            .or_else(|| self.stored_key(window, &form).filter(|(at, _)| *at != service)?.1);
        let save = FormSave { window, seq, typed, read, service, key: None };
        let begun = match key {
            Some(key) => self.store_form_key(save.clone(), key),
            None => {
                let (seq, next, write) = self.form_write(save.clone());
                self.submit(write).map(|_| self.models.custom_queued(seq, next)).map_err(HostError::from)
            }
        };
        begun.or_else(|error| self.custom_form_ended(&save, Err(error)))
    }

    /// The key the `form` of `window` stands for without one, and the address it is stored for. It goes along to
    /// an address that was typed, but not once another window gives the endpoint another key.
    fn stored_key(&self, window: WindowId, form: &CustomProviderForm) -> Option<(ServiceAt, Option<Redacted<String>>)> {
        let list = self.models.service.snapshot().custom_providers.as_ref()?;
        let service = models_binding::place_of(list.get(form.editing.as_ref()?)?);
        let mut saves = self.models.custom.keyed_saves.values();
        let is_behind = form.is_behind || saves.any(|(of, saved)| *of != window && saved.provider == service.provider);
        let goes_there = !is_behind || service.address == form.base_url.trim();
        let key = self.account.service()?.service_key(&service).filter(|_| goes_there);
        Some((service, key))
    }

    /// Puts `api_key` for the endpoint of `save` into the key table of the account it was typed under, and of no
    /// other.
    fn store_form_key(&mut self, mut save: FormSave, api_key: Redacted<String>) -> Result<(), HostError> {
        let account = self.account.service().cloned().ok_or(HostError::AccountUnavailable)?;
        let (window, seq, service) = (save.window, save.seq, save.service.clone());
        let lost = Box::new(save.clone());
        let store = move || -> Settle<ModelsScope> {
            let (service, before) = (save.service.clone(), account.service_key(&save.service));
            let stored = account.apply(codepuppy_account::Command::SetServiceKey { service, api_key: api_key.clone() });
            save.key = stored.is_ok().then_some((api_key, before));
            let stored = stored.map(|_| ()).map_err(HostError::Account);
            Box::new(move |_, _, effects| {
                effects.settle(ModelsEffect::FormKeyed { save: Box::new(save), stored });
                effects.look_again(ModelsEffect::LooseKeys);
                None
            })
        };
        let store = Job::on(LaneName::Account, store).asked_in(window).within(&[Scope::Account]).for_its_account();
        self.submit(store.if_lost(move |_, _, effects| {
            effects.settle(ModelsEffect::FormKeyed { save: lost, stored: Err(HostError::Interrupted) });
            effects.look_again(ModelsEffect::LooseKeys);
        }))?;
        self.models.custom.keyed_saves.insert(seq, (window, service));
        Ok(())
    }

    /// The write of the endpoint of `save` into what is stored by then: its number, the list as it is known until then
    /// and the job.
    fn form_write(&mut self, save: FormSave) -> (u64, CustomProvidersV1, Job<ModelsScope>) {
        let FormSave { window, typed, read, key, .. } = save.clone();
        let (known, is_keyed) = (self.models.latest_custom_list().unwrap_or_default(), key.is_some());
        let next = known.with(known.get(&typed.provider_id), typed.clone()).unwrap_or_else(|_| known.clone());
        let write = self.models.custom_write({
            let (read, typed) = (read.clone(), typed.clone());
            move |stored| match read.get() {
                read if is_keyed => stored.with_its_key(read.as_ref(), typed),
                read => stored.with(read.as_ref(), typed),
            }
        });
        let write = move || {
            let written = write();
            if written.is_ok() {
                read.put(Some(&typed));
            }
            written
        };
        let seq = self.models.custom.seq + 1;
        let save = Box::new(save);
        let lost = save.clone();
        let store = move || -> Settle<ModelsScope> {
            let written = write();
            Box::new(move |_, _, effects| {
                effects.settle(ModelsEffect::FormWritten { save, seq, written });
                effects.look_again(ModelsEffect::LooseKeys);
                None
            })
        };
        let store = Job::on(LaneName::Host, store).asked_in(window).within(&[Scope::Account]);
        let store = store.if_lost(move |_, _, effects| {
            effects.settle(ModelsEffect::FormWritten { save: lost, seq, written: unheard() });
            effects.look_again(ModelsEffect::LooseKeys);
        });
        (seq, next, store)
    }

    /// The key of a form save is stored, or not. Its endpoint follows, which puts the key into force.
    fn custom_form_keyed(&mut self, save: FormSave, stored: Result<(), HostError>) -> Result<(), HostError> {
        match stored {
            Ok(()) => {
                let (seq, next, write) = self.form_write(save);
                // Before it goes on: nobody may take it, which settles it at once.
                self.models.custom_queued(seq, next);
                self.go_on(write)
            }
            Err(error) => self.custom_form_ended(&save, Err(error)),
        }
    }

    /// A form save is over. The form closes once everything typed into it is stored; text typed since
    /// keeps it open, and so does a failure, which leaves the endpoint the key it had.
    fn custom_form_ended(&mut self, save: &FormSave, ended: Result<(), HostError>) -> Result<(), HostError> {
        self.models.custom.keyed_saves.remove(&save.seq);
        if let Err(error) = &ended {
            self.undo_form_key(save, error);
        }
        self.sync_provider_keys();
        self.sync_custom_credentials();
        let provider = &save.service.provider;
        let known = self.models.latest_custom_list().unwrap_or_default();
        let mut is_id_taken = false;
        if let Some(part) = self.own::<ModelsScope>().window(save.window) {
            let form = part.form.take();
            part.form = form.filter(|form| ended.is_err() || !form.is_saving(None, save.seq));
            if let (Err(error), Some(form)) = (&ended, part.form.as_mut()) {
                if let HostError::CustomProvidersNotSaved(None) = error {
                    // It was read again: what is typed next changes what is there.
                    part.read.put(known.get(provider));
                }
                if form.is_saving(None, save.seq) {
                    if let HostError::Models(ModelsError::CustomProvider(CustomProviderError::Changed(clash))) = error {
                        // Here it says what is stored, so whoever saves it again means it.
                        part.read.put(clash.stored.as_ref());
                        let (api_key, is_behind) = (std::mem::take(&mut form.api_key), form.is_behind);
                        *form = CustomProviderForm { api_key, is_behind, ..models_binding::form_of(&clash.typed) };
                    }
                    is_id_taken = form.id.trim().is_empty()
                        && matches!(
                            error,
                            HostError::Models(ModelsError::CustomProvider(CustomProviderError::DuplicateProvider(_)))
                        );
                    form.saving = None;
                    form.problem = form.problem.take().or(Some(problem_after(error)));
                }
                if part.read.get().is_none() && form.editing.as_ref() == Some(provider) {
                    form.editing = None;
                }
            }
        }
        if is_id_taken {
            // It was made of the name, and by now it is known what is stored.
            return self.save_custom_form(save.window);
        }
        if ended.is_ok() {
            if save.key.is_some() {
                self.change_forms_of(provider, |of, form| form.is_behind |= of != save.window);
            }
            self.forget_tests(provider);
            self.models.custom.registers = Some(save.window);
        }
        ended
    }

    /// `save` failed with `error`: its endpoint has the key again that it had before, unless a later save took the
    /// key over or nobody can tell what is stored.
    fn undo_form_key(&mut self, save: &FormSave, error: &HostError) {
        let is_open = matches!(error, HostError::Interrupted | HostError::CustomProvidersNotSaved(None));
        let queued = self.models.custom.pending.as_ref().and_then(|list| list.get(&save.service.provider));
        let is_taken = queued.is_some_and(|entry| models_binding::place_of(entry) == save.service);
        let (Some((stored, before)), Some(account)) = (save.key.clone(), self.account.service().cloned()) else {
            return;
        };
        if is_open || is_taken {
            return;
        }
        let undo = codepuppy_account::Command::UndoServiceKey { service: save.service.clone(), stored, before };
        let undo = Job::on(LaneName::Account, move || {
            // What cannot be taken back is for an address no endpoint has, or was typed for the one it has.
            account.apply(undo).ok();
            nothing::<ModelsScope>()
        });
        self.submit(undo).ok();
    }

    /// Changes the form of every window that has one open for the endpoint `provider`.
    fn change_forms_of(&mut self, provider: &ProviderId, change: impl Fn(WindowId, &mut CustomProviderForm)) {
        for window in self.windows.ids() {
            let mut own = self.own::<ModelsScope>();
            if own.form(window).is_some_and(|form| form.editing.as_ref() == Some(provider)) {
                own.window(window).into_iter().for_each(|part| part.change_form(|form| change(window, form)));
            }
        }
    }

    /// Forgets the switch and the tests of the endpoint the user removed, once it is gone. Its key goes with those that
    /// no endpoint has any more. One that another program took out may be there again.
    fn forget_removed(&mut self, removed: Option<ProviderId>) {
        let known = self.models.service.snapshot().custom_providers.as_ref();
        let Some(provider) = removed.filter(|provider| known.is_none_or(|list| !list.contains(provider))) else {
            return;
        };
        self.keep_switch(None, provider.clone(), true).ok();
        self.forget_tests(&provider);
    }

    /// Forgets the keys of every address no endpoint has any more. One that is on its way to an endpoint stays, and
    /// all of them while it is not known which endpoints there are. The window that saved hears why one could not
    /// go, or the newest.
    fn forget_loose_keys(&mut self) {
        let custom = &self.models.custom;
        let is_known = matches!(custom.list, CustomListState::Loaded | CustomListState::NotStored);
        let lists = self.models.service.snapshot().custom_providers.iter().chain(&custom.pending);
        let kept = lists.flat_map(CustomProvidersV1::entries).map(models_binding::place_of);
        let kept: BTreeSet<ServiceAt> =
            kept.chain(custom.keyed_saves.values().map(|(_, service)| service.clone())).collect();
        let loose = is_known && !self.keyed_services().is_subset(&kept);
        let Some(service) = self.account.service().cloned().filter(|_| loose) else {
            return self.register_when_due();
        };
        let window = custom.registers.or_else(|| self.windows.newest());
        let forget = move || -> Settle<ModelsScope> {
            let gone = service.apply(codepuppy_account::Command::KeepServiceKeys(kept));
            Box::new(move |_, _, effects| {
                effects.look_again(ModelsEffect::LooseKeysGone);
                gone.err().map(HostError::Account)
            })
        };
        let forget = Job::on(LaneName::Account, forget).asked_in(window);
        let forget = forget.if_lost(|_, _, effects| effects.look_again(ModelsEffect::LooseKeysGone));
        if let (Err(error), Some(window)) = (self.submit(forget), window) {
            self.windows.tell(window, error.into());
            self.register_when_due();
        }
    }

    /// Has the models of a saved endpoint registered, now that the keys an engine starts with are the ones that
    /// stay, or the clear is over that ran meanwhile.
    pub(super) fn register_when_due(&mut self) {
        if let Some(window) = self.models.custom.registers.take() {
            self.register_own_models(window);
        }
    }

    /// Whether the engine has work of the user it must not lose.
    fn engine_at_work(&self) -> bool {
        let turns = self.server.engine().is_some_and(|engine| !engine.running_turns().is_empty());
        let lanes = &self.kernel.lanes;
        let sends = std::iter::once(&lanes.prompt).chain(&lanes.command).any(|lane| lane.pending() > 0);
        turns || sends || self.conversation.is_starting()
    }

    /// Stops the engine when it still has the models as they were before the user changed the custom
    /// endpoints or the platform its offer, so that the request at hand starts one that has them as they
    /// are. An engine at work goes on; the first request after its work replaces it.
    pub(super) fn retire_outdated_engine(&self) {
        if let Some(engine) = self.server.engine().filter(|_| !self.engine_at_work()) {
            engine.renew_for_files();
        }
    }

    /// Asks for an engine that was started with the user's own endpoints and keys as they are now, so
    /// that it registers their models. What it registered arrives with [`Self::follow_engine`]. While
    /// the engine works nothing is asked: replacing it would end that work.
    pub(super) fn register_own_models(&mut self, window: WindowId) {
        // A clear that runs removes what an engine would be started on; it is asked behind it.
        if self.may_begin().is_err() {
            self.models.custom.registers = Some(window);
            return;
        }
        let Some(engine) = self.server.engine().cloned() else { return };
        if self.engine_at_work() {
            return;
        }
        self.retire_outdated_engine();
        let demand = EngineDemand { subject: "models.register", ..DISCOVERY };
        let register = move || -> Settle<ModelsScope> {
            let started = engine.request_blocking(LeaseOwner::Application, demand).map(|held| engine.give_back(held));
            Box::new(move |_, _, _| started.err().map(|error| not_started(&error)))
        };
        // A lane that takes nothing now is asked again by the next send on such a model.
        self.submit(Job::on(LaneName::Engine, register).asked_in(window)).ok();
    }

    /// Switches a custom endpoint on or off. The endpoint document has no switch, so the state of the
    /// application keeps which are off; an endpoint starts switched on.
    pub(super) fn toggle_custom(
        &mut self,
        window: Option<WindowId>,
        provider_id: ProviderId,
        enabled: bool,
    ) -> Result<(), HostError> {
        let refused = |error| HostError::Models(ModelsError::CustomProvider(error));
        let in_models =
            self.models.service.snapshot().custom_providers.as_ref().is_some_and(|list| list.contains(&provider_id));
        let pending = self.models.custom.pending.as_ref().filter(|pending| pending.contains(&provider_id));
        let edit = CustomProviderEdit::SetEnabled { provider_id: provider_id.clone(), enabled };
        let is_pending = pending.is_some();
        if let Some(pending) = pending {
            // An endpoint queued for saving takes its switch along when it is saved.
            self.models.custom.pending = Some(pending.apply(edit.clone()).map_err(refused)?);
        }
        if in_models || !is_pending {
            self.models.service.apply(ModelsCommand::EditCustomProviders(edit))?;
        }
        self.keep_switch(window, provider_id, enabled)
    }

    /// Writes down on the host lane whether `service` is switched off. Where that is refused the switch goes
    /// back to what is stored, which is what the next run finds, and `window` hears why.
    fn keep_switch(&mut self, window: Option<WindowId>, service: ProviderId, enabled: bool) -> Result<(), HostError> {
        let before = self.models.custom.switched_off.clone();
        let off = &mut self.models.custom.switched_off;
        let is_changed = if enabled { off.remove(&service) } else { off.insert(service.clone()) };
        if !is_changed {
            return Ok(());
        }
        let store = self.models.app_state.clone();
        let keep = move || -> Settle<ModelsScope> {
            let kept = store.update(AppStateCommand::SetServiceOff { service, is_off: !enabled });
            let off = kept.as_ref().ok().map(|state| state.services_off.clone()).or_else(|| switched_off(&store));
            Box::new(move |_, _, effects| {
                effects.settle(ModelsEffect::SwitchStored(off));
                kept.err().map(HostError::AppState)
            })
        };
        let keep = Job::on(LaneName::Host, keep).asked_in(window).across_engine();
        let keep = keep.if_lost(|_, _, effects| effects.settle(ModelsEffect::SwitchStored(None)));
        if let Err(refused) = self.submit(keep) {
            self.models.show_switches(before);
            return Err(refused.into());
        }
        self.models.custom.switching += 1;
        Ok(())
    }

    /// A custom endpoint save finished: what is on disk is the models domain's list. An unconfirmed
    /// write is read back, so the list is never ahead of or behind the file. Returns why the save is
    /// not known to have worked.
    pub(super) fn custom_saved(&mut self, seq: u64, written: WrittenCustomList) -> Result<(), HostError> {
        if seq == self.models.custom.seq {
            self.models.custom.pending = None;
        }
        let failure = match written {
            // The keys are not part of the document; the ones in memory stay.
            Ok(saved) => {
                self.take_custom_list(saved);
                self.sync_custom_credentials();
                return Ok(());
            }
            Err(NotWritten::Refused(refusal, stored)) => {
                self.take_stored_list(stored);
                self.sync_custom_credentials();
                HostError::Models(ModelsError::CustomProvider(refusal))
            }
            Err(NotWritten::Unread(state)) => {
                self.models.custom.list = state;
                unread_list(state)
            }
            Err(NotWritten::Failed(MutationFailure::Definite { error })) => {
                HostError::CustomProvidersNotSaved(Some(error))
            }
            Err(NotWritten::Failed(MutationFailure::Ambiguous { .. })) => {
                self.read_custom_providers();
                HostError::CustomProvidersNotSaved(None)
            }
        };
        self.models.custom.error = Some(failure.clone());
        Err(failure)
    }

    /// Makes `list`, which is on disk, the models domain's. The forms that are open follow it where nothing is typed.
    fn take_custom_list(&mut self, list: CustomProvidersV1) {
        self.models.custom.list = CustomListState::Loaded;
        for window in self.windows.ids() {
            if let Some(part) = self.own::<ModelsScope>().window(window) {
                list.entries().iter().for_each(|now| part.follow(now));
            }
        }
        // A validated list always replaces the one before.
        let list = list.switched(&self.models.custom.switched_off);
        self.models.service.apply(ModelsCommand::CustomProvidersChanged(list)).ok();
    }

    /// Reads what is stored about models here: the custom endpoint document, the platform catalog and
    /// what else an earlier run left, with the keys there are.
    pub(super) fn load_custom_providers(&mut self) {
        let off = switched_off(&self.models.app_state).unwrap_or_default();
        self.models.custom.confirmed_switched_off.clone_from(&off);
        self.models.custom.switched_off = off;
        self.read_custom_providers();
        let stored = StoredCatalog::at(&self.platform_catalog_path());
        self.models.take_stored_catalog(stored);
        self.sync_provider_keys();
        if let Some(engine) = self.server.engine() {
            self.models.service.apply(ModelsCommand::StoredModelsArrived(engine.stored_models())).ok();
        }
    }

    /// Reads on the host lane what an earlier run left of the models, now that it is known which providers
    /// have a key. The pages show them from then on and say what each lacks; no engine is started for it.
    pub(super) fn restore_stored_models(&mut self) {
        let (engine, left) = (self.server.engine().cloned(), self.models.app_state.clone());
        let read = move || -> Settle<ModelsScope> {
            let stored = engine.map(|engine| engine.stored_models());
            let last_used = left.read().ok().and_then(|document| document.state().window.selected_model);
            Box::new(move |own, _, effects| {
                // It fills in only what this run does not know yet.
                if let Some(stored) = stored {
                    own.service.apply(ModelsCommand::StoredModelsArrived(stored)).ok();
                }
                if let Some(model) = last_used {
                    own.service.apply(ModelsCommand::LastUsed(model)).ok();
                }
                effects.look_again(ModelsEffect::WantProviders);
                None
            })
        };
        // An engine tells what a full lane does not read.
        if self.queue(Job::on(LaneName::Host, read)).is_err() {
            self.begin_provider_list();
        }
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
        self.data_clear.root().join(codepuppy_storage::relative_path(LayoutKey::LiveModels))
    }

    /// Takes `bytes`, a platform catalog as `GET /v1/models` answers it, into use and keeps it for the
    /// next start, which reads it back the same way. Anything else is refused and changes nothing.
    fn platform_catalog_arrived(&mut self, bytes: &[u8]) -> Result<(), HostError> {
        let platform = platform_catalog(bytes)?;
        let (path, bytes, engine) = (self.platform_catalog_path(), bytes.to_vec(), self.server.engine().cloned());
        let keep = move || -> Settle<ModelsScope> {
            let kept = matches!(codepuppy_storage::read_raw(&path), Ok(RawReadOutcome::Bytes(kept)) if kept == bytes);
            // A catalog that could not be kept is fetched again; the file before stays whole. The same one is
            // written again too: the file says when the platform sent it.
            let written =
                codepuppy_storage::write_durable(&path, &bytes, Confidentiality::Ordinary, &PlatformWriteHardening);
            if let Some(engine) = engine.filter(|_| !kept && written.is_ok()) {
                engine.list_kept();
            }
            nothing()
        };
        self.submit(Job::on(LaneName::Host, keep))?;
        self.models.take_platform_catalog(platform);
        self.kernel.redraw();
        Ok(())
    }

    /// Reads the kept platform catalog back on the host lane. One that is fetched meanwhile is newer.
    fn restore_platform_catalog(&mut self) {
        let (path, before) = (self.platform_catalog_path(), self.models.catalog.catalog.clone());
        let read = move || -> Settle<ModelsScope> {
            let stored = StoredCatalog::at(&path);
            Box::new(move |own, _, _| {
                if own.catalog.catalog == before {
                    own.take_stored_catalog(stored);
                }
                None
            })
        };
        // The next fetch brings what a full lane does not read.
        self.queue(Job::on(LaneName::Host, read)).ok();
    }

    /// Takes the endpoint document the start read, and has the platform catalog read behind it.
    fn endpoints_restored(&mut self, custom: StoredCustomProviders) {
        self.take_custom_document(custom);
        self.restore_platform_catalog();
        self.models_known();
    }

    /// Part of what is stored is known, or it is known that it cannot be read. Once all of it is, whoever asked
    /// for models or sent on one before gets the answer.
    pub(super) fn models_known(&mut self) {
        if !self.models.is_known() {
            return;
        }
        if std::mem::take(&mut self.models.is_asked) {
            self.discover_models();
        }
        self.follow_waiting_sends();
    }

    /// Starts the engine to learn which models it offers, when no run of it ever said. Its answer
    /// arrives with [`Self::follow_engine`].
    pub(super) fn discover_models(&mut self) {
        // What the last run registered may still be on its way from the disk; the question is kept then.
        // A clear that runs removes what an engine would be started on; it is asked behind it.
        let is_known = self.models.is_known() && self.may_begin().is_ok();
        self.models.is_asked |= self.models.is_unknown() && !is_known;
        if !self.models.is_unknown() || !is_known {
            return;
        }
        // Without an engine the page keeps saying that no model is known.
        if let Some(engine) = self.server.engine() {
            engine.prewarm(DISCOVERY).ok();
        }
    }

    fn take_custom_document(&mut self, stored: StoredCustomProviders) {
        match list_in(&stored, &self.keyed_services()) {
            Ok(stored) => self.take_stored_list(stored),
            Err(state) => self.models.custom.list = state,
        }
    }

    /// Takes the list that is stored, or that there is none.
    fn take_stored_list(&mut self, stored: Option<CustomProvidersV1>) {
        let is_stored = stored.is_some();
        // The document of a list that is in use may have been taken away.
        let is_in_use = self.models.service.snapshot().custom_providers.is_some();
        if let Some(list) = stored.or_else(|| is_in_use.then(CustomProvidersV1::default)) {
            self.take_custom_list(list);
        }
        if !is_stored {
            self.models.custom.list = CustomListState::NotStored;
        }
    }

    /// Reads the endpoint document once more: another program may have written it. A lane that is full leaves what is
    /// known, and the next look asks again.
    pub(super) fn look_at_endpoints(&mut self) {
        if self.models.custom.list == CustomListState::NotRead {
            return;
        }
        let store = self.models.custom.store.clone();
        let read = move || -> Settle<ModelsScope> {
            let custom = store.read_document();
            Box::new(move |_, _, effects| {
                effects.look_again(ModelsEffect::EndpointsRead { custom });
                None
            })
        };
        self.submit(Job::on(LaneName::Host, read).within(&[Scope::Root])).ok();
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
        // The picker searches with the window's query.
        props.picker = state.summary.picker_open.then(|| feature_models::PickerProps {
            byok_providers: self.models.byok_rows(self.start.account_known()),
            form: state.parts.models().form.clone(),
            is_custom_damaged: self.models.custom.list == CustomListState::Damaged,
            ..models_binding::picker_props(models, &state.parts.models().picker_query)
        });
        props
    }

    /// Why the last send of the chat `window` shows stopped before the engine. A blocked one says so only while
    /// the models domain still blocks for it.
    pub(super) fn stopped_send(&self, window: WindowId, models: &ModelsSnapshot) -> Option<SendNotice> {
        match self.conversation.unsent(&self.draft_key(window)?)? {
            Unsent::Stopped(SendNotice::Blocked(reason)) if models.send_block != Some(*reason) => None,
            Unsent::Stopped(notice) => Some(*notice),
            Unsent::Refused(_) => None,
        }
    }
}

/// The model of new chats `settings` have.
pub(super) fn saved_default(settings: &SettingsSnapshot) -> SavedDefault {
    settings.ui.as_ref().and_then(|ui| codepuppy_models::saved_default(&ui.value.models))
}

impl DesktopHost {
    /// Re-reads the engine registration facts from the current source.
    pub fn refresh_models(&self) -> Result<ModelsSnapshot, ModelsError> {
        let mut core = self.core.borrow_mut();
        core.kernel.redraw();
        core.models.service.refresh().cloned()
    }

    /// Swaps the registration source (replay or file) and reads it.
    pub fn replace_registration(&self, source: Box<dyn RegistrationSource>) -> Result<ModelsSnapshot, ModelsError> {
        let mut core = self.core.borrow_mut();
        core.kernel.redraw();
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

    /// A press on the page 「模型与服务商」, or on the one with the picker, its open picker included.
    pub fn models_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let action = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            let settings = core.settings.shared_snapshot();
            match state.pressed(|drawn| drawn.page.as_ref()) {
                Some(PresentedPage::Providers(drawn)) => feature_models::providers::intent_action(drawn, intent),
                Some(PresentedPage::Models(drawn)) => feature_models::intent_action(drawn, intent),
                _ if state.parts.models().shows_providers() => {
                    let models = core.window_models(window, &settings);
                    let props = core.providers_props(state, &settings, &models);
                    feature_models::providers::intent_action(&props, intent)
                }
                _ => {
                    let models = core.window_models(window, &settings);
                    feature_models::intent_action(&core.models_props(window, state, &settings, &models), intent)
                }
            }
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
        match action {
            PickerAction::SetSearchQuery(_) => core.windows.redraw(window),
            _ => core.kernel.redraw(),
        }
        let mut own = core.own::<ModelsScope>();
        let part = own.window(window).ok_or(HostError::UnknownWindow)?;
        match action {
            PickerAction::SetSearchQuery(query) => part.picker_query = query,
            PickerAction::Select(model) => core.choose_model(window, model)?,
            PickerAction::SelectVariant(variant) => core.choose_variant(window, variant),
            PickerAction::ToggleCustomProvider { provider_id, enabled } => {
                core.toggle_custom(Some(window), provider_id, enabled)?;
            }
            // The removal is saved on the background worker; the models list follows the saved file.
            PickerAction::RemoveCustomProvider(provider_id) => {
                core.submit_custom_edit(Some(window), CustomProviderEdit::Remove(provider_id))?;
            }
            PickerAction::AddCustomProvider => {
                // A form that is open for an endpoint already keeps what was typed.
                let open = part.form.take().filter(|form| form.built_in.is_none());
                part.open_form(Some(open.unwrap_or_default()));
                core.switch_surface(window, Surface::Models);
                core.windows.show_picker(window, true);
            }
            PickerAction::EditCustomProvider(provider_id) => core.edit_custom_form(window, &provider_id)?,
            PickerAction::SetCustomProviderProtocol(protocol) => {
                part.change_form(|form| form.set_protocol(protocol));
            }
            PickerAction::SaveCustomProvider => core.save_custom_form(window)?,
            PickerAction::CancelCustomProvider => part.open_form(None),
            PickerAction::RepairCustomProviders => core.repair_endpoints(window)?,
            PickerAction::EditByokKey(provider) => {
                let open = part.form.take();
                let open = open.filter(|form| form.built_in.as_ref() == Some(&provider));
                part.open_form(Some(open.unwrap_or_else(|| CustomProviderForm::for_key_of(provider))));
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
        core.kernel.redraw();
        // The edit changes the stored list, so that is read first.
        core.finish_endpoints()?;
        match edit {
            CustomProviderEdit::SetEnabled { provider_id, enabled } => {
                core.toggle_custom(None, provider_id, enabled)?
            }
            CustomProviderEdit::SetCredential { .. } => {
                // A key flag follows the BYOK key table; it is never edited by hand.
                return Err(HostError::Models(ModelsError::CustomProvider(CustomProviderError::NotLoaded)));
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
        match action {
            ModelsAction::AppendDraft(_) | ModelsAction::DeleteBackward | ModelsAction::TogglePicker => {
                core.windows.redraw(window);
            }
            _ => core.kernel.redraw(),
        }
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
        core.submit_prompt(window, key, directory, delivery, &settings)
    }

    /// What the start found in the custom endpoint document.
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
        document: Option<Vec<u8>>,
        keys: ByokKeyStatus,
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
            let keys = self.0.account.lock().unwrap().byok_status();
            self.0.read.lock().unwrap().push(StartRead { document: read(&self.0.document), keys });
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

        fn is_behind(&self, instance: EngineInstanceId, aspect: Aspect) -> bool {
            let started = self.0.read.lock().unwrap();
            let Some(StartRead { document, keys }) = instance.0.checked_sub(1).and_then(|at| started.get(at as usize))
            else {
                return false;
            };
            match aspect {
                Aspect::Account => {
                    let now = self.0.account.lock().unwrap().byok_status();
                    (&keys.marks, &keys.services) != (&now.marks, &now.services)
                }
                Aspect::Files => *document != read(&self.0.document),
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

    /// `catalog-problem-watcher.tsx`: it is a problem only as long as there is none at all.
    #[test]
    fn only_a_platform_without_any_catalog_is_a_problem_and_the_first_that_comes_solves_it() {
        let root = Root::new();
        let engine = Engine::over(&root, &["glm-5.3"]);
        let host = start(&root, &engine, account(true, true, true), StartOrder::BeforeFirstFrame);
        let happens = |effect: ModelsEffect| {
            let mut core = host.core.borrow_mut();
            core.models_effect(effect).unwrap();
            core.without_catalog()
        };
        let fails = |error| ModelsEffect::CatalogFetched(Err(error));
        let unread = || ModelsEffect::CatalogFetched(Ok(b"{}".to_vec()));
        assert_eq!(happens(fails(CatalogFetchError::Unreachable)), Some(ListFailure::Network));
        assert_eq!(happens(unread()), Some(ListFailure::NeedsUpdate));
        assert_eq!(happens(ModelsEffect::CatalogFetched(Ok(catalog_bytes(&["glm-5.3"])))), None);
        assert_eq!(happens(fails(CatalogFetchError::Unavailable)), None, "the kept one is used");
        assert_eq!(happens(unread()), None);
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
}
