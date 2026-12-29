//! Scenario (AC-05): what a real window of macOS gets from the system itself, and not from the application: a screen
//! reader that reads and presses it, the clipboard, a file that is dragged onto it, a keyboard that is not given to it,
//! and the keys of the user that make everything larger. `on_screen_t05` has the mouse, the input method and the pixels.
//!
//! The window is one of the Production composition over the engine of the tests. What acts on it is another program
//! ([`outside`]), as the system lets one. [`DROPPED`] and [`DENIED`] move the pointer of the computer, over windows of
//! the test alone, and the window has the keyboard while it is used; both go back to whoever had them. [`PASTED`] uses
//! the clipboard and puts back what was on it.
//!
//! With `CODEPUPPY_WINDOW_UNSEEN` the window is behind all others and the clipboard one of the test: that shows what
//! needs no screen, and no case passes that way.
#![cfg_attr(not(target_os = "macos"), allow(dead_code, unused_imports))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/outside.rs"]
mod outside;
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
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use codepuppy_contracts::layout::BuildChannel;
use codepuppy_desktop::bindings::sidebar::NEW_CHAT_KEY;
use codepuppy_desktop::{Surface, WindowShell};
use codepuppy_platform::{HostTarget, host_target};
use codepuppy_ui::host::ElementInfo;
use codepuppy_ui::{ColorMode, Locale};
use entrypoints::World;
use feature_conversation::{ATTACHED_FILES, COMPOSER, SEND};
use outside::{Heard, LETTER_V, MINUS, Outside, PLUS, ZERO};
use production::CountingKeys;
use screen::{COMMAND_KEY, Picture, SHIFT_KEY, Screen, Window, is_unseen};
use serde_json::json;
use support::*;

const READ: &str = "a_screen_reader_reads_the_page_and_presses_what_is_on_it";
const PASTED: &str = "a_text_and_a_picture_of_the_clipboard_are_pasted_and_it_is_as_it_was";
const DROPPED: &str = "a_file_dragged_onto_the_window_goes_with_the_message";
const DENIED: &str = "without_the_keyboard_nothing_is_typed_and_with_it_typing_goes_on";
const ZOOMED: &str = "the_keys_of_the_user_make_everything_larger_and_smaller_again";
const CASES: [&str; 5] = [READ, PASTED, DROPPED, DENIED, ZOOMED];

/// Set for the clipboard of a run nobody sees.
const CLIPBOARD: &str = "CODEPUPPY_WINDOW_CLIPBOARD";

const WRITTEN: &str = "请把周报整理成三句话";
/// The figures are no letters an input method would take for its own.
const HEARD: &str = "2468";
/// Longer than anything here takes, with no engine to wait for.
const A_WAIT: Duration = Duration::from_secs(12);
/// Long enough for what a press does to show.
const A_MOMENT: Duration = Duration::from_millis(700);

fn main() {
    // The windows of the other systems are driven another way.
    if host_target() != HostTarget::MacOs {
        return;
    }
    if !is_unseen() {
        supervised::skip_out_of_sight(&CASES);
    }
    let (case, home) = supervised::begin_each(&CASES, |_, home| {
        let mut program = screen::program(home, false);
        if is_unseen() {
            program.env(CLIPBOARD, format!("com.tide.codepuppy.on-screen-check.{}", std::process::id()));
        }
        program
    });
    let home = home.canonicalize().unwrap();
    let uses = match case {
        READ => is_read,
        PASTED => is_pasted,
        DROPPED => is_dropped,
        DENIED => is_denied,
        _ => is_zoomed,
    };
    uses_a_window(case, &home, uses);
}

/// The window under test, and whoever is beside it.
struct Desk {
    window: Window<WindowShell>,
    outside: Outside,
    process: u64,
    home: PathBuf,
}

fn uses_a_window(case: &'static str, home: &Path, uses: fn(&Desk)) {
    let at = |name: &str| TempRoot::borrowed(home.join(name), BuildChannel::Dev);
    std::fs::create_dir_all(home.join("data")).unwrap();
    let world = World::over(at("data"), at("notes"), CountingKeys::kept_in(home.join("key-store")));
    let host = world.start();
    let mut app = host.open_window_with(Surface::Conversation, Locale::ZhCn, None).app("Code Puppy (test)");
    let handle = screen::in_the_background(&mut app);
    let (screen, home) = (Screen::reach(), home.to_path_buf());
    let used = move || {
        let outside = Outside::start(&home);
        if let Some(lacks) = outside.lacks() {
            println!("test {case} ... ignored, {lacks}");
            return;
        }
        screen.is_alone(&home, &world.root.path);
        if is_unseen() && supervised::is_screen_locked() {
            let inside = screen.clone();
            outside.asks_inside(move |what, with| inside.ask(what, with));
        }
        let process = screen.facts()["process"].as_u64().unwrap();
        let desk = Desk { window: Window { shown: screen.opened(&[]), screen, handle }, outside, process, home };
        desk.until("the chat", |drawn| shown(drawn, COMPOSER).is_some());
        uses(&desk);
        assert_eq!(desk.window.screen.facts()["asked"], json!([]), "nothing asked for what would show a prompt");
        desk.window.screen.stayed_back();
        world.nothing_left_this_computer();
        desk.window.ask(|shell, _| shell.host().shutdown(Duration::from_secs(20)));
        println!("test {case} ... {}", screen::verdict());
    };
    thread::spawn(move || {
        let passed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(used)).is_ok();
        if !passed {
            println!("test {case} ... FAILED");
        }
        std::process::exit(if passed { 0 } else { 101 });
    });
    app.run();
}

/// The element `key` on a frame, when some of it is to be seen.
fn shown<'a>(drawn: &'a [ElementInfo], key: &str) -> Option<&'a ElementInfo> {
    drawn.iter().find(|info| info.key.as_deref() == Some(key) && !info.exiting && info.visible[3] > 1.0)
}

impl Desk {
    /// Where the middle of `key` is on the screen.
    fn place(&self, key: &str) -> (f64, f64) {
        let [x, y, width, height] = self.window.element(key).unwrap_or_else(|| panic!("{key} is not drawn")).visible;
        self.point(f64::from(x + width / 2.0), f64::from(y + height / 2.0))
    }

    /// Where a point of the content is on the screen.
    fn point(&self, x: f64, y: f64) -> (f64, f64) {
        let asked = json!({ "window": self.window.shown.number, "x": x, "y": y });
        serde_json::from_value(self.window.screen.ask("on screen", asked)).unwrap()
    }

    fn has_the_keyboard(&self) -> bool {
        self.window.screen.windows().iter().any(|window| window.is_key)
    }

    /// The user clicks into the field for messages, and the system gives the window the keyboard. Behind all others
    /// nobody can click there: the window is told that it has it.
    #[track_caller]
    fn takes_the_keyboard(&self) {
        if is_unseen() {
            self.window.focus(true);
            self.window.click(COMPOSER);
        } else {
            let (x, y) = self.place(COMPOSER);
            self.outside.does("touch", json!({ "process": self.process, "x": x, "y": y }));
            self.until("the keyboard", |_| self.has_the_keyboard());
        }
        // The box and the text in it have the same key, and one of the two has the keyboard.
        self.until("the field with the keyboard", |drawn| {
            drawn.iter().any(|info| info.key.as_deref() == Some(COMPOSER) && info.focused)
        });
    }

    /// The keyboard goes back to the program it was taken from.
    fn leaves_the_keyboard(&self) {
        if is_unseen() {
            self.window.focus(false);
        } else {
            self.window.screen.ask("leave", json!({}));
            self.until("the window without the keyboard", |_| !self.has_the_keyboard());
        }
    }

    /// Types for the process of the window, for whichever window of it has the keyboard. The one behind all others
    /// never has it, so there a key names it.
    fn types(&self, text: &str) {
        self.outside.types(self.process, is_unseen().then_some(self.window.shown.number), text);
    }

    /// Waits a moment only: a case that is stopped does not say what it waited for.
    #[track_caller]
    fn until(&self, what: &str, done: impl Fn(&[ElementInfo]) -> bool) -> Vec<ElementInfo> {
        self.window.within(A_WAIT, what, done)
    }

    fn draft(&self) -> String {
        self.window.ask(|shell, _| shell.host().draft(shell.window()))
    }

    #[track_caller]
    fn drafts(&self, text: &str) {
        self.until("the draft", |_| self.draft() == text);
    }

    fn surface(&self) -> Surface {
        self.window.ask(|shell, _| shell.host().window(shell.window()).unwrap().surface)
    }

    fn keep(&self, name: &str) -> Picture {
        let picture = self.window.picture();
        picture.keep(name);
        picture
    }
}

// ── the screen reader ───────────────────────────────────────────────────────────────────────

/// What a screen reader offers to use, and so has to have a name for.
const USED: [&str; 8] =
    ["AXButton", "AXTextArea", "AXTextField", "AXCheckBox", "AXRadioButton", "AXPopUpButton", "AXMenuButton", "AXLink"];

/// The system tells a screen reader what is on the page, by its name, its kind and its place, and which of it has the
/// keyboard. What it presses is pressed.
fn is_read(desk: &Desk) {
    let is_there =
        |heard: &[Heard]| [COMPOSER, SEND, NEW_CHAT_KEY].iter().all(|key| heard.iter().any(|one| one.key == *key));
    let heard = desk.outside.until(desk.process, "the page", is_there);
    let of = |key: &str| heard.iter().find(|one| one.key == key).unwrap();
    assert_eq!([COMPOSER, SEND, NEW_CHAT_KEY].map(|key| of(key).role.as_str()), ["AXTextArea", "AXButton", "AXButton"]);
    let unnamed: Vec<_> = heard
        .iter()
        .filter(|one| {
            // The buttons of the frame are the system's.
            !one.key.is_empty() && USED.contains(&one.role.as_str()) && one.name.is_empty()
        })
        .collect();
    assert!(unnamed.is_empty(), "a screen reader has no name for {unnamed:?}");
    println!("a screen reader hears {} elements, {} of them to be used", heard.len(), {
        heard.iter().filter(|one| USED.contains(&one.role.as_str()) && !one.key.is_empty()).count()
    });
    for key in [COMPOSER, SEND, NEW_CHAT_KEY] {
        let ((x, y), (left, top)) = (of(key).middle(), desk.place(key));
        assert!(
            (x - left).abs() < 3.0 && (y - top).abs() < 3.0,
            "{key} is at {:?} and not at {:?}",
            (x, y),
            (left, top)
        );
    }

    desk.takes_the_keyboard();
    desk.window.writes(WRITTEN);
    desk.drafts(WRITTEN);
    let heard = desk.outside.until(desk.process, "what was written", |heard| {
        heard.iter().any(|one| one.key == COMPOSER && one.value.contains(WRITTEN))
    });
    let with_it: Vec<_> =
        heard.iter().filter(|one| one.focused && !one.key.is_empty()).map(|one| one.key.as_str()).collect();
    assert_eq!(with_it, [COMPOSER], "one element has the keyboard");
    if !is_unseen() {
        // The system asks the window with the keyboard, which one behind all others is not.
        assert_eq!(desk.outside.focused(desk.process).map(|one| one.key).as_deref(), Some(COMPOSER));
    }
    desk.keep("2x-20-read");

    desk.outside.presses(desk.process, Surface::Settings.tab_key());
    desk.until("the settings", |_| desk.surface() == Surface::Settings);
    desk.outside.presses(desk.process, Surface::Conversation.tab_key());
    desk.until("the chat", |drawn| shown(drawn, COMPOSER).is_some());
    assert_eq!(desk.draft(), WRITTEN);
}

// ── the clipboard ───────────────────────────────────────────────────────────────────────────

/// ⌘V puts what is on the clipboard into the message, a text and a picture. Whatever comes of it, the clipboard has
/// again what was on it.
fn is_pasted(desk: &Desk) {
    const COPIED: &str = "第一行，从剪贴板来\n第二行 — with 😀";
    let own = std::env::var(CLIPBOARD).ok();
    assert_eq!(own.is_some(), is_unseen(), "behind all others a run has a clipboard of its own");
    if let Err(why) = desk.outside.keeps_the_clipboard(own.as_deref()) {
        println!("test {PASTED} ... ignored, {why}");
        std::process::exit(0);
    }
    desk.takes_the_keyboard();
    desk.outside.copies_text(COPIED);
    desk.window.key(LETTER_V, COMMAND_KEY);
    desk.drafts(COPIED);

    let file = desk.home.join("copied.png");
    let of = json!({ "window": desk.window.shown.number, "pixels": desk.home.join("copied.rgba"), "png": file });
    desk.window.screen.ask("picture", of);
    desk.outside.copies_picture(&file);
    let first = format!("{ATTACHED_FILES}#0");
    assert!(desk.window.element(&first).is_none());
    desk.window.key(LETTER_V, COMMAND_KEY);
    desk.until("the picture with the message", |drawn| shown(drawn, &first).is_some());
    assert_eq!(desk.draft(), COPIED, "the text stays as it was");
    desk.keep("2x-21-pasted");
    desk.outside.gives_the_clipboard_back();
}

// ── a file ──────────────────────────────────────────────────────────────────────────────────

/// A file goes from another window onto the field for messages, by the hand of the system. Nobody can drag behind all
/// others: there the window is told of a file that is over it.
fn is_dropped(desk: &Desk) {
    let file = desk.home.join("会议纪要.txt");
    std::fs::write(&file, "原生窗口\n").unwrap();
    let first = format!("{ATTACHED_FILES}#0");
    assert!(desk.window.element(&first).is_none());
    if is_unseen() {
        let [x, y, width, height] = desk.window.element(COMPOSER).unwrap().visible;
        let over =
            json!({ "window": desk.window.shown.number, "x": x + width / 2.0, "y": y + height / 2.0, "file": file });
        assert_eq!(desk.window.screen.ask("drop", over), json!(true), "the window takes the file");
    } else {
        // The window it comes from is over the middle of this one, away from the field.
        let (from, to) = (desk.point(desk.window.shown.size.0 / 2.0, 120.0), desk.place(COMPOSER));
        desk.outside.does("drag", json!({ "process": desk.process, "file": file, "from": from, "to": to }));
    }
    desk.until("the file with the message", |drawn| {
        shown(drawn, &first).is_some()
            && drawn.iter().any(|info| info.text.as_deref().is_some_and(|t| t.contains("会议纪要")))
    });
    desk.keep("2x-22-dropped");
}

// ── the keyboard ────────────────────────────────────────────────────────────────────────────

/// The system leaves the keyboard with another program, before the user presses on the page and after. The window does
/// not look as if it had the keyboard. As soon as the user gives it the keyboard typing works, and when they take it
/// back it is over.
///
/// What is typed goes to the program in front, whoever that is, so nothing is typed while it is another one. A key that
/// is sent to this one all the same would say nothing: the system hands it none then.
fn is_denied(desk: &Desk) {
    // Told at the end: it hides nothing of what else goes wrong.
    let claims = RefCell::new(Vec::new());
    let is_without_it = |draft: &str, when: &str, picture: &str| {
        assert!(!desk.has_the_keyboard(), "{when}: the system gave the window the keyboard");
        assert_ne!(desk.outside.in_front(), desk.process, "{when}: it came to the front");
        assert_eq!(desk.draft(), draft, "{when}");
        if desk.keep(picture).shows_a_caret(COMPOSER) {
            claims.borrow_mut().push(when.to_owned());
        }
    };
    is_without_it("", "after it opened", "2x-23-opened");
    // The mouse gives it the field, and not the keyboard: another program is in front.
    desk.window.click(COMPOSER);
    thread::sleep(A_MOMENT);
    is_without_it("", "after a press on the field", "2x-23-without-the-keyboard");

    desk.takes_the_keyboard();
    desk.types(HEARD);
    desk.drafts(HEARD);
    assert!(desk.keep("2x-24-with-the-keyboard").shows_a_caret(COMPOSER), "nobody sees where the text goes");

    desk.leaves_the_keyboard();
    thread::sleep(A_MOMENT);
    is_without_it(HEARD, "after the user went elsewhere", "2x-24-left");
    assert_eq!(claims.take(), Vec::<String>::new(), "a caret says that the window has the keyboard");
}

// ── the size ────────────────────────────────────────────────────────────────────────────────

/// ⌘+ and ⌘- change the size of everything, and ⌘0 brings back what was there.
fn is_zoomed(desk: &Desk) {
    desk.takes_the_keyboard();
    let presses = |before: Picture, key, shift: u64, name: &str| {
        desk.window.key(key, COMMAND_KEY | shift);
        // The page has fewer points of its own then, each of them larger.
        let across = before.elements[0].rect[2];
        desk.until(name, |drawn| (drawn[0].rect[2] - across).abs() > 1.0);
        let after = desk.keep(name);
        assert_eq!(after.problems(ColorMode::Light), Vec::<String>::new(), "{name}");
        after
    };
    let high = |picture: &Picture| picture.height_of(SEND);
    let first = desk.window.picture();
    let size = [first.width, first.height].map(|pixels| u32::try_from(pixels).unwrap());
    let (at_first, before) = (high(&first), (size[0], size[1], first.rgba().to_vec()));
    let larger = presses(first, PLUS, SHIFT_KEY, "2x-25-larger");
    let one_step = high(&larger);
    assert!(one_step > at_first + 1.0, "{one_step} is not more than {at_first}");
    let largest = presses(larger, (PLUS.0, "="), 0, "2x-26-larger-still");
    assert!(high(&largest) > one_step + 1.0, "{} is not more than {one_step}", high(&largest));
    let smaller = presses(largest, MINUS, 0, "2x-27-smaller");
    assert!((high(&smaller) - one_step).abs() < 1.0, "{} is not {one_step}", high(&smaller));
    presses(smaller, ZERO, 0, "2x-28-as-at-first");
    // Of 255 steps of a colour nobody sees one.
    desk.window.comes_to(&before, 1);
}
