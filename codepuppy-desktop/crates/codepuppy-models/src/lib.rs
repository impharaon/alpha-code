//! Models domain: model choice, routing policy and custom providers (writers
//! `model-choice`, `model-routing-policy`, `custom-providers`). Design §4.1.
//!
//! The engine only reports registration facts through [`RegistrationSource`]; the
//! selection, default and preflight predicates are decided here and nowhere else
//! ([`resolve`]). [`ModelsService`] merges the inputs and publishes one [`Snapshot`].
//!
//! - [`catalog_wire`] decodes `ModelCatalogV4` (Postel read) and `ByokCatalogV2` (strict) and
//!   projects them onto the resolution inputs, keeping pricing out of them (#679).
//! - [`variants`] keeps only the nine reasoning scalars of a variant and decides the active one.
//! - [`custom_providers`] is the user's custom endpoint list and its engine projection digest.
#![forbid(unsafe_code)]

pub mod catalog_wire;
pub mod custom_providers;
pub mod recovery;
pub mod resolve;
pub mod service;
pub mod variants;

use std::collections::BTreeSet;

use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration};
use codepuppy_contracts::models::{
    DefaultResolution, EngineModelFacts, EngineModelRef, ModelKey, PreflightBlockReason, ProviderId,
    ReasoningVariantId, SelectedInvalidReason, SendBlockReason,
};

pub use catalog_wire::{
    BYOK_ADAPTERS, ByokAdapter, ByokCatalogEntryV2, ByokCatalogV2, ByokModelV2, CatalogWireError, MinPlan, Modality,
    ModelCapabilities, ModelLimits, ModelTraits, ModelTraitsIndex, PlatformCatalogV4, PlatformModelV4, PricingDisplay,
    PricingMultiplier, ProviderProtocol, applied_platform_catalog, assemble_model_catalog, byok_adapter,
    decode_byok_catalog_v2, decode_model_catalog_v4, model_traits_index, project_byok_providers,
};
pub use custom_providers::{
    BaseUrlRejection, CustomModelEntryV1, CustomProviderEdit, CustomProviderEntryV1, CustomProviderError,
    CustomProviderProtocol, CustomProvidersV1, EngineProjectionTrigger, classify_base_url, is_reserved_provider_id,
};
pub use recovery::{ModelRecoveryAction, RecoveryPage, preflight_recovery, selected_recovery, send_recovery};
pub use resolve::{
    ByokCatalogProvider, ByokModelMeta, CatalogModel, ModelCatalog, ModelResolveCtx, PreflightCtx,
    check_selected_model, is_byok_engine_id, keyed_byok_providers, missing_byok_key, model_choices, model_source,
    model_traits, model_variants, preferred_model_ref, preflight_block_reason, resolve_default_model,
    selection_verdict, send_verdict,
};
pub use service::{AccountFacts, CatalogFacts, ModelsService, StoredModels};
pub use variants::{
    ReasoningScalar, ReasoningScalarKind, ReasoningVariant, VARIANT_REASONING_OBJECTS, VARIANT_REASONING_SCALARS,
    VariantError, VariantOptions, VariantTable, resolve_active_variant, sanitize_variant_options,
};

/// Registration facts of one engine generation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineModelsSnapshot {
    pub generation: EngineGeneration,
    pub facts: EngineModelFacts,
}

/// Why registration facts are unavailable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CatalogError {
    #[error("the model catalog is unavailable")]
    Unavailable,
    #[error("the model catalog is stale")]
    Stale,
    #[error("the model catalog is invalid")]
    Invalid,
}

/// Read-only source of engine registration facts (live engine adapter or replay adapter).
pub trait RegistrationSource: Send + Sync {
    fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError>;
}

/// The models domain needs registration facts only.
pub trait Ports: RegistrationSource {}

impl<T: RegistrationSource> Ports for T {}

/// One model the user may see in the picker, as decided by this domain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelChoice {
    pub key: ModelKey,
    pub name: String,
    pub selectable: bool,
    /// Why the model cannot be chosen now; `None` exactly when `selectable`.
    pub unavailable: Option<SelectedInvalidReason>,
    /// Badges facts (modalities, reasoning); `None` when no source describes the model.
    pub traits: Option<ModelTraits>,
}

/// Immutable view published to windows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub account_epoch: AccountEpoch,
    pub engine: EngineModelsSnapshot,
    pub choices: Vec<ModelChoice>,
    /// The user's explicit selection; kept even when it is not currently usable.
    pub selected: Option<ModelKey>,
    pub selected_invalid: Option<SelectedInvalidReason>,
    /// The built-in direct provider, by display id, whose key the selection needs and the user has not
    /// given. The selection is then invalid as well; this says what puts it right.
    pub missing_key: Option<ProviderId>,
    /// Automatic default used when there is no explicit selection.
    pub default: DefaultResolution,
    /// Preflight of the explicit selection, or of the default when there is none.
    pub preflight: Option<PreflightBlockReason>,
    /// The model a send runs on. `None` exactly when [`Snapshot::send_block`] is set: whenever
    /// the kept selection is unusable or the preflight blocks. Consumers submit only this.
    pub executable_target: Option<ModelKey>,
    /// Why a send cannot go out now, if it cannot.
    pub send_block: Option<SendBlockReason>,
    /// Reasoning variants of the model a send would use (the selection, else the default).
    pub variant_choices: Vec<ReasoningVariantId>,
    /// The variant a send uses; `None` runs the model's default level.
    pub variant: Option<ReasoningVariantId>,
    /// The user's custom endpoints; `None` until they are loaded.
    pub custom_providers: Option<custom_providers::CustomProvidersV1>,
    /// Digest of the custom endpoint projection; the engine adapter re-projects when it changes.
    pub custom_projection: Option<custom_providers::EngineProjectionTrigger>,
}

impl Snapshot {
    pub const fn initial(account_epoch: AccountEpoch) -> Self {
        Self {
            account_epoch,
            engine: EngineModelsSnapshot { generation: EngineGeneration::new(0), facts: EngineModelFacts::NotReady },
            choices: Vec::new(),
            selected: None,
            selected_invalid: None,
            missing_key: None,
            default: DefaultResolution::Wait,
            preflight: Some(PreflightBlockReason::NotReady),
            executable_target: None,
            send_block: Some(SendBlockReason::Preflight(PreflightBlockReason::NotReady)),
            variant_choices: Vec::new(),
            variant: None,
            custom_providers: None,
            custom_projection: None,
        }
    }

    /// Recovery offered for the current selection, if it is not usable.
    pub fn selected_recovery(&self) -> Option<ModelRecoveryAction> {
        self.selected_invalid.map(selected_recovery)
    }

    /// Recovery offered for the current send block, if any.
    pub fn preflight_recovery(&self) -> Option<ModelRecoveryAction> {
        self.preflight.map(preflight_recovery)
    }

    /// The model a send goes out on now, or what stops it. Every snapshot without a target names its
    /// block; one that does not is not known yet.
    pub fn send_target(&self) -> Result<&ModelKey, SendBlockReason> {
        self.executable_target
            .as_ref()
            .ok_or_else(|| self.send_block.unwrap_or(SendBlockReason::Preflight(PreflightBlockReason::NotReady)))
    }

    /// Where the user gets a blocked send going again, if anywhere.
    pub fn send_recovery_page(&self) -> Option<RecoveryPage> {
        self.send_block.and_then(send_recovery).and_then(ModelRecoveryAction::page)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Select(ModelKey),
    EngineFactsArrived(EngineModelsSnapshot),
    /// A new account epoch: facts of earlier epochs are dropped.
    AccountChanged(AccountEpoch),
    AccountFactsArrived(AccountFacts),
    CatalogChanged(CatalogFacts),
    /// The providers the key table holds a key of, by display id, as it was read or changed. From then on
    /// it decides over the built-in direct providers instead of the lists in [`CatalogFacts`].
    ConfiguredByokChanged(BTreeSet<ProviderId>),
    /// A platform catalog was fetched or read back: its models and their picker facts replace the
    /// ones before, and nothing else changes ([`CatalogFacts::with_platform`]).
    PlatformCatalogArrived(PlatformCatalogV4),
    /// What an earlier run stored was read at the start. It fills in only what this run does not know yet.
    StoredModelsArrived(StoredModels),
    /// The user's new-chat default model, parsed with [`preferred_model_ref`].
    PreferenceChanged(Option<EngineModelRef>),
    /// The requested reasoning variant; `None` asks for the model's default level.
    SelectVariant(Option<ReasoningVariantId>),
    /// Picker facts of the catalog models ([`model_traits_index`]).
    ModelTraitsChanged(ModelTraitsIndex),
    /// The stored custom endpoint list was read.
    CustomProvidersChanged(custom_providers::CustomProvidersV1),
    /// The user changed the custom endpoint list.
    EditCustomProviders(CustomProviderEdit),
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error(transparent)]
    Catalog(#[from] CatalogError),
    #[error("registration facts belong to an older engine generation")]
    StaleGeneration,
    #[error("account facts belong to an older account epoch")]
    StaleAccountEpoch,
    #[error(transparent)]
    CustomProvider(#[from] CustomProviderError),
}

#[cfg(test)]
mod tests;
