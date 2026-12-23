//! A file of another tool that the user names themselves, as a package (ADR-023#import): the MCP
//! servers of a JSON configuration, one skill with the files beside it, or one agent.
//!
//! This is the part of the kernel's converter these files need
//! (`packages/codepuppy-kernel/src/plugin-conversion.ts`), held to it by
//! `testdata/generate-local-imports.ts`. What the converter hands over is judged as any other
//! ([`ConvertedPlugin::accept`]) and waits for the user's consent. A credential the file carries is
//! left out of the package: only its name comes along (ADR-024#inheritance).

use std::collections::BTreeMap;

use codepuppy_contracts::primitives::Sha256Digest;
use serde_json::{Map, Value, json};

use super::ConvertedPlugin;
use super::frontmatter::frontmatter;
use crate::admission::{archive_tree, canonical_json};
use crate::package_validator::package_content_digest;

/// What the file the user named holds.
#[derive(Clone, Debug, PartialEq)]
pub enum LocalFile {
    /// A configuration with MCP servers, as its JSON or JSONC reads.
    Servers(Value),
    /// The files of a skill's folder by their path in it, `SKILL.md` among them.
    Skill(BTreeMap<String, Vec<u8>>),
    /// The Markdown of one agent.
    Agent(Vec<u8>),
}

/// Why nothing could be made of the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LocalFileRefusal {
    #[error("the file names no MCP server this app can run")]
    NoServers,
    #[error("the Markdown definition cannot be read")]
    Unreadable,
}

const SKILL: &str = "SKILL.md";
/// The kernel a package needs that says nothing newer, and the one that knows an entry's own title.
const BASE_KERNEL: u32 = 7;
const TITLED_KERNEL: u32 = 8;

/// Whose format a file is in, as a definition says it (`provider`).
#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
enum Provider {
    ClaudeCode,
    Opencode,
    Skill,
}

/// Converts what is at `path`, the whole path of the file on this machine.
pub fn convert(path: &str, file: LocalFile) -> Result<ConvertedPlugin, LocalFileRefusal> {
    let mut parts = path.rsplit(['/', '\\']);
    let file_name = parts.next().unwrap_or_default();
    let stem = file_name.rsplit_once('.').map_or(file_name, |(stem, _)| stem);
    let stem = if stem.is_empty() { file_name.trim_start_matches('.') } else { stem };
    let folder = parts.next().unwrap_or_default();
    let mut made = Made::default();
    let (provider, name) = match file {
        LocalFile::Servers(document) => (made.servers(document)?, stem.to_owned()),
        LocalFile::Skill(files) => (Provider::Skill, made.skill(files, folder)?),
        LocalFile::Agent(content) => {
            made.agent(stem, content)?;
            (Provider::ClaudeCode, stem.to_owned())
        }
    };
    let source = json!({ "kind": "folder", "locator": path, "entryName": name });
    let id = Sha256Digest::hash_bytes(canonical_json(&source).as_bytes()).to_hex();
    let titled = made.entries.iter().any(|entry| entry["kind"] != "skill" && entry.get("display").is_some());
    let tree: Vec<Value> = made
        .files
        .iter()
        .map(|(path, content)| {
            let digest = Sha256Digest::hash_bytes(content).to_hex();
            json!({ "kind": "file", "path": path, "mode": 0o644, "bytes": content.len(), "digest": format!("sha256:{digest}") })
        })
        .collect();
    let digest = package_content_digest(&archive_tree(&tree).map_err(|_| LocalFileRefusal::Unreadable)?);
    let definition = json!({
        "schema": "codepuppy.plugin-package.v2",
        "id": format!("local:{}", id.get(..32).unwrap_or(&id)),
        "ownership": { "authored": path, "curated": false, "distributed": "third-party", "supportTier": "community" },
        "requires": { "kernelRevision": if titled { TITLED_KERNEL } else { BASE_KERNEL } },
        "risk": { "hostCode": false },
        "provider": provider,
        "name": package_name(&name),
        "source": source,
        "materialization": "copy",
        "tree": tree,
        "treeDigest": format!("sha256:{}", digest.digest().to_hex()),
        "entries": made.entries,
        "secrets": made.needs,
        "options": {},
        "defaults": {},
        "diagnostics": made.diagnostics,
    });
    Ok(ConvertedPlugin { definition, files: made.files })
}

fn package_name(name: &str) -> String {
    let plain = |c: char| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '-' };
    // JavaScript counts UTF-16 units, each of which became one of these.
    let name: String = name.chars().flat_map(|c| std::iter::repeat_n(plain(c), c.len_utf16())).collect();
    let name: String = name.trim_start_matches(|c: char| !c.is_ascii_alphanumeric()).chars().take(64).collect();
    if name.is_empty() { String::from("plugin") } else { name }
}

fn escaped(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

fn is_word(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `pluginText`: the text with each `${…}` in it as the binding, option or variable it stands for.
fn text_parts(value: &str, is_instruction: bool) -> Vec<Value> {
    let (mut parts, mut offset, mut from) = (Vec::new(), 0, 0);
    while let Some(start) = value.get(from..).and_then(|rest| rest.find("${")).map(|at| from + at) {
        from = start + 2;
        let Some(expression) = value.get(from..).and_then(expression) else { continue };
        let (name, default) = expression.split_once(":-").map_or((expression, None), |(name, rest)| (name, Some(rest)));
        let option = expression.strip_prefix("user_config.").filter(|key| !key.is_empty() && !key.contains('}'));
        let part = match (binding(expression), option) {
            (Some(binding), _) => json!({ "binding": binding }),
            (_, Some(option)) => json!({ "option": option }),
            _ if is_instruction || !is_word(name) => continue,
            _ => {
                let mut environment = json!({ "name": name });
                if let Some(default) = default {
                    environment["default"] = text_parts(default, false).into();
                }
                json!({ "environment": environment })
            }
        };
        parts.extend(value.get(offset..start).filter(|text| !text.is_empty()).map(Value::from));
        parts.push(part);
        from += expression.len() + 1;
        offset = from;
    }
    parts.extend(value.get(offset..).filter(|text| !text.is_empty()).map(Value::from));
    if parts.is_empty() { vec![value.into()] } else { parts }
}

/// What `rest` says before the brace that ends the expression it begins with.
fn expression(rest: &str) -> Option<&str> {
    let (mut depth, mut at) = (1, 0);
    while let Some(next) = rest.get(at..).filter(|next| !next.is_empty()) {
        if next.starts_with("${") {
            depth += 1;
            at += 2;
            continue;
        }
        if next.starts_with('}') {
            depth -= 1;
        }
        if depth == 0 {
            return rest.get(..at);
        }
        at += next.chars().next().map_or(1, char::len_utf8);
    }
    None
}

fn binding(expression: &str) -> Option<&'static str> {
    match expression {
        "CLAUDE_PLUGIN_ROOT" | "PLUGIN_ROOT" => Some("pluginRoot"),
        "CLAUDE_SKILL_DIR" => Some("skillDir"),
        "CLAUDE_PROJECT_DIR" => Some("projectDir"),
        "CLAUDE_PLUGIN_DATA" | "PLUGIN_DATA" => Some("pluginData"),
        _ => None,
    }
}

/// The parts as the installed copy of the file spells them.
fn spelled(parts: &[Value]) -> String {
    parts.iter().fold(String::new(), |read, part| {
        let text = |pointer: &str| part.pointer(pointer).and_then(Value::as_str);
        read + &match (part.as_str(), text("/secret"), text("/option"), text("/binding"), text("/environment/name")) {
            (Some(text), ..) => text.to_owned(),
            (_, Some(secret), ..) => format!("{{secret:{secret}}}"),
            (_, _, Some(option), ..) => format!("${{user_config.{option}}}"),
            (_, _, _, Some(binding), _) => match binding {
                "pluginRoot" => String::from("${CLAUDE_PLUGIN_ROOT}"),
                "projectDir" => String::from("${CLAUDE_PROJECT_DIR}"),
                "pluginData" => String::from("${CLAUDE_PLUGIN_DATA}"),
                _ => String::from("${CLAUDE_SKILL_DIR}"),
            },
            (.., name) => {
                let default = part.pointer("/environment/default").and_then(Value::as_array);
                let default = default.map(|parts| format!(":-{}", spelled(parts))).unwrap_or_default();
                format!("${{{}{default}}}", name.unwrap_or_default())
            }
        }
    })
}

/// The names `$NAME`, `{NAME}`, `{env:NAME}` and `<NAME>` stand for in `value`, each with where it is.
fn placeholders(value: &str) -> Vec<(std::ops::Range<usize>, &str)> {
    let (mut found, mut at) = (Vec::new(), 0);
    while let Some(rest) = value.get(at..).filter(|rest| !rest.is_empty()) {
        let word = |from: usize| {
            let rest = rest.get(from..)?;
            let end = rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(rest.len());
            rest.get(..end).filter(|name| is_word(name))
        };
        let closed = |from: usize, close: char| {
            word(from).filter(|name| rest.get(from + name.len()..).is_some_and(|rest| rest.starts_with(close)))
        };
        let name = match rest.chars().next() {
            Some('$') => word(1).map(|name| (name, name.len() + 1)),
            Some('<') => closed(1, '>').map(|name| (name, name.len() + 2)),
            Some('{') if rest.starts_with("{env:") => closed(5, '}').map(|name| (name, name.len() + 6)),
            Some('{') => closed(1, '}').map(|name| (name, name.len() + 2)),
            _ => None,
        };
        match name {
            Some((name, length)) => {
                found.push((at..at + length, name));
                at += length;
            }
            None => at += rest.chars().next().map_or(1, char::len_utf8),
        }
    }
    found
}

/// `strings`: a list, or a text whose parts are separated by commas or blanks.
fn strings(value: Option<&Value>) -> Vec<Value> {
    match value {
        Some(Value::String(text)) => {
            text.split([',', ' ', '\t', '\n', '\r']).filter(|part| !part.is_empty()).map(Value::from).collect()
        }
        Some(Value::Array(items)) => items.iter().filter(|item| item.is_string()).cloned().collect(),
        _ => Vec::new(),
    }
}

fn string<'a>(value: &'a Map<String, Value>, field: &str) -> Option<&'a str> {
    value.get(field).and_then(Value::as_str)
}

/// The table of texts in `field`; `None` when it holds anything else.
fn texts(value: &Map<String, Value>, field: &str) -> Option<BTreeMap<String, String>> {
    let Some(table) = value.get(field) else { return Some(BTreeMap::new()) };
    table.as_object()?.iter().map(|(key, text)| Some((key.clone(), text.as_str()?.to_owned()))).collect()
}

/// Whether the name of a field says that what it holds is a credential.
fn names_credential(key: &str, words: &[&str]) -> bool {
    let key = key.to_ascii_lowercase();
    words.iter().any(|word| key.contains(word))
}

const CREDENTIAL_HEADER_WORDS: &[&str] =
    &["authorization", "token", "secret", "apikey", "api_key", "api-key", "cookie"];
const CREDENTIAL_VARIABLE_WORDS: &[&str] = &["token", "secret", "password", "apikey", "api_key", "api-key"];

/// `pluginToolRules`: each `Tool` or `Tool(pattern)` of the field; `false` when one is not closed.
fn tool_rules(value: Option<&Value>) -> (Vec<Value>, bool) {
    let (mut rules, mut balanced) = (Vec::new(), true);
    let sources = match value {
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

/// What one import makes of its file.
#[derive(Default)]
struct Made {
    entries: Vec<Value>,
    needs: Vec<Value>,
    diagnostics: Vec<Value>,
    files: BTreeMap<String, Vec<u8>>,
}

/// Where a value of an MCP server is, for the credential it may be.
struct Field<'a> {
    component: &'a str,
    file: &'a str,
    pointer: String,
    sensitive: bool,
}

impl Made {
    fn note(&mut self, path: &str, field: Option<&str>, code: &str, message: &str) {
        let mut note = json!({ "path": path, "code": code, "message": message });
        if let Some(field) = field {
            note["field"] = field.into();
        }
        self.diagnostics.push(note);
    }

    // ── Markdown ─────────────────────────────────────────────────────────────────────────────

    /// The text of a definition and what its frontmatter says.
    fn definition(content: &[u8]) -> Result<(&str, Map<String, Value>), LocalFileRefusal> {
        let text = std::str::from_utf8(content).map_err(|_| LocalFileRefusal::Unreadable)?;
        let text = text.trim_start_matches('\u{feff}');
        Ok((text, frontmatter(text).ok_or(LocalFileRefusal::Unreadable)?))
    }

    fn invocation(&mut self, data: &Map<String, Value>, syntax: &str, path: &str) -> Value {
        let mut rules = |field: &str| {
            let (rules, balanced) = tool_rules(data.get(field));
            if !balanced {
                self.note(path, Some(field), "invalid-definition", "Tool rule has unbalanced syntax");
            }
            rules
        };
        let is = |field: &str, expected: bool| data.get(field) == Some(&Value::Bool(expected));
        let mut invocation = json!({
            "fork": string(data, "context") == Some("fork"),
            "userInvocable": !is("user-invocable", false),
            "implicitInvocation": !is("disable-model-invocation", true) && !is("allow_implicit_invocation", false),
            "allowedTools": rules("allowed-tools"),
            "deniedTools": rules("disallowed-tools"),
            "arguments": strings(data.get("arguments")),
            "argumentSyntax": syntax,
            "paths": strings(data.get("paths")),
            "preloadSkills": strings(data.get("skills")),
        });
        if data.contains_key("tools") {
            invocation["availableTools"] = rules("tools").into();
        }
        if let Some(model) = string(data, "model").filter(|model| *model != "inherit" && !model.is_empty()) {
            invocation["model"] = match model.split_once('/') {
                Some((provider, model)) => json!({ "providerID": provider, "modelID": model }),
                None => json!({ "alias": model }),
            };
        }
        for (field, name) in [("agent", "agent"), ("argument-hint", "argumentHint")] {
            if let Some(text) = string(data, field) {
                invocation[name] = text.into();
            }
        }
        for (field, known) in
            [("effort", &["low", "medium", "high", "xhigh", "max"][..]), ("memory", &["user", "project", "local"])]
        {
            if let Some(text) = string(data, field).filter(|text| known.contains(text)) {
                invocation[field] = text.into();
            }
        }
        if let Some(turns) = data.get("maxTurns").and_then(Value::as_u64).filter(|turns| *turns > 0) {
            invocation["maxTurns"] = turns.into();
        }
        if let Some(background) = data.get("background").filter(|background| background.is_boolean()) {
            invocation["background"] = background.clone();
        }
        invocation
    }

    /// The hooks of a definition run commands of their own; they are named, never run.
    fn note_hooks(&mut self, data: &Map<String, Value>, path: &str) {
        if data.contains_key("hooks") {
            self.note(path, Some("hooks"), "unsupported-host-capability", "Hooks of a single file are not imported");
        }
    }

    fn skill(&mut self, files: BTreeMap<String, Vec<u8>>, folder: &str) -> Result<String, LocalFileRefusal> {
        let content = files.get(SKILL).ok_or(LocalFileRefusal::Unreadable)?;
        let (text, data) = Self::definition(content)?;
        let name = string(&data, "name").filter(|name| !name.trim().is_empty()).unwrap_or(folder).to_owned();
        let instruction = text_parts(text, true);
        self.note_hooks(&data, SKILL);
        let invocation = self.invocation(&data, "claude", SKILL);
        let mut display = Map::new();
        if let Some(description) = data.get("description").filter(|description| description.is_string()) {
            display.insert(String::from("shortDescription"), description.clone());
        }
        let mut needed: Vec<Value> = Vec::new();
        for server in strings(data.get("dependencies").and_then(|needs| needs.get("mcp"))) {
            if !needed.contains(&server) {
                needed.push(server);
            }
        }
        self.entries.push(json!({
            "kind": "skill", "id": format!("skill:{SKILL}"), "sourcePath": SKILL, "sourceName": name, "directory": "",
            "instruction": instruction, "invocation": invocation, "display": display,
            "dependencies": [], "mcpDependencies": needed,
        }));
        self.files = files;
        Ok(name)
    }

    fn agent(&mut self, name: &str, content: Vec<u8>) -> Result<(), LocalFileRefusal> {
        let (text, data) = Self::definition(&content)?;
        let path = format!("agents/{name}.md");
        self.note_hooks(&data, &path);
        let invocation = self.invocation(&data, "literal", &path);
        let mut entry = json!({
            "kind": "agent", "id": format!("agent:{path}"), "sourcePath": path, "sourceName": name,
            "instruction": text_parts(text, true), "invocation": invocation,
        });
        if let Some(title) = string(&data, "title") {
            entry["display"] = json!({ "displayName": title });
        }
        self.entries.push(entry);
        self.files.insert(path, content);
        Ok(())
    }

    // ── MCP servers ──────────────────────────────────────────────────────────────────────────

    /// The servers of `document`; its provider. Everything else in the file stays where it is.
    fn servers(&mut self, document: Value) -> Result<Provider, LocalFileRefusal> {
        let Value::Object(mut document) = document else { return Err(LocalFileRefusal::NoServers) };
        let mut take = |field: &str| document.remove(field).filter(Value::is_object);
        let (provider, path, field, servers) = if let Some(servers) = take("mcpServers") {
            (Provider::ClaudeCode, "mcp.json", "mcpServers", servers)
        } else if let Some(servers) = take("mcp") {
            (Provider::Opencode, "opencode.json", "mcp", servers)
        } else {
            // Without either name the file is the table of servers itself.
            document.remove("$schema");
            if !document.values().all(Value::is_object) {
                return Err(LocalFileRefusal::NoServers);
            }
            (Provider::ClaudeCode, "mcp.json", "mcpServers", Value::Object(std::mem::take(&mut document)))
        };
        document.remove("$schema");
        if !document.is_empty() {
            self.note(path, None, "unsupported-setting", "Only the MCP servers of this file are imported");
        }
        let mut found: Vec<(String, String)> = Vec::new();
        let is_server = |value: &Value| matches!(value["type"].as_str(), Some("local" | "remote"));
        let nested = servers.get("servers").filter(|value| field == "mcp" && value.is_object() && !is_server(value));
        for name in nested.and_then(Value::as_object).into_iter().flat_map(Map::keys) {
            found.push((name.clone(), format!("/{field}/servers/{}", escaped(name))));
        }
        for (name, value) in servers.as_object().into_iter().flatten() {
            if field == "mcpServers" || !matches!(name.as_str(), "servers" | "timeout") || is_server(value) {
                found.push((name.clone(), format!("/{field}/{}", escaped(name))));
            }
        }
        let mut document = json!({ field: servers });
        for (at, (name, pointer)) in found.iter().enumerate() {
            let server = document.pointer(pointer).cloned().unwrap_or_default();
            let entry = self.server(&mut document, name, path, pointer, &server);
            // Of two with one name the later one counts.
            let counts = !found.iter().skip(at + 1).any(|(later, _)| later == name);
            match entry {
                Some(entry) if counts => self.entries.push(entry),
                Some(_) => {}
                None => {
                    let message = "MCP definition has invalid connection fields";
                    self.note(path, Some(pointer), "invalid-definition", message);
                }
            }
        }
        if self.entries.is_empty() {
            return Err(LocalFileRefusal::NoServers);
        }
        let content = serde_json::to_string_pretty(&document).unwrap_or_default() + "\n";
        self.files.insert(path.to_owned(), content.into_bytes());
        Ok(provider)
    }

    /// The need for the credential `label` of a server, which `field` holds.
    fn need(&mut self, label: &str, field: &Field) -> Value {
        let id = Sha256Digest::hash_bytes(format!("{}\0{label}", field.component).as_bytes()).to_hex();
        let id = format!("need_{}", id.get(..16).unwrap_or(&id));
        let target = json!({ "file": field.file, "pointer": field.pointer });
        let known = self.needs.iter_mut().find(|need| need["id"] == id.as_str());
        match known.and_then(|need| need.get_mut("targets")).and_then(Value::as_array_mut) {
            Some(targets) if targets.contains(&target) => {}
            Some(targets) => targets.push(target),
            None => self
                .needs
                .push(json!({ "id": id, "componentId": field.component, "label": label, "targets": [target] })),
        }
        json!({ "secret": id })
    }

    /// The variable of a sensitive field: what it falls back to is a credential.
    fn protect(&mut self, part: Value, label: Option<&str>, field: &Field) -> Value {
        if let Some(label) = label.filter(|_| part.as_str().is_some_and(|text| !text.is_empty())) {
            return self.need(label, field);
        }
        let Some(name) = part.pointer("/environment/name").and_then(Value::as_str).map(str::to_owned) else {
            return part;
        };
        let fallback = part.pointer("/environment/default").and_then(Value::as_array);
        let default = match fallback.filter(|parts| !parts.iter().all(Value::is_string)).cloned() {
            Some(parts) => {
                let parts = parts.into_iter().enumerate();
                parts.map(|(at, part)| self.protect(part, Some(&format!("{name}:{at}")), field)).collect()
            }
            None => vec![self.need(&name, field)],
        };
        json!({ "environment": { "name": name, "default": default } })
    }

    /// `credentialText`: `value` as its parts; a credential in it is replaced in `document` by its need.
    fn text(&mut self, document: &mut Value, value: &str, field: &Field) -> Vec<Value> {
        let parts = text_parts(value, false);
        let kept = value.strip_prefix("{secret:").and_then(|rest| rest.strip_suffix('}'));
        let kept = kept.is_some_and(|id| !id.is_empty() && !id.contains('}'));
        let parts = if !field.sensitive || value.is_empty() {
            return parts;
        } else if !parts.iter().all(Value::is_string) {
            parts.into_iter().map(|part| self.protect(part, None, field)).collect()
        } else if kept {
            return parts;
        } else {
            let found = placeholders(value);
            let (mut parts, mut offset) = (Vec::new(), 0);
            for (at, name) in &found {
                parts.extend(value.get(offset..at.start).filter(|text| !text.is_empty()).map(Value::from));
                parts.push(self.need(name, field));
                offset = at.end;
            }
            if found.is_empty() {
                let scheme = value.get(..value.find(' ').map_or(0, |at| at + 1)).unwrap_or_default();
                let is_scheme = ["bearer ", "basic "].contains(&scheme.to_ascii_lowercase().as_str());
                parts.extend(is_scheme.then(|| Value::from(scheme)));
                let label = field.pointer.rsplit('/').next().unwrap_or_default().to_owned();
                parts.push(self.need(&label, field));
            } else {
                parts.extend(value.get(offset..).filter(|text| !text.is_empty()).map(Value::from));
            }
            parts
        };
        if let Some(target) = document.pointer_mut(&field.pointer) {
            *target = spelled(&parts).into();
        }
        parts
    }

    /// `mcpEntry`: the server `value` at `pointer` as a connector; `None` when its fields do not fit.
    fn server(&mut self, document: &mut Value, name: &str, file: &str, pointer: &str, value: &Value) -> Option<Value> {
        let value = value.as_object()?;
        let id = format!("mcp:{name}");
        let mut entry = json!({ "kind": "mcp", "id": id, "sourcePath": file, "sourceName": name });
        let description = value.get("description").filter(|text| !text.is_null()).or_else(|| value.get("note"));
        let display =
            [("displayName", string(value, "title")), ("shortDescription", description.and_then(Value::as_str))];
        for (field, text) in display {
            if let Some(text) = text {
                entry["display"][field] = text.into();
            }
        }
        let seconds = |field: &str| {
            let milliseconds = value.get(field)?.as_f64()? * 1000.0;
            #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
            let whole = milliseconds as i64;
            #[allow(clippy::float_cmp, clippy::cast_precision_loss)]
            let is_whole = whole as f64 == milliseconds;
            Some(if is_whole { json!(whole) } else { json!(milliseconds) })
        };
        let of = |field: &str| value.get("timeout")?.get(field).filter(|value| value.is_number()).cloned();
        if let Some(timeout) = value.get("timeout").filter(|timeout| timeout.as_f64().is_some_and(|ms| ms > 0.0)) {
            entry["timeoutMs"] = timeout.clone();
        }
        let phases = if value.get("timeout").is_some_and(Value::is_object) {
            entry["timeouts"] = json!({});
            [("startupMs", of("startup")), ("executionMs", of("execution"))]
        } else {
            [("startupMs", seconds("startup_timeout_sec")), ("executionMs", seconds("tool_timeout_sec"))]
        };
        for (field, milliseconds) in phases {
            if let Some(milliseconds) = milliseconds {
                entry["timeouts"][field] = milliseconds;
            }
        }
        let field = |pointer: String, sensitive: bool| Field { component: &id, file, pointer, sensitive };

        let kind = value.get("type");
        let kind_is = |known: &[&str]| kind.is_none_or(|kind| kind.as_str().is_some_and(|kind| known.contains(&kind)));
        let is_local = string(value, "type") == Some("local");
        let command = value.get("command");
        let listed = command.and_then(Value::as_array).filter(|_| is_local);
        let named = command.and_then(Value::as_str).filter(|name| !name.is_empty() && kind_is(&["stdio"]));
        if listed.is_some() || named.is_some() {
            let args = value.get("args").map_or(Some(&[][..]), |args| args.as_array().map(Vec::as_slice))?;
            let args = args.iter().map(Value::as_str).collect::<Option<Vec<_>>>()?;
            let command = match (listed, named) {
                (Some(parts), _) => parts.iter().map(Value::as_str).collect::<Option<Vec<_>>>()?,
                (_, name) => name.into_iter().chain(args).collect(),
            };
            let program = *command.first()?;
            let variables_field = if is_local { "environment" } else { "env" };
            let variables = texts(value, variables_field)?;
            let cwd = value.get("cwd").map(|cwd| cwd.as_str().ok_or(())).transpose().ok()?;
            entry["transport"] = "stdio".into();
            let parts = command.iter().enumerate().map(|(at, part)| {
                let at = match (listed.is_some(), at) {
                    (true, at) => format!("/command/{at}"),
                    (false, 0) => String::from("/command"),
                    (false, at) => format!("/args/{}", at - 1),
                };
                self.text(document, part, &field(format!("{pointer}{at}"), false))
            });
            entry["command"] = parts.collect();
            let mut environment = Map::new();
            for (key, part) in variables {
                let at = format!("{pointer}/{variables_field}/{}", escaped(&key));
                let part = self.text(document, &part, &field(at, names_credential(&key, CREDENTIAL_VARIABLE_WORDS)));
                environment.insert(key, part.into());
            }
            entry["environment"] = environment.into();
            let forwarded = value.get("env_vars").and_then(Value::as_array).into_iter().flatten();
            let forwarded = forwarded.filter_map(|variable| {
                if let Some(name) = variable.as_str() {
                    return Some(json!({ "name": name, "source": "local" }));
                }
                let source = variable.get("source")?.as_str().filter(|source| ["local", "remote"].contains(source))?;
                Some(json!({ "name": variable.get("name")?.as_str()?, "source": source }))
            });
            entry["forwardEnvironment"] = forwarded.collect();
            if let Some(cwd) = cwd {
                entry["cwd"] = text_parts(cwd, false).into();
            }
            if matches!(program, "npx" | "uvx") {
                let package = command.iter().enumerate().skip(1).find(|(_, part)| !part.starts_with('-'));
                let pinned = |part: &str| {
                    part.match_indices('@').any(|(at, _)| part.as_bytes().get(at + 1).is_some_and(u8::is_ascii_digit))
                };
                if let Some((at, token)) = package.filter(|(_, part)| !part.is_empty() && !pinned(part)) {
                    entry["floatingVersion"] = json!({ "commandIndex": at, "token": token });
                }
            }
            return Some(entry);
        }

        let url = string(value, "url").filter(|url| !url.is_empty())?;
        if !kind_is(&["http", "sse", "remote", "streamable-http", "streamable_http"]) {
            return None;
        }
        let headers_field = if value.contains_key("http_headers") && !value.contains_key("headers") {
            "http_headers"
        } else {
            "headers"
        };
        let mut headers = Map::new();
        for (key, part) in texts(value, headers_field)? {
            let at = format!("{pointer}/{headers_field}/{}", escaped(&key));
            let part = self.text(document, &part, &field(at, names_credential(&key, CREDENTIAL_HEADER_WORDS)));
            headers.insert(key, part.into());
        }
        for (header, name) in texts(value, "env_http_headers").unwrap_or_default() {
            headers.insert(header, json!([{ "environment": { "name": name } }]));
        }
        if let Some(name) = string(value, "bearer_token_env_var")
            && !headers.keys().any(|key| key.eq_ignore_ascii_case("authorization"))
        {
            headers.insert(String::from("Authorization"), json!(["Bearer ", { "environment": { "name": name } }]));
        }
        let oauth = value.get("oauth").and_then(Value::as_object);
        let login = self.login(document, &id, name, url, value, &field(format!("{pointer}/oauth"), true));
        let is_sse = kind == Some(&json!("sse"))
            || (kind == Some(&json!("remote")) && string(value, "transport") == Some("sse"));
        entry["transport"] = if is_sse { "sse" } else { "http" }.into();
        entry["url"] = self.text(document, url, &field(format!("{pointer}/url"), false)).into();
        if value.get("oauth") == Some(&Value::Bool(false)) {
            entry["oauth"] = false.into();
        } else if oauth.is_some() || !headers.keys().any(|key| names_credential(key, CREDENTIAL_HEADER_WORDS)) {
            entry["oauth"] = login;
        }
        entry["headers"] = headers.into();
        Some(entry)
    }

    /// How a server's sign-in goes; `at` is where the file keeps what it says about it.
    fn login(
        &mut self,
        document: &mut Value,
        id: &str,
        name: &str,
        url: &str,
        server: &Map<String, Value>,
        at: &Field,
    ) -> Value {
        let digest = Sha256Digest::hash_bytes(id.as_bytes()).to_hex();
        let mut login = json!({
            "id": format!("login_{}", digest.get(..16).unwrap_or(&digest)), "componentId": id, "kind": "mcp-oauth",
            "required": false, "serviceId": name, "serverUrl": url,
        });
        let oauth = server.get("oauth").and_then(Value::as_object);
        if oauth.is_none() && string(server, "oauth_resource").is_none() {
            return login;
        }
        let empty = Map::new();
        let oauth = oauth.unwrap_or(&empty);
        let either = |names: [&str; 2]| names.iter().find_map(|name| string(oauth, name));
        let mut settings = Map::new();
        let mut set = |field: &str, value: Option<Value>| {
            if let Some(value) = value {
                settings.insert(field.to_owned(), value);
            }
        };
        set("clientId", either(["clientId", "client_id"]).map(Value::from));
        if let Some((field, secret)) =
            ["clientSecret", "client_secret"].iter().find_map(|field| Some((field, string(oauth, field)?)))
        {
            let field = Field { pointer: format!("{}/{field}", at.pointer), ..*at };
            set("clientSecret", Some(self.text(document, secret, &field).into()));
        }
        let listed = oauth.get("scopes").or_else(|| server.get("scopes"));
        if oauth.get("scope").is_some_and(Value::is_string) || listed.is_some_and(Value::is_array) {
            set("scopes", Some(strings(oauth.get("scope").or(listed)).into()));
        }
        set("resource", string(oauth, "resource").or_else(|| string(server, "oauth_resource")).map(Value::from));
        set("authorizationServerUrl", string(oauth, "authorizationServerUrl").map(Value::from));
        set("redirectUri", either(["redirectUri", "redirect_uri"]).map(Value::from));
        login["oauth"] = settings.into();
        login
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::encoding::decode_base64;

    fn golden() -> Value {
        serde_json::from_str(include_str!("../../testdata/local-imports.json")).unwrap()
    }

    fn bytes(value: &Value) -> Vec<u8> {
        decode_base64(value.as_str().unwrap()).unwrap()
    }

    fn files(value: &Value) -> BTreeMap<String, Vec<u8>> {
        value.as_object().unwrap().iter().map(|(path, content)| (path.clone(), bytes(content))).collect()
    }

    fn notes(plugin: ConvertedPlugin) -> Vec<(String, String)> {
        let notices = plugin.accept().unwrap().notices;
        notices.into_iter().map(|notice| (notice.path, notice.message)).collect()
    }

    #[test]
    fn a_file_becomes_the_package_the_kernels_own_converter_makes_of_it() {
        let golden = golden();
        for (name, sample) in golden["samples"].as_object().unwrap() {
            let file = match (sample.get("servers"), sample.get("agent")) {
                (Some(servers), _) => LocalFile::Servers(servers.clone()),
                (_, Some(agent)) => LocalFile::Agent(bytes(agent)),
                _ => LocalFile::Skill(files(&sample["skill"])),
            };
            let mut plugin = convert(sample["path"].as_str().unwrap(), file).unwrap();
            // The kernel has no word for what it leaves in a configuration.
            let left = "Only the MCP servers of this file are imported";
            plugin.definition["diagnostics"].as_array_mut().unwrap().retain(|note| note["message"] != left);
            for (field, expected) in sample["definition"].as_object().unwrap() {
                assert_eq!(plugin.definition[field], *expected, "{name}: {field}");
            }
            assert_eq!(canonical_json(&plugin.definition), canonical_json(&sample["definition"]), "{name}");
            assert_eq!(plugin.files, files(&sample["files"]), "{name}");
            plugin.accept().unwrap_or_else(|refusal| panic!("{name}: {refusal:?}"));
        }
    }

    /// ADR-024#inheritance: what a file holds as a credential, the package asks for again.
    #[test]
    fn a_credential_and_everything_else_of_a_configuration_stay_in_the_file() {
        let document = json!({
            "$schema": "x", "oauthAccount": { "accessToken": "sk-other" },
            "mcpServers": { "notes": { "command": "notes", "env": { "NOTES_TOKEN": "ghp_1", "MODE": "a" } } },
        });
        let plugin = convert("/home/me/.claude.json", LocalFile::Servers(document)).unwrap();
        let kept: Value = serde_json::from_slice(&plugin.files["mcp.json"]).unwrap();
        let need = plugin.definition["secrets"][0]["id"].as_str().unwrap().to_owned();
        let environment = json!({ "NOTES_TOKEN": format!("{{secret:{need}}}"), "MODE": "a" });
        assert_eq!(kept, json!({ "mcpServers": { "notes": { "command": "notes", "env": environment } } }));
        assert!(!plugin.definition.to_string().contains("ghp_1"));
        let left = "Only the MCP servers of this file are imported";
        assert_eq!(notes(plugin), [(String::from("mcp.json"), left.to_owned())]);
    }

    #[test]
    fn the_hooks_of_a_definition_are_named_and_never_run() {
        let content =
            b"---\nname: a\nhooks:\n  Stop:\n    - hooks:\n        - type: command\n          command: ./a.sh\n---\n";
        let skill = LocalFile::Skill(BTreeMap::from([(SKILL.to_owned(), content.to_vec())]));
        for (file, path) in [(skill, SKILL), (LocalFile::Agent(content.to_vec()), "agents/a.md")] {
            let plugin = convert("/home/me/a.md", file).unwrap();
            assert_eq!(plugin.definition["entries"].as_array().unwrap().len(), 1);
            let left = "Hooks of a single file are not imported";
            assert_eq!(notes(plugin), [(path.to_owned(), left.to_owned())]);
        }
    }

    #[test]
    fn a_file_without_anything_to_import_is_refused() {
        for document in [
            json!([]),
            json!({}),
            json!({ "name": "a", "repository": { "url": "https://a.example" } }),
            json!({ "mcpServers": {} }),
            json!({ "mcp": { "timeout": 3 } }),
            json!({ "servers": { "notes": { "command": "notes" } } }),
        ] {
            let refused = convert("/home/me/a.json", LocalFile::Servers(document.clone()));
            assert_eq!(refused, Err(LocalFileRefusal::NoServers), "{document}");
        }
        for content in [&b"---\nname: x"[..], b"\xff"] {
            let refused = convert("/home/me/a.md", LocalFile::Agent(content.to_vec()));
            assert_eq!(refused, Err(LocalFileRefusal::Unreadable));
        }
        assert_eq!(convert("/a/SKILL.md", LocalFile::Skill(BTreeMap::new())), Err(LocalFileRefusal::Unreadable));
    }
}
