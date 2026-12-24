//! The wallet, an HTML preview and a document in a real window of the application: from the button or the file to a
//! page the system draws in the place the layout has for it, and back to nothing.
//!
//! The Production composition runs here with the servers of [`entrypoints`], and Rune runs a window that
//! opens without taking the keyboard. What is on the screen is asked of the page itself: the wallet
//! reports its size, whether it is visible and how often it was drawn. A preview has no way to say
//! anything, so the window says whether it has a view for it. `native_web_views` of the platform crate
//! reads the pixels of every profile.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/office_page.rs"]
mod office_page;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/supervised.rs"]
mod supervised;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration, EnginePurpose, WindowId};
use codepuppy_contracts::layout::{EngineStorageRoots, LayoutKey};
use codepuppy_desktop::composition::engine::EngineStart;
use codepuppy_desktop::composition::managed_engine::{EngineInstall, ManagedEngineActivator, ManagedEngineConfig};
use codepuppy_desktop::runtime::resource_registry::CancelFlag;
use codepuppy_desktop::{Surface, WindowShell};
use codepuppy_engine::{ManagedLimits, ManagedNodeRuntime};
use codepuppy_platform::{HostTarget, RootOwnership, host_target};
use codepuppy_preview::Command as PreviewCommand;
use codepuppy_ui::host::{AppHandle, Env};
use codepuppy_ui::{ChoiceLabel, Node, UiIntent};
use entrypoints::{PATIENCE, World, opened, sign_in};
use feature_account::{CLOSE_WALLET_COMMAND, FeatureAction, OPEN_WALLET_COMMAND};
use support::VIEWPORT;

const PREVIEW: &str = "a_preview_is_drawn_in_its_place_while_its_page_is_shown";
const DOCUMENT: &str = "a_document_is_laid_out_in_its_place_at_the_size_the_user_wants";
const WALLET: &str = "the_wallet_is_drawn_in_its_place_and_goes_with_its_window_and_its_account";

/// What the page keeps. Its text does not have it in one piece, so that no copy of the page is taken for it.
const KEPT: &str = "kept-by-the-wallet";
/// Keeps something and reports itself about every frame's length of time.
const PAGE: &str = "<!doctype html><script>
    const kept = 'kept-by-' + 'the-wallet';
    document.cookie = `page=${kept}; max-age=86400`;
    localStorage.setItem('page', kept);
    let drawn = 0;
    const count = () => { drawn++; requestAnimationFrame(count) };
    count();
    setInterval(() => fetch(`/beat/${document.visibilityState}/${innerWidth}/${innerHeight}/${drawn}`), 50);
    addEventListener('load', () => setTimeout(() => { location.href = 'https://elsewhere.example.com/pay' }, 300));
</script>";

fn main() {
    // No other system has a web view yet: there the wallet says that it cannot be shown.
    if host_target() != HostTarget::MacOs {
        return;
    }
    let (chosen, home) = supervised::begin(&[PREVIEW, DOCUMENT, WALLET]);
    if chosen.contains(&DOCUMENT) {
        package_the_office_page();
    }
    let world = World::new("web-view-shell");
    world.platform.state().wallet_page = PAGE.to_owned();
    std::fs::write(world.folder.path.join("report.html"), "<!doctype html><h1>Report</h1>").unwrap();
    let document = include_bytes!("../../crates/codepuppy-preview/samples/python-docx-filled.docx");
    std::fs::write(world.folder.path.join("filled.docx"), document).unwrap();
    std::fs::write(world.folder.path.join("none.docx"), "no document").unwrap();
    let instance = world.root.claim();
    let ownership = instance.ownership().clone();
    let composed = world.compose_on(world.engine.clone(), instance);
    let partitions = composed.composition.layout.path(LayoutKey::Partitions).to_path_buf();
    let host = composed.desktop_host(world.config(Some(world.directory())));
    // The first window has the folder of the user.
    let shell = host.open_window(Surface::Account);
    let mut headless = opened(host.open_window(Surface::Account).headless(VIEWPORT, Env::new(false, 2.0)));
    sign_in(&world, &mut headless, "account/sign-in", "acct_a");
    let other = entrypoints::id_of(&headless);
    let mut app = shell.app("Code Puppy (test)");
    // Behind the keyboard: whoever works on this computer goes on typing where they are.
    (app.accessory, app.open_inactive) = (true, true);
    let window = Window(app.handle());
    supervised::run_beside(vec![(
        if chosen.len() == 1 { chosen[0] } else { "a_preview_and_the_wallet" },
        Box::new(move || {
            if chosen.contains(&PREVIEW) {
                a_preview(&window);
            }
            if chosen.contains(&DOCUMENT) {
                a_document(&window);
            }
            if chosen.contains(&WALLET) {
                the_wallet(&world, &window, other, &partitions, &home, &ownership);
            }
        }),
    )]);
    app.run();
}

/// The window, for the thread that watches it.
struct Window(AppHandle<WindowShell>);

/// What the page last said of itself.
#[derive(Debug, Default, PartialEq)]
struct Beat {
    visible: bool,
    size: (u32, u32),
    drawn: u64,
}

impl Window {
    /// Has the window do `work` and waits for what it says.
    fn ask<T: Send + 'static>(&self, work: impl FnOnce(&mut WindowShell) -> T + Send + 'static) -> T {
        let (said, answer) = mpsc::channel();
        self.0.update(move |shell, _| drop(said.send(work(shell))));
        answer.recv_timeout(PATIENCE).unwrap()
    }

    fn press(&self, command: &'static str) {
        self.ask(move |shell| shell.host().account_intent(shell.window(), UiIntent::Command(command))).unwrap();
    }

    fn go(&self, surface: Surface) {
        self.ask(move |shell| shell.host().set_surface(shell.window(), surface));
    }

    /// Whether a view of the system is in the place of `region`, in the window and as large as the layout
    /// has it.
    fn draws_in(&self, region: &'static str) -> bool {
        self.ask(move |shell| {
            let slot = shell.native_slots().of(region);
            slot.is_some_and(|slot| slot.container.in_window() && slot.container.has_subviews())
        })
    }

    fn page_has(&self, key: &'static str) -> bool {
        self.ask(move |shell| shell.host().page(shell.window()).unwrap().find(key).is_some())
    }
}

fn beats(world: &World) -> Vec<Beat> {
    let state = world.platform.state();
    let beats = state.asked.iter().filter_map(|(line, _)| line.strip_prefix("GET /beat/"));
    let read = |beat: &str| {
        let parts: Vec<&str> = beat.split('/').collect();
        let number = |at: usize| parts[at].parse().unwrap();
        Beat { visible: parts[0] == "visible", size: (number(1), number(2)), drawn: u64::from(number(3)) }
    };
    beats.map(read).collect()
}

fn until(what: &str, mut holds: impl FnMut() -> bool) {
    let end = Instant::now() + PATIENCE;
    while !holds() {
        assert!(Instant::now() < end, "{what}");
        thread::sleep(Duration::from_millis(15));
    }
}

/// No page reports any more.
fn is_silent(world: &World) {
    thread::sleep(Duration::from_millis(400));
    let before = beats(world).len();
    thread::sleep(Duration::from_millis(400));
    assert_eq!(beats(world).len(), before, "a closed wallet does nothing");
}

fn storages(home: &Path) -> Vec<PathBuf> {
    let apps = std::fs::read_dir(home.join("Library/WebKit")).into_iter().flatten().flatten();
    let stores = apps.flat_map(|app| std::fs::read_dir(app.path().join("WebsiteDataStore")).into_iter().flatten());
    stores.flatten().map(|store| store.path()).collect()
}

/// EP-05: a command neither reads nor changes what the wallet has on the disk. In every tier but the one
/// without a fence it runs under this profile, which the home it lies in does not open: it is a temporary
/// folder here, and those are open.
fn is_closed_to_commands(world: &World, home: &Path, ownership: &RootOwnership) {
    let run = |profile: &str, script: String| {
        let command = Command::new("/usr/bin/sandbox-exec").args(["-p", profile, "/bin/sh", "-c", &script]).output();
        command.unwrap()
    };
    let free = |script: String| {
        let ran = run("(version 1)(allow default)", script);
        String::from_utf8_lossy(&ran.stdout).into_owned()
    };
    let library = home.join("Library");
    let cookies = || free(format!("grep -rl {KEPT} '{}'", library.display()));
    until("the cookie of the page is on the disk", || !cookies().is_empty());

    let this = std::env::current_exe().unwrap();
    let install = EngineInstall {
        runtime: ManagedNodeRuntime::Node(this.clone()),
        entry: this.clone(),
        fence_addon: this.clone(),
        ext_plugin: None,
        office_manifest: this,
    };
    let engine_home = Some(home.to_path_buf());
    let config = ManagedEngineConfig {
        install,
        home: engine_home,
        limits: ManagedLimits::DEFAULT,
        memory_inject_disabled: false,
    };
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let activator = ManagedEngineActivator::new(&world.root.layout(), &roots, config, ownership).unwrap();
    let start = EngineStart {
        purpose: EnginePurpose::Interactive,
        account_epoch: AccountEpoch::new(1),
        generation: EngineGeneration::new(1),
        cancel: CancelFlag::default(),
    };
    let profile = activator.spec(&start).unwrap().seatbelt_profile.unwrap();

    let files = free(format!("find '{}' -type f", library.display()));
    println!("the wallet keeps {} files, its cookie in {}", files.lines().count(), cookies().trim());
    assert!(files.lines().any(|file| file.contains("/LocalStorage/")), "{files}");
    for file in files.lines() {
        let read = run(&profile, format!("cat '{file}'"));
        assert!(!read.status.success() && read.stdout.is_empty(), "a command reads {file}");
        let written = run(&profile, format!("echo x >> '{file}'"));
        assert!(!written.status.success(), "a command writes {file}");
    }
    for store in storages(home) {
        let store = store.display();
        assert!(run(&profile, format!("ls '{store}'")).stdout.is_empty(), "a command lists {store}");
        assert!(!run(&profile, format!("echo x > '{store}/new'")).status.success(), "a command adds to {store}");
        let moved = run(&profile, format!("mv '{store}' '{}'", home.join("moved").display()));
        assert!(!moved.status.success(), "a command moves {store}");
    }
    let beside = home.join("notes");
    assert!(
        run(&profile, format!("echo x > '{0}' && cat '{0}'", beside.display())).status.success(),
        "all else is open"
    );
}

fn a_preview(window: &Window) {
    const REGION: &str = feature_workspace::PREVIEW_SURFACE_KEY;
    window.go(Surface::Workspace);
    let open = |shell: &mut WindowShell| {
        let action = feature_workspace::FeatureAction::OpenFile { path: String::from("report.html") };
        shell.host().workspace_action(shell.window(), action)
    };
    window.ask(open).unwrap();
    until("the report is drawn", || window.draws_in(REGION));
    window.go(Surface::Account);
    until("another page of the window hides it", || !window.draws_in(REGION));
    window.go(Surface::Workspace);
    until("and it is there again", || window.draws_in(REGION));
    window.ask(|shell| shell.host().preview_command(PreviewCommand::Close { window: shell.window() })).unwrap();
    until("closed, it is gone", || !window.draws_in(REGION));
    window.go(Surface::Account);
}

/// Puts the page that lays out documents where a package has it: this program is the application here.
fn package_the_office_page() {
    let runtimes = std::env::current_exe().unwrap().parent().unwrap().join("runtimes");
    std::fs::create_dir_all(&runtimes).unwrap();
    let page = runtimes.join("office-preview");
    if !page.exists() {
        std::os::unix::fs::symlink(office_page::office_page(), page).unwrap();
    }
}

/// A Word document of one page, laid out by the view. What is no document at all is not, and is said.
fn a_document(window: &Window) {
    const REGION: &str = feature_workspace::PREVIEW_SURFACE_KEY;
    const LAYING_OUT: &str = "workspace/preview-laying-out";
    window.go(Surface::Workspace);
    let open = |name: &str| {
        let action = feature_workspace::FeatureAction::OpenFile { path: name.to_owned() };
        window.ask(move |shell| shell.host().workspace_action(shell.window(), action)).unwrap();
    };
    let zoom = |command| {
        window.ask(move |shell| shell.host().workspace_intent(shell.window(), UiIntent::Command(command))).unwrap();
    };
    let size = || {
        window.ask(|shell| match shell.host().page(shell.window()).unwrap().find("workspace/preview-size") {
            Some(Node::Badge { label, .. }) => Some(label.clone()),
            _ => None,
        })
    };
    open("filled.docx");
    until("the document is laid out", || window.draws_in(REGION) && size().is_some() && !window.page_has(LAYING_OUT));
    zoom(feature_workspace::ZOOM_ACTUAL_COMMAND);
    zoom(feature_workspace::ZOOM_IN_COMMAND);
    until("it is larger", || size() == Some(ChoiceLabel::Text(String::from("110%"))));
    assert!(window.draws_in(REGION) && !window.page_has(LAYING_OUT), "nothing is laid out again for that");
    open("none.docx");
    until("what is no document is said", || window.page_has("workspace/preview-problem"));
    until("and has no view", || !window.draws_in(REGION));
    window.ask(|shell| shell.host().preview_command(PreviewCommand::Close { window: shell.window() })).unwrap();
    window.go(Surface::Account);
}

fn the_wallet(
    world: &World,
    window: &Window,
    other: WindowId,
    partitions: &Path,
    home: &Path,
    ownership: &RootOwnership,
) {
    let last = || beats(world).pop().unwrap_or_default();
    let status = || world.platform.count("GET /v1/cloud/account-status");
    let read_before = status();
    window.press(OPEN_WALLET_COMMAND);
    until("the page is as large as its place", || last().size.1 == 480 && last().size.0 != 800);
    assert!((600..960).contains(&last().size.0), "it is as wide as the page of the window: {:?}", last());
    until("the balance is read again after a page of the wallet", || status() > read_before);
    until("another website opens in the browser", || {
        world.browser.opened().last().is_some_and(|url| url == "https://elsewhere.example.com/pay")
    });

    is_closed_to_commands(world, home, ownership);

    // On a screen that is locked or asleep nothing is visible, whoever draws it.
    if last().visible {
        let before = last().drawn;
        until("it is drawn", || last().drawn > before + 5);
        window.go(Surface::Conversation);
        until("another page of the window hides it", || !last().visible);
        window.go(Surface::Account);
        until("and it is there again as it was", || last().visible);
        assert_eq!(world.platform.count("GET /wallet"), 1, "without being loaded again");
    } else {
        println!("the screen shows no window now: only the place of the wallet was looked at");
    }

    assert!(window.page_has("account/wallet-address"));
    let read_before = status();
    window.press(CLOSE_WALLET_COMMAND);
    assert!(!window.page_has("account/wallet-address"));
    until("the balance is read again after the wallet", || status() > read_before);
    is_silent(world);

    window.press(OPEN_WALLET_COMMAND);
    until("it opens again", || world.platform.count("GET /wallet") == 2);
    window.ask(|shell| shell.host().close_window(shell.window()));
    is_silent(world);

    // Signed out, from whichever window, nothing of the account is left on the disk.
    assert_eq!((storages(home).len(), std::fs::read_dir(partitions).unwrap().count()), (1, 1));
    window
        .ask(move |shell| {
            let epoch = shell.host().account_snapshot().unwrap().epoch;
            shell.host().account_action(other, FeatureAction::SignOut { epoch })
        })
        .unwrap();
    until("its partition is gone", || std::fs::read_dir(partitions).unwrap().count() == 0);
    assert_eq!(storages(home), Vec::<PathBuf>::new());
}
