//! The way of what a task made from the cloud to the folder it was ordered for. A job that ended with an
//! order stays on record until its files are saved, also over a restart. An answer that was lost is asked for
//! again: soon at first, then seldom, and never by sending the task anew.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{AccountEpoch, AccountId, CloudJobId, RequestId};
use codepuppy_contracts::ports::MonotonicInstant;
use codepuppy_contracts::primitives::{Sha256Digest, UtcTimestamp};
use codepuppy_contracts::storage::StorageFailure;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::activity::{JobPhase, JobStatus, RunActivity, RunPhase};
use crate::artifact::ArtifactRef;
use crate::jobs::{CloudContext, CloudFailure, CloudJobService, PendingRun};
use crate::schedules::{About, read};
use crate::tasks::TaskOrder;
use crate::tools::{CloudRequestPlanner, CloudRoute, FirstPartyCloudTool};
use crate::{AccountEpochPort, CloudStoragePorts, DomainError};

/// The pauses after the first attempts that got no answer, and the pause after any later one.
const SOON: [u64; 4] = [1, 2, 4, 8];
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
    match observed {
        ObservedFile::RecordedIntact { saved_path, sha256, bytes } => FileDeliveryAction::AlreadyDelivered {
            saved_path: saved_path.clone(),
            sha256: Some(*sha256),
            bytes: Some(*bytes),
        },
        ObservedFile::RecordedModified { saved_path } => {
            FileDeliveryAction::KeepModified { saved_path: saved_path.clone() }
        }
        ObservedFile::RecordedMissing { saved_path } => {
            if tracked.is_some_and(|file| file.state == FileDeliveryState::Delivered) {
                FileDeliveryAction::AlreadyDelivered {
                    saved_path: saved_path.clone(),
                    sha256: tracked.and_then(|file| file.sha256),
                    bytes: tracked.and_then(|file| file.size),
                }
            } else {
                FileDeliveryAction::FetchAndPlace { planned_path: Some(saved_path.clone()) }
            }
        }
        ObservedFile::PlannedPresent { saved_path, actual_sha256, bytes } => {
            let tracked_sha = tracked.and_then(|file| file.sha256);
            let matches_tracked = tracked_sha.is_some_and(|expected| expected == *actual_sha256);
            let matches_announced = announced_sha256.is_none_or(|expected| expected == *actual_sha256);
            let matches_size = tracked.and_then(|file| file.size).is_none_or(|expected| expected == *bytes);
            let verified_landed = (matches_tracked || (tracked_sha.is_none() && announced_sha256.is_some()))
                && matches_announced
                && matches_size;
            if verified_landed {
                FileDeliveryAction::AdoptLanded {
                    saved_path: saved_path.clone(),
                    sha256: *actual_sha256,
                    bytes: *bytes,
                }
            } else if tracked.is_some_and(|file| file.state == FileDeliveryState::Delivered) {
                FileDeliveryAction::KeepModified { saved_path: saved_path.clone() }
            } else if tracked_sha.is_none() && announced_sha256.is_none() {
                FileDeliveryAction::FetchAndAdoptOrPlaceAside {
                    planned_path: saved_path.clone(),
                    disk_sha256: *actual_sha256,
                    disk_bytes: *bytes,
                }
            } else {
                // Other content (user edited before manifest commit, crash partial, or another file):
                // keep what is there untouched and save the cloud's version beside it under a free name.
                FileDeliveryAction::FetchAndPlace { planned_path: None }
            }
        }
        ObservedFile::PlannedAbsent { saved_path } => {
            if tracked.is_some_and(|file| file.state == FileDeliveryState::Delivered) {
                FileDeliveryAction::AlreadyDelivered {
                    saved_path: saved_path.clone(),
                    sha256: tracked.and_then(|file| file.sha256),
                    bytes: tracked.and_then(|file| file.size),
                }
            } else {
                FileDeliveryAction::FetchAndPlace { planned_path: Some(saved_path.clone()) }
            }
        }
        ObservedFile::Absent | ObservedFile::Occupied { .. } => {
            FileDeliveryAction::FetchAndPlace { planned_path: None }
        }
        ObservedFile::ReadFailed { failure, .. } => FileDeliveryAction::ReadFailed { failure: *failure },
    }
}

/// Outcome of placing a new file at a free path without overwriting existing files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaceResult {
    Saved(String),
    /// Another file already occupies the path ("other content"); leave it alone and pick another free name.
    Occupied,
    /// Local filesystem failed to write the file or commit the manifest.
    WriteFailed(DiskFailure),
    /// Account authorization lapsed right before the file became visible or before the manifest was written.
    Frozen,
}

/// Outcome of adopting an already-landed file into `artifacts.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdoptResult {
    Adopted(String),
    /// The file disappeared or its bytes changed before adoption ("other content").
    OtherContent,
    ReadFailed(DiskFailure),
    WriteFailed(DiskFailure),
    Frozen,
}

/// Outcome of marking an already-recorded modified file as `Mismatch` in `artifacts.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MarkResult {
    Marked(Option<String>),
    WriteFailed(DiskFailure),
    Frozen,
}

/// Outcome of closing/writing the run manifest (`artifacts.json`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseResult {
    Closed,
    WriteFailed(DiskFailure),
    Frozen,
}

/// Platform port for inspecting and placing files in one run folder (`.codepuppy/runs/<job>`).
/// The adapter reports disk/manifest facts and commits through `codepuppy-storage`; `codepuppy-cloud`
/// owns the delivery order and every decision (I-45/I-46).
pub trait RunFolderPort {
    fn full_path(&self, saved_path: &str) -> String;
    fn inspect(&self, id: &str, planned_path: Option<&str>) -> ObservedFile;
    /// Existing unrecorded candidate files in `artifacts/` that an unplanned delivery of `(id, name)`
    /// could have placed (`{named}`, `{id}-{named}`, `{id}-{k}-{named}`), excluding paths owned by
    /// other manifest entries or already in `reserved`, ordered by candidate rank.
    fn unplanned_candidates(
        &self,
        id: &str,
        name: &str,
        reserved: &[String],
    ) -> Result<Vec<(String, Sha256Digest, u64)>, DiskFailure>;
    fn choose_free_path(&self, id: &str, name: &str, reserved: &[String]) -> Result<String, DiskFailure>;
    fn place_new(
        &mut self,
        saved_path: &str,
        spec: FileSpec<'_>,
        bytes: &[u8],
        may_publish: &dyn Fn() -> bool,
    ) -> PlaceResult;
    fn adopt_existing(
        &mut self,
        saved_path: &str,
        spec: FileSpec<'_>,
        expected_sha256: Sha256Digest,
        expected_bytes: u64,
        may_publish: &dyn Fn() -> bool,
    ) -> AdoptResult;
    fn mark_modified(&mut self, id: &str, may_publish: &dyn Fn() -> bool) -> MarkResult;
    fn close(&mut self, may_publish: &dyn Fn() -> bool) -> CloseResult;
}

/// Where the bytes for one file of a run come from: inline (`answer.md`) or fetched on demand.
pub enum FileBytes<'a> {
    Inline(&'a [u8]),
    Fetch { announced_sha256: Option<Sha256Digest>, read: &'a dyn Fn() -> Result<Vec<u8>, DomainError> },
}

impl FileBytes<'_> {
    fn announced_sha256(&self) -> Option<Sha256Digest> {
        match self {
            Self::Inline(bytes) => Some(Sha256Digest::hash_bytes(bytes)),
            Self::Fetch { announced_sha256, .. } => *announced_sha256,
        }
    }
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
    fn plan(&self, file_id: &str) -> Result<(Option<TrackedFile>, Vec<String>), DomainError> {
        match self {
            Self::Tracked { jobs, job, origin_epoch, account, .. } => {
                jobs.delivery_plan(job, *origin_epoch, file_id, *account)
            }
            Self::Account { origin_epoch, account } => {
                if account.current_epoch() == *origin_epoch {
                    Ok((None, Vec::new()))
                } else {
                    Err(DomainError::StaleEpoch)
                }
            }
            Self::Local => Ok((None, Vec::new())),
        }
    }

    pub fn authorize(&self) -> Result<(), DomainError> {
        match self {
            Self::Tracked { jobs, job, origin_epoch, account, .. } => {
                jobs.authorize_delivery(job, *origin_epoch, *account)
            }
            Self::Account { origin_epoch, account } => {
                if account.current_epoch() == *origin_epoch {
                    Ok(())
                } else {
                    Err(DomainError::StaleEpoch)
                }
            }
            Self::Local => Ok(()),
        }
    }

    fn record_plan(&self, file: TrackedFile) -> Result<TrackedFile, DomainError> {
        match self {
            Self::Tracked { jobs, job, origin_epoch, account, storage } => {
                jobs.plan_file_delivery(job, *origin_epoch, file, *account, *storage)
            }
            Self::Account { .. } => {
                self.authorize()?;
                Ok(file)
            }
            Self::Local => Ok(file),
        }
    }

    fn mark_delivered(&self, file: TrackedFile) -> Result<(), DomainError> {
        match self {
            Self::Tracked { jobs, job, origin_epoch, account, storage } => {
                jobs.mark_file_delivered(job, *origin_epoch, file, *account, *storage)
            }
            Self::Account { .. } => self.authorize(),
            Self::Local => Ok(()),
        }
    }
}

struct Landed {
    full_path: String,
    saved_path: String,
    sha256: Option<Sha256Digest>,
    size: Option<u64>,
}

fn load_bytes<'a>(source: &'a FileBytes<'a>, owned: &'a mut Option<Vec<u8>>) -> Result<&'a [u8], FileStep> {
    match source {
        FileBytes::Inline(bytes) => Ok(bytes),
        FileBytes::Fetch { read, .. } => match read() {
            Ok(bytes) => Ok(owned.insert(bytes).as_slice()),
            Err(error) => Err(FileStep::of_error(&error)),
        },
    }
}

/// Persists a free target path, re-checks account authorization, and places `bytes` without ever
/// overwriting an existing file. Occupied names are reserved so progress continues without an
/// arbitrary attempt cap, ending only on placement, a real disk/parent failure, or authorization stop.
fn place_bytes(
    order: &DeliveryOrder<'_>,
    folder: &mut dyn RunFolderPort,
    spec: FileSpec<'_>,
    bytes: &[u8],
    mut preferred: Option<String>,
    reserved: &mut Vec<String>,
) -> Result<Landed, FileStep> {
    let digest = Sha256Digest::hash_bytes(bytes);
    let size = bytes.len() as u64;
    loop {
        order.authorize().map_err(|error| FileStep::of_error(&error))?;
        let saved_path = match preferred.take() {
            Some(path) => path,
            None => folder
                .choose_free_path(spec.id, spec.name, reserved)
                .map_err(|failure| FileStep::IoFailed(LocalIoFailure::Read(failure)))?,
        };
        let planned = TrackedFile {
            id: spec.id.to_owned(),
            saved_path,
            sha256: Some(digest),
            size: Some(size),
            state: FileDeliveryState::Planned,
        };
        let saved_path = order.record_plan(planned).map_err(|error| FileStep::of_error(&error))?.saved_path;
        order.authorize().map_err(|error| FileStep::of_error(&error))?;
        match folder.place_new(&saved_path, spec, bytes, &|| order.authorize().is_ok()) {
            PlaceResult::Saved(full_path) => {
                return Ok(Landed { full_path, saved_path, sha256: Some(digest), size: Some(size) });
            }
            PlaceResult::Occupied => {
                reserved.push(saved_path);
            }
            PlaceResult::WriteFailed(failure) => {
                return Err(FileStep::IoFailed(LocalIoFailure::Write(failure)));
            }
            PlaceResult::Frozen => {
                return Err(FileStep::Frozen);
            }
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
    deliver_file_in_run(order, folder, spec, source, &mut Vec::new())
}

fn deliver_file_in_run(
    order: &DeliveryOrder<'_>,
    folder: &mut dyn RunFolderPort,
    spec: FileSpec<'_>,
    source: FileBytes<'_>,
    claimed_in_run: &mut Vec<String>,
) -> FileStep {
    let (tracked, mut reserved) = match order.plan(spec.id) {
        Ok(plan) => plan,
        Err(error) => return FileStep::of_error(&error),
    };
    for claimed in claimed_in_run.iter() {
        if !reserved.iter().any(|r| r.eq_ignore_ascii_case(claimed)) {
            reserved.push(claimed.clone());
        }
    }
    let observed = folder.inspect(spec.id, tracked.as_ref().map(|file| file.saved_path.as_str()));
    let announced = source.announced_sha256();
    let mut owned = None;

    if tracked.is_none() && observed == ObservedFile::Absent {
        let candidates = match folder.unplanned_candidates(spec.id, spec.name, &reserved) {
            Ok(candidates) => candidates,
            Err(failure) => return FileStep::IoFailed(LocalIoFailure::Read(failure)),
        };
        let landed = if let Some(exp_sha) = announced
            && let Some((matched_path, sha, len)) =
                candidates.iter().find(|(_, sha, _)| *sha == exp_sha).cloned()
        {
            if let Err(error) = order.authorize() {
                return FileStep::of_error(&error);
            }
            match folder.adopt_existing(&matched_path, spec, sha, len, &|| order.authorize().is_ok()) {
                AdoptResult::Adopted(full_path) => {
                    Ok(Landed { full_path, saved_path: matched_path, sha256: Some(sha), size: Some(len) })
                }
                AdoptResult::OtherContent => {
                    reserved.extend(candidates.into_iter().map(|(p, _, _)| p));
                    load_bytes(&source, &mut owned)
                        .and_then(|bytes| place_bytes(order, folder, spec, bytes, None, &mut reserved))
                }
                AdoptResult::ReadFailed(failure) => Err(FileStep::IoFailed(LocalIoFailure::Read(failure))),
                AdoptResult::WriteFailed(failure) => Err(FileStep::IoFailed(LocalIoFailure::Write(failure))),
                AdoptResult::Frozen => Err(FileStep::Frozen),
            }
        } else if announced.is_none() && !candidates.is_empty() {
            load_bytes(&source, &mut owned).and_then(|bytes| {
                let digest = Sha256Digest::hash_bytes(bytes);
                let size = bytes.len() as u64;
                if let Some((matched_path, _, _)) =
                    candidates.iter().find(|(_, sha, len)| *sha == digest && *len == size).cloned()
                {
                    order.authorize().map_err(|error| FileStep::of_error(&error))?;
                    match folder.adopt_existing(&matched_path, spec, digest, size, &|| order.authorize().is_ok()) {
                        AdoptResult::Adopted(full_path) => {
                            return Ok(Landed {
                                full_path,
                                saved_path: matched_path,
                                sha256: Some(digest),
                                size: Some(size),
                            });
                        }
                        AdoptResult::OtherContent => {}
                        AdoptResult::ReadFailed(failure) => {
                            return Err(FileStep::IoFailed(LocalIoFailure::Read(failure)));
                        }
                        AdoptResult::WriteFailed(failure) => {
                            return Err(FileStep::IoFailed(LocalIoFailure::Write(failure)));
                        }
                        AdoptResult::Frozen => {
                            return Err(FileStep::Frozen);
                        }
                    }
                }
                reserved.extend(candidates.into_iter().map(|(p, _, _)| p));
                place_bytes(order, folder, spec, bytes, None, &mut reserved)
            })
        } else {
            reserved.extend(candidates.into_iter().map(|(p, _, _)| p));
            load_bytes(&source, &mut owned)
                .and_then(|bytes| place_bytes(order, folder, spec, bytes, None, &mut reserved))
        };
        return match landed {
            Ok(landed) => {
                claimed_in_run.push(landed.saved_path.clone());
                let done = TrackedFile {
                    id: spec.id.to_owned(),
                    saved_path: landed.saved_path,
                    sha256: landed.sha256,
                    size: landed.size,
                    state: FileDeliveryState::Delivered,
                };
                match order.mark_delivered(done) {
                    Ok(()) => FileStep::Done(landed.full_path),
                    Err(error) => FileStep::of_error(&error),
                }
            }
            Err(step) => step,
        };
    }

    let landed = match decide_file_delivery(tracked.as_ref(), announced, &observed) {
        FileDeliveryAction::AlreadyDelivered { saved_path, sha256, bytes } => {
            Ok(Landed { full_path: folder.full_path(&saved_path), saved_path, sha256, size: bytes })
        }
        FileDeliveryAction::KeepModified { saved_path } => {
            if let Err(error) = order.authorize() {
                return FileStep::of_error(&error);
            }
            match folder.mark_modified(spec.id, &|| order.authorize().is_ok()) {
                MarkResult::Marked(marked) => Ok(Landed {
                    full_path: marked.unwrap_or_else(|| folder.full_path(&saved_path)),
                    saved_path,
                    sha256: tracked.as_ref().and_then(|file| file.sha256).or(announced),
                    size: tracked.as_ref().and_then(|file| file.size),
                }),
                MarkResult::WriteFailed(failure) => Err(FileStep::IoFailed(LocalIoFailure::Write(failure))),
                MarkResult::Frozen => Err(FileStep::Frozen),
            }
        }
        FileDeliveryAction::AdoptLanded { saved_path, sha256, bytes } => {
            if let Err(error) = order.authorize() {
                return FileStep::of_error(&error);
            }
            match folder.adopt_existing(&saved_path, spec, sha256, bytes, &|| order.authorize().is_ok()) {
                AdoptResult::Adopted(full_path) => {
                    Ok(Landed { full_path, saved_path, sha256: Some(sha256), size: Some(bytes) })
                }
                AdoptResult::OtherContent => {
                    reserved.push(saved_path);
                    load_bytes(&source, &mut owned)
                        .and_then(|bytes| place_bytes(order, folder, spec, bytes, None, &mut reserved))
                }
                AdoptResult::ReadFailed(failure) => Err(FileStep::IoFailed(LocalIoFailure::Read(failure))),
                AdoptResult::WriteFailed(failure) => Err(FileStep::IoFailed(LocalIoFailure::Write(failure))),
                AdoptResult::Frozen => Err(FileStep::Frozen),
            }
        }
        FileDeliveryAction::FetchAndAdoptOrPlaceAside { planned_path, disk_sha256, disk_bytes } => {
            load_bytes(&source, &mut owned).and_then(|bytes| {
                let digest = Sha256Digest::hash_bytes(bytes);
                let size = bytes.len() as u64;
                if digest == disk_sha256 && size == disk_bytes {
                    order.authorize().map_err(|error| FileStep::of_error(&error))?;
                    match folder.adopt_existing(&planned_path, spec, digest, size, &|| order.authorize().is_ok()) {
                        AdoptResult::Adopted(full_path) => {
                            return Ok(Landed {
                                full_path,
                                saved_path: planned_path,
                                sha256: Some(digest),
                                size: Some(size),
                            });
                        }
                        AdoptResult::OtherContent => reserved.push(planned_path),
                        AdoptResult::ReadFailed(failure) => {
                            return Err(FileStep::IoFailed(LocalIoFailure::Read(failure)));
                        }
                        AdoptResult::WriteFailed(failure) => {
                            return Err(FileStep::IoFailed(LocalIoFailure::Write(failure)));
                        }
                        AdoptResult::Frozen => {
                            return Err(FileStep::Frozen);
                        }
                    }
                } else {
                    reserved.push(planned_path);
                }
                place_bytes(order, folder, spec, bytes, None, &mut reserved)
            })
        }
        FileDeliveryAction::FetchAndPlace { planned_path } => load_bytes(&source, &mut owned)
            .and_then(|bytes| place_bytes(order, folder, spec, bytes, planned_path, &mut reserved)),
        FileDeliveryAction::ReadFailed { failure } => Err(FileStep::IoFailed(LocalIoFailure::Read(failure))),
    };
    let landed = match landed {
        Ok(landed) => landed,
        Err(step) => return step,
    };
    claimed_in_run.push(landed.saved_path.clone());
    let done = TrackedFile {
        id: spec.id.to_owned(),
        saved_path: landed.saved_path,
        sha256: landed.sha256,
        size: landed.size,
        state: FileDeliveryState::Delivered,
    };
    match order.mark_delivered(done) {
        Ok(()) => FileStep::Done(landed.full_path),
        Err(error) => FileStep::of_error(&error),
    }
}

/// What the record of a run calls its answer. No cloud artifact id takes this form.
pub const ANSWER_FILE_ID: &str = "answer";

fn answer_descriptor(bytes: &[u8]) -> Value {
    let sha256 = Sha256Digest::hash_bytes(bytes).to_hex();
    serde_json::json!({
        "id": ANSWER_FILE_ID, "name": "answer.md", "mime": "text/markdown", "size": bytes.len(), "sha256": sha256,
    })
}

/// Result of delivering all files (and optional `answer.md`) of a completed cloud run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunDelivery {
    pub paths: Vec<String>,
    pub missing: u32,
    pub attempt: Attempt,
}

/// Saves or preserves `answer.md` under `order` without overwriting user edits or crossing an account change.
pub fn deliver_answer(order: &DeliveryOrder<'_>, folder: &mut dyn RunFolderPort, says: Option<&str>) -> Option<String> {
    order.authorize().ok()?;
    let Some(bytes) = says.map(str::as_bytes) else {
        return match folder.inspect(ANSWER_FILE_ID, None) {
            ObservedFile::RecordedIntact { saved_path, .. } => Some(folder.full_path(&saved_path)),
            _ => None,
        };
    };
    let descriptor = answer_descriptor(bytes);
    let spec = FileSpec { id: ANSWER_FILE_ID, name: "answer.md", descriptor: &descriptor };
    match deliver_file(order, folder, spec, FileBytes::Inline(bytes)) {
        FileStep::Done(path) => Some(path),
        _ => None,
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
    if let Some(says) = answer {
        let bytes = says.as_bytes();
        let descriptor = answer_descriptor(bytes);
        let spec = FileSpec { id: ANSWER_FILE_ID, name: "answer.md", descriptor: &descriptor };
        if let Some(stop) = absorb_step(
            deliver_file_in_run(order, folder, spec, FileBytes::Inline(bytes), &mut claimed_in_run),
            &mut paths,
            &mut missing,
        ) {
            return RunDelivery { paths, missing, attempt: stop };
        }
    }
    for MadeFile { name, descriptor, artifact } in listed {
        let Some(artifact) = artifact else {
            missing += 1;
            continue;
        };
        let read = || read_artifact(artifact);
        let spec = FileSpec { id: artifact.id(), name, descriptor };
        let bytes = FileBytes::Fetch { announced_sha256: artifact.sha256(), read: &read };
        if let Some(stop) = absorb_step(
            deliver_file_in_run(order, folder, spec, bytes, &mut claimed_in_run),
            &mut paths,
            &mut missing,
        ) {
            return RunDelivery { paths, missing, attempt: stop };
        }
    }
    if let Err(error) = order.authorize() {
        return RunDelivery { paths, missing, attempt: Attempt::of_error(&error) };
    }
    if matches!(order, DeliveryOrder::Tracked { .. }) {
        match folder.close(&|| order.authorize().is_ok()) {
            CloseResult::Closed => {}
            CloseResult::WriteFailed(failure) => {
                return RunDelivery { paths, missing, attempt: Attempt::LocalFailed(LocalIoFailure::Write(failure)) };
            }
            CloseResult::Frozen => {
                return RunDelivery { paths, missing, attempt: Attempt::Frozen };
            }
        }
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
    pub created_at: UtcTimestamp,
    pub ended_at: UtcTimestamp,
    /// Per-file delivery plans and delivered records, persisted before writing bytes to disk (I-45/I-46).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<TrackedFile>,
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
            DomainError::Storage(StorageFailure::StorageFull) => {
                Self::LocalFailed(LocalIoFailure::Write(DiskFailure::NoSpace))
            }
            DomainError::Storage(StorageFailure::PermissionDenied) => {
                Self::LocalFailed(LocalIoFailure::Write(DiskFailure::PermissionDenied))
            }
            DomainError::Storage(_) => Self::LocalFailed(LocalIoFailure::Write(DiskFailure::Other)),
            DomainError::Refused(
                CloudFailure::NotFound | CloudFailure::InvalidRequest { .. } | CloudFailure::ContractIncompatible,
            )
            | DomainError::ContractIncompatible => Self::Failed,
            _ => Self::Unanswered,
        }
    }

    /// How `codepuppy-cloud` classifies a definite refusal from the status query of a due run.
    pub fn of_refusal(failure: &CloudFailure) -> Self {
        Self::of_error(&DomainError::Refused(failure.clone()))
    }
}

/// The attempts at the files of one job.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Tries {
    count: usize,
    /// When the last one ended.
    at: MonotonicInstant,
    /// Local disk/permission failure observed on the latest attempt, if any.
    local_failure: Option<LocalIoFailure>,
}

impl Tries {
    /// Whether the pause after the last attempt is over.
    fn is_over(self, now: MonotonicInstant) -> bool {
        let pause = SOON.get(self.count.saturating_sub(1)).copied().unwrap_or(SELDOM);
        now.saturating_elapsed_since(self.at) >= pause * SECOND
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
            created_at: run.created_at,
            ended_at: now,
            files: Vec::new(),
        })
    }

    /// The same after its files could not be fetched.
    fn again(run: &RunActivity) -> Option<Self> {
        let RunPhase::Job(phase) = run.phase else { return None };
        Some(Self {
            request_id: run.request_id.clone(),
            account: run.account.clone(),
            job: run.job.clone()?,
            order: run.order.clone()?,
            phase,
            kind: run.kind.clone(),
            failure: run.failure.clone(),
            created_at: run.created_at,
            ended_at: run.ended_at?,
            files: Vec::new(),
        })
    }

    pub(crate) fn activity(&self, delivery: Delivery) -> RunActivity {
        RunActivity {
            request_id: self.request_id.clone(),
            account: self.account.clone(),
            tool: FirstPartyCloudTool::Dispatch,
            job: Some(self.job.clone()),
            phase: RunPhase::Job(self.phase),
            kind: self.kind.clone(),
            created_at: self.created_at,
            order: Some(self.order.clone()),
            failure: self.failure.clone(),
            ended_at: Some(self.ended_at),
            delivery: Some(delivery),
            is_stopping: false,
        }
    }

    /// How far it is after `tries`.
    pub(crate) fn delivery(&self, tries: &BTreeMap<CloudJobId, Tries>) -> Delivery {
        match tries.get(&self.job) {
            Some(Tries { local_failure: Some(failure), .. }) => Delivery::LocalBlocked(*failure),
            Some(tries) if tries.count > SOON.len() => Delivery::Retrying,
            _ => Delivery::Fetching,
        }
    }
}

impl CloudJobService {
    /// The jobs of `account` that ended and whose files are to be fetched `now`.
    pub fn due(&self, account: &AccountId, now: MonotonicInstant) -> Vec<DueRun> {
        let ledger = self.ledger();
        let due = ledger.document.due.iter().filter(|due| due.account == *account);
        let due = due.filter(|due| ledger.tries.get(&due.job).is_none_or(|tries| tries.is_over(now)));
        due.cloned().collect()
    }

    /// Verifies that `job` is still due and that `origin_epoch` and its owning account are still
    /// active right now. Returns [`DomainError::StaleEpoch`] when the account signed out or switched.
    pub fn authorize_delivery(
        &self,
        job: &CloudJobId,
        origin_epoch: AccountEpoch,
        account: &dyn AccountEpochPort,
    ) -> Result<(), DomainError> {
        let current = account.current();
        if current.epoch != origin_epoch {
            return Err(DomainError::StaleEpoch);
        }
        let ledger = self.ledger();
        let due = ledger.document.due.iter().find(|due| due.job == *job).ok_or(DomainError::UnknownJob)?;
        if !current.is(&due.account) {
            return Err(DomainError::StaleEpoch);
        }
        Ok(())
    }

    /// Returns the tracked record for `file_id` (if any) and paths already reserved by other files
    /// of `job`, only while `origin_epoch` and the owning account are still active.
    pub fn delivery_plan(
        &self,
        job: &CloudJobId,
        origin_epoch: AccountEpoch,
        file_id: &str,
        account: &dyn AccountEpochPort,
    ) -> Result<(Option<TrackedFile>, Vec<String>), DomainError> {
        let current = account.current();
        if current.epoch != origin_epoch {
            return Err(DomainError::StaleEpoch);
        }
        let ledger = self.ledger();
        let due = ledger.document.due.iter().find(|due| due.job == *job).ok_or(DomainError::UnknownJob)?;
        if !current.is(&due.account) {
            return Err(DomainError::StaleEpoch);
        }
        let own = due.files.iter().find(|file| file.id == file_id).cloned();
        let reserved = due.files.iter().filter(|file| file.id != file_id).map(|file| file.saved_path.clone()).collect();
        Ok((own, reserved))
    }

    /// Persists the delivery intention (`saved_path`, `sha256`, `size`) for `file` BEFORE any byte is
    /// written to disk (I-45/I-46). Refuses with [`DomainError::StaleEpoch`] if the account changed,
    /// and rolls back the in-memory plan if persisting fails so nothing is written without a durable record.
    pub fn plan_file_delivery(
        &self,
        job: &CloudJobId,
        origin_epoch: AccountEpoch,
        file: TrackedFile,
        account: &dyn AccountEpochPort,
        storage: &dyn CloudStoragePorts,
    ) -> Result<TrackedFile, DomainError> {
        let current = account.current();
        if current.epoch != origin_epoch {
            return Err(DomainError::StaleEpoch);
        }
        let (previous, planned) = {
            let mut ledger = self.ledger();
            let due = ledger.document.due.iter_mut().find(|due| due.job == *job).ok_or(DomainError::UnknownJob)?;
            if !current.is(&due.account) {
                return Err(DomainError::StaleEpoch);
            }
            if let Some(existing) = due.files.iter_mut().find(|entry| entry.id == file.id) {
                let previous = Some(existing.clone());
                existing.saved_path = file.saved_path;
                existing.sha256 = file.sha256.or(existing.sha256);
                existing.size = file.size.or(existing.size);
                existing.state = FileDeliveryState::Planned;
                (previous, existing.clone())
            } else {
                let planned = TrackedFile { state: FileDeliveryState::Planned, ..file };
                due.files.push(planned.clone());
                (None, planned)
            }
        };
        if let Err(error) = self.persist(storage) {
            let mut ledger = self.ledger();
            if let Some(due) = ledger.document.due.iter_mut().find(|due| due.job == *job) {
                match previous {
                    Some(old) => {
                        if let Some(entry) = due.files.iter_mut().find(|entry| entry.id == planned.id) {
                            *entry = old;
                        }
                    }
                    None => {
                        if let Some(pos) = due.files.iter().position(|entry| entry.id == planned.id) {
                            due.files.remove(pos);
                        }
                    }
                }
            }
            return Err(error);
        }
        Ok(planned)
    }

    /// Marks `file` as delivered at `saved_path` after its file and manifest entry are in place
    /// (or after preserving an already-delivered user-edited file). Checks account and epoch first.
    pub fn mark_file_delivered(
        &self,
        job: &CloudJobId,
        origin_epoch: AccountEpoch,
        file: TrackedFile,
        account: &dyn AccountEpochPort,
        storage: &dyn CloudStoragePorts,
    ) -> Result<(), DomainError> {
        let current = account.current();
        if current.epoch != origin_epoch {
            return Err(DomainError::StaleEpoch);
        }
        {
            let mut ledger = self.ledger();
            let due = ledger.document.due.iter_mut().find(|due| due.job == *job).ok_or(DomainError::UnknownJob)?;
            if !current.is(&due.account) {
                return Err(DomainError::StaleEpoch);
            }
            let delivered = TrackedFile { state: FileDeliveryState::Delivered, ..file };
            if let Some(existing) = due.files.iter_mut().find(|entry| entry.id == delivered.id) {
                *existing = delivered;
            } else {
                due.files.push(delivered);
            }
        }
        self.persist_best_effort(storage);
        Ok(())
    }

    /// The user wants the files of `job` now, also those that were not to be had before. Whether they are on
    /// their way.
    pub fn hurry(&self, job: &CloudJobId) -> bool {
        let mut ledger = self.ledger();
        ledger.tries.remove(job);
        let failed = ledger.take_undelivered(job);
        ledger.document.due.extend(failed.as_ref().and_then(DueRun::again));
        ledger.document.due.iter().any(|due| due.job == *job)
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
        if attempt == Attempt::Frozen {
            return Err(DomainError::StaleEpoch);
        }
        let current = account.current();
        if current.epoch != origin_epoch {
            return Err(DomainError::StaleEpoch);
        }
        {
            let mut ledger = self.ledger();
            let Some(index) = ledger.document.due.iter().position(|due| due.job == *job) else {
                return Ok(());
            };
            if !current.is(&ledger.document.due[index].account) {
                return Err(DomainError::StaleEpoch);
            }
            match attempt {
                Attempt::Unanswered => {
                    let count = ledger.tries.get(job).map_or(0, |tries| tries.count) + 1;
                    ledger.tries.insert(job.clone(), Tries { count, at: now, local_failure: None });
                    return Ok(());
                }
                Attempt::LocalFailed(failure) => {
                    let count = ledger.tries.get(job).map_or(0, |tries| tries.count) + 1;
                    ledger.tries.insert(job.clone(), Tries { count, at: now, local_failure: Some(failure) });
                    return Ok(());
                }
                Attempt::Saved | Attempt::Failed | Attempt::Frozen => {}
            }
            ledger.tries.remove(job);
            let due = ledger.document.due.remove(index);
            let delivery = if attempt == Attempt::Saved { Delivery::Saved } else { Delivery::Failed };
            ledger.keep_recent(due.activity(delivery));
        }
        self.persist_best_effort(storage);
        Ok(())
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
        let files = listed.get("artifacts").and_then(Value::as_array).ok_or(DomainError::ContractIncompatible)?;
        let file = |file: &Value| MadeFile {
            name: file.get("name").and_then(Value::as_str).unwrap_or_default().to_owned(),
            descriptor: file.clone(),
            artifact: ArtifactRef::decode(file),
        };
        Ok(files.iter().map(file).collect())
    }
}
