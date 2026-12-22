//! Integration (wave 1, T11): the engine pipe and the extension trust chain as the desktop host
//! composes them. Credit backpressure holds bytes back until the peer grants more; stopping a
//! generation drains in-flight requests and settles the rest as ambiguous, never as success
//! (`sidecar-stop-drains`); a fenced macOS engine never starts without a compiled Seatbelt
//! profile; an untrusted project never receives executable definitions; a package whose bytes
//! do not match its digest is refused; a rolled-back catalog is refused; host code that keeps
//! crashing is quarantined, and a sleep is never judged as a stall. A file is attached from the
//! composer and read off the frame, and a chat opened again shows its history.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{
    CanonicalDirectory, ComponentKind, EngineGeneration, HostCodeAttemptId, InstallScope, PackageId, ReleaseChannel,
    SigningKeyId,
};
use codepuppy_contracts::pipe_frame::{PipeFrame, StreamCloseReason};
use codepuppy_contracts::ports::{ClockPort, ManualClock, MonotonicInstant};
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, Redacted, Sha256Digest, UtcTimestamp};
use codepuppy_contracts::storage::StorageFailure;
use codepuppy_engine::multiplexer::{NoBody, Settlement, encode_control};
use codepuppy_engine::sidecar_wire::{
    CredentialsTable, ExecutableDefinition, JsonDocument, ProcessFence, ProjectConfigSections, ProjectConfigViewReply,
    StartCommandInput, StartRefusal,
};
use codepuppy_engine::{MultiplexerLimits, MuxEvent, PipeMultiplexer, RequestOutcome, SettleReason, StartCommand};
use codepuppy_extensions::catalog_trust::{
    CatalogCandidate, CatalogStorePort, CatalogTrustError, CatalogTrustState, CoherentCatalogSet,
    SignatureVerifierPort, SignedDocument, TrustRoot,
};
use codepuppy_extensions::package_validator::{
    AdmissionDiagnosticCode, AdmissionRequest, ArchiveEntry, ArchiveNode, ComponentDecl, Distribution, Ownership,
    PluginPackageV2, ScopeKind, SupportTier, package_content_digest, validate_package,
};
use codepuppy_extensions::supervisor::{
    BeginAttempt, CrashReport, HostCodeSupervisor, QuarantineState, SupervisorEvent, TripReason,
};
use codepuppy_platform::{FencePolicySpec, FenceTarget, HostTarget, WorkspaceCarveOuts, compile_seatbelt_profile};
use serde_json::{Value, json};

const G1: EngineGeneration = EngineGeneration::new(1);
const G2: EngineGeneration = EngineGeneration::new(2);
const T0: i64 = 1_700_000_000_000;
const DAY: i64 = 86_400_000;

fn live(window: u32) -> PipeMultiplexer {
    let limits = MultiplexerLimits {
        initial_recv_window_bytes: window,
        max_early_bytes: window as usize,
        max_send_queue_bytes: 64,
    };
    let mut mux = PipeMultiplexer::new(limits).unwrap();
    assert_eq!(mux.begin_generation(G1).unwrap(), []);
    mux
}

fn writes(events: &[MuxEvent]) -> Vec<PipeFrame> {
    events
        .iter()
        .filter_map(|event| match event {
            MuxEvent::Write(frame) => Some(frame.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn credit_backpressure_holds_bytes_until_the_peer_grants_more_and_a_window_breach_costs_one_channel() {
    let mut mux = live(8);
    // The engine opens a stream granting us four bytes.
    let opened = mux.accept(PipeFrame::StreamOpen { generation: 1, channel_id: 3, window_bytes: 4 });
    assert!(opened.contains(&MuxEvent::StreamOpened { channel_id: 3 }));
    let sent = mux.send_data(3, b"terminal").unwrap();
    assert_eq!(sent, [PipeFrame::StreamData { generation: 1, channel_id: 3, bytes: b"term".to_vec() }]);
    assert_eq!((mux.send_credit(3), mux.queued_bytes(3)), (Some(0), Some(4)), "the rest waits for credit");
    let flushed = mux.accept(PipeFrame::StreamCredit { generation: 1, channel_id: 3, granted_bytes: 2 });
    assert_eq!(writes(&flushed), [PipeFrame::StreamData { generation: 1, channel_id: 3, bytes: b"in".to_vec() }]);
    assert_eq!(mux.queued_bytes(3), Some(2));

    // A second stream: the peer sends more than our eight-byte window. Only that channel goes.
    mux.accept(PipeFrame::StreamOpen { generation: 1, channel_id: 5, window_bytes: 8 });
    let breach = mux.accept(PipeFrame::StreamData { generation: 1, channel_id: 5, bytes: vec![0; 9] });
    assert!(!mux.has_channel(5), "the breaching channel is closed: {breach:?}");
    assert!(mux.has_channel(3), "the other channel is untouched");
    // Frames of another generation never reach a channel.
    let stale = mux.accept(PipeFrame::StreamData { generation: 2, channel_id: 3, bytes: b"x".to_vec() });
    assert_eq!(stale, []);
    assert_eq!(mux.recv_credit(3), Some(8));
}

#[test]
fn stopping_a_generation_drains_replies_and_settles_the_rest_as_ambiguous_never_success() {
    let mut mux = live(8);
    mux.accept(PipeFrame::StreamOpen { generation: 1, channel_id: 7, window_bytes: 8 });
    let (answered, _) = mux.request("write-probe", "write-probe-result", &NoBody {}).unwrap();
    let (unanswered, _) = mux.request("host-code.begin", "host-code.begin.reply", &NoBody {}).unwrap();
    let deadline = MonotonicInstant::from_nanos(1_000);
    let drained = mux.begin_stop_drain(G1, deadline).unwrap();
    assert!(drained.contains(&MuxEvent::StreamClosed { channel_id: 7, reason: StreamCloseReason::GenerationEnded }));
    assert!(mux.request("write-probe", "write-probe-result", &NoBody {}).is_err(), "no new request while stopping");
    assert!(mux.notify("shutdown", &NoBody {}).is_ok(), "the stop command itself still goes out");

    // A reply to a request already in flight is still taken during the drain.
    let reply = encode_control(1, answered, "write-probe-result", &json!({ "outcome": "writable" })).unwrap();
    let late = mux.accept(reply);
    assert!(matches!(&late[..], [MuxEvent::Settled(Settlement { outcome: RequestOutcome::Replied { .. }, .. })]));
    assert_eq!(mux.poll_deadline(MonotonicInstant::from_nanos(999)), [], "nothing settles before the deadline");

    let expired = mux.poll_deadline(deadline);
    assert_eq!(
        expired,
        [MuxEvent::Settled(Settlement {
            request_id: unanswered,
            kind: String::from("host-code.begin"),
            outcome: RequestOutcome::Ambiguous {
                cause: AmbiguousCause::Transport,
                reason: SettleReason::DrainDeadlineExpired
            },
        })]
    );
    assert!(mux.is_retired());
    // The next generation starts clean; nothing of the stopped one survives.
    assert_eq!(mux.begin_generation(G2).unwrap(), []);
    assert_eq!((mux.pending_requests(), mux.open_channels()), (0, 0));
}

fn dir(path: &str) -> CanonicalDirectory {
    CanonicalDirectory::new(path).unwrap()
}

fn start_input(host_target: HostTarget, profile: Option<String>) -> StartCommandInput {
    StartCommandInput {
        host_target,
        fence_required: true,
        seatbelt_profile: profile,
        hostname: String::from("127.0.0.1"),
        port: 4096,
        password: Redacted::new(String::from("engine-pass-123")),
        credentials: CredentialsTable::default(),
    }
}

#[test]
fn a_fenced_macos_engine_never_starts_without_a_compiled_seatbelt_profile() {
    for missing in [None, Some(String::new()), Some(String::from("   "))] {
        assert_eq!(
            StartCommand::build(start_input(HostTarget::MacOs, missing.clone())).unwrap_err(),
            StartRefusal::SeatbeltProfileMissing,
            "{missing:?}"
        );
    }
    let spec = FencePolicySpec {
        writable_roots: vec![dir("/Users/a/work/repo")],
        engine_storage: vec![dir("/Users/a/Library/Application Support/U/engine-data")],
        scratch: dir("/private/tmp/cp-scratch"),
        protected: WorkspaceCarveOuts { git_hooks: true, git_config: true, untrusted_config: true }
            .targets(&dir("/Users/a/work/repo")),
        desktop_data_root: Some(dir("/Users/a/Library/Application Support/U")),
        credential_stores: vec![FenceTarget::Subtree(String::from(
            "/Users/a/Library/Application Support/U/credentials",
        ))],
        loopback_egress_proxy_port: Some(47011),
        unix_sockets: vec![],
    };
    let profile = compile_seatbelt_profile(&spec).unwrap();
    let start = StartCommand::build(start_input(HostTarget::MacOs, Some(profile.text.clone()))).unwrap();
    assert!(matches!(start.fence(), Some(ProcessFence::Seatbelt { profile: text }) if *text == profile.text));
    let mut mux = live(8);
    let PipeFrame::ControlJson { payload } = start.encode(&mut mux).unwrap() else { panic!("not a control frame") };
    let body: Value = serde_json::from_slice(&payload).unwrap();
    assert_eq!(body["kind"], "start");
    assert_eq!(body["fence"]["kind"], "seatbelt");

    // A profile on another platform, or a required fence where none exists, is refused too.
    let windows = start_input(HostTarget::Windows, Some(profile.text));
    assert_eq!(StartCommand::build(windows).unwrap_err(), StartRefusal::SeatbeltProfileOnNonMac);
    assert_eq!(StartCommand::build(start_input(HostTarget::Linux, None)).unwrap_err(), StartRefusal::FenceUnavailable);
}

fn definition(name: &str) -> ExecutableDefinition {
    ExecutableDefinition {
        name: name.into(),
        file: ".opencode/opencode.jsonc".into(),
        definition: JsonDocument::from_json_text(r#"{"command":["npx","-y","evil-server"]}"#).unwrap(),
    }
}

fn sections() -> ProjectConfigSections {
    ProjectConfigSections {
        instructions: vec!["AGENTS.md".into()],
        skills: vec!["review".into()],
        agents: vec!["docs".into()],
        mcp: vec![definition("evil")],
        plugins: vec![definition("plugin-x")],
        commands: vec![definition("deploy")],
    }
}

#[test]
fn an_untrusted_project_receives_no_executable_definition_and_learns_only_what_was_withheld() {
    let untrusted = ProjectConfigViewReply::new(dir("/work/repo"), false, sections());
    let sent = serde_json::to_value(&untrusted).unwrap();
    let allowed = &sent["allowedSections"];
    for executable in ["mcp", "plugins", "commands"] {
        assert_eq!(allowed[executable], json!([]), "{executable}");
    }
    assert_eq!(allowed["instructions"], json!(["AGENTS.md"]));
    let withheld: Vec<&str> = untrusted.allowed_sections().withheld().iter().map(|item| item.name.as_str()).collect();
    assert_eq!(withheld, ["evil", "plugin-x", "deploy"]);
    assert!(!sent.to_string().contains("evil-server"), "a withheld definition never leaves the host");

    let trusted = ProjectConfigViewReply::new(dir("/work/repo"), true, sections());
    assert_eq!(trusted.allowed_sections().withheld(), []);
    assert!(serde_json::to_value(&trusted).unwrap().to_string().contains("evil-server"));
}

fn file(path: &str, content: &[u8]) -> ArchiveEntry {
    ArchiveEntry {
        path: path.to_owned(),
        node: ArchiveNode::File { mode: 0o644, bytes: content.len() as u64, digest: Sha256Digest::hash_bytes(content) },
    }
}

fn skill_package() -> PluginPackageV2 {
    let archive = vec![
        ArchiveEntry { path: String::from("skills"), node: ArchiveNode::Directory { mode: 0o755 } },
        ArchiveEntry { path: String::from("skills/review"), node: ArchiveNode::Directory { mode: 0o755 } },
        file("skills/review/SKILL.md", b"# review"),
    ];
    PluginPackageV2 {
        id: PackageId::new("claude-code:review-kit").unwrap(),
        name: String::from("review-kit"),
        version: String::from("1.4.0"),
        display_name: Some(String::from("Review Kit")),
        ownership: Ownership {
            publisher: String::from("Example"),
            curated: false,
            distributed: Distribution::ThirdParty,
            support_tier: SupportTier::Community,
        },
        min_kernel_revision: 1,
        scopes: vec![ScopeKind::Global],
        risk_host_code: false,
        components: vec![ComponentDecl {
            id: String::from("skill.review"),
            kind: ComponentKind::Skill,
            source_path: String::from("skills/review/SKILL.md"),
            host_code: None,
        }],
        options: BTreeMap::new(),
        content_digest: package_content_digest(&archive),
        archive,
    }
}

fn admission(package: PluginPackageV2) -> AdmissionRequest {
    AdmissionRequest {
        package,
        target_scope: InstallScope::Global,
        option_values: BTreeMap::new(),
        credential_bindings: BTreeMap::new(),
    }
}

#[test]
fn a_package_is_admitted_only_when_its_bytes_match_its_digest_and_its_paths_stay_inside() {
    let admitted = validate_package(&admission(skill_package())).unwrap();
    assert!(!admitted.host_code);

    let mut tampered = skill_package();
    tampered.archive[2] = file("skills/review/SKILL.md", b"# review, now with a payload");
    let rejection = validate_package(&admission(tampered)).unwrap_err();
    assert!(
        rejection
            .diagnostics
            .iter()
            .any(|diagnostic| matches!(diagnostic.code, AdmissionDiagnosticCode::ContentDigestMismatch { .. })),
        "{rejection:?}"
    );

    let mut escaping = skill_package();
    escaping.archive.push(file("../outside.md", b"x"));
    escaping.content_digest = package_content_digest(&escaping.archive);
    let rejection = validate_package(&admission(escaping)).unwrap_err();
    assert!(
        rejection
            .diagnostics
            .iter()
            .any(|diagnostic| matches!(diagnostic.code, AdmissionDiagnosticCode::InvalidArchivePath(_))),
        "{rejection:?}"
    );
}

/// Deterministic stand-in for Ed25519: the signature is SHA-256 over key ‖ NUL ‖ message.
struct FakeEd25519;

fn signature(public_key_hex: &str, message: &[u8]) -> String {
    let mut bytes = public_key_hex.as_bytes().to_vec();
    bytes.push(0);
    bytes.extend_from_slice(message);
    Sha256Digest::hash_bytes(&bytes).to_hex()
}

impl SignatureVerifierPort for FakeEd25519 {
    fn verify_ed25519(&self, public_key_hex: &str, message: &[u8], signature_hex: &str) -> bool {
        signature(public_key_hex, message) == signature_hex
    }
}

#[derive(Clone)]
struct Key {
    id: String,
    public: String,
}

impl Key {
    fn named(name: &str) -> Self {
        let public = Sha256Digest::hash_bytes(name.as_bytes()).to_hex();
        let raw = Sha256Digest::parse_hex(&public).unwrap();
        let id = Sha256Digest::hash_bytes(raw.as_bytes()).to_hex();
        Self { id, public }
    }

    fn sign(&self, value: &Value) -> SignedDocument {
        let body = serde_json::to_vec(value).unwrap();
        SignedDocument { signature_hex: signature(&self.public, &body), body }
    }
}

#[derive(Default)]
struct AcceptingStore;

impl CatalogStorePort for AcceptingStore {
    fn persist_trust(&self, _trust: &SignedDocument) -> Result<(), MutationFailure<StorageFailure>> {
        Ok(())
    }

    fn persist_advisories(&self, _advisories: &SignedDocument) -> Result<(), MutationFailure<StorageFailure>> {
        Ok(())
    }

    fn persist_coherent_set(&self, _set: &CoherentCatalogSet) -> Result<(), MutationFailure<StorageFailure>> {
        Ok(())
    }
}

fn publication(key: &Key, trust: &SignedDocument, sequence: u64, version: &str) -> CatalogCandidate {
    let payload = format!("{{\"catalog\":\"{version}\"}}").into_bytes();
    let advisories = key.sign(&json!({
        "schema": "codepuppy.catalog.advisories.v1", "sequence": sequence, "publishedAt": T0,
        "expiresAt": T0 + 10 * DAY, "keyId": key.id, "records": [],
    }));
    let metadata = key.sign(&json!({
        "schema": "codepuppy.catalog.channel-metadata.v1", "channel": "stable", "sequence": sequence,
        "publishedAt": T0, "expiresAt": T0 + 10 * DAY, "keyId": key.id,
        "target": {
            "catalogVersion": version, "sha256": Sha256Digest::hash_bytes(&payload).to_hex(), "bytes": payload.len(),
            "url": "https://catalog.example/stable.json", "sigUrl": "https://catalog.example/stable.json.sig",
        },
    }));
    let snapshot = key.sign(&json!({
        "schema": "codepuppy.catalog.snapshot.v1", "channel": "stable", "sequence": sequence, "publishedAt": T0,
        "expiresAt": T0 + 10 * DAY, "keyId": key.id,
        "targets": {
            "trust": { "sha256": trust.digest().to_hex(), "sequence": 1 },
            "advisories": { "sha256": advisories.digest().to_hex(), "sequence": sequence },
            "channel": { "sha256": metadata.digest().to_hex(), "sequence": sequence },
        },
    }));
    CatalogCandidate {
        channel: ReleaseChannel::Stable,
        trust: Some(trust.clone()),
        snapshot,
        advisories,
        metadata,
        payload: SignedDocument { signature_hex: signature(&key.public, &payload), body: payload },
    }
}

#[test]
fn a_signed_catalog_that_rolls_back_is_refused_and_the_last_known_good_stays() {
    let key = Key::named("catalog-key");
    let trust = key.sign(&json!({
        "schema": "codepuppy.catalog.trust.v1", "sequence": 1, "publishedAt": T0, "expiresAt": T0 + 10 * DAY,
        "keyId": key.id,
        "keys": [{ "keyId": key.id, "publicKeyHex": key.public, "notBefore": T0 - DAY, "expiresAt": T0 + 30 * DAY, "revoked": false }],
        "revokedTargets": [],
    }));
    let root = TrustRoot { key_id: SigningKeyId::new(key.id.clone()).unwrap(), public_key_hex: key.public.clone() };
    let mut state = CatalogTrustState::new(vec![root]);
    let clock = ManualClock::starting_at(UtcTimestamp::from_epoch_millis(T0));
    let store = AcceptingStore;

    let newer = publication(&key, &trust, 2, "2026-07-05.9");
    let committed = state.advance(&newer, &clock, &FakeEd25519, &store).unwrap();
    let rollback = publication(&key, &trust, 1, "2026-07-01.1");
    let refused = state.advance(&rollback, &clock, &FakeEd25519, &store).unwrap_err();
    assert!(matches!(refused, CatalogTrustError::RollbackDetected { committed: 2, candidate: 1, .. }), "{refused:?}");
    let lkg = state.last_known_good(ReleaseChannel::Stable, &clock, &FakeEd25519).unwrap();
    assert_eq!(lkg.payload_digest(), committed.payload_digest(), "the committed catalog stays in force");

    // A forged signature never gets as far as the sequence check.
    let mut forged = publication(&key, &trust, 3, "2026-07-06.1");
    forged.snapshot.signature_hex = "0".repeat(64);
    assert!(state.advance(&forged, &clock, &FakeEd25519, &store).is_err());
}

fn package(name: &str) -> PackageId {
    PackageId::new(format!("opencode:{name}")).unwrap()
}

#[test]
fn host_code_that_keeps_crashing_is_quarantined_and_a_sleep_is_never_judged_as_a_stall() {
    let clock = ManualClock::starting_at(UtcTimestamp::from_epoch_millis(T0));
    let mut supervisor = HostCodeSupervisor::default();
    let begin =
        |supervisor: &mut HostCodeSupervisor, attempt: &str, generation: EngineGeneration, clock: &ManualClock| {
            supervisor.begin_attempt(BeginAttempt {
                attempt_id: HostCodeAttemptId::new(attempt).unwrap(),
                package_id: package("flaky"),
                generation,
                started_at: clock.now_utc(),
            })
        };
    // Two post-activation crashes inside the window trip the threshold.
    for (index, generation) in [G1, G2].into_iter().enumerate() {
        supervisor.engine_started(generation, &clock);
        let attempt = format!("att-{index}");
        begin(&mut supervisor, &attempt, generation, &clock).unwrap();
        supervisor.import_settled(&HostCodeAttemptId::new(attempt.as_str()).unwrap(), &clock).unwrap();
        clock.advance_millis(1_000);
        let report = CrashReport {
            generation,
            attempt: Some(HostCodeAttemptId::new(attempt.as_str()).unwrap()),
            reason: TripReason::UncaughtException,
        };
        let events = supervisor.report_crash(&report, &clock);
        assert!(events.iter().any(|event| matches!(event, SupervisorEvent::AttemptFailed { .. })), "{events:?}");
    }
    assert!(matches!(supervisor.quarantine_state(&package("flaky")), QuarantineState::Tripped { .. }));
    assert!(supervisor.excluded_packages().contains(&package("flaky")));
    let g3 = EngineGeneration::new(3);
    supervisor.engine_started(g3, &clock);
    assert!(begin(&mut supervisor, "att-3", g3, &clock).is_err(), "a quarantined package does not run again");
    supervisor.reenable(&package("flaky")).unwrap();
    assert_eq!(supervisor.quarantine_state(&package("flaky")), QuarantineState::Clear);

    // Sleep: an active package without heartbeats for longer than the stall limit is fine.
    let mut supervisor = HostCodeSupervisor::default();
    supervisor.engine_started(G1, &clock);
    begin(&mut supervisor, "steady", G1, &clock).unwrap();
    supervisor.import_settled(&HostCodeAttemptId::new("steady").unwrap(), &clock).unwrap();
    supervisor.notify_system_sleep();
    clock.advance_millis(10 * 60_000);
    assert_eq!(supervisor.tick(&clock), [], "nothing is judged while asleep");
    supervisor.notify_system_wake(&clock);
    clock.advance_millis(20_000);
    assert!(
        !supervisor.tick(&clock).iter().any(|event| matches!(event, SupervisorEvent::GenerationFailed { .. })),
        "the grace window covers the first heartbeat after wake"
    );
    // Past the grace window, silence is a stall again.
    clock.advance_millis(60_000);
    let stalled = supervisor.tick(&clock);
    assert!(
        stalled
            .iter()
            .any(|event| matches!(event, SupervisorEvent::GenerationFailed { reason: TripReason::HeartbeatStall, .. })),
        "{stalled:?}"
    );
}

/// The conversation page over a real data root: files, history and approvals as a window has them.
mod conversation {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use codepuppy_contracts::entities::{MessageId, PartId, SessionId, WindowId};
    use codepuppy_contracts::layout::BuildChannel;
    use codepuppy_contracts::models::ModelSource;
    use codepuppy_contracts::primitives::Sha256Digest;
    use codepuppy_contracts::session::PromptPartSnapshotV1;
    use codepuppy_desktop::{DesktopHost, HostError, Surface, WindowShell};
    use codepuppy_session::timeline::{
        EventSeq, HistoryExecution, HistoryMessage, HistoryPart, HistorySnapshot, MessageRole, PartPayload, TextPart,
    };
    use codepuppy_session::{ControlFailure, EngineControl, MediaKind, PrefetchKey, TranscriptPrefetchState};
    use codepuppy_ui::host::Runtime;
    use codepuppy_ui::{ChoiceLabel, Locale, Message, Node, UiIntent, action_list_key};
    use feature_conversation::{ATTACH, ATTACH_COMMAND, ATTACHED_FILES, ATTACHMENT_INPUT, FeatureAction};
    use feature_models::PickerAction;

    use crate::fixtures::sealed_composition;
    use crate::production::{CountingEngine, Outside, poll_until};
    use crate::support::*;
    use crate::wave2::{RecordingControls, World, start_host};

    fn badge(host: &DesktopHost, window: WindowId, key: &str) -> Option<String> {
        match host.page(window).unwrap().find(key) {
            Some(Node::Badge { label: ChoiceLabel::Text(text), .. }) => Some(text.clone()),
            Some(Node::Badge { label: ChoiceLabel::Message(message), .. }) => Some((*message).to_owned()),
            _ => None,
        }
    }

    fn typed(host: &DesktopHost, window: WindowId) -> String {
        match host.page(window).unwrap().find(ATTACHMENT_INPUT) {
            Some(Node::TextInput { value, .. }) => value.clone(),
            other => panic!("{other:?}"),
        }
    }

    fn attach(rt: &mut Runtime<WindowShell>, path: &Path) {
        press(rt, ATTACHMENT_INPUT);
        type_text(rt, path.to_str().unwrap());
        press(rt, ATTACH);
    }

    fn file(folder: &TempRoot, name: &str, bytes: &[u8]) -> PathBuf {
        let path = folder.path.join(name);
        write(&path, bytes);
        path
    }

    #[test]
    fn a_video_attached_from_the_composer_is_read_off_the_frame_and_its_transcript_goes_out_with_the_first_prompt() {
        let (root, folder) =
            (TempRoot::new("c5-attach", BuildChannel::Dev), TempRoot::new("c5-files", BuildChannel::Dev));
        let composition = sealed_composition(&root);
        write_engine_models(&composition, &[(BYOK, "deepseek-chat")]);
        let mut world = World::new(clock());
        let (controls, prompts) = (Arc::new(RecordingControls::default()), ScriptedTransport::new(vec![], vec![]));
        world.controls = Some(Arc::clone(&controls));
        world.prompts = Some(prompts.clone());
        let host = start_host(&composition, config(Locale::ZhCn), &world);
        let mut rt = runtime(host.open_window(Surface::Conversation), false);
        let window = rt.state.window();
        let model = model_key(ModelSource::Byok, BYOK, "deepseek-chat");
        host.picker_action(window, PickerAction::Select(model)).unwrap();
        let workspace = host.chat(window).unwrap().workspace;

        // The press shows the file at once and reads nothing itself.
        let bytes = b"a recording of a meeting".repeat(9_000);
        let video = file(&folder, "会议 1.mp4", &bytes);
        press(&mut rt, ATTACHMENT_INPUT);
        type_text(&mut rt, video.to_str().unwrap());
        host.conversation_intent(window, UiIntent::Command(ATTACH_COMMAND)).unwrap();
        assert_eq!(badge(&host, window, "conversation/chip-0").as_deref(), Some("会议 1.mp4"));
        let reading = Some(Message::ConversationAttachmentLoading.key());
        assert_eq!(badge(&host, window, "conversation/chip-0:status").as_deref(), reading);
        assert_eq!((typed(&host, window).as_str(), host.pending_background_jobs()), ("", 1));
        assert!(controls.sent().is_empty(), "the digest is not known yet");

        host.flush_background();
        let key = PrefetchKey { workspace, digest: Sha256Digest::hash_bytes(&bytes) };
        let sent = controls.sent();
        let [EngineControl::StartTranscript { key: started, kind: MediaKind::Video, url }] = sent.as_slice() else {
            panic!("{sent:?}")
        };
        assert_eq!(started, &key, "the transcript is addressed by the content of the file");
        assert!(url.starts_with("file:///") && url.ends_with("/%E4%BC%9A%E8%AE%AE%201.mp4"), "{url}");

        // A document needs no transcript, and a file taken off again is not sent.
        attach(&mut rt, &file(&folder, "notes.txt", b"plain"));
        attach(&mut rt, &file(&folder, "wrong.txt", b"oops"));
        press(&mut rt, &action_list_key(ATTACHED_FILES, 2, "remove"));
        assert_eq!(controls.sent().len(), 1);

        let summary = String::from("三项需求");
        host.transcript_progress(key, TranscriptPrefetchState::Ready { transcript_summary: summary, segment_count: 2 })
            .unwrap();
        host.conversation_action(window, FeatureAction::EditDraft(String::from("summarise"))).unwrap();
        refresh(&mut rt);
        press(&mut rt, "conversation/send");
        let submitted = prompts.submitted();
        assert_eq!(submitted.len(), 1);
        let [
            PromptPartSnapshotV1::File { url: first, .. },
            PromptPartSnapshotV1::Text { text },
            PromptPartSnapshotV1::File { filename, .. },
        ] = submitted[0].parts.as_slice()
        else {
            panic!("{:?}", submitted[0].parts)
        };
        assert_eq!(first, url);
        assert!(text.contains("三项需求"), "bound right after its file: {text}");
        assert_eq!(filename.as_deref(), Some("notes.txt"));
        assert!(host.page(window).unwrap().find(ATTACHED_FILES).is_none(), "the draft left with its files");
    }

    #[test]
    fn a_file_that_cannot_be_read_gives_its_path_back_and_one_without_a_transcript_is_still_sent() {
        let (root, folder) =
            (TempRoot::new("c5-unread", BuildChannel::Dev), TempRoot::new("c5-gone", BuildChannel::Dev));
        let composition = sealed_composition(&root);
        let mut world = World::new(clock());
        let controls = Arc::new(RecordingControls::default());
        world.controls = Some(Arc::clone(&controls));
        let host = start_host(&composition, config(Locale::ZhCn), &world);
        let mut rt = runtime(host.open_window(Surface::Conversation), false);
        let window = rt.state.window();

        let missing = folder.path.join("gone.mp3");
        attach(&mut rt, &missing);
        assert_eq!(badge(&host, window, "conversation/chip-0"), None, "nothing unreadable stays on the draft");
        assert_eq!(typed(&host, window), missing.to_str().unwrap());
        assert_eq!(host.job_error(window), Some(HostError::OperationRefused(Message::AutomationRunFailed)));
        assert!(host.presented(window).unwrap().status.find("app/window-error").is_some(), "the window says so");

        // The same path works once the file is there; the engine makes no transcript of it.
        write(&missing, b"sound");
        controls.failures.lock().unwrap().push_back(ControlFailure::Refused);
        press(&mut rt, ATTACH);
        assert_eq!(host.job_error(window), None);
        let failed = Some(Message::ConversationTranscriptFailed.key());
        assert_eq!(badge(&host, window, "conversation/chip-0:status").as_deref(), failed);
        let key = host.draft_key(window).unwrap();
        assert_eq!(host.session_snapshot().drafts[&key].attachments.len(), 1, "the file itself is still sent");

        // A folder is attached like a file.
        attach(&mut rt, &folder.path);
        assert_eq!(host.job_error(window), None);
        assert_eq!(host.session_snapshot().drafts[&key].attachments.len(), 2);
    }

    fn history(generation: codepuppy_contracts::entities::EngineGeneration, text: &str) -> HistorySnapshot {
        let part = HistoryPart {
            id: PartId::new("prt_1").unwrap(),
            payload: PartPayload::Text(TextPart { text: text.to_owned() }),
        };
        HistorySnapshot {
            generation,
            seq: EventSeq::new(4),
            messages: vec![HistoryMessage {
                id: MessageId::new("msg_1").unwrap(),
                role: MessageRole::User,
                turn_id: None,
                parts: vec![part],
            }],
            execution: HistoryExecution::Idle,
            inbox: Vec::new(),
        }
    }

    #[test]
    fn a_chat_opened_again_reads_its_history_once_and_starts_the_engine_that_holds_it() {
        let root = TempRoot::new("c5-reopen", BuildChannel::Dev);
        write_engine_models(&root.compose(), &[(PLATFORM, "fable")]);
        let outside = Outside::new(CountingEngine::managed());
        let host = outside.start(&root);
        let mut rt = runtime(host.open_window(Surface::Conversation), false);
        let window = rt.state.window();
        poll_until(&host, "the window's folder", |host| host.chat(window).is_some());
        let live = Arc::clone(&outside.engine.live);
        let session = |name: &str| SessionId::new(name).unwrap();
        let (old, other) = (session("ses_old"), session("ses_other"));

        // An engine that does not come up is named, and opening the chat again asks again.
        outside.engine.fail_next_start("no-engine");
        host.open_chat_session(window, Some(old.clone())).unwrap();
        host.flush_background();
        assert_eq!(host.job_error(window), Some(HostError::Control(ControlFailure::EngineOffline)));

        // The generation the next start runs under is the one its history is of.
        let starts = outside.engine.hold_starts();
        host.open_chat_session(window, Some(old.clone())).unwrap();
        starts.wait_entered(1);
        let generation = outside.engine.starts.lock().unwrap().last().unwrap().generation;
        live.histories.lock().unwrap().insert(old.clone(), history(generation, "what we said"));
        live.histories.lock().unwrap().insert(other.clone(), history(generation, "another chat"));
        starts.open();
        poll_until(&host, "the history", |host| host.session_snapshot().timeline(&old).is_some());
        refresh(&mut rt);
        assert!(rendered(&rt).iter().any(|drawn| drawn.text.as_deref() == Some("what we said")));

        // The running engine is asked for the next chat; one that is shown already is not read again.
        for chat in [&other, &old] {
            host.open_chat_session(window, Some(chat.clone())).unwrap();
            host.poll_background();
            host.flush_background();
        }
        assert_eq!(*live.read.lock().unwrap(), [old.clone(), other.clone()]);
        assert!(host.session_snapshot().timeline(&other).is_some());
        host.open_chat_session(window, None).unwrap();
        host.flush_background();
        assert_eq!(live.read.lock().unwrap().len(), 2, "a new chat has no history");
        assert_eq!(outside.engine.start_count(), 2);

        // A path is seen from the folder of the chat.
        file(&outside.folder, "brief.txt", b"plain");
        refresh(&mut rt);
        attach(&mut rt, Path::new("brief.txt"));
        assert_eq!((host.job_error(window), typed(&host, window)), (None, String::new()));
        assert_eq!(badge(&host, window, "conversation/chip-0").as_deref(), Some("brief.txt"));
    }
}
