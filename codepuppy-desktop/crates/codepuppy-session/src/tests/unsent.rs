//! The texts that were typed and not sent, over the end of the application.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{EngineGeneration, InboxItemId, MessageId, PartId, WorkspaceId};
use codepuppy_contracts::models::{ModelId, ModelKey, ModelSource, ProviderId, ReasoningVariantId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::{IdMintPort, SequentialIdMint, TimestampedIdMint};
use codepuppy_contracts::primitives::{AmbiguousCause, Sha256Digest};
use codepuppy_contracts::session::{ChangeSide, CommentedLine, DefiniteSendError, PromptAdmission};
use serde_json::{Value, json};

use super::{ScriptedEngine, ambiguous, definite, dir, key, session};
use crate::composer::{CallKind, Mention, Mentioned, Picked, Then};
use crate::prompt::PromptOrigin;
use crate::service::{PromptReceipt, SessionService, SubmitOutcome};
use crate::timeline::{
    EventSeq, HistoryCheckpoint, HistoryExecution, HistoryMessage, HistoryPart, HistorySnapshot, MessageFacts,
    MessageRole, PartPayload, TextPart,
};
use crate::{
    AttachmentRef, Command, DraftKey, FileVersion, LastPress, ModelPick, OutgoingPlace, OutgoingRecord, OutgoingStep,
    OutgoingWish, Press, QueuedProbe, ReconcileOutcome, UnsentTexts,
};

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
    UnsentTexts::decode(&sessions.snapshot().unsent.encode()).unwrap()
}

/// Whether there is no draft and no message in `texts`: only that something was sent once.
fn keeps_nothing(texts: &UnsentTexts) -> bool {
    let document: Value = serde_json::from_slice(&texts.encode()).unwrap();
    document.as_object().unwrap().keys().all(|key| ["v", "pressed"].contains(&key.as_str()))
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
    // Taken away, it does not come back where the chat was shown before, and the other window has it still.
    write(&mut sessions, &key(8, Some("ses_1")), "");
    assert_eq!(shown(&mut sessions, &key(8, Some("ses_1"))), "");
    assert_eq!(kept(&sessions).of(Some(&session("ses_1"))), Some("半句话 🚀"), "one window shows it");
    write(&mut sessions, &key(7, Some("ses_1")), "");
    assert_eq!(shown(&mut sessions, &key(7, Some("ses_1"))), "");
    assert_eq!(kept(&sessions).of(Some(&session("ses_1"))), None, "none has it any more");
}

/// A new chat begins as the settings say, and one that exists as its last message does. What was only chosen, with
/// nothing written, is of its window and ends with it: neither the next run nor another window has it. What was chosen
/// for words stays with them.
#[test]
fn what_is_only_chosen_ends_with_its_window() {
    let model = ModelKey {
        source: ModelSource::Platform,
        provider_id: ProviderId::new("codepuppy").unwrap(),
        model_id: ModelId::new("large").unwrap(),
    };
    let chosen = |sessions: &SessionService, key: &DraftKey| {
        let snapshot = sessions.snapshot();
        (snapshot.chosen_tiers.get(key).copied(), snapshot.picked_models.contains_key(key))
    };
    let (all, nothing) = ((Some(PermissionTier::ReadOnly), true), (None, false));
    for (chat, text, stays) in [
        (None, "", nothing),
        (None, "a new idea", all),
        // Written and taken away again.
        (None, "\0", nothing),
        (Some("ses_1"), "", nothing),
        (Some("ses_1"), "a new idea", all),
        (Some("ses_1"), "\0", nothing),
    ] {
        let (mut before, first) = (run_with(UnsentTexts::default()), key(1, chat));
        shown(&mut before, &first);
        before.apply(Command::SelectTier { key: first.clone(), tier: PermissionTier::ReadOnly }).unwrap();
        let pick = ModelPick { model: model.clone(), variant: None };
        before.apply(Command::PickModel { key: first.clone(), pick }).unwrap();
        write(&mut before, &first, text);
        let text = text.trim_matches('\0');
        write(&mut before, &first, text);
        before.keep_drafts();
        assert_eq!(chosen(&before, &first), all, "in its own window it counts");

        let mut next = run_with(kept(&before));
        assert_eq!((shown(&mut next, &key(7, chat)).as_str(), chosen(&next, &key(7, chat))), (text, stays));
        before.apply(Command::WindowClosed { window: first.window }).unwrap();
        assert_eq!((shown(&mut before, &key(8, chat)).as_str(), chosen(&before, &key(8, chat))), (text, stays));
    }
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

/// What an earlier run kept could not be read as this one began. It comes later, beneath what another run kept since and
/// what was typed by then, and a chat that was shown without its text has it.
#[test]
fn what_could_not_be_read_at_first_is_there_as_soon_as_it_is() {
    let wrote = |texts: &[(Option<&str>, &str)]| {
        let mut before = run_with(UnsentTexts::default());
        texts.iter().for_each(|(chat, text)| write(&mut before, &key(1, *chat), text));
        kept(&before)
    };
    let older = wrote(&[(None, "the first idea"), (Some("ses_1"), "half a thought"), (Some("ses_2"), "older")]);
    let newer = wrote(&[(None, "the second idea"), (Some("ses_2"), "newer")]);

    let mut sessions = run_with(newer);
    assert_eq!(shown(&mut sessions, &key(1, Some("ses_1"))), "");
    assert_eq!(shown(&mut sessions, &key(2, Some("ses_2"))), "newer");
    assert_eq!(shown(&mut sessions, &key(3, None)), "the second idea");
    write(&mut sessions, &key(4, Some("ses_3")), "typed now");
    sessions.apply(Command::UnsentRead { texts: older }).unwrap();
    assert_eq!(shown(&mut sessions, &key(1, Some("ses_1"))), "half a thought");
    assert_eq!(shown(&mut sessions, &key(2, Some("ses_2"))), "newer");
    assert_eq!(shown(&mut sessions, &key(3, None)), "the second idea");
    assert_eq!(shown(&mut sessions, &key(4, Some("ses_3"))), "typed now");
    assert_eq!(shown(&mut sessions, &key(5, None)), "the first idea");

    // Both runs had a first window, and those are two.
    let mut sessions = run_with(wrote(&[(None, "the second idea")]));
    sessions.apply(Command::UnsentRead { texts: wrote(&[(None, "the first idea")]) }).unwrap();
    let document: Value = serde_json::from_slice(&sessions.snapshot().unsent.encode()).unwrap();
    let windows = document["drafts"].as_object().unwrap().values().map(|draft| draft["key"]["window"].to_string());
    assert_eq!(windows.collect::<BTreeSet<_>>().len(), 2);
    assert_eq!([6, 7].map(|window| shown(&mut sessions, &key(window, None))), ["the second idea", "the first idea"]);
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
        assert_eq!(kept(&sessions).of(chat.session.as_ref()), None, "it is a message and no draft");
        let mut next = run_with(kept(&sessions));
        next.finish_outgoing_return_to_draft(&message);
        assert_eq!(shown(&mut next, &chat), "said", "it waits and was not sent");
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
        assert_eq!((sessions.snapshot().drafts.get(&chat), keeps_nothing(&kept(&sessions))), (None, true));
    }
}

/// Two windows show one draft with all there is of it. One of them goes on with it, in whatever part, and the other one
/// is left as it is: a restart gives both back, each as it was.
#[test]
fn a_draft_of_two_windows_that_is_changed_in_one_of_them_is_two_drafts() {
    let (first, second) = (key(1, Some("ses_1")), key(2, Some("ses_1")));
    let of = |sessions: &SessionService, key: &DraftKey| {
        let snapshot = sessions.snapshot();
        let draft = snapshot.drafts.get(key).cloned().unwrap_or_default();
        (draft.text, draft.attachments.len(), format!("{:?}", snapshot.chosen_tiers.get(key)))
    };
    type Change = fn(&mut SessionService, &DraftKey);
    let changes: [(&str, Change); 4] = [
        ("its words", |sessions, key| write(sessions, key, "B")),
        ("its picture", |sessions, key| {
            let url = String::from("file:///a.png");
            sessions.apply(Command::RemoveDraftAttachment { key: key.clone(), url }).unwrap();
        }),
        ("its tier", |sessions, key| {
            sessions.apply(Command::SelectTier { key: key.clone(), tier: PermissionTier::ReadOnly }).unwrap();
        }),
        ("all of it", |sessions, key| {
            sessions.apply(Command::SetDraftAttachments { key: key.clone(), attachments: Vec::new() }).unwrap();
            write(sessions, key, "");
        }),
    ];
    for (what, change) in changes {
        for changed in [&first, &second] {
            let mut sessions = run_with(UnsentTexts::default());
            write(&mut sessions, &first, "A");
            let attachment = AttachmentRef { mime: "image/png".into(), url: "file:///a.png".into(), filename: None };
            sessions.apply(Command::AttachToDraft { key: first.clone(), attachment, content: None }).unwrap();
            assert_eq!(shown(&mut sessions, &second), "A");
            assert_eq!(of(&sessions, &first), of(&sessions, &second));
            change(&mut sessions, changed);
            let mut had = [of(&sessions, &first), of(&sessions, &second)];
            assert_ne!(had[0], had[1], "{what}");
            let mut next = run_with(kept(&sessions));
            for window in [&first, &second] {
                next.apply(Command::ChatShown { key: window.clone() }).unwrap();
            }
            let mut has = [of(&next, &first), of(&next, &second)];
            had.sort();
            has.sort();
            if what == "all of it" {
                // One draft is left, which both windows are given.
                had[0] = had[1].clone();
            }
            assert_eq!(has, had, "{what}");
        }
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
    // It was one draft, and that is a message now: it is not there to be sent once more.
    assert_eq!(sessions.snapshot().drafts.get(&first), None);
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

    // Neither is a message kept that comes back there. In a chat that is only put away it is.
    for (is_deleted, left) in [(true, None), (false, Some("said"))] {
        let (mut sessions, chat, ids) =
            (run_with(UnsentTexts::default()), key(1, Some("ses_1")), SequentialIdMint::default());
        write(&mut sessions, &chat, "said");
        let sent = sessions.prepare_prompt_submission(&chat, dir(), PromptOrigin::Composer, &ids).unwrap();
        sessions.apply(Command::WindowClosed { window: chat.window }).unwrap();
        sessions.apply(Command::ChatGone { session: session("ses_1"), is_deleted }).unwrap();
        sessions.finish_outgoing_return_to_draft(&sent.submission().message_id);
        sessions.keep_drafts();
        assert_eq!(kept(&sessions).of(chat.session.as_ref()), left, "deleted: {is_deleted}");
    }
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
    assert!(keeps_nothing(&sessions.snapshot().unsent));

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
fn a_document_that_cannot_be_read_is_none_and_not_one_that_keeps_nothing() {
    for damaged in [
        &b""[..],
        b"[]",
        b"{\"v\":4,\"drafts\":",
        b"{\"v\":3,\"newChat\":{\"text\":\"x\"}}",
        b"{\"v\":8,\"drafts\":{}}",
        b"{\"v\":4,\"drafts\":{\"1\":{\"text\":\"x\"}}}",
    ] {
        assert_eq!(UnsentTexts::decode(damaged), None);
    }
    let read = UnsentTexts::decode(
        br#"{"v":10,"pressed":3,"drafts":{
            "1":{"revision":1,"key":{"window":1,"workspace":"ws_1"},"typed":2,"text":"x"},
            "3":{"revision":1,"key":{"window":1,"workspace":"ws_1","session":"ses_1"},"typed":4,"text":""}}}"#,
    )
    .unwrap();
    assert_eq!((read.of(None), read.of(Some(&session("ses_1")))), (Some("x"), None));
    assert_eq!(UnsentTexts::decode(&read.encode()).unwrap(), read);
}

// ── a restart after every act ───────────────────────────────────────────────────────────────

/// What a user does with two windows on one chat, and what becomes of what was sent there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    /// The same words every time.
    Write(u64),
    WriteMore(u64),
    Clear(u64),
    Attach(u64),
    Detach(u64),
    Note(u64),
    Rewrite(u64),
    Choose(u64, PermissionTier),
    Pick(u64, &'static str),
    WorkAs(u64),
    Send(u64),
    /// The first message that is set aside goes out as it was sent, or away.
    SendAside(u64),
    TakeAway(u64),
    /// The message that waits is handed to an engine.
    HandOver,
    Admit,
    Refuse,
    NobodyKnows,
    /// The message that waits is not sent after all.
    TakeBack,
    /// The engine of this run is asked for a message of the one before.
    Ask(QueuedProbe),
    /// The first message on its way is not wanted any more, is taken back with all of the chat, or is to go now.
    Delete,
    Stop,
    Now,
    /// The engine lets go of the one the user does not want there any more.
    LetsGo,
    /// An old message of the chat is edited, and the chat goes on from its end again.
    GoBack(u64),
    UndoEdit(u64),
    Close(u64),
    Open(u64),
    /// The next run goes on with what this one kept.
    Restart,
    /// So it does, and the clock was turned back meanwhile: what is sent from then on has a lower id.
    RestartEarlier,
}

const FULL: PermissionTier = PermissionTier::FullUnsandboxed;
const READ: PermissionTier = PermissionTier::ReadOnly;
const ACTS: [Act; 35] = [
    Act::SendAside(1),
    Act::TakeAway(1),
    Act::Write(1),
    Act::Write(2),
    Act::WriteMore(1),
    Act::WriteMore(2),
    Act::Clear(1),
    Act::Clear(2),
    Act::Attach(1),
    Act::Attach(2),
    Act::Detach(1),
    Act::Detach(2),
    Act::Note(1),
    Act::Rewrite(1),
    Act::Choose(1, FULL),
    Act::Choose(1, READ),
    Act::Choose(2, FULL),
    Act::Pick(1, "deepseek"),
    Act::Pick(1, "openai"),
    Act::WorkAs(1),
    Act::Send(1),
    Act::Send(2),
    Act::HandOver,
    Act::Admit,
    Act::Refuse,
    Act::NobodyKnows,
    Act::TakeBack,
    Act::Ask(QueuedProbe::Absent),
    Act::Ask(QueuedProbe::Delivered),
    Act::Close(1),
    Act::Close(2),
    Act::Open(1),
    Act::Open(2),
    Act::Restart,
    Act::RestartEarlier,
];

/// What the user can do about what waits and about what was said, with what makes a difference to it.
const ACTS_ON_WHAT_WAITS: [Act; 19] = [
    Act::Delete,
    Act::Stop,
    Act::Now,
    Act::LetsGo,
    Act::GoBack(1),
    Act::UndoEdit(1),
    Act::GoBack(2),
    Act::Write(1),
    Act::WriteMore(1),
    Act::Clear(1),
    Act::Attach(1),
    Act::Send(1),
    Act::SendAside(1),
    Act::HandOver,
    Act::Admit,
    Act::NobodyKnows,
    Act::Close(2),
    Act::Open(2),
    Act::Restart,
];

/// What the engine has of what was said in the chat before all of this.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Talk {
    Said,
    /// The chat is taken back to it.
    Back,
    /// Something else was said in its place since.
    Gone,
}

/// The message the chat of [`Desk::with_talk`] can be taken back to.
const SAID: &str = "monday then";

/// One draft or message, part by part.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Said {
    text: String,
    files: Vec<String>,
    notes: Vec<String>,
    agent: Option<String>,
    tier: Option<String>,
    model: Option<String>,
    /// The messages that came back into it.
    back: Vec<String>,
}

impl Said {
    fn has_content(&self) -> bool {
        !(self.text.is_empty() && self.files.is_empty() && self.notes.is_empty())
    }

    fn content(&self) -> (String, Vec<String>, Vec<String>) {
        (self.text.clone(), self.files.clone(), self.notes.clone())
    }
}

/// All there is: every draft and every message on its way, each once.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct There {
    drafts: Vec<Said>,
    messages: Vec<(MessageId, Said)>,
}

impl There {
    /// Whether `next`, the run after it, has the same. What was only chosen is of a window of this one.
    fn is_kept_in(&self, next: &Self) -> bool {
        let drafts = self.drafts.iter().filter(|said| said.has_content());
        self.messages == next.messages && drafts.eq(&next.drafts)
    }

    fn contents(&self) -> Vec<(String, Vec<String>, Vec<String>)> {
        let messages = self.messages.iter().map(|(_, said)| said);
        let all = self.drafts.iter().chain(messages).filter(|said| said.has_content());
        let mut all: Vec<_> = all.map(Said::content).collect();
        all.sort();
        all
    }
}

/// Two windows on one chat. What a user sees in them says what there is: the test knows by itself which window only
/// shows what is another one's.
#[derive(Clone, Debug)]
struct Desk {
    sessions: SessionService,
    /// The messages in the order send was pressed.
    pressed: Vec<MessageId>,
    is_turned_back: bool,
    chat: Option<&'static str>,
    /// The windows that are open, by what they are called here. One that is opened again is another one.
    open: BTreeMap<u64, u64>,
    windows: u64,
    /// Both windows show one draft, which nobody changed since the second one was given it.
    is_shared: bool,
    /// Something was said in the chat before all of this.
    talk: Option<Talk>,
}

impl Desk {
    fn new(chat: Option<&'static str>) -> Self {
        let sessions = run_with(UnsentTexts::default());
        let (pressed, open) = (Vec::new(), BTreeMap::new());
        let mut desk =
            Self { sessions, pressed, is_turned_back: false, chat, open, windows: 0, is_shared: false, talk: None };
        [1, 2].into_iter().for_each(|window| desk.opens(window));
        desk
    }

    /// The same in a chat in which [`SAID`] was said.
    fn with_talk() -> Self {
        let mut desk = Self { talk: Some(Talk::Said), ..Self::new(Some("ses_1")) };
        desk.reads();
        desk
    }

    /// The history of the chat is read, as the engine has it.
    fn reads(&mut self) {
        let Some(talk) = self.talk else { return };
        let said = MessageId::new("msg_0").unwrap();
        let text = TextPart { text: SAID.to_owned() };
        let part = HistoryPart { id: PartId::new("prt_0").unwrap(), payload: PartPayload::Text(text) };
        let message = HistoryMessage {
            id: said.clone(),
            role: MessageRole::User,
            turn_id: None,
            facts: MessageFacts::default(),
            parts: vec![part],
        };
        let snapshot = HistorySnapshot {
            generation: EngineGeneration::new(1),
            seq: EventSeq::new(1),
            messages: [message].into_iter().filter(|_| talk != Talk::Gone).collect(),
            execution: HistoryExecution::Idle,
            inbox: Vec::new(),
            checkpoint: Some(if talk == Talk::Back { HistoryCheckpoint::Before(said) } else { HistoryCheckpoint::End }),
            last_agent: None,
            last_model: None,
        };
        self.sessions.apply(Command::ApplyHistory { session: session("ses_1"), snapshot }).unwrap();
    }

    /// What was in the composer of `window` as the edit there began.
    fn put_by(&self, window: u64) -> Option<Said> {
        let snapshot = self.sessions.snapshot();
        let before = snapshot.unsent.before(snapshot.aside.get(&key(*self.open.get(&window)?, self.chat))?);
        let before = before.cloned().unwrap_or_default();
        Some(Said {
            text: before.draft.text,
            files: before.draft.attachments.into_iter().map(|file| file.url).collect(),
            notes: before.comments.into_iter().map(|comment| comment.note).collect(),
            ..Said::default()
        })
    }

    fn key(&self, window: u64) -> DraftKey {
        key(self.open[&window], self.chat)
    }

    fn opens(&mut self, window: u64) {
        self.windows += 1;
        self.open.insert(window, self.windows);
        let left = self.left().len();
        self.sessions.apply(Command::ChatShown { key: self.key(window) }).unwrap();
        let has_any = self.draft(window).has_content() || self.put_by(window).is_some();
        self.is_shared = has_any && self.left().len() == left && self.open.len() == 2;
    }

    /// The next run with what is kept now, with as many windows on the chat as there are now.
    fn restarted(&self) -> Self {
        let sessions = run_with(kept(&self.sessions));
        let mut next = Self { sessions, open: BTreeMap::new(), windows: 0, is_shared: false, ..self.clone() };
        next.reads();
        self.open.keys().for_each(|window| next.opens(*window));
        next
    }

    /// What stands in the composer of `window`, with what is chosen there.
    fn draft(&self, window: u64) -> Said {
        let (snapshot, key) = (self.sessions.snapshot(), self.key(window));
        let draft = snapshot.drafts.get(&key).cloned().unwrap_or_default();
        let back = self.sessions.back_in(&key).into_iter();
        let mut said = Said {
            text: draft.text,
            files: draft.attachments.into_iter().map(|file| file.url).collect(),
            notes: snapshot.comments_of(&key).iter().map(|comment| comment.note.clone()).collect(),
            agent: draft.agent,
            tier: snapshot.chosen_tiers.get(&key).map(|tier| said(&json!(tier))),
            model: snapshot.picked_models.get(&key).map(|pick| said(&json!(pick))),
            back: back.map(|repeated| repeated.message.as_str().to_owned()).collect(),
        };
        // With nothing left of them they are not in it any more.
        if !said.has_content() {
            said.back.clear();
        }
        said
    }

    /// Whether one draft alone says `said` on the disk.
    fn is_kept_once(&self, said: &Said) -> bool {
        let kept: Value = serde_json::from_slice(&self.sessions.snapshot().unsent.encode()).unwrap();
        let count = |of: &Value| of.as_array().map_or(0, Vec::len);
        let is_it = |draft: &&Value| {
            draft["text"].as_str().unwrap_or_default() == said.text
                && (count(&draft["attachments"]), count(&draft["comments"])) == (said.files.len(), said.notes.len())
        };
        kept["drafts"].as_object().into_iter().flatten().map(|(_, draft)| draft).filter(is_it).count() == 1
    }

    /// The drafts no open window shows, as the disk has them.
    fn left(&self) -> Vec<Said> {
        let kept: Value = serde_json::from_slice(&self.sessions.snapshot().unsent.encode()).unwrap();
        let all = || kept["drafts"].as_object().into_iter().flatten();
        let edited_over = |id: &String| {
            all().find(|(_, draft)| {
                draft["beforeEdit"]["before"].as_u64().is_some_and(|before| id.parse() == Ok(before))
            })
        };
        let is_open = |draft: &&Value| self.open.values().any(|window| draft["key"]["window"] == json!(window));
        let list = |of: &Value, name: &str| -> Vec<String> {
            of.as_array().into_iter().flatten().map(|of| said(&of[name])).collect()
        };
        let chosen = |of: &Value| (!of.is_null()).then(|| said(of));
        let is_left = |(id, draft): &(&String, &Value)| {
            // One that made room for an edit is where that is.
            let draft = edited_over(id).filter(|_| draft["isBeneath"] == json!(true)).map_or(*draft, |(_, edit)| edit);
            !draft["waits"].is_null() || draft["isLeft"] == json!(true) || !is_open(&draft)
        };
        let left = all().filter(is_left).map(|(_, draft)| {
            let back = list(&draft["back"], "message");
            // What came back was sent with its tier. What is chosen for a message after it counts instead.
            let is_last = |id: &String| {
                let since = self.pressed.iter().skip_while(|sent| sent.as_str() != id).skip(1);
                let snapshot = self.sessions.snapshot();
                since.into_iter().all(|sent| !snapshot.outgoing.contains_key(sent) && !snapshot.is_admitted(sent))
            };
            let is_chosen = draft["waits"].is_null() || back.last().is_none_or(is_last);
            // What goes on being chosen is what is chosen in the edit.
            if draft["isBeneath"] == json!(true) {
                return Said {
                    text: said(&draft["text"]),
                    files: list(&draft["attachments"], "url"),
                    notes: list(&draft["comments"], "note"),
                    ..Said::default()
                };
            }
            // Once the chat is at its end again, the words of the edited message are there.
            let is_over =
                !draft["beforeEdit"].is_null() && self.talk == Some(Talk::Said) && draft["text"] == json!(SAID);
            Said {
                text: if is_over { String::new() } else { said(&draft["text"]) },
                files: list(&draft["attachments"], "url"),
                notes: list(&draft["comments"], "note"),
                agent: chosen(&draft["agent"]),
                tier: chosen(&draft["tier"]).filter(|_| is_chosen),
                model: chosen(&draft["pick"]).filter(|_| is_chosen),
                back,
            }
        });
        left.collect()
    }

    fn there(&self) -> There {
        let once = |is_same: bool| self.open.keys().copied().filter(move |window| !(is_same && *window == 2));
        let is_same = self.is_shared && self.draft(1) == self.draft(2);
        let mut drafts: Vec<Said> = once(is_same).map(|window| self.draft(window)).collect();
        drafts.append(&mut self.left());
        let is_same = self.is_shared && self.put_by(1) == self.put_by(2);
        // One window can have the draft another one had before the edit there.
        let is_one = |said: &Said| {
            self.is_kept_once(said) && self.open.keys().any(|of| self.draft(*of).content() == said.content())
        };
        let before = once(is_same).filter_map(|window| self.put_by(window)).filter(|said| !is_one(said));
        drafts.extend(before.collect::<Vec<_>>());
        drafts.retain(|said| *said != Said::default());
        drafts.sort();
        // The same is chosen in both for whatever is written next, and nothing is: that is no more than once.
        drafts.dedup_by(|one, other| one == other && !one.has_content());
        let sent = self.sessions.snapshot().outgoing.iter().filter(|(_, sent)| !sent.is_in_draft());
        // One that was taken away is nowhere for the user, though the engine may still have to be asked for it.
        let sent = sent.filter(|(_, sent)| sent.wish != OutgoingWish::Drop);
        let messages = sent.map(|(id, sent)| {
            let said = Said {
                text: sent.confirmed.text.clone(),
                files: sent.confirmed.attachments.iter().map(|file| file.url.clone()).collect(),
                notes: sent.comments.taken().iter().map(|comment| comment.note.clone()).collect(),
                agent: sent.confirmed.agent.clone(),
                tier: sent.submission.tier.map(|tier| said(&json!(tier))),
                model: sent.submission.model.as_ref().map(|model| said(&json!(model))),
                back: Vec::new(),
            };
            (id.clone(), said)
        });
        There { drafts, messages: messages.collect() }
    }

    fn message(&self, is_it: impl Fn(&OutgoingRecord) -> bool) -> Option<MessageId> {
        self.sessions.snapshot().outgoing.iter().find(|(_, sent)| is_it(sent)).map(|(id, _)| id.clone())
    }

    /// Does `act`; `None` when there is nothing to do it to.
    fn after(&self, act: Act) -> Option<Self> {
        let mut next = self.clone();
        let before = self.open.keys().map(|window| (*window, self.draft(*window))).collect::<Vec<_>>();
        if !next.does(act) {
            return None;
        }
        // As the host does before it writes.
        next.sessions.keep_drafts();
        let is_changed = |(window, was): &&(u64, Said)| next.open.contains_key(window) && next.draft(*window) != *was;
        let changed: Vec<u64> = before.iter().filter(is_changed).map(|(window, _)| *window).collect();
        // What a stop takes back comes into the draft like what comes back by itself.
        let is_heard = matches!(
            act,
            Act::HandOver | Act::Admit | Act::Refuse | Act::NobodyKnows | Act::TakeBack | Act::Stop | Act::Ask(_)
        );
        if is_heard || matches!(act, Act::Restart | Act::RestartEarlier | Act::Open(_) | Act::UndoEdit(_)) {
            // Nobody went on with anything.
        } else if changed.len() == 1 {
            // The other one goes on showing what it did, which is a draft of its own from then on.
            next.is_shared = false;
        }
        Some(next)
    }

    fn does(&mut self, act: Act) -> bool {
        match act {
            Act::Write(window)
            | Act::WriteMore(window)
            | Act::Clear(window)
            | Act::Attach(window)
            | Act::Detach(window)
            | Act::Note(window)
            | Act::Rewrite(window)
            | Act::Choose(window, _)
            | Act::Pick(window, _)
            | Act::WorkAs(window)
            | Act::Send(window)
            | Act::SendAside(window)
            | Act::TakeAway(window)
            | Act::GoBack(window)
            | Act::UndoEdit(window)
            | Act::Close(window) => self.open.contains_key(&window) && self.does_in(window, act),
            Act::Open(window) if !self.open.contains_key(&window) => {
                self.opens(window);
                true
            }
            Act::Open(_) => false,
            Act::Restart => {
                *self = self.restarted();
                true
            }
            Act::RestartEarlier if self.is_turned_back => false,
            Act::RestartEarlier => {
                *self = Self { is_turned_back: true, ..self.restarted() };
                true
            }
            _ => self.becomes_of_it(act),
        }
    }

    /// What the user does in `window`.
    fn does_in(&mut self, window: u64, act: Act) -> bool {
        let (key, now) = (self.key(window), self.draft(window));
        let edit = |text: &str| Command::EditDraft { key: key.clone(), text: text.to_owned() };
        let file = AttachmentRef { mime: "text/csv".into(), url: "file:///a.csv".into(), filename: None };
        let sessions = &mut self.sessions;
        let command = match act {
            Act::Write(_) if now.text.is_empty() => edit("go on"),
            Act::WriteMore(_) if now.text == "go on" => Command::AppendToDraft { key, typed: ", then".into() },
            Act::Clear(_) if !now.text.is_empty() => edit(""),
            Act::Attach(_) if now.files.is_empty() => {
                Command::AttachToDraft { key, attachment: file, content: Some(Sha256Digest::hash_bytes(b"a")) }
            }
            Act::Detach(_) if !now.files.is_empty() => Command::RemoveDraftAttachment { key, url: file.url },
            Act::Note(_) if now.notes.is_empty() => {
                let line = CommentedLine {
                    path: "src/a.rs".into(),
                    side: ChangeSide::New,
                    line: 7,
                    is_changed: true,
                    text: "let a = 1;".into(),
                    excerpt: None,
                    turn: MessageId::new("msg_0").unwrap(),
                    patch: Sha256Digest::hash_bytes(b"patch"),
                };
                sessions.comment(&key, line, "why".into());
                return true;
            }
            Act::Rewrite(_) if now.notes == ["why"] => {
                let id = sessions.snapshot().comments_of(&key)[0].id;
                sessions.rewrite_comment(&key, id, "say why".into());
                return true;
            }
            Act::Choose(_, tier) if now.tier != Some(said(&json!(tier))) => Command::SelectTier { key, tier },
            Act::Pick(_, name) if !now.model.as_ref().is_some_and(|model| model.contains(name)) => {
                let (provider_id, model_id) = (ProviderId::new(name).unwrap(), ModelId::new("large").unwrap());
                let model = ModelKey { source: ModelSource::Byok, provider_id, model_id };
                let variant = Some(ReasoningVariantId::new("high").unwrap());
                Command::PickModel { key, pick: ModelPick { model, variant } }
            }
            Act::WorkAs(_) if now.agent.is_none() => Command::SetDraftAgent { key, agent: Some("reviewer".into()) },
            Act::Send(_) if now.has_content() && self.pressed.len() < 2 => {
                let pick = sessions.snapshot().picked_models.get(&key).cloned();
                let (model, variant) =
                    (pick.as_ref().map(|pick| pick.model.engine_ref()), pick.and_then(|pick| pick.variant));
                sessions.apply(Command::SetDraftModel { key: key.clone(), model, variant }).unwrap();
                self.presses_send(&key);
                return true;
            }
            Act::SendAside(_) if self.pressed.len() < 2 => {
                let Some(item) = sessions.snapshot().waiting_in(&key).first().cloned() else { return false };
                sessions.lift(&key, &item, None).unwrap();
                self.presses_send(&key);
                self.sessions.lower();
                return true;
            }
            Act::TakeAway(_) => {
                let Some(item) = sessions.snapshot().waiting_in(&key).first().cloned() else { return false };
                return sessions.withdraw_aside(&key, &item);
            }
            // One edit at a time: what was said in it would be gone with the next one.
            Act::GoBack(_) if self.talk == Some(Talk::Said) => {
                let said = MessageId::new("msg_0").unwrap();
                if sessions.edit_message(&key, &said, str::to_owned).is_none() {
                    return false;
                }
                self.talk = Some(Talk::Back);
                self.is_shared = false;
                sessions.apply(Command::CheckpointAnswered { session: session("ses_1"), result: Ok(()) }).unwrap();
                self.reads();
                return true;
            }
            Act::UndoEdit(_) if self.talk == Some(Talk::Back) => {
                let is_edit = self.open.keys().any(|window| self.put_by(*window).is_some());
                if self.sessions.undo_edit(&key).is_none() {
                    return false;
                }
                self.talk = Some(Talk::Said);
                self.sessions.apply(Command::CheckpointAnswered { session: session("ses_1"), result: Ok(()) }).unwrap();
                self.reads();
                // What they had before is one draft still, unless something was written since.
                if is_edit {
                    let is_one = |shown: Said| shown == self.draft(2) && self.is_kept_once(&shown);
                    self.is_shared = self.open.len() == 2 && is_one(self.draft(1));
                }
                return true;
            }
            Act::Close(_) => {
                self.open.remove(&window);
                self.is_shared = false;
                Command::WindowClosed { window: key.window }
            }
            _ => return false,
        };
        sessions.apply(command).unwrap();
        true
    }

    fn presses_send(&mut self, key: &DraftKey) {
        let ids = TimestampedIdMint::new(if self.is_turned_back { 1 } else { 2 }, 1);
        // One takes no more than this: its own, that of its chat and those of what it says.
        (0..self.pressed.len() * 4).for_each(|_| drop(ids.mint_message_id()));
        let sent = self.sessions.prepare_prompt_submission(key, dir(), PromptOrigin::Composer, &ids).unwrap();
        let id = sent.submission().message_id.clone();
        self.pressed.retain(|sent| *sent != id);
        self.pressed.push(id);
    }

    /// The tier a window that is opened now on the chat goes on in.
    fn tier_elsewhere(&self) -> Option<PermissionTier> {
        let mut next = self.clone();
        next.opens(9);
        next.sessions.snapshot().tier(&next.key(9))
    }

    /// What becomes of a message.
    fn becomes_of_it(&mut self, act: Act) -> bool {
        let is_going = |sent: &OutgoingRecord| matches!(sent.place, OutgoingPlace::Going { .. }) && !sent.from_restart;
        let is_wanted = |sent: &OutgoingRecord| sent.wish == OutgoingWish::None && !sent.is_in_draft();
        let is_unwanted = |sent: &OutgoingRecord| {
            let is_there = matches!(sent.place, OutgoingPlace::There { .. });
            is_there && matches!(sent.wish, OutgoingWish::Drop | OutgoingWish::BackToDraft)
        };
        let id = match act {
            Act::HandOver | Act::TakeBack => self.message(|sent| sent.place.is_here()),
            // The chat is new for as long as no engine said that it has it, and none can be asked for it.
            Act::Ask(_) | Act::Admit if self.chat.is_none() => None,
            Act::Ask(_) => self.message(|sent| sent.from_restart && !sent.place.is_here()),
            Act::Delete | Act::Now | Act::Stop => self.message(is_wanted),
            Act::LetsGo => self.message(is_unwanted),
            _ => self.message(is_going),
        };
        let Some(id) = id else { return false };
        let unknown = || PromptReceipt {
            probed: Some(ReconcileOutcome::StillUnknown),
            ..ambiguous(AmbiguousCause::Transport).into()
        };
        let receipt = match act {
            Act::HandOver => {
                let sent = self.sessions.snapshot().outgoing[&id].to_prepared();
                self.sessions.begin_prompt_submission(sent);
                return true;
            }
            Act::TakeBack => {
                self.sessions.finish_outgoing_return_to_draft(&id);
                return true;
            }
            Act::Delete | Act::Now => {
                let (key, item) = (self.key(*self.open.keys().next().unwrap()), InboxItemId::new(id.as_str()).unwrap());
                if act == Act::Now {
                    self.sessions.wants_now(&item, None);
                } else {
                    self.sessions.delete_waiting(&key, &item).unwrap();
                    if self.sessions.snapshot().outgoing.get(&id).is_some_and(|sent| sent.place.is_here()) {
                        self.sessions.begin_outgoing_step(&OutgoingStep::DropLocal { id });
                    }
                }
                return true;
            }
            Act::Stop => {
                return !self.sessions.stop_waiting_in(&self.key(*self.open.keys().next().unwrap())).is_empty();
            }
            Act::LetsGo => {
                let engine = self.sessions.snapshot().outgoing[&id].place.engine().unwrap();
                let (session, item) = (session("ses_1"), InboxItemId::new(id.as_str()).unwrap());
                let withdraw = OutgoingStep::Withdraw { id: id.clone(), engine, session: session.clone(), item };
                self.sessions.begin_outgoing_step(&withdraw);
                self.sessions.settle_outgoing_withdraw(&id, engine, Ok(()), 0);
                self.sessions.begin_outgoing_step(&OutgoingStep::Ask { id: id.clone(), engine, session });
                self.sessions.settle_outgoing_ask(&id, engine, QueuedProbe::Absent, false, 0);
                return true;
            }
            Act::Ask(found) => {
                let chat = session(self.chat.unwrap());
                let engine = EngineGeneration::new(1);
                self.sessions.begin_outgoing_step(&OutgoingStep::Ask { id: id.clone(), engine, session: chat });
                self.sessions.settle_outgoing_ask(&id, EngineGeneration::new(1), found, false, 0);
                return true;
            }
            Act::Admit => PromptReceipt::from(PromptAdmission::Admitted),
            Act::Refuse => definite(DefiniteSendError::Conflict).into(),
            _ => unknown(),
        };
        self.sessions.settle_prompt_submission(&id, receipt).unwrap();
        // What is said next stands in the place of what the chat was taken back to.
        if act == Act::Admit && self.talk == Some(Talk::Back) {
            self.talk = Some(Talk::Gone);
            self.reads();
        }
        true
    }

    /// What tells this desk from another one that goes on differently.
    fn state(&self) -> String {
        let snapshot = self.sessions.snapshot();
        let drafts: Vec<_> = self.open.keys().map(|window| (window, self.draft(*window))).collect();
        let sent: Vec<_> = snapshot.outgoing.iter().map(|(id, sent)| (id, sent.place, sent.from_restart)).collect();
        let known: Vec<_> = snapshot.submissions.iter().map(|(id, sent)| (id, sent.state)).collect();
        let (left, admitted) = (self.left(), &snapshot.admitted);
        let wishes: Vec<_> = snapshot.outgoing.values().map(|sent| sent.wish).collect();
        let put_by: Vec<_> = self.open.keys().map(|window| self.put_by(*window)).collect();
        let own = (self.is_shared, self.is_turned_back, &self.pressed, self.talk, wishes, put_by);
        format!("{drafts:?}{left:?}{sent:?}{known:?}{admitted:?}{own:?}{:?}", self.chat)
    }
}

fn said(value: &Value) -> String {
    value.as_str().map_or_else(|| value.to_string(), str::to_owned)
}

/// What is in `all` and not in `of`, each as often as it is there.
fn without<T: PartialEq + Clone>(all: &[T], of: &[T]) -> Vec<T> {
    let mut left = all.to_vec();
    for one in of {
        left.iter().position(|had| had == one).map(|at| left.remove(at));
    }
    left
}

/// What `of` says of each of `all`, in their order.
fn of_each<'a, T: Sync, R: Send>(all: &'a [T], of: impl Fn(&'a T) -> R + Sync) -> Vec<R> {
    std::thread::scope(|scope| {
        let parts = all.chunks(all.len().div_ceil(4).max(1));
        let parts: Vec<_> = parts.map(|part| scope.spawn(|| part.iter().map(&of).collect::<Vec<_>>())).collect();
        parts.into_iter().flat_map(|part| part.join().unwrap()).collect()
    })
}

/// The rule of all of this: what a restart gives back is what was there, and so does the next one.
fn check_restart(after: &Desk) -> Result<(), String> {
    let next = after.restarted();
    let (was, is) = (after.there(), next.there());
    // No page shows a new chat before an engine says that it has it: its message is a draft in the next run.
    if !(was.is_kept_in(&is) || after.chat.is_none() && was.contents() == is.contents()) {
        return Err(format!("a restart after it\n  was {was:?}\n  is  {is:?}"));
    }
    let once_more = next.restarted();
    let there = |desk: &Desk, there: &There| (there.contents(), there.messages.clone(), desk.tier_elsewhere());
    let (is, once_more) = (there(&next, &is), there(&once_more, &once_more.there()));
    if is != once_more {
        return Err(format!("a second restart after it\n  was {is:?}\n  is  {once_more:?}"));
    }
    Ok(())
}

/// And what comes back or goes out is there afterwards as it was.
fn check(before: &Desk, act: Act, after: &Desk) -> Result<(), String> {
    let (had, has) = (before.there().contents(), after.there().contents());
    let (gone, new) = (without(&had, &has), without(&has, &had));
    let snapshot = before.sessions.snapshot();
    let asked = before.message(|sent| sent.from_restart && !sent.place.is_here());
    let is_asked = |gone: &(String, Vec<String>, Vec<String>)| {
        asked.as_ref().is_some_and(|asked| snapshot.outgoing[asked].confirmed.text == gone.0)
    };
    if let (Act::Ask(found), Some(asked)) = (act, &asked) {
        // The answer is heard, and says what becomes of this very message.
        let of = |back: &String| back == asked.as_str();
        let is_in_a_draft = after.open.keys().map(|window| after.draft(*window)).chain(after.left());
        let is_in_a_draft = is_in_a_draft.into_iter().any(|said| said.back.iter().any(of));
        let (sent, snapshot) = (&snapshot.outgoing[asked], after.sessions.snapshot());
        let (has_it, goes_on) =
            (snapshot.is_admitted(asked), snapshot.outgoing.get(asked).is_some_and(|sent| !sent.place.is_here()));
        let is_as_said = match found {
            QueuedProbe::Delivered => has_it && !is_in_a_draft,
            // One that was taken away is in none.
            _ if sent.wish == OutgoingWish::Drop => !has_it && !goes_on && !is_in_a_draft,
            // One that had come back already may have been made another text since.
            _ => !has_it && !goes_on && (is_in_a_draft || sent.is_in_draft()),
        };
        if !is_as_said {
            return Err(format!("{asked} is {found:?}: engine {has_it}, goes on {goes_on}, draft {is_in_a_draft}"));
        }
    }
    // Whatever such a message says is in the chat already.
    let is_said = |gone: &(String, Vec<String>, Vec<String>)| {
        let repeats = |sent: &OutgoingRecord| sent.repeats.iter().any(|before| snapshot.is_admitted(&before.message));
        snapshot.outgoing.values().any(|sent| sent.confirmed.text == gone.0 && repeats(sent))
    };
    // What is chosen in one of the windows that show a draft is chosen there: the other one has it as it was, with what
    // was there before an edit.
    let is_one = before.is_shared && before.draft(1) == before.draft(2) && !after.is_shared;
    let shared = is_one.then(|| [Some(before.draft(1)), before.put_by(1)]).into_iter().flatten().flatten();
    let shared: Vec<_> = shared.map(|said| said.content()).collect();
    let is_shared = |new: &(String, Vec<String>, Vec<String>)| shared.contains(new);
    // What the user removed or sent leaves the composer empty, and what is set aside goes past it.
    let is_untouched = match act {
        Act::Clear(window) => after.draft(window).text.is_empty(),
        Act::Send(window) => !after.draft(window).has_content(),
        Act::SendAside(_) | Act::TakeAway(_) => {
            let tier = |desk: &Desk| desk.sessions.snapshot().tier(&desk.key(1)).unwrap_or_default();
            let mut windows = before.open.keys();
            windows.all(|window| before.draft(*window).content() == after.draft(*window).content())
                && tier(before) == tier(after)
        }
        _ => true,
    };
    if !is_untouched {
        return Err(format!("the composer\n  was {:?}\n  is  {:?}", before.there(), after.there()));
    }
    let is_kept = match act {
        Act::TakeAway(_) | Act::Delete => gone.len() == 1 && new.is_empty(),
        Act::GoBack(_) => {
            let edited = new.iter().position(|new| new.0 == SAID);
            let mut others = new.iter().enumerate().filter(|(place, _)| Some(*place) != edited);
            gone.is_empty() && edited.is_some() && others.all(|(_, new)| is_shared(new))
        }
        // The words of the message go. Whatever was written since stands with what was there before. Where nothing was,
        // the next run takes them for typed, and they stay.
        Act::UndoEdit(window) => {
            let is_in = |was: &(String, Vec<String>, Vec<String>)| {
                was.0 == SAID
                    || has.iter().any(|now| now.0.contains(&was.0) && was.1.iter().all(|file| now.1.contains(file)))
            };
            gone.iter().all(is_in) && (before.put_by(window).is_none() || !after.draft(window).text.contains(SAID))
        }
        // It is there: its words go, wherever nobody changed them. What was attached or noted behind them stays.
        Act::Ask(QueuedProbe::Delivered) => {
            let is_rest = |new: &(String, Vec<String>, Vec<String>)| {
                new.0.is_empty() && gone.iter().any(|gone| (&gone.1, &gone.2) == (&new.1, &new.2))
            };
            gone.iter().all(is_asked) && new.len() <= gone.len() && new.iter().all(is_rest)
        }
        Act::Write(window)
        | Act::WriteMore(window)
        | Act::Clear(window)
        | Act::Attach(window)
        | Act::Detach(window)
        | Act::Note(window)
        | Act::Rewrite(window) => gone.is_empty() || gone == [before.draft(window).content()],
        _ => gone.iter().all(is_said) && new.iter().all(is_shared),
    };
    is_kept.then_some(()).ok_or_else(|| format!("what was there before it\n  was {had:?}\n  is  {has:?}"))
}

/// What an audit found gone, doubled or alive again after a restart, act by act.
#[test]
fn a_restart_gives_back_what_was_there() {
    let found = [
        ("a tier that was taken back", vec![Act::Choose(1, FULL), Act::Write(1), Act::Choose(1, READ)]),
        (
            "a picture and a comment that were changed",
            vec![Act::Attach(1), Act::Note(1), Act::Write(1), Act::Detach(1), Act::Rewrite(1)],
        ),
        (
            "the draft of another window",
            vec![Act::Write(1), Act::Send(1), Act::HandOver, Act::NobodyKnows, Act::Write(2), Act::WriteMore(2)],
        ),
        ("a draft behind a message that waits", vec![Act::Write(1), Act::Send(1), Act::Write(1), Act::WriteMore(1)]),
        (
            "a draft with the words of a message",
            vec![Act::Write(1), Act::Send(1), Act::HandOver, Act::Admit, Act::Write(1)],
        ),
    ];
    let mut wrong = Vec::new();
    for (name, acts) in found {
        let mut desk = Desk::new(Some("ses_1"));
        for act in acts {
            let next = desk.after(act).unwrap_or_else(|| panic!("{name}: {act:?}"));
            let checked = check_restart(&next).and_then(|()| check(&desk, act, &next));
            wrong.extend(checked.err().map(|why| format!("{name}: {act:?}: {why}")));
            desk = next;
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The same with all the user can do about what waits and about what was said.
#[test]
fn a_restart_gives_back_what_was_there_whatever_became_of_what_waits() {
    let (go_on, more, send) = (Act::Write(1), Act::WriteMore(1), Act::Send(1));
    let begins = [
        vec![],
        vec![go_on, Act::Attach(1), send, go_on, more],
        vec![go_on, send, Act::HandOver, Act::Admit, go_on],
        vec![go_on, more, Act::GoBack(1)],
        vec![go_on, send, Act::HandOver, Act::Admit, Act::GoBack(1)],
    ];
    let begins = begins.into_iter().map(|acts| (Desk::with_talk(), acts)).collect();
    let (states, asides) = walk(begins, &ACTS_ON_WHAT_WAITS, 3);
    assert!(states > 200 && asides > 0, "it went through too little: {states}, {asides}");
}

/// The same after every act of every order of acts, from nothing and from where most is under way.
#[test]
fn a_restart_gives_back_what_was_there_whatever_was_done() {
    let (go_on, more, send) = (Act::Write(1), Act::WriteMore(1), Act::Send(1));
    let begins = [
        vec![],
        // A message with everything waits.
        vec![go_on, Act::Attach(1), Act::Note(1), Act::Choose(1, FULL), Act::Pick(1, "deepseek"), send],
        // One came back and waits behind what was written since.
        vec![Act::Choose(1, FULL), go_on, send, Act::Choose(1, READ), go_on, more, Act::TakeBack],
        // Nobody knows of one, which is in the composer or behind what was written since.
        vec![go_on, send, Act::HandOver, Act::NobodyKnows],
        vec![go_on, send, Act::HandOver, go_on, more, Act::NobodyKnows],
        // An earlier run handed one over, and the other window has a draft.
        vec![go_on, send, Act::HandOver, Act::Attach(2), Act::Restart],
    ];
    // What was sent last, with the lower id, counts.
    let last = [Act::HandOver, Act::Admit, Act::RestartEarlier, Act::Choose(1, READ), go_on, send, Act::HandOver];
    let last = [Act::Choose(1, FULL), go_on, send].into_iter().chain(last).chain([Act::NobodyKnows]);
    let in_a_chat = begins.into_iter().chain([last.collect()]).map(|acts| (Desk::new(Some("ses_1")), acts));
    // The first message of a new chat is under way, or nobody knows of it.
    let new = [vec![go_on, send, Act::HandOver], vec![go_on, send, Act::HandOver, Act::NobodyKnows]];
    // With 4 it takes far longer than ten seconds.
    let (states, asides) = walk(in_a_chat.chain(new.map(|acts| (Desk::new(None), acts))).collect(), &ACTS, 3);
    assert!(states > 500 && asides > 20, "it went through too little: {states}, {asides}");
}

/// Does each of `can` after each other, `depth` times, from each of `begins`, and checks each and a restart after it.
/// Returns how many states it went through, and how many of them had a message aside.
fn walk(begins: Vec<(Desk, Vec<Act>)>, can: &[Act], depth: usize) -> (usize, usize) {
    let (mut seen, mut steps, mut asides, mut wrong) = (BTreeSet::new(), 0, 0, BTreeMap::new());
    let mut restarted = BTreeSet::new();
    let mut now: Vec<(Vec<Act>, Desk)> = Vec::new();
    let mut later = Vec::new();
    for (begin, acts) in begins {
        let desk = acts.iter().fold(begin, |desk, act| desk.after(*act).unwrap_or_else(|| panic!("{acts:?}: {act:?}")));
        seen.insert(desk.state());
        // Where another run or a new chat is part of it already, two more acts are enough.
        let is_far = desk.chat.is_none() || desk.is_turned_back;
        (if is_far { &mut later } else { &mut now }).push((acts, desk));
    }
    for step in 1..=depth {
        let mut next = if step == 1 { std::mem::take(&mut later) } else { Vec::new() };
        let done = of_each(&now, |(acts, desk)| {
            let all = can.iter().copied().filter_map(|act| Some((act, desk.after(act)?)));
            all.map(|(act, after)| (acts, act, check(desk, act, &after), after.state(), after)).collect::<Vec<_>>()
        });
        let done: Vec<_> = done.into_iter().flatten().collect();
        steps += done.len();
        // Whichever way led there, a restart is the same.
        let is_new = |(.., state, after): &&(_, _, _, String, Desk)| {
            restarted.insert((state.clone(), after.sessions.snapshot().unsent.encode()))
        };
        let new: Vec<_> = done.iter().filter(is_new).collect();
        for ((acts, act, ..), kept) in new.iter().zip(of_each(&new, |(.., after)| check_restart(after))) {
            if let Err(why) = kept {
                wrong.entry(format!("{act:?}")).or_insert(format!("after {acts:?} and {act:?}: {why}"));
            }
        }
        for (acts, act, checked, state, after) in done {
            if let Err(why) = checked {
                wrong.entry(format!("{act:?}")).or_insert(format!("after {acts:?} and {act:?}: {why}"));
            } else if step < depth && seen.insert(state) {
                let snapshot = after.sessions.snapshot();
                asides += usize::from(snapshot.submissions.keys().any(|message| snapshot.is_aside(message)));
                next.push((acts.iter().copied().chain([act]).collect(), after));
            }
        }
        now = next;
    }
    assert!(wrong.is_empty(), "{}", wrong.into_values().collect::<Vec<_>>().join("\n"));
    println!("{} states, {asides} of them with a message aside, and {steps} acts", seen.len());
    (seen.len(), asides)
}

/// Nothing is left of the last message but the tier the user chose with it. The next run goes on in that one, and takes
/// no engine to be in it.
#[test]
fn the_tier_of_a_message_that_is_none_any_more_is_kept_as_what_the_user_chose() {
    for is_unheard in [true, false] {
        let mut sessions = run_with(UnsentTexts::default());
        let chat = key(1, Some("ses_1"));
        let of = |id: &str, tier| LastPress {
            is_unheard,
            ..LastPress::new(MessageId::new(id).unwrap(), Press(3), Some(tier))
        };
        sessions.is_pressed_last(&session("ses_1"), of("msg_1", PermissionTier::ReadOnly));
        sessions.snapshot.sync_outgoing_to_unsent();
        let next = run_with(kept(&sessions));
        let is_heard = next.snapshot().confirmed_tier_seq.contains_key(&session("ses_1"));
        let seen = (next.snapshot().tier(&chat), is_heard);
        assert_eq!(seen, (is_unheard.then_some(PermissionTier::ReadOnly), false), "{is_unheard}");
    }
}

/// That is so for one the engine lets go of because another message says what it does.
#[test]
fn a_message_another_one_says_leaves_its_tier_to_the_chat() {
    let (mut sessions, ids, chat) =
        (run_with(UnsentTexts::default()), SequentialIdMint::default(), key(1, Some("ses_1")));
    sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::ReadOnly }).unwrap();
    sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("one") }).unwrap();
    let sent = sessions.prepare_prompt_submission(&chat, dir(), PromptOrigin::Composer, &ids).unwrap();
    let id = sent.submission().message_id.clone();
    sessions.begin_prompt_submission(sent);
    sessions.settle_prompt_submission(&id, PromptAdmission::Admitted.into()).unwrap();
    let rec = sessions.snapshot.outgoing.get_mut(&id).unwrap();
    (rec.is_replaced, rec.place) = (true, crate::OutgoingPlace::Here { prior_engine: None });
    sessions.finish_outgoing_return_to_draft(&id);
    let tier = |sessions: &SessionService| sessions.snapshot().tier(&chat);
    let next = run_with(kept(&sessions));
    assert_eq!([tier(&sessions), tier(&next)], [Some(PermissionTier::ReadOnly); 2]);
}

/// The next run knows what the files of a message were as it was sent: one that changed meanwhile is another one there too.
#[test]
fn what_the_files_were_at_the_press_is_kept_with_the_message() {
    let mut sessions = run_with(UnsentTexts::default());
    let key = key(1, Some("ses_1"));
    let attachment = AttachmentRef { mime: String::new(), url: "file:///a.pdf".into(), filename: None };
    sessions.apply(Command::AttachToDraft { key: key.clone(), attachment, content: None }).unwrap();
    let ids = TimestampedIdMint::new(1, 1);
    let told = FileVersion { told: Some(Sha256Digest::hash_bytes(b"as it was told")), ..FileVersion::default() };
    sessions.look_at_files(&key, &|_, _| Some(told));
    let sent = sessions.prepare_prompt_submission(&key, dir(), PromptOrigin::Composer, &ids).unwrap();
    let id = sent.submission().message_id.clone();
    let file = |version| BTreeMap::from([(String::from("file:///a.pdf"), version)]);
    let of = |sessions: &SessionService| sessions.snapshot().outgoing[&id].confirmed.revisions.clone();
    assert_eq!(of(&sessions), file(told));
    let read = FileVersion { read: Some(Sha256Digest::hash_bytes(b"a")), ..told };
    sessions.note_files_read(&id, &file(read));
    // What is known of an earlier press of it comes late.
    let other = |of: &[u8]| Some(Sha256Digest::hash_bytes(of));
    let (before, read_then) = (other(b"as it was told before"), other(b"of another press"));
    let of_another_press = FileVersion { told: before, read: read_then, before: None };
    sessions.note_files_read(&id, &file(of_another_press));
    assert_eq!((of(&sessions), of(&run_with(kept(&sessions)))), (file(read), file(read)));
}

/// Nobody knows what became of the first message of a new chat. It is a draft again once, in the run that finds that out:
/// no later start brings it a second time, and none brings back what the user took away.
#[test]
fn the_first_message_of_a_chat_comes_back_once_however_often_the_application_starts() {
    let on = EngineGeneration::new(1);
    let drafts = |sessions: &SessionService| {
        let document: Value = serde_json::from_slice(&sessions.snapshot().unsent.encode()).unwrap();
        let drafts = document.get("drafts").and_then(Value::as_object).into_iter().flat_map(|all| all.values());
        drafts.map(|draft| draft["text"].as_str().unwrap_or_default().to_owned()).collect::<Vec<_>>()
    };
    for (is_known_before, is_taken_away) in [(false, false), (true, false), (false, true), (true, true)] {
        let what = format!("it timed out before: {is_known_before}, taken away: {is_taken_away}");
        let mut sessions = run_with(UnsentTexts::default());
        let new = key(1, None);
        write(&mut sessions, &new, "begin");
        let ids = SequentialIdMint::default();
        let sent = sessions.prepare_prompt_submission(&new, dir(), PromptOrigin::Composer, &ids).unwrap();
        let id = sent.submission().message_id.clone();
        sessions.begin_outgoing_step(&OutgoingStep::Save { id: id.clone(), for_engine: Some(on) });
        sessions.settle_outgoing_save(&id, Some(on), true, 0);
        sessions.begin_outgoing_step(&OutgoingStep::Send { id: id.clone(), engine: on });
        if is_known_before {
            let unknown = PromptReceipt::from(ambiguous(AmbiguousCause::Timeout));
            let unknown = PromptReceipt { probed: Some(ReconcileOutcome::StillUnknown), ..unknown };
            sessions.end_outgoing_send(&id, Some(on), unknown, true);
        }
        let mut sessions = run_with(kept(&sessions));
        assert_eq!(drafts(&sessions), ["begin"], "{what}: the next start");
        assert_eq!(shown(&mut sessions, &key(2, None)), "begin", "{what}");
        if is_taken_away {
            write(&mut sessions, &key(2, None), "");
            sessions.keep_drafts();
        }
        let left: &[&str] = if is_taken_away { &[] } else { &["begin"] };
        for start in 2..=3 {
            sessions = run_with(kept(&sessions));
            assert_eq!(drafts(&sessions), left, "{what}: start {start}");
        }
    }
}
