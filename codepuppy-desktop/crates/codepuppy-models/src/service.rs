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

use codepuppy_contracts::entities::AccountEpoch;
use codepuppy_contracts::models::{
    DefaultResolution, EngineModelFacts, EngineModelRef, ModelKey, PreflightBlockReason, ProviderId,
    ReasoningVariantId, SelectedInvalidReason,
};
use codepuppy_contracts::primitives::LeaseGeneration;

use crate::catalog_wire::{
    ByokCatalogV2, ModelTraitsIndex, PlatformCatalogV4, assemble_model_catalog, decode_byok_catalog_v2,
    decode_model_catalog_v4, model_traits_index, project_byok_providers,
};
use crate::custom_providers::{CustomProviderError, CustomProvidersV1, PLATFORM_PROVIDER_ID};
use crate::resolve::{
    ModelCatalog, ModelResolveCtx, PreflightCtx, keyed_byok_providers, missing_byok_key, model_choices, model_variants,
    preflight_block_reason, resolve_default_model, selection_verdict, send_verdict,
};
use crate::variants::resolve_active_variant;
use crate::{Command, DomainError, EngineModelsSnapshot, RegistrationSource, Snapshot};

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
}

impl CatalogFacts {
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
    preferred: Option<EngineModelRef>,
    traits: ModelTraitsIndex,
    custom: Option<CustomProvidersV1>,
    requested_variant: Option<ReasoningVariantId>,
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
            requested_variant: None,
            outdated_engine: None,
            snapshot: Snapshot::initial(account_epoch),
        }
    }

    pub const fn snapshot(&self) -> &Snapshot {
        &self.snapshot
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

    /// The current facts resolved for one explicit choice and requested variant, read-only. Windows
    /// keep their own choice, so each reads its own resolution; `None` is the default model.
    pub fn snapshot_for(
        &self,
        selected: Option<&ModelKey>,
        requested_variant: Option<&ReasoningVariantId>,
    ) -> Snapshot {
        let account = self.account.as_ref();
        let ctx = self.resolve_ctx(account);
        let reference = selected.map(ModelKey::engine_ref);
        let platform = self.catalog.platform_provider_id.as_ref();
        let custom = self.custom.as_ref();
        let missing_key = reference.as_ref().and_then(|reference| self.missing_key(&reference.provider_id));
        let selected_invalid = match &missing_key {
            Some(_) => Some(SelectedInvalidReason::ProviderGone),
            None => reference.as_ref().and_then(|reference| selection_verdict(reference, &ctx).err()),
        };
        let (default, preflight) = match account {
            // Nothing account-dependent is decided before the facts of this epoch arrive.
            None => (DefaultResolution::Wait, Some(PreflightBlockReason::NotReady)),
            Some(account) => {
                let default = resolve_default_model(&ctx);
                let target = reference.clone().or_else(|| default_ref(&default));
                let preflight = preflight_block_reason(target.as_ref(), &self.preflight_ctx(account));
                let preflight = preflight.map(|reason| match reason {
                    // Nobody is asked to sign in while the stored sign-in is still being read.
                    PreflightBlockReason::PlatformNeedsLogin | PreflightBlockReason::NothingUsable
                        if !account.sign_in_known() =>
                    {
                        PreflightBlockReason::NotReady
                    }
                    reason => reason,
                });
                (default, preflight)
            }
        };
        let (executable_target, send_block) =
            match send_verdict(selected, selected_invalid, preflight, &default, platform, custom) {
                Ok(target) => (Some(target), None),
                Err(block) => (None, Some(block)),
            };
        let variant_choices =
            reference.or_else(|| default_ref(&default)).map(|target| model_variants(&target, &ctx)).unwrap_or_default();
        Snapshot {
            account_epoch: self.snapshot.account_epoch,
            engine: self.snapshot.engine.clone(),
            choices: model_choices(&ctx, &self.traits),
            selected: selected.cloned(),
            selected_invalid,
            missing_key,
            default,
            preflight,
            executable_target,
            send_block,
            variant: resolve_active_variant(requested_variant, &variant_choices),
            variant_choices,
            custom_projection: custom.map(CustomProvidersV1::projection_trigger),
            custom_providers: self.custom.clone(),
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
            Command::Select(key) => {
                // Switching models drops a requested variant the new model does not list.
                if self.snapshot.selected.as_ref() != Some(&key) {
                    let available = model_variants(&key.engine_ref(), &self.resolve_ctx(self.account.as_ref()));
                    self.requested_variant = resolve_active_variant(self.requested_variant.as_ref(), &available);
                }
                self.snapshot.selected = Some(key);
            }
            Command::EngineFactsArrived(engine) => return self.accept_engine(engine),
            Command::AccountChanged(epoch) => self.advance_epoch(epoch)?,
            Command::AccountFactsArrived(facts) => {
                self.advance_epoch(facts.epoch)?;
                self.account = Some(facts);
            }
            Command::CatalogChanged(catalog) => self.catalog = catalog,
            Command::ConfiguredByokChanged(configured) => self.configured_byok = Some(configured),
            Command::PlatformCatalogArrived(platform) => self.take_platform_catalog(&platform),
            Command::StoredModelsArrived(stored) => self.take_stored(stored),
            Command::PreferenceChanged(preferred) => self.preferred = preferred,
            Command::SelectVariant(variant) => self.requested_variant = variant,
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

    fn take_platform_catalog(&mut self, platform: &PlatformCatalogV4) {
        self.catalog = self.catalog.with_platform(platform);
        self.traits.platform = model_traits_index(Some(platform), None).platform;
    }

    /// Fills in what this run does not know yet. What it learned itself is newer than anything stored.
    fn take_stored(&mut self, stored: StoredModels) {
        let known = self.catalog.catalog.as_ref();
        let platform_known = known.is_some_and(|catalog| !catalog.platform_models.is_empty());
        let byok_known = known.is_some_and(|catalog| !catalog.byok_providers.is_empty());
        if let Some(platform) = stored.platform.filter(|_| !platform_known) {
            self.take_platform_catalog(&platform);
        }
        if let Some(byok) = stored.byok.filter(|_| !byok_known) {
            self.catalog.catalog.get_or_insert_default().byok_providers = project_byok_providers(&byok);
            self.traits.byok = model_traits_index(None, Some(&byok)).byok;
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
    fn resolve_ctx(&self, account: Option<&AccountFacts>) -> ModelResolveCtx {
        ModelResolveCtx {
            logged_in: account.is_some_and(|account| account.logged_in),
            account_usable: account.is_some_and(|account| account.account_usable),
            account_verified: Some(account.is_some_and(|account| account.verified)),
            platform_provider_id: self.catalog.platform_provider_id.clone(),
            engine_models: self.engine_models(),
            configured_providers: self.registered_keyed_providers(),
            local_keyed_byok_providers: self.keyed_providers(),
            preferred: self.preferred.clone(),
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
        self.snapshot = self.snapshot_for(self.snapshot.selected.as_ref(), self.requested_variant.as_ref());
    }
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
