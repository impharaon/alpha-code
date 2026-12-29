//! Durable package-tree writes, skill projection, and single-transaction file+row commits (ADR-052).
//!
//! One order holds across every package install or update: stage package/runtime trees and sealed
//! secrets on disk, verify the incoming package's own live skills are readable, commit the ledger
//! rows in one SQLite transaction, then publish and sweep old trees on finish.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use codepuppy_contracts::entities::{InstallScope, PackageId, ProjectId};
use codepuppy_contracts::primitives::{MutationFailure, UtcTimestamp};
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};
use codepuppy_extensions::key::{engine_project_key, package_folder, part_folder};
use codepuppy_extensions::recovery::{SkillPublishDecision, UnreadableSkill, decide_skill_publication};
use serde_json::Value;

#[cfg(test)]
use super::CommitHooks;
use super::{
    Cleanup, CommittedTx, DesiredState, LedgerScope, Materialization, PackageConfig, PackageInstall, PackagesDb,
    PackagesDbError, TxOp, remove_tree,
};
use crate::io::{WriteHardening, classify, read_raw, write_durable};
use crate::runtime_snapshot::{ExtensionRuntimeSnapshotV1, RuntimeEntry, RuntimeScope};

/// One content-addressed or runtime directory of a package, with the relative paths inside it
/// that must be marked executable.
pub struct PackageTree<'a> {
    pub root: PathBuf,
    pub files: &'a BTreeMap<String, Vec<u8>>,
    /// Relative paths inside `root` that can be run.
    pub programs: BTreeSet<&'a str>,
}

/// Why putting a package's files and ledger row down together did not succeed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PackageCommitError {
    #[error("the files of the package could not be written")]
    FilesUnwritten(MutationFailure<StorageFailure>),
    #[error("one or more live skills of the package being installed could not be read")]
    SkillsUnreadable(Vec<MissingSkill>),
    #[error(transparent)]
    Ledger(#[from] PackagesDbError),
}

/// Writes the files of a tree, whose folder is named by the digest of what it holds: one already
/// on disk with the same bytes is left alone. Admission proved every path relative and contained.
pub fn write_tree(
    PackageTree { root, files, programs }: &PackageTree<'_>,
    hardening: &dyn WriteHardening,
    mut make_executable: impl FnMut(&Path) -> io::Result<()>,
) -> Result<(), MutationFailure<StorageFailure>> {
    for (path, content) in *files {
        let target = root.join(path);
        if !matches!(read_raw(&target), Ok(RawReadOutcome::Bytes(held)) if held == *content) {
            write_durable(&target, content, Confidentiality::Ordinary, hardening)?;
        }
        if programs.contains(path.as_str()) {
            make_executable(&target).map_err(|error| MutationFailure::definite(classify(&error)))?;
        }
    }
    Ok(())
}

/// Why one live skill's source text could not be read for projection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MissingSkillReason {
    /// The skill entry carries no `sourcePath`.
    NoSourcePath,
    /// The source file is absent on disk.
    Missing,
    /// Reading the source file failed with a storage error.
    Unreadable(StorageFailure),
}

/// One live skill whose source text could not be read when projecting or installing a package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingSkill {
    pub package_id: PackageId,
    pub scope: InstallScope,
    pub entry_id: String,
    pub source: PathBuf,
    pub reason: MissingSkillReason,
}

impl MissingSkill {
    /// Projects this storage fact into the pure domain identity used by `codepuppy-extensions`.
    pub fn to_domain(&self) -> UnreadableSkill {
        UnreadableSkill {
            package_id: self.package_id.clone(),
            scope: self.scope.clone(),
            entry_id: self.entry_id.clone(),
        }
    }
}

/// What projecting live skills of a runtime snapshot achieved: readable skills were written to
/// disk, and unreadable ones are reported for the extensions domain to quarantine and exclude.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SkillProjectionReport {
    pub projected: usize,
    pub missing: Vec<MissingSkill>,
}

fn exists_or_inaccessible(path: &Path) -> bool {
    !matches!(fs::symlink_metadata(path), Err(error) if error.kind() == io::ErrorKind::NotFound)
}

fn runtime_install_scope(scope: &RuntimeScope) -> Option<InstallScope> {
    match scope {
        RuntimeScope::Global => Some(InstallScope::Global),
        RuntimeScope::Project { scope_key, .. } => {
            Some(InstallScope::Project { project_id: ProjectId::new(scope_key.clone()).ok()? })
        }
    }
}

/// Puts the text of every readable live skill where `snapshot` tells the engine to find it, before
/// the engine is told. Unreadable skills are reported in [`SkillProjectionReport::missing`] without
/// blocking other readable packages; only a failure writing projected files fails the call.
pub fn project_skills(
    snapshot: &ExtensionRuntimeSnapshotV1,
    hardening: &dyn WriteHardening,
) -> Result<SkillProjectionReport, MutationFailure<StorageFailure>> {
    let text = |entry: &RuntimeEntry, field: &str| entry.entry.get(field).and_then(Value::as_str).map(str::to_owned);
    let skills = snapshot.packages.iter().flat_map(|package| {
        let live = package.entries.iter().filter(|entry| entry.live());
        let skills = live.filter(|entry| text(entry, "kind").as_deref() == Some("skill"));
        skills.map(move |entry| (package, entry))
    });
    let mut projected_count = 0usize;
    let mut missing = Vec::new();
    // The snapshot lists one directory for each live skill, in this same order.
    for ((package, entry), projected) in skills.zip(&snapshot.enabled_skill_dirs) {
        let package_root = Path::new(&package.package_root);
        let projected_dir = PathBuf::from(&projected.dir);
        let entry_id = text(entry, "id").unwrap_or_default();
        let Ok(package_id) = PackageId::new(package.package_id.clone()) else { continue };
        let Some(scope) = runtime_install_scope(&package.scope) else { continue };
        let Some(source_path) = text(entry, "sourcePath") else {
            missing.push(MissingSkill {
                package_id,
                scope,
                entry_id,
                source: package_root.to_path_buf(),
                reason: MissingSkillReason::NoSourcePath,
            });
            continue;
        };
        let source = package_root.join(source_path);
        match read_raw(&source) {
            Ok(RawReadOutcome::Bytes(content)) => {
                let files = BTreeMap::from([(String::from("SKILL.md"), content)]);
                let tree = PackageTree { root: projected_dir, files: &files, programs: BTreeSet::new() };
                write_tree(&tree, hardening, |_| Ok(()))?;
                projected_count += 1;
            }
            // Also when nothing of the package is left: the engine would be told of a place where nothing is.
            Ok(RawReadOutcome::Missing) => {
                missing.push(MissingSkill { package_id, scope, entry_id, source, reason: MissingSkillReason::Missing });
            }
            Err(failure) => {
                missing.push(MissingSkill {
                    package_id,
                    scope,
                    entry_id,
                    source,
                    reason: MissingSkillReason::Unreadable(failure),
                });
            }
        }
    }
    Ok(SkillProjectionReport { projected: projected_count, missing })
}

/// Applies the domain's exclusion decision to `snapshot`: each excluded skill is marked non-live
/// and tripped (the same representation used for quarantined entries) and removed from
/// `enabled_skill_dirs`, while every other readable package stays untouched.
pub(super) fn exclude_unreadable_skills(
    snapshot: &ExtensionRuntimeSnapshotV1,
    excluded: &[UnreadableSkill],
) -> ExtensionRuntimeSnapshotV1 {
    let mut filtered = snapshot.clone();
    let mut kept_dirs = Vec::with_capacity(filtered.enabled_skill_dirs.len());
    let mut dir_index = 0usize;
    for package in &mut filtered.packages {
        let pkg_id = PackageId::new(package.package_id.clone()).ok();
        let scope = runtime_install_scope(&package.scope);
        for entry in &mut package.entries {
            if !entry.live() || entry.entry.get("kind").and_then(Value::as_str) != Some("skill") {
                continue;
            }
            let dir = filtered.enabled_skill_dirs.get(dir_index).cloned();
            dir_index += 1;
            let entry_id = entry.entry.get("id").and_then(Value::as_str).unwrap_or_default();
            let is_excluded = pkg_id.as_ref().zip(scope.as_ref()).is_some_and(|(id, scope)| {
                excluded.iter().any(|item| item.package_id == *id && item.scope == *scope && item.entry_id == entry_id)
            });
            if is_excluded {
                entry.enabled = false;
                entry.tripped = true;
            } else if let Some(dir) = dir {
                kept_dirs.push(dir);
            }
        }
    }
    filtered.enabled_skill_dirs = kept_dirs;
    filtered
}

/// Checks every live skill declared by an incoming install/update against disk before SQLite
/// commits, reporting any unreadable ones so the domain can refuse that package's own change
/// while leaving its prior version intact.
fn check_install_skills(
    install: &PackageInstall,
    packages_root: &Path,
    engine_skills_root: &Path,
    wrote_trees: bool,
) -> Vec<MissingSkill> {
    if install.desired_state != DesiredState::Enabled {
        return Vec::new();
    }
    let Ok(manifest) = serde_json::from_str::<Value>(&install.manifest_json) else { return Vec::new() };
    let Some(entries) = manifest.get("entries").and_then(Value::as_array) else { return Vec::new() };
    let package_root = match &install.materialization {
        Materialization::Copy { content } => packages_root.join(content.digest().to_hex()),
        Materialization::Link { root } => PathBuf::from(root.as_str()),
    };
    let engine_key = match &install.scope {
        LedgerScope::Global => None,
        LedgerScope::Project { path, .. } => Some(engine_project_key(path.as_str())),
    };
    let leaf_root = engine_skills_root.join(package_folder(engine_key.as_deref(), install.package_id.as_str()));
    let scope = install.scope.install_scope();
    let mut missing = Vec::new();
    for entry in entries {
        if entry.get("kind").and_then(Value::as_str) != Some("skill") {
            continue;
        }
        let entry_id = entry.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
        if install.components.iter().find(|c| c.entry_id == entry_id).is_some_and(|c| !c.enabled) {
            continue;
        }
        let projected_dir = leaf_root.join(part_folder(&entry_id));
        let Some(source_path) = entry.get("sourcePath").and_then(Value::as_str) else {
            missing.push(MissingSkill {
                package_id: install.package_id.clone(),
                scope: scope.clone(),
                entry_id,
                source: package_root.clone(),
                reason: MissingSkillReason::NoSourcePath,
            });
            continue;
        };
        let source = package_root.join(source_path);
        match read_raw(&source) {
            Ok(RawReadOutcome::Bytes(_)) => {}
            Ok(RawReadOutcome::Missing) => {
                if wrote_trees || exists_or_inaccessible(&projected_dir) || exists_or_inaccessible(&package_root) {
                    missing.push(MissingSkill {
                        package_id: install.package_id.clone(),
                        scope: scope.clone(),
                        entry_id,
                        source,
                        reason: MissingSkillReason::Missing,
                    });
                }
            }
            Err(failure) => {
                missing.push(MissingSkill {
                    package_id: install.package_id.clone(),
                    scope: scope.clone(),
                    entry_id,
                    source,
                    reason: MissingSkillReason::Unreadable(failure),
                });
            }
        }
    }
    missing
}

impl PackagesDb {
    /// Projects every readable live skill of `snapshot` using this ledger's write hardening.
    pub fn project_skills(
        &self,
        snapshot: &ExtensionRuntimeSnapshotV1,
    ) -> Result<SkillProjectionReport, MutationFailure<StorageFailure>> {
        project_skills(snapshot, self.hardening.as_ref())
    }

    /// Commits a package's files, optional config/secrets, and ledger row in one transaction and one
    /// order: begin prepared tx -> write package/runtime trees -> verify incoming live skills are
    /// readable -> stage sealed secrets & commit SQLite rows -> return [`CommittedTx`] (whose
    /// [`finish`](Self::finish) sweeps old trees). Any failure rolls back the prepared transaction
    /// and takes back the trees and staged files/secrets it wrote, and nothing that was there before.
    pub fn commit_package_files(
        &self,
        install: &PackageInstall,
        trees: &[PackageTree<'_>],
        config: Option<&PackageConfig>,
        make_executable: impl FnMut(&Path) -> io::Result<()>,
        at: UtcTimestamp,
    ) -> Result<CommittedTx, PackageCommitError> {
        self.commit_package_files_inner(
            install,
            trees,
            config,
            make_executable,
            at,
            #[cfg(test)]
            None,
        )
    }

    #[cfg(test)]
    pub(super) fn commit_package_files_hooked(
        &self,
        install: &PackageInstall,
        trees: &[PackageTree<'_>],
        config: Option<&PackageConfig>,
        make_executable: impl FnMut(&Path) -> io::Result<()>,
        at: UtcTimestamp,
        hooks: CommitHooks<'_>,
    ) -> Result<CommittedTx, PackageCommitError> {
        self.commit_package_files_inner(install, trees, config, make_executable, at, Some(hooks))
    }

    fn commit_package_files_inner(
        &self,
        install: &PackageInstall,
        trees: &[PackageTree<'_>],
        config: Option<&PackageConfig>,
        mut make_executable: impl FnMut(&Path) -> io::Result<()>,
        at: UtcTimestamp,
        #[cfg(test)] hooks: Option<CommitHooks<'_>>,
    ) -> Result<CommittedTx, PackageCommitError> {
        let prepared = self.begin(TxOp::Install, at)?;
        let is_new = |root: &&Path| !exists_or_inaccessible(root);
        let own: Vec<&Path> = trees.iter().map(|tree| tree.root.as_path()).filter(is_new).collect();
        let written = trees
            .iter()
            .try_for_each(|tree| write_tree(tree, self.hardening.as_ref(), &mut make_executable))
            .map_err(PackageCommitError::FilesUnwritten);
        let checked = written.and_then(|()| {
            let missing = check_install_skills(install, &self.packages, &self.engine_skills, !trees.is_empty());
            let domain: Vec<UnreadableSkill> = missing.iter().map(MissingSkill::to_domain).collect();
            let changing = (&install.package_id, &install.scope.install_scope());
            if matches!(decide_skill_publication(&domain, Some(changing)), SkillPublishDecision::RefuseChange { .. }) {
                return Err(PackageCommitError::SkillsUnreadable(missing));
            }
            Ok(())
        });
        let committed = checked.and_then(|()| {
            self.install_package_with_config_tx_inner(
                &prepared,
                install,
                config,
                at,
                #[cfg(test)]
                hooks,
            )
            .map_err(PackageCommitError::Ledger)
        });
        if committed.is_err() {
            self.abort(&prepared, at).ok();
            own.iter().for_each(|root| remove_tree(root, &mut Cleanup::default()));
        }
        committed
    }
}
