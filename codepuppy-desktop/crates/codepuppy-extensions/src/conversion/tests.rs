//! The kernel's own converter output over the pinned plugin fixtures, held against what this side
//! reads, digests and admits (T08). `testdata/generate-converted-plugins.ts` wrote the samples; the
//! v1 digests are the ones `plugin-conversion.test.ts` holds that converter to.

use std::path::Path;

use codepuppy_contracts::entities::{ContentDigest, InstallScope, ProjectId};
use serde_json::json;

use super::*;
use crate::admission::{
    ClaimedComponent, ClaimedGrant, ClaimedMaterialization, HOST_CODE_CAPABILITY, LedgerEntryKind,
    PackageAdmissionInput, admit, canonical_json,
};
use crate::catalog::PluginCatalog;
use crate::catalog_trust::version_less;
use crate::encoding::decode_base64;
use crate::host_code::{HostCodeRefusal, prepare_runtime, source_key};
use crate::package_validator::package_content_digest;

fn json_file(path: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(path);
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn goldens() -> Value {
    json_file("testdata/converted-plugins.json")
}

/// One recorded conversion: the converter's own bytes and what they parse to.
struct Sample {
    name: String,
    text: Vec<u8>,
    plugin: ConvertedPlugin,
    recorded: Value,
}

fn samples() -> Vec<Sample> {
    let bytes = |value: &Value| decode_base64(value.as_str().unwrap()).unwrap();
    goldens()["samples"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(name, sample)| {
            let text = bytes(&sample["definition"]);
            let files = sample["files"].as_object().unwrap();
            let plugin = ConvertedPlugin {
                definition: serde_json::from_slice(&text).unwrap(),
                files: files.iter().map(|(path, content)| (path.clone(), bytes(content))).collect(),
            };
            Sample { name: name.clone(), text, plugin, recorded: sample.clone() }
        })
        .collect()
}

fn sample(name: &str) -> ConvertedPlugin {
    samples().into_iter().find(|sample| sample.name == name).unwrap().plugin
}

/// The install an importer asks for: everything the definition declares, granted.
fn install(value: &Value, runtime: Option<ContentDigest>, scope: InstallScope) -> Result<(), InstallRefusal> {
    let definition = PackageDefinition::read(value).unwrap();
    let source = source_key(value).unwrap_or_else(|| String::from("folder:sample"));
    let host_code = |kind| kind == LedgerEntryKind::HostPlugin;
    let admitted = admit(&PackageAdmissionInput {
        package_id: definition.id.clone(),
        target_scope: scope,
        manifest_json: &definition.json,
        manifest_digest: definition.digest,
        materialization: ClaimedMaterialization::Copy { content: definition.content },
        source_key: definition.host_code.then_some(source.as_str()),
        components: definition
            .entries
            .iter()
            .map(|entry| ClaimedComponent {
                entry_id: &entry.id,
                kind: entry.kind,
                runtime: runtime.filter(|_| host_code(entry.kind)),
            })
            .collect(),
        grants: definition
            .host_code
            .then_some(ClaimedGrant { capability: HOST_CODE_CAPABILITY, source_key: Some(source.as_str()) })
            .into_iter()
            .collect(),
    })?;
    assert_eq!(admitted.manifest_json, definition.json);
    assert_eq!(admitted.components.len(), definition.entries.len());
    Ok(())
}

#[test]
fn converted_definitions_keep_their_bytes_digests_and_diagnostics() {
    let samples = samples();
    assert_eq!(samples.len(), 10);
    for Sample { name, text, plugin, recorded } in samples {
        assert_eq!(canonical_json(&plugin.definition).as_bytes(), text, "{name}: canonical JSON");
        let accepted = plugin.clone().accept().unwrap_or_else(|refusal| panic!("{name}: {refusal:?}"));
        assert_eq!(accepted.definition.digest.to_hex(), recorded["definitionSha256"].as_str().unwrap(), "{name}");
        assert_eq!(package_content_digest(&accepted.definition.tree), accepted.definition.content, "{name}: tree");
        let notices: Vec<Value> = accepted.notices.iter().map(|notice| json!([notice.path, notice.code])).collect();
        assert_eq!(Value::Array(notices), recorded["diagnostics"], "{name}: diagnostics in converter order");
        assert_eq!(accepted.files, plugin.files);
    }
}

#[test]
fn converted_definitions_match_the_recorded_v1_converter() {
    let parity = json_file("../../../packages/codepuppy-kernel/test/converter-v1-parity.json");
    let fields: Vec<&str> = parity["fields"].as_array().unwrap().iter().map(|field| field.as_str().unwrap()).collect();
    let mut compared = 0;
    for Sample { name, plugin, .. } in samples() {
        let Some(expected) = parity["samples"].get(&name) else { continue };
        let mut covered = serde_json::Map::new();
        for field in &fields {
            if let Some(value) = plugin.definition.get(*field) {
                covered.insert((*field).to_owned(), value.clone());
            }
        }
        // v1 reported engine modules as diagnostics; V2 carries them as entries.
        let without = |items: &Value, field: &str, value: &str| -> Value {
            items.as_array().unwrap().iter().filter(|item| item[field] != value).cloned().collect()
        };
        covered.insert(String::from("entries"), without(&plugin.definition["entries"], "kind", "opencode-plugin"));
        covered.insert(
            String::from("diagnostics"),
            without(&plugin.definition["diagnostics"], "code", "native-js-plugin"),
        );
        let digest = Sha256Digest::hash_bytes(canonical_json(&Value::Object(covered)).as_bytes());
        assert_eq!(digest.to_hex(), expected.as_str().unwrap(), "{name}");
        compared += 1;
    }
    assert_eq!(compared, 9, "every recorded sample but the controlled variant has a v1 digest");
}

#[test]
fn every_converted_plugin_is_admitted_globally_and_for_a_project() {
    let project = InstallScope::Project { project_id: ProjectId::new("p-1").unwrap() };
    for Sample { name, plugin, .. } in samples() {
        let runtime = plugin.definition["risk"]["hostCode"]
            .as_bool()
            .unwrap()
            .then(|| prepare_runtime(&plugin.definition, &plugin.files).unwrap().digest);
        for scope in [InstallScope::Global, project.clone()] {
            assert_eq!(install(&plugin.definition, runtime, scope), Ok(()), "{name}");
        }
    }
}

#[test]
fn versions_order_as_the_kernel_orders_them() {
    for case in goldens()["versionOrder"].as_array().unwrap() {
        let (left, right) = (case[0].as_str().unwrap(), case[1].as_str().unwrap());
        assert_eq!(version_less(left, right), case[2].as_bool().unwrap(), "{left} < {right}");
    }
}

#[test]
fn an_import_brings_exactly_its_files_and_only_its_own_standing() {
    let refused = |change: &dyn Fn(&mut ConvertedPlugin)| {
        let mut plugin = sample("claude:hookify");
        change(&mut plugin);
        plugin.accept().unwrap_err()
    };
    let path = sample("claude:hookify").files.keys().next().unwrap().clone();
    assert_eq!(refused(&|plugin| drop(plugin.files.remove(&path))), ConversionRefusal::MissingFile(path.clone()));
    assert_eq!(
        refused(&|plugin| plugin.files.get_mut(&path).unwrap().push(b'\n')),
        ConversionRefusal::FileMismatch(path.clone())
    );
    assert_eq!(
        refused(&|plugin| drop(plugin.files.insert(String::from("extra.sh"), Vec::new()))),
        ConversionRefusal::UnlistedFile(String::from("extra.sh"))
    );
    for (pointer, claim, field) in [
        ("/ownership/distributed", json!("codepuppy"), "distributed"),
        ("/ownership/supportTier", json!("first-party"), "supportTier"),
        ("/ownership/curated", json!(true), "curated"),
        ("/source/kind", json!("listing"), "source"),
        ("/entries/0/instruction", json!([{ "binding": "appResources" }]), "entries"),
    ] {
        let refusal = refused(&|plugin| *plugin.definition.pointer_mut(pointer).unwrap() = claim.clone());
        assert_eq!(refusal, ConversionRefusal::ClaimsStanding(field), "{pointer}");
    }
    assert_eq!(
        refused(&|plugin| drop(plugin.definition["source"].as_object_mut().unwrap().remove("locator"))),
        ConversionRefusal::SourceMissing("locator")
    );
    assert_eq!(
        refused(&|plugin| plugin.definition["schema"] = json!("codepuppy.plugin-package.v3")),
        ConversionRefusal::Definition(InstallRefusal::Unreadable("schema"))
    );
}

/// ADR-024#inheritance: a credential in the source reaches this side only as a need by name.
#[test]
fn a_converted_connector_asks_for_its_secret_and_carries_no_value() {
    let accepted = sample("github-registry-version.json").accept().unwrap();
    let connector = &accepted.definition.connectors[0];
    assert!(!connector.needs.secrets.is_empty());
    let record = String::from_utf8(accepted.files["server.json"].clone()).unwrap();
    for secret in &connector.needs.secrets {
        assert!(record.contains(&format!("{{secret:{secret}}}")), "{secret}");
    }
}

#[test]
fn host_code_is_bound_to_its_source_and_a_runtime_tree() {
    let plugin = sample("opencode");
    let key = source_key(&plugin.definition).unwrap();
    let source = &plugin.definition["source"];
    assert_eq!(key, canonical_json(&json!({ "path": source["pluginPath"], "repository": source["repository"] })));
    let runtime = prepare_runtime(&plugin.definition, &plugin.files).unwrap();
    let entry =
        plugin.definition["entries"].as_array().unwrap().iter().find(|entry| entry["kind"] == "opencode-plugin");
    let entry = entry.unwrap();
    let id = Sha256Digest::hash_bytes(entry["id"].as_str().unwrap().as_bytes()).to_hex();
    let shim = String::from_utf8(runtime.files[&format!(".entries/{}/server.mjs", &id[..32])].clone()).unwrap();
    let target = format!("\"../../{}\"", entry["target"]["entry"].as_str().unwrap());
    assert_eq!(shim, format!("export * from {target}\nexport {{ default }} from {target}\n"));

    let refusal = |change: &dyn Fn(&mut ConvertedPlugin)| {
        let mut plugin = plugin.clone();
        change(&mut plugin);
        prepare_runtime(&plugin.definition, &plugin.files)
    };
    let mut changed = plugin.clone();
    changed.files.insert(String::from("other.js"), b"1".to_vec());
    assert_ne!(prepare_runtime(&changed.definition, &changed.files).unwrap().digest, runtime.digest);
    assert_eq!(
        refusal(&|plugin| drop(plugin.files.insert(String::from("a.ts"), b"enum A {}".to_vec()))),
        Err(HostCodeRefusal::Unsupported { path: String::from("a.ts") })
    );
    let manifest = br#"{"dependencies":{"left-pad":"1.3.0"}}"#.to_vec();
    assert_eq!(
        refusal(&|plugin| drop(plugin.files.insert(String::from("package.json"), manifest.clone()))),
        Err(HostCodeRefusal::NeedsNpm { package: String::from("left-pad") })
    );
}

/// The whole published catalog passes the same admission, but for the packages of a kind the
/// contracts do not model yet.
#[test]
fn every_published_catalog_package_but_the_cloud_ones_is_admitted() {
    let bundle = json_file("../../../packages/ui-mac/resources/catalog-v2/snapshot.json");
    let payload = bundle["channels"]["stable"]["payload"]["body"].as_str().unwrap();
    let version = serde_json::from_str::<Value>(payload).unwrap()["version"].as_str().unwrap().to_owned();
    let catalog = PluginCatalog::read(payload.as_bytes(), &version).unwrap();
    let refused: Vec<String> = catalog
        .packages
        .iter()
        .filter(|package| {
            let value = serde_json::from_str(&package.definition.json).unwrap();
            let result = install(&value, None, InstallScope::Global);
            assert!(matches!(result, Ok(()) | Err(InstallRefusal::Unreadable("entries"))), "{result:?}");
            result.is_err()
        })
        .map(|package| package.definition.id.as_str().to_owned())
        .collect();
    assert_eq!(refused, ["package:cloud-tasks"]);
}
