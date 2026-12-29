//! From the press on a message is fixed: what is typed then is the next one, and what does not arrive is before it
//! again.

use std::collections::BTreeSet;
use std::sync::Mutex;

use codepuppy_contracts::entities::{EngineGeneration, InboxItemId, MessageId, SessionId};
use codepuppy_contracts::models::{EngineModelRef, ModelId, ModelKey, ModelSource, ProviderId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::SequentialIdMint;
use codepuppy_contracts::primitives::AmbiguousCause;
use codepuppy_contracts::session::{
    DefiniteSendError, PromptAdmission, PromptDelivery, PromptPartSnapshotV1, PromptSubmissionSnapshot,
};

use super::timeline::live;
use super::{ScriptedEngine, account, ambiguous, definite, dir, here, key, session, signs_in};
use crate::composer::{ENGINE_AGENT, Mention, Mentioned, PLAN_AGENT, Picked, Then};
use crate::dock::{InboxEvent, QueuedPrompt};
use crate::outgoing::OutgoingStep;
use crate::prompt::PromptOrigin;
use crate::service::{PreparedPrompt, PromptReceipt, SessionService, SubmitOutcome};
use crate::timeline::{EventSeq, HistoryExecution, HistorySnapshot, MessageRole, TimelineEvent};
use crate::{
    AttachmentRef, Command, Draft, DraftKey, LastAgent, LastModel, ModelPick, PromptReconcilePort, PromptTransportPort,
    ReconcileOutcome, UnsentTexts,
};

/// The user types `text` behind what the composer of `key` shows.
fn types(sessions: &mut SessionService, key: &DraftKey, text: &str) {
    sessions.apply(Command::AppendToDraft { key: key.clone(), typed: text.to_owned() }).unwrap();
}

fn says(sessions: &mut SessionService, key: &DraftKey, text: &str) {
    sessions.apply(Command::EditDraft { key: key.clone(), text: text.to_owned() }).unwrap();
}

/// What the composer of `key` shows.
fn shown(sessions: &SessionService, key: &DraftKey) -> String {
    sessions.snapshot().drafts.get(key).map(|draft| draft.text.clone()).unwrap_or_default()
}

/// What a press puts into the composer stands behind what was written there, and once.
#[test]
fn what_a_press_adds_keeps_what_was_written() {
    let mut sessions = SessionService::new();
    let key = key(3, None);
    let adds = |sessions: &mut SessionService| {
        let words = String::from("请读取附件「合同.pdf」");
        sessions.apply(Command::AddToDraft { key: key.clone(), words }).unwrap();
        shown(sessions, &key)
    };
    assert_eq!(adds(&mut sessions), "请读取附件「合同.pdf」");
    assert_eq!(adds(&mut sessions), "请读取附件「合同.pdf」", "a second press asks for nothing else");
    says(&mut sessions, &key, "先看第三条");
    assert_eq!(adds(&mut sessions), "先看第三条\n\n请读取附件「合同.pdf」");
    types(&mut sessions, &key, "\n");
    assert_eq!(adds(&mut sessions), "先看第三条\n\n请读取附件「合同.pdf」\n");
}

fn attach(sessions: &mut SessionService, key: &DraftKey, name: &str) {
    let attachment = AttachmentRef { mime: String::new(), url: format!("file:///{name}"), filename: None };
    sessions.apply(Command::AttachToDraft { key: key.clone(), attachment, content: None }).unwrap();
}

fn files(sessions: &SessionService, key: &DraftKey) -> Vec<String> {
    let draft = sessions.snapshot().drafts.get(key);
    draft.into_iter().flat_map(|draft| draft.attachments.iter().map(|file| file.url.clone())).collect()
}

fn press(sessions: &mut SessionService, key: &DraftKey, ids: &SequentialIdMint) -> PreparedPrompt {
    sessions.prepare_prompt_submission(key, dir(), PromptOrigin::Composer, ids).unwrap()
}

/// The chat of `key` once a message made it `sent`'s.
fn chat_of(key: &DraftKey, sent: &PreparedPrompt) -> DraftKey {
    DraftKey { session: sent.submission().session_id.clone(), ..key.clone() }
}

#[test]
fn what_is_typed_after_the_press_is_the_next_message() {
    let ids = SequentialIdMint::default();
    for chat in [key(1, Some("ses_1")), key(1, None)] {
        for is_handed_over in [false, true] {
            let mut sessions = SessionService::new();
            types(&mut sessions, &chat, "said");
            attach(&mut sessions, &chat, "a");
            let sent = press(&mut sessions, &chat, &ids);
            let (submission, bound) = (sent.submission().clone(), chat_of(&chat, &sent));
            let mut waits = Some(sent);
            if is_handed_over {
                sessions.begin_prompt_submission(waits.take().unwrap());
            }
            types(&mut sessions, &chat, "next");
            attach(&mut sessions, &chat, "b");
            waits.into_iter().for_each(|sent| sessions.begin_prompt_submission(sent));
            assert_eq!(sessions.snapshot().composed_submission(&bound), None, "the composer is about the next one");
            assert_eq!(sessions.snapshot().on_its_way(&bound).len(), 1);
            sessions.settle_prompt_submission(&submission.message_id, PromptAdmission::Admitted.into()).unwrap();
            assert_eq!((submission.text.as_str(), submission.parts.len()), ("said", 1));
            assert_eq!(shown(&sessions, &bound), "next", "{chat:?}, handed over: {is_handed_over}");
            assert_eq!(files(&sessions, &bound), ["file:///b"]);
        }
    }
}

/// A message that comes back into a new chat whose window is closed is in the next new chat. One that another window
/// has already does not begin with it, but shows it until then.
#[test]
fn what_comes_back_into_a_closed_new_chat_is_in_the_next_one() {
    let ids = SequentialIdMint::default();
    let (mut sessions, chat, other) = (SessionService::new(), key(1, None), key(2, None));
    sessions.apply(Command::ChatShown { key: other.clone() }).unwrap();
    types(&mut sessions, &chat, "said");
    let sent = press(&mut sessions, &chat, &ids);
    let message = sent.submission().message_id.clone();
    sessions.begin_prompt_submission(sent);
    sessions.apply(Command::WindowClosed { window: chat.window }).unwrap();
    let unknown = PromptReceipt::from(ambiguous(AmbiguousCause::Transport));
    let unknown = PromptReceipt { probed: Some(ReconcileOutcome::StillUnknown), ..unknown };
    sessions.settle_prompt_submission(&message, unknown).unwrap();
    sessions.keep_drafts();
    assert_eq!(shown(&sessions, &other), "");
    assert_eq!(beside(&sessions, &other), [("said".to_owned(), Vec::new())]);
    assert_eq!(sessions.snapshot().submissions[&message].key, chat, "it is given up with its window");
    let next = key(3, None);
    sessions.apply(Command::ChatShown { key: next.clone() }).unwrap();
    assert_eq!((shown(&sessions, &other), shown(&sessions, &next)), (String::new(), String::from("said")));
    assert_eq!(sessions.snapshot().submissions[&message].key, next);
}

/// The user takes everything out of the composer of `key`, which is looked after as the host does it.
fn empties(sessions: &mut SessionService, key: &DraftKey) {
    says(sessions, key, "");
    sessions.apply(Command::SetDraftAttachments { key: key.clone(), attachments: Vec::new() }).unwrap();
    sessions.keep_drafts();
}

/// What the messages say that are set aside in the chat of `key`, and what is attached to them.
fn beside(sessions: &SessionService, key: &DraftKey) -> Vec<(String, Vec<String>)> {
    let aside = sessions.snapshot().set_aside(key).into_iter();
    let files = |said: &Draft| said.attachments.iter().map(|file| file.url.clone()).collect();
    aside.map(|aside| (aside.said.text.clone(), files(aside.said))).collect()
}

/// The user empties the composer of `key`, which stays empty, and goes to that chat once more.
fn empties_and_comes_back(sessions: &mut SessionService, key: &DraftKey) {
    let before = beside(sessions, key);
    empties(sessions, key);
    assert_eq!((shown(sessions, key).as_str(), beside(sessions, key)), ("", before), "it is what the user removed");
    sessions.apply(Command::ChatShown { key: key.clone() }).unwrap();
}

/// What was typed since stays as it is. The message is beside it, whole, and in the composer once the chat is shown
/// with nothing there.
#[test]
fn what_does_not_arrive_waits_beside_what_was_typed_since() {
    let ids = SequentialIdMint::default();
    let refused = || Some(PromptReceipt::from(definite(DefiniteSendError::Conflict)));
    let unknown = || {
        let nobody_knows = PromptReceipt::from(ambiguous(AmbiguousCause::Transport));
        Some(PromptReceipt { probed: Some(ReconcileOutcome::StillUnknown), ..nobody_knows })
    };
    for (chat, receipt) in [(Some("ses_1"), refused()), (None, refused()), (Some("ses_1"), unknown()), (None, None)] {
        let (mut sessions, chat) = (SessionService::new(), key(1, chat));
        types(&mut sessions, &chat, "said");
        attach(&mut sessions, &chat, "a");
        let sent = press(&mut sessions, &chat, &ids);
        let message = sent.submission().message_id.clone();
        sessions.begin_prompt_submission(sent);
        types(&mut sessions, &chat, "next");
        attach(&mut sessions, &chat, "b");
        match receipt {
            Some(receipt) => drop(sessions.settle_prompt_submission(&message, receipt).unwrap()),
            None => sessions.prompt_not_sent(&message),
        }
        sessions.keep_drafts();
        assert_eq!((shown(&sessions, &chat).as_str(), files(&sessions, &chat)), ("next", vec!["file:///b".into()]));
        assert_eq!(beside(&sessions, &chat), [("said".to_owned(), vec!["file:///a".to_owned()])]);
        empties_and_comes_back(&mut sessions, &chat);
        assert_eq!((shown(&sessions, &chat).as_str(), files(&sessions, &chat)), ("said", vec!["file:///a".into()]));
        assert_eq!(beside(&sessions, &chat), []);
    }
    let (mut sessions, chat) = (SessionService::new(), key(1, None));
    types(&mut sessions, &chat, "said");
    let sent = press(&mut sessions, &chat, &ids);
    types(&mut sessions, &chat, "next");
    sessions.give_back(sent);
    assert_eq!(shown(&sessions, &chat), "next", "no engine came up for it");
    empties_and_comes_back(&mut sessions, &chat);
    assert_eq!(shown(&sessions, &chat), "said");
}

/// The chat shows what left the composer until the engine reports it: one that is not handed over yet waits, and so
/// does whatever has the turn that runs or another message before it.
#[test]
fn what_is_on_its_way_stands_in_the_chat_until_the_engine_reports_it() {
    use crate::OnItsWayPlace;
    let shows = |sessions: &SessionService, chat: &DraftKey| {
        let sent = sessions.snapshot().on_its_way(chat).into_iter();
        sent.map(|sent| (sent.said.text.clone(), sent.place, sent.waits)).collect::<Vec<_>>()
    };
    let of = |text: &str, place, waits| (text.to_owned(), place, waits);
    let ids = SequentialIdMint::default();
    let (mut sessions, chat) = (SessionService::new(), key(1, Some("ses_1")));
    let send = |sessions: &mut SessionService, text| {
        types(sessions, &chat, text);
        press(sessions, &chat, &ids)
    };
    let first = send(&mut sessions, "one");
    assert_eq!(shows(&sessions, &chat), [of("one", OnItsWayPlace::InChat, true)], "no engine has it");
    let message = first.submission().message_id.clone();
    sessions.begin_prompt_submission(first);
    assert_eq!(shows(&sessions, &chat), [of("one", OnItsWayPlace::InChat, false)]);
    let second = send(&mut sessions, "two");
    let later = second.submission().message_id.clone();
    sessions.begin_prompt_submission(second);
    assert_eq!(
        shows(&sessions, &chat),
        [of("one", OnItsWayPlace::InChat, false), of("two", OnItsWayPlace::InChat, true)]
    );

    let heard = |sessions: &mut SessionService, seq, event| {
        sessions.apply_live_event(session("ses_1"), live(1, seq, event));
    };
    let echo = TimelineEvent::MessageStarted { message_id: message, role: MessageRole::User, turn_id: None };
    heard(&mut sessions, 1, echo);
    assert_eq!(shows(&sessions, &chat), [of("two", OnItsWayPlace::InChat, false)]);
    heard(&mut sessions, 2, TimelineEvent::ExecutionStarted { turn_id: None });
    assert_eq!(
        shows(&sessions, &chat),
        [of("two", OnItsWayPlace::InQueue, true)],
        "the turn that runs puts it in the queue"
    );
    let queued = QueuedPrompt {
        id: InboxItemId::new(later.as_str()).unwrap(),
        text: String::from("two"),
        files: Vec::new(),
        delivery: PromptDelivery::Queue,
    };
    heard(&mut sessions, 3, TimelineEvent::Inbox(InboxEvent::Enqueued { item: queued }));
    assert_eq!(shows(&sessions, &chat), [], "it stands in the queue of the engine");

    // The engine answers a command when that is done, and calls its message as it likes.
    let mut sessions = SessionService::new();
    let id = send(&mut sessions, "/deploy now").submission().message_id.clone();
    let on = EngineGeneration::new(1);
    let goes = OutgoingStep::Send { id: id.clone(), engine: on };
    sessions.begin_outgoing_step(&goes);
    let look = crate::composer::SentCommand { name: "deploy".into(), ..Default::default() };
    let look = PromptReceipt::held_back(crate::service::HeldBack::Command(look));
    sessions.end_outgoing_send(&id, Some(on), look, true);
    sessions.begin_outgoing_step(&OutgoingStep::Save { id: id.clone(), for_engine: Some(on) });
    sessions.settle_outgoing_save(&id, Some(on), true, 0);
    sessions.begin_outgoing_step(&goes);
    assert_eq!(shows(&sessions, &chat), [of("/deploy now", OnItsWayPlace::InChat, false)]);
    let _behind = send(&mut sessions, "behind call");
    assert_eq!(
        shows(&sessions, &chat),
        [of("/deploy now", OnItsWayPlace::InChat, false), of("behind call", OnItsWayPlace::InQueue, true)],
        "a follow-up behind a running slash call waits in the queue"
    );
    heard(&mut sessions, 1, TimelineEvent::ExecutionStarted { turn_id: None });
    assert_eq!(
        shows(&sessions, &chat),
        [of("behind call", OnItsWayPlace::InQueue, true)],
        "the turn that runs is the command's own; what waits behind it stays in the queue"
    );
}

/// A command stands on its way until the engine took it in. The turn of another message says nothing of that, neither
/// one that runs already nor one that begins while the command is looked after, written down or held up by the disk.
#[test]
fn a_command_is_on_its_way_until_the_engine_took_it_in() {
    use crate::OnItsWayPlace;
    use crate::composer::SentCommand;
    use crate::service::HeldBack;

    let on = EngineGeneration::new(1);
    let shows = |sessions: &SessionService, chat: &DraftKey| {
        let sent = sessions.snapshot().on_its_way(chat).into_iter();
        sent.map(|sent| (sent.said.text.clone(), sent.place, sent.waits)).collect::<Vec<_>>()
    };
    let heard = |sessions: &mut SessionService, seq, event| {
        sessions.apply_live_event(session("ses_1"), live(1, seq, event));
    };
    let waits = [(String::from("/review"), OnItsWayPlace::InQueue, true)];
    for takes_in in ["a message in the queue", "a message in the chat", "a turn"] {
        let (mut sessions, chat, ids) = (SessionService::new(), key(1, Some("ses_1")), SequentialIdMint::default());
        types(&mut sessions, &chat, "one");
        let one = press(&mut sessions, &chat, &ids);
        let first = one.submission().message_id.clone();
        sessions.begin_prompt_submission(one);
        sessions.settle_prompt_submission(&first, PromptAdmission::Admitted.into()).unwrap();
        let started = |turn: &str| TimelineEvent::ExecutionStarted {
            turn_id: Some(codepuppy_contracts::entities::TurnId::new(turn).unwrap()),
        };
        let echo = TimelineEvent::MessageStarted { message_id: first.clone(), role: MessageRole::User, turn_id: None };
        heard(&mut sessions, 1, echo);
        heard(&mut sessions, 2, started(first.as_str()));

        types(&mut sessions, &chat, "/review");
        let id = press(&mut sessions, &chat, &ids).submission().message_id.clone();
        let send = OutgoingStep::Send { id: id.clone(), engine: on };
        let save = OutgoingStep::Save { id: id.clone(), for_engine: Some(on) };
        sessions.begin_outgoing_step(&save);
        sessions.settle_outgoing_save(&id, Some(on), true, 0);
        sessions.begin_outgoing_step(&send);
        assert_eq!(shows(&sessions, &chat), waits, "{takes_in}: its chat is looked at");
        let look = SentCommand { name: "review".into(), messages: [first.to_string()].into(), ..Default::default() };
        sessions.end_outgoing_send(&id, Some(on), PromptReceipt::held_back(HeldBack::Command(look)), true);
        assert_eq!(shows(&sessions, &chat), waits, "{takes_in}: it is to be written down");
        sessions.begin_outgoing_step(&save);
        sessions.settle_outgoing_save(&id, Some(on), false, 0);
        assert_eq!(shows(&sessions, &chat), waits, "{takes_in}: the disk did not take it");
        heard(&mut sessions, 3, TimelineEvent::ExecutionIdle);
        heard(&mut sessions, 4, started("msg_of_the_engine"));
        assert_eq!(shows(&sessions, &chat), waits, "{takes_in}: that turn is not its own");

        heard(&mut sessions, 5, TimelineEvent::ExecutionIdle);
        sessions.begin_outgoing_step(&save);
        sessions.settle_outgoing_save(&id, Some(on), true, 0);
        sessions.begin_outgoing_step(&send);
        let goes = shows(&sessions, &chat);
        assert_eq!(goes.len(), 1, "{takes_in}: it goes out");
        let made = "msg_made_by_the_engine";
        let event = match takes_in {
            "a turn" => started(made),
            "a message in the chat" => TimelineEvent::MessageStarted {
                message_id: MessageId::new(made).unwrap(),
                role: MessageRole::User,
                turn_id: None,
            },
            _ => TimelineEvent::Inbox(InboxEvent::Enqueued {
                item: QueuedPrompt {
                    id: InboxItemId::new(made).unwrap(),
                    text: String::from("Review the changes"),
                    files: Vec::new(),
                    delivery: PromptDelivery::Queue,
                },
            }),
        };
        heard(&mut sessions, 6, event);
        assert_eq!(shows(&sessions, &chat), [], "{takes_in}: the engine took it in");
    }
}

/// A turn that nobody says the message of begins while a command only looks at its chat, or looks at it once more. The
/// command did not go out, so it stands there on.
#[test]
fn a_command_that_was_held_back_has_not_begun() {
    use crate::composer::SentCommand;
    use crate::service::HeldBack;

    let on = EngineGeneration::new(1);
    let (mut sessions, chat, ids) = (SessionService::new(), key(1, Some("ses_1")), SequentialIdMint::default());
    let shows = |sessions: &SessionService| {
        let sent = sessions.snapshot().on_its_way(&chat).into_iter();
        sent.map(|sent| sent.said.text.clone()).collect::<Vec<_>>()
    };
    types(&mut sessions, &chat, "/review");
    let id = press(&mut sessions, &chat, &ids).submission().message_id.clone();
    let send = OutgoingStep::Send { id: id.clone(), engine: on };
    let save = OutgoingStep::Save { id: id.clone(), for_engine: Some(on) };
    for (look, seq) in [("its first look", 1), ("one more look", 3)] {
        sessions.begin_outgoing_step(&save);
        sessions.settle_outgoing_save(&id, Some(on), true, 0);
        sessions.begin_outgoing_step(&send);
        let begins = TimelineEvent::ExecutionStarted { turn_id: None };
        sessions.apply_live_event(session("ses_1"), live(1, seq, begins));
        let now = SentCommand { name: "review".into(), messages: [look.into()].into(), ..Default::default() };
        sessions.end_outgoing_send(&id, Some(on), PromptReceipt::held_back(HeldBack::Command(now)), true);
        sessions.begin_outgoing_step(&save);
        assert_eq!(shows(&sessions), ["/review"], "{look}: it is written down");
        sessions.settle_outgoing_save(&id, Some(on), false, 0);
        assert_eq!(shows(&sessions), ["/review"], "{look}: the disk did not take it");
        sessions.apply_live_event(session("ses_1"), live(1, seq + 1, TimelineEvent::ExecutionIdle));
    }
}

/// A chat in which more was said than a command keeps the ids of. What was there long before the command is no sign that
/// it began, and was not sent as it. Neither is anything where the chat does not stand any more as the command knew it.
#[test]
fn what_a_chat_had_long_before_a_command_is_none_of_it() {
    use crate::composer::{MadeKind, SentCommand};
    use crate::service::HeldBack;

    let (on, chat) = (EngineGeneration::new(1), key(1, Some("ses_1")));
    let mid = |id: &str| MessageId::new(id).unwrap();
    for taken_back_to in [None, Some("msg_9"), Some("msg_2")] {
        let (mut sessions, ids, mut seq) = (SessionService::new(), SequentialIdMint::default(), 0);
        let mut heard = |sessions: &mut SessionService, event| {
            seq += 1;
            sessions.apply_live_event(session("ses_1"), live(1, seq, event));
        };
        let said =
            |id: &str| TimelineEvent::MessageStarted { message_id: mid(id), role: MessageRole::User, turn_id: None };
        (0..=12).for_each(|at| heard(&mut sessions, said(&format!("msg_{at}"))));
        types(&mut sessions, &chat, "/review");
        let id = press(&mut sessions, &chat, &ids).submission().message_id.clone();
        let send = OutgoingStep::Send { id: id.clone(), engine: on };
        let save = OutgoingStep::Save { id: id.clone(), for_engine: Some(on) };
        let writes = |sessions: &mut SessionService| {
            sessions.begin_outgoing_step(&save);
            sessions.settle_outgoing_save(&id, Some(on), true, 0);
            sessions.begin_outgoing_step(&send);
        };
        let command = SentCommand {
            name: "review".into(),
            messages: (3..=12).map(|at| format!("msg_{at}")).collect(),
            last: [(MadeKind::Said, "msg_12".to_owned())].into(),
            ..Default::default()
        };
        writes(&mut sessions);
        let looked = PromptReceipt::held_back(HeldBack::Command(command.clone()));
        sessions.end_outgoing_send(&id, Some(on), looked, true);
        writes(&mut sessions);
        if let Some(back) = taken_back_to {
            heard(&mut sessions, TimelineEvent::HistoryCut { message_id: mid(back) });
        }
        let shows = |sessions: &SessionService| sessions.snapshot().on_its_way(&chat).len();
        assert_eq!(shows(&sessions), 1, "{taken_back_to:?}: it is on its way");
        heard(&mut sessions, said("msg_its"));
        let is_known = taken_back_to != Some("msg_2");
        assert_eq!(shows(&sessions), usize::from(!is_known), "{taken_back_to:?}: something came");

        let receipt = PromptReceipt { command: Some(command), ..PromptAdmission::Admitted.into() };
        sessions.end_outgoing_send(&id, Some(on), receipt, true);
        let sent_as = |of: &str| sessions.snapshot().sent_as(&session("ses_1"), &mid(of)).cloned();
        for before in ["msg_0", "msg_1", "msg_2", "msg_5"] {
            assert_eq!(sent_as(before), None, "{taken_back_to:?}: {before}");
        }
        assert_eq!(sent_as("msg_its"), is_known.then(|| id.clone()), "{taken_back_to:?}");
    }
}

/// Two commands went to one chat. What was there as the second one went is of the first, however much was said since. What
/// came later can be of either: it says of none that it began.
#[test]
fn what_another_command_can_have_made_is_no_sign_of_one() {
    use crate::composer::{MadeKind, SentCommand};
    use crate::service::HeldBack;

    let (on, of) = (EngineGeneration::new(1), session("ses_1"));
    for is_long_after in [false, true] {
        let (mut sessions, ids, mut seq) = (SessionService::new(), SequentialIdMint::default(), 0);
        let mut heard = |sessions: &mut SessionService, id: &str| {
            seq += 1;
            let message_id = MessageId::new(id).unwrap();
            let said = TimelineEvent::MessageStarted { message_id, role: MessageRole::User, turn_id: None };
            sessions.apply_live_event(session("ses_1"), live(1, seq, said));
        };
        let goes = |sessions: &mut SessionService, window: u64, text: &str, has: Vec<String>| {
            let chat = key(window, Some("ses_1"));
            types(sessions, &chat, text);
            let id = press(sessions, &chat, &ids).submission().message_id.clone();
            let last = [(MadeKind::Said, has.last().unwrap().clone())].into();
            let command =
                SentCommand { name: text[1..].into(), messages: has.into_iter().collect(), last, ..Default::default() };
            let mut looks = Some(PromptReceipt::held_back(HeldBack::Command(command)));
            for _ in ["it looks", "it goes"] {
                sessions.begin_outgoing_step(&OutgoingStep::Save { id: id.clone(), for_engine: Some(on) });
                sessions.settle_outgoing_save(&id, Some(on), true, 0);
                sessions.begin_outgoing_step(&OutgoingStep::Send { id: id.clone(), engine: on });
                looks.take().map(|looked| sessions.end_outgoing_send(&id, Some(on), looked, true));
            }
            id
        };
        let names = |from: usize| (from..=12).map(|at| format!("msg_{at}")).collect::<Vec<_>>();
        heard(&mut sessions, "msg_0");
        let first = goes(&mut sessions, 1, "/review", vec!["msg_0".into()]);
        if is_long_after {
            heard(&mut sessions, "msg_its");
            names(1).iter().for_each(|id| heard(&mut sessions, id));
        }
        goes(&mut sessions, 2, "/ask", if is_long_after { names(3) } else { vec!["msg_0".into()] });
        heard(&mut sessions, "msg_of_one");
        let snapshot = sessions.snapshot();
        let shown: Vec<_> =
            snapshot.on_its_way(&key(1, Some("ses_1"))).iter().map(|sent| sent.said.text.clone()).collect();
        let came = snapshot.command_of(&first).unwrap();
        let came = came.came_since(MadeKind::Said, snapshot.timeline(&of).unwrap().said_from_the_last());
        let (its, one) = (came.ids.iter().find(|(id, _)| *id == "msg_its"), came.ids.first());
        if is_long_after {
            assert_eq!((shown, its), (vec!["/ask".to_owned()], Some(&("msg_its", true))));
        } else {
            assert_eq!((shown, its), (vec!["/review".to_owned(), "/ask".to_owned()], None));
        }
        assert_eq!(one, Some(&("msg_of_one", false)));
    }
}

/// Nobody knows whether a message arrived, and it goes out again in another tier: until that is known it is shown in
/// the tier it may run in by now, as its chat is.
/// The engine took the message in, and nothing it reported shows it yet: neither the queue nor the chat. It is the
/// window that does, also in the next run, until one of them has it by its id.
#[test]
fn what_the_engine_has_is_shown_until_the_engine_shows_it() {
    let (mut sessions, ids, chat) = (SessionService::new(), SequentialIdMint::default(), key(1, Some("ses_1")));
    let of = session("ses_1");
    types(&mut sessions, &chat, "said");
    let sent = press(&mut sessions, &chat, &ids);
    let message = sent.submission().message_id.clone();
    sessions.begin_prompt_submission(sent);
    sessions.settle_prompt_submission(&message, PromptAdmission::Admitted.into()).unwrap();
    let shown = |sessions: &SessionService| {
        let on_its_way = sessions.snapshot().on_its_way(&chat);
        on_its_way.iter().map(|sent| (sent.said.text.clone(), sent.waits)).collect::<Vec<_>>()
    };
    assert_eq!(shown(&sessions), [(String::from("said"), false)]);

    let mut next = SessionService::new();
    next.apply(Command::UnsentRead { texts: UnsentTexts::decode(&sessions.snapshot().unsent.encode()).unwrap() })
        .unwrap();
    next.apply(Command::ChatShown { key: chat.clone() }).unwrap();
    assert_eq!(shown(&next), [(String::from("said"), true)], "it is asked for first");

    let item = InboxItemId::new(message.as_str()).unwrap();
    let queued = QueuedPrompt {
        id: item.clone(),
        text: String::from("said"),
        files: Vec::new(),
        delivery: PromptDelivery::Queue,
    };
    sessions.apply_live_event(of.clone(), live(1, 1, TimelineEvent::Inbox(InboxEvent::Enqueued { item: queued })));
    assert_eq!(shown(&sessions), [], "the queue has it");
    // Somebody else takes it out of there while this host writes down that it is there.
    let writes = OutgoingStep::Save { id: message, for_engine: Some(EngineGeneration::new(1)) };
    sessions.begin_outgoing_step(&writes);
    sessions.apply_live_event(of, live(1, 2, TimelineEvent::Inbox(InboxEvent::Cancelled { id: item })));
    assert_eq!(shown(&sessions), [], "nobody has it any more");
}

#[test]
fn a_message_sent_again_is_shown_in_the_tier_it_may_have_arrived_in() {
    let (mut sessions, chat, ids) = (SessionService::new(), key(1, Some("ses_1")), SequentialIdMint::default());
    let engine = ScriptedEngine::new([ambiguous(AmbiguousCause::Timeout)], ReconcileOutcome::StillUnknown);
    let choose = |sessions: &mut SessionService, tier| {
        sessions.apply(Command::SelectTier { key: chat.clone(), tier }).unwrap();
    };
    sessions.apply_live_event(session("ses_1"), live(1, 1, TimelineEvent::ExecutionStarted { turn_id: None }));
    choose(&mut sessions, PermissionTier::FullUnsandboxed);
    says(&mut sessions, &chat, "one");
    sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();

    choose(&mut sessions, PermissionTier::Ask);
    let again = press(&mut sessions, &chat, &ids);
    assert_eq!(Some(&again.submission().message_id), engine.sent_ids().first(), "the same message");
    let tiers = |sessions: &SessionService| {
        let now = sessions.snapshot();
        (now.on_its_way(&chat).iter().map(|sent| sent.tier).collect::<Vec<_>>(), now.submitted_tier(&chat))
    };
    let full = Some(PermissionTier::FullUnsandboxed);
    assert_eq!(tiers(&sessions), (vec![full], full), "it waits here");
    sessions.begin_prompt_submission(again);
    assert_eq!(tiers(&sessions), (vec![full], full), "it is asked for before it goes out again");
}

/// Adding, taking away and replacing are what a page asks of a draft; nobody else writes its text.
#[test]
fn a_draft_is_written_by_adding_taking_away_and_replacing() {
    let (mut sessions, chat, other) = (SessionService::new(), key(1, Some("ses_1")), key(2, Some("ses_1")));
    let delete = |sessions: &mut SessionService| {
        sessions.apply(Command::DeleteBackward { key: chat.clone() }).unwrap();
    };
    types(&mut sessions, &chat, "你");
    types(&mut sessions, &chat, "好🚀");
    delete(&mut sessions);
    assert_eq!((shown(&sessions, &chat), shown(&sessions, &other)), (String::from("你好"), String::new()));
    says(&mut sessions, &chat, "a");
    (0..2).for_each(|_| delete(&mut sessions));
    assert!(!sessions.snapshot().drafts.contains_key(&chat), "nothing is written there");
}

/// Two messages are on their way, and neither arrives. They come back one by one in the order they were said in,
/// whichever is known first.
#[test]
fn what_comes_back_is_in_the_order_it_was_said() {
    for order in [[0, 1], [1, 0]] {
        let (mut sessions, chat, ids) = (SessionService::new(), key(1, Some("ses_1")), SequentialIdMint::default());
        let sent = ["one", "two"].map(|text| {
            types(&mut sessions, &chat, text);
            let sent = press(&mut sessions, &chat, &ids);
            let message = sent.submission().message_id.clone();
            sessions.begin_prompt_submission(sent);
            message
        });
        let on_its_way = |sessions: &SessionService| {
            let sent = sessions.snapshot().on_its_way(&chat).into_iter();
            sent.map(|sent| sent.said.text.clone()).collect::<Vec<_>>()
        };
        types(&mut sessions, &chat, "three");
        assert_eq!(on_its_way(&sessions), ["one", "two"]);
        for refused in order {
            let conflict = definite(DefiniteSendError::Conflict).into();
            sessions.settle_prompt_submission(&sent[refused], conflict).unwrap();
        }
        for left in ["three", "one", "two", ""] {
            assert_eq!((shown(&sessions, &chat).as_str(), on_its_way(&sessions).len()), (left, 0));
            empties_and_comes_back(&mut sessions, &chat);
        }
    }
}

/// An engine that keeps what reaches it, and says so only while it can be heard.
#[derive(Default)]
struct Keeping {
    is_deaf: Mutex<bool>,
    is_mute: Mutex<bool>,
    has: Mutex<BTreeSet<MessageId>>,
    sent: Mutex<Vec<PromptSubmissionSnapshot>>,
}

impl PromptTransportPort for Keeping {
    fn submit(&self, submission: &PromptSubmissionSnapshot) -> PromptAdmission {
        self.sent.lock().unwrap().push(submission.clone());
        if !*self.is_deaf.lock().unwrap() {
            self.has.lock().unwrap().insert(submission.message_id.clone());
        }
        if *self.is_mute.lock().unwrap() { ambiguous(AmbiguousCause::Transport) } else { PromptAdmission::Admitted }
    }
}

impl PromptReconcilePort for Keeping {
    fn probe_admitted(&self, _: &SessionId, message: &MessageId) -> ReconcileOutcome {
        match (*self.is_mute.lock().unwrap(), self.has.lock().unwrap().contains(message)) {
            (true, _) => ReconcileOutcome::StillUnknown,
            (false, true) => ReconcileOutcome::Accepted,
            (false, false) => ReconcileOutcome::Absent,
        }
    }
}

/// "one" with a file went out and nobody heard what became of it. It is in the composer again, and "two" with another
/// was written behind it.
fn unclear(arrives: bool) -> (SessionService, Keeping, SequentialIdMint, MessageId) {
    let (mut sessions, chat, ids) = (SessionService::new(), key(1, Some("ses_1")), SequentialIdMint::default());
    let engine = Keeping { is_deaf: (!arrives).into(), is_mute: true.into(), ..Keeping::default() };
    types(&mut sessions, &chat, "one");
    attach(&mut sessions, &chat, "a");
    let sent = press(&mut sessions, &chat, &ids);
    let submission = sent.submission().clone();
    sessions.begin_prompt_submission(sent);
    let receipt = crate::service::send_prepared(&engine, &submission, None);
    let outcome = sessions.settle_prompt_submission(&submission.message_id, receipt).unwrap();
    assert!(matches!(outcome, SubmitOutcome::Unconfirmed { .. }), "{outcome:?}");
    types(&mut sessions, &chat, "\n\ntwo");
    attach(&mut sessions, &chat, "b");
    assert_eq!(shown(&sessions, &chat), "one\n\ntwo");
    (*engine.is_deaf.lock().unwrap(), *engine.is_mute.lock().unwrap()) = (false, false);
    (sessions, engine, ids, submission.message_id)
}

fn send(sessions: &mut SessionService, engine: &Keeping, ids: &SequentialIdMint) -> SubmitOutcome {
    sessions.submit_prompt(&key(1, Some("ses_1")), dir(), PromptOrigin::Composer, engine, ids).unwrap()
}

/// The text of a message nobody knows of, and what was typed since, are sent. The engine is asked for the message
/// first, and gets only what it does not have.
#[test]
fn what_nobody_knows_of_is_asked_for_before_it_is_said_again() {
    let chat = key(1, Some("ses_1"));
    let files_of = |submission: &PromptSubmissionSnapshot| {
        let url = |part: &PromptPartSnapshotV1| match part {
            PromptPartSnapshotV1::File { url, .. } => Some(url.clone()),
            _ => None,
        };
        submission.parts.iter().filter_map(url).collect::<Vec<_>>()
    };
    for (arrives, text, files) in
        [(true, "two", &["file:///b"][..]), (false, "one\n\ntwo", &["file:///a", "file:///b"][..])]
    {
        let (mut sessions, engine, ids, first) = unclear(arrives);
        let outcome = send(&mut sessions, &engine, &ids);
        assert!(matches!(outcome, SubmitOutcome::Admitted { .. }), "{outcome:?}");
        let sent = engine.sent.lock().unwrap();
        assert_eq!(
            (sent.len(), sent[1].text.as_str(), files_of(&sent[1])),
            (2, text, files.iter().map(|url| (*url).to_owned()).collect())
        );
        assert_ne!(sent[1].message_id, first, "it is another message");
        assert_eq!(shown(&sessions, &chat), "");
        assert_eq!(sessions.snapshot().is_admitted(&first), arrives);
    }

    // Nothing goes out when all of it is there. What was written behind it and taken away again was a change.
    for arrives in [true, false] {
        let (mut sessions, engine, ids, first) = unclear(arrives);
        says(&mut sessions, &chat, "one");
        sessions.apply(Command::RemoveDraftAttachment { key: chat.clone(), url: "file:///b".into() }).unwrap();
        send(&mut sessions, &engine, &ids);
        let again = engine.sent.lock().unwrap().iter().filter(|sent| sent.message_id != first).count();
        assert_eq!(again, usize::from(!arrives), "and it is another message where not");
        assert_eq!(
            (engine.sent.lock().unwrap().len(), shown(&sessions, &chat)),
            (2 - usize::from(arrives), String::new())
        );
    }

    // With nothing but another model there is nothing left to say once it is there.
    let (mut sessions, engine, ids, first) = unclear(true);
    says(&mut sessions, &chat, "one");
    sessions.apply(Command::RemoveDraftAttachment { key: chat.clone(), url: "file:///b".into() }).unwrap();
    sessions.apply(Command::SetDraftAgent { key: chat.clone(), agent: Some("reviewer".into()) }).unwrap();
    assert!(
        matches!(send(&mut sessions, &engine, &ids), SubmitOutcome::Admitted { message_id, .. } if message_id == first)
    );
    assert_eq!((engine.sent.lock().unwrap().len(), shown(&sessions, &chat)), (1, String::new()));
    assert_eq!(sessions.snapshot().submissions.len(), 0);
}

/// What arrived takes along what it carried and nothing else: a comment that was rewritten since, or a file that was
/// attached since, is still to be said. That holds whenever the engine is heard of.
#[test]
fn what_arrived_takes_along_only_what_it_carried() {
    use super::timeline::{history, message, mid};

    let chat = key(1, Some("ses_1"));
    let carried = |sent: &PromptSubmissionSnapshot| {
        let (mut notes, mut files) = (Vec::new(), Vec::new());
        for part in &sent.parts {
            match part {
                PromptPartSnapshotV1::Text { text } => {
                    notes.extend(crate::comments::said(text).1.into_iter().map(|comment| comment.note));
                }
                PromptPartSnapshotV1::File { url, .. } => files.push(url.clone()),
                _ => {}
            }
        }
        (sent.text.clone(), notes, files)
    };
    let right = Some((String::new(), vec![String::from("one, but better")], vec![String::from("file:///b")]));
    let mut wrong = Vec::new();
    for heard in [
        "as the next one asks for it",
        "while the next one waits",
        "once the next one is back",
        "before anything is sent again",
        "as the chat is read",
        "as the chat is read in the next run",
        "as the chat is read, taken back before",
    ] {
        let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
        let engine = Keeping { is_mute: true.into(), ..Keeping::default() };
        types(&mut sessions, &chat, "look");
        attach(&mut sessions, &chat, "a");
        let one = sessions.comment(&chat, super::identity::commented_line("src/a.rs"), String::from("one"));
        sessions.comment(&chat, super::identity::commented_line("src/b.rs"), String::from("two"));
        let sent = press(&mut sessions, &chat, &ids);
        let (submission, first) = (sent.submission().clone(), sent.submission().message_id.clone());
        sessions.begin_prompt_submission(sent);
        let unknown = crate::service::send_prepared(&engine, &submission, None);
        if heard == "as the chat is read, taken back before" {
            sessions.finish_outgoing_return_to_draft(&first);
        } else {
            sessions.settle_prompt_submission(&first, unknown).unwrap();
        }
        assert_eq!((shown(&sessions, &chat).as_str(), sessions.snapshot().comments_of(&chat).len()), ("look", 2));
        sessions.rewrite_comment(&chat, one, String::from("one, but better"));
        attach(&mut sessions, &chat, "b");
        *engine.is_mute.lock().unwrap() = false;

        let arrives = |sessions: &mut SessionService| {
            let admission = PromptAdmission::Admitted;
            sessions.apply(Command::AdmissionSettled { message_id: first.clone(), admission }).unwrap();
        };
        let is_read = |sessions: &mut SessionService| {
            let said = message(first.as_str(), MessageRole::User, Vec::new());
            assert_eq!(said.id, mid(first.as_str()));
            sessions.apply_history(session("ses_1"), history(1, 1, vec![said], HistoryExecution::Idle)).unwrap();
        };
        let pressed = |sessions: &mut SessionService| {
            let sent = sessions.prepare_prompt_submission(&chat, dir(), PromptOrigin::Composer, &ids).ok()?;
            Some(carried(sent.submission()))
        };
        let left = match heard {
            "as the next one asks for it" => {
                send(&mut sessions, &engine, &ids);
                engine.sent.lock().unwrap().get(1).map(carried)
            }
            "while the next one waits" => {
                let next = press(&mut sessions, &chat, &ids).submission().message_id.clone();
                arrives(&mut sessions);
                sessions.snapshot().outgoing.get(&next).map(|rec| carried(&rec.submission))
            }
            "once the next one is back" => {
                let next = press(&mut sessions, &chat, &ids);
                let id = next.submission().message_id.clone();
                sessions.begin_prompt_submission(next);
                arrives(&mut sessions);
                sessions.settle_prompt_submission(&id, definite(DefiniteSendError::Conflict).into()).ok();
                pressed(&mut sessions)
            }
            "before anything is sent again" => {
                arrives(&mut sessions);
                pressed(&mut sessions)
            }
            "as the chat is read" | "as the chat is read, taken back before" => {
                is_read(&mut sessions);
                pressed(&mut sessions)
            }
            _ => {
                sessions.keep_drafts();
                let texts = UnsentTexts::decode(&sessions.snapshot().unsent.encode()).unwrap();
                sessions = SessionService::new();
                sessions.apply(Command::UnsentRead { texts }).unwrap();
                sessions.apply(Command::ChatShown { key: chat.clone() }).unwrap();
                is_read(&mut sessions);
                pressed(&mut sessions)
            }
        };
        wrong.extend((left != right).then(|| format!("{heard}: left {left:?} right {right:?}")));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The assistant chosen for a message is that of the message: removed it goes with that one, and stays where it was chosen
/// anew since or where a later one that still waits was written with it.
#[test]
fn a_message_that_is_removed_leaves_the_assistant_of_what_was_written_since() {
    let (chat, engine) = (key(1, Some("ses_1")), EngineGeneration::new(1));
    let chooses = |sessions: &mut SessionService, on: bool| {
        let offer = crate::composer::Offer::Plan { on, enabled: true };
        let picked = crate::composer::pick("@", &offer, str::to_owned).unwrap();
        sessions.apply(Command::PickOffer { key: chat.clone(), picked }).unwrap();
    };
    let mut wrong = Vec::new();
    for place in ["here", "in the queue of the engine", "here in the next run", "here after the chats were put aside"] {
        for (since, right) in [
            ("nothing", ENGINE_AGENT),
            ("chosen again", PLAN_AGENT),
            ("another waits with it", PLAN_AGENT),
            ("one sent before it comes back", ENGINE_AGENT),
        ] {
            let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
            sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::Auto }).unwrap();
            let before = (since == "one sent before it comes back").then(|| {
                says(&mut sessions, &chat, "zero");
                let before = press(&mut sessions, &chat, &ids);
                let id = before.submission().message_id.clone();
                sessions.begin_prompt_submission(before);
                id
            });
            chooses(&mut sessions, false);
            says(&mut sessions, &chat, "one");
            let first = press(&mut sessions, &chat, &ids).submission().message_id.clone();
            let item = InboxItemId::new(first.as_str()).unwrap();
            if place == "in the queue of the engine" {
                sessions.begin_outgoing_step(&OutgoingStep::Send { id: first.clone(), engine });
                let queued = QueuedPrompt {
                    id: item.clone(),
                    text: String::from("one"),
                    files: Vec::new(),
                    delivery: PromptDelivery::Queue,
                };
                let enqueued = TimelineEvent::Inbox(InboxEvent::Enqueued { item: queued });
                sessions.apply_live_event(session("ses_1"), live(1, 1, enqueued));
            }
            match since {
                "chosen again" => [true, false].into_iter().for_each(|on| chooses(&mut sessions, on)),
                "another waits with it" => {
                    types(&mut sessions, &chat, "two");
                    press(&mut sessions, &chat, &ids);
                }
                _ => {}
            }
            if let Some(before) = &before {
                let refused = definite(DefiniteSendError::Conflict).into();
                sessions.settle_prompt_submission(before, refused).unwrap();
                assert_eq!(shown(&sessions, &chat), "zero");
            }
            says(&mut sessions, &chat, "next");
            if place == "here after the chats were put aside" {
                let mut before = SessionService::new();
                before.go_on_after(sessions);
                sessions = before;
            }
            if place == "here in the next run" {
                sessions.keep_drafts();
                let texts = UnsentTexts::decode(&sessions.snapshot().unsent.encode()).unwrap();
                sessions = SessionService::new();
                sessions.apply(Command::UnsentRead { texts }).unwrap();
                sessions.apply(Command::ChatShown { key: chat.clone() }).unwrap();
            }
            sessions.delete_waiting(&chat, &item).unwrap();
            if sessions.snapshot().outgoing.contains_key(&first) {
                sessions.finish_outgoing_drop(&first);
            }
            // The engine had the chat go on with it as it got the message.
            let right = if place == "in the queue of the engine" { PLAN_AGENT } else { right };
            let shows = sessions.works_as(&chat);
            let sent = press(&mut sessions, &chat, &ids).submission().clone();
            let left = (shows.as_str(), sent.agent.as_deref().unwrap_or(ENGINE_AGENT), sent.text.as_str());
            let right = (right, right, "next");
            wrong.extend((left != right).then(|| format!("{place}, {since}: left {left:?} right {right:?}")));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// What came back goes with its assistant once it is known to have arrived, out of the composer and out of a draft that no
/// window has.
#[test]
fn what_arrives_after_all_leaves_no_assistant_behind() {
    let (chat, next) = (key(1, Some("ses_1")), key(2, Some("ses_1")));
    for closes in ["never", "as it is on its way", "as it is back"] {
        let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
        let closed = |sessions: &mut SessionService, at: &str| {
            if closes == at {
                sessions.apply(Command::WindowClosed { window: chat.window }).unwrap();
            }
        };
        sessions.apply(Command::UnsentRead { texts: UnsentTexts::default() }).unwrap();
        sessions.apply(Command::SetDraftAgent { key: chat.clone(), agent: Some(PLAN_AGENT.to_owned()) }).unwrap();
        types(&mut sessions, &chat, "one");
        let sent = press(&mut sessions, &chat, &ids);
        let id = sent.submission().message_id.clone();
        sessions.begin_prompt_submission(sent);
        closed(&mut sessions, "as it is on its way");
        sessions.settle_prompt_submission(&id, ambiguous(AmbiguousCause::Transport).into()).unwrap();
        let writes = if closes == "as it is on its way" { &next } else { &chat };
        sessions.apply(Command::ChatShown { key: writes.clone() }).unwrap();
        types(&mut sessions, writes, "\n\ntwo");
        let shows = |sessions: &SessionService, key: &DraftKey| {
            let draft = &sessions.snapshot().drafts[key];
            (draft.text.clone(), draft.agent.clone())
        };
        assert_eq!(shows(&sessions, writes), (String::from("one\n\ntwo"), Some(PLAN_AGENT.to_owned())));
        closed(&mut sessions, "as it is back");
        let admission = PromptAdmission::Admitted;
        sessions.apply(Command::AdmissionSettled { message_id: id, admission }).unwrap();
        let writes = if closes == "as it is back" { &next } else { writes };
        sessions.apply(Command::ChatShown { key: writes.clone() }).unwrap();
        assert_eq!(shows(&sessions, writes), (String::from("two"), None), "closed: {closes}");
    }
}

/// Another engine is to get the first message while a later one that was made of it is a draft again. The user removes
/// the first: that is no word about what is in the composer, which stays as it is until the first arrives after all.
#[test]
fn a_message_that_is_removed_takes_nothing_out_of_the_one_that_was_made_of_it() {
    let chat = key(1, Some("ses_1"));
    let engine = EngineGeneration::new(1);
    let next_run = |sessions: &SessionService| {
        let mut sessions = sessions.clone();
        sessions.keep_drafts();
        let texts = UnsentTexts::decode(&sessions.snapshot().unsent.encode()).unwrap();
        let mut next = SessionService::new();
        next.apply(Command::UnsentRead { texts }).unwrap();
        next.apply(Command::ChatShown { key: chat.clone() }).unwrap();
        next
    };
    let (mut sessions, _, ids, first) = unclear(true);
    let later = press(&mut sessions, &chat, &ids);
    let id = later.submission().message_id.clone();
    sessions.begin_prompt_submission(later);
    let step = crate::outgoing::LeavingStep::Withdraw;
    sessions.snapshot.outgoing.get_mut(&first).unwrap().place = crate::OutgoingPlace::Leaving { engine, step };
    let refused = PromptReceipt::from(definite(DefiniteSendError::Conflict));
    sessions.settle_prompt_submission(&id, refused).unwrap();
    let there = |sessions: &SessionService| (shown(sessions, &chat), files(sessions, &chat));
    let mut seen = vec![there(&sessions)];
    let item = InboxItemId::new(first.as_str()).unwrap();
    assert_eq!(sessions.delete_waiting(&chat, &item), Ok(None));
    seen.extend([there(&sessions), there(&next_run(&sessions))]);
    let mut arrived = sessions.clone();
    sessions.finish_outgoing_drop(&first);
    seen.extend([there(&sessions), there(&next_run(&sessions))]);
    let whole = (String::from("one\n\ntwo"), vec![String::from("file:///a"), String::from("file:///b")]);
    assert_eq!(seen, vec![whole; 5]);

    arrived.settle_outgoing_delivered(&first);
    let left = (String::from("two"), vec![String::from("file:///b")]);
    assert_eq!([there(&arrived), there(&next_run(&arrived))], [left.clone(), left]);
}

/// The engine has the first message waiting as the one that was made of it is on its way there, and the user removes the
/// first. That the engine has all the later one says is nothing then: it goes out once the first is out of it.
#[test]
fn a_message_goes_out_once_the_one_it_says_again_is_removed() {
    use crate::TakenOut;
    use crate::outgoing::{LiveEngine, OutgoingWorld, StepOutcome, plan_outgoing_steps};

    let chat = key(1, Some("ses_1"));
    let engine = EngineGeneration::new(1);
    let (mut sessions, _, ids, first) = unclear(true);
    says(&mut sessions, &chat, "one");
    let attachment = AttachmentRef { mime: String::new(), url: String::from("file:///a"), filename: None };
    sessions.apply(Command::SetDraftAttachments { key: chat.clone(), attachments: vec![attachment] }).unwrap();
    let on =
        EngineModelRef { provider_id: ProviderId::new("codepuppy").unwrap(), model_id: ModelId::new("v5").unwrap() };
    let picks = Command::SetDraftModel { key: chat.clone(), model: Some(on), variant: None };
    sessions.apply(picks).unwrap();
    let id = press(&mut sessions, &chat, &ids).submission().message_id.clone();
    assert_ne!(id, first);
    sessions.begin_outgoing_step(&OutgoingStep::Send { id: id.clone(), engine });
    let item = InboxItemId::new(first.as_str()).unwrap();
    let queued = QueuedPrompt {
        id: item.clone(),
        text: String::from("one"),
        files: Vec::new(),
        delivery: PromptDelivery::Queue,
    };
    let enqueued = TimelineEvent::Inbox(InboxEvent::Enqueued { item: queued });
    sessions.apply_live_event(session("ses_1"), live(1, 1, enqueued));
    assert_eq!(sessions.delete_waiting(&chat, &item), Ok(None));
    let found = PromptReceipt { arrived: vec![first.clone()], ..PromptReceipt::unanswered() };
    sessions.settle_prompt_submission(&id, found).unwrap();

    let next = |sessions: &SessionService| {
        let world = OutgoingWorld {
            now_ms: 0,
            current_engine: Some(LiveEngine { generation: engine, fence_taken_back: false }),
            engines: &sessions.snapshot().engines,
            may_start: Some(true),
            blocked_by_call: &|_, _| false,
        };
        let steps = plan_outgoing_steps(&sessions.snapshot().outgoing, &world);
        steps.iter().any(
            |step| matches!(step, OutgoingStep::Save { id: of, .. } | OutgoingStep::Send { id: of, .. } if *of == id),
        )
    };
    let goes_first = next(&sessions);
    sessions.begin_outgoing_step(&OutgoingStep::TakeOut { chat: session("ses_1"), engine });
    let taken = TakenOut { gone: vec![first], is_all: true, ..TakenOut::default() };
    sessions.settle_step_outcome(StepOutcome::TakenOut { chat: session("ses_1"), engine, taken }, 0);
    let sent = sessions.snapshot().outgoing.get(&id).map(|rec| rec.submission.text.clone());
    assert_eq!((goes_first, next(&sessions), sent), (false, true, Some(String::from("one"))));
}

/// What is left of a message says where it mentions somebody by its own text, and fails with that text alone.
#[test]
fn what_is_left_of_a_message_is_a_message_of_its_own() {
    let (chat, reviewer) = (key(1, Some("ses_1")), Mentioned::Subagent { name: String::from("reviewer") });
    let (mut sessions, engine, ids, _) = unclear(true);
    let mention = Some(Mention { written: String::from("@reviewer"), of: reviewer });
    let picked = Picked { text: String::from("one\n\n@reviewer two"), mention, then: Then::Type };
    sessions.apply(Command::PickOffer { key: chat.clone(), picked }).unwrap();
    let sent = press(&mut sessions, &chat, &ids);
    let message = sent.submission().message_id.clone();
    sessions.begin_prompt_submission(sent.clone());
    let receipt = crate::send_what_did_not_arrive(&engine, &sent, |left, _| {
        assert_eq!(left.text, "@reviewer two");
        let is_agent =
            |part: &&PromptPartSnapshotV1| matches!(part, PromptPartSnapshotV1::Agent { start: 0, end: 9, .. });
        assert_eq!(left.parts.iter().filter(is_agent).count(), 1, "{:?}", left.parts);
        definite(DefiniteSendError::Conflict).into()
    });
    sessions.settle_prompt_submission(&message, receipt).unwrap();
    assert_eq!(
        (shown(&sessions, &chat).as_str(), files(&sessions, &chat)),
        ("@reviewer two", vec!["file:///b".into()])
    );
}

/// The engine says late that it has a message whose words are in the composer again. They go, and nothing else: not
/// what was typed behind them, not what the user made of them, and not the same words typed again.
#[test]
fn a_late_answer_takes_only_what_came_back() {
    let chat = key(1, Some("ses_1"));
    for (typed, left) in [
        (&[][..], "two"),
        (&["one\n\ntwo, three"][..], "two, three"),
        (&["one, but better\n\ntwo"][..], "one, but better\n\ntwo"),
        (&["", "one\n\ntwo"][..], "one\n\ntwo"),
        (&["", "one"][..], "one"),
    ] {
        let (mut sessions, _, _, first) = unclear(true);
        typed.iter().for_each(|text| says(&mut sessions, &chat, text));
        let admission = PromptAdmission::Admitted;
        sessions.apply(Command::AdmissionSettled { message_id: first, admission }).unwrap();
        assert_eq!(shown(&sessions, &chat), left, "{typed:?}");
    }

    // It comes while the text it is in is on its way again: what is given back is without it.
    let (mut sessions, _, ids, first) = unclear(true);
    let again = press(&mut sessions, &chat, &ids);
    sessions.apply(Command::AdmissionSettled { message_id: first, admission: PromptAdmission::Admitted }).unwrap();
    sessions.give_back(again);
    assert_eq!((shown(&sessions, &chat).as_str(), files(&sessions, &chat)), ("two", vec!["file:///b".into()]));
}

/// A message is not its words. The same ones sent while it waits beside the composer are another one: with its id they
/// would be gone with the first of the two that arrives.
#[test]
fn the_words_of_a_message_that_waits_are_another_message_when_they_are_sent_again() {
    let nobody_knows = PromptReceipt::from(ambiguous(AmbiguousCause::Transport));
    let nobody_knows = PromptReceipt { probed: Some(ReconcileOutcome::StillUnknown), ..nobody_knows };
    for (chat, receipt) in [
        (Some("ses_1"), definite(DefiniteSendError::Conflict).into()),
        (Some("ses_1"), nobody_knows.clone()),
        (None, nobody_knows),
    ] {
        let (mut sessions, chat, ids) = (SessionService::new(), key(1, chat), SequentialIdMint::default());
        types(&mut sessions, &chat, "go on");
        let first = press(&mut sessions, &chat, &ids);
        let id = first.submission().message_id.clone();
        sessions.begin_prompt_submission(first);
        types(&mut sessions, &chat, "go on");
        sessions.settle_prompt_submission(&id, receipt).unwrap();
        assert!(sessions.snapshot().is_aside(&id));
        let is_new = sessions.snapshot().composed_submission(&chat).is_none();
        let second = press(&mut sessions, &chat, &ids);
        assert_ne!(second.submission().message_id, id);
        assert!(is_new, "what is in the composer was not sent");
        assert!(sessions.snapshot().is_aside(&id), "it waits on");
    }
}

/// Two windows have the same chat. What is written in the one is not in the way of what the other sent, and once that
/// one is closed, what did not arrive is where the chat still is open.
#[test]
fn a_message_of_a_window_comes_back_there_or_where_its_chat_still_is() {
    let (chat, other) = (key(1, Some("ses_1")), key(2, Some("ses_1")));
    for is_closed in [false, true] {
        let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
        types(&mut sessions, &chat, "said");
        let sent = press(&mut sessions, &chat, &ids);
        types(&mut sessions, &other, "mine");
        assert_eq!(sessions.snapshot().on_its_way(&other).len(), 1, "every window shows it");
        if is_closed {
            sessions.apply(Command::WindowClosed { window: chat.window }).unwrap();
        }
        sessions.give_back(sent);
        let here = if is_closed { "" } else { "said" };
        assert_eq!((shown(&sessions, &chat).as_str(), shown(&sessions, &other).as_str()), (here, "mine"));
        assert_eq!(beside(&sessions, &other).len(), usize::from(is_closed), "a chat shows what is set aside in it");
        empties_and_comes_back(&mut sessions, &other);
        assert_eq!(shown(&sessions, &other), if is_closed { "said" } else { "" });
    }
    // Nowhere else is it open: it is the unsent text of its chat.
    let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
    types(&mut sessions, &chat, "said");
    let sent = press(&mut sessions, &chat, &ids);
    sessions.apply(Command::WindowClosed { window: chat.window }).unwrap();
    sessions.give_back(sent);
    assert_eq!(sessions.snapshot().unsent.of(chat.session.as_ref()), Some("said"));
    assert!(sessions.snapshot().drafts.is_empty());
}

/// The application ends while the first message of a chat waits or is on its way, and no engine comes up in the next
/// run: the engine has no such chat, and no window is on it. The message is where the next new chat is begun, once and whole,
/// beside what was written behind it, and the user can send it. It stays there when he begins another chat. As soon as
/// an engine says what became of it, that counts.
#[test]
fn the_first_message_of_a_chat_that_was_not_begun_is_in_the_next_new_one() {
    use crate::outgoing::{LiveEngine, OutgoingWorld, QueuedProbe, plan_outgoing_steps};

    let on = EngineGeneration::new(1);
    let went = [None, Some(QueuedProbe::Delivered), Some(QueuedProbe::Absent)].map(|found| (true, found));
    let all = went.into_iter().chain([(false, None)]);
    for (went, found, behind) in all.flat_map(|(went, found)| ["", "and then"].map(|behind| (went, found, behind))) {
        let (mut before, ids, chat) = (SessionService::new(), SequentialIdMint::default(), key(1, None));
        before.apply(Command::UnsentRead { texts: UnsentTexts::default() }).unwrap();
        types(&mut before, &chat, "first of all");
        attach(&mut before, &chat, "a");
        let sent = press(&mut before, &chat, &ids);
        let id = sent.submission().message_id.clone();
        if went {
            before.begin_outgoing_step(&OutgoingStep::Save { id: id.clone(), for_engine: Some(on) });
            before.settle_outgoing_save(&id, Some(on), true, 0);
            before.begin_outgoing_step(&OutgoingStep::Send { id: id.clone(), engine: on });
        }
        types(&mut before, &chat, behind);
        before.keep_drafts();

        let mut next = SessionService::new();
        next.apply(Command::UnsentRead { texts: UnsentTexts::decode(&before.snapshot().unsent.encode()).unwrap() })
            .unwrap();
        let windows = [key(7, None), key(8, None), key(9, None)];
        for window in &windows {
            next.apply(Command::ChatShown { key: window.clone() }).unwrap();
        }
        let seen = |sessions: &SessionService| {
            let snapshot = sessions.snapshot();
            // The chat it began in the first one, with an engine that has it.
            let begun = chat_of(&windows[0], &sent);
            let begun = snapshot.is_admitted(&id).then_some(&begun);
            let seen = windows.iter().chain(begun).flat_map(|key| {
                let on_its_way = snapshot.on_its_way(key).into_iter().map(|sent| sent.said.text.clone());
                // Every new chat shows those that nobody has.
                let beside = snapshot.set_aside(key).into_iter().filter(|_| *key == windows[0]);
                let beside = beside.map(|aside| aside.said.text.clone());
                [shown(sessions, key)].into_iter().chain(beside).chain(on_its_way).collect::<Vec<_>>()
            });
            seen.filter(|text| !text.is_empty()).collect::<Vec<String>>()
        };
        let both: Vec<_> = [behind, "first of all"].into_iter().filter(|text| !text.is_empty()).collect();
        assert_eq!(seen(&next), both, "{went} {found:?}");
        assert_eq!(next.leave_here_or_unanswered(&windows[0]), None);
        assert_eq!(seen(&next), both, "{found:?}: another new chat");
        let engine = found.map(|_| LiveEngine { generation: EngineGeneration::new(2), fence_taken_back: false });
        let world = OutgoingWorld {
            now_ms: 0,
            current_engine: engine,
            engines: &next.snapshot().engines,
            may_start: Some(false),
            blocked_by_call: &|_, _| false,
        };
        let steps = plan_outgoing_steps(&next.snapshot().outgoing, &world);
        let Some(found) = found else {
            // By hand it goes out again as the message it is.
            if behind.is_empty() {
                assert_eq!(files(&next, &windows[0]), ["file:///a"]);
                let again = press(&mut next, &windows[0], &ids);
                assert_eq!((again.submission().message_id == id, shown(&next, &windows[0])), (went, String::new()));
            }
            continue;
        };
        let [ask @ OutgoingStep::Ask { engine, .. }] = steps.as_slice() else { panic!("{steps:?}") };
        next.begin_outgoing_step(ask);
        next.settle_outgoing_ask(&id, *engine, found, false, 0);
        let is_there = found == QueuedProbe::Delivered;
        assert_eq!(next.snapshot().is_admitted(&id), is_there);
        let left: Vec<_> = both.into_iter().filter(|text| !is_there || *text == behind).collect();
        assert_eq!(seen(&next), left);
    }
}

/// A message is set aside while the next one is written. It goes out from there as it was sent the first time, or away,
/// and stays when it cannot go out. Whatever the user has in the composer, and has chosen there, is as it was.
#[test]
fn what_is_set_aside_goes_out_as_it_was_sent_or_away_and_leaves_the_composer_alone() {
    let model = |name: &str| ModelKey {
        source: ModelSource::Platform,
        provider_id: ProviderId::new("codepuppy").unwrap(),
        model_id: ModelId::new(name).unwrap(),
    };
    let on = |name: &str| ModelPick { model: model(name), variant: None };
    let nobody_knows = PromptReceipt::from(ambiguous(AmbiguousCause::Transport));
    let nobody_knows = PromptReceipt { probed: Some(ReconcileOutcome::StillUnknown), ..nobody_knows };
    let refused = PromptReceipt::from(definite(DefiniteSendError::Conflict));
    let all = [None, Some("ses_1")].into_iter().flat_map(|chat| [true, false].map(|chosen| (chat, chosen)));
    for ((chat, is_chosen), receipt) in all.flat_map(|all| [(all, refused.clone()), (all, nobody_knows.clone())]) {
        let (mut sessions, ids, key) = (SessionService::new(), SequentialIdMint::default(), key(1, chat));
        sessions.apply(Command::SelectTier { key: key.clone(), tier: PermissionTier::FullUnsandboxed }).unwrap();
        sessions.apply(Command::PickModel { key: key.clone(), pick: on("large") }).unwrap();
        let sends = |sessions: &mut SessionService, model: &str| {
            let (engine, file) = (Some(on(model).model.engine_ref()), PromptDelivery::Queue);
            sessions.prepare_outgoing_submission(&key, (engine, None, true), dir(), file, &ids, &[]).unwrap()
        };
        types(&mut sessions, &key, "said");
        attach(&mut sessions, &key, "a");
        let first = sends(&mut sessions, "large");
        let engine = EngineGeneration::new(1);
        sessions.begin_outgoing_step(&OutgoingStep::Send { id: first.clone(), engine });
        types(&mut sessions, &key, "next");
        attach(&mut sessions, &key, "b");
        sessions.settle_prompt_submission(&first, receipt.clone()).unwrap();
        if is_chosen {
            sessions.apply(Command::SelectTier { key: key.clone(), tier: PermissionTier::ReadOnly }).unwrap();
            sessions.apply(Command::PickModel { key: key.clone(), pick: on("small") }).unwrap();
        } else {
            sessions.snapshot.picked_models.remove(&key);
        }
        sessions.keep_drafts();
        let composer = |sessions: &SessionService| {
            let snapshot = sessions.snapshot();
            (snapshot.drafts.get(&key).cloned(), snapshot.tier(&key), snapshot.picked_models.get(&key).cloned())
        };
        let had = composer(&sessions);
        let is_as_it_was = [("said".to_owned(), vec!["file:///a".to_owned()])];
        assert_eq!(beside(&sessions, &key), is_as_it_was);
        let item = InboxItemId::new(sessions.snapshot().set_aside(&key)[0].message.as_str()).unwrap();
        assert_eq!(sessions.snapshot().waiting_in(&key), std::slice::from_ref(&item));

        // It cannot go out.
        sessions.lift(&key, &item, None).unwrap();
        assert_eq!((shown(&sessions, &key).as_str(), files(&sessions, &key)), ("said", vec!["file:///a".into()]));
        sessions.lower();
        assert_eq!((composer(&sessions), beside(&sessions, &key).as_slice()), (had.clone(), &is_as_it_was[..]));

        let mut taken_away = sessions.clone();
        assert!(taken_away.withdraw_aside(&key, &item));
        assert_eq!((composer(&taken_away), beside(&taken_away, &key)), (had.clone(), Vec::new()));
        assert!(taken_away.snapshot().outgoing.values().all(|sent| sent.wish == crate::OutgoingWish::Drop));
        assert!(!taken_away.withdraw_aside(&key, &item), "it is gone");

        let runs_on = on(if is_chosen { "small" } else { "the default" });
        let had_tier = had.1;
        sessions.lift(&key, &item, Some(runs_on.clone())).unwrap();
        let again = sends(&mut sessions, "large");
        sessions.lower();
        assert_eq!(composer(&sessions), had, "what comes next goes on as the page showed");
        sessions.begin_outgoing_step(&OutgoingStep::Send { id: again.clone(), engine });
        let went_on = composer(&sessions);
        assert_eq!((went_on.1, went_on.2), (had_tier, had.2));
        assert_eq!(sessions.snapshot().next_model(&key), Some((&runs_on.model.engine_ref(), None)));
        assert_eq!(beside(&sessions, &key), []);
        let sent = &sessions.snapshot().outgoing[&again];
        assert_eq!((sent.submission.text.as_str(), sent.submission.parts.len()), ("said", 1));
        assert_eq!(sent.submission.tier, Some(PermissionTier::FullUnsandboxed));
        assert_eq!(sent.submission.model, Some(on("large").model.engine_ref()));
        assert_eq!(sessions.snapshot().on_its_way(&key).len(), 1);
        // Whatever became of it, it is the message it was, by which the copies of its files are found.
        assert_eq!(again, first);
    }
}

/// A message is set aside that was sent in the widest tier, and the next one went out in a narrower one. The first goes
/// out in its own, and what is written after the two stays in the one the composer showed.
#[test]
fn a_message_from_beside_the_composer_widens_nothing_that_comes_after_it() {
    let (mut sessions, chat, ids) = (SessionService::new(), key(1, Some("ses_1")), SequentialIdMint::default());
    let chooses = |sessions: &mut SessionService, tier| {
        sessions.apply(Command::SelectTier { key: chat.clone(), tier }).unwrap();
    };
    let sends = |sessions: &mut SessionService, receipt: PromptReceipt| {
        let sent = press(sessions, &chat, &ids);
        let (message, tier) = (sent.submission().message_id.clone(), sent.submission().tier);
        sessions.begin_prompt_submission(sent);
        types(sessions, &chat, "next");
        sessions.settle_prompt_submission(&message, receipt).unwrap();
        tier
    };
    let went = || PromptReceipt::from(PromptAdmission::Admitted);
    chooses(&mut sessions, PermissionTier::FullUnsandboxed);
    types(&mut sessions, &chat, "said");
    sends(&mut sessions, definite(DefiniteSendError::Conflict).into());
    chooses(&mut sessions, PermissionTier::ReadOnly);
    assert_eq!(sends(&mut sessions, went()), Some(PermissionTier::ReadOnly));
    assert_eq!(sessions.snapshot().tier(&chat), Some(PermissionTier::ReadOnly));

    let item = sessions.snapshot().waiting_in(&chat)[0].clone();
    sessions.lift(&chat, &item, None).unwrap();
    let sent = press(&mut sessions, &chat, &ids);
    sessions.lower();
    assert_eq!(sent.submission().tier, Some(PermissionTier::FullUnsandboxed));
    sessions.begin_prompt_submission(sent);
    assert_eq!(sessions.snapshot().tier(&chat), Some(PermissionTier::ReadOnly));
    assert_eq!(sends(&mut sessions, went()), Some(PermissionTier::ReadOnly));
}

/// The user presses that the last turn is to go on while something else is in the composer. That stays, and what goes out
/// is what is chosen there; when it does not go out nothing of it is left.
#[test]
fn a_turn_goes_on_beside_what_is_in_the_composer() {
    let (mut sessions, chat, ids) = (SessionService::new(), key(1, Some("ses_1")), SequentialIdMint::default());
    sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::ReadOnly }).unwrap();
    says(&mut sessions, &chat, "half a thought");
    let composer = |sessions: &SessionService| {
        let snapshot = sessions.snapshot();
        (snapshot.drafts.get(&chat).cloned(), snapshot.tier(&chat), snapshot.set_aside(&chat).len())
    };
    let had = composer(&sessions);
    sessions.lift_to_go_on(&chat, "继续", None);
    sessions.lower();
    assert_eq!(composer(&sessions), had, "it could not go out");

    sessions.lift_to_go_on(&chat, "继续", None);
    let sent = press(&mut sessions, &chat, &ids);
    sessions.lower();
    let submission = sent.submission().clone();
    assert_eq!((submission.text.as_str(), submission.parts), ("继续", vec![PromptPartSnapshotV1::GoesOn]));
    assert_eq!(submission.tier, Some(PermissionTier::ReadOnly));
    sessions.begin_prompt_submission(sent);
    assert_eq!(composer(&sessions), had);
    let on_its_way = sessions.snapshot().on_its_way(&chat);
    assert!(on_its_way.len() == 1 && on_its_way[0].said.only_goes_on());

    // Whoever writes the same word says it.
    let mention = Mention { written: String::from("继续"), of: Mentioned::GoesOn };
    let mine = Draft { text: String::from("继续"), ..Draft::default() };
    let more = Draft { text: String::from("继续 吧"), mentions: vec![mention], ..Draft::default() };
    assert!(!mine.only_goes_on() && !more.only_goes_on());
}

/// Nobody wrote that a turn goes on. When it does not go out, whatever the reason, the composer stays as the user has it,
/// nothing waits beside it, and the next run knows nothing of it either.
#[test]
fn that_a_turn_goes_on_never_comes_back_as_something_that_was_written() {
    type Ends = fn(&mut SessionService, &DraftKey, PreparedPrompt);
    let refused: Ends = |sessions, _, sent| {
        let id = sent.submission().message_id.clone();
        sessions.begin_prompt_submission(sent);
        sessions.settle_prompt_submission(&id, definite(DefiniteSendError::Conflict).into()).unwrap();
    };
    let unheard: Ends = |sessions, _, sent| {
        let id = sent.submission().message_id.clone();
        sessions.begin_prompt_submission(sent);
        sessions.settle_prompt_submission(&id, ambiguous(AmbiguousCause::Transport).into()).unwrap();
    };
    let not_handed_over: Ends = |sessions, _, sent| {
        let id = sent.submission().message_id.clone();
        sessions.begin_prompt_submission(sent);
        sessions.prompt_not_sent(&id);
    };
    let kept_here: Ends = |sessions, _, sent| sessions.give_back(sent);
    let stopped: Ends = |sessions, chat, _| assert_eq!(sessions.stop_waiting_in(chat).len(), 1);
    let another_account: Ends = |sessions, _, _| {
        signs_in(sessions, account("b"));
    };
    let another_account_meanwhile: Ends = |sessions, _, sent| {
        let id = sent.submission().message_id.clone();
        sessions.begin_prompt_submission(sent);
        signs_in(sessions, account("b"));
        sessions.prompt_not_sent(&id);
    };
    let ways = [
        ("refused", refused),
        ("not heard of", unheard),
        ("not handed over", not_handed_over),
        ("kept here", kept_here),
        ("stopped", stopped),
        ("another account", another_account),
        ("another account while it is handed over", another_account_meanwhile),
    ];
    for (way, ends) in ways {
        for has in ["", "half a thought"] {
            let (mut sessions, chat, ids) = (SessionService::new(), key(1, Some("ses_1")), SequentialIdMint::default());
            sessions.apply(Command::AccountIs(here(1, account("a")))).unwrap();
            if !has.is_empty() {
                says(&mut sessions, &chat, has);
            }
            sessions.lift_to_go_on(&chat, "继续", None);
            let sent = press(&mut sessions, &chat, &ids);
            sessions.lower();
            ends(&mut sessions, &chat, sent);
            assert_eq!((shown(&sessions, &chat).as_str(), beside(&sessions, &chat).len()), (has, 0), "{way}");
            assert!(sessions.snapshot().on_its_way(&chat).is_empty(), "{way}: it can be pressed again");

            let mut next = SessionService::new();
            let texts = UnsentTexts::decode(&sessions.snapshot().unsent.encode()).unwrap();
            next.apply(Command::UnsentRead { texts }).unwrap();
            next.apply(Command::ChatShown { key: chat.clone() }).unwrap();
            assert_eq!((shown(&next, &chat).as_str(), beside(&next, &chat).len()), (has, 0), "{way}, in the next run");
        }
    }
}

/// The engine may have taken what nobody heard of again. Pressed once more it is that very message, so the turn goes on
/// once; after one that was refused, or behind another message, it is a new one.
#[test]
fn a_turn_whose_going_on_was_not_heard_of_goes_on_once() {
    let ambiguous = ambiguous(AmbiguousCause::Transport);
    let refused = definite(DefiniteSendError::Conflict);
    for (admission, says_more, is_it) in
        [(&ambiguous, false, true), (&ambiguous, true, false), (&refused, false, false)]
    {
        let (mut sessions, chat, ids) = (SessionService::new(), key(1, Some("ses_1")), SequentialIdMint::default());
        let arrives = |sessions: &mut SessionService, words: &str| {
            says(sessions, &chat, words);
            let sent = press(sessions, &chat, &ids);
            let id = sent.submission().message_id.clone();
            sessions.begin_prompt_submission(sent);
            sessions.settle_prompt_submission(&id, PromptAdmission::Admitted.into()).unwrap();
        };
        let goes_on = |sessions: &mut SessionService| {
            sessions.lift_to_go_on(&chat, "继续", None);
            let sent = press(sessions, &chat, &ids);
            sessions.lower();
            sent
        };
        // The message whose turn goes on.
        arrives(&mut sessions, "tell a story");
        let first = goes_on(&mut sessions);
        let id = first.submission().message_id.clone();
        sessions.begin_prompt_submission(first);
        sessions.settle_prompt_submission(&id, admission.clone().into()).unwrap();
        let told = sessions.snapshot().composed_submission(&chat).map(|sent| &sent.submission.message_id);
        assert_eq!(told, Some(&id), "what became of it is said at the composer");
        if says_more {
            arrives(&mut sessions, "never mind");
        }
        let again = goes_on(&mut sessions);
        assert_eq!(again.submission().message_id == id, is_it, "{admission:?}, {says_more}");
        assert_eq!(again.submission().parts, [PromptPartSnapshotV1::GoesOn]);
    }
}

/// What was set aside in a new chat is seen in every other one once the window it was written in is closed.
#[test]
fn what_is_set_aside_in_a_new_chat_outlives_its_window() {
    let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
    let (chat, other) = (key(1, None), key(2, None));
    sessions.apply(Command::ChatShown { key: other.clone() }).unwrap();
    types(&mut sessions, &chat, "said");
    let sent = press(&mut sessions, &chat, &ids);
    types(&mut sessions, &chat, "next");
    sessions.give_back(sent);
    let said = [(String::from("said"), Vec::new())];
    assert_eq!((beside(&sessions, &chat).as_slice(), beside(&sessions, &other).as_slice()), (&said[..], &[][..]));
    sessions.apply(Command::WindowClosed { window: chat.window }).unwrap();
    assert_eq!((shown(&sessions, &other).as_str(), beside(&sessions, &other)), ("", said.to_vec()));
}

/// A message that was set aside goes out in its own tier, on its own model and to its own agent, and says nothing of how
/// its chat goes on: that is as the last one that was written in it, in the window it goes from, in another one and in
/// the next run, whatever is heard of it.
#[test]
fn a_message_from_beside_the_composer_chooses_nothing_for_its_chat() {
    let (here, there) = (key(1, Some("ses_1")), key(2, Some("ses_1")));
    let model = |name: &str| EngineModelRef {
        provider_id: ProviderId::new("codepuppy").unwrap(),
        model_id: ModelId::new(name).unwrap(),
    };
    let (open, read_only) = (PermissionTier::FullUnsandboxed, PermissionTier::ReadOnly);
    let nobody_knows = PromptReceipt::from(ambiguous(AmbiguousCause::Transport));
    let nobody_knows = PromptReceipt { probed: Some(ReconcileOutcome::StillUnknown), ..nobody_knows };
    let refused = PromptReceipt::from(definite(DefiniteSendError::Conflict));
    let went = || PromptReceipt::from(PromptAdmission::Admitted);
    let on = |sessions: &SessionService, key: &DraftKey| {
        let snapshot = sessions.snapshot();
        let model = snapshot.next_model(key).map(|(model, _)| model.model_id.as_str().to_owned());
        (snapshot.tier(key), model)
    };
    let goes_on = (Some(read_only), Some("small".to_owned()));
    for (first, text) in [(refused.clone(), "said"), (nobody_knows.clone(), "said"), (nobody_knows, "/review")] {
        let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
        let writes = |sessions: &mut SessionService, text: &str, tier, name| {
            says(sessions, &here, text);
            sessions.apply(Command::SelectTier { key: here.clone(), tier }).unwrap();
            let model = Some(model(name));
            sessions.apply(Command::SetDraftModel { key: here.clone(), model, variant: None }).unwrap();
        };
        let goes = |sessions: &mut SessionService| {
            let sent = press(sessions, &here, &ids);
            sessions.lower();
            let id = sent.submission().message_id.clone();
            sessions.begin_prompt_submission(sent);
            id
        };
        writes(&mut sessions, text, open, "large");
        let said = goes(&mut sessions);
        types(&mut sessions, &here, "next");
        sessions.settle_prompt_submission(&said, first).unwrap();
        writes(&mut sessions, "next", read_only, "small");
        let next = goes(&mut sessions);
        sessions.settle_prompt_submission(&next, went()).unwrap();
        assert_eq!((on(&sessions, &here), on(&sessions, &there)), (goes_on.clone(), goes_on.clone()));

        let item = sessions.snapshot().waiting_in(&here)[0].clone();
        sessions.lift(&here, &item, None).unwrap();
        let again = goes(&mut sessions);
        let sent = &sessions.snapshot().outgoing[&again].submission;
        assert_eq!((sent.tier, sent.model.clone()), (Some(open), Some(model("large"))), "it goes as it was sent");
        let restarted = |sessions: &SessionService| {
            let mut next = SessionService::new();
            let texts = UnsentTexts::decode(&sessions.snapshot().unsent.encode()).unwrap();
            next.apply(Command::UnsentRead { texts }).unwrap();
            next
        };
        let agrees = |sessions: &SessionService, when: &str| {
            let next = restarted(sessions);
            let of = [(sessions, &here), (sessions, &there), (&next, &there)].map(|(sessions, key)| on(sessions, key));
            assert_eq!(of, [goes_on.clone(), goes_on.clone(), goes_on.clone()], "{text}, {when}");
        };
        agrees(&sessions, "on its way");
        assert_eq!(sessions.snapshot().submitted_tier(&there), Some(open), "the engine may be in it");

        // What is chosen in the composer meanwhile is chosen for what is written there.
        let mut chosen = sessions.clone();
        chosen.apply(Command::SelectTier { key: here.clone(), tier: open }).unwrap();
        chosen.settle_prompt_submission(&again, went()).unwrap();
        assert_eq!([&here, &there].map(|key| chosen.snapshot().tier(key)), [Some(open), Some(read_only)]);

        sessions.settle_prompt_submission(&again, went()).unwrap();
        sessions.keep_drafts();
        agrees(&sessions, "taken");
        // The engine gives what a command says an id of its own.
        let made = if text == "said" { again } else { MessageId::new("msg_of_the_engine").unwrap() };
        let agent = open.agent_name().map(str::to_owned);
        let history = HistorySnapshot {
            generation: EngineGeneration::new(2),
            seq: EventSeq::new(0),
            messages: Vec::new(),
            execution: HistoryExecution::Idle,
            inbox: Vec::new(),
            checkpoint: None,
            last_agent: Some(LastAgent { message_id: made.clone(), agent }),
            last_model: Some(LastModel { message_id: made, model: model("large"), variant: None }),
        };
        for mut sessions in [restarted(&sessions), sessions] {
            sessions.apply_history(session("ses_1"), history.clone()).unwrap();
            assert_eq!(on(&sessions, &there), goes_on, "{text}: its history is read");
            assert_eq!(
                press_of(&mut sessions, &there, &ids),
                (Some(read_only), read_only.agent_name().map(str::to_owned))
            );
        }
    }
}

/// The tier and the agent the next message of `key` goes out in.
fn press_of(
    sessions: &mut SessionService,
    key: &DraftKey,
    ids: &SequentialIdMint,
) -> (Option<PermissionTier>, Option<String>) {
    types(sessions, key, "and then");
    let sent = press(sessions, key, ids);
    (sent.submission().tier, sent.submission().agent.clone())
}

/// A chat whose agent is that of the engine stays with it after a message from beside the composer went to another one.
#[test]
fn a_message_from_beside_the_composer_takes_its_agent_along() {
    let (mut sessions, chat, ids) = (SessionService::new(), key(1, Some("ses_1")), SequentialIdMint::default());
    let goes = |sessions: &mut SessionService, receipt: PromptReceipt| {
        let sent = press(sessions, &chat, &ids);
        sessions.lower();
        let (id, agent) = (sent.submission().message_id.clone(), sent.submission().agent.clone());
        sessions.begin_prompt_submission(sent);
        types(sessions, &chat, "next");
        sessions.settle_prompt_submission(&id, receipt).unwrap();
        agent
    };
    let went = || PromptReceipt::from(PromptAdmission::Admitted);
    types(&mut sessions, &chat, "said");
    sessions.apply(Command::SetDraftAgent { key: chat.clone(), agent: Some("reviewer".into()) }).unwrap();
    assert_eq!(goes(&mut sessions, definite(DefiniteSendError::Conflict).into()).as_deref(), Some("reviewer"));
    sessions.apply(Command::SetDraftAgent { key: chat.clone(), agent: None }).unwrap();
    goes(&mut sessions, went());
    let item = sessions.snapshot().waiting_in(&chat)[0].clone();
    sessions.lift(&chat, &item, None).unwrap();
    assert_eq!(goes(&mut sessions, went()).as_deref(), Some("reviewer"));
    assert_eq!(sessions.works_as(&chat), ENGINE_AGENT);
    assert_eq!(goes(&mut sessions, went()).as_deref(), Some(ENGINE_AGENT), "and says so to the engine");
}

/// A draft comes from the message that came back into it, however its words are changed since: that is asked for before
/// they go out, once for each press, and is carried out no second time. As long as something is there of it that holds,
/// also in the next run. What was changed goes out whole.
#[test]
fn a_changed_message_asks_for_the_one_it_was_made_of() {
    let chat = key(1, Some("ses_1"));
    let rows = [
        ("a sign behind it", "one!"),
        ("a word before it", "well, one"),
        ("other words", "two"),
        ("nothing, and other words behind the file", ""),
        ("a paragraph behind it", "one\n\ntwo"),
        ("nothing at all, and then others", " "),
    ];
    let goes_with = |sent: &PromptSubmissionSnapshot| {
        let url = |part: &PromptPartSnapshotV1| match part {
            PromptPartSnapshotV1::File { url, .. } => Some(url.clone()),
            _ => None,
        };
        (sent.text.clone(), sent.parts.iter().filter_map(url).collect::<Vec<_>>())
    };
    let mut seen = Vec::new();
    for (what, text) in rows {
        for is_next_run in [false, true] {
            let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
            sessions.apply(Command::UnsentRead { texts: UnsentTexts::default() }).unwrap();
            let engine = ScriptedEngine::new([ambiguous(AmbiguousCause::Timeout)], ReconcileOutcome::StillUnknown);
            says(&mut sessions, &chat, "one");
            attach(&mut sessions, &chat, "a");
            sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
            let first = engine.sent_ids().remove(0);
            says(&mut sessions, &chat, text.trim());
            if text == " " {
                sessions.apply(Command::SetDraftAttachments { key: chat.clone(), attachments: Vec::new() }).unwrap();
            }
            if text.trim().is_empty() {
                says(&mut sessions, &chat, "three");
            }
            // An answer that comes late says what became of the first, and that is all.
            let is_heard_late = |sessions: &SessionService| {
                let mut sessions = sessions.clone();
                sessions.settle_reconcile_probe(&first, ReconcileOutcome::Accepted).ok();
                sessions.apply(Command::ChatShown { key: chat.clone() }).unwrap();
                (shown(&sessions, &chat), files(&sessions, &chat))
            };
            let mut late = is_heard_late(&sessions);
            if is_next_run {
                sessions.keep_drafts();
                let texts = UnsentTexts::decode(&sessions.snapshot().unsent.encode()).unwrap();
                sessions = SessionService::new();
                sessions.apply(Command::UnsentRead { texts }).unwrap();
                late = is_heard_late(&sessions);
                sessions.apply(Command::ChatShown { key: chat.clone() }).unwrap();
            }
            engine.probed.lock().unwrap().clear();
            engine.set_probe(ReconcileOutcome::Accepted);
            sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
            let asked: Vec<_> = engine.probed.lock().unwrap().iter().map(|(_, id)| id == &first).collect();
            let sent = engine.sent.lock().unwrap().iter().skip(1).map(goes_with).collect::<Vec<_>>();
            seen.push((what, is_next_run, asked, late, sent));
        }
    }
    // One that was changed goes whole, with its file. What is behind the first is without what went with that.
    let goes = |text| match text {
        "" => (true, "three", vec!["file:///a"]),
        " " => (false, "three", Vec::new()),
        "one\n\ntwo" => (true, "two", Vec::new()),
        text => (true, text, vec!["file:///a"]),
    };
    let expected = rows.iter().flat_map(|(what, text)| {
        let (is_asked, text, files) = goes(*text);
        let goes = (text.to_owned(), files.into_iter().map(str::to_owned).collect::<Vec<_>>());
        let asked = if is_asked { vec![true] } else { Vec::new() };
        [false, true].map(|is_next_run| (*what, is_next_run, asked.clone(), goes.clone(), vec![goes.clone()]))
    });
    assert_eq!(seen, expected.collect::<Vec<_>>());
}

/// A message that was refused is known for as long as a draft says it, and no longer than until what was made of it goes,
/// also when another one went out in between.
#[test]
fn a_refused_message_is_over_with_the_one_that_was_made_of_it() {
    let chat = key(1, Some("ses_1"));
    for is_beside in [false, true] {
        let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
        says(&mut sessions, &chat, "one");
        let sent = press(&mut sessions, &chat, &ids);
        let first = sent.submission().message_id.clone();
        sessions.begin_prompt_submission(sent);
        if is_beside {
            says(&mut sessions, &chat, "something else");
        }
        let refused = PromptReceipt::from(definite(DefiniteSendError::SelectionFailed));
        sessions.settle_prompt_submission(&first, refused).unwrap();
        if is_beside {
            let between = press(&mut sessions, &chat, &ids);
            let id = between.submission().message_id.clone();
            sessions.begin_prompt_submission(between);
            sessions.settle_prompt_submission(&id, PromptAdmission::Admitted.into()).unwrap();
            let item = sessions.snapshot().waiting_in(&chat).remove(0);
            sessions.lift(&chat, &item, None).unwrap();
        }
        says(&mut sessions, &chat, "one, but better");
        let is_known = |sessions: &SessionService| sessions.snapshot().submissions.contains_key(&first);
        let was_known = is_known(&sessions);
        let next = press(&mut sessions, &chat, &ids);
        assert_ne!(next.submission().message_id, first);
        sessions.begin_prompt_submission(next);
        assert_eq!((was_known, is_known(&sessions)), (true, false), "{is_beside}");
    }
}

/// The engine refused a message that came back while something else was written: it is the message it was, whole, when it
/// goes out from beside that, or in the next run. Its id is what the copies of its files are found by.
#[test]
fn a_refused_message_that_is_set_aside_is_the_same_one_once_more() {
    let chat = key(1, Some("ses_1"));
    let mut seen = Vec::new();
    for (is_beside, is_next_sent) in [(true, false), (true, true), (false, false)] {
        for is_next_run in [false, true] {
            let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
            sessions.apply(Command::UnsentRead { texts: UnsentTexts::default() }).unwrap();
            says(&mut sessions, &chat, "one");
            attach(&mut sessions, &chat, "a");
            let sent = press(&mut sessions, &chat, &ids);
            let submission = sent.submission().clone();
            sessions.begin_prompt_submission(sent);
            if is_beside {
                says(&mut sessions, &chat, "something else");
            }
            let refused = PromptReceipt::from(definite(DefiniteSendError::SelectionFailed));
            sessions.settle_prompt_submission(&submission.message_id, refused).unwrap();
            if is_next_sent {
                let next = press(&mut sessions, &chat, &ids);
                let id = next.submission().message_id.clone();
                sessions.begin_prompt_submission(next);
                sessions.settle_prompt_submission(&id, PromptAdmission::Admitted.into()).unwrap();
            }
            if is_next_run {
                sessions.keep_drafts();
                let texts = UnsentTexts::decode(&sessions.snapshot().unsent.encode()).unwrap();
                sessions = SessionService::new();
                sessions.apply(Command::UnsentRead { texts }).unwrap();
                sessions.apply(Command::ChatShown { key: chat.clone() }).unwrap();
            }
            // With nothing written there it is in the composer once the chat is shown again.
            if let Some(item) = sessions.snapshot().waiting_in(&chat).first() {
                sessions.lift(&chat, item, None).unwrap();
            }
            let again = press(&mut sessions, &chat, &ids);
            let is_it = again.submission().message_id == submission.message_id;
            let is_whole = again.submission().parts == submission.parts;
            seen.push((is_beside, is_next_sent, is_next_run, is_it, again.is_unclear, is_whole));
        }
    }
    let same = seen
        .iter()
        .map(|&(is_beside, is_next_sent, is_next_run, ..)| (is_beside, is_next_sent, is_next_run, true, false, true));
    assert_eq!(seen, same.collect::<Vec<_>>());
}

/// Whoever tells of an engine tells the one place that knows of them, and that alone says whether the first one is gone
/// and whether what it had waits for the next one. One that was lost is gone as one that was replaced is, but nobody has
/// its queue yet.
#[test]
fn an_engine_is_gone_once_it_was_lost_or_another_one_is_there() {
    use crate::{EnginePresence, LiveEngine};

    type Tells = fn(&mut SessionService);
    const ONE: EngineGeneration = EngineGeneration::new(1);
    const TWO: EngineGeneration = EngineGeneration::new(2);
    fn runs(sessions: &mut SessionService, generation: EngineGeneration, fence_taken_back: bool) {
        sessions.note_engines(ONE, Some(LiveEngine { generation, fence_taken_back }));
    }
    let answers = |sessions: &mut SessionService| {
        sessions.apply(Command::StreamReconnected { generation: TWO }).unwrap();
    };
    let is_another_account = |sessions: &mut SessionService| {
        runs(sessions, ONE, true);
        signs_in(sessions, account("b"));
    };
    let goes_on_after_a_loss = |sessions: &mut SessionService| {
        let mut since = SessionService::new();
        since.engine_lost(ONE);
        sessions.go_on_after(since);
    };
    let goes_on_after_another = |sessions: &mut SessionService| {
        let mut since = SessionService::new();
        since.note_engines(TWO, None);
        sessions.go_on_after(since);
    };
    let goes_on_after_a_folder = |sessions: &mut SessionService| {
        let mut since = SessionService::new();
        runs(&mut since, ONE, true);
        sessions.go_on_after(since);
    };
    let rows: [(&str, Tells, bool, EnginePresence); 11] = [
        ("it stopped for want of use", |_| {}, false, EnginePresence::Dormant),
        ("it was lost", |sessions| sessions.engine_lost(ONE), true, EnginePresence::Dormant),
        ("the host asks under another one", |sessions| sessions.note_engines(TWO, None), true, EnginePresence::Gone),
        ("another one runs", |sessions| runs(sessions, TWO, false), true, EnginePresence::Gone),
        ("another one answers", answers, true, EnginePresence::Gone),
        ("a folder was taken back from it", |sessions| runs(sessions, ONE, true), false, EnginePresence::Gone),
        (
            "that folder is there again",
            |sessions| [true, false].into_iter().for_each(|is_taken_back| runs(sessions, ONE, is_taken_back)),
            false,
            EnginePresence::Dormant,
        ),
        ("and then another account came", is_another_account, false, EnginePresence::Dormant),
        ("it was lost while this was put aside", goes_on_after_a_loss, true, EnginePresence::Dormant),
        ("another one came while this was put aside", goes_on_after_another, true, EnginePresence::Gone),
        ("a folder was taken back meanwhile", goes_on_after_a_folder, false, EnginePresence::Gone),
    ];
    for (what, tells, is_gone, presence) in rows {
        let mut sessions = SessionService::new();
        runs(&mut sessions, ONE, false);
        tells(&mut sessions);
        sessions.note_engines(ONE, None);
        let engines = &sessions.snapshot().engines;
        let seen = [true, false].map(|may_start| EnginePresence::classify(engines, None, Some(may_start), ONE));
        assert_eq!((engines.is_gone(ONE), seen), (is_gone, [presence, EnginePresence::Gone]), "{what}");
    }
    // What an engine with a folder that was taken back had is asked for at the next one once that answers.
    let mut sessions = SessionService::new();
    runs(&mut sessions, ONE, true);
    let was_revoked = sessions.snapshot().engines.is_revoked(ONE);
    answers(&mut sessions);
    assert_eq!((was_revoked, sessions.snapshot().engines.is_revoked(ONE)), (true, false));
    // The one after a loss is there.
    let mut sessions = SessionService::new();
    sessions.engine_lost(ONE);
    runs(&mut sessions, TWO, false);
    let engines = &sessions.snapshot().engines;
    let live = Some(LiveEngine { generation: TWO, fence_taken_back: false });
    assert_eq!([ONE, TWO].map(|engine| engines.is_gone(engine)), [true, false]);
    let running = EnginePresence::Running { fence_taken_back: false };
    assert_eq!(EnginePresence::classify(engines, live, Some(true), TWO), running);
    // A host that starts none has one connection, which answers for every engine as long as it is there.
    let seen = [(live, None), (None, None), (live, Some(true))];
    let seen = seen.map(|(live, may_start)| EnginePresence::classify(engines, live, may_start, ONE));
    assert_eq!(seen, [running, EnginePresence::Gone, EnginePresence::Gone]);
}
