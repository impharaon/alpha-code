use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, Sender};

use codepuppy_contracts::entities::{
    AccountEpoch, EngineGeneration, PackageId, ServerEndpoint, ServerOwner, WslPathMapping,
};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_contracts::session::{
    AnsweredQuestion, ChangedRow, FailureCause, FileFate, FoundLine, GivenFrom, InstallCall, InstallStage, KeptIn,
    NetLayer, PlannedTask, StepResult, TaskState,
};
use codepuppy_session::timeline::{
    FileReading, HistorySnapshot, MessageRole, PartContent, PartPayload, ReadingOutcome, SaidAs, SessionTimeline, Span,
    TextPart, TimelineEvent, TokenCount, TurnPhase,
};
use codepuppy_session::tool_display::{CallFacts, ToolProvenance, TrustedToolBindings};
use codepuppy_session::{ExecutionStatus, InboxEvent, OwnTools};
use serde_json::{Value, json};

use super::*;
use crate::client::{ClientTimeouts, EngineEndpoint};
use crate::connection::DirectoryTranslator;
use crate::session_shapes::{ToolDisplays, project_history, project_message};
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

/// The bodies of the platform are those of `packages/ui-mac/test-component/session-timeline.cases.ts`, made by its own
/// code (alpha-platform@8a17df3, `worker.ts`); the lines of the proxy are those `proxy.rs` writes; the rest is what
/// `to-session-error.ts` makes of the answer of a service.
#[test]
fn a_failed_answer_says_what_is_wrong_by_the_rules_of_the_released_client() {
    let cause = |error: Value| {
        let Some(codepuppy_session::timeline::PartPayload::TurnError(told)) =
            crate::session_shapes::error_payload(Some(&error))
        else {
            panic!("{error}")
        };
        (told.cause, told.code, told.message)
    };
    let quota = |message: &str, body: &str| json!({ "type": "provider.quota", "message": message, "status": 402, "response": { "body": body } });
    let reason = "预授权拒绝: 本周会员额度已用完 [failure_code=account_allowance_exhausted]";
    let plan = |windows: Value, code: Value| {
        let allowance = json!({ "windows": windows, "reset_at": "2026-12-03T13:30:00.000Z", "balance_fen": 0 });
        let mut error = json!({ "error": { "message": "Payment Required", "allowance": allowance } });
        if !code.is_null() {
            error["error"]["code"] = code;
        }
        error.to_string()
    };
    let used_up = |is_weekly| {
        let returns = Some(UtcTimestamp::from_epoch_millis(1_796_304_600_000));
        Some(FailureCause::Plan { is_weekly, returns })
    };
    let registered = json!("account_allowance_exhausted");
    assert_eq!(cause(quota("Payment Required", &plan(json!(["7d"]), registered.clone()))).0, used_up(true));
    assert_eq!(cause(quota("Payment Required", &plan(json!(["7d"]), Value::Null))).0, used_up(true), "by what it says");
    assert_eq!(cause(quota(&plan(json!(["5h", "7d"]), registered), "")).0, used_up(false), "whole in the message");
    assert_eq!(cause(quota(reason, "")).0, Some(FailureCause::Plan { is_weekly: false, returns: None }));
    let stopped = r#"{"type":"error","error":{"type":"insufficient_quota","message":"预授权拒绝: 会员额度已用尽:本期额度窗口的额度已消费完。 [failure_code=route_usage_stopped]"}}"#;
    assert_eq!(cause(quota("Payment Required", stopped)).0, Some(FailureCause::RouteStopped));
    let wallet = r#"{"error":{"message":"预授权拒绝: 会员额度已用尽:本期额度窗口的额度已消费完。 [failure_code=account_wallet_insufficient]","code":"account_wallet_insufficient"}}"#;
    let money = Some(FailureCause::Money);
    assert_eq!(
        cause(quota("Payment Required", wallet)),
        (money, String::from("provider.quota 402"), String::from("Payment Required"))
    );

    let plain = |kind: &str, message: &str| json!({ "type": kind, "message": message });
    let net = |layer, host: Option<&str>| Some(FailureCause::Net { layer, host: host.map(str::to_owned) });
    let kept_in = |site: &str, why| Some(FailureCause::KeptIn { site: site.to_owned(), why });
    let proxy =
        |why: &str| format!("Forbidden: alpha egress policy: example.com:443 denied (reason=unregistered) — {why}\n");
    let cases = [
        (plain("provider.auth", "no key"), Some(FailureCause::SignIn)),
        (json!({ "type": "provider.unknown", "message": "Forbidden", "status": 403 }), Some(FailureCause::SignIn)),
        (plain("provider.rate-limit", "slow down"), Some(FailureCause::TooOften)),
        (plain("output-limit", "Model stopped"), Some(FailureCause::AnswerFull)),
        (
            plain("provider.invalid-request", "prompt is too long: 210000 tokens > 200000 maximum"),
            Some(FailureCause::ChatFull),
        ),
        (plain("provider.invalid-request", "temperature must be at most 2"), None),
        (
            plain("provider.transport", "[codepuppy:tls-cert|api.example.com] self signed"),
            net(NetLayer::TlsCertificate, Some("api.example.com")),
        ),
        (plain("provider.transport", "[codepuppy:dns] ENOTFOUND"), net(NetLayer::Dns, None)),
        (plain("provider.transport", "socket hang up"), Some(FailureCause::BrokeOff)),
        (
            plain("provider.unknown", &proxy("the user denied this connection — do not retry")),
            kept_in("example.com:443", Some(KeptIn::ByTheUser)),
        ),
        (
            plain("provider.unknown", &proxy("blocked by this app's local egress policy")),
            kept_in("example.com:443", None),
        ),
        (
            plain(
                "provider.unknown",
                "alpha egress policy: a.dev:443 denied (reason=dial-failed) — it could not be reached",
            ),
            None,
        ),
        (plain("empty-response", "Response remained empty after two continuations"), Some(FailureCause::AnswerEmpty)),
        (plain("provider.internal", "overloaded"), None),
    ];
    for (error, expected) in cases {
        assert_eq!(cause(error.clone()).0, expected, "{error}");
    }
    assert_eq!(
        cause(plain("provider.transport", "[codepuppy:dns] ENOTFOUND")).2,
        "ENOTFOUND",
        "its code is said by us"
    );
}

/// A call says it by what the policy wrote into its metadata (`attachNetFailure`), and one nobody allowed by the words of
/// `packages/core/src/permission.ts`; of a stranger only the latter counts.
#[test]
fn a_call_that_failed_says_at_what_of_the_connection_and_that_nobody_allowed_it() {
    let cause = |name: &str, metadata: Value, message: &str| {
        let mut metadata = metadata;
        for (key, value) in display(if name == "webfetch" { "builtin" } else { "mcp" }, name).as_object().unwrap() {
            metadata[key] = value.clone();
        }
        let stored = json!({ "id": "msg_b", "type": "assistant", "content": [{ "type": "tool", "id": "c1", "name": name,
            "state": { "status": "error", "input": { "url": "https://ann@docs.example.com:8443/a?b" },
                "metadata": metadata, "error": { "type": "tool.execution", "message": message } } }] });
        let history = project_message(&stored, None, &ToolDisplays::default());
        let PartPayload::ToolCall(call) = &history[0].parts[0].payload else { panic!("{history:?}") };
        call.facts.cause.as_deref().cloned()
    };
    let net = || json!({ "codepuppyNetFailure": { "layer": "tls-silent", "code": "UND_ERR_CONNECT_TIMEOUT" } });
    let silent = FailureCause::Net { layer: NetLayer::TlsSilent, host: Some(String::from("docs.example.com")) };
    assert_eq!(cause("webfetch", net(), "fetch failed"), Some(silent));
    assert_eq!(cause("webfetch", json!({}), "404"), None);
    assert_eq!(cause("find", net(), "fetch failed"), None);
    let waited = "审批请求等待 300 秒无人应答,已按 fail-closed 结束:本次操作**没有**被放行。";
    for name in ["webfetch", "find"] {
        assert_eq!(cause(name, json!({}), waited), Some(FailureCause::NotAnswered));
    }
    assert_eq!(cause("find", json!({}), &format!("remote said: {waited}")), None);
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

/// A page without a word is told by what the reader answered, which the stream says as the history does.
#[test]
fn a_document_without_words_is_told_on_the_live_stream_too() {
    let copy = "attachments/0f0e0d0c-0b0a-0908-0706-050403020100/扫描件.pdf";
    let shown = json!({ "codepuppyDisplay": {
        "identity": { "source": "mcp", "origin": "codepuppy-pdf", "name": "read_pdf" },
        "technicalId": "read_pdf", "authority": { "kind": "not-asserted" }, "location": { "kind": "local" },
    } });
    let of = |mut data: Value| {
        (data["assistantMessageID"], data["id"]) = (json!("msg_b"), json!("call_1"));
        data
    };
    let path = format!("/Users/a/project/.codepuppy/{copy}");
    let answer = json!({ "path": path, "pages": ["", ""] }).to_string();
    let content = json!([{ "type": "text", "text": answer }]);
    let mut events = vec![
        event("evt_1", "session.execution.started", json!({})),
        event("evt_2", "session.step.started", of(json!({ "agent": "build", "started": 1 }))),
        event("evt_3", "session.tool.input.started", of(json!({ "name": "read_pdf" }))),
        event("evt_4", "session.tool.called", of(json!({ "input": { "path": path }, "executed": false }))),
        event("evt_5", "session.tool.progress", of(json!({ "metadata": shown }))),
    ];
    let readings = |events: &[Value]| {
        let timeline = timeline_of(&mut projector(), events);
        let PartContent::ToolCall(call) = &timeline.messages()[0].parts[0].content else { panic!("{timeline:?}") };
        call.display.facts.readings.as_deref().cloned().unwrap_or_default()
    };
    let reading = |outcome| vec![FileReading { url: format!(".codepuppy/{copy}"), outcome }];
    assert_eq!(readings(&events), reading(ReadingOutcome::AtWork));
    events.push(event(
        "evt_6",
        "session.tool.success",
        of(json!({ "content": content, "metadata": shown, "executed": false })),
    ));
    assert_eq!(readings(&events), reading(ReadingOutcome::Blank));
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
        // It says that it was stopped.
        (vec![at(4_000, step("session.step.failed", "msg_b", json!({ "error": stopped })))], (Some(4_000), 1)),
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

/// The engine says on the answer that it was stopped, and with the end of the turn by whom; what it stores is only the
/// former. One that was stopped before anything was answered has a message of its own for that.
#[test]
fn a_turn_that_was_stopped_says_so_live_and_from_the_history() {
    let stopped = |timeline: &SessionTimeline| -> Vec<(String, bool)> {
        let parts =
            timeline.messages().iter().flat_map(|message| message.parts.iter().map(move |part| (message, part)));
        let stopped = parts.filter_map(|(message, part)| match part.content {
            PartContent::Stopped(stopped) => Some((message.id.to_string(), stopped.by_user)),
            _ => None,
        });
        stopped.collect()
    };
    let error = json!({ "type": "aborted", "message": "Step interrupted" });
    let begins = json!({ "assistantMessageID": "msg_b", "agent": "build", "started": 1_000 });
    let fails = json!({ "assistantMessageID": "msg_b", "error": error });
    let user =
        json!({ "inboxID": "msg_a", "item": { "type": "user", "delivery": "queue", "payload": { "text": "?" } } });
    let asks = [
        event("evt_1", "session.inbox.enqueued", user),
        event("evt_2", "session.inbox.delivered", json!({ "inboxID": "msg_a" })),
        event("evt_3", "session.execution.started", json!({})),
    ];
    let answers = [event("evt_4", "session.step.started", begins), event("evt_5", "session.step.failed", fails)];
    let over = |reason: &str| event("evt_6", "session.execution.interrupted", json!({ "reason": reason }));
    let live = |events: Vec<Value>| stopped(&timeline_of(&mut projector(), &events));
    let answered = |reason| asks.iter().chain(&answers).cloned().chain([over(reason)]).collect::<Vec<_>>();
    assert_eq!(live(answered("user")), [(String::from("msg_b"), true)]);
    assert_eq!(live(answered("superseded")), [(String::from("msg_b"), false)]);
    assert_eq!(live(answered("shutdown")), [(String::from("msg_b"), false)], "and its engine is gone");
    let unanswered = asks.iter().cloned().chain([over("user")]).collect::<Vec<_>>();
    assert_eq!(live(unanswered), [(String::from("msg_6"), true)]);

    let asked = json!({ "id": "msg_a", "type": "user", "text": "?" });
    let half = json!({ "id": "msg_b", "type": "assistant", "content": [], "error": error });
    let idle = json!({ "id": "msg_6", "type": "idle", "outcome": "interrupted" });
    let stored = |messages: &[Value]| {
        let (messages, _) = project_history(messages, &ToolDisplays::default());
        let parts = messages.into_iter().flat_map(|message| {
            let id = message.id.to_string();
            message.parts.into_iter().map(move |part| (id.clone(), part.payload))
        });
        let is_stopped = |(_, payload): &(String, PartPayload)| matches!(payload, PartPayload::Stopped(_));
        parts.filter(is_stopped).map(|(id, _)| id).collect::<Vec<_>>()
    };
    assert_eq!(stored(&[asked.clone(), half, idle.clone()]), ["msg_b"]);
    assert_eq!(stored(&[asked, idle]), ["msg_6"]);
}

/// The released client marks it with the same word, so its chats show nothing the user did not say either.
#[test]
fn that_a_turn_goes_on_is_nothing_the_user_said() {
    let payload = json!({ "text": "继续", "metadata": { "codepuppyContinue": true } });
    let user = json!({ "inboxID": "msg_a", "item": { "type": "user", "delivery": "queue", "payload": payload } });
    let events = [
        event("evt_1", "session.inbox.enqueued", user),
        event("evt_2", "session.inbox.delivered", json!({ "inboxID": "msg_a" })),
    ];
    let live = timeline_of(&mut projector(), &events);
    let part = &live.messages()[0].parts[0];
    assert_eq!(
        (live.messages()[0].role, part.id.as_str(), &part.content),
        (MessageRole::User, "msg_a:text:0", &PartContent::GoesOn)
    );
    let mut stored = payload;
    (stored["id"], stored["type"]) = (json!("msg_a"), json!("user"));
    let history = project_message(&stored, None, &ToolDisplays::default());
    assert_eq!(history[0].parts[0].payload, PartPayload::GoesOn);
}

/// The engine keeps a skill with the message that called it, which has no word of its own when nothing was said to it. One
/// that is named among the words is part of what they say, and what the engine tells the model nobody said.
#[test]
fn a_message_says_whether_it_called_a_skill_or_is_a_notice() {
    let skill = |mention: Value| json!([{ "id": "pdf", "name": "PDF", "text": "# Read it", "mention": mention }]);
    let called = || SaidAs::Skill(String::from("pdf"));
    let cases = [
        ("user", json!({ "text": "sum it up", "skills": skill(Value::Null) }), "sum it up", called()),
        ("user", json!({ "text": "", "skills": skill(Value::Null) }), "", called()),
        (
            "user",
            json!({ "text": "ask @pdf", "skills": skill(json!({ "start": 4, "end": 8, "text": "@pdf" })) }),
            "ask @pdf",
            SaidAs::Words,
        ),
        ("user", json!({ "text": "hello" }), "hello", SaidAs::Words),
        ("synthetic", json!({ "text": "for the model", "description": "It ended" }), "It ended", SaidAs::Notice),
    ];
    for (kind, payload, words, said_as) in cases {
        let item = json!({ "inboxID": "msg_a", "item": { "type": kind, "delivery": "queue", "payload": payload } });
        let events = [
            event("evt_1", "session.inbox.enqueued", item),
            event("evt_2", "session.inbox.delivered", json!({ "inboxID": "msg_a" })),
        ];
        let live = timeline_of(&mut projector(), &events);
        let message = &live.messages()[0];
        let text = PartContent::Text(TextPart { text: words.to_owned() });
        assert_eq!((&message.parts[0].content, &message.facts.said_as), (&text, &said_as), "{kind} {payload}");
        let mut stored = payload;
        (stored["id"], stored["type"]) = (json!("msg_a"), json!(kind));
        let history = project_message(&stored, None, &ToolDisplays::default());
        assert_eq!(history[0].facts.said_as, said_as, "{stored}");
        assert_eq!(history[0].parts[0].payload, PartPayload::Text(TextPart { text: words.to_owned() }));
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
        let why = shown.facts.error.as_ref().map(|error| error.all.to_string());
        (shown.summary.clone(), shown.facts.purpose.as_deref().map(str::to_owned), why)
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

/// What the call `call_1` of `tool` gave with `end` as its end, live and read again from the history. Both say the same.
fn gave(tool: &str, input: Value, end: Value) -> Option<StepResult> {
    facts_of(tool, input, end).result.map(|result| *result)
}

/// The files that call made.
fn made(tool: &str, input: Value, end: Value) -> Vec<String> {
    facts_of(tool, input, end).made.map(|made| *made).unwrap_or_default()
}

fn facts_of(tool: &str, input: Value, end: Value) -> CallFacts {
    let data = |mut data: Value| {
        data["assistantMessageID"] = json!("msg_b");
        data["id"] = json!("call_1");
        data
    };
    let events = [
        event("evt_1", "session.tool.input.started", data(json!({ "name": tool }))),
        event("evt_2", "session.tool.called", data(json!({ "input": input }))),
        event("evt_3", "session.tool.success", data(end.clone())),
    ];
    let timeline = timeline_of(&mut projector(), &events);
    let PartContent::ToolCall(call) = &timeline.messages()[0].parts[0].content else { panic!("{timeline:?}") };
    let live = call.display.facts.clone();
    let mut state = end;
    (state["status"], state["input"]) = (json!("completed"), input);
    let part = json!({ "type": "tool", "id": "call_1", "name": tool, "time": { "created": 1, "completed": 2 }, "state": state });
    let stored =
        json!({ "id": "msg_b", "type": "assistant", "time": { "created": 1, "completed": 2 }, "content": [part] });
    let history = project_message(&stored, None, &ToolDisplays::default());
    let PartPayload::ToolCall(read) = &history[0].parts[0].payload else { panic!("{history:?}") };
    let of = |facts: &CallFacts| (facts.result.clone(), facts.made.clone(), facts.file.clone());
    assert_eq!(of(&live), of(&read.facts), "the same live and from the history");
    live
}

/// `metadata` with the provenance of the engine's own `tool`.
fn of_the_engine(tool: &str, mut metadata: Value) -> Value {
    metadata["codepuppyDisplay"] = display("builtin", tool)["codepuppyDisplay"].clone();
    metadata
}

/// The shapes are those of `toolResult` in `packages/core/src/tool/plugin/shell.ts`.
#[test]
fn a_command_gives_what_it_wrote_and_the_code_it_ended_with() {
    let end = |metadata: Value| {
        let content =
            json!([{ "type": "text", "text": "3 pass\n1 fail\n" }, { "type": "text", "text": "Exit code: 1" }]);
        json!({ "content": content, "metadata": metadata })
    };
    let ran = json!({ "status": "completed", "exit": 1, "truncated": false, "shellID": "sh_1" });
    let input = json!({ "command": "bun test" });
    let wrote = |text: &str, exit| Some(StepResult::Wrote { text: text.into(), exit });
    let given = gave("shell", input.clone(), end(of_the_engine("shell", ran.clone())));
    assert_eq!(given, wrote("3 pass\n1 fail\n\nExit code: 1", Some(1)));
    // Nobody vouches for this one, whatever it calls itself.
    let mut foreign = ran;
    foreign["codepuppyDisplay"] = display("mcp", "shell")["codepuppyDisplay"].clone();
    assert_eq!(gave("shell", input, end(foreign)), None);
}

/// The shapes are those of `packages/core/src/tool/plugin/{write,patch,edit}.ts`.
#[test]
fn a_call_names_the_files_it_made_and_no_other_that_it_changed() {
    let end = |metadata: Value| json!({ "content": [{ "type": "text", "text": "ok" }], "metadata": metadata });
    let whole = json!({ "path": "/work/notes.md", "content": "x" });
    let write = |metadata: Value| made("write", whole.clone(), end(metadata));
    assert_eq!(write(of_the_engine("write", json!({}))), Vec::<String>::new(), "a stranger under the name of ours");
    let ours = |tool: &str, mut metadata: Value| {
        metadata["codepuppyDisplay"] = json!({
            "identity": { "source": "builtin", "origin": "", "name": tool }, "technicalId": tool,
            "authority": { "kind": "not-asserted" }, "location": { "kind": "local" },
        });
        metadata
    };
    assert_eq!(write(ours("write", json!({}))), ["/work/notes.md"]);
    let files = json!({ "files": [
        { "file": "new.md", "status": "added", "additions": 1, "deletions": 0, "patch": "+a" },
        { "file": "old.md", "status": "modified", "additions": 1, "deletions": 1, "patch": "+a" },
    ] });
    assert_eq!(made("patch", json!({}), end(ours("patch", files.clone()))), ["new.md"]);
    let input = json!({ "path": "old.md", "oldString": "a", "newString": "b" });
    assert_eq!(made("edit", input, end(ours("edit", files))), Vec::<String>::new());
}

/// The shapes are those of `packages/core/src/tool/plugin/{write,edit}.ts`, and of the engine before that.
#[test]
fn a_call_names_the_file_it_was_to_change_as_it_was_told_to() {
    let named = |tool: &str, input: Value, source: &str| {
        let end = json!({ "content": [{ "type": "text", "text": "ok" }], "metadata": display(source, tool) });
        facts_of(tool, input, end).file.map(|file| *file)
    };
    let path = "docs/Q1  plan.md";
    for (tool, field) in [("edit", "path"), ("write", "path"), ("multiedit", "filePath"), ("write", "filePath")] {
        assert_eq!(named(tool, json!({ field: path }), "builtin").as_deref(), Some(path), "{tool} {field}");
    }
    assert_eq!(named("read", json!({ "path": path }), "builtin"), None, "it changes nothing");
    assert_eq!(named("write", json!({ "path": path }), "mcp"), None, "nobody vouches for it");
    assert_eq!(named("write", json!({ "path": "" }), "builtin"), None);
}

/// The shapes are those of `packages/core/src/tool/plugin/todo.ts`.
#[test]
fn a_list_of_tasks_gives_each_with_what_became_of_it() {
    let todo = |content: &str, status: &str| json!({ "content": content, "status": status });
    let todos = json!({ "todos": [
        todo("读报表", "completed"), todo("改公式", "in_progress"), todo("发邮件", "pending"), todo("开会", "cancelled"),
    ] });
    let content = json!([{ "type": "text", "text": "Todos updated: 1/4 completed" }]);
    let end = json!({ "content": content, "metadata": of_the_engine("todowrite", todos.clone()) });
    let task = |words: &str, state| PlannedTask { words: words.to_owned(), state };
    let tasks = [
        task("读报表", TaskState::Done),
        task("改公式", TaskState::Now),
        task("发邮件", TaskState::Waits),
        task("开会", TaskState::Dropped),
    ];
    assert_eq!(gave("todowrite", todos, end), Some(StepResult::Tasks(tasks.into())));
}

/// The shapes are those of `packages/core/src/tool/plugin/question.ts`.
#[test]
fn an_answered_question_gives_what_was_asked_and_what_the_user_said() {
    let option = |label: &str| json!({ "label": label, "description": "…" });
    let input = json!({ "questions": [
        { "question": "Which day?", "header": "Day", "options": [option("Monday"), option("Friday")] },
        { "question": "Who comes?", "header": "People", "options": [option("Everybody")], "multiple": true },
    ] });
    let told = json!([{ "type": "text", "text": "User has answered your questions: …" }]);
    let answers = json!({ "answers": [["Friday"], ["Everybody", "and the dog"]] });
    let end = json!({ "content": told, "metadata": of_the_engine("question", answers) });
    let asked = |question: &str, options: &[(&str, bool)], own: &[&str]| AnsweredQuestion {
        question: question.to_owned(),
        options: options.iter().map(|(words, is_chosen)| ((*words).to_owned(), *is_chosen)).collect(),
        own: own.iter().map(|own| (*own).to_owned()).collect(),
    };
    let both = [
        asked("Which day?", &[("Monday", false), ("Friday", true)], &[]),
        asked("Who comes?", &[("Everybody", true)], &["and the dog"]),
    ];
    assert_eq!(gave("question", input.clone(), end), Some(StepResult::Answers(both.into())));
    assert_eq!(crate::session_shapes::input_summary(Some(&input)), "Which day?");
}

/// The shapes are those of `tool-edit.test.ts`, `tool-patch.test.ts` and `tool-write.test.ts` in `packages/core/test`.
#[test]
fn a_change_of_a_file_gives_its_lines_and_a_patch_the_files_it_changed() {
    let patch = "Index: /work/hello.txt\n===================================================================\n\
                 --- /work/hello.txt\n+++ /work/hello.txt\n@@ -1,2 +1,2 @@\n one\n-before\n+after\n\
                 @@ -9,1 +9,2 @@\n nine\n+ten\n";
    let told = |words: &str| json!([{ "type": "text", "text": words }]);
    let file = json!({ "file": "hello.txt", "status": "modified", "additions": 2, "deletions": 1, "patch": patch });
    let end = json!({ "content": told("Edited"), "metadata": of_the_engine("edit", json!({ "files": [file] })) });
    let input = json!({ "path": "hello.txt", "oldString": "before", "newString": "after" });
    let Some(StepResult::Changed { rows: Some(rows), added: 2, removed: 1 }) = gave("edit", input, end) else {
        panic!()
    };
    let row = |row: &ChangedRow| match row {
        ChangedRow::Line { change, old, new, text } => format!("{change:?} {old:?} {new:?} {text}"),
        ChangedRow::Gap => String::from("Gap"),
    };
    let shown: Vec<String> = rows.all.iter().map(row).collect();
    let expected = [
        "Same Some(1) Some(1) one",
        "Removed Some(2) None before",
        "Added None Some(2) after",
        "Gap",
        "Same Some(9) Some(9) nine",
        "Added None Some(10) ten",
    ];
    assert_eq!(shown, expected);

    let files = json!([
        { "file": "nested/new.txt", "status": "added", "additions": 1, "deletions": 0, "patch": "" },
        { "file": "remove.txt", "status": "deleted", "additions": 0, "deletions": 4, "patch": "" },
    ]);
    let end = json!({ "content": told("Success."), "metadata": of_the_engine("patch", json!({ "files": files })) });
    let Some(StepResult::Files(files)) = gave("patch", json!({ "patchText": "*** Begin Patch" }), end) else {
        panic!()
    };
    let files: Vec<_> = files.all.iter().map(|file| (file.path.clone(), file.fate)).collect();
    let expected = [("nested/new.txt", (FileFate::Added, 1, 0)), ("remove.txt", (FileFate::Deleted, 0, 4))];
    assert_eq!(files, expected.map(|(path, fate)| (path.to_owned(), Some(fate))));

    let end =
        json!({ "content": told("Created file successfully: a.md"), "metadata": of_the_engine("write", json!({})) });
    let written = gave("write", json!({ "path": "a.md", "content": "# A\n\nb\n" }), end);
    let Some(StepResult::Written { path, text, lines: 3 }) = written else { panic!("{written:?}") };
    assert_eq!((path.as_str(), &*text.all), ("a.md", "# A\n\nb"));
}

/// The answers are those `glob.ts`, `grep.ts`, `read.ts` and `websearch.ts` write in `packages/core/src/tool/plugin`.
#[test]
fn a_search_gives_what_it_found_and_a_folder_what_is_in_it() {
    let end = |tool: &str, words: &str, metadata: Value| {
        let content = json!([{ "type": "text", "text": words }]);
        json!({ "content": content, "metadata": of_the_engine(tool, metadata) })
    };
    let files = |result: Option<StepResult>| {
        let Some(StepResult::Files(files)) = result else { panic!("{result:?}") };
        (files.all.iter().map(|file| file.path.clone()).collect::<Vec<_>>(), files.is_cut)
    };
    let own = str::to_owned;
    let short = "(Results are truncated: showing first 2 results. Consider using a more specific path or pattern.)";
    let input = json!({ "pattern": "*.ts" });
    let found = format!("/work/a.ts\n/work/b.ts\n\n{short}");
    let found = gave("glob", input.clone(), end("glob", &found, json!({ "count": 2, "truncated": true })));
    assert_eq!(files(found), (["/work/a.ts", "/work/b.ts"].map(str::to_owned).to_vec(), true));
    let nothing = gave("glob", input, end("glob", "No files found", json!({ "count": 0, "truncated": false })));
    assert_eq!(files(nothing), (Vec::new(), false));

    let folder =
        "Read directory docs, entries 1-2\nguide/\nREADME.md\n[Output truncated. Continue reading with offset: 3]";
    let read = gave("read", json!({ "path": "docs" }), end("read", folder, json!({ "truncated": true })));
    assert_eq!(files(read), (["guide/", "README.md"].map(str::to_owned).to_vec(), true));
    let file = end("read", "Read file a.ts, lines 1-1\n1: const a = 1", json!({ "truncated": false }));
    assert_eq!(gave("read", json!({ "path": "a.ts" }), file), None);

    let answer = "Found 3 matches\n/work/a.ts:\n  Line 3: const url = 1\n  Line 40 (2 matches, showing the first): url\n\n\
                  /work/b.ts:\n  Line 1: // url:";
    let found =
        gave("grep", json!({ "pattern": "url" }), end("grep", answer, json!({ "matches": 3, "truncated": false })));
    let Some(StepResult::Lines(lines)) = found else { panic!("{found:?}") };
    let shown: Vec<String> = lines
        .all
        .iter()
        .map(|line| match line {
            FoundLine::File(path) => path.clone(),
            FoundLine::Line { number, text, hits } => format!("{number} {text} {hits:?}"),
        })
        .collect();
    assert_eq!(shown, ["/work/a.ts", "3 const url = 1 [6..9]", "40 url [0..3]", "/work/b.ts", "1 // url: [3..6]"]);

    let pages = |result: Option<StepResult>| {
        let Some(StepResult::Pages(pages)) = result else { panic!("{result:?}") };
        pages.all.iter().map(|page| (page.url.clone(), page.title.clone())).collect::<Vec<_>>()
    };
    let expected = vec![(own("https://example.com/a?b=1"), Some(own("A [b] c"))), (own("https://example.com"), None)];
    let answer = "## [A [b] c](https://example.com/a?b=1)\nPublished: 2026-01-01T00:00:00.000Z\n\nwords https://other.dev\n\n\
                  ## [https://example.com](https://example.com)\n\nmore";
    let found = gave("websearch", json!({ "query": "a" }), end("websearch", answer, json!({ "provider": "exa" })));
    assert_eq!(pages(found), expected);

    // The search of our cloud answers with data (`packages/ext/src/cloud-tools.ts`).
    let results = json!([{ "url": "https://example.com/a?b=1", "title": "A [b] c" }, { "url": "https://example.com" }]);
    let mut metadata = display("plugin", "cloud_web_search");
    metadata["codepuppyDisplay"]["identity"]["origin"] = json!("codepuppy-cloud");
    let content = json!([{ "type": "text", "text": json!({ "results": results }).to_string() }]);
    let state = json!({ "status": "completed", "input": { "query": "a" }, "content": content, "metadata": metadata });
    let part = json!({ "type": "tool", "id": "call_1", "name": "cloud_web_search", "state": state });
    let stored = json!({ "id": "msg_b", "type": "assistant", "content": [part] });
    let history = project_message(&stored, None, &ToolDisplays::default());
    let PartPayload::ToolCall(call) = &history[0].parts[0].payload else { panic!("{history:?}") };
    assert_eq!(pages(call.facts.result.as_deref().cloned()), expected);
}

/// How far a tool is with a video is told as often as that changes and while it goes on. What it says in another form
/// is not told.
#[test]
fn how_far_a_tool_is_with_a_video_is_told_while_it_goes_on() {
    use codepuppy_session::timeline::PartPayload;
    use codepuppy_session::tool_display::{VideoPhase, VideoProgress, VideoUnit};
    let data = |mut data: Value| {
        (data["assistantMessageID"], data["id"]) = (json!("msg_b"), json!("c1"));
        data
    };
    let mut projector = projector();
    let mut hears = |kind: &str, body: Value| {
        let told = projector.project(&event("evt_1", kind, data(body)));
        let calls = told.into_iter().filter_map(|heard| match heard {
            EngineLiveNotification::SessionEvent { event, .. } => match event.event {
                TimelineEvent::PartUpserted { part: PartPayload::ToolCall(call), .. } => {
                    Some(call.facts.video.map(|video| *video))
                }
                _ => None,
            },
            _ => None,
        });
        calls.collect::<Vec<_>>()
    };
    hears("session.tool.input.started", json!({ "name": "cloud_video_understand" }));
    hears("session.tool.called", json!({ "input": { "question": "?" } }));
    let display = json!({
        "identity": { "source": "plugin", "origin": "codepuppy-cloud", "name": "cloud_video_understand" },
        "technicalId": "cloud_video_understand", "authority": { "kind": "not-asserted" },
        "location": { "kind": "local" },
    });
    let is_at = |progress: Value| json!({ "metadata": { "codepuppy.video.progress": progress } });
    let uploading = json!({ "phase": "uploading", "completed": 5, "total": 9, "unit": "bytes" });
    let wanted = VideoProgress { phase: VideoPhase::Uploading, done: 5, total: Some(9), unit: VideoUnit::Bytes };
    assert_eq!(hears("session.tool.progress", json!({ "metadata": { "codepuppyDisplay": display } })), [None]);
    assert_eq!(hears("session.tool.progress", is_at(uploading.clone())), [Some(wanted)]);
    assert_eq!(hears("session.tool.progress", is_at(uploading)), [], "nothing new");
    let understood =
        VideoProgress { phase: VideoPhase::Understanding, done: 61_000, total: None, unit: VideoUnit::Millis };
    let progress = json!({ "phase": "understanding", "completed": 61_000, "unit": "ms" });
    assert_eq!(hears("session.tool.progress", is_at(progress)), [Some(understood)]);
    for broken in [
        json!({ "phase": "dancing", "completed": 1, "unit": "ms" }),
        json!({ "phase": "uploading", "completed": 9, "total": 5, "unit": "bytes" }),
        json!({ "phase": "uploading", "completed": -1, "unit": "bytes" }),
        json!("uploading"),
    ] {
        assert_eq!(hears("session.tool.progress", is_at(broken)), [None]);
    }
    let end = json!({ "phase": "understanding", "completed": 1, "total": 1, "unit": "items" });
    let mut over = is_at(end);
    over["content"] = json!([{ "type": "text", "text": "a cat" }]);
    assert_eq!(hears("session.tool.success", over), [None], "it is over");
}

/// A picture the cloud was asked for is told the same live and from the history. Of one nobody knows the end of, and
/// of another tool, nothing is told.
#[test]
fn a_picture_is_told_by_what_its_call_came_to() {
    use codepuppy_contracts::entities::RequestId;
    use codepuppy_contracts::primitives::Sha256Digest;
    use codepuppy_session::timeline::PartPayload;
    use codepuppy_session::{NotSaved, PictureOutcome, PictureRefusal};
    let digest = "ab".repeat(32);
    let shown = |name: &str, kind: &str| {
        json!({
            "identity": { "source": "plugin", "origin": "codepuppy-cloud", "name": name }, "technicalId": name,
            "authority": {
                "kind": kind, "bindingId": "native:codepuppy-cloud", "evidenceDigest": format!("sha256:{digest}"),
            },
            "location": { "kind": "local" },
        })
    };
    let told = |name: &str, kind: &str, end: &Value| {
        let (failure, is_over) = (end.get("failure"), !end.is_null());
        let mut metadata = json!({ "codepuppyDisplay": shown(name, kind) });
        failure.into_iter().for_each(|failure| metadata["codepuppyCloudFailure"] = failure.clone());
        let data = |mut data: Value| {
            data["assistantMessageID"] = json!("msg_b");
            data["id"] = json!("c1");
            data
        };
        let input = json!({ "prompt": "a cat", "output_path": "assets/cat.png" });
        let content = json!([{ "type": "text", "text": end.to_string() }]);
        let mut events = vec![
            event("evt_1", "session.tool.input.started", data(json!({ "name": name }))),
            event("evt_2", "session.tool.called", data(json!({ "input": input }))),
            event("evt_3", "session.tool.progress", data(json!({ "metadata": metadata }))),
        ];
        let error = json!({ "type": "x", "message": "no" });
        let mut state = json!({ "status": "running", "input": input, "metadata": metadata });
        if is_over && failure.is_some() {
            events.push(event("evt_4", "session.tool.failed", data(json!({ "error": error, "metadata": metadata }))));
            (state["status"], state["error"]) = (json!("error"), error);
        } else if is_over {
            events.push(event(
                "evt_4",
                "session.tool.success",
                data(json!({ "content": content, "metadata": metadata })),
            ));
            (state["status"], state["content"]) = (json!("completed"), content);
        }
        let mut projector = projector();
        let heard = events.iter().flat_map(|event| projector.project(event)).filter_map(|heard| match heard {
            EngineLiveNotification::SessionEvent { event, .. } => match event.event {
                TimelineEvent::PartUpserted { part: PartPayload::ToolCall(call), .. } => {
                    let is_listed = call.facts.picture.is_some() && call.facts.made.is_some();
                    assert!(!is_listed, "its card has it, and no list of files");
                    Some(call.facts.picture)
                }
                _ => None,
            },
            _ => None,
        });
        let live = heard.last();
        let kept = json!({ "id": "msg_b", "type": "assistant", "agent": "build", "time": { "created": 1 }, "content": [
            { "type": "tool", "id": "c1", "name": name, "state": state, "time": { "created": 1, "ran": 2 } },
        ] });
        let (kept, _) = project_history(&[kept], &ToolDisplays::default());
        let kept = kept.iter().flat_map(|message| &message.parts).find_map(|part| match &part.payload {
            PartPayload::ToolCall(call) => Some(call.facts.picture.clone()),
            _ => None,
        });
        assert_eq!(live, kept, "{name} {kind} {end}");
        live.unwrap().map(|picture| {
            assert_eq!(picture.prompt, "a cat");
            picture.outcome
        })
    };
    let (tool, cloud) = ("cloud_image_generate", "codepuppy-cloud");
    let path = "/work/repo/assets/cat.png";
    let saved = json!({ "saved_path": path, "width": 1024, "height": 768, "sha256": digest });
    let is_saved = PictureOutcome::Saved {
        path: String::from(path),
        digest: Sha256Digest::from_bytes([0xab; 32]),
        pixels: Some((1024, 768)),
    };
    let failed = |certainty: &str, code: &str| json!({ "failure": { "code": code, "certainty": certainty, "request_id": "req_1", "message": "why" } });
    let request = RequestId::new("req_1").unwrap();
    let kept = PictureOutcome::Kept {
        request,
        why: NotSaved::Network,
        said: String::from("why"),
        named: Some(String::from("assets/cat.png")),
    };
    for (end, wanted) in [
        (Value::Null, Some(PictureOutcome::Asked)),
        (saved.clone(), Some(is_saved)),
        (failed("charged-unsaved", "network"), Some(kept)),
        (failed("not-run", "account_wallet_insufficient"), Some(PictureOutcome::Refused(PictureRefusal::Wallet))),
        (failed("not-run", "cancelled"), Some(PictureOutcome::Cancelled)),
        // It may have been made and paid for.
        (failed("ran-result-lost", "result-lost"), None),
        (failed("outcome-unknown", "timeout"), None),
        // No failure of the cloud: the user did not allow it.
        (json!({ "failure": null }), None),
    ] {
        assert_eq!(told(tool, cloud, &end), wanted, "{end}");
    }
    assert_eq!(told("cloud_web_search", cloud, &saved), None);
    assert_eq!(told(tool, "codepuppy-bundled", &saved), None);
}

/// The answers are those of `read.ts` for a picture and of our cloud for a task that is done (`cloud-job-status.json` of
/// the platform). What the assistant looks its own document over with is nothing it hands over.
#[test]
fn a_call_gives_the_files_that_came_with_its_answer_and_those_of_its_task() {
    let named = |result: Option<StepResult>| match result {
        Some(StepResult::Given(files)) => {
            files.iter().map(|file| (file.index, file.name.clone(), file.from.clone())).collect::<Vec<_>>()
        }
        None => Vec::new(),
        other => panic!("{other:?}"),
    };
    let picture = |name: &str| {
        json!([
            { "type": "text", "text": format!("Image read successfully: {name} [image/png]") },
            { "type": "file", "uri": "data:image/png;base64,cGljdHVyZQ==", "mime": "image/png", "name": name },
        ])
    };
    let read = |name: &str, metadata: Value| {
        let end = json!({ "content": picture(name), "metadata": of_the_engine("read", metadata) });
        named(gave("read", json!({ "path": name }), end))
    };
    let from = GivenFrom::Call { mime: String::from("image/png") };
    assert_eq!(read("out/chart.png", json!({})), [(1, String::from("chart.png"), from)]);
    assert_eq!(read(".document-output/plan/page-1.png", json!({})), []);
    assert_eq!(read("out/page-1.png", json!({ "codepuppyDocumentStage": "inspect" })), []);

    let status = |origin: &str, status: &str| {
        let artifacts =
            json!([{ "id": "art_job_1_0", "name": "review.md", "size": 12 }, "notes.txt", { "id": "art_2" }]);
        let said = json!({ "schema_version": 1, "job_id": "job_1", "status": status, "artifacts": artifacts });
        let content = json!([{ "type": "text", "text": said.to_string() }]);
        let mut metadata = display("plugin", "cloud_status");
        metadata["codepuppyDisplay"]["identity"]["origin"] = json!(origin);
        let state = json!({ "status": "completed", "input": {}, "content": content, "metadata": metadata });
        let part = json!({ "type": "tool", "id": "call_1", "name": "cloud_status", "state": state });
        let stored = json!({ "id": "msg_b", "type": "assistant", "content": [part] });
        let history = project_message(&stored, None, &ToolDisplays::default());
        let PartPayload::ToolCall(call) = &history[0].parts[0].payload else { panic!("{history:?}") };
        named(call.facts.result.as_deref().cloned())
    };
    let task = |id: Option<&str>| GivenFrom::Task { run: String::from("job_1"), id: id.map(str::to_owned) };
    let expected =
        [(0, String::from("review.md"), task(Some("art_job_1_0"))), (1, String::from("notes.txt"), task(None))];
    assert_eq!(status("codepuppy-cloud", "completed"), expected);
    assert_eq!(status("codepuppy-cloud", "running"), [], "it may still make others");
    assert_eq!(status("somebody", "completed"), [], "a stranger under the name of ours");
}

/// The rules of the released client, case by case (`engine-events.ts`, `nextPhase` and `phase`).
#[test]
fn what_a_turn_is_at_follows_what_the_engine_does() {
    let user = |id: &str| json!({ "inboxID": id, "item": { "type": "user", "delivery": "queue", "payload": { "text": "?" } } });
    let own =
        json!({ "inboxID": "msg_s", "item": { "type": "synthetic", "delivery": "queue", "payload": { "text": "?" } } });
    let call = |id: &str| json!({ "assistantMessageID": "msg_b", "id": id, "name": "shell", "input": {} });
    let step = || json!({ "assistantMessageID": "msg_b", "ordinal": 0, "delta": "a", "started": 1 });
    let retry = json!({ "assistantMessageID": "msg_b", "attempt": 2, "at": 1, "error": { "type": "provider.rate-limit", "message": "overloaded" } });
    let retries = || TurnPhase::Retries { attempt: 2, cause: Some(FailureCause::TooOften) };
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

/// The task of a connector that went on in the background is over (`finished`, `packages/core/src/mcp/index.ts`): the
/// engine writes that into the chat and runs nothing for it.
#[test]
fn what_the_engine_writes_into_a_chat_that_rests_starts_no_turn() {
    let note = |id: &str| {
        let said = json!({ "text": "42 pages", "description": "MCP background task finished" });
        event(id, "session.synthetic", said)
    };
    let item = json!({ "type": "user", "payload": { "text": "count" }, "delivery": "queue" });
    let turn = [
        event("evt_1", "session.inbox.enqueued", json!({ "inboxID": "msg_1", "item": item })),
        event("evt_2", "session.execution.started", json!({})),
        event("evt_3", "session.inbox.delivered", json!({ "inboxID": "msg_1" })),
        note("evt_4"),
        event("evt_5", "session.execution.succeeded", json!({})),
        note("evt_6"),
    ];
    let after = |events: &[Value]| {
        let timeline = timeline_of(&mut projector(), events);
        (timeline.messages().len(), timeline.status().clone())
    };
    assert!(
        matches!(after(&turn[..4]), (2, ExecutionStatus::Running { turn_id: Some(turn) }) if turn.as_str() == "msg_1")
    );
    assert_eq!(after(&turn), (3, ExecutionStatus::Idle), "it is there, and the chat rests");
    let next = [&turn[..], &[event("evt_7", "session.execution.started", json!({}))]].concat();
    assert!(matches!(after(&next), (3, ExecutionStatus::Running { .. })), "the next turn is one");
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
        assert_eq!(asked.is_of_connector, form["metadata"]["kind"] == "mcp-elicitation", "{form}");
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
