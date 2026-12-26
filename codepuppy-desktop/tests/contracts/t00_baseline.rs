//! T00 input baseline: the frozen architecture facts this workspace is built against.
//!
//! The constants below are the baseline. Each test checks them against both the frozen
//! policy (`scripts/native-architecture/baseline/architecture.json`, the authority registry,
//! `user-data-layout.ts`) and the real workspace, so drift on either side fails here.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use codepuppy_contracts::inventory::BundledService;
use codepuppy_contracts::layout::LayoutKey;
use serde_json::Value;

mod wire_golden;

/// The 23 workspace packages by layer (design §6.1).
const LAYERS: [(&str, &[&str]); 6] = [
    ("application", &["codepuppy-desktop"]),
    ("ui", &["codepuppy-ui"]),
    (
        "feature",
        &[
            "feature-models",
            "feature-conversation",
            "feature-account",
            "feature-workspace",
            "feature-customization",
            "feature-automation",
            "feature-settings",
        ],
    ),
    (
        "domain",
        &[
            "codepuppy-settings",
            "codepuppy-models",
            "codepuppy-account",
            "codepuppy-cloud",
            "codepuppy-session",
            "codepuppy-permissions",
            "codepuppy-extensions",
            "codepuppy-workspace",
            "codepuppy-preview",
            "codepuppy-automation",
        ],
    ),
    ("adapter", &["codepuppy-engine", "codepuppy-platform", "codepuppy-storage"]),
    ("contract", &["codepuppy-contracts"]),
];

/// The 10 sole-authority boundaries: capability, OpenCode owner, CodePuppy writer.
const AUTHORITY_BOUNDARIES: [(&str, &str, &str); 10] = [
    ("desktop", "rune-rendering-foundation", "windows"),
    ("agent", "agent-turn", "tool-policy"),
    ("ai-sdk", "model-protocol", "credential-use"),
    ("models", "engine-model-registration", "model-choice"),
    ("tools", "tool-execution", "approval-receipt"),
    ("mcp", "mcp-runtime", "mcp-governance"),
    ("plugins", "plugin-api", "packages-ledger"),
    ("session", "session-history", "message-projection"),
    ("configuration", "engine-config-interpretation", "settings-merge"),
    ("automation", "automation-engine-execution", "local-schedule"),
];

/// Active authority decisions bound to a native owner.
const ACTIVE_AUTHORITY_BINDINGS: usize = 88;

/// Layout keys whose native location intentionally differs from the Electron table.
const NATIVE_RELOCATIONS: [(&str, &str); 1] = [("chatArchiveCursor", "state/cloud/chat-archive-cursor.json")];

/// Bundled runtime services as shipped by the desktop.
const BUNDLED_SERVICES: [&str; 5] =
    ["video-mcp", "office-runtime", "cua-driver", "app-connectors", "container-connectors"];

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn repo_root() -> PathBuf {
    workspace_root().join("..").canonicalize().unwrap()
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

fn architecture() -> Value {
    read_json(&repo_root().join("scripts/native-architecture/baseline/architecture.json"))
}

fn strings(value: &Value) -> Vec<String> {
    value.as_array().unwrap().iter().map(|item| item.as_str().unwrap().to_owned()).collect()
}

fn package_name(manifest: &Path) -> Option<String> {
    let text = fs::read_to_string(manifest).ok()?;
    let package = text.split("[package]").nth(1)?;
    let line = package.lines().find(|line| line.trim_start().starts_with("name"))?;
    Some(line.split('"').nth(1)?.to_owned())
}

fn workspace_packages() -> BTreeMap<String, String> {
    let root = workspace_root();
    let mut found = BTreeMap::new();
    for group in ["apps", "features", "crates"] {
        for entry in fs::read_dir(root.join(group)).unwrap() {
            let dir = entry.unwrap().path();
            let manifest = dir.join("Cargo.toml");
            if let Some(name) = package_name(&manifest) {
                let relative = dir.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
                found.insert(name, relative);
            }
        }
    }
    found
}

#[test]
fn baseline_layers_match_policy_and_the_real_workspace() {
    let policy = architecture();
    let mut all = BTreeSet::new();
    for (layer, names) in LAYERS {
        assert_eq!(strings(&policy["layers"][layer]), names.to_vec(), "layer {layer}");
        all.extend(names.iter().map(|name| (*name).to_owned()));
    }
    assert_eq!(all.len(), 23);

    let packages = workspace_packages();
    assert_eq!(packages.keys().cloned().collect::<BTreeSet<_>>(), all, "workspace members");
    for (name, location) in &packages {
        let expected = if name == "codepuppy-desktop" {
            String::from("apps/desktop")
        } else if let Some(feature) = name.strip_prefix("feature-") {
            format!("features/{feature}")
        } else {
            format!("crates/{name}")
        };
        assert_eq!(location, &expected, "{name}");
    }
    assert!(!workspace_root().join("tests/Cargo.toml").exists(), "tests/ must not be a package");
}

#[test]
fn baseline_authority_boundaries_and_bindings_match_policy_and_registry() {
    let policy = architecture();
    let boundaries: Vec<(String, String, String)> = policy["authority"]["boundaries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            let field = |name: &str| row[name].as_str().unwrap().to_owned();
            (field("capability"), field("opencode"), field("codepuppy"))
        })
        .collect();
    let expected: Vec<(String, String, String)> =
        AUTHORITY_BOUNDARIES.iter().map(|(a, b, c)| ((*a).to_owned(), (*b).to_owned(), (*c).to_owned())).collect();
    assert_eq!(boundaries, expected);

    let mut bound = BTreeSet::new();
    for group in ["codepuppyBindings", "engineExtensionBindings"] {
        for ids in policy["authority"][group].as_object().unwrap().values() {
            for id in strings(ids) {
                assert!(bound.insert(id.clone()), "authority {id} bound twice");
            }
        }
    }
    assert_eq!(bound.len(), ACTIVE_AUTHORITY_BINDINGS);

    let registry = read_json(&repo_root().join("docs/architecture/codepuppy-authority-registry.json"));
    let active: BTreeSet<String> = registry["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| entry.get("retired").is_none())
        .map(|entry| entry["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(bound, active, "every active registry decision is bound exactly once and nothing retired is bound");
}

/// `LAYER_LAYOUT` key → relative path, parsed from the TypeScript path authority.
fn electron_layer_layout() -> Vec<(String, String)> {
    let source = fs::read_to_string(repo_root().join("packages/ext/host/main/user-data-layout.ts")).unwrap();
    let body = source.split("const LAYER_LAYOUT = {").nth(1).unwrap().split("} as const").next().unwrap();
    body.split(',')
        .filter_map(|entry| {
            let (key, value) = entry.split_once(':')?;
            Some((key.trim().to_owned(), value.trim().trim_matches('"').to_owned()))
        })
        .collect()
}

#[test]
fn baseline_layout_has_68_keys_matching_policy_typescript_and_storage() {
    assert_eq!(LayoutKey::ALL.len(), 68);
    let names: Vec<String> =
        LayoutKey::ALL.iter().map(|key| serde_json::to_value(key).unwrap().as_str().unwrap().to_owned()).collect();

    let policy = architecture();
    let layout_owners = policy["configuration"]["layoutOwners"].as_object().unwrap();
    let owners: BTreeSet<String> = layout_owners
        .iter()
        .filter(|(_, entry)| !entry["nativeOnly"].as_bool().unwrap_or(false))
        .map(|(key, _)| key.clone())
        .collect();
    assert_eq!(names.iter().cloned().collect::<BTreeSet<_>>(), owners, "shared layoutOwners");

    let native_only: BTreeSet<&str> = layout_owners
        .iter()
        .filter(|(_, entry)| entry["nativeOnly"].as_bool().unwrap_or(false))
        .map(|(key, _)| key.as_str())
        .collect();
    let checked_by_rules_ts = BTreeSet::from([
        "approvalDecisions",
        "cloudPendingRuns",
        "cloudState",
        "drafts",
        "fileCommits",
        "memory",
        "signedOut",
        "unsavedFiles",
    ]);
    assert_eq!(native_only, checked_by_rules_ts, "nativeOnly layoutOwners");
    let rules_ts = fs::read_to_string(repo_root().join("scripts/native-architecture/rules.ts")).unwrap();
    assert!(rules_ts.contains("export function checkNativeLayoutOwners"), "rules.ts checks nativeOnly layoutOwners");

    let electron = electron_layer_layout();
    assert_eq!(electron.iter().map(|(key, _)| key.clone()).collect::<Vec<_>>(), names, "LAYER_LAYOUT order");
    let relocations: BTreeMap<&str, &str> = NATIVE_RELOCATIONS.into_iter().collect();
    for (key, (name, electron_path)) in LayoutKey::ALL.iter().zip(&electron) {
        let native = codepuppy_storage::relative_path(*key);
        let expected = relocations.get(name.as_str()).copied().unwrap_or(electron_path.as_str());
        assert_eq!(native, expected, "{name}");
    }
    assert_eq!(policy["configuration"]["layoutOwners"]["chatArchiveCursor"]["kind"], "relocated-to-state-cloud");
    assert_eq!(policy["configuration"]["layoutOwners"]["ui"]["kind"], "retired-in-native");
    assert!(codepuppy_storage::is_retired_in_native(LayoutKey::Ui));
}

#[test]
fn baseline_bundled_service_inventory_is_closed() {
    let names: Vec<String> = BundledService::ALL
        .iter()
        .map(|service| serde_json::to_value(service).unwrap().as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names, BUNDLED_SERVICES);
}

/// The crates of Rune the dependencies of `manifest` name, each with what stands beside it.
fn rune_crates(manifest: &str) -> BTreeMap<String, String> {
    let named = manifest.lines().filter_map(|line| line.split_once('='));
    let named = named.map(|(name, source)| (name.trim().to_owned(), source.trim().to_owned()));
    named.filter(|(name, _)| name == "rune" || name.starts_with("rune-")).collect()
}

/// Every crate of Rune is of one commit, and is there because a package takes it that the baseline lets.
#[test]
fn baseline_pins_rune_and_rust() {
    let policy = architecture();
    let manifest = fs::read_to_string(workspace_root().join("Cargo.toml")).unwrap();
    let rune_rev = policy["pins"]["rune"].as_str().unwrap();
    let rune_git = policy["pins"]["runeGit"].as_str().unwrap();
    let pinned = rune_crates(&manifest);
    for (name, source) in &pinned {
        assert!(source.contains(rune_git) && source.contains(rune_rev), "{name} = {source}");
    }
    let from_rune = |line: &&str| !line.trim_start().starts_with('#') && line.contains("anomalyco/rune");
    assert_eq!(manifest.lines().filter(from_rune).count(), pinned.len(), "each has its own name");

    let mut taken = BTreeSet::new();
    for (package, location) in workspace_packages() {
        let allowed = policy["direct_external_candidates"].get(&package).map(strings).unwrap_or_default();
        let manifest = fs::read_to_string(workspace_root().join(location).join("Cargo.toml")).unwrap();
        for (name, source) in rune_crates(&manifest) {
            assert!(allowed.contains(&name), "the baseline does not let {package} take {name}");
            assert!(source.contains("workspace = true"), "{package} has a commit of its own for {name}: {source}");
            taken.insert(name);
        }
    }
    assert_eq!(pinned.into_keys().collect::<BTreeSet<_>>(), taken, "what is pinned is taken");

    let rust = policy["pins"]["rust"].as_str().unwrap();
    assert!(manifest.contains(&format!("rust-version = \"{rust}\"")));
}
