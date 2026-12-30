//! An extension the assistant finds outside the catalogue and installs, by what its tools send
//! (`packages/ext/src/hub-tools.ts`, `codepuppy_hub_search` and `codepuppy_hub_install`) and what the user presses. The
//! sources answer as they were recorded.

use codepuppy_ui::components::Text;

use super::made::end;
use super::search::{CONTEXT7, HOST, all_answer};
use super::sources::recorded;
use super::*;

/// It is a command that runs whenever a chat begins, and nothing else.
const STYLE: &str = "marketplace:claude:anthropics/claude-plugins-official#explanatory-output-style";
const FIGMA_OF_CODEX: &str = "marketplace:codex:openai/plugins#figma";
/// A server of the registry that Docker runs, and where its image says what it holds.
const SPOTDB: &str = "mcp-registry:ai.aliengiraffe/spotdb@0.1.0";
const SPOTDB_IMAGE: &str = "https://registry-1.docker.io/v2/aliengiraffe/spotdb/manifests/0.1.0";

/// Where the plugins of a marketplace come from.
fn archive_of(repository: &str) -> String {
    format!("{HOST}/codeload/{repository}/tar.gz/refs/heads/main")
}

fn archive() -> String {
    archive_of("anthropics/claude-plugins-official")
}

/// What the assistant finds that looks for `words`.
fn finds(rt: &Runtime<WindowShell>, words: &str) -> Vec<Value> {
    let request = SourcesSearchRequest { directory: "/tmp/cp-hub-project".into(), query: words.into() };
    let HostReply::SourcesSearch(told) = ask(rt, SidecarInbound::SourcesSearch(request)) else { panic!() };
    let mut told = serde_json::to_value(told).unwrap();
    serde_json::from_value(told["result"]["candidates"].take()).unwrap()
}

/// What the engine is told to ask the user about for an install of `id`, before it does.
fn subject(rt: &Runtime<WindowShell>, id: &str) -> Value {
    let request = serde_json::from_value(json!({ "ref": id, "scope": "all-projects" })).unwrap();
    let HostReply::HubInstallSubject(told) = ask(rt, SidecarInbound::HubInstallSubject(request)) else { panic!() };
    serde_json::to_value(told).unwrap()
}

/// What the card over the composer asks about, and what it says of that.
pub(super) fn card(rt: &Runtime<WindowShell>) -> (String, String) {
    let page = page(rt);
    let target = page.component::<ApprovalTarget>("conversation/approval:target").unwrap();
    let says = page.component::<Text>("conversation/approval:scope").map(|text| told(&text.words));
    (target.target.clone().unwrap_or_default(), says.unwrap_or_default())
}

/// The assistant installs `id` as its tool does: it finds out what that is, the user is asked about it on `card` and
/// allows it, and it goes on with what it was `shown`. Comes back with the name of the install.
fn installs(
    rt: &mut Runtime<WindowShell>,
    engine: &CountingIdleEngine,
    card: &str,
    id: &str,
    beside: impl FnOnce(&Runtime<WindowShell>),
) -> String {
    let shown = subject(rt, id);
    asks_on_a_card(rt, engine, card, json!({ "id": id }));
    let mut request = install_request(id, "all-projects", "/tmp/cp-hub-project");
    request.shown = shown["referenceDigest"].as_str().map(str::to_owned);
    let asked = request.request_id.clone();
    goes_on_with(rt, engine, request);
    beside(rt);
    press(rt, "conversation/approval:allow-once");
    asked
}

/// It comes to an end, and that is `end`.
fn ends(rt: &mut Runtime<WindowShell>, asked: &str, end: &str) {
    until(rt, &format!("it is not {end}"), |rt| became(rt, asked) != "submitted");
    assert_eq!(became(rt, asked), end);
}

/// BR-07, BR-10 and AC-17 of `SPEC-plugin-helper-and-hub` for what is outside the catalogue: the user is asked about it
/// once, by what it really is, and that very thing is installed and stands with everything else they have.
#[test]
fn what_the_assistant_finds_outside_is_installed_once_the_user_allowed_it_on_its_card() {
    let (desk, engine) = (Desk::new("found-in-the-chat"), CountingIdleEngine::default());
    desk.has_a_folder();
    all_answer(&desk, &["context7"]);
    desk.web.put(&archive(), recorded("claude-selection.tar.gz"));
    let mut rt = chat_of(&desk, &engine);
    let is_here = |found: &[Value]| {
        let one = found.iter().find(|candidate| candidate["id"] == CONTEXT7).unwrap_or_else(|| panic!("{found:?}"));
        one["installed"]["enabled"].clone()
    };
    assert_eq!(is_here(&finds(&rt, "context7")), Value::Null);
    let shown = subject(&rt, CONTEXT7);
    let says = json!({
        "name": "context7", "source": "claude-marketplace", "kind": "plugin", "contents": { "connectors": 1 }
    });
    assert_eq!((&shown["subject"], desk.web.times(&archive())), (&says, 1));

    let asked = installs(&mut rt, &engine, "per_1", CONTEXT7, |rt| {
        assert_eq!(card(rt), ("context7 扩展包".into(), "来源：Claude 插件市场\n内容：1 个连接器".into()));
    });
    ends(&mut rt, &asked, "committed");
    let own = desk.ledger().installed_packages().unwrap().remove(0);
    assert_eq!(shown["referenceDigest"], own.manifest_digest.to_prefixed());
    assert_eq!((desk.installed_count(), desk.web.times(&archive())), (1, 1), "it is what was read for the card");
    let told = end(&rt, &asked);
    assert_eq!(told["displayName"], "context7");
    assert_eq!(told["installed"], json!([{ "kind": "mcp", "hostName": "context7", "sourceName": "context7" }]));
    assert_eq!(is_here(&finds(&rt, "context7")), json!(true));
    host(&rt).set_surface(rt.state.window(), Surface::Customization);
    settle(&mut rt);
    let here: Vec<_> = props_of(&rt).installed.into_iter().map(|own| (own.about.name, own.origin.kind)).collect();
    assert_eq!(here, [(String::from("context7"), Message::CustomizationSourceClaude)]);

    // Asked for once more it is there, and nobody is asked again.
    let again = ask_in_chat(&rt, install_request(CONTEXT7, "all-projects", "/tmp/cp-hub-project"));
    ends(&mut rt, &again, "was there");

    // What nobody calls and runs all the same is named before the user agrees to it.
    host(&rt).set_surface(rt.state.window(), Surface::Conversation);
    settle(&mut rt);
    let asked = installs(&mut rt, &engine, "per_2", STYLE, |rt| {
        assert_eq!(card(rt).1, "来源：Claude 插件市场\n会自动运行：1 个 hooks");
    });
    ends(&mut rt, &asked, "committed");
}

/// The tool waits for its card only so long (`packages/ext/src/policy/index.ts`), and a card about nothing in particular
/// allows nothing in particular. The install itself waits for its source, on its own.
#[test]
fn one_whose_source_takes_its_time_is_on_its_way_until_it_is_there_and_then_the_page_asks_about_it() {
    let (desk, engine) = (Desk::new("found-slowly"), CountingIdleEngine::default());
    desk.has_a_folder();
    let offer = Offer::connector(false);
    desk.web.publish(1, std::slice::from_ref(&offer));
    all_answer(&desk, &[]);
    let archive = archive_of("openai/plugins");
    desk.web.put(&archive, recorded("codex/selection.tar.gz"));
    desk.web.stall(Some(archive.clone()));
    let mut rt = chat_of(&desk, &engine);
    let asked = ask_in_chat(&rt, install_request(FIGMA_OF_CODEX, "all-projects", "/tmp/cp-hub-project"));
    until(&mut rt, "nobody asks its source", |_| desk.web.times(&archive) == 1);
    assert_eq!((became(&rt, &asked).as_str(), desk.installed_count()), ("submitted", 0));
    // Meanwhile everything else goes on.
    let id = offer.definition["id"].as_str().unwrap();
    let other = installs_from_the_catalogue(&mut rt, &engine, id);
    until(&mut rt, "the other one waits for it", |rt| became(rt, &other) == "committed");
    assert_eq!(became(&rt, &asked), "submitted");

    desk.web.stall(None);
    ends(&mut rt, &asked, "consent-required");
    host(&rt).set_surface(rt.state.window(), Surface::Customization);
    settle(&mut rt);
    let requested = props_of(&rt).requested.unwrap();
    assert_eq!((requested.name.as_str(), requested.runs_code), ("figma", false));
    assert_eq!(requested.notes, [".app.json · 应用编号未能解析为可连接的服务"], "of what is not there it says so");
    press(&mut rt, "customization/request:allow");
    assert_eq!((error(&rt), became(&rt, &asked).as_str(), desk.installed_count()), (None, "committed", 2));
}

/// The same for one of the catalogue, whose files are not waited for.
fn installs_from_the_catalogue(rt: &mut Runtime<WindowShell>, engine: &CountingIdleEngine, id: &str) -> String {
    asks_on_a_card(rt, engine, "per_other", json!({ "id": id }));
    let request = install_request(id, "all-projects", "/tmp/cp-hub-project");
    let asked = request.request_id.clone();
    goes_on_with(rt, engine, request);
    press_only(rt, "conversation/approval:allow-once");
    asked
}

/// That a source did not answer is not that it has no such thing. Whoever asks again asks the source again.
#[test]
fn what_does_not_come_is_told_as_that_and_comes_when_it_is_asked_for_again() {
    let (desk, engine) = (Desk::new("found-unreachable"), CountingIdleEngine::default());
    desk.has_a_folder();
    all_answer(&desk, &[]);
    let mut rt = chat_of(&desk, &engine);
    let gone = CONTEXT7.replace("context7", "gone");
    assert_eq!(subject(&rt, &gone)["code"], "unknown_entry");
    let asked = ask_in_chat(&rt, install_request(&gone, "all-projects", "/tmp/cp-hub-project"));
    ends(&mut rt, &asked, "unknown-id");

    // Its list says what it is called. The card asks by that, and says no more than anybody knows.
    let named = json!({ "name": "context7", "source": "claude-marketplace", "kind": "plugin" });
    assert_eq!(subject(&rt, CONTEXT7)["subject"], named);
    let asked = installs(&mut rt, &engine, "per_1", CONTEXT7, |_| ());
    ends(&mut rt, &asked, "source-unreachable");
    assert_eq!(desk.installed_count(), 0);
    let asked = installs(&mut rt, &engine, "per_2", CONTEXT7, |_| {
        desk.web.put(&archive(), recorded("claude-selection.tar.gz"));
    });
    ends(&mut rt, &asked, "committed");
    assert_eq!(desk.installed_count(), 1);
}

/// `shownCovers` of `packages/ui-mac/src/main/plugin-sources.ts`: what turns out to go further than its card could say is
/// not what the user allowed. The next card says it.
#[test]
fn what_goes_further_than_its_card_said_is_not_installed_before_a_card_says_so() {
    let (desk, engine) = (Desk::new("found-further"), CountingIdleEngine::default());
    desk.has_a_folder();
    all_answer(&desk, &["spotdb"]);
    let record = format!("{HOST}/mcp-registry/v0.1/servers/ai.aliengiraffe%2Fspotdb/versions/0.1.0");
    desk.web.put(&record, recorded("registry/spotdb-registry-version.json"));
    let mut rt = chat_of(&desk, &engine);
    assert_eq!(subject(&rt, SPOTDB)["subject"]["connects"], Value::Null, "nobody can say what its image is");
    let asked = installs(&mut rt, &engine, "per_1", SPOTDB, |rt| {
        assert_eq!(card(rt).1, "来源：官方 MCP");
        desk.web.put(SPOTDB_IMAGE, b"{}".to_vec());
    });
    ends(&mut rt, &asked, "source-changed");
    assert_eq!(desk.installed_count(), 0);

    let asked = installs(&mut rt, &engine, "per_2", SPOTDB, |rt| {
        let runs = "它会用 Docker 运行 docker.io/aliengiraffe/spotdb:0.1.0";
        assert_eq!(card(rt).1, format!("来源：官方 MCP\n内容：1 个连接器\n{runs}"));
    });
    ends(&mut rt, &asked, "committed");
    assert_eq!(desk.installed_count(), 1);
}
