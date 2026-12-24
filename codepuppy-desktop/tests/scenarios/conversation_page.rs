//! Scenario (§6.10, §6.14): the conversation page as a user has it, in real windows of the Production
//! desktop over an engine that speaks its own HTTP protocol. What was typed and not sent is there after a
//! restart and in a second window. A message of before is edited and sent again, or left as it was.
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
use codepuppy_desktop::bindings::status::WINDOW_ERROR_KEY;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_ui::host::{Env, Key, Mods, Runtime};
use codepuppy_workspace::ClearPhase;
use entrypoints::*;
use feature_conversation::{COMPOSER, NEW_CHAT, REVERTED, REVERTED_DETAIL, STOP, UNDO_EDIT};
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

// ── a message is edited ─────────────────────────────────────────────────────────────────────

/// The texts of the chat a window shows, from the first to the last.
fn rows(rt: &Runtime<WindowShell>) -> Vec<String> {
    let rows = drawn(rt).into_iter();
    rows.filter(|(key, _)| key.starts_with("conversation/item-") && key.ends_with(":body")).map(|row| row.1).collect()
}

/// The button that edits the message `text`.
fn edit_button(rt: &Runtime<WindowShell>, text: &str) -> String {
    let row = drawn(rt).into_iter().find(|(key, said)| key.ends_with(":body") && said == text);
    row.unwrap_or_else(|| panic!("{text} is not on screen: {:?}", drawn(rt))).0.replace(":body", ":edit")
}

/// Asks `question` and has it answered with `answer`. Returns the session.
fn asked(world: &World, rt: &mut Runtime<WindowShell>, question: &str, answer: &str) -> String {
    let session = send(world, rt, question);
    world.engine.say(&session, answer);
    world.engine.end_turn(&session);
    until(rt, answer, |rt| shows(rt, answer) && node(rt, STOP).is_none());
    session
}

fn text_of(rt: &Runtime<WindowShell>, key: &str) -> Option<String> {
    element(rt, key).and_then(|shown| shown.text)
}

const TALK: [&str; 4] = ["what is due on friday", "the report", "and on monday", "the slides"];

/// The chat of [`TALK`], ready for more.
fn talk(world: &World, rt: &mut Runtime<WindowShell>) -> String {
    ready_to_chat(world, rt, "acct_a");
    asked(world, rt, TALK[0], TALK[1]);
    asked(world, rt, TALK[2], TALK[3])
}

/// The text of an old message is in the composer, the chat says what the next one discards, and with that
/// the old end of the chat is gone.
#[test]
fn an_old_message_is_edited_and_sent_again() {
    let world = World::new("chat-edit");
    let host = world.start();
    let mut rt = window(&host);
    let session = talk(&world, &mut rt);
    fill(&mut rt, COMPOSER, "half a thought");
    let edit = edit_button(&rt, TALK[0]);
    press(&mut rt, &edit);
    until(&mut rt, "the text of the message", |rt| value(rt, COMPOSER) == TALK[0]);
    until(&mut rt, "the way back", |rt| says(rt, REVERTED).is_some());
    assert_eq!(text_of(&rt, REVERTED_DETAIL).as_deref(), Some("2 later message(s) will be discarded when you send."));
    assert_eq!(rows(&rt), TALK, "nothing is gone before it is sent");

    fill(&mut rt, COMPOSER, " and saturday");
    let said = format!("{} and saturday", TALK[0]);
    press(&mut rt, "conversation/send");
    until(&mut rt, "the chat from there on", |rt| rows(rt) == [said.as_str()]);
    assert!(says(&rt, REVERTED).is_none() && value(&rt, COMPOSER).is_empty());
    world.engine.say(&session, "nothing");
    world.engine.end_turn(&session);
    until(&mut rt, "the answer", |rt| rows(rt) == [said.as_str(), "nothing"]);
    assert_eq!(world.engine.session_of(&said), session, "it is the same chat");
    quit(host, vec![rt]);

    let host = world.start();
    let mut rt = window(&host);
    go_back_to(&host, &mut rt, &session);
    until(&mut rt, "the chat of before", |rt| rows(rt) == [said.as_str(), "nothing"]);
    quit(host, vec![rt]);
}

/// Taken back by mistake, the chat goes on from its end again, also after a restart. What was typed stays.
#[test]
fn a_chat_that_was_taken_back_goes_on_from_its_end_again() {
    let world = World::new("chat-edit-undo");
    let host = world.start();
    let mut rt = window(&host);
    let session = talk(&world, &mut rt);
    let edit = edit_button(&rt, TALK[2]);
    press(&mut rt, &edit);
    until(&mut rt, "the text of the message", |rt| value(rt, COMPOSER) == TALK[2]);
    until(&mut rt, "the way back", |rt| says(rt, REVERTED).is_some());
    assert_eq!(text_of(&rt, REVERTED_DETAIL).as_deref(), Some("1 later message(s) will be discarded when you send."));
    quit(host, vec![rt]);

    let host = world.start();
    let mut rt = window(&host);
    go_back_to(&host, &mut rt, &session);
    until(&mut rt, "the way back", |rt| says(rt, REVERTED).is_some());
    assert_eq!((value(&rt, COMPOSER).as_str(), rows(&rt)), (TALK[2], TALK.map(String::from).to_vec()));
    press(&mut rt, UNDO_EDIT);
    until(&mut rt, "the end of the chat", |rt| says(rt, REVERTED).is_none());
    assert_eq!((value(&rt, COMPOSER).as_str(), rows(&rt)), (TALK[2], TALK.map(String::from).to_vec()));
    assert!(element(&rt, WINDOW_ERROR_KEY).is_none());
    quit(host, vec![rt]);
}

/// The answer to another message is on its way: it is stopped for the edit, and what it said until then
/// is shown until the edited message is sent.
#[test]
fn an_answer_on_its_way_is_stopped_for_an_edit() {
    let world = World::new("chat-edit-running");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    asked(&world, &mut rt, TALK[0], TALK[1]);
    let session = send(&world, &mut rt, TALK[2]);
    world.engine.say(&session, "the sli");
    until(&mut rt, "the first words", |rt| shows(rt, "the sli") && node(rt, STOP).is_some());
    let edit = edit_button(&rt, TALK[2]);
    press(&mut rt, &edit);
    until(&mut rt, "the text of the message", |rt| value(rt, COMPOSER) == TALK[2]);
    until(&mut rt, "the way back", |rt| says(rt, REVERTED).is_some() && node(rt, STOP).is_none());
    assert_eq!(world.engine.asked(&format!("POST /api/session/{session}/interrupt")), 1);
    assert!(!world.engine.is_running(&session));
    quit(host, vec![rt]);
}

/// The shortcut of the released client stops the answer on its way, and does nothing while there is none.
#[test]
fn a_shortcut_stops_the_answer() {
    let world = World::new("chat-stop-key");
    let host = world.start();
    let mut rt = window(&host);
    let stop = |rt: &mut Runtime<WindowShell>| key(rt, Key::Command('.'), Mods::CMD);
    ready_to_chat(&world, &mut rt, "acct_a");
    stop(&mut rt);
    let session = send(&world, &mut rt, TALK[0]);
    world.engine.say(&session, TALK[1]);
    until(&mut rt, "the first words", |rt| shows(rt, TALK[1]));
    stop(&mut rt);
    until(&mut rt, "the end of the answer", |rt| node(rt, STOP).is_none());
    stop(&mut rt);
    until(&mut rt, "nothing to do", |rt| host_of(rt).pending_background_jobs() == 0);
    assert_eq!(world.engine.asked(&format!("POST /api/session/{session}/interrupt")), 1);
    assert!(element(&rt, WINDOW_ERROR_KEY).is_none());
    quit(host, vec![rt]);
}

/// The engine does not take the chat back: the window says so, the composer keeps what is in it, and the
/// message can be edited again.
#[test]
fn an_edit_the_engine_refuses_changes_nothing() {
    let world = World::new("chat-edit-refused");
    let host = world.start();
    let mut rt = window(&host);
    let session = talk(&world, &mut rt);
    fill(&mut rt, COMPOSER, "half a thought");
    let kept = std::mem::take(&mut world.engine.state().chats.get_mut(&session).unwrap().messages);
    let edit = edit_button(&rt, TALK[0]);
    press(&mut rt, &edit);
    until(&mut rt, "the failure", |rt| element(rt, WINDOW_ERROR_KEY).is_some());
    assert_eq!(label_of(&rt, WINDOW_ERROR_KEY).as_deref(), Some("Couldn’t prepare this message for editing"));
    assert_eq!(value(&rt, COMPOSER), "half a thought");
    assert!(says(&rt, REVERTED).is_none());

    world.engine.state().chats.get_mut(&session).unwrap().messages = kept;
    go_back_to(&host, &mut rt, &session);
    world.engine.cut_streams();
    until(&mut rt, "the chat again", |rt| rows(rt) == TALK);
    let edit = edit_button(&rt, TALK[0]);
    press(&mut rt, &edit);
    until(&mut rt, "the text of the message", |rt| value(rt, COMPOSER) == TALK[0]);
    quit(host, vec![rt]);
}
