//! The pinned files of an engine installation: the large runtimes and models its connectors need,
//! each named by the manifest the installation ships and kept in the data root's
//! `runtimes/pinned-files/<id>/`, where the shipping desktop delivers them too.
//!
//! An engine is told that a file is there only after its bytes were checked against the manifest.
//! Nothing is fetched: a file that was not delivered to this computer is said to be missing.

use std::path::{Path, PathBuf};

use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::storage::RawReadOutcome;
use codepuppy_engine::sidecar_wire::{PinnedFileFailure, PinnedFileIntegrityRecord, PinnedFileKey, PinnedFileResult};
use codepuppy_platform::{ContainmentError, digest_contained_file};
use codepuppy_storage::read_raw;
use serde::Deserialize;

/// The manifest's name beside the engine's entry.
pub const PINNED_FILES_MANIFEST: &str = "pinned-files.json";

/// The members of the manifest this host uses.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    schema_version: u32,
    files: Vec<PinnedFile>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PinnedFile {
    id: String,
    origin_url: String,
    sha256: String,
    bytes: u64,
}

/// Where the pinned files of one data root are named and kept.
#[derive(Clone, Debug)]
pub struct PinnedFiles {
    manifest: PathBuf,
    delivered: PathBuf,
}

/// The file name `segment` of an address stands for; `None` when it is not one plain name.
fn file_name(segment: &str) -> Option<String> {
    let mut parts = segment.split('%');
    let mut name = parts.next()?.as_bytes().to_vec();
    for part in parts {
        name.push(u8::from_str_radix(part.get(..2)?, 16).ok()?);
        name.extend_from_slice(part.get(2..)?.as_bytes());
    }
    let name = String::from_utf8(name).ok()?;
    let plain = !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0']);
    plain.then_some(name)
}

impl PinnedFile {
    /// Its path below the folder pinned files are kept in.
    fn path(&self) -> Option<PathBuf> {
        let name = file_name(self.origin_url.rsplit('/').next()?)?;
        Some(Path::new(&self.id).join(name))
    }
}

impl PinnedFiles {
    /// `manifest` names the files; `delivered` is the folder they are kept in. Reads nothing yet.
    pub const fn new(manifest: PathBuf, delivered: PathBuf) -> Self {
        Self { manifest, delivered }
    }

    fn named(&self, key: &PinnedFileKey) -> Result<PinnedFile, (PinnedFileFailure, &'static str)> {
        let unknown = |detail| (PinnedFileFailure::Resolution, detail);
        let bytes = match read_raw(&self.manifest) {
            Ok(RawReadOutcome::Bytes(bytes)) => bytes,
            Ok(RawReadOutcome::Missing) => return Err(unknown("this installation pins no files")),
            Err(_) => return Err((PinnedFileFailure::Disk, "the pinned file manifest cannot be read")),
        };
        let manifest: Manifest =
            serde_json::from_slice(&bytes).map_err(|_| unknown("the pinned file manifest is not valid"))?;
        if manifest.schema_version != 1 {
            return Err(unknown("the pinned file manifest is of another version"));
        }
        manifest.files.into_iter().find(|file| file.id == key.as_str()).ok_or(unknown("unknown pinned file"))
    }

    fn verified(&self, key: &PinnedFileKey) -> Result<PinnedFileIntegrityRecord, (PinnedFileFailure, &'static str)> {
        let file = self.named(key)?;
        let invalid = (PinnedFileFailure::Resolution, "the pinned file manifest is not valid");
        let record = PinnedFileIntegrityRecord {
            logical_key: key.clone(),
            sha256: Sha256Digest::parse_hex(&file.sha256).map_err(|_| invalid)?,
            size_bytes: file.bytes,
        };
        let found = digest_contained_file(&self.delivered, &file.path().ok_or(invalid)?);
        let (bytes, sha256) = found.map_err(|error| match error {
            ContainmentError::Missing => {
                (PinnedFileFailure::Resolution, "the pinned file was not delivered to this computer")
            }
            ContainmentError::Outside | ContainmentError::NotAFile | ContainmentError::Io(_) => {
                (PinnedFileFailure::Disk, "the pinned file cannot be read")
            }
        })?;
        record
            .verify(&sha256, bytes)
            .map_err(|_| (PinnedFileFailure::Integrity, "the delivered file is not the one the installation pins"))?;
        Ok(record)
    }

    /// The pinned file `key`, checked byte for byte now, or why there is none. Reads all of it.
    pub fn deliver(&self, key: &PinnedFileKey) -> PinnedFileResult {
        match self.verified(key) {
            Ok(record) => PinnedFileResult::Delivered { record },
            Err((failure, detail)) => PinnedFileResult::Failed { failure, detail: detail.to_owned() },
        }
    }
}
