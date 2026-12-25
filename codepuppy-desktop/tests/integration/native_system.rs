//! What the system says to an application, asked by one with an identifier of its own: this program, or a
//! script, in a bundle in a folder of its own. Nothing here comes before the windows of whoever sits at this
//! computer.
//!
//! An application that is turned on at login is announced on the screen and listed in the settings of the
//! system. That round runs only when it is asked for by name with `CODEPUPPY_LOGIN_ITEM_CHECK=1`.
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::system::SystemFailure;
use codepuppy_platform::system::files::{Handed, SystemFiles, SystemFilesPort};
use codepuppy_ui::system::{KeptAwake, LoginItemPort, LoginItemState, SystemLoginItem};

const ROLE: &str = "CODEPUPPY_SYSTEM_CHECK_ROLE";
const ON_THIS_SCREEN: &str = "CODEPUPPY_LOGIN_ITEM_CHECK";
const PATIENCE: Duration = Duration::from_secs(20);

/// A folder with a bundle the system hears of; it forgets it afterwards.
struct Bundle {
    root: PathBuf,
    app: PathBuf,
}

impl Bundle {
    fn new(name: &str) -> Self {
        // The system finds no application in the folder for temporary files.
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("system-{name}-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        Self { app: root.join("Check.app"), root }
    }

    /// This program as an application that may do what `role` names.
    fn holds_this_program(&self, identifier: &str) -> PathBuf {
        let program = self.app.join("Contents/MacOS/Check");
        fs::create_dir_all(program.parent().unwrap()).unwrap();
        fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        let entry = |key: &str, value: &str| format!("<key>{key}</key><string>{value}</string>");
        let entries = [
            entry("CFBundleIdentifier", identifier),
            entry("CFBundleExecutable", "Check"),
            entry("CFBundlePackageType", "APPL"),
            entry("CFBundleName", "CodePuppy Check"),
            String::from("<key>LSBackgroundOnly</key><true/>"),
        ];
        let plist = format!("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict>{}</dict></plist>", entries.concat());
        fs::write(self.app.join("Contents/Info.plist"), plist).unwrap();
        self.sign();
        program
    }

    fn sign(&self) {
        tool("/usr/bin/codesign", &["--force", "--sign", "-"], &[&self.app]);
    }

    fn register(&self, flag: &str) {
        const REGISTER: &str =
            "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";
        Command::new(REGISTER).arg(flag).arg(&self.app).output().unwrap();
    }
}

impl Drop for Bundle {
    fn drop(&mut self) {
        self.register("-u");
        fs::remove_dir_all(&self.root).ok();
    }
}

fn tool(program: &str, words: &[&str], paths: &[&Path]) {
    let done = Command::new(program).args(words).args(paths).output().unwrap();
    assert!(done.status.success(), "{program}: {}", String::from_utf8_lossy(&done.stderr));
}

/// What this program says as an application in the role `role`, which it passes.
fn said_as_an_application(program: &Path, role: &str) -> String {
    let words = ["the_part_of_the_application", "--exact", "--nocapture"];
    let said = Command::new(program).args(words).env(ROLE, role).output().unwrap();
    let text = String::from_utf8_lossy(&said.stdout).into_owned() + &String::from_utf8_lossy(&said.stderr);
    assert!(said.status.success(), "{text}");
    text
}

#[test]
fn the_part_of_the_application() {
    let Ok(role) = std::env::var(ROLE) else { return };
    let item = SystemLoginItem;
    if role == "turn" {
        // All of it before anything is looked at: whatever that finds, it is turned off again.
        let [before, on, while_on, off, after] =
            [item.state(), item.turn(true), item.state(), item.turn(false), item.state()];
        println!("{role}: {before:?}, {on:?}, {while_on:?}, {off:?}, {after:?}");
        assert!(matches!(on, Ok(LoginItemState::On | LoginItemState::WaitsForApproval)), "{on:?}");
        assert_eq!((before, while_on, off, after), (Ok(LoginItemState::Off), on, Ok(LoginItemState::Off), before));
    } else {
        assert_eq!(item.state(), Ok(LoginItemState::Off));
        println!("{role}: off");
    }
}

#[test]
fn an_application_is_not_started_at_login_before_it_is_turned_on() {
    let bundle = Bundle::new("login");
    let program = bundle.holds_this_program("com.tide.codepuppy.adapter-check.login");
    let said = said_as_an_application(&program, "read");
    assert!(said.contains("read: off"), "{said}");
    // This program itself lies in no bundle, so the system has nothing to start.
    assert_eq!(SystemLoginItem.turn(true), Err(SystemFailure::Unsupported));
    assert_eq!(SystemLoginItem.state(), Ok(LoginItemState::Off));
}

/// The system tells the user of it, so it runs only where somebody asked for that.
#[test]
fn an_application_is_turned_on_and_off_again() {
    if std::env::var_os(ON_THIS_SCREEN).is_none() {
        return;
    }
    let bundle = Bundle::new("turned");
    let program = bundle.holds_this_program("com.tide.codepuppy.adapter-check.turned");
    let said = said_as_an_application(&program, "turn");
    assert!(said.contains("turn: "), "it took its part: {said}");
}

#[test]
fn the_computer_stays_awake_as_long_as_work_runs() {
    let why = format!("CodePuppy check {}", std::process::id());
    let is_held = || {
        let held = Command::new("/usr/bin/pmset").args(["-g", "assertions"]).output().unwrap();
        let held = String::from_utf8_lossy(&held.stdout).into_owned();
        let mut lines = held.lines().filter(|line| line.contains(&why));
        lines.next().map(|line| line.contains("PreventUserIdleSystemSleep"))
    };
    assert_eq!(is_held(), None);
    let work = KeptAwake::hold(&why).unwrap();
    let more = KeptAwake::hold(&why).unwrap();
    assert_eq!(is_held(), Some(true), "the computer, not its screen");
    drop(work);
    assert_eq!(is_held(), Some(true), "other work still runs");
    drop(more);
    assert_eq!(is_held(), None);
}

/// The application writes down what it is asked to open.
#[test]
fn a_file_is_opened_with_the_application_that_was_chosen() {
    // Of this run alone: a copy that lies about from another one would be asked instead.
    let identifier = format!("com.tide.codepuppy.adapter-check.opens.{}", std::process::id());
    let bundle = Bundle::new("opens");
    let opened = bundle.root.join("opened");
    let script = format!(
        "on open these\ndo shell script \"printf '%s' \" & quoted form of POSIX path of (item 1 of these) & \
         \" > \" & quoted form of \"{}\"\nend open",
        opened.display()
    );
    let source = bundle.root.join("open.applescript");
    fs::write(&source, script).unwrap();
    tool("/usr/bin/osacompile", &["-o"], &[&bundle.app, &source]);
    let plist = bundle.app.join("Contents/Info.plist");
    tool("/usr/bin/plutil", &["-replace", "CFBundleIdentifier", "-string", &identifier], &[&plist]);
    tool("/usr/bin/plutil", &["-replace", "LSBackgroundOnly", "-bool", "YES"], &[&plist]);
    // Else the system would offer it for every file.
    tool("/usr/bin/plutil", &["-remove", "CFBundleDocumentTypes"], &[&plist]);
    bundle.sign();
    bundle.register("-f");

    let file = bundle.root.join("报告 1.txt");
    fs::write(&file, "x").unwrap();
    SystemFiles::default().open(Handed::Own(&file), Some(&identifier)).unwrap();
    let until = Instant::now() + PATIENCE;
    while !opened.exists() && Instant::now() < until {
        thread::sleep(Duration::from_millis(50));
    }
    thread::sleep(Duration::from_millis(100));
    let there = fs::canonicalize(&file).unwrap();
    assert_eq!(fs::canonicalize(fs::read_to_string(&opened).unwrap()).unwrap(), there);
}
