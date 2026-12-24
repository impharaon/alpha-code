use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Instant;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_session::timeline::{EventSeq, HistoryExecution, SessionTimeline};
use codepuppy_session::tool_display::TrustedToolBindings;
use codepuppy_session::{ExecutionStatus, ListedProject};
use serde_json::{Value, json};

use super::*;
use crate::client::NotSentReason;
use crate::sse::EngineLiveNotification;
use crate::test_support::{LoopbackServer, Reply, error};

const SOON: Duration = Duration::from_secs(5);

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

fn external(server: &LoopbackServer, generation: u64) -> ConnectionSpec {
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
                let state = ["pending", "complete"][polls.fetch_add(1, Ordering::SeqCst)];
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
    assert_eq!(engine.start_sign_in(&here), Err(EngineReadError::Refused), "nothing to sign in to");
    engine.disconnect_connector(&here).unwrap();
    assert_eq!(switched_off.load(Ordering::SeqCst), 1, "in the folder it was found in");

    let found = engine.connector("notes", None).unwrap().expect("a folder of this engine has it");
    assert_eq!(found.state, ConnectorState::NeedsAuth);
    engine.connect_connector(&found).unwrap();
    assert_eq!(engine.disconnect_connector(&found), Err(EngineReadError::Refused), "that would be a sign-out");
    let sign_in = engine.start_sign_in(&found).unwrap();
    assert_eq!(sign_in.page, "https://sign.in/?state=s");
    assert!(!format!("{sign_in:?}").contains("state=s"));
    assert_eq!(engine.sign_in_state(&sign_in), Ok(SignInState::Pending));
    assert_eq!(engine.sign_in_state(&sign_in), Ok(SignInState::Complete));
    engine.cancel_sign_in(&sign_in).unwrap();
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
