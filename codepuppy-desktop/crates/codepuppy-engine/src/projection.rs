//! Derived engine config per purpose (writer `engine-config-projection`, design §4.7 G1).
//!
//! The user capability config is read only. Each purpose keeps its own last-good engine
//! input: it advances only to a document that parsed, and a failed read or an invalid edit
//! leaves it exactly as it was (absent if it never existed). One purpose never reads,
//! borrows or writes the other purpose's file. Mirrors `writeUserEngineConfig` in
//! `packages/ui-mac/src/main/engine-explicit-config.ts` for the user layer.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use codepuppy_contracts::entities::EnginePurpose;
use codepuppy_contracts::layout::{LayoutError, LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};
use codepuppy_storage::{WriteHardening, engine_config_path, read_raw, writable_path, write_durable};
use serde_json::{Map, Value};

use crate::jsonc::{JsoncError, KeyPath, key_lines, parse_jsonc, strip_jsonc};
use crate::permission_rules::{PermissionRule, PermissionRules};

/// Retired top-level spellings and their replacements.
const LEGACY_TOP_LEVEL: [(&str, &str); 2] = [("agent", "agents"), ("command", "commands")];
/// Members `mcp` may hold; anything else is a flat legacy server entry.
const MCP_MEMBERS: [&str; 2] = ["servers", "timeout"];
const FILE_TOKEN: &str = "{file:";

/// Raw storage the projection needs. Paths are resolved by `codepuppy-storage` only.
pub trait EngineConfigStore {
    /// Side-effect-free read of the user capability config.
    fn read_user_config(&self) -> Result<RawReadOutcome, StorageFailure>;
    /// Directory against which relative `{file:…}` references of the user config resolve.
    fn user_config_dir(&self) -> Option<&Path>;
    fn read_last_good(&self, purpose: EnginePurpose) -> Result<RawReadOutcome, StorageFailure>;
    fn write_last_good(&self, purpose: EnginePurpose, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>>;
    /// Runs `critical` (read the user config, read the last-good document, write it) while no
    /// other projection of `purpose` through this store runs, so a stale read can never
    /// overwrite a newer projection of the same purpose.
    fn with_purpose_lock(
        &self,
        purpose: EnginePurpose,
        critical: &mut dyn FnMut() -> ProjectionReport,
    ) -> ProjectionReport;
}

/// One projection lock per purpose, shared by every clone of a store.
#[derive(Debug, Default)]
pub struct PurposeLocks {
    interactive: Mutex<()>,
    automation: Mutex<()>,
}

impl PurposeLocks {
    /// Runs `critical` holding `purpose`'s lock. The lock guards no data, so a poisoned lock is
    /// taken over rather than refused.
    pub fn run(&self, purpose: EnginePurpose, critical: &mut dyn FnMut() -> ProjectionReport) -> ProjectionReport {
        let lock = match purpose {
            EnginePurpose::Interactive => &self.interactive,
            EnginePurpose::Automation => &self.automation,
        };
        let _held = lock.lock().unwrap_or_else(PoisonError::into_inner);
        critical()
    }
}

/// A retired spelling found in the user config.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigDiagnostic {
    /// 1-based source line of the retired key.
    pub line: usize,
    pub legacy: String,
    pub replacement: String,
}

impl fmt::Display for ConfigDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "第 {} 行使用了旧写法 {}，请改为 {}", self.line, self.legacy, self.replacement)
    }
}

/// Why the user config was not projected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum UserConfigError {
    #[error(transparent)]
    Jsonc(#[from] JsoncError),
    #[error("the configuration root is not a JSON object")]
    NotAnObject,
}

/// Why the previous last-good document was kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeepCause {
    /// The user config exists but could not be read (distinct from a missing file).
    UserConfigUnreadable(StorageFailure),
    /// The user config is not a loadable JSONC object.
    UserError(UserConfigError),
}

/// Whether the purpose had a last-good document when it was kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LastGoodState {
    Present,
    Absent,
    Unknown,
}

/// Result of one projection for one purpose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectionOutcome {
    /// The last-good document was replaced by the new projection.
    Written,
    /// The new projection equals the current last-good document; nothing was written.
    Unchanged,
    /// The last-good document was left untouched.
    KeptLastGood { cause: KeepCause, last_good: LastGoodState },
    /// The atomic write failed; `Definite` keeps the old document, `Ambiguous` may not.
    WriteFailed(MutationFailure<StorageFailure>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectionReport {
    pub purpose: EnginePurpose,
    pub outcome: ProjectionOutcome,
    pub diagnostics: Vec<ConfigDiagnostic>,
}

fn last_good_state(store: &dyn EngineConfigStore, purpose: EnginePurpose) -> LastGoodState {
    match store.read_last_good(purpose) {
        Ok(RawReadOutcome::Missing) => LastGoodState::Absent,
        Ok(RawReadOutcome::Bytes(_)) => LastGoodState::Present,
        Err(_) => LastGoodState::Unknown,
    }
}

/// Removes retired spellings and reports where they were.
fn strip_legacy(
    mut config: Map<String, Value>,
    lines: &BTreeMap<KeyPath, usize>,
) -> (Map<String, Value>, Vec<ConfigDiagnostic>) {
    let line_of = |parent: Option<&str>, key: &str| {
        // Every key of the parsed object occurs in the source it was parsed from.
        lines.get(&KeyPath { parent: parent.map(str::to_owned), key: key.to_owned() }).copied().unwrap_or(1)
    };
    let mut diagnostics = Vec::new();
    for (legacy, replacement) in LEGACY_TOP_LEVEL {
        if config.remove(legacy).is_some() {
            diagnostics.push(ConfigDiagnostic {
                line: line_of(None, legacy),
                legacy: legacy.to_owned(),
                replacement: replacement.to_owned(),
            });
        }
    }
    if let Some(Value::Object(mcp)) = config.get_mut("mcp") {
        let flat: Vec<String> = mcp.keys().filter(|key| !MCP_MEMBERS.contains(&key.as_str())).cloned().collect();
        for key in flat {
            mcp.remove(&key);
            diagnostics.push(ConfigDiagnostic {
                line: line_of(Some("mcp"), &key),
                legacy: format!("mcp.{key}"),
                replacement: format!("mcp.servers.{key}"),
            });
        }
    }
    diagnostics.sort_by_key(|diagnostic| diagnostic.line);
    (config, diagnostics)
}

/// Writes the permission rules of `source`, the text of `user`, as the one list the engine makes of them:
/// the order they are written in is part of what they say, and a [`Map`] does not keep it. Rules that
/// cannot be read stay as they are, for the engine to judge.
fn list_permission_rules(user: &mut Map<String, Value>, source: &[u8]) {
    if !["tools", "permission"].iter().any(|section| user.contains_key(*section)) {
        return;
    }
    let Ok(rules) = PermissionRules::of_config(source) else { return };
    user.remove("tools");
    user.remove("permission");
    let rules = rules.everywhere().iter().map(PermissionRule::to_json).collect();
    user.insert("permissions".to_owned(), Value::Array(rules));
}

fn normalize_lexically(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// Makes relative `{file:…}` references absolute against `base`: the derived document lives
/// in another directory than the user config they were written for.
fn rebase_file_refs(text: &str, base: &Path) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(FILE_TOKEN) {
        let after = &rest[start + FILE_TOKEN.len()..];
        let Some(end) = after.find('}') else { break };
        let reference = &after[..end];
        out.push_str(&rest[..start]);
        let relative = !reference.is_empty() && !Path::new(reference).is_absolute() && !reference.starts_with("~/");
        let resolved = relative
            .then(|| normalize_lexically(&base.join(reference)))
            .and_then(|path| path.to_str().map(str::to_owned));
        out.push_str(FILE_TOKEN);
        out.push_str(resolved.as_deref().unwrap_or(reference));
        out.push('}');
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

fn rebase_value(value: &mut Value, base: &Path) {
    match value {
        Value::String(text) if text.contains(FILE_TOKEN) => *text = rebase_file_refs(text, base),
        Value::Array(items) => items.iter_mut().for_each(|item| rebase_value(item, base)),
        Value::Object(map) => map.values_mut().for_each(|item| rebase_value(item, base)),
        _ => {}
    }
}

fn record(value: Option<&Value>) -> Option<&Map<String, Value>> {
    value.and_then(Value::as_object)
}

/// Merges the purpose's runtime overlay under the user document (`mergePackageEngineDocument`):
/// user members win, skills are unioned, `agents`/`commands`/`providers` merge per entry and
/// `mcp.servers` merge per server.
pub fn merge_runtime_overlay(user: &Map<String, Value>, overlay: &Map<String, Value>) -> Map<String, Value> {
    let mut merged = overlay.clone();
    merged.extend(user.iter().map(|(key, value)| (key.clone(), value.clone())));
    if let Some(Value::Array(base)) = overlay.get("skills") {
        let added = match user.get("skills") {
            Some(Value::Array(items)) => items.as_slice(),
            Some(Value::Object(skills)) => skills.get("paths").and_then(Value::as_array).map_or(&[][..], Vec::as_slice),
            _ => &[],
        };
        let mut skills: Vec<Value> = Vec::new();
        for item in base.iter().chain(added) {
            if !skills.contains(item) {
                skills.push(item.clone());
            }
        }
        merged.insert("skills".to_owned(), Value::Array(skills));
    }
    let empty = Map::new();
    for key in ["agents", "commands", "providers"] {
        let (base, added) = (record(overlay.get(key)), record(user.get(key)));
        if base.is_none() && added.is_none() {
            continue;
        }
        let (base, added) = (base.unwrap_or(&empty), added.unwrap_or(&empty));
        let mut entries = Map::new();
        for name in base.keys().chain(added.keys()) {
            let entry = match (base.get(name), added.get(name)) {
                (Some(Value::Object(from)), Some(Value::Object(over))) => {
                    let mut both = from.clone();
                    both.extend(over.iter().map(|(field, value)| (field.clone(), value.clone())));
                    Some(Value::Object(both))
                }
                (_, Some(over)) if !over.is_null() => Some(over.clone()),
                (Some(from), _) if !from.is_null() => Some(from.clone()),
                _ => None,
            };
            if let Some(entry) = entry {
                entries.insert(name.clone(), entry);
            }
        }
        merged.insert(key.to_owned(), Value::Object(entries));
    }
    let (overlay_mcp, user_mcp) =
        (record(overlay.get("mcp")).unwrap_or(&empty), record(user.get("mcp")).unwrap_or(&empty));
    let (overlay_servers, user_servers) = (record(overlay_mcp.get("servers")), record(user_mcp.get("servers")));
    if overlay_servers.is_some() || user_servers.is_some() {
        let mut mcp = overlay_mcp.clone();
        mcp.extend(user_mcp.iter().map(|(key, value)| (key.clone(), value.clone())));
        let mut servers = overlay_servers.cloned().unwrap_or_default();
        servers.extend(user_servers.unwrap_or(&empty).iter().map(|(key, value)| (key.clone(), value.clone())));
        mcp.insert("servers".to_owned(), Value::Object(servers));
        merged.insert("mcp".to_owned(), Value::Object(mcp));
    }
    merged
}

fn encode(document: &Map<String, Value>) -> Option<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(document).ok()?;
    bytes.push(b'\n');
    Some(bytes)
}

/// Projects the user capability config into `purpose`'s last-good engine input, merged
/// with that purpose's runtime `overlay`.
pub fn project_user_engine_config(
    store: &dyn EngineConfigStore,
    purpose: EnginePurpose,
    overlay: Option<&Map<String, Value>>,
) -> ProjectionReport {
    store.with_purpose_lock(purpose, &mut || project_locked(store, purpose, overlay))
}

/// The read-to-commit section of one projection; runs under `purpose`'s lock.
fn project_locked(
    store: &dyn EngineConfigStore,
    purpose: EnginePurpose,
    overlay: Option<&Map<String, Value>>,
) -> ProjectionReport {
    let report = |outcome, diagnostics| ProjectionReport { purpose, outcome, diagnostics };
    let keep = |cause| ProjectionOutcome::KeptLastGood { cause, last_good: last_good_state(store, purpose) };
    let source = match store.read_user_config() {
        Ok(RawReadOutcome::Missing) => b"{}".to_vec(),
        Ok(RawReadOutcome::Bytes(bytes)) => bytes,
        Err(failure) => return report(keep(KeepCause::UserConfigUnreadable(failure)), Vec::new()),
    };
    let parsed = match parse_jsonc(&source) {
        Ok(Value::Object(config)) => config,
        Ok(_) => return report(keep(KeepCause::UserError(UserConfigError::NotAnObject)), Vec::new()),
        Err(error) => return report(keep(KeepCause::UserError(error.into())), Vec::new()),
    };
    let lines = strip_jsonc(&source).map(|stripped| key_lines(&stripped, &["mcp"])).unwrap_or_default();
    let (mut user, diagnostics) = strip_legacy(parsed, &lines);
    list_permission_rules(&mut user, &source);
    if let Some(base) = store.user_config_dir() {
        user.values_mut().for_each(|value| rebase_value(value, base));
    }
    let projected = match overlay {
        Some(overlay) => merge_runtime_overlay(&user, overlay),
        None => user,
    };
    let Some(bytes) = encode(&projected) else {
        return report(ProjectionOutcome::WriteFailed(MutationFailure::definite(StorageFailure::Other)), diagnostics);
    };
    if matches!(store.read_last_good(purpose), Ok(RawReadOutcome::Bytes(current)) if current == bytes) {
        return report(ProjectionOutcome::Unchanged, diagnostics);
    }
    let outcome = match store.write_last_good(purpose, &bytes) {
        Ok(()) => ProjectionOutcome::Written,
        Err(failure) => ProjectionOutcome::WriteFailed(failure),
    };
    report(outcome, diagnostics)
}

/// The engine config files of one data root. The desktop runs the primary engine alone (U-28), so its
/// starts read and write the interactive last-good document only, for automation runs too.
#[derive(Clone)]
pub struct EngineConfigFiles {
    user_config: PathBuf,
    interactive: PathBuf,
    automation: PathBuf,
    hardening: Arc<dyn WriteHardening>,
    locks: Arc<PurposeLocks>,
}

/// Why the engine config files could not be located.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EngineConfigPathError {
    #[error(transparent)]
    Layout(#[from] LayoutError),
}

impl EngineConfigFiles {
    /// Locates the files through the storage layout, whose [`engine_config_path`] is the single
    /// path authority of both purposes. Nothing is read or created.
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Result<Self, EngineConfigPathError> {
        let user_config = writable_path(layout, LayoutKey::Config)?.to_path_buf();
        Ok(Self {
            user_config,
            interactive: engine_config_path(layout, EnginePurpose::Interactive),
            automation: engine_config_path(layout, EnginePurpose::Automation),
            hardening,
            locks: Arc::default(),
        })
    }

    /// The last-good file of `purpose`; the two purposes never share one.
    pub fn last_good_path(&self, purpose: EnginePurpose) -> &Path {
        match purpose {
            EnginePurpose::Interactive => &self.interactive,
            EnginePurpose::Automation => &self.automation,
        }
    }
}

impl fmt::Debug for EngineConfigFiles {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EngineConfigFiles")
            .field("user_config", &self.user_config)
            .field("interactive", &self.interactive)
            .field("automation", &self.automation)
            .finish_non_exhaustive()
    }
}

impl EngineConfigStore for EngineConfigFiles {
    fn read_user_config(&self) -> Result<RawReadOutcome, StorageFailure> {
        read_raw(&self.user_config)
    }

    fn user_config_dir(&self) -> Option<&Path> {
        self.user_config.parent()
    }

    fn read_last_good(&self, purpose: EnginePurpose) -> Result<RawReadOutcome, StorageFailure> {
        read_raw(self.last_good_path(purpose))
    }

    fn write_last_good(&self, purpose: EnginePurpose, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        // The user config may inline credentials, so the derived copy is owner-only.
        write_durable(self.last_good_path(purpose), bytes, Confidentiality::OwnerOnly, self.hardening.as_ref())
    }

    fn with_purpose_lock(
        &self,
        purpose: EnginePurpose,
        critical: &mut dyn FnMut() -> ProjectionReport,
    ) -> ProjectionReport {
        self.locks.run(purpose, critical)
    }
}

#[cfg(test)]
mod tests;
