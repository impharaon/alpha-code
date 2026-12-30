use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use codepuppy_automation::{AutomationEnginePort, EngineRefusal, Question, StageRequest, StagedProbe, TurnOutcome};
use codepuppy_contracts::entities::{
    AccountEpoch, AutomationId, AutomationRunId, EngineGeneration, EnginePurpose, PartId, PreviewResourceRef,
    ServerConnectionKey, ServerEndpoint, ServerOwner, StagedPromptRef, TurnId, WorkspaceId, WslPathMapping,
};
use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout};
use codepuppy_contracts::models::ReasoningVariantId;
use codepuppy_contracts::permissions::{ASK_AGENT, PermissionTier, UNSANDBOXED_AGENT};
use codepuppy_contracts::primitives::{Sha256Digest, UtcTimestamp};
use codepuppy_models::RegisteredFor;
use codepuppy_session::timeline::{AttachmentPart, StoredFile};
use codepuppy_session::{HeldBack, MediaKind, PrefetchKey, QueuedPrompt};
use codepuppy_storage::{WriteHardening, resolve_data_layout};

use super::*;
use crate::client::ClientTimeouts;
use crate::connection::{ConnectionIdentity, ConnectionSpec, EngineConnections};
use crate::test_support::{LoopbackServer, Reply, Request, error};

// Statuses and bodies below are the ones the in-tree engine (2.2.5) answered when probed.

const QUICK: ClientTimeouts = ClientTimeouts {
    connect: Duration::from_millis(500),
    write: Duration::from_millis(500),
    answer: Duration::from_millis(250),
    stream_idle: Duration::from_secs(5),
};

fn spec(url: &str, owner: ServerOwner) -> ConnectionSpec {
    let identity = ConnectionIdentity {
        key: ServerConnectionKey {
            endpoint: ServerEndpoint::new(url).unwrap(),
            owner,
            generation: EngineGeneration::new(4),
        },
        account_epoch: AccountEpoch::new(2),
        purpose: EnginePurpose::Interactive,
    };
    ConnectionSpec { timeouts: QUICK, ..ConnectionSpec::new(identity, None) }
}

/// A connection and the authority that keeps it open.
struct Connected {
    connections: EngineConnections,
    handle: EngineConnectionHandle,
}

impl std::ops::Deref for Connected {
    type Target = EngineConnectionHandle;
    fn deref(&self) -> &EngineConnectionHandle {
        &self.handle
    }
}

fn connect(spec: ConnectionSpec) -> Connected {
    let connections = EngineConnections::new();
    let handle = connections.open(spec).unwrap();
    Connected { connections, handle }
}

fn external(server: &LoopbackServer) -> Connected {
    connect(spec(&server.url(), ServerOwner::External))
}

fn ok(data: Value) -> Reply {
    Reply::Json(200, json!({ "data": data }))
}

fn no_content() -> Reply {
    Reply::Json(204, Value::Null)
}

/// The engine's answer to an admitted prompt: the queued item.
fn admitted(request: &Request) -> Reply {
    let body = request.json();
    ok(json!({ "id": body["id"], "sessionID": "ses_1", "type": "user", "time": { "created": 1 },
        "payload": { "text": body["text"], "metadata": body["metadata"] }, "delivery": body["delivery"] }))
}

fn submission() -> PromptSubmissionSnapshot {
    PromptSubmissionSnapshot {
        message_id: MessageId::new("msg_1").unwrap(),
        session_id: Some(SessionId::new("ses_1").unwrap()),
        directory: CanonicalDirectory::new("/work/repo").unwrap(),
        delivery: PromptDelivery::Queue,
        text: String::from("fix it"),
        parts: Vec::new(),
        agent: None,
        tier: None,
        model: None,
        variant: None,
    }
}

fn definite(error: DefiniteSendError) -> PromptAdmission {
    PromptAdmission::Rejected { failure: SendFailure::definite(error) }
}

/// A server that has session `ses_1` and answers prompts with `prompt`.
fn prompting(prompt: impl Fn(&Request) -> Reply + Send + Sync + 'static) -> LoopbackServer {
    LoopbackServer::start(move |request| match request.line().as_str() {
        "GET /api/session/ses_1" => ok(json!({ "id": "ses_1" })),
        "POST /api/session/ses_1/prompt" => prompt(request),
        _ => error(404, "MessageNotFoundError"),
    })
}

fn count(server: &LoopbackServer, line: &str) -> usize {
    server.lines().iter().filter(|known| known.as_str() == line).count()
}

// ── whom a session works for ────────────────────────────────────────────────────────────────

/// Whoever is asked for a decision about a subagent goes by the chat it works for, so a chain that the
/// engine does not name whole and in one folder is none.
#[test]
fn a_session_is_followed_up_to_the_chat_it_works_for() {
    let server = LoopbackServer::start(|request| {
        let stored = |id: &str, parent: Value, directory: &str| {
            ok(json!({ "id": id, "parentID": parent, "location": { "directory": directory } }))
        };
        match request.target.trim_start_matches("/api/session/") {
            "ses_chat" => ok(json!({ "id": "ses_chat", "location": { "directory": "/work/repo" } })),
            "ses_child" => stored("ses_child", json!("ses_chat"), "/work/repo"),
            "ses_grandchild" => stored("ses_grandchild", json!("ses_child"), "/work/repo/"),
            "ses_elsewhere" => stored("ses_elsewhere", Value::Null, "/work/other"),
            "ses_stray" => stored("ses_stray", json!("ses_elsewhere"), "/work/repo"),
            "ses_orphan" => stored("ses_orphan", json!("ses_gone"), "/work/repo"),
            "ses_circle" => stored("ses_circle", json!("ses_round"), "/work/repo"),
            "ses_round" => stored("ses_round", json!("ses_circle"), "/work/repo"),
            "ses_nameless" => ok(json!({ "location": { "directory": "/work/repo" } })),
            "ses_placeless" => ok(json!({ "id": "ses_placeless" })),
            "ses_mute" => Reply::Hang,
            _ => error(404, "SessionNotFoundError"),
        }
    });
    let engine = external(&server);
    let directory = CanonicalDirectory::new("/work/repo").unwrap();
    let lineage = |id: &str| engine.session_lineage(&SessionId::new(id).unwrap(), &directory);
    let line = |sessions: &[&str]| Ok(Some(sessions.iter().map(|id| SessionId::new(*id).unwrap()).collect()));
    assert_eq!(lineage("ses_chat"), line(&["ses_chat"]));
    assert_eq!(lineage("ses_grandchild"), line(&["ses_grandchild", "ses_child", "ses_chat"]));
    let none =
        ["ses_unknown", "ses_elsewhere", "ses_stray", "ses_orphan", "ses_circle", "ses_nameless", "ses_placeless"];
    for id in none {
        assert_eq!(lineage(id), Ok(None), "{id}");
    }
    let unread = |id: &str| matches!(lineage(id), Err(EngineReadError::Unavailable(_)));
    assert!(unread("ses_mute"), "nobody knows whom it works for");
    drop(server);
    assert!(unread("ses_chat"), "an engine that is gone says nothing");
}

// ── sending ─────────────────────────────────────────────────────────────────────────────────

#[test]
fn a_new_session_is_created_and_configured_before_its_one_prompt() {
    let server = LoopbackServer::start(|request| match request.line().as_str() {
        "GET /api/session/ses_1" => error(404, "SessionNotFoundError"),
        "POST /api/session" => ok(json!({ "id": "ses_1", "location": { "directory": "/work/repo" } })),
        "POST /api/session/ses_1/prompt" => admitted(request),
        _ => no_content(),
    });
    let submission = PromptSubmissionSnapshot {
        parts: vec![
            PromptPartSnapshotV1::File {
                mime: String::from("image/png"),
                url: String::from("data:image/png;base64,AA=="),
                filename: Some(String::from("a.png")),
            },
            PromptPartSnapshotV1::Text { text: String::from("transcript") },
        ],
        agent: Some(String::from("plan")),
        model: Some(EngineModelRef {
            provider_id: ProviderId::new("codepuppy").unwrap(),
            model_id: ModelId::new("claude-opus-5-5").unwrap(),
        }),
        variant: Some(ReasoningVariantId::new("high").unwrap()),
        delivery: PromptDelivery::Steer,
        ..submission()
    };
    assert_eq!(external(&server).submit(&submission), PromptAdmission::Admitted);
    let requests = server.requests();
    let lines: Vec<_> = requests.iter().map(Request::line).collect();
    assert_eq!(
        lines,
        [
            "GET /api/session/ses_1",
            "POST /api/session",
            "POST /api/session/ses_1/model",
            "POST /api/session/ses_1/agent",
            "POST /api/session/ses_1/prompt",
        ]
    );
    assert_eq!(requests[1].json(), json!({ "id": "ses_1", "location": { "directory": "/work/repo" } }));
    let model = json!({ "providerID": "codepuppy", "id": "claude-opus-5-5", "variant": "high" });
    assert_eq!(requests[2].json(), json!({ "model": model }));
    assert_eq!(requests[3].json(), json!({ "agent": "plan" }));
    assert_eq!(
        requests[4].json(),
        json!({ "id": "msg_1", "text": "fix it\ntranscript", "delivery": "steer",
            "files": [{ "uri": "data:image/png;base64,AA==", "name": "a.png" }] })
    );
}

/// The engine stores with a message that nobody wrote it, and the model gets its text.
#[test]
fn what_only_has_the_last_turn_go_on_says_so_beside_its_text() {
    let server = prompting(admitted);
    let parts = vec![PromptPartSnapshotV1::GoesOn];
    let submission = PromptSubmissionSnapshot { text: String::from("继续"), parts, ..submission() };
    assert_eq!(external(&server).submit(&submission), PromptAdmission::Admitted);
    let sent = server.requests().last().unwrap().json();
    assert_eq!((&sent["text"], &sent["metadata"]), (&json!("继续"), &json!({ "codepuppyContinue": true })));
}

/// A document or a clip the user attached goes as the record of it. One the message mentions is the engine's to
/// read, and one that is not there any more sends nothing.
#[test]
fn an_attached_document_goes_as_the_record_of_its_copy() {
    let server = prompting(admitted);
    let engine = external(&server);
    let folder = std::env::temp_dir().canonicalize().unwrap().join(format!("cp-prompt-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let report = folder.join("report.pdf");
    std::fs::write(&report, b"%PDF").unwrap();
    let file = |mime: &str, path: &std::path::Path| PromptPartSnapshotV1::File {
        mime: mime.to_owned(),
        url: format!("file://{}", path.display()),
        filename: Some(String::from("report.pdf")),
    };
    let sent = |part| PromptSubmissionSnapshot {
        directory: CanonicalDirectory::new(folder.to_str().unwrap()).unwrap(),
        parts: vec![part],
        ..submission()
    };
    let admission = engine.submit(&sent(file("", &report)));
    let mentioned = engine.submit(&sent(file("text/plain", &report)));
    let gone = engine.submit(&sent(file("", &folder.join("gone.pdf"))));
    std::fs::remove_dir_all(&folder).ok();
    assert_eq!([admission, mentioned], [PromptAdmission::Admitted, PromptAdmission::Admitted]);
    assert_eq!(gone, definite(DefiniteSendError::InvalidRequest));
    let requests = server.requests();
    let prompts = requests.iter().filter(|request| request.line().ends_with("/prompt"));
    let files: Vec<Value> = prompts.map(|request| request.json()["files"].clone()).collect();
    assert_eq!(files.len(), 2, "{files:?}");
    assert_eq!(files[0][0]["name"], "codepuppy-attachment.json");
    assert_eq!(files[1], json!([{ "uri": format!("file://{}", report.display()), "name": "report.pdf" }]));
}

#[test]
fn a_selection_already_in_force_is_not_repeated_and_a_failed_one_sends_no_prompt() {
    let selected = PromptSubmissionSnapshot {
        agent: Some(String::from("build")),
        model: Some(EngineModelRef {
            provider_id: ProviderId::new("p").unwrap(),
            model_id: ModelId::new("m").unwrap(),
        }),
        ..submission()
    };
    let server = LoopbackServer::start(|request| match request.line().as_str() {
        "GET /api/session/ses_1" => {
            ok(json!({ "id": "ses_1", "agent": "build", "model": { "id": "m", "providerID": "p" } }))
        }
        _ => admitted(request),
    });
    assert_eq!(external(&server).submit(&selected), PromptAdmission::Admitted);
    assert_eq!(server.lines(), ["GET /api/session/ses_1", "POST /api/session/ses_1/prompt"]);

    for (reply, expected) in [
        (400, DefiniteSendError::SelectionFailed),
        (500, DefiniteSendError::SelectionFailed),
        (404, DefiniteSendError::SessionNotFound),
    ] {
        let server = LoopbackServer::start(move |request| match request.line().as_str() {
            "GET /api/session/ses_1" => ok(json!({ "id": "ses_1" })),
            _ => error(reply, "SessionNotFoundError"),
        });
        assert_eq!(external(&server).submit(&selected), definite(expected), "{reply}");
        assert_eq!(count(&server, "POST /api/session/ses_1/prompt"), 0);
    }
}

/// An engine whose `ses_1` works as `agent` and answers a new model and a prompt with these statuses. What it
/// works as in the end is left in the first of what comes back.
fn working_as(agent: Value, model: u16, prompt: u16) -> (Arc<Mutex<Value>>, LoopbackServer) {
    let works_as = Arc::new(Mutex::new(agent));
    let held = Arc::clone(&works_as);
    let server = LoopbackServer::start(move |request| match (request.line().as_str(), model, prompt) {
        ("GET /api/session/ses_1", ..) => ok(json!({ "id": "ses_1", "agent": *held.lock().unwrap() })),
        ("POST /api/session/ses_1/agent", ..) => {
            *held.lock().unwrap() = request.json()["agent"].clone();
            no_content()
        }
        ("POST /api/session/ses_1/model", 204, _) => no_content(),
        ("POST /api/session/ses_1/prompt", _, 200) => admitted(request),
        (_, model, 200) => error(model, "InvalidRequestError"),
        (_, _, prompt) => error(prompt, "ConflictError"),
    });
    (works_as, server)
}

/// What the user sees as the tier of a chat is what their message runs in, whatever the session was left with. A
/// session that has the engine's own agent, or whose tier nobody knows, is not touched.
#[test]
fn a_message_runs_in_the_tier_its_chat_shows() {
    let of = |tier| PromptSubmissionSnapshot { tier, ..submission() };
    let others = json!(UNSANDBOXED_AGENT);
    for (tier, had, works_as) in [
        (Some(PermissionTier::Auto), others.clone(), json!("build")),
        (Some(PermissionTier::Auto), json!("build"), json!("build")),
        (Some(PermissionTier::Auto), Value::Null, Value::Null),
        (Some(PermissionTier::Ask), others.clone(), json!(ASK_AGENT)),
        (None, others.clone(), others),
    ] {
        let (agent, server) = working_as(had.clone(), 204, 200);
        assert_eq!(external(&server).submit(&of(tier)), PromptAdmission::Admitted);
        assert_eq!(*agent.lock().unwrap(), works_as, "{tier:?} {had}");
        let switches = usize::from(had != works_as);
        assert_eq!(count(&server, "POST /api/session/ses_1/agent"), switches, "{tier:?} {had}");
    }
}

/// A message that does not go out changes nothing of what the session may do: neither where its model is refused
/// nor where it is refused itself.
#[test]
fn a_message_that_did_not_go_out_leaves_the_tier_of_the_session() {
    let model = EngineModelRef { provider_id: ProviderId::new("p").unwrap(), model_id: ModelId::new("m").unwrap() };
    let agent = Some(UNSANDBOXED_AGENT.to_owned());
    let message = PromptSubmissionSnapshot { agent, model: Some(model), ..submission() };
    for (model, prompt, refused) in
        [(400, 200, DefiniteSendError::SelectionFailed), (204, 409, DefiniteSendError::Conflict)]
    {
        for before in [json!(ASK_AGENT), Value::Null] {
            let (agent, server) = working_as(before.clone(), model, prompt);
            assert_eq!(external(&server).submit(&message), definite(refused));
            let after = agent.lock().unwrap().clone();
            assert!(after == before || (before.is_null() && after == "build"), "{before}: {after}");
        }
    }
}

#[test]
fn a_session_that_was_deleted_is_not_created_again() {
    let gone = std::sync::atomic::AtomicBool::new(false);
    let server = LoopbackServer::start(move |request| match request.line().as_str() {
        "GET /api/session/ses_1" if gone.swap(true, std::sync::atomic::Ordering::SeqCst) => {
            error(404, "SessionNotFoundError")
        }
        "GET /api/session/ses_1" => ok(json!({ "id": "ses_1" })),
        _ => admitted(request),
    });
    let engine = external(&server);
    assert_eq!(engine.submit(&submission()), PromptAdmission::Admitted);
    assert_eq!(engine.submit(&submission()), definite(DefiniteSendError::SessionNotFound));
    assert_eq!(count(&server, "POST /api/session"), 0);
    assert_eq!(count(&server, "POST /api/session/ses_1/prompt"), 1);
}

#[test]
fn a_refusal_the_engine_stated_is_definite() {
    for (status, tag, expected) in [
        (400, "InvalidRequestError", DefiniteSendError::InvalidRequest),
        (404, "SessionNotFoundError", DefiniteSendError::SessionNotFound),
        (404, "RouteNotFound", DefiniteSendError::InvalidRequest),
        (409, "ConflictError", DefiniteSendError::Conflict),
        (413, "PayloadTooLarge", DefiniteSendError::InvalidRequest),
    ] {
        let server = prompting(move |_| error(status, tag));
        assert_eq!(external(&server).submit(&submission()), definite(expected), "{status} {tag}");
        assert_eq!(count(&server, "POST /api/session/ses_1/prompt"), 1);
    }
    // For an id it already has the engine returns what it has, not what was sent.
    let server = prompting(|_| ok(json!({ "id": "msg_1", "payload": { "text": "something else" } })));
    assert_eq!(external(&server).submit(&submission()), definite(DefiniteSendError::Conflict));
}

#[test]
fn an_unanswered_prompt_is_ambiguous_and_only_ever_looked_up() {
    type Prompt = fn(&Request) -> Reply;
    let unanswered: [(Prompt, AmbiguousCause); 6] = [
        (|_| Reply::Drop, AmbiguousCause::Transport),
        (|_| Reply::Hang, AmbiguousCause::Timeout),
        (|_| error(500, "UnknownError"), AmbiguousCause::ServerError),
        (|_| Reply::Json(302, Value::Null), AmbiguousCause::ServerError),
        (|_| ok(json!({ "id": "msg_other", "payload": { "text": "fix it" } })), AmbiguousCause::ServerError),
        (|_| Reply::Json(200, json!("proxy page")), AmbiguousCause::ServerError),
    ];
    for (prompt, cause) in unanswered {
        let server = prompting(prompt);
        let engine = external(&server);
        let failure = SendFailure::Ambiguous { correlation_id: String::from("msg_1"), cause };
        assert_eq!(engine.submit(&submission()), PromptAdmission::Rejected { failure });
        let sent = server.lines().len();
        engine.probe_admitted(&SessionId::new("ses_1").unwrap(), &MessageId::new("msg_1").unwrap());
        assert_eq!(count(&server, "POST /api/session/ses_1/prompt"), 1, "never sent again");
        assert!(server.lines()[sent..].iter().all(|line| line.starts_with("GET ")), "{:?}", server.lines());
    }
}

/// That the engine has no such chat is told apart from a chat without the message: what an earlier run was to begin with
/// that message never began then.
#[test]
fn probe_queued_distinguishes_inbox_item_from_delivered_message_and_absent() {
    use codepuppy_session::QueuedProbe;

    let server = LoopbackServer::start(|request| match request.line().as_str() {
        "GET /api/session/ses_1/message/msg_delivered" => {
            ok(json!({ "id": "msg_delivered", "sessionID": "ses_1", "role": "user" }))
        }
        "GET /api/session/ses_1/message/msg_queued" | "GET /api/session/ses_1/message/msg_absent" => {
            error(404, "MessageNotFoundError")
        }
        "GET /api/session/ses_1/inbox" => ok(json!([
            { "id": "msg_queued", "sessionID": "ses_1", "payload": { "text": "waiting" } }
        ])),
        "GET /api/session/ses_none/message/msg_absent" => error(404, "SessionNotFoundError"),
        _ => error(404, "NotFound"),
    });
    let engine = external(&server);
    let ses = SessionId::new("ses_1").unwrap();
    let (none, absent) = (SessionId::new("ses_none").unwrap(), MessageId::new("msg_absent").unwrap());
    assert_eq!(engine.probe_queued(&none, &absent), QueuedProbe::NoChat);
    assert_eq!(engine.probe_admitted(&none, &absent), ReconcileOutcome::Absent);
    assert_eq!(engine.probe_queued(&ses, &MessageId::new("msg_delivered").unwrap()), QueuedProbe::Delivered);
    assert_eq!(engine.probe_queued(&ses, &MessageId::new("msg_queued").unwrap()), QueuedProbe::StillQueued);
    assert_eq!(engine.probe_queued(&ses, &MessageId::new("msg_absent").unwrap()), QueuedProbe::Absent);
}

/// What waits is named with what it says and its files, whoever sent it and by whatever name, and nothing the engine put
/// there for itself. A chat it does not know has nothing waiting, and an engine that does not say so does not say that.
#[test]
fn an_engine_says_what_of_the_user_waits_in_a_queue() {
    let server = LoopbackServer::start(|request| match request.line().as_str() {
        "GET /api/session/ses_1/inbox" => ok(json!([
            { "id": "msg_1", "type": "user", "delivery": "queue", "payload": { "text": "waiting" } },
            { "id": "msg_2", "type": "synthetic", "delivery": "steer", "payload": { "text": "a notice" } },
            { "id": "msg_3", "type": "compaction", "delivery": "queue", "payload": {} },
            { "id": "msg_4", "type": "user", "delivery": "queue", "payload": { "text": "", "files": [
                { "data": "IyBhCg==", "mime": "text/plain", "name": "a.md",
                    "source": { "type": "uri", "uri": "file:///a.md" } },
                { "data": "iVBORw==", "mime": "image/png", "name": "shot.png", "source": { "type": "inline" } },
            ] } },
        ])),
        "GET /api/session/ses_2/inbox" => error(404, "SessionNotFoundError"),
        _ => error(500, "UnknownError"),
    });
    let (engine, item) = (external(&server), |id: &str| InboxItemId::new(id).unwrap());
    let said = |id: &str, text: &str, files| {
        WaitsThere::Said(QueuedPrompt { id: item(id), text: text.to_owned(), files, delivery: PromptDelivery::Queue })
    };
    // A file is where it was, and one that no path has is in its address.
    let file = |mime: &str, url: &str, name: &str| AttachmentPart {
        mime: mime.to_owned(),
        url: url.to_owned(),
        filename: Some(name.to_owned()),
        size: Some(4),
        reader: None,
    };
    let picture = file("image/png", "data:image/png;base64,iVBORw==", "shot.png");
    let files = vec![file("text/plain", "file:///a.md", "a.md"), picture];
    let waits =
        vec![said("msg_1", "waiting", Vec::new()), WaitsThere::Summary(item("msg_3")), said("msg_4", "", files)];
    let in_queue = |chat: &str| engine.in_queue(&SessionId::new(chat).unwrap());
    assert_eq!([in_queue("ses_1"), in_queue("ses_2"), in_queue("ses_3")], [Some(waits), Some(Vec::new()), None]);
}

#[test]
fn nothing_is_sent_once_the_connection_is_closed_or_when_no_engine_listens() {
    let server = prompting(admitted);
    let engine = external(&server);
    engine.connections.disconnect(&engine.handle, Duration::ZERO);
    assert_eq!(engine.submit(&submission()), definite(DefiniteSendError::Conflict));
    let staged = staged();
    assert!(matches!(engine.steer(&staged), Err(MutationFailure::Definite { .. })));
    assert_eq!(engine.control(&interrupt()), Err(ControlFailure::EngineOffline));
    assert!(server.lines().is_empty());

    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let away = connect(spec(&format!("http://127.0.0.1:{port}"), ServerOwner::External));
    assert_eq!(away.submit(&submission()), definite(DefiniteSendError::Conflict));
    assert_eq!(away.control(&interrupt()), Err(ControlFailure::EngineOffline));
    let session = SessionId::new("ses_1").unwrap();
    assert_eq!(away.probe_admitted(&session, &staged.message_id), ReconcileOutcome::StillUnknown);
}

#[test]
fn a_wsl_engine_receives_its_own_paths_or_nothing() {
    let server = LoopbackServer::start(|request| match request.line().as_str() {
        "GET /api/session/ses_1" => error(404, "SessionNotFoundError"),
        "POST /api/session" => ok(json!({ "id": "ses_1" })),
        _ => admitted(request),
    });
    let mut spec = spec(&server.url(), ServerOwner::Wsl { distro: String::from("Ubuntu") });
    let mapping = |distro: &str, linux: &str, host: &str| WslPathMapping {
        distro: distro.to_owned(),
        linux_path: linux.to_owned(),
        host_path: CanonicalDirectory::new(host).unwrap(),
    };
    spec.path_mappings = vec![mapping("Ubuntu", "/mnt/c", r"C:\"), mapping("Debian", "/mnt/d", r"D:\")];
    let engine = connect(spec);
    let within = |directory: &str, file: &str| PromptSubmissionSnapshot {
        directory: CanonicalDirectory::new(directory).unwrap(),
        parts: vec![PromptPartSnapshotV1::File { mime: String::new(), url: file.to_owned(), filename: None }],
        ..submission()
    };
    let refused = definite(DefiniteSendError::InvalidRequest);
    assert_eq!(engine.submit(&within(r"C:\repo", "file:///E:/x.png")), refused, "an unmapped file");
    assert!(server.lines().is_empty());
    assert_eq!(engine.submit(&within(r"D:\repo", "file:///C:/x.png")), refused, "another distribution");
    assert_eq!(engine.submit(&within(r"E:\repo", "file:///C:/x.png")), refused, "an unmapped directory");
    assert!(server.lines().is_empty(), "refused before the session is even looked at");
    assert_eq!(engine.submit(&within(r"C:\repo", "file:///C:/x.png")), PromptAdmission::Admitted);
    let requests = server.requests();
    assert_eq!(requests[1].json()["location"]["directory"], "/mnt/c/repo");
    assert_eq!(requests[2].json()["files"], json!([{ "uri": "file:///mnt/c/x.png" }]));
}

#[test]
fn a_prompt_only_reaches_a_session_of_its_own_directory() {
    let wsl = || ServerOwner::Wsl { distro: String::from("Ubuntu") };
    // Whose engine, the directory of the prompt, what the engine reports, and whether they agree.
    let cases = [
        (ServerOwner::External, "/work/repo", json!({ "directory": "/work/other" }), false),
        (ServerOwner::External, "/work/repo", json!({ "directory": "/work" }), false),
        (ServerOwner::External, "/work/repo", json!({ "directory": "/work/repo/nested" }), false),
        (ServerOwner::External, "/work/repo", json!({ "directory": "/work/repo" }), true),
        (ServerOwner::External, "/work/repo", json!({ "directory": "/work/repo/" }), true),
        (ServerOwner::External, r"C:\work\repo", json!({ "directory": "c:/work/repo" }), true),
        (ServerOwner::External, r"C:\work\repo", json!({ "directory": r"D:\work\repo" }), false),
        (ServerOwner::External, r"\\host\share\repo", json!({ "directory": r"\\HOST\Share\repo" }), true),
        // Sessions of an earlier version may carry no directory.
        (ServerOwner::External, "/work/repo", json!({ "directory": "" }), true),
        (ServerOwner::External, "/work/repo", Value::Null, true),
        // The engine of a distribution names its own directories, not the desktop's.
        (wsl(), r"C:\repo", json!({ "directory": "/mnt/c/repo" }), true),
        (wsl(), r"C:\repo", json!({ "directory": "/mnt/c/other" }), false),
    ];
    for (owner, directory, location, agree) in cases {
        let named = format!("{directory} in {location}");
        let server = LoopbackServer::start(move |request| match request.line().as_str() {
            "GET /api/session/ses_1" => ok(json!({ "id": "ses_1", "location": location })),
            "POST /api/session/ses_1/prompt" => admitted(request),
            _ => no_content(),
        });
        let mut spec = spec(&server.url(), owner);
        spec.path_mappings = vec![WslPathMapping {
            distro: String::from("Ubuntu"),
            linux_path: String::from("/mnt/c"),
            host_path: CanonicalDirectory::new(r"C:\").unwrap(),
        }];
        let prompt = PromptSubmissionSnapshot {
            directory: CanonicalDirectory::new(directory).unwrap(),
            agent: Some(String::from("plan")),
            ..submission()
        };
        let expected = if agree { PromptAdmission::Admitted } else { definite(DefiniteSendError::InvalidRequest) };
        assert_eq!(connect(spec).submit(&prompt), expected, "{named}");
        let mut requests = vec!["GET /api/session/ses_1"];
        if agree {
            requests.extend(["POST /api/session/ses_1/agent", "POST /api/session/ses_1/prompt"]);
        }
        assert_eq!(server.lines(), requests, "{named}");
    }
}

#[test]
fn a_session_that_gave_no_answer_leaves_the_prompt_unsent_and_unconfirmed() {
    // An earlier attempt under this id may have been admitted, which only a probe can tell.
    let silent: [(fn() -> Reply, AmbiguousCause); 2] =
        [(|| Reply::Drop, AmbiguousCause::Transport), (|| Reply::Hang, AmbiguousCause::Timeout)];
    for (reply, cause) in silent {
        let server = LoopbackServer::start(move |_| reply());
        let failure = SendFailure::Ambiguous { correlation_id: String::from("msg_1"), cause };
        assert_eq!(external(&server).submit(&submission()), PromptAdmission::Rejected { failure });
        assert_eq!(server.lines(), ["GET /api/session/ses_1"]);
    }
}

// ── reconciling ─────────────────────────────────────────────────────────────────────────────

#[test]
fn a_probe_finds_a_prompt_wherever_it_is_and_never_guesses() {
    let message = "GET /api/session/ses_1/message/msg_1";
    let inbox = "GET /api/session/ses_1/inbox";
    let probe = |answers: Vec<Reply>| {
        let answers = Mutex::new(answers.into_iter());
        let server = LoopbackServer::start(move |_| answers.lock().unwrap().next().unwrap_or(Reply::Drop));
        let found =
            external(&server).probe_admitted(&SessionId::new("ses_1").unwrap(), &MessageId::new("msg_1").unwrap());
        (found, server.lines())
    };
    let missing = || error(404, "MessageNotFoundError");
    let queued = |id: &str| ok(json!([{ "id": id, "type": "user", "payload": { "text": "" }, "delivery": "queue" }]));

    let (found, lines) = probe(vec![ok(json!({ "id": "msg_1", "type": "user" }))]);
    assert_eq!((found, lines.as_slice()), (ReconcileOutcome::Accepted, [message.to_owned()].as_slice()));
    let (found, lines) = probe(vec![missing(), queued("msg_1")]);
    assert_eq!((found, lines), (ReconcileOutcome::Accepted, vec![message.to_owned(), inbox.to_owned()]));
    let (found, lines) = probe(vec![missing(), queued("msg_2"), ok(json!({ "id": "msg_1" }))]);
    assert_eq!(found, ReconcileOutcome::Accepted, "delivered between the two reads");
    assert_eq!(lines, [message, inbox, message]);
    assert_eq!(probe(vec![missing(), ok(json!([])), missing()]).0, ReconcileOutcome::Absent);
    assert_eq!(probe(vec![error(404, "SessionNotFoundError")]).0, ReconcileOutcome::Absent);

    for (index, unanswered) in [
        vec![Reply::Drop],
        vec![missing(), Reply::Drop],
        vec![missing(), ok(json!([])), Reply::Drop],
        vec![error(401, "UnauthorizedError")],
        vec![error(404, "RouteNotFound")],
        vec![missing(), ok(json!("no list"))],
        // An answer that does not name this message of this session says nothing about it.
        vec![Reply::Json(200, json!({}))],
        vec![Reply::Json(200, json!("proxy page"))],
        vec![Reply::Raw(b"HTTP/1.1 200 OK\r\ncontent-length: 8\r\n\r\n{\"data\":".to_vec())],
        vec![ok(json!({}))],
        vec![ok(json!([{ "id": "msg_1" }]))],
        vec![ok(json!({ "id": 1 }))],
        vec![ok(json!({ "id": "msg_2" }))],
        vec![ok(json!({ "id": "msg_1", "sessionID": "ses_2" }))],
        vec![ok(json!({ "id": "msg_1", "sessionId": "ses_2" }))],
        vec![missing(), ok(json!([{ "id": "msg_1", "sessionID": "ses_2" }]))],
        vec![missing(), ok(json!([])), ok(json!({ "id": "msg_2" }))],
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(probe(unanswered).0, ReconcileOutcome::StillUnknown, "answers {index}");
    }
    for named in [json!({ "id": "msg_1", "sessionID": "ses_1" }), json!({ "id": "msg_1", "sessionId": "ses_1" })] {
        assert_eq!(probe(vec![ok(named)]).0, ReconcileOutcome::Accepted);
    }
}

// ── controls ────────────────────────────────────────────────────────────────────────────────

fn interrupt() -> EngineControl {
    EngineControl::Interrupt { session: SessionId::new("ses_1").unwrap(), turn: None }
}

/// Asks which subagents work for `ses_1`.
const HELPERS: &str = "GET /api/experimental/job?sessionID=ses_1&status=running&descendants=true&kind=subagent";

/// Asks what runs.
const ACTIVE: &str = "GET /api/session/active";

/// An engine without a subagent at work, which answers everything else with `reply`.
fn alone(reply: impl Fn(&Request) -> Reply + Send + Sync + 'static) -> LoopbackServer {
    LoopbackServer::start(move |request| match request.line().as_str() {
        HELPERS => ok(json!([])),
        ACTIVE => ok(json!({})),
        _ => reply(request),
    })
}

/// What `server` was asked to do.
fn writes(server: &LoopbackServer) -> Vec<String> {
    server.lines().into_iter().filter(|line| !line.starts_with("GET ")).collect()
}

#[test]
fn controls_reach_their_routes_and_report_what_became_of_them() {
    let session = SessionId::new("ses_1").unwrap();
    let item = InboxItemId::new("msg_1").unwrap();
    let cancel = EngineControl::CancelQueued { session: session.clone(), item };
    let rename = EngineControl::Rename { session: session.clone(), name: String::from("周报") };
    let delete = EngineControl::Delete { session };
    let server = alone(|_| no_content());
    let engine = external(&server);
    for control in [&interrupt(), &cancel, &rename, &delete] {
        assert_eq!(engine.control(control), Ok(()));
    }
    assert_eq!(
        server.lines(),
        [
            "POST /api/session/ses_1/interrupt",
            HELPERS,
            ACTIVE,
            "DELETE /api/session/ses_1/inbox/msg_1",
            "PATCH /api/session/ses_1",
            "DELETE /api/session/ses_1",
        ]
    );
    assert_eq!(server.requests()[4].json(), json!({ "title": "周报" }));

    let outcome = |control: &EngineControl, reply: fn() -> Reply| {
        let server = LoopbackServer::start(move |_| reply());
        let result = external(&server).control(control);
        assert_eq!(writes(&server).len(), 1, "sent once");
        result
    };
    let gone = || error(404, "SessionNotFoundError");
    assert_eq!(outcome(&cancel, gone), Ok(()), "nothing is queued in a session that is gone");
    assert_eq!(outcome(&delete, gone), Ok(()), "somebody else deleted it");
    assert_eq!(outcome(&rename, gone), Err(ControlFailure::Refused));
    assert_eq!(outcome(&interrupt(), gone), Err(ControlFailure::Refused));
    assert_eq!(outcome(&cancel, || Reply::Drop), Err(ControlFailure::Unconfirmed));
    assert_eq!(outcome(&interrupt(), || error(503, "Busy")), Err(ControlFailure::Unconfirmed));
}

/// `msg_1` is sent at once, in `tier`, which the user chose since the message before if it `is_chosen`.
fn send_now(tier: Option<PermissionTier>, is_chosen: bool) -> EngineControl {
    let session = SessionId::new("ses_1").unwrap();
    let key = codepuppy_session::DraftKey {
        window: codepuppy_contracts::entities::WindowId::new(1),
        workspace: WorkspaceId::new("ws_1").unwrap(),
        session: Some(session.clone()),
    };
    let (directory, item) = (CanonicalDirectory::new("/work/repo").unwrap(), InboxItemId::new("msg_1").unwrap());
    EngineControl::SendNow(SendNow { key, session, directory, item, tier, is_chosen, is_kept: false })
}

/// The tier the user sees is in force before the message goes out. When it does not go out the chat keeps the one
/// it had, and one nobody chose anew leaves it with whom the message was sent to.
#[test]
fn a_waiting_message_goes_out_in_the_tier_that_shows() {
    const AGENT: &str = "POST /api/session/ses_1/agent";
    const GO_ON: &str = "POST /api/session/ses_1/interrupt?resume=true";
    let asked_as = |tier: PermissionTier, is_chosen: bool, had: Value, goes_on: bool| {
        let server = LoopbackServer::start(move |request| match request.line().as_str() {
            "GET /api/session/ses_1" => ok(json!({ "id": "ses_1", "agent": had })),
            GO_ON if !goes_on => error(500, "UnknownError"),
            GO_ON => ok(json!({ "interrupted": true })),
            _ => no_content(),
        });
        let result = external(&server).control(&send_now(Some(tier), is_chosen));
        let asked = server.requests();
        let agents =
            asked.iter().filter(|request| request.line() == AGENT).map(|request| request.json()["agent"].take());
        let first = asked.iter().map(Request::line).find(|line| [AGENT, GO_ON].contains(&&**line));
        (result.is_ok(), agents.collect::<Vec<_>>(), first)
    };
    let asked = |tier, had, goes_on| asked_as(tier, true, had, goes_on);
    let (readonly, build) = (json!("codepuppy-readonly"), json!("build"));
    let agent = Some(AGENT.to_owned());
    let as_sent = asked_as(PermissionTier::Auto, false, json!("plan"), true);
    assert_eq!(as_sent, (true, vec![], Some(GO_ON.to_owned())), "the user picked that one for the message");
    assert_eq!(asked(PermissionTier::ReadOnly, Value::Null, true), (true, vec![readonly.clone()], agent.clone()));
    assert_eq!(asked(PermissionTier::Auto, readonly.clone(), true), (true, vec![build.clone()], agent.clone()));
    assert_eq!(asked(PermissionTier::ReadOnly, readonly.clone(), true), (true, vec![], Some(GO_ON.to_owned())));
    assert_eq!(asked(PermissionTier::ReadOnly, build.clone(), false), (false, vec![readonly, build], agent));
}

/// Engine half for I-41 tier enforcement: when an earlier unanswered prompt may have left the session in
/// `codepuppy-unsandboxed`, SendNow, Compact and Submit each switch the session agent to the user's choice
/// BEFORE starting the turn (and Compact rolls the agent back if compaction fails).
#[test]
fn send_now_compact_and_submit_switch_off_unsandboxed_before_running() {
    const AGENT: &str = "POST /api/session/ses_1/agent";
    const GO_ON: &str = "POST /api/session/ses_1/interrupt?resume=true";
    const COMPACT: &str = "POST /api/session/ses_1/compact";
    const PROMPT: &str = "POST /api/session/ses_1/prompt";

    // 1) SendNow: session is in FullUnsandboxed, user picked Ask -> switches to Ask BEFORE interrupt/steer.
    {
        let server = LoopbackServer::start(move |request| match request.line().as_str() {
            "GET /api/session/ses_1" => ok(json!({ "id": "ses_1", "agent": UNSANDBOXED_AGENT })),
            GO_ON => ok(json!({ "interrupted": true })),
            _ => no_content(),
        });
        assert_eq!(external(&server).control(&send_now(Some(PermissionTier::Ask), true)), Ok(()));
        let asked = server.requests();
        let agents: Vec<_> =
            asked.iter().filter(|req| req.line() == AGENT).map(|req| req.json()["agent"].take()).collect();
        let first = asked.iter().map(Request::line).find(|line| [AGENT, GO_ON].contains(&&**line));
        assert_eq!((agents, first), (vec![json!(ASK_AGENT)], Some(AGENT.to_owned())));
    }

    // 2) Compact: session is in FullUnsandboxed, user picked Ask -> switches to Ask BEFORE POST /compact,
    // and rolls back to FullUnsandboxed if POST /compact fails.
    for (compact_ok, expected_agents) in
        [(true, vec![json!(ASK_AGENT)]), (false, vec![json!(ASK_AGENT), json!(UNSANDBOXED_AGENT)])]
    {
        let server = LoopbackServer::start(move |request| match request.line().as_str() {
            "GET /api/session/ses_1" => ok(json!({ "id": "ses_1", "agent": UNSANDBOXED_AGENT })),
            "GET /api/session/ses_1/inbox" => ok(json!([])),
            COMPACT if compact_ok => no_content(),
            COMPACT => error(500, "UnknownError"),
            _ => no_content(),
        });
        let control = EngineControl::Compact {
            session: SessionId::new("ses_1").unwrap(),
            directory: CanonicalDirectory::new("/work/repo").unwrap(),
            tier: Some(PermissionTier::Ask),
        };
        assert_eq!(external(&server).control(&control).is_ok(), compact_ok);
        let asked = server.requests();
        let agents: Vec<_> =
            asked.iter().filter(|req| req.line() == AGENT).map(|req| req.json()["agent"].take()).collect();
        let first = asked.iter().map(Request::line).find(|line| [AGENT, COMPACT].contains(&&**line));
        assert_eq!(
            (agents, first),
            (expected_agents, Some(AGENT.to_owned())),
            "compact_ok={compact_ok}: must switch to Ask before compacting"
        );
    }

    // 3) Submit: session is in FullUnsandboxed, user picked Auto -> switches to build BEFORE POST /prompt.
    {
        let server = LoopbackServer::start(move |request| match request.line().as_str() {
            "GET /api/session/ses_1" => ok(json!({
                "id": "ses_1",
                "agent": UNSANDBOXED_AGENT,
                "location": { "directory": "/work/repo" }
            })),
            PROMPT => admitted(request),
            _ => no_content(),
        });
        let submission = PromptSubmissionSnapshot {
            message_id: MessageId::new("msg_3").unwrap(),
            session_id: Some(SessionId::new("ses_1").unwrap()),
            directory: CanonicalDirectory::new("/work/repo").unwrap(),
            delivery: PromptDelivery::Queue,
            text: String::from("next"),
            parts: Vec::new(),
            agent: Some(String::from("build")),
            tier: Some(PermissionTier::Auto),
            model: None,
            variant: None,
        };
        assert_eq!(external(&server).submit(&submission), PromptAdmission::Admitted);
        let asked = server.requests();
        let agents: Vec<_> =
            asked.iter().filter(|req| req.line() == AGENT).map(|req| req.json()["agent"].take()).collect();
        let first = asked.iter().map(Request::line).find(|line| [AGENT, PROMPT].contains(&&**line));
        assert_eq!((agents, first), (vec![json!("build")], Some(AGENT.to_owned())));
    }
}

/// The turn is ended before the message goes out: one that had taken it in would be ended with it. Whoever let it
/// steer, and once it is in the chat, it needs no more. The statuses are those of
/// `packages/server/src/handlers/session.ts`.
#[test]
fn a_waiting_message_ends_the_turn_and_goes_out() {
    const END: &str = "POST /api/session/ses_1/interrupt?resume=true";
    const CHANGE: &str = "PATCH /api/session/ses_1/inbox/msg_1";
    const LOOK: &str = "GET /api/session/ses_1/inbox";
    const READ: &str = "GET /api/session/ses_1";
    let send = send_now(None, false);
    // What the engine says to the interruption, to the change, and what waits there then.
    let asked = |ends: fn() -> Reply, changes: fn() -> Reply, waits: Option<&'static str>| {
        let server = LoopbackServer::start(move |request| match request.method.as_str() {
            "PATCH" => {
                assert_eq!(request.json(), json!({ "delivery": "steer" }));
                changes()
            }
            "GET" if request.line() == READ => ok(json!({ "id": "ses_1" })),
            "GET" => {
                let entry = |delivery| json!({ "id": "msg_1", "sessionID": "ses_1", "delivery": delivery });
                ok(waits.map(entry).into_iter().collect())
            }
            _ => ends(),
        });
        (external(&server).control(&send), server.lines())
    };
    let ended = || ok(json!({ "interrupted": true }));
    let conflict = || error(409, "ConflictError");
    let lost = || error(500, "UnknownError");
    let said = |lines: &[&str]| [READ].iter().chain(lines).map(|line| (*line).to_owned()).collect::<Vec<_>>();

    assert_eq!(asked(ended, no_content, None), (Ok(()), said(&[END, CHANGE])));
    for refused in [conflict, lost] {
        let expected = (Ok(()), said(&[END, CHANGE, LOOK]));
        assert_eq!(asked(ended, refused, Some("steer")), expected, "it steers already");
        assert_eq!(asked(ended, refused, None), expected, "it went out");
    }
    let waits = (Err(ControlFailure::Unconfirmed), said(&[END, CHANGE, LOOK]));
    assert_eq!(asked(ended, lost, Some("queue")), waits);
    assert_eq!(asked(lost, no_content, None), (Err(ControlFailure::Unconfirmed), said(&[END])), "it waits as before");
}

/// The statuses are those of `packages/server/src/handlers/session.ts`.
#[test]
fn a_chat_is_taken_back_once_its_turn_has_ended_and_forward_again() {
    let session = SessionId::new("ses_1").unwrap();
    let revert = EngineControl::Revert { session: session.clone(), message: MessageId::new("msg_1").unwrap() };
    let unrevert = EngineControl::Unrevert { session };
    let (stage, interrupt) = ("POST /api/session/ses_1/revert/stage", "POST /api/session/ses_1/interrupt");
    let staged = || ok(json!({ "messageID": "msg_1", "files": [] }));

    let server = alone(move |request| match request.line().as_str() {
        "DELETE /api/session/ses_1/revert" => no_content(),
        _ => staged(),
    });
    let engine = external(&server);
    assert_eq!((engine.control(&revert), engine.control(&unrevert)), (Ok(()), Ok(())));
    assert_eq!(
        server.lines(),
        [HELPERS, ACTIVE, stage, "DELETE /api/session/ses_1/revert"],
        "one that rests is not stopped"
    );
    assert_eq!(server.requests()[2].json(), json!({ "messageID": "msg_1" }));

    // I-46 (T15): when a turn is still ending, revert sends POST /revert/stage ONCE, interrupts once,
    // and reports ControlFailure::Busy instead of repeating the write on a timer inside the engine port.
    let busy = Mutex::new(3);
    let server = alone(move |request| {
        let mut busy = busy.lock().unwrap();
        match request.line().as_str() {
            line if line.ends_with("/interrupt") => no_content(),
            _ if *busy > 0 => {
                *busy -= 1;
                error(409, "SessionBusyError")
            }
            _ => staged(),
        }
    });
    assert_eq!(external(&server).control(&revert), Err(ControlFailure::Busy));
    assert_eq!(
        server.lines(),
        [HELPERS, ACTIVE, stage, interrupt],
        "revert writes once, interrupts once, and answers Busy without looping on a timer"
    );

    let outcome = |reply: fn() -> Reply| {
        let server = alone(move |_| reply());
        (external(&server).control(&revert), writes(&server).len())
    };
    assert_eq!(outcome(|| error(404, "MessageNotFoundError")), (Err(ControlFailure::Refused), 1));
    assert_eq!(outcome(|| Reply::Drop), (Err(ControlFailure::Unconfirmed), 1), "asked once");
}

/// An engine in which `ses_1` has the subagent `ses_a`, and that has `ses_b` and `ses_c`: they are jobs, except the
/// last one, which its own subagent woke. The turn of `ses_1` sends out `ses_late` before it ends. A stop of
/// `refused` is answered with an error.
fn with_subagents(refused: &'static str) -> LoopbackServer {
    let works_for = |helper: &str| match helper {
        "ses_1" => None,
        "ses_b" | "ses_c" => Some("ses_a"),
        _ => Some("ses_1"),
    };
    let at_work = Mutex::new((BTreeSet::from(["ses_a", "ses_b", "ses_c", "ses_other"]), Some("ses_late")));
    LoopbackServer::start(move |request| {
        let (now, next) = &mut *at_work.lock().unwrap();
        let line = request.line();
        match line.as_str() {
            HELPERS => {
                let jobs = now.iter().filter(|id| !["ses_c", "ses_other"].contains(id));
                ok(jobs.map(|id| json!({ "id": id, "kind": "subagent", "status": "running" })).collect())
            }
            ACTIVE => ok(now.iter().map(|id| ((*id).to_owned(), json!({ "type": "running" }))).collect()),
            // It works for somebody else.
            "GET /api/session/ses_other" => ok(json!({ "id": "ses_other", "parentID": "ses_2" })),
            "GET /api/session/ses_2" => ok(json!({ "id": "ses_2" })),
            line if line.ends_with("/revert/stage") => ok(json!({ "messageID": "msg_1", "files": [] })),
            line if line.starts_with("GET /api/session/") => {
                let id = line.rsplit('/').next().unwrap();
                ok(json!({ "id": id, "parentID": works_for(id) }))
            }
            line => {
                if !refused.is_empty() && line.contains(refused) {
                    return error(500, "UnknownError");
                }
                if line == stopped("ses_1") {
                    now.extend(next.take());
                }
                now.retain(|helper| line != ended(helper) && line != stopped(helper));
                no_content()
            }
        }
    })
}

/// The end of the job of the subagent `helper`.
fn ended(helper: &str) -> String {
    format!("POST /api/experimental/job/{helper}/cancel?quiet=true")
}

fn stopped(session: &str) -> String {
    format!("POST /api/session/{session}/interrupt")
}

/// A subagent goes on after the turn that sent it out, and its end wakes whoever it worked for. So whoever works for
/// a subagent ends before it, and the chat is stopped again after each of its own.
#[test]
fn a_stop_ends_the_subagents_too_and_leaves_nobody_awake() {
    let server = with_subagents("");
    assert_eq!(external(&server).control(&interrupt()), Ok(()));
    let chat = stopped("ses_1");
    let below = [ended("ses_b"), stopped("ses_c")];
    let [a, late] = ["ses_a", "ses_late"].map(|helper| [ended(helper), chat.clone()]);
    let own = std::slice::from_ref(&chat);
    let all = [own, &below, &a, &late, own].concat();
    assert_eq!(writes(&server), all);

    // One that goes on is said.
    let server = with_subagents("ses_b");
    assert_eq!(external(&server).control(&interrupt()), Err(ControlFailure::Unconfirmed));
    assert_eq!(writes(&server), [chat.clone(), ended("ses_b")]);

    // What is taken back is nothing a subagent goes on with.
    let session = SessionId::new("ses_1").unwrap();
    let revert = EngineControl::Revert { session, message: MessageId::new("msg_1").unwrap() };
    let server = with_subagents("");
    assert_eq!(external(&server).control(&revert), Ok(()));
    let all = [&below[..], &a, &late, &[chat, String::from("POST /api/session/ses_1/revert/stage")]].concat();
    assert_eq!(writes(&server), all);
    let server = with_subagents("ses_a");
    assert_eq!(external(&server).control(&revert), Err(ControlFailure::Unconfirmed));
    assert_eq!(writes(&server), [&below[..], &[ended("ses_a")]].concat(), "nothing is taken back");
}

/// Nobody works any more at what the engine before this one had sent out, though this one lists it as running. A
/// stop looks for those at work only.
#[test]
fn a_stop_leaves_alone_what_an_engine_that_is_gone_left() {
    let server = LoopbackServer::start(|request| match request.line().as_str() {
        HELPERS | "GET /api/experimental/job?status=running" => ok(json!([left_subagent()])),
        ACTIVE => ok(json!({})),
        "GET /api/session/ses_2" => ok(json!({ "id": "ses_2", "parentID": "ses_1" })),
        _ => no_content(),
    });
    let engine = external(&server);
    engine.look_for_left_work(UtcTimestamp::from_epoch_millis(1_000));
    assert_eq!(engine.control(&interrupt()), Ok(()));
    assert_eq!(writes(&server), [stopped("ses_1")]);
}

#[test]
fn a_transcript_request_is_refused_without_reaching_the_engine() {
    let server = LoopbackServer::start(|_| no_content());
    let engine = external(&server);
    let key = PrefetchKey { workspace: WorkspaceId::new("ws").unwrap(), digest: Sha256Digest::hash_bytes(b"clip") };
    let start =
        EngineControl::StartTranscript { key: key.clone(), kind: MediaKind::Audio, url: String::from("file:///a.m4a") };
    let cancel = EngineControl::CancelTranscript { key, job: None };
    assert_eq!(engine.control(&start), Err(ControlFailure::Refused));
    assert_eq!(engine.control(&cancel), Err(ControlFailure::Refused));
    engine.connections.disconnect(&engine.handle, Duration::ZERO);
    assert_eq!(engine.control(&start), Err(ControlFailure::EngineOffline));
    assert!(server.lines().is_empty());
}

// ── questions ───────────────────────────────────────────────────────────────────────────────

/// Two questions that wait, one of a session and one of none, as the in-tree engine stated them
/// (`tests/samples/connector-questions.json`). What ends one is answered with `reply`.
fn questioning(reply: impl Fn(&Request) -> Reply + Send + Sync + 'static) -> LoopbackServer {
    let form = |id: &str, owner: &str| {
        json!({ "id": id, "sessionID": owner, "title": "elicitor is requesting input",
            "metadata": { "kind": "mcp-elicitation", "server": "elicitor", "message": "More input" },
            "fields": [{ "key": "answer", "title": "answer", "required": true, "type": "string" }] })
    };
    let waiting = json!([form("frm_1", "ses_1"), form("frm_2", "global"), { "id": "frm_3" }]);
    LoopbackServer::start(move |request| match request.line().as_str() {
        "GET /api/form?location%5Bdirectory%5D=%2Fwork%2Fa%20b" => ok(waiting.clone()),
        _ => reply(request),
    })
}

#[test]
fn a_question_is_ended_once_where_it_was_asked() {
    let server = questioning(|_| no_content());
    let engine = external(&server);
    let folder = CanonicalDirectory::new("/work/a b").unwrap();
    let waiting = engine.fetch_pending_elicitations(&folder).unwrap();
    assert_eq!(waiting.len(), 2, "one that cannot be read is not shown");
    assert!(waiting.iter().all(|asked| asked.directory.as_ref() == Ok(&folder)));
    let [of_session, of_none] = waiting.as_slice() else { panic!("{waiting:?}") };

    let reply = |asked: &crate::EngineElicitation, resolution| ElicitationReply {
        id: asked.prompt.id.clone(),
        owner: asked.prompt.owner.clone(),
        resolution,
    };
    let answer = || {
        let value = codepuppy_contracts::session::ElicitationValue::Text(String::from("yes"));
        ElicitationResolution::Submitted { answer: [(String::from("answer"), value)].into() }
    };
    let cancelled = |message: Option<&str>| ElicitationResolution::Cancelled { message: message.map(str::to_owned) };
    for asked in [of_session, of_none] {
        assert_eq!(engine.settle_elicitation(&reply(asked, answer())), Ok(()));
        assert_eq!(engine.settle_elicitation(&reply(asked, cancelled(None))), Ok(()));
    }
    assert_eq!(engine.settle_elicitation(&reply(of_session, cancelled(Some("not now")))), Ok(()));
    let timed_out = engine.settle_elicitation(&reply(of_session, ElicitationResolution::TimedOut));
    assert_eq!(timed_out, Err(ControlFailure::Refused), "the engine is the one that says so");
    let at = "location%5Bdirectory%5D=%2Fwork%2Fa%20b";
    assert_eq!(
        server.lines()[1..],
        [
            String::from("POST /api/session/ses_1/form/frm_1/reply"),
            String::from("DELETE /api/session/ses_1/form/frm_1"),
            format!("POST /api/session/global/form/frm_2/reply?{at}"),
            format!("DELETE /api/session/global/form/frm_2?{at}"),
            String::from("DELETE /api/session/ses_1/form/frm_1?message=not%20now"),
        ]
    );
    assert_eq!(server.requests()[1].json(), json!({ "answer": { "answer": "yes" } }));

    type Answers = fn(&Request) -> Reply;
    let cases: [(Answers, ControlFailure); 3] = [
        (|_| error(409, "FormAlreadySettledError"), ControlFailure::Refused),
        (|_| error(400, "FormInvalidAnswerError"), ControlFailure::Refused),
        (|_| Reply::Drop, ControlFailure::Unconfirmed),
    ];
    for (answered, failure) in cases {
        let server = questioning(answered);
        assert_eq!(external(&server).settle_elicitation(&reply(of_session, answer())), Err(failure));
        assert_eq!(server.lines().len(), 1, "sent once");
    }

    // One that is over needs no taking back. Anything else says that the asker may still wait.
    let cases: [(Answers, Result<(), ControlFailure>); 6] = [
        (|_| error(404, "FormNotFoundError"), Ok(())),
        (|_| error(404, "SessionNotFoundError"), Ok(())),
        (|_| error(409, "FormAlreadySettledError"), Ok(())),
        (|_| error(404, "RouteNotFound"), Err(ControlFailure::Refused)),
        (|_| error(400, "InvalidRequestError"), Err(ControlFailure::Refused)),
        (|_| Reply::Drop, Err(ControlFailure::Unconfirmed)),
    ];
    for (answered, outcome) in cases {
        let server = questioning(answered);
        assert_eq!(external(&server).settle_elicitation(&reply(of_session, cancelled(None))), outcome);
        assert_eq!(server.lines().len(), 1, "sent once");
    }
}

#[test]
fn a_folder_somebody_looks_at_is_named_to_the_engine() {
    let server = LoopbackServer::start(|_| ok(Value::Null));
    let engine = external(&server);
    assert_eq!(engine.folder_viewed(&CanonicalDirectory::new("/work").unwrap()), Ok(()));
    let viewed = "POST /api/rpc/codepuppy.location-view/viewing?location%5Bdirectory%5D=%2Fwork";
    assert_eq!((server.lines(), server.requests()[0].json()), (vec![viewed.to_owned()], json!({})));
}

// ── approvals ───────────────────────────────────────────────────────────────────────────────

/// A session waiting for two approvals, whose replies are answered with `reply`.
fn asking(reply: impl Fn(&Request) -> Reply + Send + Sync + 'static) -> LoopbackServer {
    LoopbackServer::start(move |request| match request.line().as_str() {
        "GET /api/session/ses_1" => ok(json!({ "location": { "directory": "/work" } })),
        "GET /api/session/ses_1/permission" => ok(json!([
            { "id": "per_1", "sessionID": "ses_1", "action": "shell", "resources": ["ls"] },
            { "id": "per_2", "sessionID": "ses_1", "action": "shell", "resources": ["rm"] },
        ])),
        _ => reply(request),
    })
}

fn approval(id: &str) -> ApprovalRequestId {
    ApprovalRequestId::new(id).unwrap()
}

#[test]
fn an_approval_is_answered_once_and_never_for_good() {
    let server = asking(|_| no_content());
    let engine = external(&server);
    let session = SessionId::new("ses_1").unwrap();
    assert_eq!(engine.fetch_pending_approvals(&session).unwrap().len(), 2);
    assert_eq!(engine.reply_once(&approval("per_1"), &engine.fence()), Ok(()));
    assert_eq!(engine.reply_reject(&approval("per_2"), &engine.fence()), Ok(()));
    let replies: Vec<_> =
        server.requests().iter().filter(|request| request.method == "POST").map(|r| (r.line(), r.json())).collect();
    let route = |id: &str| format!("POST /api/session/ses_1/permission/{id}/reply");
    assert_eq!(
        replies,
        [(route("per_1"), json!({ "decision": "once" })), (route("per_2"), json!({ "decision": "reject" }))]
    );
    let unknown = Err(MutationFailure::definite(PermissionError::UnknownRequest));
    assert_eq!(engine.reply_once(&approval("per_1"), &engine.fence()), unknown, "already answered");
    assert_eq!(server.requests().iter().filter(|request| request.method == "POST").count(), 2);
}

#[test]
fn a_reply_under_another_account_or_generation_never_leaves() {
    let server = asking(|_| no_content());
    let engine = external(&server);
    engine.fetch_pending_approvals(&SessionId::new("ses_1").unwrap()).unwrap();
    let before = server.lines().len();
    let fence = engine.fence();
    let stale = [
        EpochFence { engine_generation: EngineGeneration::new(3), ..fence.clone() },
        EpochFence { account_epoch: AccountEpoch::new(1), ..fence.clone() },
    ];
    for old in &stale {
        let refused = Err(MutationFailure::definite(PermissionError::StaleFence));
        assert_eq!(engine.reply_once(&approval("per_1"), old), refused);
        assert_eq!(engine.reply_reject(&approval("per_1"), old), refused);
    }
    assert_eq!(server.lines().len(), before);
    let elsewhere = EpochFence { workspace_id: Some(WorkspaceId::new("ws").unwrap()), ..fence };
    assert_eq!(engine.reply_once(&approval("per_1"), &elsewhere), Ok(()), "the workspace is the domain's to check");
}

#[test]
fn an_unanswered_reply_stays_open_for_reconciliation() {
    type Answer = fn(&Request) -> Reply;
    let ambiguous = |cause| MutationFailure::Ambiguous { correlation_id: String::from("per_1"), cause };
    let cases: [(Answer, MutationFailure<PermissionError>); 5] = [
        (|_| Reply::Drop, ambiguous(AmbiguousCause::Transport)),
        (|_| Reply::Hang, ambiguous(AmbiguousCause::Timeout)),
        (|_| error(500, "UnknownError"), ambiguous(AmbiguousCause::ServerError)),
        (|_| error(400, "InvalidRequestError"), MutationFailure::definite(PermissionError::ReplyRefused)),
        (|_| error(404, "PermissionNotFoundError"), MutationFailure::definite(PermissionError::UnknownRequest)),
    ];
    for (answer, expected) in cases {
        let server = asking(answer);
        let engine = external(&server);
        engine.fetch_pending_approvals(&SessionId::new("ses_1").unwrap()).unwrap();
        assert_eq!(engine.reply_once(&approval("per_1"), &engine.fence()), Err(expected));
        assert_eq!(count(&server, "POST /api/session/ses_1/permission/per_1/reply"), 1);
    }
}

// ── registration ────────────────────────────────────────────────────────────────────────────

fn models(references: &[(&str, &str)]) -> EngineModelFacts {
    let reference = |(provider, model): &(&str, &str)| EngineModelRef {
        provider_id: ProviderId::new(*provider).unwrap(),
        model_id: ModelId::new(*model).unwrap(),
    };
    EngineModelFacts::Ready(references.iter().map(reference).collect())
}

#[test]
fn registered_models_are_read_live_and_tagged_with_the_connected_generation() {
    let server = LoopbackServer::start(|_| {
        ok(json!([
            { "id": "z", "providerID": "codepuppy", "modelID": "native-z", "enabled": true },
            { "id": "a", "providerID": "codepuppy", "modelID": "a", "enabled": true },
            { "id": "a", "providerID": "byok", "modelID": "a", "enabled": true },
        ]))
    });
    let engine = external(&server);
    let directory = CanonicalDirectory::new("/work/a b").unwrap();
    let source = LiveEngineRegistrationSource::new(engine.handle.clone(), Some(directory));
    let expected = EngineModelsSnapshot {
        generation: EngineGeneration::new(4),
        facts: models(&[("byok", "a"), ("codepuppy", "a"), ("codepuppy", "z")]),
    };
    assert_eq!(source.snapshot(), Ok(expected));
    assert_eq!(server.lines(), ["GET /api/model?location%5Bdirectory%5D=%2Fwork%2Fa%20b"]);
    engine.connections.disconnect(&engine.handle, Duration::ZERO);
    assert_eq!(source.snapshot(), Err(CatalogError::Stale), "a retired engine registers nothing any more");
}

struct NoHardening;

impl WriteHardening for NoHardening {
    fn restrict_to_owner(&self, _path: &std::path::Path) -> std::io::Result<()> {
        Ok(())
    }

    fn sync_directory(&self, _directory: &std::path::Path) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn the_models_file_answers_only_for_a_running_engine_that_does_not() {
    let root = std::env::temp_dir().join(format!("cp-engine-ports-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root.clone()).unwrap() };
    let layout = resolve_data_layout(&layout).unwrap();
    let kept_for = |configuration: &[u8]| {
        let configuration = Sha256Digest::hash_bytes(configuration);
        move || RegisteredFor { account: None, configuration }
    };
    let (now, later) = (kept_for(b"now"), kept_for(b"later"));
    let EngineModelFacts::Ready(kept) = models(&[("codepuppy", "m")]) else { unreachable!() };
    LiveModelsFileAdapter::new(&layout, EngineGeneration::new(1)).keep(&now(), &kept, &NoHardening).unwrap();

    let failing = LoopbackServer::start(|_| error(500, "UnknownError"));
    let engine = external(&failing);
    let source = LiveEngineRegistrationSource::new(engine.handle.clone(), None);
    assert_eq!(source.snapshot(), Err(CatalogError::Unavailable));
    let snapshot = source.clone().with_models_file(&layout, Arc::new(now)).snapshot().unwrap();
    assert_eq!((snapshot.generation, snapshot.facts), (EngineGeneration::new(4), models(&[("codepuppy", "m")])));
    let snapshot = source.with_models_file(&layout, Arc::new(later)).snapshot().unwrap();
    assert_eq!(snapshot.facts, EngineModelFacts::NotReady, "that was another engine's to offer");

    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let away = connect(spec(&format!("http://127.0.0.1:{port}"), ServerOwner::External));
    let source = LiveEngineRegistrationSource::new(away.handle.clone(), None).with_models_file(&layout, Arc::new(now));
    assert_eq!(source.snapshot().unwrap().facts, EngineModelFacts::NotReady, "no engine runs yet");

    let foreign = LoopbackServer::start(|_| ok(json!([{ "id": "m" }])));
    let source = LiveEngineRegistrationSource::new(external(&foreign).handle.clone(), None);
    assert_eq!(source.snapshot(), Err(CatalogError::Stale), "its registry is gone");
    let engine = external(&foreign);
    let source =
        LiveEngineRegistrationSource::new(engine.handle.clone(), None).with_models_file(&layout, Arc::new(now));
    assert_eq!(source.snapshot(), Err(CatalogError::Invalid), "a wrong answer is not covered up");
    std::fs::remove_dir_all(root).unwrap();
}

// ── automation ──────────────────────────────────────────────────────────────────────────────

fn staged() -> StagedPromptRef {
    StagedPromptRef {
        run_id: AutomationRunId::new("run_1").unwrap(),
        session_id: SessionId::new("ses_1").unwrap(),
        message_id: MessageId::new("msg_1").unwrap(),
    }
}

#[test]
fn staging_queues_the_prompt_once_without_resuming_the_session() {
    let server = LoopbackServer::start(|request| match request.line().as_str() {
        "POST /api/session" => ok(json!({ "id": "ses_1" })),
        _ => admitted(request),
    });
    let mut spec = spec(&server.url(), ServerOwner::External);
    spec.default_directory = Some(CanonicalDirectory::new("/automations").unwrap());
    let request = StageRequest {
        staged: staged(),
        automation: AutomationId::new("daily").unwrap(),
        workspace_directory: None,
        prompt: String::from("summarise"),
        model: None,
        delivery: PromptDelivery::Queue,
        resume: false,
    };
    assert_eq!(connect(spec.clone()).stage(&request), Ok(()));
    let requests = server.requests();
    assert_eq!(server.lines(), ["POST /api/session", "POST /api/session/ses_1/prompt"]);
    let run = json!({ "codepuppyAutomationRunId": "run_1" });
    assert_eq!(
        requests[0].json(),
        json!({ "id": "ses_1", "location": { "directory": "/automations" }, "metadata": run, "agent": "build" })
    );
    assert_eq!(
        requests[1].json(),
        json!({
            "id": "msg_1", "text": "summarise", "delivery": "queue", "resume": false, "metadata": run, "agent": "build"
        })
    );

    // One that was made in a project works there, wherever the engine starts its own sessions.
    let project = CanonicalDirectory::new("/work/project-b").unwrap();
    let model =
        EngineModelRef { provider_id: ProviderId::new("codepuppy").unwrap(), model_id: ModelId::new("pro").unwrap() };
    let in_project = StageRequest { workspace_directory: Some(project), model: Some(model), ..request.clone() };
    assert_eq!(connect(spec).stage(&in_project), Ok(()));
    let created = server.requests()[2].json();
    assert_eq!(
        (&created["location"], &created["agent"], &created["model"]),
        (
            &json!({ "directory": "/work/project-b" }),
            &json!("build"),
            &json!({ "id": "pro", "providerID": "codepuppy" })
        )
    );

    let dropping = LoopbackServer::start(|request| match request.line().as_str() {
        "POST /api/session" => ok(json!({ "id": "ses_1" })),
        _ => Reply::Drop,
    });
    let ambiguous =
        MutationFailure::Ambiguous { correlation_id: String::from("msg_1"), cause: AmbiguousCause::Transport };
    assert_eq!(external(&dropping).stage(&request), Err(ambiguous));
    assert_eq!(count(&dropping, "POST /api/session/ses_1/prompt"), 1);

    let refusing = LoopbackServer::start(|_| Reply::Drop);
    let refused = Err(MutationFailure::definite(EngineRefusal::Conflict));
    assert_eq!(external(&refusing).stage(&request), refused, "without a session no prompt was sent");
    assert_eq!(refusing.lines(), ["POST /api/session"]);
}

/// What the desktop asks a model itself: a session with a name, so that no model gives it one, which can do
/// nothing, is no conversation and is taken away again.
#[test]
fn a_question_has_a_session_of_its_own_that_goes_with_the_answer() {
    let server = LoopbackServer::start(|request| match request.line().as_str() {
        "POST /api/session" => ok(json!({ "id": "ses_1" })),
        "DELETE /api/session/ses_1" => no_content(),
        _ => admitted(request),
    });
    let project = CanonicalDirectory::new("/work/project-b").unwrap();
    let question = Question {
        staged: staged(),
        workspace_directory: Some(project.clone()),
        model: None,
        text: String::from("when is that?"),
    };
    let engine = external(&server);
    assert_eq!(engine.ask(&question), Ok(()));
    assert!(engine.remove(&question.staged));
    assert_eq!(server.lines(), ["POST /api/session", "POST /api/session/ses_1/prompt", "DELETE /api/session/ses_1"]);
    let requests = server.requests();
    let run = json!({ "codepuppyAutomationRunId": "run_1" });
    assert_eq!(
        requests[0].json(),
        json!({
            "id": "ses_1", "location": { "directory": "/work/project-b" }, "metadata": run, "agent": "build",
            "title": "自动化解析（临时）",
            "permissions": [{ "action": "*", "resource": "*", "effect": "deny" }],
        })
    );
    // When a model is named for the question, the session carries it so the engine cannot fall back to another payer.
    let keyed_server = LoopbackServer::start(|request| match request.line().as_str() {
        "POST /api/session" => ok(json!({ "id": "ses_1" })),
        _ => admitted(request),
    });
    let keyed = Question {
        staged: staged(),
        workspace_directory: Some(project),
        model: Some(codepuppy_contracts::models::EngineModelRef {
            provider_id: codepuppy_contracts::models::ProviderId::new("lab").unwrap(),
            model_id: codepuppy_contracts::models::ModelId::new("lab-1").unwrap(),
        }),
        text: String::from("when is that?"),
    };
    assert_eq!(external(&keyed_server).ask(&keyed), Ok(()));
    assert_eq!(keyed_server.requests()[0].json()["model"], json!({ "providerID": "lab", "id": "lab-1" }));
    // It starts at once, as what a person sends does.
    assert_eq!(
        requests[1].json(),
        json!({ "id": "msg_1", "text": "when is that?", "metadata": run, "agent": "build" })
    );

    let without = LoopbackServer::start(|_| error(404, "SessionNotFoundError"));
    assert!(external(&without).remove(&question.staged), "one that is not there is gone");
    let silent = LoopbackServer::start(|_| Reply::Drop);
    assert!(!external(&silent).remove(&question.staged));
}

/// What an engine is asked at its start for the work an earlier one left.
const EVERY_JOB: &str = "/api/experimental/job?status=running";

/// What the engine still runs of `ses_1`: the session, and the background jobs it lists for it and its
/// subagents.
#[derive(Clone, Copy, Default)]
struct StillRuns {
    session: bool,
    job: bool,
}

/// Answers lookups of `msg_1` from its place: queued with a delivery, or in `messages` (oldest first).
fn holding(
    queued: Option<&'static str>,
    messages: Vec<Value>,
    runs: StillRuns,
) -> impl Fn(&Request) -> Reply + Send + Sync {
    move |request| match request.target.split('?').next().unwrap() {
        "/api/session/active" => {
            let active = if runs.session { json!({ "ses_1": { "type": "running" } }) } else { json!({}) };
            Reply::Json(200, json!({ "data": active }))
        }
        // None of them is a subagent.
        "/api/experimental/job" if request.line() == HELPERS => ok(json!([])),
        "/api/experimental/job" => {
            let of_session = "/api/experimental/job?sessionID=ses_1&status=running&descendants=true";
            assert!([of_session, EVERY_JOB].contains(&request.target.as_str()), "{}", request.target);
            // `Job.Shell` of `packages/schema/src/job.ts`.
            let job = json!({ "kind": "shell", "id": "job_1", "sessionID": "ses_1", "status": "running",
                "time": { "started": 1 }, "shellID": "sh_1", "command": "bun run build" });
            Reply::Json(200, json!({ "data": if runs.job { vec![job] } else { Vec::new() } }))
        }
        "/api/session/ses_1/message/msg_1" => {
            let known = messages.iter().find(|message| message["id"] == "msg_1");
            known.map_or_else(|| error(404, "MessageNotFoundError"), |message| ok(message.clone()))
        }
        "/api/session/ses_1/inbox" => {
            let item = |delivery| json!({ "id": "msg_1", "type": "user", "payload": {}, "delivery": delivery });
            ok(queued.map(item).into_iter().collect())
        }
        "/api/session/ses_1/message" => {
            let newest: Vec<_> = messages.iter().rev().cloned().collect();
            Reply::Json(200, json!({ "data": newest, "cursor": { "previous": null, "next": null } }))
        }
        _ => no_content(),
    }
}

fn prompt_message() -> Value {
    json!({ "id": "msg_1", "type": "user", "text": "summarise" })
}

#[test]
fn a_staged_run_is_followed_from_the_inbox_to_the_end_of_its_turn() {
    let probe = |queued, messages| {
        external(&LoopbackServer::start(holding(queued, messages, StillRuns::default()))).probe(&staged())
    };
    let turn = TurnId::new("msg_1").unwrap();
    assert_eq!(probe(Some("queue"), Vec::new()), StagedProbe::Pending { delivery: PromptDelivery::Queue });
    assert_eq!(probe(Some("steer"), Vec::new()), StagedProbe::Pending { delivery: PromptDelivery::Steer });
    assert_eq!(probe(None, Vec::new()), StagedProbe::Absent);

    let answer = |id: &str, texts: usize| {
        let mut content = vec![json!({ "type": "reasoning", "text": "hm" })];
        content.extend((0..texts).map(|index| json!({ "type": "text", "text": format!("{index}") })));
        json!({ "id": id, "type": "assistant", "content": content })
    };
    let idle =
        |outcome: &str, error: Value| json!({ "id": "msg_9", "type": "idle", "outcome": outcome, "error": error });
    let earlier = json!({ "id": "msg_0", "type": "idle", "outcome": "failed" });
    let running = vec![earlier.clone(), prompt_message(), answer("msg_2", 1)];
    assert_eq!(probe(None, running.clone()), StagedProbe::Running { turn: turn.clone() }, "an older turn's end");

    let finished = |tail: Vec<Value>| match probe(None, running.iter().cloned().chain(tail).collect()) {
        StagedProbe::Finished { turn: ended, outcome } => {
            assert_eq!(ended, turn);
            outcome
        }
        other => panic!("{other:?}"),
    };
    let report = |message: &str, part: &str| TurnOutcome::Completed {
        report: PreviewResourceRef::RichBlock {
            message_id: MessageId::new(message).unwrap(),
            part_id: PartId::new(part).unwrap(),
        },
    };
    let later = [json!({ "id": "msg_10", "type": "user" }), answer("msg_11", 1), idle("failed", Value::Null)];
    let mut tail = vec![answer("msg_3", 2), idle("succeeded", Value::Null)];
    tail.extend(later);
    assert_eq!(finished(tail), report("msg_3", "msg_3:text:1"), "a later turn is not this run's");
    assert_eq!(finished(vec![idle("interrupted", Value::Null)]), TurnOutcome::Cancelled);
    assert_eq!(finished(vec![idle("failed", json!({ "type": "provider.auth" }))]), TurnOutcome::Failed);
    let filtered = idle("failed", json!({ "type": "provider.content-filter" }));
    assert_eq!(finished(vec![filtered]), TurnOutcome::BlockedByModeration);

    // The report says what the turn answered last.
    let said = |engine: &EngineConnectionHandle, message: &str| {
        let TurnOutcome::Completed { report } = report(message, &format!("{message}:text:1")) else {
            return Ok(None);
        };
        engine.report_text(&staged(), &report)
    };
    let messages = vec![prompt_message(), answer("msg_3", 2), idle("succeeded", Value::Null)];
    let server = LoopbackServer::start(holding(None, messages, StillRuns::default()));
    let ended = external(&server);
    let unread = Err(AmbiguousCause::ServerError);
    assert_eq!((said(&ended, "msg_3"), said(&ended, "msg_7")), (Ok(Some(String::from("1"))), unread));
    // With its turn taken back there is no answer any more.
    let taken_back = LoopbackServer::start(holding(None, Vec::new(), StillRuns::default()));
    assert_eq!(said(&external(&taken_back), "msg_3"), Ok(None));

    let server = LoopbackServer::start(|_| Reply::Drop);
    let gone = external(&server);
    assert_eq!(gone.probe(&staged()), StagedProbe::Unreachable { cause: AmbiguousCause::Transport });
    assert_eq!(said(&gone, "msg_3"), Err(AmbiguousCause::Transport));
}

#[test]
fn doubt_131_completed_paid_answer_survives_transient_read_failure_and_deep_pagination_without_deleting_chat() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use codepuppy_automation::{
        AutomationService, NewTaskDraft, PendingScheduleQuestion, ScheduleSpec, abandoned_questions,
    };
    use codepuppy_contracts::ports::{ClockPort, ManualClock};
    use codepuppy_contracts::primitives::UtcTimestamp;

    let paid_json =
        "{\"name\":\"检查\",\"schedule\":{\"kind\":\"cron\",\"expr\":\"15 14 * * 2\"},\"prompt\":\"检查部署\"}";
    let mut all_msgs = vec![
        prompt_message(),
        json!({ "id": "msg_paid", "type": "assistant", "content": [{ "type": "text", "text": paid_json }] }),
    ];
    for idx in 0..55 {
        all_msgs.push(json!({ "id": format!("msg_step_{idx}"), "type": "tool", "content": [] }));
    }
    all_msgs.push(json!({ "id": "msg_idle", "type": "idle", "outcome": "succeeded" }));

    let msg_reads = AtomicUsize::new(0);
    let server = LoopbackServer::start(move |request| match request.target.split('?').next().unwrap() {
        "/api/session/active" => Reply::Json(200, json!({ "data": {} })),
        "/api/experimental/job" => Reply::Json(200, json!({ "data": [] })),
        "/api/session/ses_1/inbox" => ok(json!([])),
        "/api/session/ses_1/message/msg_1" => ok(prompt_message()),
        "/api/session/ses_1/message" => {
            let call = msg_reads.fetch_add(1, Ordering::SeqCst);
            // Calls 0 & 1 paginate `probe` (2 pages of 50 -> Completed); call 2 is the first `report_text` read and drops!
            if call == 2 {
                return Reply::Drop;
            }
            let newest: Vec<_> = all_msgs.iter().rev().cloned().collect();
            if request.target.contains("cursor=p2") {
                Reply::Json(200, json!({ "data": newest[50..], "cursor": { "previous": null, "next": null } }))
            } else {
                Reply::Json(200, json!({ "data": &newest[..50], "cursor": { "previous": null, "next": "p2" } }))
            }
        }
        _ => no_content(),
    });

    let engine = external(&server);
    let clock = ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_798_419_600_000));
    let item = staged();
    let open = vec![item.clone()];
    let mut draft = NewTaskDraft::default();
    let mut pending = Some(PendingScheduleQuestion::new(item.clone(), clock.monotonic()));

    // Poll 1 at +35s (> 30s silent threshold): `probe` finds Completed across 2 pages, then `report_text` drops once.
    clock.advance_millis(35_000);
    let first_answer = AutomationService::question_answer(Some(&*engine), &item);
    let first_outcome = pending.as_mut().unwrap().on_answer(&mut draft, clock.monotonic(), first_answer);
    if first_outcome.is_some() {
        pending = None;
    }
    let waited: Vec<_> = pending.iter().map(|q| q.staged.clone()).collect();
    for left in abandoned_questions(&open, &waited, &[]) {
        let _ = engine.remove(&left);
    }
    let deletes_after_drop = count(&server, "DELETE /api/session/ses_1");

    // Nobody hears of the engine for longer than a question without an answer waits. This one has its answer.
    clock.advance_millis(35_000);
    let silent = external(&LoopbackServer::start(|_| Reply::Drop));
    let unheard = AutomationService::question_answer(Some(&*silent), &item);
    assert_eq!(unheard, codepuppy_automation::QuestionAnswer::Unheard);
    let after_silence = pending.as_mut().map(|q| q.on_answer(&mut draft, clock.monotonic(), unheard));
    assert_eq!(after_silence, Some(None), "a finished answer is waited for however long the engine is silent");

    // The next poll: question is still waiting, re-reads `report_text` across 2 pages, populates schedule, then cleans up.
    clock.advance_millis(1_000);
    let second_outcome = pending.as_mut().map(|q| {
        let ans = AutomationService::question_answer(Some(&*engine), &item);
        q.on_answer(&mut draft, clock.monotonic(), ans)
    });

    assert_eq!(
        (first_outcome, deletes_after_drop, second_outcome, draft.plan.schedule()),
        (None, 0, Some(Some(Ok(()))), Some(ScheduleSpec::cron("15 14 * * 2").unwrap())),
    );
}

/// The user may delete the chat of a run before its answer was read. The engine says that it has none by that name, and
/// then there is nothing to look for any more; whatever else it says leaves that open.
#[test]
fn a_chat_the_engine_does_not_have_has_no_answer_to_look_for() {
    type Says = fn() -> Reply;
    let report = PreviewResourceRef::RichBlock {
        message_id: MessageId::new("msg_paid").unwrap(),
        part_id: PartId::new("msg_paid:text:0").unwrap(),
    };
    let looked = |reply: Says| external(&LoopbackServer::start(move |_| reply())).report_text(&staged(), &report);
    // `missingSession` of `packages/server/src/handlers/session-error.ts`.
    let gone = || {
        let message = "Session not found: ses_1";
        Reply::Json(404, json!({ "_tag": "SessionNotFoundError", "sessionID": "ses_1", "message": message }))
    };
    assert_eq!(looked(gone), Ok(None));
    let unclear: [(&str, Says); 6] = [
        ("nobody answers", || Reply::Drop),
        ("no such route", || Reply::Json(404, Value::Null)),
        ("another thing is missing", || error(404, "MessageNotFoundError")),
        ("the engine fails", || error(500, "UnknownError")),
        ("no key", || error(401, "UnauthorizedError")),
        ("no list", || Reply::Json(200, json!({ "data": null }))),
    ];
    for (what, reply) in unclear {
        assert!(looked(reply).is_err(), "{what}: the answer may still be there");
    }
}

/// A body that lacks a part of the answer once, whichever of its reads that is, says nothing about the answer: it was
/// paid for, and whoever asked for it reads it again. Only a turn that has none is told as one without.
#[test]
fn a_paid_answer_that_one_body_does_not_show_in_full_is_read_again() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use codepuppy_automation::{
        AutomationService, NewTaskDraft, PendingScheduleQuestion, QuestionFailure, abandoned_questions,
    };
    use codepuppy_contracts::ports::{ClockPort, ManualClock};
    use codepuppy_contracts::primitives::UtcTimestamp;

    const PAID: &str = r#"{"name":"检查","schedule":{"kind":"cron","expr":"15 14 * * 2"},"prompt":"检查部署"}"#;
    type Damage = fn(&mut Vec<Value>);
    let whole = |content: Value| {
        vec![
            json!({ "id": "msg_9", "type": "idle", "outcome": "succeeded" }),
            json!({ "id": "msg_paid", "type": "assistant", "content": content }),
            prompt_message(),
        ]
    };
    let paid = json!([{ "type": "reasoning", "text": "hm" }, { "type": "text", "text": PAID }]);
    // Asks once a second until the question is over, as long as it has not been for a minute.
    let asked = |content: Value, damaged: usize, damage: Damage| {
        let (messages, reads) = (whole(content), AtomicUsize::new(0));
        let server = LoopbackServer::start(move |request| match request.target.split('?').next().unwrap() {
            "/api/session/active" => ok(json!({})),
            "/api/experimental/job" | "/api/session/ses_1/inbox" => ok(json!([])),
            "/api/session/ses_1/message/msg_1" => ok(prompt_message()),
            "/api/session/ses_1/message" => {
                let mut page = messages.clone();
                if reads.fetch_add(1, Ordering::SeqCst) == damaged {
                    damage(&mut page);
                }
                Reply::Json(200, json!({ "data": page, "cursor": { "previous": null, "next": null } }))
            }
            _ => no_content(),
        });
        let (engine, clock) = (external(&server), ManualClock::starting_at(UtcTimestamp::from_epoch_millis(0)));
        let (item, mut draft) = (staged(), NewTaskDraft::default());
        let mut question = PendingScheduleQuestion::new(item.clone(), clock.monotonic());
        let ended = (0..60).find_map(|_| {
            clock.advance_millis(1_000);
            let answer = AutomationService::question_answer(Some(&*engine), &item);
            question.on_answer(&mut draft, clock.monotonic(), answer)
        });
        let left = if ended == Some(Ok(())) { vec![item.clone()] } else { Vec::new() };
        for gone in abandoned_questions(&[item], &left, &[]) {
            engine.remove(&gone);
        }
        (ended, count(&server, "DELETE /api/session/ses_1"))
    };
    let damages: [(&str, Damage); 6] = [
        ("its text", |page| page[1]["content"] = json!([{ "type": "text" }])),
        ("what it consists of", |page| drop(page[1].as_object_mut().unwrap().remove("content"))),
        ("the kind of a part", |page| page[1]["content"] = json!([{ "text": PAID }])),
        ("the answer", |page| drop(page.remove(1))),
        ("how the turn ended", |page| drop(page[0].as_object_mut().unwrap().remove("outcome"))),
        ("everything", Vec::clear),
    ];
    let heard: Vec<_> = damages
        .into_iter()
        .flat_map(|(what, damage)| [0, 1, 2].map(|read| ((what, read), asked(paid.clone(), read, damage))))
        .filter(|(_, ended)| *ended != (Some(Ok(())), 0))
        .collect();
    assert_eq!(heard, [], "the answer is there, whatever one read of it lacked");

    // One that ended without a text has none, however often it is read.
    let silent = asked(json!([{ "type": "reasoning", "text": "hm" }]), usize::MAX, |_| ());
    assert_eq!(silent, (Some(Err(QuestionFailure::SaysNothing)), 1));
}

#[test]
fn a_run_ends_with_what_it_left_in_the_background_and_not_at_its_first_idle_mark() {
    let answer = |id: &str| json!({ "id": id, "type": "assistant", "content": [{ "type": "text", "text": id }] });
    let idle = |id: &str, outcome: &str| json!({ "id": id, "type": "idle", "outcome": outcome });
    let person = |id: &str| json!({ "id": id, "type": "user", "text": "and then?" });
    let probe = |tail: Vec<Value>, runs| {
        let messages = [prompt_message()].into_iter().chain(tail).collect();
        external(&LoopbackServer::start(holding(None, messages, runs))).probe(&staged())
    };
    let turn = TurnId::new("msg_1").unwrap();
    let running = StagedProbe::Running { turn: turn.clone() };
    let completed = |message: &str| StagedProbe::Finished {
        turn: turn.clone(),
        outcome: TurnOutcome::Completed {
            report: PreviewResourceRef::RichBlock {
                message_id: MessageId::new(message).unwrap(),
                part_id: PartId::new(format!("{message}:text:0")).unwrap(),
            },
        },
    };
    let (quiet, job) = (StillRuns::default(), StillRuns { session: false, job: true });
    let woken = StillRuns { session: true, job: false };

    // The build runs in the background, then its end wakes the session, which reports and rests.
    let mut messages = vec![answer("msg_2"), idle("msg_3", "succeeded")];
    assert_eq!(probe(messages.clone(), job), running, "the turn is over, the build is not");
    assert_eq!(probe(messages.clone(), woken), running, "what the build found is still to be told");
    assert_eq!(probe(messages.clone(), quiet), completed("msg_2"));
    messages.push(json!({ "id": "msg_4", "type": "synthetic", "text": "the build ended" }));
    messages.extend([answer("msg_5"), idle("msg_6", "succeeded")]);
    assert_eq!(probe(messages.clone(), quiet), completed("msg_5"), "the report is the last word of the run");
    let failed = [messages.clone(), vec![answer("msg_7"), idle("msg_8", "failed")]].concat();
    let ended = StagedProbe::Finished { turn: turn.clone(), outcome: TurnOutcome::Failed };
    assert_eq!(probe(failed, quiet), ended);

    // What a person asks for afterwards is a turn of its own; the engine's own note to go on is not.
    let asked = [messages.clone(), vec![person("msg_7"), answer("msg_8")]].concat();
    assert_eq!(probe(asked, woken), completed("msg_5"));
    let mut note = person("msg_7");
    note["metadata"] = json!({ "codepuppyContinue": true });
    let went_on = [messages, vec![note, answer("msg_8"), idle("msg_9", "succeeded")]].concat();
    assert_eq!(probe(went_on, quiet), completed("msg_8"));
    // Steered before its first idle mark, the turn took that along.
    assert_eq!(probe(vec![person("msg_2"), answer("msg_3"), idle("msg_4", "succeeded")], quiet), completed("msg_3"));

    // An engine that does not say what it runs says nothing about the end of the run either.
    let server = LoopbackServer::start(move |request| match request.target.split('?').next().unwrap() {
        "/api/experimental/job" => Reply::Drop,
        _ => holding(None, vec![prompt_message(), idle("msg_2", "succeeded")], StillRuns::default())(request),
    });
    assert_eq!(external(&server).probe(&staged()), StagedProbe::Unreachable { cause: AmbiguousCause::Transport });
}

/// `Info.time` of `packages/schema/src/session.ts`: when the last turn began, and when the last one ended that did.
#[test]
fn a_run_whose_engine_was_gone_before_its_end_was_cut_off() {
    let probe = |time: Value, runs| {
        let messages = vec![prompt_message(), json!({ "id": "msg_2", "type": "assistant", "content": [] })];
        let engine = holding(None, messages, runs);
        let server = LoopbackServer::start(move |request| match request.target.as_str() {
            "/api/session/ses_1" => Reply::Json(200, json!({ "data": { "id": "ses_1", "time": time } })),
            _ => engine(request),
        });
        external(&server).probe(&staged())
    };
    let turn = TurnId::new("msg_1").unwrap();
    let cut_off = StagedProbe::Finished { turn: turn.clone(), outcome: TurnOutcome::CutOff };
    assert_eq!(probe(json!({ "busy": 5 }), StillRuns::default()), cut_off);
    assert_eq!(probe(json!({ "idle": 4, "busy": 5 }), StillRuns::default()), cut_off, "an older turn ended");
    let running = StagedProbe::Running { turn };
    for runs in [StillRuns { session: true, job: false }, StillRuns { session: false, job: true }] {
        assert_eq!(probe(json!({ "busy": 5 }), runs), running);
    }
    assert_eq!(probe(json!({ "busy": 5, "idle": 6 }), StillRuns::default()), running, "its end is told a moment later");
}

/// The next engine lists work of the one before it as running for ever. A run that went idle to wait for some was cut
/// off; one that a person ended was not, and what this engine runs itself is still waited for.
#[test]
fn a_run_that_waited_for_work_of_an_engine_that_is_gone_was_cut_off() {
    let probe = |outcome: &str, begun_here: bool| {
        let idle = json!({ "id": "msg_2", "type": "idle", "outcome": outcome });
        let job = StillRuns { session: false, job: true };
        let engine = holding(None, vec![prompt_message(), idle], job);
        let server = LoopbackServer::start(move |request| match request.target.as_str() {
            EVERY_JOB if begun_here => ok(json!([])),
            _ => engine(request),
        });
        let engine = external(&server);
        engine.look_for_left_work(UtcTimestamp::from_epoch_millis(1_000));
        engine.probe(&staged())
    };
    let turn = TurnId::new("msg_1").unwrap();
    let ended = |outcome| StagedProbe::Finished { turn: turn.clone(), outcome };
    assert_eq!(probe("succeeded", false), ended(TurnOutcome::CutOff));
    assert_eq!(probe("interrupted", false), ended(TurnOutcome::Cancelled));
    assert_eq!(probe("failed", false), ended(TurnOutcome::Failed));
    assert_eq!(probe("succeeded", true), StagedProbe::Running { turn: turn.clone() });
}

#[test]
fn a_stopped_run_waits_for_nothing_it_left_in_the_background() {
    let idle = json!({ "id": "msg_2", "type": "idle", "outcome": "interrupted" });
    let job = StillRuns { session: false, job: true };
    let server = LoopbackServer::start(holding(None, vec![prompt_message(), idle], job));
    let engine = external(&server);
    assert!(matches!(engine.probe(&staged()), StagedProbe::Running { .. }));
    assert_eq!(engine.cancel(&staged()), Ok(()));
    let turn = TurnId::new("msg_1").unwrap();
    assert_eq!(engine.probe(&staged()), StagedProbe::Finished { turn, outcome: TurnOutcome::Cancelled });
}

#[test]
fn steering_an_item_that_is_no_longer_queued_is_a_conflict() {
    let steer = |reply: fn(&Request) -> Reply| {
        let server = LoopbackServer::start(reply);
        let result = external(&server).steer(&staged());
        assert_eq!(server.lines(), ["PATCH /api/session/ses_1/inbox/msg_1"]);
        assert_eq!(server.requests()[0].json(), json!({ "delivery": "steer" }));
        result
    };
    assert_eq!(steer(|_| no_content()), Ok(()));
    let conflict = Err(MutationFailure::definite(EngineRefusal::Conflict));
    assert_eq!(steer(|_| error(409, "ConflictError")), conflict);
    let missing = Err(MutationFailure::definite(EngineRefusal::SessionNotFound));
    assert_eq!(steer(|_| error(404, "SessionNotFoundError")), missing);
    let lost = MutationFailure::Ambiguous { correlation_id: String::from("msg_1"), cause: AmbiguousCause::Timeout };
    assert_eq!(steer(|_| Reply::Hang), Err(lost));
}

#[test]
fn cancelling_withdraws_a_waiting_run_and_interrupts_a_running_one() {
    let cancel = |queued, messages| {
        let server = LoopbackServer::start(holding(queued, messages, StillRuns::default()));
        let result = external(&server).cancel(&staged());
        let writes: BTreeSet<_> = server.lines().into_iter().filter(|line| !line.starts_with("GET ")).collect();
        (result, writes)
    };
    let withdraw = String::from("DELETE /api/session/ses_1/inbox/msg_1");
    let interrupt = String::from("POST /api/session/ses_1/interrupt");
    assert_eq!(cancel(None, Vec::new()), (Ok(()), BTreeSet::from([withdraw.clone()])));
    let running = vec![prompt_message()];
    assert_eq!(cancel(None, running), (Ok(()), BTreeSet::from([withdraw.clone(), interrupt])));
    let still_there = (Err(MutationFailure::definite(EngineRefusal::Conflict)), BTreeSet::from([withdraw]));
    assert_eq!(cancel(Some("queue"), Vec::new()), still_there, "an accepted request is not proof");
}

// ── what a folder has for a message to name ─────────────────────────────────────────────────

/// A folder as the engine of this repository describes it (`packages/protocol/src/groups`).
fn folder(request: &Request) -> Reply {
    let (path, query) = request.target.split_once('?').unwrap_or((&request.target, ""));
    assert!(query.contains("directory") || path.starts_with("/api/session"), "{}", request.target);
    match path {
        "/api/plugin" => ok(json!([{ "id": "codepuppy.ext" }])),
        "/api/mcp" => ok(json!([
            { "name": "my docs", "status": { "status": "connected" } },
            { "name": "off", "status": { "status": "disabled" } },
        ])),
        "/api/command" => ok(json!([
            { "name": "review", "template": "", "description": "Review" },
            { "name": "my_docs:ask", "template": "" },
            { "name": "off:ask", "template": "" },
        ])),
        "/api/skill" => ok(json!([
            { "id": "pdf", "name": "PDF", "description": "Reads", "content": "" },
            { "id": "old-notes", "name": "Old notes", "content": "" },
        ])),
        "/api/agent" => ok(json!([
            { "id": "build", "mode": "primary", "hidden": false, "permissions": [
                { "action": "*", "resource": "*", "effect": "allow" },
                { "action": "skill", "resource": "*", "effect": "deny" },
                { "action": "skill", "resource": "pdf", "effect": "ask" },
                { "action": "read", "resource": "pdf", "effect": "deny" },
                { "action": "skill", "resource": "review", "effect": "allow" },
                { "action": "skill", "resource": "*:ask", "effect": "allow" },
            ] },
            { "id": "plan", "mode": "primary", "hidden": false },
            { "id": "title", "mode": "primary", "hidden": true },
            { "id": "general", "mode": "subagent", "hidden": false, "description": "Research" },
            { "id": "helper", "mode": "all", "hidden": false },
        ])),
        "/api/mcp/resource" => ok(json!({
            "resources": [{ "server": "my docs", "name": "Guide", "uri": "docs://guide" }],
            "templates": [{ "server": "my docs", "name": "Issue", "uriTemplate": "docs://issue/{id}" }],
        })),
        "/api/vcs/status" => ok(json!([{ "file": "src/a.rs", "additions": 1, "deletions": 0, "status": "modified" }])),
        "/api/fs/find" => {
            assert!(query.contains("query=a%20b") && query.contains("limit=20"), "{query}");
            ok(json!([{ "path": "src/a b.rs", "type": "file" }, { "path": "/", "type": "directory" }]))
        }
        "/api/session/ses_1" => ok(json!({ "id": "ses_1" })),
        "/api/session/ses_1/prompt" => admitted(request),
        "/api/session/ses_1/command" => no_content(),
        _ => error(404, "RouteNotFound"),
    }
}

#[test]
fn a_folder_says_what_a_message_can_name() {
    use codepuppy_session::composer::{AgentRole, CommandOrigin};

    let server = LoopbackServer::start(folder);
    let engine = external(&server);
    let directory = CanonicalDirectory::new("/work/repo").unwrap();
    let offers = engine.folder_offers(&directory).unwrap();
    let commands: Vec<_> = offers.commands.iter().map(|command| (command.name.as_str(), command.origin)).collect();
    let expected = [
        ("review", CommandOrigin::Builtin),
        ("my_docs:ask", CommandOrigin::Connector),
        ("off:ask", CommandOrigin::Project),
        ("pdf", CommandOrigin::Skill),
    ];
    assert_eq!(commands, expected, "a skill the user switched off is not offered");
    let agents: Vec<_> =
        offers.agents.iter().map(|agent| (agent.name.as_str(), agent.role, agent.is_builtin)).collect();
    let primary = |name| (name, AgentRole::Primary, true);
    let expected =
        [primary("build"), primary("plan"), ("general", AgentRole::Subagent, true), ("helper", AgentRole::Both, false)];
    assert_eq!(agents, expected, "a hidden one is the engine's own business");
    let resources: Vec<_> = offers.resources.iter().map(|resource| resource.uri.as_str()).collect();
    assert_eq!((resources, offers.changed_files), (vec!["docs://guide", "docs://issue/{id}"], vec!["src/a.rs".into()]));
    assert_eq!(engine.found_files(&directory, "a b").unwrap(), ["src/a b.rs"]);

    // A folder without connectors or a repository has all the rest.
    let plain = LoopbackServer::start(|request| match request.target.split('?').next().unwrap() {
        "/api/mcp" | "/api/mcp/resource" | "/api/vcs/status" => error(500, "UnknownError"),
        _ => folder(request),
    });
    let offers = external(&plain).folder_offers(&directory).unwrap();
    assert_eq!((offers.commands.len(), offers.agents.len()), (4, 4));
    assert!(offers.resources.is_empty() && offers.changed_files.is_empty());
}

/// What is called goes out as what it is: a skill with the message that calls it, a command by its name.
#[test]
fn a_call_tells_the_engine_the_name_and_what_was_said() {
    let server = LoopbackServer::start(folder);
    let engine = external(&server);
    let directory = CanonicalDirectory::new("/work/repo").unwrap();
    let called: Vec<_> =
        ["pdf", "review", "nothing"].iter().map(|name| engine.called(&directory, name, None)).collect();
    assert_eq!(called, [Ok(Some(CallKind::Skill)), Ok(Some(CallKind::Command)), Ok(None)]);

    let mentioned = PromptPartSnapshotV1::Agent {
        name: String::from("general"),
        start: 9,
        end: 17,
        text: String::from("@general"),
    };
    let sent = PromptSubmissionSnapshot {
        text: String::from("/review @general now"),
        parts: vec![mentioned],
        delivery: PromptDelivery::Steer,
        ..submission()
    };
    let bodies = |server: &LoopbackServer, line: &str| -> Vec<Value> {
        server.requests().iter().filter(|request| request.line() == line).map(Request::json).collect()
    };
    let call = |kind, name| SlashCall { kind, name, said: "@general now" };
    assert_eq!(engine.call(&sent, &call(CallKind::Command, "review")), PromptAdmission::Admitted);
    let agents = json!([{ "name": "general" }]);
    let expected = json!({ "name": "review", "text": "@general now", "delivery": "steer", "agents": agents });
    assert_eq!(bodies(&server, "POST /api/session/ses_1/command"), [expected]);
    assert_eq!(engine.call(&sent, &call(CallKind::Skill, "pdf")), PromptAdmission::Admitted);
    assert_eq!(engine.submit(&sent), PromptAdmission::Admitted);
    let mention = json!({ "start": 9, "end": 17, "text": "@general" });
    let expected = [
        json!({ "id": "msg_1", "text": "@general now", "delivery": "steer", "skills": [{ "id": "pdf" }],
            "agents": agents }),
        json!({ "id": "msg_1", "text": "/review @general now", "delivery": "steer",
            "agents": [{ "name": "general", "mention": mention }] }),
    ];
    assert_eq!(bodies(&server, "POST /api/session/ses_1/prompt"), expected);
}

/// Of a skill and a command of one name the engine is asked for the one the user picked, also while the folder still
/// gets the plugins that bring it. One that has gone since leaves the other.
#[test]
fn what_was_picked_is_called_and_not_the_other_of_its_name() {
    let is_open = Arc::new(AtomicBool::new(false));
    let opens = Arc::clone(&is_open);
    let server = LoopbackServer::start(move |request| match request.target.split('?').next().unwrap() {
        "/api/skill" => ok(json!([{ "id": "review" }, { "id": "gone" }])),
        "/api/plugin" => {
            opens.store(true, Ordering::SeqCst);
            folder(request)
        }
        "/api/command" if !opens.load(Ordering::SeqCst) => ok(json!([])),
        _ => folder(request),
    });
    let engine = external(&server);
    let directory = CanonicalDirectory::new("/work/repo").unwrap();
    let called = |name, picked| engine.called(&directory, name, picked).unwrap();
    assert_eq!(called("review", None), Some(CallKind::Skill));
    assert!(!is_open.load(Ordering::SeqCst));
    assert_eq!(called("review", Some(CallKind::Command)), Some(CallKind::Command));
    assert_eq!(called("review", Some(CallKind::Skill)), Some(CallKind::Skill));
    assert_eq!(called("gone", Some(CallKind::Command)), Some(CallKind::Skill));
}

/// The engine names what it refuses, also a command that ended with an error, which it says with the status of
/// its own failures. Of any other command without an answer nobody knows whether it ran.
#[test]
fn only_what_the_engine_says_of_a_command_is_a_refusal() {
    let unknown = |cause| SendFailure::Ambiguous { correlation_id: String::from("msg_1"), cause };
    let invalid = SendFailure::definite(DefiniteSendError::InvalidRequest);
    let answers: [(fn() -> Reply, SendFailure); 5] = [
        (|| error(400, "InvalidRequestError"), invalid.clone()),
        (|| error(404, "CommandNotFoundError"), invalid.clone()),
        (|| error(500, "CommandExecutionError"), invalid),
        (|| error(500, "UnknownError"), unknown(AmbiguousCause::ServerError)),
        (|| Reply::Drop, unknown(AmbiguousCause::Transport)),
    ];
    for (answer, failure) in answers {
        let server = LoopbackServer::start(move |request| match request.line().as_str() {
            "POST /api/session/ses_1/command" => answer(),
            _ => folder(request),
        });
        let call = SlashCall { kind: CallKind::Command, name: "review", said: "" };
        assert_eq!(external(&server).call(&submission(), &call), PromptAdmission::Rejected { failure });
        assert_eq!(count(&server, "POST /api/session/ses_1/command"), 1);
    }
}

/// The engine answers a command when it is done with it: that it takes longer than any other answer may says
/// nothing about it. Stopped it ends at once, and one that was not sent yet is not sent.
#[test]
fn a_command_is_waited_for_until_it_is_done_or_stopped() {
    let call = SlashCall { kind: CallKind::Command, name: "review", said: "" };
    let slow = LoopbackServer::start(|request| match request.line().as_str() {
        "POST /api/session/ses_1/command" => {
            std::thread::sleep(3 * QUICK.answer);
            Reply::Json(204, Value::Null)
        }
        _ => folder(request),
    });
    assert_eq!(external(&slow).call(&submission(), &call), PromptAdmission::Admitted);

    let endless = alone(|request| match request.line().as_str() {
        "POST /api/session/ses_1/command" => Reply::Hang,
        "POST /api/session/ses_1/interrupt" => Reply::Json(200, json!({ "interrupted": false })),
        _ => folder(request),
    });
    let engine = external(&endless);
    let (sent, commands) = (submission(), || count(&endless, "POST /api/session/ses_1/command"));
    let stop =
        EngineControl::StopCommand { session: SessionId::new("ses_1").unwrap(), message: sent.message_id.clone() };
    std::thread::scope(|threads| {
        let ended = threads.spawn(|| engine.call(&sent, &call));
        crate::test_support::eventually("the command arrived", || commands() == 1);
        assert_eq!(engine.control(&stop), Ok(()));
        let cause = AmbiguousCause::Transport;
        let failure = SendFailure::Ambiguous { correlation_id: String::from("msg_1"), cause };
        assert_eq!(ended.join().unwrap(), PromptAdmission::Rejected { failure });
    });
    assert_eq!(count(&endless, "POST /api/session/ses_1/interrupt"), 1, "its turn may have begun");
    assert_eq!(engine.control(&stop), Ok(()));
    assert!(matches!(engine.call(&sent, &call), PromptAdmission::Rejected { failure: SendFailure::Definite { .. } }));
    assert_eq!(commands(), 1);
}

/// A chat `ses_1` in a folder with the command `review`, as a test says what is in it.
#[derive(Clone, Default)]
struct ChatNow {
    messages: Vec<Value>,
    inbox: Vec<Value>,
    helpers: Vec<Value>,
    /// How often a command ran, and what the next one leaves behind.
    ran: usize,
    leaves: Vec<Value>,
    /// It says nothing of its chat.
    silent: bool,
    /// Nobody said anything there yet, so it has no such chat.
    is_new: bool,
}

/// A page of `all`, newest first, as the engine cuts it (`packages/server/src/handlers/message.ts`,
/// `packages/core/src/session/store.ts`): the next one is named by the last entry of this one, also when nothing comes
/// after it, and is empty once that entry is gone.
fn page_of(all: Vec<Value>, query: &str) -> Reply {
    let asked = |name: &str| query.split('&').find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='));
    let from = asked("cursor").map_or(Some(0), |last| Some(all.iter().position(|entry| entry["id"] == last)? + 1));
    let limit = asked("limit").unwrap().parse().unwrap();
    let page: Vec<_> = all.into_iter().skip(from.unwrap_or(usize::MAX)).take(limit).collect();
    let next = page.last().map(|entry| entry["id"].clone());
    Reply::Json(200, json!({ "data": page, "cursor": { "next": next } }))
}

fn chat_server(chat: &Arc<Mutex<ChatNow>>) -> LoopbackServer {
    let chat = Arc::clone(chat);
    LoopbackServer::start(move |request| {
        let mut chat = chat.lock().unwrap();
        let (path, query) = request.target.split_once('?').unwrap_or((&request.target, ""));
        let of = |kind: &str| query.contains(&format!("type={kind}"));
        match (request.line().split(' ').next().unwrap(), path) {
            ("POST", "/api/session/ses_1/command") => {
                chat.ran += 1;
                let leaves = std::mem::take(&mut chat.leaves);
                chat.messages.splice(0..0, leaves);
                Reply::Drop
            }
            ("GET", "/api/session/ses_1/message" | "/api/session/ses_1/inbox") if chat.silent => {
                error(500, "UnknownError")
            }
            ("GET", "/api/session/ses_1/message" | "/api/session/ses_1/inbox") if chat.is_new => {
                error(404, "SessionNotFoundError")
            }
            ("GET", "/api/session/ses_1/message") => {
                assert!(of("user") || of("synthetic"), "{query}");
                assert_ne!(query.contains("order=desc"), query.contains("cursor="), "{query}");
                let is_asked = |message: &&Value| of(message["type"].as_str().unwrap());
                page_of(chat.messages.iter().filter(is_asked).cloned().collect(), query)
            }
            ("GET", "/api/session/ses_1/inbox") => ok(chat.inbox.clone().into()),
            ("GET", "/api/session") => {
                assert!(query.contains("parentID=ses_1"), "{query}");
                page_of(chat.helpers.clone(), query)
            }
            _ => folder(request),
        }
    })
}

fn said(id: &str) -> Value {
    json!({ "id": id, "type": "user", "text": "said" })
}

/// The engine answers a command with nothing to look it up by, so it is looked for in its chat. Whatever comes of
/// that, one that ran is not run again, and none is taken for refused.
#[test]
fn a_command_whose_answer_is_lost_is_looked_for_and_runs_once() {
    use codepuppy_session::{Looked, send_prepared};

    let sent = PromptSubmissionSnapshot { text: String::from("/review"), ..submission() };
    let chat = Arc::new(Mutex::new(ChatNow { messages: vec![said("msg_0a")], ..ChatNow::default() }));
    let server = chat_server(&chat);
    let engine = external(&server);
    // It does not go out before what its chat has is known to whoever sends it, as it is by then.
    let looks = |kept: Option<Looked<'_>>| match send_prepared(&*engine, &sent, kept).held_back {
        Some(HeldBack::Command(look)) => look,
        other => panic!("{other:?}"),
    };
    let look = looks(None);
    assert_eq!(look.messages, ["msg_0a"].map(String::from).into());
    chat.lock().unwrap().messages.insert(0, said("msg_0aa"));
    let look = looks(Some(Looked::Kept(&look)));
    assert_eq!((look.messages.len(), chat.lock().unwrap().ran), (2, 0));

    chat.lock().unwrap().leaves = vec![said("msg_0b")];
    let receipt = send_prepared(&*engine, &sent, Some(Looked::Kept(&look)));
    assert_eq!((receipt.probed, chat.lock().unwrap().ran), (Some(ReconcileOutcome::Accepted), 1));
    assert!(!receipt.definitely_refused());

    // While the engine does not say what is in the chat, sending it again is no second run.
    chat.lock().unwrap().silent = true;
    let earlier = receipt.command.unwrap();
    let receipt = send_prepared(&*engine, &sent, Some(Looked::WentOut(&earlier)));
    assert_eq!((receipt.probed, receipt.definitely_refused()), (Some(ReconcileOutcome::StillUnknown), false));
    chat.lock().unwrap().silent = false;
    let receipt = send_prepared(&*engine, &sent, receipt.command.as_ref().map(Looked::WentOut));
    assert_eq!((receipt.probed, chat.lock().unwrap().ran), (Some(ReconcileOutcome::Accepted), 1));

    // Nothing is sent to a chat of which it is not known what it has.
    chat.lock().unwrap().silent = true;
    let receipt = send_prepared(&*engine, &sent, None);
    assert_eq!((receipt.held_back, chat.lock().unwrap().ran), (Some(HeldBack::CommandUnread), 1));
}

/// Of a command it is known before it goes out whether it is a prompt of a connector that runs. A name that only looks
/// like one is none.
#[test]
fn a_prompt_of_a_connector_is_known_as_one() {
    let chat = Arc::new(Mutex::new(ChatNow { messages: vec![said("msg_0a")], ..ChatNow::default() }));
    let server = chat_server(&chat);
    let engine = external(&server);
    let by_connector = |name: &str| engine.before_command(&submission(), name).unwrap().by_connector;
    assert_eq!(["my_docs:ask", "off:ask", "review"].map(by_connector), [true, false, false]);
    chat.lock().unwrap().is_new = true;
    assert!(by_connector("my_docs:ask"), "a chat may begin with it");
}

/// What counts as left by a command: a message of the user that this application did not send, a notice that names
/// it, or the chat of a subagent under its name.
#[test]
fn a_command_is_known_by_what_it_left_in_its_chat() {
    let ours = "msg_01a2961cce80_000000000000001f_000000000009";
    let notice = |source: &str| json!({ "id": "msg_0n", "type": "synthetic", "metadata": { "source": source } });
    let queued = |id: &str| json!({ "id": id, "type": "user", "payload": { "text": "said" }, "delivery": "queue" });
    let kickoff = json!({ "id": "msg_0q", "type": "synthetic", "payload": { "metadata": { "source": "review" } } });
    let helper = |title: &str| json!({ "id": "ses_helper", "title": title });
    let before = ChatNow {
        messages: vec![said("msg_0a")],
        inbox: vec![queued("msg_0w")],
        helpers: vec![json!({ "id": "ses_old", "title": "Review" })],
        ..ChatNow::default()
    };
    let with = |change: &dyn Fn(&mut ChatNow)| {
        let mut chat = before.clone();
        change(&mut chat);
        chat
    };
    let (found, none) = (ReconcileOutcome::Accepted, ReconcileOutcome::Absent);
    let cases = [
        ("nothing", before.clone(), none),
        ("a message", with(&|chat| chat.messages.insert(0, said("msg_0b"))), found),
        ("a message of ours", with(&|chat| chat.messages.insert(0, said(ours))), none),
        ("one that waited before", with(&|chat| chat.messages.insert(0, said("msg_0w"))), none),
        ("only older ones in sight", with(&|chat| chat.messages.push(said("msg_00"))), none),
        ("one that waits", with(&|chat| chat.inbox.push(queued("msg_0c"))), found),
        ("one of ours that waits", with(&|chat| chat.inbox.push(queued(ours))), none),
        ("its notice", with(&|chat| chat.messages.insert(0, notice("review"))), found),
        ("its notice that waits", with(&|chat| chat.inbox.push(kickoff.clone())), found),
        ("a notice of something else", with(&|chat| chat.messages.insert(0, notice("subagent"))), none),
        ("its subagent", with(&|chat| chat.helpers.insert(0, helper("Review"))), found),
        ("a subagent of the model", with(&|chat| chat.helpers.insert(0, helper("Look around"))), none),
        ("an engine that says nothing", with(&|chat| chat.silent = true), ReconcileOutcome::StillUnknown),
    ];
    let chat = Arc::new(Mutex::new(before.clone()));
    let server = chat_server(&chat);
    let engine = external(&server);
    let sent = engine.before_command(&submission(), "review").unwrap();
    for (what, now, outcome) in cases {
        *chat.lock().unwrap() = now;
        assert_eq!(engine.probe_command(&submission(), &sent), outcome, "{what}");
    }
}

/// A command is looked for back to where its chat stood at the press, however much came after it. Where that is not there
/// any more, as after a revert past it, nobody knows: it is not taken for one that did nothing, and what was there before
/// it is not taken for its own.
#[test]
fn a_command_is_looked_for_back_to_where_its_chat_stood() {
    let ours = |at: u64| said(&format!("msg_01a2961cce80_000000000000001f_{at:012x}"));
    let some = |of: std::ops::Range<u64>| of.rev().map(ours).collect::<Vec<_>>();
    let twelve = |from: u64| some(from..from + 12);
    let notice =
        |id: u64, of: &str| json!({ "id": format!("msg_n{id}"), "type": "synthetic", "metadata": { "source": of } });
    let helper = |id: u64, title: &str| json!({ "id": format!("ses_h{id}"), "title": title });
    let chat = |messages: &[Vec<Value>]| ChatNow { messages: messages.concat(), ..ChatNow::default() };
    let new = ChatNow { is_new: true, ..ChatNow::default() };
    let (its, before_it) = (vec![said("msg_its")], vec![said("msg_of_before")]);
    let long = chat(&[twelve(0), before_it.clone()]);
    let waits = json!({ "id": ours(20)["id"], "type": "user", "payload": { "text": "said" }, "delivery": "queue" });
    let queue = ChatNow { inbox: vec![waits], ..chat(&[vec![ours(0)]]) };
    let notices = |ids: std::ops::Range<u64>| ids.rev().map(|id| notice(id, "subagent")).collect::<Vec<_>>();
    let helpers = |all: &[Vec<Value>]| ChatNow { helpers: all.concat(), ..chat(&[vec![ours(0)]]) };
    let looks = |ids: std::ops::Range<u64>| ids.rev().map(|id| helper(id, "Look around")).collect::<Vec<_>>();
    let many = helpers(&[looks(0..200), vec![helper(900, "Review")]]);

    let (found, none, unknown) = (ReconcileOutcome::Accepted, ReconcileOutcome::Absent, ReconcileOutcome::StillUnknown);
    let cases = [
        ("a new chat: twelve came after it", &new, chat(&[twelve(0), its.clone()]), found),
        ("a new chat: only the twelve", &new, chat(&[twelve(0)]), none),
        ("a new chat: its notice", &new, chat(&[notices(1..13), vec![notice(0, "review")]]), found),
        ("what waited came in after it", &queue, chat(&[vec![ours(20)], its.clone(), vec![ours(0)]]), found),
        ("what waited came in", &queue, chat(&[vec![ours(20)], vec![ours(0)]]), none),
        (
            "a long chat: twelve came after it",
            &long,
            chat(&[twelve(20), its.clone(), twelve(0), before_it.clone()]),
            found,
        ),
        ("a long chat: only the twelve", &long, chat(&[twelve(20), twelve(0), before_it.clone()]), none),
        ("taken back past it", &long, chat(&[vec![ours(0)], before_it.clone()]), unknown),
        ("taken back to one that is known", &long, chat(&[some(0..6), before_it.clone()]), unknown),
        ("the same, and then it ran", &long, chat(&[its.clone(), some(0..6), before_it.clone()]), found),
        ("taken back to its beginning", &long, chat(&[]), unknown),
        ("taken back past it: twelve came after", &long, chat(&[twelve(20), vec![ours(0)], before_it]), unknown),
        ("many helpers: an old one goes on", &many, helpers(&[vec![helper(900, "Review")], looks(0..200)]), none),
        ("two hundred helpers after its own", &queue, helpers(&[looks(0..200), vec![helper(900, "Review")]]), found),
    ];
    let now = Arc::new(Mutex::new(new.clone()));
    let server = chat_server(&now);
    let engine = external(&server);
    let mut wrong = Vec::new();
    for (what, before, after, outcome) in cases {
        *now.lock().unwrap() = before.clone();
        let sent = engine.before_command(&submission(), "review").unwrap();
        *now.lock().unwrap() = after;
        let found = engine.probe_command(&submission(), &sent);
        wrong.extend((found != outcome).then(|| format!("{what}: left {found:?} right {outcome:?}")));
    }

    // Another command goes there long after it: what was there by then is none of that one's.
    *now.lock().unwrap() = chat(&[vec![ours(0)]]);
    let mut sent = engine.before_command(&submission(), "review").unwrap();
    *now.lock().unwrap() = chat(&[twelve(20), vec![said("msg_its")], vec![ours(0)]]);
    let other = engine.before_command(&submission(), "review").unwrap();
    sent.others.insert(MessageId::new("msg_other").unwrap(), other);
    for (what, newer, of_first) in [("nothing more", None, found), ("one more", Some("msg_of_other"), found)] {
        now.lock().unwrap().messages.splice(0..0, newer.map(said));
        let found = engine.probe_command(&submission(), &sent);
        wrong.extend(
            (found != of_first).then(|| format!("another one after it, {what}: left {found:?} right {of_first:?}")),
        );
    }
    *now.lock().unwrap() = chat(&[vec![said("msg_of_other")], twelve(20), vec![ours(0)]]);
    let found = engine.probe_command(&submission(), &sent);
    wrong.extend((found != unknown).then(|| format!("only the other one's: left {found:?} right {unknown:?}")));
    // Both went out after the user took back the last ones it had, and nobody knows whose the one that is there is.
    *now.lock().unwrap() = chat(&[twelve(0)]);
    let mut sent = engine.before_command(&submission(), "review").unwrap();
    let other = SentCommand { messages: BTreeSet::new(), ..sent.clone() };
    sent.others.insert(MessageId::new("msg_other").unwrap(), other);
    *now.lock().unwrap() = chat(&[vec![said("msg_of_one")], some(0..6)]);
    let found = engine.probe_command(&submission(), &sent);
    wrong.extend((found != unknown).then(|| format!("of one of two: left {found:?} right {unknown:?}")));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Another window runs a command in a chat where an earlier one was only written down when the application ended. What
/// that leaves is no sign of the earlier one, whose outcome stays unknown: also after one more restart.
#[test]
fn a_command_is_not_known_by_what_another_one_left() {
    use codepuppy_contracts::entities::WindowId;
    use codepuppy_contracts::ports::SequentialIdMint;
    use codepuppy_session::{
        Command, DraftKey, Looked, OutgoingStep, PreparedPrompt, PromptOrigin, QueuedProbe, SessionService,
        UnsentTexts, probe_outgoing, send_prepared, send_what_did_not_arrive,
    };

    for other in ["/my_docs:ask", "/review"] {
        let chat = Arc::new(Mutex::new(ChatNow { messages: vec![said("msg_0a")], ..ChatNow::default() }));
        let server = chat_server(&chat);
        let engine = external(&server);
        let (ids, on) = (SequentialIdMint::default(), EngineGeneration::new(4));
        let press = |sessions: &mut SessionService, window: u64, text: &str| {
            let (window, workspace) = (WindowId::new(window), WorkspaceId::new("ws_1").unwrap());
            let key = DraftKey { window, workspace, session: submission().session_id };
            sessions.apply(Command::EditDraft { key: key.clone(), text: text.to_owned() }).unwrap();
            let folder = submission().directory;
            let waits = sessions.prepare_prompt_submission(&key, folder, PromptOrigin::Composer, &ids).unwrap();
            waits.submission().message_id.clone()
        };
        let hands_over = |sessions: &mut SessionService, id: &MessageId| {
            sessions.begin_outgoing_step(&OutgoingStep::Save { id: id.clone(), for_engine: Some(on) });
            sessions.settle_outgoing_save(id, Some(on), true, 0);
            sessions.begin_outgoing_step(&OutgoingStep::Send { id: id.clone(), engine: on });
            let waits: PreparedPrompt = sessions.snapshot().prepared(id).unwrap();
            let send =
                |sent: &PromptSubmissionSnapshot, looked: Option<Looked<'_>>| send_prepared(&*engine, sent, looked);
            let receipt = send_what_did_not_arrive(&*engine, &waits, send);
            sessions.end_outgoing_send(id, Some(on), receipt, true);
        };
        let restarted = |sessions: &SessionService| {
            let texts = UnsentTexts::decode(&sessions.snapshot().unsent.encode()).unwrap();
            let mut sessions = SessionService::new();
            sessions.apply(Command::UnsentRead { texts }).unwrap();
            sessions
        };
        let found = |sessions: &SessionService, id: &MessageId| {
            probe_outgoing(&*engine, &sessions.snapshot().prepared(id).unwrap())
        };

        // What the chat has is written down, and then the application ends.
        let mut sessions = SessionService::new();
        let first = press(&mut sessions, 1, "/review");
        hands_over(&mut sessions, &first);
        assert_eq!(chat.lock().unwrap().ran, 0);
        let mut sessions = restarted(&sessions);
        assert_eq!(found(&sessions, &first), QueuedProbe::Absent, "{other}: nothing is left yet");

        let second = press(&mut sessions, 2, other);
        hands_over(&mut sessions, &second);
        chat.lock().unwrap().leaves = vec![said("msg_0b")];
        hands_over(&mut sessions, &second);
        assert_eq!(chat.lock().unwrap().ran, 1);
        assert!(sessions.snapshot().is_admitted(&second), "it is known by what it left");
        assert_eq!(found(&sessions, &first), QueuedProbe::StillUnknown, "{other}");
        assert_eq!(found(&restarted(&sessions), &first), QueuedProbe::StillUnknown, "{other}: after a restart");

        // A notice that names it is of the earlier one, unless the other one has the same name.
        let notice = json!({ "id": "msg_0c", "type": "synthetic", "metadata": { "source": "review" } });
        chat.lock().unwrap().messages.insert(0, notice);
        let is_named = if other == "/review" { QueuedProbe::StillUnknown } else { QueuedProbe::Delivered };
        assert_eq!(found(&sessions, &first), is_named, "{other}: a notice");
    }
}

/// An engine that cannot say what a folder has says something else than that there is nothing of the name: only
/// then the text is a message.
#[test]
fn a_call_is_no_text_while_the_engine_does_not_say_what_there_is() {
    use codepuppy_session::send_prepared;

    let sent = PromptSubmissionSnapshot { text: String::from("/nothing here"), ..submission() };
    let prompts = |server: &LoopbackServer| count(server, "POST /api/session/ses_1/prompt");
    for failing in ["/api/command", "/api/skill"] {
        let server = LoopbackServer::start(move |request| {
            if request.target.starts_with(failing) { error(500, "UnknownError") } else { folder(request) }
        });
        let engine = external(&server);
        assert_eq!(engine.called(&sent.directory, "nothing", None), Err(CallsUnread), "{failing}");
        let receipt = send_prepared(&*engine, &sent, None);
        assert_eq!((receipt.held_back, prompts(&server)), (Some(HeldBack::CommandUnread), 0));
    }
    let server = LoopbackServer::start(folder);
    let engine = external(&server);
    assert_eq!(engine.called(&sent.directory, "nothing", None), Ok(None));
    assert_eq!(send_prepared(&*engine, &sent, None).admission, PromptAdmission::Admitted);
    assert_eq!(prompts(&server), 1);
}

// ── a chat as a whole ───────────────────────────────────────────────────────────────────────

/// Bodies as the engine of this repository answers them (`packages/schema/src/session-context-usage.ts` and
/// `packages/protocol/src/groups/session.ts`).
#[test]
fn a_chat_says_how_full_it_is_and_gives_all_of_it_out() {
    use codepuppy_session::record::{ContextGroups, ContextUsage, RecordEntry, RecordPart, SourceKind};

    let info = json!({ "id": "ses_1", "title": "Plans", "time": { "created": 1_000, "updated": 9_000 } });
    let messages = json!([
        { "id": "msg_1", "type": "user", "text": "read it", "time": { "created": 1_000 } },
        { "id": "msg_2", "type": "assistant", "tokens": { "input": 90, "output": 7, "reasoning": 0,
            "cache": { "read": 3, "write": 0 } }, "content": [
            { "type": "reasoning", "text": "hm" },
            { "type": "tool", "id": "call_1", "name": "read", "state": { "status": "completed" } },
            { "type": "text", "text": "done" },
        ] },
        { "id": "msg_3", "type": "idle", "outcome": "success" },
    ]);
    let export = json!({ "info": info, "messages": messages });
    let server = LoopbackServer::start(move |request| match request.target.split('?').next().unwrap() {
        "/api/experimental/session/ses_1/context/usage" => ok(json!({
            "window": { "measured": 1_000, "limit": 8_000, "lastOutput": 7, "lastReasoning": 0 },
            "buckets": [
                { "id": "baseline", "tokens": 400, "count": 1, "items": [] },
                { "id": "skills", "tokens": 50, "count": 1, "items": [{ "id": "a", "label": "pdf", "tokens": 50 }] },
                { "id": "files", "tokens": 100, "count": 1, "items": [] },
            ],
        })),
        "/api/mcp" => ok(json!([
            { "name": "docs", "status": { "status": "connected" } },
            { "name": "off", "status": { "status": "disabled" } },
            { "name": "codepuppy-video", "status": { "status": "connected" } },
        ])),
        "/api/experimental/session/ses_1/export" => ok(export.clone()),
        _ => error(404, "SessionNotFoundError"),
    });
    let engine = external(&server);
    let (chat, directory) = (SessionId::new("ses_1").unwrap(), CanonicalDirectory::new("/work/repo").unwrap());
    let usage = ContextUsage::of(engine.context_of(&chat, &directory).unwrap(), "");
    let groups = ContextGroups { rules: 400, skills: 50, conversation: 450, files: 100 };
    assert_eq!((usage.used, usage.window, usage.groups), (1_000, Some(8_000), groups));
    let sources: Vec<_> = usage.sources.iter().map(|source| (source.kind, source.name.as_str())).collect();
    assert_eq!(sources, [(SourceKind::Skill, "pdf"), (SourceKind::Connector, "docs")]);

    let (record, document) = engine.chat_record(&chat).unwrap();
    let answer = vec![RecordPart::Tool(String::from("read")), RecordPart::Text(String::from("done"))];
    let entries =
        [RecordEntry::User(String::from("read it")), RecordEntry::Answer { parts: answer, input: 90, output: 7 }];
    assert_eq!((record.title.as_str(), record.entries.as_slice()), ("Plans", entries.as_slice()));
    assert_eq!((record.started_at.epoch_millis(), record.updated_at.epoch_millis()), (1_000, 9_000));
    let document: Value = serde_json::from_str(&document).unwrap();
    assert_eq!((&document["session"], &document["messages"]), (&info, &messages));
    let gone = SessionId::new("ses_2").unwrap();
    assert_eq!(engine.chat_record(&gone), Err(EngineReadError::SessionNotFound));
}

/// A file that was sent by its path is there as the engine took it in, whatever became of the file since
/// (`FileAttachment` of `packages/schema/src/session-message.ts`).
#[test]
fn a_file_that_went_out_is_given_back_as_it_was_sent() {
    let files = json!([
        { "data": "aGk=", "mime": "text/plain", "source": { "type": "uri", "uri": "file:///work/a.txt" } },
        { "data": "cGljdHVyZQ==", "mime": "image/png", "source": { "type": "uri", "uri": "file:///work/b.png" } },
        { "data": "", "mime": "image/png", "source": { "type": "uri", "uri": "file:///work/c.png" } },
    ]);
    let stored = json!({ "id": "msg_1", "type": "user", "text": "look", "files": files });
    let server = LoopbackServer::start(move |request| match request.target.as_str() {
        "/api/session/ses_1/message/msg_1" => ok(stored.clone()),
        "/api/session/ses_1/message/msg_2" => error(404, "MessageNotFoundError"),
        _ => error(404, "SessionNotFoundError"),
    });
    let engine = external(&server);
    let sent = |session: &str, message: &str, part: &str, limit| {
        let file = StoredFile::Sent(PartId::new(part).unwrap());
        engine.stored_file(&SessionId::new(session).unwrap(), &MessageId::new(message).unwrap(), &file, limit)
    };
    assert_eq!(sent("ses_1", "msg_1", "msg_1:file:1", 7), Ok(Some(b"picture".to_vec())));
    assert_eq!(sent("ses_1", "msg_1", "msg_1:file:1", 6), Ok(None), "it is larger");
    for part in ["msg_1:file:2", "msg_1:file:3", "msg_1:text:0", "msg_0:file:1"] {
        assert_eq!(sent("ses_1", "msg_1", part, 100), Ok(None), "{part}");
    }
    assert_eq!(sent("ses_1", "msg_2", "msg_2:file:0", 100), Err(EngineReadError::Refused));
    assert_eq!(sent("ses_2", "msg_1", "msg_1:file:0", 100), Err(EngineReadError::SessionNotFound));
}

/// The shapes are those of `ToolFileContent` in `packages/schema/src/tool.ts`, which `read.ts` answers a picture with.
#[test]
fn a_file_a_call_gave_is_there_as_the_call_gave_it() {
    let content = json!([
        { "type": "text", "text": "Image read successfully: b.png [image/png]" },
        { "type": "file", "uri": "data:image/png;base64,cGljdHVyZQ==", "mime": "image/png", "name": "b.png" },
        { "type": "file", "uri": "file:///work/c.png", "mime": "image/png" },
    ]);
    let call = json!({ "type": "tool", "id": "call_1", "name": "read", "state": { "content": content } });
    let stored = json!({ "id": "msg_1", "type": "assistant", "content": [{ "type": "text", "text": "a" }, call] });
    let server = LoopbackServer::start(move |request| match request.target.as_str() {
        "/api/session/ses_1/message/msg_1" => ok(stored.clone()),
        _ => error(404, "SessionNotFoundError"),
    });
    let engine = external(&server);
    let given = |session: &str, call: &str, index, limit| {
        let (session, message) = (SessionId::new(session).unwrap(), MessageId::new("msg_1").unwrap());
        let file = StoredFile::Given { call: PartId::new(call).unwrap(), index };
        engine.stored_file(&session, &message, &file, limit)
    };
    assert_eq!(given("ses_1", "tool:call_1", 1, 7), Ok(Some(b"picture".to_vec())));
    assert_eq!(given("ses_1", "tool:call_1", 1, 6), Ok(None), "it is larger");
    for (call, index) in [("tool:call_1", 0), ("tool:call_1", 2), ("tool:call_1", 3), ("tool:call_2", 1)] {
        assert_eq!(given("ses_1", call, index, 100), Ok(None), "{call} {index}");
    }
    assert_eq!(given("ses_2", "tool:call_1", 1, 100), Err(EngineReadError::SessionNotFound));
}

/// Whoever attached a document is told when nobody can read it here.
#[test]
fn an_engine_says_where_the_readers_of_files_stand() {
    use codepuppy_session::timeline::ReaderState::{Gone, Runs, Starts};

    let server = LoopbackServer::start(|_| {
        ok(json!([
            { "name": "codepuppy-word", "status": { "status": "connected" } },
            { "name": "codepuppy-excel", "status": { "status": "pending" } },
            { "name": "codepuppy-powerpoint", "status": { "status": "failed", "error": "exited" } },
            { "name": "codepuppy-video", "status": { "status": "disabled" } },
            { "name": "docs", "status": { "status": "connected" } },
        ]))
    });
    let listed = external(&server).connectors(&CanonicalDirectory::new("/work/repo").unwrap()).unwrap();
    let expected = [
        ("codepuppy-excel", Starts),
        ("codepuppy-pdf", Gone),
        ("codepuppy-powerpoint", Gone),
        ("codepuppy-video", Gone),
        ("codepuppy-word", Runs),
    ];
    assert_eq!(crate::reader_states(&listed), BTreeMap::from(expected));
    let without = listed.into_iter().filter(|(name, _)| name == "docs").collect();
    assert_eq!(crate::reader_states(&without), BTreeMap::new(), "it is still opening the folder");
}

// ── what an engine that is gone left ────────────────────────────────────────────────────────

/// `ses_1` as a later engine has it.
#[derive(Default)]
struct LeftChat {
    /// What it lists as running of its background work.
    work: Vec<Value>,
    /// Its last turn has no end, and two of its calls were at work. The next turn gives them up.
    is_open: bool,
    is_active: bool,
    takes_no_note: bool,
    inbox: Vec<Value>,
    notes: Vec<Value>,
    /// What it does not say now: a part of the address of the reads that fail.
    does_not_say: Option<&'static str>,
    /// How much was said since in later turns.
    said_since: usize,
}

fn left_chat(chat: &Arc<Mutex<LeftChat>>) -> LoopbackServer {
    let chat = Arc::clone(chat);
    LoopbackServer::start(move |request| {
        let mut chat = chat.lock().unwrap();
        let line = request.line();
        match line.split('?').next().unwrap() {
            asked if chat.does_not_say.is_some_and(|what| asked.starts_with("GET ") && asked.ends_with(what)) => {
                error(503, "ServiceUnavailableError")
            }
            "GET /api/session/ses_1" => {
                let time = if chat.is_open { json!({ "busy": 5, "idle": 3 }) } else { json!({ "busy": 5, "idle": 6 }) };
                ok(json!({ "id": "ses_1", "time": time }))
            }
            "GET /api/session/active" => ok(if chat.is_active { json!({ "ses_1": {} }) } else { json!({}) }),
            "GET /api/experimental/job" => ok(chat.work.clone().into()),
            "GET /api/session/ses_1/inbox" => ok(chat.inbox.clone().into()),
            "GET /api/session/ses_1/message" => {
                let call = |id: &str, name: &str, status: &str| json!({ "type": "tool", "id": id, "name": name, "state": { "status": status, "input": {} } });
                let ended = [call("call_0", "read", "completed"), call("call_1", "edit", "streaming")];
                let begun = [call("call_2", "shell", "running"), call("call_3", "write", "running")];
                // As the next turn leaves them (`settleStaleToolCalls`, `packages/core/src/session/runner/llm.ts`).
                let given_up = begun.clone().map(|mut call| {
                    let said = format!("Tool execution interrupted: {}", call["name"].as_str().unwrap());
                    call["state"] =
                        json!({ "status": "error", "input": {}, "error": { "type": "aborted", "message": said } });
                    call["time"] = json!({ "created": 6, "ran": 6, "completed": 100 });
                    call
                });
                let now = if chat.is_open { begun } else { given_up.clone() };
                let calls: Vec<Value> = ended.into_iter().chain(now).collect();
                let answer = |id: &str, at: usize, calls: &[Value]| json!({ "id": id, "type": "assistant", "time": { "created": at }, "content": calls });
                let since = (0..chat.said_since).rev().map(|at| answer(&format!("msg_b{at}"), 100 + at, &[]));
                // One of a turn before, of which the chat heard then.
                let before = (chat.said_since > 0).then(|| answer("msg_a0", 2, &given_up));
                let said: Vec<_> = since.chain([answer("msg_a1", 6, &calls)]).chain(before).collect();
                let from = line.split("cursor=").nth(1).map_or(0, |cursor| cursor.parse::<usize>().unwrap());
                let next = (from + 20 < said.len()).then(|| (from + 20).to_string());
                let page: Vec<_> = said.into_iter().skip(from).take(20).collect();
                Reply::Json(200, json!({ "data": page, "cursor": { "next": next } }))
            }
            "POST /api/session/ses_1/synthetic" if chat.takes_no_note => error(500, "UnknownError"),
            "POST /api/session/ses_1/synthetic" => {
                let note = request.json();
                // One it has is the same one.
                if !chat.notes.iter().any(|known| known["id"] == note["id"]) {
                    chat.inbox.push(json!({ "id": note["id"], "type": "synthetic" }));
                    chat.notes.push(note.clone());
                }
                ok(note)
            }
            "POST /api/session/ses_1/prompt" => admitted(request),
            _ => no_content(),
        }
    })
}

/// As the engine lists them (`packages/schema/src/job.ts`).
fn left_command(persistent: bool) -> Value {
    json!({ "kind": "shell", "id": "sh_1", "sessionID": "ses_1", "status": "running", "time": { "started": 7 },
        "shellID": "sh_1", "command": "bun run build", "persistent": persistent })
}

fn left_subagent() -> Value {
    json!({ "kind": "subagent", "id": "ses_2", "sessionID": "ses_1", "status": "running", "time": { "started": 8 },
        "childSessionID": "ses_2", "agent": "general", "description": "look around" })
}

/// How the prompt that was sent last goes out, and what was written before it.
fn sent_last(server: &LoopbackServer) -> (Value, Vec<String>) {
    let requests = server.requests();
    let prompt = requests.iter().rfind(|request| request.target.ends_with("/prompt")).unwrap().json();
    let writes = requests.iter().map(Request::line).filter(|line| !line.starts_with("GET ")).collect();
    (prompt["delivery"].clone(), writes)
}

/// The model was told to wait for what runs in the background and not to ask, and hears of a call that was cut off only
/// that it was interrupted. With the next message, in one go, it hears that nobody knows what became of either.
#[test]
fn what_an_engine_left_is_told_with_the_next_message() {
    let left = LeftChat { work: vec![left_command(false), left_subagent()], is_open: true, ..LeftChat::default() };
    let chat = Arc::new(Mutex::new(left));
    let server = left_chat(&chat);
    let engine = external(&server);
    engine.look_for_left_work(UtcTimestamp::from_epoch_millis(1_000));
    let note = "POST /api/session/ses_1/synthetic";
    let prompt = "POST /api/session/ses_1/prompt";
    assert_eq!(engine.submit(&submission()), PromptAdmission::Admitted);
    let (delivery, writes) = sent_last(&server);
    assert_eq!((delivery, writes), (json!("steer"), [note, note, note, prompt].map(str::to_owned).to_vec()));

    let notes = chat.lock().unwrap().notes.clone();
    let ids: Vec<_> = notes.iter().map(|note| note["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["msg_left_7_sh_1", "msg_left_8_ses_2", "msg_left_a1"]);
    let says = |at: usize, words: &[&str]| {
        let said = notes[at]["text"].as_str().unwrap();
        words.iter().for_each(|word| assert!(said.contains(word), "{word} is not in {said}"));
    };
    says(0, &["<background-result kind=\"shell\" id=\"sh_1\" state=\"unknown\">", "nobody knows what became of it"]);
    says(1, &["kind=\"subagent\" sessionID=\"ses_2\" state=\"unknown\"", "call subagent again with this sessionID"]);
    says(2, &["ran: shell, write.", "nobody knows what became of them"]);
    for note in &notes {
        // None of them asks the model anything by itself, and the page shows none.
        assert_eq!((&note["resume"], note.get("description")), (&json!(false), None));
    }

    // The engine gave them to the model. Asked once more it has them already, and then nobody asks again.
    (chat.lock().unwrap().inbox, chat.lock().unwrap().is_open) = (Vec::new(), false);
    for told_again in [2, 0] {
        let before = count(&server, note);
        assert_eq!(engine.submit(&submission()), PromptAdmission::Admitted);
        assert_eq!((sent_last(&server).0, count(&server, note) - before), (json!("queue"), told_again));
    }
    assert_eq!(chat.lock().unwrap().notes.len(), 3);
}

/// An engine that does not list its work as it starts is asked again by whoever wants to know. What it dates before
/// its start was left all the same, and what it began itself since was not.
#[test]
fn what_was_left_is_told_from_what_runs_also_when_it_is_listed_late() {
    use codepuppy_session::timeline::HistoryExecution;
    let mut begun_here = left_subagent();
    (begun_here["id"], begun_here["childSessionID"], begun_here["time"]["started"]) =
        (json!("ses_9"), json!("ses_9"), json!(5_000));
    let work = vec![left_subagent(), begun_here];
    let left = LeftChat { work, does_not_say: Some("/job"), ..LeftChat::default() };
    let chat = Arc::new(Mutex::new(left));
    let server = left_chat(&chat);
    let engine = external(&server);
    engine.look_for_left_work(UtcTimestamp::from_epoch_millis(1_000));
    let session = SessionId::new("ses_1").unwrap();
    let execution = || engine.fetch_history_snapshot(&session).unwrap().execution;
    let unread = execution();
    chat.lock().unwrap().does_not_say = None;
    let read = execution();
    let background = crate::connection::history::read_background(&engine.handle, &session).unwrap();
    assert_eq!(engine.submit(&submission()), PromptAdmission::Admitted);
    let told: Vec<_> = chat.lock().unwrap().notes.iter().map(|note| note["id"].as_str().unwrap().to_owned()).collect();
    assert_eq!(
        (unread == HistoryExecution::Idle, read, (background.runs, background.is_cut_off), told),
        (false, HistoryExecution::CutOff, (true, true), vec![String::from("msg_left_8_ses_2")])
    );
}

/// The message of the user goes out whatever the chat could be told. The turn it begins gives up what the last one left,
/// and then nothing says any more that there is something to tell: the chat is owed it until it hears it, however much
/// was said since.
#[test]
fn what_a_chat_could_not_be_told_is_told_with_a_later_message() {
    for (name, takes_no_note, does_not_say) in [
        ("no note is taken", true, None),
        ("what was said is unread", false, Some("/message")),
        ("whether it runs is unread", false, Some("/active")),
    ] {
        let left =
            LeftChat { work: vec![left_subagent()], is_open: true, takes_no_note, does_not_say, ..LeftChat::default() };
        let chat = Arc::new(Mutex::new(left));
        let server = left_chat(&chat);
        let engine = external(&server);
        engine.look_for_left_work(UtcTimestamp::from_epoch_millis(1_000));
        assert_eq!(engine.submit(&submission()), PromptAdmission::Admitted, "{name}");
        assert_eq!((sent_last(&server).0, chat.lock().unwrap().notes.len()), (json!("queue"), 0), "{name}");
        {
            let mut chat = chat.lock().unwrap();
            (chat.takes_no_note, chat.does_not_say, chat.is_open, chat.said_since) = (false, None, false, 30);
        }
        assert_eq!(engine.submit(&submission()), PromptAdmission::Admitted, "{name}");
        let told: Vec<_> =
            chat.lock().unwrap().notes.iter().map(|note| note["id"].as_str().unwrap().to_owned()).collect();
        assert_eq!(
            (sent_last(&server).0, told.as_slice()),
            (json!("steer"), ["msg_left_8_ses_2", "msg_left_a1"].map(str::to_owned).as_slice()),
            "{name}"
        );
    }
}

/// What the user sent before goes out first, so it is what the notes go along with. A chat that works hears nothing
/// now, and an engine that takes no note still gets the message.
#[test]
fn a_note_on_what_was_left_neither_overtakes_nor_holds_back_a_message() {
    let sends = |chat: LeftChat| {
        let server = left_chat(&Arc::new(Mutex::new(chat)));
        let engine = external(&server);
        engine.look_for_left_work(UtcTimestamp::from_epoch_millis(1_000));
        assert_eq!(engine.submit(&submission()), PromptAdmission::Admitted);
        sent_last(&server)
    };
    let (note, prompt) = ("POST /api/session/ses_1/synthetic", "POST /api/session/ses_1/prompt");
    let work = || vec![left_subagent()];
    let inbox = ["msg_b", "msg_c"].map(|id| json!({ "id": id, "type": "user", "delivery": "queue" })).to_vec();
    let steers = "PATCH /api/session/ses_1/inbox/msg_b";
    for (name, chat, delivery, writes) in [
        ("nothing was left", LeftChat::default(), "queue", vec![prompt]),
        ("alone", LeftChat { work: work(), ..LeftChat::default() }, "steer", vec![note, prompt]),
        ("behind others", LeftChat { work: work(), inbox, ..LeftChat::default() }, "queue", vec![note, steers, prompt]),
        ("at work", LeftChat { work: work(), is_active: true, ..LeftChat::default() }, "queue", vec![prompt]),
        ("a turn that runs", LeftChat { is_open: true, is_active: true, ..LeftChat::default() }, "queue", vec![prompt]),
        ("no note", LeftChat { work: work(), takes_no_note: true, ..LeftChat::default() }, "queue", vec![note, prompt]),
    ] {
        let expected: Vec<String> = writes.into_iter().map(str::to_owned).collect();
        assert_eq!(sends(chat), (json!(delivery), expected), "{name}");
    }
}

/// A message that waited goes on in the chat of an engine that is gone: by itself, sent at once, or behind the sum the
/// user has made of the chat. It goes to the model in one go with what became of the work, like any other one. A sum
/// is no message: with none waiting nothing asks the model, and the next one tells it, though nothing in the chat says
/// any more that a turn was cut off.
#[test]
fn whatever_goes_on_first_in_a_chat_an_engine_left_tells_what_became_of_its_work() {
    let (note, end) = ("POST /api/session/ses_1/synthetic", "POST /api/session/ses_1/interrupt?resume=true");
    let (sum, prompt) = ("POST /api/session/ses_1/compact", "POST /api/session/ses_1/prompt");
    let steers = |id: &str| format!("PATCH /api/session/ses_1/inbox/{id}");
    let waits = |ids: &[&str]| -> Vec<Value> {
        ids.iter().map(|id| json!({ "id": id, "type": "user", "delivery": "queue" })).collect()
    };
    let left = |waiting: &[&str], is_active: bool| {
        let (work, inbox) = (vec![left_subagent()], waits(waiting));
        let chat = LeftChat { work, inbox, is_open: true, is_active, ..LeftChat::default() };
        let chat = Arc::new(Mutex::new(chat));
        let server = left_chat(&chat);
        let engine = external(&server);
        engine.look_for_left_work(UtcTimestamp::from_epoch_millis(1_000));
        (chat, server, engine)
    };
    let (session, directory) = (SessionId::new("ses_1").unwrap(), CanonicalDirectory::new("/work/repo").unwrap());
    let compact = EngineControl::Compact { session, directory, tier: None };
    let said = |lines: &[&str]| lines.iter().map(|line| (*line).to_owned()).collect::<Vec<_>>();

    let (_, server, engine) = left(&["msg_0", "msg_1"], false);
    assert_eq!(engine.control(&send_now(None, false)), Ok(()));
    assert_eq!(writes(&server), said(&[note, note, &steers("msg_1")]), "nothing runs that had to be ended");
    let (_, server, engine) = left(&["msg_1"], true);
    assert_eq!(engine.control(&send_now(None, false)), Ok(()));
    assert_eq!(writes(&server), said(&[end, &steers("msg_1")]), "what runs was told as it began");

    let (_, server, engine) = left(&["msg_0", "msg_1"], false);
    assert_eq!(engine.control(&compact), Ok(()));
    assert_eq!(writes(&server), said(&[note, note, sum, &steers("msg_0")]), "the first of them goes out behind it");
    let (chat, server, engine) = left(&[], false);
    assert_eq!(engine.control(&compact), Ok(()));
    assert_eq!(writes(&server), said(&[sum]), "nothing is there that a turn could begin with");
    // The engine worked, so no turn of the chat is open any more.
    chat.lock().unwrap().is_open = false;
    assert_eq!(engine.submit(&submission()), PromptAdmission::Admitted);
    assert_eq!(sent_last(&server), (json!("steer"), said(&[sum, note, note, prompt])));
    let told: Vec<_> = chat.lock().unwrap().notes.iter().map(|note| note["id"].as_str().unwrap().to_owned()).collect();
    assert_eq!(told, ["msg_left_8_ses_2", "msg_left_a1"]);
}

/// A chat that waits for what will not come says that it was cut off, until it was told. What the user goes on using
/// is waited for by nobody.
#[test]
fn a_chat_that_waits_for_work_of_an_engine_that_is_gone_was_cut_off() {
    use codepuppy_session::timeline::HistoryExecution;
    let execution = |work: Value, told: Option<&'static str>, begun_here: bool| {
        let messages: Vec<Value> =
            told.map(|id| json!({ "id": id, "type": "synthetic", "text": "x" })).into_iter().collect();
        let server = LoopbackServer::start(move |request| match request.target.split('?').next().unwrap() {
            "/api/experimental/job" if begun_here => ok(json!([])),
            "/api/experimental/job" => ok(json!([work])),
            "/api/session/ses_1/message" => Reply::Json(200, json!({ "data": messages, "cursor": {} })),
            "/api/session/ses_1/inbox" => ok(json!([])),
            "/api/session/ses_1" => ok(json!({ "id": "ses_1", "time": { "busy": 5, "idle": 6 } })),
            _ => ok(json!({})),
        });
        let engine = external(&server);
        engine.look_for_left_work(UtcTimestamp::from_epoch_millis(1_000));
        engine.fetch_history_snapshot(&SessionId::new("ses_1").unwrap()).unwrap().execution
    };
    assert_eq!(execution(left_subagent(), None, false), HistoryExecution::CutOff);
    assert_eq!(execution(left_command(false), None, false), HistoryExecution::CutOff);
    assert_eq!(execution(left_subagent(), Some("msg_left_8_ses_2"), false), HistoryExecution::Idle, "it was told");
    assert_eq!(
        execution(left_subagent(), Some("msg_left_4_ses_2"), false),
        HistoryExecution::CutOff,
        "of another time"
    );
    assert_eq!(execution(left_command(true), None, false), HistoryExecution::Idle, "the user goes on using it");
    assert_eq!(execution(left_subagent(), None, true), HistoryExecution::Idle, "this engine runs it");
    let mut of_another = left_subagent();
    of_another["sessionID"] = json!("ses_3");
    assert_eq!(execution(of_another, None, false), HistoryExecution::Idle, "another chat waits for it");
}

#[test]
fn shell_runs_treats_404_errors_and_foreign_sessions_as_unknown_and_terminal_status_as_over() {
    let server = LoopbackServer::start(|request| match request.target.as_str() {
        "/api/shell/sh_1?location%5Bdirectory%5D=%2Fdefault" | "/api/shell/sh_1?location[directory]=/default" => {
            error(404, "not found")
        }
        "/api/shell/sh_1?location%5Bdirectory%5D=%2Fbroken" | "/api/shell/sh_1?location[directory]=/broken" => {
            error(500, "internal")
        }
        "/api/shell/sh_foreign?location%5Bdirectory%5D=%2Fproject"
        | "/api/shell/sh_foreign?location[directory]=/project" => {
            ok(json!({ "id": "sh_foreign", "status": "running", "metadata": { "sessionID": "ses_other" } }))
        }
        "/api/shell/sh_1?location%5Bdirectory%5D=%2Fproject" | "/api/shell/sh_1?location[directory]=/project" => {
            ok(json!({ "id": "sh_1", "status": "running", "metadata": { "sessionID": "ses_1" } }))
        }
        "/api/shell/sh_done?location%5Bdirectory%5D=%2Fproject" | "/api/shell/sh_done?location[directory]=/project" => {
            ok(json!({ "id": "sh_done", "status": "exited", "metadata": { "sessionID": "ses_1" } }))
        }
        other => panic!("unexpected shell query: {other}"),
    });
    let engine = external(&server);
    let ses = SessionId::new("ses_1").unwrap();
    let dir = |path: &str| CanonicalDirectory::new(path).unwrap();

    assert_eq!(engine.shell_runs(&ses, &dir("/default"), "sh_1"), None, "404 at wrong location is unknown, not over");
    assert_eq!(engine.shell_runs(&ses, &dir("/broken"), "sh_1"), None, "500 error is unknown, not over");
    assert_eq!(engine.shell_runs(&ses, &dir("/project"), "sh_foreign"), None, "other session shell is unknown");
    assert_eq!(engine.shell_runs(&ses, &dir("/project"), "sh_1"), Some(true), "running at owner location");
    assert_eq!(engine.shell_runs(&ses, &dir("/project"), "sh_done"), Some(false), "terminal status at owner is over");
}
