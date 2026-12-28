use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, Sender};

use codepuppy_contracts::entities::{
    AccountEpoch, EngineGeneration, PackageId, ServerEndpoint, ServerOwner, WslPathMapping,
};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_contracts::session::{InstallCall, InstallStage};
use codepuppy_session::timeline::{
    HistorySnapshot, MessageRole, PartContent, SessionTimeline, Span, TimelineEvent, TokenCount, TurnPhase,
};
use codepuppy_session::tool_display::{ToolProvenance, TrustedToolBindings};
use codepuppy_session::{ExecutionStatus, InboxEvent, OwnTools};
use serde_json::{Value, json};

use super::*;
use crate::client::{ClientTimeouts, EngineEndpoint};
use crate::connection::DirectoryTranslator;
use crate::session_shapes::{ToolDisplays, project_history};
use crate::test_support::{LoopbackServer, Reply, error, eventually};

const SOON: Duration = Duration::from_secs(30);

// ── the parser ──────────────────────────────────────────────────────────────────────────────

fn parse(chunks: impl IntoIterator<Item = impl AsRef<[u8]>>) -> Vec<SseFrame> {
    let mut parser = SseParser::new();
    chunks.into_iter().flat_map(|chunk| parser.push(chunk.as_ref()).unwrap()).collect()
}

fn frame(id: Option<&str>, event: Option<&str>, data: &str) -> SseFrame {
    SseFrame { id: id.map(str::to_owned), event: event.map(str::to_owned), data: data.to_owned() }
}

#[test]
fn a_stream_parses_the_same_however_it_is_split() {
    let stream = "\u{feff}: hello\n\ndata: {\"a\":1}\n\nid: 7\nevent: note\ndata: erste\ndata:  zweite ü\nretry: 5\n\n\
                  data\ndata\n\nevent: dropped\n\nid: b\0d\ndata:x\n\nid\ndata: y\n\ndata: unfinished\n";
    let expected = vec![
        frame(None, None, "{\"a\":1}"),
        frame(Some("7"), Some("note"), "erste\n zweite ü"),
        frame(Some("7"), None, "\n"),
        frame(Some("7"), None, "x"),
        frame(None, None, "y"),
    ];
    assert_eq!(parse([stream]), expected);
    for ending in ["\r\n", "\r"] {
        let stream = stream.replace('\n', ending);
        assert_eq!(parse(stream.as_bytes().chunks(1)), expected, "{ending:?} byte by byte");
        assert_eq!(parse(stream.as_bytes().chunks(7)), expected, "{ending:?} in sevens");
    }
}

#[test]
fn an_endless_event_is_refused_instead_of_collected() {
    let mut parser = SseParser::new();
    let chunk = vec![b'x'; 1024 * 1024];
    let refused = (0..20).find_map(|_| parser.push(&chunk).err());
    assert_eq!(refused, Some(OversizedEvent));
}

// ── the subscription ────────────────────────────────────────────────────────────────────────

const QUICK: ClientTimeouts = ClientTimeouts {
    connect: Duration::from_millis(500),
    write: Duration::from_millis(500),
    answer: Duration::from_millis(500),
    stream_idle: Duration::from_secs(20),
};

/// A server whose event streams are fed by the returned senders, one per connection.
fn event_server(streams: usize) -> (LoopbackServer, VecDeque<Sender<String>>) {
    let (feeds, events): (VecDeque<_>, VecDeque<Receiver<String>>) = (0..streams).map(|_| mpsc::channel()).unzip();
    let events = Mutex::new(events);
    let server = LoopbackServer::start(move |_| match events.lock().unwrap().pop_front() {
        Some(events) => Reply::Events(events),
        None => error(503, "Unavailable"),
    });
    (server, feeds)
}

fn projector() -> EventProjector {
    projector_for(&ServerOwner::External, Vec::new())
}

fn projector_for(owner: &ServerOwner, mappings: Vec<WslPathMapping>) -> EventProjector {
    EventProjector::new(EngineGeneration::new(3), AccountEpoch::new(5), DirectoryTranslator::new(owner, mappings))
}

fn subscription(server: &LoopbackServer) -> EngineSubscription {
    let endpoint = EngineEndpoint::parse(&ServerEndpoint::new(server.url()).unwrap()).unwrap();
    EngineSubscription::new(EngineHttpClient::new(endpoint, None, QUICK), Arc::new(Mutex::new(projector())))
}

fn send(feed: &Sender<String>, id: &str, kind: &str, data: Value) {
    let event = json!({ "id": id, "type": kind, "created": 1, "data": data });
    feed.send(format!("data: {event}\n\n")).unwrap();
}

fn next(stream: &EngineEventStream) -> EngineLiveNotification {
    stream.recv_timeout(SOON).expect("a notification")
}

#[test]
fn every_subscriber_shares_one_stream() {
    let (server, feeds) = event_server(2);
    let subscription = subscription(&server);
    let first = subscription.subscribe();
    send(&feeds[0], "evt_1", "server.connected", json!({}));
    assert_eq!(next(&first), EngineLiveNotification::Connected);
    assert!(subscription.wait_connected(SOON));
    let second = subscription.subscribe();
    let third = subscription.subscribe();
    assert_eq!(next(&second), EngineLiveNotification::Connected, "told although it joined late");
    assert_eq!(next(&third), EngineLiveNotification::Connected);
    drop(third);
    send(&feeds[0], "evt_2", "model.updated", json!({}));
    assert_eq!(next(&first), EngineLiveNotification::ModelsChanged);
    assert_eq!(next(&second), EngineLiveNotification::ModelsChanged);
    assert_eq!(server.lines(), ["GET /api/event"]);
    assert_eq!(subscription.cursor(), EventCursor::new("evt_2"));
}

#[test]
fn a_broken_stream_reopens_after_its_cursor_and_reports_the_gap() {
    let (server, mut feeds) = event_server(2);
    let subscription = subscription(&server);
    let stream = subscription.subscribe();
    let feed = feeds.pop_front().unwrap();
    send(&feed, "evt_1", "server.connected", json!({}));
    feed.send(String::from("id: 41\ndata: {\"id\":\"evt_2\",\"type\":\"model.updated\",\"data\":{}}\n\n")).unwrap();
    assert_eq!(next(&stream), EngineLiveNotification::Connected);
    assert_eq!(next(&stream), EngineLiveNotification::ModelsChanged);
    drop(feed);
    let cursor = EventCursor::new("41");
    assert!(cursor.is_some());
    assert_eq!(next(&stream), EngineLiveNotification::Disconnected { cursor: cursor.clone() });
    send(&feeds[0], "evt_9", "server.connected", json!({}));
    assert_eq!(next(&stream), EngineLiveNotification::Connected);
    assert_eq!(next(&stream), EngineLiveNotification::GapDetected { cursor });
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].header("last-event-id"), None);
    assert_eq!(requests[1].header("last-event-id"), Some("41"), "the stream's own id wins over the event's");
}

/// Nobody knows what an event said that is no JSON. It is missing like one that never came, and the stream goes on.
#[test]
fn an_event_that_cannot_be_read_is_a_gap() {
    let (server, feeds) = event_server(1);
    let subscription = subscription(&server);
    let stream = subscription.subscribe();
    send(&feeds[0], "evt_1", "server.connected", json!({}));
    feeds[0].send(String::from("data: {\"id\":\"evt_2\",\"type\":\"permission.asked\",\"da\n\n")).unwrap();
    send(&feeds[0], "evt_3", "model.updated", json!({}));
    let heard: Vec<_> = (0..3).filter_map(|_| stream.recv_timeout(Duration::from_secs(2))).collect();
    let cursor = EventCursor::new("evt_1");
    assert_eq!(
        heard,
        [
            EngineLiveNotification::Connected,
            EngineLiveNotification::GapDetected { cursor },
            EngineLiveNotification::ModelsChanged
        ]
    );
}

#[test]
fn stopping_breaks_a_waiting_read_and_closes_every_subscriber() {
    let (server, feeds) = event_server(1);
    let subscription = subscription(&server);
    let stream = subscription.subscribe();
    send(&feeds[0], "evt_1", "server.connected", json!({}));
    assert_eq!(next(&stream), EngineLiveNotification::Connected);
    let started = Instant::now();
    subscription.stop();
    assert!(started.elapsed() < Duration::from_millis(500), "{:?}", started.elapsed());
    assert_eq!(next(&stream), EngineLiveNotification::Closed { reason: SubscriptionEnd::Stopped });
    assert_eq!(stream.recv_timeout(SOON), None, "returns at once");
    assert!(stream.is_ended() && !subscription.is_connected());
    let late = subscription.subscribe();
    assert_eq!(next(&late), EngineLiveNotification::Closed { reason: SubscriptionEnd::Stopped });
    // The server sees its connection close.
    eventually("the socket closed", || feeds[0].send(String::from(": still there\n\n")).is_err());
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn a_refused_credential_ends_the_subscription_and_an_absent_server_does_not() {
    let refusing = LoopbackServer::start(|_| error(401, "UnauthorizedError"));
    let ended = subscription(&refusing);
    let stream = ended.subscribe();
    assert_eq!(next(&stream), EngineLiveNotification::Closed { reason: SubscriptionEnd::Unauthorized });
    assert!(!ended.wait_connected(SOON));
    assert_eq!(refusing.requests().len(), 1, "a refused credential is not tried again");

    let starting = LoopbackServer::start(|_| error(503, "Unavailable"));
    let waiting = subscription(&starting);
    let _stream = waiting.subscribe();
    eventually("tried again", || starting.requests().len() >= 3);
    let started = Instant::now();
    waiting.stop();
    assert!(started.elapsed() < Duration::from_millis(500), "a pause ends with the subscription");
}

#[test]
fn a_subscriber_that_stops_reading_loses_its_backlog_and_is_told() {
    let queue = Queue::default();
    let cursor = EventCursor::new("evt_5");
    for _ in 0..QUEUE_CAPACITY {
        queue.push(EngineLiveNotification::ModelsChanged, Duration::ZERO, None);
    }
    queue.push(EngineLiveNotification::Connected, Duration::from_millis(10), cursor.as_ref());
    let items: Vec<_> = lock(&queue.state).items.iter().cloned().collect();
    assert_eq!(items, [EngineLiveNotification::GapDetected { cursor }, EngineLiveNotification::Connected]);
}

// ── the projection ──────────────────────────────────────────────────────────────────────────
// Event and message shapes: packages/schema/src/{session-event,session-message,permission}.ts,
// inbox and permission bodies as recorded from the in-tree engine (2.2.5).

const SESSION: &str = "ses_1";

fn event(id: &str, kind: &str, mut data: Value) -> Value {
    data["sessionID"] = json!(SESSION);
    json!({ "id": id, "type": kind, "created": 1, "location": { "directory": "/work" }, "data": data })
}

/// The same event at `at`, in milliseconds.
fn at(at: i64, mut event: Value) -> Value {
    event["created"] = json!(at);
    event
}

fn display(source: &str, name: &str) -> Value {
    json!({ "codepuppyDisplay": {
        "identity": { "source": source, "origin": "opencode", "name": name },
        "technicalId": name, "authority": { "kind": "not-asserted" }, "location": { "kind": "local" },
    } })
}

fn turn_events() -> Vec<Value> {
    let step = |mut data: Value| {
        data["assistantMessageID"] = json!("msg_b");
        data
    };
    let turn = vec![
        event(
            "evt_01",
            "session.inbox.enqueued",
            json!({ "inboxID": "msg_a", "item": {
            "type": "user", "delivery": "queue",
            "payload": { "text": "fix it", "files": [
                { "data": "aGk=", "mime": "text/plain", "name": "a.txt", "source": { "type": "inline" } },
                { "data": "", "mime": "image/png", "source": { "type": "uri", "uri": "file:///work/b.png" } },
            ] },
        } }),
        ),
        event("evt_02", "session.execution.started", json!({})),
        event("evt_03", "session.inbox.delivered", json!({ "inboxID": "msg_a" })),
        event(
            "evt_04",
            "session.step.started",
            step(json!({ "agent": "build", "model": { "id": "flash", "providerID": "deepseek" }, "started": 3950 })),
        ),
        event("evt_05", "session.reasoning.started", step(json!({ "ordinal": 0 }))),
        event("evt_06", "session.reasoning.delta", step(json!({ "ordinal": 0, "delta": "thin" }))),
        event("evt_07", "session.reasoning.ended", step(json!({ "ordinal": 0, "text": "thinking" }))),
        event("evt_08", "session.text.started", step(json!({ "ordinal": 0 }))),
        event("evt_09", "session.text.delta", step(json!({ "ordinal": 0, "delta": "Look" }))),
        event("evt_10", "session.text.delta", step(json!({ "ordinal": 0, "delta": "ing" }))),
        event("evt_11", "session.text.ended", step(json!({ "ordinal": 0, "text": "Looking" }))),
        event("evt_12", "session.tool.input.started", step(json!({ "id": "call_1", "name": "shell" }))),
        event("evt_13", "session.tool.input.ended", step(json!({ "id": "call_1", "text": "{}" }))),
        event(
            "evt_14",
            "session.tool.called",
            step(json!({ "id": "call_1", "input": { "command": "ls" }, "executed": false })),
        ),
        event(
            "evt_15",
            "session.tool.progress",
            step(json!({ "id": "call_1", "metadata": display("builtin", "shell") })),
        ),
        event(
            "evt_16",
            "session.tool.success",
            step(json!({
                "id": "call_1", "content": [{ "type": "text", "text": "a.txt" }], "metadata": display("builtin", "shell"), "executed": false,
            })),
        ),
        event("evt_17", "session.step.ended", step(json!({ "finish": "stop", "cost": 0.01, "tokens": tokens() }))),
        event(
            "evt_18",
            "session.execution.failed",
            json!({ "error": { "type": "provider.auth", "message": "no key" } }),
        ),
    ];
    // One a second.
    (1_i64..).zip(turn).map(|(second, event)| at(second * 1_000, event)).collect()
}

fn tokens() -> Value {
    json!({ "input": 500, "output": 40, "reasoning": 2, "cache": { "read": 200, "write": 300 } })
}

/// The same turn as the engine stores it, oldest first.
fn turn_history() -> Vec<Value> {
    vec![
        json!({ "id": "msg_00", "type": "agent-switched", "agent": "build" }),
        json!({ "id": "msg_a", "type": "user", "text": "fix it", "files": [
            { "data": "aGk=", "mime": "text/plain", "name": "a.txt", "source": { "type": "inline" } },
            { "data": "", "mime": "image/png", "source": { "type": "uri", "uri": "file:///work/b.png" } },
        ], "time": { "created": 3000 } }),
        json!({ "id": "msg_b", "type": "assistant", "agent": "build", "model": { "id": "flash", "providerID": "deepseek" },
            "time": { "created": 3950, "completed": 17000 }, "tokens": tokens(), "content": [
            { "type": "reasoning", "text": "thinking", "time": { "created": 5000, "completed": 7000 } },
            { "type": "text", "text": "Looking" },
            { "type": "tool", "id": "call_1", "name": "shell", "state": {
                "status": "completed", "input": { "command": "ls" }, "metadata": display("builtin", "shell"),
                "content": [{ "type": "text", "text": "a.txt" }],
            }, "time": { "created": 12000, "ran": 14000, "completed": 16000 } },
        ] }),
        json!({ "id": "msg_18", "type": "idle", "outcome": "failed", "time": { "created": 18000 },
            "error": { "type": "provider.auth", "message": "no key" } }),
    ]
}

/// Some services repeat the key they refuse. What a chat shows and keeps of a failed answer is without it.
#[test]
fn a_failed_answer_does_not_repeat_a_key() {
    let said = json!({ "type": "provider.auth", "message": "Incorrect API key provided: sk-proj-Secret1234." });
    let Some(codepuppy_session::timeline::PartPayload::TurnError(error)) =
        crate::session_shapes::error_payload(Some(&said))
    else {
        panic!("it says why")
    };
    assert!(error.message.starts_with("Incorrect API key provided: "), "{}", error.message);
    assert!(!error.message.contains("Secret1234"), "{}", error.message);
}

/// Applies what the projector says to a real timeline.
fn timeline_of(projector: &mut EventProjector, events: &[Value]) -> SessionTimeline {
    timeline_with(&TrustedToolBindings::default(), projector, events)
}

/// The same where the tools of `own` are the application's.
fn timeline_with(own: &TrustedToolBindings, projector: &mut EventProjector, events: &[Value]) -> SessionTimeline {
    let mut timeline = SessionTimeline::new(SessionId::new(SESSION).unwrap());
    for event in events {
        for item in projector.project(event) {
            if let EngineLiveNotification::SessionEvent { event, .. } = item {
                timeline.apply_live(event, own);
            }
        }
    }
    timeline
}

/// Messages without their sequence numbers.
fn shown(timeline: &SessionTimeline) -> Vec<Value> {
    timeline
        .messages()
        .iter()
        .map(|message| {
            let parts: Vec<_> =
                message.parts.iter().map(|part| json!([part.id.as_str(), format!("{:?}", part.content)])).collect();
            let turn = message.turn_id.as_ref().map(|turn| turn.as_str().to_owned());
            let facts = format!("{:?}", message.facts);
            json!([message.id.as_str(), format!("{:?}", message.role), turn, facts, parts])
        })
        .collect()
}

#[test]
fn a_turn_reads_the_same_from_the_live_stream_and_from_the_history() {
    let live = timeline_of(&mut projector(), &turn_events());
    let (messages, turns) = project_history(&turn_history(), &ToolDisplays::default());
    assert_eq!(turns.current(), None, "the failure ended the turn");
    let mut stored = SessionTimeline::new(SessionId::new(SESSION).unwrap());
    let snapshot = HistorySnapshot {
        generation: EngineGeneration::new(3),
        seq: codepuppy_session::timeline::EventSeq::new(1),
        messages,
        execution: codepuppy_session::timeline::HistoryExecution::Idle,
        inbox: Vec::new(),
        checkpoint: None,
        last_agent: None,
        last_model: None,
    };
    stored.apply_history(snapshot, &TrustedToolBindings::default());
    assert_eq!(shown(&live), shown(&stored));
    let ids: Vec<_> = live.messages().iter().map(|message| message.id.as_str()).collect();
    assert_eq!(ids, ["msg_a", "msg_b", "msg_18"]);
    let parts: Vec<_> = live.messages()[1].parts.iter().map(|part| part.id.as_str()).collect();
    assert_eq!(parts, ["msg_b:reasoning:0", "msg_b:text:0", "tool:call_1"]);

    // It says when everything was, and who wrote the answer with how much.
    let [asked, answer, _] = live.messages() else { panic!("{live:?}") };
    assert_eq!(asked.facts.time, Span::begun(UtcTimestamp::from_epoch_millis(3_000)));
    assert_eq!((answer.facts.time.millis(), answer.facts.agent.as_deref()), (Some(13_050), Some("build")));
    let model = answer.facts.model.as_ref().unwrap();
    assert_eq!((model.provider_id.as_str(), model.model_id.as_str()), ("deepseek", "flash"));
    let took = TokenCount { input: 500, output: 40, reasoning: 2, cache_read: 200, cache_write: 300 };
    assert_eq!(answer.facts.tokens, Some(took));
    let took = answer.parts.iter().map(|part| match &part.content {
        PartContent::Reasoning(thought) => thought.time.millis(),
        PartContent::ToolCall(call) => call.display.facts.time.millis(),
        _ => None,
    });
    assert_eq!(took.collect::<Vec<_>>(), [Some(2_000), None, Some(2_000)], "a call counts from when it ran");
    let turn = live.turn_facts(&asked.id);
    assert_eq!((turn.time.millis(), turn.agent.as_deref()), (Some(15_000), Some("build")), "until it broke off");
}

/// Whatever ends an answer, the time it ended is known: the engine says so in its history.
#[test]
fn an_answer_ends_with_its_step_with_the_next_one_and_with_the_turn() {
    let step = |kind: &str, id: &str, mut data: Value| {
        data["assistantMessageID"] = json!(id);
        event("evt_s", kind, data)
    };
    let begins = |id: &str| step("session.step.started", id, json!({ "agent": "build", "started": 1_000 }));
    let ended_at = |events: Vec<Value>| {
        let mut projector = projector();
        let started = at(500, event("evt_e", "session.execution.started", json!({})));
        let begun = at(1_000, begins("msg_b"));
        let events: Vec<_> = [started, begun].into_iter().chain(events).collect();
        let timeline = timeline_of(&mut projector, &events);
        let ended = timeline.messages()[0].facts.time.ended;
        (ended.map(|at| at.epoch_millis()), timeline.messages()[0].parts.len())
    };
    let over = |kind: &str, data: Value| at(4_000, event("evt_o", kind, data));
    let stopped = json!({ "type": "aborted", "message": "Step interrupted" });
    let refused = json!({ "type": "provider.auth", "message": "no key" });
    for (events, wanted) in [
        (vec![at(4_000, step("session.step.ended", "msg_b", json!({ "finish": "stop" })))], (Some(4_000), 0)),
        // It is no error that the user stopped it.
        (vec![at(4_000, step("session.step.failed", "msg_b", json!({ "error": stopped })))], (Some(4_000), 0)),
        (vec![at(4_000, step("session.step.failed", "msg_b", json!({ "error": refused })))], (Some(4_000), 1)),
        (vec![at(4_000, begins("msg_c"))], (Some(4_000), 0)),
        (vec![over("session.execution.succeeded", json!({}))], (Some(4_000), 0)),
        (vec![over("session.execution.interrupted", json!({ "reason": "user" }))], (Some(4_000), 0)),
        // The engine goes on with it when it is back.
        (vec![over("session.execution.interrupted", json!({ "reason": "shutdown" }))], (None, 0)),
        // The step is tried again.
        (
            vec![
                at(4_000, step("session.step.failed", "msg_b", json!({ "error": refused }))),
                at(5_000, begins("msg_b")),
            ],
            (None, 0),
        ),
    ] {
        assert_eq!(ended_at(events.clone()), wanted, "{events:?}");
    }
}

#[test]
fn a_command_says_what_it_is_for_and_a_call_that_failed_what_it_was_about() {
    let call = |id: &str, name: &str, input: Value, error: Option<&str>| {
        let data = |mut data: Value| {
            data["assistantMessageID"] = json!("msg_b");
            data["id"] = json!(id);
            data
        };
        let metadata = display("builtin", name);
        let (kind, end) = match error {
            Some(error) => {
                ("session.tool.failed", json!({ "error": { "type": "x", "message": error }, "metadata": metadata }))
            }
            None => ("session.tool.success", json!({ "content": [], "metadata": metadata })),
        };
        vec![
            event("evt_1", "session.tool.input.started", data(json!({ "name": name }))),
            event("evt_2", "session.tool.called", data(json!({ "input": input }))),
            event("evt_3", kind, data(end)),
        ]
    };
    let said = |events: &[Value]| {
        let timeline = timeline_of(&mut projector(), events);
        let PartContent::ToolCall(call) = &timeline.messages()[0].parts[0].content else { panic!("{timeline:?}") };
        let shown = &call.display;
        (shown.summary.clone(), shown.facts.purpose.clone(), shown.facts.error.clone())
    };
    let some = |text: &str| Some(text.to_owned());
    let list = json!({ "command": "ls", "description": "列出文件夹里的文件" });
    assert_eq!(said(&call("c1", "shell", list, None)), (String::from("ls"), some("列出文件夹里的文件"), None));
    let todo = json!({ "path": "todo.txt" });
    let missing = "File not found: todo.txt";
    assert_eq!(said(&call("c2", "read", todo, Some(missing))), (String::from("todo.txt"), None, some(missing)));
    // What another tool calls a description is what the call is about.
    let task = json!({ "description": "查一遍数据", "prompt": "…" });
    assert_eq!(said(&call("c3", "subagent", task, None)), (String::from("查一遍数据"), None, None));
}

/// The rules of the released client, case by case (`engine-events.ts`, `nextPhase` and `phase`).
#[test]
fn what_a_turn_is_at_follows_what_the_engine_does() {
    let user = |id: &str| json!({ "inboxID": id, "item": { "type": "user", "delivery": "queue", "payload": { "text": "?" } } });
    let own =
        json!({ "inboxID": "msg_s", "item": { "type": "synthetic", "delivery": "queue", "payload": { "text": "?" } } });
    let call = |id: &str| json!({ "assistantMessageID": "msg_b", "id": id, "name": "shell", "input": {} });
    let step = || json!({ "assistantMessageID": "msg_b", "ordinal": 0, "delta": "a", "started": 1 });
    let retry = json!({ "assistantMessageID": "msg_b", "attempt": 2, "at": 1, "error": { "type": "x", "message": "overloaded" } });
    let retries = || TurnPhase::Retries { attempt: 2, message: Some(String::from("overloaded")) };
    let turn = [
        ("inbox.enqueued", own, None),
        ("inbox.enqueued", user("msg_1"), Some((TurnPhase::Admitted, 2))),
        ("inbox.enqueued", user("msg_2"), Some((TurnPhase::Admitted, 2))),
        ("inbox.cancelled", json!({ "inboxID": "msg_2" }), Some((TurnPhase::Admitted, 2))),
        ("execution.started", json!({}), Some((TurnPhase::AwaitsReply, 5))),
        ("step.started", step(), Some((TurnPhase::AwaitsReply, 5))),
        ("reasoning.started", step(), Some((TurnPhase::Writes, 7))),
        ("text.delta", step(), Some((TurnPhase::Writes, 7))),
        ("inbox.enqueued", user("msg_3"), Some((TurnPhase::Writes, 7))),
        ("tool.input.started", call("c1"), Some((TurnPhase::UsesTool, 10))),
        ("tool.called", call("c1"), Some((TurnPhase::UsesTool, 10))),
        ("tool.called", call("c2"), Some((TurnPhase::UsesTool, 12))),
        // The one that is left goes on, since when the other one began.
        ("tool.success", call("c2"), Some((TurnPhase::UsesTool, 12))),
        ("tool.failed", call("c1"), Some((TurnPhase::AwaitsReply, 14))),
        ("retry.scheduled", retry, Some((retries(), 15))),
        ("step.started", step(), Some((TurnPhase::AwaitsReply, 16))),
        ("text.delta", step(), Some((TurnPhase::Writes, 17))),
        ("execution.interrupted", json!({ "reason": "user" }), None),
        ("text.delta", step(), None),
        ("execution.started", json!({}), Some((TurnPhase::AwaitsReply, 20))),
        ("execution.succeeded", json!({}), None),
        ("inbox.enqueued", user("msg_4"), Some((TurnPhase::Admitted, 22))),
        ("inbox.cancelled", json!({ "inboxID": "msg_1" }), Some((TurnPhase::Admitted, 22))),
    ];
    let mut projector = projector();
    let mut timeline = SessionTimeline::new(SessionId::new(SESSION).unwrap());
    let mut hear = |now: i64, kind: &str, data: Value| {
        for item in projector.project(&at(now, event("evt_1", &format!("session.{kind}"), data))) {
            let EngineLiveNotification::SessionEvent { event, .. } = item else { continue };
            timeline.apply_live(event, &TrustedToolBindings::default());
        }
        timeline.phase().map(|(phase, since)| (phase.clone(), since.epoch_millis()))
    };
    for (now, (kind, data, wanted)) in (1..).zip(turn) {
        assert_eq!(hear(now, kind, data), wanted, "{now}: {kind}");
    }
    // Nothing waits any more, and what is sent next is new.
    for id in ["msg_3", "msg_4"] {
        hear(30, "inbox.cancelled", json!({ "inboxID": id }));
    }
    assert_eq!(hear(31, "inbox.cancelled", json!({ "inboxID": "msg_s" })), None);
    assert_eq!(hear(32, "inbox.enqueued", user("msg_5")), Some((TurnPhase::Admitted, 32)));
}

#[test]
fn a_command_of_the_users_own_says_how_long_it_ran() {
    // `packages/schema/src/session-event.ts`, `Shell.Started` and `Shell.Ended`.
    let shell = json!({ "id": "sh_1", "command": "sleep 2", "status": "running", "metadata": {} });
    let began = at(1_000, event("evt_1", "session.shell.started", json!({ "shell": shell })));
    let output = json!({ "output": "done", "cursor": 4, "size": 4, "truncated": false });
    let ended = at(3_000, event("evt_2", "session.shell.ended", json!({ "shell": shell, "output": output })));
    let live = timeline_of(&mut projector(), &[began, ended]);
    let stored = json!({ "id": "msg_1", "type": "shell", "command": "sleep 2", "output": output,
        "time": { "created": 1_000, "completed": 3_000 } });
    let (stored, _) = project_history(&[stored], &ToolDisplays::default());
    let times: Vec<_> = live.messages().iter().map(|message| (message.role, message.facts.time)).collect();
    assert_eq!(times, stored.iter().map(|message| (message.role, message.facts.time)).collect::<Vec<_>>());
    let over = Span {
        began: Some(UtcTimestamp::from_epoch_millis(1_000)),
        ended: Some(UtcTimestamp::from_epoch_millis(3_000)),
    };
    assert_eq!(times, [(MessageRole::User, Span { ended: None, ..over }), (MessageRole::Assistant, over)]);
}

/// Models number their calls as they like, so two chats have a call of the same number at a time, and a chat has one
/// again after a turn that was stopped. The card of each says whose tool it is, live and in a history that is read
/// meanwhile.
#[test]
fn a_call_is_never_taken_for_another_one_of_its_number() {
    let of = |session: &str, kind: &str, message: &str, mut data: Value| {
        (data["id"], data["assistantMessageID"]) = (json!("call_1"), json!(message));
        let mut event = event(&format!("evt_{message}_{kind}"), &format!("session.tool.{kind}"), data);
        event["data"]["sessionID"] = json!(session);
        event
    };
    let mut projector = projector();
    // The tools the cards of what is heard say, by their messages.
    let mut runs = |session: &str, message: &str, source: &str, name: &str| {
        let events = [
            of(session, "input.started", message, json!({ "name": name })),
            of(session, "called", message, json!({ "input": {}, "executed": false })),
            of(session, "progress", message, json!({ "metadata": display(source, name) })),
        ];
        let timeline = timeline_of(&mut projector, &events);
        let said = shown(&timeline);
        let stored = json!({ "id": message, "type": "assistant", "time": { "created": 1 }, "content": [
            { "type": "tool", "id": "call_1", "name": name, "state": { "status": "running", "input": {} } },
        ] });
        let displays = projector.displays(&SessionId::new(session).unwrap());
        (said, format!("{:?}", project_history(&[stored], &displays).0))
    };
    let tools = [("shell", "builtin"), ("notes_search", "mcp"), ("read", "builtin")];
    let [shell, search, read] = tools.map(|(name, source)| format!("{source}:opencode:{name}"));
    for (session, message, (name, source), id) in [
        ("ses_a", "msg_a", tools[0], &shell),
        ("ses_b", "msg_b", tools[1], &search),
        ("ses_b", "msg_c", tools[2], &read),
    ] {
        let (live, stored) = runs(session, message, source, name);
        assert_eq!(live.len(), 1, "{message}");
        assert!(live[0].to_string().contains(id.as_str()), "{message}: {live:?}");
        assert!(stored.contains(id.as_str()), "{message}: {stored}");
    }
}

#[test]
fn the_first_delivered_prompt_names_the_running_turn_and_a_steered_one_joins_it() {
    let mut projector = projector();
    let enqueued = |id: &str| {
        let item = json!({ "type": "user", "payload": { "text": id }, "delivery": "queue" });
        event(&format!("evt_q{id}"), "session.inbox.enqueued", json!({ "inboxID": id, "item": item }))
    };
    let delivered = |id: &str| event(&format!("evt_d{id}"), "session.inbox.delivered", json!({ "inboxID": id }));
    let mut events = vec![enqueued("msg_1"), enqueued("msg_2"), event("evt_s", "session.execution.started", json!({}))];
    events.extend([delivered("msg_1"), delivered("msg_2")]);
    let timeline = timeline_of(&mut projector, &events);
    let turns: Vec<_> =
        timeline.messages().iter().map(|message| message.turn_id.as_ref().unwrap().as_str().to_owned()).collect();
    assert_eq!(turns, ["msg_1", "msg_1"]);
    assert!(
        matches!(timeline.status(), ExecutionStatus::Running { turn_id: Some(turn) } if turn.as_str() == "msg_1"),
        "{:?}",
        timeline.status()
    );
    let interrupted = event("evt_i", "session.execution.interrupted", json!({ "reason": "shutdown" }));
    let ended = projector.project(&interrupted);
    let [EngineLiveNotification::SessionEvent { event: cut_off, .. }] = ended.as_slice() else { panic!("{ended:?}") };
    assert_eq!(cut_off.event, TimelineEvent::ExecutionCutOff, "the engine ends before the turn does");
    let resumed = projector.project(&event("evt_r", "session.execution.started", json!({})));
    let [EngineLiveNotification::SessionEvent { event, .. }, phase] = resumed.as_slice() else { panic!("{resumed:?}") };
    let is_phase = |event: &TimelineEvent| matches!(event, TimelineEvent::PhaseChanged { .. });
    assert!(matches!(phase, EngineLiveNotification::SessionEvent { event, .. } if is_phase(&event.event)));
    assert!(
        matches!(&event.event, TimelineEvent::ExecutionStarted { turn_id: Some(turn) } if turn.as_str() == "msg_1"),
        "an engine restart resumes the same turn"
    );
}

#[test]
fn a_tool_call_is_shown_once_its_provenance_is_known() {
    let started = |call: &str| {
        let data = json!({ "assistantMessageID": "msg_b", "id": call, "name": "shell" });
        event("evt_1", "session.tool.input.started", data)
    };
    let called = |call: &str| {
        let data = json!({ "assistantMessageID": "msg_b", "id": call, "input": { "command": "ls" } });
        event("evt_2", "session.tool.called", data)
    };
    let progress = |call: &str, metadata: Value| {
        event(
            "evt_3",
            "session.tool.progress",
            json!({ "assistantMessageID": "msg_b", "id": call, "metadata": metadata }),
        )
    };
    let card = |timeline: &SessionTimeline| {
        let message = timeline.messages().first()?;
        match &message.parts.first()?.content {
            PartContent::ToolCall(part) => Some(part.display.clone()),
            other => panic!("{other:?}"),
        }
    };
    let mut known = projector();
    assert_eq!(card(&timeline_of(&mut known, &[started("c1"), called("c1")])), None, "nothing vouches for it yet");
    let shown = card(&timeline_of(&mut known, &[progress("c1", display("builtin", "shell"))])).unwrap();
    assert_eq!((shown.canonical_id.as_str(), shown.provenance()), ("builtin:opencode:shell", ToolProvenance::Builtin));
    assert_eq!(shown.summary, "ls");

    let mut unknown = projector();
    let failed = event(
        "evt_4",
        "session.tool.failed",
        json!({ "assistantMessageID": "msg_b", "id": "c2", "error": { "type": "x", "message": "boom" } }),
    );
    let shown = card(&timeline_of(&mut unknown, &[started("c2"), called("c2"), failed])).unwrap();
    assert_eq!(shown.provenance(), ToolProvenance::ThirdParty);
    assert!(shown.is_metadata_only() && shown.summary.is_empty(), "{shown:?}");
}

/// What the tools of the customization centre note on their calls (`submit` of `packages/ext/src/hub-tools.ts`), read
/// as the released client reads it (`timeline-model.test.ts`: "A4", "I-10", "AC-10", "D4" and "R14 B10").
#[test]
fn a_call_that_installs_an_extension_says_which_it_is_and_how_far_it_came() {
    const TOOLS: [&str; 3] = ["codepuppy_hub_search", "codepuppy_hub_install", "codepuppy_hub_create"];
    let own =
        TrustedToolBindings::of(OwnTools { of_the_extension: TOOLS.map(String::from).into(), ..OwnTools::default() });
    let noted = |tool: &str, binding: &str, mut notes: Value| {
        let evidence = format!("sha256:{}", "a".repeat(64));
        notes["codepuppyDisplay"] = json!({
            "identity": { "source": "plugin", "origin": "/Applications/Code Puppy.app/server.js", "name": tool },
            "technicalId": tool, "location": { "kind": "local" },
            "authority": { "kind": "codepuppy-bundled", "bindingId": binding, "evidenceDigest": evidence },
        });
        notes
    };
    // `end` is what the tool told the model, or why it failed; without one it still runs.
    let read = |tool: &str, binding: &str, input: &Value, notes: &Value, end: Option<Result<&str, &str>>| {
        let metadata = noted(tool, binding, notes.clone());
        let content = json!([{ "type": "text", "text": end.and_then(Result::ok) }]);
        let error = json!({ "type": "tool.execution", "message": end.and_then(Result::err) });
        let of_call = |mut data: Value| {
            data["assistantMessageID"] = json!("msg_b");
            data["id"] = json!("call_1");
            data
        };
        let mut events = vec![
            event("evt_1", "session.tool.input.started", of_call(json!({ "name": tool }))),
            event("evt_2", "session.tool.called", of_call(json!({ "input": input }))),
            // First whose tool it is, and then what it notes.
            event("evt_3", "session.tool.progress", of_call(json!({ "metadata": noted(tool, binding, json!({})) }))),
            event("evt_4", "session.tool.progress", of_call(json!({ "metadata": metadata }))),
        ];
        let mut state = json!({ "status": "running", "input": input, "metadata": metadata });
        match end {
            None => {}
            Some(Ok(_)) => {
                let data = of_call(json!({ "content": content, "metadata": metadata }));
                events.push(event("evt_5", "session.tool.success", data));
                (state["status"], state["content"]) = (json!("completed"), content);
            }
            Some(Err(_)) => {
                let data = of_call(json!({ "error": error, "metadata": metadata }));
                events.push(event("evt_5", "session.tool.failed", data));
                (state["status"], state["error"]) = (json!("error"), error);
            }
        }
        let tool = json!({ "type": "tool", "id": "call_1", "name": tool, "state": state,
            "time": { "created": 1, "ran": 1 } });
        let answer = json!({ "id": "msg_b", "type": "assistant", "time": { "created": 1 }, "content": [tool] });
        let (messages, _) = project_history(&[answer], &ToolDisplays::default());
        let mut stored = SessionTimeline::new(SessionId::new(SESSION).unwrap());
        let snapshot = HistorySnapshot {
            generation: EngineGeneration::new(3),
            seq: codepuppy_session::timeline::EventSeq::new(1),
            messages,
            execution: codepuppy_session::timeline::HistoryExecution::Idle,
            inbox: Vec::new(),
            checkpoint: None,
            last_agent: None,
            last_model: None,
        };
        stored.apply_history(snapshot, &own);
        let [live, stored] = [timeline_with(&own, &mut projector(), &events), stored].map(|timeline| {
            let PartContent::ToolCall(call) = &timeline.messages()[0].parts[0].content else { panic!("{timeline:?}") };
            call.display.facts.install.clone().map(|install| *install)
        });
        assert_eq!(live, stored, "{input} {notes}");
        live
    };
    const OWN: &str = "plugin:codepuppy-ext";
    let search = |end| read(TOOLS[0], OWN, &json!({ "query": "playwright" }), &json!({}), end);
    let searches = InstallCall {
        name: String::from("playwright"),
        source: None,
        request: None,
        package: None,
        is_for_project: false,
        stage: InstallStage::Searches,
    };
    assert_eq!(search(None), Some(searches.clone()));
    assert_eq!([search(Some(Ok("found 3"))), search(Some(Err("Search aborted")))], [None, None], "a step like any");

    let id = json!({ "id": "cand_abc123" });
    let named = json!({ "name": "GitHub", "source": "catalog" });
    let (asks, sent) = (json!({ "install": named, "stage": "awaiting-approval" }), "submitted; result pending");
    let taken =
        |stage: &str| json!({ "install": named, "requestId": "req_1", "packageId": "mcp:github", "stage": stage });
    let of_github = |request: bool, stage: InstallStage| InstallCall {
        name: String::from("GitHub"),
        source: Some(String::from("catalog")),
        request: request.then(|| String::from("req_1")),
        package: request.then(|| PackageId::new("mcp:github").unwrap()),
        stage,
        ..searches.clone()
    };
    let failed = |why: &str| InstallStage::Failed(Some(why.to_owned()));
    let two = "not installed: invalid-draft; loopbackPorts, appEndpoints and setup go on a package with exactly one \
               local MCP server, and this one has none or more than one.";
    for (notes, end, wanted) in [
        (&asks, None, of_github(false, InstallStage::Asks)),
        (&asks, Some(Err("The user declined this tool call")), of_github(false, InstallStage::Declined)),
        (&asks, Some(Err("Tool execution aborted")), of_github(false, InstallStage::Failed(None))),
        (&taken("submitted"), None, of_github(true, InstallStage::Submitted)),
        // It waited for as long as it does, and does not know.
        (&taken("submitted"), Some(Ok(sent)), of_github(true, InstallStage::Unsaid)),
        (&taken("submitted"), Some(Err("Tool execution aborted")), of_github(true, InstallStage::Failed(None))),
        (&taken("committed"), Some(Ok("GitHub is installed")), of_github(true, InstallStage::Committed)),
        (&taken("failed"), Some(Ok("not installed: source-changed")), of_github(true, failed("source-changed"))),
        (&taken("failed"), Some(Ok(two)), of_github(true, failed("invalid-draft"))),
        // Nothing was noted yet. What it was called with is no name.
        (&json!({}), None, InstallCall { name: String::new(), stage: InstallStage::Submitted, ..searches.clone() }),
        (
            &json!({}),
            Some(Err("not installed: invalid-connector; setup holds only app, addon and finalStep.")),
            InstallCall { name: String::new(), stage: failed("invalid-connector"), ..searches.clone() },
        ),
    ] {
        assert_eq!(read(TOOLS[1], OWN, &id, notes, end), Some(wanted), "{notes} {end:?}");
    }
    let here = json!({ "id": "cand_abc123", "scope": "this-project" });
    let here = read(TOOLS[1], OWN, &here, &taken("committed"), Some(Ok("installed")));
    assert_eq!(here, Some(InstallCall { is_for_project: true, ..of_github(true, InstallStage::Committed) }));
    let made = json!({ "name": "my-report", "files": [{ "path": "SKILL.md", "text": "private" }] });
    let made = read(TOOLS[2], OWN, &made, &json!({}), Some(Ok("not installed: transaction-failed"))).unwrap();
    assert_eq!((made.name.as_str(), made.stage), ("my-report", failed("transaction-failed")));

    // One that is called the same and is not ours says nothing.
    assert_eq!(read(TOOLS[1], "plugin:other", &id, &taken("committed"), Some(Ok("installed"))), None);
    assert_eq!(read("codepuppy_hub_status", OWN, &id, &taken("committed"), Some(Ok("installed"))), None);
}

#[test]
fn a_delivery_whose_content_was_missed_asks_for_the_history() {
    let mut projector = projector();
    let items = projector.project(&event("evt_1", "session.inbox.delivered", json!({ "inboxID": "msg_x" })));
    let session = SessionId::new(SESSION).unwrap();
    let [EngineLiveNotification::SessionEvent { event: live, .. }, last] = items.as_slice() else {
        panic!("{items:?}")
    };
    assert!(matches!(&live.event, TimelineEvent::Inbox(InboxEvent::Delivered { id }) if id.as_str() == "msg_x"));
    assert_eq!(last, &EngineLiveNotification::HistoryRequired { session: session.clone() });

    // Known from a history read, the same delivery is a message.
    let item = json!({ "id": "msg_y", "type": "user", "payload": { "text": "later" }, "delivery": "queue" });
    projector.adopt_history(&session, &[item], None);
    let items = projector.project(&event("evt_2", "session.inbox.delivered", json!({ "inboxID": "msg_y" })));
    assert!(
        items.iter().any(|item| matches!(item, EngineLiveNotification::SessionEvent { event, .. }
            if matches!(&event.event, TimelineEvent::MessageStarted { message_id, .. } if message_id.as_str() == "msg_y"))),
        "{items:?}"
    );
    assert!(!items.contains(&EngineLiveNotification::HistoryRequired { session: session.clone() }));

    let reverted = projector.project(&event("evt_3", "session.revert.committed", json!({ "to": "msg_x" })));
    let [EngineLiveNotification::SessionEvent { event: live, .. }, last] = reverted.as_slice() else {
        panic!("{reverted:?}")
    };
    assert!(matches!(&live.event, TimelineEvent::HistoryCut { message_id } if message_id.as_str() == "msg_x"));
    assert_eq!(last, &EngineLiveNotification::HistoryRequired { session });
}

#[test]
fn a_chat_that_is_taken_back_and_forward_again_says_where_it_is() {
    let mut projector = projector();
    let mut moved = |kind: &str, data: Value| {
        let items = projector.project(&event("evt_1", kind, data));
        let [EngineLiveNotification::SessionEvent { event: live, .. }] = items.as_slice() else { panic!("{items:?}") };
        let TimelineEvent::CheckpointMoved { message_id } = &live.event else { panic!("{live:?}") };
        message_id.as_ref().map(|id| id.as_str().to_owned())
    };
    // `packages/schema/src/session-event.ts`, `RevertEvent.Staged`.
    let staged = json!({ "revert": { "messageID": "msg_x", "snapshot": "4b825dc", "files": [] } });
    assert_eq!(moved("session.revert.staged", staged).as_deref(), Some("msg_x"));
    assert_eq!(moved("session.revert.cleared", json!({})), None);
}

#[test]
fn an_approval_carries_the_engines_facts_and_the_hosts_directory() {
    let mapping = WslPathMapping {
        distro: String::from("Ubuntu"),
        linux_path: String::from("/work"),
        host_path: CanonicalDirectory::new(r"C:\work").unwrap(),
    };
    let mut projector = projector_for(&ServerOwner::Wsl { distro: String::from("Ubuntu") }, vec![mapping]);
    let asked = |id: &str, directory: &str| {
        json!({ "id": "evt_1", "type": "permission.asked", "location": { "directory": directory }, "data": {
            "id": id, "sessionID": SESSION, "action": "shell", "resources": ["ls -la"], "save": ["ls *"],
            "metadata": { "command": "ls -la" }, "source": { "type": "tool", "messageID": "msg_b", "id": "call_1" },
        } })
    };
    let items = projector.project(&asked("per_1", "/work/repo"));
    let [EngineLiveNotification::ApprovalAsked(approval)] = items.as_slice() else { panic!("{items:?}") };
    assert_eq!(approval.directory, Ok(CanonicalDirectory::new(r"C:\work\repo").unwrap()));
    assert_eq!((approval.fence.engine_generation.get(), approval.fence.account_epoch.get()), (3, 5));
    assert_eq!(
        (approval.action.as_str(), approval.resources.as_slice()),
        ("shell", [String::from("ls -la")].as_slice())
    );
    assert_eq!(approval.source.as_ref().map(|source| source.call.as_str()), Some("call_1"));
    assert_eq!(approval.metadata["command"], "ls -la");

    let items = projector.project(&asked("per_2", "/elsewhere"));
    let [EngineLiveNotification::ApprovalAsked(approval)] = items.as_slice() else { panic!("{items:?}") };
    assert_eq!(approval.directory, Err(DirectoryRefusal::Unmapped), "reported, so it can still be answered");

    // `Permission.Reply` (`packages/schema/src/permission.ts`). No word, or one of a later engine, allows nothing.
    let words = [("once", Some(true)), ("always", Some(true)), ("reject", Some(false)), ("later", None)];
    let words = words.map(|(reply, is_allowed)| (json!(reply), is_allowed)).into_iter().chain([(Value::Null, None)]);
    for (reply, is_allowed) in words {
        let replied = json!({ "id": "evt_2", "type": "permission.replied",
            "data": { "sessionID": SESSION, "requestID": "per_1", "reply": reply } });
        let settled = EngineLiveNotification::ApprovalSettled {
            request: ApprovalRequestId::new("per_1").unwrap(),
            session: SessionId::new(SESSION).unwrap(),
            is_allowed,
        };
        assert_eq!(projector.project(&replied), [settled]);
    }
}

/// The questions a connector asked through the in-tree engine, as it stated them (recorded with
/// `packages/ui-mac/src/main/unattended-run.engine.cases.ts`).
fn recorded_forms() -> Vec<Value> {
    let recorded = include_str!("../../../../tests/samples/connector-questions.json");
    let mut recorded: Value = serde_json::from_str(recorded).unwrap();
    recorded["forms"].as_array_mut().map(std::mem::take).unwrap()
}

#[test]
fn a_question_is_reported_with_its_folder_and_again_when_it_is_over() {
    let mut projector = projector();
    let work = CanonicalDirectory::new("/work").unwrap();
    for form in recorded_forms() {
        let (id, owner) = (form["id"].clone(), form["sessionID"].clone());
        let created = json!({ "id": "evt_1", "type": "form.created", "location": { "directory": "/work" },
            "data": { "form": form } });
        let items = projector.project(&created);
        let [EngineLiveNotification::ElicitationAsked(asked)] = items.as_slice() else { panic!("{items:?}") };
        assert_eq!(asked.directory, Ok(work.clone()));
        assert_eq!((json!(asked.prompt.id), json!(asked.prompt.owner)), (id.clone(), owner.clone()));
        assert_eq!(asked.prompt.fields.len(), 1);
        // Only what belongs to no session has to be found by its folder.
        let folder = projector.folder_of_elicitation(&asked.prompt.id);
        assert_eq!(folder.as_deref(), (owner == "global").then_some("/work"));

        let kind = if owner == "global" { "form.replied" } else { "form.cancelled" };
        let settled = projector.project(&json!({ "type": kind, "data": { "id": id, "sessionID": owner } }));
        let (id, owner) = (asked.prompt.id.clone(), asked.prompt.owner.clone());
        assert_eq!(settled, [EngineLiveNotification::ElicitationSettled { id: id.clone(), owner }]);
        assert_eq!(projector.folder_of_elicitation(&id), None);
    }
}

#[test]
fn a_changed_file_is_reported_as_this_host_names_it() {
    let mapping = WslPathMapping {
        distro: String::from("Ubuntu"),
        linux_path: String::from("/work"),
        host_path: CanonicalDirectory::new(r"C:\work").unwrap(),
    };
    let mut projector = projector_for(&ServerOwner::Wsl { distro: String::from("Ubuntu") }, vec![mapping]);
    let changed = |directory: &str, file: &str| {
        json!({ "id": "evt_7", "type": "filesystem.changed", "location": { "directory": directory },
            "data": { "file": file, "event": "change" } })
    };
    let reported = |file: &str| EngineLiveNotification::FolderChanged {
        event: String::from("evt_7"),
        directory: CanonicalDirectory::new(r"C:\work\repo").unwrap(),
        file: file.to_owned(),
    };
    assert_eq!(projector.project(&changed("/work/repo", "/work/repo/src/a.rs")), [reported(r"C:\work\repo\src\a.rs")]);
    // Version control may keep its files anywhere: the folder still changed.
    assert_eq!(projector.project(&changed("/work/repo", "/elsewhere/HEAD")), [reported("/elsewhere/HEAD")]);
    assert_eq!(projector.project(&changed("/elsewhere", "/elsewhere/a.rs")), [], "no window can have it open");
}

#[test]
fn what_changes_the_list_of_conversations_is_reported_and_the_work_of_others_is_not() {
    let mut projector = projector();
    let session = SessionId::new("ses_1").unwrap();
    let mut said = |kind: &str, data: Value| projector.project(&event("evt", kind, data));
    let of = |extra: Value| {
        let mut data = json!({ "sessionID": "ses_1", "projectID": "prj_a", "slug": "a", "version": "2" });
        data.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        data
    };
    let changed = [EngineLiveNotification::ChatsChanged];
    assert_eq!(said("session.created", of(json!({}))), changed);
    let works_for = SessionId::new("ses_0").unwrap();
    let helper = Helper { session: session.clone(), works_for, title: Some(String::from("Checks the figures")) };
    let started = [EngineLiveNotification::HelperStarted(helper)];
    assert_eq!(said("session.created", of(json!({ "parentID": "ses_0", "title": "Checks the figures" }))), started);
    assert_eq!(said("session.created", of(json!({ "metadata": { "codepuppyAutomationRunId": "run_1" } }))), []);
    assert_eq!(said("session.unarchived", of(json!({}))), changed);
    assert_eq!(said("project.updated", json!({ "id": "prj_a" })), changed);
    let renamed = EngineLiveNotification::ChatRenamed { session: session.clone(), name: String::from("周报") };
    assert_eq!(said("session.renamed", of(json!({ "title": "周报" }))), [renamed]);
    for (kind, is_deleted) in [("session.archived", false), ("session.deleted", true)] {
        let gone = EngineLiveNotification::ChatGone { session: session.clone(), is_deleted };
        assert_eq!(said(kind, of(json!({}))), [gone]);
    }
}

#[test]
fn unknown_and_malformed_events_project_to_nothing() {
    let mut projector = projector();
    for event in [
        Value::Null,
        json!({ "type": "server.heartbeat" }),
        json!({ "type": "session.text.ended", "data": { "sessionID": SESSION } }),
        json!({ "type": "session.usage.recorded", "data": { "sessionID": SESSION } }),
        json!({ "type": "permission.asked", "data": { "id": "per_1" } }),
        json!({ "type": "form.created", "data": { "form": { "id": "frm_1" } } }),
        json!({ "type": "form.cancelled", "data": { "id": "frm_1" } }),
        json!({ "type": "filesystem.changed", "data": { "file": "/work/a.txt", "event": "add" } }),
        json!({ "type": "pty.created", "data": {} }),
    ] {
        assert_eq!(projector.project(&event), [], "{event}");
    }
}

#[test]
fn permission_asked_preserves_save_and_policy_metadata() {
    let mut projector = projector();
    let digest = format!("sha256:{}", "a".repeat(64));
    let mcp_event = json!({
        "type": "permission.asked",
        "location": { "directory": "/work/repo" },
        "data": {
            "id": "per_mcp",
            "sessionID": SESSION,
            "action": "mcp:github:create_issue",
            "resources": [format!("{digest}@1")],
            "save": [format!("{digest}@1")],
            "metadata": {
                "authority": { "kind": "codepuppy-bundled", "bindingId": "mcp:github", "evidenceDigest": digest },
                "policy": {
                    "directory": "/work/repo",
                    "canonical": "mcp:github:create_issue",
                    "bindingDigest": digest,
                    "askedBy": "policy"
                }
            }
        }
    });
    let mcp_projected = projector.project(&mcp_event);
    let [EngineLiveNotification::ApprovalAsked(mcp)] = mcp_projected.as_slice() else {
        panic!("expected ApprovalAsked for mcp");
    };
    assert!(mcp.has_policy());
    assert_eq!(mcp.asked_by(), Some(AskedBy::Policy));
    assert_eq!(mcp.policy_canonical(), Some("mcp:github:create_issue"));
    assert_eq!(mcp.binding_digest(), Some(digest.as_str()));
    assert_eq!(mcp.policy_directory(), Some("/work/repo"));
    assert!(
        matches!(mcp.authority(), ToolAuthority::CodepuppyBundled { binding_id, .. } if binding_id == "mcp:github")
    );
    assert_eq!(mcp.save, [format!("{digest}@1")]);

    let fetch_event = json!({
        "type": "permission.asked",
        "location": { "directory": "/work/repo" },
        "data": {
            "id": "per_fetch",
            "sessionID": SESSION,
            "action": "webfetch",
            "resources": ["https://example.com/docs"],
            "save": ["https://example.com/*"],
            "metadata": {}
        }
    });
    let fetch_projected = projector.project(&fetch_event);
    let [EngineLiveNotification::ApprovalAsked(fetch)] = fetch_projected.as_slice() else {
        panic!("expected ApprovalAsked for webfetch");
    };
    assert!(!fetch.has_policy());
    assert_eq!((fetch.asked_by(), fetch.authority()), (None, ToolAuthority::NotAsserted));
    assert_eq!(fetch.save, ["https://example.com/*"]);
}

/// What `confirm` of `packages/ext/src/policy/gate.ts` tells of an install: what its tool was called with.
#[test]
fn the_package_an_install_is_asked_about_is_the_one_its_tool_was_called_with() {
    let asked = |args: Value, by: &str| {
        let event = json!({ "type": "permission.asked", "location": { "directory": "/work/repo" }, "data": {
            "id": "per_1", "sessionID": SESSION, "action": "plugin::codepuppy_hub_install",
            "resources": ["call:call_1"], "save": [],
            "metadata": { "args": args, "policy": {
                "directory": "/work/repo", "canonical": "plugin::codepuppy_hub_install", "askedBy": by,
            } },
        } });
        let said = projector().project(&event);
        let [EngineLiveNotification::ApprovalAsked(asked)] = said.as_slice() else { panic!("{said:?}") };
        asked.asked_package().map(|(id, is_for_project)| (id.to_owned(), is_for_project))
    };
    let video = |is_for_project| Some((String::from("package:video"), is_for_project));
    assert_eq!(asked(json!({ "id": "package:video" }), "install"), video(false));
    assert_eq!(asked(json!({ "id": "package:video", "scope": "all-projects" }), "install"), video(false));
    assert_eq!(asked(json!({ "id": "package:video", "scope": "this-project" }), "install"), video(true));
    // One that is made in the chat has no id, and any other tool may be called with one.
    assert_eq!(asked(json!({ "name": "mine", "files": {} }), "install"), None);
    assert_eq!(asked(json!({ "id": "package:video" }), "policy"), None);
    assert_eq!(asked(json!(null), "install"), None);
}
