//! Installations, skills, package managers and videos, against the parsers of the sidecar.

use codepuppy_platform::package_managers::{Called, Destination, Landed, Work};
use codepuppy_platform::{PackageLease, PlannedKind};

use super::*;

pub(super) fn taken(kind: &str, message: Value) -> Result<SidecarInbound, WireError> {
    decode_inbound(&inbound(1, 7, kind, message)).map(|decoded| decoded.message)
}

/// Admits `message` as request 7, answers it and gives what the sidecar is handed.
pub(super) fn answered(kind: &str, message: Value, reply: &HostReply) -> Value {
    let (mut mux, mut ledger) = (mux(), ledger());
    let ticket = ledger.admit(&decode_inbound(&inbound(1, 7, kind, message)).unwrap()).unwrap();
    ts_body(&send_reply(&mut mux, &mut ledger, ticket, reply).unwrap())
}

#[test]
fn an_installation_keeps_its_own_name_beside_the_envelopes_id() {
    const KIND: &str = "codepuppy.hub.install.request";
    let install = |request_id: &str, more: Value| {
        let mut message = json!({
            "type": KIND, "id": 7, "requestId": request_id, "directory": "/work/repo", "sessionID": "ses_1",
            "agent": "build", "ref": { "kind": "id", "id": "catalog:x" }, "scope": "this-project",
        });
        message.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        json!({ "message": message })
    };
    let whole = install("install_0001", json!({ "shown": "sha256:x", "connector": { "loopbackPorts": [8080] } }));
    let Ok(SidecarInbound::HubInstall(request)) = taken(KIND, whole.clone()) else { panic!() };
    assert_eq!((request.request_id.as_str(), request.shown.as_deref()), ("install_0001", Some("sha256:x")));
    assert_eq!(request.subject, HubInstallRef::Id { id: "catalog:x".into() });
    let refused = [
        install("short", json!({})),
        install("install_0001", json!({ "shown": "" })),
        install("install_0001", json!({ "connector": { "loopbackPorts": [] } })),
        // What the host does not know it cannot have shown.
        install("install_0001", json!({ "connector": { "anythingElse": true } })),
    ];
    for message in refused {
        assert!(taken(KIND, message.clone()).is_err(), "{message}");
    }

    let sent = [HubInstallReply::ACCEPTED, HubInstallReply::refused(HubInstallRefusal::Unavailable)]
        .map(|reply| answered(KIND, whole.clone(), &HostReply::HubInstall(reply)));
    assert_eq!(sent[0], json!({ "type": "codepuppy.hub.install.reply", "id": 7, "accepted": true }));
    assert_eq!(parsed_by(&sent.clone().map(|sent| ("parseHubInstallReply", sent))), sent);
}

#[test]
fn the_engine_reports_and_reads_a_consent_to_a_skill_but_never_gives_one() {
    const KIND: &str = "codepuppy.skill-consent.request";
    let skill = json!({ "scope": { "kind": "global" }, "serverKey": "docs", "uri": "skill://a" });
    let entry = |resources: Value| json!({ "uri": "skill://a", "frontmatter": { "name": "a", "description": "" }, "resources": resources });
    let request = |command: Value| json!({ "type": KIND, "id": 7, "command": command });
    let command = |command: Value| match taken(KIND, request(command)).unwrap() {
        SidecarInbound::SkillConsent(request) => request.command,
        other => panic!("{other:?}"),
    };
    let file = json!({ "uri": "skill://a/SKILL.md", "digest": format!("sha256:{HEX}"), "size": 3 });
    let observe = |observation: Value| json!({ "action": "observe", "ref": skill, "serverName": "Docs", "observation": observation });
    assert!(command(observe(json!({ "entry": entry(json!([file])) }))).is_some());
    // The bytes come in hexadecimal: the bridge writes them so.
    let dynamic = command(observe(json!({ "entry": entry(json!("dynamic")), "skillMdBytes": "00ff41" })));
    let Some(SkillConsentCommand::Observe { observation, .. }) = dynamic else { panic!() };
    assert_eq!(observation.skill_md_bytes, Some(WireBytes(vec![0, 255, 65])));
    assert!(command(json!({ "action": "read", "ref": skill, "serverName": "Docs" })).is_some());
    let none = [
        observe(json!({ "entry": entry(json!("dynamic")) })),
        observe(json!({ "entry": entry(json!("dynamic")), "skillMdBytes": "0" })),
        json!({ "action": "decide", "ref": skill, "serverName": "Docs", "decision": "approve" }),
        json!({ "action": "preview", "ref": skill, "serverName": "Docs" }),
        json!({ "action": "read", "ref": skill, "serverName": "" }),
        Value::Null,
    ];
    for given in none {
        assert_eq!(command(given.clone()), None, "{given}");
    }

    let sent = [
        SkillConsentReply::known(SkillConsentAction::Read, JsonDocument(json!({ "state": "undecided" })), 2),
        SkillConsentReply::failed(SkillConsentFailure::StoreUnavailable),
    ]
    .map(|reply| answered(KIND, request(Value::Null), &HostReply::SkillConsent(reply)));
    let read = in_typescript(
        "import { createSkillConsentRequester } from './host/main/skill-consent-message'\n\
         console.log(JSON.stringify(await Promise.all(input.map((reply) => {\n\
           const requester = createSkillConsentRequester(({ id }) => queueMicrotask(() => requester.receive({ ...reply, id })))\n\
           return requester.host.command({ action: 'read' })\n\
         }))))",
        &json!(sent),
    );
    assert_eq!(
        read,
        [
            json!({ "ok": true, "action": "read", "consent": { "state": "undecided" }, "revision": 2 }),
            json!({ "ok": false, "reason": "store-unavailable" }),
        ]
    );
}

#[test]
fn a_package_manager_request_is_read_whole_and_may_be_answered_with_a_lease() {
    const KIND: &str = "codepuppy.package-manager.request";
    let request = |request: Value| json!({ "type": KIND, "id": 7, "request": request });
    let input = json!({
        "shellID": "s", "sessionID": "ses_1", "messageID": "msg_1", "callID": "c", "command": "npm i", "cwd": "/w",
        "shell": "/bin/zsh", "fenced": true, "approvedCommands": [["npm", "i"]], "plan": [{
            "nodeID": "node-0", "kind": "homebrew", "program": "brew", "argv": ["list"], "cwd": "/w",
            "assignments": [{ "name": "A", "value": "secret" }], "unset": ["B"],
        }],
    });
    let authorize = request(json!({ "op": "authorize", "input": input }));
    let Ok(SidecarInbound::PackageManager(PackageManagerControl::Authorize { input: asked })) =
        taken(KIND, authorize.clone())
    else {
        panic!()
    };
    assert_eq!((asked.command.as_str(), asked.approved_commands.len()), ("npm i", 1));
    let [planned] = &asked.plan[..] else { panic!("{asked:?}") };
    assert_eq!((planned.program.as_str(), planned.kind, planned.unset.len()), ("brew", PlannedKind::Homebrew, 1));
    assert!(!format!("{asked:?}").contains("secret"));
    // Where a command nobody sees a card for installs is asked before it runs.
    let question = |more: Value| {
        let mut input = json!({ "sessionID": "ses_1", "messageID": "msg_1", "callID": "c", "commands": ["npm i -g a"], "cwd": "/w" });
        input.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        request(json!({ "op": "folders", "input": input }))
    };
    let earlier = json!([{ "messageID": "msg_0", "callID": "b" }]);
    let switched_on = question(json!({ "switchedOn": true, "allowedForGood": true, "again": earlier }));
    let Ok(SidecarInbound::PackageManager(PackageManagerControl::Folders { input: asked })) =
        taken(KIND, switched_on.clone())
    else {
        panic!()
    };
    assert_eq!((asked.commands.as_slice(), asked.switched_on), (&["npm i -g a".to_owned()][..], true));
    let [before] = &asked.again[..] else { panic!("{asked:?}") };
    assert_eq!((asked.allowed_for_good, &*before.message_id, &*before.call_id), (true, "msg_0", "b"));
    assert!(taken(KIND, question(json!({}))).is_ok());
    for more in [json!({ "callID": "" }), json!({ "cwd": "w" }), json!({ "why": "unknown" })] {
        assert!(taken(KIND, question(more.clone())).is_err(), "{more}");
    }
    let need = PackageManagerReply::need(vec!["/own".into()]);
    let need = answered(KIND, switched_on, &HostReply::PackageManager(need));
    assert_eq!(need["result"], json!({ "ok": true, "folders": ["/own"] }));
    assert_eq!(parsed_by(&[("parsePackageManagerControlReply", need.clone())]), [need]);
    let steps = [
        json!({ "op": "bind", "executionID": "e", "pid": 12 }),
        json!({ "op": "finish", "executionID": "e" }),
        json!({ "op": "cancel", "executionID": "e", "reason": "engine-disconnected" }),
    ];
    for step in steps {
        assert!(taken(KIND, request(step.clone())).is_ok(), "{step}");
    }
    let but = |change: fn(&mut Value)| {
        let mut input = input.clone();
        change(&mut input);
        json!({ "op": "authorize", "input": input })
    };
    let refused = [
        but(|input| input["fenced"] = json!(false)),
        but(|input| input["plan"][0]["cwd"] = json!("w")),
        but(|input| input["plan"][0]["program"] = json!("")),
        but(|input| input["plan"][0]["kind"] = json!("shell")),
        but(|input| input["plan"][0]["why"] = json!("unknown")),
        json!({ "op": "bind", "executionID": "e", "pid": 0 }),
        json!({ "op": "finish", "executionID": "" }),
        json!({ "op": "cancel", "executionID": "e", "reason": "bored" }),
        json!({ "op": "run", "executionID": "e" }),
    ];
    for step in refused {
        assert!(taken(KIND, request(step.clone())).is_err(), "{step}");
    }

    let lease = PackageLease {
        execution_id: "e".into(),
        nodes: vec!["n".into()],
        awaited: true,
        helper_service: "com.example.helper".into(),
        helper: "/app/helper".into(),
        proofs: Redacted::new("secret".into()),
    };
    let leased = PackageManagerReply::leased(lease, Some("(version 1)".into())).unwrap();
    assert!(!format!("{leased:?}").contains("736563726574"), "{leased:?}");
    let landed = |programs: Vec<(String, Called)>| Landed {
        destination: Destination {
            work: Work::Installs,
            manager: "npm".into(),
            words: Vec::new(),
            packages: vec!["a".into()],
            folders: vec!["/n".into()],
            programs: vec!["/n/bin".into()],
            writes: Vec::new(),
            also: Vec::new(),
            is_theirs: true,
            leaves: false,
            loads: Some(Vec::new()),
        },
        folder: "/n/bin".into(),
        is_kept: programs.is_empty(),
        programs,
    };
    let programs = vec![
        ("a".into(), Called::ByItsName),
        ("b".into(), Called::ByItsPath),
        ("c".into(), Called::AnotherOne("/usr/bin/c".into())),
    ];
    let finished = PackageManagerReply::finished(vec![landed(programs), landed(Vec::new())]);
    let replies = [leased, PackageManagerReply::NOTED, PackageManagerReply::UNAVAILABLE, finished];
    let sent = replies.map(|reply| answered(KIND, authorize.clone(), &HostReply::PackageManager(reply)));
    assert_eq!(sent[0]["result"]["lease"]["shellPrivateInput"], json!({ "fd": 3, "data": "736563726574" }));
    assert_eq!(sent[0]["result"]["lease"]["fence"], "(version 1)");
    let outcome = json!({
        "manager": "npm", "folder": "/n/bin", "isTheirs": true, "found": ["a"], "hidden": ["b"],
        "shadowed": [{ "name": "c", "by": "/usr/bin/c" }],
    });
    let kept = json!({
        "manager": "npm", "folder": "/n/bin", "isTheirs": true, "found": [], "hidden": [], "shadowed": [], "fenced": true,
    });
    assert_eq!(sent[3]["result"], json!({ "ok": true, "installs": [outcome, kept] }));
    // The bridge hands the extension the bytes themselves, which its parser insists on.
    let read = in_typescript(
        "import { parsePackageManagerControlReply } from './host/main/codepuppy-sidecar-messages'\n\
         const input3 = input[0].result.lease.shellPrivateInput\n\
         const refused = parsePackageManagerControlReply(input[0]) === undefined\n\
         input3.data = new Uint8Array(Buffer.from(input3.data, 'hex'))\n\
         console.log(JSON.stringify([refused, ...input.map((reply) => parsePackageManagerControlReply(reply)?.result.ok)]))",
        &json!(sent),
    );
    assert_eq!(read, [json!(true), json!(true), json!(true), json!(false), json!(true)]);
}

#[test]
fn a_question_about_a_video_keeps_the_name_of_its_request() {
    const KIND: &str = "codepuppy.video.understand";
    let call = json!({
        "directory": "/w", "sessionID": "ses_1", "agent": "build", "callID": "c", "messageID": "msg_1",
    });
    let request = json!({
        "sourceId": "src", "input": { "question": "what?", "model": "m" },
        "clip": { "relativePath": "clip.mp4", "sha256": HEX, "bytes": 10, "mime": "video/mp4" },
        "sensitivity": { "originalName": "holiday.mov" },
    });
    let asked = |more: Value| {
        let mut message = json!({ "type": KIND, "id": 7, "call": call });
        message.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        json!({ "message": message })
    };
    let prepare = asked(json!({ "action": "prepare", "requestId": "vid_1", "request": request }));
    let Ok(SidecarInbound::VideoUnderstand(prepared)) = taken(KIND, prepare) else { panic!() };
    assert!(matches!(&prepared.action, VideoAction::Prepare { request_id, .. } if request_id == "vid_1"));
    let start = asked(json!({ "action": "start", "request": request }));
    assert!(taken(KIND, start).is_ok_and(|asked| asked.takes_minutes()), "the whole video is sent for it");
    let query = asked(json!({ "action": "query", "requestId": "vid_1" }));
    assert!(taken(KIND, query.clone()).is_ok_and(|asked| !asked.takes_minutes()));
    assert!(taken(KIND, asked(json!({ "action": "cancel", "requestId": "" }))).is_err());
    assert!(taken(KIND, asked(json!({ "action": "start" }))).is_err());

    let sent = [
        VideoUnderstandReply::known("vid_1", JsonDocument(json!({ "phase": "running" }))),
        VideoUnderstandReply::failed("unavailable"),
    ]
    .map(|reply| answered(KIND, query.clone(), &HostReply::VideoUnderstand(reply)));
    let kind = "codepuppy.video.understand.reply";
    assert_eq!(
        sent,
        [
            json!({ "message": { "type": kind, "id": 7, "ok": true, "requestId": "vid_1", "state": { "phase": "running" } } }),
            json!({ "message": { "type": kind, "id": 7, "ok": false, "error": "unavailable" } }),
        ]
    );
}
