//! Scenario (T10, T14, design §6.10): which model a prompt really runs on. A new chat without a pick of
//! its own runs on the saved default, however many follow each other; a pick is for the draft or the
//! session it was made in; a session goes on with its model. What counts is the model the engine has for
//! the session when the prompt arrives, over its own HTTP protocol and over real reopens of one data root.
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

use std::time::{Duration, Instant};

use codepuppy_contracts::entities::SessionId;
use codepuppy_contracts::models::{SelectedInvalidReason, SendBlockReason};
use codepuppy_contracts::settings::SettingsWriteError;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_ui::Message;
use codepuppy_ui::host::{Env, Runtime};
use entrypoints::*;
use feature_conversation::{COMPOSER, FeatureAction as ConversationAction, NEW_CHAT};
use feature_models::FeatureAction as ModelsAction;
use feature_settings::FeatureAction as SettingsAction;
use production::account_of;
use support::*;

const FLASH: &str = "deepseek-v4-flash";
const PRO: &str = "deepseek-v4-pro";
const FLASH_NAME: &str = "DeepSeek V4 Flash";
const PRO_NAME: &str = "DeepSeek V4 Pro";

fn window(host: &DesktopHost, surface: Surface) -> Runtime<WindowShell> {
    opened(host.open_window(surface).headless(VIEWPORT, Env::new(false, 2.0)))
}

/// Sends `text` from the chat `rt` shows and ends its turn. The session it went to, and the model the
/// engine has for that session.
fn sent_on(world: &World, rt: &mut Runtime<WindowShell>, text: &str) -> (String, String) {
    let session = send(world, rt, text);
    let model = world.engine.state().chats[&session].model["id"].as_str().unwrap_or("none named").to_owned();
    world.engine.end_turn(&session);
    until(rt, "the end of the turn", |rt| node(rt, "conversation/stop").is_none());
    (session, model)
}

/// Saves `name` as the model of new chats on the settings page and goes back to the chat.
fn save_default(rt: &mut Runtime<WindowShell>, name: &str) {
    go(rt, Surface::Settings);
    press(rt, "settings/tab-models");
    choose(rt, "settings/new-chat-option", name);
    go(rt, Surface::Conversation);
}

fn session_id(session: &str) -> SessionId {
    SessionId::new(session).unwrap()
}

/// Shows the past chat `session` in the window of `rt`.
fn go_back_to(host: &DesktopHost, rt: &mut Runtime<WindowShell>, session: &str) {
    host.open_chat_session(id_of(rt), Some(session_id(session))).unwrap();
    refresh(rt);
}

/// Picks `name` for the chat of `rt` in the picker.
fn pick(rt: &mut Runtime<WindowShell>, name: &str) {
    go(rt, Surface::Models);
    press(rt, "models/picker");
    choose(rt, "models/picker-option-platform", name);
    go(rt, Surface::Conversation);
}

/// The model the models page names for the chat of `rt`, once it is known what can run.
fn shown(host: &DesktopHost, rt: &mut Runtime<WindowShell>) -> String {
    go(rt, Surface::Models);
    if host.window_models(id_of(rt)).send_block.is_some() {
        press(rt, "models/picker");
        until(rt, "the models an engine has", |rt| host.window_models(id_of(rt)).send_block.is_none());
        press(rt, "models/picker");
    }
    let name = text_of(rt, "models/selected").expect("a model on the page");
    go(rt, Surface::Conversation);
    name
}

/// Flash was used and Pro saved as the default: every new chat runs on Pro, in this run and in the next,
/// and the chat that worked with Flash goes on with it.
#[test]
fn new_chats_run_on_the_saved_default_and_a_used_model_stays_with_its_own_chat() {
    let world = World::new("choice-default");
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation);
    ready_to_chat(&world, &mut rt, "acct_a");
    let (old, model) = sent_on(&world, &mut rt, "on the one I picked");
    assert_eq!(model, FLASH);

    save_default(&mut rt, PRO_NAME);
    for text in ["the first new one", "the second new one"] {
        press(&mut rt, NEW_CHAT);
        assert_eq!(shown(&host, &mut rt), PRO_NAME, "{text}");
        let (session, model) = sent_on(&world, &mut rt, text);
        assert_ne!(session, old);
        assert_eq!(model, PRO, "{text}");
    }
    go_back_to(&host, &mut rt, &old);
    assert_eq!(shown(&host, &mut rt), FLASH_NAME);
    assert_eq!(sent_on(&world, &mut rt, "again in the old one"), (old.clone(), FLASH.to_owned()));
    host.shutdown(PATIENCE);
    drop((rt, host));

    let host = world.start();
    let mut rt = window(&host, Surface::Conversation);
    assert_eq!(shown(&host, &mut rt), PRO_NAME, "the last used model is no choice of the new run");
    let (_, model) = sent_on(&world, &mut rt, "after a restart");
    assert_eq!(model, PRO);
    go_back_to(&host, &mut rt, &old);
    until(&mut rt, "its history", |rt| shows(rt, "on the one I picked"));
    assert_eq!(shown(&host, &mut rt), FLASH_NAME);
    assert_eq!(sent_on(&world, &mut rt, "in the old one after a restart"), (old, FLASH.to_owned()));
    world.nothing_left_this_computer();
}

/// A pick is for the chat it was made in, wherever that is shown, and waits with its draft. Another window
/// and another new chat know nothing of it, and what they send runs on the saved default.
#[test]
fn a_pick_belongs_to_one_chat_and_waits_with_its_draft_while_other_windows_send_on_the_default() {
    let world = World::new("choice-windows");
    let host = world.start();
    let mut first = window(&host, Surface::Conversation);
    ready_to_chat(&world, &mut first, "acct_a");
    save_default(&mut first, PRO_NAME);
    let (old, model) = sent_on(&world, &mut first, "the pick goes before the default");
    assert_eq!(model, FLASH);

    // Unsent: the draft and the pick of the next chat stay while the window is in the old one.
    press(&mut first, NEW_CHAT);
    pick(&mut first, FLASH_NAME);
    fill(&mut first, COMPOSER, "waits with its pick");
    go_back_to(&host, &mut first, &old);
    pick(&mut first, PRO_NAME);

    let mut second = window(&host, Surface::Conversation);
    assert_eq!(shown(&host, &mut second), PRO_NAME, "a new chat of another window");
    let (_, model) = sent_on(&world, &mut second, "from the other window");
    assert_eq!(model, PRO);
    // The old chat was not sent to since: here it is on its own model, and its pick is the first window's.
    go_back_to(&host, &mut second, &old);
    assert_eq!(shown(&host, &mut second), FLASH_NAME);
    let (_, model) = sent_on(&world, &mut first, "the old chat takes the new pick");
    assert_eq!(model, PRO);
    refresh(&mut second);
    assert_eq!(shown(&host, &mut second), PRO_NAME, "it is the chat's by now, in every window");

    press(&mut first, NEW_CHAT);
    assert_eq!(value(&first, COMPOSER), "waits with its pick");
    assert_eq!(shown(&host, &mut first), FLASH_NAME);
    press(&mut first, "conversation/send");
    until(&mut first, "the turn", |_| world.engine.prompts_of("waits with its pick") > 0);
    let session = world.engine.session_of("waits with its pick");
    assert_eq!(world.engine.state().chats[&session].model["id"], FLASH);
    world.nothing_left_this_computer();
}

/// The platform takes back the model that was picked for a chat: the chat says so and sends nothing until
/// another one is picked. The next new chat was never on it. The chat of before the account changed goes on
/// with its model under the new one, and new chats with the saved default.
#[test]
fn a_pick_that_cannot_run_any_more_keeps_its_reason_and_an_account_change_moves_no_chat() {
    let world = World::new("choice-gone");
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation);
    ready_to_chat(&world, &mut rt, "acct_a");
    save_default(&mut rt, PRO_NAME);
    let (old, _) = sent_on(&world, &mut rt, "on flash");

    go(&mut rt, Surface::Account);
    press(&mut rt, "account/sign-out");
    until(&mut rt, "the end of the session", |rt| {
        account_of(host_of(rt)).is_none() && host_of(rt).pending_background_jobs() == 0
    });
    refresh(&mut rt);
    sign_in(&world, &mut rt, "account/sign-in", "acct_b");
    go(&mut rt, Surface::Conversation);
    go_back_to(&host, &mut rt, &old);
    assert_eq!(shown(&host, &mut rt), FLASH_NAME);
    assert_eq!(sent_on(&world, &mut rt, "still on flash").1, FLASH);
    press(&mut rt, NEW_CHAT);
    assert_eq!(sent_on(&world, &mut rt, "new under the other account").1, PRO);

    press(&mut rt, NEW_CHAT);
    pick(&mut rt, FLASH_NAME);
    world.platform.state().models.retain(|model| model != FLASH);
    world.engine.state().platform.retain(|(_, model)| model != FLASH);
    go(&mut rt, Surface::Account);
    press(&mut rt, "account/refresh");
    go(&mut rt, Surface::Conversation);
    fill(&mut rt, COMPOSER, "never on another model");
    press(&mut rt, "conversation/send");
    refresh(&mut rt);
    let models = host.window_models(id_of(&rt));
    let gone = SelectedInvalidReason::ProviderGone;
    assert_eq!((models.executable_target, models.send_block), (None, Some(SendBlockReason::Selected(gone))));
    assert_eq!(models.selected.unwrap().model_id.as_str(), FLASH, "the pick is the user's");
    go(&mut rt, Surface::Models);
    assert_eq!(says(&rt, "models/selected-invalid"), Some(Message::selected_invalid(gone).key()));
    assert_eq!(world.engine.prompts_of("never on another model"), 0);
    pick(&mut rt, PRO_NAME);
    assert_eq!(value(&rt, COMPOSER), "never on another model", "nothing typed is lost");
    press(&mut rt, "conversation/send");
    until(&mut rt, "the turn", |_| world.engine.prompts_of("never on another model") > 0);
    world.nothing_left_this_computer();
}

/// Another window sends right after the default was saved, before the host has heard of that: what is saved
/// counts, for the model as for everything else of the message.
#[test]
fn a_message_sent_as_soon_as_a_default_is_saved_runs_on_it() {
    let world = World::new("choice-saved-now");
    let host = world.start();
    let mut first = window(&host, Surface::Conversation);
    ready_to_chat(&world, &mut first, "acct_a");
    save_default(&mut first, FLASH_NAME);
    let mut second = window(&host, Surface::Conversation);
    assert_eq!(shown(&host, &mut second), FLASH_NAME);

    let saved = || host.settings_snapshot().ui.map(|ui| ui.value.models.new_chat);
    let pro = SettingsAction::SetNewChatModel(format!("{PLATFORM}/{PRO}"));
    host.settings_action(id_of(&first), pro).unwrap();
    // The writer thread has saved it. No window looked again, so its receipt is still to be read.
    let deadline = Instant::now() + PATIENCE;
    while saved() != Some(format!("{PLATFORM}/{PRO}")) {
        assert!(Instant::now() < deadline, "{:?}", saved());
        std::thread::sleep(Duration::from_millis(1));
    }
    let text = "right after it was saved";
    host.conversation_action(id_of(&second), ConversationAction::EditDraft(text.to_owned())).unwrap();
    host.models_action(id_of(&second), ModelsAction::Send).unwrap();
    until(&mut second, "the prompt", |_| world.engine.prompts_of(text) > 0);
    let session = world.engine.session_of(text);
    assert_eq!(world.engine.state().chats[&session].model["id"], PRO);
}

/// A default that could not be saved is none: the page says so, and new chats run on the one before.
#[cfg(unix)]
#[test]
fn a_default_that_could_not_be_saved_changes_no_chat() {
    use std::os::unix::fs::PermissionsExt;

    let world = World::new("choice-unsaved");
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation);
    ready_to_chat(&world, &mut rt, "acct_a");
    sent_on(&world, &mut rt, "on the one I picked");
    save_default(&mut rt, PRO_NAME);
    until(&mut rt, "the default", |rt| {
        let settings = host_of(rt).settings_snapshot().ui;
        settings.is_some_and(|ui| ui.value.models.new_chat.ends_with(PRO))
    });
    let allow = |mode| std::fs::set_permissions(&world.root.path, std::fs::Permissions::from_mode(mode)).unwrap();
    allow(0o500);
    save_default(&mut rt, FLASH_NAME);
    go(&mut rt, Surface::Settings);
    let refused = Some(Message::settings_error(SettingsWriteError::WriteFailed).key());
    until(&mut rt, "the refusal", |rt| says(rt, "settings/error") == refused);
    allow(0o700);
    go(&mut rt, Surface::Conversation);
    press(&mut rt, NEW_CHAT);
    assert_eq!(shown(&host, &mut rt), PRO_NAME);
    assert_eq!(sent_on(&world, &mut rt, "on the default there is").1, PRO);
}
