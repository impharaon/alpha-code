//! The stateful models domain service. It merges account, catalog, preference and engine
//! registration facts and publishes one [`Snapshot`]; every decision is delegated to the
//! pure predicates in [`crate::resolve`].
//!
//! Account facts belong to one [`AccountEpoch`]: a newer epoch drops them, and until facts of
//! the current epoch arrive nothing account-dependent is decided (default `Wait`, preflight
//! `NotReady`, a platform selection is not suspended).
//!
//! The service is also the writer of the custom endpoint list: edits are validated by
//! [`CustomProvidersV1::apply`] and refused until the stored list has been read, so an edit can
//! never overwrite endpoints it did not see.

use std::collections::BTreeSet;
use std::sync::Arc;

use codepuppy_contracts::entities::AccountEpoch;
use codepuppy_contracts::models::{
    DefaultResolution, EngineModelFacts, EngineModelRef, ModelId, ModelKey, PreflightBlockReason, ProviderId,
    SelectedInvalidReason, SendBlockReason,
};
use codepuppy_contracts::primitives::LeaseGeneration;

use crate::catalog_wire::{
    ByokCatalogV2, ModelTraitsIndex, PlatformCatalogV4, assemble_model_catalog, decode_byok_catalog_v2,
    decode_model_catalog_v4, model_traits_index, packaged_byok_catalog, project_byok_providers,
};
use crate::custom_providers::{CustomProviderError, CustomProvidersV1, PLATFORM_PROVIDER_ID};
use crate::resolve::{
    ModelCatalog, ModelResolveCtx, PreflightCtx, keyed_byok_providers, missing_byok_key, model_choices, model_source,
    model_variants, own_default, preflight_block_reason, resolve_default_model, selection_verdict, send_verdict,
};
use crate::variants::resolve_active_variant;
use crate::{
    ChatChoice, ChoiceSource, Command, DomainError, EngineModelsSnapshot, RegistrationSource, SavedDefault,
    SessionBinding, Snapshot,
};

/// Account facts of one epoch, as the account domain publishes them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountFacts {
    pub epoch: AccountEpoch,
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
    pub platform: Option<PlatformCatalogV4>,
    pub byok: Option<ByokCatalogV2>,
    pub custom: Option<CustomProvidersV1>,
    /// The providers the key table holds a key of, by display id.
    pub configured_byok: Option<BTreeSet<ProviderId>>,
}

impl StoredModels {
    /// Reads the bytes of the two stored catalogs. Only the generations this build fetches are read
    /// (ADR-039#catalog).
    pub fn of_catalogs(platform: Option<&[u8]>, byok: Option<&[u8]>) -> Self {
        let text = |bytes| std::str::from_utf8(bytes).ok();
        Self {
            platform: platform.and_then(text).and_then(|text| decode_model_catalog_v4(text).ok()),
            byok: byok.and_then(text).and_then(|text| decode_byok_catalog_v2(text).ok()),
            ..Self::default()
        }
    }
}

/// Owns the models state for one application instance.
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
    /// The engine that had read the endpoint list before the user last changed what an endpoint is.
    outdated_engine: Option<LeaseGeneration>,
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
            outdated_engine: None,
            snapshot: Snapshot::initial(account_epoch),
        }
    }

    /// The facts resolved for a new chat nobody picked a model for.
    pub const fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    /// The lists of models as they are known now.
    pub const fn catalog_facts(&self) -> &CatalogFacts {
        &self.catalog
    }

    /// A changed endpoint list or platform catalog was saved while `engine`, if any, had started: an
    /// engine reads them when it starts, so this one goes on with the models as they were.
    pub const fn models_saved_after(&mut self, engine: Option<LeaseGeneration>) {
        self.outdated_engine = engine;
    }

    /// The engine that does not know the models as they are now. A later one does.
    pub const fn outdated_engine(&self) -> Option<LeaseGeneration> {
        self.outdated_engine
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
        let missing_key = reference.as_ref().and_then(|reference| self.missing_key(&reference.provider_id));
        let selected_invalid = match &missing_key {
            Some(_) => Some(SelectedInvalidReason::ProviderGone),
            None => reference.as_ref().and_then(|reference| selection_verdict(reference, &ctx).err()),
        };
        // Nothing account-dependent is decided before the facts of this epoch arrive.
        let default = account.map_or(DefaultResolution::Wait, |_| resolve_default_model(&ctx));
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
                self.account = Some(facts);
            }
            Command::CatalogChanged(catalog) => self.take_catalog(catalog),
            Command::ConfiguredByokChanged(configured) => self.configured_byok = Some(configured),
            Command::PlatformCatalogArrived(platform) => self.take_catalog(self.catalog.with_platform(&platform)),
            Command::ByokCatalogArrived(byok) => self.take_byok_catalog(byok),
            Command::StoredModelsArrived(stored) => self.take_stored(stored),
            Command::PreferenceChanged(preferred) => self.preferred = preferred,
            Command::LastUsed(model) => self.last_used = Some(model),
            Command::ModelTraitsChanged(traits) => self.traits = traits,
            Command::CustomProvidersChanged(custom) => self.custom = Some(custom),
            Command::EditCustomProviders(edit) => {
                let current = self.custom.as_ref().ok_or(CustomProviderError::NotLoaded)?;
                self.custom = Some(current.apply(edit)?);
            }
        }
        self.recompute();
        Ok(&self.snapshot)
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

    /// Moves to `epoch`. An older epoch is refused; a newer one drops the account facts.
    fn advance_epoch(&mut self, epoch: AccountEpoch) -> Result<(), DomainError> {
        if epoch < self.snapshot.account_epoch {
            return Err(DomainError::StaleAccountEpoch);
        }
        if epoch > self.snapshot.account_epoch {
            self.snapshot.account_epoch = epoch;
            self.account = None;
        }
        Ok(())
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
        if let Some(platform) = stored.platform.filter(|_| !platform_known) {
            self.take_catalog(self.catalog.with_platform(&platform));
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
