//! Scenario T22 (AC-01, 05, 07, 08, 09, 10, 20): the core path end to end, in one headless window
//! over one real data root, through the host the binary builds. Startup milestones; a browser
//! sign-in; the catalog and a custom endpoint chosen in the picker; a prompt with a video whose
//! transcript is prefetched and bound into the send; a non-modal approval bar that leaves the
//! timeline, the tabs and the composer usable before it is answered, then a remembered decision
//! saved before the single `once` reply, and a write outside the workspace granted as its real
//! folder; a first send that starts the chat's session, retried cleanly after a definite refusal;
//! a streamed answer with a verified first-party tool card
//! and a downgraded third-party claim (#587); stop, a dropped stream and a snapshot-first
//! reconnect that never resends and keeps the new draft; a long history scrolled back, kept across a
//! page switch and returned to its newest message; the workspace diff and file preview; an
//! HTML artifact hidden under a modal and restored; and an account switch that withdraws the
//! earlier account's artifact and every pending approval.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/desktop.rs"]
mod support;

#[path = "../support/wave1.rs"]
mod fixtures;

#[path = "../support/wave2.rs"]
mod wave2;

use std::sync::Arc;

use codepuppy_account::{AuthState, Edition};
use codepuppy_contracts::entities::{
    A11yNodeKey, ApprovalRequestId, ApprovalScope, ArtifactId, CanonicalToolId, CloudJobId, MessageId, PartId,
    PreviewResourceRef, RiskClassification, ToolAuthority, ToolLocation, ToolOrigin, TurnId, WebSurfaceProfile,
};
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::models::ModelSource;
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::session::{DefiniteSendError, PromptAdmission, PromptPartSnapshotV1, SendFailure};
use codepuppy_contracts::telemetry::StartupMilestone;
use codepuppy_desktop::application::WorkspaceFacts;
use codepuppy_desktop::application::approval_desk::EngineControl;
use codepuppy_desktop::{DesktopHost, HostConfig, Surface};
use codepuppy_permissions::fingerprint::{ApprovalAction, ApprovalFacts};
use codepuppy_preview::{Command as PreviewCommand, Effect, NativeBounds, OverlayKind, PreviewBody, PreviewStatus};
use codepuppy_session::timeline::{
    EventSeq, ExecutionStatus, HistoryExecution, HistoryMessage, HistoryPart, LiveEvent, LiveOutcome, MessageRole,
    PartPayload, TextPart, TimelineEvent,
};
use codepuppy_session::tool_display::{
    ReportedToolCall, ToolCallStatus, TrustedAuthorityKind, TrustedBinding, TrustedBindingSet,
};
use codepuppy_session::{AttachmentRef, MediaKind, PrefetchKey, TranscriptPrefetchState};
use codepuppy_storage::PolicyDocument;
use codepuppy_ui::host::Runtime;
use codepuppy_ui::{ChoiceLabel, Locale, Message, Node, approval_part_key};
use feature_conversation::{COMPOSER, TimelineScroll};
use feature_workspace::{ChangeKind, ChangedFileView, DiffLineKind, DiffLineView, UnifiedDiffHunkView};
use fixtures::*;
use support::*;
use wave2::*;

const PROMPT: &str = "请根据会议视频整理需求清单";
const NEW_DRAFT: &str = "断线后继续写的新草稿";
const CLOUD_BINDING: &str = "native:codepuppy-cloud";

fn id<T>(made: Result<T, codepuppy_contracts::entities::IdError>) -> T {
    made.unwrap()
}

fn live(seq: u64, event: TimelineEvent) -> LiveEvent {
    LiveEvent { generation: GENERATION, seq: EventSeq::new(seq), event }
}

fn digest(byte: u8) -> Sha256Digest {
    Sha256Digest::from_bytes([byte; 32])
}

/// The badge text a page node shows under `key`.
fn badge(page: &Node, key: &str) -> Option<String> {
    match page.find(key)? {
        Node::Badge { label: ChoiceLabel::Message(message), .. } => Some((*message).to_owned()),
        Node::Badge { label: ChoiceLabel::Text(text), .. } => Some(text.clone()),
        _ => None,
    }
}

/// The slot of the first timeline row whose body or title reads `text`.
fn row_with(page: &Node, text: &str) -> Option<String> {
    (0..24)
        .map(|slot| format!("conversation/item-{slot:02}"))
        .find(|row| matches!(page.find(&format!("{row}:body")), Some(Node::Text { text: shown, .. }) if shown == text))
}

fn tool_report(origin: ToolOrigin, claimed: ToolAuthority, title: &str, summary: &str) -> ReportedToolCall {
    ReportedToolCall {
        canonical_id: id(CanonicalToolId::new("mcp:codepuppy:web_search")),
        origin,
        claimed_authority: claimed,
        location: ToolLocation::Remote { host: String::from("cloud.codepuppy.test") },
        risk: RiskClassification::Mid,
        status: ToolCallStatus::Running,
        title: title.to_owned(),
        summary: summary.to_owned(),
    }
}

fn shell_facts(directory: codepuppy_contracts::entities::CanonicalDirectory) -> ApprovalFacts {
    ApprovalFacts {
        canonical_tool_id: id(CanonicalToolId::new("builtin:shell")),
        origin: ToolOrigin::Builtin,
        namespace: None,
        action: ApprovalAction::Shell { program: String::from("cargo") },
        normalized_resources: vec![String::from("cargo"), String::from("test")],
        binding_evidence_digest: None,
        workspace_directory: Some(directory),
        target_identity: None,
    }
}

/// A file tool's write into `target`, a directory outside the workspace, shown with the identity
/// the directory has now.
fn write_facts(workspace: codepuppy_contracts::entities::CanonicalDirectory, target: &str) -> ApprovalFacts {
    ApprovalFacts {
        canonical_tool_id: id(CanonicalToolId::new("builtin:write")),
        origin: ToolOrigin::Builtin,
        namespace: None,
        action: ApprovalAction::Write,
        normalized_resources: vec![format!("{target}/notes.md")],
        binding_evidence_digest: None,
        workspace_directory: Some(workspace),
        target_identity: Some(codepuppy_desktop::composition::local::identify_directory(target).unwrap()),
    }
}

fn fetch_of(effects: &[Effect]) -> (codepuppy_preview::PreviewRequestId, codepuppy_contracts::entities::WindowId) {
    effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Fetch { request, window, .. } => Some((*request, *window)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no fetch in {effects:?}"))
}

/// Delivers a read the preview domain asked for, chunk by chunk, as the read adapter would.
fn deliver(host: &DesktopHost, chunks: &[Vec<u8>]) {
    let (request, window) = fetch_of(&host.take_preview_effects());
    for (index, bytes) in chunks.iter().enumerate() {
        let index = u32::try_from(index).unwrap();
        host.preview_command(PreviewCommand::ChunkArrived { window, request, index, bytes: bytes.clone() }).unwrap();
    }
    host.preview_command(PreviewCommand::FetchFinished { window, request }).unwrap();
}

struct Journey {
    root: TempRoot,
    world: World,
    transport: Arc<ScriptedTransport>,
    rt: Runtime<codepuppy_desktop::WindowShell>,
}

fn begin() -> Journey {
    let root = TempRoot::new("t22", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    write_engine_models(&composition, &[(PLATFORM, "fable"), ("lab", "qwen")]);
    let transport = ScriptedTransport::new(Vec::new(), Vec::new());
    let mut world = World::new(clock());
    world.prompts = Some(transport.clone() as Arc<dyn codepuppy_session::Ports>);
    world.controls = Some(Arc::new(RecordingControls::default()));
    world.replies = Some(RecordingReplies::new(&composition));
    world.previews = Some(Arc::new(TablePreviews::default()));
    let config = HostConfig { locale: Locale::ZhCn, ..signed_out_config() };
    let host = start_host(&composition, config, &world);
    let rt = runtime(host.open_window(Surface::Account), false);
    Journey { root, world, transport, rt }
}

#[test]
fn t22_the_core_path_runs_end_to_end_through_the_production_host() {
    let Journey { root, world, transport, mut rt } = begin();
    let composition = root.compose();
    let window = rt.state.window();
    let controls = world.controls.clone().unwrap();
    let replies = world.replies.clone().unwrap();
    let previews = world.previews.clone().unwrap();

    // AC-01: the first frame is up before anything was decided.
    let timeline = host_of(&rt).timeline();
    for milestone in [StartupMilestone::ProcessEntry, StartupMilestone::FirstFrame] {
        assert!(timeline.elapsed_nanos(milestone).is_some(), "{milestone:?} recorded");
    }
    assert_eq!(
        host_of(&rt).ledger_recovery(),
        codepuppy_desktop::application::extensions_host::LedgerRecovery::default()
    );

    // Sign-in: a PKCE browser flow; the new epoch reaches every second-wave domain.
    world.gateway.will_grant(grant("a", Edition::Cn, Some(found())));
    browser_sign_in(&mut rt, &world.gateway, "account/sign-in", "code-a");
    let host = host_of(&rt);
    let account = host.account_snapshot().unwrap();
    assert_eq!(account.auth_state, AuthState::SignedIn);
    let first_epoch = account.epoch;
    assert_eq!(host.models_snapshot().account_epoch, first_epoch);
    assert_eq!(host.permissions_snapshot().receipts.len(), 0);

    // AC-05: the catalog and the engine's registrations meet in one picker; a custom endpoint is
    // chosen there.
    host.set_surface(window, Surface::Models);
    refresh(&mut rt);
    let models = host_of(&rt).models_snapshot();
    assert!(models.choices.iter().any(|choice| choice.key.source == ModelSource::Platform), "{models:?}");
    press(&mut rt, "models/picker");
    assert!(element(&rt, feature_models::SEARCH_KEY).is_some(), "the picker's search field is drawn");
    press(&mut rt, "models/picker-option-custom");
    let custom = model_key(ModelSource::Custom, "lab", "qwen");
    assert_eq!(host_of(&rt).models_snapshot().executable_target.as_ref(), Some(&custom));

    // A new chat: the window composes in the workspace's new-chat slot; no session exists yet.
    let host = host_of(&rt);
    let chat = host.chat(window).unwrap();
    assert_eq!(chat.session, None, "a new chat has no session before its first send");
    host.set_surface(window, Surface::Conversation);
    refresh(&mut rt);

    // AC-07 / #233: a video starts its transcript at once and the ready transcript is bound into
    // the send right after the file.
    let video = AttachmentRef {
        mime: String::new(),
        url: String::from("file:///tmp/cp-t05-workspace/会议.mp4"),
        filename: Some(String::from("会议.mp4")),
    };
    host_of(&rt).attach_to_draft(window, video.clone(), Some(digest(0x33))).unwrap();
    let prefetch = PrefetchKey { workspace: chat.workspace.clone(), digest: digest(0x33) };
    assert!(
        controls.sent().iter().any(|control| matches!(
            control,
            EngineControl::StartTranscript { key, kind: MediaKind::Video, .. } if key == &prefetch
        )),
        "{:?}",
        controls.sent()
    );
    host_of(&rt)
        .transcript_progress(
            prefetch.clone(),
            TranscriptPrefetchState::Ready {
                transcript_summary: String::from("讨论了三项需求"), segment_count: 12
            },
        )
        .unwrap();
    refresh(&mut rt);
    let page = host_of(&rt).page(window).unwrap();
    assert_eq!(badge(&page, "conversation/chip-0").as_deref(), Some("会议.mp4"));
    assert_eq!(badge(&page, "conversation/chip-0:status").as_deref(), Some(Message::ConversationTranscriptReady.key()));
    assert!(element(&rt, "conversation/chip-0").is_some(), "the chip is drawn");

    press(&mut rt, COMPOSER);
    type_text(&mut rt, PROMPT);
    // The engine refuses the first attempt outright: nothing was admitted, no session is bound
    // and the draft stays as it was.
    let refused = PromptAdmission::Rejected { failure: SendFailure::Definite { error: DefiniteSendError::Conflict } };
    transport.admissions.lock().unwrap().push_back(refused);
    press(&mut rt, "conversation/send");
    assert_eq!(transport.submitted().len(), 1);
    assert_eq!(host_of(&rt).chat(window).unwrap().session, None, "a refused send starts no chat");
    assert_eq!(host_of(&rt).draft(window), PROMPT, "a refused send keeps the draft");
    // The retry sends the same prompt cleanly, and the session its first admitted send started
    // becomes the chat the window shows.
    refresh(&mut rt);
    press(&mut rt, "conversation/send");
    let submitted = transport.submitted();
    assert_eq!(submitted.len(), 2);
    let sent = &submitted[1];
    assert_eq!(sent.message_id, submitted[0].message_id, "the retry is the same prompt, not a second one");
    let session = sent.session_id.clone().expect("the first send of a new chat names its session");
    assert_eq!(sent.text, PROMPT);
    assert_eq!(host_of(&rt).chat(window).unwrap().session.as_ref(), Some(&session), "the window shows the new session");
    let sends = submitted.len();
    assert!(
        matches!(&sent.parts[..], [
        PromptPartSnapshotV1::File { url, .. },
        PromptPartSnapshotV1::Text { text },
    ] if url == &video.url && text.contains("讨论了三项需求")),
        "{:?}",
        sent.parts
    );
    let user_message = sent.message_id.clone();
    let timeline = host_of(&rt).timeline();
    for milestone in [StartupMilestone::InputReady, StartupMilestone::FirstMessageAdmitted] {
        assert!(timeline.elapsed_nanos(milestone).is_some(), "{milestone:?} recorded");
    }

    // The engine starts the turn and streams the answer.
    let host = host_of(&rt);
    let turn = id(TurnId::new("turn_t22"));
    let answer = id(MessageId::new("msg_answer"));
    let text_part = id(PartId::new("prt_text"));
    host.session_live_event(session.clone(), live(1, TimelineEvent::ExecutionStarted { turn_id: Some(turn.clone()) }));
    host.session_live_event(
        session.clone(),
        live(
            2,
            TimelineEvent::MessageStarted {
                message_id: answer.clone(),
                role: MessageRole::Assistant,
                turn_id: Some(turn.clone()),
            },
        ),
    );
    host.session_live_event(
        session.clone(),
        live(
            3,
            TimelineEvent::TextDelta {
                message_id: answer.clone(),
                part_id: text_part.clone(),
                delta: String::from("需求一："),
            },
        ),
    );
    host.session_live_event(
        session.clone(),
        live(
            4,
            TimelineEvent::TextDelta {
                message_id: answer.clone(),
                part_id: text_part.clone(),
                delta: String::from("导出报表"),
            },
        ),
    );
    refresh(&mut rt);
    let page = host_of(&rt).page(window).unwrap();
    assert!(row_with(&page, "需求一：导出报表").is_some(), "the streamed text is one growing row");
    assert!(element(&rt, "conversation/streaming").is_some());

    // AC-09 / ADR-041 / #587: a verified first-party tool keeps its badge and summary; a third
    // party claiming the same authority with an unverified digest is drawn metadata-only.
    host_of(&rt).set_trusted_tool_bindings(TrustedBindingSet::new([TrustedBinding {
        kind: TrustedAuthorityKind::Cloud,
        binding_id: CLOUD_BINDING.to_owned(),
        evidence_digest: digest(0xab),
    }
    .for_tools(ToolOrigin::Mcp, [id(CanonicalToolId::new("mcp:codepuppy:web_search"))])]));
    let cloud = |byte: u8| ToolAuthority::CodepuppyCloud {
        binding_id: CLOUD_BINDING.to_owned(),
        evidence_digest: digest(byte),
    };
    host_of(&rt).session_live_event(
        session.clone(),
        live(
            5,
            TimelineEvent::PartUpserted {
                message_id: answer.clone(),
                part_id: id(PartId::new("prt_tool_cloud")),
                part: PartPayload::ToolCall(tool_report(ToolOrigin::Mcp, cloud(0xab), "云端搜索", "关键词：季度营收")),
            },
        ),
    );
    host_of(&rt).session_live_event(
        session.clone(),
        live(
            6,
            TimelineEvent::PartUpserted {
                message_id: answer.clone(),
                part_id: id(PartId::new("prt_tool_spoof")),
                part: PartPayload::ToolCall(tool_report(
                    ToolOrigin::Mcp,
                    cloud(0x11),
                    "冒充的搜索",
                    "password=hunter2",
                )),
            },
        ),
    );
    refresh(&mut rt);
    let page = host_of(&rt).page(window).unwrap();
    let verified = (0..24)
        .map(|slot| format!("conversation/item-{slot:02}"))
        .find(|row| matches!(page.find(&format!("{row}:body")), Some(Node::Text { text, .. }) if text == "云端搜索"))
        .unwrap();
    assert_eq!(badge(&page, &format!("{verified}:provenance")).as_deref(), Some(Message::ToolProvenanceCloud.key()));
    assert!(
        matches!(page.find(&format!("{verified}:detail")), Some(Node::Text { text, .. }) if text == "关键词：季度营收")
    );
    let spoofed = (0..24)
        .map(|slot| format!("conversation/item-{slot:02}"))
        .find(|row| matches!(page.find(&format!("{row}:body")), Some(Node::Text { text, .. }) if text == "冒充的搜索"))
        .unwrap();
    assert_eq!(
        badge(&page, &format!("{spoofed}:provenance")).as_deref(),
        Some(Message::ToolProvenanceThirdParty.key())
    );
    assert!(page.find(&format!("{spoofed}:detail")).is_none(), "a downgraded card shows no call content");
    let rendered: String = rendered(&rt).iter().filter_map(|drawn| drawn.text.clone()).collect();
    assert!(!rendered.contains("hunter2"), "nothing of a downgraded call is drawn");

    // AC-08 / #1478: an approval bar that blocks nothing. Tabs switch, the timeline stays, the
    // composer takes text, and only then is it answered.
    let request = id(ApprovalRequestId::new("apr_t22"));
    host_of(&rt)
        .approval_asked(request.clone(), session.clone(), shell_facts(chat.directory.clone()), "运行命令：cargo test")
        .unwrap();
    refresh(&mut rt);
    assert!(element(&rt, &approval_part_key("conversation/approval", "allow-always")).is_some());
    press(&mut rt, "nav/workspace");
    assert_eq!(host_of(&rt).window(window).unwrap().surface, Surface::Workspace);
    press(&mut rt, "nav/conversation");
    assert!(element(&rt, "conversation/approval").is_some(), "the request is still waiting");
    assert!(row_with(&host_of(&rt).page(window).unwrap(), "需求一：导出报表").is_some());
    press(&mut rt, COMPOSER);
    type_text(&mut rt, "先写一点");
    assert_eq!(host_of(&rt).draft(window), "先写一点");
    assert!(replies.sent().is_empty(), "nothing was answered while the user worked around the bar");

    press(&mut rt, &approval_part_key("conversation/approval", "allow-always"));
    // The press never waits for the policy file, the journal or the engine: the card goes at once
    // and the decision is written in the background.
    assert!(host_of(&rt).pending_approvals().is_empty(), "the answered card leaves at once");
    host_of(&rt).flush_background();
    let sent_replies = replies.sent();
    assert_eq!(sent_replies.len(), 1, "one reply for one decision");
    assert_eq!(sent_replies[0].request, request);
    assert_eq!(sent_replies[0].reply, Reply::Once, "a remembered decision reaches the engine as `once`");
    assert!(sent_replies[0].rules_on_disk, "the rule was saved before the reply left");
    let receipt = host_of(&rt).permissions_snapshot().receipts.last().cloned().unwrap();
    assert_eq!(receipt.request_id, request);
    assert!(matches!(&receipt.scope, ApprovalScope::Project { .. }), "{:?}", receipt.scope);
    let rules = std::fs::read_to_string(composition.policy.path(PolicyDocument::CapabilityRules)).unwrap();
    // The remembered decision is the V1 capability rule of the exact command line, in the
    // project partition; never the whole shell tool.
    let document: serde_json::Value = serde_json::from_str(&rules).unwrap();
    assert_eq!(document["version"], 1, "{rules}");
    assert!(rules.contains("\"cargo test\""), "{rules}");
    assert!(!rules.contains("builtin:shell"), "the tool is never saved as a whole: {rules}");
    // The decision settled: nothing is left waiting in the approval journal.
    let journal = composition.approval_journal.load().unwrap();
    assert!(
        journal
            .values()
            .all(|record| record.state != codepuppy_storage::PersistedDecisionState::AwaitingReconciliation)
    );
    refresh(&mut rt);
    assert!(element(&rt, "conversation/approval").is_none());
    assert_eq!(host_of(&rt).draft(window), "先写一点", "answering kept the draft");

    // A file write into a folder outside the workspace: the card shows the real directory with its
    // `(device, inode)`; "always" re-checks that identity, lets the fence write there and remembers
    // the folder as the V1 `external_directory` rule for it and everything below.
    let outside = TempRoot::new("t22-outside", BuildChannel::Dev);
    std::fs::create_dir_all(&outside.path).unwrap();
    let target = std::fs::canonicalize(&outside.path).unwrap().to_string_lossy().into_owned();
    let write_request = id(ApprovalRequestId::new("apr_t22_dir"));
    host_of(&rt)
        .approval_asked(
            write_request.clone(),
            session.clone(),
            write_facts(chat.directory.clone(), &target),
            "写入目录",
        )
        .unwrap();
    refresh(&mut rt);
    press(&mut rt, &approval_part_key("conversation/approval", "allow-always"));
    host_of(&rt).flush_background();
    let sent_replies = replies.sent();
    assert_eq!(sent_replies.len(), 2, "{sent_replies:?}");
    assert_eq!((&sent_replies[1].request, sent_replies[1].reply), (&write_request, Reply::Once));
    assert!(sent_replies[1].rules_on_disk, "the folder rule was saved before the reply left");
    let locations = std::fs::read_to_string(composition.policy.path(PolicyDocument::WriteLocations)).unwrap();
    assert!(locations.contains(&format!("\"{target}\"")), "the fence may write there: {locations}");
    let rules = std::fs::read_to_string(composition.policy.path(PolicyDocument::CapabilityRules)).unwrap();
    assert!(rules.contains("\"external_directory\""), "{rules}");
    assert!(rules.contains(&format!("\"{target}/*\"")), "the folder and everything below it: {rules}");
    assert!(!rules.contains("builtin:write"), "the write tool is never saved as a whole: {rules}");

    // AC-10: stop interrupts the running turn through the engine; the turn ends on its report.
    press(&mut rt, "conversation/stop");
    assert!(
        controls.sent().contains(&EngineControl::Interrupt { session: session.clone(), turn: Some(turn.clone()) }),
        "{:?}",
        controls.sent()
    );
    assert_eq!(host_of(&rt).session_snapshot().timelines[&session].status(), &ExecutionStatus::Stopping);

    // The stream drops: live events wait for the snapshot, the user keeps typing, and the
    // reconnect proves the prompt was admitted without sending it again.
    host_of(&rt).session_stream_disconnected();
    press(&mut rt, COMPOSER);
    type_text(&mut rt, NEW_DRAFT);
    let draft = host_of(&rt).draft(window);
    assert!(draft.ends_with(NEW_DRAFT), "{draft}");
    let late = live(9, TimelineEvent::ExecutionInterrupted);
    assert_eq!(host_of(&rt).session_live_event(session.clone(), late), LiveOutcome::Buffered);
    host_of(&rt).session_stream_reconnected(GENERATION);
    let history = codepuppy_session::timeline::HistorySnapshot {
        generation: GENERATION,
        seq: EventSeq::new(8),
        messages: vec![
            HistoryMessage {
                id: user_message.clone(),
                role: MessageRole::User,
                turn_id: Some(turn.clone()),
                parts: vec![HistoryPart {
                    id: id(PartId::new("prt_user")),
                    payload: PartPayload::Text(TextPart { text: PROMPT.to_owned() }),
                }],
            },
            HistoryMessage {
                id: answer.clone(),
                role: MessageRole::Assistant,
                turn_id: Some(turn.clone()),
                parts: vec![HistoryPart {
                    id: text_part.clone(),
                    payload: PartPayload::Text(TextPart { text: String::from("需求一：导出报表") }),
                }],
            },
        ],
        execution: HistoryExecution::Running { turn_id: Some(turn.clone()) },
        inbox: Vec::new(),
    };
    let report = host_of(&rt).session_history(session.clone(), history).unwrap();
    assert_eq!(report.user_messages, vec![user_message.clone()]);
    assert_eq!(report.applied_buffered, 1, "the interrupt newer than the snapshot is applied on top");
    assert_eq!(transport.submitted().len(), sends, "zero duplicate sends across the reconnect");
    assert_eq!(host_of(&rt).draft(window), draft, "the new draft survived the reconnect");
    assert_eq!(host_of(&rt).session_snapshot().timelines[&session].status(), &ExecutionStatus::Idle);
    refresh(&mut rt);
    let page = host_of(&rt).page(window).unwrap();
    assert_eq!(
        (0..24).filter(|slot| {
            matches!(page.find(&format!("conversation/item-{slot:02}:body")), Some(Node::Text { text, .. }) if text == PROMPT)
        }).count(),
        1,
        "the admitted prompt is shown once"
    );

    // A long answer: more rows than the timeline shows. The user scrolls back, switches to the
    // settings page and returns to the same place, then goes back to the newest message.
    let mut seq = 9;
    for reply in 0..30 {
        let message = id(MessageId::new(format!("msg_long_{reply:02}")));
        for event in [
            TimelineEvent::MessageStarted { message_id: message.clone(), role: MessageRole::Assistant, turn_id: None },
            TimelineEvent::TextDelta {
                message_id: message,
                part_id: id(PartId::new(format!("prt_long_{reply:02}"))),
                delta: format!("第{reply:02}条"),
            },
        ] {
            seq += 1;
            host_of(&rt).session_live_event(session.clone(), live(seq, event));
        }
    }
    refresh(&mut rt);
    let newest = |rt: &Runtime<codepuppy_desktop::WindowShell>| row_with(&host_of(rt).page(window).unwrap(), "第29条");
    assert!(newest(&rt).is_some(), "the timeline follows the newest message");
    assert!(element(&rt, "conversation/history").is_some(), "a history longer than the view can be scrolled");
    press(&mut rt, "conversation/history-older");
    let scrolled = host_of(&rt).page(window).unwrap();
    assert!(row_with(&scrolled, "第29条").is_none(), "scrolling back leaves the newest message");
    let first_shown = (0..24)
        .find_map(|slot| match scrolled.find(&format!("conversation/item-{slot:02}:body")) {
            Some(Node::Text { text, .. }) => Some(text.clone()),
            _ => None,
        })
        .unwrap();
    host_of(&rt).set_surface(window, Surface::Settings);
    refresh(&mut rt);
    host_of(&rt).set_surface(window, Surface::Conversation);
    refresh(&mut rt);
    let back = host_of(&rt).page(window).unwrap();
    assert!(
        matches!(back.find("conversation/item-00:body"), Some(Node::Text { text, .. }) if text == &first_shown),
        "the place in the history outlives the page switch"
    );
    assert!(row_with(&back, "第29条").is_none());
    host_of(&rt).scroll_conversation(window, TimelineScroll::Latest).unwrap();
    refresh(&mut rt);
    assert!(newest(&rt).is_some(), "back to the newest message");

    // AC-20: the workspace diff, a file preview read chunk by chunk and verified.
    let host = host_of(&rt);
    let diff = WorkspaceFacts {
        files: Vec::new(),
        changes: vec![ChangedFileView {
            path: String::from("src/report.rs"),
            kind: ChangeKind::Modified,
            additions: 1,
            deletions: 1,
        }],
        hunks: [(
            String::from("src/report.rs"),
            vec![UnifiedDiffHunkView {
                header: String::from("@@ -1,1 +1,1 @@"),
                lines: vec![
                    DiffLineView { kind: DiffLineKind::Removed, text: String::from("fn report() {}") },
                    DiffLineView { kind: DiffLineKind::Added, text: String::from("fn report() -> Csv {}") },
                ],
            }],
        )]
        .into(),
    };
    host.report_workspace(chat.workspace.clone(), diff);
    let file_chunks =
        previews.serve_file(&chat.workspace, &chat.directory, "src/report.rs", b"fn report() -> Csv {}\n");
    host.set_surface(window, Surface::Workspace);
    refresh(&mut rt);
    press(&mut rt, "workspace/tab-changes");
    press(&mut rt, &codepuppy_ui::action_list_key("workspace/changes", 0, "open"));
    assert!(element(&rt, "workspace/hunks").is_some(), "the selected change's hunks are drawn");
    let hunks = text_of(&rt, &codepuppy_ui::action_list_key("workspace/hunks", 2, "text"));
    assert_eq!(hunks.as_deref(), Some("+fn report() -> Csv {}"));
    deliver(host_of(&rt), &file_chunks);
    let pane = host_of(&rt).preview_pane(window).unwrap();
    assert!(
        matches!(&pane.status, PreviewStatus::Ready(ready) if matches!(&ready.body, PreviewBody::Text { text, .. } if text.contains("Csv"))),
        "{:?}",
        pane.status
    );

    // The HTML report of a cloud run, placed natively, hidden under a modal and restored.
    let report_ref = PreviewResourceRef::RunArtifact {
        job_id: id(CloudJobId::new("job_t22")),
        artifact_id: id(ArtifactId::new("art_job_t22_0_12121212")),
    };
    let html = previews.serve_artifact(&report_ref, "report.html", b"<h1>report</h1>", first_epoch);
    host_of(&rt).open_preview(window, report_ref.clone()).unwrap();
    deliver(host_of(&rt), &html);
    let bounds = NativeBounds { x: 640, y: 48, width: 480, height: 600 };
    let placed = host_of(&rt)
        .preview_command(PreviewCommand::PlaceNative { window, mode: Surface::Workspace.mode(), bounds })
        .unwrap();
    let shown = placed.effects.iter().find_map(|effect| match effect {
        Effect::ShowNative { placement, .. } => Some(placement.clone()),
        _ => None,
    });
    let placement = shown.unwrap();
    assert_eq!(placement.profile, WebSurfaceProfile::HtmlPreviewSandbox);
    let focus = id(A11yNodeKey::new("workspace/preview-surface"));
    let modal = PreviewCommand::OpenOverlay { window, overlay: OverlayKind::Modal, focus: Some(focus.clone()) };
    assert_eq!(host_of(&rt).preview_command(modal).unwrap().effects, [Effect::HideNative { window }]);
    let closed =
        host_of(&rt).preview_command(PreviewCommand::CloseOverlay { window, overlay: OverlayKind::Modal }).unwrap();
    assert!(closed.effects.contains(&Effect::ShowNative { window, placement }), "{:?}", closed.effects);
    assert_eq!(closed.restore_focus, Some(focus));

    // A pending approval of the first account, then an account switch: the artifact is
    // re-authorised under the new epoch and refused, and the approval is withdrawn.
    host_of(&rt)
        .approval_asked(
            id(ApprovalRequestId::new("apr_t22_late")),
            session.clone(),
            shell_facts(chat.directory.clone()),
            "运行命令：cargo build",
        )
        .unwrap();
    host_of(&rt).take_preview_effects();
    host_of(&rt).set_surface(window, Surface::Account);
    refresh(&mut rt);
    assert_eq!(host_of(&rt).take_preview_effects(), [Effect::HideNative { window }], "leaving chat mode hides it");
    world.gateway.will_grant(grant("b", Edition::Cn, None));
    browser_sign_in(&mut rt, &world.gateway, "account/switch", "code-b");
    let host = host_of(&rt);
    let second_epoch = host.account_snapshot().unwrap().epoch;
    assert!(second_epoch > first_epoch);
    let change = host.epoch_log().last().cloned().unwrap();
    assert_eq!(change.epoch, second_epoch);
    assert_eq!(change.models_epoch, second_epoch);
    assert_eq!(change.withdrawn_approvals, 1);
    assert!(change.preview_effects.is_empty(), "already hidden; nothing is shown: {:?}", change.preview_effects);
    assert!(host.pending_approvals().is_empty());
    let pane = host.preview_pane(window).unwrap();
    assert_eq!(pane.status, PreviewStatus::BlockedNotAuthorised);
    assert_eq!(pane.fence.account_epoch, second_epoch);
    assert!(pane.native.placement.is_none(), "the refused report has no native view any more");
    assert!(previews.take_asked().contains(&report_ref), "the artifact was asked about again");
    // Back in chat mode, the layout asking to place it again shows nothing.
    host.set_surface(window, Surface::Workspace);
    let again =
        host.preview_command(PreviewCommand::PlaceNative { window, mode: Surface::Workspace.mode(), bounds }).unwrap();
    assert!(again.effects.is_empty(), "{:?}", again.effects);
    assert_eq!(transport.submitted().len(), sends, "nothing was resent across the account switch");
}

/// A custom endpoint for `id`, serving one model.
fn endpoint(id: &str, base_url: &str) -> codepuppy_models::custom_providers::CustomProviderEntryV1 {
    use codepuppy_contracts::models::{ModelId, ProviderId};
    codepuppy_models::custom_providers::CustomProviderEntryV1 {
        provider_id: ProviderId::new(id).unwrap(),
        display_name: format!("{id} endpoint"),
        protocol: codepuppy_models::catalog_wire::ProviderProtocol::OpenAiCompatible,
        base_url: base_url.to_owned(),
        models: vec![codepuppy_models::custom_providers::CustomModelEntryV1 {
            id: ModelId::new("m1").unwrap(),
            image_input: false,
        }],
        enabled: true,
        has_credential: false,
    }
}

#[test]
fn custom_endpoints_are_saved_read_back_at_start_and_the_chosen_reasoning_variant_is_sent() {
    use codepuppy_contracts::models::{ModelId, ProviderId, ReasoningVariantId};
    use codepuppy_models::custom_providers::CustomProviderEdit;
    use feature_models::PickerAction;
    let root = TempRoot::new("t22-custom", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    write_engine_models(&composition, &[(PLATFORM, "fable")]);
    let transport = ScriptedTransport::new(Vec::new(), Vec::new());
    let mut world = World::new(clock());
    world.prompts = Some(transport.clone() as Arc<dyn codepuppy_session::Ports>);
    let high = ReasoningVariantId::new("high").unwrap();
    let mut config = HostConfig { locale: Locale::ZhCn, ..config(Locale::ZhCn) };
    if let Some(catalog) = config.catalog.catalog.as_mut() {
        catalog.platform_models[0].variants = vec![ReasoningVariantId::new("low").unwrap(), high.clone()];
    }
    let host = start_host(&composition, config.clone(), &world);
    let document = composition.custom_providers.path().to_path_buf();
    assert!(!document.exists(), "nothing is written before the user adds an endpoint");

    // Adding an endpoint writes the document; the models domain takes the list once it is saved.
    host.edit_custom_providers(CustomProviderEdit::Add(endpoint("acme", "https://api.acme.test/v1"))).unwrap();
    host.edit_custom_providers(CustomProviderEdit::Add(endpoint("beta", "https://beta.example.test/v1"))).unwrap();
    let saved = std::fs::read_to_string(&document).unwrap();
    assert!(saved.contains("\"acme\"") && saved.contains("https://api.acme.test/v1"), "{saved}");
    let listed = host.models_snapshot().custom_providers.unwrap();
    assert!(listed.contains(&ProviderId::new("acme").unwrap()) && listed.contains(&ProviderId::new("beta").unwrap()));
    // An endpoint on this machine is refused and writes nothing.
    let refused = host.edit_custom_providers(CustomProviderEdit::Add(endpoint("local", "https://127.0.0.1:8443/v1")));
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(std::fs::read_to_string(&document).unwrap(), saved);

    // Removing one from the picker is saved in the background; the press does not wait for it.
    let window = host.open_window(Surface::Models).window();
    host.picker_action(window, PickerAction::RemoveCustomProvider(ProviderId::new("beta").unwrap())).unwrap();
    host.flush_background();
    let saved = std::fs::read_to_string(&document).unwrap();
    assert!(saved.contains("\"acme\"") && !saved.contains("\"beta\""), "{saved}");
    drop(host);

    // The next start reads the saved endpoints into the picker.
    let host = start_host(&composition, config, &world);
    let listed = host.models_snapshot().custom_providers.unwrap();
    let ids: Vec<&str> = listed.entries().iter().map(|entry| entry.provider_id.as_str()).collect();
    assert_eq!(ids, ["acme"]);
    assert_eq!(listed.entries()[0].models[0].id, ModelId::new("m1").unwrap());

    // The reasoning variant chosen in the picker goes with the send.
    let shell = host.open_window(Surface::Conversation);
    let window = shell.window();
    let mut rt = runtime(shell, false);
    host_of(&rt).picker_action(window, PickerAction::SelectVariant(Some(high.clone()))).unwrap();
    assert_eq!(host_of(&rt).models_snapshot().variant.as_ref(), Some(&high));
    refresh(&mut rt);
    press(&mut rt, COMPOSER);
    type_text(&mut rt, "用高推理档位回答");
    press(&mut rt, "conversation/send");
    let submitted = transport.submitted();
    assert_eq!(submitted.len(), 1);
    assert_eq!(submitted[0].variant.as_ref(), Some(&high), "the validated variant is sent");

    // Links open the page they name in the ready window, with what they name selected.
    let host = host_of(&rt);
    let delivered = codepuppy_desktop::LinkOutcome::Delivered(window);
    assert_eq!(host.ingest_deep_link("codepuppy://extensions?tab=packages").unwrap(), delivered);
    assert_eq!(host.window(window).unwrap().surface, Surface::Customization);
    let (channel, selected) = host.customization_choice(window).unwrap();
    assert_eq!((channel, selected), (feature_customization::CustomizationChannel::Packages, None));
    assert_eq!(host.ingest_deep_link("codepuppy://automations?id=auto_brief").unwrap(), delivered);
    assert_eq!(host.window(window).unwrap().surface, Surface::Automations);
    assert_eq!(host.selected_automation(window).map(|id| id.as_str().to_owned()).as_deref(), Some("auto_brief"));
    assert_eq!(host.ingest_deep_link("codepuppy://chat?prompt=%E7%BB%A7%E7%BB%AD").unwrap(), delivered);
    assert_eq!(host.window(window).unwrap().surface, Surface::Conversation, "a chat link opens the chat");
    assert_eq!(host.draft(window), "继续");
}

#[test]
fn a_data_clear_rebuilds_every_domain_empty_and_nothing_held_before_it_is_written_back() {
    use codepuppy_models::custom_providers::CustomProviderEdit;
    use codepuppy_workspace::{ClearLevel, ClearPhase, ClearSubsystem};
    let root = TempRoot::new("t22-clear", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    write_engine_models(&composition, &[(PLATFORM, "fable")]);
    let transport = ScriptedTransport::new(Vec::new(), Vec::new());
    let mut world = World::new(clock());
    world.prompts = Some(transport.clone() as Arc<dyn codepuppy_session::Ports>);
    world.replies = Some(RecordingReplies::new(&composition));
    let host = start_host(&composition, config(Locale::ZhCn), &world);
    let shell = host.open_window(Surface::Conversation);
    let window = shell.window();
    let mut rt = runtime(shell, false);

    // Before the clear: a saved endpoint, a started chat with a typed draft and a waiting approval.
    host_of(&rt).edit_custom_providers(CustomProviderEdit::Add(endpoint("acme", "https://api.acme.test/v1"))).unwrap();
    press(&mut rt, COMPOSER);
    type_text(&mut rt, "第一条");
    press(&mut rt, "conversation/send");
    let host = host_of(&rt);
    let session = host.chat(window).unwrap().session.expect("the first send started a session");
    let chat = host.chat(window).unwrap();
    host.approval_asked(id(ApprovalRequestId::new("apr_clear")), session, shell_facts(chat.directory), "运行命令")
        .unwrap();
    press(&mut rt, COMPOSER);
    type_text(&mut rt, "没发出去的草稿");
    let host = host_of(&rt);
    let gone = model_key(codepuppy_contracts::models::ModelSource::Custom, "gone", "m1");
    host.picker_action(window, feature_models::PickerAction::Select(gone)).unwrap();
    assert_eq!(host.pending_approvals().len(), 1);
    assert!(host.models_snapshot().custom_providers.is_some());

    let generation = host.begin_clear(ClearLevel::Data, 5_000).unwrap();
    host.report_clear(generation, ClearSubsystem::EngineSidecars, true).unwrap();
    host.report_clear(generation, ClearSubsystem::PackageStore, true).unwrap();
    let done = host.complete_clear(generation).unwrap();
    assert!(matches!(done, ClearPhase::Completed { level: ClearLevel::Data, .. }), "{done:?}");
    host.flush_background();

    // Every domain starts again from the empty data root.
    assert!(host.pending_approvals().is_empty() && host.permissions_snapshot().receipts.is_empty());
    assert_eq!(host.models_snapshot().custom_providers, None, "no endpoint survives the clear");
    assert_eq!(host.chat(window).unwrap().session, None, "the window is back on a new chat");
    let sessions = host.session_snapshot();
    assert!(sessions.drafts.is_empty() && sessions.timelines.is_empty() && sessions.submissions.is_empty());
    assert_eq!(host.draft(window), "");
    assert!(host.automation_snapshot().is_none_or(|snapshot| snapshot.runs.is_empty()));
    assert_eq!(host.pending_background_jobs(), 0);
    refresh(&mut rt);
    host_of(&rt).flush_background();
    assert_eq!(std::fs::read_dir(&root.path).unwrap().count(), 0, "nothing held before the clear is written back");

    // The model the window had picked went too: once the engine is back, the window is where one that
    // never picked anything is.
    write_engine_models(&composition, &[(BYOK, "deepseek-chat")]);
    host_of(&rt).refresh_models().unwrap();
    refresh(&mut rt);
    let host = host_of(&rt);
    let fresh = runtime(host.open_window(Surface::Conversation), false).state.window();
    assert_eq!(host.presented(window).unwrap().status, host.presented(fresh).unwrap().status);
}

#[test]
fn a_workspace_file_is_read_from_the_workspace_itself_off_the_frame_and_never_once_it_was_swapped() {
    let root = TempRoot::new("t22-local-read", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let workspace_root = TempRoot::new("t22-local-workspace", BuildChannel::Dev);
    std::fs::create_dir_all(workspace_root.path.join("src")).unwrap();
    let text = "pub fn report() -> Csv {}\n".repeat(4_000);
    std::fs::write(workspace_root.path.join("src/report.rs"), &text).unwrap();
    let real = std::fs::canonicalize(&workspace_root.path).unwrap().to_string_lossy().into_owned();
    let directory = codepuppy_contracts::entities::CanonicalDirectory::new(real).unwrap();
    // No preview adapter is given: the production authority confines reads to the open workspace.
    let world = World::new(clock());
    let config = HostConfig { workspace: Some(directory), ..config(Locale::ZhCn) };
    let host = start_host(&composition, config, &world);
    let window = host.open_window(Surface::Workspace).window();
    let chat = host.chat(window).unwrap();
    let file = PreviewResourceRef::WorkspaceFile {
        workspace_id: chat.workspace.clone(),
        relative_path: "src/report.rs".into(),
    };

    host.open_preview(window, file.clone()).unwrap();
    assert!(
        !host.take_preview_effects().iter().any(|effect| matches!(effect, Effect::Fetch { .. })),
        "the host reads the file itself; no read is left for another adapter"
    );
    host.flush_background();
    let pane = host.preview_pane(window).unwrap();
    assert!(
        matches!(&pane.status, PreviewStatus::Ready(ready) if matches!(&ready.body, PreviewBody::Text { text: shown, .. } if shown == &text)),
        "{:?}",
        pane.status
    );

    // The file is replaced by a folder of the same name: opening it again reads nothing.
    std::fs::remove_file(workspace_root.path.join("src/report.rs")).unwrap();
    std::fs::create_dir(workspace_root.path.join("src/report.rs")).unwrap();
    let opened = host.open_preview(window, file);
    host.flush_background();
    let pane = host.preview_pane(window).unwrap();
    assert!(
        opened.is_err() || !matches!(pane.status, PreviewStatus::Ready(_)),
        "a swapped file shows nothing: {opened:?} {:?}",
        pane.status
    );
}
