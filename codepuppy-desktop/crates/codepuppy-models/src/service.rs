//! The stateful models domain service. It merges account, catalog, preference and engine
//! registration facts and publishes one [`Snapshot`]; every decision is delegated to the
//! pure predicates in [`crate::resolve`].
//!
//! Account facts belong to one [`AccountEpoch`]: a newer epoch drops them, and until facts of
//! the current epoch arrive nothing account-dependent is decided (default `Wait`, preflight
//! `NotReady`, a platform selection is not suspended). What the platform offers belongs to the account it
//! was offered to: it stays to look at while nobody is signed in, and whoever signs in next starts without it.
//!
//! The service is also the writer of the custom endpoint list: edits are validated by
//! [`CustomProvidersV1::apply`] and refused until the stored list has been read, so an edit can
//! never overwrite endpoints it did not see.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use codepuppy_contracts::entities::AccountEpoch;
use codepuppy_contracts::models::{
    DefaultResolution, EngineModelFacts, EngineModelRef, ModelId, ModelKey, ModelSource, PreflightBlockReason,
    ProviderId, ReasoningVariantId, SelectedInvalidReason, SendBlockReason,
};
use codepuppy_contracts::ports::MonotonicInstant;
use codepuppy_contracts::primitives::{Sha256Digest, UtcTimestamp};

use crate::catalog_wire::{
    ByokCatalogV2, ModelTraitsIndex, PlatformCatalogV4, assemble_model_catalog, decode_byok_catalog_v2,
    decode_model_catalog_v4, model_traits_index, packaged_byok_catalog, project_byok_providers,
};
use crate::custom_providers::{CustomProviderEdit, CustomProviderError, CustomProvidersV1, PLATFORM_PROVIDER_ID};
use crate::refresh::{
    CustomListState, CustomSaveOutcome, EndpointsReadTicket, Event, ListFailure, ListRefresh, Outcome,
    PendingServiceSave, PlatformFetchTicket, ProviderFetchTicket, RegistrationTicket, ServiceKeySettlement,
    StoredCatalogTicket, StoredModelsTicket,
};
use crate::resolve::{
    ModelCatalog, ModelResolveCtx, PreflightCtx, account_refusal, keyed_byok_providers, missing_byok_key,
    model_choices, model_source, model_variants, own_default, preflight_block_reason, resolve_default_model,
    selection_verdict, send_verdict,
};
use crate::variants::resolve_active_variant;
use crate::{
    CatalogError, ChatChoice, ChoiceSource, Command, DomainError, EngineModelsSnapshot, KeptOffer, MessageModel,
    RegistrationSource, SavedDefault, SessionBinding, Snapshot,
};

/// Account facts of one epoch, as the account domain publishes them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountFacts {
    pub epoch: AccountEpoch,
    /// Whose sign-in it is, by the name the rules of that account have: the id itself is personal.
    pub account: Option<String>,
    pub logged_in: bool,
    /// The account can pay for the platform proxy.
    pub account_usable: bool,
    /// `account_usable` is a fetched value, not a placeholder while the summary loads.
    pub verified: bool,
}

impl AccountFacts {
    /// Whether it is known if someone is signed in. Signed out and not verified is the start, before
    /// the stored sign-in was read.
    const fn sign_in_known(&self) -> bool {
        self.logged_in || self.verified
    }
}

/// Whether an account can use the models of the platform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlatformAccess {
    /// Nobody is signed in.
    NeedsLogin,
    /// There is nothing to pay with.
    NeedsCredit,
    Open,
}

/// Catalog and key facts merged on the input side.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CatalogFacts {
    pub platform_provider_id: Option<ProviderId>,
    pub catalog: Option<ModelCatalog>,
    /// BYOK providers whose key is configured and that the engine registered.
    pub configured_providers: Vec<ProviderId>,
    /// Engine-side ids of local catalog BYOK providers with a configured local key (#595).
    pub local_keyed_byok_providers: Vec<ProviderId>,
    /// The lists `catalog` was put together from, with the names, limits and prices a page shows.
    pub platform_list: Option<Arc<PlatformCatalogV4>>,
    pub byok_list: Option<Arc<ByokCatalogV2>>,
}

/// The platform model a new chat runs on while the user saved no default: what the shipped desktop declares
/// as `defaultPlatformModel`. No catalog of the platform names one (#679), and one that does not list it
/// leaves no platform default.
pub const DEFAULT_PLATFORM_MODEL: &str = "deepseek-v4-flash";

impl CatalogFacts {
    /// What this build knows before it read or fetched any catalog.
    pub fn shipped() -> CatalogFacts {
        let default_platform_model = ModelId::new(DEFAULT_PLATFORM_MODEL).ok();
        let start = CatalogFacts {
            catalog: Some(ModelCatalog { default_platform_model, ..ModelCatalog::default() }),
            ..CatalogFacts::default()
        };
        match packaged_byok_catalog() {
            Some(byok) => start.with_byok(byok),
            None => start,
        }
    }

    /// These facts with `byok` as the list of direct providers. Everything else stays.
    pub fn with_byok(&self, byok: ByokCatalogV2) -> CatalogFacts {
        let current = self.catalog.clone().unwrap_or_default();
        CatalogFacts {
            catalog: Some(ModelCatalog { byok_providers: project_byok_providers(&byok), ..current }),
            byok_list: Some(Arc::new(byok)),
            ..self.clone()
        }
    }

    /// These facts with `platform` as the platform catalog, whether it was just fetched or read back.
    /// Everything else stays: a platform catalog names neither the default model (its pricing basis is
    /// not one, #679) nor a direct provider or its key.
    pub fn with_platform(&self, platform: &PlatformCatalogV4) -> CatalogFacts {
        let current = self.catalog.clone().unwrap_or_default();
        let assembled = assemble_model_catalog(current.default_platform_model, Some(platform), None);
        CatalogFacts {
            platform_provider_id: self
                .platform_provider_id
                .clone()
                .or_else(|| ProviderId::new(PLATFORM_PROVIDER_ID).ok()),
            catalog: Some(ModelCatalog { byok_providers: current.byok_providers, ..assembled }),
            platform_list: Some(Arc::new(platform.clone())),
            ..self.clone()
        }
    }
}

/// What the data root still has of the models from an earlier run. It is enough for the picker and for the
/// checks before a send while no engine runs. `None` is a part that is not there or that this build does
/// not read: it stays unknown, which refuses nothing and never moves an explicit selection elsewhere.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StoredModels {
    pub platform: Option<KeptOffer>,
    pub byok: Option<ByokCatalogV2>,
    pub custom: Option<CustomProvidersV1>,
    /// The providers the key table holds a key of, by display id.
    pub configured_byok: Option<BTreeSet<ProviderId>>,
}

impl StoredModels {
    /// Reads the files of the two stored catalogs. Only the generations this build fetches are read
    /// (ADR-039#catalog).
    pub fn of_catalogs(platform: Option<&[u8]>, byok: Option<&[u8]>) -> Self {
        let text = |bytes| std::str::from_utf8(bytes).ok();
        Self {
            platform: platform.and_then(KeptOffer::read),
            byok: byok.and_then(text).and_then(|text| decode_byok_catalog_v2(text).ok()),
            ..Self::default()
        }
    }
}

/// Owns the models state for one application instance: catalogs, refresh tokens, engine
/// registrations, custom endpoints and their switches, and per-chat resolution.
pub struct ModelsService {
    source: Box<dyn RegistrationSource>,
    account: Option<AccountFacts>,
    catalog: CatalogFacts,
    /// The providers the key table holds a key of; `None` until somebody read it.
    configured_byok: Option<BTreeSet<ProviderId>>,
    preferred: SavedDefault,
    traits: ModelTraitsIndex,
    custom: Option<CustomProvidersV1>,
    /// The model an earlier run used last: history that orders the list and never decides.
    last_used: Option<ModelKey>,
    platform_refresh: ListRefresh,
    /// Whom the platform is asked for its list for.
    platform_of: AccountEpoch,
    platform_at: Option<UtcTimestamp>,
    /// Whom the platform sent its list in force for.
    offered_to: Option<String>,
    /// The kept list is of somebody else than who is signed in: it is not to be there at the next start.
    keeps_anothers: bool,
    platform_seq: u64,
    active_platform_fetch: Option<PlatformFetchTicket>,
    platform_catalog_rev: u64,
    providers_refresh: ListRefresh,
    provider_seq: u64,
    active_provider_fetch: Option<ProviderFetchTicket>,
    has_catalog_feed: bool,
    is_registration_read: bool,
    registration_of: Option<AccountEpoch>,
    custom_list: CustomListState,
    pending_saves: BTreeMap<u64, PendingServiceSave>,
    pending_edits: usize,
    next_save_op: u64,
    switched_off: BTreeSet<ProviderId>,
    confirmed_switched_off: BTreeSet<ProviderId>,
    switching: usize,
    custom_rev: u64,
    snapshot: Snapshot,
}

impl ModelsService {
    pub fn new(source: Box<dyn RegistrationSource>, account_epoch: AccountEpoch) -> Self {
        Self {
            source,
            account: None,
            catalog: CatalogFacts::default(),
            configured_byok: None,
            preferred: None,
            traits: ModelTraitsIndex::default(),
            custom: None,
            last_used: None,
            platform_refresh: ListRefresh::default(),
            platform_of: account_epoch,
            platform_at: None,
            offered_to: None,
            keeps_anothers: false,
            platform_seq: 0,
            active_platform_fetch: None,
            platform_catalog_rev: 0,
            providers_refresh: ListRefresh::default(),
            provider_seq: 0,
            active_provider_fetch: None,
            has_catalog_feed: false,
            is_registration_read: false,
            registration_of: None,
            custom_list: CustomListState::NotRead,
            pending_saves: BTreeMap::new(),
            pending_edits: 0,
            next_save_op: 0,
            switched_off: BTreeSet::new(),
            confirmed_switched_off: BTreeSet::new(),
            switching: 0,
            custom_rev: 0,
            snapshot: Snapshot::initial(account_epoch),
        }
    }

    /// Configures feed availability and initial registration-read state at application start.
    pub fn configure_start(&mut self, has_catalog_feed: bool, is_staged: bool, epoch: AccountEpoch) {
        self.has_catalog_feed = has_catalog_feed;
        self.is_registration_read = !is_staged;
        self.registration_of = (!is_staged).then_some(epoch);
    }

    /// Creates a [`ModelsService`] configured with startup account and catalog facts for `epoch`.
    pub fn started(
        source: Box<dyn RegistrationSource>,
        epoch: AccountEpoch,
        account: &AccountFacts,
        catalog: &CatalogFacts,
        has_catalog_feed: bool,
        is_staged: bool,
    ) -> Self {
        let mut service = Self::new(source, epoch);
        service.configure_start(has_catalog_feed, is_staged, epoch);
        service.apply(Command::AccountFactsArrived(account.clone())).ok();
        service.apply(Command::CatalogChanged(catalog.clone())).ok();
        service
    }

    /// The facts resolved for a new chat nobody picked a model for.
    pub const fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    /// Alias for [`Self::snapshot_for`] used by host callers.
    pub fn resolved_for(&self, choice: &ChatChoice) -> Snapshot {
        self.snapshot_for(choice)
    }

    /// Which model (and reasoning variant) a message has and whether that model may be used now.
    ///
    /// `asked` is what the chat brought at the press; `decided` is the model fixed at or since the press,
    /// if one was already decided. While the lists or registrations are still being read (`!self.is_known()`),
    /// the message keeps what it had at the press and waits (`None`). Once known, a message keeps the model
    /// chosen or bound at the press (and is held back with its own reason when that model is gone); an
    /// automatic default fixed before the engine came up may follow what new chats run on now only on the
    /// same provider, never moving to another payer.
    pub fn message_model(
        &self,
        asked: &ChatChoice,
        decided: Option<(&EngineModelRef, Option<&ReasoningVariantId>)>,
    ) -> (MessageModel, Option<Result<(), SendBlockReason>>) {
        let Some((model, variant)) = decided else {
            let snap = self.snapshot_for(asked);
            let is_known = self.is_known() && !(snap.selected.is_none() && self.awaits_platform_list());
            return match (is_known, snap.send_target()) {
                (false, _) => ((snap.selected.map(|k| k.engine_ref()), asked.variant.clone()), None),
                (true, Ok(target)) => ((target.map(ModelKey::engine_ref), snap.variant), Some(Ok(()))),
                (true, Err(reason)) => {
                    ((snap.selected.map(|k| k.engine_ref()), asked.variant.clone()), Some(Err(reason)))
                }
            };
        };
        if !self.is_known() {
            return ((Some(model.clone()), variant.cloned()), None);
        }
        let kept = self.snapshot_for(&ChatChoice::for_chat(None, Some((model, variant)), false, None));
        match kept.send_target() {
            Ok(target) => ((target.map(ModelKey::engine_ref), kept.variant), Some(Ok(()))),
            Err(reason @ SendBlockReason::Preflight(PreflightBlockReason::NotReady)) => {
                ((Some(model.clone()), variant.cloned()), Some(Err(reason)))
            }
            Err(reason) => {
                let snap = self.snapshot_for(asked);
                if snap.selected.is_none()
                    && let Ok(Some(next)) = snap.send_target()
                    && next.provider_id == model.provider_id
                    && crate::Payer::of(&next.provider_id) == crate::Payer::of(&model.provider_id)
                {
                    return ((Some(next.engine_ref()), snap.variant), Some(Ok(())));
                }
                ((Some(model.clone()), variant.cloned()), Some(Err(reason)))
            }
        }
    }

    /// Whether the platform is paid for the answers of `model`.
    pub fn is_of_the_platform(&self, model: &EngineModelRef) -> bool {
        self.key_of(model).source == codepuppy_contracts::models::ModelSource::Platform
    }

    /// The lists of models as they are known now.
    pub const fn catalog_facts(&self) -> &CatalogFacts {
        &self.catalog
    }

    /// Engine-side ids of direct BYOK providers with a configured local key, independent of catalog filtering.
    pub fn local_keyed_byok_providers(&self) -> Vec<ProviderId> {
        self.configured_byok.as_ref().map_or_else(
            || self.catalog.local_keyed_byok_providers.clone(),
            |configured| keyed_byok_providers(configured, None),
        )
    }

    /// What was found in the custom endpoint document.
    pub const fn custom_list(&self) -> CustomListState {
        self.custom_list
    }

    /// Whether it is known which models there are, or that nothing on disk says so: the endpoint document
    /// was read, and what an engine registers for whoever is signed in.
    pub const fn is_known(&self) -> bool {
        self.is_registration_read && !matches!(self.custom_list, CustomListState::NotRead)
    }

    /// Whether the platform is still to say what it offers the account that is signed in and can pay for it. Until
    /// then the automatic default is not known: it is neither none nor one the user pays a provider for.
    pub fn awaits_platform_list(&self) -> bool {
        let lists_none = self.catalog.catalog.as_ref().is_none_or(|catalog| catalog.platform_models.is_empty());
        let pays = self.account.as_ref().is_some_and(|account| account.logged_in && account.account_usable);
        pays && lists_none && self.catalog.platform_list.is_none() && self.platform_refresh.is_awaited()
    }

    /// Whether no engine ever said which models it offers.
    pub const fn is_unknown(&self) -> bool {
        matches!(self.snapshot.engine.facts, EngineModelFacts::NotReady)
    }

    /// When the platform sent the catalog currently in force.
    pub const fn platform_at(&self) -> Option<UtcTimestamp> {
        self.platform_at
    }

    /// Why the user has no newer platform list, once nothing retries by itself any more.
    pub fn platform_trouble(&self) -> Option<(ListFailure, bool)> {
        self.platform_refresh.trouble()
    }

    /// From when the platform's list in force is and why there is no newer one, where that is worth a word.
    pub fn outdated_platform(&self, now: UtcTimestamp) -> Option<(UtcTimestamp, ListFailure)> {
        let since = self.platform_at.filter(|_| self.catalog.platform_list.is_some())?;
        Some((since, self.platform_refresh.outdated(since, now)?))
    }

    /// Whose models are not listed as they are now: the last try failed, none is on its way, and of the platform there
    /// is not even an older list, which would say from when it is ([`Self::outdated_platform`]).
    pub fn unlisted(&self) -> Vec<ModelSource> {
        let has_failed = |list: &ListRefresh| list.trouble().is_some_and(|(_, is_asking)| !is_asking);
        let platform = self.catalog.platform_list.is_none() && has_failed(&self.platform_refresh);
        let lists = [(ModelSource::Platform, platform), (ModelSource::Byok, has_failed(&self.providers_refresh))];
        lists.into_iter().filter(|(_, is_unlisted)| *is_unlisted).map(|(source, _)| source).collect()
    }

    /// Whether the account can use the models of the platform; `None` until it is known who is signed in.
    pub fn platform_access(&self) -> Option<PlatformAccess> {
        let account = self.account.as_ref().filter(|account| account.sign_in_known())?;
        Some(match account_refusal(account.logged_in, account.account_usable, account.verified) {
            Some(SelectedInvalidReason::NeedsLogin) => PlatformAccess::NeedsLogin,
            Some(SelectedInvalidReason::NeedsCredit) => PlatformAccess::NeedsCredit,
            Some(SelectedInvalidReason::ProviderGone) | None => PlatformAccess::Open,
        })
    }

    /// Why the platform's list never came, once nothing tries by itself any more and no kept list exists. Whoever is
    /// signed in alone has models of the platform: nobody else misses them.
    pub fn without_catalog(&self) -> Option<ListFailure> {
        let is_missed = self.catalog.platform_list.is_none() && self.account.as_ref().is_some_and(|who| who.logged_in);
        self.platform_refresh.trouble().filter(|_| is_missed).map(|(why, _)| why)
    }

    /// The committed custom endpoint list currently in force across both stores.
    pub fn latest_custom_list(&self) -> Result<CustomProvidersV1, CustomProviderError> {
        match self.custom_list {
            CustomListState::Loaded => Ok(self.custom.clone().unwrap_or_default()),
            CustomListState::NotStored => Ok(CustomProvidersV1::default()),
            unread => Err(unread.unread_error()),
        }
    }

    /// What the pages show of the endpoint document.
    pub fn known_endpoints(&self) -> (CustomListState, Option<CustomProvidersV1>) {
        (self.custom_list, self.latest_custom_list().ok())
    }

    /// Provider ids reserved by in-flight own-service saves so concurrent adds pick distinct ids.
    pub fn taken_provider_ids(&self) -> BTreeSet<ProviderId> {
        self.pending_saves.values().map(|save| save.provider_id.clone()).collect()
    }

    /// Begins one own-service `(address, key, models)` save operation owned by `codepuppy-models`.
    /// Nothing in `self.custom` or `Snapshot` changes until both stores commit.
    pub fn begin_service_save(
        &mut self,
        provider_id: ProviderId,
        address: String,
        staged_key: bool,
        changed_key: bool,
    ) -> PendingServiceSave {
        self.next_save_op += 1;
        self.custom_rev += 1;
        let replaced_address = self.custom.as_ref().and_then(|list| list.get(&provider_id)).map(|e| e.base_url.clone());
        let save = PendingServiceSave {
            op: self.next_save_op,
            provider_id,
            address,
            replaced_address,
            staged_key,
            changed_key,
        };
        self.pending_saves.insert(save.op, save.clone());
        save
    }

    /// Marks the start of a direct list edit (add/replace/remove) while its document write is in flight.
    pub const fn begin_list_edit(&mut self) {
        self.pending_edits += 1;
        self.custom_rev += 1;
    }

    /// Aborts a pending own-service save that failed before reaching the endpoint document store.
    pub fn abort_unwritten_service_save(&mut self, op: u64) -> ServiceKeySettlement {
        self.custom_rev += 1;
        match self.pending_saves.remove(&op) {
            Some(save) if save.staged_key => ServiceKeySettlement::Abort { op },
            _ => ServiceKeySettlement::None,
        }
    }

    /// Settles operation `op` from its endpoint-document write `outcome`, deciding commit vs abort
    /// solely from this operation and what became of it.
    pub fn settle_service_save(&mut self, op: u64, outcome: CustomSaveOutcome) -> (Outcome, ServiceKeySettlement) {
        let mut out = Outcome::default();
        let before_trouble = self.without_catalog();
        let was_known = self.is_known();
        self.custom_rev += 1;
        let save = self.pending_saves.remove(&op);
        let abort = |save: Option<PendingServiceSave>| match save {
            Some(s) if s.staged_key => ServiceKeySettlement::Abort { op },
            _ => ServiceKeySettlement::None,
        };
        let settlement = match (save, outcome) {
            (Some(save), CustomSaveOutcome::Saved(saved)) if save.staged_key => ServiceKeySettlement::Commit {
                op,
                replaced_address: save.replaced_address,
                saved,
                changed_key: save.changed_key,
            },
            (_, CustomSaveOutcome::Saved(saved)) => {
                self.accept_custom_list(saved, &mut out);
                out.changed = true;
                ServiceKeySettlement::None
            }
            (save, CustomSaveOutcome::Refused(refusal, stored)) => {
                self.accept_stored_custom_list(stored, &mut out);
                out.custom_error = Some(refusal);
                out.changed = true;
                abort(save)
            }
            (save, CustomSaveOutcome::Unread(state)) => {
                self.custom_list = state;
                out.custom_error = Some(state.unread_error());
                out.changed = true;
                abort(save)
            }
            (save, CustomSaveOutcome::DefiniteFailure) => {
                out.changed = true;
                abort(save)
            }
            (_, CustomSaveOutcome::AmbiguousFailure) => {
                out.reread_custom = true;
                out.changed = true;
                ServiceKeySettlement::Reconcile
            }
        };
        out.catalog_trouble_changed = self.without_catalog() != before_trouble;
        out.became_known = !was_known && self.is_known();
        (out, settlement)
    }

    /// Ticket capturing the current epoch and platform catalog revision before a disk restore.
    pub const fn stored_catalog_ticket(&self) -> StoredCatalogTicket {
        StoredCatalogTicket { epoch: self.snapshot.account_epoch, revision: self.platform_catalog_rev }
    }

    /// Ticket capturing epoch and catalog/endpoint revisions before reading stored models via `AccountLink`.
    pub const fn stored_models_ticket(&self) -> StoredModelsTicket {
        StoredModelsTicket {
            epoch: self.snapshot.account_epoch,
            platform_revision: self.platform_catalog_rev,
            provider_seq: self.provider_seq,
            custom_revision: self.custom_rev,
        }
    }

    /// Ticket capturing the current custom endpoint revision before an initial/repair document restore.
    pub const fn endpoints_restore_ticket(&self) -> EndpointsReadTicket {
        EndpointsReadTicket { revision: self.custom_rev }
    }

    /// Active platform fetch ticket for `epoch`, minting one if none is currently active for `epoch`.
    pub fn ensure_platform_ticket(&mut self, epoch: AccountEpoch) -> PlatformFetchTicket {
        self.turn_to_account(epoch);
        if let Some(ticket) = self.active_platform_fetch.filter(|ticket| ticket.epoch == epoch) {
            return ticket;
        }
        self.mint_platform_ticket(epoch)
    }

    /// Ticket for a background re-read of the custom endpoints file when no save is in flight.
    pub fn begin_endpoints_read(&self) -> Option<EndpointsReadTicket> {
        if matches!(self.custom_list, CustomListState::NotRead)
            || !self.pending_saves.is_empty()
            || self.pending_edits > 0
        {
            None
        } else {
            Some(EndpointsReadTicket { revision: self.custom_rev })
        }
    }

    /// Begins looking up engine registrations for `epoch` once per account epoch.
    pub fn begin_registration_lookup(
        &mut self,
        epoch: AccountEpoch,
        account_known: bool,
        has_managed_engine: bool,
        seen: u64,
    ) -> Option<RegistrationTicket> {
        let is_fixed = self.registration_of.is_some() && !has_managed_engine;
        if !account_known || is_fixed || self.registration_of == Some(epoch) {
            return None;
        }
        self.registration_of = Some(epoch);
        self.is_registration_read = false;
        Some(RegistrationTicket { epoch, seen })
    }

    /// Committed `(provider_id, base_url) -> pair_digest` map when endpoint state is known and no save is in flight.
    pub fn active_service_digests(&self) -> Option<BTreeMap<(ProviderId, String), Sha256Digest>> {
        if !matches!(self.custom_list, CustomListState::Loaded | CustomListState::NotStored)
            || !self.pending_saves.is_empty()
            || self.pending_edits > 0
        {
            return None;
        }
        let entries = self.custom.iter().flat_map(CustomProvidersV1::entries);
        Some(entries.map(|entry| ((entry.provider_id.clone(), entry.base_url.clone()), entry.pair_digest())).collect())
    }

    /// Synchronizes `has_credential` across committed custom endpoints from `keyed` `(provider, address)` pairs.
    pub fn sync_custom_credentials(&mut self, keyed: &BTreeSet<(ProviderId, String)>) -> bool {
        let mut changed = false;
        if let Some(list) = self.custom.clone() {
            let mut next_list = list;
            for entry in next_list.entries().to_vec() {
                let has_credential = keyed.contains(&(entry.provider_id.clone(), entry.base_url.clone()));
                if entry.has_credential != has_credential
                    && let Ok(updated) = next_list
                        .apply(CustomProviderEdit::SetCredential { provider_id: entry.provider_id, has_credential })
                {
                    next_list = updated;
                    changed = true;
                }
            }
            if changed {
                self.custom = Some(next_list);
                self.recompute();
            }
        }
        changed
    }

    /// Loads persisted off-switches at start before custom endpoints are read.
    pub fn load_switches(&mut self, off: BTreeSet<ProviderId>) {
        self.confirmed_switched_off.clone_from(&off);
        self.switched_off = off;
    }

    /// Toggles `provider_id` on or off across committed custom endpoints.
    /// Returns `Ok(Some(previous_switched_off))` when the persisted switch set changed and needs writing.
    pub fn toggle_custom(
        &mut self,
        provider_id: ProviderId,
        enabled: bool,
    ) -> Result<Option<BTreeSet<ProviderId>>, DomainError> {
        let current = self.custom.as_ref().ok_or(CustomProviderError::NotLoaded)?;
        self.custom =
            Some(current.apply(CustomProviderEdit::SetEnabled { provider_id: provider_id.clone(), enabled })?);
        self.recompute();
        let before = self.switched_off.clone();
        let is_changed =
            if enabled { self.switched_off.remove(&provider_id) } else { self.switched_off.insert(provider_id) };
        if !is_changed {
            return Ok(None);
        }
        self.switching += 1;
        Ok(Some(before))
    }

    /// The active committed `(base_url, has_credential)` of custom endpoint `provider_id`.
    pub fn custom_service_state(&self, provider_id: &ProviderId) -> Option<(&str, bool)> {
        let entry = self.custom.as_ref()?.get(provider_id)?;
        Some((entry.base_url.as_str(), entry.has_credential))
    }

    /// Committed address of `editing` and whether its stored key may be used for `typed_address`.
    pub fn readable_service_address(
        &self,
        editing: Option<&ProviderId>,
        typed_address: &str,
        draft: &crate::EndpointDraft,
    ) -> Option<(ProviderId, String, bool)> {
        let provider = editing?;
        let (address, _) = self.custom_service_state(provider)?;
        let allow = !draft.typed_address_before_key_change(address, typed_address.trim());
        Some((provider.clone(), address.to_owned(), allow))
    }

    /// Begins an own-service form save and determines any authorized key migration from an earlier address.
    pub fn plan_service_save(
        &mut self,
        editing: Option<&ProviderId>,
        provider: ProviderId,
        address: String,
        has_typed_key: bool,
        draft: &crate::EndpointDraft,
    ) -> (PendingServiceSave, Option<(ProviderId, String)>) {
        let move_from = if has_typed_key {
            None
        } else {
            self.readable_service_address(editing, &address, draft)
                .filter(|(_, old_addr, allow)| *allow && old_addr != &address)
                .map(|(id, old_addr, _)| (id, old_addr))
        };
        let (staged_key, changed_key) = (has_typed_key || move_from.is_some(), has_typed_key);
        (self.begin_service_save(provider, address, staged_key, changed_key), move_from)
    }

    /// Target `(protocol, base_url, model_id, is_byok)` for probing `provider_id` as currently in force.
    pub fn probe_endpoint(&self, provider_id: &ProviderId) -> Option<(crate::ProviderProtocol, String, String, bool)> {
        if let Some(adapter) = crate::byok_adapter(provider_id.as_str()) {
            let model =
                self.catalog.byok_list.as_deref()?.provider(provider_id.as_str())?.tested()?.as_str().to_owned();
            return Some((adapter.protocol, adapter.base_url.to_owned(), model, true));
        }
        let entry = self.custom.as_ref()?.get(provider_id)?;
        let model = entry.tested()?.as_str().to_owned();
        Some((entry.protocol, entry.base_url.clone(), model, false))
    }

    /// Clears any remembered off-switch for a removed custom endpoint.
    /// Returns `Some(previous_switched_off)` when persisted off-switches need updating.
    pub fn forget_switch(&mut self, provider_id: &ProviderId) -> Option<BTreeSet<ProviderId>> {
        let before = self.switched_off.clone();
        if !self.switched_off.remove(provider_id) {
            return None;
        }
        self.switching += 1;
        Some(before)
    }

    /// Reverts an unsubmitted switch change back to `before`.
    pub fn revert_switches(&mut self, before: BTreeSet<ProviderId>) {
        self.switching = self.switching.saturating_sub(1);
        self.show_switches(before);
    }

    /// Records that persisting a fetched platform catalog could not be queued.
    pub fn platform_persist_failed(&mut self, now: MonotonicInstant) -> bool {
        let before = self.without_catalog();
        self.platform_refresh.failed(now, ListFailure::Server, true);
        self.without_catalog() != before
    }

    /// Transitions list state, refresh schedules, staleness guards and custom endpoints on a typed [`Event`].
    pub fn handle(&mut self, event: Event) -> Result<Outcome, DomainError> {
        let mut out = Outcome::default();
        let before_trouble = self.without_catalog();
        let was_known = self.is_known();
        match event {
            Event::BeginPlatformList { epoch, now } => {
                self.turn_to_account(epoch);
                self.platform_refresh.begin(now);
                self.poll_due(epoch, now, &mut out);
            }
            Event::EndPlatformList => {
                self.platform_refresh.end();
                self.active_platform_fetch = None;
            }
            Event::BeginProviderList { now } => {
                if self.has_catalog_feed {
                    self.providers_refresh.begin(now);
                }
            }
            Event::KeepProviderList { now } => {
                self.providers_refresh.came(now);
                self.active_provider_fetch = None;
            }
            Event::AskForLists { epoch, now } => {
                self.turn_to_account(epoch);
                self.platform_refresh.ask(now);
                if self.has_catalog_feed {
                    self.providers_refresh.ask(now);
                }
                self.poll_due(epoch, now, &mut out);
            }
            Event::FollowLists { epoch, now } => {
                self.turn_to_account(epoch);
                self.poll_due(epoch, now, &mut out);
            }
            Event::PlatformListUnreached { epoch, now } => {
                self.turn_to_account(epoch);
                self.platform_refresh.begin(now);
                if self.platform_refresh.is_due(now) {
                    self.platform_refresh.failed(now, ListFailure::Network, true);
                    out.changed = true;
                }
            }
            Event::PlatformCatalogFetched { ticket, now, now_utc, result } => {
                if self.platform_of != ticket.epoch || self.active_platform_fetch != Some(ticket) {
                    return Ok(out);
                }
                self.active_platform_fetch = None;
                match result {
                    Ok(bytes) => match decode_platform_bytes(&bytes) {
                        Some(platform) => {
                            self.platform_refresh.came(now);
                            self.platform_at = Some(now_utc);
                            self.platform_catalog_rev += 1;
                            self.take_platform(&platform);
                            self.recompute();
                            out.keep_platform_bytes = KeptOffer::file(self.signed_in(), Some(&bytes));
                            out.changed = true;
                        }
                        None => {
                            self.platform_refresh.failed(now, ListFailure::NeedsUpdate, false);
                            out.changed = true;
                        }
                    },
                    Err(failure) => {
                        self.platform_refresh.failed(now, failure.failure, failure.is_passing);
                        out.changed = true;
                    }
                }
            }
            Event::PlatformCatalogApplied { bytes } => {
                let platform = decode_platform_bytes(&bytes).ok_or(DomainError::Catalog(CatalogError::Invalid))?;
                self.platform_catalog_rev += 1;
                self.active_platform_fetch = None;
                self.take_platform(&platform);
                self.recompute();
                out.keep_platform_bytes = KeptOffer::file(self.signed_in(), Some(&bytes));
                out.changed = true;
            }
            Event::StoredPlatformCatalogRead { ticket, bytes, written_at } => {
                if ticket.epoch != self.snapshot.account_epoch || ticket.revision != self.platform_catalog_rev {
                    return Ok(out);
                }
                if bytes.as_deref().and_then(KeptOffer::read).is_some_and(|kept| self.take_kept(kept)) {
                    self.platform_at = written_at;
                    self.recompute();
                    out.changed = true;
                }
            }
            Event::ProvidersCatalogFetched { ticket, now, result } => {
                if self.active_provider_fetch != Some(ticket) {
                    return Ok(out);
                }
                self.active_provider_fetch = None;
                let told = self.providers_refresh.trouble();
                let decoded = |bytes: &[u8]| decode_byok_catalog_v2(std::str::from_utf8(bytes).ok()?).ok();
                match result.map(|bytes| (decoded(&bytes), bytes)) {
                    Err(failure) => self.providers_refresh.failed(now, failure.failure, failure.is_passing),
                    Ok((None, _)) => self.providers_refresh.failed(now, ListFailure::NeedsUpdate, false),
                    Ok((Some(list), bytes)) => {
                        self.providers_refresh.came(now);
                        if let Some(newer) = list.in_place_of(self.catalog.byok_list.as_deref()) {
                            self.take_catalog(self.catalog.with_byok(newer));
                            self.recompute();
                            out.keep_byok_bytes = Some(bytes);
                            out.changed = true;
                        }
                    }
                }
                out.changed |= self.providers_refresh.trouble() != told;
            }
            Event::RegistrationRead { ticket, current_seen, found } => {
                if ticket.epoch != self.snapshot.account_epoch {
                    return Ok(out);
                }
                if ticket.seen == current_seen {
                    self.take_registration(found);
                }
                self.registration_of = Some(ticket.epoch);
                self.is_registration_read = true;
                out.changed = true;
            }
            Event::EngineRegistered { epoch, found } => {
                if epoch != self.snapshot.account_epoch {
                    return Ok(out);
                }
                self.take_registration(found);
                out.changed = true;
            }
            Event::CustomEndpointsRestored { ticket, switches_off, document } => {
                if self.switching == 0
                    && let Some(off) = switches_off
                {
                    self.confirmed_switched_off.clone_from(&off);
                    self.switched_off = off;
                }
                if ticket.revision == self.custom_rev && self.pending_saves.is_empty() && self.pending_edits == 0 {
                    self.apply_custom_document(document, &mut out);
                    out.changed = true;
                }
            }
            Event::CustomRestoreLost => {
                if matches!(self.custom_list, CustomListState::NotRead) {
                    self.custom_list = CustomListState::Unreadable;
                    out.changed = true;
                }
            }
            Event::CustomEndpointsRead { ticket, document } => {
                if ticket.revision != self.custom_rev || !self.pending_saves.is_empty() || self.pending_edits > 0 {
                    return Ok(out);
                }
                let before = self.known_endpoints();
                self.apply_custom_document(document, &mut out);
                out.changed = self.known_endpoints() != before;
            }
            Event::StoredModelsRead { ticket, stored, last_used } => {
                let before = self.snapshot.clone();
                if let Some(stored) = stored {
                    let stored = *stored;
                    let known = self.catalog.catalog.as_ref();
                    let platform_known = known.is_some_and(|c| !c.platform_models.is_empty());
                    let byok_known = known.is_some_and(|c| !c.byok_providers.is_empty());
                    if ticket.epoch == self.snapshot.account_epoch
                        && ticket.platform_revision == self.platform_catalog_rev
                        && let Some(kept) = stored.platform.filter(|_| !platform_known)
                    {
                        self.take_kept(kept);
                    }
                    if ticket.provider_seq == self.provider_seq
                        && let Some(byok) = stored.byok.filter(|_| !byok_known || self.catalog.byok_list.is_some())
                    {
                        self.take_byok_catalog(byok);
                    }
                    if ticket.custom_revision == self.custom_rev
                        && matches!(self.custom_list, CustomListState::NotRead)
                        && self.pending_saves.is_empty()
                        && self.pending_edits == 0
                        && self.custom.is_none()
                    {
                        self.custom = stored.custom;
                    }
                    if ticket.epoch == self.snapshot.account_epoch && self.configured_byok.is_none() {
                        self.configured_byok = stored.configured_byok;
                    }
                }
                if self.last_used.is_none() && last_used.is_some() {
                    self.last_used = last_used;
                }
                self.recompute();
                out.changed = self.snapshot != before;
            }
            Event::CustomSaveSettled { outcome } => {
                self.pending_edits = self.pending_edits.saturating_sub(1);
                self.custom_rev += 1;
                match outcome {
                    CustomSaveOutcome::Saved(saved) => {
                        self.accept_custom_list(saved, &mut out);
                    }
                    CustomSaveOutcome::Refused(refusal, stored) => {
                        self.accept_stored_custom_list(stored, &mut out);
                        out.custom_error = Some(refusal);
                    }
                    CustomSaveOutcome::Unread(state) => {
                        self.custom_list = state;
                        out.custom_error = Some(state.unread_error());
                    }
                    CustomSaveOutcome::DefiniteFailure => {}
                    CustomSaveOutcome::AmbiguousFailure => {
                        out.reread_custom = true;
                    }
                }
                out.changed = true;
            }
            Event::ServicePairCommitted { saved } => {
                self.accept_custom_list(saved, &mut out);
                out.changed = true;
            }
            Event::SwitchStored(off) => {
                self.switching = self.switching.saturating_sub(1);
                if let Some(confirmed) = &off {
                    self.confirmed_switched_off.clone_from(confirmed);
                }
                if self.switching == 0 {
                    let shown = off.unwrap_or_else(|| self.confirmed_switched_off.clone());
                    out.changed = self.show_switches(shown);
                }
            }
        }
        if std::mem::take(&mut self.keeps_anothers) && out.keep_platform_bytes.is_none() {
            out.keep_platform_bytes = KeptOffer::file(self.signed_in(), None);
        }
        out.catalog_trouble_changed = self.without_catalog() != before_trouble;
        out.became_known = !was_known && self.is_known();
        Ok(out)
    }

    /// The current facts resolved for the chat that `choice` describes, read-only. The page of a chat and
    /// its sends both take their model from here and nowhere else.
    pub fn snapshot_for(&self, choice: &ChatChoice) -> Snapshot {
        let account = self.account.as_ref();
        let saved = choice.saved.as_ref().unwrap_or(&self.preferred);
        let ctx = self.resolve_ctx(account, saved);
        let platform = self.catalog.platform_provider_id.as_ref();
        let custom = self.custom.as_ref();
        let (selected, bound) = match (&choice.explicit, &choice.session) {
            (Some(picked), _) => (Some(picked.clone()), Some(ChoiceSource::Explicit)),
            (None, Some(SessionBinding::Model(model))) => (Some(self.key_of(model)), Some(ChoiceSource::Session)),
            (None, Some(SessionBinding::Unknown)) => (None, Some(ChoiceSource::Session)),
            (None, None) => match own_default(saved) {
                Some(own) => (Some(self.key_of(own)), Some(ChoiceSource::SavedDefault)),
                None => (None, None),
            },
        };
        let reference = selected.as_ref().map(ModelKey::engine_ref);
        let missing_key = reference.as_ref().and_then(|reference| {
            self.missing_key(&reference.provider_id).or_else(|| self.keyless_endpoint(reference))
        });
        let selected_invalid = match &missing_key {
            Some(_) => Some(SelectedInvalidReason::ProviderGone),
            None => reference.as_ref().and_then(|reference| selection_verdict(reference, &ctx).err()),
        };
        // Nothing account-dependent is decided before the facts of this epoch arrive.
        let mut default = account.map_or(DefaultResolution::Wait, |_| resolve_default_model(&ctx));
        // What the user saved waits for no list.
        if self.awaits_platform_list() && default_source(&default, saved) != Some(ChoiceSource::SavedDefault) {
            default = DefaultResolution::Wait;
        }
        // The automatic default is a new chat's alone.
        let target = reference.or_else(|| default_ref(&default).filter(|_| bound.is_none()));
        let preflight = match account {
            None => Some(PreflightBlockReason::NotReady),
            Some(account) => preflight_block_reason(target.as_ref(), &self.preflight_ctx(account)).map(|reason| {
                match reason {
                    // Nobody is asked to sign in while the stored sign-in is still being read.
                    PreflightBlockReason::PlatformNeedsLogin | PreflightBlockReason::NothingUsable
                        if !account.sign_in_known() =>
                    {
                        PreflightBlockReason::NotReady
                    }
                    reason => reason,
                }
            }),
        };
        let verdict = if bound == Some(ChoiceSource::Session) && selected.is_none() {
            preflight.map_or(Ok(None), |reason| Err(SendBlockReason::Preflight(reason)))
        } else {
            send_verdict(selected.as_ref(), selected_invalid, preflight, &default, platform, custom).map(Some)
        };
        let (executable_target, send_block) = verdict.map_or_else(|block| (None, Some(block)), |target| (target, None));
        let variant_choices = target.as_ref().map(|target| model_variants(target, &ctx)).unwrap_or_default();
        let mut choices = model_choices(&ctx, &self.traits);
        choices.sort_by_key(|choice| Some(&choice.key) != self.last_used.as_ref());
        Snapshot {
            account_epoch: self.snapshot.account_epoch,
            engine: self.snapshot.engine.clone(),
            choices,
            source: bound.or_else(|| default_source(&default, saved)),
            selected,
            selected_invalid,
            missing_key,
            default,
            preflight,
            executable_target,
            send_block,
            variant: resolve_active_variant(choice.variant.as_ref(), &variant_choices),
            variant_choices,
            custom_projection: custom.map(CustomProvidersV1::projection_trigger),
            custom_providers: self.custom.clone(),
        }
    }

    /// The model of a session with the source it has for the user.
    pub fn key_of(&self, model: &EngineModelRef) -> ModelKey {
        ModelKey {
            source: model_source(&model.provider_id, self.catalog.platform_provider_id.as_ref(), self.custom.as_ref()),
            provider_id: model.provider_id.clone(),
            model_id: model.model_id.clone(),
        }
    }

    /// Reads registration facts from the current source. A catalog failure makes the facts
    /// unknown (`NotReady`) and is returned; the snapshot stays readable.
    pub fn refresh(&mut self) -> Result<&Snapshot, DomainError> {
        match self.source.snapshot() {
            Ok(engine) => self.accept_engine(engine),
            Err(error) => {
                self.forget_engine_facts();
                Err(DomainError::Catalog(error))
            }
        }
    }

    /// Swaps the registration source (live engine adapter or replay adapter). Facts of the
    /// previous source are dropped before the new source is read; the generation floor is
    /// kept, so a source reporting an older generation is refused and facts stay unknown.
    pub fn replace_source(&mut self, source: Box<dyn RegistrationSource>) -> Result<&Snapshot, DomainError> {
        self.source = source;
        self.forget_engine_facts();
        self.refresh()
    }

    pub fn apply(&mut self, command: Command) -> Result<&Snapshot, DomainError> {
        match command {
            Command::EngineFactsArrived(engine) => return self.accept_engine(engine),
            Command::AccountChanged(epoch) => self.advance_epoch(epoch)?,
            Command::AccountFactsArrived(facts) => {
                self.advance_epoch(facts.epoch)?;
                if facts.logged_in {
                    self.offer_only_to(facts.account.as_deref());
                }
                self.account = Some(facts);
            }
            Command::CatalogChanged(catalog) => self.take_catalog(catalog),
            Command::ConfiguredByokChanged(configured) => self.configured_byok = Some(configured),
            Command::PlatformCatalogArrived(platform) => {
                self.platform_catalog_rev += 1;
                self.active_platform_fetch = None;
                self.take_platform(&platform);
            }
            Command::ByokCatalogArrived(byok) => self.take_byok_catalog(byok),
            Command::StoredModelsArrived(stored) => self.take_stored(stored),
            Command::PreferenceChanged(preferred) => self.preferred = preferred,
            Command::LastUsed(model) => self.last_used = Some(model),
            Command::ModelTraitsChanged(traits) => self.traits = traits,
            Command::CustomProvidersChanged(custom) => {
                self.custom_list = CustomListState::Loaded;
                self.custom = Some(custom);
            }
            Command::EditCustomProviders(edit) => {
                let current = self.custom.as_ref().ok_or(CustomProviderError::NotLoaded)?;
                self.custom = Some(current.apply(edit)?);
            }
        }
        self.recompute();
        Ok(&self.snapshot)
    }

    fn turn_to_account(&mut self, epoch: AccountEpoch) {
        if std::mem::replace(&mut self.platform_of, epoch) != epoch {
            self.platform_refresh.end();
            self.active_platform_fetch = None;
            self.platform_catalog_rev += 1;
        }
    }

    fn mint_platform_ticket(&mut self, epoch: AccountEpoch) -> PlatformFetchTicket {
        self.platform_seq += 1;
        let ticket = PlatformFetchTicket { epoch, seq: self.platform_seq };
        self.active_platform_fetch = Some(ticket);
        ticket
    }

    fn poll_due(&mut self, epoch: AccountEpoch, now: MonotonicInstant, out: &mut Outcome) {
        if self.platform_refresh.is_due(now) {
            out.fetch_platform = Some(self.mint_platform_ticket(epoch));
        }
        if self.providers_refresh.is_due(now) {
            self.provider_seq += 1;
            let ticket = ProviderFetchTicket { seq: self.provider_seq };
            self.active_provider_fetch = Some(ticket);
            out.fetch_providers = Some(ticket);
        }
    }

    fn take_registration(&mut self, found: Result<EngineModelsSnapshot, CatalogError>) {
        let known = self.snapshot.engine.generation;
        let (generation, facts) =
            found.map_or((known, EngineModelFacts::NotReady), |engine| (engine.generation.max(known), engine.facts));
        self.accept_engine(EngineModelsSnapshot { generation, facts }).ok();
    }

    fn apply_custom_document(
        &mut self,
        document: Result<Option<CustomProvidersV1>, CustomListState>,
        out: &mut Outcome,
    ) {
        match document {
            Ok(stored) => self.accept_stored_custom_list(stored, out),
            Err(state) => self.custom_list = state,
        }
    }

    fn accept_stored_custom_list(&mut self, stored: Option<CustomProvidersV1>, out: &mut Outcome) {
        let is_stored = stored.is_some();
        let is_in_use = self.custom.is_some();
        if let Some(list) = stored.or_else(|| is_in_use.then(CustomProvidersV1::default)) {
            self.accept_custom_list(list, out);
        }
        if !is_stored {
            self.custom_list = CustomListState::NotStored;
        }
    }

    fn accept_custom_list(&mut self, list: CustomProvidersV1, out: &mut Outcome) {
        self.custom_list = CustomListState::Loaded;
        out.follow_custom = Some(list.clone());
        self.custom = Some(list.switched(&self.switched_off));
        self.recompute();
    }

    fn show_switches(&mut self, off: BTreeSet<ProviderId>) -> bool {
        let mut changed = false;
        if let Some(list) = self.custom.clone() {
            let shown = list.clone().switched(&off);
            if shown != list {
                self.custom = Some(shown);
                self.recompute();
                changed = true;
            }
        }
        self.switched_off = off;
        changed
    }

    fn accept_engine(&mut self, engine: EngineModelsSnapshot) -> Result<&Snapshot, DomainError> {
        if engine.generation < self.snapshot.engine.generation {
            return Err(DomainError::StaleGeneration);
        }
        self.snapshot.engine = engine;
        self.recompute();
        Ok(&self.snapshot)
    }

    fn forget_engine_facts(&mut self) {
        self.snapshot.engine.facts = EngineModelFacts::NotReady;
        self.recompute();
    }

    /// Moves to `epoch`. An older epoch is refused; a newer one drops the account facts and stale list tickets.
    fn advance_epoch(&mut self, epoch: AccountEpoch) -> Result<(), DomainError> {
        if epoch < self.snapshot.account_epoch {
            return Err(DomainError::StaleAccountEpoch);
        }
        if epoch > self.snapshot.account_epoch {
            self.snapshot.account_epoch = epoch;
            self.account = None;
            self.platform_of = epoch;
            self.platform_refresh.end();
            self.active_platform_fetch = None;
            self.platform_catalog_rev += 1;
        }
        Ok(())
    }

    fn signed_in(&self) -> Option<&str> {
        self.account.as_ref().filter(|account| account.logged_in)?.account.as_deref()
    }

    /// Takes over what the platform offers whoever is signed in now.
    fn take_platform(&mut self, platform: &PlatformCatalogV4) {
        self.take_catalog(self.catalog.with_platform(platform));
        self.offered_to = self.signed_in().map(str::to_owned);
    }

    /// Takes over what an earlier run kept, unless that is of somebody else than who is signed in. Before it is known
    /// who that is it is there already: it is that of who was signed in last. Returns whether it did.
    fn take_kept(&mut self, kept: KeptOffer) -> bool {
        self.keeps_anothers = self.account.as_ref().is_some_and(|now| now.logged_in && now.account != kept.account);
        if !self.keeps_anothers {
            self.take_catalog(self.catalog.with_platform(&kept.catalog));
            self.offered_to = kept.account;
        }
        !self.keeps_anothers
    }

    /// `account` is signed in: another one than the platform's list came for has none yet.
    fn offer_only_to(&mut self, account: Option<&str>) {
        if self.offered_to.as_deref() == account || self.catalog.platform_list.is_none() {
            return;
        }
        self.keeps_anothers = true;
        (self.catalog.platform_list, self.platform_at) = (None, None);
        if let Some(catalog) = &mut self.catalog.catalog {
            catalog.platform_models.clear();
        }
        self.traits.platform.clear();
    }

    fn take_catalog(&mut self, catalog: CatalogFacts) {
        let traits = model_traits_index(catalog.platform_list.as_deref(), catalog.byok_list.as_deref());
        if catalog.platform_list.is_some() {
            self.traits.platform = traits.platform;
        }
        if catalog.byok_list.is_some() {
            self.traits.byok = traits.byok;
        }
        self.catalog = catalog;
    }

    fn take_byok_catalog(&mut self, arrived: ByokCatalogV2) {
        if let Some(newer) = arrived.in_place_of(self.catalog.byok_list.as_deref()) {
            self.take_catalog(self.catalog.with_byok(newer));
        }
    }

    /// Fills in what this run does not know yet. What it learned itself is newer than anything stored.
    fn take_stored(&mut self, stored: StoredModels) {
        let known = self.catalog.catalog.as_ref();
        let platform_known = known.is_some_and(|catalog| !catalog.platform_models.is_empty());
        let byok_known = known.is_some_and(|catalog| !catalog.byok_providers.is_empty());
        if let Some(kept) = stored.platform.filter(|_| !platform_known) {
            self.take_kept(kept);
        }
        // The one this build comes with is known before anything was read, and may be the older of the two.
        if let Some(byok) = stored.byok.filter(|_| !byok_known || self.catalog.byok_list.is_some()) {
            self.take_byok_catalog(byok);
        }
        self.custom = self.custom.take().or(stored.custom);
        self.configured_byok = self.configured_byok.take().or(stored.configured_byok);
    }

    fn missing_key(&self, engine_provider: &ProviderId) -> Option<ProviderId> {
        missing_byok_key(engine_provider, self.configured_byok.as_ref()?)
    }

    /// The endpoint of the user's own that serves `reference` and lacks nothing but its key. A key table nobody read
    /// yet says nothing about that.
    fn keyless_endpoint(&self, reference: &EngineModelRef) -> Option<ProviderId> {
        self.configured_byok.as_ref()?;
        let endpoint = self.custom.as_ref()?.get(&reference.provider_id)?;
        let lacks_it = endpoint.enabled && !endpoint.has_credential && endpoint.serves(&reference.model_id);
        lacks_it.then(|| endpoint.provider_id.clone())
    }

    /// What the engine registered, without the models of a provider whose key is gone: an engine that was
    /// started before still has it, and nothing may be sent with it any more.
    fn engine_models(&self) -> EngineModelFacts {
        match &self.snapshot.engine.facts {
            EngineModelFacts::NotReady => EngineModelFacts::NotReady,
            EngineModelFacts::Ready(models) => {
                let keyed = models.iter().filter(|model| self.missing_key(&model.provider_id).is_none());
                EngineModelFacts::Ready(keyed.cloned().collect())
            }
        }
    }

    /// Engine-side ids of the direct providers with a key, whether or not an engine registered them.
    fn keyed_providers(&self) -> Vec<ProviderId> {
        self.configured_byok.as_ref().map_or_else(
            || self.catalog.local_keyed_byok_providers.clone(),
            |configured| keyed_byok_providers(configured, self.catalog.catalog.as_ref()),
        )
    }

    /// Engine-side ids of the direct providers with a key that the engine registered, listed in a catalog
    /// or not: what the automatic default can run on.
    fn registered_keyed_providers(&self) -> Vec<ProviderId> {
        let Some(configured) = &self.configured_byok else { return self.catalog.configured_providers.clone() };
        let EngineModelFacts::Ready(models) = &self.snapshot.engine.facts else { return Vec::new() };
        let registered = |provider: &ProviderId| models.iter().any(|model| &model.provider_id == provider);
        keyed_byok_providers(configured, None).into_iter().filter(registered).collect()
    }

    /// Whether the user brought a key of a direct provider at all, whatever a catalog or an engine lists.
    fn has_byok_key(&self, platform: Option<&ProviderId>) -> bool {
        match &self.configured_byok {
            Some(configured) => !keyed_byok_providers(configured, None).is_empty(),
            None => self.catalog.configured_providers.iter().any(|provider| Some(provider) != platform),
        }
    }

    /// Resolution inputs. Without account facts of the current epoch the account is treated
    /// as unverified and signed out; only account-independent verdicts are read from it.
    fn resolve_ctx(&self, account: Option<&AccountFacts>, saved: &SavedDefault) -> ModelResolveCtx {
        ModelResolveCtx {
            logged_in: account.is_some_and(|account| account.logged_in),
            account_usable: account.is_some_and(|account| account.account_usable),
            account_verified: Some(account.is_some_and(|account| account.verified)),
            platform_provider_id: self.catalog.platform_provider_id.clone(),
            engine_models: self.engine_models(),
            configured_providers: self.registered_keyed_providers(),
            local_keyed_byok_providers: self.keyed_providers(),
            preferred: saved.clone(),
            catalog: self.catalog.catalog.clone(),
            custom_providers: self.custom.clone(),
        }
    }

    fn preflight_ctx(&self, account: &AccountFacts) -> PreflightCtx {
        let platform = self.catalog.platform_provider_id.as_ref();
        PreflightCtx {
            engine_models: self.engine_models(),
            logged_in: account.logged_in,
            platform_provider_id: platform.cloned(),
            has_configured_byok: self.has_byok_key(platform)
                || self.custom.as_ref().is_some_and(|custom| custom.usable().next().is_some()),
            local_custom_models: self
                .custom
                .iter()
                .flat_map(CustomProvidersV1::usable)
                .flat_map(|entry| entry.engine_refs())
                .collect(),
        }
    }

    fn recompute(&mut self) {
        self.snapshot = self.snapshot_for(&ChatChoice::default());
    }
}

/// Whether a resolved default is the one the user `saved`.
fn default_source(default: &DefaultResolution, saved: &SavedDefault) -> Option<ChoiceSource> {
    let resolved = default_ref(default)?;
    Some(if saved.as_ref() == Some(&resolved) { ChoiceSource::SavedDefault } else { ChoiceSource::PlatformDefault })
}

/// The engine reference of a resolved default, if there is one.
fn default_ref(default: &DefaultResolution) -> Option<EngineModelRef> {
    match default {
        DefaultResolution::Model(model) => {
            Some(EngineModelRef { provider_id: model.provider_id.clone(), model_id: model.model_id.clone() })
        }
        DefaultResolution::Wait | DefaultResolution::None => None,
    }
}

fn decode_platform_bytes(bytes: &[u8]) -> Option<PlatformCatalogV4> {
    std::str::from_utf8(bytes).ok().and_then(|text| decode_model_catalog_v4(text).ok())
}
