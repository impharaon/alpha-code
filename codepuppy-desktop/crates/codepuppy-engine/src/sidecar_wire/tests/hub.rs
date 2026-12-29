//! What the assistant's tools ask about packages, as those tools write it, and the answers as they read them.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_extensions::assistant::{Asked, InstallPlan, Place, Reaches, search};
use codepuppy_extensions::catalog::{CatalogPackage, PluginCatalog};
use codepuppy_extensions::chat_install::{ChatInstall, ChatInstallFailure, Goes, InstallFailure, InstallFault};
use codepuppy_extensions::connector_failure::ConnectorFailure;
use codepuppy_extensions::governance::InstallSubject;
use codepuppy_extensions::install_desk::InstallAnswer;
use codepuppy_extensions::own_plugin::ONE_CONNECTOR_NEEDED;
use codepuppy_extensions::provenance::{NotRunning, NotRunningReason};
use codepuppy_extensions::settings::SettingKind;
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
    let result = SearchResult {
        search_id: String::from("search-1"),
        query: request.query,
        sources: vec![
            PlaceAsked::Ok { source: PackagePlace::Catalog, matched, skipped: 0 },
            PlaceAsked::Failed {
                source: PackagePlace::McpRegistry,
                reason: PlaceFault::Network,
                detail: String::from("not asked"),
            },
        ],
        candidates: found
            .into_iter()
            .map(|found| {
                let installed = (found.id.as_str() == "mcp:git").then_some(false);
                Candidate::of(Place::Catalog, found, installed)
            })
            .collect(),
    };
    let sent = [SourcesSearchReply::Found { result }, SourcesSearchReply::Failed { error: String::from("gone") }]
        .map(|reply| answered(KIND, message.clone(), &HostReply::SourcesSearch(reply)));
    assert_eq!(parsed_by(&sent.clone().map(|sent| ("parseSourcesSearchReply", sent))), sent);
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
    assert_eq!(sent[0]["result"]["sources"][1]["source"], "mcp-registry");
}

#[test]
fn a_search_tells_of_the_places_it_went_to_and_that_one_is_silent_is_not_that_nothing_fits() {
    const KIND: &str = "codepuppy.sources.search.request";
    let packages = published();
    let is_on = |id: &PackageId| (id.as_str() == "mcp:git").then_some(false);
    let of = |found| {
        let asked = [Asked { place: Place::Catalog, found }];
        SearchResult::of(String::from("search-1"), String::from("git"), asked, is_on)
    };

    let found = search(&packages, "git", "zh");
    let result = of(Some(found.clone()));
    assert_eq!((result.search_id.as_str(), result.query.as_str()), ("search-1", "git"));
    let matched = found.len();
    let catalog = |matched| vec![PlaceAsked::Ok { source: PackagePlace::Catalog, matched, skipped: 0 }];
    assert_eq!(result.sources, catalog(matched));
    let candidates = found.into_iter().map(|found| {
        let installed = is_on(&found.id);
        Candidate::of(Place::Catalog, found, installed)
    });
    assert_eq!(result.candidates, candidates.collect::<Vec<_>>());
    let none = of(Some(Vec::new()));
    assert_eq!((&none.sources, none.candidates.len()), (&catalog(0), 0));
    let silent = of(None);
    let (source, reason) = (PackagePlace::Catalog, PlaceFault::Format);
    let detail = String::from("Customization catalog is unavailable");
    let failed = vec![PlaceAsked::Failed { source, reason, detail }];
    assert_eq!((&silent.sources, silent.candidates.len()), (&failed, 0));

    // The tool reads an answer that tells of fewer places than there are.
    let message = asked("buildSourcesSearchRequest({ id: 7, directory: '/work/repo', query: 'git' })");
    let sent = [result, none, silent]
        .map(|result| answered(KIND, message.clone(), &HostReply::SourcesSearch(SourcesSearchReply::Found { result })));
    assert_eq!(parsed_by(&sent.clone().map(|sent| ("parseSourcesSearchReply", sent))), sent);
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
    assert_eq!(request.connector.and_then(|connector| connector.loopback_ports), Some(vec![8080]));

    let shown = |id: &str| {
        let package = package(id);
        HubInstallSubjectReply::shown(InstallPlan::of(&package, "zh"), &package.definition.digest)
    };
    let dev_kit = package("package:dev-kit").definition.clone();
    let mut everywhere = InstallPlan::of(&package("mcp:git"), "zh");
    everywhere.reaches = vec![
        Reaches::Ports { name: String::from("Sketchpad"), ports: vec![9876, 9877] },
        Reaches::App { identifier: String::from("org.example.notes") },
        Reaches::Container { image: format!("acme/box@sha256:{HEX}") },
    ];
    let sent = [
        shown("mcp:git"),
        shown("package:supabase"),
        HubInstallSubjectReply::shown(everywhere, &Sha256Digest::hash_bytes(b"")),
        HubInstallSubjectReply::shown(InstallPlan::of_own(&dev_kit, "zh"), &dev_kit.digest),
        HubInstallSubjectReply::failed(InstallSubjectFailure::UnknownEntry),
        HubInstallSubjectReply::failed(InstallSubjectFailure::Unavailable),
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
    // One that is listed goes by its id, and what is neither is no install.
    let listed = HubInstallSubjectRequest::of_call(&json!({ "id": "mcp:git" })).unwrap();
    assert_eq!(
        (listed.asked(), listed.scope),
        (AskedInstall::Listed("mcp:git"), Some(InstallSubjectScope::AllProjects))
    );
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
