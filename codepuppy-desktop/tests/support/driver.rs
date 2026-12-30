//! `window-driver.m`, compiled for a run and loaded into the program under test.
//!
//! It is the hands and the eyes of `screen.rs`, and what keeps every window of a program out of sight
//! ([`behind_the_others`]).
#![allow(dead_code)]

#[cfg(target_os = "macos")]
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const DRIVER: &str = include_str!("window-driver.m");
const LIBRARY: &str = "window-driver.dylib";
/// Set, the windows stay behind all others, also behind the picture of the desktop, and are drawn there, also while the
/// screen is locked. That is enough to use them and to look at what they present. It shows nothing about a window on a
/// screen, so no case that is about one passes that way.
const UNSEEN: &str = "CODEPUPPY_WINDOW_UNSEEN";
/// Set by whoever wants the windows of [`behind_the_others`] on the screen, to be seen there.
const ON_SCREEN: &str = "CODEPUPPY_WINDOW_ON_SCREEN";
/// The process the driver keeps out of sight; it says so itself.
const IS_BEHIND: &str = "CODEPUPPY_WINDOW_IS_BEHIND";
/// The process that started itself once more to get the driver.
const GOES_BEHIND: &str = "CODEPUPPY_WINDOW_GOES_BEHIND";
/// Where the driver listens.
pub const SOCKET: &str = "CODEPUPPY_WINDOW_DRIVER";

/// Makes the driver in `home`.
pub fn make_driver(home: &Path) {
    let source = home.join("window-driver.m");
    std::fs::write(&source, DRIVER).unwrap();
    let made = Command::new("/usr/bin/clang")
        .args(["-dynamiclib", "-fobjc-arc", "-O1", "-Wall", "-Werror"])
        .args(["-framework", "AppKit", "-framework", "ApplicationServices", "-framework", "Security"])
        .args(["-framework", "Metal", "-framework", "QuartzCore", "-framework", "CoreAudio"])
        .args(["-framework", "UserNotifications", "-o"])
        .args([&home.join(LIBRARY), &source])
        .output()
        .unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
}

/// The variables that put the driver of `home` into a program and have it listen at `socket` there.
pub fn driver_at(home: &Path, socket: &str) -> [(&'static str, PathBuf); 2] {
    [("DYLD_INSERT_LIBRARIES", home.join(LIBRARY)), (SOCKET, home.join(socket))]
}

/// Whether nobody is to see the windows of this run.
pub fn is_unseen() -> bool {
    std::env::var_os(UNSEEN).is_some()
}

/// For a program anybody runs at any time, while somebody works on this computer as well: none of its windows is ever
/// to be seen, unless the run was asked to show them. To be called before anything else is done; `folder` gets the
/// driver. The process stays the same one and begins once more, with the driver in it.
#[cfg(target_os = "macos")]
pub fn behind_the_others(folder: &Path) {
    let this = std::process::id().to_string();
    let is_this = |name: &str| std::env::var(name).is_ok_and(|process| process == this);
    if std::env::var_os(ON_SCREEN).is_some() || is_this(IS_BEHIND) {
        return;
    }
    assert!(!is_this(GOES_BEHIND), "the driver was not loaded, and a window would be seen");
    if !folder.join(LIBRARY).exists() {
        make_driver(folder);
    }
    let mut again = Command::new(std::env::current_exe().unwrap());
    again.args(std::env::args_os().skip(1)).env("DYLD_INSERT_LIBRARIES", folder.join(LIBRARY));
    panic!("{}", again.env(UNSEEN, "1").env(GOES_BEHIND, this).exec());
}

/// For a program on the screen that has not the keyboard, so that its windows lie below those of whoever works here: the
/// process begins once more with the driver in it, which `Screen::reach` speaks to and which lifts a window. To be called
/// before anything else is done; `folder` gets the driver.
#[cfg(target_os = "macos")]
pub fn with_the_driver(folder: &Path) {
    if is_unseen() || std::env::var_os(SOCKET).is_some() {
        return;
    }
    make_driver(folder);
    let mut again = Command::new(std::env::current_exe().unwrap());
    panic!("{}", again.args(std::env::args_os().skip(1)).envs(driver_at(folder, "screen")).exec());
}

/// No program of a gate opens a window on another system yet.
#[cfg(not(target_os = "macos"))]
pub fn behind_the_others(_: &Path) {}
