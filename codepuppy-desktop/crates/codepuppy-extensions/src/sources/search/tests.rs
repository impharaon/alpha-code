//! What the sources answered when they were asked (`packages/ext/test-fixtures/plugin-helper`; its `provenance.json` files
//! say from where and when), and the forms of an answer that these do not have.

use codepuppy_contracts::entities::{AccountEpoch, SessionId};

use super::super::archive::{Unpacked, unpack};
use super::super::market::LISTS;
use super::super::searched::{Installed, REMEMBERED, SearchedSources, Searches, SourceSaid, candidates};
use super::super::tests::{CLAUDE, CODEX, HUB, HUB_SAYS, RELAY, Web};
use super::super::{Kept, LARGEST_FOLDER, Plugin};
use super::*;
use crate::catalog::CatalogPackage;
use crate::catalog_shelf::CatalogShelf;
use crate::chat_install::{AskedInstall, ChatInstallFailure, InstallCard};
use crate::conversion::plugin::Node;
use crate::definition::PackageDefinition;
use crate::own_plugin::Draft;
use crate::to_install::Here;

const AT: UtcTimestamp = UtcTimestamp::from_epoch_millis(1_766_275_200_000);
const CLAUDE_LIST: &str = "raw/anthropics/claude-plugins-official/main/.claude-plugin/marketplace.json";
const CODEX_LIST: &str = "raw/openai/plugins/main/.agents/plugins/marketplace.json";
const SKILLS: &[u8] =
    include_bytes!("../../../../../../packages/ext/test-fixtures/plugin-helper/opencode/npm/search.json");

macro_rules! registry {
    ($name:literal) => {
        serde_json::from_str::<Value>(include_str!(concat!(
            "../../../../../../packages/ext/test-fixtures/plugin-helper/registry/",
            $name,
            ".json"
        )))
        .unwrap()
    };
}

/// The page of our own host that has `path`.
fn here(path: &str) -> String {
    format!("{RELAY}/{path}")
}

/// Where npm is asked for `words`, from the place `from` on, and the registry.
fn npm(words: &str, from: usize) -> String {
    here(&format!("npmjs/-/v1/search?text={words}%20keywords%3Aopencode-plugin&size=250&from={from}"))
}

fn servers(words: &str) -> String {
    here(&format!("mcp-registry/v0.1/servers?search={words}&version=latest&limit=100"))
}

fn put(web: &Web, url: &str, content: &Value) {
    web.put(url, content.to_string().as_bytes());
}

fn list(ecosystem: Ecosystem) -> Vec<u8> {
    let packed = if ecosystem == Ecosystem::Codex { CODEX } else { CLAUDE };
    let (_, path) = LISTS.into_iter().find(|(own, _)| *own == ecosystem).unwrap();
    let Unpacked { mut tree, .. } = unpack(packed, LARGEST_FOLDER).unwrap();
    let Some(Node::File { content, .. }) = tree.remove(path) else { panic!("no list") };
    content
}

/// The sources as they answered: both lists, and nothing for any words that nobody put there.
fn sources(words: &str) -> Web {
    let web = Web::default();
    web.put(&here(CLAUDE_LIST), &list(Ecosystem::Claude));
    web.put(&here(CODEX_LIST), &list(Ecosystem::Codex));
    put(&web, &npm(words, 0), &json!({ "objects": [], "total": 0, "time": "" }));
    put(&web, &servers(words), &registry!("empty-search"));
    web
}

/// What is asked next, now that this came at [`AT`]. What a source failed at is written down by its own words.
fn take_in(search: &mut Search, answered: Answered) -> Vec<Query> {
    search.take_in(answered, AT, &|what| format!("[{what}]"))
}

/// Asks for all of `queries` and for what comes after them.
fn run(search: &mut Search, queries: impl IntoIterator<Item = Query>, web: &Web) {
    let mut queries: Vec<Query> = queries.into_iter().collect();
    while !queries.is_empty() {
        let answered: Vec<Answered> = queries.into_iter().map(|query| query.answer(web)).collect();
        queries = answered.into_iter().flat_map(|answered| take_in(search, answered)).collect();
    }
}

fn found(words: &str, web: &Web) -> Search {
    let (mut search, query) = Search::of(words);
    run(&mut search, query, web);
    search
}

fn ids(search: &Search) -> Vec<&str> {
    search.hits().map(|hit| hit.found.id.as_str()).collect()
}

fn failed(search: &Search) -> Vec<(Outside, &SourceRefusal)> {
    search.failed().map(|(from, failed)| (from, &failed.why)).collect()
}

fn taken(hit: &Hit, web: &Web) -> Result<Plugin, SourceRefusal> {
    match hit.take(web)? {
        Found::Plugin(plugin) => {
            plugin.made.plugin.clone().accept().unwrap();
            assert_eq!(
                plugin.made.plugin.definition["id"],
                hit.found.package.as_str(),
                "it is installed as it was shown"
            );
            Ok(*plugin)
        }
        Found::Market(_) => panic!("a list"),
    }
}

// ── When and whom ───────────────────────────────────────────────────────────────────────────

#[test]
fn every_source_is_asked_for_the_words_alone_once_they_stay_the_same() {
    let web = Web::default();
    let (mut search, query) = Search::of(" Skills & more ");
    assert!(search.is_asking() && !search.is_whole());
    let answered = query.unwrap().answer(&web);
    assert_eq!((web.urls(), web.went_by()), (Vec::new(), Duration::from_millis(250)));
    let queries = take_in(&mut search, answered);
    assert_eq!(queries.len(), 4);
    run(&mut search, queries, &web);
    // Our own host is asked for each, and then where it is at home.
    let words = "Skills%20%26%20more";
    let asked = [
        (
            here(CLAUDE_LIST),
            String::from(
                "https://raw.githubusercontent.com/anthropics/claude-plugins-official/main/.claude-plugin/marketplace.json",
            ),
        ),
        (
            here(CODEX_LIST),
            String::from("https://raw.githubusercontent.com/openai/plugins/main/.agents/plugins/marketplace.json"),
        ),
        (npm(words, 0), npm(words, 0).replace(&here("npmjs"), "https://registry.npmjs.org")),
        (servers(words), servers(words).replace(&here("mcp-registry"), "https://registry.modelcontextprotocol.io")),
    ];
    assert_eq!(web.urls(), asked.into_iter().flat_map(|(here, home)| [here, home]).collect::<Vec<_>>());
    let network = SourceRefusal::Fetch(FetchFault::Network);
    assert_eq!(failed(&search), Outside::ALL.map(|from| (from, &network)));
    assert!(!search.is_asking() && !search.is_whole());

    let (nothing, query) = Search::of("  ");
    assert!(query.is_none() && !nothing.is_asking() && !nothing.is_whole());
}

#[test]
fn what_nobody_looks_for_any_more_is_not_asked() {
    let web = Web::default();
    let (mut search, first) = Search::of("fig");
    let second = search.turn_to("figma").unwrap();
    // The page before the last sign was typed lets go at once.
    let first = first.unwrap().answer(&web);
    assert_eq!(web.went_by(), Duration::ZERO);
    assert_eq!(take_in(&mut search, first).len(), 0);
    assert!(search.is_asking(), "the words that were typed since are looked for");
    // A blank more or less changes nothing.
    assert!(search.turn_to("figma ").is_none());
    assert_eq!((search.typed(), search.words()), ("figma ", "figma"));
    let queries = take_in(&mut search, second.answer(&web));
    assert_eq!(queries.len(), 4);
    let late = queries.first().cloned().unwrap().answer(&sources("figma"));
    assert_eq!(search.turn_to("").map(|query| query.words), None);
    assert!(!search.is_asking());
    for query in queries {
        let answered = query.answer(&web);
        assert_eq!(take_in(&mut search, answered).len(), 0);
    }
    assert_eq!(web.urls(), Vec::<String>::new());
    // One that was asked for in time and comes too late.
    take_in(&mut search, late);
    assert_eq!((ids(&search), failed(&search)), (Vec::new(), Vec::new()));
}

#[test]
fn words_that_are_all_there_are_looked_for_at_once() {
    let web = sources("figma");
    let (mut search, queries) = Search::at_once(" figma ");
    assert_eq!((queries.len(), search.words(), search.is_asking()), (4, "figma", true));
    run(&mut search, queries, &web);
    assert_eq!((web.went_by(), ids(&search).len(), search.is_whole()), (Duration::ZERO, 2, true));

    // Whoever looks for nothing in particular is told of all there is.
    let web = sources("");
    put(&web, &servers(""), &registry!("github-registry-search"));
    let (mut search, queries) = Search::at_once(" ");
    run(&mut search, queries, &web);
    let told: Vec<_> = search.told().map(|told| (told.found > 0, told.is_whole())).collect();
    assert_eq!(told, [(true, true), (true, true), (false, true), (true, true)]);
}

// ── What is found ───────────────────────────────────────────────────────────────────────────

#[test]
fn a_hit_says_who_publishes_it_where_it_runs_and_what_it_wants() {
    let web = sources("figma");
    let recorded = [registry!("figma-registry-version"), registry!("figma-context-registry-version")];
    put(&web, &servers("figma"), &json!({ "servers": recorded, "metadata": { "count": 2 } }));
    let search = found("figma", &web);
    assert!(search.is_whole());
    assert_eq!(
        ids(&search),
        [
            "marketplace:claude:anthropics/claude-plugins-official#figma",
            "marketplace:codex:openai/plugins#figma",
            "mcp-registry:com.figma.mcp/mcp@1.0.3",
            "mcp-registry:io.github.GLips/Figma-Context-MCP@0.13.2",
        ]
    );
    let said = |hit: &Hit| {
        let found = &hit.found;
        let who = found.publisher.clone().unwrap();
        (found.from, found.shown.name.clone(), who, found.is_hosted, found.needs_key, found.version.clone())
    };
    let github = |account: &str| Author::GitHub(account.to_owned());
    let (figma, context) = (String::from("figma"), String::from("io.github.GLips/Figma-Context-MCP"));
    let own = String::from("Figma MCP Server");
    assert_eq!(
        search.hits().map(|hit| said(hit)).collect::<Vec<_>>(),
        [
            // Its files say what is in it, and nobody has them yet. Who keeps its repository made it, where the list does
            // not say who did.
            (SourceKind::ClaudeMarket, figma.clone(), github("figma"), None, false, None),
            (SourceKind::CodexMarket, figma, github("openai"), None, false, None),
            (
                SourceKind::Registry,
                own,
                Author::Domain(String::from("figma.com")),
                Some(true),
                false,
                Some(String::from("1.0.3"))
            ),
            (SourceKind::Registry, context, github("GLips"), Some(false), true, Some(String::from("0.13.2"))),
        ]
    );
    let hits: Vec<_> = search.hits().collect();
    assert!(hits.iter().all(|hit| hit.facts.is_some() == (hit.found.from == SourceKind::Registry)));
    assert_eq!(hits[3].facts.as_ref().unwrap().keys, ["FIGMA_API_KEY"]);
    // Each is a package of its own, and the same one in every version.
    let packages: BTreeSet<_> = hits.iter().map(|hit| hit.found.package.as_str()).collect();
    assert_eq!(packages.len(), 4);

    // An author the list names, an image, keys a server does without, and a record this app can do nothing with.
    assert_eq!(
        found("context7", &sources("context7")).hits().next().unwrap().found.publisher,
        Some(Author::Named("Upstash".into()))
    );
    let mut useless = registry!("playwright-registry-version");
    useless["server"]["packages"][0]["registryType"] = "nuget".into();
    let recorded = [registry!("spotdb-registry-version"), registry!("pypi-registry-version"), useless];
    let web = sources("a");
    put(&web, &servers("a"), &json!({ "servers": recorded, "metadata": {} }));
    let search = found("a", &web);
    let of_registry: Vec<_> = search.hits().filter(|hit| hit.found.from == SourceKind::Registry).collect();
    let said = |hit: &Arc<Hit>| (hit.found.image.clone(), hit.found.needs_key, hit.found.is_hosted);
    assert_eq!(
        of_registry.iter().map(|hit| said(hit)).collect::<Vec<_>>(),
        [
            (Some(String::from("docker.io/aliengiraffe/spotdb:0.1.0")), false, Some(false)),
            (None, false, Some(false)),
            (None, false, None),
        ]
    );
    assert_eq!(taken(of_registry[2], &web).unwrap_err(), SourceRefusal::Nothing);
}

/// `searchSources` ranked so. npm says of most packages that a service published them, and of all who keeps them.
#[test]
fn the_best_of_a_source_comes_first_and_what_does_not_fit_not_at_all() {
    let mut page: Value = serde_json::from_slice(SKILLS).unwrap();
    page["total"] = 15.into();
    let web = sources("Skills");
    put(&web, &npm("Skills", 0), &page);
    let search = found("Skills", &web);
    let of_npm: Vec<_> = search.hits().filter(|hit| hit.found.from == SourceKind::Npm).collect();
    assert_eq!(of_npm.len(), 15);
    assert_eq!(of_npm[0].found.name, "@dijkspicy/skills", "it is called so");
    assert_eq!(
        of_npm[1].found.id, "npm:opencode-skills-collection@4.1.47",
        "a word of its name, and the first of them there"
    );
    let who = |name: &str| of_npm.iter().find(|hit| hit.found.name == name).unwrap().found.publisher.clone();
    let named = |name: &str| Some(Author::Named(name.to_owned()));
    assert_eq!(who("opencode-skills-hub"), named("arkaneman"), "not `GitHub Actions`");
    assert_eq!(who("claude-smart"), named("david20267"));
    let of_claude = search.hits().filter(|hit| hit.found.from == SourceKind::ClaudeMarket);
    let of_claude: Vec<_> = of_claude.map(|hit| hit.found.name.as_str()).collect();
    assert_eq!((of_claude.len(), of_claude[0]), (93, "amd-skills"));

    // npm answers with everything it has, whatever the words are.
    let web = sources("tasks");
    put(&web, &npm("tasks", 0), &page);
    assert!(found("tasks", &web).hits().all(|hit| hit.found.from != SourceKind::Npm));
}

#[test]
fn what_of_a_list_cannot_be_read_or_had_is_counted_and_the_rest_shows() {
    let web = sources("kit");
    let source = json!({ "source": "url", "url": "https://git.example.com/me/kit" });
    let list = json!({ "plugins": [{ "name": "kit", "source": source }, { "name": "other", "source": source },
                                    { "name": "my-kit", "source": "./kit" }] });
    put(&web, &here(CLAUDE_LIST), &list);
    let good = json!({ "package": { "name": "kit", "version": "1.0.0" } });
    let page = json!({ "objects": [good, { "package": { "name": "kit-two" } }, {}], "total": 3 });
    put(&web, &npm("kit", 0), &page);
    let mut nobodys = registry!("playwright-registry-version");
    for name in ["kit", "io.github./kit", "kit/kit", "io.example/a/kit", "io.exa mple/kit"] {
        nobodys["server"]["name"] = name.into();
        put(&web, &servers("kit"), &json!({ "servers": [nobodys], "metadata": {} }));
        let search = found("kit", &web);
        assert_eq!(
            ids(&search),
            [
                "marketplace:claude:anthropics/claude-plugins-official#my-kit",
                "marketplace:codex:openai/plugins#twilio-developer-kit",
                "npm:kit@1.0.0"
            ],
            "{name}"
        );
        let told: Vec<_> = search.told().map(|told| (told.found, told.skipped, told.is_whole())).collect();
        assert_eq!(told, [(1, 1, true), (1, 0, true), (1, 2, true), (0, 1, true)], "{name}");
        assert!(search.is_whole());
    }
}

/// Some lists have a plugin by an old name and by a new one.
#[test]
fn two_names_for_one_plugin_are_one_hit_by_the_name_that_fits_better() {
    let web = sources("kit");
    let plugins = ["my-kit", "kit"].map(|name| json!({ "name": name, "source": "./kit" }));
    put(&web, &here(CLAUDE_LIST), &json!({ "plugins": plugins }));
    let search = found("kit", &web);
    let of_claude: Vec<_> = search.hits().filter(|hit| hit.found.from == SourceKind::ClaudeMarket).collect();
    assert_eq!(of_claude.iter().map(|hit| hit.found.name.as_str()).collect::<Vec<_>>(), ["kit"]);
}

#[test]
fn a_hit_is_what_came_of_the_same_place_or_has_all_that_is_in_it() {
    let web = sources("figma");
    let recorded = [registry!("figma-registry-version"), registry!("figma-context-registry-version")];
    put(&web, &servers("figma"), &json!({ "servers": recorded, "metadata": {} }));
    let search = found("figma", &web);
    let [of_claude, _, official, context] = search.hits().collect::<Vec<_>>()[..] else { panic!("{:?}", ids(&search)) };
    let own = |hit: &Hit| hit.facts.clone().unwrap();
    let other = PackageId::new("package:figma").unwrap();
    // The catalogue has the same server under a name of its own.
    assert!(official.is_of(&other, &own(official)) && !official.is_of(&other, &own(context)));
    // Of a plugin nobody knows what is in it before it is fetched: it is told by where it is.
    assert!(!of_claude.is_of(&other, &own(official)) && of_claude.is_of(&of_claude.found.package, &own(official)));
}

// ── Page by page ────────────────────────────────────────────────────────────────────────────

/// The released client asked for them one after another, which took all of its half minute for npm.
#[test]
fn what_npm_has_comes_in_four_rows_beside_each_other_and_stands_in_its_own_order() {
    let web = sources("kit");
    let page = |from: usize| {
        let one = |at: usize| json!({ "package": { "name": format!("kit-{at}"), "version": "1.0.0" } });
        json!({ "objects": [one(from), one(from + 1)], "total": 1800 })
    };
    (0..1800).step_by(250).for_each(|from| put(&web, &npm("kit", from), &page(from)));
    let (mut search, query) = Search::of("kit");
    let queries = take_in(&mut search, query.unwrap().answer(&web));
    let of_npm: Vec<_> = queries.into_iter().filter(|query| query.ask.from() == Some(Outside::Npm)).collect();
    let next = take_in(&mut search, of_npm.into_iter().next().unwrap().answer(&web));
    assert_eq!(next.iter().map(|query| query.ask.clone()).collect::<Vec<_>>(), [250, 500, 750, 1000].map(Ask::Npm));
    assert_eq!(search.hits().count(), 2, "what has come shows while the rest is on its way");
    web.urls();
    // The last ones come first.
    run(&mut search, next.into_iter().rev(), &web);
    let asked: Vec<_> = [1000, 750, 500, 250, 1750, 1500, 1250].map(|from| npm("kit", from)).into();
    assert_eq!(web.urls(), asked);
    let names: Vec<_> = search.hits().map(|hit| hit.found.name.clone()).collect();
    assert_eq!(
        names,
        (0..1800).step_by(250).flat_map(|from| [from, from + 1]).map(|at| format!("kit-{at}")).collect::<Vec<_>>()
    );

    // One that was there before a new one pushed it on is on two pages. And one with nothing on it is not the end.
    put(&web, &npm("kit", 250), &page(1));
    put(&web, &npm("kit", 500), &json!({ "objects": [], "total": 1800 }));
    let search = found("kit", &web);
    assert_eq!(search.hits().filter(|hit| hit.found.name == "kit-1").count(), 1);
    assert_eq!(failed(&search), [(Outside::Npm, &SourceRefusal::Unreadable)]);
    for broken in [json!([]), json!({ "objects": [] }), json!({ "objects": {}, "total": 1 })] {
        put(&web, &npm("kit", 0), &broken);
        assert_eq!(failed(&found("kit", &web)), [(Outside::Npm, &SourceRefusal::Unreadable)], "{broken}");
    }
}

/// The registry finds `git` in every `io.github.…`, more than nine thousand of them: the released client never came to
/// their end, and showed none.
#[test]
fn words_that_every_name_begins_with_are_looked_for_where_a_word_of_it_begins() {
    for (words, is_everywhere) in
        [("GitHub", true), ("git", true), ("io.github", true), ("gitlab", false), ("figma", false)]
    {
        let (mut search, query) = Search::of(words);
        let web = Web::default();
        let queries = take_in(&mut search, query.unwrap().answer(&web));
        let asked = queries.iter().filter_map(|query| match &query.ask {
            Ask::Registry { words, after: None } => Some(words.clone()),
            _ => None,
        });
        let before = if is_everywhere { ["github.", "/", "-", "_"].as_slice() } else { &[""] };
        let expected: Vec<_> = before.iter().map(|before| format!("{before}{words}")).collect();
        assert_eq!(asked.collect::<Vec<_>>(), expected);
    }
    let web = sources("github");
    for (before, page) in
        [("%2F", registry!("github-registry-search")), ("github.", registry!("github-registry-search"))]
    {
        put(&web, &servers(&format!("{before}github")), &page);
    }
    let mut other = registry!("playwright-registry-version");
    other["server"]["name"] = "io.github.somebody/other-github".into();
    let mut nothing = registry!("playwright-registry-version");
    nothing["server"]["name"] = "io.github.somebody/playwright".into();
    put(&web, &servers("-github"), &json!({ "servers": [other, nothing], "metadata": {} }));
    put(&web, &servers("_github"), &registry!("empty-search"));
    let search = found("github", &web);
    let of_registry: Vec<_> = ids(&search).into_iter().filter(|id| id.starts_with("mcp-")).collect();
    assert_eq!(
        of_registry,
        [
            "mcp-registry:io.github.github/github-mcp-server@2.1.0",
            "mcp-registry:io.github.somebody/other-github@0.0.85"
        ],
        "each once, and none for where every name begins"
    );
    assert!(search.is_whole());
}

#[test]
fn a_page_of_the_registry_says_where_the_next_one_begins() {
    let web = sources("a");
    let page = |name: &str, next: &str| {
        let mut one = registry!("playwright-registry-version");
        one["server"]["name"] = format!("io.example/a-{name}").into();
        json!({ "servers": [one], "metadata": { "nextCursor": next } })
    };
    put(&web, &servers("a"), &page("one", "io.example/a one:1"));
    let second = format!("{}&cursor=io.example%2Fa%20one%3A1", servers("a"));
    put(&web, &second, &page("two", ""));
    let of_registry = |search: &Search| search.hits().filter(|hit| hit.found.from == SourceKind::Registry).count();
    let search = found("a", &web);
    assert_eq!((of_registry(&search), search.is_whole()), (2, true));
    // One that leads to itself would never end.
    put(&web, &second, &page("two", "io.example/a one:1"));
    let search = found("a", &web);
    assert_eq!((of_registry(&search), failed(&search)), (1, vec![(Outside::Registry, &SourceRefusal::Unreadable)]));
    for broken in [json!({}), json!({ "servers": {} })] {
        put(&web, &servers("a"), &broken);
        assert_eq!(failed(&found("a", &web)), [(Outside::Registry, &SourceRefusal::Unreadable)]);
    }
}

// ── One that does not answer ────────────────────────────────────────────────────────────────

#[test]
fn a_source_that_does_not_answer_says_so_for_itself_and_is_asked_again_alone() {
    let web = sources("figma");
    let recorded = json!({ "servers": [registry!("figma-registry-version")], "metadata": {} });
    let home = "https://registry.modelcontextprotocol.io/v0.1/servers?search=figma&version=latest&limit=100";
    web.fail(&servers("figma"), FetchFault::Http(502));
    web.fail(home, FetchFault::Http(503));
    let (mut search, query) = Search::of("figma");
    run(&mut search, query, &web);
    assert_eq!(ids(&search).len(), 2, "what the others have shows");
    let (_, why) = search.failed().next().unwrap();
    assert_eq!((why.why.detail().unwrap().as_str(), why.at, why.is_open), ("HTTP 503", AT, false));
    assert_eq!(why.reference, "[extension source Registry: Status: HTTP 503]", "and nothing of the words");
    assert!(!search.is_whole() && !search.is_again());
    search.turn(Outside::Registry);
    search.copied(Outside::Registry);
    assert_eq!(search.failed().map(|(_, why)| (why.is_open, why.is_copied)).collect::<Vec<_>>(), [(true, true)]);
    search.turn(Outside::Registry);
    search.turn(Outside::Npm);
    assert_eq!(search.failed().map(|(_, why)| (why.is_open, why.is_copied)).collect::<Vec<_>>(), [(false, false)]);

    web.urls();
    put(&web, &servers("figma"), &recorded);
    let queries = search.again();
    assert!(search.is_asking() && search.is_again());
    assert_eq!((ids(&search).len(), search.failed().count()), (2, 0), "what came stays, and nothing is wrong yet");
    run(&mut search, queries, &web);
    assert_eq!(web.urls(), [servers("figma")]);
    assert!(search.is_whole());
    assert_eq!(ids(&search).len(), 3);
    assert_eq!(search.again().len(), 0);

    // Each of them says for itself how far it came.
    let stages = [
        (FetchFault::Network, Stage::Connection),
        (FetchFault::Slow, Stage::Connection),
        (FetchFault::Http(404), Stage::Status),
        (FetchFault::TooLarge, Stage::Content),
    ];
    for (why, stage) in stages {
        [servers("figma").as_str(), home].into_iter().for_each(|url| web.fail(url, why));
        assert_eq!(found("figma", &web).failed().map(|(_, why)| why.stage()).collect::<Vec<_>>(), [stage], "{why}");
    }
    put(&web, &servers("figma"), &json!({}));
    assert_eq!(found("figma", &web).failed().map(|(_, why)| why.stage()).collect::<Vec<_>>(), [Stage::Content]);
    put(&web, &servers("figma"), &recorded);

    // Several pages of one are one failure, which is written down once.
    let many = sources("many");
    put(&many, &npm("many", 0), &json!({ "objects": [], "total": 1000, "time": "" }));
    let (mut search, queries) = Search::at_once("many");
    let written = Cell::new(0);
    let note = |_: &str| {
        written.set(written.get() + 1);
        written.get().to_string()
    };
    for query in queries.into_iter().filter(|query| query.ask == Ask::Npm(0)) {
        for lost in [query.clone(), query] {
            search.take_in(lost.lost(), AT, &note);
        }
    }
    assert_eq!(
        search.failed().map(|(from, why)| (from, why.reference.as_str())).collect::<Vec<_>>(),
        [(Outside::Npm, "1")]
    );

    // Where nobody could take up the asking, every source is asked as soon as somebody can.
    let (mut search, query) = Search::of("figma");
    assert_eq!(take_in(&mut search, query.unwrap().lost()).len(), 0);
    assert_eq!((search.failed().count(), search.is_asking()), (4, false));
    let queries = search.again();
    run(&mut search, queries, &web);
    assert!(search.is_whole());
    assert_eq!(ids(&search).len(), 3);
}

/// A minute for a source that has a lot is a minute in which nothing of it can be missed: each may take thirty seconds
/// for all of it, the first ten of them at our own host.
#[test]
fn a_source_has_half_a_minute_for_all_it_has() {
    let web = sources("a");
    let next = json!({ "servers": [], "metadata": { "nextCursor": "b" } });
    let home = "https://registry.modelcontextprotocol.io/v0.1/servers?search=a&version=latest&limit=100";
    web.fail(&servers("a"), FetchFault::Slow);
    put(&web, home, &next);
    web.fail(&format!("{home}&cursor=b"), FetchFault::Slow);
    web.wait.set(Duration::from_secs(60));
    let search = found("a", &web);
    let asked: Vec<_> = web.asked.borrow().iter().filter(|(url, _)| url.contains("search=a")).cloned().collect();
    // Our own host was slow once, and is not asked for the next page.
    let expected = [(servers("a"), 10), (home.to_owned(), 20), (format!("{home}&cursor=b"), 20)];
    assert_eq!(asked, expected);
    assert_eq!(failed(&search), [(Outside::Registry, &SourceRefusal::Fetch(FetchFault::Slow))]);
}

#[test]
fn the_assistant_is_told_what_of_it_is_there_already_and_what_is_the_same() {
    let web = sources("figma");
    let recorded = [registry!("figma-registry-version"), registry!("figma-context-registry-version")];
    put(&web, &servers("figma"), &json!({ "servers": recorded, "metadata": {} }));
    let figma = json!({ "name": "figma", "source": { "source": "url", "url": "https://github.com/figma/kit" } });
    put(&web, &here(CLAUDE_LIST), &json!({ "plugins": [figma] }));
    put(&web, &here(CODEX_LIST), &json!({ "plugins": [figma] }));
    let search = found("figma", &web);
    let hits: Vec<_> = search.hits().collect();
    // The catalogue has the server of Figma itself as a package of its own.
    let mut definition = registry::convert(&recorded[0]["server"], origin(&recorded[0]["server"]).unwrap()).unwrap();
    definition.plugin.definition["id"] = "package:figma".into();
    let definition = definition.plugin.definition;
    let facts = PackageFacts::of(&definition);
    let definition = PackageDefinition::read(&definition).unwrap();
    let of_catalog = assistant::search(
        &[Arc::new(CatalogPackage { definition: definition.clone(), payload: None, facts: facts.clone() })],
        "figma",
        "zh",
    );
    let packages = [Arc::new(CatalogPackage { definition, payload: None, facts: facts.clone() })];
    let own = PackageId::new("package:figma").unwrap();
    let context = hits[3].facts.clone().unwrap();
    let installed = [
        Installed { id: &own, facts: &facts, is_on: false },
        Installed { id: &own, facts: &facts, is_on: true },
        Installed { id: &hits[3].found.package, facts: &context, is_on: false },
    ];
    let told = candidates(of_catalog.clone(), &packages, &search, &installed);
    let said: Vec<_> = told.iter().map(|one| (one.found.from, one.installed.clone(), one.same_as.clone())).collect();
    let is_there = |id: &PackageId, is_on: bool| Some((id.clone(), is_on));
    let claude = String::from("marketplace:claude:anthropics/claude-plugins-official#figma");
    assert_eq!(
        said,
        [
            (SourceKind::Catalog, is_there(&own, true), None),
            (SourceKind::ClaudeMarket, None, None),
            // Both lists lead to the same repository.
            (SourceKind::CodexMarket, None, Some(claude)),
            (SourceKind::Registry, is_there(&own, true), Some(String::from("package:figma"))),
            (SourceKind::Registry, is_there(&hits[3].found.package, false), None),
        ]
    );
    let source = |at: usize| told[at].found.source.clone();
    assert_eq!(source(0), None);
    assert_eq!(source(1).unwrap()["repository"], "https://github.com/figma/kit");
    assert_eq!(source(4).unwrap()["serverName"], "io.github.GLips/Figma-Context-MCP");
}

/// Whoever makes an extension of their own first has to know that there is none.
#[test]
fn a_source_that_did_not_answer_is_not_one_that_has_nothing() {
    use SourceSaid::{Answered, NotAnswered, NotAsked};
    let web = sources("figma");
    web.fail(&servers("figma"), FetchFault::Slow);
    web.fail(
        "https://registry.modelcontextprotocol.io/v0.1/servers?search=figma&version=latest&limit=100",
        FetchFault::Slow,
    );
    let (mut search, queries) = Search::at_once("figma");
    let said = |search: &Search, in_catalog: Option<usize>| {
        let searched = SearchedSources::of(search, in_catalog);
        assert_eq!(searched.words(), search.words());
        let sources: Vec<_> = searched.said().iter().map(|(from, _)| *from).collect();
        use SourceKind::{Catalog, ClaudeMarket, CodexMarket, Npm, Registry};
        assert_eq!(sources, [Catalog, ClaudeMarket, CodexMarket, Npm, Registry]);
        (searched.said().iter().map(|(_, said)| *said).collect::<Vec<_>>(), searched.were_all_searched())
    };
    // What is on its way did not answer yet.
    assert_eq!(said(&search, Some(3)), (vec![Answered(3), NotAnswered, NotAnswered, NotAnswered, NotAnswered], false));
    run(&mut search, queries, &web);
    assert_eq!(said(&search, Some(0)), (vec![Answered(0), Answered(1), Answered(1), Answered(0), NotAnswered], false));
    put(&web, &servers("figma"), &registry!("empty-search"));
    let queries = search.again();
    run(&mut search, queries, &web);
    let all = vec![Answered(0), Answered(1), Answered(1), Answered(0), Answered(0)];
    assert_eq!(said(&search, Some(0)), (all.clone(), true));
    // No catalogue is not an empty one either.
    assert_eq!(said(&search, None), ([vec![NotAnswered], all[1..].to_vec()].concat(), false));
    let nobody = Search::default();
    assert_eq!(said(&nobody, Some(0)), (vec![Answered(0), NotAsked, NotAsked, NotAsked, NotAsked], false));

    let mut searches = Searches::default();
    searches.keep(String::from("one"), SearchedSources::of(&search, Some(0)));
    searches.keep(String::from("two"), SearchedSources::of(&search, None));
    let were_all = |name: &str| searches.of(name).map(|searched| searched.were_all_searched());
    assert_eq!(["one", "two", "three"].map(were_all), [Some(true), Some(false), None]);
    // Only after such a one something the assistant made is looked at. What somebody has can be asked for at any time.
    let shelf = CatalogShelf::default();
    let here = Here { shelf: &shelf, others: Vec::new(), parts: Box::new(|_| None) };
    let why_not = |searches: &Searches, asked: AskedInstall<'_>| {
        asked.install(&here, searches, &|_| None).err().unwrap().why.failure
    };
    let made = |searches: &Searches, search| why_not(searches, AskedInstall::Made { search, draft: Draft::default() });
    use ChatInstallFailure::{InvalidDraft, NotSearched, SourceUnreachable};
    assert_eq!(["one", "two", "three"].map(|name| made(&searches, name)), [InvalidDraft, NotSearched, NotSearched]);
    let listed = AskedInstall::Listed { id: "mcp:kit", needs: serde_json::Map::new() };
    assert_eq!(why_not(&searches, listed), SourceUnreachable);
    // What was looked for long ago is forgotten, but not while the user is asked about what it was looked for, nor while
    // what they allowed is on its way.
    let skill = (String::from("skills/kit/SKILL.md"), String::from("---\nname: kit\ndescription: x\n---\ny\n"));
    let draft = Draft { name: String::from("kit"), files: vec![skill], ..Draft::default() };
    let asked = AskedInstall::Made { search: "one", draft };
    let card = InstallCard::of(asked.shown(&here, &searches, &|_| None, "en").unwrap(), None);
    let others_look = |searches: &mut Searches| {
        (0..REMEMBERED).for_each(|at| searches.keep(at.to_string(), SearchedSources::of(&search, Some(0))));
        ["one", "two", "0"].map(|name| made(searches, name))
    };
    assert_eq!(others_look(&mut searches), [InvalidDraft, NotSearched, InvalidDraft]);
    let allowed = card.allowed(SessionId::new("ses_1").unwrap(), AccountEpoch::new(1));
    drop(card);
    assert_eq!(others_look(&mut searches)[0], InvalidDraft);
    drop(allowed);
    assert_eq!(others_look(&mut searches), [NotSearched, NotSearched, InvalidDraft]);
}

// ── What is taken ───────────────────────────────────────────────────────────────────────────

fn hit(id: &str, words: &str, web: &Web) -> Arc<Hit> {
    let (mut search, query) = Search::of(words);
    run(&mut search, query, web);
    let found = Arc::clone(search.hit(id).unwrap_or_else(|| panic!("{:?}", ids(&search))));
    web.urls();
    // Whoever has only the name of it after a restart gets the same.
    assert_eq!(Hit::find(id, web), Ok(Some(Arc::clone(&found))));
    web.urls();
    found
}

#[test]
fn one_of_a_marketplace_is_taken_as_it_was_shown() {
    let web = sources("context7");
    let id = "marketplace:claude:anthropics/claude-plugins-official#context7";
    let context7 = hit(id, "context7", &web);
    let archive = here("codeload/anthropics/claude-plugins-official/tar.gz/refs/heads/main");
    web.put(&archive, CLAUDE);
    let plugin = taken(&context7, &web).unwrap();
    assert_eq!(web.urls(), [archive.as_str()]);
    let source = &plugin.made.plugin.definition["source"];
    let page = "https://github.com/anthropics/claude-plugins-official";
    assert_eq!((&source["kind"], &source["locator"]), (&"marketplace".into(), &page.into()));
    assert_eq!(source["pluginPath"], "external_plugins/context7");
    // The list is not asked for twice, whatever is looked for in it.
    let (mut search, query) = Search::of("figma");
    run(&mut search, query, &web);
    assert!(web.urls().iter().all(|url| !url.contains("/raw/")));

    // Another plugin than the one that was shown is behind the name by now.
    let mut other: Value = serde_json::from_slice(&list(Ecosystem::Claude)).unwrap();
    let entries = other["plugins"].as_array_mut().unwrap();
    entries.iter_mut().find(|entry| entry["name"] == "context7").unwrap()["source"] =
        "./external_plugins/github".into();
    put(&web, &here(CLAUDE_LIST), &other);
    let mut web = web;
    web.kept = Kept::default();
    let shown = Hit::find(id, &web).unwrap().unwrap();
    assert_ne!(shown, context7);
    assert_eq!(taken(&shown, &web).unwrap_err(), SourceRefusal::Changed);
    web.urls();
    // So the list is read once more, and what that shows can be had.
    web.put(&here(CLAUDE_LIST), &list(Ecosystem::Claude));
    let again = Hit::find(id, &web).unwrap().unwrap();
    assert_eq!(web.urls(), [here(CLAUDE_LIST)]);
    taken(&again, &web).unwrap();
}

#[test]
fn one_of_npm_is_taken_in_the_version_that_was_shown() {
    let mut page: Value = serde_json::from_slice(SKILLS).unwrap();
    page["total"] = 15.into();
    let web = sources("hub");
    put(&web, &npm("hub", 0), &page);
    let (asks, archive) =
        ("npmjs/opencode-skills-hub/0.0.5", "npmjs/opencode-skills-hub/-/opencode-skills-hub-0.0.5.tgz");
    web.put(&here(asks), HUB_SAYS);
    web.put(&here(archive), HUB);
    let hub = hit("npm:opencode-skills-hub@0.0.5", "hub", &web);
    let plugin = taken(&hub, &web).unwrap();
    assert_eq!(web.urls(), [here(asks), here(archive)]);
    let definition = &plugin.made.plugin.definition;
    assert_eq!((&definition["source"]["kind"], &definition["version"]), (&"npm".into(), &"0.0.5".into()));
    // npm has another one there by now.
    let mut other: Value = serde_json::from_slice(HUB_SAYS).unwrap();
    other["version"] = "0.0.6".into();
    put(&web, &here(asks), &other);
    assert_eq!(taken(&hub, &web).unwrap_err(), SourceRefusal::Changed);
    assert_eq!(Hit::find("npm:opencode-skills-hub@0.0.5", &web), Ok(None));
}

#[test]
fn one_of_the_registry_is_taken_as_its_record_says_and_its_image_by_what_that_holds() {
    let web = sources("spotdb");
    let record = registry!("spotdb-registry-version");
    put(&web, &servers("spotdb"), &json!({ "servers": [record], "metadata": {} }));
    put(&web, &here("mcp-registry/v0.1/servers/ai.aliengiraffe%2Fspotdb/versions/0.1.0"), &record);
    let spotdb = hit("mcp-registry:ai.aliengiraffe/spotdb@0.1.0", "spotdb", &web);
    assert_eq!(taken(&spotdb, &web).unwrap_err(), SourceRefusal::Fetch(FetchFault::Network));
    let image = "https://registry-1.docker.io/v2/aliengiraffe/spotdb/manifests/0.1.0";
    web.answers(image, None, 200, &[], b"{}");
    let plugin = taken(&spotdb, &web).unwrap();
    assert_eq!(web.urls(), [image, image]);
    let definition = &plugin.made.plugin.definition;
    let pinned = definition["entries"][0]["container"]["image"].as_str().unwrap();
    assert!(pinned.starts_with("docker.io/aliengiraffe/spotdb:0.1.0@sha256:"), "{pinned}");
    let page = "https://registry.modelcontextprotocol.io/v0.1/servers/ai.aliengiraffe%2Fspotdb/versions/0.1.0";
    let source =
        json!({ "kind": "mcp-registry", "locator": page, "serverName": "ai.aliengiraffe/spotdb", "version": "0.1.0" });
    assert_eq!(
        (&definition["source"], &definition["ownership"]["authored"]),
        (&source, &"domain:aliengiraffe.ai".into())
    );

    for id in
        ["", "mcp:git", "npm:opencode-skills-hub", "npm:../x@1", "marketplace:claude:me/kit#a", "mcp-registry:a/b"]
    {
        web.urls();
        assert_eq!(Hit::find(id, &web), Ok(None), "{id}");
        assert_eq!(web.urls(), Vec::<String>::new());
    }
    assert_eq!(Hit::find("marketplace:codex:openai/plugins#none", &web), Ok(None), "nothing is called so there");
}
