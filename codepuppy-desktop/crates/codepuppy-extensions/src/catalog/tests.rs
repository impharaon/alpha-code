//! The payload alpha-web published and signed (`tests/samples/catalog-v2/snapshot.json`)
//! and its controlled variants.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::json;

use super::*;
use crate::archive::ArchiveRefusal;
use crate::catalog_files::NotPublished;
use crate::definition::{ConnectorEndpoint, PackageText};
use crate::package_validator::AdmissionDiagnosticCode;

fn published() -> Value {
    let bundle = include_str!("../../../../tests/samples/catalog-v2/snapshot.json");
    let bundle: Value = serde_json::from_str(bundle).unwrap();
    serde_json::from_str(bundle["channels"]["stable"]["payload"]["body"].as_str().unwrap()).unwrap()
}

fn read(payload: &Value) -> Result<PluginCatalog, CatalogRefusal> {
    PluginCatalog::read(payload.to_string().as_bytes(), payload["version"].as_str().unwrap())
}

fn find<'a>(catalog: &'a PluginCatalog, id: &str) -> &'a CatalogPackage {
    catalog.packages.iter().find(|package| package.definition.id.as_str() == id).unwrap()
}

#[test]
fn the_published_catalog_reads_whole() {
    let payload = published();
    let catalog = read(&payload).unwrap();
    assert_eq!(catalog.packages.len(), payload["packages"].as_array().unwrap().len());
    assert!(catalog.needs_newer_app.is_empty());

    let fetch = find(&catalog, "mcp:fetch");
    assert_eq!(fetch.definition.text("zh").name, "网页读取（fetch）");
    assert!(fetch.payload.as_ref().unwrap().url.starts_with("https://codepuppy.cn/catalog/v2/packages/mcp.fetch/"));
    let command = ["uvx", "--with=mcp==1.29.0", "mcp-server-fetch@2026.6.4"].map(|part| Some(part.to_owned()));
    assert_eq!(fetch.definition.connectors[0].endpoint, ConnectorEndpoint::Stdio { command: command.to_vec() });
    assert!(fetch.definition.connectors[0].needs.is_empty());

    let kit = &find(&catalog, "package:dev-kit").definition;
    assert_eq!((kit.text("zh").name.as_str(), kit.text("en").name.as_str()), ("开发工具包", "Developer kit"));
    assert_eq!(
        kit.text("fr"),
        &PackageText { name: String::from("开发工具包"), description: kit.text("fr").description.clone() }
    );

    let supabase = &find(&catalog, "package:supabase").definition.connectors[0];
    assert!(
        matches!(&supabase.endpoint, ConnectorEndpoint::Http { url: Some(url), event_stream: false } if url.starts_with("https://"))
    );
    assert!(supabase.needs.login.is_some() && supabase.needs.secrets.is_empty());
    let github = &find(&catalog, "package:github").definition.connectors[0];
    assert_eq!(github.needs.secrets, vec![String::from("GITHUB_PERSONAL_ACCESS_TOKEN")]);
}

/// The ZIP alpha-web published for 开发工具包.
const KIT: &[u8] = include_bytes!(
    "../../../../tests/samples/catalog-v2/packages/package.dev-kit-d7fc23731ae5b15f137a8b6edafb2962a3eb51b925c6dc094e3af39f560c6447.zip"
);

#[test]
fn the_files_of_a_package_are_exactly_what_the_signed_catalog_says_they_are() {
    let catalog = read(&published()).unwrap();
    let files = |package: &CatalogPackage, comes: &[u8]| {
        let asked = RefCell::new(None);
        let read: Result<_, NotPublished> = package.files(&|url: &str, within: Duration, most: usize| {
            asked.replace(Some((url.to_owned(), within.as_secs(), most)));
            Ok(comes.to_vec())
        });
        (read, asked.into_inner())
    };

    let kit = find(&catalog, "package:dev-kit");
    let (read, asked) = files(kit, KIT);
    let address = |package: &CatalogPackage| package.payload.as_ref().unwrap().url.clone();
    assert_eq!(asked, Some((address(kit), 30, KIT.len())));
    let read = read.unwrap();
    assert!(!read.is_empty() && crate::conversion::verify_files(&kit.definition, &read).is_ok());

    // A larger one has the time a slow line needs for it, and one without files asks nobody.
    let design = find(&catalog, "package:design");
    assert_eq!(files(design, b"").1, Some((address(design), 86, 5_637_393)));
    let none = CatalogPackage { payload: None, ..kit.clone() };
    assert_eq!(files(&none, KIT), (Ok(BTreeMap::new()), None));

    let mut other = KIT.to_vec();
    *other.last_mut().unwrap() ^= 1;
    assert_eq!(files(kit, &other).0, Err(NotPublished::WrongContent));
    assert_eq!(files(kit, KIT.split_last().unwrap().1).0, Err(NotPublished::WrongSize));
    let mut unlisted = kit.clone();
    unlisted.definition.tree.clear();
    let refused = files(&unlisted, KIT).0;
    assert!(matches!(refused, Err(NotPublished::Archive(ArchiveRefusal::UnexpectedEntry(_)))), "{refused:?}");
}

#[test]
fn a_package_carries_its_entries_that_run_in_the_cloud_whole() {
    let payload = published();
    let catalog = read(&payload).unwrap();
    let tasks = &find(&catalog, "package:cloud-tasks").definition;
    let ids: Vec<&str> = tasks.cloud.iter().filter_map(|entry| entry["id"].as_str()).collect();
    assert_eq!(ids, ["cloud:code-review", "cloud:research", "cloud:docs"]);
    let entries = payload["packages"].as_array().unwrap().iter().find(|own| own["id"] == "package:cloud-tasks");
    let entries = entries.unwrap()["manifest"]["entries"].as_array().unwrap();
    assert!(tasks.cloud.iter().all(|entry| entries.contains(entry)));
    assert!(find(&catalog, "package:github").definition.cloud.is_empty());
}

#[test]
fn a_newer_package_is_named_and_never_interpreted() {
    let mut payload = published();
    payload["packages"][0]["minKernelRevision"] = json!(KERNEL_REVISION + 1);
    payload["packages"][0]["manifest"] = json!({ "schema": "codepuppy.plugin-package.v99" });
    let catalog = read(&payload).unwrap();
    assert_eq!(catalog.needs_newer_app[0].as_str(), payload["packages"][0]["id"].as_str().unwrap());
    assert_eq!(catalog.packages.len(), payload["packages"].as_array().unwrap().len() - 1);
}

#[test]
fn a_catalog_with_one_malformed_package_is_refused_whole() {
    let with = |change: &dyn Fn(&mut Value)| {
        let mut payload = published();
        change(&mut payload);
        read(&payload).unwrap_err()
    };
    let id = PackageId::new(published()["packages"][0]["id"].as_str().unwrap()).unwrap();
    let package = |refusal| CatalogRefusal::Package { id: id.clone(), refusal };
    assert_eq!(
        with(&|payload| payload["packages"][1] = payload["packages"][0].clone()),
        CatalogRefusal::DuplicatePackage(id.clone())
    );
    assert_eq!(
        with(&|payload| payload["packages"][0]["manifest"]["id"] = json!("mcp:other")),
        package(InstallRefusal::Contradicts("packageId"))
    );
    assert_eq!(
        with(&|payload| payload["packages"][0]["minKernelRevision"] = json!(1)),
        package(InstallRefusal::Contradicts("minKernelRevision"))
    );
    assert_eq!(
        with(&|payload| drop(payload["packages"][0].as_object_mut().unwrap().remove("payloadBytes"))),
        package(InstallRefusal::Unreadable("payload"))
    );
    assert_eq!(with(&|payload| payload["extra"] = json!(1)), CatalogRefusal::SchemaInvalid);
    assert_eq!(with(&|payload| payload["packages"][0]["extra"] = json!(1)), CatalogRefusal::SchemaInvalid);
    let body = published().to_string();
    assert_eq!(PluginCatalog::read(body.as_bytes(), "1.0"), Err(CatalogRefusal::VersionMismatch));
}

/// T08: the catalogs `packages/codepuppy-kernel/src/decoder.test.ts` runs. A newer package is set
/// aside, a malformed one refuses the catalog with the kernel's own findings about it.
#[test]
fn shared_corpus_catalogs_keep_or_refuse_the_same_packages() {
    let corpus = crate::tests::corpus::definitions();
    let cases = corpus["cases"].as_array().unwrap();
    for item in corpus["catalogs"].as_array().unwrap() {
        let name = item["name"].as_str().unwrap();
        let envelopes = item["packages"].as_array().unwrap().iter().map(|envelope| {
            let mut envelope = envelope.clone();
            let case = envelope.as_object_mut().unwrap().remove("case").unwrap();
            let case = cases.iter().find(|item| item["name"] == case).unwrap();
            let manifest: Value = serde_json::from_str(&crate::tests::corpus::text(&corpus, case)).unwrap();
            if envelope.get("id").is_none() {
                envelope["id"] = manifest["id"].clone();
            }
            envelope["manifest"] = manifest;
            envelope
        });
        let catalog = read(&json!({
            "schema": CATALOG_SCHEMA,
            "version": "2026-12-23.1",
            "generatedAt": "2026-12-23T00:00:00Z",
            "kernelRevision": item.get("kernelRevision").cloned().unwrap_or(json!(9)),
            "packages": envelopes.collect::<Vec<_>>(),
        }));
        let refusal = match (&item["kernel"], catalog) {
            (Value::Array(_), Err(refusal)) => refusal,
            (kept @ Value::Object(_), Ok(catalog)) => {
                let usable: Vec<&str> = catalog.packages.iter().map(|package| package.definition.id.as_str()).collect();
                let newer: Vec<&str> = catalog.needs_newer_app.iter().map(PackageId::as_str).collect();
                assert_eq!(json!({ "usable": usable, "needsNewerApp": newer }), *kept, "{name}");
                continue;
            }
            (_, answer) => panic!("{name}: {answer:?}"),
        };
        // The kernel's findings when it is the definition that is refused, and otherwise this host's own reason.
        match &refusal {
            CatalogRefusal::Package { id, refusal: InstallRefusal::Rejected(rejection) } => {
                let index = item["packages"].as_array().unwrap().len() - 1;
                let found: Vec<Value> = rejection
                    .diagnostics
                    .iter()
                    .map(|found| {
                        let code = match &found.code {
                            AdmissionDiagnosticCode::Definition(code) => code.as_str(),
                            AdmissionDiagnosticCode::UnsupportedKernelRevision { .. } => "kernel-too-old",
                            other => panic!("{name}: {other:?}"),
                        };
                        json!([code, format!("/packages/{index}/manifest{}", found.pointer)])
                    })
                    .collect();
                assert_eq!((json!(found), &item["native"]), (item["kernel"].clone(), &Value::Null), "{name}");
                assert_eq!(*id, refused_id(&corpus, &item["packages"][index]), "{name}");
            }
            CatalogRefusal::Package { id, refusal } => {
                let reasons = crate::tests::corpus::own_reasons(refusal).join(", ");
                assert_eq!(json!(format!("Package({}, {reasons})", id.as_str())), item["native"], "{name}");
            }
            CatalogRefusal::DuplicatePackage(id) => {
                assert_eq!(json!(format!("DuplicatePackage({})", id.as_str())), item["native"], "{name}");
            }
            other => assert_eq!(json!(format!("{other:?}")), item["native"], "{name}"),
        }
    }
}

/// The id an envelope of the corpus gives its package: its own, or the one of the definition.
fn refused_id(corpus: &Value, envelope: &Value) -> PackageId {
    let case = corpus["cases"].as_array().unwrap().iter().find(|case| case["name"] == envelope["case"]).unwrap();
    let manifest: Value = serde_json::from_str(&crate::tests::corpus::text(corpus, case)).unwrap();
    PackageId::new(envelope.get("id").unwrap_or(&manifest["id"]).as_str().unwrap()).unwrap()
}

#[test]
fn every_run_asks_the_catalog_once_and_a_page_that_opens_after_a_failure_or_ten_minutes() {
    let ten_minutes_nanos: u64 = 10 * 60 * 1_000_000_000;
    let t0 = MonotonicInstant::from_nanos(1_000);
    let mut freshness = CatalogFreshness::default();
    assert_eq!(freshness.reading(false), CatalogReadingState::Loading);
    assert_eq!(freshness.reading(true), CatalogReadingState::Known);
    assert!(freshness.is_due(false, t0), "a run asks once, though no page is opened");
    assert!(freshness.is_due(true, t0));

    freshness.record(t0, true);
    assert!(!freshness.is_due(false, t0));
    assert_eq!(freshness.reading(false), CatalogReadingState::Loading);
    let at_boundary = false;
    let past_boundary = true;
    assert_eq!(freshness.is_due(true, MonotonicInstant::from_nanos(t0.nanos() + ten_minutes_nanos)), at_boundary);
    assert_eq!(freshness.is_due(true, MonotonicInstant::from_nanos(t0.nanos() + ten_minutes_nanos + 1)), past_boundary);
    assert_eq!(
        freshness.is_due(false, MonotonicInstant::from_nanos(t0.nanos() + ten_minutes_nanos + 1)),
        at_boundary,
        "staying on an already-open page must not auto-refetch"
    );

    freshness.record(t0, false);
    assert_eq!(freshness.reading(false), CatalogReadingState::Failed);
    assert_eq!(freshness.reading(true), CatalogReadingState::Known);
    assert!(freshness.is_due(true, t0), "reopening after a failed check retries immediately");
    assert!(!freshness.is_due(false, t0));

    freshness.reset();
    assert!(freshness.is_due(false, t0));
}

#[test]
fn the_catalog_is_asked_for_nobody_until_it_answered_and_a_page_is_come_to_once() {
    let now = MonotonicInstant::from_nanos(1_000);
    let mut freshness = CatalogFreshness::default();
    let comes = [false, true, true, false, true].map(|is_open| freshness.opens(is_open));
    assert_eq!(comes, [false, true, false, false, true], "it stays open, and is opened again");

    assert!(!freshness.is_asked());
    freshness.begin();
    // Somebody pressed for it meanwhile, or an engine asked. What was begun goes on.
    freshness.record(now, true);
    assert!(freshness.is_asked());
    freshness.read(now, false);
    assert!(!freshness.is_asked());
    assert_eq!(freshness.reading(false), CatalogReadingState::Failed, "that is what it came to");
}

#[test]
fn catalog_summary_prefers_updates_over_withdrawn_and_reports_up_to_date_when_both_zero() {
    assert_eq!(CatalogSummary::of(0, 0), CatalogSummary::UpToDate);
    assert_eq!(CatalogSummary::of(0, 2), CatalogSummary::NotListed(2));
    assert_eq!(CatalogSummary::of(3, 0), CatalogSummary::UpdatesFound(3));
    assert_eq!(CatalogSummary::of(2, 5), CatalogSummary::UpdatesFound(2));
}
