//! A chat that goes back to one of its messages, to say it again, and forward to its end again.

use std::collections::BTreeSet;

use super::timeline::{generation, live, mid, pid};
use super::{key, session};
use crate::service::SessionService;
use crate::timeline::{
    EventSeq, HistoryExecution, HistoryMessage, HistoryPart, HistorySnapshot, LiveOutcome, MessageRole, PartPayload,
    TextPart, TimelineEvent,
};
use crate::{AttachmentRef, Command, ControlFailure, DraftKey, EngineControl, SessionTimeline};

/// Two questions with their answers, as of event 10, with the chat taken back to `checkpoint`.
fn history(checkpoint: Option<&str>) -> HistorySnapshot {
    let said = |id: &str, role, text: &str| HistoryMessage {
        id: mid(id),
        role,
        turn_id: None,
        parts: vec![HistoryPart {
            id: pid(&format!("{id}:text")),
            payload: PartPayload::Text(TextPart { text: text.to_owned() }),
        }],
    };
    HistorySnapshot {
        generation: generation(1),
        seq: EventSeq::new(10),
        messages: vec![
            said("msg_1", MessageRole::User, "第一个问题"),
            said("msg_2", MessageRole::Assistant, "第一个回答"),
            said("msg_3", MessageRole::User, "第二个问题"),
            said("msg_4", MessageRole::Assistant, "第二个回答"),
        ],
        execution: HistoryExecution::Idle,
        inbox: Vec::new(),
        checkpoint: checkpoint.map(mid),
        last_agent: None,
        last_model: None,
    }
}

fn read(sessions: &mut SessionService, history: HistorySnapshot) {
    sessions.apply(Command::ApplyHistory { session: session("ses_1"), snapshot: history }).unwrap();
}

fn begin(checkpoint: Option<&str>) -> SessionService {
    let mut sessions = SessionService::new();
    read(&mut sessions, history(checkpoint));
    sessions
}

fn event(sessions: &mut SessionService, seq: u64, event: TimelineEvent) -> LiveOutcome {
    sessions.apply_live_event(session("ses_1"), live(1, seq, event))
}

fn moved(to: Option<&str>) -> TimelineEvent {
    TimelineEvent::CheckpointMoved { message_id: to.map(mid) }
}

fn chat(sessions: &SessionService) -> &SessionTimeline {
    sessions.snapshot().timeline(&session("ses_1")).unwrap()
}

fn ids(sessions: &SessionService) -> Vec<String> {
    chat(sessions).messages().iter().map(|message| message.id.to_string()).collect()
}

fn draft(sessions: &SessionService, key: &DraftKey) -> (String, usize) {
    let draft = sessions.snapshot().drafts.get(key).cloned().unwrap_or_default();
    (draft.text, draft.attachments.len())
}

/// What was typed and attached in the chat of `key`.
fn compose(sessions: &mut SessionService, key: &DraftKey) {
    let file = AttachmentRef { mime: String::new(), url: String::from("file:///a.md"), filename: None };
    sessions.apply(Command::EditDraft { key: key.clone(), text: String::from("half a thought") }).unwrap();
    sessions.apply(Command::AttachToDraft { key: key.clone(), attachment: file, content: None }).unwrap();
}

#[test]
fn the_text_of_an_edited_message_is_in_the_composer_once_the_engine_took_the_chat_back() {
    let mut sessions = begin(None);
    let (first, second) = (key(1, Some("ses_1")), key(2, Some("ses_1")));
    compose(&mut sessions, &first);
    compose(&mut sessions, &second);

    let asked = sessions.edit_message(&first, &mid("msg_3"));
    let revert = EngineControl::Revert { session: session("ses_1"), message: mid("msg_3") };
    assert_eq!(asked, Some(revert.clone()));
    assert_eq!(draft(&sessions, &first), (String::from("half a thought"), 1), "nothing is given up before that");
    assert_eq!(sessions.edit_message(&second, &mid("msg_1")), None, "one at a time");

    sessions.apply(Command::CheckpointAnswered { session: session("ses_1"), result: Ok(()) }).unwrap();
    assert_eq!(draft(&sessions, &first), (String::from("第二个问题"), 0));
    assert_eq!(draft(&sessions, &second), (String::from("half a thought"), 1), "another window has its own");
    // Hearing it twice says nothing new.
    compose(&mut sessions, &first);
    sessions.apply(Command::CheckpointAnswered { session: session("ses_1"), result: Ok(()) }).unwrap();
    assert_eq!(draft(&sessions, &first).0, "half a thought");
    assert_eq!(sessions.edit_message(&first, &mid("msg_3")), Some(revert));
}

fn answered(sessions: &mut SessionService, result: Result<(), ControlFailure>) {
    sessions.apply(Command::CheckpointAnswered { session: session("ses_1"), result }).unwrap();
}

/// The composer of `key` holds the text of the message `edited`, as the engine took the chat back to it.
fn edits(sessions: &mut SessionService, key: &DraftKey, seq: u64, edited: &str) {
    assert!(sessions.edit_message(key, &mid(edited)).is_some());
    answered(sessions, Ok(()));
    event(sessions, seq, moved(Some(edited)));
}

fn types(sessions: &mut SessionService, key: &DraftKey, text: &str) {
    sessions.apply(Command::EditDraft { key: key.clone(), text: text.to_owned() }).unwrap();
}

/// What was in the composer waits while an old message is edited in its place.
#[test]
fn an_edit_that_is_taken_back_leaves_the_composer_as_it_was() {
    let (first, second) = (key(1, Some("ses_1")), key(2, Some("ses_1")));
    let had = (String::from("half a thought"), 1);
    // Nothing was made of the text of the message, also when another one was edited in between.
    for path in [&["msg_3"][..], &["msg_3", "msg_1"][..]] {
        let mut sessions = begin(None);
        compose(&mut sessions, &first);
        for (seq, message) in (11..).zip(path) {
            edits(&mut sessions, &first, seq, message);
        }
        assert_eq!(draft(&sessions, &first).1, 0);
        // The way back is there in every window of the chat.
        assert!(sessions.undo_edit(&second).is_some());
        answered(&mut sessions, Ok(()));
        assert_eq!((draft(&sessions, &first), draft(&sessions, &second)), (had.clone(), (String::new(), 0)));
        event(&mut sessions, 20, moved(None));
        assert_eq!(draft(&sessions, &first), had, "once");
    }

    // An empty composer is empty again, and what was written meanwhile is behind what was there.
    let mut sessions = begin(None);
    edits(&mut sessions, &first, 11, "msg_3");
    sessions.undo_edit(&first);
    answered(&mut sessions, Ok(()));
    assert_eq!(draft(&sessions, &first), (String::new(), 0));
    compose(&mut sessions, &first);
    edits(&mut sessions, &first, 12, "msg_3");
    types(&mut sessions, &first, "第二个问题, better");
    sessions.undo_edit(&first);
    answered(&mut sessions, Ok(()));
    assert_eq!(draft(&sessions, &first), (String::from("half a thought\n\n第二个问题, better"), 1));
}

/// Nobody heard what became of taking it back: the chat says it. One the engine refused is still edited.
#[test]
fn an_edit_is_over_once_the_chat_is_at_its_end_again() {
    let key = key(1, Some("ses_1"));
    let mut sessions = begin(None);
    compose(&mut sessions, &key);
    edits(&mut sessions, &key, 11, "msg_3");
    let edited = (String::from("第二个问题"), 0);
    for (failure, seq) in [(ControlFailure::Refused, 12), (ControlFailure::EngineOffline, 13)] {
        assert!(sessions.undo_edit(&key).is_some());
        answered(&mut sessions, Err(failure));
        event(&mut sessions, seq, moved(Some("msg_3")));
        assert_eq!(draft(&sessions, &key), edited, "{failure}");
    }
    assert!(sessions.undo_edit(&key).is_some());
    answered(&mut sessions, Err(ControlFailure::Unconfirmed));
    assert_eq!(draft(&sessions, &key), edited);
    event(&mut sessions, 14, moved(None));
    assert_eq!(draft(&sessions, &key), (String::from("half a thought"), 1));
}

/// The answer to an edit counts for the composer as it was when the edit was asked for. What was typed or
/// attached since stays, and the old message can be asked for again.
#[test]
fn an_answer_that_comes_late_takes_nothing_that_was_written_since() {
    type Write = fn(&mut SessionService, &DraftKey);
    let since: [(&str, Write); 3] = [
        ("half a thought and more", |sessions, key| {
            let text = String::from("half a thought and more");
            sessions.apply(Command::EditDraft { key: key.clone(), text }).unwrap();
        }),
        ("half a thought", |sessions, key| {
            let file = AttachmentRef { mime: String::new(), url: String::from("file:///b.md"), filename: None };
            sessions.apply(Command::AttachToDraft { key: key.clone(), attachment: file, content: None }).unwrap();
        }),
        ("", |sessions, key| {
            sessions.apply(Command::EditDraft { key: key.clone(), text: String::new() }).unwrap();
        }),
    ];
    for (text, write) in since {
        let mut sessions = begin(None);
        let key = key(1, Some("ses_1"));
        compose(&mut sessions, &key);
        let asked = sessions.edit_message(&key, &mid("msg_3"));
        write(&mut sessions, &key);
        let written = draft(&sessions, &key);
        assert_eq!(written.0, text);
        sessions.apply(Command::CheckpointAnswered { session: session("ses_1"), result: Ok(()) }).unwrap();
        assert_eq!(draft(&sessions, &key), written);

        // The chat is at the old message now. Asked for again, it is what the user wants in the composer.
        event(&mut sessions, 11, moved(Some("msg_3")));
        assert_eq!(sessions.edit_message(&key, &mid("msg_3")), asked);
        sessions.apply(Command::CheckpointAnswered { session: session("ses_1"), result: Ok(()) }).unwrap();
        assert_eq!(draft(&sessions, &key), (String::from("第二个问题"), 0));
    }
}

#[test]
fn an_edit_the_engine_did_not_do_leaves_the_composer_as_it_is() {
    for failure in [ControlFailure::Refused, ControlFailure::Unconfirmed, ControlFailure::EngineOffline] {
        let mut sessions = begin(None);
        let key = key(1, Some("ses_1"));
        compose(&mut sessions, &key);
        assert!(sessions.edit_message(&key, &mid("msg_1")).is_some());
        sessions.apply(Command::CheckpointAnswered { session: session("ses_1"), result: Err(failure) }).unwrap();
        assert_eq!(draft(&sessions, &key), (String::from("half a thought"), 1), "{failure}");
        assert!(sessions.edit_message(&key, &mid("msg_1")).is_some(), "it can be asked for again");
    }
}

#[test]
fn only_what_the_user_wrote_is_edited() {
    let mut sessions = begin(None);
    assert_eq!(sessions.edit_message(&key(1, Some("ses_1")), &mid("msg_2")), None, "an answer");
    assert_eq!(sessions.edit_message(&key(1, Some("ses_1")), &mid("msg_9")), None, "nobody said it");
    assert_eq!(sessions.edit_message(&key(1, Some("ses_2")), &mid("msg_1")), None, "it is of another chat");
    assert_eq!(sessions.edit_message(&key(1, None), &mid("msg_1")), None);
    assert!(sessions.snapshot().moving.is_empty());
}

#[test]
fn a_chat_that_was_taken_back_keeps_its_messages_until_the_next_prompt() {
    let mut sessions = begin(None);
    let all = ids(&sessions);
    assert_eq!((chat(&sessions).checkpoint(), chat(&sessions).discards()), (None, None));
    assert_eq!(sessions.undo_edit(&key(1, Some("ses_1"))), None, "it is at its end");

    assert_eq!(event(&mut sessions, 11, moved(Some("msg_3"))), LiveOutcome::Applied);
    assert_eq!((chat(&sessions).checkpoint(), chat(&sessions).discards()), (Some(&mid("msg_3")), Some(1)));
    assert_eq!(event(&mut sessions, 12, moved(Some("msg_1"))), LiveOutcome::Applied);
    assert_eq!((chat(&sessions).discards(), ids(&sessions)), (Some(2), all.clone()));

    // Back to its end.
    let key = key(1, Some("ses_1"));
    compose(&mut sessions, &key);
    assert_eq!(sessions.undo_edit(&key), Some(EngineControl::Unrevert { session: session("ses_1") }));
    assert_eq!(sessions.undo_edit(&key), None, "asked for once");
    sessions.apply(Command::CheckpointAnswered { session: session("ses_1"), result: Ok(()) }).unwrap();
    assert_eq!(draft(&sessions, &key), (String::from("half a thought"), 1), "what was typed stays");
    assert_eq!(event(&mut sessions, 13, moved(None)), LiveOutcome::Applied);
    assert_eq!((chat(&sessions).checkpoint(), ids(&sessions)), (None, all));

    // The next prompt makes it final.
    event(&mut sessions, 14, moved(Some("msg_3")));
    assert_eq!(event(&mut sessions, 15, TimelineEvent::HistoryCut { message_id: mid("msg_3") }), LiveOutcome::Applied);
    assert_eq!((chat(&sessions).checkpoint(), ids(&sessions)), (None, vec![String::from("msg_1"), "msg_2".into()]));
    // A history of before does not bring them back, nor does a late word of the turn that is gone.
    read(&mut sessions, history(Some("msg_3")));
    let late = TimelineEvent::TextDelta { message_id: mid("msg_4"), part_id: pid("msg_4:text"), delta: "…".into() };
    event(&mut sessions, 15, late);
    assert_eq!((chat(&sessions).checkpoint(), ids(&sessions).len()), (None, 2));
}

#[test]
fn the_history_says_where_a_chat_was_taken_back_to() {
    let mut sessions = begin(Some("msg_3"));
    assert_eq!((chat(&sessions).checkpoint(), chat(&sessions).discards()), (Some(&mid("msg_3")), Some(1)));
    // One whose messages are not here says no number.
    let mut elsewhere = begin(Some("msg_0"));
    assert_eq!((chat(&elsewhere).checkpoint(), chat(&elsewhere).discards()), (Some(&mid("msg_0")), None));
    // What the stream said since goes before an older history, and after a newer one it is over.
    event(&mut sessions, 11, moved(None));
    read(&mut sessions, history(Some("msg_3")));
    assert_eq!(chat(&sessions).checkpoint(), None);
    read(&mut elsewhere, HistorySnapshot { seq: EventSeq::new(20), ..history(None) });
    assert_eq!(chat(&elsewhere).checkpoint(), None);
    assert_eq!(event(&mut elsewhere, 15, moved(Some("msg_1"))), LiveOutcome::DroppedOutOfOrder);
    let shown: BTreeSet<String> = ids(&elsewhere).into_iter().collect();
    assert_eq!(shown.len(), 4);
}
