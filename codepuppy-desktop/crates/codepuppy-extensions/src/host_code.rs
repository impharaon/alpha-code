//! What a package's host code is bound to: the stable identity of its source and, for a copied
//! package, the sealed runtime tree the engine loads it from (ADR-040#host-code).
//!
//! The rules are `prepareHostCode` of the desktop client (`packages/ui-mac/src/main/host-code-prepare.ts`):
//! the runtime is the package's files, a `package.json` when it ships none and one load shim per
//! entry; the lockfile npm leaves there is absent, because nothing is installed. The digest names a
//! tree of this host only. Nothing here evaluates a module. Code that needs its npm dependencies installed, or
//! TypeScript the engine must be able to strip, needs tools this crate does not have, so it is
//! refused by name instead of being prepared differently.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::ContentDigest;
use codepuppy_contracts::primitives::Sha256Digest;
use serde_json::{Value, json};

use crate::admission::canonical_json;
use crate::package_validator::{ArchiveEntry, ArchiveNode, package_content_digest};

const HOST_PLUGIN: &str = "opencode-plugin";
const RUNTIME_DIRECTORY_MODE: u32 = 0o555;
const RUNTIME_FILE_MODE: u32 = 0o444;
/// The module the engine loads from the directory the runtime snapshot names for an entry.
pub const LOAD_SHIM: &str = "server.mjs";
const DEFAULT_PACKAGE_JSON: &[u8] = br#"{"private":true,"type":"module"}"#;

/// Why a package's host code cannot be prepared here.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HostCodeRefusal {
    #[error("the package does not say where its code comes from")]
    SourceUnknown,
    #[error("the package's code is installed from npm, which this host cannot do")]
    NeedsNpm { package: String },
    #[error("the package's code needs a check this host cannot make")]
    Unsupported { path: String },
    #[error("the package names a code file it does not carry")]
    MissingTarget { path: String },
}

/// The sealed runtime tree of a package's host code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostCodeRuntime {
    pub digest: ContentDigest,
    pub files: BTreeMap<String, Vec<u8>>,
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

fn extension_is(path: &str, extensions: &[&str]) -> bool {
    path.rsplit_once('.').is_some_and(|(_, extension)| extensions.contains(&extension))
}

/// Files whose text decides whether the engine can load the code, which only a TypeScript parser
/// can judge.
fn needs_typescript(path: &str, content: &[u8]) -> bool {
    if path.split('/').any(|segment| segment == "node_modules") {
        return false;
    }
    let declaration = [".d.ts", ".d.mts", ".d.cts"].iter().any(|suffix| path.ends_with(suffix));
    if !declaration && extension_is(path, &["ts", "tsx", "mts", "cts", "jsx"]) {
        return true;
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    let config = name.starts_with("tsconfig") && name.ends_with(".json");
    // A tsconfig is JSON with comments; one that is not plain JSON, or maps paths, is not judged.
    config
        && serde_json::from_slice::<Value>(content)
            .map_or(true, |config| config.pointer("/compilerOptions/paths").is_some())
}

/// The load shim of the entry whose module is `target`: two directories below the runtime root.
fn shim(target: &str) -> Vec<u8> {
    let specifier = Value::String(format!("../../{target}"));
    format!("export * from {specifier}\nexport {{ default }} from {specifier}\n").into_bytes()
}

/// The runtime tree of `definition`'s host code over the package's own `files`.
pub fn prepare_runtime(
    definition: &Value,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<HostCodeRuntime, HostCodeRefusal> {
    let nodes = definition.get("tree").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    // A link is replaced by what it points at before the digest is taken; that needs the file system.
    if let Some(link) = nodes.iter().find(|node| node.get("kind").and_then(Value::as_str) == Some("symlink")) {
        let path = link.get("path").and_then(Value::as_str).unwrap_or_default().to_owned();
        return Err(HostCodeRefusal::Unsupported { path });
    }
    if let Some((path, _)) = files.iter().find(|(path, content)| needs_typescript(path, content)) {
        return Err(HostCodeRefusal::Unsupported { path: path.clone() });
    }
    let mut runtime = files.clone();
    runtime.entry(String::from("package.json")).or_insert_with(|| DEFAULT_PACKAGE_JSON.to_vec());
    let entries = definition.get("entries").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    for entry in entries.iter().filter(|entry| entry.get("kind").and_then(Value::as_str) == Some(HOST_PLUGIN)) {
        let text = |pointer: &str| entry.pointer(pointer).and_then(Value::as_str).unwrap_or_default();
        if text("/target/kind") != "file" {
            return Err(HostCodeRefusal::NeedsNpm { package: text("/target/package").to_owned() });
        }
        let target = text("/target/entry");
        if !files.contains_key(target) {
            return Err(HostCodeRefusal::MissingTarget { path: target.to_owned() });
        }
        let id = Sha256Digest::hash_bytes(text("/id").as_bytes()).to_hex();
        runtime.insert(format!(".entries/{}/{LOAD_SHIM}", &id[..32]), shim(target));
    }
    // A dependency tree beside the files would have to be installed, not copied.
    let manifest = runtime.get("package.json").and_then(|text| serde_json::from_slice::<Value>(text).ok());
    let dependencies = ["dependencies", "optionalDependencies", "peerDependencies"]
        .into_iter()
        .find_map(|kind| manifest.as_ref()?.get(kind)?.as_object()?.keys().next());
    if let Some(package) = dependencies {
        return Err(HostCodeRefusal::NeedsNpm { package: package.clone() });
    }
    let directories = nodes
        .iter()
        .filter(|node| node.get("kind").and_then(Value::as_str) == Some("directory"))
        .filter_map(|node| node.get("path").and_then(Value::as_str));
    let mut tree: BTreeMap<String, ArchiveNode> =
        directories.map(|path| (path.to_owned(), ArchiveNode::Directory { mode: RUNTIME_DIRECTORY_MODE })).collect();
    for (path, content) in &runtime {
        for (at, _) in path.match_indices('/') {
            tree.insert(path[..at].to_owned(), ArchiveNode::Directory { mode: RUNTIME_DIRECTORY_MODE });
        }
        let node = ArchiveNode::File {
            mode: RUNTIME_FILE_MODE,
            bytes: u64::try_from(content.len()).unwrap_or(u64::MAX),
            digest: Sha256Digest::hash_bytes(content),
        };
        tree.insert(path.clone(), node);
    }
    let tree: Vec<ArchiveEntry> = tree.into_iter().map(|(path, node)| ArchiveEntry { path, node }).collect();
    Ok(HostCodeRuntime { digest: package_content_digest(&tree), files: runtime })
}
