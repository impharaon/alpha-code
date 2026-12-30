//! Where the models domain reads what an engine registered when no engine can be asked: the
//! in-memory replay, or the record the last engine run left in the data root. The composition root
//! picks one; neither the domain nor the UI changes with the choice. And the other way round: the models an engine is
//! started with ([`pin_catalog`]).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use codepuppy_contracts::entities::EngineGeneration;
use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::models::{EngineModelFacts, EngineModelRef};
use codepuppy_contracts::primitives::{Sha256Digest, UtcTimestamp};
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome};
use codepuppy_extensions::encoding::format_iso_utc;
use codepuppy_models::{
    CatalogError, EngineModelsSnapshot, KeptOffer, RegisteredFor, RegistrationSource, applied_platform_catalog,
    decode_byok_catalog_v2, packaged_byok_catalog,
};
use codepuppy_permissions::rules::AccountPartition;
use codepuppy_storage::{WriteHardening, read_raw, write_durable};
use serde::{Deserialize, Serialize};
use serde_json::Value;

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

/// The models an engine is started with (`codepuppy-applied-catalog.json`). Without a list of the direct
/// providers it takes those it was built with, which are the ones this application comes with.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppliedCatalog<'a, P> {
    generation: u64,
    /// Whose list `platform` is, by the name of their rules.
    account: Option<&'a str>,
    platform: Option<P>,
    #[serde(skip_serializing_if = "Option::is_none")]
    byok: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    byok_source: Option<&'static str>,
}

/// The list of direct providers a fetch kept in `bytes`, when it is newer than the one this application
/// comes with.
fn fetched_providers(bytes: &[u8]) -> Option<Value> {
    let kept = decode_byok_catalog_v2(std::str::from_utf8(bytes).ok()?).ok()?;
    kept.in_place_of(packaged_byok_catalog().as_ref())?;
    serde_json::from_slice(bytes).ok()
}

/// Writes the platform's models and the direct providers as the engine of `generation` gets to know them.
/// An engine reads them as it starts, from a copy of its own: the kept lists may be replaced by a fetch
/// meanwhile (`pinAppliedCatalog` of `codepuppy-live-allowlist.ts`). Without a catalog of `account` it knows none
/// of the platform's. A list that is there and cannot be read is the one the engine before had for `account`.
pub fn pin_catalog(
    layout: &ResolvedDataLayout,
    generation: EngineGeneration,
    account: &AccountPartition,
    hardening: &dyn WriteHardening,
) -> Result<(), CatalogError> {
    let path = layout.path(LayoutKey::AppliedCatalog);
    let before = |list: &str| match read_raw(path) {
        Ok(RawReadOutcome::Bytes(bytes)) => Some(serde_json::from_slice::<Value>(&bytes).ok()?.get_mut(list)?.take()),
        Ok(RawReadOutcome::Missing) | Err(_) => None,
    };
    let account = (*account != AccountPartition::Anonymous).then(|| account.key());
    let kept = layout.path(LayoutKey::LiveModels);
    let platform = match read_raw(kept) {
        Ok(RawReadOutcome::Bytes(bytes)) => {
            // It is written once, when it was fetched.
            let written = kept.metadata().and_then(|file| file.modified()).ok();
            let fetched = written.and_then(|at| i64::try_from(at.duration_since(UNIX_EPOCH).ok()?.as_millis()).ok());
            let fetched = format_iso_utc(UtcTimestamp::from_epoch_millis(fetched.unwrap_or_default()));
            let catalog = KeptOffer::read(&bytes).and_then(|kept| kept.seen_by(account));
            let applied = catalog.map(|catalog| serde_json::to_value(applied_platform_catalog(&catalog, &fetched)));
            applied.transpose().map_err(|_| CatalogError::Invalid)?
        }
        Ok(RawReadOutcome::Missing) => None,
        Err(_) => before("account").filter(|of| of.as_str() == account).and_then(|_| before("platform")),
    };
    let byok = match read_raw(layout.path(LayoutKey::ByokCatalog)) {
        Ok(RawReadOutcome::Bytes(bytes)) => fetched_providers(&bytes),
        Ok(RawReadOutcome::Missing) => None,
        // The application may come with a newer one by now.
        Err(_) => before("byok").and_then(|had| fetched_providers(had.to_string().as_bytes())),
    };
    let byok_source = byok.is_some().then_some("remote");
    let applied = AppliedCatalog { generation: generation.get(), account, platform, byok, byok_source };
    let applied = serde_json::to_vec(&applied).map_err(|_| CatalogError::Invalid)?;
    write_durable(path, &applied, Confidentiality::Ordinary, hardening).map_err(|_| CatalogError::Unavailable)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::fs;
    use std::sync::Mutex;

    use codepuppy_contracts::entities::AccountId;
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout};
    use codepuppy_contracts::models::{ModelId, ProviderId};
    use codepuppy_permissions::partitions::account_partition;
    use codepuppy_storage::resolve_data_layout;
    use serde_json::json;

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

    /// An empty data root of its own.
    fn data_root(name: &str) -> (PathBuf, ResolvedDataLayout) {
        let path = std::env::temp_dir().join(format!("cp-engine-catalog-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(path.clone()).unwrap() };
        (path, resolve_data_layout(&layout).unwrap())
    }

    /// The record of one.
    fn fresh(name: &str) -> (PathBuf, LiveModelsFileAdapter) {
        let (path, layout) = data_root(name);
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

    /// The kept lists of models are there and cannot be read for a moment. That is not that there are none: the engine
    /// that starts then knows those the one before it had. Where there is no list there is nothing to know.
    #[test]
    fn a_list_of_models_that_cannot_be_read_is_the_one_the_engine_before_had() {
        const PLATFORM: &str = include_str!(
            "../../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v4/fixtures/producer/model-catalog.json"
        );
        const DIRECT: &str = include_str!(
            "../../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v2/fixtures/producer/byok-catalog.json"
        );
        enum Kept {
            Whole,
            Unread,
            Gone,
        }

        let (path, layout) = data_root("applied");
        let of = |producer: &str| serde_json::from_str::<Value>(producer).unwrap()["value"].take();
        let (platform, mut direct) = (of(PLATFORM), of(DIRECT));
        // It is newer than the one the application comes with.
        direct["catalog_version"] = json!(1_000_000);
        let account = |id: &str| account_partition(Some(&AccountId::new(id).unwrap()));
        let (own, other) = (account("acct_a"), account("acct_b"));
        let platform = json!({ "account": own.key(), "catalog": platform });
        let lists = [(LayoutKey::LiveModels, platform), (LayoutKey::ByokCatalog, direct)];
        let are = |kept: &Kept| {
            for (key, list) in &lists {
                let at = layout.path(*key);
                let _ = fs::remove_file(at).or_else(|_| fs::remove_dir_all(at));
                fs::create_dir_all(at.parent().unwrap()).unwrap();
                match kept {
                    Kept::Whole => fs::write(at, list.to_string()).unwrap(),
                    Kept::Unread => fs::create_dir(at).unwrap(),
                    Kept::Gone => {}
                }
            }
        };
        // The models of the platform and the version of the list of the direct providers the engine `number` knows that
        // starts for `account`.
        let knows_for = |number: u64, account: &AccountPartition| {
            pin_catalog(&layout, EngineGeneration::new(number), account, &Unhardened).unwrap();
            let applied = fs::read(layout.path(LayoutKey::AppliedCatalog)).unwrap();
            let applied: Value = serde_json::from_slice(&applied).unwrap();
            assert_eq!(applied["generation"], number);
            let models = applied["platform"]["models"].as_array().map_or(0, Vec::len);
            (models, applied["byok"]["catalog_version"].as_u64(), applied["byokSource"].as_str().map(str::to_owned))
        };
        let knows = |number: u64| knows_for(number, &own);
        are(&Kept::Whole);
        let whole = knows(1);
        let without_the_platform = (0, whole.1, whole.2.clone());
        assert_eq!(knows_for(1, &other), without_the_platform, "the list of the platform is of somebody else");
        assert_eq!(knows_for(1, &AccountPartition::Anonymous), whole, "nobody is signed in");
        knows(1);
        are(&Kept::Unread);
        let while_unread = [knows(2), knows(3)];
        assert_eq!(knows_for(3, &other), without_the_platform);
        knows_for(3, &own);
        are(&Kept::Gone);
        let gone = knows(4);
        are(&Kept::Unread);
        let nothing = (0, None, None);
        assert_eq!((while_unread, gone, knows(5)), ([whole.clone(), whole.clone()], nothing.clone(), nothing));
        assert!(whole.0 > 0 && whole.1 == Some(1_000_000) && whole.2.as_deref() == Some("remote"), "{whole:?}");
        fs::remove_dir_all(&path).unwrap();
    }
}
