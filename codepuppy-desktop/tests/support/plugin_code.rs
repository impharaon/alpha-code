//! A plugin with code of its own in the engine of a [`World`], which only says what a real one would.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use codepuppy_contracts::entities::PackageId;
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_desktop::DesktopHost;
use codepuppy_desktop::application::AskingEngine;
use codepuppy_engine::sidecar_wire::{
    HostCodeBeginReply, HostCodeBeginRequest, HostCodeDigest, HostCodeOutcome, HostCodeRequestId, HostCodeSettleRequest,
};
use codepuppy_engine::{HostReply, SidecarInbound};
use serde_json::Value;

use crate::entrypoints::World;
use crate::packages::{PLUGIN_ENTRY, host_code, install, pid};

/// Installs the plugin the user agreed to.
pub fn install_plugin(world: &World, host: &DesktopHost) -> PackageId {
    install_plugin_called(world, host, "guard")
}

/// Installs a plugin called `name`, to which the user agreed.
pub fn install_plugin_called(world: &World, host: &DesktopHost, name: &str) -> PackageId {
    let definition = host_code(name);
    host.install_package(&install(&definition, false, true)).unwrap();
    let snapshot = std::fs::read(world.root.compose().runtime_snapshot.path()).unwrap();
    let snapshot: Value = serde_json::from_slice(&snapshot).unwrap();
    let mut packages = snapshot["packages"].as_array().unwrap().iter();
    let load = packages.find(|package| package["packageId"] == definition["id"]).unwrap();
    let load = Path::new(load["entries"][0]["hostCode"]["loadTarget"].as_str().unwrap());
    std::fs::create_dir_all(load).unwrap();
    std::fs::write(load.join("server.mjs"), "export default async () => ({})").unwrap();
    pid(definition["id"].as_str().unwrap())
}

/// The engine that runs now begins to load the code of `plugin`.
pub fn begins_to_load(world: &World, host: &DesktopHost, plugin: &PackageId) -> HostCodeBeginReply {
    begins_to_load_in(world, host, plugin, world.engine.start_count())
}

/// The engine that was started as the `count`th begins to load the code of `plugin`.
pub fn begins_to_load_in(world: &World, host: &DesktopHost, plugin: &PackageId, count: usize) -> HostCodeBeginReply {
    let load = HostCodeBeginRequest {
        request_id: asked_anew(),
        package_id: plugin.clone(),
        scope_key: String::new(),
        entry_id: PLUGIN_ENTRY.into(),
        directory: world.directory(),
        digest: HostCodeDigest::Pinned { runtime_digest: Sha256Digest::hash_bytes(b"guard runtime") },
    };
    match asks(world, host, count, &SidecarInbound::HostCodeBegin(load)) {
        HostReply::HostCodeBegin(reply) => reply,
        other => panic!("{other:?}"),
    }
}

/// It has loaded it.
pub fn loads(world: &World, host: &DesktopHost, plugin: &PackageId) {
    let HostCodeBeginReply::Admitted(attempt_id) = begins_to_load(world, host, plugin) else {
        panic!("it is held back")
    };
    let loaded =
        HostCodeSettleRequest { request_id: asked_anew(), attempt_id, outcome: HostCodeOutcome::SetupComplete };
    let loaded = asks(world, host, world.engine.start_count(), &SidecarInbound::HostCodeSettle(loaded));
    let HostReply::HostCodeSettle(reply) = loaded else { panic!() };
    assert!(reply.ok, "the engine undoes it");
}

/// Every question has an id of its own (`randomUUID` of `packages/ext/host/main/host-code-requester.ts`).
fn asked_anew() -> HostCodeRequestId {
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    HostCodeRequestId::new(format!("load{}", ASKED.fetch_add(1, Ordering::Relaxed))).unwrap()
}

fn asks(world: &World, host: &DesktopHost, count: usize, question: &SidecarInbound) -> HostReply {
    let start = world.engine.state().starts[count - 1].clone();
    let engine = AskingEngine { generation: start.generation, account_epoch: start.account_epoch, fence: None };
    host.sidecar_answers().answer(&engine, question).unwrap()
}
