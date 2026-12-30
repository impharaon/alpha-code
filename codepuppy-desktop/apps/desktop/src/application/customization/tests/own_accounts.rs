//! The account of the user with the service of a connector they added to the configuration themselves: on its row, in the
//! title bar and in a chat. Whoever signs in is the [`SignIns`] of these cases, and what the engine keeps of it says the
//! [`Launcher`].

use codepuppy_extensions::start::Obstacle;
use feature_customization::sign_in::SIGN_IN;

use super::*;

const CANCEL: &str = "customization/sign-in:cancel";

fn row() -> String {
    written_key(&Written::Connector(String::from("docs")))
}

fn sign_in() -> String {
    format!("{}:authorize", row())
}

/// How the engine lists the connector from now on, and whether it keeps a sign-in for it.
fn is_by_now(desk: &Desk, works: Works, is_signed_in: bool) {
    desk.launcher.lists.lock().unwrap().insert("docs", works);
    let mut kept = desk.launcher.signed_in.lock().unwrap();
    kept.clear();
    kept.extend(is_signed_in.then_some("docs"));
}

/// An engine runs whose service of that connector asks the user to sign in.
fn asks_for_it(desk: &Desk, rt: &mut Runtime<WindowShell>) {
    if desk.launcher.present().is_none() {
        desk.launcher.is_replaced();
    }
    is_by_now(desk, Works::NeedsSignIn, false);
    host(rt).core.borrow_mut().connectors_changed();
    settle(rt);
    settle(rt);
}

/// Presses `key` where the engine is asked afterwards how the connector is.
fn press_and_hear(rt: &mut Runtime<WindowShell>, key: &str) {
    press(rt, key);
    settle(rt);
}

/// The words in the menu of the row.
fn offers(rt: &Runtime<WindowShell>) -> Vec<String> {
    let page = page(rt);
    let menu = page.component::<Menu>(&format!("{}:menu", row())).expect("the menu of the row");
    let words = |entry: &MenuEntry| match entry {
        MenuEntry::Item(item) => Some(told(&item.label)),
        _ => None,
    };
    menu.entries.iter().filter_map(words).collect()
}

/// Chooses `message` there, and waits for nothing that comes of it.
fn chooses(rt: &mut Runtime<WindowShell>, message: Message) {
    let at = offers(rt).iter().position(|word| *word == message.key()).expect("it is in the menu");
    let menu = format!("{}:menu", row());
    press_only(rt, &menu);
    press_only(rt, &menu_item_key(&menu, at));
}

fn waits_for_the_browser(rt: &mut Runtime<WindowShell>) {
    until(rt, "the browser has no page", |rt| rt.find(NOT_BACK).is_some());
}

/// Its service asks for the user as that of an extension does, and they answer in the same dialog. Where they are signed
/// in they see to the account in the menu of the row. What they wrote stays as it is.
#[test]
fn the_user_signs_in_to_a_connector_of_their_own_on_its_row_and_sees_to_the_account_there() {
    let desk = Desk::new("own-account");
    configures(&desk, CONFIGURATION);
    let mut rt = desk.start();
    press(&mut rt, "app/customize-connectors");
    asks_for_it(&desk, &mut rt);
    let (asks, ready) = (
        |line: Option<Message>| Some((line.and_then(says), says(Message::CustomizationWordSignIn))),
        Some((says(Message::CustomizationWrittenReady), None)),
    );
    let [turn_on, remove] = [Message::CustomizationTurnOn, Message::CustomizationRemove].map(Message::key);
    let [change, leave] = [Message::ConnectorAccountChange, Message::AccountSignOut].map(Message::key);
    assert_eq!(card_says(&rt, &row()), asks(None));
    assert_eq!(offers(&rt), [turn_on, remove]);

    // Whoever gives it up is asked for it as before.
    desk.user.stays.store(true, Ordering::SeqCst);
    press_only(&mut rt, &sign_in());
    waits_for_the_browser(&mut rt);
    let title = dialog(&rt).unwrap().component::<Dialog>(SIGN_IN).map(|dialog| told(&dialog.title));
    assert_eq!(title.as_deref(), Some("连接 docs 账户"));
    press(&mut rt, CANCEL);
    assert_eq!((dialog(&rt), error(&rt), desk.user.heard()), (None, None, vec!["given up"]));
    assert_eq!(card_says(&rt, &row()), asks(None));

    desk.user.stays.store(false, Ordering::SeqCst);
    is_by_now(&desk, Works::Yes, true);
    press_and_hear(&mut rt, &sign_in());
    assert_eq!((dialog(&rt), error(&rt), card_says(&rt, &row())), (None, None, ready.clone()));
    assert_eq!(rt.find(&sign_in()), None, "nobody asks for it");
    assert_eq!(offers(&rt), [turn_on, change, leave, remove]);
    assert_eq!(desk.user.last.lock().unwrap().as_ref().unwrap().0, "docs");

    // Another account is wanted, and given up again: they have the one they had.
    desk.user.stays.store(true, Ordering::SeqCst);
    chooses(&mut rt, Message::ConnectorAccountChange);
    waits_for_the_browser(&mut rt);
    press(&mut rt, CANCEL);
    assert_eq!(desk.user.heard()[1..], ["anew", "given up"]);
    assert_eq!((card_says(&rt, &row()), offers(&rt).len()), (ready.clone(), 4));
    desk.user.stays.store(false, Ordering::SeqCst);

    // It is not the one any more that they pressed for, or nobody can be reached: they stay signed in, and the window says
    // which it is. Then its service does not confirm that they are out, which stands in the row until they are in again,
    // and then it does.
    let outs = [Err(AuthorizationFailure::Gone), Err(SignInFault::OutOfReach.into()), Ok(false), Ok(true)];
    desk.user.outs.lock().unwrap().extend(outs);
    for why in [Message::AppItemChanged, Message::ConnectorAccountNotLeft] {
        chooses(&mut rt, Message::AccountSignOut);
        settle(&mut rt);
        assert_eq!(failure(&rt), Some(why.key()));
        assert_eq!((card_says(&rt, &row()), offers(&rt).len()), (ready.clone(), 4));
    }
    for line in [Some(Message::ConnectorAccountUnconfirmed), None] {
        is_by_now(&desk, Works::NeedsSignIn, false);
        chooses(&mut rt, Message::AccountSignOut);
        settle(&mut rt);
        settle(&mut rt);
        assert_eq!((error(&rt), card_says(&rt, &row()), offers(&rt).len()), (None, asks(line), 2));
        is_by_now(&desk, Works::Yes, true);
        press_and_hear(&mut rt, &sign_in());
        assert_eq!((error(&rt), card_says(&rt, &row())), (None, ready.clone()));
    }

    // They change the account, and its service does not confirm that it took the old one back. That stays there while the
    // connector works, fails and works again, until they see to the account again.
    desk.user.is_unconfirmed.store(true, Ordering::SeqCst);
    chooses(&mut rt, Message::ConnectorAccountChange);
    settle(&mut rt);
    settle(&mut rt);
    for works in [Works::Yes, Works::Loading, Works::Failed(None), Works::Yes] {
        is_by_now(&desk, works, true);
        host(&rt).core.borrow_mut().connectors_changed();
        settle(&mut rt);
        let told = card_says(&rt, &row()).and_then(|(line, _)| line);
        assert_eq!((error(&rt), told), (None, says(Message::ConnectorAccountUnconfirmed)), "{works:?}");
    }
    desk.user.is_unconfirmed.store(false, Ordering::SeqCst);
    chooses(&mut rt, Message::ConnectorAccountChange);
    settle(&mut rt);
    settle(&mut rt);
    assert_eq!((error(&rt), card_says(&rt, &row())), (None, ready));
    assert_eq!(configured(&desk), CONFIGURATION);
}

/// The engine is asked who is signed in with everything else it says of a connector. Where that fails nobody knows more
/// than before: the account stays in the menu, and the engine is asked again a while later.
#[test]
fn the_account_stays_in_the_menu_where_the_engine_does_not_say_who_is_signed_in() {
    let desk = Desk::new("own-account-unsaid");
    configures(&desk, CONFIGURATION);
    let mut rt = desk.start();
    press(&mut rt, "app/customize-connectors");
    asks_for_it(&desk, &mut rt);
    let changes = |rt: &mut Runtime<WindowShell>| {
        host(rt).core.borrow_mut().connectors_changed();
        settle(rt);
        settle(rt);
    };
    is_by_now(&desk, Works::Yes, true);
    changes(&mut rt);
    let [change, leave] = [Message::ConnectorAccountChange, Message::AccountSignOut].map(Message::key);
    assert_eq!(offers(&rt)[1..3], [change, leave]);

    // Somebody signed out elsewhere, which the engine only says once it is asked again.
    desk.launcher.is_unsaid.store(true, Ordering::SeqCst);
    is_by_now(&desk, Works::Yes, false);
    changes(&mut rt);
    assert_eq!(offers(&rt)[1..3], [change, leave], "a question that failed is no answer");
    desk.launcher.is_unsaid.store(false, Ordering::SeqCst);
    settle(&mut rt);
    assert_eq!(offers(&rt).len(), 4, "nobody asks all the time");
    desk.clock.advance_millis(5_000);
    settle(&mut rt);
    settle(&mut rt);
    assert_eq!(offers(&rt).len(), 2);
}

/// A sign-in that waits is with the service that stood there as it began. Nothing comes of it once another one does.
#[test]
fn a_sign_in_to_a_connector_of_the_users_own_ends_once_that_is_written_otherwise() {
    let desk = Desk::new("own-account-moved");
    configures(&desk, CONFIGURATION);
    let mut rt = desk.start();
    press(&mut rt, "app/customize-connectors");
    asks_for_it(&desk, &mut rt);
    desk.user.stays.store(true, Ordering::SeqCst);
    press_only(&mut rt, &sign_in());
    waits_for_the_browser(&mut rt);

    configures(&desk, &CONFIGURATION.replace("https://docs.example/mcp", "https://elsewhere.example/mcp"));
    rt.window_focus(false);
    rt.window_focus(true);
    until(&mut rt, "it is still shown", |rt| dialog(rt).is_none());
    settle(&mut rt);
    assert_eq!((error(&rt), desk.user.heard()), (None, vec!["over"]));
}

/// Wherever they are, the title bar and the step of a chat that could not use the connector lead to its sign-in.
#[test]
fn the_title_bar_and_a_step_of_a_chat_lead_to_the_sign_in_of_a_connector_of_the_users_own() {
    let (desk, engine) = (Desk::new("own-account-from"), CountingIdleEngine::default());
    desk.has_a_folder();
    configures(&desk, CONFIGURATION);
    let mut rt = chat_of(&desk, &engine);
    asks_for_it(&desk, &mut rt);
    a_script_failed_at(&mut rt, &["another", "docs"]);
    desk.user.stays.store(true, Ordering::SeqCst);

    let steps = ending(&rt, ":steps").expect("the line of the steps");
    press(&mut rt, &steps);
    press(&mut rt, "conversation/item-tool:call_1");
    let of_the_step = ending(&rt, ":act").expect("the button that signs in");
    press_only(&mut rt, &of_the_step);
    waits_for_the_browser(&mut rt);
    press(&mut rt, CANCEL);
    assert_eq!((dialog(&rt), error(&rt), desk.user.heard()), (None, None, vec!["given up"]));
    assert!(rt.find("conversation/item-tool:call_1").is_some(), "the chat is still there");

    press(&mut rt, PROBLEMS_KEY);
    press_only(&mut rt, "app/problems-list/app/connector/docs-solve");
    waits_for_the_browser(&mut rt);
    press(&mut rt, CANCEL);
    assert_eq!((dialog(&rt), error(&rt), desk.user.heard()), (None, None, vec!["given up"; 2]));
    assert_eq!(desk.user.last.lock().unwrap().as_ref().unwrap().0, "docs");
    assert!(card_says(&rt, &row()).is_some(), "where they see to it further");
}

/// An extension brought a connector, and the user writes one of the same name while an engine runs it. Theirs has the name
/// from then on, and the extension's goes by the one an installation would give it, now and after the next start. So each
/// says how its own is, whichever of them does not work.
#[test]
fn a_connector_of_an_extension_gives_its_name_to_one_the_user_writes_and_both_say_how_they_are() {
    let desk = Desk::new("gives-its-name");
    let mut rt = desk.start();
    press(&mut rt, "app/customize-connectors");
    let servers = json!({ "mcpServers": { "docs": { "type": "http", "url": "https://docs.example/mcp" } } });
    let plugin = convert("/home/me/one.json", LocalFile::Servers(servers)).unwrap();
    let id = PackageId::new(plugin.definition["id"].as_str().unwrap()).unwrap();
    let key = PackageKey { id, scope: InstallScope::Global };
    install_for(&rt, LedgerScope::Global, plugin);
    desk.launcher.is_replaced();
    is_by_now(&desk, Works::Yes, false);
    let on = || -> Vec<String> { desk.launcher.on.lock().unwrap().iter().map(|(name, _)| name.clone()).collect() };
    let (works, fails) = (Some(PackageRuntimeState::Works), Some(PackageRuntimeState::Failed));
    until(&mut rt, "the extension's does not work", |rt| state(rt, &key) == works);
    assert_eq!(on(), ["docs"]);

    // It did not come up once, which stays the last start under that name: theirs is not started here.
    let stopped = StartState::Stopped(Obstacle::NotDownloaded(String::from("connect ETIMEDOUT")));
    desk.launcher.tells("/work", "docs", "of the extension's", stopped);
    desk.launcher.turned.lock().unwrap().clear();
    configures(&desk, CONFIGURATION);
    rt.window_focus(false);
    rt.window_focus(true);
    settle(&mut rt);
    settle(&mut rt);
    // What the engine says of the name from here on it says of theirs.
    is_by_now(&desk, Works::Failed(None), false);
    host(&rt).core.borrow_mut().connectors_changed();
    let ready = Some((says(Message::CustomizationWrittenReady), None));
    let failed = Some((None, says(Message::CustomizationConnectorFailed)));
    settle(&mut rt);
    settle(&mut rt);
    // Nobody has seen the extension's work under its other name yet.
    let is_on = Some(PackageRuntimeState::Active);
    assert_eq!((card_says(&rt, &row()), state(&rt, &key)), (failed.clone(), is_on), "that is about theirs alone");
    let [name] = &on()[..] else { panic!("one of an extension is on: {:?}", on()) };
    let letters = name.strip_prefix("docs-").expect("it has letters behind its name");
    assert!(letters.len() == 10 && letters.chars().all(|letter| letter.is_ascii_hexdigit()), "{name}");
    let mut turned = desk.launcher.turned.lock().unwrap().clone();
    turned.sort();
    assert_eq!(turned, [(String::from("docs"), false), (name.clone(), true)]);

    let own: &'static str = name.clone().leak();
    for (theirs, extensions, expected) in [
        (Works::Yes, Works::Failed(None), (ready.clone(), fails)),
        (Works::Failed(None), Works::Yes, (failed, works)),
        (Works::Yes, Works::Yes, (ready, works)),
    ] {
        desk.launcher.lists.lock().unwrap().extend([("docs", theirs), (own, extensions)]);
        host(&rt).core.borrow_mut().connectors_changed();
        settle(&mut rt);
        settle(&mut rt);
        assert_eq!((card_says(&rt, &row()), state(&rt, &key)), expected, "{theirs:?} {extensions:?}");
    }
    assert_eq!((error(&rt), configured(&desk).as_str()), (None, CONFIGURATION));

    // A start tells nobody of what is on: an engine hears of it as it opens a folder, and then by the same name.
    drop(rt);
    desk.launcher.on.lock().unwrap().clear();
    let rt = desk.start();
    let extensions = Arc::clone(&host(&rt).core.borrow().extensions.host);
    ExtensionsHost::run_in(&extensions, &[CanonicalDirectory::new("/work").unwrap()]);
    assert_eq!(on(), [own]);
}
