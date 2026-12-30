//! Cloud domain: direct HTTP cloud requests, reconciliation, video recovery and chat
//! archive moderation (writers `cloud-reconciliation`, `video-cloud-recovery`,
//! `chat-archive-moderation`). It owns the cloud state directory alone. Design §4.5.
//!
//! - [`limits`]: the locked `LIMITS` table, its L1–L4 invariants and the payload pre-flight.
//! - [`tools`]: the ten first-party cloud tools and [`DirectCloudHttpRequest`], the only
//!   shape a first-party cloud call leaves the domain in. There is no MCP path (ADR-055#cloud).
//! - [`jobs`]: the pending-runs ledger and read-only reconciliation of ambiguous submissions,
//!   so a billable request is charged at most once (AC-13).
//! - [`envelope`]: the last check of a dispatched task before it leaves the machine (ADR-021#data).
//! - [`chosen_files`]: the files a user chooses for a task, and what of them they are asked about.
//! - [`native_call`]: a model's tool call as the request document the cloud takes.
//! - [`schedules`]: what the cloud starts by itself, and the jobs that ran since.
//! - [`tasks`]: the form of a cloud ability and the task it becomes, [`form`], what a window has in it, and
//!   [`preflight`], whether the account may send it now.
//! - [`delivery`]: how what a task made gets to this computer, and [`returns`], how whoever ordered it goes on with it.
//! - [`activity`]: what the cloud reports about a job, and how a run is shown; [`progress`]: how far it is, and what came
//!   in its way.
//! - [`video_archive`]: video job recovery and the video questions of engines, the chat archive
//!   cursor, moderation keywords and the wallet session ticket.
//!
//! The domain performs no I/O: the transport, the cloud state files, the clock, identifiers
//! and the current account epoch are ports the composition root supplies. URLs and file paths
//! belong to the adapters; the domain names routes and files by closed enums only.
#![forbid(unsafe_code)]

pub mod activity;
pub mod artifact;
pub mod calls;
pub mod chosen_files;
pub mod delivery;
pub mod envelope;
pub mod follow;
pub mod form;
pub mod jobs;
pub mod limits;
pub mod native_call;
pub mod outcome;
pub mod preflight;
pub mod progress;
pub mod returns;
pub mod schedules;
pub mod tasks;
pub mod tools;
pub mod video_archive;

pub use activity::{JobPhase, JobStatus, RunActivity, RunPhase, Standing, Stopping};
pub use artifact::{ArtifactRef, ArtifactRefusal, GeneratedImage, ImageSaveFailure, SavedImage};
pub use calls::{CallAnswer, CallUnderWay, CallsUnderWay, EngineCall, Hearer, JobNews, OwedAnswer, caller_of};
pub use delivery::{Attempt, Delivery, DueRun, MadeFile, STATUS_FILE};
pub use envelope::{EnvelopeRefusal, SecretHit};
pub use follow::{Errand, Heard, TaskFollower};
pub use form::{FormPage, FormSent, FormShows, FormStep};
pub use jobs::{
    CloudAnswer, CloudContext, CloudFailure, CloudJobService, DISPATCH_MAX_ATTEMPTS, DeliveryClaim, DispatchOutcome,
    LedgerExit, LostResult, PendingRun, PendingRunsDocument, PendingState, ReconcileFinding, RecoveryReport,
    SettledRun,
};
pub use limits::{CheckedLimits, LimitRelation, LimitsTable, LimitsViolation, PayloadRejection};
pub use native_call::InputRefusal;
pub use outcome::{CallCertainty, CloudCallFailure, CloudCallNext, UnsavedImage};
pub use preflight::{Admission, AdmissionCache, AdmissionSaid, TaskAdmission, Verdict};
pub use progress::{Refusal, Stage, StopWish, Trouble};
pub use returns::{BackDue, RunReturn, TakingEngine};
pub use schedules::{
    FiredJob, KeptSchedule, OrphanProgress, OrphanSchedule, PassedOver, ScheduleCreation, ScheduleForm,
};
pub use tasks::{Lacks, PreparedTask, Retry, TaskControl, TaskField, TaskForm, TaskOrder};
pub use tools::{
    CloudRequestPlanner, CloudRoute, CloudToolCall, DirectCloudHttpRequest, FirstPartyCloudTool, HttpMethod,
    IdempotencyKey, PayloadClass, UploadConsentLedger, UploadIntent,
};
pub use video_archive::{
    ArchiveResponseClass, ArchiveTurnOutcome, ChatArchiveCoordinator, ChatArchiveCursor, ChatArchiveTurn,
    ContentBlockSource, CutClip, DaySpend, EndedVideo, KeywordHit, LedgerAmount, LedgerCursor, LedgerKind, LedgerPage,
    LedgerTransaction, ModerationKeyword, ModerationKeywordStore, ModerationKeywordsSnapshot, ModerationRefresh,
    ModerationVerdict, NoTranscript, PendingArchive, PendingArchiveState, SourceRange, SpendSource, TranscriptNews,
    TranscriptState, TranscriptWork, Transcripts, VideoAction, VideoAnswer, VideoAsk, VideoCloudRecovery, VideoFailure,
    VideoPlan, VideoSource, VideoStanding, VideoState, VideoTranscript, WalletSessionGrant, WalletTicketExchange,
    daily_spend, decode_ledger_page, spend_sources,
};

use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use codepuppy_contracts::entities::{AccountEpoch, AccountId, CloudAuthMode, CloudJobId, IdError, RequestId};
use codepuppy_contracts::layout::CloudStateFile;
use codepuppy_contracts::primitives::{MutationFailure, Redacted};
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};

/// Immutable view published to windows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// Every run the ledger still tracks, whichever account it is of.
    pub pending: Vec<PendingRun>,
    /// True when the last ledger change is not yet known to be on disk.
    pub unsaved: bool,
}

/// State changes the composition root applies to the cloud domain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// The account changed; what was read for the one before is not used any more.
    AccountChanged(AccountEpoch),
    /// A job reached a terminal state; its run leaves the ledger.
    JobSettled { job: CloudJobId },
}

/// Why the cloud domain refused or could not finish an operation.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error("the cloud request was refused")]
    Refused(CloudFailure),
    #[error("the account changed while the cloud request was in flight")]
    StaleEpoch,
    #[error("the locked limits are inconsistent: {0}")]
    Limits(LimitsViolation),
    #[error("the request exceeds a locked limit")]
    Payload(PayloadRejection),
    #[error("uploading this local file needs the user's consent first")]
    UploadConsentMissing,
    #[error("dispatching a task of this project needs the user's consent first")]
    ProjectConsentMissing,
    #[error("the file changed after its upload was agreed to; nothing was sent")]
    UploadChanged,
    #[error(transparent)]
    Envelope(#[from] EnvelopeRefusal),
    #[error("the cloud did not answer")]
    Unreachable,
    /// The job finished, but its answer is a cloud artifact this build cannot fetch; the run is
    /// kept.
    #[error("the answer is stored as cloud artifact {artifact_id}")]
    ResultInArtifact { artifact_id: String },
    #[error("route {route:?} needs credential {required:?}, not {given:?}")]
    AuthModeMismatch { route: CloudRoute, required: CloudAuthMode, given: CloudAuthMode },
    #[error("the cloud state could not be stored")]
    Storage(StorageFailure),
    #[error("the cloud state may not have been stored")]
    StorageUnconfirmed,
    #[error("the cloud state file is unreadable; it was left untouched")]
    CorruptState,
    #[error("the cloud answer does not match its contract")]
    ContractIncompatible,
    #[error("the cloud request is not in the ledger")]
    UnknownRequest,
    #[error("the cloud job is not in the ledger")]
    UnknownJob,
    #[error("the run is in a state that does not allow this")]
    InvalidState,
    #[error("the call does not carry what its tool requires")]
    InvalidCall,
    #[error("an identifier was malformed")]
    InvalidIdentifier(IdError),
    #[error("the wallet session ticket has expired")]
    TicketExpired,
    /// The identifier source kept returning request ids the ledger already holds for other
    /// calls; nothing was ledgered or sent.
    #[error("request id {0:?} already belongs to another ledgered call")]
    DuplicateRequestId(RequestId),
    /// An answer for a request bound to a job named another job, or none; the ledger kept the
    /// bound job and was not written over.
    #[error("request {request_id:?} is bound to job {bound:?}, but the cloud answered {reported:?}")]
    JobConflict { request_id: RequestId, bound: CloudJobId, reported: Option<CloudJobId> },
}

impl From<LimitsViolation> for DomainError {
    fn from(value: LimitsViolation) -> Self {
        Self::Limits(value)
    }
}

impl From<PayloadRejection> for DomainError {
    fn from(value: PayloadRejection) -> Self {
        Self::Payload(value)
    }
}

impl From<IdError> for DomainError {
    fn from(value: IdError) -> Self {
        Self::InvalidIdentifier(value)
    }
}

impl From<MutationFailure<StorageFailure>> for DomainError {
    fn from(value: MutationFailure<StorageFailure>) -> Self {
        match value {
            MutationFailure::Definite { error } => Self::Storage(error),
            MutationFailure::Ambiguous { .. } => Self::StorageUnconfirmed,
        }
    }
}

/// Reads and writes the cloud state files. The storage adapter resolves each file to its
/// path under the data root; the domain owns the document format.
pub trait CloudStoragePorts: Send + Sync {
    /// Side-effect-free read of `file`.
    fn read(&self, file: CloudStateFile) -> Result<RawReadOutcome, StorageFailure>;
    /// Durable, atomic replacement of `file` with `bytes`.
    fn write(&self, file: CloudStateFile, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>>;
}

/// Who is signed in, both read at once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountNow {
    /// The number of the sign-in. A request on its way goes by it. It starts anew with the application, so
    /// nothing that is kept does.
    pub epoch: AccountEpoch,
    /// Whose everything in the cloud is, for good; `None` while nobody is signed in.
    pub id: Option<AccountId>,
}

impl AccountNow {
    pub(crate) fn is(&self, account: &AccountId) -> bool {
        self.id.as_ref() == Some(account)
    }
}

/// The current account as the account domain owns it (writer `account-epoch`).
pub trait AccountEpochPort: Send + Sync {
    fn current(&self) -> AccountNow;

    fn current_epoch(&self) -> AccountEpoch {
        self.current().epoch
    }
}

/// One sign-in, whoever is signed in by now. It says not whose it was, so nothing is kept or paid for under it.
impl AccountEpochPort for AccountEpoch {
    fn current(&self) -> AccountNow {
        AccountNow { epoch: *self, id: None }
    }
}

/// Slice length used while waiting between domain-authorized dispatch attempts so an account switch
/// interrupts waiting promptly.
const WAIT_SLICE: Duration = Duration::from_millis(25);

/// Cooperative cancellation handle standing beside [`CloudTransportPort::wait`]: interrupts retry
/// waits and look-ups immediately without polling sleeps.
#[derive(Clone, Debug, Default)]
pub struct CancelSignal(Arc<(Mutex<bool>, Condvar)>);

impl CancelSignal {
    /// Creates an uncancelled signal.
    pub fn new() -> Self {
        Self::default()
    }

    /// Signals cancellation and wakes every waiter immediately.
    pub fn cancel(&self) {
        let (lock, cv) = &*self.0;
        *lock.lock().unwrap_or_else(PoisonError::into_inner) = true;
        cv.notify_all();
    }

    /// Whether this signal has been cancelled.
    pub fn is_cancelled(&self) -> bool {
        *self.0.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `self` and `other` point to the same underlying signal.
    pub fn same_as(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Waits up to `duration`, returning `false` immediately when cancelled or `keep_going` turns `false`.
    pub fn wait_unless(&self, duration: Duration, mut keep_going: impl FnMut() -> bool) -> bool {
        let (lock, cv) = &*self.0;
        let mut cancelled = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let mut remaining = duration;
        while !remaining.is_zero() {
            if *cancelled || !keep_going() {
                return false;
            }
            let slice = remaining.min(WAIT_SLICE);
            let (guard, waited) = cv.wait_timeout(cancelled, slice).unwrap_or_else(PoisonError::into_inner);
            cancelled = guard;
            if *cancelled || !keep_going() {
                return false;
            }
            remaining = remaining.saturating_sub(if waited.timed_out() { slice } else { Duration::from_millis(1) });
        }
        !*cancelled && keep_going()
    }
}

/// Which credential family to renew after a definite 401 refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RenewTarget {
    Route(CloudRoute),
    Artifact,
}

/// Raw facts reported by one single HTTP send attempt (no domain decision).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendObservation {
    pub answer: Result<CloudAnswer, MutationFailure<CloudFailure>>,
    pub retry_after_s: Option<u64>,
    /// True when the transport proved the request never reached the server
    /// (e.g. DNS failure or TCP connection refused before bytes were sent).
    pub never_sent: bool,
}

/// Sends direct HTTP cloud requests. Only [`DirectCloudHttpRequest`]s cross this port.
/// Adapters execute one attempt and report facts; `codepuppy-cloud` owns every retry, budget,
/// renewal-followup and backoff decision (I-46).
pub trait CloudTransportPort: Send + Sync {
    /// Sends `request` once. The adapter never retries or loops.
    fn send(&self, request: &DirectCloudHttpRequest) -> Result<CloudAnswer, MutationFailure<CloudFailure>>;
    /// Sends `request` once and reports any `Retry-After` seconds value returned with HTTP 429.
    fn send_observing_retry_after(
        &self,
        request: &DirectCloudHttpRequest,
    ) -> (Result<CloudAnswer, MutationFailure<CloudFailure>>, Option<u64>) {
        (self.send(request), None)
    }
    /// Sends `request` once and reports raw transport facts (`Retry-After` on 429 and whether the
    /// transport proved the request never reached the server).
    fn send_observed(&self, request: &DirectCloudHttpRequest) -> SendObservation {
        let (answer, retry_after_s) = self.send_observing_retry_after(request);
        SendObservation { answer, retry_after_s, never_sent: false }
    }
    /// The computer the requests go to, by its name. `None` while there is none to send to.
    fn host(&self) -> Option<String> {
        None
    }
    /// The credential a request on `route` is sent with for the account of `epoch`; `None` once that has left.
    fn credential(&self, _epoch: AccountEpoch, _route: CloudRoute) -> Option<Redacted<String>> {
        None
    }
    /// Renews credentials for `epoch` and `target` once after a definite 401. Returns `true` only
    /// when a fresh credential is now held for the same `epoch`; never sends any cloud request.
    fn renew(&self, _epoch: AccountEpoch, _target: RenewTarget) -> bool {
        false
    }
    /// Waits `duration` before an allowed same-key dispatch attempt, returning `false` when the
    /// account changed or the operation was cancelled.
    fn wait(&self, _epoch: AccountEpoch, _duration: std::time::Duration) -> bool {
        true
    }
    /// Whether the caller has cancelled this cloud call.
    fn is_cancelled(&self) -> bool {
        false
    }
    /// Whether the cloud can say what it recorded for a request id. Without it an unknown outcome
    /// stays unknown: nothing asks for it, and only the user can find out.
    fn looks_up_requests(&self) -> bool {
        true
    }
    /// Read-only lookup of what the cloud recorded for `request` under `epoch`'s credential.
    fn reconcile_by_request_id(&self, epoch: AccountEpoch, request: &RequestId) -> ReconcileFinding;
    /// Reads the bytes of `artifact` once with `bearer`, a credential for `artifact.read`. Reading
    /// charges nothing. An adapter that reads no artifacts refuses.
    fn artifact(
        &self,
        _artifact: &ArtifactRef,
        _bearer: Redacted<String>,
    ) -> Result<Vec<u8>, MutationFailure<CloudFailure>> {
        Err(MutationFailure::definite(CloudFailure::ContractIncompatible))
    }
    /// Reads the bytes of `artifact` once for `epoch` using its current artifact credential.
    fn read_artifact(
        &self,
        _epoch: AccountEpoch,
        _artifact: &ArtifactRef,
    ) -> Result<Vec<u8>, MutationFailure<CloudFailure>> {
        Err(MutationFailure::definite(CloudFailure::ContractIncompatible))
    }
}

/// Storage, transport and account-epoch operations the cloud domain needs.
pub trait Ports: CloudStoragePorts + CloudTransportPort + AccountEpochPort {}

impl<T: CloudStoragePorts + CloudTransportPort + AccountEpochPort> Ports for T {}

#[cfg(test)]
mod tests;
