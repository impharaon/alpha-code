//! Finding and naming existing Claude Code and Codex setups (MCP servers, agents, commands /
//! prompts, and in [`folders`] skills and installed plugins) for CodePuppy's unified import list (ADR-023#import, ADR-024#inheritance).
//!
//! Pure domain module: the host walks [`PLACES`], reads bytes within each place's byte limit, and
//! hands them to [`scan`]. This module only locates places, slices containers (including per-project
//! `~/.claude.json` and Codex TOML tables), assigns stable [`ForeignIdentity`] values, classifies
//! typed [`UnimportableReason`] refusals, and reports same-name conflicts. Every conversion into
//! `ConvertedPlugin` and every credential split goes solely through
//! [`crate::conversion::local::convert_with_secrets`].

pub mod folders;
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::PackageId;
use codepuppy_contracts::primitives::Sha256Digest;
use serde_json::{Map, Number, Value, json};

use crate::admission::{LedgerEntryKind, canonical_json};
use crate::assistant::RunsItself;
use crate::conversion::frontmatter::frontmatter;
use crate::conversion::local::{
    CommandSyntax, ConvertedLocal, LocalFile, ServerRefusal, convert_server_with_secrets, convert_with_secrets,
    package_name,
};
pub use crate::conversion::local::{ExtractedSecret, SecretValue};
use crate::conversion::{ConversionRefusal, ConvertedPlugin};
use crate::decoder::Provider;
pub use crate::foreign_import::{
    FOREIGN_FINGERPRINT_OPTION, FOREIGN_TOOL_FILTER_OPTION, content_fingerprint_of, secret_digest,
};
use crate::package_validator::check_kernel_path;
use crate::sources::SourceRefusal;

/// Largest `~/.claude.json` file read into memory (16 MiB).
pub const MAX_CLAUDE_CONFIG_BYTES: usize = 16 * 1024 * 1024;
/// Largest `.mcp.json`, `config.toml`, agent, command, or prompt file read into memory (4 MiB).
pub const MAX_DEFINITION_BYTES: usize = 4 * 1024 * 1024;

/// Tool allow/deny restriction declared on a foreign MCP server (for example Codex `enabled_tools`
/// / `disabled_tools`), translated into CodePuppy's existing tool policy rules on import.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourceToolFilter {
    /// When `Some`, only these tool names are allowed on the server (every other tool is disabled).
    pub enabled_tools: Option<Vec<String>>,
    /// Tool names explicitly disabled on the server (overrides `enabled_tools` when both list a tool).
    pub disabled_tools: Vec<String>,
}

/// One domain-level MCP tool rule derived from [`SourceToolFilter`] for a concrete installed server name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpToolRule {
    pub server: String,
    /// `None` targets the whole MCP service; `Some(name)` targets a single tool on that service.
    pub tool: Option<String>,
    /// `false` disables the target; `true` keeps it available under the standard `ask` rule.
    pub allow: bool,
}

impl McpToolRule {
    /// Canonical tool identity (`mcp:<escaped-server>:<escaped-tool>`) when this rule targets a single tool.
    pub fn canonical_tool_id(&self) -> Option<String> {
        let tool = self.tool.as_deref()?;
        Some(format!("mcp:{}:{}", escape_canonical_segment(&self.server), escape_canonical_segment(tool)))
    }
}

fn escape_canonical_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for ch in segment.chars() {
        match ch {
            '%' => out.push_str("%25"),
            ':' => out.push_str("%3A"),
            '*' => out.push_str("%2A"),
            '?' => out.push_str("%3F"),
            '\\' => out.push_str("%5C"),
            '/' => out.push_str("%2F"),
            other => out.push(other),
        }
    }
    out
}

impl SourceToolFilter {
    pub fn is_empty(&self) -> bool {
        self.enabled_tools.is_none() && self.disabled_tools.is_empty()
    }

    /// Canonical JSON representation when non-empty, for content fingerprinting and ledger storage.
    pub fn canonical_json_opt(&self) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        let mut obj = Map::new();
        if let Some(enabled) = &self.enabled_tools {
            obj.insert(String::from("enabled_tools"), json!(enabled));
        }
        if !self.disabled_tools.is_empty() {
            obj.insert(String::from("disabled_tools"), json!(&self.disabled_tools));
        }
        Some(canonical_json(&Value::Object(obj)))
    }

    /// Parses back a stored canonical JSON filter from `package_options`, rejecting any malformed
    /// or unexpected structure rather than silently dropping restrictions.
    pub fn from_json_str(raw: &str) -> Option<Self> {
        if raw.is_empty() || raw == "null" {
            return None;
        }
        Self::parse_strict_non_empty(raw).ok()
    }

    /// Strictly decodes `_codepuppy_foreign_tool_filter` from a runtime package's `options` map.
    /// Absent, `null`, or `""` means no package filter (`Ok(None)`); any malformed JSON or invalid
    /// tool list returns `Err(UnreadableToolFilter)` so the caller fails closed.
    pub fn decode_option(option: Option<&Value>) -> Result<Option<Self>, UnreadableToolFilter> {
        match option {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(raw)) if raw.is_empty() => Ok(None),
            Some(Value::String(raw)) => Self::parse_strict_non_empty(raw).map(Some),
            Some(_) => Err(UnreadableToolFilter),
        }
    }

    fn parse_strict_non_empty(raw: &str) -> Result<Self, UnreadableToolFilter> {
        let value: Value = serde_json::from_str(raw).map_err(|_| UnreadableToolFilter)?;
        let obj = value.as_object().ok_or(UnreadableToolFilter)?;
        for key in obj.keys() {
            if key != "enabled_tools" && key != "disabled_tools" {
                return Err(UnreadableToolFilter);
            }
        }
        let parse_arr = |val: &Value| -> Result<Vec<String>, UnreadableToolFilter> {
            let arr = val.as_array().ok_or(UnreadableToolFilter)?;
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let s = item
                    .as_str()
                    .filter(|s| !s.trim().is_empty() && !s.chars().any(char::is_control))
                    .ok_or(UnreadableToolFilter)?;
                out.push(s.to_owned());
            }
            Ok(out)
        };
        let enabled_tools = obj.get("enabled_tools").map(parse_arr).transpose()?;
        let disabled_tools = obj.get("disabled_tools").map(parse_arr).transpose()?.unwrap_or_default();
        let filter = Self { enabled_tools, disabled_tools };
        if filter.is_empty() { Err(UnreadableToolFilter) } else { Ok(filter) }
    }

    /// Translates this filter into the ordered MCP tool rules for `server_name`.
    pub fn mcp_tool_rules(&self, server_name: &str) -> Vec<McpToolRule> {
        let mut rules = Vec::new();
        let disabled: BTreeSet<&str> = self.disabled_tools.iter().map(String::as_str).collect();
        if let Some(enabled) = &self.enabled_tools {
            rules.push(McpToolRule { server: server_name.to_owned(), tool: None, allow: false });
            let mut seen = BTreeSet::new();
            for tool in enabled {
                if !disabled.contains(tool.as_str()) && seen.insert(tool.as_str()) {
                    rules.push(McpToolRule { server: server_name.to_owned(), tool: Some(tool.clone()), allow: true });
                }
            }
        } else {
            let mut seen = BTreeSet::new();
            for tool in &self.disabled_tools {
                if seen.insert(tool.as_str()) {
                    rules.push(McpToolRule { server: server_name.to_owned(), tool: Some(tool.clone()), allow: false });
                }
            }
        }
        rules
    }
}

/// Stored `_codepuppy_foreign_tool_filter` option could not be strictly decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnreadableToolFilter;

/// Three-state reading of a stored `_codepuppy_foreign_tool_filter` package option.
/// A damaged value is never collapsed into [`StoredToolFilter::Absent`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoredToolFilter {
    /// Option absent, `null`, or explicitly cleared (`""`).
    Absent,
    /// Strictly decoded non-empty [`SourceToolFilter`].
    Valid(SourceToolFilter),
    /// Present option that cannot be decoded strictly (corrupt JSON, wrong JSON type like `{}`,
    /// empty filter object `"{}"`, unknown key, or invalid tool name).
    Damaged,
}

/// Classifies a package's stored `_codepuppy_foreign_tool_filter` option into [`StoredToolFilter::Absent`],
/// [`StoredToolFilter::Valid`], or [`StoredToolFilter::Damaged`].
pub fn inspect_stored_tool_filter(options: &BTreeMap<String, Value>) -> StoredToolFilter {
    match SourceToolFilter::decode_option(options.get(FOREIGN_TOOL_FILTER_OPTION)) {
        Ok(None) => StoredToolFilter::Absent,
        Ok(Some(filter)) => StoredToolFilter::Valid(filter),
        Err(_) => StoredToolFilter::Damaged,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct EnvReference {
    pub name: String,
    pub has_default: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ForeignTool {
    ClaudeCode,
    Codex,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ForeignScope {
    User,
    Project,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PlaceRoot {
    Home,
    Project,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PlaceLayout {
    SingleFile,
    Directory {
        extension: &'static str,
        max_depth: usize,
    },
    /// A folder with one folder for each skill.
    Skills,
    /// A file that lists the plugins the tool has installed.
    Plugins,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ForeignKind {
    McpServer,
    Agent,
    Command,
    Skill,
    Plugin,
}

impl ForeignKind {
    /// The kind of part it becomes. A plugin becomes a package with parts of its own.
    pub const fn part(self) -> Option<LedgerEntryKind> {
        match self {
            Self::McpServer => Some(LedgerEntryKind::Mcp),
            Self::Agent => Some(LedgerEntryKind::Agent),
            Self::Command => Some(LedgerEntryKind::Command),
            Self::Skill => Some(LedgerEntryKind::Skill),
            Self::Plugin => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PlaceId {
    ClaudeUserConfig,
    ClaudeProjectMcp,
    ClaudeUserAgents,
    ClaudeProjectAgents,
    ClaudeUserCommands,
    ClaudeProjectCommands,
    CodexUserConfig,
    CodexProjectConfig,
    CodexUserPrompts,
    CodexProjectPrompts,
    CodexUserAgents,
    CodexProjectAgents,
    ClaudeProjectSkills,
    ClaudeUserSkills,
    CodexProjectSkills,
    CodexUserSharedSkills,
    CodexUserSkills,
    ClaudeUserPlugins,
    CodexUserPlugins,
}

impl PlaceId {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaceSpec {
    pub id: PlaceId,
    pub tool: ForeignTool,
    pub scope: ForeignScope,
    pub root: PlaceRoot,
    pub relative_path: &'static str,
    pub layout: PlaceLayout,
    pub max_bytes: usize,
    pub kinds: &'static [ForeignKind],
}

const fn place(
    id: PlaceId,
    tool: ForeignTool,
    scope: ForeignScope,
    relative_path: &'static str,
    layout: PlaceLayout,
    kinds: &'static [ForeignKind],
) -> PlaceSpec {
    let root = match scope {
        ForeignScope::User => PlaceRoot::Home,
        ForeignScope::Project => PlaceRoot::Project,
    };
    let max_bytes =
        if matches!(id, PlaceId::ClaudeUserConfig) { MAX_CLAUDE_CONFIG_BYTES } else { MAX_DEFINITION_BYTES };
    PlaceSpec { id, tool, scope, root, relative_path, layout, max_bytes, kinds }
}

const FILE: PlaceLayout = PlaceLayout::SingleFile;
const MD: PlaceLayout = PlaceLayout::Directory { extension: "md", max_depth: 4 };
const TOML: PlaceLayout = PlaceLayout::Directory { extension: "toml", max_depth: 2 };
const MCP: &[ForeignKind] = &[ForeignKind::McpServer];
const AGENT: &[ForeignKind] = &[ForeignKind::Agent];
const CMD: &[ForeignKind] = &[ForeignKind::Command];
const SKILL: &[ForeignKind] = &[ForeignKind::Skill];
const PLUGIN: &[ForeignKind] = &[ForeignKind::Plugin];
const CODEX_CFG: &[ForeignKind] = &[ForeignKind::McpServer, ForeignKind::Agent];

/// Authoritative table of foreign setup places checked for Claude Code and Codex.
pub const PLACES: &[PlaceSpec] = {
    use ForeignScope::{Project, User};
    use ForeignTool::{ClaudeCode as Claude, Codex};
    use PlaceId::*;
    &[
        place(ClaudeUserConfig, Claude, User, ".claude.json", FILE, MCP),
        place(ClaudeProjectMcp, Claude, Project, ".mcp.json", FILE, MCP),
        place(ClaudeUserAgents, Claude, User, ".claude/agents", MD, AGENT),
        place(ClaudeProjectAgents, Claude, Project, ".claude/agents", MD, AGENT),
        place(ClaudeUserCommands, Claude, User, ".claude/commands", MD, CMD),
        place(ClaudeProjectCommands, Claude, Project, ".claude/commands", MD, CMD),
        place(CodexUserConfig, Codex, User, ".codex/config.toml", FILE, CODEX_CFG),
        place(CodexProjectConfig, Codex, Project, ".codex/config.toml", FILE, CODEX_CFG),
        place(CodexUserPrompts, Codex, User, ".codex/prompts", MD, CMD),
        place(CodexProjectPrompts, Codex, Project, ".codex/prompts", MD, CMD),
        place(CodexUserAgents, Codex, User, ".codex/agents", TOML, AGENT),
        place(CodexProjectAgents, Codex, Project, ".codex/agents", TOML, AGENT),
        // Of two skills of one tool with one name the first counts: that of the project.
        place(ClaudeProjectSkills, Claude, Project, ".claude/skills", PlaceLayout::Skills, SKILL),
        place(ClaudeUserSkills, Claude, User, ".claude/skills", PlaceLayout::Skills, SKILL),
        place(CodexProjectSkills, Codex, Project, ".agents/skills", PlaceLayout::Skills, SKILL),
        place(CodexUserSharedSkills, Codex, User, ".agents/skills", PlaceLayout::Skills, SKILL),
        place(CodexUserSkills, Codex, User, ".codex/skills", PlaceLayout::Skills, SKILL),
        place(ClaudeUserPlugins, Claude, User, ".claude/plugins/installed_plugins.json", PlaceLayout::Plugins, PLUGIN),
        place(CodexUserPlugins, Codex, User, ".codex/config.toml", PlaceLayout::Plugins, PLUGIN),
    ]
};

/// Places the host should inspect for the user and, when `has_open_project` is true, the open project.
pub fn places(has_open_project: bool) -> Vec<PlaceSpec> {
    PLACES.iter().copied().filter(|spec| has_open_project || spec.root == PlaceRoot::Home).collect()
}

/// Pure helper: returns `config_file` paths declared under `[agents.<name>]` in a Codex `config.toml`.
pub fn codex_referenced_agent_files(toml_bytes: &[u8]) -> Vec<String> {
    let Ok(text) = std::str::from_utf8(toml_bytes) else { return Vec::new() };
    let Ok(root) = toml::from_str::<toml::Table>(text.trim_start_matches('\u{feff}')) else { return Vec::new() };
    let Some(agents) = root.get("agents").and_then(toml::Value::as_table) else { return Vec::new() };
    agents
        .values()
        .filter_map(|v| v.as_table()?.get("config_file")?.as_str())
        .filter(|path| !path.trim().is_empty())
        .map(str::to_owned)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Stable identity of one discovered item, derived from its origin and name (never its content).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ForeignIdentity {
    package_id: String,
    digest: Sha256Digest,
}

impl ForeignIdentity {
    fn of(
        scope: ForeignScope,
        place: PlaceId,
        locator: &str,
        project: Option<&str>,
        kind: ForeignKind,
        name: &str,
    ) -> Self {
        let spec = place.spec();
        let tool = if spec.tool == ForeignTool::ClaudeCode { "claude-code" } else { "codex" };
        let scope_tag = if scope == ForeignScope::User { "user" } else { "project" };
        let kind_tag = match kind {
            ForeignKind::McpServer => "mcp",
            ForeignKind::Agent => "agent",
            ForeignKind::Command => "command",
            ForeignKind::Skill => "skill",
            ForeignKind::Plugin => "plugin",
        };
        let mut key = json!({
            "tool": tool, "scope": scope_tag, "place": spec.relative_path,
            "locator": normalize_path_key(locator), "kind": kind_tag, "name": name,
        });
        if let Some(project) = project {
            key["project"] = Value::String(normalize_path_key(project));
        }
        let digest = Sha256Digest::hash_bytes(canonical_json(&key).as_bytes());
        let hex = digest.to_hex();
        Self { package_id: format!("local:{}", hex.get(..32).unwrap_or(&hex)), digest }
    }

    pub fn package_id_str(&self) -> &str {
        &self.package_id
    }

    pub fn package_id(&self) -> Option<PackageId> {
        PackageId::new(self.package_id.clone()).ok()
    }

    pub const fn digest(&self) -> Sha256Digest {
        self.digest
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileContent {
    Bytes(Vec<u8>),
    TooLarge {
        bytes: usize,
    },
    /// It is there, and what it says is not known. A folder that could not be listed is one of these too.
    Unread(Unread),
}

/// Why something that is there could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unread {
    NoPermission,
    Device,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceFile {
    pub place: PlaceId,
    pub relative_path: String,
    pub path: String,
    pub content: FileContent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExistingEntry {
    pub kind: ForeignKind,
    pub name: String,
    pub scope: ForeignScope,
    pub package_id: Option<PackageId>,
    pub fingerprint: Option<Sha256Digest>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanInput {
    pub open_project: Option<String>,
    pub files: Vec<SourceFile>,
    pub existing: Vec<ExistingEntry>,
}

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportableItem {
    pub plugin: ConvertedPlugin,
    pub secrets: Vec<ExtractedSecret>,
    pub env_references: Vec<EnvReference>,
    pub unmapped_fields: Vec<UnmappedField>,
    /// True when the item was switched off (`enabled = false`) in its original tool.
    pub disabled_in_source: bool,
    /// Per-server tool allow/deny filter from the source configuration (e.g. Codex `enabled_tools`).
    pub tool_filter: SourceToolFilter,
    /// Rewritten `invocation.agent` when a command targets an agent renamed in the same batch.
    pub resolved_agent: Option<String>,
    pub content_fingerprint: Sha256Digest,
    /// What of a plugin runs by itself. No other kind has any of it.
    pub runs_itself: RunsItself,
    /// Where a plugin lies. Its files are read again when it is brought over: the list goes without them.
    pub folder: Option<String>,
}

impl ImportableItem {
    /// Environment variables referenced as `${NAME}` without a fallback default that are currently
    /// unset according to `is_set`.
    pub fn missing_env_vars(&self, mut is_set: impl FnMut(&str) -> bool) -> Vec<String> {
        self.env_references
            .iter()
            .filter(|env| !env.has_default && !is_set(&env.name))
            .map(|env| env.name.clone())
            .collect()
    }

    /// Whether it brings code of its own, which runs only once the user allowed that.
    pub fn runs_code(&self) -> bool {
        self.plugin.definition["risk"]["hostCode"] == true
    }

    /// Tools declared in `allowed-tools` that this agent, command or skill, or one in this plugin, runs without prompting.
    pub fn allowed_tools(&self) -> Vec<String> {
        let entries = self.plugin.definition["entries"].as_array().into_iter().flatten();
        let rules = entries.filter_map(|entry| entry["invocation"]["allowedTools"].as_array()).flatten();
        let mut out = Vec::new();
        for rule in rules {
            let Some(tool) = rule.get("tool").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
                continue;
            };
            let label = match rule.get("pattern").and_then(Value::as_str).filter(|p| !p.is_empty()) {
                Some(pattern) => format!("{tool}({pattern})"),
                None => tool.to_owned(),
            };
            if !out.contains(&label) {
                out.push(label);
            }
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnimportableReason {
    FileTooLarge {
        bytes: usize,
        limit: usize,
    },
    Unread(Unread),
    InvalidUtf8,
    InvalidJson,
    InvalidToml,
    InvalidFrontmatter,
    InvalidPath,
    EmptyDefinition,
    MissingInstructions,
    MissingReferencedFile {
        path: String,
    },
    /// The folder the other tool keeps it in is not there any more.
    MissingFolder {
        path: String,
    },
    /// Nothing came of the folder the other tool keeps it in.
    Source(SourceRefusal),
    UnsupportedTransport {
        transport: String,
    },
    MissingEndpoint,
    AmbiguousEndpoint,
    InvalidField {
        field: &'static str,
    },
    RejectedPackage(ConversionRefusal),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EntryOutcome {
    Importable(Box<ImportableItem>),
    Unimportable(UnimportableReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExistingMatch {
    New,
    Unchanged,
    Changed { previous: Sha256Digest },
    SameIdentity,
}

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignEntry {
    pub identity: ForeignIdentity,
    pub tool: ForeignTool,
    pub place: PlaceId,
    pub kind: ForeignKind,
    pub name: String,
    /// Name under which this entry will be installed; equals [`Self::name`] unless a conflict with
    /// an already-installed entry, another discovered source, or a built-in command requires
    /// disambiguation (shown to the user before import).
    pub install_name: String,
    pub source_file: String,
    pub scope: ForeignScope,
    pub outcome: EntryOutcome,
    pub existing: ExistingMatch,
    pub conflicts: Vec<NameConflict>,
}

impl ForeignEntry {
    /// Whether this entry can currently be selected and imported.
    pub fn can_import(&self) -> bool {
        crate::foreign_import::can_import_entry(self)
    }

    /// Whether this entry should start enabled when imported (false if disabled in its source tool).
    pub fn desired_enabled(&self) -> bool {
        match &self.outcome {
            EntryOutcome::Importable(item) => !item.disabled_in_source,
            EntryOutcome::Unimportable(_) => false,
        }
    }

    /// Returns the converted plugin ready to install under [`Self::install_name`], preserving the
    /// stable `id`, files, and extracted secrets while applying any disambiguated `sourceName` and
    /// batch-resolved agent reference.
    pub fn plugin_for_install(&self) -> Result<Option<ConvertedPlugin>, UnimportableReason> {
        let Some(plugin) = crate::foreign_import::plugin_for_install(self, &self.install_name) else {
            return Ok(None);
        };
        plugin.clone().accept().map_err(UnimportableReason::RejectedPackage)?;
        Ok(Some(plugin))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanReport {
    pub entries: Vec<ForeignEntry>,
}

impl ScanReport {
    /// Default checkbox selection on initial scan: every importable entry that is new or changed. Of plugins that go by
    /// one name it is one, and none where that is installed already: a second one brings all of its parts again.
    pub fn default_selection(&self) -> BTreeSet<ForeignIdentity> {
        let mut plugins = BTreeSet::new();
        let is_due = |entry: &&ForeignEntry| {
            let is_here = || entry.conflicts.iter().any(|one| matches!(one, NameConflict::AlreadyInstalled { .. }));
            entry.can_import()
                && (entry.kind != ForeignKind::Plugin || (!is_here() && plugins.insert(entry.name.clone())))
        };
        self.entries.iter().filter(is_due).map(|entry| entry.identity.clone()).collect()
    }

    /// Preserves prior checkbox selections across a rescan, dropping disappeared or already-imported entries.
    pub fn reconcile_selection(&self, previous: &BTreeSet<ForeignIdentity>) -> BTreeSet<ForeignIdentity> {
        self.entries
            .iter()
            .filter(|entry| entry.can_import() && previous.contains(&entry.identity))
            .map(|entry| entry.identity.clone())
            .collect()
    }
}

/// Reads and translates every provided foreign setup file into a unified list of entries.
pub fn scan(input: &ScanInput) -> ScanReport {
    scan_beside(input, Vec::new())
}

/// [`scan`] with what was `found` in folders of their own.
pub(crate) fn scan_beside(input: &ScanInput, found: Vec<ForeignEntry>) -> ScanReport {
    let mut files: Vec<&SourceFile> = input.files.iter().collect();
    files.sort_by(|a, b| {
        (a.place, a.relative_path.as_str(), a.path.as_str()).cmp(&(b.place, b.relative_path.as_str(), b.path.as_str()))
    });
    let (mut by_rel, mut by_path) = (BTreeMap::new(), BTreeMap::new());
    for (idx, file) in files.iter().enumerate() {
        let scope = match file.place {
            PlaceId::CodexUserAgents => ForeignScope::User,
            PlaceId::CodexProjectAgents => ForeignScope::Project,
            _ => continue,
        };
        by_rel.insert((scope, normalize_rel_path(&file.relative_path)), idx);
        by_path.insert((scope, normalize_path_key(&file.path)), idx);
    }

    let (mut consumed, mut out) = (BTreeSet::new(), Collector::default());
    for file in &files {
        match file.place {
            PlaceId::ClaudeUserConfig => out.claude_user_config(file, input.open_project.as_deref()),
            PlaceId::ClaudeProjectMcp => out.claude_project_mcp(file),
            PlaceId::CodexUserConfig | PlaceId::CodexProjectConfig => {
                out.codex_config(file, &files, &by_rel, &by_path, &mut consumed);
            }
            _ => {}
        }
    }
    for (idx, file) in files.iter().enumerate() {
        if consumed.contains(&idx) {
            continue;
        }
        match file.place {
            PlaceId::ClaudeUserAgents | PlaceId::ClaudeProjectAgents => out.markdown(file, ForeignKind::Agent),
            PlaceId::ClaudeUserCommands
            | PlaceId::ClaudeProjectCommands
            | PlaceId::CodexUserPrompts
            | PlaceId::CodexProjectPrompts => out.markdown(file, ForeignKind::Command),
            PlaceId::CodexUserAgents | PlaceId::CodexProjectAgents => out.codex_agent_file(file, None, None),
            _ => {}
        }
    }
    out.entries.extend(found);
    crate::foreign_import::settle_batch(&mut out.entries, &input.existing);
    ScanReport { entries: out.entries }
}

// ── Container slicing ────────────────────────────────────────────────────────────────────

#[derive(Default)]
struct Collector {
    entries: Vec<ForeignEntry>,
}

fn is_valid_source_name(name: &str) -> bool {
    !name.trim().is_empty() && !name.chars().any(char::is_control)
}

fn role_locator(path: &str, role: Option<&str>) -> String {
    match role {
        Some(role) => format!("{path}#role:{role}"),
        None => path.to_owned(),
    }
}

impl Collector {
    fn add_with_locator(
        &mut self,
        (f, locator): (&SourceFile, &str),
        scope: ForeignScope,
        project: Option<&str>,
        kind: ForeignKind,
        name: &str,
        outcome: EntryOutcome,
    ) {
        let identity = ForeignIdentity::of(scope, f.place, locator, project, kind, name);
        self.entries.push(ForeignEntry {
            identity,
            tool: f.place.spec().tool,
            place: f.place,
            kind,
            name: name.to_owned(),
            install_name: name.to_owned(),
            source_file: f.path.clone(),
            scope,
            outcome,
            existing: ExistingMatch::New,
            conflicts: Vec::new(),
        });
    }

    fn add(
        &mut self,
        f: &SourceFile,
        scope: ForeignScope,
        project: Option<&str>,
        kind: ForeignKind,
        name: &str,
        outcome: EntryOutcome,
    ) {
        self.add_with_locator((f, &f.path), scope, project, kind, name, outcome);
    }

    fn fail(&mut self, f: &SourceFile, scope: ForeignScope, kind: ForeignKind, name: &str, r: UnimportableReason) {
        self.add(f, scope, None, kind, name, EntryOutcome::Unimportable(r));
    }

    fn claude_user_config(&mut self, f: &SourceFile, open_project: Option<&str>) {
        let root = match read_json_object(f) {
            Ok(root) => root,
            Err(r) => return self.fail(f, ForeignScope::User, ForeignKind::McpServer, ".claude.json", r),
        };
        if let Some(servers) = root.get("mcpServers") {
            self.servers_map(f, ForeignScope::User, None, "user:mcp", servers);
        }
        let Some(open) = open_project.filter(|p| !p.trim().is_empty()) else { return };
        let Some(projects_val) = root.get("projects") else { return };
        let bad_proj = UnimportableReason::InvalidField { field: "projects" };
        let Some(projects) = projects_val.as_object() else {
            return self.fail(f, ForeignScope::Project, ForeignKind::McpServer, ".claude.json#projects", bad_proj);
        };
        let target = normalize_path_key(open);
        let mut keys: Vec<&String> = projects.keys().filter(|k| normalize_path_key(k) == target).collect();
        keys.sort();
        let prefix = format!("project-local:{target}:mcp");
        for key in keys {
            let Some(proj) = projects.get(key).and_then(Value::as_object) else {
                self.fail(f, ForeignScope::Project, ForeignKind::McpServer, ".claude.json#projects", bad_proj.clone());
                continue;
            };
            if let Some(servers) = proj.get("mcpServers") {
                self.servers_map(f, ForeignScope::Project, Some(&target), &prefix, servers);
            }
        }
    }

    fn claude_project_mcp(&mut self, f: &SourceFile) {
        let root = match read_json_object(f) {
            Ok(root) => root,
            Err(r) => return self.fail(f, ForeignScope::Project, ForeignKind::McpServer, ".mcp.json", r),
        };
        if let Some(servers) = root.get("mcpServers") {
            self.servers_map(f, ForeignScope::Project, None, "project:mcp", servers);
        } else if !root.is_empty() {
            let mut bare = root;
            bare.remove("$schema");
            if !bare.is_empty() && bare.values().all(Value::is_object) {
                self.servers_map(f, ForeignScope::Project, None, "project:mcp", &Value::Object(bare));
            }
        }
    }

    fn servers_map(
        &mut self,
        f: &SourceFile,
        scope: ForeignScope,
        project: Option<&str>,
        prefix: &str,
        servers: &Value,
    ) {
        let tool = f.place.spec().tool;
        let field = if tool == ForeignTool::Codex { "mcp_servers" } else { "mcpServers" };
        let Some(map) = servers.as_object() else {
            let err = UnimportableReason::InvalidField { field };
            return self.fail(f, scope, ForeignKind::McpServer, f.place.spec().relative_path, err);
        };
        let mut names: Vec<&String> = map.keys().collect();
        names.sort();
        for name in names {
            let Some(server) = map.get(name) else { continue };
            let id = ForeignIdentity::of(scope, f.place, &f.path, project, ForeignKind::McpServer, name);
            let outcome = if !is_valid_source_name(name) {
                EntryOutcome::Unimportable(UnimportableReason::InvalidField { field: "name" })
            } else {
                convert_server_entry(&id, tool, &f.path, &format!("{prefix}:{name}"), name, server)
                    .map_or_else(EntryOutcome::Unimportable, |item| EntryOutcome::Importable(Box::new(item)))
            };
            self.add(f, scope, project, ForeignKind::McpServer, name, outcome);
        }
    }

    fn codex_config(
        &mut self,
        f: &SourceFile,
        all: &[&SourceFile],
        by_rel: &BTreeMap<(ForeignScope, String), usize>,
        by_path: &BTreeMap<(ForeignScope, String), usize>,
        consumed: &mut BTreeSet<usize>,
    ) {
        let scope = f.place.spec().scope;
        let root = match read_toml_table(f) {
            Ok(root) => root,
            Err(r) => return self.fail(f, scope, ForeignKind::McpServer, ".codex/config.toml", r),
        };
        if let Some(mcp_val) = root.get("mcp_servers") {
            if let Some(tbl) = mcp_val.as_table() {
                let map: Map<String, Value> = tbl.iter().map(|(k, v)| (k.clone(), toml_to_json(v))).collect();
                let prefix = if scope == ForeignScope::User { "user:mcp" } else { "project:mcp" };
                self.servers_map(f, scope, None, prefix, &Value::Object(map));
            } else {
                let err = UnimportableReason::InvalidField { field: "mcp_servers" };
                self.fail(f, scope, ForeignKind::McpServer, ".codex/config.toml#mcp_servers", err);
            }
        }
        let Some(agents_val) = root.get("agents") else { return };
        let Some(agents) = agents_val.as_table() else {
            let err = UnimportableReason::InvalidField { field: "agents" };
            return self.fail(f, scope, ForeignKind::Agent, ".codex/config.toml#agents", err);
        };
        for (role, val) in agents {
            let Some(tbl) = val.as_table() else { continue };
            let desc = tbl.get("description").and_then(toml::Value::as_str);
            let Some(cfg_val) = tbl.get("config_file") else {
                self.codex_agent_table(f, scope, Some(role), role, None, tbl);
                continue;
            };
            let Some(cfg) = cfg_val.as_str().filter(|p| !p.trim().is_empty()) else {
                self.fail(
                    f,
                    scope,
                    ForeignKind::Agent,
                    role,
                    UnimportableReason::InvalidField { field: "config_file" },
                );
                continue;
            };
            if let Some(idx) = resolve_codex_agent_ref(scope, cfg, by_rel, by_path)
                && let Some(target) = all.get(idx)
            {
                consumed.insert(idx);
                self.codex_agent_file(target, Some(role), desc);
            } else {
                let err = UnimportableReason::MissingReferencedFile { path: cfg.to_owned() };
                self.fail(f, scope, ForeignKind::Agent, role, err);
            }
        }
    }

    fn codex_agent_file(&mut self, f: &SourceFile, role_override: Option<&str>, fallback_desc: Option<&str>) {
        let scope = f.place.spec().scope;
        let stem = stem_of(&f.relative_path, &f.path, ".toml");
        let fallback_name = role_override.unwrap_or(&stem);
        match read_toml_table(f) {
            Ok(tbl) => self.codex_agent_table(f, scope, role_override, fallback_name, fallback_desc, &tbl),
            Err(r) => {
                let locator = role_locator(&f.path, role_override);
                self.add_with_locator(
                    (f, &locator),
                    scope,
                    None,
                    ForeignKind::Agent,
                    fallback_name,
                    EntryOutcome::Unimportable(r),
                );
            }
        }
    }

    fn codex_agent_table(
        &mut self,
        f: &SourceFile,
        scope: ForeignScope,
        role_override: Option<&str>,
        fallback: &str,
        desc: Option<&str>,
        root: &toml::Table,
    ) {
        let tbl = if !root.contains_key("developer_instructions")
            && let Some(nested) = root.get("agent").and_then(toml::Value::as_table)
        {
            nested
        } else {
            root
        };
        let declared =
            tbl.get("name").and_then(toml::Value::as_str).filter(|s| !s.trim().is_empty()).unwrap_or(fallback);
        let locator = role_locator(&f.path, role_override);
        let id = ForeignIdentity::of(scope, f.place, &locator, None, ForeignKind::Agent, declared);
        let key = format!("{}:agent:{declared}", if scope == ForeignScope::User { "user" } else { "project" });
        let outcome = build_codex_agent_markdown(tbl, fallback, desc)
            .and_then(|(name, md, unmapped)| {
                let synth = format!("{}.md", package_name(&name));
                let mut converted = convert_with_secrets(&synth, LocalFile::Agent(md.into_bytes()))
                    .map_err(|_| UnimportableReason::InvalidPath)?;
                converted.plugin.definition["provider"] = json!(Provider::Codex);
                converted.plugin.definition["ownership"]["authored"] = Value::String(f.path.clone());
                converted.plugin.definition["source"]["locator"] = Value::String(f.path.clone());
                finalize_entry(converted, &id, &name, &key, false, SourceToolFilter::default(), unmapped)
            })
            .map_or_else(EntryOutcome::Unimportable, |item| EntryOutcome::Importable(Box::new(item)));
        self.add_with_locator((f, &locator), scope, None, ForeignKind::Agent, declared, outcome);
    }

    fn markdown(&mut self, f: &SourceFile, kind: ForeignKind) {
        let spec = f.place.spec();
        let rel = normalize_rel_path(&f.relative_path);
        // Agents install under their file stem (`agents/<stem>.md`), while commands keep their relative path.
        let fallback_name =
            if kind == ForeignKind::Agent { stem_of("", &f.path, ".md") } else { stem_of(&rel, &f.path, ".md") };
        match convert_markdown_file(f, kind, &rel, &fallback_name) {
            Ok((carried_name, item)) => {
                self.add(f, spec.scope, None, kind, &carried_name, EntryOutcome::Importable(Box::new(item)));
            }
            Err(r) => self.fail(f, spec.scope, kind, &fallback_name, r),
        }
    }
}

// ── Delegation to `conversion::local` + typed refusal classification ─────────────────────

fn convert_markdown_file(
    f: &SourceFile,
    kind: ForeignKind,
    rel: &str,
    fallback_name: &str,
) -> Result<(String, ImportableItem), UnimportableReason> {
    let spec = f.place.spec();
    let text = read_text(f)?;
    if text.trim().is_empty() {
        return Err(UnimportableReason::EmptyDefinition);
    }
    let data = frontmatter(text).ok_or(UnimportableReason::InvalidFrontmatter)?;
    let folder = if kind == ForeignKind::Agent { "agents" } else { "commands" };
    check_kernel_path(&format!("{folder}/{rel}")).map_err(|_| UnimportableReason::InvalidPath)?;
    let unmapped = collect_unmapped(data.keys(), classify_md_field);
    let local_file = match kind {
        ForeignKind::Agent => LocalFile::Agent(text.as_bytes().to_vec()),
        ForeignKind::Command => LocalFile::Command {
            content: text.as_bytes().to_vec(),
            syntax: if spec.tool == ForeignTool::Codex { CommandSyntax::Codex } else { CommandSyntax::Claude },
            relative_path: Some(rel.to_owned()),
        },
        ForeignKind::McpServer | ForeignKind::Skill | ForeignKind::Plugin => {
            return Err(UnimportableReason::InvalidField { field: "kind" });
        }
    };
    let converted = convert_with_secrets(&f.path, local_file).map_err(|_| UnimportableReason::InvalidFrontmatter)?;
    let carried = converted.plugin.definition["entries"][0]["sourceName"].as_str().unwrap_or(fallback_name).to_owned();
    if !is_valid_source_name(&carried) {
        return Err(UnimportableReason::InvalidField { field: "name" });
    }
    let id = ForeignIdentity::of(spec.scope, f.place, &f.path, None, kind, &carried);
    let key = format!(
        "{}:{}:{carried}",
        if spec.scope == ForeignScope::User { "user" } else { "project" },
        if kind == ForeignKind::Agent { "agent" } else { "command" }
    );
    let item = finalize_entry(converted, &id, &carried, &key, false, SourceToolFilter::default(), unmapped)?;
    Ok((carried, item))
}

fn read_text(file: &SourceFile) -> Result<&str, UnimportableReason> {
    let limit = file.place.spec().max_bytes;
    let bytes = match &file.content {
        FileContent::TooLarge { bytes } => return Err(UnimportableReason::FileTooLarge { bytes: *bytes, limit }),
        FileContent::Bytes(b) if b.len() > limit => {
            return Err(UnimportableReason::FileTooLarge { bytes: b.len(), limit });
        }
        FileContent::Bytes(b) => b.as_slice(),
        FileContent::Unread(why) => return Err(UnimportableReason::Unread(*why)),
    };
    std::str::from_utf8(bytes).map(|t| t.trim_start_matches('\u{feff}')).map_err(|_| UnimportableReason::InvalidUtf8)
}

fn read_json_object(file: &SourceFile) -> Result<Map<String, Value>, UnimportableReason> {
    match serde_json::from_str::<Value>(read_text(file)?) {
        Ok(Value::Object(obj)) => Ok(obj),
        _ => Err(UnimportableReason::InvalidJson),
    }
}

fn read_toml_table(file: &SourceFile) -> Result<toml::Table, UnimportableReason> {
    toml::from_str::<toml::Table>(read_text(file)?).map_err(|_| UnimportableReason::InvalidToml)
}

fn resolve_codex_agent_ref(
    scope: ForeignScope,
    config_file: &str,
    by_rel: &BTreeMap<(ForeignScope, String), usize>,
    by_path: &BTreeMap<(ForeignScope, String), usize>,
) -> Option<usize> {
    if let Some(&idx) = by_path.get(&(scope, normalize_path_key(config_file))) {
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

fn parse_tool_list(obj: &Map<String, Value>, field: &'static str) -> Result<Option<Vec<String>>, UnimportableReason> {
    let Some(val) = obj.get(field) else { return Ok(None) };
    let arr = val.as_array().ok_or(UnimportableReason::InvalidField { field })?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let name = item
            .as_str()
            .filter(|s| !s.trim().is_empty() && !s.chars().any(char::is_control))
            .ok_or(UnimportableReason::InvalidField { field })?;
        out.push(name.to_owned());
    }
    Ok(Some(out))
}

fn convert_server_entry(
    identity: &ForeignIdentity,
    tool: ForeignTool,
    source_file: &str,
    entry_key: &str,
    name: &str,
    server: &Value,
) -> Result<ImportableItem, UnimportableReason> {
    let field = if tool == ForeignTool::Codex { "mcp_servers" } else { "mcpServers" };
    let obj = server.as_object().ok_or(UnimportableReason::InvalidField { field })?;
    let disabled_in_source = match obj.get("enabled") {
        None => false,
        Some(Value::Bool(enabled)) => !enabled,
        Some(_) => return Err(UnimportableReason::InvalidField { field: "enabled" }),
    };
    let tool_filter = if tool == ForeignTool::Codex {
        SourceToolFilter {
            enabled_tools: parse_tool_list(obj, "enabled_tools")?,
            disabled_tools: parse_tool_list(obj, "disabled_tools")?.unwrap_or_default(),
        }
    } else {
        SourceToolFilter::default()
    };
    let converted =
        convert_server_with_secrets(source_file, json!({ field: { name: server } }), field).map_err(|r| match r {
            ServerRefusal::UnsupportedTransport(transport) => UnimportableReason::UnsupportedTransport { transport },
            ServerRefusal::MissingEndpoint => UnimportableReason::MissingEndpoint,
            ServerRefusal::AmbiguousEndpoint => UnimportableReason::AmbiguousEndpoint,
            ServerRefusal::InvalidField(field) => UnimportableReason::InvalidField { field },
        })?;
    let is_stdio = converted.plugin.definition["entries"][0]["transport"] == "stdio";
    let has_headers = obj.contains_key("headers");
    let unmapped = collect_unmapped(obj.keys(), |k| classify_mcp_field(tool, is_stdio, has_headers, k));
    finalize_entry(converted, identity, name, entry_key, disabled_in_source, tool_filter, unmapped)
}

fn build_codex_agent_markdown(
    table: &toml::Table,
    fallback_name: &str,
    fallback_desc: Option<&str>,
) -> Result<(String, String, Vec<UnmappedField>), UnimportableReason> {
    let opt_str = |field: &'static str| {
        table.get(field).map(|v| v.as_str().ok_or(UnimportableReason::InvalidField { field })).transpose()
    };
    let name = match table.get("name") {
        None => fallback_name.to_owned(),
        Some(v) => v
            .as_str()
            .filter(|s| is_valid_source_name(s))
            .ok_or(UnimportableReason::InvalidField { field: "name" })?
            .to_owned(),
    };
    if !is_valid_source_name(&name) {
        return Err(UnimportableReason::InvalidField { field: "name" });
    }
    let desc = opt_str("description")?.or(fallback_desc);
    let instructions = opt_str("developer_instructions")?
        .filter(|t| !t.trim().is_empty())
        .ok_or(UnimportableReason::MissingInstructions)?;
    let model = opt_str("model")?;
    let mut unmapped = collect_unmapped(table.keys(), classify_codex_agent_field);
    let effort = match opt_str("model_reasoning_effort")? {
        Some(e) if ["low", "medium", "high", "xhigh"].contains(&e) => Some(e),
        Some(_) => {
            unmapped.push(UnmappedField {
                field: "model_reasoning_effort".into(),
                kind: UnmappedFieldKind::UnsupportedSetting,
            });
            None
        }
        None => None,
    };
    let mut md = format!("---\nname: {}\n", Value::from(name.as_str()));
    for (k, v) in [("description", desc), ("model", model), ("effort", effort)] {
        if let Some(val) = v.filter(|s| !s.is_empty()) {
            md.push_str(&format!("{k}: {}\n", Value::from(val)));
        }
    }
    md.push_str("---\n");
    md.push_str(instructions);
    if !instructions.ends_with('\n') {
        md.push('\n');
    }
    Ok((name, md, unmapped))
}

fn finalize_entry(
    converted: ConvertedLocal,
    identity: &ForeignIdentity,
    entry_name: &str,
    entry_key: &str,
    disabled_in_source: bool,
    tool_filter: SourceToolFilter,
    unmapped_fields: Vec<UnmappedField>,
) -> Result<ImportableItem, UnimportableReason> {
    let ConvertedLocal { mut plugin, secrets } = converted;
    plugin.definition["id"] = Value::String(identity.package_id_str().to_owned());
    plugin.definition["name"] = Value::String(package_name(entry_name));
    plugin.definition["source"]["entryName"] = Value::String(entry_key.to_owned());
    let env_references = collect_env_references(&plugin.definition["entries"][0]);
    plugin.clone().accept().map_err(UnimportableReason::RejectedPackage)?;
    let content_fingerprint =
        crate::foreign_import::compute_entry_fingerprint(&plugin.definition, &secrets, &tool_filter);
    Ok(ImportableItem {
        plugin,
        secrets,
        env_references,
        unmapped_fields,
        disabled_in_source,
        tool_filter,
        resolved_agent: None,
        content_fingerprint,
        runs_itself: RunsItself::default(),
        folder: None,
    })
}

fn collect_env_references(entry: &Value) -> Vec<EnvReference> {
    fn walk(value: &Value, refs: &mut BTreeMap<String, bool>) {
        match value {
            Value::Array(items) => items.iter().for_each(|v| walk(v, refs)),
            Value::Object(map) => {
                if let Some(env) = map.get("environment").and_then(Value::as_object)
                    && let Some(name) = env.get("name").and_then(Value::as_str)
                {
                    let def = env.get("default");
                    let slot = refs.entry(name.to_owned()).or_insert(def.is_some());
                    *slot = *slot && def.is_some();
                    if let Some(def) = def {
                        walk(def, refs);
                    }
                    return;
                }
                for (key, val) in map {
                    if key == "forwardEnvironment" {
                        for name in val.as_array().into_iter().flatten().filter_map(|i| i.get("name")?.as_str()) {
                            refs.insert(name.to_owned(), false);
                        }
                    } else {
                        walk(val, refs);
                    }
                }
            }
            _ => {}
        }
    }
    let mut refs = BTreeMap::new();
    walk(entry, &mut refs);
    refs.into_iter().map(|(name, has_default)| EnvReference { name, has_default }).collect()
}

fn collect_unmapped<'a>(
    keys: impl IntoIterator<Item = &'a String>,
    classify: impl Fn(&str) -> Option<UnmappedFieldKind>,
) -> Vec<UnmappedField> {
    keys.into_iter().filter_map(|k| classify(k).map(|kind| UnmappedField { field: k.clone(), kind })).collect()
}

fn has_word(list: &str, key: &str) -> bool {
    list.split_ascii_whitespace().any(|word| word == key)
}

fn classify_mcp_field(tool: ForeignTool, is_stdio: bool, has_headers: bool, key: &str) -> Option<UnmappedFieldKind> {
    let codex = tool == ForeignTool::Codex;
    let common = has_word("type timeout title description note enabled", key)
        || (codex
            && has_word(
                "transport startup_timeout_sec startup_timeout_ms tool_timeout_sec enabled_tools disabled_tools",
                key,
            ));
    if common {
        return None;
    }
    let known_transport = if is_stdio {
        has_word("command args env cwd", key) || (codex && key == "env_vars")
    } else if key == "http_headers" && has_headers {
        false
    } else if codex {
        has_word("url headers http_headers env_http_headers bearer_token_env_var oauth_resource scopes", key)
    } else {
        has_word("url headers oauth", key)
    };
    if known_transport {
        return None;
    }
    let unsupported = if is_stdio {
        has_word("url headers http_headers env_http_headers bearer_token_env_var oauth oauth_resource scopes", key)
    } else {
        (key == "http_headers" && has_headers) || has_word("command args env environment env_vars cwd", key)
    };
    if unsupported || (codex && key == "required") {
        Some(UnmappedFieldKind::UnsupportedSetting)
    } else {
        Some(UnmappedFieldKind::UnknownField)
    }
}

pub(crate) fn classify_md_field(key: &str) -> Option<UnmappedFieldKind> {
    const KNOWN: &str = "name title description model effort memory maxTurns background tools allowed-tools \
        disallowed-tools disallowedTools skills context user-invocable disable-model-invocation \
        allow_implicit_invocation arguments argument-hint agent paths";
    const SETTINGS: &str = "permissionMode isolation color autoCompactWindow initialPrompt omitClaudeMd \
        experimental when_to_use shell metadata license compatibility";
    if has_word("hooks mcpServers", key) {
        Some(UnmappedFieldKind::UnsupportedCapability)
    } else if has_word(SETTINGS, key) {
        Some(UnmappedFieldKind::UnsupportedSetting)
    } else if has_word(KNOWN, key) {
        None
    } else {
        Some(UnmappedFieldKind::UnknownField)
    }
}

fn classify_codex_agent_field(key: &str) -> Option<UnmappedFieldKind> {
    if key == "mcp_servers" {
        Some(UnmappedFieldKind::UnsupportedCapability)
    } else if has_word("sandbox_mode approval_policy nickname_candidates skills", key) {
        Some(UnmappedFieldKind::UnsupportedSetting)
    } else if has_word("name description developer_instructions model model_reasoning_effort config_file", key) {
        None
    } else {
        Some(UnmappedFieldKind::UnknownField)
    }
}

fn toml_to_json(value: &toml::Value) -> Value {
    match value {
        toml::Value::String(s) => Value::String(s.clone()),
        toml::Value::Integer(i) => Value::Number(Number::from(*i)),
        toml::Value::Float(f) => Number::from_f64(*f).map_or(Value::Null, Value::Number),
        toml::Value::Boolean(b) => Value::Bool(*b),
        toml::Value::Datetime(dt) => Value::String(dt.to_string()),
        toml::Value::Array(arr) => Value::Array(arr.iter().map(toml_to_json).collect()),
        toml::Value::Table(tbl) => Value::Object(tbl.iter().map(|(k, v)| (k.clone(), toml_to_json(v))).collect()),
    }
}

fn normalize_path_key(path: &str) -> String {
    let replaced = path.replace('\\', "/");
    if replaced == "/" { replaced } else { replaced.trim_end_matches('/').to_owned() }
}

fn normalize_rel_path(rel: &str) -> String {
    let replaced = rel.replace('\\', "/");
    replaced.strip_prefix("./").unwrap_or(&replaced).to_owned()
}

fn stem_of(rel: &str, full_path: &str, ext: &str) -> String {
    let source = if rel.is_empty() { full_path.rsplit(['/', '\\']).next().unwrap_or_default() } else { rel };
    if source.to_ascii_lowercase().ends_with(ext) {
        source.get(..source.len().saturating_sub(ext.len())).unwrap_or(source).to_owned()
    } else {
        source.to_owned()
    }
}
