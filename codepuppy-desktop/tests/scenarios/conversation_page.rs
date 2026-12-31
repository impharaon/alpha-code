//! Scenario (§6.10, §6.14): the conversation page as a user has it, in real windows of the Production
//! desktop over an engine that speaks its own HTTP protocol. What was typed and not sent is there after a
//! restart and in a second window. A message of before is edited and sent again, or left as it was. A `/`
//! and an `@` list what the folder has, and what is picked, pasted or chosen goes along with the message. A chat
//! says how full it is and what it comes to, is summed up, and is taken along in a file.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/rail.rs"]
mod rail;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::path::{Path, PathBuf};
use std::time::Duration;

use codepuppy_contracts::entities::{MessageId, SessionId};
use codepuppy_contracts::layout::LayoutKey;
use codepuppy_contracts::models::{ModelId, ModelKey, ModelSource, ProviderId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_desktop::bindings::gone::GONE_KEY;
use codepuppy_desktop::bindings::palette::PALETTE;
use codepuppy_desktop::bindings::sidebar::{NEW_CHAT_KEY, chat_key};
use codepuppy_desktop::bindings::status::WINDOW_ERROR_KEY;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_platform::network::cloud::attachment::attachment_bytes;
use codepuppy_session::tool_display::{OwnTools, TrustedBindingSet};
use codepuppy_session::{ChatLeft, ChatNews, ChatWaits, EngineControl};
use codepuppy_ui::components::{
    AttachedPicture, AttachmentChip, Component, ComposerSurface, PictureDialog, TurnStep, TurnStepState, menu_item_key,
    offer_row_key, palette_row_key, queued_menu_key,
};
use codepuppy_ui::host::{ClipboardContent, ClipboardImage, Env, Key, KeyEvent, Mods, Runtime};
use codepuppy_ui::system::png_of;
use codepuppy_ui::{ChoiceLabel, I18nCatalog, Locale, Message, Node, Tone};
use codepuppy_workspace::{ClearLevel, ClearPhase};
use entrypoints::*;
use feature_conversation::{
    ADD, ADD_ROWS, APPROVAL, ATTACHED_FILES, COMPACT, COMPOSER, CONTEXT_AMOUNT, CONTEXT_BUTTON, CONTEXT_GROUPS,
    CONTEXT_SOURCES, EXPORT_JSON, EXPORT_MARKDOWN, EXPORTED, GOES_BACK, HELD, INFO_BUTTON, INFO_FIGURES, LARGE_PICTURE,
    OFFERS, PLAN, QUEUE, REVERTED, REVERTED_DETAIL, STOP, UNDO_EDIT, elicitation_page,
};
use production::poll_until;
use serde_json::{Value, json};
use support::*;

/// Where the menu of a message that waits has it go on in the composer, and where it goes away.
const BACK: usize = 1;
const REMOVE: usize = 3;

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
    press(&mut rt, NEW_CHAT_KEY);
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
    press(&mut rt, NEW_CHAT_KEY);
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

/// The document of what was not sent is closed as the application starts, by another program that has it just then. A
/// message goes out all the same, and what is typed costs none of what the document holds, whether it can be read in
/// that run or in a later one.
#[cfg(unix)]
#[test]
fn a_text_typed_while_the_kept_ones_cannot_be_read_costs_none_of_them() {
    use std::os::unix::fs::PermissionsExt;
    for is_open_again in [true, false] {
        let world = World::new("chat-drafts-closed");
        let host = world.start();
        let mut rt = window(&host);
        ready_to_chat(&world, &mut rt, "acct_a");
        let session = sent(&world, &mut rt, "the first message");
        fill(&mut rt, COMPOSER, "half a thought");
        quit(host, vec![rt]);

        let allow = |mode| std::fs::set_permissions(kept_texts(&world), PermissionsExt::from_mode(mode)).unwrap();
        allow(0o000);
        let host = world.start();
        let mut rt = window(&host);
        go_back_to(&host, &mut rt, &session);
        assert_eq!(value(&rt, COMPOSER), "", "nobody can say what was typed here");
        press(&mut rt, NEW_CHAT_KEY);
        sent(&world, &mut rt, "the next message");
        press(&mut rt, NEW_CHAT_KEY);
        fill(&mut rt, COMPOSER, "a new idea");
        if is_open_again {
            allow(0o600);
            world.clock.advance_millis(5_000);
            go_back_to(&host, &mut rt, &session);
            until(&mut rt, "what was typed before", |rt| value(rt, COMPOSER) == "half a thought");
        }
        quit(host, vec![rt]);
        // What was read again is in the place of the file it was in.
        if !is_open_again {
            allow(0o600);
        }

        for again in ["the next run", "the run after that"] {
            let host = world.start();
            let mut rt = window(&host);
            assert_eq!(value(&rt, COMPOSER), "a new idea", "{again}, read again before: {is_open_again}");
            go_back_to(&host, &mut rt, &session);
            assert_eq!(value(&rt, COMPOSER), "half a thought", "{again}, read again before: {is_open_again}");
            quit(host, vec![rt]);
        }
        assert_eq!(world.engine.prompts_of("the next message"), 1);
        world.nothing_left_this_computer();
    }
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
    press(&mut second, NEW_CHAT_KEY);
    go_back_to(&host, &mut second, &session);
    assert_eq!(value(&second, COMPOSER), "", "what was taken away does not come back");

    // The window a new chat was written in is closed: the next one goes on with it.
    fill(&mut first, COMPOSER, " more");
    press(&mut first, NEW_CHAT_KEY);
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

/// The first message of a chat waits for an engine that does not come, the user writes on behind it, and the application
/// ends. The next run has both in the new chat: the message in its row, as one that was not sent, and the text in the
/// composer. It goes out from there once and begins the chat, and no later run has it again. A user who was in another chat
/// in between, by which this one had a name already, finds it in the list with both. The engine has no such chat, so once it
/// was asked the window is in the new chat with both, and all goes on from there in the same way. Red before: then both were
/// kept in a chat that stood in no list, and the user found neither.
#[test]
fn the_first_message_of_a_chat_no_engine_began_is_in_the_new_chat_with_what_was_written_behind_it() {
    for was_elsewhere in [false, true] {
        let world = World::new(&format!("chat-never-began-{was_elsewhere}"));
        let host = world.start();
        let mut rt = window(&host);
        ready_to_chat(&world, &mut rt, "acct_a");
        world.clock.advance_millis(11 * 60_000);
        refresh(&mut rt);
        until(&mut rt, "the end of the engine nobody uses", |_| world.engine.state().open.is_empty());
        world.engine.state().stuck = true;
        fill(&mut rt, COMPOSER, "the first");
        // The engine is starting until the application ends, so none of these waits for the work behind the window.
        press_only(&mut rt, "conversation/send");
        until(&mut rt, "that it waits", |rt| world.engine.state().stuck_starts == 1 && node(rt, HELD).is_some());
        if was_elsewhere {
            let folder = host.chat(id_of(&rt)).unwrap().directory;
            press_only(&mut rt, NEW_CHAT_KEY);
            assert_eq!((waiting(&rt), value(&rt, COMPOSER).as_str()), (Vec::new(), ""), "it is with its own chat");
            let begun = host.session_snapshot().chats_in(&folder, "the first");
            press_only(&mut rt, &chat_key(&begun[0].session));
        }
        press_only(&mut rt, COMPOSER);
        rt.key(KeyEvent { key: Key::Text(String::from("and then")), mods: Mods::NONE });
        rt.frame(1.0 / 60.0);
        rt.settle_all();
        assert_eq!(
            (world.engine.state().given_up, node(&rt, HELD).is_some()),
            (0, true),
            "it waits for the engine still"
        );
        quit(host, vec![rt]);
        assert_eq!(world.engine.prompts(), 0, "no engine had it");

        world.engine.state().stuck = false;
        let host = world.start();
        let mut rt = window(&host);
        let has = |rt: &Runtime<WindowShell>| (waiting(rt), value(rt, COMPOSER));
        let all = (vec!["the first".to_owned()], "and then".to_owned());
        if was_elsewhere {
            assert_eq!(has(&rt), (Vec::new(), String::new()), "the new chat is another one");
            let listed = chats(&rt);
            assert_eq!(listed.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["the first"]);
            press_only(&mut rt, &listed[0].1);
            assert_eq!(has(&rt), all, "it is as the user left it, before any engine is asked");
            until(&mut rt, "that no engine has it", |rt| host.chat(id_of(rt)).unwrap().session.is_none());
            assert_eq!(chats(&rt), [], "it is in one place only");
        }
        assert_eq!(has(&rt), all, "elsewhere: {was_elsewhere}");
        let menu = queued_menu_key(QUEUE, 0);
        press(&mut rt, &menu);
        press(&mut rt, &menu_item_key(&menu, 0));
        until(&mut rt, "the message", |rt| world.engine.prompts_of("the first") == 1 && node(rt, STOP).is_some());
        assert_eq!(has(&rt), (Vec::new(), "and then".to_owned()), "elsewhere: {was_elsewhere}");
        let begun = host.chat(id_of(&rt)).unwrap().session.unwrap();
        world.engine.end_turn(begun.as_str());
        until(&mut rt, "the end of the turn", |rt| node(rt, STOP).is_none());
        quit(host, vec![rt]);

        let host = world.start();
        let mut rt = window(&host);
        assert_eq!(has(&rt), (Vec::new(), String::new()), "elsewhere: {was_elsewhere}");
        go_back_to(&host, &mut rt, begun.as_str());
        assert_eq!(has(&rt), (Vec::new(), "and then".to_owned()), "elsewhere: {was_elsewhere}");
        assert_eq!(world.engine.prompts_of("the first"), 1, "elsewhere: {was_elsewhere}");
        quit(host, vec![rt]);
        world.nothing_left_this_computer();
    }
}

/// Full access was chosen for what is written, and taken back before it was sent, without another word. After a
/// restart it is sent as it was left.
#[test]
fn access_that_was_taken_back_stays_taken_back_after_a_restart() {
    let world = World::new("chat-drafts-access");
    let kept = kept_texts(&world);
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = sent(&world, &mut rt, "the first message");
    choose_tier(&mut rt, PermissionTier::FullUnsandboxed);
    fill(&mut rt, COMPOSER, "tidy up");
    until(&mut rt, "the text on the disk", |rt| {
        std::fs::read_to_string(&kept).is_ok_and(|kept| kept.contains("tidy up"))
            && host_of(rt).pending_background_jobs() == 0
    });
    choose_tier(&mut rt, PermissionTier::ReadOnly);
    quit(host, vec![rt]);

    let host = world.start();
    let mut rt = window(&host);
    go_back_to(&host, &mut rt, &session);
    let shown = (value(&rt, COMPOSER), tier(&rt));
    press(&mut rt, "conversation/send");
    until(&mut rt, "the message", |_| world.engine.prompts_of("tidy up") == 1);
    let went = world.engine.state().chats[&session].agent.as_str().map(str::to_owned);
    let read_only = PermissionTier::ReadOnly;
    assert_eq!((shown.0.as_str(), shown.1, went.as_deref()), ("tidy up", Some(read_only), read_only.agent_name()));
    quit(host, vec![rt]);
}

/// A text the disk did not take is not taken for kept: it is written once the disk takes it, without another key.
/// The end of the application does not wait for a disk that takes nothing.
#[test]
fn a_text_that_could_not_be_written_is_written_later() {
    let world = World::new("chat-drafts-disk");
    let kept = kept_texts(&world);
    let host = world.start();
    let mut rt = window(&host);
    // A folder in its place takes no file.
    std::fs::create_dir_all(&kept).unwrap();
    fill(&mut rt, COMPOSER, "a new idea");
    until(&mut rt, "the end of the write", |rt| host_of(rt).pending_background_jobs() == 0);
    std::fs::remove_dir(&kept).unwrap();
    world.clock.advance_millis(60_000);
    let has = |text: &str| std::fs::read_to_string(&kept).is_ok_and(|kept| kept.contains(text));
    until(&mut rt, "the text on the disk", |_| has("a new idea"));

    std::fs::remove_file(&kept).unwrap();
    std::fs::create_dir_all(&kept).unwrap();
    fill(&mut rt, COMPOSER, " more");
    quit(host, vec![rt]);
    assert!(kept.is_dir());
}

/// A deleted chat takes along what was typed in it, and so does one that was deleted while nobody here listened, as
/// soon as the engine is asked for it.
#[test]
fn a_deleted_chat_leaves_no_text_on_the_disk() {
    let world = World::new("chat-drafts-deleted");
    let kept = kept_texts(&world);
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = sent(&world, &mut rt, "the first message");
    fill(&mut rt, COMPOSER, "said to nobody");
    let has = |text: &str| std::fs::read_to_string(&kept).is_ok_and(|kept| kept.contains(text));
    until(&mut rt, "the text on the disk", |_| has("said to nobody"));
    world.engine.forget(&session);
    until(&mut rt, "a new chat", |rt| host_of(rt).chat(id_of(rt)).unwrap().session.is_none());
    until(&mut rt, "the end of the write", |rt| host_of(rt).pending_background_jobs() == 0);
    assert!(kept.is_file() && !has("said to nobody"));

    let session = sent(&world, &mut rt, "the first message of another chat");
    fill(&mut rt, COMPOSER, "never said either");
    until(&mut rt, "the text on the disk", |_| has("never said either"));
    quit(host, vec![rt]);
    world.engine.state().chats.remove(&session);
    let host = world.start();
    let mut rt = window(&host);
    go_back_to(&host, &mut rt, &session);
    until(&mut rt, "the page of a chat that is gone", |rt| element(rt, GONE_KEY).is_some());
    until(&mut rt, "the end of the write", |rt| host_of(rt).pending_background_jobs() == 0);
    quit(host, vec![rt]);
    assert!(kept.is_file() && !has("said to nobody") && !has("never said either"));
}

/// What cannot be read there is none, and typing goes on; a data clear leaves nothing of it.
#[test]
fn damaged_and_cleared_texts_are_none() {
    let world = World::new("chat-drafts-damaged");
    let kept = kept_texts(&world);
    std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
    std::fs::write(&kept, b"{\"v\":2,\"newChat\":").unwrap();
    let host = world.start();
    let mut rt = window(&host);
    assert_eq!(value(&rt, COMPOSER), "");
    fill(&mut rt, COMPOSER, "a new idea");
    quit(host, vec![rt]);

    let host = world.start();
    let rt = window(&host);
    assert_eq!(value(&rt, COMPOSER), "a new idea");
    assert!(kept.is_file());
    host.clear_as_asked(id_of(&rt), ClearLevel::Data).unwrap();
    poll_until(&host, "the clear", |host| matches!(host.clear_phase(), ClearPhase::Completed { .. }));
    quit(host, vec![rt]);
    assert!(!kept.exists(), "the clear leaves nothing behind");

    let host = world.start();
    let rt = window(&host);
    assert_eq!(value(&rt, COMPOSER), "");
    quit(host, vec![rt]);
}

// ── a message is edited ─────────────────────────────────────────────────────────────────────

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
    assert!(says(&rt, REVERTED).is_none());
    assert_eq!(value(&rt, COMPOSER), "half a thought", "what was not sent is still there to be sent");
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

/// A chat whose turn is still ending goes back once that is over. Until then it says so, and the message the user picks
/// meanwhile is the one it goes back to.
#[test]
fn a_chat_that_still_answers_says_that_it_goes_back_when_its_turn_ends() {
    let world = World::new("chat-edit-later");
    let host = world.start();
    let mut rt = window(&host);
    let session = talk(&world, &mut rt);
    send(&world, &mut rt, "one more");
    world.engine.state().ends_slowly = true;
    let staged = |world: &World| world.engine.asked(&format!("POST /api/session/{session}/revert/stage"));

    let edit = edit_button(&rt, TALK[0]);
    press(&mut rt, &edit);
    until(&mut rt, "what it waits for", |rt| says(rt, GOES_BACK).is_some());
    assert_eq!((staged(&world), value(&rt, COMPOSER).as_str(), says(&rt, REVERTED)), (1, "", None));

    let edit = edit_button(&rt, TALK[2]);
    press(&mut rt, &edit);
    until(&mut rt, "the later press", |rt| staged(&world) == 2 && says(rt, GOES_BACK).is_some());
    world.engine.end_turn(&session);
    until(&mut rt, "the text of the message picked last", |rt| value(rt, COMPOSER) == TALK[2]);
    until(&mut rt, "the way back", |rt| says(rt, REVERTED).is_some());
    assert_eq!((staged(&world), says(&rt, GOES_BACK)), (3, None));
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

/// What was typed and attached waits while an old message is edited in its place: the edit is taken back, or goes out.
#[test]
fn an_unsent_text_and_its_file_are_there_again_after_an_edit() {
    let world = World::new("chat-edit-aside");
    let host = world.start();
    let mut rt = window(&host);
    let session = talk(&world, &mut rt);
    let table = PathBuf::from(world.directory().as_str()).join("table.csv");
    std::fs::write(&table, "a,b").unwrap();
    fill(&mut rt, COMPOSER, "half a thought");
    attach(&mut rt, &table);
    let edits = |rt: &mut Runtime<WindowShell>| {
        let edit = edit_button(rt, TALK[2]);
        press(rt, &edit);
        until(rt, "the text of the message", |rt| value(rt, COMPOSER) == TALK[2] && attached(rt).is_empty());
        until(rt, "the way back", |rt| says(rt, REVERTED).is_some());
    };
    edits(&mut rt);
    press(&mut rt, UNDO_EDIT);
    until(&mut rt, "what was there", |rt| value(rt, COMPOSER) == "half a thought" && attached(rt).len() == 1);
    until(&mut rt, "the end of the chat", |rt| says(rt, REVERTED).is_none());

    // The user looks at another chat and comes back.
    press(&mut rt, NEW_CHAT_KEY);
    until(&mut rt, "a new chat", |rt| value(rt, COMPOSER).is_empty());
    go_back_to(&host, &mut rt, &session);
    until(&mut rt, "the unsent text", |rt| value(rt, COMPOSER) == "half a thought");

    edits(&mut rt);
    fill(&mut rt, COMPOSER, " exactly");
    press(&mut rt, "conversation/send");
    until(&mut rt, "the edited message", |_| world.engine.prompts_of(&format!("{} exactly", TALK[2])) == 1);
    until(&mut rt, "what was there", |rt| value(rt, COMPOSER) == "half a thought" && attached(rt).len() == 1);
    world.engine.end_turn(&session);
    until(&mut rt, "the end of the turn", |rt| node(rt, STOP).is_none());
    press(&mut rt, "conversation/send");
    until(&mut rt, "the unsent message", |_| world.engine.prompts_of("half a thought") == 1);
    assert_eq!(went_along(&world), ["table.csv"]);
    until(&mut rt, "an empty composer", |rt| value(rt, COMPOSER).is_empty());
    quit(host, vec![rt]);
}

/// What was typed before an old message was edited in its place is still there after a restart in the middle of the
/// edit: the edit is taken back, or goes out.
#[test]
fn an_unsent_text_outlives_a_restart_in_the_middle_of_an_edit() {
    for is_sent in [false, true] {
        let world = World::new("chat-edit-restart");
        let host = world.start();
        let mut rt = window(&host);
        let session = talk(&world, &mut rt);
        fill(&mut rt, COMPOSER, "half a thought");
        let edit = edit_button(&rt, TALK[2]);
        press(&mut rt, &edit);
        until(&mut rt, "the text of the message", |rt| value(rt, COMPOSER) == TALK[2]);
        until(&mut rt, "the way back", |rt| says(rt, REVERTED).is_some());
        quit(host, vec![rt]);

        let host = world.start();
        let mut rt = window(&host);
        go_back_to(&host, &mut rt, &session);
        until(&mut rt, "the way back", |rt| says(rt, REVERTED).is_some());
        assert_eq!(value(&rt, COMPOSER), TALK[2]);
        if is_sent {
            fill(&mut rt, COMPOSER, " exactly");
            press(&mut rt, "conversation/send");
            until(&mut rt, "the edited message", |_| world.engine.prompts_of(&format!("{} exactly", TALK[2])) == 1);
        } else {
            press(&mut rt, UNDO_EDIT);
        }
        until(&mut rt, "what was there", |rt| value(rt, COMPOSER) == "half a thought");
        quit(host, vec![rt]);
    }
}

/// The files that went beside an old message are in the composer with its text: what is there is what is sent.
#[test]
fn the_files_of_an_edited_message_go_along_again() {
    let world = World::new("chat-edit-files");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let folder = PathBuf::from(world.directory().as_str());
    for name in ["table.csv", "plan.docx", "talk.mp4"] {
        std::fs::write(folder.join(name), name).unwrap();
        attach(&mut rt, &folder.join(name));
    }
    let failed = Message::ConversationTranscriptFailed.key();
    until(&mut rt, "what becomes of the clip", |rt| said_of_file(rt, 2) == Some(failed));
    asked(&world, &mut rt, TALK[0], TALK[1]);
    assert_eq!(attached(&rt), [""; 0]);
    let first = last_prompt(&world)["files"].clone();
    assert_eq!(first.as_array().unwrap().len(), 3);

    let edit = edit_button(&rt, TALK[0]);
    press(&mut rt, &edit);
    until(&mut rt, "the message", |rt| value(rt, COMPOSER) == TALK[0]);
    assert_eq!(attached(&rt), ["table.csv", "plan.docx", "talk.mp4"]);
    until(&mut rt, "the way back", |rt| says(rt, REVERTED).is_some());
    until(&mut rt, "the clip is read again", |rt| said_of_file(rt, 2) == Some(failed));
    std::fs::remove_file(folder.join("plan.docx")).unwrap();
    fill(&mut rt, COMPOSER, " and saturday");
    press(&mut rt, "conversation/send");
    let said = format!("{} and saturday", TALK[0]);
    until(&mut rt, "the edited message", |_| world.engine.prompts_of(&said) == 1);
    let again = last_prompt(&world)["files"].clone();
    // The document goes along as the copy the first message made of it, which has a place of its own again.
    let names = |files: &Value| files.as_array().unwrap().iter().map(|file| file["name"].clone()).collect::<Vec<_>>();
    assert_eq!((names(&again), &again[0], &again[2]), (names(&first), &first[0], &first[2]));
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

// ── what the composer offers ────────────────────────────────────────────────────────────────

/// A folder with commands, a skill, subagents, files and a connector.
fn furnish(world: &World) {
    let mut state = world.engine.state();
    let commands = json!([
        { "name": "init", "template": "Set up" },
        { "name": "deploy", "description": "Ship the site", "template": "Deploy the site:" },
    ]);
    state.has.insert("command", commands);
    state.has.insert("skill", json!([{ "id": "pdf", "name": "pdf", "description": "Reads a document" }]));
    let agents = json!([
        { "id": "build", "mode": "primary", "hidden": false },
        { "id": "plan", "mode": "primary", "hidden": false },
        { "id": "title", "mode": "primary", "hidden": true },
        { "id": "general", "mode": "subagent", "hidden": false },
    ]);
    state.has.insert("agent", agents);
    state.files = ["src/report.rs", "src/main.rs", "notes/report.md"].map(String::from).to_vec();
}

/// The control that picks the line `name`.
fn picks(rt: &Runtime<WindowShell>, name: &str) -> Option<String> {
    composer_offers(rt).iter().position(|line| line == name).map(|index| offer_row_key(OFFERS, index))
}

fn hit(rt: &mut Runtime<WindowShell>, pressed: Key) {
    key(rt, pressed, Mods::NONE);
}

/// The body of the last prompt the engine was sent.
fn last_prompt(world: &World) -> Value {
    world.engine.state().posted.last().cloned().unwrap()
}

/// `/` lists what the folder has, the keys and the pointer pick from it, and the picked command is run with
/// what was typed behind it.
#[test]
fn a_command_is_picked_from_the_list_and_run() {
    let world = World::new("chat-commands");
    furnish(&world);
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    fill(&mut rt, COMPOSER, "/");
    until(&mut rt, "the commands", |rt| picks(rt, "/deploy").is_some());
    assert_eq!(composer_offers(&rt), ["/agents", "/init", "/pdf", "/deploy"]);

    // The mark goes round, and Escape closes the list until something is typed.
    assert_eq!(marked_offer(&rt).as_deref(), Some("/agents"));
    hit(&mut rt, Key::Up);
    assert_eq!(marked_offer(&rt).as_deref(), Some("/deploy"));
    hit(&mut rt, Key::Down);
    hit(&mut rt, Key::Down);
    assert_eq!(marked_offer(&rt).as_deref(), Some("/init"));
    hit(&mut rt, Key::Escape);
    assert!(node(&rt, OFFERS).is_none());
    fill(&mut rt, COMPOSER, "dep");
    assert_eq!(marked_offer(&rt).as_deref(), Some("/deploy"));
    hit(&mut rt, Key::Enter);
    assert_eq!(value(&rt, COMPOSER), "/deploy ");
    assert!(node(&rt, OFFERS).is_none());

    fill(&mut rt, COMPOSER, "to staging");
    hit(&mut rt, Key::Enter);
    until(&mut rt, "the message of the command", |rt| called(rt) == ["/deploy to staging"]);
    assert!(value(&rt, COMPOSER).is_empty());
    let commanded = world.engine.state().commanded.clone();
    assert_eq!(commanded, [json!({ "name": "deploy", "text": "to staging", "delivery": "queue" })]);
    assert_eq!(world.engine.state().posted, Vec::<Value>::new(), "nothing else was sent");
    let session = host.chat(id_of(&rt)).unwrap().session.unwrap();
    world.engine.end_turn(session.as_str());
    until(&mut rt, "the end of the turn", |rt| node(rt, STOP).is_none());

    // A skill is read for the message that calls it.
    fill(&mut rt, COMPOSER, "/pd");
    until(&mut rt, "the skill", |rt| picks(rt, "/pdf").is_some());
    let skill = picks(&rt, "/pdf").unwrap();
    press(&mut rt, &skill);
    fill(&mut rt, COMPOSER, "sum it up");
    press(&mut rt, "conversation/send");
    until(&mut rt, "the prompt", |_| world.engine.prompts_of("sum it up") == 1);
    assert_eq!(last_prompt(&world)["skills"], json!([{ "id": "pdf" }]));
    assert!(element(&rt, WINDOW_ERROR_KEY).is_none());
    quit(host, vec![rt]);
}

/// The chat says which command or skill was called and what was said to it, and not the text the engine made of that: a
/// press on the line shows it. To edit the message is to call the same again. All of it is there in the next run.
#[test]
fn a_chat_says_what_was_called_and_opens_to_what_was_made_of_it() {
    let world = World::new("chat-called");
    furnish(&world);
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = sent(&world, &mut rt, "hello");
    let calls = |rt: &mut Runtime<WindowShell>, text: &str, all: &[&str]| {
        fill(rt, COMPOSER, text);
        press(rt, "conversation/send");
        until(rt, text, |rt| called(rt) == all && value(rt, COMPOSER).is_empty());
        world.engine.end_turn(&session);
        until(rt, "the end of the turn", |rt| node(rt, STOP).is_none());
    };
    calls(&mut rt, "/deploy to staging", &["/deploy to staging"]);
    calls(&mut rt, "/pdf sum it up", &["/deploy to staging", "/pdf sum it up"]);
    let line = |rt: &Runtime<WindowShell>, at: usize| {
        let lines = rt.elements().into_iter().filter_map(|info| info.key.filter(|key| key.ends_with(":call")));
        lines.collect::<Vec<_>>()[at].clone()
    };
    let opens = |rt: &mut Runtime<WindowShell>| {
        assert_eq!(rows(rt), ["hello"], "what was made of it is not shown by itself");
        let heard = [0, 1].map(|at| label_of(rt, &line(rt, at)).unwrap());
        let wanted = ["Ran command · deploy to staging", "Ran skill · pdf sum it up"];
        assert_eq!(heard, wanted.map(|words| format!("{words}, View expanded prompt")));
        let first = line(rt, 0);
        press(rt, &first);
        refresh(rt);
        assert_eq!(rows(rt), ["hello", "Deploy the site: to staging"]);
        press(rt, &first);
        refresh(rt);
        assert_eq!(rows(rt), ["hello"]);
    };
    opens(&mut rt);
    quit(host, vec![rt]);

    let host = world.start();
    let mut rt = window(&host);
    go_back_to(&host, &mut rt, &session);
    until(&mut rt, "what was called", |rt| called(rt) == ["/deploy to staging", "/pdf sum it up"]);
    opens(&mut rt);
    for (at, written) in [(1, "/pdf sum it up"), (0, "/deploy to staging")] {
        let edit = line(&rt, at).replace(":call", ":edit");
        press(&mut rt, &edit);
        until(&mut rt, written, |rt| value(rt, COMPOSER) == written);
    }
    press(&mut rt, "conversation/send");
    until(&mut rt, "that it ran again", |_| world.engine.state().commanded.len() == 2);
    let commanded = world.engine.state().commanded.clone();
    assert_eq!(commanded[0], commanded[1]);
    assert!(element(&rt, WINDOW_ERROR_KEY).is_none());
    quit(host, vec![rt]);
}

/// A folder can have a command that is called like one of its skills. The list shows both, and the one that was
/// picked runs.
#[test]
fn of_a_skill_and_a_command_of_one_name_the_picked_one_runs() {
    let world = World::new("chat-commands-named-alike");
    furnish(&world);
    let print = json!([{ "name": "pdf", "description": "Prints it", "template": "Print to PDF:" }]);
    world.engine.state().has.insert("command", print);
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let alike = |rt: &Runtime<WindowShell>| -> Vec<(String, String)> {
        let lines = composer_list(rt).into_iter().flat_map(|list| list.groups).flat_map(|group| group.rows);
        let lines = lines.enumerate().filter(|(_, line)| line.name == "/pdf");
        lines.map(|(index, line)| (line.detail, offer_row_key(OFFERS, index))).collect()
    };
    let pick = |rt: &mut Runtime<WindowShell>, says: &str| {
        empty(rt, COMPOSER);
        fill(rt, COMPOSER, "/pd");
        until(rt, "both of the name", |rt| alike(rt).len() == 2);
        let (_, control) = alike(rt).into_iter().find(|(detail, _)| detail.contains(says)).unwrap();
        press(rt, &control);
        fill(rt, COMPOSER, says);
    };
    pick(&mut rt, "Prints it");
    press(&mut rt, "conversation/send");
    until(&mut rt, "the message of the command", |rt| called(rt) == ["/pdf Prints it"]);
    let session = host.chat(id_of(&rt)).unwrap().session.unwrap();
    world.engine.end_turn(session.as_str());
    until(&mut rt, "the end of the turn", |rt| node(rt, STOP).is_none());

    pick(&mut rt, "Reads a document");
    press(&mut rt, "conversation/send");
    until(&mut rt, "the prompt", |_| world.engine.prompts_of("Reads a document") == 1);
    assert_eq!(last_prompt(&world)["skills"], json!([{ "id": "pdf" }]));
    assert_eq!(world.engine.state().commanded.len(), 1);
    quit(host, vec![rt]);
}

/// A command the engine does not run is said to have failed, and its text is in the composer again. Any other
/// text with a `/` is a message.
#[test]
fn a_command_that_does_not_run_gives_its_text_back() {
    let world = World::new("chat-commands-refused");
    furnish(&world);
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    sent(&world, &mut rt, "/etc/hosts is empty");
    fill(&mut rt, COMPOSER, "/deploy to staging");
    // It is gone between the look at the folder and the call.
    world.engine.state().vanishing = Some("deploy");
    press(&mut rt, "conversation/send");
    until(&mut rt, "the failure", |rt| says(rt, "conversation/rejected").is_some());
    assert_eq!(value(&rt, COMPOSER), "/deploy to staging");

    // While nobody says which commands there are, it is no message either.
    world.engine.state().hides_commands = true;
    press(&mut rt, "conversation/send");
    let unread = I18nCatalog::new(Locale::EnUs).text(Message::ConversationCommandUnread);
    until(&mut rt, "that it was not sent", |rt| label_of(rt, WINDOW_ERROR_KEY).as_deref() == Some(unread));
    assert_eq!(value(&rt, COMPOSER), "/deploy to staging");
    assert_eq!(world.engine.prompts_of("/deploy to staging"), 0);
    world.engine.state().hides_commands = false;
    press(&mut rt, "conversation/send");
    until(&mut rt, "the message of the command", |rt| called(rt) == ["/deploy to staging"]);
    quit(host, vec![rt]);
}

/// A command has no id the engine could be asked for. Whether one ran whose answer was lost is seen by what came
/// to its chat since. While nobody can say, it is not confirmed: it was not refused, and it runs once however
/// often it is sent. One that made nothing goes out when it is sent again.
#[test]
fn a_command_whose_answer_is_lost_runs_once() {
    let world = World::new("chat-commands-lost");
    furnish(&world);
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = sent(&world, &mut rt, "hello");
    let runs = |said: &str| world.engine.state().commanded.iter().filter(|run| run["text"] == said).count();
    let give = |rt: &mut Runtime<WindowShell>, said: &str| {
        fill(rt, COMPOSER, &format!("/deploy {said}"));
        press(rt, "conversation/send");
    };

    world.engine.state().lose_next_answer = true;
    give(&mut rt, "to staging");
    until(&mut rt, "the outcome", |rt| {
        called(rt) == ["/deploy to staging"] || says(rt, "conversation/rejected").is_some()
    });
    assert_eq!((says(&rt, "conversation/rejected"), value(&rt, COMPOSER)), (None, String::new()));
    assert_eq!(called(&rt), ["/deploy to staging"]);
    assert_eq!(runs("to staging"), 1);
    world.engine.end_turn(&session);
    until(&mut rt, "the end of the turn", |rt| node(rt, STOP).is_none());

    world.engine.state().falls_silent = true;
    give(&mut rt, "to production");
    until(&mut rt, "nobody knows", |rt| element(rt, "conversation/reconcile").is_some());
    assert_eq!(
        (says(&rt, "conversation/rejected"), value(&rt, COMPOSER)),
        (None, String::from("/deploy to production"))
    );
    let looks = || world.engine.asked(&format!("GET /api/session/{session}/message"));
    let before = looks();
    fill(&mut rt, COMPOSER, "");
    hit(&mut rt, Key::Enter);
    until(&mut rt, "another look", |rt| looks() > before && element(rt, "conversation/reconcile").is_some());
    world.engine.state().mute = false;
    press(&mut rt, "conversation/reconcile");
    until(&mut rt, "that it ran", |rt| value(rt, COMPOSER).is_empty());
    assert_eq!(runs("to production"), 1);
    world.engine.end_turn(&session);
    until(&mut rt, "the end of the turn", |rt| node(rt, STOP).is_none());

    world.engine.state().lose_next_command = true;
    give(&mut rt, "nowhere");
    until(&mut rt, "nobody knows", |rt| element(rt, "conversation/reconcile").is_some());
    assert_eq!(runs("nowhere"), 0);
    press(&mut rt, "conversation/reconcile");
    until(&mut rt, "that it was not sent", |rt| says(rt, "conversation/rejected").is_some());
    press(&mut rt, "conversation/send");
    until(&mut rt, "the message of the command", |rt| called(rt).last().is_some_and(|last| last == "/deploy nowhere"));
    assert_eq!((runs("nowhere"), value(&rt, COMPOSER)), (1, String::new()));
    quit(host, vec![rt]);
}

/// A command nobody knows the outcome of is in the composer again, and the page says so. Nothing goes to the engine for
/// as long as nobody presses, and at the press that is asked first what came of it: what ran is not run once more, and
/// what left nothing runs then. The chat says what the user wrote, whichever of the two presses it came of.
#[test]
fn a_command_that_is_pressed_again_is_looked_for_before_it_runs() {
    let world = World::new("chat-commands-again");
    furnish(&world);
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = sent(&world, &mut rt, "hello");
    let given = || world.engine.asked(&format!("POST /api/session/{session}/command"));
    for (said, has_run) in [("to production", true), ("nowhere", false)] {
        {
            let mut state = world.engine.state();
            (state.falls_silent, state.lose_next_command) = (has_run, !has_run);
        }
        let (before, text) = (given(), format!("/deploy {said}"));
        let runs = || world.engine.state().commanded.iter().filter(|run| run["text"] == said).count();
        fill(&mut rt, COMPOSER, &text);
        press(&mut rt, "conversation/send");
        until(&mut rt, "nobody knows", |rt| element(rt, "conversation/reconcile").is_some());
        world.engine.state().mute = true;
        for _ in 0..60 {
            world.clock.advance_millis(1_000);
            refresh(&mut rt);
            std::thread::sleep(Duration::from_millis(5));
        }
        let is_unknown = element(&rt, "conversation/reconciling").is_some();
        let seen = (is_unknown, value(&rt, COMPOSER), given() - before, runs());
        assert_eq!(seen, (true, text.clone(), 1, usize::from(has_run)));

        world.engine.state().mute = false;
        press(&mut rt, "conversation/send");
        until(&mut rt, "what became of it", |rt| {
            value(rt, COMPOSER).is_empty() && element(rt, "conversation/reconciling").is_none()
        });
        // The chat could not be read while the engine was silent: it is as whoever listens again reads it.
        world.engine.cut_streams();
        until(&mut rt, "the message of the command", |rt| {
            world.clock.advance_millis(1_000);
            runs() > 0 && called(rt).last() == Some(&text)
        });
        assert_eq!((given() - before, runs()), (if has_run { 1 } else { 2 }, 1), "{said}");
        world.engine.end_turn(&session);
        until(&mut rt, "the end of the turn", |rt| node(rt, STOP).is_none());
    }
    quit(host, vec![rt]);
}

/// The engine answers a command once all it does before its message is done. One that waits for the user there is
/// at work: the card is in the window it was written in, although its chat has no message yet, it can be stopped,
/// and it holds up no other chat. Stopped it did nothing, and its text is in the composer.
#[test]
fn a_command_that_waits_for_the_user_is_at_work_until_it_is_stopped_or_allowed() {
    let world = World::new("chat-commands-wait");
    furnish(&world);
    let host = world.start();
    let (mut rt, mut other) = (window(&host), window(&host));
    ready_to_chat(&world, &mut rt, "acct_a");
    let runs = || world.engine.state().commanded.len();

    world.engine.state().asks_first = Some("per_first");
    fill(&mut rt, COMPOSER, "/deploy to staging");
    press(&mut rt, "conversation/send");
    until(&mut rt, "the card", |rt| element(rt, &card("allow-once")).is_some());
    assert!(is_at_work(&rt), "{:?}", drawn(&rt));
    let session = host.chat(id_of(&rt)).unwrap().session.expect("the chat is there");
    refresh(&mut other);
    sent(&world, &mut other, "hello from the other window");
    refresh(&mut rt);
    assert!(is_at_work(&rt) && runs() == 0);
    // The search has the stop as well, as the shortcut does.
    key(&mut rt, Key::Command('k'), Mods::CMD);
    type_text(&mut rt, "stop answering");
    let offered = label_of(&rt, &palette_row_key(PALETTE, 0)).unwrap_or_default();
    assert!(offered.starts_with("Stop answering"), "{offered:?}");
    key(&mut rt, Key::Escape, Mods::NONE);

    press(&mut rt, STOP);
    until(&mut rt, "the end of the command", |rt| node(rt, STOP).is_none());
    until(&mut rt, "that nothing is asked any more", |rt| element(rt, &card("allow-once")).is_none());
    assert_eq!(value(&rt, COMPOSER), "/deploy to staging");
    assert_eq!((says(&rt, "conversation/rejected"), says(&rt, "conversation/reconciling")), (None, None));
    assert!(element(&rt, WINDOW_ERROR_KEY).is_none() && runs() == 0);

    world.engine.state().asks_first = Some("per_second");
    press(&mut rt, "conversation/send");
    until(&mut rt, "the next card", |rt| element(rt, &card("allow-once")).is_some());
    press(&mut rt, &card("allow-once"));
    until(&mut rt, "the message of the command", |rt| called(rt) == ["/deploy to staging"]);
    until(&mut rt, "the empty composer", |rt| value(rt, COMPOSER).is_empty());
    assert_eq!((runs(), host.chat(id_of(&rt)).unwrap().session), (1, Some(session)));
    assert_eq!(world.engine.answers_to("per_first"), []);
    quit(host, vec![rt, other]);
}

/// What is written while a command is at work waits for it, and goes out behind it by itself. The stop of the
/// command takes it back, and the command as well.
#[test]
fn a_message_behind_a_command_goes_out_after_it() {
    let world = World::new("chat-commands-behind");
    furnish(&world);
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = sent(&world, &mut rt, "hello");
    let follow = |rt: &mut Runtime<WindowShell>, request: &'static str| {
        world.engine.state().asks_first = Some(request);
        fill(rt, COMPOSER, "/deploy to staging");
        press(rt, "conversation/send");
        until(rt, "the card", |rt| element(rt, &card("allow-once")).is_some());
        empty(rt, COMPOSER);
        fill(rt, COMPOSER, "and tell me");
        hit(rt, Key::Enter);
        until(rt, "that it waits", |rt| node(rt, HELD).is_some());
        let waits = Some(Message::ConversationFollows.key());
        assert_eq!((says(rt, HELD), world.engine.prompts_of("and tell me")), (waits, 0));
        assert!(is_at_work(rt));
    };

    follow(&mut rt, "per_stopped");
    press(&mut rt, STOP);
    until(&mut rt, "the end of the command", |rt| node(rt, STOP).is_none());
    // Neither of the two went out: one is in the composer, the other one is seen over it until it is taken away.
    assert_eq!((node(&rt, HELD).is_none(), value(&rt, COMPOSER).as_str()), (true, "and tell me"));
    press(&mut rt, COMPOSER);
    "and tell me".chars().for_each(|_| key(&mut rt, Key::Backspace, Mods::NONE));
    refresh(&mut rt);
    assert_eq!((waiting(&rt), value(&rt, COMPOSER).as_str()), (vec!["/deploy to staging".to_owned()], ""));
    let menu = queued_menu_key(QUEUE, 0);
    press(&mut rt, &menu);
    press(&mut rt, &menu_item_key(&menu, REMOVE));
    until(&mut rt, "that it is gone", |rt| waiting(rt).is_empty());
    until(&mut rt, "that nothing is asked any more", |rt| element(rt, &card("allow-once")).is_none());

    follow(&mut rt, "per_allowed");
    press(&mut rt, &card("allow-once"));
    until(&mut rt, "the message behind it", |_| world.engine.prompts_of("and tell me") == 1);
    let said: Vec<String> = {
        let state = world.engine.state();
        let chat = &state.chats[&session];
        let of = |item: &Value| item["text"].as_str().or(item["payload"]["text"].as_str()).map(str::to_owned);
        chat.messages.iter().chain(&chat.inbox).filter_map(of).collect()
    };
    assert_eq!(said, ["hello", "Deploy the site: to staging", "and tell me"]);
    quit(host, vec![rt]);
}

/// A command that waits for the user holds up neither the end of the application, which keeps its text, nor a data
/// clear, which leaves nothing of it.
#[test]
fn a_command_at_work_holds_up_neither_the_end_nor_a_clear() {
    for (name, is_cleared) in [("chat-commands-end", false), ("chat-commands-clear", true)] {
        let world = World::new(name);
        furnish(&world);
        let host = world.start();
        let mut rt = window(&host);
        ready_to_chat(&world, &mut rt, "acct_a");
        world.engine.state().asks_first = Some("per_1");
        fill(&mut rt, COMPOSER, "/deploy to staging");
        press(&mut rt, "conversation/send");
        until(&mut rt, "the card", |rt| element(rt, &card("allow-once")).is_some());
        let session = host.chat(id_of(&rt)).unwrap().session.unwrap();
        if is_cleared {
            host.clear_as_asked(id_of(&rt), ClearLevel::Data).unwrap();
            poll_until(&host, "the clear", |host| matches!(host.clear_phase(), ClearPhase::Completed { .. }));
        }
        let report = host.shutdown(PATIENCE);
        assert_eq!((report.unconfirmed_work, report.work_not_begun), (0, 0), "{name}: {report:?}");
        drop((rt, host));

        let host = world.start();
        let mut rt = window(&host);
        go_back_to(&host, &mut rt, session.as_str());
        assert_eq!(value(&rt, COMPOSER), if is_cleared { "" } else { "/deploy to staging" });
        assert_eq!(world.engine.state().commanded.len(), 0);
        quit(host, vec![rt]);
    }
}

/// A subagent that is done tells its chat so while a command is on its way there. That is not the answer to the
/// command: one the engine refuses is there to be sent again. One whose answer is lost is found by what it made, once
/// the engine is heard again.
#[test]
fn a_command_goes_by_its_own_answer_and_not_by_what_else_the_chat_gets() {
    let world = World::new("chat-commands-seen");
    furnish(&world);
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = sent(&world, &mut rt, "hello");
    world.engine.state().asks_first = Some("per_first");
    fill(&mut rt, COMPOSER, "/deploy to staging");
    press(&mut rt, "conversation/send");
    until(&mut rt, "the command", |_| world.engine.state().waiting.len() == 1);
    let tells = |id: &str| {
        let metadata = json!({ "source": "subagent" });
        let said = json!({ "text": "<report/>", "description": "The review is done", "metadata": metadata });
        let item = json!({ "id": id, "type": "synthetic", "payload": said, "delivery": "queue" });
        let mut state = world.engine.state();
        state.publish(
            "session.inbox.enqueued",
            &json!({ "sessionID": session, "inboxID": id, "item": item }),
            &session,
        );
        state.publish("session.inbox.delivered", &json!({ "sessionID": session, "inboxID": id }), &session);
        let stored = json!({ "id": id, "type": "synthetic", "time": { "created": 1 }, "text": "<report/>",
            "description": "The review is done", "metadata": metadata });
        state.chats.get_mut(&session).unwrap().messages.push(stored);
    };
    tells("msg_notice_1");
    until(&mut rt, "the report", |rt| shows(rt, "The review is done"));
    assert_eq!((says(&rt, "conversation/rejected"), value(&rt, COMPOSER).as_str()), (None, ""), "it is on its way");
    let waiting = world.engine.state().waiting.remove(0);
    let refusal = json!({ "_tag": "CommandExecutionError", "message": "the server of the prompt is gone" });
    waiting.answer.send(Reply::Json(500, refusal)).unwrap();
    until(&mut rt, "that it was refused", |rt| says(rt, "conversation/rejected").is_some());
    assert_eq!(value(&rt, COMPOSER), "/deploy to staging", "it is there to be sent again");
    assert_eq!(world.engine.state().commanded.len(), 0);

    world.engine.state().holds_answer = true;
    press(&mut rt, "conversation/send");
    until(&mut rt, "the message of the command", |rt| shows(rt, "Deploy the site: to staging"));
    assert!(is_at_work(&rt) && value(&rt, COMPOSER).is_empty());
    world.engine.state().held.remove(0).send(Reply::Json(204, Value::Null)).unwrap();
    until(&mut rt, "the empty composer", |rt| value(rt, COMPOSER).is_empty());
    world.engine.end_turn(&session);
    until(&mut rt, "the end of the turn", |rt| node(rt, STOP).is_none());

    world.engine.state().falls_silent = true;
    fill(&mut rt, COMPOSER, "/deploy to production");
    press(&mut rt, "conversation/send");
    until(&mut rt, "nobody knows", |rt| element(rt, "conversation/reconcile").is_some());
    world.engine.state().mute = false;
    world.engine.cut_streams();
    until(&mut rt, "that it ran", |rt| value(rt, COMPOSER).is_empty());
    assert!(element(&rt, "conversation/reconcile").is_none());
    assert_eq!(world.engine.state().commanded.len(), 2);
    quit(host, vec![rt]);
}

/// The application is gone between what a command did and its answer. The next run asks for it by what the chat had
/// before, which was written down before it went out, and has it: it is not there to be run a second time.
#[test]
fn a_command_that_ran_as_the_application_ended_is_not_there_to_run_again() {
    let world = World::new("chat-commands-killed");
    furnish(&world);
    let kept = world.root.compose().unsent_texts.path().to_path_buf();
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = sent(&world, &mut rt, "hello");
    world.engine.state().holds_answer = true;
    fill(&mut rt, COMPOSER, "/deploy to staging");
    press(&mut rt, "conversation/send");
    until(&mut rt, "that it ran", |_| world.engine.state().held.len() == 1);
    let as_it_ended = std::fs::read(&kept).unwrap();
    world.engine.state().held.remove(0).send(Reply::Json(204, Value::Null)).unwrap();
    quit(host, vec![rt]);
    std::fs::write(&kept, as_it_ended).unwrap();

    let host = world.start();
    let mut rt = window(&host);
    go_back_to(&host, &mut rt, &session);
    until(&mut rt, "what became of it", |rt| {
        called(rt) == ["/deploy to staging"] && host.session_snapshot().outgoing.is_empty()
    });
    assert_eq!((value(&rt, COMPOSER).as_str(), world.engine.state().commanded.len()), ("", 1));
    assert!(element(&rt, "conversation/reconcile").is_none());
    quit(host, vec![rt]);
}

/// A turn that the user stopped says so, then and in the next run, and is not taken for one that was cut off. A press has it
/// go on beside what is in the composer. Nobody is made to have said anything.
#[test]
fn a_turn_that_was_stopped_goes_on_with_a_press() {
    let world = World::new("chat-goes-on");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = send(&world, &mut rt, "tell a story");
    world.engine.say(&session, "once upon a time");
    until(&mut rt, "the answer", |rt| shows(rt, "once upon a time"));
    let go_on = |rt: &Runtime<WindowShell>| {
        rt.elements().into_iter().filter_map(|info| info.key).find(|key| key.ends_with(":go-on"))
    };
    let reads =
        |rt: &Runtime<WindowShell>, words: &str| rt.elements().iter().any(|info| info.text.as_deref() == Some(words));
    assert_eq!(go_on(&rt), None);
    press(&mut rt, STOP);
    until(&mut rt, "that it was stopped", |rt| reads(rt, "Stopped by you"));
    fill(&mut rt, COMPOSER, "half a thought");
    let button = go_on(&rt).unwrap();
    assert_eq!(label_of(&rt, &button).as_deref(), Some("Continue"));
    press(&mut rt, &button);
    until(&mut rt, "that it goes on", |rt| node(rt, STOP).is_some());
    let sent = world.engine.state().posted[1].clone();
    assert_eq!((&sent["text"], &sent["metadata"]), (&json!("Continue"), &json!({ "codepuppyContinue": true })));
    assert_eq!(value(&rt, COMPOSER), "half a thought");
    world.engine.say(&session, "there was a mountain");
    until(&mut rt, "the rest", |rt| shows(rt, "there was a mountain"));
    world.engine.end_turn(&session);
    until(&mut rt, "the end of the turn", |rt| node(rt, STOP).is_none());
    assert!(!reads(&rt, "Continue") && go_on(&rt).is_none(), "{:?}", drawn(&rt));
    assert!(reads(&rt, "Stopped by you"), "that one stays as it was");
    quit(host, vec![rt]);

    let host = world.start();
    let mut rt = window(&host);
    go_back_to(&host, &mut rt, &session);
    until(&mut rt, "the chat", |rt| shows(rt, "there was a mountain"));
    // The engine stores only that it was stopped. That it was by the user is kept here, from the press on.
    assert!(reads(&rt, "Stopped by you") && !reads(&rt, "This turn was interrupted"), "{:?}", drawn(&rt));
    assert!(!reads(&rt, "Continue"), "{:?}", drawn(&rt));
    assert_eq!((go_on(&rt), world.engine.prompts()), (None, 2));
    quit(host, vec![rt]);
}

/// The engine does not take that the turn goes on. The composer stays as it is, empty or with what the user writes there,
/// and the page says why and offers it again.
#[test]
fn a_turn_the_engine_does_not_let_go_on_is_offered_again_and_nothing_is_written_for_the_user() {
    let world = World::new("chat-goes-on-refused");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = send(&world, &mut rt, "tell a story");
    world.engine.say(&session, "once upon a time");
    until(&mut rt, "the answer", |rt| shows(rt, "once upon a time"));
    let go_on = |rt: &Runtime<WindowShell>| {
        rt.elements().into_iter().filter_map(|info| info.key).find(|key| key.ends_with(":go-on"))
    };
    press(&mut rt, STOP);
    until(&mut rt, "that it was stopped", |rt| go_on(rt).is_some());
    for has in ["", "half a thought"] {
        if !has.is_empty() {
            fill(&mut rt, COMPOSER, has);
        }
        world.engine.state().refuses_next_message = true;
        let button = go_on(&rt).unwrap();
        press(&mut rt, &button);
        until(&mut rt, "that it is refused", |_| !world.engine.state().refuses_next_message);
        let stays = Some(Message::ConversationTurnStays.key());
        until(&mut rt, "that it is said", |rt| says(rt, "conversation/rejected") == stays);
        assert_eq!((value(&rt, COMPOSER).as_str(), waiting(&rt)), (has, Vec::new()));
        assert!(go_on(&rt).is_some(), "{:?}", drawn(&rt));
    }
    let button = go_on(&rt).unwrap();
    press(&mut rt, &button);
    until(&mut rt, "that it goes on", |rt| node(rt, STOP).is_some());
    assert_eq!((value(&rt, COMPOSER).as_str(), world.engine.prompts()), ("half a thought", 2));
    assert_eq!(says(&rt, "conversation/rejected"), None);
    quit(host, vec![rt]);
}

/// A message that waits goes on in the composer, behind what is written there by then, and the letters that are typed next
/// go on with it. The engine has it no more. What is sent then is what the user made of it, once.
#[test]
fn a_waiting_message_is_written_on_in_the_composer_and_sent_as_it_is_then() {
    let world = World::new("chat-written-on");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = send(&world, &mut rt, "hello");
    for text in ["first", "second"] {
        fill(&mut rt, COMPOSER, text);
        key(&mut rt, Key::Enter, Mods::NONE);
        until(&mut rt, "the queue", |rt| waiting(rt).last().is_some_and(|last| last == text));
    }
    let goes_back = |rt: &mut Runtime<WindowShell>| {
        let menu = queued_menu_key(QUEUE, 0);
        press(rt, &menu);
        assert_eq!(label_of(rt, &menu_item_key(&menu, BACK)).as_deref(), Some("Back to composer"));
        press(rt, &menu_item_key(&menu, BACK));
    };
    goes_back(&mut rt);
    until(&mut rt, "the message", |rt| value(rt, COMPOSER) == "first");
    assert_eq!((waiting(&rt), focused(&rt).as_deref()), (vec!["second".to_owned()], Some(COMPOSER)));
    type_text(&mut rt, ", changed");
    goes_back(&mut rt);
    until(&mut rt, "the other one", |rt| value(rt, COMPOSER) == "first, changed\n\nsecond");
    assert_eq!((waiting(&rt), world.engine.state().chats[&session].inbox.len()), (Vec::new(), 0));
    assert!(is_at_work(&rt) && element(&rt, WINDOW_ERROR_KEY).is_none());

    let whole = "first, changed\n\nsecond";
    key(&mut rt, Key::Enter, Mods::NONE);
    until(&mut rt, "that it waits", |rt| waiting(rt) == [whole] && value(rt, COMPOSER).is_empty());
    let inbox = world.engine.state().chats[&session].inbox.clone();
    let texts: Vec<_> = inbox.iter().map(|item| item["payload"]["text"].as_str().unwrap()).collect();
    assert_eq!((texts, world.engine.prompts_of(whole)), (vec![whole], 1));
    quit(host, vec![rt]);
}

/// The answer that was on its way ends for the message. When the engine then does not let it go, it waits on and
/// the next press sends it, as it sends one that a stop left waiting.
#[test]
fn a_waiting_message_can_be_sent_at_once_again_after_a_press_that_failed() {
    let world = World::new("chat-now-again");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = send(&world, &mut rt, "hello");
    let turns = |outcome: &str| {
        let state = world.engine.state();
        state.chats[&session].messages.iter().filter(|message| message["outcome"] == outcome).count()
    };
    for text in ["first", "second"] {
        fill(&mut rt, COMPOSER, text);
        key(&mut rt, Key::Enter, Mods::NONE);
        until(&mut rt, "the queue", |rt| waiting(rt).last().is_some_and(|last| last == text));
    }
    let send_first_at_once = |rt: &mut Runtime<WindowShell>| {
        let menu = queued_menu_key(QUEUE, 0);
        press(rt, &menu);
        press(rt, &menu_item_key(&menu, 0));
    };
    world.engine.state().keeps_next_queued = true;
    send_first_at_once(&mut rt);
    until(&mut rt, "that it failed", |rt| element(rt, WINDOW_ERROR_KEY).is_some());
    assert_eq!((waiting(&rt), turns("interrupted")), (vec!["first".to_owned(), "second".to_owned()], 1));
    send_first_at_once(&mut rt);
    until(&mut rt, "the message", |rt| waiting(rt) == ["second"] && node(rt, STOP).is_some());
    assert!(shows(&rt, "first") && turns("interrupted") == 1);

    press(&mut rt, STOP);
    until(&mut rt, "the end of the turn", |rt| node(rt, STOP).is_none());
    assert_eq!(waiting(&rt), ["second"]);
    send_first_at_once(&mut rt);
    until(&mut rt, "the message", |rt| waiting(rt).is_empty() && node(rt, STOP).is_some());
    assert_eq!(turns("interrupted"), 2, "the one that was stopped is not stopped again");
    quit(host, vec![rt]);
}

/// A message that came back while the next one is written is seen: it has a row of its own over the composer, which
/// says that it was not sent. From there it goes out as it was sent the first time, or away. The composer is the
/// user's meanwhile: nothing of it goes, and nothing comes into it, also not when it is emptied key by key.
#[test]
fn what_comes_back_while_the_next_message_is_written_waits_in_a_row_until_it_is_sent_or_taken_away() {
    let world = World::new("chat-beside");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = sent(&world, &mut rt, "hello");
    let is_refused = |rt: &mut Runtime<WindowShell>, text: &str, next: &str| {
        world.engine.state().refuses_next_message = true;
        fill(rt, COMPOSER, text);
        // The next one is written before the host hears anything of this one.
        for pressed in [Key::Enter, Key::Text(next.to_owned())] {
            rt.key(KeyEvent { key: pressed, mods: Mods::NONE });
            rt.frame(0.0);
        }
        assert_eq!(value(rt, COMPOSER), next);
        until(rt, "that it is refused", |_| !world.engine.state().refuses_next_message);
        until(rt, "the end of it", |rt| host_of(rt).pending_background_jobs() == 0);
    };
    let does = |rt: &mut Runtime<WindowShell>, item: usize| {
        let menu = queued_menu_key(QUEUE, 0);
        press(rt, &menu);
        press(rt, &menu_item_key(&menu, item));
    };

    choose_tier(&mut rt, PermissionTier::FullUnsandboxed);
    is_refused(&mut rt, "tidy up", "what now");
    choose_tier(&mut rt, PermissionTier::ReadOnly);
    assert_eq!((waiting(&rt), value(&rt, COMPOSER).as_str()), (vec!["tidy up".to_owned()], "what now"));
    let says = reads(&rt, QUEUE).unwrap_or_default();
    assert!(says.contains("Not sent") && says.contains("Runs in"), "{says}");
    assert!(node(&rt, "conversation/reconciling").is_none(), "nothing is said of what is in the composer");

    // The text of the composer goes key by key, and stays gone.
    empty(&mut rt, COMPOSER);
    for _ in 0..3 {
        refresh(&mut rt);
        assert_eq!((waiting(&rt), value(&rt, COMPOSER).as_str()), (vec!["tidy up".to_owned()], ""));
    }
    fill(&mut rt, COMPOSER, "what now");
    quit(host, vec![rt]);

    let host = world.start();
    let mut rt = window(&host);
    go_back_to(&host, &mut rt, &session);
    assert_eq!((waiting(&rt), value(&rt, COMPOSER).as_str()), (vec!["tidy up".to_owned()], "what now"));
    assert_eq!(tier(&rt), Some(PermissionTier::ReadOnly));

    // At once, as it was pressed: in the tier of then. The next one keeps its own.
    does(&mut rt, 0);
    until(&mut rt, "the message", |rt| world.engine.prompts_of("tidy up") == 1 && node(rt, STOP).is_some());
    let went = world.engine.state().chats[&session].agent.as_str().map(str::to_owned);
    assert_eq!(went.as_deref(), PermissionTier::FullUnsandboxed.agent_name());
    assert_eq!((waiting(&rt), value(&rt, COMPOSER).as_str()), (Vec::new(), "what now"));
    assert_eq!(tier(&rt), Some(PermissionTier::ReadOnly));
    world.engine.end_turn(&session);
    until(&mut rt, "the end of the turn", |rt| node(rt, STOP).is_none());

    // Taken away it is nowhere.
    empty(&mut rt, COMPOSER);
    is_refused(&mut rt, "never mind", "what now");
    assert_eq!(waiting(&rt), ["never mind"]);
    does(&mut rt, REMOVE);
    until(&mut rt, "that it is gone", |rt| waiting(rt).is_empty());
    assert_eq!((node(&rt, QUEUE).is_none(), value(&rt, COMPOSER).as_str()), (true, "what now"));
    press(&mut rt, "conversation/send");
    until(&mut rt, "the next message", |_| world.engine.prompts_of("what now") == 1);
    assert_eq!((world.engine.prompts_of("never mind"), world.engine.prompts_of("tidy up")), (0, 1));
    world.engine.end_turn(&session);
    until(&mut rt, "the end of the turn", |rt| node(rt, STOP).is_none());

    // It goes on in the composer, behind what is written there.
    is_refused(&mut rt, "never mind", "what now");
    does(&mut rt, BACK);
    assert_eq!((waiting(&rt), value(&rt, COMPOSER).as_str()), (Vec::new(), "what now\n\nnever mind"));
    assert!(node(&rt, "conversation/rejected").is_none(), "{:?}", drawn(&rt));
    empty(&mut rt, COMPOSER);

    // So are all of them at once.
    is_refused(&mut rt, "not this", "nor that");
    is_refused(&mut rt, "", "but this");
    assert_eq!((waiting(&rt), value(&rt, COMPOSER).as_str()), (vec!["not this".into(), "nor that".into()], "but this"));
    press(&mut rt, &format!("{QUEUE}:clear"));
    until(&mut rt, "that they are gone", |rt| waiting(rt).is_empty());
    assert_eq!(value(&rt, COMPOSER), "but this");

    // A new chat begins with it, and what was written since is the next message there.
    press(&mut rt, NEW_CHAT_KEY);
    is_refused(&mut rt, "a new one", "and then");
    assert_eq!((waiting(&rt), value(&rt, COMPOSER).as_str()), (vec!["a new one".to_owned()], "and then"));
    does(&mut rt, 0);
    until(&mut rt, "the message", |rt| world.engine.prompts_of("a new one") == 1 && node(rt, STOP).is_some());
    let begun = host.chat(id_of(&rt)).unwrap().session;
    assert!(begun.is_some_and(|begun| begun.as_str() != session));
    assert_eq!((waiting(&rt), value(&rt, COMPOSER).as_str()), (Vec::new(), "and then"));
    assert_eq!((world.engine.prompts_of("not this"), world.engine.prompts_of("nor that")), (0, 0));
    quit(host, vec![rt]);
}

/// Two windows on one chat, from the first word to the last receipt: each writes the same words, a file goes along with
/// the one. It is pressed while the disk takes nothing, and a narrower tier is chosen after the press. One goes out, two
/// wait behind it. The engine ends before anybody hears that it has the last of them, no other one comes, and the
/// application starts again. The receipt comes after the user wrote on and pressed. At every moment every message and
/// every draft is there once, in both windows alike, and no engine ever gets one twice, or in another tier or on another
/// model than it was pressed with.
#[test]
fn every_message_and_every_draft_is_there_once_from_the_first_word_to_the_last_receipt() {
    const OWN: &str = "deepseek-byok";
    const PRO: &str = "deepseek-v4-pro";
    const FULL: PermissionTier = PermissionTier::FullUnsandboxed;
    const READ: PermissionTier = PermissionTier::ReadOnly;
    const AUTO: PermissionTier = PermissionTier::Auto;
    const ASK: PermissionTier = PermissionTier::Ask;
    // Everything the engine is ever to get, in the order of the presses: the words, the files, the tier and who pays.
    let presses: [(&str, usize, PermissionTier, &str); 6] = [
        ("hello", 0, AUTO, PLATFORM),
        ("go on", 1, FULL, OWN),
        ("go on", 0, AUTO, PLATFORM),
        ("then this", 0, READ, OWN),
        ("and at last, tell me", 0, ASK, OWN),
        ("after all of this", 0, ASK, OWN),
    ];
    type Windows<'a> = [&'a mut Runtime<WindowShell>; 2];
    let world = World::new("chat-joint");
    world.engine.state().platform.push((OWN.to_owned(), PRO.to_owned()));
    let kept = kept_texts(&world);
    let notes = world.folder.path.join("notes.txt");
    std::fs::write(&notes, "the notes").unwrap();
    let settle = |windows: &mut Windows<'_>| {
        for rt in windows.iter_mut() {
            refresh(rt);
        }
    };
    // `drafts` says what is in the composer of each of the two and the tier it shows, `over` what waits above them, `chat`
    // what the chat says, and `came` how many of the presses the engine has.
    let is_there = |step: &str,
                    [a, b]: Windows<'_>,
                    drafts: [(&str, usize, PermissionTier); 2],
                    over: &[&str],
                    chat: &[&str],
                    came: usize| {
        (0..3).for_each(|_| settle(&mut [&mut *a, &mut *b]));
        for (rt, (text, files, in_tier)) in [a, b].into_iter().zip(drafts) {
            let waits = match node(rt, QUEUE) {
                Some(Node::Component(Component::QueuedInputsBar(queue))) => queue.rows,
                _ => Vec::new(),
            };
            let waits: Vec<String> = waits.into_iter().map(|row| row.text).collect();
            let composer = (value(rt, COMPOSER), attached(rt).len(), tier(rt));
            assert_eq!(composer, (text.to_owned(), files, Some(in_tier)), "{step}");
            assert_eq!(
                (waits, rows(rt)),
                (over.iter().map(|of| (*of).to_owned()).collect(), chat.iter().map(|of| (*of).to_owned()).collect()),
                "{step}"
            );
        }
        let state = world.engine.state();
        let of = |(sent, [agent, model]): (&Value, &[Value; 2])| {
            let in_tier = PermissionTier::ALL.into_iter().find(|tier| tier.agent_name() == agent.as_str());
            let files = sent["files"].as_array().map_or(0, Vec::len);
            let pays = model["providerID"].as_str().unwrap().to_owned();
            (sent["text"].as_str().unwrap().to_owned(), files, in_tier.unwrap_or(AUTO), pays)
        };
        let got: Vec<_> = state.posted.iter().zip(&state.ran_on).map(of).collect();
        let is_to_get = presses[..came]
            .iter()
            .map(|(text, files, tier, pays)| ((*text).to_owned(), *files, *tier, (*pays).to_owned()));
        assert_eq!(got, is_to_get.collect::<Vec<_>>(), "{step}");
    };
    let on = |source, provider: &str, model: &str| {
        let (provider_id, model_id) = (ProviderId::new(provider).unwrap(), ModelId::new(model).unwrap());
        feature_models::FeatureAction::Select(ModelKey { source, provider_id, model_id })
    };
    let own = || on(ModelSource::Byok, OWN, PRO);

    let host = world.start();
    let (mut a, mut b) = (window(&host), window(&host));
    ready_to_chat(&world, &mut a, "acct_a");
    go(&mut a, Surface::Models);
    press(&mut a, "models/picker");
    press(&mut a, "models/byok-missing#0:edit");
    fill(&mut a, "models/custom-key", "sk-own-0001");
    press(&mut a, "models/byok-save");
    let keys = world.root.compose().layout.path(LayoutKey::ByokKeys).to_path_buf();
    until(&mut a, "the saved key", |_| keys.exists());
    press(&mut a, "models/picker");
    go(&mut a, Surface::Conversation);
    let session = sent(&world, &mut a, "hello");
    go_back_to(&host, &mut b, &session);

    fill(&mut a, COMPOSER, "go on");
    attach(&mut a, &notes);
    fill(&mut b, COMPOSER, "go on");
    let step = "the same words are two drafts";
    is_there(step, [&mut a, &mut b], [("go on", 1, AUTO), ("go on", 0, AUTO)], &[], &["hello"], 1);

    choose_tier(&mut a, FULL);
    host.models_action(id_of(&a), own()).unwrap();
    // A folder in its place takes no file.
    std::fs::remove_file(&kept).ok();
    std::fs::create_dir_all(kept.join("in the way")).unwrap();
    press(&mut a, "conversation/send");
    choose_tier(&mut a, READ);
    fill(&mut a, COMPOSER, "then this");
    for _ in 0..3 {
        settle(&mut [&mut a, &mut b]);
        world.clock.advance_millis(31_000);
    }
    let step = "what is not written down stays here";
    is_there(step, [&mut a, &mut b], [("then this", 0, READ), ("go on", 0, FULL)], &[], &["hello", "go on"], 1);

    std::fs::remove_dir_all(&kept).unwrap();
    world.clock.advance_millis(31_000);
    until(&mut a, "the message", |_| world.engine.prompts_of("go on") == 1);
    let step = "it goes out as it was pressed";
    is_there(step, [&mut a, &mut b], [("then this", 0, READ), ("go on", 0, FULL)], &[], &["hello", "go on"], 2);

    choose_tier(&mut b, AUTO);
    host.models_action(id_of(&b), on(ModelSource::Platform, PLATFORM, "deepseek-v4-flash")).unwrap();
    press(&mut b, COMPOSER);
    hit(&mut b, Key::Enter);
    fill(&mut b, COMPOSER, "after all of this");
    until(&mut b, "the message", |_| world.engine.prompts_of("go on") == 2);
    let step = "the same words are another message";
    let drafts = [("then this", 0, READ), ("after all of this", 0, AUTO)];
    is_there(step, [&mut a, &mut b], drafts, &["go on"], &["hello", "go on"], 3);

    // The engine takes the next one and ends before anybody hears of that. No other one comes up.
    host.models_action(id_of(&a), own()).unwrap();
    {
        let mut state = world.engine.state();
        (state.lose_next_answer, state.tells_nothing) = (true, true);
    }
    press(&mut a, COMPOSER);
    for pressed in [Key::Enter, Key::Text(String::from("and at last"))] {
        a.key(KeyEvent { key: pressed, mods: Mods::NONE });
        a.frame(0.0);
    }
    until(&mut a, "that the engine has it", |_| world.engine.prompts_of("then this") == 1);
    world.engine.state().broken = true;
    world.engine.crash();
    until(&mut a, "that nobody knows of it", |rt| {
        world.clock.advance_millis(100);
        reads(rt, QUEUE).is_some_and(|says| says.contains("Not sent"))
    });
    let over = ["go on", "then this"];
    let drafts = [("and at last", 0, READ), ("after all of this", 0, READ)];
    is_there("the engine is lost", [&mut a, &mut b], drafts, &over, &["hello", "go on"], 4);
    quit(host, vec![a, b]);

    // What the chat said before, only an engine knows. What waits there is all that is left of it until then.
    let host = world.start();
    let (mut a, mut b) = (window(&host), window(&host));
    go_back_to(&host, &mut a, &session);
    go_back_to(&host, &mut b, &session);
    is_there("the next run", [&mut a, &mut b], drafts, &["then this"], &["go on"], 4);
    choose_tier(&mut a, ASK);
    fill(&mut a, COMPOSER, ", tell me");
    let drafts = [("and at last, tell me", 0, ASK), ("after all of this", 0, READ)];
    is_there("the user writes on", [&mut a, &mut b], drafts, &["then this"], &["go on"], 4);

    // The press brings an engine, and that one says what the last one had.
    {
        let mut state = world.engine.state();
        (state.broken, state.tells_nothing) = (false, false);
    }
    press(&mut a, "conversation/send");
    until(&mut a, "the message", |_| world.engine.prompts_of("and at last, tell me") == 1);
    until(&mut a, "what became of the others", |rt| {
        world.clock.advance_millis(100);
        !reads(rt, QUEUE).is_none_or(|says| says.contains("Not sent"))
    });
    let drafts = [("", 0, ASK), ("after all of this", 0, ASK)];
    // It goes on with what waited there first, and the message that woke it waits its turn.
    let (over, chat) = (["then this", "and at last, tell me"], ["hello", "go on", "go on"]);
    is_there("the late receipt", [&mut a, &mut b], drafts, &over, &chat, 5);

    // The user has those that wait go on, and sends what is left.
    for left in [&["and at last, tell me"][..], &[]] {
        world.engine.end_turn(&session);
        until(&mut a, "the end of the turn", |rt| node(rt, STOP).is_none());
        let menu = queued_menu_key(QUEUE, 0);
        press(&mut a, &menu);
        press(&mut a, &menu_item_key(&menu, 0));
        until(&mut a, "the message", |rt| waiting(rt) == left && node(rt, STOP).is_some());
    }
    world.engine.end_turn(&session);
    until(&mut b, "the end of the turn", |rt| node(rt, STOP).is_none());
    press(&mut b, "conversation/send");
    until(&mut b, "the message", |_| world.engine.prompts_of("after all of this") == 1);
    let chat = ["hello", "go on", "go on", "then this", "and at last, tell me", "after all of this"];
    is_there("the end", [&mut a, &mut b], [("", 0, ASK), ("", 0, ASK)], &[], &chat, 6);
    assert_eq!(host.session_snapshot().unsettled().count(), 0);
    quit(host, vec![a, b]);
}

/// A turn that is stopped while it waits for the user asks nothing any more, which the engine does not say.
#[test]
fn the_card_of_a_stopped_turn_goes() {
    let world = World::new("chat-stopped-card");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = send(&world, &mut rt, "list the folder");
    world.engine.ask(&session, "per_turn", "bash", &["ls"]);
    until(&mut rt, "the card", |rt| element(rt, &card("allow-once")).is_some());
    press(&mut rt, STOP);
    until(&mut rt, "the end of the turn", |rt| node(rt, STOP).is_none());
    until(&mut rt, "that nothing is asked any more", |rt| element(rt, &card("allow-once")).is_none());
    quit(host, vec![rt]);
}

/// `@` finds files and subagents. Both go along with the message as what they are, and not when their words
/// were taken out of it again.
#[test]
fn what_an_at_sign_names_goes_along() {
    let world = World::new("chat-mentions");
    furnish(&world);
    let folder = PathBuf::from(world.directory().as_str());
    std::fs::create_dir_all(folder.join("src")).unwrap();
    std::fs::write(folder.join("src/report.rs"), b"fn main() {}").unwrap();
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    fill(&mut rt, COMPOSER, "ask @genera");
    until(&mut rt, "the subagent", |rt| picks(rt, "@general").is_some());
    hit(&mut rt, Key::Tab);
    assert_eq!(value(&rt, COMPOSER), "ask @general ");
    fill(&mut rt, COMPOSER, "about @rep");
    until(&mut rt, "the files", |rt| picks(rt, "notes/report.md").is_some());
    let file = picks(&rt, "src/report.rs").unwrap();
    press(&mut rt, &file);
    fill(&mut rt, COMPOSER, "@main");
    until(&mut rt, "the other file", |rt| picks(rt, "src/main.rs").is_some());
    let file = picks(&rt, "src/main.rs").unwrap();
    press(&mut rt, &file);
    for _ in 0..4 {
        hit(&mut rt, Key::Backspace);
    }
    hit(&mut rt, Key::Escape);
    let text = value(&rt, COMPOSER);
    assert_eq!(text, "ask @general about @src/report.rs @src/main");
    fill(&mut rt, COMPOSER, " @nothing-like-it");
    until(&mut rt, "nothing", |rt| composer_list(rt).is_some() && composer_offers(rt).is_empty());
    assert!(reads(&rt, OFFERS).unwrap().starts_with("No matches\n"));
    fill(&mut rt, COMPOSER, " ");
    press(&mut rt, "conversation/send");
    until(&mut rt, "the prompt", |_| !world.engine.state().posted.is_empty());
    let body = last_prompt(&world);
    let mention = json!({ "start": 4, "end": 12, "text": "@general" });
    assert_eq!(body["agents"], json!([{ "name": "general", "mention": mention }]));
    let uri = format!("file://{}/src/report.rs", world.directory().as_str());
    assert_eq!(body["files"], json!([{ "uri": uri, "name": "report.rs" }]));
    quit(host, vec![rt]);
}

/// The files the last prompt took along.
fn went_along(world: &World) -> Vec<String> {
    let files = last_prompt(world)["files"].as_array().cloned().unwrap_or_default();
    files.iter().map(|file| file["name"].as_str().unwrap().to_owned()).collect()
}

/// The files that go along are those the text names as it is sent: not one whose name another one begins with, and one
/// that was taken out and brought back again. That holds in another window and after a
/// restart, where the text is there again too.
#[test]
fn a_file_goes_along_exactly_where_the_text_names_it() {
    let world = World::new("chat-mentioned");
    furnish(&world);
    world.engine.state().files = ["notes.md", "notes.md.txt"].map(String::from).to_vec();
    let folder = PathBuf::from(world.directory().as_str());
    ["notes.md", "notes.md.txt"].iter().for_each(|name| std::fs::write(folder.join(name), name).unwrap());
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let chat = sent(&world, &mut rt, "the first message");
    let mention = |rt: &mut Runtime<WindowShell>, name: &str| {
        fill(rt, COMPOSER, "@notes");
        until(rt, name, |rt| picks(rt, name).is_some());
        let file = picks(rt, name).unwrap();
        press(rt, &file);
    };
    let sends = |rt: &mut Runtime<WindowShell>, text: &str| {
        assert_eq!(value(rt, COMPOSER), text);
        press(rt, "conversation/send");
        until(rt, text, |_| world.engine.prompts_of(text) > 0);
        world.engine.end_turn(&chat);
        until(rt, "the end of the turn", |rt| node(rt, "conversation/stop").is_none());
        went_along(&world)
    };
    mention(&mut rt, "notes.md");
    mention(&mut rt, "notes.md.txt");
    assert_eq!(sends(&mut rt, "@notes.md @notes.md.txt "), ["notes.md", "notes.md.txt"]);

    // The name of the one was made that of the other by hand.
    mention(&mut rt, "notes.md");
    hit(&mut rt, Key::Backspace);
    fill(&mut rt, COMPOSER, ".txt please");
    assert_eq!(sends(&mut rt, "@notes.md.txt please"), [""; 0], "nobody picked that one");

    // Taken out and brought back.
    mention(&mut rt, "notes.md");
    fill(&mut rt, COMPOSER, "is mine");
    key(&mut rt, Key::Command('a'), Mods::CMD);
    hit(&mut rt, Key::Backspace);
    assert_eq!(value(&rt, COMPOSER), "");
    key(&mut rt, Key::Command('z'), Mods::CMD);
    assert_eq!(sends(&mut rt, "@notes.md is mine"), ["notes.md"]);

    // Said again in other words.
    let (row, _) = drawn(&rt).into_iter().rfind(|(_, said)| said == "@notes.md is mine").unwrap();
    press(&mut rt, &row.replace(":body", ":edit"));
    until(&mut rt, "the text again", |rt| value(rt, COMPOSER) == "@notes.md is mine");
    fill(&mut rt, COMPOSER, ", too");
    assert_eq!(sends(&mut rt, "@notes.md is mine, too"), ["notes.md"]);

    mention(&mut rt, "notes.md");
    fill(&mut rt, COMPOSER, "again");
    let mut other = window(&host);
    go_back_to(&host, &mut other, &chat);
    assert_eq!(sends(&mut other, "@notes.md again"), ["notes.md"], "the other window shows the same text");
    empty(&mut rt, COMPOSER);
    mention(&mut rt, "notes.md");
    fill(&mut rt, COMPOSER, "after a restart");
    quit(host, vec![rt, other]);

    let host = world.start();
    let mut rt = window(&host);
    go_back_to(&host, &mut rt, &chat);
    until(&mut rt, "the text again", |rt| !value(rt, COMPOSER).is_empty());
    assert_eq!(sends(&mut rt, "@notes.md after a restart"), ["notes.md"]);
    quit(host, vec![rt]);
}

/// Makes the file at `path` as large as `bytes`, without anything in it.
fn sized(path: &Path, bytes: u64) {
    std::fs::File::create(path).unwrap().set_len(bytes).unwrap();
}

/// What the window says went wrong, if anything.
fn trouble(rt: &Runtime<WindowShell>) -> String {
    label_of(rt, WINDOW_ERROR_KEY).unwrap_or_default()
}

/// The largest file the engine takes.
const LARGEST_FILE: u64 = 20 * 1024 * 1024;

/// A file that is gone or too large is named by the window before anything is sent, as it is chosen and as the
/// message goes out: it may have changed since. The message stays where it was typed. What is no text goes along
/// as it always did, and so does a clip, which nobody loads whole.
#[test]
fn a_file_that_cannot_go_along_is_named_before_anything_is_sent() {
    let world = World::new("chat-files-unfit");
    furnish(&world);
    let folder = PathBuf::from(world.directory().as_str());
    let report = folder.join("src/report.rs");
    std::fs::create_dir_all(folder.join("src")).unwrap();
    std::fs::write(&report, b"fn main() {}").unwrap();
    sized(&folder.join("src/main.rs"), LARGEST_FILE + 1);
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");

    fill(&mut rt, COMPOSER, "@main");
    until(&mut rt, "the files", |rt| picks(rt, "src/main.rs").is_some());
    let file = picks(&rt, "src/main.rs").unwrap();
    press(&mut rt, &file);
    until(&mut rt, "what is wrong with it", |rt| trouble(rt).contains("main.rs"));
    assert_eq!(value(&rt, COMPOSER), "@src/main.rs ");
    empty(&mut rt, COMPOSER);

    fill(&mut rt, COMPOSER, "about @rep");
    until(&mut rt, "the files", |rt| picks(rt, "src/report.rs").is_some());
    let file = picks(&rt, "src/report.rs").unwrap();
    press(&mut rt, &file);
    let unfit: [(&str, &dyn Fn()); 2] = [
        ("one that is gone", &|| std::fs::remove_file(&report).unwrap()),
        ("one that is too large", &|| sized(&report, LARGEST_FILE + 1)),
    ];
    for (what, make) in unfit {
        make();
        press(&mut rt, "conversation/send");
        until(&mut rt, what, |rt| trouble(rt).contains("report.rs"));
        assert_eq!((value(&rt, COMPOSER).as_str(), world.engine.prompts()), ("about @src/report.rs ", 0), "{what}");
        assert_eq!(world.engine.state().chats.len(), 0);
    }

    for name in ["notes.txt", "plan.pdf"] {
        sized(&folder.join(name), LARGEST_FILE + 1);
        rt.drop_files(vec![folder.join(name)], None);
        until(&mut rt, "what is wrong with it", |rt| trouble(rt).contains(name));
        assert_eq!(attached(&rt).len(), 0, "{name}");
    }
    sized(&folder.join("talk.mp4"), LARGEST_FILE + 1);
    attach(&mut rt, &folder.join("talk.mp4"));
    assert_eq!(attached(&rt), ["talk.mp4"]);

    std::fs::write(&report, [0, 159, 146, 150]).unwrap();
    press(&mut rt, "conversation/send");
    until(&mut rt, "the prompt", |_| world.engine.prompts() == 1);
    let files = last_prompt(&world)["files"].clone();
    assert_eq!(files[1], json!({ "uri": format!("file://{}", report.display()), "name": "report.rs" }), "{files}");
    quit(host, vec![rt]);
}

/// What the application keeps its credentials in goes along with no message, whatever link in the folder leads
/// there and whether it was there as the file was chosen. Nothing is copied into the folder either.
#[cfg(unix)]
#[test]
fn a_link_into_the_credentials_of_the_application_goes_nowhere() {
    let world = World::new("chat-files-credentials");
    furnish(&world);
    world.engine.state().files.push(String::from("leak.txt"));
    let folder = PathBuf::from(world.directory().as_str());
    let store = world.root.compose().layout.path(LayoutKey::Credentials).join("kept.json");
    std::fs::create_dir_all(store.parent().unwrap()).unwrap();
    std::fs::write(&store, b"a key of the test").unwrap();
    let leads = |name: &str| std::os::unix::fs::symlink(&store, folder.join(name)).unwrap();
    leads("leak.txt");
    leads("leak.pdf");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");

    for name in ["leak.txt", "leak.pdf"] {
        rt.drop_files(vec![folder.join(name)], None);
        until(&mut rt, "the refusal", |rt| trouble(rt).contains(name));
        assert_eq!(attached(&rt).len(), 0, "{name}");
    }
    fill(&mut rt, COMPOSER, "read @leak");
    until(&mut rt, "the files", |rt| picks(rt, "leak.txt").is_some());
    let file = picks(&rt, "leak.txt").unwrap();
    press(&mut rt, &file);
    until(&mut rt, "the refusal", |rt| trouble(rt).contains("leak.txt"));
    press(&mut rt, "conversation/send");
    until(&mut rt, "the refusal", |rt| trouble(rt).contains("leak.txt"));
    assert_eq!((value(&rt, COMPOSER).as_str(), world.engine.prompts()), ("read @leak.txt ", 0));

    // It was a document as it was attached, and became a link since.
    empty(&mut rt, COMPOSER);
    let plan = folder.join("plan.pdf");
    std::fs::write(&plan, b"%PDF-1.4 plan").unwrap();
    attach(&mut rt, &plan);
    std::fs::remove_file(&plan).unwrap();
    leads("plan.pdf");
    fill(&mut rt, COMPOSER, "read it");
    press(&mut rt, "conversation/send");
    until(&mut rt, "the refusal", |rt| trouble(rt).contains("plan.pdf"));
    assert_eq!((value(&rt, COMPOSER).as_str(), world.engine.prompts()), ("read it", 0));
    assert!(!folder.join(".codepuppy").exists(), "no copy is made");
    quit(host, vec![rt]);
}

/// A document is copied into the folder the application has in the chat's, which keeps itself out of the version
/// control with a file of its own. Nothing is written where a link in the place of that file leads.
#[cfg(unix)]
#[test]
fn the_copy_of_a_document_writes_nothing_where_a_link_leads() {
    let world = World::new("chat-files-ignored");
    let folder = PathBuf::from(world.directory().as_str());
    let (own, outside) = (folder.join(".codepuppy"), folder.join("outside"));
    std::fs::create_dir_all(&own).unwrap();
    std::os::unix::fs::symlink(&outside, own.join(".gitignore")).unwrap();
    std::fs::write(folder.join("plan.pdf"), b"%PDF-1.4 plan").unwrap();
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    attach(&mut rt, &folder.join("plan.pdf"));
    fill(&mut rt, COMPOSER, "read it");
    press(&mut rt, "conversation/send");
    until(&mut rt, "the prompt", |_| world.engine.prompts() == 1);
    assert_eq!(last_prompt(&world)["files"][0]["name"], "codepuppy-attachment.json");
    assert!(own.join("attachments").is_dir() && !outside.exists());
    quit(host, vec![rt]);
}

/// Opens the dialog of the system that asks which files go with the message.
fn choose_files(rt: &mut Runtime<WindowShell>) {
    press(rt, ADD);
    press(rt, &format!("{ADD_ROWS}#0"));
    until(rt, "the dialog", |rt| rt.file_dialog().is_some());
}

/// The dialog of the system attaches what it closes on, a picture on the clipboard is one of the files, and
/// copied files are attached and not pasted as their names.
#[test]
fn files_come_from_the_dialog_and_from_the_clipboard() {
    let world = World::new("chat-files");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let folder = PathBuf::from(world.directory().as_str());
    let [plan, notes] = ["plan.pdf", "notes.txt"].map(|name| folder.join(name));
    std::fs::write(&plan, b"%PDF-1.4 plan").unwrap();
    std::fs::write(&notes, b"friday").unwrap();

    choose_files(&mut rt);
    rt.resolve_file_dialog_files(None).unwrap();
    until(&mut rt, "the end of the dialog", |rt| !rt.file_dialog().is_some());
    assert_eq!(attached(&rt), Vec::<String>::new());
    fill(&mut rt, COMPOSER, "look @");
    until(&mut rt, "the list", |rt| !composer_offers(rt).is_empty());
    hit(&mut rt, Key::Enter);
    assert_eq!(value(&rt, COMPOSER), "look ");
    until(&mut rt, "the dialog", |rt| rt.file_dialog().is_some());
    rt.resolve_file_dialog_files(Some(vec![plan])).unwrap();
    until(&mut rt, "the file", |rt| attached(rt).len() == 1);

    press(&mut rt, COMPOSER);
    let picture = ClipboardImage::from_rgba(1, 1, &[200, 10, 10, 255]).unwrap();
    rt.paste_content(ClipboardContent::new("a picture").with_image(picture));
    until(&mut rt, "the picture", |rt| attached(rt).len() == 2);
    rt.paste_content(ClipboardContent::new("notes.txt").with_files([notes]));
    until(&mut rt, "the copied file", |rt| attached(rt).len() == 3);
    rt.paste_content(ClipboardContent::new("at this"));
    until(&mut rt, "the text", |rt| value(rt, COMPOSER) == "look at this");

    press(&mut rt, "conversation/send");
    until(&mut rt, "the prompt", |_| !world.engine.state().posted.is_empty());
    let files = last_prompt(&world)["files"].clone();
    let names: Vec<&str> = files.as_array().unwrap().iter().map(|file| file["name"].as_str().unwrap()).collect();
    // The document goes as the record of its copy (`packages/ext/src/staged-attachment-part.ts`).
    assert_eq!(names, ["codepuppy-attachment.json", "pasted image.png", "notes.txt"]);
    assert!(files[1]["uri"].as_str().unwrap().starts_with("data:image/png;base64,iVBOR"), "{files}");
    assert!(element(&rt, WINDOW_ERROR_KEY).is_none());
    quit(host, vec![rt]);
}

/// The files of the messages on screen, by the keys they are drawn at.
fn sent_files(rt: &Runtime<WindowShell>) -> Vec<String> {
    let is_file = |key: &String| {
        let at = key.strip_prefix("conversation/item-").and_then(|key| key.rsplit_once(":file:"));
        at.is_some_and(|(_, at)| at.parse::<usize>().is_ok())
    };
    rt.elements().into_iter().filter_map(|info| info.key).filter(is_file).collect()
}

/// How wide and high the picture at `key` is, once it is there to see.
fn seen(rt: &Runtime<WindowShell>, key: &str) -> Option<(u32, u32)> {
    let page = host_of(rt).page(id_of(rt)).unwrap();
    let shown = page.component::<AttachedPicture>(key)?;
    shown.picture.as_ref().and(shown.size)
}

/// A picture that goes along is there to see: small over the text and in its message, large when it is pressed. Over the
/// text it says how the chosen model gets it. In its message it is what was sent, whatever stands at its place since.
#[test]
fn a_picture_that_goes_along_is_seen_small_and_large() {
    let world = World::new("chat-picture");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let path = PathBuf::from(world.directory().as_str()).join("page.png");
    let draw = |width: u32, height: u32| {
        let rgba = [200, 40, 60, 255].repeat((width * height) as usize);
        std::fs::write(&path, png_of(width, height, &rgba).unwrap()).unwrap();
    };
    draw(1_000, 600);
    attach(&mut rt, &path);
    let over = format!("{ATTACHED_FILES}#0");
    until(&mut rt, "the small picture", |rt| seen(rt, &over) == Some((1_000, 600)));
    let told = said(&rt, Message::ConversationPicturesTold).replace("{}", "1");
    assert!(rt.elements().iter().any(|info| info.text.as_ref() == Some(&told)), "{told}");

    // How wide it is, and how many pixels there are for that.
    let large = |rt: &Runtime<WindowShell>| {
        let page = host_of(rt).page(id_of(rt)).unwrap();
        let large = page.component::<PictureDialog>(LARGE_PICTURE)?;
        Some((large.size.0, large.picture.width))
    };
    press(&mut rt, &format!("{over}:open"));
    until(&mut rt, "the large picture", |rt| large(rt) == Some((1_000, 1_000)));
    key(&mut rt, Key::Escape, Mods::NONE);
    assert_eq!(large(&rt), None);
    // It was painted over, and is attached once more. Another window has it in what is written there all the while.
    let mut other = window(&host);
    attach(&mut other, &path);
    until(&mut other, "the small picture there", |rt| seen(rt, &over) == Some((1_000, 600)));
    draw(40, 90);
    rt.drop_files(vec![path.clone()], None);
    until(&mut rt, "what it is now", |rt| seen(rt, &over) == Some((40, 90)));

    let session = sent(&world, &mut rt, "look at this");
    let [file] = <[String; 1]>::try_from(sent_files(&rt)).unwrap();
    assert_eq!(seen(&rt, &file), Some((40, 90)), "it was there all the while");
    draw(10, 10);
    quit(host, vec![rt, other]);

    let host = world.start();
    let mut rt = window(&host);
    go_back_to(&host, &mut rt, &session);
    until(&mut rt, "the picture that was sent", |rt| seen(rt, &file) == Some((40, 90)));
    press(&mut rt, &format!("{file}:open"));
    assert_eq!(large(&rt), Some((40, 40)));
    press(&mut rt, &format!("{LARGE_PICTURE}:close"));
    assert_eq!(large(&rt), None);
    quit(host, vec![rt]);
}

/// One that moves is a picture as well, the one it begins with, and a photo stands upright however the camera was held.
#[test]
fn a_picture_that_moves_and_a_photo_taken_on_its_side_are_there_to_see() {
    /// 20 by 10 pixels, of which the first one is drawn.
    const MOVES: &[u8] =
        b"GIF89a\x14\0\x0a\0\x80\0\0\xc8\x28\x3c\xff\xff\xff\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0\x3b";
    const PHOTO: &[u8] = include_bytes!("../../crates/codepuppy-preview/samples/pillow-turned.jpg");
    let world = World::new("chat-picture-kinds");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let folder = PathBuf::from(world.directory().as_str());
    for (name, bytes) in [("moves.gif", MOVES), ("side.jpg", PHOTO)] {
        std::fs::write(folder.join(name), bytes).unwrap();
        attach(&mut rt, &folder.join(name));
    }
    let both = [Some((20, 10)), Some((24, 40))];
    until(&mut rt, "the small pictures", |rt| [0, 1].map(|at| seen(rt, &format!("{ATTACHED_FILES}#{at}"))) == both);
    sent(&world, &mut rt, "look at these");
    let files = <[String; 2]>::try_from(sent_files(&rt)).unwrap();
    assert_eq!(files.each_ref().map(|file| seen(&rt, file)), both);
    for (file, name, size) in [(&files[0], "moves.gif", (20, 10)), (&files[1], "side.jpg", (24, 40))] {
        press(&mut rt, &format!("{file}:open"));
        let page = host.page(id_of(&rt)).unwrap();
        let large = page.component::<PictureDialog>(LARGE_PICTURE).unwrap();
        assert_eq!((large.picture.width, large.picture.height), size, "{name}");
        press(&mut rt, &format!("{LARGE_PICTURE}:close"));
    }
    quit(host, vec![rt]);
}

/// A drawing is there to see as well, drawn anew for where it is seen. The model gets the text it is written in, so the
/// line about the pictures does not count it.
#[test]
#[cfg(target_os = "macos")]
fn a_drawing_is_seen_and_goes_along_as_text() {
    let drawing = |size: &str| format!("<svg xmlns='http://www.w3.org/2000/svg' {size}><path d='M0 0h40v30z'/></svg>");
    let world = World::new("chat-drawing");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let path = PathBuf::from(world.directory().as_str()).join("plan.svg");
    std::fs::write(&path, drawing("viewBox='0 0 40 30'")).unwrap();
    attach(&mut rt, &path);
    until(&mut rt, "the small drawing", |rt| seen(rt, &format!("{ATTACHED_FILES}#0")) == Some((40, 30)));
    let page = host.page(id_of(&rt)).unwrap();
    assert_eq!(page.component::<ComposerSurface>(COMPOSER).unwrap().route, None, "no picture goes to the model");
    let session = sent(&world, &mut rt, "look at this");
    let [file] = <[String; 1]>::try_from(sent_files(&rt)).unwrap();
    assert_eq!(seen(&rt, &file), Some((40, 30)));
    std::fs::write(&path, drawing("viewBox='0 0 10 10'")).unwrap();
    quit(host, vec![rt]);

    let host = world.start();
    let mut rt = window(&host);
    go_back_to(&host, &mut rt, &session);
    until(&mut rt, "the drawing that was sent", |rt| seen(rt, &file) == Some((40, 30)));
    press(&mut rt, &format!("{file}:open"));
    until(&mut rt, "the large drawing", |rt| {
        let page = host_of(rt).page(id_of(rt)).unwrap();
        let large = page.component::<PictureDialog>(LARGE_PICTURE);
        large.is_some_and(|large| (large.size, large.picture.width, large.picture.height) == ((40, 30), 80, 60))
    });
    quit(host, vec![rt]);
}

/// A document says what became of it: it waits for the assistant, was read, was left out as the turn ended, or cannot be
/// read as nothing here does. A press asks for it in the composer, with the file and behind what is written there, and
/// the user sends that.
#[test]
fn a_document_nobody_read_says_so_and_is_asked_for_again() {
    /// What is said of the file at `key`, and the sign before it.
    fn told(rt: &Runtime<WindowShell>, key: &str) -> Option<(&'static str, Option<Tone>)> {
        let page = host_of(rt).page(id_of(rt)).unwrap();
        let chip = page.component::<AttachmentChip>(key)?;
        let Some(ChoiceLabel::Message(words)) = chip.detail else { return None };
        Some((words, chip.mark))
    }
    const READER: &str = "codepuppy-pdf";
    let world = World::new("chat-document");
    world.engine.offers_local(READER);
    world.engine.state().connectors.insert(READER.to_owned(), "connected");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let plan = PathBuf::from(world.directory().as_str()).join("plan.pdf");
    std::fs::write(&plan, b"%PDF-1.4 plan").unwrap();
    attach(&mut rt, &plan);
    let local = Some(Message::ConversationAttachmentLocal.key());
    until(&mut rt, "that it is read here", |rt| said_of_file(rt, 0) == local);

    let kept = Some((Message::ConversationAttachmentKept.key(), None));
    let unread = Some((Message::ConversationAttachmentNotRead.key(), Some(Tone::Warning)));
    let session = send(&world, &mut rt, "look at this");
    let first = sent_files(&rt).remove(0);
    until(&mut rt, "that it waits", |rt| told(rt, &first) == kept);
    world.engine.end_turn(&session);
    until(&mut rt, "that nobody read it", |rt| told(rt, &first) == unread);

    fill(&mut rt, COMPOSER, "the third page first");
    press(&mut rt, &format!("{first}:ask"));
    let asks = said(&rt, Message::ConversationReadRequest).replace("{}", "plan.pdf");
    let asks = format!("the third page first\n\n{asks}");
    assert_eq!((value(&rt, COMPOSER), attached(&rt)), (asks.clone(), vec![String::from("plan.pdf")]));
    press(&mut rt, &format!("{first}:ask"));
    assert_eq!((value(&rt, COMPOSER), attached(&rt).len()), (asks.clone(), 1), "a second press asks for nothing else");
    assert_eq!(world.engine.prompts(), 1, "the user sends it");
    until(&mut rt, "the end of the look at it", |rt| said_of_file(rt, 0) == local);
    press(&mut rt, "conversation/send");
    until(&mut rt, "the request", |rt| world.engine.prompts_of(&asks) == 1 && sent_files(rt).len() == 2);
    let second = sent_files(&rt).remove(1);
    until(&mut rt, "that it waits", |rt| told(rt, &second) == kept);

    // The assistant reads the copy that went with this message.
    let record = last_prompt(&world)["files"][0]["uri"].as_str().unwrap().to_owned();
    let record: Value = serde_json::from_slice(&attachment_bytes(&record, 4_096).unwrap()).unwrap();
    let copy = format!("{}/.codepuppy/{}", world.directory().as_str(), record["path"].as_str().unwrap());
    let display = json!({
        "identity": { "source": "mcp", "origin": READER, "name": "read_pdf" }, "technicalId": "read_pdf",
        "authority": { "kind": "not-asserted" }
    });
    let of = |more: Value| {
        let mut data = json!({ "sessionID": session, "assistantMessageID": "msg_reads", "id": "call_1" });
        data.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        data
    };
    let mut engine = world.engine.state();
    engine.publish("session.step.started", &of(json!({})), &session);
    engine.publish("session.tool.input.started", &of(json!({ "name": "read_pdf" })), &session);
    engine.publish("session.tool.called", &of(json!({ "input": { "path": copy } })), &session);
    let answer = json!([{ "type": "text", "text": "{\"path\":\"/plan.pdf\",\"pages\":[\"friday\"]}" }]);
    let success = json!({ "metadata": { "codepuppyDisplay": display }, "content": answer });
    engine.publish("session.tool.success", &of(success), &session);
    drop(engine);
    let read = Some((Message::ConversationAttachmentRead.key(), Some(Tone::Success)));
    until(&mut rt, "that it was read", |rt| told(rt, &second) == read);
    assert_eq!(told(&rt, &first), unread, "the other one was not");

    let mut engine = world.engine.state();
    engine.connectors.insert(READER.to_owned(), "failed");
    engine.publish("mcp.status.changed", &json!({ "server": READER }), &session);
    drop(engine);
    let gone = Some((Message::ConversationAttachmentNoReader.key(), Some(Tone::Danger)));
    until(&mut rt, "that nothing reads it", |rt| told(rt, &first) == gone);
    assert_eq!(told(&rt, &second), read, "what was read stays read");
    world.engine.end_turn(&session);
    quit(host, vec![rt]);
}

/// A folder with a link in the place of the application's own directory gets no copy of a document at the other
/// end: the message is not sent, and what was written and attached stays.
#[cfg(unix)]
#[test]
fn a_document_is_not_copied_through_a_link_out_of_the_folder() {
    let world = World::new("chat-link");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let folder = PathBuf::from(world.directory().as_str());
    let other = world.root.path.join("other");
    std::fs::create_dir_all(&other).unwrap();
    std::os::unix::fs::symlink(&other, folder.join(".codepuppy")).unwrap();
    let plan = folder.join("plan.pdf");
    std::fs::write(&plan, b"%PDF-1.4 plan").unwrap();
    choose_files(&mut rt);
    rt.resolve_file_dialog_files(Some(vec![plan])).unwrap();
    until(&mut rt, "the file", |rt| attached(rt).len() == 1);
    fill(&mut rt, COMPOSER, "look at this");

    press(&mut rt, "conversation/send");
    until(&mut rt, "the refusal", |rt| element(rt, "conversation/rejected").is_some());
    assert!(world.engine.state().posted.is_empty());
    assert_eq!(std::fs::read_dir(&other).unwrap().count(), 0);
    assert_eq!((value(&rt, COMPOSER).as_str(), attached(&rt).len()), ("look at this", 1));
    quit(host, vec![rt]);
}

/// What is written in a new chat stays there when the user takes another folder for it, and goes to that folder.
#[test]
fn a_new_chat_goes_along_to_another_folder() {
    let world = World::new("chat-folder");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    fill(&mut rt, COMPOSER, "tidy this up");
    key(&mut rt, Key::Tab, Mods { shift: true, ..Mods::NONE });
    assert!(element(&rt, PLAN).is_some(), "it plans first");
    choose_files(&mut rt);
    let notes = PathBuf::from(world.directory().as_str()).join("notes.txt");
    std::fs::write(&notes, b"friday").unwrap();
    rt.resolve_file_dialog_files(Some(vec![notes])).unwrap();
    until(&mut rt, "the file", |rt| attached(rt).len() == 1);
    let allowed = tier(&rt);
    assert!(allowed.is_some());

    let other = std::fs::canonicalize(&world.root.path).unwrap().join("other");
    std::fs::create_dir_all(&other).unwrap();
    go(&mut rt, Surface::Workspace);
    rail::of_folder(&mut rt, Message::WorkspaceSwitchFolder);
    fill(&mut rt, "workspace/folder-input", other.to_str().unwrap());
    press(&mut rt, "workspace/open-folder");
    let window = id_of(&rt);
    until(&mut rt, "the other folder", |_| {
        host.chat(window).is_some_and(|chat| chat.directory.as_str() == other.to_str().unwrap())
    });
    go(&mut rt, Surface::Conversation);
    assert_eq!(value(&rt, COMPOSER), "tidy this up");
    assert_eq!(attached(&rt).len(), 1);
    assert_eq!(tier(&rt), allowed);
    assert!(node(&rt, PLAN).is_some());
    press(&mut rt, "conversation/send");
    until(&mut rt, "the turn", |rt| world.engine.prompts_of("tidy this up") == 1 && node(rt, STOP).is_some());
    let session = world.engine.session_of("tidy this up");
    let (place, agent) = {
        let state = world.engine.state();
        let chat = &state.chats[&session];
        (chat.location["directory"].clone(), chat.agent.clone())
    };
    assert_eq!((place, agent), (json!(other), json!("plan")));
    assert_eq!(last_prompt(&world)["files"].as_array().map(Vec::len), Some(1));
    quit(host, vec![rt]);
}

/// Enter sends and Shift+Enter begins a line. Shift+Tab has the chat plan first, and work again.
#[test]
fn the_keys_of_the_composer_do_what_they_did() {
    let world = World::new("chat-keys");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    press(&mut rt, COMPOSER);
    hit(&mut rt, Key::Enter);
    assert!(element(&rt, WINDOW_ERROR_KEY).is_none(), "there is nothing to send");
    fill(&mut rt, COMPOSER, "one");
    key(&mut rt, Key::Enter, Mods { shift: true, ..Mods::NONE });
    fill(&mut rt, COMPOSER, "two");
    let agent = |world: &World, text: &str| {
        let session = world.engine.session_of(text);
        world.engine.state().chats[&session].agent.clone()
    };
    for (text, expected) in [("one\ntwo", "plan"), ("three", "build")] {
        key(&mut rt, Key::Tab, Mods { shift: true, ..Mods::NONE });
        if value(&rt, COMPOSER).is_empty() {
            fill(&mut rt, COMPOSER, text);
        }
        hit(&mut rt, Key::Enter);
        until(&mut rt, "the turn", |rt| world.engine.prompts_of(text) == 1 && node(rt, STOP).is_some());
        assert_eq!(agent(&world, text), json!(expected));
        world.engine.end_turn(&world.engine.session_of(text));
        until(&mut rt, "the end of the turn", |rt| node(rt, STOP).is_none());
    }
    quit(host, vec![rt]);
}

/// A question that is answered on a page of the web opens that page. An address that is none is not handed to the
/// system.
#[test]
fn a_question_opens_the_page_it_points_to() {
    let world = World::new("chat-question");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = sent(&world, &mut rt, TALK[0]);
    let page = "https://example.com/authorize?state=1";
    let field = |key: &str, url: &str| json!({ "key": key, "type": "external", "title": key, "url": url });
    let form = json!({ "id": "frm_1", "sessionID": session, "title": "Sign in to the calendar",
        "fields": [field("page", page), field("program", "file:///bin/sh")] });
    world.engine.state().publish("form.created", &json!({ "form": form }), "");
    until(&mut rt, "the question", |rt| node(rt, elicitation_page(0)).is_some());
    press(&mut rt, elicitation_page(0));
    assert_eq!(rt.take_url_requests(), [page]);
    assert!(element(&rt, WINDOW_ERROR_KEY).is_none());
    press(&mut rt, elicitation_page(1));
    until(&mut rt, "the refusal", |rt| element(rt, WINDOW_ERROR_KEY).is_some());
    assert!(rt.take_url_requests().is_empty());
    quit(host, vec![rt]);
}

/// A plugin has something to do when the user is done with a chat, and when a chat waits for them. It hears of the first
/// once no window has the chat any more and nothing goes on in it, and of the second whether the user is there or not.
/// The pages beside a chat are none it was left for, and a window that closes leaves its chat as it is.
#[test]
fn the_plugins_hear_when_a_chat_is_left_and_when_it_waits_for_the_user() {
    let world = World::new("chat-plugins");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let hears = |rt: &mut Runtime<WindowShell>, of: &[(&str, ChatNews)]| {
        until(rt, "what its plugins hear", |_| world.engine.state().plugins_heard.len() >= of.len());
        // What comes too much comes by then too.
        (0..3).for_each(|_| refresh(rt));
        let heard = std::mem::take(&mut world.engine.state().plugins_heard);
        let heard: Vec<_> = heard.into_iter().map(|news| (news.session.as_str().to_owned(), news.news)).collect();
        assert_eq!(heard, of.iter().map(|(chat, news)| ((*chat).to_owned(), news.clone())).collect::<Vec<_>>());
    };
    let is_done = |session: &str| {
        let state = world.engine.state();
        let last = state.chats[session].messages.iter().rfind(|message| message["type"] != "idle").unwrap();
        ChatNews::Waits { for_what: ChatWaits::NextMessage, occurrence: last["id"].as_str().unwrap().to_owned() }
    };

    let first = sent(&world, &mut rt, "the first chat");
    hears(&mut rt, &[(&first, is_done(&first))]);
    go(&mut rt, Surface::Settings);
    go(&mut rt, Surface::Conversation);
    hears(&mut rt, &[]);
    press(&mut rt, NEW_CHAT_KEY);
    hears(&mut rt, &[(&first, ChatNews::Left(ChatLeft::ForNone))]);

    // It is left in the middle of its turn, and over when that is.
    let second = send(&world, &mut rt, "the second chat");
    press(&mut rt, &chat_key(&SessionId::new(&*first).unwrap()));
    hears(&mut rt, &[]);
    world.engine.ask(&second, "per_1", "bash", &["ls"]);
    let waits = |for_what: ChatWaits, occurrence: &str| ChatNews::Waits { for_what, occurrence: occurrence.to_owned() };
    hears(&mut rt, &[(&second, waits(ChatWaits::Permission("bash".into()), "per_1"))]);
    until(&mut rt, "the card", |rt| element(rt, &card("allow-once")).is_some());
    press(&mut rt, &card("allow-once"));
    world.engine.end_turn(&second);
    hears(&mut rt, &[(&second, is_done(&second)), (&second, ChatNews::Left(ChatLeft::ForAnother))]);

    // Of two windows with one chat the last one leaves it.
    let mut beside = window(&host);
    go_back_to(&host, &mut beside, &first);
    press(&mut rt, &chat_key(&SessionId::new(&*second).unwrap()));
    hears(&mut rt, &[]);
    let closing = id_of(&beside);
    drop(beside);
    host.close_window(closing);
    hears(&mut rt, &[]);

    // What a connector asks is told; what the model asks is a part of its turn.
    let asks = |id: &str, metadata: Value| {
        let field = json!({ "key": "city", "type": "string", "title": "City" });
        let form =
            json!({ "id": id, "sessionID": second, "title": "Where to?", "fields": [field], "metadata": metadata });
        world.engine.state().publish("form.created", &json!({ "form": form }), "");
    };
    asks("frm_1", json!({}));
    asks("frm_2", json!({ "kind": "mcp-elicitation", "server": "travel" }));
    hears(&mut rt, &[(&second, waits(ChatWaits::Answer("Where to?".into()), "frm_2"))]);

    sign_out_by_menu(&mut rt);
    until(&mut rt, "the sign-out", |rt| production::account_of(host_of(rt)).is_none());
    hears(&mut rt, &[(&second, ChatNews::Left(ChatLeft::SignedOut))]);
    quit(host, vec![rt]);
}

// ── a chat as a whole ───────────────────────────────────────────────────────────────────────

/// What the engine says of a context of 8,000 with `measured` in it, in the shape of `SessionContextUsage`.
fn context(measured: u64) -> Value {
    let bucket =
        |id: &str, tokens: u64, items: Value| json!({ "id": id, "tokens": tokens, "count": 1, "items": items });
    let rules = "/Library/Code Puppy/state/engine/codepuppy-identity.md";
    json!({
        "window": { "measured": measured, "limit": 8_000, "lastOutput": 10, "lastReasoning": 0 },
        "estimatedTotal": 550,
        "buckets": [
            bucket("baseline", 300, json!([{ "id": "a", "label": "Base harness prompt", "tokens": 300 }])),
            bucket("agents_local", 100, json!([{ "id": "b", "label": rules, "tokens": 100 }])),
            bucket("skills", 50, json!([{ "id": "c", "label": "pdf", "tokens": 50 }])),
            bucket("files", 100, json!([])),
        ],
    })
}

/// How full a chat is shows once it was answered, also after a restart. Opened, it says with what, and has the
/// chat summed up, in the tier it was sent in and not in the one picked since (`restore`); when the engine does not,
/// that is said and it can be tried again.
#[test]
fn a_chat_says_how_full_it_is_and_is_summed_up() {
    let world = World::new("chat-context");
    world.engine.state().context = context(1_000);
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    assert!(node(&rt, CONTEXT_BUTTON).is_none(), "there is no chat yet");
    let session = sent(&world, &mut rt, "the first message");
    let shown = |rt: &Runtime<WindowShell>, said: &str| label_of(rt, CONTEXT_BUTTON).as_deref() == Some(said);
    until(&mut rt, "how full it is", |rt| shown(rt, "Context usage 13%"));
    world.engine.state().context = context(4_000);
    choose_tier(&mut rt, PermissionTier::FullUnsandboxed);
    sent(&world, &mut rt, "the second message");
    choose_tier(&mut rt, PermissionTier::ReadOnly);
    until(&mut rt, "how full it is now", |rt| shown(rt, "Context usage 50%"));

    press(&mut rt, CONTEXT_BUTTON);
    assert_eq!(text_of(&rt, CONTEXT_AMOUNT).as_deref(), Some("4,000 of 8,000 used"));
    let groups = "Rules and memory  400\nSkills  50\nConversation  3,450\nFiles and tool results  100\nLeft  4,000";
    assert_eq!(reads(&rt, CONTEXT_GROUPS).as_deref(), Some(groups));
    assert_eq!(reads(&rt, CONTEXT_SOURCES).as_deref(), Some("Code Puppy identity  Rule  100\npdf  Skill  50"));
    world.engine.state().context = Value::Null;
    press(&mut rt, COMPACT);
    until(&mut rt, "why not", |rt| label_of(rt, WINDOW_ERROR_KEY).is_some());
    let why = label_of(&rt, WINDOW_ERROR_KEY).unwrap();
    assert_eq!(why, "The conversation couldn’t be compacted. You can try again.");
    assert!(shown(&rt, "Context usage 50%"), "it is as full as it was");
    world.engine.state().context = context(2_000);
    press(&mut rt, CONTEXT_BUTTON);
    press(&mut rt, COMPACT);
    until(&mut rt, "the request", |_| world.engine.state().compacted == [session.clone()]);
    // Ruling (I-41, permissions): the tier that is shown is the tier that runs; Compact switches to the user's
    // choice (`ReadOnly`) before running instead of keeping the previously submitted `FullUnsandboxed`.
    let compact = EngineControl::Compact {
        session: SessionId::new(session.as_str()).unwrap(),
        directory: world.directory().clone(),
        tier: Some(PermissionTier::ReadOnly),
    };
    poll_until(&host, "its answer", |host| host.engine_controls().last() == Some(&(compact.clone(), Ok(()))));
    assert!(node(&rt, CONTEXT_GROUPS).is_none(), "it closed");
    quit(host, vec![rt]);

    let host = world.start();
    let mut rt = window(&host);
    go_back_to(&host, &mut rt, &session);
    until(&mut rt, "how full it is after a restart", |rt| shown(rt, "Context usage 25%"));
    quit(host, vec![rt]);
}

/// The figures of a chat are read when they are opened. It is written where the user says, and nowhere when the
/// dialog is closed or the place takes no file.
#[test]
fn a_chat_says_what_it_comes_to_and_is_taken_along_in_a_file() {
    let world = World::new("chat-export");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    assert!(element(&rt, INFO_BUTTON).is_none());
    asked(&world, &mut rt, TALK[0], TALK[1]);
    let session = asked(&world, &mut rt, TALK[2], TALK[3]);
    world.engine.state().chats.get_mut(&session).unwrap().title = Some(String::from("Plans: Friday"));

    world.engine.state().mute = true;
    press(&mut rt, INFO_BUTTON);
    let unread = I18nCatalog::new(Locale::EnUs).text(Message::ChatInfoUnread);
    until(&mut rt, "why there are none", |rt| drawn(rt).iter().any(|(_, said)| said == unread));
    world.engine.state().mute = false;
    press(&mut rt, INFO_BUTTON);
    assert!(!drawn(&rt).iter().any(|(_, said)| said == unread));
    press(&mut rt, INFO_BUTTON);
    until(&mut rt, "the figures", |rt| reads(rt, INFO_FIGURES).is_some_and(|said| said.starts_with("Messages  4")));
    let figures = reads(&rt, INFO_FIGURES).unwrap();
    let begin = "Messages  4\nYour questions  2\nTool calls  0\nInput usage  0\nOutput usage  0\nStarted  20";
    assert!(figures.starts_with(begin), "{figures}");

    let folder = PathBuf::from(world.directory().as_str());
    let export = |rt: &mut Runtime<WindowShell>, format: &str, name: &str, place: Option<PathBuf>| {
        press(rt, format);
        until(rt, "the dialog", |rt| rt.file_dialog().is_some());
        let (_, options) = rt.file_dialog().unwrap();
        assert_eq!((options.directory.as_ref(), options.file_name.as_deref()), (Some(&folder), Some(name)));
        rt.resolve_file_dialog(place).unwrap();
        until(rt, "the end of it", |rt| element(rt, format).is_some_and(|button| !button.disabled));
    };
    export(&mut rt, EXPORT_MARKDOWN, "Plans  Friday.md", None);
    assert!(element(&rt, WINDOW_ERROR_KEY).is_none() && element(&rt, EXPORTED).is_none());
    let taken = folder.join("taken");
    std::fs::write(&taken, "a file").unwrap();
    export(&mut rt, EXPORT_MARKDOWN, "Plans  Friday.md", Some(taken.join("plans.md")));
    assert_eq!(label_of(&rt, WINDOW_ERROR_KEY).as_deref(), Some("The export failed"));
    assert!(element(&rt, EXPORTED).is_none());

    let [plans, whole] = ["plans.md", "plans.json"].map(|name| folder.join(name));
    export(&mut rt, EXPORT_MARKDOWN, "Plans  Friday.md", Some(plans.clone()));
    assert_eq!(text_of(&rt, EXPORTED), Some(format!("Exported {}", plans.display())));
    let [first, answer, second, last] = TALK;
    let text = format!(
        "# Plans: Friday\n\n## 用户\n\n{first}\n\n## 助手\n\n{answer}\n\n## 用户\n\n{second}\n\n## 助手\n\n{last}\n"
    );
    assert_eq!(std::fs::read_to_string(plans).unwrap(), text);
    export(&mut rt, EXPORT_JSON, "Plans  Friday.json", Some(whole.clone()));
    let document: Value = serde_json::from_slice(&std::fs::read(whole).unwrap()).unwrap();
    assert_eq!((&document["session"]["id"], &document["messages"][0]["text"]), (&json!(session), &json!(first)));
    quit(host, vec![rt]);
}

/// The message the engine makes of a command is one of the user like any other: its turn goes to the archive too,
/// once, and so does the one after it.
#[test]
fn the_turn_of_a_command_is_archived() {
    let world = World::new("chat-archive-command");
    furnish(&world);
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    // The archive keeps what ends after the sign-in.
    world.clock.advance_millis(1_000);
    let session = asked(&world, &mut rt, TALK[0], TALK[1]);
    fill(&mut rt, COMPOSER, "/deploy to staging");
    press(&mut rt, "conversation/send");
    until(&mut rt, "the message of the command", |rt| called(rt) == ["/deploy to staging"]);
    until(&mut rt, "the empty composer", |rt| value(rt, COMPOSER).is_empty());
    world.engine.say(&session, "deployed");
    world.engine.end_turn(&session);
    until(&mut rt, "deployed", |rt| shows(rt, "deployed") && node(rt, STOP).is_none());
    asked(&world, &mut rt, TALK[2], TALK[3]);
    until(&mut rt, "the turns", |_| world.platform.state().archived.len() >= 3);
    refresh(&mut rt);
    let archived = world.platform.state().archived.clone();
    let said = |turn: &Value| [0, 1].map(|index| turn["messages"][index]["text"].as_str().unwrap().to_owned());
    let command = ["Deploy the site: to staging", "deployed"];
    let said: Vec<_> = archived.iter().map(said).collect();
    assert_eq!(said, [[TALK[0], TALK[1]], command, [TALK[2], TALK[3]]]);
    quit(host, vec![rt]);
}

/// A finished turn goes to the archive of the website, with the file it was about. One the website did not take
/// goes there with the next, and each is there once and in order.
#[test]
fn a_finished_turn_is_archived_also_when_the_website_was_away() {
    let world = World::new("chat-archive");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    // The archive keeps what ends after the sign-in.
    world.clock.advance_millis(1_000);
    press(&mut rt, COMPOSER);
    let picture = ClipboardImage::from_rgba(1, 1, &[200, 10, 10, 255]).unwrap();
    let png = picture.png().to_vec();
    rt.paste_content(ClipboardContent::new("").with_image(picture));
    until(&mut rt, "the picture", |rt| attached(rt).len() == 1);
    world.platform.state().offline = true;
    asked(&world, &mut rt, TALK[0], TALK[1]);
    until(&mut rt, "a try", |_| {
        world.platform.state().asked.iter().any(|(line, _)| line == "POST /api/chat-archive/turns")
    });
    assert!(world.platform.state().archived.is_empty());

    world.platform.state().offline = false;
    world.clock.advance_millis(1_000);
    asked(&world, &mut rt, TALK[2], TALK[3]);
    until(&mut rt, "both turns", |_| world.platform.state().archived.len() == 2);
    let archived = world.platform.state().archived.clone();
    let said = |turn: &Value| [0, 1].map(|index| turn["messages"][index]["text"].as_str().unwrap().to_owned());
    assert_eq!([said(&archived[0]), said(&archived[1])].concat(), TALK);
    let forms = world.platform.state().archive_forms.clone();
    let has_picture = |form: &Vec<u8>| form.windows(png.len()).any(|bytes| bytes == png);
    assert_eq!(forms.iter().map(has_picture).collect::<Vec<_>>(), [true, false]);
    quit(host, vec![rt]);
}

/// The archive has the files of a message as they were sent. One that is another by the end of the turn, whatever its name,
/// was never sent and stays out; one that was only written again is what it was. A document was sent as the copy that is
/// made of it, whatever became of the document since; a copy somebody wrote into is not that any more.
#[test]
fn only_the_files_that_were_sent_are_archived() {
    let world = World::new("chat-archive-files");
    furnish(&world);
    world.engine.state().files.push(String::from("named.png"));
    let folder = PathBuf::from(world.directory().as_str());
    let picture = |what: &str| format!("the picture {what}").into_bytes();
    let names =
        ["kept.png", "changed.png", "written-again.png", "kept.pdf", "changed.pdf", "written-into.pdf", "named.png"];
    let attached_names = &names[..6];
    for name in names {
        std::fs::write(folder.join(name), picture(name)).unwrap();
    }
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    // The archive keeps what ends after the sign-in.
    world.clock.advance_millis(1_000);
    let archives = |rt: &mut Runtime<WindowShell>, turns: usize, answer: &str, session: &str| {
        world.engine.say(session, answer);
        world.engine.end_turn(session);
        until(rt, answer, |rt| shows(rt, answer) && node(rt, STOP).is_none());
        until(rt, "the turn", |_| world.platform.state().archived.len() == turns);
        let form = world.platform.state().archive_forms.last().unwrap().clone();
        let has = |what: &str| form.windows(picture(what).len()).any(|bytes| bytes == picture(what));
        [&names[..], &["never sent"]].concat().into_iter().filter(|what| has(what)).collect::<Vec<_>>()
    };

    rt.drop_files(attached_names.iter().map(|name| folder.join(name)).collect(), None);
    until(&mut rt, "the files", |rt| attached(rt).len() == attached_names.len());
    let session = send(&world, &mut rt, TALK[0]);
    let message = world.engine.state().prompts.last().unwrap().1.clone();
    until(&mut rt, "what is in them", |_| {
        let (snapshot, message) = (host.session_snapshot(), MessageId::new(message.as_str()).unwrap());
        let read = |name: &&str| snapshot.files_sent(&message)?.get(&format!("file://{}", folder.join(name).display()));
        attached_names.iter().filter_map(read).filter(|file| file.read.is_some()).count() == attached_names.len()
    });
    std::fs::write(folder.join("changed.png"), picture("never sent")).unwrap();
    std::fs::write(folder.join("written-again.png"), picture("written-again.png")).unwrap();
    std::fs::write(folder.join("changed.pdf"), picture("never sent")).unwrap();
    let copies = std::fs::read_dir(folder.join(".codepuppy/attachments")).unwrap();
    let copies = copies.map(|copy| copy.unwrap().path().join("written-into.pdf"));
    std::fs::write(copies.into_iter().find(|copy| copy.exists()).unwrap(), picture("never sent")).unwrap();
    let attached_ones = archives(&mut rt, 1, TALK[1], &session);

    let names_it = |rt: &mut Runtime<WindowShell>| {
        fill(rt, COMPOSER, "look at @named");
        until(rt, "the files", |rt| picks(rt, "named.png").is_some());
        let file = picks(rt, "named.png").unwrap();
        press(rt, &file);
        let before = world.engine.prompts();
        press(rt, "conversation/send");
        until(rt, "the prompt", |_| world.engine.prompts() > before);
    };
    names_it(&mut rt);
    let named = archives(&mut rt, 2, TALK[3], &session);
    names_it(&mut rt);
    std::fs::write(folder.join("named.png"), picture("never sent")).unwrap();
    let changed = archives(&mut rt, 3, "both are", &session);
    assert_eq!(
        (attached_ones, named, changed),
        (vec!["kept.png", "written-again.png", "kept.pdf", "changed.pdf"], vec!["named.png"], Vec::<&str>::new())
    );
    quit(host, vec![rt]);
}

/// Builtin tool provenance metadata for a `subagent` call as the extension emits it.
fn subagent_display() -> Value {
    json!({
        "identity": { "source": "builtin", "origin": "", "name": "subagent" },
        "technicalId": "subagent",
        "authority": { "kind": "not-asserted" }
    })
}

/// A message with `<review-comments>` never shows raw tags in the conversation, when queued, or when edited.
#[test]
fn review_comments_are_hidden_in_sent_queued_and_edited_messages() {
    let world = World::new("chat-review-comments");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let raw =
        "please check\n<review-comments>\n- src/main.rs:2 (new, add)\n  > zwei\n  note: why zwei?\n</review-comments>";
    let _session = asked(&world, &mut rt, raw, "looks good");
    assert_eq!(rows(&rt), ["please check", "looks good"], "sent message must strip <review-comments>");
    assert!(
        !drawn(&rt).iter().any(|(_, text)| text.contains("<review-comments>")),
        "raw review-comments tag leaked into sent message: {:?}",
        drawn(&rt)
    );

    let edit = edit_button(&rt, "please check");
    press(&mut rt, &edit);
    until(&mut rt, "the reverted banner", |rt| says(rt, REVERTED).is_some());
    assert_eq!(value(&rt, COMPOSER), "please check", "editing must not show raw <review-comments>");
    press(&mut rt, UNDO_EDIT);
    until(&mut rt, "back at the end", |rt| says(rt, REVERTED).is_none());

    // Start a running turn and queue a message containing `<review-comments>`.
    let _session = send(&world, &mut rt, "work on it");
    fill(&mut rt, COMPOSER, raw);
    key(&mut rt, Key::Enter, Mods::NONE);
    until(&mut rt, "the queued row", |rt| !waiting(rt).is_empty());
    assert_eq!(waiting(&rt), ["please check"], "queued row must strip <review-comments>");
    let queue_text = reads(&rt, QUEUE).unwrap_or_default();
    assert!(!queue_text.contains("<review-comments>"), "raw tag in queue: {queue_text}");
    assert!(queue_text.contains("1 review comments"), "comment count missing in queue: {queue_text}");
    quit(host, vec![rt]);
}

/// Why an answer waits (sign-in credential renewal) stays visible on the always-present steps line even when
/// steps are folded by the user or auto-folded because answering began.
#[test]
fn a_folded_turn_still_shows_why_it_waits_for_credentials() {
    let world = World::new("chat-renewal-folded");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = send(&world, &mut rt, "check the plan");
    {
        let mut engine = world.engine.state();
        let display = json!({
            "identity": { "source": "builtin", "origin": "", "name": "read" },
            "technicalId": "read",
            "authority": { "kind": "not-asserted" }
        });
        engine.publish(
            "session.step.started",
            &json!({ "sessionID": session, "assistantMessageID": "msg_a1" }),
            &session,
        );
        engine.publish(
            "session.tool.input.started",
            &json!({ "sessionID": session, "assistantMessageID": "msg_a1", "id": "call_1", "name": "read" }),
            &session,
        );
        engine.publish("session.tool.called", &json!({ "sessionID": session, "assistantMessageID": "msg_a1", "id": "call_1", "input": { "path": "notes.txt" } }), &session);
        engine.publish("session.tool.progress", &json!({ "sessionID": session, "assistantMessageID": "msg_a1", "id": "call_1", "metadata": { "codepuppyDisplay": display } }), &session);
        engine.publish("session.tool.success", &json!({ "sessionID": session, "assistantMessageID": "msg_a1", "id": "call_1", "metadata": { "codepuppyDisplay": display } }), &session);
    }
    let steps_key = |rt: &Runtime<WindowShell>| {
        rt.elements().into_iter().filter_map(|info| info.key).find(|key| key.ends_with(":steps"))
    };
    until(&mut rt, "the step line", |rt| {
        steps_key(rt).is_some() && element(rt, "conversation/item-tool:call_1").is_some()
    });
    let key_of_steps = steps_key(&rt).unwrap();
    // Fold the steps explicitly.
    press(&mut rt, &key_of_steps);
    assert!(element(&rt, "conversation/item-tool:call_1").is_none(), "steps should now be folded");

    {
        let mut platform = world.platform.state();
        platform.next.insert("POST /auth/token".into(), [Fate::Lost].into());
        platform.clock = Some(NOW + 2 * TOKEN_LIFE);
    }
    world.clock.advance_millis((TOKEN_LIFE + 60_000).try_into().unwrap());
    until(&mut rt, "the renewal try", |_| world.platform.count("POST /auth/token") == 2);
    refresh(&mut rt);

    let reason = I18nCatalog::new(Locale::EnUs).text(Message::AccountUnreachable);
    assert_eq!(
        label_of(&rt, &key_of_steps).as_deref(),
        Some(reason),
        "folded steps line must show why the turn waits without unfolding"
    );
    quit(host, vec![rt]);
}

/// A message sent while a turn or command runs is ALWAYS visible in exactly one place:
/// pressed / in-flight -> in the queue as "Waiting to be sent" (never flashing in chat);
/// taken by engine -> replaced by the engine's own row by id (still 1 row, never 2, never 0);
/// begun -> in the chat once and gone from the queue.
#[test]
fn a_message_sent_while_running_does_not_flash_in_the_conversation() {
    let queued_rows = |rt: &Runtime<WindowShell>| -> Vec<(String, Option<String>, bool)> {
        let catalog = I18nCatalog::new(Locale::EnUs);
        match node(rt, QUEUE) {
            Some(Node::Component(Component::QueuedInputsBar(queue))) => queue
                .rows
                .into_iter()
                .map(|row| {
                    let note = row.note.map(|label| match label {
                        ChoiceLabel::Text(text) => text,
                        ChoiceLabel::Message(key) => catalog.text_or_key(key).to_owned(),
                    });
                    let actionable = !row.items.is_empty() || row.last.is_some();
                    (row.text, note, actionable)
                })
                .collect(),
            _ => Vec::new(),
        }
    };
    let waits_words = I18nCatalog::new(Locale::EnUs).text(Message::ConversationWaitsToGo).to_owned();

    let world = World::new("chat-no-flash");
    furnish(&world);
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = send(&world, &mut rt, "first");

    // 1. Pressed + 2. In flight while a turn runs: gate POST /prompt so we observe both moments deterministically.
    let gate = std::sync::Arc::new(StepGate::default());
    world.engine.state().prompt_gate = Some(std::sync::Arc::clone(&gate));
    fill(&mut rt, COMPOSER, "wait in line");
    rt.key(KeyEvent { key: Key::Enter, mods: Mods::NONE });
    rt.frame(0.0);
    assert_eq!(rows(&rt), ["first"], "pressed follow-up must not flash in the conversation timeline");
    assert_eq!(
        queued_rows(&rt),
        vec![(String::from("wait in line"), Some(waits_words.clone()), false)],
        "pressed follow-up must stand in the queue as Waiting to be sent"
    );
    // It is written down first, and the host hears from the disk that it is.
    until(&mut rt, "that it is in flight", |_| gate.entered() == 1);
    rt.invalidate();
    rt.frame(0.0);
    assert_eq!(rows(&rt), ["first"], "in-flight follow-up must not flash in the conversation timeline");
    assert_eq!(
        queued_rows(&rt),
        vec![(String::from("wait in line"), Some(waits_words.clone()), false)],
        "in-flight follow-up must remain in the queue as Waiting to be sent until engine takes it"
    );
    gate.release(1);
    assert_eq!(gate.overstayed(), 0);

    // 3. Taken by engine: engine's own row takes its place by id (still 1 row, actionable, no longer 'Waiting to be sent').
    until(&mut rt, "enqueued by engine", |rt| waiting(rt) == ["wait in line"]);
    assert_eq!(rows(&rt), ["first"]);
    assert_eq!(
        queued_rows(&rt),
        vec![(String::from("wait in line"), None, true)],
        "engine row replaces in-flight row by id without duplicating"
    );

    // 3. Begun: delivered into the chat once and gone from the queue.
    {
        let mut engine = world.engine.state();
        let item = engine.chats[&session].inbox[0].clone();
        engine.end_turn(&session, "completed");
        engine.deliver(&session, &item);
    }
    until(&mut rt, "follow-up begun in chat", |rt| rows(rt) == ["first", "wait in line"]);
    assert_eq!(queued_rows(&rt), Vec::new(), "begun follow-up leaves the queue");

    // 4. Behind a long command waiting for approval: stays visible in the queue until handed to the engine.
    world.engine.end_turn(&session);
    until(&mut rt, "idle before command", |rt| node(rt, STOP).is_none());
    world.engine.state().asks_first = Some("per_cmd_wait");
    fill(&mut rt, COMPOSER, "/deploy to staging");
    press(&mut rt, "conversation/send");
    until(&mut rt, "command approval card", |rt| element(rt, &card("allow-once")).is_some());
    empty(&mut rt, COMPOSER);
    fill(&mut rt, COMPOSER, "behind command");
    hit(&mut rt, Key::Enter);
    until(&mut rt, "waiting behind command", |rt| node(rt, HELD).is_some());
    assert!(!rows(&rt).iter().any(|row| row == "behind command"), "must not flash in chat while command waits");
    assert_eq!(
        queued_rows(&rt),
        vec![(String::from("behind command"), Some(waits_words), false)],
        "message waiting behind a long command must be visible in the queue"
    );
    quit(host, vec![rt]);
}

/// Editing an old message restores its attached review comments above the composer (including comments-only messages),
/// sends them again on resend, and restores the pre-edit draft and comments when undone.
#[test]
fn editing_a_message_preserves_review_comments_and_undo_restores_old_state() {
    let world = World::new("chat-edit-comments");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");

    let two_comments = "please check this\n<review-comments>\n\
        - src/a.rs:10 (new, add)\n  > let a = 1;\n  note: fix alpha\n\
        - src/b.rs:20 (old, del)\n  > let b = 2;\n  note: fix beta\n\
        </review-comments>";
    let session = asked(&world, &mut rt, two_comments, "reviewed");

    // Keep an unsent draft in the composer before editing.
    fill(&mut rt, COMPOSER, "unsent thought");
    let edit = edit_button(&rt, "please check this");
    press(&mut rt, &edit);
    until(&mut rt, "reverted for edit", |rt| says(rt, REVERTED).is_some());
    assert_eq!(value(&rt, COMPOSER), "please check this");
    assert!(
        element(&rt, "conversation/comments-0").is_some() && element(&rt, "conversation/comments-1").is_some(),
        "both review comments must appear above the composer when editing: {:?}",
        drawn(&rt)
    );

    // Undoing the edit restores the pre-edit draft and removes the restored comments.
    press(&mut rt, UNDO_EDIT);
    until(&mut rt, "edit undone", |rt| says(rt, REVERTED).is_none());
    assert_eq!(value(&rt, COMPOSER), "unsent thought");
    assert!(
        element(&rt, "conversation/comments-0").is_none(),
        "undoing edit must drop the edited message's restored comments"
    );

    // Edit again, change one word, send: engine receives both comments with the edited text.
    let edit = edit_button(&rt, "please check this");
    press(&mut rt, &edit);
    until(&mut rt, "reverted again", |rt| says(rt, REVERTED).is_some());
    assert!(element(&rt, "conversation/comments-0").is_some() && element(&rt, "conversation/comments-1").is_some());
    empty(&mut rt, COMPOSER);
    fill(&mut rt, COMPOSER, "please verify this");
    let before = world.engine.state().posted.len();
    press(&mut rt, "conversation/send");
    until(&mut rt, "edited prompt sent", |_| world.engine.state().posted.len() > before);
    let resent = last_prompt(&world)["text"].as_str().unwrap().to_owned();
    assert!(resent.starts_with("please verify this\n<review-comments>\n"), "edited text lost: {resent:?}");
    assert!(
        resent.contains("src/a.rs:10")
            && resent.contains("note: fix alpha")
            && resent.contains("src/b.rs:20")
            && resent.contains("note: fix beta"),
        "both review comments must be resent to the engine: {resent:?}"
    );
    assert_eq!(value(&rt, COMPOSER), "unsent thought", "pre-edit unsent draft comes back after resend");
    assert!(element(&rt, "conversation/comments-0").is_none());
    world.engine.say(&session, "verified");
    world.engine.end_turn(&session);
    until(&mut rt, "verified answer", |rt| shows(rt, "verified") && node(rt, STOP).is_none());

    // Comments-only message: editing restores its comment chip and can be sent again without extra text.
    empty(&mut rt, COMPOSER);
    let only_comment =
        "<review-comments>\n- src/only.rs:5 (new, add)\n  > let only = true;\n  note: check only\n</review-comments>";
    let _ = asked(&world, &mut rt, only_comment, "noted");
    let comment_edit = drawn(&rt)
        .into_iter()
        .find(|(key, said)| key.ends_with(":comment-0:note") && said == "check only")
        .expect("comments-only message on screen")
        .0
        .replace(":comment-0:note", ":edit");
    press(&mut rt, &comment_edit);
    until(&mut rt, "reverted comments-only", |rt| says(rt, REVERTED).is_some());
    assert_eq!(value(&rt, COMPOSER), "");
    assert!(
        element(&rt, "conversation/comments-0").is_some(),
        "comments-only message must restore its comment chip above composer"
    );
    let before = world.engine.state().posted.len();
    press(&mut rt, "conversation/send");
    until(&mut rt, "comments-only resent", |_| world.engine.state().posted.len() > before);
    let resent_only = last_prompt(&world)["text"].as_str().unwrap().to_owned();
    assert!(
        resent_only.contains("src/only.rs:5") && resent_only.contains("note: check only"),
        "comments-only resend must send the comment back to the engine: {resent_only:?}"
    );
    quit(host, vec![rt]);
}

/// A window shows waiting approvals of EVERY chat in the project it stands in, on every page, one at a time:
/// the open chat's first, else the oldest, naming whose chat it is; a chat of another project never appears here.
#[test]
fn an_approval_of_another_chat_in_the_same_project_is_shown_and_answerable_everywhere() {
    let world = World::new("chat-approval-project-wide");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");

    // Chat A runs in Project 1.
    let chat_a = send(&world, &mut rt, "chat alpha");

    // Same window switches to Chat B in Project 1.
    host.open_chat_session(id_of(&rt), None).unwrap();
    refresh(&mut rt);
    let chat_b = send(&world, &mut rt, "chat beta");
    assert_ne!(chat_a, chat_b);

    // Chat A asks for two approvals while the window shows Chat B.
    world.engine.ask(&chat_a, "per_a1", "bash", &["echo from-A-1"]);
    world.engine.ask(&chat_a, "per_a2", "bash", &["echo from-A-2"]);
    until(&mut rt, "chat A card shown on chat B", |rt| {
        element(rt, &card("allow-once")).is_some() && reads(rt, APPROVAL).unwrap_or_default().contains("echo from-A-1")
    });
    let shown_on_b = reads(&rt, APPROVAL).unwrap_or_default();
    assert!(shown_on_b.contains("chat alpha"), "card for another chat must name its chat title: {shown_on_b:?}");

    // Switching to Settings still shows Chat A's card with Chat A's title.
    go(&mut rt, Surface::Settings);
    let shown_on_settings = reads(&rt, APPROVAL).unwrap_or_default();
    assert!(
        shown_on_settings.contains("echo from-A-1") && shown_on_settings.contains("chat alpha"),
        "Settings must show Chat A's approval card and chat title: {shown_on_settings:?}"
    );

    // Open a second window in ANOTHER project and have Chat C ask for approval there.
    let other_dir = std::fs::canonicalize(&world.root.path).unwrap().join("other-project");
    std::fs::create_dir_all(&other_dir).unwrap();
    let mut rt_other = window(&host);
    host.workspace_action(
        id_of(&rt_other),
        feature_workspace::FeatureAction::OpenDirectory { path: other_dir.to_str().unwrap().to_owned() },
    )
    .unwrap();
    until(&mut rt_other, "other project opened", |rt| {
        host.chat(id_of(rt)).is_some_and(|chat| chat.directory.as_str() == other_dir.to_str().unwrap())
    });
    let chat_c = send(&world, &mut rt_other, "chat gamma");
    world.engine.ask(&chat_c, "per_c", "bash", &["echo from-other-project"]);
    until(&mut rt_other, "other project card", |rt| {
        reads(rt, APPROVAL).unwrap_or_default().contains("echo from-other-project")
    });
    refresh(&mut rt);
    assert!(
        !reads(&rt, APPROVAL).unwrap_or_default().contains("echo from-other-project"),
        "approval of another project must not appear in Project 1's window"
    );

    // Answer Chat A's first request from Settings: answer goes to Chat A, and per_a2 follows immediately.
    press(&mut rt, &card("allow-once"));
    until(&mut rt, "per_a1 answered and per_a2 shown", |rt| {
        world.engine.answers_to("per_a1").len() == 1
            && reads(rt, APPROVAL).unwrap_or_default().contains("echo from-A-2")
    });
    assert_eq!(world.engine.answers_to("per_a1").into_iter().map(|(d, _)| d).collect::<Vec<_>>(), ["once"]);

    // Back on Chat B: Chat B's own request shows FIRST ahead of Chat A's per_a2.
    go(&mut rt, Surface::Conversation);
    world.engine.ask(&chat_b, "per_b", "bash", &["echo from-B"]);
    until(&mut rt, "open chat B request shown first", |rt| {
        reads(rt, APPROVAL).unwrap_or_default().contains("echo from-B")
    });
    press(&mut rt, &card("allow-once"));
    until(&mut rt, "per_a2 returns after per_b", |rt| {
        world.engine.answers_to("per_b").len() == 1 && reads(rt, APPROVAL).unwrap_or_default().contains("echo from-A-2")
    });
    press(&mut rt, &card("allow-once"));
    until(&mut rt, "no cards left in project 1", |rt| {
        world.engine.answers_to("per_a2").len() == 1 && element(rt, &card("allow-once")).is_none()
    });
    // Project 2's request is untouched and still waiting in Project 2's window.
    refresh(&mut rt_other);
    assert!(reads(&rt_other, APPROVAL).unwrap_or_default().contains("echo from-other-project"));
    quit(host, vec![rt, rt_other]);
}

/// A queued message shows the tier it will run in when that differs from the tier currently shown by the chat.
#[test]
fn a_queued_message_says_its_tier_when_different_from_the_chat() {
    let world = World::new("chat-queue-tier");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let _session = send(&world, &mut rt, "first");

    fill(&mut rt, COMPOSER, "second");
    key(&mut rt, Key::Enter, Mods::NONE);
    until(&mut rt, "queued", |rt| waiting(rt) == ["second"]);
    assert!(!reads(&rt, QUEUE).unwrap_or_default().contains("Runs in"), "matching tier shows no extra note");

    choose_tier(&mut rt, PermissionTier::Ask);
    assert_eq!(waiting(&rt), ["second"], "queued text itself stays intact");
    let queue_text = reads(&rt, QUEUE).unwrap_or_default();
    assert!(queue_text.contains("Runs in Auto"), "queued row must show its run tier: {queue_text}");

    choose_tier(&mut rt, PermissionTier::Auto);
    assert!(!reads(&rt, QUEUE).unwrap_or_default().contains("Runs in"), "matching tier again hides note");
    quit(host, vec![rt]);
}

/// Escape returns focus to the composer and never dismisses the approval card, even on repeated presses.
#[test]
fn escape_returns_focus_to_composer_and_never_dismisses_approval() {
    let world = World::new("chat-approval-esc");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = send(&world, &mut rt, "run something");
    world.engine.ask(&session, "per_esc", "bash", &["echo keep-me"]);
    until(&mut rt, "the approval card", |rt| element(rt, &card("allow-once")).is_some());

    key(&mut rt, Key::Escape, Mods::NONE);
    assert_eq!(focused(&rt).as_deref(), Some(COMPOSER), "first Escape returns focus to composer");
    assert!(element(&rt, &card("allow-once")).is_some(), "approval card stays after first Escape");

    key(&mut rt, Key::Escape, Mods::NONE);
    assert!(element(&rt, &card("allow-once")).is_some(), "approval card must not go away on second Escape");

    key(&mut rt, Key::Escape, Mods::NONE);
    assert!(element(&rt, &card("allow-once")).is_some(), "approval card must still stay on third Escape");
    quit(host, vec![rt]);
}

/// A waiting approval is visible, non-modal, and answerable from every page of the window.
#[test]
fn an_approval_is_seen_and_answerable_from_every_page() {
    let world = World::new("chat-approval-everywhere");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = send(&world, &mut rt, "run everywhere");
    world.engine.ask(&session, "per_every", "bash", &["echo everywhere"]);
    until(&mut rt, "the approval card", |rt| element(rt, &card("allow-once")).is_some());

    for surface in [Surface::Settings, Surface::Models, Surface::Customization, Surface::Automations, Surface::Account]
    {
        go(&mut rt, surface);
        assert!(element(&rt, &card("allow-once")).is_some(), "approval card must be shown on {surface:?}");
        assert!(
            reads(&rt, APPROVAL).unwrap_or_default().contains("echo everywhere"),
            "approval details must be readable on {surface:?}: {:?}",
            reads(&rt, APPROVAL)
        );
    }

    // Non-modal: controls on Settings remain clickable while the approval card floats, and answering works there.
    go(&mut rt, Surface::Settings);
    press(&mut rt, "settings/tab-appearance");
    assert!(element(&rt, "settings/tab-appearance").is_some());
    press(&mut rt, &card("allow-once"));
    until(&mut rt, "answered from settings", |rt| element(rt, &card("allow-once")).is_none());
    let answers: Vec<_> = world.engine.answers_to("per_every").into_iter().map(|(decision, _)| decision).collect();
    assert_eq!(answers, ["once"]);
    quit(host, vec![rt]);
}

/// A subagent's step shows the model it works on and who pays when different from the chat's own, and says in
/// half a line when a requested model (`insteadOf`) was not used.
#[test]
fn a_subagent_card_shows_its_model_payer_and_instead_of() {
    let world = World::new("chat-subagent-model");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let selected = host.window_models(id_of(&rt)).selected.unwrap();
    let chat_provider = selected.provider_id.as_str().to_owned();
    let chat_model = selected.model_id.as_str().to_owned();
    let session = send(&world, &mut rt, "delegate work");
    {
        let mut engine = world.engine.state();
        let display = subagent_display();
        engine.publish(
            "session.step.started",
            &json!({
                "sessionID": session,
                "assistantMessageID": "msg_sub_m",
                "model": { "providerID": chat_provider, "id": chat_model }
            }),
            &session,
        );
        let calls = [
            ("call_byok", "BYOK worker", json!({ "model": { "providerID": "anthropic", "id": "claude-sonnet-4" } })),
            (
                "call_fallback",
                "Fallback worker",
                json!({
                    "model": { "providerID": chat_provider, "id": chat_model },
                    "insteadOf": { "providerID": "anthropic", "id": "claude-opus-4" }
                }),
            ),
            ("call_same", "Same worker", json!({ "model": { "providerID": chat_provider, "id": chat_model } })),
        ];
        for (id, desc, work_model) in calls {
            engine.publish(
                "session.tool.input.started",
                &json!({ "sessionID": session, "assistantMessageID": "msg_sub_m", "id": id, "name": "subagent" }),
                &session,
            );
            engine.publish("session.tool.called", &json!({ "sessionID": session, "assistantMessageID": "msg_sub_m", "id": id, "input": { "agent": "general", "description": desc, "prompt": "go" } }), &session);
            let meta = json!({ "codepuppyDisplay": display, "codepuppyWorkModel": work_model });
            engine.publish(
                "session.tool.success",
                &json!({ "sessionID": session, "assistantMessageID": "msg_sub_m", "id": id, "metadata": meta }),
                &session,
            );
        }
    }
    world.engine.say(&session, "all done");
    world.engine.end_turn(&session);
    until(&mut rt, "the answer", |rt| shows(rt, "all done") && node(rt, STOP).is_none());
    let steps_key =
        rt.elements().into_iter().filter_map(|info| info.key).find(|key| key.ends_with(":steps")).expect("steps line");
    press(&mut rt, &steps_key);
    let byok = label_of(&rt, "conversation/item-tool:call_byok").unwrap_or_default();
    assert!(
        byok.contains("claude-sonnet-4") && byok.contains("Your own key"),
        "BYOK subagent must show model and user payer: {byok:?}"
    );
    let fallback = label_of(&rt, "conversation/item-tool:call_fallback").unwrap_or_default();
    assert!(
        fallback.contains("not claude-opus-4") && fallback.contains("Billed by Code Puppy"),
        "fallback subagent must show insteadOf and platform payer: {fallback:?}"
    );
    let same = label_of(&rt, "conversation/item-tool:call_same").unwrap_or_default();
    assert!(
        !same.contains("Billed by Code Puppy") && !same.contains("Your own key"),
        "same-model subagent without insteadOf must not repeat chat model/payer: {same:?}"
    );
    quit(host, vec![rt]);
}

/// A long video takes minutes: its step says that it is uploaded and how large it is, and then that it is looked at.
#[test]
fn the_step_of_a_video_says_what_it_is_at() {
    let world = World::new("chat-video-progress");
    let host = world.start();
    let of_the_cloud = [String::from("cloud_video_understand")].into();
    host.set_trusted_tool_bindings(TrustedBindingSet::of(OwnTools { of_the_cloud, ..OwnTools::default() }));
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = send(&world, &mut rt, "what is said in talk.mp4");
    let tell = |kind: &str, more: Value| {
        let mut data = json!({ "sessionID": session, "assistantMessageID": "msg_v", "id": "call_v" });
        data.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        world.engine.state().publish(kind, &data, &session);
    };
    tell("session.step.started", json!({}));
    tell("session.tool.input.started", json!({ "name": "cloud_video_understand" }));
    tell("session.tool.called", json!({ "input": { "question": "what is said" } }));
    let display = json!({
        "identity": { "source": "plugin", "origin": "codepuppy-cloud", "name": "cloud_video_understand" },
        "technicalId": "cloud_video_understand",
        "authority": {
            "kind": "codepuppy-cloud", "bindingId": "native:codepuppy-cloud",
            "evidenceDigest": format!("sha256:{}", "ab".repeat(32)),
        },
        "location": { "kind": "local" },
    });
    tell("session.tool.progress", json!({ "metadata": { "codepuppyDisplay": display } }));
    let is_at = |progress: Value| {
        tell("session.tool.progress", json!({ "metadata": { "codepuppy.video.progress": progress } }));
    };
    let reads = |rt: &Runtime<WindowShell>, words: &str| {
        let key = rt.elements().into_iter().filter_map(|info| info.key).find(|key| key.ends_with(":steps"));
        key.and_then(|key| label_of(rt, &key)).is_some_and(|label| label.contains(words))
    };
    is_at(json!({ "phase": "uploading", "completed": 0, "total": 3_670_016, "unit": "bytes" }));
    until(&mut rt, "the upload", |rt| reads(rt, "Uploading") && reads(rt, "0 B / 3.5 MB"));
    is_at(json!({ "phase": "understanding", "completed": 0, "total": 1, "unit": "items" }));
    until(&mut rt, "the look at it", |rt| reads(rt, "Understanding video") && !reads(rt, "3.5 MB"));
    let text = json!([{ "type": "text", "text": "a talk" }]);
    tell("session.tool.success", json!({ "metadata": { "codepuppyDisplay": display }, "content": text }));
    until(&mut rt, "its end", |rt| !reads(rt, "Understanding video"));
    quit(host, vec![rt]);
}

/// A subagent (`task`) step is marked as waiting for the user while its child's approval stands in the parent chat.
#[test]
fn a_subagent_step_waits_when_its_child_asks_for_approval() {
    let world = World::new("chat-subagent-waits");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = send(&world, &mut rt, "run helper");
    {
        let mut engine = world.engine.state();
        let display = subagent_display();
        let child = "ses_child_1";
        let location = engine.chats[&session].location.clone();
        let child_chat = entrypoints::Chat { location, ..entrypoints::Chat::default() };
        engine.chats.insert(child.to_owned(), child_chat);
        engine.publish(
            "session.created",
            &json!({ "sessionID": child, "parentID": session, "title": "Checks files" }),
            child,
        );
        engine.publish(
            "session.step.started",
            &json!({ "sessionID": session, "assistantMessageID": "msg_sub_w" }),
            &session,
        );
        engine.publish(
            "session.tool.input.started",
            &json!({ "sessionID": session, "assistantMessageID": "msg_sub_w", "id": "call_sub", "name": "subagent" }),
            &session,
        );
        engine.publish("session.tool.called", &json!({ "sessionID": session, "assistantMessageID": "msg_sub_w", "id": "call_sub", "input": { "agent": "general", "description": "Checks files", "prompt": "check" } }), &session);
        let meta = json!({ "codepuppyDisplay": display, "sessionID": child });
        // Real subagent returns a background handle immediately while the child keeps running.
        engine.publish(
            "session.tool.success",
            &json!({ "sessionID": session, "assistantMessageID": "msg_sub_w", "id": "call_sub", "metadata": meta }),
            &session,
        );
        engine.ask(child, "per_child_1", "bash", &["echo child"]);
    }
    until(&mut rt, "child approval card", |rt| element(rt, &card("allow-once")).is_some());
    let step_state = |rt: &Runtime<WindowShell>| {
        host_of(rt)
            .page(id_of(rt))
            .unwrap()
            .component::<TurnStep>("conversation/item-tool:call_sub")
            .map(|step| step.state)
    };
    assert_eq!(
        step_state(&rt),
        Some(TurnStepState::Waiting),
        "subagent step must be marked waiting while its child waits for approval"
    );
    press(&mut rt, &card("allow-once"));
    until(&mut rt, "approval answered", |rt| element(rt, &card("allow-once")).is_none());
    assert_eq!(step_state(&rt), Some(TurnStepState::Done), "subagent step returns to done once answered");
    quit(host, vec![rt]);
}

/// A press on what a step leads to: the file it wrote is shown, whatever is in its name, and so is the chat of the subagent
/// it sent out.
#[test]
fn a_step_opens_the_file_it_wrote_and_the_chat_it_began() {
    let world = World::new("chat-step-opens");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = send(&world, &mut rt, "write it down");
    let name = "100% #1?.txt";
    // Two whose names differ in nothing one sees in a line of words.
    let (changed, beside) = ("docs/Q1  plan.md", "docs/Q1 plan.md");
    let root = PathBuf::from(world.directory().as_str());
    std::fs::create_dir(root.join("docs")).unwrap();
    for (name, says) in [(name, "the numbers add up"), (changed, "the new plan"), (beside, "the plan of last year")] {
        std::fs::write(root.join(name), says).unwrap();
    }
    {
        let mut engine = world.engine.state();
        let location = engine.chats[&session].location.clone();
        engine.chats.insert("ses_child_1".into(), entrypoints::Chat { location, ..entrypoints::Chat::default() });
        let created = json!({ "sessionID": "ses_child_1", "parentID": session, "title": "Checks files" });
        engine.publish("session.created", &created, "ses_child_1");
        let mut tells = |kind: &str, mut data: serde_json::Value| {
            (data["sessionID"], data["assistantMessageID"]) = (json!(session), json!("msg_w"));
            engine.publish(kind, &data, &session);
        };
        tells("session.step.started", json!({}));
        let own = |name: &str| {
            json!({ "identity": { "source": "builtin", "origin": "", "name": name }, "technicalId": name,
                "authority": { "kind": "not-asserted" } })
        };
        let writes = json!({ "path": name, "content": "the numbers add up" });
        let changes = json!({ "path": changed, "oldString": "an old", "newString": "the new" });
        let sends = json!({ "agent": "general", "description": "Checks files", "prompt": "check" });
        for (id, tool, input, metadata) in [
            ("call_w", "write", writes, json!({ "codepuppyDisplay": own("write") })),
            ("call_e", "edit", changes, json!({ "codepuppyDisplay": own("edit") })),
            (
                "call_s",
                "subagent",
                sends,
                json!({ "codepuppyDisplay": subagent_display(), "sessionID": "ses_child_1" }),
            ),
        ] {
            tells("session.tool.input.started", json!({ "id": id, "name": tool }));
            tells("session.tool.called", json!({ "id": id, "input": input }));
            tells("session.tool.success", json!({ "id": id, "metadata": metadata }));
        }
    }
    // A turn that runs lists the last ones, and those before them behind a line.
    let earlier = |rt: &Runtime<WindowShell>| {
        rt.elements().into_iter().filter_map(|info| info.key).find(|key| key.ends_with(":steps:all"))
    };
    until(&mut rt, "the line for the first ones", |rt| earlier(rt).is_some());
    let line = earlier(&rt).unwrap();
    press(&mut rt, &line);
    let opens = |rt: &mut Runtime<WindowShell>, call: &str, words: &str| {
        let step = format!("conversation/item-tool:{call}");
        until(rt, call, |rt| element(rt, &step).is_some());
        press(rt, &step);
        let keys = rt.elements().into_iter().filter_map(|info| info.key);
        let button = keys.into_iter().find(|key| key.starts_with(&step) && key.ends_with(":open")).unwrap();
        assert_eq!(label_of(rt, &button).as_deref(), Some(words));
        press(rt, &button);
    };
    for (call, says) in [("call_w", "the numbers add up"), ("call_e", "the new plan")] {
        opens(&mut rt, call, "Open in panel");
        until(&mut rt, "the file", |rt| {
            rt.elements().iter().any(|info| info.text.as_deref().is_some_and(|text| text.contains(says)))
        });
        go(&mut rt, Surface::Conversation);
    }
    opens(&mut rt, "call_s", "Open subsession");
    until(&mut rt, "the chat of the subagent", |rt| {
        let chat = host_of(rt).chat(id_of(rt)).and_then(|chat| chat.session);
        chat.is_some_and(|session| session.as_str() == "ses_child_1")
    });
    quit(host, vec![rt]);
}

/// The list under the answer that says which files its turn left.
fn left_files(rt: &Runtime<WindowShell>) -> Vec<(String, String)> {
    let is_file = |key: &str| key.starts_with("conversation/turn-") && key.contains(":files:");
    let is_named = |key: &str| key.rsplit(':').next().is_some_and(|last| last.parse::<usize>().is_ok());
    let files = rt.elements().into_iter().filter_map(|info| Some((info.key?, info.label?)));
    files.filter(|(key, _)| is_file(key) && is_named(key)).collect()
}

fn reads_file(rt: &Runtime<WindowShell>, text: &str) -> bool {
    rt.elements().iter().any(|info| info.text.as_deref().is_some_and(|shown| shown.contains(text)))
}

/// In a folder under version control the turn left what changed. The user sees it once the turn is over, with the rail
/// closed, and a press shows the file. One that is gone is only named.
#[test]
fn a_turn_that_is_over_lists_the_files_it_changed_and_opens_them() {
    let world = World::new("chat-turn-files");
    repository(&world.folder.path, &[("docs/plan.txt", "the plan as it is now")]);
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = send(&world, &mut rt, "change the plan");
    world.engine.say(&session, "I changed it");
    until(&mut rt, "the answer", |rt| shows(rt, "I changed it"));
    let file = |path: &str, status: &str, (more, less): (u32, u32)| json!({ "file": path, "status": status, "additions": more, "deletions": less, "patch": "" });
    world.engine.state().chats.get_mut(&session).unwrap().changed =
        vec![file("docs/plan.txt", "modified", (3, 1)), file("old.txt", "deleted", (0, 12))];
    refresh(&mut rt);
    assert_eq!(left_files(&rt), [], "the turn still works on them");

    world.engine.end_turn(&session);
    until(&mut rt, "the files", |rt| !left_files(rt).is_empty());
    let files = left_files(&rt);
    let said: Vec<&str> = files.iter().map(|(_, label)| label.as_str()).collect();
    assert_eq!(said, ["Open docs/plan.txt", "old.txt"]);
    for words in ["Files from this turn", "plan.txt", "21 B", "old.txt", "−12"] {
        assert!(rt.elements().iter().any(|info| info.text.as_deref() == Some(words)), "{words}: {:?}", drawn(&rt));
    }
    assert!(!reads_file(&rt, "the plan as it is now"));
    press(&mut rt, &files[0].0);
    until(&mut rt, "the file", |rt| reads_file(rt, "the plan as it is now"));
    quit(host, vec![rt]);
}

/// Without version control nothing is compared: the turn left the documents its calls say they made, and no source.
#[test]
fn a_turn_in_a_folder_without_version_control_lists_the_documents_it_made() {
    let world = World::new("chat-turn-documents");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = send(&world, &mut rt, "write the minutes");
    let folder = world.directory().as_str().to_owned();
    std::fs::write(Path::new(&folder).join("minutes.md"), "everybody agreed").unwrap();
    {
        let mut engine = world.engine.state();
        let display = json!({ "codepuppyDisplay": {
            "identity": { "source": "builtin", "origin": "", "name": "write" }, "technicalId": "write",
            "authority": { "kind": "not-asserted" }, "location": { "kind": "local" },
        } });
        let mut content = Vec::new();
        let tells = |engine: &mut EngineState, kind: &str, mut data: Value| {
            (data["sessionID"], data["assistantMessageID"]) = (json!(session), json!("msg_w"));
            engine.publish(kind, &data, &session);
        };
        tells(&mut engine, "session.step.started", json!({}));
        for (id, path) in [("call_1", format!("{folder}/minutes.md")), ("call_2", String::from("make.rs"))] {
            let input = json!({ "path": path, "content": "everybody agreed" });
            tells(&mut engine, "session.tool.input.started", json!({ "id": id, "name": "write" }));
            tells(&mut engine, "session.tool.called", json!({ "id": id, "input": input }));
            tells(&mut engine, "session.tool.success", json!({ "id": id, "metadata": display, "content": [] }));
            let state = json!({ "status": "completed", "input": input, "metadata": display, "content": [] });
            let time = json!({ "created": 1, "ran": 1, "completed": 2 });
            content.push(json!({ "type": "tool", "id": id, "name": "write", "time": time, "state": state }));
        }
        let said = json!({ "id": "msg_w", "type": "assistant", "time": { "created": 1 }, "content": content });
        engine.chats.get_mut(&session).unwrap().messages.push(said);
    }
    world.engine.end_turn(&session);
    until(&mut rt, "the document", |rt| !left_files(rt).is_empty());
    let files = left_files(&rt);
    assert_eq!(files.iter().map(|(_, label)| label.as_str()).collect::<Vec<_>>(), ["Open minutes.md"]);
    press(&mut rt, &files[0].0);
    until(&mut rt, "the document in the rail", |rt| reads_file(rt, "everybody agreed"));
    quit(host, vec![rt]);
}

/// A waiting message left behind in an idle chat — whether queued or already set to steer — goes out immediately
/// when the user presses "Send now".
#[test]
fn a_steering_message_left_waiting_in_an_idle_chat_sends_at_once() {
    let world = World::new("chat-idle-steer-now");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = send(&world, &mut rt, "first");
    // Enqueue a waiting message with delivery = "steer" while the turn runs, then stop to idle without delivering it.
    {
        let mut engine = world.engine.state();
        let item = json!({
            "id": "in_steer_idle",
            "sessionID": session,
            "time": { "created": NOW },
            "type": "user",
            "payload": { "text": "steer me now" },
            "delivery": "steer",
        });
        engine.chats.get_mut(&session).unwrap().inbox.push(item.clone());
        engine.publish(
            "session.inbox.enqueued",
            &json!({ "sessionID": session, "inboxID": "in_steer_idle", "item": item }),
            &session,
        );
    }
    until(&mut rt, "the waiting steer item", |rt| waiting(rt) == ["steer me now"]);
    press(&mut rt, STOP);
    until(&mut rt, "idle with waiting steer item", |rt| node(rt, STOP).is_none());
    assert_eq!(waiting(&rt), ["steer me now"]);

    let menu = queued_menu_key(QUEUE, 0);
    press(&mut rt, &menu);
    press(&mut rt, &menu_item_key(&menu, 0));
    until(&mut rt, "sent at once from idle chat", |rt| waiting(rt).is_empty() && shows(rt, "steer me now"));
    assert!(element(&rt, WINDOW_ERROR_KEY).is_none());
    quit(host, vec![rt]);
}

/// "Show custom agents" defaults to ON, persists across restart, hides custom agents from the composer list
/// when switched OFF while keeping built-in agents and the agent a chat already uses shown and usable.
#[test]
fn show_custom_agents_hides_custom_agents_across_restart_while_keeping_active_agent() {
    use feature_settings::{FeatureAction as SettingsAction, GeneralToggle};

    let world = World::new("chat-custom-agents-setting");
    furnish(&world);
    world.engine.state().has.insert(
        "agent",
        json!([
            { "id": "build", "mode": "primary", "hidden": false },
            { "id": "plan", "mode": "primary", "hidden": false },
            { "id": "general", "mode": "subagent", "hidden": false },
            { "id": "explore", "mode": "subagent", "hidden": false },
            { "id": "writer", "mode": "primary", "hidden": false },
            { "id": "helper", "mode": "both", "hidden": false },
        ]),
    );
    let writer_label = I18nCatalog::new(Locale::EnUs).agent_mode("writer");

    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    assert!(
        host.settings_snapshot().ui.unwrap().value.general.show_custom_agents,
        "showCustomAgents must default to ON"
    );

    // Default ON: both built-in and custom agents appear in the `@` list.
    fill(&mut rt, COMPOSER, "@");
    until(&mut rt, "custom agents listed by default", |rt| {
        picks(rt, &writer_label).is_some() && picks(rt, "@helper").is_some() && picks(rt, "@general").is_some()
    });
    let pick_writer = picks(&rt, &writer_label).unwrap();
    press(&mut rt, &pick_writer);
    let chat = sent(&world, &mut rt, "draft as writer");
    assert_eq!(world.engine.state().chats[&chat].agent, json!("writer"));

    // Switch OFF: the active custom agent stays shown and usable in this chat, while other custom agents hide.
    host.settings_action(id_of(&rt), SettingsAction::SetGeneral(GeneralToggle::ShowCustomAgents, false)).unwrap();
    host.flush_background();
    assert!(!host.settings_snapshot().ui.unwrap().value.general.show_custom_agents);
    fill(&mut rt, COMPOSER, "@");
    until(&mut rt, "mentions open with custom agents off", |rt| picks(rt, "@general").is_some());
    assert!(picks(&rt, &writer_label).is_some(), "active custom agent must stay shown when switch goes off");
    assert!(picks(&rt, "@helper").is_none(), "unused custom agent must hide when switch goes off");
    empty(&mut rt, COMPOSER);
    sent(&world, &mut rt, "still writer");
    assert_eq!(world.engine.state().chats[&chat].agent, json!("writer"));

    // Close and open again: setting stays OFF, fresh chat hides all custom agents while keeping built-ins.
    quit(host, vec![rt]);
    let host = world.start();
    let mut rt = window(&host);
    host.flush_background();
    assert!(
        !host.settings_snapshot().ui.unwrap().value.general.show_custom_agents,
        "showCustomAgents=false must persist across restart"
    );
    go_back_to(&host, &mut rt, &chat);
    until(&mut rt, "reopened chat loaded", |rt| shows(rt, "still writer"));
    fill(&mut rt, COMPOSER, "@");
    until(&mut rt, "reopened active custom agent chat offers", |rt| picks(rt, "@general").is_some());
    assert!(picks(&rt, &writer_label).is_some(), "active custom agent stays shown after restart");
    assert!(picks(&rt, "@helper").is_none(), "other custom agents stay hidden after restart");

    press(&mut rt, NEW_CHAT_KEY);
    fill(&mut rt, COMPOSER, "@");
    until(&mut rt, "fresh chat offers after restart", |rt| picks(rt, "@general").is_some());
    assert!(picks(&rt, "@explore").is_some(), "built-in subagents remain listed");
    assert!(picks(&rt, &writer_label).is_none(), "custom primary agent hidden after restart");
    assert!(picks(&rt, "@helper").is_none(), "custom subagent hidden after restart");

    // Switch back ON: custom agents return immediately.
    host.settings_action(id_of(&rt), SettingsAction::SetGeneral(GeneralToggle::ShowCustomAgents, true)).unwrap();
    host.flush_background();
    refresh(&mut rt);
    until(&mut rt, "custom agents return when switched on", |rt| {
        picks(rt, &writer_label).is_some() && picks(rt, "@helper").is_some()
    });
    quit(host, vec![rt]);
}
