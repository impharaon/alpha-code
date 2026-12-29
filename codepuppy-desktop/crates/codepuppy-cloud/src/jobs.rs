//! The pending-runs ledger (writer `cloud-reconciliation`, `CloudStateFile::PendingRuns`) and
//! the dispatch of billable cloud calls (AC-13).
//!
//! A billable call is written to the ledger before it is sent. When its answer is lost the
//! domain asks the cloud, read-only, what it recorded for the request id; it never sends the
//! request again on its own, and never under a new id. A request the cloud provably never
//! received may be resent by the user with the same id and idempotency key. So may a task of which
//! nobody knows whether it arrived: the cloud knows it by that key and starts it once, so whoever
//! asks for the same task again gets the one there is. A new call never
//! takes a request id a ledgered run holds, and an answer never rebinds a run to another job.
//! Everything on record is of one account, by its identity: the number of a sign-in is used again
//! after a restart. Under another account a run is never polled, resent, stopped or fetched, and
//! nothing is deleted. It waits, and goes on when its own account signs in again.
//!
//! The ledger is one shared handle: a clone is the same ledger. A submission, a lookup or a status
//! read runs on whichever thread may wait for the network, while windows read the runs and the
//! account changes. No lock is held while the network answers, and one request id is only ever
//! worked on by one caller at a time.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use codepuppy_contracts::entities::{AccountEpoch, AccountId, CloudJobId, RequestId, SessionId};
use codepuppy_contracts::layout::CloudStateFile;
use codepuppy_contracts::ports::{ClockPort, IdMintPort, MonotonicInstant};
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, Sha256Digest, UtcTimestamp};
use codepuppy_contracts::storage::RawReadOutcome;
use serde::{Deserialize, Serialize};

use crate::activity::{JobPhase, JobStatus, RunActivity, RunPhase, extract_answered_text};
use crate::artifact::{ArtifactRef, GeneratedImage, ImageSaveFailure, SavedImage};
use crate::delivery::{Attempt, Delivery, DueRun, LocalIoFailure, SOON, Tries};
use crate::envelope;
use crate::outcome::CloudCallFailure;
use crate::returns::RunReturn;
use crate::tasks::TaskOrder;
use crate::tools::{
    CloudRequestPlanner, CloudRoute, CloudToolCall, DirectCloudHttpRequest, FirstPartyCloudTool, IdempotencyKey,
};
use crate::video_archive::request::{Question, failure_code};
use crate::video_archive::{
    EndedVideo, ModerationKeywordStore, VideoAsk, VideoCloudRecovery, VideoSource, decode_video_result,
};
use crate::{
    AccountEpochPort, AccountNow, CloudStoragePorts, CloudTransportPort, Command, DomainError, RenewTarget,
    SendObservation, Snapshot,
};

/// Version of the pending-runs document this build writes and reads.
pub const PENDING_RUNS_SCHEMA_VERSION: u32 = 1;
/// Total HTTP send attempts allowed under ONE budget for a same-key `JobDispatch` without lookup.
pub const DISPATCH_MAX_ATTEMPTS: u32 = 3;
/// Base pause between allowed same-key `JobDispatch` attempts (multiplied by retry step).
pub const DISPATCH_RETRY_PAUSE_MS: u64 = 250;

const fn is_zero_u32(value: &u32) -> bool {
    *value == 0
}

/// A definite refusal by the cloud: the call had no effect and was not charged.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum CloudFailure {
    #[error("the cloud credential was not accepted")]
    Unauthorized,
    #[error("the account cannot pay for this call")]
    PaymentRequired {
        /// What is in the way: the plan is used up, the wallet has too little, or the account is suspended.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
    },
    #[error("the account may not make this call")]
    Forbidden,
    #[error("the cloud asked to slow down")]
    RateLimited,
    #[error("the cloud refused the request")]
    InvalidRequest {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
    },
    #[error("the cloud does not know the addressed job")]
    NotFound,
    #[error("the request conflicts with the job's state")]
    Conflict,
    #[error("the cloud answer does not match its contract")]
    ContractIncompatible,
}

impl CloudFailure {
    /// Whether the cloud refused before it looked whether it has the task already.
    pub const fn leaves_open(&self) -> bool {
        matches!(self, Self::Unauthorized | Self::Forbidden | Self::RateLimited)
    }
}

/// A successful answer.
#[derive(Clone, PartialEq, Eq)]
pub enum CloudAnswer {
    /// The cloud accepted a job it finishes later.
    Accepted { job: CloudJobId },
    /// The cloud answered synchronously with this document.
    Body(Vec<u8>),
}

impl std::fmt::Debug for CloudAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Accepted { job } => f.debug_struct("Accepted").field("job", job).finish(),
            Self::Body(body) => write!(f, "Body({} bytes)", body.len()),
        }
    }
}

/// What a read-only lookup by request id found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReconcileFinding {
    /// The cloud received the request; asynchronous calls name their job.
    Received { job: Option<CloudJobId> },
    /// The cloud has no record of the request.
    NotReceived,
    /// The lookup itself did not get an answer.
    Unreachable { cause: AmbiguousCause },
}

/// Where a ledgered run stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum PendingState {
    /// Recorded before sending; no answer yet.
    PreCommitted,
    /// The cloud accepted the job.
    Accepted {
        job: CloudJobId,
        #[serde(rename = "acceptedAt")]
        accepted_at: UtcTimestamp,
    },
    /// The cloud answered synchronously with a paid result; kept on disk until handed over to
    /// the caller (`note_handed_over`).
    Answered { body: Vec<u8> },
    /// The answer was lost and the cloud could not be asked yet.
    Unconfirmed { cause: AmbiguousCause },
    /// The cloud confirmed it never received the request.
    NotReceived,
}

impl PendingState {
    /// The job this state binds its request to, if any.
    pub const fn job(&self) -> Option<&CloudJobId> {
        match self {
            Self::Accepted { job, .. } => Some(job),
            _ => None,
        }
    }

    /// Whether nobody knows what became of the request, or it never arrived.
    const fn is_unheard(&self) -> bool {
        matches!(self, Self::PreCommitted | Self::Unconfirmed { .. } | Self::NotReceived)
    }
}

/// One ledgered billable request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingRun {
    pub request_id: RequestId,
    /// Whose it is.
    pub account: AccountId,
    pub tool: FirstPartyCloudTool,
    pub idempotency_key: IdempotencyKey,
    pub created_at: UtcTimestamp,
    /// Digest of the request body, so a resend is provably the same intent.
    pub body_digest: Sha256Digest,
    pub state: PendingState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<VideoSource>,
    /// Who waits for the answer to a video question.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asked_by: Vec<VideoAsk>,
    /// Where what it makes belongs; none for a call whose answer is all there is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<TaskOrder>,
    /// The user wants its job to end. Of a video question those who wait for its answer say so
    /// ([`Self::asked_by`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stop_wanted: bool,
    /// Stable digest identifying the caller's operation scope (e.g. automatic vision picture + turn).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller: Option<Sha256Digest>,
    /// Additional caller scopes that shared this run while it was in flight (I-46).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_callers: Vec<Sha256Digest>,
    /// Total HTTP send attempts already made under this run's single budget (I-46).
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub attempts: u32,
    /// Whether an accepted job reply still needs to be handed over to the caller (I-46).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub awaiting_handover: bool,
    /// Exact request body for an ordered/billable dispatch, persisted before anything leaves so
    /// an unheard task comes back after a restart with the same body and idempotency key (I-46).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_body: Option<Vec<u8>>,
    /// Caller-requested project-relative output path for `ImageGenerate`, persisted before send.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save_to: Option<String>,
    /// Content of the file that stood at `save_to` when the image was ordered: the image replaces that one and no other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save_over: Option<Sha256Digest>,
    /// Project-relative path of a paid generated image once written to disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_file: Option<String>,
    /// Latest local filesystem failure while saving a paid generated image, kept across restarts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_failure: Option<LocalIoFailure>,
    /// What was paid for is not to be had: the file of a generated image at the last attempt, or anything of a job the
    /// cloud does not know any more ([`Self::is_lost`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub delivery_failed: bool,
}

impl PendingRun {
    /// The accepted job, if any.
    pub const fn job(&self) -> Option<&CloudJobId> {
        self.state.job()
    }

    /// Whether nobody wants its job any more. It runs, and costs, until the cloud says that it ended.
    pub fn is_unwanted(&self) -> bool {
        self.stop_wanted || (!self.asked_by.is_empty() && self.asked_by.iter().all(|ask| ask.gave_up))
    }

    /// Whether the cloud does not know its job any more. It is not asked about again, and the user puts it aside.
    pub const fn is_lost(&self) -> bool {
        self.delivery_failed && self.job().is_some()
    }

    fn needs_image_fetch(&self) -> bool {
        self.tool == FirstPartyCloudTool::ImageGenerate
            && matches!(self.state, PendingState::Answered { .. })
            && self.saved_file.is_none()
            && !self.delivery_failed
            && self.order.is_some()
    }

    fn image_delivery(&self, tries: &BTreeMap<RequestId, Tries>) -> Delivery {
        if self.saved_file.is_some() {
            return Delivery::Saved;
        }
        if self.delivery_failed {
            return Delivery::Failed;
        }
        if let Some(failure) = self.local_failure {
            return Delivery::LocalBlocked(failure);
        }
        match tries.get(&self.request_id) {
            Some(tries) if tries.count > SOON.len() => Delivery::Retrying,
            _ => Delivery::Fetching,
        }
    }

    fn has_caller(&self, scope: Sha256Digest) -> bool {
        self.caller == Some(scope) || self.extra_callers.contains(&scope)
    }

    fn attach_caller(&mut self, scope: Sha256Digest) -> bool {
        if self.caller.is_none() {
            self.caller = Some(scope);
            true
        } else if self.caller != Some(scope) && !self.extra_callers.contains(&scope) {
            self.extra_callers.push(scope);
            true
        } else {
            false
        }
    }
}

/// A scoped synchronous billable call the cloud confirmed it ran whose answer was lost, so the same
/// caller scope never starts a second paid call (I-46).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LostResult {
    pub request_id: RequestId,
    pub account: AccountId,
    pub tool: FirstPartyCloudTool,
    pub body_digest: Sha256Digest,
    pub caller: Sha256Digest,
}

/// The pending-runs file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingRunsDocument {
    pub schema_version: u32,
    pub runs: Vec<PendingRun>,
    /// The video questions whose jobs ended, newest last. Their answers are not kept here: the jobs
    /// have them. Each stays until its job is gone, so its request id finds it however many came
    /// after it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ended: Vec<EndedVideo>,
    /// The jobs that ended and whose files are not saved yet, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub due: Vec<DueRun>,
    /// The tasks whose files are here and whose chat has not gone on with them yet, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub returns: Vec<RunReturn>,
    /// Scoped synchronous calls the cloud confirmed it ran whose answer was lost.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lost_results: Vec<LostResult>,
}

impl Default for PendingRunsDocument {
    fn default() -> Self {
        Self {
            schema_version: PENDING_RUNS_SCHEMA_VERSION,
            runs: Vec::new(),
            ended: Vec::new(),
            due: Vec::new(),
            returns: Vec::new(),
            lost_results: Vec::new(),
        }
    }
}

/// What a dispatch, resend or reconcile ended with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DispatchOutcome {
    /// The cloud accepted the job.
    Accepted { request_id: RequestId, job: CloudJobId },
    /// The cloud answered synchronously.
    Answered { request_id: RequestId, body: Vec<u8> },
    /// The cloud refused this attempt. When `prior_unconfirmed` is `true`, an earlier sending under
    /// `request_id` had an unknown outcome and remains open in the ledger.
    Refused { request_id: RequestId, failure: CloudFailure, prior_unconfirmed: bool },
    /// The outcome is unknown and the run is kept; it is only ever looked up, not resent.
    Unconfirmed { request_id: RequestId, cause: AmbiguousCause },
    /// The cloud never received the request; the user may resend it with the same key.
    NotReceived { request_id: RequestId },
    /// The cloud ran the synchronous call but its answer was lost.
    ReceivedWithoutResult { request_id: RequestId },
    /// The account changed while the request was in flight. What the cloud said is on record for the
    /// account that asked, and nobody else hears it.
    DiscardedStaleEpoch { request_id: RequestId },
    /// Stopped before any network attempt left this machine; zero server effect.
    CancelledBeforeSend,
}

/// A run that left the ledger because its job reached a terminal state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettledRun {
    pub request_id: RequestId,
    pub tool: FirstPartyCloudTool,
    pub job: CloudJobId,
    pub video: Option<VideoSource>,
}

/// Result of the startup pass over the ledger.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecoveryReport {
    /// Runs of the current account looked up read-only, with their new standing.
    pub reconciled: Vec<DispatchOutcome>,
    /// Lookups whose answer contradicted the job a run is bound to; those runs were left as
    /// they were.
    pub conflicts: Vec<DomainError>,
}

/// The ports one cloud operation uses.
#[derive(Clone, Copy)]
pub struct CloudContext<'a> {
    pub transport: &'a dyn CloudTransportPort,
    pub storage: &'a dyn CloudStoragePorts,
    pub ids: &'a dyn IdMintPort,
    pub clock: &'a dyn ClockPort,
    pub account: &'a dyn AccountEpochPort,
}

/// Finished runs kept in memory, newest last.
const RECENT_RUNS: usize = 20;
/// Finished video transcripts kept in memory. The answer to an older question is read from its job.
const TRANSCRIPTS: usize = 64;

/// How an in-flight operation flight ended for its waiting callers.
#[derive(Clone, Debug)]
enum FlightState {
    /// The leader settled the operation (or failed before sending).
    Settled(Result<DispatchOutcome, DomainError>),
    /// The leader's own frame was cancelled during a retry pause while other waiters remain;
    /// the next surviving waiter continues the remaining budget under the same request id.
    Handoff,
}

/// An in-flight operation shared by every concurrent waiter on that operation's identity
/// (same operation caller/task, or same `(account, body_digest)` for vision readings).
#[derive(Debug)]
pub(crate) struct OperationFlight {
    request_id: RequestId,
    state: Mutex<Option<FlightState>>,
    done: Condvar,
    /// Number of non-leader waiters currently waiting for this operation.
    waiters: AtomicUsize,
}

impl OperationFlight {
    fn new(request_id: RequestId) -> Self {
        Self { request_id, state: Mutex::new(None), done: Condvar::new(), waiters: AtomicUsize::new(0) }
    }

    fn has_waiters(&self) -> bool {
        self.waiters.load(Ordering::SeqCst) > 0
    }
}

/// Counts one waiting follower on a shared [`OperationFlight`] until it stops waiting or finishes.
struct OperationWaiterGuard(Arc<OperationFlight>);

impl OperationWaiterGuard {
    fn enter(flight: &Arc<OperationFlight>) -> Self {
        flight.waiters.fetch_add(1, Ordering::SeqCst);
        Self(Arc::clone(flight))
    }
}

impl Drop for OperationWaiterGuard {
    fn drop(&mut self) {
        self.0.waiters.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The pending-runs file as it is in memory, and what the cloud said about its runs since.
#[derive(Debug, Default)]
pub(crate) struct Ledger {
    pub(crate) document: PendingRunsDocument,
    pub(crate) unsaved: bool,
    /// Requests a caller is sending or looking up right now.
    pub(crate) busy: BTreeSet<RequestId>,
    /// The last phase the cloud reported for a job that still runs.
    pub(crate) phases: BTreeMap<CloudJobId, JobPhase>,
    /// When a call that waits for a video job last asked about it.
    pub(crate) asked: BTreeMap<CloudJobId, MonotonicInstant>,
    /// The video questions that came to nothing on their way to the cloud, for each call that waited: the code of why. It
    /// may have been told before that they go.
    pub(crate) unheard: BTreeMap<(RequestId, Sha256Digest), String>,
    /// The attempts at the files of jobs that ended.
    pub(crate) tries: BTreeMap<CloudJobId, Tries>,
    /// The attempts at fetching/saving paid generated images whose bytes are not on disk yet.
    pub(crate) image_tries: BTreeMap<RequestId, Tries>,
    /// Jobs the cloud said it does not stop. Nobody tells it again but the user, or the next start.
    kept_on: BTreeSet<CloudJobId>,
    /// Runs that left the ledger in this process.
    recent: VecDeque<RunActivity>,
    /// The jobs whose end was on record when the ledger was read.
    ended_earlier: BTreeSet<CloudJobId>,
    /// Earliest monotonic instant each chat session's archive may retry after a 429 `Retry-After`.
    /// Until when the cloud wants to hear nothing about a job.
    waits: BTreeMap<CloudJobId, MonotonicInstant>,
    pub(crate) archive_wait_until: BTreeMap<SessionId, (AccountEpoch, MonotonicInstant)>,
    /// In-flight operations keyed by `request_id` so concurrent frames/turns share one operation.
    pub(crate) inflight: BTreeMap<RequestId, Arc<OperationFlight>>,
}

impl Ledger {
    pub(crate) fn keep_recent(&mut self, run: RunActivity) {
        self.recent.push_back(run);
        while self.recent.len() > RECENT_RUNS {
            self.recent.pop_front();
        }
    }

    /// Whether `run` is to end, and the cloud has said neither that it did nor that it does not stop it.
    fn is_stopping(&self, run: &PendingRun) -> bool {
        run.job().is_some_and(|job| match self.phases.get(job) {
            Some(JobPhase::Cancelling) => true,
            Some(phase) if phase.is_terminal() => false,
            _ => run.is_unwanted() && !run.is_lost() && !self.kept_on.contains(job),
        })
    }

    fn position(&self, request_id: &RequestId) -> Option<usize> {
        self.document.runs.iter().position(|run| &run.request_id == request_id)
    }

    /// Finds an existing ledgered operation matching `(account, call, scope, body_digest)`:
    /// - Cross-turn in-flight `Vision` readings share by `(account, Vision, body_digest)`.
    /// - Scoped operations (`scope = Some(s)`) match any run of `(account, tool, body_digest)` that
    ///   has `s` (including `Answered` awaiting hand-over, `Accepted`, or `is_unheard()`).
    ///
    /// A call without a scope is a wish of its own, however equal it is to another: only its request id finds its
    /// operation again ([`CloudJobService::send_again`]).
    fn find_existing_operation(
        &self,
        account: &AccountId,
        call: &CloudToolCall,
        scope: Option<Sha256Digest>,
        body: Sha256Digest,
    ) -> Option<usize> {
        if !call.tool.is_billable() || call.tool == FirstPartyCloudTool::VideoUnderstand {
            return None;
        }
        if call.tool == FirstPartyCloudTool::Vision
            && let Some(idx) = self.document.runs.iter().position(|run| {
                run.tool == FirstPartyCloudTool::Vision
                    && run.account == *account
                    && run.body_digest == body
                    && self.inflight.contains_key(&run.request_id)
            })
        {
            return Some(idx);
        }
        if let Some(s) = scope
            && let Some(idx) = self.document.runs.iter().position(|run| {
                (run.tool, &run.account, run.body_digest) == (call.tool, account, body)
                    && run.has_caller(s)
                    && (run.state.is_unheard()
                        || run.awaiting_handover
                        || matches!(run.state, PendingState::Answered { .. })
                        || self.inflight.contains_key(&run.request_id))
            })
        {
            return Some(idx);
        }
        None
    }

    pub(crate) fn activity_of_run(&self, run: &PendingRun) -> RunActivity {
        if run.is_lost() {
            let phase = RunPhase::Job(JobPhase::Failed);
            return RunActivity { delivery: Some(Delivery::Gone), ..RunActivity::of(run, phase) };
        }
        let phase = match &run.state {
            PendingState::Accepted { job, .. } => {
                self.phases.get(job).copied().map_or(RunPhase::Accepted, RunPhase::Job)
            }
            PendingState::Answered { .. } => RunPhase::Answered,
            PendingState::NotReceived => RunPhase::NotReceived,
            PendingState::PreCommitted | PendingState::Unconfirmed { .. } => RunPhase::Unconfirmed,
        };
        let mut item = RunActivity { is_stopping: self.is_stopping(run), ..RunActivity::of(run, phase) };
        if let PendingState::Answered { body } = &run.state {
            item.answer = extract_answered_text(run.tool, body);
            item.saved_files = run.saved_file.iter().cloned().collect();
            if run.tool == FirstPartyCloudTool::ImageGenerate {
                item.delivery = Some(run.image_delivery(&self.image_tries));
            }
        }
        item
    }

    /// ONE unified rule governing when an operation may leave `PendingRunsDocument` (I-46):
    /// (a) proven never to have left this machine (or definitely refused on its first send),
    /// (b) its result is with the user (files saved on disk, or text reply taken by the asking engine), or
    /// (c) the user explicitly put it aside.
    pub(crate) fn exit_run(&mut self, request_id: &RequestId, exit: LedgerExit) -> Result<bool, DomainError> {
        let Some(index) = self.position(request_id) else { return Ok(false) };
        let allowed = {
            let run = &self.document.runs[index];
            match exit {
                LedgerExit::ProvenNeverSent => {
                    self.check_binding(index, None)?;
                    !matches!(run.state, PendingState::Answered { .. } | PendingState::Accepted { .. })
                }
                LedgerExit::DeliveredToUser => {
                    self.check_binding(index, None)?;
                    matches!(run.state, PendingState::Answered { .. })
                        && (run.tool != FirstPartyCloudTool::ImageGenerate
                            || run.order.is_none()
                            || run.saved_file.is_some())
                }
                LedgerExit::PutAsideByUser => {
                    !self.inflight.contains_key(request_id)
                        && (self.activity_of_run(run).may_put_aside() || run.is_unwanted())
                }
            }
        };
        if !allowed {
            return Ok(false);
        }
        let run = self.document.runs.remove(index);
        if exit == LedgerExit::ProvenNeverSent {
            self.came_to_nothing(&run, None);
        }
        self.image_tries.remove(request_id);
        Ok(true)
    }

    /// Retires a `DueRun` from `PendingRunsDocument` ONLY when its files are saved (`DeliveredToUser`)
    /// or the user explicitly put it aside (`PutAsideByUser`) — never on `Attempt::Failed` (I-46).
    pub(crate) fn exit_due_at(&mut self, index: usize, exit: LedgerExit) -> Option<DueRun> {
        let allowed = match exit {
            LedgerExit::DeliveredToUser => true,
            LedgerExit::PutAsideByUser => {
                let due = &self.document.due[index];
                due.activity(due.delivery(&self.tries)).may_put_aside()
            }
            LedgerExit::ProvenNeverSent => false,
        };
        if !allowed {
            return None;
        }
        let due = self.document.due.remove(index);
        self.tries.remove(&due.job);
        Some(due)
    }

    fn move_to_lost_results(&mut self, request_id: &RequestId) -> Result<(), DomainError> {
        let Some(index) = self.position(request_id) else { return Ok(()) };
        self.check_binding(index, None)?;
        let run = self.document.runs.remove(index);
        self.image_tries.remove(request_id);
        for caller in run.caller.into_iter().chain(run.extra_callers) {
            let lost = LostResult {
                request_id: run.request_id.clone(),
                account: run.account.clone(),
                tool: run.tool,
                body_digest: run.body_digest,
                caller,
            };
            if !self.document.lost_results.contains(&lost) {
                self.document.lost_results.push(lost);
            }
        }
        Ok(())
    }

    fn scoped_lost_result(
        &self,
        account: &AccountId,
        tool: FirstPartyCloudTool,
        scope: Sha256Digest,
        body: Sha256Digest,
    ) -> Option<RequestId> {
        self.document.lost_results.iter().find_map(|lost| {
            ((lost.tool, &lost.account, lost.caller, lost.body_digest) == (tool, account, scope, body))
                .then(|| lost.request_id.clone())
        })
    }

    /// Keeps `run`, whose `job` ended with an answer unless there is a `failure`, on record if it asked
    /// about a video.
    fn remember(&mut self, run: &PendingRun, job: &CloudJobId, failure: Option<String>) {
        let Some(video) = run.video else { return };
        self.document.ended.push(EndedVideo {
            request_id: run.request_id.clone(),
            account: run.account.clone(),
            job: job.clone(),
            video,
            body_digest: run.body_digest,
            asked_by: run.asked_by.clone(),
            failure,
        });
    }

    /// A request id no ledgered run holds, so a new call can never take over another call's run.
    /// A source that repeats ids, such as a counter that starts over after a restart, is asked
    /// again. Of `runs + 1` distinct ids at least one is free, so a source that returned that
    /// many ids without a free one repeats itself and is refused before anything is ledgered.
    fn mint_free_request_id(&self, ids: &dyn IdMintPort) -> Result<RequestId, DomainError> {
        let mut candidate = ids.mint_request_id()?;
        for _ in 0..self.document.runs.len() {
            if self.position(&candidate).is_none() {
                return Ok(candidate);
            }
            candidate = ids.mint_request_id()?;
        }
        if self.position(&candidate).is_none() {
            Ok(candidate)
        } else {
            Err(DomainError::DuplicateRequestId(candidate))
        }
    }

    /// A run bound to a job keeps it: an answer for the same request id that names another job,
    /// or none, contradicts the ledger. It is refused and nothing is written over.
    fn check_binding(&self, index: usize, reported: Option<&CloudJobId>) -> Result<(), DomainError> {
        let run = &self.document.runs[index];
        match run.job() {
            Some(bound) if reported != Some(bound) => Err(DomainError::JobConflict {
                request_id: run.request_id.clone(),
                bound: bound.clone(),
                reported: reported.cloned(),
            }),
            _ => Ok(()),
        }
    }
}

/// Whether the paid answer `body` of `tool` is one: every tool answers with a JSON document. Whether that of an image
/// can be used, its delivery finds out and keeps ([`CloudJobService::deliver_generated_image`]).
fn is_readable(tool: FirstPartyCloudTool, body: &[u8]) -> bool {
    tool == FirstPartyCloudTool::ImageGenerate
        || serde_json::from_str::<serde_json::Value>(&String::from_utf8_lossy(body)).is_ok()
}

/// Whether the cloud says in `body` how another job stands than the one `call` asks about: that is no answer to it, and
/// neither job is changed by it.
fn is_about_another(call: &CloudToolCall, body: &[u8]) -> bool {
    call.job.as_ref().is_some_and(|asked| JobStatus::decode(body).is_ok_and(|status| status.job != *asked))
}

/// What every handle of one ledger shares.
struct Shared {
    ledger: Mutex<Ledger>,
    /// Held while the file is written, and always taken before the ledger, so the newest state is
    /// the one that ends up on disk.
    writer: Mutex<()>,
    video: Mutex<VideoCloudRecovery>,
    keywords: Mutex<ModerationKeywordStore>,
}

fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the caller of a request of `epoch` hears of its `outcome`: nothing once that account has left.
fn heard(
    outcome: DispatchOutcome,
    request_id: &RequestId,
    epoch: AccountEpoch,
    ctx: &CloudContext<'_>,
) -> DispatchOutcome {
    if matches!(outcome, DispatchOutcome::CancelledBeforeSend) || ctx.account.current_epoch() == epoch {
        outcome
    } else {
        DispatchOutcome::DiscardedStaleEpoch { request_id: request_id.clone() }
    }
}

/// One request id a caller is working on; released when the caller is done, however it ends.
struct Claim<'a> {
    service: &'a CloudJobService,
    request_id: Option<RequestId>,
}

impl Claim<'_> {
    fn into_delivery_claim(mut self) -> DeliveryClaim {
        DeliveryClaim { service: self.service.clone(), request_id: self.request_id.take() }
    }
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        if let Some(id) = self.request_id.take() {
            self.service.ledger().busy.remove(&id);
        }
    }
}

/// Exclusive delivery claim on a ledgered request id; held across the whole image fetch and
/// disk write and released automatically on drop, also when the caller unwinds in a panic.
#[derive(Debug)]
pub struct DeliveryClaim {
    service: CloudJobService,
    request_id: Option<RequestId>,
}

impl Drop for DeliveryClaim {
    fn drop(&mut self) {
        if let Some(id) = self.request_id.take() {
            self.service.ledger().busy.remove(&id);
        }
    }
}

/// Releases an in-flight operation entry and wakes all waiting callers even on early return.
struct OperationFlightGuard<'a> {
    service: &'a CloudJobService,
    flight: Arc<OperationFlight>,
    finished: bool,
}

impl OperationFlightGuard<'_> {
    fn finish(mut self, outcome: &Result<DispatchOutcome, DomainError>) {
        self.finished = true;
        self.service.ledger().inflight.remove(&self.flight.request_id);
        *held(&self.flight.state) = Some(FlightState::Settled(outcome.clone()));
        self.flight.done.notify_all();
    }

    fn handoff(mut self) {
        self.finished = true;
        self.service.ledger().inflight.remove(&self.flight.request_id);
        *held(&self.flight.state) = Some(FlightState::Handoff);
        self.flight.done.notify_all();
    }
}

impl Drop for OperationFlightGuard<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.service.ledger().inflight.remove(&self.flight.request_id);
            let fallback = Ok(DispatchOutcome::Unconfirmed {
                request_id: self.flight.request_id.clone(),
                cause: AmbiguousCause::Transport,
            });
            *held(&self.flight.state) = Some(FlightState::Settled(fallback));
            self.flight.done.notify_all();
        }
    }
}

/// The only three grounds on which a billable entry may leave `PendingRunsDocument` (I-46).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LedgerExit {
    /// (a) Proven never to have left this machine, or definitely refused on its first send.
    ProvenNeverSent,
    /// (b) Its result is with the user: files saved on disk, or text reply taken by the asking engine.
    DeliveredToUser,
    /// (c) The user explicitly put the entry aside.
    PutAsideByUser,
}

/// Why a call proven never to have left this machine stayed here (I-46).
enum NeverSentReason {
    /// No way to the cloud before sending (offline, DNS or connection refused).
    Unreachable,
    /// Refused locally before sending (signed out, renewal refused or route not permitted).
    Refused(CloudFailure),
}

impl NeverSentReason {
    const fn refusal(&self) -> Option<&CloudFailure> {
        match self {
            Self::Refused(failure) => Some(failure),
            Self::Unreachable => None,
        }
    }

    fn into_outcome(self, request_id: RequestId, prior_unconfirmed: bool) -> DispatchOutcome {
        match self {
            Self::Refused(failure) => DispatchOutcome::Refused { request_id, failure, prior_unconfirmed },
            Self::Unreachable => DispatchOutcome::NotReceived { request_id },
        }
    }
}

/// Outcome of executing an operation's HTTP send(s) under its single persisted attempt budget.
enum BudgetOutcome {
    Attempted(Result<CloudAnswer, MutationFailure<CloudFailure>>),
    /// Proven never to have left this machine during this send budget (`never_sent == true`).
    NeverSent(NeverSentReason),
    CancelledBeforeFirstSend,
    LeaderHandoff {
        cause: AmbiguousCause,
    },
    PreSendStorage(DomainError),
}

/// Owns the pending-runs ledger for one application instance. A clone is a handle to the same
/// ledger.
#[derive(Clone)]
pub struct CloudJobService {
    shared: Arc<Shared>,
}

impl Default for CloudJobService {
    fn default() -> Self {
        Self::of(PendingRunsDocument::default())
    }
}

impl fmt::Debug for CloudJobService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Snapshot { pending, unsaved } = self.snapshot();
        f.debug_struct("CloudJobService").field("runs", &pending).field("unsaved", &unsaved).finish()
    }
}

/// Two ledgers are equal when they hold the same runs and are equally saved.
impl PartialEq for CloudJobService {
    fn eq(&self, other: &Self) -> bool {
        self.snapshot() == other.snapshot()
    }
}

impl Eq for CloudJobService {}

impl CloudJobService {
    fn of(document: PendingRunsDocument) -> Self {
        let ended_earlier = document.due.iter().map(|due| due.job.clone()).collect();
        Self {
            shared: Arc::new(Shared {
                ledger: Mutex::new(Ledger { document, ended_earlier, ..Ledger::default() }),
                writer: Mutex::new(()),
                video: Mutex::new(VideoCloudRecovery::new(TRANSCRIPTS)),
                keywords: Mutex::new(ModerationKeywordStore::new()),
            }),
        }
    }

    pub(crate) fn ledger(&self) -> MutexGuard<'_, Ledger> {
        held(&self.shared.ledger)
    }

    /// The transcripts of finished video jobs. Never held across the network.
    pub(crate) fn video(&self) -> MutexGuard<'_, VideoCloudRecovery> {
        held(&self.shared.video)
    }

    /// The moderation keywords of the current account. Never held across the network.
    pub(crate) fn keywords(&self) -> MutexGuard<'_, ModerationKeywordStore> {
        held(&self.shared.keywords)
    }

    /// Reads the ledger. A missing file is an empty ledger; an unreadable one is an error and
    /// is never silently replaced.
    pub fn load(storage: &dyn CloudStoragePorts) -> Result<Self, DomainError> {
        let document = match storage.read(CloudStateFile::PendingRuns).map_err(DomainError::Storage)? {
            RawReadOutcome::Missing => PendingRunsDocument::default(),
            RawReadOutcome::Bytes(bytes) => serde_json::from_slice::<PendingRunsDocument>(&bytes)
                .ok()
                .filter(|document| document.schema_version == PENDING_RUNS_SCHEMA_VERSION)
                .ok_or(DomainError::CorruptState)?,
        };
        Ok(Self::of(document))
    }

    pub fn snapshot(&self) -> Snapshot {
        let ledger = self.ledger();
        Snapshot { pending: ledger.document.runs.clone(), unsaved: ledger.unsaved }
    }

    pub fn runs(&self) -> Vec<PendingRun> {
        self.ledger().document.runs.clone()
    }

    pub fn run(&self, request_id: &RequestId) -> Option<PendingRun> {
        let ledger = self.ledger();
        ledger.position(request_id).map(|index| ledger.document.runs[index].clone())
    }

    /// What `account` runs or ran in the cloud, newest first. Runs of another one are left out.
    pub fn activity(&self, account: &AccountId) -> Vec<RunActivity> {
        let ledger = self.ledger();
        let running =
            ledger.document.runs.iter().filter(|run| run.account == *account).map(|run| ledger.activity_of_run(run));
        let due = ledger.document.due.iter().filter(|due| due.account == *account);
        let due = due.map(|due| due.activity(due.delivery(&ledger.tries)));
        let mut activity: Vec<RunActivity> =
            ledger.recent.iter().filter(|run| run.account == *account).cloned().chain(due).chain(running).collect();
        activity.sort_by_key(|run| std::cmp::Reverse(run.created_at));
        activity
    }

    /// Marks a paid answer as handed over to the user's side: removes [`PendingState::Answered`]
    /// from `PendingRuns` (ONLY when its files, if any, are also saved on disk!) and clears
    /// `awaiting_handover` on [`PendingState::Accepted`].
    pub fn note_handed_over(&self, request_id: &RequestId, storage: &dyn CloudStoragePorts) {
        enum Action {
            Exit,
            ClearAccepted,
            None,
        }
        let action = {
            let mut ledger = self.ledger();
            match ledger.position(request_id) {
                Some(idx) if matches!(ledger.document.runs[idx].state, PendingState::Answered { .. }) => Action::Exit,
                Some(idx) if ledger.document.runs[idx].awaiting_handover => {
                    ledger.document.runs[idx].awaiting_handover = false;
                    Action::ClearAccepted
                }
                _ => Action::None,
            }
        };
        match action {
            Action::Exit => {
                let _ = self.exit_run(request_id, LedgerExit::DeliveredToUser, storage);
            }
            Action::ClearAccepted => {
                self.persist_best_effort(storage);
            }
            Action::None => {}
        }
    }

    /// Explicitly puts an undelivered, unknown or failed operation of `account` aside on the
    /// user's own action (`LedgerExit::PutAsideByUser`), removing it from the ledger (I-46).
    pub fn put_aside(
        &self,
        request_id: &RequestId,
        account: &AccountId,
        storage: &dyn CloudStoragePorts,
    ) -> Result<bool, DomainError> {
        let changed = {
            let mut ledger = self.ledger();
            let mut removed = false;
            if let Some(idx) = ledger.position(request_id) {
                if ledger.document.runs[idx].account != *account {
                    return Err(DomainError::StaleEpoch);
                }
                removed |= ledger.exit_run(request_id, LedgerExit::PutAsideByUser)?;
            }
            if let Some(idx) = ledger.document.due.iter().position(|d| &d.request_id == request_id) {
                if ledger.document.due[idx].account != *account {
                    return Err(DomainError::StaleEpoch);
                }
                removed |= ledger.exit_due_at(idx, LedgerExit::PutAsideByUser).is_some();
            }
            let before = ledger.recent.len();
            ledger.recent.retain(|r| !(&r.request_id == request_id && &r.account == account && r.may_put_aside()));
            let recent_removed = ledger.recent.len() != before;
            if !removed && recent_removed {
                return Ok(true);
            }
            removed
        };
        if changed {
            self.persist_best_effort(storage);
        }
        Ok(changed)
    }

    /// Paid generated images of `account` whose bytes are not saved on disk yet and are due for a
    /// free re-fetch `now` under the single `Tries` schedule (I-46).
    pub fn due_images(&self, account: &AccountId, now: MonotonicInstant) -> Vec<PendingRun> {
        let ledger = self.ledger();
        ledger
            .document
            .runs
            .iter()
            .filter(|run| run.account == *account && run.needs_image_fetch() && !ledger.busy.contains(&run.request_id))
            .filter(|run| ledger.image_tries.get(&run.request_id).is_none_or(|t| t.is_over(now)))
            .cloned()
            .collect()
    }

    /// Clears retry backoff and failure flags on a paid unsaved generated image so the user's
    /// press on Retry fetches it immediately at zero cost (I-46). Returns `false` while a
    /// delivery for `request_id` is already in flight (`busy`).
    pub fn hurry_request(&self, request_id: &RequestId) -> bool {
        let mut ledger = self.ledger();
        if ledger.busy.contains(request_id) {
            return false;
        }
        ledger.image_tries.remove(request_id);
        let Some(idx) = ledger.position(request_id) else { return false };
        let run = &mut ledger.document.runs[idx];
        if run.tool != FirstPartyCloudTool::ImageGenerate
            || !matches!(run.state, PendingState::Answered { .. })
            || run.saved_file.is_some()
        {
            return false;
        }
        run.local_failure = None;
        run.delivery_failed = false;
        true
    }

    /// Claims `request_id` for exclusive delivery, returning `None` if a delivery is already active.
    pub fn try_claim_delivery(&self, request_id: &RequestId) -> Option<DeliveryClaim> {
        self.ledger()
            .busy
            .insert(request_id.clone())
            .then(|| DeliveryClaim { service: self.clone(), request_id: Some(request_id.clone()) })
    }

    /// Opens the destination folder/place first (sending nothing to the cloud if the folder is
    /// missing, the path leaves the project or something else took the place), then fetches, verifies, and writes the bytes of a
    /// paid generated image under an exclusive `busy` [`DeliveryClaim`] held for the whole delivery
    /// (including panic unwinds), recording local retry backoff (`Tries`) or terminal failure on
    /// the ledgered `PendingRun` (I-46).
    #[allow(clippy::too_many_arguments)]
    pub fn deliver_generated_image<P>(
        &self,
        request_id: &RequestId,
        origin_epoch: AccountEpoch,
        body: &[u8],
        retire_when_saved: bool,
        claim: Option<DeliveryClaim>,
        ctx: &CloudContext<'_>,
        open_place: impl FnOnce(&ArtifactRef) -> Result<P, ImageSaveFailure>,
        write_file: impl FnOnce(P, &ArtifactRef, &[u8]) -> Result<(std::path::PathBuf, String), ImageSaveFailure>,
    ) -> Result<SavedImage, CloudCallFailure> {
        let Some(_claim) = claim.or_else(|| self.try_claim_delivery(request_id)) else {
            return Err(CloudCallFailure::unknown(
                "delivery-busy",
                String::from("the image is already being saved"),
                Some(request_id),
            ));
        };
        let record_attempt = |attempt: Attempt| {
            let current = ctx.account.current();
            if attempt == Attempt::Frozen || current.epoch != origin_epoch {
                return;
            }
            let now = ctx.clock.monotonic();
            let persist = {
                let mut ledger = self.ledger();
                let Some(idx) = ledger.position(request_id) else { return };
                if !current.is(&ledger.document.runs[idx].account) {
                    return;
                }
                match attempt {
                    Attempt::Unanswered | Attempt::LocalFailed(_) => {
                        let local = match attempt {
                            Attempt::LocalFailed(f) => Some(f),
                            _ => None,
                        };
                        let run = &mut ledger.document.runs[idx];
                        let changed = run.local_failure != local || run.delivery_failed;
                        run.local_failure = local;
                        run.delivery_failed = false;
                        let next = Tries::next(ledger.image_tries.get(request_id).copied(), now);
                        ledger.image_tries.insert(request_id.clone(), next);
                        changed
                    }
                    Attempt::Failed => {
                        ledger.image_tries.remove(request_id);
                        let run = &mut ledger.document.runs[idx];
                        let changed = !run.delivery_failed || run.local_failure.is_some();
                        run.local_failure = None;
                        run.delivery_failed = true;
                        changed
                    }
                    Attempt::Saved | Attempt::Frozen => false,
                }
            };
            if persist {
                self.persist_best_effort(ctx.storage);
            }
        };
        let Ok(image) = GeneratedImage::decode(body) else {
            record_attempt(Attempt::Failed);
            return Err(CloudCallFailure::unusable_image_answer(request_id));
        };
        if let Err(refusal) = image.artifact.check_size() {
            record_attempt(Attempt::Failed);
            return Err(CloudCallFailure::unsaved_image(
                refusal.code(),
                &refusal.to_string(),
                &image.artifact,
                request_id,
            ));
        }
        if ctx.account.current_epoch() != origin_epoch {
            return Err(CloudCallFailure::unsaved_image_account_changed(&image.artifact, request_id));
        }
        let place = match open_place(&image.artifact) {
            Ok(place) => place,
            Err(save_err) => {
                record_attempt(save_err.local.map_or(Attempt::Failed, Attempt::LocalFailed));
                return Err(CloudCallFailure::unsaved_image(save_err.code, &save_err.why, &image.artifact, request_id));
            }
        };
        let bytes = match self.read_artifact_bytes(&image.artifact, ctx) {
            Ok(bytes) => bytes,
            Err(DomainError::StaleEpoch) => {
                return Err(CloudCallFailure::unsaved_image_account_changed(&image.artifact, request_id));
            }
            Err(DomainError::Refused(CloudFailure::Unauthorized)) => {
                record_attempt(Attempt::Unanswered);
                return Err(CloudCallFailure::unsaved_image(
                    "not-authenticated",
                    &CloudFailure::Unauthorized.to_string(),
                    &image.artifact,
                    request_id,
                ));
            }
            Err(err @ DomainError::Refused(_)) => {
                record_attempt(Attempt::of_error(&err));
                let why = match &err {
                    DomainError::Refused(f) => f.to_string(),
                    _ => err.to_string(),
                };
                return Err(CloudCallFailure::unsaved_image("not-found", &why, &image.artifact, request_id));
            }
            Err(_) => {
                record_attempt(Attempt::Unanswered);
                return Err(CloudCallFailure::unsaved_image(
                    "network",
                    "the cloud did not answer",
                    &image.artifact,
                    request_id,
                ));
            }
        };
        if let Err(refusal) = image.artifact.verify(&bytes) {
            record_attempt(Attempt::Failed);
            return Err(CloudCallFailure::unsaved_image(
                refusal.code(),
                &refusal.to_string(),
                &image.artifact,
                request_id,
            ));
        }
        if ctx.account.current_epoch() != origin_epoch {
            return Err(CloudCallFailure::unsaved_image_account_changed(&image.artifact, request_id));
        }
        match write_file(place, &image.artifact, &bytes) {
            Ok((full_path, rel_path)) => {
                {
                    let mut ledger = self.ledger();
                    ledger.image_tries.remove(request_id);
                    if let Some(idx) = ledger.position(request_id) {
                        let run = &mut ledger.document.runs[idx];
                        run.saved_file = Some(rel_path);
                        run.local_failure = None;
                        run.delivery_failed = false;
                        if retire_when_saved {
                            let mut recent = RunActivity::of(run, RunPhase::Answered);
                            recent.saved_files = run.saved_file.iter().cloned().collect();
                            recent.delivery = Some(Delivery::Saved);
                            if ledger.exit_run(request_id, LedgerExit::DeliveredToUser).unwrap_or(false) {
                                ledger.keep_recent(recent);
                            }
                        }
                    }
                }
                self.persist_best_effort(ctx.storage);
                let document = image.saved_document(&full_path, &bytes);
                Ok(SavedImage { request_id: request_id.clone(), document })
            }
            Err(save_err) => {
                record_attempt(save_err.local.map_or(Attempt::Failed, Attempt::LocalFailed));
                Err(CloudCallFailure::unsaved_image(save_err.code, &save_err.why, &image.artifact, request_id))
            }
        }
    }

    /// Whether the end of `job` was known before the ledger was read: that it ended is no news, although its
    /// files may still come.
    pub fn ended_earlier(&self, job: &CloudJobId) -> bool {
        self.ledger().ended_earlier.contains(job)
    }

    /// Applies a state change from the composition root.
    pub fn apply(&self, command: Command, ctx: &CloudContext<'_>) -> Result<Snapshot, DomainError> {
        match command {
            Command::AccountChanged(epoch) => self.account_changed(epoch),
            Command::JobSettled { job } => {
                self.settle_job(&job, ctx)?;
            }
        }
        Ok(self.snapshot())
    }

    /// Sends one tool call. Billable calls are ledgered first; if the ledger cannot be
    /// written the call is not sent. A video question that is on record already, on its way or
    /// answered, is refused. What the same tool call asked for before is found again, under the key it had; a task
    /// of a form is asked for again only by its request id ([`Self::send_again`]). What is billable is not sent while
    /// nobody is signed in to pay.
    pub fn dispatch(
        &self,
        call: &CloudToolCall,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<DispatchOutcome, DomainError> {
        self.send_new_inner(None, call, planner, false, false, ctx).map(|(o, _)| o)
    }

    /// [`Self::dispatch`] where what was paid for stays on record until [`Self::note_handed_over`] confirms that it
    /// arrived, if it `is_awaited`. For one that `makes_file` the exclusive [`DeliveryClaim`] crosses the answer
    /// without a gap, so nobody starts a second fetch while the caller's own delivery runs (I-46).
    pub(crate) fn dispatch_kept(
        &self,
        call: &CloudToolCall,
        is_awaited: bool,
        makes_file: bool,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<(DispatchOutcome, Option<DeliveryClaim>), DomainError> {
        self.send_new_inner(None, call, planner, is_awaited, makes_file, ctx)
    }

    /// [`Self::dispatch`] for the tool call `caller` that waits for the answer to a video question.
    pub(crate) fn send_new(
        &self,
        caller: Option<Sha256Digest>,
        call: &CloudToolCall,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<DispatchOutcome, DomainError> {
        self.send_new_inner(caller, call, planner, false, false, ctx).map(|(o, _)| o)
    }

    fn send_new_inner(
        &self,
        caller: Option<Sha256Digest>,
        call: &CloudToolCall,
        planner: &CloudRequestPlanner<'_>,
        await_handover: bool,
        keep_delivery_claim: bool,
        ctx: &CloudContext<'_>,
    ) -> Result<(DispatchOutcome, Option<DeliveryClaim>), DomainError> {
        let with_claim = |outcome: DispatchOutcome| {
            let claim = match &outcome {
                DispatchOutcome::Answered { request_id, .. } if keep_delivery_claim => {
                    self.try_claim_delivery(request_id)
                }
                _ => None,
            };
            (outcome, claim)
        };
        let AccountNow { epoch, id: account } = ctx.account.current();
        let question = account.as_ref().and_then(|account| Question::of(account, call));
        let scope = caller.or(call.caller);
        let body_digest = Sha256Digest::hash_bytes(&call.body);
        let (request, claim, flight_guard) = {
            let mut ledger = self.ledger();
            if question.as_ref().is_some_and(|question| question.is_on_record(&ledger.document)) {
                return Err(DomainError::InvalidState);
            }
            if let (Some(acct), Some(s)) = (account.as_ref(), scope)
                && call.tool.is_billable()
                && !matches!(call.tool, FirstPartyCloudTool::Dispatch | FirstPartyCloudTool::VideoUnderstand)
                && let Some(request_id) = ledger.scoped_lost_result(acct, call.tool, s, body_digest)
            {
                drop(ledger);
                self.flush_best_effort(ctx.storage);
                return Ok((DispatchOutcome::ReceivedWithoutResult { request_id }, None));
            }
            if let Some(acct) = account.as_ref()
                && let Some(index) = ledger.find_existing_operation(acct, call, scope, body_digest)
            {
                let request_id = ledger.document.runs[index].request_id.clone();
                if let PendingState::Answered { body } = &ledger.document.runs[index].state {
                    let body = body.clone();
                    let dclaim = (keep_delivery_claim && ledger.busy.insert(request_id.clone()))
                        .then(|| DeliveryClaim { service: self.clone(), request_id: Some(request_id.clone()) });
                    drop(ledger);
                    if !await_handover {
                        self.note_handed_over(&request_id, ctx.storage);
                    } else {
                        self.flush_best_effort(ctx.storage);
                    }
                    return Ok((DispatchOutcome::Answered { request_id, body }, dclaim));
                }
                if let PendingState::Accepted { job, .. } = &ledger.document.runs[index].state {
                    let job = job.clone();
                    drop(ledger);
                    if !await_handover {
                        self.note_handed_over(&request_id, ctx.storage);
                    } else {
                        self.flush_best_effort(ctx.storage);
                    }
                    return Ok((DispatchOutcome::Accepted { request_id, job }, None));
                }
                if let Some(flight) = ledger.inflight.get(&request_id).cloned() {
                    let newly_attached = scope.is_some_and(|s| ledger.document.runs[index].attach_caller(s));
                    let waiter = OperationWaiterGuard::enter(&flight);
                    drop(ledger);
                    if newly_attached {
                        self.persist_best_effort(ctx.storage);
                    }
                    return self
                        .wait_or_takeover_flight(flight, waiter, call, planner, await_handover, epoch, ctx)
                        .map(with_claim);
                }
                let state = ledger.document.runs[index].state.clone();
                drop(ledger);
                if call.tool == FirstPartyCloudTool::Dispatch || state == PendingState::NotReceived {
                    return self
                        .send_again_inner(&request_id, call, planner, false, await_handover, ctx)
                        .map(with_claim);
                }
                return self.reconcile_inner(&request_id, await_handover, ctx).map(with_claim);
            }
            if ctx.transport.is_cancelled() {
                return Ok((DispatchOutcome::CancelledBeforeSend, None));
            }
            let request_id = ledger.mint_free_request_id(ctx.ids)?;
            let request = planner.plan_tool_call(epoch, request_id.clone(), call)?;
            let payer = match account {
                None if call.tool.is_billable() => {
                    return Ok((
                        DispatchOutcome::Refused {
                            request_id,
                            failure: CloudFailure::Unauthorized,
                            prior_unconfirmed: false,
                        },
                        None,
                    ));
                }
                account => account.filter(|_| call.tool.is_billable()),
            };
            ledger.busy.insert(request_id.clone());
            let claim = Claim { service: self, request_id: Some(request_id.clone()) };
            let mut flight_guard = None;
            if let Some(account) = payer {
                let flight = Arc::new(OperationFlight::new(request_id.clone()));
                ledger.inflight.insert(request_id.clone(), Arc::clone(&flight));
                flight_guard = Some(OperationFlightGuard { service: self, flight, finished: false });
                let idempotency_key = IdempotencyKey::for_request(&request_id);
                ledger.document.runs.push(PendingRun {
                    request_id,
                    account,
                    tool: call.tool,
                    idempotency_key,
                    created_at: ctx.clock.now_utc(),
                    body_digest,
                    state: PendingState::PreCommitted,
                    video: call.video,
                    asked_by: call.video.iter().map(|_| VideoAsk::of(caller)).collect(),
                    order: call.order.clone(),
                    stop_wanted: false,
                    caller: scope,
                    extra_callers: Vec::new(),
                    // Attempt 1 is recorded on disk BEFORE leaving the machine.
                    attempts: 1,
                    awaiting_handover: false,
                    request_body: (call.tool == FirstPartyCloudTool::Dispatch).then(|| call.body.clone()),
                    save_to: (call.tool == FirstPartyCloudTool::ImageGenerate).then(|| call.save_to.clone()).flatten(),
                    save_over: call.save_over,
                    saved_file: None,
                    local_failure: None,
                    delivery_failed: false,
                });
            }
            (request, claim, flight_guard)
        };
        if call.tool.is_billable()
            && let Err(error) = self.persist(ctx.storage)
        {
            let mut ledger = self.ledger();
            if let Some(index) = ledger.position(request.request_id()) {
                ledger.document.runs.remove(index);
            }
            drop(ledger);
            drop(claim);
            if let Some(guard) = flight_guard {
                guard.finish(&Err(error.clone()));
            }
            return Err(error);
        }
        let shared_flight = flight_guard.as_ref().map(|guard| Arc::clone(&guard.flight));
        let budget =
            self.send_with_budget(&request, 0, call.tool.is_billable(), false, false, shared_flight.as_deref(), ctx);
        match budget {
            BudgetOutcome::CancelledBeforeFirstSend => {
                let _ = self.exit_run(request.request_id(), LedgerExit::ProvenNeverSent, ctx.storage);
                drop(claim);
                let res = Ok(DispatchOutcome::CancelledBeforeSend);
                if let Some(guard) = flight_guard {
                    guard.finish(&res);
                }
                res.map(|o| (o, None))
            }
            BudgetOutcome::NeverSent(reason) => {
                let request_id = request.request_id().clone();
                self.is_refused(&request_id, reason.refusal());
                let _ = self.exit_run(&request_id, LedgerExit::ProvenNeverSent, ctx.storage);
                drop(claim);
                let raw = Ok(reason.into_outcome(request_id.clone(), false));
                if let Some(guard) = flight_guard {
                    guard.finish(&raw);
                }
                raw.map(|outcome| (heard(outcome, &request_id, request.epoch(), ctx), None))
            }
            BudgetOutcome::PreSendStorage(error) => {
                let _ = self.exit_run(request.request_id(), LedgerExit::ProvenNeverSent, ctx.storage);
                drop(claim);
                if let Some(guard) = flight_guard {
                    guard.finish(&Err(error.clone()));
                }
                Err(error)
            }
            BudgetOutcome::LeaderHandoff { cause } => {
                let request_id = request.request_id().clone();
                let _ = self.set_state(&request_id, PendingState::Unconfirmed { cause }, ctx.storage);
                drop(claim);
                if let Some(guard) = flight_guard {
                    guard.handoff();
                }
                Ok((
                    heard(
                        DispatchOutcome::Unconfirmed { request_id: request_id.clone(), cause },
                        &request_id,
                        request.epoch(),
                        ctx,
                    ),
                    None,
                ))
            }
            BudgetOutcome::Attempted(answer) => {
                let settled = self.settle_answer_raw(&request, answer, shared_flight.as_deref(), await_handover, ctx);
                if !call.tool.is_billable() {
                    self.flush_best_effort(ctx.storage);
                }
                let final_out = settled
                    .as_ref()
                    .map(|outcome| heard(outcome.clone(), request.request_id(), request.epoch(), ctx))
                    .map_err(Clone::clone)
                    .and_then(|outcome| match &outcome {
                        DispatchOutcome::Answered { body, .. } if is_about_another(call, body) => {
                            Err(DomainError::ContractIncompatible)
                        }
                        _ => Ok(outcome),
                    });
                let dclaim = if keep_delivery_claim && matches!(final_out, Ok(DispatchOutcome::Answered { .. })) {
                    Some(claim.into_delivery_claim())
                } else {
                    drop(claim);
                    None
                };
                if let Some(guard) = flight_guard {
                    guard.finish(&settled);
                }
                final_out.map(|o| (o, dclaim))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn wait_or_takeover_flight(
        &self,
        flight: Arc<OperationFlight>,
        waiter: OperationWaiterGuard,
        call: &CloudToolCall,
        planner: &CloudRequestPlanner<'_>,
        await_handover: bool,
        epoch: AccountEpoch,
        ctx: &CloudContext<'_>,
    ) -> Result<DispatchOutcome, DomainError> {
        let flight_state = {
            let mut guard = held(&flight.state);
            loop {
                if let Some(done) = guard.as_ref() {
                    break done.clone();
                }
                if ctx.account.current_epoch() != epoch {
                    drop(guard);
                    drop(waiter);
                    return Ok(DispatchOutcome::DiscardedStaleEpoch { request_id: flight.request_id.clone() });
                }
                if ctx.transport.is_cancelled() {
                    drop(guard);
                    drop(waiter);
                    return Ok(DispatchOutcome::Unconfirmed {
                        request_id: flight.request_id.clone(),
                        cause: AmbiguousCause::Transport,
                    });
                }
                let (next, _) =
                    flight.done.wait_timeout(guard, Duration::from_millis(10)).unwrap_or_else(PoisonError::into_inner);
                guard = next;
            }
        };
        drop(waiter);
        match flight_state {
            FlightState::Settled(res) => {
                let mapped = res.map(|outcome| heard(outcome, &flight.request_id, epoch, ctx));
                if !await_handover && let Ok(DispatchOutcome::Answered { ref request_id, .. }) = mapped {
                    self.note_handed_over(request_id, ctx.storage);
                }
                mapped
            }
            FlightState::Handoff => {
                // Pause briefly before continuing the same operation's remaining budget so we honor backoff.
                if !ctx.transport.wait(epoch, Duration::from_millis(DISPATCH_RETRY_PAUSE_MS))
                    || ctx.account.current_epoch() != epoch
                    || ctx.transport.is_cancelled()
                {
                    return Ok(heard(
                        DispatchOutcome::Unconfirmed {
                            request_id: flight.request_id.clone(),
                            cause: AmbiguousCause::Transport,
                        },
                        &flight.request_id,
                        epoch,
                        ctx,
                    ));
                }
                self.resume_after_handoff(&flight.request_id, call, planner, await_handover, epoch, ctx)
            }
        }
    }

    fn resume_after_handoff(
        &self,
        request_id: &RequestId,
        call: &CloudToolCall,
        planner: &CloudRequestPlanner<'_>,
        await_handover: bool,
        epoch: AccountEpoch,
        ctx: &CloudContext<'_>,
    ) -> Result<DispatchOutcome, DomainError> {
        {
            let ledger = self.ledger();
            if let Some(next_flight) = ledger.inflight.get(request_id).cloned() {
                let waiter = OperationWaiterGuard::enter(&next_flight);
                drop(ledger);
                return self.wait_or_takeover_flight(next_flight, waiter, call, planner, await_handover, epoch, ctx);
            }
            if let Some(idx) = ledger.position(request_id) {
                match &ledger.document.runs[idx].state {
                    PendingState::Accepted { job, .. } => {
                        let job = job.clone();
                        drop(ledger);
                        if !await_handover {
                            self.note_handed_over(request_id, ctx.storage);
                        }
                        return Ok(heard(
                            DispatchOutcome::Accepted { request_id: request_id.clone(), job },
                            request_id,
                            epoch,
                            ctx,
                        ));
                    }
                    PendingState::Answered { body } => {
                        let body = body.clone();
                        drop(ledger);
                        if !await_handover {
                            self.note_handed_over(request_id, ctx.storage);
                        }
                        return Ok(heard(
                            DispatchOutcome::Answered { request_id: request_id.clone(), body },
                            request_id,
                            epoch,
                            ctx,
                        ));
                    }
                    _ => {}
                }
            }
        }
        self.send_again_inner(request_id, call, planner, true, await_handover, ctx)
    }

    /// Looks up a kept run read-only. Never sends the request. Where the cloud answers no such lookup
    /// or the caller cancelled, the run stays as it is.
    pub fn reconcile(&self, request_id: &RequestId, ctx: &CloudContext<'_>) -> Result<DispatchOutcome, DomainError> {
        self.reconcile_inner(request_id, false, ctx)
    }

    fn reconcile_inner(
        &self,
        request_id: &RequestId,
        await_handover: bool,
        ctx: &CloudContext<'_>,
    ) -> Result<DispatchOutcome, DomainError> {
        let _claim = self.claim(request_id)?;
        let (epoch, run) = self.current_run(request_id, ctx)?;
        if let PendingState::Answered { body } = run.state {
            if !await_handover {
                let _ = self.exit_run(request_id, LedgerExit::DeliveredToUser, ctx.storage);
            }
            return Ok(DispatchOutcome::Answered { request_id: request_id.clone(), body });
        }
        if !run.state.is_unheard() {
            return Err(DomainError::InvalidState);
        }
        if !ctx.transport.looks_up_requests() || ctx.transport.is_cancelled() {
            let request_id = request_id.clone();
            return Ok(match run.state {
                PendingState::NotReceived => DispatchOutcome::NotReceived { request_id },
                PendingState::Unconfirmed { cause } => DispatchOutcome::Unconfirmed { request_id, cause },
                _ => DispatchOutcome::Unconfirmed { request_id, cause: AmbiguousCause::Transport },
            });
        }
        let finding = ctx.transport.reconcile_by_request_id(epoch, request_id);
        self.apply_finding(request_id, epoch, finding, ctx)
    }

    /// Resends, on the user's request, a call the cloud confirmed it never received, or a task it said nothing
    /// about. The call keeps its request id and idempotency key; its body must be the one first sent.
    pub fn send_again(
        &self,
        request_id: &RequestId,
        call: &CloudToolCall,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<DispatchOutcome, DomainError> {
        self.send_again_inner(request_id, call, planner, false, false, ctx)
    }

    /// Resends an unheard task directly from its persisted request body and order under the
    /// exact same `request_id` and `idempotency_key`, also across a restart (I-46).
    pub fn resend_persisted(
        &self,
        request_id: &RequestId,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<DispatchOutcome, DomainError> {
        let (_, run) = self.current_run(request_id, ctx)?;
        let body = run.request_body.ok_or(DomainError::InvalidCall)?;
        let has_files = envelope::has_files(&body);
        let call = CloudToolCall { order: run.order, has_files, ..CloudToolCall::new(run.tool, body) };
        self.send_again_inner(request_id, &call, planner, false, false, ctx)
    }

    fn send_again_inner(
        &self,
        request_id: &RequestId,
        call: &CloudToolCall,
        planner: &CloudRequestPlanner<'_>,
        is_handoff: bool,
        await_handover: bool,
        ctx: &CloudContext<'_>,
    ) -> Result<DispatchOutcome, DomainError> {
        let claim = self.claim(request_id)?;
        let (epoch, run) = self.current_run(request_id, ctx)?;
        let is_unknown = run.state != PendingState::NotReceived;
        if !run.state.is_unheard() || (is_unknown && run.tool != FirstPartyCloudTool::Dispatch) {
            return Err(DomainError::InvalidState);
        }
        if run.tool != call.tool || run.body_digest != Sha256Digest::hash_bytes(&call.body) {
            return Err(DomainError::InvalidCall);
        }
        let prior_attempts = run.attempts;
        if is_handoff && prior_attempts >= DISPATCH_MAX_ATTEMPTS {
            return Ok(heard(
                DispatchOutcome::Unconfirmed { request_id: request_id.clone(), cause: AmbiguousCause::Transport },
                request_id,
                epoch,
                ctx,
            ));
        }
        if ctx.transport.is_cancelled() {
            if is_unknown {
                return Ok(heard(
                    DispatchOutcome::Unconfirmed { request_id: request_id.clone(), cause: AmbiguousCause::Transport },
                    request_id,
                    epoch,
                    ctx,
                ));
            }
            return Ok(DispatchOutcome::CancelledBeforeSend);
        }
        let request = planner.plan_tool_call(epoch, request_id.clone(), call)?;
        let flight = Arc::new(OperationFlight::new(request_id.clone()));
        self.ledger().inflight.insert(request_id.clone(), Arc::clone(&flight));
        let flight_guard = OperationFlightGuard { service: self, flight, finished: false };
        let saved_state = run.state.clone();
        {
            let mut ledger = self.ledger();
            if let Some(index) = ledger.position(request_id) {
                ledger.document.runs[index].state = PendingState::PreCommitted;
                ledger.document.runs[index].attempts = prior_attempts.saturating_add(1);
                // Where its files go was decided as it was asked for first, unless nobody did.
                let order = &mut ledger.document.runs[index].order;
                *order = order.take().or_else(|| call.order.clone());
            }
        }
        if let Err(error) = self.persist(ctx.storage) {
            let cause = match &saved_state {
                PendingState::Unconfirmed { cause } => *cause,
                _ => AmbiguousCause::Transport,
            };
            {
                let mut ledger = self.ledger();
                if let Some(index) = ledger.position(request_id) {
                    ledger.document.runs[index].state = saved_state;
                    ledger.document.runs[index].attempts = prior_attempts;
                }
            }
            drop(claim);
            let res = if is_unknown {
                Ok(DispatchOutcome::Unconfirmed { request_id: request_id.clone(), cause })
            } else {
                Err(error)
            };
            flight_guard.finish(&res);
            return res.map(|o| heard(o, request_id, epoch, ctx));
        }
        let shared_flight = Arc::clone(&flight_guard.flight);
        let budget = self.send_with_budget(
            &request,
            prior_attempts,
            true,
            is_unknown && !is_handoff,
            is_handoff,
            Some(&shared_flight),
            ctx,
        );
        match budget {
            BudgetOutcome::CancelledBeforeFirstSend => {
                let cause = match &saved_state {
                    PendingState::Unconfirmed { cause } => *cause,
                    _ => AmbiguousCause::Transport,
                };
                self.restore_run_best_effort(request_id, saved_state, prior_attempts, ctx.storage);
                drop(claim);
                let res = if is_unknown {
                    Ok(DispatchOutcome::Unconfirmed { request_id: request_id.clone(), cause })
                } else {
                    Ok(DispatchOutcome::CancelledBeforeSend)
                };
                flight_guard.finish(&res);
                res.map(|o| heard(o, request_id, epoch, ctx))
            }
            BudgetOutcome::NeverSent(reason) => {
                let cause = match &saved_state {
                    PendingState::Unconfirmed { cause } => *cause,
                    _ => AmbiguousCause::Transport,
                };
                if is_unknown {
                    self.restore_run_best_effort(request_id, saved_state, prior_attempts, ctx.storage);
                    drop(claim);
                    let res = Ok(match reason {
                        NeverSentReason::Refused(failure) => DispatchOutcome::Refused {
                            request_id: request_id.clone(),
                            failure,
                            prior_unconfirmed: true,
                        },
                        NeverSentReason::Unreachable => {
                            DispatchOutcome::Unconfirmed { request_id: request_id.clone(), cause }
                        }
                    });
                    flight_guard.finish(&res);
                    res.map(|o| heard(o, request_id, epoch, ctx))
                } else {
                    self.is_refused(request_id, reason.refusal());
                    let _ = self.exit_run(request_id, LedgerExit::ProvenNeverSent, ctx.storage);
                    drop(claim);
                    let res = Ok(reason.into_outcome(request_id.clone(), false));
                    flight_guard.finish(&res);
                    res.map(|o| heard(o, request_id, epoch, ctx))
                }
            }
            BudgetOutcome::PreSendStorage(error) => {
                let cause = match &saved_state {
                    PendingState::Unconfirmed { cause } => *cause,
                    _ => AmbiguousCause::Transport,
                };
                self.restore_run_best_effort(request_id, saved_state, prior_attempts, ctx.storage);
                drop(claim);
                let res = if is_unknown {
                    Ok(DispatchOutcome::Unconfirmed { request_id: request_id.clone(), cause })
                } else {
                    Err(error)
                };
                flight_guard.finish(&res);
                res.map(|o| heard(o, request_id, epoch, ctx))
            }
            BudgetOutcome::LeaderHandoff { cause } => {
                let _ = self.set_state(request_id, PendingState::Unconfirmed { cause }, ctx.storage);
                drop(claim);
                flight_guard.handoff();
                Ok(heard(
                    DispatchOutcome::Unconfirmed { request_id: request_id.clone(), cause },
                    request_id,
                    epoch,
                    ctx,
                ))
            }
            BudgetOutcome::Attempted(answer) => {
                let settled = if let Err(MutationFailure::Definite { error }) = &answer
                    && is_unknown
                {
                    let kept_state = match saved_state {
                        PendingState::Unconfirmed { cause } => PendingState::Unconfirmed { cause },
                        _ => PendingState::Unconfirmed { cause: AmbiguousCause::Transport },
                    };
                    self.set_state(request_id, kept_state, ctx.storage)?;
                    Ok(DispatchOutcome::Refused {
                        request_id: request_id.clone(),
                        failure: error.clone(),
                        prior_unconfirmed: true,
                    })
                } else {
                    self.settle_answer_raw(&request, answer, Some(&shared_flight), await_handover, ctx)
                };
                drop(claim);
                flight_guard.finish(&settled);
                settled.map(|outcome| heard(outcome, request_id, epoch, ctx))
            }
        }
    }

    /// Sends one non-dispatch request and reports raw transport facts (`Retry-After` and whether
    /// the request never left this machine); on a definite 401 (zero server effect), asks for
    /// credential renewal once and, only if renewed for the same epoch, resends the exact same
    /// request once. Never retries on ambiguous outcomes.
    pub(crate) fn send_once_or_renew_observed(
        &self,
        request: &DirectCloudHttpRequest,
        ctx: &CloudContext<'_>,
    ) -> SendObservation {
        let obs = ctx.transport.send_observed(request);
        if obs.answer == Err(MutationFailure::definite(CloudFailure::Unauthorized))
            && ctx.account.current_epoch() == request.epoch()
            && ctx.transport.renew(request.epoch(), RenewTarget::Route(request.route()))
            && ctx.account.current_epoch() == request.epoch()
        {
            return ctx.transport.send_observed(request);
        }
        obs
    }

    /// Sends one non-dispatch request; on a definite 401 (zero server effect), asks for credential
    /// renewal once and, only if renewed for the same epoch, resends the exact same request once.
    /// Never retries on ambiguous outcomes.
    pub(crate) fn send_once_or_renew(
        &self,
        request: &DirectCloudHttpRequest,
        ctx: &CloudContext<'_>,
    ) -> (Result<CloudAnswer, MutationFailure<CloudFailure>>, Option<u64>) {
        let obs = self.send_once_or_renew_observed(request, ctx);
        (obs.answer, obs.retry_after_s)
    }

    /// Reads the raw bytes of `artifact` for the current account (free read). On a definite 401,
    /// renews once while the epoch is still current. Freezes with [`DomainError::StaleEpoch`] if
    /// the account changed while the download was in flight.
    pub fn read_artifact_bytes(&self, artifact: &ArtifactRef, ctx: &CloudContext<'_>) -> Result<Vec<u8>, DomainError> {
        let epoch = ctx.account.current_epoch();
        let mut read = ctx.transport.read_artifact(epoch, artifact);
        if read == Err(MutationFailure::definite(CloudFailure::Unauthorized))
            && ctx.account.current_epoch() == epoch
            && ctx.transport.renew(epoch, RenewTarget::Artifact)
            && ctx.account.current_epoch() == epoch
        {
            read = ctx.transport.read_artifact(epoch, artifact);
        }
        if ctx.account.current_epoch() != epoch {
            return Err(DomainError::StaleEpoch);
        }
        match read {
            Ok(bytes) => Ok(bytes),
            Err(MutationFailure::Definite { error }) => Err(DomainError::Refused(error)),
            Err(MutationFailure::Ambiguous { .. }) => Err(DomainError::Unreachable),
        }
    }

    /// Reads `artifact` and verifies its size and digest against the cloud's descriptor.
    pub fn read_verified_artifact(
        &self,
        artifact: &ArtifactRef,
        ctx: &CloudContext<'_>,
    ) -> Result<Vec<u8>, DomainError> {
        let bad = |_| DomainError::ContractIncompatible;
        artifact.check_size().map_err(bad)?;
        let bytes = self.read_artifact_bytes(artifact, ctx)?;
        artifact.verify(&bytes).map_err(bad)?;
        Ok(bytes)
    }

    /// Queries every job in `jobs`, continuing past individual failures and reporting the first error.
    pub fn query_many(
        &self,
        jobs: &[CloudJobId],
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> (Result<(), DomainError>, Vec<JobStatus>) {
        let (mut followed, mut heard) = (Ok(()), Vec::new());
        for job in jobs {
            match self.query(job, planner, ctx) {
                Ok(status) => heard.push(status),
                Err(error) => followed = followed.and(Err(error)),
            }
        }
        (followed, heard)
    }

    /// Reconciles read-only every unknown run of `account` and polls every active job of `account`.
    pub fn follow_account_runs(
        &self,
        account: &AccountId,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> (Result<(), DomainError>, Vec<JobStatus>) {
        let mut looked_up = Ok(());
        for request in self.unknown(account) {
            looked_up = looked_up.and(self.reconcile(&request, ctx).map(|_| ()));
        }
        let ids: Vec<CloudJobId> = self.pollable(account).iter().filter_map(PendingRun::job).cloned().collect();
        let (followed, heard) = self.query_many(&ids, planner, ctx);
        (looked_up.and(followed), heard)
    }

    /// Sends a tool request under ONE budget owned by `codepuppy-cloud` (I-46):
    /// - Only `JobDispatch` without request-id lookup may repeat an ambiguous send under the same
    ///   key, within ONE budget of [`DISPATCH_MAX_ATTEMPTS`] total HTTP sends (including any 401
    ///   renewal). After the budget is exhausted, an explicit user re-entry sends at most ONE
    ///   single same-key attempt.
    /// - Renewal never permits exceeding the budget and never sends across an account switch.
    /// - Every other route sends once (plus at most one definite-401 renewed resend while the same
    ///   epoch is active; zero retries on ambiguous outcomes).
    #[allow(clippy::too_many_arguments)]
    fn send_with_budget(
        &self,
        request: &DirectCloudHttpRequest,
        prior_attempts: u32,
        is_billable: bool,
        is_unknown_reentry: bool,
        is_handoff: bool,
        shared_flight: Option<&OperationFlight>,
        ctx: &CloudContext<'_>,
    ) -> BudgetOutcome {
        let has_waiters = || shared_flight.is_some_and(OperationFlight::has_waiters);
        let abandoned = || ctx.transport.is_cancelled() && !has_waiters();
        let request_id = request.request_id();
        let ambig_transport = || MutationFailure::Ambiguous {
            correlation_id: request_id.as_str().to_owned(),
            cause: AmbiguousCause::Transport,
        };
        // Check stop right before the very first send of this call (even if cancel arrived while pre-commit wrote!).
        if ctx.transport.is_cancelled() {
            if has_waiters() && prior_attempts > 0 {
                return BudgetOutcome::LeaderHandoff { cause: AmbiguousCause::Transport };
            }
            if !has_waiters() {
                if prior_attempts == 0 {
                    return BudgetOutcome::CancelledBeforeFirstSend;
                }
                return BudgetOutcome::Attempted(Err(ambig_transport()));
            }
        }
        let is_known_by_key = request.route() == CloudRoute::JobDispatch && !ctx.transport.looks_up_requests();
        if !is_known_by_key {
            let send = || {
                let said = ctx.transport.send_observed(request);
                self.note_wait(request, said.retry_after_s, ctx);
                said
            };
            let obs = send();
            let mut paid = prior_attempts;
            if obs.never_sent {
                if is_billable {
                    self.set_attempts(request_id, prior_attempts);
                }
            } else {
                paid = prior_attempts.saturating_add(1);
            }
            if obs.answer == Err(MutationFailure::definite(CloudFailure::Unauthorized))
                && !is_unknown_reentry
                && !abandoned()
                && ctx.account.current_epoch() == request.epoch()
                && ctx.transport.renew(request.epoch(), RenewTarget::Route(request.route()))
                && !abandoned()
                && ctx.account.current_epoch() == request.epoch()
            {
                if is_billable
                    && let Err(error) =
                        self.persist_attempts_before_send(request_id, paid.saturating_add(1), paid, ctx.storage)
                {
                    if prior_attempts == 0 && obs.never_sent {
                        return BudgetOutcome::PreSendStorage(error);
                    }
                    return BudgetOutcome::Attempted(obs.answer);
                }
                let obs2 = send();
                if obs2.never_sent {
                    if is_billable {
                        self.set_attempts(request_id, prior_attempts);
                    }
                    return match obs2.answer {
                        Ok(ok) => BudgetOutcome::Attempted(Ok(ok)),
                        Err(MutationFailure::Definite { error }) => {
                            BudgetOutcome::NeverSent(NeverSentReason::Refused(error))
                        }
                        Err(MutationFailure::Ambiguous { .. }) => {
                            BudgetOutcome::NeverSent(NeverSentReason::Unreachable)
                        }
                    };
                }
                return BudgetOutcome::Attempted(obs2.answer);
            }
            if obs.never_sent {
                return match obs.answer {
                    Ok(ok) => BudgetOutcome::Attempted(Ok(ok)),
                    Err(MutationFailure::Definite { error }) => {
                        BudgetOutcome::NeverSent(NeverSentReason::Refused(error))
                    }
                    Err(MutationFailure::Ambiguous { .. }) => BudgetOutcome::NeverSent(NeverSentReason::Unreachable),
                };
            }
            return BudgetOutcome::Attempted(obs.answer);
        }
        let local_limit = if is_handoff {
            DISPATCH_MAX_ATTEMPTS.saturating_sub(prior_attempts)
        } else if prior_attempts >= DISPATCH_MAX_ATTEMPTS {
            1
        } else {
            DISPATCH_MAX_ATTEMPTS - prior_attempts
        };
        if local_limit == 0 {
            return BudgetOutcome::Attempted(Err(ambig_transport()));
        }
        let mut local_tries: u32 = 0;
        let mut paid_attempts = prior_attempts;
        let mut sent_uncertain_here = false;
        let mut renewed_once = false;
        let mut pause_step: u32 = 0;
        let mut last_ambiguous: Option<MutationFailure<CloudFailure>> = None;
        loop {
            local_tries = local_tries.saturating_add(1);
            let any_uncertain_wire_send = prior_attempts > 0 || sent_uncertain_here;
            if local_tries > 1 {
                if abandoned() {
                    if !sent_uncertain_here {
                        return BudgetOutcome::CancelledBeforeFirstSend;
                    }
                    return BudgetOutcome::Attempted(Err(last_ambiguous.unwrap_or_else(ambig_transport)));
                }
                if ctx.transport.is_cancelled() && has_waiters() && any_uncertain_wire_send {
                    let cause = match &last_ambiguous {
                        Some(MutationFailure::Ambiguous { cause, .. }) => *cause,
                        _ => AmbiguousCause::Transport,
                    };
                    return BudgetOutcome::LeaderHandoff { cause };
                }
                if is_billable
                    && let Err(error) = self.persist_attempts_before_send(
                        request_id,
                        paid_attempts.saturating_add(1),
                        paid_attempts,
                        ctx.storage,
                    )
                {
                    if !sent_uncertain_here {
                        return BudgetOutcome::PreSendStorage(error);
                    }
                    return BudgetOutcome::Attempted(Err(last_ambiguous.unwrap_or_else(ambig_transport)));
                }
            }
            let obs = ctx.transport.send_observed(request);
            if obs.never_sent {
                if is_billable {
                    self.set_attempts(request_id, paid_attempts);
                }
            } else {
                paid_attempts = paid_attempts.saturating_add(1);
                if !matches!(obs.answer, Err(MutationFailure::Definite { .. })) {
                    sent_uncertain_here = true;
                }
            }
            match obs.answer {
                Ok(ok) => return BudgetOutcome::Attempted(Ok(ok)),
                Err(MutationFailure::Definite { error: CloudFailure::Unauthorized }) => {
                    if !renewed_once
                        && local_tries < local_limit
                        && !abandoned()
                        && ctx.account.current_epoch() == request.epoch()
                        && ctx.transport.renew(request.epoch(), RenewTarget::Route(request.route()))
                        && !abandoned()
                        && ctx.account.current_epoch() == request.epoch()
                    {
                        renewed_once = true;
                        continue;
                    }
                    if let Some(ambiguous) = last_ambiguous {
                        return BudgetOutcome::Attempted(Err(ambiguous));
                    }
                    if obs.never_sent {
                        return BudgetOutcome::NeverSent(NeverSentReason::Refused(CloudFailure::Unauthorized));
                    }
                    return BudgetOutcome::Attempted(Err(MutationFailure::definite(CloudFailure::Unauthorized)));
                }
                Err(MutationFailure::Definite { error }) => {
                    if let Some(ambiguous) = last_ambiguous {
                        return BudgetOutcome::Attempted(Err(ambiguous));
                    }
                    if obs.never_sent {
                        return BudgetOutcome::NeverSent(NeverSentReason::Refused(error));
                    }
                    return BudgetOutcome::Attempted(Err(MutationFailure::Definite { error }));
                }
                Err(failure @ MutationFailure::Ambiguous { cause, .. }) => {
                    if !obs.never_sent {
                        last_ambiguous = Some(failure);
                    }
                    let finish_ambig = |svc: &Self, ambig: Option<MutationFailure<CloudFailure>>| {
                        if !sent_uncertain_here {
                            if is_billable {
                                svc.set_attempts(request_id, prior_attempts);
                            }
                            BudgetOutcome::NeverSent(NeverSentReason::Unreachable)
                        } else {
                            BudgetOutcome::Attempted(Err(ambig.unwrap_or_else(ambig_transport)))
                        }
                    };
                    if local_tries >= local_limit || abandoned() || ctx.account.current_epoch() != request.epoch() {
                        return finish_ambig(self, last_ambiguous);
                    }
                    if ctx.transport.is_cancelled() && has_waiters() {
                        return BudgetOutcome::LeaderHandoff { cause };
                    }
                    pause_step = pause_step.saturating_add(1);
                    let pause = Duration::from_millis(DISPATCH_RETRY_PAUSE_MS.saturating_mul(u64::from(pause_step)));
                    if !ctx.transport.wait(request.epoch(), pause) {
                        if ctx.account.current_epoch() == request.epoch()
                            && ctx.transport.is_cancelled()
                            && has_waiters()
                        {
                            return BudgetOutcome::LeaderHandoff { cause };
                        }
                        return finish_ambig(self, last_ambiguous);
                    }
                    if abandoned() || ctx.account.current_epoch() != request.epoch() {
                        return finish_ambig(self, last_ambiguous);
                    }
                    if ctx.transport.is_cancelled() && has_waiters() {
                        return BudgetOutcome::LeaderHandoff { cause };
                    }
                }
            }
        }
    }

    /// The cloud answered a question about a job, and wants to hear nothing more about it for so many seconds.
    fn note_wait(&self, request: &DirectCloudHttpRequest, seconds: Option<u64>, ctx: &CloudContext<'_>) {
        let Some(job) = request.job() else { return };
        let mut ledger = self.ledger();
        ledger.waits.remove(job);
        if let Some(seconds) = seconds {
            let until = ctx.clock.monotonic().nanos().saturating_add(seconds.saturating_mul(1_000_000_000));
            ledger.waits.insert(job.clone(), MonotonicInstant::from_nanos(until));
        }
    }

    /// Until when the cloud wants to hear nothing about `job`, as far as it said so.
    pub(crate) fn waits_until(&self, job: &CloudJobId) -> Option<MonotonicInstant> {
        self.ledger().waits.get(job).copied()
    }

    fn persist_attempts_before_send(
        &self,
        request_id: &RequestId,
        next_attempts: u32,
        rollback_attempts: u32,
        storage: &dyn CloudStoragePorts,
    ) -> Result<(), DomainError> {
        self.set_attempts(request_id, next_attempts);
        if let Err(error) = self.persist(storage) {
            self.set_attempts(request_id, rollback_attempts);
            return Err(error);
        }
        Ok(())
    }

    fn restore_run_best_effort(
        &self,
        request_id: &RequestId,
        state: PendingState,
        attempts: u32,
        storage: &dyn CloudStoragePorts,
    ) {
        {
            let mut ledger = self.ledger();
            if let Some(index) = ledger.position(request_id) {
                ledger.document.runs[index].state = state;
                ledger.document.runs[index].attempts = attempts;
            }
        }
        self.persist_best_effort(storage);
    }

    fn set_attempts(&self, request_id: &RequestId, attempts: u32) {
        let mut ledger = self.ledger();
        if let Some(index) = ledger.position(request_id) {
            ledger.document.runs[index].attempts = attempts;
        }
    }

    /// Startup pass: looks up, read-only, every run of the current account whose outcome is unknown.
    /// Nothing is resent, and those of other accounts wait for theirs.
    pub fn recover_on_startup(&self, ctx: &CloudContext<'_>) -> RecoveryReport {
        let AccountNow { epoch, id: account } = ctx.account.current();
        let mut report = RecoveryReport::default();
        let account = account.filter(|_| ctx.transport.looks_up_requests());
        let unknown = account.map(|account| self.unknown(&account)).unwrap_or_default();
        for request_id in unknown {
            // One a caller works on right now is settled by that caller.
            let Ok(_claim) = self.claim(&request_id) else { continue };
            let finding = ctx.transport.reconcile_by_request_id(epoch, &request_id);
            match self.apply_finding(&request_id, epoch, finding, ctx) {
                Ok(outcome) => report.reconciled.push(outcome),
                Err(conflict) => report.conflicts.push(conflict),
            }
        }
        report
    }

    /// Runs of `account` whose outcome is unknown.
    pub fn unknown(&self, account: &AccountId) -> Vec<RequestId> {
        self.ledger()
            .document
            .runs
            .iter()
            .filter(|run| run.account == *account)
            .filter(|run| matches!(run.state, PendingState::PreCommitted | PendingState::Unconfirmed { .. }))
            .map(|run| run.request_id.clone())
            .collect()
    }

    /// Accepted runs of `account` the cloud still knows, the only ones that may be polled.
    pub fn pollable(&self, account: &AccountId) -> Vec<PendingRun> {
        self.ledger()
            .document
            .runs
            .iter()
            .filter(|run| run.account == *account && run.job().is_some() && !run.is_lost())
            .cloned()
            .collect()
    }

    /// Jobs of `account` that are to end, where the cloud has not said yet that it stops them.
    pub fn unwanted(&self, account: &AccountId) -> Vec<CloudJobId> {
        let ledger = self.ledger();
        let is_untold = |job: &&CloudJobId| ledger.phases.get(*job) != Some(&JobPhase::Cancelling);
        let of_account = ledger.document.runs.iter().filter(|run| run.account == *account);
        of_account
            .filter(|run| ledger.is_stopping(run))
            .filter_map(PendingRun::job)
            .filter(is_untold)
            .cloned()
            .collect()
    }

    /// `account` wants `job` to end. That counts from now on, whatever the cloud says about it next: what it made is
    /// kept, and nobody goes on with that. Until the cloud has said what became of it, [`Self::unwanted`] has it. It is
    /// written with [`Self::flush`], which the cloud is not told before ([`Self::stop`]), and after a restart it is known
    /// from there. Of one that is not on record there is nothing to put down.
    pub fn want_stop(&self, job: &CloudJobId, account: &AccountId) -> Result<(), DomainError> {
        self.want_no_more(job, |_| true, account)
    }

    /// [`Self::want_stop`] of the application alone, which asked for itself. A tool call that asked the same goes on
    /// waiting, and the job with it.
    pub fn leave(&self, job: &CloudJobId, account: &AccountId) -> Result<(), DomainError> {
        self.want_no_more(job, |ask| ask.caller.is_none(), account)
    }

    fn want_no_more(
        &self,
        job: &CloudJobId,
        leaves: impl Fn(&VideoAsk) -> bool,
        account: &AccountId,
    ) -> Result<(), DomainError> {
        let mut ledger = self.ledger();
        let Some(run) = ledger.document.runs.iter_mut().find(|run| run.job() == Some(job)) else {
            ledger.comes_back_no_more(job, account);
            return Ok(());
        };
        if run.account != *account {
            return Err(DomainError::StaleEpoch);
        }
        let before = run.clone();
        run.stop_wanted = run.asked_by.is_empty();
        run.asked_by.iter_mut().filter(|ask| leaves(ask)).for_each(|ask| ask.gave_up = true);
        let is_news = *run != before;
        ledger.unsaved |= is_news;
        ledger.kept_on.remove(job);
        Ok(())
    }

    /// Takes in what the cloud answered about a job (`CloudJobStatusV1`). A job that still runs
    /// shows its new phase. One that ended leaves the ledger; a finished video job's transcript is
    /// kept first, and an answer that does not decode leaves the run as it was. A job the ledger
    /// does not hold changes nothing, except that a video question that ended before gets its answer
    /// back. One of another account is refused.
    pub fn record_status(&self, answer: &[u8], ctx: &CloudContext<'_>) -> Result<JobStatus, DomainError> {
        let status = JobStatus::decode(answer)?;
        let Some(run) = self.runs().into_iter().find(|run| run.job() == Some(&status.job)) else {
            self.record_ended(&status, ctx)?;
            return Ok(status);
        };
        if !ctx.account.current().is(&run.account) {
            return Err(DomainError::StaleEpoch);
        }
        // Shown until the run leaves the ledger, so a finished job whose result cannot be read yet
        // still says that it finished.
        {
            let mut ledger = self.ledger();
            ledger.phases.insert(status.job.clone(), status.phase);
            // The cloud has it after all.
            let of_job = ledger.document.runs.iter_mut().filter(|run| run.job() == Some(&status.job));
            of_job.for_each(|run| run.delivery_failed = false);
        }
        if !status.phase.is_terminal() {
            return Ok(status);
        }
        let transcript = match (status.phase, run.video) {
            (JobPhase::Completed, Some(source)) => {
                let result = status.result.as_deref().ok_or(DomainError::ContractIncompatible)?;
                Some((source, decode_video_result(result, source.range)?))
            }
            _ => None,
        };
        let failed = run.video.is_some() && status.phase != JobPhase::Completed;
        let failure = failed.then(|| failure_code(status.phase, status.result.as_deref()));
        self.settle(&status.job, Some(&status), failure, ctx)?;
        if let Some((source, transcript)) = transcript {
            self.video().keep(&run.account, source, run.body_digest, transcript);
        }
        if run.order.is_none() {
            let ended = RunActivity {
                kind: status.kind.clone(),
                failure: status.failure.clone(),
                ended_at: Some(ctx.clock.now_utc()),
                ..RunActivity::of(&run, RunPhase::Job(status.phase))
            };
            self.ledger().keep_recent(ended);
        }
        Ok(status)
    }

    /// Takes in what the cloud says about the job of a video question that ended before. After a
    /// restart only the cloud has its answer.
    fn record_ended(&self, status: &JobStatus, ctx: &CloudContext<'_>) -> Result<(), DomainError> {
        let answered = |ended: &&mut EndedVideo| ended.job == status.job && ended.failure.is_none();
        let ended = {
            let mut ledger = self.ledger();
            let Some(ended) = ledger.document.ended.iter_mut().find(answered) else { return Ok(()) };
            if !ctx.account.current().is(&ended.account) {
                return Err(DomainError::StaleEpoch);
            }
            if status.phase.is_terminal() && status.phase != JobPhase::Completed {
                ended.failure = Some(failure_code(status.phase, status.result.as_deref()));
            }
            ended.clone()
        };
        if ended.failure.is_some() {
            self.persist_best_effort(ctx.storage);
        } else if status.phase == JobPhase::Completed {
            let result = status.result.as_deref().ok_or(DomainError::ContractIncompatible)?;
            let transcript = decode_video_result(result, ended.video.range)?;
            self.video().keep(&ended.account, ended.video, ended.body_digest, transcript);
        }
        Ok(())
    }

    /// The job that has the answer to `question`, if it was answered before.
    pub(crate) fn answered(&self, question: &Question) -> Option<CloudJobId> {
        let ledger = self.ledger();
        let ended = ledger.document.ended.iter().rev().find(|ended| question.is_answered(ended));
        ended.map(|ended| ended.job.clone())
    }

    /// The cloud does not have the answer of `job` any more.
    pub(crate) fn forget_ended(&self, job: &CloudJobId, storage: &dyn CloudStoragePorts) {
        self.ledger().document.ended.retain(|ended| ended.job != *job);
        self.persist_best_effort(storage);
    }

    /// Asks for the status of `job` and takes the answer in.
    pub fn query(
        &self,
        job: &CloudJobId,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<JobStatus, DomainError> {
        let call =
            CloudToolCall { job: Some(job.clone()), ..CloudToolCall::new(FirstPartyCloudTool::Status, Vec::new()) };
        match self.dispatch(&call, planner, ctx)? {
            DispatchOutcome::Answered { body, .. } => self.record_status(&body, ctx),
            DispatchOutcome::Refused { failure, .. } => {
                self.refused_about(job, &failure, ctx);
                Err(DomainError::Refused(failure))
            }
            DispatchOutcome::DiscardedStaleEpoch { .. } => Err(DomainError::StaleEpoch),
            _ => Err(DomainError::Unreachable),
        }
    }

    /// The cloud answered a question about `job` with `failure`. One it does not know any more was paid for, and
    /// nothing of it is to be had: its run says so from now on, until the user puts it aside.
    pub(crate) fn refused_about(&self, job: &CloudJobId, failure: &CloudFailure, ctx: &CloudContext<'_>) {
        if *failure != CloudFailure::NotFound {
            return;
        }
        {
            let (now, mut ledger) = (ctx.account.current(), self.ledger());
            let mut runs = ledger.document.runs.iter_mut();
            let Some(run) = runs.find(|run| run.job() == Some(job) && now.is(&run.account)) else { return };
            run.delivery_failed = true;
            ledger.phases.remove(job);
        }
        self.persist_best_effort(ctx.storage);
    }

    /// Stops `job`, which is on record first ([`Self::want_stop`]), and takes in what the cloud says about it.
    /// Where that does not say how the job stands, because the answer was lost or the job had ended before, its
    /// status is read instead: the outcome is then the status. One the cloud may not have heard of stays among
    /// [`Self::unwanted`]; it stops a job once, however often it is told.
    pub fn stop(
        &self,
        job: &CloudJobId,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<DispatchOutcome, DomainError> {
        if let Some(account) = ctx.account.current().id {
            self.want_stop(job, &account)?;
            // What cannot be written now counts all the same, and is written with the next change.
            self.flush(ctx.storage).ok();
        }
        let about = |tool| CloudToolCall { job: Some(job.clone()), ..CloudToolCall::new(tool, Vec::new()) };
        let stopped = self.dispatch(&about(FirstPartyCloudTool::Cancel), planner, ctx);
        let settled = match &stopped {
            Ok(DispatchOutcome::Answered { body, .. }) => self.record_status(body, ctx).is_ok(),
            Ok(
                DispatchOutcome::Unconfirmed { .. } | DispatchOutcome::Refused { failure: CloudFailure::Conflict, .. },
            )
            | Err(DomainError::ContractIncompatible) => false,
            Ok(DispatchOutcome::Refused { failure, .. }) => {
                self.stop_refused(job, failure, ctx);
                true
            }
            _ => true,
        };
        if settled {
            return stopped;
        }
        match self.dispatch(&about(FirstPartyCloudTool::Status), planner, ctx) {
            Ok(DispatchOutcome::Answered { request_id, body }) => {
                self.record_status(&body, ctx).ok();
                Ok(DispatchOutcome::Answered { request_id, body })
            }
            _ => stopped,
        }
    }

    /// The cloud refused to stop `job`: nothing is left of one it does not know. Where it did not look at the job at all it is
    /// told again.
    fn stop_refused(&self, job: &CloudJobId, failure: &CloudFailure, ctx: &CloudContext<'_>) {
        match failure {
            CloudFailure::NotFound => self.refused_about(job, failure, ctx),
            CloudFailure::Unauthorized | CloudFailure::RateLimited => {}
            _ => {
                self.ledger().kept_on.insert(job.clone());
            }
        }
    }

    /// Allows attaching `job`'s artifacts only for an accepted run of the current account.
    pub fn authorize_artifacts(&self, job: &CloudJobId, ctx: &CloudContext<'_>) -> Result<RequestId, DomainError> {
        let ledger = self.ledger();
        let run = ledger.document.runs.iter().find(|run| run.job() == Some(job)).ok_or(DomainError::UnknownJob)?;
        if !ctx.account.current().is(&run.account) {
            return Err(DomainError::StaleEpoch);
        }
        Ok(run.request_id.clone())
    }

    /// Removes the run of a job that reached a terminal state. One of another account stays as it is
    /// until that one asks about it.
    pub fn settle_job(&self, job: &CloudJobId, ctx: &CloudContext<'_>) -> Result<SettledRun, DomainError> {
        self.settle(job, None, None, ctx)
    }

    /// [`Self::settle_job`] of a job that has no answer to its video question because of `failure`. One that
    /// ended as `status` says and was ordered stays on record until its files are saved.
    fn settle(
        &self,
        job: &CloudJobId,
        status: Option<&JobStatus>,
        failure: Option<String>,
        ctx: &CloudContext<'_>,
    ) -> Result<SettledRun, DomainError> {
        let now = ctx.account.current();
        let run = {
            let mut ledger = self.ledger();
            let index =
                ledger.document.runs.iter().position(|run| run.job() == Some(job)).ok_or(DomainError::UnknownJob)?;
            if !now.is(&ledger.document.runs[index].account) {
                return Err(DomainError::StaleEpoch);
            }
            ledger.phases.remove(job);
            ledger.asked.remove(job);
            ledger.kept_on.remove(job);
            let run = ledger.document.runs.remove(index);
            ledger.remember(&run, job, failure);
            let due = status.and_then(|status| DueRun::of(&run, status, ctx.clock.now_utc()));
            ledger.document.due.extend(due);
            run
        };
        self.persist_best_effort(ctx.storage);
        Ok(SettledRun { request_id: run.request_id, tool: run.tool, job: job.clone(), video: run.video })
    }

    /// Writes what is not saved yet. Once it returns, what was changed before is on record or this says why not, also
    /// where another one was writing it.
    pub fn flush(&self, storage: &dyn CloudStoragePorts) -> Result<(), DomainError> {
        let _writer = held(&self.shared.writer);
        let unsaved = self.ledger().unsaved;
        if unsaved { self.write(storage) } else { Ok(()) }
    }

    /// Opportunistically heals an unsaved ledger on disk without failing the current read/hit.
    pub(crate) fn flush_best_effort(&self, storage: &dyn CloudStoragePorts) {
        if self.ledger().unsaved {
            self.persist_best_effort(storage);
        }
    }

    /// The sign-in is `current` now. What an earlier one runs, ran or was answered stays on record for its
    /// account; the keywords read for it and its archive backoff timer are dropped.
    pub fn account_changed(&self, current: AccountEpoch) {
        self.keywords().account_changed(current);
        self.ledger().archive_wait_until.clear();
    }

    /// Takes `request_id` for one caller. Refused while another caller sends or looks it up: that
    /// one settles it.
    fn claim(&self, request_id: &RequestId) -> Result<Claim<'_>, DomainError> {
        if self.ledger().busy.insert(request_id.clone()) {
            Ok(Claim { service: self, request_id: Some(request_id.clone()) })
        } else {
            Err(DomainError::InvalidState)
        }
    }

    fn current_run(
        &self,
        request_id: &RequestId,
        ctx: &CloudContext<'_>,
    ) -> Result<(AccountEpoch, PendingRun), DomainError> {
        let now = ctx.account.current();
        let run = self.run(request_id).ok_or(DomainError::UnknownRequest)?;
        if now.is(&run.account) { Ok((now.epoch, run)) } else { Err(DomainError::StaleEpoch) }
    }

    /// Takes in what became of `request`, whoever is signed in by now, returning the raw outcome
    /// before per-caller epoch filtering so concurrent waiters can filter against their own epoch.
    ///
    /// Uses the single `set_state` / `remove` settlement path (preserving `check_binding` while
    /// persisting best-effort so a local write failure never throws away a paid answer). When
    /// `await_handover` is `true`, a paid synchronous `Body` stays in `PendingRuns` as
    /// [`PendingState::Answered`] until [`Self::note_handed_over`] confirms delivery (I-46).
    fn settle_answer_raw(
        &self,
        request: &DirectCloudHttpRequest,
        answer: Result<CloudAnswer, MutationFailure<CloudFailure>>,
        shared_flight: Option<&OperationFlight>,
        await_handover: bool,
        ctx: &CloudContext<'_>,
    ) -> Result<DispatchOutcome, DomainError> {
        let request_id = request.request_id().clone();
        match answer {
            Ok(CloudAnswer::Accepted { job }) => {
                let accepted_at = ctx.clock.now_utc();
                if await_handover {
                    let mut ledger = self.ledger();
                    if let Some(index) = ledger.position(&request_id) {
                        ledger.document.runs[index].awaiting_handover = true;
                    }
                }
                self.set_state(&request_id, PendingState::Accepted { job: job.clone(), accepted_at }, ctx.storage)?;
                Ok(DispatchOutcome::Accepted { request_id, job })
            }
            Ok(CloudAnswer::Body(body)) => {
                let paid = self.run(&request_id);
                if paid.as_ref().is_some_and(|run| !is_readable(run.tool, &body)) {
                    return self.result_lost(request_id, ctx);
                }
                if await_handover && paid.is_some() {
                    self.set_state(&request_id, PendingState::Answered { body: body.clone() }, ctx.storage)?;
                } else {
                    {
                        let mut ledger = self.ledger();
                        if let Some(index) = ledger.position(&request_id) {
                            ledger.document.runs[index].state = PendingState::Answered { body: body.clone() };
                        }
                    }
                    self.exit_run(&request_id, LedgerExit::DeliveredToUser, ctx.storage)?;
                }
                Ok(DispatchOutcome::Answered { request_id, body })
            }
            Err(MutationFailure::Definite { error }) => {
                self.is_refused(&request_id, Some(&error));
                self.exit_run(&request_id, LedgerExit::ProvenNeverSent, ctx.storage)?;
                Ok(DispatchOutcome::Refused { request_id, failure: error, prior_unconfirmed: false })
            }
            Err(MutationFailure::Ambiguous { cause, .. }) => {
                if self.run(&request_id).is_none() {
                    // A free read: nothing was charged and there is nothing to look up.
                    return Ok(DispatchOutcome::Unconfirmed { request_id, cause });
                }
                let is_here = ctx.account.current_epoch() == request.epoch();
                let abandoned =
                    ctx.transport.is_cancelled() && !shared_flight.is_some_and(OperationFlight::has_waiters);
                let finding = if is_here && !abandoned && ctx.transport.looks_up_requests() {
                    ctx.transport.reconcile_by_request_id(request.epoch(), &request_id)
                } else {
                    ReconcileFinding::Unreachable { cause }
                };
                self.apply_finding_raw(&request_id, finding, ctx)
            }
        }
    }

    /// Takes in what a lookup under `epoch` found, whoever is signed in by now.
    fn apply_finding(
        &self,
        request_id: &RequestId,
        epoch: AccountEpoch,
        finding: ReconcileFinding,
        ctx: &CloudContext<'_>,
    ) -> Result<DispatchOutcome, DomainError> {
        let settled = self.apply_finding_raw(request_id, finding, ctx)?;
        Ok(heard(settled, request_id, epoch, ctx))
    }

    fn apply_finding_raw(
        &self,
        request_id: &RequestId,
        finding: ReconcileFinding,
        ctx: &CloudContext<'_>,
    ) -> Result<DispatchOutcome, DomainError> {
        let request_id = request_id.clone();
        match finding {
            ReconcileFinding::Received { job: Some(job) } => {
                let accepted_at = ctx.clock.now_utc();
                self.set_state(&request_id, PendingState::Accepted { job: job.clone(), accepted_at }, ctx.storage)?;
                Ok(DispatchOutcome::Accepted { request_id, job })
            }
            ReconcileFinding::Received { job: None } => self.result_lost(request_id, ctx),
            ReconcileFinding::NotReceived => {
                // Proven never received by the server: does not count as a paid attempt (I-46).
                self.set_attempts(&request_id, 0);
                self.set_state(&request_id, PendingState::NotReceived, ctx.storage)?;
                Ok(DispatchOutcome::NotReceived { request_id })
            }
            ReconcileFinding::Unreachable { cause } => {
                self.set_state(&request_id, PendingState::Unconfirmed { cause }, ctx.storage)?;
                Ok(DispatchOutcome::Unconfirmed { request_id, cause })
            }
        }
    }

    /// The cloud ran `request_id` and was paid for it, and nobody has its answer: that is kept, so the same call never
    /// pays for it again.
    fn result_lost(&self, request_id: RequestId, ctx: &CloudContext<'_>) -> Result<DispatchOutcome, DomainError> {
        self.ledger().move_to_lost_results(&request_id)?;
        self.persist_best_effort(ctx.storage);
        Ok(DispatchOutcome::ReceivedWithoutResult { request_id })
    }

    fn set_state(
        &self,
        request_id: &RequestId,
        state: PendingState,
        storage: &dyn CloudStoragePorts,
    ) -> Result<(), DomainError> {
        {
            let mut ledger = self.ledger();
            let Some(index) = ledger.position(request_id) else { return Ok(()) };
            ledger.check_binding(index, state.job())?;
            ledger.document.runs[index].state = state;
        }
        self.persist_best_effort(storage);
        Ok(())
    }

    fn exit_run(
        &self,
        request_id: &RequestId,
        exit: LedgerExit,
        storage: &dyn CloudStoragePorts,
    ) -> Result<bool, DomainError> {
        let removed = self.ledger().exit_run(request_id, exit)?;
        if removed {
            self.persist_best_effort(storage);
        }
        Ok(removed)
    }

    pub(crate) fn persist(&self, storage: &dyn CloudStoragePorts) -> Result<(), DomainError> {
        let _writer = held(&self.shared.writer);
        self.write(storage)
    }

    /// Writes the ledger as it is. One at a time does that (`Shared::writer`).
    fn write(&self, storage: &dyn CloudStoragePorts) -> Result<(), DomainError> {
        let bytes = {
            let mut ledger = self.ledger();
            let bytes = serde_json::to_vec_pretty(&ledger.document).map_err(|_| DomainError::ContractIncompatible)?;
            // What changes while this is written is not in it.
            ledger.unsaved = false;
            bytes
        };
        let written = storage.write(CloudStateFile::PendingRuns, &bytes);
        self.ledger().unsaved |= written.is_err();
        Ok(written?)
    }

    /// Saves after the cloud has answered. A failed save leaves the ledger marked unsaved; the
    /// run on disk is still recoverable read-only, so the outcome stands.
    pub(crate) fn persist_best_effort(&self, storage: &dyn CloudStoragePorts) {
        if self.persist(storage).is_err() {
            self.ledger().unsaved = true;
        }
    }
}
