//! Scenario (`updater`, `app.checkForUpdates`): the application looks for a newer release of itself, fetches it
//! and is opened again as that one, with the states and the words of the released client
//! (`packages/ui-mac/src/main/updater-controller.ts`, `renderer/shell/rail-menu.tsx`). The host is the
//! production one; what the releases say is scripted, so nothing here reaches a feed. The feed, the signature
//! and the replacement itself are `system::app_update`'s and `native_app_update`'s.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/wave1.rs"]
mod fixtures;
#[cfg(target_os = "macos")]
#[path = "../support/home.rs"]
mod home;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/releases.rs"]
mod releases;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::sync::Arc;

use codepuppy_contracts::entities::WindowId;
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_desktop::application::system::SystemPorts;
use codepuppy_desktop::bindings::updates::{
    DISMISS_KEY, INSTALL_KEY, NEWS_DIALOG, NEWS_KEY, PILL_KEY, RETRY_KEY, WORDS_KEY,
};
use codepuppy_desktop::{
    CompositionProfile, DesktopHost, HostConfig, HostError, Place, Surface, UpdateState, WindowShell,
};
use codepuppy_platform::system::SystemFailure;
use codepuppy_platform::system::app_update::UpdateFailure;
use codepuppy_ui::host::Runtime;
use codepuppy_ui::{Command, Locale, Message};
use production::{CountingEngine, Outside, open_drawn, poll_until};
use releases::{Releases, UNREACHABLE};
use support::{TempRoot, element, press_only, text_of};

const TEN_MINUTES: u32 = 10 * 60_000;
const CHANGELOG: &str = "# Changelog\n\n## [Unreleased]\n\n## [0.5.0] - 2027-01-02\n\n### Added\n\n- 可以做一件新的事（#12）。\n\n## [0.4.0] - 2026-12-31\n\n- 旧的。\n";

/// One installed application, and what the releases say to it.
struct Installed {
    root: TempRoot,
    outside: Outside,
    releases: Arc<Releases>,
}

impl Installed {
    fn new(name: &str, releases: Arc<Releases>) -> Self {
        let mut outside = Outside::new(CountingEngine::managed());
        outside.system = SystemPorts {
            version: String::from("0.4.0"),
            changelog: CHANGELOG,
            updates: Some(Arc::clone(&releases) as Arc<_>),
            ..SystemPorts::default()
        };
        Self { root: TempRoot::new(name, BuildChannel::Prod), outside, releases }
    }

    /// Starts it and draws its first window, in Chinese.
    fn open(&self) -> (DesktopHost, WindowId, Runtime<WindowShell>) {
        let config = HostConfig { locale: Locale::ZhCn, ..self.outside.config() };
        let composed = self.outside.compose(&self.root, CompositionProfile::Production).unwrap();
        let host = composed.desktop_host(config);
        let (window, rt) = open_drawn(&host, Surface::Settings);
        (host, window, rt)
    }
}

/// Waits until the update is where `there` says.
fn until(host: &DesktopHost, what: &str, there: impl Fn(&UpdateState) -> bool) {
    poll_until(host, what, |host| there(&host.update_state()));
}

fn ready(version: &str) -> UpdateState {
    UpdateState::Ready { version: version.to_owned() }
}

fn redraw(rt: &mut Runtime<WindowShell>) {
    rt.invalidate();
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(0.0);
}

/// Whether the window of `rt` has the application quit, asked for since the last look.
fn quits(rt: &mut Runtime<WindowShell>) -> bool {
    redraw(rt);
    rt.take_shell_request().is_some_and(|asked| format!("{asked:?}") == "Quit")
}

/// What the title bar of `rt` says of the update, and which buttons are beside it.
fn said(rt: &mut Runtime<WindowShell>) -> (Option<String>, Vec<&'static str>) {
    redraw(rt);
    let buttons = [INSTALL_KEY, RETRY_KEY, DISMISS_KEY, NEWS_KEY];
    (text_of(rt, WORDS_KEY), buttons.into_iter().filter(|key| element(rt, key).is_some()).collect())
}

fn says(rt: &mut Runtime<WindowShell>, words: &str, buttons: &[&'static str]) {
    assert_eq!(said(rt), (Some(words.to_owned()), buttons.to_vec()));
}

fn says_nothing(rt: &mut Runtime<WindowShell>) {
    assert_eq!(said(rt), (None, Vec::new()));
    assert!(element(rt, PILL_KEY).is_none());
}

/// It is fetched by itself after the first frame and shown to everybody; the press quits, and only then is it
/// put in place.
#[test]
fn a_newer_release_is_fetched_by_itself_and_the_press_hands_it_over_and_quits() {
    let installed = Installed::new("update-found", Releases::offers("0.5.0"));
    let half = installed.releases.hold_downloads();
    let (host, _, mut rt) = installed.open();
    until(&host, "half of the download", |state| {
        *state == UpdateState::Downloading { version: String::from("0.5.0"), percent: 50 }
    });
    says(&mut rt, "正在下载更新 0.5.0…", &[]);
    half.open();
    until(&host, "the release", |state| *state == ready("0.5.0"));
    says(&mut rt, "更新 0.5.0 已就绪", &[INSTALL_KEY]);
    // Another window says it, too, whoever opened it.
    let (_, mut other) = open_drawn(&host, Surface::Conversation);
    says(&mut other, "更新 0.5.0 已就绪", &[INSTALL_KEY]);
    assert_eq!(installed.releases.calls(), ["check", "fetch 0.5.0"], "nothing is put in place by itself");

    press_only(&mut rt, INSTALL_KEY);
    poll_until(&host, "the hand-over", |host| {
        host.update_state() == UpdateState::Installing { version: String::from("0.5.0") }
            && host.pending_background_jobs() == 0
    });
    says(&mut rt, "正在安装更新 0.5.0…", &[]);
    says(&mut other, "正在安装更新 0.5.0…", &[]);
    assert_eq!(installed.releases.calls(), ["install 0.5.0"]);
    assert!(quits(&mut rt) | quits(&mut other), "the application quits, or nothing is put in place");
}

/// A check nobody asked for says nothing; the one from the menu says how it goes and what it comes to, where
/// it was asked for.
#[test]
fn only_a_check_the_user_asked_for_says_what_it_came_to() {
    let installed = Installed::new("update-asked", Releases::none());
    let checks = installed.releases.hold_checks();
    let (host, window, mut rt) = installed.open();
    until(&host, "the first check", |state| *state == UpdateState::Checking);
    says_nothing(&mut rt);
    checks.release(1);
    until(&host, "its end", |state| *state == UpdateState::UpToDate);
    says_nothing(&mut rt);

    let (_, mut other) = open_drawn(&host, Surface::Settings);
    host.run_command(window, Command::CheckForUpdates).unwrap();
    says(&mut rt, "正在检查更新…", &[]);
    says_nothing(&mut other);
    checks.release(2);
    until(&host, "its end", |state| *state == UpdateState::UpToDate);
    says(&mut rt, "已是最新版本", &[DISMISS_KEY]);
    says_nothing(&mut other);
    press_only(&mut rt, DISMISS_KEY);
    says_nothing(&mut rt);

    // One that did not get through can be tried again there.
    installed.releases.newest(Err(UNREACHABLE));
    host.run_command(window, Command::CheckForUpdates).unwrap();
    checks.release(3);
    until(&host, "its end", |state| *state == UpdateState::Failed);
    says(&mut rt, "更新没成功", &[RETRY_KEY, DISMISS_KEY]);
    installed.releases.newest(Ok(None));
    press_only(&mut rt, RETRY_KEY);
    says(&mut rt, "正在检查更新…", &[]);
    checks.release(4);
    until(&host, "its end", |state| *state == UpdateState::UpToDate);
    says(&mut rt, "已是最新版本", &[DISMISS_KEY]);

    // The next one nobody asks for takes the words away, and none come back.
    installed.outside.clock.advance_millis(TEN_MINUTES);
    until(&host, "the next check", |state| *state == UpdateState::Checking);
    says_nothing(&mut rt);
    checks.open();
    until(&host, "its end", |state| *state == UpdateState::UpToDate);
    says_nothing(&mut rt);
}

/// The card 「版本」 of the settings (`RuntimesPage.tsx`): it says which build this is, looks for a newer one as
/// the menu does, and gives the whole line to the clipboard.
#[test]
fn the_page_of_the_runtimes_has_the_version_and_the_same_check() {
    const COPY: &str = "settings/version-copy";
    let installed = Installed::new("update-page", Releases::none());
    let checks = installed.releases.hold_checks();
    let (host, _, mut rt) = installed.open();
    checks.release(1);
    until(&host, "the first check", |state| *state == UpdateState::UpToDate);
    press_only(&mut rt, "settings/tab-runtimes");
    press_only(&mut rt, "settings/updates-check");
    says(&mut rt, "正在检查更新…", &[]);
    checks.release(2);
    until(&host, "its end", |state| *state == UpdateState::UpToDate);
    says(&mut rt, "已是最新版本", &[DISMISS_KEY]);
    assert_eq!(installed.releases.calls(), ["check", "check"]);

    let word = |rt: &Runtime<WindowShell>| element(rt, COPY).unwrap().label;
    assert_eq!(word(&rt).as_deref(), Some("复制"));
    press_only(&mut rt, COPY);
    redraw(&mut rt);
    let copied = rt.take_copy_request().expect("the line about the build");
    let line = copied.content().text().to_owned();
    assert!(line.starts_with("Code Puppy ") && line.matches(" · ").count() == 5, "{line}");
    assert_eq!(word(&rt).as_deref(), Some("复制"), "nobody knows yet");
    rt.complete_copy(copied.id().unwrap(), Ok(()));
    redraw(&mut rt);
    assert_eq!(word(&rt).as_deref(), Some("已复制"));
    installed.outside.clock.advance_millis(1_500);
    host.poll_background();
    redraw(&mut rt);
    assert_eq!(word(&rt).as_deref(), Some("复制"));
}

/// The first check runs already when the user asks: it answers them, and no second one is made.
#[test]
fn a_check_on_its_way_answers_whoever_asks_meanwhile() {
    let installed = Installed::new("update-meanwhile", Releases::none());
    let checks = installed.releases.hold_checks();
    let (host, window, mut rt) = installed.open();
    until(&host, "the first check", |state| *state == UpdateState::Checking);
    host.run_command(window, Command::CheckForUpdates).unwrap();
    says(&mut rt, "正在检查更新…", &[]);
    checks.open();
    until(&host, "its end", |state| *state == UpdateState::UpToDate);
    says(&mut rt, "已是最新版本", &[DISMISS_KEY]);
    host.flush_background();
    assert_eq!(installed.releases.calls(), ["check"]);
}

#[test]
fn it_is_looked_for_every_ten_minutes_until_one_is_ready() {
    let installed = Installed::new("update-often", Releases::none());
    let (host, _, mut rt) = installed.open();
    let clock = &installed.outside.clock;
    until(&host, "the first check", |state| *state == UpdateState::UpToDate);
    clock.advance_millis(TEN_MINUTES - 1);
    host.poll_background();
    host.flush_background();
    assert_eq!(installed.releases.calls(), ["check"]);
    // The way out was not there this time: nobody is told, and the next look is as good.
    installed.releases.newest(Err(UNREACHABLE));
    clock.advance_millis(1);
    until(&host, "the second check", |state| *state == UpdateState::Failed);
    says_nothing(&mut rt);
    installed.releases.newest(Ok(Some("0.5.0")));
    clock.advance_millis(TEN_MINUTES);
    until(&host, "the release", |state| *state == ready("0.5.0"));
    assert_eq!(installed.releases.calls(), ["check", "check", "fetch 0.5.0"]);
    clock.advance_millis(3 * TEN_MINUTES);
    host.poll_background();
    host.flush_background();
    assert_eq!(installed.releases.calls(), Vec::<String>::new(), "it is there");
}

/// What an earlier run fetched is offered at once and is not fetched again; before it is put in place it is
/// looked whether it still is the newest one.
#[test]
fn a_release_an_earlier_run_left_is_offered_at_once_and_looked_at_before_it_is_installed() {
    let installed = Installed::new("update-left", Releases::offers("0.5.0"));
    installed.releases.left_ready("0.5.0");
    installed.releases.newest(Err(UNREACHABLE));
    let (host, _, mut rt) = installed.open();
    until(&host, "what was left", |state| *state == ready("0.5.0"));
    poll_until(&host, "a check without a network", |host| host.pending_background_jobs() == 0);
    host.flush_background();
    // Nobody asked, so nothing is said of the network, and the release is still there.
    says(&mut rt, "更新 0.5.0 已就绪", &[INSTALL_KEY]);
    installed.releases.calls();

    let checks = installed.releases.hold_checks();
    press_only(&mut rt, INSTALL_KEY);
    says(&mut rt, "正在检查更新…", &[]);
    // A newer one came out: that is the one that is put in place, without another press.
    installed.releases.newest(Ok(Some("0.6.0")));
    checks.open();
    poll_until(&host, "the hand-over", |host| {
        host.update_state() == UpdateState::Installing { version: String::from("0.6.0") }
            && host.pending_background_jobs() == 0
    });
    assert_eq!(installed.releases.calls(), ["check", "fetch 0.6.0", "install 0.6.0"]);
    assert!(quits(&mut rt));
}

/// Nothing is put in place: the release stays ready, the window says why nothing happened, and it does not quit.
#[test]
fn a_release_that_cannot_be_handed_over_stays_ready_and_the_application_goes_on() {
    let installed = Installed::new("update-refused", Releases::offers("0.5.0"));
    installed.releases.installs(Err(SystemFailure::NotPermitted.into()));
    let (host, window, mut rt) = installed.open();
    until(&host, "the release", |state| *state == ready("0.5.0"));
    redraw(&mut rt);
    press_only(&mut rt, INSTALL_KEY);
    poll_until(&host, "the refusal", |host| host.job_error(window).is_some());
    assert_eq!(host.job_error(window), Some(HostError::OperationRefused(Message::UpdateFailed)));
    says(&mut rt, "更新 0.5.0 已就绪", &[INSTALL_KEY]);
    assert!(!quits(&mut rt));
    installed.releases.installs(Ok(()));
    press_only(&mut rt, INSTALL_KEY);
    poll_until(&host, "the hand-over", |host| host.pending_background_jobs() == 0);
    assert!(quits(&mut rt), "the next press works");
}

/// Something cleaned the disk since the release was fetched. The user has pressed already: it is fetched once
/// more and put in place, and they only see that it takes longer.
#[test]
fn a_release_whose_files_are_gone_is_fetched_again_and_put_in_place() {
    let installed = Installed::new("update-gone", Releases::offers("0.5.0"));
    let (host, window, mut rt) = installed.open();
    until(&host, "the release", |state| *state == ready("0.5.0"));
    installed.releases.calls();
    installed.releases.loses_the_files();
    redraw(&mut rt);
    press_only(&mut rt, INSTALL_KEY);
    poll_until(&host, "the end of it", |host| host.pending_background_jobs() == 0);
    assert_eq!(installed.releases.calls(), ["install ", "check", "fetch 0.5.0", "install 0.5.0"]);
    assert_eq!(host.job_error(window), None);
    says(&mut rt, "正在安装更新 0.5.0…", &[]);
    assert!(quits(&mut rt));
}

/// Nothing is ready any more and it cannot be fetched now: the user is told so, and can have it tried again.
#[test]
fn a_release_whose_files_are_gone_is_not_called_ready_while_it_cannot_be_fetched() {
    let installed = Installed::new("update-gone-offline", Releases::offers("0.5.0"));
    let (host, window, mut rt) = installed.open();
    until(&host, "the release", |state| *state == ready("0.5.0"));
    installed.releases.calls();
    installed.releases.loses_the_files();
    installed.releases.newest(Err(UNREACHABLE));
    redraw(&mut rt);
    press_only(&mut rt, INSTALL_KEY);
    poll_until(&host, "the end of it", |host| host.pending_background_jobs() == 0);
    says(&mut rt, "更新没成功", &[RETRY_KEY, DISMISS_KEY]);
    // The menu asks the feed, too, and does not answer with what is gone.
    host.run_command(window, Command::CheckForUpdates).unwrap();
    poll_until(&host, "the end of it", |host| host.pending_background_jobs() == 0);
    says(&mut rt, "更新没成功", &[RETRY_KEY, DISMISS_KEY]);
    installed.releases.newest(Ok(Some("0.5.0")));
    press_only(&mut rt, RETRY_KEY);
    until(&host, "the release", |state| *state == ready("0.5.0"));
    assert_eq!(installed.releases.calls(), ["install ", "check", "check", "check", "fetch 0.5.0"]);
    redraw(&mut rt);
    press_only(&mut rt, INSTALL_KEY);
    poll_until(&host, "the hand-over", |host| host.pending_background_jobs() == 0);
    assert!(quits(&mut rt));
}

/// Whatever removes the files does it each time. The release is not fetched for ever.
#[test]
fn a_release_whose_files_are_gone_again_is_not_fetched_for_ever() {
    let installed = Installed::new("update-gone-again", Releases::offers("0.5.0"));
    installed.releases.loses_the_files_each_time();
    let (host, window, mut rt) = installed.open();
    until(&host, "the release", |state| *state == ready("0.5.0"));
    installed.releases.calls();
    redraw(&mut rt);
    press_only(&mut rt, INSTALL_KEY);
    poll_until(&host, "the end of it", |host| host.pending_background_jobs() == 0);
    let once_more = ["install 0.5.0", "check", "fetch 0.5.0", "install 0.5.0"];
    assert_eq!(installed.releases.calls(), once_more);
    assert_eq!(host.job_error(window), None, "it is said once");
    says(&mut rt, "更新没成功", &[RETRY_KEY, DISMISS_KEY]);
    assert!(!quits(&mut rt));
}

/// The application comes back as the old one because the new one did not start: the user is told, and nothing
/// takes the words away until they do something.
#[test]
fn a_release_that_did_not_start_is_told_of_at_the_next_start() {
    let installed = Installed::new("update-failed", Releases::offers("0.5.0"));
    installed.releases.left_failed("0.5.0");
    let (host, _, mut rt) = installed.open();
    until(&host, "what was left", |state| *state == UpdateState::Failed);
    host.flush_background();
    host.poll_background();
    host.flush_background();
    says(&mut rt, "更新没成功", &[RETRY_KEY, DISMISS_KEY]);
    assert_eq!(installed.releases.calls(), Vec::<String>::new());
    press_only(&mut rt, RETRY_KEY);
    until(&host, "the release", |state| *state == ready("0.5.0"));
}

/// A download that breaks off is no release, and the next look goes on with it.
#[test]
fn a_download_that_fails_is_tried_again_with_the_next_look() {
    let installed = Installed::new("update-broken", Releases::offers("0.5.0"));
    installed.releases.fetches(Err(SystemFailure::Device.into()));
    let (host, _, mut rt) = installed.open();
    until(&host, "the failure", |state| *state == UpdateState::Failed);
    says_nothing(&mut rt);
    installed.releases.fetches(Ok(()));
    installed.outside.clock.advance_millis(TEN_MINUTES);
    until(&host, "the release", |state| *state == ready("0.5.0"));
    assert_eq!(installed.releases.calls(), ["check", "fetch 0.5.0", "check", "fetch 0.5.0"]);
}

/// A build of this tree, and a program that lies in no application, are not replaced: nothing is looked for,
/// and whoever asks is told so.
#[test]
fn a_copy_that_cannot_be_replaced_says_so_and_looks_for_nothing() {
    let refused = Err(HostError::OperationRefused(Message::UpdateUnsupported));
    let mut installed = Installed::new("update-none", Releases::none());
    installed.releases.newest(Err(UpdateFailure::System(SystemFailure::Unsupported)));
    let (host, window, mut rt) = installed.open();
    until(&host, "the first check", |state| *state == UpdateState::Disabled);
    says_nothing(&mut rt);
    assert_eq!(host.run_command(window, Command::CheckForUpdates), refused);
    installed.outside.clock.advance_millis(TEN_MINUTES);
    host.poll_background();
    host.flush_background();
    assert_eq!(installed.releases.calls(), ["check"], "once is enough");
    drop((rt, host));

    installed.root = TempRoot::new("update-build", BuildChannel::Prod);
    installed.outside.system.updates = None;
    let (host, window, _) = installed.open();
    assert_eq!(host.update_state(), UpdateState::Disabled);
    assert_eq!(host.run_command(window, Command::CheckForUpdates), refused);
}

/// Quitting waits for no download: what is there stays for the next run.
#[test]
fn quitting_does_not_wait_for_a_download() {
    let installed = Installed::new("update-quit", Releases::offers("0.5.0"));
    let half = installed.releases.hold_downloads();
    let (host, _, _rt) = installed.open();
    until(&host, "half of the download", |state| matches!(state, UpdateState::Downloading { percent: 50, .. }));
    let begun = std::time::Instant::now();
    host.shutdown(std::time::Duration::from_secs(30));
    assert!(begun.elapsed() < std::time::Duration::from_secs(10), "{:?}", begun.elapsed());
    half.open();
}

/// The first start of a newer version offers to read what is new in it, once, unless that was switched off.
#[test]
fn the_first_start_of_a_newer_version_says_what_is_new_in_it() {
    let mut installed = Installed::new("update-news", Releases::none());
    let start = |installed: &Installed| {
        let (host, window, mut rt) = installed.open();
        until(&host, "the first check", |state| *state == UpdateState::UpToDate);
        host.flush_background();
        redraw(&mut rt);
        (host, window, rt)
    };
    // The first version somebody has is nothing new to them.
    let (host, _, mut rt) = start(&installed);
    says_nothing(&mut rt);
    drop((rt, host));

    installed.outside.system.version = String::from("0.5.0");
    let (host, window, mut rt) = start(&installed);
    assert_eq!(host.version(), "0.5.0");
    says(&mut rt, "已更新到 0.5.0", &[DISMISS_KEY, NEWS_KEY]);
    press_only(&mut rt, NEWS_KEY);
    let dialog = host.place(window, Place::Dialog).expect("what is new is open");
    let text = format!("{dialog:?}");
    assert!(text.contains(NEWS_DIALOG) && text.contains("### 新增") && text.contains("可以做一件新的事。"), "{text}");
    assert!(!text.contains("旧的") && !text.contains("#12"), "{text}");
    press_only(&mut rt, "app/news:leave");
    assert!(host.place(window, Place::Dialog).is_none());
    says_nothing(&mut rt);
    drop((rt, host));

    let (host, _, mut rt) = start(&installed);
    says_nothing(&mut rt);
    drop((rt, host));

    // An older one that is put back has nothing new, and neither has a version nobody wrote anything down for.
    for version in ["0.4.0", "0.7.0"] {
        installed.outside.system.version = version.to_owned();
        let (host, _, mut rt) = start(&installed);
        says_nothing(&mut rt);
        drop((rt, host));
    }
}

#[test]
fn whoever_switched_the_notes_off_is_told_nothing_after_an_update() {
    let mut installed = Installed::new("update-no-news", Releases::none());
    let (host, window, rt) = installed.open();
    let action = feature_settings::FeatureAction::SetGeneral(feature_settings::GeneralToggle::ReleaseNotes, false);
    host.settings_action(window, action).unwrap();
    host.flush_settings();
    poll_until(&host, "the first check", |host| host.pending_background_jobs() == 0);
    drop((rt, host));
    installed.outside.system.version = String::from("0.5.0");
    let (host, _, mut rt) = installed.open();
    until(&host, "the first check", |state| *state == UpdateState::UpToDate);
    host.flush_background();
    says_nothing(&mut rt);
}

/// The program itself is what puts a release in place and what is warmed up once it is laid out: it takes both
/// calls before it looks at its own arguments, in which neither is one.
#[test]
#[cfg(target_os = "macos")]
fn the_program_takes_the_calls_of_its_updater_before_its_own_arguments() {
    let home = TempRoot::new("update-program", BuildChannel::Prod);
    std::fs::create_dir_all(&home.path).unwrap();
    let run = |argument: &str| {
        let mut program = std::process::Command::new(env!("CARGO_BIN_EXE_codepuppy-desktop"));
        home::live_in(&mut program, &home.path).arg(argument).output().unwrap()
    };
    // A helper that is told nothing to do gives up with a code of its own.
    assert_eq!(run("--apply-update").status.code(), Some(2));
    let warm = run("--stage-warm");
    assert!(warm.status.success(), "{warm:?}");
    let own = run("--neither");
    assert_eq!((own.status.code(), String::from_utf8_lossy(&own.stderr).contains("unknown argument")), (Some(1), true));
}

/// Requesting a quit to install an update or relaunch belongs to the application, not to one window: closing
/// another window (or even every window before the hand-over finishes) never drops the quit.
#[test]
fn closing_another_window_does_not_lose_the_quit_to_update_or_relaunch() {
    use codepuppy_platform::system::relaunch::RelaunchPort;

    struct StubRelaunch;
    impl RelaunchPort for StubRelaunch {
        fn once_ended(&self) -> Result<(), SystemFailure> {
            Ok(())
        }
    }

    // 1. Update install: W1 presses install, W2 (the newest / last window) closes before polling.
    let installed = Installed::new("update-quit-other-closed", Releases::offers("0.5.0"));
    let (host, _, mut rt1) = installed.open();
    until(&host, "the release", |state| *state == ready("0.5.0"));
    redraw(&mut rt1);
    let (w2, rt2) = open_drawn(&host, Surface::Conversation);
    press_only(&mut rt1, INSTALL_KEY);
    poll_until(&host, "the hand-over", |host| {
        host.update_state() == UpdateState::Installing { version: String::from("0.5.0") }
            && host.pending_background_jobs() == 0
    });
    host.close_window(w2);
    drop(rt2);
    assert!(quits(&mut rt1), "surviving window must still quit the application");
    drop((rt1, host));

    // 2. Relaunch: W1 runs Command::Relaunch, W2 closes before polling.
    let mut installed = Installed::new("relaunch-quit-other-closed", Releases::none());
    installed.outside.system.relaunch = Some(Arc::new(StubRelaunch));
    let (host, w1, mut rt1) = installed.open();
    let (w2, rt2) = open_drawn(&host, Surface::Conversation);
    host.run_command(w1, Command::Relaunch).unwrap();
    poll_until(&host, "relaunch arranged", |host| host.pending_background_jobs() == 0);
    host.close_window(w2);
    drop(rt2);
    assert!(quits(&mut rt1), "surviving window must still quit for relaunch");
    drop((rt1, host));

    // 3. Zero windows left while the update hand-over finishes: quit still holds and reaches any later window.
    let installed = Installed::new("update-quit-no-windows", Releases::offers("0.5.0"));
    installed.releases.left_ready("0.5.0");
    let (host, w1, mut rt1) = installed.open();
    until(&host, "what was left", |state| *state == ready("0.5.0"));
    poll_until(&host, "idle before install", |host| host.pending_background_jobs() == 0);
    redraw(&mut rt1);
    let checks = installed.releases.hold_checks();
    press_only(&mut rt1, INSTALL_KEY);
    host.close_window(w1);
    drop(rt1);
    checks.open();
    poll_until(&host, "hand-over with no window", |host| {
        host.update_state() == UpdateState::Installing { version: String::from("0.5.0") }
            && host.pending_background_jobs() == 0
    });
    assert!(host.wants_to_quit(), "application quit must hold even with zero windows open");
    let (_, mut rt3) = open_drawn(&host, Surface::Settings);
    assert!(quits(&mut rt3), "application quit must survive zero open windows");
}
