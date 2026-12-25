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
#[path = "../support/production.rs"]
mod production;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use codepuppy_contracts::entities::{InstallScope, PackageId};
use codepuppy_contracts::layout::LayoutKey;
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_desktop::application::AskingEngine;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_engine::sidecar_wire::{
    HostCodeBeginReply, HostCodeBeginRequest, HostCodeDigest, HostCodeError, HostCodeOutcome, HostCodeRequestId,
    HostCodeSettleRequest,
};
use codepuppy_engine::{HostReply, SidecarInbound};
use codepuppy_extensions::governance::PackageRuntimeState;
use codepuppy_ui::host::{Env, Runtime};
use codepuppy_ui::{I18nCatalog, Locale, Message};
use entrypoints::*;
use packages::{PLUGIN_ENTRY, host_code, install, pid};
use serde_json::Value;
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
        let definition = host_code("guard");
        host.install_package(&install(&definition, false, true)).unwrap();
        let snapshot = std::fs::read(world.root.compose().runtime_snapshot.path()).unwrap();
        let snapshot: Value = serde_json::from_slice(&snapshot).unwrap();
        let loads = snapshot["packages"].as_array().unwrap().iter();
        let load = loads.into_iter().find(|package| package["packageId"] == definition["id"]).unwrap();
        let load = Path::new(load["entries"][0]["hostCode"]["loadTarget"].as_str().unwrap());
        std::fs::create_dir_all(load).unwrap();
        std::fs::write(load.join("server.mjs"), "export default async () => ({})").unwrap();
        ready_to_chat(&world, &mut rt, "acct_a");
        let plugin = pid(definition["id"].as_str().unwrap());
        Self { world, host, rt, plugin }
    }

    /// The engine that runs now begins to load the plugin.
    fn begins(&self) -> HostCodeBeginReply {
        let load = HostCodeBeginRequest {
            request_id: HostCodeRequestId::new("load").unwrap(),
            package_id: self.plugin.clone(),
            scope_key: String::new(),
            entry_id: PLUGIN_ENTRY.into(),
            directory: self.world.directory(),
            digest: HostCodeDigest::Pinned { runtime_digest: Sha256Digest::hash_bytes(b"guard runtime") },
        };
        match self.asks(&SidecarInbound::HostCodeBegin(load)) {
            HostReply::HostCodeBegin(reply) => reply,
            other => panic!("{other:?}"),
        }
    }

    /// It has loaded it.
    fn loads(&self) {
        let HostCodeBeginReply::Admitted(attempt_id) = self.begins() else { panic!("it is held back") };
        let request_id = HostCodeRequestId::new("loaded").unwrap();
        let loaded = HostCodeSettleRequest { request_id, attempt_id, outcome: HostCodeOutcome::SetupComplete };
        let HostReply::HostCodeSettle(reply) = self.asks(&SidecarInbound::HostCodeSettle(loaded)) else { panic!() };
        assert!(reply.ok);
    }

    fn asks(&self, question: &SidecarInbound) -> HostReply {
        let start = self.world.engine.state().starts.last().unwrap().clone();
        let engine = AskingEngine { generation: start.generation, account_epoch: start.account_epoch, fence: None };
        self.host.sidecar_answers().answer(&engine, question).unwrap()
    }

    /// `millis` pass, in which the application goes on by itself.
    fn passes(&mut self, millis: u32) {
        for _ in 0..millis / LOOK {
            self.world.clock.advance_millis(LOOK);
            self.host.poll_background();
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
        let world = &self.world;
        until(&mut self.rt, "the end of the engine", |_| world.engine.state().ended_hung.len() == ended + 1);
        assert!(!world.engine.state().hung);
    }

    fn is_held_back(&self) -> bool {
        let state = self.host.package_state(&self.plugin, &InstallScope::Global);
        matches!(state, Some(PackageRuntimeState::Quarantined(_)))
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

    /// How the ledger has the last load of the plugin.
    fn standing(&self) -> String {
        let ledger = self.world.root.path.join(codepuppy_storage::relative_path(LayoutKey::PackagesDb));
        let asked = "SELECT phase FROM host_code_attempts ORDER BY started_at DESC LIMIT 1";
        let read = Command::new("/usr/bin/sqlite3").arg("-readonly").arg(ledger).arg(asked).output().unwrap();
        assert!(read.status.success(), "{read:?}");
        String::from_utf8(read.stdout).unwrap().trim().to_owned()
    }

    fn quits(self) {
        self.host.shutdown(PATIENCE);
        self.world.nothing_left_this_computer();
    }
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
    until(&mut desk.rt, "the plugin that is held back", |rt| {
        let state = host_of(rt).package_state(&pid("acme:guard"), &InstallScope::Global);
        matches!(state, Some(PackageRuntimeState::Quarantined(_)))
    });
    assert!(desk.page_names_it(), "{:?}", drawn(&desk.rt));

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
    let world = &desk.world;
    until(&mut desk.rt, "the end of the engine", |_| world.engine.state().ended_hung.len() == 1);
    assert!(desk.is_held_back() && desk.page_names_it());
    assert_eq!(send(&desk.world, &mut desk.rt, NEXT), session);
    assert_eq!(desk.begins(), HostCodeBeginReply::Refused(HostCodeError::Quarantined));
    assert_eq!((desk.world.engine.prompts_of(ASKED), desk.ended()), (1, 1));
    desk.quits();
}

#[test]
fn an_engine_that_lives_or_slept_with_the_computer_is_left_alone() {
    let mut desk = Desk::new("plugin-lives");
    desk.loads();
    let session = send(&desk.world, &mut desk.rt, ASKED);
    let starts = desk.world.engine.start_count();
    assert_eq!(desk.standing(), "active");
    desk.passes(600_000);
    refresh(&mut desk.rt);
    assert_eq!(desk.standing(), "healthy");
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
