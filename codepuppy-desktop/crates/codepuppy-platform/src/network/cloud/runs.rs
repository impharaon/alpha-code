//! The folder of a cloud run in the project it was ordered for (`.codepuppy/runs/<job>`): the task, what the
//! cloud said at its end, the files it made and the record of them, as the released client keeps them
//! (`packages/ui-mac/src/main/artifact-manifest.ts`, `codepuppy-workdir.ts`).

use std::cell::Cell;
use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::Path;
use std::sync::Arc;

use codepuppy_cloud::delivery::{
    AdoptResult, CloseResult, DiskFailure, FileSpec, MarkResult, ObservedFile, PlaceResult, RunFolderPort,
};
use codepuppy_contracts::primitives::{RevisionToken, Sha256Digest, UtcTimestamp};
use codepuppy_workspace::{
    CommitKind, CommitOutcome, CommitSource, ExpectedTarget, FileCommitRequest, FileFailure, FileReplacePort,
    FolderFilesPort,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::output::{OutputRefusal, ProjectFolder};
use crate::PlatformWorkspaceFs;
use crate::release_manifest::parse_rfc3339;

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

/// Candidate rank (`0` = `{named}`, `1` = `{id}-{named}`, `k >= 2` = `{id}-{k}-{named}`) if
/// `entry_name` is one of the names `choose_free_path` could have chosen for `(id, named)`.
fn candidate_rank(entry_name: &str, id: &str, named: &str) -> Option<usize> {
    let entry_f = folded(entry_name);
    let named_f = folded(named);
    if entry_f == named_f {
        return Some(0);
    }
    let rest = entry_f.strip_prefix(&format!("{}-", folded(id)))?;
    if rest == named_f {
        return Some(1);
    }
    rest.strip_suffix(&format!("-{named_f}"))?.parse::<usize>().ok().filter(|&k| k >= 2)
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
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => DiskFailure::NoSpace,
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => DiskFailure::PermissionDenied,
        ErrorKind::NotADirectory => DiskFailure::ParentBlocked,
        _ => DiskFailure::Other,
    }
}

fn file_failure_to_refusal(failure: FileFailure) -> OutputRefusal {
    match failure {
        FileFailure::Full => OutputRefusal::Io(ErrorKind::StorageFull),
        FileFailure::NoPermission => OutputRefusal::Io(ErrorKind::PermissionDenied),
        FileFailure::Outside => OutputRefusal::Outside,
        FileFailure::NotAFile => OutputRefusal::NotAFile,
        FileFailure::Missing => OutputRefusal::Io(ErrorKind::NotFound),
        FileFailure::Changed => OutputRefusal::Io(ErrorKind::AlreadyExists),
        FileFailure::Device => OutputRefusal::Io(ErrorKind::Other),
    }
}

/// Why a staged commit inside [`RunFolder`] aborted before completion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommitAbort {
    Frozen,
    Refused(OutputRefusal),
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
pub struct RunFolder {
    project: ProjectFolder,
    below: String,
    record: RecordWire,
    /// Now, as the record writes a time.
    now: String,
    /// Single `codepuppy-storage` commit executor (`FileReplacePort::commit_file`).
    store: Option<Arc<dyn FileReplacePort>>,
}

impl std::fmt::Debug for RunFolder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunFolder")
            .field("project", &self.project)
            .field("below", &self.below)
            .field("record", &self.record)
            .field("now", &self.now)
            .finish_non_exhaustive()
    }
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
        Ok(Self { project, below, record, now, store: None })
    }

    pub fn with_store(mut self, store: Arc<dyn FileReplacePort>) -> Self {
        self.store = Some(store);
        self
    }

    pub fn set_store(&mut self, store: Arc<dyn FileReplacePort>) {
        self.store = Some(store);
    }

    fn commit_project_file(
        &self,
        rel_path: &str,
        expected: ExpectedTarget,
        bytes: &[u8],
        may_publish: &dyn Fn() -> bool,
    ) -> Result<CommitOutcome, CommitAbort> {
        let _ = self.project.output(rel_path).map_err(CommitAbort::Refused)?;
        let root = self.project.canonical_directory().map_err(CommitAbort::Refused)?;
        let store = self
            .store
            .as_deref()
            .ok_or(CommitAbort::Refused(OutputRefusal::Io(ErrorKind::Unsupported)))?;
        let frozen = Cell::new(false);
        let mut refusal: Option<OutputRefusal> = None;
        let mut write_staged = |staged: &Path| -> Result<(), FileFailure> {
                let mut file = OpenOptions::new().write(true).truncate(true).open(staged).map_err(|err| {
                    match disk_failure_of_io(&err) {
                        DiskFailure::NoSpace => FileFailure::Full,
                        DiskFailure::PermissionDenied => FileFailure::NoPermission,
                        DiskFailure::ParentBlocked => FileFailure::NotAFile,
                        DiskFailure::Other => FileFailure::Device,
                    }
                })?;
                file.write_all(bytes).and_then(|()| file.sync_all()).map_err(|err| match disk_failure_of_io(&err) {
                    DiskFailure::NoSpace => FileFailure::Full,
                    DiskFailure::PermissionDenied => FileFailure::NoPermission,
                    DiskFailure::ParentBlocked => FileFailure::NotAFile,
                    DiskFailure::Other => FileFailure::Device,
                })?;
            drop(file);
            if let Err(err) = self.project.output(rel_path) {
                refusal = Some(err);
                return Err(FileFailure::Outside);
            }
            if !may_publish() {
                frozen.set(true);
                return Err(FileFailure::Device);
            }
            Ok(())
        };
        let mut request = FileCommitRequest {
            root: &root,
            place: rel_path,
            kind: CommitKind::Save,
            expected,
            source: CommitSource::WriteToPath(&mut write_staged),
        };
        let outcome = store.commit_file(&mut request, &PlatformWorkspaceFs);
        if frozen.get() {
            return Err(CommitAbort::Frozen);
        }
        if let Some(err) = refusal {
            return Err(CommitAbort::Refused(err));
        }
        Ok(outcome)
    }

    /// Ensures `.codepuppy/.gitignore` exists before any authorized write lands in the project.
    fn ensure_ignored(&self, may_publish: &dyn Fn() -> bool) -> Result<(), CommitAbort> {
        let ignored = self.project.output(".codepuppy/.gitignore").map_err(CommitAbort::Refused)?;
        if ignored.path().exists() {
            return Ok(());
        }
        match self.commit_project_file(".codepuppy/.gitignore", ExpectedTarget::Absent, b"*\n", may_publish)? {
            CommitOutcome::Saved { .. } | CommitOutcome::Changed { .. } => Ok(()),
            CommitOutcome::Failed(err) => Err(CommitAbort::Refused(file_failure_to_refusal(err))),
            CommitOutcome::Unknown(_) => Err(CommitAbort::Refused(OutputRefusal::Io(ErrorKind::Other))),
        }
    }

    /// Says which chat ordered the run. The first one stays.
    pub fn ordered_by(&mut self, session: &str) {
        let recorded_at = self.now.clone();
        let origin = OriginWire { session: session.to_owned(), message: None, part: None, recorded_at };
        self.record.origin.get_or_insert(origin);
    }

    /// Project-relative path for a run-relative `saved_path`.
    pub fn full_path(&self, saved_path: &str) -> String {
        format!("{}/{saved_path}", self.below)
    }

    /// Writes the document `name` of the run through the single `codepuppy-storage` commit executor,
    /// re-checking `may_publish` right before the file becomes visible on disk.
    pub fn write_authorized(
        &self,
        name: &str,
        document: &Value,
        may_publish: &dyn Fn() -> bool,
    ) -> Result<(), CommitAbort> {
        if !may_publish() {
            return Err(CommitAbort::Frozen);
        }
        self.ensure_ignored(may_publish)?;
        let mut bytes = serde_json::to_vec_pretty(document)
            .map_err(|_| CommitAbort::Refused(OutputRefusal::Io(ErrorKind::Other)))?;
        bytes.push(b'\n');
        let rel_path = format!("{}/{name}", self.below);
        let output = self.project.output(&rel_path).map_err(CommitAbort::Refused)?;
        let expected = match fs::read(output.path()) {
            Err(err) if err.kind() == ErrorKind::NotFound => ExpectedTarget::Absent,
            Ok(existing) => {
                let id = PlatformWorkspaceFs.object_facts(output.path()).and_then(|f| f.identity);
                ExpectedTarget::present_digest(RevisionToken::of_bytes(&existing), id)
            }
            Err(err) => return Err(CommitAbort::Refused(err.into())),
        };
        match self.commit_project_file(&rel_path, expected, &bytes, may_publish)? {
            CommitOutcome::Saved { .. } => Ok(()),
            CommitOutcome::Changed { .. } => Err(CommitAbort::Refused(OutputRefusal::Io(ErrorKind::AlreadyExists))),
            CommitOutcome::Failed(err) => Err(CommitAbort::Refused(file_failure_to_refusal(err))),
            CommitOutcome::Unknown(_) => Err(CommitAbort::Refused(OutputRefusal::Io(ErrorKind::Other))),
        }
    }

    /// Writes the document `name` of the run: the task, or what the cloud said at its end.
    pub fn write(&self, name: &str, document: &Value) -> Result<(), OutputRefusal> {
        self.write_authorized(name, document, &|| true).map_err(|abort| match abort {
            CommitAbort::Refused(err) => err,
            CommitAbort::Frozen => OutputRefusal::Io(ErrorKind::Interrupted),
        })
    }

    /// Verifies that every existing parent component up to `.codepuppy/runs/<job>/artifacts` is a
    /// real directory (never a regular file or symlink), returning the resolved `artifacts` path.
    fn check_artifacts_parent(&self) -> Result<std::path::PathBuf, DiskFailure> {
        let root_dir = self.project.canonical_directory().map_err(|_| DiskFailure::ParentBlocked)?;
        let root = Path::new(root_dir.as_str());
        let artifacts_rel = format!("{}/{FILES}", self.below);
        for rel in [".codepuppy", RUNS, self.below.as_str(), artifacts_rel.as_str()] {
            let candidate = root.join(rel);
            match fs::symlink_metadata(&candidate) {
                Err(err) if err.kind() == ErrorKind::NotFound => break,
                Err(err) => return Err(disk_failure_of_io(&err)),
                Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
                    return Err(DiskFailure::ParentBlocked);
                }
                Ok(_) => {}
            }
        }
        Ok(root.join(artifacts_rel))
    }

    /// Read-only inspection of `id` comparing what `artifacts.json` recorded and what is actually on
    /// disk (by content digest and byte length), plus an optional planned/natural path from `codepuppy-cloud`.
    /// Distinguishes "other content" (`Occupied`) from local read failures (`ReadFailed`).
    pub fn inspect(&self, id: &str, planned_path: Option<&str>) -> ObservedFile {
        if let Some(entry) = self.record.artifacts.iter().find(|entry| entry.id() == Some(id)) {
            let saved_path = entry.local.saved_path.clone();
            if let Err(failure) = self.check_artifacts_parent() {
                return ObservedFile::ReadFailed { saved_path, failure };
            }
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
            if let Err(failure) = self.check_artifacts_parent() {
                return ObservedFile::ReadFailed { saved_path: saved_path.to_owned(), failure };
            }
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

    pub fn unplanned_candidates(
        &self,
        id: &str,
        name: &str,
        reserved: &[String],
    ) -> Result<Vec<(String, Sha256Digest, u64)>, DiskFailure> {
        let artifacts_dir = self.check_artifacts_parent()?;
        let entries = match fs::read_dir(&artifacts_dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(disk_failure_of_io(&err)),
        };
        let named = file_name(name).unwrap_or_else(|| format!("artifact-{id}"));
        let mut excluded: BTreeSet<String> = reserved.iter().map(|p| folded(p)).collect();
        for entry in &self.record.artifacts {
            if entry.id() != Some(id) {
                excluded.insert(folded(&entry.local.saved_path));
            }
        }
        let mut found = Vec::new();
        for item in entries {
            let item = item.map_err(|err| disk_failure_of_io(&err))?;
            let Ok(entry_name) = item.file_name().into_string() else { continue };
            let Some(rank) = candidate_rank(&entry_name, id, &named) else { continue };
            let saved_path = format!("{FILES}/{entry_name}");
            if !is_saved_path(&saved_path) || excluded.contains(&folded(&saved_path)) {
                continue;
            }
            let output = match self.project.output(&self.full_path(&saved_path)) {
                Ok(output) => output,
                Err(OutputRefusal::Outside | OutputRefusal::NotAFile) => continue,
                Err(OutputRefusal::Io(kind)) => return Err(disk_failure_of_kind(kind)),
            };
            match fs::read(output.path()) {
                Ok(bytes) => {
                    let len = bytes.len() as u64;
                    found.push((rank, saved_path, Sha256Digest::hash_bytes(&bytes), len));
                }
                Err(err) if matches!(err.kind(), ErrorKind::NotFound | ErrorKind::IsADirectory) => continue,
                Err(err) => return Err(disk_failure_of_io(&err)),
            }
        }
        found.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        Ok(found.into_iter().map(|(_, path, sha, len)| (path, sha, len)).collect())
    }

    /// A path that nothing has yet: with `name`, or `id` before that, or a number besides, avoiding
    /// manifest entries, `reserved` planned paths and anything already on disk.
    pub fn choose_free_path(&self, id: &str, name: &str, reserved: &[String]) -> Result<String, OutputRefusal> {
        self.check_artifacts_parent().map_err(|failure| match failure {
            DiskFailure::NoSpace => OutputRefusal::Io(ErrorKind::StorageFull),
            DiskFailure::PermissionDenied => OutputRefusal::Io(ErrorKind::PermissionDenied),
            DiskFailure::ParentBlocked => OutputRefusal::Io(ErrorKind::NotADirectory),
            DiskFailure::Other => OutputRefusal::Io(ErrorKind::Other),
        })?;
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

    /// Places `file` at `saved_path` ONLY when nothing stands there (`ExpectedTarget::Absent`) via
    /// the single `codepuppy-storage` commit executor, re-checks `may_publish` right before visibility
    /// and before writing `artifacts.json`, and verifies the final object and content on disk before
    /// recording the manifest entry.
    pub fn place_new_authorized(
        &mut self,
        saved_path: &str,
        file: NewFile<'_>,
        may_publish: &dyn Fn() -> bool,
    ) -> Result<PlaceOutcome, CommitAbort> {
        if !is_saved_path(saved_path) {
            return Err(CommitAbort::Refused(OutputRefusal::Outside));
        }
        if let Err(failure) = self.check_artifacts_parent() {
            let kind = match failure {
                DiskFailure::NoSpace => ErrorKind::StorageFull,
                DiskFailure::PermissionDenied => ErrorKind::PermissionDenied,
                DiskFailure::ParentBlocked => ErrorKind::NotADirectory,
                DiskFailure::Other => ErrorKind::Other,
            };
            return Err(CommitAbort::Refused(OutputRefusal::Io(kind)));
        }
        if self.owned_by_other(file.id, saved_path) {
            return Ok(PlaceOutcome::Occupied);
        }
        let path = self.full_path(saved_path);
        match self.project.output(&path) {
            Ok(_) => {}
            Err(OutputRefusal::Outside | OutputRefusal::NotAFile) => return Ok(PlaceOutcome::Occupied),
            Err(error) => return Err(CommitAbort::Refused(error)),
        }
        self.ensure_ignored(may_publish)?;
        let new_identity = match self.commit_project_file(&path, ExpectedTarget::Absent, file.bytes, may_publish) {
            Ok(CommitOutcome::Saved { new_identity, .. }) => new_identity,
            Ok(CommitOutcome::Changed { .. }) => return Ok(PlaceOutcome::Occupied),
            Ok(CommitOutcome::Failed(FileFailure::Outside | FileFailure::NotAFile | FileFailure::Changed)) => {
                return Ok(PlaceOutcome::Occupied);
            }
            Ok(CommitOutcome::Failed(err)) => return Err(CommitAbort::Refused(file_failure_to_refusal(err))),
            Ok(CommitOutcome::Unknown(_)) => {
                return Err(CommitAbort::Refused(OutputRefusal::Io(ErrorKind::Other)));
            }
            Err(CommitAbort::Refused(OutputRefusal::Outside | OutputRefusal::NotAFile)) => {
                return Ok(PlaceOutcome::Occupied);
            }
            Err(abort) => return Err(abort),
        };
        let output = match self.project.output(&path) {
            Ok(output) => output,
            Err(OutputRefusal::Outside | OutputRefusal::NotAFile) => return Ok(PlaceOutcome::Occupied),
            Err(error) => return Err(CommitAbort::Refused(error)),
        };
        if let Some(expected_id) = new_identity
            && PlatformWorkspaceFs.object_facts(output.path()).and_then(|f| f.identity) != Some(expected_id)
        {
            return Ok(PlaceOutcome::Occupied);
        }
        let digest = Sha256Digest::hash_bytes(file.bytes);
        let actual = match fs::read(output.path()) {
            Ok(actual) => actual,
            Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::IsADirectory) => {
                return Ok(PlaceOutcome::Occupied);
            }
            Err(error) => return Err(CommitAbort::Refused(error.into())),
        };
        if actual.len() != file.bytes.len() || Sha256Digest::hash_bytes(&actual) != digest {
            return Ok(PlaceOutcome::Occupied);
        }
        if !may_publish() {
            return Err(CommitAbort::Frozen);
        }
        let prev_artifacts = self.record.artifacts.clone();
        let prev_updated = self.record.updated_at.clone();
        let entry = self.entry_wire(saved_path.to_owned(), file.descriptor, digest, file.bytes.len() as u64);
        self.upsert_entry(file.id, entry);
        // At once: a file that is there is on record, whatever becomes of the next one.
        if let Err(abort) = self.close_authorized(may_publish) {
            self.record.artifacts = prev_artifacts;
            self.record.updated_at = prev_updated;
            return Err(abort);
        }
        Ok(PlaceOutcome::Saved(path))
    }

    pub fn place_new(&mut self, saved_path: &str, file: NewFile<'_>) -> Result<PlaceOutcome, OutputRefusal> {
        self.place_new_authorized(saved_path, file, &|| true).map_err(|abort| match abort {
            CommitAbort::Refused(err) => err,
            CommitAbort::Frozen => OutputRefusal::Io(ErrorKind::Interrupted),
        })
    }

    /// Registers an already-landed file at `saved_path` into `artifacts.json` after verifying its bytes
    /// on disk still match `expected_sha256` and `expected_bytes` (kill recovery before manifest commit).
    /// Distinguishes "other content", "could not read" and "could not write".
    pub fn adopt_existing_authorized(
        &mut self,
        saved_path: &str,
        id: &str,
        descriptor: &Value,
        expected_sha256: Sha256Digest,
        expected_bytes: u64,
        may_publish: &dyn Fn() -> bool,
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
        if !may_publish() {
            return AdoptResult::Frozen;
        }
        let prev_artifacts = self.record.artifacts.clone();
        let prev_updated = self.record.updated_at.clone();
        let entry = self.entry_wire(saved_path.to_owned(), descriptor, expected_sha256, expected_bytes);
        self.upsert_entry(id, entry);
        match self.close_authorized(may_publish) {
            Ok(()) => AdoptResult::Adopted(path),
            Err(CommitAbort::Frozen) => {
                self.record.artifacts = prev_artifacts;
                self.record.updated_at = prev_updated;
                AdoptResult::Frozen
            }
            Err(CommitAbort::Refused(error)) => {
                self.record.artifacts = prev_artifacts;
                self.record.updated_at = prev_updated;
                AdoptResult::WriteFailed(disk_failure(&error).unwrap_or(DiskFailure::Other))
            }
        }
    }

    pub fn adopt_existing(
        &mut self,
        saved_path: &str,
        id: &str,
        descriptor: &Value,
        expected_sha256: Sha256Digest,
        expected_bytes: u64,
    ) -> AdoptResult {
        self.adopt_existing_authorized(saved_path, id, descriptor, expected_sha256, expected_bytes, &|| true)
    }

    /// Marks an already-recorded artifact whose disk file the user modified as `FileState::Mismatch` in
    /// `artifacts.json`, leaving the user's file on disk untouched.
    pub fn mark_modified_authorized(
        &mut self,
        id: &str,
        may_publish: &dyn Fn() -> bool,
    ) -> Result<Option<String>, CommitAbort> {
        let Some(index) = self.record.artifacts.iter().position(|entry| entry.id() == Some(id)) else {
            return Ok(None);
        };
        let path = self.full_path(&self.record.artifacts[index].local.saved_path);
        if self.record.artifacts[index].local.state != FileState::Mismatch {
            let prev_state = self.record.artifacts[index].local.state;
            let prev_updated = self.record.updated_at.clone();
            self.record.artifacts[index].local.state = FileState::Mismatch;
            if let Err(abort) = self.close_authorized(may_publish) {
                self.record.artifacts[index].local.state = prev_state;
                self.record.updated_at = prev_updated;
                return Err(abort);
            }
        }
        Ok(Some(path))
    }

    pub fn mark_modified(&mut self, id: &str) -> Result<Option<String>, OutputRefusal> {
        self.mark_modified_authorized(id, &|| true).map_err(|abort| match abort {
            CommitAbort::Refused(err) => err,
            CommitAbort::Frozen => OutputRefusal::Io(ErrorKind::Interrupted),
        })
    }

    pub fn close_authorized(&mut self, may_publish: &dyn Fn() -> bool) -> Result<(), CommitAbort> {
        if !may_publish() {
            return Err(CommitAbort::Frozen);
        }
        let prev_updated = self.record.updated_at.clone();
        self.record.updated_at.clone_from(&self.now);
        let record = serde_json::to_value(&self.record)
            .map_err(|_| CommitAbort::Refused(OutputRefusal::Io(ErrorKind::Other)))?;
        if let Err(abort) = self.write_authorized(RECORD, &record, may_publish) {
            self.record.updated_at = prev_updated;
            return Err(abort);
        }
        Ok(())
    }

    /// Writes the record.
    pub fn close(&mut self) -> Result<(), OutputRefusal> {
        self.close_authorized(&|| true).map_err(|abort| match abort {
            CommitAbort::Refused(err) => err,
            CommitAbort::Frozen => OutputRefusal::Io(ErrorKind::Interrupted),
        })
    }
}

impl RunFolderPort for RunFolder {
    fn full_path(&self, saved_path: &str) -> String {
        Self::full_path(self, saved_path)
    }

    fn inspect(&self, id: &str, planned_path: Option<&str>) -> ObservedFile {
        Self::inspect(self, id, planned_path)
    }

    fn unplanned_candidates(
        &self,
        id: &str,
        name: &str,
        reserved: &[String],
    ) -> Result<Vec<(String, Sha256Digest, u64)>, DiskFailure> {
        Self::unplanned_candidates(self, id, name, reserved)
    }

    fn choose_free_path(&self, id: &str, name: &str, reserved: &[String]) -> Result<String, DiskFailure> {
        Self::choose_free_path(self, id, name, reserved)
            .map_err(|error| disk_failure(&error).unwrap_or(DiskFailure::Other))
    }

    fn place_new(
        &mut self,
        saved_path: &str,
        spec: FileSpec<'_>,
        bytes: &[u8],
        may_publish: &dyn Fn() -> bool,
    ) -> PlaceResult {
        let file = NewFile { name: spec.name, id: spec.id, descriptor: spec.descriptor, bytes };
        match self.place_new_authorized(saved_path, file, may_publish) {
            Ok(PlaceOutcome::Saved(path)) => PlaceResult::Saved(path),
            Ok(PlaceOutcome::Occupied) => PlaceResult::Occupied,
            Err(CommitAbort::Frozen) => PlaceResult::Frozen,
            Err(CommitAbort::Refused(error)) => {
                PlaceResult::WriteFailed(disk_failure(&error).unwrap_or(DiskFailure::Other))
            }
        }
    }

    fn adopt_existing(
        &mut self,
        saved_path: &str,
        spec: FileSpec<'_>,
        expected_sha256: Sha256Digest,
        expected_bytes: u64,
        may_publish: &dyn Fn() -> bool,
    ) -> AdoptResult {
        self.adopt_existing_authorized(saved_path, spec.id, spec.descriptor, expected_sha256, expected_bytes, may_publish)
    }

    fn mark_modified(&mut self, id: &str, may_publish: &dyn Fn() -> bool) -> MarkResult {
        match self.mark_modified_authorized(id, may_publish) {
            Ok(path) => MarkResult::Marked(path),
            Err(CommitAbort::Frozen) => MarkResult::Frozen,
            Err(CommitAbort::Refused(error)) => {
                MarkResult::WriteFailed(disk_failure(&error).unwrap_or(DiskFailure::Other))
            }
        }
    }

    fn close(&mut self, may_publish: &dyn Fn() -> bool) -> CloseResult {
        match self.close_authorized(may_publish) {
            Ok(()) => CloseResult::Closed,
            Err(CommitAbort::Frozen) => CloseResult::Frozen,
            Err(CommitAbort::Refused(error)) => {
                CloseResult::WriteFailed(disk_failure(&error).unwrap_or(DiskFailure::Other))
            }
        }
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

    type PostPlaceHook = Box<dyn Fn(&Path) + Send + Sync>;

    /// Unit-test `FileReplacePort` adapter executing `codepuppy_workspace::commit_target` over the
    /// directory slots so `codepuppy-platform` unit tests exercise `RunFolder`'s single `commit_file`
    /// path on both hard-link and non-hardlink/non-exchange filesystems without mounting disk images.
    struct TestCommitStore {
        allow_hard_links: bool,
        allow_exchange: bool,
        after_rename_hook: Option<PostPlaceHook>,
    }

    impl Default for TestCommitStore {
        fn default() -> Self {
            Self { allow_hard_links: true, allow_exchange: true, after_rename_hook: None }
        }
    }

    impl TestCommitStore {
        fn without_hard_links() -> Self {
            Self { allow_hard_links: false, allow_exchange: false, after_rename_hook: None }
        }
    }

    fn test_io_failure(err: &io::Error) -> FileFailure {
        match err.kind() {
            ErrorKind::NotFound => FileFailure::Missing,
            ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => FileFailure::NoPermission,
            ErrorKind::StorageFull | ErrorKind::QuotaExceeded => FileFailure::Full,
            ErrorKind::IsADirectory | ErrorKind::NotADirectory | ErrorKind::AlreadyExists => FileFailure::NotAFile,
            _ => FileFailure::Device,
        }
    }

    impl FileReplacePort for TestCommitStore {
        fn replace(
            &self,
            _: &codepuppy_contracts::entities::CanonicalDirectory,
            _: &str,
            _: Option<&[u8]>,
            _: &[u8],
        ) -> Result<(), codepuppy_contracts::primitives::MutationFailure<FileFailure>> {
            Ok(())
        }

        fn commit_file(&self, req: &mut FileCommitRequest<'_>, files: &dyn FolderFilesPort) -> CommitOutcome {
            use std::sync::atomic::{AtomicU64, Ordering};
            use codepuppy_workspace::{
                COMMIT_ASIDE_PREFIX, COMMIT_STAGE_PREFIX, CommitOps, CommitSlot, ExchangeResult, HardLinkResult,
                MoveAsideResult, ObjectKind, PlaceholderResult, TargetMatch, TargetState, commit_target,
            };

            static SEQ: AtomicU64 = AtomicU64::new(1);
            let target = Path::new(req.root.as_str()).join(req.place);
            let Some(parent) = target.parent() else {
                return CommitOutcome::Failed(FileFailure::NotAFile);
            };
            if !parent.exists() {
                if !matches!(req.expected, ExpectedTarget::Absent) {
                    return CommitOutcome::Changed { match_kind: TargetMatch::Absent, unproven: Vec::new() };
                }
                if let Err(err) = fs::create_dir_all(parent) {
                    return CommitOutcome::Failed(test_io_failure(&err));
                }
            }
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let staged = parent.join(format!("{COMMIT_STAGE_PREFIX}{seq:x}"));
            let aside = parent.join(format!("{COMMIT_ASIDE_PREFIX}{seq:x}"));
            let desired = match &mut req.source {
                CommitSource::Bytes { bytes, .. } => {
                    let slice: &[u8] = bytes;
                    if let Err(err) =
                        OpenOptions::new().write(true).create_new(true).open(&staged).and_then(|mut f| f.write_all(slice))
                    {
                        let _ = fs::remove_file(&staged);
                        return CommitOutcome::Failed(test_io_failure(&err));
                    }
                    RevisionToken::of_bytes(slice)
                }
                CommitSource::WriteToPath(writer) => {
                    if let Err(err) = OpenOptions::new().write(true).create_new(true).open(&staged) {
                        return CommitOutcome::Failed(test_io_failure(&err));
                    }
                    if let Err(err) = writer(&staged) {
                        let _ = fs::remove_file(&staged);
                        return CommitOutcome::Failed(err);
                    }
                    match fs::read(&staged) {
                        Ok(bytes) => RevisionToken::of_bytes(&bytes),
                        Err(err) => {
                            let _ = fs::remove_file(&staged);
                            return CommitOutcome::Failed(test_io_failure(&err));
                        }
                    }
                }
            };
            let staged_id = files
                .identity_moves_with_object()
                .then(|| files.object_facts(&staged).and_then(|f| f.identity))
                .flatten();

            struct Ops<'a> {
                target: &'a Path,
                staged: &'a Path,
                aside: &'a Path,
                files: &'a dyn FolderFilesPort,
                allow_hard_links: bool,
                allow_exchange: bool,
                after_rename_hook: Option<&'a PostPlaceHook>,
            }
            impl Ops<'_> {
                fn slot(&self, s: CommitSlot) -> &Path {
                    match s {
                        CommitSlot::Target => self.target,
                        CommitSlot::Staged => self.staged,
                        CommitSlot::Aside => self.aside,
                    }
                }
            }
            impl CommitOps for Ops<'_> {
                fn inspect(&self, slot: CommitSlot, _: bool) -> Result<TargetState, FileFailure> {
                    let p = self.slot(slot);
                    match fs::symlink_metadata(p) {
                        Err(e) if e.kind() == ErrorKind::NotFound => Ok(TargetState::Absent),
                        Err(e) => Err(test_io_failure(&e)),
                        Ok(m) if m.file_type().is_symlink() => {
                            Ok(TargetState::OtherObject { kind: ObjectKind::Symlink, version: None })
                        }
                        Ok(m) if m.is_dir() => {
                            Ok(TargetState::OtherObject { kind: ObjectKind::Directory, version: None })
                        }
                        Ok(m) if m.is_file() => {
                            let bytes = fs::read(p).map_err(|e| test_io_failure(&e))?;
                            Ok(TargetState::regular(
                                self.files.object_facts(p).and_then(|f| f.identity),
                                m.len(),
                                RevisionToken::of_bytes(&bytes),
                            ))
                        }
                        Ok(_) => Ok(TargetState::OtherObject { kind: ObjectKind::Other, version: None }),
                    }
                }
                fn exchange(&self) -> ExchangeResult {
                    if !self.allow_exchange {
                        return ExchangeResult::Unsupported;
                    }
                    match crate::exchange(self.staged, self.target) {
                        Ok(()) => ExchangeResult::Swapped,
                        Err(e) if e.kind() == ErrorKind::NotFound => ExchangeResult::TargetMissing,
                        Err(e) if matches!(e.kind(), ErrorKind::Unsupported | ErrorKind::InvalidInput) => {
                            ExchangeResult::Unsupported
                        }
                        Err(e) => ExchangeResult::Failed(test_io_failure(&e)),
                    }
                }
                fn move_target_to_aside(&self) -> MoveAsideResult {
                    match fs::rename(self.target, self.aside) {
                        Ok(()) => MoveAsideResult::Moved,
                        Err(e) if e.kind() == ErrorKind::NotFound => MoveAsideResult::TargetMissing,
                        Err(e) => MoveAsideResult::Failed(test_io_failure(&e)),
                    }
                }
                fn hard_link_staged(&self) -> HardLinkResult {
                    if !self.allow_hard_links {
                        return HardLinkResult::Unsupported;
                    }
                    match fs::hard_link(self.staged, self.target) {
                        Ok(()) => HardLinkResult::Linked,
                        Err(e) if e.kind() == ErrorKind::AlreadyExists => HardLinkResult::AlreadyExists,
                        Err(e)
                            if matches!(
                                e.kind(),
                                ErrorKind::Unsupported | ErrorKind::InvalidInput | ErrorKind::PermissionDenied
                            ) =>
                        {
                            HardLinkResult::Unsupported
                        }
                        Err(e) => HardLinkResult::Failed(test_io_failure(&e)),
                    }
                }
                fn create_empty_placeholder(&self) -> PlaceholderResult {
                    if let Some(res) = self.files.create_exclusive(self.target) {
                        return match res {
                            Ok(id) => PlaceholderResult::Created(id),
                            Err(FileFailure::Changed) => PlaceholderResult::AlreadyExists,
                            Err(e) => PlaceholderResult::Failed(e),
                        };
                    }
                    match OpenOptions::new().write(true).create_new(true).open(self.target) {
                        Ok(_) => PlaceholderResult::Created(
                            self.files.object_facts(self.target).and_then(|f| f.identity),
                        ),
                        Err(e) if e.kind() == ErrorKind::AlreadyExists => PlaceholderResult::AlreadyExists,
                        Err(e) => PlaceholderResult::Failed(test_io_failure(&e)),
                    }
                }
                fn rename_to_target(&self, from: CommitSlot) -> Result<(), FileFailure> {
                    fs::rename(self.slot(from), self.target).map_err(|e| test_io_failure(&e))?;
                    if let Some(hook) = self.after_rename_hook {
                        hook(self.target);
                    }
                    Ok(())
                }
                fn remove(&self, slot: CommitSlot) {
                    let _ = fs::remove_file(self.slot(slot));
                }
                fn sync_directory(&self) -> Result<(), FileFailure> {
                    Ok(())
                }
            }

            commit_target(
                &Ops {
                    target: &target,
                    staged: &staged,
                    aside: &aside,
                    files,
                    allow_hard_links: self.allow_hard_links,
                    allow_exchange: self.allow_exchange,
                    after_rename_hook: self.after_rename_hook.as_ref(),
                },
                &req.expected,
                &desired,
                staged_id,
            )
        }
    }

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
            RunFolder::open(self.0.clone(), run, now.to_owned())
                .unwrap()
                .with_store(Arc::new(TestCommitStore::default()))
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

    #[test]
    fn volume_refusing_hard_links_saves_status_artifacts_and_never_overwrites_or_adopts_partials() {
        use codepuppy_cloud::delivery::{DeliveryOrder, FileBytes, FileSpec, FileStep, deliver_file};

        let place = Place::new("no-hardlinks-port");
        let mut folder = place.run("job_nolink", EARLY).with_store(Arc::new(TestCommitStore::without_hard_links()));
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

    #[test]
    fn quota_exceeded_is_classified_as_no_space() {
        assert_eq!(
            disk_failure(&OutputRefusal::Io(ErrorKind::QuotaExceeded)),
            Some(DiskFailure::NoSpace),
            "QuotaExceeded must map to DiskFailure::NoSpace, not DiskFailure::Other"
        );
    }

    #[cfg(unix)]
    #[test]
    fn non_hardlink_copy_replaced_by_same_length_user_file_never_records_user_file_as_ours() {
        let place = Place::new("same-len-swap");
        let scratch_dir = place.1.clone();
        let store = TestCommitStore {
            allow_hard_links: false,
            allow_exchange: false,
            after_rename_hook: Some(Box::new(move |target| {
                // Editor atomically replaces target with a same-length (5-byte) user file right before
                // RunFolder::place_new verifies final object & content and commits artifacts.json.
                if target.ends_with("artifacts/report.md") {
                    let scratch = scratch_dir.join("editor-save.tmp");
                    fs::write(&scratch, b"USER!").unwrap();
                    fs::rename(&scratch, target).unwrap();
                }
            })),
        };
        let mut folder = place.run("job_1", EARLY).with_store(Arc::new(store));
        let desc = descriptor("art_a", "report.md", Some(b"first"));
        let outcome = folder
            .place_new("artifacts/report.md", NewFile { name: "report.md", id: "art_a", descriptor: &desc, bytes: b"first" })
            .unwrap();
        assert_eq!(
            fs::read(place.path(".codepuppy/runs/job_1/artifacts/report.md")).unwrap(),
            b"USER!",
            "user's file must remain intact"
        );
        assert_eq!(
            outcome,
            PlaceOutcome::Occupied,
            "when user replaced target with same-length file before manifest commit, place_new must detect it instead of claiming Saved"
        );
        assert!(
            !place.path(".codepuppy/runs/job_1/artifacts.json").exists(),
            "user's displaced file must never be recorded in artifacts.json as ours"
        );
    }

    #[test]
    fn file_standing_where_artifacts_folder_belongs_returns_failure_without_looping() {
        use std::process::{Command, Stdio};

        const CHILD_ENV: &str = "CP_RUNS_PARENT_FILE_PROBE";
        if std::env::var_os(CHILD_ENV).is_some() {
            let place = Place::new("parent-file-child");
            let blocked_artifacts = place.path(".codepuppy/runs/job_1/artifacts");
            fs::create_dir_all(blocked_artifacts.parent().unwrap()).unwrap();
            fs::write(&blocked_artifacts, b"not a directory").unwrap();
            let folder = place.run("job_1", EARLY);
            let res = folder.choose_free_path("art_1", "report.md", &[]);
            assert!(res.is_err(), "choose_free_path must fail when artifacts/ is a regular file: {res:?}");
            return;
        }

        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "network::cloud::runs::tests::file_standing_where_artifacts_folder_belongs_returns_failure_without_looping",
                "--exact",
                "--nocapture",
            ])
            .env(CHILD_ENV, "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(800);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success(), "child probe failed with {status}");
                break;
            }
            if std::time::Instant::now() >= deadline {
                child.kill().ok();
                child.wait().ok();
                panic!("choose_free_path looped infinitely when a regular file stood at artifacts/");
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}
