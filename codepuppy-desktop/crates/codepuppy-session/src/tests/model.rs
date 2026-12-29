//! The model of a chat: a pick is for the draft or the session it was made in, a session goes on with the
//! model of its last message, and a new chat that becomes a session takes along all it had.

use codepuppy_contracts::entities::{EngineGeneration, MessageId};
use codepuppy_contracts::models::{EngineModelRef, ModelId, ModelKey, ModelSource, ProviderId, ReasoningVariantId};
use codepuppy_contracts::permissions::{PermissionTier, READONLY_AGENT};
use codepuppy_contracts::ports::{IdMintPort, SequentialIdMint, TimestampedIdMint};
use codepuppy_contracts::primitives::{AmbiguousCause, Sha256Digest};
use codepuppy_contracts::session::{DefiniteSendError, PromptAdmission, PromptSubmissionSnapshot};

use super::timeline::message;
use super::{ScriptedEngine, ambiguous, definite, dir, key, session};
use crate::media_prefetch::PrefetchEffect;
use crate::prompt::PromptOrigin;
use crate::service::{PreparedPrompt, PromptReceipt, SessionService, SubmitOutcome, send_prepared};
use crate::timeline::{EventSeq, HistoryExecution, HistorySnapshot, MessageRole};
use crate::{
    AttachmentRef, Command, DomainError, DraftKey, LastModel, ModelPick, ReconcileOutcome, SessionEffect, StartedChat,
};

const FLASH: &str = "flash";
const PRO: &str = "pro";

fn reference(model: &str) -> EngineModelRef {
    EngineModelRef { provider_id: ProviderId::new("codepuppy").unwrap(), model_id: ModelId::new(model).unwrap() }
}

fn variant(name: &str) -> Option<ReasoningVariantId> {
    Some(ReasoningVariantId::new(name).unwrap())
}

fn pick(sessions: &mut SessionService, key: &DraftKey, model: &str, variant: Option<ReasoningVariantId>) {
    let EngineModelRef { provider_id, model_id } = reference(model);
    let model = ModelKey { source: ModelSource::Platform, provider_id, model_id };
    sessions.apply(Command::PickModel { key: key.clone(), pick: ModelPick { model, variant } }).unwrap();
}

/// The model `key` is on without asking anybody: the pick, else the one it is bound to.
fn model_of(sessions: &SessionService, key: &DraftKey) -> Option<String> {
    let snapshot = sessions.snapshot();
    let picked = snapshot.picked_models.get(key).map(|pick| pick.model.engine_ref());
    let model = picked.or_else(|| snapshot.bound_model(key).map(|(model, _)| model.clone()));
    model.map(|model| model.model_id.as_str().to_owned())
}

/// Types `text` in `key` and prepares it to go out on `model`, as the host resolved it.
fn prepare(
    sessions: &mut SessionService,
    key: &DraftKey,
    text: &str,
    model: &str,
    variant: Option<ReasoningVariantId>,
    ids: &impl IdMintPort,
) -> PreparedPrompt {
    sessions.apply(Command::EditDraft { key: key.clone(), text: text.to_owned() }).unwrap();
    let on = Command::SetDraftModel { key: key.clone(), model: Some(reference(model)), variant };
    sessions.apply(on).unwrap();
    sessions.prepare_prompt_submission(key, dir(), PromptOrigin::Composer, ids).unwrap()
}

fn begin(sessions: &mut SessionService, prepared: PreparedPrompt) -> PromptSubmissionSnapshot {
    let submission = prepared.submission().clone();
    sessions.begin_prompt_submission(prepared);
    submission
}

fn admitted() -> PromptReceipt {
    PromptReceipt::from(PromptAdmission::Admitted)
}

#[test]
fn a_pick_is_for_its_own_chat_and_the_chat_goes_on_with_it_in_every_window() {
    let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
    let (new, other) = (key(1, None), key(2, None));
    pick(&mut sessions, &new, FLASH, variant("high"));
    assert_eq!((model_of(&sessions, &new).as_deref(), model_of(&sessions, &other)), (Some(FLASH), None));
    let prepared = prepare(&mut sessions, &new, "one", FLASH, variant("high"), &ids);
    let sent = begin(&mut sessions, prepared);
    let started = sent.session_id.clone().unwrap();
    let elsewhere = DraftKey { session: Some(started.clone()), ..key(2, None) };
    assert_eq!(model_of(&sessions, &elsewhere).as_deref(), Some(FLASH), "nobody gave the session another");

    sessions.settle_prompt_submission(&sent.message_id, admitted()).unwrap();
    let bound = DraftKey { session: Some(started.clone()), ..new.clone() };
    assert_eq!(sessions.take_started_chats(), [StartedChat { slot: new.clone(), session: started }]);
    assert!(sessions.snapshot().picked_models.is_empty(), "it is the session's from now on");
    assert_eq!(sessions.snapshot().bound_model(&bound), Some((&reference(FLASH), variant("high").as_ref())));
    assert_eq!(model_of(&sessions, &new), None, "the next new chat has none of it");

    // The session takes another one, whichever window picked it, and an earlier message learned late does
    // not bring the first one back.
    pick(&mut sessions, &elsewhere, PRO, None);
    let prepared = prepare(&mut sessions, &elsewhere, "two", PRO, None, &ids);
    let second = begin(&mut sessions, prepared);
    sessions.settle_prompt_submission(&second.message_id, admitted()).unwrap();
    assert_eq!(model_of(&sessions, &bound).as_deref(), Some(PRO));
    let late = LastModel { message_id: sent.message_id, model: reference(FLASH), variant: None };
    sessions.apply_history(session(bound.session.as_ref().unwrap().as_str()), history(Some(late))).unwrap();
    assert_eq!(model_of(&sessions, &bound).as_deref(), Some(PRO));
}

fn history(last_model: Option<LastModel>) -> HistorySnapshot {
    HistorySnapshot {
        generation: EngineGeneration::new(1),
        seq: EventSeq::new(0),
        messages: Vec::new(),
        execution: HistoryExecution::Idle,
        inbox: Vec::new(),
        checkpoint: None,
        last_agent: None,
        last_model,
    }
}

#[test]
fn a_session_of_an_earlier_run_goes_on_with_the_model_its_history_says() {
    let mut sessions = SessionService::new();
    let chat = key(1, Some("ses_old"));
    assert_eq!(sessions.snapshot().bound_model(&chat), None);
    let last = LastModel { message_id: MessageId::new("msg_1").unwrap(), model: reference(PRO), variant: None };
    sessions.apply_history(session("ses_old"), history(Some(last))).unwrap();
    assert_eq!(model_of(&sessions, &chat).as_deref(), Some(PRO));
    sessions.apply_history(session("ses_old"), history(None)).unwrap();
    assert_eq!(model_of(&sessions, &chat).as_deref(), Some(PRO), "a history that says nothing takes nothing");
}

/// The prompt went out on Flash with its attachment, read-only. Before its answer comes the user is in
/// another chat and has chosen, typed and attached more here: all of it is the chat's that was started.
#[test]
fn a_chat_that_starts_takes_all_it_has_out_of_the_slot_in_one_step() {
    let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
    let slot = key(1, None);
    let file = |name: &str| AttachmentRef {
        mime: String::from("video/mp4"),
        url: format!("file:///Users/a/{name}"),
        filename: Some(name.to_owned()),
    };
    let attach = |byte: u8, name: &str| Command::AttachToDraft {
        key: slot.clone(),
        attachment: file(name),
        content: Some(Sha256Digest::from_bytes([byte; 32])),
    };
    pick(&mut sessions, &slot, FLASH, None);
    sessions.apply(Command::SelectTier { key: slot.clone(), tier: PermissionTier::ReadOnly }).unwrap();
    sessions.apply(attach(1, "a.mp4")).unwrap();
    let prepared = prepare(&mut sessions, &slot, "one", FLASH, None, &ids);
    let sent = begin(&mut sessions, prepared);
    assert_eq!(sent.agent.as_deref(), Some(READONLY_AGENT));

    pick(&mut sessions, &slot, PRO, None);
    sessions.apply(Command::SelectTier { key: slot.clone(), tier: PermissionTier::Ask }).unwrap();
    sessions.apply(attach(2, "b.mp4")).unwrap();
    sessions.apply(Command::EditDraft { key: slot.clone(), text: String::from("and then") }).unwrap();
    sessions.take_effects();
    sessions.settle_prompt_submission(&sent.message_id, admitted()).unwrap();

    let bound = DraftKey { session: sent.session_id, ..slot.clone() };
    let snapshot = sessions.snapshot();
    let draft = &snapshot.drafts[&bound];
    assert_eq!((draft.text.as_str(), draft.attachments.as_slice()), ("and then", &[file("b.mp4")][..]));
    assert_eq!((snapshot.tier(&bound), model_of(&sessions, &bound).as_deref()), (Some(PermissionTier::Ask), Some(PRO)));
    assert!(snapshot.media.held_by(&bound, &file("b.mp4").url).is_some());
    let cancelled = |effect: &SessionEffect| matches!(effect, SessionEffect::Prefetch(PrefetchEffect::Cancel { .. }));
    assert!(!sessions.take_effects().iter().any(cancelled), "its transcripts go on");
    assert_eq!(is_untouched(&sessions, &slot), Ok(()));
}

/// Whether nothing of an earlier chat is left in the new-chat slot `slot`.
fn is_untouched(sessions: &SessionService, slot: &DraftKey) -> Result<(), String> {
    let snapshot = sessions.snapshot();
    let left = (snapshot.drafts.get(slot), snapshot.latest.get(slot), model_of(sessions, slot), snapshot.tier(slot));
    let holds_files = snapshot.media.entries().any(|(_, entry)| entry.holders.iter().any(|held| &held.draft == slot));
    if left == (None, None, None, Some(PermissionTier::Auto)) && !holds_files {
        Ok(())
    } else {
        Err(format!("{left:?}"))
    }
}

/// Another new chat is begun while the first one waits for its answer, or for the engine to start. The
/// late answer finds the first chat and leaves the new draft alone.
#[test]
fn a_late_answer_settles_the_chat_it_is_for_and_not_the_next_new_chat() {
    for handed_over in [true, false] {
        for refused in [false, true] {
            let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
            let slot = key(1, None);
            pick(&mut sessions, &slot, FLASH, None);
            let mut prepared = prepare(&mut sessions, &slot, "one", FLASH, None, &ids);
            let bound = DraftKey { session: prepared.submission().session_id.clone(), ..slot.clone() };
            let sent = if handed_over {
                let sent = begin(&mut sessions, prepared);
                sessions.leave_unanswered_chat(&slot);
                sent
            } else {
                sessions.leave_unsent_chat(&mut prepared);
                assert_eq!(prepared.key(), &bound);
                begin(&mut sessions, prepared)
            };
            assert_eq!(is_untouched(&sessions, &slot), Ok(()));
            let on_its_way: Vec<_> =
                sessions.snapshot().on_its_way(&bound).iter().map(|sent| &sent.said.text).collect();
            assert_eq!(on_its_way, ["one"]);
            assert_eq!(sessions.snapshot().chats_in(&dir(), "one").len(), 1, "it can be gone back to");

            sessions.apply(Command::EditDraft { key: slot.clone(), text: String::from("another") }).unwrap();
            pick(&mut sessions, &slot, PRO, None);
            let answer = if refused { definite(DefiniteSendError::InvalidRequest) } else { PromptAdmission::Admitted };
            let receipt = PromptReceipt::from(answer);
            let outcome = sessions.settle_prompt_submission(&sent.message_id, receipt).unwrap();
            assert_eq!(matches!(outcome, SubmitOutcome::Rejected { .. }), refused);
            assert_eq!(sessions.take_started_chats(), [], "no window is taken out of the new chat");
            let snapshot = sessions.snapshot();
            assert_eq!(snapshot.drafts[&slot].text, "another");
            assert_eq!(model_of(&sessions, &slot).as_deref(), Some(PRO));
            assert_eq!(snapshot.drafts.contains_key(&bound), refused, "what was refused waits in its own chat");
            assert_eq!(model_of(&sessions, &bound).as_deref(), Some(FLASH));
        }
    }
}

/// A prompt that may have arrived keeps its model for the same words; one that was refused leaves the
/// next try to what is picked or saved by then.
#[test]
fn an_unknown_outcome_binds_the_model_and_a_refusal_does_not() {
    for (answer, bound) in [
        (ambiguous(AmbiguousCause::Timeout), Some(reference(FLASH))),
        (definite(DefiniteSendError::SelectionFailed), None),
    ] {
        let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
        let engine = ScriptedEngine::new([answer], ReconcileOutcome::StillUnknown);
        let slot = key(1, None);
        let prepared = prepare(&mut sessions, &slot, "one", FLASH, None, &ids);
        let sent = begin(&mut sessions, prepared);
        sessions.settle_prompt_submission(&sent.message_id, send_prepared(&engine, &sent, None)).unwrap();
        assert_eq!(sessions.snapshot().bound_model(&slot).map(|(model, _)| model.clone()), bound);
        assert_eq!(sessions.snapshot().drafts[&slot].text, "one");
    }
}

/// While it is not known which models there are, a message is prepared and waits. The model it goes out on is
/// told to it then. What is typed since is of the same chat, and stays.
#[test]
fn a_message_that_waits_is_given_its_model_and_leaves_the_next_draft_alone() {
    for since in [None, Some("and later"), Some("early")] {
        let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
        let new = key(1, None);
        let type_text = |sessions: &mut SessionService, text: &str| {
            sessions.apply(Command::EditDraft { key: new.clone(), text: text.to_owned() }).unwrap();
        };
        type_text(&mut sessions, "early");
        let mut first = sessions.prepare_prompt_submission(&new, dir(), PromptOrigin::Composer, &ids).unwrap();
        // Pressed again while it waits there is nothing to send, and another text is one more message of the same chat.
        let again = sessions.prepare_prompt_submission(&new, dir(), PromptOrigin::Composer, &ids);
        assert_eq!(again.err(), Some(DomainError::NoDraft));
        if let Some(text) = since {
            type_text(&mut sessions, text);
            let later = sessions.prepare_prompt_submission(&new, dir(), PromptOrigin::Composer, &ids).unwrap();
            assert_ne!(later.submission().message_id, first.submission().message_id);
            assert_eq!(later.submission().session_id, first.submission().session_id);
            sessions.give_back(later);
        }

        first.decide_model(Some(reference(PRO)), variant("high"));
        let sent = begin(&mut sessions, first);
        assert_eq!((sent.model, sent.variant), (Some(reference(PRO)), variant("high")));
        sessions.settle_prompt_submission(&sent.message_id, admitted()).unwrap();
        let chat = DraftKey { session: sent.session_id, ..new.clone() };
        let left = |key| sessions.snapshot().drafts.get(key).map(|draft| draft.text.as_str());
        assert_eq!((left(&new), left(&chat)), (None, since), "only what was sent is no draft any more");
    }
}

/// What is not sent after all is a draft again and nothing written since is lost over it.
#[test]
fn a_message_that_comes_back_leaves_what_was_written_since_alone() {
    let file = |name: &str| AttachmentRef { mime: String::new(), url: format!("file:///{name}"), filename: None };
    for since in ["", "as pressed", "something else"] {
        let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
        let new = key(1, None);
        let put = |sessions: &mut SessionService, text: &str, attachments: Vec<AttachmentRef>| {
            sessions.apply(Command::EditDraft { key: new.clone(), text: text.to_owned() }).unwrap();
            sessions.apply(Command::SetDraftAttachments { key: new.clone(), attachments }).unwrap();
        };
        put(&mut sessions, "as pressed", vec![file("a")]);
        let waits = sessions.prepare_prompt_submission(&new, dir(), PromptOrigin::Composer, &ids).unwrap();
        put(&mut sessions, since, vec![file("b")]);
        sessions.give_back(waits);
        let there = |sessions: &SessionService| {
            let draft = &sessions.snapshot().drafts[&new];
            (draft.text.clone(), draft.attachments.clone())
        };
        assert_eq!(there(&sessions), (since.to_owned(), vec![file("b")]));
        // There is room for it once the chat is shown again.
        put(&mut sessions, "", Vec::new());
        sessions.keep_drafts();
        assert_eq!(sessions.snapshot().set_aside(&new)[0].said.text, "as pressed", "and it is seen until then");
        sessions.apply(Command::ChatShown { key: new.clone() }).unwrap();
        assert_eq!(there(&sessions), (String::from("as pressed"), vec![file("a")]));
    }
}

/// The model of the next message of `key` when nothing is picked for it.
fn next_model(sessions: &SessionService, key: &DraftKey) -> Option<String> {
    sessions.snapshot().next_model(key).map(|(model, _)| model.model_id.as_str().to_owned())
}

/// A message that came back is paid for by whoever was to pay for it, and nothing else is: once it is out of the
/// composer, taken away or arrived, the next words go on what the chat goes on with.
#[test]
fn a_message_that_came_back_takes_its_model_with_it_and_leaves_none_behind() {
    let file = |name: &str| AttachmentRef { mime: String::new(), url: format!("file:///{name}"), filename: None };
    let refused = || PromptReceipt::from(definite(DefiniteSendError::Conflict));
    let unknown = || PromptReceipt {
        probed: Some(ReconcileOutcome::StillUnknown),
        ..PromptReceipt::from(ambiguous(AmbiguousCause::Timeout))
    };
    for (receipt, arrives) in [(refused(), false), (unknown(), false), (unknown(), true)] {
        let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
        let (chat, elsewhere) = (key(1, Some("ses_1")), key(2, Some("ses_1")));
        let says = |sessions: &mut SessionService, text: &str| {
            sessions.apply(Command::EditDraft { key: chat.clone(), text: text.to_owned() }).unwrap();
        };
        let attaches = |sessions: &mut SessionService, attachments: Vec<AttachmentRef>| {
            sessions.apply(Command::SetDraftAttachments { key: chat.clone(), attachments }).unwrap();
        };
        attaches(&mut sessions, vec![file("a")]);
        let first = prepare(&mut sessions, &chat, "one", FLASH, None, &ids);
        let first = begin(&mut sessions, first);
        sessions.settle_prompt_submission(&first.message_id, receipt).unwrap();
        let second = prepare(&mut sessions, &elsewhere, "two", PRO, None, &ids);
        let second = begin(&mut sessions, second);
        sessions.settle_prompt_submission(&second.message_id, admitted()).unwrap();
        assert_eq!(next_model(&sessions, &chat).as_deref(), Some(FLASH), "it is still there");

        if arrives {
            says(&mut sessions, "one\n\nand then");
            sessions.settle_outgoing_delivered(&first.message_id);
            assert_eq!(sessions.snapshot().drafts[&chat].text, "and then");
        } else {
            says(&mut sessions, "");
            assert_eq!(next_model(&sessions, &chat).as_deref(), Some(FLASH), "its file is still there");
            attaches(&mut sessions, Vec::new());
            says(&mut sessions, "and then");
        }
        assert_eq!(next_model(&sessions, &chat).as_deref(), Some(PRO), "arrives: {arrives}");
    }

    // It was the last one, and still nothing of it is left.
    let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
    let chat = key(1, Some("ses_1"));
    for (text, model, receipt) in [("two", PRO, admitted()), ("one", FLASH, unknown())] {
        let sent = prepare(&mut sessions, &chat, text, model, None, &ids);
        let sent = begin(&mut sessions, sent);
        sessions.settle_prompt_submission(&sent.message_id, receipt).unwrap();
    }
    assert_eq!(next_model(&sessions, &chat).as_deref(), Some(FLASH), "it is still there");
    sessions.apply(Command::EditDraft { key: chat.clone(), text: String::new() }).unwrap();
    assert_eq!(next_model(&sessions, &chat).as_deref(), Some(PRO), "it was the last one");
}

/// Two windows show the chat, and each may be on a model of its own: the first on that of a message that came back into
/// it or is on its way, the second on the one it sent with since. That the turn goes on is pressed in the first, also
/// after a part of it failed, and goes out on what is seen there, which is who pays. It chooses nothing for what is
/// written next in either: once the first message is with the engine too, they are on what they would be on without it.
#[test]
fn a_turn_goes_on_with_the_model_that_is_seen_where_it_is_pressed() {
    let unknown = PromptReceipt {
        probed: Some(ReconcileOutcome::StillUnknown),
        ..PromptReceipt::from(ambiguous(AmbiguousCause::Timeout))
    };
    let receipts = [
        ("it was refused", Some(definite(DefiniteSendError::Conflict).into())),
        ("nobody knows of it", Some(unknown)),
        ("it is on its way", None),
    ];
    for (what, receipt) in receipts {
        let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
        let (chat, elsewhere) = (key(1, Some("ses_1")), key(2, Some("ses_1")));
        let first = prepare(&mut sessions, &chat, "one", FLASH, variant("high"), &ids);
        let first = begin(&mut sessions, first);
        let is_on_its_way = receipt.is_none();
        if let Some(receipt) = receipt {
            sessions.settle_prompt_submission(&first.message_id, receipt).unwrap();
        }
        let second = prepare(&mut sessions, &elsewhere, "two", PRO, None, &ids);
        let second = begin(&mut sessions, second);
        sessions.settle_prompt_submission(&second.message_id, admitted()).unwrap();
        let seen = |sessions: &SessionService| {
            [&chat, &elsewhere].map(|key| {
                let next = sessions.snapshot().next_model(key);
                next.map(|(model, variant)| (model.clone(), variant.cloned()))
            })
        };
        let had = seen(&sessions);
        assert_eq!(had, [Some((reference(FLASH), variant("high"))), Some((reference(PRO), None))], "{what}");
        let mut without = sessions.clone();

        sessions.lift_to_go_on(&chat, "go on", None);
        // The host asks for the model as for any other message.
        let [on, _] = seen(&sessions);
        let (model, of_it) = on.unwrap();
        let on = Command::SetDraftModel { key: chat.clone(), model: Some(model), variant: of_it };
        sessions.apply(on).unwrap();
        let goes_on = sessions.prepare_prompt_submission(&chat, dir(), PromptOrigin::Composer, &ids).unwrap();
        sessions.lower();
        let sent = begin(&mut sessions, goes_on);
        assert_eq!((sent.model, sent.variant), (Some(reference(FLASH)), variant("high")), "{what}");
        sessions.settle_prompt_submission(&sent.message_id, admitted()).unwrap();
        for sessions in [&mut sessions, &mut without].into_iter().filter(|_| is_on_its_way) {
            sessions.settle_prompt_submission(&first.message_id, admitted()).unwrap();
        }
        assert_eq!(seen(&sessions), seen(&without), "{what}: for what is written next it says nothing");
    }
}

/// The clock was turned back between two runs. A chat goes on with the model of the message that was sent last, whatever
/// the ids say: with that model goes who pays.
#[test]
fn a_model_that_was_left_does_not_come_back_with_the_clock() {
    let ids = |started: i64| TimestampedIdMint::new(1_798_000_000_000 + started, 7);
    let chat = key(1, Some("ses_old"));
    let mut sessions = SessionService::new();
    let message_id = ids(500).mint_message_id().unwrap();
    let last = LastModel { message_id, model: reference(PRO), variant: None };
    sessions.apply_history(session("ses_old"), history(Some(last.clone()))).unwrap();
    pick(&mut sessions, &chat, FLASH, None);
    let sent = prepare(&mut sessions, &chat, "one", FLASH, None, &ids(200));
    let sent = begin(&mut sessions, sent);
    sessions.settle_prompt_submission(&sent.message_id, admitted()).unwrap();
    let bound = |sessions: &SessionService| {
        sessions.snapshot().bound_model(&chat).map(|(model, _)| model.model_id.as_str().to_owned())
    };
    assert_eq!(bound(&sessions).as_deref(), Some(FLASH), "it was sent last");
    // The engine lists the messages by their ids.
    let said = [&sent.message_id, &last.message_id].map(|id| message(id.as_str(), MessageRole::User, Vec::new()));
    let listed = HistorySnapshot { messages: said.into(), ..history(Some(last)) };
    sessions.apply_history(session("ses_old"), listed).unwrap();
    assert_eq!(bound(&sessions).as_deref(), Some(FLASH), "an old one is no news, wherever it stands");
}
