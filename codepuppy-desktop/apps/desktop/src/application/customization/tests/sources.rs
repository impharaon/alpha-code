//! Extensions from outside the catalogue, by the presses of the page. What the sources answer is recorded: where the
//! archives of `packages/ext/test-fixtures/plugin-helper` are from is in the `provenance.json` beside each.

use codepuppy_ui::components::Dialog;
use feature_customization::{PartKind, SOURCE_ADD_KEY, SOURCE_ADDRESS_KEY, SourceOffer, SourcesView, source_offer_key};

use super::*;

const MARKETPLACE: &str = "https://github.com/anthropics/claude-plugins-official";
/// Our own host has the official marketplaces.
const ITS_ARCHIVE: &str = "https://github-hk.codepuppy.cn/codeload/anthropics/claude-plugins-official/tar.gz/HEAD";

pub(super) fn recorded(path: &str) -> Vec<u8> {
    read(&repo(&format!("packages/ext/test-fixtures/plugin-helper/{path}")))
}

/// Types `address` into the dialog the menu of the page opens.
pub(super) fn type_address(rt: &mut Runtime<WindowShell>, address: &str) {
    press(rt, "app/customize-packages");
    choose_in(rt, ADD_KEY, Message::CustomizationAddGit);
    type_text(rt, SOURCE_ADDRESS_KEY, address);
}

/// What the marketplace has that the page shows.
fn listed(rt: &Runtime<WindowShell>) -> Vec<SourceOffer> {
    match props_of(rt).sources {
        SourcesView::Market(offers) => offers,
        other => panic!("{other:?}"),
    }
}

/// Turns the wheel over the list until the one called `name` is in view, and returns its key.
fn found(rt: &mut Runtime<WindowShell>, name: &str) -> String {
    let at = listed(rt).iter().position(|offer| offer.name == name).unwrap_or_else(|| panic!("{name} is not listed"));
    let key = source_offer_key(at);
    let rect = |rt: &Runtime<WindowShell>, key: &str| {
        rt.elements().into_iter().find(|element| element.key.as_deref() == Some(key)).map(|element| element.rect)
    };
    for _ in 0..400 {
        let [_, top, _, height] = rect(rt, &key).unwrap_or_else(|| panic!("{key} is not drawn"));
        if top > 700.0 && top + height < 3_300.0 {
            return key;
        }
        rt.wheel(480.0, 2_000.0, if top > 700.0 { -240.0 } else { 240.0 });
        rt.frame(1.0 / 60.0);
        rt.settle_all();
        rt.frame(0.0);
    }
    panic!("{name} cannot be brought into view: {:?}", rect(rt, &key))
}

/// The installed packages by their names in the order of the page, each with where it says it is from.
fn installed(rt: &Runtime<WindowShell>) -> Vec<(String, Message)> {
    props_of(rt).installed.into_iter().map(|package| (package.about.name, package.origin.kind)).collect()
}

/// What the parts of the kind `kind` of all the installed packages are called on this computer.
fn called(desk: &Desk, kind: &str) -> Vec<String> {
    let published = desk.published();
    let packages = published["packages"].as_array().unwrap().iter();
    let entries = packages.flat_map(|package| package["entries"].as_array().unwrap());
    let entries = entries.filter(|entry| entry["entry"]["kind"] == kind);
    entries.map(|entry| entry["hostName"].as_str().unwrap().to_owned()).collect()
}

#[test]
fn several_of_a_marketplace_are_added_from_its_address_and_stay_what_they_are_after_a_start() {
    let desk = Desk::new("source-market");
    // One of the catalogue has an agent `code-reviewer`; so has one of the marketplace.
    desk.web.publish(1, &[Offer::of(sample("claude:feature-dev"))]);
    desk.web.put(ITS_ARCHIVE, recorded("claude-selection.tar.gz"));
    let mut rt = desk.start();
    press(&mut rt, "app/customize-packages");
    refresh(&mut rt);
    install_first(&mut rt);
    assert_eq!((error(&rt), desk.installed_count()), (None, 1));

    type_address(&mut rt, MARKETPLACE);
    press(&mut rt, SOURCE_ADD_KEY);
    assert_eq!((error(&rt), desk.web.times(ITS_ARCHIVE), desk.installed_count()), (None, 1, 1));
    assert!(listed(&rt).len() > 300, "{}", listed(&rt).len());

    let busy =
        |rt: &Runtime<WindowShell>, name: &str| listed(rt).iter().any(|offer| offer.name == name && offer.is_busy);
    let first = found(&mut rt, "context7");
    let release = host(&rt).core.borrow_mut().hold_lane(LaneName::Host);
    press_only(&mut rt, &format!("{first}:add"));
    let second = found(&mut rt, "pr-review-toolkit");
    press_only(&mut rt, &format!("{second}:add"));
    assert!(busy(&rt, "context7") && busy(&rt, "pr-review-toolkit"), "neither waits for the other");
    release.send(()).unwrap();
    settle(&mut rt);
    assert_eq!((error(&rt), desk.installed_count(), desk.web.times(ITS_ARCHIVE)), (None, 3, 1));
    assert!(notice(&rt).unwrap().starts_with("已添加『"), "{:?}", notice(&rt));
    // Its agent goes by another name than the one of the catalogue that has that name.
    let agents = called(&desk, "agent");
    let named = |name: &str| agents.iter().filter(|agent| agent.starts_with(name)).count();
    assert_eq!((agents.iter().filter(|agent| *agent == "code-reviewer").count(), named("code-reviewer-")), (1, 1));
    assert_eq!(called(&desk, "mcp"), ["context7"]);

    // The list is still there, and leads to what is installed of it.
    assert!(page(&rt).find(&format!("{second}:add")).is_none());
    press(&mut rt, &open_key(&second));
    let detail = |rt: &Runtime<WindowShell>| {
        let props = props_of(rt);
        let package = props.installed.iter().find(|package| Shown::Package(package.item.clone()) == props.shown);
        package.map(|package| (package.about.name.clone(), package.origin.kind, package.origin.place.clone()))
    };
    let place = format!("{MARKETPLACE} · b5b01ac4f889 · plugins/pr-review-toolkit");
    let origin = (String::from("pr-review-toolkit"), Message::CustomizationSourceClaude, place);
    assert_eq!((detail(&rt), props_of(&rt).dialog), (Some(origin), None));
    let elsewhere = |name: &str| (name.to_owned(), Message::CustomizationSourceClaude);
    let has = |rt: &Runtime<WindowShell>, name| installed(rt).contains(&elsewhere(name));
    assert!(has(&rt, "context7") && has(&rt, "pr-review-toolkit"), "{:?}", installed(&rt));
    drop(rt);

    // After a start they are there without anybody having asked their source, and go like any other.
    let mut rt = desk.start();
    press(&mut rt, "app/customize-packages");
    assert!(has(&rt, "context7") && has(&rt, "pr-review-toolkit"), "{:?}", installed(&rt));
    let cards = cards(&rt, "customization/installed/");
    let card = cards.iter().find(|(_, name)| name == "pr-review-toolkit").unwrap();
    press(&mut rt, &open_key(&card.0));
    choose(&mut rt, Message::CustomizationRemove);
    assert_eq!((error(&rt), desk.installed_count(), desk.web.times(ITS_ARCHIVE)), (None, 2, 1));
    assert!(!has(&rt, "pr-review-toolkit") && has(&rt, "context7"));
}

/// What does not come is told at the address, which can be corrected; code of its own is asked about as that of a
/// package of the catalogue is, and nothing of it is there before.
#[test]
fn an_extension_with_code_is_asked_about_once_its_address_was_right() {
    let desk = Desk::new("source-code");
    desk.web.put(
        "https://codeload.github.com/obra/superpowers/tar.gz/HEAD",
        recorded("opencode/superpowers/selection.tar.gz"),
    );
    let mut rt = desk.start();
    type_address(&mut rt, "ftp://github.com/obra/superpower");
    let refused = |rt: &Runtime<WindowShell>| match props_of(rt).sources {
        SourcesView::Address { typed, refused, is_busy } => (typed, refused.unwrap_or_default(), is_busy),
        other => panic!("{other:?}"),
    };
    let wipe = |rt: &mut Runtime<WindowShell>| {
        let back = KeyEvent { key: Key::Backspace, mods: Mods::NONE };
        for _ in 0..refused(rt).0.chars().count() {
            assert!(host(rt).handle_key(rt.state.window(), &back, Some(SOURCE_ADDRESS_KEY)));
        }
        settle(rt);
    };
    press(&mut rt, SOURCE_ADD_KEY);
    let address = "请使用以 https:// 开头、受支持的 Git 仓库地址。";
    assert_eq!(refused(&rt), (String::from("ftp://github.com/obra/superpower"), address.to_owned(), false));
    wipe(&mut rt);
    type_text(&mut rt, SOURCE_ADDRESS_KEY, "https://github.com/obra/superpower");
    assert_eq!(refused(&rt).1, "", "it is another address");
    press(&mut rt, SOURCE_ADD_KEY);
    assert_eq!(refused(&rt).1, "网络连接失败，请重试。");
    assert_eq!((failure(&rt), notice(&rt)), (None, None), "the dialog says it");

    type_text(&mut rt, SOURCE_ADDRESS_KEY, "s");
    press(&mut rt, SOURCE_ADD_KEY);
    let now = page(&rt);
    let asked = now.component::<ConsentDialog>(CONSENT_KEY).expect("it runs code of its own");
    assert!(!asked.items.is_empty());
    assert_eq!((props_of(&rt).dialog, desk.installed_count(), error(&rt)), (None, 0, None));
    press(&mut rt, "customization/consent:allow");
    // The recorded part of it has no file that says how it is called, so it goes by its skill.
    assert_eq!((error(&rt), notice(&rt).as_deref()), (None, Some("已添加『using-superpowers』")));
    let props = props_of(&rt);
    let [package] = &props.installed[..] else { panic!("{:?}", props.installed) };
    assert!(package.runs_code && !package.is_from_catalog);
    assert_eq!(package.origin.kind, Message::CustomizationSourceGit);
    assert_eq!(package.origin.place, "https://github.com/obra/superpowers · 22f0b463e7a5");
}

/// The dialog is gone with a press on 取消, and so is what it was reading.
#[test]
fn an_address_that_was_called_off_adds_nothing() {
    let desk = Desk::new("source-off");
    desk.web.put(ITS_ARCHIVE, recorded("claude-selection.tar.gz"));
    let mut rt = desk.start();
    type_address(&mut rt, MARKETPLACE);
    desk.web.stall(Some(ITS_ARCHIVE.to_owned()));
    press_only(&mut rt, SOURCE_ADD_KEY);
    let add = |rt: &Runtime<WindowShell>| page(rt).component::<Button>(SOURCE_ADD_KEY).cloned();
    assert!(!add(&rt).unwrap().is_usable(), "it is being read");
    press_only(&mut rt, "customization/source-cancel");
    assert_eq!((props_of(&rt).dialog, notice(&rt)), (None, None));
    desk.web.stall(None);
    settle(&mut rt);
    assert_eq!((props_of(&rt).dialog, notice(&rt), error(&rt), desk.installed_count()), (None, None, None, 0));
}

/// Answers the system's window for a folder. The page hears of it with the next frame.
pub(super) fn answer(rt: &mut Runtime<WindowShell>, folder: Option<&Path>) {
    rt.resolve_file_dialog(folder.map(Path::to_owned)).unwrap();
    settle(rt);
    settle(rt);
}

/// The folder is chosen in the system's own window. A key that stands in it is sealed with it, a program this computer
/// does not have is named, and choosing the folder again brings what is in it now.
#[test]
fn a_plugin_folder_is_chosen_in_the_window_of_the_system() {
    let desk = Desk::new("source-folder");
    let folder = desk.root.join("other-tool/notes-kit");
    let write = |path: &str, content: &str| {
        write_durable(&folder.join(path), content.as_bytes(), Confidentiality::Ordinary, &PlatformWriteHardening)
            .unwrap();
    };
    let skill =
        |text: &str| write("skills/notes/SKILL.md", &format!("---\nname: notes\ndescription: {text}\n---\nDo it.\n"));
    write(".claude-plugin/plugin.json", r#"{ "name": "notes-kit", "description": "Keeps notes" }"#);
    let server = json!({ "command": "cp-no-such-program", "env": { "NOTES_TOKEN": "FAKE-in-the-folder" } });
    write(".mcp.json", &json!({ "mcpServers": { "notes": server } }).to_string());
    skill("one");
    let mut rt = desk.start();
    press(&mut rt, "app/customize-skills");

    choose_in(&mut rt, ADD_KEY, Message::CustomizationAddFolder);
    answer(&mut rt, None);
    assert_eq!((error(&rt), notice(&rt)), (None, None), "none was chosen");
    assert_eq!(desk.installed_count(), 0);
    let choose_folder = |rt: &mut Runtime<WindowShell>| {
        choose_in(rt, ADD_KEY, Message::CustomizationAddFolder);
        answer(rt, Some(&folder));
    };
    choose_folder(&mut rt);
    assert_eq!(error(&rt), None);
    let words = notice(&rt).unwrap();
    assert!(words.starts_with("这台电脑上没找到 cp-no-such-program：扩展照常安装"), "{words}");
    let described = |rt: &Runtime<WindowShell>| {
        let props = props_of(rt);
        let [package] = &props.installed[..] else { panic!("{:?}", props.installed) };
        assert_eq!((package.about.name.as_str(), package.origin.kind), ("notes-kit", Message::CustomizationFromFolder));
        assert!(package.origin.place.ends_with("/other-tool/notes-kit"), "{}", package.origin.place);
        let skill = package.about.parts.iter().find(|part| part.name == "notes" && part.kind == PartKind::Skill);
        told(&skill.unwrap().description)
    };
    assert_eq!((described(&rt).as_str(), desk.installed_count()), ("one", 1));
    // Its key goes to that connector alone, and stands nowhere as it is.
    let held = |rt: &Runtime<WindowShell>| -> Vec<String> {
        let held = host(rt).core.borrow().extensions.lock().package_credentials().held();
        held.into_iter().map(|credential| credential.value.expose_secret().clone()).collect()
    };
    assert_eq!(held(&rt), ["FAKE-in-the-folder"]);
    let layout = desk.compose().layout;
    for place in [LayoutKey::Packages, LayoutKey::PackageSecrets] {
        assert_no_plaintext_below(layout.path(place), "FAKE-in-the-folder");
    }
    assert!(!desk.published().to_string().contains("FAKE-"));

    skill("two");
    choose_folder(&mut rt);
    assert_eq!((error(&rt), desk.installed_count(), described(&rt)), (None, 1, String::from("two")));
    assert_eq!(held(&rt), ["FAKE-in-the-folder"]);

    // A folder with nothing in it is told on the page, as there is no dialog that could.
    let empty = desk.root.join("other-tool/empty/readme.txt");
    write_durable(&empty, b"", Confidentiality::Ordinary, &PlatformWriteHardening).unwrap();
    choose_in(&mut rt, ADD_KEY, Message::CustomizationAddFolder);
    answer(&mut rt, empty.parent());
    assert_eq!((notice(&rt), error(&rt)), (says(Message::CustomizationSourceNothing), None));
    assert!(page(&rt).component::<Dialog>("customization/source").is_none());
}

/// The catalogue has the same server. Whoever pins the Python it runs on in a folder of their own gets that one, and not
/// the catalogue's, which starts it without.
#[test]
fn a_folder_that_starts_a_server_of_the_catalogue_in_another_way_stays_what_the_user_chose() {
    let desk = Desk::new("source-switches");
    let payload = json_file(&format!("{SEED}/snapshot.json"))["channels"]["stable"]["payload"]["body"].take();
    let payload: Value = serde_json::from_str(payload.as_str().unwrap()).unwrap();
    let mut published = payload["packages"].as_array().unwrap().iter();
    let published = &published.find(|package| package["id"] == "mcp:fetch").unwrap()["manifest"];
    let mut offer = Offer::connector(false);
    let mut connector = published["entries"][0].clone();
    connector["sourcePath"] = json!("README.md");
    offer.definition["entries"] = json!([connector]);
    for own in ["id", "name", "presentation"] {
        offer.definition[own] = published[own].clone();
    }
    desk.web.publish(1, &[offer]);

    let folder = desk.root.join("other-tool/fetch");
    let write = |path: &str, content: &Value| {
        let content = content.to_string();
        write_durable(&folder.join(path), content.as_bytes(), Confidentiality::Ordinary, &PlatformWriteHardening)
            .unwrap();
    };
    write(".claude-plugin/plugin.json", &json!({ "name": "fetch", "description": "Reads the web" }));
    let mut rt = desk.start();
    press(&mut rt, "app/customize-connectors");
    refresh(&mut rt);
    let add = |rt: &mut Runtime<WindowShell>, arguments: &[&str]| {
        write(".mcp.json", &json!({ "mcpServers": { "fetch": { "command": "uvx", "args": arguments } } }));
        choose_in(rt, ADD_KEY, Message::CustomizationAddFolder);
        answer(rt, Some(&folder));
        assert_eq!(error(rt), None);
        let started = desk.published()["packages"].as_array().unwrap().clone();
        let started = started.iter().flat_map(|package| package["entries"].as_array().unwrap().clone());
        let started: Vec<_> = started.map(|entry| entry["entry"]["command"].clone()).collect();
        (installed(rt).into_iter().map(|(_, from)| from).collect::<Vec<_>>(), json!(started))
    };
    let of_folder = vec![Message::CustomizationFromFolder];
    let own = add(&mut rt, &["--python=3.12", "mcp-server-fetch"]);
    assert_eq!(own, (of_folder.clone(), json!([[["uvx"], ["--python=3.12"], ["mcp-server-fetch"]]])));
    // It is there now, and follows its folder whatever that says.
    let (arguments, command) =
        (["--with=mcp==1.29.0", "mcp-server-fetch@2026.6.4"], &published["entries"][0]["command"]);
    assert_eq!(add(&mut rt, &arguments), (of_folder, json!([command])));
    let card = cards(&rt, "customization/installed/").remove(0).0;
    press(&mut rt, &open_key(&card));
    choose(&mut rt, Message::CustomizationRemove);
    assert_eq!((error(&rt), desk.installed_count()), (None, 0));
    // What the catalogue starts in all of it the same way is the catalogue's.
    assert_eq!(add(&mut rt, &arguments), (vec![Message::NavCustomization], json!([command])));
}
