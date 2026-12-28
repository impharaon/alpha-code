//! Two commands of one chat, over the runs of the application and with a clock that is turned back between them. An
//! engine takes no id for a command, so what one did is only seen by what its chat has more than before.

use std::sync::atomic::{AtomicBool, Ordering};

use codepuppy_contracts::ports::TimestampedIdMint;
use codepuppy_contracts::session::PromptSubmissionSnapshot;

use super::*;
use crate::composer::{SentCommand, SlashCall};
use crate::service::{probe_outgoing, probe_submission, send_prepared};
use crate::{CallKind, CallsUnread, PromptReconcilePort, PromptTransportPort, send_what_did_not_arrive};

const CALLS: [&str; 2] = ["/init", "/review"];
/// How often the user presses: one that came back can be sent once more.
const PRESSES: usize = 3;
/// How much can go wrong or be changed on one way: another run is one of it.
const WRONG: u8 = 2;

#[derive(Clone)]
struct Commands {
    sessions: SessionService,
    /// The application and its engine go on all the time, and the user changes the order. Else they end.
    is_one_run: bool,
    window: u64,
    /// The messages in the order they were pressed, each with the command it is. One is known by its place here.
    pressed: Vec<(MessageId, usize)>,
    /// How often the application started again, each time with the clock turned back: what is sent then has a lower id.
    restarts: u8,
    wrong: u8,
    /// The steps that have no answer yet, and whether the engine took the command in.
    jobs: Vec<(ActiveStep, MessageId, bool)>,
    /// How many had run when the chat was looked at last, if that is not known here yet.
    looked: Option<usize>,
    now_ms: u64,
    seq: u64,
    engine: u8,
    engine_runs: bool,
    /// The messages the engine carried out.
    ran: Vec<usize>,
    /// Those that were lost on the way there and may still arrive. One that was looked for and had left nothing does
    /// not: that is as far as an engine that takes no id for a command can be asked.
    late: BTreeSet<usize>,
    overtook: bool,
}

/// The chat as the engine has it.
struct Chat {
    has: BTreeSet<String>,
    refuses: bool,
    is_called: AtomicBool,
}

impl PromptTransportPort for Chat {
    fn submit(&self, submission: &PromptSubmissionSnapshot) -> PromptAdmission {
        panic!("{:?} is a command", submission.text)
    }

    fn called(&self, _: &CanonicalDirectory, _: &str, _: Option<CallKind>) -> Result<Option<CallKind>, CallsUnread> {
        Ok(Some(CallKind::Command))
    }

    fn call(&self, _: &PromptSubmissionSnapshot, _: &SlashCall<'_>) -> PromptAdmission {
        self.is_called.store(true, Ordering::SeqCst);
        if self.refuses { definite(DefiniteSendError::InvalidRequest) } else { PromptAdmission::Admitted }
    }
}

impl PromptReconcilePort for Chat {
    /// It has none of the ids that are made here.
    fn probe_admitted(&self, _: &SessionId, _: &MessageId) -> ReconcileOutcome {
        ReconcileOutcome::Absent
    }

    fn before_command(&self, _: &PromptSubmissionSnapshot, name: &str) -> Option<SentCommand> {
        Some(SentCommand { name: name.to_owned(), messages: self.has.clone(), ..Default::default() })
    }

    /// As the engine side tells it (`made_by` in `codepuppy-engine/src/ports.rs`), of messages of the user.
    fn probe_command(&self, _: &PromptSubmissionSnapshot, sent: &SentCommand) -> ReconcileOutcome {
        let mut new = self.has.iter().filter(|id| !sent.had(id)).peekable();
        match (new.peek().is_none(), new.any(|id| sent.has_made(id, false))) {
            (true, _) => ReconcileOutcome::Absent,
            (_, true) => ReconcileOutcome::Accepted,
            _ => ReconcileOutcome::StillUnknown,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CommandEvent {
    Press(usize),
    GoesOn,
    /// It goes before what was sent before it.
    Now(usize),
    Pump,
    BackoffOver,
    LookedUp(usize),
    Saved(usize),
    /// The engine said what the chat has, and that is not known here yet.
    Looked(usize),
    /// It was looked for or its chat was looked at, and nothing went out.
    NotSent(usize),
    TakenIn(usize),
    SendAdmitted(usize),
    SendLost(usize),
    ArrivesLate(usize),
    SendRefused(usize),
    Asked(usize),
    /// A turn nobody here sent anything for, as of a subagent that is done.
    TurnBegins,
    EngineStarts,
    EngineLost,
    Restart,
}

/// Whether a command may run, what its chat had, and the same of each other one that went there.
type CommandOf = (bool, u8, Vec<(usize, u8)>);

/// A message, the command it is, and what is known of it.
type KnownOf = (MessageId, usize, Option<RecordDigest>, Option<(bool, u32)>, Option<SentDigest>, bool, bool);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct CommandKey {
    facts: [bool; 2],
    restarts: u8,
    wrong: u8,
    engine: u8,
    ran: Vec<usize>,
    late: BTreeSet<usize>,
    looked: Option<usize>,
    jobs: Vec<(ActiveStep, MessageId, bool)>,
    messages: Vec<KnownOf>,
    commands: Vec<Option<CommandOf>>,
    is_to_be_sent: [bool; 2],
    is_at_work: bool,
    is_lost: bool,
}

impl Commands {
    fn initial(is_one_run: bool, fx: &Fixture) -> Self {
        let mut sessions = SessionService::new();
        sessions.apply(Command::UnsentRead { texts: UnsentTexts::default() }).unwrap();
        let mut world = Self {
            sessions,
            is_one_run,
            window: 0,
            pressed: Vec::new(),
            restarts: 0,
            wrong: WRONG + u8::from(is_one_run),
            jobs: Vec::new(),
            looked: None,
            now_ms: 0,
            seq: 1,
            engine: 1,
            engine_runs: true,
            ran: Vec::new(),
            late: BTreeSet::new(),
            overtook: false,
        };
        world.opens(fx);
        let (key, text) = (fx.key_for(world.window), String::from(CALLS[0]));
        world.sessions.apply(Command::EditDraft { key, text }).unwrap();
        world
    }

    fn opens(&mut self, fx: &Fixture) {
        self.window += 1;
        let key = fx.key_for(self.window);
        let (model, variant) = (Some(fx.model.clone()), Some(fx.variant.clone()));
        self.sessions.apply(Command::ChatShown { key: key.clone() }).unwrap();
        self.sessions.apply(Command::SetDraftModel { key, model, variant }).unwrap();
    }

    fn generation(&self) -> EngineGeneration {
        EngineGeneration::new(u64::from(self.engine))
    }

    fn runs(&self, engine: EngineGeneration) -> bool {
        self.engine_runs && engine == self.generation()
    }

    fn chat(&self) -> Chat {
        let ran = &self.ran[..self.looked.unwrap_or(self.ran.len())];
        let made = ran.iter().map(|press| made_by(*press).as_str().to_owned());
        let has = made.chain(["msg_old".to_owned()]).collect();
        Chat { has, refuses: false, is_called: AtomicBool::new(false) }
    }

    fn typed(&self, fx: &Fixture) -> &str {
        let key = fx.key_for(self.window);
        self.sessions.snapshot().drafts.get(&key).map_or("", |draft| draft.text.as_str())
    }

    fn is_to_be_sent(&self, call: usize, fx: &Fixture) -> bool {
        let key = fx.key_for(self.window);
        let mut waiting = self.sessions.snapshot().unsent.waiting_for(&key);
        self.typed(fx) == CALLS[call] || waiting.any(|draft| draft.text == CALLS[call])
    }

    /// Whether it is on its way to the engine right now, and not only its chat is looked at.
    fn is_handed_over(&self, id: &MessageId) -> bool {
        let is_sent =
            |(step, of, _): &(ActiveStep, MessageId, bool)| matches!(step, ActiveStep::Send { .. }) && of == id;
        self.jobs.iter().any(is_sent) && self.sessions.snapshot().command_of(id).is_some()
    }

    fn press_of(&self, id: &MessageId) -> usize {
        self.pressed.iter().position(|(message, _)| message == id).unwrap()
    }

    fn hears(&mut self, event: TimelineEvent, fx: &Fixture) {
        self.seq += 1;
        let live = LiveEvent { generation: self.generation(), seq: EventSeq::new(self.seq), event };
        self.sessions.apply_live_event(fx.session_id.clone(), live);
    }

    /// The engine has the message `press`, and says so.
    fn arrives(&mut self, press: usize, fx: &Fixture) {
        self.late.remove(&press);
        self.ran.push(press);
        self.hears(TimelineEvent::ExecutionStarted { turn_id: None }, fx);
        self.hears(started(&made_by(press)), fx);
    }

    fn goes_wrong(&self) -> Option<Self> {
        (self.wrong > 0).then(|| Self { wrong: self.wrong - 1, ..self.clone() })
    }

    fn plan(&self) -> Vec<OutgoingStep> {
        planned(&self.sessions, self.now_ms, self.engine_runs.then(|| self.generation()), true)
    }

    fn begins(&mut self, steps: &[OutgoingStep], fx: &Fixture) {
        for step in steps {
            if let OutgoingStep::PrepareEngine { id } = step {
                self.sessions.decide_outgoing_model(id, Some(fx.model.clone()), Some(fx.variant.clone()));
            }
            self.sessions.begin_outgoing_step(step);
            let records = self.sessions.snapshot().outgoing.iter();
            let active: Vec<_> = records.filter_map(|(id, rec)| Some((rec.active_step?, id.clone()))).collect();
            for (step, id) in active {
                if !self.jobs.iter().any(|(at, of, _)| (at, of) == (&step, &id)) {
                    self.jobs.push((step, id, false));
                }
            }
        }
    }

    fn the_answer(&self, index: usize, fx: &Fixture, out: &mut Vec<(CommandEvent, bool, Self)>) {
        let (step, id, is_taken_in) = self.jobs[index].clone();
        let press = self.press_of(&id);
        let mut ends = |event: CommandEvent, is_free: bool, end: &mut dyn FnMut(&mut Self)| {
            let next = if is_free { Some(self.clone()) } else { self.goes_wrong() };
            let Some(mut next) = next else { return };
            next.jobs.remove(index);
            if matches!(step, ActiveStep::Send { .. }) {
                next.looked = None;
            }
            end(&mut next);
            out.push((event, is_free, next));
        };
        let command = self.sessions.snapshot().command_of(&id).cloned();
        match step {
            ActiveStep::Save { for_engine } => ends(CommandEvent::Saved(press), true, &mut |next| {
                next.sessions.settle_outgoing_save(&id, for_engine, true, next.now_ms);
            }),
            // One is handed over after the other.
            ActiveStep::Send { .. }
                if self.jobs[..index].iter().any(|(before, ..)| matches!(before, ActiveStep::Send { .. })) => {}
            ActiveStep::Send { engine } => {
                let sent = |next: &mut Self, receipt: PromptReceipt| {
                    next.sessions.end_outgoing_send(&id, Some(engine), receipt, true);
                };
                let prepared = self.sessions.snapshot().prepared(&id).unwrap();
                let nobody_knows = PromptReceipt { command: command.clone(), ..unknown() };
                let chat = self.chat();
                let send = |chat: &Chat| {
                    send_what_did_not_arrive(chat, &prepared, |said, looked| send_prepared(chat, said, looked))
                };
                let receipt = send(&chat);
                // What it was before the user sent it again is looked for with it.
                let left_nothing = |sent: &&PromptSubmissionSnapshot| {
                    let command = prepared.commands.get(&sent.message_id);
                    probe_submission(&chat, sent, command) == ReconcileOutcome::Absent
                };
                let before = prepared.unclear.iter().map(|sent| &sent.submission).filter(left_nothing);
                let left_nothing: Vec<_> = before.map(|sent| self.press_of(&sent.message_id)).collect();
                let looks = |next: &mut Self| next.late.retain(|press| !left_nothing.contains(press));
                let goes = !is_taken_in && chat.is_called.load(Ordering::SeqCst);
                let runs = self.runs(engine);
                ends(CommandEvent::SendLost(press), !runs, &mut |next| {
                    sent(next, nobody_knows.clone());
                    if runs && goes {
                        looks(next);
                        next.late.insert(press);
                    }
                });
                if !self.runs(engine) {
                    return;
                }
                if is_taken_in {
                    ends(CommandEvent::SendAdmitted(press), true, &mut |next| {
                        sent(next, PromptReceipt { command: command.clone(), ..PromptAdmission::Admitted.into() });
                    });
                    return;
                }
                if !goes {
                    ends(CommandEvent::NotSent(press), true, &mut |next| {
                        sent(next, receipt.clone());
                        looks(next);
                    });
                    if self.looked.is_none() && !self.late.is_empty() {
                        let next = Self { looked: Some(self.ran.len()), ..self.clone() };
                        out.push((CommandEvent::Looked(press), true, next));
                    }
                    return;
                }
                let refusing = Chat { refuses: true, ..self.chat() };
                let refused = send(&refusing);
                ends(CommandEvent::SendRefused(press), false, &mut |next| {
                    sent(next, refused.clone());
                    looks(next);
                    // It was looked for before it went once more.
                    next.late.remove(&press);
                });
                let mut next = self.clone();
                next.jobs[index].2 = true;
                looks(&mut next);
                // What an earlier run left goes out only when the user sends it.
                let is_going = |rec: &OutgoingRecord| {
                    !(rec.from_restart || rec.waits_for_user())
                        && !matches!(rec.place, OutgoingPlace::There { .. } | OutgoingPlace::Unknown { .. })
                };
                let mut before = self.pressed.iter().map(|(message, _)| message).take_while(|message| **message != id);
                let is_now = self.sessions.snapshot().outgoing[&id].wish == OutgoingWish::Now;
                next.overtook |=
                    !is_now && before.any(|id| self.sessions.snapshot().outgoing.get(id).is_some_and(is_going));
                next.arrives(press, fx);
                out.push((CommandEvent::TakenIn(press), true, next));
            }
            // A command is in no queue it could be taken out of.
            ActiveStep::Withdraw { .. } => panic!("{} is withdrawn", CALLS[self.pressed[press].1]),
            ActiveStep::Ask { .. } if self.looked.is_some() => {}
            ActiveStep::Ask { engine } => {
                // One that a later press took the place of is none any more, whatever is said of it.
                let prepared = self.sessions.snapshot().prepared(&id).filter(|_| self.runs(engine));
                let found = prepared.map(|prepared| probe_outgoing(&self.chat(), &prepared));
                ends(CommandEvent::Asked(press), true, &mut |next| {
                    let (found, now_ms) = (found.unwrap_or(QueuedProbe::StillUnknown), next.now_ms);
                    if found == QueuedProbe::Absent {
                        next.late.remove(&press);
                    }
                    next.sessions.settle_outgoing_ask(&id, engine, found, false, now_ms);
                });
            }
        }
    }

    /// The next run, with what this one wrote down.
    fn restarted(mut self, fx: &Fixture) -> Self {
        self.sessions.keep_drafts();
        let texts = UnsentTexts::decode(&self.sessions.snapshot().unsent.encode()).unwrap();
        self.sessions = SessionService::new();
        self.sessions.apply(Command::UnsentRead { texts }).unwrap();
        self.opens(fx);
        self.jobs.clear();
        self.looked = None;
        self.restarts += 1;
        (self.engine, self.engine_runs) = (0, false);
        self
    }
}

/// The message the engine makes of the one that was pressed as `press`, which has an id of the engine.
fn made_by(press: usize) -> MessageId {
    MessageId::new(format!("msg_of{press}")).unwrap()
}

impl Walked for Commands {
    type Event = CommandEvent;
    type Key = CommandKey;

    fn key(&self, fx: &Fixture) -> CommandKey {
        let snapshot = self.sessions.snapshot();
        let of = |(id, call): &(MessageId, usize)| {
            let rec = snapshot.outgoing.get(id);
            (
                id.clone(),
                *call,
                rec.map(|rec| RecordDigest::of(rec, self.now_ms)),
                // It is asked for a few times only.
                rec.map(|rec| (rec.has_begun, rec.failures.min(3))),
                snapshot.submissions.get(id).map(SentDigest::of),
                snapshot.is_admitted(id),
                self.sessions.outlived.contains(id),
            )
        };
        let had = |sent: &SentCommand| {
            let of = |press: usize| u8::from(sent.had(made_by(press).as_str())) << press;
            (0..PRESSES).map(of).sum::<u8>() | u8::from(sent.had("msg_old")) << PRESSES
        };
        let command = |(id, _): &(MessageId, usize)| {
            let of = snapshot.commands.get(id)?;
            let others = of.sent.others.iter().map(|(id, other)| (self.press_of(id), had(other)));
            Some((of.may_run, had(&of.sent), others.collect()))
        };
        CommandKey {
            facts: [self.engine_runs, self.overtook],
            restarts: self.restarts,
            wrong: self.wrong,
            engine: self.engine,
            ran: self.ran.clone(),
            late: self.late.clone(),
            looked: self.looked,
            jobs: self.jobs.clone(),
            messages: self.pressed.iter().map(of).collect(),
            commands: self.pressed.iter().map(command).collect(),
            is_to_be_sent: [0, 1].map(|call| self.is_to_be_sent(call, fx)),
            is_at_work: snapshot.timeline(&fx.session_id).is_some_and(|chat| chat.is_at_work()),
            is_lost: self.sessions.snapshot().engines.is_gone(self.generation()),
        }
    }

    fn follows(&self, fx: &Fixture, _: &mut DiskCache) -> Result<Vec<(CommandEvent, bool, Self)>, String> {
        let mut out = Vec::new();
        let key = fx.key_for(self.window);
        let typed = CALLS.iter().position(|call| self.typed(fx) == *call);
        if let Some(call) = typed.filter(|_| self.pressed.len() < PRESSES) {
            let mut next = self.clone();
            let ids = TimestampedIdMint::new(i64::from(WRONG - self.restarts), 1);
            (0..self.pressed.len()).for_each(|_| drop(ids.mint_message_id()));
            let prepared =
                next.sessions.prepare_prompt_submission(&key, fx.directory.clone(), PromptOrigin::Composer, &ids);
            let id = prepared.unwrap().submission().message_id.clone();
            let is_first = self.pressed.is_empty();
            next.pressed.push((id, call));
            if is_first {
                next.sessions.apply(Command::EditDraft { key: key.clone(), text: String::from(CALLS[1]) }).unwrap();
            }
            out.push((CommandEvent::Press(call), true, next));
        }
        let snapshot = self.sessions.snapshot();
        if snapshot.outgoing.values().any(OutgoingRecord::waits_for_user) {
            let mut next = self.clone();
            next.sessions.goes_on(&key);
            out.push((CommandEvent::GoesOn, true, next));
        }
        for (id, rec) in &snapshot.outgoing {
            if let Some(mut next) = self.goes_wrong().filter(|_| self.is_one_run && rec.wish == OutgoingWish::None)
                && !rec.is_in_draft()
            {
                next.sessions.set_outgoing_wish(id, OutgoingWish::Now);
                out.push((CommandEvent::Now(self.press_of(id)), false, next));
            }
            if self.engine_runs && rec.is_in_draft() && rec.active_step.is_none() && self.looked.is_none() {
                let found = probe_submission(&self.chat(), &rec.submission, snapshot.command_of(id));
                let mut next = self.clone();
                next.sessions.settle_reconcile_probe(id, found).unwrap();
                if found == ReconcileOutcome::Absent {
                    next.late.remove(&self.press_of(id));
                }
                out.push((CommandEvent::LookedUp(self.press_of(id)), true, next));
            }
            let due = rec.retry_at_ms.map(|wait| wait.due_ms());
            if let Some(due) = due.filter(|due| self.now_ms < *due && *due < u64::MAX) {
                out.push((CommandEvent::BackoffOver, true, Self { now_ms: due, ..self.clone() }));
            }
        }
        let steps = self.plan();
        if !steps.is_empty() {
            let mut next = self.clone();
            next.begins(&steps, fx);
            out.push((CommandEvent::Pump, true, next));
        }
        (0..self.jobs.len()).for_each(|index| self.the_answer(index, fx, &mut out));
        if let Some(next) = self.goes_wrong().filter(|_| !self.is_one_run) {
            out.push((CommandEvent::Restart, false, next.restarted(fx)));
        }
        let mut next = self.clone();
        if !self.engine_runs {
            next.seq += 1;
            (next.engine, next.engine_runs) = (self.engine + 1, true);
            let said = self.ran.iter().map(|press| made_by(*press));
            let said = [MessageId::new("msg_old").unwrap()].into_iter().chain(said);
            let messages = said.map(|id| super::super::timeline::message(id.as_str(), MessageRole::User, Vec::new()));
            let snapshot = crate::timeline::HistorySnapshot {
                messages: messages.collect(),
                ..nothing_said(next.generation(), EventSeq::new(next.seq))
            };
            next.sessions.note_engines(next.generation(), None);
            next.sessions.apply(Command::ApplyHistory { session: fx.session_id.clone(), snapshot }).unwrap();
            out.push((CommandEvent::EngineStarts, true, next));
            return Ok(out);
        }
        for press in &self.late {
            let mut next = self.clone();
            next.arrives(*press, fx);
            out.push((CommandEvent::ArrivesLate(*press), false, next));
        }
        if let Some(mut next) = self.goes_wrong().filter(|_| self.is_one_run) {
            next.hears(TimelineEvent::ExecutionStarted { turn_id: None }, fx);
            out.push((CommandEvent::TurnBegins, false, next));
        }
        if let Some(mut next) = self.goes_wrong().filter(|_| !self.is_one_run) {
            next.engine_runs = false;
            next.sessions.engine_lost(self.generation());
            out.push((CommandEvent::EngineLost, false, next));
        }
        Ok(out)
    }

    fn check(&self, fx: &Fixture) -> Result<(), String> {
        if self.overtook {
            return Err(String::from("E: a later one went before an earlier one, which was still to go"));
        }
        let snapshot = self.sessions.snapshot();
        let shown = snapshot.on_its_way(&fx.key_for(self.window));
        for (call, text) in CALLS.iter().enumerate() {
            let mut messages = self.pressed.iter().enumerate().filter(|(_, (_, of))| *of == call).peekable();
            if messages.peek().is_none() {
                continue;
            }
            let (mut is_known, mut is_on_its_way, mut has_run) = (false, false, false);
            for (press, (id, _)) in messages {
                let ran = self.ran.iter().filter(|ran| **ran == press).count();
                if ran > 1 {
                    return Err(format!("I1: {text}, sent once, is carried out twice"));
                }
                let is_going = snapshot.outgoing.get(id).is_some_and(|rec| !rec.is_in_draft());
                if is_going && !self.is_handed_over(id) && !shown.iter().any(|sent| sent.message == id) && ran == 0 {
                    return Err(format!("V: {text} is with no engine and is not to be seen"));
                }
                if snapshot.is_admitted(id) && ran == 0 {
                    return Err(format!("C: {text} is said to be carried out and never was"));
                }
                (is_known, is_on_its_way) = (is_known || snapshot.is_admitted(id), is_on_its_way || is_going);
                has_run |= ran > 0;
            }
            let is_to_be_sent = self.is_to_be_sent(call, fx);
            if is_known && is_to_be_sent {
                return Err(format!("I2: {text} is known to be carried out and is there to be sent again"));
            }
            if !is_known && !is_on_its_way && !is_to_be_sent && !has_run {
                return Err(format!("I2: {text} is nowhere"));
            }
        }
        Ok(())
    }

    fn is_ended(&self, fx: &Fixture) -> bool {
        let snapshot = self.sessions.snapshot();
        let is_somewhere = |call: usize| {
            let mut messages = self.pressed.iter().filter(|(_, of)| *of == call);
            // The next run does not know any more what an engine told this one.
            self.is_to_be_sent(call, fx)
                || self.ran.iter().any(|press| self.pressed[*press].1 == call)
                || messages.any(|(id, _)| snapshot.is_admitted(id))
        };
        snapshot.outgoing.values().all(OutgoingRecord::is_in_draft) && [0, 1].into_iter().all(is_somewhere)
    }
}

fn walks(is_one_run: bool) {
    let fx = Fixture::new();
    let seen = walk(&fx, |_| Commands::initial(is_one_run, &fx));
    eprintln!("[outgoing_model] states and depth of two commands, in one run: {is_one_run}: {seen:?}");
    assert!(seen.is_ok(), "{seen:?}");
}

#[test]
fn two_commands_of_one_chat_are_told_apart_in_every_run_and_with_every_clock() {
    walks(false);
}

#[test]
fn two_commands_of_one_chat_are_told_apart_in_whatever_order_they_go() {
    walks(true);
}
