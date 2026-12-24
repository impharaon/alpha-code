//! Where the models domain reads what an engine registered when no engine can be asked: the
//! in-memory replay, or the record the last engine run left in the data root. The composition root
//! picks one; neither the domain nor the UI changes with the choice.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use codepuppy_contracts::entities::EngineGeneration;
use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::models::{EngineModelFacts, EngineModelRef};
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome};
use codepuppy_models::{CatalogError, EngineModelsSnapshot, RegisteredFor, RegistrationSource};
use codepuppy_storage::{WriteHardening, read_raw, write_durable};
use serde::{Deserialize, Serialize};

pub use crate::registration::ReplayRegistrationSource as ReplayCatalogAdapter;

/// The generation of [`RegistrationRecord`]. A record of any other is not read.
const RECORD_VERSION: u32 = 1;

/// The models an engine registered, as the data root keeps them for the next run.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RegistrationRecord {
    v: u32,
    account: Option<String>,
    configuration: Sha256Digest,
    models: Vec<EngineModelRef>,
}

/// Says what an engine started now would register its models for. It reads files.
pub type RegistersFor = Arc<dyn Fn() -> RegisteredFor + Send + Sync>;

/// The registration record of one data root, read without side effects on every snapshot.
#[derive(Clone)]
pub struct LiveModelsFileAdapter {
    path: PathBuf,
    generation: EngineGeneration,
    now: Option<RegistersFor>,
}

impl std::fmt::Debug for LiveModelsFileAdapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveModelsFileAdapter").field("path", &self.path).finish_non_exhaustive()
    }
}

impl LiveModelsFileAdapter {
    /// Locates the file through the storage layout; nothing is read until a snapshot.
    pub fn new(layout: &ResolvedDataLayout, generation: EngineGeneration) -> Self {
        Self { path: layout.path(LayoutKey::EngineModels).to_path_buf(), generation, now: None }
    }

    /// The same that takes a record only while it is of what `now` says. Any other is not known to
    /// hold for the engine that would start.
    #[must_use]
    pub fn fitting(self, now: RegistersFor) -> Self {
        Self { now: Some(now), ..self }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Keeps `models`, which an engine registered for `reported_for`, in place of the record before.
    pub fn keep(
        &self,
        reported_for: &RegisteredFor,
        models: &[EngineModelRef],
        hardening: &dyn WriteHardening,
    ) -> Result<(), CatalogError> {
        let RegisteredFor { account, configuration } = reported_for.clone();
        let record = RegistrationRecord { v: RECORD_VERSION, account, configuration, models: models.to_vec() };
        let bytes = serde_json::to_vec(&record).map_err(|_| CatalogError::Invalid)?;
        if matches!(read_raw(&self.path), Ok(RawReadOutcome::Bytes(kept)) if kept == bytes) {
            return Ok(());
        }
        write_durable(&self.path, &bytes, Confidentiality::Ordinary, hardening).map_err(|_| CatalogError::Unavailable)
    }
}

/// File-backed registration source the composition root swaps in for the replay source.
pub type FileRegistrationSource = LiveModelsFileAdapter;

impl RegistrationSource for LiveModelsFileAdapter {
    /// An absent record, and one of something else, is "not ready", never an empty registration; an
    /// unreadable file is unavailable; a malformed one is invalid.
    fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
        let facts = match read_raw(&self.path).map_err(|_| CatalogError::Unavailable)? {
            RawReadOutcome::Missing => EngineModelFacts::NotReady,
            RawReadOutcome::Bytes(bytes) => {
                let record: RegistrationRecord = serde_json::from_slice(&bytes).map_err(|_| CatalogError::Invalid)?;
                if record.v != RECORD_VERSION {
                    return Err(CatalogError::Invalid);
                }
                let kept_for = RegisteredFor { account: record.account, configuration: record.configuration };
                match &self.now {
                    Some(now) if now() != kept_for => EngineModelFacts::NotReady,
                    _ => EngineModelFacts::Ready(record.models),
                }
            }
        };
        Ok(EngineModelsSnapshot { generation: self.generation, facts })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::fs;
    use std::sync::Mutex;

    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout};
    use codepuppy_contracts::models::{ModelId, ProviderId};
    use codepuppy_storage::resolve_data_layout;

    use super::*;

    struct Unhardened;

    impl WriteHardening for Unhardened {
        fn restrict_to_owner(&self, _path: &Path) -> std::io::Result<()> {
            Ok(())
        }

        fn sync_directory(&self, _directory: &Path) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn model(provider: &str, model: &str) -> EngineModelRef {
        EngineModelRef { provider_id: ProviderId::new(provider).unwrap(), model_id: ModelId::new(model).unwrap() }
    }

    fn reported_for(account: Option<&str>, configuration: &str) -> RegisteredFor {
        RegisteredFor {
            account: account.map(str::to_owned),
            configuration: Sha256Digest::hash_bytes(configuration.as_bytes()),
        }
    }

    /// The record of an empty data root of its own.
    fn fresh(name: &str) -> (PathBuf, LiveModelsFileAdapter) {
        let path = std::env::temp_dir().join(format!("cp-engine-catalog-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(path.clone()).unwrap() };
        let layout = resolve_data_layout(&layout).unwrap();
        let record = LiveModelsFileAdapter::new(&layout, EngineGeneration::new(3));
        assert_eq!(record.path(), layout.path(LayoutKey::EngineModels));
        (path, record)
    }

    #[test]
    fn what_an_engine_registered_is_read_back_and_a_replay_of_it_is_interchangeable() {
        let (path, record) = fresh("kept");
        assert_eq!(record.snapshot().unwrap().facts, EngineModelFacts::NotReady);
        assert!(!path.exists(), "a snapshot never creates the file");

        let models = [model("byok-openrouter", "anthropic/claude"), model("codepuppy", "claude-fable-5")];
        record.keep(&reported_for(None, "one"), &models, &Unhardened).unwrap();
        let from_file = record.snapshot().unwrap();
        assert_eq!(from_file.facts, EngineModelFacts::Ready(models.to_vec()));
        assert_eq!(from_file.generation, EngineGeneration::new(3));
        let sources: [&dyn RegistrationSource; 2] = [&record, &ReplayCatalogAdapter::new(Ok(from_file.clone()))];
        for source in sources {
            assert_eq!(source.snapshot(), Ok(from_file.clone()));
            assert_eq!(source.keep(), Ok(()), "neither has an engine to keep anything of");
        }

        // An engine that offers nothing said so, which is not the same as not being known.
        record.keep(&reported_for(None, "one"), &[], &Unhardened).unwrap();
        assert_eq!(record.snapshot().unwrap().facts, EngineModelFacts::Ready(Vec::new()));
        fs::remove_dir_all(&path).unwrap();
    }

    #[test]
    fn a_record_of_another_account_or_configuration_is_not_known_to_hold_now() {
        let (path, record) = fresh("fits");
        let now = Arc::new(Mutex::new(reported_for(Some("acct:a"), "one")));
        let asked = Arc::clone(&now);
        let fitting = record.fitting(Arc::new(move || asked.lock().unwrap().clone()));
        let models = [model("codepuppy", "m")];
        fitting.keep(&reported_for(Some("acct:a"), "one"), &models, &Unhardened).unwrap();
        let ready = EngineModelFacts::Ready(models.to_vec());
        assert_eq!(fitting.snapshot().unwrap().facts, ready);
        for other in
            [reported_for(None, "one"), reported_for(Some("acct:b"), "one"), reported_for(Some("acct:a"), "two")]
        {
            *now.lock().unwrap() = other;
            assert_eq!(fitting.snapshot().unwrap().facts, EngineModelFacts::NotReady);
        }
        *now.lock().unwrap() = reported_for(Some("acct:a"), "one");
        assert_eq!(fitting.snapshot().unwrap().facts, ready, "reading it changed nothing");
        fs::remove_dir_all(&path).unwrap();
    }

    #[test]
    fn a_record_that_cannot_be_read_says_so_and_is_replaced_by_the_next_one() {
        let (path, record) = fresh("damaged");
        fs::create_dir_all(record.path().parent().unwrap()).unwrap();
        for damaged in [
            &b"{oops"[..],
            br#"{"codepuppy":{"models":{"m":{}}}}"#,
            br#"{"v":2,"account":null,"configuration":"0000000000000000000000000000000000000000000000000000000000000000","models":[]}"#,
            br#"{"v":1,"account":null,"configuration":"short","models":[]}"#,
        ] {
            fs::write(record.path(), damaged).unwrap();
            assert_eq!(record.snapshot(), Err(CatalogError::Invalid), "{}", String::from_utf8_lossy(damaged));
        }
        record.keep(&reported_for(None, "one"), &[model("p", "m")], &Unhardened).unwrap();
        assert_eq!(record.snapshot().unwrap().facts, EngineModelFacts::Ready(vec![model("p", "m")]));

        fs::remove_file(record.path()).unwrap();
        fs::create_dir_all(record.path()).unwrap();
        assert_eq!(record.snapshot(), Err(CatalogError::Unavailable), "a directory in its place is unreadable");
        let kept = record.keep(&reported_for(None, "one"), &[], &Unhardened);
        assert_eq!(kept, Err(CatalogError::Unavailable), "and nothing can be kept there");
        fs::remove_dir_all(&path).unwrap();
    }
}
