//! The fence, the credentials and the calls that leave the fence, against the parsers of the sidecar.

use codepuppy_contracts::entities::{ApprovalRequestId, MessageId, SessionId};
use codepuppy_permissions::egress_cua::EgressDestination;
use codepuppy_permissions::egress_documents::EgressSessionRef;
use codepuppy_permissions::egress_notice::EgressWord;
use codepuppy_permissions::network_activity::{RunningWork, WorkKind, WorkReport};
use codepuppy_permissions::unfence::UnfenceRefusal;

use super::*;

/// Admits `message`, answers it and gives what the sidecar is handed.
fn answered(kind: &str, id: u64, message: Value, reply: &HostReply) -> Value {
    let (mut mux, mut ledger) = (mux(), ledger());
    let ticket = ledger.admit(&decode_inbound(&inbound(1, id, kind, message)).unwrap()).unwrap();
    let sent = send_reply(&mut mux, &mut ledger, ticket, reply).unwrap();
    assert_eq!(body(&sent)["requestId"], id);
    ts_body(&sent)
}

fn taken(kind: &str, message: Value) -> Result<SidecarInbound, WireError> {
    decode_inbound(&inbound(1, 7, kind, message)).map(|decoded| decoded.message)
}

fn revision(revision: u64, profile: &str) -> HostNotice {
    let granted = vec![CanonicalDirectory::new("/w/opened").unwrap()];
    HostNotice::FenceRevision(FenceRevision { revision, profile: profile.into(), granted })
}

#[test]
fn a_new_fence_arrives_whole_and_is_confirmed_or_refused_by_its_revision() {
    let mut mux = mux();
    let sent = ts_body(&revision(9, "(version 1)(deny default)").encode(&mut mux).unwrap());
    let expected = json!({
        "type": "fence-revision", "revision": 9, "profile": "(version 1)(deny default)", "granted": ["/w/opened"],
    });
    assert_eq!(sent, expected);
    assert_eq!(parsed_by(&[("parseFenceRevision", sent)]), [expected]);
    // The sidecar would drop these without a word, or run without any fence.
    for (number, profile) in [(0, "(version 1)"), (1 << 53, "(version 1)"), (1, " ")] {
        assert!(matches!(revision(number, profile).encode(&mut mux), Err(WireError::InvalidField(_))), "{number}");
    }

    let ack = json!({ "type": "fence-revision-ack", "revision": 9 });
    let accepted = FenceRevisionAnswer { revision: 9, failure: None };
    assert_eq!(taken("fence-revision-ack", ack.clone()), Ok(SidecarInbound::FenceRevised(accepted)));
    let failed = json!({ "type": "fence-revision-failed", "revision": 9, "detail": "no password=abcdefgh here" });
    let Ok(SidecarInbound::FenceRevised(FenceRevisionAnswer { revision: 9, failure: Some(detail) })) =
        taken("fence-revision-failed", failed)
    else {
        panic!("a refusal names its revision and its reason")
    };
    assert!(!detail.contains("abcdefgh"), "{detail}");
    assert_eq!(
        taken("fence-revision-failed", ack),
        Err(WireError::TypeMismatch { envelope: "fence-revision-failed".into(), body: "fence-revision-ack".into() })
    );
    assert!(taken("fence-revision-ack", json!({ "type": "fence-revision-ack" })).is_err());
}

fn unfence(id: &str, tool: &str) -> Value {
    json!({
        "type": "codepuppy.execution.unfence", "id": id,
        "session": { "generation": 1, "sessionID": "ses_1", "directory": "/work/repo" },
        "messageID": "msg_1", "callID": "call_1", "tool": tool,
    })
}

#[test]
fn the_answer_to_an_unfence_question_repeats_the_string_it_was_asked_under() {
    const ID: &str = "6f1c1c1e-0000-4000-8000-000000000001";
    const KIND: &str = "codepuppy.execution.unfence";
    let answers = [
        (Ok(()), json!({ "granted": true })),
        (Err(UnfenceRefusal::Automation), json!({ "granted": false, "reason": "automation" })),
        (Err(UnfenceRefusal::Undeclared), json!({ "granted": false, "reason": "undeclared" })),
        (Err(UnfenceRefusal::UnknownSession), json!({ "granted": false, "reason": "unknown-session" })),
        (Err(UnfenceRefusal::OtherTool), json!({ "granted": false })),
    ];
    let sent: Vec<_> = answers
        .iter()
        .map(|(answer, _)| answered(KIND, 12, unfence(ID, "shell"), &HostReply::Unfence(UnfenceReply(*answer))))
        .collect();
    for (sent, (_, expected)) in sent.iter().zip(&answers) {
        let mut whole = json!({ "type": "codepuppy.execution.unfence.reply", "id": ID });
        whole.as_object_mut().unwrap().extend(expected.as_object().unwrap().clone());
        assert_eq!(*sent, whole);
    }
    assert_eq!(parsed_by(&sent.iter().map(|sent| ("parseUnfenceReply", sent.clone())).collect::<Vec<_>>()), sent);

    // A tool that never leaves the fence is asked about like any other, so that it is refused in words.
    let Ok(SidecarInbound::Unfence(request)) = taken(KIND, unfence("u", "codepuppy_browser")) else { panic!() };
    assert_eq!((request.tool.as_str(), request.session.session_id.as_str()), ("codepuppy_browser", "ses_1"));

    // Two open questions of one name could not be told apart, and an integer is no name.
    let mut ledger = ledger();
    let asked = |id: u64, name: &str| decode_inbound(&inbound(1, id, KIND, unfence(name, "read"))).unwrap();
    ledger.admit(&asked(1, "same")).unwrap();
    assert!(ledger.admit(&asked(2, "same")).is_err());
    ledger.admit(&asked(3, "other")).unwrap();
    let mut numbered = unfence("u", "read");
    numbered["id"] = json!(7);
    assert!(taken(KIND, numbered).is_err());
}

#[test]
fn a_question_for_credentials_is_answered_with_a_table_or_with_none() {
    let entry = CredentialRefEntry::new("/u/key", Redacted::new("current".into()), CredentialUse::Inline).unwrap();
    let current = CredentialsReply::Current(CredentialsTable::new(vec![entry]).unwrap());
    let request = json!({ "type": "credentials.request", "id": 4 });
    let sent = [current, CredentialsReply::Unavailable].map(|reply| {
        assert!(!format!("{reply:?}").contains("current\""), "{reply:?}");
        answered("credentials.request", 4, request.clone(), &HostReply::Credentials(reply))
    });
    let table = json!({ "/u/key": { "value": "current", "use": { "kind": "inline" } } });
    assert_eq!(
        sent,
        [
            json!({ "type": "credentials", "id": 4, "credentials": table }),
            json!({ "type": "credentials", "id": 4, "error": "credential table unavailable" }),
        ]
    );
    // The sidecar takes these members and no other.
    assert_eq!(parsed_by(&sent.clone().map(|sent| ("parseCredentialsMessage", sent))), sent);

    let unavailable = json!({ "type": "credentials.unavailable", "id": 7 });
    assert_eq!(taken("credentials.unavailable", unavailable), Ok(SidecarInbound::CredentialsUnavailable));
    let published = json!({ "type": "credentials.published", "revision": 3 });
    let receipt = SidecarInbound::CredentialsPublished(CredentialsPublished { revision: 3 });
    assert_eq!(taken("credentials.published", published), Ok(receipt.clone()));
    assert!(receipt.method().is_none(), "a receipt asks for nothing");
}

#[test]
fn the_extension_reads_the_generation_and_the_reload_it_is_sent() {
    let mut mux = mux();
    let attached = body(&HostNotice::NetworkAttached.encode(&mut mux).unwrap());
    let mut reload = |asked: EngineReload| body(&HostNotice::Reload(asked).encode(&mut mux).unwrap());
    // Whole: their `generation` is not the one of the envelope.
    assert_eq!(attached["message"], json!({ "type": "codepuppy.network.attached", "generation": 1 }));
    let credentials = EngineReload::Credentials { revision: 5 };
    let packages = EngineReload::Packages { change: 5 };
    let [credentials, packages] = [credentials, packages].map(|asked| {
        let sent = reload(asked);
        assert_eq!(sent["generation"], json!(1));
        // The extension names the request by its number, which no other kind of request has.
        let report = json!({
            "type": "codepuppy.reload.report", "generation": sent["message"]["generation"], "scope": "global",
            "outcome": "reloaded", "directories": ["/work/repo"],
        });
        assert_eq!(parsed_by(&[("parseCodePuppySidecarInbound", report.clone())]), std::slice::from_ref(&report));
        let heard = SidecarInbound::Reloaded(ReloadReport { request: asked, outcome: ReloadOutcome::Reloaded });
        assert_eq!(taken("codepuppy.reload.report", json!({ "message": report })), Ok(heard.clone()));
        assert!(heard.method().is_none(), "a report asks for nothing");
        sent["message"].clone()
    });
    assert_eq!((&credentials["origin"], &packages["origin"]), (&json!("credential-recovery"), &json!("ledger-commit")));
    let open = PackageLanguageOpen::new("/work/repo", "file:///work/repo/a.rs").unwrap();
    let open = ts_body(&HostNotice::PackageLanguageOpen(open).encode(&mut mux).unwrap());
    let sent = [attached["message"].clone(), credentials, packages, open];
    let [attached, credentials, packages, open] = sent.clone();
    let read = parsed_by(&[
        ("parseNetworkOutbound", attached),
        ("parseReloadRequest", credentials),
        ("parseReloadRequest", packages),
        ("parsePackageLanguageOpen", open),
    ]);
    assert_eq!(read, sent);
    assert!(PackageLanguageOpen::new("/work/repo", "/work/repo/a.rs").is_err());

    let nobody = HostNotice::NetworkAttached.encode(&mut PipeMultiplexer::new(MultiplexerLimits::DEFAULT).unwrap());
    assert!(nobody.is_err(), "there is no engine to tell");
}

/// A call and a shell of one session, as the extension names them and as the host has them.
fn at_work() -> ([Value; 2], [RunningWork; 2]) {
    let session = json!({ "generation": 1, "sessionID": "ses_1", "directory": "/w" });
    let mut call = session.clone();
    call.as_object_mut().unwrap().extend([("messageID".into(), json!("msg_1")), ("callID".into(), json!("call_1"))]);
    let tool = json!({ "kind": "tool", "invocationID": "i", "ref": call, "tool": "shell" });
    let shell = json!({ "kind": "shell", "session": session, "shellID": "s" });
    let of = EgressSessionRef {
        generation: 1,
        session: SessionId::new("ses_1").unwrap(),
        directory: CanonicalDirectory::new("/w").unwrap(),
    };
    let called = WorkKind::Tool {
        invocation: "i".to_owned(),
        message: MessageId::new("msg_1").unwrap(),
        call: "call_1".to_owned(),
        tool: "shell".to_owned(),
    };
    let runs = [called, WorkKind::Shell("s".to_owned())].map(|kind| RunningWork::new(kind, of.clone()));
    ([tool, shell], runs)
}

/// The words the assistant is told by the side, which the extension takes in this form alone.
#[test]
fn the_extension_reads_what_became_of_a_connection_and_whom_it_concerns() {
    let (activities, to) = at_work();
    let words = [
        (EgressWord::Waiting, "waiting", None),
        (EgressWord::UserDenied, "denied", Some("user-denied")),
        (EgressWord::NonPublic, "denied", Some("non-public")),
        (EgressWord::ThisComputer, "denied", Some("this-computer")),
        (EgressWord::TimedOut, "timed-out", None),
        (EgressWord::Allowed, "allowed", None),
    ];
    let mut mux = mux();
    let sent = words.map(|(word, ..)| {
        let request = ApprovalRequestId::new("net_1").unwrap();
        let destination = EgressDestination::new("a.test", 443).unwrap();
        let notice = EgressNotice { request, destination, word, to: to.to_vec() };
        ts_body(&HostNotice::Egress(notice).encode(&mut mux).unwrap())
    });
    for (sent, (_, state, detail)) in sent.iter().zip(words) {
        let mut wanted = json!({
            "type": "codepuppy.network.notice", "requestID": "net_1", "destination": { "host": "a.test", "port": 443 },
            "state": state, "attribution": "unknown", "activities": activities,
            "sessions": [{ "generation": 1, "sessionID": "ses_1", "directory": "/w" }],
        });
        if let Some(detail) = detail {
            wanted["detail"] = json!(detail);
        }
        assert_eq!(*sent, wanted);
    }
    assert_eq!(parsed_by(&sent.clone().map(|sent| ("parseNetworkOutbound", sent))), sent);
}

#[test]
fn a_report_of_what_may_connect_names_its_sessions_and_is_confirmed_by_its_number() {
    let ([tool, shell], [called, runs]) = at_work();

    let one = json!({ "type": "codepuppy.network.activity", "id": 7, "seq": 3, "op": "enter", "activity": tool });
    let report = NetworkActivityReport { seq: 3, work: WorkReport::Began(called.clone()) };
    assert_eq!(taken("codepuppy.network.activity", one.clone()), Ok(SidecarInbound::NetworkActivity(report)));
    let over = json!({ "type": "codepuppy.network.activity", "id": 7, "seq": 3, "op": "leave", "activity": shell });
    let report = NetworkActivityReport { seq: 3, work: WorkReport::Ended(runs.clone()) };
    assert_eq!(taken("codepuppy.network.activity", over), Ok(SidecarInbound::NetworkActivity(report)));
    let all = json!({
        "type": "codepuppy.network.snapshot", "id": 7, "generation": 1, "seq": 4, "activities": [tool, shell],
    });
    let report = NetworkActivityReport { seq: 4, work: WorkReport::All(vec![called, runs]) };
    assert_eq!(
        taken("codepuppy.network.snapshot", json!({ "message": all })),
        Ok(SidecarInbound::NetworkActivity(report))
    );
    let mut astray = all.clone();
    astray["id"] = json!(8);
    assert!(matches!(
        taken("codepuppy.network.snapshot", json!({ "message": astray })),
        Err(WireError::IdMismatch { .. })
    ));

    let reply = HostReply::NetworkActivity(NetworkActivityReply { seq: 3, ok: true });
    let sent = answered("codepuppy.network.activity", 7, one, &reply);
    assert_eq!(sent, json!({ "type": "codepuppy.network.activity.reply", "id": 7, "seq": 3, "ok": true }));
    assert_eq!(parsed_by(&[("parseNetworkOutbound", sent.clone())]), [sent]);
}

#[test]
fn a_write_of_the_tool_settings_is_taken_whole_or_refused_in_words() {
    const KIND: &str = "codepuppy.tool-policy.write.request";
    let partition = json!({ "account": "global", "workspace": "prj_1" });
    let record = json!({ "selector": { "level": "tool", "canonical": "mcp:x:y" }, "state": "disabled" });
    let write = |op: &str, records: Value| {
        let mut message = json!({ "type": KIND, "id": 7, "op": op, "partition": partition });
        if !records.is_null() {
            message["records"] = records;
        }
        message
    };
    let asked = |message| match taken(KIND, message).unwrap() {
        SidecarInbound::ToolPolicyWrite(request) => request,
        other => panic!("{other:?}"),
    };
    let saved = asked(write("save", json!([record])));
    assert!(matches!(&saved, ToolPolicyWriteRequest::Save { records, .. } if records.len() == 1), "{saved:?}");
    assert!(matches!(asked(write("reset", Value::Null)), ToolPolicyWriteRequest::Reset { .. }));
    for broken in [
        write("save", json!([{ "selector": {}, "state": "disabled" }])),
        write("save", Value::Null),
        write("drop", Value::Null),
    ] {
        assert_eq!(asked(broken), ToolPolicyWriteRequest::Malformed);
    }

    let replies = [
        ToolPolicyWriteReply::written(None),
        ToolPolicyWriteReply::written(Some("/u/x.json.quarantined-1".into())),
        ToolPolicyWriteReply::failed("the settings could not be written"),
    ];
    let sent = replies.map(|reply| answered(KIND, 7, write("reset", Value::Null), &HostReply::ToolPolicyWrite(reply)));
    assert_eq!(sent[1]["backup"], "/u/x.json.quarantined-1");
    assert_eq!(parsed_by(&sent.clone().map(|sent| ("parseToolPolicyWriteReply", sent))), sent);
}
