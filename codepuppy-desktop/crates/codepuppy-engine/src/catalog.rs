//! Read-only model catalog sources for the models domain. The composition root picks the
//! in-memory replay or the isolated engine models file; neither the domain nor the UI
//! changes with the choice.

use std::path::{Path, PathBuf};

use codepuppy_contracts::entities::EngineGeneration;
use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::models::{EngineModelFacts, EngineModelRef, ModelId, ProviderId};
use codepuppy_contracts::storage::RawReadOutcome;
use codepuppy_models::{CatalogError, EngineModelsSnapshot, RegistrationSource};
use codepuppy_storage::read_raw;
use serde_json::Value;

pub use crate::registration::ReplayRegistrationSource as ReplayCatalogAdapter;

/// Decodes the governed engine models base (`{ <provider>: { models: { <model>: … } } }`)
/// into the models it registers, ordered by provider then model.
pub fn decode_engine_models(bytes: &[u8]) -> Result<Vec<EngineModelRef>, CatalogError> {
    let Ok(Value::Object(providers)) = serde_json::from_slice::<Value>(bytes) else {
        return Err(CatalogError::Invalid);
    };
    let mut registered = Vec::new();
    for (provider, entry) in &providers {
        let Some(Value::Object(models)) = entry.get("models") else { return Err(CatalogError::Invalid) };
        let provider_id = ProviderId::new(provider.as_str()).map_err(|_| CatalogError::Invalid)?;
        for model in models.keys() {
            let model_id = ModelId::new(model.as_str()).map_err(|_| CatalogError::Invalid)?;
            registered.push(EngineModelRef { provider_id: provider_id.clone(), model_id });
        }
    }
    Ok(registered)
}

/// The engine models file of one data root, read without side effects on every snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveModelsFileAdapter {
    path: PathBuf,
    generation: EngineGeneration,
}

impl LiveModelsFileAdapter {
    /// Locates the file through the storage layout; nothing is read until a snapshot.
    pub fn new(layout: &ResolvedDataLayout, generation: EngineGeneration) -> Self {
        Self { path: layout.path(LayoutKey::EngineModels).to_path_buf(), generation }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// File-backed registration source the composition root swaps in for the replay source.
pub type FileRegistrationSource = LiveModelsFileAdapter;

impl RegistrationSource for LiveModelsFileAdapter {
    /// An absent file is "not ready" (no governed base has been materialised yet), never an
    /// empty registration; an unreadable file is unavailable; a malformed one is invalid.
    fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
        let facts = match read_raw(&self.path).map_err(|_| CatalogError::Unavailable)? {
            RawReadOutcome::Missing => EngineModelFacts::NotReady,
            RawReadOutcome::Bytes(bytes) => EngineModelFacts::Ready(decode_engine_models(&bytes)?),
        };
        Ok(EngineModelsSnapshot { generation: self.generation, facts })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::fs;

    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout};
    use codepuppy_storage::resolve_data_layout;

    use super::*;

    fn model(provider: &str, model: &str) -> EngineModelRef {
        EngineModelRef { provider_id: ProviderId::new(provider).unwrap(), model_id: ModelId::new(model).unwrap() }
    }

    const GOVERNED: &str = r#"{
      "codepuppy": { "id": "codepuppy", "env": [], "models": {
        "claude-fable-5": { "id": "claude-fable-5", "name": "Fable" },
        "claude-opus-5-5": { "id": "claude-opus-5-5" } } },
      "byok-openrouter": { "id": "byok-openrouter", "models": { "anthropic/claude": {} } },
      "codepuppy-catalog-ready": { "id": "codepuppy-catalog-ready", "env": [], "models": {} }
    }"#;

    #[test]
    fn the_governed_base_decodes_to_its_registered_models() {
        assert_eq!(
            decode_engine_models(GOVERNED.as_bytes()).unwrap(),
            [
                model("byok-openrouter", "anthropic/claude"),
                model("codepuppy", "claude-fable-5"),
                model("codepuppy", "claude-opus-5-5"),
            ]
        );
        assert_eq!(decode_engine_models(b"{}").unwrap(), [], "an empty base registers nothing");
    }

    #[test]
    fn malformed_bases_are_invalid() {
        for bytes in [
            &b"[]"[..],
            b"{not json",
            br#"{"p":{}}"#,
            br#"{"p":{"models":[]}}"#,
            br#"{"":{"models":{}}}"#,
            br#"{"p":{"models":{"":{}}}}"#,
        ] {
            assert_eq!(decode_engine_models(bytes), Err(CatalogError::Invalid), "{}", String::from_utf8_lossy(bytes));
        }
    }

    #[test]
    fn replay_and_file_sources_are_interchangeable() {
        let path = std::env::temp_dir().join(format!("cp-engine-catalog-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        let layout = resolve_data_layout(&DataRootLayout {
            channel: BuildChannel::Dev,
            root: DataRoot::new(path.clone()).unwrap(),
        })
        .unwrap();
        let generation = EngineGeneration::new(3);
        let live = LiveModelsFileAdapter::new(&layout, generation);
        assert_eq!(live.path(), layout.path(LayoutKey::EngineModels));
        assert_eq!(live.snapshot().unwrap().facts, EngineModelFacts::NotReady);
        assert!(!path.exists(), "a snapshot never creates the file");

        fs::create_dir_all(live.path().parent().unwrap()).unwrap();
        fs::write(live.path(), GOVERNED).unwrap();
        let from_file = live.snapshot().unwrap();
        let sources: [&dyn RegistrationSource; 2] = [&live, &ReplayCatalogAdapter::new(Ok(from_file.clone()))];
        for source in sources {
            assert_eq!(source.snapshot(), Ok(from_file.clone()));
        }
        assert_eq!(from_file.generation, generation);

        fs::write(live.path(), b"{oops").unwrap();
        assert_eq!(live.snapshot(), Err(CatalogError::Invalid));
        fs::remove_file(live.path()).unwrap();
        fs::create_dir_all(live.path()).unwrap();
        assert_eq!(live.snapshot(), Err(CatalogError::Unavailable), "a directory in its place is unreadable");
        let _ = fs::remove_dir_all(&path);
    }
}
