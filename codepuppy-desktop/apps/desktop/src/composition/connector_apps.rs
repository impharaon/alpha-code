//! What the connectors do beside the calls of the assistant, asked of the engine: the views they have for the results
//! of their tools, what these ask for, and the tasks they go on with.
//!
//! What a view may ask is for `codepuppy-permissions`, how far it is and what it hears for `codepuppy-preview`, and its
//! sealed page for the platform. Here they meet. Every question to the engine waits on a thread of its own: one may be
//! about a tool the user is asked about first.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::{CanonicalDirectory, EngineGeneration, McpAppViewId, SessionId};
use codepuppy_engine::connection::{EngineConnectionHandle, ViewedCall};
use codepuppy_engine::connector_runtime::{
    AskedConnector, ConnectorNews, ConnectorQuestion, ConnectorTask, TaskBook, ViewDocument, ViewOwner,
};
use codepuppy_engine::sidecar_wire::JsonDocument;
use codepuppy_permissions::connector_view::{ViewAsk, ViewMessage, ViewRefusal, is_for_views};
use codepuppy_platform::crypto::decode_base64;
use codepuppy_platform::proxy::EgressDialer;
use codepuppy_platform::web_surface::{McpAppBinding, PreviewSurfaces};
use codepuppy_platform::{ManagedWebSurfaceCarrier, PlatformWebSurfaceBackend, WebSurfaceError, WebSurfaceHandle};
use codepuppy_preview::{
    ConnectorIcon, ConnectorView, GivenIcons, NativeBounds, NativeTarget, Picture, Snapshot, VIEW_FAREWELL,
    ViewContents, ViewFailure, ViewStage, call_of_view,
};

use super::engine::{EngineDemand, LazyEngine};
use crate::application::connector_apps::{ConnectorAppsPort, ShownView};
use crate::runtime::lock;

/// How often who waits for an answer looks whether it is still wanted.
const LOOKS: Duration = Duration::from_millis(500);
/// How many [`LOOKS`] pass before each time a new engine is asked about a connector: it gets those of the user only after
/// it began.
const PATIENCE: [u32; 5] = [0, 1, 2, 4, 8];
/// For how long an engine is a new one.
const NEW: Duration = Duration::from_secs(15);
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
    /// The engine that runs, and since when it is known to.
    engine: Option<(EngineGeneration, Instant)>,
    tasks: TaskBook,
    /// The engines that were asked for the tasks of a chat.
    asked: BTreeSet<(EngineGeneration, SessionId)>,
    /// The icons of the tools of the connectors of a folder.
    icons: BTreeMap<(CanonicalDirectory, String), Icons>,
    /// The connectors that were to run for a task of theirs, by the engine and the engine's name for them.
    reached: BTreeSet<(EngineGeneration, String)>,
    views: BTreeMap<McpAppViewId, OpenView>,
    /// Counts the views that were opened, so that what comes for one that is gone is known.
    opened: u64,
}

/// What a connector said its tools look like, and the engine that was asked for it last.
#[derive(Default)]
struct Icons {
    asked: Option<EngineGeneration>,
    of: BTreeMap<String, ConnectorIcon>,
}

struct OpenView {
    number: u64,
    view: ConnectorView,
    is_dark: bool,
    room: Option<NativeBounds>,
    of: Option<Source>,
    /// Its sealed page, until that is drawn.
    page: Option<McpAppBinding>,
    /// What is asked for it now.
    asked: Vec<Arc<AskedConnector>>,
}

/// Where a view is from.
#[derive(Clone)]
struct Source {
    generation: EngineGeneration,
    /// The folder of its chat by the engine's name for it.
    directory: String,
    owner: ViewOwner,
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

    /// What the engine of `generation` answers, for as long as `is_wanted`. `None` where it did not do it, whyever.
    fn ask(
        &self,
        generation: EngineGeneration,
        question: &ConnectorQuestion,
        is_wanted: impl Fn(&Arc<AskedConnector>) -> bool,
    ) -> Option<JsonDocument> {
        let demand = EngineDemand::user("conversation.connector");
        let answer = self.engine.on_connection_of(generation, demand, |engine| {
            let asked = Arc::new(engine.ask_connectors(question).ok()?);
            while is_wanted(&asked) {
                if let Some(answer) = asked.wait(LOOKS) {
                    return answer.ok();
                }
            }
            asked.give_up();
            None
        });
        answer.flatten()
    }

    /// What `asks` brings. An engine that is new is asked again for a while as long as that is nothing and `is_wanted`.
    fn patiently<T>(
        &self,
        generation: EngineGeneration,
        is_wanted: impl Fn() -> bool,
        asks: impl Fn() -> Option<T>,
    ) -> Option<T> {
        let is_new = || {
            let engine = lock(&self.state).engine;
            engine.is_none_or(|(of, since)| of != generation || since.elapsed() < NEW)
        };
        for looks in PATIENCE {
            for _ in 0..looks {
                thread::sleep(LOOKS);
                if !is_wanted() {
                    return None;
                }
            }
            let answer = asks();
            if answer.is_some() || !is_new() {
                return answer;
            }
        }
        None
    }

    // ── the views ────────────────────────────────────────────────────────────────────────────

    /// Changes the opening `number` of `view`. `None` once that is gone.
    fn change<T>(&self, view: &McpAppViewId, number: u64, change: impl FnOnce(&mut OpenView) -> T) -> Option<T> {
        lock(&self.state).views.get_mut(view).filter(|open| open.number == number).map(change)
    }

    /// [`Self::ask`] for the opening `number` of `view`, which takes its question back when it ends.
    fn ask_for(&self, view: &McpAppViewId, number: u64, of: &Source, asks: &ConnectorQuestion) -> Option<JsonDocument> {
        let keeps = |asked: &Arc<AskedConnector>| {
            let keep = |open: &mut OpenView| {
                if !open.asked.iter().any(|kept| Arc::ptr_eq(kept, asked)) {
                    open.asked.push(Arc::clone(asked));
                }
                open.is_there()
            };
            self.change(view, number, keep) == Some(true)
        };
        let answer = self.ask(of.generation, asks, keeps);
        // One at a time is asked for a view: its page has a single credit.
        self.change(view, number, |open| open.asked.clear());
        answer
    }

    /// Fetches the page of `view` from its connector, with what the chat keeps of its call. An engine is started for
    /// it if none runs.
    fn open(&self, view: &McpAppViewId, number: u64) {
        let opened = self.fetch(view, number);
        let change = |open: &mut OpenView| match opened {
            Ok((contents, source, page)) => {
                if open.view.opens(contents) {
                    (open.of, open.page) = (Some(source), Some(page));
                }
            }
            Err(why) => open.view.fails(why),
        };
        if self.change(view, number, change).is_some() {
            self.is_news();
        }
    }

    fn fetch(&self, view: &McpAppViewId, number: u64) -> Result<(ViewContents, Source, McpAppBinding), ViewFailure> {
        let (session, call) = call_of_view(view).ok_or(ViewFailure::NotOfTheChat)?;
        let demand = EngineDemand::user("conversation.connector");
        let kept = self
            .engine
            .on_connection(demand, |engine| (engine.identity().key.generation, engine.viewed_call(&session, call)));
        let Some((generation, Ok(kept))) = kept else { return Err(ViewFailure::Disconnected) };
        let ViewedCall { directory, view: named, input, result } = kept.ok_or(ViewFailure::NotOfTheChat)?;
        self.change(view, number, |open| open.view.is_called(&named.resource_uri));
        self.is_news();
        let owner = ViewOwner {
            server_key: named.server_key.clone(),
            session: session.as_str().to_owned(),
            call: call.to_owned(),
        };
        let source = Source { generation, directory: directory.clone(), owner };
        let asks = ConnectorQuestion::View { directory, server_key: named.server_key, uri: named.resource_uri.clone() };
        let is_open = || self.change(view, number, |open| open.is_there()) == Some(true);
        let document = self.patiently(generation, is_open, || self.ask_for(view, number, &source, &asks));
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
        Ok((contents, source, page.map_err(|_| ViewFailure::NoView)?))
    }

    /// `ended` hear that they do, and nothing they asked for goes on.
    fn say_farewell(&self, ended: Vec<(McpAppViewId, Vec<Arc<AskedConnector>>)>) {
        for (view, asked) in ended {
            asked.iter().for_each(|asked| asked.give_up());
            if let Some(surface) = self.surfaces.surface_of(&view) {
                self.carrier.send_app_message(surface, VIEW_FAREWELL).ok();
            }
        }
    }

    /// The views `is_gone` says end, `why`.
    fn end_views(&self, why: ViewFailure, is_gone: impl Fn(&Source) -> bool) {
        let ended: Vec<_> = {
            let mut state = lock(&self.state);
            let gone =
                state.views.iter_mut().filter(|(_, open)| open.is_there() && open.of.as_ref().is_some_and(&is_gone));
            gone.map(|(view, open)| {
                open.view.fails(why);
                (view.clone(), std::mem::take(&mut open.asked))
            })
            .collect()
        };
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
            let state = lock(&self.state);
            match state.views.get(view_id).filter(|open| open.view.stage() == ViewStage::Open) {
                Some(open) => {
                    placed.bounds = open.view.place(placed.bounds);
                    shown.push((pane.window, view_id.clone()));
                }
                None => pane.native.placement = None,
            }
        }
        let page = |view: &McpAppViewId| lock(&self.state).views.get_mut(view)?.page.take();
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
            let mut state = lock(&self.state);
            let Some(open) = state.views.get_mut(&view) else { continue };
            if let Some(why) = why {
                open.view.fails(why);
                self.has_news.store(true, Ordering::Release);
            }
            if refused.is_some_and(|refused| refused > 0) {
                open.view.is_blocked();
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
        let open = lock(&self.state)
            .views
            .get(view)
            .filter(|open| open.is_there())
            .and_then(|open| Some((open.number, open.of.clone()?, open.is_dark, open.room)));
        let (number, of, is_dark, room) = open.ok_or(ViewRefusal::Failed)?;
        let asks = |question: &ConnectorQuestion| self.ask_for(view, number, &of, question).ok_or(ViewRefusal::Failed);
        let Source { directory, owner, .. } = of.clone();
        let server_key = owner.server_key.clone();
        match ask {
            ViewAsk::Greet => Ok(ConnectorView::greeting(is_dark, room)),
            ViewAsk::Ping => nothing(),
            ViewAsk::Ready => {
                let told = self.change(view, number, |open| open.view.is_told()).unwrap_or_default();
                told.iter().for_each(|told| drop(self.carrier.send_app_message(surface, told)));
                nothing()
            }
            ViewAsk::Call { name, args } => {
                let whom = asks(&ConnectorQuestion::WhoMayCall {
                    directory: directory.clone(),
                    server_key,
                    name: name.clone(),
                })?;
                if !is_for_views(whom.read_as::<Option<Vec<String>>>().flatten().as_deref()) {
                    return Err(ViewRefusal::NotForViews);
                }
                let args = JsonDocument::from_json_text(&args).map_err(|_| ViewRefusal::BadParams)?;
                asks(&ConnectorQuestion::Call { directory, owner, name, args }).map(|said| said.to_json_text())
            }
            ViewAsk::Read { uri } => {
                asks(&ConnectorQuestion::Read { directory, server_key, uri }).map(|read| read.to_json_text())
            }
            ViewAsk::Tell { context } => {
                let context = context.map(|context| JsonDocument::from_json_text(&context)).transpose();
                let context = context.map_err(|_| ViewRefusal::BadParams)?;
                let (session, view_id) = (owner.session, view.as_str().to_owned());
                asks(&ConnectorQuestion::TellAssistant { directory, session, view_id, context })?;
                nothing()
            }
            ViewAsk::Shrink { width, height } => {
                self.change(view, number, |open| open.view.takes(width, height));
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
            let given = self.ask(generation, &question, |_| runs())?.read_as::<BTreeMap<String, GivenIcons>>()?;
            (!given.is_empty()).then_some(given)
        });
        let Some(given) = given else { return };
        let shown =
            given.into_iter().filter_map(|(tool, given)| Some((tool, ConnectorIcon::of(&given, decode_base64)?)));
        let of: BTreeMap<_, _> = shown.collect();
        let place = (folder.clone(), connector.to_owned());
        if let Some(icons) = lock(&self.state).icons.get_mut(&place).filter(|icons| icons.of != of) {
            icons.of = of;
        } else {
            return;
        }
        self.is_news();
    }

    // ── the tasks ────────────────────────────────────────────────────────────────────────────

    /// Asks the engine of `generation` for the tasks of `chat`.
    fn look_for_tasks(self: &Arc<Self>, generation: EngineGeneration, chat: &SessionId) {
        let question = ConnectorQuestion::Tasks { session: chat.as_str().to_owned() };
        let tasks = self.ask(generation, &question, |_| self.engine.running_generation() == Some(generation));
        let Some(tasks) = tasks.and_then(|tasks| tasks.read_as::<Vec<ConnectorTask>>()) else { return };
        for task in tasks {
            self.is_told(generation, task);
        }
    }

    /// The engine of `generation` has `task`, which the user may want ended.
    fn is_told(self: &Arc<Self>, generation: EngineGeneration, task: ConnectorTask) {
        let id = task.owner.id();
        if lock(&self.state).tasks.put(generation, task) {
            self.is_news();
        }
        self.tell_end(&id);
    }

    /// Has the connector of the task `id` told that the user wants it ended, if that is due.
    fn tell_end(self: &Arc<Self>, id: &str) {
        let Some((generation, owner)) = lock(&self.state).tasks.end_due(id) else { return };
        let task = id.to_owned();
        let tells = move |apps: &Arc<Self>| {
            let question = ConnectorQuestion::CancelTask { owner };
            let runs = || apps.engine.running_generation() == Some(generation);
            let is_told = apps.ask(generation, &question, |_| runs()).is_some();
            lock(&apps.state).tasks.end_answered(&task, is_told);
            apps.is_news();
            // It may have come back meanwhile.
            apps.tell_end(&task);
        };
        if !self.beside("task", tells) {
            lock(&self.state).tasks.end_failed(id);
        }
    }

    /// Has an engine take up the task `id` of `chat` that the user wants ended. One is started for it if none runs.
    fn take_up(self: &Arc<Self>, id: &str, chat: SessionId) {
        let task = id.to_owned();
        let takes_up = move |apps: &Arc<Self>| {
            let demand = EngineDemand::user("conversation.connector");
            let open =
                |engine: &EngineConnectionHandle| (engine.identity().key.generation, engine.open_folder_of(&chat));
            if let Some((generation, Ok(_))) = apps.engine.on_connection(demand, open) {
                let is_known = || lock(&apps.state).tasks.is_of(&task, generation);
                apps.patiently(
                    generation,
                    || !is_known(),
                    || {
                        apps.look_for_tasks(generation, &chat);
                        is_known().then_some(())
                    },
                );
                if is_known() {
                    return;
                }
            }
            lock(&apps.state).tasks.end_failed(&task);
            apps.is_news();
        };
        if !self.beside("task", takes_up) {
            lock(&self.state).tasks.end_failed(id);
        }
    }

    /// The engine has `task` and no connection to its connector. A new engine starts one only when it is used, and does
    /// not take the task for a use: without this the user would hear nothing of it before the assistant calls that
    /// connector again. One the user turned off stays off.
    fn reach(self: &Arc<Self>, generation: EngineGeneration, directory: String, task: &ConnectorTask) {
        let (server_key, id) = (task.owner.server_key.clone(), task.owner.id());
        {
            let reached = &mut lock(&self.state).reached;
            reached.retain(|(of, _)| *of == generation);
            if !reached.insert((generation, server_key.clone())) {
                return;
            }
        }
        self.beside("task", move |apps| {
            let question = ConnectorQuestion::Read { directory, server_key, uri: String::from(NOTHING_OF_IT) };
            let waits =
                || apps.engine.running_generation() == Some(generation) && lock(&apps.state).tasks.is_out_of_reach(&id);
            let is_reached = || (!waits()).then_some(());
            apps.patiently(generation, waits, || {
                apps.ask(generation, &question, |_| waits());
                is_reached()
            });
        });
    }
}

impl OpenView {
    /// Whether it opens or is open.
    fn is_there(&self) -> bool {
        !matches!(self.view.stage(), ViewStage::Failed(_))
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
        let is_of = |of: &Source, directory: &str| of.generation == generation && of.directory == directory;
        match news {
            ConnectorNews::TaskChanged { directory, task } => {
                self.0.is_told(generation, (*task).clone());
                if task.is_out_of_reach() {
                    self.0.reach(generation, directory, &task);
                }
            }
            ConnectorNews::ServerClosed { directory, server_key } => {
                let is_gone = |of: &Source| is_of(of, &directory) && of.owner.server_key == server_key;
                self.0.end_views(ViewFailure::Disconnected, is_gone);
            }
            ConnectorNews::LocationClosed { directory } => {
                self.0.end_views(ViewFailure::Disconnected, |of| is_of(of, &directory));
            }
        }
    }

    fn tasks_of(&self, chat: &SessionId) -> Vec<ConnectorTask> {
        let runs = self.0.engine.running_generation();
        let mut state = lock(&self.0.state);
        if let Some(generation) = runs
            && state.asked.insert((generation, chat.clone()))
        {
            state.asked.retain(|(of, _)| *of == generation);
            let chat = chat.clone();
            self.0.beside("tasks", move |apps| apps.look_for_tasks(generation, &chat));
        }
        state.tasks.of(chat.as_str())
    }

    fn icon(&self, folder: &CanonicalDirectory, connector: &str, tool: &str, is_dark: bool) -> Option<Picture> {
        let runs = self.0.engine.running_generation();
        let place = (folder.clone(), connector.to_owned());
        let mut state = lock(&self.0.state);
        let icons = state.icons.entry(place).or_default();
        if let Some(generation) = runs.filter(|_| icons.asked != runs) {
            icons.asked = runs;
            let (folder, connector) = (folder.clone(), connector.to_owned());
            self.0.beside("icons", move |apps| apps.look_for_icons(generation, &folder, &connector));
        }
        icons.of.get(tool).map(|icon| icon.in_window(is_dark).clone())
    }

    fn end_task(&self, id: &str) {
        let Some(owner) = lock(&self.0.state).tasks.end(id) else { return };
        let runs = self.0.engine.running_generation();
        match runs.filter(|runs| lock(&self.0.state).tasks.is_of(id, *runs)) {
            Some(_) => self.0.tell_end(id),
            None => match SessionId::new(owner.session) {
                Ok(chat) => self.0.take_up(id, chat),
                Err(_) => lock(&self.0.state).tasks.end_failed(id),
            },
        }
    }

    fn show_views(&self, shown: &[ShownView]) {
        let runs = self.0.engine.running_generation();
        {
            let engine = &mut lock(&self.0.state).engine;
            if engine.map(|(of, _)| of) != runs {
                *engine = runs.map(|runs| (runs, Instant::now()));
            }
        }
        self.0.end_views(ViewFailure::Disconnected, |of| runs != Some(of.generation));
        let (left, new) = {
            let mut state = lock(&self.0.state);
            let left: Vec<_> =
                state.views.keys().filter(|view| !shown.iter().any(|shown| shown.view == **view)).cloned().collect();
            let left: Vec<_> =
                left.into_iter().filter_map(|view| state.views.remove(&view).map(|open| (view, open.asked))).collect();
            let mut new = Vec::new();
            for ShownView { view, is_dark, room } in shown {
                if let Some(open) = state.views.get_mut(view) {
                    (open.is_dark, open.room) = (*is_dark, *room);
                    continue;
                }
                state.opened += 1;
                let number = state.opened;
                let open = OpenView {
                    number,
                    view: ConnectorView::default(),
                    is_dark: *is_dark,
                    room: *room,
                    of: None,
                    page: None,
                    asked: Vec::new(),
                };
                state.views.insert(view.clone(), open);
                new.push((view.clone(), number));
            }
            (left, new)
        };
        self.0.say_farewell(left);
        for (view, number) in new {
            let opens = view.clone();
            if !self.0.beside("view", move |apps| apps.open(&opens, number)) {
                self.0.change(&view, number, |open| open.view.fails(ViewFailure::Disconnected));
            }
        }
    }

    fn view(&self, view: &McpAppViewId) -> Option<ConnectorView> {
        lock(&self.0.state).views.get(view).map(|open| open.view.clone())
    }

    fn is_known_to_be_blocked(&self, view: &McpAppViewId) {
        if let Some(open) = lock(&self.0.state).views.get_mut(view) {
            open.view.is_known_to_be_blocked();
        }
    }

    fn open_again(&self, view: &McpAppViewId) {
        let mut state = lock(&self.0.state);
        if state.views.get(view).is_some_and(|open| !open.is_there()) {
            // The host asks for it with the next look.
            state.views.remove(view);
        }
    }
}
