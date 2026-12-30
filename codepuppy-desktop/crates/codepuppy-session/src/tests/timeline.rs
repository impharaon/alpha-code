//! Timeline projection: snapshot-first reconnect, ordering and generations, scroll anchors and the
//! inbox (AC-08, AC-06).

use codepuppy_contracts::entities::{EngineGeneration, InboxItemId, MessageId, PartId, TurnId, WindowId};
use codepuppy_contracts::ports::SequentialIdMint;
use codepuppy_contracts::primitives::AmbiguousCause;
use codepuppy_contracts::session::{PromptDelivery, PromptPartSnapshotV1};

use super::{ScriptedEngine, account, ambiguous, dir, here, key, session, signs_in};
use crate::dock::{InboxEvent, QueuedPrompt};
use crate::prompt::PromptOrigin;
use crate::service::{SessionService, SubmitOutcome};
use crate::timeline::{
    AttachmentPart, EventSeq, ExecutionStatus, HistoryExecution, HistoryMessage, HistoryPart, HistorySnapshot,
    LiveEvent, LiveOutcome, MessageFacts, MessageRole, PartContent, PartPayload, ReasoningPart, ResolvedAnchor,
    ScrollAnchor, Span, TextPart, TimelineEvent, ViewportKey,
};
use crate::{AttachmentRef, Command, DomainError, ReconcileOutcome};

const TEXT: &str = "请把附件里的表格整理成周报 📊";

pub(crate) fn mid(value: &str) -> MessageId {
    MessageId::new(value).unwrap()
}

pub(crate) fn pid(value: &str) -> PartId {
    PartId::new(value).unwrap()
}

pub(crate) fn generation(value: u64) -> EngineGeneration {
    EngineGeneration::new(value)
}

pub(crate) fn live(generation_value: u64, seq: u64, event: TimelineEvent) -> LiveEvent {
    LiveEvent { generation: generation(generation_value), seq: EventSeq::new(seq), event }
}

fn text(id: &str, value: &str) -> HistoryPart {
    HistoryPart { id: pid(id), payload: PartPayload::Text(TextPart { text: value.to_owned() }) }
}

pub(crate) fn message(id: &str, role: MessageRole, parts: Vec<HistoryPart>) -> HistoryMessage {
    HistoryMessage { id: mid(id), role, turn_id: None, facts: MessageFacts::default(), parts }
}

pub(crate) fn history(
    generation_value: u64,
    seq: u64,
    messages: Vec<HistoryMessage>,
    execution: HistoryExecution,
) -> HistorySnapshot {
    HistorySnapshot {
        generation: generation(generation_value),
        seq: EventSeq::new(seq),
        messages,
        execution,
        inbox: Vec::new(),
        checkpoint: None,
        last_agent: None,
        last_model: None,
    }
}

fn csv() -> AttachmentRef {
    AttachmentRef {
        mime: String::from("text/csv"),
        url: String::from("file:///Users/a/project/数据.csv"),
        filename: Some(String::from("数据.csv")),
    }
}

fn ids_of(sessions: &SessionService, session_id: &str) -> Vec<String> {
    sessions.snapshot().timeline(&session(session_id)).unwrap().messages().iter().map(|m| m.id.to_string()).collect()
}

fn text_of(sessions: &SessionService, session_id: &str, message_id: &str, part_id: &str) -> String {
    let timeline = sessions.snapshot().timeline(&session(session_id)).unwrap();
    let message = timeline.message(&mid(message_id)).unwrap();
    match &message.parts.iter().find(|part| part.id == pid(part_id)).unwrap().content {
        PartContent::Text(part) => part.text.clone(),
        other => panic!("not text: {other:?}"),
    }
}

/// The initial history of `ses_1`: one exchange, idle.
fn seed(sessions: &mut SessionService) {
    let initial = history(
        1,
        3,
        vec![
            message("msg_u0", MessageRole::User, vec![text("prt_u0", "你好")]),
            message("msg_a0", MessageRole::Assistant, vec![text("prt_a0", "你好，有什么可以帮你？")]),
        ],
        HistoryExecution::Idle,
    );
    sessions.apply(Command::ApplyHistory { session: session("ses_1"), snapshot: initial }).unwrap();
}

/// Sends a draft with an attachment whose outcome stays unknown (transport dropped).
fn send_unconfirmed(sessions: &mut SessionService, engine: &ScriptedEngine) -> MessageId {
    let a = key(1, Some("ses_1"));
    sessions.apply(Command::EditDraft { key: a.clone(), text: TEXT.to_owned() }).unwrap();
    sessions.apply(Command::AttachToDraft { key: a.clone(), attachment: csv(), content: None }).unwrap();
    let outcome =
        sessions.submit_prompt(&a, dir(), PromptOrigin::Composer, engine, &SequentialIdMint::default()).unwrap();
    let SubmitOutcome::Unconfirmed { message_id, .. } = outcome else { panic!("expected unconfirmed: {outcome:?}") };
    message_id
}

fn engine_echo(message_id: &MessageId) -> HistoryMessage {
    HistoryMessage {
        id: message_id.clone(),
        role: MessageRole::User,
        turn_id: None,
        facts: MessageFacts::default(),
        parts: vec![
            text("prt_m_text", TEXT),
            HistoryPart {
                id: pid("prt_m_file"),
                payload: PartPayload::Attachment(AttachmentPart {
                    mime: csv().mime,
                    url: csv().url,
                    filename: csv().filename,
                    ..AttachmentPart::default()
                }),
            },
        ],
    }
}

#[test]
fn ac08_reconnect_snapshot_settles_the_unconfirmed_prompt_once_and_keeps_the_offline_draft() {
    let mut sessions = SessionService::new();
    seed(&mut sessions);
    let engine = ScriptedEngine::new([ambiguous(AmbiguousCause::Transport)], ReconcileOutcome::StillUnknown);
    let sent = send_unconfirmed(&mut sessions, &engine);
    assert_eq!(engine.sent.lock().unwrap()[0].parts.len(), 1, "the attachment went with the prompt");

    // The stream drops; the user keeps typing a new draft while offline.
    sessions.apply(Command::StreamDisconnected).unwrap();
    let timeline = sessions.snapshot().timeline(&session("ses_1")).unwrap();
    assert_eq!(timeline.status(), &ExecutionStatus::Disconnected { pending_reconcile: true });
    let a = key(1, Some("ses_1"));
    sessions.apply(Command::EditDraft { key: a.clone(), text: String::from("follow up") }).unwrap();

    // Reconnect. Live events race the history read and are buffered, not applied.
    sessions.apply(Command::StreamReconnected { generation: generation(1) }).unwrap();
    let echo = TimelineEvent::MessageStarted { message_id: sent.clone(), role: MessageRole::User, turn_id: None };
    assert_eq!(sessions.apply_live_event(session("ses_1"), live(1, 6, echo)), LiveOutcome::Buffered);
    let answer = TimelineEvent::PartUpserted {
        message_id: mid("msg_a1"),
        part_id: pid("prt_a1"),
        part: PartPayload::Text(TextPart { text: String::from("周报已整理好，共三个部分") }),
    };
    assert_eq!(sessions.apply_live_event(session("ses_1"), live(1, 12, answer)), LiveOutcome::Buffered);
    assert!(sessions.snapshot().submissions.contains_key(&sent), "nothing settles before the snapshot");

    // The snapshot (seq 10) holds the admitted prompt and the start of the answer.
    let snapshot = history(
        1,
        10,
        vec![
            message("msg_u0", MessageRole::User, vec![text("prt_u0", "你好")]),
            message("msg_a0", MessageRole::Assistant, vec![text("prt_a0", "你好，有什么可以帮你？")]),
            engine_echo(&sent),
            message("msg_a1", MessageRole::Assistant, vec![text("prt_a1", "周报")]),
        ],
        HistoryExecution::Running { turn_id: Some(TurnId::new("turn_1").unwrap()) },
    );
    let report = sessions.apply_history(session("ses_1"), snapshot).unwrap();
    assert_eq!((report.applied_buffered, report.dropped_buffered), (1, 1), "seq 6 is covered, seq 12 is newer");
    assert!(!report.needs_another_snapshot);

    // The original message appears once; the buffered newer text won over the snapshot's.
    assert_eq!(ids_of(&sessions, "ses_1"), ["msg_u0", "msg_a0", sent.as_str(), "msg_a1"]);
    assert_eq!(text_of(&sessions, "ses_1", "msg_a1", "prt_a1"), "周报已整理好，共三个部分");
    let timeline = sessions.snapshot().timeline(&session("ses_1")).unwrap();
    let echoed = timeline.message(&sent).unwrap();
    assert!(
        echoed.parts.iter().any(|part| matches!(&part.content, PartContent::Attachment(file) if file.url == csv().url))
    );
    assert_eq!(timeline.status(), &ExecutionStatus::Running { turn_id: Some(TurnId::new("turn_1").unwrap()) });

    // The unconfirmed submission settled as admitted; the offline draft is kept, nothing was resent.
    let snapshot = sessions.snapshot();
    assert!(snapshot.submissions.is_empty());
    assert_eq!(snapshot.admitted[&session("ses_1")], vec![sent.clone()]);
    assert_eq!(snapshot.drafts[&a].text, "follow up");
    assert_eq!(engine.sent_ids(), vec![sent.clone()]);

    // A replay of the same user message after the snapshot still shows it once.
    let echo = TimelineEvent::MessageStarted { message_id: sent.clone(), role: MessageRole::User, turn_id: None };
    assert_eq!(sessions.apply_live_event(session("ses_1"), live(1, 13, echo)), LiveOutcome::Applied);
    assert_eq!(ids_of(&sessions, "ses_1").iter().filter(|id| id.as_str() == sent.as_str()).count(), 1);
    assert_eq!(sessions.snapshot().admitted[&session("ses_1")], vec![sent]);
}

#[test]
fn reconnect_snapshot_clears_an_unchanged_draft() {
    let mut sessions = SessionService::new();
    seed(&mut sessions);
    let engine = ScriptedEngine::new([ambiguous(AmbiguousCause::Timeout)], ReconcileOutcome::StillUnknown);
    let sent = send_unconfirmed(&mut sessions, &engine);
    sessions.apply(Command::StreamDisconnected).unwrap();
    sessions.apply(Command::StreamReconnected { generation: generation(1) }).unwrap();
    let snapshot = history(1, 8, vec![engine_echo(&sent)], HistoryExecution::Idle);
    sessions.apply(Command::ApplyHistory { session: session("ses_1"), snapshot }).unwrap();
    assert!(!sessions.snapshot().drafts.contains_key(&key(1, Some("ses_1"))));
    assert!(sessions.snapshot().submissions.is_empty());
}

#[test]
fn a_live_user_echo_settles_the_unconfirmed_prompt() {
    let mut sessions = SessionService::new();
    seed(&mut sessions);
    let engine = ScriptedEngine::new([ambiguous(AmbiguousCause::ServerError)], ReconcileOutcome::StillUnknown);
    let sent = send_unconfirmed(&mut sessions, &engine);
    let echo = TimelineEvent::MessageStarted { message_id: sent.clone(), role: MessageRole::User, turn_id: None };
    assert_eq!(sessions.apply_live_event(session("ses_1"), live(1, 4, echo.clone())), LiveOutcome::Applied);
    assert_eq!(sessions.apply_live_event(session("ses_1"), live(1, 4, echo)), LiveOutcome::Applied);
    assert_eq!(sessions.snapshot().admitted[&session("ses_1")], vec![sent.clone()]);
    assert_eq!(ids_of(&sessions, "ses_1").iter().filter(|id| id.as_str() == sent.as_str()).count(), 1);
    assert_eq!(engine.sent_ids().len(), 1);
}

#[test]
fn stale_generation_and_out_of_order_events_are_dropped() {
    let mut sessions = SessionService::new();
    seed(&mut sessions);
    let s = || session("ses_1");
    let delta = |seq, value: &str| {
        live(
            1,
            seq,
            TimelineEvent::TextDelta { message_id: mid("msg_a0"), part_id: pid("prt_a0"), delta: value.to_owned() },
        )
    };
    // Covered by the snapshot (seq 3): dropped.
    assert_eq!(sessions.apply_live_event(s(), delta(2, "旧")), LiveOutcome::DroppedOutOfOrder);
    assert_eq!(sessions.apply_live_event(s(), delta(5, "！")), LiveOutcome::Applied);
    // An older delta arriving after a newer one is dropped, not appended out of order.
    assert_eq!(sessions.apply_live_event(s(), delta(4, "?")), LiveOutcome::DroppedOutOfOrder);
    assert_eq!(text_of(&sessions, "ses_1", "msg_a0", "prt_a0"), "你好，有什么可以帮你？！");

    // A newer generation without notice: the engine restarted, wait for its snapshot.
    let started = TimelineEvent::ExecutionStarted { turn_id: None };
    assert_eq!(sessions.apply_live_event(s(), live(2, 1, started)), LiveOutcome::Buffered);
    assert_eq!(
        sessions.snapshot().timeline(&s()).unwrap().status(),
        &ExecutionStatus::Disconnected { pending_reconcile: true }
    );
    // Events of the old generation are stale now, and so is its snapshot.
    assert_eq!(sessions.apply_live_event(s(), delta(9, "x")), LiveOutcome::DroppedStale);
    let old = history(1, 20, Vec::new(), HistoryExecution::Idle);
    assert_eq!(sessions.apply(Command::ApplyHistory { session: s(), snapshot: old }), Err(DomainError::StaleSnapshot));

    // The new generation's snapshot replaces the old timeline; its buffered event applies on top.
    let fresh =
        history(2, 0, vec![message("msg_u0", MessageRole::User, vec![text("prt_u0", "你好")])], HistoryExecution::Idle);
    let report = sessions.apply_history(s(), fresh).unwrap();
    assert_eq!(report.applied_buffered, 1);
    let timeline = sessions.snapshot().timeline(&s()).unwrap();
    assert_eq!(ids_of(&sessions, "ses_1"), ["msg_u0"]);
    assert_eq!(timeline.status(), &ExecutionStatus::Running { turn_id: None });
    assert_eq!(timeline.generation(), Some(generation(2)));
}

/// The engine stores a text once it is whole, so another one has nothing of what was written as the first one ended.
#[test]
fn what_was_written_of_an_answer_stays_when_its_engine_is_gone() {
    let mut sessions = SessionService::new();
    seed(&mut sessions);
    let s = || session("ses_1");
    let (thought, answer) = ("msg_a1:reasoning:0", "msg_a1:text:0");
    let reasoning =
        |summary: &str| PartPayload::Reasoning(ReasoningPart { summary: summary.to_owned(), time: Span::default() });
    let delta = |part: &str, delta: &str| TimelineEvent::TextDelta {
        message_id: mid("msg_a1"),
        part_id: pid(part),
        delta: delta.to_owned(),
    };
    let events = [
        TimelineEvent::ExecutionStarted { turn_id: None },
        TimelineEvent::MessageStarted { message_id: mid("msg_a1"), role: MessageRole::Assistant, turn_id: None },
        TimelineEvent::PartUpserted { message_id: mid("msg_a1"), part_id: pid(thought), part: reasoning("") },
        delta(thought, "先看表格"),
        delta(answer, "周报共"),
    ];
    for (seq, event) in (4..).zip(events) {
        assert_eq!(sessions.apply_live_event(s(), live(1, seq, event)), LiveOutcome::Applied);
    }
    let shown = |sessions: &SessionService| {
        let timeline = sessions.snapshot().timeline(&s()).unwrap();
        let parts = timeline.message(&mid("msg_a1")).unwrap().parts.iter();
        let texts = parts.map(|part| match &part.content {
            PartContent::Text(part) => part.text.clone(),
            PartContent::Reasoning(part) => part.summary.clone(),
            other => panic!("{other:?}"),
        });
        (texts.collect::<Vec<_>>(), timeline.status().clone())
    };

    sessions.apply(Command::StreamDisconnected).unwrap();
    sessions.apply(Command::StreamReconnected { generation: generation(2) }).unwrap();
    // The places are there and empty at first. As the next turn begins the engine leaves them out.
    let places = vec![HistoryPart { id: pid(thought), payload: reasoning("") }, text(answer, "")];
    for (seq, parts) in [(0, places), (7, Vec::new())] {
        let messages = vec![message("msg_u0", MessageRole::User, vec![text("prt_u0", "你好")])];
        let cut = message("msg_a1", MessageRole::Assistant, parts);
        let snapshot = history(2, seq, [messages, vec![cut]].concat(), HistoryExecution::CutOff);
        sessions.apply_history(s(), snapshot).unwrap();
        let kept = [String::from("先看表格"), String::from("周报共")];
        assert_eq!(shown(&sessions), (kept.to_vec(), ExecutionStatus::CutOff));
    }

    // What the engine did store counts, and the next turn is another one.
    let whole = message("msg_a1", MessageRole::Assistant, vec![text(answer, "周报共三个部分")]);
    sessions.apply_history(s(), history(2, 9, vec![whole], HistoryExecution::CutOff)).unwrap();
    assert_eq!(text_of(&sessions, "ses_1", "msg_a1", answer), "周报共三个部分");
    let started = TimelineEvent::ExecutionStarted { turn_id: None };
    assert_eq!(sessions.apply_live_event(s(), live(2, 10, started)), LiveOutcome::Applied);
    assert_eq!(shown(&sessions).1, ExecutionStatus::Running { turn_id: None });
}

/// A history that cannot say how the last turn stands says nothing of it, so what was heard last counts on and another
/// look is taken at once. Whichever can say it tells what became of the turn.
#[test]
fn a_history_that_cannot_say_how_the_turn_stands_is_followed_by_one_more() {
    use HistoryExecution::{CutOff, Idle, Unread};
    let s = || session("ses_1");
    for (is_stopped, is_news) in [(false, true), (true, false)] {
        let mut sessions = SessionService::new();
        sessions.apply_history(s(), history(1, 0, Vec::new(), Idle)).unwrap();
        sessions.apply_live_event(s(), live(1, 1, TimelineEvent::ExecutionStarted { turn_id: None }));
        if is_stopped {
            sessions.apply(Command::RequestStop { session: s() }).unwrap();
        }
        sessions.apply(Command::StreamDisconnected).unwrap();
        let mut reads = |execution| {
            let report = sessions.apply_history(s(), history(2, 0, Vec::new(), execution)).unwrap();
            let status = sessions.snapshot().timeline(&s()).unwrap().status().clone();
            (report.needs_another_snapshot, report.has_ended, status)
        };
        let waits = ExecutionStatus::Disconnected { pending_reconcile: true };
        assert_eq!(reads(Unread), (true, false, waits.clone()));
        assert_eq!(reads(Unread), (false, false, waits), "the next one is read when something is heard of the chat");
        assert_eq!(reads(CutOff), (false, is_news, ExecutionStatus::CutOff));
    }
}

/// What a chat was at is over once, whichever way that was heard of: here nobody was listening.
#[test]
fn what_ended_while_nobody_listened_is_news_once_unless_the_user_stopped_it() {
    use HistoryExecution::{CutOff, Idle, Running};
    let runs = || TimelineEvent::ExecutionStarted { turn_id: None };
    let cases = [
        ("a turn ended", vec![runs()], false, Idle, true),
        ("a turn was cut off", vec![runs()], false, CutOff, true),
        ("a turn goes on", vec![runs()], false, Running { turn_id: None }, false),
        ("nothing ran", vec![], false, Idle, false),
        ("what it waited for was cut off", vec![runs(), TimelineEvent::ExecutionIdle], false, CutOff, true),
        ("the user stopped it", vec![runs()], true, Idle, false),
        ("the user had stopped it as it was cut off", vec![runs()], true, CutOff, false),
    ];
    for (what, events, is_stopped, found, is_news) in cases {
        let mut sessions = SessionService::new();
        let s = || session("ses_1");
        let is_over = !matches!(found, Running { .. });
        let hears = |sessions: &mut SessionService, engine: u64| {
            sessions.apply(Command::StreamDisconnected).unwrap();
            // The stream may break again before anything is read.
            sessions.apply(Command::StreamDisconnected).unwrap();
            sessions.apply_history(s(), history(engine, 0, Vec::new(), found.clone())).unwrap().has_ended
        };
        assert!(!hears(&mut sessions, 1), "{what}: nobody had heard of the chat");
        sessions.apply_history(s(), history(2, 0, Vec::new(), Idle)).unwrap();
        for (seq, event) in (1..).zip(events) {
            assert_eq!(sessions.apply_live_event(s(), live(2, seq, event)), LiveOutcome::Applied);
        }
        if is_stopped {
            sessions.apply(Command::RequestStop { session: s() }).unwrap();
        }
        assert_eq!(hears(&mut sessions, 3), is_news, "{what}");
        assert!(!hears(&mut sessions, 4) || !is_over, "{what}: again");
    }
}

#[test]
fn removed_messages_are_not_resurrected_by_late_parts() {
    let mut sessions = SessionService::new();
    seed(&mut sessions);
    let s = || session("ses_1");
    let removed = TimelineEvent::MessageRemoved { message_id: mid("msg_a0") };
    assert_eq!(sessions.apply_live_event(s(), live(1, 7, removed)), LiveOutcome::Applied);
    let late = TimelineEvent::PartUpserted {
        message_id: mid("msg_a0"),
        part_id: pid("prt_a0"),
        part: PartPayload::Text(TextPart { text: String::from("late") }),
    };
    assert_eq!(sessions.apply_live_event(s(), live(1, 6, late)), LiveOutcome::DroppedOutOfOrder);
    assert_eq!(ids_of(&sessions, "ses_1"), ["msg_u0"]);
}

#[test]
fn ac06_scroll_anchors_are_kept_per_window_and_session_across_switches() {
    let mut sessions = SessionService::new();
    seed(&mut sessions);
    let one = ViewportKey { window: WindowId::new(1), session: session("ses_1") };
    let two = ViewportKey { window: WindowId::new(2), session: session("ses_1") };
    let pinned = ScrollAnchor::PinnedMessage { message_id: mid("msg_u0"), offset_px: -24 };
    sessions.apply(Command::SetScrollAnchor { viewport: one.clone(), anchor: pinned.clone() }).unwrap();
    assert_eq!(sessions.snapshot().scroll_anchor(&two), ScrollAnchor::FollowTail, "other windows follow the tail");

    // Switching surfaces, editing drafts and reconnecting leave the anchor where the user left it.
    sessions.apply(Command::EditDraft { key: key(1, Some("ses_1")), text: String::from("x") }).unwrap();
    sessions.apply(Command::WindowClosed { window: WindowId::new(1) }).unwrap();
    sessions.apply(Command::StreamDisconnected).unwrap();
    sessions.apply(Command::StreamReconnected { generation: generation(1) }).unwrap();
    let again = history(
        1,
        9,
        vec![
            message("msg_u0", MessageRole::User, vec![text("prt_u0", "你好")]),
            message("msg_a0", MessageRole::Assistant, vec![text("prt_a0", "你好")]),
        ],
        HistoryExecution::Idle,
    );
    sessions.apply(Command::ApplyHistory { session: session("ses_1"), snapshot: again }).unwrap();
    assert_eq!(sessions.snapshot().scroll_anchor(&one), pinned);
    let timeline = sessions.snapshot().timeline(&session("ses_1")).unwrap();
    assert_eq!(timeline.resolve_anchor(&pinned), ResolvedAnchor::Message { index: 0, offset_px: -24 });

    // A pinned message that left the timeline falls back to the tail.
    let gone = ScrollAnchor::PinnedMessage { message_id: mid("msg_gone"), offset_px: 0 };
    assert_eq!(timeline.resolve_anchor(&gone), ResolvedAnchor::Tail);
}

fn queued(id: &str, value: &str) -> QueuedPrompt {
    QueuedPrompt {
        id: InboxItemId::new(id).unwrap(),
        text: value.to_owned(),
        files: Vec::new(),
        delivery: PromptDelivery::Queue,
    }
}

#[test]
fn a_queued_input_stays_out_of_the_timeline_until_delivered_then_shows_once() {
    let mut sessions = SessionService::new();
    seed(&mut sessions);
    let s = || session("ses_1");
    let inbox = |seq, event| live(1, seq, TimelineEvent::Inbox(event));
    sessions.apply_live_event(s(), inbox(4, InboxEvent::Enqueued { item: queued("msg_z", "稍后") }));
    let timeline = sessions.snapshot().timeline(&s()).unwrap();
    assert_eq!(timeline.dock().queue().len(), 1);
    assert!(timeline.message(&mid("msg_z")).is_none());

    sessions.apply_live_event(s(), inbox(5, InboxEvent::Delivered { id: InboxItemId::new("msg_z").unwrap() }));
    let started = TimelineEvent::MessageStarted { message_id: mid("msg_z"), role: MessageRole::User, turn_id: None };
    sessions.apply_live_event(s(), live(1, 6, started.clone()));
    sessions.apply_live_event(s(), live(1, 7, started));
    let timeline = sessions.snapshot().timeline(&s()).unwrap();
    assert!(timeline.dock().queue().is_empty());
    assert_eq!(ids_of(&sessions, "ses_1").iter().filter(|id| id.as_str() == "msg_z").count(), 1);

    // A late enqueue of the delivered item is dropped; a cancel then a newer re-queue is kept.
    assert_eq!(
        sessions.apply_live_event(s(), inbox(3, InboxEvent::Enqueued { item: queued("msg_z", "稍后") })),
        LiveOutcome::DroppedOutOfOrder
    );
    sessions.apply_live_event(s(), inbox(8, InboxEvent::Enqueued { item: queued("msg_y", "第二条") }));
    sessions.apply_live_event(s(), inbox(9, InboxEvent::Cancelled { id: InboxItemId::new("msg_y").unwrap() }));
    sessions.apply_live_event(s(), inbox(10, InboxEvent::Enqueued { item: queued("msg_y", "第二条，改过") }));
    let queue = sessions.snapshot().timeline(&s()).unwrap().dock().queue().to_vec();
    assert_eq!(queue, [queued("msg_y", "第二条，改过")]);
}

#[test]
fn file_parts_reach_the_engine_in_draft_order() {
    // The timeline is a projection: the composer's attachment parts are exactly what was sent.
    let mut sessions = SessionService::new();
    let engine = ScriptedEngine::new([ambiguous(AmbiguousCause::Transport)], ReconcileOutcome::StillUnknown);
    send_unconfirmed(&mut sessions, &engine);
    assert_eq!(
        engine.sent.lock().unwrap()[0].parts,
        [PromptPartSnapshotV1::File { mime: csv().mime, url: csv().url, filename: csv().filename }]
    );
}

#[test]
fn ac08_a_late_snapshot_of_the_same_generation_never_rolls_the_timeline_back() {
    let mut sessions = SessionService::new();
    seed(&mut sessions);
    let s = || session("ses_1");
    let inbox = |seq, event| live(1, seq, TimelineEvent::Inbox(event));
    let turn = || Some(TurnId::new("turn_1").unwrap());
    for event in [
        inbox(4, InboxEvent::Enqueued { item: queued("in_1", "先这样") }),
        inbox(5, InboxEvent::Enqueued { item: queued("in_2", "再那样") }),
        live(1, 6, TimelineEvent::ExecutionStarted { turn_id: turn() }),
        live(
            1,
            7,
            TimelineEvent::PartUpserted {
                message_id: mid("msg_a1"),
                part_id: pid("prt_a1"),
                part: PartPayload::Text(TextPart { text: String::from("第一段") }),
            },
        ),
        live(
            1,
            8,
            TimelineEvent::TextDelta {
                message_id: mid("msg_a1"),
                part_id: pid("prt_a1"),
                delta: String::from("，第二段"),
            },
        ),
        // Newer than the snapshot that is about to arrive late (seq 10).
        live(1, 11, TimelineEvent::MessageRemoved { message_id: mid("msg_a0") }),
        inbox(12, InboxEvent::Delivered { id: InboxItemId::new("in_1").unwrap() }),
        live(1, 13, TimelineEvent::ExecutionIdle),
        inbox(14, InboxEvent::Enqueued { item: queued("in_3", "第三条") }),
        live(
            1,
            15,
            TimelineEvent::TextDelta {
                message_id: mid("msg_a1"),
                part_id: pid("prt_a1"),
                delta: String::from("，第三段"),
            },
        ),
    ] {
        assert_eq!(sessions.apply_live_event(s(), event), LiveOutcome::Applied);
    }
    let timeline = sessions.snapshot().timeline(&s()).unwrap();
    assert_eq!(timeline.last_seq(), Some(EventSeq::new(15)));

    // The engine's history as of seq 10, read before seq 11 and delivered after seq 15. It holds
    // the user message the live stream never carried.
    let mut late = history(
        1,
        10,
        vec![
            message("msg_u0", MessageRole::User, vec![text("prt_u0", "你好")]),
            message("msg_a0", MessageRole::Assistant, vec![text("prt_a0", "你好，有什么可以帮你？")]),
            message("msg_u1", MessageRole::User, vec![text("prt_u1", "帮我写周报")]),
            message("msg_a1", MessageRole::Assistant, vec![text("prt_a1", "第一段，第二段")]),
        ],
        HistoryExecution::Running { turn_id: turn() },
    );
    late.inbox = vec![queued("in_1", "先这样"), queued("in_2", "再那样")];
    sessions.apply_history(s(), late).unwrap();

    let timeline = sessions.snapshot().timeline(&s()).unwrap();
    assert_eq!(ids_of(&sessions, "ses_1"), ["msg_u0", "msg_u1", "msg_a1"], "the missing history is merged in");
    assert!(timeline.message(&mid("msg_a0")).is_none(), "a message removed at seq 11 stays removed");
    assert_eq!(text_of(&sessions, "ses_1", "msg_a1", "prt_a1"), "第一段，第二段，第三段");
    assert_eq!(timeline.status(), &ExecutionStatus::Idle, "the turn ended at seq 13");
    assert_eq!(
        timeline.dock().queue(),
        [queued("in_2", "再那样"), queued("in_3", "第三条")],
        "in_1 was delivered at seq 12; in_3 was queued at seq 14"
    );
    assert_eq!(timeline.last_seq(), Some(EventSeq::new(15)), "the sequence does not move back");

    // The stream goes on from where it was: an event the snapshot covers is dropped, and so is a
    // replay of an event already applied; the next one applies.
    let started_again = TimelineEvent::ExecutionStarted { turn_id: turn() };
    assert_eq!(sessions.apply_live_event(s(), live(1, 9, started_again)), LiveOutcome::DroppedOutOfOrder);
    let delivered_again = InboxEvent::Enqueued { item: queued("in_1", "先这样") };
    assert_eq!(sessions.apply_live_event(s(), inbox(12, delivered_again)), LiveOutcome::DroppedOutOfOrder);
    assert_eq!(timeline_status(&sessions), ExecutionStatus::Idle);
    let next = TimelineEvent::ExecutionStarted { turn_id: Some(TurnId::new("turn_2").unwrap()) };
    assert_eq!(sessions.apply_live_event(s(), live(1, 16, next)), LiveOutcome::Applied);
    assert_eq!(sessions.snapshot().timeline(&s()).unwrap().last_seq(), Some(EventSeq::new(16)));
}

#[test]
fn ac08_a_late_snapshot_after_a_reconnect_shows_what_the_engine_reported_last() {
    let mut sessions = SessionService::new();
    seed(&mut sessions);
    let s = || session("ses_1");
    sessions.apply_live_event(s(), live(1, 4, TimelineEvent::ExecutionStarted { turn_id: None }));
    sessions.apply_live_event(s(), live(1, 6, TimelineEvent::ExecutionIdle));
    sessions.apply(Command::StreamDisconnected).unwrap();
    sessions.apply(Command::StreamReconnected { generation: generation(1) }).unwrap();
    let queued_later = TimelineEvent::Inbox(InboxEvent::Enqueued { item: queued("in_9", "补充") });
    assert_eq!(sessions.apply_live_event(s(), live(1, 7, queued_later)), LiveOutcome::Buffered);

    // A snapshot read at seq 5, while the turn still ran.
    let late = history(
        1,
        5,
        vec![message("msg_u0", MessageRole::User, vec![text("prt_u0", "你好")])],
        HistoryExecution::Running { turn_id: None },
    );
    let report = sessions.apply_history(s(), late).unwrap();
    assert_eq!(report.applied_buffered, 1);
    let timeline = sessions.snapshot().timeline(&s()).unwrap();
    assert_eq!(timeline.status(), &ExecutionStatus::Idle, "the idle report of seq 6 is not rolled back");
    assert!(!timeline.awaiting_snapshot());
    assert_eq!(timeline.dock().queue(), [queued("in_9", "补充")]);
    assert_eq!(timeline.last_seq(), Some(EventSeq::new(7)));

    // A newer snapshot of the same generation still decides the status.
    let newer = history(1, 20, Vec::new(), HistoryExecution::Running { turn_id: None });
    sessions.apply_history(s(), newer).unwrap();
    let timeline = sessions.snapshot().timeline(&s()).unwrap();
    assert_eq!(timeline.status(), &ExecutionStatus::Running { turn_id: None });
    assert!(timeline.dock().queue().is_empty(), "the newer snapshot no longer holds in_9");
    assert_eq!(timeline.last_seq(), Some(EventSeq::new(20)));
}

fn timeline_status(sessions: &SessionService) -> ExecutionStatus {
    sessions.snapshot().timeline(&session("ses_1")).unwrap().status().clone()
}

#[test]
fn ac08_snapshots_arriving_out_of_order_keep_the_newer_coverage() {
    let mut sessions = SessionService::new();
    seed(&mut sessions);
    let s = || session("ses_1");
    let both = || {
        vec![
            message("msg_u0", MessageRole::User, vec![text("prt_u0", "你好")]),
            message("msg_a0", MessageRole::Assistant, vec![text("prt_a0", "你好，有什么可以帮你？")]),
        ]
    };
    sessions.apply_history(s(), history(1, 20, both(), HistoryExecution::Idle)).unwrap();
    sessions.apply_history(s(), history(1, 10, both(), HistoryExecution::Idle)).unwrap();
    // A replay of an event the seq-20 snapshot already covers is not applied again.
    let replayed = TimelineEvent::MessageRemoved { message_id: mid("msg_a0") };
    assert_eq!(sessions.apply_live_event(s(), live(1, 15, replayed)), LiveOutcome::DroppedOutOfOrder);
    assert_eq!(ids_of(&sessions, "ses_1"), ["msg_u0", "msg_a0"]);
    assert_eq!(sessions.snapshot().timeline(&s()).unwrap().last_seq(), Some(EventSeq::new(20)));
}

/// A chat that went on by itself before anybody opened it is here from the middle on, until its history was read. One that
/// began with what was sent from here is all here, until another account was signed in meanwhile.
#[test]
fn what_was_heard_of_a_chat_nobody_opened_is_not_all_of_it() {
    let started = |id: &MessageId, role| TimelineEvent::MessageStarted { message_id: id.clone(), role, turn_id: None };
    let mut sessions = SessionService::new();
    let s = || session("ses_1");
    assert!(!sessions.snapshot().has_all_of(&s()));
    let answer = started(&mid("msg_a1"), MessageRole::Assistant);
    assert_eq!(sessions.apply_live_event(s(), live(1, 4, answer)), LiveOutcome::Applied);
    assert!(!sessions.snapshot().has_all_of(&s()));
    seed(&mut sessions);
    assert_eq!(ids_of(&sessions, "ses_1"), ["msg_u0", "msg_a0", "msg_a1"]);
    assert!(sessions.snapshot().has_all_of(&s()));
    sessions.apply(Command::StreamDisconnected).unwrap();
    assert!(!sessions.snapshot().has_all_of(&s()), "more may have been said since");

    let (new, ids) = (key(1, None), SequentialIdMint::default());
    let engine = ScriptedEngine::new([], ReconcileOutcome::Absent);
    sessions.apply(Command::EditDraft { key: new.clone(), text: String::from("first") }).unwrap();
    let sent = sessions.submit_prompt(&new, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
    let SubmitOutcome::Admitted { session_id: Some(chat), message_id, .. } = sent else { panic!("{sent:?}") };
    sessions.apply_live_event(chat.clone(), live(1, 5, started(&message_id, MessageRole::User)));
    assert!(sessions.snapshot().has_all_of(&chat));
    sessions.apply(Command::AccountIs(here(1, account("acct_a")))).unwrap();
    signs_in(&mut sessions, account("acct_b"));
    signs_in(&mut sessions, account("acct_a"));
    sessions.apply_live_event(chat.clone(), live(1, 6, started(&mid("msg_a2"), MessageRole::Assistant)));
    assert!(!sessions.snapshot().has_all_of(&chat), "what was said first is not here any more");
}

#[test]
fn written_in_strips_attached_review_comments_block() {
    let mut sessions = SessionService::new();
    let s = || session("ses_1");
    let commented =
        "看下这两处\n<review-comments>\n- src/main.rs:2 (new, add)\n  > zwei\n  note: 改回 two\n</review-comments>";
    let only_comments = "<review-comments>\n- src/main.rs:2 (new, add)\n  > zwei\n  note: 改回 two\n</review-comments>";
    let messages = vec![
        message("msg_u0", MessageRole::User, vec![text("prt_u0", commented)]),
        message("msg_u1", MessageRole::User, vec![text("prt_u1", only_comments)]),
    ];
    sessions.apply_history(s(), history(1, 1, messages, HistoryExecution::Idle)).unwrap();
    let timeline = sessions.snapshot().timeline(&s()).unwrap();
    assert_eq!(timeline.written_in(&mid("msg_u0")).as_deref(), Some("看下这两处"));
    assert_eq!(timeline.written_in(&mid("msg_u1")).as_deref(), Some(""));
}

/// A refused submission never changes the tier the chat's queued messages will run in.
#[test]
fn submitted_tier_ignores_a_refused_submission() {
    use codepuppy_contracts::permissions::PermissionTier;
    use codepuppy_contracts::ports::SequentialIdMint;
    use codepuppy_contracts::session::{DefiniteSendError, PromptAdmission};

    use super::{ScriptedEngine, definite, dir, key};
    use crate::prompt::PromptOrigin;
    use crate::{Command, DraftKey, ReconcileOutcome};

    let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
    let engine = ScriptedEngine::new(
        [PromptAdmission::Admitted, definite(DefiniteSendError::Conflict)],
        ReconcileOutcome::Absent,
    );
    let new = key(1, None);
    sessions.apply(Command::EditDraft { key: new.clone(), text: String::from("first") }).unwrap();
    let admitted = sessions.submit_prompt(&new, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
    let crate::SubmitOutcome::Admitted { session_id: Some(started), .. } = admitted else { panic!("{admitted:?}") };
    let chat = DraftKey { session: Some(started), ..new };
    assert_eq!(sessions.snapshot().submitted_tier(&chat), Some(PermissionTier::Auto));

    // User switches the chat to Ask, sends a message that the engine refuses: submitted_tier stays Auto.
    sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::Ask }).unwrap();
    sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("refused") }).unwrap();
    let outcome = sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
    assert!(matches!(outcome, crate::SubmitOutcome::Rejected { .. }), "{outcome:?}");
    assert_eq!(sessions.snapshot().tier(&chat), Some(PermissionTier::Ask));
    assert_eq!(
        sessions.snapshot().submitted_tier(&chat),
        Some(PermissionTier::Auto),
        "a refused submission must not count as the chat's submitted tier"
    );
}
