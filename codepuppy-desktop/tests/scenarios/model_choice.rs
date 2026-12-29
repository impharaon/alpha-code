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

use codepuppy_contracts::entities::{AutomationId, SessionId};
use codepuppy_contracts::layout::LayoutKey;
use codepuppy_contracts::models::{SelectedInvalidReason, SendBlockReason};
use codepuppy_contracts::permissions::{PermissionTier, UNSANDBOXED_AGENT};
use codepuppy_desktop::bindings::sidebar::{NEW_CHAT_KEY, NEW_KEY};
use codepuppy_desktop::bindings::status::WINDOW_ERROR_KEY;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_models::BYOK_ADAPTERS;
use codepuppy_ui::host::{Env, Runtime};
use codepuppy_ui::{I18nCatalog, Locale, Message};
use entrypoints::*;
use feature_automation::{FeatureAction as AutomationAction, TextInput};
use feature_conversation::{COMPOSER, FeatureAction as ConversationAction, MODEL_BUTTON, MODELS};
use feature_models::FeatureAction as ModelsAction;
use feature_models::providers::ProvidersAction;
use production::account_of;
use serde_json::json;
use support::*;

const SENTENCE: &str = TextInput::Sentence.key();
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

/// Saves `name` as the model of new chats and goes back to the chat.
fn save_default(rt: &mut Runtime<WindowShell>, name: &str) {
    show_providers(rt);
    pick_option(rt, NEW_CHAT_MODEL, name);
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
        press(&mut rt, NEW_CHAT_KEY);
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
    press(&mut first, NEW_CHAT_KEY);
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

    press(&mut first, NEW_CHAT_KEY);
    assert_eq!(value(&first, COMPOSER), "waits with its pick");
    assert_eq!(shown(&host, &mut first), FLASH_NAME);
    press(&mut first, "conversation/send");
    until(&mut first, "the turn", |_| world.engine.prompts_of("waits with its pick") > 0);
    let session = world.engine.session_of("waits with its pick");
    assert_eq!(world.engine.state().chats[&session].model["id"], FLASH);
    world.nothing_left_this_computer();
}

/// Another window sends without a sandbox and with another model, and the engine does not take that model: the
/// message did not go out. The chat still shows the automatic tier in this window, so what is sent here runs in the
/// sandbox, also where the session was left without one after all.
#[test]
fn a_message_that_failed_half_way_leaves_the_chat_in_the_tier_it_shows() {
    let world = World::new("choice-tier");
    let host = world.start();
    let mut first = window(&host, Surface::Conversation);
    ready_to_chat(&world, &mut first, "acct_a");
    let (chat, _) = sent_on(&world, &mut first, "an automatic one");
    let mut second = window(&host, Surface::Conversation);
    go_back_to(&host, &mut second, &chat);
    assert_eq!(tier(&second), Some(PermissionTier::Auto));
    let works_as = || world.engine.state().chats[&chat].agent.clone();

    choose_tier(&mut first, PermissionTier::FullUnsandboxed);
    pick(&mut first, PRO_NAME);
    world.engine.state().refuses_next_model = true;
    fill(&mut first, COMPOSER, "does not go out");
    press(&mut first, "conversation/send");
    until(&mut first, "the refusal", |_| !world.engine.state().refuses_next_model);
    until(&mut first, "the text again", |rt| value(rt, COMPOSER) == "does not go out");
    assert_eq!(world.engine.prompts_of("does not go out"), 0);
    assert_ne!(works_as(), UNSANDBOXED_AGENT, "a turn that goes on there keeps its sandbox");

    refresh(&mut second);
    assert_eq!(tier(&second), Some(PermissionTier::Auto));
    sent_on(&world, &mut second, "from the other window");
    assert_ne!(works_as(), UNSANDBOXED_AGENT);

    // An application that ended half way through left it so.
    world.engine.state().chats.get_mut(&chat).unwrap().agent = json!(UNSANDBOXED_AGENT);
    refresh(&mut second);
    assert_eq!(tier(&second), Some(PermissionTier::Auto));
    sent_on(&world, &mut second, "once more");
    assert_ne!(works_as(), UNSANDBOXED_AGENT, "it runs in the tier it shows");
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
    sign_out_by_menu(&mut rt);
    until(&mut rt, "the end of the session", |rt| {
        account_of(host_of(rt)).is_none() && host_of(rt).pending_background_jobs() == 0
    });
    refresh(&mut rt);
    sign_in(&world, &mut rt, "account/sign-in", "acct_b");
    go(&mut rt, Surface::Conversation);
    go_back_to(&host, &mut rt, &old);
    assert_eq!(shown(&host, &mut rt), FLASH_NAME);
    assert_eq!(sent_on(&world, &mut rt, "still on flash").1, FLASH);
    press(&mut rt, NEW_CHAT_KEY);
    assert_eq!(sent_on(&world, &mut rt, "new under the other account").1, PRO);

    press(&mut rt, NEW_CHAT_KEY);
    pick(&mut rt, FLASH_NAME);
    world.platform.state().models.retain(|model| model != FLASH);
    world.engine.state().platform.retain(|(_, model)| model != FLASH);
    go(&mut rt, Surface::Account);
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

/// Whether `words` stand anywhere in the window.
fn reads(rt: &Runtime<WindowShell>, words: &str) -> bool {
    rt.elements().iter().any(|info| info.text.as_deref() == Some(words))
}

/// What the open list of the composer offers: the words of each row.
fn listed(rt: &Runtime<WindowShell>) -> Vec<String> {
    let row = |index: usize| element(rt, &format!("{MODELS}#{index}")).and_then(|info| info.label);
    (0..).map_while(row).collect()
}

/// The model of the next message is chosen where that is written, and so is the provider that still needs a key: its
/// form opens. Without an account only those are listed, beside the way to sign in.
#[test]
fn the_composer_offers_the_models_and_the_providers_that_need_a_key() {
    let world = World::new("choice-composer");
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation);
    ready_to_chat(&world, &mut rt, "acct_a");

    press(&mut rt, MODEL_BUTTON);
    let all = listed(&rt);
    let needs_key = I18nCatalog::new(Locale::EnUs).text(Message::ModelsListKeyMissing);
    let providers = sample(PROVIDER_LIST)["providers"].take();
    let names = BYOK_ADAPTERS.map(|adapter| {
        let known = providers.as_array().unwrap().iter().find(|provider| provider["id"] == adapter.id).unwrap();
        (known["name"].as_str().unwrap(), known["models"][0]["id"].as_str().unwrap())
    });
    let without_key = names.map(|(name, _)| format!("{name},{needs_key}"));
    assert!(names.iter().all(|(name, first)| reads(&rt, &format!("{first} · {name}"))), "{names:?}");
    // What each of the platform's costs is there to compare, and by which one that is counted.
    assert!(all[0].starts_with(FLASH_NAME) && all[0].ends_with(",In 1.0× · Out 1.0×"), "{all:?}");
    assert!(all[1].starts_with(PRO_NAME) && all[1].ends_with(",In 4.4× · Out 3.3×"), "{all:?}");
    assert!(reads(&rt, &format!("Price multiples relative to {FLASH_NAME}")));
    assert_eq!(all[2..], without_key);
    // The list is searched as soon as it is open.
    type_text(&mut rt, "v4 pro");
    assert_eq!(listed(&rt), [all[1].clone()]);
    press(&mut rt, &format!("{MODELS}#0"));
    assert!(listed(&rt).is_empty(), "the choice closes the list");
    assert!(element(&rt, MODEL_BUTTON).unwrap().label.unwrap().ends_with(PRO_NAME));
    assert_eq!(sent_on(&world, &mut rt, "on the one I chose here").1, PRO);

    press(&mut rt, MODEL_BUTTON);
    type_text(&mut rt, "智谱");
    assert_eq!(listed(&rt).len(), 1, "it is found by its name");
    press(&mut rt, &format!("{MODELS}#0"));
    assert_eq!(text_of(&rt, "models/byok-provider").as_deref(), Some("zhipuai"), "its form is open");
    go(&mut rt, Surface::Conversation);
    assert!(listed(&rt).is_empty(), "the list is closed on the way back");

    go(&mut rt, Surface::Account);
    sign_out_by_menu(&mut rt);
    until(&mut rt, "the end of the session", |rt| account_of(host_of(rt)).is_none());
    go(&mut rt, Surface::Conversation);
    press(&mut rt, NEW_CHAT_KEY);
    press(&mut rt, MODEL_BUTTON);
    assert_eq!(listed(&rt), without_key, "what needs an account is not listed without one");
    sign_in(&world, &mut rt, "conversation/models-sign-in", "acct_a");
    until(&mut rt, "the platform's models", |rt| listed(rt).len() == all.len());
    assert_eq!(listed(&rt), all);
    world.nothing_left_this_computer();
}

/// Over the models stands what those of the platform are paid from, as the account service says it when the list opens.
/// Whoever has nothing to pay with comes from a model to the page where one pays.
#[test]
fn the_list_of_the_composer_says_what_pays_and_leads_to_where_one_pays() {
    let world = World::new("choice-purse");
    let summary = "GET /v1/account/summary";
    world.platform.state().account_errors.insert(summary.to_owned(), 500);
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation);
    ready_to_chat(&world, &mut rt, "acct_a");
    press(&mut rt, MODEL_BUTTON);
    refresh(&mut rt);
    assert!(reads(&rt, "Account status could not be read"));
    world.platform.state().account_errors.clear();
    press(&mut rt, "conversation/models-read-account");
    until(&mut rt, "the membership", |rt| reads(rt, "Pro member · 5,600 left · resets on 12-26"));
    assert!(!reads(&rt, "Account status could not be read"));

    // What is there now is asked for when the list opens, and not again within half a minute.
    let reopened = |rt: &mut Runtime<WindowShell>| {
        press(rt, MODEL_BUTTON);
        assert!(listed(rt).is_empty());
        world.clock.advance_millis(31_000);
        press(rt, MODEL_BUTTON);
    };
    {
        let mut state = world.platform.state();
        state.summary["plan"] = json!({ "id": "none", "status": "none" });
        state.wallets.insert("acct_a".into(), 90_000);
    }
    reopened(&mut rt);
    until(&mut rt, "the balance", |rt| reads(rt, "Wallet balance ¥900.00 · usage based"));
    let asked = world.platform.count(summary);
    press(&mut rt, MODEL_BUTTON);
    press(&mut rt, MODEL_BUTTON);
    refresh(&mut rt);
    assert_eq!(world.platform.count(summary), asked);

    world.platform.state().without_credit.insert("acct_a".into());
    reopened(&mut rt);
    until(&mut rt, "the empty purse", |rt| reads(rt, "Insufficient balance · recharge to unlock proxy models"));
    assert!(listed(&rt)[0].contains(",Insufficient balance · "), "{:?}", listed(&rt));
    press(&mut rt, &format!("{MODELS}#0"));
    let pays = format!("{}/wallet?tab=recharge", world.platform.url);
    assert_eq!(host.epoch_log().pop().unwrap().wiped.wallet, Some(pays));
    world.nothing_left_this_computer();
}

/// The models of the platform are missed where they would stand until their list comes. One that is a day old says so,
/// with why there is no newer one; before that only whoever asked for one hears of it.
#[test]
fn the_list_of_the_composer_says_what_it_lacks_and_how_old_it_is() {
    let world = World::new("choice-outdated");
    let platform = "GET /v1/models";
    let fails = |status| world.platform.state().account_errors.insert(platform.to_owned(), status);
    let settled = |rt: &mut Runtime<WindowShell>, asked: usize| {
        until(rt, "the answer", |rt| {
            world.platform.count(platform) == asked && host_of(rt).pending_background_jobs() == 0
        });
        refresh(rt);
    };
    fails(0);
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation);
    go(&mut rt, Surface::Account);
    sign_in(&world, &mut rt, "account/sign-in", "acct_a");
    go(&mut rt, Surface::Conversation);
    press(&mut rt, MODEL_BUTTON);
    let again = "conversation/models-platform-again";
    for (asked, wait) in [(1, 3_000), (2, 10_000), (3, 30_000)] {
        settled(&mut rt, asked);
        assert!(reads(&rt, "Platform models not loaded yet"));
        assert!(element(&rt, again).is_none(), "it is tried again by itself");
        world.clock.advance_millis(wait);
    }
    settled(&mut rt, 4);
    assert!(reads(&rt, "Unavailable") && element(&rt, "conversation/models-own-again").is_none());
    world.platform.state().account_errors.clear();
    press(&mut rt, again);
    until(&mut rt, "the models", |rt| listed(rt).first().is_some_and(|first| first.starts_with(FLASH_NAME)));
    assert!(!reads(&rt, "Unavailable") && !reads(&rt, "Platform models not loaded yet"));

    let outdated = |rt: &Runtime<WindowShell>| element(rt, "conversation/models-outdated").and_then(|info| info.label);
    let mut asked = world.platform.count(platform);
    fails(500);
    for (hours, says) in
        [(1, None), (24, Some("Using the list from 12/22 at 04:00 · The server had a problem".to_owned()))]
    {
        world.clock.advance_millis(hours * 60 * 60 * 1_000);
        asked += 1;
        settled(&mut rt, asked);
        assert_eq!(outdated(&rt), says, "{hours}");
    }
    world.platform.state().account_errors.clear();
    press(&mut rt, "conversation/models-outdated-again");
    until(&mut rt, "the newer list", |rt| outdated(rt).is_none() && host_of(rt).pending_background_jobs() == 0);
    // It is new now. Whoever asks for a newer one all the same hears that there is none.
    fails(0);
    host.providers_action(id_of(&rt), ProvidersAction::ReadLists).unwrap();
    until(&mut rt, "why there is none", |rt| {
        outdated(rt)
            .is_some_and(|words| words.starts_with("Using the list from today at ") && words.ends_with("No connection"))
    });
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
    let pro = ProvidersAction::SetNewChatModel(format!("{PLATFORM}/{PRO}"));
    host.providers_action(id_of(&first), pro).unwrap();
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

/// A service whose models run on a key of the user.
const OWN: &str = "deepseek-byok";

fn keys_of(world: &World) -> std::path::PathBuf {
    world.root.compose().layout.path(LayoutKey::ByokKeys).to_path_buf()
}

/// Enters the key of [`OWN`], the first provider that lacks one.
fn enter_key(rt: &mut Runtime<WindowShell>, keys: &std::path::Path) {
    go(rt, Surface::Models);
    press(rt, "models/picker");
    let row = (0..).map(|at| format!("models/byok-missing#{at}:edit"));
    let row = row.take_while(|key| element(rt, key).is_some()).count();
    assert!(row > 0, "no provider lacks a key");
    press(rt, "models/byok-missing#0:edit");
    fill(rt, "models/custom-key", "sk-own-0001");
    press(rt, "models/byok-save");
    until(rt, "the saved key", |_| keys.exists());
    press(rt, "models/picker");
    go(rt, Surface::Conversation);
}

/// New chats run on [`OWN`] from now on, by the name that is returned.
fn save_own_default(rt: &mut Runtime<WindowShell>, keys: &std::path::Path) -> String {
    enter_key(rt, keys);
    let own = format!("{OWN}/{PRO}");
    host_of(rt).providers_action(id_of(rt), ProvidersAction::SetNewChatModel(own.clone())).unwrap();
    until(rt, "the default", |rt| host_of(rt).settings_snapshot().ui.is_some_and(|ui| ui.value.models.new_chat == own));
    own
}

/// The chat is open in two windows. A message on a key of the user was refused and is in the first again; the second
/// sent on a model of the platform and stopped the answer. That it goes on is pressed in the first, which shows the
/// service of the user: that is who pays, whoever paid for the answer that was stopped.
#[test]
fn a_turn_goes_on_with_the_service_that_is_shown_where_it_is_pressed() {
    let world = World::new("choice-goes-on");
    let host = world.start();
    let mut first = window(&host, Surface::Conversation);
    ready_to_chat(&world, &mut first, "acct_a");
    save_own_default(&mut first, &keys_of(&world));
    host.shutdown(PATIENCE);
    drop((first, host));

    // An engine that has the key.
    world.engine.state().platform.push((OWN.to_owned(), PRO.to_owned()));
    let host = world.start();
    let mut first = window(&host, Surface::Conversation);
    let (chat, _) = sent_on(&world, &mut first, "tell a story");
    let pays = || world.engine.state().chats[&chat].model["providerID"].as_str().map(str::to_owned);
    assert_eq!(pays().as_deref(), Some(OWN));
    let mut second = window(&host, Surface::Conversation);
    go_back_to(&host, &mut second, &chat);
    world.engine.state().refuses_next_message = true;
    fill(&mut first, COMPOSER, "and a longer one");
    press(&mut first, "conversation/send");
    until(&mut first, "the refusal", |_| !world.engine.state().refuses_next_message);
    until(&mut first, "the text again", |rt| value(rt, COMPOSER) == "and a longer one");

    pick(&mut second, FLASH_NAME);
    send(&world, &mut second, "from the other window");
    assert_ne!(pays().as_deref(), Some(OWN), "the platform pays for that one");
    world.engine.say(&chat, "once upon a time");
    until(&mut second, "the answer", |rt| shows(rt, "once upon a time"));
    press(&mut second, "conversation/stop");
    let go_on = |rt: &Runtime<WindowShell>| {
        rt.elements().into_iter().filter_map(|info| info.key).find(|key| key.ends_with(":go-on"))
    };
    until(&mut first, "that it was stopped", |rt| go_on(rt).is_some());
    go(&mut first, Surface::Models);
    assert_eq!(text_of(&first, "models/selected").as_deref(), Some(PRO_NAME), "it shows what was picked in the other");
    go(&mut first, Surface::Conversation);

    let before = world.engine.prompts();
    let button = go_on(&first).unwrap();
    press(&mut first, &button);
    until(&mut first, "that it goes on", |_| world.engine.prompts() > before);
    assert_eq!(world.engine.state().posted.last().unwrap()["metadata"], json!({ "codepuppyContinue": true }));
    assert_eq!(pays().as_deref(), Some(OWN), "the platform is paid for what was sent on a key of the user");
    assert_eq!(value(&first, COMPOSER), "and a longer one");
    world.nothing_left_this_computer();
}

/// The keys of the user can no longer be read in the next run, for the keychain was replaced say. The default they
/// saved is a model of their own service: the new chat stays on it, says that its key is missing and keeps the text,
/// and the platform, which costs money, is not asked instead.
#[test]
fn a_saved_default_whose_key_is_gone_stays_and_never_becomes_a_paid_model() {
    let world = World::new("choice-default-key");
    let keys = keys_of(&world);
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation);
    ready_to_chat(&world, &mut rt, "acct_a");
    let own = save_own_default(&mut rt, &keys);
    host.shutdown(PATIENCE);
    drop((rt, host));
    std::fs::write(&keys, b"sealed by another keychain").unwrap();

    let host = world.start();
    let mut rt = window(&host, Surface::Conversation);
    let text = "for my own service";
    fill(&mut rt, COMPOSER, text);
    press(&mut rt, "conversation/send");
    until(&mut rt, "what became of it", |rt| world.engine.prompts_of(text) > 0 || failure(rt).is_some());
    assert_eq!(world.engine.prompts_of(text), 0, "sent to the platform");
    assert_eq!(failure(&rt), Some(Message::ModelsSelectedKeyMissing.key()));
    assert_eq!(value(&rt, COMPOSER), text);
    go(&mut rt, Surface::Models);
    assert_eq!(text_of(&rt, "models/selected"), Some(own), "the chat is on it still");

    // With its key it runs there.
    world.engine.state().platform.push((OWN.to_owned(), PRO.to_owned()));
    std::fs::remove_file(&keys).unwrap();
    enter_key(&mut rt, &keys);
    press(&mut rt, "conversation/send");
    until(&mut rt, "the prompt", |_| world.engine.prompts_of(text) > 0);
    let session = world.engine.session_of(text);
    let model = world.engine.state().chats[&session].model.clone();
    assert_eq!((model["providerID"].as_str(), model["id"].as_str()), (Some(OWN), Some(PRO)));
    world.nothing_left_this_computer();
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
    show_providers(&mut rt);
    let refused = I18nCatalog::new(Locale::EnUs).text(Message::AppDataNoPermission);
    until(&mut rt, "the refusal", |rt| reads(rt, refused));
    allow(0o700);
    go(&mut rt, Surface::Conversation);
    press(&mut rt, NEW_CHAT_KEY);
    assert_eq!(shown(&host, &mut rt), PRO_NAME);
    assert_eq!(sent_on(&world, &mut rt, "on the default there is").1, PRO);
}

// ── the endpoints and keys of the user's own ────────────────────────────────────────────────

/// Why the last press of the window failed, as its status line says it.
fn failure(rt: &Runtime<WindowShell>) -> Option<&'static str> {
    let said = label_of(rt, WINDOW_ERROR_KEY)?;
    let is_said = |message: &&Message| Locale::ALL.iter().any(|to| I18nCatalog::new(*to).text(**message) == said);
    Some(Message::ALL.iter().find(is_said).unwrap_or_else(|| panic!("no message reads {said:?}")).key())
}

fn type_endpoint(rt: &mut Runtime<WindowShell>, id: &str) {
    press(rt, "models/custom-add");
    fill(rt, "models/custom-id", id);
    fill(rt, "models/custom-name", "Lab");
    fill(rt, "models/custom-url", "https://lab.example.test/v1");
    fill(rt, "models/custom-model", "lab-large");
}

/// Presses save and waits for its end: the form closes, or says why it stays.
fn save_endpoint(rt: &mut Runtime<WindowShell>) {
    press(rt, "models/custom-save");
    until(rt, "the end of the save", |rt| element(rt, "models/custom-id").is_none() || failure(rt).is_some());
}

#[cfg(unix)]
fn allow(path: &std::path::Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// A damaged endpoint file is not one that cannot be read right now: only the repair helps, and it is where
/// the endpoints are. It keeps the old file, and what was typed can be saved after it.
#[test]
fn a_damaged_endpoint_file_is_repaired_beside_the_reason_and_the_typed_endpoint_saved_after_it() {
    let world = World::new("choice-damaged");
    let layout = world.root.compose().layout;
    let document = layout.path(LayoutKey::CustomProviders);
    let damaged = br#"{"v":1,"providers":[],"cut":true}"#;
    write(document, damaged);
    let host = world.start();
    let mut rt = window(&host, Surface::Models);
    press(&mut rt, "models/picker");
    type_endpoint(&mut rt, "my-lab");
    save_endpoint(&mut rt);
    let reason = Some(Message::ModelsCustomDamaged.key());
    assert_eq!((failure(&rt), says(&rt, "models/custom-damaged")), (reason, reason));
    assert_eq!(std::fs::read(document).unwrap(), damaged, "it is not written over");

    press(&mut rt, "models/custom-repair");
    until(&mut rt, "the repair", |rt| element(rt, "models/custom-repair").is_none());
    assert_eq!((failure(&rt), says(&rt, "models/custom-damaged")), (None, None));
    let kept = std::fs::read_dir(layout.path(LayoutKey::Backups)).unwrap();
    assert!(kept.map(|copy| std::fs::read(copy.unwrap().path()).unwrap()).any(|copy| copy == damaged));
    assert_eq!(value(&rt, "models/custom-model"), "lab-large", "what was typed is still there");
    save_endpoint(&mut rt);
    assert_eq!((failure(&rt), entries(&rt, "models/custom-enabled")), (None, vec![String::from("Lab")]));
}

/// A file that was closed to the user when the app started is read again by the press that needs it.
#[cfg(unix)]
#[test]
fn an_endpoint_file_that_can_be_read_again_takes_the_next_save() {
    let world = World::new("choice-closed");
    let document = world.root.compose().layout.path(LayoutKey::CustomProviders).to_path_buf();
    let host = world.start();
    let mut rt = window(&host, Surface::Models);
    press(&mut rt, "models/picker");
    type_endpoint(&mut rt, "first");
    save_endpoint(&mut rt);
    host.shutdown(Duration::from_secs(5));
    drop((rt, host));

    allow(&document, 0o000);
    let host = world.start();
    let mut rt = window(&host, Surface::Models);
    press(&mut rt, "models/picker");
    type_endpoint(&mut rt, "second");
    save_endpoint(&mut rt);
    assert_eq!(failure(&rt), Some(Message::ModelsCustomUnreadable.key()));
    assert!(element(&rt, "models/custom-repair").is_none(), "nothing of it is damaged");
    allow(&document, 0o600);
    save_endpoint(&mut rt);
    assert_eq!((failure(&rt), entries(&rt, "models/custom-enabled").len()), (None, 2));
}

/// A key that could not be stored says what stands in the way, and one nobody confirmed is not called lost.
#[cfg(unix)]
#[test]
fn a_key_that_was_not_stored_says_why_and_one_nobody_confirmed_is_not_called_lost() {
    use std::io;
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use codepuppy_desktop::PlatformWriteHardening;
    use codepuppy_storage::{CredentialFileStore, WriteHardening};

    /// A disk that takes everything and, while it is told so, never says whether it is safe there.
    #[derive(Default)]
    struct NeverSure(AtomicBool);

    impl WriteHardening for NeverSure {
        fn restrict_to_owner(&self, path: &Path) -> io::Result<()> {
            PlatformWriteHardening.restrict_to_owner(path)
        }

        fn sync_directory(&self, directory: &Path) -> io::Result<()> {
            if self.0.load(Ordering::SeqCst) {
                return Err(io::Error::other("nobody knows"));
            }
            PlatformWriteHardening.sync_directory(directory)
        }
    }

    let world = World::new("choice-keys");
    let mut composed = world.compose();
    let (disk, sealer) = (Arc::new(NeverSure::default()), Arc::new(fixtures::ReversibleSealer));
    let layout = &composed.composition.layout;
    let credentials = layout.path(LayoutKey::ByokKeys).parent().unwrap().to_path_buf();
    composed.composition.credentials = CredentialFileStore::new(layout, disk.clone(), sealer);
    std::fs::create_dir_all(&credentials).unwrap();
    let host = composed.desktop_host(world.config(Some(world.directory())));
    let mut rt = window(&host, Surface::Models);
    press(&mut rt, "models/picker");
    press(&mut rt, "models/byok-missing#0:edit");
    fill(&mut rt, "models/custom-key", "sk-typed-0001");
    let mut save = |mode| {
        allow(&credentials, mode);
        press(&mut rt, "models/byok-save");
        until(&mut rt, "the end of the save", |rt| node(rt, "models/custom-problem").is_some());
        allow(&credentials, 0o700);
        (failure(&rt).unwrap(), says(&rt, "models/custom-problem").unwrap())
    };
    let closed = Message::AppDataNoPermission.key();
    assert_eq!(save(0o500), (closed, closed));
    disk.0.store(true, Ordering::SeqCst);
    let unconfirmed = Message::AppOperationUnconfirmed.key();
    assert_eq!(save(0o700), (unconfirmed, unconfirmed));
    // Where nobody can look at what is there already, nothing is written beside it.
    let there = || std::fs::read_dir(&credentials).unwrap().count();
    let before = there();
    assert_eq!((save(0o300), there()), ((closed, closed), before));
}

/// The endpoint is gone and its key could not go with it: the window says what stands in the way.
#[cfg(unix)]
#[test]
fn a_key_that_could_not_go_with_its_endpoint_says_why() {
    let world = World::new("choice-key-stays");
    let credentials = world.root.compose().layout.path(LayoutKey::ByokKeys).parent().unwrap().to_path_buf();
    let host = world.start();
    let mut rt = window(&host, Surface::Models);
    press(&mut rt, "models/picker");
    type_endpoint(&mut rt, "my-lab");
    fill(&mut rt, "models/custom-key", "sk-typed-0002");
    save_endpoint(&mut rt);
    assert_eq!((failure(&rt), entries(&rt, "models/custom-enabled").len()), (None, 1));
    allow(&credentials, 0o500);
    press(&mut rt, "models/custom-enabled#0:remove");
    until(&mut rt, "the reason", |rt| failure(rt).is_some());
    allow(&credentials, 0o700);
    assert_eq!(failure(&rt), Some(Message::AppDataNoPermission.key()));
    assert_eq!(entries(&rt, "models/custom-enabled"), [""; 0]);
}

/// An automation runs on the model that was the default as it was made, whatever is chosen later, and one made
/// without a default names none.
#[test]
fn an_automation_keeps_the_model_that_was_the_default_as_it_was_made() {
    let world = World::new("choice-automation");
    let host = world.start();
    let mut rt = opened(host.open_window(Surface::Conversation).headless((1280.0, 2000.0), Env::new(false, 2.0)));
    ready_to_chat(&world, &mut rt, "acct_a");
    let make = |rt: &mut Runtime<WindowShell>, sentence: &str| {
        go(rt, Surface::Automations);
        if element(rt, SENTENCE).is_none() {
            press(rt, NEW_KEY);
        }
        fill(rt, SENTENCE, sentence);
        press(rt, "automation/new-create");
        until(rt, "the automation", |rt| element(rt, SENTENCE).is_none());
        host.automation_snapshot().unwrap().tasks.last().unwrap().id.clone()
    };
    let by_itself = make(&mut rt, "每天 9 点总结昨天的新闻");
    save_default(&mut rt, PRO_NAME);
    let on_pro = make(&mut rt, "每天 10 点检查备份");
    save_default(&mut rt, FLASH_NAME);
    go(&mut rt, Surface::Automations);
    let runs_on = |rt: &mut Runtime<WindowShell>, id: &AutomationId| {
        host.automation_action(id_of(rt), AutomationAction::RunNow(id.clone())).unwrap();
        let of = |host: &DesktopHost| runs_of(host).into_iter().find(|run| run.automation == *id && run.was_accepted);
        until(rt, "the run", |_| of(&host).is_some_and(|run| run.phase.is_sent()));
        let run = of(&host).unwrap();
        // The next one begins once this one has ended.
        host.automation_action(id_of(rt), AutomationAction::CancelRun(run.run_id)).unwrap();
        until(rt, "its end", |_| of(&host).is_some_and(|run| run.phase.is_terminal()));
        let (session, state) = (run.staged.session_id, world.engine.state());
        assert_eq!(state.served.iter().filter(|line| line.ends_with(&format!("{session}/model"))).count(), 0);
        state.chats[session.as_str()].model.clone()
    };
    let ledger = std::fs::read_to_string(world.root.compose().automations.ledger_path()).unwrap();
    let ledger: serde_json::Value = serde_json::from_str(&ledger).unwrap();
    let stored_model = |id: &AutomationId| {
        ledger["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|task| task["id"].as_str() == Some(id.as_str()))
            .and_then(|task| task.get("options"))
            .and_then(|options| options.get("model"))
            .cloned()
    };
    assert_eq!(stored_model(&by_itself), None, "Ruling A2: 自动 stays None in the ledger");
    assert_eq!(
        runs_on(&mut rt, &by_itself),
        json!({ "providerID": PLATFORM, "id": FLASH }),
        "Rulings A2/A5: 自动 resolves anew to the current default at start and never hands None to the engine"
    );
    assert_eq!(runs_on(&mut rt, &on_pro)["id"], json!(PRO));
}

/// Clicking a model in the picker while the host lane queue is full keeps the choice for this run and
/// surfaces the refusal notice without the click itself wiping it.
#[test]
fn picking_a_model_while_the_host_queue_is_full_shows_the_refusal_after_the_click() {
    use std::sync::{Arc, Condvar, Mutex};

    use codepuppy_contracts::primitives::MutationFailure;
    use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};
    use codepuppy_desktop::runtime::DEFAULT_CAPACITY;
    use feature_settings::FeatureAction as SettingsAction;

    struct ArmedGate {
        state: Mutex<(bool, bool, bool)>, // (armed, entered, open)
        changed: Condvar,
    }

    impl ArmedGate {
        fn new() -> Self {
            Self { state: Mutex::new((false, false, false)), changed: Condvar::new() }
        }

        fn arm(&self) {
            self.state.lock().unwrap().0 = true;
        }

        fn pass(&self) {
            let mut state = self.state.lock().unwrap();
            if !state.0 {
                return;
            }
            state.1 = true;
            self.changed.notify_all();
            let (guard, _) = self.changed.wait_timeout_while(state, Duration::from_secs(10), |s| !s.2).unwrap();
            assert!(guard.2, "gate timed out");
        }

        fn wait_entered(&self) {
            let state = self.state.lock().unwrap();
            let (guard, _) = self.changed.wait_timeout_while(state, Duration::from_secs(10), |s| !s.1).unwrap();
            assert!(guard.1, "worker never entered commit");
        }

        fn open(&self) {
            self.state.lock().unwrap().2 = true;
            self.changed.notify_all();
        }
    }

    struct ArmedSettings {
        inner: MemorySettings,
        gate: Arc<ArmedGate>,
    }

    impl codepuppy_settings::Ports for ArmedSettings {
        fn read_document(&self) -> Result<RawReadOutcome, StorageFailure> {
            codepuppy_settings::Ports::read_document(&self.inner)
        }

        fn commit_document(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
            self.gate.pass();
            codepuppy_settings::Ports::commit_document(&self.inner, bytes)
        }
    }

    let world = World::new("choice-queue-full");
    let gate = Arc::new(ArmedGate::new());
    let mut composed = world.compose();
    composed.environment.settings =
        Some(Box::new(ArmedSettings { inner: MemorySettings::default(), gate: Arc::clone(&gate) }));
    let host = composed.desktop_host(world.config(Some(world.directory())));
    let mut rt = window(&host, Surface::Conversation);
    ready_to_chat(&world, &mut rt, "acct_a");

    go(&mut rt, Surface::Models);
    press(&mut rt, "models/picker");
    let pro_option = offers(&rt, "models/picker-option-platform", PRO_NAME).expect("pro option drawn");

    host.poll_background();
    gate.arm();
    host.settings_action(id_of(&rt), SettingsAction::SetFontSize(15)).unwrap();
    gate.wait_entered();
    for index in 0..DEFAULT_CAPACITY {
        let locale = if index % 2 == 0 { Locale::ZhCn } else { Locale::EnUs };
        host.settings_action(id_of(&rt), SettingsAction::SetLanguage(locale)).unwrap();
    }
    let load = host.runtime_diagnostics().lane_loads()["host"];
    assert_eq!(load.running + load.waiting + load.unread, DEFAULT_CAPACITY, "host lane must be full: {load:?}");

    press_only(&mut rt, &pro_option);
    let shown_error = failure(&rt);
    let selected = host.window_models(id_of(&rt)).selected.map(|key| key.model_id.as_str().to_owned());
    gate.open();
    host.flush_background();

    assert_eq!(shown_error, Some(Message::AppBusy.key()), "full-queue refusal must survive the click");
    assert_eq!(selected.as_deref(), Some(PRO), "the model choice still holds in this run");
}
