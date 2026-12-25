//! Reading and translating existing Claude Code and Codex setups (MCP servers, agents,
//! commands / prompts) into CodePuppy's own package format (ADR-023#import, ADR-024#inheritance).
//!
//! Pure domain module: the host walks the places declared in [`PLACES`], reads bytes within each
//! place's byte limit, and hands them to [`scan`]. Every discovered item is returned with its kind,
//! name, source file, scope (`User` or `Project`), stable [`ForeignIdentity`], and either a
//! validated [`ConvertedPlugin`] plus opaque [`ExtractedSecret`]s or a typed [`UnimportableReason`].
//! Same-name clashes (across sources, between user and project, or with existing CodePuppy items)
//! are reported in [`ForeignEntry::conflicts`] rather than silently resolved or dropped.

mod markdown;
mod mcp;
mod secrets;
mod toml;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::PackageId;
use codepuppy_contracts::primitives::{Sha256Digest, Sha256Hasher};
use serde_json::{Value, json};

use crate::admission::canonical_json;
use crate::conversion::{ConversionRefusal, ConvertedPlugin};

pub use self::secrets::{EnvReference, ExtractedSecret, SecretValue};

/// Largest `~/.claude.json` file read into memory (16 MiB, since Claude Code keeps project state beside `mcpServers`).
pub const MAX_CLAUDE_CONFIG_BYTES: usize = 16 * 1024 * 1024;
/// Largest configuration or definition file for `.mcp.json`, `config.toml`, agents, commands, and prompts (4 MiB).
pub const MAX_DEFINITION_BYTES: usize = 4 * 1024 * 1024;
/// Built-in slash command names shipped by CodePuppy (`OWN_COMMANDS` in `definition.rs`).
const OWN_COMMANDS: [&str; 3] = ["init", "review", "customize-opencode"];

/// Which external tool a setup comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ForeignTool {
    ClaudeCode,
    Codex,
}

impl ForeignTool {
    const fn id_tag(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
        }
    }
}

/// Whether an entry belongs to the user's global setup or the currently open project.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ForeignScope {
    User,
    Project,
}

impl ForeignScope {
    const fn id_tag(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Project => "project",
        }
    }
}

/// Which root folder the host resolves a place against.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PlaceRoot {
    Home,
    Project,
}

/// Whether a place is a single file or a directory tree of definitions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PlaceLayout {
    SingleFile,
    Directory { extension: &'static str, max_depth: usize },
}

/// What kind of item a foreign setup entry represents.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ForeignKind {
    McpServer,
    Agent,
    Command,
}

impl ForeignKind {
    const fn id_tag(self) -> &'static str {
        match self {
            Self::McpServer => "mcp",
            Self::Agent => "agent",
            Self::Command => "command",
        }
    }
}

/// Stable identifier for every row of [`PLACES`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PlaceId {
    /// `~/.claude.json` (`mcpServers` for user, plus `projects[<open-project>].mcpServers` for project).
    ClaudeUserConfig,
    /// `<project>/.mcp.json` (`mcpServers`).
    ClaudeProjectMcp,
    /// `~/.claude/agents` (`**/*.md`).
    ClaudeUserAgents,
    /// `<project>/.claude/agents` (`**/*.md`).
    ClaudeProjectAgents,
    /// `~/.claude/commands` (`**/*.md`).
    ClaudeUserCommands,
    /// `<project>/.claude/commands` (`**/*.md`).
    ClaudeProjectCommands,
    /// `~/.codex/config.toml` (`[mcp_servers.*]` and `[agents.*]`).
    CodexUserConfig,
    /// `<project>/.codex/config.toml` (`[mcp_servers.*]` and `[agents.*]`).
    CodexProjectConfig,
    /// `~/.codex/prompts` (`**/*.md`).
    CodexUserPrompts,
    /// `<project>/.codex/prompts` (`**/*.md`).
    CodexProjectPrompts,
    /// `~/.codex/agents` (`*.toml`).
    CodexUserAgents,
    /// `<project>/.codex/agents` (`*.toml`).
    CodexProjectAgents,
}

impl PlaceId {
    const fn id_tag(self) -> &'static str {
        match self {
            Self::ClaudeUserConfig => "claude-user-config",
            Self::ClaudeProjectMcp => "claude-project-mcp",
            Self::ClaudeUserAgents => "claude-user-agents",
            Self::ClaudeProjectAgents => "claude-project-agents",
            Self::ClaudeUserCommands => "claude-user-commands",
            Self::ClaudeProjectCommands => "claude-project-commands",
            Self::CodexUserConfig => "codex-user-config",
            Self::CodexProjectConfig => "codex-project-config",
            Self::CodexUserPrompts => "codex-user-prompts",
            Self::CodexProjectPrompts => "codex-project-prompts",
            Self::CodexUserAgents => "codex-user-agents",
            Self::CodexProjectAgents => "codex-project-agents",
        }
    }

    pub const fn spec(self) -> &'static PlaceSpec {
        let mut i = 0;
        while i < PLACES.len() {
            if PLACES[i].id as usize == self as usize {
                return &PLACES[i];
            }
            i += 1;
        }
        &PLACES[0]
    }
}

/// One row of the scan table: where the host looks, what layout it expects, and its size limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaceSpec {
    pub id: PlaceId,
    pub tool: ForeignTool,
    /// Default scope of entries at this place. Note that [`PlaceId::ClaudeUserConfig`] also
    /// produces [`ForeignScope::Project`] entries from `projects[<open-project>].mcpServers`.
    pub scope: ForeignScope,
    pub root: PlaceRoot,
    /// Path relative to `root`, using forward slashes.
    pub relative_path: &'static str,
    pub layout: PlaceLayout,
    pub max_bytes: usize,
    pub kinds: &'static [ForeignKind],
}

/// Authoritative table of foreign setup places checked for Claude Code and Codex.
pub const PLACES: &[PlaceSpec] = &[
    PlaceSpec {
        id: PlaceId::ClaudeUserConfig,
        tool: ForeignTool::ClaudeCode,
        scope: ForeignScope::User,
        root: PlaceRoot::Home,
        relative_path: ".claude.json",
        layout: PlaceLayout::SingleFile,
        max_bytes: MAX_CLAUDE_CONFIG_BYTES,
        kinds: &[ForeignKind::McpServer],
    },
    PlaceSpec {
        id: PlaceId::ClaudeProjectMcp,
        tool: ForeignTool::ClaudeCode,
        scope: ForeignScope::Project,
        root: PlaceRoot::Project,
        relative_path: ".mcp.json",
        layout: PlaceLayout::SingleFile,
        max_bytes: MAX_DEFINITION_BYTES,
        kinds: &[ForeignKind::McpServer],
    },
    PlaceSpec {
        id: PlaceId::ClaudeUserAgents,
        tool: ForeignTool::ClaudeCode,
        scope: ForeignScope::User,
        root: PlaceRoot::Home,
        relative_path: ".claude/agents",
        layout: PlaceLayout::Directory { extension: "md", max_depth: 4 },
        max_bytes: MAX_DEFINITION_BYTES,
        kinds: &[ForeignKind::Agent],
    },
    PlaceSpec {
        id: PlaceId::ClaudeProjectAgents,
        tool: ForeignTool::ClaudeCode,
        scope: ForeignScope::Project,
        root: PlaceRoot::Project,
        relative_path: ".claude/agents",
        layout: PlaceLayout::Directory { extension: "md", max_depth: 4 },
        max_bytes: MAX_DEFINITION_BYTES,
        kinds: &[ForeignKind::Agent],
    },
    PlaceSpec {
        id: PlaceId::ClaudeUserCommands,
        tool: ForeignTool::ClaudeCode,
        scope: ForeignScope::User,
        root: PlaceRoot::Home,
        relative_path: ".claude/commands",
        layout: PlaceLayout::Directory { extension: "md", max_depth: 4 },
        max_bytes: MAX_DEFINITION_BYTES,
        kinds: &[ForeignKind::Command],
    },
    PlaceSpec {
        id: PlaceId::ClaudeProjectCommands,
        tool: ForeignTool::ClaudeCode,
        scope: ForeignScope::Project,
        root: PlaceRoot::Project,
        relative_path: ".claude/commands",
        layout: PlaceLayout::Directory { extension: "md", max_depth: 4 },
        max_bytes: MAX_DEFINITION_BYTES,
        kinds: &[ForeignKind::Command],
    },
    PlaceSpec {
        id: PlaceId::CodexUserConfig,
        tool: ForeignTool::Codex,
        scope: ForeignScope::User,
        root: PlaceRoot::Home,
        relative_path: ".codex/config.toml",
        layout: PlaceLayout::SingleFile,
        max_bytes: MAX_DEFINITION_BYTES,
        kinds: &[ForeignKind::McpServer, ForeignKind::Agent],
    },
    PlaceSpec {
        id: PlaceId::CodexProjectConfig,
        tool: ForeignTool::Codex,
        scope: ForeignScope::Project,
        root: PlaceRoot::Project,
        relative_path: ".codex/config.toml",
        layout: PlaceLayout::SingleFile,
        max_bytes: MAX_DEFINITION_BYTES,
        kinds: &[ForeignKind::McpServer, ForeignKind::Agent],
    },
    PlaceSpec {
        id: PlaceId::CodexUserPrompts,
        tool: ForeignTool::Codex,
        scope: ForeignScope::User,
        root: PlaceRoot::Home,
        relative_path: ".codex/prompts",
        layout: PlaceLayout::Directory { extension: "md", max_depth: 4 },
        max_bytes: MAX_DEFINITION_BYTES,
        kinds: &[ForeignKind::Command],
    },
    PlaceSpec {
        id: PlaceId::CodexProjectPrompts,
        tool: ForeignTool::Codex,
        scope: ForeignScope::Project,
        root: PlaceRoot::Project,
        relative_path: ".codex/prompts",
        layout: PlaceLayout::Directory { extension: "md", max_depth: 4 },
        max_bytes: MAX_DEFINITION_BYTES,
        kinds: &[ForeignKind::Command],
    },
    PlaceSpec {
        id: PlaceId::CodexUserAgents,
        tool: ForeignTool::Codex,
        scope: ForeignScope::User,
        root: PlaceRoot::Home,
        relative_path: ".codex/agents",
        layout: PlaceLayout::Directory { extension: "toml", max_depth: 2 },
        max_bytes: MAX_DEFINITION_BYTES,
        kinds: &[ForeignKind::Agent],
    },
    PlaceSpec {
        id: PlaceId::CodexProjectAgents,
        tool: ForeignTool::Codex,
        scope: ForeignScope::Project,
        root: PlaceRoot::Project,
        relative_path: ".codex/agents",
        layout: PlaceLayout::Directory { extension: "toml", max_depth: 2 },
        max_bytes: MAX_DEFINITION_BYTES,
        kinds: &[ForeignKind::Agent],
    },
];

/// Places the host should inspect for the user and, when `has_open_project` is true, the open project.
pub fn places(has_open_project: bool) -> Vec<PlaceSpec> {
    PLACES.iter().copied().filter(|spec| has_open_project || spec.root == PlaceRoot::Home).collect()
}

/// Pure helper: returns `config_file` paths declared under `[agents.<name>]` in a Codex
/// `config.toml`, so a host can optionally read referenced TOML files outside `.codex/agents/`.
pub fn codex_referenced_agent_files(toml_bytes: &[u8]) -> Vec<String> {
    let Ok(text) = std::str::from_utf8(toml_bytes) else {
        return Vec::new();
    };
    let Ok(root) = toml::parse(text) else {
        return Vec::new();
    };
    let Some(agents) = root.get("agents").and_then(toml::TomlValue::as_table) else {
        return Vec::new();
    };
    let mut files = BTreeSet::new();
    for value in agents.values() {
        if let Some(table) = value.as_table()
            && let Some(path) = table.get("config_file").and_then(toml::TomlValue::as_str)
            && !path.trim().is_empty()
        {
            files.insert(path.to_owned());
        }
    }
    files.into_iter().collect()
}

/// Stable identity of one discovered item, derived from its origin and name (never its content).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ForeignIdentity {
    package_id: String,
    digest: Sha256Digest,
}

impl ForeignIdentity {
    fn of(
        tool: ForeignTool,
        scope: ForeignScope,
        place: PlaceId,
        locator: &str,
        kind: ForeignKind,
        name: &str,
    ) -> Self {
        let key = json!({
            "tool": tool.id_tag(),
            "scope": scope.id_tag(),
            "place": place.id_tag(),
            "locator": normalize_path_key(locator),
            "kind": kind.id_tag(),
            "name": name,
        });
        let digest = Sha256Digest::hash_bytes(canonical_json(&key).as_bytes());
        let hex = digest.to_hex();
        let short = hex.get(..32).unwrap_or(&hex);
        Self { package_id: format!("local:{short}"), digest }
    }

    /// Deterministic `local:<32 hex>` package id matching `ConvertedPlugin.definition["id"]`.
    pub fn package_id_str(&self) -> &str {
        &self.package_id
    }

    /// Typed [`PackageId`] for ledger lookups and admission.
    pub fn package_id(&self) -> Option<PackageId> {
        PackageId::new(self.package_id.clone()).ok()
    }

    pub const fn digest(&self) -> Sha256Digest {
        self.digest
    }
}

/// Bytes supplied by the host for a single file, or a notice that the file exceeded the cap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileContent {
    Bytes(Vec<u8>),
    TooLarge { bytes: usize },
}

/// One file read by the host for a row of [`PLACES`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceFile {
    pub place: PlaceId,
    /// Path relative to the place folder (empty for `SingleFile` places; e.g. `"review.md"` or
    /// `"git/ship.md"` for directory places).
    pub relative_path: String,
    /// Full path on disk as shown to the user and recorded in `source.locator`.
    pub path: String,
    pub content: FileContent,
}

/// An item already installed in CodePuppy (or previously imported), used by [`scan`] to report
/// same-name clashes and unchanged vs changed re-imports without making decisions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExistingEntry {
    pub kind: ForeignKind,
    pub name: String,
    pub scope: ForeignScope,
    /// Installed package id when known; matches [`ForeignIdentity::package_id`] for re-imports.
    pub package_id: Option<PackageId>,
    /// Recorded [`ImportableItem::content_fingerprint`] (or `PackageDefinition::digest`) from a prior import.
    pub fingerprint: Option<Sha256Digest>,
}

/// Pure input to [`scan`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanInput {
    /// Path of the currently open project, used to match `projects[<path>].mcpServers` in `~/.claude.json`.
    pub open_project: Option<String>,
    /// Files read by the host from [`PLACES`].
    pub files: Vec<SourceFile>,
    /// Items already present in CodePuppy.
    pub existing: Vec<ExistingEntry>,
}

/// A field present in the source that CodePuppy does not translate (reported, never blocks import).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct UnmappedField {
    pub field: String,
    pub kind: UnmappedFieldKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum UnmappedFieldKind {
    UnsupportedCapability,
    UnsupportedSetting,
    UnknownField,
}

/// What a discovered item becomes when it can be taken over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportableItem {
    /// Standard `PluginPackageV2` bundle, already verified by [`ConvertedPlugin::accept`].
    pub plugin: ConvertedPlugin,
    /// Credentials parted out of the source immediately; never present in `plugin`.
    pub secrets: Vec<ExtractedSecret>,
    /// Environment variables kept as live references.
    pub env_references: Vec<EnvReference>,
    /// Source fields that were noticed and not translated.
    pub unmapped_fields: Vec<UnmappedField>,
    /// Deterministic SHA-256 over the canonical definition and extracted secret digests.
    pub content_fingerprint: Sha256Digest,
}

/// Typed reason why a discovered file or entry cannot be taken over (never a free-form string).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnimportableReason {
    FileTooLarge { bytes: usize, limit: usize },
    InvalidUtf8,
    InvalidJson,
    InvalidToml,
    InvalidFrontmatter,
    InvalidPath,
    EmptyDefinition,
    MissingInstructions,
    MissingReferencedFile { path: String },
    Disabled,
    UnsupportedTransport { transport: String },
    MissingEndpoint,
    AmbiguousEndpoint,
    InvalidField { field: &'static str },
    RejectedPackage(ConversionRefusal),
}

/// Either what the item becomes here, or why it cannot be taken over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EntryOutcome {
    Importable(Box<ImportableItem>),
    Unimportable(UnimportableReason),
}

/// How an entry compares with a previous import from the exact same [`ForeignIdentity`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExistingMatch {
    New,
    Unchanged,
    Changed { previous: Sha256Digest },
    SameIdentity,
}

/// A same-name clash with another entry in this scan or with an item already in CodePuppy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NameConflict {
    OtherSource {
        tool: ForeignTool,
        place: PlaceId,
        source_file: String,
        identity: ForeignIdentity,
    },
    UserAndProject {
        tool: ForeignTool,
        scope: ForeignScope,
        place: PlaceId,
        source_file: String,
        identity: ForeignIdentity,
    },
    AlreadyInstalled {
        scope: ForeignScope,
        package_id: Option<PackageId>,
    },
    BuiltinCommand,
}

/// One discovered entry in the unified import list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignEntry {
    pub identity: ForeignIdentity,
    pub tool: ForeignTool,
    pub place: PlaceId,
    pub kind: ForeignKind,
    pub name: String,
    pub source_file: String,
    pub scope: ForeignScope,
    pub outcome: EntryOutcome,
    pub existing: ExistingMatch,
    pub conflicts: Vec<NameConflict>,
}

/// Complete pure result of [`scan`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanReport {
    pub entries: Vec<ForeignEntry>,
}

/// Reads and translates every provided foreign setup file into a unified list of entries.
///
/// Pure: performs no filesystem, environment, or clock access. A broken, oversized, or unsupported
/// file or server produces a typed [`UnimportableReason`] entry and never drops or blocks anything else.
pub fn scan(input: &ScanInput) -> ScanReport {
    let mut files: Vec<&SourceFile> = input.files.iter().collect();
    files.sort_by(|a, b| {
        (a.place, a.relative_path.as_str(), a.path.as_str()).cmp(&(b.place, b.relative_path.as_str(), b.path.as_str()))
    });

    // Index Codex standalone agent files by scope so `[agents.<name>].config_file` can resolve them.
    let mut codex_agent_files: BTreeMap<(ForeignScope, String), usize> = BTreeMap::new();
    let mut codex_agent_by_path: BTreeMap<(ForeignScope, String), usize> = BTreeMap::new();
    for (idx, file) in files.iter().enumerate() {
        let scope = match file.place {
            PlaceId::CodexUserAgents => ForeignScope::User,
            PlaceId::CodexProjectAgents => ForeignScope::Project,
            _ => continue,
        };
        codex_agent_files.insert((scope, normalize_rel_path(&file.relative_path)), idx);
        codex_agent_by_path.insert((scope, normalize_path_key(&file.path)), idx);
    }

    let mut consumed_codex_agents: BTreeSet<usize> = BTreeSet::new();
    let mut entries: Vec<ForeignEntry> = Vec::new();

    // First pass: config files (so `[agents.<name>].config_file` can bind its target TOML file).
    for file in &files {
        match file.place {
            PlaceId::ClaudeUserConfig => scan_claude_user_config(file, input.open_project.as_deref(), &mut entries),
            PlaceId::ClaudeProjectMcp => scan_claude_project_mcp(file, &mut entries),
            PlaceId::CodexUserConfig | PlaceId::CodexProjectConfig => scan_codex_config(
                file,
                &files,
                &codex_agent_files,
                &codex_agent_by_path,
                &mut consumed_codex_agents,
                &mut entries,
            ),
            _ => {}
        }
    }

    // Second pass: directory-based agents, commands, and prompts.
    for (idx, file) in files.iter().enumerate() {
        if consumed_codex_agents.contains(&idx) {
            continue;
        }
        match file.place {
            PlaceId::ClaudeUserAgents | PlaceId::ClaudeProjectAgents => {
                scan_markdown_file(file, ForeignKind::Agent, &mut entries);
            }
            PlaceId::ClaudeUserCommands
            | PlaceId::ClaudeProjectCommands
            | PlaceId::CodexUserPrompts
            | PlaceId::CodexProjectPrompts => {
                scan_markdown_file(file, ForeignKind::Command, &mut entries);
            }
            PlaceId::CodexUserAgents | PlaceId::CodexProjectAgents => {
                scan_codex_agent_file(file, None, None, &mut entries);
            }
            PlaceId::ClaudeUserConfig
            | PlaceId::ClaudeProjectMcp
            | PlaceId::CodexUserConfig
            | PlaceId::CodexProjectConfig => {}
        }
    }

    reconcile_existing_and_conflicts(&mut entries, &input.existing);
    ScanReport { entries }
}

fn check_size(file: &SourceFile) -> Result<&[u8], UnimportableReason> {
    let limit = file.place.spec().max_bytes;
    match &file.content {
        FileContent::TooLarge { bytes } => Err(UnimportableReason::FileTooLarge { bytes: *bytes, limit }),
        FileContent::Bytes(bytes) if bytes.len() > limit => {
            Err(UnimportableReason::FileTooLarge { bytes: bytes.len(), limit })
        }
        FileContent::Bytes(bytes) => Ok(bytes.as_slice()),
    }
}

fn push_unimportable(
    entries: &mut Vec<ForeignEntry>,
    place: PlaceId,
    scope: ForeignScope,
    kind: ForeignKind,
    name: String,
    source_file: &str,
    reason: UnimportableReason,
) {
    let tool = place.spec().tool;
    let identity = ForeignIdentity::of(tool, scope, place, source_file, kind, &name);
    entries.push(ForeignEntry {
        identity,
        tool,
        place,
        kind,
        name,
        source_file: source_file.to_owned(),
        scope,
        outcome: EntryOutcome::Unimportable(reason),
        existing: ExistingMatch::New,
        conflicts: Vec::new(),
    });
}

fn scan_claude_user_config(file: &SourceFile, open_project: Option<&str>, entries: &mut Vec<ForeignEntry>) {
    let bytes = match check_size(file) {
        Ok(bytes) => bytes,
        Err(reason) => {
            push_unimportable(
                entries,
                file.place,
                ForeignScope::User,
                ForeignKind::McpServer,
                String::from(".claude.json"),
                &file.path,
                reason,
            );
            return;
        }
    };
    let Ok(text) = std::str::from_utf8(bytes) else {
        push_unimportable(
            entries,
            file.place,
            ForeignScope::User,
            ForeignKind::McpServer,
            String::from(".claude.json"),
            &file.path,
            UnimportableReason::InvalidUtf8,
        );
        return;
    };
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) else {
        push_unimportable(
            entries,
            file.place,
            ForeignScope::User,
            ForeignKind::McpServer,
            String::from(".claude.json"),
            &file.path,
            UnimportableReason::InvalidJson,
        );
        return;
    };

    // 1. User-scoped top-level `mcpServers`.
    if let Some(servers) = root.get("mcpServers") {
        scan_claude_servers_value(file, ForeignScope::User, "user:mcp", servers, entries);
    }

    // 2. Project-scoped `projects[<open_project>].mcpServers` (Claude Code local scope).
    let Some(open_project) = open_project.filter(|p| !p.trim().is_empty()) else {
        return;
    };
    let Some(projects_val) = root.get("projects") else {
        return;
    };
    let Some(projects) = projects_val.as_object() else {
        push_unimportable(
            entries,
            file.place,
            ForeignScope::Project,
            ForeignKind::McpServer,
            String::from(".claude.json#projects"),
            &file.path,
            UnimportableReason::InvalidField { field: "projects" },
        );
        return;
    };
    let target = normalize_path_key(open_project);
    let mut matching_keys: Vec<&String> = projects.keys().filter(|key| normalize_path_key(key) == target).collect();
    matching_keys.sort();
    for project_key in matching_keys {
        let Some(project_obj) = projects.get(project_key).and_then(Value::as_object) else {
            push_unimportable(
                entries,
                file.place,
                ForeignScope::Project,
                ForeignKind::McpServer,
                String::from(".claude.json#projects"),
                &file.path,
                UnimportableReason::InvalidField { field: "projects" },
            );
            continue;
        };
        if let Some(servers) = project_obj.get("mcpServers") {
            scan_claude_servers_value(file, ForeignScope::Project, "project-local:mcp", servers, entries);
        }
    }
}

fn scan_claude_project_mcp(file: &SourceFile, entries: &mut Vec<ForeignEntry>) {
    let bytes = match check_size(file) {
        Ok(bytes) => bytes,
        Err(reason) => {
            push_unimportable(
                entries,
                file.place,
                ForeignScope::Project,
                ForeignKind::McpServer,
                String::from(".mcp.json"),
                &file.path,
                reason,
            );
            return;
        }
    };
    let Ok(text) = std::str::from_utf8(bytes) else {
        push_unimportable(
            entries,
            file.place,
            ForeignScope::Project,
            ForeignKind::McpServer,
            String::from(".mcp.json"),
            &file.path,
            UnimportableReason::InvalidUtf8,
        );
        return;
    };
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) else {
        push_unimportable(
            entries,
            file.place,
            ForeignScope::Project,
            ForeignKind::McpServer,
            String::from(".mcp.json"),
            &file.path,
            UnimportableReason::InvalidJson,
        );
        return;
    };

    if let Some(servers) = root.get("mcpServers") {
        scan_claude_servers_value(file, ForeignScope::Project, "project:mcp", servers, entries);
    } else if !root.is_empty() {
        // Also support bare-map `.mcp.json` files (excluding `$schema`).
        let mut bare = root.clone();
        bare.remove("$schema");
        if !bare.is_empty() && bare.values().all(Value::is_object) {
            scan_claude_servers_value(file, ForeignScope::Project, "project:mcp", &Value::Object(bare), entries);
        }
    }
}

fn scan_claude_servers_value(
    file: &SourceFile,
    scope: ForeignScope,
    key_prefix: &str,
    servers: &Value,
    entries: &mut Vec<ForeignEntry>,
) {
    let Some(map) = servers.as_object() else {
        push_unimportable(
            entries,
            file.place,
            scope,
            ForeignKind::McpServer,
            file.place.spec().relative_path.to_owned(),
            &file.path,
            UnimportableReason::InvalidField { field: "mcpServers" },
        );
        return;
    };
    let mut names: Vec<&String> = map.keys().collect();
    names.sort();
    for name in names {
        let Some(server) = map.get(name) else { continue };
        let identity =
            ForeignIdentity::of(ForeignTool::ClaudeCode, scope, file.place, &file.path, ForeignKind::McpServer, name);
        let entry_key = format!("{key_prefix}:{name}");
        let outcome = match mcp::convert_claude_server(&identity, &file.path, &entry_key, name, server) {
            Ok(item) => EntryOutcome::Importable(Box::new(item)),
            Err(reason) => EntryOutcome::Unimportable(reason),
        };
        entries.push(ForeignEntry {
            identity,
            tool: ForeignTool::ClaudeCode,
            place: file.place,
            kind: ForeignKind::McpServer,
            name: name.clone(),
            source_file: file.path.clone(),
            scope,
            outcome,
            existing: ExistingMatch::New,
            conflicts: Vec::new(),
        });
    }
}

fn scan_codex_config(
    file: &SourceFile,
    all_files: &[&SourceFile],
    agent_by_rel: &BTreeMap<(ForeignScope, String), usize>,
    agent_by_path: &BTreeMap<(ForeignScope, String), usize>,
    consumed_agents: &mut BTreeSet<usize>,
    entries: &mut Vec<ForeignEntry>,
) {
    let scope = file.place.spec().scope;
    let bytes = match check_size(file) {
        Ok(bytes) => bytes,
        Err(reason) => {
            push_unimportable(
                entries,
                file.place,
                scope,
                ForeignKind::McpServer,
                String::from(".codex/config.toml"),
                &file.path,
                reason,
            );
            return;
        }
    };
    let Ok(text) = std::str::from_utf8(bytes) else {
        push_unimportable(
            entries,
            file.place,
            scope,
            ForeignKind::McpServer,
            String::from(".codex/config.toml"),
            &file.path,
            UnimportableReason::InvalidUtf8,
        );
        return;
    };
    let Ok(root) = toml::parse(text) else {
        push_unimportable(
            entries,
            file.place,
            scope,
            ForeignKind::McpServer,
            String::from(".codex/config.toml"),
            &file.path,
            UnimportableReason::InvalidToml,
        );
        return;
    };

    // 1. `[mcp_servers.<name>]`
    if let Some(mcp_val) = root.get("mcp_servers") {
        if let Some(servers) = mcp_val.as_table() {
            for (name, server) in servers {
                let identity = ForeignIdentity::of(
                    ForeignTool::Codex,
                    scope,
                    file.place,
                    &file.path,
                    ForeignKind::McpServer,
                    name,
                );
                let entry_key = format!("{}:mcp:{name}", scope.id_tag());
                let outcome = match mcp::convert_codex_server(&identity, &file.path, &entry_key, name, server) {
                    Ok(item) => EntryOutcome::Importable(Box::new(item)),
                    Err(reason) => EntryOutcome::Unimportable(reason),
                };
                entries.push(ForeignEntry {
                    identity,
                    tool: ForeignTool::Codex,
                    place: file.place,
                    kind: ForeignKind::McpServer,
                    name: name.clone(),
                    source_file: file.path.clone(),
                    scope,
                    outcome,
                    existing: ExistingMatch::New,
                    conflicts: Vec::new(),
                });
            }
        } else {
            push_unimportable(
                entries,
                file.place,
                scope,
                ForeignKind::McpServer,
                String::from(".codex/config.toml#mcp_servers"),
                &file.path,
                UnimportableReason::InvalidField { field: "mcp_servers" },
            );
        }
    }

    // 2. `[agents.<name>]` (only subtables are role definitions; scalar keys under `[agents]`
    //    such as `max_threads` or `max_concurrent_threads_per_session` are global concurrency settings).
    if let Some(agents_val) = root.get("agents") {
        if let Some(agents) = agents_val.as_table() {
            for (role_name, role_val) in agents {
                let Some(role_table) = role_val.as_table() else {
                    continue;
                };
                let description = role_table.get("description").and_then(toml::TomlValue::as_str);
                if let Some(config_file_val) = role_table.get("config_file") {
                    let Some(config_file) = config_file_val.as_str().filter(|p| !p.trim().is_empty()) else {
                        push_unimportable(
                            entries,
                            file.place,
                            scope,
                            ForeignKind::Agent,
                            role_name.clone(),
                            &file.path,
                            UnimportableReason::InvalidField { field: "config_file" },
                        );
                        continue;
                    };
                    if let Some(target_idx) = resolve_codex_agent_ref(scope, config_file, agent_by_rel, agent_by_path)
                        && let Some(target_file) = all_files.get(target_idx)
                    {
                        consumed_agents.insert(target_idx);
                        scan_codex_agent_file(target_file, Some(role_name), description, entries);
                    } else {
                        push_unimportable(
                            entries,
                            file.place,
                            scope,
                            ForeignKind::Agent,
                            role_name.clone(),
                            &file.path,
                            UnimportableReason::MissingReferencedFile { path: config_file.to_owned() },
                        );
                    }
                } else {
                    let identity = ForeignIdentity::of(
                        ForeignTool::Codex,
                        scope,
                        file.place,
                        &file.path,
                        ForeignKind::Agent,
                        role_name,
                    );
                    let entry_key = format!("{}:agent:{role_name}", scope.id_tag());
                    let (name, outcome) = match markdown::convert_codex_agent_table(
                        &identity, &file.path, &entry_key, role_name, None, role_table,
                    ) {
                        Ok((resolved_name, item)) => (resolved_name, EntryOutcome::Importable(Box::new(item))),
                        Err(reason) => (role_name.clone(), EntryOutcome::Unimportable(reason)),
                    };
                    entries.push(ForeignEntry {
                        identity,
                        tool: ForeignTool::Codex,
                        place: file.place,
                        kind: ForeignKind::Agent,
                        name,
                        source_file: file.path.clone(),
                        scope,
                        outcome,
                        existing: ExistingMatch::New,
                        conflicts: Vec::new(),
                    });
                }
            }
        } else {
            push_unimportable(
                entries,
                file.place,
                scope,
                ForeignKind::Agent,
                String::from(".codex/config.toml#agents"),
                &file.path,
                UnimportableReason::InvalidField { field: "agents" },
            );
        }
    }
}

fn resolve_codex_agent_ref(
    scope: ForeignScope,
    config_file: &str,
    by_rel: &BTreeMap<(ForeignScope, String), usize>,
    by_path: &BTreeMap<(ForeignScope, String), usize>,
) -> Option<usize> {
    let norm_full = normalize_path_key(config_file);
    if let Some(&idx) = by_path.get(&(scope, norm_full.clone())) {
        return Some(idx);
    }
    let rel = normalize_rel_path(config_file);
    let stripped = rel
        .strip_prefix("~/.codex/agents/")
        .or_else(|| rel.strip_prefix(".codex/agents/"))
        .or_else(|| rel.strip_prefix("agents/"))
        .unwrap_or(&rel);
    by_rel.get(&(scope, stripped.to_owned())).copied()
}

fn scan_codex_agent_file(
    file: &SourceFile,
    role_override: Option<&str>,
    fallback_description: Option<&str>,
    entries: &mut Vec<ForeignEntry>,
) {
    let spec = file.place.spec();
    let stem = markdown_or_toml_stem(&file.relative_path, &file.path, ".toml");
    let fallback_name = role_override.unwrap_or(&stem);

    let bytes = match check_size(file) {
        Ok(bytes) => bytes,
        Err(reason) => {
            push_unimportable(
                entries,
                file.place,
                spec.scope,
                ForeignKind::Agent,
                fallback_name.to_owned(),
                &file.path,
                reason,
            );
            return;
        }
    };
    let Ok(text) = std::str::from_utf8(bytes) else {
        push_unimportable(
            entries,
            file.place,
            spec.scope,
            ForeignKind::Agent,
            fallback_name.to_owned(),
            &file.path,
            UnimportableReason::InvalidUtf8,
        );
        return;
    };
    let Ok(table) = toml::parse(text) else {
        push_unimportable(
            entries,
            file.place,
            spec.scope,
            ForeignKind::Agent,
            fallback_name.to_owned(),
            &file.path,
            UnimportableReason::InvalidToml,
        );
        return;
    };

    // Derive identity from file path and fallback/declared name consistently across reads.
    let declared_name = table
        .get("name")
        .or_else(|| table.get("agent").and_then(toml::TomlValue::as_table).and_then(|t| t.get("name")))
        .and_then(toml::TomlValue::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(fallback_name);
    let identity =
        ForeignIdentity::of(spec.tool, spec.scope, file.place, &file.path, ForeignKind::Agent, declared_name);
    let entry_key = format!("{}:agent:{declared_name}", spec.scope.id_tag());

    let (name, outcome) = match markdown::convert_codex_agent_table(
        &identity,
        &file.path,
        &entry_key,
        fallback_name,
        fallback_description,
        &table,
    ) {
        Ok((name, item)) => (name, EntryOutcome::Importable(Box::new(item))),
        Err(reason) => (declared_name.to_owned(), EntryOutcome::Unimportable(reason)),
    };
    entries.push(ForeignEntry {
        identity,
        tool: spec.tool,
        place: file.place,
        kind: ForeignKind::Agent,
        name,
        source_file: file.path.clone(),
        scope: spec.scope,
        outcome,
        existing: ExistingMatch::New,
        conflicts: Vec::new(),
    });
}

fn scan_markdown_file(file: &SourceFile, kind: ForeignKind, entries: &mut Vec<ForeignEntry>) {
    let spec = file.place.spec();
    let rel = normalize_rel_path(&file.relative_path);
    let fallback_name = markdown_or_toml_stem(&rel, &file.path, ".md");

    let bytes = match check_size(file) {
        Ok(bytes) => bytes,
        Err(reason) => {
            push_unimportable(entries, file.place, spec.scope, kind, fallback_name, &file.path, reason);
            return;
        }
    };

    // Peek frontmatter `name` for Claude agents so identity is stable before package construction.
    let identity_name = if kind == ForeignKind::Agent {
        std::str::from_utf8(bytes)
            .ok()
            .and_then(|text| crate::conversion::frontmatter::frontmatter(text.trim_start_matches('\u{feff}')))
            .and_then(|fm| fm.get("name").and_then(Value::as_str).map(str::to_owned))
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| fallback_name.clone())
    } else {
        fallback_name.clone()
    };

    let identity = ForeignIdentity::of(spec.tool, spec.scope, file.place, &file.path, kind, &identity_name);
    let entry_key = format!("{}:{}:{identity_name}", spec.scope.id_tag(), kind.id_tag());

    let (name, outcome) = match markdown::convert_markdown_item(markdown::MarkdownItemInput {
        tool: spec.tool,
        kind,
        identity: &identity,
        source_file: &file.path,
        relative_path: &rel,
        entry_key: &entry_key,
        fallback_name: &fallback_name,
        bytes,
    }) {
        Ok((name, item)) => (name, EntryOutcome::Importable(Box::new(item))),
        Err(reason) => (identity_name, EntryOutcome::Unimportable(reason)),
    };

    entries.push(ForeignEntry {
        identity,
        tool: spec.tool,
        place: file.place,
        kind,
        name,
        source_file: file.path.clone(),
        scope: spec.scope,
        outcome,
        existing: ExistingMatch::New,
        conflicts: Vec::new(),
    });
}

fn reconcile_existing_and_conflicts(entries: &mut [ForeignEntry], existing: &[ExistingEntry]) {
    // Snapshot peer metadata so we can compare every pair without borrow conflicts.
    let peers: Vec<(ForeignKind, String, ForeignTool, ForeignScope, PlaceId, String, ForeignIdentity)> = entries
        .iter()
        .map(|e| (e.kind, e.name.clone(), e.tool, e.scope, e.place, e.source_file.clone(), e.identity.clone()))
        .collect();

    for (idx, entry) in entries.iter_mut().enumerate() {
        let current_fp = match &entry.outcome {
            EntryOutcome::Importable(item) => Some(item.content_fingerprint),
            EntryOutcome::Unimportable(_) => None,
        };
        let current_def_digest = match &entry.outcome {
            EntryOutcome::Importable(item) => {
                Some(Sha256Digest::hash_bytes(canonical_json(&item.plugin.definition).as_bytes()))
            }
            EntryOutcome::Unimportable(_) => None,
        };

        // 1. Existing items in CodePuppy: distinguish same-identity re-import from unrelated name clash.
        for known in existing {
            if known.package_id.as_ref().map(PackageId::as_str) == Some(entry.identity.package_id_str()) {
                entry.existing = match (known.fingerprint, current_fp, current_def_digest) {
                    (Some(prev), Some(fp), _) if prev == fp => ExistingMatch::Unchanged,
                    (Some(prev), _, Some(def)) if prev == def => ExistingMatch::Unchanged,
                    (Some(prev), Some(_), _) => ExistingMatch::Changed { previous: prev },
                    _ => ExistingMatch::SameIdentity,
                };
            } else if known.kind == entry.kind && known.name == entry.name {
                entry
                    .conflicts
                    .push(NameConflict::AlreadyInstalled { scope: known.scope, package_id: known.package_id.clone() });
            }
        }

        // 2. Built-in CodePuppy slash command names.
        if entry.kind == ForeignKind::Command && OWN_COMMANDS.contains(&entry.name.as_str()) {
            entry.conflicts.push(NameConflict::BuiltinCommand);
        }

        // 3. Same `(kind, name)` appearing more than once in this scan (two sources or user+project).
        for (other_idx, (kind, name, tool, scope, place, source_file, identity)) in peers.iter().enumerate() {
            if other_idx == idx || *kind != entry.kind || *name != entry.name {
                continue;
            }
            if *scope != entry.scope {
                entry.conflicts.push(NameConflict::UserAndProject {
                    tool: *tool,
                    scope: *scope,
                    place: *place,
                    source_file: source_file.clone(),
                    identity: identity.clone(),
                });
            } else {
                entry.conflicts.push(NameConflict::OtherSource {
                    tool: *tool,
                    place: *place,
                    source_file: source_file.clone(),
                    identity: identity.clone(),
                });
            }
        }
    }
}

pub(crate) fn compute_content_fingerprint(canonical_definition: &str, secrets: &[ExtractedSecret]) -> Sha256Digest {
    let mut hasher = Sha256Hasher::new();
    hasher.update(b"codepuppy.foreign.content.v1\0");
    hasher.update(canonical_definition.as_bytes());
    hasher.update(b"\0secrets\0");
    let mut ordered: Vec<&ExtractedSecret> = secrets.iter().collect();
    ordered.sort_by(|a, b| a.need_id.cmp(&b.need_id));
    for secret in ordered {
        hasher.update(secret.need_id.as_bytes());
        hasher.update(b"\0");
        hasher.update(secret.value.digest().as_bytes());
        hasher.update(b"\0");
    }
    hasher.finalize()
}

pub(crate) fn package_name(name: &str) -> String {
    let plain = |c: char| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '-' };
    let name: String = name.chars().flat_map(|c| std::iter::repeat_n(plain(c), c.len_utf16())).collect();
    let name: String = name.trim_start_matches(|c: char| !c.is_ascii_alphanumeric()).chars().take(64).collect();
    if name.is_empty() { String::from("plugin") } else { name }
}

fn normalize_path_key(path: &str) -> String {
    let replaced = path.replace('\\', "/");
    if replaced == "/" {
        return replaced;
    }
    replaced.trim_end_matches('/').to_owned()
}

fn normalize_rel_path(rel: &str) -> String {
    let replaced = rel.replace('\\', "/");
    replaced.strip_prefix("./").unwrap_or(&replaced).to_owned()
}

fn markdown_or_toml_stem(rel: &str, full_path: &str, ext: &str) -> String {
    let source = if rel.is_empty() { full_path.rsplit(['/', '\\']).next().unwrap_or_default() } else { rel };
    let lower = source.to_ascii_lowercase();
    if lower.ends_with(ext) {
        source.get(..source.len().saturating_sub(ext.len())).unwrap_or(source).to_owned()
    } else {
        source.to_owned()
    }
}
