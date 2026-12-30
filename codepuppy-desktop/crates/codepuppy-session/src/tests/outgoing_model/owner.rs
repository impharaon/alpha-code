//! Who a message is of that an engine may have, whatever is asked for, written or lost in between.
//!
//! One message or command and a later message from another window of the same chat, two accounts, and files that may not
//! be read. Nothing here is taken for granted that the application cannot know: a look-up by an id says that nothing is
//! there while the queue on the disk has it still, unless the engine asked is the one that took it in; the application
//! ends between any two writes, and between what an engine did and its answer; the account changes, comes back, and is
//! read late or not at all; and the history is read late, and names a model only then. What the engine lists of its
//! queue and what it lets go of when it is told to is what the queue has.
//!
//! As in the host, what can take its next step takes it after each event, and what is to be on the disk is written then,
//! unless a write is under way. That the application ends in between is an event of its own.
//!
//! Whatever the order, four things hold: nothing that was pressed once is carried out twice, nothing the user deleted
//! is carried out by a turn that begins afterwards, nothing is carried out for another account than the one it was
//! pressed for, and every text is in the chat, in a draft, or was deleted.

use std::sync::Mutex;

use codepuppy_contracts::ports::TimestampedIdMint;
use codepuppy_contracts::session::PromptSubmissionSnapshot;

use super::*;
use crate::composer::{SentCommand, SlashCall};
use crate::service::{probe_outgoing, send_prepared};
use crate::{
    CallKind, CallsUnread, Draft, EngineControl, EngineControlPort, LastModel, PreparedPrompt, PromptReconcilePort,
    PromptTransportPort, ToTakeOut, WaitsThere, send_what_did_not_arrive, take_out,
};

/// What is said last, whatever is said first.
const LATER: &str = "and then this";

/// One in the queue of the engines or in the chat, with the press it is of.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Item {
    id: MessageId,
    press: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Pressed {
    id: MessageId,
    text: usize,
    is_of_b: bool,
}

/// What an engine says to a look-up by an id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Look {
    True,
    /// Nothing at all.
    Silent,
    /// That it has nothing of the name, though it is in the queue. The one that took it in knows better.
    Missed,
}

/// The engine that is asked.
struct Asked {
    queue: Mutex<Vec<Item>>,
    /// The same as the engine lists it.
    rows: Vec<QueuedPrompt>,
    has: Vec<Item>,
    /// What it took in itself.
    own: BTreeSet<MessageId>,
    look: Look,
    is_called: Mutex<bool>,
}

impl Asked {
    fn finds(&self, id: &MessageId) -> QueuedProbe {
        let is_queued = self.queue.lock().unwrap().iter().any(|item| item.id == *id);
        match self.look {
            Look::Silent => QueuedProbe::StillUnknown,
            _ if self.has.iter().any(|item| item.id == *id) => QueuedProbe::Delivered,
            Look::Missed if !self.own.contains(id) => QueuedProbe::Absent,
            _ if is_queued => QueuedProbe::StillQueued,
            _ => QueuedProbe::Absent,
        }
    }

    /// Everything the chat has, the queue with it.
    fn ids(&self) -> BTreeSet<String> {
        let queue = self.queue.lock().unwrap();
        queue.iter().chain(&self.has).map(|item| item.id.as_str().to_owned()).chain(["msg_old".to_owned()]).collect()
    }
}

impl PromptTransportPort for Asked {
    fn submit(&self, _: &PromptSubmissionSnapshot) -> PromptAdmission {
        *self.is_called.lock().unwrap() = true;
        PromptAdmission::Admitted
    }

    fn called(&self, _: &CanonicalDirectory, _: &str, _: Option<CallKind>) -> Result<Option<CallKind>, CallsUnread> {
        Ok(Some(CallKind::Command))
    }

    fn call(&self, submission: &PromptSubmissionSnapshot, _: &SlashCall<'_>) -> PromptAdmission {
        self.submit(submission)
    }
}

impl PromptReconcilePort for Asked {
    fn probe_admitted(&self, _: &SessionId, id: &MessageId) -> ReconcileOutcome {
        match self.finds(id) {
            QueuedProbe::StillQueued | QueuedProbe::Delivered => ReconcileOutcome::Accepted,
            QueuedProbe::Absent | QueuedProbe::NoChat => ReconcileOutcome::Absent,
            QueuedProbe::StillUnknown => ReconcileOutcome::StillUnknown,
        }
    }

    fn probe_queued(&self, _: &SessionId, id: &MessageId) -> QueuedProbe {
        self.finds(id)
    }

    fn in_queue(&self, _: &SessionId) -> Option<Vec<WaitsThere>> {
        let queue = self.queue.lock().unwrap();
        let waits = |row: &&QueuedPrompt| queue.iter().any(|item| item.id.as_str() == row.id.as_str());
        (self.look != Look::Silent).then(|| self.rows.iter().filter(waits).cloned().map(WaitsThere::Said).collect())
    }

    fn before_command(&self, _: &PromptSubmissionSnapshot, name: &str) -> Option<SentCommand> {
        Some(SentCommand { name: name.to_owned(), messages: self.ids(), ..SentCommand::default() })
    }

    /// As the engine side tells it (`made_by` in `codepuppy-engine/src/ports.rs`).
    fn probe_command(&self, _: &PromptSubmissionSnapshot, sent: &SentCommand) -> ReconcileOutcome {
        if self.look == Look::Silent {
            return ReconcileOutcome::StillUnknown;
        }
        let ids = self.ids();
        let made = ids.iter().filter(|id| !TimestampedIdMint::is_formed_here(id) && !sent.had(id));
        let made = made.filter(|id| self.finds(&MessageId::new(id.as_str()).unwrap()) != QueuedProbe::Absent);
        let its: Vec<_> = made.map(|id| sent.has_made(id, false)).collect();
        match (its.contains(&true), its.is_empty()) {
            (true, _) => ReconcileOutcome::Accepted,
            (_, true) => ReconcileOutcome::Absent,
            _ => ReconcileOutcome::StillUnknown,
        }
    }
}

impl EngineControlPort for Asked {
    fn control(&self, request: &EngineControl) -> Result<(), ControlFailure> {
        let EngineControl::CancelQueued { item, .. } = request else { panic!("{request:?}") };
        if self.look == Look::Silent {
            return Err(ControlFailure::Unconfirmed);
        }
        let mut queue = self.queue.lock().unwrap();
        let had = queue.len();
        queue.retain(|queued| queued.id.as_str() != item.as_str());
        if queue.len() < had { Ok(()) } else { Err(ControlFailure::Refused) }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Doing {
    Step(ActiveStep, MessageId),
    TakesOut(EngineGeneration),
}

/// What there is as the walk begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Start {
    /// The first account is there and everything was read.
    Read,
    /// The same, and the history is read as soon as an engine runs.
    Listens,
    /// The second one is, and a file the first one left cannot be read.
    Unread,
}

#[derive(Clone)]
struct Work {
    doing: Doing,
    /// What is sent or asked for, as it was when that began.
    prepared: Option<PreparedPrompt>,
    /// What is written.
    writes: Option<File>,
    /// What an engine is to let go of.
    left: Option<ToTakeOut>,
    /// What the user had deleted as it began.
    is_deleted: [bool; 2],
    /// The engine did it, and nobody has its answer.
    is_done: bool,
    taken: Option<TakenOut>,
    /// Another account is there since.
    is_stale: bool,
}

/// A file with what was not sent, as it is on the disk.
#[derive(Clone)]
struct File {
    texts: Arc<UnsentTexts>,
    digest: u64,
    /// Which of the two texts are in it, and which of them the user deleted by then.
    says: [bool; 2],
    is_deleted: [bool; 2],
}

#[derive(Clone)]
struct Owners {
    sessions: SessionService,
    says: [&'static str; 2],
    /// The first of the two windows of this run. The later message is written in the other one.
    window: u64,
    /// How much more can go wrong, and if that is not whatever there is, what alone and in which order.
    wrong: u8,
    then: Option<&'static [What]>,
    pressed: Vec<Pressed>,
    is_deleted: [bool; 2],
    /// Whether the second account is signed in, and whether this run knows who is.
    is_b: bool,
    is_known: bool,
    engine: u8,
    runs: bool,
    /// A turn runs, behind which a message waits in the queue.
    is_at_work: bool,
    own: BTreeSet<MessageId>,
    queue: Vec<Item>,
    has: Vec<Item>,
    /// The history is known, and with that on which model the chat was before.
    has_read: bool,
    /// It is read as soon as an engine runs.
    listens: bool,
    work: Vec<Work>,
    /// The newest is the last one. The first could not be read when this run began if `is_unread`.
    files: Vec<File>,
    is_unread: bool,
    now_ms: u64,
    seq: u64,
    broke: Option<String>,
}

/// What happens, and whether the application ends right after it, with nothing written since.
#[derive(Clone, Copy, PartialEq, Eq)]
struct OwnerEvent {
    of: What,
    ends: bool,
}

impl Debug for OwnerEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}{}", self.of, if self.ends { "+Ends" } else { "" })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum What {
    Press(usize),
    GoesOn,
    Delete,
    Stop,
    BackoffOver,
    Writes,
    Saved,
    TakenIn {
        is_heard: bool,
    },
    Answered,
    AnswerLost,
    NotSent(Look),
    Withdrawn(Look),
    Asked(Look),
    TakesOut(Look),
    TakenOut,
    LookedUp,
    TurnEnds,
    HistoryRead,
    EngineStarts,
    EngineLost,
    OtherAccount,
    SameAccount,
    AccountRead,
    FileRead,
    /// Whether the sign-in is read before the file, or neither can be.
    Restart {
        is_known_first: bool,
        has_account: bool,
        has_file: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct WorkDigest {
    doing: Doing,
    writes: Option<u64>,
    facts: [bool; 4],
    /// What is asked for besides, what an engine is to let go of, and what it did.
    looks: Option<String>,
    left: Option<String>,
    taken: Option<String>,
}

/// What is not on the disk of what is left in the chat.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct LeftDigest {
    is_asked: bool,
    is_due: bool,
    is_unread: bool,
    is_to_be_kept: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct OwnerKey {
    facts: [bool; 9],
    wrong: u8,
    is_to_come: Option<usize>,
    engine: u8,
    pressed: Vec<Pressed>,
    is_deleted: [bool; 2],
    queue: Vec<Item>,
    has: Vec<Item>,
    own: BTreeSet<MessageId>,
    work: Vec<WorkDigest>,
    files: Vec<(u64, [bool; 2])>,
    kept: u64,
    records: Vec<(MessageId, RecordDigest, u32, bool)>,
    sent: Vec<(MessageId, SentDigest)>,
    outlived: BTreeSet<MessageId>,
    left: Vec<LeftDigest>,
    looked_through: Option<usize>,
    shows: Vec<String>,
}

fn digest(texts: &UnsentTexts) -> u64 {
    let mut hasher = DefaultHasher::new();
    texts.encode().hash(&mut hasher);
    hasher.finish()
}

impl Owners {
    fn initial(first: &'static str, wrong: u8, start: Start, fx: &Fixture) -> Self {
        let (is_b, says) = (start == Start::Unread, [first, LATER]);
        let begun = |is_b: bool| {
            let mut sessions = SessionService::new();
            let account = fx.accounts[usize::from(is_b)].clone();
            for command in [Command::AccountIs(here(1, account)), Command::UnsentRead { texts: UnsentTexts::default() }]
            {
                sessions.apply(command).unwrap();
            }
            sessions
        };
        let left = is_b.then(|| {
            let texts = begun(false).snapshot().unsent.clone();
            File { digest: digest(&texts), texts: Arc::new(texts), says: [false; 2], is_deleted: [false; 2] }
        });
        let mut sessions = begun(is_b);
        for (window, text) in (1..).zip(says) {
            let key = fx.key_for(window);
            sessions.apply(Command::ChatShown { key: key.clone() }).unwrap();
            sessions.apply(Command::EditDraft { key, text: text.to_owned() }).unwrap();
        }
        let mut world = Self {
            sessions,
            says,
            window: 1,
            wrong,
            then: None,
            pressed: Vec::new(),
            is_deleted: [false; 2],
            is_b,
            is_known: true,
            engine: 0,
            runs: false,
            is_at_work: false,
            own: BTreeSet::new(),
            queue: Vec::new(),
            has: Vec::new(),
            has_read: false,
            listens: start == Start::Listens,
            work: Vec::new(),
            files: left.into_iter().collect(),
            is_unread: is_b,
            now_ms: 0,
            seq: 0,
            broke: None,
        };
        world.looked_for_files(!is_b);
        world.starts();
        world.hears(TimelineEvent::ExecutionStarted { turn_id: None }, fx);
        world.is_at_work = true;
        world.goes_on();
        world.is_kept_now();
        world
    }

    fn generation(&self) -> EngineGeneration {
        EngineGeneration::new(u64::from(self.engine))
    }

    fn is_there(&self, engine: EngineGeneration) -> bool {
        self.runs && engine == self.generation()
    }

    /// The second of them is a plain message, whatever the first is.
    fn is_command(&self, text: usize) -> bool {
        self.says[text].starts_with('/')
    }

    fn asked(&self, look: Look) -> Asked {
        Asked {
            queue: Mutex::new(self.queue.clone()),
            rows: self.queue.iter().map(|item| self.row(item)).collect(),
            has: self.has.clone(),
            own: self.own.clone(),
            look,
            is_called: Mutex::new(false),
        }
    }

    fn goes_wrong(&self, by: u8) -> Option<Self> {
        (self.wrong >= by).then(|| Self { wrong: self.wrong - by, ..self.clone() })
    }

    /// Whether `event`, which nobody wants, is one that can come now.
    fn can_come(&self, event: What) -> bool {
        self.then.is_none_or(|then| then.first() == Some(&event))
    }

    fn hears(&mut self, event: TimelineEvent, fx: &Fixture) {
        self.seq += 1;
        let live = LiveEvent { generation: self.generation(), seq: EventSeq::new(self.seq), event };
        self.sessions.apply_live_event(fx.session_id.clone(), live);
    }

    /// The next engine runs, with the queue the one before had.
    fn starts(&mut self) {
        (self.engine, self.runs, self.is_at_work) = (self.engine + 1, true, false);
        self.has_read = false;
        self.own.clear();
        let live = LiveEngine { generation: self.generation(), fence_taken_back: false };
        self.sessions.note_engines(self.generation(), Some(live));
    }

    /// Whatever can take its next step takes it.
    fn goes_on(&mut self) {
        for _ in 0..8 {
            self.sessions.keep_drafts();
            let steps = self.plan();
            if steps.is_empty() {
                return;
            }
            self.begins(&steps);
        }
        panic!("it goes on and on: {:?}", self.plan());
    }

    /// What is to be on the disk is written, unless a write is under way.
    fn is_kept_now(&mut self) {
        while !self.is_kept() && !self.work.iter().any(|work| work.writes.is_some()) {
            self.is_written(self.written());
            self.has_written();
            self.goes_on();
        }
    }

    fn reads_history(&mut self, fx: &Fixture) {
        self.seq += 1;
        let said = [MessageId::new("msg_old").unwrap()].into_iter().chain(self.has.iter().map(|item| item.id.clone()));
        let messages = said.map(|id| super::super::timeline::message(id.as_str(), MessageRole::User, Vec::new()));
        let inbox = self.queue.iter().map(|item| self.row(item)).collect();
        let message_id = MessageId::new("msg_old").unwrap();
        let last_model = Some(LastModel { message_id, model: fx.model.clone(), variant: None });
        let execution = if self.is_at_work {
            crate::timeline::HistoryExecution::Running { turn_id: None }
        } else {
            crate::timeline::HistoryExecution::Idle
        };
        let snapshot = crate::timeline::HistorySnapshot {
            messages: messages.collect(),
            inbox,
            last_model,
            execution,
            ..nothing_said(self.generation(), EventSeq::new(self.seq))
        };
        self.has_read = true;
        self.sessions.apply(Command::ApplyHistory { session: fx.session_id.clone(), snapshot }).unwrap();
    }

    /// Of a command the engine has what that makes, and not what the user wrote.
    fn row(&self, item: &Item) -> QueuedPrompt {
        let text = self.pressed[item.press].text;
        let said = if self.is_command(text) { "# what it makes" } else { self.says[text] };
        let id = InboxItemId::new(item.id.as_str()).unwrap();
        QueuedPrompt { id, text: said.to_owned(), files: Vec::new(), delivery: PromptDelivery::Queue }
    }

    fn written(&self) -> File {
        let texts = self.sessions.snapshot().unsent.clone();
        let encoded = String::from_utf8(texts.encode()).unwrap();
        let says = self.says.map(|text| encoded.contains(&format!("\"{text}\"")));
        File { digest: digest(&texts), texts: Arc::new(texts), says, is_deleted: self.is_deleted }
    }

    fn is_written(&mut self, file: File) {
        self.files.truncate(usize::from(self.is_unread));
        self.files.push(file);
    }

    /// The host looked for what earlier runs wrote, and could read all of it or not.
    fn looked_for_files(&mut self, is_all: bool) {
        self.sessions.apply(Command::UnsentLooked { is_all }).unwrap();
    }

    /// The host heard that the last write ended well.
    fn has_written(&mut self) {
        let kept = self.files.last().map(|file| Arc::clone(&file.texts));
        self.sessions.unsent_is_kept(kept.as_deref());
    }

    /// Whether the disk has what this run is to write.
    fn is_kept(&self) -> bool {
        let own = self.files.get(usize::from(self.is_unread));
        own.is_some_and(|file| *file.texts == self.sessions.snapshot().unsent)
    }

    fn text_in(&self, window: u64, fx: &Fixture) -> &str {
        self.sessions.snapshot().drafts.get(&fx.key_for(window)).map_or("", |draft| draft.text.as_str())
    }

    /// Whether a window that shows the chat has it, or one that is opened there.
    fn is_to_be_sent(&self, text: usize, fx: &Fixture) -> bool {
        let is_there = |sessions: &SessionService, key: &DraftKey| {
            let snapshot = sessions.snapshot();
            let said = |draft: &Draft| draft.text.contains(self.says[text]);
            snapshot.drafts.get(key).is_some_and(said) || snapshot.set_aside(key).iter().any(|aside| said(aside.said))
        };
        let shown = [self.window, self.window + 1].map(|window| fx.key_for(window));
        let mut opened = self.sessions.clone();
        shown.iter().any(|key| is_there(&self.sessions, key))
            || (0..3).map(|more| fx.key_for(self.window + 2 + more)).any(|key| {
                opened.apply(Command::ChatShown { key: key.clone() }).unwrap();
                is_there(&opened, &key)
            })
    }

    /// Whether the chat shows it as waiting, for the account that is there.
    fn is_shown_waiting(&self, item: &Item, fx: &Fixture) -> bool {
        let Pressed { text, is_of_b, .. } = self.pressed[item.press];
        let snapshot = self.sessions.snapshot();
        let mut chat = snapshot.timeline(&fx.session_id).into_iter().flat_map(|chat| chat.dock().queue());
        let is_on_its_way =
            |window| snapshot.on_its_way(&fx.key_for(window)).iter().any(|sent| *sent.message == item.id);
        is_of_b == self.is_b
            && !self.is_deleted[text]
            && (chat.any(|row| row.id.as_str() == item.id.as_str())
                || [self.window, self.window + 1].into_iter().any(is_on_its_way))
    }

    /// A turn begins, or goes on behind another one: the engine carries out whatever waits. `by_us` is what was deleted as
    /// the message went out that it begins with.
    fn carries_out(&mut self, by_us: Option<[bool; 2]>, is_heard: bool, fx: &Fixture) {
        self.is_at_work = true;
        if is_heard {
            self.hears(TimelineEvent::ExecutionStarted { turn_id: None }, fx);
        }
        for item in std::mem::take(&mut self.queue) {
            let Pressed { text, is_of_b, .. } = self.pressed[item.press];
            let of_text = |press: usize| self.pressed[press].text == text;
            let ran = self.has.iter().filter(|item| of_text(item.press)).count();
            let presses = (0..self.pressed.len()).filter(|press| of_text(*press)).count();
            let said = self.says[text];
            if ran >= if self.is_command(text) { presses } else { 1 } {
                self.broke = Some(format!("1: {said} is carried out twice"));
            }
            if by_us.is_some_and(|is_deleted| is_deleted[text]) {
                self.broke = Some(format!("2: {said} was deleted and is carried out"));
            }
            if by_us.is_some() && is_of_b != self.is_b {
                self.broke = Some(format!("3: {said} is carried out for another account"));
            }
            if is_heard {
                self.hears(started(&item.id), fx);
            }
            self.has.push(item);
        }
    }

    fn engine_ends(&mut self) {
        (self.runs, self.is_at_work) = (false, false);
    }

    fn plan(&self) -> Vec<OutgoingStep> {
        planned(&self.sessions, self.now_ms, self.runs.then(|| self.generation()), true)
    }

    fn begins(&mut self, steps: &[OutgoingStep]) {
        for step in steps {
            let snapshot = self.sessions.snapshot();
            if let OutgoingStep::PrepareEngine { id } = step
                && let Some(rec) = snapshot.outgoing.get(id)
            {
                let next = snapshot.next_model(&rec.key);
                let (model, variant) = next.map(|(model, variant)| (model.clone(), variant.cloned())).unzip();
                self.sessions.decide_outgoing_model(id, model, variant.flatten());
                continue;
            }
            self.sessions.begin_outgoing_step(step);
            let begun = |doing| Work {
                doing,
                prepared: None,
                writes: None,
                left: None,
                is_deleted: self.is_deleted,
                is_done: false,
                taken: None,
                is_stale: false,
            };
            if let OutgoingStep::TakeOut { chat, engine } = step {
                let left = Some(self.sessions.snapshot().left_in(chat));
                let work = Work { left, ..begun(Doing::TakesOut(*engine)) };
                self.work.push(work);
                continue;
            }
            let active = self.sessions.snapshot().outgoing.get(id_of(step)).and_then(|rec| rec.active_step);
            let Some(active) = active else { continue };
            self.sessions.keep_drafts();
            let writes = matches!(active, ActiveStep::Save { .. }).then(|| self.written());
            let prepared = self.sessions.snapshot().prepared(id_of(step));
            let work = Work { prepared, writes, ..begun(Doing::Step(active, id_of(step).clone())) };
            self.work.push(work);
        }
    }

    /// The next run, which reads what there is in this order.
    fn restarted(mut self, is_known_first: bool, has_account: bool, has_file: bool, fx: &Fixture) -> Self {
        let account = fx.accounts[usize::from(self.is_b)].clone();
        let known = if has_account { Command::AccountIs(here(1, account)) } else { Command::AccountUnread };
        self.is_deleted = [0, 1].map(|text| self.files.iter().any(|file| file.is_deleted[text]));
        self.is_unread = !has_file;
        self.is_known = has_account;
        self.sessions = SessionService::new();
        if is_known_first {
            self.sessions.apply(known.clone()).unwrap();
        }
        // The newest is read first.
        let read: Vec<_> = self.files.iter().skip(usize::from(self.is_unread)).rev().cloned().collect();
        let nothing = read.is_empty().then(UnsentTexts::default);
        for texts in read.iter().map(|file| (*file.texts).clone()).chain(nothing) {
            self.sessions.apply(Command::UnsentRead { texts }).unwrap();
        }
        self.looked_for_files(has_file);
        if !is_known_first {
            self.sessions.apply(known).unwrap();
        }
        self.window += 2;
        for window in [self.window, self.window + 1] {
            self.sessions.apply(Command::ChatShown { key: fx.key_for(window) }).unwrap();
        }
        let (later, was_sent) = (fx.key_for(self.window + 1), self.pressed.iter().any(|pressed| pressed.text == 1));
        if self.is_unread && !was_sent && self.text_in(self.window + 1, fx).is_empty() {
            // The user does not have what was written there and writes it once more.
            self.sessions.apply(Command::EditDraft { key: later, text: LATER.to_owned() }).unwrap();
        }
        self.work.clear();
        self.engine_ends();
        self.has_read = false;
        self.engine = 0;
        self
    }

    fn the_user(&self, fx: &Fixture, out: &mut Vec<(What, bool, Self)>) {
        for window in [self.window, self.window + 1] {
            let text = self.text_in(window, fx);
            let Some(text) = self.says.iter().position(|said| *said == text) else { continue };
            let pressed = self.pressed.iter().filter(|pressed| pressed.text == text).count();
            // The later one is another message of the same chat, which is all it is there for.
            let again = if text == 1 { 1 } else { 3 - usize::from(self.is_command(0)) };
            if pressed >= again || text == 1 && self.pressed.is_empty() {
                continue;
            }
            let (mut next, key) = (self.clone(), fx.key_for(window));
            let ids = TimestampedIdMint::new(1, 1);
            (0..self.pressed.len()).for_each(|_| drop(ids.mint_message_id()));
            let chosen = next.sessions.snapshot().next_model(&key);
            let (model, variant) = chosen.map(|(model, variant)| (model.clone(), variant.cloned())).unzip();
            let choice = (model, variant.flatten(), true);
            let (folder, delivery) = (fx.directory.clone(), PromptDelivery::Queue);
            let id = next.sessions.prepare_outgoing_submission(&key, choice, folder, delivery, &ids, &[]).unwrap();
            next.pressed.push(Pressed { id, text, is_of_b: self.is_b });
            next.is_deleted[text] = false;
            out.push((What::Press(text), true, next));
        }
        let key = fx.key_for(self.window);
        let snapshot = self.sessions.snapshot();
        if snapshot.outgoing.values().any(OutgoingRecord::waits_for_user) {
            let mut next = self.clone();
            next.sessions.goes_on(&key);
            out.push((What::GoesOn, true, next));
        }
        let is_first = |id: &MessageId| {
            let mut pressed = self.pressed.iter().enumerate().filter(|(_, pressed)| pressed.text == 0);
            let made = |press: usize| made_of(press) == *id;
            pressed.any(|(press, pressed)| pressed.id == *id || made(press))
        };
        let shown = snapshot.on_its_way(&key).into_iter().map(|sent| sent.message.clone());
        let queue = snapshot.timeline(&fx.session_id).into_iter().flat_map(|chat| chat.dock().queue());
        let queued = queue.filter_map(|row| MessageId::new(row.id.as_str()).ok());
        let rows: BTreeSet<_> = shown.chain(queued).filter(is_first).collect();
        for id in rows {
            let Some(mut next) = self.goes_wrong(1) else { break };
            let asked = next.sessions.delete_waiting(&key, &InboxItemId::new(id.as_str()).unwrap()).unwrap();
            if let Some(EngineControl::CancelQueued { item, .. }) = asked.filter(|_| self.runs) {
                next.queue.retain(|queued| queued.id.as_str() != item.as_str());
            }
            next.is_deleted[0] = true;
            out.push((What::Delete, false, next));
        }
        if let Some(mut next) = self.goes_wrong(1)
            && !next.sessions.stop_waiting_in(&key).is_empty()
        {
            out.push((What::Stop, false, next));
        }
    }

    fn the_steps(&self, out: &mut Vec<(What, bool, Self)>) {
        let snapshot = self.sessions.snapshot();
        let due = snapshot.outgoing.values().filter_map(|rec| Some(rec.retry_at_ms?.due_ms()));
        let due = due.chain(snapshot.engines.left.values().filter_map(|left| left.retry_at_ms));
        if let Some(due) = due.filter(|due| self.now_ms < *due && *due < u64::MAX).min() {
            out.push((What::BackoffOver, true, Self { now_ms: due, ..self.clone() }));
        }
        let is_writing = self.work.iter().any(|work| work.writes.is_some());
        if !is_writing && !self.is_kept() {
            out.push((What::Writes, true, self.clone()));
        }
        let is_back = |id: &MessageId| {
            let rec = snapshot.outgoing.get(id);
            rec.is_none_or(|rec| rec.is_in_draft() && rec.active_step.is_none())
        };
        for (id, sent) in snapshot.submissions.iter().filter(|(id, sent)| sent.is_unknown() && is_back(id)) {
            // The page looks for one that came back, and reads the chat again if it is there.
            if self.runs {
                let mut next = self.clone();
                let found = snapshot.look_up(sent).ask(&self.asked(Look::True));
                next.has_read &= next.sessions.settle_look_up(id, found) != Ok(ReconcileOutcome::Accepted);
                out.push((What::LookedUp, true, next));
            }
        }
    }

    fn the_answer(&self, index: usize, fx: &Fixture, out: &mut Vec<(What, bool, Self)>) {
        let work = &self.work[index];
        let ends = |event: What, wrong: u8, end: &mut dyn FnMut(&mut Self)| {
            let mut next = self.goes_wrong(wrong)?;
            next.work.remove(index);
            end(&mut next);
            let is_missed = matches!(event, What::NotSent(Look::Missed) | What::Asked(Look::Missed));
            Some((event, wrong == 0 && !is_missed, next))
        };
        let (step, id) = match &work.doing {
            Doing::Step(step, id) => (*step, id),
            Doing::TakesOut(engine) => return self.is_taken_out(index, *engine, fx, out),
        };
        match step {
            ActiveStep::Save { .. } if self.work[..index].iter().any(|before| before.writes.is_some()) => {}
            ActiveStep::Save { for_engine } => out.extend(ends(What::Saved, 0, &mut |next| {
                let file = work.writes.clone().unwrap();
                next.is_written(file);
                next.sessions.settle_outgoing_save(id, for_engine, true, next.now_ms);
                next.has_written();
            })),
            ActiveStep::Send { .. }
                if self.work[..index]
                    .iter()
                    .any(|before| matches!(before.doing, Doing::Step(ActiveStep::Send { .. }, _))) => {}
            ActiveStep::Send { engine } => {
                let sent = |next: &mut Self, receipt: PromptReceipt| {
                    next.sessions.end_outgoing_send(id, Some(engine), receipt, !work.is_stale);
                };
                let prepared = work.prepared.as_ref().unwrap();
                let command = prepared.command().cloned();
                let lost = PromptReceipt { command: command.clone(), ..unknown() };
                if !self.is_there(engine) || work.is_stale {
                    return out.extend(ends(What::AnswerLost, 0, &mut |next| sent(next, lost.clone())));
                }
                if work.is_done {
                    out.extend(ends(What::AnswerLost, 1, &mut |next| sent(next, lost.clone())));
                    let receipt = PromptReceipt { command, ..PromptAdmission::Admitted.into() };
                    return out.extend(ends(What::Answered, 0, &mut |next| sent(next, receipt.clone())));
                }
                for look in [Look::True, Look::Silent, Look::Missed] {
                    let asked = self.asked(look);
                    let receipt =
                        send_what_did_not_arrive(&asked, prepared, |said, looked| send_prepared(&asked, said, looked));
                    let goes = *asked.is_called.lock().unwrap();
                    if look != Look::True && !(prepared.is_unclear || !prepared.unclear.is_empty()) {
                        continue;
                    }
                    if !goes {
                        out.extend(ends(What::NotSent(look), u8::from(look == Look::Silent), &mut |next| {
                            sent(next, receipt.clone());
                        }));
                        continue;
                    }
                    let Some(next) = self.goes_wrong(u8::from(look == Look::Silent)) else { continue };
                    for is_heard in [true, false] {
                        let mut next = next.clone();
                        next.work[index].is_done = true;
                        next.takes_in(id, work.is_deleted, is_heard, fx);
                        out.push((What::TakenIn { is_heard }, look == Look::True && is_heard, next));
                    }
                }
            }
            ActiveStep::Withdraw { engine } => {
                let item = InboxItemId::new(id.as_str()).unwrap();
                let cancel = EngineControl::CancelQueued { session: fx.session_id.clone(), item };
                for look in [Look::True, Look::Silent] {
                    let is_there = self.is_there(engine) && !work.is_stale;
                    let look = if is_there { look } else { Look::Silent };
                    let asked = self.asked(look);
                    let said = if is_there { asked.control(&cancel) } else { Err(ControlFailure::EngineOffline) };
                    let wrong = u8::from(is_there && look == Look::Silent);
                    out.extend(ends(What::Withdrawn(look), wrong, &mut |next| {
                        next.queue = asked.queue.lock().unwrap().clone();
                        next.sessions.settle_outgoing_withdraw(id, engine, said, next.now_ms);
                    }));
                    if !is_there {
                        break;
                    }
                }
            }
            ActiveStep::Ask { engine } => {
                let is_there = self.is_there(engine) && !work.is_stale;
                let found = |look| {
                    let prepared = work.prepared.as_ref().filter(|_| is_there);
                    prepared.map_or(QueuedProbe::StillUnknown, |prepared| probe_outgoing(&self.asked(look), prepared))
                };
                let truth = found(Look::True);
                for look in [Look::True, Look::Silent, Look::Missed] {
                    let found = found(look);
                    if look != Look::True && found == truth {
                        continue;
                    }
                    out.extend(ends(What::Asked(look), u8::from(look == Look::Silent), &mut |next| {
                        next.sessions.settle_outgoing_ask(id, engine, found, false, next.now_ms);
                    }));
                }
            }
        }
    }

    /// The engine takes the message `id` in, once, or carries out what it calls.
    fn takes_in(&mut self, id: &MessageId, is_deleted: [bool; 2], is_heard: bool, fx: &Fixture) {
        let press = self.pressed.iter().rposition(|pressed| pressed.id == *id).unwrap();
        let is_command = self.is_command(self.pressed[press].text);
        let id = if is_command { made_of(press) } else { id.clone() };
        self.own.insert(id.clone());
        if let Some(item) = self.queue.iter_mut().find(|item| item.id == id) {
            item.press = press;
        } else if !self.has.iter().any(|item| item.id == id) {
            self.queue.push(Item { id, press });
        }
        if !self.is_at_work {
            self.carries_out(Some(is_deleted), is_heard, fx);
        } else if is_heard && let Some(item) = self.queue.iter().find(|item| item.press == press) {
            self.hears(TimelineEvent::Inbox(InboxEvent::Enqueued { item: self.row(item) }), fx);
        }
        // Whoever missed something reads the history again.
        self.has_read &= is_heard;
    }

    fn is_taken_out(&self, index: usize, engine: EngineGeneration, fx: &Fixture, out: &mut Vec<(What, bool, Self)>) {
        let work = &self.work[index];
        let is_there = self.is_there(engine) && !work.is_stale;
        if work.is_done || !is_there {
            let mut next = self.clone();
            next.work.remove(index);
            let taken = work.taken.clone().filter(|_| is_there).unwrap_or_default();
            next.sessions.settle_taken_out(&fx.session_id, engine, taken, next.now_ms);
            out.push((What::TakenOut, true, next));
            return;
        }
        for look in [Look::True, Look::Silent, Look::Missed] {
            let Some(mut next) = self.goes_wrong(u8::from(look == Look::Silent)) else { continue };
            let asked = self.asked(look);
            let taken = take_out(&asked, &asked, &fx.session_id, work.left.as_ref().unwrap());
            next.queue = asked.queue.into_inner().unwrap();
            (next.work[index].is_done, next.work[index].taken) = (true, Some(taken));
            out.push((What::TakesOut(look), look == Look::True, next));
        }
    }

    fn the_surroundings(&self, fx: &Fixture, out: &mut Vec<(What, bool, Self)>) {
        let mut next = self.clone();
        if !self.runs {
            next.starts();
            if self.listens {
                next.reads_history(fx);
            }
            out.push((What::EngineStarts, true, next));
        } else if self.is_at_work {
            if self.queue.is_empty() {
                next.is_at_work = false;
                next.hears(TimelineEvent::ExecutionIdle, fx);
            } else {
                next.carries_out(None, true, fx);
            }
            out.push((What::TurnEnds, true, next));
        }
        if self.runs && !self.has_read {
            let mut next = self.clone();
            next.reads_history(fx);
            out.push((What::HistoryRead, true, next));
        }
        if let Some(mut next) = self.goes_wrong(1).filter(|_| self.runs && !self.pressed.is_empty()) {
            next.sessions.engine_lost(self.generation());
            next.engine_ends();
            out.push((What::EngineLost, false, next));
        }
        if !self.is_known {
            let mut next = self.clone();
            next.is_known = true;
            next.sessions.apply(Command::AccountIs(here(1, fx.accounts[usize::from(self.is_b)].clone()))).unwrap();
            out.push((What::AccountRead, true, next));
        }
        if self.is_unread {
            let mut next = self.clone();
            next.is_unread = false;
            let texts = (*self.files[0].texts).clone();
            next.sessions.apply(Command::UnsentRead { texts }).unwrap();
            next.looked_for_files(true);
            // As the host has it: each window shows its chat once more.
            for window in [self.window, self.window + 1] {
                next.sessions.apply(Command::ChatShown { key: fx.key_for(window) }).unwrap();
            }
            out.push((What::FileRead, true, next));
        }
        if self.pressed.is_empty() {
            return;
        }
        for (event, is_b) in [(What::OtherAccount, !self.is_b), (What::SameAccount, self.is_b)] {
            let Some(mut next) = self.goes_wrong(1).filter(|_| self.is_known) else { continue };
            next.is_b = is_b;
            signs_in(&mut next.sessions, fx.accounts[usize::from(next.is_b)].clone());
            next.work.iter_mut().for_each(|work| work.is_stale = true);
            next.engine_ends();
            out.push((event, false, next));
        }
        for (is_known_first, has_account, has_file) in
            [(true, true, true), (false, true, true), (false, false, true), (true, true, false)]
        {
            let event = What::Restart { is_known_first, has_account, has_file };
            if (has_file || !self.is_unread)
                && self.can_come(event)
                && let Some(next) = self.goes_wrong(1)
            {
                out.push((event, false, next.restarted(is_known_first, has_account, has_file, fx)));
            }
        }
    }
}

/// The message the engine makes of the command that was pressed as `press`, which has an id of the engine.
fn made_of(press: usize) -> MessageId {
    MessageId::new(format!("msg_made{press}")).unwrap()
}

impl Walked for Owners {
    type Event = OwnerEvent;
    type Key = OwnerKey;

    fn key(&self, fx: &Fixture) -> OwnerKey {
        let snapshot = self.sessions.snapshot();
        let left = |left: &Left| LeftDigest {
            is_asked: left.asked.is_some(),
            is_due: left.retry_at_ms.is_none_or(|due| due <= self.now_ms),
            is_unread: left.is_unread,
            is_to_be_kept: left.is_to_be_kept,
        };
        let records = snapshot.outgoing.iter();
        let records = records
            .map(|(id, rec)| (id.clone(), RecordDigest::of(rec, self.now_ms), rec.failures.min(3), rec.is_of_unread));
        let queue = snapshot.timeline(&fx.session_id).into_iter().flat_map(|chat| chat.dock().queue());
        let windows = [self.window, self.window + 1].map(|window| self.text_in(window, fx).to_owned());
        let looks = |sent: &PreparedPrompt| {
            let unclear: Vec<_> = sent.unclear.iter().map(|earlier| &earlier.submission.message_id).collect();
            format!("{:?}", (sent.is_unclear, unclear, &sent.there, &sent.commands))
        };
        let of_work = |work: &Work| WorkDigest {
            doing: work.doing.clone(),
            writes: work.writes.as_ref().map(|file| file.digest),
            facts: [work.is_done, work.is_stale, work.is_deleted[0], work.is_deleted[1]],
            looks: work.prepared.as_ref().map(looks),
            left: work.left.as_ref().map(|left| format!("{left:?}")),
            taken: work.taken.as_ref().map(|taken| format!("{taken:?}")),
        };
        OwnerKey {
            facts: [
                self.is_b,
                self.is_known,
                self.runs,
                self.is_at_work,
                self.has_read,
                self.is_unread,
                self.is_kept(),
                snapshot.engines.is_gone(self.generation()),
                snapshot.timeline(&fx.session_id).is_some_and(|chat| chat.is_at_work()),
            ],
            wrong: self.wrong,
            is_to_come: self.then.map(<[What]>::len),
            engine: self.engine,
            pressed: self.pressed.clone(),
            is_deleted: self.is_deleted,
            queue: self.queue.clone(),
            has: self.has.clone(),
            own: self.own.clone(),
            work: self.work.iter().map(of_work).collect(),
            files: self.files.iter().map(|file| (file.digest, file.is_deleted)).collect(),
            kept: digest(&snapshot.unsent),
            records: records.collect(),
            sent: snapshot.submissions.iter().map(|(id, sent)| (id.clone(), SentDigest::of(sent))).collect(),
            outlived: self.sessions.outlived.clone(),
            left: snapshot.engines.left.values().map(left).collect(),
            looked_through: snapshot.engines.unread.as_ref().map(BTreeSet::len),
            shows: queue.map(|row| row.id.as_str().to_owned()).chain(windows).collect(),
        }
    }

    fn follows(&self, fx: &Fixture, _: &mut DiskCache) -> Result<Vec<(OwnerEvent, bool, Self)>, String> {
        let mut out = Vec::new();
        self.the_user(fx, &mut out);
        self.the_steps(&mut out);
        (0..self.work.len()).for_each(|index| self.the_answer(index, fx, &mut out));
        self.the_surroundings(fx, &mut out);
        let mut all = Vec::new();
        for (of, is_free, mut next) in out {
            if !is_free && !self.can_come(of) {
                continue;
            }
            if !is_free && let Some(then) = &mut next.then {
                *then = &then[1..];
            }
            let is_restart = matches!(of, What::Restart { .. });
            next.goes_on();
            if !is_restart
                && next.then.is_none()
                && !next.is_kept()
                && !matches!(of, What::Writes)
                && let Some(ended) = next.goes_wrong(1).filter(|next| next.broke.is_none())
            {
                let mut ended = ended.restarted(true, true, true, fx);
                ended.goes_on();
                ended.is_kept_now();
                all.push((OwnerEvent { of, ends: true }, false, ended));
            }
            // What was found there is written before anything is done with it, however long that takes.
            if !matches!(of, What::TakenOut) {
                next.is_kept_now();
            }
            all.push((OwnerEvent { of, ends: false }, is_free, next));
        }
        Ok(all)
    }

    fn check(&self, _: &Fixture) -> Result<(), String> {
        self.broke.clone().map_or(Ok(()), Err)
    }

    fn is_ended(&self, fx: &Fixture) -> bool {
        let is_somewhere = |text: usize| {
            let ran = self.has.iter().any(|item| self.pressed[item.press].text == text);
            let is_in_a_file = || self.is_unread && self.files[0].says[text];
            let waits = || self.queue.iter().any(|item| self.pressed[item.press].text == text);
            ran || self.is_deleted[text] || waits() || self.is_to_be_sent(text, fx) || is_in_a_file()
        };
        let records = &self.sessions.snapshot().outgoing;
        let is_there = |id: &MessageId| {
            let mut items = self.queue.iter().filter(|item| item.id == *id);
            items.any(|item| self.is_shown_waiting(item, fx))
        };
        records.iter().all(|(id, rec)| rec.is_in_draft() || is_there(id))
            && self.work.is_empty()
            && self.queue.iter().all(|item| self.is_unread || self.is_shown_waiting(item, fx))
            && [0, 1].into_iter().all(is_somewhere)
    }
}

/// The next run, with the sign-in read before the file, after it, or without the file.
const NEXT_RUN: What = What::Restart { is_known_first: true, has_account: true, has_file: true };
const KNOWN_LATE: What = What::Restart { is_known_first: false, has_account: true, has_file: true };
const NO_FILE: What = What::Restart { is_known_first: true, has_account: true, has_file: false };

/// What has to go wrong for each fault that was found by reading, and what of it is lost or carried out then.
const ORDERS: [(&str, &str, Start, &[What]); 7] = [
    (
        "sent again to the next engine and stopped, it is not found there: that says nothing of where it is",
        "say it",
        Start::Read,
        &[What::TakenIn { is_heard: false }, What::EngineLost, What::Stop, What::Asked(Look::Missed)],
    ),
    (
        "sent again after its chat was read, which names the model: that is no choice of the user",
        "say it",
        Start::Read,
        &[What::TakenIn { is_heard: false }, What::EngineLost, What::TakenIn { is_heard: true }],
    ),
    (
        "the account changes once more before an engine let go of what a command made",
        "/review",
        Start::Listens,
        &[What::OtherAccount, What::OtherAccount],
    ),
    (
        "an engine let go of what a command made, and nobody heard it",
        "/review",
        Start::Listens,
        &[What::OtherAccount, NEXT_RUN],
    ),
    (
        "nobody can read what the account before left, and the next one sends something",
        "say it",
        Start::Read,
        &[What::OtherAccount, NO_FILE],
    ),
    (
        "each account left a file, and who is signed in is known after both were read",
        "say it",
        Start::Unread,
        &[What::OtherAccount, KNOWN_LATE],
    ),
    (
        "it was removed, no engine heard that, and the next run sends something in its chat",
        "say it",
        Start::Read,
        &[What::Delete, NEXT_RUN],
    ),
];

#[test]
fn what_was_found_by_reading_does_not_come_back_in_any_order_around_it() {
    let fx = Fixture::new();
    let seen = ORDERS.map(|(what, first, start, then)| {
        let seen = walk(&fx, |_| Owners { then: Some(then), ..Owners::initial(first, 9, start, &fx) });
        eprintln!("[outgoing_model] {what}: {}", format!("{seen:?}").chars().take(900).collect::<String>());
        (what, seen.err())
    });
    let wrong: Vec<_> = seen.into_iter().filter(|(_, wrong)| wrong.is_some()).collect();
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// Everything there is where `wrong` things go wrong, whichever.
fn walks_with(first: &'static str, wrong: u8, start: Start) {
    let fx = Fixture::new();
    let seen = walk(&fx, |_| Owners::initial(first, wrong, start, &fx));
    eprintln!("[outgoing_model] states and depth of what may be with an engine, {first}, {start:?}: {seen:?}");
    assert!(seen.is_ok(), "{seen:?}");
}

#[test]
fn a_message_an_engine_may_have_is_of_whoever_pressed_it() {
    walks_with("say it", 1, Start::Read);
}

#[test]
fn a_command_an_engine_may_have_is_of_whoever_pressed_it() {
    walks_with("/review", 1, Start::Read);
}

#[test]
fn what_an_engine_may_have_is_of_whoever_pressed_it_beside_a_file_nobody_can_read() {
    walks_with("say it", 0, Start::Unread);
}
