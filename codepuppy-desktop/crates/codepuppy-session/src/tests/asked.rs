//! What the user has the application ask the assistant for them begins a chat of its own. What they have in the composer of
//! a new chat is not sent for it, moved or lost.

use codepuppy_contracts::entities::{AccountId, EngineGeneration, InboxItemId, SessionId, WindowId, WorkspaceId};
use codepuppy_contracts::models::{EngineModelRef, ModelId, ModelKey, ModelSource, ProviderId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::SequentialIdMint;
use codepuppy_contracts::session::{ChangeSide, DefiniteSendError, PromptAdmission, PromptDelivery};

use super::chats::{kept, list};
use super::comments::line;
use super::{account, definite, dir, here, key, session, signs_in};
use crate::left_by_another::Whose;
use crate::outgoing::{
    LiveEngine, OutgoingPlace, OutgoingStep, OutgoingWish, OutgoingWorld, QueuedProbe, plan_outgoing_steps,
};
use crate::prompt::PromptOrigin;
use crate::service::{PreparedPrompt, PromptReceipt, SessionService};
use crate::{AttachmentRef, Command, Draft, DraftKey, ModelPick, Question, UnsentTexts};

const CHAT: &str = "ses_asked";

const ASKS: &str = "Look into it.";

fn file() -> AttachmentRef {
    AttachmentRef {
        mime: String::new(),
        url: String::from("file:///said.json"),
        filename: Some(String::from("said.txt")),
    }
}

/// It is in the composer, and its files are looked at there as before every message.
fn ask(sessions: &mut SessionService, slot: &DraftKey) {
    let question = sessions.press_to_ask((ASKS.to_owned(), vec![file()]), (None, None), None);
    sessions.lift_to_ask(slot, question, session(CHAT));
    sessions.look_at_files(slot, &|_, _| None);
}

/// What a new chat in another folder begins with: whatever was written for one and is in no composer.
fn elsewhere(sessions: &mut SessionService, slot: &DraftKey) -> Option<Draft> {
    let other = DraftKey { workspace: WorkspaceId::new("ws_2").unwrap(), ..slot.clone() };
    sessions.apply(Command::ChatShown { key: other.clone() }).unwrap();
    sessions.snapshot().drafts.get(&other).cloned()
}

/// A new chat with `has` in its composer, which goes out read-only and on a model of its own.
fn new_chat(has: &str) -> (SessionService, DraftKey) {
    let (mut sessions, slot) = (SessionService::new(), key(1, None));
    sessions.apply(Command::UnsentRead { texts: UnsentTexts::default() }).unwrap();
    sessions.apply(Command::ChatShown { key: slot.clone() }).unwrap();
    if !has.is_empty() {
        sessions.apply(Command::EditDraft { key: slot.clone(), text: has.to_owned() }).unwrap();
    }
    sessions.apply(Command::SelectTier { key: slot.clone(), tier: PermissionTier::ReadOnly }).unwrap();
    let model = ModelKey {
        source: ModelSource::Platform,
        provider_id: ProviderId::new("openai").unwrap(),
        model_id: ModelId::new("slow").unwrap(),
    };
    let pick = ModelPick { model, variant: None };
    sessions.apply(Command::PickModel { key: slot.clone(), pick }).unwrap();
    (sessions, slot)
}

/// What is written in a composer: the text and the files.
type Written = (String, Vec<AttachmentRef>);

/// All there is in the composer of `key`, whoever looks at it: in this run, and in the next one.
fn composer(
    sessions: &SessionService,
    key: &DraftKey,
) -> (Written, (Option<PermissionTier>, Option<ModelPick>), usize, Written) {
    let of = |sessions: &SessionService| {
        let draft = sessions.snapshot().drafts.get(key).cloned().unwrap_or_default();
        (draft.text, draft.attachments)
    };
    let snapshot = sessions.snapshot();
    let chosen = (snapshot.tier(key), snapshot.picked_models.get(key).cloned());
    let mut next = SessionService::new();
    let texts = UnsentTexts::decode(&snapshot.unsent.encode()).unwrap();
    next.apply(Command::UnsentRead { texts }).unwrap();
    next.apply(Command::ChatShown { key: key.clone() }).unwrap();
    (of(sessions), chosen, snapshot.set_aside(key).len(), of(&next))
}

fn press(sessions: &mut SessionService, slot: &DraftKey) -> PreparedPrompt {
    ask(sessions, slot);
    sessions.prepare_prompt_submission(slot, dir(), PromptOrigin::Composer, &SequentialIdMint::default()).unwrap()
}

#[test]
fn a_question_begins_a_chat_of_its_own_and_leaves_the_new_one_as_it_is() {
    for has in ["", "half a thought"] {
        let (mut sessions, slot) = new_chat(has);
        let (had, asked) = (composer(&sessions, &slot), key(1, Some(CHAT)));
        let sent = press(&mut sessions, &slot);
        assert_eq!(sessions.lower(), Some(session(CHAT)), "{has}");
        // Nothing changes there in this run. No engine was told of the question yet: a next run that begins now has it in the
        // new chat, where nothing else is written.
        let (written, chosen, beside, _) = had.clone();
        let next = if has.is_empty() { (ASKS.to_owned(), vec![file()]) } else { written.clone() };
        assert_eq!(composer(&sessions, &slot), (written, chosen, beside, next), "{has}");
        assert_eq!(elsewhere(&mut sessions, &slot), None, "{has}");
        let submission = sent.submission().clone();
        assert_eq!((submission.text.as_str(), submission.parts.len()), (ASKS, 1));
        assert_eq!(submission.session_id, Some(session(CHAT)));
        let as_any_begins = (Some(PermissionTier::default()), None);
        assert_eq!((submission.tier, submission.model), as_any_begins, "whatever is chosen for the next one");
        // It is listed and seen at once, also while no engine runs yet.
        let on_its_way = |sessions: &SessionService, key: &DraftKey| sessions.snapshot().on_its_way(key).len();
        assert_eq!([on_its_way(&sessions, &asked), on_its_way(&sessions, &slot)], [1, 0], "{has}");
        assert_eq!(sessions.snapshot().chat_folder(&session(CHAT)), Some(&dir()));

        sessions.begin_prompt_submission(sent);
        sessions.settle_prompt_submission(&submission.message_id, PromptAdmission::Admitted.into()).unwrap();
        assert_eq!(composer(&sessions, &slot), had, "{has}");
        assert!(sessions.take_started_chats().is_empty(), "the new chat is a new one still");
        assert_eq!(sessions.snapshot().tier(&asked), Some(PermissionTier::default()), "{has}");
    }
}

#[test]
fn a_question_that_was_refused_is_in_the_composer_of_its_chat() {
    for has in ["", "half a thought"] {
        let (mut sessions, slot) = new_chat(has);
        let (had, asked) = (composer(&sessions, &slot), key(1, Some(CHAT)));
        let sent = press(&mut sessions, &slot);
        sessions.lower();
        let id = sent.submission().message_id.clone();
        sessions.begin_prompt_submission(sent);
        let refused = definite(DefiniteSendError::Conflict);
        sessions.settle_prompt_submission(&id, refused.into()).unwrap();
        assert_eq!(composer(&sessions, &slot), had, "{has}");
        let back = sessions.snapshot().drafts.get(&asked).cloned().unwrap_or_default();
        assert_eq!((back.text.as_str(), back.attachments), (ASKS, vec![file()]), "{has}");
        // Sent from there it goes to that chat.
        let ids = SequentialIdMint::default();
        let again = sessions.prepare_prompt_submission(&asked, dir(), PromptOrigin::Composer, &ids).unwrap();
        assert_eq!(again.submission().session_id, Some(session(CHAT)));
    }
}

/// Nothing of it went out: it is the user's to send where they have nothing else, and is asked again with another press
/// where they do.
#[test]
fn a_question_that_cannot_go_out_waits_in_an_empty_composer_only() {
    for (has, stays) in [("", ASKS), ("half a thought", "half a thought")] {
        let (mut sessions, slot) = new_chat(has);
        ask(&mut sessions, &slot);
        assert_eq!(sessions.lower(), None::<SessionId>);
        assert_eq!(elsewhere(&mut sessions, &slot), None, "{has}");
        let snapshot = sessions.snapshot();
        let draft = snapshot.drafts.get(&slot).cloned().unwrap_or_default();
        assert_eq!((draft.text.as_str(), draft.attachments.len()), (stays, usize::from(has.is_empty())));
        assert_eq!(snapshot.tier(&slot), Some(PermissionTier::ReadOnly), "what is chosen there is still chosen");
        assert!(snapshot.chat_folder(&session(CHAT)).is_none() && snapshot.outgoing.is_empty());
        let mut next = SessionService::new();
        next.apply(Command::UnsentRead { texts: UnsentTexts::decode(&snapshot.unsent.encode()).unwrap() }).unwrap();
        next.apply(Command::ChatShown { key: slot.clone() }).unwrap();
        assert_eq!(next.snapshot().drafts.get(&slot).map(|draft| draft.text.as_str()), Some(stays));
    }
}

/// A model of the provider `of`, which is who is paid.
fn model(of: &str) -> EngineModelRef {
    EngineModelRef { provider_id: ProviderId::new(of).unwrap(), model_id: ModelId::new("fast").unwrap() }
}

/// The user presses, and a new chat goes on the model of `mine` then.
fn presses(sessions: &SessionService) -> Question {
    sessions.press_to_ask((ASKS.to_owned(), vec![file()]), (Some(model("mine")), None), Some(true))
}

/// The folder of `question` was found, and a new chat goes on the model of `theirs` by now.
fn is_found(sessions: &mut SessionService, slot: &DraftKey, question: Question, ids: &SequentialIdMint) {
    sessions.lift_to_ask(slot, question, session(CHAT));
    assert!(sessions.is_sent_by_its_press(slot));
    let now = (Some(model("theirs")), None, true);
    sessions.prepare_outgoing_submission(slot, now, dir(), PromptDelivery::Queue, ids, &[]).unwrap();
    assert_eq!(sessions.lower(), Some(session(CHAT)));
}

/// The user presses, and somebody signs in while the folder is looked up: another account, the same one again, or it is
/// over. None of them pressed. It is in the composer of its chat, and the press that sends it from there says who pays.
#[test]
fn a_question_pressed_under_another_sign_in_goes_out_with_the_next_press_only() {
    let next: [fn() -> Option<AccountId>; 3] = [|| account("b"), || account("a"), || None];
    for (has, next) in ["", "half a thought"].into_iter().flat_map(|has| next.map(|next| (has, next()))) {
        let what = format!("{has:?}, {next:?}");
        let ((mut sessions, slot), ids) = (new_chat(has), SequentialIdMint::default());
        let asked = key(1, Some(CHAT));
        signs_in(&mut sessions, account("a"));
        let question = presses(&sessions);
        signs_in(&mut sessions, next.clone());
        let had = composer(&sessions, &slot);
        is_found(&mut sessions, &slot, question, &ids);
        assert!(sessions.snapshot().outgoing.is_empty(), "{what}: {:?}", sessions.snapshot().outgoing);
        assert_eq!(sessions.take_returned_queued(), std::slice::from_ref(&asked), "{what}: the user is told");
        assert_eq!(composer(&sessions, &slot), had, "{what}");
        let back = sessions.snapshot().drafts.get(&asked).cloned().unwrap_or_default();
        assert_eq!((back.text.as_str(), back.attachments), (ASKS, vec![file()]), "{what}");

        let choice = (Some(model("theirs")), None, true);
        sessions.prepare_outgoing_submission(&asked, choice, dir(), PromptDelivery::Queue, &ids, &[]).unwrap();
        let sent: Vec<_> = sessions.snapshot().outgoing.values().collect();
        let [sent] = &sent[..] else { panic!("{what}: {sent:?}") };
        assert_eq!((&sent.whose, &sent.submission.session_id), (&Whose::Of(next), &Some(session(CHAT))), "{what}");
    }
}

/// The user ends the application while the engine that is to get their question still starts. No engine was told of its
/// chat, so no list has that in the next run: the question is in the new chat then, whole, beside what they were writing
/// there, and goes out from there. Red before: it was kept in a chat nobody could open.
#[test]
fn a_question_no_engine_was_told_of_is_in_the_new_chat_of_the_next_run() {
    for has in ["", "half a thought"] {
        let ((mut sessions, slot), ids) = (new_chat(has), SequentialIdMint::default());
        let question = presses(&sessions);
        is_found(&mut sessions, &slot, question, &ids);
        assert_eq!(sessions.snapshot().outgoing.len(), 1, "{has}: it waits for its engine");

        let mut next = SessionService::new();
        let texts = UnsentTexts::decode(&sessions.snapshot().unsent.encode()).unwrap();
        next.apply(Command::UnsentRead { texts }).unwrap();
        next.apply(Command::ChatShown { key: slot.clone() }).unwrap();
        let written = next.snapshot().drafts.get(&slot).cloned().unwrap_or_default();
        if !has.is_empty() {
            let beside = next.snapshot().set_aside(&slot);
            let [beside] = &beside[..] else { panic!("{has}: {beside:?}") };
            assert_eq!((written.text.as_str(), beside.said.text.as_str()), (has, ASKS));
            assert_eq!(beside.said.attachments, vec![file()]);
            continue;
        }
        assert_eq!((written.text.as_str(), written.attachments), (ASKS, vec![file()]));
        let choice = (Some(model("mine")), None, true);
        next.prepare_outgoing_submission(&slot, choice, dir(), PromptDelivery::Queue, &ids, &[]).unwrap();
        let sent: Vec<_> = next.snapshot().outgoing.values().collect();
        let [sent] = &sent[..] else { panic!("{sent:?}") };
        assert_eq!((sent.submission.text.as_str(), sent.starts_chat), (ASKS, true), "as any other of a new chat");
    }
}

/// The user sends the first message of a chat, looks at another chat and is back, writes what comes next and a comment,
/// and the application is gone while the engine still starts. All of it is theirs: the next run has it in the new chat.
/// Red before: it was kept in a chat nobody could open.
#[test]
fn what_was_sent_and_written_in_a_chat_that_never_began_is_in_the_new_chat_of_the_next_run() {
    let ((mut sessions, slot), ids) = (new_chat("the first"), SequentialIdMint::default());
    let choice = (Some(model("mine")), None, true);
    sessions.prepare_outgoing_submission(&slot, choice, dir(), PromptDelivery::Queue, &ids, &[]).unwrap();
    let first = sessions.snapshot().outgoing.keys().next().cloned().unwrap();
    let left = sessions.leave_unsent_outgoing(&first);
    let there = DraftKey { session: left, ..slot.clone() };
    assert!(there.session.is_some());
    sessions.apply(Command::ChatShown { key: there.clone() }).unwrap();
    sessions.apply(Command::EditDraft { key: there.clone(), text: String::from("and then") }).unwrap();
    sessions.begin_comment(there, line("a.ts", ChangeSide::New, 1, true, "x"), None);
    sessions.type_comment(slot.window, String::from("why this?"));
    sessions.keep_drafts();

    let mut next = SessionService::new();
    let texts = UnsentTexts::decode(&sessions.snapshot().unsent.encode()).unwrap();
    next.apply(Command::UnsentRead { texts }).unwrap();
    next.apply(Command::ChatShown { key: slot.clone() }).unwrap();
    let beside = next.snapshot().set_aside(&slot).iter().map(|sent| sent.said.text.clone()).collect::<Vec<_>>();
    let written = next.snapshot().drafts.get(&slot).map(|draft| draft.text.clone());
    assert_eq!((written.as_deref(), beside), (Some("and then"), vec![String::from("the first")]));
    let comment = next.snapshot().writing_in(slot.window).map(|writing| writing.text.as_str());
    assert_eq!(comment, Some("why this?"));
}

/// How it is heard that an engine has the chat, or that it has none.
#[derive(Clone, Copy, Debug)]
enum Heard {
    /// Of the first message, which is asked for.
    Asked(QueuedProbe),
    /// Of what was said there: somebody opened the chat, before the message is asked for or while it is.
    Opened,
    OpenedWhileAsked,
}

/// As before, and by then the message was on the disk as going to an engine, which it never reached: the application was
/// gone in between. Nobody knows that in the next run, nor in the one after it. Until an engine says so the chat is in the
/// list, with the message on its way and what was written behind it. An engine that has no such chat, whatever it was asked
/// for, says that it never began: all of it is in the new chat, each word once, and the message is the one it was and
/// begins the chat it was to begin. One that has the message moves nothing. Red before: the chat was in no list, and what
/// came back into it was lost for the user.
#[test]
fn a_chat_that_was_to_begin_is_in_the_list_until_an_engine_has_none_and_in_the_new_chat_then() {
    let (before, on) = (EngineGeneration::new(1), EngineGeneration::new(2));
    let all = [
        Heard::Asked(QueuedProbe::NoChat),
        Heard::Opened,
        Heard::OpenedWhileAsked,
        Heard::Asked(QueuedProbe::StillQueued),
        Heard::Asked(QueuedProbe::Delivered),
    ];
    let all = all.into_iter().flat_map(|heard| [1, 2].map(|runs| (heard, runs)));
    let all = all.flat_map(|(heard, runs)| [false, true].map(|is_open| (heard, runs, is_open)));
    for ((heard, runs, is_open), has) in all.flat_map(|all| ["", "something else"].map(|has| (all, has))) {
        let what = format!("{heard:?}, {runs}, {is_open}, {has}");
        let ((mut sessions, slot), ids) = (new_chat("the first"), SequentialIdMint::default());
        signs_in(&mut sessions, account("a"));
        let choice = (Some(model("mine")), None, true);
        sessions.prepare_outgoing_submission(&slot, choice.clone(), dir(), PromptDelivery::Queue, &ids, &[]).unwrap();
        let first = sessions.snapshot().outgoing.keys().next().cloned().unwrap();
        let chat = sessions.leave_unsent_outgoing(&first).unwrap();
        let there = DraftKey { session: Some(chat.clone()), ..slot.clone() };
        sessions.apply(Command::ChatShown { key: there.clone() }).unwrap();
        sessions.apply(Command::EditDraft { key: there.clone(), text: String::from("and then") }).unwrap();
        sessions.begin_comment(there.clone(), line("a.ts", ChangeSide::New, 1, true, "x"), None);
        sessions.type_comment(slot.window, String::from("why this?"));
        sessions.begin_outgoing_step(&OutgoingStep::Save { id: first.clone(), for_engine: Some(before) });
        sessions.keep_drafts();

        let mut next = sessions;
        for _ in 0..runs {
            let texts = UnsentTexts::decode(&next.snapshot().unsent.encode()).unwrap();
            assert_eq!(texts.outgoing[&first].place, OutgoingPlace::Going { engine: before }, "{what}");
            next = SessionService::new();
            next.apply(Command::UnsentRead { texts }).unwrap();
            next.apply(Command::AccountIs(here(1, account("a")))).unwrap();
            next.apply(Command::ChatShown { key: slot.clone() }).unwrap();
        }
        let seen = |sessions: &SessionService, key: &DraftKey| {
            let snapshot = sessions.snapshot();
            let written = snapshot.drafts.get(key).map(|draft| draft.text.clone()).unwrap_or_default();
            let beside: Vec<_> = snapshot.set_aside(key).iter().map(|sent| sent.said.text.clone()).collect();
            let on_its_way: Vec<_> = snapshot.on_its_way(key).iter().map(|sent| sent.said.text.clone()).collect();
            (written, beside, on_its_way)
        };
        let is_listed = |sessions: &SessionService| {
            let chats = sessions.snapshot().chats_in(&dir(), "the first");
            chats.iter().any(|entry| entry.session == chat)
        };
        let (nothing, the_first) = (Vec::<String>::new(), vec![String::from("the first")]);
        assert_eq!(seen(&next, &slot), (String::new(), nothing.clone(), nothing.clone()), "{what}");
        assert!(is_listed(&next), "{what}: nobody else could find it");
        if !has.is_empty() {
            next.apply(Command::EditDraft { key: slot.clone(), text: has.to_owned() }).unwrap();
        }
        list(&mut next, vec![kept("ses_other", Some("Another"), 1, &dir())]);
        assert!(is_listed(&next), "{what}: the engine may have been asked before it was told of the chat");
        if is_open {
            next.apply(Command::ChatOpened { session: chat.clone(), directory: dir() }).unwrap();
            next.apply(Command::ChatShown { key: there.clone() }).unwrap();
            assert_eq!(seen(&next, &there), (String::from("and then"), nothing.clone(), the_first.clone()), "{what}");
        }

        let world = OutgoingWorld {
            now_ms: 0,
            current_engine: Some(LiveEngine { generation: on, fence_taken_back: false }),
            engines: &next.snapshot().engines,
            may_start: Some(true),
            blocked_by_call: &|_, _| false,
        };
        let steps = plan_outgoing_steps(&next.snapshot().outgoing, &world);
        let [ask @ OutgoingStep::Ask { .. }] = &steps[..] else { panic!("{what}: {steps:?}") };
        if !matches!(heard, Heard::Opened) {
            next.begin_outgoing_step(ask);
        }
        if matches!(heard, Heard::Opened | Heard::OpenedWhileAsked) {
            assert!(next.chat_never_began(&chat), "{what}");
        }
        match heard {
            Heard::Asked(found) => next.settle_outgoing_ask(&first, on, found, false, 0),
            Heard::OpenedWhileAsked => next.settle_outgoing_ask(&first, on, QueuedProbe::NoChat, false, 0),
            Heard::Opened => {}
        }
        if matches!(heard, Heard::Asked(QueuedProbe::StillQueued | QueuedProbe::Delivered)) {
            assert_eq!(next.take_never_begun(), [], "{what}");
            assert!(next.snapshot().is_admitted(&first) && is_listed(&next), "{what}");
            next.apply(Command::ChatShown { key: slot.clone() }).unwrap();
            assert_eq!(seen(&next, &slot), (has.to_owned(), nothing.clone(), nothing.clone()), "{what}");
            next.apply(Command::ChatShown { key: there.clone() }).unwrap();
            let (written, beside, _) = seen(&next, &there);
            assert_eq!((written.as_str(), beside), ("and then", nothing), "{what}");
            assert!(!next.chat_never_began(&chat), "{what}: one that was there is gone, and with it what was written");
            continue;
        }

        // Each window that showed the chat is in its new one, and all of them show what is there now.
        assert_eq!(next.take_never_begun(), std::slice::from_ref(&chat), "{what}");
        assert!(!is_listed(&next), "{what}");
        next.apply(Command::ChatShown { key: slot.clone() }).unwrap();
        let other = DraftKey { window: WindowId::new(2), ..slot.clone() };
        let written = if has.is_empty() {
            "and then"
        } else {
            // What the user has in the new chat stays there. The other one is for the next.
            next.apply(Command::ChatShown { key: other.clone() }).unwrap();
            assert_eq!(seen(&next, &other).0, "and then", "{what}");
            has
        };
        assert_eq!(seen(&next, &slot), (written.to_owned(), the_first, nothing), "{what}");
        let comment = next.snapshot().writing_in(slot.window).map(|writing| writing.text.as_str());
        assert_eq!(comment, Some("why this?"), "{what}");
        let is_kept = next.snapshot().unsent.encode();
        assert!(!next.chat_never_began(&chat), "{what}: it was said already");
        assert_eq!(next.snapshot().unsent.encode(), is_kept, "{what}");

        next.lift(&slot, &InboxItemId::new(first.as_str()).unwrap(), None).unwrap();
        let again = next.prepare_outgoing_submission(&slot, choice, dir(), PromptDelivery::Queue, &ids, &[]).unwrap();
        next.lower();
        let sent = &next.snapshot().outgoing[&again];
        assert_eq!((&again, sent.submission.session_id.as_ref()), (&first, Some(&chat)), "{what}");
        assert_eq!((&sent.key, sent.starts_chat), (&slot, true), "{what}");
        assert_eq!(seen(&next, &slot).0, written, "{what}");
    }
}

/// The first message was handed over, nobody heard what became of it, and the engine says that it does not have it; or that
/// engine ended before it was given the message. The application is gone before the user or another engine goes on with it,
/// and nobody asks for it in the next run. The user finds it all the same: it is in the new chat, or its chat is in the
/// list, and in the new chat once an engine has none. Red before: it was in neither.
#[test]
fn what_was_to_begin_a_chat_and_to_go_out_again_is_found_in_the_next_run() {
    for is_handed_over in [true, false] {
        let ((mut sessions, slot), ids) = (new_chat("the first"), SequentialIdMint::default());
        let (choice, on) = ((Some(model("mine")), None, true), EngineGeneration::new(1));
        sessions.prepare_outgoing_submission(&slot, choice, dir(), PromptDelivery::Queue, &ids, &[]).unwrap();
        let first = sessions.snapshot().outgoing.keys().next().cloned().unwrap();
        let chat = sessions.leave_unsent_outgoing(&first).unwrap();
        let there = DraftKey { session: Some(chat.clone()), ..slot.clone() };
        sessions.apply(Command::ChatShown { key: there.clone() }).unwrap();
        sessions.apply(Command::EditDraft { key: there, text: String::from("and then") }).unwrap();
        sessions.begin_outgoing_step(&OutgoingStep::Save { id: first.clone(), for_engine: Some(on) });
        sessions.settle_outgoing_save(&first, Some(on), true, 0);
        if is_handed_over {
            sessions.begin_outgoing_step(&OutgoingStep::Send { id: first.clone(), engine: on });
            sessions.end_outgoing_send(&first, Some(on), PromptReceipt::unanswered(), true);
            sessions.begin_outgoing_step(&OutgoingStep::Ask { id: first.clone(), engine: on, session: chat.clone() });
            sessions.settle_outgoing_ask(&first, on, QueuedProbe::Absent, false, 0);
        } else {
            sessions.begin_outgoing_step(&OutgoingStep::ResetToHere { id: first.clone() });
        }
        sessions.keep_drafts();

        let mut next = SessionService::new();
        let texts = UnsentTexts::decode(&sessions.snapshot().unsent.encode()).unwrap();
        assert!(texts.outgoing.contains_key(&first), "{is_handed_over}");
        next.apply(Command::UnsentRead { texts }).unwrap();
        if next.snapshot().chats_in(&dir(), "the first").iter().any(|entry| entry.session == chat) {
            assert!(next.chat_never_began(&chat), "{is_handed_over}");
        }
        next.apply(Command::ChatShown { key: slot.clone() }).unwrap();
        let beside: Vec<_> = next.snapshot().set_aside(&slot).iter().map(|sent| sent.said.text.clone()).collect();
        let written = next.snapshot().drafts.get(&slot).map(|draft| draft.text.clone());
        let found = (written.as_deref(), beside);
        assert_eq!(found, (Some("and then"), vec![String::from("the first")]), "{is_handed_over}");
    }
}

/// What there is of a chat the user left before an engine had it, when the application ends.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Remains {
    /// The first message is in its draft, and nobody knows whether an engine has it.
    Unanswered,
    /// It is there because the engine refused it.
    Refused,
    /// It is there because the user took it back.
    TakenBack,
    /// The user removed it and is writing a comment.
    Comment,
    /// The user removed it.
    Nothing,
}

/// The first message of a new chat goes out after the user left that, and is back in its draft: nothing waits there any
/// more, and no engine has named the chat. What the user has there is found in every next run all the same, whenever the
/// application ended: the chat is in the list with it until an engine says something about it. One that has none says that
/// it never began, and all of it is in the new chat, once; one that has it leaves everything where it is. A chat with
/// nothing in it is let go. Red before: only a message that still waited said that there was such a chat, so what was back
/// in its draft was in no list.
#[test]
fn what_is_written_in_a_chat_no_engine_has_named_is_found_in_every_next_run() {
    let all = [Remains::Unanswered, Remains::Refused, Remains::TakenBack, Remains::Comment, Remains::Nothing];
    let all = all.into_iter().flat_map(|remains| [1, 2].map(|runs| (remains, runs)));
    for ((remains, runs), is_there) in all.flat_map(|all| [false, true].map(|is_there| (all, is_there))) {
        let what = format!("{remains:?}, {runs}, the engine has it: {is_there}");
        let ((mut sessions, slot), ids) = (new_chat("the first"), SequentialIdMint::default());
        let (choice, on) = ((Some(model("mine")), None, true), EngineGeneration::new(1));
        let first =
            sessions.prepare_outgoing_submission(&slot, choice, dir(), PromptDelivery::Queue, &ids, &[]).unwrap();
        let chat = sessions.leave_unsent_outgoing(&first).unwrap();
        let there = DraftKey { session: Some(chat.clone()), ..slot.clone() };
        sessions.apply(Command::ChatShown { key: there.clone() }).unwrap();
        match remains {
            Remains::Unanswered | Remains::Refused => {
                sessions.begin_outgoing_step(&OutgoingStep::Save { id: first.clone(), for_engine: Some(on) });
                sessions.settle_outgoing_save(&first, Some(on), true, 0);
                sessions.begin_outgoing_step(&OutgoingStep::Send { id: first.clone(), engine: on });
                let refused = || PromptReceipt::from(definite(DefiniteSendError::Conflict));
                let is_unanswered = remains == Remains::Unanswered;
                let receipt = if is_unanswered { PromptReceipt::unanswered() } else { refused() };
                sessions.end_outgoing_send(&first, Some(on), receipt, true);
            }
            Remains::TakenBack => {
                assert!(sessions.set_outgoing_wish(&first, OutgoingWish::BackToDraft), "{what}");
                sessions.finish_outgoing_return_to_draft(&first);
            }
            Remains::Comment | Remains::Nothing => {
                assert!(sessions.set_outgoing_wish(&first, OutgoingWish::Drop), "{what}");
                sessions.finish_outgoing_drop(&first);
            }
        }
        if remains == Remains::Comment {
            sessions.begin_comment(there.clone(), line("a.ts", ChangeSide::New, 1, true, "x"), None);
            sessions.type_comment(slot.window, String::from("why this?"));
        }
        sessions.keep_drafts();

        let is_listed = |sessions: &SessionService| {
            let chats = sessions.snapshot().chats_in(&dir(), "the first");
            chats.iter().any(|entry| entry.session == chat)
        };
        let is_kept = |sessions: &SessionService| {
            let texts = UnsentTexts::decode(&sessions.snapshot().unsent.encode()).unwrap();
            texts.unproven.contains_key(&chat)
        };
        let mut next = sessions;
        for _ in 0..runs {
            let texts = UnsentTexts::decode(&next.snapshot().unsent.encode()).unwrap();
            assert_eq!(texts.outgoing.contains_key(&first), remains == Remains::Unanswered, "{what}");
            next = SessionService::new();
            next.apply(Command::UnsentRead { texts }).unwrap();
            next.apply(Command::ChatShown { key: slot.clone() }).unwrap();
            let is_found = remains != Remains::Nothing;
            assert_eq!((is_listed(&next), is_kept(&next)), (is_found, is_found), "{what}");
        }
        if is_there {
            list(&mut next, vec![kept(chat.as_str(), Some("The first"), 1, &dir())]);
        }
        assert_eq!(next.chat_never_began(&chat), !is_there && remains != Remains::Nothing, "{what}");
        assert_eq!((is_listed(&next), is_kept(&next)), (is_there, false), "{what}");

        let (has, has_not) = if is_there { (&there, &slot) } else { (&slot, &there) };
        let written = |sessions: &mut SessionService, key: &DraftKey| {
            sessions.apply(Command::ChatShown { key: key.clone() }).unwrap();
            let snapshot = sessions.snapshot();
            let beside = snapshot.set_aside(key).len();
            let comment = snapshot.writing_in(key.window).filter(|writing| writing.draft == *key);
            let draft = snapshot.drafts.get(key).map(|draft| draft.text.clone()).unwrap_or_default();
            (draft, beside, comment.map(|writing| writing.text.clone()))
        };
        let expected = match remains {
            Remains::Unanswered | Remains::Refused | Remains::TakenBack => (String::from("the first"), 0, None),
            Remains::Comment => (String::new(), 0, Some(String::from("why this?"))),
            Remains::Nothing => (String::new(), 0, None),
        };
        assert_eq!(written(&mut next, has_not), (String::new(), 0, None), "{what}");
        assert_eq!(written(&mut next, has), expected, "{what}");
        assert_eq!(elsewhere(&mut next, &slot), None, "{what}: once");
    }
}

/// While the sign-in is the same it goes out for whoever pressed, on the model that was there then: another one that new
/// chats go on by now may be paid by somebody else. Before anybody knows who is signed in it is of whoever that is.
#[test]
fn a_question_goes_out_as_it_was_pressed_while_its_sign_in_lasts() {
    for (known, since, goes) in [
        (true, &[1][..], true),
        (false, &[], true),
        (false, &[1], true),
        // Another one signed in before the folder was found.
        (false, &[1, 2], false),
    ] {
        let what = format!("{known}, {since:?}");
        let ((mut sessions, slot), ids) = (new_chat("half a thought"), SequentialIdMint::default());
        let signs = |sessions: &mut SessionService, epoch: u64| {
            let who = if epoch == 1 { "a" } else { "b" };
            sessions.apply(Command::AccountIs(here(epoch, account(who)))).unwrap();
        };
        if known {
            signs(&mut sessions, 1);
        }
        let question = presses(&sessions);
        since.iter().for_each(|epoch| signs(&mut sessions, *epoch));
        is_found(&mut sessions, &slot, question, &ids);
        let sent: Vec<_> = sessions.snapshot().outgoing.values().collect();
        assert_eq!(sent.len(), usize::from(goes), "{what}");
        for sent in sent {
            assert_eq!(sent.decided_model(), Some((&model("mine"), None)), "{what}");
            let whose = if since.is_empty() { Whose::Now } else { Whose::Of(account("a")) };
            assert_eq!(sent.whose, whose, "{what}");
        }
    }
}

/// Two presses are one question while the first one waits. The press of whoever signed in since is their own, and so is
/// one about something else.
#[test]
fn a_press_is_the_same_question_for_the_same_sign_in_only() {
    let (mut sessions, _) = new_chat("");
    signs_in(&mut sessions, account("a"));
    let before = presses(&sessions);
    assert!(sessions.is_asked_already(&before, &presses(&sessions)));
    let other = sessions.press_to_ask((String::from("And that."), Vec::new()), (None, None), None);
    assert!(!sessions.is_asked_already(&before, &other));
    signs_in(&mut sessions, account("b"));
    assert!(!sessions.is_asked_already(&before, &presses(&sessions)));
}
