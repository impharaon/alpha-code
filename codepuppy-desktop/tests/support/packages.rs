//! Installable packages as the materializer hands them to the host, built from the published
//! preinstall seed. Each test binary uses part of it.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};

use codepuppy_contracts::entities::{ContentDigest, PackageId};
use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_desktop::DesktopHost;
use codepuppy_extensions::package_validator::{ArchiveEntry, ArchiveNode, package_content_digest};
use codepuppy_storage::packages_db::{
    ComponentRecord, DesiredState, GrantRecord, LedgerComponentKind, LedgerScope, Materialization, PackageInstall,
};
use serde_json::{Value, json};

pub const SOURCE_KEY: &str = "source:acme-guard";
pub const PLUGIN_ENTRY: &str = "plugin:hooks/guard.js";

pub fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

pub fn pid(id: &str) -> PackageId {
    PackageId::new(id).unwrap()
}

pub fn prefixed(digest: &Sha256Digest) -> String {
    format!("sha256:{}", digest.to_hex())
}

pub fn unprefixed(text: &Value) -> Sha256Digest {
    Sha256Digest::parse_hex(text.as_str().unwrap().strip_prefix("sha256:").unwrap()).unwrap()
}

/// The published preinstall seed's `package:dev-kit` definition (two skills and an agent), with
/// the tree and digest the kernel captured (`tests/samples/catalog-v2/preinstall-seed.json`).
pub fn dev_kit() -> Value {
    let seed: Value = serde_json::from_str(include_str!("../samples/catalog-v2/preinstall-seed.json")).unwrap();
    seed["packages"].as_array().unwrap().iter().find(|package| package["id"] == "package:dev-kit").unwrap()["manifest"]
        .clone()
}

/// The dev-kit definition published under `acme:<name>`.
pub fn definition(name: &str) -> Value {
    let mut definition = dev_kit();
    definition["id"] = json!(format!("acme:{name}"));
    definition["name"] = json!(name);
    definition
}

/// The dev-kit tree contributing nothing.
pub fn bare(name: &str) -> Value {
    let mut definition = definition(name);
    definition["entries"] = json!([]);
    definition
}

pub fn file_node(path: &str, bytes: &[u8]) -> Value {
    json!({ "kind": "file", "path": path, "mode": 420, "bytes": bytes.len(), "digest": prefixed(&Sha256Digest::hash_bytes(bytes)) })
}

pub fn archive_of(tree: &Value) -> Vec<ArchiveEntry> {
    let mode = |node: &Value| u32::try_from(node["mode"].as_u64().unwrap()).unwrap();
    tree.as_array()
        .unwrap()
        .iter()
        .map(|node| ArchiveEntry {
            path: node["path"].as_str().unwrap().to_owned(),
            node: match node["kind"].as_str().unwrap() {
                "directory" => ArchiveNode::Directory { mode: mode(node) },
                "file" => ArchiveNode::File {
                    mode: mode(node),
                    bytes: node["bytes"].as_u64().unwrap(),
                    digest: unprefixed(&node["digest"]),
                },
                other => panic!("{other}"),
            },
        })
        .collect()
}

/// Captures the tree digest again after the tree changed, as the kernel does.
pub fn reseal(definition: &mut Value) {
    let digest = package_content_digest(&archive_of(&definition["tree"]));
    definition["treeDigest"] = json!(prefixed(digest.digest()));
}

/// A package whose only component is an engine plugin module.
pub fn host_code(name: &str) -> Value {
    let mut definition = bare(name);
    definition["risk"] = json!({ "hostCode": true });
    definition["entries"] = json!([{
        "kind": "opencode-plugin",
        "id": PLUGIN_ENTRY,
        "sourcePath": "hooks/guard.js",
        "sourceName": "guard",
        "target": { "kind": "file", "entry": "hooks/guard.js" }
    }]);
    let tree = definition["tree"].as_array_mut().unwrap();
    tree.push(json!({ "kind": "directory", "path": "hooks", "mode": 493 }));
    tree.push(file_node("hooks/guard.js", b"export default async () => ({})"));
    reseal(&mut definition);
    definition
}

/// The kernel's canonical JSON (keys sorted, no whitespace): the bytes a definition digest covers.
pub fn canonical(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let fields: Vec<String> = keys
                .into_iter()
                .map(|key| format!("{}:{}", Value::String(key.clone()), canonical(&map[key])))
                .collect();
            format!("{{{}}}", fields.join(","))
        }
        Value::Array(items) => format!("[{}]", items.iter().map(canonical).collect::<Vec<_>>().join(",")),
        other => other.to_string(),
    }
}

pub fn kind_of(entry: &Value) -> LedgerComponentKind {
    match entry["kind"].as_str().unwrap() {
        "skill" => LedgerComponentKind::Skill,
        "agent" => LedgerComponentKind::Agent,
        "opencode-plugin" => LedgerComponentKind::HostPlugin,
        "mcp" => LedgerComponentKind::Mcp,
        other => panic!("{other}"),
    }
}

/// What a materializer hands the host for `definition`: where its content went, each host plugin's
/// isolated runtime and the user's host-code consent.
pub fn install(definition: &Value, preinstalled: bool, grant_host_code: bool) -> PackageInstall {
    let host_code = definition["risk"]["hostCode"] == json!(true);
    PackageInstall {
        package_id: pid(definition["id"].as_str().unwrap()),
        scope: LedgerScope::Global,
        manifest_json: definition.to_string(),
        manifest_digest: Sha256Digest::hash_bytes(canonical(definition).as_bytes()),
        materialization: Materialization::Copy { content: ContentDigest::new(unprefixed(&definition["treeDigest"])) },
        desired_state: DesiredState::Enabled,
        source_key: host_code.then(|| SOURCE_KEY.to_owned()),
        install_metadata_json: None,
        preinstalled,
        components: definition["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| {
                let kind = kind_of(entry);
                ComponentRecord {
                    kind,
                    name: entry["sourceName"].as_str().unwrap().to_owned(),
                    entry_id: entry["id"].as_str().unwrap().to_owned(),
                    component_digest: Sha256Digest::hash_bytes(entry.to_string().as_bytes()),
                    enabled: true,
                    policy_resources_json: None,
                    runtime: (kind == LedgerComponentKind::HostPlugin)
                        .then(|| ContentDigest::new(Sha256Digest::hash_bytes(b"guard runtime"))),
                }
            })
            .collect(),
        grants: if grant_host_code {
            vec![GrantRecord { capability: String::from("host-code"), source_key: Some(SOURCE_KEY.to_owned()) }]
        } else {
            Vec::new()
        },
    }
}

/// Installs `package` on `host` with a file for each of its skills. The first change of a data root makes the
/// ledger and sweeps what no package has: there the files follow once the package is known.
pub fn install_with_skills(host: &DesktopHost, layout: &ResolvedDataLayout, package: &PackageInstall) {
    if !layout.path(LayoutKey::PackagesDb).is_file() {
        host.install_package(package).unwrap();
    }
    let definition: Value = serde_json::from_str(&package.manifest_json).unwrap();
    let folder = layout.path(LayoutKey::Packages).join(unprefixed(&definition["treeDigest"]).to_hex());
    for skill in definition["entries"].as_array().unwrap().iter().filter(|entry| entry["kind"] == "skill") {
        let file = folder.join(skill["sourcePath"].as_str().unwrap());
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, b"# A skill\n").unwrap();
    }
    host.install_package(package).unwrap();
}

pub fn content(definition: &Value) -> ContentDigest {
    ContentDigest::new(unprefixed(&definition["treeDigest"]))
}
