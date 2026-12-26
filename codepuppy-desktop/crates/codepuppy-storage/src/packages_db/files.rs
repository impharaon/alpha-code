//! Durable package-tree writes, skill projection, and single-transaction file+row commits (ADR-052).
//!
//! One order holds across every package install or update: stage package/runtime trees and sealed
//! secrets on disk, commit the ledger rows in one SQLite transaction, then publish and sweep old
//! trees on finish.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

use codepuppy_contracts::primitives::{MutationFailure, UtcTimestamp};
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};
use serde_json::Value;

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

/// Puts the text of every live skill where `snapshot` tells the engine to find it, before the engine
/// is told. Files beside it stay in the package. A package whose files are not there contributes
/// nothing to read and is left as it is.
pub fn project_skills(
    snapshot: &ExtensionRuntimeSnapshotV1,
    hardening: &dyn WriteHardening,
) -> Result<(), MutationFailure<StorageFailure>> {
    let text = |entry: &RuntimeEntry, field: &str| entry.entry.get(field).and_then(Value::as_str).map(str::to_owned);
    let sources = snapshot.packages.iter().flat_map(|package| {
        let live = package.entries.iter().filter(|entry| entry.live());
        let skills = live.filter(|entry| text(entry, "kind").as_deref() == Some("skill"));
        skills.map(|entry| text(entry, "sourcePath").map(|path| Path::new(&package.package_root).join(path)))
    });
    // The snapshot lists one directory for each live skill, in this same order.
    for (source, projected) in sources.zip(&snapshot.enabled_skill_dirs) {
        let Some(source) = source else { continue };
        let Ok(RawReadOutcome::Bytes(content)) = read_raw(&source) else { continue };
        let files = BTreeMap::from([(String::from("SKILL.md"), content)]);
        let tree = PackageTree { root: PathBuf::from(&projected.dir), files: &files, programs: BTreeSet::new() };
        write_tree(&tree, hardening, |_| Ok(()))?;
    }
    Ok(())
}

impl PackagesDb {
    /// Projects every live skill of `snapshot` using this ledger's write hardening.
    pub fn project_skills(&self, snapshot: &ExtensionRuntimeSnapshotV1) -> Result<(), MutationFailure<StorageFailure>> {
        project_skills(snapshot, self.hardening.as_ref())
    }

    /// Commits a package's files, optional config/secrets, and ledger row in one transaction and one
    /// order: begin prepared tx -> write package/runtime trees -> stage sealed secrets & commit
    /// SQLite rows -> return [`CommittedTx`] (whose [`finish`](Self::finish) sweeps old trees).
    /// Any failure rolls back the prepared transaction and removes staged files/secrets without
    /// touching prior committed rows.
    pub fn commit_package_files(
        &self,
        install: &PackageInstall,
        trees: &[PackageTree<'_>],
        config: Option<&PackageConfig>,
        mut make_executable: impl FnMut(&Path) -> io::Result<()>,
        at: UtcTimestamp,
    ) -> Result<CommittedTx, PackageCommitError> {
        let prepared = self.begin(TxOp::Install, at)?;
        let written = trees
            .iter()
            .try_for_each(|tree| write_tree(tree, self.hardening.as_ref(), &mut make_executable))
            .map_err(PackageCommitError::FilesUnwritten);
        let committed = written.and_then(|()| {
            self.install_package_with_config_tx(&prepared, install, config, at).map_err(PackageCommitError::Ledger)
        });
        if committed.is_err() {
            self.abort(&prepared, at).ok();
        }
        committed
    }
}
