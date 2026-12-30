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
//! - [`refresh`] says when a list is asked for and when its failure is told.
//! - [`payer`] says who pays for a model, and that only the user changes it.
//! - [`custom_providers`] is the user's custom endpoint list and its engine projection digest.
#![forbid(unsafe_code)]

pub mod catalog_wire;
pub mod custom_providers;
mod kept_offer;
pub mod payer;
pub mod recovery;
pub mod refresh;
pub mod resolve;
pub mod service;
pub mod variants;

use std::collections::BTreeSet;

use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration};
use codepuppy_contracts::models::{
    DefaultResolution, EngineModelFacts, EngineModelRef, ModelKey, PreflightBlockReason, ProviderId,
    ReasoningVariantId, SelectedInvalidReason, SendBlockReason,
};
use codepuppy_contracts::primitives::Sha256Digest;

pub use catalog_wire::{
    BYOK_ADAPTERS, ByokAdapter, ByokCatalogEntryV2, ByokCatalogV2, ByokModelV2, CatalogWireError, MinPlan, Modality,
    ModelCapabilities, ModelLimits, ModelTraits, ModelTraitsIndex, PlatformCatalogV4, PlatformModelV4, PricingDisplay,
    PricingMultiplier, ProviderProtocol, applied_platform_catalog, assemble_model_catalog, byok_adapter,
    decode_byok_catalog_v2, decode_model_catalog_v4, model_traits_index, packaged_byok_catalog, project_byok_providers,
};
pub use custom_providers::{
    BaseUrlRejection, CustomModelEntryV1, CustomProviderEdit, CustomProviderEntryV1, CustomProviderError,
    CustomProviderProtocol, CustomProvidersV1, EndpointClash, EndpointDraft, EndpointField, EndpointPart,
    EndpointRevisions, EngineProjectionTrigger, classify_base_url, is_reserved_provider_id,
};
pub use kept_offer::KeptOffer;
pub use payer::{Payer, suggestion_counts};
pub use recovery::{ModelRecoveryAction, RecoveryPage, preflight_recovery, selected_recovery, send_recovery};
pub use refresh::{
    CustomListState, CustomSaveOutcome, EndpointsReadTicket, Event, FetchFailure, ListFailure, ListRefresh, Outcome,
    PendingServiceSave, PlatformFetchTicket, ProviderFetchTicket, RegistrationTicket, ServiceKeySettlement,
    StoredCatalogTicket, StoredModelsTicket,
};
pub use resolve::{
    ByokCatalogProvider, ByokModelMeta, CatalogModel, ModelCatalog, ModelResolveCtx, PreflightCtx,
    check_selected_model, is_byok_engine_id, keyed_byok_providers, missing_byok_key, model_choices, model_source,
    model_traits, model_variants, preferred_model_ref, preflight_block_reason, resolve_default_model, saved_default,
    selection_verdict, send_verdict, uses_platform_quota,
};
pub use service::{AccountFacts, CatalogFacts, DEFAULT_PLATFORM_MODEL, ModelsService, PlatformAccess, StoredModels};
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

/// What an engine registers its models for. What it registered for another account or another
/// configuration says nothing about the engine that would start now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisteredFor {
    /// The account, by the name its rules are kept under; `None` while nobody is signed in.
    pub account: Option<String>,
    /// Of everything else that decides which models there are.
    pub configuration: Sha256Digest,
}

/// Source of engine registration facts (live engine adapter or replay adapter).
pub trait RegistrationSource: Send + Sync {
    fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError>;

    /// Keeps what the engine that runs registered, together with what it registered that for, so that
    /// the next run knows it before its engine starts. Without such an engine nothing is kept. It
    /// writes a file, so it is never called from a frame.
    fn keep(&self) -> Result<(), CatalogError> {
        Ok(())
    }
}

/// The models domain needs registration facts only.
pub trait Ports: RegistrationSource {}

impl<T: RegistrationSource> Ports for T {}

/// One model the user may see in the picker, as decided by this domain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelChoice {
    pub key: ModelKey,
    pub name: String,
    /// What its supplier is called, where the user brings the key. `None` for a model of the platform, and for a
    /// supplier nobody has a name for.
    pub supplier: Option<String>,
    pub selectable: bool,
    /// Why the model cannot be chosen now; `None` exactly when `selectable`.
    pub unavailable: Option<SelectedInvalidReason>,
    /// Badges facts (modalities, reasoning); `None` when no source describes the model.
    pub traits: Option<ModelTraits>,
}

/// How a picture gets to the model of a chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageRoute {
    /// The model looks at it.
    Native,
    /// The cloud of Code Puppy looks at it first and hands the model what it saw as text.
    Cloud,
    /// Neither can.
    None,
    /// No source says whether the model can.
    Unknown,
}

/// Where the model of a chat comes from. The first of them that applies decides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChoiceSource {
    /// The user picked it for exactly this draft or session.
    Explicit,
    /// The session works with it.
    Session,
    /// The user saved it as the model of new chats.
    SavedDefault,
    /// Nothing usable is saved: the platform's own default, else what the user has set up.
    PlatformDefault,
}

/// The model a session works with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionBinding {
    Model(EngineModelRef),
    /// Not known here yet. The engine knows it, so a prompt that names none goes on with it.
    Unknown,
}

/// What one draft or session brings to the resolution of its model. An empty one is a new chat nobody
/// picked a model for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatChoice {
    /// The model the user picked for exactly this draft or session.
    pub explicit: Option<ModelKey>,
    /// The model of the session; `None` for a chat that has not started.
    pub session: Option<SessionBinding>,
    /// The reasoning variant asked for with either of them.
    pub variant: Option<ReasoningVariantId>,
    /// The saved model of new chats as it was when this was asked. Without one the published one counts
    /// ([`Command::PreferenceChanged`]).
    pub saved: Option<SavedDefault>,
}

impl ChatChoice {
    /// Builds [`ChatChoice`] from a chat's explicit pick, session binding and saved default.
    pub fn for_chat(
        pick: Option<(&ModelKey, Option<&ReasoningVariantId>)>,
        bound: Option<(&EngineModelRef, Option<&ReasoningVariantId>)>,
        has_session: bool,
        saved: SavedDefault,
    ) -> Self {
        Self {
            explicit: pick.map(|(m, _)| m.clone()),
            variant: pick.map_or_else(|| bound.and_then(|(_, v)| v.cloned()), |(_, v)| v.cloned()),
            session: match bound {
                Some((m, _)) => Some(SessionBinding::Model(m.clone())),
                None => has_session.then_some(SessionBinding::Unknown),
            },
            saved: Some(saved),
        }
    }
}

/// The user's new-chat default model in one revision of the settings; `None` while none is set.
pub type SavedDefault = Option<EngineModelRef>;

/// The model and reasoning variant a message carries.
pub type MessageModel = (Option<EngineModelRef>, Option<ReasoningVariantId>);

/// What a press of send comes to, by the model of the message: whether that can run now ([`Snapshot::send_target`]), and
/// what becomes of the message where it cannot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SendPress {
    /// There is nothing to send; nothing happens.
    Nothing,
    /// It goes out on exactly this model and variant. Without a model it names none, and the engine goes on with the one
    /// the session has.
    Goes(MessageModel),
    /// It is taken with this model and decided again before it goes: what decides is still being read, or an engine that
    /// is started for it may put right what stops it now.
    Waits(MessageModel),
    /// It stays in the composer, and this is why.
    Stays(SendBlockReason),
}

impl SendPress {
    /// What [`ModelsService::message_model`] `said` of a message, for one that is sent now. `may_wait` says of what stops
    /// it whether the message is taken nevertheless.
    pub fn of(
        said: (MessageModel, Option<Result<(), SendBlockReason>>),
        may_wait: impl FnOnce(SendBlockReason) -> bool,
    ) -> Self {
        match said {
            (model, Some(Ok(()))) => Self::Goes(model),
            (_, Some(Err(reason))) if !may_wait(reason) => Self::Stays(reason),
            (model, None | Some(Err(_))) => Self::Waits(model),
        }
    }
}

/// Immutable view published to windows: the facts, resolved for one chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub account_epoch: AccountEpoch,
    pub engine: EngineModelsSnapshot,
    pub choices: Vec<ModelChoice>,
    /// What decided the model of the chat; `None` while there is none.
    pub source: Option<ChoiceSource>,
    /// The model the user picked for the chat, the one its session works with, or the one of a service of their own
    /// they saved for new chats; kept even when it is not currently usable. `None` while the chat is on a default of
    /// the platform or its session's model is unknown.
    pub selected: Option<ModelKey>,
    pub selected_invalid: Option<SelectedInvalidReason>,
    /// The built-in direct provider, by display id, or the user's own endpoint whose key the selection needs and the
    /// user has not given. The selection is then invalid as well; this says what puts it right.
    pub missing_key: Option<ProviderId>,
    /// What a new chat runs on when nothing is [`Self::selected`] for it.
    pub default: DefaultResolution,
    /// Preflight of the selection, or of the default when there is none.
    pub preflight: Option<PreflightBlockReason>,
    /// The model a send runs on. `None` whenever [`Snapshot::send_block`] is set (the kept selection is
    /// unusable or the preflight blocks), and for a session whose model is not known here. Consumers
    /// submit only this.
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
            source: None,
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

    /// Whether nothing can be offered before an engine said what it has: the models of an earlier run are there at once.
    pub fn is_loading(&self) -> bool {
        self.engine.facts == EngineModelFacts::NotReady && self.choices.is_empty()
    }

    /// Recovery offered for the current selection, if it is not usable.
    pub fn selected_recovery(&self) -> Option<ModelRecoveryAction> {
        self.selected_invalid.map(selected_recovery)
    }

    /// Recovery offered for the current send block, if any.
    pub fn preflight_recovery(&self) -> Option<ModelRecoveryAction> {
        self.preflight.map(preflight_recovery)
    }

    /// The model a send goes out on now, or what stops it. `Ok(None)` names no model: the engine goes on
    /// with the one the session has. Any other snapshot without a target names its block; one that does
    /// not is not known yet.
    pub fn send_target(&self) -> Result<Option<&ModelKey>, SendBlockReason> {
        match (self.send_block, &self.executable_target, self.source) {
            (Some(block), ..) => Err(block),
            (None, Some(target), _) => Ok(Some(target)),
            (None, None, Some(ChoiceSource::Session)) => Ok(None),
            (None, None, _) => Err(SendBlockReason::Preflight(PreflightBlockReason::NotReady)),
        }
    }

    /// The model the chat is on, whatever decided it: the one its page shows and its next send runs on.
    pub fn chat_model(&self) -> Option<&ModelKey> {
        self.selected.as_ref().or(self.executable_target.as_ref())
    }

    /// How the model of the chat gets a picture. `cloud` says whether the cloud can look at one for the user now, and
    /// is asked only where that decides.
    pub fn image_route(&self, cloud: impl FnOnce() -> bool) -> ImageRoute {
        let model = self.chat_model();
        let offered = self.choices.iter().find(|choice| Some(&choice.key) == model);
        match offered.and_then(|choice| choice.traits.as_ref()) {
            None => ImageRoute::Unknown,
            Some(traits) if traits.image_input => ImageRoute::Native,
            Some(_) if cloud() => ImageRoute::Cloud,
            Some(_) => ImageRoute::None,
        }
    }

    /// Where the user gets a blocked send going again, if anywhere.
    pub fn send_recovery_page(&self) -> Option<RecoveryPage> {
        self.send_block.and_then(send_recovery).and_then(ModelRecoveryAction::page)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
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
    /// A list of direct providers was fetched. One that is not newer than the one in force changes nothing.
    ByokCatalogArrived(ByokCatalogV2),
    /// What an earlier run stored was read at the start. It fills in only what this run does not know yet.
    StoredModelsArrived(StoredModels),
    /// The user's new-chat default model, parsed with [`preferred_model_ref`].
    PreferenceChanged(SavedDefault),
    /// The model an earlier run used last. It leads the list of its source and decides nothing.
    LastUsed(ModelKey),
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
