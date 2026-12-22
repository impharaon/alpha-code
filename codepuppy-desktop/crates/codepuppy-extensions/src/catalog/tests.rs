//! The payload alpha-web published and signed (`packages/ui-mac/resources/catalog-v2/snapshot.json`)
//! and its controlled variants.

use serde_json::json;

use super::*;
use crate::definition::{ConnectorEndpoint, PackageText};

fn published() -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../packages/ui-mac/resources/catalog-v2/snapshot.json");
    let bundle: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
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
