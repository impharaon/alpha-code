//! The window of a launch the application does not answer: it runs already and stands still. Nothing of
//! the data root is composed meanwhile, for that is the other process's. The launch goes on behind the
//! window, always the same one: the process takes it once it goes on, and this window ends with that; or it
//! lets go of the data root, and this process becomes the application, with the folder and the links that
//! nobody took yet.

use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use codepuppy_platform::{HandedLaunch, InstanceClaim, PendingLaunch, RunningInstance, claim_instance};
use codepuppy_ui::host::{App, AppHandle, AppSpec, Cx, El, Tx, WindowSpec, open_window};
use codepuppy_ui::{
    DesktopTheme, I18nCatalog, Locale, Message, Node, RenderContext, ThemeChoice, UiIntent, dress_app, name_menus,
    render_node,
};

use crate::bootstrap::{FirstWindow, LaunchError, WINDOW_TITLE};

/// Size of the window, in points.
const WAITING_SIZE: (f32, f32) = (400.0, 160.0);

/// Font size of a window that knows no settings.
const FONT_SIZE: u32 = 14;

/// Key of the button that gives up, and the command it names.
pub const QUIT: &str = "app/waiting-quit";

/// How long the launch goes on between two looks whether anybody still waits for it.
const GOES_ON_FOR: Duration = Duration::from_secs(60);

/// Makes the first window out of the place this process has now, the launch nobody took yet and the links that
/// came since.
pub type Opens = Box<dyn FnOnce(RunningInstance, HandedLaunch, Vec<String>) -> Result<FirstWindow, LaunchError>>;

/// What became of the launch, from the thread it goes on.
type Heard = io::Result<InstanceClaim>;

/// State of the window.
pub struct WaitingWindow {
    data_root: PathBuf,
    opens: Option<Opens>,
    /// What is on its way to the process that has the data root. Once that acts on it nobody else does.
    on_its_way: HandedLaunch,
    /// The links the operating system handed this process since.
    links: Vec<String>,
    heard: Receiver<Heard>,
    hears: Sender<Heard>,
    itself: Arc<OnceLock<AppHandle<WaitingWindow>>>,
    /// The launch was handed over or failed, or the user gives up.
    over: bool,
    failed: Arc<Mutex<Option<LaunchError>>>,
}

impl WaitingWindow {
    /// The window of `launch`, which is `pending` on `data_root`. `opens` is called once the root is this
    /// process's.
    pub fn new(data_root: PathBuf, launch: HandedLaunch, pending: PendingLaunch, opens: Opens) -> Self {
        let (hears, heard) = mpsc::channel();
        let waiting = Self {
            data_root,
            opens: Some(opens),
            on_its_way: launch,
            links: Vec::new(),
            heard,
            hears,
            itself: Arc::default(),
            over: false,
            failed: Arc::default(),
        };
        waiting.go_on(move || Ok(InstanceClaim::Unanswered(pending)));
        waiting
    }

    /// Shows the window until the launch is handed over, the application that opened from it has quit, or
    /// the user gives up.
    pub(crate) fn run(self, title: &'static str) -> Result<(), LaunchError> {
        let failed = Arc::clone(&self.failed);
        self.app(title).run();
        let failed = failed.lock().unwrap_or_else(PoisonError::into_inner).take();
        failed.map_or(Ok(()), Err)
    }

    /// The Rune application of the window.
    pub fn app(self, title: &'static str) -> App<WaitingWindow> {
        name_menus(Locale::default());
        let itself = Arc::clone(&self.itself);
        let mut spec = AppSpec::without_init(title, WAITING_SIZE, view);
        spec.min_size = Some(WAITING_SIZE);
        spec.poll = Some(poll);
        let app = dress_app(spec.with_state(self))
            .standard_menus()
            .on_open_url(|waiting, link, _| waiting.links.push(link.to_owned()))
            .args(Vec::new());
        itself.set(app.handle()).ok();
        app
    }

    /// Goes on with `launch` on a thread of its own, until it is decided.
    fn go_on(&self, launch: impl FnOnce() -> Heard + Send + 'static) {
        let (hears, itself) = (self.hears.clone(), Arc::clone(&self.itself));
        let waits = std::thread::Builder::new().name(String::from("waiting-launch")).spawn(move || {
            let mut heard = launch();
            while let Ok(InstanceClaim::Unanswered(pending)) = heard {
                heard = pending.go_on(GOES_ON_FOR);
            }
            hears.send(heard).ok();
            if let Some(window) = itself.get() {
                window.wake();
            }
        });
        if let Err(error) = waits {
            self.hears.send(Err(error)).ok();
        }
    }

    fn fail(&mut self, error: LaunchError) {
        *self.failed.lock().unwrap_or_else(PoisonError::into_inner) = Some(error);
        self.over = true;
    }

    fn take(&mut self, heard: Heard, tx: &mut Tx) {
        match heard {
            Ok(InstanceClaim::First(instance)) => {
                let Some(opens) = self.opens.take() else { return };
                match opens(instance, std::mem::take(&mut self.on_its_way), std::mem::take(&mut self.links)) {
                    Ok(first) => {
                        match first {
                            Ok(app) => open_window(WindowSpec::from_app("application", app)),
                            Err(window) => {
                                let window = window.ends_with(&self.failed).app(WINDOW_TITLE);
                                open_window(WindowSpec::from_app("recovery", window))
                            }
                        };
                        tx.close_window();
                    }
                    Err(error) => self.fail(error),
                }
            }
            Ok(InstanceClaim::HandedOver) if self.links.is_empty() => self.over = true,
            Ok(InstanceClaim::HandedOver) => {
                // They came after the launch was on its way, so they are one of their own.
                let launch = HandedLaunch { workspace: None, deep_links: std::mem::take(&mut self.links) };
                self.on_its_way = launch.clone();
                let data_root = self.data_root.clone();
                self.go_on(move || claim_instance(&data_root, &launch, GOES_ON_FOR));
            }
            Ok(InstanceClaim::Unanswered(pending)) => self.go_on(move || Ok(InstanceClaim::Unanswered(pending))),
            Err(error) => self.fail(LaunchError::DataRoot(error.to_string())),
        }
    }
}

fn poll(waiting: &mut WaitingWindow, _seconds: f64, tx: &mut Tx) -> bool {
    if let Ok(heard) = waiting.heard.try_recv() {
        waiting.take(heard, tx);
    }
    if waiting.over {
        tx.quit();
    }
    false
}

fn view(_: &WaitingWindow, cx: &mut Cx<WaitingWindow>) -> El {
    let theme = DesktopTheme::for_env(ThemeChoice::System, cx.env(), FONT_SIZE);
    theme.dress(cx);
    let catalog = I18nCatalog::new(Locale::default());
    let quit = Node::Button { key: QUIT, message: Message::AppQuit.key(), command: QUIT, enabled: true };
    let says = Node::Column {
        key: "app/waiting",
        children: vec![
            Node::Alert { key: "app/waiting-status", message: Message::AppNotResponding.key() },
            Node::Row { key: "app/waiting-actions", children: vec![quit] },
        ],
    };
    let context = RenderContext { catalog: &catalog, theme: &theme };
    render_node(&says, context, |waiting: &mut WaitingWindow, _: UiIntent| {
        waiting.over = true;
        if let Some(window) = waiting.itself.get() {
            window.wake();
        }
    })
    .h_full()
    .padding(theme.space(4))
    .fill(theme.palette.canvas.color())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Instant;

    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout};
    use codepuppy_platform::{ArrivedLaunch, RootOwnership, claim_root, prepare_channel_root};
    use codepuppy_ui::host::{Env, Runtime};

    use super::*;
    use crate::HostEnvironment;

    const LINK: &str = "codepuppy://settings?section=memory";

    struct Root(PathBuf);

    impl Root {
        fn new() -> Self {
            let name = HostEnvironment::system(|_| None).ids.mint_request_id().unwrap();
            let root = Self(std::env::temp_dir().join(format!("cp-waiting-{}", name.as_str())));
            let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root.0.clone()).unwrap() };
            prepare_channel_root(&layout).unwrap();
            root
        }

        /// The process that has it and answers nobody.
        fn held(&self) -> RootOwnership {
            claim_root(&self.0).unwrap().expect("nobody has it")
        }

        /// [`first`], which waits for whoever has it.
        fn launch(&self) -> PendingLaunch {
            match claim_instance(&self.0, &first(), Duration::ZERO).unwrap() {
                InstanceClaim::Unanswered(pending) => pending,
                decided => panic!("another process has the data root: {decided:?}"),
            }
        }
    }

    /// What the window was opened for.
    fn first() -> HandedLaunch {
        HandedLaunch { workspace: Some(String::from("/asked")), deep_links: vec![String::from("codepuppy://chat")] }
    }

    /// What reached `running`, which acts on it.
    fn act(running: &RunningInstance) -> Vec<HandedLaunch> {
        let acts = |ArrivedLaunch { launch, receipt }| {
            receipt.acted();
            launch
        };
        running.take_launches().into_iter().map(acts).collect()
    }

    /// What the application is opened with, once it is. It fails here: a real one is `bootstrap`'s.
    type Opened = Rc<RefCell<Vec<(bool, HandedLaunch, Vec<String>)>>>;

    struct Shown {
        rt: Runtime<WaitingWindow>,
        link: fn(&mut WaitingWindow, &str, &mut Tx),
        opened: Opened,
    }

    impl Shown {
        fn new(root: &Root, pending: PendingLaunch) -> Self {
            let opened = Opened::default();
            let (noted, path) = (Rc::clone(&opened), root.0.clone());
            let opens = move |instance: RunningInstance, launch, links| {
                noted.borrow_mut().push((instance.ownership().is_of(&path), launch, links));
                Err(LaunchError::EmptyFrame)
            };
            let app = WaitingWindow::new(root.0.clone(), first(), pending, Box::new(opens)).app("Code Puppy (test)");
            let link = app.on_open_url.expect("a link reaches the window");
            let mut rt = app.headless_runtime(WAITING_SIZE, Env::new(false, 2.0));
            rt.frame(0.0);
            Self { rt, link, opened }
        }

        fn drawn_until(&mut self, what: &str, done: impl Fn(&WaitingWindow) -> bool) {
            let deadline = Instant::now() + Duration::from_secs(20);
            while !done(&self.rt.state) {
                assert!(Instant::now() < deadline, "{what} did not happen");
                self.rt.frame(0.1);
                std::thread::sleep(Duration::from_millis(2));
            }
        }

        fn failure(&self) -> Option<String> {
            self.rt.state.failed.lock().unwrap().as_ref().map(ToString::to_string)
        }
    }

    #[test]
    fn a_launch_that_nobody_answers_says_so_and_can_be_given_up() {
        let root = Root::new();
        let _held = root.held();
        let mut shown = Shown::new(&root, root.launch());
        let drawn = shown.rt.elements();
        let shows = |key: &str| drawn.iter().any(|element| element.key.as_deref() == Some(key));
        assert!(shows("app/waiting-status") && shows(QUIT), "{drawn:?}");
        let (width, height) = WAITING_SIZE;
        for [x, y, w, h] in drawn.iter().map(|element| element.rect) {
            assert!(x >= 0.0 && y >= 0.0 && x + w <= width && y + h <= height, "cut off: {drawn:?}");
        }
        for _ in 0..20 {
            shown.rt.frame(0.1);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!shown.rt.state.over && shown.opened.borrow().is_empty(), "nobody let go of the data root");
        let (x, y) = shown.rt.find(QUIT).expect("there is a way to quit");
        shown.rt.pointer_down(x, y);
        shown.rt.pointer_up(x, y);
        shown.drawn_until("the end", |waiting| waiting.over);
        assert!(shown.opened.borrow().is_empty());
    }

    #[test]
    fn it_becomes_the_application_once_with_the_links_that_came_and_a_failed_start_is_told() {
        let root = Root::new();
        let held = root.held();
        let mut shown = Shown::new(&root, root.launch());
        let link = shown.link;
        shown.rt.update(|waiting, tx| link(waiting, LINK, tx));
        assert!(shown.opened.borrow().is_empty());
        drop(held);
        shown.drawn_until("the application", |waiting| waiting.over);
        assert_eq!(*shown.opened.borrow(), [(true, first(), vec![String::from(LINK)])]);
        assert_eq!(shown.failure(), Some(LaunchError::EmptyFrame.to_string()));
    }

    #[test]
    fn a_process_that_goes_on_takes_the_launch_and_what_came_later() {
        let root = Root::new();
        let InstanceClaim::First(running) = claim_instance(&root.0, &HandedLaunch::default(), Duration::ZERO).unwrap()
        else {
            panic!("nobody has the data root")
        };
        let mut shown = Shown::new(&root, root.launch());
        let link = shown.link;
        shown.rt.update(|waiting, tx| link(waiting, LINK, tx));
        let mut taken = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(20);
        while !shown.rt.state.over {
            assert!(Instant::now() < deadline, "{taken:?}");
            taken.extend(act(&running).into_iter().map(|launch| launch.deep_links));
            shown.rt.frame(0.1);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(taken, [vec![String::from("codepuppy://chat")], vec![String::from(LINK)]]);
        assert!(shown.opened.borrow().is_empty() && shown.failure().is_none());
    }

    /// The process took the first launch and ends before it takes the link that came later: that one, and the
    /// ones after it, are what the application opens with.
    #[test]
    fn it_becomes_the_application_with_what_nobody_took_and_nothing_else() {
        const AFTER: &str = "codepuppy://chat?prompt=after";
        let root = Root::new();
        let InstanceClaim::First(running) = claim_instance(&root.0, &HandedLaunch::default(), Duration::ZERO).unwrap()
        else {
            panic!("nobody has the data root")
        };
        let (woken, wakes) = mpsc::channel();
        running.on_launch(move || {
            woken.send(()).ok();
        });
        let mut shown = Shown::new(&root, root.launch());
        let link = shown.link;
        shown.rt.update(|waiting, tx| link(waiting, LINK, tx));
        wakes.recv_timeout(Duration::from_secs(20)).unwrap();
        assert_eq!(act(&running), [first()]);
        shown.drawn_until("the second way", |waiting| waiting.links.is_empty());
        wakes.recv_timeout(Duration::from_secs(20)).expect("the link is on its way");
        shown.rt.update(|waiting, tx| link(waiting, AFTER, tx));
        drop(running);
        shown.drawn_until("the application", |waiting| waiting.over);
        let later = HandedLaunch { workspace: None, deep_links: vec![String::from(LINK)] };
        assert_eq!(*shown.opened.borrow(), [(true, later, vec![String::from(AFTER)])]);
    }
}
