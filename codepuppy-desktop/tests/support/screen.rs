//! A real window of the application, for a test that uses it as a user does and looks at what is on it.
//!
//! The hands are `window-driver.m`: it is compiled for the run and loaded into the program under test, posts
//! the events of the mouse and the keyboard to it and writes as an input method does. The eyes are the same:
//! what a window presented is read back from its own surface, and the window says which elements are drawn on
//! it. Neither needs a permission of the operating system, and no other window is ever looked at.
//!
//! Nothing of the user this test runs for is within reach, which [`Screen::is_alone`] shows before a window
//! opens. The windows open behind the keyboard and leave the focus where it is.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_ui::host::{App, AppHandle, ElementInfo, Tx, write_png};
use codepuppy_ui::{ColorMode, Palette, Swatch};
use serde_json::{Value, json};

// The driver is in the program once, whoever of the two asks for it.
use super::supervised::driver::SOCKET;
pub use super::supervised::driver::{driver_at, is_unseen, make_driver};

/// Names a folder that keeps the pictures.
pub const PICTURES: &str = "CODEPUPPY_ON_SCREEN_PICTURES";
const PATIENCE: Duration = Duration::from_secs(20);
/// Return, as macOS numbers its keys.
pub const RETURN: (u16, &str) = (36, "\r");
pub const COMMAND_KEY: u64 = 1 << 20;
pub const SHIFT_KEY: u64 = 1 << 17;

/// This program, to be started once more with the driver in it and nothing of the user's around it. With
/// `one_pixel` its windows have one pixel to a point on every display: the system draws a program that says
/// it knows no other scale that way, and enlarges what it drew.
pub fn program(home: &Path, one_pixel: bool) -> Command {
    make_driver(home);
    let own = std::env::current_exe().unwrap();
    let program = if one_pixel { one_pixel_bundle(home, &own) } else { own };
    driven(home, "driver", program)
}

/// `program` with the driver that lies in `home` in it, which listens at `socket` there.
pub fn driven(home: &Path, socket: &str, program: PathBuf) -> Command {
    let mut program = Command::new(program);
    program.envs(driver_at(home, socket)).env("RUNE_OPEN_INACTIVE", "1");
    for own in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "OPENCODE_TEST_HOME"] {
        program.env(own, home.join(own));
    }
    program
}

/// The same program beside this one, in the same home.
pub fn another(home: &Path) -> Command {
    driven(home, "another", std::env::current_exe().unwrap())
}

/// The program `own` in a bundle that says it draws one pixel to a point.
fn one_pixel_bundle(home: &Path, own: &Path) -> PathBuf {
    let app = home.join("OnScreen.app");
    bundle(&app, own, "com.tide.codepuppy.on-screen-check", "<key>NSHighResolutionCapable</key><false/>")
}

/// The program `own` as the application `identifier` at `app`, with no Dock icon and what `more` says of it.
pub fn bundle(app: &Path, own: &Path, identifier: &str, more: &str) -> PathBuf {
    let contents = app.join("Contents");
    std::fs::create_dir_all(contents.join("MacOS")).unwrap();
    let list = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>on-screen</string>
<key>CFBundleIdentifier</key><string>{identifier}</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>LSUIElement</key><true/>
{more}
</dict></plist>
"#
    );
    std::fs::write(contents.join("Info.plist"), list).unwrap();
    let program = contents.join("MacOS/on-screen");
    std::fs::copy(own, &program).unwrap();
    program
}

/// The driver of this program.
#[derive(Clone)]
pub struct Screen(Arc<Mutex<BufReader<UnixStream>>>);

/// A window as the operating system has it.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub number: i64,
    pub size: (f64, f64),
    pub scale: f64,
    /// It has the keyboard.
    pub is_key: bool,
    /// Some of it is to be seen, as the operating system says.
    pub in_view: bool,
}

/// What a case that found no fault may say of itself.
pub fn verdict() -> &'static str {
    if is_unseen() { "ignored, used without a fault behind the other windows, but on no screen" } else { "ok" }
}

impl Screen {
    /// Beside whoever works here the program has not come forward, not for a moment.
    #[track_caller]
    pub fn stayed_back(&self) {
        assert!(
            !is_unseen() || self.facts()["activations"] == json!(0),
            "it took the keyboard from whoever works here"
        );
    }

    pub fn reach() -> Self {
        let socket = std::env::var_os(SOCKET).expect("the driver was loaded into this program");
        Self::of(UnixStream::connect(socket).expect("the driver listens"))
    }

    /// The driver of another program, which listens at `socket` in `home` as soon as that one runs.
    pub fn of_another(home: &Path, socket: &str) -> Self {
        let deadline = Instant::now() + 3 * PATIENCE;
        loop {
            match UnixStream::connect(home.join(socket)) {
                Ok(stream) => return Self::of(stream),
                Err(error) => assert!(Instant::now() < deadline, "{socket} does not listen: {error}"),
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn of(stream: UnixStream) -> Self {
        Self(Arc::new(Mutex::new(BufReader::new(stream))))
    }

    /// Has the driver do `what`. What it says comes back.
    pub fn ask(&self, what: &str, mut with: Value) -> Value {
        with["do"] = json!(what);
        let mut stream = self.0.lock().unwrap();
        stream.get_mut().write_all(format!("{with}\n").as_bytes()).unwrap();
        let mut line = String::new();
        stream.read_line(&mut line).unwrap();
        let mut said: Value = serde_json::from_str(&line).unwrap_or_else(|_| panic!("{what}: {line:?}"));
        assert!(said["error"].is_null(), "{what} {with}: {said}");
        said["said"].take()
    }

    /// Nothing of the user this test runs for can be reached or asked for, and the program is not the
    /// installed one. To be shown before a window opens; `home` holds everything there is.
    pub fn is_alone(&self, home: &Path, data_root: &Path) {
        let facts = self.facts();
        let home = home.canonicalize().unwrap();
        let inside = |path: &Path| path.canonicalize().unwrap().starts_with(&home);
        assert_eq!(facts["refuses"], json!(true), "the key store of this computer is out of reach: {facts}");
        assert!(inside(Path::new(facts["home"].as_str().unwrap())), "{facts}");
        assert!(inside(data_root), "{}", data_root.display());
        assert!(!facts["bundle"].as_str().unwrap().starts_with("/Applications"), "{facts}");
        assert_eq!(facts["asked"], json!([]), "{facts}");
        assert_eq!(facts["activations"], json!(0), "{facts}");
    }

    pub fn facts(&self) -> Value {
        self.ask("facts", json!({}))
    }

    /// The keyboard stayed with whoever works on this computer, and nothing asked for what would have shown
    /// a prompt.
    pub fn left_the_user_alone(&self) {
        let facts = self.facts();
        assert_eq!((&facts["activations"], &facts["asked"]), (&json!(0), &json!([])), "{facts}");
        // The windows were on the screen all along, or no case of this run passes.
        if !is_unseen() {
            assert!(self.windows().iter().all(|window| window.in_view), "{:?}", self.windows());
        }
    }

    /// The windows on the screen, the oldest first.
    pub fn windows(&self) -> Vec<Shown> {
        let said = self.ask("windows", json!({}));
        let number = |window: &Value, name: &str| window[name].as_f64().unwrap();
        let shown = said.as_array().unwrap().iter().filter(|window| window["visible"] == json!(true));
        let mut shown: Vec<Shown> = shown
            .map(|window| Shown {
                number: window["window"].as_i64().unwrap(),
                size: (number(window, "width"), number(window, "height")),
                scale: number(window, "scale"),
                is_key: window["key"] == json!(true),
                in_view: window["onScreen"] == json!(true),
            })
            .collect();
        shown.sort_by_key(|window| window.number);
        shown
    }

    /// The first window of the program once it is open, wherever that is: nobody has to see it.
    pub fn first_window(&self) -> Shown {
        let deadline = Instant::now() + 3 * PATIENCE;
        loop {
            if let Some(first) = self.windows().into_iter().next() {
                return first;
            }
            assert!(Instant::now() < deadline, "no window opened");
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// Presses the middle of what is to be seen of `element` in `window`, with the mouse.
    pub fn click(&self, window: &Shown, element: &ElementInfo) {
        let [x, y, width, height] = element.visible;
        self.ask("click", json!({ "window": window.number, "x": x + width / 2.0, "y": y + height / 2.0 }));
    }

    /// The window that is not one of `known`, once it is there and nothing covers it.
    pub fn opened(&self, known: &[i64]) -> Shown {
        let deadline = Instant::now() + PATIENCE;
        let mut raised = false;
        loop {
            match self.windows().into_iter().find(|window| !known.contains(&window.number)) {
                Some(new) if is_unseen() || (raised && new.in_view) => return new,
                Some(new) if !raised => {
                    self.ask("raise", json!({ "window": new.number }));
                    raised = true;
                }
                Some(_) => assert!(Instant::now() < deadline, "the screen is off or locked"),
                None => assert!(Instant::now() < deadline, "no window opened"),
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

/// One window under test: what the operating system shows, and the state behind it.
pub struct Window<S: 'static> {
    pub screen: Screen,
    pub shown: Shown,
    pub handle: AppHandle<S>,
}

/// Has `app` open its window behind the keyboard, as one of no Dock icon.
pub fn in_the_background<S>(app: &mut App<S>) -> AppHandle<S> {
    (app.accessory, app.open_inactive) = (true, true);
    app.handle()
}

impl<S: 'static> Window<S> {
    /// Has the window do `work` and waits for what it says.
    pub fn ask<T: Send + 'static>(&self, work: impl FnOnce(&mut S, &mut Tx) -> T + Send + 'static) -> T {
        self.hears(move |tell| {
            move |state: &mut S, tx: &mut Tx| {
                tell.send(work(state, tx)).ok();
            }
        })
    }

    fn hears<T: Send + 'static, F: FnOnce(&mut S, &mut Tx) + Send + 'static>(
        &self,
        work: impl FnOnce(mpsc::Sender<T>) -> F,
    ) -> T {
        let (tell, heard) = mpsc::channel();
        self.handle.update(work(tell));
        heard.recv_timeout(PATIENCE).expect("the window answers")
    }

    /// Everything on the last frame that was presented.
    pub fn elements(&self) -> Vec<ElementInfo> {
        self.hears(|tell| {
            move |_: &mut S, tx: &mut Tx| {
                tx.read_elements(move |_: &mut S, elements, _| drop(tell.send(elements.to_vec())));
            }
        })
    }

    pub fn element(&self, key: &str) -> Option<ElementInfo> {
        self.elements().into_iter().find(|info| info.key.as_deref() == Some(key) && !info.exiting)
    }

    /// Waits for a frame `done` holds for, and returns what is on it.
    #[track_caller]
    pub fn until(&self, what: &str, done: impl Fn(&[ElementInfo]) -> bool) -> Vec<ElementInfo> {
        self.within(3 * PATIENCE, what, done)
    }

    #[track_caller]
    pub fn within(&self, limit: Duration, what: &str, done: impl Fn(&[ElementInfo]) -> bool) -> Vec<ElementInfo> {
        let deadline = Instant::now() + limit;
        loop {
            let elements = self.elements();
            if done(&elements) {
                return elements;
            }
            assert!(Instant::now() < deadline, "{what} did not happen: {:?}", texts(&elements));
            thread::sleep(Duration::from_millis(15));
        }
    }

    #[track_caller]
    pub fn shows(&self, text: &str) {
        self.until(text, |elements| elements.iter().any(|info| info.text.as_deref().is_some_and(|t| t.contains(text))));
    }

    fn drive(&self, what: &str, mut with: Value) -> Value {
        with["window"] = json!(self.shown.number);
        self.screen.ask(what, with)
    }

    /// Presses the middle of what is to be seen of `key`, with the mouse.
    #[track_caller]
    pub fn click(&self, key: &str) {
        let drawn = self.until(key, |elements| elements.iter().any(|info| is_reachable(info, key)));
        self.screen.click(&self.shown, drawn.iter().find(|info| is_reachable(info, key)).unwrap());
    }

    /// Leaves the pointer in the corner of the window, where nothing answers to it.
    pub fn point_at_nothing(&self) {
        self.drive("move", json!({ "x": 1.0, "y": 1.0 }));
    }

    /// Turns the wheel over `key` by `points`, downwards when it is negative.
    pub fn wheel(&self, key: &str, points: i32) {
        let [x, y, width, height] = self.element(key).unwrap_or_else(|| panic!("{key} is not drawn")).visible;
        self.drive("move", json!({ "x": x + width / 2.0, "y": y + height / 2.0 }));
        self.drive("wheel", json!({ "by": points }));
    }

    /// Presses the key `code`, which writes `characters`, with the modifiers `flags`.
    pub fn key(&self, (code, characters): (u16, &str), flags: u64) {
        self.drive("key", json!({ "code": code, "characters": characters, "flags": flags }));
    }

    /// Shows `typed` as an input method does while the user composes.
    pub fn marks(&self, typed: &str) {
        assert_eq!(self.drive("mark", json!({ "text": typed })), json!(true), "{typed} is being composed");
    }

    /// Ends the composition, if there is one, with `text`.
    pub fn writes(&self, text: &str) {
        assert_eq!(self.drive("write", json!({ "text": text })), json!(false), "{text} is written");
    }

    /// Tells the window that it has the keyboard, or has it no more. No other window learns of it, and
    /// whoever works on this computer goes on typing where they are.
    pub fn focus(&self, has: bool) {
        self.drive("focus", json!({ "has": has }));
    }

    /// Where the input method puts its candidates.
    pub fn caret(&self) -> [f32; 4] {
        serde_json::from_value(self.drive("caret", json!({}))).unwrap()
    }

    pub fn resize(&mut self, width: f64, height: f64) {
        self.drive("resize", json!({ "width": width, "height": height }));
        let deadline = Instant::now() + PATIENCE;
        loop {
            let shown = self.screen.windows().into_iter().find(|shown| shown.number == self.shown.number).unwrap();
            if shown.size == (width, height) {
                self.shown = shown;
                return;
            }
            assert!(Instant::now() < deadline, "the window stays {:?}", shown.size);
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// What the window presents once it is at rest, with the elements on it.
    #[track_caller]
    pub fn picture(&self) -> Picture {
        self.picture_once(restless)
    }

    /// The window shows `wanted` within a few seconds, but for `by` steps of a colour. What fades, as a tip or a shadow
    /// does, is no element whose rest [`Self::picture`] could wait for.
    #[track_caller]
    pub fn comes_to(&self, wanted: &(u32, u32, Vec<u8>), by: u8) {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let picture = self.picture();
            let off = picture.differs_from(wanted);
            if off.keys().all(|step| *step <= by) {
                return;
            }
            if Instant::now() > deadline {
                picture.keep("differs-in-the-window");
                if let Some(folder) = std::env::var_os(PICTURES) {
                    write_png(&Path::new(&folder).join("differs-wanted.png"), wanted.0, wanted.1, &wanted.2).unwrap();
                }
                panic!("the window shows something else, by steps of a colour: {off:?}");
            }
        }
    }

    /// [`Self::picture`] while an answer arrives: a clock goes on then, and marks turn in their places.
    #[track_caller]
    pub fn picture_at_work(&self) -> Picture {
        self.picture_once(|before, after| {
            let is_a_clock = |info: &ElementInfo| info.key.as_deref().is_some_and(|key| key.ends_with(":clock"));
            let (mut was, mut is) = (before.to_vec(), after.to_vec());
            for (was, is) in was.iter_mut().zip(&mut is) {
                if was.path == is.path && was.rect == is.rect && (is.text.is_none() || is_a_clock(is)) {
                    is.moving = false;
                    *was = is.clone();
                }
            }
            restless(&was, &is)
        })
    }

    #[track_caller]
    fn picture_once(&self, restless: impl Fn(&[ElementInfo], &[ElementInfo]) -> Vec<String>) -> Picture {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let before = self.elements();
            // What is on its way to the screen by now is there after the next frame.
            thread::sleep(Duration::from_millis(60));
            let mut picture = Picture::of(&self.screen, &self.shown);
            picture.elements = self.elements();
            // The page is measured in points of its own, which are larger than those of the window once the user made
            // everything larger.
            picture.scale = picture.width as f32 / picture.elements[0].rect[2];
            let restless = restless(&before, &picture.elements);
            if restless.is_empty() {
                return picture;
            }
            assert!(Instant::now() < deadline, "the window does not come to rest: {restless:?}");
        }
    }
}

fn is_reachable(info: &ElementInfo, key: &str) -> bool {
    let is_it = info.key.as_deref() == Some(key) && !info.exiting && !info.disabled;
    is_it && info.visible[2] > 1.0 && info.visible[3] > 1.0
}

/// What is not on both frames, or is on its way to another place on the second.
fn restless(before: &[ElementInfo], after: &[ElementInfo]) -> Vec<String> {
    if before.len() != after.len() {
        return vec![format!("{} elements became {}", before.len(), after.len())];
    }
    let same = |(a, b): &(&ElementInfo, &ElementInfo)| {
        (&a.path, &a.text, a.rect, a.fill, a.opacity) == (&b.path, &b.text, b.rect, b.fill, b.opacity) && !b.moving
    };
    let other = before.iter().zip(after).filter(|pair| !same(pair));
    other.map(|(a, b)| format!("{:?}: {:?} at {:?}, moving {}", b.key, b.text, [a.rect, b.rect], b.moving)).collect()
}

/// Every text on a frame, for a message.
fn texts(elements: &[ElementInfo]) -> Vec<(&str, &str)> {
    elements.iter().filter_map(|info| Some((info.key.as_deref().unwrap_or("-"), info.text.as_deref()?))).collect()
}

// ── the picture ─────────────────────────────────────────────────────────────────────────────

/// What a window presented, and what is drawn where on it.
pub struct Picture {
    pub width: usize,
    pub height: usize,
    /// Pixels to a point.
    pub scale: f32,
    rgba: Vec<u8>,
    png: Vec<u8>,
    pub elements: Vec<ElementInfo>,
}

type Rgb = [i32; 3];

fn distance(a: Rgb, b: Rgb) -> i32 {
    a.iter().zip(b).map(|(a, b)| (a - b).abs()).max().unwrap()
}

fn rgb(swatch: Swatch) -> Rgb {
    let [red, green, blue, _] = swatch.packed().to_be_bytes();
    [red, green, blue].map(i32::from)
}

/// The part two rectangles share, `[x, y, width, height]` each.
fn shared([ax, ay, aw, ah]: [f32; 4], [bx, by, bw, bh]: [f32; 4]) -> (f32, f32) {
    ((ax + aw).min(bx + bw) - ax.max(bx), (ay + ah).min(by + bh) - ay.max(by))
}

impl Picture {
    /// What `window` presented last. Which elements are on it is for the caller to say.
    pub fn of(screen: &Screen, window: &Shown) -> Self {
        let home = PathBuf::from(std::env::var_os("CFFIXED_USER_HOME").unwrap());
        let (pixels, png) = (home.join("picture.rgba"), home.join("picture.png"));
        let said = screen.ask("picture", json!({ "window": window.number, "pixels": pixels, "png": png }));
        let number = |name: &str| usize::try_from(said[name].as_u64().unwrap()).unwrap();
        Self {
            width: number("width"),
            height: number("height"),
            scale: said["scale"].as_f64().unwrap() as f32,
            rgba: std::fs::read(pixels).unwrap(),
            png: std::fs::read(png).unwrap(),
            elements: Vec::new(),
        }
    }

    /// The same, once what the window presents stays as it is.
    pub fn at_rest(screen: &Screen, window: &Shown) -> Self {
        let deadline = Instant::now() + PATIENCE;
        let mut before = Self::of(screen, window);
        loop {
            thread::sleep(Duration::from_millis(120));
            let after = Self::of(screen, window);
            if after.rgba == before.rgba {
                return after;
            }
            assert!(Instant::now() < deadline, "the window does not come to rest");
            before = after;
        }
    }

    /// Keeps the picture as `name` where the run was told to.
    pub fn keep(&self, name: &str) {
        if let Some(folder) = std::env::var_os(PICTURES) {
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(Path::new(&folder).join(format!("{name}.png")), &self.png).unwrap();
        }
    }

    /// Its pixels, as bytes of red, green, blue and alpha.
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// How many pixels high `key` is drawn.
    pub fn height_of(&self, key: &str) -> f32 {
        let is_it = |info: &&ElementInfo| info.key.as_deref() == Some(key);
        self.elements.iter().find(is_it).unwrap().rect[3] * self.scale
    }

    /// Whether the caret of the field `key` is to be seen. Its element is there whether it is drawn or not, so this goes
    /// by the pixels: a bar as high as the letters, over the ground of the field.
    pub fn shows_a_caret(&self, key: &str) -> bool {
        let caret = format!("{key}:caret");
        self.elements.iter().any(|info| info.key.as_deref() == Some(&caret) && self.is_a_bar(info))
    }

    fn is_a_bar(&self, info: &ElementInfo) -> bool {
        let [left, top, width, height] = info.visible;
        if info.exiting || height <= 1.0 {
            return false;
        }
        let at = |points: f32| (points * self.scale) as usize;
        let rows = || at(top + height * 0.2)..at(top + height * 0.8);
        let mut around = BTreeMap::<Rgb, usize>::new();
        for row in rows() {
            for column in at((left - 8.0).max(0.0))..at(left + 8.0).min(self.width) {
                *around.entry(self.pixel(column, row)).or_default() += 1;
            }
        }
        let ground = *around.iter().max_by_key(|(_, count)| **count).unwrap().0;
        rows().all(|row| contrast(self.pixel(at(left + width / 2.0), row), ground) >= 2.0)
    }

    fn pixel(&self, x: usize, y: usize) -> Rgb {
        let at = (y * self.width + x) * 4;
        [0, 1, 2].map(|channel| i32::from(self.rgba[at + channel]))
    }

    /// How many pixels of `rgba` are not those of the picture, by the most any channel is off.
    pub fn differs_from(&self, (width, height, rgba): &(u32, u32, Vec<u8>)) -> BTreeMap<u8, usize> {
        assert_eq!((self.width, self.height), (*width as usize, *height as usize));
        let mut off = BTreeMap::new();
        for (own, other) in self.rgba.as_chunks::<4>().0.iter().zip(rgba.as_chunks::<4>().0) {
            let by = own.iter().zip(other).take(3).map(|(own, other)| own.abs_diff(*other)).max().unwrap();
            *off.entry(by).or_default() += usize::from(by > 0);
        }
        off.remove(&0);
        off
    }

    /// How often each colour is in the part of the picture under `rect`.
    fn colours(&self, [x, y, width, height]: [f32; 4]) -> BTreeMap<Rgb, usize> {
        let pixels = |from: f32, length: f32, end: usize| {
            let at = |points: f32| ((points * self.scale).round().max(0.0) as usize).min(end);
            at(from)..at(from + length)
        };
        let mut colours = BTreeMap::new();
        for row in pixels(y, height, self.height) {
            for column in pixels(x, width, self.width) {
                *colours.entry(self.pixel(column, row)).or_default() += 1;
            }
        }
        colours
    }

    /// Whether `info` is the text a screen reader finds over the same text that is drawn. It has no colour.
    fn is_published(&self, info: &ElementInfo) -> bool {
        let is_clear = |info: &ElementInfo| info.text_color.is_some_and(|colour| colour.a == 0.0);
        let covers = |drawn: &ElementInfo| {
            let (wide, high) = shared(info.visible, drawn.visible);
            drawn.text == info.text && !is_clear(drawn) && wide > 1.0 && high > 1.0
        };
        is_clear(info) && self.elements.iter().any(covers)
    }

    /// The texts a user sees, each with the part of it that is in view.
    fn seen(&self) -> impl Iterator<Item = (&ElementInfo, &str)> {
        self.elements.iter().filter_map(|info| {
            // A name for readers alone is set in no letters.
            let text = info.text.as_deref().filter(|text| !text.trim().is_empty() && info.text_style.is_some())?;
            let seen = info.opacity > 0.5 && info.layer_opacity > 0.5 && !info.exiting && !self.is_published(info);
            (seen && info.visible[2] > 1.0 && info.visible[3] > 1.0).then_some((info, text))
        })
    }

    /// What is wrong with the picture of a window in `look`: a text that is not to be seen, a ground of
    /// another look, something cut off, something over something else.
    pub fn problems(&self, look: ColorMode) -> Vec<String> {
        let palette = Palette::for_mode(look);
        let grounds = [palette.window_background, palette.canvas, palette.panel_background].map(rgb);
        let every = [Palette::LIGHT, Palette::DARK]
            .map(|palette| [palette.window_background, palette.canvas, palette.panel_background].map(rgb))
            .concat();
        let mut problems = Vec::new();
        // The surface it is presented on may round a colour.
        let corner = self.pixel(self.width - 1, self.height / 2);
        if grounds.iter().all(|ground| distance(corner, *ground) > 3) {
            problems.push(format!("the window ends in {corner:?}, which is no ground of {look:?}"));
        }
        let (across, down) = (self.width as f32 / self.scale, self.height as f32 / self.scale);
        let seen: Vec<_> = self.seen().collect();
        if seen.is_empty() {
            problems.push(String::from("there is no text"));
        }
        for (info, text) in &seen {
            let key = info.key.as_deref().unwrap_or("-");
            let colours = self.colours(info.visible);
            let (ground, _) = colours.iter().max_by_key(|(_, count)| **count).unwrap();
            // By twice the light a text can be told from its ground, one that is switched off too.
            let ink: usize =
                colours.iter().filter(|(colour, _)| contrast(**colour, *ground) >= 2.0).map(|(_, n)| n).sum();
            // The dot of a single full stop is about a point across.
            if (ink as f32) < self.scale * self.scale {
                problems.push(format!("{key}: {text:?} is not to be seen on {ground:?}"));
            }
            let is_light = luminance(*ground) > 0.18;
            // A button, a notice, a badge or a picture brings a ground of its own, which may be the one of the other look.
            let is_plain = is_ground(&every, *ground)
                && !self.is_in(info, |above| (above.fill.a > 0.5 || above.role == "img") && above.rect[3] < 48.0);
            if is_plain && is_light != (look == ColorMode::Light) {
                problems.push(format!("{key}: {text:?} stands on {ground:?} in {look:?}"));
            }
            let [x, y, width, height] = info.rect;
            // A part of what is in something that scrolls may be out of view.
            let scrolls = self.is_in(info, |above| above.scroll_axes != [false; 2]);
            let inside = x >= -0.5 && x + width <= across + 0.5 && y >= -0.5 && y + height <= down + 0.5;
            let whole = (info.visible[2] - width).abs() < 1.0 && (info.visible[3] - height).abs() < 1.0;
            if info.text_cut || (!scrolls && !(inside && whole)) {
                problems.push(format!("{key}: {text:?} is cut off at {:?} of {:?}", info.visible, info.rect));
            }
        }
        let is_caret = |info: &&ElementInfo| info.key.as_deref().is_some_and(|key| key.ends_with(":caret"));
        let carets = self.elements.iter().filter(is_caret).filter(|info| self.is_a_bar(info)).count();
        if carets > 1 {
            problems.push(format!("there are {carets} carets, and the keyboard is in one field"));
        }
        for (at, (one, text)) in seen.iter().enumerate() {
            for (other, over) in &seen[at + 1..] {
                let (wide, high) = shared(one.visible, other.visible);
                if wide > 1.0 && high > 2.0 && one.raised == other.raised && one.path != other.path {
                    problems.push(format!("{text:?} and {over:?} are drawn over each other"));
                }
            }
        }
        problems
    }

    /// Whether something around `info` is as `is_it` wants it.
    fn is_in(&self, info: &ElementInfo, is_it: impl Fn(&ElementInfo) -> bool) -> bool {
        let above = |info: &ElementInfo| info.parent.map(|at| &self.elements[at]);
        std::iter::successors(above(info), |info| above(info)).any(is_it)
    }
}

fn is_ground(grounds: &[Rgb], colour: Rgb) -> bool {
    grounds.iter().any(|ground| distance(*ground, colour) <= 3)
}

/// Relative luminance and contrast of WCAG 2.
fn luminance(colour: Rgb) -> f32 {
    let linear = |channel: i32| {
        let value = channel as f32 / 255.0;
        if value <= 0.040_45 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
    };
    let [red, green, blue] = colour.map(linear);
    0.2126 * red + 0.7152 * green + 0.0722 * blue
}

fn contrast(a: Rgb, b: Rgb) -> f32 {
    let (a, b) = (luminance(a) + 0.05, luminance(b) + 0.05);
    if a > b { a / b } else { b / a }
}
