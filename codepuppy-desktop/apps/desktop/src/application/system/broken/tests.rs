use std::time::{Duration, Instant};

use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
use codepuppy_contracts::ports::{ClockPort, ManualClock};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_platform::system::log_files::{LogFiles, LogPort, RecordStanding};
use codepuppy_ui::Message;
use codepuppy_ui::components::{Button, Text};
use codepuppy_ui::host::{Env, Runtime};

use super::probe::{self, break_at};
use super::*;
use crate::WindowShell;
use crate::application::input::tests::run_tool;
use crate::composition::HostEnvironment;
use crate::composition::system::log_panics;

const VIEW: (f32, f32) = (1280.0, 800.0);

/// A host without an engine on a data root of its own, and one window of it that shows `surface`.
fn drawn(name: &str, surface: Surface) -> (DesktopHost, WindowId, Runtime<WindowShell>) {
    let started = codepuppy_platform::SystemClock::new().now_utc().epoch_millis();
    let root = std::env::temp_dir().join(format!("cp-broken-{name}-{started}"));
    let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root).unwrap() };
    let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
    let host =
        composition.desktop_host(crate::bootstrap::launch_config(None).unwrap(), HostEnvironment::system(|_| None));
    let shell = host.open_window(surface);
    let window = shell.window();
    let mut rt = shell.headless(VIEW, Env::new(false, 2.0));
    rt.frame(0.0);
    (host, window, rt)
}

/// Draws the window once more, and whatever leaves it is gone by then.
fn redraw(host: &DesktopHost, rt: &mut Runtime<WindowShell>) {
    host.core.borrow_mut().kernel.redraw();
    for _ in 0..10 {
        rt.frame(0.1);
    }
}

fn press(rt: &mut Runtime<WindowShell>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is not there"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..10 {
        rt.frame(0.1);
    }
}

/// A control of the models page.
const OF_THE_MODELS: &str = "models/";

fn shows(rt: &Runtime<WindowShell>, key: &str) -> bool {
    rt.elements().iter().any(|element| element.key.as_deref().is_some_and(|found| found.starts_with(key)))
}

/// Whatever fails, from what the page is drawn from to its way to the screen, the window goes on around it.
/// The page is not tried again by itself, for it would fail in every frame; the user can. What is written down of it
/// is where it belongs, so nothing is said of that.
#[test]
fn a_page_that_fails_says_so_in_its_place_and_can_be_drawn_again() {
    for step in [Step::Facts, Step::Page, Step::Screen] {
        let (host, window, mut rt) = drawn("page", Surface::Models);
        let log = Log::of(&host, "page");
        redraw(&host, &mut rt);
        assert!(shows(&rt, OF_THE_MODELS), "{step:?}");
        break_at(Some((Place::Page, step)));
        redraw(&host, &mut rt);
        assert_eq!(log.failures().len(), 1, "{step:?}");
        redraw(&host, &mut rt);
        let said = [Message::ShellBrokenTitle, Message::ShellBrokenDetail]
            .map(|said| codepuppy_ui::I18nCatalog::new(Locale::ZhCn).text(said));
        let texts = rt.elements().into_iter().filter_map(|element| element.text).collect::<Vec<_>>();
        assert!(said.iter().all(|said| texts.iter().any(|text| text == said)), "{step:?}: {texts:?}");
        assert!(!shows(&rt, OF_THE_MODELS) && shows(&rt, "app/sidebar-body"), "{step:?}: the rest goes on");
        break_at(None);
        redraw(&host, &mut rt);
        assert!(shows(&rt, broken::BROKEN_KEY), "{step:?}: it is the user's to say");
        let page = broken::page(RecordStanding::default());
        assert!(matches!(host.place(window, Place::Page), Some(node) if node == page), "{step:?}");
        press(&mut rt, broken::RELOAD_KEY);
        assert!(shows(&rt, OF_THE_MODELS) && !shows(&rt, broken::BROKEN_KEY), "{step:?}");
    }
}

/// It fails again when it is drawn again: it says so again. Whoever goes elsewhere and comes back has it drawn
/// again as well.
#[test]
fn a_page_that_goes_on_failing_leaves_a_way_out() {
    let (host, window, mut rt) = drawn("again", Surface::Models);
    break_at(Some((Place::Page, Step::Page)));
    redraw(&host, &mut rt);
    press(&mut rt, broken::RELOAD_KEY);
    assert!(shows(&rt, broken::BROKEN_KEY));
    break_at(None);
    press(&mut rt, broken::HOME_KEY);
    assert_eq!(host.window(window).unwrap().surface, Surface::Conversation);
    assert!(!shows(&rt, broken::BROKEN_KEY));
    host.set_surface(window, Surface::Models);
    redraw(&host, &mut rt);
    assert!(shows(&rt, OF_THE_MODELS));
}

/// What is beside a page has a boundary of its own.
#[test]
fn a_rail_that_fails_leaves_the_page_beside_it_alone() {
    for step in [Step::Facts, Step::Page, Step::Screen] {
        let (host, _window, mut rt) = drawn("rail", Surface::Conversation);
        press(&mut rt, Surface::Workspace.tab_key());
        break_at(Some((Place::Rail, step)));
        redraw(&host, &mut rt);
        assert!(shows(&rt, broken::RAIL_KEY) && !shows(&rt, broken::BROKEN_KEY), "{step:?}");
        assert!(shows(&rt, feature_conversation::COMPOSER), "{step:?}: the composer is still there");
        break_at(None);
        press(&mut rt, broken::RELOAD_RAIL_KEY);
        assert!(!shows(&rt, broken::RAIL_KEY), "{step:?}");
    }
}

/// The log of a host, as the program has it: every failure goes into it. Only adapters touch files, so the system's own
/// tools do it here.
struct Log {
    folder: PathBuf,
    clock: Arc<ManualClock>,
    files: Arc<LogFiles>,
}

impl Log {
    fn of(host: &DesktopHost, name: &str) -> Self {
        let now = codepuppy_platform::SystemClock::new().now_utc();
        let folder = std::env::temp_dir().join(format!("cp-broken-log-{name}-{}", now.epoch_millis()));
        let clock = Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_798_085_106_000)));
        let files = Arc::new(LogFiles::start(&folder, clock.clone()).unwrap());
        let diagnostics = host.runtime_diagnostics();
        diagnostics.write_to(files.clone());
        log_panics(&diagnostics);
        Self { folder, clock, files }
    }

    /// What `script` printed, whose `$1` is the folder of the log.
    fn sh(&self, script: &str) -> String {
        run_tool("/bin/sh", &["-c", script, "sh", self.folder.to_str().unwrap()], &std::env::temp_dir())
    }

    /// Does `steps` to the folder of the log while nothing is written there, as whoever else changes it. Every log of this
    /// process hears of each test that fails, whenever that is, and makes its folder again for it unless it is held: here
    /// one fails after every step.
    fn change(&self, steps: [&str; 2]) {
        assert!(self.files.hold_within(Duration::from_secs(20)));
        for step in steps {
            assert_eq!(self.sh(&format!("{step} && echo done")), "done\n", "{step}");
            self.files.write("main", "another test fails");
            self.files.settle(Duration::from_secs(20));
        }
        self.files.go_on();
    }

    /// Nothing can be written where it belongs.
    fn lose_the_disk(&self) {
        self.change(["mkdir -p \"$1\" && mv \"$1\" \"$1.aside\"", "echo no folder > \"$1\""]);
    }

    fn have_the_disk_back(&self) {
        self.change(["rm \"$1\"", "[ ! -e \"$1\" ] && mv \"$1.aside\" \"$1\""]);
    }

    /// What it has of the failures of this test.
    fn failures(&self) -> Vec<String> {
        self.files.settle(Duration::from_secs(20));
        let lines = self.sh("cat \"$1\"/*/main.log 2> /dev/null");
        lines.lines().filter(|line| line.contains(&probe::says())).map(str::to_owned).collect()
    }
}

impl Drop for Log {
    fn drop(&mut self) {
        self.files.hold();
        self.sh("rm -rf \"$1\" \"$1.aside\"");
    }
}

/// Draws on until the window says `text`. No time passes for the window meanwhile: what it draws anew each minute would
/// bring that too, only later.
fn says_soon(rt: &mut Runtime<WindowShell>, text: &str) {
    let until = Instant::now() + Duration::from_secs(20);
    while !says(rt, text) {
        let texts = rt.elements().into_iter().filter_map(|element| element.text).collect::<Vec<_>>();
        assert!(Instant::now() < until, "nobody says {text}: {texts:?}");
        std::thread::sleep(Duration::from_millis(5));
        rt.frame(0.0);
    }
}

fn says(rt: &Runtime<WindowShell>, text: &str) -> bool {
    rt.elements().iter().any(|element| element.text.as_deref() == Some(text))
}

/// What is written down of a failure is what the user can hand on. When the disk does not take it the page says so and
/// has it saved again, in the words of the released client (`renderer/codepuppy-ui/RecoverySurface.tsx`): the failure,
/// at the time it happened, and once.
#[test]
fn a_failure_the_disk_does_not_take_is_said_and_saved_again_when_the_user_asks() {
    for (place, step, save, reload) in [
        (Place::Page, Step::Page, broken::SAVE_KEY, broken::RELOAD_KEY),
        (Place::Rail, Step::Screen, broken::SAVE_RAIL_KEY, broken::RELOAD_RAIL_KEY),
    ] {
        let (host, _window, mut rt) = drawn("unsaved", Surface::Conversation);
        let log = Log::of(&host, "unsaved");
        if place == Place::Rail {
            press(&mut rt, Surface::Workspace.tab_key());
        }
        log.lose_the_disk();
        break_at(Some((place, step)));
        redraw(&host, &mut rt);
        says_soon(&mut rt, "错误记录保存失败");
        for said in ["这一块界面出错停下了，出错记录还没保存好。", "记录没保存", "可以再试一次保存。", "重新保存记录"]
        {
            assert!(says(&rt, said), "{place:?}: {said}");
        }
        assert!(shows(&rt, reload), "{place:?}: the page can be drawn again as before");

        log.clock.advance_millis(60_000);
        press(&mut rt, save);
        says_soon(&mut rt, "操作未完成，可以重试。");
        assert!(says(&rt, "错误记录保存失败") && shows(&rt, save), "{place:?}: it is still not saved");

        log.have_the_disk_back();
        assert_eq!(log.failures(), [""; 0], "{place:?}");
        press(&mut rt, save);
        says_soon(&mut rt, "恢复操作已完成。");
        let saved = log.failures();
        assert!(matches!(&saved[..], [line] if line.starts_with("[2026-12-24T04:05:06.000Z] panic at ")), "{saved:?}");
        assert!(says(&rt, "这一块界面出错了") && !shows(&rt, save), "{place:?}: nothing is left to be saved");

        break_at(None);
        press(&mut rt, reload);
        assert!(!shows(&rt, broken::BROKEN_KEY) && !shows(&rt, broken::RAIL_KEY), "{place:?}");
        assert_eq!(log.failures(), saved, "{place:?}");
    }

    let on_its_way = broken::page(RecordStanding { kept: None, is_given_again: true });
    let said = on_its_way.component::<Text>("app/broken:record-status").map(|said| said.words.clone());
    assert_eq!(said, Some(Message::RecoveryRunning.into()));
    assert!(on_its_way.component::<Button>(broken::SAVE_KEY).unwrap().is_busy, "nobody can send it twice");
}
