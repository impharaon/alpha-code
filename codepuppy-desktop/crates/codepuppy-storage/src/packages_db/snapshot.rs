//! Derives [`ExtensionRuntimeSnapshotV1`] from committed ledger rows, row for row as the published store
//! does (`packages/ui-mac/src/main/packages-store/snapshot.ts`): grants bound to the installed definition,
//! host plugin entries admitted only with the `host-code` grant, quarantined (tripped) entries kept but
//! never live, and enabled skill directories derived from live skills only.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use codepuppy_contracts::entities::PackageId;
use codepuppy_contracts::primitives::Sha256Hasher;
use rusqlite::{Connection, params};
use serde_json::{Map, Value};

use super::{
    DesiredState, LedgerComponentKind, PackageKey, PackagesDb, PackagesDbError, TrustDecision, install_scope,
    parse_digest, path_text,
};
use crate::runtime_snapshot::{
    EnabledSkillDir, ExtensionRuntimeSnapshotV1, HostCodeBinding, RuntimeEntry, RuntimePackage, RuntimeProjectTrust,
    RuntimeScope, SkillDirScope, TargetPlatform, engine_project_key,
};

/// One entry of one installed package.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct EntryKey {
    pub package: PackageKey,
    pub entry_id: String,
}

/// What the snapshot needs besides the ledger.
#[derive(Clone, Copy, Debug)]
pub struct RuntimeSnapshotInputs<'a> {
    /// Root of the packages' private data directories, as the engine sees it.
    pub plugin_data: &'a Path,
    /// This host, for copied packages that ship per-platform executables.
    pub platform: Option<TargetPlatform>,
    /// Version of the project trust prompt in force; older answers are not carried.
    pub trust_prompt_version: u32,
    /// Entries that cannot run now (an official connector without its runtime); they stay installed
    /// and are published disabled.
    pub unavailable_entries: &'a HashSet<EntryKey>,
}

/// `sha256` hex of `text`, cut to the 32 characters the published layout names directories with.
fn short_hex(text: &str) -> String {
    let mut hasher = Sha256Hasher::new();
    hasher.update(text.as_bytes());
    let mut hex = hasher.finalize().to_hex();
    hex.truncate(32);
    hex
}

/// The published `packageKey(scope, scopeKey, packageId)`.
pub(super) fn package_key(scope: &str, scope_key: &str, package_id: &str) -> String {
    short_hex(&format!("{scope}\n{scope_key}\n{package_id}"))
}

fn text(path: &Path) -> Result<String, PackagesDbError> {
    path_text(path).map(str::to_owned)
}

fn json(text: &str) -> Result<Value, PackagesDbError> {
    serde_json::from_str(text).map_err(|_| PackagesDbError::Integrity)
}

fn string_field(object: &Map<String, Value>, field: &str) -> Result<String, PackagesDbError> {
    object.get(field).and_then(Value::as_str).map(str::to_owned).ok_or(PackagesDbError::Integrity)
}

fn optional_object(object: &Map<String, Value>, field: &str) -> Result<Option<Map<String, Value>>, PackagesDbError> {
    match object.get(field) {
        None => Ok(None),
        Some(Value::Object(map)) => Ok(Some(map.clone())),
        Some(_) => Err(PackagesDbError::Integrity),
    }
}

fn string_map(value: &Value) -> Result<BTreeMap<String, String>, PackagesDbError> {
    let Value::Object(map) = value else { return Err(PackagesDbError::Integrity) };
    map.iter()
        .map(|(key, item)| item.as_str().map(|item| (key.clone(), item.to_owned())).ok_or(PackagesDbError::Integrity))
        .collect()
}

/// One `packages` row as the snapshot reads it.
struct PackageRow {
    pkg: i64,
    package_id: String,
    scope: String,
    scope_key: String,
    project_path: Option<String>,
    manifest_json: String,
    manifest_digest: String,
    materialization: String,
    content_digest: Option<String>,
    link_root: Option<String>,
    desired_state: String,
    source_key: Option<String>,
    install_metadata_json: Option<String>,
}

/// One `components` row as the snapshot reads it.
struct ComponentRow {
    entry_id: String,
    name: String,
    enabled: bool,
    tripped: bool,
    policy_resources_json: Option<String>,
    runtime_digest: Option<String>,
}

fn package_rows(connection: &Connection) -> Result<Vec<PackageRow>, PackagesDbError> {
    let mut statement = connection.prepare(
        "SELECT pkg, package_id, scope, scope_key, project_path, manifest_json, manifest_digest, materialization,
           content_digest, link_root, desired_state, source_key, install_metadata_json
         FROM packages ORDER BY pkg",
    )?;
    let rows = statement
        .query_map([], |row| {
            Ok(PackageRow {
                pkg: row.get(0)?,
                package_id: row.get(1)?,
                scope: row.get(2)?,
                scope_key: row.get(3)?,
                project_path: row.get(4)?,
                manifest_json: row.get(5)?,
                manifest_digest: row.get(6)?,
                materialization: row.get(7)?,
                content_digest: row.get(8)?,
                link_root: row.get(9)?,
                desired_state: row.get(10)?,
                source_key: row.get(11)?,
                install_metadata_json: row.get(12)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

fn component_rows(connection: &Connection, pkg: i64) -> Result<Vec<ComponentRow>, PackagesDbError> {
    let mut statement = connection.prepare(
        "SELECT entry_id, name, enabled, tripped_at IS NOT NULL, policy_resources_json, runtime_digest
         FROM components WHERE pkg = ?1",
    )?;
    let rows = statement
        .query_map(params![pkg], |row| {
            Ok(ComponentRow {
                entry_id: row.get(0)?,
                name: row.get(1)?,
                enabled: row.get::<_, i64>(2)? == 1,
                tripped: row.get(3)?,
                policy_resources_json: row.get(4)?,
                runtime_digest: row.get(5)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

/// Kinds whose entries the engine addresses by their component name.
const HOST_NAMED: [LedgerComponentKind; 4] =
    [LedgerComponentKind::Skill, LedgerComponentKind::Agent, LedgerComponentKind::Command, LedgerComponentKind::Mcp];

impl PackagesDb {
    /// The runtime snapshot of the committed ledger. Publish it with
    /// [`ExtensionRuntimeSnapshotStore::publish_typed`](crate::ExtensionRuntimeSnapshotStore::publish_typed)
    /// and the [`LedgerCommit`](super::LedgerCommit) of the change it reflects. A stored definition or row
    /// that cannot be read fails the whole snapshot ([`PackagesDbError::Integrity`]); nothing is guessed.
    pub fn runtime_snapshot(
        &self,
        inputs: &RuntimeSnapshotInputs<'_>,
    ) -> Result<ExtensionRuntimeSnapshotV1, PackagesDbError> {
        let connection = self.lock();
        let plugin_data = text(inputs.plugin_data)?;
        let mut packages = Vec::new();
        for row in package_rows(&connection)? {
            packages.extend(self.runtime_package(&connection, row, &plugin_data, inputs)?);
        }
        let revision: i64 =
            connection
                .query_row("SELECT count(*) FROM tx_log WHERE state IN ('committed', 'done')", [], |row| row.get(0))?;
        let mut trust = connection
            .prepare("SELECT project_path, decision FROM project_trust WHERE prompt_version = ?1 ORDER BY scope_key")?;
        let project_trust = trust
            .query_map(params![inputs.trust_prompt_version], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .map(|row| {
                let (project_path, decision) = row?;
                let decision = TrustDecision::from_column(&decision).ok_or(PackagesDbError::Integrity)?;
                Ok(RuntimeProjectTrust { scope_key: engine_project_key(&project_path), project_path, decision })
            })
            .collect::<Result<Vec<_>, PackagesDbError>>()?;
        let enabled_skill_dirs = self.enabled_skill_dirs(&packages)?;
        Ok(ExtensionRuntimeSnapshotV1 {
            revision: u64::try_from(revision).map_err(|_| PackagesDbError::Integrity)?,
            project_trust,
            enabled_skill_dirs,
            packages,
        })
    }

    fn runtime_package(
        &self,
        connection: &Connection,
        row: PackageRow,
        plugin_data: &str,
        inputs: &RuntimeSnapshotInputs<'_>,
    ) -> Result<Option<RuntimePackage>, PackagesDbError> {
        let Value::Object(manifest) = json(&row.manifest_json)? else { return Err(PackagesDbError::Integrity) };
        let declared = match manifest.get("entries") {
            Some(Value::Array(entries)) => entries.clone(),
            _ => return Err(PackagesDbError::Integrity),
        };
        let host_plugin = LedgerComponentKind::HostPlugin.column();
        let kind_of = |entry: &Value| entry.get("kind").and_then(Value::as_str).map(str::to_owned);
        let mut grants_statement = connection.prepare(
            "SELECT capability FROM grants WHERE pkg = ?1 AND manifest_digest = ?2
               AND (capability <> 'host-code' OR source_key = ?3) ORDER BY rowid",
        )?;
        let grants: Vec<String> = grants_statement
            .query_map(params![row.pkg, row.manifest_digest, row.source_key], |grant| grant.get(0))?
            .collect::<Result<_, _>>()?;
        let host_code_granted = grants.iter().any(|grant| grant == "host-code");
        let mut admitted = Vec::new();
        for entry in &declared {
            let kind = kind_of(entry).ok_or(PackagesDbError::Integrity)?;
            if kind != host_plugin || host_code_granted {
                admitted.push((kind, entry.clone()));
            }
        }
        let enabled = row.desired_state == DesiredState::Enabled.column();
        if admitted.is_empty() && (!declared.is_empty() || !enabled) {
            return Ok(None);
        }
        let copied = match row.materialization.as_str() {
            "copy" => true,
            "link" => false,
            _ => return Err(PackagesDbError::Integrity),
        };
        let package_root = if copied {
            let content = parse_digest(row.content_digest.as_deref().ok_or(PackagesDbError::Integrity)?)?;
            text(&self.packages.join(content.to_hex()))?
        } else {
            row.link_root.clone().ok_or(PackagesDbError::Integrity)?
        };
        let key = PackageKey {
            id: PackageId::new(row.package_id.clone()).map_err(|_| PackagesDbError::Integrity)?,
            scope: install_scope(&row.scope, row.scope_key.clone())?,
        };
        let secret_needs = match manifest.get("secrets") {
            Some(Value::Array(secrets)) => secrets.clone(),
            _ => return Err(PackagesDbError::Integrity),
        };
        let secret_refs = self.secret_refs(connection, row.pkg, &secret_needs)?;
        let components = component_rows(connection, row.pkg)?;
        let mut entries = Vec::with_capacity(admitted.len());
        for (kind, entry) in admitted {
            let entry_id = entry.get("id").and_then(Value::as_str).ok_or(PackagesDbError::Integrity)?.to_owned();
            let component =
                components.iter().find(|component| component.entry_id == entry_id).ok_or(PackagesDbError::Integrity)?;
            let host_code = if kind == host_plugin {
                Some(self.host_code_binding(&row, component, copied, &entry_id)?)
            } else {
                None
            };
            let available =
                !inputs.unavailable_entries.contains(&EntryKey { package: key.clone(), entry_id: entry_id.clone() });
            entries.push(RuntimeEntry {
                host_name: HOST_NAMED.iter().any(|named| named.column() == kind).then(|| component.name.clone()),
                enabled: enabled && component.enabled && available,
                tripped: component.tripped,
                host_code,
                entry,
            });
        }
        let executables = match manifest.get("platformTrees") {
            Some(Value::Object(trees)) if copied => Some(
                inputs
                    .platform
                    .and_then(|platform| trees.get(platform.key()))
                    .and_then(|tree| tree.get("executables"))
                    .map(string_map)
                    .transpose()?
                    .unwrap_or_default(),
            ),
            Some(Value::Object(_)) | None => None,
            Some(_) => return Err(PackagesDbError::Integrity),
        };
        let mcp_versions = match row.install_metadata_json.as_deref().map(json).transpose()? {
            None => None,
            Some(Value::Object(metadata)) => metadata.get("mcpVersions").map(string_map).transpose()?,
            Some(_) => return Err(PackagesDbError::Integrity),
        };
        let mut options_statement = connection.prepare("SELECT key, value_json FROM package_options WHERE pkg = ?1")?;
        let options = options_statement
            .query_map(params![row.pkg], |option| Ok((option.get::<_, String>(0)?, option.get::<_, String>(1)?)))?
            .map(|option| {
                let (key, value) = option?;
                Ok((key, json(&value)?))
            })
            .collect::<Result<BTreeMap<_, _>, PackagesDbError>>()?;
        let scope = match (row.scope.as_str(), row.project_path) {
            ("global", _) => RuntimeScope::Global,
            ("project", Some(project_path)) => RuntimeScope::Project { scope_key: row.scope_key, project_path },
            _ => return Err(PackagesDbError::Integrity),
        };
        let host_code = entries.iter().any(|entry| entry.host_code.is_some());
        Ok(Some(RuntimePackage {
            package_id: string_field(&manifest, "id")?,
            provider: string_field(&manifest, "provider")?,
            name: string_field(&manifest, "name")?,
            scope,
            manifest_digest: parse_digest(&row.manifest_digest)?,
            package_root,
            executables,
            plugin_data: plugin_data.to_owned(),
            host_code,
            entries,
            secrets: secret_needs,
            option_defs: optional_object(&manifest, "options")?,
            defaults: optional_object(&manifest, "defaults")?,
            mcp_versions,
            options,
            secret_refs,
            grants,
        }))
    }

    /// Each secret need's credential reference; one stored under the package secrets directory wins.
    fn secret_refs(
        &self,
        connection: &Connection,
        pkg: i64,
        needs: &[Value],
    ) -> Result<BTreeMap<String, String>, PackagesDbError> {
        let mut statement = connection
            .prepare("SELECT secret_id, credential_path FROM package_secrets WHERE pkg = ?1 ORDER BY rowid")?;
        let stored: Vec<(String, String)> = statement
            .query_map(params![pkg], |secret| Ok((secret.get(0)?, secret.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let mut refs = BTreeMap::new();
        for need in needs {
            let id = need.get("id").and_then(Value::as_str).ok_or(PackagesDbError::Integrity)?;
            let candidates: Vec<&String> =
                stored.iter().filter(|(secret, _)| secret == id).map(|(_, path)| path).collect();
            let chosen = candidates
                .iter()
                .find(|path| Path::new(path.as_str()).starts_with(&self.package_secrets))
                .or_else(|| candidates.first());
            if let Some(path) = chosen {
                refs.insert(id.to_owned(), format!("{{file:{path}}}"));
            }
        }
        Ok(refs)
    }

    fn host_code_binding(
        &self,
        row: &PackageRow,
        component: &ComponentRow,
        copied: bool,
        entry_id: &str,
    ) -> Result<HostCodeBinding, PackagesDbError> {
        let source_key = row.source_key.clone().ok_or(PackagesDbError::Integrity)?;
        let policy_resources: Vec<String> =
            serde_json::from_str(component.policy_resources_json.as_deref().ok_or(PackagesDbError::Integrity)?)
                .map_err(|_| PackagesDbError::Integrity)?;
        if !copied {
            return Ok(HostCodeBinding::Link { source_key, policy_resources });
        }
        let runtime_digest = parse_digest(component.runtime_digest.as_deref().ok_or(PackagesDbError::Integrity)?)?;
        let runtime_root = self.runtime.join(runtime_digest.to_hex());
        let load_target = runtime_root.join(".entries").join(short_hex(entry_id));
        Ok(HostCodeBinding::Copy {
            source_key,
            policy_resources,
            runtime_digest,
            runtime_root: text(&runtime_root)?,
            load_target: text(&load_target)?,
        })
    }

    /// `<engine skills>/<package key>/<entry digest>` of every live skill, in snapshot order.
    fn enabled_skill_dirs(&self, packages: &[RuntimePackage]) -> Result<Vec<EnabledSkillDir>, PackagesDbError> {
        let skill = LedgerComponentKind::Skill.column();
        let mut dirs = Vec::new();
        for package in packages {
            // The engine finds the folder by the key it is told for the project.
            let key = package.scope.engine_key();
            let (scope, dir_scope) = match &package.scope {
                RuntimeScope::Global => ("global", SkillDirScope::Global),
                RuntimeScope::Project { .. } => ("project", SkillDirScope::Project { scope_key: key.clone() }),
            };
            let leaf_root = self.engine_skills.join(package_key(scope, &key, &package.package_id));
            for entry in package.entries.iter().filter(|entry| entry.live()) {
                if entry.entry.get("kind").and_then(Value::as_str) != Some(skill) {
                    continue;
                }
                let id = entry.entry.get("id").and_then(Value::as_str).ok_or(PackagesDbError::Integrity)?;
                dirs.push(EnabledSkillDir { scope: dir_scope.clone(), dir: text(&leaf_root.join(short_hex(id)))? });
            }
        }
        Ok(dirs)
    }
}
