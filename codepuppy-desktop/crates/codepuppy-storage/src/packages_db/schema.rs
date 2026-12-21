//! The published `packages.db` schema, verbatim from `packages/ui-mac/src/main/packages-store/schema.ts`
//! (`PACKAGES_SCHEMA` and `PACKAGES_MIGRATIONS`). Never add a second version-one schema: new databases
//! get the terminal tables here and then run every idempotent step (OR-DB1).

/// Version-one schema; ends with `PRAGMA user_version = 1`.
pub(super) const PACKAGES_SCHEMA: &str = r#"
CREATE TABLE packages (
  pkg INTEGER PRIMARY KEY,
  package_id TEXT NOT NULL,
  scope TEXT NOT NULL CHECK (scope IN ('global','project')),
  scope_key TEXT NOT NULL,
  project_path TEXT,
  manifest_json TEXT NOT NULL,
  manifest_digest TEXT NOT NULL,
  materialization TEXT NOT NULL CHECK (materialization IN ('copy','link')),
  content_digest TEXT,
  link_root TEXT,
  generation INTEGER NOT NULL CHECK (generation >= 1),
  previous_digest TEXT,
  desired_state TEXT NOT NULL CHECK (desired_state IN ('enabled','disabled')),
  installed_at TEXT NOT NULL, updated_at TEXT NOT NULL,
  source_key TEXT,
  install_metadata_json TEXT,
  preinstalled INTEGER NOT NULL DEFAULT 0 CHECK (preinstalled IN (0, 1)),
  UNIQUE (package_id, scope, scope_key),
  CHECK ((scope = 'global' AND scope_key = '' AND project_path IS NULL) OR (scope = 'project' AND scope_key <> '' AND project_path IS NOT NULL)),
  CHECK ((materialization = 'copy' AND content_digest IS NOT NULL AND link_root IS NULL) OR (materialization = 'link' AND content_digest IS NULL AND link_root IS NOT NULL))
);
CREATE TABLE package_files (
  content_digest TEXT NOT NULL, path TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('directory','file','symlink')), mode INTEGER,
  bytes INTEGER, digest TEXT, target TEXT,
  PRIMARY KEY (content_digest, path),
  CHECK ((kind = 'symlink' AND mode IS NULL AND target IS NOT NULL) OR (kind <> 'symlink' AND mode IS NOT NULL AND target IS NULL))
);
CREATE TABLE components (
  pkg INTEGER NOT NULL REFERENCES packages(pkg) ON DELETE CASCADE,
  scope TEXT NOT NULL, scope_key TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('skill','agent','command','mcp','hook','lsp','monitor','output-style','opencode-plugin','cloud')),
  name TEXT NOT NULL,
  entry_id TEXT NOT NULL,
  component_digest TEXT NOT NULL,
  enabled INTEGER NOT NULL DEFAULT 1,
  crash_count INTEGER NOT NULL DEFAULT 0, tripped_at TEXT,
  runtime_digest TEXT,
  policy_resources_json TEXT,
  trip_reason TEXT CHECK (trip_reason IN ('load-failed','engine-exit','startup-stall','heartbeat-lost','incomplete-start','reserved-id')),
  PRIMARY KEY (scope, scope_key, kind, name, pkg),
  CHECK ((kind = 'opencode-plugin') = (policy_resources_json IS NOT NULL)),
  CHECK (kind = 'opencode-plugin' OR runtime_digest IS NULL),
  CHECK ((tripped_at IS NULL) = (trip_reason IS NULL))
);
CREATE TABLE package_options (
  pkg INTEGER NOT NULL REFERENCES packages(pkg) ON DELETE CASCADE, key TEXT NOT NULL, value_json TEXT NOT NULL,
  PRIMARY KEY (pkg, key)
);
CREATE TABLE package_secrets (
  pkg INTEGER NOT NULL REFERENCES packages(pkg) ON DELETE CASCADE,
  secret_id TEXT NOT NULL, credential_path TEXT NOT NULL, tx_id TEXT NOT NULL,
  PRIMARY KEY (pkg, secret_id, credential_path)
);
CREATE TABLE grants (
  pkg INTEGER NOT NULL REFERENCES packages(pkg) ON DELETE CASCADE, capability TEXT NOT NULL,
  granted_at TEXT NOT NULL, manifest_digest TEXT NOT NULL,
  source_key TEXT,
  PRIMARY KEY (pkg, capability),
  CHECK ((capability = 'host-code') = (source_key IS NOT NULL))
);
CREATE TABLE host_code_attempts (
  attempt_id TEXT PRIMARY KEY,
  pkg INTEGER NOT NULL REFERENCES packages(pkg) ON DELETE CASCADE,
  entry_id TEXT NOT NULL,
  directory TEXT NOT NULL,
  engine_generation INTEGER NOT NULL,
  runtime_digest TEXT NOT NULL,
  started_at TEXT NOT NULL,
  phase TEXT NOT NULL CHECK (phase IN ('importing','active','healthy','planned-stop','failed'))
);
CREATE TABLE project_trust (
  scope_key TEXT PRIMARY KEY, project_path TEXT NOT NULL, decision TEXT NOT NULL CHECK (decision IN ('trusted','denied')),
  decided_at TEXT NOT NULL, prompt_version INTEGER NOT NULL
);
CREATE TABLE connections (
  connection_id TEXT PRIMARY KEY, pkg INTEGER REFERENCES packages(pkg) ON DELETE SET NULL, record_json TEXT NOT NULL
);
CREATE TABLE native_source_bindings (
  scope_key TEXT NOT NULL,
  file TEXT NOT NULL,
  kind TEXT NOT NULL,
  entry TEXT NOT NULL,
  target TEXT NOT NULL DEFAULT '',
  desired_state TEXT NOT NULL CHECK (desired_state IN ('enabled','disabled')),
  removed INTEGER NOT NULL CHECK (removed IN (0,1)),
  updated_at TEXT NOT NULL,
  PRIMARY KEY (scope_key, file, kind, entry, target)
);
CREATE TABLE builtin_governance (
  id INTEGER PRIMARY KEY CHECK (id = 1), policy_json TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE TABLE channel_state (
  document TEXT PRIMARY KEY,
  sequence INTEGER NOT NULL, sha256 TEXT NOT NULL, expires TEXT NOT NULL, verified_at TEXT NOT NULL,
  catalog_version TEXT, target_sha256 TEXT,
  CHECK ((document LIKE 'channel:%') = (catalog_version IS NOT NULL AND target_sha256 IS NOT NULL))
);
CREATE TABLE tx_log (
  tx_id TEXT PRIMARY KEY,
  op TEXT NOT NULL CHECK (op IN ('install','update','uninstall','set-state','save-config','host-code-attempt','host-code-quarantine','host-code-retry')),
  state TEXT NOT NULL CHECK (state IN ('prepared','committed','done','aborted')),
  staging_dir TEXT,
  prepared_secret_dirs_json TEXT NOT NULL DEFAULT '[]',
  after_commit_json TEXT NOT NULL DEFAULT '[]',
  created_at TEXT NOT NULL, finished_at TEXT
);
CREATE TABLE preinstalled_tombstones (
  package_id TEXT PRIMARY KEY,
  uninstalled_at TEXT NOT NULL
);
CREATE TABLE mcp_skill_consents (
  scope TEXT NOT NULL CHECK (scope IN ('global', 'project')),
  scope_key TEXT NOT NULL,
  server_key TEXT NOT NULL,
  skill_id TEXT NOT NULL,
  content_sha256 TEXT NOT NULL CHECK (length(content_sha256) = 64 AND content_sha256 NOT GLOB '*[^0-9a-f]*'),
  granted_at TEXT NOT NULL,
  PRIMARY KEY (scope, scope_key, server_key, skill_id),
  CHECK ((scope = 'global' AND scope_key = '') OR (scope = 'project' AND scope_key <> ''))
);
PRAGMA user_version = 1;
"#;

/// `mcp_skill_consents` as the additive step creates it on a version-one database.
const MCP_SKILL_CONSENTS_TABLE: &str = r#"CREATE TABLE IF NOT EXISTS mcp_skill_consents (
  scope TEXT NOT NULL CHECK (scope IN ('global', 'project')),
  scope_key TEXT NOT NULL,
  server_key TEXT NOT NULL,
  skill_id TEXT NOT NULL,
  content_sha256 TEXT NOT NULL CHECK (length(content_sha256) = 64 AND content_sha256 NOT GLOB '*[^0-9a-f]*'),
  granted_at TEXT NOT NULL,
  PRIMARY KEY (scope, scope_key, server_key, skill_id),
  CHECK ((scope = 'global' AND scope_key = '') OR (scope = 'project' AND scope_key <> ''))
);"#;

/// Version after every additive step: `1 + PACKAGES_MIGRATIONS.length`.
pub(super) const PACKAGES_DB_VERSION: i64 = 2;

/// The fifteen tables of the published schema, in declaration order.
pub const PACKAGES_TABLES: [&str; 15] = [
    "packages",
    "package_files",
    "components",
    "package_options",
    "package_secrets",
    "grants",
    "host_code_attempts",
    "project_trust",
    "connections",
    "native_source_bindings",
    "builtin_governance",
    "channel_state",
    "tx_log",
    "preinstalled_tombstones",
    "mcp_skill_consents",
];

/// Additive step `step` (1-based) upgrades the database to version `step + 1`. Each step is idempotent
/// because a new database already carries its tables.
pub(super) fn migrate_step(connection: &rusqlite::Connection, step: i64) -> rusqlite::Result<()> {
    match step {
        1 => {
            // First-party plugin standard §4.4: which global packages came from the preinstall seed, and
            // which the user removed.
            let has_preinstalled: bool = connection.query_row(
                "SELECT EXISTS (SELECT 1 FROM pragma_table_info('packages') WHERE name = 'preinstalled')",
                [],
                |row| row.get(0),
            )?;
            if !has_preinstalled {
                connection.execute_batch(
                    "ALTER TABLE packages ADD COLUMN preinstalled INTEGER NOT NULL DEFAULT 0 CHECK (preinstalled IN (0, 1))",
                )?;
            }
            connection.execute_batch(
                "CREATE TABLE IF NOT EXISTS preinstalled_tombstones (package_id TEXT PRIMARY KEY, uninstalled_at TEXT NOT NULL)",
            )?;
            // MCP 2026 §4.8: one active consent per remote skill ref.
            connection.execute_batch(MCP_SKILL_CONSENTS_TABLE)
        }
        _ => Ok(()),
    }
}
