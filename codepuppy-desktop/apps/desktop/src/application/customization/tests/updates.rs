//! What is newer than what is installed, found and brought by the presses of the page. The two states of the repository
//! are two recorded ones of `packages/ext/test-fixtures/plugin-helper`: the first has skills, the second code of its own.

use feature_customization::{InstalledPackage, SOURCE_ADD_KEY};

use super::sources::{answer, recorded, type_address};
use super::*;

const REPOSITORY: &str = "https://codeload.github.com/me/kit/tar.gz/HEAD";
const CHECK: &str = "customization/refresh";
const UPDATE_ALL: &str = "customization/update-all";

/// A desk with a plugin of a repository and one of a folder on its page of the packages.
fn desk(name: &str) -> (Desk, Runtime<WindowShell>) {
    let desk = Desk::new(name);
    desk.web.put(REPOSITORY, recorded("opencode/onyxia/selection.tar.gz"));
    write(&desk, "skills/notes/SKILL.md", "---\nname: notes\ndescription: one\n---\nDo it.\n");
    let mut rt = desk.start();
    type_address(&mut rt, "https://github.com/me/kit");
    press(&mut rt, SOURCE_ADD_KEY);
    choose_in(&mut rt, ADD_KEY, Message::CustomizationAddFolder);
    answer(&mut rt, Some(&desk.root.join("other-tool/notes-kit")));
    assert_eq!((error(&rt), desk.installed_count()), (None, 2));
    (desk, rt)
}

/// Writes a file of the plugin in the folder.
fn write(desk: &Desk, path: &str, content: &str) {
    let path = desk.root.join("other-tool/notes-kit").join(path);
    write_durable(&path, content.as_bytes(), Confidentiality::Ordinary, &PlatformWriteHardening).unwrap();
}

/// The one that is from `from`, and its card.
fn of(rt: &Runtime<WindowShell>, from: Message) -> (InstalledPackage, String) {
    let package = props_of(rt).installed.into_iter().find(|package| package.origin.kind == from).unwrap();
    let card = feature_customization::installed_key(&package.item);
    (package, card)
}

fn kit(rt: &Runtime<WindowShell>) -> (InstalledPackage, String) {
    of(rt, Message::CustomizationSourceGit)
}

fn notes(rt: &Runtime<WindowShell>) -> (InstalledPackage, String) {
    of(rt, Message::CustomizationFromFolder)
}

fn button(rt: &Runtime<WindowShell>, key: &str) -> Option<(String, bool)> {
    page(rt).component::<Button>(key).map(|button| (told(&button.label), button.is_usable()))
}

fn is_asked(rt: &Runtime<WindowShell>) -> bool {
    page(rt).component::<ConsentDialog>(CONSENT_KEY).is_some()
}

#[test]
fn what_is_newer_where_an_extension_came_from_is_found_with_one_press_and_installed_with_another() {
    let (desk, mut rt) = desk("newer");
    assert_eq!(desk.web.times(REPOSITORY), 1);
    let checking = Message::CustomizationChecking.key().to_owned();
    desk.web.stall(Some(REPOSITORY.to_owned()));
    press_only(&mut rt, CHECK);
    assert_eq!((button(&rt, CHECK), notice(&rt)), (Some((checking, false)), None), "it is on its way");
    desk.web.stall(None);
    settle(&mut rt);
    // No catalogue is to be had here, and nothing is from there.
    assert_eq!((failure(&rt), notice(&rt)), (None, says(Message::CustomizationUpToDate)));
    assert_eq!((desk.web.times(REPOSITORY), kit(&rt).0.update, notes(&rt).0.update), (2, None, None));

    desk.web.put(REPOSITORY, recorded("opencode/superpowers/selection.tar.gz"));
    write(&desk, "skills/notes/SKILL.md", "---\nname: notes\ndescription: two\n---\nDo it well.\n");
    press(&mut rt, CHECK);
    assert_eq!((failure(&rt), notice(&rt).as_deref()), (None, Some("发现 2 个可更新")));
    let ((_, repository), (package, folder)) = (kit(&rt), notes(&rt));
    let version = package.update.unwrap();
    assert_eq!(button(&rt, &format!("{folder}:update")), Some((format!("更新到 {version}"), true)));
    assert_eq!(button(&rt, &format!("{repository}:update")), Some((String::from("更新到 22f0b463e7a5"), true)));

    press(&mut rt, &format!("{folder}:update"));
    assert_eq!((error(&rt), notice(&rt).as_deref()), (None, Some("已更新 notes")));
    let (package, _) = notes(&rt);
    let skill = package.about.parts.iter().find(|part| part.name == "notes").unwrap();
    assert_eq!((told(&skill.description), package.update, desk.installed_count()), (String::from("two"), None, 2));
    // The other one has code by now, which is asked about as it is when it is added.
    press(&mut rt, &format!("{repository}:update"));
    assert!(is_asked(&rt) && !kit(&rt).0.runs_code);
    press(&mut rt, "customization/consent:allow");
    // It is called what it was called when it was pressed.
    assert_eq!((error(&rt), notice(&rt).as_deref()), (None, Some("已更新 argo-mlops")));
    let (package, card) = kit(&rt);
    assert_eq!((package.runs_code, package.update, card), (true, None, repository));
    assert_eq!(package.origin.place, "https://github.com/me/kit · 22f0b463e7a5");
    assert_eq!((desk.installed_count(), desk.web.times(REPOSITORY)), (2, 3), "what was found is what is installed");
    assert!(button(&rt, UPDATE_ALL).is_none());
}

#[test]
fn one_is_looked_for_alone_from_its_menu_and_says_so_until_its_place_answered() {
    let (desk, mut rt) = desk("newer-one");
    let ((_, repository), (_, folder)) = (kit(&rt), notes(&rt));
    let word = |rt: &Runtime<WindowShell>, card: &str| {
        page(rt).component::<StatusMark>(&format!("{card}:status"))?.label.as_ref().map(told)
    };
    let before = word(&rt, &repository);
    write(&desk, "skills/notes/SKILL.md", "---\nname: notes\ndescription: two\n---\nDo it well.\n");
    desk.web.stall(Some(REPOSITORY.to_owned()));
    let menu = format!("{repository}:menu");
    press(&mut rt, &menu);
    let is_it = |entry: &MenuEntry| matches!(entry, MenuEntry::Item(item) if item.label == ChoiceLabel::from(Message::CustomizationCheck));
    let at = page(&rt).component::<Menu>(&menu).unwrap().entries.iter().position(is_it).unwrap();
    press_only(&mut rt, &menu_item_key(&menu, at));
    assert_eq!(word(&rt, &repository), says(Message::CustomizationCheckingOne));
    assert_eq!((word(&rt, &folder), button(&rt, CHECK).unwrap().1), (None, false));
    desk.web.stall(None);
    settle(&mut rt);
    assert_eq!((word(&rt, &repository), notice(&rt)), (before, says(Message::CustomizationUpToDate)));
    assert_eq!(notes(&rt).0.update, None, "nobody looked for this one");

    // It is gone from there, or does not answer: the user hears which it is and that nothing was compared.
    desk.web.files.lock().unwrap().remove(REPOSITORY);
    choose_in(&mut rt, &menu, Message::CustomizationCheck);
    let words = "有 1 个扩展包的来源这次没连上，未能检查";
    let toast = toast(&host(&rt), rt.state.window());
    assert_eq!((failure(&rt), toast), (None, Some((ToastLook::Error, words.to_owned()))));
    // Beside something that is newer that is not said.
    press(&mut rt, CHECK);
    assert_eq!((failure(&rt), notice(&rt).as_deref()), (None, Some("发现 1 个可更新")));
}

/// Each may have something to ask of the user, and what one asks does not take the place of what another did.
#[test]
fn all_that_is_newer_is_brought_one_after_the_other() {
    let (desk, mut rt) = desk("newer-all");
    desk.web.put(REPOSITORY, recorded("opencode/superpowers/selection.tar.gz"));
    write(&desk, ".opencode/plugins/notes.js", "export const Notes = async () => ({})\n");
    let offers = [Offer::connector(false), Offer::next()];
    desk.web.publish(1, &offers[..1]);
    press(&mut rt, CHECK);
    assert_eq!(notice(&rt).as_deref(), Some("发现 2 个可更新"));
    install_first(&mut rt);
    desk.web.publish(2, &offers[1..]);
    press(&mut rt, CHECK);
    assert_eq!((failure(&rt), notice(&rt).as_deref()), (None, Some("发现 3 个可更新")));

    let left = |rt: &Runtime<WindowShell>| -> Vec<Message> {
        let left = props_of(rt).installed.into_iter().filter(|package| package.update.is_some());
        left.map(|package| package.origin.kind).collect()
    };
    let all = left(&rt);
    assert_eq!(all.len(), 3);
    press_only(&mut rt, UPDATE_ALL);
    let is_done = |rt: &Runtime<WindowShell>| props_of(rt).installed.iter().all(|package| !package.is_busy);
    let mut asked = Vec::new();
    loop {
        until(&mut rt, "it does not go on", |rt| is_asked(rt) || is_done(rt));
        let props = props_of(&rt);
        let Some(consent) = props.consent else { break };
        let is_it = |package: &&InstalledPackage| package.item == consent.item;
        asked.push(props.installed.iter().find(is_it).unwrap().origin.kind);
        assert!(asked.len() < 4, "{asked:?}");
        // The user does not want the first.
        let answer = if asked.len() == 1 { "customization/consent:deny" } else { "customization/consent:allow" };
        press_only(&mut rt, answer);
        until(&mut rt, "it is still asked", |rt| props_of(rt).consent.is_none_or(|now| now.item != consent.item));
    }
    let own: Vec<_> = all.iter().copied().filter(|from| *from != Message::NavCustomization).collect();
    assert_eq!((error(&rt), &asked), (None, &own), "each is asked about once, in the order of the page");
    assert_eq!(left(&rt), own[..1], "only the one the user did not want is still behind");
}
