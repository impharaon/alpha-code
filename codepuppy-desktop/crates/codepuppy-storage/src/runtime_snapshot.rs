//! `ExtensionRuntimeSnapshotV1`, the engine's only installation and trust input, field for field the
//! published contract (`packages/ext/host/shared/extension-runtime-snapshot.ts`) that the engine's
//! reader (`extension-runtime-snapshot-read.ts`) accepts.
//!
//! [`PackagesDb::runtime_snapshot`](crate::PackagesDb::runtime_snapshot) derives it from committed ledger
//! rows and [`ExtensionRuntimeSnapshotStore::publish_typed`](crate::ExtensionRuntimeSnapshotStore::publish_typed)
//! writes it. Values the validated package definition owns (entries, secret needs, option definitions,
//! defaults) are carried verbatim: this crate does not reinterpret the package grammar.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::storage::RawReadOutcome;
use codepuppy_extensions::key::engine_project_key;
use codepuppy_extensions::published::{NoList, PublishedList};
use serde::{Serialize, Serializer};
use serde_json::{Map, Value};

use crate::io::read_raw;
use crate::packages_db::TrustDecision;

mod facts;

/// `v` of every snapshot this build writes.
pub const RUNTIME_SNAPSHOT_VERSION: u8 = 1;

/// Host platforms a copied package can carry executables for (the kernel's `TARGET_PLATFORMS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TargetPlatform {
    DarwinArm64,
    Win32X64,
    Win32Arm64,
}

impl TargetPlatform {
    /// The key a package definition's `platformTrees` uses for this platform.
    pub const fn key(self) -> &'static str {
        match self {
            Self::DarwinArm64 => "darwin-arm64",
            Self::Win32X64 => "win32-x64",
            Self::Win32Arm64 => "win32-arm64",
        }
    }
}

/// The whole snapshot. Encoded by [`ExtensionRuntimeSnapshotV1::encode`].
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ExtensionRuntimeSnapshotV1 {
    /// Committed ledger changes so far; a reader never lets a lower revision replace a higher one.
    pub revision: u64,
    #[serde(rename = "projectTrust")]
    pub project_trust: Vec<RuntimeProjectTrust>,
    /// Projection directories of the enabled, untripped skills.
    #[serde(rename = "enabledSkillDirs")]
    pub enabled_skill_dirs: Vec<EnabledSkillDir>,
    pub packages: Vec<RuntimePackage>,
}

/// The user's decision about one project's own extensions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeProjectTrust {
    pub scope_key: String,
    pub project_path: String,
    #[serde(serialize_with = "trust_column")]
    pub decision: TrustDecision,
}

fn trust_column<S: Serializer>(decision: &TrustDecision, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(decision.column())
}

/// Where a package is installed: `"global"` or the project's key and folder. `scope_key` is the ledger's; the engine
/// is told [`Self::engine_key`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeScope {
    Global,
    Project { scope_key: String, project_path: String },
}

impl RuntimeScope {
    /// What the engine calls its project (`scopeKey` of `packages/plugin/src/codepuppy-runtime-plugins.ts`); `None`
    /// where it is global.
    pub fn engine_key(&self) -> Option<String> {
        match self {
            Self::Global => None,
            Self::Project { project_path, .. } => Some(engine_project_key(project_path)),
        }
    }
}

impl Serialize for RuntimeScope {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Global => serializer.serialize_str("global"),
            Self::Project { project_path, .. } => {
                let key = engine_project_key(project_path);
                let mut scope = BTreeMap::new();
                scope.insert("projectPath", project_path);
                scope.insert("scopeKey", &key);
                scope.serialize(serializer)
            }
        }
    }
}

/// Scope of an enabled skill directory: `"global"` or the project's key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkillDirScope {
    Global,
    Project { scope_key: String },
}

impl Serialize for SkillDirScope {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Global => serializer.serialize_str("global"),
            Self::Project { scope_key } => BTreeMap::from([("scopeKey", scope_key)]).serialize(serializer),
        }
    }
}

/// One enabled skill's projection directory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EnabledSkillDir {
    pub scope: SkillDirScope,
    pub dir: String,
}

/// One installed package the engine may load.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimePackage {
    pub package_id: String,
    pub provider: String,
    pub name: String,
    pub scope: RuntimeScope,
    #[serde(serialize_with = "prefixed_digest")]
    pub manifest_digest: Sha256Digest,
    pub package_root: String,
    /// This host's executable name → path under `package_root`; present for copied packages that ship
    /// platform trees, even when none is built for this host.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub executables: Option<BTreeMap<String, String>>,
    pub plugin_data: String,
    /// Whether an admitted entry runs inside the engine process.
    pub host_code: bool,
    pub entries: Vec<RuntimeEntry>,
    /// The package definition's secret needs, verbatim.
    pub secrets: Vec<Value>,
    /// The package definition's option definitions, verbatim.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub option_defs: Option<Map<String, Value>>,
    /// The package definition's defaults, verbatim.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub defaults: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcp_versions: Option<BTreeMap<String, String>>,
    pub options: BTreeMap<String, Value>,
    /// Secret need id → `{file:<credential path>}` reference.
    pub secret_refs: BTreeMap<String, String>,
    pub grants: Vec<String>,
}

impl RuntimePackage {
    /// Where the package keeps its own data, which outlives its versions (`pluginDataDirectory` of
    /// `packages/ext/host/shared/installed-plugin-settings.ts`).
    pub fn data_folder(&self) -> PathBuf {
        let of_package = Sha256Digest::hash_bytes(self.package_id.as_bytes()).to_hex();
        Path::new(&self.plugin_data).join("opencode").join("plugin-data").join(of_package)
    }
}

fn prefixed_digest<S: Serializer>(digest: &Sha256Digest, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&format!("sha256:{}", digest.to_hex()))
}

/// One admitted entry of a package.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeEntry {
    /// The entry exactly as the validated package definition declares it.
    pub entry: Value,
    /// The engine-facing name of a skill, agent, command or connector.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_name: Option<String>,
    pub enabled: bool,
    /// The entry's host code is quarantined.
    pub tripped: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_code: Option<HostCodeBinding>,
}

impl RuntimeEntry {
    /// Enabled and not quarantined: what the engine may run.
    pub const fn live(&self) -> bool {
        self.enabled && !self.tripped
    }

    /// The text its definition has in `field`.
    pub fn text(&self, field: &str) -> Option<&str> {
        self.entry.get(field).and_then(Value::as_str)
    }
}

/// Where the engine loads a host plugin entry from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "materialization", rename_all = "kebab-case")]
pub enum HostCodeBinding {
    Copy {
        #[serde(rename = "sourceKey")]
        source_key: String,
        #[serde(rename = "policyResources")]
        policy_resources: Vec<String>,
        #[serde(rename = "runtimeDigest", serialize_with = "prefixed_digest")]
        runtime_digest: Sha256Digest,
        #[serde(rename = "runtimeRoot")]
        runtime_root: String,
        #[serde(rename = "loadTarget")]
        load_target: String,
    },
    Link {
        #[serde(rename = "sourceKey")]
        source_key: String,
        #[serde(rename = "policyResources")]
        policy_resources: Vec<String>,
    },
}

#[derive(Serialize)]
struct Wire<'a> {
    v: u8,
    #[serde(flatten)]
    snapshot: &'a ExtensionRuntimeSnapshotV1,
}

/// `value` with every object's keys in sorted order, whatever map order serde_json was built with.
fn canonical(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let sorted: BTreeMap<String, Value> = map.into_iter().map(|(key, item)| (key, canonical(item))).collect();
            Value::Object(sorted.into_iter().collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(canonical).collect()),
        other => other,
    }
}

impl ExtensionRuntimeSnapshotV1 {
    /// The file bytes: canonical JSON (keys sorted, no whitespace) and a final newline, as the
    /// published store writes it, so two publications of one state are byte-identical.
    pub fn encode(&self) -> Result<Vec<u8>, serde_json::Error> {
        let value = canonical(serde_json::to_value(Wire { v: RUNTIME_SNAPSHOT_VERSION, snapshot: self })?);
        let mut bytes = serde_json::to_vec(&value)?;
        bytes.push(b'\n');
        Ok(bytes)
    }
}

/// The installed packages as the engine is told of them in the file at `path`, or why nobody can tell.
pub fn read_published(path: &Path) -> Result<PublishedList, NoList> {
    match read_raw(path) {
        Ok(RawReadOutcome::Bytes(bytes)) => PublishedList::read(&bytes),
        Ok(RawReadOutcome::Missing) => Err(NoList::Missing),
        Err(_) => Err(NoList::Unreadable),
    }
}

/// What counts of the list at `path`: nothing of one that is none. One that cannot be read does not say that nothing is
/// installed.
pub fn read_what_counts(path: &Path) -> Result<PublishedList, NoList> {
    match read_published(path) {
        Err(NoList::Unreadable) => Err(NoList::Unreadable),
        listed => Ok(listed.unwrap_or_default()),
    }
}

#[cfg(test)]
mod tests;
