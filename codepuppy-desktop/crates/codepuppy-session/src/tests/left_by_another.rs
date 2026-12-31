//! What an account sent that is not here any more is in its chat to be sent, and out of the engine's queue before
//! anything else goes there. So is what the user removed while no engine ran.

use std::collections::BTreeSet;
use std::sync::Mutex;

use codepuppy_contracts::entities::{EngineGeneration, InboxItemId, SessionId};
use codepuppy_contracts::ports::{MonotonicInstant, SequentialIdMint};
use codepuppy_contracts::session::{PromptDelivery, PromptPartSnapshotV1};

use super::*;
use crate::composer::SentCommand;
use crate::outgoing::{LiveEngine, OutgoingWish, OutgoingWorld, QueuedProbe, StepOutcome, plan_outgoing_steps};
use crate::service::{FileRefusal, HeldBack, PromptReceipt, RefusedFile};
use crate::timeline::{AttachmentPart, EventSeq, HistoryExecution, HistorySnapshot, LiveEvent, TimelineEvent};
use crate::{
    AttachmentRef, Command, ControlFailure, EngineControl, EngineControlPort, LookUp, OutgoingStep,
    PromptReconcilePort, QueuedPrompt, SendWaits, SessionService, SignedIn, TakenOut, ToTakeOut, UnsentTexts,
    WaitsThere,
};

/// The engine of the account before, and those that came after it.
const A: EngineGeneration = EngineGeneration::new(1);
const B: EngineGeneration = EngineGeneration::new(2);
const C: EngineGeneration = EngineGeneration::new(3);

/// The account `a` is signed in.
fn of_a() -> SessionService {
    let mut sessions = SessionService::new();
    sessions.apply(Command::AccountIs(here(1, account("a")))).unwrap();
    sessions
}

/// The application is started again on what `sessions` wrote last.
fn next_run(sessions: &SessionService) -> SessionService {
    let texts = UnsentTexts::decode(&sessions.snapshot().unsent.encode()).unwrap();
    let mut sessions = SessionService::new();
    sessions.apply(Command::UnsentRead { texts }).unwrap();
    sessions
}

/// `text` is sent in `chat`. It has not left yet.
fn sends(sessions: &mut SessionService, ids: &SequentialIdMint, chat: &DraftKey, text: &str) -> MessageId {
    sessions.apply(Command::EditDraft { key: chat.clone(), text: text.to_owned() }).unwrap();
    let choice = (None, None, true);
    sessions.prepare_outgoing_submission(chat, choice, dir(), PromptDelivery::Queue, ids, &[]).unwrap()
}

/// The first account sent `one` in one chat and `two` in another. Both wait in the queue of its engine.
fn two_wait() -> (SessionService, SequentialIdMint, [DraftKey; 2], [MessageId; 2]) {
    let (mut sessions, ids) = (of_a(), SequentialIdMint::default());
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

/// The disk has what it is to have.
fn is_kept(sessions: &mut SessionService) {
    sessions.keep_drafts();
    let texts = sessions.snapshot().unsent.clone();
    sessions.unsent_is_kept(Some(&texts));
}

/// `text` as it waits in a queue as `id`. The engine names no file of it.
fn queued(id: &MessageId, text: &str) -> QueuedPrompt {
    let id = InboxItemId::new(id.as_str()).unwrap();
    QueuedPrompt { id, text: text.to_owned(), files: Vec::new(), delivery: PromptDelivery::Queue }
}

/// `engine` was asked for what is left in `chat` as that is now, and `taken` became of it.
fn is_asked(sessions: &mut SessionService, chat: &DraftKey, engine: EngineGeneration, taken: TakenOut) {
    let chat = chat.session.clone().unwrap();
    let taken = TakenOut { has_looked: sessions.snapshot().left_in(&chat).looks, ..taken };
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
            QueuedProbe::Absent | QueuedProbe::NoChat => ReconcileOutcome::Absent,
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
    sessions.apply(Command::AccountIs(here(1, account("a")))).unwrap();
    let id = sends(&mut sessions, &ids, &slot, "one");
    sessions.begin_outgoing_step(&OutgoingStep::Send { id: id.clone(), engine: A });
    signs_in(&mut sessions, account("b"));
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
    let left = next_run.snapshot().left_in(chat.session.as_ref().unwrap());
    assert!(left.messages.is_empty(), "nothing of it is asked for again");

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
    signs_in(&mut sessions, account("b"));
    assert_eq!(chats.each_ref().map(|chat| shown(&sessions, chat)), ["one", "two"]);
    assert_eq!(sessions.take_returned_queued(), chats);
    assert_eq!(next(&sessions, B, 0), chats.each_ref().map(|chat| take_out(chat, B)));

    let item = InboxItemId::new(sent[0].as_str()).unwrap();
    let inbox =
        vec![QueuedPrompt { id: item, text: String::from("one"), files: Vec::new(), delivery: PromptDelivery::Queue }];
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
    signs_in(&mut sessions, account("b"));
    sessions.begin_outgoing_step(&take_out(&chats[0], B));
    assert_eq!(next(&sessions, B, 0), [take_out(&chats[1], B)], "it is asked once");
    signs_in(&mut sessions, account("b"));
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
    signs_in(&mut sessions, account("b"));
    let mut sessions = next_run(&sessions);
    sessions.apply(Command::AccountIs(here(1, account("b")))).unwrap();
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
/// let go of what they made. By which name each waits is on the disk before that, so the application can be over before
/// the change, after it, or after any answer of the engine, also one it did not live to hear. The account can change
/// once more meanwhile. A chat at rest has nothing.
#[test]
fn the_commands_another_account_left_are_in_their_chat_as_they_were_written() {
    let made = ["msg_a", "msg_b", "msg_c"].map(|id| MessageId::new(id).unwrap());
    for (quits_at, changes_again) in [None, Some(0), Some(1), Some(2), Some(3), Some(4)]
        .into_iter()
        .flat_map(|quits_at| [false, true].map(|changes_again| (quits_at, changes_again)))
    {
        let (mut sessions, ids, chat) = (of_a(), SequentialIdMint::default(), key(1, Some("ses_1")));
        let may_quit = |sessions: &mut SessionService, at: usize| {
            if quits_at == Some(at) {
                *sessions = next_run(sessions);
                sessions.apply(Command::AccountIs(here(1, account(if at == 0 { "a" } else { "b" })))).unwrap();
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
        signs_in(&mut sessions, account("b"));
        may_quit(&mut sessions, 1);
        sessions.apply(Command::ChatShown { key: chat.clone() }).unwrap();
        assert_eq!(shown(&sessions, &chat), "", "one of them runs, and nobody knows yet which");
        if changes_again {
            for who in ["a", "b"] {
                signs_in(&mut sessions, account(who));
            }
        }
        assert_eq!(sessions.snapshot().left_in(&session("ses_1")), ToTakeOut { looks: true, ..ToTakeOut::default() });
        let waits = made[1..].iter().map(|id| WaitsThere::Said(queued(id, "# what the engine made of it"))).collect();
        is_asked(&mut sessions, &chat, B, TakenOut { waits, is_all: true, ..TakenOut::default() });
        let left = ToTakeOut { messages: made[1..].iter().cloned().collect(), looks: true };
        assert_eq!(sessions.snapshot().left_in(&session("ses_1")), left, "{quits_at:?}");
        assert_eq!(next(&sessions, B, u64::MAX), [], "nothing is let go of that the disk does not have");
        is_kept(&mut sessions);
        assert_eq!(next(&sessions, B, 0), [take_out(&chat, B)], "{quits_at:?}");
        may_quit(&mut sessions, 2);
        is_asked(&mut sessions, &chat, B, TakenOut { is_all: false, ..gone(&made[2]) });
        sessions.apply(Command::ChatShown { key: chat.clone() }).unwrap();
        assert_eq!(shown(&sessions, &chat), "/review", "{quits_at:?}");
        may_quit(&mut sessions, 3);
        let left = ToTakeOut { messages: BTreeSet::from([made[1].clone()]), looks: true };
        assert_eq!(sessions.snapshot().left_in(&session("ses_1")), left);
        is_asked(&mut sessions, &chat, B, gone(&made[1]));
        may_quit(&mut sessions, 4);
        assert!(!sessions.snapshot().has_a_next_step());
        sessions.apply(Command::ChatShown { key: chat.clone() }).unwrap();
        let mut back = vec![shown(&sessions, &chat)];
        back.extend(sessions.snapshot().set_aside(&chat).iter().map(|aside| aside.said.text.clone()));
        back.sort();
        assert_eq!(back, ["/init mind the tests", "/review"], "{quits_at:?}");
    }
}

/// The document of an earlier run cannot be read, so nobody can say of whom it is what waits in a queue: it is in its chat
/// again as the engine has it. The document is read after all, before the engine let go of that or once it did: what it
/// says of the same messages does not come once more, and a command is there as it was written.
#[test]
fn what_nobody_could_claim_is_there_once_when_its_document_is_read_after_all() {
    for is_out in [false, true] {
        let (mut earlier, ids, chat) = (of_a(), SequentialIdMint::default(), key(1, Some("ses_1")));
        let one = sends(&mut earlier, &ids, &chat, "one");
        earlier.begin_outgoing_step(&OutgoingStep::Send { id: one.clone(), engine: A });
        earlier.settle_prompt_submission(&one, PromptAdmission::Admitted.into()).unwrap();
        let review = sends(&mut earlier, &ids, &chat, "/review");
        earlier.begin_outgoing_step(&OutgoingStep::Send { id: review.clone(), engine: A });
        let command = SentCommand {
            name: String::from("review"),
            messages: BTreeSet::from([one.as_str().to_owned()]),
            ..SentCommand::default()
        };
        let receipt = PromptReceipt { command: Some(command), ..PromptAdmission::Admitted.into() };
        earlier.settle_prompt_submission(&review, receipt).unwrap();
        earlier.keep_drafts();
        let texts = UnsentTexts::decode(&earlier.snapshot().unsent.encode()).unwrap();

        let mut sessions = SessionService::new();
        sessions.apply(Command::AccountIs(here(1, account("b")))).unwrap();
        sessions.apply(Command::UnsentLooked { is_all: false }).unwrap();
        let later = sends(&mut sessions, &ids, &chat, "of b");
        sessions.apply(Command::UnsentLooked { is_all: false }).unwrap();
        let made = MessageId::new("msg_made").unwrap();
        let waits = [(&one, "one"), (&made, "# what the engine made of it")];
        let waits = waits.map(|(id, text)| WaitsThere::Said(queued(id, text))).to_vec();
        is_asked(&mut sessions, &chat, B, TakenOut { waits, is_all: true, ..TakenOut::default() });
        is_kept(&mut sessions);
        let is_let_go = |sessions: &mut SessionService| {
            let gone = vec![one.clone(), made.clone()];
            is_asked(sessions, &chat, B, TakenOut { gone, is_all: true, ..TakenOut::default() });
        };
        if is_out {
            is_let_go(&mut sessions);
        }
        sessions.apply(Command::UnsentRead { texts }).unwrap();
        sessions.apply(Command::UnsentLooked { is_all: true }).unwrap();
        if !is_out {
            // Nothing runs there, which is no word about what is still to be taken out.
            let waits = vec![queued(&one, "one"), queued(&made, "# what the engine made of it")];
            sessions.apply_history(session("ses_1"), history(B, HistoryExecution::Idle, waits)).unwrap();
            assert!(!next(&sessions, B, u64::MAX).contains(&OutgoingStep::Send { id: later.clone(), engine: B }));
            is_let_go(&mut sessions);
        }
        sessions.apply(Command::ChatShown { key: chat.clone() }).unwrap();
        let mut back = vec![shown(&sessions, &chat)];
        back.extend(sessions.snapshot().set_aside(&chat).iter().map(|aside| aside.said.text.clone()));
        let mut words: Vec<_> = back.iter().flat_map(|text| text.split('\n')).filter(|line| !line.is_empty()).collect();
        words.sort_unstable();
        assert_eq!(words, ["/review", "one"], "is out: {is_out}");
        let on_its_way: Vec<_> = sessions.snapshot().outgoing.keys().collect();
        assert_eq!(on_its_way, [&later], "is out: {is_out}");
    }
}

/// The file of the message that is given back, and another one.
const ITS_FILE: &str = "file:///a.md";
const ANOTHER: &str = "file:///b.md";

fn writes(sessions: &mut SessionService, chat: &DraftKey, text: &str) {
    sessions.apply(Command::EditDraft { key: chat.clone(), text: text.to_owned() }).unwrap();
}

fn attaches(sessions: &mut SessionService, chat: &DraftKey, url: &str) {
    let attachment = AttachmentRef { mime: String::new(), url: url.to_owned(), filename: None };
    sessions.apply(Command::AttachToDraft { key: chat.clone(), attachment, content: None }).unwrap();
}

/// The text and the files in the composer of `chat`.
fn has(sessions: &SessionService, chat: &DraftKey) -> (String, Vec<String>) {
    let draft = sessions.snapshot().drafts.get(chat).cloned().unwrap_or_default();
    (draft.text, draft.attachments.into_iter().map(|file| file.url).collect())
}

fn of(text: &str, files: &[&str]) -> (String, Vec<String>) {
    (text.to_owned(), files.iter().map(|file| (*file).to_owned()).collect())
}

/// `who` starts the application again, and the document of the first run cannot be read still.
fn begins_again(sessions: &mut SessionService, who: &str) {
    sessions.keep_drafts();
    *sessions = next_run(sessions);
    sessions.apply(Command::AccountIs(here(1, account(who)))).unwrap();
    sessions.apply(Command::UnsentLooked { is_all: false }).unwrap();
}

/// `one` with its file waits in the queue of an engine, and the document of the run that sent it cannot be read: so it is
/// given back in the words of the engine. That is still to take it out, or it is in the composer already if it `is_out`.
/// Returns what the document says as well.
fn one_is_given_back(is_a_draft_there: bool, is_out: bool) -> GivenBack {
    is_given_back("one", &[], is_a_draft_there, is_out)
}

type GivenBack = (SessionService, SequentialIdMint, DraftKey, MessageId, UnsentTexts);

/// The same with a message that says `text`, of which the engine names the files `named`.
fn is_given_back(text: &str, named: &[&str], is_a_draft_there: bool, is_out: bool) -> GivenBack {
    let (mut earlier, ids, chat) = (of_a(), SequentialIdMint::default(), key(1, Some("ses_1")));
    attaches(&mut earlier, &chat, ITS_FILE);
    let one = sends(&mut earlier, &ids, &chat, text);
    earlier.begin_outgoing_step(&OutgoingStep::Send { id: one.clone(), engine: A });
    // Its answer may be lost: then it was in the composer again as that run ended.
    let lost = || ambiguous(AmbiguousCause::Timeout);
    let answer = if is_a_draft_there { lost() } else { PromptAdmission::Admitted };
    earlier.settle_prompt_submission(&one, answer.into()).unwrap();
    earlier.keep_drafts();
    let texts = UnsentTexts::decode(&earlier.snapshot().unsent.encode()).unwrap();

    let mut sessions = SessionService::new();
    sessions.apply(Command::UnsentRead { texts: UnsentTexts::default() }).unwrap();
    sessions.apply(Command::AccountIs(here(1, account("b")))).unwrap();
    sessions.apply(Command::UnsentLooked { is_all: false }).unwrap();
    sends(&mut sessions, &ids, &chat, "of b");
    let file = |url: &&str| AttachmentPart { url: (*url).to_owned(), ..AttachmentPart::default() };
    let waits = QueuedPrompt { files: named.iter().map(file).collect(), ..queued(&one, text) };
    let waits = vec![WaitsThere::Said(waits)];
    is_asked(&mut sessions, &chat, B, TakenOut { waits, is_all: true, ..TakenOut::default() });
    is_kept(&mut sessions);
    if is_out {
        is_asked(&mut sessions, &chat, B, gone(&one));
        sessions.apply(Command::ChatShown { key: chat.clone() }).unwrap();
        assert_eq!(has(&sessions, &chat), of(text, named));
    }
    (sessions, ids, chat, one, texts)
}

/// All an engine says of such a message is its words. With its document the rest of it is there, its files among that:
/// while it is still to be taken out, once it is a draft, and in the next run. What the user wrote on since stays as it is
/// and has the files, those of the message before their own. One they emptied or sent has nothing more to come.
#[test]
fn what_nobody_could_claim_has_its_files_once_its_document_is_read() {
    type Since = fn(&mut SessionService, &DraftKey, &SequentialIdMint);
    type Has = (&'static str, &'static [&'static str]);
    fn attaches_both(sessions: &mut SessionService, chat: &DraftKey) {
        [ANOTHER, ITS_FILE].iter().for_each(|file| attaches(sessions, chat, file));
    }
    fn does_not_send(sessions: &mut SessionService, chat: &DraftKey, ids: &SequentialIdMint) {
        let id = sends(sessions, ids, chat, "one more");
        sessions.finish_outgoing_return_to_draft(&id);
    }
    let its: &[&str] = &[ITS_FILE];
    let cases: [(&str, bool, Since, Has); 10] = [
        ("it is still to be taken out", false, |_, _, _| {}, ("one", its)),
        ("it is a draft", true, |_, _, _| {}, ("one", its)),
        ("the next run has it", true, |sessions, _, _| begins_again(sessions, "b"), ("one", its)),
        ("the user went on writing", true, |sessions, key, _| writes(sessions, key, "one more"), ("one more", its)),
        (
            "the next run has what they wrote",
            true,
            |sessions, key, _| {
                writes(sessions, key, "one more");
                begins_again(sessions, "b");
            },
            ("one more", its),
        ),
        (
            "the user attached both",
            true,
            |sessions, key, _| attaches_both(sessions, key),
            ("one", &[ITS_FILE, ANOTHER]),
        ),
        ("what they made of it did not go out", true, does_not_send, ("one more", its)),
        ("the user removed it", true, |sessions, key, _| writes(sessions, key, ""), ("", &[])),
        (
            "the user removed it and wrote something else",
            true,
            |sessions, key, _| ["", "else"].iter().for_each(|text| writes(sessions, key, text)),
            ("else", &[]),
        ),
        ("the user sent it", true, |sessions, key, ids| _ = sends(sessions, ids, key, "one"), ("", &[])),
    ];
    for is_a_draft_there in [false, true] {
        for (what, is_out, since, (text, files)) in cases {
            let (mut sessions, ids, chat, one, texts) = one_is_given_back(is_a_draft_there, is_out);
            since(&mut sessions, &chat, &ids);
            sessions.apply(Command::UnsentRead { texts }).unwrap();
            sessions.apply(Command::UnsentLooked { is_all: true }).unwrap();
            if !is_out {
                is_asked(&mut sessions, &chat, B, gone(&one));
            }
            sessions.apply(Command::ChatShown { key: chat.clone() }).unwrap();
            let what = format!("{what}, a draft there: {is_a_draft_there}");
            assert_eq!(has(&sessions, &chat), of(text, files), "{what}");
            assert!(sessions.snapshot().set_aside(&chat).is_empty(), "{what}");
            if !files.is_empty() {
                let id = sends(&mut sessions, &ids, &chat, text);
                assert_eq!(sessions.snapshot().outgoing[&id].confirmed.attachments.len(), files.len(), "{what}");
            }
        }
    }
}

/// The message is a file alone. It is in the input of its chat with that and no words, in every window and in the next run,
/// and one press sends it. An engine that does not name the file leaves nothing to be seen, and nothing is lost for that:
/// the file is there once the document can be read, in the next run too.
#[test]
fn a_file_alone_that_nobody_could_claim_is_a_message_like_any_other() {
    for named in [&[ITS_FILE][..], &[]] {
        for is_next_run in [false, true] {
            let what = format!("the engine names {named:?}, the next run: {is_next_run}");
            let (mut sessions, ids, chat, _, texts) = is_given_back("", named, false, true);
            assert!(sessions.snapshot().set_aside(&chat).is_empty(), "{what}");
            if !named.is_empty() {
                let other = key(2, Some("ses_1"));
                sessions.apply(Command::ChatShown { key: other.clone() }).unwrap();
                assert_eq!(has(&sessions, &other), of("", named), "{what}");
            }
            if is_next_run {
                begins_again(&mut sessions, "b");
                sessions.apply(Command::ChatShown { key: chat.clone() }).unwrap();
                assert_eq!(has(&sessions, &chat), of("", named), "{what}");
            }
            if named.is_empty() {
                sessions.apply(Command::UnsentRead { texts }).unwrap();
                sessions.apply(Command::UnsentLooked { is_all: true }).unwrap();
                sessions.apply(Command::ChatShown { key: chat.clone() }).unwrap();
            }
            assert_eq!(has(&sessions, &chat), of("", &[ITS_FILE]), "{what}");
            let id = sends(&mut sessions, &ids, &chat, "");
            let sent = &sessions.snapshot().outgoing[&id];
            let file =
                |url: &str| PromptPartSnapshotV1::File { mime: String::new(), url: url.to_owned(), filename: None };
            assert_eq!((sent.submission.text.as_str(), &sent.submission.parts), ("", &vec![file(ITS_FILE)]), "{what}");
            assert_eq!(has(&sessions, &chat), of("", &[]), "{what}");
        }
    }
}

/// The engine names the file, so it is there at once. What was kept brings it no second time once it can be read, also where
/// the user wrote on, and not at all where they took it out.
#[test]
fn a_file_the_engine_named_is_there_once() {
    type Since = fn(&mut SessionService, &DraftKey);
    fn takes_out(sessions: &mut SessionService, chat: &DraftKey) {
        sessions.apply(Command::RemoveDraftAttachment { key: chat.clone(), url: ITS_FILE.to_owned() }).unwrap();
    }
    let cases: [(Since, (&str, &[&str])); 3] = [
        (|_, _| {}, ("one", &[ITS_FILE])),
        (|sessions, chat| writes(sessions, chat, "one more"), ("one more", &[ITS_FILE])),
        (takes_out, ("one", &[])),
    ];
    for (since, (text, files)) in cases {
        let (mut sessions, _, chat, _, texts) = is_given_back("one", &[ITS_FILE], false, true);
        since(&mut sessions, &chat);
        assert_eq!(has(&sessions, &chat), of(text, files));
        sessions.apply(Command::UnsentRead { texts }).unwrap();
        sessions.apply(Command::ChatShown { key: chat.clone() }).unwrap();
        assert_eq!(has(&sessions, &chat), of(text, files));
    }
}

/// The file came along with what the user had written on, and they take it out again. It stays out, also when another
/// document says the same of the message, and in the next run.
#[test]
fn a_file_that_came_along_and_was_taken_out_stays_out() {
    let (mut sessions, _, chat, _, texts) = one_is_given_back(false, true);
    writes(&mut sessions, &chat, "one more");
    sessions.apply(Command::UnsentRead { texts: texts.clone() }).unwrap();
    assert_eq!(has(&sessions, &chat), of("one more", &[ITS_FILE]));
    sessions.apply(Command::RemoveDraftAttachment { key: chat.clone(), url: ITS_FILE.to_owned() }).unwrap();
    for _ in ["another document", "the next run"] {
        sessions.apply(Command::UnsentRead { texts: texts.clone() }).unwrap();
        sessions.apply(Command::ChatShown { key: chat.clone() }).unwrap();
        assert_eq!(has(&sessions, &chat), of("one more", &[]));
        begins_again(&mut sessions, "b");
    }
}

/// Two windows have it, and the user wrote below it in one of them. Each keeps what it says and has the file.
#[test]
fn every_window_has_the_files_of_what_nobody_could_claim() {
    let (mut sessions, _, chat, _, texts) = one_is_given_back(false, true);
    let other = key(2, Some("ses_1"));
    sessions.apply(Command::ChatShown { key: other.clone() }).unwrap();
    assert_eq!(has(&sessions, &other), of("one", &[]));
    writes(&mut sessions, &other, "one\n\nmore");
    sessions.apply(Command::UnsentRead { texts }).unwrap();
    sessions.apply(Command::UnsentLooked { is_all: true }).unwrap();
    assert_eq!(has(&sessions, &other), of("one\n\nmore", &[ITS_FILE]));
    assert_eq!(has(&sessions, &chat), of("one", &[ITS_FILE]));
    assert!(sessions.snapshot().set_aside(&chat).is_empty());
}

/// The account changes before the engine let go of it, so that may be at it still, and the user writes below it. Once the
/// engine says that it was, what it has is no part of the draft any more, and that is the file as well: whether a composer
/// has the draft or the next run is still to show it.
#[test]
fn what_an_engine_was_at_after_all_takes_its_files_along() {
    for is_next_run in [false, true] {
        let (mut sessions, _, chat, one, texts) = one_is_given_back(false, false);
        signs_in(&mut sessions, account("c"));
        assert_eq!(has(&sessions, &chat), of("one", &[]));
        writes(&mut sessions, &chat, "one\n\nmore");
        if is_next_run {
            begins_again(&mut sessions, "c");
        }
        sessions.apply(Command::UnsentRead { texts }).unwrap();
        if !is_next_run {
            assert_eq!(has(&sessions, &chat), of("one\n\nmore", &[ITS_FILE]));
        }
        is_asked(&mut sessions, &chat, C, TakenOut { arrived: vec![one], is_all: true, ..TakenOut::default() });
        sessions.apply(Command::ChatShown { key: chat.clone() }).unwrap();
        assert_eq!(has(&sessions, &chat), of("more", &[]), "the next run: {is_next_run}");
    }
}

/// Nothing waits in a chat that is at rest, whatever commands it had, so another account finds nothing to ask for there.
#[test]
fn a_command_that_was_carried_out_is_not_left_by_anybody() {
    let (mut sessions, ids, chat) = (of_a(), SequentialIdMint::default(), key(1, Some("ses_1")));
    let id = sends(&mut sessions, &ids, &chat, "/init now");
    sessions.begin_outgoing_step(&OutgoingStep::Send { id: id.clone(), engine: A });
    let command = Some(SentCommand { name: String::from("init"), ..SentCommand::default() });
    let receipt = PromptReceipt { command, ..PromptAdmission::Admitted.into() };
    sessions.settle_prompt_submission(&id, receipt).unwrap();
    sessions.apply_history(session("ses_1"), history(A, HistoryExecution::Idle, Vec::new())).unwrap();
    signs_in(&mut sessions, account("b"));
    assert!(!sessions.snapshot().has_a_next_step());
}

/// Nobody could read who is signed in, or nobody had yet, and by now it is known. Whoever finds that out first says it, and
/// it is said once more as the sign-in is announced: nobody else is there for having been told twice. What waited for the
/// account waits on, and what was written in this run goes its way.
#[test]
fn who_is_signed_in_may_be_told_more_than_once() {
    type Tells = fn(SignedIn) -> Command;
    let ways: [&[Tells]; 4] = [
        &[Command::AccountChanged],
        &[Command::AccountIs, Command::AccountChanged],
        &[Command::AccountChanged, Command::AccountIs],
        &[Command::AccountIs, Command::AccountIs, Command::AccountChanged, Command::AccountChanged],
    ];
    for (at, way) in ways.into_iter().enumerate() {
        for (is_unread, who) in [(false, "a"), (true, "a"), (false, "b"), (true, "b")] {
            let what = format!("{at}, {is_unread}, {who}");
            let (before, ids, chats, sent) = two_wait();
            let mut sessions = next_run(&before);
            if is_unread {
                sessions.apply(Command::AccountUnread).unwrap();
            }
            for chat in &chats {
                sessions.apply(Command::ChatShown { key: chat.clone() }).unwrap();
            }
            let mine = sends(&mut sessions, &ids, &key(1, Some("ses_4")), "mine");
            sessions.decide_outgoing_model(&mine, None, None);
            way.iter().for_each(|tells| _ = sessions.apply(tells(here(2, account(who)))).unwrap());
            let is_theirs = who == "a";
            let texts = if is_theirs { [""; 2] } else { ["one", "two"] };
            assert_eq!(chats.each_ref().map(|chat| shown(&sessions, chat)), texts, "{what}");
            assert_eq!(sessions.take_returned_queued().len(), if is_theirs { 0 } else { 2 }, "{what}");
            let ask = |id: &MessageId, chat| OutgoingStep::Ask { id: id.clone(), engine: B, session: session(chat) };
            let asked = [ask(&sent[0], "ses_1"), ask(&sent[1], "ses_2")];
            let of_theirs = if is_theirs { asked } else { chats.each_ref().map(|chat| take_out(chat, B)) };
            let goes = OutgoingStep::Save { id: mine, for_engine: Some(B) };
            assert_eq!(next(&sessions, B, 0), [&of_theirs[..], &[goes]].concat(), "{what}");
        }
    }
}

/// `one` waits in the queue of the engine and `two` behind it, as the sign-in is over, and the same person signs in again.
/// Both go on waiting, and nothing goes out by itself: the next message has all of them go on, in the order they were
/// sent in. The engine that comes has `one` in its queue still, and nobody takes that out.
#[test]
fn what_waits_as_a_sign_in_is_over_goes_out_with_the_next_press_of_the_same_account() {
    let (mut sessions, ids, chat) = (of_a(), SequentialIdMint::default(), key(1, Some("ses_1")));
    let works = HistoryExecution::Running { turn_id: None };
    sessions.apply_history(session("ses_1"), history(A, works, Vec::new())).unwrap();
    let [one, two] = ["one", "two"].map(|text| sends(&mut sessions, &ids, &chat, text));
    sessions.begin_outgoing_step(&OutgoingStep::Send { id: one.clone(), engine: A });
    sessions.settle_prompt_submission(&one, PromptAdmission::Admitted.into()).unwrap();
    for _ in ["it is over", "it begins again"] {
        signs_in(&mut sessions, account("a"));
        assert_eq!((shown(&sessions, &chat).as_str(), sessions.take_returned_queued()), ("", Vec::new()));
        assert_eq!(sessions.snapshot().left_in(&session("ses_1")), ToTakeOut::default());
        assert_eq!(sessions.snapshot().waits_in(&chat, true), Some(SendWaits::User));
    }
    sessions.apply(Command::StreamReconnected { generation: B }).unwrap();
    let ask = OutgoingStep::Ask { id: one.clone(), engine: B, session: session("ses_1") };
    assert_eq!(next(&sessions, B, u64::MAX - 1), std::slice::from_ref(&ask));
    sessions.begin_outgoing_step(&ask);
    sessions.settle_outgoing_ask(&one, B, QueuedProbe::StillQueued, false, 0);
    // That is written down, and nothing goes out by itself.
    let save = OutgoingStep::Save { id: one.clone(), for_engine: Some(B) };
    assert_eq!(next(&sessions, B, u64::MAX - 1), std::slice::from_ref(&save));
    sessions.begin_outgoing_step(&save);
    sessions.settle_outgoing_save(&one, Some(B), true, 0);
    assert_eq!(next(&sessions, B, u64::MAX - 1), []);

    let three = sends(&mut sessions, &ids, &chat, "three");
    [&two, &three].into_iter().for_each(|id| sessions.decide_outgoing_model(id, None, None));
    let mut sent = Vec::new();
    for _ in 0..6 {
        for step in next(&sessions, B, 0) {
            sessions.begin_outgoing_step(&step);
            match &step {
                OutgoingStep::Save { id, for_engine } => sessions.settle_outgoing_save(id, *for_engine, true, 0),
                OutgoingStep::Send { id, .. } => {
                    sessions.settle_prompt_submission(id, PromptAdmission::Admitted.into()).unwrap();
                    sent.push(id.clone());
                }
                other => panic!("{other:?}"),
            }
        }
    }
    assert_eq!(sent, [two, three], "in the order they were sent in, each once");
}

/// `one` waits in the queue of an engine that ends as it is to let go of it, for a folder was taken back, and the user
/// sends it now. It is not handed over: the same person signs in again, whichever of the two is heard of first, or its
/// file is gone. So it is in the input again and in no queue the page shows, and the engine that has it lets go of it
/// before anything goes to the chat. Sent from there it is a message no engine ever had.
#[test]
fn what_waits_in_a_queue_is_taken_out_as_its_next_hand_over_does_not_begin() {
    type Ends = fn(&mut SessionService, &MessageId);
    let known_first: Ends = |sessions, one| {
        signs_in(sessions, account("a"));
        sessions.prompt_not_sent(one);
    };
    let known_later: Ends = |sessions, one| {
        sessions.prompt_not_sent(one);
        signs_in(sessions, account("a"));
    };
    let file_gone: Ends = |sessions, one| {
        let gone = RefusedFile { name: String::from("a.png"), why: FileRefusal::Gone };
        sessions.end_outgoing_send(one, Some(B), PromptReceipt::held_back(HeldBack::File(gone)), true);
    };
    for (way, ends, engine) in
        [("known first", known_first, C), ("known later", known_later, C), ("a file is gone", file_gone, B)]
    {
        let (mut sessions, ids, chat) = (of_a(), SequentialIdMint::default(), key(1, Some("ses_1")));
        let works = HistoryExecution::Running { turn_id: None };
        sessions.apply_history(session("ses_1"), history(A, works, Vec::new())).unwrap();
        let one = sends(&mut sessions, &ids, &chat, "one");
        sessions.begin_outgoing_step(&OutgoingStep::Send { id: one.clone(), engine: A });
        sessions.settle_prompt_submission(&one, PromptAdmission::Admitted.into()).unwrap();
        sessions.note_engines(A, Some(LiveEngine { generation: A, fence_taken_back: true }));
        sessions.engine_lost(A);
        let back = OutgoingStep::ResetToHere { id: one.clone() };
        assert_eq!(next(&sessions, B, 0), std::slice::from_ref(&back), "{way}");
        sessions.begin_outgoing_step(&back);
        assert_eq!(shown(&sessions, &chat), "", "{way}: it waits for the user");
        assert!(sessions.set_outgoing_wish(&one, OutgoingWish::Now));
        sessions.begin_outgoing_step(&OutgoingStep::Send { id: one.clone(), engine: B });

        ends(&mut sessions, &one);
        assert_eq!(shown(&sessions, &chat), "one", "{way}");
        let inbox = vec![queued(&one, "one")];
        sessions.apply_history(session("ses_1"), history(engine, HistoryExecution::Idle, inbox)).unwrap();
        let waits = sessions.snapshot().timeline(&session("ses_1")).unwrap().dock().queue().len();
        assert_eq!((waits, next(&sessions, engine, 0)), (0, vec![take_out(&chat, engine)]), "{way}");
        is_asked(&mut sessions, &chat, engine, gone(&one));
        assert_eq!(sessions.snapshot().left_in(&session("ses_1")), ToTakeOut::default(), "{way}");
        assert_eq!(shown(&sessions, &chat), "one", "{way}");
        assert_ne!(sends(&mut sessions, &ids, &chat, "one"), one, "{way}");
    }
}

/// The sign-in and the messages are two files, and the application can end between the writes of them. So it is the
/// document that says whose the messages are: for that account they go on, and for another one or nobody they are as
/// after a change of the account, whichever of the two is read first. What is pressed in this run before is none of it.
#[test]
fn what_waited_in_an_earlier_run_goes_on_for_the_account_that_sent_it_alone() {
    for is_known_first in [false, true] {
        for who in [account("a"), account("b"), None] {
            let (mut before, ids, chats, _) = two_wait();
            let result = Ok(());
            before.apply(Command::CompactAnswered { session: session("ses_3"), tier: None, result }).unwrap();
            let texts = UnsentTexts::decode(&before.snapshot().unsent.encode()).unwrap();
            let mut sessions = SessionService::new();
            let known = Command::AccountIs(here(1, who.clone()));
            let read = Command::UnsentRead { texts };
            let [first, then] = if is_known_first { [known, read] } else { [read, known] };
            sessions.apply(first).unwrap();
            let mine = sends(&mut sessions, &ids, &key(1, Some("ses_4")), "mine");
            sessions.apply(then).unwrap();
            for chat in &chats {
                sessions.apply(Command::ChatShown { key: chat.clone() }).unwrap();
            }
            let is_again = who != account("a");
            let what = format!("{who:?}, {is_known_first}");
            let texts = if is_again { ["one", "two"] } else { [""; 2] };
            assert_eq!(chats.each_ref().map(|chat| shown(&sessions, chat)), texts, "{what}");
            assert_eq!(sessions.take_returned_queued().len(), if is_again { 2 } else { 0 }, "{what}");
            let [one, two, three] = ["ses_1", "ses_2", "ses_3"].map(session);
            let taken: Vec<_> = next(&sessions, B, 0)
                .into_iter()
                .filter_map(|step| match step {
                    OutgoingStep::TakeOut { chat, .. } => Some(chat),
                    _ => None,
                })
                .collect();
            assert_eq!(taken, if is_again { vec![one, two, three] } else { Vec::new() }, "{what}");
            assert!(sessions.snapshot().outgoing[&mine].place.is_here(), "{what}");
            assert_eq!(sessions.snapshot().outgoing.len(), if is_again { 1 } else { 3 }, "{what}");
        }
    }
}

/// The sign-in is there and could not be read, which is not the same as that nobody is signed in: what waited goes on
/// waiting, whichever of the two files is read first and also once an engine says that it has it. No engine is asked for
/// it, and nothing else goes to its chat, for that would have the engine go on with it. Every other chat goes on. Once it
/// is read who that is, the messages are of that account or in the input again.
#[test]
fn what_waited_in_an_earlier_run_waits_on_while_nobody_can_read_who_is_signed_in() {
    for is_unread_first in [false, true] {
        for who in [account("a"), account("b"), None] {
            let what = format!("{who:?}, {is_unread_first}");
            let (before, ids, chats, sent) = two_wait();
            let texts = UnsentTexts::decode(&before.snapshot().unsent.encode()).unwrap();
            let mut sessions = SessionService::new();
            let (unread, read) = (Command::AccountUnread, Command::UnsentRead { texts });
            let [first, then] = if is_unread_first { [unread, read] } else { [read, unread] };
            sessions.apply(first).unwrap();
            sessions.apply(then).unwrap();
            for chat in &chats {
                sessions.apply(Command::ChatShown { key: chat.clone() }).unwrap();
            }
            let queued = QueuedPrompt {
                id: InboxItemId::new(sent[0].as_str()).unwrap(),
                text: "one".to_owned(),
                files: Vec::new(),
                delivery: PromptDelivery::Queue,
            };
            sessions.apply_history(session("ses_1"), history(B, HistoryExecution::Idle, vec![queued])).unwrap();
            assert_eq!(next(&sessions, B, 0), [], "{what}");
            assert_eq!(chats.each_ref().map(|chat| shown(&sessions, chat)), [""; 2], "{what}");
            assert!(sessions.take_returned_queued().is_empty(), "{what}");
            let waits = |sessions: &SessionService, chat: &DraftKey| sessions.snapshot().waits_in(chat, true);
            assert_eq!(chats.each_ref().map(|chat| waits(&sessions, chat)), [Some(SendWaits::Account); 2], "{what}");

            let [behind, other] = [&chats[0], &key(1, Some("ses_4"))].map(|chat| {
                let id = sends(&mut sessions, &ids, chat, "mine");
                sessions.decide_outgoing_model(&id, None, None);
                id
            });
            let goes = |sessions: &SessionService, sent: &MessageId| {
                let is_it = |step: &OutgoingStep| matches!(step, OutgoingStep::Save { id, .. } if id == sent);
                next(sessions, B, 0).iter().any(is_it)
            };
            assert_eq!([&behind, &other].map(|id| goes(&sessions, id)), [false, true], "{what}");
            let compact = EngineControl::Compact { session: session("ses_1"), directory: dir(), tier: None };
            assert!(sessions.turn_asked(None, &compact));
            assert_eq!(sessions.next_turn(), None, "{what}");

            sessions.apply(Command::AccountIs(here(1, who.clone()))).unwrap();
            let is_theirs = who == account("a");
            let texts = if is_theirs { [""; 2] } else { ["one", "two"] };
            assert_eq!(chats.each_ref().map(|chat| shown(&sessions, chat)), texts, "{what}");
            assert_eq!(sessions.take_returned_queued().len(), if is_theirs { 0 } else { 2 }, "{what}");
            assert_ne!(waits(&sessions, &chats[0]), Some(SendWaits::Account), "{what}");
            let asked = OutgoingStep::Ask { id: sent[1].clone(), engine: B, session: session("ses_2") };
            assert_eq!(next(&sessions, B, 0).contains(&asked), is_theirs, "{what}");
            // What another one left there is taken out before anything goes to that chat.
            assert_eq!(goes(&sessions, &behind), is_theirs, "{what}");
            assert_eq!(next(&sessions, B, 0).contains(&take_out(&chats[0], B)), !is_theirs, "{what}");
        }
    }
}

/// Something holds the engine as two chats send, one after the other. Each waits for that from its own press on and only
/// once, and what is behind another message in its chat does not wait for it yet.
#[test]
fn each_chat_waits_for_what_holds_an_engine_from_its_own_press_on() {
    let (mut sessions, ids) = (of_a(), SequentialIdMint::default());
    let [one, two] = [key(1, Some("ses_1")), key(1, Some("ses_2"))];
    let at = MonotonicInstant::from_nanos;
    let first = sends(&mut sessions, &ids, &one, "one");
    let behind = sends(&mut sessions, &ids, &one, "behind it");
    sessions.engine_is_held(at(1), true);
    let other = sends(&mut sessions, &ids, &two, "two");
    let since = |sessions: &SessionService, id: &MessageId| sessions.snapshot().outgoing[id].held_since();
    assert_eq!([&first, &behind, &other].map(|id| since(&sessions, id)), [Some(at(1)), None, None]);
    sessions.engine_is_held(at(2), true);
    assert_eq!([&first, &behind, &other].map(|id| since(&sessions, id)), [Some(at(1)), None, Some(at(2))]);
    sessions.take_back_here_matching(|chat| *chat == one);
    let next = sends(&mut sessions, &ids, &one, "one again");
    sessions.engine_is_held(at(3), true);
    assert_eq!([&other, &next].map(|id| since(&sessions, id)), [Some(at(2)), Some(at(3))]);
}

/// The user takes back what waits for a sign-in that could not be read, and need not wait for that: an engine lets go of
/// it, and what is written in its chat goes out then.
#[test]
fn what_waits_for_an_unread_sign_in_can_be_taken_back() {
    let (before, ids, chats, sent) = two_wait();
    let mut sessions = next_run(&before);
    sessions.apply(Command::AccountUnread).unwrap();
    sessions.apply(Command::ChatShown { key: chats[0].clone() }).unwrap();
    let mine = sends(&mut sessions, &ids, &chats[0], "mine");
    sessions.decide_outgoing_model(&mine, None, None);
    assert_eq!(sessions.stop_waiting_in(&chats[0]).len(), 2);
    let mine = sends(&mut sessions, &ids, &chats[0], "mine");
    sessions.decide_outgoing_model(&mine, None, None);
    let back = OutgoingStep::ReturnToDraft { id: sent[0].clone() };
    assert_eq!(next(&sessions, B, 0), std::slice::from_ref(&back));
    sessions.begin_outgoing_step(&back);
    assert_eq!(next(&sessions, B, 0), [take_out(&chats[0], B)]);
    is_asked(&mut sessions, &chats[0], B, gone(&sent[0]));
    let steps = next(&sessions, B, 0);
    assert!(matches!(&steps[..], [OutgoingStep::Save { id, .. }] if *id == mine), "{steps:?}");
}

/// What was put aside for a clear that came to nothing is of the account that was there then.
#[test]
fn what_is_taken_up_again_is_still_of_its_own_account() {
    for who in ["a", "b"] {
        let (mut sessions, _, chats, _) = two_wait();
        let mut since = SessionService::new();
        since.apply(Command::AccountIs(here(if who == "a" { 1 } else { 2 }, account(who)))).unwrap();
        sessions.go_on_after(since);
        let texts = if who == "a" { [""; 2] } else { ["one", "two"] };
        assert_eq!(chats.each_ref().map(|chat| shown(&sessions, chat)), texts, "{who}");
    }
}

/// The user removes a message while no engine runs and none is to come. The last one had it in its queue, so the next one
/// lets go of it before anything else goes to the chat, in whichever run that is. The page has it no more, and what waits
/// beside it is left alone.
#[test]
fn what_is_removed_while_no_engine_runs_is_out_of_the_queue_before_anything_else_goes_there() {
    for is_next_run in [false, true] {
        let (mut sessions, ids, chat) = (of_a(), SequentialIdMint::default(), key(1, Some("ses_1")));
        let sent = ["one", "two"].map(|text| {
            let id = sends(&mut sessions, &ids, &chat, text);
            sessions.begin_outgoing_step(&OutgoingStep::Send { id: id.clone(), engine: A });
            sessions.settle_prompt_submission(&id, PromptAdmission::Admitted.into()).unwrap();
            id
        });
        let inbox = || sent.iter().zip(["one", "two"]).map(|(id, text)| queued(id, text)).collect::<Vec<_>>();
        let works = HistoryExecution::Running { turn_id: None };
        sessions.apply_history(session("ses_1"), history(A, works, inbox())).unwrap();
        sessions.engine_lost(A);
        assert!(sessions.set_outgoing_wish(&sent[0], OutgoingWish::Drop));
        let world = OutgoingWorld {
            now_ms: 0,
            current_engine: None,
            engines: &sessions.snapshot().engines,
            may_start: Some(false),
            blocked_by_call: &|_, _| false,
        };
        let steps = plan_outgoing_steps(&sessions.snapshot().outgoing, &world);
        assert_eq!(steps.len(), 1, "{steps:?}");
        sessions.begin_outgoing_step(&steps[0]);
        let shows = |sessions: &SessionService| {
            let queue = sessions.snapshot().timeline(&session("ses_1")).unwrap().dock().queue();
            queue.iter().map(|queued| queued.text.clone()).collect::<Vec<_>>()
        };
        assert_eq!(shows(&sessions), ["two"]);
        if is_next_run {
            sessions = next_run(&sessions);
            sessions.apply(Command::AccountIs(here(1, account("a")))).unwrap();
            sessions.apply(Command::ChatShown { key: chat.clone() }).unwrap();
        }
        sessions.apply_history(session("ses_1"), history(B, HistoryExecution::Idle, inbox())).unwrap();
        assert_eq!(shows(&sessions), ["two"]);
        assert_eq!(shown(&sessions, &chat), "");
        let left = ToTakeOut { messages: BTreeSet::from([sent[0].clone()]), looks: false };
        assert_eq!(sessions.snapshot().left_in(&session("ses_1")), left);
        let mine = sends(&mut sessions, &ids, &chat, "mine");
        let goes = |step: &OutgoingStep| matches!(step, OutgoingStep::Save { id, .. } | OutgoingStep::Send { id, .. } if *id == mine);
        let steps = next(&sessions, B, 0);
        assert!(steps.contains(&take_out(&chat, B)) && !steps.iter().any(goes), "{steps:?}");
        is_asked(&mut sessions, &chat, B, gone(&sent[0]));
        assert_eq!(sessions.snapshot().left_in(&session("ses_1")), ToTakeOut::default());
        assert!(sessions.snapshot().outgoing.contains_key(&sent[1]));
    }
}

/// The queue of an engine, and what that answers to whoever tells it to let go of something, if it does not do that.
struct Queue(Mutex<Vec<WaitsThere>>, Result<(), ControlFailure>);

impl PromptReconcilePort for Queue {
    fn probe_admitted(&self, _: &SessionId, _: &MessageId) -> ReconcileOutcome {
        ReconcileOutcome::StillUnknown
    }

    /// It does not find what is there.
    fn probe_queued(&self, _: &SessionId, _: &MessageId) -> QueuedProbe {
        QueuedProbe::Absent
    }

    fn in_queue(&self, _: &SessionId) -> Option<Vec<WaitsThere>> {
        Some(self.0.lock().unwrap().clone())
    }
}

impl EngineControlPort for Queue {
    fn control(&self, request: &EngineControl) -> Result<(), ControlFailure> {
        let EngineControl::CancelQueued { item, .. } = request else { panic!("{request:?}") };
        self.1?;
        self.0.lock().unwrap().retain(|waits| waits.item() != item);
        Ok(())
    }
}

/// An engine lets go of what is named and says what else is there. That it does not find something says nothing unless it
/// answered before that it lets go of it: then it did, or had nothing of it.
#[test]
fn an_engine_lets_go_of_what_is_named_and_only_its_answer_says_so() {
    let [one, two] = ["msg_1", "msg_2"].map(|id| MessageId::new(id).unwrap());
    let summary = WaitsThere::Summary(InboxItemId::new("msg_summary").unwrap());
    let there = [WaitsThere::Said(queued(&one, "one")), WaitsThere::Said(queued(&two, "two")), summary];
    for (answer, is_gone) in [
        (Ok(()), true),
        (Err(ControlFailure::Unconfirmed), false),
        (Err(ControlFailure::EngineOffline), false),
        (Err(ControlFailure::Busy), false),
    ] {
        for looks in [true, false] {
            let queue = Queue(Mutex::new(there.to_vec()), answer);
            let left = ToTakeOut { messages: BTreeSet::from([one.clone()]), looks };
            let taken = crate::take_out(&queue, &queue, &session("ses_1"), &left);
            let gone = if is_gone { vec![one.clone()] } else { Vec::new() };
            let waits = if looks { there[1..].to_vec() } else { Vec::new() };
            assert_eq!(
                taken,
                TakenOut { arrived: Vec::new(), gone, waits, has_looked: looks, is_all: is_gone },
                "{answer:?}"
            );
            let still = queue.0.into_inner().unwrap();
            assert_eq!(still, if is_gone { &there[1..] } else { &there[..] }, "{answer:?}: nothing else is touched");
        }
    }
}

/// An engine says nothing of what was taken back since it was asked: it is asked once more, and nothing goes to the chat
/// before it answered for all of it.
#[test]
fn an_answer_is_none_for_what_was_taken_back_since_it_was_asked_for() {
    let (mut sessions, _, chats, sent) = two_wait();
    signs_in(&mut sessions, account("b"));
    let (chat, asks) = (session("ses_1"), take_out(&chats[0], B));
    for (gone, has_looked, is_over) in
        [(vec![], true, false), (vec![sent[0].clone()], false, false), (vec![], true, true)]
    {
        assert!(next(&sessions, B, 0).contains(&asks));
        sessions.begin_outgoing_step(&asks);
        let taken = TakenOut { gone, has_looked, is_all: true, ..TakenOut::default() };
        sessions.settle_step_outcome(StepOutcome::TakenOut { chat: chat.clone(), engine: B, taken }, 0);
        is_kept(&mut sessions);
        assert_eq!(sessions.snapshot().left_in(&chat) == ToTakeOut::default(), is_over);
    }
    assert!(!next(&sessions, B, 0).contains(&asks));
}

/// What another account left is everything there is, and a request to sum the chat up that goes with it is told about once
/// the engine has let go of it.
#[test]
fn a_summary_another_account_asked_for_is_out_before_that_is_told() {
    let (mut sessions, _, chats, sent) = two_wait();
    let summary = MessageId::new("msg_summary").unwrap();
    signs_in(&mut sessions, account("b"));
    let waits = vec![WaitsThere::Summary(InboxItemId::new("msg_summary").unwrap())];
    is_asked(&mut sessions, &chats[0], B, TakenOut { waits, ..gone(&sent[0]) });
    assert_eq!(sessions.take_dropped_summaries(), []);
    is_kept(&mut sessions);
    is_asked(&mut sessions, &chats[0], B, gone(&summary));
    assert_eq!(sessions.take_dropped_summaries(), [session("ses_1")]);
}

/// A request to sum a chat up is no message, and nobody but the engine has it by a name. It is remembered until the chat
/// has carried out all that waited in it.
#[test]
fn a_summary_that_was_asked_for_is_remembered_until_the_chat_is_through() {
    let asks = |sessions: &mut SessionService, result: Result<(), ControlFailure>| {
        sessions.apply(Command::CompactAnswered { session: session("ses_1"), tier: None, result }).unwrap();
    };
    let is_left = |mut sessions: SessionService| {
        signs_in(&mut sessions, account("b"));
        sessions.snapshot().left_in(&session("ses_1")).looks
    };
    for (result, is_there) in [
        (Ok(()), true),
        (Err(ControlFailure::Unconfirmed), true),
        (Err(ControlFailure::Refused), false),
        (Err(ControlFailure::EngineOffline), false),
    ] {
        let mut sessions = of_a();
        asks(&mut sessions, result);
        assert_eq!(is_left(sessions), is_there, "{result:?}");
    }
    let mut sessions = of_a();
    sessions.apply_history(session("ses_1"), history(A, HistoryExecution::Idle, Vec::new())).unwrap();
    asks(&mut sessions, Ok(()));
    for (seq, event, is_there) in [
        (2, TimelineEvent::ExecutionStarted { turn_id: None }, true),
        (3, TimelineEvent::ExecutionCutOff, true),
        (4, TimelineEvent::ExecutionIdle, false),
    ] {
        let live = LiveEvent { generation: A, seq: EventSeq::new(seq), event };
        sessions.apply_live_event(session("ses_1"), live);
        assert_eq!(is_left(sessions.clone()), is_there, "{seq}");
    }
}
