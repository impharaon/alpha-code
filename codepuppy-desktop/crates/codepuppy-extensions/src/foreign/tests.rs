//! Verification suite for `foreign`: covers Acceptance 1–7 with synthetic official-doc fixtures,
//! end-to-end `ConvertedPlugin::accept` / `admission::admit` / `process::local_process` checks,
//! and explicit counterexamples proving secret leaks and dropped entries turn red.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{InstallScope, PackageId, ProjectId};
use codepuppy_contracts::primitives::Redacted;
use serde_json::{Value, json};

use super::*;
use crate::admission::{ClaimedComponent, ClaimedMaterialization, PackageAdmissionInput, admit};
use crate::definition::PackageDefinition;
use crate::facts::PackageFacts;
use crate::process::{AppPlaces, ProcessPackage, ProcessRefusal, Surroundings, local_process};

const OPEN_PROJECT: &str = "/work/sample-app";
const HOME: &str = "/Users/dev";

const FIXTURE_MANIFEST: &str = include_str!("../../testdata/foreign/manifest.json");
const CLAUDE_USER_JSON: &[u8] = include_bytes!("../../testdata/foreign/claude-user.json");
const CLAUDE_PROJECT_MCP_JSON: &[u8] = include_bytes!("../../testdata/foreign/claude-project.mcp.json");
const CLAUDE_AGENT_REVIEWER_MD: &[u8] = include_bytes!("../../testdata/foreign/claude-agent-reviewer.md");
const CLAUDE_COMMAND_DEPLOY_MD: &[u8] = include_bytes!("../../testdata/foreign/claude-command-deploy.md");
const CODEX_CONFIG_TOML: &[u8] = include_bytes!("../../testdata/foreign/codex-config.toml");
const CODEX_PROMPT_REVIEW_MD: &[u8] = include_bytes!("../../testdata/foreign/codex-prompt-review.md");
const CODEX_AGENT_SECURITY_TOML: &[u8] = include_bytes!("../../testdata/foreign/codex-agent-security.toml");

/// Synthetic secret and private-data canaries embedded in the test fixtures.
/// None of these may ever appear in `Debug` output, `ConvertedPlugin.definition`, or `ConvertedPlugin.files`.
const ALL_CANARIES: &[&str] = &[
    "CANARY_CLAUDE_UNRELATED_ACCOUNT_TOKEN",
    "CANARY_CLAUDE_ENV_LITERAL_001",
    "CANARY_CLAUDE_ENV_FALLBACK_002",
    "CANARY_CLAUDE_HEADER_LITERAL_003",
    "CANARY_CLAUDE_OAUTH_SECRET_004",
    "CANARY_CLAUDE_ARG_TOKEN_005",
    "CANARY_CLAUDE_DB_PASS_006",
    "CANARY_PRIVATE_PROJECT_HISTORY_NEVER_COPY",
    "CANARY_CLAUDE_PROJECT_BEARER_007",
    "CANARY_CODEX_ENV_PAT_008",
    "CANARY_CODEX_HEADER_SECRET_009",
    "CANARY_CODEX_AGENT_INLINE_SECRET_010",
];

fn fixture_scan_input() -> ScanInput {
    ScanInput {
        open_project: Some(OPEN_PROJECT.to_owned()),
        files: vec![
            SourceFile {
                place: PlaceId::ClaudeUserConfig,
                relative_path: String::new(),
                path: String::from("/home/example/.claude.json"),
                content: FileContent::Bytes(CLAUDE_USER_JSON.to_vec()),
            },
            SourceFile {
                place: PlaceId::ClaudeProjectMcp,
                relative_path: String::new(),
                path: format!("{OPEN_PROJECT}/.mcp.json"),
                content: FileContent::Bytes(CLAUDE_PROJECT_MCP_JSON.to_vec()),
            },
            SourceFile {
                place: PlaceId::ClaudeUserAgents,
                relative_path: String::from("code-reviewer.md"),
                path: String::from("/home/example/.claude/agents/code-reviewer.md"),
                content: FileContent::Bytes(CLAUDE_AGENT_REVIEWER_MD.to_vec()),
            },
            SourceFile {
                place: PlaceId::ClaudeProjectCommands,
                relative_path: String::from("release/deploy.md"),
                path: format!("{OPEN_PROJECT}/.claude/commands/release/deploy.md"),
                content: FileContent::Bytes(CLAUDE_COMMAND_DEPLOY_MD.to_vec()),
            },
            SourceFile {
                place: PlaceId::CodexUserConfig,
                relative_path: String::new(),
                path: String::from("/home/example/.codex/config.toml"),
                content: FileContent::Bytes(CODEX_CONFIG_TOML.to_vec()),
            },
            SourceFile {
                place: PlaceId::CodexUserPrompts,
                relative_path: String::from("review.md"),
                path: String::from("/home/example/.codex/prompts/review.md"),
                content: FileContent::Bytes(CODEX_PROMPT_REVIEW_MD.to_vec()),
            },
            SourceFile {
                place: PlaceId::CodexUserAgents,
                relative_path: String::from("security_auditor.toml"),
                path: String::from("/home/example/.codex/agents/security_auditor.toml"),
                content: FileContent::Bytes(CODEX_AGENT_SECURITY_TOML.to_vec()),
            },
        ],
        existing: Vec::new(),
    }
}

fn find_entry<'a>(
    report: &'a ScanReport,
    tool: ForeignTool,
    scope: ForeignScope,
    kind: ForeignKind,
    name: &str,
) -> &'a ForeignEntry {
    report
        .entries
        .iter()
        .find(|e| e.tool == tool && e.scope == scope && e.kind == kind && e.name == name)
        .unwrap_or_else(|| panic!("missing entry ({tool:?}, {scope:?}, {kind:?}, {name}) in {:?}", report.entries))
}

fn expect_importable(entry: &ForeignEntry) -> &ImportableItem {
    match &entry.outcome {
        EntryOutcome::Importable(item) => item,
        EntryOutcome::Unimportable(reason) => panic!("expected {} to be importable, got {reason:?}", entry.name),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum SecretLeak {
    Debug { canary: String },
    Definition { entry: String, canary: String },
    File { entry: String, file: String, canary: String },
}

fn check_debug_for_secrets(debug_text: &str, canaries: &[&str]) -> Result<(), SecretLeak> {
    for &canary in canaries {
        if debug_text.contains(canary) {
            return Err(SecretLeak::Debug { canary: canary.to_owned() });
        }
    }
    Ok(())
}

fn check_definitions_for_secrets(report: &ScanReport, canaries: &[&str]) -> Result<(), SecretLeak> {
    for entry in &report.entries {
        let EntryOutcome::Importable(item) = &entry.outcome else { continue };
        let def_json = item.plugin.definition.to_string();
        for &canary in canaries {
            if def_json.contains(canary) {
                return Err(SecretLeak::Definition { entry: entry.name.clone(), canary: canary.to_owned() });
            }
        }
    }
    Ok(())
}

fn check_files_for_secrets(report: &ScanReport, canaries: &[&str]) -> Result<(), SecretLeak> {
    for entry in &report.entries {
        let EntryOutcome::Importable(item) = &entry.outcome else { continue };
        for &canary in canaries {
            for (file_path, bytes) in &item.plugin.files {
                if bytes.windows(canary.len()).any(|w| w == canary.as_bytes()) {
                    return Err(SecretLeak::File {
                        entry: entry.name.clone(),
                        file: file_path.clone(),
                        canary: canary.to_owned(),
                    });
                }
            }
        }
    }
    Ok(())
}

fn assert_no_secret_leak(report: &ScanReport, canaries: &[&str]) -> Result<(), SecretLeak> {
    check_debug_for_secrets(&format!("{report:?}"), canaries)?;
    check_definitions_for_secrets(report, canaries)?;
    check_files_for_secrets(report, canaries)?;
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
struct DroppedEntry {
    tool: ForeignTool,
    scope: ForeignScope,
    kind: ForeignKind,
    name: String,
}

fn assert_no_dropped_entries(
    report: &ScanReport,
    expected: &[(ForeignTool, ForeignScope, ForeignKind, &str)],
) -> Result<(), DroppedEntry> {
    for &(tool, scope, kind, name) in expected {
        let present =
            report.entries.iter().any(|e| e.tool == tool && e.scope == scope && e.kind == kind && e.name == name);
        if !present {
            return Err(DroppedEntry { tool, scope, kind, name: name.to_owned() });
        }
    }
    Ok(())
}

fn admit_plugin(plugin: &ConvertedPlugin, scope: InstallScope) {
    let accepted = plugin.clone().accept().unwrap_or_else(|err| panic!("accept failed: {err:?}"));
    let def: &PackageDefinition = &accepted.definition;
    let admitted = admit(&PackageAdmissionInput {
        package_id: def.id.clone(),
        target_scope: scope,
        manifest_json: &def.json,
        manifest_digest: def.digest,
        materialization: ClaimedMaterialization::Copy { content: def.content },
        source_key: None,
        components: def
            .entries
            .iter()
            .map(|entry| ClaimedComponent { entry_id: &entry.id, kind: entry.kind, runtime: None })
            .collect(),
        grants: Vec::new(),
    });
    assert!(admitted.is_ok(), "admission failed for {}: {:?}", def.id, admitted.err());
}

// ── AC 1: Places table & official documentation fixtures ─────────────────────────────────

#[test]
fn places_table_covers_all_user_and_project_locations_for_claude_and_codex() {
    let user_only = places(false);
    let with_project = places(true);
    assert_eq!(user_only.len(), 11);
    assert_eq!(with_project.len(), 19);
    assert!(user_only.iter().all(|p| p.root == PlaceRoot::Home && p.scope == ForeignScope::User));

    let paths: BTreeSet<(ForeignTool, ForeignScope, &str)> =
        with_project.iter().map(|p| (p.tool, p.scope, p.relative_path)).collect();
    for required in [
        (ForeignTool::ClaudeCode, ForeignScope::User, ".claude.json"),
        (ForeignTool::ClaudeCode, ForeignScope::Project, ".mcp.json"),
        (ForeignTool::ClaudeCode, ForeignScope::User, ".claude/agents"),
        (ForeignTool::ClaudeCode, ForeignScope::Project, ".claude/agents"),
        (ForeignTool::ClaudeCode, ForeignScope::User, ".claude/commands"),
        (ForeignTool::ClaudeCode, ForeignScope::Project, ".claude/commands"),
        (ForeignTool::Codex, ForeignScope::User, ".codex/config.toml"),
        (ForeignTool::Codex, ForeignScope::Project, ".codex/config.toml"),
        (ForeignTool::Codex, ForeignScope::User, ".codex/prompts"),
        (ForeignTool::Codex, ForeignScope::Project, ".codex/prompts"),
        (ForeignTool::Codex, ForeignScope::User, ".codex/agents"),
        (ForeignTool::Codex, ForeignScope::Project, ".codex/agents"),
        (ForeignTool::ClaudeCode, ForeignScope::User, ".claude/skills"),
        (ForeignTool::ClaudeCode, ForeignScope::Project, ".claude/skills"),
        (ForeignTool::ClaudeCode, ForeignScope::User, ".claude/plugins/installed_plugins.json"),
        (ForeignTool::Codex, ForeignScope::User, ".agents/skills"),
        (ForeignTool::Codex, ForeignScope::User, ".codex/skills"),
        (ForeignTool::Codex, ForeignScope::Project, ".agents/skills"),
    ] {
        assert!(paths.contains(&required), "missing required place {required:?}");
    }
    for spec in PLACES {
        assert_eq!(spec.id.spec(), spec);
        assert!(spec.max_bytes >= MAX_DEFINITION_BYTES);
        assert!(!spec.kinds.is_empty());
    }
}

#[test]
fn synthetic_fixtures_carry_official_documentation_provenance_without_user_data() {
    let manifest: Value = serde_json::from_str(FIXTURE_MANIFEST).unwrap();
    assert_eq!(manifest["checkedDate"].as_str(), Some("2026-12-25"));
    let fixtures = manifest["fixtures"].as_array().unwrap();
    assert_eq!(fixtures.len(), 7);
    let mut files = BTreeSet::new();
    for entry in fixtures {
        let file = entry["file"].as_str().unwrap();
        let doc_page = entry["docPage"].as_str().unwrap();
        let doc_version = entry["docVersion"].as_str().unwrap();
        let checked_date = entry["checkedDate"].as_str().unwrap();
        assert!(
            doc_page.starts_with("https://code.claude.com/") || doc_page.starts_with("https://developers.openai.com/"),
            "{file}: expected official doc URL, got {doc_page}"
        );
        assert!(!doc_version.is_empty(), "{file}: missing docVersion");
        assert_eq!(checked_date, "2026-12-25", "{file}: missing checkedDate");
        assert!(files.insert(file));
    }
    assert_eq!(
        files,
        BTreeSet::from([
            "claude-user.json",
            "claude-project.mcp.json",
            "claude-agent-reviewer.md",
            "claude-command-deploy.md",
            "codex-config.toml",
            "codex-prompt-review.md",
            "codex-agent-security.toml",
        ])
    );
}

// ── AC 2 & AC 3: Pure conversion into ConvertedPlugin + typed outcomes ───────────────────

#[test]
fn every_importable_fixture_entry_becomes_an_admitted_plugin_package_v2() {
    let report = scan(&fixture_scan_input());
    let project_scope = InstallScope::Project { project_id: ProjectId::new("prj_sample").unwrap() };

    let mut importable_count = 0;
    for entry in &report.entries {
        assert!(!entry.source_file.is_empty(), "{entry:?}");
        assert!(!entry.name.is_empty(), "{entry:?}");
        let EntryOutcome::Importable(item) = &entry.outcome else { continue };
        importable_count += 1;
        assert_eq!(item.plugin.definition["id"].as_str(), Some(entry.identity.package_id_str()));
        admit_plugin(&item.plugin, InstallScope::Global);
        admit_plugin(&item.plugin, project_scope.clone());

        let facts = PackageFacts::of(&item.plugin.definition);
        assert_eq!(facts.components.len(), 1, "each foreign entry becomes one package component: {}", entry.name);
        assert_eq!(facts.components[0].name, entry.name);
    }
    // Importable in fixture bundle:
    // Claude User MCP: github, docs-remote (2)
    // Claude User->Project MCP (per-project in ~/.claude.json): local-db (1)
    // Claude Project .mcp.json: github, events (2)
    // Claude User Agent: code-reviewer (1)
    // Claude Project Command: release/deploy (1)
    // Codex User MCP: github, openai_docs, disabled_local (importable with disabled_in_source=true) (3)
    // Codex User Agents: security_auditor (resolved via config_file!), inline_triage (2)
    // Codex User Prompt (Command): review (1)
    assert_eq!(importable_count, 13);

    // Verify closed project's server in ~/.claude.json was NOT imported.
    assert!(!report.entries.iter().any(|e| e.name == "other-project-server"));

    // Verify per-project MCP in ~/.claude.json is omitted when no project is open,
    // and matched even with a trailing slash on `open_project`.
    let mut no_proj_input = fixture_scan_input();
    no_proj_input.open_project = None;
    let no_proj_report = scan(&no_proj_input);
    assert!(!no_proj_report.entries.iter().any(|e| e.name == "local-db"));

    let mut trailing_slash_input = fixture_scan_input();
    trailing_slash_input.open_project = Some(format!("{OPEN_PROJECT}/"));
    let trailing_report = scan(&trailing_slash_input);
    let local_db = find_entry(
        &trailing_report,
        ForeignTool::ClaudeCode,
        ForeignScope::Project,
        ForeignKind::McpServer,
        "local-db",
    );
    expect_importable(local_db);

    // Verify Claude agent parsed `disallowedTools` (camelCase), `tools`, `model`, `effort`, `memory`, `maxTurns`, `skills`,
    // and reported unsupported capabilities/settings without blocking import.
    let reviewer =
        find_entry(&report, ForeignTool::ClaudeCode, ForeignScope::User, ForeignKind::Agent, "code-reviewer");
    let reviewer_item = expect_importable(reviewer);
    let reviewer_entry = &reviewer_item.plugin.definition["entries"][0];
    assert_eq!(reviewer_entry["kind"], "agent");
    assert_eq!(reviewer_entry["invocation"]["deniedTools"], json!([{ "tool": "Write" }, { "tool": "Edit" }]));
    assert_eq!(reviewer_entry["invocation"]["effort"], "high");
    assert_eq!(reviewer_entry["invocation"]["memory"], "project");
    assert_eq!(reviewer_entry["invocation"]["maxTurns"], 12);
    assert!(
        reviewer_item
            .unmapped_fields
            .contains(&UnmappedField { field: String::from("hooks"), kind: UnmappedFieldKind::UnsupportedCapability })
    );
    assert!(reviewer_item.unmapped_fields.contains(&UnmappedField {
        field: String::from("permissionMode"),
        kind: UnmappedFieldKind::UnsupportedSetting,
    }));
    assert!(
        reviewer_item
            .unmapped_fields
            .contains(&UnmappedField { field: String::from("customTeam"), kind: UnmappedFieldKind::UnknownField })
    );

    // Verify Claude command and Codex prompt preserve their argument syntax (`claude` vs `codex`).
    let deploy =
        find_entry(&report, ForeignTool::ClaudeCode, ForeignScope::Project, ForeignKind::Command, "release/deploy");
    assert_eq!(expect_importable(deploy).plugin.definition["entries"][0]["invocation"]["argumentSyntax"], "claude");
    assert_eq!(expect_importable(deploy).plugin.definition["entries"][0]["invocation"]["implicitInvocation"], false);

    let codex_review = find_entry(&report, ForeignTool::Codex, ForeignScope::User, ForeignKind::Command, "review");
    assert_eq!(
        expect_importable(codex_review).plugin.definition["entries"][0]["invocation"]["argumentSyntax"],
        "codex"
    );

    // Verify Codex standalone agent resolved via config.toml `config_file` appears ONCE (not duplicated)
    // and carries its model, effort, and instructions as Markdown.
    let auditors: Vec<_> = report.entries.iter().filter(|e| e.name == "security_auditor").collect();
    assert_eq!(auditors.len(), 1);
    let auditor_item = expect_importable(auditors[0]);
    assert_eq!(auditor_item.plugin.definition["entries"][0]["invocation"]["effort"], "high");
    assert_eq!(auditor_item.plugin.definition["entries"][0]["invocation"]["model"]["alias"], "gpt-5.4");
    assert!(auditor_item.unmapped_fields.contains(&UnmappedField {
        field: String::from("mcp_servers"),
        kind: UnmappedFieldKind::UnsupportedCapability,
    }));
    assert!(
        auditor_item.unmapped_fields.contains(&UnmappedField {
            field: String::from("sandbox_mode"),
            kind: UnmappedFieldKind::UnsupportedSetting,
        })
    );

    // Verify `codex_referenced_agent_files` extracts both `config_file` paths purely from bytes.
    assert_eq!(
        codex_referenced_agent_files(CODEX_CONFIG_TOML),
        vec![String::from("agents/does_not_exist.toml"), String::from("agents/security_auditor.toml")]
    );
}

#[test]
fn stdio_mcp_package_starts_with_extracted_secrets_and_reports_unset_env_ref() {
    let report = scan(&fixture_scan_input());
    let gh = find_entry(&report, ForeignTool::ClaudeCode, ForeignScope::User, ForeignKind::McpServer, "github");
    let item = expect_importable(gh);
    let entry = &item.plugin.definition["entries"][0];
    let needs = item.plugin.definition["secrets"].as_array().unwrap();
    let credentials: BTreeMap<String, Redacted<String>> =
        item.secrets.iter().map(|s| (s.need_id.clone(), s.value.to_redacted())).collect();
    let package = ProcessPackage {
        is_bundled: false,
        root: "/packages/github",
        data: "/data/github",
        executables: None,
        option_defs: None,
        options: &BTreeMap::new(),
        needs,
    };

    // When `${CLAUDE_ORG_SLUG}` is unset, `local_process` refuses by naming the missing env var.
    let unset = Surroundings {
        project: OPEN_PROJECT,
        version: Some("2.0.0"),
        credentials: &credentials,
        variable: &|_| None,
        app: &AppPlaces::default(),
        mirrors: None,
    };
    assert_eq!(local_process(entry, package, &unset), Err(ProcessRefusal::NotHere(String::from("CLAUDE_ORG_SLUG"))));

    // Once `${CLAUDE_ORG_SLUG}` is present (and `${BACKUP_API_KEY}` unset so it falls back to its parted secret),
    // the server starts with the exact command, pinned version, and environment values.
    let set = Surroundings {
        project: OPEN_PROJECT,
        version: Some("2.0.0"),
        credentials: &credentials,
        variable: &|name| (name == "CLAUDE_ORG_SLUG").then(|| String::from("acme-org")),
        app: &AppPlaces::default(),
        mirrors: None,
    };
    let process = local_process(entry, package, &set).unwrap();
    assert_eq!(process.command, ["npx", "-y", "@example/github-mcp@2.0.0"]);
    assert_eq!(process.environment.get("GITHUB_TOKEN").map(String::as_str), Some("CANARY_CLAUDE_ENV_LITERAL_001"));
    assert_eq!(process.environment.get("ORG_SLUG").map(String::as_str), Some("acme-org"));
    assert_eq!(process.environment.get("BACKUP_KEY").map(String::as_str), Some("CANARY_CLAUDE_ENV_FALLBACK_002"));
}

// ── AC 4: Secret separation and env reference preservation ───────────────────────────────

#[test]
fn secrets_are_parted_into_redacted_non_serializable_type_and_env_refs_stay_references() {
    let report = scan(&fixture_scan_input());

    // Zero canaries in Debug, definition JSON, or materialized package files.
    assert_eq!(assert_no_secret_leak(&report, ALL_CANARIES), Ok(()));

    // Verify `SecretValue` Debug output is always `[REDACTED]` while explicit store access works.
    let gh = expect_importable(find_entry(
        &report,
        ForeignTool::ClaudeCode,
        ForeignScope::User,
        ForeignKind::McpServer,
        "github",
    ));
    let gh_secrets: BTreeMap<&str, &str> =
        gh.secrets.iter().map(|s| (s.label.as_str(), s.value.expose_secret())).collect();
    assert_eq!(
        gh_secrets,
        BTreeMap::from([
            ("BACKUP_API_KEY", "CANARY_CLAUDE_ENV_FALLBACK_002"),
            ("GITHUB_TOKEN", "CANARY_CLAUDE_ENV_LITERAL_001"),
        ])
    );
    for secret in &gh.secrets {
        assert_eq!(format!("{:?}", secret.value), "[REDACTED]");
        assert!(!format!("{secret:?}").contains(secret.value.expose_secret()));
    }
    // `${CLAUDE_ORG_SLUG}` stayed a pure environment reference, and `${BACKUP_API_KEY:-...}` kept its env ref
    // with the literal fallback replaced by `{ "secret": ... }`.
    let gh_env = &gh.plugin.definition["entries"][0]["environment"];
    assert_eq!(gh_env["ORG_SLUG"], json!([{ "environment": { "name": "CLAUDE_ORG_SLUG" } }]));
    assert_eq!(gh_env["BACKUP_KEY"][0]["environment"]["name"], "BACKUP_API_KEY");
    assert!(gh_env["BACKUP_KEY"][0]["environment"]["default"][0]["secret"].is_string());
    assert!(gh.env_references.contains(&EnvReference { name: String::from("CLAUDE_ORG_SLUG"), has_default: false }));
    assert!(gh.env_references.contains(&EnvReference { name: String::from("BACKUP_API_KEY"), has_default: true }));

    // Claude remote HTTP: `Bearer ${DOCS_BEARER_VAR}` stays a reference; `X-Team-Key` and `oauth.clientSecret` are parted.
    let docs = expect_importable(find_entry(
        &report,
        ForeignTool::ClaudeCode,
        ForeignScope::User,
        ForeignKind::McpServer,
        "docs-remote",
    ));
    assert_eq!(
        docs.plugin.definition["entries"][0]["headers"]["Authorization"],
        json!(["Bearer ", { "environment": { "name": "DOCS_BEARER_VAR" } }])
    );
    let docs_secrets: BTreeMap<&str, &str> =
        docs.secrets.iter().map(|s| (s.label.as_str(), s.value.expose_secret())).collect();
    assert_eq!(
        docs_secrets,
        BTreeMap::from([
            ("X-Team-Key", "CANARY_CLAUDE_HEADER_LITERAL_003"),
            ("clientSecret", "CANARY_CLAUDE_OAUTH_SECRET_004"),
        ])
    );
    assert!(docs.env_references.contains(&EnvReference { name: String::from("DOCS_BEARER_VAR"), has_default: false }));

    // Claude project `.mcp.json`: URL `${API_BASE_URL:-https://api.example.invalid}/mcp` keeps its non-secret default,
    // while `Authorization: Bearer <secret>` preserves `"Bearer "` prefix and parts the token.
    let proj_gh = expect_importable(find_entry(
        &report,
        ForeignTool::ClaudeCode,
        ForeignScope::Project,
        ForeignKind::McpServer,
        "github",
    ));
    assert_eq!(
        proj_gh.plugin.definition["entries"][0]["url"],
        json!([
            { "environment": { "name": "API_BASE_URL", "default": ["https://api.example.invalid"] } },
            "/mcp"
        ])
    );
    assert_eq!(proj_gh.plugin.definition["entries"][0]["headers"]["Authorization"][0], "Bearer ");
    assert_eq!(proj_gh.secrets.len(), 1);
    assert_eq!(proj_gh.secrets[0].value.expose_secret(), "CANARY_CLAUDE_PROJECT_BEARER_007");

    // Claude per-project stdio: inline `--token` arg and `DATABASE_URL` env are parted; `--env-ref ${DB_MODE}` stays ref.
    let local_db = expect_importable(find_entry(
        &report,
        ForeignTool::ClaudeCode,
        ForeignScope::Project,
        ForeignKind::McpServer,
        "local-db",
    ));
    let db_secrets: BTreeSet<&str> = local_db.secrets.iter().map(|s| s.value.expose_secret()).collect();
    assert!(db_secrets.contains("CANARY_CLAUDE_ARG_TOKEN_005"));
    assert!(db_secrets.contains("CANARY_CLAUDE_DB_PASS_006"));
    assert!(local_db.env_references.contains(&EnvReference { name: String::from("DB_MODE"), has_default: false }));

    // Codex `openai_docs`: `bearer_token_env_var` and `env_http_headers` stay references; `http_headers` literal parted.
    let codex_docs = expect_importable(find_entry(
        &report,
        ForeignTool::Codex,
        ForeignScope::User,
        ForeignKind::McpServer,
        "openai_docs",
    ));
    let headers = &codex_docs.plugin.definition["entries"][0]["headers"];
    assert_eq!(headers["Authorization"], json!(["Bearer ", { "environment": { "name": "CODEX_DOCS_BEARER_VAR" } }]));
    assert_eq!(headers["X-Org-Token"], json!([{ "environment": { "name": "CODEX_ORG_HEADER_VAR" } }]));
    assert_eq!(codex_docs.secrets.len(), 1);
    assert_eq!(codex_docs.secrets[0].label, "X-Static-Secret");
    assert_eq!(codex_docs.secrets[0].value.expose_secret(), "CANARY_CODEX_HEADER_SECRET_009");
    assert!(
        codex_docs
            .env_references
            .contains(&EnvReference { name: String::from("CODEX_DOCS_BEARER_VAR"), has_default: false })
    );
    assert!(
        codex_docs
            .env_references
            .contains(&EnvReference { name: String::from("CODEX_ORG_HEADER_VAR"), has_default: false })
    );

    // Codex stdio `github`: `env_vars` stay forwarded env refs, `GH_API_URL = "${GH_API_URL}"` stays ref, `GH_PAT` parted.
    let codex_gh = expect_importable(find_entry(
        &report,
        ForeignTool::Codex,
        ForeignScope::User,
        ForeignKind::McpServer,
        "github",
    ));
    assert_eq!(
        codex_gh.plugin.definition["entries"][0]["forwardEnvironment"],
        json!([
            { "name": "HOME_GH_HOST", "source": "local" },
            { "name": "NODE_EXTRA_CA_CERTS", "source": "local" }
        ])
    );
    assert_eq!(
        codex_gh.plugin.definition["entries"][0]["environment"]["GH_API_URL"],
        json!([{ "environment": { "name": "GH_API_URL" } }])
    );
    assert_eq!(
        codex_gh.plugin.definition["entries"][0]["timeouts"],
        json!({ "startupMs": 20_000, "executionMs": 45_000 })
    );
    assert_eq!(codex_gh.secrets.len(), 1);
    assert_eq!(codex_gh.secrets[0].value.expose_secret(), "CANARY_CODEX_ENV_PAT_008");
}

// ── AC 3 & AC 5: Every typed refusal, fault isolation, and same-name reporting ───────────

#[test]
fn broken_oversized_unknown_fields_and_unknown_transports_leave_all_other_entries_importable() {
    let mut input = fixture_scan_input();
    input.files.extend([
        // Broken JSON
        SourceFile {
            place: PlaceId::ClaudeProjectMcp,
            relative_path: String::new(),
            path: format!("{OPEN_PROJECT}/.mcp-broken.json"),
            content: FileContent::Bytes(b"{ not valid json".to_vec()),
        },
        // Broken TOML
        SourceFile {
            place: PlaceId::CodexProjectConfig,
            relative_path: String::new(),
            path: format!("{OPEN_PROJECT}/.codex/config.toml"),
            content: FileContent::Bytes(b"[mcp_servers.broken\ncommand = \"node\"\n".to_vec()),
        },
        // Invalid UTF-8
        SourceFile {
            place: PlaceId::ClaudeUserCommands,
            relative_path: String::from("bad-utf8.md"),
            path: String::from("/home/example/.claude/commands/bad-utf8.md"),
            content: FileContent::Bytes(vec![0xff, 0xfe, 0x00]),
        },
        // Broken YAML frontmatter
        SourceFile {
            place: PlaceId::ClaudeProjectAgents,
            relative_path: String::from("bad-fm.md"),
            path: format!("{OPEN_PROJECT}/.claude/agents/bad-fm.md"),
            content: FileContent::Bytes(b"---\nname: unclosed\n".to_vec()),
        },
        // Empty Markdown file
        SourceFile {
            place: PlaceId::CodexProjectPrompts,
            relative_path: String::from("empty.md"),
            path: format!("{OPEN_PROJECT}/.codex/prompts/empty.md"),
            content: FileContent::Bytes(b"   \n\t\n".to_vec()),
        },
        // Unsafe relative path traversal
        SourceFile {
            place: PlaceId::ClaudeUserCommands,
            relative_path: String::from("../escape.md"),
            path: String::from("/home/example/.claude/commands/../escape.md"),
            content: FileContent::Bytes(b"Do something.\n".to_vec()),
        },
        // File reported TooLarge by host
        SourceFile {
            place: PlaceId::CodexProjectAgents,
            relative_path: String::from("huge-host.toml"),
            path: format!("{OPEN_PROJECT}/.codex/agents/huge-host.toml"),
            content: FileContent::TooLarge { bytes: MAX_DEFINITION_BYTES + 128 },
        },
        // Raw bytes exceeding MAX_DEFINITION_BYTES checked inside pure scanner
        SourceFile {
            place: PlaceId::ClaudeProjectCommands,
            relative_path: String::from("huge-bytes.md"),
            path: format!("{OPEN_PROJECT}/.claude/commands/huge-bytes.md"),
            content: FileContent::Bytes(vec![b'a'; MAX_DEFINITION_BYTES + 1]),
        },
        // Codex agent missing developer_instructions
        SourceFile {
            place: PlaceId::CodexProjectAgents,
            relative_path: String::from("no-instructions.toml"),
            path: format!("{OPEN_PROJECT}/.codex/agents/no-instructions.toml"),
            content: FileContent::Bytes(b"name = \"blank_agent\"\ndescription = \"No body\"\n".to_vec()),
        },
        // Server edge cases inside a single valid JSON file: missing endpoint, ambiguous endpoint, invalid field, ws:// url
        SourceFile {
            place: PlaceId::ClaudeProjectMcp,
            relative_path: String::new(),
            path: format!("{OPEN_PROJECT}/.mcp-edge.json"),
            content: FileContent::Bytes(
                br#"{
                  "mcpServers": {
                    "missing": { "env": { "A": "1" } },
                    "ambiguous": { "command": "node", "url": "https://example.invalid/mcp" },
                    "bad-args": { "command": "node", "args": "not-an-array" },
                    "ws-url": { "url": "wss://user:CANARY_WS_PASS@ws.example.invalid/mcp" },
                    "still-good": { "command": "node", "args": ["ok.js"], "futureFlag": 42 }
                  }
                }"#
                .to_vec(),
            ),
        },
    ]);

    let report = scan(&input);

    // Every original valid entry + `still-good` remained importable.
    expect_importable(find_entry(
        &report,
        ForeignTool::ClaudeCode,
        ForeignScope::Project,
        ForeignKind::McpServer,
        "still-good",
    ));
    expect_importable(find_entry(
        &report,
        ForeignTool::ClaudeCode,
        ForeignScope::User,
        ForeignKind::McpServer,
        "github",
    ));
    expect_importable(find_entry(
        &report,
        ForeignTool::Codex,
        ForeignScope::User,
        ForeignKind::McpServer,
        "openai_docs",
    ));

    // Check every typed UnimportableReason variant (not free-form text).
    let reason_of = |tool, scope, kind, name| match &find_entry(&report, tool, scope, kind, name).outcome {
        EntryOutcome::Unimportable(reason) => reason.clone(),
        EntryOutcome::Importable(_) => panic!("expected {name} to be unimportable"),
    };
    assert_eq!(
        reason_of(ForeignTool::ClaudeCode, ForeignScope::User, ForeignKind::McpServer, "legacy-ws"),
        UnimportableReason::UnsupportedTransport { transport: String::from("websocket") }
    );
    let disabled_local =
        find_entry(&report, ForeignTool::Codex, ForeignScope::User, ForeignKind::McpServer, "disabled_local");
    assert!(expect_importable(disabled_local).disabled_in_source);
    assert_eq!(
        reason_of(ForeignTool::Codex, ForeignScope::User, ForeignKind::McpServer, "bad_transport"),
        UnimportableReason::UnsupportedTransport { transport: String::from("grpc") }
    );
    assert_eq!(
        reason_of(ForeignTool::Codex, ForeignScope::User, ForeignKind::Agent, "missing_role"),
        UnimportableReason::MissingReferencedFile { path: String::from("agents/does_not_exist.toml") }
    );
    assert_eq!(
        reason_of(ForeignTool::ClaudeCode, ForeignScope::Project, ForeignKind::McpServer, ".mcp.json"),
        UnimportableReason::InvalidJson
    );
    assert_eq!(
        reason_of(ForeignTool::Codex, ForeignScope::Project, ForeignKind::McpServer, ".codex/config.toml"),
        UnimportableReason::InvalidToml
    );
    assert_eq!(
        reason_of(ForeignTool::ClaudeCode, ForeignScope::User, ForeignKind::Command, "bad-utf8"),
        UnimportableReason::InvalidUtf8
    );
    assert_eq!(
        reason_of(ForeignTool::ClaudeCode, ForeignScope::Project, ForeignKind::Agent, "bad-fm"),
        UnimportableReason::InvalidFrontmatter
    );
    assert_eq!(
        reason_of(ForeignTool::Codex, ForeignScope::Project, ForeignKind::Command, "empty"),
        UnimportableReason::EmptyDefinition
    );
    assert_eq!(
        reason_of(ForeignTool::ClaudeCode, ForeignScope::User, ForeignKind::Command, "../escape"),
        UnimportableReason::InvalidPath
    );
    assert_eq!(
        reason_of(ForeignTool::Codex, ForeignScope::Project, ForeignKind::Agent, "huge-host"),
        UnimportableReason::FileTooLarge { bytes: MAX_DEFINITION_BYTES + 128, limit: MAX_DEFINITION_BYTES }
    );
    assert_eq!(
        reason_of(ForeignTool::ClaudeCode, ForeignScope::Project, ForeignKind::Command, "huge-bytes"),
        UnimportableReason::FileTooLarge { bytes: MAX_DEFINITION_BYTES + 1, limit: MAX_DEFINITION_BYTES }
    );
    assert_eq!(
        reason_of(ForeignTool::Codex, ForeignScope::Project, ForeignKind::Agent, "blank_agent"),
        UnimportableReason::MissingInstructions
    );
    assert_eq!(
        reason_of(ForeignTool::ClaudeCode, ForeignScope::Project, ForeignKind::McpServer, "missing"),
        UnimportableReason::MissingEndpoint
    );
    assert_eq!(
        reason_of(ForeignTool::ClaudeCode, ForeignScope::Project, ForeignKind::McpServer, "ambiguous"),
        UnimportableReason::AmbiguousEndpoint
    );
    assert_eq!(
        reason_of(ForeignTool::ClaudeCode, ForeignScope::Project, ForeignKind::McpServer, "bad-args"),
        UnimportableReason::InvalidField { field: "args" }
    );
    // `wss://user:CANARY_WS_PASS@...` reports only the scheme `"wss"`, never the credential in the URL!
    assert_eq!(
        reason_of(ForeignTool::ClaudeCode, ForeignScope::Project, ForeignKind::McpServer, "ws-url"),
        UnimportableReason::UnsupportedTransport { transport: String::from("wss") }
    );
    assert_eq!(check_debug_for_secrets(&format!("{report:?}"), &["CANARY_WS_PASS"]), Ok(()));
}

#[test]
fn same_name_twice_across_sources_scopes_or_existing_is_told_not_decided() {
    let mut input = fixture_scan_input();
    let existing_events_pkg = PackageId::new("local:already-installed-events").unwrap();
    input.existing.push(ExistingEntry {
        kind: ForeignKind::McpServer,
        name: String::from("events"),
        scope: ForeignScope::User,
        package_id: Some(existing_events_pkg.clone()),
        fingerprint: None,
    });
    // Also add a project-scoped Claude agent with the same name `code-reviewer` as the user one.
    input.files.push(SourceFile {
        place: PlaceId::ClaudeProjectAgents,
        relative_path: String::from("code-reviewer.md"),
        path: format!("{OPEN_PROJECT}/.claude/agents/code-reviewer.md"),
        content: FileContent::Bytes(b"---\nname: code-reviewer\n---\nProject reviewer.\n".to_vec()),
    });

    let report = scan(&input);

    // 1. `github` appears THREE times: Claude User, Claude Project, Codex User — NONE dropped!
    let githubs: Vec<&ForeignEntry> =
        report.entries.iter().filter(|e| e.kind == ForeignKind::McpServer && e.name == "github").collect();
    assert_eq!(githubs.len(), 3);

    let claude_user_gh =
        find_entry(&report, ForeignTool::ClaudeCode, ForeignScope::User, ForeignKind::McpServer, "github");
    assert!(
        claude_user_gh
            .conflicts
            .iter()
            .any(|c| matches!(c, NameConflict::OtherSource { tool: ForeignTool::Codex, .. }))
    );
    assert!(
        claude_user_gh
            .conflicts
            .iter()
            .any(|c| matches!(c, NameConflict::UserAndProject { scope: ForeignScope::Project, .. }))
    );

    let claude_proj_gh =
        find_entry(&report, ForeignTool::ClaudeCode, ForeignScope::Project, ForeignKind::McpServer, "github");
    assert_eq!(
        claude_proj_gh
            .conflicts
            .iter()
            .filter(|c| matches!(c, NameConflict::UserAndProject { scope: ForeignScope::User, .. }))
            .count(),
        2
    );

    // 2. `code-reviewer` agent appears in both User and Project — BOTH kept and told!
    let user_rev =
        find_entry(&report, ForeignTool::ClaudeCode, ForeignScope::User, ForeignKind::Agent, "code-reviewer");
    let proj_rev =
        find_entry(&report, ForeignTool::ClaudeCode, ForeignScope::Project, ForeignKind::Agent, "code-reviewer");
    assert!(
        user_rev
            .conflicts
            .iter()
            .any(|c| matches!(c, NameConflict::UserAndProject { scope: ForeignScope::Project, .. }))
    );
    assert!(
        proj_rev.conflicts.iter().any(|c| matches!(c, NameConflict::UserAndProject { scope: ForeignScope::User, .. }))
    );

    // 3. `events` collides with an unrelated already-installed CodePuppy MCP server — kept and told!
    let events = find_entry(&report, ForeignTool::ClaudeCode, ForeignScope::Project, ForeignKind::McpServer, "events");
    expect_importable(events);
    assert!(events.conflicts.contains(&NameConflict::AlreadyInstalled {
        scope: ForeignScope::User,
        package_id: Some(existing_events_pkg),
    }));

    // 4. Codex prompt `review` collides with built-in command `review` — kept and told!
    let review = find_entry(&report, ForeignTool::Codex, ForeignScope::User, ForeignKind::Command, "review");
    expect_importable(review);
    assert!(review.conflicts.contains(&NameConflict::BuiltinCommand));
}

#[test]
fn secret_value_and_containers_implement_neither_serialize_nor_display() {
    use std::marker::PhantomData;

    trait NotSerialize {
        fn is_serialize(&self) -> bool {
            false
        }
    }
    impl<T: ?Sized> NotSerialize for &T {}

    trait NotDisplay {
        fn is_display(&self) -> bool {
            false
        }
    }
    impl<T: ?Sized> NotDisplay for &T {}

    struct Probe<T>(PhantomData<T>);
    impl<T: serde::Serialize> Probe<T> {
        fn is_serialize(&self) -> bool {
            true
        }
    }
    impl<T: std::fmt::Display> Probe<T> {
        fn is_display(&self) -> bool {
            true
        }
    }

    // Positive counterexamples: ordinary strings and `Redacted<String>` DO implement Serialize / Display.
    assert!(Probe::<String>(PhantomData).is_serialize());
    assert!(Probe::<String>(PhantomData).is_display());
    assert!(Probe::<Redacted<String>>(PhantomData).is_serialize());
    assert!(Probe::<Redacted<String>>(PhantomData).is_display());

    // `SecretValue` and every carrier holding it cannot be serialized into a plain document or Display-printed.
    assert!(!(&Probe::<SecretValue>(PhantomData)).is_serialize());
    assert!(!(&Probe::<SecretValue>(PhantomData)).is_display());
    assert!(!(&Probe::<ExtractedSecret>(PhantomData)).is_serialize());
    assert!(!(&Probe::<ImportableItem>(PhantomData)).is_serialize());
    assert!(!(&Probe::<ForeignEntry>(PhantomData)).is_serialize());
    assert!(!(&Probe::<ScanReport>(PhantomData)).is_serialize());
}

// ── AC 6: Stable identity and change recognition ─────────────────────────────────────────

#[test]
fn reading_the_same_setup_twice_gives_identical_identity_and_recognizes_changes() {
    let first_input = fixture_scan_input();
    let first = scan(&first_input);

    // Reverse file order to prove scan output and identities do not depend on directory read order.
    let mut reversed_input = fixture_scan_input();
    reversed_input.files.reverse();
    let second = scan(&reversed_input);
    assert_eq!(first, second);

    // Feed all importable entries from the first scan back as already imported (`existing`).
    let imported_records: Vec<ExistingEntry> = first
        .entries
        .iter()
        .filter_map(|e| {
            let EntryOutcome::Importable(item) = &e.outcome else { return None };
            Some(ExistingEntry {
                kind: e.kind,
                name: e.name.clone(),
                scope: e.scope,
                package_id: e.identity.package_id(),
                fingerprint: Some(item.content_fingerprint),
            })
        })
        .collect();

    let mut rerun_input = fixture_scan_input();
    rerun_input.existing = imported_records.clone();
    let rerun = scan(&rerun_input);
    for entry in &rerun.entries {
        if matches!(entry.outcome, EntryOutcome::Importable(_)) {
            assert_eq!(entry.existing, ExistingMatch::Unchanged, "{} should be Unchanged", entry.name);
            // Same identity must NOT be reported as an unrelated AlreadyInstalled clash with itself.
            assert!(
                !entry.conflicts.iter().any(|c| matches!(
                    c,
                    NameConflict::AlreadyInstalled { package_id: Some(id), .. }
                    if id.as_str() == entry.identity.package_id_str()
                )),
                "{} reported self as conflict",
                entry.name
            );
        }
    }

    // Now mutate THREE things:
    // (a) Rotate ONLY the secret value inside `~/.claude.json` (`github` env token) — definition JSON stays identical!
    // (b) Edit command body in `release/deploy.md`.
    // (c) Edit `args` in Codex `github` server.
    let mut modified_input = fixture_scan_input();
    modified_input.existing = imported_records;
    for file in &mut modified_input.files {
        if file.place == PlaceId::ClaudeUserConfig {
            let text = std::str::from_utf8(CLAUDE_USER_JSON)
                .unwrap()
                .replace("CANARY_CLAUDE_ENV_LITERAL_001", "CANARY_ROTATED_ENV_SECRET_999");
            file.content = FileContent::Bytes(text.into_bytes());
        } else if file.place == PlaceId::ClaudeProjectCommands {
            let mut bytes = CLAUDE_COMMAND_DEPLOY_MD.to_vec();
            bytes.extend_from_slice(b"\nAlso verify checksums.\n");
            file.content = FileContent::Bytes(bytes);
        } else if file.place == PlaceId::CodexUserConfig {
            let text = std::str::from_utf8(CODEX_CONFIG_TOML)
                .unwrap()
                .replace("@example/github-mcp@1.2.0", "@example/github-mcp@1.3.0");
            file.content = FileContent::Bytes(text.into_bytes());
        }
    }

    let modified = scan(&modified_input);

    // All three modified entries keep the EXACT SAME identity & package_id, and report `Changed`!
    for (tool, scope, kind, name) in [
        (ForeignTool::ClaudeCode, ForeignScope::User, ForeignKind::McpServer, "github"),
        (ForeignTool::ClaudeCode, ForeignScope::Project, ForeignKind::Command, "release/deploy"),
        (ForeignTool::Codex, ForeignScope::User, ForeignKind::McpServer, "github"),
    ] {
        let before = find_entry(&first, tool, scope, kind, name);
        let after = find_entry(&modified, tool, scope, kind, name);
        assert_eq!(after.identity, before.identity, "{name} must keep its identity across edits");
        assert_eq!(after.identity.package_id(), before.identity.package_id());
        let before_fp = expect_importable(before).content_fingerprint;
        let after_fp = expect_importable(after).content_fingerprint;
        assert_ne!(after_fp, before_fp, "{name} content_fingerprint must detect change");
        assert_eq!(after.existing, ExistingMatch::Changed { previous: before_fp }, "{name}");
    }

    // Unmodified entries remain `Unchanged`!
    let untouched =
        find_entry(&modified, ForeignTool::Codex, ForeignScope::User, ForeignKind::McpServer, "openai_docs");
    assert_eq!(untouched.existing, ExistingMatch::Unchanged);
}

// ── AC 7: Counterexamples — secret leaks and dropped entries MUST turn red ───────────────

#[test]
fn counterexample_a_leaked_key_in_debug_or_document_turns_red() {
    let report = scan(&fixture_scan_input());
    assert_eq!(assert_no_secret_leak(&report, ALL_CANARIES), Ok(()));

    // Counterexample 1: a key leaking into `plugin.definition` turns red (both document check and overall check).
    let mut leaked_def = report.clone();
    let target = leaked_def
        .entries
        .iter_mut()
        .find(|e| e.tool == ForeignTool::ClaudeCode && e.scope == ForeignScope::User && e.name == "github")
        .unwrap();
    if let EntryOutcome::Importable(item) = &mut target.outcome {
        item.plugin.definition["entries"][0]["environment"]["LEAKED"] = json!(["CANARY_CLAUDE_ENV_LITERAL_001"]);
    }
    assert_eq!(
        check_definitions_for_secrets(&leaked_def, ALL_CANARIES),
        Err(SecretLeak::Definition {
            entry: String::from("github"),
            canary: String::from("CANARY_CLAUDE_ENV_LITERAL_001"),
        })
    );
    assert!(assert_no_secret_leak(&leaked_def, ALL_CANARIES).is_err());

    // Counterexample 2: a key leaking into a materialized file (`mcp.json`) turns red.
    let mut leaked_file = report.clone();
    let target =
        leaked_file.entries.iter_mut().find(|e| e.tool == ForeignTool::Codex && e.name == "openai_docs").unwrap();
    if let EntryOutcome::Importable(item) = &mut target.outcome {
        item.plugin.files.get_mut("mcp.json").unwrap().extend_from_slice(b"CANARY_CODEX_HEADER_SECRET_009");
    }
    assert_eq!(
        check_files_for_secrets(&leaked_file, ALL_CANARIES),
        Err(SecretLeak::File {
            entry: String::from("openai_docs"),
            file: String::from("mcp.json"),
            canary: String::from("CANARY_CODEX_HEADER_SECRET_009"),
        })
    );
    assert!(assert_no_secret_leak(&leaked_file, ALL_CANARIES).is_err());

    // Counterexample 3: a key leaking into `Debug` output turns red.
    #[derive(Debug)]
    struct UnredactedSecret {
        #[allow(dead_code)]
        raw: &'static str,
    }
    let bad_debug = format!("{:?}", UnredactedSecret { raw: "CANARY_CLAUDE_OAUTH_SECRET_004" });
    assert_eq!(
        check_debug_for_secrets(&bad_debug, ALL_CANARIES),
        Err(SecretLeak::Debug { canary: String::from("CANARY_CLAUDE_OAUTH_SECRET_004") })
    );
}

#[test]
fn inline_shell_args_and_agent_frontmatter_mcp_servers_never_leak_secrets() {
    let input = ScanInput {
        open_project: Some(OPEN_PROJECT.to_owned()),
        files: vec![
            SourceFile {
                place: PlaceId::ClaudeUserConfig,
                relative_path: String::new(),
                path: String::from("/home/example/.claude.json"),
                content: FileContent::Bytes(
                    br#"{
                      "mcpServers": {
                        "shell-wrapped": {
                          "command": "sh",
                          "args": ["-c", "SERVICE_TOKEN=CANARY_SHELL_ENV_111 npx tool --api-key CANARY_SHELL_FLAG_222"]
                        },
                        "bearer-arg": {
                          "command": "node",
                          "args": ["srv.js", "--custom", "Bearer CANARY_STANDALONE_BEARER_333"]
                        }
                      }
                    }"#
                    .to_vec(),
                ),
            },
            SourceFile {
                place: PlaceId::ClaudeUserAgents,
                relative_path: String::from("with-mcp.md"),
                path: String::from("/home/example/.claude/agents/with-mcp.md"),
                content: FileContent::Bytes(
                    b"---\nname: with-mcp\ndescription: Agent with inline MCP\nmcpServers:\n  - secret_srv:\n      command: node\n      env:\n        API_KEY: CANARY_AGENT_INLINE_MCP_444\n---\nHelp carefully.\n"
                        .to_vec(),
                ),
            },
            SourceFile {
                place: PlaceId::CodexUserConfig,
                relative_path: String::new(),
                path: String::from("/home/example/.codex/config.toml"),
                content: FileContent::Bytes(
                    b"[mcp_servers.\"my.dotted.srv\"]\ncommand = \"node\"\nargs = [\"srv.js\"]\nenv.CUSTOM_SECRET = \"CANARY_DOTTED_TOML_555\"\n"
                        .to_vec(),
                ),
            },
        ],
        existing: Vec::new(),
    };
    let canaries = [
        "CANARY_SHELL_ENV_111",
        "CANARY_SHELL_FLAG_222",
        "CANARY_STANDALONE_BEARER_333",
        "CANARY_AGENT_INLINE_MCP_444",
        "CANARY_DOTTED_TOML_555",
    ];
    let report = scan(&input);
    assert_eq!(assert_no_secret_leak(&report, &canaries), Ok(()));
    assert_eq!(report.entries.len(), 4);
    for entry in &report.entries {
        let item = expect_importable(entry);
        admit_plugin(&item.plugin, InstallScope::Global);
    }
    let shell_srv = expect_importable(find_entry(
        &report,
        ForeignTool::ClaudeCode,
        ForeignScope::User,
        ForeignKind::McpServer,
        "shell-wrapped",
    ));
    let vals: BTreeSet<&str> = shell_srv.secrets.iter().map(|s| s.value.expose_secret()).collect();
    assert!(vals.contains("CANARY_SHELL_ENV_111"));
    assert!(vals.contains("CANARY_SHELL_FLAG_222"));

    let dotted = expect_importable(find_entry(
        &report,
        ForeignTool::Codex,
        ForeignScope::User,
        ForeignKind::McpServer,
        "my.dotted.srv",
    ));
    assert_eq!(dotted.secrets.len(), 1);
    assert_eq!(dotted.secrets[0].value.expose_secret(), "CANARY_DOTTED_TOML_555");
}

#[test]
fn counterexample_a_dropped_entry_turns_red() {
    let report = scan(&fixture_scan_input());
    let expected: &[(ForeignTool, ForeignScope, ForeignKind, &str)] = &[
        (ForeignTool::ClaudeCode, ForeignScope::User, ForeignKind::McpServer, "github"),
        (ForeignTool::ClaudeCode, ForeignScope::User, ForeignKind::McpServer, "docs-remote"),
        (ForeignTool::ClaudeCode, ForeignScope::User, ForeignKind::McpServer, "legacy-ws"),
        (ForeignTool::ClaudeCode, ForeignScope::Project, ForeignKind::McpServer, "local-db"),
        (ForeignTool::ClaudeCode, ForeignScope::Project, ForeignKind::McpServer, "github"),
        (ForeignTool::ClaudeCode, ForeignScope::Project, ForeignKind::McpServer, "events"),
        (ForeignTool::ClaudeCode, ForeignScope::User, ForeignKind::Agent, "code-reviewer"),
        (ForeignTool::ClaudeCode, ForeignScope::Project, ForeignKind::Command, "release/deploy"),
        (ForeignTool::Codex, ForeignScope::User, ForeignKind::McpServer, "github"),
        (ForeignTool::Codex, ForeignScope::User, ForeignKind::McpServer, "openai_docs"),
        (ForeignTool::Codex, ForeignScope::User, ForeignKind::McpServer, "disabled_local"),
        (ForeignTool::Codex, ForeignScope::User, ForeignKind::McpServer, "bad_transport"),
        (ForeignTool::Codex, ForeignScope::User, ForeignKind::Agent, "security_auditor"),
        (ForeignTool::Codex, ForeignScope::User, ForeignKind::Agent, "inline_triage"),
        (ForeignTool::Codex, ForeignScope::User, ForeignKind::Agent, "missing_role"),
        (ForeignTool::Codex, ForeignScope::User, ForeignKind::Command, "review"),
    ];
    assert_eq!(report.entries.len(), expected.len());
    assert_eq!(assert_no_dropped_entries(&report, expected), Ok(()));

    // Counterexamples: dropping any entry — disabled, unsupported transport, missing ref, or a duplicate name — turns red.
    for &(tool, scope, kind, name) in &[
        (ForeignTool::Codex, ForeignScope::User, ForeignKind::McpServer, "disabled_local"),
        (ForeignTool::ClaudeCode, ForeignScope::User, ForeignKind::McpServer, "legacy-ws"),
        (ForeignTool::Codex, ForeignScope::User, ForeignKind::Agent, "missing_role"),
        (ForeignTool::ClaudeCode, ForeignScope::Project, ForeignKind::McpServer, "github"),
    ] {
        let mut dropped = report.clone();
        dropped.entries.retain(|e| !(e.tool == tool && e.scope == scope && e.kind == kind && e.name == name));
        assert_eq!(
            assert_no_dropped_entries(&dropped, expected),
            Err(DroppedEntry { tool, scope, kind, name: name.to_owned() })
        );
    }
}

// ── Parity: same server, agent and command by path and by import ─────────────────────────

#[derive(Debug, PartialEq, Eq)]
enum ParityMismatch {
    Definition { label: String, field: &'static str },
    Files { label: String },
    Secrets { label: String },
}

fn check_same_package_and_keys(
    label: &str,
    by_path: &crate::conversion::local::ConvertedLocal,
    by_import: &ImportableItem,
) -> Result<(), ParityMismatch> {
    for field in [
        "schema",
        "ownership",
        "requires",
        "risk",
        "provider",
        "materialization",
        "tree",
        "treeDigest",
        "entries",
        "secrets",
        "options",
        "defaults",
        "diagnostics",
    ] {
        if canonical_json(&by_path.plugin.definition[field]) != canonical_json(&by_import.plugin.definition[field]) {
            return Err(ParityMismatch::Definition { label: label.to_owned(), field });
        }
    }
    if by_path.plugin.files != by_import.plugin.files {
        return Err(ParityMismatch::Files { label: label.to_owned() });
    }
    if by_path.secrets != by_import.secrets {
        return Err(ParityMismatch::Secrets { label: label.to_owned() });
    }
    Ok(())
}

#[test]
fn same_server_agent_and_command_by_path_and_by_import_give_same_package_and_keys() {
    use crate::conversion::local::{CommandSyntax, LocalFile, convert_with_secrets};

    let report = scan(&fixture_scan_input());

    // 1. Claude stdio MCP server (`github` from `~/.claude.json`, with env literal, env ref, env fallback).
    let claude_root: Value = serde_json::from_slice(CLAUDE_USER_JSON).unwrap();
    let single_gh = json!({ "mcpServers": { "github": claude_root["mcpServers"]["github"] } });
    let gh_by_path = convert_with_secrets("/home/example/.claude.json", LocalFile::Servers(single_gh)).unwrap();
    let gh_by_import = expect_importable(find_entry(
        &report,
        ForeignTool::ClaudeCode,
        ForeignScope::User,
        ForeignKind::McpServer,
        "github",
    ));
    assert_eq!(check_same_package_and_keys("claude-server:github", &gh_by_path, gh_by_import), Ok(()));

    // 2. Claude remote HTTP + OAuth server (`docs-remote` from `~/.claude.json`).
    let single_docs = json!({ "mcpServers": { "docs-remote": claude_root["mcpServers"]["docs-remote"] } });
    let docs_by_path = convert_with_secrets("/home/example/.claude.json", LocalFile::Servers(single_docs)).unwrap();
    let docs_by_import = expect_importable(find_entry(
        &report,
        ForeignTool::ClaudeCode,
        ForeignScope::User,
        ForeignKind::McpServer,
        "docs-remote",
    ));
    assert_eq!(check_same_package_and_keys("claude-server:docs-remote", &docs_by_path, docs_by_import), Ok(()));

    // 3. Codex remote MCP server (`openai_docs` from `~/.codex/config.toml`, written as the JSON document).
    let codex_table: toml::Table = toml::from_str(std::str::from_utf8(CODEX_CONFIG_TOML).unwrap()).unwrap();
    let codex_docs_json = toml_to_json(&codex_table["mcp_servers"]["openai_docs"]);
    let single_codex = json!({ "mcp_servers": { "openai_docs": codex_docs_json } });
    let codex_by_path =
        convert_with_secrets("/home/example/.codex/config.toml", LocalFile::Servers(single_codex)).unwrap();
    let codex_by_import = expect_importable(find_entry(
        &report,
        ForeignTool::Codex,
        ForeignScope::User,
        ForeignKind::McpServer,
        "openai_docs",
    ));
    assert_eq!(check_same_package_and_keys("codex-server:openai_docs", &codex_by_path, codex_by_import), Ok(()));

    // 4. Claude agent (`code-reviewer.md`).
    let agent_by_path = convert_with_secrets(
        "/home/example/.claude/agents/code-reviewer.md",
        LocalFile::Agent(CLAUDE_AGENT_REVIEWER_MD.to_vec()),
    )
    .unwrap();
    let agent_by_import = expect_importable(find_entry(
        &report,
        ForeignTool::ClaudeCode,
        ForeignScope::User,
        ForeignKind::Agent,
        "code-reviewer",
    ));
    assert_eq!(check_same_package_and_keys("claude-agent:code-reviewer", &agent_by_path, agent_by_import), Ok(()));
    assert_eq!(agent_by_path.plugin.definition["name"], agent_by_import.plugin.definition["name"]);

    // 5. Claude nested command (`release/deploy.md`) and Codex prompt (`review.md`).
    let cmd_by_path = convert_with_secrets(
        &format!("{OPEN_PROJECT}/.claude/commands/release/deploy.md"),
        LocalFile::Command {
            content: CLAUDE_COMMAND_DEPLOY_MD.to_vec(),
            syntax: CommandSyntax::Claude,
            relative_path: Some(String::from("release/deploy.md")),
        },
    )
    .unwrap();
    let cmd_by_import = expect_importable(find_entry(
        &report,
        ForeignTool::ClaudeCode,
        ForeignScope::Project,
        ForeignKind::Command,
        "release/deploy",
    ));
    assert_eq!(check_same_package_and_keys("claude-command:release/deploy", &cmd_by_path, cmd_by_import), Ok(()));
    assert_eq!(cmd_by_path.plugin.definition["name"], cmd_by_import.plugin.definition["name"]);

    let prompt_by_path = convert_with_secrets(
        "/home/example/.codex/prompts/review.md",
        LocalFile::Command {
            content: CODEX_PROMPT_REVIEW_MD.to_vec(),
            syntax: CommandSyntax::Codex,
            relative_path: None,
        },
    )
    .unwrap();
    let prompt_by_import =
        expect_importable(find_entry(&report, ForeignTool::Codex, ForeignScope::User, ForeignKind::Command, "review"));
    assert_eq!(check_same_package_and_keys("codex-command:review", &prompt_by_path, prompt_by_import), Ok(()));
    assert_eq!(prompt_by_path.plugin.definition["name"], prompt_by_import.plugin.definition["name"]);

    // Counterexamples: mutating either path's package definition, files, or keys turns red immediately.
    let mut diverged_entry = gh_by_import.clone();
    diverged_entry.plugin.definition["entries"][0]["transport"] = json!("http");
    assert_eq!(
        check_same_package_and_keys("claude-server:github", &gh_by_path, &diverged_entry),
        Err(ParityMismatch::Definition { label: String::from("claude-server:github"), field: "entries" })
    );

    let mut diverged_keys = gh_by_import.clone();
    diverged_keys.secrets.pop();
    assert_eq!(
        check_same_package_and_keys("claude-server:github", &gh_by_path, &diverged_keys),
        Err(ParityMismatch::Secrets { label: String::from("claude-server:github") })
    );

    let mut diverged_file = cmd_by_import.clone();
    diverged_file.plugin.files.get_mut("commands/release/deploy.md").unwrap().push(b' ');
    assert_eq!(
        check_same_package_and_keys("claude-command:release/deploy", &cmd_by_path, &diverged_file),
        Err(ParityMismatch::Files { label: String::from("claude-command:release/deploy") })
    );
}

// ── Audit regressions #1–#10 ─────────────────────────────────────────────────────────────

#[test]
fn audit_leaks_1_to_4_canary_in_every_source_position_never_leaks() {
    let canaries = [
        ("1-url-pass", "CANARY_1_URL_PASS"),
        ("1-url-query", "CANARY_1_URL_QUERY"),
        ("1-oauth-secret", "CANARY_1_OAUTH_SECRET"),
        ("1-oauth-resource-pass", "CANARY_1_OAUTH_RES_PASS"),
        ("2-remote-env", "CANARY_2_REMOTE_ENV"),
        ("2-unused-http-hdr", "CANARY_2_UNUSED_HTTP_HDR"),
        ("2-stdio-hdr", "CANARY_2_STDIO_HDR"),
        ("2-unknown-field", "CANARY_2_UNKNOWN_FIELD"),
        ("3-api-keys", "0123456789abcdef0123456789abcdef"),
        ("3-key-2", "canary_3_key_two_plain"),
        ("3-secret-base", "canary_3_secret_base_plain"),
        ("4-dollar-pw", "Tr0ub4dor$Horse"),
        ("4-angle-pw", "p@ss<tag>123"),
        ("4-brace-pw", "sec{ret}99"),
        ("4-prefix-leak", "Tr0ub4dor"),
        ("arg-token", "CANARY_ARG_TOK_X"),
        ("agent-mcp", "CANARY_AGENT_INLINE_MCP_X"),
        ("agent-hook", "CANARY_AGENT_HOOK_X"),
    ];
    let claude_json = br#"{
      "mcpServers": {
        "remote-url-only": {
          "type": "http",
          "url": "https://user:CANARY_1_URL_PASS@mcp.example.invalid/mcp?apiKey=CANARY_1_URL_QUERY",
          "env": { "API_KEY": "CANARY_2_REMOTE_ENV" },
          "extraSecret": "CANARY_2_UNKNOWN_FIELD"
        },
        "remote-both-hdrs": {
          "type": "http",
          "url": "https://auth.example.invalid/mcp",
          "headers": { "X-Plain": "ok" },
          "http_headers": { "Authorization": "Bearer CANARY_2_UNUSED_HTTP_HDR" },
          "oauth": {
            "clientId": "cid",
            "clientSecret": "CANARY_1_OAUTH_SECRET",
            "resource": "https://u:CANARY_1_OAUTH_RES_PASS@res.example.invalid/mcp"
          }
        },
        "stdio-all": {
          "type": "stdio",
          "command": "node",
          "args": ["srv.js", "--token", "CANARY_ARG_TOK_X"],
          "headers": { "Authorization": "Bearer CANARY_2_STDIO_HDR" },
          "env": {
            "API_KEYS": "0123456789abcdef0123456789abcdef",
            "OPENAI_API_KEY_2": "canary_3_key_two_plain",
            "SECRET_KEY_BASE": "canary_3_secret_base_plain",
            "DB_PASSWORD": "Tr0ub4dor$Horse",
            "ALT_SECRET": "p@ss<tag>123",
            "BRACE_TOKEN": "sec{ret}99"
          }
        }
      }
    }"#;
    let agent_md = b"---\nname: leaky\nhooks:\n  Stop:\n    - hooks:\n        - type: command\n          command: ./run.sh --token CANARY_AGENT_HOOK_X\nmcpServers:\n  - inline:\n      command: node\n      env:\n        API_KEY: CANARY_AGENT_INLINE_MCP_X\n---\nAgent body.\n";
    let report = scan(&ScanInput {
        open_project: None,
        files: vec![
            SourceFile {
                place: PlaceId::ClaudeUserConfig,
                relative_path: String::new(),
                path: String::from("/home/example/.claude.json"),
                content: FileContent::Bytes(claude_json.to_vec()),
            },
            SourceFile {
                place: PlaceId::ClaudeUserAgents,
                relative_path: String::from("leaky.md"),
                path: String::from("/home/example/.claude/agents/leaky.md"),
                content: FileContent::Bytes(agent_md.to_vec()),
            },
        ],
        existing: Vec::new(),
    });
    assert_eq!(report.entries.len(), 4);
    let mut failures = Vec::new();
    let debug_text = format!("{report:?}");
    for (tag, canary) in canaries {
        if debug_text.contains(canary) {
            failures.push(format!("{tag}: leaked in Debug ({canary})"));
        }
        for entry in &report.entries {
            let item = expect_importable(entry);
            if item.plugin.definition.to_string().contains(canary) {
                failures.push(format!("{tag}: leaked in definition of {} ({canary})", entry.name));
            }
            for (path, bytes) in &item.plugin.files {
                if bytes.windows(canary.len()).any(|w| w == canary.as_bytes()) {
                    failures.push(format!("{tag}: leaked in file {path} of {} ({canary})", entry.name));
                }
            }
        }
    }
    // #2: unused transport fields are reported in `unmapped_fields`.
    let remote_url = expect_importable(find_entry(
        &report,
        ForeignTool::ClaudeCode,
        ForeignScope::User,
        ForeignKind::McpServer,
        "remote-url-only",
    ));
    if !remote_url.unmapped_fields.iter().any(|u| u.field == "env") {
        failures.push(String::from("2-unmapped: remote-url-only did not report unused `env` in unmapped_fields"));
    }
    let remote_hdrs = expect_importable(find_entry(
        &report,
        ForeignTool::ClaudeCode,
        ForeignScope::User,
        ForeignKind::McpServer,
        "remote-both-hdrs",
    ));
    if !remote_hdrs.unmapped_fields.iter().any(|u| u.field == "http_headers") {
        failures
            .push(String::from("2-unmapped: remote-both-hdrs did not report unused `http_headers` in unmapped_fields"));
    }
    // #3 & #4: all parted credentials are present whole in `secrets`.
    let stdio_all = expect_importable(find_entry(
        &report,
        ForeignTool::ClaudeCode,
        ForeignScope::User,
        ForeignKind::McpServer,
        "stdio-all",
    ));
    let extracted: BTreeSet<&str> = stdio_all.secrets.iter().map(|s| s.value.expose_secret()).collect();
    for expected in [
        "0123456789abcdef0123456789abcdef",
        "canary_3_key_two_plain",
        "canary_3_secret_base_plain",
        "Tr0ub4dor$Horse",
        "p@ss<tag>123",
        "sec{ret}99",
        "CANARY_ARG_TOK_X",
    ] {
        if !extracted.contains(expected) {
            failures.push(format!("missing extracted secret in stdio-all: {expected}"));
        }
    }
    assert!(failures.is_empty(), "audit #1-#4 failures:\n{}", failures.join("\n"));
}

#[test]
fn audit_5_per_project_claude_servers_in_different_projects_have_distinct_identities() {
    let claude_json = br#"{
      "projects": {
        "/work/project-a": {
          "mcpServers": { "db": { "command": "node", "args": ["a.js"] } }
        },
        "/work/project-b": {
          "mcpServers": { "db": { "command": "node", "args": ["b.js"] } }
        }
      }
    }"#;
    let file = SourceFile {
        place: PlaceId::ClaudeUserConfig,
        relative_path: String::new(),
        path: String::from("/home/example/.claude.json"),
        content: FileContent::Bytes(claude_json.to_vec()),
    };
    let report_a = scan(&ScanInput {
        open_project: Some(String::from("/work/project-a")),
        files: vec![file.clone()],
        existing: Vec::new(),
    });
    let db_a = find_entry(&report_a, ForeignTool::ClaudeCode, ForeignScope::Project, ForeignKind::McpServer, "db");
    let item_a = expect_importable(db_a);
    let report_b = scan(&ScanInput {
        open_project: Some(String::from("/work/project-b")),
        files: vec![file],
        existing: vec![ExistingEntry {
            kind: ForeignKind::McpServer,
            name: String::from("db"),
            scope: ForeignScope::Project,
            package_id: db_a.identity.package_id(),
            fingerprint: Some(item_a.content_fingerprint),
        }],
    });
    let db_b = find_entry(&report_b, ForeignTool::ClaudeCode, ForeignScope::Project, ForeignKind::McpServer, "db");
    assert_ne!(
        db_a.identity, db_b.identity,
        "servers in /work/project-a and /work/project-b must not share one identity"
    );
    assert_eq!(db_b.existing, ExistingMatch::New, "project-b server must be New, not a changed version of project-a");
}

#[test]
fn audit_6_subfolder_agent_collides_with_root_agent_under_installed_name() {
    let report = scan(&ScanInput {
        open_project: None,
        files: vec![
            SourceFile {
                place: PlaceId::ClaudeUserAgents,
                relative_path: String::from("reviewer.md"),
                path: String::from("/home/example/.claude/agents/reviewer.md"),
                content: FileContent::Bytes(b"---\nname: reviewer\n---\nRoot reviewer.\n".to_vec()),
            },
            SourceFile {
                place: PlaceId::ClaudeUserAgents,
                relative_path: String::from("team/reviewer.md"),
                path: String::from("/home/example/.claude/agents/team/reviewer.md"),
                content: FileContent::Bytes(b"---\nname: reviewer\n---\nTeam reviewer.\n".to_vec()),
            },
        ],
        existing: Vec::new(),
    });
    assert_eq!(report.entries.len(), 2);
    for entry in &report.entries {
        let item = expect_importable(entry);
        let carried = item.plugin.definition["entries"][0]["sourceName"].as_str().unwrap();
        assert_eq!(entry.name, carried, "entry.name must match the name the converted package carries");
        assert!(
            entry.conflicts.iter().any(|c| matches!(c, NameConflict::OtherSource { .. })),
            "{} ({}) must report OtherSource conflict with the other `reviewer` agent",
            entry.name,
            entry.source_file
        );
    }
}

#[test]
fn audit_7_codex_disabled_server_is_importable_not_refused() {
    let report = scan(&fixture_scan_input());
    let disabled =
        find_entry(&report, ForeignTool::Codex, ForeignScope::User, ForeignKind::McpServer, "disabled_local");
    let disabled_item = expect_importable(disabled);
    assert!(disabled_item.disabled_in_source, "Codex server with enabled=false must be marked disabled_in_source");
    admit_plugin(&disabled_item.plugin, InstallScope::Global);
    let enabled = find_entry(&report, ForeignTool::Codex, ForeignScope::User, ForeignKind::McpServer, "github");
    assert!(!expect_importable(enabled).disabled_in_source);
}

#[test]
fn audit_8_empty_or_null_url_beside_command_imports_as_stdio() {
    use crate::conversion::local::{LocalFile, convert_with_secrets};

    for (label, doc) in [
        ("empty-url", json!({ "mcpServers": { "s": { "command": "node", "args": ["a.js"], "url": "" } } })),
        ("null-url", json!({ "mcpServers": { "s": { "command": "node", "args": ["a.js"], "url": null } } })),
    ] {
        let converted = convert_with_secrets("/home/example/.mcp.json", LocalFile::Servers(doc.clone()))
            .unwrap_or_else(|e| panic!("{label}: path import refused: {e:?}"));
        assert_eq!(converted.plugin.definition["entries"][0]["transport"], "stdio", "{label}");
        let report = scan(&ScanInput {
            open_project: None,
            files: vec![SourceFile {
                place: PlaceId::ClaudeProjectMcp,
                relative_path: String::new(),
                path: String::from("/work/app/.mcp.json"),
                content: FileContent::Bytes(doc.to_string().into_bytes()),
            }],
            existing: Vec::new(),
        });
        let entry = find_entry(&report, ForeignTool::ClaudeCode, ForeignScope::Project, ForeignKind::McpServer, "s");
        let item = expect_importable(entry);
        assert_eq!(item.plugin.definition["entries"][0]["transport"], "stdio", "{label}");
    }
}

#[test]
fn audit_9_two_fallbacks_of_one_variable_with_different_values_are_both_kept() {
    use crate::conversion::local::{LocalFile, convert_with_secrets};

    let doc = json!({
        "mcpServers": {
            "gh": {
                "command": "node",
                "args": ["gh.js"],
                "env": {
                    "READ_TOKEN": "${GH_TOKEN:-CANARY_9_AAA}",
                    "WRITE_TOKEN": "${GH_TOKEN:-CANARY_9_BBB}",
                }
            }
        }
    });
    let converted = convert_with_secrets("/home/example/.mcp.json", LocalFile::Servers(doc)).unwrap();
    let vals: BTreeSet<&str> = converted.secrets.iter().map(|s| s.value.expose_secret()).collect();
    assert_eq!(vals, BTreeSet::from(["CANARY_9_AAA", "CANARY_9_BBB"]));
    let credentials: BTreeMap<String, Redacted<String>> =
        converted.secrets.iter().map(|s| (s.need_id.clone(), s.value.to_redacted())).collect();
    let needs = converted.plugin.definition["secrets"].as_array().unwrap();
    let package = ProcessPackage {
        is_bundled: false,
        root: "/packages/gh",
        data: "/data/gh",
        executables: None,
        option_defs: None,
        options: &BTreeMap::new(),
        needs,
    };
    let around = Surroundings {
        project: OPEN_PROJECT,
        version: None,
        credentials: &credentials,
        variable: &|_| None,
        app: &AppPlaces::default(),
        mirrors: None,
    };
    let process = local_process(&converted.plugin.definition["entries"][0], package, &around).unwrap();
    assert_eq!(process.environment.get("READ_TOKEN").map(String::as_str), Some("CANARY_9_AAA"));
    assert_eq!(process.environment.get("WRITE_TOKEN").map(String::as_str), Some("CANARY_9_BBB"));
}

#[test]
fn audit_10_definition_digest_without_secrets_never_marks_rotated_key_unchanged() {
    let first = scan(&fixture_scan_input());
    let gh_first = find_entry(&first, ForeignTool::ClaudeCode, ForeignScope::User, ForeignKind::McpServer, "github");
    let def_digest = codepuppy_contracts::primitives::Sha256Digest::hash_bytes(
        canonical_json(&expect_importable(gh_first).plugin.definition).as_bytes(),
    );
    let mut rotated_input = fixture_scan_input();
    rotated_input.existing = vec![ExistingEntry {
        kind: ForeignKind::McpServer,
        name: String::from("github"),
        scope: ForeignScope::User,
        package_id: gh_first.identity.package_id(),
        fingerprint: Some(def_digest),
    }];
    for file in &mut rotated_input.files {
        if file.place == PlaceId::ClaudeUserConfig {
            let text = std::str::from_utf8(CLAUDE_USER_JSON)
                .unwrap()
                .replace("CANARY_CLAUDE_ENV_LITERAL_001", "CANARY_10_ROTATED_KEY");
            file.content = FileContent::Bytes(text.into_bytes());
        }
    }
    let rotated = scan(&rotated_input);
    let gh_after = find_entry(&rotated, ForeignTool::ClaudeCode, ForeignScope::User, ForeignKind::McpServer, "github");
    assert_eq!(
        gh_after.existing,
        ExistingMatch::Changed { previous: def_digest },
        "a definition digest that does not cover secrets must never report Unchanged"
    );
}

#[test]
fn conflicting_entries_receive_disambiguated_install_names_and_clean_plugins() {
    let mut input = fixture_scan_input();
    input.existing.push(ExistingEntry {
        kind: ForeignKind::McpServer,
        name: String::from("events"),
        scope: ForeignScope::User,
        package_id: Some(PackageId::new("local:already-events").unwrap()),
        fingerprint: None,
    });
    let report = scan(&input);

    // Built-in command `review` from Codex gets disambiguated and passes `check_names()`.
    let review = find_entry(&report, ForeignTool::Codex, ForeignScope::User, ForeignKind::Command, "review");
    assert_eq!(review.install_name, "review-codex");
    assert!(review.conflicts.contains(&NameConflict::BuiltinCommand));
    let review_install = review.plugin_for_install().unwrap().unwrap().accept().unwrap();
    assert_eq!(review_install.definition.check_names(), Ok(()));
    assert_eq!(review_install.definition.entries[0].name, "review-codex");

    // Existing manual `events` stays untouched; project `events` gets a disambiguated install name.
    let events = find_entry(&report, ForeignTool::ClaudeCode, ForeignScope::Project, ForeignKind::McpServer, "events");
    assert_eq!(events.install_name, "events-project");
    assert!(events.conflicts.iter().any(|c| matches!(c, NameConflict::AlreadyInstalled { .. })));
    let events_install = events.plugin_for_install().unwrap().unwrap().accept().unwrap();
    assert_eq!(events_install.definition.entries[0].name, "events-project");

    // Three `github` servers (Claude User, Claude Project, Codex User) all get distinct install names.
    let gh_claude_user =
        find_entry(&report, ForeignTool::ClaudeCode, ForeignScope::User, ForeignKind::McpServer, "github");
    let gh_claude_proj =
        find_entry(&report, ForeignTool::ClaudeCode, ForeignScope::Project, ForeignKind::McpServer, "github");
    let gh_codex_user = find_entry(&report, ForeignTool::Codex, ForeignScope::User, ForeignKind::McpServer, "github");
    assert_eq!(gh_claude_user.install_name, "github");
    assert_eq!(gh_claude_proj.install_name, "github-project");
    assert_eq!(gh_codex_user.install_name, "github-codex");

    // Every importable entry has a unique `(kind, install_name)` and passes `accept()` + `check_names()`.
    let mut seen_install = BTreeSet::new();
    for entry in &report.entries {
        if !matches!(entry.outcome, EntryOutcome::Importable(_)) {
            assert_eq!(entry.plugin_for_install(), Ok(None));
            continue;
        }
        assert!(
            seen_install.insert((entry.kind, entry.install_name.clone())),
            "duplicate install_name {:?} for {:?}",
            entry.install_name,
            entry.identity
        );
        let accepted = entry.plugin_for_install().unwrap().unwrap().accept().unwrap();
        assert_eq!(accepted.definition.check_names(), Ok(()));
        assert_eq!(accepted.definition.entries[0].name, entry.install_name);
    }

    // Re-scanning after installing under `install_name` (as `ExtensionsHost` reports from `packages.db`)
    // preserves each entry's `install_name` and recognizes `ExistingMatch::Unchanged`.
    let installed_records: Vec<ExistingEntry> = report
        .entries
        .iter()
        .filter_map(|e| {
            let EntryOutcome::Importable(item) = &e.outcome else { return None };
            let accepted = e.plugin_for_install().unwrap().unwrap().accept().unwrap();
            let need_digests: Vec<(&str, codepuppy_contracts::primitives::Sha256Digest)> =
                item.secrets.iter().map(|s| (s.need_id.as_str(), secret_digest(&s.value.to_redacted()))).collect();
            let filter_json = item.tool_filter.canonical_json_opt();
            let fp = crate::foreign_import::content_fingerprint_of_with_filter(
                accepted.definition.digest,
                &need_digests,
                filter_json.as_deref(),
            );
            assert_eq!(fp, item.content_fingerprint);
            Some(ExistingEntry {
                kind: e.kind,
                name: e.install_name.clone(),
                scope: e.scope,
                package_id: e.identity.package_id(),
                fingerprint: Some(fp),
            })
        })
        .chain(std::iter::once(ExistingEntry {
            kind: ForeignKind::McpServer,
            name: String::from("events"),
            scope: ForeignScope::User,
            package_id: Some(PackageId::new("local:already-events").unwrap()),
            fingerprint: None,
        }))
        .collect();
    let mut after_input = fixture_scan_input();
    after_input.existing = installed_records;
    let after = scan(&after_input);
    for entry in &after.entries {
        if matches!(entry.outcome, EntryOutcome::Importable(_)) {
            assert_eq!(entry.existing, ExistingMatch::Unchanged, "{} should be Unchanged", entry.install_name);
            assert!(!entry.can_import());
        }
    }
    assert!(after.default_selection().is_empty());
}

#[test]
fn missing_env_vars_and_selection_helpers_track_unset_variables_and_user_choices() {
    let report = scan(&fixture_scan_input());
    // Default selection includes every importable entry and excludes unimportable entries.
    let selected = report.default_selection();
    let importable_ids: BTreeSet<ForeignIdentity> = report
        .entries
        .iter()
        .filter(|e| matches!(e.outcome, EntryOutcome::Importable(_)))
        .map(|e| e.identity.clone())
        .collect();
    assert_eq!(selected, importable_ids);

    // Disabled source item starts disabled upon import; enabled ones start enabled.
    let disabled =
        find_entry(&report, ForeignTool::Codex, ForeignScope::User, ForeignKind::McpServer, "disabled_local");
    assert!(!disabled.desired_enabled());
    let enabled = find_entry(&report, ForeignTool::Codex, ForeignScope::User, ForeignKind::McpServer, "github");
    assert!(enabled.desired_enabled());

    // `missing_env_vars` reports unset variables without defaults and omits set ones or ones with defaults.
    let docs = find_entry(&report, ForeignTool::ClaudeCode, ForeignScope::User, ForeignKind::McpServer, "docs-remote");
    let docs_item = expect_importable(docs);
    assert_eq!(docs_item.missing_env_vars(|_| false), vec![String::from("DOCS_BEARER_VAR")]);
    assert!(docs_item.missing_env_vars(|name| name == "DOCS_BEARER_VAR").is_empty());

    // `reconcile_selection` keeps only still-importable entries from the previous selection.
    let mut partial = BTreeSet::new();
    partial.insert(docs.identity.clone());
    partial.insert(disabled.identity.clone());
    assert_eq!(report.reconcile_selection(&partial), partial);
}

#[test]
fn required_env_reference_alongside_defaulted_reference_stays_missing() {
    let report = scan(&ScanInput {
        open_project: Some(OPEN_PROJECT.to_owned()),
        files: vec![
            SourceFile {
                place: PlaceId::ClaudeProjectMcp,
                relative_path: String::new(),
                path: format!("{OPEN_PROJECT}/.mcp.json"),
                content: FileContent::Bytes(
                    br#"{
                        "mcpServers": {
                            "order_a": { "command": "node", "args": ["s.js"], "env": { "A": "${HOST}", "B": "${HOST:-localhost}" } },
                            "order_b": { "command": "node", "args": ["s.js"], "env": { "A": "${PORT:-8080}", "B": "${PORT}" } }
                        }
                    }"#
                    .to_vec(),
                ),
            },
            SourceFile {
                place: PlaceId::CodexUserConfig,
                relative_path: String::new(),
                path: format!("{HOME}/.codex/config.toml"),
                content: FileContent::Bytes(
                    b"[mcp_servers.fwd]\ncommand = \"node\"\nargs = [\"s.js\"]\nenv_vars = [\"SHARED_KEY\"]\n[mcp_servers.fwd.env]\nOPT = \"${SHARED_KEY:-fallback}\"\n"
                        .to_vec(),
                ),
            },
        ],
        existing: Vec::new(),
    });
    let order_a =
        find_entry(&report, ForeignTool::ClaudeCode, ForeignScope::Project, ForeignKind::McpServer, "order_a");
    let order_b =
        find_entry(&report, ForeignTool::ClaudeCode, ForeignScope::Project, ForeignKind::McpServer, "order_b");
    let fwd = find_entry(&report, ForeignTool::Codex, ForeignScope::User, ForeignKind::McpServer, "fwd");
    assert_eq!(expect_importable(order_a).missing_env_vars(|_| false), vec![String::from("HOST")]);
    assert_eq!(expect_importable(order_b).missing_env_vars(|_| false), vec![String::from("PORT")]);
    assert_eq!(expect_importable(fwd).missing_env_vars(|_| false), vec![String::from("SHARED_KEY")]);
}

#[test]
fn command_follows_renamed_agent_within_same_batch() {
    let report = scan(&ScanInput {
        open_project: Some(OPEN_PROJECT.to_owned()),
        files: vec![
            SourceFile {
                place: PlaceId::ClaudeUserAgents,
                relative_path: String::from("reviewer.md"),
                path: format!("{HOME}/.claude/agents/reviewer.md"),
                content: FileContent::Bytes(
                    b"---\nname: reviewer\ndescription: Imported reviewer\n---\nCheck carefully.\n".to_vec(),
                ),
            },
            SourceFile {
                place: PlaceId::ClaudeUserCommands,
                relative_path: String::from("audit.md"),
                path: format!("{HOME}/.claude/commands/audit.md"),
                content: FileContent::Bytes(
                    b"---\ndescription: Run audit\nagent: reviewer\n---\nAudit $ARGUMENTS\n".to_vec(),
                ),
            },
        ],
        existing: vec![ExistingEntry {
            kind: ForeignKind::Agent,
            name: String::from("reviewer"),
            scope: ForeignScope::User,
            package_id: Some(PackageId::new("acme:existing-reviewer").unwrap()),
            fingerprint: None,
        }],
    });
    let agent = find_entry(&report, ForeignTool::ClaudeCode, ForeignScope::User, ForeignKind::Agent, "reviewer");
    let cmd = find_entry(&report, ForeignTool::ClaudeCode, ForeignScope::User, ForeignKind::Command, "audit");
    assert_eq!(agent.install_name, "reviewer-claude");
    let plugin = cmd.plugin_for_install().unwrap().unwrap();
    assert_eq!(plugin.definition["entries"][0]["invocation"]["agent"], "reviewer-claude");
    let accepted = plugin.accept().unwrap();
    let fp = content_fingerprint_of(accepted.definition.digest, &[]);
    assert_eq!(expect_importable(cmd).content_fingerprint, fp);
}

#[test]
fn control_char_in_name_marks_entry_unimportable_without_hanging() {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let report = scan(&ScanInput {
            open_project: Some(OPEN_PROJECT.to_owned()),
            files: vec![SourceFile {
                place: PlaceId::ClaudeProjectMcp,
                relative_path: String::new(),
                path: format!("{OPEN_PROJECT}/.mcp.json"),
                content: FileContent::Bytes(
                    br#"{"mcpServers":{"bad\nname":{"command":"npx","args":["-y","@ex/bad"]},"good":{"command":"npx","args":["-y","@ex/good"]}}}"#
                        .to_vec(),
                ),
            }],
            existing: Vec::new(),
        });
        let _ = tx.send(report);
    });
    let report = rx
        .recv_timeout(std::time::Duration::from_millis(250))
        .expect("scan must not hang when a name contains a control character");
    let bad = find_entry(&report, ForeignTool::ClaudeCode, ForeignScope::Project, ForeignKind::McpServer, "bad\nname");
    assert_eq!(bad.outcome, EntryOutcome::Unimportable(UnimportableReason::InvalidField { field: "name" }));
    let good = find_entry(&report, ForeignTool::ClaudeCode, ForeignScope::Project, ForeignKind::McpServer, "good");
    expect_importable(good);
    assert_eq!(good.install_name, "good");
}

#[test]
fn two_codex_agent_roles_over_same_config_file_get_distinct_identities_and_names() {
    let report = scan(&ScanInput {
        open_project: Some(OPEN_PROJECT.to_owned()),
        files: vec![
            SourceFile {
                place: PlaceId::CodexUserConfig,
                relative_path: String::new(),
                path: format!("{HOME}/.codex/config.toml"),
                content: FileContent::Bytes(
                    b"[agents.alpha]\nconfig_file = \"agents/shared.toml\"\n[agents.beta]\nconfig_file = \"agents/shared.toml\"\n"
                        .to_vec(),
                ),
            },
            SourceFile {
                place: PlaceId::CodexUserAgents,
                relative_path: String::from("shared.toml"),
                path: format!("{HOME}/.codex/agents/shared.toml"),
                content: FileContent::Bytes(
                    b"name = \"helper\"\ndeveloper_instructions = \"Help concisely.\"\n".to_vec(),
                ),
            },
        ],
        existing: Vec::new(),
    });
    assert_eq!(report.entries.len(), 2);
    assert_ne!(report.entries[0].identity, report.entries[1].identity);
    assert_ne!(report.entries[0].install_name, report.entries[1].install_name);
    for entry in &report.entries {
        expect_importable(entry);
        entry.plugin_for_install().unwrap().unwrap().accept().unwrap();
    }
}

#[test]
fn broken_source_of_installed_entry_still_reserves_its_installed_name() {
    let first = scan(&ScanInput {
        open_project: None,
        files: vec![SourceFile {
            place: PlaceId::ClaudeUserConfig,
            relative_path: String::new(),
            path: format!("{HOME}/.claude.json"),
            content: FileContent::Bytes(
                br#"{"mcpServers":{"docs":{"command":"npx","args":["-y","@claude/docs"]}}}"#.to_vec(),
            ),
        }],
        existing: Vec::new(),
    });
    let claude_id = first.entries[0].identity.package_id();
    let second = scan(&ScanInput {
        open_project: None,
        files: vec![
            SourceFile {
                place: PlaceId::ClaudeUserConfig,
                relative_path: String::new(),
                path: format!("{HOME}/.claude.json"),
                content: FileContent::Bytes(br#"{"mcpServers":{"docs":{}}}"#.to_vec()),
            },
            SourceFile {
                place: PlaceId::CodexUserConfig,
                relative_path: String::new(),
                path: format!("{HOME}/.codex/config.toml"),
                content: FileContent::Bytes(
                    b"[mcp_servers.docs]\ncommand = \"npx\"\nargs = [\"-y\", \"@codex/docs\"]\n".to_vec(),
                ),
            },
        ],
        existing: vec![ExistingEntry {
            kind: ForeignKind::McpServer,
            name: String::from("docs"),
            scope: ForeignScope::User,
            package_id: claude_id,
            fingerprint: None,
        }],
    });
    let codex_docs = find_entry(&second, ForeignTool::Codex, ForeignScope::User, ForeignKind::McpServer, "docs");
    expect_importable(codex_docs);
    assert_eq!(codex_docs.install_name, "docs-codex", "broken installed source must keep its installed name reserved");
}

#[test]
fn codex_mcp_enabled_and_disabled_tools_are_retained_not_unmapped() {
    let report = scan(&ScanInput {
        open_project: None,
        files: vec![SourceFile {
            place: PlaceId::CodexUserConfig,
            relative_path: String::new(),
            path: format!("{HOME}/.codex/config.toml"),
            content: FileContent::Bytes(
                b"[mcp_servers.scoped]\ncommand = \"npx\"\nargs = [\"-y\", \"@ex/scoped\"]\nenabled_tools = [\"read\", \"search\"]\ndisabled_tools = [\"search\"]\n"
                    .to_vec(),
            ),
        }],
        existing: Vec::new(),
    });
    let scoped = find_entry(&report, ForeignTool::Codex, ForeignScope::User, ForeignKind::McpServer, "scoped");
    let item = expect_importable(scoped);
    assert!(
        !item.unmapped_fields.iter().any(|f| f.field == "enabled_tools" || f.field == "disabled_tools"),
        "enabled_tools/disabled_tools should be supported via tool rules, got {:?}",
        item.unmapped_fields
    );
    assert_eq!(
        item.tool_filter.mcp_tool_rules(&scoped.install_name),
        vec![
            McpToolRule { server: String::from("scoped"), tool: None, allow: false },
            McpToolRule { server: String::from("scoped"), tool: Some(String::from("read")), allow: true },
        ]
    );
}

#[test]
fn inspect_stored_tool_filter_distinguishes_absent_valid_and_damaged() {
    let inspect = |val: Option<Value>| {
        let mut opts = BTreeMap::new();
        if let Some(v) = val {
            opts.insert(FOREIGN_TOOL_FILTER_OPTION.to_owned(), v);
        }
        inspect_stored_tool_filter(&opts)
    };
    assert_eq!(inspect(None), StoredToolFilter::Absent);
    assert_eq!(inspect(Some(Value::Null)), StoredToolFilter::Absent);
    assert_eq!(inspect(Some(json!(""))), StoredToolFilter::Absent);

    let expected = SourceToolFilter { enabled_tools: Some(vec![String::from("read")]), disabled_tools: Vec::new() };
    assert_eq!(inspect(Some(json!("{\"enabled_tools\":[\"read\"]}"))), StoredToolFilter::Valid(expected));

    for corrupt in [
        json!({}),
        json!("{}"),
        json!("{not-json"),
        json!(42),
        json!(true),
        json!("{\"unknown\":[\"read\"]}"),
        json!("{\"enabled_tools\":[\"bad\\nname\"]}"),
    ] {
        assert_eq!(inspect(Some(corrupt.clone())), StoredToolFilter::Damaged, "must classify {corrupt} as Damaged");
    }
}
