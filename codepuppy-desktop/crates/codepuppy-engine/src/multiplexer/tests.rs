#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use serde::Serialize;

use super::*;

const G1: EngineGeneration = EngineGeneration::new(1);
const G2: EngineGeneration = EngineGeneration::new(2);

fn limits(window: u32) -> MultiplexerLimits {
    MultiplexerLimits { initial_recv_window_bytes: window, max_early_bytes: window as usize, max_send_queue_bytes: 64 }
}

fn live(window: u32) -> PipeMultiplexer {
    let mut mux = PipeMultiplexer::new(limits(window)).unwrap();
    assert_eq!(mux.begin_generation(G1).unwrap(), []);
    mux
}

#[derive(Serialize)]
struct Probe<'a> {
    directory: &'a str,
}

/// The peer opens `channel` granting us `window` bytes; returns our credit grant.
fn peer_opens(mux: &mut PipeMultiplexer, channel_id: u32, window_bytes: u32) -> Vec<MuxEvent> {
    mux.accept(PipeFrame::StreamOpen { generation: 1, channel_id, window_bytes })
}

fn reply_frame(generation: u32, request_id: u64, kind: &str) -> PipeFrame {
    encode_control(generation, request_id, kind, &Probe { directory: "/w" }).unwrap()
}

#[test]
fn limits_must_let_the_early_buffer_hold_one_window() {
    let bad = MultiplexerLimits { initial_recv_window_bytes: 128, max_early_bytes: 64, max_send_queue_bytes: 64 };
    assert_eq!(PipeMultiplexer::new(bad).unwrap_err(), MuxError::InvalidLimits);
    let zero = MultiplexerLimits { initial_recv_window_bytes: 0, ..MultiplexerLimits::DEFAULT };
    assert_eq!(PipeMultiplexer::new(zero).unwrap_err(), MuxError::InvalidLimits);
    assert!(PipeMultiplexer::new(MultiplexerLimits::default()).is_ok());
}

#[test]
fn a_peer_opened_stream_is_granted_our_window_and_answered_with_credit() {
    let mut mux = live(32);
    assert_eq!(
        peer_opens(&mut mux, 7, 10),
        [
            MuxEvent::Write(PipeFrame::StreamCredit { generation: 1, channel_id: 7, granted_bytes: 32 }),
            MuxEvent::StreamOpened { channel_id: 7 },
        ]
    );
    assert_eq!(mux.send_credit(7), Some(10));
    assert_eq!(mux.recv_credit(7), Some(32));
}

#[test]
fn send_credit_is_exhausted_then_queued_and_flushed_on_replenishment() {
    let mut mux = live(32);
    peer_opens(&mut mux, 7, 4);
    let frames = mux.send_data(7, b"abcdef").unwrap();
    assert_eq!(frames, [PipeFrame::StreamData { generation: 1, channel_id: 7, bytes: b"abcd".to_vec() }]);
    assert_eq!(mux.send_credit(7), Some(0));
    assert_eq!(mux.queued_bytes(7), Some(2), "the part beyond the credit waits");
    assert_eq!(mux.send_data(7, b"gh").unwrap(), [], "nothing overtakes queued bytes");
    assert_eq!(mux.queued_bytes(7), Some(4));

    let events = mux.accept(PipeFrame::StreamCredit { generation: 1, channel_id: 7, granted_bytes: 3 });
    assert_eq!(
        events,
        [
            MuxEvent::Write(PipeFrame::StreamData { generation: 1, channel_id: 7, bytes: b"ef".to_vec() }),
            MuxEvent::Write(PipeFrame::StreamData { generation: 1, channel_id: 7, bytes: b"g".to_vec() }),
        ]
    );
    assert_eq!(mux.queued_bytes(7), Some(1));
    let events = mux.accept(PipeFrame::StreamCredit { generation: 1, channel_id: 7, granted_bytes: 10 });
    assert_eq!(events, [MuxEvent::Write(PipeFrame::StreamData { generation: 1, channel_id: 7, bytes: b"h".to_vec() })]);
    assert_eq!((mux.queued_bytes(7), mux.send_credit(7)), (Some(0), Some(9)));
}

#[test]
fn a_full_send_queue_refuses_the_write_without_sending_or_queuing_any_of_it() {
    let mut mux = live(32);
    peer_opens(&mut mux, 7, 0);
    assert_eq!(mux.send_data(7, &[0; 60]).unwrap(), []);
    assert_eq!(
        mux.send_data(7, &[0; 5]).unwrap_err(),
        MuxError::BackpressureExceeded { queued: 60, requested: 5, limit: 64 }
    );
    assert_eq!(mux.queued_bytes(7), Some(60));
}

#[test]
fn a_peer_exceeding_our_window_loses_only_its_own_channel() {
    let mut mux = live(4);
    peer_opens(&mut mux, 7, 100);
    peer_opens(&mut mux, 8, 100);
    mux.attach(8).unwrap();

    let events = mux.accept(PipeFrame::StreamData { generation: 1, channel_id: 7, bytes: b"12345".to_vec() });
    assert_eq!(
        events,
        [
            MuxEvent::Write(PipeFrame::StreamClose {
                generation: 1,
                channel_id: 7,
                reason: StreamCloseReason::ProtocolError
            }),
            MuxEvent::StreamClosed { channel_id: 7, reason: StreamCloseReason::ProtocolError },
        ]
    );
    assert_eq!(mux.diagnostics().protocol_violations, 1);
    assert!(!mux.has_channel(7));
    let events = mux.accept(PipeFrame::StreamData { generation: 1, channel_id: 8, bytes: b"ok".to_vec() });
    assert_eq!(events, [MuxEvent::StreamBytes { channel_id: 8, bytes: b"ok".to_vec() }], "the sibling still works");
    assert!(mux.is_live());
}

#[test]
fn an_overflowing_credit_grant_closes_only_that_channel() {
    let mut mux = live(4);
    peer_opens(&mut mux, 7, u32::MAX);
    let events = mux.accept(PipeFrame::StreamCredit { generation: 1, channel_id: 7, granted_bytes: 1 });
    assert_eq!(
        events.last(),
        Some(&MuxEvent::StreamClosed { channel_id: 7, reason: StreamCloseReason::ProtocolError })
    );
}

#[test]
fn early_bytes_wait_for_the_consumer_and_credit_returns_only_when_consumed() {
    let mut mux = live(8);
    peer_opens(&mut mux, 7, 0);
    assert_eq!(mux.accept(PipeFrame::StreamData { generation: 1, channel_id: 7, bytes: b"ab".to_vec() }), []);
    assert_eq!(mux.accept(PipeFrame::StreamData { generation: 1, channel_id: 7, bytes: b"cd".to_vec() }), []);
    assert_eq!(mux.recv_credit(7), Some(4));
    assert_eq!(
        mux.attach(7).unwrap(),
        [
            MuxEvent::StreamBytes { channel_id: 7, bytes: b"ab".to_vec() },
            MuxEvent::StreamBytes { channel_id: 7, bytes: b"cd".to_vec() },
        ]
    );
    assert_eq!(mux.consumed(7, 4).unwrap(), PipeFrame::StreamCredit { generation: 1, channel_id: 7, granted_bytes: 4 });
    assert_eq!(mux.recv_credit(7), Some(8));
}

#[test]
fn frames_of_a_retired_generation_are_dropped_and_counted() {
    let mut mux = live(8);
    peer_opens(&mut mux, 7, 8);
    let (request_id, _) = mux.request("write-probe", "write-probe-result", &Probe { directory: "/w" }).unwrap();
    let events = mux.begin_generation(G2).unwrap();
    assert!(events.contains(&MuxEvent::StreamClosed { channel_id: 7, reason: StreamCloseReason::GenerationEnded }));
    assert!(events.iter().any(|event| matches!(
        event,
        MuxEvent::Settled(Settlement {
            outcome: RequestOutcome::Ambiguous { reason: SettleReason::GenerationReplaced, .. },
            ..
        })
    )));

    for frame in [
        PipeFrame::StreamOpen { generation: 1, channel_id: 9, window_bytes: 8 },
        PipeFrame::StreamData { generation: 1, channel_id: 7, bytes: b"late".to_vec() },
        PipeFrame::StreamCredit { generation: 1, channel_id: 7, granted_bytes: 1 },
        reply_frame(1, request_id, "write-probe-result"),
        reply_frame(3, 1, "ready"),
    ] {
        assert_eq!(mux.accept(frame), [], "a frame of another generation changes nothing");
    }
    assert_eq!(mux.diagnostics().stale_generation_frames, 5);
    assert_eq!(mux.open_channels(), 0);
    assert_eq!(mux.begin_generation(G1).unwrap_err(), MuxError::GenerationNotAdvancing { current: 2, requested: 1 });
}

#[test]
fn a_reply_settles_its_request_and_other_messages_are_delivered() {
    let mut mux = live(8);
    let (request_id, frame) = mux.request("write-probe", "write-probe-result", &Probe { directory: "/w" }).unwrap();
    let decoded = PipeFrame::decode_exact(&frame.encode().unwrap()).unwrap();
    let header = match &decoded {
        PipeFrame::ControlJson { payload } => ControlEnvelopeHeader::parse(payload).unwrap(),
        other => panic!("{other:?}"),
    };
    assert_eq!((header.generation, header.request_id, header.kind.as_str()), (1, request_id, "write-probe"));

    let unrelated = mux.accept(reply_frame(1, request_id, "engine.heartbeat"));
    assert!(matches!(&unrelated[..], [MuxEvent::Control(control)] if control.kind == "engine.heartbeat"));
    assert_eq!(mux.pending_requests(), 1, "only the expected reply kind settles");

    let settled = mux.accept(reply_frame(1, request_id, "write-probe-result"));
    assert!(matches!(
        &settled[..],
        [MuxEvent::Settled(Settlement { kind, outcome: RequestOutcome::Replied { .. }, .. })] if kind == "write-probe"
    ));
    let duplicate = mux.accept(reply_frame(1, request_id, "write-probe-result"));
    assert!(matches!(&duplicate[..], [MuxEvent::Control(_)]), "a second reply is no longer a settlement");
}

#[test]
fn stop_drain_refuses_new_work_takes_late_replies_and_settles_the_rest_as_ambiguous() {
    let mut mux = live(8);
    peer_opens(&mut mux, 7, 8);
    let (answered, _) = mux.request("write-probe", "write-probe-result", &Probe { directory: "/a" }).unwrap();
    let (unanswered, _) = mux.request("write-probe", "write-probe-result", &Probe { directory: "/b" }).unwrap();
    let deadline = MonotonicInstant::from_nanos(1_000);

    let events = mux.begin_stop_drain(G1, deadline).unwrap();
    assert_eq!(
        events,
        [
            MuxEvent::Write(PipeFrame::StreamClose {
                generation: 1,
                channel_id: 7,
                reason: StreamCloseReason::GenerationEnded
            }),
            MuxEvent::StreamClosed { channel_id: 7, reason: StreamCloseReason::GenerationEnded },
        ]
    );
    assert!(mux.is_draining());
    assert_eq!(mux.request("x", "x.reply", &NoBody {}).unwrap_err(), MuxError::Draining);
    assert_eq!(mux.open_stream(9).unwrap_err(), MuxError::Draining);
    assert_eq!(
        mux.accept(PipeFrame::StreamOpen { generation: 1, channel_id: 9, window_bytes: 8 }),
        [MuxEvent::Write(PipeFrame::StreamClose {
            generation: 1,
            channel_id: 9,
            reason: StreamCloseReason::GenerationEnded
        })]
    );
    assert_eq!(mux.diagnostics().refused_while_draining, 2);
    assert!(mux.notify("shutdown", &NoBody {}).is_ok(), "the stop command itself still goes out");

    let late = mux.accept(reply_frame(1, answered, "write-probe-result"));
    assert!(matches!(&late[..], [MuxEvent::Settled(Settlement { outcome: RequestOutcome::Replied { .. }, .. })]));
    assert_eq!(mux.poll_deadline(MonotonicInstant::from_nanos(999)), [], "not before the deadline");

    let expired = mux.poll_deadline(deadline);
    assert_eq!(
        expired,
        [MuxEvent::Settled(Settlement {
            request_id: unanswered,
            kind: String::from("write-probe"),
            outcome: RequestOutcome::Ambiguous {
                cause: AmbiguousCause::Transport,
                reason: SettleReason::DrainDeadlineExpired
            },
        })]
    );
    assert!(mux.is_retired());
    assert_eq!(mux.notify("shutdown", &NoBody {}).unwrap_err(), MuxError::Retired);
}

#[test]
fn a_stopped_sidecar_settles_everything_in_flight_as_ambiguous_transport() {
    let mut mux = live(8);
    peer_opens(&mut mux, 7, 8);
    let (request_id, _) = mux.request("host-code.begin", "host-code.begin.reply", &NoBody {}).unwrap();
    mux.begin_stop_drain(G1, MonotonicInstant::from_nanos(50)).unwrap();
    let events = mux.sidecar_stopped();
    assert_eq!(
        events,
        [MuxEvent::Settled(Settlement {
            request_id,
            kind: String::from("host-code.begin"),
            outcome: RequestOutcome::Ambiguous {
                cause: AmbiguousCause::Transport,
                reason: SettleReason::SidecarStopped
            },
        })]
    );
    assert_eq!(mux.pending_requests(), 0);
    assert_eq!(mux.sidecar_stopped(), [], "a second stop has nothing left to settle");
}

#[test]
fn stop_drain_is_fenced_to_the_current_generation_and_keeps_the_earlier_deadline() {
    let mut mux = live(8);
    assert_eq!(
        mux.begin_stop_drain(G2, MonotonicInstant::from_nanos(5)).unwrap_err(),
        MuxError::WrongGeneration { current: 1, requested: 2 }
    );
    mux.begin_stop_drain(G1, MonotonicInstant::from_nanos(10)).unwrap();
    mux.begin_stop_drain(G1, MonotonicInstant::from_nanos(99)).unwrap();
    mux.request("a", "a.reply", &NoBody {}).unwrap_err();
    assert!(mux.is_draining());
    mux.poll_deadline(MonotonicInstant::from_nanos(10));
    assert!(mux.is_retired());
}

#[test]
fn replies_to_sidecar_requests_are_fenced_to_the_generation_that_asked() {
    let mut mux = live(8);
    assert!(mux.reply(G1, 41, "write-probe-result", &NoBody {}).is_ok());
    mux.begin_generation(G2).unwrap();
    assert_eq!(
        mux.reply(G1, 41, "write-probe-result", &NoBody {}).unwrap_err(),
        MuxError::WrongGeneration { current: 2, requested: 1 }
    );
}

#[test]
fn local_streams_refuse_the_reserved_channel_and_duplicates() {
    let mut mux = live(8);
    assert_eq!(mux.open_stream(0).unwrap_err(), MuxError::ReservedChannel);
    assert_eq!(mux.open_stream(3).unwrap(), PipeFrame::StreamOpen { generation: 1, channel_id: 3, window_bytes: 8 });
    assert_eq!(mux.open_stream(3).unwrap_err(), MuxError::ChannelInUse(3));
    assert_eq!(mux.send_credit(3), Some(0), "no credit until the peer grants it");
    assert_eq!(
        mux.close_stream(3, StreamCloseReason::Released).unwrap(),
        PipeFrame::StreamClose { generation: 1, channel_id: 3, reason: StreamCloseReason::Released }
    );
    assert_eq!(mux.send_data(3, b"x").unwrap_err(), MuxError::UnknownChannel(3));
    assert_eq!(
        PipeMultiplexer::new(MultiplexerLimits::DEFAULT).unwrap().open_stream(1).unwrap_err(),
        MuxError::NoGeneration
    );
}

#[test]
fn a_generation_beyond_the_wire_field_is_refused() {
    let mut mux = PipeMultiplexer::new(MultiplexerLimits::DEFAULT).unwrap();
    let huge = EngineGeneration::new(u64::from(u32::MAX) + 1);
    assert_eq!(mux.begin_generation(huge).unwrap_err(), MuxError::GenerationOutOfRange(u64::from(u32::MAX) + 1));
}

#[test]
fn debug_output_never_shows_payload_bytes() {
    let mut mux = live(8);
    peer_opens(&mut mux, 7, 8);
    mux.attach(7).unwrap();
    let events = mux.accept(PipeFrame::StreamData { generation: 1, channel_id: 7, bytes: b"sk-live-secret".to_vec() });
    let shown = format!("{events:?}");
    assert!(!shown.contains("sk-live"), "{shown}");
    let control = mux.accept(encode_control(1, 9, "ready", &Probe { directory: "/secret-dir" }).unwrap());
    assert!(!format!("{control:?}").contains("secret-dir"));
}

#[test]
fn the_scrubber_redacts_bearer_tokens_provider_keys_and_secret_members() {
    let cases = [
        ("Authorization: Bearer eyJhbGciOi.payload.sig", "Authorization: [REDACTED]"),
        ("curl -H \"authorization: Basic dXNlcjpwYXNz\" x", "curl -H \"authorization: [REDACTED]\" x"),
        ("retrying with bearer abc123def456", "retrying with bearer [REDACTED]"),
        ("key sk-proj-AbCdEf0123456789 rejected", "key sk-[REDACTED] rejected"),
        ("GET /v1?api_key=AKIA123&page=2", "GET /v1?api_key=[REDACTED]&page=2"),
        ("access_token = tok-1 refresh_token: tok-2", "access_token = [REDACTED] refresh_token: [REDACTED]"),
        (r#"{"password":"hunter2","user":"ann"}"#, r#"{"password":"[REDACTED]","user":"ann"}"#),
        (r#"{"client_secret": "s\"x", "n": 1}"#, r#"{"client_secret": "[REDACTED]", "n": 1}"#),
        ("x-api-key: 0123abcd", "x-api-key: [REDACTED]"),
    ];
    for (input, expected) in cases {
        assert_eq!(scrub_diagnostic_line(input), expected, "{input}");
        assert_eq!(scrub_diagnostic_line(expected), expected, "idempotent: {expected}");
    }
}

#[test]
fn the_scrubber_leaves_ordinary_lines_alone() {
    for line in [
        "engine listening on 127.0.0.1:4096",
        "task-runner finished",
        "sk-short",
        "the secret of success",
        "passwords are hashed",
        "已连接 3 个工具服务",
        "",
    ] {
        assert_eq!(scrub_diagnostic_line(line), line);
    }
}

#[test]
fn the_diagnostic_ring_is_bounded_and_stores_only_scrubbed_lines() {
    let mut ring = DiagnosticRing::new(2);
    ring.push("one");
    ring.push("Authorization: Bearer abcdefgh");
    ring.push("api_key=sk-zzzzzzzzzz");
    let lines: Vec<&str> = ring.lines().collect();
    assert_eq!(lines, ["Authorization: [REDACTED]", "api_key=[REDACTED]"]);
    let mut none = DiagnosticRing::new(0);
    none.push("x");
    assert_eq!(none.lines().count(), 0);
}
