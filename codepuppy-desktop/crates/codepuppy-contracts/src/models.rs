//! Shared model contract (design §4.1, `model-default-core.ts`). The three predicates that
//! decide over these types live in `codepuppy-models`; this module only defines the data.

use serde::{Deserialize, Serialize};

use crate::entities::IdError;

macro_rules! model_id {
    ($($(#[$meta:meta])* $name:ident;)+) => {$(
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, IdError> {
                let value = value.into();
                if value.is_empty() {
                    return Err(IdError::Empty);
                }
                if value.len() > crate::entities::MAX_ID_BYTES {
                    return Err(IdError::TooLong { max: crate::entities::MAX_ID_BYTES });
                }
                if value.chars().any(char::is_control) {
                    return Err(IdError::ControlCharacter);
                }
                Ok(Self(value))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = IdError;
            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }
    )+};
}

model_id! {
    /// Engine provider identifier (platform gateway, BYOK provider or custom node).
    ProviderId;
    /// Model identifier within a provider.
    ModelId;
    /// Named reasoning variant of a model.
    ReasoningVariantId;
}

/// Where a model comes from. Persisted preferences are partitioned by source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModelSource {
    Platform,
    Byok,
    Custom,
}

/// A model as the engine registers it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineModelRef {
    pub provider_id: ProviderId,
    pub model_id: ModelId,
}

/// A model identity partitioned by source.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelKey {
    pub source: ModelSource,
    pub provider_id: ProviderId,
    pub model_id: ModelId,
}

impl ModelKey {
    pub fn engine_ref(&self) -> EngineModelRef {
        EngineModelRef { provider_id: self.provider_id.clone(), model_id: self.model_id.clone() }
    }
}

/// A model resolved for display and submission.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedModel {
    pub provider_id: ProviderId,
    pub model_id: ModelId,
    pub name: String,
    pub variants: Vec<ReasoningVariantId>,
}

/// What the engine has registered. An empty `Ready` list means the engine is ready and has
/// registered nothing; it never means "not ready" (#686).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "models", rename_all = "kebab-case")]
pub enum EngineModelFacts {
    NotReady,
    Ready(Vec<EngineModelRef>),
}

/// Why a kept selection is not currently usable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SelectedInvalidReason {
    NeedsLogin,
    NeedsCredit,
    ProviderGone,
}

/// Verdict on the current selection; selection retention and executability are separate.
pub type SelectedVerdict = Result<(), SelectedInvalidReason>;

/// Automatic default resolution.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "model", rename_all = "kebab-case")]
pub enum DefaultResolution {
    Model(ResolvedModel),
    /// Engine facts are not ready, or a platform preference awaits account verification.
    Wait,
    None,
}

/// Last check before submission. `NotReady` is "not known yet", never a refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PreflightBlockReason {
    NotReady,
    PlatformNeedsLogin,
    NothingUsable,
    ByokNotRegistered,
}

/// Why a send cannot go out now: the one verdict the composer consumes. A kept selection that is
/// not usable comes first, then the preflight; `NoModel` means there is neither a selection nor an
/// automatic default to run on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "reason", rename_all = "kebab-case")]
pub enum SendBlockReason {
    Selected(SelectedInvalidReason),
    Preflight(PreflightBlockReason),
    NoModel,
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn empty_ready_list_is_distinct_from_not_ready() {
        let empty = EngineModelFacts::Ready(Vec::new());
        assert_ne!(empty, EngineModelFacts::NotReady);
        assert_eq!(serde_json::to_string(&EngineModelFacts::NotReady).unwrap(), r#"{"kind":"not-ready"}"#);
        assert_eq!(serde_json::to_string(&empty).unwrap(), r#"{"kind":"ready","models":[]}"#);
    }

    #[test]
    fn closed_reason_sets_match_the_recovery_table() {
        let selected: Vec<String> = [
            SelectedInvalidReason::NeedsLogin,
            SelectedInvalidReason::NeedsCredit,
            SelectedInvalidReason::ProviderGone,
        ]
        .iter()
        .map(|reason| serde_json::to_string(reason).unwrap())
        .collect();
        assert_eq!(selected, ["\"needs-login\"", "\"needs-credit\"", "\"provider-gone\""]);
        let preflight: Vec<String> = [
            PreflightBlockReason::NotReady,
            PreflightBlockReason::PlatformNeedsLogin,
            PreflightBlockReason::NothingUsable,
            PreflightBlockReason::ByokNotRegistered,
        ]
        .iter()
        .map(|reason| serde_json::to_string(reason).unwrap())
        .collect();
        assert_eq!(
            preflight,
            ["\"not-ready\"", "\"platform-needs-login\"", "\"nothing-usable\"", "\"byok-not-registered\""]
        );
    }

    #[test]
    fn model_ids_reject_empty_values() {
        assert!(ProviderId::new("").is_err());
        assert!(serde_json::from_str::<ModelId>("\"\"").is_err());
    }
}
