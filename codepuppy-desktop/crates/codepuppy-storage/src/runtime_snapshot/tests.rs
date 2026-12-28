//! The runtime snapshot derived from a real ledger on disk, read back by the engine's real reader
//! (`packages/ext/host/shared/extension-runtime-snapshot-read.ts`, run with Bun).
//!
//! Package definitions are the published preinstall seed (`codepuppy-desktop/tests/samples/catalog-v2/
//! preinstall-seed.json`): `package:dev-kit` (two skills and an agent) and `package:video` (a local
//! connector). The host plugin package and the secret need are the seed's dev-kit with one entry and
//! one need added in the kernel's `EntryV2` / `SecretNeed` shapes.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use codepuppy_contracts::entities::{CanonicalDirectory, ContentDigest, HostCodeAttemptId, PackageId, ProjectId};
use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::primitives::{Sha256Hasher, UtcTimestamp};
use codepuppy_contracts::storage::RawReadOutcome;
use codepuppy_extensions::recovery::StoredQuarantine;
use codepuppy_extensions::supervisor::{Trip, TripReason};
use serde_json::{Value, json};

use super::*;
use crate::packages_db::{
    ComponentRecord, DesiredState, GrantRecord, LedgerComponentKind, LedgerScope, Materialization, PackageInstall,
    PackageKey, ProjectTrustRecord,
};
use crate::test_support::{Counting, Root, published_script, repo, root};
use crate::{EntryKey, ExtensionRuntimeSnapshotStore, PackagesDb, RuntimeSnapshotInputs, TxOp};

const AT: UtcTimestamp = UtcTimestamp::from_epoch_millis(1_766_275_200_000);
const HOST_PLUGIN_ENTRY: &str = "plugin:hooks/guard.js";
const SOURCE_KEY: &str = "source:dev-kit-hooks";

/// A package definition of the published preinstall seed.
fn seed_manifest(id: &str) -> Value {
    let seed: Value = serde_json::from_slice(
        &std::fs::read(repo().join("codepuppy-desktop/tests/samples/catalog-v2/preinstall-seed.json")).unwrap(),
    )
    .unwrap();
    seed["packages"].as_array().unwrap().iter().find(|package| package["id"] == id).unwrap()["manifest"].clone()
}

/// The seed's dev-kit with a host plugin entry and a secret need, as a third-party package.
fn host_code_manifest() -> Value {
    let mut manifest = seed_manifest("package:dev-kit");
    manifest["id"] = json!("acme:dev-kit-hooks");
    manifest["provider"] = json!("github");
    manifest["name"] = json!("dev-kit-hooks");
    manifest["entries"].as_array_mut().unwrap().push(json!({
        "kind": "opencode-plugin",
        "id": HOST_PLUGIN_ENTRY,
        "sourcePath": "hooks/guard.js",
        "sourceName": "guard",
        "target": { "kind": "file", "entry": "hooks/guard.js" }
    }));
    manifest["secrets"] = json!([{
        "id": "token",
        "componentId": HOST_PLUGIN_ENTRY,
        "label": "Token",
        "targets": [{ "file": "hooks/guard.js", "pointer": "/token" }]
    }]);
    manifest["defaults"] = json!({ "agent": "code-reviewer" });
    manifest
}

fn sha256(bytes: &[u8]) -> codepuppy_contracts::primitives::Sha256Digest {
    let mut hasher = Sha256Hasher::new();
    hasher.update(bytes);
    hasher.finalize()
}

fn kind(entry: &Value) -> LedgerComponentKind {
    match entry["kind"].as_str().unwrap() {
        "skill" => LedgerComponentKind::Skill,
        "agent" => LedgerComponentKind::Agent,
        "command" => LedgerComponentKind::Command,
        "mcp" => LedgerComponentKind::Mcp,
        "opencode-plugin" => LedgerComponentKind::HostPlugin,
        other => panic!("{other}"),
    }
}

fn install(manifest: &Value, scope: LedgerScope) -> PackageInstall {
    let manifest_json = serde_json::to_string(manifest).unwrap();
    let host_code =
        manifest["entries"].as_array().unwrap().iter().any(|entry| kind(entry) == LedgerComponentKind::HostPlugin);
    PackageInstall {
        package_id: PackageId::new(manifest["id"].as_str().unwrap()).unwrap(),
        scope,
        manifest_digest: sha256(manifest_json.as_bytes()),
        manifest_json,
        materialization: Materialization::Copy {
            content: ContentDigest::new(sha256(manifest["id"].to_string().as_bytes())),
        },
        desired_state: DesiredState::Enabled,
        source_key: host_code.then(|| SOURCE_KEY.to_owned()),
        install_metadata_json: None,
        preinstalled: false,
        components: manifest["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| {
                let kind = kind(entry);
                ComponentRecord {
                    kind,
                    name: entry["sourceName"].as_str().unwrap().to_owned(),
                    entry_id: entry["id"].as_str().unwrap().to_owned(),
                    component_digest: sha256(entry.to_string().as_bytes()),
                    enabled: true,
                    policy_resources_json: (kind == LedgerComponentKind::HostPlugin)
                        .then(|| String::from(r#"["hooks/guard.js"]"#)),
                    runtime: (kind == LedgerComponentKind::HostPlugin).then(|| ContentDigest::new(sha256(b"runtime"))),
                }
            })
            .collect(),
        grants: if host_code {
            vec![GrantRecord { capability: String::from("host-code"), source_key: Some(SOURCE_KEY.to_owned()) }]
        } else {
            Vec::new()
        },
    }
}

fn project() -> (ProjectId, CanonicalDirectory) {
    (ProjectId::new("project-7f").unwrap(), CanonicalDirectory::new("/Users/a/project").unwrap())
}

fn project_scope() -> LedgerScope {
    let (project, path) = project();
    LedgerScope::Project { project, path }
}

fn key(manifest: &Value, scope: &LedgerScope) -> PackageKey {
    PackageKey { id: PackageId::new(manifest["id"].as_str().unwrap()).unwrap(), scope: scope.install_scope() }
}

fn installed(db: &PackagesDb, install: &PackageInstall) {
    let prepared = db.begin(TxOp::Install, AT).unwrap();
    let committed = db.install_package_tx(&prepared, install, AT).unwrap();
    db.finish(committed, AT).unwrap();
}

/// Writes the option and secret rows the published store's configuration writer records; this
/// ledger has no writer of its own for them yet.
fn configure(layout: &ResolvedDataLayout, package: &str) {
    let connection = rusqlite::Connection::open(layout.path(LayoutKey::PackagesDb)).unwrap();
    let pkg: i64 =
        connection.query_row("SELECT pkg FROM packages WHERE package_id = ?1", [package], |row| row.get(0)).unwrap();
    let secrets = layout.path(LayoutKey::PackageSecrets);
    for (path, tx) in [("/elsewhere/token", "tx-1"), (secrets.join("token").to_str().unwrap(), "tx-2")] {
        connection
            .execute(
                "INSERT INTO package_secrets (pkg, secret_id, credential_path, tx_id) VALUES (?1, 'token', ?2, ?3)",
                rusqlite::params![pkg, path, tx],
            )
            .unwrap();
    }
    connection.execute("INSERT INTO package_options (pkg, key, value_json) VALUES (?1, 'level', '3')", [pkg]).unwrap();
}

struct Ledger {
    _root: Root,
    layout: ResolvedDataLayout,
    hardening: Arc<Counting>,
    db: PackagesDb,
}

/// Global dev-kit and video, a project-scoped dev-kit in a trusted project, and a granted host plugin
/// package.
fn ledger(name: &str) -> Ledger {
    let (root, layout, hardening) = root(name);
    let db = PackagesDb::open(&layout, hardening.clone()).unwrap();
    db.recover_incomplete_transactions(AT).unwrap();
    installed(&db, &install(&seed_manifest("package:dev-kit"), LedgerScope::Global));
    installed(&db, &install(&seed_manifest("package:video"), LedgerScope::Global));
    installed(&db, &install(&seed_manifest("package:dev-kit"), project_scope()));
    installed(&db, &install(&host_code_manifest(), LedgerScope::Global));
    configure(&layout, "acme:dev-kit-hooks");
    trust_project(&db);
    Ledger { _root: root, layout, hardening, db }
}

fn trust_project(db: &PackagesDb) {
    let (project, path) = project();
    let trust = db
        .record_project_trust_tx(&ProjectTrustRecord {
            project,
            path,
            decision: crate::packages_db::TrustDecision::Trusted,
            prompt_version: 1,
            decided_at: AT,
        })
        .unwrap();
    db.finish(trust, AT).unwrap();
}

fn inputs<'a>(plugin_data: &'a Path, unavailable: &'a HashSet<EntryKey>) -> RuntimeSnapshotInputs<'a> {
    RuntimeSnapshotInputs {
        plugin_data,
        platform: Some(TargetPlatform::DarwinArm64),
        trust_prompt_version: 1,
        unavailable_entries: unavailable,
    }
}

/// What the engine's reader accepts from the snapshot under `engine`.
fn real_reader(engine: &Path) -> Value {
    const SCRIPT: &str = r#"
import { runtimeSnapshotCache, readRuntimeSnapshot } from "./host/shared/extension-runtime-snapshot-read.ts"
const root = process.env.SNAPSHOT_ROOT
const diagnostics = []
const original = console.warn
console.warn = (line) => diagnostics.push(String(line))
const index = runtimeSnapshotCache().get(root)
const view = readRuntimeSnapshot(root)
console.warn = original
console.log(JSON.stringify({
  accepted: index !== undefined,
  logged: diagnostics,
  diagnostics: index?.diagnostics ?? null,
  revision: index?.revision ?? null,
  packages: index?.packagesList.map(p => [p.packageId, p.scope === "global" ? "global" : p.scope.scopeKey]) ?? null,
  skills: index?.allSkills.length ?? null,
  liveSkillDirs: index?.liveSkillDirs.length ?? null,
  allowKeys: index?.allowSet.keys ?? null,
  scoped: index?.allowSet.scoped ?? null,
  mcp: index?.allowSet.mcp ?? null,
  projectTrust: view?.projectTrust ?? null,
  enabledSkillDirs: view?.enabledSkillDirs.length ?? null,
}))
"#;
    published_script(SCRIPT, &[("SNAPSHOT_ROOT", engine)])
}

#[test]
fn the_real_reader_accepts_the_published_snapshot_without_a_diagnostic() {
    let ledger = ledger("snapshot-real-reader");
    let plugin_data = ledger.layout.path(LayoutKey::EngineGlobal).join("plugin-data");
    let video = seed_manifest("package:video");
    let unavailable = HashSet::from([EntryKey {
        package: key(&video, &LedgerScope::Global),
        entry_id: String::from("mcp:codepuppy-video"),
    }]);
    let snapshot = ledger.db.runtime_snapshot(&inputs(&plugin_data, &unavailable)).unwrap();
    let store = ExtensionRuntimeSnapshotStore::new(&ledger.layout, ledger.hardening.clone());
    let proof = ledger.db.recover_incomplete_transactions(AT).unwrap();
    store.publish_typed(proof.proof(), &snapshot).unwrap();

    let read = real_reader(store.path().parent().unwrap());
    assert_eq!(read["accepted"], true, "{read}");
    assert_eq!(read["logged"], json!([]), "{read}");
    assert_eq!(read["diagnostics"], json!([]), "{read}");
    // Four installs and one trust decision are five committed changes.
    assert_eq!(read["revision"], 5);
    assert_eq!(
        read["packages"],
        json!([
            ["package:dev-kit", "global"],
            ["package:video", "global"],
            ["package:dev-kit", engine_project_key("/Users/a/project")],
            ["acme:dev-kit-hooks", "global"]
        ])
    );
    // Two skills in each of three dev-kits; every one is live and has its projection directory.
    assert_eq!(
        (read["skills"].clone(), read["liveSkillDirs"].clone(), read["enabledSkillDirs"].clone()),
        (json!(6), json!(6), json!(6))
    );
    // The unavailable connector stays installed, published disabled.
    assert_eq!(read["mcp"], json!([{ "name": "codepuppy-video", "enabled": false }]));
    assert_eq!(
        read["projectTrust"],
        json!([{
            "scopeKey": engine_project_key("/Users/a/project"),
            "projectPath": "/Users/a/project",
            "decision": "trusted"
        }])
    );
    let scoped = read["scoped"].as_array().unwrap();
    assert!(scoped.iter().any(|row| row["kind"] == "agent"
        && row["name"] == "code-reviewer"
        && row["projectPath"] == "/Users/a/project"));

    // The file is the canonical encoding of the typed value, and the store reads it back unchanged.
    assert_eq!(store.read(), Ok(RawReadOutcome::Bytes(snapshot.encode().unwrap())));
    let host = &snapshot.packages[3];
    assert!(host.host_code);
    assert_eq!(host.grants, vec![String::from("host-code")]);
    let secrets = ledger.layout.path(LayoutKey::PackageSecrets).join("token");
    assert_eq!(host.secret_refs["token"], format!("{{file:{}}}", secrets.display()), "the package secrets copy wins");
    assert_eq!(host.options["level"], json!(3));
    assert_eq!(host.defaults.as_ref().unwrap()["agent"], "code-reviewer");
    let plugin = host.entries.iter().find(|entry| entry.entry["id"] == HOST_PLUGIN_ENTRY).unwrap();
    let Some(HostCodeBinding::Copy { source_key, load_target, runtime_root, .. }) = &plugin.host_code else {
        panic!("a copied host plugin is loaded from its runtime tree")
    };
    assert_eq!(source_key, SOURCE_KEY);
    assert!(
        load_target.starts_with(runtime_root.as_str())
            && runtime_root.starts_with(ledger.layout.path(LayoutKey::Runtime).to_str().unwrap())
    );
    assert_eq!(plugin.host_name, None, "host plugins are not addressed by name");
}

/// The engine knows a project by the hash of its folder. Under any other key it takes no project for trusted, and
/// runs no code of a package that is installed for one.
#[test]
fn the_engine_finds_the_trust_and_the_code_of_a_project_by_its_folder() {
    const SCRIPT: &str = r#"
import { createHash } from "node:crypto"
import { readRuntimeSnapshot, skillProjectionLeaf } from "./host/shared/extension-runtime-snapshot-read.ts"
import { createRuntimePluginHost } from "../plugin/src/codepuppy-runtime-plugins.ts"
const snapshot = readRuntimeSnapshot(process.env.SNAPSHOT_ROOT)
const directory = "/Users/a/project"
const key = createHash("sha256").update(directory).digest("hex")
const no = async () => ({ ok: false, code: "runtime-unavailable" })
const host = createRuntimePluginHost({ purpose: "interactive", snapshot, begin: no, settle: async () => {} })
const code = snapshot.packages.find((pkg) => pkg.scope !== "global" && pkg.hostCode)
const plugin = code.entries.find((item) => item.hostCode)
const admit = (directory) => host.admit({ target: plugin.hostCode.loadTarget, directory })
const skills = snapshot.packages.filter((pkg) => pkg.scope !== "global")
  .flatMap((pkg) => pkg.entries.filter((item) => item.entry.kind === "skill").map((item) => skillProjectionLeaf(pkg, item.entry.id)))
console.log(JSON.stringify({
  trusted: snapshot.projectTrust.some((row) => row.scopeKey === key && row.projectPath === directory && row.decision === "trusted"),
  here: await admit(directory),
  elsewhere: await admit("/Users/a/other"),
  skills: skills.every((leaf) => snapshot.enabledSkillDirs.some((row) => row.dir.endsWith("/" + leaf) && row.scope.scopeKey === key)),
}))
"#;
    let (_root, layout, hardening) = root("snapshot-project-key");
    let db = PackagesDb::open(&layout, hardening.clone()).unwrap();
    db.recover_incomplete_transactions(AT).unwrap();
    installed(&db, &install(&host_code_manifest(), project_scope()));
    trust_project(&db);
    let plugin_data = layout.path(LayoutKey::EngineGlobal).join("plugin-data");
    let snapshot = db.runtime_snapshot(&inputs(&plugin_data, &HashSet::new())).unwrap();
    let store = ExtensionRuntimeSnapshotStore::new(&layout, hardening);
    let proof = db.recover_incomplete_transactions(AT).unwrap();
    store.publish_typed(proof.proof(), &snapshot).unwrap();

    let read = published_script(SCRIPT, &[("SNAPSHOT_ROOT", store.path().parent().unwrap())]);
    assert_eq!((&read["trusted"], &read["skills"]), (&json!(true), &json!(true)), "{read}");
    assert_eq!((&read["here"]["kind"], &read["elsewhere"]["kind"]), (&json!("admitted"), &json!("refused")), "{read}");
    // It names the package by that key again when it asks to run it.
    assert_eq!(read["here"]["scopeKey"], snapshot.packages[0].scope.engine_key().unwrap());
}

#[test]
fn the_real_reader_rejects_the_ad_hoc_shape_the_desktop_wrote_before() {
    let ledger = ledger("snapshot-legacy-shape");
    let store = ExtensionRuntimeSnapshotStore::new(&ledger.layout, ledger.hardening.clone());
    let proof = ledger.db.recover_incomplete_transactions(AT).unwrap();
    // `apps/desktop/src/bindings/customization.rs` (`RuntimeSnapshotWire`) published this shape.
    let legacy = br#"{"v":1,"revision":1,"packages":[{"id":"package:dev-kit","scope":"global","content":"sha256:0000000000000000000000000000000000000000000000000000000000000000"}]}"#;
    store.publish(proof.proof(), legacy).unwrap();
    let read = real_reader(store.path().parent().unwrap());
    assert_eq!(read["accepted"], false, "{read}");
    assert_eq!(read["logged"], json!([r#"[runtime-snapshot] {"code":"snapshot_invalid"}"#]), "{read}");
}

#[test]
fn a_quarantine_survives_restart_and_keeps_the_host_plugin_out_of_the_live_set() {
    let ledger = ledger("snapshot-quarantine");
    let host = host_code_manifest();
    let host_key = key(&host, &LedgerScope::Global);
    let plugin_data = ledger.layout.path(LayoutKey::EngineGlobal).join("plugin-data");
    let none = HashSet::new();
    let plugin_live = |snapshot: &ExtensionRuntimeSnapshotV1| {
        snapshot.packages[3].entries.iter().find(|entry| entry.entry["id"] == HOST_PLUGIN_ENTRY).unwrap().live()
    };
    assert!(plugin_live(&ledger.db.runtime_snapshot(&inputs(&plugin_data, &none)).unwrap()));
    assert_eq!(ledger.db.load_quarantined_packages(), Ok(Vec::new()));

    // There is nothing to hold back of a package without host code, nor of one that is gone.
    let video_key = key(&seed_manifest("package:video"), &LedgerScope::Global);
    let gone = PackageKey { id: PackageId::new("acme:gone").unwrap(), ..video_key.clone() };
    let trip = |package: PackageKey| Trip {
        package,
        reason: TripReason::RepeatedCrashThreshold,
        attempts: vec![HostCodeAttemptId::new("attempt-1").unwrap()],
        at: AT,
    };
    for package in [video_key, gone] {
        assert!(matches!(ledger.db.record_host_code_quarantine_tx(&trip(package)), Ok(None)));
    }
    let committed = ledger.db.record_host_code_quarantine_tx(&trip(host_key.clone())).unwrap().unwrap();
    assert!(committed.after_commit().runtime_snapshot, "the engine must stop loading it");
    ledger.db.finish(committed, AT).unwrap();
    // A second report does not move the first trip.
    let later = Trip { at: UtcTimestamp::from_epoch_millis(AT.epoch_millis() + 60_000), ..trip(host_key.clone()) };
    ledger.db.finish(ledger.db.record_host_code_quarantine_tx(&later).unwrap().unwrap(), AT).unwrap();

    // After a restart the same quarantine is read back and the snapshot keeps it out of the live set.
    let reopened = PackagesDb::open(&ledger.layout, ledger.hardening.clone()).unwrap();
    reopened.recover_incomplete_transactions(AT).unwrap();
    let expected = StoredQuarantine {
        package: host_key.clone(),
        reason: TripReason::SidecarUnexpectedExit,
        tripped_at: AT,
        crash_count: 1,
    };
    assert_eq!(reopened.load_quarantined_packages(), Ok(vec![expected]));
    let snapshot = reopened.runtime_snapshot(&inputs(&plugin_data, &none)).unwrap();
    let plugin = snapshot.packages[3].entries.iter().find(|entry| entry.entry["id"] == HOST_PLUGIN_ENTRY).unwrap();
    assert!(plugin.tripped && !plugin.enabled && !plugin.live());
    assert_eq!(snapshot.enabled_skill_dirs.len(), 6, "the package's other entries are not quarantined");
    let store = ExtensionRuntimeSnapshotStore::new(&ledger.layout, ledger.hardening.clone());
    let proof = reopened.recover_incomplete_transactions(AT).unwrap();
    store.publish_typed(proof.proof(), &snapshot).unwrap();
    let read = real_reader(store.path().parent().unwrap());
    assert_eq!((read["accepted"].clone(), read["diagnostics"].clone()), (json!(true), json!([])), "{read}");

    // Retrying clears it: nothing is quarantined and the host plugin is live again.
    reopened.finish(reopened.clear_host_code_quarantine_tx(&host_key, AT).unwrap(), AT).unwrap();
    assert_eq!(reopened.load_quarantined_packages(), Ok(Vec::new()));
    assert!(plugin_live(&reopened.runtime_snapshot(&inputs(&plugin_data, &none)).unwrap()));
}

#[test]
fn an_unreadable_definition_fails_the_snapshot_instead_of_dropping_the_package() {
    let (_root, layout, hardening) = root("snapshot-integrity");
    let db = PackagesDb::open(&layout, hardening).unwrap();
    db.recover_incomplete_transactions(AT).unwrap();
    let mut broken = install(&seed_manifest("package:video"), LedgerScope::Global);
    broken.manifest_json =
        String::from(r#"{"id":"package:video","entries":[{"id":"mcp:codepuppy-video","kind":"mcp"}]}"#);
    installed(&db, &broken);
    let plugin_data = layout.path(LayoutKey::EngineGlobal).to_path_buf();
    assert_eq!(
        db.runtime_snapshot(&inputs(&plugin_data, &HashSet::new())).unwrap_err(),
        crate::PackagesDbError::Integrity
    );
}
