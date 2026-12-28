//! Scenario (`plugin-api-execution`): the code of a plugin does not return, and with it every chat of the engine it
//! runs in stands still. The application notices it, ends that engine and goes on with another. Code that keeps doing
//! so is held back as after crashes, the page says so and has the button that lets it load again, and nothing that was
//! sent goes out twice. An engine that lives, or slept with the computer, is left alone.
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
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use codepuppy_contracts::entities::{InstallScope, PackageId};
use codepuppy_contracts::layout::LayoutKey;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_engine::sidecar_wire::{HostCodeBeginReply, HostCodeError};
use codepuppy_extensions::standing::PackageRuntimeState;
use codepuppy_ui::host::{Env, Runtime};
use codepuppy_ui::{I18nCatalog, Locale, Message};
use entrypoints::*;
use feature_account::FeatureAction as AccountAction;
use plugin::{begins_to_load, begins_to_load_in, install_plugin, install_plugin_called, loads};
use support::*;

const ASKED: &str = "sum up the notes";
const NEXT: &str = "go on";
/// How often a host looks at its engines.
const LOOK: u32 = 5_000;

/// A chat in its window, in an engine that is to load the code of one plugin.
struct Desk {
    world: World,
    host: DesktopHost,
    rt: Runtime<WindowShell>,
    plugin: PackageId,
}

impl Desk {
    fn new(name: &str) -> Self {
        let world = World::new(name);
        let host = world.start();
        let mut rt = opened(host.open_window(Surface::Conversation).headless(VIEWPORT, Env::new(false, 2.0)));
        let plugin = install_plugin(&world, &host);
        ready_to_chat(&world, &mut rt, "acct_a");
        Self { world, host, rt, plugin }
    }

    /// The engine that runs now begins to load the plugin.
    fn begins(&self) -> HostCodeBeginReply {
        begins_to_load(&self.world, &self.host, &self.plugin)
    }

    /// It has loaded it.
    fn loads(&self) {
        loads(&self.world, &self.host, &self.plugin);
    }

    /// `millis` pass, in which the application goes on by itself.
    fn passes(&mut self, millis: u32) {
        for _ in 0..millis / LOOK {
            self.world.clock.advance_millis(LOOK);
            // A look that finds the packages in use is made again with the next poll, and a window polls all the time.
            for _ in 0..5 {
                self.host.poll_background();
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        self.rt.invalidate();
        self.rt.frame(1.0 / 60.0);
    }

    fn hangs(&self) {
        self.world.engine.state().hung = true;
    }

    /// How many engines were ended because they hung.
    fn ended(&self) -> usize {
        self.world.engine.state().ended_hung.len()
    }

    /// The engine hangs now. It is ended after half a minute, and no sooner.
    #[track_caller]
    fn hangs_and_is_ended(&mut self) {
        let ended = self.ended();
        self.hangs();
        self.passes(25_000);
        std::thread::sleep(Duration::from_millis(50));
        self.host.poll_background();
        assert_eq!(self.ended(), ended, "it may only be slow");
        self.passes(10_000);
        self.is_ended(ended + 1);
        assert!(!self.world.engine.state().hung);
    }

    /// The host has ended `count` engines that hung, and shows what came of that.
    #[track_caller]
    fn is_ended(&mut self, count: usize) {
        let world = &self.world;
        until(&mut self.rt, "the end of the engine", |_| world.engine.state().ended_hung.len() == count);
        // Whom it is put down to is recorded as it ends, and shown with the next look.
        self.host.poll_background();
        self.host.flush_background();
    }

    fn is_held_back(&self) -> bool {
        self.holds_back(&self.plugin)
    }

    fn holds_back(&self, plugin: &PackageId) -> bool {
        matches!(self.host.package_state(plugin, &InstallScope::Global), Some(PackageRuntimeState::Quarantined(_)))
    }

    /// The page of the plugin says that it does not start.
    fn page_names_it(&mut self) -> bool {
        go(&mut self.rt, Surface::Customization);
        refresh(&mut self.rt);
        let words = [Message::CustomizationQuarantined, Message::CustomizationWordCrashed];
        let words = words.map(|word| I18nCatalog::new(Locale::EnUs).text(word));
        let is_said = drawn(&self.rt).iter().any(|(_, text)| words.contains(&text.as_str()));
        go(&mut self.rt, Surface::Conversation);
        is_said
    }

    fn quits(self) {
        self.host.shutdown(PATIENCE);
        self.world.nothing_left_this_computer();
    }

    /// The application quits and is started again. When it `is_gone` it went from one moment to the next instead: its
    /// ledger is what it was then.
    fn starts_again(self, is_gone: bool) -> Self {
        let ledger = self.world.root.path.join(codepuppy_storage::relative_path(LayoutKey::PackagesDb));
        let file = |end: &str| PathBuf::from(format!("{}{end}", ledger.display()));
        let then = |end: &str| file(&format!("{end}.then"));
        let kept: Vec<&str> = ["", "-wal"].into_iter().filter(|end| is_gone && file(end).exists()).collect();
        for end in &kept {
            std::fs::copy(file(end), then(end)).unwrap();
        }
        self.host.shutdown(PATIENCE);
        let Self { world, host, rt, plugin } = self;
        drop((rt, host));
        if is_gone {
            for end in ["-wal", "-shm"] {
                std::fs::remove_file(file(end)).ok();
            }
        }
        for end in &kept {
            std::fs::rename(then(end), file(end)).unwrap();
        }
        let host = world.start();
        let mut rt = opened(host.open_window(Surface::Conversation).headless(VIEWPORT, Env::new(false, 2.0)));
        until(&mut rt, "the packages", |rt| host_of(rt).package_state(&plugin, &InstallScope::Global).is_some());
        Self { world, host, rt, plugin }
    }
}

/// How the ledger has the last load of the plugin.
fn standing(world: &World) -> String {
    let ledger = world.root.path.join(codepuppy_storage::relative_path(LayoutKey::PackagesDb));
    let asked = "SELECT phase FROM host_code_attempts ORDER BY started_at DESC LIMIT 1";
    let read = Command::new("/usr/bin/sqlite3").arg("-readonly").arg(ledger).arg(asked).output().unwrap();
    assert!(read.status.success(), "{read:?}");
    String::from_utf8(read.stdout).unwrap().trim().to_owned()
}

/// The ledger refuses from now on how a load goes on, or takes it again.
fn refuses(world: &World, it_does: bool) {
    let ledger = world.root.path.join(codepuppy_storage::relative_path(LayoutKey::PackagesDb));
    let change = match it_does {
        true => {
            "CREATE TRIGGER refuses BEFORE UPDATE OF phase ON host_code_attempts BEGIN SELECT RAISE(ABORT, 'no'); END"
        }
        false => "DROP TRIGGER refuses",
    };
    let done =
        Command::new("/usr/bin/sqlite3").args(["-cmd", ".timeout 5000"]).arg(ledger).arg(change).output().unwrap();
    assert!(done.status.success(), "{done:?}");
}

/// `act` goes on while the list the engines read cannot be written, as on a full disk.
fn without_the_list(world: &World, act: impl FnOnce()) {
    let list = world.root.compose().runtime_snapshot.path().to_path_buf();
    let then = list.with_extension("then");
    std::fs::rename(&list, &then).unwrap();
    std::fs::create_dir(&list).unwrap();
    std::fs::write(list.join("held"), "").unwrap();
    act();
    std::fs::remove_dir_all(&list).unwrap();
    std::fs::rename(&then, &list).unwrap();
}

#[test]
fn plugin_code_that_does_not_return_ends_its_engine_and_is_held_back_the_second_time() {
    let mut desk = Desk::new("plugin-hangs");
    desk.loads();
    let session = send(&desk.world, &mut desk.rt, ASKED);
    desk.hangs_and_is_ended();
    assert!(!desk.is_held_back() && !desk.page_names_it(), "once can be an accident, as with a crash");

    // The chat goes on in another engine, which loads the plugin again.
    assert_eq!(send(&desk.world, &mut desk.rt, NEXT), session);
    desk.loads();
    desk.hangs_and_is_ended();
    assert!(desk.is_held_back() && desk.page_names_it(), "{:?}", drawn(&desk.rt));

    assert_eq!(send(&desk.world, &mut desk.rt, "and now"), session);
    assert_eq!(desk.begins(), HostCodeBeginReply::Refused(HostCodeError::Quarantined));
    desk.world.engine.say(&session, "They are about the plan");
    until(&mut desk.rt, "the answer", |rt| shows(rt, "They are about the plan"));
    for sent in [ASKED, NEXT, "and now"] {
        assert_eq!(desk.world.engine.prompts_of(sent), 1, "{sent}");
    }
    assert_eq!(desk.ended(), 2);
    desk.quits();
}

/// While it is loaded there is nobody else to blame, so it is held back at once. The other way to never return is to
/// leave the engine waiting for the end of the loading, which holds up the chats of its folder only.
#[test]
fn plugin_code_that_never_ends_loading_is_held_back_at_once() {
    let mut desk = Desk::new("plugin-hangs-loading");
    assert!(matches!(desk.begins(), HostCodeBeginReply::Admitted(_)));
    desk.hangs_and_is_ended();
    assert!(desk.is_held_back() && desk.page_names_it());
    desk.quits();

    let mut desk = Desk::new("plugin-loads-forever");
    let session = send(&desk.world, &mut desk.rt, ASKED);
    assert!(matches!(desk.begins(), HostCodeBeginReply::Admitted(_)));
    desk.passes(55_000);
    assert!(!desk.is_held_back() && desk.ended() == 0, "it may only be slow");
    desk.passes(10_000);
    desk.is_ended(1);
    assert!(desk.is_held_back() && desk.page_names_it());
    assert_eq!(send(&desk.world, &mut desk.rt, NEXT), session);
    assert_eq!(desk.begins(), HostCodeBeginReply::Refused(HostCodeError::Quarantined));
    assert_eq!((desk.world.engine.prompts_of(ASKED), desk.ended()), (1, 1));
    desk.quits();
}

/// The button that lets it load again does so once that is on record, also while the list the engines read cannot be
/// written: the page, whoever admits a load and the next start go by the same. Nor does it come back that the plugin
/// broke, where the ledger had not taken that yet.
#[test]
fn a_plugin_the_ledger_lets_load_again_may_do_so_everywhere() {
    let seen = [true, false].map(|is_on_record| {
        let mut desk = Desk::new(&format!("plugin-again-{is_on_record}"));
        assert!(matches!(desk.begins(), HostCodeBeginReply::Admitted(_)));
        if !is_on_record {
            refuses(&desk.world, true);
        }
        desk.hangs_and_is_ended();
        if !is_on_record {
            refuses(&desk.world, false);
        }
        let stands_at = if is_on_record { "failed" } else { "importing" };
        assert_eq!((standing(&desk.world).as_str(), desk.is_held_back()), (stands_at, true));
        let Desk { world, rt, plugin, .. } = &mut desk;
        go(rt, Surface::Customization);
        without_the_list(world, || {
            open_installed(rt, plugin);
            press(rt, "customization/detail:reset");
        });
        go(rt, Surface::Conversation);

        // The list is written with whatever changes next.
        desk.passes(LOOK);
        install_plugin_called(&desk.world, &desk.host, "notes");
        send(&desk.world, &mut desk.rt, NEXT);
        let is_admitted = matches!(desk.begins(), HostCodeBeginReply::Admitted(_));
        let now = (desk.is_held_back(), desk.page_names_it(), is_admitted);
        let desk = desk.starts_again(false);
        let next_time = desk.is_held_back();
        desk.quits();
        (now, next_time)
    });
    assert_eq!(seen, [((false, false, true), false); 2]);
}

/// Another one that had loaded is in the same engine and ends with it. It is not to blame, nor taken for one that went
/// down with the application when that is started the next time.
#[test]
fn a_plugin_beside_one_that_never_ends_loading_is_not_held_back() {
    let mut desk = Desk::new("plugin-beside");
    let other = install_plugin_called(&desk.world, &desk.host, "notes");
    loads(&desk.world, &desk.host, &other);
    assert!(matches!(desk.begins(), HostCodeBeginReply::Admitted(_)));
    desk.passes(65_000);
    desk.is_ended(1);
    let held_back = |desk: &Desk| [&desk.plugin, &other].map(|plugin| desk.holds_back(plugin));
    assert_eq!(held_back(&desk), [true, false]);
    let desk = desk.starts_again(false);
    assert_eq!(held_back(&desk), [true, false]);
    desk.quits();
}

/// `engineRestart`, `quit`: the ledger says of a load how it ended. With an engine the host had end it ended as planned,
/// and nothing is held against the plugin for that.
#[test]
fn a_load_ends_as_planned_with_an_engine_that_was_to_end() {
    let restarts: fn(&mut Desk) = |desk| desk.host.restart_engine(id_of(&desk.rt));
    let signs_out: fn(&mut Desk) = |desk| {
        let epoch = desk.host.account_snapshot().unwrap().epoch;
        desk.host.account_action(id_of(&desk.rt), AccountAction::SignOut { epoch }).unwrap();
    };
    let needs_none: fn(&mut Desk) = |desk| {
        let Desk { world, rt, .. } = desk;
        until(rt, "the idle stop", |_| {
            world.clock.advance_millis(60_000);
            standing(world) == "planned-stop"
        });
    };
    for (what, ends) in [("restarted", restarts), ("signed-out", signs_out), ("unused", needs_none)] {
        let mut desk = Desk::new(&format!("plugin-{what}"));
        desk.loads();
        ends(&mut desk);
        let Desk { world, rt, .. } = &mut desk;
        until(rt, what, |_| standing(world) == "planned-stop");
        assert!(!desk.is_held_back(), "{what}");
        desk.quits();
    }

    // Nobody is there to say it later, and the next start takes a load that is under way for one that went down with the
    // application. The engine that is to end may go on for some seconds, but begins no other, had it begun one or none.
    for has_begun in [true, false] {
        let desk = Desk::new(&format!("plugin-quit-{has_begun}"));
        assert!(!has_begun || matches!(desk.begins(), HostCodeBeginReply::Admitted(_)));
        desk.host.shutdown(PATIENCE);
        assert!(!has_begun || standing(&desk.world) == "planned-stop");
        assert_eq!(desk.begins(), HostCodeBeginReply::Refused(HostCodeError::RuntimeUnavailable));
        let desk = desk.starts_again(false);
        assert_eq!((standing(&desk.world).as_str(), desk.is_held_back()), ("planned-stop", false));
        desk.quits();
    }
}

/// `engineRestart`, `quit`: the application is gone from one moment to the next, and nobody can say what broke. Like the
/// released client (`incompleteStart`) it holds a plugin back at the next start that was loading then, or had loaded for
/// less than a minute.
#[test]
fn a_load_that_went_down_with_the_application_is_held_back_at_the_next_start() {
    let begins: fn(&mut Desk) = |desk| assert!(matches!(desk.begins(), HostCodeBeginReply::Admitted(_)));
    let loads: fn(&mut Desk) = |desk| desk.loads();
    let lives: fn(&mut Desk) = |desk| {
        desk.loads();
        desk.passes(100_000);
    };
    let ways = [("importing", begins, true), ("active", loads, true), ("healthy", lives, false)];
    for (stood_at, comes_to_it, is_held_back) in ways {
        let mut desk = Desk::new(&format!("plugin-gone-{stood_at}"));
        comes_to_it(&mut desk);
        assert_eq!(standing(&desk.world), stood_at);
        let mut desk = desk.starts_again(true);
        let stands_at = if is_held_back { "failed" } else { stood_at };
        assert_eq!((standing(&desk.world).as_str(), desk.is_held_back()), (stands_at, is_held_back), "{stood_at}");
        assert_eq!(desk.page_names_it(), is_held_back, "{stood_at}");
        desk.quits();
    }
}

/// The ledger may refuse how a load went, as while something else is at it. It is told again until it has it, so that
/// the next start takes no plugin that works for one that went down with the application.
#[test]
fn how_a_load_went_is_told_again_until_the_ledger_has_it() {
    let lives: fn(&mut Desk) = |desk| desk.passes(100_000);
    let breaks: fn(&mut Desk) = |desk| desk.world.engine.crash();
    let restarts: fn(&mut Desk) = |desk| {
        desk.host.restart_engine(id_of(&desk.rt));
        desk.host.flush_background();
    };
    // Nor does an engine that is to end load anything more.
    let asks_late: fn(&mut Desk) = |desk| {
        let count = desk.world.engine.start_count();
        desk.host.restart_engine(id_of(&desk.rt));
        desk.host.flush_background();
        let late = begins_to_load_in(&desk.world, &desk.host, &desk.plugin, count);
        assert_eq!(late, HostCodeBeginReply::Refused(HostCodeError::RuntimeUnavailable));
    };
    let ways = [
        ("active", lives, "healthy"),
        ("active", breaks, "failed"),
        ("active", restarts, "planned-stop"),
        ("importing", asks_late, "planned-stop"),
    ];
    let seen = ways.map(|(stands_at, goes, ends)| {
        let mut desk = Desk::new(&format!("plugin-untold-{stands_at}-{ends}"));
        if stands_at == "active" {
            desk.loads();
        }
        refuses(&desk.world, true);
        goes(&mut desk);
        let stood_at = standing(&desk.world);
        refuses(&desk.world, false);
        for _ in 0..20 {
            if standing(&desk.world) != ends {
                desk.passes(LOOK);
            }
        }
        // The application is gone from one moment to the next.
        let desk = desk.starts_again(true);
        let seen = (stood_at, standing(&desk.world), desk.is_held_back());
        desk.quits();
        seen
    });
    assert_eq!(seen, ways.map(|(stands_at, _, ends)| (stands_at.to_owned(), ends.to_owned(), false)));
}

/// An engine undoes a plugin nobody took in as loaded. It keeps the one it has, whatever the ledger says of it.
#[test]
fn an_engine_keeps_what_it_loaded_though_the_ledger_refuses_it() {
    let mut desk = Desk::new("plugin-untold");
    refuses(&desk.world, true);
    desk.loads();
    assert_eq!((standing(&desk.world).as_str(), desk.is_held_back()), ("importing", false));
    refuses(&desk.world, false);
    desk.passes(LOOK);
    let Desk { world, rt, .. } = &mut desk;
    until(rt, "that it is on record", |_| standing(world) == "active");
    desk.quits();
}

#[test]
fn plugin_code_in_an_engine_that_keeps_breaking_is_held_back_the_second_time() {
    let mut desk = Desk::new("plugin-breaks");
    for is_held_back in [false, true] {
        desk.loads();
        let starts = desk.world.engine.start_count();
        desk.world.engine.crash();
        let Desk { world, rt, .. } = &mut desk;
        until(rt, "that it is on record", |_| standing(world) == "failed");
        assert_eq!(world.engine.start_count(), starts, "it is recorded before another one can start");
        until(rt, "the next engine", |_| {
            world.clock.advance_millis(1_000);
            world.engine.start_count() > starts
        });
        desk.host.poll_background();
        desk.host.flush_background();
        assert_eq!(desk.is_held_back(), is_held_back);
    }
    assert_eq!(desk.begins(), HostCodeBeginReply::Refused(HostCodeError::Quarantined));
    desk.quits();
}

#[test]
fn an_engine_that_lives_or_slept_with_the_computer_is_left_alone() {
    let mut desk = Desk::new("plugin-lives");
    desk.loads();
    let session = send(&desk.world, &mut desk.rt, ASKED);
    let starts = desk.world.engine.start_count();
    assert_eq!(standing(&desk.world), "active");
    desk.passes(600_000);
    refresh(&mut desk.rt);
    assert_eq!(standing(&desk.world), "healthy");
    // The lid was closed for a night, and nobody told the application.
    desk.world.clock.advance_millis(8 * 3_600_000);
    desk.passes(LOOK);
    // Nor does the engine give a sign of life at once.
    desk.hangs();
    desk.passes(30_000);
    desk.world.engine.state().hung = false;
    desk.passes(60_000);
    std::thread::sleep(Duration::from_millis(50));
    refresh(&mut desk.rt);
    assert_eq!((desk.ended(), desk.world.engine.start_count()), (0, starts));
    desk.world.engine.say(&session, "They are about the plan");
    until(&mut desk.rt, "the answer", |rt| shows(rt, "They are about the plan"));

    // What it is after that counts as ever.
    desk.hangs_and_is_ended();
    assert!(!desk.is_held_back());
    desk.quits();
}
