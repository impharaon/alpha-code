//! The user writes a connector under the name one of an extension goes by ([`codepuppy_extensions::giving_way`]).
//! Theirs has it at once and the extension's goes by another, whatever fails on the way: the ledger, the list the
//! engines read, the engine that runs and the page tell of one and the same, and what is left the next look does
//! without the user.

use std::sync::mpsc::channel;

use codepuppy_contracts::ports::SequentialIdMint;
use codepuppy_engine::EngineReadError;
use codepuppy_extensions::giving_way::Renamed;
use codepuppy_extensions::start::Obstacle;
use codepuppy_platform::{BrowserError, BrowserOpener, HttpUrl};

use super::*;
use crate::application::MayRead;
use crate::composition::connectors::EngineConnectors;
use crate::composition::engine::{EngineSite, LazyEngine};
use crate::runtime::RuntimeDiagnostics;
use crate::runtime::resource_registry::DataRootKey;

/// The user has an extension whose connector `name` works in the engine that runs.
fn brings(desk: &Desk, rt: &mut Runtime<WindowShell>, name: &'static str) -> PackageKey {
    let url = format!("https://{name}.example/mcp");
    let servers = json!({ "mcpServers": { (name): { "type": "http", "url": url } } });
    let plugin = convert(&format!("/home/me/{name}.json"), LocalFile::Servers(servers)).unwrap();
    let id = PackageId::new(plugin.definition["id"].as_str().unwrap()).unwrap();
    let key = PackageKey { id, scope: InstallScope::Global };
    install_for(rt, LedgerScope::Global, plugin);
    if desk.launcher.present().is_none() {
        desk.launcher.is_replaced();
    }
    says_that(desk, rt, name, Works::Yes);
    until(rt, "the extension's does not work", |rt| state(rt, &key) == Some(PackageRuntimeState::Works));
    key
}

/// The engine lists what goes by `name` like this from now on, and is asked for it.
fn says_that(desk: &Desk, rt: &mut Runtime<WindowShell>, name: &'static str, works: Works) {
    desk.launcher.lists.lock().unwrap().insert(name, works);
    host(rt).core.borrow_mut().connectors_changed();
    settle(rt);
    settle(rt);
}

/// The configuration has connectors of the user by these `names`.
fn wrote(desk: &Desk, names: &[&str]) {
    let own = |name: &&str| {
        let url = format!("https://own.example/{name}");
        ((*name).to_owned(), json!({ "type": "remote", "url": url }))
    };
    let servers: serde_json::Map<String, Value> = names.iter().map(own).collect();
    configures(desk, &json!({ "mcp": { "servers": servers } }).to_string());
}

/// The user comes back to the window, which reads the configuration.
fn comes_back(rt: &mut Runtime<WindowShell>) {
    rt.window_focus(false);
    rt.window_focus(true);
    settle(rt);
    settle(rt);
}

/// Nobody does anything, and one second goes by after the other until it is so.
fn comes_by_itself(desk: &Desk, rt: &mut Runtime<WindowShell>, what: &str, is_so: impl Fn() -> bool) {
    until(rt, what, |_| {
        desk.clock.advance_millis(1_000);
        is_so()
    });
}

/// The ledger refuses this write from now on, or takes everything again.
fn refuses(desk: &Desk, write: Option<&str>) {
    let ledger = desk.compose().layout.path(LayoutKey::PackagesDb).to_string_lossy().into_owned();
    let change = write.map_or_else(
        || String::from("DROP TRIGGER refuses;"),
        |write| format!("CREATE TRIGGER refuses BEFORE {write} BEGIN SELECT RAISE(ABORT, 'no'); END;"),
    );
    let change = format!("{change} SELECT 'done';");
    let done = run_tool("/usr/bin/sqlite3", &["-cmd", ".timeout 5000", &ledger, &change], &desk.root);
    assert_eq!(done.trim(), "done", "{change}");
}

type Names = BTreeSet<String>;

fn names<const N: usize>(names: [&str; N]) -> Names {
    names.map(String::from).into()
}

/// What the ledger calls the connectors of `extensions`.
fn in_the_ledger(desk: &Desk, extensions: &[PackageKey]) -> Names {
    let rows = desk.ledger().installed_packages().unwrap();
    rows.iter().filter(|row| extensions.contains(&row.key)).flat_map(|row| row.connectors()).collect()
}

/// The connectors of extensions that are on as the engine was told last.
fn in_the_engine(desk: &Desk) -> Names {
    desk.launcher.on.lock().unwrap().iter().map(|(name, _)| name.clone()).collect()
}

/// What the ledger, the list the engines read and the engine that runs call them.
fn called(desk: &Desk, extensions: &[PackageKey]) -> [Names; 3] {
    let listed = extensions.iter().filter_map(|key| desk.published_package(key)).flat_map(|package| {
        let entries = package["entries"].as_array().unwrap().iter();
        entries.filter_map(|entry| entry["hostName"].as_str().map(str::to_owned)).collect::<Vec<_>>()
    });
    [in_the_ledger(desk, extensions), listed.collect(), in_the_engine(desk)]
}

/// Nobody does anything, and all of them call the connector of `extension` by the one name this returns, which has
/// letters behind `own`.
fn is_called_otherwise(desk: &Desk, rt: &mut Runtime<WindowShell>, extension: &PackageKey, own: &str) -> String {
    let extension = std::slice::from_ref(extension);
    until(rt, "they do not tell of one and the same", |_| {
        let [ledger, list, engine] = called(desk, extension);
        ledger == list && ledger == engine
    });
    let [name] = &in_the_ledger(desk, extension).into_iter().collect::<Vec<_>>()[..] else {
        panic!("it has one connector")
    };
    let letters = name.strip_prefix(own).and_then(|letters| letters.strip_prefix('-'));
    assert_eq!(letters.map(str::len), Some(10), "{name}");
    name.clone()
}

/// Theirs is theirs though the ledger refuses the other name: the extension's is not on then, and nobody takes what the
/// engine says of theirs for it, signs in to theirs in its place or takes a start of theirs for one of its own. Once
/// the ledger takes the name it is on, and the user did nothing for that.
#[test]
fn a_name_the_ledger_refuses_is_given_as_soon_as_it_takes_it() {
    for (at, write) in
        ["UPDATE OF name ON components", "UPDATE OF updated_at ON packages", "INSERT ON tx_log"].into_iter().enumerate()
    {
        let desk = Desk::new(&format!("name-refused-{at}"));
        let mut rt = desk.start();
        let key = brings(&desk, &mut rt, "docs");
        assert_eq!(called(&desk, std::slice::from_ref(&key)), [names(["docs"]), names(["docs"]), names(["docs"])]);
        desk.launcher.turned.lock().unwrap().clear();

        refuses(&desk, Some(write));
        wrote(&desk, &["docs"]);
        comes_back(&mut rt);
        let stopped = StartState::Stopped(Obstacle::NotDownloaded(String::from("connect ETIMEDOUT")));
        let theirs = desk.launcher.tells("/work", "docs", "theirs", stopped);
        comes_back(&mut rt);
        says_that(&desk, &mut rt, "docs", Works::Yes);
        assert_eq!(state(&rt, &key), Some(PackageRuntimeState::PendingReload), "{write}");
        assert_eq!(called(&desk, std::slice::from_ref(&key)), [names(["docs"]), names(["docs"]), names([])]);
        assert_eq!(*desk.launcher.turned.lock().unwrap(), [(String::from("docs"), false)]);
        let of_theirs = host(&rt).core.borrow().extensions.view.written["docs"].stopped(&theirs).is_some();
        assert!(of_theirs, "it is no start of the extension's");
        let to = SignInTo::Package(key.clone(), None);
        let asked = |host: &mut ExtensionsHost, _: &dyn ClockPort| host.authorization(&to, true).err();
        let why = host(&rt).core.borrow_mut().extensions_inline(asked);
        assert!(matches!(why, Some(CustomizationError::Ledger(_))), "{why:?}");
        assert_eq!(error(&rt), None, "nobody pressed for it");

        refuses(&desk, None);
        comes_by_itself(&desk, &mut rt, "it is not on again", || !in_the_engine(&desk).is_empty());
        let name: &'static str = is_called_otherwise(&desk, &mut rt, &key, "docs").leak();
        assert_eq!(state(&rt, &key), Some(PackageRuntimeState::Active), "nobody has seen it work yet");
        says_that(&desk, &mut rt, name, Works::Yes);
        assert_eq!(state(&rt, &key), Some(PackageRuntimeState::Works));
        comes_back(&mut rt);
        assert_eq!(called(&desk, std::slice::from_ref(&key)), [names([name]), names([name]), names([name])]);
        assert_eq!(state(&rt, &key), Some(PackageRuntimeState::Works), "the same file once more changes nothing");
    }
}

/// They take theirs out of the file again before the ledger took the other name: the extension's is on under its own,
/// which it keeps then.
#[test]
fn a_name_the_user_gives_back_meanwhile_is_the_extensions_again() {
    let desk = Desk::new("name-given-back");
    let mut rt = desk.start();
    let key = brings(&desk, &mut rt, "docs");
    desk.launcher.turned.lock().unwrap().clear();
    refuses(&desk, Some("UPDATE OF name ON components"));
    wrote(&desk, &["docs"]);
    comes_back(&mut rt);
    until(&mut rt, "it is still on", |_| in_the_engine(&desk).is_empty());
    wrote(&desk, &[]);
    comes_back(&mut rt);
    until(&mut rt, "it is not on again", |_| !in_the_engine(&desk).is_empty());
    assert_eq!(*desk.launcher.turned.lock().unwrap(), [false, true].map(|is_on| (String::from("docs"), is_on)));

    refuses(&desk, None);
    desk.clock.advance_millis(1_000);
    says_that(&desk, &mut rt, "docs", Works::Yes);
    assert_eq!(called(&desk, std::slice::from_ref(&key)), [names(["docs"]), names(["docs"]), names(["docs"])]);
    assert_eq!((error(&rt), state(&rt, &key)), (None, Some(PackageRuntimeState::Works)));
}

/// What the ledger would take of one extension it does not keep while it refuses what it has to take of the other.
#[test]
fn the_connectors_of_two_extensions_give_way_together_or_none_does() {
    for refused in ["docs", "notes"] {
        let desk = Desk::new(&format!("two-names-{refused}"));
        let mut rt = desk.start();
        let keys = ["docs", "notes"].map(|name| brings(&desk, &mut rt, name));
        refuses(&desk, Some(&format!("UPDATE OF name ON components WHEN new.name LIKE '{refused}-%'")));
        wrote(&desk, &["docs", "notes"]);
        comes_back(&mut rt);
        let own = names(["docs", "notes"]);
        assert_eq!(called(&desk, &keys), [own.clone(), own.clone(), names([])], "{refused}");

        refuses(&desk, None);
        comes_by_itself(&desk, &mut rt, "they are not on again", || in_the_engine(&desk).len() == 2);
        let [ledger, list, engine] = called(&desk, &keys);
        assert!(ledger == list && ledger == engine && ledger.is_disjoint(&own), "{ledger:?} {list:?} {engine:?}");
    }
}

/// The ledger has the other name, and the list cannot be written, as on a full disk. The engine is told of the name all
/// the same. The list says it as soon as it can be written, also where the application has ended meanwhile.
#[test]
fn the_list_that_could_not_be_written_says_the_name_as_soon_as_it_can() {
    for is_another_run in [false, true] {
        let desk = Desk::new(if is_another_run { "list-owed-after-start" } else { "list-owed" });
        let mut rt = desk.start();
        let key = brings(&desk, &mut rt, "docs");
        let list = hold_the_list(&desk);
        wrote(&desk, &["docs"]);
        comes_back(&mut rt);
        if is_another_run {
            drop(rt);
            desk.launcher.on.lock().unwrap().clear();
            rt = desk.start();
            let extensions = Arc::clone(&host(&rt).core.borrow().extensions.host);
            ExtensionsHost::run_in(&extensions, &[CanonicalDirectory::new("/work").unwrap()]);
        }
        let ledger = in_the_ledger(&desk, std::slice::from_ref(&key));
        assert!(ledger == in_the_engine(&desk) && ledger != names(["docs"]), "{ledger:?}");

        codepuppy_platform::own_files::remove_folder(&list).unwrap();
        comes_by_itself(&desk, &mut rt, "nobody writes the list", || list.is_file());
        assert_eq!(names([&is_called_otherwise(&desk, &mut rt, &key, "docs")]), ledger);
    }
}

/// The engine cannot be told of the other name for a while. What it said of the connector it said of the one that is
/// the user's now, so the page does not say that the extension's works, and the engine is told again.
#[test]
fn what_worked_under_the_name_before_is_not_said_to_work_until_the_engine_has_the_other() {
    let desk = Desk::new("name-untold");
    let mut rt = desk.start();
    let key = brings(&desk, &mut rt, "docs");
    desk.launcher.is_deaf.store(true, Ordering::SeqCst);
    wrote(&desk, &["docs"]);
    comes_back(&mut rt);
    says_that(&desk, &mut rt, "docs", Works::Yes);
    assert_eq!(state(&rt, &key), Some(PackageRuntimeState::Active));
    let ledger = in_the_ledger(&desk, std::slice::from_ref(&key));
    assert!(ledger != names(["docs"]) && in_the_engine(&desk) == names(["docs"]), "{ledger:?}");

    desk.launcher.is_deaf.store(false, Ordering::SeqCst);
    comes_by_itself(&desk, &mut rt, "it is not told again", || in_the_engine(&desk) == ledger);
    let name: &'static str = is_called_otherwise(&desk, &mut rt, &key, "docs").leak();
    says_that(&desk, &mut rt, name, Works::Yes);
    assert_eq!(state(&rt, &key), Some(PackageRuntimeState::Works));
}

/// An engine keeps what the user signed in with under the name of the connector, which is theirs now. So the page asks
/// for a new sign-in at once, and one that waits for them under that name ends. The next one counts.
#[test]
fn a_connector_that_gives_way_asks_for_one_new_sign_in() {
    let waits = Some(PackageRuntimeState::NeedsAuth(ConnectorWait::SignIn));
    for is_under_way in [false, true] {
        let desk = Desk::new(if is_under_way { "name-under-sign-in" } else { "name-signed-in" });
        let offer = Offer::connector(false);
        desk.web.publish(1, std::slice::from_ref(&offer));
        let (mut rt, key) = (desk.start(), offer.key());
        install_connector(&mut rt);
        desk.user.stays.store(is_under_way, Ordering::SeqCst);
        press_only(&mut rt, "customization/detail:authorize");
        if is_under_way {
            until(&mut rt, "the browser has no page", |rt| rt.find(NOT_BACK).is_some());
        } else {
            settle(&mut rt);
            assert_eq!(accounts(&desk), [ConnectionState::Ready]);
        }

        wrote(&desk, &["supabase"]);
        rt.window_focus(false);
        rt.window_focus(true);
        until(&mut rt, "nobody asks for a new one", |rt| dialog(rt).is_none() && state(rt, &key) == waits);
        settle(&mut rt);
        let (ended, left): (&[&str], &[_]) =
            if is_under_way { (&["over"], &[]) } else { (&[], &[ConnectionState::Disconnected]) };
        assert_eq!((error(&rt), &desk.user.heard()[..], &accounts(&desk)[..]), (None, ended, left));

        desk.user.stays.store(false, Ordering::SeqCst);
        press(&mut rt, "customization/detail:authorize");
        settle(&mut rt);
        assert_eq!((error(&rt), accounts(&desk)), (None, vec![ConnectionState::Ready]));
        assert_eq!(state(&rt, &key), Some(PackageRuntimeState::Active));
        is_called_otherwise(&desk, &mut rt, &key, "supabase");
    }
}

/// The connectors of an engine as the application tells it of them, for `desk` to go by whose a name is. No engine runs.
fn connectors_of(desk: &Desk) -> Arc<EngineConnectors> {
    struct NoBrowser;
    impl BrowserOpener for NoBrowser {
        fn open(&self, _: &HttpUrl) -> Result<(), BrowserError> {
            Err(BrowserError::Unavailable)
        }
    }
    let data_root = DataRootKey::of_path(&desk.root);
    let site = EngineSite { channel: BuildChannel::Dev, data_root, account_epoch: ACCOUNT, generation: GENERATION };
    let (clock, ids) = (Arc::<ManualClock>::clone(&desk.clock), Arc::new(SequentialIdMint::default()));
    let diagnostics = Arc::new(RuntimeDiagnostics::default());
    let engine = LazyEngine::new(Arc::new(CountingIdleEngine::default()), site, clock, ids, diagnostics);
    let connectors = Arc::new(EngineConnectors::new(Arc::new(engine), Arc::new(NoBrowser), None));
    assert!(desk.launcher.names.set(EngineConnectorLauncher(Arc::clone(&connectors))).is_ok());
    connectors
}

/// The service does not answer as the engine signs the user out of the extension's, and meanwhile they write one of its
/// name. Nobody waits for that: another press is answered, and what they wrote beside it is on. Until it is over the page
/// and the ledger say what is so, and the engine hears of nothing they wrote, which would end theirs with it. Then the name
/// changes hands at once: the clock stands still, so nobody comes by to look.
#[test]
fn a_sign_out_that_hangs_holds_up_nobody_but_the_one_who_is_to_have_the_name() {
    let desk = Desk::new("name-in-use");
    let connectors = connectors_of(&desk);
    let offer = Offer::connector(false);
    desk.web.publish(1, std::slice::from_ref(&offer));
    let (mut rt, key) = (desk.start(), offer.key());
    install_connector(&mut rt);
    press(&mut rt, "customization/detail:authorize");
    settle(&mut rt);
    let other = brings(&desk, &mut rt, "notes");
    assert_eq!(accounts(&desk), [ConnectionState::Ready]);

    let (begins, begun) = channel();
    let (goes_on, hangs) = channel::<()>();
    *desk.user.goes_out.lock().unwrap() = Some(Box::new(move |request, is_still| {
        let is_out = connectors.leave(request, is_still, || {
            begins.send(()).unwrap();
            hangs.recv_timeout(PATIENCE).ok();
            Ok::<_, EngineReadError>(true)
        });
        is_out.map_err(|_| AuthorizationFailure::Gone)
    }));
    let item = |key: &PackageKey| ItemRef { id: key.id.clone(), scope: InstallScope::Global };
    let presses = |rt: &Runtime<WindowShell>, action| host(rt).customization_action(rt.state.window(), action).unwrap();
    let part = {
        let core = Rc::clone(&host(&rt).core);
        let core = core.borrow();
        core.extensions.view.package(&key.id, &key.scope).unwrap().connectors[0].entry_id.clone()
    };
    presses(&rt, CustomizationAction::SignOutConnector(AccountOf::Package { item: item(&key), part: Some(part) }));
    until(&mut rt, "nobody signs the user out", |_| begun.try_recv().is_ok());

    let stood = state(&rt, &key);
    desk.launcher.is_configured_anew.store(true, Ordering::SeqCst);
    wrote(&desk, &["supabase", "search"]);
    rt.window_focus(false);
    rt.window_focus(true);
    until(&mut rt, "nobody reads what they wrote", |rt| {
        let host = host(rt);
        let core = host.core.borrow();
        core.settings.written().entries().connectors.iter().any(|own| own.name == "search")
    });
    presses(&rt, CustomizationAction::ToggleEnabled { item: item(&other), enabled: false });
    until(&mut rt, "another press waits for it", |rt| state(rt, &other) == Some(PackageRuntimeState::Disabled));
    let theirs = |rt: &Runtime<WindowShell>| {
        let host = host(rt);
        let core = host.core.borrow();
        let works = |name: &str| core.extensions.view.written.get(name).map(|state| state.in_folder(None).0);
        ["supabase", "search"].map(works)
    };
    until(&mut rt, "what they wrote beside it waits as well", |rt| theirs(rt)[1].is_some());
    assert_eq!((theirs(&rt), state(&rt, &key)), ([Some(Works::Loading); 2], stood));
    assert_eq!(in_the_ledger(&desk, std::slice::from_ref(&key)), names(["supabase"]));
    assert!(desk.launcher.is_configured_anew.load(Ordering::SeqCst), "the engine is told of it");
    assert!(!may_start_with_it(&rt), "one that starts now would have two of that name");

    goes_on.send(()).unwrap();
    until(&mut rt, "it keeps the name", |_| in_the_ledger(&desk, std::slice::from_ref(&key)) != names(["supabase"]));
    settle(&mut rt);
    let waits = Some(PackageRuntimeState::NeedsAuth(ConnectorWait::SignIn));
    assert_eq!((error(&rt), state(&rt, &key)), (None, waits));
    assert_eq!(accounts(&desk), [ConnectionState::Disconnected]);
    assert!(!desk.launcher.is_configured_anew.load(Ordering::SeqCst), "the engine has what they wrote");
    assert!(may_start_with_it(&rt));
}

/// The user signs out of an extension, removes it before an engine heard of that, and installs another one again whose
/// connector gets the name. They signed in to that long ago, and nobody asked them anew: it stays signed in, and they hear
/// that what they signed out of is not there any more. Red before: the engine was told to sign out of the name.
#[test]
fn a_late_sign_out_leaves_the_one_that_has_the_name_by_then_signed_in() {
    let desk = Desk::new("name-of-another");
    let connectors = connectors_of(&desk);
    let first = Offer::connector(false);
    let [other, third] = ["other", "third"].map(|name| {
        let mut offer = first.clone();
        (offer.definition["id"], offer.definition["name"]) = (json!(format!("package:{name}")), json!(name));
        offer
    });
    let [key, other_key, third_key] = [first.key(), other.key(), third.key()];
    desk.web.publish(1, &[first, other, third]);
    let mut rt = desk.start();
    let item = |key: &PackageKey| ItemRef { id: key.id.clone(), scope: InstallScope::Global };
    let act = |rt: &Runtime<WindowShell>, action| host(rt).customization_action(rt.state.window(), action).unwrap();
    let part = |rt: &Runtime<WindowShell>, key: &PackageKey| {
        let host = host(rt);
        let core = host.core.borrow();
        core.extensions.view.package(&key.id, &key.scope).unwrap().connectors[0].entry_id.clone()
    };
    press(&mut rt, "app/customize-packages");
    refresh(&mut rt);
    for key in [&other_key, &key] {
        act(&rt, CustomizationAction::Install(item(key)));
        settle(&mut rt);
        let account = AccountOf::Package { item: item(key), part: Some(part(&rt, key)) };
        act(&rt, CustomizationAction::AuthorizeConnector(account));
        settle(&mut rt);
        assert_eq!((error(&rt), state(&rt, key)), (None, Some(PackageRuntimeState::Active)));
        if *key == other_key {
            act(&rt, CustomizationAction::Uninstall(item(key)));
            settle(&mut rt);
        }
    }

    let (begins, begun) = channel();
    let (goes_on, waits) = channel::<()>();
    let is_told = Arc::new(AtomicBool::new(false));
    *desk.user.goes_out.lock().unwrap() = Some({
        let is_told = Arc::clone(&is_told);
        Box::new(move |request, is_still| {
            begins.send(()).unwrap();
            waits.recv_timeout(PATIENCE).ok();
            let is_out = connectors.leave(request, is_still, || {
                is_told.store(true, Ordering::SeqCst);
                Ok::<_, EngineReadError>(true)
            });
            is_out.map_err(|_| AuthorizationFailure::Gone)
        })
    });
    // The files of a third one are on their way as they sign out, so that goes on beside the installs and not before them.
    let comes = host(&rt).core.borrow_mut().hold_lane(LaneName::ExtensionIo);
    act(&rt, CustomizationAction::Install(item(&third_key)));
    until(&mut rt, "nobody fetches its files", |rt| host(rt).core.borrow().extensions.fetching == 1);
    let account = AccountOf::Package { item: item(&key), part: Some(part(&rt, &key)) };
    act(&rt, CustomizationAction::SignOutConnector(account));
    until(&mut rt, "nobody signs the user out", |_| begun.try_recv().is_ok());
    comes.send(()).unwrap();
    until(&mut rt, "the third one does not come", |rt| state(rt, &third_key).is_some());
    act(&rt, CustomizationAction::Uninstall(item(&key)));
    until(&mut rt, "it is not removed", |rt| state(rt, &key).is_none());
    act(&rt, CustomizationAction::Install(item(&other_key)));
    until(&mut rt, "the other one does not come", |rt| state(rt, &other_key) == Some(PackageRuntimeState::Active));

    goes_on.send(()).unwrap();
    until(&mut rt, "nobody hears of it", |rt| error(rt).is_some());
    settle(&mut rt);
    assert_eq!(error(&rt), Some(CustomizationError::from(AuthorizationFailure::Gone).into()));
    assert!(!is_told.load(Ordering::SeqCst), "the engine was told to sign out of its name");
    assert_eq!(state(&rt, &other_key), Some(PackageRuntimeState::Active));
}

/// Whether an engine that starts now may read what the user wrote.
fn may_start_with_it(rt: &Runtime<WindowShell>) -> bool {
    let answers = host(rt).sidecar_answers();
    answers.settle_names(&answers.admit().unwrap()) != MayRead::WhatOthersHave
}

/// The user is still in the program they wrote a connector with, under the name of the extension's, and an engine starts:
/// the window has read nothing of that yet. Once the engine reads it, the list of the packages it reads beside it has the
/// other name already, and the engine that runs is asked to load what they wrote. The page follows by itself.
#[test]
fn an_engine_that_starts_finds_it_settled_whose_the_names_are_that_the_user_wrote() {
    let desk = Desk::new("name-at-a-start");
    let mut rt = desk.start();
    let key = brings(&desk, &mut rt, "docs");
    let extension = std::slice::from_ref(&key);
    assert!(may_start_with_it(&rt));
    assert_eq!(called(&desk, extension), [names(["docs"]), names(["docs"]), names(["docs"])], "nobody wrote anything");

    desk.launcher.is_configured_anew.store(true, Ordering::SeqCst);
    wrote(&desk, &["docs"]);
    assert!(may_start_with_it(&rt));
    let [ledger, list, _] = called(&desk, extension);
    assert!(ledger == list && !ledger.contains("docs"), "{ledger:?} {list:?}");
    assert!(!desk.launcher.is_configured_anew.load(Ordering::SeqCst), "the engine that runs is handed it");
    assert_eq!(names([&is_called_otherwise(&desk, &mut rt, &key, "docs")]), ledger);
    assert_eq!(error(&rt), None);
}

/// The user signs in to the connector `part` of `key`, past the page.
fn signs_in(rt: &Runtime<WindowShell>, key: &PackageKey, part: &str) {
    let to = SignInTo::Package(key.clone(), Some(part.to_owned()));
    let signs_in = |host: &mut ExtensionsHost, clock: &dyn ClockPort| {
        let signed_in = host.authorization(&to, true).unwrap().run(&SignInCourse::default()).unwrap();
        host.record_account(signed_in, clock.now_utc())
    };
    host(rt).core.borrow_mut().extensions_inline(signs_in).unwrap();
}

/// The ledger does not take the other name, and the user updates the extension before it does. The update calls the
/// connector otherwise as well, so nobody who looks later finds a name to give up: whoever is signed in under the one
/// before is out with that very change.
#[test]
fn an_update_that_gives_the_other_name_signs_the_user_out_as_well() {
    let desk = Desk::new("name-by-an-update");
    let offer = Offer::connector(false).of_others();
    desk.web.publish(1, std::slice::from_ref(&offer));
    let (mut rt, key) = (desk.start(), offer.key());
    install_connector(&mut rt);
    press(&mut rt, "customization/detail:authorize");
    settle(&mut rt);
    let stands = || (in_the_ledger(&desk, std::slice::from_ref(&key)), accounts(&desk));
    refuses(&desk, Some("UPDATE OF name ON components"));
    wrote(&desk, &["supabase"]);
    comes_back(&mut rt);
    assert_eq!(stands(), (names(["supabase"]), vec![ConnectionState::Ready]), "nothing of it is in the ledger");

    desk.web.publish(2, &[Offer::next().of_others()]);
    refresh(&mut rt);
    let item = ItemRef { id: key.id.clone(), scope: InstallScope::Global };
    host(&rt).customization_action(rt.state.window(), CustomizationAction::Install(item)).unwrap();
    settle(&mut rt);
    let (called, accounts) = stands();
    assert_eq!((error(&rt), accounts), (None, vec![ConnectionState::Disconnected]), "{called:?}");
    assert!(called.len() == 1 && called != names(["supabase"]), "{called:?}");
    assert_eq!(state(&rt, &key), Some(PackageRuntimeState::NeedsAuth(ConnectorWait::SignIn)));
}

/// Two connectors of an extension are at one service, so the user has one account with both. While they sign out of the
/// one, the ledger takes another name for the other, and nobody could read it since. What is left of the account is what
/// the ledger has by then: whoever is out of it by the name does not come back.
#[test]
fn an_account_is_left_as_the_ledger_has_it_and_not_as_it_was_read_before() {
    let desk = Desk::new("name-of-a-shared-account");
    let rt = desk.start();
    let server = json!({ "type": "http", "url": "https://kit.example/mcp" });
    let servers = json!({ "mcpServers": { "docs": server, "board": server } });
    let plugin = convert("/home/me/kit.json", LocalFile::Servers(servers)).unwrap();
    let id = PackageId::new(plugin.definition["id"].as_str().unwrap()).unwrap();
    let key = PackageKey { id, scope: InstallScope::Global };
    install_for(&rt, LedgerScope::Global, plugin);
    let (ledger, at) = (desk.ledger(), desk.clock.now_utc());
    let parts = ledger.installed_packages().unwrap().remove(0).components;
    let [docs, board] =
        ["docs", "board"].map(|name| parts.iter().find(|part| part.name == name).unwrap().entry_id.clone());
    [&docs, &board].into_iter().for_each(|part| signs_in(&rt, &key, part));
    assert_eq!(accounts(&desk), [ConnectionState::Ready], "one account with both");

    let of_board = SignInTo::Package(key.clone(), Some(board));
    let sign_out = |host: &mut ExtensionsHost, _: &dyn ClockPort| host.sign_out(&of_board);
    let sign_out = host(&rt).core.borrow_mut().extensions_inline(sign_out).unwrap();
    ledger.recover_incomplete_transactions(at).unwrap();
    ledger.rename_components_tx(&[Renamed { package: key, part: docs, name: String::from("docs-1") }], at).unwrap();
    assert_eq!(accounts(&desk), [ConnectionState::Ready], "the other one still has it");
    let is_out = sign_out.run().unwrap();
    let record = |host: &mut ExtensionsHost, _: &dyn ClockPort| host.record_account(is_out, at);
    host(&rt).core.borrow_mut().extensions_inline(record).unwrap();
    assert_eq!(accounts(&desk), [ConnectionState::Disconnected]);
}

/// The user typed a connector that goes by another name since they wrote one of that name. They save it once more: it is
/// the one it was, under the name it had, and they stay signed in to it.
#[test]
fn a_connector_the_user_typed_keeps_its_other_name_and_its_sign_in_as_it_is_saved_again() {
    let desk = Desk::new("name-typed-again");
    let mut rt = desk.start();
    let (name, address) = (String::from("docs"), String::from("https://docs.example/mcp"));
    let typed = OwnConnector { name, address, is_remote: true, ..OwnConnector::default() };
    let own = typed.package(|_| Ok::<_, ()>(())).unwrap();
    let saves = |rt: &Runtime<WindowShell>| {
        let add = |host: &mut ExtensionsHost, clock: &dyn ClockPort| {
            let now = clock.now_utc();
            let keys = host.keys_of_own(&own, now)?.seal()?;
            host.add_own(&own, keys, now)
        };
        assert_eq!(host(rt).core.borrow_mut().extensions_inline(add), Ok(true));
    };
    saves(&rt);
    let key = PackageKey { id: own.definition.id.clone(), scope: InstallScope::Global };
    wrote(&desk, &["docs"]);
    comes_back(&mut rt);
    signs_in(&rt, &key, &own.definition.entries[0].id);
    let stands = || (in_the_ledger(&desk, std::slice::from_ref(&key)), accounts(&desk));
    let before = stands();
    assert!(before.0 != names(["docs"]) && before.1 == [ConnectionState::Ready], "{before:?}");

    saves(&rt);
    comes_back(&mut rt);
    assert_eq!(stands(), before);
}

/// Nobody knows what is installed while the ledger cannot be read, so nothing can give way to what the user wrote by
/// then.
#[test]
fn what_is_installed_gives_way_once_the_ledger_can_be_read_again() {
    let desk = Desk::new("name-unread");
    let mut rt = desk.start();
    let key = brings(&desk, &mut rt, "docs");
    drop(rt);
    wrote(&desk, &["docs"]);
    let put_back = without_the_ledger(&desk);
    let mut rt = desk.start();
    settle(&mut rt);
    assert!(host(&rt).core.borrow().extensions.view.written.contains_key("docs"), "they read what is written there");

    put_back();
    host(&rt).customization_action(rt.state.window(), CustomizationAction::ReadAgain).unwrap();
    until(&mut rt, "it is not read", |rt| state(rt, &key).is_some());
    is_called_otherwise(&desk, &mut rt, &key, "docs");
}

/// The configuration was read, and the lane of the packages had no room for what it says: it takes that later.
#[test]
fn what_the_user_wrote_counts_though_the_lane_was_full_as_it_was_read() {
    let desk = Desk::new("name-behind-a-full-lane");
    let mut rt = desk.start();
    let key = brings(&desk, &mut rt, "docs");
    let full = fills_the_lane(&rt);
    let written = BTreeMap::from([(String::from("docs"), Sha256Digest::hash_bytes(b"docs"))]);
    host(&rt).core.borrow_mut().extensions_effect(ExtensionsEffect::FollowConfiguration(written)).ok();
    assert_eq!(in_the_ledger(&desk, std::slice::from_ref(&key)), names(["docs"]));
    drop(full);
    let extension = std::slice::from_ref(&key);
    until(&mut rt, "nobody goes by what was read", |_| in_the_ledger(&desk, extension) != names(["docs"]));
    is_called_otherwise(&desk, &mut rt, &key, "docs");
}
