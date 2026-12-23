//! What a window reopens with after the application was quit: the record alone. It is an app-shell
//! fact (design D3), so it belongs in the application state document and never in the settings.

use serde::{Deserialize, Serialize};

use crate::entities::CanonicalDirectory;
use crate::models::ModelKey;

/// Where one window left off. Every member is optional, so a document written before a member
/// existed still reads, and a folder or model that is gone is simply not restored.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowRestoreV1 {
    /// The folder the window worked in last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_workspace_dir: Option<CanonicalDirectory>,
    /// The model the window's user picked; without one the window sends on the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_model: Option<ModelKey>,
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use crate::models::{ModelId, ModelSource, ProviderId};

    use super::*;

    #[test]
    fn a_window_reopens_with_what_was_stored_and_an_older_document_still_reads() {
        assert_eq!(serde_json::from_str::<WindowRestoreV1>("{}").unwrap(), WindowRestoreV1::default());
        assert_eq!(serde_json::to_string(&WindowRestoreV1::default()).unwrap(), "{}");

        let left = WindowRestoreV1 {
            last_workspace_dir: Some(CanonicalDirectory::new("/项目/演示").unwrap()),
            selected_model: Some(ModelKey {
                source: ModelSource::Byok,
                provider_id: ProviderId::new("deepseek").unwrap(),
                model_id: ModelId::new("chat").unwrap(),
            }),
        };
        let stored = serde_json::to_string(&left).unwrap();
        assert_eq!(
            stored,
            r#"{"lastWorkspaceDir":"/项目/演示","selectedModel":{"source":"byok","providerId":"deepseek","modelId":"chat"}}"#
        );
        assert_eq!(serde_json::from_str::<WindowRestoreV1>(&stored).unwrap(), left);
        assert!(serde_json::from_str::<WindowRestoreV1>(r#"{"lastWorkspaceDir":"../up"}"#).is_err());
    }
}
