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
    DiskFailure, FileSpec, FolderStep, LocalIoFailure, ObservedFile, PublishCheck, RunFolderPort, RunOpenError,
};
use codepuppy_contracts::primitives::{RevisionToken, Sha256Digest, UtcTimestamp};
use codepuppy_workspace::{CommitOutcome, ExpectedTarget, FileFailure, FileReplacePort, FolderFilesPort};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::output::{OutputRefusal, ProjectFolder};
use crate::PlatformWorkspaceFs;
use crate::release_manifest::parse_rfc3339;
use crate::system::new_file::{commit_save, io_file_failure};

const RUNS: &str = ".codepuppy/runs";
const RECORD: &str = "artifacts.json";
const FILES: &str = "artifacts";
/// Version of the record this build reads and writes.
const RECORD_VERSION: u32 = 1;
/// Largest record that is read, and how many files and folders are listed below one run.
const MAX_RECORD_BYTES: u64 = 4 * 1024 * 1024;
const MAX_LISTED: usize = 1_000;

/// What is known of a saved file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileState {
    Verified,
    #[default]
    Unverified,
    Mismatch,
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

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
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

fn named_or(id: &str, name: &str) -> String {
    file_name(name).unwrap_or_else(|| format!("artifact-{id}"))
}

fn candidate_rank(entry_name: &str, id: &str, named: &str) -> Option<usize> {
    let (entry_f, named_f) = (folded(entry_name), folded(named));
    if entry_f == named_f {
        return Some(0);
    }
    let rest = entry_f.strip_prefix(&format!("{}-", folded(id)))?;
    if rest == named_f { Some(1) } else { rest.strip_suffix(&format!("-{named_f}"))?.parse().ok().filter(|&k| k >= 2) }
}

fn disk_failure_of_file(failure: FileFailure) -> DiskFailure {
    match failure {
        FileFailure::Full => DiskFailure::NoSpace,
        FileFailure::NoPermission => DiskFailure::PermissionDenied,
        FileFailure::NotAFile => DiskFailure::ParentBlocked,
        FileFailure::Missing | FileFailure::Outside | FileFailure::Device | FileFailure::Changed => DiskFailure::Other,
    }
}

fn disk_failure_of_io(error: &io::Error) -> DiskFailure {
    if error.kind() == ErrorKind::IsADirectory {
        return DiskFailure::Other;
    }
    disk_failure_of_file(io_file_failure(error))
}

pub fn disk_failure(error: &OutputRefusal) -> Option<DiskFailure> {
    match error {
        OutputRefusal::Io(ErrorKind::InvalidData) | OutputRefusal::Outside | OutputRefusal::NotAFile => None,
        OutputRefusal::Io(kind) => Some(disk_failure_of_io(&io::Error::from(*kind))),
    }
}

enum RawCommit {
    Saved(Option<codepuppy_workspace::ObjectIdentity>),
    Changed,
    OccupiedTarget,
    Frozen,
    Disk(DiskFailure),
}

/// The folder of one run, open for what the run made.
pub struct RunFolder {
    project: ProjectFolder,
    below: String,
    record: RecordWire,
    now: String,
    store: Option<Arc<dyn FileReplacePort>>,
}

impl RunFolder {
    pub fn open(project: ProjectFolder, run: &str, now: String) -> Result<Self, OutputRefusal> {
        if !is_run(run) {
            return Err(OutputRefusal::Outside);
        }
        let record = read_record(&project, run)?.unwrap_or_else(|| RecordWire {
            schema_version: RECORD_VERSION,
            run_id: run.to_owned(),
            updated_at: now.clone(),
            origin: None,
            artifacts: Vec::new(),
        });
        Ok(Self { project, below: format!("{RUNS}/{run}"), record, now, store: None })
    }

    pub fn open_for_delivery(
        dir: &Path,
        run: &str,
        now: String,
        store: Arc<dyn FileReplacePort>,
    ) -> Result<Self, RunOpenError> {
        if !is_run(run) {
            return Err(RunOpenError::InvalidRecord);
        }
        ProjectFolder::open(dir).and_then(|p| Self::open(p, run, now)).map(|f| f.with_store(store)).map_err(|err| {
            match err {
                OutputRefusal::Io(ErrorKind::InvalidData) => RunOpenError::InvalidRecord,
                other => RunOpenError::Disk(disk_failure(&other).unwrap_or(DiskFailure::ParentBlocked)),
            }
        })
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
        rel: &str,
        expected: ExpectedTarget,
        bytes: &[u8],
        ok: &dyn Fn() -> bool,
    ) -> RawCommit {
        let map_refusal = |e: OutputRefusal| disk_failure(&e).map_or(RawCommit::OccupiedTarget, RawCommit::Disk);
        let root = match (self.project.output(rel), self.project.canonical_directory()) {
            (Ok(_), Ok(root)) => root,
            (Err(e), _) | (_, Err(e)) => return map_refusal(e),
        };
        let Some(store) = self.store.as_deref() else { return RawCommit::Disk(DiskFailure::Other) };
        let (frozen, mut refusal) = (Cell::new(false), None);
        let mut write_staged = |staged: &Path| -> Result<(), FileFailure> {
            OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(staged)
                .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()))
                .map_err(|e| io_file_failure(&e))?;
            if let Err(err) = self.project.output(rel) {
                refusal = Some(err);
                return Err(FileFailure::Outside);
            }
            if !ok() {
                frozen.set(true);
                return Err(FileFailure::Device);
            }
            Ok(())
        };
        let outcome = commit_save(store, &root, rel, expected, &mut write_staged);
        if frozen.get() {
            return RawCommit::Frozen;
        }
        if let Some(e) = refusal {
            return map_refusal(e);
        }
        match outcome {
            CommitOutcome::Saved { new_identity, .. } => RawCommit::Saved(new_identity),
            CommitOutcome::Changed { .. } => RawCommit::Changed,
            CommitOutcome::Failed(FileFailure::Outside | FileFailure::NotAFile | FileFailure::Changed) => {
                RawCommit::OccupiedTarget
            }
            CommitOutcome::Failed(err) => RawCommit::Disk(disk_failure_of_file(err)),
            CommitOutcome::Unknown(_) => RawCommit::Disk(DiskFailure::Other),
        }
    }

    fn ensure_ignored(&self, may_publish: &dyn Fn() -> bool) -> Result<(), FolderStep> {
        let write_err = |f| FolderStep::Io(LocalIoFailure::Write(f));
        let ignored = self
            .project
            .output(".codepuppy/.gitignore")
            .map_err(|e| write_err(disk_failure(&e).unwrap_or(DiskFailure::ParentBlocked)))?;
        if ignored.path().exists() {
            return Ok(());
        }
        match self.commit_project_file(".codepuppy/.gitignore", ExpectedTarget::Absent, b"*\n", may_publish) {
            RawCommit::Saved(_) | RawCommit::Changed => Ok(()),
            RawCommit::Frozen => Err(FolderStep::Frozen),
            RawCommit::OccupiedTarget => Err(write_err(DiskFailure::ParentBlocked)),
            RawCommit::Disk(f) => Err(write_err(f)),
        }
    }

    pub fn ordered_by(&mut self, session: &str) {
        let origin =
            OriginWire { session: session.to_owned(), message: None, part: None, recorded_at: self.now.clone() };
        self.record.origin.get_or_insert(origin);
    }

    pub fn write_status(&self, name: &str, document: &Value, may_publish: PublishCheck<'_>) -> FolderStep {
        let write_err = |f| FolderStep::Io(LocalIoFailure::Write(f));
        if !may_publish() {
            return FolderStep::Frozen;
        }
        if let Err(err) = self.ensure_ignored(may_publish) {
            return err;
        }
        let Ok(mut bytes) = serde_json::to_vec_pretty(document) else { return write_err(DiskFailure::Other) };
        bytes.push(b'\n');
        let rel_path = format!("{}/{name}", self.below);
        let output = match self.project.output(&rel_path) {
            Ok(out) => out,
            Err(e) => return write_err(disk_failure(&e).unwrap_or(DiskFailure::ParentBlocked)),
        };
        let expected = match fs::read(output.path()) {
            Err(e) if e.kind() == ErrorKind::NotFound => ExpectedTarget::Absent,
            Ok(existing) => ExpectedTarget::present_digest(
                RevisionToken::of_bytes(&existing),
                PlatformWorkspaceFs.object_facts(output.path()).and_then(|f| f.identity),
            ),
            Err(e) => return write_err(disk_failure_of_io(&e)),
        };
        match self.commit_project_file(&rel_path, expected, &bytes, may_publish) {
            RawCommit::Saved(_) => FolderStep::Done(()),
            RawCommit::Frozen => FolderStep::Frozen,
            RawCommit::Disk(f) => write_err(f),
            RawCommit::Changed | RawCommit::OccupiedTarget => write_err(DiskFailure::Other),
        }
    }

    fn check_artifacts_parent(&self) -> Result<std::path::PathBuf, DiskFailure> {
        let root_dir = self.project.canonical_directory().map_err(|_| DiskFailure::ParentBlocked)?;
        let (root, artifacts_rel) = (Path::new(root_dir.as_str()), format!("{}/{FILES}", self.below));
        for rel in [".codepuppy", RUNS, self.below.as_str(), artifacts_rel.as_str()] {
            match fs::symlink_metadata(root.join(rel)) {
                Err(e) if e.kind() == ErrorKind::NotFound => break,
                Err(e) => return Err(disk_failure_of_io(&e)),
                Ok(m) if m.file_type().is_symlink() || !m.is_dir() => return Err(DiskFailure::ParentBlocked),
                Ok(_) => {}
            }
        }
        Ok(root.join(artifacts_rel))
    }

    fn read_slot(&self, saved_path: &str) -> Result<Option<(Sha256Digest, u64)>, Option<DiskFailure>> {
        self.check_artifacts_parent().map_err(Some)?;
        let output = self.project.output(&self.full_path(saved_path)).map_err(|e| disk_failure(&e))?;
        match fs::read(output.path()) {
            Ok(bytes) => Ok(Some((Sha256Digest::hash_bytes(&bytes), bytes.len() as u64))),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) if e.kind() == ErrorKind::IsADirectory => Err(None),
            Err(e) => Err(Some(disk_failure_of_io(&e))),
        }
    }

    fn owned_by_other(&self, id: &str, saved_path: &str) -> bool {
        let key = folded(saved_path);
        self.record.artifacts.iter().any(|entry| entry.id() != Some(id) && folded(&entry.local.saved_path) == key)
    }

    #[cfg(test)]
    pub fn saved(&self, id: &str) -> Option<String> {
        match self.inspect(id, None) {
            ObservedFile::RecordedIntact { saved_path, .. } => Some(self.full_path(&saved_path)),
            _ => None,
        }
    }

    fn upsert_and_close(&mut self, id: &str, entry: EntryWire, may_publish: &dyn Fn() -> bool) -> FolderStep {
        if !may_publish() {
            return FolderStep::Frozen;
        }
        let prev = (self.record.artifacts.clone(), self.record.updated_at.clone());
        match self.record.artifacts.iter().position(|existing| existing.id() == Some(id)) {
            Some(known) => self.record.artifacts[known] = entry,
            None => self.record.artifacts.push(entry),
        }
        let closed = self.close(may_publish);
        if closed != FolderStep::Done(()) {
            (self.record.artifacts, self.record.updated_at) = prev;
        }
        closed
    }

    fn entry_wire(&self, saved_path: String, descriptor: &Value, digest: Sha256Digest, bytes: u64) -> EntryWire {
        let hex = digest.to_hex();
        let state = if descriptor.get("sha256").and_then(Value::as_str) == Some(hex.as_str()) {
            FileState::Verified
        } else {
            FileState::Unverified
        };
        EntryWire {
            descriptor: descriptor.clone(),
            local: LocalWire {
                saved_path,
                downloaded_at: self.now.clone(),
                bytes_on_disk: bytes,
                state,
                verified_sha256: Some(hex),
                ..LocalWire::default()
            },
        }
    }
}

impl RunFolderPort for RunFolder {
    fn full_path(&self, saved_path: &str) -> String {
        format!("{}/{saved_path}", self.below)
    }

    fn inspect(&self, id: &str, planned_path: Option<&str>) -> ObservedFile {
        let entry = self.record.artifacts.iter().find(|e| e.id() == Some(id));
        let Some(saved_path) = entry.map(|e| e.local.saved_path.clone()).or_else(|| planned_path.map(str::to_owned))
        else {
            return ObservedFile::Absent;
        };
        if entry.is_none() && (!is_saved_path(&saved_path) || self.owned_by_other(id, &saved_path)) {
            return ObservedFile::Occupied { saved_path };
        }
        match (entry, self.read_slot(&saved_path)) {
            (_, Err(None)) => ObservedFile::Occupied { saved_path },
            (_, Err(Some(failure))) => ObservedFile::ReadFailed { saved_path, failure },
            (Some(_), Ok(None)) => ObservedFile::RecordedMissing { saved_path },
            (None, Ok(None)) => ObservedFile::PlannedAbsent { saved_path },
            (None, Ok(Some((actual_sha256, bytes)))) => {
                ObservedFile::PlannedPresent { saved_path, actual_sha256, bytes }
            }
            (Some(entry), Ok(Some((sha256, bytes)))) => {
                let ok_sha = entry
                    .local
                    .verified_sha256
                    .as_deref()
                    .map_or(entry.local.state != FileState::Mismatch, |rec| rec == sha256.to_hex());
                if ok_sha && bytes == entry.local.bytes_on_disk {
                    ObservedFile::RecordedIntact { saved_path, sha256, bytes }
                } else {
                    ObservedFile::RecordedModified { saved_path }
                }
            }
        }
    }

    fn unplanned(&self, id: &str, name: &str, res: &[String]) -> Result<Vec<(String, Sha256Digest, u64)>, DiskFailure> {
        let artifacts_dir = self.check_artifacts_parent()?;
        let entries = match fs::read_dir(&artifacts_dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(disk_failure_of_io(&e)),
        };
        let named = named_or(id, name);
        let mut excluded: BTreeSet<String> = res.iter().map(|p| folded(p)).collect();
        excluded
            .extend(self.record.artifacts.iter().filter(|e| e.id() != Some(id)).map(|e| folded(&e.local.saved_path)));
        let mut found = Vec::new();
        for item in entries {
            let Ok(entry_name) = item.map_err(|e| disk_failure_of_io(&e))?.file_name().into_string() else { continue };
            let Some(rank) = candidate_rank(&entry_name, id, &named) else { continue };
            let saved_path = format!("{FILES}/{entry_name}");
            if !is_saved_path(&saved_path) || excluded.contains(&folded(&saved_path)) {
                continue;
            }
            match self.read_slot(&saved_path) {
                Ok(Some((sha, len))) => found.push((rank, saved_path, sha, len)),
                Err(Some(failure)) => return Err(failure),
                _ => {}
            }
        }
        found.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        Ok(found.into_iter().map(|(_, path, sha, len)| (path, sha, len)).collect())
    }

    fn choose_free_path(&self, id: &str, name: &str, reserved: &[String]) -> Result<String, DiskFailure> {
        self.check_artifacts_parent()?;
        let named = named_or(id, name);
        let mut taken: BTreeSet<String> =
            self.record.artifacts.iter().map(|own| folded(&own.local.saved_path)).collect();
        taken.extend(reserved.iter().map(|path| folded(path)));
        let (mut attempt, mut path) = (1usize, format!("{FILES}/{named}"));
        loop {
            let occupied_on_disk = match self.project.output(&self.full_path(&path)) {
                Ok(output) => fs::symlink_metadata(output.path()).is_ok(),
                Err(OutputRefusal::Outside | OutputRefusal::NotAFile) => true,
                Err(OutputRefusal::Io(kind)) => return Err(disk_failure_of_io(&io::Error::from(kind))),
            };
            if !taken.contains(&folded(&path)) && !occupied_on_disk {
                return Ok(path);
            }
            let number = if attempt == 1 { String::new() } else { format!("{attempt}-") };
            path = format!("{FILES}/{id}-{number}{named}");
            attempt += 1;
        }
    }

    fn place_new(&mut self, path: &str, spec: FileSpec<'_>, bytes: &[u8], ok: PublishCheck<'_>) -> FolderStep<String> {
        let write_err = |f| FolderStep::Io(LocalIoFailure::Write(f));
        if !is_saved_path(path) {
            return write_err(DiskFailure::ParentBlocked);
        }
        if let Err(failure) = self.check_artifacts_parent() {
            return write_err(failure);
        }
        if self.owned_by_other(spec.id, path) {
            return FolderStep::Conflict;
        }
        if let Err(closed) = self.ensure_ignored(ok) {
            return closed.map(|()| String::new());
        }
        let full = self.full_path(path);
        let new_identity = match self.commit_project_file(&full, ExpectedTarget::Absent, bytes, ok) {
            RawCommit::Saved(new_identity) => new_identity,
            RawCommit::Changed | RawCommit::OccupiedTarget => return FolderStep::Conflict,
            RawCommit::Frozen => return FolderStep::Frozen,
            RawCommit::Disk(f) => return write_err(f),
        };
        let Ok(output) = self.project.output(&full) else { return FolderStep::Conflict };
        if let Some(exp_id) = new_identity
            && PlatformWorkspaceFs.object_facts(output.path()).and_then(|f| f.identity) != Some(exp_id)
        {
            return FolderStep::Conflict;
        }
        let digest = Sha256Digest::hash_bytes(bytes);
        match self.read_slot(path) {
            Ok(Some((sha, len))) if sha == digest && len == bytes.len() as u64 => {}
            Ok(_) | Err(None) => return FolderStep::Conflict,
            Err(Some(failure)) => return write_err(failure),
        }
        let entry = self.entry_wire(path.to_owned(), spec.descriptor, digest, bytes.len() as u64);
        self.upsert_and_close(spec.id, entry, ok).map(|()| full)
    }

    fn adopt(
        &mut self,
        path: &str,
        spec: FileSpec<'_>,
        exp: (Sha256Digest, u64),
        ok: PublishCheck<'_>,
    ) -> FolderStep<String> {
        if !is_saved_path(path) || self.owned_by_other(spec.id, path) {
            return FolderStep::Conflict;
        }
        match self.read_slot(path) {
            Ok(Some(found)) if found == exp => {}
            Ok(_) | Err(None) => return FolderStep::Conflict,
            Err(Some(failure)) => return FolderStep::Io(LocalIoFailure::Read(failure)),
        }
        let full = self.full_path(path);
        let entry = self.entry_wire(path.to_owned(), spec.descriptor, exp.0, exp.1);
        self.upsert_and_close(spec.id, entry, ok).map(|()| full)
    }

    fn mark_modified(&mut self, id: &str, may_publish: &dyn Fn() -> bool) -> FolderStep<Option<String>> {
        let Some(index) = self.record.artifacts.iter().position(|entry| entry.id() == Some(id)) else {
            return FolderStep::Done(None);
        };
        let path = self.full_path(&self.record.artifacts[index].local.saved_path);
        if self.record.artifacts[index].local.state == FileState::Mismatch {
            return FolderStep::Done(Some(path));
        }
        let prev = (self.record.artifacts[index].local.state, self.record.updated_at.clone());
        self.record.artifacts[index].local.state = FileState::Mismatch;
        let closed = self.close(may_publish);
        if closed != FolderStep::Done(()) {
            (self.record.artifacts[index].local.state, self.record.updated_at) = prev;
        }
        closed.map(|()| Some(path))
    }

    fn keep_status(&mut self, said: &Value, may_publish: PublishCheck<'_>) -> FolderStep {
        self.write_status("status.json", said, may_publish)
    }

    fn close(&mut self, may_publish: &dyn Fn() -> bool) -> FolderStep {
        if !may_publish() {
            return FolderStep::Frozen;
        }
        let prev_updated = std::mem::replace(&mut self.record.updated_at, self.now.clone());
        let closed = match serde_json::to_value(&self.record) {
            Ok(record) => self.write_status(RECORD, &record, may_publish),
            Err(_) => FolderStep::Io(LocalIoFailure::Write(DiskFailure::Other)),
        };
        if closed != FolderStep::Done(()) {
            self.record.updated_at = prev_updated;
        }
        closed
    }
}

/// The record of `run`; `None` when it has none. A folder that was copied from another run has none of its own.
fn read_record(project: &ProjectFolder, run: &str) -> Result<Option<RecordWire>, OutputRefusal> {
    let invalid = || OutputRefusal::Io(ErrorKind::InvalidData);
    let output = project
        .output(&format!("{RUNS}/{run}/{RECORD}"))
        .map_err(|e| if matches!(e, OutputRefusal::Io(_)) { e } else { invalid() })?;
    match fs::metadata(output.path()) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
        Ok(found) if found.len() <= MAX_RECORD_BYTES => {}
        Ok(_) => return Err(invalid()),
    }
    let record: RecordWire = serde_json::from_slice(&fs::read(output.path())?).map_err(|_| invalid())?;
    let is_sound = record.schema_version == RECORD_VERSION
        && record.run_id == run
        && record.artifacts.iter().all(|entry| entry.id().is_some() && is_saved_path(&entry.local.saved_path));
    if is_sound { Ok(Some(record)) } else { Err(invalid()) }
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
    let Some(parent) = project.output(&format!("{RUNS}/{RECORD}"))?.path().parent().map(Path::to_path_buf) else {
        return Ok(Vec::new());
    };
    let listed = match fs::read_dir(parent) {
        Ok(listed) => listed,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut runs = Vec::new();
    for entry in listed.take(MAX_LISTED) {
        let entry = entry?;
        if let Ok(run) = entry.file_name().into_string()
            && is_run(&run)
            && entry.file_type()?.is_dir()
        {
            runs.push(saved_run(project, run, &entry.path()));
        }
    }
    runs.sort_by(|one, other| (other.updated_at, &one.run).cmp(&(one.updated_at, &other.run)));
    Ok(runs)
}

fn saved_run(project: &ProjectFolder, run: String, folder: &Path) -> SavedRun {
    let record = read_record(project, &run);
    let below = |path: &str| format!("{RUNS}/{run}/{path}");
    let on_disk = |path: &str| match fs::symlink_metadata(folder.join(path)) {
        Ok(found) => Ok(found.is_file().then_some(found.len())),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => Ok(None),
        Err(error) => Err(error),
    };
    let mut files: Vec<SavedFile> = record
        .iter()
        .flatten()
        .flat_map(|record| &record.artifacts)
        .map(|EntryWire { descriptor, local }| {
            let (bytes, state) = match on_disk(&local.saved_path) {
                Ok(None) => (descriptor.get("size").and_then(Value::as_u64), FileState::Missing),
                Ok(Some(bytes)) if bytes != local.bytes_on_disk => (Some(bytes), FileState::Mismatch),
                Ok(Some(bytes)) if local.state == FileState::Missing => (Some(bytes), FileState::Unverified),
                Ok(Some(bytes)) => (Some(bytes), local.state),
                // Nobody could look, so there is only what was written down.
                Err(_) => (Some(local.bytes_on_disk), FileState::Unverified),
            };
            let last = local.saved_path.rsplit('/').next().unwrap_or(&local.saved_path);
            SavedFile {
                name: descriptor.get("name").and_then(Value::as_str).unwrap_or(last).to_owned(),
                id: descriptor.get("id").and_then(Value::as_str).map(str::to_owned),
                path: below(&local.saved_path),
                bytes,
                state: Some(state),
            }
        })
        .collect();
    let recorded: BTreeSet<String> = files.iter().map(|file| file.path.clone()).collect();
    let (mut open, mut listed, mut others) = (vec![String::from(FILES)], 0, Vec::new());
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
    let (is_readable, record) = (record.is_ok(), record.ok().flatten());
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

        fn commit_file(
            &self,
            req: &mut codepuppy_workspace::FileCommitRequest<'_>,
            files: &dyn FolderFilesPort,
        ) -> CommitOutcome {
            use codepuppy_workspace::{
                COMMIT_ASIDE_PREFIX, COMMIT_STAGE_PREFIX, CommitOps, CommitSlot, CommitSource, ExchangeResult,
                HardLinkResult, MoveAsideResult, ObjectKind, PlaceholderResult, TargetMatch, TargetState,
                commit_target,
            };
            use std::sync::atomic::{AtomicU64, Ordering};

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
                    if let Err(err) = OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&staged)
                        .and_then(|mut f| f.write_all(slice))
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
                        Ok(_) => {
                            PlaceholderResult::Created(self.files.object_facts(self.target).and_then(|f| f.identity))
                        }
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
        assert_eq!(
            folder.write_status("status.json", &json!({ "job_id": "job_1", "status": "completed" }), &|| true),
            FolderStep::Done(())
        );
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

    /// The system does not let anybody look into the folder of the files. That says nothing of what is in it, least of all
    /// that it is gone.
    #[cfg(unix)]
    #[test]
    fn a_file_nobody_could_look_at_is_not_missing() {
        use std::os::unix::fs::PermissionsExt;

        let place = Place::new("unseen");
        let mut folder = place.run("job_1", EARLY);
        for (id, name) in [("art_a", "a.md"), ("art_b", "b.md")] {
            save(&mut folder, id, name, b"first", true);
        }
        let files = place.path(".codepuppy/runs/job_1/artifacts");
        fs::remove_file(files.join("b.md")).unwrap();
        let states = || {
            let runs = saved_runs(&place.0).unwrap();
            runs[0].files.iter().map(|file| (file.bytes, file.state)).collect::<Vec<_>>()
        };
        let seen = states();
        fs::set_permissions(&files, fs::Permissions::from_mode(0o000)).unwrap();
        let unseen = states();
        fs::set_permissions(&files, fs::Permissions::from_mode(0o755)).unwrap();
        let known = |state| (Some(5), Some(state));
        assert_eq!(seen, [known(FileState::Verified), known(FileState::Missing)]);
        assert_eq!(unseen, [known(FileState::Unverified); 2]);
        assert_eq!(states(), seen);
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
        let adopted = RunFolderPort::adopt(
            &mut folder,
            "artifacts/report.md",
            FileSpec { id: "art_a", name: "report.md", descriptor: &desc },
            (digest, 5),
            &|| true,
        );
        assert_eq!(adopted, FolderStep::Done(String::from(".codepuppy/runs/job_1/artifacts/report.md")));
        let entries: Vec<_> = fs::read_dir(landed.parent().unwrap()).unwrap().collect();
        assert_eq!(entries.len(), 1, "adopting must never create a duplicate file");

        // Concurrent/existing file at target path: place_new reports Occupied without overwriting.
        let occupied = place.path(".codepuppy/runs/job_1/artifacts/other.md");
        fs::write(&occupied, b"user concurrent file").unwrap();
        let other_desc = descriptor("art_b", "other.md", Some(b"cloud"));
        let outcome = RunFolderPort::place_new(
            &mut folder,
            "artifacts/other.md",
            FileSpec { id: "art_b", name: "other.md", descriptor: &other_desc },
            b"cloud",
            &|| true,
        );
        assert_eq!(outcome, FolderStep::Conflict);
        assert_eq!(fs::read(&occupied).unwrap(), b"user concurrent file");
    }

    #[test]
    fn volume_refusing_hard_links_saves_status_artifacts_and_never_overwrites_or_adopts_partials() {
        use codepuppy_cloud::delivery::{DeliveryOrder, FileBytes, FileSpec, FileStep, deliver_file};

        let place = Place::new("no-hardlinks-port");
        let mut folder = place.run("job_nolink", EARLY).with_store(Arc::new(TestCommitStore::without_hard_links()));
        assert_eq!(
            folder.write_status("status.json", &json!({ "job_id": "job_nolink", "status": "completed" }), &|| true),
            FolderStep::Done(())
        );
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
        let outcome = RunFolderPort::place_new(
            &mut folder,
            "artifacts/taken.md",
            FileSpec { id: "art_taken", name: "taken.md", descriptor: &taken_desc },
            b"cloud",
            &|| true,
        );
        assert_eq!(outcome, FolderStep::Conflict);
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

        // 3. Other content (different bytes) produces FolderStep::Conflict, distinct from I/O failures.
        fs::write(&report, b"other").unwrap();
        assert_eq!(
            RunFolderPort::adopt(
                &mut folder,
                "artifacts/report.md",
                FileSpec { id: "art_a", name: "report.md", descriptor: &desc },
                (digest, 5),
                &|| true,
            ),
            FolderStep::Conflict
        );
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
        let outcome = RunFolderPort::place_new(
            &mut folder,
            "artifacts/report.md",
            FileSpec { id: "art_a", name: "report.md", descriptor: &desc },
            b"first",
            &|| true,
        );
        assert_eq!(
            fs::read(place.path(".codepuppy/runs/job_1/artifacts/report.md")).unwrap(),
            b"USER!",
            "user's file must remain intact"
        );
        assert_eq!(
            outcome,
            FolderStep::Conflict,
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
