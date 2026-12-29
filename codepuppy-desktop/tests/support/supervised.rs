//! A test of real windows needs the main thread of a process, so it runs without the test harness and is
//! its own supervisor: it starts itself once more with a home of its own, which is all the system's web
//! view knows of the disk, ends that run if it hangs and removes the home afterwards.
#![allow(dead_code)]

#[path = "driver.rs"]
pub mod driver;
#[path = "home.rs"]
pub mod home;

#[allow(unused_imports)]
pub use driver::{behind_the_others, is_unseen};
use std::path::{Path, PathBuf};
use std::process::{Command, exit};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const HOME: &str = "CODEPUPPY_WEB_VIEW_TEST_HOME";
/// Longer than any run that does not hang.
const PATIENCE: Duration = Duration::from_secs(150);

/// The cases among `names` this run was asked for, and its home. The supervisor never returns from here,
/// nor does a run that was asked for none of them or only for their names.
pub fn begin(names: &[&'static str]) -> (Vec<&'static str>, PathBuf) {
    begin_as(names, |_| Command::new(std::env::current_exe().unwrap()))
}

/// The same where `program` says how the run starts, with the home it gets.
pub fn begin_as(names: &[&'static str], program: impl Fn(&Path) -> Command) -> (Vec<&'static str>, PathBuf) {
    let (chosen, words) = chosen(names);
    match std::env::var_os(HOME) {
        Some(home) => (chosen, PathBuf::from(home)),
        None => exit(supervise(&words, PATIENCE, program)),
    }
}

/// The same for cases that each need a process of their own, one after the other. `program` says how a run
/// of the case it is given starts, with the home of that run.
pub fn begin_each(names: &[&'static str], program: impl Fn(&str, &Path) -> Command) -> (&'static str, PathBuf) {
    begin_each_within(PATIENCE, names, program)
}

/// The same for cases that take longer, each of them no longer than `limit`.
pub fn begin_each_within(
    limit: Duration,
    names: &[&'static str],
    program: impl Fn(&str, &Path) -> Command,
) -> (&'static str, PathBuf) {
    let (chosen, _) = chosen(names);
    if let Some(home) = std::env::var_os(HOME) {
        return (chosen[0], PathBuf::from(home));
    }
    let ended: Vec<i32> =
        chosen.iter().map(|name| supervise(&[(*name).to_owned()], limit, |home| program(name, home))).collect();
    exit(ended.into_iter().max().unwrap_or_default())
}

/// Whether the screen is locked: it shows no window then, and the system has none drawn.
pub fn is_screen_locked() -> bool {
    let console = Command::new("/usr/sbin/ioreg").args(["-n", "Root", "-d1"]).output().unwrap().stdout;
    String::from_utf8_lossy(&console).contains("\"IOConsoleLocked\" = Yes")
}

/// For cases that are about a window somebody can see: ends the run without having tried them while the
/// screen is locked, and says so of each of `names` it was asked for. Nothing counts them as passed.
pub fn skip_out_of_sight(names: &[&'static str]) {
    if !is_screen_locked() {
        return;
    }
    let (chosen, _) = chosen(names);
    chosen.iter().for_each(|name| println!("test {name} ... ignored, the screen is locked and shows no window"));
    println!("test result: 0 passed; {} ignored", chosen.len());
    exit(0);
}

/// Whether the case that runs has left out what only a screen shows.
static LEFT_OUT: AtomicBool = AtomicBool::new(false);

/// Whether the case that asks has to leave out what only a window on a screen shows: that is locked. The
/// case goes on with the rest and does not count as passed.
pub fn is_out_of_sight() -> bool {
    let locked = is_screen_locked();
    LEFT_OUT.fetch_or(locked, Ordering::Relaxed);
    locked
}

/// The cases of `names` the words of the command line ask for, and those words. A run that would try none
/// of them says so and fails: nobody may take it for one that passed.
fn chosen(names: &[&'static str]) -> (Vec<&'static str>, Vec<String>) {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let (mut filters, mut rest) = (Vec::new(), words.iter());
    while let Some(word) = rest.next() {
        if word == "--test-threads" || word.starts_with("-NS") {
            // How many: here it is always one after the other. Or what the system reads for the run.
            rest.next();
        } else if !word.starts_with('-') {
            filters.push(word);
        }
    }
    let is_chosen = |name: &str| filters.is_empty() || filters.iter().any(|filter| name.contains(filter.as_str()));
    let chosen: Vec<&'static str> = names.iter().copied().filter(|name| is_chosen(name)).collect();
    if words.iter().any(|word| word == "--list") {
        chosen.iter().for_each(|name| println!("{name}: test"));
        exit(0);
    }
    if chosen.is_empty() {
        eprintln!("no case is named like {filters:?}; there are {names:?}");
        exit(2);
    }
    (chosen, words)
}

/// Has `run` start in `home`, which is all the system's web view knows of the disk.
pub fn at_home<'a>(run: &'a mut Command, home: &Path) -> &'a mut Command {
    home::live_in(run.env(HOME, home), home)
}

fn supervise(words: &[String], limit: Duration, program: impl Fn(&Path) -> Command) -> i32 {
    static RUNS: AtomicU32 = AtomicU32::new(0);
    let run = RUNS.fetch_add(1, Ordering::Relaxed);
    let home = std::env::temp_dir().join(format!("codepuppy-web-views-{}-{run}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    let mut run = program(&home);
    let mut run = at_home(run.args(words), &home).spawn().unwrap();
    let until = Instant::now() + limit;
    let ended = loop {
        match run.try_wait().unwrap() {
            Some(status) => break status.code().unwrap_or(101),
            None if Instant::now() > until => {
                eprintln!("the run did not end");
                run.kill().ok();
                run.wait().ok();
                break 101;
            }
            None => thread::sleep(Duration::from_millis(20)),
        }
    };
    std::fs::remove_dir_all(&home).ok();
    ended
}

pub type Work = Box<dyn FnOnce() + Send>;

/// Runs each case beside the main thread, one after the other, and ends the process with how they went.
pub fn run_beside(cases: Vec<(&'static str, Work)>) {
    thread::spawn(move || {
        for (name, case) in cases {
            let started = Instant::now();
            let passed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(case)).is_ok();
            let verdict = match (passed, LEFT_OUT.swap(false, Ordering::Relaxed)) {
                (false, _) => "FAILED",
                (true, false) => "ok",
                (true, true) => "ignored, without a fault but for what only a screen shows, and that is locked",
            };
            println!("test {name} ... {verdict} ({} ms)", started.elapsed().as_millis());
            if !passed {
                exit(101);
            }
        }
        exit(0);
    });
}
