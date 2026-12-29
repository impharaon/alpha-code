//! Scenario (AC-20 `candidate-journey`, AC-02 `native-launch`, AC-21 `packaged-install`): the packaged application itself
//! in an ordinary window, opened by the system as the Finder opens it and used from outside. A user signs in, chooses a
//! model, sends a message, lets a command through, stops an answer, quits and opens the application again.
//!
//! What acts on it is another program ([`outside`]): it presses through the accessibility interface of the system and
//! sends keys to that one process. What the page says is heard there as well. The application has nothing in it for this
//! test, so three things are around it:
//!
//! * It is a copy with an identifier of the test that says to open no links of the system: the installed application
//!   stays the one of `codepuppy://`. Its home, its data and its keychain are made for the run, and that the system takes
//!   these for the ones of the user is looked at before it is opened ([`Copy::is_apart`]).
//! * `window-driver.m` is in it. That starts nothing in the browser and says which page was wanted, lets no other
//!   computer be asked, and leaves the fence of the engine the port of the test, where [`Gateway`] stands for the
//!   platform. It also hands over texts as an input method does, and says what the window presented, for the pictures.
//! * The services are ports of this computer, which the application is told as an operator tells it, by the environment.
//!
//! With `CODEPUPPY_WINDOW_UNSEEN` the copy has no place in the Dock and its window is behind all others. No step passes
//! that way.
#![cfg_attr(not(target_os = "macos"), allow(dead_code, unused_imports))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/candidate.rs"]
mod candidate;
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

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::process::{Command, exit};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use candidate::{CANDIDATE_APP, ENGINE_PATIENCE, Gateway, tools_of};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_desktop::Surface;
use codepuppy_desktop::bindings::sidebar::NEW_CHAT_KEY;
use codepuppy_platform::{HostTarget, host_target};
use codepuppy_ui::approval_part_key;
use entrypoints::Platform;
use feature_account::guide::{GO_ON, GUIDE, SIGN_IN};
use feature_conversation::{APPROVAL, COMPOSER, MODEL_BUTTON, SEND, STOP, TIER_BUTTON, TIERS};
use outside::{Heard, LETTER_Q, Outside};
use screen::{COMMAND_KEY, Picture, RETURN, Screen, is_unseen};
use serde_json::{Value, json};
use support::command_lines;

/// The steps, in the order they are taken: each needs the ones before it.
const FRESH: &str = "fresh_process";
const TREE: &str = "process_tree";
const LOGIN: &str = "login";
const CHOOSE: &str = "choose";
const SENT: &str = "send";
const APPROVED: &str = "approve";
const INTERRUPTED: &str = "interrupt";
const QUITS: &str = "quit";
const RESTORED: &str = "restore";
const ONCE: &str = "once";
const OFFLINE: &str = "offline_relaunch";
const STEPS: [&str; 11] = [FRESH, TREE, LOGIN, CHOOSE, SENT, APPROVED, INTERRUPTED, QUITS, RESTORED, ONCE, OFFLINE];
/// What the supervisor knows of the whole.
const WALK: [&str; 1] = ["the_packaged_application_is_used_from_outside"];

const IDENTIFIER: &str = "com.tide.codepuppy.on-screen-check.walk";
const STANDS_IN: &str = "CODEPUPPY_WINDOW_STANDS_IN";
const FLASH: &str = "DeepSeek V4 Flash";
const SUBJECT: &str = "acct_walk";
const ASKED: &str = "这个窗口是从访达打开的吗";
const ANSWER: &str = "是的，它由系统打开，并且从外面操作。";
const STOPPED: &str = "把这件事说得很长很长";
const BEGUN: &str = "这句话只说了一半";
const AFTER: &str = "24681357";
const STILL: &str = "记得，前面的话都在。";
const PATIENCE: Duration = Duration::from_secs(30);
/// For all steps together.
const LIMIT: Duration = Duration::from_secs(300);

fn main() {
    if host_target() != HostTarget::MacOs {
        return;
    }
    if !is_unseen() && supervised::is_screen_locked() {
        STEPS.iter().for_each(|step| println!("test {step} ... ignored, the screen is locked and shows no window"));
        return;
    }
    let (_, home) = supervised::begin_each_within(LIMIT, &WALK, |_, _| Command::new(std::env::current_exe().unwrap()));
    let home = home.canonicalize().unwrap();
    let outside = Outside::start(&home);
    if let Some(lacks) = outside.lacks() {
        STEPS.iter().for_each(|step| println!("test {step} ... ignored, {lacks}"));
        return;
    }
    let taken = Cell::new(0);
    let copy = RefCell::new(None);
    let walks = std::panic::AssertUnwindSafe(|| {
        walk(&home, &outside, &copy, &|step| {
            assert_eq!(STEPS[taken.get()], step);
            taken.set(taken.get() + 1);
            println!("test {step} ... {}", screen::verdict());
        })
    });
    let passed = std::panic::catch_unwind(walks).is_ok();
    if let Some(copy) = copy.take() {
        copy.goes();
    }
    for (at, step) in STEPS.iter().enumerate().skip(taken.get()) {
        println!("test {step} ... {}", if at == taken.get() { "FAILED" } else { "not reached" });
    }
    exit(if passed { 0 } else { 101 });
}

/// What `program` prints, once it ended well.
#[track_caller]
fn said(program: &str, words: &[&str]) -> String {
    is_said(Command::new(program).args(words))
}

/// Has the system open what `words` say. A program it opens has the variables of whoever asks beside its own, so these
/// name the same home.
#[track_caller]
fn has_opened(home: &Path, words: &[&str]) {
    is_said(supervised::home::live_in(Command::new("/usr/bin/open").args(words), home));
}

#[track_caller]
fn is_said(command: &mut Command) -> String {
    let said = command.output().unwrap();
    assert!(said.status.success(), "{command:?}: {}", String::from_utf8_lossy(&said.stderr));
    String::from_utf8(said.stdout).unwrap().trim().to_owned()
}

#[track_caller]
fn wait<T>(what: &str, limit: Duration, mut look: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(Instant::now() < deadline, "{what} did not happen");
        thread::sleep(Duration::from_millis(30));
    }
}

// ── the copy ────────────────────────────────────────────────────────────────────────────────

/// The application the run opens: a copy of the candidate in a home of the run.
struct Copy {
    app: PathBuf,
    home: PathBuf,
    data: PathBuf,
    keychain: PathBuf,
}

impl Copy {
    /// Copies the candidate, and has the copy started with `told` around it by whoever opens it.
    fn of(home: &Path, told: &[(&str, String)]) -> Self {
        let given =
            PathBuf::from(std::env::var_os(CANDIDATE_APP).expect("CODEPUPPY_CANDIDATE_APP names the application"));
        let copy = Self {
            app: home.join("Code Puppy Check.app"),
            home: home.to_path_buf(),
            data: home.join("data"),
            keychain: home.join("Library/Keychains/login.keychain-db"),
        };
        // The same blocks on the disk, until one of the two is changed.
        said("/bin/cp", &["-cR", given.to_str().unwrap(), copy.app.to_str().unwrap()]);
        copy.is_told(&copy.app, told);
        copy.has_a_keychain();
        copy
    }

    /// Makes `app` one of the test, and has the system start it with the variables `told`.
    fn is_told(&self, app: &Path, told: &[(&str, String)]) {
        let list = app.join("Contents/Info.plist");
        let list = list.to_str().unwrap();
        let has = |key: &str| {
            Command::new("/usr/bin/plutil").args(["-extract", key, "raw", list]).output().unwrap().status.success()
        };
        said("/usr/bin/plutil", &["-replace", "CFBundleIdentifier", "-string", IDENTIFIER, list]);
        if has("CFBundleURLTypes") {
            said("/usr/bin/plutil", &["-remove", "CFBundleURLTypes", list]);
        }
        let mut around: serde_json::Map<String, Value> =
            told.iter().map(|(name, value)| ((*name).to_owned(), json!(value))).collect();
        for (name, value) in screen::driver_at(&self.home, "walk") {
            around.insert(name.to_owned(), json!(value));
        }
        for name in ["HOME", "CFFIXED_USER_HOME"] {
            around.insert(name.to_owned(), json!(self.home));
        }
        around.insert(String::from("TMPDIR"), json!(self.home.join("tmp")));
        std::fs::create_dir_all(self.home.join("tmp")).unwrap();
        if is_unseen() {
            around.insert(String::from("CODEPUPPY_WINDOW_UNSEEN"), json!("1"));
            around.insert(String::from("RUNE_OPEN_INACTIVE"), json!("1"));
            said("/usr/bin/plutil", &["-replace", "LSUIElement", "-bool", "YES", list]);
        }
        said("/usr/bin/plutil", &["-replace", "LSEnvironment", "-json", &Value::Object(around).to_string(), list]);
        said("/usr/bin/codesign", &["--force", "--sign", "-", app.to_str().unwrap()]);
    }

    fn security(&self, words: &[&str]) -> String {
        let mut asks = Command::new("/usr/bin/security");
        let said = supervised::home::live_in(asks.env_clear(), &self.home).args(words).output().unwrap();
        assert!(said.status.success(), "security {}: {}", words[0], String::from_utf8_lossy(&said.stderr));
        String::from_utf8(said.stdout).unwrap()
    }

    /// Whether every keychain `security` names is that of this home, or of the system, which it only reads.
    fn is_own(&self, list: &str) -> bool {
        let mut names = list.lines().map(|line| line.trim().trim_matches('"'));
        names.all(|name| Path::new(name) == self.keychain || name.starts_with("/Library/Keychains/"))
    }

    /// The keychain of the user of this home, which never locks by itself: nobody is asked for its password. Nothing is
    /// written before `security` has shown that it goes by the home it is told, and knows no keychain of anybody else.
    fn has_a_keychain(&self) {
        std::fs::create_dir_all(self.keychain.parent().unwrap()).unwrap();
        std::fs::create_dir_all(self.home.join("Library/Preferences")).unwrap();
        let known = self.security(&["list-keychains"]);
        assert!(self.is_own(&known), "a keychain is in reach: {known}");
        let path = self.keychain.to_str().unwrap();
        let mut random = [0_u8; 24];
        codepuppy_platform::SecretSource::fill(&codepuppy_platform::OsSecretSource, &mut random).unwrap();
        let password: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        self.security(&["create-keychain", "-p", &password, path]);
        self.security(&["set-keychain-settings", path]);
        self.security(&["list-keychains", "-d", "user", "-s", path]);
        self.security(&["default-keychain", "-d", "user", "-s", path]);
    }

    /// Whatever the application will ask the system for is that of the run. A program with nothing in it but this
    /// question is opened the same way first: without the driver, or with another home, the application is not opened.
    fn is_apart(&self, told: &[(&str, String)]) {
        for list in ["default-keychain", "list-keychains"] {
            let of_home = self.security(&[list]);
            assert!(self.is_own(&of_home) && of_home.contains(self.keychain.to_str().unwrap()), "{list}: {of_home}");
        }
        let probe = self.home.join("Probe.app");
        let (source, tells) = (self.home.join("probe.c"), self.home.join("probe.txt"));
        std::fs::write(&source, PROBE).unwrap();
        let program = screen::bundle(&probe, Path::new("/usr/bin/true"), IDENTIFIER, "");
        let (source, program) = (source.to_str().unwrap(), program.to_str().unwrap());
        said("/usr/bin/clang", &["-o", program, source]);
        self.is_told(&probe, told);
        let asks = ["--args", tells.to_str().unwrap(), "HOME", "CFFIXED_USER_HOME"];
        has_opened(&self.home, &[&["-n", "-g", "-W", probe.to_str().unwrap()][..], &asks].concat());
        registers("-u", &probe);
        let tells = std::fs::read_to_string(&tells).unwrap();
        let [home, fixed, driver] = tells.lines().collect::<Vec<_>>().try_into().unwrap();
        let is_home = |told: &str| Path::new(told).canonicalize().is_ok_and(|told| told == self.home);
        assert!(is_home(home) && is_home(fixed) && driver == "in place", "the application would not be apart: {tells}");
    }

    /// Opens the application, as a double click does.
    fn opens(&self, outside: &Outside, more: &[&str]) -> Opened<'_> {
        let (app, data) = (self.app.to_str().unwrap(), self.data.to_str().unwrap());
        std::fs::remove_file(self.home.join("walk")).ok();
        let mut words = vec!["-n"];
        if is_unseen() {
            words.push("-g");
        }
        words.extend([app, "--args", "--data-root", data]);
        words.extend(more);
        has_opened(&self.home, &words);
        let screen = Screen::of_another(&self.home, "walk");
        let facts = screen.facts();
        assert_eq!((&facts["refuses"], &facts["guarded"]), (&json!(true), &json!(true)), "{facts}");
        let is_at =
            |fact: &str, place: &Path| Path::new(facts[fact].as_str().unwrap()).canonicalize().unwrap() == place;
        assert!(is_at("home", &self.home) && is_at("bundle", &self.app), "{facts}");
        assert_eq!(facts["identifier"], json!(IDENTIFIER));
        let process = facts["process"].as_u64().unwrap();
        let window = screen.first_window().number;
        if is_unseen() {
            screen.ask("focus", json!({ "window": window, "has": true }));
            if supervised::is_screen_locked() {
                let inside = screen.clone();
                outside.asks_inside(move |what, with| inside.ask(what, with));
            }
        }
        outside.until(process, "the page", |heard| heard.iter().any(|one| one.key == COMPOSER));
        Opened { copy: self, screen, process }
    }

    /// Everything of the run that is still there goes, whatever came of it.
    fn goes(&self) {
        let of_run = |line: &String| line.contains(self.home.to_str().unwrap());
        let own = std::process::id().to_string();
        for signal in ["-TERM", "-KILL"] {
            let left: Vec<String> = command_lines().into_iter().filter(of_run).collect();
            // The helper of this program lies in the same home and is to end by itself.
            let left = left.iter().filter(|line| !line.contains("/outside "));
            let left: Vec<&str> = left.filter_map(|line| line.split(' ').next()).filter(|id| **id != own).collect();
            if left.is_empty() {
                break;
            }
            Command::new("/bin/kill").arg(signal).args(&left).output().unwrap();
            thread::sleep(Duration::from_secs(1));
        }
        self.security(&["delete-keychain", self.keychain.to_str().unwrap()]);
        registers("-u", &self.app);
    }
}

/// Says what home the system gives a program it opens, and whether what keeps that apart is in it.
const PROBE: &str = r#"
#include <dlfcn.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
int main(int count, char **words) {
  FILE *tells = fopen(words[1], "w");
  Dl_info who = {0};
  dladdr(dlsym(RTLD_DEFAULT, "posix_spawn"), &who);
  const char *home = getenv(words[2]), *fixed = getenv(words[3]);
  fprintf(tells, "%s\n%s\n%s\n", home ? home : "", fixed ? fixed : "",
          who.dli_fname && strstr(who.dli_fname, "window-driver") ? "in place" : "not in place");
  return fclose(tells);
}
"#;

/// Has the system know the application at `app` (`-f`), or forget it (`-u`).
fn registers(flag: &str, app: &Path) {
    const REGISTER: &str =
        "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";
    Command::new(REGISTER).arg(flag).arg(app).output().unwrap();
}

/// The application that runs.
struct Opened<'a> {
    copy: &'a Copy,
    screen: Screen,
    process: u64,
}

impl Opened<'_> {
    /// Its processes, itself first, each with the one it was started by and the program it is.
    fn family(&self) -> Vec<(u64, u64, String)> {
        let all = said("/bin/ps", &["-axww", "-o", "pid=,ppid=,comm="]);
        let one = |line: &str| {
            let (process, rest) = line.trim().split_once(' ')?;
            let (parent, program) = rest.trim().split_once(' ')?;
            Some((process.parse().ok()?, parent.parse().ok()?, program.trim().to_owned()))
        };
        let all: Vec<(u64, u64, String)> = all.lines().filter_map(one).collect();
        let mut family: Vec<_> = all.iter().filter(|(process, ..)| *process == self.process).cloned().collect();
        let mut at = 0;
        while let Some(&(parent, ..)) = family.get(at) {
            family.extend(all.iter().filter(|(_, of, _)| *of == parent).cloned());
            at += 1;
        }
        family
    }

    fn engines(&self) -> Vec<(u64, u64, String)> {
        let inside = |program: &str| Path::new(program).starts_with(&self.copy.app);
        self.family().into_iter().skip(1).filter(|(.., program)| inside(program)).collect()
    }

    /// The user leaves it with the keys of the menu. The system gives those to the application in front alone, so behind
    /// the others it is handed them from within.
    fn is_left(&self, outside: &Outside) {
        let (code, writes) = LETTER_Q;
        if is_unseen() {
            let window = self.screen.first_window().number;
            let keys = json!({ "window": window, "code": code, "characters": writes, "flags": COMMAND_KEY });
            self.screen.ask("key", keys);
        } else {
            outside.key(self.process, None, LETTER_Q, COMMAND_KEY);
        }
    }

    fn keep(&self, name: &str) {
        self.screen.stayed_back();
        Picture::at_rest(&self.screen, &self.screen.first_window()).keep(name);
    }

    /// The same while a turn goes on: marks turn in their places then.
    fn keep_at_work(&self, name: &str) {
        self.screen.stayed_back();
        Picture::of(&self.screen, &self.screen.first_window()).keep(name);
    }
}

// ── the walk ────────────────────────────────────────────────────────────────────────────────

fn has(heard: &[Heard], key: &str) -> bool {
    heard.iter().any(|one| one.key == key && one.enabled)
}

fn says(heard: &[Heard], text: &str) -> bool {
    heard.iter().any(|one| one.key != COMPOSER && one.says(text))
}

fn walk(home: &Path, outside: &Outside, kept: &RefCell<Option<Arc<Copy>>>, done: &dyn Fn(&'static str)) {
    screen::make_driver(home);
    let platform = Platform::start();
    let now = i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()).unwrap();
    platform.state().clock = Some(now);
    platform.state().signing_in = SUBJECT.to_owned();
    let gateway = Gateway::start(&platform);
    let told = [
        (STANDS_IN, gateway.port().to_string()),
        ("CODEPUPPY_WEB_URL", platform.url.clone()),
        ("CODEPUPPY_PLATFORM_URL", gateway.origin()),
        ("CODEPUPPY_ACCOUNT_URL", platform.url.clone()),
        ("CODEPUPPY_CLOUD_URL", platform.url.clone()),
    ];
    let copy = Arc::new(Copy::of(home, &told));
    *kept.borrow_mut() = Some(Arc::clone(&copy));
    copy.is_apart(&told);
    let front = outside.in_front();

    let first = copy.opens(outside, &[]);
    let process = first.process;
    first.keep("p-01-first-start");
    done(FRESH);

    // The system started it, and it has nothing of another application in it.
    let family = first.family();
    assert_eq!(family[0].1, 1, "the system opened it: {family:?}");
    assert_eq!(Path::new(&family[0].2), copy.app.join("Contents/MacOS/Code Puppy"));
    let is_known = |program: &str| ["/usr/bin/", "/bin/", "/usr/libexec/"].iter().any(|at| program.starts_with(at));
    let foreign: Vec<_> = family
        .iter()
        .filter(|(.., program)| !Path::new(program).starts_with(&copy.app) && !is_known(program))
        .collect();
    assert!(foreign.is_empty(), "it runs with {foreign:?}");
    done(TREE);

    // The guide of somebody who opens it for the first time leads there.
    outside.presses(process, SIGN_IN);
    let page = wait("the page of the sign-in", PATIENCE, || {
        first.screen.facts()["pages"].as_array().unwrap().last().and_then(Value::as_str).map(str::to_owned)
    });
    assert!(page.starts_with(&platform.url), "{page}");
    let state = page.split(['?', '&']).find_map(|part| part.strip_prefix("state=")).unwrap();
    // The browser hands the link to the application that runs, which the system does by opening it once more.
    let link = format!("codepuppy://auth/callback?state={state}&code=code-{SUBJECT}");
    has_opened(
        home,
        &["-n", "-g", copy.app.to_str().unwrap(), "--args", "--data-root", copy.data.to_str().unwrap(), &link],
    );
    outside.presses(process, GO_ON);
    outside.until(process, "the end of the guide", |heard| !heard.iter().any(|one| one.key == GUIDE));
    outside.presses(process, Surface::Settings.tab_key());
    outside.presses(process, Surface::Account.tab_key());
    outside.until(process, "the account", |heard| says(heard, "acct_walk@example.test"));
    first.keep("p-02-signed-in");
    done(LOGIN);

    outside.presses(process, Surface::Conversation.tab_key());
    chooses(outside, process);
    done(CHOOSE);

    gateway.says_next(ANSWER);
    writes(outside, &first, ASKED);
    outside.presses(process, SEND);
    outside.within(ENGINE_PATIENCE, process, "the answer", |heard| says(heard, ANSWER) && !has(heard, STOP));
    let engines = first.engines();
    assert!(!engines.is_empty(), "the engine is the one in the package: {:?}", first.family());
    first.keep("p-03-answered");
    done(SENT);

    // As it comes it asks for nothing that stays in the project. The user wants to be asked.
    outside.presses(process, TIER_BUTTON);
    let ask = PermissionTier::ALL.iter().position(|tier| *tier == PermissionTier::Ask).unwrap();
    outside.presses(process, &format!("{TIERS}#{ask}"));
    outside.until(process, "the mode that asks", |heard| !has(heard, &format!("{TIERS}#{ask}")));
    let file = home.join("code-puppy/walked.txt");
    let command = json!({ "command": format!("echo ran >> '{}'", file.display()), "description": "note that it ran" });
    writes(outside, &first, &tools_of(&[&[("shell", command)]]));
    outside.key(process, own_window(&first), RETURN, 0);
    let allow = approval_part_key(APPROVAL, "allow-once");
    outside.within(ENGINE_PATIENCE, process, "the question", |heard| has(heard, &allow));
    assert!(!file.exists(), "nothing runs before the user said so");
    first.keep_at_work("p-04-asked");
    outside.presses(process, &allow);
    outside.within(ENGINE_PATIENCE, process, "the end of the turn", |heard| says(heard, "done") && !has(heard, STOP));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "ran\n");
    done(APPROVED);

    let answer = gateway.holds_next();
    writes(outside, &first, STOPPED);
    outside.presses(process, SEND);
    outside.within(ENGINE_PATIENCE, process, "the turn", |heard| has(heard, STOP));
    answer.say(BEGUN);
    outside.until(process, "the first words", |heard| says(heard, BEGUN));
    outside.presses(process, STOP);
    outside.until(process, "the end of it", |heard| !has(heard, STOP));
    wait("the engine to hang up", PATIENCE, || answer.hung_up().then_some(()));
    first.keep("p-05-stopped");
    done(INTERRUPTED);

    let family = first.family();
    first.is_left(outside);
    let is_there =
        |process: u64| Command::new("/bin/kill").args(["-0", &process.to_string()]).output().unwrap().status.success();
    let deadline = Instant::now() + PATIENCE;
    loop {
        let left: Vec<_> = family.iter().filter(|(process, ..)| is_there(*process)).collect();
        if left.is_empty() {
            break;
        }
        assert!(Instant::now() < deadline, "after its end there are still {left:?}");
        thread::sleep(Duration::from_millis(30));
    }
    if !is_unseen() {
        wait("the keyboard with whoever had it", PATIENCE, || (outside.in_front() == front).then_some(()));
    }
    done(QUITS);

    let again = copy.opens(outside, &[]);
    assert_ne!(again.process, process);
    opens_the_chat(outside, again.process);
    outside.within(ENGINE_PATIENCE, again.process, "what was said", |heard| {
        [ASKED, ANSWER, BEGUN].iter().all(|text| says(heard, text))
    });
    again.keep("p-06-opened-again");
    // The sign-in and the model are those of before: it goes on without another word.
    gateway.says_next(STILL);
    writes(outside, &again, AFTER);
    outside.presses(again.process, SEND);
    outside.within(ENGINE_PATIENCE, again.process, "the next answer", |heard| says(heard, STILL) && !has(heard, STOP));
    done(RESTORED);

    let turns = gateway.turns();
    for text in [ASKED, STOPPED, AFTER] {
        let asked = turns.iter().filter(|turn| turn.turn_users().iter().any(|said| said.contains(text))).count();
        assert_eq!(asked, 1, "{text} was asked {asked} times");
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "ran\n", "the command ran once");
    done(ONCE);

    again.is_left(outside);
    wait("the end of it", PATIENCE, || (!is_there(again.process)).then_some(()));
    platform.state().offline = true;
    let offline = copy.opens(outside, &[]);
    opens_the_chat(outside, offline.process);
    outside.within(ENGINE_PATIENCE, offline.process, "what was said", |heard| {
        [ASKED, ANSWER, AFTER, STILL].iter().all(|text| says(heard, text))
    });
    offline.keep("p-07-without-a-network");
    offline.is_left(outside);
    wait("the end of it", PATIENCE, || (!is_there(offline.process)).then_some(()));
    done(OFFLINE);
}

/// Behind all others a window never has the keyboard of the computer, so a key names it.
fn own_window(opened: &Opened<'_>) -> Option<i64> {
    is_unseen().then(|| opened.screen.first_window().number)
}

/// Picks the model of the platform beside the field for messages.
fn chooses(outside: &Outside, process: u64) {
    outside.presses(process, MODEL_BUTTON);
    let is_it = |one: &Heard| one.says(FLASH) && one.key.contains('#');
    let heard = outside.within(ENGINE_PATIENCE, process, "the models", |heard| heard.iter().any(is_it));
    outside.press(heard.iter().find(|one| is_it(one)).unwrap());
    outside
        .until(process, "the chosen model", |heard| heard.iter().any(|one| one.key == MODEL_BUTTON && one.says(FLASH)));
}

/// Writes `text` into the field for messages of `opened`. Figures are typed from outside. Anything else the driver
/// hands over as an input method does, for letters that are typed would go to the one whoever works here has chosen.
fn writes(outside: &Outside, opened: &Opened<'_>, text: &str) {
    let process = opened.process;
    outside.reaches(process, COMPOSER);
    if text.bytes().all(|byte| byte.is_ascii_digit()) {
        outside.types(process, own_window(opened), text);
    } else {
        let window = opened.screen.first_window().number;
        opened.screen.ask("write", json!({ "window": window, "text": text }));
    }
    outside
        .until(process, "what was written", |heard| heard.iter().any(|one| one.key == COMPOSER && one.value == text));
}

/// Opens the chat that is first in the list.
fn opens_the_chat(outside: &Outside, process: u64) {
    let is_row = |one: &Heard| one.key.strip_prefix("app/chat/").is_some_and(|chat| !chat.contains(':'));
    let heard = outside.until(process, "the past chats", |heard| has(heard, NEW_CHAT_KEY) && heard.iter().any(is_row));
    outside.press(heard.iter().find(|one| is_row(one)).unwrap());
}
