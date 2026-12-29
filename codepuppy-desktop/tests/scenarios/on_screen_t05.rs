//! Scenario (T05 exit): the first slice of the application in a real window of macOS, used with the mouse,
//! the keyboard and an input method, and judged by the pixels it presents. The scenes of `first_scenes_c5`
//! show what the application does; these show that it can be seen and used.
//!
//! The Production composition runs over a real engine ([`candidate`]) and a model that costs nothing. Every
//! picture goes through [`Picture::problems`] and is kept where [`screen::PICTURES`] says, to be looked at.
#![cfg_attr(not(target_os = "macos"), allow(dead_code, unused_imports))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/candidate.rs"]
mod candidate;
#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/picture.rs"]
mod picture;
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

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use candidate::*;
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_desktop::bindings::sidebar::{NEW_CHAT_KEY, chat_key};
use codepuppy_desktop::waiting::{QUIT, WaitingWindow};
use codepuppy_desktop::{Surface, WindowShell};
use codepuppy_platform::{HandedLaunch, HostTarget, InstanceClaim, claim_instance, host_target};
use codepuppy_ui::host::{ElementInfo, Env};
use codepuppy_ui::{ColorMode, Locale};
use entrypoints::*;
use feature_conversation::COMPOSER;
use production::CountingKeys;
use screen::{COMMAND_KEY, Picture, RETURN, SHIFT_KEY, Screen, Shown, Window};
use serde_json::json;
use support::*;

const SLICE: &str = "the_first_slice_is_used_in_a_real_window";
const COARSE: &str = "it_is_drawn_as_well_with_one_pixel_to_a_point";
const WAITING: &str = "a_second_start_that_nobody_answers_shows_its_window_and_is_left";

/// Set for the application that has the data root it names, and stands still.
const HOLDS: &str = "CODEPUPPY_ON_SCREEN_HOLDS";
/// Set for the start after it, on the same data root.
const WAITS: &str = "CODEPUPPY_ON_SCREEN_WAITS";

/// A real window is on the screen for less than this.
const ON_SCREEN: Duration = Duration::from_secs(60);

const CHAT_TAB: &str = Surface::Conversation.tab_key();
const FLASH: &str = "DeepSeek V4 Flash";
/// Short enough for the list of the chats, which cuts off what is longer.
const ASKED: &str = "请用一句话说明这份周报";
const STAYS: &str = "这句话还没有写完，它留在这个对话里";
const OTHER: &str = "另一个窗口的草稿";
/// What the model says, in the pieces it arrives in.
const ANSWER: [&str; 3] =
    ["这份周报说明了三件事：", "原生窗口已经画在真实的屏幕上，", "输入法、明暗和两种缩放都逐一看过。"];

fn main() {
    // The windows of the other systems are driven another way.
    if host_target() != HostTarget::MacOs {
        return;
    }
    for (what, does) in [(HOLDS, holds as fn(&Path)), (WAITS, waits)] {
        if let Some(root) = std::env::var_os(what) {
            return does(Path::new(&root));
        }
    }
    let cases = [SLICE, COARSE, WAITING];
    if !screen::is_unseen() {
        supervised::skip_out_of_sight(&cases);
    }
    let program = |case: &str, home: &Path| screen::program(home, case == COARSE);
    let (case, home) = supervised::begin_each(&cases, program);
    match case {
        WAITING => the_waiting_window(&home.canonicalize().unwrap()),
        _ => the_slice(case, home.canonicalize().unwrap()),
    }
}

/// Everything outside the application, below `home`.
fn world(home: &Path) -> World {
    let at = |name: &str| TempRoot::borrowed(home.join(name), BuildChannel::Dev);
    std::fs::create_dir_all(home.join("data")).unwrap();
    write(&home.join("weekly-report/notes.txt"), "原生窗口\n".as_bytes());
    World::over(at("data"), at("weekly-report"), CountingKeys::kept_in(home.join("key-store")))
}

// ── the slice ───────────────────────────────────────────────────────────────────────────────

fn the_slice(case: &'static str, home: std::path::PathBuf) {
    let world = world(&home);
    let clock = world.clock.clone();
    let machine = Machine::behind(Gateway::start(&world.platform), world, &home, clock, 0);
    println!("the engine is of the {}: {}", machine.source, runtime_of(&machine.install).display());
    let (host, _) = machine.start();
    // A folder and a look are not what the scene is about, so no real window is open for them.
    let mut rt = opened(host.open_window(Surface::Workspace).headless(VIEWPORT, Env::new(false, 2.0)));
    fill(&mut rt, "workspace/folder-input", machine.world.directory().as_str());
    press(&mut rt, "workspace/open-folder");
    until(&mut rt, "the folder", |rt| element(rt, "workspace/files#notes.txt").is_some());
    go(&mut rt, Surface::Settings);
    press(&mut rt, "settings/tab-appearance");
    press(&mut rt, "settings/theme#0");
    host.close_window(id_of(&rt));
    drop(rt);

    let screen = Screen::reach();
    screen.is_alone(&home, &machine.world.root.path);
    let mut app = host.open_window_with(Surface::Conversation, Locale::ZhCn, None).app("Code Puppy (test)");
    let handle = screen::in_the_background(&mut app);
    let used = move || {
        let window = Window { shown: screen.opened(&[]), screen, handle };
        assert_eq!(case == COARSE, window.shown.scale == 1.0, "{:?}", window.shown);
        let began = Instant::now();
        let mut slice = Slice { machine, window, prefix: if case == COARSE { "1x" } else { "2x" }, wrong: vec![] };
        slice.used();
        assert!(began.elapsed() < ON_SCREEN, "the window was on the screen for {:?}", began.elapsed());
        slice.window.screen.left_the_user_alone();
        slice.machine.world.nothing_left_this_computer();
        assert_eq!(slice.wrong, Vec::<String>::new());
        slice.window.ask(|shell, _| shell.host().shutdown(Duration::from_secs(20)));
        assert_eq!(slice.machine.engine_processes(), Vec::<String>::new());
    };
    std::thread::spawn(move || {
        let passed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(used)).is_ok();
        println!("test {case} ... {}", if passed { screen::verdict() } else { "FAILED" });
        std::process::exit(if passed { 0 } else { 101 });
    });
    app.run();
}

struct Slice {
    machine: Machine,
    window: Window<WindowShell>,
    prefix: &'static str,
    /// What the pictures were found to have wrong.
    wrong: Vec<String>,
}

fn has(elements: &[ElementInfo], key: &str) -> bool {
    elements.iter().any(|info| info.key.as_deref() == Some(key) && !info.exiting)
}

/// Whether `text` is drawn, in one piece or as a part of one.
fn says(elements: &[ElementInfo], text: &str) -> bool {
    elements.iter().any(|info| info.text.as_deref().is_some_and(|drawn| drawn.contains(text)))
}

impl Slice {
    /// Looks at the window as it is now, and keeps the picture as `name`.
    fn look(&mut self, name: &str, look: ColorMode) {
        self.judge(&self.window.picture(), name, look);
    }

    fn judge(&mut self, picture: &Picture, name: &str, look: ColorMode) {
        let name = format!("{}-{name}", self.prefix);
        picture.keep(&name);
        for problem in picture.problems(look) {
            // Said at once: a step that fails later leaves nobody to tell of it.
            println!("{name}: {problem}");
            self.wrong.push(format!("{name}: {problem}"));
        }
    }

    fn go(&self, surface: Surface) {
        if surface == Surface::Models {
            // No entry leads there: its command does.
            self.window.ask(|shell, _| {
                shell.host().run_command(shell.window(), codepuppy_ui::Command::SurfaceModels).unwrap()
            });
        } else {
            if surface == Surface::Account {
                // Its entry is among those of the settings.
                self.window.click(Surface::Settings.tab_key());
            }
            self.window.click(surface.tab_key());
        }
        self.window.until("the page", |_| {
            self.window.ask(|shell, _| shell.host().window(shell.window()).unwrap().surface) == surface
        });
    }

    /// The page of the window as `native_page` draws one, without a window.
    fn drawn_without_it(&self) -> (u32, u32, Vec<u8>) {
        let shown = &self.window.shown;
        let (size, scale) = ((shown.size.0 as f32, shown.size.1 as f32), shown.scale as f32);
        self.window.ask(move |shell, _| {
            let own = shell.window();
            let same = shell.host().open_windows().into_iter().find(|same| same.window() == own).unwrap();
            let mut rt = same.headless(size, Env::new(false, scale));
            rt.frame(0.0);
            rt.settle_all();
            rt.frame(0.0);
            picture::pixels(&mut rt, size, scale)
        })
    }

    /// Pages are compared by what is drawn without a window. That is what the window presents, to the pixel. Without
    /// one nothing has the keyboard or the pointer over it, so both are taken away here too.
    fn is_drawn_alike_without_it(&self) {
        self.window.point_at_nothing();
        self.window.ask(|_, tx| tx.blur());
        self.window.comes_to(&self.drawn_without_it(), 0);
    }

    /// The draft of the chat in the window.
    fn draft(&self) -> String {
        self.window.ask(|shell, _| shell.host().draft(shell.window()))
    }

    /// Puts the keyboard into the field for messages.
    fn keyboard_to_the_composer(&self) {
        self.window.click(COMPOSER);
        self.window.until("the keyboard in the field", |drawn| {
            drawn.iter().any(|info| info.key.as_deref() == Some(COMPOSER) && info.focused)
        });
    }

    /// Presses the option of the list `key` that shows `text`.
    fn choose(&self, key: &str, text: &str) {
        let is_it = |info: &ElementInfo| {
            let named = info.key.as_deref().is_some_and(|known| known.split('#').next() == Some(key));
            named && [&info.text, &info.label, &info.accessible_name].into_iter().flatten().any(|said| said == text)
        };
        let drawn = self.window.until(text, |elements| elements.iter().any(is_it));
        let option = drawn.iter().find(|info| is_it(info)).unwrap().key.clone().unwrap();
        self.window.click(&option);
    }

    fn used(&mut self) {
        use ColorMode::{Dark, Light};
        self.window.focus(true);
        self.window.until("the chat", |drawn| has(drawn, COMPOSER));
        self.look("01-new-chat", Light);
        self.is_drawn_alike_without_it();
        let empty = self.window.picture();

        // Chinese is composed: what is typed shows in the field, and is no part of the draft before it is
        // chosen from the candidates.
        self.keyboard_to_the_composer();
        for typed in ["n", "ni", "ni h", "ni ha", "ni hao"] {
            self.window.marks(typed);
        }
        self.window.shows("ni hao");
        assert_eq!(self.draft(), "");
        let [left, top, width, height] = self.window.element(COMPOSER).unwrap().rect;
        let [x, y, ..] = self.window.caret();
        let is_beside = (left..left + width).contains(&x) && (top..top + height).contains(&y);
        assert!(is_beside, "the input method puts its candidates at {x}, {y}, beside another field");
        // Not drawn without a window here: that has the keyboard nowhere, so the letters would count as left, and
        // letters that are left stay in the field.
        self.look("02-composing", Light);
        self.window.writes(ASKED);
        self.window.until("the draft", |drawn| says(drawn, ASKED));
        assert_eq!(self.draft(), ASKED);
        assert_ne!(empty.differs_from(&self.drawn_without_it()), BTreeMap::new(), "a change of the page shows");

        // Nobody is signed in: nothing is sent, the window says why, and the text stays.
        self.window.click("conversation/send");
        self.window.shows("登录");
        assert_eq!((self.draft().as_str(), self.machine.gateway.turns().len()), (ASKED, 0));
        self.look("03-blocked", Light);

        self.signs_in();
        self.go(Surface::Models);
        self.window.click("models/picker");
        self.window.until("the models", |drawn| says(drawn, FLASH));
        self.look("04-model-picker", Light);
        self.choose("models/picker-option-platform", FLASH);

        // The draft waited in its chat. The answer is drawn as it arrives.
        self.go(Surface::Conversation);
        self.window.until("the draft", |drawn| says(drawn, ASKED));
        let answer = self.machine.gateway.holds_next();
        self.window.click("conversation/send");
        answer.say(ANSWER[0]);
        self.window.shows(ANSWER[0]);
        self.judge(&self.window.picture_at_work(), "05-streaming", Light);
        answer.say(ANSWER[1]);
        self.window.shows(ANSWER[1]);
        answer.say(ANSWER[2]);
        answer.end();
        self.window.shows(ANSWER[2]);
        self.window.until("the end of the turn", |drawn| !has(drawn, "conversation/stop"));
        assert_eq!(self.draft(), "");
        self.look("06-answered", Light);
        self.is_drawn_alike_without_it();

        // A draft belongs to its chat.
        self.keyboard_to_the_composer();
        self.window.writes(STAYS);
        self.window.until("the draft", |drawn| says(drawn, STAYS));
        let chat = self.window.ask(|shell, _| shell.host().chat(shell.window()).unwrap().session.unwrap());
        self.window.click(NEW_CHAT_KEY);
        self.window.until("a new chat", |drawn| !says(drawn, STAYS) && !says(drawn, ANSWER[0]));
        assert_eq!(self.draft(), "");
        let row = chat_key(&chat);
        self.window.until("the past chats", |drawn| has(drawn, &row));
        self.look("07-past-chats", Light);
        self.window.click(&row);
        self.window.until("the draft", |drawn| says(drawn, STAYS) && says(drawn, ANSWER[2]));
        self.look("08-draft-stayed", Light);

        self.go(Surface::Settings);
        self.window.click("settings/tab-appearance");
        self.window.until("the looks", |drawn| has(drawn, "settings/theme#1"));
        self.look("09-settings", Light);
        self.window.click("settings/theme#1");
        self.window.until("the dark look", |_| {
            self.window.ask(|shell, _| shell.host().presented(shell.window()).unwrap().theme.mode) == Dark
        });
        self.look("10-settings", Dark);
        self.go(Surface::Conversation);
        self.window.until("the chat", |drawn| says(drawn, STAYS));
        self.look("11-chat", Dark);
        self.is_drawn_alike_without_it();

        self.a_second_window();

        // Sent from the keyboard.
        self.keyboard_to_the_composer();
        self.machine.gateway.says_next("好的。");
        self.window.key(RETURN, COMMAND_KEY);
        self.window.until("the answer", |drawn| says(drawn, "好的。") && !has(drawn, "conversation/stop"));
        assert_eq!(self.draft(), "");
        assert_eq!(self.machine.gateway.turns().last().unwrap().texts("user").last().unwrap(), STAYS);
        self.look("13-sent-by-keyboard", Dark);
    }

    /// The press opens the browser, and the operating system hands the link back that it ends with.
    fn signs_in(&mut self) {
        let world = &self.machine.world;
        world.platform.state().signing_in = String::from("acct_screen");
        self.go(Surface::Account);
        self.look("03-signed-out", ColorMode::Light);
        self.window.click("account/sign-in");
        let world = &self.machine.world;
        self.window.until("the browser", |_| !world.browser.opened().is_empty());
        let link = format!("codepuppy://auth/callback?state={}&code=code-acct_screen", world.browser.last_state());
        self.window.ask(move |shell, _| shell.host().ingest_deep_link(&link).map(drop).unwrap());
        self.window.until("the account", |drawn| says(drawn, "acct_screen@example.test"));
        self.look("03-signed-in", ColorMode::Light);
    }

    /// The menu opens another window. It has a draft of its own, and closing it leaves the first as it was.
    fn a_second_window(&mut self) {
        let screen = self.window.screen.clone();
        self.window.key((45, "N"), COMMAND_KEY | SHIFT_KEY);
        let second = screen.opened(&[self.window.shown.number]);
        assert!(screen.windows().iter().all(|window| !window.is_key), "it does not take the keyboard either");
        screen.ask("focus", json!({ "window": second.number, "has": true }));
        self.click_in(&second, CHAT_TAB);
        self.window.until("the chat of the other window", |_| has(&self.in_the_other(&second), COMPOSER));
        self.click_in(&second, COMPOSER);
        // An input method writes at once, and a press only once its turn comes: the page shows when it had it.
        self.window.until("the keyboard in the field of the other window", |_| {
            let mut picture = Picture::at_rest(&screen, &second);
            picture.elements = self.in_the_other(&second);
            picture.shows_a_caret(COMPOSER)
        });
        screen.ask("mark", json!({ "window": second.number, "text": "ling yi ge" }));
        screen.ask("write", json!({ "window": second.number, "text": OTHER }));
        // The other window is laid out again only once nothing is being composed there: the letters would count as left.
        let drafts = || {
            self.window.ask(|shell, _| {
                let drafts = shell.host().open_windows().into_iter().map(|own| shell.host().draft(own.window()));
                drafts.collect::<Vec<_>>()
            })
        };
        self.window.until("the draft of the other window", |_| !drafts()[1].is_empty());
        assert_eq!(drafts(), [STAYS, OTHER]);
        let mut picture = Picture::at_rest(&screen, &second);
        picture.elements = self.in_the_other(&second);
        self.judge(&picture, "12-second-window", ColorMode::Dark);
        screen.ask("close", json!({ "window": second.number }));
        self.window.until("the other window to go", |_| screen.windows().len() == 1);
        self.window.until("the draft", |drawn| says(drawn, STAYS));
    }

    fn click_in(&self, second: &Shown, key: &str) {
        let drawn = self.in_the_other(second);
        self.window.screen.click(second, drawn.iter().find(|info| info.key.as_deref() == Some(key)).unwrap());
    }

    /// What is on the frame of the other window. Its own runtime is out of reach, so the same window is laid
    /// out once more in its size.
    fn in_the_other(&self, second: &Shown) -> Vec<ElementInfo> {
        let (size, scale) = ((second.size.0 as f32, second.size.1 as f32), second.scale as f32);
        self.window.ask(move |shell, _| {
            let own = shell.window();
            let other = shell.host().open_windows().into_iter().find(|other| other.window() != own).unwrap();
            let mut rt = other.headless(size, Env::new(true, scale));
            rt.frame(0.0);
            rt.settle_all();
            rt.frame(0.0);
            rt.elements()
        })
    }
}

// ── the window of a start nobody answers ────────────────────────────────────────────────────

/// The application that runs already: it has the data root and answers later starts, until it stands still.
fn holds(root: &Path) {
    let world = world(root.parent().unwrap());
    let _host = world.start();
    println!("it runs");
    std::io::stdin().read_to_end(&mut Vec::new()).unwrap();
}

/// Another program of this test, which ends with it whatever happens.
struct Beside(Child);

impl Beside {
    fn tell(&self, signal: &str) {
        let told = Command::new("/bin/kill").args([signal, &self.0.id().to_string()]).status().unwrap();
        assert!(told.success(), "{signal}");
    }
}

impl Drop for Beside {
    fn drop(&mut self) {
        // A program that stands still is ended by this signal as well.
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

fn the_waiting_window(home: &Path) {
    let root = home.join("data");
    let first = Command::new(std::env::current_exe().unwrap())
        .env(HOLDS, &root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn();
    let mut first = Beside(first.unwrap());
    BufReader::new(first.0.stdout.take().unwrap()).read_line(&mut String::new()).unwrap();
    first.tell("-STOP");
    let mut second = Beside(screen::another(home).env(WAITS, &root).spawn().unwrap());
    let left = second.0.wait().unwrap();
    assert!(left.success(), "leaving is no failure: {left}");
    first.tell("-CONT");
    drop(first.0.stdin.take());
    assert!(first.0.wait().unwrap().success(), "the first application goes on");
    println!("test {WAITING} ... {}", screen::verdict());
    std::process::exit(0);
}

/// The second start. Its process ends when the user leaves.
fn waits(root: &Path) {
    let launch = HandedLaunch { workspace: None, deep_links: Vec::new() };
    let pending = match claim_instance(root, &launch, Duration::from_secs(1)).unwrap() {
        InstanceClaim::Unanswered(pending) => pending,
        decided => panic!("the first application stands still: {decided:?}"),
    };
    let screen = Screen::reach();
    screen.is_alone(root.parent().unwrap(), root);
    let opens = Box::new(|_, _, _| panic!("the first application still has its data root"));
    let mut app = WaitingWindow::new(root.to_path_buf(), launch, pending, opens).app("Code Puppy (test)");
    let handle = screen::in_the_background(&mut app);
    let used = move || {
        let window = Window { shown: screen.opened(&[]), screen, handle };
        window.until("the window", |drawn| has(drawn, QUIT));
        let picture = window.picture();
        picture.keep("2x-14-waiting");
        // The window follows the look of the computer, which is one of the two.
        let wrong = [ColorMode::Light, ColorMode::Dark].map(|look| picture.problems(look));
        assert!(wrong.iter().any(Vec::is_empty), "{wrong:?}");
        window.screen.left_the_user_alone();
        window.click(QUIT);
        std::thread::sleep(Duration::from_secs(20));
        panic!("the window is still there");
    };
    std::thread::spawn(move || {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(used)).ok();
        std::process::exit(101);
    });
    app.run();
}
