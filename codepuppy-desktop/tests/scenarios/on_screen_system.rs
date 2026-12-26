//! Scenario (`notifications`, `app.relaunch`, sleep): what only this computer itself can show. A notice in its
//! notification center, a sound from its loudspeaker, a sleep it really takes, and a packaged application that it
//! opens again. Everything else of these is shown by the cases without a screen.
//!
//! Each case shows, plays or stops something for whoever sits here, so none runs unless its whole name is given:
//!
//! * [`QUIET`] needs nobody. It adds a notice to the notification center without a banner, and takes it back. The
//!   click is handed over as the system does it, and is not one of a mouse.
//! * [`BY_HAND`] needs somebody: the system asks whether there may be notices, and the notice has to be clicked.
//! * [`HEARD`] plays a sound of three seconds and needs an output that is not muted.
//! * [`ASLEEP`] puts the computer to sleep. It has to be woken after two minutes or later, by a key or by
//!   `sudo pmset relative wake 180` just before the case: only an administrator can have it wake by itself.
//! * [`PACKAGED`] needs the application that `CODEPUPPY_CANDIDATE_APP` names. A copy of it runs in a home of its
//!   own, without a key store and without a network, and comes to the front once.
//!
//! What stays behind is an entry for each identifier `com.tide.codepuppy.on-screen-check.*` among the notifications
//! in the settings of the system, which has no way to take one back.
#![cfg_attr(not(target_os = "macos"), allow(dead_code, unused_imports))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/plugin_code.rs"]
mod plugin;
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

use std::path::{Path, PathBuf};
use std::process::{Command, exit};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use codepuppy_automation::{AutomationTask, CatchUpPolicy, ScheduleSpec};
use codepuppy_contracts::entities::{AutomationId, SessionId};
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::ports::{ClockPort, MonotonicInstant};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_desktop::{DesktopHost, NoticeClicks, Notices, Surface, WindowShell};
use codepuppy_platform::system::notifications::{NotificationPermission, NotificationPort, SystemNotifications};
use codepuppy_platform::system::sound_player::SoundPlayer;
use codepuppy_platform::{HostTarget, SystemClock, host_target};
use codepuppy_ui::host::{App, Env, PowerEvent, Tx};
use codepuppy_ui::system::{PowerChange, power_change};
use codepuppy_ui::{I18nCatalog, Locale, Message};
use entrypoints::*;
use feature_settings::{AlertKind, FeatureAction as SettingsAction};
use production::CountingKeys;
use screen::{Screen, Window};
use serde_json::{Value, json};
use support::*;

const QUIET: &str = "an_answer_lies_in_the_notification_center_and_its_notice_opens_the_chat";
const BY_HAND: &str = "a_notice_that_was_allowed_and_clicked_by_hand_opens_the_chat";
const HEARD: &str = "an_answer_is_heard_from_the_loudspeaker";
const ASLEEP: &str = "what_fell_due_while_the_computer_slept_is_done_as_soon_as_it_wakes";
const PACKAGED: &str = "a_packaged_application_is_opened_again_in_the_same_home";
const CASES: [&str; 5] = [QUIET, BY_HAND, HEARD, ASLEEP, PACKAGED];

const CANDIDATE_APP: &str = "CODEPUPPY_CANDIDATE_APP";
const IDENTIFIER: &str = "com.tide.codepuppy.on-screen-check";

const ASKED: &str = "sum up the notes";
const ANSWER: &str = "They are about the plan";
/// For what the application does by itself.
const SOON: Duration = Duration::from_secs(20);
/// For what somebody has to do.
const BY_THEN: Duration = Duration::from_secs(100);

fn main() {
    // Another system has other notices, players and packages.
    if host_target() != HostTarget::MacOs {
        return;
    }
    let words: Vec<String> = std::env::args().skip(1).collect();
    let named: Vec<&String> = words.iter().filter(|word| !word.starts_with('-')).collect();
    let is_known = |word: &&String| CASES.contains(&word.as_str());
    if !words.iter().any(|word| word == "--list") && (named.is_empty() || !named.iter().all(is_known)) {
        eprintln!("each of them does something to this computer: give the whole name of one of {CASES:#?}");
        exit(2);
    }
    let program = |case: &str, home: &Path| match case {
        QUIET | BY_HAND => {
            screen::make_driver(home);
            screen::driven(home, "driver", Bundle::of(case).made())
        }
        PACKAGED => Command::new(std::env::current_exe().unwrap()),
        _ => screen::program(home, false),
    };
    let (case, home) = supervised::begin_each(&CASES, program);
    let home = home.canonicalize().unwrap();
    match case {
        QUIET | BY_HAND => is_noticed(case, &home),
        HEARD => is_heard(&home),
        ASLEEP => sleeps(&home),
        _ => is_opened_again(&home),
    }
}

/// Everything outside the application, below `home`.
fn world(home: &Path) -> World {
    let at = |name: &str| TempRoot::borrowed(home.join(name), BuildChannel::Dev);
    std::fs::create_dir_all(home.join("data")).unwrap();
    World::over(at("data"), at("notes"), CountingKeys::kept_in(home.join("key-store")))
}

/// Waits until `look` finds something, for at most `patience`.
#[track_caller]
fn wait<T>(what: &str, patience: Duration, mut look: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + patience;
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(Instant::now() < deadline, "{what} did not happen");
        thread::sleep(Duration::from_millis(10));
    }
}

/// What `program` prints, once it ended well.
fn said(program: &str, words: &[&str]) -> String {
    let said = Command::new(program).args(words).output().unwrap();
    assert!(said.status.success(), "{program} {words:?}: {}", String::from_utf8_lossy(&said.stderr));
    String::from_utf8(said.stdout).unwrap().trim().to_owned()
}

/// The chat in which a turn runs, begun without a window anybody sees. `sets` is what the user set before.
fn begins_a_chat(world: &World, host: &DesktopHost, sets: &[SettingsAction]) -> SessionId {
    let mut rt = opened(host.open_window(Surface::Conversation).headless(VIEWPORT, Env::new(false, 2.0)));
    for set in sets {
        host.settings_action(id_of(&rt), set.clone()).unwrap();
    }
    ready_to_chat(world, &mut rt, "acct_a");
    let session = send(world, &mut rt, ASKED);
    host.close_window(id_of(&rt));
    SessionId::new(session).unwrap()
}

fn answers(world: &World, session: &SessionId) {
    world.engine.say(session.as_str(), ANSWER);
    world.engine.end_turn(session.as_str());
}

/// Runs `app` behind the windows of whoever works here while `used` uses it, does `after` whatever came of that and
/// ends the process.
fn runs_while(
    case: &'static str,
    mut app: App<WindowShell>,
    used: impl FnOnce(&Window<WindowShell>) + Send + 'static,
    after: impl FnOnce(&Screen) + Send + 'static,
) {
    let screen = Screen::reach();
    let handle = screen::in_the_background(&mut app);
    thread::spawn(move || {
        let works = std::panic::AssertUnwindSafe(|| {
            let window = Window { shown: screen.first_window(), screen: screen.clone(), handle };
            used(&window);
            window.ask(|shell, _| shell.host().shutdown(SOON));
        });
        let passed = std::panic::catch_unwind(works).is_ok();
        after(&screen);
        println!("test {case} ... {}", if passed { "ok" } else { "FAILED" });
        exit(if passed { 0 } else { 101 });
    });
    app.run();
}

// ── notices ─────────────────────────────────────────────────────────────────────────────────

/// This program as an application the system knows, which it has to be for a notice.
struct Bundle {
    app: PathBuf,
    identifier: String,
}

impl Bundle {
    fn of(case: &str) -> Self {
        let which = if case == QUIET { "quiet" } else { "by-hand" };
        // The system finds no application in the folder for temporary files.
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("on-screen-{which}"));
        Self { app: folder.join("CodePuppy Check.app"), identifier: format!("{IDENTIFIER}.{which}") }
    }

    /// Puts it there. The program in it comes back.
    fn made(&self) -> PathBuf {
        std::fs::remove_dir_all(&self.app).ok();
        let own = std::env::current_exe().unwrap();
        let program = screen::bundle(&self.app, &own, &self.identifier, "");
        said("/usr/bin/codesign", &["--force", "--sign", "-", self.app.to_str().unwrap()]);
        registers("-f", &self.app);
        program
    }

    fn goes(&self) {
        registers("-u", &self.app);
        std::fs::remove_dir_all(&self.app).ok();
    }
}

/// Has the system know the application at `app` (`-f`), or forget it (`-u`).
fn registers(flag: &str, app: &Path) {
    const REGISTER: &str =
        "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";
    Command::new(REGISTER).arg(flag).arg(app).output().unwrap();
}

/// The user looks elsewhere when an answer is finished. The notice of it is one of the system's, and a click on it
/// leads to the chat.
fn is_noticed(case: &'static str, home: &Path) {
    let bundle = Bundle::of(case);
    let world = world(home);
    let host = world.start();
    let session = begins_a_chat(&world, &host, &[SettingsAction::SetSoundEnabled(AlertKind::Agent, false)]);
    let clicks = Arc::<NoticeClicks>::default();
    let clicked = Arc::clone(&clicks);
    let center = SystemNotifications::new(&bundle.identifier, "CodePuppy Check", move |target| clicked.on(&target));
    let center = Arc::new(center.unwrap());
    host.notify_by(Notices { port: center.clone(), clicks });

    let app = host.open_window(Surface::Models).app("Code Puppy (test)");
    let home = home.to_path_buf();
    let used = move |window: &Window<WindowShell>| {
        let screen = &window.screen;
        screen.is_alone(&home, &world.root.path);
        if case == QUIET && center.permission() == Ok(NotificationPermission::NotAsked) {
            assert_eq!(screen.ask("allow", json!({})), json!(true), "the system refuses even quiet ones");
        }
        let permission = center.permission().unwrap();
        println!("the system says {permission:?} before the notice");
        assert_ne!(permission, NotificationPermission::Denied, "they are off in the settings of the system");
        if case == BY_HAND {
            println!("allow the notices of CodePuppy Check, if the system asks, and click the one that comes");
        }

        answers(&world, &session);
        let title = I18nCatalog::new(Locale::EnUs).text(Message::AlertAnswered);
        let of_answer = |notice: &Value| notice["title"] == json!(title);
        let shown = |window: &Window<WindowShell>| {
            window.ask(|shell, _| {
                let (host, own) = (shell.host(), shell.window());
                let chat = host.chat(own).and_then(|chat| chat.session);
                chat.filter(|_| host.shows(own, Surface::Conversation))
            })
        };
        if case == QUIET {
            let there = wait("the notice", SOON, || {
                let there = screen.ask("notices", json!({})).as_array().unwrap().clone();
                there.iter().any(of_answer).then_some(there)
            });
            assert_eq!(there.len(), 1, "one answer, one notice: {there:?}");
            println!("the notification center has {}", there[0]);
            assert_eq!(shown(window), None, "nothing opened by itself");
            assert_eq!(screen.ask("click notice", json!({ "id": there[0]["id"] })), json!(true));
            wait("the chat of the notice", SOON, || shown(window).filter(|opened| *opened == session));
        } else {
            wait("the click", BY_THEN, || shown(window).filter(|opened| *opened == session));
            println!("the system says {:?} after it", center.permission());
        }
        world.nothing_left_this_computer();
    };
    runs_while(case, app, used, move |screen| {
        screen.ask("forget", json!({}));
        bundle.goes();
    });
}

// ── sounds ──────────────────────────────────────────────────────────────────────────────────

/// The system itself says that the player of this application plays, and that it ends by itself.
fn is_heard(home: &Path) {
    // The longest there is: the others are over within a second.
    const CHOSEN: &str = "nope-01";
    let muted = "output muted of (get volume settings) as text";
    let volume = "output volume of (get volume settings) as text";
    let [muted, volume] = [muted, volume].map(|question| said("/usr/bin/osascript", &["-e", question]));
    println!("the output of this computer: volume {volume}, muted {muted}");
    if muted != "false" || volume == "0" {
        println!("test {HEARD} ... ignored, this computer is silent");
        exit(0);
    }
    let world = world(home);
    let host = world.start();
    let sets = [
        SettingsAction::SetSoundEnabled(AlertKind::Agent, true),
        SettingsAction::SetSound(AlertKind::Agent, String::from(CHOSEN)),
    ];
    let session = begins_a_chat(&world, &host, &sets);
    host.connect_sounds(Arc::new(SoundPlayer::of_this_system(home.join("sounds")).unwrap()));

    let app = host.open_window(Surface::Models).app("Code Puppy (test)");
    let home = home.to_path_buf();
    let used = move |window: &Window<WindowShell>| {
        let screen = &window.screen;
        screen.is_alone(&home, &world.root.path);
        // Whoever else plays is none of ours.
        let plays = || {
            let players = screen.ask("players", json!({})).as_array().unwrap().clone();
            players.iter().map(ToString::to_string).find(|player| process(player, "ppid=") == own_process())
        };
        assert_eq!(plays(), None);
        answers(&world, &session);
        let player = wait("the sound", SOON, plays);
        let what = process(&player, "args=");
        println!("the system says that this plays: {what}");
        assert!(what.starts_with("/usr/bin/afplay ") && what.ends_with(&format!("/{CHOSEN}.aac")), "{what}");
        wait("the end of the sound", SOON, || plays().is_none().then_some(()));
        world.nothing_left_this_computer();
    };
    runs_while(HEARD, app, used, |_| {});
}

fn own_process() -> String {
    std::process::id().to_string()
}

/// What the system has as `field` of `process`; nothing of one that is gone.
fn process(process: &str, field: &str) -> String {
    let said = Command::new("/bin/ps").args(["-ww", "-o", field, "-p", process]).output().unwrap();
    String::from_utf8(said.stdout).unwrap().trim().to_owned()
}

// ── sleep ───────────────────────────────────────────────────────────────────────────────────

/// How long after the sign-in it is to be renewed, and the automation is due.
const DUE_AFTER: Duration = Duration::from_secs(100);
/// The computer sleeps over both.
const NIGHT: Duration = Duration::from_secs(110);
/// How soon after it woke all of that is done.
const AT_ONCE: Duration = Duration::from_secs(10);

/// The clock of this computer, ahead by what brings it to the time in which the sign-ins of [`Platform`] are new.
struct Ahead {
    own: SystemClock,
    by: i64,
}

impl Ahead {
    fn at(&self, time: SystemTime) -> i64 {
        i64::try_from(time.duration_since(UNIX_EPOCH).unwrap().as_millis()).unwrap() + self.by
    }
}

impl ClockPort for Ahead {
    fn now_utc(&self) -> UtcTimestamp {
        UtcTimestamp::from_epoch_millis(self.own.now_utc().epoch_millis() + self.by)
    }

    fn monotonic(&self) -> MonotonicInstant {
        self.own.monotonic()
    }

    fn local_offset_seconds(&self, at: UtcTimestamp) -> i32 {
        self.own.local_offset_seconds(at)
    }

    fn local_zone_name(&self) -> Option<String> {
        self.own.local_zone_name()
    }
}

/// When the system said that it sleeps or woke.
static TOLD: Mutex<Vec<(SystemTime, PowerChange)>> = Mutex::new(Vec::new());
/// What the window does then.
static WINDOW: OnceLock<fn(&mut WindowShell, PowerEvent, &mut Tx)> = OnceLock::new();

fn is_told(shell: &mut WindowShell, event: PowerEvent, tx: &mut Tx) {
    TOLD.lock().unwrap().extend(power_change(event).map(|change| (SystemTime::now(), change)));
    WINDOW.get().unwrap()(shell, event, tx);
}

fn told(is_it: impl Fn(PowerChange) -> bool) -> Vec<SystemTime> {
    TOLD.lock().unwrap().iter().filter(|(_, change)| is_it(*change)).map(|(at, _)| *at).collect()
}

/// A sign-in that is to be renewed and an automation that is due meanwhile wait for nothing but the wake, and the
/// engine with the code of a plugin in it is not taken for one that hangs: its chat goes on.
fn sleeps(home: &Path) {
    let world = world(home);
    let own = SystemClock::default();
    let by = NOW - own.now_utc().epoch_millis();
    let clock = Arc::new(Ahead { own, by });
    // A sign-in is renewed when a third of its time is left.
    let due_after = i64::try_from(DUE_AFTER.as_secs()).unwrap();
    world.platform.state().tokens_end = Some(NOW / 1000 + due_after * 3 / 2);
    let composed = world.compose_by(clock.clone(), world.engine.clone(), world.root.claim());
    let host = composed.desktop_host(world.config(Some(world.directory())));
    let plugin = plugin::install_plugin(&world, &host);
    let session = begins_a_chat(&world, &host, &[]);
    world.platform.state().tokens_end = None;
    plugin::loads(&world, &host, &plugin);
    host.upsert_automation(AutomationTask {
        id: AutomationId::new("brief").unwrap(),
        name: String::from("brief"),
        prompt: String::from("write the brief"),
        enabled: true,
        schedule: ScheduleSpec::Interval { every_minutes: 60 },
        catch_up: CatchUpPolicy::RunOnceOnWake,
        anchor: UtcTimestamp::from_epoch_millis(clock.now_utc().epoch_millis() + due_after * 1000 - 3_600_000),
        next_due: None,
    })
    .unwrap();

    let mut app = host.open_window(Surface::Conversation).app("Code Puppy (test)");
    WINDOW.set(app.on_power.replace(is_told).expect("the window hears of the sleep")).unwrap();
    let home = home.to_path_buf();
    let used = move |window: &Window<WindowShell>| {
        window.screen.is_alone(&home, &world.root.path);
        // A window opens a chat once it has its folder.
        wait("the chat", SOON, || {
            let chat = session.clone();
            window.ask(|shell, _| shell.host().open_chat_session(shell.window(), Some(chat)).ok())
        });
        let runs = || window.ask(|shell, _| runs_of(shell.host()));
        let (issued, starts) = (world.platform.state().issued, world.engine.start_count());
        assert!(runs().is_empty(), "nothing is due yet");

        // The engine sleeps as well: it answers nothing and gives no sign of life.
        world.engine.state().hung = true;
        println!("the computer goes to sleep; wake it after {NIGHT:?}");
        said("/usr/bin/pmset", &["sleepnow"]);
        let slept = wait("the sleep", SOON, || told(|change| change == PowerChange::WillSleep).first().copied());
        // This stands still with the computer. It may wake for a moment before, with a dark screen.
        let woke = wait("a wake late enough", BY_THEN / 2, || {
            let wakes = told(|change| matches!(change, PowerChange::Woke { .. }));
            if !wakes.is_empty() {
                world.engine.state().hung = false;
            }
            wakes.into_iter().find(|woke| woke.duration_since(slept).is_ok_and(|night| night >= NIGHT))
        });
        println!("it slept for {:?}", woke.duration_since(slept).unwrap());

        let run = wait("the automation", AT_ONCE, || runs().into_iter().next());
        let late = run.started_at.epoch_millis() - clock.at(woke);
        println!("the automation began {late} ms after the wake");
        assert!((-1000..10_000).contains(&late));
        wait("the renewal of the sign-in", AT_ONCE, || (world.platform.state().issued > issued).then_some(()));

        // Longer than an engine may be silent.
        thread::sleep(Duration::from_secs(40));
        assert_eq!(world.engine.state().ended_hung, []);
        assert_eq!(world.engine.start_count(), starts, "the engine that slept is still the one");
        world.engine.say(session.as_str(), ANSWER);
        window.shows(ANSWER);
        assert_eq!((runs().len(), world.engine.prompts_of(ASKED)), (1, 1));
        world.nothing_left_this_computer();
    };
    runs_while(ASLEEP, app, used, |_| {});
}

// ── a new start of a packaged application ───────────────────────────────────────────────────

/// The user chooses to restart the packaged application. It ends, and the system opens it once more in the same
/// home. Both have the driver in them, the second because its bundle says so.
fn is_opened_again(home: &Path) {
    let given = std::env::var_os(CANDIDATE_APP).expect("CODEPUPPY_CANDIDATE_APP names the packaged application");
    screen::make_driver(home);
    let app = home.join("Restart.app");
    let path = app.to_str().unwrap();
    said("/usr/bin/ditto", &[given.to_str().unwrap(), path]);
    let list = app.join("Contents/Info.plist");
    let list = list.to_str().unwrap();
    let identifier = format!("{IDENTIFIER}.restart");
    said("/usr/bin/plutil", &["-replace", "CFBundleIdentifier", "-string", &identifier, list]);
    let mut driver: serde_json::Map<String, Value> =
        screen::driver_at(home, "again").into_iter().map(|(name, value)| (name.to_owned(), json!(value))).collect();
    driver.insert(OFFLINE.to_owned(), json!("1"));
    said("/usr/bin/plutil", &["-insert", "LSEnvironment", "-json", &Value::Object(driver).to_string(), list]);
    said("/usr/bin/codesign", &["--force", "--sign", "-", path]);
    let program = said("/usr/bin/plutil", &["-extract", "CFBundleExecutable", "raw", list]);
    let program = app.join("Contents/MacOS").join(program);
    let running = || {
        let all = said("/bin/ps", &["-axww", "-o", "pid=,comm="]);
        let ours = all.lines().filter_map(|line| line.trim().split_once(' '));
        let ours = ours.filter(|(_, comm)| Path::new(comm.trim()) == program);
        ours.map(|(process, _)| process.to_owned()).collect::<Vec<_>>()
    };

    let used = || {
        let mut first = screen::driven(home, "first", program.clone());
        let mut first = first.env(OFFLINE, "1").spawn().unwrap();
        let screen = Screen::of_another(home, "first");
        let before = is_ours(&screen, home, &app);
        assert_eq!(running(), [before.to_string()]);
        assert_eq!(screen.ask("menu", json!({ "title": restart() })), json!(true), "the menu has the entry");
        let ended = wait("the end of the first", 2 * SOON, || first.try_wait().unwrap());
        assert!(ended.success(), "{ended}");

        let again = Screen::of_another(home, "again");
        let after = is_ours(&again, home, &app);
        println!("{before} ended, and {after} runs in {}", home.display());
        assert_ne!(before, after);
        assert_eq!(running(), [after.to_string()], "one, and no more than that");
    };
    let passed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(used)).is_ok();
    for left in running() {
        Command::new("/bin/kill").arg(&left).status().unwrap();
        let ends = Instant::now() + SOON;
        while running().contains(&left) && Instant::now() < ends {
            thread::sleep(Duration::from_millis(50));
        }
        Command::new("/bin/kill").args(["-9", &left]).stderr(std::process::Stdio::null()).status().unwrap();
    }
    registers("-u", &app);
    println!("test {PACKAGED} ... {}", if passed { "ok" } else { "FAILED" });
    exit(if passed { 0 } else { 101 });
}

/// Has a program reach nothing but itself.
const OFFLINE: &str = "CODEPUPPY_WINDOW_OFFLINE";

/// The entry of the menu, in the language of a first start.
fn restart() -> &'static str {
    I18nCatalog::new(Locale::ZhCn).text(Message::CommandRelaunch)
}

/// The process behind `screen`, once it has a window and has shown that it is the copy at `app`, in `home`, and
/// reaches neither the key store nor another computer.
fn is_ours(screen: &Screen, home: &Path, app: &Path) -> u64 {
    let facts = screen.facts();
    assert_eq!((&facts["refuses"], &facts["offline"]), (&json!(true), &json!(true)), "{facts}");
    let is_at = |fact: &str, place: &Path| Path::new(facts[fact].as_str().unwrap()).canonicalize().unwrap() == place;
    assert!(is_at("home", home) && is_at("bundle", app), "{facts}");
    screen.first_window();
    facts["process"].as_u64().unwrap()
}
