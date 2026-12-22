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

use codepuppy_contracts::entities::AccountEpoch;
use codepuppy_contracts::models::{
    DefaultResolution, EngineModelFacts, EngineModelRef, ModelKey, PreflightBlockReason, ProviderId, ReasoningVariantId,
};

use crate::catalog_wire::ModelTraitsIndex;
use crate::custom_providers::{CustomProviderError, CustomProvidersV1};
use crate::resolve::{
    ModelCatalog, ModelResolveCtx, PreflightCtx, check_selected_model, model_choices, model_variants,
    preflight_block_reason, resolve_default_model, send_verdict,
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

/// Owns the models state for one application instance.
pub struct ModelsService {
    source: Box<dyn RegistrationSource>,
    account: Option<AccountFacts>,
    catalog: CatalogFacts,
    preferred: Option<EngineModelRef>,
    traits: ModelTraitsIndex,
    custom: Option<CustomProvidersV1>,
    requested_variant: Option<ReasoningVariantId>,
    snapshot: Snapshot,
}

impl ModelsService {
    pub fn new(source: Box<dyn RegistrationSource>, account_epoch: AccountEpoch) -> Self {
        Self {
            source,
            account: None,
            catalog: CatalogFacts::default(),
            preferred: None,
            traits: ModelTraitsIndex::default(),
            custom: None,
            requested_variant: None,
            snapshot: Snapshot::initial(account_epoch),
        }
    }

    pub const fn snapshot(&self) -> &Snapshot {
        &self.snapshot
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
        let verified = account.is_some_and(|account| account.verified);
        let selected_invalid = reference.as_ref().and_then(|reference| {
            // A platform selection is suspended only on a verified account value.
            let unverified_platform = Some(&reference.provider_id) == platform && !verified;
            if unverified_platform { None } else { check_selected_model(reference, &ctx).err() }
        });
        let (default, preflight) = match account {
            // Nothing account-dependent is decided before the facts of this epoch arrive.
            None => (DefaultResolution::Wait, Some(PreflightBlockReason::NotReady)),
            Some(account) => {
                let default = resolve_default_model(&ctx);
                let target = reference.clone().or_else(|| default_ref(&default));
                let preflight = preflight_block_reason(target.as_ref(), &self.preflight_ctx(account));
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

    /// Resolution inputs. Without account facts of the current epoch the account is treated
    /// as unverified and signed out; only account-independent verdicts are read from it.
    fn resolve_ctx(&self, account: Option<&AccountFacts>) -> ModelResolveCtx {
        ModelResolveCtx {
            logged_in: account.is_some_and(|account| account.logged_in),
            account_usable: account.is_some_and(|account| account.account_usable),
            account_verified: Some(account.is_some_and(|account| account.verified)),
            platform_provider_id: self.catalog.platform_provider_id.clone(),
            engine_models: self.snapshot.engine.facts.clone(),
            configured_providers: self.catalog.configured_providers.clone(),
            local_keyed_byok_providers: self.catalog.local_keyed_byok_providers.clone(),
            preferred: self.preferred.clone(),
            catalog: self.catalog.catalog.clone(),
            custom_providers: self.custom.clone(),
        }
    }

    fn preflight_ctx(&self, account: &AccountFacts) -> PreflightCtx {
        let platform = self.catalog.platform_provider_id.as_ref();
        PreflightCtx {
            engine_models: self.snapshot.engine.facts.clone(),
            logged_in: account.logged_in,
            platform_provider_id: platform.cloned(),
            has_configured_byok: self.catalog.configured_providers.iter().any(|provider| Some(provider) != platform)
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
