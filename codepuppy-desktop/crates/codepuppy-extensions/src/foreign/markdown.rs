//! Translation of Claude Code agents & commands (`*.md`), Codex custom prompts (`*.md`), and
//! Codex custom agents (`*.toml` and `[agents.<name>]`) into `ConvertedPlugin` packages.

use std::collections::BTreeMap;

use codepuppy_contracts::primitives::Sha256Digest;
use serde_json::{Map, Value, json};

use crate::admission::{archive_tree, canonical_json};
use crate::conversion::ConvertedPlugin;
use crate::conversion::frontmatter::frontmatter;
use crate::decoder::Provider;
use crate::package_validator::{check_kernel_path, package_content_digest};

use super::secrets::parse_text_parts;
use super::toml::TomlValue;
use super::{
    ForeignIdentity, ForeignKind, ForeignTool, ImportableItem, UnimportableReason, UnmappedField, UnmappedFieldKind,
    compute_content_fingerprint, package_name,
};

const BASE_KERNEL: u32 = 7;
const TITLED_KERNEL: u32 = 8;

const KNOWN_MARKDOWN_FIELDS: &[&str] = &[
    "name",
    "title",
    "description",
    "model",
    "effort",
    "memory",
    "maxTurns",
    "background",
    "tools",
    "allowed-tools",
    "disallowed-tools",
    "disallowedTools",
    "skills",
    "context",
    "user-invocable",
    "disable-model-invocation",
    "allow_implicit_invocation",
    "arguments",
    "argument-hint",
    "agent",
    "paths",
    "hooks",
    "mcpServers",
];

const UNSUPPORTED_CLAUDE_CAPABILITIES: &[&str] = &["hooks", "mcpServers"];
const UNSUPPORTED_CLAUDE_SETTINGS: &[&str] = &[
    "permissionMode",
    "isolation",
    "color",
    "autoCompactWindow",
    "initialPrompt",
    "omitClaudeMd",
    "experimental",
    "when_to_use",
    "shell",
    "metadata",
    "license",
    "compatibility",
];

const KNOWN_CODEX_AGENT_FIELDS: &[&str] = &[
    "name",
    "description",
    "developer_instructions",
    "model",
    "model_reasoning_effort",
    "config_file",
    "sandbox_mode",
    "approval_policy",
    "nickname_candidates",
    "mcp_servers",
    "skills",
];

const UNSUPPORTED_CODEX_AGENT_CAPABILITIES: &[&str] = &["mcp_servers"];
const UNSUPPORTED_CODEX_AGENT_SETTINGS: &[&str] = &["sandbox_mode", "approval_policy", "nickname_candidates", "skills"];

pub(crate) struct MarkdownItemInput<'a> {
    pub tool: ForeignTool,
    pub kind: ForeignKind,
    pub identity: &'a ForeignIdentity,
    pub source_file: &'a str,
    pub relative_path: &'a str,
    pub entry_key: &'a str,
    pub fallback_name: &'a str,
    pub bytes: &'a [u8],
}

/// Converts a Claude Code agent, Claude Code command, or Codex prompt Markdown file into a
/// single-entry `ConvertedPlugin`.
pub(crate) fn convert_markdown_item(
    input: MarkdownItemInput<'_>,
) -> Result<(String, ImportableItem), UnimportableReason> {
    let MarkdownItemInput { tool, kind, identity, source_file, relative_path, entry_key, fallback_name, bytes } = input;
    let raw_text = std::str::from_utf8(bytes).map_err(|_| UnimportableReason::InvalidUtf8)?;
    let text = raw_text.trim_start_matches('\u{feff}');
    if text.trim().is_empty() {
        return Err(UnimportableReason::EmptyDefinition);
    }
    let data = frontmatter(text).ok_or(UnimportableReason::InvalidFrontmatter)?;

    let (folder, entry_kind, argument_syntax) = match (tool, kind) {
        (_, ForeignKind::Agent) => ("agents", "agent", "literal"),
        (ForeignTool::ClaudeCode, ForeignKind::Command) => ("commands", "command", "claude"),
        (ForeignTool::Codex, ForeignKind::Command) => ("commands", "command", "codex"),
        (_, ForeignKind::McpServer) => return Err(UnimportableReason::InvalidField { field: "kind" }),
    };

    let package_path = format!("{folder}/{relative_path}");
    if check_kernel_path(&package_path).is_err() {
        return Err(UnimportableReason::InvalidPath);
    }

    let name = if kind == ForeignKind::Agent {
        string(&data, "name").filter(|name| !name.trim().is_empty()).unwrap_or(fallback_name).to_owned()
    } else {
        fallback_name.to_owned()
    };

    let mut unmapped = Vec::new();
    let mut diagnostics = Vec::new();

    // If a Claude subagent defines inline `mcpServers` objects in frontmatter, strip that section
    // from the materialized Markdown so no inline server secret can leak into the package.
    let strip_inline_mcp = data
        .get("mcpServers")
        .is_some_and(|value| !value.as_array().is_some_and(|items| items.iter().all(Value::is_string)));

    for key in data.keys() {
        if UNSUPPORTED_CLAUDE_CAPABILITIES.contains(&key.as_str()) {
            unmapped.push(UnmappedField { field: key.clone(), kind: UnmappedFieldKind::UnsupportedCapability });
            diagnostics.push(json!({
                "path": package_path,
                "field": key,
                "code": "unsupported-host-capability",
                "sourceName": name,
                "message": format!("Capability '{key}' is not imported by CodePuppy"),
            }));
        } else if UNSUPPORTED_CLAUDE_SETTINGS.contains(&key.as_str()) {
            unmapped.push(UnmappedField { field: key.clone(), kind: UnmappedFieldKind::UnsupportedSetting });
            diagnostics.push(json!({
                "path": package_path,
                "field": key,
                "code": "unsupported-setting",
                "sourceName": name,
                "message": format!("Setting '{key}' is not imported by CodePuppy"),
            }));
        } else if !KNOWN_MARKDOWN_FIELDS.contains(&key.as_str()) {
            unmapped.push(UnmappedField { field: key.clone(), kind: UnmappedFieldKind::UnknownField });
            diagnostics.push(json!({
                "path": package_path,
                "field": key,
                "code": "unsupported-setting",
                "sourceName": name,
                "message": format!("Unknown field '{key}' is not imported by CodePuppy"),
            }));
        }
    }

    let invocation = build_invocation(&data, argument_syntax, &package_path, &mut diagnostics);

    let materialized_text =
        if strip_inline_mcp { render_sanitized_markdown(&data, markdown_body(text)) } else { text.to_owned() };
    let materialized_bytes = materialized_text.as_bytes().to_vec();

    let mut entry = json!({
        "kind": entry_kind,
        "id": format!("{entry_kind}:{package_path}"),
        "sourcePath": package_path,
        "sourceName": name,
        "instruction": parse_text_parts(&materialized_text, true),
        "invocation": invocation,
    });
    let has_display = if let Some(title) = string(&data, "title") {
        entry["display"] = json!({ "displayName": title });
        true
    } else {
        false
    };

    let item = finalize_markdown_package(PackagePayload {
        tool,
        identity,
        source_file,
        entry_key,
        name: &name,
        package_path: &package_path,
        bytes: materialized_bytes,
        entry,
        has_display,
        diagnostics,
        unmapped_fields: unmapped,
    })?;
    Ok((name, item))
}

/// Converts a Codex custom agent TOML table (from `~/.codex/agents/*.toml`,
/// `<project>/.codex/agents/*.toml`, or `[agents.<name>]` in `config.toml`) into a
/// single-entry `ConvertedPlugin` agent package.
pub(crate) fn convert_codex_agent_table(
    identity: &ForeignIdentity,
    source_file: &str,
    entry_key: &str,
    fallback_name: &str,
    fallback_description: Option<&str>,
    root_table: &BTreeMap<String, TomlValue>,
) -> Result<(String, ImportableItem), UnimportableReason> {
    // Official Codex subagents docs place fields at the top level of `<role>.toml`;
    // also support an optional `[agent]` subtable when top-level has no instructions.
    let table = if !root_table.contains_key("developer_instructions")
        && let Some(nested) = root_table.get("agent").and_then(TomlValue::as_table)
    {
        nested
    } else {
        root_table
    };

    let name = match table.get("name") {
        None => fallback_name.to_owned(),
        Some(value) => value
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or(UnimportableReason::InvalidField { field: "name" })?
            .to_owned(),
    };
    let description = match table.get("description") {
        None => fallback_description.map(str::to_owned),
        Some(value) => {
            Some(value.as_str().ok_or(UnimportableReason::InvalidField { field: "description" })?.to_owned())
        }
    };
    let instructions = match table.get("developer_instructions") {
        None => return Err(UnimportableReason::MissingInstructions),
        Some(value) => {
            let text = value.as_str().ok_or(UnimportableReason::InvalidField { field: "developer_instructions" })?;
            if text.trim().is_empty() {
                return Err(UnimportableReason::MissingInstructions);
            }
            text.to_owned()
        }
    };
    let model = match table.get("model") {
        None => None,
        Some(value) => Some(value.as_str().ok_or(UnimportableReason::InvalidField { field: "model" })?.to_owned()),
    };

    let mut unmapped = Vec::new();
    let effort = match table.get("model_reasoning_effort") {
        None => None,
        Some(value) => {
            let text = value.as_str().ok_or(UnimportableReason::InvalidField { field: "model_reasoning_effort" })?;
            if ["low", "medium", "high", "xhigh"].contains(&text) {
                Some(text.to_owned())
            } else {
                unmapped.push(UnmappedField {
                    field: String::from("model_reasoning_effort"),
                    kind: UnmappedFieldKind::UnsupportedSetting,
                });
                None
            }
        }
    };

    for key in table.keys() {
        if UNSUPPORTED_CODEX_AGENT_CAPABILITIES.contains(&key.as_str()) {
            unmapped.push(UnmappedField { field: key.clone(), kind: UnmappedFieldKind::UnsupportedCapability });
        } else if UNSUPPORTED_CODEX_AGENT_SETTINGS.contains(&key.as_str()) {
            unmapped.push(UnmappedField { field: key.clone(), kind: UnmappedFieldKind::UnsupportedSetting });
        } else if !KNOWN_CODEX_AGENT_FIELDS.contains(&key.as_str()) {
            unmapped.push(UnmappedField { field: key.clone(), kind: UnmappedFieldKind::UnknownField });
        }
    }

    let file_slug = safe_agent_slug(&name);
    let package_path = format!("agents/{file_slug}.md");

    let diagnostics: Vec<Value> = unmapped
        .iter()
        .map(|item| {
            let code = match item.kind {
                UnmappedFieldKind::UnsupportedCapability => "unsupported-host-capability",
                UnmappedFieldKind::UnsupportedSetting | UnmappedFieldKind::UnknownField => "unsupported-setting",
            };
            json!({
                "path": package_path,
                "field": item.field,
                "code": code,
                "sourceName": name,
                "message": format!("Field '{}' is not imported by CodePuppy", item.field),
            })
        })
        .collect();

    let markdown =
        render_codex_agent_markdown(&name, description.as_deref(), model.as_deref(), effort.as_deref(), &instructions);
    let mut invocation = json!({
        "fork": false,
        "userInvocable": true,
        "implicitInvocation": true,
        "allowedTools": [],
        "deniedTools": [],
        "arguments": [],
        "argumentSyntax": "literal",
        "paths": [],
        "preloadSkills": [],
    });
    if let Some(model) = model.as_deref().filter(|m| !m.is_empty() && *m != "inherit") {
        invocation["model"] = match model.split_once('/') {
            Some((provider, model_id)) => json!({ "providerID": provider, "modelID": model_id }),
            None => json!({ "alias": model }),
        };
    }
    if let Some(effort) = effort {
        invocation["effort"] = Value::String(effort);
    }

    let entry = json!({
        "kind": "agent",
        "id": format!("agent:{package_path}"),
        "sourcePath": package_path,
        "sourceName": name,
        "instruction": parse_text_parts(&markdown, true),
        "invocation": invocation,
    });

    let item = finalize_markdown_package(PackagePayload {
        tool: ForeignTool::Codex,
        identity,
        source_file,
        entry_key,
        name: &name,
        package_path: &package_path,
        bytes: markdown.into_bytes(),
        entry,
        has_display: false,
        diagnostics,
        unmapped_fields: unmapped,
    })?;
    Ok((name, item))
}

struct PackagePayload<'a> {
    tool: ForeignTool,
    identity: &'a ForeignIdentity,
    source_file: &'a str,
    entry_key: &'a str,
    name: &'a str,
    package_path: &'a str,
    bytes: Vec<u8>,
    entry: Value,
    has_display: bool,
    diagnostics: Vec<Value>,
    unmapped_fields: Vec<UnmappedField>,
}

fn finalize_markdown_package(payload: PackagePayload<'_>) -> Result<ImportableItem, UnimportableReason> {
    let PackagePayload {
        tool,
        identity,
        source_file,
        entry_key,
        name,
        package_path,
        bytes,
        entry,
        has_display,
        diagnostics,
        unmapped_fields,
    } = payload;
    let file_digest = Sha256Digest::hash_bytes(&bytes).to_hex();
    let tree = vec![json!({
        "kind": "file",
        "path": package_path,
        "mode": 0o644,
        "bytes": bytes.len(),
        "digest": format!("sha256:{file_digest}"),
    })];
    let archive = archive_tree(&tree).map_err(|_| UnimportableReason::InvalidPath)?;
    let tree_digest = package_content_digest(&archive);
    let (provider, ecosystem) = match tool {
        ForeignTool::ClaudeCode => (Provider::ClaudeCode, "claude"),
        ForeignTool::Codex => (Provider::Codex, "codex"),
    };
    let definition = json!({
        "schema": "codepuppy.plugin-package.v2",
        "id": identity.package_id_str(),
        "ownership": {
            "authored": source_file,
            "curated": false,
            "distributed": "third-party",
            "supportTier": "community",
        },
        "requires": { "kernelRevision": if has_display { TITLED_KERNEL } else { BASE_KERNEL } },
        "risk": { "hostCode": false },
        "provider": provider,
        "name": package_name(name),
        "source": {
            "kind": "folder",
            "locator": source_file,
            "ecosystem": ecosystem,
            "entryName": entry_key,
        },
        "materialization": "copy",
        "tree": tree,
        "treeDigest": format!("sha256:{}", tree_digest.digest().to_hex()),
        "entries": [entry],
        "secrets": [],
        "options": {},
        "defaults": {},
        "diagnostics": diagnostics,
    });
    let files = BTreeMap::from([(package_path.to_owned(), bytes)]);
    let plugin = ConvertedPlugin { definition, files };
    plugin.clone().accept().map_err(UnimportableReason::RejectedPackage)?;

    let content_fingerprint = compute_content_fingerprint(&canonical_json(&plugin.definition), &[]);
    Ok(ImportableItem { plugin, secrets: Vec::new(), env_references: Vec::new(), unmapped_fields, content_fingerprint })
}

fn build_invocation(data: &Map<String, Value>, syntax: &str, path: &str, diagnostics: &mut Vec<Value>) -> Value {
    let mut parse_rules = |field: &str, value: Option<&Value>| {
        let (rules, balanced) = parse_tool_rules(value);
        if !balanced {
            diagnostics.push(json!({
                "path": path,
                "field": field,
                "code": "invalid-definition",
                "message": "Tool rule has unbalanced syntax",
            }));
        }
        rules
    };
    let is_bool = |field: &str, expected: bool| data.get(field) == Some(&Value::Bool(expected));
    // Claude Code subagent docs use `disallowedTools` (camelCase); commands/skills use `disallowed-tools`.
    let denied_field = if data.contains_key("disallowed-tools") { "disallowed-tools" } else { "disallowedTools" };
    let mut invocation = json!({
        "fork": string(data, "context") == Some("fork"),
        "userInvocable": !is_bool("user-invocable", false),
        "implicitInvocation": !is_bool("disable-model-invocation", true) && !is_bool("allow_implicit_invocation", false),
        "allowedTools": parse_rules("allowed-tools", data.get("allowed-tools")),
        "deniedTools": parse_rules(denied_field, data.get(denied_field)),
        "arguments": string_list(data.get("arguments")),
        "argumentSyntax": syntax,
        "paths": string_list(data.get("paths")),
        "preloadSkills": string_list(data.get("skills")),
    });
    if data.contains_key("tools") {
        invocation["availableTools"] = Value::Array(parse_rules("tools", data.get("tools")));
    }
    if let Some(model) = string(data, "model").filter(|model| *model != "inherit" && !model.is_empty()) {
        invocation["model"] = match model.split_once('/') {
            Some((provider, model_id)) => json!({ "providerID": provider, "modelID": model_id }),
            None => json!({ "alias": model }),
        };
    }
    for (field, target) in [("agent", "agent"), ("argument-hint", "argumentHint")] {
        if let Some(text) = string(data, field) {
            invocation[target] = Value::from(text);
        }
    }
    for (field, known) in
        [("effort", &["low", "medium", "high", "xhigh", "max"][..]), ("memory", &["user", "project", "local"])]
    {
        if let Some(text) = string(data, field).filter(|text| known.contains(text)) {
            invocation[field] = Value::from(text);
        }
    }
    if let Some(turns) = data.get("maxTurns").and_then(Value::as_u64).filter(|turns| *turns > 0) {
        invocation["maxTurns"] = Value::from(turns);
    }
    if let Some(background) = data.get("background").filter(|background| background.is_boolean()) {
        invocation["background"] = background.clone();
    }
    invocation
}

fn string<'a>(data: &'a Map<String, Value>, field: &str) -> Option<&'a str> {
    data.get(field).and_then(Value::as_str)
}

fn string_list(value: Option<&Value>) -> Vec<Value> {
    match value {
        Some(Value::String(text)) => {
            text.split([',', ' ', '\t', '\n', '\r']).filter(|part| !part.is_empty()).map(Value::from).collect()
        }
        Some(Value::Array(items)) => items.iter().filter(|item| item.is_string()).cloned().collect(),
        _ => Vec::new(),
    }
}

fn parse_tool_rules(value: Option<&Value>) -> (Vec<Value>, bool) {
    let (mut rules, mut balanced) = (Vec::new(), true);
    let sources: Vec<&str> = match value {
        Some(Value::String(text)) => vec![text.as_str()],
        Some(Value::Array(items)) => items.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    let separates = |c: char| c.is_whitespace() || c == ',';
    for source in sources {
        let mut rest = source;
        loop {
            rest = rest.trim_start_matches(separates);
            if rest.is_empty() {
                break;
            }
            let (mut depth, mut quote, mut escaped, mut end) = (0_i32, None, false, rest.len());
            for (at, c) in rest.char_indices() {
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if let Some(open) = quote {
                    quote = Some(open).filter(|open| *open != c);
                } else if matches!(c, '\'' | '"') {
                    quote = Some(c);
                } else {
                    depth += i32::from(c == '(') - i32::from(c == ')');
                    if depth < 0 || (depth == 0 && separates(c)) {
                        end = at;
                        break;
                    }
                }
            }
            if depth != 0 || quote.is_some() || escaped {
                balanced = false;
                rest = rest.split_once(',').map_or("", |(_, rest)| rest);
                continue;
            }
            let (rule, after) = rest.split_at(end);
            rest = after.get(after.chars().next().map_or(0, char::len_utf8)..).unwrap_or_default();
            let (tool, pattern) = match rule.split_once('(') {
                Some((tool, pattern)) => (tool, pattern.strip_suffix(')').map(Some)),
                None => (rule, Some(None)),
            };
            match pattern.filter(|_| !tool.is_empty() && !tool.contains(|c: char| c == ')' || c.is_whitespace())) {
                Some(None) => rules.push(json!({ "tool": tool })),
                Some(Some(pattern)) => rules.push(json!({ "tool": tool, "pattern": pattern })),
                None => balanced = false,
            }
        }
    }
    (rules, balanced)
}

fn markdown_body(text: &str) -> &str {
    let Some(rest) = text.strip_prefix("---").filter(|r| !r.starts_with('-')) else {
        return text;
    };
    let Some(end) = rest.find("\n---") else {
        return text;
    };
    let after = rest.get(end + 4..).unwrap_or_default();
    after.strip_prefix("\r\n").or_else(|| after.strip_prefix('\n')).unwrap_or(after)
}

fn render_sanitized_markdown(data: &Map<String, Value>, body: &str) -> String {
    let mut lines = vec![String::from("---")];
    for (key, value) in data {
        if key == "mcpServers" || key == "hooks" {
            continue;
        }
        if let Some(rendered) = render_yaml_scalar_or_list(value) {
            lines.push(format!("{key}: {rendered}"));
        }
    }
    lines.push(String::from("---"));
    let mut out = lines.join("\n");
    out.push('\n');
    out.push_str(body);
    out
}

fn render_yaml_scalar_or_list(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(yaml_quote(s)),
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(n.to_string()),
        Value::Array(items) if items.iter().all(Value::is_string) => {
            let quoted: Vec<String> = items.iter().filter_map(Value::as_str).map(yaml_quote).collect();
            Some(format!("[{}]", quoted.join(", ")))
        }
        _ => None,
    }
}

fn render_codex_agent_markdown(
    name: &str,
    description: Option<&str>,
    model: Option<&str>,
    effort: Option<&str>,
    instructions: &str,
) -> String {
    let mut out = String::from("---\n");
    out.push_str(&format!("name: {}\n", yaml_quote(name)));
    if let Some(desc) = description.filter(|d| !d.is_empty()) {
        out.push_str(&format!("description: {}\n", yaml_quote(desc)));
    }
    if let Some(model) = model.filter(|m| !m.is_empty()) {
        out.push_str(&format!("model: {}\n", yaml_quote(model)));
    }
    if let Some(effort) = effort.filter(|e| !e.is_empty()) {
        out.push_str(&format!("effort: {}\n", yaml_quote(effort)));
    }
    out.push_str("---\n");
    out.push_str(instructions);
    if !instructions.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn yaml_quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn safe_agent_slug(name: &str) -> String {
    let slug = package_name(name);
    if check_kernel_path(&format!("agents/{slug}.md")).is_ok() {
        slug
    } else {
        let hash = Sha256Digest::hash_bytes(name.as_bytes()).to_hex();
        format!("agent-{}", hash.get(..12).unwrap_or(&hash))
    }
}
