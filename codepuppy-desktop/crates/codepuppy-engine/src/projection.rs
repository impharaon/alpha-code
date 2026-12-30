//! Derived config of the one engine (writer `engine-config-projection`, design §4.7 G1, U-28).
//!
//! The user capability config is read only. The engine, for conversations and automation runs alike,
//! takes the last-good input: what is the user's in it advances only to a document that parsed, and a
//! failed read or an invalid edit leaves that as it was (absent if it never existed). What the application
//! puts below and above it advances all the same. Mirrors `writeEngineConfigFiles` in
//! `packages/ui-mac/src/main/engine-explicit-config.ts`, whose two files are one here.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use codepuppy_contracts::layout::{LayoutError, LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::primitives::{MutationFailure, Sha256Digest};
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};
use codepuppy_settings::connectors_on;
use codepuppy_storage::{FileMark, WriteHardening, read_raw, writable_path, write_durable};
use serde_json::{Map, Value};

use crate::client::wire::lock;
use crate::jsonc::{JsoncError, KeyPath, key_lines, parse_jsonc, strip_jsonc};
use crate::permission_rules::{PermissionRule, PermissionRules};

/// Retired top-level spellings and their replacements.
const LEGACY_TOP_LEVEL: [(&str, &str); 2] = [("agent", "agents"), ("command", "commands")];
/// Members `mcp` may hold; anything else is a flat legacy server entry.
const MCP_MEMBERS: [&str; 2] = ["servers", "timeout"];
const FILE_TOKEN: &str = "{file:";
/// Begins the first line of a last-good document with layers: a comment, in which the user's part is kept as it
/// was before they were put to it.
const USERS_PART: &str = "// codepuppy-user:";

/// Raw storage the projection needs. Paths are resolved by `codepuppy-storage` only.
pub trait EngineConfigStore {
    /// Side-effect-free read of the user capability config.
    fn read_user_config(&self) -> Result<RawReadOutcome, StorageFailure>;
    /// Directory against which relative `{file:…}` references of the user config resolve.
    fn user_config_dir(&self) -> Option<&Path>;
    fn read_last_good(&self) -> Result<RawReadOutcome, StorageFailure>;
    fn write_last_good(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>>;
    /// Runs `critical` (read the user config, read the last-good document, write it) while no
    /// other projection through this store runs, so a stale read can never overwrite a newer
    /// projection.
    fn with_projection_lock(&self, critical: &mut dyn FnMut() -> ProjectionReport) -> ProjectionReport;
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

/// Whether there was a last-good document when it was kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LastGoodState {
    Present,
    Absent,
    Unknown,
}

/// Result of one projection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectionOutcome {
    /// The last-good document was replaced by the new projection.
    Written,
    /// The new projection equals the current last-good document; nothing was written.
    Unchanged,
    /// The user's part of the last-good document is the one it had; without layers it was left untouched. While that part
    /// cannot be read nothing is written, and the projection failed.
    KeptLastGood { cause: KeepCause, last_good: LastGoodState },
    /// The atomic write failed; `Definite` keeps the old document, `Ambiguous` may not.
    WriteFailed(MutationFailure<StorageFailure>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectionReport {
    pub outcome: ProjectionOutcome,
    pub diagnostics: Vec<ConfigDiagnostic>,
}

fn last_good_state(store: &dyn EngineConfigStore) -> LastGoodState {
    match store.read_last_good() {
        Ok(RawReadOutcome::Missing) => LastGoodState::Absent,
        Ok(RawReadOutcome::Bytes(_)) => LastGoodState::Present,
        Err(_) => LastGoodState::Unknown,
    }
}

/// What the engine is not given of `source`, the text of a user config: the parts in a retired spelling. Of a text that
/// is no config at all it gets nothing, which is not said here.
pub fn retired_spellings(source: &str) -> Vec<ConfigDiagnostic> {
    let config = parse_jsonc(source.as_bytes()).ok().and_then(|config| match config {
        Value::Object(config) => Some(config),
        _ => None,
    });
    config.map(|config| strip_legacy(config, source.as_bytes()).1).unwrap_or_default()
}

/// Removes retired spellings of `config` and reports where they were in `source`, its text.
fn strip_legacy(mut config: Map<String, Value>, source: &[u8]) -> (Map<String, Value>, Vec<ConfigDiagnostic>) {
    let lines = strip_jsonc(source).map(|stripped| key_lines(&stripped, &["mcp"])).unwrap_or_default();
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

/// Merges the runtime overlay under the user document (`mergePackageEngineDocument`):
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

/// What the application puts to the user's own configuration.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConfigLayers {
    /// Counts where the user's own says nothing. A command of theirs takes the place of the one of its name.
    pub below: Map<String, Value>,
    /// Counts whatever the user's own says: what they decided on the pages of the application.
    pub above: Map<String, Value>,
}

impl ConfigLayers {
    fn around(&self, user: &Map<String, Value>) -> Map<String, Value> {
        let mut below = self.below.clone();
        if let (Some(Value::Object(commands)), Some(own)) = (below.get_mut("commands"), record(user.get("commands"))) {
            commands.retain(|name, _| own.get(name).is_none_or(Value::is_null));
        }
        merge_runtime_overlay(&self.above, &merge_runtime_overlay(user, &below))
    }
}

/// The document for `user`, with the `layers` around it when there are any.
fn encode(user: Map<String, Value>, layers: Option<&ConfigLayers>) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let document = match layers {
        None => user,
        Some(layers) => {
            // The engine fills in what these name before it reads the comments as such.
            let kept = serde_json::to_string(&user).ok()?;
            let kept = kept.replace(FILE_TOKEN, "\\u007bfile:").replace("{env:", "\\u007benv:");
            bytes.extend(format!("{USERS_PART}{kept}\n").into_bytes());
            layers.around(&user)
        }
    };
    serde_json::to_writer_pretty(&mut bytes, &document).ok()?;
    bytes.push(b'\n');
    Some(bytes)
}

/// The user's part of the last-good document, or why nobody can read that. Nothing of one that is no document is the
/// user's: the engine could not read it either.
fn users_part(store: &dyn EngineConfigStore) -> Result<Map<String, Value>, StorageFailure> {
    let bytes = match store.read_last_good()? {
        RawReadOutcome::Bytes(bytes) => bytes,
        // The user never had a configuration that could be read.
        RawReadOutcome::Missing => return Ok(Map::new()),
    };
    let first = std::str::from_utf8(&bytes).ok().and_then(|text| text.lines().next());
    let kept = first.and_then(|first| first.strip_prefix(USERS_PART));
    match kept.map_or_else(|| parse_jsonc(&bytes).ok(), |kept| serde_json::from_str(kept).ok()) {
        Some(Value::Object(user)) => Ok(user),
        _ => Ok(Map::new()),
    }
}

/// Projects the user capability config into the last-good input of the engine, with the `layers` around it.
pub fn project_user_engine_config(store: &dyn EngineConfigStore, layers: Option<&ConfigLayers>) -> ProjectionReport {
    store.with_projection_lock(&mut || project_locked(store, layers))
}

/// The read-to-commit section of one projection; runs under the projection lock.
fn project_locked(store: &dyn EngineConfigStore, layers: Option<&ConfigLayers>) -> ProjectionReport {
    project_read(store, users_own(store, store.read_user_config()), layers)
}

/// What the user wrote, with what of it is out of use, or why the last that was good stays.
type UsersOwn = (Result<Map<String, Value>, KeepCause>, Vec<ConfigDiagnostic>);

/// That of the config as it was `read`.
fn users_own(store: &dyn EngineConfigStore, read: Result<RawReadOutcome, StorageFailure>) -> UsersOwn {
    let source = match read {
        Ok(RawReadOutcome::Missing) => b"{}".to_vec(),
        Ok(RawReadOutcome::Bytes(bytes)) => bytes,
        Err(failure) => return (Err(KeepCause::UserConfigUnreadable(failure)), Vec::new()),
    };
    let parsed = match parse_jsonc(&source) {
        Ok(Value::Object(config)) => config,
        Ok(_) => return (Err(KeepCause::UserError(UserConfigError::NotAnObject)), Vec::new()),
        Err(error) => return (Err(KeepCause::UserError(error.into())), Vec::new()),
    };
    let (mut user, diagnostics) = strip_legacy(parsed, &source);
    list_permission_rules(&mut user, &source);
    if let Some(base) = store.user_config_dir() {
        user.values_mut().for_each(|value| rebase_value(value, base));
    }
    (Ok(user), diagnostics)
}

/// Makes the last-good document the one for what the user wrote, or renews the `layers` of the one that stays.
fn project_read(
    store: &dyn EngineConfigStore,
    (user, diagnostics): UsersOwn,
    layers: Option<&ConfigLayers>,
) -> ProjectionReport {
    let keep = |cause| {
        let kept = ProjectionOutcome::KeptLastGood { cause, last_good: last_good_state(store) };
        match layers.map(|layers| renew(store, layers)) {
            Some(failed @ ProjectionOutcome::WriteFailed(_)) => failed,
            _ => kept,
        }
    };
    let outcome = user.map_or_else(keep, |user| put(store, user, layers));
    ProjectionReport { outcome, diagnostics }
}

/// Puts `layers` around the user's part of the last-good document, in the place of those it has. What the user wrote is in
/// there and maybe nowhere else, so nothing is written over it unread.
fn renew(store: &dyn EngineConfigStore, layers: &ConfigLayers) -> ProjectionOutcome {
    match users_part(store) {
        Ok(user) => put(store, user, Some(layers)),
        Err(failure) => ProjectionOutcome::WriteFailed(MutationFailure::definite(failure)),
    }
}

/// Makes the last-good document the one for `user`.
fn put(store: &dyn EngineConfigStore, user: Map<String, Value>, layers: Option<&ConfigLayers>) -> ProjectionOutcome {
    let Some(bytes) = encode(user, layers) else {
        return ProjectionOutcome::WriteFailed(MutationFailure::definite(StorageFailure::Other));
    };
    if matches!(store.read_last_good(), Ok(RawReadOutcome::Bytes(current)) if current == bytes) {
        return ProjectionOutcome::Unchanged;
    }
    match store.write_last_good(&bytes) {
        Ok(()) => ProjectionOutcome::Written,
        Err(failure) => ProjectionOutcome::WriteFailed(failure),
    }
}

/// The engine config files of one data root.
#[derive(Clone)]
pub struct EngineConfigFiles {
    user_config: PathBuf,
    last_good: PathBuf,
    hardening: Arc<dyn WriteHardening>,
    /// How the user config was marked as it was projected last, whatever came of that. Shared by every clone, as
    /// [`Self::turn`] is.
    projected: Arc<Mutex<Option<FileMark>>>,
    /// Held from before the last-good input is read until it is written.
    turn: Arc<Mutex<()>>,
}

/// Why the engine config files could not be located.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EngineConfigPathError {
    #[error(transparent)]
    Layout(#[from] LayoutError),
}

impl EngineConfigFiles {
    /// Locates the files through the storage layout, the single authority on their paths. Nothing is
    /// read or created.
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Result<Self, EngineConfigPathError> {
        let user_config = writable_path(layout, LayoutKey::Config)?.to_path_buf();
        Ok(Self {
            user_config,
            last_good: layout.path(LayoutKey::EngineConfig).to_path_buf(),
            hardening,
            projected: Arc::default(),
            turn: Arc::default(),
        })
    }

    /// The last-good input of the engine.
    pub fn last_good_path(&self) -> &Path {
        &self.last_good
    }

    /// Whether the user config was written since it was projected last. Looks at the file without reading it, and
    /// waits for no projection: one that is being made has what is there now.
    pub fn is_written_since(&self) -> bool {
        *lock(&self.projected) != Some(FileMark::of(&self.user_config))
    }

    /// [Projects](project_user_engine_config) what the user wrote where the connectors that are on in it are `settled`,
    /// each with all that is written of it: everybody goes by them. `None` where they wrote others since that was looked at:
    /// nothing of it is projected, and it is [written since](Self::is_written_since) until that is settled as well.
    pub fn project_settled(
        &self,
        settled: &BTreeMap<String, Sha256Digest>,
        layers: &ConfigLayers,
    ) -> Option<ProjectionReport> {
        let _turn = lock(&self.turn);
        // Before it is read: what is written meanwhile is marked otherwise.
        let mark = FileMark::of(&self.user_config);
        let read = self.read_user_config();
        let on = read.as_ref().ok().cloned().and_then(connectors_on);
        let own = users_own(self, read);
        // What nobody can read has no names either: the last that was good stays.
        let is_settled = own.0.is_err() || on.as_ref() == Some(settled);
        *lock(&self.projected) = is_settled.then_some(mark);
        is_settled.then(|| project_read(self, own, Some(layers)))
    }

    /// Puts `layers` in the last-good input in the place of those that are there, around what is the user's in it. What
    /// they wrote since is not looked at, and stays [written since](Self::is_written_since): that is
    /// [projected](project_user_engine_config) once it is settled whose the names in it are.
    pub fn renew_layers(&self, layers: &ConfigLayers) -> ProjectionOutcome {
        let _turn = lock(&self.turn);
        renew(self, layers)
    }

    /// The same for an engine that starts before that is settled. What the user wrote does not count as written since then:
    /// no other engine would have more of it in its place, and all of them are handed it once it is.
    pub fn renew_for_start(&self, layers: &ConfigLayers) -> ProjectionOutcome {
        let _turn = lock(&self.turn);
        *lock(&self.projected) = Some(FileMark::of(&self.user_config));
        renew(self, layers)
    }
}

impl fmt::Debug for EngineConfigFiles {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EngineConfigFiles")
            .field("user_config", &self.user_config)
            .field("last_good", &self.last_good)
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

    fn read_last_good(&self) -> Result<RawReadOutcome, StorageFailure> {
        read_raw(&self.last_good)
    }

    fn write_last_good(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        // The user config may inline credentials, so the derived copy is owner-only.
        write_durable(&self.last_good, bytes, Confidentiality::OwnerOnly, self.hardening.as_ref())
    }

    fn with_projection_lock(&self, critical: &mut dyn FnMut() -> ProjectionReport) -> ProjectionReport {
        let _turn = lock(&self.turn);
        // Before it is read: what is written meanwhile is marked otherwise.
        *lock(&self.projected) = Some(FileMark::of(&self.user_config));
        critical()
    }
}

#[cfg(test)]
mod tests;
