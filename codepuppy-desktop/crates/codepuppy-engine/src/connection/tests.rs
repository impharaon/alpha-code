use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Instant;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_permissions::tool_policy::ToolPolicyState;
use codepuppy_session::timeline::{EventSeq, HistoryExecution, HistoryPart, PartPayload, SessionTimeline};
use codepuppy_session::tool_display::{ToolCallStatus, TrustedToolBindings};
use codepuppy_session::{ExecutionStatus, Helper, ListedProject};
use codepuppy_workspace::{ChatWrites, GitChangeKind, ToolWrite, WriteKind};
use serde_json::{Value, json};

use super::*;
use crate::client::NotSentReason;
use crate::sse::EngineLiveNotification;
use crate::test_support::{LoopbackServer, Reply, error};

const SOON: Duration = Duration::from_secs(30);

fn identity(url: &str, owner: ServerOwner, generation: u64) -> ConnectionIdentity {
    ConnectionIdentity {
        key: ServerConnectionKey {
            endpoint: ServerEndpoint::new(url).unwrap(),
            owner,
            generation: EngineGeneration::new(generation),
        },
        account_epoch: AccountEpoch::new(1),
        purpose: EnginePurpose::Interactive,
    }
}

pub(super) fn external(server: &LoopbackServer, generation: u64) -> ConnectionSpec {
    ConnectionSpec::new(identity(&server.url(), ServerOwner::External, generation), None)
}

fn session(id: &str) -> SessionId {
    SessionId::new(id).unwrap()
}

fn closed<T: std::fmt::Debug>(result: Result<T, EngineReadError>) {
    let refused = ExchangeFailure::NotSent(NotSentReason::Closed);
    assert!(matches!(&result, Err(EngineReadError::Unavailable(failure)) if *failure == refused), "{result:?}");
}

/// A server whose every stream stays open and silent after its first event.
fn open_streams() -> LoopbackServer {
    let feeds = Mutex::new(Vec::new());
    LoopbackServer::start(move |request| {
        if request.target != "/api/event" {
            return Reply::Json(200, json!({ "data": {} }));
        }
        let (feed, events) = mpsc::channel();
        feed.send(String::from("data: {\"id\":\"evt_1\",\"type\":\"server.connected\",\"data\":{}}\n\n")).unwrap();
        lock(&feeds).push(feed);
        Reply::Events(events)
    })
}

#[test]
fn consumers_of_one_engine_share_a_connection_and_its_stream() {
    let server = open_streams();
    let connections = EngineConnections::new();
    let handles: Vec<_> = (0..4).map(|_| connections.open(external(&server, 1)).unwrap()).collect();
    let streams: Vec<_> = handles.iter().map(EngineConnectionHandle::subscribe).collect();
    for stream in &streams {
        assert_eq!(stream.recv_timeout(SOON), Some(EngineLiveNotification::Connected));
    }
    assert_eq!((connections.len(), server.lines().len()), (1, 1));
}

#[test]
fn a_newer_generation_or_account_replaces_a_connection_and_an_older_one_cannot_return() {
    let server = open_streams();
    let connections = EngineConnections::new();
    let first = connections.open(external(&server, 2)).unwrap();
    let stream = first.subscribe();
    assert_eq!(stream.recv_timeout(SOON), Some(EngineLiveNotification::Connected));

    let second = connections.open(external(&server, 3)).unwrap();
    assert_eq!((first.phase(), second.phase()), (ConnectionPhase::Retired, ConnectionPhase::Open));
    let reason = crate::sse::SubscriptionEnd::Stopped;
    assert_eq!(stream.recv_timeout(SOON), Some(EngineLiveNotification::Closed { reason }));
    let before = server.lines().len();
    closed(first.fetch_history_snapshot(&session("ses_1")));
    assert_eq!(server.lines().len(), before, "refused before anything was sent");
    assert_eq!(connections.open(external(&server, 2)).err(), Some(OpenError::Retired));

    let mut switched = external(&server, 3);
    switched.identity.account_epoch = AccountEpoch::new(2);
    let third = connections.open(switched).unwrap();
    assert_eq!((second.phase(), third.phase()), (ConnectionPhase::Retired, ConnectionPhase::Open));
    assert_eq!(connections.open(external(&server, 4)).err(), Some(OpenError::Retired), "the old account");
    assert_eq!(connections.len(), 1);

    connections.disconnect(&third, Duration::ZERO);
    let mut again = external(&server, 3);
    again.identity.account_epoch = AccountEpoch::new(2);
    assert_eq!(connections.open(again).err(), Some(OpenError::Retired), "ended for good");
}

#[test]
fn switching_endpoints_retires_the_old_handle_only_for_a_usable_new_one() {
    let (old, new) = (open_streams(), open_streams());
    let connections = EngineConnections::new();
    let from = connections.open(external(&old, 1)).unwrap();
    let mut broken = external(&new, 2);
    broken.identity.key.endpoint = ServerEndpoint::new("ftp://nowhere").unwrap();
    let refused = connections.switch(&from, broken, Duration::ZERO).err();
    assert_eq!(refused, Some(OpenError::Endpoint(EndpointError::Scheme)));
    assert_eq!(from.phase(), ConnectionPhase::Open);

    let to = connections.switch(&from, external(&new, 2), Duration::ZERO).unwrap();
    assert_eq!((from.phase(), to.phase()), (ConnectionPhase::Retired, ConnectionPhase::Open));
    closed(from.fetch_history_snapshot(&session("ses_1")));
    assert!(old.lines().is_empty() && connections.len() == 1);
}

#[test]
fn a_managed_engine_is_only_reached_on_this_machine() {
    let connections = EngineConnections::new();
    let remote = identity("http://10.0.0.8:4096", ServerOwner::Managed, 1);
    let spec = ConnectionSpec::new(remote, Some(Redacted::new(String::from("local"))));
    assert!(!format!("{spec:?}").contains("local\""), "{spec:?}");
    assert_eq!(connections.open(spec).err(), Some(OpenError::ManagedNotLoopback));
}

#[test]
fn disconnecting_from_a_server_sends_it_nothing() {
    let server = open_streams();
    for (owner, authority) in [
        (ServerOwner::External, StopAuthority::DisconnectOnly),
        (ServerOwner::Wsl { distro: String::from("Ubuntu") }, StopAuthority::DisconnectOnly),
        (ServerOwner::Managed, StopAuthority::OwnsProcess),
    ] {
        let connections = EngineConnections::new();
        let handle = connections.open(ConnectionSpec::new(identity(&server.url(), owner, 1), None)).unwrap();
        assert_eq!(handle.subscribe().recv_timeout(SOON), Some(EngineLiveNotification::Connected));
        let started = Instant::now();
        let report = connections.disconnect(&handle, Duration::from_secs(5));
        assert_eq!(report, DisconnectReport { authority, unconfirmed: 0 });
        assert!(started.elapsed() < Duration::from_secs(1), "an open stream does not hold it");
    }
    assert_eq!(server.lines(), ["GET /api/event"; 3]);
    let connections = EngineConnections::new();
    let again = connections.open(external(&server, 2)).unwrap();
    assert_eq!(again.subscribe().recv_timeout(SOON), Some(EngineLiveNotification::Connected), "it still runs");
}

/// A stored session of 450 messages, newest first in pages, with one prompt delivered while the
/// history is read.
fn stored_session(running: bool) -> LoopbackServer {
    let messages: Vec<Value> = (0..450)
        .map(|index| match index % 3 {
            0 => json!({ "id": format!("msg_{index:03}"), "type": "user", "text": format!("prompt {index}") }),
            1 => json!({ "id": format!("msg_{index:03}"), "type": "assistant", "time": { "completed": 1 },
                "content": [{ "type": "text", "text": "ok" }] }),
            _ => json!({ "id": format!("msg_{index:03}"), "type": "idle", "outcome": "succeeded" }),
        })
        .chain([json!({ "id": "msg_900", "type": "user", "text": "delivered meanwhile" })])
        .rev()
        .collect();
    LoopbackServer::start(move |request| {
        let (path, query) = request.target.split_once('?').unwrap_or((&request.target, ""));
        match path {
            "/api/session/active" if running => Reply::Json(200, json!({ "data": { "ses_1": {} } })),
            "/api/session/active" => Reply::Json(200, json!({ "data": {} })),
            "/api/session/ses_1/inbox" => {
                let item = |id: &str, kind: &str, text: &str| json!({ "id": id, "type": kind, "payload": { "text": text }, "delivery": "queue" });
                Reply::Json(
                    200,
                    json!({ "data": [
                    item("msg_900", "user", "delivered meanwhile"), item("msg_901", "user", "still queued"),
                    item("msg_902", "compaction", ""),
                ] }),
                )
            }
            "/api/session/ses_1/message" => {
                assert!(query.starts_with("limit=200"));
                let from = query.split("cursor=").nth(1).map_or(0, |cursor| cursor.parse::<usize>().unwrap());
                assert_eq!(query.contains("order=desc"), from == 0, "a cursor carries its order");
                let page: Vec<_> = messages.iter().skip(from).take(200).collect();
                let next = (from + 200 < messages.len()).then(|| (from + 200).to_string());
                Reply::Json(200, json!({ "data": page, "cursor": { "previous": null, "next": next } }))
            }
            _ => error(404, "SessionNotFoundError"),
        }
    })
}

#[test]
fn a_history_snapshot_holds_every_message_once_with_what_is_queued_and_running() {
    let server = stored_session(true);
    let handle = EngineConnections::new().open(external(&server, 1));
    // The registry ended it when it was dropped: a handle outlives no authority.
    closed(handle.unwrap().fetch_history_snapshot(&session("ses_1")));

    let connections = EngineConnections::new();
    let handle = connections.open(external(&server, 1)).unwrap();
    let snapshot = handle.fetch_history_snapshot(&session("ses_1")).unwrap();
    let ids: Vec<_> = snapshot.messages.iter().map(|message| message.id.as_str()).collect();
    assert_eq!(ids.len(), 301, "300 stored messages and the delivered prompt; idle marks are none");
    assert!(ids.is_sorted() && ids.last() == Some(&"msg_900"));
    let queued: Vec<_> = snapshot.inbox.iter().map(|item| (item.id.as_str(), item.text.as_str())).collect();
    assert_eq!(queued, [("msg_901", "still queued")], "the delivered prompt is a message, not queued as well");
    let turn = codepuppy_contracts::entities::TurnId::new("msg_900").unwrap();
    assert_eq!(snapshot.execution, HistoryExecution::Running { turn_id: Some(turn) });
    assert_eq!((snapshot.generation, snapshot.seq), (EngineGeneration::new(1), EventSeq::new(0)));
    let reads = server.lines();
    let position = |path: &str| reads.iter().position(|line| line.contains(path)).unwrap();
    assert!(position("/inbox") < position("/message"), "{reads:?}");

    assert_eq!(handle.fetch_history_snapshot(&session("ses_gone")), Err(EngineReadError::SessionNotFound));
}

/// What was sent out while the stream was broken is found by what runs, and what one asked by its own name.
#[test]
fn a_session_is_read_with_everybody_it_works_for() {
    let server = LoopbackServer::start(|request| {
        let info = |parent: Option<&str>| {
            let id = request.target.rsplit('/').next().unwrap();
            Reply::Json(200, json!({ "data": { "id": id, "parentID": parent, "title": format!("task of {id}") } }))
        };
        match request.target.as_str() {
            "/api/session/active" => Reply::Json(200, json!({ "data": { "ses_1": {}, "ses_b": {}, "ses_ended": {} } })),
            "/api/session/ses_1" => info(None),
            "/api/session/ses_a" => info(Some("ses_1")),
            "/api/session/ses_b" => info(Some("ses_a")),
            _ => error(404, "SessionNotFoundError"),
        }
    });
    let connections = EngineConnections::new();
    let handle = connections.open(external(&server, 1)).unwrap();
    let helper = |of: &str, works_for: &str| Helper {
        session: session(of),
        works_for: session(works_for),
        title: Some(format!("task of {of}")),
    };
    let line = |of: &str, line: Vec<Helper>, runs| SessionLine { session: session(of), line, runs };
    let (a, b) = (helper("ses_a", "ses_1"), helper("ses_b", "ses_a"));
    let asked = BTreeSet::from([session("ses_a"), session("ses_gone")]);
    let lines = handle.session_lines(&asked).unwrap();
    assert_eq!(
        lines,
        [line("ses_1", vec![], true), line("ses_a", vec![a.clone()], false), line("ses_b", vec![b, a], true),]
    );
}

/// The engine lets subagents work for each other as deep as its configuration says
/// (`experimental.subagent_depth`). Whom the last one works for and what it wrote is no secret at any depth, and a line
/// that leads back to where it began ends there.
#[test]
fn a_line_of_subagents_is_followed_to_its_end_however_long_it_is() {
    const LAST: usize = 40;
    let server = LoopbackServer::start(|request| {
        let path = request.target.split('?').next().unwrap_or_default().trim_start_matches("/api/session/").to_owned();
        let of = |name: &str| name.strip_prefix("ses_").and_then(|at| at.parse::<usize>().ok());
        match (path.as_str(), path.strip_suffix("/message").and_then(of), of(&path)) {
            ("active", ..) => Reply::Json(200, json!({ "data": { format!("ses_{LAST}"): {}, "ses_round": {} } })),
            ("ses_round", ..) => Reply::Json(200, json!({ "data": { "id": "ses_round", "parentID": "ses_round" } })),
            (_, Some(at), _) => {
                let (name, input, metadata) = match at {
                    LAST => ("write", json!({ "path": "/work/report.docx" }), json!({})),
                    _ => ("subagent", json!({}), json!({ "sessionID": format!("ses_{}", at + 1) })),
                };
                let display = json!({
                    "identity": { "source": "builtin", "origin": "", "name": name }, "technicalId": name,
                    "authority": { "kind": "not-asserted" }, "location": { "kind": "local" },
                });
                let mut state = json!({ "status": "completed", "input": input, "metadata": metadata, "content": [] });
                state["metadata"]["codepuppyDisplay"] = display;
                let time = json!({ "created": 1, "ran": 2, "completed": 3 });
                let call = json!({ "type": "tool", "id": "call_1", "name": name, "time": time, "state": state });
                let answer = json!({ "id": format!("msg_{at}"), "type": "assistant", "content": [call] });
                Reply::Json(200, json!({ "data": [answer], "cursor": {} }))
            }
            (id, _, Some(at)) => {
                let parent = (at > 0).then(|| format!("ses_{}", at - 1));
                Reply::Json(200, json!({ "data": { "id": id, "parentID": parent } }))
            }
            _ => error(404, "SessionNotFoundError"),
        }
    });
    let connections = EngineConnections::new();
    let handle = connections.open(external(&server, 1)).unwrap();
    let lines = handle.session_lines(&BTreeSet::new()).unwrap();
    let ends: Vec<_> = lines.iter().map(|one| (one.line.len(), one.line.last().unwrap().works_for.as_str())).collect();
    let found = handle.tool_writes(&session("ses_0")).unwrap();
    assert_eq!(
        (found.sessions.len(), found.sessions.contains(&session("ses_1"))),
        (LAST + 1, true),
        "whom they are of"
    );
    let writes: Vec<_> = found.writes.into_iter().map(|write| write.path).collect();
    assert_eq!((ends, writes), (vec![(LAST, "ses_0"), (1, "ses_round")], vec![String::from("/work/report.docx")]));
}

/// The session says when its last turn began and ended. While it says nothing nobody knows whether that came to its end,
/// and it does not rest like one that did. Whether somebody asked for the turn is no matter.
#[test]
fn a_turn_nobody_can_say_the_end_of_is_not_told_as_one_that_ended() {
    // How often the session does not say how it is, whether it was asked anything, and what is told of it.
    for (name, unread, is_asked, is_cut_off) in [
        ("nobody could say", [true, true], true, false),
        ("the second look found nothing", [false, true], true, false),
        ("nobody asked for it", [false, false], false, true),
    ] {
        let looks = AtomicUsize::new(0);
        let server = LoopbackServer::start(move |request| match request.target.split('?').next().unwrap_or_default() {
            "/api/session/active" => Reply::Json(200, json!({ "data": {} })),
            "/api/session/ses_1/inbox" => Reply::Json(200, json!({ "data": [] })),
            "/api/session/ses_1/message" => {
                let answer =
                    json!({ "id": "msg_2", "type": "assistant", "content": [{ "type": "text", "text": "so" }] });
                let asked = json!({ "id": "msg_1", "type": "user", "text": "wait" });
                let said = if is_asked { json!([answer, asked]) } else { json!([answer]) };
                Reply::Json(200, json!({ "data": said, "cursor": {} }))
            }
            "/api/session/ses_1" if unread[looks.fetch_add(1, Ordering::SeqCst).min(1)] => {
                error(503, "ServiceUnavailableError")
            }
            "/api/session/ses_1" => {
                Reply::Json(200, json!({ "data": { "id": "ses_1", "time": { "busy": 20, "idle": 10 } } }))
            }
            _ => error(404, "SessionNotFoundError"),
        });
        let connections = EngineConnections::new();
        let handle = connections.open(external(&server, 1)).unwrap();
        let snapshot = handle.fetch_history_snapshot(&session("ses_1")).unwrap();
        let told = (snapshot.execution == HistoryExecution::Idle, snapshot.execution == HistoryExecution::CutOff);
        assert_eq!((told, snapshot.messages.is_empty()), ((false, is_cut_off), false), "{name}");
    }
}

/// The session says whether the chat was taken back. While it says nothing the messages are good all the same, and that it
/// was not taken back is not what they say.
#[test]
fn a_history_tells_that_a_chat_was_not_taken_back_from_not_knowing() {
    use codepuppy_session::timeline::HistoryCheckpoint::{Before, End};

    let staged = json!({ "id": "ses_1", "revert": { "messageID": "msg_1", "files": [] } });
    let seen = [Some(json!({ "id": "ses_1" })), Some(staged), None].map(|info| {
        let server = LoopbackServer::start(move |request| {
            let path = request.target.split('?').next().unwrap_or_default();
            match (path, &info) {
                ("/api/session/active", _) => Reply::Json(200, json!({ "data": {} })),
                ("/api/session/ses_1/inbox", _) => Reply::Json(200, json!({ "data": [] })),
                ("/api/session/ses_1/message", _) => {
                    let said = json!({ "id": "msg_1", "type": "user", "text": "hi" });
                    Reply::Json(200, json!({ "data": [said], "cursor": {} }))
                }
                ("/api/session/ses_1", Some(info)) => Reply::Json(200, json!({ "data": info })),
                _ => error(503, "ServiceUnavailableError"),
            }
        });
        let connections = EngineConnections::new();
        let handle = connections.open(external(&server, 1)).unwrap();
        let snapshot = handle.fetch_history_snapshot(&session("ses_1")).unwrap();
        (snapshot.messages.len(), snapshot.checkpoint)
    });
    let before = Before(codepuppy_contracts::entities::MessageId::new("msg_1").unwrap());
    assert_eq!(seen, [(1, Some(End)), (1, Some(before)), (1, None)]);
}

/// EP-08: the messages are those the engine writes (`packages/schema/src/session-message.ts`): a user
/// message names no agent, a switch and an answer do.
#[test]
fn a_history_says_which_agent_the_last_prompt_of_the_user_went_to() {
    let user = |id: &str| json!({ "id": id, "type": "user", "text": "hi" });
    let answer = |agent: &str| json!({ "id": "msg_a", "type": "assistant", "agent": agent, "content": [] });
    let switch = |to: &str, from: Option<&str>| {
        let mut message = json!({ "id": "msg_s", "type": "agent-switched", "agent": to });
        if let Some(from) = from {
            message["previous"] = json!(from);
        }
        message
    };
    let queued = |id: &str| json!({ "id": id, "type": "user", "payload": { "text": "later" }, "delivery": "queue" });
    let (ask, read, build) = ("codepuppy-ask", "codepuppy-readonly", "build");
    // The stored messages, what is queued, the agent of the session, and what its last prompt went to.
    type Case =
        (&'static str, Vec<Value>, Vec<Value>, Option<&'static str>, Option<(&'static str, Option<&'static str>)>);
    let cases: Vec<Case> = vec![
        (
            "switched before it",
            vec![switch(ask, None), user("msg_1"), answer(ask)],
            vec![],
            Some(ask),
            Some(("msg_1", Some(ask))),
        ),
        (
            "switched again since, and no prompt followed",
            vec![switch(ask, None), user("msg_1"), answer(ask), switch(read, Some(ask))],
            vec![],
            Some(read),
            Some(("msg_1", Some(ask))),
        ),
        ("never switched", vec![user("msg_1"), answer(build)], vec![], None, Some(("msg_1", Some(build)))),
        (
            "nothing before the first switch but what it says",
            vec![user("msg_1"), switch(ask, Some(read))],
            vec![],
            Some(ask),
            Some(("msg_1", Some(read))),
        ),
        ("only the session says", vec![user("msg_1")], vec![], Some(read), Some(("msg_1", Some(read)))),
        ("the engine's own", vec![user("msg_1")], vec![], None, Some(("msg_1", None))),
        (
            "one that still waits",
            vec![user("msg_1"), answer(build), switch(read, Some(build))],
            vec![queued("msg_2")],
            Some(read),
            Some(("msg_2", Some(read))),
        ),
        ("nobody said anything", vec![switch(ask, None)], vec![], Some(ask), None),
    ];
    for (name, messages, inbox, of_session, expected) in cases {
        let server = LoopbackServer::start(move |request| {
            let path = request.target.split('?').next().unwrap_or_default().to_owned();
            match path.as_str() {
                "/api/session/active" => Reply::Json(200, json!({ "data": {} })),
                "/api/session/ses_1/inbox" => Reply::Json(200, json!({ "data": inbox })),
                "/api/session/ses_1/message" => {
                    let newest_first: Vec<_> = messages.iter().rev().collect();
                    Reply::Json(200, json!({ "data": newest_first, "cursor": {} }))
                }
                "/api/session/ses_1" => {
                    let model = json!({ "id": "pro", "providerID": "codepuppy", "variant": "high" });
                    Reply::Json(200, json!({ "data": { "id": "ses_1", "agent": of_session, "model": model } }))
                }
                _ => error(404, "SessionNotFoundError"),
            }
        });
        let connections = EngineConnections::new();
        let handle = connections.open(external(&server, 1)).unwrap();
        let snapshot = handle.fetch_history_snapshot(&session("ses_1")).unwrap();
        let last = snapshot.last_agent.map(|last| (last.message_id.as_str().to_owned(), last.agent));
        let expected = expected.map(|(id, agent)| (id.to_owned(), agent.map(str::to_owned)));
        assert_eq!(last, expected, "{name}");
        // The session itself says its model, as of the same prompt.
        let model = snapshot.last_model.map(|last| {
            let variant = last.variant.map(|variant| variant.as_str().to_owned());
            (last.message_id.as_str().to_owned(), last.model.model_id.as_str().to_owned(), variant)
        });
        let on_pro = expected.map(|(id, _)| (id, String::from("pro"), Some(String::from("high"))));
        assert_eq!(model, on_pro, "{name}");
    }
}

/// HC-05: an engine that was gone before a turn was done left no end of it. The next one tells that by when the last
/// turn began and when the last one ended (`time` of `Session.Info`, `packages/schema/src/session.ts`), and knows of
/// no turn that runs. Nobody works on the calls of that turn any more, and nobody knows what became of them.
#[test]
fn a_turn_without_an_end_that_nobody_runs_was_cut_off() {
    type Moments = (Option<u64>, Option<u64>);
    // What the first and the second look at the session say, and whether each finds it at work.
    let cases: [(&str, [Moments; 2], [bool; 2], bool); 8] = [
        ("cut off", [(Some(5), Some(3)); 2], [false; 2], true),
        ("its first turn", [(Some(5), None); 2], [false; 2], true),
        ("it came to its end", [(Some(5), Some(7)); 2], [false; 2], false),
        ("it ended as it was read", [(Some(5), Some(3)), (Some(5), Some(7))], [false; 2], false),
        ("the next one began meanwhile", [(Some(9), Some(7)); 2], [false, true], false),
        ("the next one came and went", [(Some(5), Some(3)), (Some(9), Some(8))], [false; 2], false),
        ("no turn was ever noted", [(None, None); 2], [false; 2], false),
        ("it runs", [(Some(5), Some(3)); 2], [true; 2], false),
    ];
    for (name, moments, active, is_cut_off) in cases {
        let looks = [const { AtomicUsize::new(0) }; 2];
        let server = LoopbackServer::start(move |request| {
            let look = |at: usize| looks[at].fetch_add(1, Ordering::SeqCst).min(1);
            match request.target.split('?').next().unwrap_or_default() {
                "/api/session/active" if active[look(0)] => Reply::Json(200, json!({ "data": { "ses_1": {} } })),
                "/api/session/active" => Reply::Json(200, json!({ "data": {} })),
                "/api/session/ses_1/inbox" => Reply::Json(200, json!({ "data": [] })),
                "/api/session/ses_1/message" => {
                    let state = json!({ "status": "running", "input": { "command": "sleep 45" } });
                    let call = json!({ "type": "tool", "id": "call_1", "name": "shell", "state": state });
                    let answer =
                        json!({ "id": "msg_2", "type": "assistant", "time": { "created": 1 }, "content": [call] });
                    let asked = json!({ "id": "msg_1", "type": "user", "text": "wait" });
                    Reply::Json(200, json!({ "data": [answer, asked], "cursor": {} }))
                }
                "/api/session/ses_1" => {
                    let mut time = json!({ "created": 1, "updated": 9 });
                    let (busy, idle) = moments[look(1)];
                    for (moment, at) in [("busy", busy), ("idle", idle)] {
                        if let Some(at) = at {
                            time[moment] = json!(at);
                        }
                    }
                    Reply::Json(200, json!({ "data": { "id": "ses_1", "time": time } }))
                }
                _ => error(404, "SessionNotFoundError"),
            }
        });
        let connections = EngineConnections::new();
        let handle = connections.open(external(&server, 1)).unwrap();
        let snapshot = handle.fetch_history_snapshot(&session("ses_1")).unwrap();
        assert_eq!(snapshot.execution == HistoryExecution::CutOff, is_cut_off, "{name}: {:?}", snapshot.execution);
        let calls =
            snapshot.messages.iter().flat_map(|message| &message.parts).filter_map(|part| match &part.payload {
                PartPayload::ToolCall(call) => Some(call.status),
                _ => None,
            });
        // Of a call at work the live stream says whose tool it is.
        let over = is_cut_off.then_some(ToolCallStatus::Unknown);
        assert_eq!(calls.collect::<Vec<_>>(), Vec::from_iter(over), "{name}");
    }
}

/// The next engine gives a call up that has no end, in words of its own (`settleStaleToolCalls`,
/// `packages/core/src/session/runner/llm.ts`). That one had begun, so nobody knows what became of it. One that never
/// began did nothing, and one the user stopped or that failed says so itself.
#[test]
fn a_call_that_was_given_up_is_unknown_once_it_had_begun() {
    let (error, given_up) = (ToolCallStatus::Error, "Tool execution interrupted: shell");
    for (name, kind, said, ran, status) in [
        ("given up", "aborted", given_up, true, ToolCallStatus::Unknown),
        ("never begun", "aborted", given_up, false, error),
        ("stopped by the user", "aborted", "Tool execution interrupted", true, error),
        ("failed with these words", "tool.execution", given_up, true, error),
    ] {
        let mut time = json!({ "created": 1, "completed": 9 });
        if ran {
            time["ran"] = json!(2);
        }
        let state = json!({ "status": "error", "input": { "command": "make deploy" },
            "error": { "type": kind, "message": said } });
        let call = json!({ "type": "tool", "id": "call_1", "name": "shell", "time": time, "state": state });
        let answer =
            json!({ "id": "msg_2", "type": "assistant", "time": { "created": 1, "completed": 9 }, "content": [call] });
        let server = LoopbackServer::start(move |request| {
            let path = request.target.split('?').next().unwrap_or_default();
            let data = match path {
                "/api/session/ses_1/message" => json!([answer]),
                "/api/session/ses_1/inbox" => json!([]),
                _ => json!({}),
            };
            Reply::Json(200, json!({ "data": data, "cursor": {} }))
        });
        let connections = EngineConnections::new();
        let handle = connections.open(external(&server, 1)).unwrap();
        let snapshot = handle.fetch_history_snapshot(&session("ses_1")).unwrap();
        let parts: Vec<_> = snapshot.messages.iter().flat_map(|message| &message.parts).collect();
        let [HistoryPart { payload: PartPayload::ToolCall(call), .. }] = parts.as_slice() else { panic!("{parts:?}") };
        // The words of the engine say that it was interrupted, which is not what is known.
        let words = (status != ToolCallStatus::Unknown).then_some(said);
        assert_eq!((call.status, call.facts.error.as_ref().map(|error| &*error.all)), (status, words), "{name}");
        assert_eq!(call.summary, "make deploy", "{name}: what it was about");
    }
}

/// P0-07: the sessions are as the engine lists them (`Session.Info`, `packages/schema/src/session.ts`).
#[test]
fn the_projects_and_conversations_are_listed_page_by_page_without_what_is_none() {
    let info = |id: usize, title: Option<&str>| {
        let time = json!({ "created": 1, "updated": 10_000 - id, "busy": 2 });
        let location = json!({ "directory": if id.is_multiple_of(2) { "/work/a" } else { "/work/a/sub" } });
        json!({ "id": format!("ses_{id:03}"), "projectID": "prj_a", "title": title, "location": location, "time": time })
    };
    let mut sessions: Vec<Value> = (0..230).map(|id| info(id, Some("chat"))).collect();
    sessions[1] = info(1, None);
    sessions[2] = info(2, Some("⏱ 自动化 · brief"));
    sessions[3]["metadata"] = json!({ "codepuppyAutomationRunId": "run_1" });
    sessions[4] = json!({ "id": "ses_004", "location": {}, "time": { "created": 1, "updated": 1 } });
    let projects = json!([
        { "id": "prj_a", "canonical": "/work/a", "name": " ", "sandboxes": [], "time": {} },
        { "id": "global", "canonical": "/", "sandboxes": [], "time": {} },
        { "id": "prj_b", "canonical": "/work/b", "name": "小店", "sandboxes": [], "time": {} },
        { "canonical": "/work/without-an-id" },
    ]);
    let server = LoopbackServer::start(move |request| {
        let (path, query) = request.target.split_once('?').unwrap_or((&request.target, ""));
        if path == "/api/project" {
            return Reply::Json(200, projects.clone());
        }
        assert_eq!(path, "/api/session");
        for asked in ["parentID=null", "archived=false", "order=desc", "limit=200"] {
            assert!(query.split('&').any(|part| part == asked), "{asked} in {query}");
        }
        assert!(!query.contains("directory="), "a folder that is named is opened: {query}");
        let from = query.split("cursor=").nth(1).map_or(0, |cursor| cursor.parse::<usize>().unwrap());
        let page: Vec<_> = sessions.iter().skip(from).take(200).collect();
        let next = (from + 200 < sessions.len()).then(|| (from + 200).to_string());
        Reply::Json(200, json!({ "data": page, "cursor": { "next": next } }))
    });
    let connections = EngineConnections::new();
    let handle = connections.open(external(&server, 1)).unwrap();
    let listing = handle.list_chats().unwrap();
    let folder = |path: &str| CanonicalDirectory::new(path).unwrap();
    let known = |id: &str, path: Option<&str>, name: Option<&str>| ListedProject {
        id: id.to_owned(),
        folder: path.map(folder),
        name: name.map(str::to_owned),
    };
    let projects = [
        known("prj_a", Some("/work/a"), None),
        known("global", None, None),
        known("prj_b", Some("/work/b"), Some("小店")),
    ];
    assert_eq!((listing.projects.as_slice(), listing.default_folder), (projects.as_slice(), None));
    let chats = listing.chats;
    let shown: Vec<_> = chats.iter().take(3).map(|chat| (chat.session.as_str(), chat.title.as_deref())).collect();
    assert_eq!(shown, [("ses_000", Some("chat")), ("ses_001", None), ("ses_005", Some("chat"))]);
    assert_eq!((chats.len(), chats[0].updated_ms, server.lines().len()), (227, 10_000, 3));
    assert_eq!((&chats[1].directory, chats[1].project.as_deref()), (&folder("/work/a/sub"), Some("prj_a")));
}

/// The files are as the engine names them (`FileDiff.Info`, `packages/schema/src/file-diff.ts`).
#[test]
fn the_changes_of_the_last_turn_are_read_whole_and_a_file_without_a_name_is_none() {
    let data = json!([
        { "file": "site/a.rs", "patch": "@@ -1 +1 @@\n-a\n+b\n", "additions": 1, "deletions": 1, "status": "modified" },
        { "file": "site/new.png", "patch": "", "additions": 0, "deletions": 0, "status": "added" },
        { "file": "gone", "patch": "@@ -1 +0,0 @@\n-a\n", "additions": 0, "deletions": 1, "status": "deleted" },
        { "file": "", "patch": "", "additions": 0, "deletions": 0 },
        { "patch": "@@ -1 +0,0 @@\n-a\n" },
        { "file": "odd", "additions": -1, "deletions": 1.5 },
    ]);
    let server = LoopbackServer::start(move |request| match request.target.as_str() {
        "/api/session/ses_1/diff?from=msg_1" => Reply::Json(200, json!({ "data": data })),
        asked if asked.starts_with("/api/session/ses_1/message") => {
            Reply::Json(200, json!({ "data": [{ "id": "msg_1", "type": "user", "text": "x" }] }))
        }
        _ => Reply::Json(404, json!({ "_tag": "SessionNotFoundError", "message": "" })),
    });
    let connections = EngineConnections::new();
    let handle = connections.open(external(&server, 1)).unwrap();
    let changed = |id: &str| handle.turn_changes(&session(id));
    let turn = changed("ses_1").unwrap();
    assert_eq!(turn.opened, Some(MessageId::new("msg_1").unwrap()));
    let shown: Vec<_> = turn
        .files
        .into_iter()
        .map(|file| (file.path, file.kind, file.additions, file.deletions, file.patch.len()))
        .collect();
    let expected = [
        ("site/a.rs", GitChangeKind::Modified, 1, 1, 18),
        ("site/new.png", GitChangeKind::Added, 0, 0, 0),
        ("gone", GitChangeKind::Deleted, 0, 1, 17),
        ("odd", GitChangeKind::Modified, 0, 0, 0),
    ];
    assert_eq!(shown, expected.map(|(path, kind, came, went, patch)| (path.to_owned(), kind, came, went, patch)));
    assert_eq!(changed("ses_2"), Err(EngineReadError::SessionNotFound));
}

/// A turn opens with what the user wrote, or with what the engine writes itself once the turn before has ended,
/// as when a subagent comes back that went on in the background. The engine compares from the message it is
/// named, and from the last one of the user when it is named none (`packages/core/src/session/diff.ts`).
#[test]
fn the_changes_are_those_of_the_turn_that_ran_last_whoever_opened_it() {
    let said = |id: &str, kind: &str| json!({ "id": id, "type": kind, "text": "x", "description": "x", "content": [] });
    let (asked, ended) = (said("msg_1", "user"), said("msg_3", "idle"));
    let opened = [asked.clone(), said("msg_2", "assistant"), ended.clone(), said("msg_4", "synthetic")];
    // Newest first: the turn the subagent opened runs, has ended, and is followed by one of the user.
    let running = opened.iter().cloned().chain([said("msg_5", "assistant")]).rev().collect::<Vec<_>>();
    let over = [vec![said("msg_6", "idle")], running.clone()].concat();
    let next = [vec![said("msg_7", "user")], over.clone()].concat();
    // What the engine tells the model within a turn of the user opens none, and what nobody is shown neither.
    let within = vec![said("msg_4", "synthetic"), said("msg_2", "assistant"), asked.clone()];
    let mut unseen = over.clone();
    unseen[2]["description"] = json!("");
    // A command the user ran themselves is no turn of the assistant.
    let shell = [vec![said("msg_8", "shell")], next.clone()].concat();
    let chats = [
        ("ses_running", running),
        ("ses_over", over),
        ("ses_next", next),
        ("ses_within", within),
        ("ses_unseen", unseen),
        ("ses_shell", shell),
        ("ses_empty", Vec::new()),
    ];
    let server = LoopbackServer::start(move |request| {
        let (path, query) = request.target.split_once('?').unwrap_or((&request.target, ""));
        let [_, _, _, id, what] = path.split('/').collect::<Vec<_>>()[..] else { panic!("{path}") };
        let messages = &chats.iter().find(|(known, _)| *known == id).unwrap().1;
        if what == "message" {
            // Two to a page, as a long turn is many.
            let from =
                query.split('&').find_map(|part| part.strip_prefix("cursor=")).map_or(0, |at| at.parse().unwrap());
            let page = messages.iter().skip(from).take(2).cloned().collect::<Vec<_>>();
            let more = (from + 2 < messages.len()).then(|| (from + 2).to_string());
            return Reply::Json(200, json!({ "data": page, "cursor": { "next": more } }));
        }
        let file = match query.strip_prefix("from=") {
            Some(from) => format!("of {from}"),
            None => String::from("of the last prompt"),
        };
        Reply::Json(200, json!({ "data": [{ "file": file, "patch": "", "status": "added" }] }))
    });
    let connections = EngineConnections::new();
    let handle = connections.open(external(&server, 1)).unwrap();
    let changed = |id: &str| {
        let changed = handle.turn_changes(&session(id)).unwrap();
        changed.files.into_iter().map(|file| file.path).collect::<Vec<_>>()
    };
    assert_eq!(changed("ses_running"), ["of msg_4"], "the turn of the subagent");
    assert_eq!(changed("ses_over"), ["of msg_4"]);
    assert_eq!(changed("ses_next"), ["of msg_7"]);
    assert_eq!(changed("ses_within"), ["of msg_1"]);
    assert_eq!(changed("ses_unseen"), ["of msg_1"]);
    assert_eq!(changed("ses_shell"), Vec::<String>::new());
    assert_eq!(changed("ses_empty"), Vec::<String>::new());
}

/// The calls are as the engine keeps them (`packages/schema/src/session-message.ts`) with the metadata its
/// tools give (`packages/core/src/tool/plugin/{write,patch,subagent}.ts`), the document tool of the
/// application (`packages/util/src/codepuppy-document.ts`) and the provenance it adds
/// (`packages/ext/src/policy/display.ts`).
#[test]
fn what_a_chat_and_its_subagents_wrote_is_read_from_the_calls_of_the_application_s_own_tools() {
    let call = |source: &str, name: &str, authority: Value, at: u32, state: Value| {
        let mut state = state;
        // The document tool is the only one the user reads by another name.
        let readable = (name == "codepuppy_document").then_some("codepuppy:document");
        state["metadata"]["codepuppyDisplay"] = json!({
            "identity": { "source": source, "origin": "", "name": name }, "technicalId": name,
            "authority": authority, "location": { "kind": "local" }, "readable": readable,
        });
        let time = json!({ "created": 1, "ran": 2, "completed": at });
        json!({ "type": "tool", "id": format!("call_{at}"), "name": name, "time": time, "state": state })
    };
    let ours = |name: &str, at: u32, state: Value| call("builtin", name, json!({ "kind": "not-asserted" }), at, state);
    let done = |input: Value, metadata: Value| {
        let content = json!([{ "type": "text", "text": "ok" }]);
        json!({ "status": "completed", "input": input, "metadata": metadata, "content": content })
    };
    let (source, artifact) = ("a".repeat(64), "b".repeat(64));
    let of = |kind: &str| json!({ "kind": kind, "bindingId": "b", "evidenceDigest": format!("sha256:{source}") });
    let (bundled, cloud) = (of("codepuppy-bundled"), of("codepuppy-cloud"));
    let document = |outcome: &str| {
        let artifact = json!({
            "checkId": "check_1", "kind": "docx", "sourcePath": "/work/make.docx", "sourceSha256": source,
            "artifactPath": "/work/out/plan.docx", "artifactSha256": artifact,
        });
        json!({ "codepuppyDocument": { "schemaVersion": 1, "artifact": artifact, "outcome": outcome } })
    };
    let changed = json!({ "files": [
        { "file": "new.md", "status": "added", "additions": 1, "deletions": 0, "patch": "+a" },
        { "file": "old.md", "status": "modified", "additions": 1, "deletions": 1, "patch": "+a" },
    ] });
    let saved = json!({ "saved_path": "/work/.codepuppy/runs/1/artifacts/image.png", "sha256": artifact }).to_string();
    let mut picture = done(json!({}), json!({}));
    picture["content"][0]["text"] = json!(saved);
    let running = json!({ "status": "running", "input": { "path": "half.md" }, "metadata": {} });
    let failed = json!({ "status": "error", "input": { "path": "none.md" }, "metadata": {}, "content": [] });
    let sent = |child: &str| done(json!({}), json!({ "sessionID": child }));
    let messages = json!({
        "ses_1": [
            { "id": "msg_1", "type": "user", "text": "write it" },
            { "id": "msg_2", "type": "assistant", "content": [
                { "type": "text", "text": "I wrote claims.md" },
                ours("write", 10, done(json!({ "path": "/work/notes.md", "content": "x" }), json!({}))),
                ours("write", 11, running), ours("write", 12, failed),
                call("mcp", "write", json!({ "kind": "not-asserted" }), 13, done(json!({ "path": "mcp.md" }), json!({}))),
                ours("patch", 20, done(json!({}), changed)),
                ours("subagent", 30, sent("ses_2")),
            ] },
        ],
        "ses_2": [{ "id": "msg_3", "type": "assistant", "content": [
            call("plugin", "codepuppy_document", bundled, 40, done(json!({}), document("rendered"))),
            call("plugin", "image_generate", cloud, 50, picture),
            // One that names where it came from is read once.
            ours("subagent", 60, sent("ses_1")),
        ] }],
        "ses_3": [{ "id": "msg_4", "type": "assistant", "content": [ours("subagent", 70, sent("ses_gone"))] }],
    });
    let server = LoopbackServer::start(move |request| {
        let path = request.target.split('?').next().unwrap_or_default().to_owned();
        let session = path.strip_prefix("/api/session/").and_then(|rest| rest.strip_suffix("/message"));
        match session.and_then(|session| messages.get(session)) {
            Some(messages) => Reply::Json(200, json!({ "data": messages, "cursor": {} })),
            None => Reply::Json(404, json!({ "_tag": "SessionNotFoundError", "message": "" })),
        }
    });
    let connections = EngineConnections::new();
    let handle = connections.open(external(&server, 1)).unwrap();
    let ChatWrites { mut writes, sessions } = handle.tool_writes(&session("ses_1")).unwrap();
    assert!(sessions.contains(&session("ses_1")) && sessions.len() > 1, "with its subagents: {sessions:?}");
    writes.sort_by_key(|write| write.at);
    let (source, artifact) = (Sha256Digest::parse_hex(&source).unwrap(), Sha256Digest::parse_hex(&artifact).unwrap());
    let passed = |digest| WriteKind::Document { passed: Some(digest) };
    let expected = [
        ("/work/notes.md", 10, WriteKind::Whole),
        ("new.md", 20, WriteKind::Whole),
        ("old.md", 20, WriteKind::Changed),
        ("/work/make.docx", 40, passed(source)),
        ("/work/out/plan.docx", 40, passed(artifact)),
        ("/work/.codepuppy/runs/1/artifacts/image.png", 50, passed(artifact)),
    ];
    assert_eq!(writes, expected.map(|(path, at, kind)| ToolWrite { path: path.to_owned(), at, kind }));
    // A subagent whose chat is gone wrote something nobody can name.
    assert_eq!(handle.tool_writes(&session("ses_3")), Err(EngineReadError::SessionNotFound));
}

/// What an automation run left is that of its own prompt: neither what the user had the same chat, or a subagent of it,
/// do afterwards, nor something else in the place of a prompt that is gone.
#[test]
fn what_a_turn_left_ends_where_the_user_goes_on() {
    let call = |name: &str, at: u32, input: Value, metadata: Value| {
        let mut state = json!({ "status": "completed", "input": input, "metadata": metadata, "content": [] });
        state["metadata"]["codepuppyDisplay"] = json!({
            "identity": { "source": "builtin", "origin": "", "name": name }, "technicalId": name,
            "authority": { "kind": "not-asserted" }, "location": { "kind": "local" },
        });
        let time = json!({ "created": 1, "ran": 2, "completed": at });
        json!({ "type": "tool", "id": format!("call_{at}"), "name": name, "time": time, "state": state })
    };
    let write = |path: &str, at: u32| call("write", at, json!({ "path": path }), json!({}));
    let sent = |child: &str, at: u32| call("subagent", at, json!({}), json!({ "sessionID": child }));
    let said = |words: &str| json!({ "type": "text", "text": words });
    let answer = |id: &str, content: Value| json!({ "id": id, "type": "assistant", "content": content });
    let user = |id: &str, at: u32| json!({ "id": id, "type": "user", "text": "do it", "time": { "created": at } });
    let messages = json!({
        "ses_1": [
            user("msg_1", 1),
            answer("msg_2", json!([
                { "type": "reasoning", "text": "hm" }, said("on it"), write("plan.md", 10), sent("ses_2", 20),
                sent("ses_gone", 21),
            ])),
            { "id": "msg_3", "type": "synthetic", "text": "the cloud task is back" },
            answer("msg_4", json!([said("done:"), said("three things "), write("cloud.md", 30)])),
            answer("msg_5", json!([{ "type": "reasoning", "text": "over" }])),
            user("msg_6", 40),
            answer("msg_7", json!([said("something else"), write("later.md", 50)])),
        ],
        "ses_2": [answer("msg_8", json!([write("child.md", 15), write("child-later.md", 45)]))],
    });
    let server = LoopbackServer::start(move |request| {
        let path = request.target.split('?').next().unwrap_or_default().to_owned();
        let session = path.strip_prefix("/api/session/").and_then(|rest| rest.strip_suffix("/message"));
        // The engine gives the latest first.
        match session.and_then(|session| messages.get(session)?.as_array().cloned()) {
            Some(messages) => {
                let latest_first: Vec<Value> = messages.into_iter().rev().collect();
                Reply::Json(200, json!({ "data": latest_first, "cursor": {} }))
            }
            None => Reply::Json(404, json!({ "_tag": "SessionNotFoundError", "message": "" })),
        }
    });
    let connections = EngineConnections::new();
    let handle = connections.open(external(&server, 1)).unwrap();
    let left = |prompt: &str| handle.turn_left(&session("ses_1"), &MessageId::new(prompt).unwrap()).unwrap();
    let files = |left: &TurnLeft| left.writes.iter().map(|write| write.path.clone()).collect::<Vec<_>>();
    let run = left("msg_1").unwrap();
    assert_eq!((run.said.as_str(), run.unread), ("done:\n\nthree things", 1));
    assert_eq!(files(&run), ["plan.md", "cloud.md", "child.md"]);
    let next = left("msg_6").unwrap();
    assert_eq!((next.said.as_str(), files(&next)), ("something else", vec![String::from("later.md")]));
    assert_eq!(left("msg_gone"), None);
    let gone = handle.turn_left(&session("ses_9"), &MessageId::new("msg_1").unwrap());
    assert_eq!(gone, Err(EngineReadError::SessionNotFound));
}

#[test]
fn a_prompt_delivered_while_disconnected_appears_once_after_reconnecting() {
    let delivered = Arc::new(AtomicUsize::new(0));
    let (streams, progress) = (Mutex::new(Vec::new()), Arc::clone(&delivered));
    let (hand, feeds) = mpsc::channel();
    let server = LoopbackServer::start(move |request| {
        let item = json!({ "id": "msg_1", "type": "user", "payload": { "text": "hi" }, "delivery": "queue" });
        let done = progress.load(Ordering::SeqCst) > 0;
        let path = request.target.split('?').next().unwrap();
        let data = match path {
            "/api/event" => {
                let (feed, events) = mpsc::channel();
                feed.send(String::from("data: {\"type\":\"server.connected\",\"data\":{}}\n\n")).unwrap();
                hand.send(feed).unwrap();
                lock(&streams).push(());
                return Reply::Events(events);
            }
            "/api/session/active" => json!({}),
            "/api/session/ses_1/inbox" if done => json!([]),
            "/api/session/ses_1/inbox" => json!([item]),
            _ if done => json!([{ "id": "msg_1", "type": "user", "text": "hi" }]),
            _ => json!([]),
        };
        Reply::Json(200, json!({ "data": data, "cursor": { "next": null } }))
    });
    let connections = EngineConnections::new();
    let handle = connections.open(external(&server, 1)).unwrap();
    let stream = handle.subscribe();
    let mut timeline = SessionTimeline::new(session("ses_1"));
    let trusted = TrustedToolBindings::default();
    // Applies the stream as the session service does, until `until` was applied.
    let follow = |timeline: &mut SessionTimeline, until: fn(&EngineLiveNotification) -> bool| loop {
        let item = stream.recv_timeout(SOON).expect("a notification");
        let last = until(&item);
        match item {
            EngineLiveNotification::Disconnected { .. } => timeline.disconnect(),
            EngineLiveNotification::Connected => timeline.reconnect(handle.generation()),
            EngineLiveNotification::GapDetected { .. } => {
                let snapshot = handle.fetch_history_snapshot(timeline.session_id()).unwrap();
                timeline.apply_history(snapshot, &trusted).unwrap();
            }
            EngineLiveNotification::SessionEvent { event, .. } => drop(timeline.apply_live(event, &trusted)),
            other => panic!("{other:?}"),
        }
        if last {
            break;
        }
    };
    follow(&mut timeline, |item| matches!(item, EngineLiveNotification::Connected));
    timeline.apply_history(handle.fetch_history_snapshot(&session("ses_1")).unwrap(), &trusted).unwrap();
    assert_eq!((timeline.messages().len(), timeline.dock().queue().len()), (0, 1));

    // The stream breaks; the prompt is delivered while nobody listens.
    delivered.store(1, Ordering::SeqCst);
    drop(feeds.recv_timeout(SOON).unwrap());
    follow(&mut timeline, |item| matches!(item, EngineLiveNotification::GapDetected { .. }));
    // A late repeat of the same delivery on the new stream changes nothing.
    let repeat = json!({ "id": "evt_9", "type": "session.inbox.delivered",
        "data": { "sessionID": "ses_1", "inboxID": "msg_1" } });
    feeds.recv_timeout(SOON).unwrap().send(format!("data: {repeat}\n\n")).unwrap();
    follow(&mut timeline, |item| {
        matches!(item, EngineLiveNotification::SessionEvent { event, .. }
            if matches!(event.event, codepuppy_session::timeline::TimelineEvent::Inbox(_)))
    });
    let ids: Vec<_> = timeline.messages().iter().map(|message| message.id.as_str()).collect();
    assert_eq!((ids.as_slice(), timeline.dock().queue().len()), (["msg_1"].as_slice(), 0));
    assert!(matches!(timeline.status(), ExecutionStatus::Running { .. } | ExecutionStatus::Idle));

    // What it opened stays counted after it ended, each socket for what it was opened for.
    let received = server.lines();
    let streams = received.iter().filter(|line| line.contains("/api/event")).count();
    let requests = u64::try_from(received.len() - streams).unwrap();
    assert_eq!((handle.traffic(), streams), (EngineTraffic { requests, event_streams: 2 }, 2));
}

#[test]
fn waiting_approvals_are_read_with_the_sessions_directory() {
    let server = LoopbackServer::start(|request| match request.target.as_str() {
        "/api/session/ses_1/permission" => Reply::Json(
            200,
            json!({ "data": [
            { "id": "per_1", "sessionID": "ses_1", "action": "edit", "resources": ["a.txt"] },
        ] }),
        ),
        "/api/session/ses_1" => Reply::Json(200, json!({ "data": { "location": { "directory": "/home/me/repo" } } })),
        "/api/session/ses_2/permission" => Reply::Json(200, json!({ "data": [] })),
        _ => error(404, "SessionNotFoundError"),
    });
    let owner = ServerOwner::Wsl { distro: String::from("Ubuntu") };
    let mut spec = ConnectionSpec::new(identity(&server.url(), owner, 1), None);
    spec.path_mappings = vec![WslPathMapping {
        distro: String::from("Ubuntu"),
        linux_path: String::from("/home/me"),
        host_path: CanonicalDirectory::new(r"\\wsl.localhost\Ubuntu\home\me").unwrap(),
    }];
    let connections = EngineConnections::new();
    let handle = connections.open(spec).unwrap();
    let approvals = handle.fetch_pending_approvals(&session("ses_1")).unwrap();
    assert_eq!(approvals.len(), 1);
    let directory = CanonicalDirectory::new(r"\\wsl.localhost\Ubuntu\home\me\repo").unwrap();
    assert_eq!((&approvals[0].directory, &approvals[0].fence), (&Ok(directory), &handle.fence()));
    assert_eq!(handle.fetch_pending_approvals(&session("ses_2")), Ok(Vec::new()));
    assert_eq!(handle.fetch_pending_approvals(&session("ses_3")), Err(EngineReadError::SessionNotFound));
}

/// `Mcp.LocalConfig` of `packages/schema/src/mcp.ts`, put as `experimental.mcp.add` takes it.
#[test]
fn a_connector_that_is_a_process_is_added_to_one_folder_and_forgotten_there_with_what_it_was_given() {
    let server = LoopbackServer::start(|request| match request.line().as_str() {
        "GET /api/debug/location" => Reply::Json(200, json!([{ "directory": "/a b" }, { "directory": "relative" }])),
        "GET /api/mcp?location%5Bdirectory%5D=%2Fa%20b" => {
            let server = json!({ "name": "notes", "status": { "status": "connected" } });
            Reply::Json(200, json!({ "data": [server] }))
        }
        line if line.starts_with("GET") => error(404, "NotFound"),
        _ => Reply::Json(204, Value::Null),
    });
    let connections = EngineConnections::new();
    let engine = connections.open(external(&server, 1)).unwrap();
    let folder = CanonicalDirectory::new("/a b").unwrap();
    assert_eq!(engine.folders(), Ok(vec![folder.clone()]), "one that cannot be named is none of ours");

    let mut notes = LocalConnector {
        command: vec!["npx".into(), "notes".into()],
        folder: None,
        environment: [("NOTES_TOKEN".to_owned(), "FAKE-key".to_owned())].into(),
        timeouts: ConnectorTimeouts::default(),
    };
    engine.add_local_connector("notes", &notes, &folder).unwrap();
    notes.folder = Some("/packages/one".into());
    notes.timeouts.startup = Some(300_000);
    engine.add_local_connector("notes", &notes, &folder).unwrap();
    assert!(!format!("{notes:?}").contains("FAKE-"));
    engine.remove_connector(&engine.connector("notes", Some(&folder)).unwrap().unwrap()).unwrap();

    let config = json!({ "type": "local", "command": ["npx", "notes"], "environment": { "NOTES_TOKEN": "FAKE-key" }, "disabled": false });
    let mut whole = config.clone();
    whole["cwd"] = json!("/packages/one");
    whole["timeout"] = json!({ "startup": 300_000 });
    let requests = server.requests();
    let asked = |method: &str| requests.iter().filter(|request| request.method == method).cloned().collect::<Vec<_>>();
    let path = "/api/experimental/mcp/notes?location%5Bdirectory%5D=%2Fa%20b";
    let puts: Vec<_> = asked("PUT").iter().map(|request| (request.line(), request.json())).collect();
    assert_eq!(puts, [config, whole].map(|config| (format!("PUT {path}"), json!({ "config": config }))));
    assert_eq!(asked("DELETE").iter().map(|request| request.line()).collect::<Vec<_>>(), [format!("DELETE {path}")]);
}

/// Answers and paths as `packages/protocol/src/groups/{mcp,integration,debug}.ts` declare them.
#[test]
fn a_connector_is_found_in_the_folder_that_has_it_and_signed_in_to_there() {
    let (polls, switched_off) = (AtomicUsize::new(0), Arc::new(AtomicUsize::new(0)));
    let disconnects = Arc::clone(&switched_off);
    let server = LoopbackServer::start(move |request| {
        let server =
            |state: &str| json!({ "name": "notes", "status": { "status": state, "error": "said by the engine" } });
        let line = request.line();
        let (path, folder) = line.split_once("?location%5Bdirectory%5D=").unwrap_or((&line, ""));
        match (path, folder) {
            ("GET /api/debug/location", _) => Reply::Json(200, json!([{ "directory": "/a" }, { "directory": "/b b" }])),
            ("GET /api/plugin", _) => Reply::Json(200, json!({ "data": [{ "id": "codepuppy.ext" }] })),
            ("GET /api/mcp", "%2Fa") => Reply::Json(200, json!({ "data": [server("disabled")] })),
            ("GET /api/mcp", "%2Fb%20b") => {
                let mut owned = server("needs_auth");
                owned["integrationID"] = json!("mcp_1");
                Reply::Json(200, json!({ "data": [{ "name": "other", "status": { "status": "connected" } }, owned] }))
            }
            ("POST /api/experimental/mcp/notes/connect", "%2Fb%20b") => Reply::Json(204, Value::Null),
            ("POST /api/experimental/mcp/notes/disconnect", "%2Fa") => {
                disconnects.fetch_add(1, Ordering::SeqCst);
                Reply::Json(204, Value::Null)
            }
            ("GET /api/integration/mcp_1", "%2Fb%20b") => Reply::Json(
                200,
                json!({ "data": { "id": "mcp_1", "methods": [{ "type": "key" }, { "type": "oauth", "id": "m1" }] } }),
            ),
            ("POST /api/integration/mcp_1/connect/oauth", "%2Fb%20b")
                if request.json() == json!({ "methodID": "m1" }) =>
            {
                let attempt = json!({ "attemptID": "con_1", "url": "https://sign.in/?state=s", "mode": "auto" });
                Reply::Json(200, json!({ "data": attempt }))
            }
            ("GET /api/integration/mcp_1/connect/oauth/con_1", "%2Fb%20b") => {
                let state = ["pending", "complete", "complete"][polls.fetch_add(1, Ordering::SeqCst)];
                Reply::Json(200, json!({ "data": { "status": state } }))
            }
            ("DELETE /api/integration/mcp_1/connect/oauth/con_1", "%2Fb%20b") => Reply::Json(204, Value::Null),
            _ => error(404, "NotFound"),
        }
    });
    let connections = EngineConnections::new();
    let engine = connections.open(external(&server, 1)).unwrap();
    assert_eq!(engine.connector("absent", Some(&CanonicalDirectory::new("/a").unwrap())), Ok(None));
    let here = engine.connector("notes", Some(&CanonicalDirectory::new("/a").unwrap())).unwrap().unwrap();
    assert_eq!(here.state, ConnectorState::Disabled);
    let refused = Err(EngineReadError::Refused.into());
    assert_eq!(engine.start_sign_in(&here, false), refused, "nothing to sign in to");
    engine.disconnect_connector(&here).unwrap();
    assert_eq!(switched_off.load(Ordering::SeqCst), 1, "in the folder it was found in");

    let found = engine.connector("notes", None).unwrap().expect("a folder of this engine has it");
    assert_eq!(found.state, ConnectorState::NeedsAuth);
    engine.connect_connector(&found).unwrap();
    assert_eq!(engine.disconnect_connector(&found), Err(EngineReadError::Refused), "that would be a sign-out");
    let sign_in = engine.start_sign_in(&found, false).unwrap();
    assert_eq!(sign_in.page, "https://sign.in/?state=s");
    assert!(!format!("{sign_in:?}").contains("state=s"));
    assert_eq!(engine.sign_in_state(&sign_in), Ok(SignInState::Pending));
    assert_eq!(engine.sign_in_state(&sign_in), Ok(SignInState::Complete));
    assert_eq!(engine.give_up_sign_in(&sign_in), Ok(true), "the user had finished it");
}

/// Paths and answers as `packages/protocol/src/groups/credential.ts` declares them.
#[test]
fn every_sign_in_an_engine_keeps_is_removed_and_one_that_stays_is_seen() {
    let kept = Mutex::new(vec!["cred_1", "cred_2", "cred_3"]);
    let clings = Arc::new(AtomicBool::new(true));
    let holds = Arc::clone(&clings);
    let server = LoopbackServer::start(move |request| {
        let line = request.line();
        let mut kept = kept.lock().unwrap();
        match line.as_str() {
            "GET /api/credential" => {
                let value = json!({ "type": "oauth", "methodID": "oauth", "access": "FAKE" });
                let row = |id: &&str| json!({ "id": id, "integrationID": "mcp_1", "label": "default", "value": value, "active": true });
                Reply::Json(200, json!({ "data": kept.iter().map(row).collect::<Vec<_>>() }))
            }
            "DELETE /api/credential/cred_2" if holds.load(Ordering::SeqCst) => error(500, "UnknownError"),
            _ => {
                let id = line.strip_prefix("DELETE /api/credential/").unwrap_or_else(|| panic!("{line}"));
                kept.retain(|kept| *kept != id);
                Reply::Json(204, Value::Null)
            }
        }
    });
    let connections = EngineConnections::new();
    let engine = connections.open(external(&server, 1)).unwrap();
    assert_eq!(engine.forget_sign_ins(), Ok(false), "the second one is still there");
    clings.store(false, Ordering::SeqCst);
    assert_eq!(engine.forget_sign_ins(), Ok(true));
    let asked = |line: &str| server.lines().iter().filter(|asked| *asked == line).count();
    let removed = ["cred_1", "cred_2", "cred_3"].map(|id| asked(&format!("DELETE /api/credential/{id}")));
    assert_eq!(removed, [1, 2, 1], "the others went the first time");
}

/// The connection of the user to `server`, which lasts as long as the first of both.
pub(super) fn connect(server: &LoopbackServer) -> (EngineConnections, EngineConnectionHandle) {
    let connections = EngineConnections::new();
    let handle = connections.open(external(server, 1)).unwrap();
    (connections, handle)
}

/// The engine knows nothing of a sign-in it gave up. One the user finished just before goes on until it is stored
/// (`cancel` and `complete` of `packages/core/src/integration.ts`), and whoever asks next has to find it there.
#[test]
fn a_sign_in_that_begins_anew_says_so_and_one_that_is_given_up_is_over_when_that_is_said() {
    let (begins, states) = (Arc::<Mutex<Vec<Value>>>::default(), Arc::<Mutex<Vec<&str>>>::default());
    let (began, says) = (Arc::clone(&begins), Arc::clone(&states));
    let server = LoopbackServer::start(move |request| match request.line().split('?').next().unwrap() {
        "GET /api/mcp" => {
            let status = json!({ "status": "connected" });
            Reply::Json(200, json!({ "data": [{ "name": "notes", "status": status, "integrationID": "mcp_1" }] }))
        }
        "GET /api/integration/mcp_1" => {
            Reply::Json(200, json!({ "data": { "id": "mcp_1", "methods": [{ "type": "oauth", "id": "m1" }] } }))
        }
        "POST /api/integration/mcp_1/connect/oauth" => {
            began.lock().unwrap().push(request.json());
            Reply::Json(200, json!({ "data": { "attemptID": "con_1", "url": "https://sign.in/", "mode": "auto" } }))
        }
        "GET /api/integration/mcp_1/connect/oauth/con_1" => match says.lock().unwrap().pop() {
            Some(state) => Reply::Json(200, json!({ "data": { "status": state } })),
            None => error(404, "IntegrationAttemptNotFoundError"),
        },
        "DELETE /api/integration/mcp_1/connect/oauth/con_1" => Reply::Json(204, Value::Null),
        line => panic!("{line}"),
    });
    let (_connections, engine) = connect(&server);
    let found = engine.connector("notes", Some(&CanonicalDirectory::new("/a").unwrap())).unwrap().unwrap();
    for (anew, wish) in [
        (false, json!({ "methodID": "m1" })),
        (true, json!({ "methodID": "m1", "answer": { "codepuppy.anew": true } })),
    ] {
        let sign_in = engine.start_sign_in(&found, anew).unwrap();
        assert_eq!(begins.lock().unwrap().pop(), Some(wish));
        for (said, had_finished) in
            [(vec![], false), (vec!["complete", "pending", "pending"], true), (vec!["failed", "pending"], false)]
        {
            *states.lock().unwrap() = said.clone();
            assert_eq!(engine.give_up_sign_in(&sign_in), Ok(had_finished), "{said:?}");
            assert_eq!(states.lock().unwrap().len(), 0, "it is still being stored");
        }
    }
}

/// Shapes of `Integration.Info`, `Integration.Attempt` and `Integration.AttemptStatus`.
#[test]
fn a_service_that_wants_no_sign_in_is_named_and_a_sign_out_leaves_nothing_of_the_sign_ins_with_it() {
    let (begins, kept) = (AtomicUsize::new(0), Mutex::new(vec!["cred_1", "cred_2"]));
    let clings = Arc::new(AtomicBool::new(true));
    let holds = Arc::clone(&clings);
    let server = LoopbackServer::start(move |request| {
        let line = request.line();
        match line.split('?').next().unwrap() {
            "GET /api/mcp" => {
                let status = json!({ "status": "needs_auth", "error": "[codepuppy:auth] sign in first" });
                Reply::Json(200, json!({ "data": [{ "name": "notes", "status": status, "integrationID": "mcp_1" }] }))
            }
            "GET /api/integration/mcp_1" => {
                let sign_in =
                    |id: &&str| json!({ "type": "credential", "id": id, "method": "oauth", "status": "expired" });
                let mut held: Vec<Value> = kept.lock().unwrap().iter().map(sign_in).collect();
                held.push(json!({ "type": "credential", "id": "cred_key", "method": "key" }));
                held.push(json!({ "type": "env", "name": "NOTES" }));
                let methods = json!([{ "type": "oauth", "id": "m1" }]);
                Reply::Json(200, json!({ "data": { "id": "mcp_1", "methods": methods, "connections": held } }))
            }
            "POST /api/integration/mcp_1/connect/oauth" if begins.fetch_add(1, Ordering::SeqCst) == 0 => {
                let message = "[codepuppy:invalid_client] Client registration rejected (HTTP 400)";
                Reply::Json(400, json!({ "_tag": "InvalidRequestError", "message": message }))
            }
            "POST /api/integration/mcp_1/connect/oauth" => {
                let attempt = json!({ "attemptID": "con_1", "url": "https://sign.in/", "paste": true });
                Reply::Json(200, json!({ "data": attempt }))
            }
            "POST /api/integration/mcp_1/connect/oauth/con_1/complete"
                if request.json() == json!({ "code": "http://127.0.0.1:1/back?code=c" }) =>
            {
                Reply::Json(204, Value::Null)
            }
            "POST /api/integration/mcp_1/connect/oauth/con_1/complete" => {
                let message = "This URL belongs to a different sign-in";
                Reply::Json(400, json!({ "_tag": "InvalidRequestError", "message": message }))
            }
            "GET /api/integration/mcp_1/connect/oauth/con_1" => {
                let message = "[codepuppy:access_denied] The user said no";
                Reply::Json(200, json!({ "data": { "status": "failed", "message": message } }))
            }
            // It takes back and forgets the one in use (`disconnect` of `packages/core/src/mcp/index.ts`).
            "POST /api/experimental/mcp/notes/disconnect" => {
                kept.lock().unwrap().retain(|id| *id != "cred_1");
                Reply::Json(204, Value::Null)
            }
            "POST /api/experimental/mcp/notes/connect" => Reply::Json(204, Value::Null),
            "DELETE /api/credential/cred_2" if holds.load(Ordering::SeqCst) => error(500, "UnknownError"),
            "DELETE /api/credential/cred_2" => {
                kept.lock().unwrap().clear();
                Reply::Json(204, Value::Null)
            }
            _ => error(404, "NotFound"),
        }
    });
    let (_connections, engine) = connect(&server);
    let found = engine.connector("notes", Some(&CanonicalDirectory::new("/a").unwrap())).unwrap().unwrap();
    assert_eq!(found.why(), Some("[codepuppy:auth] sign in first"));
    assert_eq!(engine.is_signed_in(&found), Ok(false), "what expired signs nobody in");

    let refused = Err(SignInRefusal::Said("[codepuppy:invalid_client] Client registration rejected (HTTP 400)".into()));
    assert_eq!(engine.start_sign_in(&found, false), refused);
    let sign_in = engine.start_sign_in(&found, false).unwrap();
    assert!(sign_in.takes_page);
    let of_another = Err(SignInRefusal::Said("This URL belongs to a different sign-in".into()));
    assert_eq!(engine.hand_in_page(&sign_in, "http://127.0.0.1:1/back?code=other"), of_another);
    engine.hand_in_page(&sign_in, "http://127.0.0.1:1/back?code=c").unwrap();
    let denied = SignInState::Failed("[codepuppy:access_denied] The user said no".into());
    assert_eq!(engine.sign_in_state(&sign_in), Ok(denied));

    // Whatever is left of it is taken for a sign-in that is still there.
    let does = |engine: &EngineConnectionHandle| {
        let before = server.lines().len();
        let out = engine.sign_out(&found);
        let lines = server.lines().split_off(before);
        let names = lines.iter().filter(|line| !line.starts_with("GET")).map(|line| line.split('?').next().unwrap());
        (out, names.map(|line| line.rsplit('/').next().unwrap().to_owned()).collect::<Vec<_>>())
    };
    let done = || ["disconnect", "cred_2", "connect"].map(String::from).to_vec();
    assert_eq!(does(&engine), (Err(EngineReadError::Refused), done()));
    clings.store(false, Ordering::SeqCst);
    // Nobody told the service of the older one, and this engine has no way to say what it heard of the other.
    assert_eq!(does(&engine), (Ok(false), done()));
    assert_eq!(does(&engine), (Ok(false), ["disconnect", "connect"].map(String::from).to_vec()), "nothing is left");
}

/// A reduced answer of the real extension (`packages/ext/src/policy/inventory.ts`).
#[test]
fn the_tools_of_the_connectors_are_read_with_the_rule_each_goes_by() {
    let server = LoopbackServer::start(|request| {
        assert_eq!(request.line(), "POST /api/rpc/codepuppy.tool-policy/inventory?location%5Bdirectory%5D=%2Fa");
        let tool = |source: &str, origin: &str, name: &str, state: &str| {
            json!({
                "canonical": format!("{source}:{origin}:{name}"), "technicalId": name,
                "identity": { "source": source, "origin": origin, "name": name },
                "effective": { "state": state, "reason": { "kind": "default" } },
            })
        };
        let service =
            |source: &str, origin: &str, tools: Value| json!({ "source": source, "origin": origin, "tools": tools });
        let services = json!([
            service("builtin", "codepuppy", json!([tool("builtin", "codepuppy", "read", "enabled")])),
            service(
                "mcp",
                "notes",
                json!([tool("mcp", "notes", "search", "ask"), tool("mcp", "notes", "drop", "disabled")])
            ),
        ]);
        Reply::Json(200, json!({ "output": { "services": services } }))
    });
    let (_connections, engine) = connect(&server);
    let tools = engine.connector_tools(&CanonicalDirectory::new("/a").unwrap()).unwrap();
    let told: Vec<_> = tools["notes"].iter().map(|tool| (tool.name.as_str(), tool.rule)).collect();
    assert_eq!(told, [("search", ToolPolicyState::Ask), ("drop", ToolPolicyState::Disabled)]);
    assert_eq!(tools.len(), 1, "the tools of the engine are no connector's");
}

#[test]
fn files_are_searched_by_name_in_the_folder_of_the_window() {
    let server = LoopbackServer::start(|request| {
        let (path, query) = request.target.split_once('?').unwrap_or((&request.target, ""));
        assert_eq!(path, "/api/fs/find");
        for asked in ["query=week%20plan", "type=file", "limit=20", "location%5Bdirectory%5D=%2Fwork%2Fa"] {
            assert!(query.split('&').any(|part| part == asked), "{asked} in {query}");
        }
        let found =
            [json!({ "path": "docs/week plan.md", "type": "file" }), json!({ "path": "plan.txt", "type": "file" })];
        Reply::Json(200, json!({ "location": { "directory": "/work/a" }, "data": found }))
    });
    let connections = EngineConnections::new();
    let handle = connections.open(external(&server, 1)).unwrap();
    let folder = CanonicalDirectory::new("/work/a").unwrap();
    assert_eq!(handle.files_named(&folder, "week plan").unwrap(), ["docs/week plan.md", "plan.txt"]);
}
