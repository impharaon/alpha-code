//! Models domain: model choice, routing policy and custom providers (writers
//! `model-choice`, `model-routing-policy`, `custom-providers`). Design §4.1.
//!
//! The engine only reports registration facts through [`RegistrationSource`]; the
//! selection, default and preflight predicates are decided here and nowhere else.
#![forbid(unsafe_code)]

use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration};
use codepuppy_contracts::models::{EngineModelFacts, ModelKey, PreflightBlockReason, SelectedInvalidReason};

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
    pub selected: Option<ModelKey>,
    pub selected_invalid: Option<SelectedInvalidReason>,
    pub preflight: Option<PreflightBlockReason>,
}

impl Snapshot {
    pub const fn initial(account_epoch: AccountEpoch) -> Self {
        Self {
            account_epoch,
            engine: EngineModelsSnapshot { generation: EngineGeneration::new(0), facts: EngineModelFacts::NotReady },
            choices: Vec::new(),
            selected: None,
            selected_invalid: None,
            preflight: Some(PreflightBlockReason::NotReady),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Select(ModelKey),
    EngineFactsArrived(EngineModelsSnapshot),
    AccountChanged(AccountEpoch),
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error(transparent)]
    Catalog(#[from] CatalogError),
    #[error("registration facts belong to an older engine generation")]
    StaleGeneration,
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    struct Replay(EngineModelsSnapshot);

    impl RegistrationSource for Replay {
        fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
            Ok(self.0.clone())
        }
    }

    fn facts_of(ports: &dyn Ports) -> EngineModelFacts {
        ports.snapshot().unwrap().facts
    }

    #[test]
    fn initial_snapshot_is_not_ready_rather_than_empty() {
        let snapshot = Snapshot::initial(AccountEpoch::new(1));
        assert_eq!(snapshot.engine.facts, EngineModelFacts::NotReady);
        assert_eq!(snapshot.preflight, Some(PreflightBlockReason::NotReady));
    }

    #[test]
    fn any_registration_source_serves_as_ports() {
        let replay = Replay(EngineModelsSnapshot {
            generation: EngineGeneration::new(3),
            facts: EngineModelFacts::Ready(Vec::new()),
        });
        assert_eq!(facts_of(&replay), EngineModelFacts::Ready(Vec::new()));
    }
}
