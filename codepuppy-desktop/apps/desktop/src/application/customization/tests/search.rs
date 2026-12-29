//! What a search of the page finds outside the catalogue, by its presses. The answers are recorded: where those of
//! `packages/ext/test-fixtures/plugin-helper` are from is in the `provenance.json` beside each. Of the lists of the two
//! marketplaces only the plugins the words are for stand here, as they do in the recorded ones.

use codepuppy_platform::system::log_files::{LogFiles, LogPort};
use codepuppy_ui::components::{InlineNotice, Text, clear_key};
use codepuppy_ui::i18n::I18nCatalog;
use feature_customization::{SEARCH_KEY, hit_key, source_failure_key};

use super::sources::recorded;
use super::*;
use crate::application::input::tests::run_tool;

/// Our own host has every source.
pub(super) const HOST: &str = "https://github-hk.codepuppy.cn";
const FIGMA: &str = "mcp-registry:com.figma.mcp/mcp@1.0.3";
pub(super) const CONTEXT7: &str = "marketplace:claude:anthropics/claude-plugins-official#context7";
const HUB: &str = "npm:opencode-skills-hub@0.0.5";

fn claude_list() -> String {
    format!("{HOST}/raw/anthropics/claude-plugins-official/main/.claude-plugin/marketplace.json")
}

fn servers(words: &str) -> String {
    format!("{HOST}/mcp-registry/v0.1/servers?search={words}&version=latest&limit=100")
}

fn npm(words: &str) -> String {
    format!("{HOST}/npmjs/-/v1/search?text={words}%20keywords%3Aopencode-plugin&size=250&from=0")
}

fn put(desk: &Desk, url: &str, answer: &Value) {
    desk.web.put(url, answer.to_string().into_bytes());
}

/// A desk whose sources answer, with nothing where nobody put anything for the `words`.
fn desk(name: &str, words: &[&str]) -> Desk {
    let desk = Desk::new(name);
    all_answer(&desk, words);
    desk
}

/// All the sources of `desk` answer from now on, as [`desk`] says.
pub(super) fn all_answer(desk: &Desk, words: &[&str]) {
    let claude = json!({ "name": "claude-plugins-official", "plugins": [
        {
            "name": "context7",
            "description": "Upstash Context7 MCP server for up-to-date documentation lookup. Connects to Context7's \
                            hosted remote MCP server (https://mcp.context7.com/mcp) — no local Node.js or npx \
                            required — to pull version-specific documentation and code examples directly from source \
                            repositories into your LLM context. Works anonymously out of the box; set \
                            CONTEXT7_API_KEY for higher rate limits.",
            "author": { "name": "Upstash" },
            "source": "./external_plugins/context7",
        },
        {
            "name": "figma",
            "description": "Figma design platform integration.",
            "source": { "source": "url", "url": "https://github.com/figma/mcp-server-guide.git" },
        },
        {
            "name": "explanatory-output-style",
            "description": "Adds educational insights about implementation choices and codebase patterns (mimics the \
                            deprecated Explanatory output style)",
            "author": { "name": "Anthropic", "email": "support@anthropic.com" },
            "source": "./plugins/explanatory-output-style",
            "category": "learning",
            "homepage": "https://github.com/anthropics/claude-plugins-public/tree/main/plugins/explanatory-output-style",
        },
    ] });
    let codex = json!({ "name": "openai-curated", "plugins": [
        { "name": "figma", "source": { "source": "local", "path": "./plugins/figma" }, "category": "Creativity" },
    ] });
    put(desk, &claude_list(), &claude);
    put(desk, &format!("{HOST}/raw/openai/plugins/main/.agents/plugins/marketplace.json"), &codex);
    // npm answers with others when it has nothing. Here it has no more than these.
    let mut others: Value = serde_json::from_slice(&recorded("opencode/npm/empty-search.json")).unwrap();
    others["total"] = json!(others["objects"].as_array().unwrap().len());
    for words in words {
        put(desk, &npm(words), &others);
        desk.web.put(&servers(words), recorded("registry/empty-search.json"));
    }
    let figma: Value = serde_json::from_slice(&recorded("registry/figma-registry-version.json")).unwrap();
    put(desk, &servers("figma"), &json!({ "servers": [figma], "metadata": { "count": 1 } }));
}

/// What the page has from outside, each with where it is from and what it says of itself.
fn hits(rt: &Runtime<WindowShell>) -> Vec<(String, Message, String)> {
    let (hits, say) = (props_of(rt).outside.hits, I18nCatalog::new(Locale::ZhCn));
    hits.iter().map(|hit| (hit.offer.name.clone(), hit.offer.from, hit.about(&say))).collect()
}

fn from(rt: &Runtime<WindowShell>) -> Vec<Message> {
    hits(rt).into_iter().map(|(_, from, _)| from).collect()
}

/// The words of the line `key` of the page.
fn line(rt: &Runtime<WindowShell>, key: &str) -> Option<String> {
    page(rt).component::<Text>(key).map(|text| told(&text.words))
}

fn add_of(id: &str) -> String {
    format!("{}:add", hit_key(id))
}

/// The names of what is here already and fits.
fn own(rt: &Runtime<WindowShell>) -> Vec<String> {
    cards(rt, "customization/installed/all/").into_iter().map(|(_, name)| name).collect()
}

#[test]
fn what_is_found_outside_is_added_where_it_stands_and_is_known_again_after_a_start() {
    let desk = desk("search-add", &["figma", "context7", "hub"]);
    let mut rt = desk.start();
    press(&mut rt, "app/customize-connectors");
    type_text(&mut rt, SEARCH_KEY, "figma");
    assert_eq!((error(&rt), line(&rt, "customization/found-asking"), desk.installed_count()), (None, None, 0));
    assert_eq!(line(&rt, "customization/found-count").as_deref(), Some("搜索结果 · 3"));
    let [claude, codex, registry] = &hits(&rt)[..] else { panic!("{:?}", hits(&rt)) };
    let words = "figma · Figma design platform integration.";
    assert_eq!(*claude, (String::from("figma"), Message::CustomizationSourceClaude, words.to_owned()));
    assert_eq!(*codex, (String::from("figma"), Message::CustomizationSourceCodex, String::from("openai")));
    assert_eq!((registry.0.as_str(), registry.1), ("Figma MCP Server", Message::CustomizationSourceRegistry));
    // That it lets one sign in is no need of it. Once it is here it says what it asks for.
    let words = "figma.com · 连接器 · 云端 · The Figma MCP server brings ";
    assert!(registry.2.starts_with(words), "{registry:?}");

    // The record of the registry says all of it: nothing more is fetched.
    let asked = desk.web.asked.lock().unwrap().len();
    press(&mut rt, &add_of(FIGMA));
    assert_eq!((error(&rt), notice(&rt).as_deref()), (None, Some("已添加『Figma MCP Server』")));
    assert_eq!((desk.installed_count(), desk.web.asked.lock().unwrap().len()), (1, asked));
    let after = |rt: &Runtime<WindowShell>| (own(rt), from(rt), line(rt, "customization/found-count"));
    let marketplaces = vec![Message::CustomizationSourceClaude, Message::CustomizationSourceCodex];
    let expected = (vec![String::from("Figma MCP Server")], marketplaces, Some(String::from("搜索结果 · 3")));
    assert_eq!(after(&rt), expected, "its card stands in its place");
    assert_eq!(props_of(&rt).installed[0].origin.kind, Message::CustomizationSourceRegistry);
    drop(rt);

    let mut rt = desk.start();
    press(&mut rt, "app/customize-connectors");
    type_text(&mut rt, SEARCH_KEY, "figma");
    assert_eq!(after(&rt), expected);

    // A plugin of a marketplace comes with its files, and what a card opens is the page of it.
    press(&mut rt, &clear_key(SEARCH_KEY));
    assert!(props_of(&rt).search.is_empty() && page(&rt).find("customization/found-count").is_none());
    type_text(&mut rt, SEARCH_KEY, "context7");
    assert_eq!(hits(&rt)[0].2.split(" · ").next(), Some("Upstash"));
    press(&mut rt, &add_of(CONTEXT7));
    let words = "网络连接失败，请重试。";
    let refused = |rt: &Runtime<WindowShell>| props_of(rt).outside.hits[0].offer.refused.clone();
    assert_eq!(
        (refused(&rt).as_deref(), notice(&rt), desk.installed_count()),
        (Some(words), None, 1),
        "it says it there"
    );
    let archive = format!("{HOST}/codeload/anthropics/claude-plugins-official/tar.gz/refs/heads/main");
    desk.web.put(&archive, recorded("claude-selection.tar.gz"));
    press(&mut rt, &add_of(CONTEXT7));
    assert_eq!((error(&rt), notice(&rt).as_deref()), (None, Some("已添加『context7』")));
    assert_eq!((own(&rt), hits(&rt).len(), desk.installed_count()), (vec![String::from("context7")], 0, 2));
    let card = cards(&rt, "customization/installed/all/").remove(0).0;
    press(&mut rt, &open_key(&card));
    assert!(matches!(props_of(&rt).shown, Shown::Package(_)));
}

/// A desk whose page asks about a package of npm, all of which is code of its own.
pub(super) fn asked_about_code_of_npm(name: &str) -> (Desk, Runtime<WindowShell>) {
    let desk = desk(name, &["hub"]);
    let mut found: Value = serde_json::from_slice(&recorded("opencode/npm/search.json")).unwrap();
    found["total"] = json!(found["objects"].as_array().unwrap().len());
    put(&desk, &npm("hub"), &found);
    let package = format!("{HOST}/npmjs/opencode-skills-hub");
    desk.web.put(&format!("{package}/0.0.5"), recorded("opencode/npm/metadata.json"));
    desk.web.put(&format!("{package}/-/opencode-skills-hub-0.0.5.tgz"), recorded("opencode/npm/package.tgz"));
    let mut rt = desk.start();
    press(&mut rt, "app/customize-packages");
    type_text(&mut rt, SEARCH_KEY, "hub");
    assert!(from(&rt).iter().all(|from| *from == Message::CustomizationSourceNpm), "{:?}", hits(&rt));
    press(&mut rt, &add_of(HUB));
    assert_eq!((error(&rt), desk.installed_count()), (None, 0));
    assert!(page(&rt).component::<ConsentDialog>(CONSENT_KEY).is_some(), "it runs code of its own");
    (desk, rt)
}

/// A package of npm is asked about as one of the catalogue that has code of its own.
#[test]
fn one_of_npm_with_code_is_asked_about_before_it_is_here() {
    let (desk, mut rt) = asked_about_code_of_npm("search-npm");
    press(&mut rt, "customization/consent:deny");
    assert_eq!((error(&rt), desk.installed_count(), desk.npm.times()), (None, 0, 0));
}

#[test]
fn a_source_that_did_not_answer_says_so_is_looked_into_and_asked_again() {
    let desk = desk("search-again", &["figma"]);
    let answer = desk.web.files.lock().unwrap().remove(&servers("figma")).unwrap();
    let mut rt = desk.start();
    let logs = desk.compose().layout.path(LayoutKey::Logs).to_path_buf();
    let log = Arc::new(LogFiles::start(&logs, desk.clock.clone()).unwrap());
    host(&rt).runtime_diagnostics().write_to(log.clone());
    log.begin();
    press(&mut rt, "app/customize-skills");
    type_text(&mut rt, SEARCH_KEY, "figma");
    assert_eq!(from(&rt), [Message::CustomizationSourceClaude, Message::CustomizationSourceCodex]);
    let key = source_failure_key(3);
    let words = |rt: &Runtime<WindowShell>| {
        let page = page(rt);
        let notice = page.component::<InlineNotice>(&key)?;
        Some((notice.title.as_ref().map(told), told(&notice.words)))
    };
    let title = Message::CustomizationSourceRegistry.key().to_owned();
    assert_eq!(words(&rt), Some((Some(title), Message::CustomizationSourceNetwork.key().to_owned())));
    assert_eq!((failure(&rt), notice(&rt)), (None, None), "it is said at its place alone");

    press(&mut rt, &format!("{key}:diagnose"));
    let known = line(&rt, &format!("{key}:diagnosis")).unwrap();
    let at = format_iso_utc(UtcTimestamp::from_epoch_millis(NOW));
    let reference = |known: &str| known.rsplit_once("，参考号 ").map(|(_, reference)| reference.to_owned()).unwrap();
    let first = reference(&known);
    let end = format!("，记录时刻 {at}，参考号 {first}");
    assert!(known.starts_with("来源 官方 MCP，阶段 连接来源，原因 ") && known.ends_with(&end), "{known}");
    // Whoever is told that number finds it in the log of the app, which has nothing of what was looked for.
    log.settle(Duration::from_secs(20));
    let written = run_tool("/bin/sh", &["-c", "cat \"$1\"/*/main.log", "sh", logs.to_str().unwrap()], &desk.root);
    let noted = written.lines().find(|line| line.contains(&first)).unwrap_or_else(|| panic!("{written}"));
    assert!(noted.contains("extension source Registry: Connection: ") && !written.contains("figma"), "{written}");
    press(&mut rt, &format!("{key}:copy"));
    assert_eq!(rt.take_copy_request().expect("what is known of it").content().text(), known);
    settle(&mut rt);
    assert!(props_of(&rt).outside.failed[0].is_copied);
    press(&mut rt, &format!("{key}:diagnose"));
    assert_eq!(line(&rt, &format!("{key}:diagnosis")), None);

    // That it fails once more is another failure.
    press(&mut rt, &format!("{key}:again"));
    press(&mut rt, &format!("{key}:diagnose"));
    let second = reference(&line(&rt, &format!("{key}:diagnosis")).unwrap());
    assert!(!second.is_empty() && second != first, "{first} {second}");

    // It is asked for the same words once more, and nobody else is.
    desk.web.put(&servers("figma"), answer);
    let asked = |url: &str| desk.web.times(url);
    let before = (asked(&claude_list()), asked(&npm("figma")), asked(&servers("figma")));
    press(&mut rt, &format!("{key}:again"));
    assert_eq!(words(&rt), None);
    assert_eq!(
        (asked(&claude_list()), asked(&npm("figma")), asked(&servers("figma"))),
        (before.0, before.1, before.2 + 1)
    );
    assert_eq!((hits(&rt).len(), props_of(&rt).search.as_str()), (3, "figma"));
}

#[test]
fn what_one_source_has_shows_while_another_is_waited_for_and_goes_with_other_words() {
    let desk = desk("search-while", &["figma", "figmas"]);
    desk.web.stall(Some(servers("figma")));
    let mut rt = desk.start();
    press(&mut rt, "app/customize-connectors");
    let window = rt.state.window();
    let type_only = |rt: &mut Runtime<WindowShell>, text: &str| {
        assert!(host(rt).handle_ime(window, &Ime::Commit(text.to_owned()), Some(SEARCH_KEY)));
        rt.invalidate();
        rt.frame(1.0 / 60.0);
    };
    for letter in ["f", "i", "g", "m", "a"] {
        type_only(&mut rt, letter);
    }
    until(&mut rt, "the marketplaces", |rt| hits(rt).len() == 2);
    assert_eq!(line(&rt, "customization/found-asking").as_deref(), Some("正在查找 figma"));
    assert_eq!(line(&rt, "customization/found-none"), None);
    assert_eq!(
        desk.web.times(&servers("f")) + desk.web.times(&npm("figm")),
        0,
        "nobody is asked for what is still typed"
    );

    type_only(&mut rt, "s");
    assert_eq!(hits(&rt).len(), 0, "they were for the other words");
    desk.web.stall(None);
    settle(&mut rt);
    assert_eq!((hits(&rt).len(), line(&rt, "customization/found-asking")), (0, None));
    assert_eq!(line(&rt, "customization/found-none").as_deref(), Some("本次查询没有匹配条目。"));
    assert_eq!(desk.web.times(&claude_list()), 1, "a list is read once");
}

/// It is of the list the user is in, and stays while they look at one of what it finds.
#[test]
fn what_a_window_looks_for_is_not_looked_for_any_more_once_the_user_goes_elsewhere() {
    let looking = || {
        let mut page = CustomizationWindow::default();
        assert!(page.presses.sources.search_for("mail").is_some());
        page
    };
    let mut page = looking();
    page.leave().show(Shown::Written(String::from("mine")));
    assert_eq!(page.search(), "mail");
    page.go_to(None, Shown::List);
    assert_eq!((page.search(), page.shown()), ("", &Shown::List));
    let mut page = looking();
    page.go_to(Some(CustomizationChannel::Skills), Shown::List);
    assert_eq!((page.search(), page.channel()), ("", CustomizationChannel::Skills));
}
