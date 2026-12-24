//! A test of real windows needs the main thread of a process, so it runs without the test harness and is
//! its own supervisor: it starts itself once more with a home of its own, which is all the system's web
//! view knows of the disk, ends that run if it hangs and removes the home afterwards.

use std::path::PathBuf;
use std::process::{Command, exit};
use std::thread;
use std::time::{Duration, Instant};

const HOME: &str = "CODEPUPPY_WEB_VIEW_TEST_HOME";
/// Longer than any run that does not hang.
const PATIENCE: Duration = Duration::from_secs(150);

/// The cases among `names` this run was asked for, and its home. The supervisor never returns from here,
/// nor does a run that was asked for none of them or only for their names.
pub fn begin(names: &[&'static str]) -> (Vec<&'static str>, PathBuf) {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let filters: Vec<&String> = words.iter().filter(|word| !word.starts_with('-')).collect();
    let is_chosen = |name: &str| filters.is_empty() || filters.iter().any(|filter| name.contains(filter.as_str()));
    let chosen: Vec<&'static str> = names.iter().copied().filter(|name| is_chosen(name)).collect();
    if words.iter().any(|word| word == "--list") {
        chosen.iter().for_each(|name| println!("{name}: test"));
        exit(0);
    }
    if chosen.is_empty() {
        exit(0);
    }
    match std::env::var_os(HOME) {
        Some(home) => (chosen, PathBuf::from(home)),
        None => exit(supervise(&words)),
    }
}

fn supervise(words: &[String]) -> i32 {
    let home = std::env::temp_dir().join(format!("codepuppy-web-views-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    let mut run = Command::new(std::env::current_exe().unwrap());
    let mut run = run.args(words).envs([(HOME, &home), ("CFFIXED_USER_HOME", &home)]).spawn().unwrap();
    let until = Instant::now() + PATIENCE;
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
            println!("test {name} ... {} ({} ms)", if passed { "ok" } else { "FAILED" }, started.elapsed().as_millis());
            if !passed {
                exit(101);
            }
        }
        exit(0);
    });
}
