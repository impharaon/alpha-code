//! The texts that were typed and not sent, over the end of the application.

use codepuppy_contracts::entities::WorkspaceId;
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::SequentialIdMint;
use codepuppy_contracts::primitives::AmbiguousCause;
use codepuppy_contracts::session::{DefiniteSendError, PromptAdmission};

use super::{ScriptedEngine, ambiguous, definite, dir, key, session};
use crate::composer::{CallKind, Mention, Mentioned, Picked, Then};
use crate::prompt::PromptOrigin;
use crate::service::{PromptReceipt, SessionService, SubmitOutcome};
use crate::{AttachmentRef, Command, DraftKey, ReconcileOutcome, UnsentTexts};

fn write(sessions: &mut SessionService, key: &DraftKey, text: &str) {
    sessions.apply(Command::EditDraft { key: key.clone(), text: text.to_owned() }).unwrap();
}

/// A run that begins with `texts` of the one before.
fn run_with(texts: UnsentTexts) -> SessionService {
    let mut sessions = SessionService::new();
    sessions.apply(Command::UnsentRead { texts }).unwrap();
    sessions
}

/// What the next run reads of what `sessions` keeps now.
fn kept(sessions: &SessionService) -> UnsentTexts {
    UnsentTexts::decode(&sessions.snapshot().unsent.encode())
}

/// The draft of `key` once its window shows the chat.
fn shown(sessions: &mut SessionService, key: &DraftKey) -> String {
    sessions.apply(Command::ChatShown { key: key.clone() }).unwrap();
    sessions.snapshot().drafts.get(key).map(|draft| draft.text.clone()).unwrap_or_default()
}

#[test]
fn a_text_is_there_again_the_first_time_its_chat_is_shown() {
    let mut before = run_with(UnsentTexts::default());
    write(&mut before, &key(1, Some("ses_1")), "半句话 🚀");
    write(&mut before, &key(1, None), "a new idea");
    write(&mut before, &key(1, Some("ses_2")), "gone");
    write(&mut before, &key(1, Some("ses_2")), "");
    // The end of a window is no end of what was typed in it.
    before.apply(Command::WindowClosed { window: key(1, None).window }).unwrap();

    let mut sessions = run_with(kept(&before));
    assert_eq!(shown(&mut sessions, &key(7, Some("ses_1"))), "半句话 🚀");
    assert_eq!(shown(&mut sessions, &key(8, Some("ses_1"))), "半句话 🚀", "every window has it");
    assert_eq!(shown(&mut sessions, &key(7, Some("ses_2"))), "");
    assert_eq!(shown(&mut sessions, &key(7, None)), "a new idea");
    assert_eq!(shown(&mut sessions, &key(8, None)), "", "one new chat has it, not all of them");
    // Taken away, it does not come back where the chat was shown before.
    write(&mut sessions, &key(8, Some("ses_1")), "");
    assert_eq!(shown(&mut sessions, &key(8, Some("ses_1"))), "");
    assert_eq!(kept(&sessions).of(Some(&session("ses_1"))), None, "the last window that typed has the say");
}

/// Shown before the texts of the last run were read, a chat has its own once they are; what was typed
/// meanwhile goes first, and nothing of the last run is lost for the chats that were not shown.
#[test]
fn what_is_typed_before_the_texts_are_read_goes_first() {
    let mut before = run_with(UnsentTexts::default());
    for (chat, text) in [(None, "a new idea"), (Some("ses_1"), "one"), (Some("ses_2"), "two")] {
        write(&mut before, &key(1, chat), text);
    }
    let mut sessions = SessionService::new();
    assert_eq!(shown(&mut sessions, &key(1, None)), "");
    assert_eq!(shown(&mut sessions, &key(2, Some("ses_1"))), "");
    write(&mut sessions, &key(2, Some("ses_1")), "newer");
    sessions.apply(Command::UnsentRead { texts: kept(&before) }).unwrap();
    assert_eq!(shown(&mut sessions, &key(1, None)), "a new idea");
    assert_eq!(shown(&mut sessions, &key(2, Some("ses_1"))), "newer");
    let next = kept(&sessions);
    assert_eq!((next.of(Some(&session("ses_1"))), next.of(Some(&session("ses_2")))), (Some("newer"), Some("two")));
}

/// A message on its way is no unsent text any more, and is one again when the engine did not take it or
/// nobody knows. What was typed after it stays one all along.
#[test]
fn only_what_is_not_on_its_way_is_kept() {
    let ids = SequentialIdMint::default();
    let chat = key(1, Some("ses_1"));
    let refused = PromptReceipt::from(definite(DefiniteSendError::Conflict));
    let unknown =
        PromptReceipt { probed: Some(ReconcileOutcome::StillUnknown), ..ambiguous(AmbiguousCause::Transport).into() };
    let admitted = PromptReceipt::from(PromptAdmission::Admitted);
    for (receipt, then) in [(refused, Some("said")), (unknown, Some("said")), (admitted, None)] {
        let mut sessions = run_with(UnsentTexts::default());
        write(&mut sessions, &chat, "said");
        let sent = sessions.prepare_prompt_submission(&chat, dir(), PromptOrigin::Composer, &ids).unwrap();
        let message = sent.submission().message_id.clone();
        assert_eq!(kept(&sessions).of(chat.session.as_ref()), Some("said"), "it waits and was not sent");
        sessions.begin_prompt_submission(sent.clone());
        assert_eq!(kept(&sessions).of(chat.session.as_ref()), None);
        sessions.settle_prompt_submission(&message, receipt).unwrap();
        assert_eq!(kept(&sessions).of(chat.session.as_ref()), then);

        // It never left.
        write(&mut sessions, &chat, "said again");
        let sent = sessions.prepare_prompt_submission(&chat, dir(), PromptOrigin::Composer, &ids).unwrap();
        let message = sent.submission().message_id.clone();
        sessions.begin_prompt_submission(sent);
        sessions.prompt_not_sent(&message);
        assert_eq!(kept(&sessions).of(chat.session.as_ref()), Some("said again"));
    }
    let mut sessions = run_with(UnsentTexts::default());
    write(&mut sessions, &chat, "said");
    let sent = sessions.prepare_prompt_submission(&chat, dir(), PromptOrigin::Composer, &ids).unwrap();
    let message = sent.submission().message_id.clone();
    sessions.begin_prompt_submission(sent);
    write(&mut sessions, &chat, "said and more");
    let admitted = PromptReceipt::from(PromptAdmission::Admitted);
    sessions.settle_prompt_submission(&message, admitted).unwrap();
    assert_eq!(kept(&sessions).of(chat.session.as_ref()), Some("said and more"));
}

/// Two windows write in the same chat. What becomes of a message of the one is no word about what was typed in the
/// other since, before it was sent as well as while it was on its way.
#[test]
fn what_becomes_of_a_message_ends_no_newer_text() {
    let ids = SequentialIdMint::default();
    let (first, second) = (key(1, Some("ses_1")), key(2, Some("ses_1")));
    let unknown =
        PromptReceipt { probed: Some(ReconcileOutcome::StillUnknown), ..ambiguous(AmbiguousCause::Transport).into() };
    let refused = PromptReceipt::from(definite(DefiniteSendError::Conflict));
    for (receipt, text) in [
        (PromptReceipt::from(PromptAdmission::Admitted), "newer"),
        (refused, "newer"),
        (unknown, "newer"),
        // The same words, and yet they are not what was sent.
        (PromptReceipt::from(PromptAdmission::Admitted), "said"),
    ] {
        for before_it_is_sent in [true, false] {
            let mut sessions = run_with(UnsentTexts::default());
            write(&mut sessions, &first, "said");
            if before_it_is_sent {
                write(&mut sessions, &second, text);
            }
            let sent = sessions.prepare_prompt_submission(&first, dir(), PromptOrigin::Composer, &ids).unwrap();
            let message = sent.submission().message_id.clone();
            sessions.begin_prompt_submission(sent);
            if !before_it_is_sent {
                write(&mut sessions, &second, text);
            }
            assert_eq!(kept(&sessions).of(first.session.as_ref()), Some(text), "{receipt:?}");
            sessions.settle_prompt_submission(&message, receipt.clone()).unwrap();
            assert_eq!(kept(&sessions).of(first.session.as_ref()), Some(text), "{receipt:?}");
            assert_eq!(sessions.snapshot().drafts[&second].text, text);
        }
    }

    // Every window has a new chat of its own, and one of them has the text of it on the disk.
    let mut sessions = run_with(UnsentTexts::default());
    write(&mut sessions, &key(1, None), "first");
    let sent = sessions.prepare_prompt_submission(&key(1, None), dir(), PromptOrigin::Composer, &ids).unwrap();
    let message = sent.submission().message_id.clone();
    sessions.begin_prompt_submission(sent);
    write(&mut sessions, &key(2, None), "another idea");
    sessions.settle_prompt_submission(&message, PromptAdmission::Admitted.into()).unwrap();
    assert_eq!(kept(&sessions).of(None), Some("another idea"));
}

/// The same words typed again where they were sent from, before they left as well as while they were on their way,
/// are another text: it stays in the draft and on the disk, and is a message of its own.
#[test]
fn the_same_words_typed_again_outlive_the_message_that_had_them() {
    let ids = SequentialIdMint::default();
    let prepare = |sessions: &mut SessionService, chat: &DraftKey| {
        sessions.prepare_prompt_submission(chat, dir(), PromptOrigin::Composer, &ids).unwrap()
    };
    let type_again = |sessions: &mut SessionService, chat: &DraftKey| {
        write(sessions, chat, "");
        write(sessions, chat, "go on");
    };
    for (slot, before_it_is_sent) in [(Some("ses_1"), true), (Some("ses_1"), false), (None, true), (None, false)] {
        let mut sessions = run_with(UnsentTexts::default());
        let chat = key(1, slot);
        write(&mut sessions, &chat, "go on");
        let sent = prepare(&mut sessions, &chat);
        let submission = sent.submission().clone();
        if before_it_is_sent {
            type_again(&mut sessions, &chat);
        }
        sessions.begin_prompt_submission(sent);
        if !before_it_is_sent {
            type_again(&mut sessions, &chat);
        }
        assert_eq!(kept(&sessions).of(chat.session.as_ref()), Some("go on"), "a restart now would lose it");
        let outcome = sessions.settle_prompt_submission(&submission.message_id, PromptAdmission::Admitted.into());
        assert!(matches!(outcome, Ok(SubmitOutcome::Admitted { .. })), "{outcome:?}");

        let chat = DraftKey { session: submission.session_id.clone(), ..chat };
        assert_eq!(sessions.snapshot().drafts[&chat].text, "go on");
        assert_eq!(kept(&sessions).of(chat.session.as_ref()), Some("go on"));
        let next = prepare(&mut sessions, &chat);
        let message = next.submission().message_id.clone();
        assert_ne!(message, submission.message_id);
        sessions.begin_prompt_submission(next);
        sessions.settle_prompt_submission(&message, PromptAdmission::Admitted.into()).unwrap();
        // Rule 1: `OutgoingRecord` remains persisted on disk until seen as a user message of the chat.
        assert_eq!((sessions.snapshot().drafts.get(&chat), kept(&sessions).of(chat.session.as_ref())), (None, None));
        assert!(kept(&sessions).has_outgoing(&message), "persisted until seen as user message");
        let chat_ses = chat.session.clone().unwrap();
        for (seq, id) in [(1, submission.message_id), (2, message)] {
            sessions.apply_live_event(
                chat_ses.clone(),
                crate::LiveEvent {
                    generation: codepuppy_contracts::entities::EngineGeneration::new(1),
                    seq: crate::timeline::EventSeq::new(seq),
                    event: crate::timeline::TimelineEvent::MessageStarted {
                        message_id: id,
                        role: crate::timeline::MessageRole::User,
                        turn_id: None,
                    },
                },
            );
        }
        assert_eq!((sessions.snapshot().drafts.get(&chat), &kept(&sessions)), (None, &UnsentTexts::default()));
    }
}

/// A text a window was given is the one that was typed: sent from there it does not come back.
#[test]
fn a_text_that_was_given_to_another_window_ends_as_it_is_sent_there() {
    let engine = ScriptedEngine::new([], ReconcileOutcome::Absent);
    let ids = SequentialIdMint::default();
    let mut sessions = run_with(UnsentTexts::default());
    let (first, second) = (key(1, Some("ses_1")), key(2, Some("ses_1")));
    write(&mut sessions, &first, "said");
    assert_eq!(shown(&mut sessions, &second), "said");
    sessions.submit_prompt(&second, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
    assert_eq!(kept(&sessions).of(first.session.as_ref()), None);
}

/// A deleted chat takes along what was typed in it, and what a window that still has it says later. One that was
/// put away keeps it.
#[test]
fn a_deleted_chat_keeps_no_text() {
    let mut sessions = run_with(UnsentTexts::default());
    let (first, second) = (key(1, Some("ses_1")), key(1, Some("ses_2")));
    write(&mut sessions, &first, "said to nobody");
    write(&mut sessions, &second, "half a thought");
    sessions.apply(Command::ChatGone { session: session("ses_1"), is_deleted: true }).unwrap();
    sessions.apply(Command::ChatGone { session: session("ses_2"), is_deleted: false }).unwrap();
    assert_eq!(kept(&sessions).of(first.session.as_ref()), None);
    write(&mut sessions, &first, "too late");
    let texts = kept(&sessions);
    assert_eq!((texts.of(first.session.as_ref()), texts.of(second.session.as_ref())), (None, Some("half a thought")));
}

/// The first message of a new chat takes nothing back into the next new one, and what is typed after it is
/// the chat's.
#[test]
fn a_new_chat_that_starts_takes_its_text_along() {
    let ids = SequentialIdMint::default();
    let engine = ScriptedEngine::new([PromptAdmission::Admitted], ReconcileOutcome::Absent);
    let slot = key(1, None);
    let mut sessions = run_with(UnsentTexts::default());
    write(&mut sessions, &slot, "first");
    let SubmitOutcome::Admitted { session_id: Some(first_ses), message_id: first_id } =
        sessions.submit_prompt(&slot, dir(), PromptOrigin::Composer, &engine, &ids).unwrap()
    else {
        panic!("expected admitted");
    };
    assert_eq!(sessions.snapshot().unsent.of(None), None);
    assert!(sessions.snapshot().unsent.has_outgoing(&first_id), "Rule 1: persisted until seen in chat");
    sessions.apply_live_event(
        first_ses,
        crate::LiveEvent {
            generation: codepuppy_contracts::entities::EngineGeneration::new(1),
            seq: crate::timeline::EventSeq::new(1),
            event: crate::timeline::TimelineEvent::MessageStarted {
                message_id: first_id,
                role: crate::timeline::MessageRole::User,
                turn_id: None,
            },
        },
    );
    assert_eq!(sessions.snapshot().unsent, UnsentTexts::default());

    write(&mut sessions, &slot, "second");
    let sent = sessions.prepare_prompt_submission(&slot, dir(), PromptOrigin::Composer, &ids).unwrap();
    let (message, started) = (sent.submission().message_id.clone(), sent.submission().session_id.clone());
    sessions.begin_prompt_submission(sent);
    write(&mut sessions, &slot, "and one more thing");
    assert_eq!(kept(&sessions).of(None), Some("and one more thing"));
    let admitted = PromptReceipt::from(PromptAdmission::Admitted);
    sessions.settle_prompt_submission(&message, admitted).unwrap();
    let next = kept(&sessions);
    assert_eq!((next.of(None), next.of(started.as_ref())), (None, Some("and one more thing")));
}

/// A new chat goes along to another folder with everything written in it; what is there already stays, and the
/// message that is on its way stays with the chat it starts.
#[test]
fn a_new_chat_takes_what_is_written_in_it_to_another_folder() {
    let mut sessions = SessionService::new();
    let apply = |sessions: &mut SessionService, command| {
        sessions.apply(command).unwrap();
    };
    let (from, to) = (key(1, None), DraftKey { workspace: WorkspaceId::new("ws_other").unwrap(), ..key(1, None) });
    let file = AttachmentRef { mime: String::new(), url: String::from("file:///a.mp4"), filename: None };
    apply(&mut sessions, Command::EditDraft { key: from.clone(), text: String::from("tidy up") });
    apply(&mut sessions, Command::SelectTier { key: from.clone(), tier: PermissionTier::ReadOnly });
    apply(&mut sessions, Command::AttachUnread { key: from.clone(), attachment: file.clone() });
    apply(&mut sessions, Command::NewChatMoved { from: from.clone(), to: to.clone() });
    let snapshot = sessions.snapshot();
    assert_eq!(snapshot.drafts.keys().collect::<Vec<_>>(), [&to]);
    assert_eq!((snapshot.drafts[&to].text.as_str(), snapshot.drafts[&to].attachments.len()), ("tidy up", 1));
    assert_eq!(
        (snapshot.tier(&to), snapshot.tier(&from)),
        (Some(PermissionTier::ReadOnly), Some(PermissionTier::default()))
    );
    assert_eq!(snapshot.unsent.of(None), Some("tidy up"));
    // The file was asked for where the chat was then.
    assert!(snapshot.media.is_reading(&to, &file.url));
    apply(&mut sessions, Command::AttachmentRead { key: from.clone(), url: file.url.clone(), content: None });
    assert!(!sessions.snapshot().media.is_reading(&to, &file.url));

    apply(&mut sessions, Command::EditDraft { key: from.clone(), text: String::from("another") });
    apply(&mut sessions, Command::NewChatMoved { from: from.clone(), to: to.clone() });
    let texts = |sessions: &SessionService| [&from, &to].map(|key| sessions.snapshot().drafts[key].text.clone());
    assert_eq!(texts(&sessions), ["another", "tidy up"]);
}

/// A new chat whose text was taken out again has nothing of its own, whatever that text mentioned.
#[test]
fn a_new_chat_moves_to_where_a_text_was_taken_out_again() {
    let mut sessions = SessionService::new();
    let (from, to) = (key(1, None), DraftKey { workspace: WorkspaceId::new("ws_other").unwrap(), ..key(1, None) });
    let of = Mentioned::Subagent { name: String::from("general") };
    let mention = Some(Mention { written: String::from("@general"), of });
    let picked = Picked { text: String::from("@general "), mention, then: Then::Type };
    sessions.apply(Command::PickOffer { key: to.clone(), picked }).unwrap();
    write(&mut sessions, &to, "");
    write(&mut sessions, &from, "tidy up");
    sessions.apply(Command::NewChatMoved { from, to: to.clone() }).unwrap();
    assert_eq!(sessions.snapshot().drafts[&to].text, "tidy up");
}

/// A file that comes or goes is no word typed: what another window typed in the chat stays its text.
#[test]
fn a_file_changes_no_kept_text() {
    let mut sessions = run_with(UnsentTexts::default());
    write(&mut sessions, &key(1, Some("ses_1")), "one");
    let attachment = AttachmentRef { mime: "text/csv".into(), url: "file:///a.csv".into(), filename: None };
    sessions.apply(Command::AttachToDraft { key: key(2, Some("ses_1")), attachment, content: None }).unwrap();
    assert_eq!(kept(&sessions).of(Some(&session("ses_1"))), Some("one"));
}

/// What a text mentions is of the text: whoever finds it again sends it along.
#[test]
fn a_text_that_is_there_again_still_mentions_what_was_picked_for_it() {
    let mut before = run_with(UnsentTexts::default());
    let chat = key(1, Some("ses_1"));
    let file = |name: &str| Mention {
        written: format!("@{name}"),
        of: Mentioned::File { url: format!("file:///work/{name}"), name: name.to_owned() },
    };
    for (text, name) in [("see @a.md ", "a.md"), ("see @a.md and @b.md ", "b.md")] {
        let picked = Picked { text: text.to_owned(), mention: Some(file(name)), then: Then::Type };
        before.apply(Command::PickOffer { key: chat.clone(), picked }).unwrap();
    }
    write(&mut before, &chat, "see @b.md ");
    let mut sessions = run_with(kept(&before));
    for window in [7, 8] {
        let chat = key(window, Some("ses_1"));
        assert_eq!(shown(&mut sessions, &chat), "see @b.md ");
        assert_eq!(sessions.snapshot().drafts[&chat].mentions, [file("b.md")]);
    }
    // So does what it calls, of which there may be another one of the name.
    let called = Mention { written: String::from("/review"), of: Mentioned::Called { kind: CallKind::Command } };
    let picked = Picked { text: String::from("/review "), mention: Some(called.clone()), then: Then::Type };
    before.apply(Command::PickOffer { key: chat.clone(), picked }).unwrap();
    write(&mut before, &chat, "/review the plan");
    let mut sessions = run_with(kept(&before));
    assert_eq!(shown(&mut sessions, &chat), "/review the plan");
    assert_eq!(sessions.snapshot().drafts[&chat].mentions, [called]);
}

#[test]
fn a_document_that_cannot_be_read_keeps_nothing() {
    for damaged in [
        &b""[..],
        b"[]",
        b"{\"v\":3,\"newChat\":",
        b"{\"v\":2,\"newChat\":{\"text\":\"x\"}}",
        b"{\"v\":4,\"newChat\":{\"text\":\"x\"}}",
        b"{\"v\":3,\"newChat\":3}",
    ] {
        assert_eq!(UnsentTexts::decode(damaged), UnsentTexts::default());
    }
    let read =
        UnsentTexts::decode(br#"{"v":3,"newChat":{"text":"x"},"chats":{"ses_1":{"text":""},"ses_2":{"text":"y"}}}"#);
    assert_eq!((read.of(None), read.of(Some(&session("ses_1")))), (Some("x"), None));
    assert_eq!(UnsentTexts::decode(&read.encode()), read);
}
