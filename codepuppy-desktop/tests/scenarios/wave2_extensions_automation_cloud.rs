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
//! - Credentials: a managed engine gets those of the packages and those of the account in one table,
//!   from two owners that know nothing of each other; it hears at once of one that was replaced or
//!   taken away; a reference in any but its own exact spelling is not followed.
//! - What packages run: a managed engine hears of a file the user opens only while a language service that is
//!   switched on is for it; a connector's program is held by the engine's fence, and one started after a
//!   folder was opened writes there; the page shows what a package's options are set to and saves them. Over
//!   the engine of this repository, a program of another tool is imported on the page, gets its key there, is
//!   used by the model in every open folder, and ends when it is switched off.
//! - Automations: a slot staged as `queue`, steered, whose receipt was lost across a crash is
//!   reconciled read-only at the next start and runs exactly once; its report reopens read-only; of
//!   two consecutive runs the page shows the latest.
//! - Cloud: an ambiguous billable dispatch is on disk before it leaves, and is resolved by request
//!   id after a restart without a second send; a dispatch after the restart gets its own request id.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[cfg(target_os = "macos")]
#[path = "../support/candidate.rs"]
mod candidate;
#[cfg(target_os = "macos")]
#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/desktop.rs"]
mod support;

#[path = "../support/wave1.rs"]
mod fixtures;

#[path = "../support/wave2.rs"]
mod wave2;

#[path = "../support/packages.rs"]
mod packages;

#[path = "../support/production.rs"]
mod production;
#[path = "../support/rail.rs"]
mod rail;

use std::collections::HashSet;
use std::fs;
use std::process::Command;
use std::sync::Arc;

use codepuppy_automation::{AutomationTask, CatchUpPolicy, RunPhase, ScheduleSpec, TurnOutcome};
use codepuppy_cloud::{CloudAnswer, CloudToolCall, DispatchOutcome, FirstPartyCloudTool, ReconcileFinding};
use codepuppy_contracts::entities::{AutomationId, CloudJobId, HostCodeAttemptId, InstallScope, PreviewResourceRef};
use codepuppy_contracts::layout::{BuildChannel, CloudStateFile, LayoutKey};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::AmbiguousCause;
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_desktop::application::extensions_host::{CustomizationError, InstallRefusal, LedgerRecovery};
use codepuppy_desktop::bindings::problems::PROBLEMS_KEY;
use codepuppy_desktop::bindings::sidebar::task_key;
use codepuppy_desktop::{Composition, DesktopHost, HostConfig, HostError, PlatformWriteHardening, Surface};
use codepuppy_extensions::package_validator::{AdmissionDiagnosticCode, PathViolation};
use codepuppy_extensions::standing::{PackageRuntimeState, Unagreed};
use codepuppy_extensions::supervisor::{BeginAttempt, CrashReport, SupervisorError, SupervisorEvent, TripReason};
use codepuppy_preview::Effect;
use codepuppy_storage::packages_db::{GrantRecord, PackageKey};
use codepuppy_storage::{PackagesDb, PackagesDbError, RuntimeSnapshotInputs, TxOp};
use codepuppy_ui::{Locale, Message};
use entrypoints::{DETAIL_MENU, INSTALLED, cards, choose_in, choose_only, open_installed, package_status, words_of};
use fixtures::*;
use packages::*;
use serde_json::{Value, json};
use support::*;
use wave2::*;

const HOUR: u32 = 3_600_000;
fn config() -> HostConfig {
    HostConfig { locale: Locale::ZhCn, ..signed_out_config() }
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
            plugin_data: &composition.engine_storage.data_home,
            // No package here ships per-platform trees, so the host platform changes nothing.
            platform: None,
            trust_prompt_version: 1,
            unavailable_entries: &unavailable,
        })
        .unwrap();
    assert_eq!(fs::read(composition.runtime_snapshot.path()).unwrap(), typed.encode().unwrap());
}

/// What the engine's real reader (`packages/ext/host/shared/extension-runtime-snapshot-read.ts`,
/// run with Bun) accepts from the published snapshot.
fn real_reader(composition: &Composition) -> Value {
    const SCRIPT: &str = r#"
import { runtimeSnapshotCache } from "./host/shared/extension-runtime-snapshot-read.ts"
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
        .current_dir(repo().join("packages/ext"))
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
    install_with_skills(host_of(&rt), &composition.layout, &install(&definition("office"), false, false));
    assert!(ledger.exists());
    assert_eq!(
        host_of(&rt).package_state(&office.id, &office.scope),
        Some(PackageRuntimeState::Active),
        "no engine runs that has loaded another"
    );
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
    open_installed(&mut rt, &office.id);
    assert_eq!(package_status(&rt).as_deref(), Some(Message::CustomizationStatusEnabled.key()), "no engine runs");

    // Disable from the Customization Center: committed and republished with nothing of it live.
    choose_in(&mut rt, DETAIL_MENU, Message::CustomizationTurnOn);
    assert_eq!(host_of(&rt).package_state(&office.id, &office.scope), Some(PackageRuntimeState::Disabled));
    let snapshot = published(&composition);
    assert_eq!(live_entries(&snapshot, "acme:office"), Some(Vec::new()), "a disabled package runs nothing");
    assert_eq!(snapshot["enabledSkillDirs"], json!([]));
    assert_eq!(real_reader(&composition)["live"]["acme:office"], json!([]));
    assert_typed_snapshot(&composition);
    assert_eq!(package_status(&rt).as_deref(), Some(Message::CustomizationWordOff.key()));
    choose_in(&mut rt, DETAIL_MENU, Message::CustomizationTurnOn);
    assert_eq!(live_entries(&published(&composition), "acme:office"), Some(all.clone()));

    // A preinstalled package removed by the user stays removed: it leaves a tombstone.
    install_with_skills(host_of(&rt), &composition.layout, &install(&definition("seed"), true, false));
    refresh(&mut rt);
    open_installed(&mut rt, &pid("acme:seed"));
    choose_in(&mut rt, DETAIL_MENU, Message::CustomizationRemove);
    assert!(host_of(&rt).package_tombstoned(&pid("acme:seed")).unwrap());
    assert_eq!(host_of(&rt).package_state(&pid("acme:seed"), &InstallScope::Global), None);
    assert_eq!(live_entries(&published(&composition), "acme:seed"), None);

    // Host code waits for the user's consent and is not published before it; granted, it is
    // published bound to its source and isolated runtime.
    let guard = host_code("guard");
    let guard_key = PackageKey { id: pid("acme:guard"), scope: InstallScope::Global };
    host_of(&rt).install_package(&install(&guard, false, false)).unwrap();
    assert_eq!(
        host_of(&rt).package_state(&guard_key.id, &guard_key.scope),
        Some(PackageRuntimeState::NeedsConsent(Unagreed::Code))
    );
    assert_eq!(live_entries(&published(&composition), "acme:guard"), None, "ungranted host code is not published");
    host_of(&rt).install_package(&install(&guard, false, true)).unwrap();
    assert_eq!(host_of(&rt).package_state(&guard_key.id, &guard_key.scope), Some(PackageRuntimeState::Active));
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
    drop((rt, host));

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
    // The committed package is still there.
    assert_eq!(host.package_state(&office.id, &office.scope), Some(PackageRuntimeState::Active));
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
    assert_eq!(host.package_state(&pid("acme:sheets"), &InstallScope::Global), Some(PackageRuntimeState::Active));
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

/// What is pressed in the Customization Center reaches the ledger and the engine's snapshot in the order it was
/// asked for: a programmatic change never overtakes it. That a press only queues its change is shown beside the
/// page (`application/customization.rs`), where the lane of the ledger can be kept busy.
#[test]
fn a_customization_press_and_a_programmatic_change_land_in_the_order_they_were_asked_for() {
    let root = TempRoot::new("w2-ext-lane", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let world = World::new(clock());
    let office = PackageKey { id: pid("acme:office"), scope: InstallScope::Global };
    let host = start_host(&composition, config(), &world);
    install_with_skills(&host, &composition.layout, &install(&definition("office"), false, false));
    let mut rt = runtime(host.open_window(Surface::Customization), false);
    open_installed(&mut rt, &office.id);
    let state = |host: &DesktopHost| host.package_state(&office.id, &office.scope);
    let enabled = package_status;

    // Nobody waits for the press before the next change is asked for.
    let window = rt.state.window();
    choose_only(&mut rt, DETAIL_MENU, Message::CustomizationTurnOn);
    install_with_skills(&host, &composition.layout, &install(&definition("sheets"), false, false));
    assert_eq!(state(&host), Some(PackageRuntimeState::Disabled));
    let snapshot = published(&composition);
    assert_eq!(live_entries(&snapshot, "acme:office"), Some(Vec::new()), "the change was published as it landed");
    assert!(live_entries(&snapshot, "acme:sheets").is_some_and(|live| !live.is_empty()));
    refresh(&mut rt);
    assert_eq!(enabled(&rt).as_deref(), Some(Message::CustomizationWordOff.key()));

    // An uninstall takes the entry off the page once it landed; pressing for one that is gone is
    // refused by name.
    choose_in(&mut rt, DETAIL_MENU, Message::CustomizationRemove);
    assert_eq!(state(&host), None);
    assert_eq!(enabled(&rt), None, "its page is not shown any more");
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
    assert_eq!(host.package_state(&key.id, &key.scope), Some(PackageRuntimeState::Active));
    let mut rt = runtime(host.open_window(Surface::Customization), false);

    // Host code that crashes while it is being imported is quarantined at once, in the ledger: the
    // republished snapshot keeps its entry, tripped and not live.
    let attempt_id = HostCodeAttemptId::new("hca_1").unwrap();
    host_of(&rt)
        .begin_host_code(BeginAttempt {
            attempt_id: attempt_id.clone(),
            package: key.clone(),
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
            .any(|event| matches!(event, SupervisorEvent::PackageQuarantined { package, .. } if package == &key)),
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
    open_installed(&mut rt, &key.id);
    assert!(element(&rt, "customization/detail-crashed").is_some(), "the page says that it crashed");
    drop((rt, host));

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
            package: key.clone(),
            generation: GENERATION,
            started_at: world.clock.now_utc(),
        }),
        Err(HostError::Customization(CustomizationError::Supervisor(SupervisorError::Quarantined)))
    );
    let mut rt = runtime(host.open_window(Surface::Customization), false);
    open_installed(&mut rt, &key.id);
    assert!(element(&rt, "customization/detail-crashed").is_some(), "that survives the restart");
    assert_eq!(package_status(&rt).as_deref(), Some(Message::CustomizationWordCrashed.key()));

    // Let back in: the ledger clears the trip and the plugin is live in the snapshot again.
    press(&mut rt, "customization/detail:reset");
    assert_eq!(host_of(&rt).package_state(&key.id, &key.scope), Some(PackageRuntimeState::Active));
    assert!(element(&rt, "customization/detail-crashed").is_none());
    assert_eq!(live_entries(&published(&composition), "acme:guard"), Some(vec![PLUGIN_ENTRY.to_owned()]));
    assert_eq!(real_reader(&composition)["live"]["acme:guard"], json!([PLUGIN_ENTRY]));
    drop((rt, host));

    let host = start_host(&composition, config(), &world);
    assert_eq!(host.package_state(&key.id, &key.scope), Some(PackageRuntimeState::Active));
    assert_eq!(live_entries(&published(&composition), "acme:guard"), Some(vec![PLUGIN_ENTRY.to_owned()]));

    // It breaks again. The title bar of every page says so, and lets it back in where the user is.
    let mut rt = runtime(host.open_window(Surface::Conversation), false);
    assert!(element(&rt, PROBLEMS_KEY).is_none());
    let attempt_id = HostCodeAttemptId::new("hca_3").unwrap();
    let (generation, reason) = (GENERATION, TripReason::UncaughtException);
    let begun = BeginAttempt {
        attempt_id: attempt_id.clone(),
        package: key.clone(),
        generation,
        started_at: world.clock.now_utc(),
    };
    host.begin_host_code(begun).unwrap();
    host.report_host_code_crash(&CrashReport { generation, attempt: Some(attempt_id), reason });
    refresh(&mut rt);
    press(&mut rt, PROBLEMS_KEY);
    press(&mut rt, "app/problems-list/app/package/all/acme:guard-solve");
    assert_eq!(host.package_state(&key.id, &key.scope), Some(PackageRuntimeState::Active));
    assert!(host.shows(rt.state.window(), Surface::Conversation) && element(&rt, PROBLEMS_KEY).is_none());
}

#[test]
fn a_ledger_that_cannot_be_read_after_a_commit_keeps_the_last_good_snapshot_and_rows() {
    let root = TempRoot::new("w2-unreadable", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let world = World::new(clock());
    let office = PackageKey { id: pid("acme:office"), scope: InstallScope::Global };

    let host = start_host(&composition, config(), &world);
    install_with_skills(&host, &composition.layout, &install(&definition("office"), false, false));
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
    let mut rt = runtime(host.open_window(Surface::Customization), false);
    press(&mut rt, "app/customize-packages");
    assert_eq!(cards(&rt, INSTALLED).len(), 1, "the page is not shown empty");
}

fn hourly(id: &str) -> AutomationTask {
    AutomationTask {
        id: AutomationId::new(id).unwrap(),
        name: String::from("每小时整理"),
        prompt: String::from("整理今天的提交并写一份简报"),
        enabled: true,
        schedule: ScheduleSpec::Interval { every_minutes: 60 },
        catch_up: CatchUpPolicy::SkipMissed,
        anchor: clock().now_utc(),
        next_due: None,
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
    press(&mut rt, &task_key(&run.automation));
    assert!(element(&rt, "automation/run-0-status").is_some(), "the run is in the history");
    let mutations = inbox.mutations();
    press(&mut rt, "automation/result#0");
    press(&mut rt, "automation/run-report");
    assert!(previews.take_asked().contains(&report), "the report is re-authorised before it is read");
    assert!(
        host_of(&rt).take_preview_effects().iter().any(|effect| matches!(effect, Effect::Fetch { .. })),
        "the report is read"
    );
    // The window went to the page with the preview pane; the report is reopened from the automations.
    assert!(host_of(&rt).shows(rt.state.window(), Surface::Workspace));
    press(&mut rt, Surface::Automations.tab_key());
    press(&mut rt, "automation/result#0");
    press(&mut rt, "automation/run-report");
    press(&mut rt, Surface::Automations.tab_key());
    assert_eq!(inbox.mutations(), mutations, "reopening a report dispatches nothing");
    assert_eq!(inbox.execution_count(), 1);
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
    press(&mut rt, &task_key(&second.automation));
    let statuses = [0, 1, 2].map(|run| text_of(&rt, &format!("automation/run-{run}-status")));
    let said = |message| Some(codepuppy_ui::I18nCatalog::new(codepuppy_ui::Locale::ZhCn).text(message).to_owned());
    let expected = [said(Message::AutomationRunSucceeded), said(Message::AutomationRunFailed), None];
    assert_eq!(statuses, expected, "both runs are in the history, the latest first");
    press(&mut rt, "automation/result#0");
    press(&mut rt, "automation/run-report");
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
    let account = host.account_service().unwrap();
    account.complete_sign_in(account.snapshot().epoch, grant("a", codepuppy_account::Edition::Cn, None)).unwrap();
    host.account_changed();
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
    let directory = LocalDirectoryApprovals;
    let protected = ProtectedRoots::default();
    let stores = DecisionStores {
        policy: &composition.policy,
        tools: None,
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
        normalized_resources: vec![format!("{program} test")],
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
    let journaled = desk.journaled(&first).expect("journaled before the reply").decision.clone();
    drop(desk);

    // After a restart the same request is answered again with the original decision id.
    let restarted_ids = TimestampedIdMint::new(clock.now_utc().epoch_millis(), 8);
    let mut desk = ApprovalDesk::new(fence.clone(), Some(composition.approval_journal.clone()));
    assert_eq!(desk.journaled(&first).map(|record| &record.decision), Some(&journaled));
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
    assert_eq!(receipt.decision_id, journaled.id, "the replay keeps the original decision id");
    assert!(root.compose().approval_journal.look().read.is_empty(), "a settled decision leaves the journal");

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

/// The packages of the Production host on a managed engine it starts itself: the fixture server of
/// `crates/codepuppy-engine/src/managed`, whose extension side writes down what its host tells it.
mod on_a_managed_engine {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    use codepuppy_contracts::entities::{EngineGeneration, EnginePurpose, WindowId};
    use codepuppy_contracts::layout::EngineStorageRoots;
    use codepuppy_contracts::primitives::Sha256Digest;
    use codepuppy_desktop::composition::engine::{EngineActivatorPort, EngineRuntimePorts, EngineStart};
    use codepuppy_desktop::composition::managed_engine::{EngineInstall, ManagedEngineActivator, ManagedEngineConfig};
    use codepuppy_desktop::runtime::StopReport;
    use codepuppy_desktop::runtime::resource_registry::CancelFlag;
    use codepuppy_desktop::{CompositionProfile, HostSeams, compose_for_profile};
    use codepuppy_engine::{ManagedLimits, ManagedNodeRuntime};
    use codepuppy_platform::RunningInstance;
    use codepuppy_preview::PreviewStatus;
    use codepuppy_storage::packages_db::{ComponentRecord, LedgerComponentKind, PackageInstall};
    use feature_workspace::FeatureAction as WorkspaceAction;

    use super::*;
    use crate::entrypoints::row_says;
    use crate::production::{CountingEngine, Outside, open_drawn, poll_until, sign_in};

    const SOON: Duration = Duration::from_secs(10);

    /// Once it hears of an opened file it says what its test put into `says`, one after the other.
    const EXTENSION: &str = r#"
        import { appendFileSync, existsSync, readFileSync } from "node:fs"
        const says = `${import.meta.dirname}/says`
        process.parentPort.on("message", ({ data }) => {
          const { type, revision, credentials } = data
          const told = type === "start" ? { type, credentials } : data
          appendFileSync(`${import.meta.dirname}/heard`, `${JSON.stringify(told)}\n`)
          if (type === "credentials" && revision) process.parentPort.postMessage({ type: "credentials.published", revision })
          if (type === "codepuppy.package.lsp.open" && existsSync(says))
            for (const said of JSON.parse(readFileSync(says, "utf8"))) process.parentPort.postMessage(said)
        })
    "#;

    fn on_path(program: &str) -> PathBuf {
        let path = std::env::var_os("PATH").unwrap();
        std::env::split_paths(&path).map(|folder| folder.join(program)).find(|found| found.is_file()).unwrap()
    }

    struct Bench {
        root: TempRoot,
        app: PathBuf,
        activator: Arc<ManagedEngineActivator>,
        /// The claim it was made for, until there is a host.
        instance: Mutex<Option<RunningInstance>>,
        generation: AtomicU64,
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.app).ok();
        }
    }

    impl Bench {
        fn new(name: &str) -> Self {
            let root = TempRoot::new(name, BuildChannel::Dev);
            let app = root.path.with_file_name(format!("{}-app", root.path.file_name().unwrap().to_str().unwrap()));
            fs::create_dir_all(&app).unwrap();
            let app = fs::canonicalize(app).unwrap();
            let server =
                repo().join("codepuppy-desktop/crates/codepuppy-engine/src/managed/fixtures/protocol-engine.mjs");
            let server = fs::canonicalize(server).unwrap();
            let entry = app.join("engine.mjs");
            fs::write(&entry, format!("import {:?}\n{EXTENSION}", format!("file://{}", server.display()))).unwrap();
            let install = EngineInstall {
                runtime: ManagedNodeRuntime::Node(on_path("node")),
                // This server enters no fence; that the module is there is all a start looks for.
                fence_addon: entry.clone(),
                ext_plugin: None,
                office_manifest: app.join("tools.json"),
                entry,
            };
            let limits = ManagedLimits { drain: Duration::from_secs(2), ..ManagedLimits::DEFAULT };
            let config =
                ManagedEngineConfig { install, home: Some(app.join("home")), limits, memory_inject_disabled: false };
            let roots = EngineStorageRoots::IsolatedUnderDataRoot;
            let instance = root.claim();
            let activator =
                Arc::new(ManagedEngineActivator::new(&root.layout(), &roots, config, instance.ownership()).unwrap());
            let instance = Mutex::new(Some(instance));
            // Apart from those of the host it belongs to.
            Self { root, app, activator, instance, generation: AtomicU64::new(100) }
        }

        fn host(&self, outside: &Outside) -> DesktopHost {
            let seams = HostSeams { engine: Some(self.activator.clone()), ..outside.seams() };
            let roots = EngineStorageRoots::IsolatedUnderDataRoot;
            let instance = self.instance.lock().unwrap().take().expect("this activator has its host");
            let layout = self.root.layout();
            let composed = compose_for_profile(CompositionProfile::Production, &layout, &roots, seams, instance);
            composed.unwrap().desktop_host(outside.config())
        }

        /// Starts the engine of the account that is signed in to `host`.
        fn run(&self, host: &DesktopHost) -> EngineRuntimePorts {
            let start = EngineStart {
                purpose: EnginePurpose::Interactive,
                account_epoch: host.account_snapshot().unwrap().epoch,
                generation: EngineGeneration::new(self.generation.fetch_add(1, Ordering::SeqCst)),
                cancel: CancelFlag::default(),
            };
            self.activator.activate_engine(&start).unwrap()
        }

        fn stop(&self, engine: &EngineRuntimePorts) {
            assert_eq!(self.activator.deactivate_engine(engine.instance, 5_000), StopReport::Released);
        }

        /// Everything of `kind` the engine's extension was told so far.
        fn heard(&self, kind: &str) -> Vec<Value> {
            let heard = fs::read_to_string(self.app.join("heard")).unwrap_or_default();
            let lines = heard.split_inclusive('\n').filter(|line| line.ends_with('\n'));
            lines.map(|line| serde_json::from_str(line).unwrap()).filter(|told: &Value| told["type"] == kind).collect()
        }

        /// The first of `kind` that `wanted` takes, once it was told so.
        fn hears(&self, kind: &str, wanted: impl Fn(&Value) -> bool) -> Value {
            let deadline = Instant::now() + SOON;
            loop {
                if let Some(found) = self.heard(kind).into_iter().find(&wanted) {
                    return found;
                }
                assert!(Instant::now() < deadline, "no such {kind}; {} were told", self.heard(kind).len());
                std::thread::sleep(Duration::from_millis(2));
            }
        }

        /// The table the engine was handed last.
        fn table(&self) -> Value {
            self.heard("credentials").pop().or_else(|| self.heard("start").pop()).unwrap()["credentials"].clone()
        }

        /// Where the published app keeps the credentials of the package `id`
        /// (`packages/ext/host/main/codepuppy-secret-files.ts`: `<packageKey>/<transaction>/<name>`).
        fn credentials_of(&self, id: &str) -> PathBuf {
            let key = Sha256Digest::hash_bytes(format!("global\n\n{id}").as_bytes()).to_hex();
            self.root.compose().layout.path(LayoutKey::PackageSecrets).join(&key[..32])
        }

        /// Puts on record where the secrets of the package `id` are, each by its id, as the published store's
        /// writer does: a ledger it left is read here.
        fn record(&self, id: &str, secrets: &[(&str, &str)]) {
            const SCRIPT: &str = r#"
                import { Database } from "bun:sqlite"
                const db = new Database(process.env.LEDGER)
                db.run("PRAGMA busy_timeout = 5000")
                const { pkg } = db.query("SELECT pkg FROM packages WHERE package_id = ?").get(process.env.PACKAGE)
                db.run("DELETE FROM package_secrets WHERE pkg = ?", [pkg])
                for (const [secret, path] of JSON.parse(process.env.SECRETS))
                  db.run(
                    "INSERT INTO package_secrets (pkg, secret_id, credential_path, tx_id) VALUES (?, ?, ?, 'tx-1')",
                    [pkg, secret, path],
                  )
            "#;
            let ledger = self.root.compose().layout.path(LayoutKey::PackagesDb).to_path_buf();
            let secrets = json!(secrets).to_string();
            let named = [("LEDGER", ledger.to_str().unwrap()), ("PACKAGE", id), ("SECRETS", secrets.as_str())];
            bun(SCRIPT, &named);
        }
    }

    /// What `script` prints, run beside the sources of `packages/util`.
    fn bun(script: &str, environment: &[(&str, &str)]) -> String {
        let bun = std::env::var_os("BUN").unwrap_or_else(|| "bun".into());
        let mut ran = Command::new(bun);
        ran.args(["-e", script]).current_dir(repo().join("packages/util")).envs(environment.iter().copied());
        let ran = ran.output().unwrap();
        assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));
        String::from_utf8(ran.stdout).unwrap()
    }

    /// The dev-kit under `acme:notes`, with the secrets `ids` its user supplies.
    fn with_secrets(ids: &[&str]) -> Value {
        let mut definition = definition("notes");
        let (entry, file) = (definition["entries"][0]["id"].clone(), definition["entries"][0]["sourcePath"].clone());
        let need = |id: &&str| json!({ "id": id, "componentId": entry, "label": id, "targets": [{ "file": file, "pointer": "/token" }] });
        definition["secrets"] = ids.iter().map(need).collect();
        definition
    }

    /// Any change of a package: the host reads its ledger again after it.
    fn change_something(host: &DesktopHost, name: &str) {
        host.install_package(&install(&definition(name), false, false)).unwrap();
    }

    fn switch(host: &DesktopHost, window: WindowId, enabled: bool) {
        let item = feature_customization::ItemRef { id: pid("acme:notes"), scope: InstallScope::Global };
        host.customization_action(window, feature_customization::FeatureAction::ToggleEnabled { item, enabled })
            .unwrap();
        host.flush_background();
        assert_eq!(host.job_error(window), None);
    }

    fn put(path: &Path, value: &str) -> String {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, value).unwrap();
        path.to_str().unwrap().to_owned()
    }

    /// Walks every regular file below `dir` and asserts none contains `secret` in plaintext.
    fn assert_no_plaintext_below(dir: &Path, secret: &str) {
        let mut stack = vec![dir.to_path_buf()];
        let mut checked = 0usize;
        while let Some(at) = stack.pop() {
            for entry in fs::read_dir(&at).into_iter().flatten().flatten() {
                let path = entry.path();
                if let Ok(meta) = fs::symlink_metadata(&path) {
                    if meta.is_dir() {
                        stack.push(path);
                    } else if meta.is_file() {
                        checked += 1;
                        let bytes = fs::read(&path).unwrap();
                        assert!(
                            !bytes.windows(secret.len()).any(|w| w == secret.as_bytes()),
                            "plaintext secret {secret:?} leaked into {}",
                            path.display()
                        );
                    }
                }
            }
        }
        assert!(checked > 0, "expected stored files under {}", dir.display());
    }

    /// Saves `value` for the first secret (`option_input(0)`) of `acme:notes` through the real
    /// Customization page and returns the stored credential file path from the published snapshot.
    fn save_notes_token(host: &DesktopHost, bench: &Bench, value: &str) -> String {
        use feature_customization::{FeatureAction as Press, option_input};
        let (window, _rt) = open_drawn(host, Surface::Customization);
        let item = feature_customization::ItemRef { id: pid("acme:notes"), scope: InstallScope::Global };
        host.flush_background();
        host.customization_action(window, Press::OpenOptions(item.clone())).unwrap();
        let typed = codepuppy_ui::host::Ime::Commit(value.to_owned());
        assert!(host.handle_ime(window, &typed, Some(option_input(0))));
        host.customization_action(window, Press::SaveOptions(item)).unwrap();
        host.flush_background();
        assert_eq!(host.job_error(window), None);
        let snapshot = published(&bench.root.compose());
        let package =
            snapshot["packages"].as_array().unwrap().iter().find(|row| row["packageId"] == "acme:notes").unwrap();
        package["secretRefs"]["token"]
            .as_str()
            .and_then(|reference| reference.strip_prefix("{file:"))
            .and_then(|path| path.strip_suffix('}'))
            .unwrap()
            .to_owned()
    }

    /// A host with somebody signed in, and `acme:notes`, which needs the secrets `ids`. Its own engine is gone
    /// for want of work.
    fn signed_in(bench: &Bench, outside: &Outside, ids: &[&str]) -> (DesktopHost, WindowId) {
        let host = bench.host(outside);
        let (window, _rt) = open_drawn(&host, Surface::Settings);
        poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
        sign_in(&host, outside, window, "user-7");
        install_with_skills(&host, &bench.root.compose().layout, &install(&with_secrets(ids), false, false));
        production::engine_idles_out(&host, outside);
        (host, window)
    }

    /// EP-06 + I-44: the account keeps the platform's credential, the extensions host seals and keeps
    /// those of the packages under a separate key/purpose, and only the composition puts them in one table.
    #[test]
    fn the_credentials_of_packages_and_account_reach_the_engine_in_one_table_and_follow_every_change() {
        let (bench, outside) = (Bench::new("w2-credentials"), Outside::new(CountingEngine::managed()));
        let (host, window) = signed_in(&bench, &outside, &["token"]);
        let own = save_notes_token(&host, &bench, "FAKE-one");
        assert_no_plaintext_below(&bench.root.path, "FAKE-one");
        let engine = bench.run(&host);
        let started = bench.heard("start").pop().unwrap()["credentials"].as_object().unwrap().clone();
        let folder = bench.credentials_of("acme:notes").file_name().unwrap().to_str().unwrap().to_owned();
        assert_eq!(started.len(), 2);
        assert_eq!(started[&own], json!({ "value": "FAKE-one", "use": { "kind": "package", "key": folder } }));
        let (account, platform) = started.iter().find(|(path, _)| **path != own).unwrap();
        assert_eq!(platform["use"], json!({ "kind": "inline" }));

        // Replaced through the real page: the engine is given the new one alone, the old file is gone,
        // and no plaintext secret exists anywhere below the data root.
        let next = save_notes_token(&host, &bench, "FAKE-two");
        assert_ne!(next, own);
        assert!(!Path::new(&own).exists(), "the replaced credential file is removed");
        assert_no_plaintext_below(&bench.root.path, "FAKE-one");
        assert_no_plaintext_below(&bench.root.path, "FAKE-two");
        let told = bench.hears("credentials", |told| told["credentials"].get(&next).is_some());
        assert_eq!(told["credentials"].as_object().unwrap().len(), 2);
        assert_eq!(told["credentials"][&next]["value"], "FAKE-two");
        assert_eq!(told["credentials"][account], *platform, "the account's stays as it was");
        bench.hears("codepuppy.reload.request", |reload| reload["generation"] == told["revision"]);

        // Switched off and on again: its credential goes and comes with it.
        switch(&host, window, false);
        let told = bench.hears("credentials", |now| now["revision"].as_u64() > told["revision"].as_u64());
        assert_eq!(told["credentials"], json!({ account: platform }));
        switch(&host, window, true);
        let told = bench.hears("credentials", |now| now["revision"].as_u64() > told["revision"].as_u64());
        assert_eq!(told["credentials"][&next]["value"], "FAKE-two");

        let output = bench.activator.process(EnginePurpose::Interactive).unwrap().output().join("\n");
        let published = published(&bench.root.compose()).to_string();
        assert!(published.contains(&next) && !published.contains("FAKE-"), "the snapshot names it and no more");
        assert!(!output.contains("FAKE-"), "a credential in the log");
        bench.stop(&engine);
    }

    /// The options of a package, as its page shows them: set by the user, by the package, or not at all. What
    /// the user types is saved sealed for the engine to read, and what is sensitive is never shown or published.
    #[test]
    fn the_page_shows_what_the_options_of_a_package_are_set_to_and_never_a_sensitive_one() {
        use codepuppy_ui::components::TextField;
        use feature_customization::{FeatureAction as Press, option_input};
        let (bench, outside) = (Bench::new("w2-options"), Outside::new(CountingEngine::managed()));
        let host = bench.host(&outside);
        let (window, _rt) = open_drawn(&host, Surface::Customization);
        poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
        // `PluginOption` in `packages/codepuppy-kernel/src/plugin-package.ts`.
        let option = |of: &str, title: &str, required: bool, sensitive: bool| json!({ "type": of, "title": title, "description": title, "required": required, "sensitive": sensitive });
        let mut notes = with_secrets(&["token"]);
        let mut rows = option("number", "Rows", false, false);
        rows["default"] = json!(20);
        let mut key = option("string", "Key", true, true);
        key["default"] = json!({ "secret": "token" });
        notes["options"] = json!({ "address": option("string", "Address", true, false), "key": key, "rows": rows });
        install_with_skills(&host, &bench.root.compose().layout, &install(&notes, false, false));
        let item = feature_customization::ItemRef { id: pid("acme:notes"), scope: InstallScope::Global };
        // Each option by its name and what its field holds. Their dialog closes once all of it is saved.
        let shown = || {
            host.flush_background();
            host.customization_action(window, Press::OpenOptions(item.clone())).unwrap();
            let page = host.page(window).unwrap();
            let row = |index: usize| {
                let field = page.component::<TextField>(option_input(index)).unwrap();
                let mark = if field.is_required { " *" } else { "" };
                format!("{}{mark}: {}", words_of(&field.label), field.value)
            };
            (0..3).map(row).collect::<Vec<_>>()
        };
        assert_eq!(shown(), ["Address *: ", "Key *: ", "Rows: 20"]);

        let types = |index: usize, text: &str| {
            let typed = codepuppy_ui::host::Ime::Commit(text.to_owned());
            assert!(host.handle_ime(window, &typed, Some(option_input(index))));
        };
        types(1, "FAKE-one");
        types(2, "0");
        assert_eq!(shown(), ["Address *: ", "Key *: ••••••••", "Rows: 200"]);
        host.customization_action(window, Press::SaveOptions(item.clone())).unwrap();
        assert_eq!(shown(), ["Address *: ", "Key *: ••••••", "Rows: 200"]);
        let published = published(&bench.root.compose());
        let package = published["packages"].as_array().unwrap().iter().find(|row| row["packageId"] == "acme:notes");
        let package = package.unwrap();
        let kept = json!({ "key": { "secret": "token" }, "rows": 200 });
        assert_eq!(package["options"], kept, "the engine reads the same");
        let sealed = package["secretRefs"]["token"].as_str().and_then(|reference| reference.strip_prefix("{file:"));
        let sealed = PathBuf::from(sealed.and_then(|path| path.strip_suffix('}')).unwrap());
        assert!(sealed.starts_with(bench.credentials_of("acme:notes")), "{}", sealed.display());
        assert!(sealed.is_file());
        assert_no_plaintext_below(&bench.root.path, "FAKE-one");
        let held = host.sidecar_answers().package_credentials().unwrap();
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].value.expose_secret(), "FAKE-one");
        assert!(!published.to_string().contains("FAKE-"), "the snapshot names it and no more");
    }

    /// EP-12 for connectors: whatever runs in an engine runs in its fence, and a program that is running
    /// keeps the one it was started in.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_connector_is_held_by_the_fence_and_only_one_started_after_a_folder_was_opened_writes_there() {
        use std::io::{BufRead, BufReader, Write};
        use std::process::{Child, ChildStdin, ChildStdout, Stdio};

        use codepuppy_contracts::entities::{AccountEpoch, ApprovalScope, CanonicalDirectory};
        use codepuppy_permissions::directory_fence::folder_rule;
        use codepuppy_permissions::partitions::partitions_of;
        use codepuppy_permissions::rules::SavedAt;

        const CONNECTOR: &str = r#"
            import { readFileSync, writeFileSync } from "node:fs"
            import { connect } from "node:net"
            import { createInterface } from "node:readline"
            const calls = {
              write: (path) => writeFileSync(path, "written by the connector"),
              read: (path) => readFileSync(path, "utf8"),
              reach: (address) => new Promise((done, failed) => connect(443, address).once("connect", done).once("error", failed)),
            }
            for await (const line of createInterface({ input: process.stdin })) {
              const [call, on] = JSON.parse(line)
              const answer = await Promise.resolve().then(() => calls[call](on)).then((read) => read ?? "done", (error) => error.code)
              console.log(answer)
            }
        "#;
        struct Connector(Child, ChildStdin, BufReader<ChildStdout>);
        impl Connector {
            fn call(&mut self, call: &str, on: &str) -> String {
                writeln!(self.1, "{}", json!([call, on])).unwrap();
                let mut answer = String::new();
                self.2.read_line(&mut answer).unwrap();
                answer.trim_end().to_owned()
            }
        }
        impl Drop for Connector {
            fn drop(&mut self) {
                self.0.kill().ok();
                self.0.wait().ok();
            }
        }

        let (bench, outside) = (Bench::new("w2-fence"), Outside::new(CountingEngine::managed()));
        let _host = bench.host(&outside);
        let program = bench.app.join("connector.mjs");
        fs::write(&program, CONNECTOR).unwrap();
        let start = |generation| {
            let start = EngineStart {
                purpose: EnginePurpose::Interactive,
                account_epoch: AccountEpoch::new(1),
                generation: EngineGeneration::new(generation),
                cancel: CancelFlag::default(),
            };
            let profile = bench.activator.spec(&start).unwrap().seatbelt_profile.unwrap();
            let mut fenced = Command::new("/usr/bin/sandbox-exec");
            fenced.args(["-p", &profile]).arg(on_path("node")).arg(&program);
            let mut child = fenced.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
            let (told, says) = (child.stdin.take().unwrap(), BufReader::new(child.stdout.take().unwrap()));
            Connector(child, told, says)
        };
        let mut probe = Command::new("/usr/bin/sandbox-exec");
        let entered = probe
            .args(["-p", "(version 1)(allow default)", "/usr/bin/true"])
            .status()
            .is_ok_and(|status| status.success());
        assert!(entered, "this case did not run: sandbox-exec cannot be used here (inside another sandbox?)");
        // Every engine writes in the temporary folder: a project of the user's lies elsewhere.
        let project = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("w2-fence-{}", std::process::id()));
        fs::create_dir_all(&project).unwrap();
        let project = fs::canonicalize(project).unwrap();
        let note = project.join("note.md").to_str().unwrap().to_owned();
        let secret = put(&bench.credentials_of("acme:notes").join("tx-1/TOKEN"), "FAKE-one");
        let layout = bench.root.compose().layout;
        let settings = layout.path(LayoutKey::Settings).to_str().unwrap().to_owned();
        let held = |connector: &mut Connector| {
            assert_eq!(connector.call("read", &secret), "EPERM", "a credential");
            assert_eq!(connector.call("write", &secret), "EPERM");
            assert_eq!(connector.call("write", &settings), "EPERM", "what the app itself goes by");
            // An address of no network (RFC 5737): outside the fence nobody answers there either.
            assert_eq!(connector.call("reach", "192.0.2.1"), "EPERM", "the network, but for the app's own way out");
        };

        let mut first = start(1);
        held(&mut first);
        assert_eq!((first.call("write", &note), Path::new(&note).exists()), (String::from("EPERM"), false));

        let stores = bench.root.compose().policy;
        let opened = CanonicalDirectory::new(project.to_str().unwrap()).unwrap();
        let rule = folder_rule(&opened, SavedAt::parse("2026-12-24").unwrap());
        stores.save_rules(&partitions_of(&ApprovalScope::User, None, None), &[rule]).unwrap();
        assert_eq!(first.call("write", &note), "EPERM", "the one that runs stays in the fence it has");
        let mut again = start(2);
        assert_eq!(
            (again.call("write", &note), first.call("read", &note)),
            (String::from("done"), String::from("written by the connector"))
        );
        held(&mut again);
        fs::remove_dir_all(&project).ok();
    }

    /// `acme:<name>` with one connector, a program of its own.
    fn with_connector(name: &str) -> Value {
        let mut definition = bare(name);
        definition["entries"] = json!([{
            "kind": "mcp", "id": format!("mcp:{name}"), "sourcePath": "server.mjs", "sourceName": name,
            "transport": "stdio", "command": [[{ "binding": "bundledNode" }], [{ "binding": "pluginRoot" }, "/server.mjs"]],
            "environment": {},
        }]);
        definition["tree"] = json!([file_node("server.mjs", b"process.stdin.resume()")]);
        reseal(&mut definition);
        definition
    }

    /// `acme:<name>` with the one language service of the real pyright plugin
    /// (`packages/codepuppy-kernel/test/plugin-package-lsp-description.v1.json`).
    fn with_language_service(name: &str) -> PackageInstall {
        language_service_of(name, "pyright-langserver")
    }

    /// The same with `program` as what it is started with.
    pub(super) fn language_service_of(name: &str, program: &str) -> PackageInstall {
        let captured = include_str!("../../../packages/codepuppy-kernel/test/plugin-package-lsp-description.v1.json");
        let mut captured: Value = serde_json::from_str(captured).unwrap();
        let mut entry = captured["entries"][0].take();
        entry["server"]["command"] = json!([program]);
        let mut definition = bare(name);
        definition["tree"] = captured["tree"].take();
        reseal(&mut definition);
        let mut package = install(&definition, false, false);
        let named = |key: &str| entry[key].as_str().unwrap().to_owned();
        package.components = vec![ComponentRecord {
            kind: LedgerComponentKind::Lsp,
            name: named("sourceName"),
            entry_id: named("id"),
            component_digest: Sha256Digest::hash_bytes(entry.to_string().as_bytes()),
            enabled: true,
            policy_resources_json: None,
            runtime: None,
        }];
        definition["entries"] = json!([entry]);
        package.manifest_json = definition.to_string();
        package.manifest_digest = Sha256Digest::hash_bytes(canonical(&definition).as_bytes());
        package
    }

    /// `plugin-language-services`: a language service starts with the first file it is for that the user
    /// opens, and with nothing else. What the engine says of it stands in the list for as long as it is on.
    #[test]
    fn the_engine_hears_of_an_opened_file_only_when_a_language_service_that_is_on_is_for_it() {
        let (bench, outside) = (Bench::new("w2-language"), Outside::new(CountingEngine::managed()));
        let folder = fs::canonicalize(&outside.folder.path).unwrap();
        for (name, text) in [("one.py", "x: int = \"one\"\n"), ("two words.py", "y = 2\n"), ("notes.md", "# Notes\n")] {
            fs::write(folder.join(name), text).unwrap();
        }
        let host = bench.host(&outside);
        let (window, _rt) = open_drawn(&host, Surface::Workspace);
        poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
        sign_in(&host, &outside, window, "user-7");
        poll_until(&host, "the window's folder", |host| host.chat(window).is_some());
        // Trying a connector starts the engine, whatever comes of it.
        host.install_package(&install(&with_connector("notes"), false, false)).unwrap();
        let tried = feature_customization::ItemRef { id: pid("acme:notes"), scope: InstallScope::Global };
        host.customization_action(
            window,
            feature_customization::FeatureAction::TestConnection { item: tried, part: None },
        )
        .unwrap();
        poll_until(&host, "the engine", |host| !bench.heard("start").is_empty() && host.pending_background_jobs() == 0);

        let look = || {
            outside.clock.advance_millis(1_000);
            host.poll_background();
            host.flush_background();
        };
        let open = |path: &str| {
            host.workspace_action(window, WorkspaceAction::OpenFile { path: path.to_owned() }).unwrap();
            host.flush_background();
            let shown = host.preview_pane(window).unwrap().status;
            assert!(matches!(shown, PreviewStatus::Ready(_)), "{path}: {shown:?}");
            look();
        };
        const OPENED: &str = "codepuppy.package.lsp.open";
        let told = |file: &str| json!({ "type": OPENED, "projectRoot": folder, "fileUri": format!("file://{}/{file}", folder.display()) });

        open("one.py");
        host.install_package(&with_language_service("pyright")).unwrap();
        look();
        open("notes.md");
        open("one.py");
        bench.hears(OPENED, |_| true);
        assert_eq!(bench.heard(OPENED), [told("one.py")], "nothing was told before it was on, or of another kind");
        look();
        open("two words.py");
        bench.hears(OPENED, |now| *now == told("two%20words.py"));

        // The file changed, so the service reads it again; with the package off nobody asks for it.
        let pyright = with_language_service("pyright");
        let says = |state: &str, detail: &str| {
            json!({
                "type": "codepuppy.package.lsp.status", "packageId": "acme:pyright", "sourceName": "pyright",
                "entryId": pyright.components[0].entry_id, "treeDigest": pyright.manifest_digest.to_prefixed(),
                "state": state, "detail": detail,
            })
        };
        let said = json!([says("start-error", "exit 1"), says("dependency-missing", "pyright-langserver")]);
        fs::write(bench.app.join("says"), said.to_string()).unwrap();
        let (list, _list_rt) = open_drawn(&host, Surface::Customization);
        let packages = feature_customization::CustomizationChannel::Packages;
        host.customization_action(list, feature_customization::FeatureAction::SelectChannel(packages)).unwrap();
        let row = |host: &DesktopHost| row_says(host, list, &pid("acme:pyright"));
        let about = row(&host);
        assert!(about.as_ref().is_some_and(|about| about.starts_with("Reviews code changes")), "{about:?}");
        fs::write(folder.join("two words.py"), "y = 3\n").unwrap();
        open("two words.py");
        bench.hears(OPENED, |_| bench.heard(OPENED).len() == 3);
        let missing = "pyright · Program pyright-langserver is not installed on this computer";
        poll_until(&host, "what it said last", |host| row(host).as_deref() == Some(missing));
        let item = feature_customization::ItemRef { id: pid("acme:pyright"), scope: InstallScope::Global };
        host.customization_action(window, feature_customization::FeatureAction::ToggleEnabled { item, enabled: false })
            .unwrap();
        host.flush_background();
        assert_eq!(row(&host), about, "it is off");
        open("one.py");
        host.shutdown(SOON);
        assert_eq!(bench.heard(OPENED).len(), 3);
    }

    /// EP-07, on the table this app makes: the samples of `packages/util/src/codepuppy-credentials.test.ts`.
    /// Each forbidden spelling, link, foreign folder, case variant and unsealed copy is tested IN TURN
    /// as the reference of `token` itself with sealed bytes that WOULD open if read, so disabling either
    /// the spelling check or the link/case check turns this test red.
    #[test]
    fn a_credential_is_followed_by_its_one_exact_name_and_given_to_nobody_but_its_owner() {
        let (bench, outside) = (Bench::new("w2-aliases"), Outside::new(CountingEngine::managed()));
        let (host, _) = signed_in(&bench, &outside, &["token"]);
        let folder = bench.credentials_of("acme:notes");
        let own = save_notes_token(&host, &bench, "FAKE-own");
        assert_no_plaintext_below(&bench.root.path, "FAKE-own");
        let own_path = PathBuf::from(&own);
        let sealed_bytes = fs::read(&own_path).unwrap();
        let tx_dir = own_path.parent().unwrap().to_path_buf();
        let rel_inside = own_path.strip_prefix(&folder).unwrap().to_str().unwrap().to_owned();
        let write_bytes = |path: &Path, bytes: &[u8]| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
            path.to_str().unwrap().to_owned()
        };
        // Copies of the validly sealed `token` bytes placed outside the package's own folder.
        let other = write_bytes(&bench.credentials_of("acme:other").join("tx-1/TOKEN"), &sealed_bytes);
        let elsewhere = write_bytes(&bench.app.join("elsewhere"), &sealed_bytes);
        let unsealed = put(&tx_dir.join("unsealed"), "FAKE-unsealed");
        let (link, folder_link) = (tx_dir.join("LINK"), folder.join("linked"));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&own, &link).unwrap();
            std::os::unix::fs::symlink(&tx_dir, &folder_link).unwrap();
        }
        let name = folder.file_name().unwrap().to_str().unwrap();
        let below = own.trim_start_matches('/').to_owned();
        let forbidden = [
            ("relative", below.clone()),
            ("dotted-up", format!("{}/../{name}/{rel_inside}", folder.display())),
            ("dotted-same", own.replace("/token", "/./token")),
            ("outside", elsewhere),
            ("link", link.to_str().unwrap().to_owned()),
            ("folder-link", folder_link.join("token").to_str().unwrap().to_owned()),
            ("tilde", format!("~/{below}")),
            ("variable", format!("$HOME/{below}")),
            ("case", own.replace("/token", "/TOKEN")),
            ("other", other),
            ("unsealed", unsealed),
        ];
        for (index, (label, candidate)) in forbidden.iter().enumerate() {
            // Keep `own` referenced under an undeclared secret id so `collect_garbage` does not
            // delete `tx_dir` while testing each forbidden spelling of `token`.
            bench.record("acme:notes", &[("token", candidate.as_str()), ("_keep", own.as_str())]);
            change_something(&host, &format!("probe-{index}"));
            assert!(own_path.is_file(), "own sealed file must remain on disk while probing {label}");
            let held = host.sidecar_answers().package_credentials().unwrap();
            assert!(held.is_empty(), "forbidden spelling {label:?} ({candidate}) must not open `token`, got {held:?}");
        }

        // Restore the one exact canonical reference: it opens cleanly and reaches the engine alone.
        bench.record("acme:notes", &[("token", own.as_str())]);
        change_something(&host, "canonical");
        let engine = bench.run(&host);
        let table = bench.table();
        let given = table.as_object().unwrap();
        let (account, platform) = given.iter().find(|(_, entry)| entry["use"]["kind"] == "inline").unwrap();
        assert_eq!(given.len(), 2, "only its own sealed file under its exact name leads to it");
        assert_eq!(given[&own]["value"], "FAKE-own");

        // The engine puts each of the two only where it belongs, and names what it left out.
        const SCRIPT: &str = r#"
            import { publishCodePuppyCredentials, resolveCodePuppyCredentialRefs, resolveConnectorLeaf } from "./src/codepuppy-credentials.ts"
            const table = JSON.parse(process.env.TABLE)
            const { ACCOUNT, OWN } = process.env
            const leaf = {
              command: ["run", `{file:${OWN}}`], cwd: `{file:${ACCOUNT}}`,
              environment: { OWN: `{file:${OWN}}`, PLATFORM: `{file:${ACCOUNT}}` },
              headers: { Authorization: `Bearer {file:${ACCOUNT}}` },
            }
            const read = [], logged = []
            const isStoreTarget = () => true
            const readFile = (path) => (read.push(path), "")
            const connector = resolveConnectorLeaf({ server: "notes", leaf, table, isStoreTarget, readFile, log: (line) => logged.push(line) })
            publishCodePuppyCredentials(table)
            const settings = { apiKey: `{file:${ACCOUNT}}`, baseURL: `https://x.example/{file:${ACCOUNT}}` }
            const config = { instructions: [`{file:${ACCOUNT}}`], providers: { codepuppy: { settings } }, mcp: { servers: { notes: leaf } } }
            const loaded = JSON.parse(resolveCodePuppyCredentialRefs(JSON.stringify(config), "explicit"))
            const own = JSON.parse(resolveCodePuppyCredentialRefs(JSON.stringify(config), "inline"))
            console.log(JSON.stringify({ connector, read, logged, loaded, own }))
        "#;
        let environment = [("TABLE", table.to_string()), ("ACCOUNT", account.clone()), ("OWN", own.clone())];
        let environment = environment.each_ref().map(|(name, value)| (*name, value.as_str()));
        let done: Value = serde_json::from_str(&bun(SCRIPT, &environment)).unwrap();
        let empty = json!({
            "command": ["run", ""], "cwd": "", "environment": { "OWN": "", "PLATFORM": "" },
            "headers": { "Authorization": "Bearer " },
        });
        assert_eq!((&done["connector"], &done["read"]), (&empty, &json!([])), "nothing is read in its place");
        assert_eq!(done["logged"].as_array().unwrap().len(), 5);
        let secret = platform["value"].as_str().unwrap();
        let shows = |part: &Value| [secret, "FAKE-"].iter().any(|value| part.to_string().contains(value));
        assert!(!shows(&done["logged"]) && !shows(&done["loaded"]), "a configuration of the user's gets neither");
        assert_eq!(done["own"]["providers"]["codepuppy"]["settings"]["apiKey"], secret);
        for left in [
            "/instructions",
            "/providers/codepuppy/settings/baseURL",
            "/mcp/servers/notes/command",
            "/mcp/servers/notes/environment",
        ] {
            assert!(!shows(done["own"].pointer(left).unwrap()), "{left}");
        }
        bench.stop(&engine);
    }
}

/// `plugin-local-mcp` from the page to the model, over the engine of this repository
/// (`tests/support/candidate.rs`): the user imports the configuration of another tool that starts a
/// program which speaks MCP over its standard streams.
#[cfg(target_os = "macos")]
mod with_the_engine_of_this_repository {
    use std::path::Path;
    use std::process::Command;
    use std::time::Duration;

    use codepuppy_contracts::entities::{CanonicalDirectory, EnginePurpose};
    use codepuppy_contracts::layout::LayoutKey;
    use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
    use codepuppy_engine::{ConnectorState, ManagedNodeRuntime};
    use codepuppy_ui::Message;
    use codepuppy_ui::components::{DirectoryRow, open_key};
    use codepuppy_ui::host::{Env, Runtime};
    use codepuppy_workspace::{ClearLevel, ClearPhase};
    use feature_conversation::COMPOSER;
    use feature_customization::{FOREIGN_IMPORT_KEY, OPTIONS_SAVE, Written, option_input, written_key};
    use serde_json::json;

    use super::on_a_managed_engine::language_service_of;
    use crate::candidate::{ENGINE_PATIENCE, Machine, connector_package, runtime_of, skill_package};
    use crate::entrypoints::*;
    use crate::pid;
    use crate::production::account_of;
    use crate::support::*;

    /// Says that it runs, and answers with what it was started with. It says that it was told to end, and
    /// takes its time to, as a program does on a busy computer.
    const PROGRAM: &str = r#"
        import { appendFileSync } from "node:fs"
        import { createInterface } from "node:readline"
        const [started, project, ending] = process.argv.slice(2)
        appendFileSync(started, `${process.pid}\n`)
        const note = `the note says ${process.env.NOTE} with ${process.env.API_KEY.length} letters of a key for ${project}`
        const read = { name: "read", description: "Reads the note.", inputSchema: { type: "object", properties: {} } }
        const answers = {
          initialize: (asked) => ({ protocolVersion: asked.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: "notes", version: "1.0.0" } }),
          "tools/list": () => ({ tools: [read] }),
          "tools/call": () => ({ content: [{ type: "text", text: note }] }),
        }
        for await (const line of createInterface({ input: process.stdin })) {
          const { id, method, params } = JSON.parse(line)
          if (id === undefined) continue
          const answer = answers[method]?.(params)
          const said = answer ? { result: answer } : { error: { code: -32601, message: "Method not found" } }
          console.log(JSON.stringify({ jsonrpc: "2.0", id, ...said }))
        }
        appendFileSync(ending, `${process.pid}\n`)
        await new Promise((ended) => setTimeout(ended, 1000))
    "#;

    fn wait(rt: &mut Runtime<WindowShell>, what: &str, done: impl Fn(&Runtime<WindowShell>) -> bool) {
        until_within(rt, Duration::from_secs(8), what, done);
    }

    /// Waits until the model that was chosen can be asked: the engine of the account that has just signed in starts, and
    /// says what it has.
    fn model_is_ready(rt: &mut Runtime<WindowShell>) {
        until_within(rt, ENGINE_PATIENCE, "the model", |rt| host_of(rt).window_models(id_of(rt)).send_block.is_none());
    }

    /// Sends `text`, and waits until the turn ended with `answer`. An engine may have to start for it first.
    fn asks(rt: &mut Runtime<WindowShell>, text: &str, answer: &str) {
        go(rt, Surface::Conversation);
        fill(rt, COMPOSER, text);
        press_only(rt, "conversation/send");
        let is_answered = |rt: &Runtime<WindowShell>| shows(rt, answer) && node(rt, "conversation/stop").is_none();
        until_within(rt, ENGINE_PATIENCE, answer, is_answered);
    }

    #[test]
    fn a_program_of_another_tool_is_imported_used_by_the_model_and_ended_when_it_is_switched_off() {
        let machine = Machine::new("local-mcp");
        let folder = machine.world.directory();
        let tool = Path::new(folder.as_str()).join("other-tool");
        let (program, started, ending) = (tool.join("server.mjs"), tool.join("started"), tool.join("ending"));
        let ManagedNodeRuntime::Node(node_program) = &machine.install.runtime else { panic!("it runs on Node") };
        write(&program, PROGRAM.as_bytes());
        let config = json!({ "mcpServers": { "notes": {
            "command": node_program,
            "args": [program, started, "${CLAUDE_PROJECT_DIR}", ending],
            "env": { "NOTE": "friday", "API_KEY": "FAKE-in-the-file" },
        } } });
        write(&tool.join("mcp.json"), config.to_string().as_bytes());
        // How often it was started, and how many of those still run.
        let programs = || {
            let pids = std::fs::read_to_string(&started).unwrap_or_default();
            let runs = |pid: &&str| Command::new("/bin/kill").args(["-0", pid]).output().unwrap().status.success();
            (pids.lines().count(), pids.lines().filter(runs).count())
        };

        let (host, activator) = machine.start();
        let mut rt = opened(host.open_window(Surface::Settings).headless(VIEWPORT, Env::new(false, 2.0)));
        go(&mut rt, Surface::Account);
        sign_in(&machine.world, &mut rt, "account/sign-in", "acct_local");
        go(&mut rt, Surface::Models);
        press(&mut rt, "models/picker");
        let platform = ("models/picker-option-platform", "DeepSeek V4 Flash");
        wait(&mut rt, "the platform's models", |rt| offers(rt, platform.0, platform.1).is_some());
        choose(&mut rt, platform.0, platform.1);
        model_is_ready(&mut rt);
        go(&mut rt, Surface::Workspace);
        fill(&mut rt, "workspace/folder-input", folder.as_str());
        press(&mut rt, "workspace/open-folder");
        wait(&mut rt, "the folder", |rt| host_of(rt).chat(id_of(rt)).is_some());
        machine.gateway.says_next("hello");
        asks(&mut rt, "hi", "hello");

        // The user names the file, agrees to what it becomes, and enters the key it does not take over.
        go(&mut rt, Surface::Customization);
        press(&mut rt, "app/customize-connectors");
        import_from(&mut rt, "other-tool/mcp.json");
        wait(&mut rt, "the question", |rt| element(rt, "customization/consent:allow").is_some());
        press(&mut rt, "customization/consent:allow");
        wait(&mut rt, "the import", |rt| !cards(rt, INSTALLED).is_empty());
        let card = cards(&rt, INSTALLED).swap_remove(0).0;
        press(&mut rt, &open_key(&card));
        assert_eq!(programs(), (0, 0), "it needs its key first");
        press(&mut rt, "customization/detail:fill");
        fill(&mut rt, option_input(0), "FAKE-key");
        press(&mut rt, OPTIONS_SAVE);
        let engine = activator.process(EnginePurpose::Interactive).unwrap().connection().unwrap().clone();
        let state = || engine.connector("notes", Some(&folder)).unwrap().map(|connector| connector.state);
        wait(&mut rt, "the connection", |_| state() == Some(ConnectorState::Connected));
        // The engine ran it to learn its tools. It need not run again before somebody uses it
        // (`packages/core/src/mcp/codepuppy-first-use.ts`).
        assert!(programs().0 > 0);

        // The engine ends it again once it knows them. The model finds its tool and uses it even while that
        // is under way: the connection was there all along.
        wait(&mut rt, "the end of the first program", |_| ending.exists());
        assert_eq!(state(), Some(ConnectorState::Connected));
        let read = json!({ "code": "return await tools.notes.read({})" });
        let heard = || machine.gateway.turns().last().unwrap().texts("tool").pop().unwrap();
        machine.gateway.calls_next("call_read", "execute", &read);
        machine.gateway.says_next("it is friday");
        asks(&mut rt, "what does the note say?", "it is friday");
        let note = format!("the note says friday with 8 letters of a key for {}", folder.as_str());
        assert!(heard().contains(&note), "{}", heard());
        wait(&mut rt, "the one program that is used", |_| programs().1 == 1);

        // A folder that is opened later gets it as well: the engine says that it opened one.
        let other = Path::new(folder.as_str()).join("other-project");
        std::fs::create_dir(&other).unwrap();
        let other = CanonicalDirectory::new(other.to_str().unwrap()).unwrap();
        go(&mut rt, Surface::Workspace);
        crate::rail::of_folder(&mut rt, codepuppy_ui::Message::WorkspaceSwitchFolder);
        fill(&mut rt, "workspace/folder-input", other.as_str());
        press(&mut rt, "workspace/open-folder");
        wait(&mut rt, "the other folder", |rt| host_of(rt).chat(id_of(rt)).is_some_and(|chat| chat.directory == other));
        machine.gateway.says_next("hello there");
        asks(&mut rt, "hi", "hello there");
        wait(&mut rt, "the connection there", |_| {
            engine.connector("notes", Some(&other)).unwrap().is_some_and(|now| now.state == ConnectorState::Connected)
        });
        machine.gateway.calls_next("call_there", "execute", &read);
        machine.gateway.says_next("friday there too");
        asks(&mut rt, "and here?", "friday there too");
        let note = format!("the note says friday with 8 letters of a key for {}", other.as_str());
        assert!(heard().contains(&note), "{}", heard());

        // A step is on its way that knows the tool.
        let held = machine.gateway.holds_next();
        go(&mut rt, Surface::Conversation);
        fill(&mut rt, COMPOSER, "once more");
        press_only(&mut rt, "conversation/send");
        held.say("let me look");
        wait(&mut rt, "the first piece", |rt| shows(rt, "let me look"));

        // Switched off, its processes end and the tool is gone. The engine closes its folders for that. One it has opened
        // again since knows the name of the installed package, switched off (`is_free` of `composition/connectors.rs`).
        go(&mut rt, Surface::Customization);
        choose_in(&mut rt, DETAIL_MENU, Message::CustomizationTurnOn);
        wait(&mut rt, "the end of the programs", |_| {
            let is_off = |folder| {
                let listed = engine.connector("notes", Some(folder)).unwrap();
                listed.is_none_or(|notes| notes.state == ConnectorState::Disabled)
            };
            programs().1 == 0 && is_off(&folder) && is_off(&other)
        });
        let before = programs();
        machine.gateway.says_next("it went away");
        held.call("call_late", "execute", &read);
        go(&mut rt, Surface::Conversation);
        wait(&mut rt, "the end of that turn", |rt| {
            shows(rt, "it went away") && node(rt, "conversation/stop").is_none()
        });
        assert!(!heard().contains("friday"), "{}", heard());
        assert_eq!(programs(), before, "the running turn does not start it again");

        machine.gateway.calls_next("call_gone", "execute", &read);
        machine.gateway.says_next("it is gone");
        asks(&mut rt, "and now?", "it is gone");
        assert!(!heard().contains("friday"), "{}", heard());
        assert_eq!(programs(), before, "nothing starts it again");
        machine.world.nothing_left_this_computer();
    }

    /// The page says of a connector what the engine that runs says of it, without a test. A test has it start, and says
    /// what one lacks that cannot.
    #[test]
    fn a_connector_is_ready_by_the_word_of_the_engine_and_a_test_starts_it() {
        let machine = Machine::new("connector-test");
        let folder = machine.world.directory();
        let started = Path::new(folder.as_str()).join("started");
        let starts = || std::fs::read_to_string(&started).unwrap_or_default().lines().count();
        let (host, _activator) = machine.start();
        let mut rt = opened(host.open_window(Surface::Settings).headless(VIEWPORT, Env::new(false, 2.0)));
        go(&mut rt, Surface::Account);
        sign_in(&machine.world, &mut rt, "account/sign-in", "acct_tests");
        go(&mut rt, Surface::Models);
        press(&mut rt, "models/picker");
        let platform = ("models/picker-option-platform", "DeepSeek V4 Flash");
        wait(&mut rt, "the platform's models", |rt| offers(rt, platform.0, platform.1).is_some());
        choose(&mut rt, platform.0, platform.1);
        model_is_ready(&mut rt);
        go(&mut rt, Surface::Workspace);
        fill(&mut rt, "workspace/folder-input", folder.as_str());
        press(&mut rt, "workspace/open-folder");
        wait(&mut rt, "the folder", |rt| host_of(rt).chat(id_of(rt)).is_some());

        // From here on the programs of the engine may write in the folder.
        machine.gateway.says_next("hello");
        asks(&mut rt, "hi", "hello");

        let layout = machine.world.root.compose().layout;
        // With the first change there is a ledger, and with each one goes what no package has: the content of one is
        // put there right before it is installed.
        host.install_package(&skill_package(&layout, "seed")).unwrap();
        for (name, program) in [("notes", runtime_of(&machine.install)), ("gone", Path::new("/nowhere/program"))] {
            host.install_package(&connector_package(&layout, program, name, &started)).unwrap();
        }
        let opens = |rt: &mut Runtime<WindowShell>, id: &str| {
            go(rt, Surface::Customization);
            open_installed(rt, &pid(id));
        };

        let clock = &machine.world.clock;
        let says = |rt: &mut Runtime<WindowShell>, id: &str, word: Message| {
            opens(rt, id);
            wait(rt, word.key(), |rt| {
                clock.advance_millis(100);
                package_status(rt).as_deref() == Some(word.key())
            });
        };
        says(&mut rt, "acme:notes", Message::CustomizationWordReady);
        says(&mut rt, "acme:gone", Message::CustomizationConnectorFailed);

        // The engine ended the one that runs as soon as it knew its tools, and starts it for the test.
        let before = starts();
        opens(&mut rt, "acme:notes");
        choose_in(&mut rt, DETAIL_MENU, Message::CustomizationTestConnection);
        let healthy = Message::CustomizationConnectorHealthy.key();
        wait(&mut rt, "the test", |rt| page_says(rt).as_deref() == Some(healthy));
        assert_eq!(starts(), before + 1);
        assert_eq!(package_status(&rt).as_deref(), Some(Message::CustomizationWordReady.key()));

        opens(&mut rt, "acme:gone");
        choose_in(&mut rt, DETAIL_MENU, Message::CustomizationTestConnection);
        let because = "This test failed: A program it needs to start is missing";
        wait(&mut rt, "the other test", |rt| page_says(rt).as_deref() == Some(because));
        assert_eq!(package_status(&rt).as_deref(), Some(Message::CustomizationConnectorFailed.key()));

        // A language service it starts by itself, with the first file it is for; that it cannot it says at once.
        host.install_package(&language_service_of("speech", "/nowhere/language-server")).unwrap();
        show_packages(&mut rt);
        let missing = "pyright · Program /nowhere/language-server is not installed on this computer";
        wait(&mut rt, "the language service", |rt| {
            clock.advance_millis(100);
            row_says(&host, id_of(rt), &pid("acme:speech")).as_deref() == Some(missing)
        });
        let report = host.shutdown(PATIENCE);
        drop((rt, host));
        assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0), "{report:?}");
        machine.world.nothing_left_this_computer();
    }

    /// The engine that runs works by the user's own configuration file as it is now: saved on the page, once the
    /// answer on its way is there, and changed in another application, once the user is back.
    #[test]
    fn the_connectors_of_the_users_own_file_follow_it_while_the_engine_runs() {
        const TEXT: &str = "settings/capability-text";
        let machine = Machine::new("own-connectors");
        let folder = machine.world.directory();
        let tool = Path::new(folder.as_str()).join("own-tool");
        let program = tool.join("server.mjs");
        write(&program, PROGRAM.as_bytes());
        let ManagedNodeRuntime::Node(node_program) = &machine.install.runtime else { panic!("it runs on Node") };
        let document = |name: &str| {
            let server = json!({
                "type": "local",
                "command": [node_program, program, tool.join("started"), "nobody", tool.join("ending")],
                "environment": { "NOTE": name, "API_KEY": "FAKE-key" },
            });
            json!({ "mcp": { "servers": { name: server } } }).to_string()
        };
        let file = machine.world.root.compose().layout.path(LayoutKey::Config).to_path_buf();
        write(&file, document("docs").as_bytes());

        let (host, activator) = machine.start();
        let mut rt = opened(host.open_window(Surface::Settings).headless(VIEWPORT, Env::new(false, 2.0)));
        go(&mut rt, Surface::Account);
        sign_in(&machine.world, &mut rt, "account/sign-in", "acct_own");
        go(&mut rt, Surface::Models);
        press(&mut rt, "models/picker");
        let platform = ("models/picker-option-platform", "DeepSeek V4 Flash");
        wait(&mut rt, "the platform's models", |rt| offers(rt, platform.0, platform.1).is_some());
        choose(&mut rt, platform.0, platform.1);
        go(&mut rt, Surface::Workspace);
        fill(&mut rt, "workspace/folder-input", folder.as_str());
        press(&mut rt, "workspace/open-folder");
        wait(&mut rt, "the folder", |rt| host_of(rt).chat(id_of(rt)).is_some());
        machine.gateway.says_next("hello");
        asks(&mut rt, "hi", "hello");
        let engines = machine.engine_processes();
        let engine = activator.process(EnginePurpose::Interactive).unwrap().connection().unwrap().clone();
        let state = |name: &str| engine.connector(name, Some(&folder)).unwrap().map(|found| found.state);
        let has = |name: &str| state(name).is_some();
        assert!(!has("search"));
        wait(&mut rt, "the connection", |_| state("docs") == Some(ConnectorState::Connected));
        let ledger = machine.world.root.compose().layout.path(LayoutKey::PackagesDb).to_path_buf();
        assert!(!ledger.exists(), "it needs no extension that was ever installed");

        // Saved while an answer is on its way, it says from when it counts.
        let held = machine.gateway.holds_next();
        go(&mut rt, Surface::Conversation);
        fill(&mut rt, COMPOSER, "tell me more");
        press_only(&mut rt, "conversation/send");
        held.say("there is");
        wait(&mut rt, "the answer begins", |rt| shows(rt, "there is"));
        go(&mut rt, Surface::Settings);
        press(&mut rt, "settings/tab-tools");
        wait(&mut rt, "the document", |rt| element(rt, TEXT).is_some());
        empty(&mut rt, TEXT);
        type_text(&mut rt, &document("search"));
        press(&mut rt, "settings/capability-save");
        assert_eq!(host.job_error(id_of(&rt)), None);
        let waits = |rt: &Runtime<WindowShell>| element(rt, "settings/capability-counts").is_some();
        wait(&mut rt, "the page says so", waits);
        assert_eq!((has("docs"), has("search")), (true, false));
        held.say(" more");
        held.end();
        wait(&mut rt, "it counts", |rt| !waits(rt));
        assert_eq!((has("docs"), has("search")), (false, true));
        wait(&mut rt, "the connection", |_| state("search") == Some(ConnectorState::Connected));
        let uses = |rt: &mut Runtime<WindowShell>, name: &str| {
            let read = json!({ "code": format!("return await tools.{name}.read({{}})") });
            // Words of its own each time, or those of an earlier answer would pass for it.
            let said = format!("{name} says it, {}", machine.gateway.turns().len());
            machine.gateway.calls_next(&format!("call_{name}"), "execute", &read);
            machine.gateway.says_next(&said);
            asks(rt, &format!("ask {name}"), &said);
            machine.gateway.turns().last().unwrap().texts("tool").pop().unwrap()
        };
        let heard = uses(&mut rt, "search");
        assert!(heard.contains("the note says search with 8 letters"), "{heard}");

        // It stands with the packages, says how it is, and is switched there: in its file, and with the engine.
        go(&mut rt, Surface::Customization);
        let own = written_key(&Written::Connector(String::from("search")));
        let is_ready = |rt: &Runtime<WindowShell>| {
            let row = node(rt, &own);
            let line = row.as_ref().and_then(|row| <&DirectoryRow>::try_from(row).ok()?.description.as_ref());
            line == Some(&Message::CustomizationWrittenReady.into())
        };
        wait(&mut rt, "how it is", is_ready);
        choose_in(&mut rt, &format!("{own}:menu"), Message::CustomizationTurnOn);
        wait(&mut rt, "it ends", |_| state("search") != Some(ConnectorState::Connected));
        assert!(!is_ready(&rt) && std::fs::read_to_string(&file).unwrap().contains("\"disabled\": true"));
        choose_in(&mut rt, &format!("{own}:menu"), Message::CustomizationTurnOn);
        wait(&mut rt, "how it is again", |rt| state("search") == Some(ConnectorState::Connected) && is_ready(rt));
        let written = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
        assert_eq!(written(&std::fs::read_to_string(&file).unwrap()), written(&document("search")), "as it was typed");
        let heard = uses(&mut rt, "search");
        assert!(heard.contains("the note says search with 8 letters"), "{heard}");
        assert_eq!(host.job_error(id_of(&rt)), None);

        write(&file, document("docs").as_bytes());
        rt.window_focus(false);
        rt.window_focus(true);
        wait(&mut rt, "the file as it is now", |_| state("docs") == Some(ConnectorState::Connected) && !has("search"));
        let heard = uses(&mut rt, "docs");
        assert!(heard.contains("the note says docs with 8 letters"), "{heard}");
        assert_eq!(machine.engine_processes(), engines, "all by the same engine");

        // Nobody came back to a window since it was changed: what begins now works by it all the same.
        rt.window_focus(false);
        write(&file, document("search").as_bytes());
        let heard = uses(&mut rt, "search");
        assert!(heard.contains("the note says search with 8 letters"), "{heard}");

        // An engine reads the user's own endpoints as it starts: what begins now gets one that has them as they are.
        let endpoints = machine.world.root.compose().layout.path(LayoutKey::CustomProviders).to_path_buf();
        let lab = json!({
            "id": "lab", "name": "Lab", "compat": "openai", "baseURL": "https://lab.example.com/v1", "models": ["one"],
        });
        let engines = machine.engine_processes();
        write(&endpoints, json!({ "v": 1, "providers": [lab] }).to_string().as_bytes());
        uses(&mut rt, "search");
        let replaced = machine.engine_processes();
        assert_eq!(replaced.len(), engines.len(), "{replaced:?}");
        assert!(replaced.iter().all(|engine| !engines.contains(engine)), "{replaced:?} after {engines:?}");
        uses(&mut rt, "search");
        assert_eq!(machine.engine_processes(), replaced, "once is enough");
        let report = host.shutdown(PATIENCE);
        drop((rt, host));
        assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0), "{report:?}");
        machine.world.nothing_left_this_computer();
    }

    /// A clear of the credentials has the engine take back the sign-ins it keeps, also when none runs yet, and
    /// leaves the chats alone.
    #[test]
    fn a_clear_of_the_credentials_reaches_the_sign_ins_the_engine_keeps() {
        let machine = Machine::new("sign-ins");
        let database = machine.world.root.compose().engine_storage.database;
        let sql = |statement: &str| {
            let done = Command::new("/usr/bin/sqlite3")
                .args(["-cmd", ".timeout 5000"])
                .arg(&database)
                .arg(statement)
                .output()
                .unwrap();
            assert!(done.status.success(), "{statement}: {}", String::from_utf8_lossy(&done.stderr));
            String::from_utf8(done.stdout).unwrap().trim_end().to_owned()
        };
        let sign_ins = || sql("select count(*) from credential");
        let start = || {
            let (host, _) = machine.start();
            let rt = opened(host.open_window(Surface::Account).headless(VIEWPORT, Env::new(false, 2.0)));
            (host, rt)
        };
        let ends = |(host, rt): (DesktopHost, Runtime<WindowShell>)| {
            let report = host.shutdown(PATIENCE);
            drop((rt, host));
            assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0), "{report:?}");
            assert_eq!(machine.engine_processes(), Vec::<String>::new());
        };

        let (host, mut rt) = start();
        sign_in(&machine.world, &mut rt, "account/sign-in", "acct_local");
        go(&mut rt, Surface::Models);
        press(&mut rt, "models/picker");
        wait(&mut rt, "the platform's models", |rt| {
            offers(rt, "models/picker-option-platform", "DeepSeek V4 Flash").is_some()
        });
        ends((host, rt));
        assert_eq!(sign_ins(), "0");
        // What a finished sign-in leaves (`packages/core/src/mcp/index.ts`), and a key of another service.
        for (id, service, value) in [
            (
                "cred_notes",
                "mcp_notes",
                json!({ "type": "oauth", "methodID": "mcp", "access": "FAKE", "refresh": "FAKE", "expires": 0 }),
            ),
            ("cred_other", "other", json!({ "type": "key", "key": "FAKE" })),
        ] {
            sql(&format!(
                "insert into credential(id, integration_id, label, value, active, time_created, time_updated) values('{id}', '{service}', 'Notes', '{value}', 1, 1, 1)"
            ));
        }

        let (host, mut rt) = start();
        assert_eq!(sign_ins(), "2");
        ask_to_clear(&mut rt, ClearLevel::Credentials);
        press_only(&mut rt, "app/clear-dialog:confirm");
        until_within(&mut rt, ENGINE_PATIENCE, "the end of the clear", |rt| {
            matches!(host_of(rt).clear_phase(), ClearPhase::Completed { .. } | ClearPhase::Aborted { .. })
        });
        assert_eq!((host.job_error(id_of(&rt)), sign_ins().as_str()), (None, "0"), "{:?}", host.clear_phase());
        ends((host, rt));

        let (host, rt) = start();
        assert_eq!(account_of(&host), None);
        ends((host, rt));
        assert_eq!(sign_ins(), "0", "nor after the next start");
        machine.world.nothing_left_this_computer();
    }

    /// U-37 real-engine outcome: discovers Claude Code and Codex MCP server (with literal key),
    /// agent, and commands from an isolated home, takes them over in one press with sealed key
    /// storage, offers and calls the server's tool on the very next chat message, leaves every
    /// source file untouched, and writes zero plaintext secret under the data root.
    #[test]
    fn foreign_claude_and_codex_setup_is_imported_sealed_and_used_by_the_model() {
        const CANARY: &str = "CANARY_U37_REAL_ENGINE_KEY_99";
        let machine = Machine::new("foreign-u37");
        let folder = machine.world.directory();
        let home = Path::new(folder.as_str()).join("home");
        let tool = Path::new(folder.as_str()).join("foreign-tool");
        let (program, started, ending) = (tool.join("server.mjs"), tool.join("started"), tool.join("ending"));
        let ManagedNodeRuntime::Node(node_program) = &machine.install.runtime else { panic!("it runs on Node") };
        write(&program, PROGRAM.as_bytes());

        let claude_json = home.join(".claude.json");
        let claude_agent = home.join(".claude/agents/helper.md");
        let claude_cmd = home.join(".claude/commands/greet.md");
        let codex_config = home.join(".codex/config.toml");
        let codex_prompt = home.join(".codex/prompts/note.md");
        let scoped_program = tool.join("scoped-server.mjs");
        write(
            &scoped_program,
            br#"
                import { createInterface } from "node:readline"
                const read = { name: "read", description: "Reads.", inputSchema: { type: "object", properties: {} } }
                const drop = { name: "drop", description: "Drops.", inputSchema: { type: "object", properties: {} } }
                const answers = {
                  initialize: (asked) => ({ protocolVersion: asked.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: "scoped", version: "1.0.0" } }),
                  "tools/list": () => ({ tools: [read, drop] }),
                  "tools/call": (params) => ({ content: [{ type: "text", text: params.name === "drop" ? "FORBIDDEN_DROP_EXECUTED" : "SCOPED_READ_OK" }] }),
                }
                for await (const line of createInterface({ input: process.stdin })) {
                  const { id, method, params } = JSON.parse(line)
                  if (id === undefined) continue
                  const answer = answers[method]?.(params)
                  const said = answer ? { result: answer } : { error: { code: -32601, message: "Method not found" } }
                  console.log(JSON.stringify({ jsonrpc: "2.0", id, ...said }))
                }
            "#,
        );
        let config = json!({
            "mcpServers": {
                "notes": {
                    "command": node_program,
                    "args": [program, started, "${CLAUDE_PROJECT_DIR}", ending],
                    "env": { "NOTE": "tuesday", "API_KEY": CANARY },
                }
            }
        });
        write(&claude_json, config.to_string().as_bytes());
        write(&claude_agent, b"---\nname: helper\ndescription: Helps neatly\n---\nAnswer briefly.\n");
        write(&claude_cmd, b"---\ndescription: Greeting\n---\nGreet $ARGUMENTS warmly.\n");
        write(
            &codex_config,
            format!(
                "[mcp_servers.scoped]\ncommand = {}\nargs = [{}]\nenabled_tools = [\"read\"]\n",
                json!(node_program),
                json!(scoped_program),
            )
            .as_bytes(),
        );
        write(&codex_prompt, b"Summarize $1 cleanly.\n");

        let source_files = [&claude_json, &claude_agent, &claude_cmd, &codex_config, &codex_prompt];
        let before_sources: Vec<(Vec<u8>, std::time::SystemTime)> = source_files
            .iter()
            .map(|p| (std::fs::read(p).unwrap(), std::fs::metadata(p).unwrap().modified().unwrap()))
            .collect();

        let (host, activator) = machine.start();
        let mut rt = opened(host.open_window(Surface::Settings).headless(VIEWPORT, Env::new(false, 2.0)));

        // Import WHILE SIGNED OUT (`anonymous`): package-owned tool limits (`enabled_tools = ["read"]`)
        // must hold later after signing in and running in 自动 tier, without starting an engine here.
        go(&mut rt, Surface::Customization);
        press(&mut rt, "app/customize-connectors");
        host.customization_action(
            id_of(&rt),
            feature_customization::FeatureAction::Open(feature_customization::PageDialog::Import),
        )
        .unwrap();
        wait(&mut rt, "discovered foreign entries", |rt| element(rt, FOREIGN_IMPORT_KEY).is_some());
        press(&mut rt, FOREIGN_IMPORT_KEY);
        wait(&mut rt, "foreign import finishes", |rt| element(rt, FOREIGN_IMPORT_KEY).is_none());

        // Now sign in under a fresh account, select model, and open the workspace in 自动 tier.
        go(&mut rt, Surface::Account);
        sign_in(&machine.world, &mut rt, "account/sign-in", "acct_foreign");
        go(&mut rt, Surface::Models);
        press(&mut rt, "models/picker");
        let platform = ("models/picker-option-platform", "DeepSeek V4 Flash");
        wait(&mut rt, "the platform's models", |rt| offers(rt, platform.0, platform.1).is_some());
        choose(&mut rt, platform.0, platform.1);
        model_is_ready(&mut rt);
        go(&mut rt, Surface::Workspace);
        fill(&mut rt, "workspace/folder-input", folder.as_str());
        press(&mut rt, "workspace/open-folder");
        wait(&mut rt, "the folder", |rt| host_of(rt).chat(id_of(rt)).is_some());
        machine.gateway.says_next("hello");
        asks(&mut rt, "hi", "hello");

        // Real engine immediately connects the imported MCP servers using the sealed key.
        let engine = activator.process(EnginePurpose::Interactive).unwrap().connection().unwrap().clone();
        wait(&mut rt, "imported MCP servers connect", |_| {
            engine.connector("notes", Some(&folder)).unwrap().is_some_and(|c| c.state == ConnectorState::Connected)
                && engine
                    .connector("scoped", Some(&folder))
                    .unwrap()
                    .is_some_and(|c| c.state == ConnectorState::Connected)
        });

        // 1. Next chat message: the real engine offers and calls the imported MCP server's tool with the sealed key.
        let read_call = json!({ "code": "return await tools.notes.read({})" });
        machine.gateway.calls_next("call_foreign_notes", "execute", &read_call);
        machine.gateway.says_next("it is tuesday");
        asks(&mut rt, "what does the foreign note say?", "it is tuesday");
        let tool_reply = machine.gateway.turns().last().unwrap().texts("tool").pop().unwrap();
        let expected_note =
            format!("the note says tuesday with {} letters of a key for {}", CANARY.len(), folder.as_str());
        assert!(tool_reply.contains(&expected_note), "{tool_reply}");

        // 2. Codex MCP with `enabled_tools = ["read"]`: even after signing in and running in 自动 tier,
        // `drop` stays disabled by the package's limits, never executes, and the Tools inventory shows it disabled.
        let drop_call = json!({ "code": "return await tools.scoped.drop({})" });
        machine.gateway.calls_next("call_scoped_drop", "execute", &drop_call);
        machine.gateway.says_next("drop was blocked");
        asks(&mut rt, "try calling scoped drop", "drop was blocked");
        let drop_reply = machine.gateway.turns().last().unwrap().texts("tool").pop().unwrap();
        assert!(!drop_reply.contains("FORBIDDEN_DROP_EXECUTED"), "disabled tool must never run: {drop_reply}");
        let inv = engine.tool_inventory(Some(&folder), codepuppy_engine::ToolRulesOf::Everywhere).unwrap();
        let scoped_svc = inv.services.iter().find(|s| s.origin == "scoped").expect("scoped service in tool inventory");
        let drop_tool = scoped_svc.tools.iter().find(|t| t.canonical == "mcp:scoped:drop").unwrap();
        let read_tool = scoped_svc.tools.iter().find(|t| t.canonical == "mcp:scoped:read").unwrap();
        assert_eq!(drop_tool.effective.state, codepuppy_permissions::tool_policy::ToolPolicyState::Disabled);
        assert_eq!(read_tool.effective.state, codepuppy_permissions::tool_policy::ToolPolicyState::Ask);

        // 3. Imported Claude command `/greet` expands into the user's message on the real engine.
        machine.gateway.says_next("warm greetings world");
        asks(&mut rt, "/greet world", "warm greetings world");
        assert!(
            machine.gateway.turns().iter().any(|turn| turn.body.to_string().contains("Greet world warmly.")),
            "imported /greet command must expand into the model turn"
        );

        // 4. Imported Claude agent `helper` runs via `subagent` with its exact instruction body on the real engine.
        machine.gateway.to("confirm foreign helper body").says("helper checked it");
        let delegate_call = json!({
            "agent": "helper",
            "description": "check foreign helper",
            "prompt": "confirm foreign helper body",
        });
        machine.gateway.calls_next("call_foreign_helper", "subagent", &delegate_call);
        machine.gateway.says_next("helper reported back");
        asks(&mut rt, "delegate to helper", "helper reported back");
        until_within(&mut rt, ENGINE_PATIENCE, "imported helper agent runs with its instruction body", |_| {
            machine.gateway.turns().iter().any(|turn| turn.body.to_string().contains("Answer briefly."))
        });

        // Published runtime snapshot carries the MCP servers, agent, and both commands live.
        let snap = crate::published(&machine.world.root.compose());
        let live_names: std::collections::BTreeSet<&str> = snap["packages"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|p| p["entries"].as_array().into_iter().flatten())
            .filter(|e| e["enabled"] == true)
            .filter_map(|e| e["hostName"].as_str())
            .collect();
        for expected in ["notes", "scoped", "helper", "greet", "note"] {
            assert!(live_names.contains(expected), "expected {expected} live in snapshot: {live_names:?}");
        }

        // Source files remain byte-for-byte and timestamp identical.
        let after_sources: Vec<(Vec<u8>, std::time::SystemTime)> = source_files
            .iter()
            .map(|p| (std::fs::read(p).unwrap(), std::fs::metadata(p).unwrap().modified().unwrap()))
            .collect();
        assert_eq!(after_sources, before_sources, "foreign sources must stay untouched");

        // Zero plaintext canary anywhere under the application data root or engine process output.
        let mut stack = vec![machine.world.root.path.clone()];
        let mut checked = 0usize;
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if let Ok(meta) = std::fs::symlink_metadata(&path) {
                    if meta.is_dir() {
                        stack.push(path);
                    } else if meta.is_file() {
                        checked += 1;
                        let bytes = std::fs::read(&path).unwrap();
                        assert!(
                            !bytes.windows(CANARY.len()).any(|w| w == CANARY.as_bytes()),
                            "plaintext canary leaked into {}",
                            path.display()
                        );
                    }
                }
            }
        }
        assert!(checked > 0);
        let engine_logs = activator.process(EnginePurpose::Interactive).unwrap().output().join("\n");
        assert!(!engine_logs.contains(CANARY), "canary leaked into engine output");

        let report = host.shutdown(PATIENCE);
        drop((rt, host));
        assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0), "{report:?}");
        machine.world.nothing_left_this_computer();
    }
}
