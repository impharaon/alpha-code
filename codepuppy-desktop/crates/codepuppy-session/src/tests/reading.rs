//! Whether the assistant has read what the user attached, as the calls of the timeline tell it.

use codepuppy_contracts::entities::{
    CanonicalToolId, RiskClassification, ToolAuthority, ToolLocation, ToolOrigin, TurnId,
};
use codepuppy_contracts::primitives::UtcTimestamp;

use super::session;
use super::timeline::{live, mid, pid};
use crate::timeline::{
    AttachmentPart, FileReading, FileState, LiveOutcome, MessageRole, PartPayload, ReaderState, ReadingFault,
    ReadingOutcome, SessionTimeline, TimelineEvent, TurnPhase,
};
use crate::tool_display::{CallFacts, ReportedToolCall, ToolCallStatus, TrustedBindingSet};

const COPY: &str = ".codepuppy/attachments/0f0e0d0c-0b0a-0908-0706-050403020100/合同.pdf";
const CLIP: &str = "/Users/a/Movies/站会.mp4";

fn contract() -> AttachmentPart {
    AttachmentPart {
        mime: String::from("application/pdf"),
        url: COPY.to_owned(),
        filename: Some(String::from("合同.pdf")),
        size: Some(1_200),
        reader: Some("codepuppy-pdf"),
    }
}

fn clip() -> AttachmentPart {
    AttachmentPart {
        url: CLIP.to_owned(),
        filename: Some(String::from("站会.mp4")),
        reader: Some("codepuppy-video"),
        ..AttachmentPart::default()
    }
}

/// A chat whose engine told of the events so far.
struct Chat(SessionTimeline, u64);

impl Chat {
    fn new() -> Self {
        Self(SessionTimeline::new(session("ses_1")), 0)
    }

    fn hear(&mut self, event: TimelineEvent) -> &mut Self {
        self.1 += 1;
        assert_eq!(self.0.apply_live(live(1, self.1, event), &TrustedBindingSet::default()), LiveOutcome::Applied);
        self
    }

    fn says(&mut self, id: &str, role: MessageRole, turn: &str) -> &mut Self {
        let turn_id = Some(TurnId::new(turn).unwrap());
        self.hear(TimelineEvent::MessageStarted { message_id: mid(id), role, turn_id })
    }

    fn runs(&mut self, turn: &str) -> &mut Self {
        self.hear(TimelineEvent::ExecutionStarted { turn_id: Some(TurnId::new(turn).unwrap()) })
    }

    /// The call `id` of the answer `of` that was to read `url`. Nobody vouches for its tool.
    fn calls(&mut self, of: &str, id: &str, status: ToolCallStatus, url: &str, outcome: ReadingOutcome) -> &mut Self {
        let readings = Some(Box::new(vec![FileReading { url: url.to_owned(), outcome }]));
        let part = PartPayload::ToolCall(Box::new(ReportedToolCall {
            canonical_id: CanonicalToolId::new("mcp:codepuppy-pdf:read_pdf").unwrap(),
            origin: ToolOrigin::Mcp,
            claimed_authority: ToolAuthority::NotAsserted,
            location: ToolLocation::Local,
            risk: RiskClassification::Mid,
            status,
            title: String::from("读取 PDF 文档"),
            summary: String::new(),
            facts: CallFacts { readings, ..CallFacts::default() },
        }));
        self.hear(TimelineEvent::PartUpserted { message_id: mid(of), part_id: pid(id), part })
    }

    fn state(&self, of: &str, reader: Option<ReaderState>) -> Option<FileState> {
        self.0.file_state(&mid(of), &contract(), reader)
    }
}

#[test]
fn a_document_was_read_once_a_call_read_it_whatever_came_before_or_after() {
    use ReadingOutcome::{AtWork, Blank, Failed, Read};
    let mut chat = Chat::new();
    chat.says("msg_u", MessageRole::User, "turn_1");
    // The engine has the message and does nothing for it yet.
    let since = UtcTimestamp::from_epoch_millis(1);
    chat.hear(TimelineEvent::PhaseChanged { phase: TurnPhase::Admitted, since });
    let readers = [None, Some(ReaderState::Runs), Some(ReaderState::Starts), Some(ReaderState::Gone)];
    let not_running = FileState::Failed(ReadingFault::NotRunning);
    let waiting = [FileState::Kept, FileState::Kept, FileState::Waits, not_running].map(Some);
    assert_eq!(readers.map(|reader| chat.state("msg_u", reader)), waiting);
    chat.runs("turn_1").says("msg_a", MessageRole::Assistant, "turn_1");
    assert_eq!(readers.map(|reader| chat.state("msg_u", reader)), waiting);

    let other = "/Users/a/project/别的.pdf";
    chat.calls("msg_a", "tool:0", ToolCallStatus::Completed, other, Read);
    assert_eq!(chat.state("msg_u", None), Some(FileState::Kept), "that was another file");
    // The calls that follow say it all: where its reader stands says nothing any more.
    for (id, status, outcome, expected) in [
        ("tool:1", ToolCallStatus::Running, AtWork, FileState::Kept),
        ("tool:1", ToolCallStatus::Error, Failed(ReadingFault::TimedOut), FileState::Failed(ReadingFault::TimedOut)),
        (
            "tool:2",
            ToolCallStatus::Error,
            Failed(ReadingFault::Unreadable),
            FileState::Failed(ReadingFault::Unreadable),
        ),
        ("tool:3", ToolCallStatus::Running, AtWork, FileState::Failed(ReadingFault::Unreadable)),
        ("tool:3", ToolCallStatus::Completed, Blank, FileState::Blank),
        ("tool:4", ToolCallStatus::Completed, Read, FileState::Read),
        ("tool:5", ToolCallStatus::Error, Failed(ReadingFault::Unsaid), FileState::Read),
    ] {
        chat.calls("msg_a", id, status, COPY, outcome);
        assert_eq!(readers.map(|reader| chat.state("msg_u", reader)), [Some(expected); 4], "{id}: {outcome:?}");
    }
    chat.hear(TimelineEvent::ExecutionIdle);
    assert_eq!(chat.state("msg_u", None), Some(FileState::Read));
}

#[test]
fn a_turn_that_is_over_without_a_reading_says_so_and_one_that_goes_on_does_not() {
    use ReadingOutcome::AtWork;
    let mut chat = Chat::new();
    chat.says("msg_u", MessageRole::User, "turn_1").runs("turn_1").says("msg_a", MessageRole::Assistant, "turn_1");
    // What the user says meanwhile joins the turn that runs.
    chat.says("msg_v", MessageRole::User, "turn_1");
    assert_eq!(["msg_u", "msg_v"].map(|of| chat.state(of, None)), [Some(FileState::Kept); 2]);
    // The stream is down: nobody knows whether the turn that ran last goes on.
    let mut deaf = chat.0.clone();
    deaf.disconnect();
    assert_eq!(deaf.file_state(&mid("msg_v"), &contract(), None), Some(FileState::Kept));

    chat.hear(TimelineEvent::ExecutionIdle);
    assert_eq!(["msg_u", "msg_v"].map(|of| chat.state(of, None)), [Some(FileState::NotRead); 2]);
    assert_eq!(chat.state("msg_u", Some(ReaderState::Starts)), Some(FileState::NotRead), "nobody waits any more");
    let gone = Some(FileState::Failed(ReadingFault::NotRunning));
    assert_eq!(chat.state("msg_u", Some(ReaderState::Gone)), gone, "it could not have been read");

    // The next turn is about something else.
    chat.says("msg_w", MessageRole::User, "turn_2").runs("turn_2").says("msg_b", MessageRole::Assistant, "turn_2");
    let states = ["msg_u", "msg_v", "msg_w"].map(|of| chat.state(of, None));
    assert_eq!(states, [FileState::NotRead, FileState::NotRead, FileState::Kept].map(Some));
    // It may still ask for what was sent before, and only what a call ended with counts.
    chat.calls("msg_b", "tool:1", ToolCallStatus::Running, COPY, AtWork);
    assert_eq!(chat.state("msg_u", None), Some(FileState::Kept));
    chat.calls("msg_b", "tool:1", ToolCallStatus::Unknown, COPY, AtWork);
    assert_eq!(chat.state("msg_u", None), Some(FileState::NotRead));
}

#[test]
fn a_text_went_along_and_of_a_clip_only_what_a_reader_did_is_told() {
    let mut chat = Chat::new();
    chat.says("msg_u", MessageRole::User, "turn_1").runs("turn_1").says("msg_a", MessageRole::Assistant, "turn_1");
    let of = |chat: &Chat, file: &AttachmentPart| chat.0.file_state(&mid("msg_u"), file, None);
    let along = |mime: &str| AttachmentPart { mime: mime.to_owned(), ..AttachmentPart::default() };
    for (mime, expected) in [
        ("text/plain", Some(FileState::Sent)),
        ("application/x-directory", Some(FileState::Sent)),
        ("image/png", None),
        ("application/octet-stream", None),
    ] {
        assert_eq!(of(&chat, &along(mime)), expected, "{mime}");
    }
    assert_eq!(of(&chat, &clip()), None);
    chat.calls("msg_a", "tool:1", ToolCallStatus::Running, CLIP, ReadingOutcome::AtWork);
    assert_eq!(of(&chat, &clip()), None);
    let failed = ReadingOutcome::Failed(ReadingFault::Unreadable);
    chat.calls("msg_a", "tool:1", ToolCallStatus::Error, CLIP, failed);
    assert_eq!(of(&chat, &clip()), Some(FileState::Failed(ReadingFault::Unreadable)));
    chat.calls("msg_a", "tool:2", ToolCallStatus::Completed, CLIP, ReadingOutcome::Read);
    chat.hear(TimelineEvent::ExecutionIdle);
    assert_eq!(of(&chat, &clip()), Some(FileState::Read));
}

#[test]
fn a_file_is_attached_again_as_it_is_there_now() {
    let address = |path: &str| format!("file:///Users/a/project/{path}");
    let again = |file: &AttachmentPart| file.again(address).map(|file| (file.mime, file.url, file.filename));
    let copied = (String::new(), address(COPY), Some(String::from("合同.pdf")));
    assert_eq!(again(&contract()), Some(copied));
    let pasted = AttachmentPart { url: String::from("data:image/png;base64,AA=="), ..AttachmentPart::default() };
    assert_eq!(again(&pasted).unwrap().1, pasted.url);
    assert_eq!(again(&AttachmentPart::default()), None, "nobody knows where it is");
}

#[test]
fn only_what_a_message_carries_itself_is_there_as_it_was_sent() {
    let at = |url: &str| AttachmentPart { url: url.to_owned(), ..AttachmentPart::default() };
    let carried = at("data:image/png;base64,iVBORw0KGgo=");
    assert_eq!(carried.as_sent(), Some(carried.url.as_str()));
    // Another file may lie at the same path by now, and nobody may have said where it was.
    for elsewhere in [contract(), clip(), at("file:///Users/a/Pictures/a.png"), at("")] {
        assert_eq!(elsewhere.as_sent(), None, "{elsewhere:?}");
    }
}
