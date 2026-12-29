//! The strict `PluginPackageV2` grammar (T08, ADR-028#source): `decodePluginPackageV2` of the kernel
//! (`packages/codepuppy-kernel/src/decoder.ts`), rule for rule, with its codes and places. A definition
//! one consumer reads is one every consumer reads: the engine leaves out a package with an entry it
//! cannot decode, so an install must not commit it first.
//!
//! Four things are not judged as the kernel does, because this crate carries no Unicode tables: a tree
//! digest counts as it is declared where the order of the nodes needs collation; localized text is not
//! checked for NFC; a sign-in callback may have a host name whose letters the tables would refuse
//! (`host.rs`); and an unknown field is named in key order when an object has several.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::ContentDigest;
use codepuppy_contracts::primitives::Sha256Digest;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::admission::{PACKAGE_SCHEMA, archive_tree};
use crate::package_validator::{KERNEL_REVISION, extension_name, may_be_digest_of, package_id_form, symlink_fault};
pub(crate) use shape::{Ecosystem, ImageName, image_name, integer, is_web_address};
use shape::{Object, UnknownField, names, optional_string, pointer, relative};

mod host;
mod shape;

/// The kernel's closed set of decoder findings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum KernelErrorCode {
    Schema,
    UnknownField,
    BadId,
    BadName,
    DuplicateEntry,
    PathEscape,
    MissingFile,
    RiskMismatch,
    KernelTooOld,
    TooManyEntries,
}

impl KernelErrorCode {
    /// The code as the kernel writes it.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Schema => "schema",
            Self::UnknownField => "unknown-field",
            Self::BadId => "bad-id",
            Self::BadName => "bad-name",
            Self::DuplicateEntry => "duplicate-entry",
            Self::PathEscape => "path-escape",
            Self::MissingFile => "missing-file",
            Self::RiskMismatch => "risk-mismatch",
            Self::KernelTooOld => "kernel-too-old",
            Self::TooManyEntries => "too-many-entries",
        }
    }
}

/// One finding: what is wrong and the JSON pointer of where.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KernelError {
    pub code: KernelErrorCode,
    pub path: String,
}

use KernelErrorCode as Code;

/// Most entries one package may carry.
const MAX_ENTRIES: usize = 256;
/// `TARGET_PLATFORMS` of the kernel.
const TARGET_PLATFORMS: [&str; 3] = ["darwin-arm64", "win32-x64", "win32-arm64"];
/// Bundled packages an app of kernel revision 8 or lower already ships; every other locator needs a
/// later one (`BUNDLED_LOCATOR_KERNEL_REVISION`).
const EARLIER_BUNDLED_LOCATORS: [&str; 4] = ["core-skills", "dev-kit", "office-mcp", "video-mcp"];
/// Places of this app a package text can name; only this app's own packages may.
const PRIVILEGED_BINDINGS: [&str; 4] = ["bundledNode", "bundledOfficePython", "appResources", "firstPartyCacheRoot"];

/// Who a package comes from, or whose format it is in, as a definition says it (`provider`).
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Provider {
    ClaudeCode,
    Codex,
    Opencode,
    McpRegistry,
    Skill,
    Bundled,
}

#[derive(Default)]
struct Errors(Vec<KernelError>);

impl Errors {
    fn add(&mut self, code: Code, path: impl Into<String>) {
        self.0.push(KernelError { code, path: path.into() });
    }

    fn add_if(&mut self, wrong: bool, code: Code, path: &str) {
        if wrong {
            self.add(code, path);
        }
    }

    /// Names every field of `object` that `allowed` does not.
    fn keys(&mut self, object: &Object, allowed: &[&str], path: &str) {
        for key in object.keys().filter(|key| !allowed.contains(&key.as_str())) {
            self.add(Code::UnknownField, format!("{path}/{}", pointer(key)));
        }
    }

    /// Whether `value` has the shape `check` describes.
    fn shape<'a>(
        &mut self,
        value: Option<&'a Value>,
        check: fn(&'a Value) -> Result<bool, UnknownField<'a>>,
        path: &str,
    ) -> bool {
        match value.map(|value| (value, check(value))) {
            Some((_, Ok(true))) => return true,
            Some((value, Err(unknown))) => {
                self.add(Code::UnknownField, format!("{path}{}", unknown.locate(value).unwrap_or_default()));
            }
            _ => self.add(Code::Schema, path),
        }
        false
    }
}

fn string<'a>(object: &'a Object, field: &str) -> Option<&'a str> {
    object.get(field).and_then(Value::as_str)
}

fn list<'a>(object: &'a Object, field: &str) -> Option<&'a [Value]> {
    object.get(field).and_then(Value::as_array).map(Vec::as_slice)
}

fn one_of(object: &Object, field: &str, allowed: &[&str]) -> bool {
    string(object, field).is_some_and(|value| allowed.contains(&value))
}

/// `Number.isSafeInteger(value) && value >= 1`.
fn revision(value: Option<&Value>) -> Option<i64> {
    integer(value).filter(|revision| *revision >= 1)
}

/// Whether `value` is a part a package can have.
pub(crate) fn is_entry(value: &Value) -> bool {
    matches!(shape::entry(value), Ok(true))
}

/// The revision a definition asks for when it is newer than this app's: nothing else of it may be
/// interpreted.
pub(crate) fn newer_revision(package: &Value) -> Option<i64> {
    let required = package.get("requires").and_then(|requires| requires.get("kernelRevision"));
    revision(required).filter(|revision| *revision > i64::from(KERNEL_REVISION))
}

/// Judges a whole definition. The findings are in the kernel's order.
pub fn decode_package(value: &Value) -> Result<(), Vec<KernelError>> {
    let mut errors = Errors::default();
    let Some(package) = value.as_object() else {
        errors.add(Code::Schema, "");
        return Err(errors.0);
    };
    if newer_revision(value).is_some() {
        errors.add(Code::KernelTooOld, "/requires/kernelRevision");
        return Err(errors.0);
    }
    check_identity(package, &mut errors);
    check_origin(package, &mut errors);
    let contents = check_contents(package, &mut errors);
    let executables = check_entries(package, &contents, &mut errors);
    check_executables(package, &executables, &mut errors);
    check_settings(package, &mut errors);
    check_secrets(package, &mut errors);
    check_diagnostics(package, &mut errors);
    if errors.0.is_empty() && needs_revision_eight(package) {
        let declared = package.get("requires").and_then(|requires| requires.get("kernelRevision"));
        errors.add_if(revision(declared).is_none_or(|declared| declared < 8), Code::Schema, "/requires/kernelRevision");
    }
    if errors.0.is_empty() { Ok(()) } else { Err(errors.0) }
}

fn check_identity(package: &Object, errors: &mut Errors) {
    let fields = [
        "schema",
        "id",
        "provider",
        "name",
        "version",
        "description",
        "presentation",
        "source",
        "entries",
        "secrets",
        "options",
        "defaults",
        "diagnostics",
        "ownership",
        "requires",
        "risk",
        "materialization",
        "tree",
        "treeDigest",
        "platformTrees",
        "link",
    ];
    errors.keys(package, &fields, "");
    errors.add_if(string(package, "schema") != Some(PACKAGE_SCHEMA), Code::Schema, "/schema");
    errors.add_if(!string(package, "id").is_some_and(package_id_form), Code::BadId, "/id");
    errors.add_if(!names::<Provider>(package.get("provider")), Code::Schema, "/provider");
    errors.add_if(!string(package, "name").is_some_and(extension_name), Code::BadName, "/name");
    let texts = optional_string(package.get("version")) && optional_string(package.get("description"));
    errors.add_if(!texts, Code::Schema, "");
    let Some(presentation) = package.get("presentation") else { return };
    let Some(presentation) = presentation.as_object() else {
        errors.add(Code::Schema, "/presentation");
        return;
    };
    let fields = ["displayName", "category", "license", "tools", "runtimeDep", "locales"];
    errors.keys(presentation, &fields, "/presentation");
    let shown = |value: &Value| shape::bounded(Some(value), 256);
    for field in ["displayName", "category", "license", "runtimeDep"] {
        let valid = presentation.get(field).is_none_or(shown);
        errors.add_if(!valid, Code::Schema, &format!("/presentation/{field}"));
    }
    let tools = |tools: &Value| tools.as_array().is_some_and(|tools| tools.iter().all(shown));
    errors.add_if(!presentation.get("tools").is_none_or(tools), Code::Schema, "/presentation/tools");
    if let Some(locales) = presentation.get("locales") {
        check_locales(locales, errors);
    }
}

fn check_locales(locales: &Value, errors: &mut Errors) {
    const PATH: &str = "/presentation/locales";
    let Some(locales) = locales.as_object() else {
        errors.add(Code::Schema, PATH);
        return;
    };
    errors.keys(locales, &["zh", "en"], PATH);
    // Lengths count characters here, unlike everywhere else.
    let localized = |value: Option<&Value>, max: usize| {
        value
            .and_then(Value::as_str)
            .is_some_and(|text| !text.is_empty() && text.chars().count() <= max && !text.chars().any(char::is_control))
    };
    for (locale, copy) in locales.iter().filter(|(locale, _)| matches!(locale.as_str(), "zh" | "en")) {
        let at = format!("{PATH}/{locale}");
        let Some(copy) = copy.as_object() else {
            errors.add(Code::Schema, at);
            continue;
        };
        errors.keys(copy, &["displayName", "description", "toolDescriptions"], &at);
        for (field, max) in [("displayName", 80), ("description", 500)] {
            errors.add_if(!localized(copy.get(field), max), Code::Schema, &format!("{at}/{field}"));
        }
        let at = format!("{at}/toolDescriptions");
        match copy.get("toolDescriptions") {
            None => {}
            Some(Value::Object(tools)) => {
                for (tool, description) in tools {
                    let valid = localized(Some(description), 256);
                    errors.add_if(!valid, Code::Schema, &format!("{at}/{}", pointer(tool)));
                }
            }
            Some(_) => errors.add(Code::Schema, at),
        }
    }
}

fn check_origin(package: &Object, errors: &mut Errors) {
    match package.get("source").and_then(Value::as_object) {
        None => errors.add(Code::Schema, "/source"),
        Some(source) => {
            let bundled = string(source, "kind") == Some("bundled");
            let fields = [
                "kind",
                "locator",
                "repository",
                "commit",
                "pluginPath",
                "ecosystem",
                "entryName",
                "command",
                "serverName",
                "version",
                "integrity",
            ];
            errors.keys(source, if bundled { &fields[..2] } else { &fields }, "/source");
            let kinds = ["folder", "git", "listing", "marketplace", "mcp-registry", "npm", "created", "bundled"];
            let valid = one_of(source, "kind", &kinds)
                && string(source, "locator").is_some()
                && source.values().all(Value::is_string)
                && (!source.contains_key("ecosystem") || names::<Ecosystem>(source.get("ecosystem")));
            errors.add_if(!valid, Code::Schema, "/source");
            errors.add_if(bundled && !relative(source.get("locator")), Code::PathEscape, "/source/locator");
        }
    }
    match package.get("ownership").and_then(Value::as_object) {
        None => errors.add(Code::Schema, "/ownership"),
        Some(ownership) => {
            errors.keys(ownership, &["authored", "curated", "distributed", "supportTier"], "/ownership");
            let valid = string(ownership, "authored").is_some()
                && ownership.get("curated").is_some_and(Value::is_boolean)
                && one_of(ownership, "distributed", &["codepuppy", "third-party"])
                && one_of(ownership, "supportTier", &["first-party", "curated", "community"]);
            errors.add_if(!valid, Code::Schema, "/ownership");
        }
    }
    match package.get("requires").and_then(Value::as_object) {
        None => errors.add(Code::Schema, "/requires"),
        Some(requires) => {
            errors.keys(requires, &["kernelRevision", "platforms"], "/requires");
            let known = |platform: &Value| matches!(platform.as_str(), Some("darwin" | "win32"));
            let platforms = |value: &Value| value.as_array().is_some_and(|platforms| platforms.iter().all(known));
            let valid =
                revision(requires.get("kernelRevision")).is_some() && requires.get("platforms").is_none_or(platforms);
            errors.add_if(!valid, Code::Schema, "/requires");
        }
    }
    match package.get("risk").and_then(Value::as_object) {
        None => errors.add(Code::Schema, "/risk"),
        Some(risk) => {
            errors.keys(risk, &["hostCode"], "/risk");
            let declared = risk.get("hostCode").and_then(Value::as_bool);
            errors.add_if(declared.is_none(), Code::Schema, "/risk/hostCode");
            let actual = list(package, "entries")
                .map(|entries| entries.iter().any(|entry| kind_of(entry) == Some("opencode-plugin")));
            errors.add_if(actual.is_some() && declared != actual, Code::RiskMismatch, "/risk/hostCode");
        }
    }
}

fn kind_of(value: &Value) -> Option<&str> {
    value.get("kind").and_then(Value::as_str)
}

fn path_of(value: &Value) -> Option<&str> {
    value.get("path").and_then(Value::as_str)
}

/// Judges how the files are carried and returns the kind of every file and link by its path.
fn check_contents<'a>(package: &'a Object, errors: &mut Errors) -> BTreeMap<&'a str, &'a str> {
    let named = |node: &'a Value| Some((path_of(node)?, kind_of(node).unwrap_or_default()));
    let mut contents = BTreeMap::new();
    let copied = match string(package, "materialization") {
        Some("copy") => {
            errors.add_if(package.contains_key("link"), Code::Schema, "/link");
            check_tree(package, errors);
            let nodes = list(package, "tree").unwrap_or_default();
            contents.extend(nodes.iter().filter_map(named).filter(|(_, kind)| *kind != "directory"));
            true
        }
        Some("link") => {
            let copy = package.contains_key("tree") || package.contains_key("treeDigest");
            errors.add_if(copy, Code::Schema, "/tree");
            errors.shape(package.get("link"), shape::link, "/link");
            let nodes = package.get("link").and_then(|link| link.get("topLevel")).and_then(Value::as_array);
            contents.extend(nodes.into_iter().flatten().filter_map(named));
            false
        }
        _ => {
            errors.add(Code::Schema, "/materialization");
            false
        }
    };
    if let Some(platforms) = package.get("platformTrees") {
        if copied {
            check_platform_trees(platforms, list(package, "tree").unwrap_or_default(), errors);
        } else {
            errors.add(Code::Schema, "/platformTrees");
        }
    }
    contents
}

fn check_tree(package: &Object, errors: &mut Errors) {
    let valid = errors.shape(package.get("tree"), shape::tree, "/tree");
    let nodes = list(package, "tree").unwrap_or_default();
    let target_of = |node: &'_ Value| node.get("target").and_then(Value::as_str).map(str::to_owned);
    let links: Vec<(usize, &str, String)> = nodes
        .iter()
        .enumerate()
        .filter(|(_, node)| kind_of(node) == Some("symlink"))
        .filter_map(|(index, node)| Some((index, path_of(node)?, target_of(node)?)))
        .collect();
    let symlinks: BTreeMap<&str, &str> = links.iter().map(|(_, path, target)| (*path, target.as_str())).collect();
    for (index, node) in nodes.iter().enumerate().filter(|(_, node)| node.is_object()) {
        errors.add_if(!relative(node.get("path")), Code::PathEscape, &format!("/tree/{index}/path"));
        let escapes =
            links.iter().any(|(at, path, target)| *at == index && symlink_fault(path, target, &symlinks).is_some());
        errors.add_if(escapes, Code::PathEscape, &format!("/tree/{index}/target"));
    }
    errors.add_if(valid && !digest_matches(package.get("treeDigest"), nodes), Code::Schema, "/treeDigest");
}

/// Whether `declared` is the digest of `nodes`, a valid tree, as far as that can be told.
fn digest_matches(declared: Option<&Value>, nodes: &[Value]) -> bool {
    let Ok(archive) = archive_tree(nodes) else { return false };
    let declared = declared.filter(|declared| shape::digest(Some(declared))).and_then(Value::as_str);
    let declared = declared.and_then(|declared| Sha256Digest::parse_prefixed(declared).ok());
    declared.is_some_and(|declared| may_be_digest_of(&ContentDigest::new(declared), &archive))
}

/// Revision 5: each platform adds files to the common tree and names its native executables.
fn check_platform_trees(platforms: &Value, common: &[Value], errors: &mut Errors) {
    let Some(platforms) = platforms.as_object().filter(|platforms| !platforms.is_empty()) else {
        errors.add(Code::Schema, "/platformTrees");
        return;
    };
    let valid = |nodes: &[Value]| matches!(shape::tree(&Value::Array(nodes.to_vec())), Ok(true));
    let common = Some(common).filter(|common| valid(common));
    let mut names = BTreeSet::new();
    for (platform, item) in platforms {
        let path = format!("/platformTrees/{}", pointer(platform));
        if !TARGET_PLATFORMS.contains(&platform.as_str()) {
            errors.add(Code::UnknownField, path);
            continue;
        }
        let Some(item) = item.as_object() else {
            errors.add(Code::Schema, path);
            continue;
        };
        errors.keys(item, &["tree", "treeDigest", "executables"], &path);
        let at = format!("{path}/tree");
        let tree = errors.shape(item.get("tree"), shape::tree, &at).then(|| list(item, "tree").unwrap_or_default());
        if let Some(tree) = tree {
            errors.add_if(tree.iter().any(|node| kind_of(node) == Some("symlink")), Code::Schema, &at);
            let sealed = digest_matches(item.get("treeDigest"), tree);
            errors.add_if(!sealed, Code::Schema, &format!("{path}/treeDigest"));
            let conflicts = common.is_some_and(|common| !valid(&[common, tree].concat()));
            errors.add_if(conflicts, Code::Schema, &at);
        }
        let at = format!("{path}/executables");
        let Some(executables) = item.get("executables").and_then(Value::as_object) else {
            errors.add(Code::Schema, at);
            continue;
        };
        errors.add_if(executables.is_empty(), Code::MissingFile, &at);
        names.insert(executables.keys().collect::<Vec<_>>());
        for (name, file) in executables {
            let at = format!("{at}/{}", pointer(name));
            let node = tree.and_then(|tree| tree.iter().find(|node| node.get("path") == Some(file)));
            let node = node.filter(|node| shape::executable_name(name) && kind_of(node) == Some("file"));
            let Some(node) = node else {
                errors.add(Code::MissingFile, at);
                continue;
            };
            errors.add_if(integer(node.get("mode")).unwrap_or_default() & 0o111 == 0, Code::Schema, &at);
            let windows_name = path_of(node).unwrap_or_default().to_ascii_lowercase().ends_with(".exe");
            errors.add_if(windows_name != platform.starts_with("win32-"), Code::Schema, &at);
        }
    }
    errors.add_if(names.len() > 1, Code::Schema, "/platformTrees");
}

// ── entries ──────────────────────────────────────────────────────────────────────────────

/// One `{ executable }` part of a text. `placed` holds for its one legal position: a whole word of a
/// local connector's command.
struct Executable {
    name: String,
    path: String,
    placed: bool,
}

/// Every text of an entry with its place, never free-form JSON a text only happens to resemble.
pub(crate) fn entry_texts(entry: &Value) -> Vec<(String, &Value)> {
    let mut texts = Vec::new();
    let mut add = |at: &str| {
        if let Some(text) = entry.pointer(at) {
            texts.push((at.to_owned(), text));
        }
    };
    add("/instruction");
    match kind_of(entry) {
        Some("monitor") => add("/command"),
        Some("hook") => ["/hook/prompt", "/hook/command"].into_iter().for_each(add),
        Some("mcp") => ["/cwd", "/url", "/oauth/oauth/clientSecret"].into_iter().for_each(add),
        Some("lsp") => ["/server/command", "/server/workspaceFolder"].into_iter().for_each(add),
        _ => {}
    }
    let lists = ["/command", "/hook/args", "/server/args"];
    let maps = [
        "/environment",
        "/headers",
        "/server/env",
        "/server/initializationOptions/bindings",
        "/server/settings/bindings",
    ];
    let connector = kind_of(entry) == Some("mcp");
    for at in lists.into_iter().filter(|at| *at != "/command" || connector) {
        let items = entry.pointer(at).and_then(Value::as_array).into_iter().flatten().enumerate();
        texts.extend(items.map(|(index, text)| (format!("{at}/{index}"), text)));
    }
    for at in maps {
        let items = entry.pointer(at).and_then(Value::as_object).into_iter().flatten();
        texts.extend(items.map(|(key, text)| (format!("{at}/{}", pointer(key)), text)));
    }
    let dependencies = entry.get("dependencies").and_then(Value::as_array).into_iter().flatten().enumerate();
    texts.extend(dependencies.filter_map(|(at, item)| Some((format!("/dependencies/{at}/url"), item.get("url")?))));
    texts
}

/// Calls `visit` with every part of `text`, the defaults of environment variables included.
pub(crate) fn text_parts<'a>(text: &'a Value, path: &str, visit: &mut impl FnMut(&'a Object, String)) {
    for (index, part) in text.as_array().into_iter().flatten().enumerate() {
        let Some(part) = part.as_object() else { continue };
        let at = format!("{path}/{index}");
        if let Some(default) = part.get("environment").and_then(|variable| variable.get("default")) {
            text_parts(default, &format!("{at}/environment/default"), visit);
        }
        visit(part, at);
    }
}

fn first_party(package: &Object, tiers: &[&str]) -> bool {
    package.get("ownership").and_then(Value::as_object).is_some_and(|ownership| {
        string(ownership, "distributed") == Some("codepuppy") && one_of(ownership, "supportTier", tiers)
    })
}

fn check_entries(package: &Object, contents: &BTreeMap<&str, &str>, errors: &mut Errors) -> Vec<Executable> {
    let mut executables = Vec::new();
    let Some(entries) = list(package, "entries") else {
        errors.add(Code::Schema, "/entries");
        return executables;
    };
    errors.add_if(entries.len() > MAX_ENTRIES, Code::TooManyEntries, "/entries");
    let recipe = entries.iter().any(|entry| kind_of(entry) == Some("mcp") && entry.get("officialRecipe").is_some());
    let every_tier = ["first-party", "curated", "community"];
    let own = first_party(package, if recipe { &every_tier } else { &every_tier[..1] });
    let bundled =
        string(package, "provider") == Some("bundled") && package.get("source").and_then(kind_of) == Some("bundled");
    let linked = string(package, "materialization") == Some("link");
    let copied = string(package, "materialization") == Some("copy");
    let mut seen = BTreeSet::new();
    for (index, value) in entries.iter().enumerate() {
        let path = format!("/entries/{index}");
        let valid = errors.shape(Some(value), shape::entry, &path);
        let Some(entry) = value.as_object() else { continue };
        for (at, text) in entry_texts(value).into_iter().filter(|_| valid) {
            let word = at.starts_with("/command/") && text.as_array().is_some_and(|parts| parts.len() == 1);
            text_parts(text, &format!("{path}{at}"), &mut |part, place| {
                if let Some(binding) = string(part, "binding").filter(|name| PRIVILEGED_BINDINGS.contains(name)) {
                    let shipped = matches!(binding, "bundledNode" | "bundledOfficePython");
                    let allowed = own && (shipped || bundled);
                    errors.add_if(!allowed, Code::Schema, &format!("{place}/binding"));
                }
                if let Some(name) = string(part, "executable") {
                    let placed = word && !place.contains("/environment/default/");
                    executables.push(Executable { name: name.to_owned(), path: format!("{place}/executable"), placed });
                }
            });
        }
        let kind = string(entry, "kind");
        let id = string(entry, "id");
        if let (Some("mcp"), Some(recipe), Some(secrets)) =
            (kind, entry.get("officialRecipe"), list(package, "secrets"))
        {
            let dbhub = matches!(recipe.as_str(), Some("dbhub-readonly-v1" | "dbhub-readonly-v2"));
            let expected = if dbhub { "DSN" } else { "GITHUB_PERSONAL_ACCESS_TOKEN" };
            let component = |need: &Value| need.get("componentId").and_then(Value::as_str).map(str::to_owned);
            let owned = |need: &&Value| component(need).is_some_and(|of| Some(of.as_str()) == id || of == "$package");
            let needs: Vec<_> =
                secrets.iter().filter(owned).map(|need| need.get("id").and_then(Value::as_str)).collect();
            errors.add_if(needs != [Some(expected)], Code::Schema, &format!("{path}/officialRecipe"));
        }
        errors.add_if(!relative(entry.get("sourcePath")), Code::PathEscape, &format!("{path}/sourcePath"));
        errors.add_if(id.is_some_and(|id| !seen.insert(id)), Code::DuplicateEntry, &format!("{path}/id"));
        if let Some(source) = string(entry, "sourcePath") {
            let held = if linked { source.split('/').next().unwrap_or_default() } else { source };
            errors.add_if(!contents.contains_key(held), Code::MissingFile, &format!("{path}/sourcePath"));
        }
        let target = entry.get("target").filter(|target| kind_of(target) == Some("file"));
        if let (Some("opencode-plugin"), Some(target)) = (kind, target) {
            let module = target.get("entry");
            let at = format!("{path}/target/entry");
            errors.add_if(!relative(module), Code::PathEscape, &at);
            let file = module.and_then(Value::as_str).and_then(|module| contents.get(module));
            errors.add_if(copied && file != Some(&"file"), Code::MissingFile, &at);
        }
    }
    executables
}

/// A native executable is this app's own, needs revision 5 and is only ever a whole command word.
fn check_executables(package: &Object, executables: &[Executable], errors: &mut Errors) {
    let platforms = package.get("platformTrees");
    if platforms.is_none() && executables.is_empty() {
        return;
    }
    let requires = |field: &str| package.get("requires").and_then(|requires| requires.get(field));
    errors.add_if(platforms.is_some() && requires("platforms").is_some(), Code::Schema, "/requires/platforms");
    let declared = revision(requires("kernelRevision"));
    errors.add_if(declared.is_none_or(|declared| declared < 5), Code::Schema, "/requires/kernelRevision");
    if !first_party(package, &["first-party"]) {
        if platforms.is_some() {
            errors.add(Code::Schema, "/platformTrees");
        } else {
            executables.iter().for_each(|part| errors.add(Code::Schema, part.path.clone()));
        }
    }
    let known = |name: &str| {
        TARGET_PLATFORMS.iter().any(|platform| {
            let tree = platforms.and_then(|platforms| platforms.get(*platform));
            tree.and_then(|tree| tree.get("executables")).is_some_and(|names| names.get(name).is_some())
        })
    };
    for part in executables {
        errors.add_if(!part.placed, Code::Schema, &part.path);
        errors.add_if(!known(&part.name), Code::Schema, &part.path);
    }
}

// ── settings, secrets and notices ────────────────────────────────────────────────────────

fn check_settings(package: &Object, errors: &mut Errors) {
    match package.get("options") {
        None => {}
        Some(Value::Object(options)) => {
            for (key, option) in options {
                errors.shape(Some(option), shape::option, &format!("/options/{}", pointer(key)));
            }
        }
        Some(_) => errors.add(Code::Schema, "/options"),
    }
    match package.get("defaults") {
        None => {}
        Some(Value::Object(defaults)) => {
            errors.keys(defaults, &["agent"], "/defaults");
            let agent = |agent: &Value| {
                agent.is_string()
                    && list(package, "entries")
                        .unwrap_or_default()
                        .iter()
                        .any(|entry| kind_of(entry) == Some("agent") && entry.get("id") == Some(agent))
            };
            errors.add_if(!defaults.get("agent").is_none_or(agent), Code::Schema, "/defaults/agent");
        }
        Some(_) => errors.add(Code::Schema, "/defaults"),
    }
}

fn check_secrets(package: &Object, errors: &mut Errors) {
    let Some(secrets) = list(package, "secrets") else {
        errors.add(Code::Schema, "/secrets");
        return;
    };
    let entry = |id: &str| {
        let mut entries = list(package, "entries").unwrap_or_default().iter();
        entries.any(|entry| entry.get("id").and_then(Value::as_str) == Some(id))
    };
    for (index, need) in secrets.iter().enumerate() {
        let path = format!("/secrets/{index}");
        let Some(need) = need.as_object() else {
            errors.add(Code::Schema, path);
            continue;
        };
        let fields = ["id", "componentId", "label", "description", "helpUrl", "optional", "targets"];
        errors.keys(need, &fields, &path);
        let named = string(need, "id").is_some()
            && string(need, "label").is_some()
            && string(need, "componentId").is_some_and(|component| component == "$package" || entry(component));
        errors.add_if(!named, Code::Schema, &path);
        let described = optional_string(need.get("description"))
            && optional_string(need.get("helpUrl"))
            && need.get("optional").is_none_or(Value::is_boolean);
        errors.add_if(!described, Code::Schema, &path);
        let Some(targets) = list(need, "targets") else {
            errors.add(Code::Schema, format!("{path}/targets"));
            continue;
        };
        for (index, target) in targets.iter().enumerate() {
            let path = format!("{path}/targets/{index}");
            let Some(target) = target.as_object() else {
                errors.add(Code::Schema, path);
                continue;
            };
            errors.keys(target, &["file", "pointer"], &path);
            errors.add_if(!relative(target.get("file")), Code::PathEscape, &format!("{path}/file"));
            errors.add_if(string(target, "pointer").is_none(), Code::Schema, &format!("{path}/pointer"));
        }
    }
}

fn check_diagnostics(package: &Object, errors: &mut Errors) {
    let Some(diagnostics) = list(package, "diagnostics") else {
        errors.add(Code::Schema, "/diagnostics");
        return;
    };
    let codes = [
        "invalid-definition",
        "missing-entry",
        "unresolved-app-id",
        "native-js-plugin",
        "unavailable-trigger",
        "unsupported-host-capability",
        "unsupported-setting",
    ];
    for (index, item) in diagnostics.iter().enumerate() {
        let path = format!("/diagnostics/{index}");
        let Some(item) = item.as_object() else {
            errors.add(Code::Schema, path);
            continue;
        };
        errors.keys(item, &["path", "field", "code", "sourceName", "message"], &path);
        let valid = string(item, "path").is_some()
            && optional_string(item.get("field"))
            && optional_string(item.get("sourceName"))
            && string(item, "message").is_some()
            && one_of(item, "code", &codes);
        errors.add_if(!valid, Code::Schema, &path);
    }
}

/// `requiredKernelRevision(package) === 8`: metadata only revision 8 reads, in a package no later
/// app is needed for.
fn needs_revision_eight(package: &Object) -> bool {
    let source = package.get("source").and_then(Value::as_object);
    let later = source.is_some_and(|source| {
        string(source, "kind") == Some("bundled") && !one_of(source, "locator", &EARLIER_BUNDLED_LOCATORS)
    });
    let any = |value: &Value, fields: &[&str]| fields.iter().any(|field| value.get(*field).is_some());
    let described = list(package, "secrets")
        .unwrap_or_default()
        .iter()
        .any(|need| any(need, &["description", "helpUrl", "optional"]));
    let entries = list(package, "entries").unwrap_or_default();
    !later
        && (described
            || entries.iter().any(|entry| {
                kind_of(entry) != Some("skill") && any(entry, &["display"])
                    || kind_of(entry) == Some("mcp") && any(entry, &["defaultEnabled", "declaredTools", "localApp"])
            }))
}
