//! Golden byte vectors, malformed-frame rejection and credit backpressure (D4, R2, S4).

use super::*;

const CONTROL: &str = r#"{"v":1,"generation":7,"requestId":42,"kind":"host-code.begin.reply","attemptId":"a1"}"#;

/// Frame and its exact wire bytes. The Node bootstrap shim decodes the same vectors.
fn golden() -> Vec<(PipeFrame, Vec<u8>)> {
    let control_len = u32::try_from(CONTROL.len()).unwrap().to_be_bytes();
    vec![
        (
            PipeFrame::ControlJson { payload: CONTROL.as_bytes().to_vec() },
            [&[0x01][..], &control_len, CONTROL.as_bytes()].concat(),
        ),
        (
            PipeFrame::StreamOpen { generation: 7, channel_id: 3, window_bytes: 65_536 },
            vec![0x02, 0, 0, 0, 12, 0, 0, 0, 7, 0, 0, 0, 3, 0, 1, 0, 0],
        ),
        (
            PipeFrame::StreamData { generation: 7, channel_id: 3, bytes: b"ls\n".to_vec() },
            vec![0x03, 0, 0, 0, 11, 0, 0, 0, 7, 0, 0, 0, 3, b'l', b's', b'\n'],
        ),
        (
            PipeFrame::StreamData { generation: 7, channel_id: 3, bytes: Vec::new() },
            vec![0x03, 0, 0, 0, 8, 0, 0, 0, 7, 0, 0, 0, 3],
        ),
        (
            PipeFrame::StreamCredit { generation: 7, channel_id: 3, granted_bytes: 0xdead_beef },
            vec![0x04, 0, 0, 0, 12, 0, 0, 0, 7, 0, 0, 0, 3, 0xde, 0xad, 0xbe, 0xef],
        ),
        (
            PipeFrame::StreamClose { generation: u32::MAX, channel_id: 1, reason: StreamCloseReason::Released },
            vec![0x05, 0, 0, 0, 9, 0xff, 0xff, 0xff, 0xff, 0, 0, 0, 1, 2],
        ),
    ]
}

#[test]
fn golden_vectors_round_trip_byte_for_byte() {
    for (frame, bytes) in golden() {
        assert_eq!(frame.encode().unwrap(), bytes, "{frame:?}");
        assert_eq!(PipeFrame::decode_exact(&bytes).unwrap(), frame);
        assert_eq!(PipeFrame::decode_prefix(&bytes).unwrap(), Some((frame, bytes.len())));
    }
}

#[test]
fn a_stream_of_concatenated_frames_decodes_in_order_and_waits_for_partial_frames() {
    let frames: Vec<PipeFrame> = golden().into_iter().map(|(frame, _)| frame).collect();
    let wire: Vec<u8> = golden().into_iter().flat_map(|(_, bytes)| bytes).collect();
    let mut decoded = Vec::new();
    let mut rest = wire.as_slice();
    while let Some((frame, consumed)) = PipeFrame::decode_prefix(rest).unwrap() {
        decoded.push(frame);
        rest = &rest[consumed..];
    }
    assert!(rest.is_empty());
    assert_eq!(decoded, frames);
    // Every strict prefix of one frame is "read more", never an error or a frame.
    let (_, open) = &golden()[1];
    for end in 0..open.len() {
        assert_eq!(PipeFrame::decode_prefix(&open[..end]), Ok(None), "prefix {end}");
    }
}

#[test]
fn close_reasons_have_stable_one_byte_wire_values() {
    let wire: Vec<u8> = StreamCloseReason::ALL.iter().map(|reason| reason.wire()).collect();
    assert_eq!(wire, [0, 1, 2, 3, 4]);
    for reason in StreamCloseReason::ALL {
        assert_eq!(StreamCloseReason::from_wire(reason.wire()), Some(reason));
    }
    assert_eq!(StreamCloseReason::from_wire(5), None);
}

#[test]
fn malformed_frames_are_typed_errors() {
    let cases: Vec<(Vec<u8>, PipeFrameError)> = vec![
        (vec![0x09, 0, 0, 0, 0], PipeFrameError::UnknownKind(0x09)),
        (vec![0x00], PipeFrameError::UnknownKind(0x00)),
        // Oversized is refused from the header alone, before any payload arrives.
        (
            vec![0x03, 0xff, 0xff, 0xff, 0xff],
            PipeFrameError::Oversized { announced: 0xffff_ffff, max: MAX_PIPE_FRAME_BYTES },
        ),
        (
            [&[0x03][..], &(MAX_PIPE_FRAME_BYTES + 1).to_be_bytes()].concat(),
            PipeFrameError::Oversized { announced: u64::from(MAX_PIPE_FRAME_BYTES) + 1, max: MAX_PIPE_FRAME_BYTES },
        ),
        (vec![0x02, 0, 0, 0, 4, 0, 0, 0, 7], PipeFrameError::MalformedPayload { kind: 0x02, len: 4 }),
        (vec![0x03, 0, 0, 0, 3, 0, 0, 7], PipeFrameError::MalformedPayload { kind: 0x03, len: 3 }),
        (
            vec![0x04, 0, 0, 0, 13, 0, 0, 0, 7, 0, 0, 0, 3, 0, 0, 0, 1, 9],
            PipeFrameError::MalformedPayload { kind: 0x04, len: 13 },
        ),
        (vec![0x05, 0, 0, 0, 9, 0, 0, 0, 7, 0, 0, 0, 3, 9], PipeFrameError::UnknownCloseReason(9)),
        (vec![0x02, 0, 0, 0, 12, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0, 1], PipeFrameError::ReservedChannel),
        (vec![0x01, 0, 0, 0, 2, 0xc3, 0x28], PipeFrameError::InvalidUtf8),
        (vec![0x01, 0, 0, 0, 2, b'{', b'}'], PipeFrameError::InvalidControlEnvelope),
    ];
    for (bytes, expected) in cases {
        assert_eq!(PipeFrame::decode_prefix(&bytes), Err(expected), "{bytes:?}");
    }
    let (_, open) = &golden()[1];
    assert_eq!(PipeFrame::decode_exact(&open[..10]), Err(PipeFrameError::Truncated { needed: 7 }));
    assert_eq!(PipeFrame::decode_exact(&[open.as_slice(), &[0]].concat()), Err(PipeFrameError::TrailingBytes(1)));
}

#[test]
fn control_envelopes_need_version_one_and_a_printable_kind() {
    let header = ControlEnvelopeHeader::parse(CONTROL.as_bytes()).unwrap();
    assert_eq!((header.generation, header.request_id, header.kind.as_str()), (7, 42, "host-code.begin.reply"));
    for bad in [
        r#"{"v":2,"generation":7,"requestId":1,"kind":"ready"}"#,
        r#"{"generation":7,"requestId":1,"kind":"ready"}"#,
        r#"{"v":1,"generation":-1,"requestId":1,"kind":"ready"}"#,
        r#"{"v":1,"generation":7,"kind":"ready"}"#,
        r#"{"v":1,"generation":7,"requestId":1,"kind":""}"#,
        r#"{"v":1,"generation":7,"requestId":1,"kind":"has space"}"#,
    ] {
        assert_eq!(ControlEnvelopeHeader::parse(bad.as_bytes()), Err(PipeFrameError::InvalidControlEnvelope), "{bad}");
        assert!(PipeFrame::control(bad.as_bytes().to_vec()).is_err());
        assert!(PipeFrame::ControlJson { payload: bad.as_bytes().to_vec() }.encode().is_err());
    }
    let payload = header.to_payload().unwrap();
    assert_eq!(ControlEnvelopeHeader::parse(&payload).unwrap(), header);
}

#[test]
fn encoding_refuses_the_reserved_channel_and_never_prints_payloads() {
    let frame = PipeFrame::StreamData { generation: 1, channel_id: 0, bytes: vec![1] };
    assert_eq!(frame.encode(), Err(PipeFrameError::ReservedChannel));
    let secret =
        PipeFrame::control(br#"{"v":1,"generation":1,"requestId":1,"kind":"auth","password":"hunter2"}"#.to_vec())
            .unwrap();
    assert!(!format!("{secret:?}").contains("hunter2"));
}

#[test]
fn credit_window_refuses_data_beyond_its_credit_and_replenishes_without_overflow() {
    let mut window = CreditWindow::open(7, 3, 4);
    assert_eq!(window.consume(7, 3, 3), Ok(()));
    assert_eq!(window.available(), 1);
    assert_eq!(window.consume(7, 3, 2), Err(CreditError::InsufficientCredit { available: 1, requested: 2 }));
    assert_eq!(window.available(), 1, "a refused frame spends nothing");
    assert_eq!(window.apply(&PipeFrame::StreamCredit { generation: 7, channel_id: 3, granted_bytes: 10 }), Ok(()));
    assert_eq!(window.apply(&PipeFrame::StreamData { generation: 7, channel_id: 3, bytes: vec![0; 11] }), Ok(()));
    assert_eq!(window.available(), 0);
    assert_eq!(window.grant(7, 3, u32::MAX), Ok(()));
    assert_eq!(window.grant(7, 3, 1), Err(CreditError::CreditOverflow { available: u32::MAX, granted: 1 }));
    assert_eq!(window.available(), u32::MAX);
    assert_eq!(
        window.consume(7, 3, usize::MAX),
        Err(CreditError::InsufficientCredit { available: u32::MAX, requested: u64::try_from(usize::MAX).unwrap() })
    );
}

#[test]
fn credit_window_ignores_stale_generations_and_closes_once() {
    let mut window = CreditWindow::open(7, 3, 8);
    let stale = PipeFrame::StreamCredit { generation: 6, channel_id: 3, granted_bytes: 100 };
    assert_eq!(window.apply(&stale), Err(CreditError::StaleGeneration { frame: 6, current: 7 }));
    assert_eq!(window.consume(7, 4, 1), Err(CreditError::WrongChannel { frame: 4, channel: 3 }));
    assert_eq!(window.available(), 8);
    assert_eq!(
        window.apply(&PipeFrame::ControlJson { payload: CONTROL.as_bytes().to_vec() }),
        Err(CreditError::NotAStreamFrame)
    );
    assert_eq!(
        window.apply(&PipeFrame::StreamClose { generation: 7, channel_id: 3, reason: StreamCloseReason::Eof }),
        Ok(())
    );
    assert!(window.is_closed());
    assert_eq!(window.consume(7, 3, 0), Err(CreditError::Closed));
    // A generation change retires a window of the previous generation.
    let mut old = CreditWindow::open(7, 5, 8);
    assert!(!old.retire_unless(7));
    assert!(old.retire_unless(8));
    assert_eq!((old.available(), old.grant(7, 5, 1)), (0, Err(CreditError::Closed)));
}

#[test]
fn a_json_array_is_never_a_control_envelope() {
    let array = br#"[1, 7, 42, "ready"]"#.to_vec();
    let malformed = PipeFrameError::MalformedPayload { kind: 0x01, len: array.len() };
    assert_eq!(ControlEnvelopeHeader::parse(&array), Err(malformed));
    assert_eq!(PipeFrame::control(array.clone()), Err(malformed));
    let mut wire = vec![0x01];
    wire.extend_from_slice(&u32::try_from(array.len()).unwrap().to_be_bytes());
    wire.extend_from_slice(&array);
    assert_eq!(PipeFrame::decode_exact(&wire), Err(malformed));
    // Surrounding whitespace is fine; a trailing non-brace is not.
    let spaced = br#"  {"v":1,"generation":7,"requestId":42,"kind":"ready"}  "#;
    assert!(ControlEnvelopeHeader::parse(spaced).is_ok());
    let trailing = br#"{"v":1,"generation":7,"requestId":42,"kind":"ready"} 1"#;
    assert!(matches!(ControlEnvelopeHeader::parse(trailing), Err(PipeFrameError::MalformedPayload { .. })));
}

#[test]
fn oversized_payloads_are_refused_before_any_payload_copy() {
    let max = usize::try_from(MAX_PIPE_FRAME_BYTES).unwrap();
    // Exactly at the cap encodes (8 address bytes + data).
    let at_cap = PipeFrame::StreamData { generation: 1, channel_id: 2, bytes: vec![0; max - 8] };
    assert_eq!(at_cap.encode().unwrap().len(), max + PIPE_FRAME_HEADER_BYTES);
    let over = PipeFrame::StreamData { generation: 1, channel_id: 2, bytes: vec![0; max - 7] };
    assert_eq!(
        over.encode(),
        Err(PipeFrameError::Oversized { announced: u64::from(MAX_PIPE_FRAME_BYTES) + 1, max: MAX_PIPE_FRAME_BYTES })
    );
    let mut control = br#"{"v":1,"generation":1,"requestId":1,"kind":"big","pad":""#.to_vec();
    control.resize(max + 1, b' ');
    assert!(matches!(ControlEnvelopeHeader::parse(&control), Err(PipeFrameError::Oversized { .. })));
    // A decoder refuses the header alone: the 5 header bytes announce more than the cap.
    let mut header = vec![0x03];
    header.extend_from_slice(&(MAX_PIPE_FRAME_BYTES + 1).to_be_bytes());
    assert!(matches!(PipeFrame::decode_prefix(&header), Err(PipeFrameError::Oversized { .. })));
}
