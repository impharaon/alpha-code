//! What is written on lines of the changes: how it goes to the model, what becomes of it with the message, and what
//! stays. The form is that of the released client (`packages/ui-mac/src/renderer/stores/session-review-comments.ts`).

use codepuppy_contracts::entities::{CanonicalDirectory, MessageId};
use codepuppy_contracts::ports::SequentialIdMint;
use codepuppy_contracts::primitives::{AmbiguousCause, Sha256Digest};
use codepuppy_contracts::session::{
    ChangeSide, CommentedLine, DefiniteSendError, PromptAdmission, PromptPartSnapshotV1, PromptSubmissionSnapshot,
    SentComment,
};

use super::{ScriptedEngine, ambiguous, definite, dir, key};
use crate::composer::{CallKind, Looked, SlashCall};
use crate::prompt::PromptOrigin;
use crate::service::{HeldBack, PreparedPrompt, PromptReceipt, SessionService, send_prepared};
use crate::{
    CallsUnread, Command, DraftKey, PromptReconcilePort, PromptTransportPort, ReconcileOutcome, UnsentTexts, said,
};

pub(super) fn line(path: &str, side: ChangeSide, line: u32, is_changed: bool, text: &str) -> CommentedLine {
    CommentedLine {
        path: path.to_owned(),
        side,
        line,
        is_changed,
        text: text.to_owned(),
        excerpt: None,
        turn: MessageId::new("msg_turn").unwrap(),
        patch: Sha256Digest::hash_bytes(b"patch"),
    }
}

fn notes(sessions: &SessionService, key: &DraftKey) -> Vec<String> {
    sessions.snapshot().comments_of(key).iter().map(|comment| comment.note.clone()).collect()
}

fn write(sessions: &mut SessionService, key: &DraftKey, text: &str) {
    sessions.apply(Command::EditDraft { key: key.clone(), text: text.to_owned() }).unwrap();
}

/// The draft of `key` as it goes out now; what was written on `old.ts` is about another turn.
fn prepared(sessions: &mut SessionService, key: &DraftKey, ids: &SequentialIdMint) -> PreparedPrompt {
    let is_outdated = |line: &CommentedLine| line.path == "old.ts";
    sessions.prepare_with_comments(key, dir(), PromptOrigin::Composer, ids, &is_outdated).unwrap()
}

/// [`prepared`] that is taken back at once.
fn would_send(sessions: &mut SessionService, key: &DraftKey, ids: &SequentialIdMint) -> PromptSubmissionSnapshot {
    let prepared = prepared(sessions, key, ids);
    let submission = prepared.submission().clone();
    sessions.give_back(prepared);
    submission
}

/// The texts that go along with the message, in their order.
fn texts(submission: &PromptSubmissionSnapshot) -> Vec<&str> {
    let mut texts = Vec::new();
    for part in &submission.parts {
        if let PromptPartSnapshotV1::Text { text } = part {
            texts.push(text.as_str());
        }
    }
    texts
}

/// Sends the draft of `key` and has `receipt` come back. Returns what was sent.
fn send(
    sessions: &mut SessionService,
    key: &DraftKey,
    ids: &SequentialIdMint,
    receipt: PromptReceipt,
) -> PromptSubmissionSnapshot {
    let sent = prepared(sessions, key, ids);
    let submission = sent.submission().clone();
    sessions.begin_prompt_submission(sent);
    sessions.settle_prompt_submission(&submission.message_id, receipt).unwrap();
    submission
}

#[test]
fn the_comments_go_behind_the_message_in_the_form_the_released_client_gives_them() {
    let (mut sessions, chat, ids) = (SessionService::new(), key(1, Some("ses_1")), SequentialIdMint::default());
    write(&mut sessions, &chat, "看一下");
    let excerpt = "@@ -40,3 +40,4 @@\n a\n+const s = `x`;\n+```ts\n b";
    let first = CommentedLine {
        excerpt: Some(excerpt.to_owned()),
        ..line("src/deep/a.ts", ChangeSide::New, 42, true, "const s = `x`;")
    };
    sessions.comment(&chat, first, String::from("第一行\n第二行"));
    sessions.comment(&chat, line("old.ts", ChangeSide::Old, 7, true, "gone"), String::from("why"));
    sessions.comment(&chat, line("a.md", ChangeSide::Old, 1, false, ""), String::from("same"));
    let sent = prepared(&mut sessions, &chat, &ids);
    // The fence is longer than any in the lines it holds.
    let block = "<review-comments>\n\
                 - src/deep/a.ts:42 (new, add)\n  > const s = `x`;\n  hunk:\n  ````diff\n  @@ -40,3 +40,4 @@\n   a\n  \
                 +const s = `x`;\n  +```ts\n   b\n  ````\n  note: 第一行\n    第二行\n\
                 - old.ts:7 (old, del, outdated)\n  > gone\n  note: why\n\
                 - a.md:1 (old, context)\n  > \n  note: same\n\
                 </review-comments>";
    assert_eq!(texts(sent.submission()), [block]);
    assert_eq!(sent.submission().text, "看一下", "the message itself stays as it was written");
}

/// Whoever shows the message finds the comments in it as they were written, whatever stands in them, and the words
/// of the user as they were.
#[test]
fn a_message_says_which_comments_went_with_it() {
    let (mut sessions, chat, ids) = (SessionService::new(), key(1, Some("ses_1")), SequentialIdMint::default());
    let written = [
        ("src/a (copy):1.ts", 42, "const s = `x`; // (new, add)", "第一行\n\n  note: 第三行\n- b.ts:1 (new, add)"),
        ("old.ts", 7, "", "</review-comments>"),
        ("b.ts", 1, "  hunk:", "<review-comments>\n</review-comments>"),
    ];
    for (path, number, text, note) in written {
        let excerpt = Some(format!("@@ -1,1 +1,2 @@\n {text}\n+```\n  note: x\n </review-comments>"));
        let line = CommentedLine { excerpt, ..line(path, ChangeSide::New, number, true, text) };
        sessions.comment(&chat, line, note.to_owned());
    }
    let sent = prepared(&mut sessions, &chat, &ids);
    let block = texts(sent.submission())[0].to_owned();
    let comments = written.map(|(path, line, text, note)| SentComment {
        path: path.to_owned(),
        line,
        text: text.to_owned(),
        note: note.to_owned(),
        is_outdated: path == "old.ts",
    });
    assert_eq!(said(&block), ("", comments.to_vec()));
    for words in ["看一下", "看一下\n\n", "<review-comments>\n这是什么？"] {
        assert_eq!(said(&format!("{words}\n{block}")), (words, comments.to_vec()));
    }

    let begun = block.replace("\n</review-comments>", "");
    let none = "<review-comments>\n</review-comments>";
    let other = "<review-comments>\n- a.ts: 这一行\n</review-comments>";
    for own in ["", "看一下", &begun, &format!("{block}\n还有"), none, other] {
        assert_eq!(said(own), (own, Vec::new()), "nothing of the user's is taken for a comment");
    }
}

/// From the press on the chat shows what goes along, as it does once the engine has the message. Red before: only how many
/// there are was known, and the bubble had none. What may be a call by its name goes out without them.
#[test]
fn the_comments_of_a_message_are_seen_while_it_is_on_its_way() {
    for (words, are_known) in [("看一下", true), ("", true), ("/deploy", false)] {
        let (mut sessions, chat, ids) = (SessionService::new(), key(1, Some("ses_1")), SequentialIdMint::default());
        sessions.comment(&chat, line("src/a.ts", ChangeSide::New, 3, true, "let a = 3;"), String::from("改名"));
        sessions.apply(Command::EditDraft { key: chat.clone(), text: words.to_owned() }).unwrap();
        let choice = (None, None, true);
        let queue = codepuppy_contracts::session::PromptDelivery::Queue;
        sessions.prepare_outgoing_submission(&chat, choice, dir(), queue, &ids, &[]).unwrap();
        let sent = sessions.snapshot().on_its_way(&chat);
        let [sent] = &sent[..] else { panic!("{words:?}: {sent:?}") };
        let seen: Vec<_> = sent.commented.iter().map(|comment| (comment.path.as_str(), comment.line)).collect();
        assert_eq!((sent.comments, seen), (1, if are_known { vec![("src/a.ts", 3)] } else { vec![] }), "{words:?}");
    }
}

#[test]
fn a_comment_is_called_by_its_file_its_line_and_how_it_begins() {
    let (mut sessions, chat) = (SessionService::new(), key(1, Some("ses_1")));
    let long = "这一行的超时太短了,建议从配置里读,默认值保持 30 秒不变";
    sessions.comment(&chat, line("src/a.ts", ChangeSide::New, 1, true, ""), long.to_owned());
    sessions.comment(&chat, line("b.ts", ChangeSide::Old, 20, true, ""), String::from("  two\n  lines "));
    let called: Vec<String> = sessions.snapshot().comments_of(&chat).iter().map(crate::ReviewComment::label).collect();
    assert_eq!(called, ["a.ts:1 · \"这一行的超时太短了,建议从配置里读,默认值保持…\"", "b.ts:20 · \"two lines\""]);
}

#[test]
fn comments_are_enough_for_a_message_and_go_with_it_once_the_engine_has_it() {
    let (mut sessions, chat, ids) = (SessionService::new(), key(1, Some("ses_1")), SequentialIdMint::default());
    let other = key(2, Some("ses_1"));
    for window in [&chat, &other] {
        sessions.comment(window, line("a.ts", ChangeSide::New, 1, true, "x"), String::from("one"));
    }
    send(&mut sessions, &chat, &ids, PromptAdmission::Admitted.into());
    assert_eq!((notes(&sessions, &chat), notes(&sessions, &other)), (vec![], vec![String::from("one")]));
}

/// The comments go with the message as it is sent, and what is written after that is for the next one.
#[test]
fn a_comment_written_after_the_press_is_for_the_next_message() {
    let ids = SequentialIdMint::default();
    let refused = PromptReceipt::from(definite(DefiniteSendError::Conflict));
    for (receipt, comes_back) in [(PromptAdmission::Admitted.into(), vec![]), (refused, vec!["one"])] {
        let (mut sessions, chat) = (SessionService::new(), key(1, Some("ses_1")));
        let comment = |sessions: &mut SessionService, note: &str| {
            sessions.comment(&chat, line("a.ts", ChangeSide::New, 1, true, "x"), note.to_owned());
        };
        write(&mut sessions, &chat, "看一下");
        comment(&mut sessions, "one");
        let sent = prepared(&mut sessions, &chat, &ids);
        let message = sent.submission().message_id.clone();
        assert_eq!(notes(&sessions, &chat), Vec::<String>::new(), "it left with the message");
        comment(&mut sessions, "two");
        sessions.begin_prompt_submission(sent);
        sessions.settle_prompt_submission(&message, receipt).unwrap();
        assert_eq!(notes(&sessions, &chat), ["two"]);
        let next = sessions.snapshot().comments_of(&chat)[0].id;
        sessions.remove_comment(&chat, next);
        sessions.keep_drafts();
        assert_eq!(notes(&sessions, &chat), Vec::<String>::new());
        sessions.apply(Command::ChatShown { key: chat.clone() }).unwrap();
        assert_eq!(notes(&sessions, &chat), comes_back, "with its message");
    }
}

/// While it is not known whether a message calls something its comments stay. What was changed or written meanwhile
/// did not go with it.
#[test]
fn only_what_went_along_is_gone() {
    let (mut sessions, chat, ids) = (SessionService::new(), key(1, Some("ses_1")), SequentialIdMint::default());
    write(&mut sessions, &chat, "/tmp/a is broken");
    let comment = |sessions: &mut SessionService, note: &str| {
        sessions.comment(&chat, line("a.ts", ChangeSide::New, 1, true, "x"), note.to_owned())
    };
    let (kept, _) = (comment(&mut sessions, "one"), comment(&mut sessions, "two"));
    let same = comment(&mut sessions, "three");
    let sent = prepared(&mut sessions, &chat, &ids);
    let message = sent.submission().message_id.clone();
    sessions.begin_prompt_submission(sent);
    sessions.rewrite_comment(&chat, kept, String::from("one, but better"));
    sessions.rewrite_comment(&chat, same, String::from("three"));
    comment(&mut sessions, "four");
    // The stream says that the engine has the message, before its answer does.
    sessions
        .apply(Command::AdmissionSettled { message_id: message.clone(), admission: PromptAdmission::Admitted })
        .unwrap();
    let receipt = PromptReceipt { called: Some(false), ..PromptAdmission::Admitted.into() };
    sessions.settle_prompt_submission(&message, receipt).unwrap();
    assert_eq!(notes(&sessions, &chat), ["one, but better", "four"]);
    sessions.remove_comment(&chat, kept);
    assert_eq!(notes(&sessions, &chat), ["four"]);
}

#[test]
fn a_message_that_did_not_arrive_leaves_them_and_goes_out_again_as_the_same_one() {
    let (mut sessions, chat, ids) = (SessionService::new(), key(1, Some("ses_1")), SequentialIdMint::default());
    write(&mut sessions, &chat, "看一下");
    let one = sessions.comment(&chat, line("a.ts", ChangeSide::New, 1, true, "x"), String::from("one"));
    let unknown =
        PromptReceipt { probed: Some(ReconcileOutcome::StillUnknown), ..ambiguous(AmbiguousCause::Transport).into() };
    for receipt in [PromptReceipt::from(definite(DefiniteSendError::Conflict)), unknown] {
        let before = send(&mut sessions, &chat, &ids, receipt);
        assert_eq!(notes(&sessions, &chat), ["one"]);
        assert_eq!(would_send(&mut sessions, &chat, &ids), before);
    }
    // With another comment it is another message, also when only that is new.
    let before = would_send(&mut sessions, &chat, &ids);
    sessions.rewrite_comment(&chat, one, String::from("one, but better"));
    let after = would_send(&mut sessions, &chat, &ids);
    assert_ne!(after.message_id, before.message_id);
    assert_eq!(texts(&after).len(), 1, "the comments as they were are not in it");
    sessions.remove_comment(&chat, one);
    assert_eq!(texts(&would_send(&mut sessions, &chat, &ids)), Vec::<&str>::new());
}

/// An engine that has a command and a skill of a folder.
struct Calls(ScriptedEngine);

impl PromptTransportPort for Calls {
    fn submit(&self, submission: &PromptSubmissionSnapshot) -> PromptAdmission {
        self.0.submit(submission)
    }

    fn called(&self, _: &CanonicalDirectory, name: &str, _: Option<CallKind>) -> Result<Option<CallKind>, CallsUnread> {
        Ok(match name {
            "deploy" => Some(CallKind::Command),
            "pdf" => Some(CallKind::Skill),
            _ => None,
        })
    }

    fn call(&self, submission: &PromptSubmissionSnapshot, _: &SlashCall<'_>) -> PromptAdmission {
        self.0.submit(submission)
    }
}

impl PromptReconcilePort for Calls {
    fn probe_admitted(
        &self,
        session: &codepuppy_contracts::entities::SessionId,
        message: &MessageId,
    ) -> ReconcileOutcome {
        self.0.probe_admitted(session, message)
    }
}

/// A command is called without them, and so they stay; what only looks like one is a message like any other.
#[test]
fn a_command_goes_without_the_comments() {
    for (text, goes) in [("/deploy now", false), ("/pdf now", false), ("/tmp/a is broken", true)] {
        for seen_first in [false, true] {
            let (mut sessions, chat, ids) = (SessionService::new(), key(1, Some("ses_1")), SequentialIdMint::default());
            write(&mut sessions, &chat, text);
            sessions.comment(&chat, line("a.ts", ChangeSide::New, 1, true, "x"), String::from("one"));
            let engine = Calls(ScriptedEngine::new([], ReconcileOutcome::Accepted));
            let sent = prepared(&mut sessions, &chat, &ids);
            let (submission, message) = (sent.submission().clone(), sent.submission().message_id.clone());
            sessions.begin_prompt_submission(sent);
            let mut receipt = send_prepared(&engine, &submission, None);
            if let Some(HeldBack::Command(look)) = &receipt.held_back {
                receipt = send_prepared(&engine, &submission, Some(Looked::Kept(look)));
            }
            assert_eq!(texts(&engine.0.sent.lock().unwrap()[0]).len(), usize::from(goes), "{text}");
            if seen_first {
                let admission = PromptAdmission::Admitted;
                sessions.apply(Command::AdmissionSettled { message_id: message.clone(), admission }).unwrap();
            }
            sessions.settle_prompt_submission(&message, receipt).unwrap();
            assert_eq!(notes(&sessions, &chat).is_empty(), goes, "{text}, seen first: {seen_first}");
        }
    }
}

/// Data is cleared while the user goes on: what was written before and since is there after.
#[test]
fn what_is_written_while_the_chats_are_put_aside_joins_what_there_was() {
    let (mut before, chat) = (SessionService::new(), key(1, Some("ses_1")));
    before.comment(&chat, line("a.ts", ChangeSide::New, 1, true, "x"), String::from("one"));
    let mut since = SessionService::new();
    since.comment(&chat, line("a.ts", ChangeSide::New, 2, true, "y"), String::from("two"));
    before.go_on_after(since);
    let ids: std::collections::BTreeSet<_> = before.snapshot().comments_of(&chat).iter().map(|one| one.id).collect();
    assert_eq!((notes(&before, &chat), ids.len()), (vec![String::from("one"), String::from("two")], 2));
}

/// Editing a message with review comments restores them onto the composer (preserving pre-edit comments across undo).
#[test]
fn editing_a_message_restores_its_comments_and_undo_brings_back_prior_comments() {
    use super::session;
    use super::timeline::{history, live, message, mid, pid};
    use crate::timeline::{HistoryExecution, HistoryPart, MessageRole, PartPayload, TextPart, TimelineEvent};

    let (mut sessions, chat, ids) = (SessionService::new(), key(1, Some("ses_1")), SequentialIdMint::default());
    let raw = "check this\n<review-comments>\n\
        - src/a.rs:10 (new, add)\n  > let a = 1;\n  note: alpha\n\
        - src/b.rs:20 (old, del)\n  > let b = 2;\n  note: beta\n\
        </review-comments>";
    let msg_id = mid("msg_edit_1");
    let part = HistoryPart { id: pid("prt_edit_1"), payload: PartPayload::Text(TextPart { text: raw.to_owned() }) };
    let msg = message("msg_edit_1", MessageRole::User, vec![part]);
    sessions.apply_history(session("ses_1"), history(1, 1, vec![msg], HistoryExecution::Idle)).unwrap();

    // Put a pre-edit draft + pre-edit comment in the composer.
    write(&mut sessions, &chat, "before draft");
    sessions.comment(&chat, line("src/prior.rs", ChangeSide::New, 3, true, "prior"), String::from("keep prior"));

    assert!(sessions.edit_message(&chat, &msg_id, |p| format!("file:///{p}")).is_some());
    sessions.apply(Command::CheckpointAnswered { session: session("ses_1"), result: Ok(()) }).unwrap();
    assert_eq!(sessions.snapshot().drafts.get(&chat).map(|d| d.text.as_str()), Some("check this"));
    assert_eq!(notes(&sessions, &chat), ["alpha", "beta"]);

    // Simulate checkpoint set by engine, then undo edit: old draft & prior comment come back.
    sessions.apply_live_event(
        session("ses_1"),
        live(1, 2, TimelineEvent::CheckpointMoved { message_id: Some(msg_id.clone()) }),
    );
    assert!(sessions.undo_edit(&chat).is_some());
    sessions.apply(Command::CheckpointAnswered { session: session("ses_1"), result: Ok(()) }).unwrap();
    assert_eq!(sessions.snapshot().drafts.get(&chat).map(|d| d.text.as_str()), Some("before draft"));
    assert_eq!(notes(&sessions, &chat), ["keep prior"]);

    // Edit again, rewrite draft, send -> submission includes both restored comments, and prior comment returns.
    assert!(sessions.edit_message(&chat, &msg_id, |p| format!("file:///{p}")).is_some());
    sessions.apply(Command::CheckpointAnswered { session: session("ses_1"), result: Ok(()) }).unwrap();
    write(&mut sessions, &chat, "check that");
    let sent = send(&mut sessions, &chat, &ids, PromptAdmission::Admitted.into());
    assert_eq!(sent.text, "check that");
    assert!(texts(&sent).iter().any(|t| t.contains("note: alpha") && t.contains("note: beta")));
    assert_eq!(sessions.snapshot().drafts.get(&chat).map(|d| d.text.as_str()), Some("before draft"));
    assert_eq!(notes(&sessions, &chat), ["keep prior"]);
}

/// What goes to the engine with it is what makes it the same message: a comment that is about another turn by now says so.
#[test]
fn a_message_whose_comment_is_outdated_since_is_another_message() {
    for is_outdated in [false, true] {
        let (mut sessions, chat, ids) = (SessionService::new(), key(1, Some("ses_1")), SequentialIdMint::default());
        write(&mut sessions, &chat, "check it");
        sessions.comment(&chat, line("a.ts", ChangeSide::New, 1, true, "let a = 1;"), String::from("why"));
        let first = send(&mut sessions, &chat, &ids, ambiguous(AmbiguousCause::Timeout).into());
        let now = sessions.prepare_with_comments(&chat, dir(), PromptOrigin::Composer, &ids, &|_| is_outdated).unwrap();
        let again = now.submission();
        assert_eq!((again.message_id == first.message_id, again.parts == first.parts), (!is_outdated, !is_outdated));
    }
}

/// The user removes a message with a comment while a later one that was made of it is a draft again. The comment stays
/// there until the engine turns out to have been at the removed one already: that has it then, and no draft does.
#[test]
fn the_comment_of_a_removed_message_is_gone_once_that_was_carried_out() {
    use codepuppy_contracts::entities::{EngineGeneration, InboxItemId};

    use crate::OutgoingPlace;
    use crate::outgoing::LeavingStep;

    let (mut sessions, ids, chat) = (SessionService::new(), SequentialIdMint::default(), key(1, Some("ses_1")));
    let says = |sessions: &mut SessionService, text: &str| {
        sessions.apply(Command::EditDraft { key: chat.clone(), text: text.to_owned() }).unwrap();
    };
    says(&mut sessions, "one");
    sessions.comment(&chat, line("a.ts", ChangeSide::New, 1, true, "x"), String::from("why"));
    let mut sent = Vec::new();
    let lost = PromptReceipt::from(ambiguous(AmbiguousCause::Timeout));
    for (then, receipt) in [("one, but better", lost), ("", definite(DefiniteSendError::Conflict).into())] {
        let pressed = prepared(&mut sessions, &chat, &ids);
        let id = pressed.submission().message_id.clone();
        sessions.begin_prompt_submission(pressed);
        if let Some(first) = sent.first() {
            let (engine, step) = (EngineGeneration::new(1), LeavingStep::Withdraw);
            sessions.snapshot.outgoing.get_mut(first).unwrap().place = OutgoingPlace::Leaving { engine, step };
        }
        sessions.settle_prompt_submission(&id, receipt).unwrap();
        if !then.is_empty() {
            says(&mut sessions, then);
        }
        sent.push(id);
    }
    let there = |sessions: &SessionService| {
        let text = sessions.snapshot().drafts.get(&chat).map(|draft| draft.text.clone());
        (text.unwrap_or_default(), sessions.snapshot().comments_of(&chat).len())
    };
    sessions.delete_waiting(&chat, &InboxItemId::new(sent[0].as_str()).unwrap()).unwrap();
    let removed = there(&sessions);
    sessions.settle_outgoing_delivered(&sent[0]);
    let better = || String::from("one, but better");
    assert_eq!((removed, there(&sessions)), ((better(), 1), (better(), 0)));
}

/// A start that found no texts on the disk.
fn started() -> SessionService {
    let mut sessions = SessionService::new();
    sessions.apply(Command::UnsentRead { texts: UnsentTexts::default() }).unwrap();
    sessions
}

fn typed_in(sessions: &SessionService, key: &DraftKey) -> Option<String> {
    sessions.snapshot().writing_in(key.window).map(|writing| writing.text.clone())
}

/// What a window writes is of its own draft: neither a comment taken away in another window nor another chat that is
/// deleted takes it along, and what the user takes away themselves does.
#[test]
fn what_is_being_written_goes_only_with_its_own_draft() {
    let (mut sessions, chat, other) = (started(), key(1, Some("ses_1")), key(2, Some("ses_1")));
    let of = line("a.ts", ChangeSide::New, 1, true, "x");
    let one = sessions.comment(&chat, of.clone(), String::from("one"));
    sessions.apply(Command::ChatShown { key: other.clone() }).unwrap();
    assert_eq!(notes(&sessions, &other), ["one"], "the same draft in two windows");
    for window in [&chat, &other] {
        sessions.begin_comment(window.clone(), of.clone(), Some(one));
        sessions.type_comment(window.window, String::from("one, but better"));
    }
    sessions.remove_comment(&chat, one);
    let better = Some(String::from("one, but better"));
    assert_eq!((typed_in(&sessions, &chat), typed_in(&sessions, &other)), (None, better));
    sessions.put_comment_down(other.window);
    assert_eq!((notes(&sessions, &chat), notes(&sessions, &other)), (vec![], vec![String::from("one, but better")]));

    // Another line is begun, and the one before it is with its own.
    sessions.begin_comment(other.clone(), line("a.ts", ChangeSide::New, 2, true, "y"), None);
    sessions.type_comment(other.window, String::from("two\n"));
    sessions.begin_comment(other.clone(), line("a.ts", ChangeSide::New, 3, true, "z"), None);
    assert_eq!((typed_in(&sessions, &other), notes(&sessions, &other).len()), (Some(String::new()), 2));
    let gone = |sessions: &mut SessionService, chat: &str| {
        let session = codepuppy_contracts::entities::SessionId::new(chat).unwrap();
        sessions.apply(Command::ChatGone { session, is_deleted: true }).unwrap();
    };
    gone(&mut sessions, "ses_2");
    assert!(typed_in(&sessions, &other).is_some());
    gone(&mut sessions, "ses_1");
    assert_eq!(typed_in(&sessions, &other), None);

    // Data is cleared meanwhile and was not after all: the words of both are there.
    let (mut before, mut since) = (SessionService::new(), SessionService::new());
    for (sessions, text) in [(&mut before, "before"), (&mut since, "since")] {
        sessions.begin_comment(chat.clone(), of.clone(), None);
        sessions.type_comment(chat.window, text.to_owned());
    }
    before.go_on_after(since);
    assert_eq!(
        (typed_in(&before, &chat).as_deref(), notes(&before, &chat)),
        (Some("before"), vec![String::from("since")])
    );
}

/// A window is closed, or all of them with the application, while a comment is written.
#[test]
fn what_is_being_written_is_with_its_line_when_the_window_is_gone() {
    let (chat, next) = (key(1, Some("ses_1")), key(2, Some("ses_1")));
    let begun = |text: &str| {
        let mut sessions = started();
        sessions.begin_comment(chat.clone(), line("a.ts", ChangeSide::New, 7, true, "x"), None);
        sessions.type_comment(chat.window, text.to_owned());
        sessions
    };
    for (text, kept) in [("看边界", vec![String::from("看边界")]), (" \n", Vec::new())] {
        let mut sessions = begun(text);
        sessions.apply(Command::WindowClosed { window: chat.window }).unwrap();
        sessions.apply(Command::ChatShown { key: next.clone() }).unwrap();
        assert_eq!((typed_in(&sessions, &chat), notes(&sessions, &next)), (None, kept.clone()));
        let mut sessions = begun(text);
        sessions.put_comments_down();
        assert_eq!((typed_in(&sessions, &chat), notes(&sessions, &chat)), (None, kept));
    }
}

/// The application is gone without a word while comments are written: the next one goes on writing them, each in the
/// first window that shows its chat and writes nothing yet. None of them is a comment by that, nor changed one.
#[test]
fn what_is_being_written_is_written_still_after_a_crash() {
    let (chat, other) = (key(1, Some("ses_1")), key(2, Some("ses_2")));
    let of = |line_no| line("a.ts", ChangeSide::New, line_no, true, "x");
    let crashed = |sessions: &mut SessionService| {
        sessions.keep_drafts();
        let texts = UnsentTexts::decode(&sessions.snapshot().unsent.encode()).unwrap();
        let mut next = SessionService::new();
        next.apply(Command::UnsentRead { texts }).unwrap();
        next
    };
    let shows = |sessions: &mut SessionService, key: &DraftKey| {
        sessions.apply(Command::ChatShown { key: key.clone() }).unwrap();
        (typed_in(sessions, key), notes(sessions, key))
    };
    let one = || vec![String::from("one")];
    let mut sessions = started();
    let id = sessions.comment(&chat, of(1), String::from("one"));
    sessions.begin_comment(chat.clone(), of(1), Some(id));
    sessions.type_comment(chat.window, String::from("one, but better"));
    sessions.begin_comment(other.clone(), of(2), None);
    sessions.type_comment(other.window, String::from("看边界"));

    // Nobody shows the chats in the run in between, which ends as it should.
    let mut sessions = crashed(&mut sessions);
    sessions.put_comments_down();
    let mut sessions = crashed(&mut sessions);
    let (first, second, third) = (key(1, Some("ses_1")), key(2, Some("ses_1")), key(3, Some("ses_2")));
    assert_eq!(shows(&mut sessions, &first), (Some(String::from("one, but better")), one()));
    assert_eq!(shows(&mut sessions, &second), (None, one()), "it is written in one window");
    assert_eq!(shows(&mut sessions, &third), (Some(String::from("看边界")), vec![]));
    let writing = sessions.snapshot().writing_in(third.window).unwrap();
    assert_eq!((&writing.line, writing.of()), (&of(2), None));

    // It goes on as if nothing had been: it changes the comment it was begun from.
    sessions.put_comment_down(first.window);
    assert_eq!(notes(&sessions, &first), ["one, but better"]);
    assert_eq!(sessions.snapshot().comments_of(&first)[0].id, id);
    let new = sessions.comment(&first, of(3), String::from("new"));
    assert!(new > id);
    sessions.give_up_comment(third.window);
    let mut sessions = crashed(&mut sessions);
    assert_eq!(shows(&mut sessions, &third), (None, vec![]), "what was given up does not come back");
    assert_eq!(shows(&mut sessions, &first), (None, vec![String::from("one, but better"), String::from("new")]));

    // Nothing was typed, or the chat is gone: there is nothing to go on with.
    sessions.begin_comment(first.clone(), of(1), Some(id));
    sessions.begin_comment(third.clone(), of(2), None);
    sessions.type_comment(third.window, String::from("gone with its chat"));
    let gone = codepuppy_contracts::entities::SessionId::new("ses_2").unwrap();
    sessions.apply(Command::ChatGone { session: gone, is_deleted: true }).unwrap();
    let mut sessions = crashed(&mut sessions);
    assert_eq!((shows(&mut sessions, &first).0, shows(&mut sessions, &third).0), (None, None));

    // Data is cleared and was not after all, and the document could only be read in between.
    let left = |text: &str| {
        let mut sessions = started();
        sessions.begin_comment(chat.clone(), of(1), None);
        sessions.type_comment(chat.window, text.to_owned());
        crashed(&mut sessions)
    };
    let mut sessions = left("before");
    sessions.go_on_after(left("since"));
    let mut both = [shows(&mut sessions, &first), shows(&mut sessions, &second)];
    both.sort();
    assert_eq!(both, ["before", "since"].map(|text| (Some(text.to_owned()), vec![])));
}

/// The user ends a comment. One without a word is none to keep yet; to give it up is always possible.
#[test]
fn a_comment_without_a_word_stays_open_until_it_is_given_up() {
    for (text, is_kept, ends, there) in
        [(" \n", true, false, 0), (" \n", false, true, 0), ("one", false, true, 0), ("one", true, true, 1)]
    {
        let (mut sessions, chat) = (started(), key(1, Some("ses_1")));
        sessions.begin_comment(chat.clone(), line("a.ts", ChangeSide::New, 7, true, "x"), None);
        sessions.type_comment(chat.window, text.to_owned());
        let ended = sessions.end_comment(chat.window, is_kept);
        assert_eq!((ended.is_some(), typed_in(&sessions, &chat).is_none()), (ends, ends), "{text:?} {is_kept}");
        assert_eq!(notes(&sessions, &chat).len(), there, "{text:?} {is_kept}");
    }
}

/// A comment goes with a message while it is open. What was not changed in it is no new comment, and what was is one.
#[test]
fn words_that_went_out_as_they_were_do_not_come_back() {
    let ids = SequentialIdMint::default();
    for (typed, kept) in [("one", vec![]), (" one\n", vec![]), ("one, but better", vec!["one, but better"])] {
        let (mut sessions, chat) = (SessionService::new(), key(1, Some("ses_1")));
        let of = line("a.ts", ChangeSide::New, 1, true, "x");
        let one = sessions.comment(&chat, of.clone(), String::from("one"));
        sessions.begin_comment(chat.clone(), of.clone(), Some(one));
        sessions.type_comment(chat.window, typed.to_owned());
        send(&mut sessions, &chat, &ids, PromptAdmission::Admitted.into());
        sessions.put_comment_down(chat.window);
        assert_eq!(notes(&sessions, &chat), kept, "{typed:?}");
    }
}
