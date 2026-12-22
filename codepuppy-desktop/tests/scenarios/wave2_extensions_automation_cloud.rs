//! Scenario (wave 2, AC-09, AC-11, AC-13, AC-14): the second-wave ledgers as the production host
//! composes them over real data roots, across restarts.
//!
//! - Extensions: a package is admitted before the ledger is touched (a tree that escapes, bytes that
//!   differ from their digest or a grant the definition does not declare is refused, and no ledger
//!   exists afterwards); the `packages.db` ledger is created by the first install, not by a start;
//!   installs, enable/disable and a preinstalled package's tombstone are single transactions whose
//!   full `ExtensionRuntimeSnapshotV1` is republished from the commit and accepted by the engine's
//!   real reader; host code waits for the user's consent; an install interrupted before commit is
//!   rolled back and a commit whose snapshot was not published is replayed by the next start; a
//!   ledger that cannot be read keeps the last good snapshot; host code that keeps crashing is
//!   quarantined, stays quarantined and out of the snapshot across restarts, and can be let back in.
//! - Automations: a slot staged as `queue`, steered, whose receipt was lost across a crash is
//!   reconciled read-only at the next start and runs exactly once; its report reopens read-only; of
//!   two consecutive runs the page shows the latest.
//! - Cloud: an ambiguous billable dispatch is on disk before it leaves, and is resolved by request
//!   id after a restart without a second send; a dispatch after the restart gets its own request id.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/desktop.rs"]
mod support;

#[path = "../support/wave1.rs"]
mod fixtures;

#[path = "../support/wave2.rs"]
mod wave2;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use codepuppy_automation::{AutomationTask, CatchUpPolicy, OverlapPolicy, RunPhase, ScheduleSpec, TurnOutcome};
use codepuppy_cloud::{CloudAnswer, CloudToolCall, DispatchOutcome, FirstPartyCloudTool, ReconcileFinding};
use codepuppy_contracts::entities::{
    AutomationId, CloudJobId, ContentDigest, HostCodeAttemptId, InstallScope, PackageId, PreviewResourceRef,
};
use codepuppy_contracts::layout::{BuildChannel, CloudStateFile, LayoutKey};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::{AmbiguousCause, Sha256Digest};
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_desktop::application::extensions_host::{CustomizationError, InstallRefusal, LedgerRecovery};
use codepuppy_desktop::{Composition, DesktopHost, HostConfig, HostError, PlatformWriteHardening, Surface};
use codepuppy_extensions::governance::PackageRuntimeState;
use codepuppy_extensions::package_validator::{
    AdmissionDiagnosticCode, ArchiveEntry, ArchiveNode, PathViolation, package_content_digest,
};
use codepuppy_extensions::supervisor::{BeginAttempt, CrashReport, SupervisorError, SupervisorEvent, TripReason};
use codepuppy_preview::Effect;
use codepuppy_storage::packages_db::{
    ComponentRecord, DesiredState, GrantRecord, LedgerComponentKind, LedgerScope, Materialization, PackageInstall,
    PackageKey,
};
use codepuppy_storage::{PackagesDb, PackagesDbError, RuntimeSnapshotInputs, TxOp};
use codepuppy_ui::{Locale, Message, Node};
use feature_automation::FeatureAction as AutomationAction;
use fixtures::*;
use serde_json::{Value, json};
use support::*;
use wave2::*;

const HOUR: u32 = 3_600_000;
const SOURCE_KEY: &str = "source:acme-guard";
const PLUGIN_ENTRY: &str = "plugin:hooks/guard.js";

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn pid(id: &str) -> PackageId {
    PackageId::new(id).unwrap()
}

fn config() -> HostConfig {
    HostConfig { locale: Locale::ZhCn, ..signed_out_config() }
}

fn prefixed(digest: &Sha256Digest) -> String {
    format!("sha256:{}", digest.to_hex())
}

fn unprefixed(text: &Value) -> Sha256Digest {
    Sha256Digest::parse_hex(text.as_str().unwrap().strip_prefix("sha256:").unwrap()).unwrap()
}

/// The published preinstall seed's `package:dev-kit` definition (two skills and an agent), with
/// the tree and digest the kernel captured (`packages/ui-mac/resources/catalog-v2/preinstall-seed.json`).
fn dev_kit() -> Value {
    let seed: Value = serde_json::from_slice(
        &fs::read(repo().join("packages/ui-mac/resources/catalog-v2/preinstall-seed.json")).unwrap(),
    )
    .unwrap();
    seed["packages"].as_array().unwrap().iter().find(|package| package["id"] == "package:dev-kit").unwrap()["manifest"]
        .clone()
}

/// The dev-kit definition published under `acme:<name>`.
fn definition(name: &str) -> Value {
    let mut definition = dev_kit();
    definition["id"] = json!(format!("acme:{name}"));
    definition["name"] = json!(name);
    definition
}

/// The dev-kit tree contributing nothing.
fn bare(name: &str) -> Value {
    let mut definition = definition(name);
    definition["entries"] = json!([]);
    definition
}

fn file_node(path: &str, bytes: &[u8]) -> Value {
    json!({ "kind": "file", "path": path, "mode": 420, "bytes": bytes.len(), "digest": prefixed(&Sha256Digest::hash_bytes(bytes)) })
}

fn archive_of(tree: &Value) -> Vec<ArchiveEntry> {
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
fn reseal(definition: &mut Value) {
    let digest = package_content_digest(&archive_of(&definition["tree"]));
    definition["treeDigest"] = json!(prefixed(digest.digest()));
}

/// A package whose only component is an engine plugin module.
fn host_code(name: &str) -> Value {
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
fn canonical(value: &Value) -> String {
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

fn kind_of(entry: &Value) -> LedgerComponentKind {
    match entry["kind"].as_str().unwrap() {
        "skill" => LedgerComponentKind::Skill,
        "agent" => LedgerComponentKind::Agent,
        "opencode-plugin" => LedgerComponentKind::HostPlugin,
        other => panic!("{other}"),
    }
}

/// What a materializer hands the host for `definition`: where its content went, each host plugin's
/// isolated runtime and the user's host-code consent.
fn install(definition: &Value, preinstalled: bool, grant_host_code: bool) -> PackageInstall {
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

fn content(definition: &Value) -> ContentDigest {
    ContentDigest::new(unprefixed(&definition["treeDigest"]))
}

/// The published snapshot as JSON.
fn published(composition: &Composition) -> Value {
    serde_json::from_slice(&fs::read(composition.runtime_snapshot.path()).unwrap()).unwrap()
}

/// The ids of the live (enabled, untripped) entries of `id` in `snapshot`; `None` when the package
/// is not published.
fn live_entries(snapshot: &Value, id: &str) -> Option<Vec<String>> {
    let package = snapshot["packages"].as_array().unwrap().iter().find(|package| package["packageId"] == id)?;
    Some(
        package["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["enabled"] == json!(true) && item["tripped"] == json!(false))
            .map(|item| item["entry"]["id"].as_str().unwrap().to_owned())
            .collect(),
    )
}

/// The published file is the canonical encoding of the `ExtensionRuntimeSnapshotV1` the ledger
/// derives from its committed rows.
fn assert_typed_snapshot(composition: &Composition) {
    let db = PackagesDb::open_existing(&composition.layout, Arc::new(PlatformWriteHardening)).unwrap().unwrap();
    let unavailable = HashSet::new();
    let typed = db
        .runtime_snapshot(&RuntimeSnapshotInputs {
            plugin_data: &composition.engine_storage.interactive.data_home,
            // No package here ships per-platform trees, so the host platform changes nothing.
            platform: None,
            trust_prompt_version: 1,
            unavailable_entries: &unavailable,
        })
        .unwrap();
    assert_eq!(fs::read(composition.runtime_snapshot.path()).unwrap(), typed.encode().unwrap());
}

/// What the engine's real reader (`packages/ui-mac/src/shared/extension-runtime-snapshot-read.ts`,
/// run with Bun) accepts from the published snapshot.
fn real_reader(composition: &Composition) -> Value {
    const SCRIPT: &str = r#"
import { runtimeSnapshotCache } from "./src/shared/extension-runtime-snapshot-read.ts"
const logged = []
const original = console.warn
console.warn = (line) => logged.push(String(line))
const index = runtimeSnapshotCache().get(process.env.SNAPSHOT_ROOT)
console.warn = original
console.log(JSON.stringify({
  accepted: index !== undefined,
  logged,
  diagnostics: index?.diagnostics ?? null,
  live: Object.fromEntries((index?.packagesList ?? []).map(p => [p.packageId, p.entries.filter(e => e.enabled && !e.tripped).map(e => e.entry.id)])),
}))
"#;
    let engine = composition.runtime_snapshot.path().parent().unwrap();
    let bun = std::env::var_os("BUN").unwrap_or_else(|| "bun".into());
    let output = Command::new(&bun)
        .args(["-e", SCRIPT])
        .current_dir(repo().join("packages/ui-mac"))
        .env("SNAPSHOT_ROOT", engine)
        .output()
        .unwrap_or_else(|error| panic!("the engine's reader needs Bun ({bun:?}): {error}"));
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let read: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("the reader printed {}", String::from_utf8_lossy(&output.stdout)));
    assert_eq!(
        (read["accepted"].clone(), read["logged"].clone(), read["diagnostics"].clone()),
        (json!(true), json!([]), json!([])),
        "{read}"
    );
    read
}

/// The ledger opened directly, as a process that dies mid-change would have it.
fn raw_ledger(composition: &Composition) -> PackagesDb {
    let db = PackagesDb::open(&composition.layout, Arc::new(PlatformWriteHardening)).unwrap();
    db.recover_incomplete_transactions(clock().now_utc()).unwrap();
    db
}

fn badge(page: &Node, key: &str) -> Option<String> {
    match page.find(key)? {
        Node::Badge { label: codepuppy_ui::ChoiceLabel::Message(message), .. } => Some((*message).to_owned()),
        _ => None,
    }
}

fn refused(error: &HostError) -> Option<&InstallRefusal> {
    match error {
        HostError::Customization(CustomizationError::Refused(refusal)) => Some(refusal),
        _ => None,
    }
}

fn rejected_with(error: &HostError, code: &AdmissionDiagnosticCode) -> bool {
    matches!(refused(error), Some(InstallRefusal::Rejected(rejection)) if rejection.has(code))
}

#[test]
fn the_packages_ledger_admits_installs_enables_tombstones_and_recovers() {
    let root = TempRoot::new("w2-ext", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let world = World::new(clock());
    let ledger = composition.layout.path(LayoutKey::PackagesDb).to_path_buf();

    // A start reads; the ledger does not exist until something is installed.
    let host = start_host(&composition, config(), &world);
    assert_eq!(host.ledger_recovery(), LedgerRecovery::default());
    assert!(!ledger.exists(), "starting writes no ledger");

    // Admission comes first. A tree that leaves the package, bytes that are not the digested ones and
    // a grant the definition never asked for are refused, and the ledger is never created.
    let mut escaping = definition("escaping");
    escaping["tree"].as_array_mut().unwrap().push(file_node("../outside.md", b"x"));
    reseal(&mut escaping);
    let error = host.install_package(&install(&escaping, false, false)).unwrap_err();
    assert!(rejected_with(&error, &AdmissionDiagnosticCode::InvalidArchivePath(PathViolation::Traversal)), "{error:?}");
    let mut tampered = definition("tampered");
    tampered["tree"][1] = file_node("agents/code-reviewer.md", b"# reviewer, now with a payload");
    let error = host.install_package(&install(&tampered, false, false)).unwrap_err();
    assert!(
        matches!(
            refused(&error),
            Some(InstallRefusal::Rejected(rejection)) if rejection
                .diagnostics
                .iter()
                .any(|diagnostic| matches!(diagnostic.code, AdmissionDiagnosticCode::ContentDigestMismatch { .. }))
        ),
        "{error:?}"
    );
    let mut asking = install(&definition("asking"), false, false);
    asking.grants.push(GrantRecord { capability: String::from("network"), source_key: None });
    let error = host.install_package(&asking).unwrap_err();
    assert_eq!(refused(&error), Some(&InstallRefusal::UndeclaredGrant(String::from("network"))));
    assert!(!ledger.exists(), "a refused package never reaches the ledger");
    let mut rt = runtime(host.open_window(Surface::Customization), false);
    assert!(element(&rt, "customization/empty").is_some());

    // Install: one transaction, and the engine reads the full snapshot the ledger derives from it.
    let office = PackageKey { id: pid("acme:office"), scope: InstallScope::Global };
    host_of(&rt).install_package(&install(&definition("office"), false, false)).unwrap();
    assert!(ledger.exists());
    assert_eq!(
        host_of(&rt).package_state(&office.id, &office.scope),
        Some(PackageRuntimeState::PendingReload),
        "committed, not yet loaded by the engine"
    );
    host_of(&rt).extensions_loaded(HashMap::from([(office.clone(), content(&definition("office")))]));
    assert_eq!(host_of(&rt).package_state(&office.id, &office.scope), Some(PackageRuntimeState::Active));
    let all = vec![
        String::from("skill:skills/conventional-commits/SKILL.md"),
        String::from("skill:skills/safe-refactor/SKILL.md"),
        String::from("agent:agents/code-reviewer.md"),
    ];
    assert_typed_snapshot(&composition);
    let snapshot = published(&composition);
    assert_eq!(snapshot["v"], json!(1));
    assert_eq!(live_entries(&snapshot, "acme:office"), Some(all.clone()));
    assert_eq!(snapshot["enabledSkillDirs"].as_array().unwrap().len(), 2, "{snapshot}");
    assert_eq!(real_reader(&composition)["live"]["acme:office"], json!(all));
    refresh(&mut rt);
    press(&mut rt, "customization/installed-item");
    let page = host_of(&rt).page(rt.state.window()).unwrap();
    assert_eq!(badge(&page, "customization/detail-status").as_deref(), Some(Message::CustomizationStatusEnabled.key()));

    // Disable from the Customization Center: committed and republished with nothing of it live.
    press(&mut rt, "customization/detail-enabled");
    assert_eq!(host_of(&rt).package_state(&office.id, &office.scope), Some(PackageRuntimeState::Disabled));
    let snapshot = published(&composition);
    assert_eq!(live_entries(&snapshot, "acme:office"), Some(Vec::new()), "a disabled package runs nothing");
    assert_eq!(snapshot["enabledSkillDirs"], json!([]));
    assert_eq!(real_reader(&composition)["live"]["acme:office"], json!([]));
    assert_typed_snapshot(&composition);
    let page = host_of(&rt).page(rt.state.window()).unwrap();
    assert_eq!(
        badge(&page, "customization/detail-status").as_deref(),
        Some(Message::CustomizationStatusDisabled.key())
    );
    press(&mut rt, "customization/detail-enabled");
    assert_eq!(live_entries(&published(&composition), "acme:office"), Some(all.clone()));

    // A preinstalled package removed by the user stays removed: it leaves a tombstone.
    host_of(&rt).install_package(&install(&definition("seed"), true, false)).unwrap();
    refresh(&mut rt);
    press(&mut rt, "customization/installed-item#1");
    assert_eq!(text_of(&rt, "customization/detail-name").as_deref(), Some("acme:seed"));
    press(&mut rt, "customization/detail-uninstall");
    assert!(host_of(&rt).package_tombstoned(&pid("acme:seed")).unwrap());
    assert_eq!(host_of(&rt).package_state(&pid("acme:seed"), &InstallScope::Global), None);
    assert_eq!(live_entries(&published(&composition), "acme:seed"), None);

    // Host code waits for the user's consent and is not published before it; granted, it is
    // published bound to its source and isolated runtime.
    let guard = host_code("guard");
    let guard_key = PackageKey { id: pid("acme:guard"), scope: InstallScope::Global };
    host_of(&rt).install_package(&install(&guard, false, false)).unwrap();
    assert_eq!(host_of(&rt).package_state(&guard_key.id, &guard_key.scope), Some(PackageRuntimeState::NeedsConsent));
    assert_eq!(live_entries(&published(&composition), "acme:guard"), None, "ungranted host code is not published");
    host_of(&rt).install_package(&install(&guard, false, true)).unwrap();
    assert_eq!(host_of(&rt).package_state(&guard_key.id, &guard_key.scope), Some(PackageRuntimeState::PendingReload));
    let snapshot = published(&composition);
    let published_guard =
        snapshot["packages"].as_array().unwrap().iter().find(|package| package["packageId"] == "acme:guard").unwrap();
    assert_eq!(
        (published_guard["hostCode"].clone(), published_guard["grants"].clone()),
        (json!(true), json!(["host-code"]))
    );
    let binding = &published_guard["entries"][0]["hostCode"];
    assert_eq!((binding["materialization"].clone(), binding["sourceKey"].clone()), (json!("copy"), json!(SOURCE_KEY)));
    assert_eq!(live_entries(&snapshot, "acme:guard"), Some(vec![PLUGIN_ENTRY.to_owned()]));
    assert_eq!(real_reader(&composition)["live"]["acme:guard"], json!([PLUGIN_ENTRY]));
    assert_typed_snapshot(&composition);
    drop(rt);

    // The process dies twice mid-change: once before commit, once after commit but before the
    // runtime snapshot was published.
    {
        let db = raw_ledger(&composition);
        let at = world.clock.now_utc();
        let interrupted = db.begin(TxOp::Install, at).unwrap();
        drop(interrupted);
        drop(db);
    }
    let host = start_host(&composition, config(), &world);
    assert_eq!(host.ledger_recovery(), LedgerRecovery { aborted: 1, republished: 0 });
    // The committed package is still there; the new engine generation has not loaded it yet.
    assert_eq!(host.package_state(&office.id, &office.scope), Some(PackageRuntimeState::PendingReload));
    assert_eq!(host.package_state(&pid("acme:never"), &InstallScope::Global), None);
    drop(host);
    {
        let db = raw_ledger(&composition);
        let at = world.clock.now_utc();
        let prepared = db.begin(TxOp::Install, at).unwrap();
        let committed = db.install_package_tx(&prepared, &install(&bare("sheets"), false, false), at).unwrap();
        drop(committed);
        drop(db);
    }
    assert_eq!(
        live_entries(&published(&composition), "acme:sheets"),
        None,
        "the crash left the snapshot behind the ledger"
    );
    let host = start_host(&composition, config(), &world);
    assert_eq!(host.ledger_recovery(), LedgerRecovery { aborted: 0, republished: 1 });
    assert_eq!(
        host.package_state(&pid("acme:sheets"), &InstallScope::Global),
        Some(PackageRuntimeState::PendingReload)
    );
    assert_eq!(live_entries(&published(&composition), "acme:sheets"), Some(Vec::new()), "the start republished it");
    assert_typed_snapshot(&composition);
    assert!(host.package_tombstoned(&pid("acme:seed")).unwrap(), "the tombstone survived every restart");
    drop(host);

    // The replayed change was finished after its snapshot was published: nothing is left for the
    // next start.
    let host = start_host(&composition, config(), &world);
    assert_eq!(host.ledger_recovery(), LedgerRecovery::default());
    assert_eq!(live_entries(&published(&composition), "acme:sheets"), Some(Vec::new()));
}

/// A press in the Customization Center never waits for the ledger: the change is made behind the
/// work queued before it, the page keeps the committed rows until it lands, and a programmatic
/// change never overtakes it.
#[test]
fn a_customization_press_changes_the_ledger_off_the_frame_and_in_order() {
    let root = TempRoot::new("w2-ext-lane", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let mut world = World::new(clock());
    let inbox = Arc::new(ModelInbox::default());
    world.inbox = Some(Arc::clone(&inbox));
    let office = PackageKey { id: pid("acme:office"), scope: InstallScope::Global };
    let host = start_host(&composition, config(), &world);
    host.install_package(&install(&definition("office"), false, false)).unwrap();
    host.extensions_loaded(HashMap::from([(office.clone(), content(&definition("office")))]));
    let mut rt = runtime(host.open_window(Surface::Customization), false);
    press(&mut rt, "customization/installed-item");
    let state = |host: &DesktopHost| host.package_state(&office.id, &office.scope);
    let enabled = |rt: &codepuppy_ui::host::Runtime<codepuppy_desktop::WindowShell>| {
        let page = host_of(rt).page(rt.state.window()).unwrap();
        badge(&page, "customization/detail-status")
    };

    // An automation's prompt is on its way to the engine: the change waits behind it.
    let gate = inbox.hold();
    host.upsert_automation(hourly("auto-ahead")).unwrap();
    let window = rt.state.window();
    host.automation_action(window, AutomationAction::RunNow(AutomationId::new("auto-ahead").unwrap())).unwrap();
    gate.wait_entered(1);
    press_only(&mut rt, "customization/detail-enabled");
    assert_eq!(host.pending_background_jobs(), 2, "the press only queued the change");
    assert_eq!(state(&host), Some(PackageRuntimeState::Active), "the committed row is shown until it changes");
    assert_eq!(enabled(&rt).as_deref(), Some(Message::CustomizationStatusEnabled.key()));
    assert_ne!(live_entries(&published(&composition), "acme:office"), Some(Vec::new()));

    // A programmatic install waits for it, so the ledger sees both in the order they were asked.
    gate.open();
    host.install_package(&install(&definition("sheets"), false, false)).unwrap();
    assert_eq!(state(&host), Some(PackageRuntimeState::Disabled));
    let snapshot = published(&composition);
    assert_eq!(live_entries(&snapshot, "acme:office"), Some(Vec::new()), "the change was published as it landed");
    assert!(live_entries(&snapshot, "acme:sheets").is_some_and(|live| !live.is_empty()));
    refresh(&mut rt);
    assert_eq!(enabled(&rt).as_deref(), Some(Message::CustomizationStatusDisabled.key()));

    // An uninstall takes the entry off the page once it landed; pressing for one that is gone is
    // refused by name.
    press(&mut rt, "customization/detail-uninstall");
    assert_eq!(state(&host), None);
    assert!(element(&rt, "customization/detail-name").is_none(), "nothing is selected any more");
    let item = feature_customization::ItemRef { id: office.id.clone(), scope: office.scope.clone() };
    let gone = feature_customization::FeatureAction::ToggleEnabled { item, enabled: true };
    host.customization_action(window, gone).unwrap();
    host.flush_background();
    assert_eq!(
        host.job_error(window),
        Some(HostError::Customization(CustomizationError::Domain(codepuppy_extensions::DomainError::NotInstalled)))
    );
    drop(rt);
    drop(host);

    // Every change was finished: the next start has nothing to republish.
    let host = start_host(&composition, config(), &world);
    assert_eq!(host.ledger_recovery(), LedgerRecovery::default());
}

#[test]
fn crashing_host_code_stays_quarantined_and_out_of_the_snapshot_across_restarts_until_let_back_in() {
    let root = TempRoot::new("w2-quarantine", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let world = World::new(clock());
    let guard = host_code("guard");
    let key = PackageKey { id: pid("acme:guard"), scope: InstallScope::Global };

    let host = start_host(&composition, config(), &world);
    host.install_package(&install(&guard, false, true)).unwrap();
    host.extensions_loaded(HashMap::from([(key.clone(), content(&guard))]));
    assert_eq!(host.package_state(&key.id, &key.scope), Some(PackageRuntimeState::Active));
    let mut rt = runtime(host.open_window(Surface::Customization), false);

    // Host code that crashes while it is being imported is quarantined at once, in the ledger: the
    // republished snapshot keeps its entry, tripped and not live.
    let attempt_id = HostCodeAttemptId::new("hca_1").unwrap();
    host_of(&rt)
        .begin_host_code(BeginAttempt {
            attempt_id: attempt_id.clone(),
            package_id: key.id.clone(),
            generation: GENERATION,
            started_at: world.clock.now_utc(),
        })
        .unwrap();
    let events = host_of(&rt).report_host_code_crash(&CrashReport {
        generation: GENERATION,
        attempt: Some(attempt_id),
        reason: TripReason::UncaughtException,
    });
    assert!(
        events
            .iter()
            .any(|event| matches!(event, SupervisorEvent::PackageQuarantined { package, .. } if package == &key.id)),
        "{events:?}"
    );
    let state = host_of(&rt).package_state(&key.id, &key.scope);
    assert!(matches!(state, Some(PackageRuntimeState::Quarantined(_))), "{state:?}");
    let snapshot = published(&composition);
    let entry = &snapshot["packages"][0]["entries"][0];
    assert_eq!((entry["tripped"].clone(), entry["enabled"].clone()), (json!(true), json!(false)), "{snapshot}");
    assert_eq!(real_reader(&composition)["live"]["acme:guard"], json!([]));
    assert_typed_snapshot(&composition);
    refresh(&mut rt);
    assert!(element(&rt, "customization/quarantined").is_some(), "the quarantine banner is drawn");
    drop(rt);

    // After a restart the ledger's quarantine is restored before anything is republished: the
    // package is still quarantined, still not live, and a new load attempt is refused.
    let host = start_host(&composition, config(), &world);
    let state = host.package_state(&key.id, &key.scope);
    assert!(matches!(state, Some(PackageRuntimeState::Quarantined(_))), "{state:?}");
    assert_eq!(live_entries(&published(&composition), "acme:guard"), Some(Vec::new()));
    assert_typed_snapshot(&composition);
    assert_eq!(
        host.begin_host_code(BeginAttempt {
            attempt_id: HostCodeAttemptId::new("hca_2").unwrap(),
            package_id: key.id.clone(),
            generation: GENERATION,
            started_at: world.clock.now_utc(),
        }),
        Err(HostError::Customization(CustomizationError::Supervisor(SupervisorError::Quarantined)))
    );
    let mut rt = runtime(host.open_window(Surface::Customization), false);
    assert!(element(&rt, "customization/quarantined").is_some(), "the banner survives the restart");
    // A package of engine plugin code alone is listed under Packages.
    press(&mut rt, "customization/tab-packages");
    press(&mut rt, "customization/installed-item");
    let page = host_of(&rt).page(rt.state.window()).unwrap();
    assert_eq!(badge(&page, "customization/detail-status").as_deref(), Some(Message::CustomizationQuarantined.key()));

    // Let back in: the ledger clears the trip and the plugin is live in the snapshot again.
    press(&mut rt, "customization/detail-reset");
    assert_eq!(host_of(&rt).package_state(&key.id, &key.scope), Some(PackageRuntimeState::PendingReload));
    assert!(element(&rt, "customization/quarantined").is_none());
    assert_eq!(live_entries(&published(&composition), "acme:guard"), Some(vec![PLUGIN_ENTRY.to_owned()]));
    assert_eq!(real_reader(&composition)["live"]["acme:guard"], json!([PLUGIN_ENTRY]));
    drop(rt);

    let host = start_host(&composition, config(), &world);
    assert_eq!(host.package_state(&key.id, &key.scope), Some(PackageRuntimeState::PendingReload));
    assert_eq!(live_entries(&published(&composition), "acme:guard"), Some(vec![PLUGIN_ENTRY.to_owned()]));
}

#[test]
fn a_ledger_that_cannot_be_read_after_a_commit_keeps_the_last_good_snapshot_and_rows() {
    let root = TempRoot::new("w2-unreadable", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let world = World::new(clock());
    let office = PackageKey { id: pid("acme:office"), scope: InstallScope::Global };

    let host = start_host(&composition, config(), &world);
    host.install_package(&install(&definition("office"), false, false)).unwrap();
    host.extensions_loaded(HashMap::from([(office.clone(), content(&definition("office")))]));
    let last_good = fs::read(composition.runtime_snapshot.path()).unwrap();

    // Another writer leaves a row whose definition no snapshot can be derived from.
    {
        let db = raw_ledger(&composition);
        let at = world.clock.now_utc();
        let mut broken = install(&bare("broken"), false, false);
        broken.manifest_json =
            String::from(r#"{"id":"acme:broken","provider":"bundled","name":"broken","entries":[]}"#);
        let prepared = db.begin(TxOp::Install, at).unwrap();
        let committed = db.install_package_tx(&prepared, &broken, at).unwrap();
        db.finish(committed, at).unwrap();
    }

    // The next change commits, but its rows cannot be read back: the change reports it, and
    // neither the snapshot on disk nor what the host shows turns into an empty ledger.
    assert_eq!(
        host.install_package(&install(&definition("sheets"), false, false)),
        Err(HostError::Customization(CustomizationError::Ledger(PackagesDbError::Integrity)))
    );
    assert_eq!(fs::read(composition.runtime_snapshot.path()).unwrap(), last_good, "the last good snapshot stays");
    assert_eq!(
        host.package_state(&office.id, &office.scope),
        Some(PackageRuntimeState::Active),
        "the rows read before stay"
    );
    let rt = runtime(host.open_window(Surface::Customization), false);
    assert!(element(&rt, "customization/installed-item").is_some(), "the page is not shown empty");
}

fn hourly(id: &str) -> AutomationTask {
    AutomationTask {
        id: AutomationId::new(id).unwrap(),
        name: String::from("每小时整理"),
        prompt: String::from("整理今天的提交并写一份简报"),
        enabled: true,
        schedule: ScheduleSpec::Interval { every_minutes: 60 },
        overlap: OverlapPolicy::Skip,
        catch_up: CatchUpPolicy::SkipMissed,
        anchor: clock().now_utc(),
        next_due: None,
        queued: None,
    }
}

#[test]
fn an_automation_whose_steer_receipt_was_lost_runs_once_across_a_restart_and_its_report_reopens_read_only() {
    let root = TempRoot::new("w2-auto", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let mut world = World::new(clock());
    let inbox = Arc::new(ModelInbox::default());
    world.inbox = Some(inbox.clone());
    let previews = Arc::new(TablePreviews::default());
    world.previews = Some(previews.clone());

    let host = start_host(&composition, config(), &world);
    host.upsert_automation(hourly("auto_brief")).unwrap();
    assert!(composition.automations.ledger_path().exists(), "the run ledger is one document of the data root");

    // The slot is staged as `queue`, then steered; the steer takes effect but its receipt is lost
    // and the probe after it gets no answer. The process dies with the ledger saying Staged.
    world.clock.advance_millis(HOUR);
    inbox.lose_next_steer_receipt();
    inbox.unreachable_for(1);
    assert_eq!(host.tick_automations().unwrap(), 1);
    let stages = inbox.stages.lock().unwrap().clone();
    assert_eq!(stages.len(), 1);
    assert_eq!((stages[0].delivery, stages[0].resume), (PromptDelivery::Queue, false));
    let run = host.automation_snapshot().unwrap().runs[0].clone();
    assert_eq!(run.phase, RunPhase::Staged);
    assert_eq!(inbox.execution_count(), 1);
    drop(host);

    // The next start only probes: the run is found running, nothing is staged or steered again.
    let mutations = inbox.mutations();
    let host = start_host(&composition, config(), &world);
    let recovered = host.automation_recovered();
    assert_eq!(recovered.len(), 1);
    assert!(matches!(recovered[0].phase, RunPhase::Running { .. }), "{:?}", recovered[0].phase);
    assert_eq!(inbox.mutations(), mutations, "recovery only probes");
    assert_eq!(host.tick_automations().unwrap(), 0, "the same slot never starts twice");
    assert_eq!((inbox.stage_count(), inbox.execution_count()), (1, 1));

    // The turn ends; its report, a file of the workspace, is opened from the history read-only.
    let mut rt = runtime(host.open_window(Surface::Automations), false);
    let chat = host_of(&rt).chat(rt.state.window()).unwrap();
    let report = PreviewResourceRef::WorkspaceFile {
        workspace_id: chat.workspace.clone(),
        relative_path: String::from("reports/brief.md"),
    };
    previews.serve_file(&chat.workspace, &chat.directory, "reports/brief.md", "# 简报\n三项提交".as_bytes());
    inbox.finish(&run.staged, TurnOutcome::Completed { report: report.clone() });
    let settled =
        host_of(&rt).settle_automation(&run.run_id, TurnOutcome::Completed { report: report.clone() }).unwrap();
    assert!(matches!(settled, RunPhase::Succeeded { .. }), "{settled:?}");
    refresh(&mut rt);
    press(&mut rt, "automation/task");
    assert!(element(&rt, "automation/run-0").is_some(), "the run is in the history");
    let mutations = inbox.mutations();
    press(&mut rt, "automation/run-0-report");
    assert!(previews.take_asked().contains(&report), "the report is re-authorised before it is read");
    assert!(
        host_of(&rt).take_preview_effects().iter().any(|effect| matches!(effect, Effect::Fetch { .. })),
        "the report is read"
    );
    press(&mut rt, "automation/run-0-report");
    assert_eq!(inbox.mutations(), mutations, "reopening a report dispatches nothing");
    assert_eq!(inbox.execution_count(), 1);
    assert!(element(&rt, "automation/report-note").is_some());
}

#[test]
fn of_two_consecutive_runs_the_automations_page_shows_the_latest() {
    let root = TempRoot::new("w2-auto-latest", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let mut world = World::new(clock());
    let inbox = Arc::new(ModelInbox::default());
    world.inbox = Some(inbox.clone());
    let previews = Arc::new(TablePreviews::default());
    world.previews = Some(previews.clone());

    let host = start_host(&composition, config(), &world);
    host.upsert_automation(hourly("auto_digest")).unwrap();
    let mut rt = runtime(host.open_window(Surface::Automations), false);
    let chat = host_of(&rt).chat(rt.state.window()).unwrap();
    let report_of = |name: &str| PreviewResourceRef::WorkspaceFile {
        workspace_id: chat.workspace.clone(),
        relative_path: format!("reports/{name}.md"),
    };

    // The first slot fails.
    world.clock.advance_millis(HOUR);
    assert_eq!(host_of(&rt).tick_automations().unwrap(), 1);
    let first = host_of(&rt).automation_snapshot().unwrap().runs[0].clone();
    inbox.finish(&first.staged, TurnOutcome::Failed);
    let settled = host_of(&rt).settle_automation(&first.run_id, TurnOutcome::Failed).unwrap();
    assert!(matches!(settled, RunPhase::Failed { .. }), "{settled:?}");

    // The next slot succeeds with its own report.
    world.clock.advance_millis(HOUR);
    assert_eq!(host_of(&rt).tick_automations().unwrap(), 1);
    let runs = host_of(&rt).automation_snapshot().unwrap().runs;
    let second = runs.iter().find(|run| run.run_id != first.run_id).unwrap().clone();
    let report = report_of("digest-2");
    previews.serve_file(&chat.workspace, &chat.directory, "reports/digest-2.md", "# 简报\n第二次".as_bytes());
    inbox.finish(&second.staged, TurnOutcome::Completed { report: report.clone() });
    let settled =
        host_of(&rt).settle_automation(&second.run_id, TurnOutcome::Completed { report: report.clone() }).unwrap();
    assert!(matches!(settled, RunPhase::Succeeded { .. }), "{settled:?}");
    assert_eq!(inbox.execution_count(), 2);

    // The page reports the latest run, and its report is the one reopened.
    refresh(&mut rt);
    press(&mut rt, "automation/task");
    let page = host_of(&rt).page(rt.state.window()).unwrap();
    assert_eq!(badge(&page, "automation/last-run").as_deref(), Some(Message::AutomationRunSucceeded.key()));
    let mut statuses: Vec<String> =
        ["automation/run-0-status", "automation/run-1-status"].iter().filter_map(|key| badge(&page, key)).collect();
    statuses.sort();
    let mut expected =
        vec![Message::AutomationRunSucceeded.key().to_owned(), Message::AutomationRunFailed.key().to_owned()];
    expected.sort();
    assert_eq!(statuses, expected, "both runs are in the history");
    assert!(element(&rt, "automation/run-2").is_none());
    press(&mut rt, "automation/view-report");
    assert_eq!(previews.take_asked(), vec![report], "the latest run's report is reopened");
}

#[test]
fn an_ambiguous_billable_cloud_dispatch_is_reconciled_by_request_id_after_a_restart_without_a_second_send() {
    let root = TempRoot::new("w2-cloud", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let mut world = World::new(clock());
    let cloud = ScriptedCloud::new(&composition);
    world.cloud = Some(cloud.clone());

    let host = start_host(&composition, config(), &world);
    cloud.answer(ambiguous_answer(AmbiguousCause::Timeout));
    cloud.find(ReconcileFinding::Unreachable { cause: AmbiguousCause::Transport });
    let call = CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"code-review"}"#.to_vec());
    let outcome = host.cloud_dispatch(&call).unwrap();
    let sent = cloud.sent(0);
    let request_id = sent.request_id().clone();
    assert_eq!(
        outcome,
        DispatchOutcome::Unconfirmed { request_id: request_id.clone(), cause: AmbiguousCause::Transport }
    );
    let at_send = cloud.ledger_at_send.lock().unwrap()[0].clone().expect("the ledger was on disk before the send");
    assert!(at_send.contains("\"pre-committed\""), "{at_send}");
    assert!(at_send.contains(request_id.as_str()));
    assert_eq!((cloud.send_count(), cloud.lookup_count()), (1, 1));
    assert!(composition.cloud_state.path(CloudStateFile::PendingRuns).exists());
    drop(host);

    // The next start looks the run up read-only and settles it; the request is never resent.
    cloud.find(ReconcileFinding::Received { job: Some(CloudJobId::new("job_7").unwrap()) });
    let host = start_host(&composition, config(), &world);
    let recovery = host.cloud_recovery().expect("the start reconciled unfinished runs");
    assert_eq!(
        recovery.reconciled,
        vec![DispatchOutcome::Accepted { request_id: request_id.clone(), job: CloudJobId::new("job_7").unwrap() }]
    );
    assert_eq!(cloud.send_count(), 1, "zero duplicate charges");
    assert_eq!(cloud.lookup_count(), 2);
    let pending = host.cloud_snapshot().unwrap().pending;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].request_id, request_id);
    assert!(host.cloud_reconcile(&request_id).is_err(), "a settled run is not looked up again");
    assert_eq!(cloud.send_count(), 1);

    // A second dispatch after the restart is a new request with its own id, charged once; the
    // ledger keeps both, each bound to its own job.
    cloud.answer(Ok(CloudAnswer::Accepted { job: CloudJobId::new("job_8").unwrap() }));
    let second = host.cloud_dispatch(&call).unwrap();
    let second_id = cloud.sent(1).request_id().clone();
    assert_ne!(second_id, request_id, "a restart never reuses a request id the ledger holds");
    assert_eq!(
        second,
        DispatchOutcome::Accepted { request_id: second_id.clone(), job: CloudJobId::new("job_8").unwrap() }
    );
    assert_eq!(cloud.send_count(), 2);
    let bound = |pending: &[codepuppy_cloud::PendingRun]| -> Vec<(String, Option<String>)> {
        pending
            .iter()
            .map(|run| (run.request_id.as_str().to_owned(), run.job().map(|job| job.as_str().to_owned())))
            .collect()
    };
    let expected = vec![
        (request_id.as_str().to_owned(), Some(String::from("job_7"))),
        (second_id.as_str().to_owned(), Some(String::from("job_8"))),
    ];
    assert_eq!(bound(&host.cloud_snapshot().unwrap().pending), expected);
    let on_disk: codepuppy_cloud::PendingRunsDocument =
        serde_json::from_slice(&fs::read(composition.cloud_state.path(CloudStateFile::PendingRuns)).unwrap()).unwrap();
    assert_eq!(bound(&on_disk.runs), expected, "both runs are on disk");
    drop(host);
    let host = start_host(&composition, config(), &world);
    assert_eq!(bound(&host.cloud_snapshot().unwrap().pending), expected, "and both survive the next restart");
    assert_eq!(cloud.send_count(), 2);
}

#[test]
fn an_unconfirmed_approval_replays_its_original_decision_after_a_restart_and_a_card_decides_only_itself() {
    use codepuppy_contracts::entities::{ApprovalRequestId, CanonicalDirectory, CanonicalToolId, SessionId};
    use codepuppy_contracts::ports::TimestampedIdMint;
    use codepuppy_contracts::primitives::EpochFence;
    use codepuppy_desktop::application::approval_desk::{
        ApprovalChoice, ApprovalDesk, ApprovalError, ApprovalReplyPort, DecisionContext, DecisionStores,
    };
    use codepuppy_desktop::composition::local::LocalDirectoryApprovals;
    use codepuppy_permissions::DomainError;
    use codepuppy_permissions::directory_fence::ProtectedRoots;
    use codepuppy_permissions::fingerprint::{ApprovalAction, ApprovalFacts};

    let root = TempRoot::new("w2-desk", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let clock = clock();
    let replies = RecordingReplies::new(&composition);
    let port: Arc<dyn ApprovalReplyPort> = replies.clone();
    let directory = LocalDirectoryApprovals { stores: &composition.policy, account: None };
    let protected = ProtectedRoots::default();
    let stores = DecisionStores {
        policy: &composition.policy,
        replies: Some(&port),
        directory: &directory,
        protected: &protected,
    };
    let fence = EpochFence {
        account_epoch: codepuppy_contracts::entities::AccountEpoch::new(1),
        engine_generation: codepuppy_contracts::entities::EngineGeneration::new(1),
        workspace_id: None,
    };
    let facts = |program: &str| ApprovalFacts {
        canonical_tool_id: CanonicalToolId::new("builtin:shell").unwrap(),
        origin: codepuppy_contracts::entities::ToolOrigin::Builtin,
        namespace: None,
        action: ApprovalAction::Shell { program: program.to_owned() },
        normalized_resources: vec![program.to_owned(), String::from("test")],
        binding_evidence_digest: None,
        workspace_directory: Some(CanonicalDirectory::new("/work/repo").unwrap()),
        target_identity: None,
    };
    let session = SessionId::new("ses_desk").unwrap();
    let first = ApprovalRequestId::new("apr_first").unwrap();
    let second = ApprovalRequestId::new("apr_second").unwrap();
    let context = DecisionContext { account: None };

    // Two requests wait; a card drawn for the second decides the second only.
    let ids = TimestampedIdMint::new(clock.now_utc().epoch_millis(), 7);
    let mut desk = ApprovalDesk::new(fence.clone(), Some(composition.approval_journal.clone()));
    desk.ask(first.clone(), session.clone(), facts("cargo"), String::from("cargo test"), fence.clone(), clock.as_ref())
        .unwrap();
    desk.ask(second.clone(), session.clone(), facts("npm"), String::from("npm test"), fence.clone(), clock.as_ref())
        .unwrap();
    let card = desk.get(&second).unwrap().presented();
    desk.decide(&card, ApprovalChoice::Deny, &context, &stores, clock.as_ref(), &ids).unwrap();
    assert_eq!(replies.sent().len(), 1);
    assert_eq!(replies.sent()[0].request, second, "the press decided the card it was drawn on");
    assert!(desk.get(&first).is_some(), "the other request still waits");
    // A press on the gone card decides nothing, even though another request waits.
    assert_eq!(
        desk.decide(&card, ApprovalChoice::Once, &context, &stores, clock.as_ref(), &ids),
        Err(ApprovalError::Unknown)
    );

    // The reply to the first is lost: its decision stays journaled with its id.
    *replies.lose.lock().unwrap() = 1;
    let card = desk.get(&first).unwrap().presented();
    let lost = desk.decide(&card, ApprovalChoice::Once, &context, &stores, clock.as_ref(), &ids);
    assert_eq!(lost, Err(ApprovalError::Permissions(DomainError::ReplyUnconfirmed)));
    let journaled = composition.approval_journal.load().unwrap().remove(&first).expect("journaled before the reply");
    drop(desk);

    // After a restart the same request is answered again with the original decision id.
    let restarted_ids = TimestampedIdMint::new(clock.now_utc().epoch_millis(), 8);
    let mut desk = ApprovalDesk::new(fence.clone(), Some(composition.approval_journal.clone()));
    assert_eq!(desk.journaled(&first).map(|record| record.decision_id), Some(journaled.decision_id.clone()));
    desk.ask(first.clone(), session.clone(), facts("cargo"), String::from("cargo test"), fence.clone(), clock.as_ref())
        .unwrap();
    // A different answer than the unconfirmed one is refused rather than sent as a second decision.
    let card = desk.get(&first).unwrap().presented();
    assert_eq!(
        desk.decide(&card, ApprovalChoice::Deny, &context, &stores, clock.as_ref(), &restarted_ids),
        Err(ApprovalError::Permissions(DomainError::DecisionPendingReconciliation))
    );
    let receipt =
        desk.decide(&card, ApprovalChoice::Once, &context, &stores, clock.as_ref(), &restarted_ids).unwrap().unwrap();
    assert_eq!(receipt.decision_id, journaled.decision_id, "the replay keeps the original decision id");
    assert!(
        !composition.approval_journal.load().unwrap().contains_key(&first),
        "a settled decision leaves the journal"
    );

    // A card drawn before the engine generation changed decides nothing.
    desk.ask(second.clone(), session, facts("npm"), String::from("npm test"), fence.clone(), clock.as_ref()).unwrap();
    let stale = desk.get(&second).unwrap().presented();
    let next = EpochFence { engine_generation: codepuppy_contracts::entities::EngineGeneration::new(2), ..fence };
    desk.fence_advanced(next, clock.as_ref());
    assert_eq!(
        desk.decide(&stale, ApprovalChoice::Once, &context, &stores, clock.as_ref(), &restarted_ids),
        Err(ApprovalError::Unknown)
    );
}
