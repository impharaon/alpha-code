//! The key store of the system may ask the user before it gives a key, and they have not answered yet. Whoever asked it
//! waits for that, and nobody else does: no page, no other press, no start.

use std::sync::mpsc::channel;

use codepuppy_extensions::standing::PackageTrouble;
use codepuppy_session::SendWaits;
use feature_conversation::SEND;
use feature_customization::OptionValue;

use super::*;
use crate::application::extensions_host::PackageCredential;
use crate::bindings::problems::Problem;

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

/// The connector `name` as [`given`] has it with `key`.
fn has_key(name: &str, key: &str) -> (String, Vec<String>) {
    (name.to_owned(), vec![key.to_owned()])
}

/// The connectors that run by now, each with the keys it was given.
fn given(desk: &Desk) -> Vec<(String, Vec<String>)> {
    desk.launcher.on.lock().unwrap().clone()
}

/// The app starts, and the key store asks the user about the key of the extension `key`.
fn started_asking(desk: &Desk, key: &PackageKey) -> Runtime<WindowShell> {
    desk.keys.hold_next();
    let started = desk.staged();
    started.connect_customization(desk.services()).unwrap();
    let mut rt = draws(&started, Surface::Customization);
    until(&mut rt, "the page waits for the key store", |rt| state(rt, key).is_some());
    until(&mut rt, "nobody asks the key store", |_| desk.keys.is_held());
    rt
}

/// Whether the extension `key` is said to lack a key by its own state, by that of its connector, by the list of what does
/// not work, by its page, which offers to enter one, and by what the assistant is told.
fn lacks_a_key(rt: &mut Runtime<WindowShell>, key: &PackageKey) -> [bool; 5] {
    host(rt).show_package(rt.state.window(), item(key));
    until(rt, "its page does not come", |rt| rt.find("customization/detail:menu").is_some());
    let told = diagnosis(rt).to_string();
    let host = host(rt);
    let core = host.core.borrow();
    let view = core.extensions.view().package(&key.id, &key.scope).unwrap();
    let [connector] = &view.connectors[..] else { panic!("one connector") };
    let is_about_it = |of: &Problem| matches!(of, Problem::Package { trouble: PackageTrouble::NeedsKey, .. });
    [
        view.standing.state() == PackageRuntimeState::NeedsAuth(ConnectorWait::Key),
        connector.standing.needs() == Some(ConnectorWait::Key),
        core.problems(core.windows.get(&rt.state.window()).unwrap()).iter().any(is_about_it),
        ending(rt, ":fill").is_some(),
        told.contains("needs_api_key") || told.contains("needs_config"),
    ]
}

/// A plugin with an option of its own, `sensitive` or not, that its connector is told of as it starts and can do without.
fn with_an_option(sensitive: bool) -> ConvertedPlugin {
    let mut plugin = notes_plugin();
    // `PluginOption` and `SecretNeed` of the kernel, as `conversion/plugin.rs` writes them.
    plugin.definition["options"] = json!({
        "token": { "type": "string", "title": "Token", "description": "", "required": false, "sensitive": sensitive },
    });
    plugin.definition["secrets"] = if sensitive {
        let target = json!({ "file": ".claude-plugin/plugin.json", "pointer": "/userConfig/token/default" });
        json!([{ "id": "need_token", "componentId": "$package", "label": "Token", "targets": [target], "optional": true }])
    } else {
        json!([])
    };
    plugin.definition["entries"][0]["environment"] = json!({});
    // The first that knows of a credential a package can do without.
    plugin.definition["requires"]["kernelRevision"] = json!(8);
    plugin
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
    assert_eq!(free().save_options(sealed, at), Ok(()));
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

/// What the user typed under a hidden option while the key store asks them about it is gone where another version has come
/// meanwhile that shows the value of that option: nobody reads it as that, and it is on no page and in no ledger.
#[test]
fn a_key_that_is_saved_is_never_taken_for_an_option_that_is_shown() {
    let desk = Desk::new("held-shown");
    let mut rt = desk.start();
    press(&mut rt, "app/customize-connectors");
    install_for(&rt, LedgerScope::Global, with_an_option(true));
    settle(&mut rt);
    let key = imported(&desk).remove(0);
    act_on(&rt, CustomizationAction::OpenOptions(item(&key)));
    settle(&mut rt);
    type_text(&mut rt, option_input(0), "FAKE-typed");
    desk.keys.hold_next();
    press_only(&mut rt, OPTIONS_SAVE);
    until(&mut rt, "nobody asks the key store", |_| desk.keys.is_held());
    install_for(&rt, LedgerScope::Global, with_an_option(false));

    desk.keys.answer();
    settle(&mut rt);
    settle(&mut rt);
    let option = host(&rt).core.borrow().extensions.view().package(&key.id, &key.scope).unwrap().options[0].clone();
    assert_eq!((option.sensitive, option.value), (false, OptionValue::Unset));
    assert_eq!(
        (error(&rt), failure(&rt)),
        (Some(CustomizationError::Changed.into()), Some(Message::AppItemChanged.key()))
    );
    assert_eq!(field(&rt, option_input(0)).as_deref(), Some(""), "it is not read out to the user either");
    assert_no_plaintext_below(&desk.root, "FAKE-typed");
}

/// Two windows save a key for the same extension. The one that was saved while the key store still asked about the other
/// stays; and one that was asked for before the extension was removed is not for the one that was installed again.
#[test]
fn a_key_that_was_asked_for_earlier_takes_the_place_of_nothing_that_came_since() {
    for (is_removed, stays) in [(false, "FAKE-other"), (true, "")] {
        let desk = Desk::new(&format!("held-overtaken-{is_removed}"));
        let mut rt = desk.start();
        press(&mut rt, "app/customize-connectors");
        install_for(&rt, LedgerScope::Global, notes_plugin());
        let key = imported(&desk).remove(0);
        let (extensions, at) = (Arc::clone(host(&rt).core.borrow().extensions.shared()), desk.clock.now_utc());
        let read = |text: &str| {
            let mut host = extensions.lock().unwrap();
            let need = host.view().package(&key.id, &key.scope).unwrap().options[0].key.clone();
            host.read_options(&key, &BTreeMap::from([(need, Redacted::new(text.to_owned()))]), at).unwrap()
        };
        let asked = read("FAKE-first");
        desk.keys.hold_next();
        let sealed = std::thread::spawn(move || asked.seal());
        desk.keys.until_held();
        if is_removed {
            extensions.lock().unwrap().uninstall(&key, at).unwrap();
            install_for(&rt, LedgerScope::Global, notes_plugin());
        } else {
            let other = read("FAKE-other").seal().unwrap();
            extensions.lock().unwrap().save_options(other, at).unwrap();
        }
        desk.keys.answer();
        let sealed = sealed.join().unwrap().unwrap();
        assert_eq!(extensions.lock().unwrap().save_options(sealed, at), Err(CustomizationError::Changed));
        let held = extensions.lock().unwrap().package_credentials().held();
        let held: Vec<&str> = held.iter().map(|given| given.value.expose_secret().as_str()).collect();
        assert_eq!(held.concat(), stays);
    }
}

/// The user saves the same form twice while the key store asks about the first: the second is what they want of it, and
/// nothing is said of the first.
#[test]
fn a_form_that_is_saved_once_more_is_saved_as_it_is_by_then() {
    let desk = Desk::new("held-twice");
    let mut rt = desk.start();
    press(&mut rt, "app/customize-connectors");
    let key = with_a_key(&desk, &mut rt, "alpha");
    act_on(&rt, CustomizationAction::OpenOptions(item(&key)));
    settle(&mut rt);
    type_text(&mut rt, option_input(0), "FAKE-new");
    desk.keys.hold_next();
    press_only(&mut rt, OPTIONS_SAVE);
    until(&mut rt, "nobody asks the key store", |_| desk.keys.is_held());
    assert!(host(&rt).handle_ime(rt.state.window(), &Ime::Commit(String::from("er")), Some(option_input(0))));
    act_on(&rt, CustomizationAction::SaveOptions(item(&key)));
    until(&mut rt, "the second waits for the first", |_| given(&desk) == [has_key("alpha", "FAKE-newer")]);
    desk.keys.answer();
    settle(&mut rt);
    settle(&mut rt);
    assert_eq!((error(&rt), failure(&rt)), (None, None));
    assert_eq!(given(&desk), [has_key("alpha", "FAKE-newer")]);
}

/// A connector of the user's own that is off is replaced, and removed in another window while the key store asks about the
/// keys of the new one. It stays removed: nothing is installed and nothing runs.
#[test]
fn a_connector_that_is_removed_while_its_keys_are_sealed_does_not_come_back() {
    let desk = Desk::new("held-own");
    let mut rt = desk.start();
    press(&mut rt, "app/customize-connectors");
    let own = |command: &str| {
        let secrets = Redacted::new(String::from("NOTES_TOKEN=FAKE-typed"));
        OwnConnector { name: String::from("notes"), command: command.to_owned(), secrets, ..OwnConnector::default() }
    };
    let adds = |rt: &Runtime<WindowShell>, typed: OwnConnector| {
        act_on(rt, CustomizationAction::Open(PageDialog::OwnConnector));
        *host(rt)
            .core
            .borrow_mut()
            .own::<ExtensionsScope>()
            .window(rt.state.window())
            .unwrap()
            .own_connector
            .change() = typed;
        act_on(rt, CustomizationAction::AddConnector);
    };
    let installed = |rt: &Runtime<WindowShell>| -> Vec<PackageKey> {
        let host = host(rt);
        let core = host.core.borrow();
        let keys = core.extensions.view().packages.iter().map(|row| row.package.key.clone());
        keys.filter(|key| key.id.as_str().starts_with("user:")).collect()
    };
    adds(&rt, own("npx -y @a/notes"));
    settle(&mut rt);
    settle(&mut rt);
    let key = installed(&rt).remove(0);
    act_on(&rt, CustomizationAction::ToggleEnabled { item: item(&key), enabled: false });
    settle(&mut rt);
    assert_eq!((error(&rt), state(&rt, &key)), (None, Some(PackageRuntimeState::Disabled)));

    desk.keys.hold_next();
    adds(&rt, own("npx -y @b/notes"));
    until(&mut rt, "nobody asks the key store", |_| desk.keys.is_held());
    act_on(&rt, CustomizationAction::Uninstall(item(&key)));
    until(&mut rt, "it is not removed", |rt| state(rt, &key).is_none());
    desk.keys.answer();
    settle(&mut rt);
    settle(&mut rt);
    assert_eq!((installed(&rt), given(&desk)), (Vec::new(), Vec::new()));
    assert_eq!(
        (error(&rt), failure(&rt)),
        (Some(CustomizationError::Changed.into()), Some(Message::AppItemChanged.key()))
    );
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

    let mut rt = started_asking(&desk, &key);
    assert_eq!(state(&rt, &key), Some(PackageRuntimeState::PendingReload), "its key is not there yet");

    desk.keys.answer();
    settle(&mut rt);
    assert_eq!((error(&rt), state(&rt, &key)), (None, Some(PackageRuntimeState::Active)));
}

/// Nobody calls a key missing that is still being read, and nothing asks for it: whoever shows the extension says that it
/// is on its way. Once the key store has answered it runs with its key, or lacks one that is lost.
#[test]
fn a_key_that_is_being_read_is_not_said_to_be_missing() {
    for is_lost in [false, true] {
        let desk = Desk::new(&format!("held-word-{is_lost}"));
        let mut rt = desk.start();
        press(&mut rt, "app/customize-connectors");
        let key = with_a_key(&desk, &mut rt, "alpha");
        drop(rt);

        let mut rt = started_asking(&desk, &key);
        press_only(&mut rt, "app/customize-connectors");
        assert_eq!(
            (cards(&rt, "customization/installed/").len(), ending(&rt, ":fill")),
            (1, None),
            "nor does the list"
        );
        assert_eq!(lacks_a_key(&mut rt, &key), [false; 5]);
        assert_eq!(status(&rt), says(Message::CustomizationWordApplies));
        let extensions = Arc::clone(host(&rt).core.borrow().extensions.shared());
        let test = extensions.lock().unwrap().connection_test(&key, None, rt.state.window(), None);
        let found = test.expect("it waits for nothing the user has to do").run(&extensions);
        assert_eq!(extensions.lock().unwrap().record_test(found), Err(CustomizationError::Untestable));
        let signs_in = extensions.lock().unwrap().authorization(&SignInTo::Package(key.clone(), None), false);
        assert_eq!(signs_in.err(), Some(CustomizationError::NothingToAuthorize));

        desk.keys.is_lost.store(is_lost, Ordering::SeqCst);
        desk.keys.answer();
        settle(&mut rt);
        assert_eq!(lacks_a_key(&mut rt, &key), [is_lost; 5]);
        if !is_lost {
            choose(&mut rt, Message::CustomizationTestConnection);
            assert_eq!((error(&rt), status(&rt)), (None, says(Message::CustomizationWordReady)));
            assert_eq!(*desk.launcher.given.lock().unwrap(), [[String::from("FAKE-alpha")]]);
        }
    }
}

/// A connector can do without its key, and the user entered one: its own, or an option of its package, which it is told of
/// as well. Switched on again it waits until that is read: an engine that was told of it before would run it without. Red
/// before for the option: only the keys of the connector itself were waited for.
#[test]
fn a_connector_does_not_run_without_a_key_that_is_still_being_read() {
    let server = json!({ "command": "npx", "args": ["-y", "@example/alpha-mcp"], "env": { "A_TOKEN": "FAKE" } });
    let servers = json!({ "mcpServers": { "notes": server } });
    let mut own = convert("/home/me/alpha.json", LocalFile::Servers(servers)).unwrap();
    own.definition["secrets"][0]["optional"] = json!(true);
    own.definition["requires"]["kernelRevision"] = json!(8);
    for (of, plugin) in [("connector", own), ("package", with_an_option(true))] {
        let desk = Desk::new(&format!("held-optional-{of}"));
        let mut rt = desk.start();
        desk.launcher.is_replaced();
        press(&mut rt, "app/customize-connectors");
        let id = PackageId::new(plugin.definition["id"].as_str().unwrap()).unwrap();
        let key = PackageKey { id, scope: InstallScope::Global };
        install_for(&rt, LedgerScope::Global, plugin);
        settle(&mut rt);
        act_on(&rt, CustomizationAction::OpenOptions(item(&key)));
        settle(&mut rt);
        type_text(&mut rt, option_input(0), "FAKE-alpha");
        press(&mut rt, OPTIONS_SAVE);
        act_on(&rt, CustomizationAction::ToggleEnabled { item: item(&key), enabled: false });
        settle(&mut rt);
        assert_eq!((error(&rt), state(&rt, &key)), (None, Some(PackageRuntimeState::Disabled)), "{of}");

        desk.keys.hold_next();
        act_on(&rt, CustomizationAction::ToggleEnabled { item: item(&key), enabled: true });
        until(&mut rt, "nobody asks the key store", |_| desk.keys.is_held());
        assert_eq!((state(&rt, &key), given(&desk)), (Some(PackageRuntimeState::PendingReload), Vec::new()), "{of}");

        desk.keys.answer();
        settle(&mut rt);
        settle(&mut rt);
        assert_eq!(given(&desk), [has_key("notes", "FAKE-alpha")], "{of}");
    }
}

/// The app starts, and the key store asks the user about the one extension that needs a key. An engine that starts waits
/// a moment for that and goes without. They switch the extension off and leave the question where it is: whoever waited
/// for the answer goes on, and nobody waits for it from then on. Red before: all of them waited until it was answered.
#[test]
fn nobody_waits_for_a_key_that_nothing_needs_any_more_and_a_start_only_for_a_moment() {
    let desk = Desk::new("held-for-nothing");
    let mut rt = desk.start();
    press(&mut rt, "app/customize-connectors");
    let key = with_a_key(&desk, &mut rt, "alpha");
    drop(rt);

    let mut rt = started_asking(&desk, &key);
    let answers = host(&rt).sidecar_answers();
    let asks = |ask: fn(&SidecarAnswers) -> Option<Vec<PackageCredential>>| {
        let ((tells, told), answers) = (channel(), answers.clone());
        std::thread::spawn(move || tells.send(ask(&answers).map(|given| given.len())).ok());
        told
    };
    assert_eq!(asks(SidecarAnswers::package_credentials_at_a_start).recv_timeout(PATIENCE), Ok(None));
    let waits = asks(SidecarAnswers::package_credentials);
    act_on(&rt, CustomizationAction::ToggleEnabled { item: item(&key), enabled: false });
    until(&mut rt, "it is not switched off", |rt| state(rt, &key) == Some(PackageRuntimeState::Disabled));
    let begin = [SidecarAnswers::package_credentials, SidecarAnswers::package_credentials_at_a_start].map(asks);
    for told in begin.into_iter().chain([waits]) {
        assert_eq!(told.recv_timeout(PATIENCE), Ok(Some(0)));
    }
    assert!(desk.keys.is_held(), "nobody has answered it");
    desk.keys.answer();
    settle(&mut rt);
}

/// The user brings over a plugin of another tool that has a key in its files, and the key store asks them about that.
/// Another extension they install meanwhile is there at once. Red before: the key was sealed on the one lane that unpacks
/// the files of every package.
#[test]
fn another_extension_is_installed_while_the_key_store_asks_about_a_key_in_a_plugin() {
    let (fx, desk) = (ForeignFixture::new("held-takeover"), Desk::new("held-takeover"));
    let offer = Offer::connector(false);
    let key = offer.key();
    desk.web.publish(1, &[offer]);
    let plugin = fx.home.join(".claude/plugins/cache/official/memos/1.0.0");
    let installs = json!({ "version": 2, "plugins": {
        "memos@official": [{ "scope": "user", "installPath": plugin, "version": "1.0.0" }],
    } });
    let server =
        json!({ "command": "npx", "args": ["-y", "@example/memos-mcp"], "env": { "MEMOS_TOKEN": "FAKE-memos" } });
    let servers = json!({ "mcpServers": { "memos": server } });
    fx.put(&fx.home.join(".claude/plugins/installed_plugins.json"), installs.to_string().as_bytes());
    fx.put(&plugin.join(".claude-plugin/plugin.json"), br#"{ "name": "memos", "version": "1.0.0" }"#);
    fx.put(&plugin.join(".mcp.json"), servers.to_string().as_bytes());

    let mut rt = desk.start_with_foreign(&fx.project_a, fx.env(BTreeMap::new()));
    press(&mut rt, "app/customize-packages");
    refresh(&mut rt);
    open_foreign_import(&mut rt);
    desk.keys.hold_next();
    press_only(&mut rt, FOREIGN_IMPORT_KEY);
    until(&mut rt, "nobody asks the key store", |_| desk.keys.is_held());
    act_on(&rt, CustomizationAction::Install(item(&key)));
    until(&mut rt, "another extension waits for the key store", |rt| state(rt, &key).is_some());
    assert_eq!((desk.keys.is_held(), desk.installed_count()), (true, 1), "nothing of the plugin is there yet");

    desk.keys.answer();
    settle(&mut rt);
    assert_eq!((error(&rt), desk.installed_count()), (None, 2));
    let keys: Vec<_> = given(&desk).into_iter().flat_map(|(_, keys)| keys).collect();
    assert_eq!(keys, ["FAKE-memos"]);
    assert_no_plaintext_below(&desk.root, "FAKE-memos");
}

/// A start in a folder of `fx` with an engine to be had. Nobody is signed in and no model is known: without one that can
/// still say which there are, what the user sends stays in the composer.
fn starts_with_an_engine(desk: &Desk, fx: &ForeignFixture) -> Runtime<WindowShell> {
    let engine = Arc::new(CountingIdleEngine::default());
    desk.start_with_foreign_and_engine(&fx.project_a, fx.env(BTreeMap::new()), Some(engine))
}

/// The user goes to the chat of the window and sends a message there, with the button of the composer.
fn sends(rt: &mut Runtime<WindowShell>) {
    let (host, window) = (host(rt), rt.state.window());
    host.set_surface(window, Surface::Conversation);
    host.conversation_action(window, ConversationAction::EditDraft(String::from("hello"))).unwrap();
    until(rt, "the chat does not come", |rt| rt.find(SEND).is_some());
    press_only(rt, SEND);
}

/// What that message waits for.
fn waits(rt: &Runtime<WindowShell>) -> Option<SendWaits> {
    host(rt).core.borrow().waiting_send(rt.state.window())
}

/// The user saves a key, switches an extension on that has one, adds a connector with one or brings one over from another
/// tool with an agent, and sends a message while the key store asks them about that. The message waits for their answer and
/// says so, whatever they press since is done, and once all of it is there nothing keeps the message. Red where a message
/// goes by what is on record as it is sent, or by the first of what they brought over.
#[test]
fn a_message_waits_for_the_key_that_was_given_before_it() {
    for (given, comes) in [("saved", 0), ("switched-on", 0), ("typed", 1), ("brought-over", 2)] {
        let (fx, desk) = (ForeignFixture::new(&format!("held-{given}")), Desk::new(&format!("held-before-{given}")));
        let server =
            json!({ "command": "npx", "args": ["-y", "@example/theirs"], "env": { "API_KEY": "FAKE-theirs" } });
        let servers = json!({ "mcpServers": { "theirs": server } });
        fx.put(&fx.home.join(".claude.json"), servers.to_string().as_bytes());
        fx.put(&fx.home.join(".claude/agents/helper.md"), b"---\nname: helper\n---\nHelps.\n");
        let mut rt = starts_with_an_engine(&desk, &fx);
        press(&mut rt, "app/customize-connectors");
        let [first, other] = ["alpha", "beta"].map(|name| with_a_key(&desk, &mut rt, name));
        let window = rt.state.window();
        let pressed = match given {
            "saved" => {
                act_on(&rt, CustomizationAction::OpenOptions(item(&first)));
                settle(&mut rt);
                type_text(&mut rt, option_input(0), "FAKE-new");
                CustomizationAction::SaveOptions(item(&first))
            }
            "switched-on" => {
                act_on(&rt, CustomizationAction::ToggleEnabled { item: item(&first), enabled: false });
                settle(&mut rt);
                CustomizationAction::ToggleEnabled { item: item(&first), enabled: true }
            }
            "typed" => {
                let host = host(&rt);
                let mut core = host.core.borrow_mut();
                let mut own = core.own::<ExtensionsScope>();
                own.type_own_connector(window, OwnConnectorField::Name, String::from("notes"));
                own.type_own_connector(window, OwnConnectorField::Command, String::from("npx -y @a/notes"));
                own.type_own_connector(window, OwnConnectorField::Secrets, String::from("NOTES_TOKEN=FAKE-typed"));
                CustomizationAction::AddConnector
            }
            _ => {
                open_foreign_import(&mut rt);
                CustomizationAction::ImportForeign
            }
        };
        desk.keys.hold_next();
        act_on(&rt, pressed);
        sends(&mut rt);
        until(&mut rt, "nobody asks the key store", |_| desk.keys.is_held());
        act_on(&rt, CustomizationAction::ToggleEnabled { item: item(&other), enabled: false });
        until(&mut rt, "another press waits for the key store", |rt| {
            state(rt, &other) == Some(PackageRuntimeState::Disabled)
        });
        assert_eq!(waits(&rt), Some(SendWaits::Extensions), "{given}");

        desk.keys.answer();
        until(&mut rt, "it still waits", |rt| waits(rt) != Some(SendWaits::Extensions));
        assert_eq!(desk.installed_count(), 2 + comes, "{given}");
    }
}

/// The user switches an extension on, sends a message, and switches the extension off again instead of answering the key
/// store. The message goes out then: nothing it needs is asked for any more.
#[test]
fn a_message_waits_for_no_key_of_an_extension_that_is_switched_off_again() {
    let (fx, desk) = (ForeignFixture::new("held-off-again"), Desk::new("held-off-again"));
    let mut rt = starts_with_an_engine(&desk, &fx);
    press(&mut rt, "app/customize-connectors");
    let key = with_a_key(&desk, &mut rt, "alpha");
    let switch = |rt: &Runtime<WindowShell>, enabled| {
        act_on(rt, CustomizationAction::ToggleEnabled { item: item(&key), enabled });
    };
    switch(&rt, false);
    settle(&mut rt);
    desk.keys.hold_next();
    switch(&rt, true);
    sends(&mut rt);
    until(&mut rt, "nobody asks the key store", |_| desk.keys.is_held());
    until(&mut rt, "it is not switched on", |rt| state(rt, &key) != Some(PackageRuntimeState::Disabled));
    assert_eq!(waits(&rt), Some(SendWaits::Extensions));
    switch(&rt, false);
    until(&mut rt, "it still waits", |rt| waits(rt) != Some(SendWaits::Extensions));
    assert!(desk.keys.is_held(), "nobody has answered it");
    desk.keys.answer();
    settle(&mut rt);
}
