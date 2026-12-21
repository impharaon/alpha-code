//! Scenario (wave 2, AC-11, AC-13, AC-14): the second-wave ledgers as the production host composes
//! them over real data roots, across restarts.
//!
//! - Extensions: the `packages.db` ledger is created by the first install, not by a start; installs,
//!   enable/disable and a preinstalled package's tombstone are single transactions whose runtime
//!   snapshot is republished from the commit; an install interrupted before commit is rolled back
//!   and a commit whose snapshot was not published is replayed by the next start; host code that
//!   keeps crashing is quarantined in the Customization Center and can be let back in.
//! - Automations: a slot staged as `queue`, steered, whose receipt was lost across a crash is
//!   reconciled read-only at the next start and runs exactly once; its report reopens read-only.
//! - Cloud: an ambiguous billable dispatch is on disk before it leaves, and is resolved by request
//!   id after a restart without a second send.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/desktop.rs"]
mod support;

#[path = "../support/wave1.rs"]
mod fixtures;

#[path = "../support/wave2.rs"]
mod wave2;

use std::collections::HashMap;
use std::fs;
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
use codepuppy_desktop::bindings::customization::LedgerRecovery;
use codepuppy_desktop::{Composition, HostConfig, PlatformWriteHardening, Surface};
use codepuppy_extensions::governance::PackageRuntimeState;
use codepuppy_extensions::supervisor::{BeginAttempt, CrashReport, SupervisorEvent, TripReason};
use codepuppy_preview::Effect;
use codepuppy_storage::packages_db::{
    ComponentRecord, DesiredState, GrantRecord, LedgerComponentKind, LedgerScope, Materialization, PackageInstall,
    PackageKey,
};
use codepuppy_storage::{PackagesDb, TxOp};
use codepuppy_ui::{Locale, Message, Node};
use fixtures::*;
use support::*;
use wave2::*;

const HOUR: u32 = 3_600_000;

fn digest(byte: u8) -> Sha256Digest {
    Sha256Digest::from_bytes([byte; 32])
}

fn package(id: &str, byte: u8, preinstalled: bool) -> PackageInstall {
    PackageInstall {
        package_id: PackageId::new(id).unwrap(),
        scope: LedgerScope::Global,
        manifest_json: format!(r#"{{"id":"{id}","entries":[]}}"#),
        manifest_digest: digest(byte),
        materialization: Materialization::Copy { content: ContentDigest::new(digest(byte.wrapping_add(100))) },
        desired_state: DesiredState::Enabled,
        source_key: None,
        install_metadata_json: None,
        preinstalled,
        components: vec![ComponentRecord {
            kind: LedgerComponentKind::Skill,
            name: format!("{id}-skill"),
            entry_id: format!("{id}-entry"),
            component_digest: digest(byte.wrapping_add(1)),
            enabled: true,
            policy_resources_json: None,
            runtime: None,
        }],
        grants: vec![GrantRecord { capability: String::from("network"), source_key: None }],
    }
}

fn pid(id: &str) -> PackageId {
    PackageId::new(id).unwrap()
}

fn config() -> HostConfig {
    HostConfig { locale: Locale::ZhCn, ..signed_out_config() }
}

fn snapshot_text(composition: &Composition) -> String {
    fs::read_to_string(composition.runtime_snapshot.path()).unwrap_or_default()
}

/// The ledger opened directly, as a process that dies mid-change would have it.
fn raw_ledger(composition: &Composition) -> PackagesDb {
    let db = PackagesDb::open(&composition.layout, Arc::new(PlatformWriteHardening)).unwrap();
    db.recover_incomplete_transactions(clock().now_utc()).unwrap();
    db
}

fn status_badge(page: &Node) -> Option<String> {
    match page.find("customization/detail-status")? {
        Node::Badge { label: codepuppy_ui::ChoiceLabel::Message(message), .. } => Some((*message).to_owned()),
        _ => None,
    }
}

#[test]
fn the_packages_ledger_installs_enables_tombstones_recovers_and_quarantines_crashing_host_code() {
    let root = TempRoot::new("w2-ext", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let world = World::new(clock());
    let ledger = composition.layout.path(LayoutKey::PackagesDb).to_path_buf();

    // A start reads; the ledger does not exist until something is installed.
    let host = start_host(&composition, config(), &world);
    assert_eq!(host.ledger_recovery(), LedgerRecovery::default());
    assert!(!ledger.exists(), "starting writes no ledger");
    let mut rt = runtime(host.open_window(Surface::Customization), false);
    assert!(element(&rt, "customization/empty").is_some());

    // Install: one transaction, and the runtime snapshot names exactly the committed package.
    host_of(&rt).install_package(&package("pkg.office", 10, false)).unwrap();
    assert!(ledger.exists());
    let office = PackageKey { id: pid("pkg.office"), scope: InstallScope::Global };
    assert_eq!(
        host_of(&rt).package_state(&office.id, &office.scope),
        Some(PackageRuntimeState::PendingReload),
        "committed, not yet loaded by the engine"
    );
    host_of(&rt).extensions_loaded(HashMap::from([(office.clone(), ContentDigest::new(digest(110)))]));
    assert_eq!(host_of(&rt).package_state(&office.id, &office.scope), Some(PackageRuntimeState::Active));
    let published = snapshot_text(&composition);
    assert!(published.contains("pkg.office"), "{published}");
    refresh(&mut rt);
    press(&mut rt, "customization/installed-item");
    let page = host_of(&rt).page(rt.state.window()).unwrap();
    assert_eq!(status_badge(&page).as_deref(), Some(Message::CustomizationStatusEnabled.key()));

    // Disable from the Customization Center: committed, republished without it.
    press(&mut rt, "customization/detail-enabled");
    assert_eq!(
        host_of(&rt).package_state(&pid("pkg.office"), &InstallScope::Global),
        Some(PackageRuntimeState::Disabled)
    );
    assert!(!snapshot_text(&composition).contains("pkg.office"), "a disabled package leaves the engine snapshot");
    let page = host_of(&rt).page(rt.state.window()).unwrap();
    assert_eq!(status_badge(&page).as_deref(), Some(Message::CustomizationStatusDisabled.key()));
    press(&mut rt, "customization/detail-enabled");
    assert!(snapshot_text(&composition).contains("pkg.office"));

    // A preinstalled package removed by the user stays removed: it leaves a tombstone.
    host_of(&rt).install_package(&package("pkg.seed", 20, true)).unwrap();
    refresh(&mut rt);
    press(&mut rt, "customization/installed-item#1");
    assert_eq!(text_of(&rt, "customization/detail-name").as_deref(), Some("pkg.seed"));
    press(&mut rt, "customization/detail-uninstall");
    assert!(host_of(&rt).package_tombstoned(&pid("pkg.seed")).unwrap());
    assert_eq!(host_of(&rt).package_state(&pid("pkg.seed"), &InstallScope::Global), None);
    assert!(!snapshot_text(&composition).contains("pkg.seed"));

    // Host code that crashes while it is being imported is quarantined at once; the Customization
    // Center says so and offers the way back. Nothing of the ledger changes.
    let attempt_id = HostCodeAttemptId::new("hca_1").unwrap();
    host_of(&rt)
        .begin_host_code(BeginAttempt {
            attempt_id: attempt_id.clone(),
            package_id: pid("pkg.office"),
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
            .any(|event| matches!(event, SupervisorEvent::PackageQuarantined { package, .. } if package == &office.id)),
        "{events:?}"
    );
    let host = host_of(&rt);
    assert!(
        matches!(
            host.package_state(&pid("pkg.office"), &InstallScope::Global),
            Some(PackageRuntimeState::Quarantined(_))
        ),
        "{:?}",
        host.package_state(&pid("pkg.office"), &InstallScope::Global)
    );
    refresh(&mut rt);
    assert!(element(&rt, "customization/quarantined").is_some(), "the quarantine banner is drawn");
    press(&mut rt, "customization/installed-item");
    let page = host_of(&rt).page(rt.state.window()).unwrap();
    assert_eq!(status_badge(&page).as_deref(), Some(Message::CustomizationQuarantined.key()));
    press(&mut rt, "customization/detail-reset");
    assert_eq!(host_of(&rt).package_state(&office.id, &office.scope), Some(PackageRuntimeState::Active));
    assert!(element(&rt, "customization/quarantined").is_none());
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
    assert_eq!(host.package_state(&pid("pkg.never"), &InstallScope::Global), None);
    drop(host);
    {
        let db = raw_ledger(&composition);
        let at = world.clock.now_utc();
        let prepared = db.begin(TxOp::Install, at).unwrap();
        let committed = db.install_package_tx(&prepared, &package("pkg.sheets", 30, false), at).unwrap();
        drop(committed);
        drop(db);
    }
    assert!(!snapshot_text(&composition).contains("pkg.sheets"), "the crash left the snapshot behind the ledger");
    let host = start_host(&composition, config(), &world);
    assert_eq!(host.ledger_recovery(), LedgerRecovery { aborted: 0, republished: 1 });
    assert_eq!(host.package_state(&pid("pkg.sheets"), &InstallScope::Global), Some(PackageRuntimeState::PendingReload));
    assert!(snapshot_text(&composition).contains("pkg.sheets"), "the start republished the committed change");
    assert!(host.package_tombstoned(&pid("pkg.seed")).unwrap(), "the tombstone survived every restart");
    drop(host);

    // The replayed change was finished after its snapshot was published: nothing is left for the
    // next start.
    let host = start_host(&composition, config(), &world);
    assert_eq!(host.ledger_recovery(), LedgerRecovery::default());
    assert!(snapshot_text(&composition).contains("pkg.sheets"));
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

    // A second, answered dispatch is charged once.
    cloud.answer(Ok(CloudAnswer::Accepted { job: CloudJobId::new("job_8").unwrap() }));
    let second = host.cloud_dispatch(&call).unwrap();
    assert!(matches!(second, DispatchOutcome::Accepted { .. }), "{second:?}");
    assert_eq!(cloud.send_count(), 2);
}

#[test]
fn an_unconfirmed_approval_replays_its_original_decision_after_a_restart_and_a_card_decides_only_itself() {
    use codepuppy_contracts::entities::{ApprovalRequestId, CanonicalDirectory, CanonicalToolId, SessionId};
    use codepuppy_contracts::ports::TimestampedIdMint;
    use codepuppy_contracts::primitives::EpochFence;
    use codepuppy_desktop::bindings::conversation::{
        ApprovalChoice, ApprovalDesk, ApprovalError, ApprovalReplyPort, DecisionContext, DecisionStores,
    };
    use codepuppy_desktop::bindings::local::LocalDirectoryApprovals;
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
