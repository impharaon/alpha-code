//! The kernel's own converter output over the pinned plugin fixtures, held against what this side
//! reads, digests and admits (T08). `testdata/generate-converted-plugins.ts` wrote the samples; the
//! v1 digests are the ones `plugin-conversion.test.ts` holds that converter to.

use codepuppy_contracts::entities::{ContentDigest, InstallScope, ProjectId};
use serde_json::json;

use super::*;
use crate::admission::{
    ClaimedComponent, ClaimedGrant, ClaimedMaterialization, HOST_CODE_CAPABILITY, LedgerEntryKind,
    PackageAdmissionInput, admit, archive_tree, canonical_json,
};
use crate::catalog::PluginCatalog;
use crate::catalog_trust::version_less;
use crate::decoder::KernelErrorCode;
use crate::encoding::decode_base64;
use crate::host_code::{HostCodeRefusal, prepare_runtime, source_key};
use crate::package_validator::{AdmissionDiagnosticCode, package_content_digest};

fn goldens() -> Value {
    serde_json::from_str(include_str!("../../testdata/converted-plugins.json")).unwrap()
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

pub(super) fn sample(name: &str) -> ConvertedPlugin {
    samples().into_iter().find(|sample| sample.name == name).unwrap().plugin
}

/// The install an importer asks for: everything the definition declares, granted.
fn install(value: &Value, runtime: Option<ContentDigest>, scope: InstallScope) -> Result<(), InstallRefusal> {
    let definition = PackageDefinition::read(value).unwrap();
    let source = source_key(value).unwrap_or_else(|| String::from("source:sample"));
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

/// `plugin` with the ids the kernel gives to what it asks for: it goes by the name of a server alone. Of a file that
/// has one, size and digest are what they are with that; all else that is said of the files is as it was made.
pub(super) fn with_ids_of_the_kernel(plugin: ConvertedPlugin) -> ConvertedPlugin {
    let needs = plugin.definition["secrets"].as_array().unwrap().iter();
    let ids = needs.map(|need| {
        let [id, component, label] = ["id", "componentId", "label"].map(|field| need[field].as_str().unwrap());
        let of_kernel = Sha256Digest::hash_bytes(format!("{component}\0{label}").as_bytes()).to_hex();
        (id.to_owned(), format!("need_{}", &of_kernel[..16]))
    });
    let ids: Vec<_> = ids.collect();
    if ids.is_empty() { plugin } else { with_ids(plugin, &ids) }
}

/// `plugin` with the second of each two `ids` in the place of the first, and size and digest of each file as it is then.
pub(super) fn with_ids(mut plugin: ConvertedPlugin, ids: &[(String, String)]) -> ConvertedPlugin {
    let renamed = |text: &str| ids.iter().fold(text.to_owned(), |text, (id, of_kernel)| text.replace(id, of_kernel));
    plugin.definition = serde_json::from_str(&renamed(&plugin.definition.to_string())).unwrap();
    plugin.files.values_mut().for_each(|file| *file = renamed(std::str::from_utf8(file).unwrap()).into_bytes());
    let tree = plugin.definition["tree"].as_array_mut().unwrap();
    for node in tree.iter_mut().filter(|node| node["kind"] == "file") {
        let file = &plugin.files[node["path"].as_str().unwrap()];
        let digest = format!("sha256:{}", Sha256Digest::hash_bytes(file).to_hex());
        (node["bytes"], node["digest"]) = (file.len().into(), digest.into());
    }
    let digest = package_content_digest(&archive_tree(tree).unwrap()).digest().to_hex();
    plugin.definition["treeDigest"] = format!("sha256:{digest}").into();
    plugin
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
    let parity = include_str!("../../../../../packages/codepuppy-kernel/test/converter-v1-parity.json");
    let parity: Value = serde_json::from_str(parity).unwrap();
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
    ] {
        let refusal = refused(&|plugin| *plugin.definition.pointer_mut(pointer).unwrap() = claim.clone());
        assert_eq!(refusal, ConversionRefusal::ClaimsStanding(field), "{pointer}");
    }
    // What no third-party package may say is already the grammar's to refuse.
    let broken = |change: &dyn Fn(&mut Value), code: KernelErrorCode, pointer: &str| {
        let refusal = refused(&|plugin| change(&mut plugin.definition));
        let ConversionRefusal::Definition(InstallRefusal::Rejected(rejection)) = refusal else { panic!("{refusal:?}") };
        let found: Vec<_> = rejection.diagnostics.iter().map(|item| (&item.code, item.pointer.as_str())).collect();
        assert_eq!(found, [(&AdmissionDiagnosticCode::Definition(code), pointer)]);
    };
    broken(
        &|definition| definition["entries"][0]["instruction"] = json!([{ "binding": "appResources" }]),
        KernelErrorCode::Schema,
        "/entries/0/instruction/0/binding",
    );
    broken(
        &|definition| drop(definition["source"].as_object_mut().unwrap().remove("locator")),
        KernelErrorCode::Schema,
        "/source",
    );
    broken(
        &|definition| definition["schema"] = json!("codepuppy.plugin-package.v3"),
        KernelErrorCode::Schema,
        "/schema",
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
    // What is in a folder is asked about once for that folder, whatever it is called.
    let folder = json!({ "name": "kit", "source": { "kind": "folder", "locator": "/me/kit" } });
    assert_eq!(source_key(&folder).as_deref(), Some("/me/kit"));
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

/// The whole published catalog passes the same admission, also what runs in the cloud.
#[test]
fn every_published_catalog_package_is_admitted() {
    let bundle = include_str!("../../../../tests/samples/catalog-v2/snapshot.json");
    let bundle: Value = serde_json::from_str(bundle).unwrap();
    let payload = bundle["channels"]["stable"]["payload"]["body"].as_str().unwrap();
    let version = serde_json::from_str::<Value>(payload).unwrap()["version"].as_str().unwrap().to_owned();
    let catalog = PluginCatalog::read(payload.as_bytes(), &version).unwrap();
    for package in &catalog.packages {
        let value = serde_json::from_str(&package.definition.json).unwrap();
        assert_eq!(install(&value, None, InstallScope::Global), Ok(()), "{}", package.definition.id.as_str());
    }
}

fn shared_conversion(case: &Value) -> ConvertedPlugin {
    let bytes = |value: &Value| decode_base64(value.as_str().unwrap()).unwrap();
    ConvertedPlugin {
        definition: serde_json::from_slice(&bytes(&case["recorded"]["definition"])).unwrap(),
        files: case["recorded"]["files"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(path, content)| (path.clone(), bytes(content)))
            .collect(),
    }
}

/// T08: the conversions `packages/codepuppy-kernel/src/plugin-conversion.test.ts` holds the one
/// converter to. This side reads the same bytes, notices, invocation policy and settings from them.
#[test]
fn shared_corpus_conversions_keep_their_bytes_notices_policy_and_secrets() {
    let corpus = crate::tests::corpus::conversions();
    for case in corpus["cases"].as_array().unwrap() {
        let (name, recorded, expect) = (case["name"].as_str().unwrap(), &case["recorded"], &case["expect"]);
        let plugin = shared_conversion(case);
        let accepted = plugin.clone().accept().unwrap_or_else(|refusal| panic!("{name}: {refusal:?}"));
        let text = decode_base64(recorded["definition"].as_str().unwrap()).unwrap();
        assert_eq!(accepted.definition.json.as_bytes(), text, "{name}: canonical JSON");
        assert_eq!(json!(accepted.definition.digest.to_hex()), recorded["definitionSha256"], "{name}");
        let tree = format!("sha256:{}", package_content_digest(&accepted.definition.tree).digest().to_hex());
        assert_eq!(json!(tree), recorded["treeDigest"], "{name}: tree");
        let notices: Vec<Value> = accepted.notices.iter().map(|notice| json!([notice.path, notice.code])).collect();
        assert_eq!(json!(notices), expect["diagnostics"], "{name}: diagnostics");

        // What the runtime snapshot publishes is the committed definition, policy included.
        let committed: Value = serde_json::from_str(&accepted.definition.json).unwrap();
        let policy: serde_json::Map<String, Value> = committed["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|entry| {
                let allowed = entry.pointer("/invocation/implicitInvocation")?;
                Some((entry["id"].as_str()?.to_owned(), allowed.clone()))
            })
            .collect();
        assert_eq!(Value::Object(policy), expect["implicitInvocation"], "{name}: invocation policy");
        // A value the source carried is known by its label only (ADR-024#inheritance).
        for (label, value) in expect["secrets"].as_object().unwrap() {
            assert!(committed["secrets"].as_array().unwrap().iter().any(|need| need["label"] == *label), "{name}");
            let value = value.as_str().unwrap().as_bytes();
            let carries = |content: &[u8]| content.windows(value.len()).any(|part| part == value);
            assert!(!carries(&text) && !accepted.files.values().any(|content| carries(content)), "{name}: {label}");
        }
        assert_eq!(install(&plugin.definition, None, InstallScope::Global), Ok(()), "{name}: install");
    }
}

/// Files that changed between conversion and staging install nothing.
#[test]
fn shared_corpus_staging_that_differs_from_the_definition_is_refused() {
    let corpus = crate::tests::corpus::conversions();
    for staging in corpus["staging"].as_array().unwrap() {
        let case = corpus["cases"].as_array().unwrap().iter().find(|case| case["name"] == staging["of"]).unwrap();
        let mut plugin = shared_conversion(case);
        let path = staging["path"].as_str().unwrap().to_owned();
        assert!(plugin.files.remove(&path).is_some());
        if let Some(content) = staging["content"].as_str() {
            plugin.files.insert(path.clone(), content.as_bytes().to_vec());
        }
        let expected = match staging["native"].as_str().unwrap() {
            "FileMismatch" => ConversionRefusal::FileMismatch(path),
            "MissingFile" => ConversionRefusal::MissingFile(path),
            other => panic!("{other}"),
        };
        assert_eq!(plugin.accept(), Err(expected), "{}", staging["name"]);
    }
}

#[test]
fn what_is_there_already_is_only_taken_when_all_of_it_is_as_it_is_listed() {
    let ConvertedPlugin { definition, files } = sample("claude:feature-dev");
    let definition = PackageDefinition::read(&definition).unwrap();
    let there = |changed: Option<&[u8]>| {
        let mut there = files.clone();
        if let Some(changed) = changed {
            let first = there.values_mut().next().unwrap();
            *first = changed.to_vec();
        }
        files_there(&definition, |path| there.get(path).filter(|content| !content.is_empty()).cloned())
    };
    assert_eq!(there(None).as_ref(), Some(&files));
    assert_eq!(there(Some(b"")), None, "one is missing");
    assert_eq!(there(Some(b"another")), None, "one was changed");
}

#[test]
fn converted_plugin_extracts_validated_package_id_and_display_name() {
    let plugin = sample("claude:hookify");
    let id = plugin.package_id().unwrap();
    assert_eq!(id.as_str(), "claude-code:fixture");
    assert_eq!(plugin.display_name("", &id), "hookify");

    let mut nameless = plugin.clone();
    nameless.definition.as_object_mut().unwrap().remove("name");
    nameless.definition.as_object_mut().unwrap().remove("presentation");
    assert_eq!(nameless.display_name("", &id), "claude-code:fixture");

    let mut invalid = plugin.clone();
    invalid.definition["id"] = json!("");
    assert_eq!(invalid.package_id(), Err(ConversionRefusal::Definition(InstallRefusal::Unreadable("id"))));
}
