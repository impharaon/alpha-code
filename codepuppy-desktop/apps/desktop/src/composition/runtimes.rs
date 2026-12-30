//! The two large parts the application fetches, as the page 运行环境 has them: the office program that converts
//! documents, and the model that writes down speech. They are pinned files of the installation. What is fetched here
//! is what an engine would fetch when it first needs it, with the same checks, and it lies in the same place.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_engine::sidecar_wire::PinnedFileFailure;
use codepuppy_platform::assets::AssetFault;
use codepuppy_platform::own_files;
use codepuppy_settings::runtimes::{Declared, FetchEnd, OnDisk, RuntimeFailure, RuntimeFetch, RuntimeId, RuntimesPort};
use codepuppy_storage::relative_path;

use super::documents::{UnpackedOffice, office_file, unpacked_office};
use super::pinned_files::{NotThere, PinnedFile, PinnedFiles};
use super::production::Watched;
use super::services::platform_of;
use crate::runtime::Crew;

/// How the identities of the model's versions begin.
const SPEECH_MODEL: &str = "speech-model/any/sensevoice-";

/// The two for the engines of one data root.
pub(super) struct PinnedRuntimes {
    files: Arc<PinnedFiles>,
    /// The folder everything the installation carries lies in.
    resources: PathBuf,
    /// Where the documents are made, below which the office program is unpacked.
    documents: PathBuf,
    /// What the unpacked programs take. One of them is some thousand files, and stays as it is.
    measured: Mutex<HashMap<PathBuf, u64>>,
    crew: Crew,
}

impl PinnedRuntimes {
    pub fn of(files: &Arc<PinnedFiles>, resources: &Path, layout: &ResolvedDataLayout, crew: Crew) -> Self {
        Self {
            files: Arc::clone(files),
            resources: resources.to_path_buf(),
            documents: layout.root().join(relative_path(LayoutKey::DocumentRuntime)),
            measured: Mutex::default(),
            crew,
        }
    }

    fn on_disk(&self, id: RuntimeId, file: &PinnedFile) -> Result<OnDisk, AssetFault> {
        let unpacked = match id {
            RuntimeId::Documents => unpacked_office(&self.documents, file)?,
            RuntimeId::Speech => UnpackedOffice::None,
        };
        Ok(match unpacked {
            UnpackedOffice::Whole(folder) => {
                let archive = self.files.place_of(file).map_or(0, |place| own_files::bytes_of(&place));
                OnDisk::Whole(archive + self.measured(folder))
            }
            // The engine unpacks and tries it out when it first needs it; there is nothing left to do for the user.
            _ if self.files.is_whole(file)? => OnDisk::Whole(file.bytes),
            UnpackedOffice::Other(version) => OnDisk::Older(version),
            UnpackedOffice::None => OnDisk::Nothing,
        })
    }

    fn measured(&self, folder: PathBuf) -> u64 {
        let mut measured = self.measured.lock().unwrap_or_else(PoisonError::into_inner);
        *measured.entry(folder).or_insert_with_key(|folder| own_files::bytes_of(folder))
    }
}

/// The file of `id` among the `files` the installation with `resources` pins.
fn file_of(id: RuntimeId, files: Vec<PinnedFile>, resources: &Path) -> Option<PinnedFile> {
    match id {
        RuntimeId::Documents => office_file(files, platform_of(resources)?),
        RuntimeId::Speech => files.into_iter().find(|file| file.id.as_str().starts_with(SPEECH_MODEL)),
    }
}

/// Has it brought, for as long as somebody wants it.
fn bring(files: &Arc<PinnedFiles>, resources: &Path, fetch: &RuntimeFetch) -> FetchEnd {
    let Some(file) = files.listed().and_then(|files| file_of(fetch.id(), files, resources)) else {
        return FetchEnd::Failed(RuntimeFailure::NotDeclared);
    };
    let here = Cell::new(0);
    match files.ensure(&file.id, &|| fetch.goes_on(here.get()), &mut |received, _| here.set(received)) {
        Ok(_) => FetchEnd::There,
        Err(NotThere { failure: None, .. }) => FetchEnd::Stopped,
        Err(NotThere { failure: Some(failure), .. }) => FetchEnd::Failed(match failure {
            PinnedFileFailure::Connect { .. } | PinnedFileFailure::Resolution { .. } => RuntimeFailure::Unreachable,
            PinnedFileFailure::Timeout { .. } => RuntimeFailure::TimedOut,
            PinnedFileFailure::Http { status, .. } => RuntimeFailure::Refused(status),
            PinnedFileFailure::Integrity { .. } => RuntimeFailure::OtherContent,
            PinnedFileFailure::Disk { .. } => RuntimeFailure::Disk,
            PinnedFileFailure::Other { .. } => RuntimeFailure::NotDeclared,
        }),
    }
}

impl RuntimesPort for PinnedRuntimes {
    fn look(&self, id: RuntimeId) -> Option<(Declared, OnDisk)> {
        let Ok(files) = self.files.read_list() else { return Some((Declared::default(), OnDisk::Unread)) };
        let file = file_of(id, files?, &self.resources)?;
        let on_disk = self.on_disk(id, &file).unwrap_or(OnDisk::Unread);
        Some((Declared { version: file.version, bytes: file.bytes }, on_disk))
    }

    fn fetch(&self, fetch: RuntimeFetch) {
        let (files, resources) = (Arc::clone(&self.files), self.resources.clone());
        let bring = move || {
            let end = bring(&files, &resources, &fetch);
            fetch.ends(end);
        };
        // Where nobody can, `fetch` goes with it: it is not on its way then, and the user can press again.
        self.crew.begin(bring, |_| ());
    }

    fn reset(&self) {
        self.measured.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }

    fn stop_and_wait(&self, wait: Duration) -> bool {
        self.reset();
        self.files.stop_and_wait(Instant::now() + wait)
    }
}

/// Counts a look at the disk on the thread that draws.
impl RuntimesPort for Watched<dyn RuntimesPort> {
    fn look(&self, id: RuntimeId) -> Option<(Declared, OnDisk)> {
        self.diagnostics.frame().note_blocking();
        self.seam.look(id)
    }

    fn fetch(&self, fetch: RuntimeFetch) {
        self.seam.fetch(fetch);
    }

    fn reset(&self) {
        self.seam.reset();
    }

    fn stop_and_wait(&self, wait: Duration) -> bool {
        self.seam.stop_and_wait(wait)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[path = "../../../../tests/unit/runtimes.rs"]
mod tests;
