//! What the assistant's tools ask about packages, as those tools write it, and the answers as they read them.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use codepuppy_contracts::entities::{CanonicalDirectory, InstallScope, ProjectId};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_extensions::assistant::{Author, Found, InstallPlan, Reaches, search};
use codepuppy_extensions::catalog::{CatalogPackage, PluginCatalog};
use codepuppy_extensions::chat_install::{
    ChatInstall, ChatInstallFailure, Goes, InstallFailure, InstallFault, NoInstall, RestsOn, Shown,
};
use codepuppy_extensions::connector_failure::ConnectorFailure;
use codepuppy_extensions::container::DockerState;
use codepuppy_extensions::declared::ONE_CONNECTOR_NEEDED;
use codepuppy_extensions::definition::{ConnectorDefinition, ConnectorEndpoint, ConnectorNeeds, PackageDefinition};
use codepuppy_extensions::governance::InstallSubject;
use codepuppy_extensions::install_desk::InstallAnswer;
use codepuppy_extensions::key::PackageKey;
use codepuppy_extensions::provenance::{NotRunning, NotRunningReason, SourceKind};
use codepuppy_extensions::settings::SettingKind;
use codepuppy_extensions::sources::search::{Failed, Outside, Told};
use codepuppy_extensions::sources::searched::Candidate;
use codepuppy_extensions::sources::{FetchFault, SourceRefusal};
use codepuppy_extensions::standing::{ConnectorWait, Held, Standing, Unagreed, Works};
use codepuppy_extensions::supervisor::TripReason;
use codepuppy_extensions::wants::{Want, Wanted};
use codepuppy_storage::{RuntimeEntry, RuntimePackage, RuntimeScope};

use super::packages::{answered, taken};
use super::*;

/// The packages alpha-web published.
fn published() -> Vec<Arc<CatalogPackage>> {
    let bundle: Value =
        serde_json::from_str(include_str!("../../../../../tests/samples/catalog-v2/snapshot.json")).unwrap();
    let payload = bundle["channels"]["stable"]["payload"]["body"].as_str().unwrap();
    let version = serde_json::from_str::<Value>(payload).unwrap()["version"].as_str().unwrap().to_owned();
    PluginCatalog::read(payload.as_bytes(), &version).unwrap().packages.into_iter().map(Arc::new).collect()
}

pub(super) fn package(id: &str) -> Arc<CatalogPackage> {
    published().into_iter().find(|package| package.definition.id.as_str() == id).unwrap()
}

/// An installed package with these entries, each with the name the engine has for it.
fn installed(entries: &[(Value, Option<&str>)]) -> RuntimePackage {
    let entry = |(entry, host_name): &(Value, Option<&str>)| RuntimeEntry {
        entry: entry.clone(),
        host_name: host_name.map(str::to_owned),
        enabled: true,
        tripped: false,
        host_code: None,
    };
    RuntimePackage {
        package_id: String::from("package:github"),
        provider: String::from("codepuppy"),
        name: String::from("github"),
        scope: RuntimeScope::Global,
        manifest_digest: Sha256Digest::hash_bytes(b"github"),
        package_root: String::from("/packages/github"),
        executables: None,
        plugin_data: String::from("/data/github"),
        host_code: false,
        entries: entries.iter().map(entry).collect(),
        secrets: Vec::new(),
        option_defs: None,
        defaults: None,
        mcp_versions: None,
        options: BTreeMap::new(),
        secret_refs: BTreeMap::new(),
        grants: Vec::new(),
    }
}

/// The question number 7 `built` by the function of that name in `codepuppy-sidecar-messages.ts`.
fn asked(built: &str) -> Value {
    let script = format!(
        "import * as messages from './host/main/codepuppy-sidecar-messages'\nconsole.log(JSON.stringify([messages.{built}]))"
    );
    in_typescript(&script, &Value::Null).remove(0)
}

#[test]
fn a_search_is_answered_with_what_was_found_and_with_every_place_that_said_nothing() {
    const KIND: &str = "codepuppy.sources.search.request";
    let message = asked("buildSourcesSearchRequest({ id: 7, directory: '/work/repo', query: 'git' })");
    let Ok(SidecarInbound::SourcesSearch(request)) = taken(KIND, message.clone()) else { panic!() };
    assert_eq!((request.directory.as_str(), request.query.as_str()), ("/work/repo", "git"));

    let packages = published();
    let found = search(&packages, "git", "zh");
    let matched = found.len();
    let mut candidates: Vec<_> = found
        .into_iter()
        .map(|found| Candidate {
            installed: (found.id == "mcp:git").then(|| (found.package.clone(), false)),
            found,
            same_as: None,
        })
        .collect();
    // One of each other place, as `sources::search` finds them.
    let mut elsewhere = |from, id: &str, publisher, source: Value| {
        let mut found = candidates[0].found.clone();
        (found.id, found.from, found.publisher, found.source) = (id.to_owned(), from, publisher, Some(source));
        found.package = PackageId::new("registry:git-1").unwrap();
        candidates.push(Candidate { found, installed: None, same_as: None });
        candidates.len() - 1
    };
    let github = |name: &str| Some(Author::GitHub(name.to_owned()));
    let repository = json!({ "kind": "marketplace", "repository": "https://github.com/a/b", "pluginPath": "plugins/git",
        "locator": "https://github.com/a/b" });
    let of_claude = elsewhere(SourceKind::ClaudeMarket, "marketplace:claude:a/b#git", github("a"), repository);
    let named = Some(Author::Named(String::from("somebody")));
    let npm = json!({ "kind": "npm", "locator": "git-kit", "version": "1.0.1" });
    let of_npm = elsewhere(SourceKind::Npm, "npm:git-kit@1.0.1", named, npm);
    let domain = Some(Author::Domain(String::from("example.com")));
    let record =
        json!({ "kind": "mcp-registry", "locator": "https://registry.example", "serverName": "com.example/git" });
    let of_registry = elsewhere(SourceKind::Registry, "mcp-registry:com.example/git@1.0.1", domain, record);
    candidates[of_registry].same_as = Some(String::from("mcp:git"));
    candidates[of_registry].found.needs_key = true;
    candidates[of_registry].found.image = Some(String::from("docker.io/a/b:1"));
    candidates[of_npm].found.is_hosted = None;

    let failed = |why| {
        let at = UtcTimestamp::from_epoch_millis(0);
        Failed { why, at, reference: String::from("ref_1"), is_open: false, is_copied: false }
    };
    let failures = [
        failed(SourceRefusal::Fetch(FetchFault::Slow)),
        failed(SourceRefusal::Fetch(FetchFault::Http(503))),
        failed(SourceRefusal::Unreadable),
    ];
    let told = |from, found, is_asking, failed| Told { from, found, skipped: 2, is_asking, failed };
    let of = |told: [Told<'_>; 4]| {
        SearchResult::of(String::from("search-1"), request.query.clone(), Some(matched), told, candidates.clone())
    };
    let result = of([
        told(Outside::Claude, 1, false, None),
        told(Outside::Codex, 0, false, Some(&failures[1])),
        told(Outside::Npm, 1, false, Some(&failures[2])),
        told(Outside::Registry, 1, true, None),
    ]);
    let found = HostReply::SourcesSearch(SourcesSearchReply::Found { result: result.clone() });
    let states = [DockerState::Answers, DockerState::Stopped, DockerState::Unclear, DockerState::Missing];
    let known = [None].into_iter().chain(states.map(Some)).map(|state| found.clone().with_docker(|| state));
    let gone = HostReply::SourcesSearch(SourcesSearchReply::Failed { error: String::from("gone") });
    let sent: Vec<_> = known.chain([gone]).map(|reply| answered(KIND, message.clone(), &reply)).collect();
    let parsed: Vec<_> = sent.iter().map(|sent| ("parseSourcesSearchReply", sent.clone())).collect();
    assert_eq!(parsed_by(&parsed), sent, "the engine reads every one of them");
    let docker: Vec<_> = sent.iter().map(|sent| sent["result"]["docker"].as_str()).collect();
    assert_eq!(docker, [None, Some("ready"), Some("not-running"), Some("not-running"), Some("not-installed"), None]);
    assert!(matched > 1, "{matched}");
    assert_eq!(
        sent[0]["result"]["candidates"][0],
        json!({
            "id": "mcp:git", "source": "catalog", "name": "git", "displayName": "Git 版本管理",
            "description": package("mcp:git").definition.text("zh").description, "kind": "mcp",
            "installed": { "packageId": "mcp:git", "enabled": false }, "runs": "local", "needsLogin": false,
            "upstream": { "version": "1.0.1" },
        })
    );
    // What was found counts for nothing where the place did not say all it has: that is not known to be nothing.
    assert_eq!(
        sent[0]["result"]["sources"],
        json!([
            { "source": "catalog", "status": "ok", "matched": matched, "skipped": 0 },
            { "source": "claude-marketplace", "status": "ok", "matched": 1, "skipped": 2 },
            { "source": "codex-marketplace", "status": "failed", "reason": "http", "detail": "HTTP 503" },
            { "source": "opencode-npm", "status": "failed", "reason": "format",
              "detail": SourceRefusal::Unreadable.to_string() },
            { "source": "mcp-registry", "status": "failed", "reason": "network",
              "detail": "the source did not finish in time" },
        ])
    );
    let mut nothing_there = result.clone();
    nothing_there.candidates.clear();
    for other in [
        HostReply::SourcesSearch(SourcesSearchReply::Found { result: nothing_there }),
        HostReply::HubView(HubViewReply::Failed { error: String::from("gone") }),
    ] {
        assert_eq!(other.clone().with_docker(|| panic!("nothing of it runs in Docker")), other);
    }
    let late = of(Outside::ALL.map(|from| told(from, 0, false, Some(&failures[0]))));
    let late = serde_json::to_value(late.sources).unwrap();
    let late: Vec<_> = late.as_array().unwrap()[1..].iter().map(|said| said["reason"].clone()).collect();
    assert_eq!(late, ["network"; 4]);
    let candidates = &sent[0]["result"]["candidates"];
    let said = |at: usize| {
        let of = |field: &str| candidates[at][field].clone();
        [of("source"), of("publisher"), of("upstream"), of("sameAs"), of("runs"), of("needsLogin"), of("container")]
    };
    let version = "1.0.1";
    assert_eq!(
        json!([said(of_claude), said(of_npm), said(of_registry)]),
        json!([
            ["claude-marketplace", { "kind": "github", "account": "a" },
             { "repository": "https://github.com/a/b", "path": "plugins/git", "version": version }, null, "local", false,
             null],
            // Anybody may call themselves something there.
            ["opencode-npm", null, { "npm": "git-kit", "version": version }, null, null, null, null],
            ["mcp-registry", { "kind": "domain", "domain": "example.com" },
             { "serverName": "com.example/git", "version": version }, "mcp:git", "local", true,
             { "image": "docker.io/a/b:1" }],
        ])
    );
}

#[test]
fn a_search_tells_of_the_places_it_went_to_and_that_one_is_silent_is_not_that_nothing_fits() {
    const KIND: &str = "codepuppy.sources.search.request";
    let packages = published();
    let of = |found: Option<Vec<Found>>| {
        let in_catalog = found.as_ref().map(Vec::len);
        let candidates = found.into_iter().flatten().map(|found| Candidate {
            installed: (found.id == "mcp:git").then(|| (found.package.clone(), false)),
            found,
            same_as: None,
        });
        SearchResult::of(String::from("search-1"), String::from("git"), in_catalog, [], candidates.collect())
    };

    let found = search(&packages, "git", "zh");
    let result = of(Some(found.clone()));
    assert_eq!((result.search_id.as_str(), result.query.as_str()), ("search-1", "git"));
    let matched = found.len();
    let catalog = |matched| vec![PlaceAsked::Ok { source: PackagePlace::Catalog, matched, skipped: 0 }];
    assert_eq!((&result.sources, result.candidates.len()), (&catalog(matched), matched));
    let none = of(Some(Vec::new()));
    assert_eq!((&none.sources, none.candidates.len()), (&catalog(0), 0));
    let silent = of(None);
    assert_eq!((silent.sources == catalog(0), silent.candidates.len()), (false, 0));

    // The tool reads an answer that tells of fewer places than there are.
    let message = asked("buildSourcesSearchRequest({ id: 7, directory: '/work/repo', query: 'git' })");
    let sent = [result, none, silent]
        .map(|result| answered(KIND, message.clone(), &HostReply::SourcesSearch(SourcesSearchReply::Found { result })));
    assert_eq!(parsed_by(&sent.clone().map(|sent| ("parseSourcesSearchReply", sent))), sent);
}

#[test]
fn that_there_is_no_catalog_is_not_that_nothing_fits() {
    let of =
        |in_catalog| SearchResult::of(String::from("one"), String::from("git"), in_catalog, [], Vec::new()).sources;
    let source = PackagePlace::Catalog;
    assert_eq!(of(Some(0)), [PlaceAsked::Ok { source, matched: 0, skipped: 0 }]);
    let detail = String::from("Customization catalog is unavailable");
    assert_eq!(of(None), [PlaceAsked::Failed { source, reason: PlaceFault::Format, detail }]);
}

#[test]
fn an_install_card_is_told_what_it_is_about_or_that_nobody_knows() {
    const KIND: &str = "codepuppy.hub.install-subject.request";
    // What the assistant says of the connector is carried, never the reason to answer nothing.
    let message = asked(
        "buildHubInstallSubjectRequest(7, 'mcp:git', { scope: 'this-project', directory: '/w', connector: { loopbackPorts: [8080] } })",
    );
    let Ok(SidecarInbound::HubInstallSubject(request)) = taken(KIND, message.clone()) else { panic!() };
    assert_eq!(request.subject, InstallSubjectRef::Reference(String::from("mcp:git")));
    assert_eq!((request.scope, request.directory.as_deref()), (Some(InstallSubjectScope::ThisProject), Some("/w")));
    assert_eq!(request.project(), Some(CanonicalDirectory::new("/w").unwrap()));
    let for_all = HubInstallSubjectRequest { scope: Some(InstallSubjectScope::AllProjects), ..request.clone() };
    let nowhere = HubInstallSubjectRequest { directory: Some(String::from("w")), ..request.clone() };
    assert_eq!([for_all, nowhere].map(|request| request.project()), [None, None]);
    assert_eq!(request.connector.and_then(|connector| connector.loopback_ports), Some(vec![8080]));

    let of = |plan: InstallPlan, definition: &PackageDefinition| {
        let PackageDefinition { id, digest, .. } = definition.clone();
        HubInstallSubjectReply::of(Ok(Shown { id, digest, plan, rests_on: RestsOn::default() }))
    };
    let shown = |id: &str| {
        let package = package(id);
        of(InstallPlan::of(&package, "zh"), &package.definition)
    };
    let failed = |failure| HubInstallSubjectReply::of(Err(NoInstall { failure, detail: String::from("not told") }));
    let mut own: Value = serde_json::from_str(&package("package:dev-kit").definition.json).unwrap();
    own["source"] = json!({ "kind": "created", "locator": "dev-kit" });
    let own = PackageDefinition::read(&own).unwrap();
    let mut from_npm = InstallPlan::of(&package("mcp:git"), "zh");
    (from_npm.from, from_npm.publisher) = (SourceKind::Npm, None);
    let mut everywhere = InstallPlan::of(&package("mcp:git"), "zh");
    everywhere.reaches = vec![
        Reaches::Ports { name: String::from("Sketchpad"), ports: vec![9876, 9877] },
        Reaches::App { identifier: String::from("org.example.notes") },
        Reaches::Container { image: format!("acme/box@sha256:{HEX}") },
    ];
    let sent = [
        shown("mcp:git"),
        shown("package:supabase"),
        of(everywhere, &own),
        of(InstallPlan::of_other(&own, None, "zh"), &own),
        of(from_npm, &own),
        failed(ChatInstallFailure::UnknownId),
        failed(ChatInstallFailure::SourceUnreachable),
    ]
    .map(|reply| answered(KIND, message.clone(), &HostReply::HubInstallSubject(reply)));
    assert_eq!(parsed_by(&sent.clone().map(|sent| ("parseHubInstallSubjectReply", sent))), sent);
    let digest = package("mcp:git").definition.digest.to_prefixed();
    assert_eq!(
        sent[0],
        json!({ "type": "codepuppy.hub.install-subject.reply", "id": 7, "ok": true, "referenceDigest": digest, "subject": {
            "name": "Git 版本管理", "source": "catalog", "kind": "mcp", "contents": { "connectors": 1, "tools": 5 },
            "publisher": "official",
        } })
    );
    assert_eq!(sent[1]["subject"]["needs"], json!(["sign-in"]));
    let ways: Vec<_> = sent[2]["subject"]["connects"].as_array().unwrap().iter().map(|way| &way["kind"]).collect();
    assert_eq!(ways, ["ports", "app", "container"]);
    assert_eq!((&sent[3]["subject"]["source"], sent[3]["subject"].get("publisher")), (&json!("created"), None));
    assert_eq!(sent[4]["subject"]["source"], "opencode-npm");
    assert_eq!([&sent[5]["code"], &sent[6]["code"]], ["unknown_entry", "unavailable"]);
}

/// The tool asks for its card, is asked about by the engine and hands on what it made, each in a message of its own.
#[test]
fn what_the_assistant_made_is_one_draft_in_all_that_is_said_of_it() {
    const CARD: &str = "codepuppy.hub.install-subject.request";
    const INSTALL: &str = "codepuppy.hub.install.request";
    let said = |files: Value| json!({ "searchId": "search-1", "name": "kit", "description": "Mine", "files": files });
    let made = said(json!([{ "path": "skills/report/SKILL.md", "text": "Use my format." }]));
    let needs =
        json!({ "loopbackPorts": [8080], "setup": { "finalStep": "Open it" }, "appEndpoints": { "bundleId": "a.b" } });
    let with = |whole: &Value, more: &Value| {
        let mut whole = whole.clone();
        more.as_object().unwrap().iter().for_each(|(field, value)| whole[field] = value.clone());
        whole
    };
    let draft = |needs: &Value| Draft {
        name: String::from("kit"),
        description: String::from("Mine"),
        files: vec![(String::from("skills/report/SKILL.md"), String::from("Use my format."))],
        needs: needs.as_object().unwrap().clone(),
    };
    let subject = json!({ "kind": "created", "draft": made });
    for needs in [&json!({}), &needs] {
        let told = AskedInstall::Made { search: "search-1", draft: draft(needs) };
        let call =
            HubInstallSubjectRequest::of_call(&with(&made, &with(needs, &json!({ "scope": "this-project" })))).unwrap();
        assert_eq!((call.asked(), call.scope), (told.clone(), Some(InstallSubjectScope::ThisProject)));

        let connector = if *needs == json!({}) { json!({}) } else { json!({ "connector": needs }) };
        let card = with(&json!({ "type": CARD, "id": 7, "ref": subject, "scope": "all-projects" }), &connector);
        let Ok(SidecarInbound::HubInstallSubject(card)) = taken(CARD, card) else { panic!() };
        assert_eq!((card.asked(), card.scope), (told.clone(), Some(InstallSubjectScope::AllProjects)));

        let message = json!({ "type": INSTALL, "id": 7, "requestId": "install_0001", "directory": "/work/repo",
            "sessionID": "ses_1", "agent": "build", "ref": subject, "scope": "all-projects" });
        let message = json!({ "message": with(&message, &connector) });
        let Ok(SidecarInbound::HubInstall(install)) = taken(INSTALL, message) else { panic!() };
        assert_eq!(install.asked(), told);
    }
    // One that somebody has goes by its id, and what is neither is no install.
    let id = "npm:kit@1.0.0";
    for needs in [&json!({}), &needs] {
        let told = AskedInstall::Listed { id, needs: needs.as_object().unwrap().clone() };
        let call = HubInstallSubjectRequest::of_call(&with(&json!({ "id": id }), needs)).unwrap();
        assert_eq!((call.asked(), call.scope), (told.clone(), Some(InstallSubjectScope::AllProjects)));
        let connector = if *needs == json!({}) { json!({}) } else { json!({ "connector": needs }) };
        let card = with(&json!({ "type": CARD, "id": 7, "ref": id, "scope": "all-projects" }), &connector);
        let Ok(SidecarInbound::HubInstallSubject(card)) = taken(CARD, card) else { panic!() };
        assert_eq!(card.asked(), told);
        let message = json!({ "type": INSTALL, "id": 7, "requestId": "install_0001", "directory": "/work/repo",
            "sessionID": "ses_1", "agent": "build", "ref": { "kind": "id", "id": id }, "scope": "all-projects" });
        let message = json!({ "message": with(&message, &connector) });
        let Ok(SidecarInbound::HubInstall(install)) = taken(INSTALL, message) else { panic!() };
        assert_eq!(install.asked(), told);
    }
    for neither in [json!({ "name": "kit" }), said(json!({})), Value::Null] {
        assert_eq!(HubInstallSubjectRequest::of_call(&neither), None, "{neither}");
    }
}

/// Its tool hands on this one reason by comparing the words.
#[test]
fn why_nobody_knows_what_a_need_is_said_of_is_told_in_the_words_the_tool_hands_on() {
    let script = "import { ONE_LOCAL_CONNECTOR_NEEDED } from './host/shared/plugin-install'\n\
                  console.log(JSON.stringify([ONE_LOCAL_CONNECTOR_NEEDED]))";
    assert_eq!(in_typescript(script, &Value::Null), [ONE_CONNECTOR_NEEDED]);
}

#[test]
fn a_card_without_a_package_says_whether_there_is_none_or_nobody_can_tell() {
    use ChatInstallFailure as Failure;
    assert_eq!(InstallSubjectFailure::from(Failure::UnknownId), InstallSubjectFailure::UnknownEntry);
    for failure in [Failure::SourceUnreachable, Failure::SourceChanged, Failure::TransactionFailed] {
        assert_eq!(InstallSubjectFailure::from(failure), InstallSubjectFailure::Unavailable, "{failure:?}");
    }
}

#[test]
fn an_install_is_for_the_folder_of_the_chat_or_for_every_project() {
    const KIND: &str = "codepuppy.hub.install.request";
    let project = |scope: &str, directory: &str| {
        let message = json!({ "message": { "type": KIND, "id": 7, "requestId": "install_0001", "directory": directory,
            "sessionID": "ses_1", "agent": "build", "ref": { "kind": "id", "id": "mcp:git" }, "scope": scope } });
        let Ok(SidecarInbound::HubInstall(request)) = taken(KIND, message) else { panic!() };
        request.project()
    };
    let folder = CanonicalDirectory::new("/work/repo").unwrap();
    assert_eq!(project("this-project", "/work/repo"), Ok(Some(folder)));
    assert_eq!(project("this-project", "repo"), Err(HubInstallRefusal::Invalid), "nobody knows which folder that is");
    assert_eq!([project("all-projects", "/work/repo"), project("all-projects", "repo")], [Ok(None), Ok(None)]);
}

/// What the packages say of an install whose address did not answer.
#[derive(Clone, Debug)]
struct Unreached;

impl fmt::Display for Unreached {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("the address could not be reached")
    }
}

impl InstallFailure for Unreached {
    fn fault(&self) -> InstallFault {
        InstallFault::OutOfReach
    }
}

#[test]
fn an_install_of_a_chat_is_told_with_what_came_of_it() {
    let git = PackageId::new("mcp:git").unwrap();
    let subject = InstallSubject { id: git.clone(), digest: Sha256Digest::hash_bytes(b"git"), project: None };
    let parts = || InstalledNow {
        parts: vec![InstalledPart { kind: "mcp", host_name: String::from("git"), source_name: String::from("Git") }],
        ..InstalledNow::default()
    };
    let record = || HubRequestRecord::submitted(String::from("install_0001"), String::from("Git"));
    let on_its_way = |end: fn(InstallAnswer<Unreached>)| {
        let answer = InstallAnswer::default();
        let goes = Goes::OnItsWay(subject.clone(), answer.awaited());
        end(answer);
        goes
    };
    for (goes, told) in [
        (Goes::WasThere(subject.clone()), record().installed(&git, parts(), true)),
        (on_its_way(InstallAnswer::installed), record().installed(&git, parts(), false)),
        (on_its_way(std::mem::forget), record()),
        (
            on_its_way(|answer| answer.failed(Unreached)),
            record().failed(ChatInstallFailure::SourceUnreachable, Unreached.to_string()),
        ),
        (
            Goes::Nowhere(ChatInstallFailure::UnknownId, String::from("not offered")),
            record().failed(ChatInstallFailure::UnknownId, String::from("not offered")),
        ),
    ] {
        let case = format!("{goes:?}");
        let install = ChatInstall { asked: (), name: String::from("Git"), goes };
        let parts_of = |of: &InstallSubject| (*of == subject).then(parts);
        assert_eq!(HubRequestRecord::of(String::from("install_0001"), &install, parts_of), told, "{case}");
    }
}

#[test]
fn the_parts_of_a_package_are_told_by_the_names_the_engine_has_for_them() {
    let entry = |kind: &str, name: &str| json!({ "kind": kind, "id": format!("{kind}:{name}"), "sourceName": name });
    let package = installed(&[
        (entry("mcp", "github"), Some("github_2")),
        (entry("skill", "triage"), Some("triage")),
        // The engine has no name of its own for either.
        (entry("cloud", "review"), None),
        (entry("hook", "before"), None),
        // One a later version may bring.
        (entry("widget", "board"), Some("board")),
    ]);
    let part = |kind, host: &str, source: &str| InstalledPart {
        kind,
        host_name: host.to_owned(),
        source_name: source.to_owned(),
    };
    assert_eq!(InstalledPart::all_of(&package), [part("mcp", "github_2", "github"), part("skill", "triage", "triage")]);

    let is = || Readiness::of(&standing(|is| is.works = Works::Yes), Vec::new(), 0, false);
    let told = package.entries.iter().filter_map(|entry| PartDiagnosis::of(entry, is())).collect::<Vec<_>>();
    let diagnosis = |kind: &'static str, id: &str, name: &str| PartDiagnosis {
        component_id: id.to_owned(),
        kind,
        enabled: true,
        name: name.to_owned(),
        is: is(),
    };
    assert_eq!(
        told,
        [
            diagnosis("mcp", "mcp:github", "github_2"),
            diagnosis("skill", "skill:triage", "triage"),
            diagnosis("cloud", "cloud:review", "review"),
        ],
        "a diagnosis knows no hooks"
    );
    let off = RuntimeEntry { enabled: false, ..package.entries[0].clone() };
    assert!(PartDiagnosis::of(&off, is()).is_some_and(|part| !part.enabled));
}

#[test]
fn an_install_is_asked_after_by_the_name_the_tool_gave_it() {
    const KIND: &str = "codepuppy.hub.request.request";
    // The name of the install is beside the envelope's own id, as `pipe-parent-port.mjs` sends it.
    let message = json!({ "message": asked("buildHubRequestQuery(7, 'install_0001')") });
    let Ok(SidecarInbound::HubRequest(request)) = taken(KIND, message.clone()) else { panic!() };
    assert_eq!(request.request_id, "install_0001");

    let record = || HubRequestRecord::submitted(String::from("install_0001"), String::from("Git"));
    let part = |kind| InstalledPart { kind, host_name: String::from("git"), source_name: String::from("Git") };
    let git = PackageId::new("mcp:git").unwrap();
    let every =
        InstalledNow { parts: ["skill", "mcp", "command", "agent"].map(part).to_vec(), ..InstalledNow::default() };
    let reasons = [
        NotRunningReason::ForeignCode,
        NotRunningReason::Definition,
        NotRunningReason::Missing,
        NotRunningReason::AppId,
        NotRunningReason::Trigger,
        NotRunningReason::Protocol,
        NotRunningReason::Setting,
    ];
    let not_running = reasons.map(|reason| PartNotRunning::from(&NotRunning { name: String::from("x"), reason }));
    let own = InstalledNow { is_own: true, parts: Vec::new(), not_running: not_running.to_vec() };
    let sent = [
        Some(record()),
        Some(record().installed(&git, every, false)),
        Some(record().installed(&git, InstalledNow::default(), true)),
        Some(record().failed(ChatInstallFailure::UnknownId, String::from("mcp:git"))),
        Some(record().failed(ChatInstallFailure::SourceUnreachable, String::from("mcp:git"))),
        Some(record().failed(ChatInstallFailure::SourceChanged, String::from("mcp:git"))),
        Some(record().failed(ChatInstallFailure::TransactionFailed, String::from("mcp:git"))),
        Some(record().failed(ChatInstallFailure::ConsentRequired, String::from("mcp:git"))),
        None,
        Some(record().installed(&git, own, false)),
        Some(record().failed(ChatInstallFailure::NotSearched, String::from("mcp:git"))),
        Some(record().failed(ChatInstallFailure::InvalidDraft, String::from("mcp:git"))),
        Some(record().failed(ChatInstallFailure::NothingRunnable, String::from("mcp:git"))),
    ]
    .map(|record| HubRequestReply::Known { record })
    .into_iter()
    .chain([HubRequestReply::Failed { error: String::from("the packages cannot be read") }])
    .map(|reply| answered(KIND, message.clone(), &HostReply::HubRequest(reply)))
    .collect::<Vec<_>>();
    let read = parsed_by(&sent.iter().map(|sent| ("parseHubRequestReply", sent.clone())).collect::<Vec<_>>());
    assert_eq!(read, sent);
    assert_eq!(sent[1]["record"]["outcome"]["installed"].as_array().unwrap().len(), 4);
    assert_eq!(sent[2]["record"]["outcome"]["alreadyInstalled"], true);
    assert_eq!((&sent[3]["record"]["stage"], &sent[8]["record"]), (&json!("failed"), &Value::Null));
    let own = &sent[9]["record"]["outcome"];
    assert_eq!((&own["source"]["kind"], own["notRunning"].as_array().unwrap().len()), (&json!("created"), 7));
}

#[test]
fn a_tool_is_told_what_a_package_still_wants_but_nothing_the_user_typed() {
    const KIND: &str = "codepuppy.package.authorization.request";
    let message = asked("buildPackageAuthorizationQuery(7, 'package:github')");
    let Ok(SidecarInbound::PackageAuthorization(request)) = taken(KIND, message.clone()) else { panic!() };
    assert_eq!(request.package_id, "package:github");
    let by = |what: &str| WantedBy {
        component_id: String::from("mcp:github"),
        prerequisite_id: what.to_owned(),
        service_name: String::from("GitHub"),
        label: what.to_owned(),
    };
    let items = vec![
        AuthorizationItem::Secret { by: by("token"), saved: false },
        AuthorizationItem::McpOauth { by: by("oauth"), authenticated: false, status: "needs_auth" },
        AuthorizationItem::Option {
            by: by("organization"),
            key: String::from("organization"),
            value: "string",
            description: String::from("Which one"),
            required: true,
            sensitive: false,
            configured: false,
        },
    ];
    let sent = [
        PackageAuthorizationReply::known(request.package_id, items),
        PackageAuthorizationReply::failed(String::from("Package is not installed")),
    ]
    .map(|reply| answered(KIND, message.clone(), &HostReply::PackageAuthorization(reply)));
    assert_eq!(parsed_by(&sent.clone().map(|sent| ("parsePackageAuthorizationReply", sent))), sent);
    let kinds: Vec<_> = sent[0]["result"]["items"].as_array().unwrap().iter().map(|item| &item["kind"]).collect();
    assert_eq!(kinds, ["secret", "mcp-oauth", "option"]);
}

#[test]
fn what_a_package_wants_is_told_of_the_part_it_is_for_by_the_name_the_engine_has_for_that() {
    let package =
        installed(&[(json!({ "kind": "mcp", "id": "mcp:github", "sourceName": "github" }), Some("github_2"))]);
    let want = |part: Option<&str>, id: &str, is_there, what| Want {
        part: part.map(str::to_owned),
        id: id.to_owned(),
        label: format!("The {id}"),
        is_there,
        what,
    };
    let option = |kind, required, sensitive| Wanted::Option { kind, help: String::from("Which"), required, sensitive };
    let wants = vec![
        want(Some("mcp:github"), "login", true, Wanted::SignIn),
        want(Some("mcp:gone"), "login", false, Wanted::SignIn),
        want(Some("mcp:github"), "token", true, Wanted::Key),
        want(None, "spare", false, Wanted::Key),
        want(None, "team", true, option(SettingKind::Text, true, false)),
        want(None, "size", false, option(SettingKind::Number, false, false)),
        want(None, "live", false, option(SettingKind::Switch, false, true)),
    ];
    let by = |component: &str, prerequisite: &str, service: &str, label: &str| WantedBy {
        component_id: component.to_owned(),
        prerequisite_id: prerequisite.to_owned(),
        service_name: service.to_owned(),
        label: label.to_owned(),
    };
    let own = |key: &str, value, required, sensitive, configured| AuthorizationItem::Option {
        by: by("$package", &format!("package:github#option:{key}"), "GitHub", &format!("The {key}")),
        key: key.to_owned(),
        value,
        description: String::from("Which"),
        required,
        sensitive,
        configured,
    };
    let items = vec![
        AuthorizationItem::McpOauth {
            by: by("mcp:github", "login", "github_2", "The login"),
            authenticated: true,
            status: "connected",
        },
        AuthorizationItem::McpOauth {
            by: by("mcp:gone", "login", "GitHub", "The login"),
            authenticated: false,
            status: "needs_auth",
        },
        AuthorizationItem::Secret { by: by("mcp:github", "token", "github_2", "The token"), saved: true },
        AuthorizationItem::Secret { by: by("$package", "spare", "GitHub", "The spare"), saved: false },
        own("team", "string", true, false, true),
        own("size", "number", false, false, false),
        own("live", "boolean", false, true, false),
    ];
    assert_eq!(
        PackageAuthorizationReply::of(&package, "GitHub", wants),
        PackageAuthorizationReply::known(String::from("package:github"), items)
    );
}

pub(super) fn standing(change: impl FnOnce(&mut Standing)) -> Standing {
    let mut standing =
        Standing { is_on: true, allowed: Ok(()), waits: None, is_signed_in: false, works: Works::Unseen };
    change(&mut standing);
    standing
}

/// The words are those of `HubStateWord` and `HubReasonCode` of `packages/ext/host/main/codepuppy-sidecar-messages.ts` and
/// of `extension-status-projection.ts` of the released client.
#[test]
fn a_package_is_listed_with_how_it_is_and_with_what_the_user_can_do_about_it() {
    let failed = Works::Failed(None);
    let ways = [
        (standing(|is| is.is_on = false), "installed disabled", "disabled details"),
        (standing(|is| is.works = Works::Yes), "available", "enabled reconnect details"),
        (
            standing(|is| (is.works, is.is_signed_in) = (Works::Yes, true)),
            "available",
            "enabled reconnect reauthorize details",
        ),
        (standing(|_| {}), "installed not-loaded", "unknown details"),
        (standing(|is| is.works = Works::Loading), "reload-pending reload-waiting", "unknown details"),
        (standing(|is| is.works = Works::NotLoaded), "reload-pending reload-failed", "error details retry"),
        (standing(|is| is.works = failed), "installed not-loaded", "error reconnect details"),
        (
            standing(|is| (is.works, is.is_signed_in) = (failed, true)),
            "installed not-loaded",
            "authorized_disconnected reconnect reauthorize",
        ),
        (
            standing(|is| is.waits = Some(ConnectorWait::Key)),
            "installed not-loaded",
            "needs_config configure get_api_key",
        ),
        (standing(|is| is.waits = Some(ConnectorWait::SignIn)), "installed not-loaded", "needs_auth authorize"),
        (
            standing(|is| is.allowed = Err(Held::Unagreed(Unagreed::Code))),
            "installed not-loaded",
            "error details retry",
        ),
        (
            standing(|is| is.allowed = Err(Held::Broken(TripReason::ImportCrash))),
            "installed not-loaded",
            "startup_isolated details retry",
        ),
    ];
    let id = PackageId::new("package:github").unwrap();
    let project = InstallScope::Project { project_id: ProjectId::new("project-1").unwrap() };
    let row = |scope: &InstallScope, standing: &Standing, is_here: bool, keys: &[&str]| {
        let needs = ConnectorNeeds { secrets: keys.iter().map(|key| (*key).to_owned()).collect(), login: None };
        let connectors = ["b", "a"].map(|name| ConnectorDefinition {
            entry_id: format!("mcp:{name}"),
            name: name.to_owned(),
            endpoint: ConnectorEndpoint::Http { url: None, event_stream: false },
            needs: needs.clone(),
        });
        HubViewRow::installed(ListedPackage {
            key: &PackageKey { id: id.clone(), scope: scope.clone() },
            name: String::from("GitHub"),
            description: String::from("Issues"),
            is_on: standing.is_on,
            standing,
            is_here,
            connectors: connectors.to_vec(),
        })
    };
    let mut rows: Vec<_> = ways.iter().map(|(standing, ..)| row(&InstallScope::Global, standing, true, &[])).collect();
    rows.push(row(&project, &ways[1].0, false, &["TOKEN", "KEY"]));
    let request = HubViewRequest { directory: String::from("/w"), session_id: None, agent: None, query: None };
    let offered = [HubViewRow::offered(&package("mcp:git").definition, "en")];
    let view = HubViewReply::of(&request, rows, offered, None::<&str>, false);
    let items = ways.iter().enumerate().map(|(number, (standing, ..))| {
        let scope = if number == 0 { project.clone() } else { InstallScope::Global };
        HubStatusItem::of(&PackageKey { id: id.clone(), scope }, String::from("GitHub"), standing, true)
    });
    let skills_alone = HubStatusItem::of(
        &PackageKey { id: id.clone(), scope: InstallScope::Global },
        String::from("GitHub"),
        &ways[1].0,
        false,
    );
    let items = items.chain([skills_alone]).collect();

    let message = json!({ "id": 7, "directory": "/w" });
    let sent = [
        answered("codepuppy.hub.view.request", message.clone(), &HostReply::HubView(view)),
        answered("codepuppy.hub.status.request", message, &HostReply::HubStatus(HubStatusReply::Items { items })),
    ];
    let read = [("parseHubViewReply", sent[0].clone()), ("parseHubStatusReply", sent[1].clone())];
    assert_eq!(parsed_by(&read), sent);

    let listed = sent[0]["view"]["rows"].as_array().unwrap();
    let words = |row: &Value| {
        let words = [&row["state"], &row["stateReason"]["code"]].map(|word| word.as_str().map(str::to_owned));
        words.into_iter().flatten().collect::<Vec<_>>().join(" ")
    };
    let [.., elsewhere, offered] = listed.as_slice() else { panic!("{listed:?}") };
    assert_eq!((words(offered).as_str(), &offered["scope"]), ("not-installed", &Value::Null));
    assert_eq!((&offered["installed"], &offered["authorization"]), (&json!(false), &json!("none")));
    let stated = sent[1]["items"].as_array().unwrap();
    let whole = |item: &Value| {
        let actions = item["actions"].as_array().unwrap().iter();
        [&item["state"]].into_iter().chain(actions).map(|word| word.as_str().unwrap()).collect::<Vec<_>>().join(" ")
    };
    for ((standing, state, status), (row, item)) in ways.iter().zip(listed.iter().zip(stated)) {
        assert_eq!((words(row).as_str(), whole(item).as_str()), (*state, *status), "{standing:?}");
        assert_eq!((&row["enabled"], &row["scope"]), (&json!(standing.is_on), &json!("global")), "{standing:?}");
    }
    assert_eq!([&stated[0]["scopeKey"], &stated[1]["scopeKey"]], ["project-1", ""]);
    assert_eq!(whole(stated.last().unwrap()), "enabled details", "there is nothing to connect again");
    assert_eq!(elsewhere["authorization"], "secret:KEY,TOKEN");
    assert_eq!((words(elsewhere).as_str(), &elsewhere["scope"]), ("installed not-loaded", &json!("project")));
    assert_eq!(elsewhere["stateReason"]["detail"], "This package applies to another project");
}

#[test]
fn a_question_names_packages_by_their_words_and_by_what_is_in_them() {
    let works = standing(|is| is.works = Works::Yes);
    let row = |id: &str, name: &str, about: &str| {
        HubViewRow::installed(ListedPackage {
            key: &PackageKey { id: PackageId::new(id).unwrap(), scope: InstallScope::Global },
            name: name.to_owned(),
            description: about.to_owned(),
            is_on: true,
            standing: &works,
            is_here: true,
            connectors: Vec::new(),
        })
    };
    for (query, wanted) in [
        (None, vec!["package:github", "package:time"]),
        (Some(" GitHub "), vec!["package:github"]),
        (Some("时钟"), vec!["package:time"]),
        (Some("issues"), vec!["package:github"]),
        (Some("package:"), vec!["package:github", "package:time"]),
        (Some("nothing of it"), vec![]),
    ] {
        let query = query.map(str::to_owned);
        let request = HubViewRequest { directory: String::from("/w"), session_id: None, agent: None, query };
        let rows = vec![row("package:github", "GitHub", "Issues and pull requests"), row("package:time", "时钟", "")];
        let HubViewReply::View { view } = HubViewReply::of(&request, rows, [], None::<&str>, true) else {
            panic!("it is told")
        };
        assert_eq!(view.rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(), wanted, "{:?}", request.query);
    }

    let parts = [("mcp:github", "mcp"), ("skill:review", "skill")];
    for (package_id, kind, wanted) in [
        (None, None, true),
        (Some("package:github"), None, true),
        (Some("skill:review"), None, true),
        (Some("package:time"), None, false),
        (None, Some("skill"), true),
        (None, Some("agent"), false),
        (Some("mcp:github"), Some("agent"), false),
    ] {
        let (package_id, kind) = (package_id.map(str::to_owned), kind.map(str::to_owned));
        let request = HubStatusRequest { directory: String::from("/w"), package_id, kind };
        assert_eq!(request.is_about("package:github", parts.into_iter()), wanted, "{request:?}");
    }
}

#[test]
fn the_diagnosis_says_of_every_part_what_keeps_it_from_working() {
    const KIND: &str = "codepuppy.hub.diagnostics.request";
    let message = json!({ "type": KIND, "id": 7, "directory": "/work/repo" });
    let Ok(SidecarInbound::HubDiagnostics(request)) = taken(KIND, message.clone()) else { panic!() };
    assert_eq!(request.directory.as_deref(), Some("/work/repo"));
    assert!(
        matches!(taken(KIND, json!({ "id": 7 })), Ok(SidecarInbound::HubDiagnostics(asked)) if asked.directory.is_none())
    );

    let key = || vec![MissingKey { id: String::from("token"), label: String::from("GitHub token") }];
    let failed = |failure| Works::Failed(Some(failure));
    let ways = [
        (standing(|is| is.works = Works::Yes), "not_required", "connected", "loaded"),
        (standing(|is| (is.works, is.is_signed_in) = (Works::Yes, true)), "authenticated", "connected", "loaded"),
        (standing(|is| is.waits = Some(ConnectorWait::Key)), "needs_api_key", "not_applicable", "unknown"),
        (standing(|is| is.works = Works::NeedsSignIn), "needs_auth", "not_applicable", "loaded"),
        (standing(|is| is.works = failed(ConnectorFailure::NotStarted)), "not_required", "disconnected", "loaded"),
        (
            standing(|is| is.works = failed(ConnectorFailure::FolderNoRepository)),
            "not_required",
            "inapplicable",
            "loaded",
        ),
        (standing(|is| is.works = Works::NotLoaded), "not_required", "not_applicable", "failed"),
        (standing(|is| is.allowed = Err(Held::Unagreed(Unagreed::Code))), "not_required", "not_applicable", "failed"),
        (standing(|is| is.allowed = Err(Held::Broken(TripReason::ImportCrash))), "not_required", "tripped", "tripped"),
        (standing(|is| is.is_on = false), "not_required", "not_applicable", "not_applicable"),
    ];
    let parts = ways.iter().enumerate().map(|(number, (standing, ..))| PartDiagnosis {
        component_id: format!("mcp:{number}"),
        kind: "mcp",
        enabled: standing.is_on,
        name: format!("part {number}"),
        is: Readiness::of(standing, key(), 5, true),
    });
    let status = HubStatusItem {
        package_id: String::from("package:github"),
        scope_key: String::new(),
        name: Some(String::from("GitHub")),
        state: String::from("needs_config"),
        actions: vec![String::from("configure")],
        operation: String::from("idle"),
        observation: StatusObservation::Current,
    };
    let of_all = Readiness::of(&ways[2].0, key(), 5, true);
    let line = "g3 [@codepuppy/ext] {\"event\":\"secret-mask.failed\",\"phase\":\"read\",\"errorCode\":\"SQLITE_BUSY\",\
                \"sourceKind\":\"npmrc\",\"outcome\":\"file-deferred\",\"tool\":\"shell\"}";
    let report = DiagnosticsReport {
        version: String::from("0.4.0"),
        channel: String::from("prod"),
        os: String::from("darwin 26.3 arm64"),
        extensions: vec![PackageDiagnosis::of(status, true, 1_798_000_000_000, of_all, parts.collect())],
        diagnostics: vec![UnmaskedSecret::told_in(line, 1_798_000_000_001).unwrap()],
    };
    let sent = [HubDiagnosticsReply::Report { report }, HubDiagnosticsReply::Failed { error: String::from("gone") }]
        .map(|reply| answered(KIND, message.clone(), &HostReply::HubDiagnostics(reply)));
    assert_eq!(parsed_by(&sent.clone().map(|sent| ("parseHubDiagnosticsReply", sent))), sent);
    let told = &sent[0]["report"]["extensions"][0];
    for (part, (standing, auth, connection, loaded)) in told["components"].as_array().unwrap().iter().zip(&ways) {
        let of = [&part["auth"]["kind"], &part["connection"]["kind"], &part["loaded"]];
        assert_eq!(of, [*auth, *connection, *loaded], "{standing:?}");
    }
    assert_eq!(told["readiness"]["auth"]["missingKeys"][0]["label"], "GitHub token");
}

/// The lines are those of `secretDiagnostic` (`packages/ext/src/secret-diagnostics.ts`).
#[test]
fn what_an_engine_could_not_mask_is_told_by_names_alone() {
    let line = |fields: Value| format!("[@codepuppy/ext] {fields}");
    let whole = json!({ "event": "secret-mask.failed", "phase": "scan", "errorCode": "EIO", "sourceKind": "netrc",
        "outcome": "file-uncovered" });
    let with = |field: &str, value: Value| {
        let mut fields = whole.clone();
        fields[field] = value;
        UnmaskedSecret::told_in(&line(fields), 5)
    };
    assert!(UnmaskedSecret::told_in(&line(whole.clone()), 5).is_some());
    assert!(with("tool", json!("codepuppy:hub_search")).is_some());
    for (field, value) in [
        ("event", json!("other")),
        ("phase", json!("the text of a file")),
        ("errorCode", json!("E".repeat(65))),
        ("sourceKind", json!("/Users/someone/.netrc")),
        ("outcome", json!("")),
        ("tool", json!("a b")),
        ("detail", json!("something more")),
    ] {
        assert_eq!(with(field, value), None, "{field}");
    }
    assert_eq!(UnmaskedSecret::told_in(&whole.to_string(), 5), None, "not a line of the extension");
}
