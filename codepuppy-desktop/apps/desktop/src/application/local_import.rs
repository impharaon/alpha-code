//! Thin read-only filesystem adapter for local and foreign tool imports (ADR-023#import, U-37).
//!
//! All place discovery, parsing, secret separation, conflict settlement, batch retry, and MCP tool
//! rule derivation live in `codepuppy_extensions::{foreign, foreign_import}`. This module only
//! performs bounded read-only reads through `codepuppy-platform` and forwards MCP tool rules to
//! the existing tool policy channel.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use codepuppy_contracts::entities::{AccountId, CanonicalDirectory, ProjectId, ToolOrigin};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};
use codepuppy_engine::managed::write_tool_policy;
use codepuppy_engine::sidecar_wire::ToolPolicyWriteRequest;
use codepuppy_engine::{ToolRulesError, ToolRulesOf};
use codepuppy_extensions::conversion::ConvertedPlugin;
use codepuppy_extensions::conversion::local::{LocalFile, LocalFileRefusal, convert};
use codepuppy_extensions::foreign::{
    ExistingEntry, FileContent, ForeignIdentity, ForeignScope, McpToolRule, ScanReport, SourceToolFilter,
};
use codepuppy_extensions::foreign_import::{
    ForeignFailure, ForeignImportSession, ForeignScanSource, ScannedPlaces, scan_places,
};
use codepuppy_permissions::partitions::account_partition;
use codepuppy_permissions::tool_policy::{
    EVERYWHERE, ToolPolicyPartition, ToolPolicyRecord, ToolPolicySelector, ToolPolicyState,
};
use codepuppy_platform::directory_identity;
use codepuppy_platform::filesystem::{FolderFiles, list_tree_with_limits, read_folder, read_named_file};
use codepuppy_preview::PreviewReadError;
use codepuppy_storage::packages_db::PackagesDbError;
use codepuppy_storage::read_raw;
use codepuppy_workspace::TreeRowKind;

use super::extensions_host::CustomizationError;
use crate::composition::PlatformWriteHardening;
use crate::composition::engine::{EngineDemand, LazyEngine};

const SKILL: &str = "SKILL.md";
const DEFINITION_CAP: u64 = 4 * 1024 * 1024;
const SKILL_CAP: u64 = 32 * 1024 * 1024;
const SKILL_ENTRIES: usize = 1_000;

/// Converts what is at `path`: a Markdown file is an agent, one named `SKILL.md` a skill, any
/// other file an MCP configuration. A folder stands for the skill in it.
pub(super) fn read_import(path: &Path) -> Result<ConvertedPlugin, CustomizationError> {
    let folder = directory_identity(path).ok();
    let named = folder.map_or_else(|| path.to_path_buf(), |folder| folder.canonical.join(SKILL));
    let (real, content) = read_named_file(&named, DEFINITION_CAP).map_err(CustomizationError::ImportUnread)?;
    let is = |ending: &str| real.extension().is_some_and(|own| own.eq_ignore_ascii_case(ending));
    let file = if real.file_name().is_some_and(|name| name == SKILL) {
        let FolderFiles { files, programs } = read_folder(real.parent().unwrap_or(&real), SKILL_ENTRIES, SKILL_CAP)
            .map_err(CustomizationError::ImportUnread)?;
        LocalFile::Skill { files, programs }
    } else if is("md") {
        LocalFile::Agent(content)
    } else {
        let document = codepuppy_engine::jsonc::parse_jsonc(&content)
            .map_err(|_| CustomizationError::ImportUnfit(LocalFileRefusal::NoServers))?;
        LocalFile::Servers(document)
    };
    convert(&real.to_string_lossy(), file).map_err(CustomizationError::ImportUnfit)
}

/// Where foreign tool configurations and user environment variables are read from.
#[derive(Clone, Default)]
pub struct ForeignSourceEnv {
    kind: ForeignSourceEnvKind,
}

#[derive(Clone, Default)]
enum ForeignSourceEnvKind {
    #[default]
    System,
    Isolated {
        home: PathBuf,
        vars: BTreeMap<String, String>,
    },
}

impl fmt::Debug for ForeignSourceEnv {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            ForeignSourceEnvKind::System => f.write_str("ForeignSourceEnv::System"),
            ForeignSourceEnvKind::Isolated { home, vars } => {
                let keys: Vec<&str> = vars.keys().map(String::as_str).collect();
                f.debug_struct("ForeignSourceEnv::Isolated").field("home", home).field("var_keys", &keys).finish()
            }
        }
    }
}

impl ForeignSourceEnv {
    pub const fn system() -> Self {
        Self { kind: ForeignSourceEnvKind::System }
    }

    pub const fn isolated(home: PathBuf, vars: BTreeMap<String, String>) -> Self {
        Self { kind: ForeignSourceEnvKind::Isolated { home, vars } }
    }

    fn home(&self) -> Option<PathBuf> {
        match &self.kind {
            ForeignSourceEnvKind::System => {
                resolve_home(std::env::var_os("CFFIXED_USER_HOME"), || codepuppy_platform::user_home().ok())
            }
            ForeignSourceEnvKind::Isolated { home, .. } => Some(home.clone()),
        }
    }
}

impl ForeignScanSource for ForeignSourceEnv {
    fn read_file(&self, path: &Path, max_bytes: usize) -> Option<(PathBuf, FileContent)> {
        match read_named_file(path, max_bytes as u64) {
            Ok((real, bytes)) => Some((real, FileContent::Bytes(bytes))),
            Err(PreviewReadError::TooLarge) => {
                Some((path.to_path_buf(), FileContent::TooLarge { bytes: max_bytes.saturating_add(1) }))
            }
            Err(_) => None,
        }
    }

    fn read_dir(
        &self,
        root: &Path,
        extension: &str,
        max_depth: usize,
        max_bytes: usize,
    ) -> Vec<(PathBuf, String, FileContent)> {
        let Ok(identity) = directory_identity(root) else { return Vec::new() };
        let Ok(root_dir) = CanonicalDirectory::new(identity.canonical.to_string_lossy()) else { return Vec::new() };
        let mut expanded = BTreeSet::new();
        let mut limits = BTreeMap::from([(String::new(), usize::MAX)]);
        let rows = loop {
            let Ok(rows) = list_tree_with_limits(&root_dir, &expanded, &limits, usize::MAX) else { return Vec::new() };
            let mut more = false;
            for row in &rows {
                if row.kind == TreeRowKind::Folder
                    && (row.depth as usize) + 1 < max_depth
                    && expanded.insert(row.path.clone())
                {
                    limits.insert(row.path.clone(), usize::MAX);
                    more = true;
                }
            }
            if !more {
                break rows;
            }
        };
        rows.into_iter()
            .filter(|row| row.kind == TreeRowKind::File)
            .filter_map(|row| {
                let full = identity.canonical.join(&row.path);
                full.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case(extension))
                    .then_some(())?;
                let (real, content) = self.read_file(&full, max_bytes)?;
                Some((real, row.path, content))
            })
            .collect()
    }

    fn has_var(&self, name: &str) -> bool {
        match &self.kind {
            ForeignSourceEnvKind::System => {
                codepuppy_platform::login_shell::user_variable(name).is_some_and(|val| !val.is_empty())
            }
            ForeignSourceEnvKind::Isolated { vars, .. } => vars.get(name).is_some_and(|val| !val.is_empty()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ScannedForeign {
    pub(crate) project: Option<(ProjectId, CanonicalDirectory)>,
    pub(crate) existing: Vec<ExistingEntry>,
    pub(crate) report: ScanReport,
    pub(crate) missing_env: BTreeMap<ForeignIdentity, Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct WindowForeignImport {
    pub(crate) session: ForeignImportSession,
    pub(crate) project: Option<(ProjectId, CanonicalDirectory)>,
    pub(crate) missing_env: BTreeMap<ForeignIdentity, Vec<String>>,
}

impl WindowForeignImport {
    pub(super) fn apply_scan(&mut self, scanned: ScannedForeign, preserve_selection: bool) {
        (self.project, self.missing_env) = (scanned.project, scanned.missing_env);
        self.session.apply_scan(scanned.report, &scanned.existing, preserve_selection);
    }
}

pub(super) fn classify_foreign_error(error: &CustomizationError) -> ForeignFailure {
    match error {
        CustomizationError::Ledger(PackagesDbError::Storage(StorageFailure::KeyStoreUnavailable)) => {
            ForeignFailure::KeyStoreUnavailable
        }
        CustomizationError::Setting(_) => ForeignFailure::SecretTooLarge,
        CustomizationError::Ledger(PackagesDbError::ComponentConflict) => ForeignFailure::ComponentConflict,
        CustomizationError::Import(_) | CustomizationError::Refused(_) => ForeignFailure::InvalidDefinition,
        _ => ForeignFailure::WriteFailed,
    }
}

pub(super) fn scan_foreign(
    env: &ForeignSourceEnv,
    project: Option<(ProjectId, CanonicalDirectory)>,
    existing: Vec<ExistingEntry>,
) -> ScannedForeign {
    let home = env.home();
    let project_dir = project.as_ref().map(|(_, dir)| PathBuf::from(dir.as_str()));
    let open_project = project.as_ref().map(|(_, dir)| {
        directory_identity(Path::new(dir.as_str()))
            .map(|id| id.canonical.to_string_lossy().into_owned())
            .unwrap_or_else(|_| dir.as_str().to_owned())
    });
    let ScannedPlaces { report, missing_env } =
        scan_places(env, home.as_deref(), project_dir.as_deref(), open_project, existing.clone());
    ScannedForeign { project, existing, report, missing_env }
}

fn selector_of(rule: &McpToolRule) -> ToolPolicySelector {
    match rule.canonical_tool_id() {
        Some(canonical) => ToolPolicySelector::Tool { canonical },
        None => ToolPolicySelector::Service { source: ToolOrigin::Mcp, origin: rule.server.clone() },
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_foreign_tool_rules(
    engine: Option<&Arc<LazyEngine>>,
    tool_policy_dir: Option<&Path>,
    account: Option<&AccountId>,
    scope: ForeignScope,
    project_dir: Option<&CanonicalDirectory>,
    install_name: &str,
    filter: &SourceToolFilter,
    previous_filter: Option<&SourceToolFilter>,
    at: UtcTimestamp,
) {
    let (to_set, to_remove) = filter.diff_mcp_tool_rules(install_name, previous_filter);
    let new_records: Vec<ToolPolicyRecord> = to_set
        .iter()
        .filter_map(|r| {
            let state = if r.allow { ToolPolicyState::Ask } else { ToolPolicyState::Disabled };
            ToolPolicyRecord::new(selector_of(r), state, None).ok()
        })
        .collect();
    let removals: Vec<ToolPolicySelector> = to_remove.iter().map(selector_of).collect();
    if new_records.is_empty() && removals.is_empty() {
        return;
    }
    let of = if scope == ForeignScope::User { ToolRulesOf::Everywhere } else { ToolRulesOf::Folder };
    let dir = (scope == ForeignScope::Project).then_some(project_dir).flatten();
    let rpc_ok = engine
        .and_then(|eng| {
            eng.on_connection(EngineDemand::user("customization.foreign.tool_rules"), |conn| {
                for sel in &removals {
                    conn.remove_tool_rule(dir, of, sel)?;
                }
                for rec in &new_records {
                    conn.set_tool_rule(dir, of, rec)?;
                }
                Ok::<(), ToolRulesError>(())
            })
        })
        .is_some_and(|res| res.is_ok());
    if rpc_ok {
        return;
    }
    let Some(folder) = tool_policy_dir else { return };
    let Ok(partition) = ToolPolicyPartition::new(account_partition(account).key(), EVERYWHERE) else { return };
    let mut records: Vec<ToolPolicyRecord> = match read_raw(&folder.join(partition.file_name())) {
        Ok(RawReadOutcome::Missing) => Vec::new(),
        Ok(RawReadOutcome::Bytes(bytes)) => {
            let Ok(doc) = serde_json::from_slice::<serde_json::Value>(&bytes) else { return };
            let Some(arr) = doc.get("records").and_then(serde_json::Value::as_array) else { return };
            let Ok(parsed) = arr.iter().map(|v| serde_json::from_value(v.clone())).collect() else { return };
            parsed
        }
        Err(_) => return,
    };
    let drop_ids: BTreeSet<String> = removals
        .iter()
        .map(ToolPolicySelector::rule_id)
        .chain(new_records.iter().map(|r| r.selector().rule_id()))
        .collect();
    records.retain(|existing| !drop_ids.contains(&existing.selector().rule_id()));
    records.extend(new_records);
    let _ =
        write_tool_policy(folder, &ToolPolicyWriteRequest::Save { partition, records }, at, &PlatformWriteHardening);
}

fn resolve_home(cffixed: Option<std::ffi::OsString>, fallback: impl FnOnce() -> Option<PathBuf>) -> Option<PathBuf> {
    cffixed.map(PathBuf::from).filter(|path| path.is_absolute()).or_else(fallback)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::ffi::OsString;

    use super::*;

    #[test]
    fn resolve_home_prefers_absolute_cffixed_user_home_and_falls_back_otherwise() {
        let fallback = || Some(PathBuf::from("/tmp/fallback-home"));
        assert_eq!(
            resolve_home(Some(OsString::from("/tmp/fixed-home")), fallback),
            Some(PathBuf::from("/tmp/fixed-home"))
        );
        assert_eq!(
            resolve_home(Some(OsString::from("relative/path")), fallback),
            Some(PathBuf::from("/tmp/fallback-home"))
        );
        assert_eq!(resolve_home(None, fallback), Some(PathBuf::from("/tmp/fallback-home")));
    }

    #[test]
    fn isolated_env_debug_never_prints_variable_values() {
        let env = ForeignSourceEnv::isolated(
            PathBuf::from("/tmp/isolated-home"),
            BTreeMap::from([(String::from("API_KEY"), String::from("CANARY_ENV_SECRET_999"))]),
        );
        let dbg = format!("{env:?}");
        assert!(dbg.contains("API_KEY"));
        assert!(!dbg.contains("CANARY_ENV_SECRET_999"));
    }
}
