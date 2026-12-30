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
use std::sync::atomic::Ordering;

use codepuppy_contracts::layout::LayoutKey;
use codepuppy_contracts::models::ProviderId;
use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::StorageFailure;
use codepuppy_desktop::{DesktopHost, HostError, Surface, WindowShell};
use codepuppy_storage::AppStateWriteError;
use codepuppy_ui::components::menu_item_key;
use codepuppy_ui::host::{ClipboardContent, Env, Key, KeyEvent, Mods, Runtime};
use codepuppy_ui::{Command, I18nCatalog, Locale, Message};
use entrypoints::*;
use serde_json::{Value, json};
use support::*;

const DEEPSEEK: &str = "api.deepseek.com";
const GATEWAY: &str = "llm.example.com";
/// Where the gateway moves to.
const MOVED: &str = "next.example.com";
const KEY: &str = "sk-first-0001";
const NEW_KEY: &str = "sk-second-0002";

const ADD: &str = "models/providers-add";
const PROVIDER: &str = "models/provider-choice";
const NAME: &str = "models/custom-name";
const ADDRESS: &str = "models/custom-url";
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

/// Puts `text` in the place of what `field` has.
fn retype(rt: &mut Runtime<WindowShell>, field: &str, text: &str) {
    empty(rt, field);
    fill(rt, field, text);
}

#[cfg(unix)]
fn allow(path: &std::path::Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// The address of the service at `host`.
fn address(host: &str) -> String {
    format!("https://{host}/v1")
}

/// Adds the service `company-llm` at [`GATEWAY`] with [`KEY`].
fn add_gateway(rt: &mut Runtime<WindowShell>) {
    opens_dialog(rt, ADD);
    pick_option(rt, PROVIDER, text(Message::ProvidersOther));
    for (field, typed) in
        [(NAME, "Company LLM"), (ADDRESS, &address(GATEWAY)), ("models/custom-model", "gpt-5-mini"), (TYPED_KEY, KEY)]
    {
        fill(rt, field, typed);
    }
}

/// Opens the dialog that changes `company-llm`.
fn edits_gateway(rt: &mut Runtime<WindowShell>) {
    more(rt, "company-llm", 0);
    assert!(says_now(rt, "Edit Company LLM"));
}

/// Presses `button` and waits until everything it asked for is there.
fn presses(rt: &mut Runtime<WindowShell>, button: &str) {
    press(rt, button);
    until(rt, "the end of it", |rt| host_of(rt).pending_background_jobs() == 0);
    refresh(rt);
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

/// The gateway at `host` was asked with `key`.
fn gateway_asked(host: &str, key: &str) -> (String, String, String) {
    asked(&format!("{host}/v1/chat/completions"), key, "gpt-5-mini")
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

/// The keys of the service `id` of the user, each with the address it is for.
fn service_keys(host: &DesktopHost, id: &str) -> Vec<(String, String)> {
    let account = host.account_service().unwrap();
    let services = account.byok_status().services.into_keys().filter(|service| service.provider.as_str() == id);
    let key = |service| account.service_key(&service).map(|key| (service.address, key.expose_secret().clone()));
    services.filter_map(key).collect()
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
    until_says(&mut rt, "Can’t connect: The key was not accepted · HTTP 401 · Incorrect API key provided: ••••");
    assert!(!says_now(&rt, "sk-wrong"), "a service that repeats the key does not put it on the page");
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
    until_says(&mut rt, "The key was not accepted · HTTP 401 · ");
    assert!(!says_now(&rt, KEY));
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
    let address = document["providers"][0]["baseURL"].as_str().unwrap().to_owned();
    assert_eq!(service_keys(&host, "company-llm"), [(address, KEY.to_owned())]);

    more(&mut rt, "company-llm", 2);
    until_says(&mut rt, text(Message::ProvidersEmpty));
    until(&mut rt, "its key to go", |rt| service_keys(host_of(rt), "company-llm").is_empty());
    assert_eq!(stored(&world)["providers"], json!([]));
    world.nothing_left_this_computer();
}

/// The switch of a service shows what is stored: where nothing can be written it goes back, the window says why,
/// and the next run finds what this one shows.
#[cfg(unix)]
#[test]
fn a_switch_that_could_not_be_stored_goes_back_and_says_why() {
    let world = World::new("providers-switch");
    let host = world.start();
    let mut rt = window(&host);
    add_gateway(&mut rt);
    saves(&mut rt);
    let off = text(Message::CustomizationStatusDisabled);
    let folder = world.root.path.join(codepuppy_storage::relative_path(LayoutKey::State));
    let switches = |rt: &mut Runtime<WindowShell>| {
        more(rt, "company-llm", 1);
        refresh(rt);
    };
    let refused = Some(HostError::AppState(AppStateWriteError::Write(MutationFailure::Definite {
        error: StorageFailure::PermissionDenied,
    })));
    allow(&folder, 0o500);
    switches(&mut rt);
    let failure = host.job_error(id_of(&rt));
    allow(&folder, 0o700);
    assert_eq!(failure, refused);
    assert!(!says_now(&rt, off), "{}", page(&rt));
    host.shutdown(PATIENCE);
    drop((rt, host));

    let host = world.start();
    let mut rt = window(&host);
    assert!(says_now(&rt, "Company LLM") && !says_now(&rt, off), "{}", page(&rt));
    // The same press works once it can be stored, and the way back is refused alike.
    switches(&mut rt);
    assert!(says_now(&rt, off) && host.job_error(id_of(&rt)).is_none(), "{}", page(&rt));
    allow(&folder, 0o500);
    switches(&mut rt);
    let failure = host.job_error(id_of(&rt));
    allow(&folder, 0o700);
    assert_eq!(failure, refused);
    assert!(says_now(&rt, off), "{}", page(&rt));
}

/// When `app.json` cannot be read, a failed switch on one service keeps the previously confirmed
/// switched-off services disabled instead of silently turning them back on.
#[cfg(unix)]
#[test]
fn an_unreadable_app_state_keeps_previously_disabled_services_off() {
    let world = World::new("providers-two-unreadable");
    let host = world.start();
    let mut rt = window(&host);
    add_gateway(&mut rt);
    saves(&mut rt);

    opens_dialog(&mut rt, ADD);
    pick_option(&mut rt, PROVIDER, text(Message::ProvidersOther));
    for (field, typed) in
        [(NAME, "Backup LLM"), (ADDRESS, &address(MOVED)), ("models/custom-model", "qwen-max"), (TYPED_KEY, NEW_KEY)]
    {
        fill(&mut rt, field, typed);
    }
    saves(&mut rt);
    assert!(offered(&host, &rt).contains(&String::from("company-llm/gpt-5-mini")));
    assert!(offered(&host, &rt).contains(&String::from("backup-llm/qwen-max")));

    // Switch service A (`company-llm`) off and confirm it is off.
    more(&mut rt, "company-llm", 1);
    refresh(&mut rt);
    let off = text(Message::CustomizationStatusDisabled);
    assert!(says_now(&rt, off), "{}", page(&rt));
    assert!(!offered(&host, &rt).contains(&String::from("company-llm/gpt-5-mini")));
    assert!(offered(&host, &rt).contains(&String::from("backup-llm/qwen-max")));

    // Make `app.json` unreadable and attempt to switch service B (`backup-llm`) off.
    let app_file = world.root.path.join(codepuppy_storage::relative_path(LayoutKey::App));
    allow(&app_file, 0o000);
    more(&mut rt, "backup-llm", 1);
    refresh(&mut rt);
    let failure = host.job_error(id_of(&rt));
    let models_after = offered(&host, &rt);
    let page_after = page(&rt);
    allow(&app_file, 0o600);

    assert_eq!(failure, Some(HostError::AppState(AppStateWriteError::Read(StorageFailure::PermissionDenied))));
    assert!(
        !models_after.contains(&String::from("company-llm/gpt-5-mini")),
        "service A must stay off when app.json is unreadable: {models_after:?}"
    );
    assert!(
        models_after.contains(&String::from("backup-llm/qwen-max")),
        "service B must revert to on when its switch failed: {models_after:?}"
    );
    assert!(page_after.contains(off), "page must still show service A disabled: {page_after}");
}

/// The application starts while `app.json` cannot be read: nobody knows then that a service is switched off. The page
/// says so, and the service is off again as soon as the user looks and the file can be read.
#[cfg(unix)]
#[test]
fn a_service_that_was_switched_off_is_so_again_once_that_can_be_read() {
    let world = World::new("providers-switches-unread");
    let host = world.start();
    let mut rt = window(&host);
    add_gateway(&mut rt);
    saves(&mut rt);
    more(&mut rt, "company-llm", 1);
    let model = String::from("company-llm/gpt-5-mini");
    assert!(!offered(&host, &rt).contains(&model));
    drop((rt, host));

    let app_file = world.root.path.join(codepuppy_storage::relative_path(LayoutKey::App));
    allow(&app_file, 0o000);
    let host = world.start();
    let mut rt = window(&host);
    let (unread, off) = (text(Message::AppRecordUnreadable), text(Message::CustomizationStatusDisabled));
    let shown = (says_now(&rt, unread), says_now(&rt, off));
    allow(&app_file, 0o600);
    assert_eq!(shown, (true, false), "{}", page(&rt));

    show_providers(&mut rt);
    assert_eq!((says_now(&rt, unread), says_now(&rt, off)), (false, true), "{}", page(&rt));
    assert!(!offered(&host, &rt).contains(&model));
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

/// A window has the dialog of a service open, and another question to one waits, while a second window gives the
/// service another address and another key. A key goes to the address it was given for, and to no other.
#[test]
fn a_key_goes_to_the_address_it_was_given_for_while_another_window_changes_both() {
    let world = World::new("providers-two-windows");
    let services = [(GATEWAY, KEY), (MOVED, NEW_KEY)].map(|(host, key)| (host.to_owned(), vec![key.to_owned()]));
    world.platform.state().services = services.into();
    let host = world.start();
    let mut rt = window(&host);
    add_gateway(&mut rt);
    saves(&mut rt);
    let mut other = window(&host);

    // Without a key the dialog asks with the stored one, also at an address that was typed for it.
    edits_gateway(&mut other);
    retype(&mut other, ADDRESS, &address(MOVED));
    presses(&mut other, TEST_TYPED);
    assert_eq!(questions(&world), [gateway_asked(MOVED, KEY)]);
    retype(&mut other, ADDRESS, &address(GATEWAY));

    // The question of the row waits for its turn while the service moves.
    let held = Arc::new(StepGate::default());
    world.platform.state().service_answers = Some(held.clone());
    press_only(&mut rt, &row("company-llm", "test"));
    until(&mut rt, "the question", |_| world.platform.state().service_asked.len() == 1);
    let mut third = window(&host);
    press_only(&mut third, &row("company-llm", "test"));
    let menu = row("company-llm", "more");
    press_only(&mut rt, &menu);
    press_only(&mut rt, &menu_item_key(&menu, 0));
    press_only(&mut rt, ADDRESS);
    for _ in 0..address(GATEWAY).len() {
        rt.key(KeyEvent { key: Key::Backspace, mods: Mods::NONE });
    }
    types(&mut rt, ADDRESS, &address(MOVED));
    types(&mut rt, TYPED_KEY, NEW_KEY);
    press_only(&mut rt, SAVE);
    until(&mut rt, "the save", |rt| element(rt, DIALOG).is_none());
    world.platform.state().service_answers = None;
    held.release(2);
    until(&mut rt, "the answers", |rt| host_of(rt).pending_background_jobs() == 0);
    let before = gateway_asked(GATEWAY, KEY);
    assert_eq!(questions(&world), [before.clone(), before], "they were asked before it moved");

    // The dialog that was open has the address the service has now, and asks there.
    refresh(&mut other);
    presses(&mut other, TEST_TYPED);
    assert_eq!(questions(&world), [gateway_asked(MOVED, NEW_KEY)]);
    assert_eq!(value(&other, ADDRESS), address(MOVED));
    retype(&mut other, NAME, "Our LLM");
    saves(&mut other);
    let entry = stored(&world)["providers"][0].clone();
    assert_eq!((&entry["name"], &entry["baseURL"]), (&json!("Our LLM"), &json!(address(MOVED))));
    presses(&mut other, &row("company-llm", "test"));
    assert_eq!(questions(&world), [gateway_asked(MOVED, NEW_KEY)], "the key is still there");
    world.nothing_left_this_computer();
}

/// The key of a service or the list of the services cannot be written while its address and its key are changed. The
/// service stays where it was with the key it had, also in the next run, and the same press moves both later.
#[cfg(unix)]
#[test]
fn a_service_moves_with_its_key_or_not_at_all() {
    let world = World::new("providers-moves");
    let services = [(GATEWAY, KEY), (MOVED, NEW_KEY)].map(|(host, key)| (host.to_owned(), vec![key.to_owned()]));
    world.platform.state().services = services.into();
    let list = world.root.path.join(codepuppy_storage::relative_path(LayoutKey::CustomProviders));
    let locked = |is_so| world.keys.locked.store(is_so, Ordering::SeqCst);
    let closed = |is_so| allow(list.parent().unwrap(), if is_so { 0o500 } else { 0o700 });
    let ways: [(Message, &dyn Fn(bool)); 2] =
        [(Message::AppKeychainUnavailable, &locked), (Message::AppDataNoPermission, &closed)];
    let mut host = world.start();
    let mut rt = window(&host);
    add_gateway(&mut rt);
    saves(&mut rt);
    for (reason, happens) in ways {
        let mut other = window(&host);
        edits_gateway(&mut rt);
        retype(&mut rt, ADDRESS, &address(MOVED));
        fill(&mut rt, TYPED_KEY, NEW_KEY);
        happens(true);
        press(&mut rt, SAVE);
        until_says(&mut rt, text(reason));
        assert_eq!(stored(&world)["providers"][0]["baseURL"], json!(address(GATEWAY)), "{reason:?}");
        refresh(&mut other);
        presses(&mut other, &row("company-llm", "test"));
        assert_eq!(questions(&world), [gateway_asked(GATEWAY, KEY)], "{reason:?}");
        happens(false);
        assert_eq!((value(&rt, ADDRESS), value(&rt, TYPED_KEY).len()), (address(MOVED), "•".len() * NEW_KEY.len()));
        host.shutdown(PATIENCE);
        drop((rt, other, host));

        host = world.start();
        rt = window(&host);
        presses(&mut rt, &row("company-llm", "test"));
        assert_eq!(questions(&world), [gateway_asked(GATEWAY, KEY)], "{reason:?}, in the next run");
    }
    edits_gateway(&mut rt);
    retype(&mut rt, ADDRESS, &address(MOVED));
    fill(&mut rt, TYPED_KEY, NEW_KEY);
    locked(true);
    press(&mut rt, SAVE);
    until_says(&mut rt, text(Message::AppKeychainUnavailable));
    locked(false);
    saves(&mut rt);
    host.shutdown(PATIENCE);
    drop((rt, host));
    let host = world.start();
    let mut rt = window(&host);
    presses(&mut rt, &row("company-llm", "test"));
    assert_eq!(questions(&world), [gateway_asked(MOVED, NEW_KEY)]);
    world.nothing_left_this_computer();
}

/// The key of a new service could not be stored. Pressing again adds that service, and not another one beside it.
#[test]
fn a_new_service_whose_key_was_not_stored_is_added_by_the_next_press() {
    let world = World::new("providers-again");
    world.platform.state().services = [(GATEWAY.to_owned(), vec![KEY.to_owned()])].into();
    let host = world.start();
    let mut rt = window(&host);
    add_gateway(&mut rt);
    world.keys.locked.store(true, Ordering::SeqCst);
    press(&mut rt, SAVE);
    until_says(&mut rt, text(Message::AppKeychainUnavailable));
    world.keys.locked.store(false, Ordering::SeqCst);
    saves(&mut rt);
    let services = stored(&world)["providers"].clone();
    let ids: Vec<&Value> = services.as_array().unwrap().iter().map(|entry| &entry["id"]).collect();
    assert_eq!(ids, [&json!("company-llm")]);
    presses(&mut rt, &row("company-llm", "test"));
    assert_eq!(questions(&world), [gateway_asked(GATEWAY, KEY)]);
    world.nothing_left_this_computer();
}

/// The service takes its key no more. The button its row has then leads to the service itself: the new key is kept
/// for its address, is used for it, and goes with it. The providers this build knows get none.
#[test]
fn a_new_key_for_a_service_that_refuses_the_old_one_is_kept_for_that_service() {
    let world = World::new("providers-refused");
    world.platform.state().services = [(GATEWAY.to_owned(), vec![NEW_KEY.to_owned()])].into();
    let host = world.start();
    let mut rt = window(&host);
    add_gateway(&mut rt);
    saves(&mut rt);
    presses(&mut rt, &row("company-llm", "test"));
    assert_eq!(questions(&world), [gateway_asked(GATEWAY, KEY)]);
    opens_dialog(&mut rt, &row("company-llm", "update-key"));
    fill(&mut rt, TYPED_KEY, NEW_KEY);
    saves(&mut rt);

    let kept = service_keys(&host, "company-llm");
    assert_eq!((kept, key_of(&host, "company-llm")), (vec![(address(GATEWAY), NEW_KEY.to_owned())], None));
    presses(&mut rt, &row("company-llm", "test"));
    assert_eq!(questions(&world), [gateway_asked(GATEWAY, NEW_KEY)]);
    more(&mut rt, "company-llm", 2);
    until_says(&mut rt, text(Message::ProvidersEmpty));
    until(&mut rt, "its key to go", |rt| service_keys(host_of(rt), "company-llm").is_empty());
    assert_eq!(key_of(&host, "company-llm"), None);
    world.nothing_left_this_computer();
}

/// The dialog was open before the service got another key, and the user typed an address into it that is neither
/// the old nor the new one. The key they typed elsewhere does not go there.
#[test]
fn a_new_key_does_not_go_to_an_address_that_was_typed_before_it() {
    let world = World::new("providers-other-address");
    let services = [(GATEWAY, KEY), (MOVED, NEW_KEY)].map(|(host, key)| (host.to_owned(), vec![key.to_owned()]));
    world.platform.state().services = services.into();
    let host = world.start();
    let mut rt = window(&host);
    add_gateway(&mut rt);
    saves(&mut rt);
    let mut other = window(&host);
    edits_gateway(&mut other);
    retype(&mut other, ADDRESS, &address(MOVED));
    edits_gateway(&mut rt);
    fill(&mut rt, TYPED_KEY, NEW_KEY);
    saves(&mut rt);

    refresh(&mut other);
    presses(&mut other, TEST_TYPED);
    assert_eq!(questions(&world), []);
    assert!(says_now(&other, text(Message::ProvidersTestNoKey)), "{}", page(&other));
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

    // Two consecutive key changes on an open own-service dialog void the in-flight test of the first replacement key.
    add_gateway(&mut rt);
    saves(&mut rt);
    let mut other = window(&host);
    edits_gateway(&mut other);
    edits_gateway(&mut rt);
    fill(&mut rt, TYPED_KEY, NEW_KEY);
    saves(&mut rt);
    refresh(&mut other);
    let held = Arc::new(StepGate::default());
    world.platform.state().service_answers = Some(held.clone());
    press_only(&mut other, TEST_TYPED);
    until(&mut other, "the dialog question", |_| world.platform.state().service_asked.len() == 3);
    more(&mut rt, "company-llm", 0);
    types(&mut rt, TYPED_KEY, "sk-third-0003");
    press_only(&mut rt, SAVE);
    until(&mut rt, "the second key save", |rt| element(rt, DIALOG).is_none());
    held.release(1);
    world.platform.state().service_answers = None;
    until(&mut other, "the late dialog answer", |rt| host_of(rt).pending_background_jobs() == 0);
    refresh(&mut other);
    assert!(!says_now(&other, "HTTP 401") && !says_now(&other, "Connected"), "superseded key test is void");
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
    let kept = [(String::from("https://mine.example.com/v1"), KEY.to_owned())];
    assert_eq!((service_keys(&host, "lab-2"), service_keys(&host, "lab")), (kept.into(), Vec::new()));
    world.nothing_left_this_computer();
}

/// A key is typed for a service that another program gives another address in the meantime. The key does not go there
/// unseen, nor is it lost: the dialog shows the address, and the next press means it.
#[test]
fn a_key_waits_for_the_user_when_another_program_moved_its_service() {
    let world = World::new("providers-moved-with-key");
    let host = world.start();
    write_endpoints(&world, &json!([endpoint("lab", "Lab", "https://lab.example.com/v1")]));
    let mut rt = window(&host);
    more(&mut rt, "lab", 0);
    let moved = json!([endpoint("lab", "Lab", "https://moved.example.com/v1")]);
    write_endpoints(&world, &moved);
    fill(&mut rt, TYPED_KEY, KEY);
    press(&mut rt, SAVE);
    until(&mut rt, "the address it has now", |rt| value(rt, "models/custom-url") == "https://moved.example.com/v1");
    assert_eq!((stored(&world)["providers"].clone(), service_keys(&host, "lab")), (moved.clone(), Vec::new()));
    assert_eq!(value(&rt, TYPED_KEY).len(), "•".len() * KEY.len(), "what was typed is still there");
    saves(&mut rt);
    let kept = [(String::from("https://moved.example.com/v1"), KEY.to_owned())];
    assert_eq!((stored(&world)["providers"].clone(), service_keys(&host, "lab")), (moved, kept.into()));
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

/// The key store is locked as the application starts: nobody can read which keys there are, so none is told as missing,
/// and the next look at the page has them.
#[test]
fn keys_that_cannot_be_read_are_not_told_as_missing_and_are_there_with_the_next_look() {
    let world = World::new("providers-unread-keys");
    let host = world.start();
    let mut rt = window(&host);
    opens_dialog(&mut rt, ADD);
    fill(&mut rt, TYPED_KEY, NEW_KEY);
    saves(&mut rt);
    host.shutdown(PATIENCE);
    drop((rt, host));

    let locked = |is_so| world.keys.locked.store(is_so, Ordering::SeqCst);
    let unread = text(Message::AppRecordUnreadable);
    locked(true);
    let host = world.start();
    let mut rt = window(&host);
    until(&mut rt, "the page", |rt| element(rt, ADD).is_some());
    let seen = (says_now(&rt, unread), says_now(&rt, text(Message::ProvidersEmpty)));
    assert_eq!(seen, (true, false), "{}", page(&rt));

    // A service of the user is there, only its key is not.
    write_endpoints(&world, &json!([endpoint("lab", "Lab", "https://lab.example.com/v1")]));
    press(&mut rt, "settings/tab-general");
    show_providers(&mut rt);
    until_says(&mut rt, "Lab");
    assert!(!says_now(&rt, text(Message::ProvidersNeedsKey)), "{}", page(&rt));

    locked(false);
    press(&mut rt, "settings/tab-general");
    show_providers(&mut rt);
    until_says(&mut rt, "••••••••0002");
    assert!(says_now(&rt, text(Message::ProvidersNeedsKey)), "now it is known that this one has none");
    assert!(!says_now(&rt, unread), "{}", page(&rt));
    assert!(offered(&host, &rt).contains(&"deepseek-byok/deepseek-flash".to_owned()));
    world.nothing_left_this_computer();
}

/// The file of the services of the user cannot be read: that is said, and not that there are none.
#[cfg(unix)]
#[test]
fn services_that_cannot_be_read_are_not_told_as_none() {
    let world = World::new("providers-unread-list");
    write_endpoints(&world, &json!([endpoint("lab", "Lab", "https://lab.example.com/v1")]));
    let path = world.root.path.join(codepuppy_storage::relative_path(LayoutKey::CustomProviders));
    allow(&path, 0o000);
    let host = world.start();
    let mut rt = window(&host);
    until(&mut rt, "the page", |rt| element(rt, ADD).is_some());
    let unread = text(Message::AppRecordUnreadable);
    for _ in 0..2 {
        let seen = (says_now(&rt, unread), says_now(&rt, text(Message::ProvidersEmpty)));
        assert_eq!(seen, (true, false), "{}", page(&rt));
        press(&mut rt, "settings/tab-general");
        show_providers(&mut rt);
        refresh(&mut rt);
    }

    allow(&path, 0o600);
    press(&mut rt, "settings/tab-general");
    show_providers(&mut rt);
    until_says(&mut rt, "lab.example.com");
    assert!(!says_now(&rt, unread), "{}", page(&rt));
}

type RawDiskState = (Vec<(String, String, Vec<String>)>, Vec<(String, String, String)>, bool);

fn raw_disk_state(world: &World, credentials: &codepuppy_storage::CredentialFileStore) -> RawDiskState {
    let ep_path = world.root.path.join(codepuppy_storage::relative_path(LayoutKey::CustomProviders));
    let endpoints = std::fs::read(&ep_path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|v| v["providers"].as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .map(|entry| {
            let id = entry["id"].as_str().unwrap().to_owned();
            let url = entry["baseURL"].as_str().unwrap().to_owned();
            let models = entry["models"].as_array().unwrap().iter().map(|m| m.as_str().unwrap().to_owned()).collect();
            (id, url, models)
        })
        .collect();
    let table = credentials.read_keys().unwrap();
    let has_staged = table.has_staged();
    let active_keys = table
        .services()
        .map(|(at, k)| (at.provider.as_str().to_owned(), at.address.clone(), k.expose_secret().clone()))
        .collect();
    (endpoints, active_keys, has_staged)
}

fn active_engine_services(
    world: &World,
    link: &codepuppy_desktop::composition::account_link::AccountLink,
) -> Vec<(String, String, Vec<String>, String)> {
    let state = world.engine.state();
    let Some((&instance, _)) = state.open.iter().next_back() else { return Vec::new() };
    let epoch = state.starts[instance.0 as usize - 1].account_epoch;
    let Some(Some(doc)) = state.read.get(&instance).map(|[endpoints, _]| endpoints.as_ref()) else {
        return Vec::new();
    };
    let access = link.model_access(epoch).unwrap_or_default();
    let parsed: Value = serde_json::from_slice(doc).unwrap();
    parsed["providers"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| {
            let id = entry["id"].as_str()?.to_owned();
            let url = entry["baseURL"].as_str()?.to_owned();
            let models: Vec<String> =
                entry["models"].as_array()?.iter().filter_map(|m| m.as_str().map(str::to_owned)).collect();
            let key = access
                .service_keys
                .iter()
                .find(|(at, _)| at.provider.as_str() == id && at.address == url)
                .map(|(_, k)| k.expose_secret().clone())?;
            Some((id, url, models, key))
        })
        .collect()
}

fn settle_host_idle(host: &DesktopHost) {
    let deadline = std::time::Instant::now() + PATIENCE;
    loop {
        host.poll_background();
        let busy =
            host.pending_background_jobs() > 0 || host.pending_settings_writes() > 0 || host.pending_memory_jobs() > 0;
        if !busy || std::time::Instant::now() >= deadline {
            break;
        }
        std::thread::yield_now();
    }
}

fn draw_settled(rt: &mut Runtime<WindowShell>) {
    let host = host_of(rt).clone();
    loop {
        settle_host_idle(&host);
        refresh(rt);
        if host.pending_background_jobs() == 0 && host.pending_settings_writes() == 0 && host.pending_memory_jobs() == 0
        {
            break;
        }
    }
}

#[inline(never)]
fn start_world_host(
    world: &World,
) -> (
    DesktopHost,
    Arc<codepuppy_desktop::composition::account_link::AccountLink>,
    codepuppy_storage::CredentialFileStore,
    codepuppy_storage::CustomProvidersFileStore,
) {
    let composed = world.compose();
    let credentials = composed.composition.credentials.clone();
    let endpoints = composed.composition.custom_providers.clone();
    let link = composed.environment.account_link.clone().unwrap();
    let host = composed.desktop_host(world.config(Some(world.directory())));
    (host, link, credentials, endpoints)
}

/// Saving or switching an own service redraws viewer windows on the models page without redrawing an unrelated
/// Settings window (once outstanding work of other lanes is settled), updates untouched fields of a second editing
/// window while voiding its old-key test, and migrates a blank key across a confirmed 3-way clash.
#[test]
fn two_windows_editing_an_own_service_redraw_viewers_only_and_migrate_the_key_across_a_clash() {
    use feature_models::providers::ProvidersAction;

    const SECOND_HOST: &str = "second.example.com";
    const THIRD_HOST: &str = "third.example.com";
    const THIRD_KEY: &str = "sk-third-0003";

    std::thread::Builder::new()
        .name(String::from("own-providers-two-windows"))
        .stack_size(16 * 1024 * 1024)
        .spawn(|| {
            // 1. Committed own-service save redraws viewer windows and never redraws an unrelated Settings window
            // while engine takeover is held apart, after draining provoked viewed-folder work by outstanding count.
            {
                let engine = production::CountingEngine::managed();
                let outside = production::Outside::new(Arc::clone(&engine));
                let root = TempRoot::new("providers-held-engine", codepuppy_contracts::layout::BuildChannel::Dev);
                let host = outside.start(&root);
                let (w1, mut rt1) = production::open_drawn(&host, Surface::Settings);
                show_providers(&mut rt1);
                let (_, mut rt2) = production::open_drawn(&host, Surface::Settings);
                show_providers(&mut rt2);
                let (w3, mut rt3) = production::open_drawn(&host, Surface::Settings);
                draw_settled(&mut rt1);
                draw_settled(&mut rt2);
                draw_settled(&mut rt3);

                add_gateway(&mut rt1);
                saves(&mut rt1);
                draw_settled(&mut rt1);
                draw_settled(&mut rt2);
                draw_settled(&mut rt3);

                edits_gateway(&mut rt1);
                outside.clock.advance_millis(5 * 60_000 + 1);
                refresh(&mut rt3);
                draw_settled(&mut rt3);
                assert!(!host.is_stale(w3));

                edits_gateway(&mut rt2);
                retypes(&mut rt2, ADDRESS, &address(MOVED));
                fill(&mut rt2, TYPED_KEY, NEW_KEY);
                let hold_start = engine.hold_starts();
                press_only(&mut rt2, SAVE);
                production::poll_until(&host, "the save to reach engine start", |_| hold_start.entered() == 1);
                assert!(host.is_stale(w1), "viewer w1 must redraw on committed save");
                assert!(!host.is_stale(w3), "unrelated Settings w3 must not redraw on committed save");
                hold_start.open();
                host.shutdown(PATIENCE);
                drop((rt1, rt2, rt3, host));
            }

            // 2. Two-window form merge, old-key test invalidation, switch viewer-only redraw, 3-way clash & restart.
            let world = World::new("providers-two-windows-table");
            world.platform.state().services =
                [(GATEWAY.to_owned(), vec![KEY.to_owned()]), (MOVED.to_owned(), vec![NEW_KEY.to_owned()])].into();
            let (host, link, credentials, _) = start_world_host(&world);

            let mut rt1 = window(&host);
            add_gateway(&mut rt1);
            saves(&mut rt1);

            let mut rt2 = window(&host);
            let mut rt3 = opened(host.open_window(Surface::Settings).headless(VIEWPORT, Env::new(false, 2.0)));
            draw_settled(&mut rt1);
            draw_settled(&mut rt2);
            draw_settled(&mut rt3);
            let (w1, w2, w3) = (id_of(&rt1), id_of(&rt2), id_of(&rt3));
            assert!(!host.is_stale(w2) && !host.is_stale(w3));

            edits_gateway(&mut rt2);
            press(&mut rt2, TEST_TYPED);
            until_says(&mut rt2, "Connected in ");
            draw_settled(&mut rt2);
            draw_settled(&mut rt3);

            edits_gateway(&mut rt1);
            retypes(&mut rt1, ADDRESS, &address(MOVED));
            fill(&mut rt1, TYPED_KEY, NEW_KEY);
            saves(&mut rt1);
            settle_host_idle(&host);
            assert!(host.is_stale(w2), "viewer w2 must redraw on own-service save");
            draw_settled(&mut rt2);
            draw_settled(&mut rt3);
            assert!(element(&rt1, DIALOG).is_none());
            assert_eq!(value(&rt2, ADDRESS), address(MOVED));
            assert!(!says_now(&rt2, "Connected in "), "key rotation marks form behind and voids old test");

            let company = ProviderId::new("company-llm").unwrap();
            host.providers_action(w1, ProvidersAction::Switch { id: company.clone(), is_on: false }).unwrap();
            settle_host_idle(&host);
            assert!(host.is_stale(w2) && !host.is_stale(w3), "switch redraws viewers only");
            host.providers_action(w1, ProvidersAction::Switch { id: company, is_on: true }).unwrap();
            draw_settled(&mut rt1);
            draw_settled(&mut rt2);
            draw_settled(&mut rt3);
            assert_eq!(
                active_engine_services(&world, &link),
                vec![(
                    String::from("company-llm"),
                    address(MOVED),
                    vec![String::from("gpt-5-mini")],
                    NEW_KEY.to_owned(),
                )]
            );
            assert_eq!(
                raw_disk_state(&world, &credentials),
                (
                    vec![(String::from("company-llm"), address(MOVED), vec![String::from("gpt-5-mini")])],
                    vec![(String::from("company-llm"), address(MOVED), NEW_KEY.to_owned())],
                    false,
                )
            );

            key(&mut rt2, Key::Escape, Mods::NONE);
            edits_gateway(&mut rt1);
            retypes(&mut rt1, NAME, "我的实验室二号");
            press(&mut rt1, "models/custom-images");
            draw_settled(&mut rt3);

            edits_gateway(&mut rt2);
            retypes(&mut rt2, NAME, "二窗实验室");
            retypes(&mut rt2, ADDRESS, &address(SECOND_HOST));
            retypes(&mut rt2, "models/custom-model", "gpt-5-mini, qwen-vl");
            fill(&mut rt2, TYPED_KEY, THIRD_KEY);
            saves(&mut rt2);
            settle_host_idle(&host);
            assert!(host.is_stale(w1), "viewer w1 must redraw");
            draw_settled(&mut rt1);
            assert!(element(&rt2, DIALOG).is_none());
            assert_eq!(value(&rt1, NAME), "我的实验室二号");
            assert_eq!(value(&rt1, ADDRESS), address(SECOND_HOST));
            assert_eq!(value(&rt1, "models/custom-model"), "gpt-5-mini, qwen-vl");
            assert_eq!(
                active_engine_services(&world, &link),
                vec![(
                    String::from("company-llm"),
                    address(SECOND_HOST),
                    vec![String::from("gpt-5-mini"), String::from("qwen-vl")],
                    THIRD_KEY.to_owned(),
                )]
            );

            draw_settled(&mut rt3);
            retypes(&mut rt1, ADDRESS, &address(THIRD_HOST));
            press(&mut rt1, SAVE);
            until_says(&mut rt1, "二窗实验室");
            settle_host_idle(&host);
            assert!(!host.is_stale(w3), "Settings window must not redraw on own-service clash/rollback");
            assert_eq!(
                active_engine_services(&world, &link),
                vec![(
                    String::from("company-llm"),
                    address(SECOND_HOST),
                    vec![String::from("gpt-5-mini"), String::from("qwen-vl")],
                    THIRD_KEY.to_owned(),
                )],
                "3-way clash rolls back staged key"
            );
            assert!(!raw_disk_state(&world, &credentials).2, "no staged key left after clash");

            saves(&mut rt1);
            settle_host_idle(&host);
            let expected_third = vec![(
                String::from("company-llm"),
                address(THIRD_HOST),
                vec![String::from("gpt-5-mini"), String::from("qwen-vl")],
                THIRD_KEY.to_owned(),
            )];
            assert_eq!(active_engine_services(&world, &link), expected_third);
            let (eps, keys_before, staged_before) = raw_disk_state(&world, &credentials);
            assert_eq!(
                (eps.len(), keys_before.clone(), staged_before),
                (1, vec![(String::from("company-llm"), address(THIRD_HOST), THIRD_KEY.to_owned())], false)
            );
            host.shutdown(PATIENCE);
            drop((rt1, rt2, rt3, host));

            let restarted = world.start();
            let mut rtr = window(&restarted);
            draw_settled(&mut rtr);
            let (_, keys_after, staged_after) = raw_disk_state(&world, &credentials);
            assert_eq!((keys_after, staged_after), (keys_before, false));
            restarted.shutdown(PATIENCE);
            drop((rtr, restarted));
            world.nothing_left_this_computer();
        })
        .unwrap()
        .join()
        .unwrap();
}

/// Covers `KeyStoreLocked`, `StoreFailed`, `CrashBetween` (both URL move and same-URL rotation), `RefreshLate`
/// catalog persistence, and `ServiceDeletedMeanwhile` across the active engine and raw disk before/after cold restart.
#[test]
fn failed_locked_deleted_interrupted_or_late_refresh_saves_keep_engine_and_disk_whole() {
    use codepuppy_account::ServiceAt;
    use codepuppy_contracts::primitives::Redacted;
    use feature_models::providers::ProvidersAction;

    std::thread::Builder::new()
        .name(String::from("own-providers-disk-restart"))
        .stack_size(16 * 1024 * 1024)
        .spawn(|| {
            let world = World::new("providers-failures-and-crash");
            let (host, link, credentials, endpoint_store) = start_world_host(&world);

            let mut rt1 = window(&host);
            add_gateway(&mut rt1);
            saves(&mut rt1);
            let mut rt2 = window(&host);
            draw_settled(&mut rt1);
            draw_settled(&mut rt2);
            let baseline_engine =
                vec![(String::from("company-llm"), address(GATEWAY), vec![String::from("gpt-5-mini")], KEY.to_owned())];
            let baseline_disk = (
                vec![(String::from("company-llm"), address(GATEWAY), vec![String::from("gpt-5-mini")])],
                vec![(String::from("company-llm"), address(GATEWAY), KEY.to_owned())],
                false,
            );
            assert_eq!(active_engine_services(&world, &link), baseline_engine);
            assert_eq!(raw_disk_state(&world, &credentials), baseline_disk);

            // KeyStoreLocked: both blank key (moving existing key) and typed NEW_KEY fail without touching disk or engine.
            edits_gateway(&mut rt2);
            edits_gateway(&mut rt1);
            retypes(&mut rt1, ADDRESS, &address(MOVED));
            for typed_key in ["", NEW_KEY] {
                empty(&mut rt1, TYPED_KEY);
                if !typed_key.is_empty() {
                    fill(&mut rt1, TYPED_KEY, typed_key);
                }
                world.keys.locked.store(true, Ordering::SeqCst);
                press(&mut rt1, SAVE);
                settle_host_idle(&host);
                world.keys.locked.store(false, Ordering::SeqCst);
                refresh(&mut rt1);
                assert!(says_now(&rt1, text(Message::AppKeychainUnavailable)), "locked key={typed_key}");
                assert_eq!(value(&rt1, ADDRESS), address(MOVED));
            }
            assert_eq!(value(&rt2, ADDRESS), address(GATEWAY));
            assert_eq!(active_engine_services(&world, &link), baseline_engine);
            assert_eq!(raw_disk_state(&world, &credentials), baseline_disk);

            // StoreFailed: endpoint document write blocked after key staging rolls back staged key and preserves draft.
            empty(&mut rt1, TYPED_KEY);
            fill(&mut rt1, TYPED_KEY, NEW_KEY);
            let ep_path = world.root.path.join(codepuppy_storage::relative_path(LayoutKey::CustomProviders));
            let original_ep_bytes = std::fs::read(&ep_path).unwrap();
            endpoint_store.set_aside().unwrap();
            std::fs::create_dir_all(ep_path.join("in-the-way")).unwrap();
            press(&mut rt1, SAVE);
            settle_host_idle(&host);
            refresh(&mut rt1);
            assert!(says_now(&rt1, text(Message::AppDataBlocked)));
            assert_eq!(value(&rt1, ADDRESS), address(MOVED));
            assert_eq!(value(&rt1, TYPED_KEY).chars().count(), NEW_KEY.len());
            assert_eq!(value(&rt2, ADDRESS), address(GATEWAY));
            assert_eq!(host.models_snapshot().custom_providers.unwrap().entries()[0].base_url, address(GATEWAY));
            assert_eq!(active_engine_services(&world, &link), baseline_engine);
            assert_eq!(raw_disk_state(&world, &credentials).1, baseline_disk.1);
            assert!(!raw_disk_state(&world, &credentials).2, "staged key aborted on StoreFailed");
            std::fs::remove_dir_all(&ep_path).unwrap();
            std::fs::write(&ep_path, &original_ep_bytes).unwrap();
            host.shutdown(PATIENCE);
            drop((rt1, rt2, host));

            // CrashBetween: stage service key on disk (1. URL move, 2. same-URL models+key rotation) and crash before endpoint write.
            for (op_no, target_url) in [(91_u64, address(MOVED)), (92_u64, address(GATEWAY))] {
                let (host_c, link_c, _, _) = start_world_host(&world);
                let mut rtc = window(&host_c);
                draw_settled(&mut rtc);
                let company = ProviderId::new("company-llm").unwrap();
                let staged_entry = codepuppy_models::CustomProviderEntryV1 {
                    provider_id: company.clone(),
                    display_name: String::from("Company LLM"),
                    protocol: codepuppy_models::ProviderProtocol::OpenAiCompatible,
                    base_url: target_url.clone(),
                    models: vec![codepuppy_models::CustomModelEntryV1 {
                        id: codepuppy_contracts::models::ModelId::new("lab-v2").unwrap(),
                        image_input: false,
                    }],
                    enabled: true,
                    has_credential: true,
                };
                host_c
                    .account_service()
                    .unwrap()
                    .apply(codepuppy_account::Command::StageServiceKey {
                        op: op_no,
                        service: ServiceAt { provider: company.clone(), address: target_url },
                        fingerprint: staged_entry.pair_digest(),
                        api_key: Some(Redacted::new(NEW_KEY.to_owned())),
                        move_from: None,
                    })
                    .unwrap();
                assert_eq!(active_engine_services(&world, &link_c), baseline_engine, "engine before crash op={op_no}");
                let (pre_eps, pre_keys, pre_staged) = raw_disk_state(&world, &credentials);
                assert_eq!((pre_eps, pre_keys, pre_staged), (baseline_disk.0.clone(), baseline_disk.1.clone(), true));
                host_c.shutdown(PATIENCE);
                drop((rtc, host_c));

                let (restarted, link_r, _, _) = start_world_host(&world);
                let mut rtr = window(&restarted);
                draw_settled(&mut rtr);
                edits_gateway(&mut rtr);
                assert_eq!(value(&rtr, ADDRESS), address(GATEWAY));
                assert_eq!(active_engine_services(&world, &link_r), baseline_engine, "engine after crash op={op_no}");
                assert_eq!(raw_disk_state(&world, &credentials), baseline_disk, "raw disk AFTER restart op={op_no}");
                restarted.shutdown(PATIENCE);
                drop((rtr, restarted));
            }

            // RefreshLate + ServiceDeletedMeanwhile on disk and engine.
            let (host_d, link_d, _, _) = start_world_host(&world);
            let mut rtd1 = window(&host_d);
            let mut rtd2 = window(&host_d);
            draw_settled(&mut rtd1);
            draw_settled(&mut rtd2);

            let newer_cat = {
                let mut cat = sample(MODEL_CATALOG);
                cat["data"].as_array_mut().unwrap().retain(|m| m["id"] == "deepseek-v4-pro");
                cat.to_string().into_bytes()
            };
            host_d.apply_platform_catalog_bytes(&newer_cat).unwrap();
            settle_host_idle(&host_d);
            let live_path = world.root.path.join(codepuppy_storage::relative_path(LayoutKey::LiveModels));
            let kept: Value = serde_json::from_slice(&std::fs::read(&live_path).unwrap()).unwrap();
            assert_eq!(kept["catalog"], serde_json::from_slice::<Value>(&newer_cat).unwrap());

            edits_gateway(&mut rtd1);
            retypes(&mut rtd1, "models/custom-model", "lab-next");
            fill(&mut rtd1, TYPED_KEY, NEW_KEY);
            host_d
                .providers_action(id_of(&rtd2), ProvidersAction::Remove(ProviderId::new("company-llm").unwrap()))
                .unwrap();
            settle_host_idle(&host_d);
            refresh(&mut rtd2);
            assert!(element(&rtd2, DIALOG).is_none());

            press(&mut rtd1, SAVE);
            until_says(&mut rtd1, text(Message::ModelsCustomGone));
            settle_host_idle(&host_d);
            assert_eq!(value(&rtd1, "models/custom-model"), "lab-next");
            assert!(active_engine_services(&world, &link_d).is_empty());
            assert_eq!(raw_disk_state(&world, &credentials), (Vec::new(), Vec::new(), false));
            host_d.shutdown(PATIENCE);
            drop((rtd1, rtd2, host_d));

            let (host_end, _, _, _) = start_world_host(&world);
            let mut rte = window(&host_end);
            draw_settled(&mut rte);
            assert_eq!(raw_disk_state(&world, &credentials), (Vec::new(), Vec::new(), false));
            host_end.shutdown(PATIENCE);
            drop((rte, host_end));
            world.nothing_left_this_computer();
        })
        .unwrap()
        .join()
        .unwrap();
}
