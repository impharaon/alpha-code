#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::RefCell;

use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration};
use codepuppy_contracts::models::ModelId;

use super::*;

fn fence(epoch: u64) -> EpochFence {
    EpochFence {
        account_epoch: AccountEpoch::new(epoch),
        engine_generation: EngineGeneration::new(1),
        workspace_id: None,
    }
}

fn spec(route: ModelRoute, source: ModelSource) -> ModelCallSpec {
    let provider_id = route.provider_id().clone();
    ModelCallSpec {
        call_id: RequestId::new("call-1").unwrap(),
        fence: fence(1),
        route,
        endpoint: ServerEndpoint::new("https://api.example.test").unwrap(),
        model: ModelKey { source, provider_id, model_id: ModelId::new("m").unwrap() },
    }
}

fn byok() -> ModelRoute {
    ModelRoute::ByokDirect { provider_id: ProviderId::new("byok-openrouter").unwrap() }
}

/// Answers per route and records which routes were asked.
struct Recording {
    byok: RouteCredential,
    platform: RouteCredential,
    custom: RouteCredential,
    asked: RefCell<Vec<RouteKind>>,
}

impl Recording {
    fn new(byok: RouteCredential) -> Self {
        Self {
            byok,
            platform: RouteCredential::Present(Redacted::new(String::from("platform-token"))),
            custom: RouteCredential::NotRequired,
            asked: RefCell::new(Vec::new()),
        }
    }
}

impl RouteCredentials for Recording {
    fn credential(&self, route: &ModelRoute) -> RouteCredential {
        self.asked.borrow_mut().push(route.kind());
        match route.kind() {
            RouteKind::Byok => self.byok.clone(),
            RouteKind::Platform => self.platform.clone(),
            RouteKind::Custom => self.custom.clone(),
        }
    }
}

fn open_stream() -> LocalModelStream {
    let credentials = Recording::new(RouteCredential::Present(Redacted::new(String::from("sk-user"))));
    LocalModelStream::new(&prepare_call(spec(byok(), ModelSource::Byok), &credentials).unwrap())
}

fn part(seq: u64, events: Vec<StreamEvent>) -> StreamPart {
    StreamPart { call_id: RequestId::new("call-1").unwrap(), seq, events }
}

fn text(value: &str) -> StreamEvent {
    StreamEvent::TextDelta { text: value.into() }
}

#[test]
fn a_missing_byok_key_fails_the_call_and_never_asks_the_platform_route() {
    for missing in [RouteCredential::Missing, RouteCredential::NotRequired] {
        let credentials = Recording::new(missing);
        assert_eq!(
            prepare_call(spec(byok(), ModelSource::Byok), &credentials).unwrap_err(),
            ModelStreamError::MissingCredential { route: RouteKind::Byok }
        );
        assert_eq!(*credentials.asked.borrow(), [RouteKind::Byok], "only the call's own route is consulted");
    }
}

#[test]
fn each_route_takes_only_its_own_credential() {
    let credentials = Recording::new(RouteCredential::Present(Redacted::new(String::from("sk-user"))));
    let prepared = prepare_call(spec(byok(), ModelSource::Byok), &credentials).unwrap();
    assert_eq!(prepared.credential.as_ref().map(|secret| secret.expose_secret().as_str()), Some("sk-user"));
    assert!(!format!("{prepared:?}").contains("sk-user"));

    let custom = ModelRoute::CustomEndpoint { provider_id: ProviderId::new("local").unwrap() };
    let prepared = prepare_call(spec(custom, ModelSource::Custom), &credentials).unwrap();
    assert_eq!(prepared.credential, None, "a custom endpoint may need no credential");

    let mut signed_out = Recording::new(RouteCredential::Missing);
    signed_out.platform = RouteCredential::Missing;
    let platform = ModelRoute::PlatformGateway { provider_id: ProviderId::new("codepuppy").unwrap() };
    assert_eq!(
        prepare_call(spec(platform, ModelSource::Platform), &signed_out).unwrap_err(),
        ModelStreamError::MissingCredential { route: RouteKind::Platform }
    );
}

#[test]
fn a_call_cannot_switch_routes_away_from_its_model() {
    let credentials = Recording::new(RouteCredential::Missing);
    let platform = ModelRoute::PlatformGateway { provider_id: ProviderId::new("byok-openrouter").unwrap() };
    assert_eq!(
        prepare_call(spec(platform, ModelSource::Byok), &credentials).unwrap_err(),
        ModelStreamError::RouteMismatch { route: RouteKind::Platform, model_source: ModelSource::Byok }
    );
    assert!(credentials.asked.borrow().is_empty(), "a mismatched route is refused before any credential is read");
    let mut other_provider = spec(byok(), ModelSource::Byok);
    other_provider.model.provider_id = ProviderId::new("byok-anthropic").unwrap();
    assert_eq!(prepare_call(other_provider, &credentials).unwrap_err(), ModelStreamError::ProviderMismatch);
}

#[test]
fn parts_are_accepted_in_sequence_until_the_finish() {
    let mut stream = open_stream();
    let first = stream.accept(part(0, vec![text("Hel"), text("lo")]), &fence(1)).unwrap();
    assert_eq!(first, StreamAccept::Events { events: vec![text("Hel"), text("lo")], terminal: None });
    let usage = TokenUsage { input_tokens: 3, output_tokens: 2, reasoning_tokens: None, cached_input_tokens: None };
    let last = stream
        .accept(
            part(1, vec![StreamEvent::Usage { usage }, StreamEvent::Finish { reason: FinishReason::Stop }]),
            &fence(1),
        )
        .unwrap();
    assert!(matches!(last, StreamAccept::Events { terminal: Some(StreamTerminal::Finished(FinishReason::Stop)), .. }));
    assert!(!stream.is_open());
    assert_eq!(
        stream.accept(part(2, vec![text("late")]), &fence(1)).unwrap_err(),
        ModelStreamError::PostTerminal { seq: 2 }
    );
    assert_eq!(stream.abort(), None, "an ended call has nothing to cancel");
}

#[test]
fn a_sequence_gap_ends_the_call() {
    let mut stream = open_stream();
    stream.accept(part(0, vec![text("a")]), &fence(1)).unwrap();
    assert_eq!(
        stream.accept(part(2, vec![text("c")]), &fence(1)).unwrap_err(),
        ModelStreamError::StreamGapDetected { expected: 1, actual: 2 }
    );
    assert_eq!(
        stream.accept(part(1, vec![text("b")]), &fence(1)).unwrap_err(),
        ModelStreamError::PostTerminal { seq: 1 },
        "a gap is not repaired by the missing part arriving later"
    );
    let mut replayed = open_stream();
    replayed.accept(part(0, vec![text("a")]), &fence(1)).unwrap();
    assert_eq!(
        replayed.accept(part(0, vec![text("a")]), &fence(1)).unwrap_err(),
        ModelStreamError::StreamGapDetected { expected: 1, actual: 0 }
    );
}

#[test]
fn empty_batches_foreign_parts_and_events_after_the_end_are_refused() {
    let mut empty = open_stream();
    assert_eq!(empty.accept(part(0, Vec::new()), &fence(1)).unwrap_err(), ModelStreamError::EmptyBatch { seq: 0 });
    let mut foreign = open_stream();
    let other = StreamPart { call_id: RequestId::new("call-2").unwrap(), seq: 0, events: vec![text("x")] };
    assert_eq!(foreign.accept(other, &fence(1)).unwrap_err(), ModelStreamError::CallIdMismatch);
    let mut trailing = open_stream();
    assert_eq!(
        trailing
            .accept(part(0, vec![StreamEvent::Finish { reason: FinishReason::Stop }, text("x")]), &fence(1))
            .unwrap_err(),
        ModelStreamError::PostTerminal { seq: 0 }
    );
}

#[test]
fn abort_cancels_once_and_drops_later_parts_without_a_synthetic_finish() {
    let mut stream = open_stream();
    stream.accept(part(0, vec![text("a")]), &fence(1)).unwrap();
    assert_eq!(stream.abort(), Some(CancellationSignal { call_id: RequestId::new("call-1").unwrap() }));
    assert_eq!(stream.abort(), None, "exactly one cancellation");
    for seq in [1, 2] {
        let late = part(seq, vec![StreamEvent::Finish { reason: FinishReason::Stop }]);
        assert_eq!(stream.accept(late, &fence(1)).unwrap(), StreamAccept::Dropped);
    }
}

#[test]
fn a_changed_epoch_fence_cancels_the_call_once() {
    let mut stream = open_stream();
    stream.accept(part(0, vec![text("a")]), &fence(1)).unwrap();
    assert_eq!(
        stream.accept(part(1, vec![text("b")]), &fence(2)).unwrap(),
        StreamAccept::Cancelled(CancellationSignal { call_id: RequestId::new("call-1").unwrap() })
    );
    assert_eq!(stream.accept(part(2, vec![text("c")]), &fence(2)).unwrap(), StreamAccept::Dropped);
    assert_eq!(stream.abort(), None);
}

#[test]
fn tool_calls_must_start_before_their_deltas() {
    let mut stream = open_stream();
    let unknown = StreamEvent::ToolCallDelta { tool_call_id: "t1".into(), input_delta: "{".into() };
    assert_eq!(
        stream.accept(part(0, vec![unknown]), &fence(1)).unwrap_err(),
        ModelStreamError::ToolCallUnknown { tool_call_id: "t1".into() }
    );
    let mut stream = open_stream();
    let start = StreamEvent::ToolCallStart { tool_call_id: "t1".into(), tool_name: "read".into() };
    let delta = StreamEvent::ToolCallDelta { tool_call_id: "t1".into(), input_delta: "{}".into() };
    let ready = StreamEvent::ToolCallReady { tool_call_id: "t1".into() };
    stream.accept(part(0, vec![start.clone(), delta, ready.clone()]), &fence(1)).unwrap();
    assert_eq!(
        stream.accept(part(1, vec![ready]), &fence(1)).unwrap_err(),
        ModelStreamError::ToolCallUnknown { tool_call_id: "t1".into() },
        "a finished tool call takes no more events"
    );
    let mut stream = open_stream();
    stream.accept(part(0, vec![start.clone()]), &fence(1)).unwrap();
    assert_eq!(
        stream.accept(part(1, vec![start]), &fence(1)).unwrap_err(),
        ModelStreamError::ToolCallDuplicate { tool_call_id: "t1".into() }
    );
}

#[test]
fn a_model_failure_ends_the_call_as_reported_with_its_diagnostic_scrubbed() {
    let mut stream = open_stream();
    let failure = ModelFailure {
        category: ModelFailureCategory::Authentication,
        retryable: false,
        status: Some(401),
        diagnostic: Some(String::from("invalid key sk-abcdef123456")),
    };
    let accepted = stream.accept(part(0, vec![StreamEvent::Error { error: failure }]), &fence(1)).unwrap();
    let expected = ModelFailure {
        category: ModelFailureCategory::Authentication,
        retryable: false,
        status: Some(401),
        diagnostic: Some(String::from("invalid key sk-[REDACTED]")),
    };
    assert_eq!(
        accepted,
        StreamAccept::Events {
            events: vec![StreamEvent::Error { error: expected.clone() }],
            terminal: Some(StreamTerminal::Failed(expected)),
        }
    );
}

#[test]
fn the_part_wire_form_is_camel_case_with_typed_events() {
    let wire = r#"{"callId":"call-1","seq":0,"events":[{"type":"tool-call-start","toolCallId":"t","toolName":"read"},{"type":"finish","reason":{"kind":"other","raw":"pause_turn"}}]}"#;
    let parsed: StreamPart = serde_json::from_str(wire).unwrap();
    assert_eq!(parsed.events[1], StreamEvent::Finish { reason: FinishReason::Other { raw: "pause_turn".into() } });
    assert_eq!(serde_json::to_string(&parsed).unwrap(), wire);
    assert!(serde_json::from_str::<StreamPart>(r#"{"callId":"c","seq":0,"events":[{"type":"bogus"}]}"#).is_err());
    let route = serde_json::to_string(&byok()).unwrap();
    assert_eq!(route, r#"{"kind":"byok-direct","providerId":"byok-openrouter"}"#);
}
