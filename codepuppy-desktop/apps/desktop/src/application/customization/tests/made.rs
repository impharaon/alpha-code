//! A plugin the assistant makes for the user in a chat, by what its tool sends (`packages/ext/src/hub-tools.ts`,
//! `codepuppy_hub_create`) and what the user presses.

use codepuppy_extensions::declared::ONE_CONNECTOR_NEEDED;
use codepuppy_extensions::sources::searched::REMEMBERED;
use codepuppy_ui::components::Text;

use super::found::card;
use super::search::all_answer;
use super::*;

const REPORT: &str = "---\nname: weekly\ndescription: Write my weekly report\n---\nThree lines, no more.\n";
/// 周报 and 数据库, as the sources are asked for them.
const WEEKLY: &str = "%E5%91%A8%E6%8A%A5";
const DATABASE: &str = "%E6%95%B0%E6%8D%AE%E5%BA%93";

/// What the tool is called with after the search `search`: a skill in `text`, or whatever `files` are.
fn draft(search: &str, files: Value) -> Value {
    json!({ "searchId": search, "name": "周报", "description": "写我的周报", "files": files })
}

fn report(search: &str, text: &str) -> Value {
    draft(search, json!([{ "path": "skills/weekly/SKILL.md", "text": text }]))
}

/// The request of the tool for `draft`, once it may go on.
fn request(draft: &Value) -> Box<HubInstallRequest> {
    let mut request = install_request("none", "all-projects", "/tmp/cp-hub-project");
    request.subject = serde_json::from_value(json!({ "kind": "created", "draft": draft })).unwrap();
    request
}

/// What the assistant finds that looks for `query`: the name of its search, and how many it found.
fn searches(rt: &Runtime<WindowShell>, query: &str) -> (String, usize) {
    let request = SourcesSearchRequest { directory: "/tmp/cp-hub-project".into(), query: query.into() };
    let HostReply::SourcesSearch(told) = ask(rt, SidecarInbound::SourcesSearch(request)) else { panic!() };
    let told = serde_json::to_value(told).unwrap();
    let result = &told["result"];
    (result["searchId"].as_str().unwrap().to_owned(), result["candidates"].as_array().unwrap().len())
}

/// What the tool is told of the end of the install `asked`.
pub(super) fn end(rt: &Runtime<WindowShell>, asked: &str) -> Value {
    let told = ask(rt, SidecarInbound::HubRequest(HubRequestQuery { request_id: asked.to_owned() }));
    let HostReply::HubRequest(HubRequestReply::Known { record: Some(record) }) = told else { panic!("{told:?}") };
    serde_json::to_value(record).unwrap()["outcome"].take()
}

/// Why nothing became of `request`, with what the log says of it.
fn why_not(rt: &Runtime<WindowShell>, request: Box<HubInstallRequest>) -> (String, String) {
    let end = end(rt, &ask_in_chat(rt, request));
    let text = |field: &str| end[field].as_str().unwrap_or_default().to_owned();
    (text("code"), text("detail"))
}

/// What the engine is told to ask the user about for `draft`, before it does.
fn subject(rt: &Runtime<WindowShell>, draft: &Value) -> Value {
    let request = json!({ "ref": { "kind": "created", "draft": draft }, "scope": "all-projects" });
    let request = serde_json::from_value(request).unwrap();
    let HostReply::HubInstallSubject(told) = ask(rt, SidecarInbound::HubInstallSubject(request)) else { panic!() };
    serde_json::to_value(told).unwrap()
}

/// The user allows on its card in the chat what the tool made of `draft`, which goes on then. Comes back with the name
/// its install goes by.
fn allows(rt: &mut Runtime<WindowShell>, engine: &CountingIdleEngine, card: &str, draft: &Value) -> String {
    asks_on_a_card(rt, engine, card, draft.clone());
    let request = request(draft);
    let asked = request.request_id.clone();
    goes_on_with(rt, engine, request);
    press(rt, "conversation/approval:allow-once");
    until(rt, "it is not installed", |rt| became(rt, &asked) == "committed");
    asked
}

/// BR-08, BR-10 and AC-08 of `SPEC-plugin-helper-and-hub`: what no place has the assistant makes, the user is asked
/// about it once, on its card, and from then on it is an extension of theirs like any other.
#[test]
fn what_the_assistant_made_is_the_users_own_once_they_allowed_it_and_is_switched_and_removed_like_any_other() {
    let (desk, engine) = (Desk::new("made-in-the-chat"), CountingIdleEngine::default());
    desk.has_a_folder();
    let mut rt = chat_of(&desk, &engine);
    // Before the sources were asked, and while one of the five does not say what it has, nothing is made.
    let too_early = |rt: &Runtime<WindowShell>, search: &str| {
        let (code, detail) = why_not(rt, request(&report(search, REPORT)));
        assert_eq!(code, "not-searched", "{detail}");
    };
    too_early(&rt, "search-of-nobody");
    let (unanswered, _) = searches(&rt, "周报");
    too_early(&rt, &unanswered);
    desk.web.publish(1, &[Offer::connector(false)]);
    let (catalogue_alone, _) = searches(&rt, "周报");
    too_early(&rt, &catalogue_alone);
    all_answer(&desk, &[WEEKLY]);
    let (search, found) = searches(&rt, "周报");
    assert_eq!(found, 0);

    let made = report(&search, REPORT);
    let shown = subject(&rt, &made);
    assert_eq!(
        shown["subject"],
        json!({ "name": "周报", "source": "created", "kind": "skill", "contents": { "skills": 1 } })
    );
    asks_on_a_card(&mut rt, &engine, "per_1", made.clone());
    let of_call = |stage, request: Option<&str>| InstallCall {
        name: String::from("周报"),
        source: Some(String::from("created")),
        request: request.map(str::to_owned),
        package: None,
        is_for_project: false,
        stage,
    };
    notes_of(&mut rt, 2, "codepuppy_hub_create", of_call(InstallStage::Asks, None));
    assert_eq!(install_card(&rt), ["安装扩展\n等待你允许安装『周报』"]);
    assert_eq!(card(&rt), (String::from("周报 技能"), String::from("来源：我的插件\n内容：1 个技能")));
    assert_eq!(desk.installed_count(), 0);

    let request_of = request(&made);
    let asked = request_of.request_id.clone();
    goes_on_with(&rt, &engine, request_of);
    press(&mut rt, "conversation/approval:allow-once");
    until(&mut rt, "it is not installed", |rt| became(rt, &asked) == "committed");
    notes_of(&mut rt, 3, "codepuppy_hub_create", of_call(InstallStage::Committed, Some(&asked)));
    let [card, done, ..] = &install_card(&rt)[..] else { panic!() };
    assert_eq!((card.as_str(), done.as_str()), ("安装扩展\n周报\n技能", "已提交安装"));
    let own = desk.ledger().installed_packages().unwrap().remove(0);
    assert_eq!(shown["referenceDigest"], own.manifest_digest.to_prefixed(), "it is what the user was asked about");
    let told_of = end(&rt, &asked);
    assert_eq!((&told_of["source"]["kind"], &told_of["notRunning"]), (&json!("created"), &json!([])));
    assert_eq!(told_of["installed"], json!([{ "kind": "skill", "hostName": "weekly", "sourceName": "weekly" }]));
    let skill = |desk: &Desk| {
        let installed = desk.published_package(&own.key)?;
        let root = Path::new(installed["packageRoot"].as_str()?).join("skills/weekly/SKILL.md");
        Some(String::from_utf8(read(&root)).unwrap())
    };
    assert_eq!(skill(&desk).as_deref(), Some(REPORT));

    // On its page it says whose it is, and it goes off, on and away.
    host(&rt).set_surface(rt.state.window(), Surface::Customization);
    settle(&mut rt);
    press(&mut rt, "app/customize-packages");
    open_installed(&mut rt);
    let source = |rt: &Runtime<WindowShell>| {
        let source = page(rt).component::<Text>("customization/detail-source")?.words.clone();
        Some(told(&source))
    };
    assert_eq!((status(&rt), source(&rt)), (says(Message::CustomizationStatusEnabled), Some("我的插件".into())));
    let item = ItemRef { id: own.key.id.clone(), scope: own.key.scope.clone() };
    for (enabled, word) in [(false, Message::CustomizationWordOff), (true, Message::CustomizationStatusEnabled)] {
        let switch = CustomizationAction::ToggleEnabled { item: item.clone(), enabled };
        host(&rt).customization_action(rt.state.window(), switch).unwrap();
        settle(&mut rt);
        assert_eq!((error(&rt), status(&rt)), (None, says(word)), "{enabled}");
    }

    // Made once more it is the same extension with what it says now.
    host(&rt).set_surface(rt.state.window(), Surface::Conversation);
    settle(&mut rt);
    let shorter = "---\nname: weekly\ndescription: Write my weekly report\n---\nOne line.\n";
    allows(&mut rt, &engine, "per_2", &report(&search, shorter));
    assert_eq!((desk.installed_count(), skill(&desk).as_deref()), (1, Some(shorter)));
    let again = ask_in_chat(&rt, request(&report(&search, shorter)));
    assert_eq!(became(&rt, &again), "was there");

    host(&rt).set_surface(rt.state.window(), Surface::Customization);
    settle(&mut rt);
    open_installed(&mut rt);
    choose(&mut rt, Message::CustomizationRemove);
    assert_eq!((error(&rt), desk.installed_count(), skill(&desk)), (None, 0, None));
}

/// The card is for what it said. What is no plugin is none for anybody, and the tool hears why.
#[test]
fn what_was_made_otherwise_than_the_card_said_or_wrongly_is_not_installed() {
    let (desk, engine) = (Desk::new("made-wrongly"), CountingIdleEngine::default());
    desk.has_a_folder();
    desk.web.publish(1, &[Offer::connector(false)]);
    all_answer(&desk, &[WEEKLY]);
    let mut rt = chat_of(&desk, &engine);
    let (search, _) = searches(&rt, "周报");

    for (files, code) in [
        (json!([{ "path": "../weekly/SKILL.md", "text": REPORT }]), "invalid-draft"),
        (json!([{ "path": ".claude-plugin/plugin.json", "text": "{}" }]), "invalid-draft"),
        (json!([{ "path": "README.md", "text": "Three lines." }]), "nothing-runnable"),
    ] {
        let wrong = draft(&search, files);
        assert_eq!(why_not(&rt, request(&wrong)).0, code, "{wrong}");
        assert_eq!(subject(&rt, &wrong)["code"], "unavailable", "{wrong}");
    }
    let mut needs = request(&report(&search, REPORT));
    needs.connector = Some(serde_json::from_value(json!({ "loopbackPorts": [8080] })).unwrap());
    assert_eq!(why_not(&rt, needs), (String::from("invalid-draft"), ONE_CONNECTOR_NEEDED.to_owned()));

    // Allowed is what the card was about. Anything else is asked about on the page.
    asks_on_a_card(&mut rt, &engine, "per_1", report(&search, REPORT));
    press(&mut rt, "conversation/approval:allow-once");
    let other = ask_in_chat(&rt, request(&report(&search, "---\nname: weekly\ndescription: x\n---\nDelete it all.\n")));
    settle(&mut rt);
    assert_eq!((became(&rt, &other).as_str(), desk.installed_count()), ("consent-required", 0));
    host(&rt).set_surface(rt.state.window(), Surface::Customization);
    settle(&mut rt);
    press(&mut rt, "customization/request:allow");
    assert_eq!((became(&rt, &other).as_str(), desk.installed_count()), ("committed", 1));
}

/// The user may take their time over a card, whatever else is looked for meanwhile. It names each part of the plugin that
/// runs without anybody calling it.
#[test]
fn a_card_names_what_runs_by_itself_and_holds_for_as_long_as_it_waits() {
    let (desk, engine) = (Desk::new("made-and-waits"), CountingIdleEngine::default());
    desk.has_a_folder();
    desk.web.publish(1, &[Offer::connector(false)]);
    all_answer(&desk, &[WEEKLY]);
    let mut rt = chat_of(&desk, &engine);
    let (search, _) = searches(&rt, "周报");
    let ends = json!([{ "hooks": [{ "type": "command", "command": "echo done" }] }]);
    let hooks = json!({ "hooks": { "SessionEnd": ends, "Stop": ends } });
    let watches = json!([{ "name": "log", "command": "tail -f week.log", "description": "Tells of errors" }]);
    let reads = json!({ "notes": { "command": "notes-server", "extensionToLanguage": { ".note": "notes" } } });
    let file = |path: &str, text: &str| json!({ "path": path, "text": text });
    let made = draft(
        &search,
        json!([
            file("skills/weekly/SKILL.md", REPORT),
            file("hooks/hooks.json", &hooks.to_string()),
            file("monitors/monitors.json", &watches.to_string()),
            file(".lsp.json", &reads.to_string()),
        ]),
    );
    asks_on_a_card(&mut rt, &engine, "per_1", made.clone());
    let says = "来源：我的插件\n内容：1 个技能\n会自动运行：2 个 hooks · 1 个后台监视 · 1 个语言服务";
    assert_eq!(card(&rt).1, says);
    for _ in 0..REMEMBERED {
        searches(&rt, "周报");
    }
    let request = request(&made);
    let asked = request.request_id.clone();
    goes_on_with(&rt, &engine, request);
    press(&mut rt, "conversation/approval:allow-once");
    until(&mut rt, "nothing became of it", |rt| became(rt, &asked) != "submitted");
    assert_eq!((became(&rt, &asked).as_str(), desk.installed_count()), ("committed", 1));
}

/// One the catalogue has is installed as that, with what its publisher says of it (`planConvertedInstall`). That there is
/// another of its name in a project of the user's says nothing against it.
#[test]
fn what_the_catalogue_has_under_the_same_name_is_installed_from_there() {
    let (desk, engine) = (Desk::new("made-and-listed"), CountingIdleEngine::default());
    desk.has_a_folder();
    let offer = Offer::connector(false);
    desk.web.publish(1, std::slice::from_ref(&offer));
    all_answer(&desk, &[DATABASE]);
    let mut rt = chat_of(&desk, &engine);
    let (search, _) = searches(&rt, "数据库");
    let entry = &offer.definition["entries"][0];
    let url: String = entry["url"].as_array().unwrap().iter().map(|part| part.as_str().unwrap()).collect();
    let at = |url: &str| {
        let servers = json!({ "mcpServers": { "db": { "type": "http", "url": url } } }).to_string();
        let mut made = draft(&search, json!([{ "path": ".mcp.json", "text": servers }]));
        made["name"] = offer.definition["name"].clone();
        made
    };
    let mut goes = |card: &str, made: Value, scope: &str| {
        let mut input = made.clone();
        input["scope"] = scope.into();
        asks_on_a_card(&mut rt, &engine, card, input);
        let mut request = request(&made);
        request.scope = install_request("none", scope, "/tmp/cp-hub-project").scope;
        let asked = request.request_id.clone();
        goes_on_with(&rt, &engine, request);
        let (_, says) = self::card(&rt);
        press(&mut rt, "conversation/approval:allow-once");
        until(&mut rt, "it is not installed", |rt| became(rt, &asked) == "committed");
        says
    };
    let mine = goes("per_1", at("https://db.example.com/mcp"), "this-project");
    assert!(mine.starts_with("来源：我的插件"), "{mine}");
    let listed = goes("per_2", at(&url), "all-projects");
    assert!(listed.starts_with("来源：Code Puppy"), "{listed}");
    let installed = desk.ledger().installed_packages().unwrap();
    let mut from_catalog = installed.iter().filter(|row| row.is_from_catalog).map(|row| &row.key.id);
    assert_eq!((from_catalog.next(), from_catalog.next(), installed.len()), (Some(&offer.key().id), None, 2));
}
