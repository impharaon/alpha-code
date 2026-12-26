//! The folder of a cloud run in the project it was ordered for (`.codepuppy/runs/<job>`): the task, what the
//! cloud said at its end, the files it made and the record of them, as the released client keeps them
//! (`packages/ui-mac/src/main/artifact-manifest.ts`, `codepuppy-workdir.ts`).

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::Path;
use std::sync::Arc;

use codepuppy_cloud::delivery::{
    AdoptResult, DiskFailure, FileSpec, MarkResult, ObservedFile, PlaceResult, RunFolderPort,
};
use codepuppy_contracts::primitives::{Sha256Digest, UtcTimestamp};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::output::{OutputRefusal, ProjectFolder};
use crate::release_manifest::parse_rfc3339;
use crate::system::new_file::{FreeLinkPort, SystemFreeLink, put_where_free_via};

const RUNS: &str = ".codepuppy/runs";
const RECORD: &str = "artifacts.json";
const FILES: &str = "artifacts";
/// Version of the record this build reads and writes.
const RECORD_VERSION: u32 = 1;
/// Largest record that is read, and how many files and folders are listed below one run.
const MAX_RECORD_BYTES: u64 = 4 * 1024 * 1024;
const MAX_LISTED: usize = 1_000;

/// What is known of a saved file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileState {
    /// It is the file whose digest the cloud gave.
    Verified,
    /// The cloud gave no digest to check it by.
    Unverified,
    /// It is not the file that was saved.
    Mismatch,
    /// It is gone.
    Missing,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecordWire {
    schema_version: u32,
    run_id: String,
    updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    origin: Option<OriginWire>,
    artifacts: Vec<EntryWire>,
}

/// The chat that ordered the run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct OriginWire {
    #[serde(rename = "sessionID")]
    session: String,
    #[serde(rename = "messageID", default, skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    #[serde(rename = "partID", default, skip_serializing_if = "Option::is_none")]
    part: Option<String>,
    #[serde(rename = "recordedAt")]
    recorded_at: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct EntryWire {
    descriptor: Value,
    local: LocalWire,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LocalWire {
    saved_path: String,
    downloaded_at: String,
    bytes_on_disk: u64,
    state: FileState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    verified_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    detected_mime: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    detector: Option<String>,
    #[serde(default)]
    warnings: Vec<String>,
}

impl EntryWire {
    fn id(&self) -> Option<&str> {
        self.descriptor.get("id")?.as_str()
    }
}

/// Whether the record may name `path`: a file below the folder of the files, and nothing hidden.
fn is_saved_path(path: &str) -> bool {
    let is_plain = |name: &str| !name.is_empty() && !name.starts_with('.');
    let mut names = path.split('/');
    let below = names.next() == Some(FILES) && path.contains('/') && path.len() <= 512;
    below && names.all(is_plain) && !path.contains(['\\', ':']) && !path.contains(char::is_control)
}

/// Whether `run` can be the name of the folder of a run.
fn is_run(run: &str) -> bool {
    let is_letter = |letter: u8| letter.is_ascii_alphanumeric() || matches!(letter, b'.' | b'_' | b'-');
    !run.starts_with('.') && (1..=128).contains(&run.len()) && run.bytes().all(is_letter)
}

/// The last part of what the cloud calls a file; `None` when that is no name of a file here.
fn file_name(name: &str) -> Option<String> {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default().trim();
    let is_name = !last.is_empty() && !last.starts_with('.') && last.len() <= 200;
    (is_name && !last.chars().any(|letter| letter.is_control() || letter == ':')).then(|| last.to_owned())
}

/// Two names that are one file where the case of a letter does not count.
fn folded(name: &str) -> String {
    name.to_lowercase()
}

/// A file to be saved.
#[derive(Clone, Copy, Debug)]
pub struct NewFile<'a> {
    /// What the cloud calls it.
    pub name: &'a str,
    /// Its id in the cloud.
    pub id: &'a str,
    pub descriptor: &'a Value,
    pub bytes: &'a [u8],
}

/// Classifies an [`io::ErrorKind`] into a domain [`DiskFailure`].
fn disk_failure_of_kind(kind: ErrorKind) -> DiskFailure {
    match kind {
        ErrorKind::StorageFull => DiskFailure::NoSpace,
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => DiskFailure::PermissionDenied,
        _ => DiskFailure::Other,
    }
}

/// Classifies an [`io::Error`] (including POSIX `ENOSPC`/`EDQUOT` raw errnos) into a domain [`DiskFailure`].
fn disk_failure_of_io(error: &io::Error) -> DiskFailure {
    #[cfg(unix)]
    if matches!(error.raw_os_error(), Some(28 | 69 | 122)) {
        return DiskFailure::NoSpace;
    }
    disk_failure_of_kind(error.kind())
}

/// Maps an [`OutputRefusal`] to a retryable [`DiskFailure`], returning `None` for non-disk refusals
/// (corrupt/foreign records, symlinks, non-files or paths outside the project).
pub fn disk_failure(error: &OutputRefusal) -> Option<DiskFailure> {
    match error {
        OutputRefusal::Io(ErrorKind::InvalidData) | OutputRefusal::Outside | OutputRefusal::NotAFile => None,
        OutputRefusal::Io(kind) => Some(disk_failure_of_kind(*kind)),
    }
}

/// Outcome of placing a new run artifact file via `put_where_free` without overwriting existing files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaceOutcome {
    /// Placed at a free path and committed to `artifacts.json`. Returns project-relative path.
    Saved(String),
    /// Another file, symlink, directory or artifact already occupies the path ("other content").
    Occupied,
}

/// The folder of one run, open for what the run made.
#[derive(Debug)]
pub struct RunFolder {
    project: ProjectFolder,
    below: String,
    record: RecordWire,
    /// Now, as the record writes a time.
    now: String,
    links: Arc<dyn FreeLinkPort>,
}

impl RunFolder {
    /// The folder of `run` in `project`. One whose record this build does not read is left alone.
    /// Opening performs no disk writes so an aborted or stale-account attempt leaves the project untouched.
    pub fn open(project: ProjectFolder, run: &str, now: String) -> Result<Self, OutputRefusal> {
        if !is_run(run) {
            return Err(OutputRefusal::Outside);
        }
        let below = format!("{RUNS}/{run}");
        let record = match read_record(&project, run) {
            Ok(Some(record)) => record,
            Ok(None) => RecordWire {
                schema_version: RECORD_VERSION,
                run_id: run.to_owned(),
                updated_at: now.clone(),
                origin: None,
                artifacts: Vec::new(),
            },
            Err(RecordReadError::Io(kind)) => return Err(OutputRefusal::Io(kind)),
            Err(RecordReadError::Unreadable) => return Err(OutputRefusal::Io(ErrorKind::InvalidData)),
        };
        Ok(Self { project, below, record, now, links: Arc::new(SystemFreeLink) })
    }

    #[cfg(test)]
    fn with_links(mut self, links: Arc<dyn FreeLinkPort>) -> Self {
        self.links = links;
        self
    }

    /// Ensures `.codepuppy/.gitignore` exists before any authorized write lands in the project.
    fn ensure_ignored(&self) -> Result<(), OutputRefusal> {
        let ignored = self.project.output(".codepuppy/.gitignore")?;
        if ignored.path().exists() {
            return Ok(());
        }
        let parent = ignored.path().parent().ok_or(OutputRefusal::Outside)?;
        fs::create_dir_all(parent)?;
        let ignored = self.project.output(".codepuppy/.gitignore")?;
        match put_where_free_via(
            ignored.path(),
            |_, mut file| {
                file.write_all(b"*\n")?;
                file.sync_all()
            },
            self.links.as_ref(),
        ) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    /// Says which chat ordered the run. The first one stays.
    pub fn ordered_by(&mut self, session: &str) {
        let recorded_at = self.now.clone();
        let origin = OriginWire { session: session.to_owned(), message: None, part: None, recorded_at };
        self.record.origin.get_or_insert(origin);
    }

    /// Natural run-relative path for `(id, name)` before disambiguation.
    pub fn natural_path(&self, id: &str, name: &str) -> String {
        let named = file_name(name).unwrap_or_else(|| format!("artifact-{id}"));
        format!("{FILES}/{named}")
    }

    /// Project-relative path for a run-relative `saved_path`.
    pub fn full_path(&self, saved_path: &str) -> String {
        format!("{}/{saved_path}", self.below)
    }

    /// Writes the document `name` of the run: the task, or what the cloud said at its end.
    pub fn write(&self, name: &str, document: &Value) -> Result<(), OutputRefusal> {
        self.ensure_ignored()?;
        let mut bytes = serde_json::to_vec_pretty(document).map_err(io::Error::other)?;
        bytes.push(b'\n');
        self.project.output(&format!("{}/{name}", self.below))?.write(&bytes)
    }

    /// Read-only inspection of `id` comparing what `artifacts.json` recorded and what is actually on
    /// disk (by content digest and byte length), plus an optional planned/natural path from `codepuppy-cloud`.
    /// Distinguishes "other content" (`Occupied`) from local read failures (`ReadFailed`).
    pub fn inspect(&self, id: &str, planned_path: Option<&str>) -> ObservedFile {
        if let Some(entry) = self.record.artifacts.iter().find(|entry| entry.id() == Some(id)) {
            let saved_path = entry.local.saved_path.clone();
            let full = self.full_path(&saved_path);
            let output = match self.project.output(&full) {
                Ok(output) => output,
                Err(OutputRefusal::Outside | OutputRefusal::NotAFile) => {
                    return ObservedFile::Occupied { saved_path };
                }
                Err(OutputRefusal::Io(kind)) => {
                    return ObservedFile::ReadFailed { saved_path, failure: disk_failure_of_kind(kind) };
                }
            };
            return match fs::read(output.path()) {
                Err(error) if error.kind() == ErrorKind::NotFound => ObservedFile::RecordedMissing { saved_path },
                Err(error) if error.kind() == ErrorKind::IsADirectory => ObservedFile::Occupied { saved_path },
                Err(error) => ObservedFile::ReadFailed { saved_path, failure: disk_failure_of_io(&error) },
                Ok(bytes) => {
                    let actual_sha256 = Sha256Digest::hash_bytes(&bytes);
                    let actual_len = bytes.len() as u64;
                    let intact = match entry.local.verified_sha256.as_deref() {
                        Some(recorded) => recorded == actual_sha256.to_hex() && actual_len == entry.local.bytes_on_disk,
                        None => entry.local.state != FileState::Mismatch && actual_len == entry.local.bytes_on_disk,
                    };
                    if intact {
                        ObservedFile::RecordedIntact { saved_path, sha256: actual_sha256, bytes: actual_len }
                    } else {
                        ObservedFile::RecordedModified { saved_path }
                    }
                }
            };
        }
        if let Some(saved_path) = planned_path {
            if !is_saved_path(saved_path) || self.owned_by_other(id, saved_path) {
                return ObservedFile::Occupied { saved_path: saved_path.to_owned() };
            }
            let full = self.full_path(saved_path);
            let output = match self.project.output(&full) {
                Ok(output) => output,
                Err(OutputRefusal::Outside | OutputRefusal::NotAFile) => {
                    return ObservedFile::Occupied { saved_path: saved_path.to_owned() };
                }
                Err(OutputRefusal::Io(kind)) => {
                    return ObservedFile::ReadFailed {
                        saved_path: saved_path.to_owned(),
                        failure: disk_failure_of_kind(kind),
                    };
                }
            };
            return match fs::read(output.path()) {
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    ObservedFile::PlannedAbsent { saved_path: saved_path.to_owned() }
                }
                Err(error) if error.kind() == ErrorKind::IsADirectory => {
                    ObservedFile::Occupied { saved_path: saved_path.to_owned() }
                }
                Err(error) => {
                    ObservedFile::ReadFailed { saved_path: saved_path.to_owned(), failure: disk_failure_of_io(&error) }
                }
                Ok(bytes) => ObservedFile::PlannedPresent {
                    saved_path: saved_path.to_owned(),
                    actual_sha256: Sha256Digest::hash_bytes(&bytes),
                    bytes: bytes.len() as u64,
                },
            };
        }
        ObservedFile::Absent
    }

    fn owned_by_other(&self, id: &str, saved_path: &str) -> bool {
        let key = folded(saved_path);
        self.record.artifacts.iter().any(|entry| entry.id() != Some(id) && folded(&entry.local.saved_path) == key)
    }

    /// Where in the project the file `id` is saved, as long as it still is what was saved.
    pub fn saved(&self, id: &str) -> Option<String> {
        match self.inspect(id, None) {
            ObservedFile::RecordedIntact { saved_path, .. } => Some(self.full_path(&saved_path)),
            _ => None,
        }
    }

    /// A path that nothing has yet: with `name`, or `id` before that, or a number besides, avoiding
    /// manifest entries, `reserved` planned paths and anything already on disk.
    pub fn choose_free_path(&self, id: &str, name: &str, reserved: &[String]) -> Result<String, OutputRefusal> {
        let named = file_name(name).unwrap_or_else(|| format!("artifact-{id}"));
        let mut taken: BTreeSet<String> =
            self.record.artifacts.iter().map(|own| folded(&own.local.saved_path)).collect();
        taken.extend(reserved.iter().map(|path| folded(path)));
        let mut attempt = 1;
        let mut path = format!("{FILES}/{named}");
        loop {
            let full = self.full_path(&path);
            let occupied_on_disk = match self.project.output(&full) {
                Ok(output) => fs::symlink_metadata(output.path()).is_ok(),
                // Existing symlink or non-file at this name counts as occupied; pick another free name.
                Err(OutputRefusal::Outside | OutputRefusal::NotAFile) => true,
                Err(error) => return Err(error),
            };
            if !taken.contains(&folded(&path)) && !occupied_on_disk {
                return Ok(path);
            }
            let number = if attempt == 1 { String::new() } else { format!("{attempt}-") };
            path = format!("{FILES}/{id}-{number}{named}");
            attempt += 1;
        }
    }

    fn upsert_entry(&mut self, id: &str, entry: EntryWire) {
        match self.record.artifacts.iter().position(|existing| existing.id() == Some(id)) {
            Some(known) => self.record.artifacts[known] = entry,
            None => self.record.artifacts.push(entry),
        }
    }

    fn entry_wire(
        &self,
        saved_path: String,
        descriptor: &Value,
        digest: Sha256Digest,
        bytes_on_disk: u64,
    ) -> EntryWire {
        let digest_hex = digest.to_hex();
        let announced = descriptor.get("sha256").and_then(Value::as_str);
        EntryWire {
            descriptor: descriptor.clone(),
            local: LocalWire {
                saved_path,
                downloaded_at: self.now.clone(),
                bytes_on_disk,
                state: if announced == Some(digest_hex.as_str()) { FileState::Verified } else { FileState::Unverified },
                verified_sha256: Some(digest_hex),
                detected_mime: None,
                detector: None,
                warnings: Vec::new(),
            },
        }
    }

    /// Places `file` at `saved_path` ONLY when that path is free (`put_where_free_via`), never
    /// overwriting an existing file, and commits the manifest immediately after.
    pub fn place_new(&mut self, saved_path: &str, file: NewFile<'_>) -> Result<PlaceOutcome, OutputRefusal> {
        if !is_saved_path(saved_path) {
            return Err(OutputRefusal::Outside);
        }
        if self.owned_by_other(file.id, saved_path) {
            return Ok(PlaceOutcome::Occupied);
        }
        let path = self.full_path(saved_path);
        let output = match self.project.output(&path) {
            Ok(output) => output,
            Err(OutputRefusal::Outside | OutputRefusal::NotAFile) => return Ok(PlaceOutcome::Occupied),
            Err(error) => return Err(error),
        };
        self.ensure_ignored()?;
        let parent = output.path().parent().ok_or(OutputRefusal::Outside)?;
        fs::create_dir_all(parent)?;
        let output = match self.project.output(&path) {
            Ok(output) => output,
            Err(OutputRefusal::Outside | OutputRefusal::NotAFile) => return Ok(PlaceOutcome::Occupied),
            Err(error) => return Err(error),
        };
        let mut refusal: Option<OutputRefusal> = None;
        let placed = put_where_free_via(
            output.path(),
            |_, mut handle| {
                handle.write_all(file.bytes)?;
                handle.sync_all()?;
                if let Err(err) = self.project.output(&path) {
                    refusal = Some(err);
                    return Err(io::Error::from(ErrorKind::PermissionDenied));
                }
                Ok(())
            },
            self.links.as_ref(),
        );
        if let Some(err) = refusal {
            return match err {
                OutputRefusal::Outside | OutputRefusal::NotAFile => Ok(PlaceOutcome::Occupied),
                other => Err(other),
            };
        }
        match placed {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => return Ok(PlaceOutcome::Occupied),
            Err(error) => return Err(error.into()),
        }
        let digest = Sha256Digest::hash_bytes(file.bytes);
        let entry = self.entry_wire(saved_path.to_owned(), file.descriptor, digest, file.bytes.len() as u64);
        self.upsert_entry(file.id, entry);
        // At once: a file that is there is on record, whatever becomes of the next one.
        self.close()?;
        Ok(PlaceOutcome::Saved(path))
    }

    /// Registers an already-landed file at `saved_path` into `artifacts.json` after verifying its bytes
    /// on disk still match `expected_sha256` and `expected_bytes` (kill recovery before manifest commit).
    /// Distinguishes "other content", "could not read" and "could not write".
    pub fn adopt_existing(
        &mut self,
        saved_path: &str,
        id: &str,
        descriptor: &Value,
        expected_sha256: Sha256Digest,
        expected_bytes: u64,
    ) -> AdoptResult {
        if !is_saved_path(saved_path) || self.owned_by_other(id, saved_path) {
            return AdoptResult::OtherContent;
        }
        let path = self.full_path(saved_path);
        let output = match self.project.output(&path) {
            Ok(output) => output,
            Err(OutputRefusal::Outside | OutputRefusal::NotAFile) => return AdoptResult::OtherContent,
            Err(OutputRefusal::Io(kind)) => return AdoptResult::ReadFailed(disk_failure_of_kind(kind)),
        };
        let bytes = match fs::read(output.path()) {
            Ok(bytes) => bytes,
            Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::IsADirectory) => {
                return AdoptResult::OtherContent;
            }
            Err(error) => return AdoptResult::ReadFailed(disk_failure_of_io(&error)),
        };
        if bytes.len() as u64 != expected_bytes || Sha256Digest::hash_bytes(&bytes) != expected_sha256 {
            return AdoptResult::OtherContent;
        }
        let entry = self.entry_wire(saved_path.to_owned(), descriptor, expected_sha256, expected_bytes);
        self.upsert_entry(id, entry);
        if let Err(error) = self.close() {
            return AdoptResult::WriteFailed(disk_failure(&error).unwrap_or(DiskFailure::Other));
        }
        AdoptResult::Adopted(path)
    }

    /// Marks an already-recorded artifact whose disk file the user modified as `FileState::Mismatch` in
    /// `artifacts.json`, leaving the user's file on disk untouched.
    pub fn mark_modified(&mut self, id: &str) -> Result<Option<String>, OutputRefusal> {
        let Some(index) = self.record.artifacts.iter().position(|entry| entry.id() == Some(id)) else {
            return Ok(None);
        };
        let path = self.full_path(&self.record.artifacts[index].local.saved_path);
        if self.record.artifacts[index].local.state != FileState::Mismatch {
            self.record.artifacts[index].local.state = FileState::Mismatch;
            self.close()?;
        }
        Ok(Some(path))
    }

    /// Writes the record.
    pub fn close(&mut self) -> Result<(), OutputRefusal> {
        self.record.updated_at.clone_from(&self.now);
        let record = serde_json::to_value(&self.record).map_err(io::Error::other)?;
        self.write(RECORD, &record)
    }
}

impl RunFolderPort for RunFolder {
    fn natural_path(&self, id: &str, name: &str) -> String {
        Self::natural_path(self, id, name)
    }

    fn full_path(&self, saved_path: &str) -> String {
        Self::full_path(self, saved_path)
    }

    fn inspect(&self, id: &str, planned_path: Option<&str>) -> ObservedFile {
        Self::inspect(self, id, planned_path)
    }

    fn choose_free_path(&self, id: &str, name: &str, reserved: &[String]) -> Result<String, DiskFailure> {
        Self::choose_free_path(self, id, name, reserved)
            .map_err(|error| disk_failure(&error).unwrap_or(DiskFailure::Other))
    }

    fn place_new(&mut self, saved_path: &str, spec: FileSpec<'_>, bytes: &[u8]) -> PlaceResult {
        let file = NewFile { name: spec.name, id: spec.id, descriptor: spec.descriptor, bytes };
        match Self::place_new(self, saved_path, file) {
            Ok(PlaceOutcome::Saved(path)) => PlaceResult::Saved(path),
            Ok(PlaceOutcome::Occupied) => PlaceResult::Occupied,
            Err(error) => PlaceResult::WriteFailed(disk_failure(&error).unwrap_or(DiskFailure::Other)),
        }
    }

    fn adopt_existing(
        &mut self,
        saved_path: &str,
        spec: FileSpec<'_>,
        expected_sha256: Sha256Digest,
        expected_bytes: u64,
    ) -> AdoptResult {
        Self::adopt_existing(self, saved_path, spec.id, spec.descriptor, expected_sha256, expected_bytes)
    }

    fn mark_modified(&mut self, id: &str) -> MarkResult {
        match Self::mark_modified(self, id) {
            Ok(path) => MarkResult::Marked(path),
            Err(error) => MarkResult::WriteFailed(disk_failure(&error).unwrap_or(DiskFailure::Other)),
        }
    }

    fn close(&mut self) -> Result<(), DiskFailure> {
        Self::close(self).map_err(|error| disk_failure(&error).unwrap_or(DiskFailure::Other))
    }
}

/// Why the record of a run is not used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RecordReadError {
    Io(ErrorKind),
    Unreadable,
}

/// The record of `run`; `None` when it has none. A folder that was copied from another run has none of its own.
fn read_record(project: &ProjectFolder, run: &str) -> Result<Option<RecordWire>, RecordReadError> {
    let output = project.output(&format!("{RUNS}/{run}/{RECORD}")).map_err(|err| match err {
        OutputRefusal::Io(kind) => RecordReadError::Io(kind),
        OutputRefusal::Outside | OutputRefusal::NotAFile => RecordReadError::Unreadable,
    })?;
    match fs::metadata(output.path()) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(RecordReadError::Io(error.kind())),
        Ok(found) if found.len() <= MAX_RECORD_BYTES => {}
        Ok(_) => return Err(RecordReadError::Unreadable),
    }
    let bytes = fs::read(output.path()).map_err(|error| RecordReadError::Io(error.kind()))?;
    let record: RecordWire = serde_json::from_slice(&bytes).map_err(|_| RecordReadError::Unreadable)?;
    let is_sound = record.schema_version == RECORD_VERSION
        && record.run_id == run
        && record.artifacts.iter().all(|entry| entry.id().is_some() && is_saved_path(&entry.local.saved_path));
    if is_sound { Ok(Some(record)) } else { Err(RecordReadError::Unreadable) }
}

/// A file of a run, as it is now.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedFile {
    pub name: String,
    /// Its id in the cloud; `None` for a file that is on no record.
    pub id: Option<String>,
    /// Where it is in the project.
    pub path: String,
    pub bytes: Option<u64>,
    /// `None` for a file that is on no record.
    pub state: Option<FileState>,
}

/// One run with files in a project.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedRun {
    pub run: String,
    /// When something of it was saved last.
    pub updated_at: Option<UtcTimestamp>,
    pub session: Option<String>,
    pub files: Vec<SavedFile>,
    /// Whether its record can be read, or it has none.
    pub is_readable: bool,
}

/// The runs in `project`, the one that was saved last first.
pub fn saved_runs(project: &ProjectFolder) -> Result<Vec<SavedRun>, OutputRefusal> {
    let folder = project.output(&format!("{RUNS}/{RECORD}"))?;
    let listed = match folder.path().parent().map(fs::read_dir) {
        Some(Ok(listed)) => listed,
        Some(Err(error)) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Some(Err(error)) => return Err(error.into()),
        None => return Ok(Vec::new()),
    };
    let mut runs = Vec::new();
    for entry in listed.take(MAX_LISTED) {
        let entry = entry?;
        let Ok(run) = entry.file_name().into_string() else { continue };
        if is_run(&run) && entry.file_type()?.is_dir() {
            runs.push(saved_run(project, run, &entry.path()));
        }
    }
    runs.sort_by(|one, other| (other.updated_at, &one.run).cmp(&(one.updated_at, &other.run)));
    Ok(runs)
}

fn saved_run(project: &ProjectFolder, run: String, folder: &Path) -> SavedRun {
    let record = read_record(project, &run);
    let below = |path: &str| format!("{RUNS}/{run}/{path}");
    let on_disk = |path: &str| fs::symlink_metadata(folder.join(path)).ok().filter(fs::Metadata::is_file);
    let known = record.iter().flatten().flat_map(|record| &record.artifacts);
    let mut files: Vec<SavedFile> = known
        .map(|EntryWire { descriptor, local }| {
            let (bytes, state) = match on_disk(&local.saved_path).map(|file| file.len()) {
                None => (descriptor.get("size").and_then(Value::as_u64), FileState::Missing),
                Some(bytes) if bytes != local.bytes_on_disk => (Some(bytes), FileState::Mismatch),
                Some(bytes) if local.state == FileState::Missing => (Some(bytes), FileState::Unverified),
                Some(bytes) => (Some(bytes), local.state),
            };
            let named = descriptor.get("name").and_then(Value::as_str);
            let last = local.saved_path.rsplit('/').next().unwrap_or(&local.saved_path);
            SavedFile {
                name: named.unwrap_or(last).to_owned(),
                id: descriptor.get("id").and_then(Value::as_str).map(str::to_owned),
                path: below(&local.saved_path),
                bytes,
                state: Some(state),
            }
        })
        .collect();
    let recorded: BTreeSet<String> = files.iter().map(|file| file.path.clone()).collect();
    let mut open = vec![String::from(FILES)];
    let mut listed = 0;
    let mut others = Vec::new();
    while let Some(next) = open.pop() {
        for entry in fs::read_dir(folder.join(&next)).into_iter().flatten().flatten() {
            listed += 1;
            let (Ok(name), Ok(kind)) = (entry.file_name().into_string(), entry.file_type()) else { continue };
            let path = format!("{next}/{name}");
            if listed > MAX_LISTED || name.starts_with('.') {
                continue;
            }
            if kind.is_dir() {
                open.push(path);
            } else if kind.is_file() && !recorded.contains(&below(&path)) {
                let bytes = entry.metadata().ok().map(|file| file.len());
                others.push(SavedFile { name, id: None, path: below(&path), bytes, state: None });
            }
        }
    }
    others.sort_by(|one, other| one.path.cmp(&other.path));
    files.extend(others);
    let is_readable = record.is_ok();
    let record = record.ok().flatten();
    SavedRun {
        updated_at: record.as_ref().and_then(|record| parse_rfc3339(&record.updated_at)),
        session: record.and_then(|record| record.origin).map(|origin| origin.session),
        run,
        files,
        is_readable,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;

    const EARLY: &str = "2026-12-24T01:02:03.000Z";
    const LATE: &str = "2026-12-24T07:02:03.000Z";

    /// A project of its own, gone with the test.
    struct Place(ProjectFolder, std::path::PathBuf);

    impl Place {
        fn new(name: &str) -> Self {
            let place = std::env::temp_dir().join(format!("cp-runs-{name}-{}", std::process::id()));
            fs::remove_dir_all(&place).ok();
            fs::create_dir_all(&place).unwrap();
            Self(ProjectFolder::open(&place).unwrap(), place)
        }

        fn run(&self, run: &str, now: &str) -> RunFolder {
            RunFolder::open(self.0.clone(), run, now.to_owned()).unwrap()
        }

        fn path(&self, below: &str) -> std::path::PathBuf {
            self.1.join(below)
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.1).ok();
        }
    }

    fn descriptor(id: &str, name: &str, sha256: Option<&[u8]>) -> Value {
        let mut descriptor = json!({ "schemaVersion": 1, "id": id, "source": "cloud", "name": name, "size": 5 });
        if let Some(bytes) = sha256 {
            descriptor["sha256"] = json!(Sha256Digest::hash_bytes(bytes).to_hex());
        }
        descriptor
    }

    fn save(folder: &mut RunFolder, id: &str, name: &str, bytes: &[u8], announced: bool) -> String {
        use codepuppy_cloud::delivery::{DeliveryOrder, FileBytes, FileSpec, FileStep, deliver_file};

        let descriptor = descriptor(id, name, announced.then_some(bytes));
        let spec = FileSpec { id, name, descriptor: &descriptor };
        let source = if announced {
            FileBytes::Inline(bytes)
        } else {
            FileBytes::Fetch { announced_sha256: None, read: &|| Ok(bytes.to_vec()) }
        };
        match deliver_file(&DeliveryOrder::Local, folder, spec, source) {
            FileStep::Done(path) => path,
            other => panic!("deliver_file failed unexpectedly for {id}/{name}: {other:?}"),
        }
    }

    #[test]
    fn what_a_run_made_is_saved_with_a_record_the_released_client_reads() {
        let place = Place::new("saved");
        let mut folder = place.run("job_1", EARLY);
        folder.ordered_by("ses_1");
        folder.write("status.json", &json!({ "job_id": "job_1", "status": "completed" })).unwrap();
        assert_eq!(
            save(&mut folder, "art_a", "report.md", b"first", true),
            ".codepuppy/runs/job_1/artifacts/report.md"
        );
        // Two files of one name are two files, also where the case of a letter does not count.
        let other = save(&mut folder, "art_b", "sub/Report.md", b"other", false);
        assert_eq!(other, ".codepuppy/runs/job_1/artifacts/art_b-Report.md");
        // The same one again with the same content keeps its own place without rewriting or duplicating.
        assert_eq!(
            save(&mut folder, "art_a", "report.md", b"first", true),
            ".codepuppy/runs/job_1/artifacts/report.md"
        );
        // Already delivered intact -> delivering again with different cloud bytes never overwrites what landed.
        assert_eq!(
            save(&mut folder, "art_a", "report.md", b"again", true),
            ".codepuppy/runs/job_1/artifacts/report.md"
        );
        assert_eq!(fs::read(place.path(".codepuppy/runs/job_1/artifacts/report.md")).unwrap(), b"first");
        assert!(folder.saved("art_a").is_some() && folder.saved("art_c").is_none());
        assert_eq!(fs::read(place.path(".codepuppy/.gitignore")).unwrap(), b"*\n");

        let record: Value =
            serde_json::from_slice(&fs::read(place.path(".codepuppy/runs/job_1/artifacts.json")).unwrap()).unwrap();
        assert_eq!(record["origin"], json!({ "sessionID": "ses_1", "recordedAt": EARLY }));
        assert_eq!((&record["schemaVersion"], &record["runId"]), (&json!(1), &json!("job_1")));
        let first = &record["artifacts"][0]["local"];
        assert_eq!(
            (&first["savedPath"], &first["bytesOnDisk"], &first["state"], &first["warnings"]),
            (&json!("artifacts/report.md"), &json!(5), &json!("verified"), &json!([]))
        );
        assert_eq!(record["artifacts"][1]["local"]["state"], json!("unverified"));
    }

    /// The name that is made for a file can be taken as well, by a file of the run or by one of the user.
    #[test]
    fn a_name_that_is_taken_is_never_given_twice() {
        let place = Place::new("names");
        let mut folder = place.run("job_1", EARLY);
        let mine = place.path(".codepuppy/runs/job_1/artifacts/notes.md");
        fs::create_dir_all(mine.parent().unwrap()).unwrap();
        fs::write(&mine, b"mine").unwrap();
        let files: [(&str, &str, &[u8]); 6] = [
            ("art_1", "art_3-report.md", b"one"),
            ("art_2", "report.md", b"two"),
            ("art_3", "out/REPORT.md", b"three"),
            ("art_4", "art_3-2-report.md", b"four"),
            ("art_5", "Notes.md", b"five"),
            ("art_6", "notes.md", b"six"),
        ];
        let paths = files.map(|(id, name, bytes)| save(&mut folder, id, name, bytes, true));
        let read = paths.each_ref().map(|path| fs::read(place.path(path)).unwrap());
        assert_eq!(read, files.map(|(.., bytes)| bytes.to_vec()), "{paths:?}");
        assert_eq!(files.map(|(id, ..)| folder.saved(id).unwrap()), paths);
        assert_eq!(fs::read(&mine).unwrap(), b"mine");
        // Each keeps the name it has when saved again with its own content.
        assert_eq!(save(&mut folder, "art_3", "out/REPORT.md", b"three", true), paths[2]);
    }

    #[test]
    fn the_list_says_what_became_of_each_file_and_begins_with_the_last_run() {
        let place = Place::new("listed");
        assert_eq!(saved_runs(&place.0), Ok(Vec::new()));
        let mut early = place.run("job_early", EARLY);
        for (id, name) in [("art_a", "a.md"), ("art_b", "b.md"), ("art_c", "c.md")] {
            save(&mut early, id, name, b"first", true);
        }
        let mut late = place.run("job_late", LATE);
        late.ordered_by("ses_1");
        save(&mut late, "art_d", "d.md", b"first", false);
        let files = place.path(".codepuppy/runs/job_early/artifacts");
        fs::write(files.join("b.md"), b"changed").unwrap();
        fs::remove_file(files.join("c.md")).unwrap();
        fs::write(files.join("z.txt"), b"mine").unwrap();
        fs::create_dir_all(place.path(".codepuppy/runs/job_broken/artifacts")).unwrap();
        fs::write(place.path(".codepuppy/runs/job_broken/artifacts.json"), b"{}").unwrap();
        fs::write(place.path(".codepuppy/runs/note.txt"), b"no run").unwrap();

        let runs = saved_runs(&place.0).unwrap();
        let names: Vec<_> = runs.iter().map(|run| (run.run.as_str(), run.is_readable)).collect();
        assert_eq!(names, [("job_late", true), ("job_early", true), ("job_broken", false)]);
        assert_eq!((runs[0].session.as_deref(), runs[0].updated_at), (Some("ses_1"), parse_rfc3339(LATE)));
        let files: Vec<_> = runs[1].files.iter().map(|file| (file.name.as_str(), file.bytes, file.state)).collect();
        assert_eq!(
            files,
            [
                ("a.md", Some(5), Some(FileState::Verified)),
                ("b.md", Some(7), Some(FileState::Mismatch)),
                ("c.md", Some(5), Some(FileState::Missing)),
                ("z.txt", Some(4), None),
            ]
        );
        assert_eq!(runs[1].files[3].path, ".codepuppy/runs/job_early/artifacts/z.txt");
    }

    #[test]
    fn a_name_or_a_record_that_leads_out_of_the_run_is_not_followed() {
        let place = Place::new("outside");
        for run in ["", "..", ".hidden", "a/b", "a b"] {
            assert!(RunFolder::open(place.0.clone(), run, EARLY.to_owned()).is_err(), "{run}");
        }
        let mut folder = place.run("job_1", EARLY);
        assert_eq!(save(&mut folder, "art_a", "../../x", b"first", true), ".codepuppy/runs/job_1/artifacts/x");
        assert_eq!(
            save(&mut folder, "art_b", ".env", b"first", true),
            ".codepuppy/runs/job_1/artifacts/artifact-art_b"
        );
        let file = place.path(".codepuppy/runs/job_1/artifacts.json");
        let record = fs::read_to_string(&file).unwrap().replace("artifacts/x", "artifacts/../../../x");
        fs::write(&file, record).unwrap();
        assert!(!saved_runs(&place.0).unwrap()[0].is_readable);
        // A record that is not understood is not written over.
        assert!(RunFolder::open(place.0.clone(), "job_1", LATE.to_owned()).is_err());
    }

    #[test]
    fn a_modified_file_is_never_overwritten_when_saved_again() {
        use codepuppy_cloud::delivery::{DeliveryOrder, FileBytes, FileSpec, FileStep, deliver_file};

        let place = Place::new("no-overwrite");
        let mut folder = place.run("job_1", EARLY);
        let saved = save(&mut folder, "art_a", "report.md", b"first", true);
        let on_disk = place.path(&saved);
        // Same byte length as b"first" (5 bytes) to ensure content digest catches edits too.
        fs::write(&on_disk, b"edits").unwrap();

        assert_eq!(
            folder.inspect("art_a", None),
            ObservedFile::RecordedModified { saved_path: String::from("artifacts/report.md") }
        );
        let desc = descriptor("art_a", "report.md", Some(b"first"));
        let fetches = std::cell::Cell::new(0usize);
        let read = || {
            fetches.set(fetches.get() + 1);
            Ok(b"first".to_vec())
        };
        let step = deliver_file(
            &DeliveryOrder::Local,
            &mut folder,
            FileSpec { id: "art_a", name: "report.md", descriptor: &desc },
            FileBytes::Fetch { announced_sha256: Some(Sha256Digest::hash_bytes(b"first")), read: &read },
        );
        assert_eq!(step, FileStep::Done(saved.clone()));
        assert_eq!(fetches.get(), 0, "already-delivered modified file must not be re-fetched");
        assert_eq!(fs::read(&on_disk).unwrap(), b"edits", "user edits must stay untouched");
        let listed = saved_runs(&place.0).unwrap();
        assert_eq!(listed[0].files[0].state, Some(FileState::Mismatch));
    }

    #[test]
    fn kill_before_manifest_commit_adopts_landed_file_and_put_where_free_refuses_conflicts() {
        let place = Place::new("adopt-and-conflict");
        // Opening performs no disk writes until an authorized write actually happens.
        let _read_only = place.run("job_ro", EARLY);
        assert!(!place.path(".codepuppy").exists());

        // Simulate a kill right after artifacts/report.md landed on disk, before artifacts.json was written.
        let landed = place.path(".codepuppy/runs/job_1/artifacts/report.md");
        fs::create_dir_all(landed.parent().unwrap()).unwrap();
        fs::write(&landed, b"first").unwrap();
        let digest = Sha256Digest::hash_bytes(b"first");
        let mut folder = place.run("job_1", EARLY);
        assert_eq!(
            folder.inspect("art_a", Some("artifacts/report.md")),
            ObservedFile::PlannedPresent {
                saved_path: String::from("artifacts/report.md"),
                actual_sha256: digest,
                bytes: 5,
            }
        );
        let desc = descriptor("art_a", "report.md", Some(b"first"));
        let adopted = folder.adopt_existing("artifacts/report.md", "art_a", &desc, digest, 5);
        assert_eq!(adopted, AdoptResult::Adopted(String::from(".codepuppy/runs/job_1/artifacts/report.md")));
        let entries: Vec<_> = fs::read_dir(landed.parent().unwrap()).unwrap().collect();
        assert_eq!(entries.len(), 1, "adopting must never create a duplicate file");

        // Concurrent/existing file at target path: place_new uses put_where_free and reports Occupied without overwriting.
        let occupied = place.path(".codepuppy/runs/job_1/artifacts/other.md");
        fs::write(&occupied, b"user concurrent file").unwrap();
        let other_desc = descriptor("art_b", "other.md", Some(b"cloud"));
        let outcome = folder
            .place_new(
                "artifacts/other.md",
                NewFile { name: "other.md", id: "art_b", descriptor: &other_desc, bytes: b"cloud" },
            )
            .unwrap();
        assert_eq!(outcome, PlaceOutcome::Occupied);
        assert_eq!(fs::read(&occupied).unwrap(), b"user concurrent file");
    }

    #[derive(Debug)]
    struct RefusesHardLink;

    impl FreeLinkPort for RefusesHardLink {
        fn hard_link(&self, _: &Path, _: &Path) -> io::Result<()> {
            Err(io::Error::from(ErrorKind::Unsupported))
        }
    }

    #[test]
    fn volume_refusing_hard_links_saves_status_artifacts_and_never_overwrites_or_adopts_partials() {
        use codepuppy_cloud::delivery::{DeliveryOrder, FileBytes, FileSpec, FileStep, deliver_file};

        let place = Place::new("no-hardlinks-port");
        let mut folder = place.run("job_nolink", EARLY).with_links(Arc::new(RefusesHardLink));
        folder.write("status.json", &json!({ "job_id": "job_nolink", "status": "completed" })).unwrap();
        assert_eq!(fs::read(place.path(".codepuppy/.gitignore")).unwrap(), b"*\n");
        assert!(place.path(".codepuppy/runs/job_nolink/status.json").exists());

        let desc = descriptor("art_1", "report.md", Some(b"first"));
        let step = deliver_file(
            &DeliveryOrder::Local,
            &mut folder,
            FileSpec { id: "art_1", name: "report.md", descriptor: &desc },
            FileBytes::Inline(b"first"),
        );
        assert_eq!(step, FileStep::Done(String::from(".codepuppy/runs/job_nolink/artifacts/report.md")));
        assert_eq!(fs::read(place.path(".codepuppy/runs/job_nolink/artifacts/report.md")).unwrap(), b"first");

        // Existing file at target on a non-hardlink volume is never overwritten.
        let occupied = place.path(".codepuppy/runs/job_nolink/artifacts/taken.md");
        fs::write(&occupied, b"keep").unwrap();
        let taken_desc = descriptor("art_taken", "taken.md", Some(b"cloud"));
        let outcome = folder
            .place_new(
                "artifacts/taken.md",
                NewFile { name: "taken.md", id: "art_taken", descriptor: &taken_desc, bytes: b"cloud" },
            )
            .unwrap();
        assert_eq!(outcome, PlaceOutcome::Occupied);
        assert_eq!(fs::read(&occupied).unwrap(), b"keep");

        // Crash partial left on disk is recognized by content mismatch and never taken as the result.
        let partial = place.path(".codepuppy/runs/job_nolink/artifacts/second.md");
        fs::write(&partial, b"pa").unwrap();
        let desc2 = descriptor("art_2", "second.md", Some(b"parts"));
        let step2 = deliver_file(
            &DeliveryOrder::Local,
            &mut folder,
            FileSpec { id: "art_2", name: "second.md", descriptor: &desc2 },
            FileBytes::Inline(b"parts"),
        );
        assert_eq!(step2, FileStep::Done(String::from(".codepuppy/runs/job_nolink/artifacts/art_2-second.md")));
        assert_eq!(fs::read(&partial).unwrap(), b"pa");
        assert_eq!(fs::read(place.path(".codepuppy/runs/job_nolink/artifacts/art_2-second.md")).unwrap(), b"parts");
    }

    #[test]
    fn crash_partial_file_at_planned_path_is_never_taken_as_result_and_cloud_file_is_saved_beside_it() {
        use codepuppy_cloud::delivery::{DeliveryOrder, FileBytes, FileSpec, FileStep, deliver_file};

        let place = Place::new("crash-partial");
        let partial = place.path(".codepuppy/runs/job_1/artifacts/report.md");
        fs::create_dir_all(partial.parent().unwrap()).unwrap();
        // Truncated prefix left behind by a kill mid-write on a volume without hard links.
        fs::write(&partial, b"fir").unwrap();

        let mut folder = place.run("job_1", EARLY);
        let desc = descriptor("art_a", "report.md", Some(b"first"));
        let spec = FileSpec { id: "art_a", name: "report.md", descriptor: &desc };
        let step = deliver_file(&DeliveryOrder::Local, &mut folder, spec, FileBytes::Inline(b"first"));
        assert_eq!(
            step,
            FileStep::Done(String::from(".codepuppy/runs/job_1/artifacts/art_a-report.md")),
            "partial file must never be adopted as the result; full cloud bytes must land beside it"
        );
        assert_eq!(fs::read(&partial).unwrap(), b"fir");
        assert_eq!(fs::read(place.path(".codepuppy/runs/job_1/artifacts/art_a-report.md")).unwrap(), b"first");
        assert_eq!(folder.saved("art_a").as_deref(), Some(".codepuppy/runs/job_1/artifacts/art_a-report.md"));
    }

    #[cfg(unix)]
    #[test]
    fn read_and_write_permission_failures_are_distinguished_from_other_content() {
        use std::os::unix::fs::PermissionsExt;

        use codepuppy_cloud::delivery::{DeliveryOrder, FileBytes, FileSpec, FileStep, LocalIoFailure, deliver_file};

        let place = Place::new("perm-distinguish");
        let run_dir = place.path(".codepuppy/runs/job_1");
        let artifacts_dir = run_dir.join("artifacts");
        fs::create_dir_all(&artifacts_dir).unwrap();
        fs::write(place.path(".codepuppy/.gitignore"), b"*\n").unwrap();
        let report = artifacts_dir.join("report.md");
        fs::write(&report, b"first").unwrap();
        let digest = Sha256Digest::hash_bytes(b"first");
        let desc = descriptor("art_a", "report.md", Some(b"first"));

        // 1. Unreadable file at planned path is reported as ReadFailed(PermissionDenied), not Occupied.
        fs::set_permissions(&report, fs::Permissions::from_mode(0o000)).unwrap();
        let folder = place.run("job_1", EARLY);
        let observed = folder.inspect("art_a", Some("artifacts/report.md"));
        fs::set_permissions(&report, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            observed,
            ObservedFile::ReadFailed {
                saved_path: String::from("artifacts/report.md"),
                failure: DiskFailure::PermissionDenied,
            }
        );

        // 2. Unwritable run dir during adopt_existing manifest commit is WriteFailed(PermissionDenied).
        let mut folder = place.run("job_1", EARLY);
        fs::set_permissions(&run_dir, fs::Permissions::from_mode(0o555)).unwrap();
        let spec = FileSpec { id: "art_a", name: "report.md", descriptor: &desc };
        let step = deliver_file(
            &DeliveryOrder::Local,
            &mut folder,
            spec,
            FileBytes::Fetch { announced_sha256: Some(digest), read: &|| Ok(b"first".to_vec()) },
        );
        fs::set_permissions(&run_dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(step, FileStep::IoFailed(LocalIoFailure::Write(DiskFailure::PermissionDenied)));

        // 3. Other content (different bytes) produces AdoptResult::OtherContent, distinct from I/O failures.
        fs::write(&report, b"other").unwrap();
        assert_eq!(folder.adopt_existing("artifacts/report.md", "art_a", &desc, digest, 5), AdoptResult::OtherContent);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn exfat_real_disk_image_saves_status_and_artifacts_without_hard_links() {
        use std::process::{Command, Stdio};

        use codepuppy_cloud::delivery::{DeliveryOrder, FileBytes, FileSpec, FileStep, deliver_file};

        struct ExfatMount {
            base: std::path::PathBuf,
            mount: std::path::PathBuf,
            attached: bool,
        }

        impl Drop for ExfatMount {
            fn drop(&mut self) {
                if self.attached {
                    let _ = Command::new("/usr/bin/hdiutil")
                        .args(["detach", "-force"])
                        .arg(&self.mount)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                }
                fs::remove_dir_all(&self.base).ok();
            }
        }

        let base = std::env::temp_dir().join(format!("cp-exfat-{}", std::process::id()));
        fs::remove_dir_all(&base).ok();
        let mount = base.join("mnt");
        fs::create_dir_all(&mount).unwrap();
        let dmg = base.join("disk.dmg");
        let mut guard = ExfatMount { base: base.clone(), mount: mount.clone(), attached: false };

        let created = Command::new("/usr/bin/hdiutil")
            .args(["create", "-size", "8m", "-fs", "ExFAT", "-volname", "CpExfat", "-ov"])
            .arg(&dmg)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(created.success(), "hdiutil create ExFAT failed");

        let attached = Command::new("/usr/bin/hdiutil")
            .args(["attach", "-nobrowse", "-mountpoint"])
            .arg(&mount)
            .arg(&dmg)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(attached.success(), "hdiutil attach ExFAT failed");
        guard.attached = true;

        // Confirm this volume truly refuses hard links.
        let probe_a = mount.join("probe-a");
        let probe_b = mount.join("probe-b");
        fs::write(&probe_a, b"probe").unwrap();
        assert!(fs::hard_link(&probe_a, &probe_b).is_err(), "exFAT image must refuse hard_link");

        let project = ProjectFolder::open(&mount).unwrap();
        let mut folder = RunFolder::open(project, "job_exfat", EARLY.to_owned()).unwrap();
        folder.write("status.json", &json!({ "job_id": "job_exfat", "status": "completed" })).unwrap();
        assert!(mount.join(".codepuppy/.gitignore").exists());
        assert!(mount.join(".codepuppy/runs/job_exfat/status.json").exists());

        let desc = descriptor("art_1", "report.md", Some(b"first"));
        let spec = FileSpec { id: "art_1", name: "report.md", descriptor: &desc };
        let step = deliver_file(&DeliveryOrder::Local, &mut folder, spec, FileBytes::Inline(b"first"));
        assert_eq!(step, FileStep::Done(String::from(".codepuppy/runs/job_exfat/artifacts/report.md")));
        assert_eq!(fs::read(mount.join(".codepuppy/runs/job_exfat/artifacts/report.md")).unwrap(), b"first");

        // Crash partial left on exFAT must never be taken as the result.
        let partial = mount.join(".codepuppy/runs/job_exfat/artifacts/second.md");
        fs::write(&partial, b"pa").unwrap();
        let desc2 = descriptor("art_2", "second.md", Some(b"parts"));
        let spec2 = FileSpec { id: "art_2", name: "second.md", descriptor: &desc2 };
        let step2 = deliver_file(&DeliveryOrder::Local, &mut folder, spec2, FileBytes::Inline(b"parts"));
        assert_eq!(step2, FileStep::Done(String::from(".codepuppy/runs/job_exfat/artifacts/art_2-second.md")));
        assert_eq!(fs::read(&partial).unwrap(), b"pa");
        assert_eq!(fs::read(mount.join(".codepuppy/runs/job_exfat/artifacts/art_2-second.md")).unwrap(), b"parts");
        drop(guard);
    }
}
