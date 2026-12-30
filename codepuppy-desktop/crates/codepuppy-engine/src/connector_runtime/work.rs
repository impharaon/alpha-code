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

use super::{ConnectorQuestion, ConnectorTask, EndStep, KnownEngine, LOOKS, TaskBook, TaskErrand, ViewOwner};
use crate::connection::EngineReadError;
use crate::sidecar_wire::JsonDocument;

/// What a connector is asked for when it only has to run. It has nothing by this name, and says so.
/// The engine starts a waiting one for a call or a read alone: it answers for its lists itself, and the list that does
/// start it (`MCP.resources`) is only the assistant's to ask for. One that offers no resources is sent nothing.
const NOTHING_OF_IT: &str = "codepuppy://nothing";

/// Whoever has the engines and the threads, for who goes and asks.
pub trait ConnectorEngines {
    /// The engine that runs.
    fn running(&self) -> Option<EngineGeneration>;
    /// What the engine of `generation` answers, for as long as `is_wanted`. `None` where it did not do it, whyever; none is
    /// started in its place.
    fn ask(
        &self,
        generation: EngineGeneration,
        question: &ConnectorQuestion,
        is_wanted: &dyn Fn() -> bool,
    ) -> Option<JsonDocument>;
    /// Has an engine open the folder of `chat`, one that is started for it if none runs. `None` where none could be asked.
    fn open_folder_of(&self, chat: &SessionId) -> Option<(EngineGeneration, Result<String, EngineReadError>)>;
    /// Waits for `time` before it is tried again. `false`, and at once, when everything is to end.
    fn rest(&self, time: Duration) -> bool;
}

/// What the engine of `generation` answers for as long as it runs.
fn ask_running(
    engines: &dyn ConnectorEngines,
    generation: EngineGeneration,
    question: &ConnectorQuestion,
) -> Option<JsonDocument> {
    engines.ask(generation, question, &|| engines.running() == Some(generation))
}

/// What is asked of the engines about their connectors, and what they said of the tasks.
#[derive(Default)]
pub struct ConnectorWork {
    engine: Mutex<KnownEngine>,
    tasks: Mutex<TaskBook>,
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
        self.tasks().due(runs)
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
        let (id, server_key) = (task.owner.id(), task.owner.server_key.clone());
        let mut tasks = self.tasks();
        let reaches = tasks.reaches(generation, &task);
        let is_news = tasks.put(generation, task);
        let mut due: Vec<_> = tasks.end_errand(&id, runs).into_iter().collect();
        if reaches {
            due.push(TaskErrand::Reach { engine: generation, directory, server_key, id });
        }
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
            // It had its turn.
            TaskErrand::Reach { .. } => {}
            errand @ TaskErrand::End { .. } => return self.tasks().nobody_goes(errand),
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
                Vec::new()
            }
            TaskErrand::End { id, step } => {
                let mut due = self.end_now(id, step, engines, is_news);
                is_news();
                // Its connector may have come back meanwhile.
                let runs = engines.running();
                due.extend(self.tasks().end_errand(id, runs));
                due
            }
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
        let listed = ask_running(engines, generation, &question)?.read_as::<Vec<ConnectorTask>>()?;
        let mut due = Vec::new();
        for task in listed {
            let (id, runs) = (task.owner.id(), engines.running());
            let is_new = self.tasks().put(generation, task);
            if is_new {
                is_news();
            }
            due.extend(self.tasks().end_errand(&id, runs));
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
        let due = RefCell::default();
        match step {
            EndStep::Tell { engine, owner } => {
                let question = ConnectorQuestion::CancelTask { owner: owner.clone() };
                let is_told = ask_running(engines, *engine, &question).is_some();
                self.tasks().end_answered(id, is_told);
            }
            EndStep::TakeUp { session } => {
                let chat = SessionId::new(session.clone()).ok();
                let answered = chat.and_then(|chat| self.take_up(id, &chat, engines, is_news, &due));
                if answered.is_none() {
                    // It may take a moment until anybody knows that the engine is lost: at once it would be asked again.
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
            let icons = ask_running(engines, generation, &question)?.read_as::<BTreeMap<String, T>>()?;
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

    /// Engines that say what a case has them say. They keep what they were asked, and how often somebody rested before that.
    struct Engines<'a> {
        runs: Cell<Option<EngineGeneration>>,
        says: &'a Says<'a>,
        asked: RefCell<Vec<(EngineGeneration, String)>>,
        rests: Cell<usize>,
        /// Everything is to end.
        is_over: Cell<bool>,
    }

    impl<'a> Engines<'a> {
        fn new(runs: Option<EngineGeneration>, says: &'a Says<'a>) -> Self {
            let (runs, asked) = (Cell::new(runs), RefCell::default());
            Self { runs, says, asked, rests: Cell::default(), is_over: Cell::default() }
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
        ) -> Option<JsonDocument> {
            let question = serde_json::to_value(question).unwrap();
            self.asked.borrow_mut().push((generation, question["op"].as_str().unwrap().to_owned()));
            let said = (self.says)(self, &question);
            said.filter(|_| is_wanted()).map(|said| JsonDocument::of(&said))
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
        let last = work.go(&next[0], &engines, &nothing);
        assert_eq!(end(&last), EndStep::Tell { engine: NEXT, owner: told(task("connected")).owner });
        assert!(work.go(&last[0], &engines, &nothing).is_empty());
        let ended = work.tasks_of(&chat(), Some(NEXT), Instant::now()).0.remove(0);
        assert_eq!((ended.cancel_requested, ended.end), (true, TaskEnd::Settled));
        let (cancel, list) = ((FIRST, "tasks.cancel"), (NEXT, "tasks.list"));
        let asked = engines.asked();
        let asked: Vec<_> = asked.iter().map(|(engine, op)| (*engine, op.as_str())).collect();
        assert_eq!(asked, [cancel, list, list, list, (NEXT, "tasks.cancel")], "asked again after 1 look and 2 more");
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
