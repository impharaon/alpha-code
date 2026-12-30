//! A whole plugin made a package (ADR-023#import): a folder in the form of Claude Code, Codex or OpenCode, or one with
//! a skill in it.
//!
//! The reading of its files is the kernel's converter (`pluginDefinitions` of
//! `packages/codepuppy-kernel/src/plugin-conversion.ts`), held to it by `testdata/generate-plugins.ts`. What it says of
//! one server goes through [`Made::server`] as that of a single file does, so a key it has written out is found among
//! the arguments too, and is asked for by who gets it. What cannot be used here is named and never dropped in silence.

mod entries;
mod hooks;

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::primitives::{Redacted, Sha256Digest};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::ConvertedPlugin;
use super::frontmatter::frontmatter;
use super::local::{ConvertedLocal, Field, Made, escaped, model_hint, package_name, string, text_parts, withhold};
use crate::admission::archive_tree;
use crate::decoder::{Ecosystem, Provider, entry_texts, is_entry, text_parts as parts_of};
use crate::package_validator::{check_kernel_path, package_content_digest};
use crate::receiver::receiver;
use crate::settings::credential_of;

/// One thing in a folder that was captured.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Folder { mode: u32 },
    File { mode: u32, content: Vec<u8> },
    Link { target: String },
}

/// What a folder holds, each by its path in it with `/` between names.
pub type Tree = BTreeMap<String, Node>;

/// What a marketplace says of a plugin itself, beside or instead of the plugin's own manifest.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EntryFields {
    /// It adds to the manifest of the plugin (`strict`, which is the default), and is none itself.
    pub is_strict: bool,
    pub fields: Map<String, Value>,
}

/// Where a plugin is from, and what its package is known by.
#[derive(Clone, Debug, PartialEq)]
pub struct PluginOrigin {
    pub id: String,
    pub authored: String,
    /// The `source` of its definition.
    pub source: Value,
}

/// Reads JSON with comments, which the configuration of OpenCode may have.
pub type ReadJsonc<'a> = &'a dyn Fn(&[u8]) -> Option<Value>;

/// Why a captured folder is no package at all.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PluginRefusal {
    #[error("a path in the plugin cannot be installed")]
    Path(String),
}

const SKILL: &str = "SKILL.md";
const CLAUDE_MANIFEST: &str = ".claude-plugin/plugin.json";
const CODEX_MANIFEST: &str = ".codex-plugin/plugin.json";
const PORTABLE_MANIFEST: &str = "plugin.json";
/// The files that make a folder a plugin of its own.
pub const MANIFESTS: [&str; 3] = [PORTABLE_MANIFEST, CLAUDE_MANIFEST, CODEX_MANIFEST];
const ENTRY: &str = ".claude-plugin/marketplace.json";
const CONNECTORS: &str = ".codepuppy-plugin/connectors.json";
const INVALID: &str = "invalid-definition";
const MISSING: &str = "missing-entry";
const NOT_HERE: &str = "unsupported-host-capability";
/// What a strict entry adds to the manifest of its plugin.
const ENTRY_COMPONENTS: [&str; 6] = ["commands", "agents", "skills", "hooks", "outputStyles", "themes"];
/// The component a credential of the package as a whole is for.
const PACKAGE: &str = "$package";

/// A manifest that counts, with where it is.
struct Manifest {
    path: &'static str,
    value: Map<String, Value>,
    /// It is what the marketplace adds.
    is_added: bool,
}

/// A server the plugin names: where, and what is said of it there.
struct Server {
    name: String,
    path: String,
    pointer: String,
    value: Value,
}

struct Reading<'a> {
    tree: &'a Tree,
    source: &'a Value,
    read_jsonc: ReadJsonc<'a>,
    made: Made,
    form: Ecosystem,
    manifests: Vec<Manifest>,
    documents: BTreeMap<String, Value>,
    /// The documents that say something else than their file.
    changed: BTreeSet<String>,
    options: Map<String, Value>,
    defaults: Map<String, Value>,
    /// What the texts of skills and agents say of hooks: where, what, and for which entry.
    hooks_of_texts: Vec<(String, Value, Value)>,
    needed_servers: Vec<Server>,
}

/// The package the captured `tree` from `origin` becomes. `entry` is what its marketplace says of it.
pub fn convert(
    tree: &Tree,
    origin: PluginOrigin,
    entry: Option<&EntryFields>,
    read_jsonc: ReadJsonc<'_>,
) -> Result<ConvertedLocal, PluginRefusal> {
    if let Some(path) = tree.keys().find(|path| check_kernel_path(path).is_err()) {
        return Err(PluginRefusal::Path(path.clone()));
    }
    let mut reading = Reading {
        tree,
        source: &origin.source,
        read_jsonc,
        made: Made::of_plugin(),
        form: Ecosystem::Claude,
        manifests: Vec::new(),
        documents: BTreeMap::new(),
        changed: BTreeSet::new(),
        options: Map::new(),
        defaults: Map::new(),
        hooks_of_texts: Vec::new(),
        needed_servers: Vec::new(),
    };
    let manifest = reading.read_manifests(entry);
    reading.read_options();
    reading.note_apps();
    reading.skills(manifest.is_some());
    let mut servers = reading.servers();
    if reading.form == Ecosystem::Opencode {
        reading.servers_of_opencode(&mut servers);
        reading.modules(manifest.as_ref());
    }
    reading.agents_and_commands();
    if reading.form != Ecosystem::Opencode {
        reading.hooks();
        reading.monitors();
        reading.language_servers();
        reading.output_styles();
        reading.settings();
    }
    reading.connectors(servers);
    let Reading { made, form, documents, changed, options, defaults, .. } = reading;
    let content = |path: &str, content: &[u8]| {
        let said = changed.contains(path).then(|| documents.get(path)).flatten();
        said.map_or_else(|| content.to_vec(), |said| (format!("{said:#}") + "\n").into_bytes())
    };
    let mut files = BTreeMap::new();
    for (path, node) in tree {
        if let Node::File { content: given, .. } = node {
            files.insert(path.clone(), content(path, given));
        }
    }
    let mut nodes: Vec<Value> = tree.iter().map(|(path, node)| listed(path, node, files.get(path))).collect();
    // What only its marketplace says of the plugin comes along with it, where the marketplace had it.
    if !tree.contains_key(ENTRY)
        && made.entries.iter().any(|entry| entry["sourcePath"] == ENTRY)
        && let Some(said) = documents.get(ENTRY)
    {
        let said = (format!("{said:#}") + "\n").into_bytes();
        nodes.push(listed(ENTRY, &Node::File { mode: 0o644, content: Vec::new() }, Some(&said)));
        files.insert(ENTRY.to_owned(), said);
    }
    let digest = archive_tree(&nodes).map_err(|_| PluginRefusal::Path(String::new()))?;
    let field = |field: &str| manifest.as_ref().and_then(|manifest| manifest.get(field));
    let from = |field: &str| origin.source.get(field).and_then(Value::as_str);
    let skill =
        made.entries.iter().find(|entry| entry["kind"] == "skill").and_then(|entry| entry["sourceName"].as_str());
    let folder = from("pluginPath").and_then(|path| path.rsplit('/').next()).filter(|name| !name.is_empty());
    let name = field("name").and_then(Value::as_str).or(from("entryName")).or(skill).or(folder).unwrap_or("plugin");
    let provider = match form {
        Ecosystem::Opencode => Provider::Opencode,
        Ecosystem::Codex => Provider::Codex,
        Ecosystem::Claude if manifest.is_none() && files.contains_key(SKILL) => Provider::Skill,
        Ecosystem::Claude => Provider::ClaudeCode,
    };
    let runs_here = made.entries.iter().any(|entry| entry["kind"] == "opencode-plugin");
    let mut definition = json!({
        "schema": "codepuppy.plugin-package.v2",
        "id": origin.id,
        "ownership": {
            "authored": origin.authored, "curated": false, "distributed": "third-party", "supportTier": "community",
        },
        "requires": { "kernelRevision": needed_kernel(&made.entries, &made.needs) },
        "risk": { "hostCode": runs_here },
        "provider": provider,
        "name": package_name(name),
        "source": origin.source,
        "materialization": "copy",
        "tree": nodes,
        "treeDigest": format!("sha256:{}", package_content_digest(&digest).digest().to_hex()),
        "entries": made.entries,
        "secrets": made.needs,
        "options": options,
        "defaults": defaults,
        "diagnostics": made.diagnostics,
    });
    if let Some(version) = field("version").and_then(Value::as_str).or(from("version")) {
        definition["version"] = version.into();
    }
    if let Some(description) = field("description").filter(|text| text.is_string()) {
        definition["description"] = description.clone();
    }
    Ok(ConvertedLocal { plugin: ConvertedPlugin { definition, files }, secrets: made.extracted })
}

/// The kernel that understands all of it (`requiredKernelRevision`).
pub(super) fn needed_kernel(entries: &[Value], needs: &[Value]) -> u32 {
    let has = |value: &Value, fields: &[&str]| fields.iter().any(|field| value.get(field).is_some());
    let is_newer = |entry: &Value| {
        (entry["kind"] != "skill" && has(entry, &["display"]))
            || (entry["kind"] == "mcp" && has(entry, &["defaultEnabled", "declaredTools", "localApp"]))
    };
    let is_told = needs.iter().any(|need| has(need, &["description", "helpUrl", "optional"]));
    if is_told || entries.iter().any(is_newer) { 8 } else { 7 }
}

/// What is at `path` as a definition lists it, a file with what is installed of it.
fn listed(path: &str, node: &Node, content: Option<&Vec<u8>>) -> Value {
    match node {
        Node::Folder { mode } => json!({ "kind": "directory", "path": path, "mode": mode }),
        Node::Link { target } => json!({ "kind": "symlink", "path": path, "target": target }),
        Node::File { mode, .. } => {
            let content = content.map(Vec::as_slice).unwrap_or_default();
            let digest = format!("sha256:{}", Sha256Digest::hash_bytes(content).to_hex());
            json!({ "kind": "file", "path": path, "mode": mode, "bytes": content.len(), "digest": digest })
        }
    }
}

/// `path` as a manifest writes it, by the paths of the tree.
fn plain(path: &str) -> &str {
    path.strip_prefix("./").unwrap_or(path)
}

fn is_inside(path: &str) -> bool {
    check_kernel_path(path).is_ok()
}

/// The name a Markdown file goes by.
fn stem(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.strip_suffix(".md").unwrap_or(name).to_owned()
}

fn list(value: Value) -> Vec<Value> {
    match value {
        Value::Array(items) => items,
        value => vec![value],
    }
}

impl Reading<'_> {
    fn file(&self, path: &str) -> Option<&[u8]> {
        match self.tree.get(path)? {
            Node::File { content, .. } => Some(content),
            Node::Folder { .. } | Node::Link { .. } => None,
        }
    }

    fn has(&self, path: &str) -> bool {
        self.file(path).is_some()
    }

    fn files(&self) -> impl Iterator<Item = &str> {
        self.tree.iter().filter(|(_, node)| matches!(node, Node::File { .. })).map(|(path, _)| path.as_str())
    }

    /// The text at `path` and what its frontmatter says; `None` when it cannot be read.
    fn text(&self, path: &str) -> Option<(String, Map<String, Value>)> {
        let text = std::str::from_utf8(self.file(path)?).ok()?.trim_start_matches('\u{feff}');
        Some((text.to_owned(), frontmatter(text)?))
    }

    fn note(&mut self, path: &str, field: Option<&str>, code: &str, message: &str) {
        self.made.note(path, field, code, message);
    }

    /// The same of what goes by `name` there.
    fn note_of(&mut self, path: &str, name: &str, code: &str, message: &str) {
        self.note(path, None, code, message);
        if let Some(note) = self.made.diagnostics.last_mut() {
            note["sourceName"] = name.into();
        }
    }

    /// The JSON object in the file at `path`. What keeps it from being read is noted.
    fn document(&mut self, path: &str) -> Option<Value> {
        if let Some(known) = self.documents.get(path) {
            return Some(known.clone());
        }
        let Some(content) = self.file(path) else {
            self.note(path, None, MISSING, "Declared file is missing");
            return None;
        };
        let content = content.strip_prefix("\u{feff}".as_bytes()).unwrap_or(content);
        let read = if path.ends_with(".jsonc") {
            (self.read_jsonc)(content)
        } else {
            serde_json::from_slice::<Value>(content).ok()
        };
        let Some(read) = read.filter(Value::is_object) else {
            self.note(path, None, INVALID, "Definition is not a JSON object");
            return None;
        };
        self.documents.insert(path.to_owned(), read.clone());
        Some(read)
    }

    // ── What the plugin says of itself ───────────────────────────────────────────────────────

    /// Finds out whose form the plugin has and which manifests count; all of them as one.
    fn read_manifests(&mut self, entry: Option<&EntryFields>) -> Option<Map<String, Value>> {
        let mut read = |path: &str| if self.has(path) { self.document(path) } else { None };
        let [portable, claude, codex] = MANIFESTS.map(&mut read).map(|read| match read {
            Some(Value::Object(fields)) => Some(fields),
            _ => None,
        });
        let named = self.source.get("ecosystem").and_then(|named| Ecosystem::deserialize(named).ok());
        let is_unnamed = named.is_none();
        let is_opencode_file = |path: &str| {
            path.starts_with(".opencode/") || matches!(path, "opencode.json" | "opencode.jsonc" | "package.json")
        };
        let has_manifest = portable.is_some() || claude.is_some() || codex.is_some();
        self.form = if named == Some(Ecosystem::Opencode)
            || (is_unnamed && !has_manifest && self.files().any(is_opencode_file))
        {
            Ecosystem::Opencode
        } else if named == Some(Ecosystem::Codex)
            || (is_unnamed && (portable.is_some() || (claude.is_none() && codex.is_some())))
        {
            Ecosystem::Codex
        } else {
            Ecosystem::Claude
        };
        // An entry is the manifest of a plugin that has none; otherwise it adds what it lists, or contradicts it.
        let entry = entry.filter(|_| self.form == Ecosystem::Claude);
        let is_alone = claude.is_none() && portable.is_none();
        let components: Map<String, Value> = entry
            .filter(|_| !is_alone)
            .into_iter()
            .flat_map(|entry| entry.fields.iter())
            .filter(|(field, _)| ENTRY_COMPONENTS.contains(&field.as_str()))
            .map(|(field, value)| (field.clone(), value.clone()))
            .collect();
        let contradicts = entry.is_some_and(|entry| !entry.is_strict) && !components.is_empty();
        if contradicts {
            let message = "Plugin has conflicting manifests: both plugin.json and marketplace entry specify components";
            self.note(ENTRY, None, INVALID, message);
        }
        let added = Some(components).filter(|components| !contradicts && !components.is_empty());
        let (first, second) = match self.form {
            Ecosystem::Opencode => {
                let package = if self.has("package.json") { self.document("package.json") } else { None };
                let package = package.and_then(|package| package.as_object().cloned());
                (package.map(|value| ("package.json", value)), None)
            }
            Ecosystem::Codex if portable.is_some() => {
                (portable.map(|value| (PORTABLE_MANIFEST, value)), claude.map(|value| (CLAUDE_MANIFEST, value)))
            }
            Ecosystem::Codex => (codex.map(|value| (CODEX_MANIFEST, value)), None),
            Ecosystem::Claude => {
                let alone = entry.filter(|_| is_alone).map(|entry| (ENTRY, entry.fields.clone()));
                (
                    claude.map(|value| (CLAUDE_MANIFEST, value)).or(alone),
                    portable.map(|value| (PORTABLE_MANIFEST, value)),
                )
            }
        };
        let mut whole: Option<Map<String, Value>> = None;
        for (path, value) in [second, first].into_iter().flatten() {
            whole.get_or_insert_default().extend(value.clone());
            self.manifests.push(Manifest { path, value, is_added: false });
        }
        if let Some(value) = added {
            self.manifests.push(Manifest { path: ENTRY, value, is_added: true });
        }
        if let Some(entry) = self.manifests.iter().find(|manifest| manifest.path == ENTRY) {
            self.documents.insert(ENTRY.to_owned(), Value::Object(entry.value.clone()));
        }
        whole
    }

    /// What every manifest that counts says in `field`, with where it is.
    fn said(&self, field: &str) -> Vec<(&'static str, Value)> {
        let said =
            self.manifests.iter().filter_map(|manifest| Some((manifest.path, manifest.value.get(field)?.clone())));
        said.collect()
    }

    /// The paths the manifests name in `field`. One that is no path in the plugin is noted.
    fn declared(&mut self, field: &str) -> Vec<String> {
        let said = self.said(field);
        said.into_iter().flat_map(|(path, value)| self.paths(value, path, field)).collect()
    }

    fn paths(&mut self, value: Value, path: &str, field: &str) -> Vec<String> {
        let mut found = Vec::new();
        for value in list(value) {
            let named = plain(value.as_str().unwrap_or_default());
            let named = named.strip_suffix('/').unwrap_or(named);
            if is_inside(named) {
                found.push(named.to_owned());
            } else {
                self.note(path, Some(field), INVALID, "Declared path is not a relative tree path");
            }
        }
        found
    }

    /// What the user may set of the plugin (`userConfig`). What a sensitive one is by default is taken out of the file.
    fn read_options(&mut self) {
        for (path, config) in self.said("userConfig") {
            for (key, option) in config.as_object().into_iter().flatten() {
                let pointer = format!("/userConfig/{}", escaped(key));
                let default = option.get("default");
                let kind = option.get("type").and_then(Value::as_str).unwrap_or_default();
                let fits = match kind {
                    "string" => default.is_none_or(Value::is_string),
                    "number" => default.is_none_or(Value::is_number),
                    "boolean" => default.is_none_or(Value::is_boolean),
                    _ => false,
                };
                if !fits {
                    self.note(path, Some(&pointer), INVALID, "Invalid plugin option type or default");
                    continue;
                }
                let is = |field: &str| option.get(field) == Some(&Value::Bool(true));
                let text = |field: &str| option.get(field).and_then(Value::as_str);
                let mut kept = default.cloned();
                if is("sensitive") {
                    let at = format!("{pointer}/default");
                    let field = Field { component: PACKAGE, file: path, pointer: at.clone(), sensitive: true };
                    let given = default.map(|value| value.as_str().map_or_else(|| value.to_string(), str::to_owned));
                    let need = self.made.need(key, &field, given.map(Redacted::new));
                    if kept.is_some() {
                        self.write(path, &at, format!("{{secret:{}}}", need["secret"].as_str().unwrap_or_default()));
                        kept = Some(need);
                    }
                }
                let mut known = json!({
                    "type": kind, "title": text("title").unwrap_or(key), "description": text("description").unwrap_or_default(),
                    "required": is("required"), "sensitive": is("sensitive"),
                });
                if let Some(default) = kept {
                    known["default"] = default;
                }
                self.options.insert(key.clone(), known);
            }
        }
        let mut names: BTreeMap<String, usize> = BTreeMap::new();
        for key in self.options.keys() {
            *names.entry(format!("CLAUDE_PLUGIN_OPTION_{}", key.to_uppercase())).or_default() += 1;
        }
        let path = match self.form {
            Ecosystem::Opencode => "package.json",
            Ecosystem::Codex if self.has(PORTABLE_MANIFEST) => PORTABLE_MANIFEST,
            Ecosystem::Codex => CODEX_MANIFEST,
            Ecosystem::Claude => CLAUDE_MANIFEST,
        };
        for name in names.into_iter().filter(|(_, options)| *options > 1).map(|(name, _)| name) {
            let message = format!("Plugin option environment name is ambiguous: {name}");
            self.note(path, Some("/userConfig"), INVALID, &message);
        }
    }

    /// Has the document `path` say `text` at `pointer`.
    fn write(&mut self, path: &str, pointer: &str, text: String) {
        if let Some(said) = self.documents.get_mut(path).and_then(|document| document.pointer_mut(pointer)) {
            *said = text.into();
            self.changed.insert(path.to_owned());
        }
    }

    /// An app of ChatGPT is known by a number there, which is no server anybody can reach.
    fn note_apps(&mut self) {
        if self.form != Ecosystem::Codex || !self.has(".app.json") {
            return;
        }
        let apps = self.document(".app.json").and_then(|mut document| document.get_mut("apps").map(Value::take));
        for (name, app) in apps.as_ref().and_then(Value::as_object).into_iter().flatten() {
            if app.get("id").is_some_and(Value::is_string) {
                let field = format!("/apps/{}", escaped(name));
                let message = "An application identifier is not an MCP definition";
                self.note(".app.json", Some(&field), "unresolved-app-id", message);
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
