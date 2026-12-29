//! HC-02 (AC-09, AC-15): package admission decides headlessly, with no window, binding or ledger.
//! The fixtures follow the shape of the published preinstall seed's `package:dev-kit` definition
//! (`tests/samples/catalog-v2/preinstall-seed.json`), reduced to one skill.

use std::collections::BTreeSet;

use codepuppy_contracts::entities::ProjectId;

use super::*;
use crate::package_validator::{AdmissionDiagnosticCode, package_content_digest};

const SOURCE_KEY: &str = "source:acme-guard";
const SKILL_ENTRY: &str = "skill:skills/notes/SKILL.md";
const PLUGIN_ENTRY: &str = "plugin:hooks/guard.js";

fn prefixed(digest: &Sha256Digest) -> String {
    format!("sha256:{}", digest.to_hex())
}

fn file_node(path: &str, bytes: &[u8]) -> Value {
    json!({ "kind": "file", "path": path, "mode": 420, "bytes": bytes.len(), "digest": prefixed(&Sha256Digest::hash_bytes(bytes)) })
}

fn archive_of(tree: &Value) -> Vec<ArchiveEntry> {
    tree.as_array()
        .unwrap()
        .iter()
        .map(|node| {
            let mode = u32::try_from(node["mode"].as_u64().unwrap()).unwrap();
            ArchiveEntry {
                path: node["path"].as_str().unwrap().to_owned(),
                node: match node["kind"].as_str().unwrap() {
                    "directory" => ArchiveNode::Directory { mode },
                    "file" => ArchiveNode::File {
                        mode,
                        bytes: node["bytes"].as_u64().unwrap(),
                        digest: sha256_text(node["digest"].as_str().unwrap()).unwrap(),
                    },
                    other => panic!("{other}"),
                },
            }
        })
        .collect()
}

/// Captures the tree digest again after the tree changed, as the kernel does.
fn reseal(definition: &mut Value) {
    let digest = package_content_digest(&archive_of(&definition["tree"]));
    definition["treeDigest"] = json!(prefixed(digest.digest()));
}

/// A third-party package contributing one skill.
fn skill_package() -> Value {
    let mut definition = json!({
        "schema": PACKAGE_SCHEMA,
        "id": "acme:notes",
        "provider": "bundled",
        "name": "notes",
        "version": "1.0.0",
        "presentation": { "displayName": "Notes" },
        "source": { "kind": "bundled", "locator": "notes" },
        "entries": [{
            "kind": "skill",
            "id": SKILL_ENTRY,
            "sourcePath": "skills/notes/SKILL.md",
            "sourceName": "notes",
            "directory": "skills/notes",
            "instruction": ["# Notes\n"],
            "invocation": {
                "fork": false,
                "userInvocable": true,
                "implicitInvocation": true,
                "allowedTools": [],
                "deniedTools": [],
                "arguments": [],
                "argumentSyntax": "claude",
                "paths": [],
                "preloadSkills": []
            },
            "display": {},
            "dependencies": [],
            "mcpDependencies": []
        }],
        "secrets": [],
        "diagnostics": [],
        "ownership": { "authored": "acme", "curated": false, "distributed": "third-party", "supportTier": "community" },
        "requires": { "kernelRevision": 4 },
        "risk": { "hostCode": false },
        "materialization": "copy",
        "tree": [
            { "kind": "directory", "path": "skills", "mode": 493 },
            { "kind": "directory", "path": "skills/notes", "mode": 493 },
            file_node("skills/notes/SKILL.md", b"---\nname: notes\ndescription: Take notes.\n---\n\n# Notes\n")
        ]
    });
    reseal(&mut definition);
    definition
}

/// A package whose only component is an engine plugin module.
fn host_code_package() -> Value {
    let mut definition = skill_package();
    definition["id"] = json!("acme:guard");
    definition["name"] = json!("guard");
    definition["risk"] = json!({ "hostCode": true });
    definition["entries"] = json!([{
        "kind": "opencode-plugin",
        "id": PLUGIN_ENTRY,
        "sourcePath": "hooks/guard.js",
        "sourceName": "guard",
        "target": {
            "kind": "npm",
            "package": "@acme/guard",
            "version": "1.2.3",
            "integrity": format!("sha512-{}==", "A".repeat(86))
        }
    }]);
    definition["tree"] = json!([
        { "kind": "directory", "path": "hooks", "mode": 493 },
        file_node("hooks/guard.js", b"export default async () => ({})")
    ]);
    reseal(&mut definition);
    definition
}

fn tree_content(definition: &Value) -> ContentDigest {
    ContentDigest::new(sha256_text(definition["treeDigest"].as_str().unwrap()).unwrap())
}

/// The ledger kind a materializer records for `entry`; for a kind no definition may declare it is any.
fn kind_of(entry: &Value) -> LedgerEntryKind {
    entry_kind(entry["kind"].as_str().unwrap()).map_or(LedgerEntryKind::Cloud, |(_, kind)| kind)
}

/// What a materializer would claim for `definition`, its manifest text held by `manifest`.
fn claims<'a>(definition: &'a Value, manifest: &'a str, grant_host_code: bool) -> PackageAdmissionInput<'a> {
    let host_code = definition["risk"]["hostCode"] == json!(true);
    PackageAdmissionInput {
        package_id: PackageId::new(definition["id"].as_str().unwrap()).unwrap(),
        target_scope: InstallScope::Global,
        manifest_json: manifest,
        manifest_digest: Sha256Digest::hash_bytes(canonical_json(definition).as_bytes()),
        materialization: ClaimedMaterialization::Copy { content: tree_content(definition) },
        source_key: host_code.then_some(SOURCE_KEY),
        components: definition["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| {
                let kind = kind_of(entry);
                ClaimedComponent {
                    entry_id: entry["id"].as_str().unwrap(),
                    kind,
                    runtime: (kind == LedgerEntryKind::HostPlugin)
                        .then(|| ContentDigest::new(Sha256Digest::hash_bytes(b"guard runtime"))),
                }
            })
            .collect(),
        grants: if grant_host_code {
            vec![ClaimedGrant { capability: HOST_CODE_CAPABILITY, source_key: Some(SOURCE_KEY) }]
        } else {
            Vec::new()
        },
    }
}

fn rejected_with(
    result: &Result<AdmittedLedgerPackage, InstallRefusal>,
    code: fn(&AdmissionDiagnosticCode) -> bool,
) -> bool {
    matches!(result, Err(InstallRefusal::Rejected(rejection)) if rejection.diagnostics.iter().any(|item| code(&item.code)))
}

#[test]
fn a_valid_package_is_admitted_and_its_row_comes_from_the_definition() {
    let definition = skill_package();
    // The caller's text is not canonical; the row stores the canonical text it was digested as.
    let manifest = serde_json::to_string_pretty(&definition).unwrap();
    let admitted = admit(&claims(&definition, &manifest, false)).unwrap();
    assert_eq!(admitted.manifest_json, canonical_json(&definition));
    assert_eq!(admitted.manifest_digest, Sha256Digest::hash_bytes(admitted.manifest_json.as_bytes()));
    assert_eq!(admitted.source_key, None);
    assert!(admitted.grants.is_empty());
    let [component] = admitted.components.as_slice() else { panic!("{:?}", admitted.components) };
    assert_eq!(
        (component.kind, component.name.as_str(), component.entry_id.as_str()),
        (LedgerEntryKind::Skill, "notes", SKILL_ENTRY)
    );
    assert!(component.enabled && component.policy_resources_json.is_none() && component.runtime.is_none());
    // The component digest covers the entry and the skill's files, so another file changes it.
    let mut grown = definition.clone();
    grown["tree"].as_array_mut().unwrap().push(file_node("skills/notes/extra.md", b"more"));
    reseal(&mut grown);
    let grown_manifest = grown.to_string();
    let regrown = admit(&claims(&grown, &grown_manifest, false)).unwrap();
    assert_ne!(regrown.components[0].component_digest, component.component_digest);
    // The same package admits in a project scope too.
    let project = PackageAdmissionInput {
        target_scope: InstallScope::Project { project_id: ProjectId::new("p-1").unwrap() },
        ..claims(&definition, &manifest, false)
    };
    assert_eq!(admit(&project).unwrap(), admitted);
}

#[test]
fn host_code_runs_only_with_the_users_grant_bound_to_its_source() {
    let definition = host_code_package();
    let manifest = definition.to_string();
    let granted = admit(&claims(&definition, &manifest, true)).unwrap();
    let [plugin] = granted.components.as_slice() else { panic!() };
    assert_eq!(plugin.kind, LedgerEntryKind::HostPlugin);
    assert!(plugin.enabled, "granted host code is enabled");
    assert_eq!(plugin.policy_resources_json.as_deref(), Some(r#"["notes","@acme/guard"]"#));
    assert_eq!(plugin.runtime, Some(ContentDigest::new(Sha256Digest::hash_bytes(b"guard runtime"))));
    assert_eq!(granted.source_key.as_deref(), Some(SOURCE_KEY));
    assert_eq!(
        granted.grants,
        [AdmittedGrantRecord { capability: HOST_CODE_CAPABILITY.to_owned(), source_key: Some(SOURCE_KEY.to_owned()) }]
    );

    let waiting = admit(&claims(&definition, &manifest, false)).unwrap();
    assert!(!waiting.components[0].enabled, "host code waits for consent");
    assert!(waiting.grants.is_empty());

    // A grant bound to another source is not the grant the definition asks for.
    let mut elsewhere = claims(&definition, &manifest, false);
    elsewhere.grants = vec![ClaimedGrant { capability: HOST_CODE_CAPABILITY, source_key: Some("source:other") }];
    assert_eq!(admit(&elsewhere), Err(InstallRefusal::UndeclaredGrant(HOST_CODE_CAPABILITY.to_owned())));
    // A host plugin without its isolated runtime cannot be committed.
    let mut no_runtime = claims(&definition, &manifest, true);
    no_runtime.components[0].runtime = None;
    assert_eq!(admit(&no_runtime), Err(InstallRefusal::Contradicts("components")));
}

#[test]
fn a_tree_whose_bytes_differ_from_its_digest_is_rejected() {
    let mut tampered = skill_package();
    tampered["tree"][2] = file_node("skills/notes/SKILL.md", b"---\nname: notes\n---\n# now with a payload\n");
    let manifest = tampered.to_string();
    let result = admit(&claims(&tampered, &manifest, false));
    assert!(
        rejected_with(&result, |code| matches!(code, AdmissionDiagnosticCode::ContentDigestMismatch { .. })),
        "{result:?}"
    );
}

#[test]
fn a_grant_the_definition_never_asked_for_is_refused() {
    let definition = skill_package();
    let manifest = definition.to_string();
    let mut network = claims(&definition, &manifest, false);
    network.grants.push(ClaimedGrant { capability: "network", source_key: None });
    assert_eq!(admit(&network), Err(InstallRefusal::UndeclaredGrant(String::from("network"))));
    // Host code on a package that declares none is undeclared too.
    let mut host_code = claims(&definition, &manifest, false);
    host_code.grants.push(ClaimedGrant { capability: HOST_CODE_CAPABILITY, source_key: None });
    assert_eq!(admit(&host_code), Err(InstallRefusal::UndeclaredGrant(HOST_CODE_CAPABILITY.to_owned())));
}

#[test]
fn components_must_name_exactly_the_definitions_entries() {
    let definition = skill_package();
    let manifest = definition.to_string();
    let refused =
        |input: PackageAdmissionInput<'_>| assert_eq!(admit(&input), Err(InstallRefusal::Contradicts("components")));
    let mut missing = claims(&definition, &manifest, false);
    missing.components.clear();
    refused(missing);
    let mut extra = claims(&definition, &manifest, false);
    extra.components.push(ClaimedComponent {
        entry_id: "agent:agents/x.md",
        kind: LedgerEntryKind::Agent,
        runtime: None,
    });
    refused(extra);
    let mut repeated = claims(&definition, &manifest, false);
    repeated.components.push(repeated.components[0]);
    refused(repeated);
    for kind in [LedgerEntryKind::Agent, LedgerEntryKind::Cloud] {
        let mut wrong = claims(&definition, &manifest, false);
        wrong.components[0].kind = kind;
        refused(wrong);
    }
}

#[test]
fn a_broken_definition_or_one_that_contradicts_the_install_is_refused_by_field() {
    let definition = skill_package();
    let manifest = definition.to_string();
    // A broken definition is refused with the kernel's findings; the shared corpus holds the rest.
    for (field, value) in [("schema", json!("codepuppy.plugin-package.v1")), ("provider", json!(1))] {
        let mut broken = definition.clone();
        broken[field] = value;
        let refusal = admit(&claims(&broken, &broken.to_string(), false)).unwrap_err();
        assert_eq!(kernel_findings(&refusal), BTreeSet::from([("schema", format!("/{field}").as_str())]));
    }
    let unparsable = PackageAdmissionInput { manifest_json: "{", ..claims(&definition, &manifest, false) };
    assert_eq!(admit(&unparsable), Err(InstallRefusal::Unreadable("definition")));

    let other_id = PackageAdmissionInput {
        package_id: PackageId::new("acme:other").unwrap(),
        ..claims(&definition, &manifest, false)
    };
    assert_eq!(admit(&other_id), Err(InstallRefusal::Contradicts("packageId")));
    let other_digest = PackageAdmissionInput {
        manifest_digest: Sha256Digest::hash_bytes(b"x"),
        ..claims(&definition, &manifest, false)
    };
    assert_eq!(admit(&other_digest), Err(InstallRefusal::Contradicts("manifestDigest")));
    let linked = PackageAdmissionInput {
        materialization: ClaimedMaterialization::Link,
        ..claims(&definition, &manifest, false)
    };
    assert_eq!(admit(&linked), Err(InstallRefusal::Contradicts("materialization")));
    let other_content = PackageAdmissionInput {
        materialization: ClaimedMaterialization::Copy { content: ContentDigest::new(Sha256Digest::hash_bytes(b"y")) },
        ..claims(&definition, &manifest, false)
    };
    assert_eq!(admit(&other_content), Err(InstallRefusal::Contradicts("materialization")));
}

#[test]
fn a_disabled_by_default_connector_is_committed_disabled() {
    let mut definition = skill_package();
    definition["entries"] = json!([{
        "kind": "mcp",
        "id": "mcp:skills/notes/SKILL.md",
        "sourcePath": "skills/notes/SKILL.md",
        "sourceName": "notes-mcp",
        "transport": "http",
        "url": ["https://notes.example.com/mcp"],
        "headers": {},
        "defaultEnabled": false
    }]);
    let manifest = definition.to_string();
    let admitted = admit(&claims(&definition, &manifest, false)).unwrap();
    assert_eq!(admitted.components[0].kind, LedgerEntryKind::Mcp);
    assert!(!admitted.components[0].enabled);
}

/// The kernel's findings in `refusal`, code and place, whatever order they came in.
fn kernel_findings(refusal: &InstallRefusal) -> BTreeSet<(&str, &str)> {
    let InstallRefusal::Rejected(rejection) = refusal else { return BTreeSet::new() };
    rejection
        .diagnostics
        .iter()
        .filter_map(|item| match &item.code {
            AdmissionDiagnosticCode::Definition(code) => Some((code.as_str(), item.pointer.as_str())),
            AdmissionDiagnosticCode::UnsupportedKernelRevision { .. } => {
                Some(("kernel-too-old", item.pointer.as_str()))
            }
            _ => None,
        })
        .collect()
}

/// T08: the cases `packages/codepuppy-kernel/src/decoder.test.ts` runs, with the answers it holds
/// the kernel to. Where this host answers otherwise the case says so and why.
#[test]
fn shared_corpus_definitions_get_the_kernels_answer_digest_and_findings() {
    let corpus = crate::tests::corpus::definitions();
    let mut wrong = Vec::new();
    for case in corpus["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let text = crate::tests::corpus::text(&corpus, case);
        let value: Value = serde_json::from_str(&text).unwrap();
        let read = crate::definition::PackageDefinition::read(&value);
        let admitted = crate::tests::corpus::install(&text);
        let mut check = |holds: bool, what: &str| {
            if !holds {
                wrong.push(format!("{name}: {what}: read {:?}, admitted {admitted:?}", read.as_ref().err()));
            }
        };
        let native = case["native"].as_str();
        if case["kernel"] == "ok" {
            let digest = case["definitionSha256"].as_str().unwrap();
            if native != Some("Unreadable(materialization)") {
                check(read.as_ref().is_ok_and(|read| read.digest.to_hex() == digest), "read");
            }
            match native {
                None => check(admitted.as_ref().is_ok_and(|row| row.manifest_digest.to_hex() == digest), "admission"),
                Some(own) => check(
                    admitted.as_ref().is_err_and(|refusal| crate::tests::corpus::own_reasons(refusal) == [own]),
                    "this host's reason",
                ),
            }
        } else if native == Some("admits") {
            check(read.is_ok() && admitted.is_ok(), "admission");
        } else {
            let expected: BTreeSet<(&str, &str)> = case["kernel"]
                .as_array()
                .unwrap()
                .iter()
                .map(|finding| (finding[0].as_str().unwrap(), finding[1].as_str().unwrap()))
                .collect();
            check(read.as_ref().is_err_and(|refusal| kernel_findings(refusal) == expected), "findings on reading");
            check(admitted.as_ref().is_err_and(|refusal| kernel_findings(refusal) == expected), "findings");
        }
    }
    assert!(wrong.is_empty(), "{} differ:\n{}", wrong.len(), wrong.join("\n"));
}

/// What anybody may run of the files of a package is a program of it, and no folder is.
#[test]
fn the_programs_of_a_package_are_its_files_that_can_be_run() {
    let mut value = crate::tests::corpus::definitions()["bases"]["host-code"].clone();
    let programs = |value: &Value| {
        let read = crate::definition::PackageDefinition::read(value).unwrap();
        read.programs().into_iter().map(str::to_owned).collect::<Vec<_>>()
    };
    assert_eq!(programs(&value), [""; 0], "a folder says it can be run as well");
    let files = value["tree"].as_array_mut().unwrap();
    files.iter_mut().find(|file| file["path"] == "plugin/guard.js").unwrap()["mode"] = json!(0o755);
    reseal(&mut value);
    assert_eq!(programs(&value), ["plugin/guard.js"]);
}

/// The addresses a sign-in may return to are the ones `new URL` reads: its short and hexadecimal IPv4 forms are
/// addresses, and a name that no domain can have is none.
#[test]
fn shared_corpus_callback_addresses_are_read_as_the_kernels_url_reads_them() {
    let corpus = crate::tests::corpus::definitions();
    let mut wrong = Vec::new();
    for item in corpus["callbackAddresses"].as_array().unwrap() {
        let mut value = corpus["bases"]["bundle"].clone();
        value["entries"][4]["oauth"]["oauth"]["redirectUri"] = item[0].clone();
        let found = match crate::definition::PackageDefinition::read(&value) {
            Ok(_) => Vec::new(),
            Err(refusal) => kernel_findings(&refusal).into_iter().map(|(code, at)| format!("{code} {at}")).collect(),
        };
        let expected = if item[1] == true { Vec::new() } else { vec![String::from("schema /entries/4")] };
        if found != expected {
            wrong.push(format!("{}: {found:?}", item[0]));
        }
    }
    assert!(wrong.is_empty(), "{} differ:\n{}", wrong.len(), wrong.join("\n"));
}

/// A component is the same component alone or beside others: its entry and its own files.
#[test]
fn a_component_keeps_its_digest_whatever_else_the_package_carries() {
    let corpus = crate::tests::corpus::definitions();
    let case = |name: &str| {
        let case = corpus["cases"].as_array().unwrap().iter().find(|case| case["name"] == name).unwrap();
        serde_json::from_str::<Value>(&crate::tests::corpus::text(&corpus, case)).unwrap()
    };
    let bundle = case("every component kind");
    let whole = crate::tests::corpus::install(&bundle.to_string()).unwrap();
    assert_eq!(whole.components.len(), bundle["entries"].as_array().unwrap().len());
    let mut alone = bundle.clone();
    // The default agent and the needs belong to components that are gone.
    alone.as_object_mut().unwrap().remove("defaults");
    alone["secrets"] = json!([]);
    alone["entries"].as_array_mut().unwrap().retain(|entry| entry["kind"] == "skill");
    let alone = crate::tests::corpus::install(&alone.to_string()).unwrap();
    let [skill] = alone.components.as_slice() else { panic!("{:?}", alone.components) };
    assert_eq!(whole.components.iter().find(|component| component.entry_id == skill.entry_id), Some(skill));
    assert_ne!(alone.manifest_digest, whole.manifest_digest);
}

/// The digest of a definition is over the kernel's text, so numbers and keys are written as
/// JavaScript writes them. The expected texts are `canonicalJson`'s (`packages/codepuppy-kernel/src/canonical-json.ts`).
#[test]
fn canonical_json_writes_numbers_and_orders_keys_as_javascript_does() {
    for (written, canonical) in [
        ("1.0", "1"),
        ("-0.0", "0"),
        ("1e2", "100"),
        ("0.000001", "0.000001"),
        ("0.0000001", "1e-7"),
        ("-12.50", "-12.5"),
        ("1e21", "1e+21"),
        ("100000000000000000000", "100000000000000000000"),
        ("1.5e300", "1.5e+300"),
        ("9007199254740993", "9007199254740992"),
    ] {
        assert_eq!(canonical_json(&serde_json::from_str(written).unwrap()), canonical, "{written}");
    }
    let keys = json!({ "\u{ff5e}": 1, "\u{1f436}": 2, "a": 3 });
    assert_eq!(canonical_json(&keys), "{\"a\":3,\"\u{1f436}\":2,\"\u{ff5e}\":1}");
}
