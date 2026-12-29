//! T08 admission: a valid ten-component bundle is admitted; traversal, case collisions, a newer
//! kernel, undeclared host-code privileges and digest tampering are each rejected with a
//! deterministic code; the content digest is independent of archive order.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use codepuppy_contracts::entities::ProjectId;

use super::*;

fn file(path: &str, mode: u32, content: &[u8]) -> ArchiveEntry {
    ArchiveEntry {
        path: path.to_owned(),
        node: ArchiveNode::File { mode, bytes: content.len() as u64, digest: sha256(content) },
    }
}

fn dir(path: &str) -> ArchiveEntry {
    ArchiveEntry { path: path.to_owned(), node: ArchiveNode::Directory { mode: 0o755 } }
}

fn link(path: &str, target: &str) -> ArchiveEntry {
    ArchiveEntry { path: path.to_owned(), node: ArchiveNode::Symlink { target: target.to_owned() } }
}

fn component(id: &str, kind: ComponentKind, source: &str) -> ComponentDecl {
    ComponentDecl { id: id.to_owned(), kind, source_path: source.to_owned(), host_code: None }
}

fn host_code(runtime: NativeRuntime, resources: Option<Vec<PolicyResource>>) -> Option<HostCodeDecl> {
    Some(HostCodeDecl {
        runtime,
        host_code_source_key: Some(String::from("npm:@example/plugin@1.2.3")),
        policy_resources: resources,
    })
}

fn network(host: &str) -> PolicyResource {
    PolicyResource::Network { host: host.to_owned() }
}

/// A first-party package contributing one component of every kind plus a native host-code plugin.
fn ten_component_bundle() -> PluginPackageV2 {
    let archive = vec![
        dir("skills"),
        dir("skills/review"),
        file("skills/review/SKILL.md", 0o644, b"# review"),
        file("agents/reviewer.md", 0o644, b"agent"),
        file("commands/ship.md", 0o644, b"command"),
        file("mcp/server.json", 0o644, b"{}"),
        file("plugin/index.js", 0o644, b"export default {}"),
        file("hooks/pre.sh", 0o755, b"#!/bin/sh"),
        file("monitors/watch.sh", 0o755, b"#!/bin/sh"),
        file("lsp/server.json", 0o644, b"{}"),
        file("styles/terse.md", 0o644, b"style"),
        file("bin/helper", 0o755, b"\x7fELF"),
    ];
    let mut plugin = component("plugin.main", ComponentKind::Plugin, "plugin/index.js");
    plugin.host_code = host_code(NativeRuntime::OpenCodePlugin, Some(vec![network("api.example.com:443")]));
    let mut hook = component("hook.pre", ComponentKind::Hook, "hooks/pre.sh");
    hook.host_code = host_code(
        NativeRuntime::HostCode,
        Some(vec![PolicyResource::Filesystem {
            root: FsRoot::Workspace,
            relative: String::from("src"),
            access: FsAccess::Read,
        }]),
    );
    let mut monitor = component("monitor.watch", ComponentKind::Monitor, "monitors/watch.sh");
    monitor.host_code =
        host_code(NativeRuntime::HostCode, Some(vec![PolicyResource::Env { name: String::from("HOME") }]));
    let mut native = component("plugin.native", ComponentKind::Plugin, "bin/helper");
    native.host_code = host_code(NativeRuntime::HostCode, Some(vec![]));
    let components = vec![
        component("skill.review", ComponentKind::Skill, "skills/review/SKILL.md"),
        component("agent.reviewer", ComponentKind::Agent, "agents/reviewer.md"),
        component("command.ship", ComponentKind::Command, "commands/ship.md"),
        component("mcp.server", ComponentKind::Mcp, "mcp/server.json"),
        plugin,
        hook,
        monitor,
        component("lsp.server", ComponentKind::Lsp, "lsp/server.json"),
        component("style.terse", ComponentKind::OutputStyle, "styles/terse.md"),
        native,
    ];
    let options = BTreeMap::from([
        (
            String::from("region"),
            OptionSpec { kind: OptionKind::Text, required: true, sensitive: false, default: None },
        ),
        (
            String::from("retries"),
            OptionSpec {
                kind: OptionKind::Number,
                required: false,
                sensitive: false,
                default: Some(OptionValue::Number(3.into())),
            },
        ),
        (String::from("token"), OptionSpec { kind: OptionKind::Text, required: true, sensitive: true, default: None }),
    ]);
    let content_digest = package_content_digest(&archive);
    PluginPackageV2 {
        id: PackageId::new("claude-code:review-kit").unwrap(),
        name: String::from("review-kit"),
        version: String::from("1.4.0"),
        display_name: Some(String::from("Review Kit")),
        ownership: Ownership {
            publisher: String::from("CodePuppy"),
            curated: true,
            distributed: Distribution::CodePuppy,
            support_tier: SupportTier::FirstParty,
        },
        min_kernel_revision: 5,
        scopes: vec![ScopeKind::Global, ScopeKind::Project],
        risk_host_code: true,
        components,
        options,
        content_digest,
        archive,
    }
}

fn request(package: PluginPackageV2) -> AdmissionRequest {
    AdmissionRequest {
        package,
        target_scope: InstallScope::Global,
        option_values: BTreeMap::from([(String::from("region"), OptionValue::Text(String::from("eu")))]),
        credential_bindings: BTreeMap::from([(
            String::from("token"),
            SecretBinding::Credential(CredentialBindingRef::new("cred_01").unwrap()),
        )]),
    }
}

/// Recomputes the digest after a mutation so only the mutation under test fails.
fn resealed(mut package: PluginPackageV2) -> PluginPackageV2 {
    package.content_digest = package_content_digest(&package.archive);
    package
}

fn rejection(request: &AdmissionRequest) -> AdmissionRejection {
    validate_package(request).expect_err("admission must be rejected")
}

#[test]
fn a_valid_ten_component_bundle_is_admitted_with_effective_options() {
    let admitted = validate_package(&request(ten_component_bundle())).unwrap();
    assert_eq!(admitted.components.len(), 10);
    assert!(admitted.host_code);
    assert_eq!(admitted.options.get("region"), Some(&OptionValue::Text(String::from("eu"))));
    assert_eq!(
        admitted.options.get("retries"),
        Some(&OptionValue::Number(3.into())),
        "default fills an omitted option"
    );
    assert!(!admitted.options.contains_key("token"), "secrets never land among plain option values");
    let plugin = admitted.components.iter().find(|item| item.id == "plugin.main").unwrap();
    assert_eq!(plugin.runtime, Some(NativeRuntime::OpenCodePlugin));
    assert_eq!(plugin.policy_resources, vec![network("api.example.com:443")]);
    assert_eq!(admitted.content, package_content_digest(&ten_component_bundle().archive));
    assert_eq!(admitted.scope, InstallScope::Global);
}

#[test]
fn every_component_kind_is_covered_by_the_bundle() {
    let kinds: BTreeSet<String> =
        ten_component_bundle().components.iter().map(|item| format!("{:?}", item.kind)).collect();
    for kind in [
        ComponentKind::Skill,
        ComponentKind::Agent,
        ComponentKind::Command,
        ComponentKind::Mcp,
        ComponentKind::Plugin,
        ComponentKind::Hook,
        ComponentKind::Monitor,
        ComponentKind::Lsp,
        ComponentKind::OutputStyle,
    ] {
        assert!(kinds.contains(&format!("{kind:?}")), "{kind:?}");
    }
}

#[test]
fn traversal_absolute_and_non_canonical_paths_are_rejected() {
    let cases = [
        ("skills/../../etc/passwd", PathViolation::Traversal),
        ("/etc/passwd", PathViolation::Absolute),
        ("C:/windows/system32", PathViolation::Absolute),
        ("a\\b", PathViolation::Backslash),
        ("a//b", PathViolation::NonCanonicalSegment),
        ("./a", PathViolation::NonCanonicalSegment),
        ("a/", PathViolation::NonCanonicalSegment),
        ("a\0b", PathViolation::ControlCharacter),
        ("a\nb", PathViolation::ControlCharacter),
        ("", PathViolation::Empty),
    ];
    for (path, violation) in cases {
        let mut package = ten_component_bundle();
        package.archive.push(file(path, 0o644, b"x"));
        let rejected = rejection(&request(resealed(package)));
        assert!(rejected.has(&AdmissionDiagnosticCode::InvalidArchivePath(violation)), "{path:?}: {rejected:?}");
    }
    assert_eq!(check_relative_path("skills/review/SKILL.md"), Ok(()));
}

#[test]
fn case_insensitive_collisions_are_rejected_for_files_and_ancestors() {
    let mut package = ten_component_bundle();
    package.archive.push(file("skills/review/skill.md", 0o644, b"shadow"));
    let rejected = rejection(&request(resealed(package)));
    assert!(rejected.has(&AdmissionDiagnosticCode::CaseCollision { other: String::from("skills/review/SKILL.md") }));

    let mut package = ten_component_bundle();
    package.archive.push(file("Skills/other.md", 0o644, b"x"));
    let rejected = rejection(&request(resealed(package)));
    assert!(
        rejected.diagnostics.iter().any(|item| matches!(&item.code, AdmissionDiagnosticCode::CaseCollision { .. })),
        "{rejected:?}"
    );
}

#[test]
fn duplicate_paths_modes_and_file_ancestors_are_rejected() {
    let mut package = ten_component_bundle();
    package.archive.push(file("agents/reviewer.md", 0o644, b"again"));
    package.archive.push(file("hooks/pre.sh/inner", 0o644, b"x"));
    package.archive.push(file("big.bin", 0o17777, b"x"));
    let rejected = rejection(&request(resealed(package)));
    assert!(rejected.has(&AdmissionDiagnosticCode::DuplicatePath));
    assert!(rejected.has(&AdmissionDiagnosticCode::AncestorNotDirectory { ancestor: String::from("hooks/pre.sh") }));
    assert!(rejected.has(&AdmissionDiagnosticCode::InvalidMode { mode: 0o17777 }));
}

fn declarative_package(archive: Vec<ArchiveEntry>) -> PluginPackageV2 {
    let mut package = ten_component_bundle();
    package.components.retain(|item| item.host_code.is_none());
    package.risk_host_code = false;
    package.archive.extend(archive);
    resealed(package)
}

#[test]
fn symlinks_must_stay_inside_the_package() {
    let ok = declarative_package(vec![link("docs", "skills/review"), link("docs-alias", "docs/../agents")]);
    assert!(validate_package(&request(ok)).is_ok());

    let escape = declarative_package(vec![link("out", "../../outside")]);
    assert!(rejection(&request(escape)).has(&AdmissionDiagnosticCode::SymlinkEscape));

    let nested_escape = declarative_package(vec![dir("x"), link("x/up", "../.."), link("y", "x/up/z")]);
    assert!(rejection(&request(nested_escape)).has(&AdmissionDiagnosticCode::SymlinkEscape));

    let absolute = declarative_package(vec![link("abs", "/etc")]);
    assert!(rejection(&request(absolute)).has(&AdmissionDiagnosticCode::SymlinkTargetInvalid));

    let cycle = declarative_package(vec![link("a", "b"), link("b", "a")]);
    assert!(rejection(&request(cycle)).has(&AdmissionDiagnosticCode::SymlinkCycle));
}

#[test]
fn host_code_packages_cannot_carry_symlinks() {
    let mut package = ten_component_bundle();
    package.archive.push(link("docs", "skills/review"));
    assert!(rejection(&request(resealed(package))).has(&AdmissionDiagnosticCode::SymlinkInHostCodePackage));
}

#[test]
fn a_newer_kernel_revision_is_rejected_alone_before_anything_else() {
    let mut package = ten_component_bundle();
    package.min_kernel_revision = KERNEL_REVISION + 1;
    package.name = String::from("!!invalid!!");
    let rejected = rejection(&request(package));
    assert_eq!(
        rejected.diagnostics,
        vec![AdmissionDiagnostic {
            pointer: String::from("/requires/kernelRevision"),
            code: AdmissionDiagnosticCode::UnsupportedKernelRevision {
                required: KERNEL_REVISION + 1,
                supported: KERNEL_REVISION
            },
        }],
        "a newer grammar is never partially interpreted"
    );
}

#[test]
fn native_host_code_needs_kernel_revision_five_and_first_party_ownership() {
    let mut package = ten_component_bundle();
    package.min_kernel_revision = 4;
    package.ownership.distributed = Distribution::ThirdParty;
    package.ownership.support_tier = SupportTier::Community;
    let rejected = rejection(&request(package));
    assert!(rejected.has(&AdmissionDiagnosticCode::FeatureRequiresKernelRevision {
        feature: KernelFeature::NativeHostCode,
        required: NATIVE_HOST_CODE_KERNEL_REVISION,
        declared: 4,
    }));
    assert!(rejected.has(&AdmissionDiagnosticCode::NativeRuntimeRequiresFirstParty));
}

#[test]
fn executable_components_must_declare_source_key_and_privileges() {
    let mut package = ten_component_bundle();
    for item in &mut package.components {
        if item.id == "plugin.main" {
            item.host_code = None;
        }
    }
    assert!(rejection(&request(package)).has(&AdmissionDiagnosticCode::HostCodeDeclarationMissing));

    let mut package = ten_component_bundle();
    for item in &mut package.components {
        if let Some(decl) = item.host_code.as_mut()
            && item.id == "hook.pre"
        {
            decl.host_code_source_key = None;
            decl.policy_resources = None;
        }
    }
    let rejected = rejection(&request(package));
    assert!(rejected.has(&AdmissionDiagnosticCode::HostCodeSourceKeyMissing));
    assert!(rejected.has(&AdmissionDiagnosticCode::PolicyResourcesUndeclared));

    let mut package = ten_component_bundle();
    for item in &mut package.components {
        if item.id == "skill.review" {
            item.host_code = host_code(NativeRuntime::OpenCodePlugin, Some(vec![]));
        }
    }
    assert!(rejection(&request(package)).has(&AdmissionDiagnosticCode::HostCodeNotAllowedForKind));
}

#[test]
fn wildcard_and_malformed_privileges_are_rejected() {
    let wildcards = [
        network("*"),
        network("*.example.com"),
        network("0.0.0.0"),
        PolicyResource::Env { name: String::from("*") },
        PolicyResource::Filesystem {
            root: FsRoot::Workspace,
            relative: String::from("**"),
            access: FsAccess::ReadWrite,
        },
    ];
    for resource in wildcards {
        let mut package = ten_component_bundle();
        for item in &mut package.components {
            if let Some(decl) = item.host_code.as_mut()
                && item.id == "plugin.main"
            {
                decl.policy_resources = Some(vec![resource.clone()]);
            }
        }
        assert!(rejection(&request(package)).has(&AdmissionDiagnosticCode::WildcardPrivilege), "{resource:?}");
    }
    let malformed = [
        network("bad host"),
        network("example.com:99999"),
        PolicyResource::Filesystem {
            root: FsRoot::Workspace,
            relative: String::from("../etc"),
            access: FsAccess::Read,
        },
        PolicyResource::Env { name: String::from("1BAD") },
    ];
    for resource in malformed {
        let mut package = ten_component_bundle();
        for item in &mut package.components {
            if let Some(decl) = item.host_code.as_mut()
                && item.id == "plugin.main"
            {
                decl.policy_resources = Some(vec![resource.clone()]);
            }
        }
        assert!(rejection(&request(package)).has(&AdmissionDiagnosticCode::InvalidPolicyResource), "{resource:?}");
    }
    let mut package = ten_component_bundle();
    for item in &mut package.components {
        if let Some(decl) = item.host_code.as_mut()
            && item.id == "plugin.main"
        {
            decl.policy_resources = Some(vec![network("a.example"), network("a.example")]);
        }
    }
    assert!(rejection(&request(package)).has(&AdmissionDiagnosticCode::DuplicatePolicyResource));
}

#[test]
fn the_host_code_risk_claim_must_match_the_components() {
    let mut package = ten_component_bundle();
    package.risk_host_code = false;
    assert!(
        rejection(&request(package))
            .has(&AdmissionDiagnosticCode::HostCodeRiskMismatch { declared: false, actual: true })
    );
}

#[test]
fn component_identities_and_sources_are_checked() {
    let mut package = ten_component_bundle();
    package.components.push(component("skill.review", ComponentKind::Command, "commands/ship.md"));
    package.components.push(component("command.missing", ComponentKind::Command, "commands/absent.md"));
    package.components.push(component("skill.bad", ComponentKind::Skill, "agents/reviewer.md"));
    package.components.push(component("command.dir", ComponentKind::Command, "skills/review"));
    let rejected = rejection(&request(package));
    assert!(rejected.has(&AdmissionDiagnosticCode::DuplicateComponentId));
    assert!(rejected.has(&AdmissionDiagnosticCode::ComponentSourceMissing));
    assert!(rejected.has(&AdmissionDiagnosticCode::SkillSourceNotSkillManifest));
    let dir_source =
        rejected.diagnostics.iter().find(|item| item.pointer == "/components/command.dir/sourcePath").unwrap();
    assert_eq!(dir_source.code, AdmissionDiagnosticCode::ComponentSourceMissing, "a directory is not a source");
}

#[test]
fn metadata_and_scope_compatibility_are_checked() {
    let mut package = ten_component_bundle();
    package.id = PackageId::new("Not An Id").unwrap();
    package.display_name = Some("长".repeat(257));
    package.scopes = vec![ScopeKind::Global, ScopeKind::Global];
    let mut admission = request(package);
    admission.target_scope = InstallScope::Project { project_id: ProjectId::new("prj_1").unwrap() };
    let rejected = rejection(&admission);
    for code in [
        AdmissionDiagnosticCode::InvalidPackageId,
        AdmissionDiagnosticCode::InvalidDisplayName,
        AdmissionDiagnosticCode::DuplicateInstallScope,
        AdmissionDiagnosticCode::ScopeNotSupported { requested: ScopeKind::Project },
    ] {
        assert!(rejected.has(&code), "{code:?}: {rejected:?}");
    }
}

#[test]
fn secrets_never_travel_as_plain_option_values() {
    let mut admission = request(ten_component_bundle());
    admission.option_values.insert(String::from("token"), OptionValue::Text(String::from("sk-live-plain")));
    admission.credential_bindings.clear();
    let rejected = rejection(&admission);
    assert!(rejected.has(&AdmissionDiagnosticCode::SecretInPlainOption));
    assert!(rejected.has(&AdmissionDiagnosticCode::MissingRequiredCredential));
    assert!(!format!("{rejected:?}").contains("sk-live-plain"), "diagnostics never echo values");

    let mut admission = request(ten_component_bundle());
    admission
        .credential_bindings
        .insert(String::from("region"), SecretBinding::Inline(Redacted::new(String::from("x"))));
    admission.credential_bindings.insert(String::from("token"), SecretBinding::Inline(Redacted::new(String::new())));
    let rejected = rejection(&admission);
    assert!(rejected.has(&AdmissionDiagnosticCode::CredentialBindingForPlainOption));
    assert!(rejected.has(&AdmissionDiagnosticCode::EmptyCredentialBinding));

    let inline = SecretBinding::Inline(Redacted::new(String::from("sk-live-inline")));
    assert!(!format!("{inline:?}").contains("sk-live-inline"));
}

#[test]
fn option_schema_and_value_types_are_enforced() {
    let mut package = ten_component_bundle();
    package.options.insert(
        String::from("flag"),
        OptionSpec {
            kind: OptionKind::Boolean,
            required: false,
            sensitive: false,
            default: Some(OptionValue::Number(1.into())),
        },
    );
    package.options.insert(
        String::from("pin"),
        OptionSpec {
            kind: OptionKind::Text,
            required: false,
            sensitive: true,
            default: Some(OptionValue::Text(String::from("1234"))),
        },
    );
    let mut admission = request(package);
    admission.option_values.insert(String::from("retries"), OptionValue::Text(String::from("three")));
    admission.option_values.insert(String::from("ghost"), OptionValue::Boolean(true));
    admission.option_values.remove("region");
    let rejected = rejection(&admission);
    for code in [
        AdmissionDiagnosticCode::OptionDefaultTypeMismatch,
        AdmissionDiagnosticCode::SensitiveOptionDefault,
        AdmissionDiagnosticCode::OptionTypeMismatch { expected: OptionKind::Number },
        AdmissionDiagnosticCode::UnknownOption,
        AdmissionDiagnosticCode::MissingRequiredOption,
    ] {
        assert!(rejected.has(&code), "{code:?}: {rejected:?}");
    }
}

#[test]
fn the_content_digest_is_deterministic_and_binds_every_entry() {
    let package = ten_component_bundle();
    let forward = package_content_digest(&package.archive);
    let mut reversed = package.archive.clone();
    reversed.reverse();
    assert_eq!(package_content_digest(&reversed), forward, "independent of listing order");

    // Golden value: changing the canonical encoding must be a deliberate, reviewed change.
    let golden = package_content_digest(&[file("a.txt", 0o644, b"abc"), dir("d"), link("l", "a.txt")]);
    assert_eq!(golden, package_content_digest(&[link("l", "a.txt"), file("a.txt", 0o644, b"abc"), dir("d")]));
    assert_eq!(golden.digest().to_hex(), GOLDEN_DIGEST);

    let mut exec_bit = package.archive.clone();
    if let Some(ArchiveNode::File { mode, .. }) = exec_bit.iter_mut().map(|entry| &mut entry.node).next_back() {
        *mode = 0o644;
    }
    assert_ne!(package_content_digest(&exec_bit), forward, "a mode change changes the digest");

    let mut tampered = package.clone();
    tampered.archive.push(file("extra.js", 0o644, b"payload"));
    let rejected = rejection(&request(tampered));
    assert!(rejected.diagnostics.iter().any(|item| matches!(
        &item.code,
        AdmissionDiagnosticCode::ContentDigestMismatch { declared, .. } if *declared == forward
    )));
}

/// `pluginTreeDigest` of the kernel (`packages/codepuppy-kernel/src/plugin-package.ts`) for the
/// same three nodes, computed by running the kernel under Bun.
const GOLDEN_DIGEST: &str = "f041d46f724cbb380f7ecec893dcdafb541a0c8b6b665efc11fa9b5000ec3fd2";

/// The preinstalled seed packages the desktop ships, each with the `treeDigest` the kernel
/// computed for its tree.
const PREINSTALL_SEED: &str = include_str!("../../../../tests/samples/catalog-v2/preinstall-seed.json");

fn archive_of(tree: &serde_json::Value) -> Vec<ArchiveEntry> {
    let text = |node: &serde_json::Value, key: &str| node[key].as_str().unwrap().to_owned();
    let number = |node: &serde_json::Value, key: &str| node[key].as_u64().unwrap();
    tree.as_array()
        .unwrap()
        .iter()
        .map(|node| {
            let entry = match node["kind"].as_str().unwrap() {
                "directory" => ArchiveNode::Directory { mode: u32::try_from(number(node, "mode")).unwrap() },
                "file" => ArchiveNode::File {
                    mode: u32::try_from(number(node, "mode")).unwrap(),
                    bytes: number(node, "bytes"),
                    digest: Sha256Digest::parse_prefixed(&text(node, "digest")).unwrap(),
                },
                "symlink" => ArchiveNode::Symlink { target: text(node, "target") },
                other => panic!("unknown node kind {other}"),
            };
            ArchiveEntry { path: text(node, "path"), node: entry }
        })
        .collect()
}

#[test]
fn every_preinstalled_seed_package_digest_matches_the_kernel() {
    let seed: serde_json::Value = serde_json::from_str(PREINSTALL_SEED).unwrap();
    let mut matched = Vec::new();
    for package in seed["packages"].as_array().unwrap() {
        let manifest = &package["manifest"];
        let archive = archive_of(&manifest["tree"]);
        let declared =
            ContentDigest::new(Sha256Digest::parse_prefixed(manifest["treeDigest"].as_str().unwrap()).unwrap());
        let id = package["id"].as_str().unwrap();
        assert_eq!(unresolved_tree_order(&archive), None, "{id}");
        assert_eq!(package_content_digest(&archive), declared, "{id}");
        matched.push(id.to_owned());
    }
    for id in ["package:computer-use", "package:core-skills", "package:dev-kit", "package:office", "package:video"] {
        assert!(matched.iter().any(|seen| seen == id), "{id} is not in the seed");
    }
}

#[test]
fn nodes_are_ordered_by_icu_root_collation_like_the_kernel() {
    // Kernel order: a"q, agents, README.md, skills/a b, skills/a_b, skills/a-b/x, skills/a.md,
    // skills/A.md, skills/a/b, skills/a~b, skills/a$b, skills/a10, skills/a2, skills/a9, Zeta.
    // Byte order would put README.md and Zeta first and skills/a/b before skills/a-b/x.
    let archive = vec![
        file("skills/a/b", 0o644, b"1"),
        file("README.md", 0o644, b"2"),
        dir("agents"),
        file("skills/a-b/x", 0o755, b"3"),
        file("skills/a_b", 0o644, b""),
        link("skills/A.md", "a/b"),
        file("skills/a.md", 0o644, b"5"),
        file("skills/a10", 0o644, b"6"),
        file("skills/a2", 0o644, b"7"),
        file("Zeta", 0o644, b"a"),
        file("a\"q", 0o644, b"b"),
        file("skills/a b", 0o644, b"c"),
        file("skills/a~b", 0o644, b"d"),
        file("skills/a$b", 0o644, b"e"),
        file("skills/a9", 0o644, b"f"),
    ];
    assert_eq!(unresolved_tree_order(&archive), None);
    assert_eq!(
        package_content_digest(&archive).digest().to_hex(),
        "c6de1598fa529192c4a0555f413159b24f19e94618d94fd4ab9f6ac4733edbd9"
    );
    // The names of its folders may be in Chinese.
    let decided = vec![
        file("skills/文档/b.md", 0o644, b"b"),
        file("skills/文档/a.md", 0o644, b"a"),
        dir("skills/文档"),
        file("README.md", 0o644, b"r"),
    ];
    assert_eq!(unresolved_tree_order(&decided), None);
    assert_eq!(
        package_content_digest(&decided).digest().to_hex(),
        "c01ccbe20de8ac38b78ec13dab45201f680a037ec78b4e3e2a17a809b67a45bf"
    );
}

/// `testdata/generate-tree-order.ts` recorded them from the runtime of the engine, whose kernel takes the digest again.
#[test]
fn names_in_chinese_are_in_the_order_of_the_kernels_own_runtime() {
    let recorded: serde_json::Value = serde_json::from_str(include_str!("../../testdata/tree-order.json")).unwrap();
    let expected: Vec<&str> =
        recorded["sorted"].as_array().unwrap().iter().map(|path| path.as_str().unwrap()).collect();
    assert_eq!(expected.len(), 1500);
    let mut sorted = expected.clone();
    sorted.sort_unstable();
    assert_ne!(sorted, expected, "it is not the order of their code points");
    sorted.sort_by(|a, b| tree_order::kernel_order(a, b));
    let other = sorted.iter().zip(&expected).position(|(own, expected)| own != expected);
    assert_eq!(other.map(|at| (&sorted[at], &expected[at])), None);
    assert_eq!(tree_order::undecided_pair(&sorted), None);
}

#[test]
fn an_order_decided_by_text_the_validator_cannot_collate_is_named_not_guessed() {
    // The kernel sorts Hangul before Han (한국 before 中文), the reverse of code point order, so
    // the code-point fallback cannot reproduce its digest.
    let undecided = vec![file("docs/中文.md", 0o644, b"b"), file("docs/한국.md", 0o644, b"a")];
    let kernel = "afbcd9b0ea690cc3a9f7637318cff10987f7c2848a721539badbe772f6407748";
    assert_ne!(package_content_digest(&undecided).digest().to_hex(), kernel);
    let pair = (String::from("docs/中文.md"), String::from("docs/한국.md"));
    assert_eq!(unresolved_tree_order(&undecided), Some(pair.clone()));
    let mut package = declarative_package(undecided.clone());
    package.content_digest = ContentDigest::new(Sha256Digest::parse_hex(kernel).unwrap());
    let rejected = rejection(&request(package));
    let (first, second) = pair;
    assert!(rejected.diagnostics.iter().any(|item| item.code
        == AdmissionDiagnosticCode::PathCollationUnsupported { first: first.clone(), second: second.clone() }));
    assert!(
        !rejected
            .diagnostics
            .iter()
            .any(|item| matches!(item.code, AdmissionDiagnosticCode::ContentDigestMismatch { .. }))
    );
    // A declared digest that agrees with the validator's order proves the order and is admitted.
    assert!(validate_package(&request(declarative_package(undecided))).is_ok());
}

#[test]
fn diagnostics_are_sorted_deduplicated_and_order_independent() {
    let mut package = ten_component_bundle();
    package.archive.push(file("/abs", 0o644, b"x"));
    package.archive.push(file("x/../y", 0o644, b"x"));
    let mut reversed = package.clone();
    reversed.archive.reverse();
    let left = rejection(&request(package)).diagnostics;
    let right = rejection(&request(reversed)).diagnostics;
    assert_eq!(left, right);
    let mut sorted = left.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(left, sorted);
}

#[test]
fn too_many_components_are_rejected() {
    let mut package = ten_component_bundle();
    for index in 0..MAX_COMPONENTS {
        package.components.push(component(&format!("cmd.{index}"), ComponentKind::Command, "commands/ship.md"));
    }
    let found = package.components.len();
    assert!(
        rejection(&request(package)).has(&AdmissionDiagnosticCode::TooManyComponents { max: MAX_COMPONENTS, found })
    );
}
