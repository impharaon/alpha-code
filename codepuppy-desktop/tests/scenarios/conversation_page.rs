//! Scenario (§6.10, §6.14): the conversation page as a user has it, in real windows of the Production
//! desktop over an engine that speaks its own HTTP protocol. What was typed and not sent is there after a
//! restart and in a second window.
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

use std::path::PathBuf;

use codepuppy_contracts::entities::SessionId;
use codepuppy_contracts::layout::LayoutKey;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_ui::host::{Env, Runtime};
use codepuppy_workspace::ClearPhase;
use entrypoints::*;
use feature_conversation::{COMPOSER, NEW_CHAT};
use feature_settings::FeatureAction as SettingsAction;
use production::poll_until;
use support::*;

fn window(host: &DesktopHost) -> Runtime<WindowShell> {
    opened(host.open_window(Surface::Conversation).headless(VIEWPORT, Env::new(false, 2.0)))
}

/// Shows the past chat `session` in the window of `rt`.
fn go_back_to(host: &DesktopHost, rt: &mut Runtime<WindowShell>, session: &str) {
    host.open_chat_session(id_of(rt), Some(SessionId::new(session).unwrap())).unwrap();
    refresh(rt);
}

/// Sends `text` and lets its turn end. Returns the session it went to.
fn sent(world: &World, rt: &mut Runtime<WindowShell>, text: &str) -> String {
    let session = send(world, rt, text);
    world.engine.end_turn(&session);
    until(rt, "the end of the turn", |rt| node(rt, "conversation/stop").is_none());
    session
}

/// Ends the run of `host`, as closing the application does.
fn quit(host: DesktopHost, windows: Vec<Runtime<WindowShell>>) {
    host.shutdown(PATIENCE);
    drop((windows, host));
}

/// Where the texts that were not sent are kept.
fn kept_texts(world: &World) -> PathBuf {
    world.root.compose().layout.path(LayoutKey::State).join("drafts.json")
}

/// What was typed in a chat and in a new one is in both after a restart, once: another new chat starts
/// empty. What was sent before does not come back.
#[test]
fn a_text_that_was_not_sent_is_there_after_a_restart() {
    let world = World::new("chat-drafts-restart");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = sent(&world, &mut rt, "the first message");
    fill(&mut rt, COMPOSER, "half a thought");
    press(&mut rt, NEW_CHAT);
    assert_eq!(value(&rt, COMPOSER), "");
    fill(&mut rt, COMPOSER, "a new idea");
    quit(host, vec![rt]);

    let host = world.start();
    let mut rt = window(&host);
    assert_eq!(value(&rt, COMPOSER), "a new idea");
    go_back_to(&host, &mut rt, &session);
    assert_eq!(value(&rt, COMPOSER), "half a thought");
    let another = window(&host);
    assert_eq!(value(&another, COMPOSER), "", "the text is in one new chat");

    // Both went out or were taken away: nothing of them is there the next time.
    press(&mut rt, "conversation/send");
    until(&mut rt, "the turn", |_| world.engine.prompts_of("half a thought") > 0);
    until(&mut rt, "the empty field", |rt| value(rt, COMPOSER).is_empty());
    press(&mut rt, NEW_CHAT);
    assert_eq!(value(&rt, COMPOSER), "a new idea");
    empty(&mut rt, COMPOSER);
    quit(host, vec![rt, another]);

    let host = world.start();
    let mut rt = window(&host);
    assert_eq!(value(&rt, COMPOSER), "");
    go_back_to(&host, &mut rt, &session);
    assert_eq!(value(&rt, COMPOSER), "");
    quit(host, vec![rt]);
    world.nothing_left_this_computer();
}

/// A second window that opens a chat has what was typed there, and what is typed in it later is its own.
#[test]
fn a_second_window_has_the_text_that_was_not_sent() {
    let world = World::new("chat-drafts-window");
    let host = world.start();
    let mut first = window(&host);
    ready_to_chat(&world, &mut first, "acct_a");
    let session = sent(&world, &mut first, "the first message");
    fill(&mut first, COMPOSER, "half a thought");

    let mut second = window(&host);
    go_back_to(&host, &mut second, &session);
    assert_eq!(value(&second, COMPOSER), "half a thought");
    empty(&mut second, COMPOSER);
    refresh(&mut first);
    assert_eq!(value(&first, COMPOSER), "half a thought");
    press(&mut second, NEW_CHAT);
    go_back_to(&host, &mut second, &session);
    assert_eq!(value(&second, COMPOSER), "", "what was taken away does not come back");

    // The window a new chat was written in is closed: the next one goes on with it.
    fill(&mut first, COMPOSER, " more");
    press(&mut first, NEW_CHAT);
    fill(&mut first, COMPOSER, "a new idea");
    host.close_window(id_of(&first));
    let third = window(&host);
    assert_eq!(value(&third, COMPOSER), "a new idea");
    quit(host, vec![first, second, third]);
}

/// The message that waits for an engine as the application quits was never sent: its text is there again.
#[test]
fn a_message_that_did_not_go_out_is_a_text_that_was_not_sent() {
    let world = World::new("chat-drafts-unsent");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    world.engine.crash();
    world.engine.state().broken = true;
    fill(&mut rt, COMPOSER, "said to nobody");
    press(&mut rt, "conversation/send");
    until(&mut rt, "the text again", |rt| host_of(rt).pending_background_jobs() == 0);
    assert_eq!(value(&rt, COMPOSER), "said to nobody");
    quit(host, vec![rt]);

    world.engine.state().broken = false;
    let host = world.start();
    let rt = window(&host);
    assert_eq!(value(&rt, COMPOSER), "said to nobody");
    quit(host, vec![rt]);
}

/// What cannot be read there is none, and typing goes on; a data clear leaves nothing of it.
#[test]
fn damaged_and_cleared_texts_are_none() {
    let world = World::new("chat-drafts-damaged");
    let kept = kept_texts(&world);
    std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
    std::fs::write(&kept, b"{\"v\":1,\"newChat\":").unwrap();
    let host = world.start();
    let mut rt = window(&host);
    assert_eq!(value(&rt, COMPOSER), "");
    fill(&mut rt, COMPOSER, "a new idea");
    quit(host, vec![rt]);

    let host = world.start();
    let rt = window(&host);
    assert_eq!(value(&rt, COMPOSER), "a new idea");
    assert!(kept.is_file());
    host.settings_action(id_of(&rt), SettingsAction::ClearData).unwrap();
    poll_until(&host, "the clear", |host| matches!(host.clear_phase(), ClearPhase::Completed { .. }));
    quit(host, vec![rt]);
    assert!(!kept.exists(), "the clear leaves nothing behind");

    let host = world.start();
    let rt = window(&host);
    assert_eq!(value(&rt, COMPOSER), "");
    quit(host, vec![rt]);
}
