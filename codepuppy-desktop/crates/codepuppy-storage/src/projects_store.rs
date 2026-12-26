//! The projects the user opened, which every fence to come is made from (`LayoutKey::Workspaces`). Only the
//! host writes the document; no fence opens its place.

use std::sync::{Arc, Mutex, PoisonError};

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};
use codepuppy_workspace::{OpenedProjects, ProjectChange};

use crate::domain_stores::DocumentFile;
use crate::io::WriteHardening;

#[derive(Clone, Debug)]
pub struct ProjectsFileStore {
    file: DocumentFile,
    /// Held from the read of the document to its commit.
    changing: Arc<Mutex<()>>,
}

impl ProjectsFileStore {
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        Self { file: DocumentFile::new(layout.path(LayoutKey::Workspaces), hardening), changing: Arc::default() }
    }

    /// The projects on record: none before the first, and none of a document that is broken. That one is
    /// replaced with the next change, as the released client does: what the user opens next is on record again.
    pub fn read(&self) -> Result<OpenedProjects, StorageFailure> {
        Ok(match self.file.read()? {
            RawReadOutcome::Missing => OpenedProjects::default(),
            RawReadOutcome::Bytes(bytes) => OpenedProjects::decode(&bytes).unwrap_or_default(),
        })
    }

    /// Puts `changes` on record. Nothing is written when they change nothing.
    pub fn store(&self, changes: &[ProjectChange]) -> Result<(), MutationFailure<StorageFailure>> {
        let _changing = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
        let before = self.read().map_err(MutationFailure::definite)?;
        let mut projects = before.clone();
        changes.iter().for_each(|change| projects.apply(change));
        if projects == before {
            return Ok(());
        }
        let bytes = projects.encode().map_err(|_| MutationFailure::definite(StorageFailure::Other))?;
        self.file.commit(&bytes)
    }

    /// The folders on record, the one opened last first. A record that cannot be read has none.
    pub fn folders(&self) -> Vec<CanonicalDirectory> {
        self.read().map(|projects| projects.folders().to_vec()).unwrap_or_default()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::test_support::root;

    #[test]
    fn the_projects_are_there_for_the_next_run_and_a_broken_record_does_not_stay_in_the_way() {
        let (root, layout, hardening) = root("projects");
        let store = ProjectsFileStore::new(&layout, hardening.clone());
        let folder = |path: &str| CanonicalDirectory::new(path).unwrap();
        store.store(&[ProjectChange::Closed(folder("/work/a"))]).unwrap();
        assert!(store.folders().is_empty() && !root.0.join("state").exists(), "nothing changed, nothing is made");
        store.store(&["/work/a", "/work/b"].map(|path| ProjectChange::Opened(folder(path)))).unwrap();
        let next = ProjectsFileStore::new(&layout, hardening);
        assert_eq!(next.folders(), [folder("/work/b"), folder("/work/a")]);

        std::fs::write(layout.path(LayoutKey::Workspaces), "{").unwrap();
        assert!(next.folders().is_empty());
        next.store(&[ProjectChange::Opened(folder("/work/b"))]).unwrap();
        assert_eq!(store.folders(), [folder("/work/b")]);
    }
}
