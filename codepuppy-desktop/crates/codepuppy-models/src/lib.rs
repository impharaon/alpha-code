//! Models domain: model choice, routing policy and custom providers (writers
//! `model-choice`, `model-routing-policy`, `custom-providers`). Design §4.1.
//!
//! The engine only reports registration facts through [`RegistrationSource`]; the
//! selection, default and preflight predicates are decided here and nowhere else
//! ([`resolve`]). [`ModelsService`] merges the inputs and publishes one [`Snapshot`].
#![forbid(unsafe_code)]

pub mod recovery;
pub mod resolve;
pub mod service;

use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration};
use codepuppy_contracts::models::{
    DefaultResolution, EngineModelFacts, EngineModelRef, ModelKey, PreflightBlockReason, SelectedInvalidReason,
    SendBlockReason,
};

pub use recovery::{ModelRecoveryAction, preflight_recovery, selected_recovery};
pub use resolve::{
    ByokCatalogProvider, ByokModelMeta, CatalogModel, ModelCatalog, ModelResolveCtx, PreflightCtx,
    check_selected_model, is_byok_engine_id, model_choices, model_source, preferred_model_ref, preflight_block_reason,
    resolve_default_model, send_verdict,
};
pub use service::{AccountFacts, CatalogFacts, ModelsService};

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
    /// Automatic default used when there is no explicit selection.
    pub default: DefaultResolution,
    /// Preflight of the explicit selection, or of the default when there is none.
    pub preflight: Option<PreflightBlockReason>,
    /// The model a send runs on. `None` exactly when [`Snapshot::send_block`] is set: whenever
    /// the kept selection is unusable or the preflight blocks. Consumers submit only this.
    pub executable_target: Option<ModelKey>,
    /// Why a send cannot go out now, if it cannot.
    pub send_block: Option<SendBlockReason>,
}

impl Snapshot {
    pub const fn initial(account_epoch: AccountEpoch) -> Self {
        Self {
            account_epoch,
            engine: EngineModelsSnapshot { generation: EngineGeneration::new(0), facts: EngineModelFacts::NotReady },
            choices: Vec::new(),
            selected: None,
            selected_invalid: None,
            default: DefaultResolution::Wait,
            preflight: Some(PreflightBlockReason::NotReady),
            executable_target: None,
            send_block: Some(SendBlockReason::Preflight(PreflightBlockReason::NotReady)),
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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Select(ModelKey),
    EngineFactsArrived(EngineModelsSnapshot),
    /// A new account epoch: facts of earlier epochs are dropped.
    AccountChanged(AccountEpoch),
    AccountFactsArrived(AccountFacts),
    CatalogChanged(CatalogFacts),
    /// The user's new-chat default model, parsed with [`preferred_model_ref`].
    PreferenceChanged(Option<EngineModelRef>),
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error(transparent)]
    Catalog(#[from] CatalogError),
    #[error("registration facts belong to an older engine generation")]
    StaleGeneration,
    #[error("account facts belong to an older account epoch")]
    StaleAccountEpoch,
}

#[cfg(test)]
mod tests;
