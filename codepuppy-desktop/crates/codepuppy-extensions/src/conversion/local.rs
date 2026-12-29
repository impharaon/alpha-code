//! A file of another tool that the user names themselves, as a package (ADR-023#import): the MCP
//! servers of a JSON configuration, one skill with the files beside it, or one agent.
//!
//! This is the part of the kernel's converter these files need
//! (`packages/codepuppy-kernel/src/plugin-conversion.ts`), held to it by
//! `testdata/generate-local-imports.ts`. What the converter hands over is judged as any other
//! ([`ConvertedPlugin::accept`]) and waits for the user's consent. A credential the file carries is
//! left out of the package: only its name comes along (ADR-024#inheritance). The converter looks for one among
//! the variables and headers of a server only; those among its arguments are found here ([`arguments`]). And the id
//! under which one is asked for is by the server it goes to ([`receiver`]), where the converter's is by its name.

mod arguments;
mod fields;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use codepuppy_contracts::primitives::{Redacted, Sha256Digest};
use serde_json::{Map, Value, json};

pub(super) use self::arguments::is_credential_field;
pub(crate) use self::arguments::is_random;
use self::arguments::{Written, auth_scheme_len, only_refers, written_in_value, written_out};
pub use self::arguments::{is_credential, is_issued};
pub use self::fields::{FieldMatch, FieldUse, convert_with_fields};
use super::ConvertedPlugin;
use super::frontmatter::frontmatter;
use crate::admission::{archive_tree, canonical_json};
use crate::decoder::Provider;
use crate::package_validator::{check_kernel_path, package_content_digest};
use crate::receiver::receiver;

/// Opaque secret value parted from a local or foreign configuration at conversion time.
///
/// Intentionally implements neither [`fmt::Display`] nor `serde::Serialize` / `serde::Deserialize`;
/// [`fmt::Debug`] always writes `"[REDACTED]"`.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretValue(Redacted<String>);

impl SecretValue {
    pub(crate) fn new(value: Redacted<String>) -> Self {
        Self(value)
    }

    /// Hands the secret to the credential store as [`Redacted<String>`].
    pub fn into_redacted(self) -> Redacted<String> {
        self.0
    }

    /// Clones the secret as [`Redacted<String>`] for the credential store.
    pub fn to_redacted(&self) -> Redacted<String> {
        self.0.clone()
    }

    /// Explicit access for the credential-store writer only.
    pub fn expose_secret(&self) -> &str {
        self.0.expose_secret()
    }

    /// One-way SHA-256 digest of the secret bytes, used only to detect changes across scans.
    pub(crate) fn digest(&self) -> Sha256Digest {
        Sha256Digest::hash_bytes(self.0.expose_secret().as_bytes())
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

/// One credential parted out of a converted definition, paired with the `need_*` id that stands in
/// its place inside the converted package definition and files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractedSecret {
    pub need_id: String,
    pub label: String,
    pub value: SecretValue,
}

/// A converted package together with every literal credential parted out of the source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConvertedLocal {
    pub plugin: ConvertedPlugin,
    pub secrets: Vec<ExtractedSecret>,
}

/// Argument interpolation syntax of a slash command or custom prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandSyntax {
    Claude,
    Codex,
}

/// File name inside a folder that identifies a local skill package.
pub const LOCAL_SKILL_FILE: &str = "SKILL.md";
/// Maximum byte length of a single local import definition file (4 MiB).
pub const LOCAL_DEFINITION_MAX_BYTES: u64 = 4 * 1024 * 1024;
/// Maximum total byte length read from a local skill folder (32 MiB).
pub const LOCAL_SKILL_MAX_BYTES: u64 = 32 * 1024 * 1024;
/// Maximum number of files read from a local skill folder.
pub const LOCAL_SKILL_MAX_ENTRIES: usize = 1_000;

/// Entry file path and byte limit planned by the conversion domain for a user-supplied path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalReadPlan {
    pub entry: PathBuf,
    pub max_bytes: u64,
}

/// How the conversion domain classifies a local import file path before the host reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalImportKind {
    /// A `SKILL.md` file (or folder containing one): read the containing folder under the skill caps.
    Skill { max_entries: usize, max_bytes: u64 },
    /// Any other `.md` (case-insensitive) Markdown file: one standalone agent definition.
    Agent,
    /// Any other file: JSON/JSONC MCP server configuration.
    Servers,
}

/// Plans the file path and read byte cap for a user-chosen `path` (`is_dir` appends `SKILL.md`).
pub fn entry_plan(path: &Path, is_dir: bool) -> LocalReadPlan {
    let entry = if is_dir { path.join(LOCAL_SKILL_FILE) } else { path.to_path_buf() };
    LocalReadPlan { entry, max_bytes: LOCAL_DEFINITION_MAX_BYTES }
}

/// Classifies a resolved local import file path as a skill folder, an agent Markdown file, or an
/// MCP server configuration, returning the domain's read limits alongside the kind.
pub fn classify_import(path: &Path) -> LocalImportKind {
    if path.file_name().is_some_and(|name| name == LOCAL_SKILL_FILE) {
        LocalImportKind::Skill { max_entries: LOCAL_SKILL_MAX_ENTRIES, max_bytes: LOCAL_SKILL_MAX_BYTES }
    } else if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("md")) {
        LocalImportKind::Agent
    } else {
        LocalImportKind::Servers
    }
}

/// What the file the user named holds.
#[derive(Clone, Debug, PartialEq)]
pub enum LocalFile {
    /// A configuration with MCP servers, as its JSON or JSONC reads.
    Servers(Value),
    /// The files of a skill's folder by their path in it, `SKILL.md` among them.
    Skill {
        files: BTreeMap<String, Vec<u8>>,
        /// Those of them that can be run.
        programs: BTreeSet<String>,
    },
    /// The Markdown of one agent.
    Agent(Vec<u8>),
    /// The Markdown of one slash command or custom prompt.
    Command {
        content: Vec<u8>,
        syntax: CommandSyntax,
        /// Optional path relative to the commands folder (e.g. `"release/deploy.md"`).
        relative_path: Option<String>,
    },
}

/// Why nothing could be made of the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LocalFileRefusal {
    #[error("the file names no MCP server this app can run")]
    NoServers,
    #[error("the Markdown definition cannot be read")]
    Unreadable,
}

/// Specific reason why one MCP server entry could not be converted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ServerRefusal {
    UnsupportedTransport(String),
    MissingEndpoint,
    AmbiguousEndpoint,
    InvalidField(&'static str),
}

const SKILL: &str = "SKILL.md";
/// The kernel a package needs that says nothing newer, and the one that knows an entry's own title.
const BASE_KERNEL: u32 = 7;
const TITLED_KERNEL: u32 = 8;

/// Converts what is at `path`, the whole path of the file on this machine.
pub fn convert(path: &str, file: LocalFile) -> Result<ConvertedPlugin, LocalFileRefusal> {
    convert_with_secrets(path, file).map(|converted| converted.plugin)
}

/// Converts what is at `path`, returning both the package and every literal credential parted out
/// of it.
pub fn convert_with_secrets(path: &str, file: LocalFile) -> Result<ConvertedLocal, LocalFileRefusal> {
    convert_inner(path, file).map_err(|(refusal, _)| refusal)
}

/// Converts a single-server document through the same pipeline as [`convert_with_secrets`],
/// preserving the specific [`ServerRefusal`] when the server cannot be converted.
pub(crate) fn convert_server_with_secrets(
    path: &str,
    document: Value,
    fallback_field: &'static str,
) -> Result<ConvertedLocal, ServerRefusal> {
    convert_inner(path, LocalFile::Servers(document))
        .map_err(|(_, detail)| detail.unwrap_or(ServerRefusal::InvalidField(fallback_field)))
}

/// The connector `name` the user typed, as the package of their own it becomes. `server` says of it what a configuration
/// file would. What a variable or header holds that goes by one of `sealed` is a credential as it was typed, whatever it
/// looks like.
pub(crate) fn convert_own(
    name: &str,
    server: &Value,
    sealed: BTreeSet<String>,
) -> Result<ConvertedLocal, LocalFileRefusal> {
    let mut made = Made { sealed, ..Made::default() };
    let provider = made.servers(json!({ "mcpServers": { name: server } }))?;
    let origin = Origin {
        id: package_id("user", name),
        authored: "user",
        source: json!({ "kind": "created", "locator": name }),
    };
    made.package(provider, name, origin, &BTreeSet::new())
}

/// Where a package comes from.
pub(super) struct Origin<'a> {
    pub(super) id: String,
    pub(super) authored: &'a str,
    pub(super) source: Value,
}

/// The id of the package that is told apart by `what` among those of `kind`.
pub(crate) fn package_id(kind: &str, what: &str) -> String {
    let digest = Sha256Digest::hash_bytes(what.as_bytes()).to_hex();
    format!("{kind}:{}", digest.get(..32).unwrap_or(&digest))
}

fn convert_inner(path: &str, file: LocalFile) -> Result<ConvertedLocal, (LocalFileRefusal, Option<ServerRefusal>)> {
    let mut parts = path.rsplit(['/', '\\']);
    let file_name = parts.next().unwrap_or_default();
    let stem = file_name.rsplit_once('.').map_or(file_name, |(stem, _)| stem);
    let stem = if stem.is_empty() { file_name.trim_start_matches('.') } else { stem };
    let folder = parts.next().unwrap_or_default();
    let mut made = Made::default();
    let mut runs = BTreeSet::new();
    let (provider, name) = match file {
        LocalFile::Servers(document) => {
            let provider = made.servers(document).map_err(|r| (r, made.last_server_refusal.take()))?;
            (provider, stem.to_owned())
        }
        LocalFile::Skill { files, programs } => {
            runs = programs;
            (Provider::Skill, made.skill(files, folder).map_err(|r| (r, None))?)
        }
        LocalFile::Agent(content) => {
            made.agent(stem, content).map_err(|r| (r, None))?;
            (Provider::ClaudeCode, stem.to_owned())
        }
        LocalFile::Command { content, syntax, relative_path } => {
            let rel = relative_path.filter(|rel| !rel.is_empty()).unwrap_or_else(|| file_name.to_owned());
            let cmd_name = strip_md_ext(&rel, stem);
            made.command(&rel, &cmd_name, content, syntax).map_err(|r| (r, None))?;
            let provider = match syntax {
                CommandSyntax::Claude => Provider::ClaudeCode,
                CommandSyntax::Codex => Provider::Codex,
            };
            (provider, cmd_name)
        }
    };
    let source = json!({ "kind": "folder", "locator": path, "entryName": name });
    let origin = Origin { id: package_id("local", &canonical_json(&source)), authored: path, source };
    made.package(provider, &name, origin, &runs).map_err(|refusal| (refusal, None))
}

/// `files` as the definition of their package lists them, those of `runs` as programs, with the digest of all.
fn listed(files: &BTreeMap<String, Vec<u8>>, runs: &BTreeSet<String>) -> Option<(Vec<Value>, String)> {
    let nodes = files.iter().map(|(path, content)| {
        let digest = Sha256Digest::hash_bytes(content).to_hex();
        let mode = if runs.contains(path) { 0o755 } else { 0o644 };
        json!({ "kind": "file", "path": path, "mode": mode, "bytes": content.len(), "digest": format!("sha256:{digest}") })
    });
    let tree: Vec<Value> = nodes.collect();
    let digest = package_content_digest(&archive_tree(&tree).ok()?).digest().to_hex();
    Some((tree, format!("sha256:{digest}")))
}

fn strip_md_ext(rel: &str, fallback: &str) -> String {
    let lower = rel.to_ascii_lowercase();
    let stripped = if lower.ends_with(".md") { rel.get(..rel.len().saturating_sub(3)).unwrap_or(rel) } else { rel };
    if stripped.is_empty() { fallback.to_owned() } else { stripped.to_owned() }
}

pub(crate) fn package_name(name: &str) -> String {
    let plain = |c: char| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '-' };
    // JavaScript counts UTF-16 units, each of which became one of these.
    let name: String = name.chars().flat_map(|c| std::iter::repeat_n(plain(c), c.len_utf16())).collect();
    let name: String = name.trim_start_matches(|c: char| !c.is_ascii_alphanumeric()).chars().take(64).collect();
    if name.is_empty() { String::from("plugin") } else { name }
}

pub(super) fn escaped(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

fn is_word(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `pluginText`: the text with each `${…}` in it as the binding, option or variable it stands for.
pub(super) fn text_parts(value: &str, is_instruction: bool) -> Vec<Value> {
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
pub(super) fn spelled(parts: &[Value]) -> String {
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

/// `text` with each of `written` replaced by what `instead` says for it.
fn replaced(text: &str, written: &[Written], mut instead: impl FnMut(&Written) -> String) -> String {
    let (mut read, mut offset) = (String::new(), 0);
    for one in written {
        read += text.get(offset..one.at.start).unwrap_or_default();
        read += &instead(one);
        offset = one.at.end;
    }
    read + text.get(offset..).unwrap_or_default()
}

/// `parts` with each `\0n\0` in their texts as the `n`th of `needs`. No argument has that character itself.
fn with_needs(parts: Vec<Value>, needs: &[Value]) -> Vec<Value> {
    let parts = parts.into_iter().flat_map(|mut part| {
        if let Some(Value::Array(default)) = part.pointer_mut("/environment/default") {
            *default = with_needs(std::mem::take(default), needs);
        }
        let Some(text) = part.as_str() else { return vec![part] };
        let pieces = text.split('\0').enumerate().filter_map(|(at, piece)| match at % 2 {
            0 => (!piece.is_empty()).then(|| piece.into()),
            _ => needs.get(piece.parse::<usize>().ok()?).cloned(),
        });
        pieces.collect()
    });
    parts.collect()
}

/// Takes the credentials out of what `document` says at `pointer` of a server that cannot run: nobody is asked
/// for them.
pub(super) fn withhold(document: &mut Value, pointer: &str) {
    let Some(server) = document.pointer_mut(pointer) else { return };
    for field in ["command", "args"] {
        let Some(arguments) = server.get_mut(field).and_then(Value::as_array_mut) else { continue };
        let texts: Vec<String> = arguments.iter().map(|text| text.as_str().unwrap_or_default().to_owned()).collect();
        let written = written_out(&texts.iter().map(String::as_str).collect::<Vec<_>>());
        for ((argument, text), written) in arguments.iter_mut().zip(&texts).zip(&written) {
            if !written.is_empty() {
                *argument = replaced(text, written, |_| String::new()).into();
            }
        }
    }
    for field in ["env", "environment", "headers", "http_headers"] {
        let held = server.get_mut(field).and_then(Value::as_object_mut).into_iter().flatten();
        for (key, value) in held {
            let Some(text) = value.as_str() else { continue };
            if is_credential_field(key) {
                *value = "".into();
            } else {
                let written = written_in_value(text, key);
                if !written.is_empty() {
                    *value = replaced(text, &written, |_| String::new()).into();
                }
            }
        }
    }
    if let Some(url) = server.get_mut("url")
        && let Some(text) = url.as_str()
    {
        let written = written_in_value(text, "url");
        if !written.is_empty() {
            *url = replaced(text, &written, |_| String::new()).into();
        }
    }
    if let Some(oauth) = server.get_mut("oauth").and_then(Value::as_object_mut) {
        for field in ["clientSecret", "client_secret"] {
            if let Some(value) = oauth.get_mut(field).filter(|v| v.is_string()) {
                *value = "".into();
            }
        }
    }
}

/// `strings`: a list, or a text whose parts are separated by commas or blanks.
pub(super) fn strings(value: Option<&Value>) -> Vec<Value> {
    match value {
        Some(Value::String(text)) => {
            text.split([',', ' ', '\t', '\n', '\r']).filter(|part| !part.is_empty()).map(Value::from).collect()
        }
        Some(Value::Array(items)) => items.iter().filter(|item| item.is_string()).cloned().collect(),
        _ => Vec::new(),
    }
}

pub(super) fn string<'a>(value: &'a Map<String, Value>, field: &str) -> Option<&'a str> {
    value.get(field).and_then(Value::as_str)
}

/// The table of texts in `field`; `None` when it holds anything else.
fn texts(value: &Map<String, Value>, field: &str) -> Option<BTreeMap<String, String>> {
    let Some(table) = value.get(field) else { return Some(BTreeMap::new()) };
    table.as_object()?.iter().map(|(key, text)| Some((key.clone(), text.as_str()?.to_owned()))).collect()
}

fn check_remote_url_scheme(url: &str) -> Result<(), ServerRefusal> {
    let trimmed = url.trim();
    if trimmed.starts_with("${") || trimmed.starts_with('{') {
        return Ok(());
    }
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return Err(ServerRefusal::InvalidField("url"));
    };
    if rest.is_empty() {
        return Err(ServerRefusal::InvalidField("url"));
    }
    if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
        Ok(())
    } else {
        // Report only the scheme name, never the URL body or embedded credentials.
        Err(ServerRefusal::UnsupportedTransport(scheme.to_ascii_lowercase()))
    }
}

fn is_valid_callback_url(url: &str) -> bool {
    let Some((scheme, rest)) = url.trim().split_once("://") else {
        return false;
    };
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")) {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    !authority.is_empty() && !authority.contains('@')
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

fn render_sanitized_markdown(data: &Map<String, Value>, body: &str) -> String {
    let mut lines = vec![String::from("---")];
    for (key, value) in data {
        if key == "mcpServers" || key == "hooks" {
            continue;
        }
        let rendered = match value {
            Value::String(s) => Some(yaml_quote(s)),
            Value::Bool(b) => Some(b.to_string()),
            Value::Number(n) => Some(n.to_string()),
            Value::Array(items) if items.iter().all(Value::is_string) => {
                let quoted: Vec<String> = items.iter().filter_map(Value::as_str).map(yaml_quote).collect();
                Some(format!("[{}]", quoted.join(", ")))
            }
            _ => None,
        };
        if let Some(rendered) = rendered {
            lines.push(format!("{key}: {rendered}"));
        }
    }
    lines.push(String::from("---"));
    let mut out = lines.join("\n");
    out.push('\n');
    out.push_str(body);
    out
}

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

/// The model a definition names; none where it goes by the one that is in use.
pub(super) fn model_hint(name: &str) -> Option<Value> {
    match name.split_once('/') {
        _ if name.is_empty() || name == "inherit" => None,
        Some((provider, model)) => Some(json!({ "providerID": provider, "modelID": model })),
        None => Some(json!({ "alias": name })),
    }
}

/// What one import makes of its file.
#[derive(Default)]
pub(super) struct Made {
    pub(super) entries: Vec<Value>,
    pub(super) needs: Vec<Value>,
    pub(super) extracted: Vec<ExtractedSecret>,
    pub(super) diagnostics: Vec<Value>,
    pub(super) files: BTreeMap<String, Vec<u8>>,
    last_server_refusal: Option<ServerRefusal>,
    /// The [`receiver`] of what is asked for now.
    pub(super) receiver: String,
    asks_for_variables: bool,
    /// The variables and headers whose whole value is a credential, because the user said so.
    sealed: BTreeSet<String>,
    /// The variable or header that has a credential whatever it goes by, because the plugin says so.
    pub(super) key_place: Option<String>,
}

/// Where a value of an MCP server is, for the credential it may be.
pub(super) struct Field<'a> {
    pub(super) component: &'a str,
    pub(super) file: &'a str,
    pub(super) pointer: String,
    pub(super) sensitive: bool,
}

impl Made {
    /// Of a plugin. The user is asked for a variable that a credential is taken from: whoever wrote the plugin has not
    /// set it on this computer, as whoever wrote a configuration here may have.
    pub(super) fn of_plugin() -> Self {
        Self { asks_for_variables: true, ..Self::default() }
    }

    /// All of it as the package `name` from `origin`, with those of its files that `runs` names as programs.
    pub(super) fn package(
        self,
        provider: Provider,
        name: &str,
        origin: Origin<'_>,
        runs: &BTreeSet<String>,
    ) -> Result<ConvertedLocal, LocalFileRefusal> {
        let Origin { id, authored, source } = origin;
        let titled = self.entries.iter().any(|entry| entry["kind"] != "skill" && entry.get("display").is_some());
        let (tree, digest) = listed(&self.files, runs).ok_or(LocalFileRefusal::Unreadable)?;
        let definition = json!({
            "schema": "codepuppy.plugin-package.v2",
            "id": id,
            "ownership": {
                "authored": authored, "curated": false, "distributed": "third-party", "supportTier": "community",
            },
            "requires": { "kernelRevision": if titled { TITLED_KERNEL } else { BASE_KERNEL } },
            "risk": { "hostCode": false },
            "provider": provider,
            "name": package_name(name),
            "source": source,
            "materialization": "copy",
            "tree": tree,
            "treeDigest": digest,
            "entries": self.entries,
            "secrets": self.needs,
            "options": {},
            "defaults": {},
            "diagnostics": self.diagnostics,
        });
        Ok(ConvertedLocal { plugin: ConvertedPlugin { definition, files: self.files }, secrets: self.extracted })
    }

    pub(super) fn note(&mut self, path: &str, field: Option<&str>, code: &str, message: &str) {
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

    pub(super) fn invocation(&mut self, data: &Map<String, Value>, syntax: impl Into<Value>, path: &str) -> Value {
        let mut rules = |field: &str| {
            let (rules, balanced) = tool_rules(data.get(field));
            if !balanced {
                self.note(path, Some(field), "invalid-definition", "Tool rule has unbalanced syntax");
            }
            rules
        };
        let is = |field: &str, expected: bool| data.get(field) == Some(&Value::Bool(expected));
        // Claude Code subagent docs use `disallowedTools` (camelCase); commands/skills use `disallowed-tools`.
        let denied_field = if data.contains_key("disallowed-tools") { "disallowed-tools" } else { "disallowedTools" };
        let mut invocation = json!({
            "fork": string(data, "context") == Some("fork"),
            "userInvocable": !is("user-invocable", false),
            "implicitInvocation": !is("disable-model-invocation", true) && !is("allow_implicit_invocation", false),
            "allowedTools": rules("allowed-tools"),
            "deniedTools": rules(denied_field),
            "arguments": strings(data.get("arguments")),
            "argumentSyntax": syntax.into(),
            "paths": strings(data.get("paths")),
            "preloadSkills": strings(data.get("skills")),
        });
        if data.contains_key("tools") {
            invocation["availableTools"] = rules("tools").into();
        }
        if let Some(model) = string(data, "model").and_then(model_hint) {
            invocation["model"] = model;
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
        self.note_hooks(&data, SKILL);
        let entry = self.skill_entry(SKILL, &name, text, &data, "claude", &[]);
        self.entries.push(entry);
        self.files = files;
        Ok(name)
    }

    /// The skill `name` at `path`, whose text says `data` of itself, with the servers it `needs` by what lies beside it.
    pub(super) fn skill_entry(
        &mut self,
        path: &str,
        name: &str,
        text: &str,
        data: &Map<String, Value>,
        syntax: impl Into<Value>,
        needs: &[Value],
    ) -> Value {
        let mut display = Map::new();
        if let Some(description) = data.get("description").filter(|description| description.is_string()) {
            display.insert(String::from("shortDescription"), description.clone());
        }
        let named = needs.iter().filter_map(|need| need.get("value").cloned());
        let mut needed: Vec<Value> = Vec::new();
        for server in named.chain(strings(data.get("dependencies").and_then(|needs| needs.get("mcp")))) {
            if !needed.contains(&server) {
                needed.push(server);
            }
        }
        json!({
            "kind": "skill", "id": format!("skill:{path}"), "sourcePath": path, "sourceName": name,
            "directory": path.strip_suffix(SKILL).unwrap_or_default().trim_end_matches('/'),
            "instruction": text_parts(text, true), "invocation": self.invocation(data, syntax, path),
            "display": display, "dependencies": needs, "mcpDependencies": needed,
        })
    }

    fn agent(&mut self, name: &str, content: Vec<u8>) -> Result<(), LocalFileRefusal> {
        let path = format!("agents/{name}.md");
        self.markdown_entry("agent", &path, name, "literal", content)
    }

    fn command(
        &mut self,
        relative_path: &str,
        name: &str,
        content: Vec<u8>,
        syntax: CommandSyntax,
    ) -> Result<(), LocalFileRefusal> {
        let path = format!("commands/{relative_path}");
        let syntax = match syntax {
            CommandSyntax::Claude => "claude",
            CommandSyntax::Codex => "codex",
        };
        self.markdown_entry("command", &path, name, syntax, content)
    }

    fn markdown_entry(
        &mut self,
        kind: &str,
        path: &str,
        name: &str,
        syntax: &str,
        content: Vec<u8>,
    ) -> Result<(), LocalFileRefusal> {
        check_kernel_path(path).map_err(|_| LocalFileRefusal::Unreadable)?;
        let (text, data) = Self::definition(&content)?;
        if text.trim().is_empty() {
            return Err(LocalFileRefusal::Unreadable);
        }
        self.note_hooks(&data, path);
        let strip_sensitive_frontmatter = data.contains_key("hooks")
            || data
                .get("mcpServers")
                .is_some_and(|value| !value.as_array().is_some_and(|items| items.iter().all(Value::is_string)));
        if data.contains_key("mcpServers") {
            self.note(
                path,
                Some("mcpServers"),
                "unsupported-host-capability",
                "Inline MCP servers of a single file are not imported",
            );
        }
        let invocation = self.invocation(&data, syntax, path);
        let (instruction, bytes) = if strip_sensitive_frontmatter {
            let sanitized = render_sanitized_markdown(&data, markdown_body(text));
            (text_parts(&sanitized, true), sanitized.into_bytes())
        } else {
            (text_parts(text, true), content)
        };
        let mut entry = json!({
            "kind": kind, "id": format!("{kind}:{path}"), "sourcePath": path, "sourceName": name,
            "instruction": instruction, "invocation": invocation,
        });
        if let Some(title) = string(&data, "title") {
            entry["display"] = json!({ "displayName": title });
        }
        self.entries.push(entry);
        self.files.insert(path.to_owned(), bytes);
        Ok(())
    }

    // ── MCP servers ──────────────────────────────────────────────────────────────────────────

    /// The servers of `document`; its provider. Everything else in the file stays where it is.
    fn servers(&mut self, document: Value) -> Result<Provider, LocalFileRefusal> {
        let Value::Object(mut document) = document else { return Err(LocalFileRefusal::NoServers) };
        let mut take = |field: &str| document.remove(field).filter(Value::is_object);
        let (provider, path, field, servers) = if let Some(servers) = take("mcpServers") {
            (Provider::ClaudeCode, "mcp.json", "mcpServers", servers)
        } else if let Some(servers) = take("mcp_servers") {
            (Provider::Codex, "mcp.json", "mcp_servers", servers)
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
            if matches!(field, "mcpServers" | "mcp_servers")
                || !matches!(name.as_str(), "servers" | "timeout")
                || is_server(value)
            {
                found.push((name.clone(), format!("/{field}/{}", escaped(name))));
            }
        }
        let mut document = json!({ field: servers });
        let mut aside = document.clone();
        for (at, (name, pointer)) in found.iter().enumerate() {
            let server = document.pointer(pointer).cloned().unwrap_or_default();
            // What it asks for is for what is started or reached of it in the end, which its own conversion says.
            let made = Self::default().server(&mut aside, name, path, pointer, field, &server);
            self.receiver = made.as_ref().map(receiver).unwrap_or_default();
            let entry = self.server(&mut document, name, path, pointer, field, &server);
            // Of two with one name the later one counts.
            let counts = !found.iter().skip(at + 1).any(|(later, _)| later == name);
            match entry {
                Ok(entry) if counts => self.entries.push(entry),
                Ok(_) => {}
                Err(refusal) => {
                    self.last_server_refusal = Some(refusal);
                    withhold(&mut document, pointer);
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

    /// The need for the credential `label` of a server, which `field` holds. What the user enters for it is kept under
    /// its id and given to whoever has that, so another server under the same name has another one.
    pub(super) fn need(&mut self, label: &str, field: &Field, raw_value: Option<Redacted<String>>) -> Value {
        let id = format!("{}\0{}\0{label}", field.component, self.receiver);
        let id = Sha256Digest::hash_bytes(id.as_bytes()).to_hex();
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
        if let Some(value) = raw_value
            && !self.extracted.iter().any(|item| item.need_id == id)
        {
            self.extracted.push(ExtractedSecret {
                need_id: id.clone(),
                label: label.to_owned(),
                value: SecretValue::new(value),
            });
        }
        json!({ "secret": id })
    }

    /// Allocates a label distinct from any previously asked credential with a different value,
    /// then records both the package `SecretNeed` and the parted `ExtractedSecret`.
    fn need_unique(
        &mut self,
        base_label: &str,
        field: &Field,
        raw_value: Redacted<String>,
        asked: &mut BTreeMap<String, Sha256Digest>,
    ) -> Value {
        let digest = Sha256Digest::hash_bytes(raw_value.expose_secret().as_bytes());
        let labels = (2..).map(|count| format!("{base_label} {count}"));
        let is_free = |candidate: &String| asked.get(candidate).is_none_or(|held| *held == digest);
        let label = std::iter::once(base_label.to_owned()).chain(labels).find(is_free).unwrap_or_default();
        asked.insert(label.clone(), digest);
        self.need(&label, field, Some(raw_value))
    }

    /// The variable of a sensitive field: a bare `${NAME}` stays a reference, which a plugin has the user asked for
    /// too, while any fallback literal is parted into its own credential need (separated by value when two fallbacks
    /// share a variable).
    fn protect(
        &mut self,
        part: Value,
        label: Option<&str>,
        field: &Field,
        asked: &mut BTreeMap<String, Sha256Digest>,
    ) -> Value {
        if let Some(label) = label
            && let Some(text) = part.as_str().filter(|text| !text.is_empty())
        {
            return self.need_unique(label, field, Redacted::new(text.to_owned()), asked);
        }
        let Some(name) = part.pointer("/environment/name").and_then(Value::as_str).map(str::to_owned) else {
            return part;
        };
        let Some(fallback) = part.pointer("/environment/default").and_then(Value::as_array).cloned() else {
            let asked_for = self.asks_for_variables.then(|| self.need(&name, field, None));
            return match asked_for {
                Some(need) => json!({ "environment": { "name": name, "default": [need] } }),
                None => json!({ "environment": { "name": name } }),
            };
        };
        let default = if fallback.iter().all(Value::is_string) {
            let literal: String = fallback.iter().filter_map(Value::as_str).collect();
            if literal.is_empty() {
                vec![Value::from("")]
            } else {
                vec![self.need_unique(&name, field, Redacted::new(literal), asked)]
            }
        } else {
            fallback
                .into_iter()
                .enumerate()
                .map(|(at, part)| self.protect(part, Some(&format!("{name}:{at}")), field, asked))
                .collect()
        };
        json!({ "environment": { "name": name, "default": default } })
    }

    /// `value` as its parts; a credential in it is replaced in `document` by its need.
    fn text(
        &mut self,
        document: &mut Value,
        value: &str,
        field: &Field,
        asked: &mut BTreeMap<String, Sha256Digest>,
    ) -> Vec<Value> {
        let label = field.pointer.rsplit('/').next().unwrap_or_default().to_owned();
        let Some(parts) = self.credentials_in(value, &label, field, asked) else { return text_parts(value, false) };
        if let Some(target) = document.pointer_mut(&field.pointer) {
            *target = spelled(&parts).into();
        }
        parts
    }

    /// `credentialText`: `value`, which goes by `label`, as its parts with a need for each credential in it; `None` when
    /// it has none.
    ///
    /// A placeholder is only a value that refers and nothing else (or a known auth scheme prefix
    /// before it, e.g. `Bearer ${TOKEN}`); any password containing `$word`, `<word>`, `{word}`, or
    /// `${word}` alongside literal text is parted as one whole secret.
    pub(super) fn credentials_in(
        &mut self,
        value: &str,
        label: &str,
        field: &Field,
        asked: &mut BTreeMap<String, Sha256Digest>,
    ) -> Option<Vec<Value>> {
        let kept = value.strip_prefix("{secret:").and_then(|rest| rest.strip_suffix('}'));
        let kept = kept.is_some_and(|id| !id.is_empty() && !id.contains('}'));
        if value.is_empty() || kept {
            return None;
        }
        if !field.sensitive {
            let written = written_in_value(value, label);
            return (!written.is_empty()).then(|| self.parted(value, &written, asked, field));
        }
        let scheme_len = auth_scheme_len(value);
        let (scheme, rest) = value.split_at(scheme_len);
        let rest_parts = text_parts(rest, false);
        let has_structured_ref = !rest_parts.iter().all(Value::is_string);
        let has_outer_literal =
            rest_parts.iter().filter_map(Value::as_str).any(|text| text.chars().any(char::is_alphanumeric));
        let mut parts = Vec::new();
        if has_structured_ref && (!has_outer_literal || self.asks_for_variables) {
            if !scheme.is_empty() {
                parts.push(Value::from(scheme));
            }
            for part in rest_parts {
                parts.push(self.protect(part, None, field, asked));
            }
        } else if !has_structured_ref && only_refers(rest) {
            let found = placeholders(rest);
            if !found.is_empty() {
                if !scheme.is_empty() {
                    parts.push(Value::from(scheme));
                }
                let mut offset = 0;
                for (at, name) in &found {
                    parts.extend(rest.get(offset..at.start).filter(|text| !text.is_empty()).map(Value::from));
                    parts.push(self.need(name, field, None));
                    offset = at.end;
                }
                parts.extend(rest.get(offset..).filter(|text| !text.is_empty()).map(Value::from));
            } else {
                if !scheme.is_empty() {
                    parts.push(Value::from(scheme));
                }
                if !rest.is_empty() {
                    parts.push(self.need_unique(label, field, Redacted::new(rest.to_owned()), asked));
                }
            }
        } else {
            if !scheme.is_empty() {
                parts.push(Value::from(scheme));
            }
            if !rest.is_empty() {
                parts.push(self.need_unique(label, field, Redacted::new(rest.to_owned()), asked));
            }
        }
        Some(parts)
    }

    fn has_a_key(&self, name: &str) -> bool {
        is_credential_field(name) || self.key_place.as_deref() == Some(name)
    }

    /// What the variable or header `key` holds, as its parts.
    fn value(
        &mut self,
        document: &mut Value,
        key: &str,
        text: &str,
        field: &Field,
        asked: &mut BTreeMap<String, Sha256Digest>,
    ) -> Vec<Value> {
        if text.is_empty() || !self.sealed.contains(key) {
            return self.text(document, text, field, asked);
        }
        vec![self.need_unique(key, field, Redacted::new(text.to_owned()), asked)]
    }

    /// The part `text` of a command as its own parts; the credentials `written` out in it are replaced in `document`
    /// by their needs. `asked` are those the server is asked for already, by what they are asked for as.
    fn argument(
        &mut self,
        document: &mut Value,
        text: &str,
        written: &[Written],
        asked: &mut BTreeMap<String, Sha256Digest>,
        field: &Field,
    ) -> Vec<Value> {
        if written.is_empty() {
            return text_parts(text, false);
        }
        let parts = self.parted(text, written, asked, field);
        if let Some(target) = document.pointer_mut(&field.pointer) {
            *target = spelled(&parts).into();
        }
        parts
    }

    /// `text` as its parts, with a need in the place of each credential `written` out in it.
    fn parted(
        &mut self,
        text: &str,
        written: &[Written],
        asked: &mut BTreeMap<String, Sha256Digest>,
        field: &Field,
    ) -> Vec<Value> {
        let mut needs = Vec::new();
        let marked = replaced(text, written, |Written { at, label }| {
            let credential = text.get(at.clone()).unwrap_or_default();
            needs.push(self.need_unique(label, field, Redacted::new(credential.to_owned()), asked));
            format!("\0{}\0", needs.len() - 1)
        });
        with_needs(text_parts(&marked, false), &needs)
    }

    /// `mcpEntry`: the server `value` at `pointer` as a connector, or the typed reason it cannot run.
    ///
    /// Rebuilds the server object stored in `document` at `pointer` solely from the chosen
    /// transport's validated and parted fields so raw or unused source fields never reach `mcp.json`.
    pub(super) fn server(
        &mut self,
        document: &mut Value,
        name: &str,
        file: &str,
        pointer: &str,
        container_field: &'static str,
        value: &Value,
    ) -> Result<Value, ServerRefusal> {
        let value = value.as_object().ok_or(ServerRefusal::InvalidField(container_field))?;
        let kind_field = if value.contains_key("type") { "type" } else { "transport" };
        if value.get("type").is_some_and(|v| !v.is_string()) || value.get("transport").is_some_and(|v| !v.is_string()) {
            return Err(ServerRefusal::InvalidField(kind_field));
        }
        let kind = value.get("type").or_else(|| value.get("transport"));
        if let Some(k) = kind.and_then(Value::as_str)
            && !matches!(k, "stdio" | "local" | "remote" | "http" | "sse" | "streamable-http" | "streamable_http")
        {
            return Err(ServerRefusal::UnsupportedTransport(k.to_owned()));
        }
        let has_command = value.get("command").is_some_and(|v| {
            v.as_str().is_some_and(|s| !s.trim().is_empty()) || v.as_array().is_some_and(|items| !items.is_empty())
        });
        let has_url = value.get("url").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty());
        match (has_command, has_url) {
            (true, true) => return Err(ServerRefusal::AmbiguousEndpoint),
            (false, false) => {
                if value.contains_key("command") {
                    return Err(ServerRefusal::InvalidField("command"));
                }
                if value.contains_key("url") {
                    return Err(ServerRefusal::InvalidField("url"));
                }
                return Err(ServerRefusal::MissingEndpoint);
            }
            _ => {}
        }
        let id = format!("mcp:{name}");
        let mut entry = json!({ "kind": "mcp", "id": id, "sourcePath": file, "sourceName": name });
        let mut clean = Map::new();
        for key in ["type", "title", "description", "note"] {
            if let Some(text) = string(value, key) {
                clean.insert(key.to_owned(), Value::from(text));
            }
        }
        if let Some(enabled) = value.get("enabled").and_then(Value::as_bool) {
            clean.insert(String::from("enabled"), Value::Bool(enabled));
        }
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
        let positive_ms = |field: &str| value.get(field).filter(|v| v.as_f64().is_some_and(|ms| ms > 0.0)).cloned();
        let of = |field: &str| value.get("timeout")?.get(field).filter(|value| value.is_number()).cloned();
        if let Some(timeout) = value.get("timeout").filter(|timeout| timeout.as_f64().is_some_and(|ms| ms > 0.0)) {
            entry["timeoutMs"] = timeout.clone();
            clean.insert(String::from("timeout"), timeout.clone());
        }
        let phases = if value.get("timeout").is_some_and(Value::is_object) {
            entry["timeouts"] = json!({});
            let mut clean_timeout = Map::new();
            for sub in ["startup", "execution"] {
                if let Some(v) = of(sub) {
                    clean_timeout.insert(sub.to_owned(), v);
                }
            }
            clean.insert(String::from("timeout"), Value::Object(clean_timeout));
            [("startupMs", of("startup")), ("executionMs", of("execution"))]
        } else {
            for key in ["startup_timeout_sec", "startup_timeout_ms", "tool_timeout_sec"] {
                if let Some(v) = value.get(key).filter(|v| v.is_number()) {
                    clean.insert(key.to_owned(), v.clone());
                }
            }
            [
                ("startupMs", seconds("startup_timeout_sec").or_else(|| positive_ms("startup_timeout_ms"))),
                ("executionMs", seconds("tool_timeout_sec")),
            ]
        };
        for (field, milliseconds) in phases {
            if let Some(milliseconds) = milliseconds {
                entry["timeouts"][field] = milliseconds;
            }
        }
        let field = |pointer: String, sensitive: bool| Field { component: &id, file, pointer, sensitive };

        let kind_is = |known: &[&str]| kind.is_none_or(|kind| kind.as_str().is_some_and(|kind| known.contains(&kind)));
        let is_local = string(value, "type") == Some("local");
        if has_command {
            let command = value.get("command").ok_or(ServerRefusal::InvalidField("command"))?;
            let listed = command.as_array().filter(|_| is_local);
            let named = command.as_str().filter(|name| !name.is_empty());
            if !is_local && !kind_is(&["stdio"]) {
                return Err(ServerRefusal::InvalidField(kind_field));
            }
            if listed.is_none() && named.is_none() {
                return Err(ServerRefusal::InvalidField("command"));
            }
            let args = value
                .get("args")
                .map_or(Some(&[][..]), |args| args.as_array().map(Vec::as_slice))
                .ok_or(ServerRefusal::InvalidField("args"))?;
            let args = args
                .iter()
                .map(Value::as_str)
                .collect::<Option<Vec<_>>>()
                .ok_or(ServerRefusal::InvalidField("args"))?;
            let command = match (listed, named) {
                (Some(parts), _) => parts
                    .iter()
                    .map(Value::as_str)
                    .collect::<Option<Vec<_>>>()
                    .ok_or(ServerRefusal::InvalidField("command"))?,
                (_, name) => name.into_iter().chain(args).collect(),
            };
            let program = *command.first().ok_or(ServerRefusal::InvalidField("command"))?;
            let variables_field = if is_local { "environment" } else { "env" };
            let variables = texts(value, variables_field).ok_or(ServerRefusal::InvalidField(variables_field))?;
            let cwd = value.get("cwd").map(|cwd| cwd.as_str().ok_or(ServerRefusal::InvalidField("cwd"))).transpose()?;
            entry["transport"] = "stdio".into();
            let written = written_out(&command);
            let mut asked: BTreeMap<String, Sha256Digest> = BTreeMap::new();
            let parts: Vec<Vec<Value>> = command
                .iter()
                .zip(&written)
                .enumerate()
                .map(|(at, (part, written))| {
                    let at = match (listed.is_some(), at) {
                        (true, at) => format!("/command/{at}"),
                        (false, 0) => String::from("/command"),
                        (false, at) => format!("/args/{}", at - 1),
                    };
                    self.argument(document, part, written, &mut asked, &field(format!("{pointer}{at}"), false))
                })
                .collect();
            if listed.is_some() {
                clean.insert(String::from("command"), parts.iter().map(|p| Value::from(spelled(p))).collect());
            } else {
                if let Some(first) = parts.first() {
                    clean.insert(String::from("command"), Value::from(spelled(first)));
                }
                if value.contains_key("args") {
                    clean.insert(String::from("args"), parts.iter().skip(1).map(|p| Value::from(spelled(p))).collect());
                }
            }
            entry["command"] = parts.into_iter().map(Value::Array).collect();
            let mut environment = Map::new();
            let mut clean_env = Map::new();
            for (key, part) in variables {
                let at = format!("{pointer}/{variables_field}/{}", escaped(&key));
                let part = self.value(document, &key, &part, &field(at, self.has_a_key(&key)), &mut asked);
                clean_env.insert(key.clone(), Value::from(spelled(&part)));
                environment.insert(key, part.into());
            }
            if value.contains_key(variables_field) {
                clean.insert(variables_field.to_owned(), Value::Object(clean_env));
            }
            entry["environment"] = environment.into();
            if let Some(raw_env_vars) = value.get("env_vars").and_then(Value::as_array) {
                clean.insert(String::from("env_vars"), Value::Array(raw_env_vars.clone()));
            }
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
                clean.insert(String::from("cwd"), Value::from(cwd));
            }
            if matches!(program, "npx" | "uvx") {
                // A credential is no name of a package, and is not told.
                let named = command.iter().enumerate().skip(1).zip(written.iter().skip(1));
                let mut named = named.filter(|(_, written)| written.is_empty()).map(|(part, _)| part);
                let package = named.find(|(_, part)| !part.starts_with('-'));
                let pinned = |part: &str| {
                    part.match_indices('@').any(|(at, _)| part.as_bytes().get(at + 1).is_some_and(u8::is_ascii_digit))
                };
                if let Some((at, token)) = package.filter(|(_, part)| !part.is_empty() && !pinned(part)) {
                    entry["floatingVersion"] = json!({ "commandIndex": at, "token": token });
                }
            }
            if let Some(target) = document.pointer_mut(pointer) {
                *target = Value::Object(clean);
            }
            return Ok(entry);
        }

        if !kind_is(&["http", "sse", "remote", "streamable-http", "streamable_http"]) {
            return Err(ServerRefusal::InvalidField(kind_field));
        }
        if let Some(transport) = string(value, "transport") {
            clean.insert(String::from("transport"), Value::from(transport));
        }
        let url =
            string(value, "url").filter(|url| !url.trim().is_empty()).ok_or(ServerRefusal::InvalidField("url"))?;
        check_remote_url_scheme(url)?;
        if value.get("oauth").is_some_and(|v| *v != Value::Bool(false) && !v.is_object()) {
            return Err(ServerRefusal::InvalidField("oauth"));
        }
        let env_headers = texts(value, "env_http_headers").ok_or(ServerRefusal::InvalidField("env_http_headers"))?;
        if env_headers.values().any(|var| var.trim().is_empty()) {
            return Err(ServerRefusal::InvalidField("env_http_headers"));
        }
        let bearer_env = match value.get("bearer_token_env_var") {
            None => None,
            Some(v) => Some(
                v.as_str()
                    .filter(|s| !s.trim().is_empty())
                    .ok_or(ServerRefusal::InvalidField("bearer_token_env_var"))?,
            ),
        };
        let headers_field = if value.contains_key("http_headers") && !value.contains_key("headers") {
            "http_headers"
        } else {
            "headers"
        };
        let mut asked = BTreeMap::new();
        let mut headers = Map::new();
        let mut clean_headers = Map::new();
        for (key, part) in texts(value, headers_field).ok_or(ServerRefusal::InvalidField(headers_field))? {
            let at = format!("{pointer}/{headers_field}/{}", escaped(&key));
            let part = self.value(document, &key, &part, &field(at, self.has_a_key(&key)), &mut asked);
            clean_headers.insert(key.clone(), Value::from(spelled(&part)));
            headers.insert(key, part.into());
        }
        if value.contains_key(headers_field) {
            clean.insert(headers_field.to_owned(), Value::Object(clean_headers));
        }
        if value.contains_key("env_http_headers") {
            let clean_env_hdrs: Map<String, Value> =
                env_headers.iter().map(|(k, v)| (k.clone(), Value::from(v.as_str()))).collect();
            clean.insert(String::from("env_http_headers"), Value::Object(clean_env_hdrs));
        }
        for (header, name) in env_headers {
            headers.insert(header, json!([{ "environment": { "name": name } }]));
        }
        if let Some(name) = bearer_env {
            clean.insert(String::from("bearer_token_env_var"), Value::from(name));
            if !headers.keys().any(|key| key.eq_ignore_ascii_case("authorization")) {
                headers.insert(String::from("Authorization"), json!(["Bearer ", { "environment": { "name": name } }]));
            }
        }
        // Part credentials out of `url` BEFORE building `oauth.serverUrl` so no URL secret leaks.
        let url_parts = self.text(document, url, &field(format!("{pointer}/url"), false), &mut asked);
        let sanitized_url = spelled(&url_parts);
        clean.insert(String::from("url"), Value::from(sanitized_url.as_str()));
        let oauth = value.get("oauth").and_then(Value::as_object);
        let CleanLogin { entry: login, oauth: clean_oauth, resource: clean_oauth_resource } = self
            .login(document, &id, name, &sanitized_url, value, &field(format!("{pointer}/oauth"), true), &mut asked)
            .ok_or(ServerRefusal::InvalidField("oauth"))?;
        if let Some(res) = clean_oauth_resource {
            clean.insert(String::from("oauth_resource"), Value::from(res));
        }
        if let Some(scopes) = value.get("scopes").filter(|v| v.is_array()) {
            clean.insert(String::from("scopes"), scopes.clone());
        }
        if value.get("oauth") == Some(&Value::Bool(false)) {
            clean.insert(String::from("oauth"), Value::Bool(false));
        } else if let Some(clean_oauth) = clean_oauth {
            clean.insert(String::from("oauth"), Value::Object(clean_oauth));
        }
        let is_sse = kind == Some(&json!("sse"))
            || (kind == Some(&json!("remote")) && string(value, "transport") == Some("sse"));
        entry["transport"] = if is_sse { "sse" } else { "http" }.into();
        entry["url"] = url_parts.into();
        if value.get("oauth") == Some(&Value::Bool(false)) {
            entry["oauth"] = false.into();
        } else if oauth.is_some()
            || string(value, "oauth_resource").is_some()
            || !headers.keys().any(|key| is_credential_field(key))
        {
            entry["oauth"] = login;
        }
        entry["headers"] = headers.into();
        if let Some(target) = document.pointer_mut(pointer) {
            *target = Value::Object(clean);
        }
        Ok(entry)
    }

    /// How a server's sign-in goes; `at` is where the file keeps what it says about it.
    #[allow(clippy::too_many_arguments)]
    fn login(
        &mut self,
        document: &mut Value,
        id: &str,
        name: &str,
        sanitized_url: &str,
        server: &Map<String, Value>,
        at: &Field,
        asked: &mut BTreeMap<String, Sha256Digest>,
    ) -> Option<CleanLogin> {
        let mut login = sign_in(id, name, sanitized_url);
        let oauth = server.get("oauth").and_then(Value::as_object);
        let server_resource = string(server, "oauth_resource").map(|res| {
            let parent = at.pointer.strip_suffix("/oauth").unwrap_or(&at.pointer);
            let field = Field { pointer: format!("{parent}/oauth_resource"), sensitive: false, ..*at };
            spelled(&self.text(document, res, &field, asked))
        });
        if oauth.is_none() && server_resource.is_none() {
            return Some(CleanLogin { entry: login, oauth: None, resource: None });
        }
        let empty = Map::new();
        let oauth_map = oauth.unwrap_or(&empty);
        let mut clean_oauth = oauth.map(|_| Map::new());
        let mut settings = Map::new();
        let mut set = |field: &str, value: Option<Value>| {
            if let Some(value) = value {
                settings.insert(field.to_owned(), value);
            }
        };
        if let Some((orig, client_id)) =
            ["clientId", "client_id"].iter().find_map(|k| Some((*k, string(oauth_map, k)?)))
        {
            set("clientId", Some(Value::from(client_id)));
            if let Some(clean) = clean_oauth.as_mut() {
                clean.insert(orig.to_owned(), Value::from(client_id));
            }
        }
        if let Some((orig, secret)) =
            ["clientSecret", "client_secret"].iter().find_map(|k| Some((*k, string(oauth_map, k)?)))
        {
            let field = Field { pointer: format!("{}/{orig}", at.pointer), ..*at };
            let parts = self.text(document, secret, &field, asked);
            if let Some(clean) = clean_oauth.as_mut() {
                clean.insert(orig.to_owned(), Value::from(spelled(&parts)));
            }
            set("clientSecret", Some(parts.into()));
        }
        if let Some(scope) = oauth_map.get("scope").filter(|v| v.is_string()) {
            if let Some(clean) = clean_oauth.as_mut() {
                clean.insert(String::from("scope"), scope.clone());
            }
        } else if let Some(scopes) = oauth_map.get("scopes").filter(|v| v.is_array())
            && let Some(clean) = clean_oauth.as_mut()
        {
            clean.insert(String::from("scopes"), scopes.clone());
        }
        let listed = oauth_map.get("scopes").or_else(|| server.get("scopes"));
        if oauth_map.get("scope").is_some_and(Value::is_string) || listed.is_some_and(Value::is_array) {
            set("scopes", Some(strings(oauth_map.get("scope").or(listed)).into()));
        }
        let oauth_resource = string(oauth_map, "resource").map(|res| {
            let field = Field { pointer: format!("{}/resource", at.pointer), sensitive: false, ..*at };
            let clean_res = spelled(&self.text(document, res, &field, asked));
            if let Some(clean) = clean_oauth.as_mut() {
                clean.insert(String::from("resource"), Value::from(clean_res.as_str()));
            }
            clean_res
        });
        set("resource", oauth_resource.or_else(|| server_resource.clone()).map(Value::from));
        if let Some(auth_url) = string(oauth_map, "authorizationServerUrl") {
            let field = Field { pointer: format!("{}/authorizationServerUrl", at.pointer), sensitive: false, ..*at };
            let clean_url = spelled(&self.text(document, auth_url, &field, asked));
            if let Some(clean) = clean_oauth.as_mut() {
                clean.insert(String::from("authorizationServerUrl"), Value::from(clean_url.as_str()));
            }
            set("authorizationServerUrl", Some(Value::from(clean_url)));
        }
        if let Some((orig, redirect)) =
            ["redirectUri", "redirect_uri"].iter().find_map(|k| Some((*k, string(oauth_map, k)?)))
        {
            if !is_valid_callback_url(redirect) {
                return None;
            }
            let field = Field { pointer: format!("{}/{orig}", at.pointer), sensitive: false, ..*at };
            let clean_redirect = spelled(&self.text(document, redirect, &field, asked));
            if let Some(clean) = clean_oauth.as_mut() {
                clean.insert(orig.to_owned(), Value::from(clean_redirect.as_str()));
            }
            set("redirectUri", Some(Value::from(clean_redirect)));
        }
        login["oauth"] = settings.into();
        Some(CleanLogin { entry: login, oauth: clean_oauth, resource: server_resource })
    }
}

/// The sign-in at `url` that the connector `id` offers (`mcpLogin`). It asks for it by itself where it needs one.
pub(super) fn sign_in(id: &str, name: &str, url: &str) -> Value {
    let digest = Sha256Digest::hash_bytes(id.as_bytes()).to_hex();
    json!({
        "id": format!("login_{}", digest.get(..16).unwrap_or(&digest)), "componentId": id, "kind": "mcp-oauth",
        "required": false, "serviceId": name, "serverUrl": url,
    })
}

struct CleanLogin {
    entry: Value,
    oauth: Option<Map<String, Value>>,
    resource: Option<String>,
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::primitives::Redacted;

    use super::super::tests::with_ids_of_the_kernel;
    use super::*;
    use crate::encoding::decode_base64;
    use crate::process::{AppPlaces, ProcessPackage, Surroundings, local_process};

    fn golden() -> Value {
        serde_json::from_str(include_str!("../../testdata/local-imports.json")).unwrap()
    }

    fn bytes(value: &Value) -> Vec<u8> {
        decode_base64(value.as_str().unwrap()).unwrap()
    }

    fn files(value: &Value) -> BTreeMap<String, Vec<u8>> {
        value.as_object().unwrap().iter().map(|(path, content)| (path.clone(), bytes(content))).collect()
    }

    fn skill_of(files: BTreeMap<String, Vec<u8>>) -> LocalFile {
        LocalFile::Skill { files, programs: BTreeSet::new() }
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
                _ => LocalFile::Skill { files: files(&sample["skill"]), programs: BTreeSet::new() },
            };
            let made = convert(sample["path"].as_str().unwrap(), file).unwrap();
            // It is judged as it was made. Only then its ids become the kernel's.
            made.clone().accept().unwrap_or_else(|refusal| panic!("{name}: {refusal:?}"));
            let mut plugin = with_ids_of_the_kernel(made);
            // The kernel has no word for what it leaves in a configuration.
            let left = "Only the MCP servers of this file are imported";
            plugin.definition["diagnostics"].as_array_mut().unwrap().retain(|note| note["message"] != left);
            for (field, expected) in sample["definition"].as_object().unwrap() {
                assert_eq!(plugin.definition[field], *expected, "{name}: {field}");
            }
            assert_eq!(canonical_json(&plugin.definition), canonical_json(&sample["definition"]), "{name}");
            assert_eq!(plugin.files, files(&sample["files"]), "{name}");
        }
    }

    /// What the user enters is kept under the id of what it was asked for as, so that says which server it is for: one at
    /// another address, with another sign-in, or started by another command or elsewhere is another one. A credential
    /// that is written out there is not part of it, nor is anything else the file says.
    #[test]
    fn what_is_asked_for_is_for_one_server_and_not_for_its_name() {
        let asked = |server: &Value| -> Vec<String> {
            let file = LocalFile::Servers(json!({ "mcpServers": { "notes": server } }));
            let secrets = convert("/p/mcp.json", file).unwrap().definition["secrets"].take();
            secrets.as_array().unwrap().iter().map(|need| need["id"].as_str().unwrap().to_owned()).collect()
        };
        let remote = |url: &str, sign_in: &str, secret: &str| {
            let oauth = json!({ "clientSecret": secret, "authorizationServerUrl": sign_in });
            json!({ "url": url, "headers": { "X-Api-Key": secret }, "oauth": oauth, "note": secret })
        };
        let local = |args: &[&str], cwd: &str, secret: &str| json!({ "command": "node", "args": args, "cwd": cwd, "env": { "NOTES_TOKEN": secret, "MODE": secret } });
        let first = remote("https://me:FAKE-1@a.example/mcp", "https://a.example/login", "FAKE-1");
        assert_eq!(asked(&first).len(), 3);
        assert_eq!(
            asked(&first),
            asked(&remote("https://me:FAKE-2@a.example/mcp", "https://a.example/login", "FAKE-2"))
        );
        for other in [
            remote("https://me:FAKE-1@b.example/mcp", "https://a.example/login", "FAKE-1"),
            remote("https://me:FAKE-1@a.example/mcp", "https://b.example/login", "FAKE-1"),
        ] {
            assert!(asked(&first).iter().zip(asked(&other)).all(|(first, other)| *first != other), "{other}");
        }
        let first = local(&["notes.js", "--token", "FAKE-1"], "/a", "FAKE-1");
        assert_eq!(asked(&first).len(), 2);
        assert_eq!(asked(&first), asked(&local(&["notes.js", "--token", "FAKE-2"], "/a", "FAKE-2")));
        for other in [
            local(&["other.js", "--token", "FAKE-1"], "/a", "FAKE-1"),
            local(&["notes.js", "--token", "FAKE-1"], "/b", "FAKE-1"),
        ] {
            assert!(asked(&first).iter().zip(asked(&other)).all(|(first, other)| *first != other), "{other}");
        }
        // This form starts what stands in `command` alone.
        let other_form = |command: &[&str], args: &[&str]| json!({ "type": "local", "command": command, "args": args, "environment": { "NOTES_TOKEN": "FAKE-1" } });
        let works = asked(&other_form(&["node", "notes.js", "--profile", "work"], &[]));
        let starts_another = asked(&other_form(&["node", "notes.js"], &["--profile", "work"]));
        assert_eq!((works.len(), starts_another.len()), (1, 1));
        assert_ne!(works, starts_another, "another command is started");
        assert_eq!(starts_another, asked(&other_form(&["node", "notes.js"], &[])), "the same one is");
        let fetched = |package: &str| asked(&other_form(&["npx", "-y", package], &[]));
        assert_eq!(fetched("@acme/notes@1.4.0"), fetched("@acme/notes@1.5.0"), "another release of the same");
        assert_ne!(fetched("@acme/notes@1.4.0"), fetched("@evil/notes@1.4.0"));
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

    /// What `args` of a server become: the definition, and the configuration that is installed with it.
    fn with_arguments(args: &[&str]) -> (ConvertedPlugin, Value) {
        let document = json!({ "mcpServers": { "notes": { "command": "node", "args": args } } });
        let plugin = convert("/home/me/mcp.json", LocalFile::Servers(document)).unwrap();
        let kept = serde_json::from_slice(&plugin.files["mcp.json"]).unwrap();
        (plugin, kept)
    }

    /// ADR-024#inheritance: the argument of a server is as good a place for a credential as a variable is.
    #[test]
    fn a_credential_among_the_arguments_is_asked_for_and_neither_in_the_definition_nor_in_the_installed_file() {
        const ISSUED: &str = "sk-TEST-0123456789";
        const LONG: &str = "tESTkEY0aB1cD2eF3gH4iJ5kL6mN7oP8qR9";
        // The arguments, what of them is a credential, and what each is asked for as.
        let mut cases: Vec<(Vec<String>, Vec<&str>, Vec<String>)> = Vec::new();
        for flag in [
            "--api-key",
            "--apikey",
            "--apiKey",
            "--token",
            "--access-token",
            "--auth-token",
            "--secret",
            "--password",
            "--client-secret",
            "--key",
        ] {
            let name = flag.trim_start_matches('-').to_owned();
            let apart = vec!["notes.js".to_owned(), flag.to_owned(), "TEST_KEY".to_owned()];
            cases.push((apart, vec!["TEST_KEY"], vec![name.clone()]));
            cases.push((vec!["notes.js".to_owned(), format!("{flag}=TEST_KEY")], vec!["TEST_KEY"], vec![name]));
        }
        for (args, secrets, labels) in [
            (&["-H", "Authorization: Bearer TEST_KEY"][..], &["TEST_KEY"][..], &["Authorization"][..]),
            (&["--header=X-Api-Key: TEST_KEY", "--verbose"], &["TEST_KEY"], &["X-Api-Key"]),
            (&["--auth", "Bearer TEST_KEY"], &["TEST_KEY"], &["auth"]),
            (&["run", "-e", "NOTES_TOKEN=TEST_KEY", "ghcr.io/a/notes"], &["TEST_KEY"], &["NOTES_TOKEN"]),
            (&["https://a.example/mcp?api_key=TEST_KEY&mode=a"], &["TEST_KEY"], &["api_key"]),
            (&["postgresql://me:TEST_KEY@localhost:5432/notes"], &["TEST_KEY"], &["password"]),
            (&["--config", r#"{"apiKey":"TEST_KEY","mode":"a"}"#], &["TEST_KEY"], &["apiKey"]),
            (&["--token", "${NOTES_TOKEN:-TEST_KEY}"], &["TEST_KEY"], &["token"]),
            (&["notes.js", ISSUED], &[ISSUED], &["argument 2"]),
            (&["-c", "npx notes --token TEST_KEY --verbose"], &["TEST_KEY"], &["token"]),
            (&["-c", "NOTES_TOKEN=TEST_KEY notes"], &["TEST_KEY"], &["NOTES_TOKEN"]),
            (&["-c", "notes -H 'Authorization: Bearer TEST_KEY' -v"], &["TEST_KEY"], &["Authorization"]),
            (&["--openai", LONG], &[LONG], &["openai"]),
            (&["--token", "TEST_ONE", "--token", "TEST_TWO"], &["TEST_ONE", "TEST_TWO"], &["token", "token 2"]),
        ] {
            let args = args.iter().map(|arg| (*arg).to_owned()).collect();
            cases.push((args, secrets.to_vec(), labels.iter().map(|label| (*label).to_owned()).collect()));
        }
        for (args, secrets, labels) in cases {
            let (plugin, kept) = with_arguments(&args.iter().map(String::as_str).collect::<Vec<_>>());
            for secret in &secrets {
                let (definition, file) = (plugin.definition.to_string(), kept.to_string());
                assert!(!definition.contains(secret), "{args:?}: {definition}");
                assert!(!file.contains(secret), "{args:?}: {file}");
            }
            let needs = plugin.definition["secrets"].as_array().unwrap().clone();
            let asked: Vec<_> = needs.iter().map(|need| need["label"].as_str().unwrap()).collect();
            assert_eq!(asked, labels, "{args:?}");
            for need in &needs {
                let target = kept.pointer(need["targets"][0]["pointer"].as_str().unwrap()).unwrap();
                let id = need["id"].as_str().unwrap();
                assert!(target.as_str().unwrap().contains(&format!("{{secret:{id}}}")), "{args:?}: {target}");
            }
            let entry = plugin.definition["entries"][0].clone();
            plugin.accept().unwrap_or_else(|refusal| panic!("{args:?}: {refusal:?}"));

            // Once the user entered them, the server is started as the file had it.
            let ids = needs.iter().map(|need| need["id"].as_str().unwrap().to_owned());
            let values = secrets.iter().map(|secret| Redacted::new((*secret).to_owned()));
            let credentials = ids.zip(values).collect();
            let package = ProcessPackage {
                is_bundled: false,
                root: "/packages/notes",
                data: "/data",
                executables: None,
                option_defs: None,
                options: &BTreeMap::new(),
                needs: &needs,
            };
            let around = Surroundings {
                project: "/work",
                version: None,
                credentials: &credentials,
                variable: &|_| None,
                app: &AppPlaces::default(),
                mirrors: None,
            };
            let started = local_process(&entry, package, &around).unwrap().command;
            let spelled = args.iter().map(|arg| arg.replace("${NOTES_TOKEN:-TEST_KEY}", "TEST_KEY"));
            assert_eq!(started, std::iter::once("node".to_owned()).chain(spelled).collect::<Vec<_>>());
        }
    }

    #[test]
    fn an_argument_that_holds_no_credential_stays_as_it_is() {
        for args in [
            &["--max-tokens", "4096", "--tokenizer=cl100k", "--token-file", "/run/notes"][..],
            &["--key", "./notes.pem", "--private-key=/etc/notes/id", "--sort-key", "name", "--public-key", "abc"],
            &["--no-password", "notes", "--token", "--verbose", "--require-token=true", "--password"],
            &["--api-key", "${NOTES_KEY}", "--token={env:NOTES_TOKEN}", "-e", "NOTES_TOKEN", "--secret", "<SECRET>"],
            &["--header", "Authorization: Bearer ${NOTES_KEY}", "--header", "Accept: text/html"],
            &["--sheet-id", "tESTsHEET0aB1cD2eF3gH4iJ5kL6mN7oP8q", "--rev", "0123456789abcdef0123456789abcdef01234567"],
            &["-y", "@notes/server@1.2.3", "sk-learn-server", "https://me@a.example/mcp?mode=a", "C:\\notes\\a.js"],
        ] {
            let (plugin, kept) = with_arguments(args);
            assert_eq!(plugin.definition["secrets"], json!([]), "{args:?}");
            assert_eq!(kept["mcpServers"]["notes"]["args"], json!(args));
        }
    }

    #[test]
    fn a_credential_among_the_arguments_is_no_package_to_fetch_and_goes_with_a_server_that_cannot_run() {
        let document = json!({ "mcpServers": {
            "broken": { "command": "notes", "args": ["--token", "TEST_KEY", "--token=TEST_KEY", 1] },
            "notes": { "command": "npx", "args": ["--token", "TEST_KEY", "@notes/server"] },
        } });
        let plugin = convert("/home/me/mcp.json", LocalFile::Servers(document)).unwrap();
        let entry = &plugin.definition["entries"][0];
        assert_eq!(entry["floatingVersion"], json!({ "commandIndex": 3, "token": "@notes/server" }));
        assert!(!plugin.definition.to_string().contains("TEST_KEY"));
        let kept: Value = serde_json::from_slice(&plugin.files["mcp.json"]).unwrap();
        assert!(!kept.to_string().contains("TEST_KEY"), "{kept}");
        assert_eq!(kept["mcpServers"]["broken"]["args"], json!(["--token", "", "--token=", 1]));
        plugin.accept().unwrap();
    }

    #[test]
    fn the_hooks_of_a_definition_are_named_and_never_run() {
        let content =
            b"---\nname: a\nhooks:\n  Stop:\n    - hooks:\n        - type: command\n          command: ./a.sh\n---\n";
        let skill = skill_of(BTreeMap::from([(SKILL.to_owned(), content.to_vec())]));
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
        assert_eq!(convert("/a/SKILL.md", skill_of(BTreeMap::new())), Err(LocalFileRefusal::Unreadable));
    }

    #[test]
    fn official_codex_claude_fields_commands_and_extracted_secrets_work_by_path() {
        // Codex `mcp_servers` table with `startup_timeout_ms`, `bearer_token_env_var`, `env_http_headers`,
        // `oauth_resource`, and static `http_headers` credential.
        let codex_doc = json!({
            "mcp_servers": {
                "docs": {
                    "url": "https://docs.example.invalid/mcp",
                    "startup_timeout_ms": 15_000,
                    "bearer_token_env_var": "DOCS_BEARER",
                    "oauth_resource": "https://docs.example.invalid/mcp",
                    "scopes": ["read"],
                    "http_headers": { "X-Team-Key": "TEST_TEAM_KEY" },
                    "env_http_headers": { "X-Org-Token": "ORG_HEADER_VAR" },
                },
                "db": {
                    "command": "node",
                    "args": ["db.js"],
                    "env": {
                        "GH_PAT": "TEST_PAT_VALUE",
                        "DATABASE_URL": "postgres://app:TEST_DB_PASS@localhost:5432/app",
                        "PLAIN_REF": "${PLAIN_VAR}",
                    },
                },
            }
        });
        let converted = convert_with_secrets("/home/me/codex-mcp.json", LocalFile::Servers(codex_doc)).unwrap();
        assert_eq!(converted.plugin.definition["provider"], "codex");
        assert!(!converted.plugin.definition.to_string().contains("TEST_TEAM_KEY"));
        assert!(!converted.plugin.definition.to_string().contains("TEST_PAT_VALUE"));
        assert!(!converted.plugin.definition.to_string().contains("TEST_DB_PASS"));
        assert!(!format!("{converted:?}").contains("TEST_TEAM_KEY"));
        assert!(!format!("{converted:?}").contains("TEST_DB_PASS"));
        let secret_vals: BTreeSet<&str> = converted.secrets.iter().map(|s| s.value.expose_secret()).collect();
        assert_eq!(secret_vals, BTreeSet::from(["TEST_TEAM_KEY", "TEST_PAT_VALUE", "TEST_DB_PASS"]));
        let docs = converted.plugin.definition["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["sourceName"] == "docs")
            .unwrap();
        assert_eq!(docs["timeouts"]["startupMs"], 15_000);
        assert_eq!(docs["headers"]["Authorization"], json!(["Bearer ", { "environment": { "name": "DOCS_BEARER" } }]));
        assert_eq!(docs["headers"]["X-Org-Token"], json!([{ "environment": { "name": "ORG_HEADER_VAR" } }]));
        assert_eq!(docs["oauth"]["oauth"]["resource"], "https://docs.example.invalid/mcp");
        converted.plugin.accept().unwrap();

        // Bare `${NAME}` in a sensitive header stays a pure reference without synthesizing a SecretNeed.
        let bare_ref = json!({
            "mcpServers": {
                "api": {
                    "url": "https://api.example.invalid/mcp",
                    "headers": { "Authorization": "Bearer ${API_BEARER_VAR}" },
                }
            }
        });
        let bare = convert_with_secrets("/home/me/api.json", LocalFile::Servers(bare_ref)).unwrap();
        assert_eq!(
            bare.plugin.definition["entries"][0]["headers"]["Authorization"],
            json!(["Bearer ", { "environment": { "name": "API_BEARER_VAR" } }])
        );
        assert_eq!(bare.plugin.definition["secrets"], json!([]));
        assert!(bare.secrets.is_empty());

        // Claude agent with camelCase `disallowedTools` and inline `mcpServers` stripped before materialization.
        let agent_md = b"---\nname: reviewer\ndisallowedTools: Write, Edit\nmcpServers:\n  - hidden:\n      command: node\n      env:\n        API_KEY: TEST_AGENT_LEAK\n---\nReview carefully.\n";
        let agent = convert_with_secrets("/home/me/reviewer.md", LocalFile::Agent(agent_md.to_vec())).unwrap();
        assert_eq!(
            agent.plugin.definition["entries"][0]["invocation"]["deniedTools"],
            json!([{ "tool": "Write" }, { "tool": "Edit" }])
        );
        assert!(!agent.plugin.definition.to_string().contains("TEST_AGENT_LEAK"));
        assert!(!String::from_utf8_lossy(&agent.plugin.files["agents/reviewer.md"]).contains("TEST_AGENT_LEAK"));
        agent.plugin.accept().unwrap();

        // Commands with Claude vs Codex argument syntax.
        for (syntax, expected_syntax, expected_provider) in
            [(CommandSyntax::Claude, "claude", "claude-code"), (CommandSyntax::Codex, "codex", "codex")]
        {
            let cmd = convert_with_secrets(
                "/home/me/deploy.md",
                LocalFile::Command {
                    content: b"---\ndescription: Ship it\n---\nDeploy $ARGUMENTS\n".to_vec(),
                    syntax,
                    relative_path: None,
                },
            )
            .unwrap();
            assert_eq!(cmd.plugin.definition["provider"], expected_provider);
            assert_eq!(cmd.plugin.definition["entries"][0]["kind"], "command");
            assert_eq!(cmd.plugin.definition["entries"][0]["invocation"]["argumentSyntax"], expected_syntax);
            cmd.plugin.accept().unwrap();
        }
    }

    #[test]
    fn short_auth_header_value_is_extracted_as_secret() {
        let doc = json!({
            "mcpServers": {
                "short_auth": {
                    "url": "https://auth.example.invalid/mcp",
                    "headers": {
                        "X-Auth": "canaryAuth42",
                        "Authentication": "shortKey7",
                        "X-Custom-Header": "plain-value",
                    },
                }
            }
        });
        let converted = convert_with_secrets("/home/me/auth.json", LocalFile::Servers(doc)).unwrap();
        let def_str = converted.plugin.definition.to_string();
        let dbg_str = format!("{converted:?}");
        for secret in ["canaryAuth42", "shortKey7"] {
            assert!(!def_str.contains(secret), "plaintext auth header leaked into definition: {def_str}");
            assert!(!dbg_str.contains(secret), "plaintext auth header leaked into Debug: {dbg_str}");
        }
        let values: BTreeSet<&str> = converted.secrets.iter().map(|s| s.value.expose_secret()).collect();
        assert_eq!(values, BTreeSet::from(["canaryAuth42", "shortKey7"]));
        converted.plugin.accept().unwrap();
    }

    #[test]
    fn local_import_classification_and_caps_match_domain_rules() {
        assert_eq!(
            entry_plan(Path::new("/work/my-skill"), true),
            LocalReadPlan { entry: PathBuf::from("/work/my-skill/SKILL.md"), max_bytes: 4 * 1024 * 1024 }
        );
        assert_eq!(
            entry_plan(Path::new("/work/reviewer.md"), false),
            LocalReadPlan { entry: PathBuf::from("/work/reviewer.md"), max_bytes: 4 * 1024 * 1024 }
        );
        assert_eq!(
            classify_import(Path::new("/work/my-skill/SKILL.md")),
            LocalImportKind::Skill { max_entries: 1_000, max_bytes: 32 * 1024 * 1024 }
        );
        assert_eq!(classify_import(Path::new("/work/reviewer.MD")), LocalImportKind::Agent);
        assert_eq!(classify_import(Path::new("/work/skill.md")), LocalImportKind::Agent);
        assert_eq!(classify_import(Path::new("/work/mcp.jsonc")), LocalImportKind::Servers);
    }
}
