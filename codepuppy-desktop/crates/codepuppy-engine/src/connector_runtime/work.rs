//! Who goes and asks an engine about its connectors, how often and in which order: for the tasks they go on with, for the
//! icons of their tools and for the pages they have for results.
//!
//! An answer may take as long as the user does, who is asked about a tool first. So whoever goes ([`ConnectorWork::go`]
//! and what stands below it) is on a thread that may wait. Nothing begins one here: what is due is handed out, and
//! whoever has the threads goes for it or says that nobody can.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::{EngineGeneration, SessionId};
use codepuppy_permissions::connector_view::{ViewAsk, ViewRefusal, is_for_views};
use serde::de::DeserializeOwned;

use super::{
    ConnectorAnswer, ConnectorQuestion, ConnectorTask, EndStep, KnownEngine, LOOKS, TaskBook, TaskErrand, ViewOwner,
};
use crate::connection::EngineReadError;
use crate::sidecar_wire::JsonDocument;

/// What a connector is asked for when it only has to run. It has nothing by this name, and says so.
/// The engine starts a waiting one for a call or a read alone: it answers for its lists itself, and the list that does
/// start it (`MCP.resources`) is only the assistant's to ask for. One that offers no resources is sent nothing.
const NOTHING_OF_IT: &str = "codepuppy://nothing";

/// Whoever has the engines, the threads and the disk, for who goes and asks.
pub trait ConnectorEngines {
    /// The engine that runs.
    fn running(&self) -> Option<EngineGeneration>;
    /// What came of `question` to the engine of `generation`, waited for as long as `is_wanted`. None is started in its place.
    fn ask(
        &self,
        generation: EngineGeneration,
        question: &ConnectorQuestion,
        is_wanted: &dyn Fn() -> bool,
    ) -> ConnectorAnswer;
    /// Has an engine open the folder of `chat`, one that is started for it if none runs. `None` where none could be asked.
    fn open_folder_of(&self, chat: &SessionId) -> Option<(EngineGeneration, Result<String, EngineReadError>)>;
    /// Waits for `time` before it is tried again. `false`, and at once, when everything is to end.
    fn rest(&self, time: Duration) -> bool;
    /// What [`Self::keep_ends`] was told last, also in a run before: nothing where it never was. `None` where that cannot be
    /// read for now.
    fn kept_ends(&self) -> Option<Vec<u8>>;
    /// Has the disk keep `ends`, instead of what it had. `false` where it may not have them.
    fn keep_ends(&self, ends: &[u8]) -> bool;
}

/// What came of `question` to the engine of `generation`, waited for as long as that runs.
fn ask_running(
    engines: &dyn ConnectorEngines,
    generation: EngineGeneration,
    question: &ConnectorQuestion,
) -> ConnectorAnswer {
    engines.ask(generation, question, &|| engines.running() == Some(generation))
}

/// What is asked of the engines about their connectors, and what they said of the tasks.
#[derive(Default)]
pub struct ConnectorWork {
    engine: Mutex<KnownEngine>,
    tasks: Mutex<TaskBook>,
    /// Held by whoever tells the disk what the user wants ended: what it is told last is what is known last.
    keeps: Mutex<()>,
}

impl ConnectorWork {
    fn tasks(&self) -> MutexGuard<'_, TaskBook> {
        self.tasks.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn engine(&self) -> MutexGuard<'_, KnownEngine> {
        self.engine.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // ── what is due, for whoever must not wait ───────────────────────────────────────────────

    /// The engine `runs` at `now`, or none does. What is due then without anybody asking for it ([`TaskBook::due`]): that is
    /// looked at again and again.
    pub fn follow(&self, runs: Option<EngineGeneration>, now: Instant) -> Vec<TaskErrand> {
        self.engine().is(runs, now);
        self.tasks().due(runs, now)
    }

    /// The engine of `generation` tells of `task`, whose connector it has in the folder it calls `directory`, while the
    /// engine `runs`. Whether that is news, and what is due now.
    pub fn told(
        &self,
        generation: EngineGeneration,
        directory: String,
        task: ConnectorTask,
        runs: Option<EngineGeneration>,
    ) -> (bool, Vec<TaskErrand>) {
        let (id, mut tasks) = (task.owner.id(), self.tasks());
        tasks.is_on(runs);
        let is_news = tasks.hears(generation, task);
        tasks.is_in(&id, generation, directory);
        let mut due: Vec<_> = tasks.end_errand(&id, runs).into_iter().collect();
        due.extend(tasks.calls(runs, Instant::now()));
        (is_news, due)
    }

    /// What is known of the tasks of `chat`, and whether the engine that `runs` is to be asked for them `now`.
    pub fn tasks_of(
        &self,
        chat: &SessionId,
        runs: Option<EngineGeneration>,
        now: Instant,
    ) -> (Vec<ConnectorTask>, Option<TaskErrand>) {
        let mut tasks = self.tasks();
        let due = tasks.reads(chat.as_str(), runs, now).map(|engine| TaskErrand::List { engine, chat: chat.clone() });
        (tasks.of(chat.as_str()), due)
    }

    /// The user wants the task `id` ended. Whether that is news, and what is due for it.
    pub fn end(&self, id: &str, runs: Option<EngineGeneration>) -> (bool, Option<TaskErrand>) {
        let mut tasks = self.tasks();
        let is_news = tasks.end(id);
        (is_news, is_news.then(|| tasks.end_errand(id, runs)).flatten())
    }

    /// Nobody could go for `errand` ([`TaskBook::nobody_goes`]). Returns whether that is news for the user.
    pub fn nobody_goes(&self, errand: TaskErrand) -> bool {
        self.tasks().nobody_goes(errand)
    }

    /// Whoever went for `errand` did not come back: at once it would end the same way. Returns whether that is news for the
    /// user.
    pub fn broke_off(&self, errand: TaskErrand) -> bool {
        match errand {
            TaskErrand::List { engine, chat } => self.tasks().did_not_say(&chat, engine, Instant::now()),
            TaskErrand::Reach { engine, directory, server_key, .. } => {
                self.tasks().was_called(engine, (&directory, &server_key), Instant::now());
            }
            TaskErrand::End { id, step } => {
                let mut tasks = self.tasks();
                let is_news = tasks.nobody_goes(TaskErrand::End { id: id.clone(), step: step.clone() });
                if let EndStep::Tell { engine, .. } = step {
                    tasks.may_have_told(&id, engine);
                }
                return is_news;
            }
            TaskErrand::Keep => self.tasks().keeps_no_more(Some(Instant::now())),
        }
        false
    }

    // ── what somebody goes for ───────────────────────────────────────────────────────────────

    /// Goes for `errand` and comes back when it is answered or nobody waits for it any more. `is_news` is called for what
    /// can be shown on the way. Returns what is due after it.
    pub fn go(&self, errand: &TaskErrand, engines: &dyn ConnectorEngines, is_news: &dyn Fn()) -> Vec<TaskErrand> {
        match errand {
            TaskErrand::List { engine, chat } => {
                let due = self.list(*engine, chat, engines, is_news);
                if due.is_none() {
                    self.tasks().did_not_say(chat, *engine, Instant::now());
                }
                due.unwrap_or_default()
            }
            TaskErrand::Reach { engine, directory, server_key, id } => {
                self.reach(*engine, (directory, server_key), id, engines);
                self.tasks().was_called(*engine, (directory, server_key), Instant::now());
                Vec::new()
            }
            TaskErrand::End { id, step } => {
                // Whoever comes after this process knows of the wish before anybody else does.
                self.keep(engines);
                let is_put_off = matches!(step, EndStep::Tell { .. }) && self.tasks().is_put_off(id);
                let mut due = if is_put_off { Vec::new() } else { self.end_now(id, step, engines, is_news) };
                self.keep(engines);
                is_news();
                // Its connector may have come back meanwhile.
                let runs = engines.running();
                due.extend(self.tasks().end_errand(id, runs));
                due
            }
            TaskErrand::Keep => {
                self.keep(engines);
                self.tasks().keeps_no_more(None);
                Vec::new()
            }
        }
    }

    /// Has the disk keep which tasks the user wants ended as that is now, and reads what it has of the run before first. What
    /// goes wrong is due again after a while ([`TaskBook::keep_errand`]), and holds nothing up.
    fn keep(&self, engines: &dyn ConnectorEngines) {
        let _keeps = self.keeps.lock().unwrap_or_else(PoisonError::into_inner);
        let is_unread = self.tasks().is_unread();
        if is_unread {
            let read = engines.kept_ends();
            self.tasks().recalls(read.as_deref(), Instant::now());
        }
        let unkept = self.tasks().unkept();
        if let Some((ends, written)) = unkept {
            let is_kept = engines.keep_ends(&written);
            self.tasks().has_kept(is_kept.then_some(ends), Instant::now());
        }
    }

    /// Asks the engine of `generation` for the tasks of `chat`. What is due for them, and `None` where it did not say which
    /// those are.
    fn list(
        &self,
        generation: EngineGeneration,
        chat: &SessionId,
        engines: &dyn ConnectorEngines,
        is_news: &dyn Fn(),
    ) -> Option<Vec<TaskErrand>> {
        let question = ConnectorQuestion::Tasks { session: chat.as_str().to_owned() };
        let openings = self.tasks().openings;
        let listed = ask_running(engines, generation, &question).done()?.read_as::<Vec<ConnectorTask>>()?;
        let mut due = Vec::new();
        for task in listed {
            let (id, runs) = (task.owner.id(), engines.running());
            let mut tasks = self.tasks();
            // It may have come with the last look at an engine that is gone.
            tasks.is_on(runs);
            let is_new = tasks.lists(generation, task, openings);
            due.extend(tasks.end_errand(&id, runs));
            drop(tasks);
            if is_new {
                is_news();
            }
        }
        Some(due)
    }

    /// Has the connector `server_key` of the task `id` run, which the engine of `generation` has in `directory`.
    fn reach(
        &self,
        generation: EngineGeneration,
        (directory, server_key): (&str, &str),
        id: &str,
        engines: &dyn ConnectorEngines,
    ) {
        let (directory, server_key) = (directory.to_owned(), server_key.to_owned());
        let question = ConnectorQuestion::Read { directory, server_key, uri: String::from(NOTHING_OF_IT) };
        let waits = || engines.running() == Some(generation) && self.tasks().is_out_of_reach(id);
        self.patiently(generation, engines, &waits, || {
            engines.ask(generation, &question, &waits);
            (!waits()).then_some(())
        });
    }

    /// Does `step` for the task `id`. What is due for the other tasks that were told of on the way.
    fn end_now(&self, id: &str, step: &EndStep, engines: &dyn ConnectorEngines, is_news: &dyn Fn()) -> Vec<TaskErrand> {
        let due = RefCell::<Vec<TaskErrand>>::default();
        match step {
            EndStep::Tell { engine, owner } => {
                let question = ConnectorQuestion::CancelTask { owner: owner.clone() };
                let came = ask_running(engines, *engine, &question);
                if came == ConnectorAnswer::NotSent {
                    // It may take a moment until anybody knows that the engine is lost: at once it would be asked again.
                    engines.rest(LOOKS);
                }
                self.tasks().end_answered(id, *engine, &came);
            }
            EndStep::AskBack { engine, session } => {
                let chat = SessionId::new(session.clone()).ok();
                let listed = chat.and_then(|chat| self.list(*engine, &chat, engines, is_news));
                let has_said = listed.is_some();
                if !has_said {
                    engines.rest(LOOKS);
                }
                due.borrow_mut().extend(listed.unwrap_or_default());
                self.tasks().is_asked_back(id, *engine, has_said);
            }
            EndStep::TakeUp { session } => {
                let chat = SessionId::new(session.clone()).ok();
                let answered = chat.and_then(|chat| self.take_up(id, &chat, engines, is_news, &due));
                if answered.is_none() {
                    engines.rest(LOOKS);
                }
                self.tasks().is_taken_up(id, answered);
            }
        }
        due.into_inner()
    }

    /// Has an engine take up the task `id` of `chat`, one that is started for it if none runs. Returns the engine that said
    /// whether it has it, and `None` where that was lost before or none could be asked.
    fn take_up(
        &self,
        id: &str,
        chat: &SessionId,
        engines: &dyn ConnectorEngines,
        is_news: &dyn Fn(),
        due: &RefCell<Vec<TaskErrand>>,
    ) -> Option<EngineGeneration> {
        let (generation, opened) = engines.open_folder_of(chat)?;
        if let Err(error) = opened {
            return (!error.may_pass()).then_some(generation);
        }
        let is_known = || self.tasks().is_of(id, generation);
        let runs = || engines.running() == Some(generation);
        let has_answered = Cell::new(false);
        self.patiently(generation, engines, &|| runs() && !is_known(), || {
            let listed = self.list(generation, chat, engines, is_news);
            has_answered.set(listed.is_some());
            due.borrow_mut().extend(listed.unwrap_or_default());
            is_known().then_some(())
        });
        // A new engine may have no tasks yet: what it said counts once it was asked for long enough.
        (is_known() || has_answered.get() && runs()).then_some(generation)
    }

    /// What `asks` brings of the engine of `generation`, asked again as [`KnownEngine::asks`] says as long as that is
    /// nothing and `is_wanted`.
    pub fn patiently<T>(
        &self,
        generation: EngineGeneration,
        engines: &dyn ConnectorEngines,
        is_wanted: &dyn Fn() -> bool,
        asks: impl Fn() -> Option<T>,
    ) -> Option<T> {
        for asked in 0.. {
            let looks = self.engine().asks(generation, asked, Instant::now())?;
            for _ in 0..looks {
                if !engines.rest(LOOKS) || !is_wanted() {
                    return None;
                }
            }
            if let Some(answer) = asks() {
                return Some(answer);
            }
        }
        None
    }

    /// The icons the connector `server` gives its tools, as the engine of `generation` has them in the folder it calls
    /// `directory`: of none where the connector has none. `None` where the engine did not say.
    pub fn icons<T: DeserializeOwned>(
        &self,
        generation: EngineGeneration,
        (directory, server): (String, &str),
        engines: &dyn ConnectorEngines,
    ) -> Option<BTreeMap<String, T>> {
        let question = ConnectorQuestion::Icons { directory, server: server.to_owned() };
        let said = RefCell::new(None);
        self.patiently(generation, engines, &|| engines.running() == Some(generation), || {
            let icons = ask_running(engines, generation, &question).done()?.read_as::<BTreeMap<String, T>>()?;
            let is_answer = !icons.is_empty();
            *said.borrow_mut() = Some(icons);
            is_answer.then_some(())
        });
        said.into_inner()
    }
}

/// The view a page is in, as its window has it.
pub trait ViewWindow {
    /// Who shows it and how, as JSON.
    fn greeting(&self) -> String;
    /// It can be told of its call now.
    fn is_ready(&self);
    /// It takes no more room than this.
    fn takes(&self, width: Option<u32>, height: Option<u32>);
}

/// The view a page is in, as the engine is asked for it.
pub struct ViewPlace {
    /// The engine's name for the folder of its chat.
    pub directory: String,
    /// The call it is of, at the connector it is of.
    pub owner: ViewOwner,
    pub view_id: String,
}

impl ViewPlace {
    /// Does `ask` for the page in `window`, whose answer is JSON; `asks` is what the engine says. The page is a stranger's:
    /// a tool is called for it only after its connector said that views may call it, and only what it is about to do is
    /// asked for.
    pub fn answer(
        self,
        ask: ViewAsk,
        window: &dyn ViewWindow,
        asks: impl Fn(&ConnectorQuestion) -> Option<JsonDocument>,
    ) -> Result<String, ViewRefusal> {
        let asks = |question: &ConnectorQuestion| asks(question).ok_or(ViewRefusal::Failed);
        let Self { directory, owner, view_id } = self;
        match ask {
            ViewAsk::Greet => return Ok(window.greeting()),
            ViewAsk::Ping => {}
            ViewAsk::Ready => window.is_ready(),
            ViewAsk::Shrink { width, height } => window.takes(width, height),
            ViewAsk::Call { name, args } => {
                let (at, server_key) = (directory.clone(), owner.server_key.clone());
                let whom = asks(&ConnectorQuestion::WhoMayCall { directory: at, server_key, name: name.clone() })?;
                if !is_for_views(whom.read_as::<Option<Vec<String>>>().flatten().as_deref()) {
                    return Err(ViewRefusal::NotForViews);
                }
                let args = JsonDocument::from_json_text(&args).map_err(|_| ViewRefusal::BadParams)?;
                let call = ConnectorQuestion::Call { directory, owner, name, args };
                return asks(&call).map(|said| said.to_json_text());
            }
            ViewAsk::Read { uri } => {
                let read = ConnectorQuestion::Read { directory, server_key: owner.server_key, uri };
                return asks(&read).map(|read| read.to_json_text());
            }
            ViewAsk::Tell { context } => {
                let context = context.map(|context| JsonDocument::from_json_text(&context)).transpose();
                let context = context.map_err(|_| ViewRefusal::BadParams)?;
                asks(&ConnectorQuestion::TellAssistant { directory, session: owner.session, view_id, context })?;
            }
        }
        Ok(String::from("{}"))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::{Value, json};

    use super::super::{ASKED_AGAIN, TaskConnection, TaskEnd};
    use super::*;

    const FIRST: EngineGeneration = EngineGeneration::new(1);
    const NEXT: EngineGeneration = EngineGeneration::new(2);

    /// What an engine says to a question, as JSON, and nothing where it does not do it. Meanwhile anything may happen to the
    /// engines.
    type Says<'a> = dyn Fn(&Engines<'_>, &Value) -> Option<Value> + 'a;

    /// Engines that say what a case has them say. They keep what they were asked, with how many tasks the disk was told of
    /// in between, and how often somebody rested before that.
    struct Engines<'a> {
        runs: Cell<Option<EngineGeneration>>,
        says: &'a Says<'a>,
        asked: RefCell<Vec<(EngineGeneration, String)>>,
        rests: Cell<usize>,
        /// What the disk has, and whether it takes more.
        disk: RefCell<Vec<u8>>,
        is_full: Cell<bool>,
        /// Everything is to end.
        is_over: Cell<bool>,
        /// What one says is heard although nobody waits for it any more: it came with the last look at that.
        is_late: Cell<bool>,
    }

    impl<'a> Engines<'a> {
        fn new(runs: Option<EngineGeneration>, says: &'a Says<'a>) -> Self {
            let (runs, asked, disk) = (Cell::new(runs), RefCell::default(), RefCell::default());
            let (rests, is_full, is_over) = (Cell::default(), Cell::default(), Cell::default());
            Self { runs, says, asked, rests, disk, is_full, is_over, is_late: Cell::default() }
        }

        /// What they were asked since the last look, each with the engine.
        fn asked(&self) -> Vec<(EngineGeneration, String)> {
            self.asked.take()
        }
    }

    impl ConnectorEngines for Engines<'_> {
        fn running(&self) -> Option<EngineGeneration> {
            self.runs.get()
        }

        fn ask(
            &self,
            generation: EngineGeneration,
            question: &ConnectorQuestion,
            is_wanted: &dyn Fn() -> bool,
        ) -> ConnectorAnswer {
            if self.runs.get() != Some(generation) {
                return ConnectorAnswer::NotSent;
            }
            let question = serde_json::to_value(question).unwrap();
            self.asked.borrow_mut().push((generation, question["op"].as_str().unwrap().to_owned()));
            let said = (self.says)(self, &question).filter(|_| self.is_late.get() || is_wanted());
            said.map_or(ConnectorAnswer::Unknown, |said| ConnectorAnswer::Done(JsonDocument::of(&said)))
        }

        fn open_folder_of(&self, _: &SessionId) -> Option<(EngineGeneration, Result<String, EngineReadError>)> {
            let runs = self.runs.get().unwrap_or(NEXT);
            self.runs.set(Some(runs));
            Some((runs, Ok(String::from("/work"))))
        }

        fn rest(&self, _: Duration) -> bool {
            self.rests.set(self.rests.get() + 1);
            !self.is_over.get()
        }

        fn kept_ends(&self) -> Option<Vec<u8>> {
            Some(self.disk.borrow().clone())
        }

        fn keep_ends(&self, ends: &[u8]) -> bool {
            let tasks = serde_json::from_slice::<Value>(ends).unwrap()["tasks"].as_array().unwrap().len();
            self.asked.borrow_mut().push((self.runs.get().unwrap_or(FIRST), format!("keep {tasks}")));
            if !self.is_full.get() {
                ends.clone_into(&mut self.disk.borrow_mut());
            }
            !self.is_full.get()
        }
    }

    fn chat() -> SessionId {
        SessionId::new("ses_1").unwrap()
    }

    /// The one task of the chat as an engine tells it.
    fn task(transport: &str) -> Value {
        json!({
            "owner": { "serverKey": "k", "taskId": "t", "sessionID": "ses_1", "messageID": "msg_1", "toolCallID": "c1" },
            "status": "working", "transport": transport, "cancelRequested": false, "revision": 0,
            "presentation": { "title": "count", "serverName": "standin" },
        })
    }

    fn told(task: Value) -> ConnectorTask {
        serde_json::from_value(task).unwrap()
    }

    const fn nothing() {}

    /// Red where an engine that was asked counts as one that said: the tasks of a chat whose question failed once would never
    /// be shown while it runs. One that goes while it is asked leaves the question to the next one.
    #[test]
    fn a_chat_is_asked_for_again_where_its_engine_did_not_say_and_at_once_where_another_runs() {
        let says = |engines: &Engines<'_>, _: &Value| {
            if engines.asked.borrow().len() == 2 {
                // This one goes while it is asked, and what it still says is nothing to anybody.
                engines.runs.set(Some(NEXT));
            }
            (engines.asked.borrow().len() > 1).then(|| json!([task("connected")]))
        };
        let (work, engines) = (ConnectorWork::default(), Engines::new(Some(FIRST), &says));
        let list = |engine| Some(TaskErrand::List { engine, chat: chat() });
        let due = |now| work.tasks_of(&chat(), engines.running(), now).1;
        let start = Instant::now();
        assert_eq!([(); 2].map(|()| due(start)), [list(FIRST), None], "somebody goes for it");
        assert!(work.go(&list(FIRST).unwrap(), &engines, &nothing).is_empty());
        assert_eq!(due(start), None, "not with every frame");
        let late = Instant::now() + ASKED_AGAIN;
        assert_eq!(due(late), list(FIRST));
        assert!(work.go(&list(FIRST).unwrap(), &engines, &nothing).is_empty());
        assert_eq!([(); 2].map(|()| due(late)), [list(NEXT), None]);
        let is_news = Cell::new(0);
        assert!(work.go(&list(NEXT).unwrap(), &engines, &|| is_news.set(is_news.get() + 1)).is_empty());
        let (tasks, due) = work.tasks_of(&chat(), Some(NEXT), late + ASKED_AGAIN);
        assert_eq!((tasks.len(), due, is_news.get()), (1, None, 1), "it said which there are");
        let asked = engines.asked().into_iter().map(|(engine, _)| engine).collect::<Vec<_>>();
        assert_eq!(asked, [FIRST, FIRST, NEXT]);
    }

    /// The next engine runs by the time this one says what it has, and nobody was told of that yet. Red where a list is taken
    /// for what it says of itself: a task the next one does not have would be on the page for good.
    #[test]
    fn a_list_that_comes_as_the_next_engine_runs_counts_no_more() {
        let says = |engines: &Engines<'_>, _: &Value| {
            engines.runs.set(Some(NEXT));
            Some(json!([task("connected")]))
        };
        let (work, engines) = (ConnectorWork::default(), Engines::new(Some(FIRST), &says));
        engines.is_late.set(true);
        let list = TaskErrand::List { engine: FIRST, chat: chat() };
        assert!(work.go(&list, &engines, &|| panic!("nothing of that is news")).is_empty());
        assert!(work.tasks_of(&chat(), Some(NEXT), Instant::now()).0.is_empty());
    }

    /// Its engine is lost while it is asked to end the task. The wish goes on to the next one, which has the task only after
    /// a while. Red where whoever goes keeps what is due to itself: nobody would ask the next one.
    #[test]
    fn what_the_user_wants_ended_is_ended_by_the_engine_that_comes_after_the_one_it_was_asked_of() {
        let says = |engines: &Engines<'_>, question: &Value| match question["op"].as_str().unwrap() {
            "tasks.list" => Some(if engines.rests.get() < 3 { json!([]) } else { json!([task("connected")]) }),
            _ if engines.running() == Some(FIRST) => {
                engines.runs.set(None);
                Some(json!(null))
            }
            _ => Some(json!(null)),
        };
        let (work, engines) = (ConnectorWork::default(), Engines::new(Some(FIRST), &says));
        work.told(FIRST, String::from("/work"), told(task("connected")), Some(FIRST));
        let (is_news, due) = work.end("k/t", Some(FIRST));
        assert!(is_news && !work.end("k/t", Some(FIRST)).0, "that is known");
        let end = |due: &[TaskErrand]| match due {
            [TaskErrand::End { step, .. }] => step.clone(),
            due => panic!("one thing is due: {due:?}"),
        };
        let first = due.unwrap();
        let next = work.go(&first, &engines, &nothing);
        assert_eq!(end(&next), EndStep::TakeUp { session: String::from("ses_1") });
        assert!(work.follow(None, Instant::now()).is_empty(), "nobody else is to go for it");
        assert!(work.go(&next[0], &engines, &nothing).is_empty(), "what it has is from the one before");
        let (_, last) = work.told(NEXT, String::from("/work"), back(), Some(NEXT));
        assert_eq!(end(&last), EndStep::Tell { engine: NEXT, owner: told(task("connected")).owner });
        assert!(work.go(&last[0], &engines, &nothing).is_empty());
        let ended = work.tasks_of(&chat(), Some(NEXT), Instant::now()).0.remove(0);
        assert_eq!((ended.cancel_requested, ended.end), (true, TaskEnd::Settled));
        let (keep, cancel, list) = ((FIRST, "keep 1"), (FIRST, "tasks.cancel"), (NEXT, "tasks.list"));
        let asked = engines.asked();
        let asked: Vec<_> = asked.iter().map(|(engine, op)| (*engine, op.as_str())).collect();
        let all = [keep, cancel, list, list, list, (NEXT, "tasks.cancel"), (NEXT, "keep 0")];
        assert_eq!(asked, all, "asked again after 1 look and 2 more");
    }

    /// The process ends while the engine tells the connector. Red without the disk, or where that hears of it after the
    /// engine: the next process knows of no wish, and the task goes on. Red where that one takes the wish for a new one:
    /// the connector is told twice.
    #[test]
    fn a_wish_outlives_its_process_and_the_next_one_hears_how_far_the_task_is_before_it_tells_again() {
        let says =
            |_: &Engines<'_>, question: &Value| (question["op"] == "tasks.list").then(|| json!([task("connected")]));
        for status in ["working", "cancelled"] {
            let (work, engines) = (ConnectorWork::default(), Engines::new(Some(FIRST), &says));
            work.told(FIRST, String::from("/work"), told(task("connected")), Some(FIRST));
            let due = work.end("k/t", Some(FIRST)).1.unwrap();
            work.go(&due, &engines, &nothing);
            let asked = engines.asked().into_iter().map(|(_, op)| op).collect::<Vec<_>>();
            assert_eq!(asked, ["keep 1", "tasks.cancel"], "{status}");

            // The next one. Its engines count from the start again.
            let work = ConnectorWork::default();
            assert!(work.follow(None, Instant::now()).is_empty(), "{status}: no engine is started for it");
            let take_up =
                TaskErrand::End { id: String::from("k/t"), step: EndStep::TakeUp { session: String::from("ses_1") } };
            for errand in [TaskErrand::Keep, take_up] {
                let due = work.follow(Some(FIRST), Instant::now());
                assert_eq!(due, [errand], "{status}");
                assert!(work.follow(Some(FIRST), Instant::now()).is_empty(), "{status}: somebody goes for it");
                assert!(work.go(&due[0], &engines, &nothing).is_empty(), "{status}");
            }
            let end = || work.tasks_of(&chat(), None, Instant::now()).0.remove(0).end;
            assert_eq!(end(), TaskEnd::Wanted, "{status}: the user sees that");
            let mut seen = task("connected");
            (seen["status"], seen["revision"]) = (json!(status), json!(1));
            let (_, due) = work.told(FIRST, String::from("/work"), told(seen), Some(FIRST));
            assert_eq!(due.len(), usize::from(status == "working"), "{status}: {due:?}");
            for errand in due.into_iter().chain(work.follow(Some(FIRST), Instant::now())) {
                work.go(&errand, &engines, &nothing);
            }
            let asked = engines.asked().into_iter().map(|(_, op)| op).collect::<Vec<_>>();
            let (once_more, done) = (["tasks.list", "tasks.cancel"], ["tasks.list", "keep 0"]);
            assert_eq!(asked, if status == "working" { once_more } else { done }, "{status}");
        }
    }

    /// Red where a disk that takes nothing holds the wish up, or where nobody tells it again: a wish that is done with would
    /// come back with the next process.
    #[test]
    fn a_disk_that_takes_nothing_holds_no_wish_up_and_hears_of_it_again_after_a_while() {
        let (work, engines) = (ConnectorWork::default(), Engines::new(Some(FIRST), &|_, _| None));
        engines.is_full.set(true);
        work.told(FIRST, String::from("/work"), told(task("connected")), Some(FIRST));
        let due = work.end("k/t", Some(FIRST)).1.unwrap();
        work.go(&due, &engines, &nothing);
        let asked = engines.asked().into_iter().map(|(_, op)| op).collect::<Vec<_>>();
        assert_eq!(asked[..2], ["keep 1", "tasks.cancel"]);
        let is_kept = |due: Vec<TaskErrand>| due.contains(&TaskErrand::Keep);
        assert!(!is_kept(work.follow(Some(FIRST), Instant::now())), "not with every look");
        let late = Instant::now() + ASKED_AGAIN;
        for _ in 0..2 {
            assert!(is_kept(work.follow(Some(FIRST), late)) && !is_kept(work.follow(Some(FIRST), late)));
            assert!(!work.nobody_goes(TaskErrand::Keep), "the user hears nothing of it");
        }
        engines.is_full.set(false);
        assert!(is_kept(work.follow(Some(FIRST), late)) && work.go(&TaskErrand::Keep, &engines, &nothing).is_empty());
        assert!(!engines.disk.borrow().is_empty() && !is_kept(work.follow(Some(FIRST), late + ASKED_AGAIN)));
    }

    /// A connector is called for its task again and again. Red without a rest that can be ended: whoever goes would be at it
    /// for as many looks as are left when the application ends, or once the task came back.
    #[test]
    fn whoever_waits_for_a_connector_comes_back_when_everything_ends_and_when_its_task_is_back() {
        for is_the_end in [true, false] {
            let work = ConnectorWork::default();
            let says = |engines: &Engines<'_>, _: &Value| {
                match (engines.asked.borrow().len(), is_the_end) {
                    (2, true) => engines.is_over.set(true),
                    (2, false) => drop(work.told(FIRST, String::from("/work"), back(), Some(FIRST))),
                    _ => {}
                }
                None
            };
            let engines = Engines::new(Some(FIRST), &says);
            let (_, due) = work.told(FIRST, String::from("/work"), told(task("reconnecting")), Some(FIRST));
            let [errand @ TaskErrand::Reach { .. }] = &*due else { panic!("its connector is to be called: {due:?}") };
            assert!(work.go(errand, &engines, &nothing).is_empty());
            let rests = engines.rests.get();
            assert_eq!((engines.asked().len(), rests), (2, if is_the_end { 2 } else { 1 }), "{is_the_end}");
        }
    }

    /// Whoever calls a connector comes back without it, or not at all. Red where that was its turn: the task would stand
    /// still for as long as the engine runs, also once the connector could be had.
    #[test]
    fn a_connector_that_did_not_come_is_called_again_after_a_while() {
        for breaks_off in [false, true] {
            let (work, engines) = (ConnectorWork::default(), Engines::new(Some(FIRST), &|_, _| None));
            let calls = |now: Instant| -> Vec<TaskErrand> {
                let due = work.follow(Some(FIRST), now).into_iter();
                due.filter(|due| matches!(due, TaskErrand::Reach { .. })).collect()
            };
            let due = work.told(FIRST, String::from("/work"), told(task("reconnecting")), Some(FIRST)).1;
            for errand in &due {
                if breaks_off {
                    assert!(!work.broke_off(errand.clone()), "the user hears nothing of it");
                } else {
                    assert!(work.go(errand, &engines, &nothing).is_empty());
                }
            }
            assert!(calls(Instant::now()).is_empty(), "{breaks_off}: not with every look");
            let late = Instant::now() + ASKED_AGAIN;
            assert_eq!((due.len(), calls(late), calls(late)), (1, due, Vec::new()), "{breaks_off}");
        }
    }

    /// The same task, whose connector is there again.
    fn back() -> ConnectorTask {
        ConnectorTask { connection: TaskConnection::Connected, revision: 1, ..told(task("connected")) }
    }

    /// Whoever went broke off. Red where only a refusal is told: the user would wait for good for the end of a task nobody
    /// is at, and could not ask for it again.
    #[test]
    fn an_errand_nobody_came_back_from_leaves_nothing_that_waits_for_it() {
        let work = ConnectorWork::default();
        work.told(FIRST, String::from("/work"), told(task("connected")), Some(FIRST));
        let end = || work.tasks_of(&chat(), None, Instant::now()).0.remove(0).end;
        for _ in 0..2 {
            let (is_news, due) = work.end("k/t", Some(FIRST));
            assert_eq!((is_news, end()), (true, TaskEnd::Wanted));
            assert!(work.broke_off(due.unwrap()) && end() == TaskEnd::Failed, "the user hears it");
        }
        let start = Instant::now();
        let due = |now| work.tasks_of(&chat(), Some(FIRST), now).1;
        let list = due(start).unwrap();
        assert!(!work.broke_off(list.clone()));
        assert_eq!((due(start), due(Instant::now() + ASKED_AGAIN)), (None, Some(list)));
    }

    /// What a new engine says of the icons counts once it was asked for long enough. Red where nothing and no answer are the
    /// same: an engine that says nothing would never be asked again for them.
    #[test]
    fn a_connector_without_icons_is_told_from_an_engine_that_does_not_say() {
        let icons = |says: &Says<'_>| {
            let engines = Engines::new(Some(FIRST), says);
            let work = ConnectorWork::default();
            let icons = work.icons::<Value>(FIRST, (String::from("/work"), "standin"), &engines);
            (icons.map(|icons| icons.len()), engines.asked().len())
        };
        assert_eq!(icons(&|_, _| None), (None, 5));
        assert_eq!(icons(&|_, _| Some(json!({}))), (Some(0), 5));
        let says = |engines: &Engines<'_>, _: &Value| {
            Some(if engines.rests.get() < 1 { json!({}) } else { json!({ "chart": [] }) })
        };
        assert_eq!(icons(&says), (Some(1), 2));
    }

    /// The window of a page nobody looks at.
    struct NoWindow;

    impl ViewWindow for NoWindow {
        fn greeting(&self) -> String {
            String::from("{\"greeted\":true}")
        }

        fn is_ready(&self) {}

        fn takes(&self, _: Option<u32>, _: Option<u32>) {}
    }

    /// Red where the tool is called before its connector said who may, or although it did not say it.
    #[test]
    fn a_page_has_a_tool_called_only_once_its_connector_said_that_views_may() {
        let calls = |may: Option<Value>| {
            let of = |of: &str| of.to_owned();
            let owner = ViewOwner { server_key: of("k"), session: of("ses_1"), call: of("call_1") };
            let place = ViewPlace { directory: of("/work"), owner, view_id: of("ses_1/call_1") };
            let asked = RefCell::new(Vec::new());
            let asks = |question: &ConnectorQuestion| {
                let question = serde_json::to_value(question).unwrap();
                let op = question["op"].as_str().unwrap();
                asked.borrow_mut().push(op.to_owned());
                let said = if op == "apps.toolVisibility" { may.clone() } else { Some(json!({ "done": true })) };
                said.map(|said| JsonDocument::of(&said))
            };
            let answer = place.answer(ViewAsk::Call { name: of("draw"), args: of("{}") }, &NoWindow, asks);
            (answer, asked.into_inner().join(" "))
        };
        let whom = || String::from("apps.toolVisibility");
        assert_eq!(calls(Some(json!(["model"]))), (Err(ViewRefusal::NotForViews), whom()));
        assert_eq!(calls(None), (Err(ViewRefusal::Failed), whom()), "nobody said it");
        for may in [json!(["model", "app"]), json!(null)] {
            let called = (Ok(String::from("{\"done\":true}")), format!("{} apps.callTool", whom()));
            assert_eq!(calls(Some(may.clone())), called, "{may}");
        }
    }
}
