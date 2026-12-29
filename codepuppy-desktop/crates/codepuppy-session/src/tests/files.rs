//! Who has the files of a chat, and which calls of it have a view.

use codepuppy_contracts::entities::{
    CanonicalToolId, ConnectorCallRef, ConnectorViewRef, RiskClassification, ToolAuthority, ToolLocation, ToolOrigin,
};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_contracts::session::{GivenFile, GivenFrom, StepResult};

use super::session;
use super::timeline::{live, mid, pid};
use crate::timeline::{
    AttachmentPart, FileSource, MessageRole, PartPayload, SessionTimeline, Span, StoredFile, TimelineEvent, given_part,
};
use crate::tool_display::{CallFacts, ReportedToolCall, ToolCallStatus, TrustedBindingSet};

/// A chat with these parts in the message `msg_1`.
fn chat(parts: Vec<(&str, PartPayload)>) -> SessionTimeline {
    let message_id = mid("msg_1");
    let begins =
        TimelineEvent::MessageStarted { message_id: message_id.clone(), role: MessageRole::Assistant, turn_id: None };
    let part = |(id, part)| TimelineEvent::PartUpserted { message_id: message_id.clone(), part_id: pid(id), part };
    let mut timeline = SessionTimeline::new(session("ses_1"));
    for (seq, event) in (1..).zip([begins].into_iter().chain(parts.into_iter().map(part))) {
        timeline.apply_live(live(1, seq, event), &TrustedBindingSet::default());
    }
    timeline
}

fn call(facts: CallFacts) -> PartPayload {
    PartPayload::ToolCall(Box::new(ReportedToolCall {
        canonical_id: CanonicalToolId::new("read").unwrap(),
        origin: ToolOrigin::Builtin,
        claimed_authority: ToolAuthority::NotAsserted,
        location: ToolLocation::Local,
        risk: RiskClassification::Low,
        status: ToolCallStatus::Completed,
        title: String::from("read"),
        summary: String::new(),
        facts,
    }))
}

#[test]
fn a_file_that_went_out_is_asked_of_whoever_has_it_as_it_was_then() {
    let sent = |url: &str| PartPayload::Attachment(AttachmentPart { url: url.to_owned(), ..AttachmentPart::default() });
    let file = |index| GivenFile {
        index,
        name: format!("{index}.png"),
        from: GivenFrom::Call { mime: String::from("image/png") },
    };
    let given = StepResult::Given(vec![file(1), file(3)].into());
    let timeline = chat(vec![
        ("carried", sent("data:image/png;base64,aGk=")),
        ("lay", sent("file:///Users/a/project/a.png")),
        ("tool:1", call(CallFacts { result: Some(Box::new(given)), ..CallFacts::default() })),
    ]);
    let source = |part| timeline.source_of(&mid("msg_1"), &part);
    assert_eq!(source(pid("carried")), FileSource::Address("data:image/png;base64,aGk="));
    assert_eq!(source(pid("lay")), FileSource::Engine(StoredFile::Sent(pid("lay"))), "another may lie there by now");
    let part = given_part(&pid("tool:1"), 3).unwrap();
    assert_eq!(source(part), FileSource::Engine(StoredFile::Given { call: pid("tool:1"), index: 3 }));
    assert_eq!(source(pid("gone")), FileSource::Engine(StoredFile::Sent(pid("gone"))));
}

#[test]
fn the_calls_with_a_view_are_told_in_order_with_when_their_step_ended() {
    let view = Some(ConnectorViewRef { server_key: String::from("k"), resource_uri: String::from("ui://a") });
    let of = |id: &str, view: &Option<ConnectorViewRef>| ConnectorCallRef {
        call_id: id.to_owned(),
        connector: String::from("maps"),
        tool: String::from("draw"),
        view: view.clone(),
    };
    let ended = UtcTimestamp::from_epoch_millis(9);
    let step = |calls: Vec<ConnectorCallRef>, time| {
        call(CallFacts { time, connector_calls: Some(Box::new(calls)), ..CallFacts::default() })
    };
    let timeline = chat(vec![
        ("tool:1", step(vec![of("a", &view), of("b", &None), of("c", &view)], Span::over(ended))),
        ("tool:2", call(CallFacts::default())),
        ("tool:3", step(vec![of("d", &view)], Span::default())),
    ]);
    let calls: Vec<_> = timeline.viewed_calls().collect();
    assert_eq!(calls, [("a", Some(ended)), ("c", Some(ended)), ("d", None)]);
}
