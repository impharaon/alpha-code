//! Integration (wave 1, T11): the engine pipe and the extension trust chain as the desktop host
//! composes them. Credit backpressure holds bytes back until the peer grants more; stopping a
//! generation drains in-flight requests and settles the rest as ambiguous, never as success
//! (`sidecar-stop-drains`); a fenced macOS engine never starts without a compiled Seatbelt
//! profile; a package whose bytes
//! do not match its digest is refused; a rolled-back catalog is refused; host code that keeps
//! crashing is quarantined, and a sleep is never judged as a stall. A file is attached from the
//! composer and read off the frame, and a chat opened again shows its history. Two windows answer
//! one approval and only the first answer takes effect; a connection of the engine waits at the
//! loopback proxy for the same cards, and what was allowed ends the moment it is taken back. The
//! engine runs the connectors and keeps their sign-ins. Before an engine starts, its host has written
//! what it reads and tells it whom it works for.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod engine_connectors;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{
    CanonicalDirectory, ComponentKind, EngineGeneration, HostCodeAttemptId, InstallScope, PackageId, ReleaseChannel,
};
use codepuppy_contracts::pipe_frame::{PipeFrame, StreamCloseReason};
use codepuppy_contracts::ports::{ClockPort, ManualClock, MonotonicInstant};
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, Redacted, Sha256Digest, UtcTimestamp};
use codepuppy_contracts::storage::StorageFailure;
use codepuppy_engine::life::{Fact, Life, Need, Next};
use codepuppy_engine::multiplexer::{NoBody, Settlement, encode_control};
use codepuppy_engine::sidecar_wire::{CredentialsTable, ProcessFence, StartCommandInput, StartRefusal};
use codepuppy_engine::{MultiplexerLimits, MuxEvent, PipeMultiplexer, RequestOutcome, SettleReason, StartCommand};
use codepuppy_extensions::catalog_trust::{
    BUILTIN_CATALOG_KEY, CatalogCandidate, CatalogStorePort, CatalogTrustError, CatalogTrustState, CoherentCatalogSet,
    SignatureVerifierPort, SignedDocument, TrustRoot,
};
use codepuppy_extensions::encoding::format_iso_utc;
use codepuppy_extensions::key::PackageKey;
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
        free_places: Vec::new(),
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
        office_sockets: None,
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

fn iso(millis: i64) -> String {
    format_iso_utc(UtcTimestamp::from_epoch_millis(millis))
}

/// Signs `value` as the published catalog key would, for [`FakeEd25519`].
fn sign(root: &TrustRoot, value: &Value) -> SignedDocument {
    let body = serde_json::to_vec(value).unwrap();
    SignedDocument { signature_hex: signature(&root.public_key_hex, &body), body }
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

/// One publication in the format alpha-web signs (`packages/ui-mac/src/main/catalog-channels.ts`).
fn publication(root: &TrustRoot, trust: &SignedDocument, sequence: u64, version: &str) -> CatalogCandidate {
    let payload = format!("{{\"catalog\":\"{version}\"}}").into_bytes();
    let (published, expires) = (iso(T0), iso(T0 + 10 * DAY));
    let advisories = sign(
        root,
        &json!({
            "schema": "codepuppy.catalog.advisories.v1", "sequence": sequence, "publishedAt": published,
            "expires": expires, "keyId": root.key_id.as_str(), "records": [],
        }),
    );
    let metadata = sign(
        root,
        &json!({
            "schema": "codepuppy.catalog.channel-metadata.v1", "channel": "stable", "sequence": sequence,
            "publishedAt": published, "expires": expires, "keyId": root.key_id.as_str(),
            "target": {
                "catalogVersion": version, "sha256": Sha256Digest::hash_bytes(&payload).to_hex(), "bytes": payload.len(),
                "url": "https://catalog.example/stable.json", "sigUrl": "https://catalog.example/stable.json.sig",
            },
        }),
    );
    let snapshot = sign(
        root,
        &json!({
            "schema": "codepuppy.catalog.snapshot.v1", "sequence": sequence, "publishedAt": published,
            "expires": expires, "keyId": root.key_id.as_str(),
            "entries": {
                "trust": { "sha256": trust.digest().to_hex(), "sequence": 1 },
                "advisories": { "sha256": advisories.digest().to_hex(), "sequence": sequence },
                "stable": { "sha256": metadata.digest().to_hex(), "sequence": sequence },
            },
        }),
    );
    CatalogCandidate {
        channel: ReleaseChannel::Stable,
        trust: Some(trust.clone()),
        snapshot,
        advisories,
        metadata,
        payload: SignedDocument { signature_hex: signature(&root.public_key_hex, &payload), body: payload },
    }
}

#[test]
fn a_signed_catalog_that_rolls_back_is_refused_and_the_last_known_good_stays() {
    let root = TrustRoot::from_spki_base64(BUILTIN_CATALOG_KEY).unwrap();
    let trust = sign(
        &root,
        &json!({
            "schema": "codepuppy.catalog.trust.v1", "sequence": 1, "publishedAt": iso(T0), "expires": iso(T0 + 10 * DAY),
            "keyId": root.key_id.as_str(),
            "keys": [{
                "keyId": root.key_id.as_str(), "publicKey": BUILTIN_CATALOG_KEY, "status": "active",
                "notBefore": iso(T0 - DAY), "notAfter": iso(T0 + 30 * DAY),
            }],
            "revokedTargets": [],
        }),
    );
    let mut state = CatalogTrustState::new(vec![root.clone()]);
    let clock = ManualClock::starting_at(UtcTimestamp::from_epoch_millis(T0));
    let store = AcceptingStore;

    let newer = publication(&root, &trust, 2, "2026-07-05.9");
    let committed = state.advance(&newer, &clock, &FakeEd25519, &store).unwrap();
    let rollback = publication(&root, &trust, 1, "2026-07-01.1");
    let refused = state.advance(&rollback, &clock, &FakeEd25519, &store).unwrap_err();
    assert!(matches!(refused, CatalogTrustError::RollbackDetected { committed: 2, candidate: 1, .. }), "{refused:?}");
    let lkg = state.last_known_good(ReleaseChannel::Stable, &clock, &FakeEd25519).unwrap();
    assert_eq!(lkg.payload_digest(), committed.payload_digest(), "the committed catalog stays in force");

    // A forged signature never gets as far as the sequence check.
    let mut forged = publication(&root, &trust, 3, "2026-07-06.1");
    forged.snapshot.signature_hex = "0".repeat(64);
    assert!(state.advance(&forged, &clock, &FakeEd25519, &store).is_err());
}

fn package(name: &str) -> PackageKey {
    PackageKey { id: PackageId::new(format!("opencode:{name}")).unwrap(), scope: InstallScope::Global }
}

#[test]
fn host_code_that_keeps_crashing_is_quarantined_and_a_sleep_is_never_judged_as_a_stall() {
    let clock = ManualClock::starting_at(UtcTimestamp::from_epoch_millis(T0));
    let mut supervisor = HostCodeSupervisor::default();
    let begin =
        |supervisor: &mut HostCodeSupervisor, attempt: &str, generation: EngineGeneration, clock: &ManualClock| {
            supervisor.begin_attempt(BeginAttempt {
                attempt_id: HostCodeAttemptId::new(attempt).unwrap(),
                package: package("flaky"),
                generation,
                started_at: clock.now_utc(),
            })
        };
    // Two post-activation crashes inside the window trip the threshold.
    for (index, generation) in [G1, G2].into_iter().enumerate() {
        supervisor.engine_started(generation);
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
    supervisor.engine_started(g3);
    assert!(begin(&mut supervisor, "att-3", g3, &clock).is_err(), "a quarantined package does not run again");
    supervisor.reenable(&package("flaky")).unwrap();
    assert_eq!(supervisor.quarantine_state(&package("flaky")), QuarantineState::Clear);

    // Sleep: an engine with such code in it that gives no sign of life for longer than it may is fine.
    let mut life = Life::default();
    let looked = Fact::Looked { engine: G1, runs_code: Some(true) };
    for fact in [Fact::Starts(G1), Fact::Heard(G1), Fact::Started(G1), looked, Fact::Slept] {
        life.take(fact, clock.monotonic());
    }
    clock.advance_millis(10 * 60_000);
    assert_eq!(life.next(Need::Nobody, clock.monotonic()), Next::Keep, "nothing is judged while asleep");
    life.take(Fact::Woke, clock.monotonic());
    clock.advance_millis(20_000);
    let next = life.next(Need::Nobody, clock.monotonic());
    assert_eq!(next, Next::Keep, "the grace window covers the first sign of life after wake");
    // Past the grace window, silence is a stall again.
    clock.advance_millis(60_000);
    assert_eq!(life.next(Need::Nobody, clock.monotonic()), Next::Now);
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
        EventSeq, HistoryExecution, HistoryMessage, HistoryPart, HistorySnapshot, MessageFacts, MessageRole,
        PartPayload, TextPart,
    };
    use codepuppy_session::{
        ControlFailure, EngineControl, FileRefusal, MediaKind, PrefetchKey, RefusedFile, TranscriptPrefetchState,
    };
    use codepuppy_ui::components::AttachmentChip;
    use codepuppy_ui::host::Runtime;
    use codepuppy_ui::{ChoiceLabel, Locale, Message};
    use feature_conversation::{ATTACHED_FILES, FeatureAction};
    use feature_models::PickerAction;

    use crate::fixtures::sealed_composition;
    use crate::production::{CountingEngine, Outside, poll_until};
    use crate::support::*;
    use crate::wave2::{RecordingControls, World, start_host};

    /// The first file in the composer of `window`: its name, and what is said about it.
    fn chip(host: &DesktopHost, window: WindowId) -> Option<(String, Option<&'static str>)> {
        let page = host.page(window).unwrap();
        let chip = page.component::<AttachmentChip>(&format!("{ATTACHED_FILES}#0"))?;
        let said = chip.detail.as_ref().and_then(|said| match said {
            ChoiceLabel::Message(message) => Some(*message),
            ChoiceLabel::Text(_) => None,
        });
        Some((chip.name.clone(), said))
    }

    /// Drops the file at `path` on the window. It is in the composer once it is known to be no folder.
    fn attach(host: &DesktopHost, rt: &mut Runtime<WindowShell>, path: &Path) {
        rt.drop_files(vec![path.to_path_buf()], None);
        for _ in 0..2 {
            rt.frame(0.0);
            host.flush_background();
        }
        refresh(rt);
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
        refresh(&mut rt);
        host.flush_background();

        // The window shows the file at once and reads nothing itself.
        let bytes = b"a recording of a meeting".repeat(9_000);
        let video = file(&folder, "会议 1.mp4", &bytes);
        rt.drop_files(vec![video], None);
        rt.frame(0.0);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while chip(&host, window).is_none() && std::time::Instant::now() < until {
            host.flush_background();
            rt.frame(0.0);
        }
        let reading = Some(Message::ConversationAttachmentLoading.key());
        assert_eq!(chip(&host, window), Some((String::from("会议 1.mp4"), reading)));
        // The worker may be quicker than the window: then the digest is known and the transcript was asked for.
        let is_read_beside_it = host.pending_background_jobs() > 0 || !controls.sent().is_empty();
        assert!(is_read_beside_it, "nobody reads the file");

        host.flush_background();
        let key = PrefetchKey { workspace, digest: Sha256Digest::hash_bytes(&bytes) };
        let sent = controls.sent();
        let [EngineControl::StartTranscript { key: started, kind: MediaKind::Video, url }] = sent.as_slice() else {
            panic!("{sent:?}")
        };
        assert_eq!(started, &key, "the transcript is addressed by the content of the file");
        assert!(url.starts_with("file:///") && url.ends_with("/%E4%BC%9A%E8%AE%AE%201.mp4"), "{url}");

        // A document needs no transcript, and a file taken off again is not sent.
        attach(&host, &mut rt, &file(&folder, "notes.txt", b"plain"));
        attach(&host, &mut rt, &file(&folder, "wrong.txt", b"oops"));
        // Three files are wider than the composer: what has the keyboard comes into view.
        let wrong = format!("{ATTACHED_FILES}#2:remove");
        tab_to(&mut rt, &wrong);
        press(&mut rt, &wrong);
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
        assert_eq!(chip(&host, window), None, "the draft left with its files");
    }

    #[test]
    fn a_file_that_cannot_be_read_is_said_and_one_without_a_transcript_is_still_sent() {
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
        attach(&host, &mut rt, &missing);
        assert_eq!(chip(&host, window), None, "nothing unreadable stays on the draft");
        let gone = RefusedFile { name: String::from("gone.mp3"), why: FileRefusal::Gone };
        assert_eq!(host.job_error(window), Some(HostError::FileRefused(gone)));
        assert!(host.presented(window).unwrap().find("app/window-error").is_some(), "the window says so");

        // The same path works once the file is there; the engine makes no transcript of it.
        write(&missing, b"sound");
        controls.failures.lock().unwrap().push_back(ControlFailure::Refused);
        attach(&host, &mut rt, &missing);
        assert_eq!(host.job_error(window), None);
        let failed = Some(Message::ConversationTranscriptFailed.key());
        assert_eq!(chip(&host, window), Some((String::from("gone.mp3"), failed)));
        let key = host.draft_key(window).unwrap();
        assert_eq!(host.session_snapshot().drafts[&key].attachments.len(), 1, "the file itself is still sent");
    }

    /// Both clicks of a double click are on the file that was drawn there, not on the one that takes its place.
    #[test]
    fn a_double_click_takes_one_file_off_the_draft() {
        let (root, folder) =
            (TempRoot::new("c5-double", BuildChannel::Dev), TempRoot::new("c5-two", BuildChannel::Dev));
        let host = start_host(&sealed_composition(&root), config(Locale::ZhCn), &World::new(clock()));
        let mut rt = runtime(host.open_window(Surface::Conversation), false);
        for name in ["wrong.txt", "notes.txt"] {
            attach(&host, &mut rt, &file(&folder, name, b"plain"));
        }
        let (x, y) = rt.find(&format!("{ATTACHED_FILES}#0:remove")).unwrap();
        for _ in 0..2 {
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
        }
        refresh(&mut rt);
        let key = host.draft_key(rt.state.window()).unwrap();
        let snapshot = host.session_snapshot();
        let files = snapshot.drafts.get(&key).into_iter().flat_map(|draft| &draft.attachments);
        let kept: Vec<&str> = files.map(|file| file.url.as_str()).collect();
        assert!(matches!(&kept[..], [only] if only.ends_with("/notes.txt")), "{kept:?}");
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
                facts: MessageFacts::default(),
                parts: vec![part],
            }],
            execution: HistoryExecution::Idle,
            inbox: Vec::new(),
            checkpoint: None,
            last_agent: None,
            last_model: None,
        }
    }

    #[test]
    fn a_chat_opened_again_reads_its_history_once_and_starts_the_engine_that_holds_it() {
        let root = TempRoot::new("c5-reopen", BuildChannel::Dev);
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
    }
}

/// Approvals as windows answer them, and the connections of the engine that wait for them.
mod approvals {
    use std::io::{Read, Write};
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use codepuppy_account::Edition;
    use codepuppy_contracts::entities::{
        AccountEpoch, ApprovalRequestId, ApprovalScope, CanonicalDirectory, CanonicalToolId, EngineGeneration,
        SessionId, ToolOrigin,
    };
    use codepuppy_contracts::layout::BuildChannel;
    use codepuppy_contracts::ports::{ManualClock, SequentialIdMint};
    use codepuppy_desktop::application::AskingEngine;
    use codepuppy_desktop::application::approval_desk::{ApprovalError, EgressDesk, WriteFence};
    use codepuppy_desktop::composition::egress::EgressListener;
    use codepuppy_desktop::{Composition, DesktopHost, HostError, Surface, WindowShell};
    use codepuppy_engine::sidecar_wire::{
        DirectoryAccess, DirectoryAccessTarget, WorkspaceWriteProbe, WriteProbeOutcome, WriteScopeOutcome,
        WriteScopeReply, WriteScopeRequest, WriteScopeResult,
    };
    use codepuppy_engine::{HostReply, SidecarInbound};
    use codepuppy_permissions::DomainError;
    use codepuppy_permissions::egress_cua::{ComputerUseClass, ComputerUseError};
    use codepuppy_permissions::egress_documents::{
        EgressPassBasis, EgressPassRecord, EgressPassSession, EgressPassTier, EgressSessionRef, read_passes,
    };
    use codepuppy_permissions::egress_notice::{EgressNotice, EgressWord};
    use codepuppy_permissions::fingerprint::{ApprovalAction, ApprovalFacts};
    use codepuppy_permissions::free_writes::OpenPlace;
    use codepuppy_permissions::network_activity::{RunningWork, WorkKind};
    use codepuppy_platform::proxy::{
        DialFailure, DialScope, DirectDialer, EgressDialer, EgressProxyHost, EgressTarget, FarEnd, MintedLease, Names,
        ProxyFence, Way as NetworkWay,
    };
    use codepuppy_storage::PolicyDocument;
    use codepuppy_ui::components::Text;
    use codepuppy_ui::host::Runtime;
    use codepuppy_ui::{ChoiceLabel, Locale, approval_part_key, list_item_key};
    use feature_account::FeatureAction as AccountAction;
    use feature_conversation::{ApprovalAnswer, COMPOSER, FeatureAction};
    use feature_settings::allowed::SITES;

    use crate::fixtures::{CountingSecrets, browser_sign_in, grant, sealed_composition, signed_out_config};
    use crate::production::poll_until;
    use crate::support::*;
    use crate::wave2::{RecordingReplies, Reply, World, start_host};

    pub fn card(part: &str) -> String {
        approval_part_key("conversation/approval", part)
    }

    /// What the card `rt` draws is about: the command, the site.
    fn drawn(rt: &Runtime<WindowShell>) -> Option<String> {
        let mut drawn = rt.elements().into_iter().filter(|info| !info.exiting);
        let [left, top, width, height] = drawn.find(|info| info.key.as_deref() == Some(&card("target")))?.rect;
        let line = drawn.filter(|info| {
            let [x, y, ..] = info.rect;
            (left..left + width).contains(&x) && (top..top + height).contains(&y)
        });
        line.filter_map(|info| info.text).next_back()
    }

    fn request(name: &str) -> ApprovalRequestId {
        ApprovalRequestId::new(name).unwrap()
    }

    fn session(name: &str) -> SessionId {
        SessionId::new(name).unwrap()
    }

    fn facts(directory: Option<CanonicalDirectory>, tool: &str, action: ApprovalAction, line: &str) -> ApprovalFacts {
        ApprovalFacts {
            canonical_tool_id: CanonicalToolId::new(tool).unwrap(),
            origin: ToolOrigin::Builtin,
            namespace: None,
            action,
            // One command is one resource, as the engine asks for it (`shell.ts`, `parsed.commands`).
            normalized_resources: vec![line.to_owned()],
            binding_evidence_digest: None,
            workspace_directory: directory,
            target_identity: None,
        }
    }

    /// The engine asks to run `line` in the chat of `rt`, named `name` on the card.
    fn ask(rt: &Runtime<WindowShell>, name: &str, line: &str) {
        let (host, window) = (host_of(rt), rt.state.window());
        let chat = host.chat(window).unwrap();
        let shell = ApprovalAction::Shell { program: String::from("cargo") };
        let facts = facts(Some(chat.directory), "builtin:shell", shell, line);
        host.approval_asked(request(name), chat.session.unwrap(), facts, name).unwrap();
    }

    fn chat(host: &DesktopHost, name: &str) -> Runtime<WindowShell> {
        let rt = runtime(host.open_window(Surface::Conversation), false);
        host.open_chat_session(rt.state.window(), Some(session(name))).unwrap();
        rt
    }

    /// Answers the card `rt` drew last, whatever became of it since. A press on it goes this way as
    /// long as the button is there; Rune drops it once the window was drawn again without the card.
    fn answer_drawn(rt: &Runtime<WindowShell>, answer: ApprovalAnswer) -> Result<(), HostError> {
        host_of(rt).conversation_action(rt.state.window(), FeatureAction::AnswerApproval(answer))
    }

    fn pending(host: &DesktopHost) -> Vec<ApprovalRequestId> {
        host.pending_approvals().into_iter().map(|pending| pending.request).collect()
    }

    const GONE: Option<HostError> = Some(HostError::Approval(ApprovalError::Unknown));

    #[test]
    fn two_windows_answer_one_request_and_only_the_first_answer_takes_effect() {
        let root = TempRoot::new("c5-race", BuildChannel::Dev);
        let composition = sealed_composition(&root);
        let mut world = World::new(clock());
        let replies = RecordingReplies::new(&composition);
        world.replies = Some(Arc::clone(&replies));
        let host = start_host(&composition, config(Locale::ZhCn), &world);
        let (mut rt1, mut rt2) = (chat(&host, "ses_race"), chat(&host, "ses_race"));
        let (w1, w2) = (rt1.state.window(), rt2.state.window());

        // Both windows show the card, and it holds nothing else up: the second one keeps typing.
        ask(&rt1, "apr_first", "cargo build");
        refresh(&mut rt1);
        refresh(&mut rt2);
        assert_eq!((drawn(&rt1).as_deref(), drawn(&rt2).as_deref()), (Some("cargo build"), Some("cargo build")));
        press(&mut rt2, COMPOSER);
        type_text(&mut rt2, "meanwhile");
        assert_eq!(host.draft(w2), "meanwhile");
        tab_to(&mut rt2, Surface::Settings.tab_key());

        // Opposite answers before either is settled: "always" is being sent when "deny" is pressed.
        let gate = replies.hold();
        press_only(&mut rt1, &card("allow-always"));
        gate.wait_entered(1);
        assert_eq!(drawn(&rt2).as_deref(), Some("cargo build"));
        answer_drawn(&rt2, ApprovalAnswer::Deny).unwrap();
        gate.open();
        refresh(&mut rt1);
        refresh(&mut rt2);
        let sent = || replies.sent().into_iter().map(|sent| (sent.request, sent.reply)).collect::<Vec<_>>();
        assert_eq!(sent(), [(request("apr_first"), Reply::Once)], "one reply for the request");
        assert!(replies.sent()[0].rules_on_disk, "the rule was saved before the engine was told");
        assert_eq!((host.job_error(w1), host.job_error(w2)), (None, GONE), "the later answer is told so");
        assert_eq!((drawn(&rt1), drawn(&rt2), pending(&host)), (None, None, vec![]));
        let receipts = host.permissions_snapshot().receipts;
        assert_eq!(receipts.len(), 1);
        assert!(
            matches!(receipts[0].scope, ApprovalScope::Project { .. })
                && receipts[0].request_id == request("apr_first")
        );
        let rules = composition.policy.path(PolicyDocument::CapabilityRules);
        let saved = std::fs::read_to_string(rules).unwrap();
        assert!(saved.contains("cargo build") && !saved.contains("deny"), "{saved}");

        // The other way round the refusal wins, and "always" remembers nothing.
        ask(&rt1, "apr_second", "cargo publish");
        refresh(&mut rt1);
        refresh(&mut rt2);
        press_only(&mut rt2, &card("deny"));
        answer_drawn(&rt1, ApprovalAnswer::AllowAlways).unwrap();
        refresh(&mut rt1);
        assert_eq!(sent()[1..], [(request("apr_second"), Reply::Reject)]);
        assert_eq!((host.job_error(w1), host.permissions_snapshot().receipts.len()), (GONE, 1));
        assert_eq!(std::fs::read_to_string(rules).unwrap(), saved, "the policy is the first decision's");

        // The same call asked again is a request of its own: a press on the old card, which one window
        // still draws, does not reach it.
        ask(&rt1, "apr_third", "cargo test");
        refresh(&mut rt1);
        refresh(&mut rt2);
        press(&mut rt1, &card("allow-once"));
        ask(&rt1, "apr_fourth", "cargo test");
        assert_eq!(drawn(&rt2).as_deref(), Some("cargo test"));
        answer_drawn(&rt2, ApprovalAnswer::AllowOnce).unwrap();
        refresh(&mut rt2);
        assert_eq!(host.job_error(w2), GONE);
        assert_eq!(sent()[2..], [(request("apr_third"), Reply::Once)]);
        assert_eq!((pending(&host), drawn(&rt2).as_deref()), (vec![request("apr_fourth")], Some("cargo test")));
    }

    #[test]
    fn a_card_of_an_earlier_identity_goes_at_once_and_answers_nothing() {
        let root = TempRoot::new("c5-identity", BuildChannel::Dev);
        let composition = sealed_composition(&root);
        let mut world = World::new(clock());
        let replies = RecordingReplies::new(&composition);
        world.replies = Some(Arc::clone(&replies));
        let host = start_host(&composition, signed_out_config(), &world);
        let mut account = runtime(host.open_window(Surface::Account), false);
        world.gateway.will_grant(grant("a", Edition::Cn, None));
        browser_sign_in(&mut account, &world.gateway, "account/sign-in", "code-a");
        let epoch = host.account_snapshot().unwrap().epoch;
        let (mut rt1, mut rt2) = (chat(&host, "ses_identity"), chat(&host, "ses_identity"));
        ask(&rt1, "apr_old", "cargo build");
        refresh(&mut rt1);
        refresh(&mut rt2);

        host.account_action(account.state.window(), AccountAction::SignOut { epoch }).unwrap();
        assert!(pending(&host).is_empty(), "before anything else ran");
        for rt in [&mut rt1, &mut rt2] {
            assert_eq!(drawn(rt).as_deref(), Some("cargo build"), "the window still draws the old card");
            let stale = HostError::Approval(ApprovalError::Permissions(DomainError::StaleFence));
            assert_eq!(answer_drawn(rt, ApprovalAnswer::AllowAlways), Err(stale));
            press(rt, &card("allow-always"));
            assert_eq!(drawn(rt), None);
        }
        assert!(replies.sent().is_empty() && host.permissions_snapshot().receipts.is_empty());
        assert!(!composition.policy.path(PolicyDocument::CapabilityRules).exists());
    }

    /// Every destination is the server of the test: nothing leaves this computer.
    pub struct ToTestServer {
        port: u16,
        dialled: Mutex<Vec<(String, DialScope)>>,
    }

    impl EgressDialer for ToTestServer {
        fn dial(&self, target: &EgressTarget, scope: DialScope, _: Duration) -> Result<TcpStream, DialFailure> {
            self.dialled.lock().unwrap().push((target.authority(), scope));
            TcpStream::connect(("127.0.0.1", self.port)).map_err(|_| DialFailure::Unreachable)
        }
    }

    const HERE: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
    /// Behind a VPN, as a company has it.
    pub const OFFICE: &str = "git.example.com:443";
    pub const OFFICE_OF_ANOTHER: &str = "git.example.org:443";
    /// The proxy of the user (Clash, Surge) makes up an address for every name, and carries the connection by the name.
    pub const THROUGH_A_PROXY: &str = "www.example.net:443";
    pub const THROUGH_A_PROXY_6: &str = "six.example.net:443";
    /// The proxy leaves this one out: a server in a laboratory, which has such an address itself.
    pub const LABORATORY: &str = "bench.example.net:443";
    /// Its owner answers with an address of the internet and with one of a local network.
    pub const BOTH: &str = "both.example.net:443";

    /// Nobody answers there.
    pub const DOWN: &str = "down.example.net:443";

    /// Goes by where the names lead, as the dialer of the product does, and then to the server of the test.
    pub struct LeadsTo {
        names: DirectDialer,
        server: Arc<ToTestServer>,
    }

    /// Where names lead behind that proxy.
    fn behind_a_proxy(name: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        let of_its_own = name.bytes().fold(7_u16, |sum, byte| sum.wrapping_mul(31).wrapping_add(byte.into()));
        let [high, low] = of_its_own.to_be_bytes();
        let made_up: IpAddr = Ipv4Addr::new(198, 18, high, low).into();
        let made_up_6: IpAddr = Ipv6Addr::new(0x2001, 2, 0, 0, 0, 0, 0, of_its_own).into();
        let (site, office): (IpAddr, IpAddr) = (Ipv4Addr::new(8, 8, 8, 8).into(), Ipv4Addr::new(10, 0, 0, 8).into());
        let found = match name.split('.').next() {
            Some("git") => vec![office],
            Some("bench") => vec![Ipv4Addr::new(198, 18, 200, 1).into()],
            Some("both") => vec![site, office],
            Some("docs") => vec![site],
            Some("six") => vec![made_up_6],
            _ if name.ends_with(".bench.example.net") => return Err(std::io::ErrorKind::NotFound.into()),
            _ => vec![made_up, made_up_6],
        };
        Ok(found.into_iter().map(|address| SocketAddr::from((address, port))).collect())
    }

    impl LeadsTo {
        pub fn the_test_server(server: Arc<ToTestServer>) -> Arc<dyn EgressDialer> {
            Self::by(behind_a_proxy, server)
        }

        fn by(
            find: fn(&str, u16) -> std::io::Result<Vec<SocketAddr>>,
            server: Arc<ToTestServer>,
        ) -> Arc<dyn EgressDialer> {
            Self::by_ways(find, |_| NetworkWay::Tunnel, server)
        }

        /// The same, where `way_to` tells what takes a connection to an address.
        pub fn by_ways(
            find: fn(&str, u16) -> std::io::Result<Vec<SocketAddr>>,
            way_to: fn(IpAddr) -> NetworkWay,
            server: Arc<ToTestServer>,
        ) -> Arc<dyn EgressDialer> {
            let leaves_from = |_| Some([192, 168, 1, 7].into());
            let names = Names { find, is_of_the_user: |_| false, leaves_from, way_to };
            Arc::new(Self { names: DirectDialer { names }, server })
        }

        fn go(&self, target: &EgressTarget, scope: DialScope, within: Duration) -> Result<TcpStream, DialFailure> {
            if target.authority() == DOWN {
                Err(DialFailure::Unreachable)
            } else {
                self.server.dial(target, scope, within)
            }
        }
    }

    impl EgressDialer for LeadsTo {
        fn dial(&self, target: &EgressTarget, scope: DialScope, within: Duration) -> Result<TcpStream, DialFailure> {
            self.names.addresses_of(target, scope, within)?;
            self.go(target, scope, within)
        }

        fn dial_unasked(
            &self,
            target: &EgressTarget,
            within: Duration,
            let_through: &dyn Fn(FarEnd),
        ) -> Result<TcpStream, DialFailure> {
            let_through(FarEnd::of(&self.names.addresses_of(target, DialScope::PublicOnly, within)?));
            self.go(target, DialScope::PublicOnly, within)
        }
    }

    const NOW: ProxyFence =
        ProxyFence { account_epoch: AccountEpoch::new(1), engine_generation: EngineGeneration::new(1) };

    /// What proxies are served by, over the documents of a data root, and the server of the test.
    pub struct Way {
        pub desk: Arc<EgressDesk>,
        dialer: Arc<ToTestServer>,
        upstream: TcpListener,
    }

    impl Way {
        /// It dials with what `dial` makes of the one that reaches the server of the test.
        pub fn new(
            composition: &Composition,
            clock: Arc<ManualClock>,
            dial: impl FnOnce(Arc<ToTestServer>) -> Arc<dyn EgressDialer>,
        ) -> Self {
            let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = upstream.local_addr().unwrap().port();
            let dialer = Arc::new(ToTestServer { port, dialled: Mutex::default() });
            let (ids, dial) = (Arc::new(SequentialIdMint::default()), dial(Arc::clone(&dialer)));
            let desk = EgressDesk::new(composition.policy.clone(), clock, ids, dial, [1; 16]);
            Self { desk, dialer, upstream }
        }

        /// The engine that leaves through `proxy` now.
        pub fn engine(self, proxy: Arc<EgressProxyHost>) -> Engine {
            let Self { desk, dialer, upstream } = self;
            let now = proxy.current_fence();
            let port = desk.listen(&proxy, now).unwrap();
            let lease = proxy.mint_engine_lease(now).unwrap();
            Engine { desk, proxy, dialer, upstream, lease, port }
        }
    }

    /// The proxy of an engine, served on a port of this computer.
    pub struct Engine {
        pub desk: Arc<EgressDesk>,
        proxy: Arc<EgressProxyHost>,
        dialer: Arc<ToTestServer>,
        upstream: TcpListener,
        lease: MintedLease,
        port: u16,
    }

    impl Engine {
        fn new(composition: &Composition, clock: Arc<ManualClock>) -> Self {
            Self::dialling(composition, clock, |server| server)
        }

        /// The same, [dialling](Way::new) with what `dial` makes.
        fn dialling(
            composition: &Composition,
            clock: Arc<ManualClock>,
            dial: impl FnOnce(Arc<ToTestServer>) -> Arc<dyn EgressDialer>,
        ) -> Self {
            let proxy = EgressProxyHost::new(Box::new(CountingSecrets::default()), NOW);
            Way::new(composition, clock, dial).engine(Arc::new(proxy))
        }

        pub fn connect(&self, authority: &str) -> TcpStream {
            self.connect_as(authority, self.lease.proxy_authorization().expose_secret())
        }

        fn connect_as(&self, authority: &str, bearer: &str) -> TcpStream {
            let mut client = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
            client.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let head =
                format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nProxy-Authorization: {bearer}\r\n\r\n");
            client.write_all(head.as_bytes()).unwrap();
            client
        }

        /// The far end of the tunnel `client` was given, once both directions carried bytes.
        pub fn tunnelled(&self, client: &mut TcpStream) -> TcpStream {
            assert!(answer(client).starts_with("HTTP/1.1 200 "));
            let (mut far, _) = self.upstream.accept().unwrap();
            far.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let mut bytes = [0; 4];
            client.write_all(b"ping").unwrap();
            far.read_exact(&mut bytes).unwrap();
            far.write_all(&bytes).unwrap();
            client.read_exact(&mut bytes).unwrap();
            assert_eq!(&bytes, b"ping");
            far
        }

        fn dialled(&self) -> Vec<String> {
            self.dialer.dialled.lock().unwrap().iter().map(|(authority, _)| authority.clone()).collect()
        }
    }

    /// The head of the proxy's answer.
    fn answer(client: &mut TcpStream) -> String {
        let (mut head, mut byte) = (Vec::new(), [0; 1]);
        while !head.ends_with(b"\r\n\r\n") {
            client.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
        String::from_utf8(head).unwrap()
    }

    /// The whole answer of a refused connection.
    pub fn refusal(mut client: TcpStream) -> String {
        let mut text = String::new();
        client.read_to_string(&mut text).unwrap();
        text
    }

    fn closed(client: &mut TcpStream) -> bool {
        client.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        match client.read(&mut [0; 16]) {
            Ok(count) => count == 0,
            Err(error) => error.kind() == std::io::ErrorKind::ConnectionReset,
        }
    }

    pub const SITE: &str = "docs.example.com:443";

    #[test]
    fn a_connection_waits_for_a_card_in_every_chat_and_ends_the_moment_its_permission_does() {
        let root = TempRoot::new("c5-egress", BuildChannel::Dev);
        let composition = sealed_composition(&root);
        let world = World::new(clock());
        let host = start_host(&composition, config(Locale::ZhCn), &world);
        let engine = Engine::new(&composition, world.clock.clone());
        host.serve_egress(Arc::clone(&engine.desk));
        let (mut rt1, mut rt2) = (chat(&host, "ses_one"), chat(&host, "ses_two"));

        // Nothing but a public destination of the engine's own bearer gets as far as a card.
        for authority in ["127.0.0.1:443", "10.0.0.1:443", "169.254.169.254:80", "localhost:443", "[::1]:443"] {
            assert!(refusal(engine.connect(authority)).starts_with("HTTP/1.1 403 "), "{authority}");
        }
        assert!(refusal(engine.connect_as(SITE, "Bearer guessed")).starts_with("HTTP/1.1 407 "));
        host.poll_background();
        assert!(pending(&host).is_empty() && engine.dialled().is_empty());

        // The connection is held; both chats are asked, and the first answer decides.
        let mut client = engine.connect(SITE);
        poll_until(&host, "the card of the held connection", |host| pending(host).len() == 2);
        refresh(&mut rt1);
        refresh(&mut rt2);
        assert_eq!((drawn(&rt1).as_deref(), drawn(&rt2).as_deref()), (Some(SITE), Some(SITE)));
        let covered = text_of(&rt1, &card("scope"));
        // SPEC-tool-network-egress AC-14 / BR-04: idle egress card states idle background origin,
        // until-quit duration of "once", and what "always" covers.
        assert_eq!(
            covered.as_deref(),
            Some(
                "此时没有对话在运行工具，可能是连接器或语言服务在后台联网。\n允许一次：到应用退出为止\nexample.com 含子域"
            ),
            "the card says idle origin, until-quit duration, and what always covers"
        );
        assert!(engine.dialled().is_empty(), "nothing is dialled before the user answered");
        press_only(&mut rt1, &card("allow-always"));
        answer_drawn(&rt2, ApprovalAnswer::Deny).unwrap();
        let mut far = engine.tunnelled(&mut client);
        refresh(&mut rt1);
        refresh(&mut rt2);
        assert_eq!((host.job_error(rt1.state.window()), host.job_error(rt2.state.window())), (None, GONE));
        assert_eq!((drawn(&rt1), drawn(&rt2)), (None, None));
        let sites = engine.desk.sites().unwrap();
        assert_eq!(sites.iter().map(|record| record.site.value()).collect::<Vec<_>>(), ["example.com"]);
        assert!(!composition.policy.path(PolicyDocument::CapabilityRules).exists(), "it is no tool's rule");

        // Taking the site back closes what is open under it and asks again.
        engine.desk.forget_site(&sites[0].site).unwrap();
        assert!(closed(&mut client) && closed(&mut far));
        let mut client = engine.connect(SITE);
        poll_until(&host, "the next card", |host| pending(host).len() == 2);
        refresh(&mut rt2);
        press(&mut rt2, &card("allow-once"));
        let mut far = engine.tunnelled(&mut client);

        // Another identity ends the open tunnel and the connection that still waits, with its cards.
        let waiting = engine.connect("other.example.com:443");
        poll_until(&host, "the card of the waiting connection", |host| pending(host).len() == 2);
        refresh(&mut rt1);
        engine.proxy.advance_fence(ProxyFence { engine_generation: EngineGeneration::new(2), ..NOW });
        assert!(closed(&mut client) && closed(&mut far));
        answer_drawn(&rt1, ApprovalAnswer::AllowAlways).unwrap();
        refresh(&mut rt1);
        assert_eq!(host.job_error(rt1.state.window()), GONE);
        assert!(!refusal(waiting).contains(" 200 "));
        assert!(pending(&host).is_empty() && engine.desk.sites().unwrap().is_empty());
        assert_eq!(engine.dialled(), [SITE, SITE]);
    }

    /// Whoever owns a name says where it leads, also after the user allowed it. The user themselves says it of the
    /// names nobody can register and of those in the file of hosts: their own servers are reached as before.
    #[test]
    fn a_site_the_user_allowed_leads_to_no_server_of_this_computer_unless_it_is_their_own_name() {
        let find = |name: &str, port| {
            let address: IpAddr = if name == "docs.example.org" { Ipv6Addr::LOCALHOST.into() } else { HERE };
            Ok(vec![SocketAddr::from((address, port))])
        };
        let is_of_the_user = |name: &str| name == "dev.example.net";
        let dialer = DirectDialer { names: Names { find, is_of_the_user, ..Names::default() } };
        let root = TempRoot::new("c5-rebound", BuildChannel::Dev);
        let composition = sealed_composition(&root);
        let world = World::new(clock());
        let host = start_host(&composition, config(Locale::ZhCn), &world);
        let engine = Engine::dialling(&composition, world.clock.clone(), |_| Arc::new(dialer));
        host.serve_egress(Arc::clone(&engine.desk));
        let mut rt = chat(&host, "ses_rebound");
        let own = engine.upstream.local_addr().unwrap().port();
        let mut asked = |name: &str, button: &str| {
            let site = format!("{name}:{own}");
            let first = engine.connect(&site);
            poll_until(&host, "the card", |host| !pending(host).is_empty());
            refresh(&mut rt);
            press(&mut rt, &card(button));
            [first, engine.connect(&site)]
        };
        engine.upstream.set_nonblocking(true).unwrap();
        for (name, button) in [("docs.example.com", "allow-once"), ("docs.example.org", "allow-always")] {
            for mut client in asked(name, button) {
                let head = answer(&mut client);
                assert!(head.starts_with("HTTP/1.1 403 "), "it leads to this computer: {head}");
                let reason = refusal(client);
                let offers = reason.contains("Ask approval");
                assert!(reason.contains("the destination is this computer") && !offers, "{reason}");
            }
            assert!(engine.desk.held().is_empty(), "nobody can allow that");
        }
        assert_eq!(names(&engine), ["example.org"], "it is the site that is allowed, and wherever else it leads");
        let came = engine.upstream.accept().unwrap_err();
        assert_eq!(came.kind(), std::io::ErrorKind::WouldBlock, "no connection came to the server here");

        engine.upstream.set_nonblocking(false).unwrap();
        let theirs = ["app.test", "mac.local", "api.internal", "dev.example.net"];
        for (name, button) in theirs.into_iter().zip(["allow-once", "allow-always"].into_iter().cycle()) {
            for mut client in asked(name, button) {
                engine.tunnelled(&mut client);
            }
        }
        assert!(engine.desk.held().is_empty(), "and asked about once");
    }

    /// `deny`, `timeout`, `private` and `loopback` of the permission acceptance (BR-09, AC-18). The program that opened
    /// the connection may keep the reason to itself, as `curl` does: everything that runs has it by then.
    #[test]
    fn what_runs_is_told_why_a_connection_is_refused_before_its_program_hears_of_it() {
        fn find(name: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
            let address = match name.split('.').next() {
                Some("git") => [10, 0, 0, 8],
                Some("here") => [127, 0, 0, 1],
                _ => [8, 8, 8, 8],
            };
            Ok(vec![SocketAddr::from((address, port))])
        }
        const LEADS_HERE: &str = "here.example.net:443";
        let root = TempRoot::new("c5-told", BuildChannel::Dev);
        let composition = sealed_composition(&root);
        let world = World::new(clock());
        let host = start_host(&composition, config(Locale::ZhCn), &world);
        let engine = Engine::dialling(&composition, world.clock.clone(), |server| LeadsTo::by(find, server));
        host.serve_egress(Arc::clone(&engine.desk));
        let mut rt = chat(&host, "ses_told");
        let heard: Arc<Mutex<Vec<EgressNotice>>> = Arc::default();
        let (now, hears) = (EngineGeneration::new(1), Arc::clone(&heard));
        engine.desk.speak_to(&engine.proxy, now, Arc::new(move |notice| hears.lock().unwrap().push(notice)));
        let of = EgressSessionRef { generation: 1, session: session("ses_told"), directory: workspace() };
        engine.desk.set_running(now, vec![RunningWork::new(WorkKind::Shell("sh_1".to_owned()), of.clone())]);
        let said = || {
            let heard = std::mem::take(&mut *heard.lock().unwrap());
            let word = |notice: EgressNotice| {
                let to = notice.destination;
                (notice.word, format!("{}:{}", to.host(), to.port()))
            };
            heard.into_iter().map(word).collect::<Vec<_>>()
        };
        let word = |word: EgressWord, site: &str| (word, site.to_owned());

        let asked = |rt: &mut Runtime<WindowShell>, site: &str| {
            let client = engine.connect(site);
            poll_until(&host, "the card", |host| !pending(host).is_empty());
            assert_eq!(said(), [word(EgressWord::Waiting, site)]);
            refresh(rt);
            client
        };
        let client = asked(&mut rt, SITE);
        press(&mut rt, &card("deny"));
        assert!(refusal(client).starts_with("HTTP/1.1 403 "));
        assert_eq!(said(), [word(EgressWord::UserDenied, SITE)]);
        assert!(pending(&host).is_empty(), "nobody is asked a second time");
        let client = asked(&mut rt, SITE);
        world.clock.advance_millis(45_000);
        assert!(refusal(client).starts_with("HTTP/1.1 403 "));
        assert_eq!(said(), [word(EgressWord::TimedOut, SITE)]);
        // SPEC-tool-network-egress BR-11 / AC-07: after the 45 s connection timeout the unanswered card
        // stays visible so the user's answer still counts for the next try; dismissing it clears the card.
        refresh(&mut rt);
        assert_eq!(drawn(&rt).as_deref(), Some(SITE));
        press(&mut rt, &card("deny"));
        poll_until(&host, "the end of the card", |host| pending(host).is_empty());
        // Whoever heard that nobody decided hears what was decided.
        assert_eq!(said(), [word(EgressWord::UserDenied, SITE)]);
        let client = asked(&mut rt, LEADS_HERE);
        press(&mut rt, &card("allow-once"));
        assert!(refusal(client).starts_with("HTTP/1.1 403 "));
        assert_eq!(said(), [word(EgressWord::Allowed, LEADS_HERE), word(EgressWord::ThisComputer, LEADS_HERE)]);

        // What the permission mode lets through by itself leads to the internet only.
        let sessions = vec![EgressPassSession { session: of, tier: EgressPassTier::Allow }];
        engine.desk.set_pass_basis(now, EgressPassBasis::new(sessions, 4));
        engine.tunnelled(&mut engine.connect(SITE));
        assert_eq!(said(), []);
        for (site, why) in [
            (OFFICE, EgressWord::NonPublic),
            ("10.0.0.1:443", EgressWord::NonPublic),
            ("127.0.0.1:443", EgressWord::ThisComputer),
            ("localhost:443", EgressWord::ThisComputer),
        ] {
            assert!(refusal(engine.connect(site)).starts_with("HTTP/1.1 403 "), "{site}");
            assert_eq!(said(), [word(why, site)]);
        }
        assert!(engine.desk.held().is_empty(), "and nobody is asked");
        engine.desk.set_running(now, Vec::new());
        refusal(engine.connect(OFFICE));
        assert_eq!(said(), [], "nothing runs that could pass it on");
    }

    /// Allowed on a card, once or for good, a site of a company is reached wherever it leads, and nobody is asked
    /// again: not where it is behind the VPN from the start, and not once it moves there.
    #[test]
    fn a_site_the_user_allowed_connects_in_the_local_network_without_another_card() {
        static MOVED: AtomicBool = AtomicBool::new(false);
        fn moving(name: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
            let is_inside = name.starts_with("git.") || MOVED.load(Ordering::SeqCst);
            let address = if is_inside { [10, 0, 0, 8] } else { [8, 8, 8, 8] };
            Ok(vec![SocketAddr::from((address, port))])
        }
        const LEAVES: &str = "code.example.com:443";
        const LEAVES_FOR_GOOD: &str = "code.example.net:443";
        let root = TempRoot::new("c5-office", BuildChannel::Dev);
        let composition = sealed_composition(&root);
        let world = World::new(clock());
        let host = start_host(&composition, config(Locale::ZhCn), &world);
        let engine = |find: fn(&str, u16) -> _| {
            let dial = |server| LeadsTo::by(find, server);
            let engine = Engine::dialling(&composition, world.clock.clone(), dial);
            host.serve_egress(Arc::clone(&engine.desk));
            engine
        };
        let mut rt = chat(&host, "ses_office");
        let mut allows = |engine: &Engine, name: &str, button: &str| {
            let mut client = engine.connect(name);
            poll_until(&host, "the card", |host| !pending(host).is_empty());
            refresh(&mut rt);
            press(&mut rt, &card(button));
            engine.tunnelled(&mut client);
        };
        let first = engine(moving);
        let sites = [
            (OFFICE, "allow-once"),
            (OFFICE_OF_ANOTHER, "allow-always"),
            (LEAVES, "allow-once"),
            (LEAVES_FOR_GOOD, "allow-always"),
        ];
        for (name, button) in sites {
            allows(&first, name, button);
        }
        MOVED.store(true, Ordering::SeqCst);
        for (name, _) in sites {
            first.tunnelled(&mut first.connect(name));
            assert!(first.desk.held().is_empty(), "{name}");
        }
        drop(first);

        let restarted = engine(moving);
        for name in [OFFICE_OF_ANOTHER, LEAVES_FOR_GOOD] {
            restarted.tunnelled(&mut restarted.connect(name));
        }
        assert!(restarted.desk.held().is_empty());
        assert_eq!(names(&restarted), ["example.org", "example.net"]);

        // Nor does it matter what the address says of the way there: the user allowed the name.
        let proxied = engine(behind_a_proxy);
        allows(&proxied, SITE, "allow-once");
        for name in [THROUGH_A_PROXY, THROUGH_A_PROXY_6, LABORATORY, BOTH] {
            proxied.tunnelled(&mut proxied.connect(name));
            assert!(proxied.desk.held().is_empty(), "{name}");
        }
    }

    #[test]
    fn a_connection_nobody_answers_is_refused_and_its_card_allows_nothing_afterwards() {
        let root = TempRoot::new("c5-deadline", BuildChannel::Dev);
        let composition = sealed_composition(&root);
        let world = World::new(clock());
        let host = start_host(&composition, config(Locale::ZhCn), &world);
        let engine = Engine::new(&composition, world.clock.clone());
        host.serve_egress(Arc::clone(&engine.desk));
        let mut rt = chat(&host, "ses_late");
        let client = engine.connect(SITE);
        poll_until(&host, "the card of the held connection", |host| !pending(host).is_empty());
        refresh(&mut rt);
        assert_eq!(drawn(&rt).as_deref(), Some(SITE));

        world.clock.advance_millis(45_000);
        answer_drawn(&rt, ApprovalAnswer::AllowAlways).unwrap();
        refresh(&mut rt);
        let refused = refusal(client);
        assert!(
            refused.starts_with("HTTP/1.1 403 ") && refused.contains("nobody decided before the approval deadline"),
            "{refused}"
        );
        // SPEC-tool-network-egress BR-11 / AC-07: the timed-out connection itself is refused, while the
        // late AllowAlways remembers the site for the next try.
        assert_eq!((host.job_error(rt.state.window()), drawn(&rt)), (None, None));
        assert!(engine.dialled().is_empty());
        assert_eq!(names(&engine), ["example.com"]);
        assert_eq!(host.permissions_snapshot().receipts.len(), 1);
        engine.tunnelled(&mut engine.connect(SITE));
    }

    fn names(engine: &Engine) -> Vec<String> {
        engine.desk.sites().unwrap().iter().map(|record| record.site.value().to_owned()).collect()
    }

    #[test]
    fn a_site_is_saved_before_its_connection_passes_and_admits_it_after_a_restart() {
        let root = TempRoot::new("c5-sites", BuildChannel::Dev);
        let composition = sealed_composition(&root);
        let world = World::new(clock());
        let host = start_host(&composition, config(Locale::ZhCn), &world);
        let path = composition.policy.path(PolicyDocument::EgressSites);
        write(path, b"{broken");
        let engine = Engine::new(&composition, world.clock.clone());
        host.serve_egress(Arc::clone(&engine.desk));
        let mut rt = chat(&host, "ses_sites");
        let window = rt.state.window();

        // Sites that cannot be read are not written over, and what cannot be saved is not let through.
        let mut client = engine.connect(SITE);
        poll_until(&host, "the card of the held connection", |host| !pending(host).is_empty());
        refresh(&mut rt);
        press(&mut rt, &card("allow-always"));
        let unsaved = HostError::Approval(ApprovalError::Permissions(DomainError::SaveFailed));
        assert_eq!((host.job_error(window), drawn(&rt).as_deref()), (Some(unsaved), Some(SITE)));
        assert_eq!(std::fs::read(path).unwrap(), b"{broken");
        assert!(engine.dialled().is_empty() && engine.desk.held().len() == 1);

        std::fs::remove_file(path).unwrap();
        press(&mut rt, &card("allow-always"));
        engine.tunnelled(&mut client);
        let saved = concat!(
            r#"{"v":1,"sites":[{"site":{"kind":"domain","value":"example.com"},"at":"2025-12-06T05:46:40.000Z"}]}"#,
            "\n"
        );
        assert_eq!(std::fs::read_to_string(path).unwrap(), saved);

        // Another start of the application asks about no name of the site, and about any other.
        let restarted = Engine::new(&composition, world.clock.clone());
        host.serve_egress(Arc::clone(&restarted.desk));
        let mut again = restarted.connect("www.docs.example.com:8443");
        let mut far = restarted.tunnelled(&mut again);
        let mut once = restarted.connect("docs.example.org:443");
        poll_until(&host, "the card of the other site", |host| !pending(host).is_empty());
        refresh(&mut rt);
        press(&mut rt, &card("allow-once"));
        let mut other = restarted.tunnelled(&mut once);
        assert_eq!(names(&restarted), ["example.com"], "allowed once is not remembered");

        // Taken back, the site loses its connection and the others keep theirs.
        let site = restarted.desk.sites().unwrap()[0].site.clone();
        restarted.desk.forget_site(&site).unwrap();
        assert!(closed(&mut again) && closed(&mut far));
        once.write_all(b"more").unwrap();
        other.read_exact(&mut [0; 4]).unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), "{\"v\":1,\"sites\":[]}\n");
    }

    #[track_caller]
    fn until(rt: &mut Runtime<WindowShell>, what: &str, done: impl Fn(&Runtime<WindowShell>) -> bool) {
        for _ in 0..500 {
            refresh(rt);
            if done(rt) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("{what} did not happen");
    }

    /// The sites the page of `rt` lists, in its order.
    fn listed_sites(rt: &Runtime<WindowShell>) -> Vec<String> {
        let page = host_of(rt).page(rt.state.window()).unwrap();
        let sites = (0..).map_while(|at| page.component::<Text>(&list_item_key("settings/site", at)));
        let words = |site: &Text| match &site.words {
            ChoiceLabel::Text(site) => site.clone(),
            ChoiceLabel::Message(words) => panic!("{words}"),
        };
        sites.map(words).collect()
    }

    /// The page lists what is allowed for good and what is allowed until the engine ends. The button of a row
    /// ends the connections of that site alone, and the next one is asked about.
    #[cfg(unix)]
    #[test]
    fn a_site_is_taken_back_on_the_page_and_its_connection_ends_at_once() {
        const ONCE: &str = "once.example.org:443";
        let root = TempRoot::new("c5-site-page", BuildChannel::Dev);
        let composition = sealed_composition(&root);
        let world = World::new(clock());
        let host = start_host(&composition, config(Locale::ZhCn), &world);
        let engine = Engine::new(&composition, world.clock.clone());
        host.serve_egress(Arc::clone(&engine.desk));
        let mut rt = chat(&host, "ses_page");
        let mut settings = runtime(host.open_window(Surface::Settings), false);
        press(&mut settings, "settings/tab-tools");
        assert_eq!(listed_sites(&settings), [""; 0]);

        let mut open = |site: &str, answer: &str| {
            let mut client = engine.connect(site);
            poll_until(&host, "the card", |host| !pending(host).is_empty());
            refresh(&mut rt);
            press(&mut rt, &card(answer));
            let far = engine.tunnelled(&mut client);
            world.clock.advance_millis(60_000);
            (client, far)
        };
        let (mut always, mut far_always) = open(SITE, "allow-always");
        let (mut once, mut far_once) = open(ONCE, "allow-once");
        let shows = |sites: &'static [&'static str]| move |rt: &Runtime<WindowShell>| listed_sites(rt) == sites;
        until(&mut settings, "both sites, the newest first", shows(&[ONCE, "example.com"]));

        press(&mut settings, &list_item_key(SITES, 1));
        assert!(closed(&mut always) && closed(&mut far_always));
        until(&mut settings, "the other site", shows(&[ONCE]));
        assert!(names(&engine).is_empty(), "and it is off the disk");
        once.write_all(b"more").unwrap();
        far_once.read_exact(&mut [0; 4]).unwrap();
        press(&mut settings, &list_item_key(SITES, 0));
        assert!(closed(&mut once) && closed(&mut far_once));
        until(&mut settings, "no site", shows(&[]));

        // What cannot be written down counts no more all the same, and the page says that it would again.
        let (mut always, _far) = open(SITE, "allow-always");
        until(&mut settings, "the site", shows(&["example.com"]));
        let path = composition.policy.path(PolicyDocument::EgressSites);
        let may = |mode| {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path.parent().unwrap(), std::fs::Permissions::from_mode(mode)).unwrap();
        };
        may(0o500);
        press(&mut settings, &list_item_key(SITES, 0));
        assert!(closed(&mut always));
        until(&mut settings, "what became of it", |rt| element(rt, "settings/sites-failed").is_some());
        may(0o700);
        let kept = || std::fs::read_to_string(path).unwrap();
        assert!(names(&engine).is_empty() && kept().contains("example.com"), "{}", kept());
        press(&mut settings, "settings/sites-failed:retry");
        until(&mut settings, "the end of it", |rt| element(rt, "settings/sites-failed").is_none());
        assert!(!kept().contains("example.com") && listed_sites(&settings).is_empty(), "{}", kept());
    }

    #[test]
    fn a_connection_the_permission_mode_lets_through_is_recorded_without_a_card() {
        let root = TempRoot::new("c5-passes", BuildChannel::Dev);
        let composition = sealed_composition(&root);
        let world = World::new(clock());
        let engine = Engine::new(&composition, world.clock.clone());
        let log = composition.policy.path(PolicyDocument::EgressPasses);
        let work = EgressSessionRef { generation: 1, session: session("ses_mode"), directory: workspace() };
        let sessions = vec![EgressPassSession { session: work, tier: EgressPassTier::Allow }];
        let basis = EgressPassBasis::new(sessions, 4);
        engine.desk.set_pass_basis(EngineGeneration::new(1), basis);

        // A log that cannot be read is left alone and holds no connection up; what it misses is
        // written once it can be.
        write(log, b"broken\n");
        engine.tunnelled(&mut engine.connect("one.example.com:443"));
        assert_eq!(std::fs::read(log).unwrap(), b"broken\n");
        std::fs::remove_file(log).unwrap();
        engine.tunnelled(&mut engine.connect("two.example.com:443"));
        let passes = read_passes(&std::fs::read(log).unwrap()).unwrap();
        assert_eq!(
            passes.iter().map(EgressPassRecord::host).collect::<Vec<_>>(),
            ["one.example.com", "two.example.com"]
        );
        let scopes: Vec<DialScope> = engine.dialer.dialled.lock().unwrap().iter().map(|(_, scope)| *scope).collect();
        assert_eq!(scopes, [DialScope::PublicOnly; 2], "nobody named them, so only public addresses are reached");
        assert!(engine.desk.held().is_empty());

        // Without the mode the user is asked again.
        engine.desk.set_pass_basis(EngineGeneration::new(1), None);
        let _client = engine.connect("two.example.com:443");
        for _ in 0..500 {
            if !engine.desk.held().is_empty() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the connection was not held");
    }

    #[cfg(unix)]
    #[test]
    fn a_running_engine_learns_what_its_fence_makes_of_the_real_path() {
        let (root, home) = (TempRoot::new("c5-writes", BuildChannel::Dev), TempRoot::new("c5-home", BuildChannel::Dev));
        let composition = sealed_composition(&root);
        for folder in ["work/src", "work/.git/hooks", "other"] {
            std::fs::create_dir_all(home.path.join(folder)).unwrap();
        }
        std::fs::create_dir_all(root.path.join("state")).unwrap();
        write(&home.path.join("work/file.txt"), b"x");
        std::os::unix::fs::symlink(&root.path, home.path.join("work/link")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        // A folder this user may not write, and in it a file that is theirs.
        let (of_others, theirs) = (home.path.join("of-others"), home.path.join("of-others/theirs.conf"));
        write(&theirs, b"x");
        std::fs::set_permissions(&of_others, std::fs::Permissions::from_mode(0o555)).unwrap();
        let host = start_host(&composition, config(Locale::ZhCn), &World::new(clock()));
        let real = |path: &std::path::Path| std::fs::canonicalize(path).unwrap().to_str().unwrap().to_owned();
        let (work, other) = (real(&home.path.join("work")), real(&home.path.join("other")));
        let (data, around) = (real(&root.path), real(root.path.parent().unwrap()));
        let work_dir = CanonicalDirectory::new(work.clone()).unwrap();
        let of_tools = |name: &str| format!("{around}/{name}");
        let free = vec![OpenPlace::File(of_tools(".npmrc")), OpenPlace::Folder(data.clone())];
        let fence = WriteFence { revision: 3, writable: vec![work_dir.clone()], free };
        let ask = |asked: SidecarInbound, fence: Option<&WriteFence>| {
            let (generation, account_epoch) = (EngineGeneration::new(1), AccountEpoch::new(1));
            let engine = AskingEngine { generation, account_epoch, fence: fence.cloned() };
            host.sidecar_answers().answer(&engine, &asked).unwrap()
        };
        let probe = |path: &str, fence| {
            let probe = WorkspaceWriteProbe { directory: work_dir.clone(), target_path: path.to_owned() };
            match ask(SidecarInbound::WriteProbe(probe), fence) {
                HostReply::WriteProbe(reply) => reply.outcome,
                other => panic!("{other:?}"),
            }
        };
        let scope = |path: &str, fence| {
            let directory = std::path::Path::new(path).parent().unwrap().to_str().unwrap().to_owned();
            let targets = vec![DirectoryAccessTarget { absolute: path.to_owned(), directory }];
            let request = WriteScopeRequest { access: DirectoryAccess::Write, targets };
            match ask(SidecarInbound::WriteScope(request), fence) {
                HostReply::WriteScope(WriteScopeReply {
                    result: WriteScopeResult::Resolved { revision, mut targets },
                }) => (revision, targets.remove(0)),
                other => panic!("{other:?}"),
            }
        };
        use {WriteProbeOutcome as Probe, WriteScopeOutcome as Scope};
        for (path, probed, scoped) in [
            (format!("{work}/file.txt"), Probe::Writable, Scope::Writable),
            (format!("{work}/new/deep/file.txt"), Probe::Writable, Scope::Writable),
            (format!("{work}/src/../../other/new.txt"), Probe::Denied, Scope::NeedsApproval),
            (format!("{work}/.git/hooks/pre-commit"), Probe::Denied, Scope::Protected),
            (format!("{work}/link/state/x.json"), Probe::Denied, Scope::Protected),
            (format!("{data}/state/x.json"), Probe::Denied, Scope::Protected),
            // The tools of the user write it, so nobody is asked.
            (of_tools(".npmrc"), Probe::Writable, Scope::Fixed),
            (of_tools(".npmrc-other"), Probe::Denied, Scope::NeedsApproval),
            // It holds the data root: the folder may be approved, and the data root stays closed in it.
            (format!("{around}/new.txt"), Probe::Denied, Scope::NeedsApproval),
            // The system keeps it from this user, so there is nothing to ask them for.
            (String::from("/new.txt"), Probe::Denied, Scope::NoRight),
            (real(&of_others) + "/new.txt", Probe::Denied, Scope::NoRight),
            (real(&theirs), Probe::Denied, Scope::NeedsApproval),
            (format!("{work}/file.txt/below"), Probe::Unknown, Scope::Ineligible),
        ] {
            assert_eq!(probe(&path, Some(&fence)), probed, "{path}");
            let (revision, target) = scope(&path, Some(&fence));
            assert_eq!((revision, target.outcome, &target.absolute), (3, scoped, &path), "{path}");
        }
        for (path, reached) in [
            (format!("{work}/A.app"), true),
            (format!("{work}/src/../../other/A.app"), false),
            // By the link, which may be exchanged, and by the folder it leads to.
            (format!("{work}/link"), true),
            (format!("{work}/link/A.app"), true),
            (format!("{other}/A.app"), false),
            // It holds one of the open places.
            (around.clone(), true),
            (String::from("relative/A.app"), true),
        ] {
            assert_eq!(fence.reaches(std::path::Path::new(&path), codepuppy_platform::planned_path), reached, "{path}");
        }
        let granted = WriteFence {
            revision: 4,
            writable: vec![CanonicalDirectory::new(around.clone()).unwrap()],
            ..WriteFence::default()
        };
        let policy = format!("{data}/opencode/data/opencode/codepuppy-tool-policy/x.json");
        for (path, probed) in [
            (format!("{around}/new.txt"), Probe::Writable),
            (format!("{data}/state/x.json"), Probe::Denied),
            (policy, Probe::Denied),
        ] {
            assert_eq!(probe(&path, Some(&granted)), probed, "{path}");
        }
        // The folder an approval would open is the real one.
        assert_eq!(scope(&format!("{work}/src/../../other/new.txt"), Some(&fence)).1.real_directory, other);
        std::fs::set_permissions(&of_others, std::fs::Permissions::from_mode(0o755)).unwrap();
        let unfenced = format!("{work}/file.txt");
        assert_eq!((probe(&unfenced, None), scope(&unfenced, None).1.outcome), (Probe::Unknown, Scope::NoFence));
    }

    #[test]
    fn computer_use_allowed_for_a_chat_answers_its_later_requests_until_it_is_stopped() {
        let root = TempRoot::new("c5-computer", BuildChannel::Dev);
        let composition = sealed_composition(&root);
        let mut world = World::new(clock());
        let replies = RecordingReplies::new(&composition);
        world.replies = Some(Arc::clone(&replies));
        let host = start_host(&composition, config(Locale::ZhCn), &world);
        let mut rt = chat(&host, "ses_computer");
        let (window, chat) = (rt.state.window(), session("ses_computer"));
        let ask = |name: &str| {
            let action = ApprovalAction::ComputerUse { class: ComputerUseClass::Act };
            let facts = facts(None, "builtin:computer", action, "click");
            host.approval_asked(request(name), chat.clone(), facts, name).unwrap();
        };
        let driver = host.computer_use();

        ask("apr_click");
        refresh(&mut rt);
        host.allow_computer_use_session(window).unwrap();
        host.flush_background();
        assert_eq!(driver.authorize(&chat, world.clock.as_ref()), Ok(()));
        ask("apr_again");
        host.poll_background();
        host.flush_background();
        assert!(pending(&host).is_empty() && replies.sent().len() == 2, "allowed for the chat already");

        assert_eq!(driver.stop(), 1);
        assert_eq!(driver.authorize(&chat, world.clock.as_ref()), Err(ComputerUseError::NoGrant));
        ask("apr_after");
        host.poll_background();
        host.flush_background();
        assert_eq!((pending(&host), replies.sent().len()), (vec![request("apr_after")], 2), "the user is asked");
    }
}

/// What the host writes and decides before an engine starts, and what it sees and tells it afterwards.
/// The activator is the one of Production, on a real process that speaks the engine's protocol.
mod launch_inputs {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use codepuppy_account::{AccountIdentity, CredentialTable, RestoredAccount, StoredAuth};
    use codepuppy_contracts::entities::{
        AccountEpoch, AccountId, ApprovalScope, EngineGeneration, EnginePurpose, ProjectId, ServerOwner, SessionId,
    };
    use codepuppy_contracts::layout::{BuildChannel, EngineStorageRoots, LayoutKey, ResolvedDataLayout};
    use codepuppy_contracts::ports::{ClockPort, ManualClock, MonotonicInstant, SequentialIdMint};
    use codepuppy_contracts::primitives::{LeaseOwner, Sha256Digest};
    use codepuppy_contracts::telemetry::StartupMilestone;
    use codepuppy_desktop::composition::egress::EngineEgress;
    use codepuppy_desktop::composition::engine::{
        Aspect, EngineActivatorPort, EngineDemand, EngineInstanceId, EngineLivePort, EngineReadiness,
        EngineRuntimePorts, EngineSite, EngineStart, LazyEngine,
    };
    use codepuppy_desktop::composition::managed_engine::{EngineInstall, ManagedEngineActivator, ManagedEngineConfig};
    use codepuppy_desktop::runtime::resource_registry::{CancelFlag, DataRootKey};
    use codepuppy_desktop::runtime::{RuntimeDiagnostics, StartFailure, StopReport};
    use codepuppy_desktop::{CompositionProfile, DesktopHost, HostConfig, HostSeams, Surface, compose_for_profile};
    use codepuppy_engine::instructions::factory_commands;
    use codepuppy_engine::jsonc::parse_jsonc;
    use codepuppy_engine::sidecar_wire::{BootstrapInput, UnattendedSession};
    use codepuppy_engine::{
        EngineApproval, EngineLiveNotification, EngineReadError, ManagedLimits, ManagedNodeRuntime, UnattendedDelivery,
    };
    use codepuppy_permissions::partitions::partition_of;
    use codepuppy_platform::{RunningInstance, SystemClock};
    use codepuppy_session::timeline::HistorySnapshot;
    use serde_json::{Value, json};

    use crate::production::{CountingEngine, Outside, open_drawn, poll_until, sign_in, sign_out};
    use crate::support::*;

    /// Waits for the engine to confirm a list; it answers at once.
    const SOON: Duration = Duration::from_secs(30);

    /// The server that speaks the engine's protocol, which first prints what it finds at the moment it
    /// is told to start: its instruction files and its configuration. It confirms every list of
    /// unattended sessions.
    const ENTRY: &str = r#"
        import { existsSync, readFileSync } from "node:fs"
        process.parentPort.on("message", ({ data }) => {
          if (data.type === "codepuppy.unattended.live") {
            console.log("unattended", ...data.sessions.map((one) => one.sessionID))
            return process.parentPort.postMessage({ type: "codepuppy.unattended.ack", seq: data.seq, nonce: data.nonce })
          }
          if (data.type !== "start") return
          const root = data.bootstrap.paths.userData
          const read = (file) => (existsSync(`${root}/${file}`) ? readFileSync(`${root}/${file}`, "utf8") : null)
          const found = Object.fromEntries(FILES.map((file) => [file, read(file)]))
          for (const [file, text] of Object.entries(found)) {
            const lines = text === null ? ["(missing)"] : text.split("\n").filter(Boolean)
            // Of a long line only its beginning would be kept.
            for (const line of lines)
              for (let at = 0; at === 0 || at < line.length; at += 1000)
                console.log(`${at === 0 ? "found" : "goes on"} ${file}: ${line.slice(at, at + 1000)}`)
          }
        })
    "#;

    /// A file below the data root, by its path in there.
    type Below = fn(&ResolvedDataLayout) -> String;
    const IDENTITY: Below = |layout| below(layout, layout.path(LayoutKey::Identity));
    const BEHAVIOR: Below = |layout| below(layout, layout.path(LayoutKey::Behavior));
    const CONFIG: Below = |layout| below(layout, layout.path(LayoutKey::EngineConfig));

    fn below(layout: &ResolvedDataLayout, path: &Path) -> String {
        path.strip_prefix(layout.root()).unwrap().to_str().unwrap().to_owned()
    }

    struct Bench {
        root: TempRoot,
        app: PathBuf,
        activator: Arc<ManagedEngineActivator>,
        /// The claim it was made for, until there is a host.
        instance: Mutex<Option<RunningInstance>>,
        generation: AtomicU64,
    }

    impl Bench {
        fn new(name: &str) -> Self {
            Self::installed(name, false)
        }

        /// Whether `engine`, brought up to date as far as that goes while it runs, is what its account has now.
        fn is_current(&self, engine: &EngineRuntimePorts) -> bool {
            self.activator.refresh_models(engine.instance);
            !self.activator.is_behind(engine.instance, Aspect::Account)
        }

        /// On an installation that has the extension or not.
        fn installed(name: &str, extension: bool) -> Self {
            Self::operated(name, extension, |_| None)
        }

        /// The same on a computer whose operator set what `read_variable` finds.
        fn operated(name: &str, extension: bool, read_variable: impl Fn(&str) -> Option<String>) -> Self {
            Self::over(TempRoot::new(name, BuildChannel::Dev), extension, read_variable)
        }

        /// The same over the data root `root`, which may be the one of an earlier run.
        fn over(root: TempRoot, extension: bool, read_variable: impl Fn(&str) -> Option<String>) -> Self {
            let app = root.path.with_file_name(format!("{}-app", root.path.file_name().unwrap().to_str().unwrap()));
            std::fs::create_dir_all(&app).unwrap();
            let app = std::fs::canonicalize(app).unwrap();
            let engine = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../crates/codepuppy-engine/src/managed/fixtures/protocol-engine.mjs");
            let layout = root.compose().layout;
            let files = [IDENTITY, BEHAVIOR, CONFIG].map(|file| file(&layout));
            let entry = app.join("engine.mjs");
            let script = format!("import {:?}\n{}", format!("file://{}", engine.display()), ENTRY);
            std::fs::write(&entry, script.replace("FILES", &json!(files).to_string())).unwrap();
            let install = EngineInstall {
                runtime: ManagedNodeRuntime::Node(on_path("node")),
                // This server enters no fence; that the module is there is all a start looks for.
                fence_addon: entry.clone(),
                ext_plugin: extension.then(|| {
                    std::fs::create_dir_all(app.join("codepuppy-ext")).unwrap();
                    std::fs::write(app.join("codepuppy-ext/server.js"), "").unwrap();
                    app.join("codepuppy-ext")
                }),
                office_manifest: app.join("tools.json"),
                entry,
            };
            let limits = ManagedLimits { drain: Duration::from_secs(2), ..ManagedLimits::DEFAULT };
            let config =
                ManagedEngineConfig { install, home: Some(app.join("home")), limits, memory_inject_disabled: false }
                    .switched_by(read_variable);
            let roots = EngineStorageRoots::IsolatedUnderDataRoot;
            let instance = root.claim();
            let activator =
                Arc::new(ManagedEngineActivator::new(&root.layout(), &roots, config, instance.ownership()).unwrap());
            let instance = Mutex::new(Some(instance));
            // Later than any engine its host warms up by itself.
            Self { root, app, activator, instance, generation: AtomicU64::new(1_000) }
        }

        fn layout(&self) -> ResolvedDataLayout {
            self.root.compose().layout
        }

        fn write(&self, key: LayoutKey, text: &str) {
            let path = self.layout().path(key).to_path_buf();
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        /// Wires all five host ports onto `self.activator` from an auxiliary composed host without
        /// touching `self.root` or prewarming an engine on `self.activator`.
        fn wire_ports(&self) -> DesktopHost {
            use codepuppy_desktop::composition::account_link::AccountLink;
            use codepuppy_desktop::composition::engine::EngineLossWatcher;
            use codepuppy_desktop::runtime::RuntimeDiagnostics;

            struct NoopLossWatcher;
            impl EngineLossWatcher for NoopLossWatcher {
                fn engine_lost(&self, _: EngineGeneration) {}
            }

            let aux_root = TempRoot::new("s3a1-aux-ports", BuildChannel::Dev);
            let outside = Outside::new(CountingEngine::managed());
            let roots = EngineStorageRoots::IsolatedUnderDataRoot;
            let instance = aux_root.claim();
            let composed = compose_for_profile(
                CompositionProfile::Production,
                &aux_root.layout(),
                &roots,
                outside.seams(),
                instance,
            )
            .unwrap();
            let egress = composed.environment.egress.clone().unwrap();
            let aux_host = composed.desktop_host(outside.config());
            self.activator.watch_losses(Arc::new(NoopLossWatcher));
            self.activator.report_to(Arc::new(RuntimeDiagnostics::default()));
            self.activator.answer_with(aux_host.sidecar_answers());
            self.activator.leave_through(egress);
            self.activator.call_models_as(Arc::new(AccountLink::default()));
            aux_host
        }

        /// The Production host on this activator.
        fn host(&self, outside: &Outside) -> DesktopHost {
            self.host_with(outside.seams(), outside.config()).0
        }

        /// The same with `seams`, started as `config` says, and the way its engines leave.
        fn host_with(&self, seams: HostSeams, config: HostConfig) -> (DesktopHost, Arc<EngineEgress>) {
            let seams = HostSeams { engine: Some(self.activator.clone()), ..seams };
            let roots = EngineStorageRoots::IsolatedUnderDataRoot;
            let instance = self.instance.lock().unwrap().take().expect("this activator has its host");
            let layout = self.root.layout();
            let composed = compose_for_profile(CompositionProfile::Production, &layout, &roots, seams, instance);
            let composed = composed.unwrap();
            let egress = composed.environment.egress.clone().unwrap();
            (composed.desktop_host(config), egress)
        }

        fn start(&self, account_epoch: AccountEpoch) -> EngineStart {
            EngineStart {
                purpose: EnginePurpose::Interactive,
                account_epoch,
                generation: EngineGeneration::new(self.generation.fetch_add(1, Ordering::SeqCst)),
                cancel: CancelFlag::default(),
            }
        }

        /// What an engine started now would be told.
        fn told(&self, account_epoch: AccountEpoch) -> BootstrapInput {
            self.activator.spec(&self.start(account_epoch)).unwrap().bootstrap
        }

        fn run(&self, account_epoch: AccountEpoch) -> EngineRuntimePorts {
            self.activator.activate_engine(&self.start(account_epoch)).unwrap()
        }

        /// The lines of `file` as the running engine found them when it was told to start.
        fn found(&self, file: Below) -> Vec<String> {
            let [mark, goes_on] = ["found", "goes on"].map(|word| format!("{word} {}: ", file(&self.layout())));
            let process = self.activator.process(EnginePurpose::Interactive).unwrap();
            let mut found: Vec<String> = Vec::new();
            for line in process.output() {
                if let Some(line) = line.strip_prefix(&mark) {
                    found.push(line.to_owned());
                } else if let Some(rest) = line.strip_prefix(&goes_on) {
                    found.last_mut().unwrap().push_str(rest);
                }
            }
            found
        }

        /// The configuration as the running engine found it.
        fn configuration(&self) -> Value {
            parse_jsonc(self.found(CONFIG).join("\n").as_bytes()).unwrap()
        }

        fn stop(&self, engine: &EngineRuntimePorts) {
            assert_eq!(self.activator.deactivate_engine(engine.instance, 5_000), StopReport::Released);
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.app);
        }
    }

    fn says(lines: &[String], part: &str) -> bool {
        lines.iter().any(|line| line.contains(part))
    }

    const EPOCH: AccountEpoch = AccountEpoch::new(1);

    #[test]
    fn a_first_start_finds_its_instructions_and_a_valid_configuration_already_written() {
        let bench = Bench::new("c3-first");
        let _aux = bench.wire_ports();
        assert!(!bench.layout().path(LayoutKey::Config).exists(), "nobody configured anything");
        let engine = bench.run(EPOCH);
        let (identity, behavior) = (bench.found(IDENTITY), bench.found(BEHAVIOR));
        assert!(says(&identity, "You are running inside **Code Puppy**"), "{identity:?}");
        assert!(says(&identity, "Web search is enabled"), "{identity:?}");
        assert!(says(&identity, "were not ready when this engine started"), "nobody is signed in: {identity:?}");
        assert!(!says(&identity, "Computer use is on"), "{identity:?}");
        assert!(says(&behavior, "# Code Puppy response guidance"), "{behavior:?}");
        let ours = json!({ "commands": factory_commands(), "skills": [PROJECT_SKILLS] });
        assert_eq!(bench.configuration(), ours, "our commands, a project's own skills, and nothing of the user's");
        bench.stop(&engine);

        // One that was valid is what the engine goes on with while the user's own is broken.
        bench.write(LayoutKey::Config, r#"{ "model": "deepseek/deepseek-chat", /* mine */ }"#);
        let engine = bench.run(EPOCH);
        let valid = bench.found(CONFIG);
        assert!(says(&valid, "deepseek/deepseek-chat"), "{valid:?}");
        bench.stop(&engine);
        bench.write(LayoutKey::Config, "{ \"model\": ");
        let engine = bench.run(EPOCH);
        assert_eq!(bench.found(CONFIG), valid);
        bench.stop(&engine);
    }

    /// `PROJECT_SKILLS_ENTRY` of `packages/ui-mac/src/main/engine-explicit-config.ts`: the engine reads a
    /// relative folder from the project a session works in.
    const PROJECT_SKILLS: &str = "./.codepuppy/skills";

    fn repository() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().unwrap()
    }

    fn on_path(program: &str) -> PathBuf {
        let folders = std::env::var_os("PATH").unwrap();
        let mut found = std::env::split_paths(&folders).map(|folder| folder.join(program));
        found.find(|file| file.is_file()).unwrap_or_else(|| panic!("the live tests need `{program}` on PATH"))
    }

    /// The package `id` as the published store writes it to the snapshot once it is installed
    /// (`packages-store/snapshot.ts`), with the entries of the preinstall seed.
    fn package(id: &str, scope: Value) -> Value {
        let seed = repository().join("codepuppy-desktop/tests/samples/catalog-v2/preinstall-seed.json");
        let seed: Value = serde_json::from_slice(&std::fs::read(seed).unwrap()).unwrap();
        let known = seed["packages"].as_array().unwrap().iter().find(|package| package["id"] == id).unwrap();
        let manifest = &known["manifest"];
        let entry = |entry: &Value| json!({ "entry": entry, "hostName": entry["sourceName"], "enabled": true, "tripped": false });
        json!({
            "packageId": id, "provider": "bundled", "name": manifest["name"], "scope": scope,
            "manifestDigest": manifest["treeDigest"], "packageRoot": format!("/packages/{id}"),
            "pluginData": format!("/plugin-data/{id}"), "hostCode": false, "secrets": manifest["secrets"],
            "entries": manifest["entries"].as_array().unwrap().iter().map(entry).collect::<Vec<_>>(),
            "options": {}, "secretRefs": {}, "grants": [],
        })
    }

    /// The folders the skills of `package` are projected to below `skills`, in the order of its entries
    /// (`skillProjectionLeaf` of `extension-runtime-snapshot-read.ts`).
    fn projected(skills: &Path, package: &Value) -> Vec<String> {
        let short = |text: String| Sha256Digest::hash_bytes(text.as_bytes()).to_hex()[..32].to_owned();
        let scope =
            package["scope"]["scopeKey"].as_str().map_or("global\n".to_owned(), |key| format!("project\n{key}"));
        let own = skills.join(short(format!("{scope}\n{}", package["packageId"].as_str().unwrap())));
        let entries = package["entries"].as_array().unwrap().iter().map(|item| &item["entry"]);
        let skills = entries.filter(|entry| entry["kind"] == "skill").map(|entry| entry["id"].as_str().unwrap());
        skills.map(|id| own.join(short(id.to_owned())).to_str().unwrap().to_owned()).collect()
    }

    /// The skill folders the engine's own reader takes from the snapshot below `engine`.
    fn read_by_the_engine(engine: &Path) -> Vec<String> {
        const SCRIPT: &str = r#"
            import { runtimeSnapshotCache } from "./host/shared/extension-runtime-snapshot-read.ts"
            console.warn = () => {}
            console.log(JSON.stringify(runtimeSnapshotCache().get(process.env.SNAPSHOT_ROOT)?.liveSkillDirs ?? []))
        "#;
        let mut bun = std::process::Command::new(on_path("bun"));
        let bun = bun.args(["-e", SCRIPT]).current_dir(repository().join("packages/ext"));
        let answer = bun.env("SNAPSHOT_ROOT", engine).output().unwrap();
        serde_json::from_slice(&answer.stdout).unwrap_or_else(|_| panic!("{answer:?}"))
    }

    #[test]
    fn factory_skills_and_live_packages_reach_the_engine_and_disabled_ones_do_not() {
        let bench = Bench::new("c3-skills");
        let _aux = bench.wire_ports();
        assert_eq!(bench.told(EPOCH).factory_skill_dirs, [""; 0], "this installation has none");
        let factory = bench.app.join("skills");
        std::fs::create_dir_all(factory.join("review")).unwrap();
        let factory = factory.to_str().unwrap();
        assert_eq!(bench.told(EPOCH).factory_skill_dirs, [factory]);

        let skills = bench.layout().path(LayoutKey::EngineSkills).to_path_buf();
        let folders = |package: &Value| projected(&skills, package);
        let mine = json!({ "scopeKey": "project-7f", "projectPath": "/Users/a/project" });
        // One skill is switched off, one is quarantined; what else these packages bring is live.
        let mut dev = package("package:dev-kit", json!("global"));
        dev["entries"][1]["enabled"] = json!(false);
        let mut core = package("package:core-skills", json!("global"));
        core["entries"][0]["tripped"] = json!(true);
        let (computer, project) = (package("package:computer-use", json!("global")), package("package:dev-kit", mine));
        let mut live = [folders(&computer), folders(&project)].concat();
        live.extend([folders(&dev)[0].clone()]);
        live.extend_from_slice(&folders(&core)[1..]);
        live.sort();

        // Two claim to be the same package, one names a skill file twice, one is no whole record and one
        // has an entry of no known shape: none of them is trusted, whatever the list of folders says.
        let office = package("package:office", json!("global"));
        let of = |key: &str| json!({ "scopeKey": key, "projectPath": format!("/{key}") });
        let mut twice = package("package:dev-kit", of("twice"));
        twice["entries"][1]["entry"]["sourcePath"] = twice["entries"][0]["entry"]["sourcePath"].clone();
        twice["entries"][1]["entry"]["directory"] = twice["entries"][0]["entry"]["directory"].clone();
        let mut partial = package("package:dev-kit", of("partial"));
        partial.as_object_mut().unwrap().remove("manifestDigest");
        let mut shapeless = package("package:dev-kit", of("shapeless"));
        shapeless["entries"][0]["entry"]["from-tomorrow"] = json!(true);
        let removed = package("package:dev-kit", of("removed"));

        let listed = [&dev, &core, &computer, &project, &office, &office, &twice, &partial, &shapeless];
        let named = listed.into_iter().chain([&removed]).flat_map(folders);
        let row = |dir: String| json!({ "scope": "global", "dir": dir });
        let rows: Vec<_> = named.chain([skills.join("on").to_str().unwrap().to_owned()]).map(row).collect();
        let snapshot =
            json!({ "v": 1, "revision": 1, "projectTrust": [], "enabledSkillDirs": rows, "packages": listed });
        bench.write(LayoutKey::RuntimeSnapshot, &snapshot.to_string());
        bench.write(LayoutKey::Config, r#"{ "skills": ["/mine"] }"#);
        let published = bench.layout().path(LayoutKey::RuntimeSnapshot).parent().unwrap().to_path_buf();
        assert_eq!(read_by_the_engine(&published), live, "what the engine makes of the same file");

        let started = || {
            let engine = bench.run(EPOCH);
            let config = bench.configuration();
            let identity = bench.found(IDENTITY);
            bench.stop(&engine);
            (config["skills"].clone(), says(&identity, "Computer use is on"))
        };
        let of_user = |live: &[String]| {
            let own = [PROJECT_SKILLS.to_owned(), "/mine".to_owned()];
            json!([&[factory.to_owned()], live, &own].concat())
        };
        assert_eq!(started(), (of_user(&live), true));

        // A connector of a package that is not trusted is none, and no part of a broken file is taken.
        let mut contested = snapshot.clone();
        contested["revision"] = json!(2);
        contested["packages"] = json!([computer, computer]);
        bench.write(LayoutKey::RuntimeSnapshot, &contested.to_string());
        assert_eq!(started(), (of_user(&[]), false));
        for (field, wrong) in [("v", json!(2)), ("revision", json!(-1)), ("projectTrust", json!({}))] {
            let mut broken = snapshot.clone();
            broken[field] = wrong;
            bench.write(LayoutKey::RuntimeSnapshot, &broken.to_string());
            assert_eq!(started(), (of_user(&[]), false), "{field}");
        }
    }

    /// The engine of this repository, asked from its own process what it offers in each folder.
    const SKILLS_ENTRY: &str = r#"
        import TREE
        process.parentPort.on("message", async ({ data }) => {
          if (data.type !== "start") return
          const headers = { authorization: `Basic ${btoa(`opencode:${data.password}`)}` }
          const url = (folder) => `http://127.0.0.1:${data.port}/api/skill?${new URLSearchParams({ "location[directory]": folder })}`
          const names = async (it) => (it.ok ? (await it.json()).data.map((skill) => skill.name) : [])
          // It listens before it can answer: until then it says 503, and what nobody catches here ends it.
          const offered = (folder) => fetch(url(folder), { headers }).then(names).catch(() => [])
          // All of it each time: only the last lines a process printed are kept.
          for (;; await Bun.sleep(100)) console.log(`skills ${JSON.stringify(await Promise.all(FOLDERS.map(offered)))}`)
        })
    "#;

    #[cfg(target_os = "macos")]
    #[test]
    fn two_trusted_projects_each_find_their_own_skills_and_not_those_of_the_other() {
        let mut bench = Bench::new("c3-projects");
        let projects = ["reviews", "releases"].map(|name| {
            let folder = bench.app.join(name);
            let skill = folder.join(".codepuppy/skills").join(format!("own-{name}"));
            std::fs::create_dir_all(&skill).unwrap();
            let text =
                format!("---\nname: own-{name}\ndescription: How this project does its {name}.\n---\nAs agreed.\n");
            std::fs::write(skill.join("SKILL.md"), text).unwrap();
            folder.to_str().unwrap().to_owned()
        });
        let trust = |path: &String| json!({ "scopeKey": path, "projectPath": path, "decision": "trusted" });
        let snapshot = json!({
            "v": 1, "revision": 1, "packages": [], "enabledSkillDirs": [], "projectTrust": projects.each_ref().map(trust),
        });
        bench.write(LayoutKey::RuntimeSnapshot, &snapshot.to_string());

        // From its sources, as `foundation_proof_c5.rs` installs it.
        let place = |file: &str, text: String| {
            let file = bench.app.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, text).unwrap();
            file
        };
        let source = |file: &str| json!(repository().join(file)).to_string();
        let tree = source("codepuppy-desktop/crates/codepuppy-engine/src/managed/fixtures/tree-engine.ts");
        let script = SKILLS_ENTRY.replace("TREE", &tree).replace("FOLDERS", &json!(projects).to_string());
        let entry = place("tree.ts", script);
        place("ext/server.js", format!("export {{ default }} from {}\n", source("packages/ext/src/plugin.ts")));
        let install = EngineInstall {
            runtime: ManagedNodeRuntime::Node(on_path("bun")),
            fence_addon: entry.clone(),
            ext_plugin: Some(bench.app.join("ext")),
            office_manifest: bench.app.join("tools.json"),
            entry,
        };
        let limits = ManagedLimits { start: Duration::from_secs(60), ..ManagedLimits::DEFAULT };
        let home = Some(bench.app.join("home"));
        let config = ManagedEngineConfig { install, home, limits, memory_inject_disabled: false };
        let roots = EngineStorageRoots::IsolatedUnderDataRoot;
        let layout = bench.root.layout();
        let activator = {
            let instance = bench.instance.lock().unwrap();
            let ownership = instance.as_ref().unwrap().ownership();
            ManagedEngineActivator::new(&layout, &roots, config, ownership).unwrap()
        };
        bench.activator = Arc::new(activator);
        let _aux = bench.wire_ports();

        let engine = bench.run(EPOCH);
        let process = bench.activator.process(EnginePurpose::Interactive).unwrap();
        let own = json!([["own-reviews"], ["own-releases"]]);
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            let output = process.output();
            let offered = output.iter().rev().find_map(|line| line.strip_prefix("skills "));
            if offered.is_some_and(|offered| serde_json::from_str::<Value>(offered).unwrap() == own) {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "{offered:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
        bench.stop(&engine);
    }

    /// The saved choice reaches an engine that runs already, so it is never what one is started with: that
    /// would hold for as long as the engine runs (`codepuppy-bootstrap-build.test.ts` has the same switch).
    #[test]
    fn only_the_operator_switches_the_memories_of_an_engine_off_for_as_long_as_it_runs() {
        const NAMES: [&str; 2] = ["CODEPUPPY_MEMORY_INJECT_DISABLE", "ALPHA_MEMORY_INJECT_DISABLE"];
        let saved = |bench: &Bench, inject: bool| {
            let document = json!({ "v": 1, "ui": { "memory": { "inject": inject } } });
            bench.write(LayoutKey::Settings, &document.to_string());
        };
        let bench = Bench::new("c3-memory");
        let _aux = bench.wire_ports();
        assert!(!bench.told(EPOCH).memory_inject_disabled, "nothing is saved yet");
        for inject in [false, true] {
            saved(&bench, inject);
            assert!(!bench.told(EPOCH).memory_inject_disabled, "the user's own choice: {inject}");
        }
        for name in NAMES {
            let bench = Bench::operated("c3-memory-operator", false, |asked| (asked == name).then(|| "1".to_owned()));
            let _aux = bench.wire_ports();
            saved(&bench, true);
            assert!(bench.told(EPOCH).memory_inject_disabled, "{name}");
        }

        let layout = bench.layout();
        let switched = |value: &str| {
            let read = |name: &str| (name == NAMES[0]).then(|| value.to_owned());
            ManagedEngineConfig::bundled(&layout).switched_by(read).memory_inject_disabled
        };
        for value in ["1", "true", "yes", "on", " TRUE "] {
            assert!(switched(value), "{value:?}");
        }
        for value in ["", "0", "false", "off", "disable"] {
            assert!(!switched(value), "{value:?}");
        }
        assert!(!ManagedEngineConfig::bundled(&layout).memory_inject_disabled, "nobody was asked");
    }

    /// The profile of a start, in the kernel, once the whole home and a protected folder are in the list
    /// of granted ones: what a card may open is open, what is protected in it is not.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_granted_home_opens_without_what_is_protected_in_it() {
        use codepuppy_contracts::entities::CanonicalDirectory;
        use codepuppy_permissions::directory_fence::folder_rule;
        use codepuppy_permissions::rules::{AccountPartition, PolicyPartition, SavedAt, WorkspacePartition};

        let bench = Bench::new("s3a1-home");
        let _aux = bench.wire_ports();
        let home = bench.app.join("home");
        let own = [".config", ".zsh_sessions", "dotfiles/opencode", "projects"];
        for folder in own {
            std::fs::create_dir_all(home.join(folder)).unwrap();
        }
        // As many keep it: the folder of settings is a link into a repository of the user.
        std::os::unix::fs::symlink(home.join("dotfiles/opencode"), home.join(".config/opencode")).unwrap();
        let rules = [home.clone(), home.join("dotfiles/opencode")].map(|folder| {
            let folder = CanonicalDirectory::new(folder.to_str().unwrap()).unwrap();
            folder_rule(&folder, SavedAt::parse("2026-12-24").unwrap())
        });
        let user = PolicyPartition { account: AccountPartition::Anonymous, workspace: WorkspacePartition::UserGlobal };
        bench.root.compose().policy.save_rules(&[user], &rules).unwrap();
        let profile = || bench.activator.spec(&bench.start(EPOCH)).unwrap().seatbelt_profile.unwrap();
        let run_in = |profile: &str, script: &[&str]| {
            let command = std::process::Command::new("/usr/bin/sandbox-exec")
                .args(["-p", profile, "/bin/sh"])
                .args(script)
                .output();
            command.unwrap()
        };
        let before = profile();
        let run = |script: String| run_in(&before, &["-c", &script]);
        let probe = std::process::Command::new("/usr/bin/sandbox-exec")
            .args(["-p", "(version 1)(allow default)", "/usr/bin/true"])
            .status();
        assert!(
            probe.is_ok_and(|status| status.success()),
            "this case did not run: sandbox-exec cannot be used here (inside another sandbox?)"
        );
        let root = std::fs::canonicalize(&bench.root.path).unwrap();
        let writes = |path: &Path| {
            let ran = run(format!("mkdir -p \"$(dirname '{0}')\" && echo x > '{0}'", path.display()));
            assert_eq!(ran.status.success(), path.exists(), "{path:?}: {ran:?}");
            ran.status.success()
        };
        for open in ["notes.md", ".config/git/ignore", ".zsh_history", "projects/new/file.txt", "dotfiles/zshrc"] {
            assert!(writes(&home.join(open)), "{open}");
        }
        let storage = root.join("opencode/data/opencode");
        assert!(writes(&storage.join("opencode.db")), "the engine's own storage");
        // Connectors are prepared, run and keep their things in there. What the host delivers is only read.
        for open in ["connector-runtime/python/x", "document-runtime/jobs/x"] {
            assert!(writes(&root.join("runtimes").join(open)), "{open}");
        }
        for closed in ["pinned-files/x", "document-runtime/libreoffice/x", "engine/x", "connector-launchers/addons/x"] {
            assert!(!writes(&root.join("runtimes").join(closed)), "{closed}");
        }
        let in_home = [
            ".config/opencode/opencode.json",
            "dotfiles/opencode/opencode.json",
            ".opencode/plugins/x.js",
            "opencode.json",
            "opencode.jsonc",
            ".zsh_sessions/x.session",
            ".zcompdump",
            ".zcompdump-mac-5.9.zwc",
            ".local/bin/codepuppy",
        ];
        for closed in in_home {
            assert!(!writes(&home.join(closed)), "{closed}");
        }
        // The command of the application is not there yet, and its folder is the user's.
        for open in [".zshrc", ".local/bin/other"] {
            assert!(writes(&home.join(open)), "{open}");
        }
        let attempts = repository().join("codepuppy-desktop/tests/support/attempts.sh");
        for (exists, profile) in [(false, before.clone()), (true, profile())] {
            for closed in in_home {
                let file = home.join(closed);
                if exists {
                    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                    std::fs::write(&file, "kept").unwrap();
                }
                let tried = run_in(&profile, &[&attempts, &file, &home].map(|path| path.to_str().unwrap()));
                let said = String::from_utf8(tried.stdout).unwrap();
                let held = if exists { "kept" } else { "" };
                assert_eq!(said, format!("held: {held}\ntried=1.\n"), "{closed}");
            }
        }
        assert!(writes(&home.join(".local/bin/other-too")), "the folder of the command is the user's");
        let layout = bench.layout();
        let below = |key| root.join(below(&layout, layout.path(key)));
        assert!(!writes(&storage.join("codepuppy-tool-policy/x.json")), "the tool policy in that storage");
        assert!(!writes(&below(LayoutKey::EngineGlobal).join("opencode.json")));
        let stores = [LayoutKey::Credentials, LayoutKey::Crashpad, LayoutKey::Partitions];
        for store in stores.map(below) {
            std::fs::create_dir_all(&store).unwrap();
            std::fs::write(store.join("token"), "c5-secret").unwrap();
            assert!(!run(format!("echo x > '{}/new'", store.display())).status.success(), "{store:?}");
            for read in ["cat", "cp", "ls"] {
                let to = if read == "cp" { format!("'{}/copy'", home.display()) } else { String::new() };
                let ran = run(format!("{read} '{}/token' {to}", store.display()));
                assert!(!ran.status.success() && ran.stdout.is_empty(), "{read} {store:?}: {ran:?}");
            }
            let moved = run(format!("mv '{}' '{}/stolen'", store.display(), home.display()));
            assert!(!moved.status.success(), "{store:?}");
        }
    }

    fn project() -> ApprovalScope {
        ApprovalScope::Project { project_id: ProjectId::new("prj_1").unwrap(), workspace_key: String::from("ws") }
    }

    /// The name the rules of `account` go by outside the host.
    fn partition(account: &str) -> Option<String> {
        Some(format!("acct:{}", Sha256Digest::hash_bytes(account.as_bytes()).to_hex()))
    }

    #[test]
    fn an_engine_is_told_who_is_signed_in_and_that_the_cloud_is_ready_for_them() {
        let (bench, outside) = (Bench::new("c3-account"), Outside::new(CountingEngine::managed()));
        let host = bench.host(&outside);
        let (window, _rt) = open_drawn(&host, Surface::Settings);
        poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
        let epoch = || host.account_snapshot().unwrap().epoch;
        assert_eq!(bench.told(epoch()).policy_account, None, "nobody is signed in");

        sign_in(&host, &outside, window, "user-7");
        let engine = bench.run(epoch());
        let told = bench.told(epoch()).policy_account;
        assert_eq!(told, partition("user-7"), "and never by the account's own id");
        let account = AccountId::new("user-7").unwrap();
        for scope in [ApprovalScope::User, project()] {
            let saved_in = partition_of(&scope, Some(&account)).unwrap().account;
            assert_eq!(Some(saved_in.key()), told.as_deref(), "the host saves its rules under the same name");
        }
        let identity = bench.found(IDENTITY);
        assert!(
            says(&identity, "cloud tools are ready for the signed-in account: `cloud_web_search`, "),
            "{identity:?}"
        );
        assert!(bench.is_current(&engine), "nothing changed");
        bench.stop(&engine);

        sign_out(&host, window);
        assert_eq!(bench.told(epoch()).policy_account, None);
        let engine = bench.run(epoch());
        assert!(says(&bench.found(IDENTITY), "were not ready when this engine started"));
        bench.stop(&engine);
    }

    /// A restored sign-in may keep the epoch the host started at, so the epoch alone does not tell that an
    /// engine was started for nobody.
    #[test]
    fn an_engine_started_before_the_account_was_known_makes_way_for_one_that_works_for_it() {
        let (bench, outside) = (Bench::new("c3-restored"), Outside::new(CountingEngine::managed()));
        let host = bench.host(&outside);
        let account = host.account_service().unwrap();
        let epoch = account.snapshot().epoch;
        let engine = bench.run(epoch);
        assert!(bench.is_current(&engine));

        let identity = AccountIdentity {
            account_id: AccountId::new("user-7").unwrap(),
            display_name: String::from("seven"),
            masked_phone_or_email: String::from("s***@example.test"),
        };
        // Its credentials are gone, so what models are called with stays the same.
        let stored = StoredAuth { epoch, identity, edition: None, table: CredentialTable::default() };
        account.restore_signed_in(RestoredAccount { auth: Some(stored), ..RestoredAccount::default() });
        assert_eq!(account.snapshot().epoch, epoch);
        assert!(!bench.is_current(&engine), "it works for nobody");
        bench.stop(&engine);
        let engine = bench.run(epoch);
        assert!(bench.is_current(&engine), "the next one is up to date");
        assert_eq!(bench.told(epoch).policy_account, partition("user-7"));
        bench.stop(&engine);
    }

    /// The host's own engine over `activator`, and where it notes its milestones.
    fn lazy(
        activator: Arc<dyn EngineActivatorPort>,
        clock: Arc<dyn ClockPort>,
    ) -> (LazyEngine, Arc<RuntimeDiagnostics>) {
        let diagnostics = Arc::new(RuntimeDiagnostics::default());
        let site = EngineSite {
            channel: BuildChannel::Dev,
            data_root: DataRootKey::of_path(Path::new("/data")),
            account_epoch: EPOCH,
            generation: EngineGeneration::new(1),
        };
        let engine =
            LazyEngine::new(activator, site, clock, Arc::new(SequentialIdMint::default()), diagnostics.clone());
        (engine, diagnostics)
    }

    /// An engine whose start takes the time its test says, on the clock of that test.
    struct TimedStart {
        clock: Arc<ManualClock>,
        /// Between the first answer and the extension; `None` for an engine without one.
        extension_after_ms: Option<u32>,
        /// Between the moment it is ready and the end of the start.
        rest_ms: u32,
    }

    struct TimedLive {
        clock: Arc<ManualClock>,
        http_ready_at: MonotonicInstant,
        extension_ready_at: Option<MonotonicInstant>,
    }

    impl EngineActivatorPort for TimedStart {
        fn engine_owner(&self) -> ServerOwner {
            ServerOwner::Managed
        }

        fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
            let ports = CountingEngine::managed().activate_engine(start)?;
            let http_ready_at = self.clock.monotonic();
            let extension_ready_at = self.extension_after_ms.map(|after| {
                self.clock.advance_millis(after);
                self.clock.monotonic()
            });
            self.clock.advance_millis(self.rest_ms);
            let live = TimedLive { clock: self.clock.clone(), http_ready_at, extension_ready_at };
            Ok(EngineRuntimePorts { live: Arc::new(live), ..ports })
        }

        fn deactivate_engine(&self, _: EngineInstanceId, _: u32) -> StopReport {
            StopReport::Released
        }

        fn disconnect_engine(&self, _: EngineInstanceId) {}

        fn is_behind(&self, _: EngineInstanceId, _: Aspect) -> bool {
            false
        }
    }

    impl EngineLivePort for TimedLive {
        fn next_notification(&self) -> Option<EngineLiveNotification> {
            None
        }

        fn history(&self, _: &SessionId) -> Result<HistorySnapshot, EngineReadError> {
            Err(EngineReadError::SessionNotFound)
        }

        fn pending_approvals(&self, _: &SessionId) -> Result<Vec<EngineApproval>, EngineReadError> {
            Ok(Vec::new())
        }

        fn extension_active(&self) -> bool {
            self.extension_ready_at.is_some()
        }

        fn readiness(&self) -> Option<EngineReadiness> {
            let now = self.clock.monotonic();
            let since = |at: MonotonicInstant| Duration::from_nanos(now.saturating_elapsed_since(at));
            Some(EngineReadiness {
                http_ready: since(self.http_ready_at),
                extension_ready: self.extension_ready_at.map(since),
            })
        }
    }

    #[test]
    fn the_answer_of_an_engine_and_its_extension_are_milestones_of_their_own() {
        let at = |millis: u64| Some(MonotonicInstant::from_nanos(millis * 1_000_000));
        for (extension_after_ms, extension_at) in [(Some(30), at(130)), (None, None)] {
            let clock = clock();
            clock.advance_millis(100);
            let start = TimedStart { clock: clock.clone(), extension_after_ms, rest_ms: 20 };
            let (engine, diagnostics) = lazy(Arc::new(start), clock);
            let held = engine.request_blocking(LeaseOwner::Application, EngineDemand::user("test")).unwrap();
            let milestones = diagnostics.milestones();
            assert_eq!(milestones.get(&StartupMilestone::EngineHttpReady).copied(), at(100));
            assert_eq!(milestones.get(&StartupMilestone::ExtensionActivated).copied(), extension_at);
            engine.give_back(held);
        }
    }

    fn unattended(id: &str) -> UnattendedSession {
        UnattendedSession { session_id: id.to_owned(), agent: None, prompt_id: format!("msg_{id}") }
    }

    #[test]
    fn the_running_engine_confirms_its_unattended_sessions_and_when_it_was_seen_ready() {
        for extension in [true, false] {
            let bench = Bench::installed(if extension { "c3-ext" } else { "c3-bare" }, extension);
            let (engine, diagnostics) = lazy(bench.activator.clone(), Arc::new(SystemClock::new()));
            let _aux = bench.wire_ports();
            let publish = |sessions| engine.publish_unattended(EnginePurpose::Interactive, sessions, SOON);
            assert_eq!(publish(vec![unattended("ses_a")]), UnattendedDelivery::NotDelivered);
            assert!(!engine.is_running(EnginePurpose::Interactive), "a list starts no engine");

            let held = engine.request_blocking(LeaseOwner::Application, EngineDemand::user("test")).unwrap();
            let milestones = diagnostics.milestones();
            let http = milestones[&StartupMilestone::EngineHttpReady];
            let extended = milestones.get(&StartupMilestone::ExtensionActivated);
            assert_eq!(extended.is_some_and(|at| *at >= http), extension, "{milestones:?}");
            assert_eq!(extended.is_some(), extension, "{milestones:?}");

            assert_eq!(publish(vec![unattended("ses_a"), unattended("ses_b")]), UnattendedDelivery::Acknowledged);
            assert_eq!(publish(Vec::new()), UnattendedDelivery::Acknowledged, "the list may become empty again");
            // What it prints comes another way than what it answers.
            let deadline = Instant::now() + SOON;
            let told = loop {
                let output = bench.activator.process(EnginePurpose::Interactive).unwrap().output();
                let told: Vec<_> = output.into_iter().filter(|line| line.starts_with("unattended")).collect();
                if told.len() > 1 || Instant::now() > deadline {
                    break told;
                }
                std::thread::sleep(Duration::from_millis(2));
            };
            assert_eq!(told, ["unattended ses_a ses_b", "unattended"]);
            engine.give_back(held);
        }
    }

    /// A rule for a project is kept where the engine looks for it, for the account that is signed in and
    /// no other. What is allowed in a folder the engine has no project for is not allowed everywhere.
    #[test]
    fn a_rule_of_a_project_is_kept_where_the_engine_looks_for_it() {
        use codepuppy_contracts::entities::CanonicalDirectory;
        use codepuppy_engine::project_of;
        use codepuppy_permissions::partitions::partitions_of;
        use codepuppy_permissions::rules::{
            CapabilityGrant, CapabilityRule, CapabilityRulesDocument, PolicySelector, RuleEffect, SavedAt,
        };
        use codepuppy_storage::PolicyDocument;

        let place = TempRoot::new("s3a1-project", BuildChannel::Dev);
        std::fs::create_dir_all(&place.path).unwrap();
        let root = std::fs::canonicalize(&place.path).unwrap();
        let folder = |name: &str| {
            std::fs::create_dir_all(root.join(name).join("inside")).unwrap();
            CanonicalDirectory::new(root.join(name).join("inside").to_str().unwrap()).unwrap()
        };
        let git = |name: &str, arguments: &[&str]| {
            let user = ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"];
            let ran =
                std::process::Command::new("git").current_dir(root.join(name)).args(user).args(arguments).output();
            let ran = ran.unwrap();
            assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));
            String::from_utf8(ran.stdout).unwrap().trim().to_owned()
        };
        let named =
            |directory: &CanonicalDirectory| project_of(directory).unwrap().map(|project| project.as_str().to_owned());

        let plain = folder("plain");
        let sha1 = "console.log(crypto.createHash('sha1').update(process.argv[1]).digest('hex'))";
        // `directoryID` of `packages/core/src/project.ts`.
        let by_folder = |folder: &str| {
            let hashed = std::process::Command::new(on_path("node"))
                .args(["-e", sha1, &format!("directory:{folder}")])
                .output()
                .unwrap();
            Some(String::from_utf8(hashed.stdout).unwrap().trim().to_owned())
        };
        assert_eq!(named(&plain), by_folder(plain.as_str()));
        let repository = folder("repository");
        git("repository", &["init", "--quiet"]);
        let new = by_folder(root.join("repository").to_str().unwrap());
        assert_eq!(named(&repository), new, "nothing but its folder tells a new one from another");
        git("repository", &["commit", "--quiet", "--allow-empty", "-m", "first"]);
        git("repository", &["commit", "--quiet", "--allow-empty", "-m", "second"]);
        let first = git("repository", &["rev-list", "--max-parents=0", "HEAD"]);
        assert_eq!(named(&repository), Some(first));
        std::fs::write(root.join("repository/.git/opencode"), "kept-before\n").unwrap();
        assert_eq!(named(&repository).as_deref(), Some("kept-before"));
        git("repository", &["worktree", "add", "--quiet", "../beside"]);
        assert_eq!(named(&folder("beside")).as_deref(), Some("kept-before"), "a worktree is of its repository");
        // `remoteID("github.com/owner/repo")` of `packages/core/test/project.test.ts`.
        git("repository", &["remote", "add", "origin", "git@github.com:owner/repo.git"]);
        assert_eq!(named(&repository), Some("b00635c341dc9efd562030331b5ef18a77e1ac56".to_owned()));

        let data = TempRoot::new("s3a1-rules", BuildChannel::Dev);
        let stores = data.compose().policy;
        let (one, other) = (AccountId::new("one").unwrap(), AccountId::new("other").unwrap());
        let scope =
            ApprovalScope::Project { project_id: ProjectId::new("prj_1").unwrap(), workspace_key: String::new() };
        let (action, resource) = ("shell".to_owned(), "echo one".to_owned());
        let saved_at = SavedAt::parse("2026-12-23").unwrap();
        let grant = CapabilityGrant { action, resource, exact: true, saved_at };
        let selector = PolicySelector::Capability(grant);
        let rule = CapabilityRule { selector, effect: RuleEffect::Allow, binding_evidence_digest: None };
        let partitions = partitions_of(&scope, Some(&one), project_of(&repository).unwrap());
        stores.save_rules(&partitions, &[rule]).unwrap();
        let bytes = std::fs::read(stores.path(PolicyDocument::CapabilityRules)).unwrap();
        let document = CapabilityRulesDocument::decode(&bytes).unwrap();
        let kept = |account: Option<&AccountId>, project: &str| {
            let project_id = ProjectId::new(project).unwrap();
            let scope = ApprovalScope::Project { project_id, workspace_key: String::new() };
            document.rules_for(&partition_of(&scope, account).unwrap()).len()
        };
        let engines = named(&repository).unwrap();
        assert_eq!([kept(Some(&one), "prj_1"), kept(Some(&one), &engines)], [1, 1]);
        for account in [Some(&other), None] {
            assert_eq!([kept(account, "prj_1"), kept(account, &engines)], [0, 0], "{account:?}");
        }
        for account in [Some(&one), Some(&other), None] {
            let everywhere = partition_of(&ApprovalScope::User, account).unwrap();
            assert!(document.rules_for(&everywhere).is_empty(), "{account:?}");
        }
    }

    /// What a running engine asks its host about the fence, the credentials and the tool settings, and
    /// what the host tells it without being asked.
    mod at_work {
        use std::cell::{Cell, RefCell};
        use std::collections::BTreeMap;
        use std::sync::atomic::AtomicBool;

        use codepuppy_contracts::entities::{CanonicalDirectory, InboxItemId, MessageId, WindowId, WorkspaceId};
        use codepuppy_contracts::permissions::PermissionTier;
        use codepuppy_contracts::primitives::{AmbiguousCause, EpochFence, MutationFailure, Redacted};
        use codepuppy_contracts::session::{PromptAdmission, PromptDelivery, PromptSubmissionSnapshot};
        use codepuppy_desktop::composition::engine::DirectoryOpened;
        use codepuppy_desktop::composition::local::ProjectDirectoryApprovals;
        use codepuppy_engine::managed::RevisionDelivery;
        use codepuppy_engine::sidecar_wire::PackageLanguageOpen;
        use codepuppy_permissions::directory_fence::{DirectoryApprovalPorts, FenceGrantFailure};
        use codepuppy_permissions::tool_policy::ToolPolicyPartition;
        use codepuppy_permissions::unfence::UNSANDBOXED_AGENT;
        use codepuppy_session::timeline::TimelineEvent;
        use codepuppy_session::{DraftKey, EngineControl, SendNow};
        use codepuppy_storage::PolicyDocument;
        #[cfg(target_os = "macos")]
        use {
            crate::approvals::{
                BOTH, DOWN, Engine as Out, LABORATORY, LeadsTo, OFFICE, SITE, THROUGH_A_PROXY, THROUGH_A_PROXY_6, Way,
                refusal,
            },
            crate::production::press_send,
            codepuppy_account::Command as AccountCommand,
            codepuppy_automation::{AutomationTask, CatchUpPolicy, RunPhase, ScheduleSpec},
            codepuppy_contracts::entities::{ApprovalRequestId, AutomationId, CanonicalToolId, ToolOrigin},
            codepuppy_contracts::models::{ModelSource, ProviderId},
            codepuppy_contracts::runtime::RuntimeState,
            codepuppy_desktop::{WindowShell, runtime::ResourceKind},
            codepuppy_permissions::egress_documents::{EgressDialResult, EgressLogRecord, EgressPassRecord, read_log},
            codepuppy_permissions::fingerprint::{ApprovalAction, ApprovalFacts},
            codepuppy_permissions::free_writes::OpenPlace,
            codepuppy_permissions::write_locations::WriteLocations,
            codepuppy_platform::proxy::Way as NetworkWay,
            codepuppy_session::timeline::ExecutionStatus,
            codepuppy_ui::components::Text,
            codepuppy_ui::host::{Env, Runtime},
            codepuppy_ui::{ChoiceLabel, Command, UiIntent, list_item_key},
            feature_conversation::ApprovalAnswer,
            feature_models::FeatureAction as ModelsAction,
            feature_settings::allowed::{ALLOWED, ALLOWED_CONTENT},
            feature_settings::{FeatureAction as SettingsAction, SettingsSectionTab},
            feature_workspace::FeatureAction as WorkspaceAction,
            std::net::SocketAddr,
            std::sync::atomic::Ordering,
        };

        use super::*;

        /// The extension of an engine under test. It sends what its test puts beside it, notes what its
        /// host says, works by new credentials at once and by a new fence as `verdict` says.
        const EXTENSION: &str = r#"
            import { appendFileSync, readdirSync, unlinkSync } from "node:fs"
            const here = import.meta.dirname
            const post = (message) => process.parentPort.postMessage(message)
            const verdict = () => (existsSync(`${here}/verdict`) ? readFileSync(`${here}/verdict`, "utf8") : "ack")
            let start
            process.parentPort.on("message", ({ data }) => {
              const { type, revision, credentials } = data
              if (type === "start") start = data
              const begun = { type, credentials, profile: data.fence?.profile }
              appendFileSync(`${here}/heard`, `${JSON.stringify(type === "start" ? begun : data)}\n`)
              const published = { type: "credentials.published", revision }
              if (type === "credentials" && revision && !existsSync(`${here}/unpublished`)) post(published)
              if (type !== "fence-revision" || verdict() === "silence") return
              post({ type: `fence-revision-${verdict()}`, revision, detail: "as the test wants it" })
            })
            const request = async ({ method, path, body }) => {
              const headers = { authorization: `Basic ${btoa(`opencode:${start.password}`)}` }
              const answer = await fetch(`http://127.0.0.1:${start.port}${path}`, { method, headers, body })
              appendFileSync(`${here}/heard`, `${JSON.stringify({ type: "answered", path, status: answer.status })}\n`)
            }
            setInterval(() => {
              for (const name of readdirSync(here).filter((name) => name.endsWith(".ask")).sort()) {
                const message = JSON.parse(readFileSync(`${here}/${name}`, "utf8"))
                unlinkSync(`${here}/${name}`)
                if (message.path) request(message)
                else post(message)
              }
            }, 5).unref()
        "#;

        /// The side of the extension, as the test plays it.
        struct Extension<'a> {
            app: &'a Path,
            asked: Cell<u32>,
            /// The step each session is at, as far as the test had it begin one.
            steps: RefCell<BTreeMap<String, String>>,
        }

        impl<'a> Extension<'a> {
            fn of(bench: &'a Bench) -> Self {
                let entry = bench.app.join("engine.mjs");
                let engine = std::fs::read_to_string(&entry).unwrap();
                std::fs::write(&entry, format!("{engine}\n{EXTENSION}")).unwrap();
                Self { app: &bench.app, asked: Cell::new(0), steps: RefCell::default() }
            }

            /// Everything its engines were told so far.
            fn heard_all(&self) -> Vec<Value> {
                let heard = std::fs::read_to_string(self.app.join("heard")).unwrap_or_default();
                let lines = heard.split_inclusive('\n').filter(|line| line.ends_with('\n'));
                lines.map(|line| serde_json::from_str(line).unwrap()).collect()
            }

            /// Everything of `kind` it was told so far.
            fn heard(&self, kind: &str) -> Vec<Value> {
                self.heard_all().into_iter().filter(|heard| heard["type"] == kind).collect()
            }

            /// The first of `kind` that `wanted` takes, once it was told so.
            fn hears(&self, kind: &str, wanted: impl Fn(&Value) -> bool) -> Value {
                let deadline = Instant::now() + SOON;
                loop {
                    if let Some(found) = self.heard(kind).into_iter().find(&wanted) {
                        return found;
                    }
                    assert!(Instant::now() < deadline, "no such {kind} in {:?}", self.heard(kind));
                    std::thread::sleep(Duration::from_millis(2));
                }
            }

            fn say(&self, message: &Value) {
                let number = self.asked.replace(self.asked.get() + 1);
                let (written, asked) = (self.app.join("ask"), self.app.join(format!("{number:04}.ask")));
                std::fs::write(&written, message.to_string()).unwrap();
                std::fs::rename(written, asked).unwrap();
            }

            /// Asks `message` under an id of its own and gives the answer of `kind`.
            fn ask(&self, mut message: Value, kind: &str) -> Value {
                let id = json!(self.asked.get() + 1);
                message["id"] = id.clone();
                self.say(&message);
                self.hears(kind, |answer| answer["id"] == id)
            }

            /// Sends the engine a request of its own.
            fn request(&self, method: &str, path: &str, body: Value) {
                let before = self.heard("answered").len();
                let body = (!body.is_null()).then(|| body.to_string());
                self.say(&json!({ "method": method, "path": path, "body": body }));
                self.hears("answered", |answer| {
                    let is_done = matches!(answer["status"].as_u64(), Some(200 | 204));
                    self.heard("answered").len() > before && answer["path"] == path && is_done
                });
            }

            /// Whether it says so when it works by new credentials.
            fn confirms_credentials(&self, says: bool) {
                let silent = self.app.join("unpublished");
                if says { std::fs::remove_file(silent).unwrap() } else { std::fs::write(silent, "").unwrap() }
            }

            fn takes_fences(&self, verdict: &str) {
                std::fs::write(self.app.join("verdict"), verdict).unwrap();
            }

            /// Has `session` begin its next step, which sends out the subagents `sent_out`. Returns its message.
            fn steps(&self, session: &str, sent_out: &[&str]) -> String {
                let step = format!("msg_step_{}", self.asked.get());
                // Whatever is asked for next is later by the clock of the engine too.
                std::thread::sleep(Duration::from_millis(3));
                self.request("POST", "/test/step", json!({ "session": session, "id": step, "sentOut": sent_out }));
                std::thread::sleep(Duration::from_millis(3));
                self.steps.borrow_mut().insert(session.to_owned(), step.clone());
                step
            }

            /// Whether the call of `tool` in the step `session` is at may leave the fence, and why not.
            fn unfence(&self, generation: u64, session: &str, directory: &str, tool: &str) -> (bool, Option<String>) {
                let step = self.steps.borrow().get(session).cloned();
                self.unfence_in(&step.unwrap_or_else(|| "msg_1".to_owned()), generation, session, directory, tool)
            }

            /// The same for a call of its step `step`.
            fn unfence_in(
                &self,
                step: &str,
                generation: u64,
                session: &str,
                directory: &str,
                tool: &str,
            ) -> (bool, Option<String>) {
                let id = format!("6f1c1c1e-0000-4000-8000-{:012}", self.asked.get());
                self.say(&json!({
                    "type": "codepuppy.execution.unfence", "id": id, "messageID": step, "callID": "call_1", "tool": tool,
                    "session": { "generation": generation, "sessionID": session, "directory": directory },
                }));
                let answer = self.hears("codepuppy.execution.unfence.reply", |answer| answer["id"] == *id);
                (answer["granted"].as_bool().unwrap(), answer["reason"].as_str().map(str::to_owned))
            }

            /// Says that a command of a new step of each of `sessions` is all that runs in the engine of `generation`.
            #[cfg(target_os = "macos")]
            fn runs(&self, generation: u64, sessions: &[(&str, &str)]) {
                let begun: Vec<_> = sessions.iter().map(|(session, _)| self.steps(session, &[])).collect();
                let steps = sessions.iter().zip(&begun).map(|((session, folder), step)| (*session, *folder, &**step));
                self.runs_in(generation, &steps.collect::<Vec<_>>());
            }

            /// The same for a command of each of `steps`, of which it names the session, the folder and the message.
            #[cfg(target_os = "macos")]
            fn runs_in(&self, generation: u64, steps: &[(&str, &str, &str)]) {
                let runs = |(session, directory, step): &(&str, &str, &str)| {
                    let call = json!({ "generation": generation, "sessionID": session, "directory": directory,
                        "messageID": step, "callID": "call_1" });
                    json!({ "kind": "tool", "invocationID": step, "ref": call, "tool": "shell" })
                };
                let activities: Vec<_> = steps.iter().map(runs).collect();
                let seq = self.asked.get() + 1;
                let all = json!({ "type": "codepuppy.network.snapshot", "generation": generation, "seq": seq,
                    "activities": activities });
                assert_eq!(self.ask(all, "codepuppy.network.activity.reply")["ok"], true);
            }

            /// The values of the credentials it would get if it loaded a folder now, in order; `None`
            /// when it is told of none.
            fn pull(&self) -> Option<Vec<String>> {
                let answer = self.ask(json!({ "type": "credentials.request" }), "credentials");
                assert!(answer.get("error").is_some() != answer.get("credentials").is_some(), "{answer}");
                answer.get("credentials").map(values)
            }
        }

        /// The values of a table, in the order of their paths.
        fn values(table: &Value) -> Vec<String> {
            table.as_object().unwrap().values().map(|entry| entry["value"].as_str().unwrap().to_owned()).collect()
        }

        fn prompt(session: &str, agent: Option<&str>) -> PromptSubmissionSnapshot {
            PromptSubmissionSnapshot {
                message_id: MessageId::new(format!("msg_{session}")).unwrap(),
                session_id: Some(SessionId::new(session).unwrap()),
                directory: CanonicalDirectory::new("/work/repo").unwrap(),
                delivery: PromptDelivery::Queue,
                text: String::from("hello"),
                parts: Vec::new(),
                agent: agent.map(str::to_owned),
                tier: None,
                model: None,
                variant: None,
            }
        }

        /// Waits for the end of the turn of `engine`, which is done with one as soon as it has it.
        fn turn_ends(engine: &EngineRuntimePorts) {
            let deadline = Instant::now() + SOON;
            let is_over = |said: EngineLiveNotification| {
                matches!(said, EngineLiveNotification::SessionEvent { event, .. }
                    if event.event == TimelineEvent::ExecutionIdle)
            };
            while !engine.live.next_notification().is_some_and(is_over) {
                assert!(Instant::now() < deadline, "the turn never ended");
                std::thread::sleep(Duration::from_millis(2));
            }
        }

        fn no(reason: &str) -> (bool, Option<String>) {
            (false, Some(reason.to_owned()))
        }

        const YES: (bool, Option<String>) = (true, None);

        #[test]
        fn a_call_leaves_the_fence_only_in_a_watched_chat_the_user_took_out_of_it() {
            let (bench, outside) = (Bench::new("s3a1-unfence"), Outside::new(CountingEngine::managed()));
            let extension = Extension::of(&bench);
            let host = bench.host(&outside);
            let engine = bench.run(host.account_snapshot().unwrap().epoch);
            let attached = extension.hears("codepuppy.network.attached", |_| true);
            assert_eq!(attached["generation"], engine.generation.get());

            for (session, agent) in [("ses_open", Some(UNSANDBOXED_AGENT)), ("ses_fenced", Some("codepuppy-ask"))] {
                assert_eq!(engine.prompts.submit(&prompt(session, agent)), PromptAdmission::Admitted);
            }
            let at_work = json!({ "directory": "/work/repo" });
            for (child, parent) in [("ses_child", "ses_open"), ("ses_other", "ses_fenced"), ("ses_lost", "ses_gone")] {
                let body = json!({ "id": child, "parentID": parent, "location": at_work });
                extension.request("POST", "/api/session", body);
            }
            extension.steps("ses_open", &["ses_child"]);
            extension.steps("ses_fenced", &["ses_other"]);
            for child in ["ses_child", "ses_other", "ses_lost"] {
                extension.steps(child, &[]);
            }
            let now = engine.generation.get();
            let asks = |session: &str, tool: &str| extension.unfence(now, session, "/work/repo", tool);
            for tool in ["shell", "read", "write", "edit", "patch", "glob", "grep"] {
                assert_eq!(asks("ses_open", tool), YES, "{tool}");
            }
            assert_eq!(asks("ses_child", "shell"), YES, "a subagent works for its chat");
            for (session, tool, refused) in [
                ("ses_open", "webfetch", (false, None)),
                ("ses_open", "mcp_notes_read", (false, None)),
                ("ses_fenced", "shell", no("undeclared")),
                ("ses_other", "shell", no("undeclared")),
                ("ses_lost", "shell", no("unknown-session")),
                ("ses_gone", "shell", no("unknown-session")),
            ] {
                assert_eq!(asks(session, tool), refused, "{session} {tool}");
            }
            for generation in [0, now + 1] {
                let refused = extension.unfence(generation, "ses_open", "/work/repo", "shell");
                assert_eq!(refused, no("unknown-session"), "no engine of generation {generation} asks");
            }
            assert_eq!(extension.unfence(now, "ses_open", "/work/other", "shell"), no("unknown-session"));

            // `restore` (AC-12): this engine took the place of another one, and what waits in a chat goes out without
            // a prompt of the user once it is sent at once, or once the chat is summed up. The tier it was sent in is
            // told before that.
            for (session, tier, answer) in [
                ("ses_waiting", PermissionTier::FullUnsandboxed, YES),
                ("ses_asking", PermissionTier::Ask, no("undeclared")),
            ] {
                for (is_summed_up, session) in [(false, format!("{session}_now")), (true, session.to_owned())] {
                    extension.request("POST", "/api/session", json!({ "id": session, "location": at_work }));
                    // As the engine before this one left it.
                    let agent = json!({ "agent": tier.agent_name() });
                    extension.request("POST", &format!("/api/session/{session}/agent"), agent);
                    extension.steps(&session, &[]);
                    assert_eq!(asks(&session, "shell"), no("undeclared"), "{session}: nobody said anything of it");
                    let control = if is_summed_up {
                        let directory = CanonicalDirectory::new("/work/repo").unwrap();
                        EngineControl::Compact {
                            session: SessionId::new(&*session).unwrap(),
                            directory,
                            tier: Some(tier),
                        }
                    } else {
                        let item = format!("msg_{session}");
                        let waits = json!({ "id": item, "text": "next", "delivery": "queue", "resume": false });
                        extension.request("POST", &format!("/api/session/{session}/prompt"), waits);
                        sent_at_once(&session, &item, tier, false)
                    };
                    assert_eq!(engine.control.control(&control), Ok(()));
                    extension.steps(&session, &[]);
                    assert_eq!(asks(&session, "shell"), answer, "{session}");
                }
            }

            // The same chat once nobody watches it, and once somebody does again.
            let publish = |sessions| engine.live.publish_unattended(sessions, SOON);
            assert_eq!(publish(vec![unattended("ses_open")]), UnattendedDelivery::Acknowledged);
            assert_eq!((asks("ses_open", "shell"), asks("ses_child", "shell")), (no("automation"), no("automation")));
            assert_eq!(publish(Vec::new()), UnattendedDelivery::Acknowledged);
            assert_eq!(asks("ses_open", "shell"), YES);

            // Nobody waits any more for an answer that took this long, so it is no yes.
            extension.request("GET", "/test/slow-sessions", Value::Null);
            assert_eq!(asks("ses_open", "shell"), no("unknown-session"));
            bench.stop(&engine);
        }

        /// SPEC-safety-4tier-scheme-b AC-03: whoever asks in the process of the engine, a chat the user took back
        /// into the fence stays in it from its next turn on.
        #[test]
        fn no_call_of_a_chat_the_user_took_back_leaves_the_fence_whoever_asks() {
            let (bench, outside) = (Bench::new("s3a1-taken-back"), Outside::new(CountingEngine::managed()));
            let extension = Extension::of(&bench);
            let host = bench.host(&outside);
            let engine = bench.run(host.account_snapshot().unwrap().epoch);
            extension.hears("codepuppy.network.attached", |_| true);
            let sends = |number: u32, agent: Option<&str>| {
                let message_id = MessageId::new(format!("msg_turn_{number}")).unwrap();
                let turn = PromptSubmissionSnapshot { message_id, ..prompt("ses_chat", agent) };
                assert_eq!(engine.prompts.submit(&turn), PromptAdmission::Admitted);
                turn_ends(&engine);
            };
            sends(1, Some(UNSANDBOXED_AGENT));
            let child = json!({ "id": "ses_child", "parentID": "ses_chat", "location": { "directory": "/work/repo" } });
            extension.request("POST", "/api/session", child);
            extension.steps("ses_chat", &["ses_child"]);
            extension.steps("ses_child", &[]);
            let now = engine.generation.get();
            let asks = |session: &str| extension.unfence(now, session, "/work/repo", "shell");
            assert_eq!((asks("ses_chat"), asks("ses_child")), (YES, YES));

            for (number, agent) in [(2, Some("codepuppy-readonly")), (4, Some("codepuppy-ask")), (6, None)] {
                sends(number, agent);
                extension.steps("ses_chat", &[]);
                let refused = no("undeclared");
                assert_eq!((asks("ses_chat"), asks("ses_child")), (refused.clone(), refused), "{agent:?}");
                sends(number + 1, Some(UNSANDBOXED_AGENT));
                extension.steps("ses_chat", &[]);
                assert_eq!(asks("ses_chat"), YES, "the user may take it out again");
            }
            bench.stop(&engine);
        }

        /// `item`, which waits in `session`, is sent at once in `tier`, which the user chose since the message before
        /// if it `is_chosen`.
        fn sent_at_once(session: &str, item: &str, tier: PermissionTier, is_chosen: bool) -> EngineControl {
            let session = SessionId::new(session).unwrap();
            let workspace = WorkspaceId::new("ws_1").unwrap();
            let key = DraftKey { window: WindowId::new(1), workspace, session: Some(session.clone()) };
            let (directory, item) = (CanonicalDirectory::new("/work/repo").unwrap(), InboxItemId::new(item).unwrap());
            EngineControl::SendNow(SendNow {
                key,
                session,
                directory,
                item,
                tier: Some(tier),
                is_chosen,
                is_kept: false,
            })
        }

        /// The same for a message that waited and is sent at once, in the tier the chat shows by then.
        #[test]
        fn a_message_that_is_sent_at_once_takes_its_chat_along() {
            let (bench, outside) = (Bench::new("s3a1-sent-now"), Outside::new(CountingEngine::managed()));
            let extension = Extension::of(&bench);
            let host = bench.host(&outside);
            let engine = bench.run(host.account_snapshot().unwrap().epoch);
            extension.hears("codepuppy.network.attached", |_| true);
            let declared = prompt("ses_chat", Some(UNSANDBOXED_AGENT));
            assert_eq!(engine.prompts.submit(&declared), PromptAdmission::Admitted);
            turn_ends(&engine);
            let asks = || {
                extension.steps("ses_chat", &[]);
                extension.unfence(engine.generation.get(), "ses_chat", "/work/repo", "shell")
            };
            assert_eq!(asks(), YES);
            for (item, tier, answer) in [
                ("msg_1", PermissionTier::ReadOnly, no("undeclared")),
                ("msg_2", PermissionTier::FullUnsandboxed, YES),
                ("msg_3", PermissionTier::Auto, no("undeclared")),
            ] {
                let waits = json!({ "id": item, "text": "next", "delivery": "queue", "resume": false });
                extension.request("POST", "/api/session/ses_chat/prompt", waits);
                assert_eq!(engine.control.control(&sent_at_once("ses_chat", item, tier, true)), Ok(()));
                turn_ends(&engine);
                assert_eq!(asks(), answer, "{tier:?}");
            }
            bench.stop(&engine);
        }

        /// `steps`, `sameRoot`, `driven` and `staleChild` of the permission acceptance: the user takes the chat out of
        /// the fence while a step of it and a subagent that step sent out are at work. Those stay in it.
        #[test]
        fn a_call_leaves_the_fence_by_the_step_it_is_of_and_not_by_what_the_chat_is_now() {
            let (bench, outside) = (Bench::new("s3a1-steps"), Outside::new(CountingEngine::managed()));
            let extension = Extension::of(&bench);
            let host = bench.host(&outside);
            let engine = bench.run(host.account_snapshot().unwrap().epoch);
            extension.hears("codepuppy.network.attached", |_| true);
            let sends = |turn: &str, agent: &str| {
                let message_id = MessageId::new(turn).unwrap();
                let turn = PromptSubmissionSnapshot { message_id, ..prompt("ses_chat", Some(agent)) };
                assert_eq!(engine.prompts.submit(&turn), PromptAdmission::Admitted);
            };
            let child = |id: &str| {
                let body = json!({ "id": id, "parentID": "ses_chat", "location": { "directory": "/work/repo" } });
                extension.request("POST", "/api/session", body);
                extension.steps(id, &[])
            };
            sends("msg_turn_1", "codepuppy-ask");
            let (asked, left) = (extension.steps("ses_chat", &["ses_left"]), child("ses_left"));
            let by_command = child("ses_command");
            sends("msg_turn_2", UNSANDBOXED_AGENT);
            let (out, new) = (extension.steps("ses_chat", &["ses_new"]), child("ses_new"));

            let now = engine.generation.get();
            let asks = |session: &str, step: &str| extension.unfence_in(step, now, session, "/work/repo", "shell");
            assert_eq!((asks("ses_chat", &out), asks("ses_new", &new)), (YES, YES));
            for (session, step) in [("ses_chat", &asked), ("ses_left", &left), ("ses_command", &by_command)] {
                assert_eq!(asks(session, step), no("undeclared"), "{session}");
            }
            assert_eq!(asks("ses_chat", "msg_nobody_has"), no("unknown-session"));
            // The later step has the subagent go on: what it does from then on it does for that one.
            extension.steps("ses_chat", &["ses_left"]);
            let goes_on = extension.steps("ses_left", &[]);
            assert_eq!((asks("ses_left", &goes_on), asks("ses_left", &left)), (YES, no("undeclared")));
            bench.stop(&engine);
        }

        #[test]
        fn no_engine_without_its_host_leaves_the_fence() {
            let bench = Bench::new("s3a1-hostless");
            let extension = Extension::of(&bench);
            assert_eq!(
                bench.activator.activate_engine(&bench.start(EPOCH)).unwrap_err().code.as_str(),
                "engine-not-wired",
                "without its host wired an engine cannot even start"
            );
            let host = bench.wire_ports();
            let engine = bench.activator.activate_engine(&bench.start(EPOCH)).unwrap();
            drop(host);
            let declared = prompt("ses_open", Some(UNSANDBOXED_AGENT));
            assert_eq!(engine.prompts.submit(&declared), PromptAdmission::Admitted);
            let refused = extension.unfence(engine.generation.get(), "ses_open", "/work/repo", "shell");
            assert_eq!(refused, no("unknown-session"));
            bench.stop(&engine);
        }

        /// Renews the signed-in account's platform credential through the real account service and
        /// returns the new access token.
        fn renew_platform(host: &DesktopHost, tag: &str) -> String {
            use codepuppy_account::{RenewalAction, RenewalOutcome};

            let account = host.account_service().unwrap();
            let snap = account.snapshot();
            let renewal = account.begin_or_join_renewal(snap.epoch, snap.credential_generation).unwrap();
            let RenewalAction::Initiate { ticket_id, .. } = renewal else { panic!("{renewal:?}") };
            let renewed = RenewalOutcome::Renewed { credentials: crate::fixtures::issued(tag), discovery: None };
            account.settle_renewal(ticket_id, snap.epoch, renewed).unwrap();
            crate::fixtures::token(host)
        }

        /// Installs `acme:notes` with a single sensitive secret option (`token`) where `bench` is given,
        /// and saves `value` through the real Customization options flow so `PackagedCredentials` hands it
        /// to engines via `answer_with`.
        fn save_package_secret(host: &DesktopHost, window: WindowId, value: &str, install_on: Option<&Bench>) {
            use codepuppy_contracts::entities::InstallScope;
            use codepuppy_ui::host::Ime;
            use feature_customization::{FeatureAction as Press, ItemRef, option_input};

            if let Some(bench) = install_on {
                let mut definition = crate::packages::definition("notes");
                let (entry, file) =
                    (definition["entries"][0]["id"].clone(), definition["entries"][0]["sourcePath"].clone());
                definition["secrets"] = json!([{
                    "id": "token", "componentId": entry, "label": "token",
                    "targets": [{ "file": file, "pointer": "/token" }],
                }]);
                definition["options"] = json!({
                    "key": {
                        "type": "string", "title": "Key", "description": "Key",
                        "required": true, "sensitive": true, "default": { "secret": "token" },
                    }
                });
                let package = crate::packages::install(&definition, false, false);
                crate::packages::install_with_skills(host, &bench.layout(), &package);
            }
            let item = ItemRef { id: crate::packages::pid("acme:notes"), scope: InstallScope::Global };
            host.flush_background();
            host.customization_action(window, Press::OpenOptions(item.clone())).unwrap();
            assert!(host.handle_ime(window, &Ime::Commit(value.to_owned()), Some(option_input(0))));
            host.customization_action(window, Press::SaveOptions(item)).unwrap();
            host.flush_background();
        }

        fn toggle_package_enabled(host: &DesktopHost, window: WindowId, enabled: bool) {
            use codepuppy_contracts::entities::InstallScope;
            use feature_customization::{FeatureAction as Press, ItemRef};

            let item = ItemRef { id: crate::packages::pid("acme:notes"), scope: InstallScope::Global };
            host.customization_action(window, Press::ToggleEnabled { item, enabled }).unwrap();
            host.flush_background();
        }

        #[test]
        fn a_folder_is_loaded_with_the_credentials_that_count_then_and_never_with_older_ones() {
            let (bench, outside) = (Bench::new("s3a1-credentials"), Outside::new(CountingEngine::managed()));
            let extension = Extension::of(&bench);
            let host = bench.host(&outside);
            let (window, _rt) = open_drawn(&host, Surface::Customization);
            poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
            sign_in(&host, &outside, window, "user-7");
            // Before the sign-in the host may have warmed up an engine for nobody, which was told as the user came.
            let pushes = |told: &[Value]| {
                let of_it = told.iter().filter(|told| told["type"] == "credentials" && told.get("revision").is_some());
                of_it.map(|told| told["credentials"].clone()).collect::<Vec<_>>()
            };
            assert!(pushes(&extension.heard_all()).iter().all(|given| *given == json!({})));
            save_package_secret(&host, window, "FAKE-one", Some(&bench));
            let engine = bench.run(host.account_snapshot().unwrap().epoch);

            // One table of both owners (PackagedCredentials via answer_with + AccountLink).
            let starts = extension.heard("start");
            let started = values(&starts.last().unwrap()["credentials"]);
            let platform_one = crate::fixtures::token(&host);
            assert!(
                started.len() == 2 && started.contains(&platform_one) && started.contains(&String::from("FAKE-one")),
                "{started:?}"
            );
            let has_both = |got: &[String], connector: &str, platform: &str| {
                got.len() == 2 && got.contains(&connector.to_owned()) && got.contains(&platform.to_owned())
            };
            let told = extension.heard_all();
            let start = told.iter().rposition(|told| told["type"] == "start").unwrap();
            let pushed = || pushes(&extension.heard_all()[start..]).len();

            let platform_two = renew_platform(&host, "two");
            assert!(
                extension.pull().is_some_and(|got| has_both(&got, "FAKE-one", &platform_two)),
                "nobody told the engine before it asked"
            );
            assert_eq!(pushed(), 0);
            assert!(bench.is_current(&engine));
            assert_eq!(pushed(), 0, "it has them");

            let platform_three = renew_platform(&host, "three");
            assert_eq!(engine.live.push_credentials(SOON), RevisionDelivery::Applied);
            assert!(extension.pull().is_some_and(|got| has_both(&got, "FAKE-one", &platform_three)));

            let platform_four = renew_platform(&host, "four");
            assert!(bench.is_current(&engine), "a credential renewal is no reason for another engine");
            let four = extension.hears("credentials", |told| {
                told["revision"] == 2 && values(&told["credentials"]).contains(&platform_four)
            });
            assert!(has_both(&values(&four["credentials"]), "FAKE-one", &platform_four));

            // While the key store cannot open an enabled package's secret, the engine is given none
            // (never a table lacking the connector), `push_credentials` reports `NotDelivered`, no
            // reload is asked early, and unlocking the key store recovers without a change notice.
            let credential_reloads = || {
                extension
                    .heard("codepuppy.reload.request")
                    .into_iter()
                    .filter(|told| told["origin"] == "credential-recovery")
                    .count()
            };
            toggle_package_enabled(&host, window, false);
            let _without_pkg = extension.hears("credentials", |told| {
                told.get("revision").is_some() && values(&told["credentials"]) == std::slice::from_ref(&platform_four)
            });
            let off_reload =
                extension.hears("codepuppy.reload.request", |told| told["origin"] == "credential-recovery");
            let off_generation = off_reload["generation"].as_u64().unwrap();
            let reloads_before_outage = credential_reloads();
            outside.keys.locked.store(true, Ordering::SeqCst);
            toggle_package_enabled(&host, window, true);
            assert_eq!(
                (extension.pull(), extension.pull()),
                (None, None),
                "unreadable package secret must withhold the whole table"
            );
            assert_eq!(engine.live.push_credentials(SOON), RevisionDelivery::NotDelivered);
            assert_eq!(
                credential_reloads(),
                reloads_before_outage,
                "no early reload while connector credentials cannot be read"
            );
            outside.keys.locked.store(false, Ordering::SeqCst);
            let recovered_reload = extension.hears("codepuppy.reload.request", |told| {
                told["origin"] == "credential-recovery"
                    && told["generation"].as_u64().is_some_and(|g| g > off_generation)
            });
            let recovered = extension.hears("credentials", |told| told["revision"] == recovered_reload["generation"]);
            assert!(has_both(&values(&recovered["credentials"]), "FAKE-one", &platform_four));

            // Updating the package secret pushes the new table through PackagedCredentials and triggers reload.
            save_package_secret(&host, window, "FAKE-five", None);
            let five = extension.hears("credentials", |told| {
                told.get("revision").is_some() && values(&told["credentials"]).contains(&String::from("FAKE-five"))
            });
            let reload = extension.hears("codepuppy.reload.request", |told| {
                told["origin"] == "credential-recovery" && told["generation"] == five["revision"]
            });
            assert!(has_both(&values(&five["credentials"]), "FAKE-five", &platform_four));

            // The engine waited in vain for an answer.
            extension.say(&json!({ "type": "credentials.unavailable", "id": 900 }));
            let next = reload["generation"].as_u64().unwrap() + 1;
            extension.hears("codepuppy.reload.request", |reload| {
                reload["origin"] == "credential-recovery" && reload["generation"] == next
            });
            assert_eq!(extension.heard("start").len(), starts.len(), "it was never started again");
            let output = bench.activator.process(EnginePurpose::Interactive).unwrap().output();
            assert!(
                !["FAKE-five", platform_four.as_str()].iter().any(|secret| says(&output, secret)),
                "a credential in the log"
            );
            bench.stop(&engine);
        }

        #[test]
        fn credentials_the_engine_did_not_confirm_are_given_to_it_again() {
            let (bench, outside) = (Bench::new("s3a1-unconfirmed"), Outside::new(CountingEngine::managed()));
            let extension = Extension::of(&bench);
            let host = bench.host(&outside);
            let (window, _rt) = open_drawn(&host, Surface::Settings);
            poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
            sign_in(&host, &outside, window, "user-7");
            let engine = bench.run(host.account_snapshot().unwrap().epoch);
            let refresh = || assert!(bench.is_current(&engine));
            let told = extension.heard_all();
            let start = told.iter().rposition(|told| told["type"] == "start").unwrap();
            // Everything it was told and said before is through once it has an answer over the same pipe.
            let pushed = || {
                assert!(extension.pull().is_some());
                let told = extension.heard_all()[start..]
                    .iter()
                    .filter(|told| told["type"] == "credentials" && told.get("revision").is_some())
                    .cloned()
                    .collect::<Vec<_>>();
                told.into_iter()
                    .map(|told| (told["revision"].as_u64().unwrap(), values(&told["credentials"])))
                    .collect::<Vec<_>>()
            };
            refresh();
            assert_eq!(pushed(), [], "it was started with them");

            extension.confirms_credentials(false);
            let token_two = renew_platform(&host, "two");
            let two = |revisions: &[u64]| -> Vec<_> {
                revisions.iter().map(|revision| (*revision, vec![token_two.clone()])).collect()
            };
            refresh();
            refresh();
            assert_eq!(pushed(), two(&[1]), "its word may still be on the way");
            // Longer than it may take.
            let wait = || std::thread::sleep(Duration::from_millis(1_100));
            wait();
            refresh();
            assert_eq!(pushed(), two(&[1, 2]), "it never said that it works by them");
            // Late, and about the ones before.
            extension.say(&json!({ "type": "credentials.published", "revision": 1 }));
            wait();
            assert_eq!(pushed().len(), 2);
            refresh();
            assert_eq!(pushed(), two(&[1, 2, 3]));
            extension.say(&json!({ "type": "credentials.published", "revision": 3 }));
            wait();
            assert_eq!(pushed().len(), 3);
            refresh();
            assert_eq!(pushed().len(), 3, "it has them");

            extension.confirms_credentials(true);
            let token_three = renew_platform(&host, "three");
            refresh();
            assert_eq!(pushed().last(), Some(&(4, vec![token_three])));
            wait();
            refresh();
            assert_eq!(pushed().len(), 4);
            assert!(extension.heard("codepuppy.reload.request").is_empty(), "nothing is loaded again for that");
            bench.stop(&engine);
        }

        /// The user saves a key for a connector while the engine is given what counts for another reason, as with every
        /// turn that begins. It reads the keys of its connectors as it loads its configuration, so it is to load that
        /// once more after it has the new one, whoever gave it that.
        #[test]
        fn a_new_key_of_a_connector_is_loaded_whoever_gave_it_to_the_engine() {
            let (bench, outside) = (Bench::new("s3a1-key-first"), Outside::new(CountingEngine::managed()));
            let extension = Extension::of(&bench);
            let host = bench.host(&outside);
            let (window, _rt) = open_drawn(&host, Surface::Customization);
            poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
            sign_in(&host, &outside, window, "user-7");
            save_package_secret(&host, window, "FAKE-0", Some(&bench));
            let engine = bench.run(host.account_snapshot().unwrap().epoch);
            let (is_over, activator) = (Arc::new(AtomicBool::new(false)), Arc::clone(&bench.activator));
            let turns_begin = std::thread::spawn({
                let is_over = Arc::clone(&is_over);
                move || {
                    while !is_over.load(Ordering::SeqCst) {
                        activator.refresh_models(engine.instance);
                        std::thread::yield_now();
                    }
                }
            });
            let is_loaded = |key: &String| {
                let told = extension.heard_all();
                let has_it = |told: &Value| told["type"] == "credentials" && values(&told["credentials"]).contains(key);
                let is_reload = |told: &Value| told["type"] == "codepuppy.reload.request";
                told.iter().position(has_it).is_some_and(|given| told[given..].iter().any(is_reload))
            };
            let mut loaded = Vec::new();
            for round in 1..=5 {
                let key = format!("FAKE-{round}");
                save_package_secret(&host, window, &key, None);
                let until = Instant::now() + Duration::from_secs(3);
                while !is_loaded(&key) && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(5));
                }
                loaded.push(is_loaded(&key));
            }
            is_over.store(true, Ordering::SeqCst);
            turns_begin.join().unwrap();
            assert_eq!(loaded, [true; 5]);
            bench.stop(&engine);
        }

        /// The engine of somebody who signed out may go on for some seconds. It asks for the credentials that count
        /// before each request to the platform, and goes on with those it has when it is told of none.
        #[test]
        fn an_engine_whose_user_signed_out_finds_no_credential_any_more() {
            let (bench, outside) = (Bench::new("s3a1-signed-out"), Outside::new(CountingEngine::managed()));
            let extension = Extension::of(&bench);
            let host = bench.host(&outside);
            let (window, _rt) = open_drawn(&host, Surface::Customization);
            poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
            save_package_secret(&host, window, "FAKE-one", Some(&bench));
            sign_in(&host, &outside, window, "user-7");
            poll_until(&host, "the user's engine", |h| h.schedule_l2_restore() && h.pending_background_jobs() == 0);
            assert_eq!(extension.pull().map(|given| given.len()), Some(2), "of the platform and of the connector");
            // The host only hears of it with its next turn, so the engine of the user still runs. One for nobody would
            // be given the credential of the connector.
            host.account_service().unwrap().sign_out();
            assert_eq!(extension.pull(), Some(Vec::new()));
        }

        /// The same as the user does it: it is told at once, whatever runs in it, before it is asked to end.
        #[cfg(target_os = "macos")]
        #[test]
        fn a_turn_whose_user_signs_out_goes_on_without_credentials_until_its_engine_has_ended() {
            let (bench, outside) = (Bench::new("s3a1-signs-out"), Outside::new(CountingEngine::managed()));
            let chat = Asking::new(&bench, &outside);
            sign_in(&chat.host, &outside, chat.window, "user-7");
            chat.sends_to_engine(1);
            let starts = chat.extension.heard("start");
            assert_eq!(values(&starts.last().unwrap()["credentials"]).len(), 2, "of the platform and of the user");
            chat.turn_starts();
            sign_out(&chat.host, chat.window);
            let told = chat.extension.hears("credentials", |told| told.get("revision").is_some());
            assert_eq!(told["credentials"], json!({}));
        }

        #[test]
        fn an_engine_that_starts_while_the_connectors_cannot_tell_gets_their_credentials_later() {
            use crate::production::CountingKeys;

            let root = TempRoot::new("s3a1-late", BuildChannel::Dev);
            std::fs::create_dir_all(&root.path).unwrap();
            let key_holder = TempRoot::new("s3a1-late-key", BuildChannel::Dev);
            std::fs::create_dir_all(&key_holder.path).unwrap();
            let key_file = key_holder.path.join("master.key");

            // First session signs in, commits an enabled package secret sealed under `key_file`,
            // signs out so L2 account restore needs no key at Session 2 boot, and closes.
            {
                let bench = Bench::over(TempRoot::borrowed(root.path.clone(), root.channel), true, |_| None);
                let mut outside = Outside::new(CountingEngine::managed());
                outside.keys = Arc::new(CountingKeys::kept_in(key_file.clone()));
                let host = bench.host(&outside);
                let (window, _rt) = open_drawn(&host, Surface::Customization);
                poll_until(&host, "first restore", |h| h.schedule_l2_restore() && h.pending_background_jobs() == 0);
                sign_in(&host, &outside, window, "user-7");
                save_package_secret(&host, window, "FAKE-late", Some(&bench));
                sign_out(&host, window);
                host.shutdown(SOON);
            }

            // Second session opens on the same data root while the key store is locked (`WaitingForKeyStore`):
            // the engine starts with `{}` and `pull() == None`, and unlocking the key store without
            // any change notice recovers `"FAKE-late"` and reloads once.
            let bench = Bench::over(TempRoot::borrowed(root.path.clone(), root.channel), true, |_| None);
            let extension = Extension::of(&bench);
            let mut outside = Outside::new(CountingEngine::managed());
            let keys = Arc::new(CountingKeys::kept_in(key_file));
            keys.locked.store(true, Ordering::SeqCst);
            outside.keys = Arc::clone(&keys);
            let host = bench.host(&outside);
            let (window, _rt) = open_drawn(&host, Surface::Customization);
            poll_until(&host, "locked restore", |h| h.schedule_l2_restore() && h.pending_background_jobs() == 0);

            assert_eq!(extension.heard("start").last().unwrap()["credentials"], json!({}));
            assert_eq!(extension.pull(), None, "still unreadable before key store unlocks");

            // Unlock key store WITHOUT any package change notice: startup recovery delivers `"FAKE-late"`.
            keys.locked.store(false, Ordering::SeqCst);
            let reload = extension.hears("codepuppy.reload.request", |told| told["origin"] == "credential-recovery");
            let late = extension.hears("credentials", |told| told["revision"] == reload["generation"]);
            assert_eq!(values(&late["credentials"]), ["FAKE-late"]);

            // Beside recovery: saving a new package secret value while running also pushes and reloads.
            sign_in(&host, &outside, window, "user-7");
            poll_until(&host, "the user's engine", |h| h.schedule_l2_restore() && h.pending_background_jobs() == 0);
            let platform_token = crate::fixtures::token(&host);
            let reloads_before_save = extension.heard("codepuppy.reload.request").len();
            save_package_secret(&host, window, "FAKE-added", None);
            let added = extension.hears("credentials", |told| {
                told.get("revision").is_some() && values(&told["credentials"]).contains(&String::from("FAKE-added"))
            });
            let deadline = Instant::now() + SOON;
            while extension.heard("codepuppy.reload.request").len() <= reloads_before_save {
                assert!(Instant::now() < deadline, "reload after saving package secret did not arrive");
                std::thread::sleep(Duration::from_millis(2));
            }
            let added_reload = extension.heard("codepuppy.reload.request").pop().unwrap();
            assert_eq!(added_reload["origin"], "credential-recovery");
            assert_eq!(added_reload["generation"], added["revision"]);
            let added_vals = values(&added["credentials"]);
            assert!(
                added_vals.len() == 2
                    && added_vals.contains(&String::from("FAKE-added"))
                    && added_vals.contains(&platform_token),
                "{added_vals:?}"
            );

            let engine = bench.run(host.account_snapshot().unwrap().epoch);
            let open = PackageLanguageOpen::new("/work/repo", "file:///work/repo/a.rs").unwrap();
            assert!(engine.live.package_file_opened(open));
            extension.hears("codepuppy.package.lsp.open", |told| told["fileUri"] == "file:///work/repo/a.rs");
            bench.stop(&engine);
        }

        #[test]
        fn the_tool_settings_are_written_whole_and_a_write_that_fails_leaves_the_ones_there_were() {
            const KIND: &str = "codepuppy.tool-policy.write.request";
            let (bench, outside) = (Bench::new("s3a1-policy"), Outside::new(CountingEngine::managed()));
            let extension = Extension::of(&bench);
            let host = bench.host(&outside);
            let engine = bench.run(host.account_snapshot().unwrap().epoch);
            let partition = json!({ "account": "global", "workspace": "prj_1" });
            let record = |canonical: &str, state: &str| json!({ "selector": { "level": "tool", "canonical": canonical }, "state": state });
            let ask = |op: &str, records: Value| {
                let message = json!({ "type": KIND, "op": op, "partition": partition, "records": records });
                let mut answer = extension.ask(message, "codepuppy.tool-policy.write.reply");
                answer.as_object_mut().unwrap().retain(|known, _| known != "type" && known != "id");
                answer
            };
            let folder = bench.root.path.join("opencode/data/opencode/codepuppy-tool-policy");
            let named = ToolPolicyPartition::new("global", "prj_1").unwrap().file_name();
            let saved = || serde_json::from_slice::<Value>(&std::fs::read(folder.join(&named)).unwrap()).unwrap();

            let records = json!([record("mcp:notes:read", "disabled"), record("builtin::shell", "ask")]);
            assert_eq!(ask("save", records.clone()), json!({ "ok": true }));
            let first = json!({ "version": 1, "partition": partition, "records": records });
            assert_eq!(saved(), first);

            let twice = json!([record("builtin::shell", "ask"), record("builtin::shell", "disabled")]);
            for refused in [twice, json!([{ "selector": {}, "state": "ask" }]), Value::Null] {
                let answer = ask("save", refused.clone());
                assert!(answer["error"].is_string() && answer.get("ok").is_none(), "{refused}: {answer}");
                assert_eq!(saved(), first, "{refused}");
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let writable = |mode| std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode)).unwrap();
                writable(0o500);
                let (saving, resetting) = (ask("save", json!([])), ask("reset", Value::Null));
                writable(0o700);
                for answer in [saving, resetting] {
                    assert!(answer["error"].is_string(), "{answer}");
                }
                assert_eq!(saved(), first);
                assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1, "and nothing half written beside it");
            }

            let put_aside = ask("reset", Value::Null);
            let backup = put_aside["backup"].as_str().unwrap();
            assert!(put_aside["ok"] == true && !folder.join(&named).exists());
            assert_eq!(serde_json::from_slice::<Value>(&std::fs::read(backup).unwrap()).unwrap(), first);
            assert_eq!(ask("reset", Value::Null), json!({ "ok": true }), "there is nothing left to put aside");
            bench.stop(&engine);
        }

        /// Folders of the user for one test. The temporary folder is no place for them: every engine
        /// writes there.
        #[cfg(target_os = "macos")]
        struct Folders(PathBuf);

        #[cfg(target_os = "macos")]
        impl Folders {
            fn of(test: &str) -> Self {
                Self(Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{test}-{}", std::process::id())))
            }

            fn make(&self, name: &str) -> CanonicalDirectory {
                let path = self.0.join(name);
                std::fs::create_dir_all(&path).unwrap();
                CanonicalDirectory::new(std::fs::canonicalize(path).unwrap().to_str().unwrap()).unwrap()
            }
        }

        #[cfg(target_os = "macos")]
        impl Drop for Folders {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        /// Whether a process under `profile` writes into `folder`. Fails where no sandbox can be entered: "no" would say nothing.
        #[cfg(target_os = "macos")]
        fn writes_under(profile: &str, folder: &CanonicalDirectory) -> bool {
            let run = |profile: &str, script: &str| {
                let mut sandbox = std::process::Command::new("/usr/bin/sandbox-exec");
                sandbox.args(["-p", profile, "/bin/sh", "-c", script]).output().unwrap().status.success()
            };
            let written = format!("{}/written", folder.as_str());
            let ran = run(profile, &format!("echo x > '{written}'"));
            assert_eq!(ran, Path::new(&written).exists());
            std::fs::remove_file(&written).ok();
            assert!(
                run("(version 1)(allow default)", "true"),
                "this case did not run: sandbox-exec cannot be used here (inside another sandbox?)"
            );
            ran
        }

        /// Everything the data root says of what the user allowed. Beside that it knows what was ever open in a fence, since
        /// none of it may start outside of one: that allows nothing and is left out here.
        #[cfg(target_os = "macos")]
        fn on_disk(bench: &Bench) -> String {
            let (policy, layout) = (bench.root.compose().policy, bench.layout());
            let read = |path: &Path| std::fs::read_to_string(path).unwrap_or_default();
            let mut known: Value = serde_json::from_str(&read(layout.path(LayoutKey::WriteLocations))).unwrap();
            for allows_nothing in ["were_open", "asked_for"] {
                known.as_object_mut().unwrap().remove(allows_nothing).unwrap();
            }
            let documents = PolicyDocument::ALL.iter().map(|document| read(policy.path(*document)));
            documents.chain([known.to_string()]).collect()
        }

        /// Whether it is on record that a fence may have had `folder` open.
        #[cfg(target_os = "macos")]
        fn was_open(bench: &Bench, folder: &CanonicalDirectory) -> bool {
            let known = std::fs::read(bench.layout().path(LayoutKey::WriteLocations)).unwrap();
            let known: WriteLocations = serde_json::from_slice(&known).unwrap();
            known.were_open().contains(&OpenPlace::Folder(folder.as_str().to_owned()))
        }

        /// BR-07, BR-09 and BR-10: the engine is told where the caches are, and its fence opens them and the places
        /// of the tools of the user, also while it is opened further.
        #[cfg(target_os = "macos")]
        #[test]
        fn an_engine_writes_what_the_tools_of_the_user_write() {
            let bench = Bench::new("s3a1-tools");
            let _aux = bench.wire_ports();
            let spec = bench.activator.spec(&bench.start(EPOCH)).unwrap();
            let told = serde_json::to_value(&spec.package_manager_environment).unwrap();
            let caches = std::fs::canonicalize(bench.root.path.join("package-managers")).unwrap();
            for (name, own) in
                [("npm_config_cache", "npm/cache"), ("UV_CACHE_DIR", "uv/cache"), ("GOCACHE", "go/build")]
            {
                assert_eq!(told[name].as_str(), caches.join(own).to_str(), "{name}");
            }
            let programs = std::fs::canonicalize(&spec.home).unwrap().join(".npm-global/bin");
            std::fs::create_dir_all(&programs).unwrap();
            let profile = spec.seatbelt_profile.unwrap();
            for folder in [&caches, &programs] {
                let folder = CanonicalDirectory::new(folder.to_str().unwrap()).unwrap();
                assert!(writes_under(&profile, &folder), "{folder:?}");
            }
        }

        #[cfg(target_os = "macos")]
        #[test]
        fn a_folder_the_user_opens_reaches_the_engine_that_runs_and_is_written_nowhere_by_that() {
            let bench = Bench::new("s3a1-live");
            let extension = Extension::of(&bench);
            let (engine, _) = lazy(bench.activator.clone(), Arc::new(SystemClock::new()));
            let _aux = bench.wire_ports();
            let engine = Arc::new(engine);
            let held = engine.request_blocking(LeaseOwner::Application, EngineDemand::user("test")).unwrap();
            let first_profile = extension.hears("start", |_| true)["profile"].as_str().unwrap().to_owned();
            let generation = engine.running_generation().unwrap();
            let approvals = ProjectDirectoryApprovals { engine: Some(Arc::clone(&engine)) };
            let fence_of =
                |engine_generation| EpochFence { account_epoch: EPOCH, engine_generation, workspace_id: None };
            let grant = |folder| approvals.grant_fence_directory(folder, &fence_of(generation));
            let told = || extension.heard("fence-revision");
            let folders = Folders::of("s3a1-live");
            let (one, two) = (folders.make("one"), folders.make("two"));
            let allowed = |profile: &Value| writes_under(profile["profile"].as_str().unwrap(), &one);
            assert!(!writes_under(&first_profile, &one));
            let said = on_disk(&bench);

            // The engine goes on with the fence it had, or never says: nothing was granted then.
            extension.takes_fences("failed");
            assert_eq!(grant(&one), Err(MutationFailure::definite(FenceGrantFailure::Refused)));
            assert!(!was_open(&bench, &one), "it says that it has it closed");
            extension.takes_fences("silence");
            let unconfirmed = |outcome: &Result<(), MutationFailure<FenceGrantFailure>>| {
                matches!(outcome, Err(MutationFailure::Ambiguous { cause: AmbiguousCause::Timeout, .. }))
            };
            let waited = Instant::now();
            assert!(unconfirmed(&grant(&one)));
            assert!(waited.elapsed() < Duration::from_secs(8));
            assert!(was_open(&bench, &one), "nobody knows");
            assert_eq!((told().len(), on_disk(&bench)), (2, said.clone()));

            // The same answer given again.
            extension.takes_fences("ack");
            assert_eq!(grant(&one), Ok(()));
            assert_eq!(grant(&one), Ok(()), "it is open already");
            let within = folders.make("one/within");
            assert_eq!(engine.open_directory(generation, &within, SOON), DirectoryOpened::Opened);
            assert_eq!(grant(&two), Ok(()));
            let revisions = told();
            let named = |revision: &Value| (revision["revision"].as_u64().unwrap(), revision["granted"].clone());
            let expected = [(1, json!([one])), (2, json!([one])), (3, json!([one])), (4, json!([one, two]))];
            assert_eq!(revisions.iter().map(named).collect::<Vec<_>>(), expected);
            assert!(allowed(&revisions[3]), "the kernel lets the next process write there");

            // What is protected opens for no answer, and an engine that is gone is told nothing.
            let data_root = std::fs::canonicalize(&bench.root.path).unwrap();
            let data_root = CanonicalDirectory::new(data_root.to_str().unwrap()).unwrap();
            assert_eq!(grant(&data_root), Err(MutationFailure::definite(FenceGrantFailure::Refused)));
            let gone = EngineGeneration::new(generation.get() + 7);
            assert_eq!(engine.open_directory(gone, &data_root, SOON), DirectoryOpened::Unconfirmed);
            assert_eq!((told().len(), on_disk(&bench)), (4, said));
            for folder in [&one, &two] {
                assert!(!next_engine_writes(&bench, folder), "the user is asked again");
            }
            assert_eq!(extension.heard("start").len(), 1, "nothing was started again");
            assert_eq!(engine.running_generation(), Some(generation));
            engine.give_back(held);
        }

        /// The engine that asked ended before it could be told, or its pipe takes nothing any more. Neither
        /// says that there is no fence.
        #[cfg(target_os = "macos")]
        #[test]
        fn a_folder_no_engine_was_told_of_is_not_granted() {
            let bench = Bench::new("s3a1-untold");
            let _aux = bench.wire_ports();
            let extension = Extension::of(&bench);
            let folders = Folders::of("s3a1-untold");
            let folder = folders.make("one");
            let (engine, _) = lazy(bench.activator.clone(), Arc::new(SystemClock::new()));
            let engine = Arc::new(engine);
            let held = engine.request_blocking(LeaseOwner::Application, EngineDemand::user("test")).unwrap();
            let gone = EngineGeneration::new(engine.running_generation().unwrap().get() + 7);
            let approvals = ProjectDirectoryApprovals { engine: Some(Arc::clone(&engine)) };
            let fence = EpochFence { account_epoch: EPOCH, engine_generation: gone, workspace_id: None };
            let granted = approvals.grant_fence_directory(&folder, &fence);
            assert!(matches!(granted, Err(MutationFailure::Ambiguous { .. })), "{granted:?}");
            engine.give_back(held);
            assert!(extension.heard("fence-revision").is_empty());

            let bench = Bench::new("s3a1-stopped");
            let _aux = bench.wire_ports();
            let stopped = bench.run(EPOCH);
            bench.stop(&stopped);
            assert_eq!(stopped.live.open_directory(&folder, SOON), DirectoryOpened::Unconfirmed);
        }

        /// A chat of the Production host whose engine asks for a folder outside the project.
        #[cfg(target_os = "macos")]
        struct Asking<'a> {
            extension: Extension<'a>,
            host: DesktopHost,
            window: WindowId,
            rt: Runtime<WindowShell>,
        }

        #[cfg(target_os = "macos")]
        impl<'a> Asking<'a> {
            fn new(bench: &'a Bench, outside: &Outside) -> Self {
                Self::started(bench, outside, outside.config())
            }

            /// The same in an application that was started as `config` says.
            fn started(bench: &'a Bench, outside: &Outside, config: HostConfig) -> Self {
                Self::with(bench, |bench| bench.host_with(outside.seams(), config).0)
            }

            fn with(bench: &'a Bench, host: impl FnOnce(&Bench) -> DesktopHost) -> Self {
                let (extension, host) = (Extension::of(bench), host(bench));
                let (window, rt) = open_drawn(&host, Surface::Conversation);
                poll_until(&host, "the window's folder", |host| host.chat(window).is_some());
                let ready = |host: &DesktopHost| host.schedule_l2_restore() && host.pending_background_jobs() == 0;
                poll_until(&host, "the restore", ready);
                let chat = Self { extension, host, window, rt };
                poll_until(&chat.host, "the engine that is warmed up", |_| chat.attached() == 1);
                chat
            }

            /// The engines that were started so far. The first is warmed up and has no key of the user yet, so
            /// what is sent goes to a later one.
            fn attached(&self) -> usize {
                self.extension.heard("codepuppy.network.attached").len()
            }

            /// Sends a prompt in a new chat, to a model the user has a key of.
            fn sends(&self) {
                let (provider, api_key) = (ProviderId::new("deepseek").unwrap(), Redacted::new(String::from("sk")));
                let account = self.host.account_service().unwrap();
                // Off the thread that draws, as the page saves it.
                let save = move || account.apply(AccountCommand::SetByokKey { provider, api_key }).unwrap();
                std::thread::spawn(save).join().unwrap();
                self.host.account_changed();
                self.host.open_chat_session(self.window, None).unwrap();
                let model = model_key(ModelSource::Byok, BYOK, "deepseek-chat");
                self.host.models_action(self.window, ModelsAction::Select(model)).unwrap();
                press_send(&self.host, self.window, "hello");
            }

            /// Waits until the engine that is the `count`th one after the one warmed up has the prompt that was
            /// sent last.
            fn reaches_engine(&self, count: usize) {
                let deadline = Instant::now() + SOON;
                loop {
                    self.host.poll_background();
                    let started = self.attached() - 1;
                    let (jobs, draft) = (self.host.pending_background_jobs(), self.host.draft(self.window));
                    if (started, jobs, draft.as_str()) == (count, 0, "") {
                        return assert_eq!(self.host.job_error(self.window), None);
                    }
                    let error = self.host.job_error(self.window);
                    assert!(Instant::now() < deadline, "{started} of {count}, {jobs} jobs, {draft:?}, {error:?}");
                    if (started, jobs) == (count, 0) {
                        // The first engine of a data root had to say which models it has before anything is sent.
                        self.host.models_action(self.window, ModelsAction::Send).unwrap();
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
            }

            /// Sends a prompt while a turn runs on the engine that is the `count`th one after the one warmed up,
            /// and which is not to have it: it waits, and no engine starts for it.
            fn sends_after_the_turn(&self, count: usize) {
                let handed_over = || self.host.session_snapshot().submissions.len();
                let before = handed_over();
                self.sends();
                // Nothing but the prompt is left to do, so what holds it up holds it up until the turn has ended.
                let waits = |host: &DesktopHost| (host.pending_background_jobs(), handed_over()) == (1, before);
                poll_until(&self.host, "the prompt that waits", waits);
                self.host.poll_background();
                assert!(waits(&self.host), "{:?}", self.host.job_error(self.window));
                self.is_the_only_engine(count);
            }

            /// The `count`th engine after the one warmed up is the one that runs, and no other one is asked for.
            fn is_the_only_engine(&self, count: usize) {
                assert_eq!(self.host.resource_states(ResourceKind::Engine), [RuntimeState::Ready]);
                assert_eq!(self.extension.heard("start").len(), 1 + count);
            }

            fn sends_to_engine(&self, count: usize) {
                self.sends();
                self.reaches_engine(count);
            }

            /// The engine ends by itself.
            fn engine_ends(&self, bench: &Bench) {
                self.extension.say(&json!({ "method": "GET", "path": "/test/exit" }));
                let is_gone = |_: &DesktopHost| bench.activator.process(EnginePurpose::Interactive).is_none();
                poll_until(&self.host, "the end of the engine", is_gone);
            }

            /// The engine asks to write in `folder`, and the user answers on the card.
            fn answers(&mut self, folder: &CanonicalDirectory, answer: ApprovalAnswer) {
                // The engine waits for an answer; what its request is about is said below.
                self.extension.request("GET", "/test/ask", Value::Null);
                poll_until(&self.host, "the request", |host| !host.pending_approvals().is_empty());
                let facts = ApprovalFacts {
                    canonical_tool_id: CanonicalToolId::new("builtin:write").unwrap(),
                    origin: ToolOrigin::Builtin,
                    namespace: None,
                    action: ApprovalAction::Write,
                    normalized_resources: vec![format!("{}/*", folder.as_str())],
                    binding_evidence_digest: None,
                    workspace_directory: Some(self.host.chat(self.window).unwrap().directory),
                    target_identity: identified(folder.as_str()),
                };
                let session = self.host.chat(self.window).unwrap().session.unwrap();
                self.host.approval_asked(ApprovalRequestId::new("per_1").unwrap(), session, facts, "write").unwrap();
                refresh(&mut self.rt);
                let receipt = self.host.answer_approval(self.window, answer).unwrap();
                assert!(receipt.is_some(), "the engine has its answer");
                self.host.flush_background();
            }

            /// The engine says `event` of the turn of the chat.
            fn says_of_the_turn(&self, event: &str) {
                self.extension.request("POST", "/test/event", json!({ "type": event }));
            }

            fn turn_starts(&self) {
                self.says_of_the_turn("session.execution.started");
                let runs = |host: &DesktopHost| {
                    let snapshot = host.session_snapshot();
                    snapshot.timelines.values().any(|chat| matches!(chat.status(), ExecutionStatus::Running { .. }))
                };
                poll_until(&self.host, "the turn", runs);
            }

            /// The page of the permissions, where the user finds what they allowed.
            fn permissions(&self) -> WindowId {
                let page = self.host.open_window(Surface::Settings).window();
                let permissions = SettingsAction::SelectSection(SettingsSectionTab::Tools);
                self.host.settings_action(page, permissions).unwrap();
                self.host.flush_background();
                page
            }

            /// The user takes the only folder that is open for good back there.
            fn takes_back(&self, bench: &Bench, folder: &CanonicalDirectory) {
                let page = self.permissions();
                assert_eq!(self.listed(page), [folder.as_str()]);
                let taken_back = UiIntent::Choose { listbox: ALLOWED, index: 0 };
                self.host.settings_intent(page, taken_back).unwrap();
                self.host.flush_background();
                assert_eq!((self.listed(page), self.host.job_error(page)), (Vec::new(), None));
                assert!(!on_disk(bench).contains(folder.as_str()), "{}", on_disk(bench));
            }

            /// What keeps the application going, while a little time passes.
            fn goes_on(&self, outside: &Outside) {
                outside.clock.advance_millis(100);
                self.host.poll_automation_schedule();
                self.host.poll_background();
                std::thread::sleep(Duration::from_millis(2));
            }

            /// Whether a command the engine starts now writes in `folder`, which it reaches by a variable: no
            /// policy that reads the command line can tell. The kernel decides under the fence the engine was
            /// told of last.
            fn writes_in(&self, folder: &CanonicalDirectory) -> bool {
                let heard = std::fs::read_to_string(self.extension.app.join("heard")).unwrap();
                let told = heard.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
                let mut profiles = told.filter_map(|told| told["profile"].as_str().map(str::to_owned));
                let profile = profiles.next_back().unwrap();
                let (folder, script) = (folder.as_str(), r#"D="$FOLDER"; echo 2 > "$D/b""#);
                let mut command = std::process::Command::new("/usr/bin/sandbox-exec");
                command.args(["-p", &profile, "/bin/sh", "-c", script]).env("FOLDER", folder);
                let ran = command.output().unwrap().status.success();
                let written = Path::new(folder).join("b");
                assert_eq!(ran, written.exists());
                std::fs::remove_file(written).ok();
                ran
            }

            /// What the page of the permissions lists.
            fn listed(&self, page: WindowId) -> Vec<String> {
                let shown = self.host.page(page).unwrap();
                let rules = (0..).map_while(|at| shown.component::<Text>(&list_item_key(ALLOWED_CONTENT, at)));
                let words = rules.map(|rule| match &rule.words {
                    ChoiceLabel::Text(rule) => rule.clone(),
                    ChoiceLabel::Message(words) => panic!("{words}"),
                });
                words.collect()
            }
        }

        /// An automation that is due every hour from now on.
        #[cfg(target_os = "macos")]
        fn hourly_brief(outside: &Outside) -> AutomationTask {
            AutomationTask {
                id: AutomationId::new("brief").unwrap(),
                name: String::from("brief"),
                prompt: String::from("write the brief"),
                enabled: true,
                schedule: ScheduleSpec::Interval { every_minutes: 60 },
                catch_up: CatchUpPolicy::SkipMissed,
                anchor: outside.clock.now_utc(),
                next_due: None,
            }
        }

        /// Fails where this process may not start another one in a sandbox: such a case would prove nothing.
        #[cfg(target_os = "macos")]
        fn needs_sandboxes() {
            let mut sandbox = std::process::Command::new("/usr/bin/sandbox-exec");
            let entered = sandbox.args(["-p", "(version 1)(allow default)", "/usr/bin/true"]).status();
            assert!(
                entered.is_ok_and(|status| status.success()),
                "this case did not run: sandbox-exec cannot be used here (inside another sandbox?)"
            );
        }

        /// What the automatic tier lets through by itself, and what it does not: `docs/specs/tool-network-egress`,
        /// AC-08, AC-15 and AC-17.
        #[cfg(target_os = "macos")]
        const BY_ITSELF: [&str; 3] = [SITE, THROUGH_A_PROXY, THROUGH_A_PROXY_6];
        #[cfg(target_os = "macos")]
        const NOT_BY_ITSELF: [&str; 3] = [OFFICE, LABORATORY, BOTH];

        /// `out` reaches the internet, whatever carries it there, and nothing else. Nobody is asked, and each
        /// connection that was let through is noted, and no other: where it ends if nobody here sees that, and what
        /// became of it. The assistant hears where the user can allow the rest. (`fakeAuto`, `special`)
        #[cfg(target_os = "macos")]
        fn goes_out_by_itself(out: &Out, passes: &std::path::Path) {
            for site in BY_ITSELF {
                out.tunnelled(&mut out.connect(site));
            }
            for site in NOT_BY_ITSELF {
                let refused = refusal(out.connect(site));
                assert!(refused.starts_with("HTTP/1.1 403 ") && refused.contains("not a public address"), "{refused}");
                assert!(refused.contains("in the permission mode 请求审批 (Ask approval)"), "{refused}");
            }
            assert!(refusal(out.connect(DOWN)).starts_with("HTTP/1.1 502 "), "it was let through and is not there");
            assert!(out.desk.held().is_empty(), "nobody is asked");
            assert_eq!(
                noted(passes),
                [
                    (SITE, false, EgressDialResult::Connected),
                    (THROUGH_A_PROXY, true, EgressDialResult::Connected),
                    (THROUGH_A_PROXY_6, true, EgressDialResult::Connected),
                    (DOWN, true, EgressDialResult::Unreachable),
                ]
                .map(|(site, is_end_unseen, result)| (site.to_owned(), is_end_unseen, result))
            );
        }

        /// The connections `log` says were let through: where to, whether nobody saw where they end, and what became
        /// of them.
        #[cfg(target_os = "macos")]
        fn noted(log: &std::path::Path) -> Vec<(String, bool, EgressDialResult)> {
            let log = read_log(&std::fs::read(log).unwrap()).unwrap();
            let result = |id: &str| {
                let mut results = log.iter().filter_map(|record| match record {
                    EgressLogRecord::Dial(dial) if dial.id() == id => Some(dial.result()),
                    _ => None,
                });
                let result = results.next().unwrap();
                assert!(results.next().is_none(), "one result for one connection");
                result
            };
            let passes = log.iter().filter_map(EgressLogRecord::as_pass);
            let noted = |pass: &EgressPassRecord| {
                (format!("{}:{}", pass.host(), pass.port()), pass.is_end_unseen(), result(pass.id()))
            };
            passes.map(noted).collect()
        }

        /// A proxy that makes addresses up only for the names it was told of carries them as before, and what it
        /// carries is noted without a claim about where it ends (`fakeOpaque`). Once it has ended, what it made up
        /// leads into the network this computer is in: that is refused, and the sites the user allowed for good stay
        /// allowed there (`expiredMapping`).
        #[cfg(target_os = "macos")]
        #[test]
        fn an_automatic_chat_goes_through_a_proxy_that_knows_some_names_until_the_proxy_ends() {
            static HAS_ENDED: AtomicBool = AtomicBool::new(false);
            fn some_names(name: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
                match name {
                    "www.example.net" | "code.example.org" => Ok(vec![SocketAddr::from(([198, 18, 0, 9], port))]),
                    _ => Err(std::io::ErrorKind::NotFound.into()),
                }
            }
            let way_to = |_| if HAS_ENDED.load(Ordering::SeqCst) { NetworkWay::Router } else { NetworkWay::Tunnel };
            const ALLOWED: &str = "code.example.org:443";
            let (bench, outside) = (Bench::new("s3a1-listed"), Outside::new(CountingEngine::managed()));
            let composition = bench.root.compose();
            let sites = composition.policy.path(PolicyDocument::EgressSites);
            let allowed =
                r#"{"v":1,"sites":[{"site":{"kind":"domain","value":"example.org"},"at":"2026-12-24T01:02:03.004Z"}]}"#;
            write(sites, allowed.as_bytes());
            let dialer = |server| LeadsTo::by_ways(some_names, way_to, server);
            let way = Way::new(&composition, outside.clock.clone(), dialer);
            let seams = HostSeams { egress_listener: Some(way.desk.clone()), ..outside.seams() };
            let mut egress = None;
            let chat = Asking::with(&bench, |bench| {
                let (host, leaves) = bench.host_with(seams, outside.config());
                egress = Some(leaves);
                host
            });
            chat.sends_to_engine(1);
            let proxy = Arc::clone(egress.unwrap().proxy());
            let at = chat.host.chat(chat.window).unwrap();
            let sessions = [(at.session.as_ref().unwrap().as_str(), at.directory.as_str())];
            chat.extension.runs(proxy.current_fence().engine_generation.get(), &sessions);
            let (out, log) = (way.engine(proxy), composition.policy.path(PolicyDocument::EgressPasses));

            for site in [THROUGH_A_PROXY, ALLOWED] {
                out.tunnelled(&mut out.connect(site));
            }
            let through_the_proxy = [(THROUGH_A_PROXY.to_owned(), true, EgressDialResult::Connected)];
            assert_eq!(noted(log), through_the_proxy, "what the user allowed is no pass of the mode");

            HAS_ENDED.store(true, Ordering::SeqCst);
            let refused = refusal(out.connect(THROUGH_A_PROXY));
            assert!(refused.starts_with("HTTP/1.1 403 ") && refused.contains("not a public address"), "{refused}");
            out.tunnelled(&mut out.connect(ALLOWED));
            assert_eq!(noted(log), through_the_proxy, "and what was refused is none");
            assert_eq!(std::fs::read_to_string(sites).unwrap(), allowed);
            assert!(out.desk.held().is_empty() && chat.host.pending_approvals().is_empty(), "nobody is asked");
        }

        #[cfg(target_os = "macos")]
        #[test]
        fn a_chat_of_the_automatic_tier_goes_out_without_a_card_and_not_into_the_local_network() {
            let (bench, outside) = (Bench::new("s3a1-automatic"), Outside::new(CountingEngine::managed()));
            let composition = bench.root.compose();
            let way = Way::new(&composition, outside.clock.clone(), LeadsTo::the_test_server);
            let seams = HostSeams { egress_listener: Some(way.desk.clone()), ..outside.seams() };
            let mut egress = None;
            let chat = Asking::with(&bench, |bench| {
                let (host, leaves) = bench.host_with(seams, outside.config());
                egress = Some(leaves);
                host
            });
            chat.sends_to_engine(1);
            let proxy = Arc::clone(egress.unwrap().proxy());
            let at = chat.host.chat(chat.window).unwrap();
            let sessions = [(at.session.as_ref().unwrap().as_str(), at.directory.as_str())];
            chat.extension.runs(proxy.current_fence().engine_generation.get(), &sessions);
            goes_out_by_itself(&way.engine(proxy), composition.policy.path(PolicyDocument::EgressPasses));
            assert!(chat.host.pending_approvals().is_empty());
        }

        /// Nobody can answer a card of a run without a window, so it goes by the automatic tier whatever its chat was
        /// set to. Beside it a chat that asks is asked for, since nobody knows whose connection it is.
        #[cfg(target_os = "macos")]
        #[test]
        fn a_run_nobody_watches_goes_out_without_a_card_and_not_into_the_local_network() {
            let (bench, outside) = (Bench::new("s3a1-unwatched"), Outside::new(CountingEngine::managed()));
            let (extension, composition) = (Extension::of(&bench), bench.root.compose());
            let way = Way::new(&composition, outside.clock.clone(), LeadsTo::the_test_server);
            let seams = HostSeams { egress_listener: Some(way.desk.clone()), ..outside.seams() };
            let (host, egress) = bench.host_with(seams, outside.config());
            let engine = bench.run(host.account_snapshot().unwrap().epoch);
            extension.hears("codepuppy.network.attached", |_| true);
            for session in ["ses_run", "ses_ask"] {
                let asks = prompt(session, Some("codepuppy-ask"));
                assert_eq!(engine.prompts.submit(&asks), PromptAdmission::Admitted);
            }
            let unwatched = vec![unattended("ses_run")];
            assert_eq!(engine.live.publish_unattended(unwatched, SOON), UnattendedDelivery::Acknowledged);
            let runs = |sessions: &[&str]| {
                let sessions: Vec<_> = sessions.iter().map(|session| (*session, "/work/repo")).collect();
                extension.runs(engine.generation.get(), &sessions);
            };
            let out = way.engine(Arc::clone(egress.proxy()));

            runs(&["ses_run"]);
            goes_out_by_itself(&out, composition.policy.path(PolicyDocument::EgressPasses));
            runs(&["ses_run", "ses_ask"]);
            let _client = out.connect(SITE);
            poll_until(&host, "the question", |_| !out.desk.held().is_empty());
            bench.stop(&engine);
        }

        /// AC-15 and BR-09 (`sameRoot`, `private`): the user has a chat work by itself while a step that asks is at
        /// work in it. That step's connections are asked about as before. The assistant reads why one was refused.
        #[cfg(target_os = "macos")]
        #[test]
        fn a_step_that_asks_still_does_when_its_chat_works_by_itself_and_the_engine_hears_of_refusals() {
            let (bench, outside) = (Bench::new("s3a1-same-root"), Outside::new(CountingEngine::managed()));
            let (extension, composition) = (Extension::of(&bench), bench.root.compose());
            let way = Way::new(&composition, outside.clock.clone(), LeadsTo::the_test_server);
            let seams = HostSeams { egress_listener: Some(way.desk.clone()), ..outside.seams() };
            let (host, egress) = bench.host_with(seams, outside.config());
            let engine = bench.run(host.account_snapshot().unwrap().epoch);
            extension.hears("codepuppy.network.attached", |_| true);
            let out = way.engine(Arc::clone(egress.proxy()));
            let sends = |turn: &str, agent: Option<&str>| {
                let message_id = MessageId::new(turn).unwrap();
                let tier = Some(PermissionTier::from_agent_name(agent));
                let turn = PromptSubmissionSnapshot { message_id, tier, ..prompt("ses_chat", agent) };
                assert_eq!(engine.prompts.submit(&turn), PromptAdmission::Admitted);
            };
            let now = engine.generation.get();
            let runs = |steps: &[&str]| {
                let steps: Vec<_> = steps.iter().map(|step| ("ses_chat", "/work/repo", *step)).collect();
                extension.runs_in(now, &steps);
            };
            sends("msg_turn_1", Some("codepuppy-ask"));
            let asks = extension.steps("ses_chat", &[]);
            runs(&[&asks]);
            sends("msg_turn_2", None);
            let by_itself = extension.steps("ses_chat", &[]);
            let mut waiting = out.connect(SITE);
            poll_until(&host, "the question", |_| !out.desk.held().is_empty());
            let told = |state: &str| extension.hears("codepuppy.network.notice", |notice| notice["state"] == state);
            assert_eq!(told("waiting")["activities"][0]["ref"]["messageID"], json!(asks));
            runs(&[&asks, &by_itself]);
            assert_eq!(out.desk.held().len(), 1, "one of the two asks, and nobody knows whose connection it is");
            runs(&[&by_itself]);
            out.tunnelled(&mut waiting);
            assert_eq!(told("allowed")["requestID"], told("waiting")["requestID"]);

            refusal(out.connect(OFFICE));
            let refused = told("denied");
            assert_eq!(
                (&refused["detail"], refused["activities"].as_array().unwrap().len()),
                (&json!("non-public"), 1)
            );
            assert_eq!(refused["sessions"][0]["sessionID"], "ses_chat");
            assert!(out.desk.held().is_empty() && host.pending_approvals().is_empty());
            bench.stop(&engine);
        }

        /// The user works in projects that lie where theirs do, which is in no temporary folder: those are open to
        /// every engine whatever the user opened.
        #[cfg(target_os = "macos")]
        impl Asking<'_> {
            /// Waits until the engine that runs writes in `folder`.
            fn writes_soon(&self, folder: &CanonicalDirectory, how: &str) {
                poll_until(&self.host, &format!("writing in the project that was {how}"), |_| self.writes_in(folder));
            }

            /// The window is in `folder`, and what follows from that is done.
            fn is_in(&self, folder: &CanonicalDirectory) {
                let is_there =
                    |host: &DesktopHost| host.chat(self.window).is_some_and(|chat| chat.directory == *folder);
                poll_until(&self.host, "the window's folder", is_there);
                poll_until(&self.host, "what follows from it", |host| host.pending_background_jobs() == 0);
                assert_eq!(self.host.job_error(self.window), None);
            }

            fn types(&self, folder: &CanonicalDirectory) {
                let path = folder.as_str().to_owned();
                self.host.workspace_action(self.window, WorkspaceAction::OpenDirectory { path }).unwrap();
                self.is_in(folder);
            }

            fn chooses(&mut self, folder: &CanonicalDirectory) {
                self.host.run_command(self.window, Command::WorkspaceChoose).unwrap();
                refresh(&mut self.rt);
                self.rt.resolve_file_dialog(Some(PathBuf::from(folder.as_str()))).unwrap();
                refresh(&mut self.rt);
                self.is_in(folder);
            }

            /// Something else than the user takes the window to `folder`.
            fn follows_a_link(&self, folder: &CanonicalDirectory) {
                let directory = folder.as_str().replace('/', "%2F");
                self.host.ingest_deep_link(&format!("codepuppy://chat?directory={directory}")).unwrap();
                self.is_in(folder);
            }

            /// Quits the application, whose engine ends with it.
            fn quits(self) {
                self.host.shutdown(SOON);
            }
        }

        /// Whether the engine that is started next writes in `folder`.
        #[cfg(target_os = "macos")]
        fn next_engine_writes(bench: &Bench, folder: &CanonicalDirectory) -> bool {
            let profile = bench.activator.spec(&bench.start(EPOCH)).unwrap().seatbelt_profile.unwrap();
            writes_under(&profile, folder)
        }

        /// AC-05 of `child-process-write-fence`: whatever way the user goes to a project, what works for them writes
        /// there at once, without a card, a rule or another engine, and so does every engine to come.
        #[cfg(target_os = "macos")]
        #[test]
        fn a_project_is_written_from_the_moment_the_user_opens_it() {
            needs_sandboxes();
            let (bench, outside) = (Bench::installed("p0-open", true), Outside::new(CountingEngine::managed()));
            let folders = Folders::of("p0-open");
            let [named, typed, chosen, later, linked, beside] =
                ["named", "typed", "chosen", "later", "linked", "beside"].map(|name| folders.make(name));
            let config = HostConfig { workspace: Some(named.clone()), ..outside.config() };
            let mut chat = Asking::started(&bench, &outside, config);
            let (said, documents) = (on_disk(&bench), || on_disk(&bench));
            chat.sends_to_engine(1);
            assert!(chat.writes_in(&named), "named as the application was started");

            chat.types(&typed);
            chat.writes_soon(&typed, "typed");
            chat.chooses(&chosen);
            chat.writes_soon(&chosen, "chosen in the panel");
            let shell = chat.host.open_window_in(later.clone());
            let other = shell.window();
            let mut second = shell.headless(VIEWPORT, Env::new(false, 2.0));
            second.frame(0.0);
            chat.writes_soon(&later, "named by a later start");
            assert_eq!(chat.host.chat(other).unwrap().directory, later);
            chat.host.close_window(other);

            // A folder that only a link names is opened by nobody, also when the window comes back to it, until the
            // user begins a chat there.
            chat.follows_a_link(&linked);
            for (command, folder) in [(Command::GoBack, &chosen), (Command::GoForward, &linked)] {
                chat.host.run_command(chat.window, command).unwrap();
                chat.is_in(folder);
            }
            assert!(!chat.writes_in(&linked) && !next_engine_writes(&bench, &linked));
            chat.host.run_command(chat.window, Command::SessionNew).unwrap();
            chat.writes_soon(&linked, "taken for a new chat");

            for project in [&named, &typed, &chosen, &later, &linked] {
                assert!(chat.writes_in(project) && next_engine_writes(&bench, project), "{project:?}");
            }
            assert!(!chat.writes_in(&beside) && !next_engine_writes(&bench, &beside), "nobody opened it");
            chat.is_the_only_engine(1);
            assert!(chat.host.pending_approvals().is_empty());
            assert_eq!(documents(), said, "that is no rule of theirs");
            assert_eq!(chat.listed(chat.permissions()), [""; 0], "the user finds none among those they gave");
        }

        /// The engine has the project open before the first message there reaches it, also where it did not take the
        /// fence as the window went there.
        #[cfg(target_os = "macos")]
        #[test]
        fn a_message_finds_its_project_open() {
            needs_sandboxes();
            let (bench, outside) = (Bench::installed("p0-send", true), Outside::new(CountingEngine::managed()));
            let chat = Asking::new(&bench, &outside);
            let folders = Folders::of("p0-send");
            let project = folders.make("project");
            chat.sends_to_engine(1);
            let told = || chat.extension.heard("fence-revision").len();
            let before = told();
            chat.extension.takes_fences("failed");
            chat.types(&project);
            assert_eq!(told(), before + 1, "it was told, and goes on with the fence it had");
            chat.extension.takes_fences("ack");
            chat.sends_to_engine(1);
            assert_eq!(told(), before + 2);
            assert!(chat.writes_in(&project));
            chat.sends_to_engine(1);
            assert_eq!(told(), before + 2, "it is open");
        }

        /// The next start of the application goes on in the folder of the last one, and the engine writes there from
        /// the first message on if the user had opened it. What a link had named is still opened by nobody.
        #[cfg(target_os = "macos")]
        #[test]
        fn a_project_is_open_after_a_restart_and_a_folder_of_a_link_is_not() {
            needs_sandboxes();
            let (root, outside) =
                (TempRoot::new("p0-again", BuildChannel::Dev), Outside::new(CountingEngine::managed()));
            let folders = Folders::of("p0-again");
            let (project, linked) = (folders.make("project"), folders.make("linked"));
            let run = |config: HostConfig, act: &dyn Fn(&Bench, Asking<'_>)| {
                let bench = Bench::over(TempRoot::borrowed(root.path.clone(), root.channel), true, |_| None);
                act(&bench, Asking::started(&bench, &outside, config));
            };
            let again = || HostConfig { workspace: None, ..outside.config() };
            run(outside.config(), &|_, chat| {
                chat.sends_to_engine(1);
                chat.types(&project);
                chat.quits();
            });
            run(again(), &|_, chat| {
                chat.is_in(&project);
                // The key of the user is there from the first engine on, which is the only one.
                chat.sends_to_engine(0);
                assert!(chat.writes_in(&project));
                assert!(chat.extension.heard("fence-revision").is_empty(), "they started with it");
                chat.follows_a_link(&linked);
                chat.quits();
            });
            run(again(), &|bench, chat| {
                chat.is_in(&linked);
                chat.sends_to_engine(0);
                assert!(!chat.writes_in(&linked) && chat.writes_in(&project));
                // A new window begins in the folder the last run ended in, which is still nobody's.
                let (beside, _rt) = open_drawn(&chat.host, Surface::Conversation);
                poll_until(&chat.host, "the new window's folder", |host| host.chat(beside).is_some());
                assert_eq!(chat.host.chat(beside).unwrap().directory, linked);
                assert!(!next_engine_writes(bench, &linked) && next_engine_writes(bench, &project));
                chat.quits();
            });
        }

        /// A project stays one while a window has it. Closed in the last of them it is as the released client has it:
        /// the engine that runs keeps it, the next one starts without, and to open it again makes it one again.
        #[cfg(target_os = "macos")]
        #[test]
        fn a_project_that_is_closed_everywhere_is_none_for_the_next_engine() {
            needs_sandboxes();
            let (bench, outside) = (Bench::installed("p0-close", true), Outside::new(CountingEngine::managed()));
            let chat = Asking::new(&bench, &outside);
            let folders = Folders::of("p0-close");
            let project = folders.make("project");
            chat.types(&project);
            let shell = chat.host.open_window_in(project.clone());
            let other = shell.window();
            let mut second = shell.headless(VIEWPORT, Env::new(false, 2.0));
            second.frame(0.0);
            poll_until(&chat.host, "the other window's folder", |host| host.chat(other).is_some());
            chat.writes_soon(&project, "typed");
            let close = |window: WindowId| {
                chat.host.workspace_action(window, WorkspaceAction::CloseWorkspace).unwrap();
                poll_until(&chat.host, "what follows from it", |host| host.pending_background_jobs() == 0);
            };
            close(chat.window);
            assert!(next_engine_writes(&bench, &project), "the other window has it");
            close(other);
            assert!(!next_engine_writes(&bench, &project) && chat.writes_in(&project));
            chat.types(&project);
            assert!(next_engine_writes(&bench, &project) && chat.writes_in(&project));
        }

        /// The card of a chat opens the folder in the engine that asks before it answers the engine, and
        /// "once" is as long as that engine runs: it becomes no rule, and the next one starts without.
        #[cfg(target_os = "macos")]
        #[test]
        fn an_approved_card_opens_its_folder_in_the_engine_that_asks() {
            needs_sandboxes();
            let (bench, outside) = (Bench::new("a6-once"), Outside::new(CountingEngine::managed()));
            let mut chat = Asking::new(&bench, &outside);
            let folders = Folders::of("a6-once");
            let opened = folders.make("opened");
            chat.sends_to_engine(1);
            assert!(!chat.writes_in(&opened), "nobody opened it yet");
            chat.answers(&opened, ApprovalAnswer::AllowOnce);
            let revision = chat.extension.hears("fence-revision", |_| true);
            assert_eq!((&revision["revision"], &revision["granted"]), (&json!(1), &json!([opened])));
            assert!(chat.writes_in(&opened));

            chat.engine_ends(&bench);
            chat.sends_to_engine(2);
            assert!(!chat.writes_in(&opened), "the user is asked again");
            assert!(!on_disk(&bench).contains(opened.as_str()), "{}", on_disk(&bench));
            assert_eq!(chat.listed(chat.permissions()), [""; 0], "the user allowed nothing for good");
        }

        /// "Always" is one rule of the account and the project. Every engine of that account starts with the
        /// folder and none of another one; without the rule the next turn is without the folder.
        #[cfg(target_os = "macos")]
        #[test]
        fn a_folder_opened_for_good_is_open_to_the_engines_of_its_account_until_its_rule_is_taken_back() {
            needs_sandboxes();
            let (bench, outside) = (Bench::new("a6-always"), Outside::new(CountingEngine::managed()));
            let mut chat = Asking::new(&bench, &outside);
            let folders = Folders::of("a6-always");
            let opened = folders.make("opened");
            chat.sends_to_engine(1);
            chat.answers(&opened, ApprovalAnswer::AllowAlways);
            assert!(chat.writes_in(&opened));
            chat.engine_ends(&bench);
            chat.sends_to_engine(2);
            assert!(chat.writes_in(&opened), "nobody is asked again");

            // Somebody else works on this computer, and then the first one again.
            sign_in(&chat.host, &outside, chat.window, "user-7");
            chat.sends_to_engine(3);
            assert!(!chat.writes_in(&opened), "it is another account's");
            sign_out(&chat.host, chat.window);
            chat.sends_to_engine(4);
            assert!(chat.writes_in(&opened));

            let rule = format!("{}/*", opened.as_str());
            let saved = on_disk(&bench);
            assert!(saved.contains(&rule), "{saved}");
            assert_eq!(saved.matches(opened.as_str()).count(), saved.matches(&rule).count(), "there is one record");

            // Taken back while a turn runs: that one goes on as it began.
            chat.turn_starts();
            chat.takes_back(&bench, &opened);
            // The next turn waits for the one that runs, and then gets an engine of its own.
            chat.sends_after_the_turn(4);
            assert!(chat.writes_in(&opened), "the turn goes on");
            chat.says_of_the_turn("session.execution.succeeded");
            chat.reaches_engine(5);
            assert!(!chat.writes_in(&opened), "the user is asked again");
        }

        /// OBS #1 & Cause A: allowing a folder requested through a symlink opens its real directory in a newly
        /// started engine process across an application restart (proving `managed_engine.rs` startup folder
        /// loading and writing the final file through the symlink), and if that real directory is later moved
        /// away and replaced by a symlink to another folder, the next engine grants nothing to the new target.
        #[cfg(target_os = "macos")]
        #[test]
        fn a_folder_opened_for_good_through_a_link_writes_across_a_restart_until_replaced_by_another_link() {
            use codepuppy_ui::components::ApprovalTarget;

            needs_sandboxes();
            let (root, outside) =
                (TempRoot::new("a6-link-restart", BuildChannel::Dev), Outside::new(CountingEngine::managed()));
            let folders = Folders::of("a6-link-restart");
            let (real_dir, other_dir) = (folders.make("real-target"), folders.make("other-target"));
            let link_path = folders.0.join("via-link");
            std::os::unix::fs::symlink(real_dir.as_str(), &link_path).unwrap();
            let link_str = link_path.to_str().unwrap().to_owned();

            let writes_via_link = |chat: &Asking<'_>, link: &str, name: &str, content: &str| -> bool {
                let heard = std::fs::read_to_string(chat.extension.app.join("heard")).unwrap();
                let profile = heard
                    .lines()
                    .filter_map(|line| {
                        serde_json::from_str::<Value>(line).unwrap()["profile"].as_str().map(str::to_owned)
                    })
                    .next_back()
                    .unwrap();
                let mut command = std::process::Command::new("/usr/bin/sandbox-exec");
                command
                    .args(["-p", &profile, "/bin/sh", "-c", r#"printf '%s' "$BODY" > "$LINK/$NAME""#])
                    .env("LINK", link)
                    .env("NAME", name)
                    .env("BODY", content);
                command.output().unwrap().status.success()
            };

            // 1) First process run: request arrives through `via-link`, card shows `real_dir`, `AllowAlways` saves `real_dir/*`.
            {
                let bench = Bench::over(TempRoot::borrowed(root.path.clone(), root.channel), true, |_| None);
                let mut chat = Asking::started(&bench, &outside, outside.config());
                chat.sends_to_engine(1);
                assert!(!writes_via_link(&chat, &link_str, "before.txt", "denied"));
                assert!(!Path::new(real_dir.as_str()).join("before.txt").exists());

                chat.extension.request("GET", "/test/ask", Value::Null);
                poll_until(&chat.host, "the request", |host| !host.pending_approvals().is_empty());
                let targets = identified(&link_str).unwrap();
                let facts = ApprovalFacts {
                    canonical_tool_id: CanonicalToolId::new("builtin:write").unwrap(),
                    origin: ToolOrigin::Builtin,
                    namespace: None,
                    action: ApprovalAction::Write,
                    normalized_resources: targets.card_resources(),
                    binding_evidence_digest: None,
                    workspace_directory: Some(chat.host.chat(chat.window).unwrap().directory),
                    target_identity: Some(targets),
                };
                let session = chat.host.chat(chat.window).unwrap().session.unwrap();
                chat.host.approval_asked(ApprovalRequestId::new("per_1").unwrap(), session, facts, "write").unwrap();
                refresh(&mut chat.rt);
                let shown = chat
                    .host
                    .page(chat.window)
                    .unwrap()
                    .component::<ApprovalTarget>("conversation/approval:target")
                    .and_then(|asked| asked.target.clone());
                assert_eq!(shown, Some(format!("{}/*", real_dir.as_str())), "card must show canonical real folder");
                assert!(chat.host.answer_approval(chat.window, ApprovalAnswer::AllowAlways).unwrap().is_some());
                chat.host.flush_background();
                let saved = on_disk(&bench);
                assert!(saved.contains(&format!("{}/*", real_dir.as_str())) && !saved.contains("via-link"), "{saved}");
                chat.quits();
            }

            // 2) Second process run on the same data root: new engine starts with `real_dir` in its startup fence
            // (zero runtime `fence-revision` messages) and writes the final file through `via-link`.
            {
                let bench = Bench::over(TempRoot::borrowed(root.path.clone(), root.channel), true, |_| None);
                let chat = Asking::started(&bench, &outside, outside.config());
                chat.sends_to_engine(0);
                assert!(chat.extension.heard("fence-revision").is_empty(), "must come from startup saved folders");
                assert!(writes_via_link(&chat, &link_str, "after-restart.txt", "through-link-bytes"));
                assert_eq!(
                    std::fs::read_to_string(Path::new(real_dir.as_str()).join("after-restart.txt")).unwrap(),
                    "through-link-bytes"
                );
                chat.quits();
            }

            // 3) Third process run after `real_dir` is moved away and replaced at its path by a symlink to `other_dir`:
            // `still_opened` refuses the replaced symlink and `other_dir` receives no write grant.
            std::fs::rename(real_dir.as_str(), format!("{}-moved", real_dir.as_str())).unwrap();
            std::os::unix::fs::symlink(other_dir.as_str(), real_dir.as_str()).unwrap();
            {
                let bench = Bench::over(TempRoot::borrowed(root.path.clone(), root.channel), true, |_| None);
                let chat = Asking::started(&bench, &outside, outside.config());
                chat.sends_to_engine(0);
                assert!(!writes_via_link(&chat, &link_str, "escaped.txt", "nope"));
                assert!(!chat.writes_in(&other_dir));
                assert!(!Path::new(other_dir.as_str()).join("escaped.txt").exists());
                chat.quits();
            }
        }

        /// Nobody is there to say no to what a run does, so one that comes due works in no folder the user
        /// took back, also while the engine that still has it open is at work.
        #[cfg(target_os = "macos")]
        #[test]
        fn an_automation_that_comes_due_does_not_work_in_a_folder_that_was_taken_back() {
            needs_sandboxes();
            let (bench, outside) = (Bench::new("a6-automation"), Outside::new(CountingEngine::managed()));
            let mut chat = Asking::new(&bench, &outside);
            let folders = Folders::of("a6-automation");
            let opened = folders.make("opened");
            chat.sends_to_engine(1);
            chat.answers(&opened, ApprovalAnswer::AllowAlways);
            chat.host.upsert_automation(hourly_brief(&outside)).unwrap();
            chat.turn_starts();
            chat.takes_back(&bench, &opened);

            let reaches = |is: fn(&RunPhase) -> bool| {
                let deadline = Instant::now() + SOON;
                while !chat.host.automation_snapshot().unwrap().runs.iter().any(|run| is(&run.phase)) {
                    assert!(Instant::now() < deadline, "{:?}", chat.host.automation_snapshot());
                    chat.goes_on(&outside);
                }
            };
            outside.clock.advance_millis(3_600_000);
            reaches(|phase| *phase == RunPhase::WaitsForEngine);
            chat.is_the_only_engine(1);
            assert!(chat.writes_in(&opened), "the turn goes on");
            chat.says_of_the_turn("session.execution.succeeded");
            reaches(|phase| matches!(phase, RunPhase::Running { .. } | RunPhase::Succeeded { .. }));
            assert!(!chat.writes_in(&opened) && chat.extension.heard("start").len() == 1 + 2);
        }

        /// An ordinary managed engine start must refuse with `engine-not-wired` when no host ports
        /// are wired at all, and when any single one of the five host ports is omitted alone.
        #[test]
        fn a_host_wired_engine_refuses_to_start_when_a_host_port_is_missing() {
            use codepuppy_desktop::composition::account_link::AccountLink;
            use codepuppy_desktop::composition::engine::EngineLossWatcher;
            use codepuppy_desktop::runtime::RuntimeDiagnostics;

            struct NoopWatcher;
            impl EngineLossWatcher for NoopWatcher {
                fn engine_lost(&self, _: EngineGeneration) {}
            }

            // 0 ports wired: completely unwired ordinary start must not fall back to empty defaults.
            let unwired = Bench::new("s3a1-unwired-all");
            let failure = unwired.activator.activate_engine(&unwired.start(EPOCH)).unwrap_err();
            assert_eq!(
                (failure.code.as_str(), failure.cleaned_up),
                ("engine-not-wired", true),
                "completely unwired ordinary start must refuse"
            );

            // Auxiliary composed host supplies real `SidecarAnswers` and `EngineEgress` values.
            let aux = Bench::new("s3a1-unwired-aux");
            let outside = Outside::new(CountingEngine::managed());
            let (aux_host, egress) = aux.host_with(outside.seams(), outside.config());
            let answers = aux_host.sidecar_answers();

            for missing in ["watch_losses", "report_to", "answer_with", "leave_through", "call_models_as"] {
                let bench = Bench::new(&format!("s3a1-missing-{missing}"));
                if missing != "watch_losses" {
                    bench.activator.watch_losses(Arc::new(NoopWatcher));
                }
                if missing != "report_to" {
                    bench.activator.report_to(Arc::new(RuntimeDiagnostics::default()));
                }
                if missing != "answer_with" {
                    bench.activator.answer_with(answers.clone());
                }
                if missing != "leave_through" {
                    bench.activator.leave_through(Arc::clone(&egress));
                }
                if missing != "call_models_as" {
                    bench.activator.call_models_as(Arc::new(AccountLink::default()));
                }
                let failure = bench.activator.activate_engine(&bench.start(EPOCH)).unwrap_err();
                assert_eq!(
                    (failure.code.as_str(), failure.cleaned_up),
                    ("engine-not-wired", true),
                    "missing single port {missing} must refuse ordinary start"
                );
            }
        }
    }
}
