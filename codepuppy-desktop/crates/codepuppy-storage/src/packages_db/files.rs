//! Durable package-tree writes, skill projection, and single-transaction file+row commits (ADR-052).
//!
//! One order holds across every package install or update: stage package/runtime trees and sealed
//! secrets on disk, commit the ledger rows in one SQLite transaction, then publish and sweep old
//! trees on finish.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use codepuppy_contracts::primitives::{MutationFailure, UtcTimestamp};
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};
use serde_json::Value;

#[cfg(test)]
use super::CommitHooks;
use super::{CommittedTx, PackageConfig, PackageInstall, PackagesDb, PackagesDbError, TxOp};
use crate::io::{WriteHardening, classify, read_raw, write_durable};
use crate::runtime_snapshot::{ExtensionRuntimeSnapshotV1, RuntimeEntry};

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
    /// The source file is absent on disk while the package tree or an earlier projection exists.
    Missing,
    /// Reading the source file failed with a storage error.
    Unreadable(StorageFailure),
}

/// One live skill whose source text could not be read when projecting a runtime snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingSkill {
    pub package_id: String,
    pub entry_id: String,
    pub source: PathBuf,
    pub reason: MissingSkillReason,
}

/// Why projecting live skills of a runtime snapshot did not succeed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SkillProjectionError {
    #[error("one or more live skills could not be read from their package files")]
    Missing(Vec<MissingSkill>),
    #[error("the projected skill files could not be written")]
    FilesUnwritten(MutationFailure<StorageFailure>),
}

fn exists_or_inaccessible(path: &Path) -> bool {
    !matches!(fs::symlink_metadata(path), Err(error) if error.kind() == io::ErrorKind::NotFound)
}

/// Puts the text of every live skill where `snapshot` tells the engine to find it, before the engine
/// is told. Reads every live skill before writing anything: when a skill's source cannot be read
/// while its package tree or an earlier projection exists (or on any read error), fails closed with
/// [`SkillProjectionError::Missing`] naming each missing entry so stale skill text is never
/// published as a new version.
pub fn project_skills(
    snapshot: &ExtensionRuntimeSnapshotV1,
    hardening: &dyn WriteHardening,
) -> Result<(), SkillProjectionError> {
    let text = |entry: &RuntimeEntry, field: &str| entry.entry.get(field).and_then(Value::as_str).map(str::to_owned);
    let skills = snapshot.packages.iter().flat_map(|package| {
        let live = package.entries.iter().filter(|entry| entry.live());
        let skills = live.filter(|entry| text(entry, "kind").as_deref() == Some("skill"));
        skills.map(move |entry| (package, entry))
    });
    let mut staged = Vec::new();
    let mut missing = Vec::new();
    // The snapshot lists one directory for each live skill, in this same order.
    for ((package, entry), projected) in skills.zip(&snapshot.enabled_skill_dirs) {
        let package_root = Path::new(&package.package_root);
        let projected_dir = PathBuf::from(&projected.dir);
        let entry_id = text(entry, "id").unwrap_or_default();
        let Some(source_path) = text(entry, "sourcePath") else {
            missing.push(MissingSkill {
                package_id: package.package_id.clone(),
                entry_id,
                source: package_root.to_path_buf(),
                reason: MissingSkillReason::NoSourcePath,
            });
            continue;
        };
        let source = package_root.join(source_path);
        match read_raw(&source) {
            Ok(RawReadOutcome::Bytes(content)) => staged.push((projected_dir, content)),
            Ok(RawReadOutcome::Missing) => {
                if exists_or_inaccessible(&projected_dir) || exists_or_inaccessible(package_root) {
                    missing.push(MissingSkill {
                        package_id: package.package_id.clone(),
                        entry_id,
                        source,
                        reason: MissingSkillReason::Missing,
                    });
                }
            }
            Err(failure) => {
                missing.push(MissingSkill {
                    package_id: package.package_id.clone(),
                    entry_id,
                    source,
                    reason: MissingSkillReason::Unreadable(failure),
                });
            }
        }
    }
    if !missing.is_empty() {
        return Err(SkillProjectionError::Missing(missing));
    }
    for (projected_dir, content) in staged {
        let files = BTreeMap::from([(String::from("SKILL.md"), content)]);
        let tree = PackageTree { root: projected_dir, files: &files, programs: BTreeSet::new() };
        write_tree(&tree, hardening, |_| Ok(())).map_err(SkillProjectionError::FilesUnwritten)?;
    }
    Ok(())
}

impl PackagesDb {
    /// Projects every live skill of `snapshot` using this ledger's write hardening.
    pub fn project_skills(&self, snapshot: &ExtensionRuntimeSnapshotV1) -> Result<(), SkillProjectionError> {
        project_skills(snapshot, self.hardening.as_ref())
    }

    /// Commits a package's files, optional config/secrets, and ledger row in one transaction and one
    /// order: begin prepared tx -> write package/runtime trees -> stage sealed secrets & commit
    /// SQLite rows -> return [`CommittedTx`] (whose [`finish`](Self::finish) sweeps old trees).
    /// Any failure rolls back the prepared transaction and sweeps unreferenced trees and staged
    /// files/secrets without touching prior committed rows.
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
        let written = trees
            .iter()
            .try_for_each(|tree| write_tree(tree, self.hardening.as_ref(), &mut make_executable))
            .map_err(PackageCommitError::FilesUnwritten);
        let committed = written.and_then(|()| {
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
            self.collect_garbage().ok();
        }
        committed
    }
}
