//! The key store of the system may ask the user before it gives a key, and they have not answered yet. Whoever asked it
//! waits for that, and nobody else does: no page, no other press, no start.

use super::*;

/// Imports a connector called `name` that needs a key, and enters `FAKE-<name>` as that.
fn with_a_key(desk: &Desk, rt: &mut Runtime<WindowShell>, name: &str) -> PackageKey {
    let before = imported(desk);
    let server =
        json!({ "command": "npx", "args": ["-y", format!("@example/{name}-mcp")], "env": { "A_TOKEN": "FAKE" } });
    let servers = json!({ "mcpServers": { (name): server } });
    import_file(rt, &desk.root.join(format!("other-tool/{name}.json")), servers.to_string().as_bytes());
    press(rt, "customization/consent:allow");
    let key = imported(desk).into_iter().find(|key| !before.contains(key)).expect("it is installed");
    act_on(rt, CustomizationAction::OpenOptions(item(&key)));
    settle(rt);
    type_text(rt, option_input(0), &format!("FAKE-{name}"));
    press(rt, OPTIONS_SAVE);
    assert_eq!((error(rt), state(rt, &key)), (None, Some(PackageRuntimeState::Active)));
    key
}

fn item(key: &PackageKey) -> ItemRef {
    ItemRef { id: key.id.clone(), scope: key.scope.clone() }
}

fn act_on(rt: &Runtime<WindowShell>, action: CustomizationAction) {
    host(rt).customization_action(rt.state.window(), action).unwrap();
}

/// The connectors that run by now, each with the keys it was given.
fn given(desk: &Desk) -> Vec<(String, Vec<String>)> {
    desk.launcher.on.lock().unwrap().clone()
}

/// An engine asks for the credentials after a start at which the key store was away. The host answers everybody else
/// meanwhile, and what they change counts: a key that was replaced is not handed out, and that of an extension that was
/// switched on is asked for as well.
#[test]
fn the_host_answers_everybody_else_while_an_engine_waits_for_the_key_store() {
    let desk = Desk::new("held-credentials");
    let rt = desk.start();
    let folder = |name: &str| CanonicalDirectory::new(format!("/tmp/cp-hub-{name}")).unwrap();
    let [first, other] = ["a", "b"].map(|name| notes_in(&rt, name, &folder(name), true));
    let at = desk.clock.now_utc();
    host(&rt).core.borrow_mut().extensions_inline(|host, _| host.set_enabled(&other, false, at)).unwrap();
    drop(rt);
    desk.keys.set_locked(true);
    let rt = desk.start();
    desk.keys.set_locked(false);
    let extensions = Arc::clone(host(&rt).core.borrow().extensions.shared());

    desk.keys.hold_next();
    let answers = host(&rt).sidecar_answers();
    let asks = std::thread::spawn(move || answers.package_credentials());
    desk.keys.until_held();
    let free = || extensions.try_lock().expect("the host waits for the key store");
    free().set_enabled(&other, true, at).unwrap();
    let need = free().view().package(&first.id, &first.scope).unwrap().options[0].key.clone();
    let typed = BTreeMap::from([(need, Redacted::new(String::from("FAKE-new")))]);
    let read = free().read_options(&first, &typed, at).unwrap();
    let sealed = read.seal().unwrap();
    assert_eq!(free().save_options(sealed, at), Ok(true));
    desk.keys.answer();

    let credentials = asks.join().unwrap().expect("the key store answered");
    let mut credentials: Vec<_> = credentials.iter().map(|given| given.value.expose_secret().as_str()).collect();
    credentials.sort_unstable();
    assert_eq!(credentials, ["FAKE-b", "FAKE-new"]);
}

/// The user saves a key, about which the key store asks them. What they press meanwhile is done, and once they answered
/// the key is saved.
#[test]
fn another_press_is_done_while_the_key_store_asks_about_a_key_that_is_saved() {
    let desk = Desk::new("held-save");
    let mut rt = desk.start();
    press(&mut rt, "app/customize-connectors");
    let [first, other] = ["alpha", "beta"].map(|name| with_a_key(&desk, &mut rt, name));

    act_on(&rt, CustomizationAction::OpenOptions(item(&first)));
    settle(&mut rt);
    type_text(&mut rt, option_input(0), "FAKE-new");
    desk.keys.hold_next();
    press_only(&mut rt, OPTIONS_SAVE);
    until(&mut rt, "nobody asks the key store", |_| desk.keys.is_held());
    act_on(&rt, CustomizationAction::ToggleEnabled { item: item(&other), enabled: false });
    until(&mut rt, "another press waits for the key store", |rt| {
        state(rt, &other) == Some(PackageRuntimeState::Disabled)
    });
    assert_eq!(given(&desk).iter().filter(|(name, _)| name == "alpha").count(), 1, "it goes on with the key it had");

    desk.keys.answer();
    settle(&mut rt);
    settle(&mut rt);
    assert_eq!((error(&rt), state(&rt, &first)), (None, Some(PackageRuntimeState::Active)));
    assert_eq!(given(&desk), [(String::from("alpha"), vec![String::from("FAKE-new")])]);
}

/// The app starts and the key store asks the user about the keys of the extensions. The page shows what is installed at
/// once, and the connectors run as soon as they answered.
#[test]
fn a_start_shows_what_is_installed_while_the_key_store_asks() {
    let desk = Desk::new("held-start");
    let mut rt = desk.start();
    press(&mut rt, "app/customize-connectors");
    let key = with_a_key(&desk, &mut rt, "alpha");
    drop(rt);

    desk.keys.hold_next();
    let started = desk.staged();
    started.connect_customization(desk.services()).unwrap();
    let mut rt = draws(&started, Surface::Customization);
    until(&mut rt, "the page waits for the key store", |rt| state(rt, &key).is_some());
    until(&mut rt, "nobody asks the key store", |_| desk.keys.is_held());
    assert_ne!(state(&rt, &key), Some(PackageRuntimeState::Active), "its key is not there yet");

    desk.keys.answer();
    settle(&mut rt);
    assert_eq!((error(&rt), state(&rt, &key)), (None, Some(PackageRuntimeState::Active)));
}
