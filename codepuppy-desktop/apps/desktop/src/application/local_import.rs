//! Reads the file of another tool the user named, or walks the locations named by
//! [`codepuppy_extensions::foreign::places`] for Claude Code and Codex setups (ADR-023#import, U-37).
//!
//! Every source file is opened read-only and never modified. Which places exist, how each format is
//! parsed, how credentials are split, and how conflicts are named are decided solely by
//! `codepuppy_extensions::foreign`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::path::{Path, PathBuf};

use codepuppy_contracts::entities::{CanonicalDirectory, ProjectId};
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::storage::StorageFailure;
use codepuppy_extensions::conversion::ConvertedPlugin;
use codepuppy_extensions::conversion::local::{LocalFile, LocalFileRefusal, convert};
use codepuppy_extensions::foreign::{
    EntryOutcome, ExistingEntry, ExtractedSecret, FileContent, ForeignIdentity, ForeignScope, PlaceId, PlaceLayout,
    PlaceRoot, ScanInput, ScanReport, SourceFile, codex_referenced_agent_files, places, scan,
};
use codepuppy_platform::directory_identity;
use codepuppy_platform::filesystem::{FolderFiles, list_tree_with_limits, read_folder, read_named_file};
use codepuppy_preview::PreviewReadError;
use codepuppy_storage::packages_db::{DesiredState, PackagesDbError};
use codepuppy_workspace::TreeRowKind;
use feature_customization::ForeignPhase;

use super::extensions_host::CustomizationError;

const SKILL: &str = "SKILL.md";
/// The largest definition that is read, and the largest folder of a skill.
const DEFINITION_CAP: u64 = 4 * 1024 * 1024;
const SKILL_CAP: u64 = 32 * 1024 * 1024;
const SKILL_ENTRIES: usize = 1_000;
/// Upper bound on files read from a single foreign directory place.
const MAX_PLACE_FILES: usize = 1_000;

/// Converts what is at `path`: a Markdown file is an agent, one that is named `SKILL.md` a skill, any
/// other file an MCP configuration. A folder stands for the skill in it.
pub(super) fn read_import(path: &Path) -> Result<ConvertedPlugin, CustomizationError> {
    let folder = directory_identity(path).ok();
    let named = folder.map_or_else(|| path.to_path_buf(), |folder| folder.canonical.join(SKILL));
    let (real, content) = read_named_file(&named, DEFINITION_CAP).map_err(CustomizationError::ImportUnread)?;
    let is = |ending: &str| real.extension().is_some_and(|own| own.eq_ignore_ascii_case(ending));
    let file = if real.file_name().is_some_and(|name| name == SKILL) {
        let folder = real.parent().unwrap_or(&real);
        let FolderFiles { files, programs } =
            read_folder(folder, SKILL_ENTRIES, SKILL_CAP).map_err(CustomizationError::ImportUnread)?;
        LocalFile::Skill { files, programs }
    } else if is("md") {
        LocalFile::Agent(content)
    } else {
        let document =
            parse_jsonc(&content).map_err(|_| CustomizationError::ImportUnfit(LocalFileRefusal::NoServers))?;
        LocalFile::Servers(document)
    };
    convert(&real.to_string_lossy(), file).map_err(CustomizationError::ImportUnfit)
}

fn parse_jsonc(content: &[u8]) -> Result<serde_json::Value, ()> {
    codepuppy_engine::jsonc::parse_jsonc(content).map_err(|_| ())
}

/// Where foreign tool configurations and user environment variables are read from.
///
/// Production uses the system home (`CFFIXED_USER_HOME` beside `HOME`) and the user's login-shell
/// environment; isolated tests pass their own temporary home and variable table so tests never read
/// the owner's `~/.claude*` or `~/.codex` or mutate process-wide environment variables.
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
                // Never print environment variable values; they may contain tokens.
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

    pub(super) fn home(&self) -> Option<PathBuf> {
        match &self.kind {
            ForeignSourceEnvKind::System => {
                resolve_home(std::env::var_os("CFFIXED_USER_HOME"), || codepuppy_platform::user_home().ok())
            }
            ForeignSourceEnvKind::Isolated { home, .. } => Some(home.clone()),
        }
    }

    pub(super) fn has_var(&self, name: &str) -> bool {
        match &self.kind {
            ForeignSourceEnvKind::System => {
                codepuppy_platform::login_shell::user_variable(name).is_some_and(|val| !val.is_empty())
            }
            ForeignSourceEnvKind::Isolated { vars, .. } => vars.get(name).is_some_and(|val| !val.is_empty()),
        }
    }
}

/// Snapshot of one foreign setup scan, bound to the project that was open when it ran.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ScannedForeign {
    pub(crate) project: Option<(ProjectId, CanonicalDirectory)>,
    pub(crate) report: ScanReport,
    /// Unset `${NAME}` variables per entry identity, computed from `ImportableItem::missing_env_vars`.
    pub(crate) missing_env: BTreeMap<ForeignIdentity, Vec<String>>,
}

/// Why importing one chosen foreign entry did not succeed. Never carries a secret.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForeignFailure {
    KeyStoreUnavailable,
    SecretTooLarge,
    ComponentConflict,
    ProjectClosed,
    WriteFailed,
    InvalidDefinition,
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

/// Window-local state of the discovered Claude Code / Codex import list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ForeignImportSession {
    pub(crate) phase: ForeignPhase,
    pub(crate) scanned: Option<ScannedForeign>,
    pub(crate) selected: BTreeSet<ForeignIdentity>,
    pub(crate) failures: BTreeMap<ForeignIdentity, ForeignFailure>,
}

/// One chosen foreign entry queued for sequential transactional import.
pub(super) struct ForeignBatchItem {
    pub(super) identity: ForeignIdentity,
    pub(super) scope: ForeignScope,
    pub(super) plugin: Result<ConvertedPlugin, ForeignFailure>,
    pub(super) secrets: Vec<ExtractedSecret>,
    pub(super) desired_state: DesiredState,
    pub(super) content_fingerprint: Sha256Digest,
}

pub(super) struct ForeignBatch {
    pub(super) project: Option<(ProjectId, CanonicalDirectory)>,
    pub(super) items: VecDeque<ForeignBatchItem>,
}

impl ForeignImportSession {
    pub(super) fn begin_scan(&mut self) -> bool {
        if self.phase == ForeignPhase::Importing {
            return false;
        }
        self.phase = ForeignPhase::Loading;
        self.failures.clear();
        true
    }

    pub(super) fn apply_scan(&mut self, scanned: ScannedForeign, preserve_selection: bool) {
        let had_entries = self.scanned.as_ref().is_some_and(|s| !s.report.entries.is_empty());
        self.selected = if preserve_selection && had_entries {
            scanned.report.reconcile_selection(&self.selected)
        } else {
            scanned.report.default_selection()
        };
        let still_present: BTreeSet<&ForeignIdentity> = scanned.report.entries.iter().map(|e| &e.identity).collect();
        self.failures.retain(|id, _| still_present.contains(id));
        for id in self.failures.keys() {
            if scanned.report.entries.iter().any(|e| &e.identity == id && e.can_import()) {
                self.selected.insert(id.clone());
            }
        }
        self.scanned = Some(scanned);
        self.phase = ForeignPhase::Ready;
    }

    pub(super) fn toggle(&mut self, index: usize) {
        if self.phase == ForeignPhase::Importing {
            return;
        }
        let Some(entry) = self.scanned.as_ref().and_then(|s| s.report.entries.get(index)) else { return };
        if !entry.can_import() {
            return;
        }
        if !self.selected.remove(&entry.identity) {
            self.selected.insert(entry.identity.clone());
        }
    }

    pub(super) fn take_batch(&mut self) -> Option<ForeignBatch> {
        if self.phase == ForeignPhase::Importing {
            return None;
        }
        let scanned = self.scanned.as_ref()?;
        let mut items = VecDeque::new();
        for entry in &scanned.report.entries {
            if !entry.can_import() || !self.selected.contains(&entry.identity) {
                continue;
            }
            let EntryOutcome::Importable(item) = &entry.outcome else { continue };
            let plugin = match entry.plugin_for_install() {
                Ok(Some(plugin)) => Ok(plugin),
                _ => Err(ForeignFailure::InvalidDefinition),
            };
            items.push_back(ForeignBatchItem {
                identity: entry.identity.clone(),
                scope: entry.scope,
                plugin,
                secrets: item.secrets.clone(),
                desired_state: if entry.desired_enabled() { DesiredState::Enabled } else { DesiredState::Disabled },
                content_fingerprint: item.content_fingerprint,
            });
        }
        if items.is_empty() {
            return None;
        }
        self.failures.clear();
        self.phase = ForeignPhase::Importing;
        Some(ForeignBatch { project: scanned.project.clone(), items })
    }
}

/// Walks every place named by [`codepuppy_extensions::foreign::places`], reads its files read-only,
/// and lets [`codepuppy_extensions::foreign::scan`] decide every entry, refusal, conflict, and name.
pub(super) fn scan_foreign(
    env: &ForeignSourceEnv,
    project: Option<(ProjectId, CanonicalDirectory)>,
    existing: Vec<ExistingEntry>,
) -> ScannedForeign {
    let home = env.home();
    let project_dir = project.as_ref().map(|(_, dir)| PathBuf::from(dir.as_str()));
    let mut files = Vec::new();
    let mut seen_paths = BTreeSet::new();
    let mut codex_refs: Vec<(PlaceId, PathBuf, PathBuf, usize, String)> = Vec::new();

    for spec in places(project_dir.is_some()) {
        let Some(root) = (match spec.root {
            PlaceRoot::Home => home.as_deref(),
            PlaceRoot::Project => project_dir.as_deref(),
        }) else {
            continue;
        };
        let target = root.join(spec.relative_path);
        match spec.layout {
            PlaceLayout::SingleFile => {
                let Some((real, content)) = read_file_bounded(&target, spec.max_bytes) else { continue };
                seen_paths.insert(real);
                if matches!(spec.id, PlaceId::CodexUserConfig | PlaceId::CodexProjectConfig)
                    && let FileContent::Bytes(bytes) = &content
                {
                    let agent_place = if spec.id == PlaceId::CodexUserConfig {
                        PlaceId::CodexUserAgents
                    } else {
                        PlaceId::CodexProjectAgents
                    };
                    let config_dir = target.parent().unwrap_or(root).to_path_buf();
                    let agent_limit = agent_place.spec().max_bytes;
                    for referenced in codex_referenced_agent_files(bytes) {
                        codex_refs.push((agent_place, config_dir.clone(), root.to_path_buf(), agent_limit, referenced));
                    }
                }
                files.push(SourceFile {
                    place: spec.id,
                    relative_path: String::new(),
                    path: target.to_string_lossy().into_owned(),
                    content,
                });
            }
            PlaceLayout::Directory { extension, max_depth } => {
                collect_directory(&target, spec.id, extension, max_depth, spec.max_bytes, &mut files, &mut seen_paths);
            }
        }
    }

    // Read any Codex `config_file` targets not already covered by walking `.codex/agents`.
    for (agent_place, config_dir, base_root, limit, raw_ref) in codex_refs {
        let Some((resolved, real, content)) = read_codex_ref(&raw_ref, &config_dir, &base_root, home.as_deref(), limit)
        else {
            continue;
        };
        if !seen_paths.insert(real) {
            continue;
        }
        files.push(SourceFile {
            place: agent_place,
            relative_path: raw_ref,
            path: resolved.to_string_lossy().into_owned(),
            content,
        });
    }

    let open_project = project.as_ref().map(|(_, dir)| {
        directory_identity(Path::new(dir.as_str()))
            .map(|id| id.canonical.to_string_lossy().into_owned())
            .unwrap_or_else(|_| dir.as_str().to_owned())
    });
    let report = scan(&ScanInput { open_project, files, existing });
    let mut missing_env = BTreeMap::new();
    for entry in &report.entries {
        if let EntryOutcome::Importable(item) = &entry.outcome {
            let unset = item.missing_env_vars(|name| env.has_var(name));
            if !unset.is_empty() {
                missing_env.insert(entry.identity.clone(), unset);
            }
        }
    }
    ScannedForeign { project, report, missing_env }
}

/// Resolves and reads a Codex `[agents.<role>] config_file` reference relative to `.codex/` (or `home` for `~/`).
fn read_codex_ref(
    raw: &str,
    config_dir: &Path,
    base_root: &Path,
    home: Option<&Path>,
    limit: usize,
) -> Option<(PathBuf, PathBuf, FileContent)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        let path = home?.join(rest);
        let (real, content) = read_file_bounded(&path, limit)?;
        return Some((path, real, content));
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        let (real, content) = read_file_bounded(path, limit)?;
        return Some((path.to_path_buf(), real, content));
    }
    let in_codex = config_dir.join(path);
    if let Some((real, content)) = read_file_bounded(&in_codex, limit) {
        return Some((in_codex, real, content));
    }
    let in_root = base_root.join(path);
    let (real, content) = read_file_bounded(&in_root, limit)?;
    Some((in_root, real, content))
}

/// Opens `path` read-only through `codepuppy-platform` and reads up to `max_bytes`. Never modifies
/// the file or its timestamps.
fn read_file_bounded(path: &Path, max_bytes: usize) -> Option<(PathBuf, FileContent)> {
    match read_named_file(path, max_bytes as u64) {
        Ok((real, bytes)) => Some((real, FileContent::Bytes(bytes))),
        Err(PreviewReadError::TooLarge) => {
            Some((path.to_path_buf(), FileContent::TooLarge { bytes: max_bytes.saturating_add(1) }))
        }
        Err(_) => None,
    }
}

/// Walks `root` read-only through `codepuppy-platform` up to `max_depth` levels, collecting files
/// matching `extension`.
fn collect_directory(
    root: &Path,
    place: PlaceId,
    extension: &str,
    max_depth: usize,
    max_bytes: usize,
    out: &mut Vec<SourceFile>,
    seen: &mut BTreeSet<PathBuf>,
) {
    let Ok(identity) = directory_identity(root) else { return };
    let Ok(root_dir) = CanonicalDirectory::new(identity.canonical.to_string_lossy()) else { return };
    let mut expanded = BTreeSet::new();
    let mut limits = BTreeMap::from([(String::new(), MAX_PLACE_FILES)]);
    let rows = loop {
        let Ok(rows) = list_tree_with_limits(&root_dir, &expanded, &limits, MAX_PLACE_FILES) else { return };
        let mut more = false;
        for row in &rows {
            if row.kind == TreeRowKind::Folder
                && (row.depth as usize) + 1 < max_depth
                && expanded.insert(row.path.clone())
            {
                limits.insert(row.path.clone(), MAX_PLACE_FILES);
                more = true;
            }
        }
        if !more {
            break rows;
        }
    };
    let mut collected = 0usize;
    for row in rows {
        if collected >= MAX_PLACE_FILES {
            break;
        }
        if row.kind != TreeRowKind::File {
            continue;
        }
        let full = identity.canonical.join(&row.path);
        if !full.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case(extension)) {
            continue;
        }
        if let Some((real, content)) = read_file_bounded(&full, max_bytes) {
            seen.insert(real);
            collected += 1;
            out.push(SourceFile { place, relative_path: row.path, path: full.to_string_lossy().into_owned(), content });
        }
    }
}

/// Picks `CFFIXED_USER_HOME` when it is an absolute path, otherwise falls back to `user_home()`.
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
