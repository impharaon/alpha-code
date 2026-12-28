//! What an account sent that is not here any more is in its chat to be sent, and out of the engine's queue before
//! anything else goes there.

use std::collections::BTreeSet;

use codepuppy_contracts::entities::{EngineGeneration, InboxItemId};
use codepuppy_contracts::ports::SequentialIdMint;
use codepuppy_contracts::session::PromptDelivery;

use super::*;
use crate::composer::SentCommand;
use crate::outgoing::{LiveEngine, OutgoingWorld, QueuedProbe, StepOutcome, plan_outgoing_steps};
use crate::service::PromptReceipt;
use crate::timeline::{EventSeq, HistoryExecution, HistorySnapshot};
use crate::{
    Command, EngineControl, LookUp, OutgoingStep, PromptReconcilePort, QueuedPrompt, SessionService, TakenOut,
    UnsentTexts,
};

/// The engine of the account before, and those that came after it.
const A: EngineGeneration = EngineGeneration::new(1);
const B: EngineGeneration = EngineGeneration::new(2);
const C: EngineGeneration = EngineGeneration::new(3);

/// `text` is sent in `chat`. It has not left yet.
fn sends(sessions: &mut SessionService, ids: &SequentialIdMint, chat: &DraftKey, text: &str) -> MessageId {
    sessions.apply(Command::EditDraft { key: chat.clone(), text: text.to_owned() }).unwrap();
    let choice = (None, None, true);
    sessions.prepare_outgoing_submission(chat, choice, dir(), PromptDelivery::Queue, ids, &[]).unwrap()
}

/// The first account sent `one` in one chat and `two` in another. Both wait in the queue of its engine.
fn two_wait() -> (SessionService, SequentialIdMint, [DraftKey; 2], [MessageId; 2]) {
    let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
    let chats = [key(1, Some("ses_1")), key(1, Some("ses_2"))];
    let sent = [(&chats[0], "one"), (&chats[1], "two")].map(|(chat, text)| {
        let id = sends(&mut sessions, &ids, chat, text);
        sessions.begin_outgoing_step(&OutgoingStep::Send { id: id.clone(), engine: A });
        sessions.settle_prompt_submission(&id, PromptAdmission::Admitted.into()).unwrap();
        id
    });
    assert_eq!(chats.each_ref().map(|chat| shown(&sessions, chat)), ["", ""]);
    (sessions, ids, chats, sent)
}

/// What the composer of `chat` shows.
fn shown(sessions: &SessionService, chat: &DraftKey) -> String {
    sessions.snapshot().drafts.get(chat).map(|draft| draft.text.clone()).unwrap_or_default()
}

/// What is to be done next while `engine` runs.
fn next(sessions: &SessionService, engine: EngineGeneration, now_ms: u64) -> Vec<OutgoingStep> {
    let world = OutgoingWorld {
        now_ms,
        current_engine: Some(LiveEngine { generation: engine, fence_taken_back: false }),
        engines: &sessions.snapshot().engines,
        may_start: Some(true),
        blocked_by_call: &|_, _| false,
    };
    plan_outgoing_steps(&sessions.snapshot().outgoing, &world)
}

fn take_out(chat: &DraftKey, engine: EngineGeneration) -> OutgoingStep {
    OutgoingStep::TakeOut { chat: chat.session.clone().unwrap(), engine }
}

/// `engine` was asked for what is left in `chat`, and `taken` became of it.
fn is_asked(sessions: &mut SessionService, chat: &DraftKey, engine: EngineGeneration, taken: TakenOut) {
    let chat = chat.session.clone().unwrap();
    sessions.begin_outgoing_step(&OutgoingStep::TakeOut { chat: chat.clone(), engine });
    sessions.settle_step_outcome(StepOutcome::TakenOut { chat, engine, taken }, 0);
}

fn gone(id: &MessageId) -> TakenOut {
    TakenOut { gone: vec![id.clone()], is_all: true, ..TakenOut::default() }
}

/// The chat `ses_1` as the engine has it.
fn history(generation: EngineGeneration, execution: HistoryExecution, inbox: Vec<QueuedPrompt>) -> HistorySnapshot {
    let (seq, messages) = (EventSeq::new(1), Vec::new());
    let (checkpoint, last_agent, last_model) = (None, None, None);
    HistorySnapshot { generation, seq, messages, execution, inbox, checkpoint, last_agent, last_model }
}

/// An engine that has every message where this says.
struct Has(QueuedProbe);

impl PromptReconcilePort for Has {
    fn probe_admitted(&self, _: &SessionId, _: &MessageId) -> ReconcileOutcome {
        match self.0 {
            QueuedProbe::Absent => ReconcileOutcome::Absent,
            QueuedProbe::StillUnknown => ReconcileOutcome::StillUnknown,
            QueuedProbe::StillQueued | QueuedProbe::Delivered => ReconcileOutcome::Accepted,
        }
    }

    fn probe_queued(&self, _: &SessionId, _: &MessageId) -> QueuedProbe {
        self.0
    }
}

/// The account changed while the first message of a new chat was on its way, so nobody heard whether it arrived: it is
/// in the input again. Returns that new chat, which it would be in, the message and what the user has looked up then.
fn one_is_unknown() -> (SessionService, DraftKey, MessageId, LookUp) {
    let (mut sessions, ids, slot) = (SessionService::new(), SequentialIdMint::default(), key(1, None));
    let id = sends(&mut sessions, &ids, &slot, "one");
    sessions.begin_outgoing_step(&OutgoingStep::Send { id: id.clone(), engine: A });
    sessions.apply(Command::AccountChanged).unwrap();
    sessions.end_outgoing_send(&id, Some(A), PromptAdmission::Admitted.into(), false);
    assert_eq!((shown(&sessions, &slot).as_str(), sessions.take_started_chats()), ("one", Vec::new()));
    let sent = sessions.snapshot().latest_submission(&slot).unwrap();
    let look = sessions.snapshot().look_up(sent);
    (sessions, slot, id, look)
}

/// What the window of `slot` has: the text in the input, and whether the chat of `id` is that of the window.
fn is_told(sessions: &mut SessionService, slot: &DraftKey, id: &MessageId) -> (String, bool) {
    let chats = sessions.take_started_chats();
    assert!(chats.len() <= 1 && chats.iter().all(|chat| chat.slot == *slot), "{chats:?}");
    (shown(sessions, slot), !chats.is_empty() && sessions.snapshot().is_admitted(id))
}

/// The user has a message looked up that another account left, and the answer is there before anything is taken out. In its
/// chat it was carried out: that is the end of it, whatever becomes of the rest and also in the next run. While it waits
/// in the queue it says nothing, and what is taken out then is told without another press.
#[test]
fn what_is_looked_up_before_anything_is_taken_out_is_told_once() {
    let (back, there) = ((String::from("one"), false), (String::new(), true));
    let arrived = |id: &MessageId| TakenOut { arrived: vec![id.clone()], is_all: true, ..TakenOut::default() };
    let (mut sessions, slot, id, look) = one_is_unknown();
    let chat = chat_of(&sessions, &id);
    let found = sessions.settle_look_up(&id, look.ask(&Has(QueuedProbe::Delivered)));
    assert_eq!((found, is_told(&mut sessions, &slot, &id)), (Ok(ReconcileOutcome::Accepted), there.clone()));
    let texts = UnsentTexts::decode(&sessions.snapshot().unsent.encode()).unwrap();
    is_asked(&mut sessions, &chat, B, arrived(&id));
    assert_eq!((shown(&sessions, &slot), sessions.snapshot().has_a_next_step()), (String::new(), false));
    let mut next_run = SessionService::new();
    next_run.apply(Command::UnsentRead { texts }).unwrap();
    assert!(next_run.snapshot().left_in(chat.session.as_ref().unwrap()).is_empty(), "nothing of it is asked for again");

    for (taken, told) in [(gone as fn(&MessageId) -> TakenOut, &back), (arrived, &there)] {
        let (mut sessions, slot, id, look) = one_is_unknown();
        is_asked(&mut sessions, &chat, B, TakenOut::default());
        assert_eq!(next(&sessions, B, 0), [], "it is asked for later");
        let found = sessions.settle_look_up(&id, look.ask(&Has(QueuedProbe::StillQueued)));
        assert_eq!((found, is_told(&mut sessions, &slot, &id)), (Ok(ReconcileOutcome::StillUnknown), back.clone()));
        assert_eq!(next(&sessions, B, 0), [take_out(&chat, B)], "and now, for the engine answers");
        is_asked(&mut sessions, &chat, B, taken(&id));
        assert_eq!(&is_told(&mut sessions, &slot, &id), told);
        assert!(!sessions.snapshot().has_a_next_step());
    }
}

/// The same with the answer to what is taken out before the other one. An engine that does not say what became of it keeps
/// nothing from the user that the other answer says; and what was taken out is not in the chat because it was in the
/// queue before.
#[test]
fn what_is_looked_up_after_something_was_taken_out_is_told_once() {
    let (mut sessions, slot, id, look) = one_is_unknown();
    let chat = chat_of(&sessions, &id);
    is_asked(&mut sessions, &chat, B, TakenOut::default());
    assert_eq!(is_told(&mut sessions, &slot, &id), (String::from("one"), false));
    let found = sessions.settle_look_up(&id, look.ask(&Has(QueuedProbe::Delivered)));
    assert_eq!((found, is_told(&mut sessions, &slot, &id)), (Ok(ReconcileOutcome::Accepted), (String::new(), true)));
    assert_eq!(next(&sessions, B, u64::MAX), [take_out(&chat, B)], "what else may be there is asked for as before");

    let (mut sessions, slot, id, look) = one_is_unknown();
    is_asked(&mut sessions, &chat, B, gone(&id));
    let found = sessions.settle_look_up(&id, look.ask(&Has(QueuedProbe::StillQueued)));
    assert_eq!(found, Ok(ReconcileOutcome::StillUnknown));
    assert_eq!(is_told(&mut sessions, &slot, &id), (String::from("one"), false));
    assert!(!sessions.snapshot().has_a_next_step());
}

/// The chat an engine has the message `id` in.
fn chat_of(sessions: &SessionService, id: &MessageId) -> DraftKey {
    let sent = sessions.snapshot().submissions.get(id).unwrap();
    key(1, sent.submission.session_id.as_ref().map(SessionId::as_str))
}

/// Everything is in its own chat again at once. What is pressed there then, a message or a summary, waits until the
/// queue has the earlier message no more, and what is in another chat does not wait for that. The queue shows what is
/// in the input no second time.
#[test]
fn nothing_goes_to_a_chat_before_what_another_account_left_there_is_out() {
    let (mut sessions, ids, chats, sent) = two_wait();
    sessions.apply(Command::AccountChanged).unwrap();
    assert_eq!(chats.each_ref().map(|chat| shown(&sessions, chat)), ["one", "two"]);
    assert_eq!(sessions.take_returned_queued(), chats);
    assert_eq!(next(&sessions, B, 0), chats.each_ref().map(|chat| take_out(chat, B)));

    let item = InboxItemId::new(sent[0].as_str()).unwrap();
    let inbox = vec![QueuedPrompt { id: item, text: String::from("one"), delivery: PromptDelivery::Queue }];
    sessions.apply_history(session("ses_1"), history(B, HistoryExecution::Idle, inbox)).unwrap();
    assert!(sessions.snapshot().timeline(&session("ses_1")).unwrap().dock().queue().is_empty());

    let mine = sends(&mut sessions, &ids, &chats[0], "mine");
    let summary = EngineControl::Compact { session: session("ses_2"), directory: dir(), tier: None };
    assert!(sessions.turn_asked(None, &summary));
    is_asked(&mut sessions, &chats[1], B, TakenOut::default());
    assert_eq!(next(&sessions, B, 0), [take_out(&chats[0], B)], "the other one is asked for later once more");
    assert_eq!(sessions.next_turn(), None);
    is_asked(&mut sessions, &chats[0], B, gone(&sent[0]));
    let saved = OutgoingStep::Save { id: mine, for_engine: Some(B) };
    assert_eq!(next(&sessions, B, u64::MAX), [take_out(&chats[1], B), saved]);
    assert_eq!(sessions.next_turn(), None);
    is_asked(&mut sessions, &chats[1], B, gone(&sent[1]));
    assert_eq!(sessions.next_turn(), Some((None, summary)));
    assert_eq!(shown(&sessions, &chats[1]), "two");
}

/// Only the engine that was asked last says what became of it: neither the answer of one that is gone with its account
/// nor one that says nothing lets anything through, and what the engine carried out before is no draft.
#[test]
fn what_another_account_left_is_there_until_the_engine_that_runs_says_so() {
    let (mut sessions, _, chats, sent) = two_wait();
    sessions.apply(Command::AccountChanged).unwrap();
    sessions.begin_outgoing_step(&take_out(&chats[0], B));
    assert_eq!(next(&sessions, B, 0), [take_out(&chats[1], B)], "it is asked once");
    sessions.apply(Command::AccountChanged).unwrap();
    let late = StepOutcome::TakenOut { chat: session("ses_1"), engine: B, taken: gone(&sent[0]) };
    sessions.settle_step_outcome(late, 0);
    assert_eq!(next(&sessions, C, 0), chats.each_ref().map(|chat| take_out(chat, C)));

    // Nobody can say it: the user has it looked up, or the time for that comes.
    is_asked(&mut sessions, &chats[0], C, TakenOut::default());
    let unknown = sessions.settle_reconcile_probe(&sent[0], ReconcileOutcome::Absent);
    assert_eq!(unknown, Ok(ReconcileOutcome::StillUnknown));
    assert_eq!(next(&sessions, C, 0), [take_out(&chats[1], C)]);
    assert!(next(&sessions, C, u64::MAX).contains(&take_out(&chats[0], C)));

    let arrived = TakenOut { arrived: vec![sent[0].clone()], is_all: true, ..TakenOut::default() };
    is_asked(&mut sessions, &chats[0], C, arrived);
    is_asked(&mut sessions, &chats[1], C, gone(&sent[1]));
    assert_eq!(chats.each_ref().map(|chat| shown(&sessions, chat)), ["", "two"]);
    assert!(!sessions.snapshot().has_a_next_step());
}

/// The application is quit before any engine was asked: the next run knows of both and asks its engine first. What is
/// sent as it is goes out once, after that.
#[test]
fn what_another_account_left_is_taken_out_by_the_next_run() {
    let (mut sessions, ids, chats, sent) = two_wait();
    sessions.apply(Command::AccountChanged).unwrap();
    let texts = UnsentTexts::decode(&sessions.snapshot().unsent.encode()).unwrap();
    let mut sessions = SessionService::new();
    sessions.apply(Command::UnsentRead { texts }).unwrap();
    for chat in &chats {
        sessions.apply(Command::ChatShown { key: chat.clone() }).unwrap();
    }
    assert_eq!(chats.each_ref().map(|chat| shown(&sessions, chat)), ["one", "two"]);
    let again = sends(&mut sessions, &ids, &chats[0], "one");
    assert_eq!(next(&sessions, A, 0), chats.each_ref().map(|chat| take_out(chat, A)));
    is_asked(&mut sessions, &chats[0], A, gone(&sent[0]));
    assert_eq!(next(&sessions, A, 0), [take_out(&chats[1], A), OutgoingStep::Save { id: again, for_engine: Some(A) }]);
}

/// The engine names what a command makes, and that says nothing of what the user wrote. The first of three commands runs
/// as the account changes and the others wait: those are in the input again, as they were written, once the engine has
/// let go of what they made. The application is over before the change, after it or between two answers of the
/// engine, or not at all. A chat at rest has nothing.
#[test]
fn the_commands_another_account_left_are_in_their_chat_as_they_were_written() {
    let made = ["msg_a", "msg_b", "msg_c"].map(|id| MessageId::new(id).unwrap());
    for quits_at in [None, Some(0), Some(1), Some(2), Some(3)] {
        let (mut sessions, ids, chat) = (SessionService::new(), SequentialIdMint::default(), key(1, Some("ses_1")));
        let may_quit = |sessions: &mut SessionService, at: usize| {
            if quits_at == Some(at) {
                let texts = UnsentTexts::decode(&sessions.snapshot().unsent.encode()).unwrap();
                *sessions = SessionService::new();
                sessions.apply(Command::UnsentRead { texts }).unwrap();
            }
        };
        for (at, text) in ["/init now", "/init mind the tests", "/review"].into_iter().enumerate() {
            let id = sends(&mut sessions, &ids, &chat, text);
            sessions.begin_outgoing_step(&OutgoingStep::Send { id: id.clone(), engine: A });
            let messages = made[..at].iter().map(|id| id.as_str().to_owned()).collect();
            let command = Some(SentCommand { name: String::from("init"), messages, ..SentCommand::default() });
            let receipt = PromptReceipt { command, ..PromptAdmission::Admitted.into() };
            sessions.settle_prompt_submission(&id, receipt).unwrap();
        }
        let works = HistoryExecution::Running { turn_id: None };
        sessions.apply_history(session("ses_1"), history(A, works, Vec::new())).unwrap();
        assert!(!sessions.snapshot().has_a_next_step());
        may_quit(&mut sessions, 0);
        sessions.apply(Command::AccountChanged).unwrap();
        may_quit(&mut sessions, 1);
        sessions.apply(Command::ChatShown { key: chat.clone() }).unwrap();
        assert_eq!(shown(&sessions, &chat), "", "one of them runs, and nobody knows yet which");
        let taken = TakenOut { made: made[1..].to_vec(), gone: vec![made[2].clone()], ..TakenOut::default() };
        is_asked(&mut sessions, &chat, B, taken);
        assert_eq!(shown(&sessions, &chat), "/review", "{quits_at:?}");
        may_quit(&mut sessions, 2);
        assert_eq!(sessions.snapshot().left_in(&session("ses_1")), BTreeSet::from([made[1].clone()]));
        is_asked(&mut sessions, &chat, B, gone(&made[1]));
        may_quit(&mut sessions, 3);
        assert!(!sessions.snapshot().has_a_next_step());
        sessions.apply(Command::ChatShown { key: chat.clone() }).unwrap();
        let mut back = vec![shown(&sessions, &chat)];
        back.extend(sessions.snapshot().set_aside(&chat).iter().map(|aside| aside.said.text.clone()));
        back.sort();
        assert_eq!(back, ["/init mind the tests", "/review"], "{quits_at:?}");
    }
}

/// Nothing waits in a chat that is at rest, whatever commands it had, so another account finds nothing to ask for there.
#[test]
fn a_command_that_was_carried_out_is_not_left_by_anybody() {
    let (mut sessions, ids, chat) = (SessionService::new(), SequentialIdMint::default(), key(1, Some("ses_1")));
    let id = sends(&mut sessions, &ids, &chat, "/init now");
    sessions.begin_outgoing_step(&OutgoingStep::Send { id: id.clone(), engine: A });
    let command = Some(SentCommand { name: String::from("init"), ..SentCommand::default() });
    let receipt = PromptReceipt { command, ..PromptAdmission::Admitted.into() };
    sessions.settle_prompt_submission(&id, receipt).unwrap();
    sessions.apply_history(session("ses_1"), history(A, HistoryExecution::Idle, Vec::new())).unwrap();
    sessions.apply(Command::AccountChanged).unwrap();
    assert!(!sessions.snapshot().has_a_next_step());
}
