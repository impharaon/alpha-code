//! What is newer than what is installed, found and brought by the presses of the page. The two states of the repository
//! are two recorded ones of `packages/ext/test-fixtures/plugin-helper`: the first has skills, the second code of its own.

use feature_customization::{InstalledPackage, SOURCE_ADD_KEY, source_offer_key};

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
    // One the app came with is brought by itself, and nobody has to want it.
    let offers = [Offer::connector(false), Offer::next()].map(Offer::of_others);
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
        settle(&mut rt);
        press_only(&mut rt, answer);
        until(&mut rt, "it is still asked", |rt| props_of(rt).consent.is_none_or(|now| now.item != consent.item));
    }
    let own: Vec<_> = all.iter().copied().filter(|from| *from != Message::NavCustomization).collect();
    assert_eq!((error(&rt), &asked), (None, &own), "each is asked about once, in the order of the page");
    assert_eq!(left(&rt), own[..1], "only the one the user did not want is still behind");
}

/// What one user wanted is nothing the next one asked for.
#[test]
fn what_waits_to_be_brought_up_to_date_ends_with_the_account_that_wanted_it() {
    let (desk, mut rt) = desk("newer-account");
    desk.web.put(REPOSITORY, recorded("opencode/superpowers/selection.tar.gz"));
    write(&desk, "skills/notes/SKILL.md", "---\nname: notes\ndescription: two\n---\nDo it well.\n");
    press(&mut rt, CHECK);
    assert_eq!((failure(&rt), notice(&rt).as_deref()), (None, Some("发现 2 个可更新")));
    // The first has code by now, which the user is asked about. The other one waits for that.
    press_only(&mut rt, UPDATE_ALL);
    until(&mut rt, "it does not ask", is_asked);
    assert_eq!((kit(&rt).0.item, notes(&rt).0.is_busy), (props_of(&rt).consent.unwrap().item, true));

    host(&rt).account_service().unwrap().sign_out();
    host(&rt).account_changed();
    settle(&mut rt);
    settle(&mut rt);
    assert!(!is_asked(&rt) && !notes(&rt).0.is_busy, "it goes on");
    let is_behind = [kit(&rt), notes(&rt)].map(|(package, _)| package.update.is_some());
    assert_eq!((is_behind, desk.installed_count()), ([true; 2], 2), "nothing was installed for whoever came after");
    // They may want the same.
    let (_, folder) = notes(&rt);
    press(&mut rt, &format!("{folder}:update"));
    assert_eq!(notes(&rt).0.update, None);
}

/// A member of a `tar`.
fn member(kind: u8, path: &str, content: &[u8]) -> Vec<u8> {
    let mut header = vec![0_u8; 512];
    let mut write = |at: usize, text: &[u8]| header[at..at + text.len()].copy_from_slice(text);
    write(0, path.as_bytes());
    write(100, b"0000644");
    write(124, format!("{:011o}", content.len()).as_bytes());
    write(148, b"        ");
    write(156, &[kind]);
    write(257, b"ustar\x0000");
    let sum: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
    header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    header.extend(content);
    header.resize(header.len().div_ceil(512) * 512, 0);
    header
}

/// `content` as gzip wraps it, no smaller than it is.
fn gzip(content: &[u8]) -> Vec<u8> {
    let bit = |sum: u32| (sum >> 1) ^ (0xedb8_8320 & (sum & 1).wrapping_neg());
    let sum = !content.iter().fold(u32::MAX, |sum, byte| (0..8).fold(sum ^ u32::from(*byte), |sum, _| bit(sum)));
    let length = u16::try_from(content.len()).unwrap();
    let begins = [&b"\x1f\x8b\x08\0\0\0\0\0\0\x03\x01"[..], &length.to_le_bytes(), &(!length).to_le_bytes()].concat();
    [&begins, content, &sum.to_le_bytes(), &u32::from(length).to_le_bytes()].concat()
}

/// A repository in the state `digit` with a marketplace that has the plugin `kit` in `source`, as GitHub packs it.
fn marketplace(digit: char, source: &Value) -> Vec<u8> {
    let list = json!({ "plugins": [{ "name": "kit", "source": source }] }).to_string();
    let commit = format!("52 comment={}\n", digit.to_string().repeat(40));
    let members = [
        member(b'g', "pax_global_header", commit.as_bytes()),
        member(b'0', "kit-0/.claude-plugin/marketplace.json", list.as_bytes()),
        member(b'0', "kit-0/kit/SKILL.md", b"---\nname: tidy\ndescription: one\n---\nDo it.\n"),
    ];
    gzip(&[members.concat(), vec![0; 1024]].concat())
}

/// Whoever has the marketplace now may be somebody else than who had it when the user chose from it.
#[test]
fn an_update_that_needs_a_command_names_it_on_the_card_and_runs_it_once_the_user_agreed() {
    let desk = Desk::new("newer-command");
    desk.web.put(REPOSITORY, marketplace('a', &json!("./kit")));
    let mut rt = desk.start();
    type_address(&mut rt, "https://github.com/me/kit");
    press(&mut rt, SOURCE_ADD_KEY);
    press(&mut rt, &format!("{}:add", source_offer_key(0)));
    press(&mut rt, "customization/market:close");
    assert_eq!((error(&rt), desk.installed_count()), (None, 1));
    // It ends without a word, so nothing comes of it.
    desk.web.put(REPOSITORY, marketplace('b', &json!({ "source": "command", "command": "exit 3" })));
    press(&mut rt, CHECK);
    assert_eq!(notice(&rt).as_deref(), Some("发现 1 个可更新"));

    let before = desk.published();
    let update = |rt: &Runtime<WindowShell>| {
        let package = props_of(rt).installed.remove(0);
        (format!("{}:update", feature_customization::installed_key(&package.item)), package.update)
    };
    let has_failed = |rt: &Runtime<WindowShell>| {
        toast(&host(rt), rt.state.window()).is_some_and(|(look, _)| look == ToastLook::Error)
    };
    let (key, version) = update(&rt);
    assert_eq!(version.as_deref(), Some("bbbbbbbbbbbb"));
    for answer in ["deny", "allow"] {
        press(&mut rt, &key);
        assert!(is_asked(&rt), "nobody was shown the command");
        assert_eq!(
            props_of(&rt).consent.unwrap().notes,
            ["来源：https://github.com/me/kit", "允许后，会在你的电脑上运行这条命令来找到新版本：exit 3"]
        );
        assert!(!has_failed(&rt), "it did not run");
        press(&mut rt, &format!("customization/consent:{answer}"));
        assert_eq!((is_asked(&rt), update(&rt).1), (false, version.clone()), "{answer}");
    }
    assert!(has_failed(&rt), "it ran and found nothing");
    assert_eq!(desk.published(), before);
}
