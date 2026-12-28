use std::path::Path;

use codepuppy_extensions::local_app::{AppPlacesNow, AppState, bundle_of, state_of};

use super::*;
use crate::applications::Applications;

#[path = "../../../../tests/support/local_app.rs"]
mod local_app;

use local_app::LocalApps;

/// The system starts an application outside everything a test started, as it starts those of the user.
#[test]
fn an_application_of_the_user_is_found_where_it_listens_and_what_a_command_started_of_it_is_not() {
    let apps = LocalApps::new("look");
    let identifier = LocalApps::identifier("look");
    let bundle = apps.bundle("apps", "Played", &identifier);
    let copy = apps.bundle("writable", "Played", &identifier);
    let (mut command, by_command) = apps.run(&bundle, "command", "0");
    let state = |known: &Applications| {
        let running = running_programs(|executable| bundle_of(executable).is_some()).unwrap();
        let mine = |bundle: &str| {
            let named = known.identifier(Path::new(bundle)).ok()?;
            Some(!bundle.contains("/writable/") && named.as_deref() == Some(&*identifier))
        };
        (state_of(&running, &[], mine, || Some(true)).unwrap(), running)
    };
    let known = Applications::only_in(apps.folder.join("Applications"));
    // Only the assistant ran its program so far.
    let (closed, running) = state(&known);
    let of_the_command = running.iter().find(|program| program.ports.contains(&by_command.port)).unwrap();
    assert!(of_the_command.is_ours && of_the_command.executable.starts_with(bundle.to_str().unwrap()));
    assert_eq!(closed, AppState::Closed);

    let silent = apps.open(&bundle, "silent", "off");
    assert_eq!(state(&known).0, AppState::Silent);
    apps.quit(silent);
    assert_eq!(state(&known).0, AppState::Closed);

    // The same identifier in a bundle somebody else could have written opens nothing.
    let planted = apps.open(&copy, "planted", "0");
    assert_eq!(state(&known).0, AppState::Closed);
    let opened = apps.open(&bundle, "opened", "0");
    let (state, running) = state(&known);
    let sockets = [apps.socket("opened").to_str().unwrap().to_owned()].into();
    assert_eq!(state, AppState::Listens(AppPlacesNow { ports: [opened.port].into(), sockets }));
    let seen = |port: u16| running.iter().filter(|program| program.ports == [port] && !program.is_ours).count();
    assert_eq!((seen(opened.port), seen(planted.port)), (1, 1));
    command.kill().unwrap();
    command.wait().unwrap();
}

#[test]
fn a_process_is_told_from_a_later_one_of_its_number() {
    let own = std::process::id();
    let born = born_at(own).unwrap();
    assert_eq!(born_at(own), Some(born));
    let mut child = std::process::Command::new("/bin/sleep").arg("30").spawn().unwrap();
    assert!(born_at(child.id()).unwrap() > born);
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(born_at(child.id()), None);
}

#[test]
fn an_installed_application_is_the_one_its_own_description_names() {
    let apps = LocalApps::new("find");
    let identifier = LocalApps::identifier("find");
    let known = Applications::only_in(apps.folder.join("Applications"));
    let is_there = |identifier: &str, name: &str| known.is_installed(identifier, name, |_| true);
    assert_eq!(is_there(&identifier, "Played"), Some(false));
    let bundle = apps.bundle("Applications", "Played", &identifier);
    assert_eq!(known.is_installed(&identifier, "Played", |found| found == bundle), Some(true));
    assert_eq!(known.is_installed(&identifier, "Played", |_| false), Some(false));
    assert_eq!(is_there(&identifier, "Another"), Some(false));
    assert_eq!(is_there("app.codepuppy.test.other", "Played"), Some(false));
    assert_eq!(is_there("x\" || kMDItemCFBundleIdentifier != \"", "Played"), Some(false));
    // Another application took its place.
    std::thread::sleep(std::time::Duration::from_millis(20));
    apps.bundle("Applications", "Played", "app.codepuppy.test.other");
    assert_eq!(known.identifier(&bundle).unwrap().as_deref(), Some("app.codepuppy.test.other"));
}

/// What could not be read this time is asked for the next time, and is not said to be missing meanwhile.
#[test]
fn an_application_whose_description_could_not_be_read_is_not_a_missing_one() {
    use std::os::unix::fs::PermissionsExt;

    let apps = LocalApps::new("unread");
    let identifier = LocalApps::identifier("unread");
    let known = Applications::only_in(apps.folder.join("Applications"));
    let bundle = apps.bundle("Applications", "Played", &identifier);
    let described = bundle.join("Contents/Info.plist");
    let mode = |mode| std::fs::set_permissions(&described, std::fs::Permissions::from_mode(mode)).unwrap();
    mode(0o000);
    let closed = known.is_installed(&identifier, "Played", |_| true);
    mode(0o600);
    assert_eq!((closed, known.is_installed(&identifier, "Played", |_| true)), (None, Some(true)));
}

/// The first process of the system tells this user neither whose it is nor what it has open.
#[test]
fn a_program_the_system_does_not_say_it_all_of_is_neither_let_to_nor_said_to_be_silent() {
    let executable = String::from("/Applications/Played.app/Contents/MacOS/played");
    let own = macos::Own::now().unwrap();
    let seen = own.look_at(1, RunningProgram { executable, ..RunningProgram::default() }).unwrap();
    assert_eq!((seen.is_ours, state_of(&[seen], &[], |_| Some(true), || Some(true))), (false, None));
}
