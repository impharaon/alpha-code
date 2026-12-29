//! `outside.m`, compiled for a run: somebody beside a program, who reads it through the accessibility interface of the
//! system, sends its process keys and clicks, drags a file onto it and keeps the clipboard of whoever works here.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const OUTSIDE: &str = include_str!("outside.m");
/// The file whose age tells whoever watches when the computer was last touched from here (`outside watch`).
const OWN_HAND: &str = "CODEPUPPY_ON_SCREEN_HAND";
const PATIENCE: Duration = Duration::from_secs(20);

/// The keys of the tests as macOS numbers them, each with what it writes.
pub const PLUS: (u16, &str) = (24, "+");
pub const MINUS: (u16, &str) = (27, "-");
pub const ZERO: (u16, &str) = (29, "0");
pub const LETTER_V: (u16, &str) = (9, "v");
pub const LETTER_Q: (u16, &str) = (12, "q");

/// Compiles the helper into `folder`.
pub fn make(folder: &Path) -> PathBuf {
    let (source, program) = (folder.join("outside.m"), folder.join("outside"));
    std::fs::write(&source, OUTSIDE).unwrap();
    let made = Command::new("/usr/bin/clang")
        .args(["-fobjc-arc", "-O1", "-Wall", "-Werror", "-framework", "AppKit", "-framework", "ApplicationServices"])
        .args(["-framework", "IOKit", "-o"])
        .args([&program, &source])
        .output()
        .unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    program
}

/// What a screen reader is told of one element.
#[derive(Clone, Debug)]
pub struct Heard {
    /// Its place in what was heard, by which it is pressed.
    at: usize,
    /// The place of what it is in.
    pub within: Option<usize>,
    pub role: String,
    pub name: String,
    pub value: String,
    /// The key of the element on the page.
    pub key: String,
    pub enabled: bool,
    pub focused: bool,
    /// On the screen, from its upper left corner: `[x, y, width, height]`.
    pub rect: [f64; 4],
}

impl Heard {
    fn of(at: usize, said: &Value) -> Self {
        let text = |name: &str| said[name].as_str().unwrap_or_default().to_owned();
        let [title, description] = ["title", "description"].map(text);
        Self {
            at,
            within: said["in"].as_u64().map(|at| usize::try_from(at).unwrap()),
            role: text("role"),
            name: if title.is_empty() { description } else { title },
            value: text("value"),
            key: text("identifier"),
            enabled: said["enabled"] != json!(0) && said["enabled"] != json!(false),
            focused: said["focused"] == json!(1) || said["focused"] == json!(true),
            rect: serde_json::from_value(said["rect"].clone()).unwrap_or_default(),
        }
    }

    pub fn says(&self, text: &str) -> bool {
        self.name.contains(text) || self.value.contains(text)
    }

    pub fn middle(&self) -> (f64, f64) {
        let [x, y, width, height] = self.rect;
        (x + width / 2.0, y + height / 2.0)
    }
}

/// The helper of a run. Dropped, or with the program that started it gone, it gives the clipboard back.
pub struct Outside {
    program: Mutex<(Child, Option<ChildStdin>, BufReader<ChildStdout>)>,
    inside: Mutex<Option<Inside>>,
}

/// Asks the driver in the program under test.
type Inside = Box<dyn Fn(&str, Value) -> Value + Send>;

impl Outside {
    pub fn start(folder: &Path) -> Self {
        let own_hand = std::env::var_os(OWN_HAND).map_or_else(|| folder.join("own-hand"), PathBuf::from);
        let mut program = Command::new(make(folder));
        let mut program = program.arg(own_hand).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let (asks, says) = (program.stdin.take(), BufReader::new(program.stdout.take().unwrap()));
        Self { program: Mutex::new((program, asks, says)), inside: Mutex::default() }
    }

    /// Has what a screen reader hears and presses asked of the program itself. While the screen is locked the system
    /// tells it to no other program, only that there is one: that is for a run that counts for nothing.
    pub fn asks_inside(&self, asks: impl Fn(&str, Value) -> Value + Send + 'static) {
        *self.inside.lock().unwrap() = Some(Box::new(asks));
    }

    /// What has to do with a screen reader, asked of whom it is asked in this run.
    fn listens(&self, what: &str, with: Value) -> Value {
        match &*self.inside.lock().unwrap() {
            Some(asks) => asks(what, with),
            None => self.ask(what, with),
        }
    }

    pub fn ask(&self, what: &str, mut with: Value) -> Value {
        with["do"] = json!(what);
        let mut program = self.program.lock().unwrap();
        writeln!(program.1.as_mut().unwrap(), "{with}").unwrap();
        let mut line = String::new();
        program.2.read_line(&mut line).unwrap();
        let mut said: Value = serde_json::from_str(&line).unwrap_or_else(|_| panic!("{what}: {line:?}"));
        assert!(said["error"].is_null(), "{what}: {said}");
        said["said"].take()
    }

    /// Has it do what it says yes to, or says why it did not.
    #[track_caller]
    pub fn does(&self, what: &str, with: Value) {
        assert_eq!(self.ask(what, with), json!(true), "{what}");
    }

    /// What the system never granted the program this run was started from. It is not asked for.
    pub fn lacks(&self) -> Option<&'static str> {
        let may = self.ask("may", json!({}));
        let lacks = |what: &str| may[what] != json!(true);
        lacks("reads")
            .then_some("the system lets nothing here read another program (Accessibility)")
            .or_else(|| lacks("posts").then_some("the system lets nothing here send another program a key"))
    }

    /// The process the keyboard belongs to.
    pub fn in_front(&self) -> u64 {
        self.ask("may", json!({}))["front"].as_u64().unwrap()
    }

    /// Everything `process` tells a screen reader now.
    pub fn hears(&self, process: u64) -> Vec<Heard> {
        let said = self.listens("tree", json!({ "process": process }));
        said.as_array().unwrap().iter().enumerate().map(|(at, said)| Heard::of(at, said)).collect()
    }

    /// Waits until what `process` says of itself is as `done` wants it, and returns that.
    #[track_caller]
    pub fn until(&self, process: u64, what: &str, done: impl Fn(&[Heard]) -> bool) -> Vec<Heard> {
        self.within(PATIENCE, process, what, done)
    }

    #[track_caller]
    pub fn within(&self, limit: Duration, process: u64, what: &str, done: impl Fn(&[Heard]) -> bool) -> Vec<Heard> {
        let deadline = Instant::now() + limit;
        loop {
            let heard = self.hears(process);
            if done(&heard) {
                return heard;
            }
            if Instant::now() > deadline {
                panic!("{what} did not happen; a screen reader hears {:?}", spoken(&heard));
            }
            thread::sleep(Duration::from_millis(60));
        }
    }

    /// The element `key` of `process`, once it is there and can be used.
    #[track_caller]
    pub fn finds(&self, process: u64, key: &str) -> Heard {
        let is_it = |heard: &Heard| heard.key == key && heard.enabled;
        let heard = self.until(process, key, |heard| heard.iter().any(is_it));
        heard.into_iter().find(is_it).unwrap()
    }

    /// Presses the element `key` of `process` as a screen reader does.
    #[track_caller]
    pub fn presses(&self, process: u64, key: &str) {
        self.press(&self.finds(process, key));
    }

    /// Presses what was `heard` last.
    #[track_caller]
    pub fn press(&self, heard: &Heard) {
        assert_eq!(self.listens("press", json!({ "at": heard.at })), json!(true), "{} is pressed", heard.key);
    }

    /// Has the element `key` of `process` take the keyboard, as a screen reader does.
    #[track_caller]
    pub fn reaches(&self, process: u64, key: &str) {
        let heard = self.finds(process, key);
        assert_eq!(self.listens("reach", json!({ "at": heard.at })), json!(true), "{key} takes the keyboard");
        self.until(process, key, |heard| heard.iter().any(|one| one.key == key && one.focused));
    }

    /// What `process` says has the keyboard.
    pub fn focused(&self, process: u64) -> Option<Heard> {
        let said = self.ask("focused", json!({ "process": process }));
        (!said.is_null()).then(|| Heard::of(0, &said))
    }

    /// Sends `process` a key, for its window `window` or for whichever has the keyboard.
    pub fn key(&self, process: u64, window: Option<i64>, (code, writes): (u16, &str), flags: u64) {
        let mut key = json!({ "process": process, "code": code, "characters": writes, "flags": flags });
        window.into_iter().for_each(|window| key["window"] = json!(window));
        self.does("key", key);
    }

    /// Types `text` for `process`, letter by letter, as [`Self::key`] does. Figures are typed with their own keys, so
    /// that an input method leaves them alone.
    pub fn types(&self, process: u64, window: Option<i64>, text: &str) {
        let mut typed = json!({ "process": process, "text": text });
        window.into_iter().for_each(|window| typed["window"] = json!(window));
        self.does("type", typed);
    }

    /// Keeps the clipboard of whoever works here until [`Self::gives_the_clipboard_back`], or says why that cannot be.
    /// With a name it is one of the test's own.
    pub fn keeps_the_clipboard(&self, board: Option<&str>) -> Result<(), String> {
        let mut keep = json!({ "does": "keep" });
        board.into_iter().for_each(|board| keep["board"] = json!(board));
        let said = self.ask("clipboard", keep);
        if said == json!("kept") { Ok(()) } else { Err(said.as_str().unwrap().to_owned()) }
    }

    pub fn copies_text(&self, text: &str) {
        self.does("clipboard", json!({ "does": "put", "type": "public.utf8-plain-text", "text": text }));
    }

    pub fn copies_picture(&self, png: &Path) {
        self.does("clipboard", json!({ "does": "put", "type": "public.png", "file": png }));
    }

    pub fn gives_the_clipboard_back(&self) {
        assert_eq!(self.ask("clipboard", json!({ "does": "give back" })), json!("whole"));
    }
}

impl Drop for Outside {
    fn drop(&mut self) {
        let program = self.program.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner);
        drop(program.1.take());
        let deadline = Instant::now() + Duration::from_secs(5);
        while program.0.try_wait().is_ok_and(|ended| ended.is_none()) {
            if Instant::now() > deadline {
                program.0.kill().ok();
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

/// What was heard, short enough for a message.
fn spoken(heard: &[Heard]) -> Vec<String> {
    let is_said = |heard: &&Heard| !heard.name.is_empty() || !heard.value.is_empty() || !heard.key.is_empty();
    let short = |text: &str| text.chars().take(40).collect::<String>();
    let line =
        |heard: &Heard| format!("{} {} {:?} {:?}", heard.role, heard.key, short(&heard.name), short(&heard.value));
    heard.iter().filter(is_said).map(line).collect()
}
