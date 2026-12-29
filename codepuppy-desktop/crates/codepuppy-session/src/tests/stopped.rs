//! Who stopped a turn, as a chat says it then and in the next run.

use codepuppy_contracts::entities::TurnId;

use super::session;
use super::timeline::{history, live, message, mid, pid};
use crate::service::SessionService;
use crate::timeline::{
    HistoryExecution, HistoryMessage, HistoryPart, MessageRole, PartPayload, StoppedPart, TextPart, TimelineEvent,
};
use crate::{Command, ControlFailure, EngineControl, UnsentTexts, controls_of};

const CHAT: &str = "ses_1";

fn turn(id: &str) -> Option<TurnId> {
    Some(TurnId::new(id).unwrap())
}

/// The question `id`, which begins a turn, and what the engine has of its answer: that it was `stopped`, as it stores
/// that, or a part of it alone.
fn stored(id: &str, stopped: bool) -> Vec<HistoryMessage> {
    let words = |text: &str| PartPayload::Text(TextPart { text: text.to_owned() });
    let part = |of: &str, payload| HistoryPart { id: pid(of), payload };
    let half = part(&format!("{id}:half"), words("从前"));
    let end = part(&format!("{id}:error"), PartPayload::Stopped(StoppedPart { by_user: false }));
    let said = [half].into_iter().chain(stopped.then_some(end)).collect();
    let question = message(id, MessageRole::User, vec![part(&format!("{id}:text:0"), words("写一篇"))]);
    let answer = message(&format!("{id}_answer"), MessageRole::Assistant, said);
    [question, answer].map(|message| HistoryMessage { turn_id: turn(id), ..message }).into()
}

/// A run of the application, with one chat.
struct Run {
    sessions: SessionService,
    seq: u64,
}

impl Run {
    fn new() -> Self {
        Self { sessions: SessionService::new(), seq: 0 }
    }

    fn hears(&mut self, event: TimelineEvent) {
        self.seq += 1;
        self.sessions.apply_live_event(session(CHAT), live(1, self.seq, event));
    }

    /// The turn `id` runs, and something of its answer is there.
    fn begins(&mut self, id: &str) {
        self.hears(TimelineEvent::MessageStarted { message_id: mid(id), role: MessageRole::User, turn_id: turn(id) });
        self.hears(TimelineEvent::ExecutionStarted { turn_id: turn(id) });
        let (message_id, role) = (mid(&format!("{id}_answer")), MessageRole::Assistant);
        self.hears(TimelineEvent::MessageStarted { message_id, role, turn_id: turn(id) });
    }

    /// The user stops what runs. Returns what the engine is asked for.
    fn stops(&mut self) -> EngineControl {
        self.sessions.apply(Command::RequestStop { session: session(CHAT) }).unwrap();
        controls_of(self.sessions.take_effects()).pop().unwrap()
    }

    /// The engine says that the turn `id` was stopped, and whether by the user.
    fn is_stopped(&mut self, id: &str, by_user: bool) {
        let (message_id, part_id) = (mid(&format!("{id}_answer")), pid(&format!("{id}:error")));
        let part = PartPayload::Stopped(StoppedPart { by_user });
        self.hears(TimelineEvent::PartUpserted { message_id, part_id, part });
        self.hears(TimelineEvent::ExecutionInterrupted);
    }

    /// All of the chat is read.
    fn reads(&mut self, messages: Vec<HistoryMessage>, execution: HistoryExecution) {
        self.seq += 1;
        self.sessions.apply_history(session(CHAT), history(1, self.seq, messages, execution)).unwrap();
    }

    /// The next run, with what is on the disk by now.
    fn restarted(&self) -> Self {
        let texts = UnsentTexts::decode(&self.sessions.snapshot().unsent.encode()).unwrap();
        let mut next = Self::new();
        next.sessions.apply(Command::UnsentRead { texts }).unwrap();
        next
    }

    /// Whether the user stopped the turn `id`, by its question and by its answer.
    fn is_by_user(&self, id: &str) -> bool {
        let snapshot = self.sessions.snapshot();
        let chat = snapshot.timeline(&session(CHAT)).unwrap();
        let [question, answer] = [id.to_owned(), format!("{id}_answer")]
            .map(|message| snapshot.is_stopped_by_user(chat.message(&mid(&message)).unwrap()));
        assert_eq!(question, answer, "{id}: it is one turn");
        answer
    }
}

/// The engine stores that a turn was stopped and not by whom. The next run still says that it was the user, whether the
/// engine of then said so or was gone right after the press, and whichever of the chat and what was kept is read first. A
/// turn that lost its engine, and one that somebody else ended, are not theirs.
#[test]
fn a_turn_the_user_stopped_is_theirs_in_the_next_run_and_one_that_was_cut_off_is_not() {
    for engine_says in [true, false] {
        let mut run = Run::new();
        run.begins("msg_lost");
        run.hears(TimelineEvent::ExecutionCutOff);
        run.begins("msg_other");
        run.is_stopped("msg_other", false);
        run.begins("msg_theirs");
        assert!(!run.is_by_user("msg_theirs"));
        run.stops();
        if engine_says {
            run.is_stopped("msg_theirs", true);
        }
        let of = |run: &Run| ["msg_lost", "msg_other", "msg_theirs"].map(|id| run.is_by_user(id));
        assert_eq!(of(&run), [false, false, true], "the engine says so: {engine_says}");

        let all = || [stored("msg_lost", false), stored("msg_other", true), stored("msg_theirs", engine_says)].concat();
        let execution = || if engine_says { HistoryExecution::Idle } else { HistoryExecution::CutOff };
        let mut next = run.restarted();
        next.reads(all(), execution());
        assert_eq!(of(&next), [false, false, true], "in the next run: {engine_says}");
        let mut after = next.restarted();
        after.reads(all(), execution());
        assert_eq!(of(&after), [false, false, true], "and in the one after that");

        let mut late = Run::new();
        late.reads(all(), execution());
        assert_eq!(of(&late), [false; 3], "nobody could read what was kept");
        let texts = UnsentTexts::decode(&run.sessions.snapshot().unsent.encode()).unwrap();
        late.sessions.apply(Command::UnsentRead { texts }).unwrap();
        assert_eq!(of(&late), [false, false, true], "it came after the chat");
    }
}

/// A press the engine did not take stops nothing: what ends the turn later is not the user. One whose answer was lost and
/// that did stop it is theirs, as the engine said so itself.
#[test]
fn a_stop_the_engine_did_not_take_is_nobodys() {
    for (failure, is_told) in [(ControlFailure::Busy, false), (ControlFailure::Unconfirmed, true)] {
        let mut run = Run::new();
        run.begins("msg_1");
        let stop = run.stops();
        if is_told {
            run.is_stopped("msg_1", true);
        }
        run.sessions.turn_answered(&stop, Err(failure));
        if !is_told {
            run.is_stopped("msg_1", false);
        }
        let mut next = run.restarted();
        next.reads(stored("msg_1", true), HistoryExecution::Idle);
        assert_eq!([&run, &next].map(|run| run.is_by_user("msg_1")), [is_told; 2], "{failure:?}");
    }
    let mut run = Run::new();
    run.begins("msg_1");
    let stop = run.stops();
    run.sessions.turn_answered(&stop, Ok(()));
    assert!(run.is_by_user("msg_1"), "it was taken");
}

/// The 128 newest are kept, each once, and those of a chat that is deleted leave the disk with it.
#[test]
fn what_is_kept_of_stopped_turns_has_bounds_and_goes_with_its_chat() {
    let mut run = Run::new();
    let ids: Vec<String> = (100..230).map(|at| format!("msg_{at}")).collect();
    for id in &ids {
        run.begins(id);
        run.stops();
        run.hears(TimelineEvent::ExecutionInterrupted);
    }
    let kept: Vec<bool> = ids.iter().map(|id| run.is_by_user(id)).collect();
    assert_eq!(kept, (0..130).map(|at| at >= 2).collect::<Vec<_>>());
    let has =
        |run: &Run| String::from_utf8(run.sessions.snapshot().unsent.encode()).unwrap().matches("msg_229").count();
    assert_eq!((has(&run), has(&run.restarted())), (1, 1));
    run.sessions.apply(Command::ChatGone { session: session(CHAT), is_deleted: true }).unwrap();
    assert_eq!(has(&run), 0);
}
