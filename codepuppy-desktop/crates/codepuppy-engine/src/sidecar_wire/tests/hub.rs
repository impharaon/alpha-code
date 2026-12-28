//! What the assistant's tools ask about packages, as those tools write it, and the answers as they read them.

use std::sync::Arc;

use codepuppy_extensions::assistant::{InstallPlan, Reaches, search};
use codepuppy_extensions::catalog::{CatalogPackage, PluginCatalog};
use codepuppy_extensions::chat_install::ChatInstallFailure;
use codepuppy_extensions::connector_failure::ConnectorFailure;
use codepuppy_extensions::standing::{ConnectorWait, Held, Standing, Unagreed, Works};
use codepuppy_extensions::supervisor::TripReason;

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

fn package(id: &str) -> Arc<CatalogPackage> {
    published().into_iter().find(|package| package.definition.id.as_str() == id).unwrap()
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
                Candidate::of(found, installed)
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
    let created = json!({ "type": KIND, "id": 7, "ref": { "kind": "created", "draft": { "searchId": "s", "name": "n",
        "description": "d", "files": [{ "path": "a.md", "text": "x" }] } } });
    let Ok(SidecarInbound::HubInstallSubject(created)) = taken(KIND, created) else { panic!() };
    assert!(matches!(created.subject, InstallSubjectRef::Created(_)));

    let shown = |id: &str| {
        let package = package(id);
        HubInstallSubjectReply::shown(InstallPlan::of(&package, "zh"), &package.definition.digest)
    };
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
    let every = ["skill", "mcp", "command", "agent"].map(part);
    let sent = [
        Some(record()),
        Some(record().installed(&git, every.to_vec(), false)),
        Some(record().installed(&git, Vec::new(), true)),
        Some(record().failed(ChatInstallFailure::UnknownId, String::from("mcp:git"))),
        Some(record().failed(ChatInstallFailure::SourceUnreachable, String::from("mcp:git"))),
        Some(record().failed(ChatInstallFailure::SourceChanged, String::from("mcp:git"))),
        Some(record().failed(ChatInstallFailure::TransactionFailed, String::from("mcp:git"))),
        Some(record().failed(ChatInstallFailure::ConsentRequired, String::from("mcp:git"))),
        None,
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

fn standing(change: impl FnOnce(&mut Standing)) -> Standing {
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
