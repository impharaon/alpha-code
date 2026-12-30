//! What the connectors do beside the calls of the assistant, asked of the engine: the views they have for the results
//! of their tools, what these ask for, and the tasks they go on with.
//!
//! What a view may ask is for `codepuppy-permissions`, which are open, how far each is and what it hears for
//! `codepuppy-preview`, and the sealed page of a view for the platform. Which tasks there are, who goes and asks the
//! engine, how often and in which order is for `codepuppy-engine`. Here they are connected, and whatever asks is done
//! beside whoever wanted it, by the [`Crew`] of the host: a question may be about a tool the user is asked about first.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::{CanonicalDirectory, EngineGeneration, McpAppViewId, SessionId};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::storage::RawReadOutcome;
use codepuppy_engine::connection::{EngineConnectionHandle, EngineReadError, ViewedCall};
use codepuppy_engine::connector_runtime::work::{ConnectorEngines, ConnectorWork, ViewPlace, ViewWindow};
use codepuppy_engine::connector_runtime::{
    AskedConnector, ConnectorAnswer, ConnectorNews, ConnectorQuestion, ConnectorTask, TaskErrand, ViewDocument,
    ViewOwner,
};
use codepuppy_engine::sidecar_wire::JsonDocument;
use codepuppy_permissions::connector_view::{ViewAsk, ViewMessage, ViewRefusal};
use codepuppy_platform::crypto::decode_base64;
use codepuppy_platform::proxy::EgressDialer;
use codepuppy_platform::web_surface::{McpAppBinding, PreviewSurfaces};
use codepuppy_platform::{ManagedWebSurfaceCarrier, PlatformWebSurfaceBackend, WebSurfaceError, WebSurfaceHandle};
use codepuppy_preview::{
    ConnectorIcon, ConnectorView, EndedView, GivenIcons, IconBook, NativeTarget, Opening, Picture, ShownView, Snapshot,
    Speaker, VIEW_FAREWELL, ViewBook, ViewContents, ViewFailure, ViewSource, call_of_view,
};
use codepuppy_storage::WantedEndsFileStore;

use super::engine::{EngineDemand, LazyEngine};
use crate::application::ConnectorAppsPort;
use crate::runtime::{Crew, Undone, lock};

/// See the module documentation.
pub(super) struct ConnectorApps {
    engine: Arc<LazyEngine>,
    carrier: Arc<ManagedWebSurfaceCarrier<PlatformWebSurfaceBackend>>,
    surfaces: Arc<PreviewSurfaces<PlatformWebSurfaceBackend>>,
    /// How the pages reach the addresses their connector declared.
    dialer: Arc<dyn EgressDialer>,
    clock: Arc<dyn ClockPort>,
    ends: WantedEndsFileStore,
    crew: Crew,
    work: ConnectorWork,
    state: Mutex<State>,
    wake: OnceLock<Box<dyn Fn() + Send + Sync>>,
    has_news: AtomicBool,
}

#[derive(Default)]
struct State {
    icons: IconBook,
    views: ViewBook<McpAppBinding, Arc<AskedConnector>>,
}

const fn demand() -> EngineDemand {
    EngineDemand::user("conversation.connector")
}

impl ConnectorEngines for ConnectorApps {
    fn running(&self) -> Option<EngineGeneration> {
        self.engine.running_generation()
    }

    fn ask(
        &self,
        generation: EngineGeneration,
        question: &ConnectorQuestion,
        is_wanted: &dyn Fn() -> bool,
    ) -> ConnectorAnswer {
        self.asked(generation, |engine| engine.ask_connectors(question).ok().map(Arc::new), is_wanted)
    }

    fn open_folder_of(&self, chat: &SessionId) -> Option<(EngineGeneration, Result<String, EngineReadError>)> {
        let open = |engine: &EngineConnectionHandle| (engine.identity().key.generation, engine.open_folder_of(chat));
        self.engine.on_connection(demand(), open)
    }

    fn rest(&self, time: Duration) -> bool {
        self.crew.rest(time)
    }

    fn kept_ends(&self) -> Option<Vec<u8>> {
        Some(match self.ends.read().ok()? {
            RawReadOutcome::Missing => Vec::new(),
            RawReadOutcome::Bytes(ends) => ends,
        })
    }

    fn keep_ends(&self, ends: &[u8]) -> bool {
        self.ends.commit(ends).is_ok()
    }
}

impl ConnectorApps {
    pub fn new(
        engine: Arc<LazyEngine>,
        carrier: Arc<ManagedWebSurfaceCarrier<PlatformWebSurfaceBackend>>,
        surfaces: Arc<PreviewSurfaces<PlatformWebSurfaceBackend>>,
        dialer: Arc<dyn EgressDialer>,
        clock: Arc<dyn ClockPort>,
        ends: WantedEndsFileStore,
        crew: Crew,
    ) -> Arc<Self> {
        let (work, state, wake) = (ConnectorWork::default(), Mutex::default(), OnceLock::new());
        let has_news = AtomicBool::new(false);
        Arc::new(Self { engine, carrier, surfaces, dialer, clock, ends, crew, work, state, wake, has_news })
    }

    fn is_news(&self) {
        self.has_news.store(true, Ordering::Release);
        if let Some(wake) = self.wake.get() {
            wake();
        }
    }

    /// [`Crew::begin`] for what is done with this.
    fn beside(
        self: &Arc<Self>,
        work: impl FnOnce(&Arc<Self>) + Send + 'static,
        undone: impl FnOnce(&Arc<Self>, Undone) + Send + 'static,
    ) {
        let (apps, without) = (Arc::clone(self), Arc::clone(self));
        self.crew.begin(move || work(&apps), move |why| undone(&without, why));
    }

    /// What came of the question that `sends` sends to the engine of `generation`, waited for as long as `is_wanted` and the
    /// application goes on.
    fn asked(
        &self,
        generation: EngineGeneration,
        sends: impl FnOnce(&EngineConnectionHandle) -> Option<Arc<AskedConnector>>,
        is_wanted: &dyn Fn() -> bool,
    ) -> ConnectorAnswer {
        let came = self.engine.on_connection_of(generation, demand(), |engine| {
            Some(sends(engine)?.wait_while(|| is_wanted() && !self.crew.is_closed()))
        });
        came.flatten().unwrap_or(ConnectorAnswer::NotSent)
    }

    // ── the views ────────────────────────────────────────────────────────────────────────────

    /// [`Self::asked`] for `opening`, which takes its question back when it ends. One that ended by now asks nothing.
    fn ask_for(&self, opening: &Opening, of: &ViewSource, asks: &ConnectorQuestion) -> Option<JsonDocument> {
        let sends = |engine: &EngineConnectionHandle| {
            lock(&self.state).views.asks(opening, || engine.ask_connectors(asks).ok().map(Arc::new))
        };
        let came = self.asked(of.generation, sends, &|| lock(&self.state).views.is_wanted(opening));
        lock(&self.state).views.is_answered(opening);
        came.done()
    }

    /// Has the page of `opening` brought from its connector, with what the chat keeps of its call. An engine is started for
    /// it if none runs. Where nobody can go for it the user is told, and can open it again.
    fn open(self: &Arc<Self>, opening: Opening) {
        let opens = opening.clone();
        self.beside(
            move |apps| apps.came(&opens, apps.fetch(&opens)),
            move |apps, _| apps.came(&opening, Err(ViewFailure::Disconnected)),
        );
    }

    fn came(&self, opening: &Opening, document: Result<(ViewContents, ViewSource, McpAppBinding), ViewFailure>) {
        if lock(&self.state).views.came(opening, document) {
            self.is_news();
        }
    }

    fn fetch(&self, opening: &Opening) -> Result<(ViewContents, ViewSource, McpAppBinding), ViewFailure> {
        let view = &opening.view;
        let (session, call) = call_of_view(view).ok_or(ViewFailure::NotOfTheChat)?;
        let kept =
            |engine: &EngineConnectionHandle| (engine.identity().key.generation, engine.viewed_call(&session, call));
        let Some((generation, Ok(kept))) = self.engine.on_connection(demand(), kept) else {
            return Err(ViewFailure::Disconnected);
        };
        let ViewedCall { directory, view: named, input, result } = kept.ok_or(ViewFailure::NotOfTheChat)?;
        lock(&self.state).views.is_called(opening, &named.resource_uri);
        self.is_news();
        let of = ViewSource { generation, directory: directory.clone(), server_key: named.server_key.clone() };
        let asks = ConnectorQuestion::View { directory, server_key: named.server_key, uri: named.resource_uri.clone() };
        let is_wanted = || lock(&self.state).views.is_wanted(opening);
        let document = self.work.patiently(generation, self, &is_wanted, || self.ask_for(opening, &of, &asks));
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

    /// The page in `surface` sent `message`. It sends the next one only once it is told that this one is done with, so it is
    /// told that whatever becomes of it, and also where nobody can go for it.
    pub fn hears(self: &Arc<Self>, surface: WebSurfaceHandle, message: &str) {
        if self.carrier.accept_app_message(surface).is_err() {
            return;
        }
        let message = ViewMessage::read(message);
        let unheard = message.clone();
        self.beside(
            move |apps| {
                let asks = message.as_ref().map(|message| message.ask.clone());
                let does = |ask| apps.does(&apps.surfaces.app_in(surface).ok_or(ViewRefusal::Failed)?, surface, ask);
                let answer = asks.map_or(Err(ViewRefusal::Failed), |ask| ask.and_then(does));
                apps.is_done(surface, message.as_ref(), answer);
            },
            move |apps, _| apps.is_done(surface, unheard.as_ref(), Err(ViewRefusal::Failed)),
        );
    }

    /// Tells the page in `surface` what came of its `message`, if it waits for that, and that it may send the next one.
    fn is_done(&self, surface: WebSurfaceHandle, message: Option<&ViewMessage>, came: Result<String, ViewRefusal>) {
        let answer = message.and_then(|message| message.answer(came.as_deref().map_err(|refusal| *refusal)));
        if let Some(answer) = answer {
            self.carrier.send_app_message(surface, &answer).ok();
        }
        self.carrier.return_app_credit(surface).ok();
    }

    /// Does what the page of `view` asks for. The answer is JSON.
    fn does(&self, view: &McpAppViewId, surface: WebSurfaceHandle, ask: ViewAsk) -> Result<String, ViewRefusal> {
        let speaker = lock(&self.state).views.speaks(view).zip(call_of_view(view)).ok_or(ViewRefusal::Failed)?;
        let (speaker, (session, call)) = speaker;
        let ViewSource { directory, server_key, .. } = speaker.of.clone();
        let owner = ViewOwner { server_key, session: session.as_str().to_owned(), call: call.to_owned() };
        let place = ViewPlace { directory, owner, view_id: view.as_str().to_owned() };
        let asks = |question: &ConnectorQuestion| self.ask_for(&speaker.opening, &speaker.of, question);
        place.answer(ask, &SpeakerWindow { apps: self, surface, speaker: &speaker }, asks)
    }

    // ── the icons ────────────────────────────────────────────────────────────────────────────

    /// Has the engine of `generation` asked for the icons of the tools of `connector` in `folder`.
    fn look_for_icons(self: &Arc<Self>, generation: EngineGeneration, folder: CanonicalDirectory, connector: String) {
        let unasked = (folder.clone(), connector.clone());
        self.beside(
            move |apps| apps.icons_of(generation, &folder, &connector),
            move |apps, why| {
                let (place, icons) = ((&unasked.0, unasked.1.as_str()), &mut lock(&apps.state).icons);
                match why {
                    Undone::Refused(_) => icons.nobody_asks(place, generation),
                    Undone::BrokeOff => icons.did_not_say(place, generation, apps.clock.monotonic()),
                }
            },
        );
    }

    /// What was known of them stays where the connector has none now.
    fn icons_of(&self, generation: EngineGeneration, folder: &CanonicalDirectory, connector: &str) {
        let named = |engine: &EngineConnectionHandle| engine.directories().to_engine(folder).ok();
        let directory = self.engine.on_connection_of(generation, demand(), named).flatten();
        let given = directory.and_then(|directory| self.work.icons(generation, (directory, connector), self));
        let Some(given): Option<BTreeMap<String, GivenIcons>> = given else {
            return lock(&self.state).icons.did_not_say((folder, connector), generation, self.clock.monotonic());
        };
        if given.is_empty() {
            return;
        }
        let shown = given.into_iter().filter_map(|(tool, of)| Some((tool, ConnectorIcon::of(&of, decode_base64)?)));
        let shown = shown.collect();
        if lock(&self.state).icons.put((folder, connector), generation, shown) {
            self.is_news();
        }
    }

    // ── the tasks ────────────────────────────────────────────────────────────────────────────

    /// Has somebody go for each of `due`. What nobody can go for stays due, and the user hears of what they wait for.
    fn go_for(self: &Arc<Self>, due: impl IntoIterator<Item = TaskErrand>) {
        for errand in due {
            let goes = errand.clone();
            self.beside(
                move |apps| apps.go_for(apps.work.go(&goes, &**apps, &|| apps.is_news())),
                move |apps, why| {
                    let is_news = match why {
                        Undone::Refused(_) => apps.work.nobody_goes(errand),
                        Undone::BrokeOff => apps.work.broke_off(errand),
                    };
                    if is_news {
                        apps.is_news();
                    }
                },
            );
        }
    }
}

/// The view of a page that asks for something.
struct SpeakerWindow<'a> {
    apps: &'a ConnectorApps,
    surface: WebSurfaceHandle,
    speaker: &'a Speaker,
}

impl ViewWindow for SpeakerWindow<'_> {
    fn greeting(&self) -> String {
        ConnectorView::greeting(self.speaker.is_dark, self.speaker.room)
    }

    fn is_ready(&self) {
        let told = lock(&self.apps.state).views.is_ready(&self.speaker.opening);
        told.iter().for_each(|told| drop(self.apps.carrier.send_app_message(self.surface, told)));
    }

    fn takes(&self, width: Option<u32>, height: Option<u32>) {
        lock(&self.apps.state).views.takes(&self.speaker.opening, width, height);
        self.apps.is_news();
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
        let ended = match news {
            ConnectorNews::TaskChanged { directory, task } => {
                let (is_news, due) = self.0.work.told(generation, directory, *task, self.0.running());
                if is_news {
                    self.0.is_news();
                }
                return self.0.go_for(due);
            }
            ConnectorNews::ServerClosed { directory, server_key } => {
                lock(&self.0.state).views.is_closed(generation, &directory, Some(&server_key))
            }
            ConnectorNews::LocationClosed { directory } => {
                lock(&self.0.state).views.is_closed(generation, &directory, None)
            }
        };
        self.0.are_gone(ended);
    }

    fn tasks_of(&self, chat: &SessionId) -> Vec<ConnectorTask> {
        let (tasks, due) = self.0.work.tasks_of(chat, self.0.running(), Instant::now());
        self.0.go_for(due);
        tasks
    }

    fn icon(&self, folder: &CanonicalDirectory, connector: &str, tool: &str, is_dark: bool) -> Option<Picture> {
        let runs = (self.0.running(), self.0.clock.monotonic());
        let (icon, asks) = lock(&self.0.state).icons.icon((folder, connector), tool, is_dark, runs);
        if let Some(generation) = asks {
            self.0.look_for_icons(generation, folder.clone(), connector.to_owned());
        }
        icon
    }

    fn end_task(&self, id: &str) {
        let (is_news, due) = self.0.work.end(id, self.0.running());
        if is_news {
            self.0.is_news();
        }
        self.0.go_for(due);
    }

    fn show_views(&self, shown: &[ShownView]) {
        let runs = self.0.running();
        let ended = lock(&self.0.state).views.engine_is(runs);
        self.0.are_gone(ended);
        self.0.go_for(self.0.work.follow(runs, Instant::now()));
        let (opens, left) = lock(&self.0.state).views.shows(shown);
        self.0.say_farewell(left);
        opens.into_iter().for_each(|opening| self.0.open(opening));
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::mpsc;

    use codepuppy_contracts::entities::{AccountEpoch, BuildChannel, WindowId};
    use codepuppy_contracts::layout::{DataRoot, DataRootLayout};
    use codepuppy_contracts::ports::ManualClock;
    use codepuppy_contracts::primitives::UtcTimestamp;
    use codepuppy_engine::connector_runtime::TaskEnd;
    use codepuppy_engine::connector_runtime::TaskErrand::{End, Keep, List, Reach};
    use codepuppy_platform::proxy::DirectDialer;
    use codepuppy_platform::running_programs::this_process;
    use codepuppy_platform::web_surface::SurfaceSpec;
    use codepuppy_platform::{HostTarget, host_target};
    use codepuppy_preview::{ViewStage, view_in};
    use codepuppy_storage::resolve_data_layout;
    use serde_json::json;

    use super::super::PlatformWriteHardening;
    use super::super::engine::tests::one_runs;
    use super::*;

    /// How many go beside each other here: one for each thing the case asks for, and more.
    const PLACES: usize = 8;

    /// The disk of a case, with nothing on it.
    fn disk() -> WantedEndsFileStore {
        let (process, born) = this_process();
        let root = std::env::temp_dir().join(format!("cp-connector-ends-{process}-{}", born.unwrap_or_default()));
        let root = DataRoot::new(root).unwrap();
        let layout = resolve_data_layout(&DataRootLayout { channel: BuildChannel::Dev, root }).unwrap();
        WantedEndsFileStore::new(&layout, Arc::new(PlatformWriteHardening))
    }

    /// A task of the chat `ses_1`, whose connector is away, as an engine tells of it.
    fn task() -> ConnectorTask {
        serde_json::from_value(json!({
            "owner": { "serverKey": "k", "taskId": "t", "sessionID": "ses_1", "messageID": "msg_1", "toolCallID": "c1" },
            "status": "working", "transport": "reconnecting", "cancelRequested": false, "revision": 0,
            "presentation": { "title": "count", "serverName": "standin" },
        }))
        .unwrap()
    }

    /// Everything a chat has its connectors asked for while nobody can go, and then while somebody can. Red where a mark is
    /// set for what nobody goes for: the icon, the tasks of the chat and the connector of the task would never be asked for
    /// again while the engine runs, a page whose message nobody heard could send no other, and a window would show a view
    /// that opens for good.
    #[test]
    fn what_nobody_could_go_for_stays_due_and_is_gone_for_as_soon_as_somebody_can() {
        let engine = one_runs("/test/connector-apps");
        let runs = engine.running_generation();
        let generation = runs.unwrap();
        let views = PlatformWebSurfaceBackend::new(std::env::temp_dir().join("cp-no-views"));
        let carrier = Arc::new(ManagedWebSurfaceCarrier::new(views, None, AccountEpoch::new(1)));
        let surfaces = Arc::new(PreviewSurfaces::new(Arc::clone(&carrier)));
        let (crew, dialer) = (Crew::new("test-connectors", PLACES), Arc::new(DirectDialer::default()));
        let clock = Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(0)));
        let (ends, drawn) = (disk(), Arc::clone(&carrier));
        let apps = ConnectorApps::new(engine, drawn, surfaces, dialer.clone(), clock, ends.clone(), crew.clone());
        let shared = SharedApps(Arc::clone(&apps));
        let (folder, chat) = (CanonicalDirectory::new("/work").unwrap(), SessionId::new("ses_1").unwrap());
        // Whether the next look at the icon has it asked for. This look does not.
        let icon_is_due = || {
            let icons = &mut lock(&apps.state).icons;
            let place = (&folder, "standin");
            let asks = icons.icon(place, "chart", false, (runs, apps.clock.monotonic())).1;
            asks.inspect(|engine| icons.nobody_asks(place, *engine)).is_some()
        };
        let end = || shared.tasks_of(&chat).remove(0).end;

        let (goes_on, waits) = mpsc::channel::<()>();
        let waits = Arc::new(Mutex::new(waits));
        for _ in 0..PLACES {
            let waits = Arc::clone(&waits);
            let work = move || {
                lock(&waits).recv().ok();
            };
            assert!(crew.begin(work, |_| ()), "it takes a place");
        }
        for _ in 0..2 {
            assert_eq!(shared.icon(&folder, "standin", "chart", false), None);
            assert!(icon_is_due());
        }
        assert!(shared.tasks_of(&chat).is_empty());
        shared
            .told(generation, ConnectorNews::TaskChanged { directory: String::from("/work"), task: Box::new(task()) });
        shared.end_task("k/t");
        assert_eq!(end(), TaskEnd::Failed, "the user hears that it does not work now");
        for _ in 0..2 {
            let due = apps.work.follow(runs, Instant::now());
            let [List { .. }, Reach { .. }, End { .. }, Keep] = &*due else { panic!("{due:?}") };
            apps.go_for(due);
        }
        shared.take_news();
        let view = view_in(WindowId::new(1), &McpAppViewId::new("ses_1/c1").unwrap()).unwrap();
        shared.show_views(&[ShownView { view: view.clone(), is_dark: false, room: None }]);
        assert_eq!(shared.view(&view).map(|view| view.stage()), Some(ViewStage::Failed(ViewFailure::Disconnected)));
        assert!(shared.take_news(), "the window hears of it");
        // Where the system draws no such page there is none that waits.
        if host_target() == HostTarget::MacOs {
            let page = McpAppBinding::start(view, Arc::from(b"<p>".to_vec()), Vec::new(), Vec::new(), dialer).unwrap();
            let surface = carrier.open_surface(&SurfaceSpec::McpAppSandbox(page), AccountEpoch::new(1)).unwrap();
            for _ in 0..2 {
                apps.hears(surface, r#"{ "jsonrpc": "2.0", "id": 1, "method": "ping" }"#);
                carrier.accept_app_message(surface).expect("the page may send the next one");
                carrier.return_app_credit(surface).unwrap();
            }
        }
        assert_eq!(crew.at_work(), PLACES, "nobody went for any of it");
        assert_eq!(ends.read().unwrap(), RawReadOutcome::Missing, "nor told the disk");

        drop(goes_on);
        let late = Instant::now() + Duration::from_secs(20);
        while crew.at_work() > 0 {
            assert!(Instant::now() < late, "the places are not free again");
            std::thread::yield_now();
        }
        // One of them calls the connector again and again, for as long as the application goes on.
        shared.show_views(&[]);
        let mut due = apps.work.follow(runs, Instant::now());
        // This engine has no pipe, so what it was to tell the connector is as due as before, after a while.
        due.retain(|due| !matches!(due, TaskErrand::End { .. }));
        assert!(crew.at_work() > 0 && due.is_empty(), "somebody goes for all of it: {due:?}");
        let asks = ConnectorQuestion::Tasks { session: String::from("ses_1") };
        assert_eq!(apps.ask(generation, &asks, &|| true), ConnectorAnswer::NotSent);
        shared.end_task("k/t");
        assert_eq!(end(), TaskEnd::Wanted);
        shared.icon(&folder, "standin", "chart", false);
        assert!(!icon_is_due(), "this one asks");
        assert_eq!(crew.stop_until(Instant::now() + Duration::from_secs(20)), 0, "all of them come back");
        let kept = apps.kept_ends().unwrap();
        assert!(String::from_utf8(kept).unwrap().contains(r#""taskId":"t""#), "the next process knows of the wish");
    }
}
