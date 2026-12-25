//! A small application of its own bundle in a folder of the test, which macOS starts as it starts those of the
//! user: outside everything the test started. Its program is `listening-app.c`, compiled for the run.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const PROGRAM: &str = include_str!("listening-app.c");
/// An application nobody opened before is looked at by the system first.
const OPENS_WITHIN: Duration = Duration::from_secs(30);

/// A folder, short enough for sockets, with the program. Everything it started ends with it.
pub struct LocalApps {
    pub folder: PathBuf,
    program: PathBuf,
    started: Mutex<Vec<u32>>,
}

/// One that runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Opened {
    pub process: u32,
    /// 0 for one that listens nowhere.
    pub port: u16,
}

impl LocalApps {
    pub fn new(name: &str) -> Self {
        Self::under(&std::env::temp_dir(), name)
    }

    /// The same below `place`: what the commands of an engine may write counts as no application.
    pub fn under(place: &Path, name: &str) -> Self {
        let folder = place.join(format!("cp-app-{name}-{}", std::process::id()));
        fs::remove_dir_all(&folder).ok();
        fs::create_dir_all(&folder).unwrap();
        let folder = fs::canonicalize(folder).unwrap();
        let (source, program) = (folder.join("app.c"), folder.join("app"));
        fs::write(&source, PROGRAM).unwrap();
        let made = Command::new("/usr/bin/cc").arg("-o").args([&program, &source]).output().unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        Self { folder, program, started: Mutex::default() }
    }

    /// No other application of this computer has it.
    pub fn identifier(name: &str) -> String {
        format!("app.codepuppy.test.{name}{}", std::process::id())
    }

    /// The bundle of an application below `folder`.
    pub fn bundle(&self, folder: &str, file: &str, identifier: &str) -> PathBuf {
        let bundle = self.folder.join(folder).join(format!("{file}.app"));
        let programs = bundle.join("Contents/MacOS");
        fs::create_dir_all(&programs).unwrap();
        fs::copy(&self.program, programs.join("app")).unwrap();
        let entry = |key: &str, value: &str| format!("<key>{key}</key><string>{value}</string>");
        let entries = [
            entry("CFBundleIdentifier", identifier),
            entry("CFBundleName", file),
            entry("CFBundleExecutable", "app"),
            entry("CFBundlePackageType", "APPL"),
            String::from("<key>LSBackgroundOnly</key><true/>"),
        ];
        let plist = format!("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict>{}</dict></plist>", entries.concat());
        fs::write(bundle.join("Contents/Info.plist"), plist).unwrap();
        bundle
    }

    fn told(&self, report: &Path) -> Opened {
        let until = Instant::now() + OPENS_WITHIN;
        loop {
            if let Ok(said) = fs::read_to_string(report) {
                let mut said = said.split_whitespace();
                let process = said.next().unwrap().parse().unwrap();
                self.started.lock().unwrap().push(process);
                return Opened { process, port: said.next().unwrap().parse().unwrap() };
            }
            assert!(Instant::now() < until, "nothing at {}", report.display());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Its files, by a name of this start.
    pub fn socket(&self, name: &str) -> PathBuf {
        self.folder.join(format!("{name}.sock"))
    }

    /// Opens `bundle` as the user does. `port` is the third word of the program.
    pub fn open(&self, bundle: &Path, name: &str, port: &str) -> Opened {
        let report = self.folder.join(format!("{name}.report"));
        fs::remove_file(&report).ok();
        let mut opens = Command::new("/usr/bin/open");
        opens.args(["-n", "-g", "-a"]).arg(bundle).arg("--args").arg(&report).arg(self.socket(name)).arg(port);
        assert!(opens.status().unwrap().success());
        self.told(&report)
    }

    /// Runs the program of `bundle` as a command does.
    pub fn run(&self, bundle: &Path, name: &str, port: &str) -> (Child, Opened) {
        let report = self.folder.join(format!("{name}.report"));
        fs::remove_file(&report).ok();
        let mut runs = Command::new(bundle.join("Contents/MacOS/app"));
        runs.arg(&report).arg(self.socket(name)).arg(port).stdin(Stdio::null());
        let child = runs.spawn().unwrap();
        (child, self.told(&report))
    }

    /// Ends one and waits until it is gone.
    pub fn quit(&self, opened: Opened) {
        let id = opened.process.to_string();
        Command::new("/bin/kill").args(["-9", &id]).status().unwrap();
        let runs = || Command::new("/bin/kill").args(["-0", &id]).stderr(Stdio::null()).status().unwrap().success();
        let until = Instant::now() + OPENS_WITHIN;
        while runs() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        self.started.lock().unwrap().retain(|started| *started != opened.process);
    }
}

impl Drop for LocalApps {
    fn drop(&mut self) {
        for id in self.started.lock().unwrap().drain(..) {
            Command::new("/bin/kill").args(["-9", &id.to_string()]).stderr(Stdio::null()).status().ok();
        }
        fs::remove_dir_all(&self.folder).ok();
    }
}
