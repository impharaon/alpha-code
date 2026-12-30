//! A chat that goes back to one of its messages, to say it again, and forward to its end again.

use std::collections::BTreeSet;

use codepuppy_contracts::entities::{InboxItemId, MessageId};
use codepuppy_contracts::models::{EngineModelRef, ModelId, ProviderId};
use codepuppy_contracts::ports::SequentialIdMint;
use codepuppy_contracts::primitives::AmbiguousCause;
use codepuppy_contracts::session::{DefiniteSendError, PromptAdmission, PromptDelivery};

use super::timeline::{generation, live, mid, pid};
use super::{ScriptedEngine, account, ambiguous, definite, dir, key, session, signs_in};
use crate::composer::mentioned_in;
use crate::dock::{InboxEvent, QueuedPrompt};
use crate::prompt::PromptOrigin;
use crate::service::SessionService;
use crate::timeline::{
    AttachmentPart, EventSeq, HistoryCheckpoint, HistoryExecution, HistoryMessage, HistoryPart, HistorySnapshot,
    LiveOutcome, MessageFacts, MessageRole, PartPayload, TextPart, TimelineEvent,
};
use crate::unsent::UnsentTexts;
use crate::{
    AttachmentRef, Command, ControlFailure, DraftKey, EngineControl, ReconcileOutcome, SessionEffect, SessionTimeline,
};

/// Two questions with their answers, as of event 10, with the chat taken back to `checkpoint`.
fn history(checkpoint: Option<&str>) -> HistorySnapshot {
    let said = |id: &str, role, text: &str| HistoryMessage {
        id: mid(id),
        role,
        turn_id: None,
        facts: MessageFacts::default(),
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
        checkpoint: Some(checkpoint.map_or(HistoryCheckpoint::End, |id| HistoryCheckpoint::Before(mid(id)))),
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

    let asked = sessions.edit_message(&first, &mid("msg_3"), address);
    let revert = EngineControl::Revert { session: session("ses_1"), message: mid("msg_3") };
    assert_eq!(asked, Some(revert.clone()));
    assert_eq!(draft(&sessions, &first), (String::from("half a thought"), 1), "nothing is given up before that");
    assert_eq!(sessions.edit_message(&second, &mid("msg_1"), address), None, "one at a time");

    sessions.apply(Command::CheckpointAnswered { session: session("ses_1"), result: Ok(()) }).unwrap();
    assert_eq!(draft(&sessions, &first), (String::from("第二个问题"), 0));
    assert_eq!(draft(&sessions, &second), (String::from("half a thought"), 1), "another window has its own");
    // Hearing it twice says nothing new.
    compose(&mut sessions, &first);
    sessions.apply(Command::CheckpointAnswered { session: session("ses_1"), result: Ok(()) }).unwrap();
    assert_eq!(draft(&sessions, &first).0, "half a thought");
    assert_eq!(sessions.edit_message(&first, &mid("msg_3"), address), Some(revert));
}

fn answered(sessions: &mut SessionService, result: Result<(), ControlFailure>) {
    sessions.apply(Command::CheckpointAnswered { session: session("ses_1"), result }).unwrap();
}

fn address(path: &str) -> String {
    format!("file:///repo/{path}")
}

/// The composer of `key` holds the text of the message `edited`, as the engine took the chat back to it.
fn edits(sessions: &mut SessionService, key: &DraftKey, seq: u64, edited: &str) {
    assert!(sessions.edit_message(key, &mid(edited), address).is_some());
    answered(sessions, Ok(()));
    event(sessions, seq, moved(Some(edited)));
}

fn types(sessions: &mut SessionService, key: &DraftKey, text: &str) {
    sessions.apply(Command::EditDraft { key: key.clone(), text: text.to_owned() }).unwrap();
}

/// What was in the composer before the edit is there again once that is taken back, but for what was sent since, from
/// whatever window and in whatever run anybody heard of that.
#[test]
fn an_undone_edit_brings_back_nothing_that_was_sent_since() {
    /// With the window that is not the one of the edit, and the message that came back.
    type Does = fn(&mut SessionService, &DraftKey, &MessageId, &SequentialIdMint);
    const ONE: &str = "第二个问题";
    fn arrives(sessions: &mut SessionService, _: &DraftKey, sent: &MessageId, _: &SequentialIdMint) {
        sessions.settle_reconcile_probe(sent, ReconcileOutcome::Accepted).unwrap();
    }
    fn is_not_there(sessions: &mut SessionService, _: &DraftKey, sent: &MessageId, _: &SequentialIdMint) {
        sessions.finish_outgoing_return_to_draft(sent);
    }
    fn is_pressed_there(sessions: &mut SessionService, there: &DraftKey, _: &MessageId, ids: &SequentialIdMint) {
        let sent = sessions.prepare_prompt_submission(there, dir(), PromptOrigin::Composer, ids).unwrap();
        sessions.begin_prompt_submission(sent);
    }
    fn is_emptied_there(sessions: &mut SessionService, there: &DraftKey, _: &MessageId, _: &SequentialIdMint) {
        types(sessions, there, "");
    }
    let rows: [(&str, bool, &str, Does, &str); 8] = [
        ("nothing", true, "", |_, _, _, _| {}, ONE),
        ("it arrived", true, "", arrives, ""),
        ("it arrived, and more was behind it", true, "\n\nmore", arrives, "more"),
        ("it is known not to be there", true, "", is_not_there, ONE),
        ("it went out from another window", true, "", is_pressed_there, ""),
        ("it went out from there with more behind it", true, "\n\nmore", is_pressed_there, ""),
        ("what never went out went out from there", false, "", is_pressed_there, ""),
        ("it was only emptied there", false, "", is_emptied_there, ONE),
    ];
    let (chat, there) = (key(1, Some("ses_1")), key(2, Some("ses_1")));
    let mut seen = Vec::new();
    for (what, is_sent, more, happens, _) in rows {
        for is_next_run in [false, true] {
            let ids = SequentialIdMint::default();
            let mut sessions = begin(None);
            sessions.apply(Command::UnsentRead { texts: UnsentTexts::default() }).unwrap();
            types(&mut sessions, &chat, ONE);
            let mut sent = mid("msg_none");
            if is_sent {
                let engine = ScriptedEngine::new([ambiguous(AmbiguousCause::Timeout)], ReconcileOutcome::StillUnknown);
                sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
                sent = engine.sent_ids()[0].clone();
                types(&mut sessions, &chat, &format!("{ONE}{more}"));
            }
            sessions.apply(Command::ChatShown { key: there.clone() }).unwrap();
            assert_eq!(draft(&sessions, &there).0, format!("{ONE}{more}"), "{what}: both windows have it");
            edits(&mut sessions, &chat, 11, "msg_3");
            if is_next_run {
                sessions.keep_drafts();
                let texts = UnsentTexts::decode(&sessions.snapshot().unsent.encode()).unwrap();
                sessions = begin(Some("msg_3"));
                sessions.apply(Command::UnsentRead { texts }).unwrap();
                for key in [&there, &chat] {
                    sessions.apply(Command::ChatShown { key: key.clone() }).unwrap();
                }
            }
            // The next run decides which window shows which of the two.
            let has_edit = |key: &DraftKey| sessions.snapshot().aside.contains_key(key);
            let (edited, other) = if has_edit(&chat) { (&chat, &there) } else { (&there, &chat) };
            assert!(has_edit(edited), "{what}: the edit is there in the next run");
            happens(&mut sessions, other, &sent, &ids);
            assert!(sessions.undo_edit(&chat).is_some());
            answered(&mut sessions, Ok(()));
            let is_beside = sessions.snapshot().set_aside(&chat).len();
            seen.push((what, is_next_run, draft(&sessions, edited).0, is_beside));
        }
    }
    let expected = rows
        .iter()
        .flat_map(|(what, _, _, _, left)| [false, true].map(|is_next_run| (*what, is_next_run, (*left).to_owned(), 0)));
    assert_eq!(seen, expected.collect::<Vec<_>>());
}

/// What was chosen for a draft before the edit was chosen before the edited message went out: with that draft in the
/// composer again the chat goes on in the tier of the message.
#[test]
fn the_tier_an_edited_message_was_sent_in_is_the_one_that_goes_on() {
    use codepuppy_contracts::permissions::PermissionTier;

    let (chat, ids) = (key(1, Some("ses_1")), SequentialIdMint::default());
    let mut sessions = begin(None);
    sessions.apply(Command::UnsentRead { texts: UnsentTexts::default() }).unwrap();
    let engine = ScriptedEngine::new([], ReconcileOutcome::StillUnknown);
    sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::FullUnsandboxed }).unwrap();
    types(&mut sessions, &chat, "第二个问题");
    edits(&mut sessions, &chat, 11, "msg_3");
    sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::ReadOnly }).unwrap();
    sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
    let there = (draft(&sessions, &chat).0, sessions.snapshot().tier(&chat));
    assert_eq!(there, (String::from("第二个问题"), Some(PermissionTier::ReadOnly)));
}

/// Two windows had one draft as a message was edited in one of them, and then what was put aside before goes on: undone,
/// the edit gives that draft back.
#[test]
fn an_undone_edit_brings_back_its_draft_where_an_earlier_service_goes_on() {
    let (chat, there) = (key(1, Some("ses_1")), key(2, Some("ses_1")));
    let mut since = begin(None);
    since.apply(Command::UnsentRead { texts: UnsentTexts::default() }).unwrap();
    types(&mut since, &chat, "第二个问题");
    since.apply(Command::ChatShown { key: there.clone() }).unwrap();
    edits(&mut since, &chat, 11, "msg_3");
    let mut sessions = begin(Some("msg_3"));
    sessions.apply(Command::UnsentRead { texts: UnsentTexts::default() }).unwrap();
    sessions.go_on_after(since);
    assert!(sessions.undo_edit(&chat).is_some());
    answered(&mut sessions, Ok(()));
    assert_eq!([&chat, &there].map(|key| draft(&sessions, key).0), ["第二个问题", "第二个问题"]);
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

/// A message of files alone is edited like any other: they are in the composer again. Where nobody knows any more where
/// they are nothing would be, so the chat stays as it is.
#[test]
fn a_message_of_files_alone_is_edited_as_long_as_one_can_go_again() {
    let key = key(1, Some("ses_1"));
    let with = |url: &str| {
        let file = AttachmentPart { mime: "image/png".into(), url: url.into(), ..AttachmentPart::default() };
        let mut history = history(None);
        history.messages[2].parts =
            vec![HistoryPart { id: pid("msg_3:file-0"), payload: PartPayload::Attachment(file) }];
        let mut sessions = SessionService::new();
        read(&mut sessions, history);
        sessions
    };
    let mut sessions = with("data:image/png;base64,aGk=");
    assert!(chat(&sessions).message(&mid("msg_3")).unwrap().files_go_again());
    edits(&mut sessions, &key, 11, "msg_3");
    assert_eq!(draft(&sessions, &key), (String::new(), 1));

    let mut sessions = with("");
    assert!(!chat(&sessions).message(&mid("msg_3")).unwrap().files_go_again());
    assert_eq!(sessions.edit_message(&key, &mid("msg_3"), address), None);
    assert!(sessions.snapshot().moving.is_empty());
}

/// The text of an old message goes on mentioning what it did, and the files that went beside it are attached again:
/// what is in the composer is what is sent. What the text names by itself was never picked.
#[test]
fn an_edited_message_has_the_files_it_had() {
    let key = key(1, Some("ses_1"));
    let mut history = history(None);
    let file = |url: String, name: &str| HistoryPart {
        id: pid(&format!("msg_3:{url}")),
        payload: PartPayload::Attachment(AttachmentPart {
            mime: "image/png".into(),
            url,
            filename: Some(name.into()),
            ..AttachmentPart::default()
        }),
    };
    let text = "read @docs/我的 a.md and @src/ but not @b.md";
    history.messages[2].parts = vec![
        HistoryPart { id: pid("msg_3:text"), payload: PartPayload::Text(TextPart { text: text.into() }) },
        file(address("docs/我的 a.md"), "我的 a.md"),
        file(address("src/"), "src"),
        file(String::from("file:///elsewhere/b.md"), "b.md"),
        file(String::from(".codepuppy/attachments/1/计划.docx"), "计划.docx"),
        file(String::from("data:image/png;base64,aGk="), "粘贴的图片"),
        file(String::new(), "nobody knows where"),
    ];
    let mut sessions = SessionService::new();
    read(&mut sessions, history);
    compose(&mut sessions, &key);
    edits(&mut sessions, &key, 11, "msg_3");
    let written = |sessions: &SessionService| {
        let draft = &sessions.snapshot().drafts[&key];
        let mentions = mentioned_in(&draft.text, &draft.mentions).into_iter();
        mentions.map(|(_, mention)| mention.written.clone()).collect::<Vec<_>>()
    };
    assert_eq!(written(&sessions), ["@docs/我的 a.md", "@src/"]);
    let attached = |sessions: &SessionService| {
        let files = sessions.snapshot().drafts[&key].attachments.iter();
        files.map(|file| (file.mime.clone(), file.url.clone())).collect::<Vec<_>>()
    };
    let read_again = |url: String| (String::new(), url);
    let mut beside = vec![
        read_again("file:///elsewhere/b.md".into()),
        read_again(address(".codepuppy/attachments/1/计划.docx")),
        ("image/png".into(), "data:image/png;base64,aGk=".into()),
    ];
    assert_eq!(attached(&sessions), beside);

    // Taken back they go, but for what the user attached since.
    let attachment = AttachmentRef { mime: String::new(), url: address("new.txt"), filename: None };
    sessions.apply(Command::AttachToDraft { key: key.clone(), attachment, content: None }).unwrap();
    let had = attached(&sessions);
    beside.push(read_again(address("new.txt")));
    assert_eq!(had, beside);
    assert!(sessions.undo_edit(&key).is_some());
    answered(&mut sessions, Ok(()));
    assert!(sessions.snapshot().drafts[&key].mentions.is_empty(), "they were of that text");
    let left: Vec<String> = attached(&sessions).into_iter().map(|(_, url)| url).collect();
    assert_eq!(left, ["file:///a.md".to_owned(), address("new.txt")]);
}

/// What waited for an edit is unsent as before once the edited message went out. While that one is refused it is
/// still edited.
#[test]
fn what_waited_for_an_edit_is_there_again_once_the_message_went_out() {
    let ids = SequentialIdMint::default();
    let answers = [definite(DefiniteSendError::Conflict), PromptAdmission::Admitted];
    let engine = ScriptedEngine::new(answers, ReconcileOutcome::Absent);
    let key = key(1, Some("ses_1"));
    let mut sessions = begin(None);
    compose(&mut sessions, &key);
    edits(&mut sessions, &key, 11, "msg_3");
    types(&mut sessions, &key, "第二个问题, better");
    for is_next in [(String::from("第二个问题, better"), 0), (String::from("half a thought"), 1)] {
        sessions.submit_prompt(&key, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
        assert_eq!(draft(&sessions, &key), is_next);
    }
}

/// What waited for an edit outlives the application like any other unsent text, whichever way the edit ends in the
/// next run, also when that is over before the next run begins.
#[test]
fn what_waits_for_an_edit_is_there_in_the_next_run() {
    let key = key(1, Some("ses_1"));
    let next_run = |sessions: &SessionService, checkpoint| {
        let texts = UnsentTexts::decode(&sessions.snapshot().unsent.encode()).unwrap();
        let mut next = begin(checkpoint);
        next.apply(Command::UnsentRead { texts }).unwrap();
        next.apply(Command::ChatShown { key: key.clone() }).unwrap();
        next
    };
    let edited = || {
        let mut sessions = begin(None);
        compose(&mut sessions, &key);
        edits(&mut sessions, &key, 11, "msg_3");
        sessions
    };
    let had = String::from("half a thought");
    let mut next = next_run(&edited(), Some("msg_3"));
    assert_eq!(draft(&next, &key).0, "第二个问题", "it is still edited");
    assert!(next.undo_edit(&key).is_some());
    answered(&mut next, Ok(()));
    assert_eq!(draft(&next, &key).0, had);
    assert_eq!(draft(&next_run(&next, None), &key).0, had);

    // Something was made of the message, twice around.
    let mut sessions = edited();
    types(&mut sessions, &key, "better");
    let mut next = next_run(&next_run(&sessions, Some("msg_3")), Some("msg_3"));
    let engine = ScriptedEngine::new([PromptAdmission::Admitted], ReconcileOutcome::Absent);
    next.submit_prompt(&key, dir(), PromptOrigin::Composer, &engine, &SequentialIdMint::default()).unwrap();
    assert_eq!(draft(&next, &key).0, had);

    assert_eq!(draft(&next_run(&edited(), None), &key).0, had, "the chat is at its end");
    // Its history may be read later than what was typed in it.
    let texts = edited().snapshot().unsent.clone();
    let mut next = SessionService::new();
    next.apply(Command::UnsentRead { texts }).unwrap();
    next.apply(Command::ChatShown { key: key.clone() }).unwrap();
    event(&mut next, 1, TimelineEvent::ExecutionStarted { turn_id: None });
    assert_eq!(draft(&next, &key).0, "第二个问题", "nobody knows where the chat goes on yet");
    read(&mut next, history(None));
    assert_eq!(draft(&next, &key).0, had);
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

/// What came back is the same message after an edit that was taken back. An edit is none that came back, also where the
/// old message says the same.
#[test]
fn what_came_back_waits_for_an_edit_as_the_message_it_is() {
    let chat = key(1, Some("ses_1"));
    let ids = SequentialIdMint::default();
    let model = EngineModelRef { provider_id: ProviderId::new("p").unwrap(), model_id: ModelId::new("m").unwrap() };
    // Every press says on which model.
    let runs_on = Command::SetDraftModel { key: chat.clone(), model: Some(model), variant: None };
    for (is_taken_back, agent) in [(true, None), (true, Some("reviewer")), (false, None)] {
        let engine = ScriptedEngine::new([ambiguous(AmbiguousCause::Timeout)], ReconcileOutcome::StillUnknown);
        let mut sessions = begin(None);
        types(&mut sessions, &chat, "第二个问题");
        sessions.apply(runs_on.clone()).unwrap();
        sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
        edits(&mut sessions, &chat, 11, "msg_3");
        if let Some(agent) = agent {
            sessions.apply(Command::SetDraftAgent { key: chat.clone(), agent: Some(agent.to_owned()) }).unwrap();
        }
        if is_taken_back {
            assert!(sessions.undo_edit(&chat).is_some());
            answered(&mut sessions, Ok(()));
        }
        assert_eq!(draft(&sessions, &chat).0, "第二个问题");
        let mut heard = sessions.clone();
        heard.settle_reconcile_probe(&engine.sent_ids()[0], ReconcileOutcome::Accepted).unwrap();
        assert_eq!(draft(&heard, &chat).0.is_empty(), is_taken_back, "it is there only where it did not arrive");
        sessions.apply(runs_on.clone()).unwrap();
        sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
        let sent = engine.sent_ids();
        assert_eq!((sent.len(), sent[0] == sent[1]), (2, is_taken_back && agent.is_none()), "{agent:?}");
    }

    // With what waited before it another message is another one.
    let engine = ScriptedEngine::new([ambiguous(AmbiguousCause::Timeout)], ReconcileOutcome::StillUnknown);
    let mut sessions = begin(None);
    types(&mut sessions, &chat, "half a thought");
    edits(&mut sessions, &chat, 11, "msg_3");
    types(&mut sessions, &chat, "第二个问题, better");
    sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
    assert_eq!(draft(&sessions, &chat).0, "第二个问题, better");
    edits(&mut sessions, &chat, 12, "msg_1");
    assert!(sessions.undo_edit(&chat).is_some());
    answered(&mut sessions, Ok(()));
    assert_eq!(draft(&sessions, &chat).0, "half a thought\n\n第二个问题, better");
    sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
    let sent = engine.sent_ids();
    assert_ne!(sent[0], sent[1]);
}

/// What the engine says of the one chat changes nothing in another.
#[test]
fn an_edit_that_cannot_be_taken_back_leaves_those_of_other_chats() {
    let (first, second) = (key(1, Some("ses_1")), key(1, Some("ses_2")));
    let of_second = |sessions: &mut SessionService, seq, to| {
        sessions.apply_live_event(session("ses_2"), live(1, seq, moved(to)));
    };
    let mut sessions = begin(None);
    sessions.apply(Command::ApplyHistory { session: session("ses_2"), snapshot: history(None) }).unwrap();
    compose(&mut sessions, &second);
    assert!(sessions.edit_message(&second, &mid("msg_3"), address).is_some());
    sessions.apply(Command::CheckpointAnswered { session: session("ses_2"), result: Ok(()) }).unwrap();
    of_second(&mut sessions, 11, Some("msg_3"));
    assert!(sessions.undo_edit(&second).is_some());
    let unheard = Command::CheckpointAnswered { session: session("ses_2"), result: Err(ControlFailure::Unconfirmed) };
    sessions.apply(unheard).unwrap();

    edits(&mut sessions, &first, 11, "msg_3");
    assert!(sessions.undo_edit(&first).is_some());
    answered(&mut sessions, Err(ControlFailure::Refused));
    of_second(&mut sessions, 12, None);
    assert_eq!(draft(&sessions, &second), (String::from("half a thought"), 1));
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
        let asked = sessions.edit_message(&key, &mid("msg_3"), address);
        write(&mut sessions, &key);
        let written = draft(&sessions, &key);
        assert_eq!(written.0, text);
        sessions.apply(Command::CheckpointAnswered { session: session("ses_1"), result: Ok(()) }).unwrap();
        assert_eq!(draft(&sessions, &key), written);

        // The chat is at the old message now. Asked for again, it is what the user wants in the composer.
        event(&mut sessions, 11, moved(Some("msg_3")));
        assert_eq!(sessions.edit_message(&key, &mid("msg_3"), address), asked);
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
        assert!(sessions.edit_message(&key, &mid("msg_1"), address).is_some());
        sessions.apply(Command::CheckpointAnswered { session: session("ses_1"), result: Err(failure) }).unwrap();
        assert_eq!(draft(&sessions, &key), (String::from("half a thought"), 1), "{failure}");
        assert!(sessions.edit_message(&key, &mid("msg_1"), address).is_some(), "it can be asked for again");
    }
}

#[test]
fn only_what_the_user_wrote_is_edited() {
    let mut sessions = begin(None);
    assert_eq!(sessions.edit_message(&key(1, Some("ses_1")), &mid("msg_2"), address), None, "an answer");
    assert_eq!(sessions.edit_message(&key(1, Some("ses_1")), &mid("msg_9"), address), None, "nobody said it");
    assert_eq!(sessions.edit_message(&key(1, Some("ses_2")), &mid("msg_1"), address), None, "it is of another chat");
    assert_eq!(sessions.edit_message(&key(1, None), &mid("msg_1"), address), None);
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

// ── I-46 (T15): going back is asked for once, waited by codepuppy-session, never on a timer ────────

#[test]
fn revert_waits_for_turn_end_on_busy_and_sends_twice_total() {
    use crate::SessionEffect;

    let mut sessions = begin(None);
    let chat_key = key(1, Some("ses_1"));
    compose(&mut sessions, &chat_key);
    event(&mut sessions, 11, TimelineEvent::ExecutionStarted { turn_id: None });

    // Send #1
    let revert = EngineControl::Revert { session: session("ses_1"), message: mid("msg_3") };
    assert_eq!(sessions.edit_message(&chat_key, &mid("msg_3"), address), Some(revert.clone()));
    assert!(sessions.take_effects().is_empty());

    // Engine answers Busy: wish waits in session state, no immediate retry, no error notice yet.
    answered(&mut sessions, Err(ControlFailure::Busy));
    assert!(sessions.snapshot().moving.contains_key(&session("ses_1")), "waits while turn runs");
    assert!(sessions.take_effects().is_empty(), "never retries before turn ends");
    assert!(sessions.take_checkpoint_notices().is_empty(), "no failure while merely waiting");
    assert_eq!(draft(&sessions, &chat_key), (String::from("half a thought"), 1), "composer is untouched and free");

    // Non-end live events emit nothing.
    event(
        &mut sessions,
        12,
        TimelineEvent::TextDelta {
            message_id: mid("msg_4"),
            part_id: pid("msg_4:text"),
            delta: String::from("still working"),
        },
    );
    assert!(sessions.take_effects().is_empty());

    // Engine reports turn ended: sends Revert ONCE more (send #2 total).
    event(&mut sessions, 13, TimelineEvent::ExecutionIdle);
    assert_eq!(sessions.take_effects(), vec![SessionEffect::Control(revert)]);

    // Second send succeeds: edited text enters composer and waiting state clears.
    answered(&mut sessions, Ok(()));
    assert_eq!(draft(&sessions, &chat_key), (String::from("第二个问题"), 0));
    assert!(sessions.snapshot().moving.is_empty());
    assert!(sessions.take_checkpoint_notices().is_empty());
}

/// The stream breaks and comes back within one engine, whose turn goes on meanwhile. What the user wants to go back to
/// waits for the end of that turn all the same: only another engine knows nothing of it.
#[test]
fn a_revert_that_waits_outlives_a_break_of_the_stream_of_the_same_engine() {
    use crate::{CheckpointDropReason, SessionEffect};

    for (goes_on_with, sent, dropped) in [(1, true, Vec::new()), (2, false, vec![CheckpointDropReason::EngineChanged])]
    {
        let mut sessions = begin(None);
        let chat_key = key(1, Some("ses_1"));
        compose(&mut sessions, &chat_key);
        event(&mut sessions, 11, TimelineEvent::ExecutionStarted { turn_id: None });
        let revert = sessions.edit_message(&chat_key, &mid("msg_3"), address).unwrap();
        answered(&mut sessions, Err(ControlFailure::Busy));

        sessions.apply(Command::StreamDisconnected).unwrap();
        assert_eq!(sessions.take_effects(), Vec::new(), "nobody knows yet whether it goes on");
        sessions.apply(Command::StreamReconnected { generation: generation(goes_on_with) }).unwrap();
        // The turn ended while nobody listened.
        read(
            &mut sessions,
            HistorySnapshot { generation: generation(goes_on_with), seq: EventSeq::new(20), ..history(None) },
        );
        let effects = if sent { vec![SessionEffect::Control(revert)] } else { Vec::new() };
        let told: Vec<_> = sessions.take_checkpoint_notices().into_iter().map(|notice| notice.reason).collect();
        assert_eq!((sessions.take_effects(), told), (effects, dropped), "engine {goes_on_with}");
    }
}

#[test]
fn revert_busy_when_turn_never_ends_sends_no_more_reports_reason_and_keeps_composer_free() {
    use crate::{CheckpointDropReason, CheckpointNotice};

    // Case A: turn stays running and engine disconnects — never ends, no further send, notice reported, composer free.
    {
        let mut sessions = begin(None);
        let chat_key = key(1, Some("ses_1"));
        compose(&mut sessions, &chat_key);
        event(&mut sessions, 11, TimelineEvent::ExecutionStarted { turn_id: None });

        assert!(sessions.edit_message(&chat_key, &mid("msg_3"), address).is_some());
        answered(&mut sessions, Err(ControlFailure::Busy));
        // History still shows running: no further send.
        let mut running = history(None);
        running.seq = EventSeq::new(12);
        running.execution = HistoryExecution::Running { turn_id: None };
        read(&mut sessions, running);
        assert!(sessions.take_effects().is_empty(), "no further send while running");

        // Composer remains free to edit while waiting.
        types(&mut sessions, &chat_key, "half a thought, typed freely");
        assert_eq!(draft(&sessions, &chat_key).0, "half a thought, typed freely");

        // Turn never ends: stream disconnects -> wish dropped with plain notice, no further send.
        sessions.apply(Command::EngineGone).unwrap();
        assert!(sessions.take_effects().is_empty(), "no further send");
        assert!(sessions.snapshot().moving.is_empty(), "moving cleared");
        assert_eq!(
            sessions.take_checkpoint_notices(),
            vec![CheckpointNotice { key: chat_key.clone(), reason: CheckpointDropReason::EngineChanged }]
        );
        assert_eq!(draft(&sessions, &chat_key).0, "half a thought, typed freely", "composer stays free");
    }

    // Case B: Busy even on the second attempt after ExecutionIdle -> no third send, reports Busy, composer free.
    {
        let mut sessions = begin(None);
        let chat_key = key(1, Some("ses_1"));
        compose(&mut sessions, &chat_key);
        event(&mut sessions, 11, TimelineEvent::ExecutionStarted { turn_id: None });

        assert!(sessions.edit_message(&chat_key, &mid("msg_3"), address).is_some());
        answered(&mut sessions, Err(ControlFailure::Busy));
        event(&mut sessions, 12, TimelineEvent::ExecutionIdle);
        assert_eq!(sessions.take_effects().len(), 1, "exactly one retry after turn ended");
        answered(&mut sessions, Err(ControlFailure::Busy));
        assert!(sessions.snapshot().moving.is_empty(), "dropped after retry also busy");
        assert_eq!(
            sessions.take_checkpoint_notices(),
            vec![CheckpointNotice { key: chat_key.clone(), reason: CheckpointDropReason::Busy }]
        );
        event(&mut sessions, 13, TimelineEvent::ExecutionIdle);
        assert!(sessions.take_effects().is_empty(), "no third send");
        assert_eq!(draft(&sessions, &chat_key), (String::from("half a thought"), 1));
    }
}

#[test]
fn revert_unconfirmed_reconciles_from_history_before_deciding() {
    use crate::{CheckpointDropReason, CheckpointNotice, SessionEffect};

    // 1) Answer lost although it took effect (history reports checkpoint at msg_3): NOT sent again, composer swapped.
    {
        let mut sessions = begin(None);
        let chat_key = key(1, Some("ses_1"));
        compose(&mut sessions, &chat_key);
        assert!(sessions.edit_message(&chat_key, &mid("msg_3"), address).is_some());
        answered(&mut sessions, Err(ControlFailure::Unconfirmed));
        assert!(sessions.snapshot().moving.contains_key(&session("ses_1")), "waits to reconcile");
        assert!(sessions.take_effects().is_empty(), "never resends before reading chat");
        assert!(sessions.take_checkpoint_notices().is_empty());

        let mut after = history(Some("msg_3"));
        after.seq = EventSeq::new(11);
        read(&mut sessions, after);
        assert!(sessions.take_effects().is_empty(), "took effect: must not send again");
        assert!(sessions.snapshot().moving.is_empty());
        assert_eq!(draft(&sessions, &chat_key), (String::from("第二个问题"), 0));
    }

    // 2) Answer lost and it did NOT take effect (history still has checkpoint None): sent ONCE more.
    {
        let mut sessions = begin(None);
        let chat_key = key(1, Some("ses_1"));
        compose(&mut sessions, &chat_key);
        let revert = EngineControl::Revert { session: session("ses_1"), message: mid("msg_3") };
        assert_eq!(sessions.edit_message(&chat_key, &mid("msg_3"), address), Some(revert.clone()));
        answered(&mut sessions, Err(ControlFailure::Unconfirmed));
        assert!(sessions.take_effects().is_empty());

        let mut unchanged = history(None);
        unchanged.seq = EventSeq::new(11);
        read(&mut sessions, unchanged);
        assert_eq!(sessions.take_effects(), vec![SessionEffect::Control(revert)], "sent once more");

        // If the second attempt is ALSO lost and history still shows no effect, do not send a third time.
        answered(&mut sessions, Err(ControlFailure::Unconfirmed));
        let mut still_unchanged = history(None);
        still_unchanged.seq = EventSeq::new(12);
        read(&mut sessions, still_unchanged);
        assert!(sessions.take_effects().is_empty(), "at most one retry after unconfirmed");
        assert!(sessions.snapshot().moving.is_empty());
        assert_eq!(
            sessions.take_checkpoint_notices(),
            vec![CheckpointNotice { key: chat_key, reason: CheckpointDropReason::Refused }]
        );
    }
}

#[test]
fn revert_waiting_wish_is_dropped_and_reported_when_chat_account_or_engine_changes() {
    use crate::{CheckpointDropReason, CheckpointNotice};

    // 1) New message submitted locally while waiting on Busy.
    {
        let mut sessions = begin(None);
        let chat_key = key(1, Some("ses_1"));
        let ids = SequentialIdMint::default();
        let engine = ScriptedEngine::new([PromptAdmission::Admitted], ReconcileOutcome::Absent);
        compose(&mut sessions, &chat_key);
        event(&mut sessions, 11, TimelineEvent::ExecutionStarted { turn_id: None });
        assert!(sessions.edit_message(&chat_key, &mid("msg_3"), address).is_some());
        answered(&mut sessions, Err(ControlFailure::Busy));

        sessions.submit_prompt(&chat_key, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
        assert!(sessions.snapshot().moving.is_empty());
        assert_eq!(
            sessions.take_checkpoint_notices(),
            vec![CheckpointNotice { key: chat_key, reason: CheckpointDropReason::ChatChanged }]
        );
        event(&mut sessions, 12, TimelineEvent::ExecutionIdle);
        assert!(sessions.take_effects().is_empty(), "dropped wish must not fire on later idle");
    }

    // 2) Another going back while waiting on Busy drops the old wish and starts the new one.
    {
        let mut sessions = begin(None);
        let (first, second) = (key(1, Some("ses_1")), key(2, Some("ses_1")));
        compose(&mut sessions, &first);
        event(&mut sessions, 11, TimelineEvent::ExecutionStarted { turn_id: None });
        assert!(sessions.edit_message(&first, &mid("msg_3"), address).is_some());
        answered(&mut sessions, Err(ControlFailure::Busy));

        let next = sessions.edit_message(&second, &mid("msg_1"), address);
        assert_eq!(next, Some(EngineControl::Revert { session: session("ses_1"), message: mid("msg_1") }));
        assert_eq!(
            sessions.take_checkpoint_notices(),
            vec![CheckpointNotice { key: first, reason: CheckpointDropReason::ChatChanged }]
        );
    }

    // 3) Account changed while waiting on Busy.
    {
        let mut sessions = begin(None);
        let chat_key = key(1, Some("ses_1"));
        compose(&mut sessions, &chat_key);
        event(&mut sessions, 11, TimelineEvent::ExecutionStarted { turn_id: None });
        assert!(sessions.edit_message(&chat_key, &mid("msg_3"), address).is_some());
        answered(&mut sessions, Err(ControlFailure::Busy));

        signs_in(&mut sessions, account("b"));
        assert!(sessions.snapshot().moving.is_empty());
        assert_eq!(
            sessions.take_checkpoint_notices(),
            vec![CheckpointNotice { key: chat_key, reason: CheckpointDropReason::AccountChanged }]
        );
        event(&mut sessions, 12, TimelineEvent::ExecutionIdle);
        assert!(sessions.take_effects().is_empty());
    }

    // 4) Engine generation changed while waiting (both Busy and Unconfirmed).
    for failure in [ControlFailure::Busy, ControlFailure::Unconfirmed] {
        let mut sessions = begin(None);
        let chat_key = key(1, Some("ses_1"));
        compose(&mut sessions, &chat_key);
        event(&mut sessions, 11, TimelineEvent::ExecutionStarted { turn_id: None });
        assert!(sessions.edit_message(&chat_key, &mid("msg_3"), address).is_some());
        answered(&mut sessions, Err(failure));

        sessions.apply(Command::StreamReconnected { generation: generation(2) }).unwrap();
        assert!(sessions.snapshot().moving.is_empty(), "{failure}");
        assert_eq!(
            sessions.take_checkpoint_notices(),
            vec![CheckpointNotice { key: chat_key, reason: CheckpointDropReason::EngineChanged }],
            "{failure}"
        );
        sessions.apply_live_event(session("ses_1"), live(2, 1, TimelineEvent::ExecutionIdle));
        assert!(sessions.take_effects().is_empty(), "{failure}");
    }
}

#[test]
fn revert_busy_retry_then_unconfirmed_in_running_turn_terminates_and_never_hangs() {
    use crate::{CheckpointDropReason, CheckpointNotice, SessionEffect};

    let mut sessions = begin(None);
    let chat_key = key(1, Some("ses_1"));
    compose(&mut sessions, &chat_key);
    event(&mut sessions, 11, TimelineEvent::ExecutionStarted { turn_id: None });

    // Attempt #1 -> Busy -> wait for turn end -> Attempt #2 (uses up the one retry).
    let revert = EngineControl::Revert { session: session("ses_1"), message: mid("msg_3") };
    assert_eq!(sessions.edit_message(&chat_key, &mid("msg_3"), address), Some(revert.clone()));
    answered(&mut sessions, Err(ControlFailure::Busy));
    event(&mut sessions, 12, TimelineEvent::ExecutionIdle);
    assert_eq!(sessions.take_effects(), vec![SessionEffect::Control(revert)]);

    // Attempt #2 comes back Unconfirmed while a turn is running again, and history shows it did not take effect.
    answered(&mut sessions, Err(ControlFailure::Unconfirmed));
    let mut still_running = history(None);
    still_running.seq = EventSeq::new(13);
    still_running.execution = HistoryExecution::Running { turn_id: None };
    read(&mut sessions, still_running);

    // Must terminate immediately with a plain notice rather than hanging forever in WaitingForTurnEnd.
    assert!(sessions.snapshot().moving.is_empty(), "wish must end, never stay stuck in moving");
    assert!(sessions.take_effects().is_empty(), "must not send a third time");
    assert_eq!(
        sessions.take_checkpoint_notices(),
        vec![CheckpointNotice { key: chat_key.clone(), reason: CheckpointDropReason::Busy }]
    );

    // Later ExecutionIdle emits nothing and composer stays free.
    event(&mut sessions, 14, TimelineEvent::ExecutionIdle);
    assert!(sessions.take_effects().is_empty());
    assert_eq!(draft(&sessions, &chat_key), (String::from("half a thought"), 1));
}

/// The history as of the event `seq`, where the user of another client said `later` since.
fn with_later(seq: u64, checkpoint: Option<&str>, later: Option<&str>) -> HistorySnapshot {
    let mut history = HistorySnapshot { seq: EventSeq::new(seq), ..history(checkpoint) };
    let said = history.messages[0].clone();
    history.messages.extend(later.map(|id| HistoryMessage { id: mid(id), ..said }));
    history
}

/// Going back would take away what was said since the press: the wish ends then, whether its request came back busy or
/// not at all, and whether the later message is heard of live, before the request came back, or read.
#[test]
fn a_message_said_since_the_press_ends_the_wish_to_go_back() {
    use crate::CheckpointDropReason::ChatChanged;

    let says = |sessions: &mut SessionService, seq| {
        event(
            sessions,
            seq,
            TimelineEvent::MessageStarted { message_id: mid("msg_5"), role: MessageRole::User, turn_id: None },
        );
    };
    let seen = [
        ("busy, then said", ControlFailure::Busy, false, true),
        ("said, then busy", ControlFailure::Busy, true, true),
        ("busy, then read", ControlFailure::Busy, false, false),
        ("lost, then said", ControlFailure::Unconfirmed, false, true),
        ("said, then lost", ControlFailure::Unconfirmed, true, true),
        ("lost, then read", ControlFailure::Unconfirmed, false, false),
    ]
    .map(|(way, failure, is_first, is_live)| {
        let mut sessions = begin(None);
        let chat_key = key(1, Some("ses_1"));
        compose(&mut sessions, &chat_key);
        event(&mut sessions, 11, TimelineEvent::ExecutionStarted { turn_id: None });
        assert!(sessions.edit_message(&chat_key, &mid("msg_3"), address).is_some());
        if is_first {
            says(&mut sessions, 12);
        }
        answered(&mut sessions, Err(failure));
        if is_live && !is_first {
            says(&mut sessions, 12);
        }
        if is_live {
            event(&mut sessions, 13, TimelineEvent::ExecutionIdle);
        }
        read(&mut sessions, with_later(14, None, Some("msg_5")));
        let told: Vec<_> = sessions.take_checkpoint_notices().into_iter().map(|notice| notice.reason).collect();
        let sent = sessions.take_effects().len();
        (way, sent, told, sessions.snapshot().moving.len(), draft(&sessions, &chat_key).0)
    });
    assert_eq!(seen, seen.clone().map(|(way, ..)| (way, 0, vec![ChatChanged], 0, String::from("half a thought"))));
}

/// Whoever writes on ends the going back, also while it is asked for: the message still waits for the engine as the
/// request comes back busy or not at all, and it is not asked for again.
#[test]
fn a_message_pressed_while_a_chat_goes_back_ends_the_wish() {
    let item = InboxItemId::new("in_1").unwrap();
    let ways = [ControlFailure::Busy, ControlFailure::Unconfirmed].map(|failure| {
        ["said here", "said in another window", "sent now"]
            .map(|press| [true, false].map(|first| (failure, press, first)))
    });
    let seen = ways.as_flattened().as_flattened().iter().map(|&(failure, press, is_first)| {
        let mut sessions = begin(None);
        let (here, there) = (key(1, Some("ses_1")), key(2, Some("ses_1")));
        event(&mut sessions, 11, TimelineEvent::ExecutionStarted { turn_id: None });
        let queued = QueuedPrompt {
            id: item.clone(),
            text: String::from("waits"),
            files: Vec::new(),
            delivery: PromptDelivery::Queue,
        };
        event(&mut sessions, 12, TimelineEvent::Inbox(InboxEvent::Enqueued { item: queued.clone() }));
        assert!(sessions.edit_message(&here, &mid("msg_3"), address).is_some());
        let presses = |sessions: &mut SessionService| {
            let from = if press == "said here" { &here } else { &there };
            if press == "sent now" {
                let sent = Command::SendNow { key: here.clone(), directory: dir(), item: item.clone() };
                sessions.apply(sent).unwrap();
                return;
            }
            compose(sessions, from);
            sessions
                .prepare_prompt_submission(from, dir(), PromptOrigin::Composer, &SequentialIdMint::default())
                .unwrap();
        };
        if is_first {
            presses(&mut sessions);
        }
        answered(&mut sessions, Err(failure));
        if !is_first {
            presses(&mut sessions);
        }
        event(&mut sessions, 13, TimelineEvent::ExecutionIdle);
        read(&mut sessions, HistorySnapshot { inbox: vec![queued], ..with_later(14, None, None) });
        let told: Vec<_> = sessions.take_checkpoint_notices().into_iter().map(|notice| notice.reason).collect();
        let is_asked = |effect: &SessionEffect| matches!(effect, SessionEffect::Control(EngineControl::Revert { .. }));
        let asked = sessions.take_effects().iter().filter(|effect| is_asked(effect)).count();
        ((failure, press, is_first), asked, told, sessions.snapshot().moving.len())
    });
    let seen: Vec<_> = seen.collect();
    let ended: Vec<_> =
        seen.iter().map(|(way, ..)| (*way, 0, vec![crate::CheckpointDropReason::ChatChanged], 0)).collect();
    assert_eq!(seen, ended);
}

/// What a history does not say of the chat is not that it was not taken back: it is read once more, and only when it says
/// that is the request sent again.
#[test]
fn an_answer_that_was_lost_is_not_repeated_while_nobody_knows_where_the_chat_is_at() {
    let lost = || {
        let mut sessions = begin(None);
        let chat_key = key(1, Some("ses_1"));
        compose(&mut sessions, &chat_key);
        assert!(sessions.edit_message(&chat_key, &mid("msg_3"), address).is_some());
        answered(&mut sessions, Err(ControlFailure::Unconfirmed));
        sessions
    };
    let reads = |sessions: &mut SessionService, seq, checkpoint| {
        let history = HistorySnapshot { seq: EventSeq::new(seq), checkpoint, ..history(None) };
        let report = sessions.apply_history(session("ses_1"), history).unwrap();
        (report.needs_another_snapshot, sessions.take_effects().len())
    };
    let words = |sessions: &SessionService| draft(sessions, &key(1, Some("ses_1"))).0;

    let mut took_effect = lost();
    let seen = (
        reads(&mut took_effect, 11, None),
        reads(&mut took_effect, 12, Some(HistoryCheckpoint::Before(mid("msg_3")))),
        words(&took_effect),
    );
    assert_eq!(seen, ((true, 0), (false, 0), String::from("第二个问题")));

    let mut did_not = lost();
    let seen = (
        reads(&mut did_not, 11, None),
        reads(&mut did_not, 12, None),
        reads(&mut did_not, 13, Some(HistoryCheckpoint::End)),
        words(&did_not),
    );
    assert_eq!(seen, ((true, 0), (false, 0), (false, 1), String::from("half a thought")));

    // It did, and what came after it was said in the chat it left.
    let mut before_that = lost();
    let later = TimelineEvent::MessageStarted { message_id: mid("msg_5"), role: MessageRole::User, turn_id: None };
    event(&mut before_that, 11, later);
    let mut history = with_later(12, None, Some("msg_5"));
    history.messages.drain(2..4);
    read(&mut before_that, history);
    assert_eq!((before_that.take_checkpoint_notices().len(), words(&before_that)), (0, String::from("第二个问题")));

    // Somebody else took it back further meanwhile.
    let mut elsewhere = lost();
    let seen = reads(&mut elsewhere, 11, Some(HistoryCheckpoint::Before(mid("msg_1"))));
    let told: Vec<_> = elsewhere.take_checkpoint_notices().into_iter().map(|notice| notice.reason).collect();
    assert_eq!((seen, told), ((false, 0), vec![crate::CheckpointDropReason::ChatChanged]));
}

/// The press on a new message is the later one, also while that message still waits for its engine.
#[test]
fn a_message_that_waits_takes_the_place_of_the_wish_to_go_back() {
    let mut sessions = begin(None);
    let chat_key = key(1, Some("ses_1"));
    compose(&mut sessions, &chat_key);
    event(&mut sessions, 11, TimelineEvent::ExecutionStarted { turn_id: None });
    assert!(sessions.edit_message(&chat_key, &mid("msg_3"), address).is_some());
    answered(&mut sessions, Err(ControlFailure::Busy));
    let ids = SequentialIdMint::default();
    let (choice, how) = ((None, None, true), codepuppy_contracts::session::PromptDelivery::Queue);
    sessions.prepare_outgoing_submission(&chat_key, choice, dir(), how, &ids, &[]).unwrap();
    event(&mut sessions, 12, TimelineEvent::ExecutionIdle);
    let told: Vec<_> = sessions.take_checkpoint_notices().into_iter().map(|notice| notice.reason).collect();
    assert_eq!((sessions.take_effects().len(), told), (0, vec![crate::CheckpointDropReason::ChatChanged]));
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
