//! The wallet, an HTML preview and a document in real windows of the application: from the button or the file to a
//! page the system draws in the place the layout has for it, and back to nothing. And an answer, whose formula and
//! diagram a page off the screen draws and whose picture is loaded.
//!
//! The Production composition runs here with the servers of [`entrypoints`], and Rune runs a window that
//! opens without taking the keyboard. What is on the screen is asked of the page itself: the wallet
//! reports its size, whether it is visible and how often it was drawn. A preview has no way to say
//! anything, so the window says whether it has a view for it. `native_web_views` of the platform crate
//! reads the pixels of every profile.
//!
//! Whoever works on this computer sees nothing of it: the windows stay behind all others, unless
//! `CODEPUPPY_WINDOW_ON_SCREEN` asks for them. And the system draws no window while the screen is locked. What only a
//! window on a screen shows is not proven either way: the case is `ignored` and says what it did prove, and nothing
//! counts it as passed.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/drawing_page.rs"]
mod drawing_page;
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
#[path = "../support/screen.rs"]
mod screen;
#[path = "../support/supervised.rs"]
mod supervised;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::cell::RefCell;
use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, exit};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration, EnginePurpose, WindowId};
use codepuppy_contracts::layout::{EngineStorageRoots, LayoutKey};
use codepuppy_desktop::composition::engine::EngineStart;
use codepuppy_desktop::composition::managed_engine::{EngineInstall, ManagedEngineActivator, ManagedEngineConfig};
use codepuppy_desktop::runtime::resource_registry::CancelFlag;
use codepuppy_desktop::{HostError, Surface, WALLET_SIZE, WindowShell};
use codepuppy_engine::{ManagedLimits, ManagedNodeRuntime};
use codepuppy_platform::web_surface::web_view_stores;
use codepuppy_platform::{HostTarget, RootOwnership, host_target};
use codepuppy_preview::{Command as PreviewCommand, PageZoom, PreviewBody, PreviewStatus, ReadyPreview};
use codepuppy_ui::UiIntent;
use codepuppy_ui::host::{App, AppHandle, ElementInfo, Env, Runtime};
use codepuppy_workspace::{ClearLevel, ClearPhase};
use entrypoints::{LOST_PAGE, PATIENCE, World, opened, ready_to_chat, send, sign_in};
use feature_account::wallet::{AGAIN_COMMAND, WALLET_VIEW_KEY};
use feature_account::{FeatureAction, WebPage};
use supervised::{is_screen_locked, is_unseen};
use support::VIEWPORT;

const PREVIEW: &str = "a_preview_is_drawn_in_its_place_while_its_page_is_shown";
const DOCUMENT: &str = "a_document_is_laid_out_in_its_place_at_the_size_the_user_wants";
const WALLET: &str = "the_wallet_is_drawn_in_a_window_of_its_own_and_goes_with_that_and_its_account";
const QUITS: &str = "quitting_right_after_the_sign_out_leaves_nothing_of_the_wallet";
const STAYS: &str = "a_wallet_the_system_did_not_give_up_goes_while_the_application_stays_open";
const FAILS: &str = "a_wallet_that_does_not_load_says_so_and_loads_when_it_is_asked_for_again";
const CLEARS: &str = "a_clear_leaves_nothing_the_system_keeps_of_the_wallet_or_says_that_it_does";
const DRAWS: &str = "an_answer_has_its_formula_and_its_diagram_drawn_by_the_packaged_libraries";
/// The button of the window of the wallet that asks for its page again.
const AGAIN: &str = "wallet/page:retry";
/// Names the case an application of its own is for, which ends itself. These need no window anybody sees.
const ALONE: &str = "CODEPUPPY_WEB_VIEW_TEST_ALONE";

/// What the wallet is proven to do on a locked screen: all but that it is drawn, and where.
const UNSEEN_WALLET: &str = "it has a window of its own, its page loads, opens other websites in the browser and \
    has the balance read again, no command reads or changes what it keeps, and it goes with its window and its account";

/// What the page keeps. Its text does not have it in one piece, so that no copy of the page is taken for it.
const KEPT: &str = "kept-by-the-wallet";
/// Keeps something and reports itself about every frame's length of time.
const PAGE: &str = "<!doctype html><title>Wallet</title><script>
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
    let (mut chosen, home) =
        supervised::begin_as(&[QUITS, STAYS, FAILS, CLEARS, DRAWS, PREVIEW, DOCUMENT, WALLET], as_an_application);
    supervised::behind_the_others(&home);
    if !is_screen_locked() {
        supervised::driver::with_the_driver(&home);
    }
    match std::env::var(ALONE).as_deref() {
        Ok(QUITS) => return signs_out_and_quits(&home),
        Ok(STAYS) => return signs_out_and_stays(&home),
        Ok(FAILS) => return opens_a_wallet_twice(),
        Ok(CLEARS) => return clears_the_data(&home),
        Ok(DRAWS) => return draws_an_answer(),
        _ => {}
    }
    for alone in [QUITS, STAYS, FAILS, CLEARS, DRAWS] {
        if !chosen.contains(&alone) {
            continue;
        }
        // In a home of its own: a wallet it leaves is not counted in the cases after it.
        let home = home.join(alone);
        std::fs::create_dir_all(&home).unwrap();
        let mut program = Command::new(std::env::current_exe().unwrap());
        let ended = supervised::at_home(&mut program, &home).env(ALONE, alone).args([alone]).status().unwrap();
        assert!(ended.success(), "{alone}: {ended}");
        // An application that ended says nothing any more: this run looks at what it left.
        assert!(alone != QUITS || storages(&home).is_empty(), "the wallet of an account that is gone");
        println!("test {alone} ... ok");
        chosen.retain(|case| *case != alone);
    }
    if chosen.is_empty() {
        return;
    }
    if chosen.contains(&DOCUMENT) {
        package_page("office-page", &office_page::office_page());
    }
    let Started { world, app, window, other, partitions, ownership } = Started::now();
    supervised::run_beside(vec![(
        if chosen.len() == 1 { chosen[0] } else { "a_preview_and_the_wallet" },
        Box::new(move || {
            let mut looked = Vec::new();
            if chosen.contains(&PREVIEW) {
                looked.push((PREVIEW, a_preview(&window), "nothing of it"));
            }
            if chosen.contains(&DOCUMENT) {
                looked.push((DOCUMENT, a_document(&window), "a view of the system gets the document"));
            }
            if chosen.contains(&WALLET) {
                let seen = the_wallet(&world, &window, other, &partitions, &home, &ownership);
                looked.push((WALLET, seen, UNSEEN_WALLET));
            }
            if looked.iter().all(|(_, seen, _)| *seen) && !is_unseen() {
                return;
            }
            let why = if is_unseen() { "its windows were behind all others" } else { "the screen is locked" };
            for (name, seen, proven) in looked {
                let proven = if seen { "all of it, but on no screen" } else { proven };
                let without_a_window = format!("ignored, {why}; proven: {proven}");
                println!("test {name} ... {}", if seen && !is_unseen() { "ok" } else { &without_a_window });
            }
            exit(0);
        }),
    )]);
    app.run();
}

/// The application with an account that is signed in, before its window is there.
struct Started {
    world: World,
    app: App<WindowShell>,
    window: Window,
    /// A window without a place on the screen.
    other: WindowId,
    partitions: PathBuf,
    ownership: RootOwnership,
}

impl Started {
    fn now() -> Self {
        let world = World::new("web-view-shell");
        world.platform.state().wallet_page = PAGE.to_owned();
        std::fs::write(world.folder.path.join("report.html"), "<!doctype html><h1>Report</h1>").unwrap();
        let document = include_bytes!("../../crates/codepuppy-preview/samples/python-docx-filled.docx");
        std::fs::write(world.folder.path.join("filled.docx"), document).unwrap();
        std::fs::write(world.folder.path.join("none.docx"), "no document").unwrap();
        let film = include_bytes!("../samples/platform-sample.mp4");
        std::fs::write(world.folder.path.join("film.mp4"), film).unwrap();
        std::fs::write(world.folder.path.join("none.mp4"), &film[..64]).unwrap();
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
        Self { world, app, window, other, partitions, ownership }
    }
}

/// Runs `app` while `watch` uses it, which ends this process.
fn run_while(app: App<WindowShell>, watch: impl FnOnce() + Send + 'static) {
    thread::spawn(move || {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(watch)).is_err() {
            std::process::exit(101);
        }
    });
    app.run();
}

/// The user signs out and quits at once: the last thing this process does.
fn signs_out_and_quits(home: &Path) {
    let Started { world, app, window, .. } = Started::now();
    let home = home.to_path_buf();
    run_while(app, move || {
        window.press(WebPage::TopUp.command());
        until("the page was loaded", || !beats(&world).is_empty());
        until("and keeps something on the disk", || files_with(&home.join("Library"), KEPT) > 0);
        window.0.update(|shell, tx| {
            let epoch = shell.host().account_snapshot().unwrap().epoch;
            shell.host().account_action(shell.window(), FeatureAction::SignOut { epoch }).unwrap();
            tx.quit();
        });
        // The platform of the test answers to the end.
        thread::sleep(PATIENCE);
        panic!("the application did not end");
    });
}

/// The system cannot remove what it keeps of the wallet as the user signs out. The application stays open, and
/// some seconds after the system can it is gone, though nobody touches anything.
fn signs_out_and_stays(home: &Path) {
    let Started { world, app, window, partitions, .. } = Started::now();
    let library = home.join("Library");
    run_while(app, move || {
        window.press(WebPage::TopUp.command());
        until("the page was loaded", || !beats(&world).is_empty());
        until("and keeps something on the disk", || files_with(&library, KEPT) > 0);
        let stores = web_view_stores(&partitions).unwrap();
        assert!(stores.len() == 1 && stores[0].starts_with(&library), "{stores:?}");
        let allow = |mode| std::fs::set_permissions(&stores[0], Permissions::from_mode(mode)).unwrap();
        allow(0o500);
        window
            .ask(|shell| {
                let epoch = shell.host().account_snapshot().unwrap().epoch;
                shell.host().account_action(shell.window(), FeatureAction::SignOut { epoch })
            })
            .unwrap();
        until("nobody could remove it", || {
            window.ask(|shell| !shell.host().epoch_log().last().unwrap().wiped.failures.is_empty())
        });
        assert_eq!(web_view_stores(&partitions).unwrap(), stores);
        allow(0o700);
        // The clock of the application is one of the test.
        world.clock.advance_millis(10_000);
        until("it goes by itself", || web_view_stores(&partitions).unwrap().is_empty());
        assert_eq!((files_with(&library, KEPT), storages_in(&library)), (0, Vec::new()));
        std::process::exit(0);
    });
}

/// The connection ends before the page is there; the user reads that and has it asked for again.
fn opens_a_wallet_twice() {
    let Started { world, app, window, .. } = Started::now();
    run_while(app, move || {
        world.platform.state().wallet_page = LOST_PAGE.to_owned();
        window.press(WebPage::TopUp.command());
        until("its window says that the page did not come", || window.wallet_has(AGAIN));
        // The user goes on before the page has all it asked for, as with a slow picture.
        world.platform.state().wallet_page = format!("{PAGE}<img src='/held'>");
        window.ask(|shell| {
            let wallet = shell.host().open_wallet().unwrap().window();
            shell.host().wallet_intent(wallet, UiIntent::Command(AGAIN_COMMAND));
        });
        assert!(!window.wallet_has(AGAIN), "it is on its way");
        until("the page is there", || !beats(&world).is_empty());

        // Another page of it does not come: the one that is there stays, below what is said of it.
        world.platform.state().wallet_page = LOST_PAGE.to_owned();
        until("its window has the page", || window.wallet_has(WALLET_VIEW_KEY));
        window.press(WebPage::Plans.command());
        until("its window says that this page did not come", || window.wallet_has(AGAIN));
        assert!(window.wallet_has(WALLET_VIEW_KEY));
        let before = beats(&world).len();
        until("the page before goes on", || beats(&world).len() > before + 2);
        std::process::exit(0);
    });
}

/// How large each window is that this program shows for the pages of the website, with its title bar. The
/// system counts them on a locked screen as well.
fn wallet_windows() -> Vec<(u32, u32)> {
    const SIZES: &str = "ObjC.import('CoreGraphics'); function run([pid]) {
        const all = ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo(0, 0)));
        const shown = all.filter(w => w.kCGWindowOwnerPID == pid && w.kCGWindowIsOnscreen && w.kCGWindowAlpha == 1);
        return JSON.stringify(shown.map(w => [w.kCGWindowBounds.Width, w.kCGWindowBounds.Height]));
    }";
    let pid = std::process::id().to_string();
    let listed = Command::new("/usr/bin/osascript").args(["-l", "JavaScript", "-e", SIZES, &pid]).output().unwrap();
    let sizes: Vec<(u32, u32)> = serde_json::from_slice(&listed.stdout).unwrap();
    sizes.into_iter().filter(|(width, _)| *width == WALLET_SIZE.0 as u32).collect()
}

/// The user clears all data with the wallet open, first while the system cannot remove what it keeps of it.
fn clears_the_data(home: &Path) {
    let Started { world, app, window, partitions, .. } = Started::now();
    let library = home.join("Library");
    run_while(app, move || {
        window.press(WebPage::TopUp.command());
        until("the page was loaded", || !beats(&world).is_empty());
        until("and keeps something on the disk", || files_with(&library, KEPT) > 0);
        let stores = web_view_stores(&partitions).unwrap();
        assert_eq!(stores.len(), 1);
        assert!(stores[0].starts_with(&library), "no storage but those of this home: {stores:?}");
        // The storage of another data root, which this one knows nothing of.
        let other = stores[0].with_file_name("00000000-0000-8000-8000-000000000000");
        std::fs::create_dir(&other).unwrap();

        let allow = |mode| std::fs::set_permissions(&stores[0], Permissions::from_mode(mode)).unwrap();
        // What became of the clear and what is on the disk at that moment.
        let clear = || {
            window.ask(|shell| shell.host().clear_as_asked(shell.window(), ClearLevel::Data)).unwrap();
            let mut ended = None;
            until("the end of the clear", || {
                let partitions = partitions.clone();
                ended = window.ask(move |shell| {
                    let phase = shell.host().clear_phase();
                    let is_over = matches!(phase, ClearPhase::Completed { .. } | ClearPhase::Aborted { .. });
                    is_over
                        .then(|| (matches!(phase, ClearPhase::Completed { .. }), web_view_stores(&partitions).unwrap()))
                });
                ended.is_some()
            });
            ended.unwrap()
        };
        allow(0o500);
        assert_eq!(clear(), (false, stores.clone()), "it is there and nobody says that it is gone");
        assert!(!partitions.exists(), "the rest of the data went");
        until("the window says so", || {
            window.ask(|shell| shell.host().job_error(shell.window()))
                == Some(HostError::ClearStayed(codepuppy_desktop::application::ClearLeftBehind {
                    wallet: true,
                    ..Default::default()
                }))
        });
        allow(0o700);
        assert_eq!(clear(), (true, Vec::new()), "it is gone as the window says that all is");
        assert_eq!((files_with(&library, KEPT), storages_in(&library)), (0, vec![other.clone()]));
        std::process::exit(0);
    });
}

/// How many files below `folder` hold `text`.
fn files_with(folder: &Path, text: &str) -> usize {
    let found = Command::new("/usr/bin/grep").args(["-rl", text]).arg(folder).output().unwrap().stdout;
    String::from_utf8_lossy(&found).lines().count()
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

    /// Whether the window of the wallet is open and shows `key`.
    fn wallet_has(&self, key: &'static str) -> bool {
        self.ask(move |shell| {
            let wallet = shell.host().open_wallet().map(|wallet| wallet.window());
            let page = wallet.and_then(|wallet| shell.host().wallet_page(wallet));
            page.is_some_and(|page| page.find(key).is_some())
        })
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

/// Waits until a drawn window shows `what`, which it has to on a screen. On a locked one this is not looked at, and
/// returns `false`. Behind the other windows it is, and what does not come there is only said.
fn shows(what: &str, mut holds: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + PATIENCE;
    while !holds() {
        if is_screen_locked() {
            return false;
        }
        if Instant::now() > end {
            assert!(is_unseen(), "{what}");
            println!("not seen behind the other windows: {what}");
            return false;
        }
        thread::sleep(Duration::from_millis(50));
    }
    true
}

/// No page reports any more.
fn is_silent(world: &World) {
    thread::sleep(Duration::from_millis(400));
    let before = beats(world).len();
    thread::sleep(Duration::from_millis(400));
    assert_eq!(beats(world).len(), before, "a closed wallet does nothing");
}

fn storages(home: &Path) -> Vec<PathBuf> {
    storages_in(&home.join("Library"))
}

fn storages_in(library: &Path) -> Vec<PathBuf> {
    let apps = std::fs::read_dir(library.join("WebKit")).into_iter().flatten().flatten();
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
    codepuppy_desktop::EngineActivatorPort::call_models_as(
        &activator,
        std::sync::Arc::new(codepuppy_desktop::composition::account_link::AccountLink::default()),
    );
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

/// Returns whether all of it was looked at.
fn a_preview(window: &Window) -> bool {
    const REGION: &str = feature_workspace::PREVIEW_SURFACE_KEY;
    window.go(Surface::Workspace);
    let open = |shell: &mut WindowShell| {
        let action = feature_workspace::FeatureAction::OpenFile { path: String::from("report.html") };
        shell.host().workspace_action(shell.window(), action)
    };
    window.ask(open).unwrap();
    let mut seen = shows("the report is drawn", || window.draws_in(REGION));
    if seen {
        window.go(Surface::Account);
        seen = shows("another page of the window hides it", || !window.draws_in(REGION));
        window.go(Surface::Workspace);
        seen = seen && shows("and it is there again", || window.draws_in(REGION));
    }
    window.ask(|shell| shell.host().preview_command(PreviewCommand::Close { window: shell.window() })).unwrap();
    seen = seen && shows("closed, it is gone", || !window.draws_in(REGION));
    window.go(Surface::Account);
    seen
}

/// This program as that of an application in `home`: one that is part of none shows no document as it is laid out.
fn as_an_application(home: &Path) -> Command {
    let program = home.join("Check.app/Contents/MacOS/Check");
    std::fs::create_dir_all(program.parent().unwrap()).unwrap();
    std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    let mut run = Command::new(program);
    // The system moves no animation on while the display is off: a window would stay as small as it begins to open.
    run.args(["-NSAutomaticWindowAnimationsEnabled", "NO"]);
    run
}

/// Puts the `files` of a page of the application where a package has them.
fn package_page(name: &str, files: &Path) {
    let contents = std::env::current_exe().unwrap().ancestors().nth(2).unwrap().to_path_buf();
    let engine = contents.join("Resources/runtimes/engine");
    std::fs::create_dir_all(&engine).unwrap();
    std::os::unix::fs::symlink(files, engine.join(name)).unwrap();
}

thread_local! {
    /// The window with the chat, which has no place on the screen. The thread that draws has it.
    static CHAT: RefCell<Option<Runtime<WindowShell>>> = const { RefCell::new(None) };
}

/// The assistant answers with a formula, a diagram and a picture. The application finds the libraries in its package
/// and has a page of the system draw the first two, off the screen, and the answer has all of them where their source
/// stood.
fn draws_an_answer() {
    const CAT: &[u8] = include_bytes!("../../crates/codepuppy-preview/samples/pillow-rgb.png");
    package_page("drawing-page", &drawing_page::drawing_libraries());
    let world = World::new("web-view-answer");
    world.platform.state().catalog.insert("pictures/cat.png".to_owned(), CAT.to_vec());
    let host = world.start();
    let shell = host.open_window(Surface::Account);
    let mut chat = opened(host.open_window(Surface::Conversation).headless(VIEWPORT, Env::new(false, 2.0)));
    ready_to_chat(&world, &mut chat, "acct_a");
    let session = send(&world, &mut chat, "draw it");
    CHAT.set(Some(chat));
    let mut app = shell.app("Code Puppy (test)");
    (app.accessory, app.open_inactive) = (true, true);
    let window = Window(app.handle());
    run_while(app, move || {
        let formula = r"\dfrac{1}{\dfrac{2}{\dfrac{3}{x}}}";
        let diagram = "```mermaid\nflowchart TD\n  A --> B\n```";
        let picture = "![A cat](https://codepuppy.cn/catalog/pictures/cat.png)";
        world.engine.say(&session, &format!("It is ${formula}$.\n\n{diagram}\n\n{picture}"));
        world.engine.end_turn(&session);
        let is_drawn = |chat: &Runtime<WindowShell>| {
            let of = |is_it: &dyn Fn(&ElementInfo) -> bool| chat.elements().into_iter().find(|info| is_it(info));
            let line = of(&|info| info.text.as_ref().is_some_and(|text| text.starts_with("It is $")));
            let named = |name: &str| of(&|info| info.role == "img" && info.label.as_deref() == Some(name));
            // The first is one line as long as it is its source, and the diagram is higher than it is wide.
            line.is_some_and(|line| line.rect[3] > 50.0)
                && named("Diagram").is_some_and(|info| info.rect[3] > info.rect[2])
                && named("A cat").is_some_and(|info| info.rect[2..] == [40.0, 24.0])
        };
        // The window is none of the application's, which wakes only its own. Returns what is there instead.
        let draw = move |chat: &mut Option<Runtime<WindowShell>>| {
            let chat = chat.as_mut().unwrap();
            support::refresh(chat);
            let elements = || chat.elements().into_iter().filter(|info| info.text.is_some() || info.role == "img");
            let there = || elements().map(|info| (info.label, info.text, info.rect)).collect::<Vec<_>>();
            (!is_drawn(chat)).then(there)
        };
        let end = Instant::now() + PATIENCE;
        while let Some(instead) = window.ask(move |_| CHAT.with_borrow_mut(draw)) {
            assert!(Instant::now() < end, "all three are pictures: {instead:?}");
            thread::sleep(Duration::from_millis(15));
        }
        std::process::exit(0);
    });
}

/// A Word document of one page and a film, shown by the view. What is no document at all is not, and is said.
/// Returns whether all of it was looked at.
fn a_document(window: &Window) -> bool {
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
    // How large it stands there, in percent; `None` while it is as wide as its place.
    let size = || window.ask(|shell| Some(shell.host().preview_pane(shell.window())?.zoom));
    open("filled.docx");
    // Without the page for it its text is read instead, which a locked screen would not tell.
    until("a view gets the document", || {
        let pane = window.ask(|shell| shell.host().preview_pane(shell.window()));
        let has_view =
            |status| matches!(status, PreviewStatus::Ready(ReadyPreview { body: PreviewBody::Web { .. }, .. }));
        pane.is_some_and(|pane| has_view(pane.status))
    });
    let mut seen = shows("the document is laid out", || {
        window.draws_in(REGION) && size().is_some() && !window.page_has(LAYING_OUT)
    });
    if seen {
        zoom(feature_workspace::ZOOM_ACTUAL_COMMAND);
        zoom(feature_workspace::ZOOM_IN_COMMAND);
        until("it is larger", || size() == Some(PageZoom::Percent(110)));
        assert!(window.draws_in(REGION) && !window.page_has(LAYING_OUT), "nothing is laid out again for that");
        open("none.docx");
        seen = shows("what is no document is said", || window.page_has("workspace/preview-failed"));
        seen = seen && shows("and has no view", || !window.draws_in(REGION));
        open("film.mp4");
        let is_there = || window.draws_in(REGION) && !window.page_has(LAYING_OUT);
        seen = seen && shows("the film is there", is_there);
        // It ends with its page and begins anew on the way back.
        window.go(Surface::Account);
        until("no player is left", || {
            window.ask(|shell| shell.host().preview_pane(shell.window()).unwrap().native.placement.is_none())
        });
        window.go(Surface::Workspace);
        seen = seen && shows("the film is there again", is_there);
        open("none.mp4");
        seen = seen && shows("what cannot be played is said", || window.page_has("workspace/preview-unsupported"));
    }
    window.ask(|shell| shell.host().preview_command(PreviewCommand::Close { window: shell.window() })).unwrap();
    window.go(Surface::Account);
    seen
}

/// Returns whether all of it was looked at.
fn the_wallet(
    world: &World,
    window: &Window,
    other: WindowId,
    partitions: &Path,
    home: &Path,
    ownership: &RootOwnership,
) -> bool {
    let last = || beats(world).pop().unwrap_or_default();
    let status = || world.platform.count("GET /v1/cloud/account-status");
    let read_before = status();
    window.press(WebPage::TopUp.command());
    let place = (WALLET_SIZE.0 as u32, WALLET_SIZE.1 as u32);
    let mut seen = shows("the page has its whole window", || last().size == place);
    until("the balance is read again after a page of the wallet", || status() > read_before);
    until("another website opens in the browser", || {
        world.browser.opened().last().is_some_and(|url| url == "https://elsewhere.example.com/pay")
    });
    // As large as that of the released client: its page begins below the title bar.
    until("it has a window of its own", || wallet_windows() == [(440, 760)]);

    is_closed_to_commands(world, home, ownership);

    if !is_unseen() && !is_screen_locked() {
        // The system draws no page that is covered, and here others are in front.
        let screen = screen::Screen::reach();
        let is_wallet = |shown: &screen::Shown| (shown.size.0 - f64::from(WALLET_SIZE.0)).abs() < 1.0;
        let wallet = screen.windows().into_iter().find(is_wallet).unwrap();
        screen.ask("raise", serde_json::json!({ "window": wallet.number }));
    }
    let before = last().drawn;
    seen = seen && shows("it is drawn", || last().visible && last().drawn > before + 5);
    window.go(Surface::Conversation);
    let before = beats(world).len();
    until("what the other windows show is nothing to it", || beats(world).len() > before + 2);
    window.go(Surface::Account);
    assert_eq!(world.platform.count("GET /wallet"), 1, "it was not loaded again");
    window.press(WebPage::Plans.command());
    until("the next page comes in the same window", || world.platform.count("GET /wallet") == 2);
    assert_eq!(wallet_windows().len(), 1);

    let read_before = status();
    let close = |shell: &mut WindowShell| {
        let wallet = shell.host().open_wallet().unwrap().window();
        shell.host().close_wallet_window(wallet);
    };
    window.ask(close);
    until("the balance is read again after the wallet", || status() > read_before);
    until("its window is gone", || wallet_windows().is_empty());
    is_silent(world);

    window.press(WebPage::TopUp.command());
    until("it opens again", || world.platform.count("GET /wallet") == 3 && wallet_windows().len() == 1);
    // The window that asked for it closes. It goes on without.
    window.ask(|shell| shell.host().close_window(shell.window()));
    let before = beats(world).len();
    until("the page goes on", || beats(world).len() > before + 2);

    // Signed out, from whichever window, it is gone, and nothing of the account is left on the disk.
    assert_eq!((storages(home).len(), std::fs::read_dir(partitions).unwrap().count()), (1, 1));
    window
        .ask(move |shell| {
            let epoch = shell.host().account_snapshot().unwrap().epoch;
            shell.host().account_action(other, FeatureAction::SignOut { epoch })
        })
        .unwrap();
    until("its partition is gone", || std::fs::read_dir(partitions).unwrap().count() == 0);
    assert_eq!(storages(home), Vec::<PathBuf>::new());
    until("its window is gone with it", || wallet_windows().is_empty());
    is_silent(world);
    seen
}
