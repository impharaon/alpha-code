//! Where the tools of the user write in the fences of this data root, and what installations were given there
//! (`LayoutKey::WriteLocations`). Only the host writes the document; no fence opens its place.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};
use codepuppy_permissions::write_locations::WriteLocations;

use crate::io::{WriteHardening, read_raw, write_durable};

/// Held from the read of the document to its commit, by every fence that is made at the same time: each binds what it
/// is the first to see.
static CHANGING: Mutex<()> = Mutex::new(());

#[derive(Clone)]
pub struct WriteLocationsStore {
    path: PathBuf,
    hardening: Arc<dyn WriteHardening>,
}

impl std::fmt::Debug for WriteLocationsStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WriteLocationsStore").field("path", &self.path).finish_non_exhaustive()
    }
}

impl WriteLocationsStore {
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        Self { path: layout.path(LayoutKey::WriteLocations).to_path_buf(), hardening }
    }

    /// What is on record: nothing before the first, and of a document that is broken no more than that anything may have
    /// been open. That one is replaced with the next change.
    pub fn read(&self) -> Result<WriteLocations, StorageFailure> {
        Ok(match read_raw(&self.path)? {
            RawReadOutcome::Missing => WriteLocations::default(),
            RawReadOutcome::Bytes(bytes) => {
                serde_json::from_slice(&bytes).unwrap_or_else(|_| WriteLocations::unknown())
            }
        })
    }

    /// Has `change` change what is on record. Returns what it says, and whether everything is on record now. Nothing is
    /// written when it changes nothing, and nothing is asked of it when the record cannot be read.
    pub fn change<T>(&self, change: impl FnOnce(&mut WriteLocations) -> T) -> Result<(T, bool), StorageFailure> {
        let _changing = CHANGING.lock().unwrap_or_else(PoisonError::into_inner);
        let before = self.read()?;
        let mut locations = before.clone();
        let said = change(&mut locations);
        Ok((said, locations == before || self.commit(&locations)))
    }

    /// Has `change` change what is on record, returning the write failure if the updated record could not be
    /// confirmed on disk. Nothing is written when `change` changes nothing.
    pub fn update<T>(
        &self,
        change: impl FnOnce(&mut WriteLocations) -> T,
    ) -> Result<T, MutationFailure<StorageFailure>> {
        let _changing = CHANGING.lock().unwrap_or_else(PoisonError::into_inner);
        let before = self.read().map_err(MutationFailure::definite)?;
        let mut locations = before.clone();
        let said = change(&mut locations);
        if locations == before {
            return Ok(said);
        }
        let bytes = serde_json::to_vec(&locations).map_err(|_| MutationFailure::definite(StorageFailure::Other))?;
        let written = write_durable(&self.path, &bytes, Confidentiality::Ordinary, self.hardening.as_ref());
        match self.read() {
            Ok(kept) if kept == locations => Ok(said),
            Ok(_) => Err(written.err().unwrap_or_else(|| MutationFailure::definite(StorageFailure::Other))),
            Err(unread) => Err(written.err().unwrap_or_else(|| MutationFailure::definite(unread))),
        }
    }

    fn commit(&self, locations: &WriteLocations) -> bool {
        serde_json::to_vec(locations).is_ok_and(|bytes| {
            write_durable(&self.path, &bytes, Confidentiality::Ordinary, self.hardening.as_ref()).is_ok()
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::test_support::root;

    #[test]
    fn what_is_on_record_is_there_for_the_next_fence_and_a_change_says_whether_it_is() {
        let (root, layout, hardening) = root("write-locations");
        let store = WriteLocationsStore::new(&layout, hardening.clone());
        let path = layout.path(LayoutKey::WriteLocations);
        assert_eq!(store.change(|known| known.programs().len()), Ok((0, true)));
        assert!(!path.exists(), "nothing changed, nothing is made");
        assert_eq!(store.change(|known| known.find_programs_in("/u/bin".into())), Ok(((), true)));
        let next = WriteLocationsStore::new(&layout, hardening);
        assert_eq!(next.read().unwrap().programs(), ["/u/bin"]);

        std::fs::write(path, "{").unwrap();
        assert_eq!(next.read(), Ok(WriteLocations::unknown()));
        assert_eq!(next.change(|known| known.find_programs_in("/u/other".into())), Ok(((), true)));
        let known = store.read().unwrap();
        assert_eq!(known.programs(), ["/u/other"]);
        assert_eq!(known.were_open(), WriteLocations::unknown().were_open(), "nobody knows more by that");

        // Where there is something else in its place, nobody knows what was on record, and none may count on it.
        std::fs::remove_file(path).unwrap();
        std::fs::create_dir(path).unwrap();
        assert_eq!(next.read(), Err(StorageFailure::NotAFile));
        assert_eq!(next.change(|known| known.programs().len()), Err(StorageFailure::NotAFile));
        drop(root);
    }
}
