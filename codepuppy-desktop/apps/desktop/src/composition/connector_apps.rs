//! What the connectors do beside the calls of the assistant, asked of the engine: the views they have for the results
//! of their tools, what these ask for, and the tasks they go on with.
//!
//! What a view may ask is for `codepuppy-permissions`, which are open, how far each is and what it hears for
//! `codepuppy-preview`, which tasks there are and when the engine is asked again for `codepuppy-engine`, and the sealed
//! page of a view for the platform. Here they meet. Every question to the engine waits on a thread of its own: one may be
//! about a tool the user is asked about first.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Instant;

use codepuppy_contracts::entities::{CanonicalDirectory, EngineGeneration, McpAppViewId, SessionId};
use codepuppy_engine::connection::{EngineConnectionHandle, ViewedCall};
use codepuppy_engine::connector_runtime::{
    AskedConnector, ConnectorNews, ConnectorQuestion, ConnectorTask, EndStep, KnownEngine, LOOKS, TaskBook,
    ViewDocument, ViewOwner,
};
use codepuppy_engine::sidecar_wire::JsonDocument;
use codepuppy_permissions::connector_view::{ViewAsk, ViewMessage, ViewRefusal, is_for_views};
use codepuppy_platform::crypto::decode_base64;
use codepuppy_platform::proxy::EgressDialer;
use codepuppy_platform::web_surface::{McpAppBinding, PreviewSurfaces};
use codepuppy_platform::{ManagedWebSurfaceCarrier, PlatformWebSurfaceBackend, WebSurfaceError, WebSurfaceHandle};
use codepuppy_preview::{
    ConnectorIcon, ConnectorView, EndedView, GivenIcons, IconBook, NativeTarget, Opening, Picture, ShownView, Snapshot,
    Speaker, VIEW_FAREWELL, ViewBook, ViewContents, ViewFailure, ViewSource, call_of_view,
};

use super::engine::{EngineDemand, LazyEngine};
use crate::application::ConnectorAppsPort;
use crate::runtime::lock;

/// What a connector is asked for when it only has to run. It has nothing by this name, and says so.
/// The engine starts a waiting one for a call or a read alone: it answers for its lists itself, and the list that does
/// start it (`MCP.resources`) is only the assistant's to ask for. One that offers no resources is sent nothing.
const NOTHING_OF_IT: &str = "codepuppy://nothing";

/// See the module documentation.
pub(super) struct ConnectorApps {
    engine: Arc<LazyEngine>,
    carrier: Arc<ManagedWebSurfaceCarrier<PlatformWebSurfaceBackend>>,
    surfaces: Arc<PreviewSurfaces<PlatformWebSurfaceBackend>>,
    /// How the pages reach the addresses their connector declared.
    dialer: Arc<dyn EgressDialer>,
    state: Mutex<State>,
    wake: OnceLock<Box<dyn Fn() + Send + Sync>>,
    has_news: AtomicBool,
}

#[derive(Default)]
struct State {
    engine: KnownEngine,
    tasks: TaskBook,
    icons: IconBook,
    views: ViewBook<McpAppBinding, Arc<AskedConnector>>,
}

impl ConnectorApps {
    pub fn new(
        engine: Arc<LazyEngine>,
        carrier: Arc<ManagedWebSurfaceCarrier<PlatformWebSurfaceBackend>>,
        surfaces: Arc<PreviewSurfaces<PlatformWebSurfaceBackend>>,
        dialer: Arc<dyn EgressDialer>,
    ) -> Arc<Self> {
        let (state, wake) = (Mutex::default(), OnceLock::new());
        Arc::new(Self { engine, carrier, surfaces, dialer, state, wake, has_news: AtomicBool::new(false) })
    }

    fn is_news(&self) {
        self.has_news.store(true, Ordering::Release);
        if let Some(wake) = self.wake.get() {
            wake();
        }
    }

    /// Does `work` beside whoever asked. Without a thread for it nothing is done, and the user can ask again.
    fn beside(self: &Arc<Self>, name: &str, work: impl FnOnce(&Arc<Self>) + Send + 'static) -> bool {
        let apps = Arc::clone(self);
        thread::Builder::new().name(format!("codepuppy-connector-{name}")).spawn(move || work(&apps)).is_ok()
    }

    /// What the engine of `generation` answers, for as long as `is_wanted`; the question on its way is for `begins`.
    /// `None` where it did not do it, whyever.
    fn ask(
        &self,
        generation: EngineGeneration,
        question: &ConnectorQuestion,
        begins: impl FnOnce(&Arc<AskedConnector>),
        is_wanted: impl Fn() -> bool,
    ) -> Option<JsonDocument> {
        let demand = EngineDemand::user("conversation.connector");
        let answer = self.engine.on_connection_of(generation, demand, |engine| {
            let asked = Arc::new(engine.ask_connectors(question).ok()?);
            begins(&asked);
            while is_wanted() {
                if let Some(answer) = asked.wait(LOOKS) {
                    return answer.ok();
                }
            }
            asked.give_up();
            None
        });
        answer.flatten()
    }

    /// [`Self::ask`] for as long as that engine runs.
    fn ask_running(&self, generation: EngineGeneration, question: &ConnectorQuestion) -> Option<JsonDocument> {
        self.ask(generation, question, |_| {}, || self.engine.running_generation() == Some(generation))
    }

    /// What `asks` brings, asked again as [`KnownEngine::asks`] says as long as that is nothing and `is_wanted`.
    fn patiently<T>(
        &self,
        generation: EngineGeneration,
        is_wanted: impl Fn() -> bool,
        asks: impl Fn() -> Option<T>,
    ) -> Option<T> {
        for asked in 0.. {
            let looks = lock(&self.state).engine.asks(generation, asked, Instant::now())?;
            for _ in 0..looks {
                thread::sleep(LOOKS);
                if !is_wanted() {
                    return None;
                }
            }
            if let Some(answer) = asks() {
                return Some(answer);
            }
        }
        None
    }

    // ── the views ────────────────────────────────────────────────────────────────────────────

    /// [`Self::ask`] for `opening`, which takes its question back when it ends.
    fn ask_for(&self, opening: &Opening, of: &ViewSource, asks: &ConnectorQuestion) -> Option<JsonDocument> {
        let begins = |asked: &Arc<AskedConnector>| lock(&self.state).views.asks(opening, Arc::clone(asked));
        let answer = self.ask(of.generation, asks, begins, || lock(&self.state).views.is_wanted(opening));
        lock(&self.state).views.is_answered(opening);
        answer
    }

    /// Fetches the page of `opening` from its connector, with what the chat keeps of its call. An engine is started for
    /// it if none runs.
    fn open(&self, opening: &Opening) {
        let document = self.fetch(opening);
        if lock(&self.state).views.came(opening, document) {
            self.is_news();
        }
    }

    fn fetch(&self, opening: &Opening) -> Result<(ViewContents, ViewSource, McpAppBinding), ViewFailure> {
        let view = &opening.view;
        let (session, call) = call_of_view(view).ok_or(ViewFailure::NotOfTheChat)?;
        let demand = EngineDemand::user("conversation.connector");
        let kept = self
            .engine
            .on_connection(demand, |engine| (engine.identity().key.generation, engine.viewed_call(&session, call)));
        let Some((generation, Ok(kept))) = kept else { return Err(ViewFailure::Disconnected) };
        let ViewedCall { directory, view: named, input, result } = kept.ok_or(ViewFailure::NotOfTheChat)?;
        lock(&self.state).views.is_called(opening, &named.resource_uri);
        self.is_news();
        let of = ViewSource { generation, directory: directory.clone(), server_key: named.server_key.clone() };
        let asks = ConnectorQuestion::View { directory, server_key: named.server_key, uri: named.resource_uri.clone() };
        let is_wanted = || lock(&self.state).views.is_wanted(opening);
        let document = self.patiently(generation, is_wanted, || self.ask_for(opening, &of, &asks));
        let document = document.ok_or(ViewFailure::Disconnected)?;
        // Nothing: it cannot be reached, or has no view by that name any more.
        let document = document.read_as::<Option<ViewDocument>>().ok_or(ViewFailure::NoView)?;
        let document = document.ok_or(ViewFailure::Disconnected)?;
        let contents = ViewContents {
            title: document.title.unwrap_or(named.resource_uri),
            input: input.map(|input| input.to_json_text()),
            result: result.map(|result| result.to_json_text()),
        };
        let page = Arc::from(document.html.into_bytes());
        let (connect, resource) = (document.origins.connect, document.origins.resource);
        let page = McpAppBinding::start(view.clone(), page, connect, resource, Arc::clone(&self.dialer));
        Ok((contents, of, page.map_err(|_| ViewFailure::NoView)?))
    }

    /// `ended` hear that they do, and nothing they asked for goes on.
    fn say_farewell(&self, ended: Vec<EndedView<Arc<AskedConnector>>>) {
        for EndedView { view, asked } in ended {
            asked.iter().for_each(|asked| asked.give_up());
            if let Some(surface) = self.surfaces.surface_of(&view) {
                self.carrier.send_app_message(surface, VIEW_FAREWELL).ok();
            }
        }
    }

    /// The views `ended` by themselves, which their windows are still on.
    fn are_gone(&self, ended: Vec<EndedView<Arc<AskedConnector>>>) {
        if !ended.is_empty() {
            self.say_farewell(ended);
            self.is_news();
        }
    }

    /// Brings the views to `panes`: each in the room it takes there, and none that is not open.
    pub fn follow_panes(&self, panes: &Snapshot) -> Vec<(codepuppy_contracts::entities::WindowId, WebSurfaceError)> {
        let mut panes = panes.clone();
        let mut shown = Vec::new();
        for pane in &mut panes.panes {
            let Some(placed) = &mut pane.native.placement else { continue };
            let NativeTarget::McpApp { view_id } = &placed.target else { continue };
            match lock(&self.state).views.place(view_id, placed.bounds) {
                Some(bounds) => {
                    placed.bounds = bounds;
                    shown.push((pane.window, view_id.clone()));
                }
                None => pane.native.placement = None,
            }
        }
        let page = |view: &McpAppViewId| lock(&self.state).views.take_page(view);
        let failed = self.surfaces.follow_panes(&panes, page);
        for (window, view) in shown {
            let why = failed.iter().find(|(of, _)| *of == window).map(|(_, why)| match why {
                // It was drawn and its account ended.
                WebSurfaceError::InvalidMcpBinding => ViewFailure::Disconnected,
                WebSurfaceError::Unavailable(_) => ViewFailure::NotDrawn,
                _ => ViewFailure::NoView,
            });
            let surface = self.surfaces.surface_of(&view);
            let refused =
                surface.and_then(|surface| self.carrier.policy(surface)).map(|policy| policy.rejected_origins);
            if lock(&self.state).views.is_drawn(&view, why, refused.is_some_and(|refused| refused > 0)) {
                self.has_news.store(true, Ordering::Release);
            }
        }
        failed
    }

    /// The page in `surface` sent `message`. It sends the next one after this is done.
    pub fn hears(self: &Arc<Self>, surface: WebSurfaceHandle, message: &str) {
        let message = message.to_owned();
        self.beside("view", move |apps| {
            if apps.carrier.accept_app_message(surface).is_err() {
                return;
            }
            if let Some(view) = apps.surfaces.app_in(surface)
                && let Some(message) = ViewMessage::read(&message)
            {
                let answer = message.ask.clone().and_then(|ask| apps.does(&view, surface, ask));
                if let Some(answer) = message.answer(answer.as_deref().map_err(|refusal| *refusal)) {
                    apps.carrier.send_app_message(surface, &answer).ok();
                }
            }
            apps.carrier.return_app_credit(surface).ok();
        });
    }

    /// Does what the page of `view` asks for. The answer is JSON.
    fn does(&self, view: &McpAppViewId, surface: WebSurfaceHandle, ask: ViewAsk) -> Result<String, ViewRefusal> {
        let nothing = || Ok(String::from("{}"));
        let speaker = lock(&self.state).views.speaks(view).zip(call_of_view(view)).ok_or(ViewRefusal::Failed)?;
        let (Speaker { opening, of, is_dark, room }, (session, call)) = speaker;
        let asks = |question: &ConnectorQuestion| self.ask_for(&opening, &of, question).ok_or(ViewRefusal::Failed);
        let ViewSource { directory, server_key, .. } = of.clone();
        let session = session.as_str().to_owned();
        match ask {
            ViewAsk::Greet => Ok(ConnectorView::greeting(is_dark, room)),
            ViewAsk::Ping => nothing(),
            ViewAsk::Ready => {
                let told = lock(&self.state).views.is_ready(&opening);
                told.iter().for_each(|told| drop(self.carrier.send_app_message(surface, told)));
                nothing()
            }
            ViewAsk::Call { name, args } => {
                let whom = asks(&ConnectorQuestion::WhoMayCall {
                    directory: directory.clone(),
                    server_key: server_key.clone(),
                    name: name.clone(),
                })?;
                if !is_for_views(whom.read_as::<Option<Vec<String>>>().flatten().as_deref()) {
                    return Err(ViewRefusal::NotForViews);
                }
                let args = JsonDocument::from_json_text(&args).map_err(|_| ViewRefusal::BadParams)?;
                let owner = ViewOwner { server_key, session, call: call.to_owned() };
                asks(&ConnectorQuestion::Call { directory, owner, name, args }).map(|said| said.to_json_text())
            }
            ViewAsk::Read { uri } => {
                asks(&ConnectorQuestion::Read { directory, server_key, uri }).map(|read| read.to_json_text())
            }
            ViewAsk::Tell { context } => {
                let context = context.map(|context| JsonDocument::from_json_text(&context)).transpose();
                let context = context.map_err(|_| ViewRefusal::BadParams)?;
                let view_id = view.as_str().to_owned();
                asks(&ConnectorQuestion::TellAssistant { directory, session, view_id, context })?;
                nothing()
            }
            ViewAsk::Shrink { width, height } => {
                lock(&self.state).views.takes(&opening, width, height);
                self.is_news();
                nothing()
            }
        }
    }

    // ── the icons ────────────────────────────────────────────────────────────────────────────

    /// Asks the engine of `generation` for the icons of the tools of `connector` in `folder`. What was known of them stays
    /// where it has none now.
    fn look_for_icons(&self, generation: EngineGeneration, folder: &CanonicalDirectory, connector: &str) {
        let runs = || self.engine.running_generation() == Some(generation);
        let demand = EngineDemand::user("conversation.connector");
        let named = |engine: &EngineConnectionHandle| engine.directories().to_engine(folder).ok();
        let Some(directory) = self.engine.on_connection_of(generation, demand, named).flatten() else { return };
        let question = ConnectorQuestion::Icons { directory, server: connector.to_owned() };
        let given = self.patiently(generation, runs, || {
            let given = self.ask_running(generation, &question)?.read_as::<BTreeMap<String, GivenIcons>>()?;
            (!given.is_empty()).then_some(given)
        });
        let Some(given) = given else { return };
        let shown =
            given.into_iter().filter_map(|(tool, given)| Some((tool, ConnectorIcon::of(&given, decode_base64)?)));
        if lock(&self.state).icons.put(folder, connector, shown.collect()) {
            self.is_news();
        }
    }

    // ── the tasks ────────────────────────────────────────────────────────────────────────────

    /// Asks the engine of `generation` for the tasks of `chat`. Returns whether it said which those are.
    fn look_for_tasks(self: &Arc<Self>, generation: EngineGeneration, chat: &SessionId) -> bool {
        let question = ConnectorQuestion::Tasks { session: chat.as_str().to_owned() };
        let tasks = self.ask_running(generation, &question);
        let Some(tasks) = tasks.and_then(|tasks| tasks.read_as::<Vec<ConnectorTask>>()) else { return false };
        for task in tasks {
            self.is_told(generation, task);
        }
        true
    }

    /// The engine of `generation` has `task`, which the user may want ended.
    fn is_told(self: &Arc<Self>, generation: EngineGeneration, task: ConnectorTask) {
        let id = task.owner.id();
        if lock(&self.state).tasks.put(generation, task) {
            self.is_news();
        }
        self.ends(&id);
    }

    /// Does what is due for the task `id`, if the user wants it ended.
    fn ends(self: &Arc<Self>, id: &str) {
        let runs = self.engine.running_generation();
        let Some(step) = lock(&self.state).tasks.end_step(id, runs) else { return };
        let task = id.to_owned();
        let does = move |apps: &Arc<Self>| {
            match step {
                EndStep::Tell { engine, owner } => {
                    let is_told = apps.ask_running(engine, &ConnectorQuestion::CancelTask { owner }).is_some();
                    lock(&apps.state).tasks.end_answered(&task, is_told);
                }
                EndStep::TakeUp { session } => {
                    let answered = SessionId::new(session).ok().and_then(|chat| apps.takes_up(&task, &chat));
                    if answered.is_none() {
                        // It may take a moment until anybody knows that the engine is lost: at once it would be asked again.
                        thread::sleep(LOOKS);
                    }
                    lock(&apps.state).tasks.is_taken_up(&task, answered);
                }
            }
            apps.is_news();
            // Its connector may have come back meanwhile.
            apps.ends(&task);
        };
        if !self.beside("task", does) {
            lock(&self.state).tasks.end_failed(id);
        }
    }

    /// Has an engine take up the task `id` of `chat`, one that is started for it if none runs. Returns the engine that said
    /// whether it has it, and `None` where that was lost before or none could be asked.
    fn takes_up(self: &Arc<Self>, id: &str, chat: &SessionId) -> Option<EngineGeneration> {
        let demand = EngineDemand::user("conversation.connector");
        let open = |engine: &EngineConnectionHandle| (engine.identity().key.generation, engine.open_folder_of(chat));
        let (generation, opened) = self.engine.on_connection(demand, open)?;
        if let Err(error) = opened {
            return (!error.may_pass()).then_some(generation);
        }
        let is_known = || lock(&self.state).tasks.is_of(id, generation);
        let runs = || self.engine.running_generation() == Some(generation);
        let has_answered = Cell::new(false);
        let looks = || {
            has_answered.set(self.look_for_tasks(generation, chat));
            is_known().then_some(())
        };
        self.patiently(generation, || runs() && !is_known(), looks);
        // A new engine may have no tasks yet: what it said counts once it was asked for long enough.
        (is_known() || has_answered.get() && runs()).then_some(generation)
    }

    /// Has the connector of `task` run, which the engine of `generation` has open in `directory`.
    fn reach(self: &Arc<Self>, generation: EngineGeneration, directory: String, task: &ConnectorTask) {
        let (server_key, id) = (task.owner.server_key.clone(), task.owner.id());
        self.beside("task", move |apps| {
            let question = ConnectorQuestion::Read { directory, server_key, uri: String::from(NOTHING_OF_IT) };
            let waits =
                || apps.engine.running_generation() == Some(generation) && lock(&apps.state).tasks.is_out_of_reach(&id);
            let is_reached = || (!waits()).then_some(());
            apps.patiently(generation, waits, || {
                apps.ask(generation, &question, |_| {}, waits);
                is_reached()
            });
        });
    }
}

/// [`ConnectorApps`] as the host has it.
pub(super) struct SharedApps(pub Arc<ConnectorApps>);

impl ConnectorAppsPort for SharedApps {
    fn wakes(&self, wake: Box<dyn Fn() + Send + Sync>) {
        self.0.wake.set(wake).ok();
    }

    fn take_news(&self) -> bool {
        self.0.has_news.swap(false, Ordering::AcqRel)
    }

    fn told(&self, generation: EngineGeneration, news: ConnectorNews) {
        match news {
            ConnectorNews::TaskChanged { directory, task } => {
                self.0.is_told(generation, (*task).clone());
                if lock(&self.0.state).tasks.reaches(generation, &task) {
                    self.0.reach(generation, directory, &task);
                }
            }
            ConnectorNews::ServerClosed { directory, server_key } => {
                let ended = lock(&self.0.state).views.is_closed(generation, &directory, Some(&server_key));
                self.0.are_gone(ended);
            }
            ConnectorNews::LocationClosed { directory } => {
                let ended = lock(&self.0.state).views.is_closed(generation, &directory, None);
                self.0.are_gone(ended);
            }
        }
    }

    fn tasks_of(&self, chat: &SessionId) -> Vec<ConnectorTask> {
        let runs = self.0.engine.running_generation();
        let mut state = lock(&self.0.state);
        if let Some(generation) = state.tasks.reads(chat.as_str(), runs) {
            let chat = chat.clone();
            self.0.beside("tasks", move |apps| _ = apps.look_for_tasks(generation, &chat));
        }
        state.tasks.of(chat.as_str())
    }

    fn icon(&self, folder: &CanonicalDirectory, connector: &str, tool: &str, is_dark: bool) -> Option<Picture> {
        let runs = self.0.engine.running_generation();
        let (icon, asks) = lock(&self.0.state).icons.icon((folder, connector), tool, is_dark, runs);
        if let Some(generation) = asks {
            let (folder, connector) = (folder.clone(), connector.to_owned());
            self.0.beside("icons", move |apps| apps.look_for_icons(generation, &folder, &connector));
        }
        icon
    }

    fn end_task(&self, id: &str) {
        if lock(&self.0.state).tasks.end(id) {
            self.0.is_news();
            self.0.ends(id);
        }
    }

    fn show_views(&self, shown: &[ShownView]) {
        let runs = self.0.engine.running_generation();
        let (ended, tasks) = {
            let mut state = lock(&self.0.state);
            state.engine.is(runs, Instant::now());
            (state.views.engine_is(runs), state.tasks.left_behind(runs))
        };
        self.0.are_gone(ended);
        tasks.iter().for_each(|task| self.0.ends(task));
        let (opens, left) = lock(&self.0.state).views.shows(shown);
        self.0.say_farewell(left);
        for opening in opens {
            let opens = opening.clone();
            if !self.0.beside("view", move |apps| apps.open(&opens)) {
                lock(&self.0.state).views.came(&opening, Err(ViewFailure::Disconnected));
            }
        }
    }

    fn view(&self, view: &McpAppViewId) -> Option<ConnectorView> {
        lock(&self.0.state).views.view(view)
    }

    fn is_known_to_be_blocked(&self, view: &McpAppViewId) {
        lock(&self.0.state).views.is_known_to_be_blocked(view);
    }

    fn open_again(&self, view: &McpAppViewId) {
        lock(&self.0.state).views.open_again(view);
    }
}
