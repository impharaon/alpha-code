#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use codepuppy_contracts::pipe_frame::CONTROL_ENVELOPE_VERSION;
use serde_json::{Value, json};

use super::*;
use crate::multiplexer::{MultiplexerLimits, MuxEvent};

const G1: EngineGeneration = EngineGeneration::new(1);
const G2: EngineGeneration = EngineGeneration::new(2);
const HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn mux() -> PipeMultiplexer {
    let mut mux = PipeMultiplexer::new(MultiplexerLimits::DEFAULT).unwrap();
    mux.begin_generation(G1).unwrap();
    mux
}

fn ledger() -> InboundRequestLedger {
    let mut ledger = InboundRequestLedger::new();
    ledger.begin_generation(G1);
    ledger
}

/// The JSON object a control frame carries.
fn body(frame: &PipeFrame) -> Value {
    match frame {
        PipeFrame::ControlJson { payload } => serde_json::from_slice(payload).unwrap(),
        other => panic!("not a control frame: {other:?}"),
    }
}

/// An inbound control message as the multiplexer delivers it: envelope header plus `members`.
fn inbound(generation: u32, request_id: u64, kind: &str, members: Value) -> InboundControl {
    let mut object = members.as_object().cloned().unwrap_or_default();
    object.insert("v".into(), json!(CONTROL_ENVELOPE_VERSION));
    object.insert("generation".into(), json!(generation));
    object.insert("requestId".into(), json!(request_id));
    object.insert("kind".into(), json!(kind));
    let payload = serde_json::to_vec(&Value::Object(object)).unwrap();
    // Through the real multiplexer, so the fence and header parsing are the production ones.
    let mut receiver = PipeMultiplexer::new(MultiplexerLimits::DEFAULT).unwrap();
    receiver.begin_generation(EngineGeneration::new(u64::from(generation))).unwrap();
    match receiver.accept(PipeFrame::control(payload).unwrap()).as_slice() {
        [MuxEvent::Control(control)] => control.clone(),
        other => panic!("{other:?}"),
    }
}

fn start_input(host_target: HostTarget, fence_required: bool, profile: Option<&str>) -> StartCommandInput {
    StartCommandInput {
        host_target,
        fence_required,
        seatbelt_profile: profile.map(str::to_owned),
        hostname: String::from("127.0.0.1"),
        port: 4096,
        password: Redacted::new(String::from("engine-pass-123")),
        credentials: CredentialsTable::default(),
    }
}

#[test]
fn a_fenced_macos_start_without_a_seatbelt_profile_is_refused() {
    for profile in [None, Some(""), Some("   ")] {
        assert_eq!(
            StartCommand::build(start_input(HostTarget::MacOs, true, profile)).unwrap_err(),
            StartRefusal::SeatbeltProfileMissing,
            "{profile:?}"
        );
    }
    let start = StartCommand::build(start_input(HostTarget::MacOs, true, Some("(version 1)(deny default)"))).unwrap();
    let sent = body(&start.encode(&mut mux()).unwrap());
    assert_eq!(sent["kind"], "start");
    assert_eq!(sent["fence"], json!({ "kind": "seatbelt", "profile": "(version 1)(deny default)" }));
    assert_eq!(sent["password"], "engine-pass-123");
    assert_eq!(sent["credentials"], json!({}));
}

#[test]
fn windows_launches_under_a_job_object_without_a_seatbelt_profile() {
    let start = StartCommand::build(start_input(HostTarget::Windows, true, None)).unwrap();
    assert_eq!(start.fence(), Some(&ProcessFence::JobObject));
    let sent = body(&start.encode(&mut mux()).unwrap());
    assert_eq!(sent["fence"], json!({ "kind": "job-object" }));
    assert_eq!(
        StartCommand::build(start_input(HostTarget::Windows, true, Some("(version 1)"))).unwrap_err(),
        StartRefusal::SeatbeltProfileOnNonMac
    );
    assert_eq!(
        StartCommand::build(start_input(HostTarget::Linux, true, None)).unwrap_err(),
        StartRefusal::FenceUnavailable,
        "a host with no fence never starts a fenced engine unfenced"
    );
    let unfenced = StartCommand::build(start_input(HostTarget::MacOs, false, None)).unwrap();
    assert!(body(&unfenced.encode(&mut mux()).unwrap()).get("fence").is_none());
}

#[test]
fn a_start_command_never_prints_its_password() {
    let start = StartCommand::build(start_input(HostTarget::Windows, false, None)).unwrap();
    assert!(!format!("{start:?}").contains("engine-pass-123"));
    let bad = StartCommandInput { port: 0, ..start_input(HostTarget::Windows, false, None) };
    assert_eq!(StartCommand::build(bad).unwrap_err(), StartRefusal::InvalidListenAddress);
}

#[test]
fn credentials_travel_as_the_codepuppy_credentials_record() {
    let table = CredentialsTable::new(vec![
        CredentialRefEntry::new("/u/secrets/platform", Redacted::new("tok".into()), CredentialUse::Inline).unwrap(),
        CredentialRefEntry::new(
            "/u/secrets/github",
            Redacted::new("ghp".into()),
            CredentialUse::Connector { server: "github".into() },
        )
        .unwrap(),
    ])
    .unwrap();
    let frame =
        HostNotice::Credentials(CredentialsSnapshot { revision: 4, credentials: table }).encode(&mut mux()).unwrap();
    let sent = body(&frame);
    assert_eq!(sent["kind"], "credentials.snapshot");
    assert_eq!(sent["revision"], 4);
    assert_eq!(
        sent["credentials"],
        json!({
            "/u/secrets/platform": { "value": "tok", "use": { "kind": "inline" } },
            "/u/secrets/github": { "value": "ghp", "use": { "kind": "connector", "server": "github" } },
        })
    );
    assert!(CredentialRefEntry::new("relative/key", Redacted::new("x".into()), CredentialUse::Inline).is_err());
    let duplicate = |key: &str| CredentialRefEntry::new(key, Redacted::new("x".into()), CredentialUse::Inline).unwrap();
    assert!(CredentialsTable::new(vec![duplicate("/a"), duplicate("/a")]).is_err());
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
fn an_untrusted_project_never_receives_executable_definitions() {
    let directory = CanonicalDirectory::new("/work/repo").unwrap();
    let reply = ProjectConfigViewReply::new(directory.clone(), false, sections());
    assert_eq!(
        reply.allowed_sections().withheld(),
        [
            WithheldItem { kind: WithheldKind::Mcp, name: "evil".into(), file: ".opencode/opencode.jsonc".into() },
            WithheldItem {
                kind: WithheldKind::Plugin,
                name: "plugin-x".into(),
                file: ".opencode/opencode.jsonc".into()
            },
            WithheldItem {
                kind: WithheldKind::CommandRun,
                name: "deploy".into(),
                file: ".opencode/opencode.jsonc".into()
            },
        ]
    );
    let mut mux = mux();
    let mut ledger = ledger();
    let request = decode_inbound(&inbound(1, 30, "project-config-view", json!({ "directory": "/work/repo" }))).unwrap();
    let ticket = ledger.admit(&request).unwrap();
    let frame = send_reply(&mut mux, &mut ledger, ticket, &HostReply::ProjectConfigView(reply)).unwrap();
    let sent = body(&frame);
    assert_eq!((sent["kind"].as_str(), sent["requestId"].as_u64()), (Some("project-config-view-reply"), Some(30)));
    assert_eq!(sent["trusted"], false);
    let allowed = &sent["allowedSections"];
    for executable in ["mcp", "plugins", "commands"] {
        assert_eq!(allowed[executable], json!([]), "{executable}");
    }
    assert_eq!(allowed["instructions"], json!(["AGENTS.md"]));
    assert!(
        !String::from_utf8(match frame {
            PipeFrame::ControlJson { payload } => payload,
            _ => unreachable!(),
        })
        .unwrap()
        .contains("evil-server")
    );

    let trusted = ProjectConfigViewReply::new(directory, true, sections());
    assert_eq!(trusted.allowed_sections().withheld(), []);
    assert!(trusted.allowed_sections().carries_executables());
}

#[test]
fn host_code_begin_and_settle_correlate_by_integer_id_and_answer_once() {
    let mut mux = mux();
    let mut ledger = ledger();
    let begin = inbound(
        1,
        7,
        "host-code.begin",
        json!({
            "type": "host-code.begin", "id": 7, "packageId": "pkg-a", "scopeKey": "global", "entryId": "main",
            "directory": "/work/repo", "digest": { "kind": "pinned", "runtimeDigest": format!("sha256:{HEX}") },
        }),
    );
    let decoded = decode_inbound(&begin).unwrap();
    let SidecarInbound::HostCodeBegin(request) = &decoded.message else { panic!("{decoded:?}") };
    assert_eq!(request.package_id.as_str(), "pkg-a");
    assert_eq!(request.digest, HostCodeDigest::Pinned { runtime_digest: Sha256Digest::parse_hex(HEX).unwrap() });

    let ticket = ledger.admit(&decoded).unwrap();
    assert_eq!(ledger.admit(&decoded).unwrap_err(), LedgerError::DuplicateRequest(7));
    let attempt = HostCodeAttemptId::new("att-1").unwrap();
    let wrong = HostReply::HostCodeSettle(HostCodeSettleReply { recorded: true });
    let wrong_ticket = ReplyTicket { generation: G1, request_id: 7, method: RequestMethod::HostCodeBegin };
    assert_eq!(
        send_reply(&mut mux, &mut ledger, wrong_ticket, &wrong).unwrap_err(),
        WireError::Ledger(LedgerError::MethodMismatch {
            request_id: 7,
            expected: RequestMethod::HostCodeBegin,
            actual: RequestMethod::HostCodeSettle
        })
    );
    let frame =
        send_reply(&mut mux, &mut ledger, ticket, &HostReply::HostCodeBegin(HostCodeBeginReply::admitted(attempt)))
            .unwrap();
    let sent = body(&frame);
    assert_eq!(
        (sent["kind"].as_str(), sent["requestId"].as_u64(), sent["type"].as_str(), sent["id"].as_u64()),
        (Some("host-code.begin.reply"), Some(7), Some("host-code.begin.reply"), Some(7))
    );
    assert_eq!((sent["admitted"].as_bool(), sent["attemptId"].as_str()), (Some(true), Some("att-1")));
    assert!(sent.get("reason").is_none());
    let replayed = ReplyTicket { generation: G1, request_id: 7, method: RequestMethod::HostCodeBegin };
    let again = HostReply::HostCodeBegin(HostCodeBeginReply::refused(HostCodeError::Quarantined));
    assert_eq!(
        send_reply(&mut mux, &mut ledger, replayed, &again).unwrap_err(),
        WireError::Ledger(LedgerError::UnknownRequest(7)),
        "a request is answered once"
    );

    let settle = inbound(
        1,
        8,
        "host-code.settle",
        json!({
            "type": "host-code.settle", "id": 8, "attemptId": "att-1", "phase": "load-failed",
            "reason": "load-failed", "detail": "boom with Authorization: Bearer abcdefgh",
        }),
    );
    let decoded = decode_inbound(&settle).unwrap();
    let SidecarInbound::HostCodeSettle(request) = &decoded.message else { panic!("{decoded:?}") };
    assert_eq!(
        request.outcome,
        HostCodeOutcome::LoadFailed {
            reason: HostCodeLoadFailure::LoadFailed,
            detail: Some("boom with Authorization: [REDACTED]".into())
        }
    );
    let ticket = ledger.admit(&decoded).unwrap();
    let frame =
        send_reply(&mut mux, &mut ledger, ticket, &HostReply::HostCodeSettle(HostCodeSettleReply { recorded: true }))
            .unwrap();
    assert_eq!(body(&frame)["recorded"], true);
    assert_eq!(ledger.awaiting(), 0);
}

#[test]
fn family_two_bodies_must_agree_with_their_envelope() {
    let base = json!({ "packageId": "p", "scopeKey": "s", "entryId": "e", "directory": "/w",
        "digest": { "kind": "observed", "entryDigest": format!("sha256:{HEX}") } });
    let with = |extra: Value| {
        let mut object = base.as_object().cloned().unwrap();
        object.extend(extra.as_object().cloned().unwrap());
        Value::Object(object)
    };
    assert_eq!(
        decode_inbound(&inbound(1, 7, "host-code.begin", with(json!({ "id": 8 })))).unwrap_err(),
        WireError::IdMismatch { envelope: 7, body: 8 }
    );
    assert_eq!(
        decode_inbound(&inbound(1, 7, "host-code.begin", with(json!({ "id": 7, "type": "host-code.settle" }))))
            .unwrap_err(),
        WireError::TypeMismatch { envelope: "host-code.begin".into(), body: "host-code.settle".into() }
    );
    assert!(matches!(
        decode_inbound(&inbound(1, 7, "host-code.begin", json!({ "id": 7 }))).unwrap_err(),
        WireError::MalformedBody { .. }
    ));
    assert_eq!(
        decode_inbound(&inbound(1, 7, "codepuppy.nope", json!({ "id": 7 }))).unwrap_err(),
        WireError::UnknownKind("codepuppy.nope".into())
    );
}

#[test]
fn a_reply_after_the_generation_moved_on_is_refused_and_nothing_is_sent() {
    let mut mux = mux();
    let mut ledger = ledger();
    let request = decode_inbound(&inbound(
        1,
        3,
        "codepuppy.cloud.access.get",
        json!({ "type": "codepuppy.cloud.access.get", "id": 3 }),
    ))
    .unwrap();
    assert_eq!(request.message, SidecarInbound::CloudAccess);
    let ticket = ledger.admit(&request).unwrap();
    mux.begin_generation(G2).unwrap();
    let reply = HostReply::CloudAccess(CloudAccessReply { state: CloudAccessState::Ready, host: None });
    assert_eq!(
        send_reply(&mut mux, &mut ledger, ticket, &reply).unwrap_err(),
        WireError::Ledger(LedgerError::StaleGeneration { request_id: 3, request: 1, current: 2 })
    );
    assert_eq!(ledger.begin_generation(G2), [(3, RequestMethod::CloudAccess)]);
    let stale = decode_inbound(&inbound(1, 4, "codepuppy.cloud.access.get", json!({ "id": 4 }))).unwrap();
    assert_eq!(
        ledger.admit(&stale).unwrap_err(),
        LedgerError::StaleGeneration { request_id: 4, request: 1, current: 2 }
    );
}

#[test]
fn native_source_sync_is_answered_with_the_untyped_reply_object() {
    let mut mux = mux();
    let mut ledger = ledger();
    let sync = inbound(
        1,
        12,
        "codepuppy.package.source",
        json!({
            "type": "codepuppy.package.source", "operation": "sync", "id": 12, "directory": "/work/repo",
            "sources": [{ "file": ".opencode/agent/docs.md", "kind": "agent", "entry": "docs", "active": true }],
        }),
    );
    let decoded = decode_inbound(&sync).unwrap();
    let SidecarInbound::PackageSource(request) = &decoded.message else { panic!("{decoded:?}") };
    assert_eq!(request.sources[0].kind, NativeFileKind::Agent);
    let state = NativeFileState {
        file: ".opencode/agent/docs.md".into(),
        kind: NativeFileKind::Agent,
        entry: "docs".into(),
        target: None,
        desired_state: DesiredState::Disabled,
        removed: false,
    };
    let reply = NativeFileSyncReply::Recorded { states: vec![state.clone()] };
    let ticket = ledger.admit(&decoded).unwrap();
    let frame = send_reply(&mut mux, &mut ledger, ticket, &HostReply::PackageSource(reply.clone())).unwrap();
    let sent = body(&frame);
    assert_eq!(sent["kind"], "codepuppy.package.source.reply");
    assert!(sent.get("type").is_none(), "the sync reply body has no type member");
    assert_eq!((sent["id"].as_u64(), sent["ok"].as_bool()), (Some(12), Some(true)));
    assert_eq!(sent["states"][0]["desiredState"], "disabled");

    let reply_body = json!({ "id": 12, "ok": true, "states": [sent["states"][0].clone()] });
    assert_eq!(NativeFileSyncReply::decode(reply_body.to_string().as_bytes()).unwrap(), (12, reply));
    let failed = json!({ "id": 13, "ok": false, "code": "write-failed", "message": "disk full" });
    assert_eq!(
        NativeFileSyncReply::decode(failed.to_string().as_bytes()).unwrap(),
        (13, NativeFileSyncReply::Failed { code: NativeFileSyncFailure::WriteFailed, message: "disk full".into() })
    );
    for bad in [
        json!({ "id": 1, "ok": true }),
        json!({ "id": 1, "ok": false, "code": "write-failed" }),
        json!({ "id": 1, "ok": true, "states": [], "code": "unavailable", "message": "x" }),
        json!({ "id": 1, "ok": true, "states": [], "type": "codepuppy.package.source.reply" }),
    ] {
        assert!(NativeFileSyncReply::decode(bad.to_string().as_bytes()).is_err(), "{bad}");
    }
}

#[test]
fn an_install_subject_request_with_an_unmodelled_connector_declaration_is_refused_not_dropped() {
    let request = inbound(
        1,
        5,
        "codepuppy.hub.install-subject.request",
        json!({ "type": "codepuppy.hub.install-subject.request", "id": 5, "ref": "catalog:pdf", "scope": "this-project",
            "directory": "/w", "connector": { "loopbackPorts": [8080] } }),
    );
    assert_eq!(
        decode_inbound(&request).unwrap_err(),
        WireError::Unsupported("an install-subject connector declaration")
    );
    let plain = inbound(
        1,
        6,
        "codepuppy.hub.install-subject.request",
        json!({ "id": 6, "ref": { "kind": "created", "draft": { "searchId": "s", "name": "n", "description": "d",
            "files": [{ "path": "a.md", "text": "x" }] } } }),
    );
    let SidecarInbound::HubInstallSubject(subject) = decode_inbound(&plain).unwrap().message else { panic!() };
    assert!(matches!(subject.subject, InstallSubjectRef::Created(_)));
}

#[test]
fn write_scope_and_cloud_call_round_trip_through_typed_bodies() {
    let mut mux = mux();
    let mut ledger = ledger();
    let scope = decode_inbound(&inbound(
        1,
        21,
        "codepuppy.write-scope.request",
        json!({ "type": "codepuppy.write-scope.request", "id": 21, "access": "write",
            "targets": [{ "absolute": "/w/out.txt", "directory": "/w" }] }),
    ))
    .unwrap();
    let ticket = ledger.admit(&scope).unwrap();
    let reply = HostReply::WriteScope(WriteScopeReply {
        result: WriteScopeResult::Resolved {
            revision: 3,
            targets: vec![WriteScopeTarget {
                absolute: "/w/out.txt".into(),
                outcome: WriteScopeOutcome::NeedsApproval,
                real_directory: "/w".into(),
                kind: WriteApprovalKind::NewPath,
            }],
        },
    });
    let sent = body(&send_reply(&mut mux, &mut ledger, ticket, &reply).unwrap());
    assert_eq!(sent["result"]["targets"][0]["outcome"], "needs-approval");
    assert_eq!(sent["result"]["targets"][0]["realDirectory"], "/w");

    let call = decode_inbound(&inbound(
        1,
        22,
        "codepuppy.cloud.call",
        json!({ "type": "codepuppy.cloud.call", "id": 22, "tool": "cloud_web_search", "input": { "query": "rust" },
            "call": { "directory": "/w", "sessionID": "ses_1", "agent": "build", "callID": "c1", "messageID": "m1" } }),
    ))
    .unwrap();
    let SidecarInbound::CloudCall(request) = &call.message else { panic!() };
    assert_eq!(request.tool, CloudCallTool::CloudWebSearch);
    assert_eq!(request.input.to_json_text(), r#"{"query":"rust"}"#);
    let ticket = ledger.admit(&call).unwrap();
    let failure =
        CloudToolFailure::new("account_allowance_exhausted", "no allowance", CloudFailureNext::CloudAccountStatus);
    let sent = body(
        &send_reply(&mut mux, &mut ledger, ticket, &HostReply::CloudCall(CloudCallReply::failed(failure, Some(402))))
            .unwrap(),
    );
    assert_eq!((sent["ok"].as_bool(), sent["status"].as_u64()), (Some(false), Some(402)));
    assert_eq!(sent["failure"]["code"], "account_allowance_exhausted");
    assert_eq!(sent["failure"]["next"], "cloud_account_status");
}

#[test]
fn family_one_sidecar_messages_decode_and_fatal_errors_are_scrubbed() {
    let ready = decode_inbound(&inbound(
        1,
        1,
        "ready",
        json!({ "listenUrl": "http://127.0.0.1:4096", "engineVersion": "2.2.6" }),
    ))
    .unwrap();
    assert!(
        matches!(ready.message, SidecarInbound::Ready(SidecarReady { ref engine_version, .. }) if engine_version == "2.2.6")
    );
    assert_eq!(ready.message.method(), None);
    let heartbeat =
        decode_inbound(&inbound(1, 2, "engine.heartbeat", json!({ "monotonicMs": 10, "activeTurns": 2 }))).unwrap();
    assert_eq!(heartbeat.message, SidecarInbound::Heartbeat(EngineHeartbeat { monotonic_ms: 10, active_turns: 2 }));
    let fatal = decode_inbound(&inbound(
        1,
        3,
        "fatal-startup-error",
        json!({ "code": "engine-import", "message": "failed: api_key=sk-abcdefghij" }),
    ))
    .unwrap();
    assert_eq!(
        fatal.message,
        SidecarInbound::FatalStartup(FatalStartupError {
            code: "engine-import".into(),
            message: "failed: api_key=[REDACTED]".into()
        })
    );
    let probe =
        decode_inbound(&inbound(1, 4, "write-probe", json!({ "directory": "/w", "targetPath": "/w/x" }))).unwrap();
    let mut mux = mux();
    let mut ledger = ledger();
    let ticket = ledger.admit(&probe).unwrap();
    let reply = HostReply::WriteProbe(WorkspaceWriteProbeReply { outcome: WriteProbeOutcome::Writable, detail: None });
    let sent = body(&send_reply(&mut mux, &mut ledger, ticket, &reply).unwrap());
    assert_eq!((sent["kind"].as_str(), sent["outcome"].as_str()), (Some("write-probe-result"), Some("writable")));
    assert!(
        decode_inbound(&inbound(1, 5, "write-probe", json!({ "directory": "relative", "targetPath": "x" }))).is_err()
    );
    assert_eq!(ledger.admit(&ready).unwrap_err(), LedgerError::NotARequest);
}

#[test]
fn notices_carry_fence_egress_and_shutdown_bodies() {
    let mut mux = mux();
    let fence = HostNotice::FenceRevision(FenceRevision {
        revision: 9,
        writable_roots: vec![CanonicalDirectory::new("/w").unwrap()],
    });
    let sent = body(&fence.encode(&mut mux).unwrap());
    assert_eq!((sent["kind"].as_str(), sent["writableRoots"][0].as_str()), (Some("fence-revision"), Some("/w")));
    let egress = EgressProxyEnv::new("http://127.0.0.1:7777", vec!["localhost".into()]).unwrap();
    let sent = body(&HostNotice::EgressProxy(egress).encode(&mut mux).unwrap());
    assert_eq!(sent["proxyUrl"], "http://127.0.0.1:7777");
    assert!(EgressProxyEnv::new("socks5://x", Vec::new()).is_err());
    let sent = body(&HostNotice::Shutdown(ShutdownCommand { grace_ms: 5000 }).encode(&mut mux).unwrap());
    assert_eq!((sent["kind"].as_str(), sent["graceMs"].as_u64()), (Some("shutdown"), Some(5000)));
}

#[test]
fn an_unattended_ack_counts_only_for_the_exact_current_list() {
    let mut mux = mux();
    let mut ledger = UnattendedLedger::default();
    assert_eq!(
        ledger.accept_ack(&UnattendedAck { seq: 1, nonce: "n1".into() }).unwrap_err(),
        UnattendedAckError::NothingPublished
    );
    let session = UnattendedSession { session_id: "ses_1".into(), agent: None, prompt_id: "p1".into() };
    let (live, frame) = ledger.publish(&mut mux, "n1".into(), vec![session.clone()]).unwrap();
    let sent = body(&frame);
    assert_eq!(sent["type"], "codepuppy.unattended.live");
    assert_eq!(sent["sessions"][0], json!({ "sessionID": "ses_1", "promptID": "p1" }));
    let (second, _) = ledger.publish(&mut mux, "n2".into(), vec![session]).unwrap();
    assert_eq!((live.seq, second.seq), (1, 2));
    assert_eq!(
        ledger.accept_ack(&UnattendedAck { seq: 1, nonce: "n1".into() }).unwrap_err(),
        UnattendedAckError::Stale { acked: 1, current: 2 }
    );
    assert_eq!(
        ledger.accept_ack(&UnattendedAck { seq: 2, nonce: "n1".into() }).unwrap_err(),
        UnattendedAckError::NonceMismatch
    );
    let ack = decode_inbound(&inbound(
        1,
        50,
        "codepuppy.unattended.ack",
        json!({ "type": "codepuppy.unattended.ack", "seq": 2, "nonce": "n2" }),
    ))
    .unwrap();
    let SidecarInbound::UnattendedAck(ack) = ack.message else { panic!() };
    assert_eq!(ledger.accept_ack(&ack), Ok(()));
    assert_eq!(ledger.accept_ack(&ack).unwrap_err(), UnattendedAckError::Duplicate);
}

fn record(size_bytes: u64) -> PinnedFileIntegrityRecord {
    PinnedFileIntegrityRecord {
        logical_key: PinnedFileKey::new("office-mcp@1.2.0").unwrap(),
        sha256: Sha256Digest::parse_hex(HEX).unwrap(),
        size_bytes,
    }
}

#[test]
fn pinned_files_are_checked_by_size_then_digest() {
    let pinned = record(10);
    let digest = Sha256Digest::parse_hex(HEX).unwrap();
    assert_eq!(pinned.verify(&digest, 10), Ok(()));
    assert_eq!(pinned.verify(&digest, 11), Err(IntegrityMismatch::Size { expected: 10, observed: 11 }));
    assert_eq!(pinned.verify(&Sha256Digest::from_bytes([0; 32]), 10), Err(IntegrityMismatch::Digest));
    assert_eq!(
        serde_json::to_value(&pinned).unwrap(),
        json!({ "logicalKey": "office-mcp@1.2.0", "sha256": HEX, "sizeBytes": 10 })
    );
    assert!(PinnedFileKey::new("../escape").is_err());

    let request = decode_inbound(&inbound(
        1,
        60,
        "codepuppy.pinned-file.ensure",
        json!({ "type": "codepuppy.pinned-file.ensure", "id": 60, "fileId": "office-mcp@1.2.0" }),
    ))
    .unwrap();
    let mut mux = mux();
    let mut ledger = ledger();
    let ticket = ledger.admit(&request).unwrap();
    let sent = body(
        &send_reply(
            &mut mux,
            &mut ledger,
            ticket,
            &HostReply::PinnedFile(PinnedFileResult::Delivered { record: pinned }),
        )
        .unwrap(),
    );
    assert_eq!(sent["record"]["sizeBytes"], 10);
}

#[test]
fn connector_commands_need_a_verified_runtime_or_an_open_gate() {
    let digest = Sha256Digest::parse_hex(HEX).unwrap();
    assert!(matches!(
        ConnectorCommand::bundled(record(10), &digest, 9, Vec::new()).unwrap_err(),
        ConnectorCommandError::Integrity(IntegrityMismatch::Size { .. })
    ));
    assert_eq!(
        ConnectorCommand::package_manager(PackageRunner::NpmExec, "@x/mcp", &PackageManagerGate::Frozen).unwrap_err(),
        ConnectorCommandError::GateFrozen
    );
    let gate = PackageManagerGate::Admitted { execution_id: "exec-1".into() };
    let command = ConnectorCommand::package_manager(PackageRunner::UvTool, "markitdown-mcp", &gate).unwrap();
    assert_eq!(
        serde_json::to_value(&command).unwrap(),
        json!({ "kind": "package-manager", "runner": "uv-tool", "packageKey": "markitdown-mcp", "executionId": "exec-1" })
    );
    assert!(ConnectorEnvironmentDiagnostics::new(vec!["GITHUB_TOKEN=ghp_x".into()], Vec::new()).is_err());

    let mut mux = mux();
    let context = ConnectorLaunchContext {
        server: "office".into(),
        command: ConnectorCommand::bundled(record(10), &digest, 10, vec!["--stdio".into()]).unwrap(),
        environment: ConnectorEnvironmentDiagnostics::new(vec!["HOME".into()], vec!["GITHUB_TOKEN".into()]).unwrap(),
        stream: Some(ConnectorStreamBinding { channel_id: 5, transport: ConnectorStreamTransport::Stdio }),
    };
    assert_eq!(context.encode(&mut mux).unwrap_err(), WireError::StreamNotOpen(5));
    mux.open_stream(5).unwrap();
    let sent = body(&context.encode(&mut mux).unwrap());
    assert_eq!(sent["kind"], "codepuppy.connector.launch-context");
    assert_eq!(sent["stream"], json!({ "channelId": 5, "transport": "stdio" }));
    assert_eq!(sent["environment"], json!({ "provided": ["HOME"], "missing": ["GITHUB_TOKEN"] }));
}

#[test]
fn hub_view_and_status_replies_use_the_typescript_shapes() {
    let mut mux = mux();
    let mut ledger = ledger();
    let view = decode_inbound(&inbound(
        1,
        70,
        "codepuppy.hub.view.request",
        json!({ "type": "codepuppy.hub.view.request", "id": 70, "directory": "/w", "sessionID": "ses_9" }),
    ))
    .unwrap();
    let SidecarInbound::HubView(request) = &view.message else { panic!() };
    assert_eq!(request.session_id.as_deref(), Some("ses_9"));
    let ticket = ledger.admit(&view).unwrap();
    let row = HubViewRow {
        id: "catalog:pdf".into(),
        scope: None,
        name: "pdf".into(),
        kind: "skill".into(),
        display_name: "PDF".into(),
        description: "d".into(),
        installed: false,
        enabled: false,
        state: HubStateWord::NotInstalled,
        state_reason: None,
        authorization: "none".into(),
        price_note: None,
        agent_note: None,
    };
    let reply = HostReply::HubView(HubViewReply::View {
        view: HubView { directory: "/w".into(), rows: vec![row], warnings: Vec::new() },
    });
    let sent = body(&send_reply(&mut mux, &mut ledger, ticket, &reply).unwrap());
    let row = &sent["view"]["rows"][0];
    assert_eq!(
        (row["scope"].clone(), row["state"].as_str(), row["displayName"].as_str()),
        (Value::Null, Some("not-installed"), Some("PDF"))
    );

    let status =
        decode_inbound(&inbound(1, 71, "codepuppy.hub.status.request", json!({ "id": 71, "directory": "/w" })))
            .unwrap();
    let ticket = ledger.admit(&status).unwrap();
    let sent = body(
        &send_reply(
            &mut mux,
            &mut ledger,
            ticket,
            &HostReply::HubStatus(HubStatusReply::Failed { error: "unavailable".into() }),
        )
        .unwrap(),
    );
    assert_eq!(
        (sent["type"].as_str(), sent["error"].as_str()),
        (Some("codepuppy.hub.status.reply"), Some("unavailable"))
    );
}
