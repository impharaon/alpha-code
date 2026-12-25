//! Scenario (`ipc.byok`, `ipc.custom-providers`, `ipc.models`): the page 「模型与服务商」 over a platform and
//! model services on this computer. The user brings a key, has it tested, replaces and removes it; adds an
//! endpoint by its name alone, switches it off and on, changes and removes it; and is told when the list of
//! the platform does not come. The lists are the ones the platform's own serializer writes
//! (`alpha-platform/contracts/v2/fixtures/producer/byok-catalog.json` and `v4/…/model-catalog.json`). No key is
//! real, and nothing here reaches a real service.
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

use std::sync::Arc;

use codepuppy_contracts::layout::LayoutKey;
use codepuppy_contracts::models::ProviderId;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_ui::components::menu_item_key;
use codepuppy_ui::host::{ClipboardContent, Env, Key, KeyEvent, Mods, Runtime};
use codepuppy_ui::{Command, I18nCatalog, Locale, Message};
use entrypoints::*;
use serde_json::{Value, json};
use support::*;

const DEEPSEEK: &str = "api.deepseek.com";
const GATEWAY: &str = "llm.example.com";
const KEY: &str = "sk-first-0001";
const NEW_KEY: &str = "sk-second-0002";

const ADD: &str = "models/providers-add";
const PROVIDER: &str = "models/provider-choice";
const TYPED_KEY: &str = "models/custom-key";
const TEST_TYPED: &str = "models/provider-test";
const SAVE: &str = "models/provider-save";
const DIALOG: &str = "models/provider-dialog";
const RETRY: &str = "models/platform-retry";
const PLATFORM_LIST: &str = "GET /v1/models";

fn row(provider: &str, part: &str) -> String {
    format!("models/provider/{provider}:{part}")
}

/// A window on the page, in the language of the test.
fn window(host: &DesktopHost) -> Runtime<WindowShell> {
    let mut rt = opened(host.open_window(Surface::Settings).headless(VIEWPORT, Env::new(false, 2.0)));
    show_providers(&mut rt);
    rt
}

fn text(message: Message) -> &'static str {
    I18nCatalog::new(Locale::EnUs).text(message)
}

/// Everything the window says.
fn page(rt: &Runtime<WindowShell>) -> String {
    let words = rt.elements().into_iter().flat_map(|info| [info.text, info.label]);
    words.flatten().collect::<Vec<_>>().join("\n")
}

fn says_now(rt: &Runtime<WindowShell>, words: &str) -> bool {
    page(rt).contains(words)
}

#[track_caller]
fn until_says(rt: &mut Runtime<WindowShell>, words: &str) {
    until(rt, words, |rt| says_now(rt, words));
}

fn opens_dialog(rt: &mut Runtime<WindowShell>, key: &str) {
    press(rt, key);
    assert!(element(rt, DIALOG).is_some(), "{key} opens the dialog");
}

/// Presses entry `at` of what else can be done with `provider`.
fn more(rt: &mut Runtime<WindowShell>, provider: &str, at: usize) {
    let menu = row(provider, "more");
    press(rt, &menu);
    press(rt, &menu_item_key(&menu, at));
}

/// Types `text` into `field` while something is still on its way.
fn types(rt: &mut Runtime<WindowShell>, field: &str, text: &str) {
    press_only(rt, field);
    rt.key(KeyEvent { key: Key::Text(text.to_owned()), mods: Mods::NONE });
    rt.frame(0.0);
}

fn saves(rt: &mut Runtime<WindowShell>) {
    press(rt, SAVE);
    until(rt, "the save", |rt| element(rt, DIALOG).is_none());
}

/// What the model services were asked: where, with which key, for which model.
fn questions(world: &World) -> Vec<(String, String, String)> {
    let asked = std::mem::take(&mut world.platform.state().service_asked);
    let of = |(place, key, body): (String, String, Value)| (place, key, body["model"].as_str().unwrap().to_owned());
    asked.into_iter().map(of).collect()
}

fn asked(place: &str, key: &str, model: &str) -> (String, String, String) {
    (place.to_owned(), key.to_owned(), model.to_owned())
}

/// The references a new chat can start on.
fn offered(host: &DesktopHost, rt: &Runtime<WindowShell>) -> Vec<String> {
    let choices = host.window_models(id_of(rt)).choices;
    choices
        .iter()
        .map(|choice| format!("{}/{}", choice.key.provider_id.as_str(), choice.key.model_id.as_str()))
        .collect()
}

fn key_of(host: &DesktopHost, provider: &str) -> Option<String> {
    let service = host.account_service().unwrap();
    service.byok_key(&ProviderId::new(provider).unwrap()).map(|key| key.expose_secret().clone())
}

/// The stored endpoints, as the released client reads and writes them.
fn stored(world: &World) -> Value {
    let path = world.root.path.join(codepuppy_storage::relative_path(LayoutKey::CustomProviders));
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

/// A key is tested before it is saved, and again from its row. When the provider does not take it any more
/// the row says what the provider said, and another key mends it.
#[test]
fn a_key_is_tested_saved_replaced_and_removed() {
    let world = World::new("providers-key");
    world.platform.state().services = [(DEEPSEEK.to_owned(), vec![KEY.to_owned()])].into();
    let host = world.start();
    let mut rt = window(&host);
    assert!(says_now(&rt, text(Message::ProvidersEmpty)));

    opens_dialog(&mut rt, ADD);
    fill(&mut rt, TYPED_KEY, "sk-wrong");
    press(&mut rt, TEST_TYPED);
    until_says(&mut rt, "Can’t connect: HTTP 401 · {\"error\":{\"message\":\"Incorrect API key provided\"}}");
    empty(&mut rt, TYPED_KEY);
    assert!(!says_now(&rt, "HTTP 401"), "it was said of another key");
    // Nobody types a key. The end of its line comes along easily.
    press(&mut rt, TYPED_KEY);
    rt.paste_content(ClipboardContent::new(format!("{KEY}\n")));
    refresh(&mut rt);
    press(&mut rt, TEST_TYPED);
    until_says(&mut rt, "Connected in ");
    let place = "api.deepseek.com/v1/chat/completions";
    let model = "deepseek-flash";
    assert_eq!(questions(&world), [asked(place, "sk-wrong", model), asked(place, KEY, model)]);
    saves(&mut rt);
    assert!(says_now(&rt, "DeepSeek") && says_now(&rt, "••••••••0001") && !says_now(&rt, KEY));
    assert_eq!(key_of(&host, "deepseek").as_deref(), Some(KEY));
    assert!(offered(&host, &rt).contains(&"deepseek-byok/deepseek-flash".to_owned()));

    press(&mut rt, &row("deepseek", "test"));
    until_says(&mut rt, "Works · ");
    assert_eq!(questions(&world), [asked(place, KEY, model)]);
    world.platform.state().services = [(DEEPSEEK.to_owned(), vec![NEW_KEY.to_owned()])].into();
    press(&mut rt, &row("deepseek", "test"));
    until_says(&mut rt, "Incorrect API key provided");
    assert!(says_now(&rt, text(Message::ProvidersNoAnswer)));
    assert!(element(&rt, &row("deepseek", "test")).is_none(), "another key is what helps");

    opens_dialog(&mut rt, &row("deepseek", "update-key"));
    assert!(says_now(&rt, "DeepSeek key") && element(&rt, PROVIDER).is_none());
    fill(&mut rt, TYPED_KEY, NEW_KEY);
    saves(&mut rt);
    assert!(says_now(&rt, "••••••••0002") && !says_now(&rt, "Incorrect"), "what was said of the old key is gone");
    questions(&world);
    press(&mut rt, &row("deepseek", "test"));
    until_says(&mut rt, "Works · ");
    assert_eq!(questions(&world), [asked(place, NEW_KEY, model)]);

    // Escape closes the dialog, and what was typed into it is gone.
    opens_dialog(&mut rt, ADD);
    fill(&mut rt, TYPED_KEY, "sk-left-behind");
    key(&mut rt, Key::Escape, Mods::NONE);
    assert!(element(&rt, DIALOG).is_none());
    opens_dialog(&mut rt, ADD);
    assert_eq!(value(&rt, TYPED_KEY), "");
    key(&mut rt, Key::Escape, Mods::NONE);

    // Who comes back to the page finds what is stored, and no old answer.
    press(&mut rt, "settings/tab-general");
    show_providers(&mut rt);
    assert!(says_now(&rt, "••••••••0002") && !says_now(&rt, "Works · "));

    more(&mut rt, "deepseek", 1);
    until_says(&mut rt, text(Message::ProvidersEmpty));
    assert_eq!(key_of(&host, "deepseek"), None);
    assert!(!offered(&host, &rt).iter().any(|model| model.starts_with("deepseek-byok/")));
    world.nothing_left_this_computer();
}

/// The name is enough: the id is made from it. The switch and what the models can do are kept for the next
/// run, and a change without a key keeps the stored one.
#[test]
fn an_endpoint_is_added_by_its_name_switched_off_changed_and_removed() {
    let world = World::new("providers-own");
    world.platform.state().services = [(GATEWAY.to_owned(), vec![KEY.to_owned()])].into();
    let host = world.start();
    let mut rt = window(&host);
    host.run_command(id_of(&rt), Command::SurfaceAutomations).unwrap();
    // Its command leads to the dialog from everywhere.
    host.run_command(id_of(&rt), Command::ModelsCustomAdd).unwrap();
    refresh(&mut rt);
    assert!(element(&rt, DIALOG).is_some() && element(&rt, "models/custom-id").is_none());
    for (field, typed) in [
        ("models/custom-name", "Company LLM"),
        ("models/custom-url", "https://llm.example.com/v1/"),
        ("models/custom-model", "gpt-5-mini, qwen-vl"),
        (TYPED_KEY, KEY),
    ] {
        fill(&mut rt, field, typed);
    }
    press(&mut rt, "models/custom-images");
    press(&mut rt, TEST_TYPED);
    until_says(&mut rt, "Connected in ");
    let place = "llm.example.com/v1/chat/completions";
    assert_eq!(questions(&world), [asked(place, KEY, "gpt-5-mini")]);
    saves(&mut rt);
    let document = stored(&world);
    let entry = &document["providers"][0];
    assert_eq!((&entry["id"], &entry["name"]), (&json!("company-llm"), &json!("Company LLM")));
    assert_eq!(entry["imageInput"], json!(["gpt-5-mini", "qwen-vl"]), "{entry}");
    assert!(says_now(&rt, GATEWAY) && !says_now(&rt, KEY));
    assert!(element(&rt, &row("company-llm", "test")).is_some(), "its key is there");
    pick_option(&mut rt, NEW_CHAT_MODEL, "qwen-vl");
    host.flush_settings();
    let saved = |host: &DesktopHost| host.settings_snapshot().ui.unwrap().value.models.new_chat;
    assert_eq!(saved(&host), "company-llm/qwen-vl");

    // Off: its models are gone from the choices, and the saved one stays the user's.
    more(&mut rt, "company-llm", 1);
    refresh(&mut rt);
    let is_offered = |host: &DesktopHost, rt: &Runtime<WindowShell>| offered(host, rt).contains(&saved(host));
    let off = text(Message::CustomizationStatusDisabled);
    assert!(says_now(&rt, off) && says_now(&rt, "qwen-vl"), "{}", page(&rt));
    assert!(!is_offered(&host, &rt), "{:?}", offered(&host, &rt));
    host.shutdown(PATIENCE);
    drop((rt, host));

    let host = world.start();
    let mut rt = window(&host);
    assert!(says_now(&rt, off) && !is_offered(&host, &rt), "it is still off in the next run");
    more(&mut rt, "company-llm", 1);
    refresh(&mut rt);
    assert!(!says_now(&rt, off) && is_offered(&host, &rt));

    // Changed without a key: the stored one goes along, for the test too.
    more(&mut rt, "company-llm", 0);
    assert!(says_now(&rt, "Edit Company LLM"));
    empty(&mut rt, "models/custom-model");
    fill(&mut rt, "models/custom-model", "qwen-vl");
    press(&mut rt, TEST_TYPED);
    until_says(&mut rt, "Connected in ");
    assert_eq!(questions(&world), [asked(place, KEY, "qwen-vl")]);
    saves(&mut rt);
    let document = stored(&world);
    assert_eq!(document["providers"][0]["models"], json!(["qwen-vl"]));
    assert_eq!(document["providers"][0]["imageInput"], json!(["qwen-vl"]));
    assert_eq!(key_of(&host, "company-llm").as_deref(), Some(KEY));

    more(&mut rt, "company-llm", 2);
    until_says(&mut rt, text(Message::ProvidersEmpty));
    until(&mut rt, "its key to go", |rt| key_of(host_of(rt), "company-llm").is_none());
    assert_eq!(stored(&world)["providers"], json!([]));
    world.nothing_left_this_computer();
}

/// An address no key is sent to, a service that is not there, and a name whose id is taken.
#[test]
fn an_endpoint_that_does_not_work_says_why_and_what_was_typed_stays() {
    let world = World::new("providers-refused");
    let host = world.start();
    let mut rt = window(&host);
    opens_dialog(&mut rt, ADD);
    pick_option(&mut rt, PROVIDER, text(Message::ProvidersOther));
    for (field, typed) in [
        ("models/custom-name", "DeepSeek"),
        ("models/custom-url", "llm.example.com"),
        ("models/custom-model", "gpt-5-mini"),
        (TYPED_KEY, KEY),
    ] {
        fill(&mut rt, field, typed);
    }
    press(&mut rt, TEST_TYPED);
    until_says(&mut rt, "Can’t connect: The address can’t be used");
    press(&mut rt, SAVE);
    until_says(&mut rt, text(Message::SettingsErrorInvalidInput));
    assert!(questions(&world).is_empty(), "a key goes to no such address");

    empty(&mut rt, "models/custom-url");
    fill(&mut rt, "models/custom-url", "https://llm.example.com/v1");
    press(&mut rt, TEST_TYPED);
    until_says(&mut rt, "Can’t connect: The connection failed");
    saves(&mut rt);
    assert_eq!(stored(&world)["providers"][0]["id"], json!("deepseek-2"), "the other id is a provider's own");
    world.nothing_left_this_computer();
}

/// An answer that comes after the user went on says nothing of what is there now.
#[test]
fn an_answer_that_comes_too_late_changes_nothing() {
    let world = World::new("providers-late");
    world.platform.state().services = [(DEEPSEEK.to_owned(), vec![NEW_KEY.to_owned()])].into();
    let host = world.start();
    let mut rt = window(&host);
    opens_dialog(&mut rt, ADD);
    fill(&mut rt, TYPED_KEY, KEY);
    let held = Arc::new(StepGate::default());
    world.platform.state().service_answers = Some(held.clone());
    press_only(&mut rt, TEST_TYPED);
    until(&mut rt, "the question", |_| world.platform.state().service_asked.len() == 1);
    types(&mut rt, TYPED_KEY, "x");
    held.release(1);
    world.platform.state().service_answers = None;
    until(&mut rt, "the answer", |rt| host_of(rt).pending_background_jobs() == 0);
    assert!(!says_now(&rt, "HTTP 401"), "it was asked with another key");
    saves(&mut rt);

    let held = Arc::new(StepGate::default());
    world.platform.state().service_answers = Some(held.clone());
    press_only(&mut rt, &row("deepseek", "test"));
    until(&mut rt, "the question", |_| world.platform.state().service_asked.len() == 2);
    assert!(element(&rt, DIALOG).is_none());
    let menu = row("deepseek", "more");
    press_only(&mut rt, &menu);
    press_only(&mut rt, &menu_item_key(&menu, 0));
    types(&mut rt, TYPED_KEY, NEW_KEY);
    press_only(&mut rt, SAVE);
    until(&mut rt, "the save", |rt| element(rt, DIALOG).is_none());
    held.release(1);
    world.platform.state().service_answers = None;
    until(&mut rt, "the answer", |rt| host_of(rt).pending_background_jobs() == 0);
    refresh(&mut rt);
    assert!(says_now(&rt, "••••••••0002") && !says_now(&rt, "HTTP 401"), "the old key was refused, not this one");
    world.nothing_left_this_computer();
}

/// The list of the platform is tried a few times before anybody hears of it. Then the page says why there is
/// none, or from when the one is that is shown, and asks again when the user wants it.
#[test]
fn a_list_of_the_platform_that_does_not_come_is_told_with_a_way_to_ask_again() {
    let world = World::new("providers-lists");
    let fails = |status: Option<u16>| {
        let mut state = world.platform.state();
        match status {
            Some(status) => drop(state.account_errors.insert(PLATFORM_LIST.to_owned(), status)),
            None => drop(state.account_errors.remove(PLATFORM_LIST)),
        }
    };
    fails(Some(0));
    let host = world.start();
    let mut rt = window(&host);
    assert!(says_now(&rt, text(Message::ProvidersNoPrices)), "nobody is signed in: there are no prices");
    go(&mut rt, Surface::Account);
    sign_in(&world, &mut rt, "account/sign-in", "acct_a");
    show_providers(&mut rt);
    let failed = text(Message::ProvidersPlatformFailed);
    for (asked, wait) in [(1, 3_000), (2, 10_000), (3, 30_000)] {
        until(&mut rt, "the question", |rt| {
            world.platform.count(PLATFORM_LIST) == asked && host_of(rt).pending_background_jobs() == 0
        });
        assert!(!says_now(&rt, failed), "it is tried again by itself");
        world.clock.advance_millis(wait);
    }
    until_says(&mut rt, failed);
    assert!(says_now(&rt, text(Message::ProvidersReasonNetwork)));
    assert_eq!(world.platform.count(PLATFORM_LIST), 4);

    fails(Some(500));
    press(&mut rt, RETRY);
    until_says(&mut rt, text(Message::ProvidersReasonServer));
    fails(None);
    press(&mut rt, RETRY);
    until_says(&mut rt, "DeepSeek V4 Pro");
    assert!(!says_now(&rt, failed) && element(&rt, RETRY).is_none());

    // Half an hour later it is asked for again; what there is stays, with the time it is from.
    fails(Some(500));
    world.clock.move_to_offset(480);
    world.clock.advance_millis(30 * 60 * 1000);
    until_says(&mut rt, failed);
    assert!(says_now(&rt, "DeepSeek V4 Pro") && says_now(&rt, "Using the list from today at 12:00"), "{}", page(&rt));
    host.shutdown(PATIENCE);
    drop((rt, host));

    // The next run has it from the disk, before anybody answers.
    let host = world.start();
    let mut rt = window(&host);
    until_says(&mut rt, "DeepSeek V4 Pro");
    fill(&mut rt, "models/platform-search", "flash");
    assert!(says_now(&rt, "DeepSeek V4 Flash") && !says_now(&rt, "DeepSeek V4 Pro"));
    world.nothing_left_this_computer();
}

/// The build brings a list of the providers along. A newer one of the platform takes its place, without
/// anybody signed in, and is there in the next run although the platform is away.
#[test]
fn a_newer_list_of_the_providers_is_taken_and_kept() {
    let world = World::new("providers-newer");
    let named = |name: &str| {
        let mut list = sample(PROVIDER_LIST);
        list["providers"][0]["name"] = json!(name);
        list
    };
    let mut older = named("Older DeepSeek");
    older["catalog_version"] = json!(1);
    world.platform.state().providers = older;
    let is_offered = |rt: &mut Runtime<WindowShell>, name: &str| {
        opens_dialog(rt, ADD);
        press(rt, PROVIDER);
        let is_there = says_now(rt, name);
        host_of(rt).providers_action(id_of(rt), feature_models::providers::ProvidersAction::Close).unwrap();
        refresh(rt);
        is_there
    };
    let host = world.start();
    let mut rt = window(&host);
    until(&mut rt, "the list", |_| world.platform.count(PROVIDER_LIST_LINE) == 1);
    refresh(&mut rt);
    assert!(is_offered(&mut rt, "智谱 GLM") && !is_offered(&mut rt, "Older DeepSeek"));
    world.platform.state().providers = named("Newer DeepSeek");
    world.clock.advance_millis(30 * 60 * 1000);
    until(&mut rt, "the next list", |rt| {
        world.platform.count(PROVIDER_LIST_LINE) == 2 && host_of(rt).pending_background_jobs() == 0
    });
    assert!(is_offered(&mut rt, "Newer DeepSeek"));
    host.shutdown(PATIENCE);
    drop((rt, host));

    world.platform.state().offline = true;
    let host = world.start();
    let mut rt = window(&host);
    assert!(is_offered(&mut rt, "Newer DeepSeek"));
    world.nothing_left_this_computer();
}

fn write_endpoints(world: &World, endpoints: &Value) {
    let path = world.root.path.join(codepuppy_storage::relative_path(LayoutKey::CustomProviders));
    write(&path, json!({ "v": 1, "providers": endpoints }).to_string().as_bytes());
}

fn endpoint(id: &str, name: &str, address: &str) -> Value {
    json!({ "id": id, "name": name, "compat": "openai", "baseURL": address, "models": ["gpt-5-mini"] })
}

/// Types `text` in the place of what `field` holds.
fn retypes(rt: &mut Runtime<WindowShell>, field: &str, text: &str) {
    empty(rt, field);
    fill(rt, field, text);
}

/// Another program wrote into the file of the endpoints while the dialog was open: what it wrote stays, and of
/// one endpoint both changes as long as they are of different parts.
#[test]
fn what_is_stored_since_an_endpoint_was_opened_stays_when_it_is_saved() {
    let world = World::new("providers-both");
    let host = world.start();
    write_endpoints(&world, &json!([endpoint("lab", "Lab", "https://lab.example.com/v1")]));
    let mut rt = window(&host);
    more(&mut rt, "lab", 0);
    let shop = endpoint("shop", "Shop", "https://shop.example.com/v1");
    write_endpoints(&world, &json!([endpoint("lab", "Lab", "https://moved.example.com/v1"), shop]));
    retypes(&mut rt, "models/custom-name", "My lab");
    saves(&mut rt);
    let both = json!([endpoint("lab", "My lab", "https://moved.example.com/v1"), shop]);
    assert_eq!(stored(&world)["providers"], both);
    assert!(says_now(&rt, "moved.example.com") && says_now(&rt, "Shop"), "{}", page(&rt));

    // One that is removed here takes nothing else along.
    let third = endpoint("third", "Third", "https://third.example.com/v1");
    write_endpoints(&world, &json!([both[0], shop, third]));
    more(&mut rt, "shop", 2);
    until(&mut rt, "the removal", |rt| !says_now(rt, "Shop"));
    assert_eq!(stored(&world)["providers"], json!([both[0], third]));
    world.nothing_left_this_computer();
}

/// Both changed the same part: nothing is stored, the dialog has what was typed and says what is stored, and
/// who saves again means it.
#[test]
fn the_same_part_changed_elsewhere_is_shown_beside_what_was_typed() {
    let world = World::new("providers-clash");
    let host = world.start();
    write_endpoints(&world, &json!([endpoint("lab", "Lab", "https://lab.example.com/v1")]));
    let mut rt = window(&host);
    more(&mut rt, "lab", 0);
    let elsewhere = json!([endpoint("lab", "Their lab", "https://moved.example.com/v1")]);
    write_endpoints(&world, &elsewhere);
    retypes(&mut rt, "models/custom-name", "My lab");
    press(&mut rt, SAVE);
    until_says(&mut rt, "Their lab");
    assert_eq!(stored(&world)["providers"], elsewhere, "nobody's change is lost");
    assert_eq!(value(&rt, "models/custom-name"), "My lab");
    assert_eq!(value(&rt, "models/custom-url"), "https://moved.example.com/v1", "nothing else was typed there");
    saves(&mut rt);
    let mine = json!([endpoint("lab", "My lab", "https://moved.example.com/v1")]);
    assert_eq!(stored(&world)["providers"], mine);

    // It was removed elsewhere. Who saves it all the same has it again.
    more(&mut rt, "lab", 0);
    write_endpoints(&world, &json!([]));
    retypes(&mut rt, "models/custom-model", "gpt-5");
    press(&mut rt, SAVE);
    until_says(&mut rt, text(Message::ModelsCustomGone));
    assert_eq!(stored(&world)["providers"], json!([]));
    fill(&mut rt, TYPED_KEY, KEY);
    saves(&mut rt);
    assert_eq!(stored(&world)["providers"][0]["models"], json!(["gpt-5"]));
    world.nothing_left_this_computer();
}

/// A new endpoint is called by its name. When another program took that for one of its own while the dialog was
/// open, both are kept.
#[test]
fn a_new_endpoint_takes_the_place_of_none_that_was_written_meanwhile() {
    let world = World::new("providers-same-name");
    let host = world.start();
    let mut rt = window(&host);
    host.run_command(id_of(&rt), Command::ModelsCustomAdd).unwrap();
    refresh(&mut rt);
    for (field, typed) in [
        ("models/custom-name", "Lab"),
        ("models/custom-url", "https://mine.example.com/v1"),
        ("models/custom-model", "gpt-5-mini"),
        (TYPED_KEY, KEY),
    ] {
        fill(&mut rt, field, typed);
    }
    let theirs = endpoint("lab", "Lab", "https://theirs.example.com/v1");
    write_endpoints(&world, &json!([theirs]));
    saves(&mut rt);
    let mine = endpoint("lab-2", "Lab", "https://mine.example.com/v1");
    assert_eq!(stored(&world)["providers"], json!([theirs, mine]));
    assert_eq!((key_of(&host, "lab-2").as_deref(), key_of(&host, "lab")), (Some(KEY), None));
    world.nothing_left_this_computer();
}

/// Whoever comes back to the page finds what another program wrote into the file, and what it broke is not
/// written over.
#[test]
fn what_another_program_wrote_into_the_endpoints_is_there_when_the_page_is_opened() {
    let world = World::new("providers-elsewhere");
    let host = world.start();
    let mut rt = window(&host);
    assert!(says_now(&rt, text(Message::ProvidersEmpty)));
    press(&mut rt, "settings/tab-general");
    write_endpoints(&world, &json!([endpoint("lab", "Lab", "https://lab.example.com/v1")]));
    show_providers(&mut rt);
    until_says(&mut rt, "lab.example.com");

    let path = world.root.path.join(codepuppy_storage::relative_path(LayoutKey::CustomProviders));
    let broken = "{ \"v\": 1, \"providers\": [ ";
    std::fs::write(&path, broken).unwrap();
    more(&mut rt, "lab", 2);
    until(&mut rt, "what is wrong", |rt| says_now(rt, text(Message::ModelsCustomDamaged)));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
    world.nothing_left_this_computer();
}
