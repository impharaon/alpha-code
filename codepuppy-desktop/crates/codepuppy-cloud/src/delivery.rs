//! The way of what a task made from the cloud to the folder it was ordered for. A job that ended with an
//! order stays on record until its files are saved, also over a restart. An answer that was lost is asked for
//! again: soon at first, then seldom, and never by sending the task anew.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{AccountEpoch, AccountId, CanonicalDirectory, CloudJobId, RequestId, SessionId};
use codepuppy_contracts::ports::MonotonicInstant;
use codepuppy_contracts::primitives::{Sha256Digest, UtcTimestamp};
use codepuppy_contracts::storage::StorageFailure;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::activity::{JobPhase, JobStatus, RunActivity, RunPhase};
use crate::artifact::ArtifactRef;
use crate::calls::Hearer;
use crate::jobs::{CloudContext, CloudFailure, CloudJobService, DispatchOutcome, LedgerExit, PendingRun};
use crate::schedules::{About, read};
use crate::tasks::TaskOrder;
use crate::tools::{CloudRequestPlanner, CloudRoute, CloudToolCall, FirstPartyCloudTool};
use crate::{AccountEpochPort, CloudStoragePorts, DomainError};

/// The pauses after the first attempts that got no answer, and the pause after any later one.
pub(crate) const SOON: [u64; 4] = [1, 2, 4, 8];
const SELDOM: u64 = 120;
const SECOND: u64 = 1_000_000_000;

/// How far one file of a due run is on its way to disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FileDeliveryState {
    /// Target path chosen and persisted before writing bytes to disk (I-45/I-46).
    /// After a kill before manifest commit, disk content at `saved_path` is checked against
    /// `sha256` before deciding whether the file already landed.
    Planned,
    /// Delivered to disk and recorded in the run manifest (or kept intact after user edits).
    /// Retrying missing sibling files must not re-download or overwrite it.
    Delivered,
}

/// Persisted delivery plan and settled path of one file of a due run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrackedFile {
    pub id: String,
    pub saved_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<Sha256Digest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    pub state: FileDeliveryState,
}

/// Why a local run folder operation could not read or write (distinct from conflicting content).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DiskFailure {
    /// Disk full or quota exhausted (`ENOSPC` / `EDQUOT`).
    NoSpace,
    /// Missing read or write permission (`EACCES` / `EPERM` / read-only filesystem).
    PermissionDenied,
    /// A file or symlink blocks a required parent directory of the run folder.
    ParentBlocked,
    /// Another local filesystem I/O failure.
    Other,
}

/// Whether a local filesystem failure happened while reading or while writing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LocalIoFailure {
    Read(DiskFailure),
    Write(DiskFailure),
}

impl LocalIoFailure {
    pub const fn disk(self) -> DiskFailure {
        match self {
            Self::Read(disk) | Self::Write(disk) => disk,
        }
    }
}

/// What the platform observed in the run manifest (`artifacts.json`) and on disk for one file id.
/// Pure facts reported by the adapter; `codepuppy-cloud` decides what follows (I-45/I-46).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ObservedFile {
    /// Recorded in `artifacts.json` at `saved_path`, and disk content still matches its recorded digest.
    RecordedIntact { saved_path: String, sha256: Sha256Digest, bytes: u64 },
    /// Recorded in `artifacts.json` at `saved_path`, and disk content exists with different bytes
    /// (modified by the user after delivery).
    RecordedModified { saved_path: String },
    /// Recorded in `artifacts.json` at `saved_path`, and the file is absent from disk.
    RecordedMissing { saved_path: String },
    /// Absent from `artifacts.json`, and a regular file exists at `saved_path` with these content facts.
    PlannedPresent { saved_path: String, actual_sha256: Sha256Digest, bytes: u64 },
    /// Absent from `artifacts.json`, and `saved_path` does not exist on disk.
    PlannedAbsent { saved_path: String },
    /// Absent from `artifacts.json` and no planned path exists yet.
    Absent,
    /// Another artifact, symlink, directory or out-of-project entry occupies `saved_path` ("other content").
    Occupied { saved_path: String },
    /// Local filesystem could not read `saved_path` (e.g. missing read permission or I/O error).
    ReadFailed { saved_path: String, failure: DiskFailure },
}

/// Single domain decision for delivering one file of a cloud run (I-45/I-46).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileDeliveryAction {
    /// Already delivered intact; do not download or write.
    AlreadyDelivered { saved_path: String, sha256: Option<Sha256Digest>, bytes: Option<u64> },
    /// Already delivered earlier and later edited by the user; preserve the user's file, downgrade
    /// manifest state to `Mismatch`, and do not re-download, overwrite or duplicate.
    KeepModified { saved_path: String },
    /// A planned or natural write landed before a kill prior to manifest commit; adopt it into
    /// `artifacts.json` without writing a second copy.
    AdoptLanded { saved_path: String, sha256: Sha256Digest, bytes: u64 },
    /// Absent from manifest with a file already at `planned_path`, and neither tracked nor announced
    /// digest was known upfront: fetch bytes, adopt if identical, otherwise save beside it under a free name.
    FetchAndAdoptOrPlaceAside { planned_path: String, disk_sha256: Sha256Digest, disk_bytes: u64 },
    /// Download (if remote) and place via `put_where_free` at `planned_path` (or a fresh free name
    /// beside whatever already occupies the old path).
    FetchAndPlace { planned_path: Option<String> },
    /// Local filesystem failed to read the path; retry under the domain schedule and user retry.
    ReadFailed { failure: DiskFailure },
}

/// Decides how to handle one file of a run from what `codepuppy-cloud` noted (`tracked`), what the
/// cloud announced (`announced_sha256`), and what the platform observed (`observed`).
pub fn decide_file_delivery(
    tracked: Option<&TrackedFile>,
    announced_sha256: Option<Sha256Digest>,
    observed: &ObservedFile,
) -> FileDeliveryAction {
    let is_delivered = tracked.is_some_and(|file| file.state == FileDeliveryState::Delivered);
    let already =
        |p: &String, sha256, bytes| FileDeliveryAction::AlreadyDelivered { saved_path: p.clone(), sha256, bytes };
    match observed {
        ObservedFile::RecordedIntact { saved_path, sha256, bytes } => already(saved_path, Some(*sha256), Some(*bytes)),
        ObservedFile::RecordedModified { saved_path } => {
            FileDeliveryAction::KeepModified { saved_path: saved_path.clone() }
        }
        ObservedFile::RecordedMissing { saved_path } | ObservedFile::PlannedAbsent { saved_path } if is_delivered => {
            already(saved_path, tracked.and_then(|f| f.sha256), tracked.and_then(|f| f.size))
        }
        ObservedFile::RecordedMissing { saved_path } | ObservedFile::PlannedAbsent { saved_path } => {
            FileDeliveryAction::FetchAndPlace { planned_path: Some(saved_path.clone()) }
        }
        ObservedFile::PlannedPresent { saved_path, actual_sha256, bytes } => {
            let tracked_sha = tracked.and_then(|file| file.sha256);
            let matches_tracked = tracked_sha.is_some_and(|exp| exp == *actual_sha256);
            let matches_announced = announced_sha256.is_none_or(|exp| exp == *actual_sha256);
            let matches_size = tracked.and_then(|file| file.size).is_none_or(|exp| exp == *bytes);
            if (matches_tracked || (tracked_sha.is_none() && announced_sha256.is_some()))
                && matches_announced
                && matches_size
            {
                FileDeliveryAction::AdoptLanded {
                    saved_path: saved_path.clone(),
                    sha256: *actual_sha256,
                    bytes: *bytes,
                }
            } else if is_delivered {
                FileDeliveryAction::KeepModified { saved_path: saved_path.clone() }
            } else if tracked_sha.is_none() && announced_sha256.is_none() {
                FileDeliveryAction::FetchAndAdoptOrPlaceAside {
                    planned_path: saved_path.clone(),
                    disk_sha256: *actual_sha256,
                    disk_bytes: *bytes,
                }
            } else {
                FileDeliveryAction::FetchAndPlace { planned_path: None }
            }
        }
        ObservedFile::Absent | ObservedFile::Occupied { .. } => {
            FileDeliveryAction::FetchAndPlace { planned_path: None }
        }
        ObservedFile::ReadFailed { failure, .. } => FileDeliveryAction::ReadFailed { failure: *failure },
    }
}

/// Platform facts reported when opening a run folder for delivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunOpenError {
    InvalidRecord,
    Disk(DiskFailure),
}

/// Outcome of a mutating run-folder step (`place_new`, `adopt_existing`, `mark_modified`, `close`, `write_status`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderStep<T = ()> {
    Done(T),
    /// Existing target path holds other content or disappeared before adoption.
    Conflict,
    Io(LocalIoFailure),
    Frozen,
}

impl<T> FolderStep<T> {
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> FolderStep<U> {
        match self {
            Self::Done(value) => FolderStep::Done(f(value)),
            Self::Conflict => FolderStep::Conflict,
            Self::Io(failure) => FolderStep::Io(failure),
            Self::Frozen => FolderStep::Frozen,
        }
    }
}

pub type PublishCheck<'a> = &'a dyn Fn() -> bool;

/// Platform port for inspecting and placing files in one run folder (`.codepuppy/runs/<job>`).
/// The adapter reports disk/manifest facts and commits through `codepuppy-storage`; `codepuppy-cloud`
/// owns the delivery order and every decision (I-45/I-46).
pub trait RunFolderPort {
    fn full_path(&self, saved_path: &str) -> String;
    fn inspect(&self, id: &str, planned_path: Option<&str>) -> ObservedFile;
    fn unplanned(&self, id: &str, name: &str, res: &[String]) -> Result<Vec<(String, Sha256Digest, u64)>, DiskFailure>;
    fn choose_free_path(&self, id: &str, name: &str, reserved: &[String]) -> Result<String, DiskFailure>;
    fn place_new(&mut self, path: &str, spec: FileSpec<'_>, bytes: &[u8], ok: PublishCheck<'_>) -> FolderStep<String>;
    fn adopt(
        &mut self,
        path: &str,
        spec: FileSpec<'_>,
        exp: (Sha256Digest, u64),
        ok: PublishCheck<'_>,
    ) -> FolderStep<String>;
    fn mark_modified(&mut self, id: &str, may_publish: PublishCheck<'_>) -> FolderStep<Option<String>>;
    /// Keeps what the cloud said of the end of the run beside its files.
    fn keep_status(&mut self, said: &Value, may_publish: PublishCheck<'_>) -> FolderStep;
    fn close(&mut self, may_publish: PublishCheck<'_>) -> FolderStep;
}

/// Where the bytes for one file of a run come from: inline (`answer.md`) or fetched on demand.
pub enum FileBytes<'a> {
    Inline(&'a [u8]),
    Fetch { announced_sha256: Option<Sha256Digest>, read: &'a dyn Fn() -> Result<Vec<u8>, DomainError> },
}

/// Metadata identifying one file to deliver into a run folder.
#[derive(Clone, Copy)]
pub struct FileSpec<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub descriptor: &'a Value,
}

/// Outcome of delivering one file of a run through [`deliver_file`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileStep {
    Done(String),
    /// Local filesystem failed to read or write (e.g. full disk or missing permission); retryable.
    IoFailed(LocalIoFailure),
    Missing,
    Unanswered,
    Frozen,
}

impl FileStep {
    pub fn of_error(error: &DomainError) -> Self {
        match Attempt::of_error(error) {
            Attempt::Frozen => Self::Frozen,
            Attempt::Failed => Self::Missing,
            Attempt::LocalFailed(failure) => Self::IoFailed(failure),
            Attempt::Unanswered | Attempt::Saved => Self::Unanswered,
        }
    }
}

/// Who authorizes and tracks a file delivery.
pub enum DeliveryOrder<'a> {
    /// A due run in [`CloudJobService`]: persists its plan before writing and marks delivered after.
    Tracked {
        jobs: &'a CloudJobService,
        job: &'a CloudJobId,
        origin_epoch: AccountEpoch,
        account: &'a dyn AccountEpochPort,
        storage: &'a dyn CloudStoragePorts,
    },
    /// No tracked `DueRun`, but bound to an active account epoch.
    Account { origin_epoch: AccountEpoch, account: &'a dyn AccountEpochPort },
    /// Local folder-only write with no `DueRun` or active cloud session.
    Local,
}

impl DeliveryOrder<'_> {
    fn check_epoch(origin_epoch: AccountEpoch, account: &dyn AccountEpochPort) -> Result<(), DomainError> {
        if account.current_epoch() == origin_epoch { Ok(()) } else { Err(DomainError::StaleEpoch) }
    }

    pub fn plan(&self, file_id: &str) -> Result<(Option<TrackedFile>, Vec<String>), DomainError> {
        match self {
            Self::Tracked { jobs, job, origin_epoch, account, .. } => {
                jobs.with_due_mut(job, *origin_epoch, *account, |due| {
                    let own = due.files.iter().find(|f| f.id == file_id).cloned();
                    let res = due.files.iter().filter(|f| f.id != file_id).map(|f| f.saved_path.clone()).collect();
                    (own, res)
                })
            }
            Self::Account { origin_epoch, account } => {
                Self::check_epoch(*origin_epoch, *account).map(|()| (None, Vec::new()))
            }
            Self::Local => Ok((None, Vec::new())),
        }
    }

    pub fn authorize(&self) -> Result<(), DomainError> {
        match self {
            Self::Tracked { jobs, job, origin_epoch, account, .. } => {
                jobs.with_due_mut(job, *origin_epoch, *account, |_| ())
            }
            Self::Account { origin_epoch, account } => Self::check_epoch(*origin_epoch, *account),
            Self::Local => Ok(()),
        }
    }

    pub fn record_plan(&self, file: TrackedFile) -> Result<TrackedFile, DomainError> {
        match self {
            Self::Tracked { jobs, job, origin_epoch, account, storage } => {
                let (before, planned) = jobs.with_due_mut(job, *origin_epoch, *account, |due| {
                    (due.files.clone(), upsert_tracked(&mut due.files, file, FileDeliveryState::Planned))
                })?;
                if let Err(error) = jobs.persist(*storage) {
                    if let Some(due) = jobs.ledger().document.due.iter_mut().find(|due| due.job == **job) {
                        due.files = before;
                    }
                    return Err(error);
                }
                Ok(planned)
            }
            Self::Account { .. } | Self::Local => self.authorize().map(|()| file),
        }
    }

    pub fn mark_delivered(&self, file: TrackedFile) -> Result<(), DomainError> {
        match self {
            Self::Tracked { jobs, job, origin_epoch, account, storage } => {
                jobs.with_due_mut(job, *origin_epoch, *account, |due| {
                    upsert_tracked(&mut due.files, file, FileDeliveryState::Delivered);
                })?;
                jobs.persist_best_effort(*storage);
                Ok(())
            }
            Self::Account { .. } | Self::Local => self.authorize(),
        }
    }

    pub fn note_answer(&self, answer: Option<String>) {
        if let (Self::Tracked { jobs, job, origin_epoch, account, storage }, Some(ans)) = (self, answer)
            && jobs.with_due_mut(job, *origin_epoch, *account, |due| {
                (due.answer.as_ref() != Some(&ans)).then(|| due.answer = Some(ans)).is_some()
            }) == Ok(true)
        {
            jobs.persist_best_effort(*storage);
        }
    }
}

type Landed = (String, String, Option<Sha256Digest>, Option<u64>);

fn ensure_bytes<'a>(source: &'a FileBytes<'a>, owned: &'a mut Option<Vec<u8>>) -> Result<&'a [u8], FileStep> {
    if owned.is_none() {
        match source {
            FileBytes::Inline(bytes) => return Ok(bytes),
            FileBytes::Fetch { read, .. } => *owned = Some(read().map_err(|e| FileStep::of_error(&e))?),
        }
    }
    Ok(owned.as_deref().unwrap_or_default())
}

fn place_bytes(
    order: &DeliveryOrder<'_>,
    folder: &mut dyn RunFolderPort,
    spec: FileSpec<'_>,
    bytes: &[u8],
    mut preferred: Option<String>,
    reserved: &mut Vec<String>,
) -> Result<Landed, FileStep> {
    let (digest, size) = (Sha256Digest::hash_bytes(bytes), bytes.len() as u64);
    loop {
        order.authorize().map_err(|e| FileStep::of_error(&e))?;
        let saved_path = match preferred.take() {
            Some(path) => path,
            None => folder
                .choose_free_path(spec.id, spec.name, reserved)
                .map_err(|f| FileStep::IoFailed(LocalIoFailure::Read(f)))?,
        };
        let planned = TrackedFile {
            id: spec.id.to_owned(),
            saved_path,
            sha256: Some(digest),
            size: Some(size),
            state: FileDeliveryState::Planned,
        };
        let saved_path = order.record_plan(planned).map_err(|e| FileStep::of_error(&e))?.saved_path;
        order.authorize().map_err(|e| FileStep::of_error(&e))?;
        match folder.place_new(&saved_path, spec, bytes, &|| order.authorize().is_ok()) {
            FolderStep::Done(full_path) => return Ok((full_path, saved_path, Some(digest), Some(size))),
            FolderStep::Conflict => reserved.push(saved_path),
            FolderStep::Io(f) => return Err(FileStep::IoFailed(f)),
            FolderStep::Frozen => return Err(FileStep::Frozen),
        }
    }
}

/// Executes the complete, crash-safe, account-authorized delivery order for one file of a run.
pub fn deliver_file(
    order: &DeliveryOrder<'_>,
    folder: &mut dyn RunFolderPort,
    spec: FileSpec<'_>,
    source: FileBytes<'_>,
) -> FileStep {
    deliver_step(order, folder, spec, source, &mut Vec::new()).map_or_else(|step| step, FileStep::Done)
}

fn deliver_step(
    order: &DeliveryOrder<'_>,
    folder: &mut dyn RunFolderPort,
    spec: FileSpec<'_>,
    source: FileBytes<'_>,
    claimed_in_run: &mut Vec<String>,
) -> Result<String, FileStep> {
    let auth = || order.authorize().map_err(|e| FileStep::of_error(&e));
    let (tracked, mut reserved) = order.plan(spec.id).map_err(|e| FileStep::of_error(&e))?;
    reserved.extend_from_slice(claimed_in_run);
    let observed = folder.inspect(spec.id, tracked.as_ref().map(|file| file.saved_path.as_str()));
    let announced = match &source {
        FileBytes::Inline(b) => Some(Sha256Digest::hash_bytes(b)),
        FileBytes::Fetch { announced_sha256, .. } => *announced_sha256,
    };
    let mut owned = None;
    let mut action = if tracked.is_none() && observed == ObservedFile::Absent {
        let candidates =
            folder.unplanned(spec.id, spec.name, &reserved).map_err(|f| FileStep::IoFailed(LocalIoFailure::Read(f)))?;
        let target = match (announced, candidates.is_empty()) {
            (Some(exp), false) => Some((exp, None)),
            (None, false) => {
                let b = ensure_bytes(&source, &mut owned)?;
                Some((Sha256Digest::hash_bytes(b), Some(b.len() as u64)))
            }
            _ => None,
        };
        let matched = target.and_then(|(exp_sha, exp_len)| {
            candidates.iter().find(|(_, s, l)| *s == exp_sha && exp_len.is_none_or(|n| *l == n)).cloned()
        });
        for (path, _, _) in candidates {
            if matched.as_ref().is_none_or(|(chosen, _, _)| chosen != &path) {
                reserved.push(path);
            }
        }
        match matched {
            Some((saved_path, sha256, bytes)) => FileDeliveryAction::AdoptLanded { saved_path, sha256, bytes },
            None => FileDeliveryAction::FetchAndPlace { planned_path: None },
        }
    } else {
        decide_file_delivery(tracked.as_ref(), announced, &observed)
    };

    if let FileDeliveryAction::FetchAndAdoptOrPlaceAside { planned_path, disk_sha256, disk_bytes } = action {
        let bytes = ensure_bytes(&source, &mut owned)?;
        action = if Sha256Digest::hash_bytes(bytes) == disk_sha256 && bytes.len() as u64 == disk_bytes {
            FileDeliveryAction::AdoptLanded { saved_path: planned_path, sha256: disk_sha256, bytes: disk_bytes }
        } else {
            reserved.push(planned_path);
            FileDeliveryAction::FetchAndPlace { planned_path: None }
        };
    }

    let (full_path, saved_path, sha256, size) = match action {
        FileDeliveryAction::AlreadyDelivered { saved_path, sha256, bytes } => {
            (folder.full_path(&saved_path), saved_path, sha256, bytes)
        }
        FileDeliveryAction::KeepModified { saved_path } => {
            auth()?;
            match folder.mark_modified(spec.id, &|| auth().is_ok()) {
                FolderStep::Done(marked) => (
                    marked.unwrap_or_else(|| folder.full_path(&saved_path)),
                    saved_path,
                    tracked.as_ref().and_then(|f| f.sha256).or(announced),
                    tracked.as_ref().and_then(|f| f.size),
                ),
                FolderStep::Io(f) => return Err(FileStep::IoFailed(f)),
                FolderStep::Frozen | FolderStep::Conflict => return Err(FileStep::Frozen),
            }
        }
        FileDeliveryAction::AdoptLanded { saved_path, sha256, bytes } => {
            auth()?;
            match folder.adopt(&saved_path, spec, (sha256, bytes), &|| auth().is_ok()) {
                FolderStep::Done(full_path) => (full_path, saved_path, Some(sha256), Some(bytes)),
                FolderStep::Conflict => {
                    reserved.push(saved_path);
                    place_bytes(order, folder, spec, ensure_bytes(&source, &mut owned)?, None, &mut reserved)?
                }
                FolderStep::Io(f) => return Err(FileStep::IoFailed(f)),
                FolderStep::Frozen => return Err(FileStep::Frozen),
            }
        }
        FileDeliveryAction::FetchAndPlace { planned_path } => {
            place_bytes(order, folder, spec, ensure_bytes(&source, &mut owned)?, planned_path, &mut reserved)?
        }
        FileDeliveryAction::ReadFailed { failure } => return Err(FileStep::IoFailed(LocalIoFailure::Read(failure))),
        FileDeliveryAction::FetchAndAdoptOrPlaceAside { .. } => return Err(FileStep::Unanswered),
    };
    claimed_in_run.push(saved_path.clone());
    let done = TrackedFile { id: spec.id.to_owned(), saved_path, sha256, size, state: FileDeliveryState::Delivered };
    order.mark_delivered(done).map_err(|e| FileStep::of_error(&e))?;
    Ok(full_path)
}

/// What the record of a run calls its answer. No cloud artifact id takes this form.
pub const ANSWER_FILE_ID: &str = "answer";

fn deliver_inline_answer(
    order: &DeliveryOrder<'_>,
    folder: &mut dyn RunFolderPort,
    says: &str,
    claimed: &mut Vec<String>,
) -> FileStep {
    let bytes = says.as_bytes();
    let sha256 = Sha256Digest::hash_bytes(bytes).to_hex();
    let descriptor = serde_json::json!({
        "id": ANSWER_FILE_ID, "name": "answer.md", "mime": "text/markdown", "size": bytes.len(), "sha256": sha256,
    });
    let spec = FileSpec { id: ANSWER_FILE_ID, name: "answer.md", descriptor: &descriptor };
    deliver_step(order, folder, spec, FileBytes::Inline(bytes), claimed).map_or_else(|s| s, FileStep::Done)
}

/// Result of delivering all files (and optional `answer.md`) of a completed cloud run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunDelivery {
    pub paths: Vec<String>,
    pub missing: u32,
    pub attempt: Attempt,
}

impl RunDelivery {
    /// Whether some of the files may still come: the cloud or this disk did not do its part yet, or the account left.
    pub const fn awaits(&self) -> bool {
        matches!(self.attempt, Attempt::Unanswered | Attempt::LocalFailed(_) | Attempt::Frozen)
    }

    /// Whether they wait for this machine.
    pub const fn is_local_blocked(&self) -> bool {
        matches!(self.attempt, Attempt::LocalFailed(_))
    }
}

/// Saves or preserves `answer.md` under `order` without overwriting user edits or crossing an account change.
pub fn deliver_answer(order: &DeliveryOrder<'_>, folder: &mut dyn RunFolderPort, says: Option<&str>) -> Option<String> {
    order.authorize().ok()?;
    match says {
        Some(says) => match deliver_inline_answer(order, folder, says, &mut Vec::new()) {
            FileStep::Done(path) => Some(path),
            _ => None,
        },
        None => match folder.inspect(ANSWER_FILE_ID, None) {
            ObservedFile::RecordedIntact { saved_path, .. } => Some(folder.full_path(&saved_path)),
            _ => None,
        },
    }
}

fn absorb_step(step: FileStep, paths: &mut Vec<String>, missing: &mut u32) -> Option<Attempt> {
    match step {
        FileStep::Done(path) => {
            paths.push(path);
            None
        }
        FileStep::IoFailed(failure) => Some(Attempt::LocalFailed(failure)),
        FileStep::Missing => {
            *missing += 1;
            None
        }
        FileStep::Unanswered => Some(Attempt::Unanswered),
        FileStep::Frozen => Some(Attempt::Frozen),
    }
}

/// Delivers optional `answer.md` and every `listed` artifact of a run in domain order.
pub fn deliver_run_files(
    order: &DeliveryOrder<'_>,
    folder: &mut dyn RunFolderPort,
    answer: Option<&str>,
    listed: &[MadeFile],
    read_artifact: &dyn Fn(&ArtifactRef) -> Result<Vec<u8>, DomainError>,
) -> RunDelivery {
    let (mut paths, mut missing, mut claimed_in_run) = (Vec::new(), 0u32, Vec::new());
    if let Some(says) = answer
        && let Some(stop) =
            absorb_step(deliver_inline_answer(order, folder, says, &mut claimed_in_run), &mut paths, &mut missing)
    {
        return RunDelivery { paths, missing, attempt: stop };
    }
    for MadeFile { name, descriptor, artifact } in listed {
        let Some(artifact) = artifact else {
            missing += 1;
            continue;
        };
        let read = || read_artifact(artifact);
        let spec = FileSpec { id: artifact.id(), name, descriptor };
        let bytes = FileBytes::Fetch { announced_sha256: artifact.sha256(), read: &read };
        let step = deliver_step(order, folder, spec, bytes, &mut claimed_in_run).map_or_else(|s| s, FileStep::Done);
        if let Some(stop) = absorb_step(step, &mut paths, &mut missing) {
            return RunDelivery { paths, missing, attempt: stop };
        }
    }
    if let Err(error) = order.authorize() {
        return RunDelivery { paths, missing, attempt: Attempt::of_error(&error) };
    }
    if matches!(order, DeliveryOrder::Tracked { .. })
        && let Some(stop) = Attempt::of_status_write(folder.close(&|| order.authorize().is_ok()))
    {
        return RunDelivery { paths, missing, attempt: stop };
    }
    let attempt = if missing == 0 { Attempt::Saved } else { Attempt::Failed };
    RunDelivery { paths, missing, attempt }
}

/// A job that ended and whose files are not saved yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DueRun {
    pub request_id: RequestId,
    /// Whose it is. Nobody else has its files.
    pub account: AccountId,
    pub job: CloudJobId,
    pub order: TaskOrder,
    pub phase: JobPhase,
    /// What kind of work it is, as the cloud says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Why it made nothing, as the cloud says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// What the completed job said in words, kept across restarts while files finish delivering.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    /// Latest local disk/permission failure blocking file delivery, kept across restarts for page retry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_failure: Option<LocalIoFailure>,
    /// Terminal artifact/record failure on the last delivery attempt; stays persisted on disk
    /// (not auto-polled) until the user retries (`hurry`) or puts it aside (I-46).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub delivery_failed: bool,
    pub created_at: UtcTimestamp,
    pub ended_at: UtcTimestamp,
    /// Per-file delivery plans and delivered records, persisted before writing bytes to disk (I-45/I-46).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<TrackedFile>,
}

/// What the cloud said of the end of a task, in the folder of its files.
pub const STATUS_FILE: &str = "status.json";

/// A task of a chat that ended and whose files are here, until that chat goes on with them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunReturn {
    /// Whose it is. The chat goes on for nobody else.
    pub account: AccountId,
    pub job: CloudJobId,
    /// The project of the chat.
    pub folder: CanonicalDirectory,
    pub session: SessionId,
    /// What is here now, below [`Self::saved_in`].
    pub files: Vec<String>,
}

impl RunReturn {
    fn of(due: &DueRun) -> Option<Self> {
        let made = due.files.iter().filter(|file| file.state == FileDeliveryState::Delivered);
        Some(Self {
            account: due.account.clone(),
            job: due.job.clone(),
            folder: due.order.folder.clone(),
            session: due.order.session.clone()?,
            // How it ended is always there, also when it made nothing.
            files: [STATUS_FILE.to_owned()].into_iter().chain(made.map(|file| file.saved_path.clone())).collect(),
        })
    }

    /// Where its files are, from its project on.
    pub fn saved_in(&self) -> [&str; 3] {
        [".codepuppy", "runs", self.job.as_str()]
    }
}

/// How far the files of a job that ended are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// On their way.
    Fetching,
    /// The cloud did not answer the first times; it is asked again.
    Retrying,
    /// Local read or write failed (e.g. full disk or missing permission); stays due for retry.
    LocalBlocked(LocalIoFailure),
    Saved,
    /// They are not to be had, or not to be saved.
    Failed,
    /// The cloud does not know the job any more.
    Gone,
}

/// What became of one attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attempt {
    Saved,
    /// No answer; the next attempt may have one.
    Unanswered,
    /// Local filesystem failed to read or write; stays due for domain retry and user retry (`hurry`).
    LocalFailed(LocalIoFailure),
    Failed,
    /// The account signed out or changed during delivery: frozen with no disk write and no retry
    /// penalty so the originating account resumes cleanly when it returns (I-46).
    Frozen,
}

impl Attempt {
    /// How `codepuppy-cloud` classifies a domain error during artifact delivery (I-46).
    pub fn of_error(error: &DomainError) -> Self {
        match error {
            DomainError::StaleEpoch => Self::Frozen,
            DomainError::Storage(s) => Self::LocalFailed(LocalIoFailure::Write(match s {
                StorageFailure::StorageFull => DiskFailure::NoSpace,
                StorageFailure::PermissionDenied => DiskFailure::PermissionDenied,
                _ => DiskFailure::Other,
            })),
            DomainError::Refused(
                CloudFailure::NotFound | CloudFailure::InvalidRequest { .. } | CloudFailure::ContractIncompatible,
            )
            | DomainError::ContractIncompatible => Self::Failed,
            _ => Self::Unanswered,
        }
    }

    /// Domain decision for platform facts reported when opening a run folder.
    pub const fn of_folder_open(error: RunOpenError) -> Self {
        match error {
            RunOpenError::InvalidRecord => Self::Failed,
            RunOpenError::Disk(disk) => Self::LocalFailed(LocalIoFailure::Read(disk)),
        }
    }

    /// Domain decision for platform facts reported when writing `status.json` or `artifacts.json`.
    pub const fn of_status_write(outcome: FolderStep) -> Option<Self> {
        match outcome {
            FolderStep::Done(()) => None,
            FolderStep::Io(failure) => Some(Self::LocalFailed(failure)),
            FolderStep::Conflict => Some(Self::LocalFailed(LocalIoFailure::Write(DiskFailure::Other))),
            FolderStep::Frozen => Some(Self::Frozen),
        }
    }
}

/// The attempts at the files of one job or generated artifact.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Tries {
    pub(crate) count: usize,
    pub(crate) at: MonotonicInstant,
}

impl Tries {
    pub(crate) fn is_over(self, now: MonotonicInstant) -> bool {
        let pause = SOON.get(self.count.saturating_sub(1)).copied().unwrap_or(SELDOM);
        now.saturating_elapsed_since(self.at) >= pause * SECOND
    }

    pub(crate) fn next(prev: Option<Self>, now: MonotonicInstant) -> Self {
        Self { count: prev.map_or(0, |t| t.count) + 1, at: now }
    }
}

/// A file a job made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MadeFile {
    /// What the cloud calls it; nothing that may be used as a path.
    pub name: String,
    /// How the cloud describes it; the record of the run keeps this.
    pub descriptor: Value,
    /// `None` when the description says nothing its bytes could be read or checked by.
    pub artifact: Option<ArtifactRef>,
}

impl DueRun {
    /// `run` that ended `now` as `status` says; `None` for one nobody ordered files of.
    pub(crate) fn of(run: &PendingRun, status: &JobStatus, now: UtcTimestamp) -> Option<Self> {
        Some(Self {
            request_id: run.request_id.clone(),
            account: run.account.clone(),
            job: run.job()?.clone(),
            order: run.order.clone()?,
            phase: status.phase,
            kind: status.kind.clone(),
            failure: status.failure.clone(),
            answer: status.answer(),
            local_failure: None,
            delivery_failed: false,
            created_at: run.created_at,
            ended_at: now,
            files: Vec::new(),
        })
    }

    pub(crate) fn activity(&self, delivery: Delivery) -> RunActivity {
        let saved_files = self
            .files
            .iter()
            .filter(|file| file.state == FileDeliveryState::Delivered)
            .map(|file| format!(".codepuppy/runs/{}/{}", self.job.as_str(), file.saved_path))
            .collect();
        RunActivity {
            request_id: self.request_id.clone(),
            account: self.account.clone(),
            tool: FirstPartyCloudTool::Dispatch,
            job: Some(self.job.clone()),
            phase: RunPhase::Job(self.phase),
            kind: self.kind.clone(),
            created_at: self.created_at,
            order: Some(self.order.clone()),
            request_body: None,
            failure: self.failure.clone(),
            ended_at: Some(self.ended_at),
            delivery: Some(delivery),
            answer: self.answer.clone(),
            saved_files,
            is_stopping: false,
        }
    }

    /// How far it is after `tries`.
    pub(crate) fn delivery(&self, tries: &BTreeMap<CloudJobId, Tries>) -> Delivery {
        if self.delivery_failed {
            return Delivery::Failed;
        }
        if let Some(failure) = self.local_failure {
            return Delivery::LocalBlocked(failure);
        }
        match tries.get(&self.job) {
            Some(tries) if tries.count > SOON.len() => Delivery::Retrying,
            _ => Delivery::Fetching,
        }
    }
}

fn upsert_tracked(files: &mut Vec<TrackedFile>, mut file: TrackedFile, state: FileDeliveryState) -> TrackedFile {
    file.state = state;
    if let Some(existing) = files.iter_mut().find(|entry| entry.id == file.id) {
        file.sha256 = file.sha256.or(existing.sha256);
        file.size = file.size.or(existing.size);
        *existing = file.clone();
    } else {
        files.push(file.clone());
    }
    file
}

impl CloudJobService {
    /// The jobs of `account` that ended and whose files are to be fetched `now`.
    pub fn due(&self, account: &AccountId, now: MonotonicInstant) -> Vec<DueRun> {
        let ledger = self.ledger();
        let due = ledger.document.due.iter().filter(|due| due.account == *account && !due.delivery_failed);
        due.filter(|due| ledger.tries.get(&due.job).is_none_or(|tries| tries.is_over(now))).cloned().collect()
    }

    fn with_due_mut<T>(
        &self,
        job: &CloudJobId,
        origin_epoch: AccountEpoch,
        account: &dyn AccountEpochPort,
        f: impl FnOnce(&mut DueRun) -> T,
    ) -> Result<T, DomainError> {
        let current = account.current();
        if current.epoch != origin_epoch {
            return Err(DomainError::StaleEpoch);
        }
        let mut ledger = self.ledger();
        let due = ledger.document.due.iter_mut().find(|due| due.job == *job).ok_or(DomainError::UnknownJob)?;
        if !current.is(&due.account) {
            return Err(DomainError::StaleEpoch);
        }
        Ok(f(due))
    }

    /// The user wants the files of `job` now, also those that were not to be had before. Whether they are on
    /// their way.
    pub fn hurry(&self, job: &CloudJobId) -> bool {
        let mut ledger = self.ledger();
        ledger.tries.remove(job);
        ledger.document.due.iter_mut().filter(|due| due.job == *job).for_each(|due| {
            due.local_failure = None;
            due.delivery_failed = false;
        });
        ledger.document.due.iter().any(|due| due.job == *job)
    }

    /// Fetches what the task `due` made for the sign-in `origin_epoch`, saves it in the folder that `open` finds, with
    /// what the cloud says of its end, and puts on record what became of that. Nothing is asked for before the folder
    /// is there, and nothing goes on once the account left: its own next sign-in finds the task due.
    pub fn deliver_due<F: RunFolderPort>(
        &self,
        due: &DueRun,
        origin_epoch: AccountEpoch,
        open: impl FnOnce() -> Result<F, RunOpenError>,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Attempt {
        let attempt = self.fetch_due(due, origin_epoch, open, planner, ctx).unwrap_or_else(|stopped| stopped);
        self.attempted(&due.job, origin_epoch, attempt, ctx.clock.monotonic(), ctx.account, ctx.storage).ok();
        attempt
    }

    fn fetch_due<F: RunFolderPort>(
        &self,
        due: &DueRun,
        origin_epoch: AccountEpoch,
        open: impl FnOnce() -> Result<F, RunOpenError>,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<Attempt, Attempt> {
        let (job, storage) = (&due.job, ctx.storage);
        let order = DeliveryOrder::Tracked { jobs: self, job, origin_epoch, account: ctx.account, storage };
        let is_here = || DeliveryOrder::check_epoch(origin_epoch, ctx.account);
        let stopped = |error: DomainError| Attempt::of_error(&error);
        order.authorize().map_err(stopped)?;
        let mut folder = open().map_err(Attempt::of_folder_open)?;
        is_here().map_err(stopped)?;
        let status = CloudToolCall::new(FirstPartyCloudTool::Status, Vec::new());
        let about = CloudToolCall { job: Some(job.clone()), ..status };
        let said = match self.call(&about, Hearer::Caller, planner, ctx).map_err(stopped)?.outcome {
            DispatchOutcome::Answered { body, .. } => body,
            DispatchOutcome::DiscardedStaleEpoch { .. } => return Err(Attempt::Frozen),
            DispatchOutcome::Refused { failure, .. } => return Err(stopped(DomainError::Refused(failure))),
            _ => return Err(Attempt::Unanswered),
        };
        let (Ok(status), Ok(document)) = (JobStatus::decode(&said), serde_json::from_slice(&said)) else {
            return Err(Attempt::Failed);
        };
        order.note_answer(status.answer());
        let kept = folder.keep_status(&document, &|| order.authorize().is_ok());
        if let Some(stop) = Attempt::of_status_write(kept) {
            return Err(stop);
        }
        if due.phase != JobPhase::Completed {
            return Ok(Attempt::Saved);
        }
        is_here().map_err(stopped)?;
        let listed = self.made(job, planner, ctx).map_err(stopped)?;
        let read = |file: &ArtifactRef| is_here().and_then(|()| self.read_verified_artifact(file, ctx));
        Ok(deliver_run_files(&order, &mut folder, status.document().as_deref(), &listed, &read).attempt)
    }

    /// Takes in what became of an attempt at the files of `job` for `origin_epoch`.
    /// Freezes with [`DomainError::StaleEpoch`] when `attempt` is [`Attempt::Frozen`] or the account
    /// signed out / switched meanwhile, leaving `due` and backoff untouched.
    pub fn attempted(
        &self,
        job: &CloudJobId,
        origin_epoch: AccountEpoch,
        attempt: Attempt,
        now: MonotonicInstant,
        account: &dyn AccountEpochPort,
        storage: &dyn CloudStoragePorts,
    ) -> Result<(), DomainError> {
        let current = account.current();
        if attempt == Attempt::Frozen || current.epoch != origin_epoch {
            return Err(DomainError::StaleEpoch);
        }
        let persist = {
            let mut ledger = self.ledger();
            let Some(index) = ledger.document.due.iter().position(|due| due.job == *job) else { return Ok(()) };
            if !current.is(&ledger.document.due[index].account) {
                return Err(DomainError::StaleEpoch);
            }
            match attempt {
                Attempt::Unanswered | Attempt::LocalFailed(_) => {
                    let local_failure = match attempt {
                        Attempt::LocalFailed(f) => Some(f),
                        _ => None,
                    };
                    let due = &mut ledger.document.due[index];
                    let changed = due.local_failure != local_failure || due.delivery_failed;
                    due.local_failure = local_failure;
                    due.delivery_failed = false;
                    let next = Tries::next(ledger.tries.get(job).copied(), now);
                    ledger.tries.insert(job.clone(), next);
                    changed
                }
                Attempt::Saved => {
                    if let Some(due) = ledger.exit_due_at(index, LedgerExit::DeliveredToUser) {
                        ledger.document.returns.extend(RunReturn::of(&due));
                        ledger.keep_recent(due.activity(Delivery::Saved));
                        true
                    } else {
                        false
                    }
                }
                Attempt::Failed => {
                    ledger.tries.remove(job);
                    let due = &mut ledger.document.due[index];
                    let changed = !due.delivery_failed || due.local_failure.is_some();
                    due.local_failure = None;
                    due.delivery_failed = true;
                    changed
                }
                Attempt::Frozen => false,
            }
        };
        if persist {
            self.persist_best_effort(storage);
        }
        Ok(())
    }

    /// The tasks of `account` that are back and whose chat has not gone on with them, oldest first.
    pub fn returns(&self, account: &AccountId) -> Vec<RunReturn> {
        self.ledger().document.returns.iter().filter(|back| back.account == *account).cloned().collect()
    }

    /// The jobs whoever started them still waits for, and whose they are: those that go on, and those whose files are on
    /// their way to a chat that is to go on with them. Files that are not to be had are on no way.
    pub fn not_back(&self) -> Vec<(CloudJobId, AccountId)> {
        let ledger = self.ledger();
        let running = ledger.document.runs.iter().filter_map(|run| Some((run.job()?, &run.account)));
        let comes = |due: &&DueRun| due.order.session.is_some() && !due.delivery_failed;
        let due = ledger.document.due.iter().filter(comes).map(|due| (&due.job, &due.account));
        let back = ledger.document.returns.iter().map(|back| (&back.job, &back.account));
        running.chain(due).chain(back).map(|(job, account)| (job.clone(), account.clone())).collect()
    }

    /// The chat of `job` goes on with it, or is gone, or is not to go on with it.
    pub fn returned(&self, job: &CloudJobId, storage: &dyn CloudStoragePorts) {
        let mut ledger = self.ledger();
        let known = ledger.document.returns.len();
        ledger.document.returns.retain(|back| back.job != *job);
        let is_news = ledger.document.returns.len() < known;
        drop(ledger);
        if is_news {
            self.persist_best_effort(storage);
        }
    }

    /// What `job` made, each file as the cloud describes it.
    pub fn made(
        &self,
        job: &CloudJobId,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<Vec<MadeFile>, DomainError> {
        let body = self.ask_free(CloudRoute::JobFiles, About { job: Some(job), ..About::default() }, planner, ctx)?;
        let listed: Value = read(&body)?;
        if listed.get("job_id").is_some_and(|about| about.as_str() != Some(job.as_str())) {
            return Err(DomainError::ContractIncompatible);
        }
        let files = listed.get("artifacts").and_then(Value::as_array).ok_or(DomainError::ContractIncompatible)?;
        let file = |file: &Value| MadeFile {
            name: file.get("name").and_then(Value::as_str).unwrap_or_default().to_owned(),
            descriptor: file.clone(),
            artifact: ArtifactRef::decode(file),
        };
        Ok(files.iter().map(file).collect())
    }
}
