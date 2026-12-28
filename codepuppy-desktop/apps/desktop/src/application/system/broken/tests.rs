use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_ui::Message;
use codepuppy_ui::host::{Env, Runtime};

use super::probe::break_at;
use super::*;
use crate::WindowShell;
use crate::composition::HostEnvironment;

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
/// The page is not tried again by itself, for it would fail in every frame; the user can.
#[test]
fn a_page_that_fails_says_so_in_its_place_and_can_be_drawn_again() {
    for step in [Step::Facts, Step::Page, Step::Screen] {
        let (host, window, mut rt) = drawn("page", Surface::Models);
        redraw(&host, &mut rt);
        assert!(shows(&rt, OF_THE_MODELS), "{step:?}");
        break_at(Some((Place::Page, step)));
        redraw(&host, &mut rt);
        let said = [Message::ShellBrokenTitle, Message::ShellBrokenDetail]
            .map(|said| codepuppy_ui::I18nCatalog::new(Locale::ZhCn).text(said));
        let texts = rt.elements().into_iter().filter_map(|element| element.text).collect::<Vec<_>>();
        assert!(said.iter().all(|said| texts.iter().any(|text| text == said)), "{step:?}: {texts:?}");
        assert!(!shows(&rt, OF_THE_MODELS) && shows(&rt, "app/sidebar-body"), "{step:?}: the rest goes on");
        break_at(None);
        redraw(&host, &mut rt);
        assert!(shows(&rt, broken::BROKEN_KEY), "{step:?}: it is the user's to say");
        assert!(matches!(host.place(window, Place::Page), Some(node) if node == broken::page()), "{step:?}");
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
