//! What a package's host code is bound to: the stable identity of its source and, for a copied
//! package, the sealed runtime tree the engine loads it from (ADR-040#host-code).
//!
//! The rules are `prepareHostCode` of the desktop client (`packages/ui-mac/src/main/host-code-prepare.ts`):
//! the runtime is the package's files, a `package.json` when it ships none, the packages of npm that asks for and one
//! load shim per entry. A copy of what it points at stands in the place of every link, so that nothing leads out. The
//! digest names a tree of this host only. Nothing here evaluates a module, and no script of a package runs.
//!
//! Where that client judged all the TypeScript of a package, only that of one which starts with some counts here.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::ContentDigest;
use codepuppy_contracts::primitives::Sha256Digest;
use serde_json::{Value, json};

use crate::admission::canonical_json;
use crate::conversion::plugin::{Node, Tree};
use crate::definition::PackageDefinition;
use crate::mirrors::DownloadMirrors;
use crate::package_validator::{ArchiveEntry, ArchiveNode, package_content_digest, real_path};
use crate::sources::LARGEST_FOLDER;
use crate::to_install::Files;

const HOST_PLUGIN: &str = "opencode-plugin";
const FOLDER_MODE: u32 = 0o555;
const FILE_MODE: u32 = 0o444;
/// The module the engine loads from the directory the runtime snapshot names for an entry.
pub const LOAD_SHIM: &str = "server.mjs";
const MANIFEST: &str = "package.json";
/// Where npm writes down what it laid out: in the first where a package brings that itself.
const LOCKS: [&str; 2] = ["npm-shrinkwrap.json", "package-lock.json"];
/// The same for itself, beside the packages.
const KEPT_BY_NPM: &str = "node_modules/.package-lock.json";
const MODULES: &str = "node_modules";
const DEFAULT_PACKAGE_JSON: &[u8] = br#"{"private":true,"type":"module"}"#;
/// What anything takes on the disk at least.
const BLOCK: usize = 4096;
/// npm fetches and unpacks what is asked for and does nothing else, whatever the settings of the user or of the package
/// say.
const INSTALL: [&str; 14] = [
    "install",
    "--ignore-scripts",
    "--omit=dev",
    "--save",
    "--save-prod",
    "--save-exact",
    "--package-lock",
    "--no-package-lock-only",
    "--no-global",
    "--no-dry-run",
    "--no-audit",
    "--no-fund",
    "--no-update-notifier",
    "--logs-max=0",
];
/// Prints the first of the files it is given that Node cannot make JavaScript of by leaving out the types: one with an
/// enum, a namespace or a field declared in the parameters of a constructor.
const UNFIT: &str = r#"import { readFileSync } from "node:fs"
import { stripTypeScriptTypes } from "node:module"
for (const file of process.argv.slice(1))
  try { stripTypeScriptTypes(readFileSync(file, "utf8")) } catch { console.log(file); break }"#;
/// Prints where the module of a package lies that an engine loads: `<package>/server`, or else the package itself
/// (`resolve` of `packages/plugin/src/host.ts`).
const WHERE: &str = r#"import { statSync } from "node:fs"
import { relative, sep } from "node:path"
import { fileURLToPath } from "node:url"
const name = process.argv[1]
const missing = (error) => ["ENOENT", "ENOTDIR", "ERR_MODULE_NOT_FOUND"].includes(error.code)
const module = (specifier) => {
  for (const ending of ["", ".ts", ".tsx", ".js", ".jsx", ".mts", ".mjs", ".cts", ".cjs"])
    try {
      const file = fileURLToPath(import.meta.resolve(specifier + ending))
      if (statSync(file).isFile()) return file
    } catch (error) { if (!missing(error)) return }
}
const file = module(name + "/server") ?? module(name)
if (file) console.log(relative(process.cwd(), file).split(sep).join("/"))"#;

/// Why a package's host code cannot be prepared here.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HostCodeRefusal {
    #[error("the package does not say where its code comes from")]
    SourceUnknown,
    /// It may come another time.
    #[error("what the package's code needs could not be fetched: {0}")]
    Unready(String),
    #[error("the package's code is TypeScript that cannot be loaded here")]
    Unsupported { path: String },
    #[error("the package's code leads out of its folder")]
    LeadsOut { path: String },
    #[error("npm has something else under the version of the package")]
    Changed { package: String },
    #[error("the package's code is too large")]
    TooLarge,
    #[error("the package names a code file it does not carry")]
    MissingTarget { path: String },
}

/// What code is prepared with that takes more than its own files: the npm and the Node of this application.
pub trait CodeTools: Send + Sync {
    /// A folder of its own with `tree` in it, gone with what comes back. npm downloads from the `mirrors` where the user
    /// says nothing else.
    fn unpack(&self, tree: &Tree, mirrors: Option<&DownloadMirrors>) -> Result<Box<dyn Workplace + '_>, String>;
    /// Reads JSON with comments.
    fn read_jsonc(&self, content: &[u8]) -> Option<Value>;
}

/// The folder some code is prepared in. What fails says why.
pub trait Workplace {
    fn npm(&self, arguments: &[&str]) -> Result<(), String>;
    /// Runs the module `program` with `arguments`, and comes back with what it prints.
    fn node(&self, program: &str, arguments: &[&str]) -> Result<String, String>;
    /// All that is there now.
    fn tree(&self) -> Result<Tree, HostCodeRefusal>;
}

/// The sealed runtime tree of a package's host code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostCodeRuntime {
    pub digest: ContentDigest,
    pub files: Files,
}

/// The code of a package that is about to be installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedCode {
    /// What the consent to it is bound to.
    pub source: String,
    /// What an engine is told to load.
    pub runtime: HostCodeRuntime,
}

impl PreparedCode {
    /// That of `definition`, whose `files` are here; `None` for one that runs none.
    pub fn of(
        definition: &PackageDefinition,
        files: &Files,
        tools: (Option<&dyn CodeTools>, Option<&DownloadMirrors>),
    ) -> Result<Option<Self>, HostCodeRefusal> {
        if !definition.host_code {
            return Ok(None);
        }
        let definition = serde_json::from_str(&definition.json).map_err(|_| HostCodeRefusal::SourceUnknown)?;
        let source = source_key(&definition).ok_or(HostCodeRefusal::SourceUnknown)?;
        let runtime = prepare_runtime(&definition, files, tools)?;
        Ok(Some(Self { source, runtime }))
    }
}

/// The identity a host-code consent is bound to: of a folder where it really is, by which it was read. `None` for a
/// source the definition leaves incomplete.
pub fn source_key(definition: &Value) -> Option<String> {
    let source = definition.get("source")?;
    let text = |field: &str| source.get(field).and_then(Value::as_str);
    let locator = text("locator")?;
    match text("kind")? {
        "listing" | "bundled" => Some(format!("catalog:{locator}")),
        "npm" => Some(format!("npm:{locator}")),
        "folder" => Some(locator.to_owned()),
        "git" | "marketplace" => Some(canonical_json(&json!({
            "repository": text("repository").unwrap_or(locator),
            "path": text("pluginPath").unwrap_or_default(),
        }))),
        _ => None,
    }
}

/// What an entry of a definition has the engine load.
#[derive(Clone, Copy)]
enum Target<'a> {
    File(&'a str),
    Npm { package: &'a str, version: &'a str, integrity: &'a str },
}

/// The entries of `definition` with code, each by its id.
fn targets(definition: &Value) -> Vec<(&str, Target<'_>)> {
    let entries = definition.get("entries").and_then(Value::as_array).into_iter().flatten();
    let code = entries.filter(|entry| entry.get("kind").and_then(Value::as_str) == Some(HOST_PLUGIN));
    code.map(|entry| {
        let text = |at: &str| entry.pointer(at).and_then(Value::as_str).unwrap_or_default();
        let of_npm = || Target::Npm {
            package: text("/target/package"),
            version: text("/target/version"),
            integrity: text("/target/integrity"),
        };
        let is_file = text("/target/kind") == "file";
        (text("/id"), if is_file { Target::File(text("/target/entry")) } else { of_npm() })
    })
    .collect()
}

fn is_of_npm(path: &str) -> bool {
    path.split('/').any(|name| name == MODULES)
}

fn ends_in(path: &str, endings: &[&str]) -> bool {
    path.rsplit_once('.').is_some_and(|(_, ending)| endings.contains(&ending))
}

/// Whether an engine has to make JavaScript of the file at `path` first.
fn is_typescript(path: &str) -> bool {
    let is_declaration = [".d.ts", ".d.mts", ".d.cts"].iter().any(|ending| path.ends_with(ending));
    !is_declaration && ends_in(path, &["ts", "tsx", "mts", "cts", "jsx"])
}

fn is_link(node: &Node) -> bool {
    matches!(node, Node::Link { .. })
}

fn file(content: Vec<u8>) -> Node {
    Node::File { mode: FILE_MODE, content }
}

/// What the package brings itself.
fn own_tree(definition: &Value, files: &Files) -> Tree {
    let nodes = definition.get("tree").and_then(Value::as_array).into_iter().flatten();
    let links = nodes.filter_map(|node| {
        let text = |field: &str| Some(node.get(field)?.as_str()?.to_owned());
        (node.get("kind")? == "symlink").then_some((text("path")?, Node::Link { target: text("target")? }))
    });
    links.chain(files.iter().map(|(path, content)| (path.clone(), file(content.clone())))).collect()
}

/// The folders around `path`, the outermost first.
fn around(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').filter_map(|(at, _)| path.get(..at))
}

/// `tree` with a copy of what it points at in the place of every link. One that leads out of it or into itself is
/// refused, and one that points at nothing is left out.
fn without_links(mut tree: Tree) -> Result<Tree, HostCodeRefusal> {
    let links = tree.iter().filter_map(|(path, node)| match node {
        Node::Link { target } => Some((path.as_str(), target.as_str())),
        Node::Folder { .. } | Node::File { .. } => None,
    });
    let links: BTreeMap<&str, &str> = links.collect();
    let (mut copies, mut left) = (Tree::new(), LARGEST_FOLDER);
    // Each with where its copy goes and the folders it is in, by which one that leads into itself is known.
    let folders = |path: &str| [""].into_iter().chain(around(path)).map(str::to_owned).collect::<Vec<_>>();
    let mut due: Vec<_> = links.keys().map(|path| ((*path).to_owned(), (*path).to_owned(), folders(path))).collect();
    while let Some((from, to, inside)) = due.pop() {
        let out = || HostCodeRefusal::LeadsOut { path: from.clone() };
        let at = real_path(&from, &links).map_err(|_| out())?;
        if inside.contains(&at) {
            return Err(out());
        }
        let below = format!("{at}/");
        let inner = tree.range(below.clone()..);
        let inner = inner.map_while(|(path, node)| Some((path, format!("{to}/{}", path.strip_prefix(&below)?), node)));
        let itself = tree.get_key_value(&at).map(|(path, node)| (path, to.clone(), node));
        for (path, to, node) in itself.into_iter().chain(inner) {
            let size = if let Node::File { content, .. } = node { content.len() } else { 0 };
            left = left.checked_sub(size.saturating_add(BLOCK)).ok_or(HostCodeRefusal::TooLarge)?;
            if is_link(node) {
                let within = around(path).skip_while(|folder| folder.len() < at.len()).map(str::to_owned);
                due.push((path.clone(), to, inside.iter().cloned().chain(within).collect()));
            } else {
                copies.insert(to, node.clone());
            }
        }
    }
    tree.retain(|_, node| !is_link(node));
    tree.extend(copies);
    Ok(tree)
}

/// Whether what `place` names, a path or what npm writes for one, is not in the folder it is named in.
fn leads_out(place: &str) -> bool {
    let path = place.strip_prefix("file:").unwrap_or(place);
    let mut depth = 0_usize;
    path.starts_with(['/', '~', '\\'])
        || path.split(['/', '\\']).any(|name| match name {
            "" | "." => false,
            ".." => depth.checked_sub(1).map(|less| depth = less).is_none(),
            _ => {
                depth += 1;
                false
            }
        })
}

/// The `package.json` of `tree` as npm gets it, without what only its authors need, where it asks for any package. One
/// that is to come from this computer has to be in the folder.
fn asked_of_npm(tree: &Tree) -> Result<Option<Vec<u8>>, HostCodeRefusal> {
    let Some(Node::File { content, .. }) = tree.get(MANIFEST) else { return Ok(None) };
    let content = content.strip_prefix("\u{feff}".as_bytes()).unwrap_or(content);
    let Ok(Value::Object(mut manifest)) = serde_json::from_slice(content) else { return Ok(None) };
    manifest.remove("devDependencies");
    let mut asks = manifest.contains_key("workspaces");
    for field in ["dependencies", "optionalDependencies", "peerDependencies"] {
        for (name, place) in manifest.get(field).and_then(Value::as_object).into_iter().flatten() {
            asks = true;
            let place = place.as_str().unwrap_or_default();
            let is_path = ["file:", "./", "../", "/", "~/"].iter().any(|start| place.starts_with(start));
            if place.starts_with("link:") || (is_path && leads_out(place)) {
                return Err(HostCodeRefusal::LeadsOut { path: name.clone() });
            }
        }
    }
    Ok(asks.then(|| Value::Object(manifest).to_string().into_bytes()))
}

/// Whether what npm wrote down of `tree` is all in there, and the packages of `targets` are those the package names.
fn check_lock(tree: &Tree, targets: &[(&str, Target<'_>)]) -> Result<(), HostCodeRefusal> {
    let lock = LOCKS.iter().find_map(|lock| tree.get(*lock)).and_then(|node| match node {
        Node::File { content, .. } => serde_json::from_slice::<Value>(content).ok(),
        Node::Folder { .. } | Node::Link { .. } => None,
    });
    let installed = lock.as_ref().and_then(|lock| lock.get("packages")?.as_object());
    let installed = installed.ok_or_else(|| HostCodeRefusal::Unready(String::from("npm wrote no lock")))?;
    for (path, package) in installed {
        let from = package.get("resolved").and_then(Value::as_str).unwrap_or_default();
        let is_here = package.get("link").is_some() || from.starts_with("file:");
        if leads_out(path) || (is_here && leads_out(from)) {
            return Err(HostCodeRefusal::LeadsOut { path: path.clone() });
        }
    }
    for (_, target) in targets {
        let Target::Npm { package, version, integrity } = target else { continue };
        let found = installed.get(&format!("{MODULES}/{package}"));
        let is = |field: &str, wanted: &str| found.and_then(|found| found.get(field)?.as_str()) == Some(wanted);
        if !is("version", version) || !is("integrity", integrity) {
            return Err(HostCodeRefusal::Changed { package: (*package).to_owned() });
        }
    }
    Ok(())
}

/// Whether an engine can load the package's own TypeScript in `place`, where that has `tree`. It leaves out the types
/// and goes by no setting.
fn check_typescript(tree: &Tree, tools: &dyn CodeTools, place: &dyn Workplace) -> Result<(), HostCodeRefusal> {
    let unfit = |path: &str| Err(HostCodeRefusal::Unsupported { path: path.to_owned() });
    let mut judged = Vec::new();
    for (path, node) in tree.iter().filter(|(path, _)| !is_of_npm(path)) {
        let Node::File { content, .. } = node else { continue };
        let name = path.rsplit('/').next().unwrap_or(path);
        if name.starts_with("tsconfig") && name.ends_with(".json") {
            let settings = tools.read_jsonc(content);
            if settings.is_none_or(|settings| settings.pointer("/compilerOptions/paths").is_some()) {
                return unfit(path);
            }
        } else if is_typescript(path) {
            if ends_in(path, &["tsx", "jsx"]) {
                return unfit(path);
            }
            judged.push(path.as_str());
        }
    }
    for some in judged.chunks(1000) {
        let found = place.node(UNFIT, some).map_err(HostCodeRefusal::Unready)?;
        if !found.trim().is_empty() {
            return unfit(found.trim());
        }
    }
    Ok(())
}

/// The load shim of the entry whose module is `target`: two directories below the runtime root.
fn shim(target: &str) -> Vec<u8> {
    let specifier = Value::String(format!("../../{target}"));
    format!("export * from {specifier}\nexport {{ default }} from {specifier}\n").into_bytes()
}

/// The runtime tree of `definition`'s host code over the package's own `files`. What it takes beside those is fetched
/// with `tools`, from the `mirrors` where the user says nothing else.
pub fn prepare_runtime(
    definition: &Value,
    files: &Files,
    (tools, mirrors): (Option<&dyn CodeTools>, Option<&DownloadMirrors>),
) -> Result<HostCodeRuntime, HostCodeRefusal> {
    let targets = targets(definition);
    let of_npm = targets.iter().filter_map(|(_, target)| match target {
        Target::Npm { package, version, .. } => Some(format!("{package}@{version}")),
        Target::File(_) => None,
    });
    let of_npm: Vec<String> = of_npm.collect();
    // A package of npm comes from there with all it needs, as npm lays it out.
    let mut tree = if of_npm.is_empty() { own_tree(definition, files) } else { Tree::new() };
    tree.entry(MANIFEST.to_owned()).or_insert_with(|| file(DEFAULT_PACKAGE_JSON.to_vec()));
    let mut tree = without_links(tree)?;
    let starts_typescript =
        |(_, target): &(&str, Target<'_>)| matches!(target, Target::File(path) if is_typescript(path));
    let (is_typed, asked) = (targets.iter().any(starts_typescript), asked_of_npm(&tree)?);
    let needs_npm = asked.is_some() || !of_npm.is_empty();
    let own_manifest = asked.and_then(|asked| tree.insert(MANIFEST.to_owned(), file(asked)));
    let own_locks: Tree =
        LOCKS.iter().filter_map(|lock| Some(((*lock).to_owned(), tree.get(*lock)?.clone()))).collect();
    let mut modules = BTreeMap::new();
    if is_typed || needs_npm {
        let tools = tools.ok_or_else(|| HostCodeRefusal::Unready(String::from("this application carries no npm")))?;
        let place = tools.unpack(&tree, mirrors).map_err(HostCodeRefusal::Unready)?;
        if is_typed {
            check_typescript(&tree, tools, place.as_ref())?;
        }
        if needs_npm {
            let asked: Vec<&str> = INSTALL.into_iter().chain(of_npm.iter().map(String::as_str)).collect();
            place.npm(&asked).map_err(HostCodeRefusal::Unready)?;
            tree = place.tree()?;
            check_lock(&tree, &targets)?;
            // It says where the user has packages from, and no code reads it.
            tree.retain(|path, _| !LOCKS.contains(&&**path) && path != KEPT_BY_NPM);
            tree = without_links(tree)?;
        }
        for (_, target) in &targets {
            if let Target::Npm { package, .. } = target {
                let printed = place.node(WHERE, &[package]).map_err(HostCodeRefusal::Unready)?;
                modules.insert(*package, printed.trim_end().to_owned());
            }
        }
    }
    tree.extend(own_manifest.map(|own| (MANIFEST.to_owned(), own)).into_iter().chain(own_locks));
    for (id, target) in targets {
        let (module, named) = match target {
            Target::File(path) => (path, path),
            Target::Npm { package, .. } => (modules.get(package).map(String::as_str).unwrap_or_default(), package),
        };
        if !matches!(tree.get(module), Some(Node::File { .. })) {
            return Err(HostCodeRefusal::MissingTarget { path: named.to_owned() });
        }
        // No engine leaves out the types of what it finds there.
        if is_of_npm(module) && is_typescript(module) {
            return Err(HostCodeRefusal::Unsupported { path: module.to_owned() });
        }
        let id = Sha256Digest::hash_bytes(id.as_bytes()).to_hex();
        tree.insert(format!(".entries/{}/{LOAD_SHIM}", id.get(..32).unwrap_or(&id)), file(shim(module)));
    }
    Ok(sealed(tree))
}

/// Files alone, each with the folders it is in: they are what is written.
fn sealed(tree: Tree) -> HostCodeRuntime {
    let mut nodes = BTreeMap::new();
    let mut files = Files::new();
    for (path, node) in tree {
        let Node::File { content, .. } = node else { continue };
        let folders = around(&path).map(str::to_owned).collect::<Vec<_>>();
        nodes.extend(folders.into_iter().map(|folder| (folder, ArchiveNode::Directory { mode: FOLDER_MODE })));
        let bytes = u64::try_from(content.len()).unwrap_or(u64::MAX);
        let digest = Sha256Digest::hash_bytes(&content);
        nodes.insert(path.clone(), ArchiveNode::File { mode: FILE_MODE, bytes, digest });
        files.insert(path, content);
    }
    let tree: Vec<_> = nodes.into_iter().map(|(path, node)| ArchiveEntry { path, node }).collect();
    HostCodeRuntime { digest: package_content_digest(&tree), files }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
