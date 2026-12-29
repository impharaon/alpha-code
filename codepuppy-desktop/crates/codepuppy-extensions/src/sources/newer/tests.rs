//! The cases of `packages/ui-mac/src/main/package-updates.test.ts` with the answers that were recorded for them, and what
//! that client told wrongly.

use codepuppy_contracts::entities::{InstallScope, ProjectId};
use codepuppy_contracts::primitives::UtcTimestamp;
use serde_json::json;

use super::super::archive::unpack;
use super::super::desk::{Came, Inquiry, Reply, SourceDesk};
use super::super::tests::{CLAUDE, HUB, HUB_SAYS, RELAY, Web, file, pax, tar};
use super::super::{LARGEST_FOLDER, NPM, Node};
use super::*;

const AT: UtcTimestamp = UtcTimestamp::from_epoch_millis(0);
const CLAUDE_COMMIT: &str = "b5b01ac4f889fec0c4c6bb89f27ca7c8574473f6";
const LIST: &str = ".claude-plugin/marketplace.json";

/// A package as it is installed.
struct Installed {
    key: PackageKey,
    manifest: Sha256Digest,
    facts: PackageFacts,
}

impl Installed {
    fn of(definition: &Value) -> Self {
        let read = PackageDefinition::read(definition).unwrap();
        let key = PackageKey { id: read.id, scope: InstallScope::Global };
        Self { key, manifest: read.digest, facts: PackageFacts::of(definition) }
    }

    /// What `found` is, as it was with `fields` in the place of what its definition says now.
    fn before(found: Result<Found, SourceRefusal>, fields: &[(&str, &str)]) -> Self {
        let Ok(Found::Plugin(plugin)) = found else { panic!("one plugin") };
        let mut definition = plugin.made.plugin.definition;
        for (pointer, text) in fields {
            *definition.pointer_mut(pointer).unwrap() = (*text).into();
        }
        Self::of(&definition)
    }

    const fn here(&self) -> Here<'_> {
        let Self { key, manifest, facts } = self;
        Here { key, manifest, facts, is_from_catalog: false, offered: None, is_withdrawn: false }
    }
}

fn newer<'a>(desk: &'a SourceDesk, one: &Installed) -> Option<&'a str> {
    desk.newer(&one.key, &one.manifest)
}

fn heard(desk: &mut SourceDesk, reply: Reply) -> Vec<Inquiry> {
    desk.heard(reply, AT, &|_| String::new())
}

/// Asks for `inquiries` and whatever comes of them.
fn ask(desk: &mut SourceDesk, web: &Web, mut inquiries: Vec<Inquiry>) {
    while !inquiries.is_empty() {
        assert_eq!(desk.checked(), None, "somebody has not answered");
        let replies: Vec<_> = inquiries.into_iter().map(|inquiry| inquiry.answer(web)).collect();
        inquiries = replies.into_iter().flat_map(|reply| heard(desk, reply)).collect();
    }
}

/// What a check of all that is `installed` says, of which the catalogue has nothing.
fn check(desk: &mut SourceDesk, web: &Web, installed: &[&Installed]) -> Checked {
    let here = || installed.iter().map(|one| one.here());
    let (asks_catalog, inquiries) = desk.check(here(), None, None).unwrap();
    assert!(asks_catalog && desk.is_checking() && desk.check(here(), None, None).is_none(), "one at a time");
    desk.catalog_answered(here());
    ask(desk, web, inquiries);
    let checked = desk.checked().unwrap();
    assert!(!desk.is_checking() && desk.checked().is_none(), "it is said once");
    checked
}

/// What is installed once the user took what is newer than `one`.
fn updated(desk: &mut SourceDesk, web: &Web, one: &Installed) -> Installed {
    let (asked, wanted) = desk.update(&one.key).unwrap();
    assert!(desk.updates(&one.key) && desk.update(&one.key).is_none() && !desk.works_on_page(), "it says so itself");
    let Came::Plugin(plugin) = desk.found(asked, wanted.fetch(web)) else { panic!("nothing came") };
    assert!(!desk.updates(&one.key));
    plugin.made.plugin.clone().accept().unwrap();
    let later = Installed::of(&plugin.made.plugin.definition);
    assert_eq!(later.key, one.key, "it takes its place");
    assert_ne!(later.manifest, one.manifest);
    assert_eq!(newer(desk, &later), None);
    later
}

/// A repository in the state `commit` with `files` in it.
fn packed(commit: &str, files: &[(&str, &str)]) -> Vec<u8> {
    let files = files.iter().map(|(path, content)| file(&format!("kit-0a/{path}"), content.as_bytes()));
    tar(&[pax(b'g', "comment", commit)].into_iter().chain(files).collect::<Vec<_>>())
}

fn archive(place: &str) -> String {
    format!("https://codeload.github.com/{}", place.replacen('#', "/tar.gz/", 1))
}

fn skill(does: &str) -> String {
    format!("---\nname: one\n---\n{does}\n")
}

/// The first twelve characters of the commit `digit` twenty times.
fn short(digits: &str) -> String {
    digits.repeat(6)
}

fn listing(entries: Value) -> String {
    json!({ "plugins": entries }).to_string()
}

#[test]
fn a_release_is_newer_when_it_is_another_than_the_one_that_is_installed() {
    let (web, mut desk) = (Web::default(), SourceDesk::default());
    let [latest, pinned] = ["latest", "0.0.5"].map(|which| format!("{RELAY}/npmjs/opencode-skills-hub/{which}"));
    web.put(&latest, HUB_SAYS);
    web.put(&pinned, HUB_SAYS);
    web.put(&format!("{RELAY}/npmjs/opencode-skills-hub/-/opencode-skills-hub-0.0.5.tgz"), HUB);
    let hub = || Hit::of_npm(&serde_json::from_slice(HUB_SAYS).unwrap()).unwrap().take(&web);
    let (now, before) = (Installed::before(hub(), &[]), Installed::before(hub(), &[("/source/version", "0.0.4")]));
    web.urls();
    assert_eq!((check(&mut desk, &web, &[&now]), newer(&desk, &now)), (Checked::Current, None));
    assert_eq!(web.urls(), [latest.as_str()]);
    assert_eq!((check(&mut desk, &web, &[&before]), newer(&desk, &before)), (Checked::Newer(1), Some("0.0.5")));
    assert_eq!(updated(&mut desk, &web, &before).facts.provenance.place, "opencode-skills-hub · 0.0.5");

    let figma = include_bytes!(
        "../../../../../../packages/ext/test-fixtures/plugin-helper/registry/figma-registry-version.json"
    );
    let latest = format!("{RELAY}/mcp-registry/v0.1/servers/com.figma.mcp%2Fmcp/versions/latest");
    web.put(&latest, figma);
    let server = || Hit::of_registry(&serde_json::from_slice(figma).unwrap()).unwrap().take(&web);
    let (now, before) =
        (Installed::before(server(), &[]), Installed::before(server(), &[("/source/version", "1.0.2")]));
    assert_eq!(check(&mut desk, &web, &[&now]), Checked::Current);
    assert_eq!((check(&mut desk, &web, &[&before]), newer(&desk, &before)), (Checked::Newer(1), Some("1.0.3")));
    updated(&mut desk, &web, &before);
    // What is said of another server is no answer.
    web.put(&latest, &String::from_utf8_lossy(figma).replace("com.figma.mcp/mcp", "com.figma.mcp/other").into_bytes());
    assert_eq!((check(&mut desk, &web, &[&before]), newer(&desk, &before)), (Checked::Unreached(1), None));
}

/// The released client said so of every later commit, whatever that changed.
#[test]
fn a_repository_has_something_newer_when_what_it_would_install_is_something_else() {
    let (web, mut desk) = (Web::default(), SourceDesk::default());
    let head = archive("me/kit#HEAD");
    let commits = ["0a", "0b", "0c"].map(|digits| digits.repeat(20));
    let (one, other) = (skill("Do it."), skill("Do it well."));
    web.put(&head, &packed(&commits[0], &[("skills/one/SKILL.md", &one)]));
    let kit = Installed::before(Found::at_address("me/kit", &web), &[]);
    assert_eq!(check(&mut desk, &web, &[&kit]), Checked::Current);
    web.put(&head, &packed(&commits[1], &[("skills/one/SKILL.md", &one)]));
    assert_eq!((check(&mut desk, &web, &[&kit]), newer(&desk, &kit)), (Checked::Current, None));
    web.put(&head, &packed(&commits[2], &[("skills/one/SKILL.md", &other)]));
    assert_eq!((check(&mut desk, &web, &[&kit]), newer(&desk, &kit)), (Checked::Newer(1), Some(&*short("0c"))));
    assert_eq!(web.urls(), vec![head.clone(); 4], "it is asked each time");
    let later = updated(&mut desk, &web, &kit);
    assert_eq!(web.urls(), Vec::<String>::new(), "what was found is what is installed");
    assert_eq!(check(&mut desk, &web, &[&later]), Checked::Current);
    // It lists itself by now, which makes no other extension of it.
    let list = listing(json!([{ "name": "kit", "source": "./" }]));
    web.put(&head, &packed(&commits[0], &[("skills/one/SKILL.md", &other), (LIST, &list)]));
    assert_eq!((check(&mut desk, &web, &[&later]), newer(&desk, &later)), (Checked::Newer(1), Some(&*short("0a"))));
    updated(&mut desk, &web, &later);

    // The branch somebody named is the one that counts, and a commit they named is on none.
    for (typed, asks) in [
        ("https://github.com/me/kit/tree/stable/far", "me/kit#stable"),
        ("me/kit#feature/x", "me/kit#feature/x"),
        (&*format!("me/kit#{}", commits[0]), "me/kit#HEAD"),
    ] {
        let state = |commit: &str, one: &str| packed(commit, &[("SKILL.md", one), ("far/SKILL.md", one)]);
        let asks = archive(asks);
        web.put(&asks, &state(&commits[0], &one));
        web.put(&archive(&format!("me/kit#{}", commits[0])), &state(&commits[0], &one));
        let kit = Installed::before(Found::at_address(typed, &web), &[]);
        web.urls();
        web.put(&asks, &state(&commits[1], &other));
        assert_eq!((check(&mut desk, &web, &[&kit]), newer(&desk, &kit)), (Checked::Newer(1), Some(&*short("0b"))));
        assert_eq!(web.urls(), [asks]);
        updated(&mut desk, &web, &kit);
    }

    // One of another service is cloned again.
    let url = "https://gitlab.com/me/kit.git";
    web.folder(url, &[("SKILL.md", &one)]);
    let kit = Installed::before(Found::at_address(url, &web), &[]);
    web.folder(url, &[("SKILL.md", &other)]);
    assert_eq!(check(&mut desk, &web, &[&kit]), Checked::Newer(1));
    updated(&mut desk, &web, &kit);
}

/// Of the official marketplaces the list is read, and all of it once for all that are in it.
#[test]
fn a_plugin_of_an_official_marketplace_is_told_from_its_list_where_that_says_enough() {
    let (web, mut desk) = (Web::default(), SourceDesk::default());
    let official = "anthropics/claude-plugins-official";
    let [raw, whole] = [format!("raw/{official}/main/{LIST}"), format!("codeload/{official}/tar.gz/refs/heads/main")]
        .map(|path| format!("{RELAY}/{path}"));
    let tree = unpack(CLAUDE, LARGEST_FOLDER).unwrap().tree;
    let Node::File { content: list, .. } = &tree[LIST] else { panic!("it has a list") };
    web.put(&raw, list);
    web.put(&whole, CLAUDE);
    let of = |name: &str| {
        let market = Market::official(Ecosystem::Claude, &Reader::within(TIME, &web)).unwrap();
        market.take(market.entries.iter().position(|(entry, _)| entry.name == name).unwrap(), &web)
    };
    // It was the same in another state of the marketplace, which has several a day.
    let docs = Installed::before(of("context7"), &[("/source/commit", &"b".repeat(40))]);
    let design = Installed::before(of("frontend-design"), &[("/ownership/authored", "somebody else")]);
    web.urls();
    assert_eq!(check(&mut desk, &web, &[&docs, &design]), Checked::Newer(1));
    assert_eq!(web.urls(), [raw.as_str(), whole.as_str()], "once for both");
    assert_eq!((newer(&desk, &docs), newer(&desk, &design)), (None, Some(&CLAUDE_COMMIT[..12])));
    updated(&mut desk, &web, &design);

    // One that is elsewhere stands there in the state the list names.
    let [first, second] = ["0a", "0b"].map(|digits| digits.repeat(20));
    let there = |sha: &str| json!({ "source": "git-subdir", "url": "me/kit", "path": "far", "sha": sha });
    let named = |sha: &str| listing(json!([{ "name": "far", "source": there(sha) }]));
    for (sha, does) in [(&first, "Do it."), (&second, "Do it well.")] {
        web.put(&archive(&format!("me/kit#{sha}")), &packed(sha, &[("far/SKILL.md", &skill(does))]));
    }
    web.put(&raw, named(&first).as_bytes());
    let far = Installed::before(of("far"), &[]);
    web.urls();
    assert_eq!(check(&mut desk, &web, &[&far]), Checked::Current);
    assert_eq!(web.urls(), [raw.as_str()], "the list says it");
    web.put(&raw, named(&second).as_bytes());
    assert_eq!((check(&mut desk, &web, &[&far]), newer(&desk, &far)), (Checked::Newer(1), Some(&*short("0b"))));
    assert_eq!(web.urls(), [raw.clone(), archive(&format!("me/kit#{second}"))]);
    updated(&mut desk, &web, &far);
    // It is on the list no more.
    web.put(&raw, listing(json!([])).as_bytes());
    assert_eq!((check(&mut desk, &web, &[&far]), newer(&desk, &far)), (Checked::Gone(1), None));
}

/// The released client looked for a plugin that is elsewhere on the list of the plugin's own repository, and on the
/// official one, and said that nobody answered.
#[test]
fn a_plugin_is_found_again_by_the_list_it_was_chosen_from() {
    let (web, mut desk) = (Web::default(), SourceDesk::default());
    let [first, second] = ["0a", "0b"].map(|digits| digits.repeat(20));
    for (sha, does) in [(&first, "Do it."), (&second, "Do it well.")] {
        web.put(&archive(&format!("you/kit#{sha}")), &packed(sha, &[("SKILL.md", &skill(does))]));
    }
    let list = |sha: &str| {
        let there = json!({ "source": "url", "url": "https://github.com/you/kit.git", "sha": sha });
        let npm = json!({ "source": "npm", "package": "kit", "version": "1.0.0" });
        listing(json!([{ "name": "far", "source": there }, { "name": "hub", "source": npm }]))
    };
    let place = archive("me/list#stable");
    web.put(&place, &packed(&first, &[(LIST, &list(&first))]));
    web.folder("/me/list", &[(LIST, &list(&first))]);
    let in_repository = Found::at_address("me/list#stable", &web).unwrap();
    let in_folder = Found::in_folder("/me/list", &web).unwrap();
    let [far, own] = [in_repository, in_folder].map(|found| {
        let Found::Market(market) = found else { panic!("a list") };
        Installed::before(market.take(0, &web), &[])
    });
    assert_eq!(far.key, own.key, "it is the same, whoever lists it");
    web.urls();
    assert_eq!(check(&mut desk, &web, &[&far]), Checked::Current);
    assert_eq!(web.urls(), [place.as_str()]);
    web.put(&place, &packed(&second, &[(LIST, &list(&second))]));
    assert_eq!((check(&mut desk, &web, &[&far]), newer(&desk, &far)), (Checked::Newer(1), Some(&*short("0b"))));
    let later = updated(&mut desk, &web, &far);
    web.folder("/me/list", &[(LIST, &list(&second))]);
    assert_eq!((check(&mut desk, &web, &[&own]), newer(&desk, &own)), (Checked::Newer(1), Some(&*short("0b"))));

    // What the list says beside where it is, is of the plugin too.
    let told = list(&second).replace("\"name\":\"far\"", "\"name\":\"far\",\"version\":\"2.0.0\"");
    web.put(&place, &packed(&first, &[(LIST, &told)]));
    assert_eq!(check(&mut desk, &web, &[&later]), Checked::Newer(1));

    // The list is gone, the place is, or it does not answer: only then the next time may say more.
    web.put(&place, &packed(&second, &[("SKILL.md", &skill("It is a plugin."))]));
    assert_eq!((check(&mut desk, &web, &[&far]), newer(&desk, &far)), (Checked::Gone(1), None));
    for (fault, says) in [
        (FetchFault::Http(404), Checked::Gone(1)),
        (FetchFault::Http(503), Checked::Unreached(1)),
        (FetchFault::Network, Checked::Unreached(1)),
    ] {
        web.fail(&place, fault);
        assert_eq!(check(&mut desk, &web, &[&far]), says, "{fault}");
    }
    assert!(!web.urls().iter().any(|url| url.contains(NPM)), "nobody asked for the other one");
}

/// The released client looked for the list at the root of the repository, where it is not or another one lies.
#[test]
fn a_plugin_is_found_again_by_a_list_that_lies_in_a_folder_of_its_repository() {
    let (web, mut desk) = (Web::default(), SourceDesk::default());
    let [first, second] = ["0a", "0b"].map(|digits| digits.repeat(20));
    let list = listing(json!([{ "name": "kit", "source": "./kit" }]));
    let place = archive("me/many#main");
    let has = |commit: &str, list_of_team: &str, does: &str| {
        let [of_all, of_team] = ["Do what the other one does.", does].map(skill);
        let files = [
            (LIST, list.as_str()),
            ("kit/SKILL.md", &of_all),
            ("teams/a b/.claude-plugin/marketplace.json", list_of_team),
            ("teams/a b/kit/SKILL.md", &of_team),
        ];
        web.put(&place, &packed(commit, &files));
    };
    has(&first, &list, "Do it.");
    let [kit, of_all] = ["/teams/a%20b", ""].map(|folder| {
        let found = Found::at_address(&format!("https://github.com/me/many/tree/main{folder}"), &web);
        let Ok(Found::Market(market)) = found else { panic!("a list") };
        Installed::before(market.take(0, &web), &[])
    });
    let place_of = |one: &Installed| one.facts.provenance.place.clone();
    assert_eq!(place_of(&kit), format!("https://github.com/me/many · main · {} · teams/a b/kit", short("0a")));
    assert_eq!(place_of(&of_all), format!("https://github.com/me/many · main · {} · kit", short("0a")));
    assert_ne!(kit.key, of_all.key, "each is the one of its own list");
    web.urls();
    assert_eq!(check(&mut desk, &web, &[&kit, &of_all]), Checked::Current);
    assert_eq!(web.urls(), [place.as_str(), place.as_str()]);

    has(&second, &list, "Do it well.");
    assert_eq!(check(&mut desk, &web, &[&kit, &of_all]), Checked::Newer(1));
    assert_eq!([&kit, &of_all].map(|one| newer(&desk, one)), [Some(&*short("0b")), None]);
    let later = updated(&mut desk, &web, &kit);
    assert_eq!(check(&mut desk, &web, &[&later]), Checked::Current, "it is known by the same list from then on");
    // Only that list says that it has it no more, and only when it can be read.
    has(&second, &listing(json!([{ "name": "other", "source": "./kit" }])), "Do it well.");
    assert_eq!(check(&mut desk, &web, &[&later, &of_all]), Checked::Gone(1));
    web.fail(&place, FetchFault::Network);
    assert_eq!(check(&mut desk, &web, &[&later]), Checked::Unreached(1));

    // A folder of the official repository is that plugin, not the list of all.
    let official = Web::here("codeload/anthropics/claude-plugins-official/tar.gz/HEAD");
    web.put(&official, &packed(&first, &[(LIST, &list), ("plugins/one/SKILL.md", &skill("Do it."))]));
    let page = "https://github.com/anthropics/claude-plugins-official/tree/HEAD/plugins/one";
    let one = Installed::before(Found::at_address(page, &web), &[]);
    web.urls();
    assert_eq!(check(&mut desk, &web, &[&one]), Checked::Current);
    assert_eq!(web.urls(), [official]);
}

/// Claude Code and Codex have each plugin in a folder, and in some the list of its marketplace lies beside it.
#[test]
fn a_plugin_that_another_tool_had_is_checked_by_its_folder() {
    let (web, mut desk) = (Web::default(), SourceDesk::default());
    let folder = "/me/.claude/plugins/cache/list/kit/1.0.0";
    let list = listing(json!([{ "name": "kit", "source": "./" }, { "name": "other", "source": "./other" }]));
    let has = |does: &str| web.folder(folder, &[(LIST, &list), ("SKILL.md", &skill(does))]);
    has("Do it.");
    let kept = |id: &str, name: &str| {
        let wanted = Wanted::Kept { folder: folder.to_owned(), id: id.to_owned(), name: name.to_owned() };
        Installed::before(wanted.fetch(&web), &[])
    };
    let [kit, same] = [kept("local:0a", "kit"), kept("local:0b", "kit")];
    assert_eq!(kit.facts.provenance.place, format!("{folder} · kit"));
    assert_eq!(check(&mut desk, &web, &[&kit, &same]), Checked::Current);
    has("Do it well.");
    assert_eq!(check(&mut desk, &web, &[&kit, &same]), Checked::Newer(2), "each is a package of its own");
    let later = updated(&mut desk, &web, &kit);
    assert_eq!(check(&mut desk, &web, &[&later]), Checked::Current);
    // That the folder is not there says nothing of whether there is something newer.
    let elsewhere = later.facts.provenance.source.to_string().replace("1.0.0", "0.9.0");
    let mut moved = later;
    moved.facts.provenance.source = serde_json::from_str(&elsewhere).unwrap();
    assert_eq!(check(&mut desk, &web, &[&moved]), Checked::Unreached(1));
}

#[test]
fn a_folder_has_something_newer_when_what_is_in_it_changed() {
    let (web, mut desk) = (Web::default(), SourceDesk::default());
    let manifest = |name: &str| format!("{{\"name\":\"{name}\"}}");
    let list = listing(json!([
        { "name": "design", "source": "./design" }, { "name": "notes", "source": "./notes" },
        { "name": "xcode", "source": { "source": "command", "command": "xcrun where" } },
    ]));
    let folder = |design: &str, notes: &str| {
        let [design_manifest, notes_manifest] = ["design", "notes"].map(manifest);
        web.folder(
            "/me/list",
            &[
                (LIST, &list),
                ("design/.claude-plugin/plugin.json", &design_manifest),
                ("design/skills/a/SKILL.md", design),
                ("notes/.claude-plugin/plugin.json", &notes_manifest),
                ("notes/skills/a/SKILL.md", notes),
            ],
        );
    };
    let (one, other) = (skill("Do it."), skill("Do it well."));
    folder(&one, &one);
    let Ok(Found::Market(market)) = Found::in_folder("/me/list", &web) else { panic!("a list") };
    let [design, notes, xcode] = [0, 1, 2].map(|at| Installed::before(market.take(at, &web), &[]));
    web.folder("/me/own", &[("SKILL.md", &one)]);
    let own = Installed::before(Found::in_folder("/me/own", &web), &[]);
    let all = [&design, &notes, &xcode, &own];
    web.urls();
    assert_eq!(check(&mut desk, &web, &all), Checked::Current);
    folder(&one, &other);
    assert_eq!(check(&mut desk, &web, &all), Checked::Newer(1), "what another one changed is not its own");
    assert_eq!([&design, &notes].map(|one| newer(&desk, one).map(|digest| digest.len())), [None, Some(12)]);
    updated(&mut desk, &web, &notes);
    web.folder("/me/own", &[("SKILL.md", &other)]);
    assert_eq!(check(&mut desk, &web, &[&own]), Checked::Newer(1));
    updated(&mut desk, &web, &own);
    // What the command would find now nobody knows, and it does not run for that.
    assert_eq!(web.urls(), Vec::<String>::new());

    // Of a file that holds more than this one, and of what the user typed, there is nothing newer to be had.
    web.folder("/me/own", &[("SKILL.md", &one)]);
    for source in [
        json!({ "kind": "folder", "locator": "/me/own", "entryName": "one" }),
        json!({ "kind": "created", "locator": "own" }),
    ] {
        let Ok(Found::Plugin(plugin)) = Found::in_folder("/me/own", &web) else { panic!("one plugin") };
        let mut definition = plugin.made.plugin.definition;
        definition["source"] = source;
        web.folder("/me/own", &[("SKILL.md", &other)]);
        assert_eq!(check(&mut desk, &web, &[&Installed::of(&definition)]), Checked::Current);
        web.folder("/me/own", &[("SKILL.md", &one)]);
    }
}

#[test]
fn what_a_command_finds_is_newer_with_its_marketplace_and_the_command_runs_once_it_is_wanted() {
    let (web, mut desk) = (Web::default(), SourceDesk::default());
    let [first, second] = ["0a", "0b"].map(|digits| digits.repeat(20));
    let list = listing(json!([{ "name": "xcode", "source": { "source": "command", "command": "xcrun where" } }]));
    let place = archive("me/list#HEAD");
    web.put(&place, &packed(&first, &[(LIST, &list)]));
    let Ok(Found::Market(market)) = Found::at_address("me/list", &web) else { panic!("a list") };
    let xcode = Installed::before(market.take(0, &web), &[("/ownership/authored", "somebody else")]);
    assert!(web.urls().contains(&String::from("run xcrun where")));
    assert_eq!(check(&mut desk, &web, &[&xcode]), Checked::Current);
    web.put(&place, &packed(&second, &[(LIST, &list)]));
    assert_eq!((check(&mut desk, &web, &[&xcode]), newer(&desk, &xcode)), (Checked::Newer(1), Some(&*short("0b"))));
    assert_eq!(web.urls(), [place.as_str(), place.as_str()]);
    updated(&mut desk, &web, &xcode);
    assert_eq!(web.urls(), ["run xcrun where"]);
}

#[test]
fn a_check_says_the_first_thing_there_is_to_say_once_everybody_answered() {
    let (web, mut desk) = (Web::default(), SourceDesk::default());
    let (one, other) = (skill("Do it."), skill("Do it well."));
    let [here, away] = ["/here", "/away"].map(|path| {
        web.folder(path, &[("SKILL.md", &one)]);
        Installed::before(Found::in_folder(path, &web), &[])
    });
    let listed = Here { is_from_catalog: true, ..away.here() };
    web.folder("/here", &[("SKILL.md", &other)]);
    let is = |is_newer: bool, is_withdrawn: bool| Here { offered: is_newer.then_some("2.0.0"), is_withdrawn, ..listed };
    for (catalog, says) in [
        (is(false, false), Checked::Current),
        (is(false, true), Checked::Gone(1)),
        (is(true, false), Checked::Newer(1)),
    ] {
        let (asks_catalog, asks) = desk.check([listed].into_iter(), None, None).unwrap();
        assert!(asks_catalog && asks.is_empty() && !desk.checks_others());
        assert_eq!(desk.checked(), None);
        desk.catalog_answered([catalog].into_iter());
        desk.catalog_asked();
        assert_eq!(desk.checked(), Some(says));
        // Beside something that is newer elsewhere that comes to one more, or is not worth a word.
        let (_, asks) = desk.check([listed, here.here()].into_iter(), None, None).unwrap();
        assert!(desk.checks_others());
        ask(&mut desk, &web, asks);
        assert_eq!(desk.checked(), None, "the catalogue has not answered");
        desk.catalog_answered([catalog].into_iter());
        let count = if says == Checked::Newer(1) { 2 } else { 1 };
        assert_eq!(desk.checked(), Some(Checked::Newer(count)));
    }

    // Of a catalogue that did not answer whoever asked it speaks, unless there is more to be said.
    desk.check([listed].into_iter(), None, None).unwrap();
    desk.catalog_asked();
    assert!(!desk.is_checking() && desk.checked().is_none());
    for (others, says) in [(&here, Checked::Newer(1)), (&away, Checked::Unreached(1))] {
        let (_, asks) = desk.check([listed, others.here()].into_iter(), None, None).unwrap();
        desk.catalog_asked();
        ask(&mut desk, &web, asks);
        assert_eq!(desk.checked(), Some(says));
    }
    // Nobody could ask for the other one either.
    let (_, asks) = desk.check([listed, here.here()].into_iter(), None, None).unwrap();
    desk.catalog_asked();
    asks.into_iter().for_each(|ask| assert!(heard(&mut desk, ask.lost()).is_empty()));
    assert_eq!((desk.checked(), newer(&desk, &here)), (Some(Checked::Unreached(2)), None));
}

#[test]
fn one_can_be_checked_alone_and_nobody_else_is_asked_for_it() {
    let (web, mut desk) = (Web::default(), SourceDesk::default());
    let [one, two] = ["/one", "/two"].map(|path| {
        web.folder(path, &[("SKILL.md", &skill("Do it."))]);
        let found = Installed::before(Found::in_folder(path, &web), &[]);
        web.folder(path, &[("SKILL.md", &skill("Do it well."))]);
        found
    });
    let here = || [one.here(), two.here()].into_iter();
    let (asks_catalog, asks) = desk.check(here(), None, Some(&one.key)).unwrap();
    assert!(!asks_catalog && asks.len() == 1);
    assert!(desk.is_checking() && desk.checks(&one.key) && !desk.checks(&two.key));
    ask(&mut desk, &web, asks);
    assert_eq!((desk.checked(), desk.checks(&one.key)), (Some(Checked::Newer(1)), false));
    assert!(newer(&desk, &one).is_some() && newer(&desk, &two).is_none());
    // What is installed for one project alone is looked for where that is open.
    let [own, open] = ["this", "another"].map(|id| ProjectId::new(id).unwrap());
    let key = PackageKey { scope: InstallScope::Project { project_id: own.clone() }, ..one.key.clone() };
    for (project, is_asked) in [(None, false), (Some(&open), false), (Some(&own), true)] {
        let (_, asks) = desk.check([Here { key: &key, ..one.here() }].into_iter(), project, None).unwrap();
        assert_eq!(asks.len(), usize::from(is_asked));
        desk = desk.come_back();
    }
    // One of the catalogue is asked for there and nowhere else; one the user typed nowhere.
    let listed = Here { is_from_catalog: true, ..one.here() };
    let (asks_catalog, asks) = desk.check([listed, two.here()].into_iter(), None, Some(&one.key)).unwrap();
    assert!(asks_catalog && asks.is_empty());
    desk.catalog_asked();
    assert!(!desk.is_checking() && desk.checked().is_none());
    let (asks_catalog, asks) = desk.check(here(), None, Some(&two.key)).unwrap();
    assert!(!asks_catalog);
    // The answer to a check that is over says nothing in the next one.
    let mut desk = desk.come_back();
    desk.check(here(), None, None).unwrap();
    let replies: Vec<_> = asks.into_iter().map(|ask| ask.answer(&web)).collect();
    assert!(replies.into_iter().all(|reply| heard(&mut desk, reply).is_empty()) && newer(&desk, &two).is_none());
}

#[test]
fn all_of_them_are_brought_up_to_date_one_after_the_other() {
    let (web, mut desk) = (Web::default(), SourceDesk::default());
    let all = ["/one", "/two", "/three"].map(|path| {
        web.folder(path, &[("SKILL.md", &skill("Do it."))]);
        let found = Installed::before(Found::in_folder(path, &web), &[]);
        web.folder(path, &[("SKILL.md", &skill("Do it well."))]);
        found
    });
    let [one, two, three] = &all;
    let here = || all.iter().map(Installed::here);
    assert_eq!(check(&mut desk, &web, &[one, two, three]), Checked::Newer(3));
    assert_eq!(desk.next_update(false, here()), None);
    desk.update_all([one, two].map(|it| it.key.clone()), here());
    assert_eq!(all.each_ref().map(|it| desk.updates(&it.key)), [true, true, false]);
    assert_eq!(desk.next_update(true, here()), None, "the user is asked something");
    assert_eq!(desk.next_update(false, here()), Some(one.key.clone()));
    let (asked, wanted) = desk.update(&one.key).unwrap();
    assert_eq!([one, two].map(|it| desk.updates(&it.key)), [true, true]);
    // One that does not come holds up no other.
    assert!(matches!(desk.found(asked, Err(SourceRefusal::Changed)), Came::Refused(SourceRefusal::Changed)));
    assert!(newer(&desk, one).is_some(), "it can be asked for again");
    assert_eq!(desk.next_update(false, here()), Some(two.key.clone()));
    assert_eq!((desk.next_update(false, here()), desk.updates(&two.key)), (None, false));
    // What was on its way as the page went is not begun when it comes back, and what was found is still known.
    desk.update_all([two, three].map(|it| it.key.clone()), here());
    let (late, _) = desk.update(&three.key).unwrap();
    desk.check([one.here()].into_iter(), None, None).unwrap();
    let mut desk = desk.come_back();
    assert!(!desk.is_checking() && !desk.updates(&two.key) && !desk.updates(&three.key));
    assert!(newer(&desk, three).is_some());
    assert!(matches!(desk.found(late, wanted.fetch(&web)), Came::Late));
}

/// Whoever has the marketplace now may be somebody else than who had it when the user chose from it.
#[test]
fn an_update_that_a_command_finds_waits_until_the_user_was_shown_it() {
    let (web, mut desk) = (Web::default(), SourceDesk::default());
    let place = archive("me/list#HEAD");
    let says = |digits: &str, source: Value| {
        let list = listing(json!([{ "name": "kit", "source": source }]));
        let files = [(LIST, list.as_str()), ("kit/SKILL.md", &skill("Do it."))];
        web.put(&place, &packed(&digits.repeat(20), &files));
    };
    let by = |command: &str| json!({ "source": "command", "command": command });
    let ran = || web.urls().into_iter().filter(|url| url.starts_with("run ")).collect::<Vec<_>>();
    let unseen = |command: &str| Unseen { command: command.into(), place: "https://github.com/me/list".into() };
    says("0a", json!("./kit"));
    let Ok(Found::Market(market)) = Found::at_address("me/list", &web) else { panic!("a list") };
    let kit = Installed::before(market.take(0, &web), &[("/ownership/authored", "somebody else")]);

    // It was a folder of the marketplace, and is what a command finds by now.
    says("0b", by("xcrun where"));
    assert_eq!((check(&mut desk, &web, &[&kit]), newer(&desk, &kit)), (Checked::Newer(1), Some(&*short("0b"))));
    desk.update_all([kit.key.clone()], [kit.here()].into_iter());
    assert_eq!(desk.next_update(false, [kit.here()].into_iter()), Some(kit.key.clone()));
    assert_eq!(desk.update(&kit.key), None, "the press alone runs nothing");
    assert_eq!((desk.asks(), ran()), (Some((&kit.key, &unseen("xcrun where"))), vec![]));
    desk.update_all([kit.key.clone()], [kit.here()].into_iter());
    assert_eq!(desk.next_update(false, [kit.here()].into_iter()), None, "nothing else is asked beside it");
    // They do not want that: what waits goes on, and the next press asks again.
    assert!(desk.decline() && desk.asks().is_none() && !desk.decline());
    assert_eq!(desk.next_update(false, [kit.here()].into_iter()), Some(kit.key.clone()));
    assert_eq!((desk.update(&kit.key), newer(&desk, &kit)), (None, Some(&*short("0b"))));
    // What they agree to is what they were shown, whatever a check finds meanwhile.
    says("0c", by("xcrun elsewhere"));
    assert_eq!(check(&mut desk, &web, &[&kit]), Checked::Newer(1));
    let other =
        PackageKey { scope: InstallScope::Project { project_id: ProjectId::new("this").unwrap() }, ..kit.key.clone() };
    assert!(!desk.agree(&other) && desk.agree(&kit.key) && desk.asks().is_none());
    let kit = updated(&mut desk, &web, &kit);
    assert_eq!(ran(), ["run xcrun where"]);

    // The same command goes on with one press, and another one is shown before it runs.
    says("0d", by("xcrun where"));
    assert_eq!(check(&mut desk, &web, &[&kit]), Checked::Newer(1));
    let kit = updated(&mut desk, &web, &kit);
    assert_eq!(ran(), ["run xcrun where"]);
    says("0e", by("xcrun elsewhere"));
    assert_eq!(check(&mut desk, &web, &[&kit]), Checked::Newer(1));
    assert_eq!((desk.update(&kit.key), ran()), (None, vec![]));
    assert_eq!(desk.asks(), Some((&kit.key, &unseen("xcrun elsewhere"))));
    // Whoever comes after them is not asked, and has nothing brought up to date.
    desk.update_all([kit.key.clone()], [kit.here()].into_iter());
    desk.call_off_updates();
    assert!(desk.asks().is_none() && desk.next_update(false, [kit.here()].into_iter()).is_none());
    assert_eq!(newer(&desk, &kit), Some(&*short("0e")));
}

#[test]
fn what_waits_for_its_turn_is_left_to_the_user_once_it_is_not_what_they_pressed_for() {
    let (web, mut desk) = (Web::default(), SourceDesk::default());
    let paths = ["/one", "/two", "/three", "/four"];
    let holds = |path: &str, does: &str| web.folder(path, &[("SKILL.md", &skill(does))]);
    let all = paths.map(|path| {
        holds(path, "Do it.");
        let found = Installed::before(Found::in_folder(path, &web), &[]);
        holds(path, "Do it well.");
        found
    });
    let [one, two, three, four] = &all;
    // The catalogue has the last one.
    let of_catalog = |version| Here { is_from_catalog: true, offered: Some(version), ..four.here() };
    let here = |last| [one.here(), two.here(), three.here(), of_catalog(last)].into_iter();
    assert_eq!(check(&mut desk, &web, &[one, two, three]), Checked::Newer(3));
    let shown = newer(&desk, two).unwrap().to_owned();
    let wants_all = |desk: &mut SourceDesk| desk.update_all(all.each_ref().map(|it| it.key.clone()), here("2.0.0"));
    wants_all(&mut desk);
    assert_eq!(desk.next_update(false, here("2.0.0")), Some(one.key.clone()));

    // While the first is on its way there is something newer still of the second, and the third is another one by now.
    holds("/two", "Do it better.");
    assert_eq!(check(&mut desk, &web, &[one, two, three]), Checked::Newer(3));
    let third = Installed {
        manifest: Sha256Digest::hash_bytes(b"another"),
        key: three.key.clone(),
        facts: three.facts.clone(),
    };
    let now = |last| [one.here(), two.here(), third.here(), of_catalog(last)].into_iter();
    assert_eq!(desk.next_update(false, now("3.0.0")), None, "nobody wanted these");
    assert!(all.iter().all(|it| !desk.updates(&it.key)), "nothing waits any more");
    assert!(newer(&desk, two).is_some_and(|version| version != shown), "the user can want it now");
    // What was looked for again and is the same goes on.
    wants_all(&mut desk);
    assert_eq!(check(&mut desk, &web, &[one, two, three]), Checked::Newer(3));
    let mut order = Vec::new();
    order.extend(std::iter::from_fn(|| desk.next_update(false, here("2.0.0"))));
    assert_eq!(order, all.each_ref().map(|it| it.key.clone()));
}
