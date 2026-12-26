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

use crate::activity::{JobPhase, JobStatus, RunActivity, RunPhase};
use crate::artifact::ArtifactRef;
use crate::delivery::{Delivery, DueRun, Tries};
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

    fn has_caller(&self, scope: Sha256Digest) -> bool {
        self.caller == Some(scope) || self.extra_callers.contains(&scope)
    }

    fn attach_caller(&mut self, scope: Sha256Digest) {
        if self.caller.is_none() {
            self.caller = Some(scope);
        } else if self.caller != Some(scope) && !self.extra_callers.contains(&scope) {
            self.extra_callers.push(scope);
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
    /// The cloud definitely refused; nothing was charged.
    Refused { request_id: RequestId, failure: CloudFailure },
    /// The outcome is unknown and the run is kept; it is only ever looked up, not resent.
    Unconfirmed { request_id: RequestId, cause: AmbiguousCause },
    /// The cloud never received the request; the user may resend it with the same key.
    NotReceived { request_id: RequestId },
    /// The cloud ran the synchronous call but its answer was lost.
    ReceivedWithoutResult { request_id: RequestId },
    /// The account changed while the request was in flight. What the cloud said is on record for the
    /// account that asked, and nobody else hears it.
    DiscardedStaleEpoch { request_id: RequestId },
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

/// An in-flight vision reading shared by every concurrent caller of the same `(account, body_digest)`.
#[derive(Debug)]
pub(crate) struct VisionFlight {
    request_id: RequestId,
    outcome: Mutex<Option<Result<DispatchOutcome, DomainError>>>,
    done: Condvar,
    /// Number of non-leader turns currently still waiting for this shared reading.
    waiters: AtomicUsize,
}

impl VisionFlight {
    fn new(request_id: RequestId) -> Self {
        Self { request_id, outcome: Mutex::new(None), done: Condvar::new(), waiters: AtomicUsize::new(0) }
    }

    fn has_waiters(&self) -> bool {
        self.waiters.load(Ordering::SeqCst) > 0
    }
}

/// Counts one waiting follower on a shared [`VisionFlight`] until it stops waiting or finishes.
struct VisionWaiterGuard<'a>(&'a VisionFlight);

impl<'a> VisionWaiterGuard<'a> {
    fn enter(flight: &'a VisionFlight) -> Self {
        flight.waiters.fetch_add(1, Ordering::SeqCst);
        Self(flight)
    }
}

impl Drop for VisionWaiterGuard<'_> {
    fn drop(&mut self) {
        self.0.waiters.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The pending-runs file as it is in memory, and what the cloud said about its runs since.
#[derive(Debug, Default)]
pub(crate) struct Ledger {
    pub(crate) document: PendingRunsDocument,
    unsaved: bool,
    /// Requests a caller is sending or looking up right now.
    pub(crate) busy: BTreeSet<RequestId>,
    /// The last phase the cloud reported for a job that still runs.
    pub(crate) phases: BTreeMap<CloudJobId, JobPhase>,
    /// When a call that waits for a video job last asked about it.
    pub(crate) asked: BTreeMap<CloudJobId, MonotonicInstant>,
    /// The attempts at the files of jobs that ended.
    pub(crate) tries: BTreeMap<CloudJobId, Tries>,
    /// Jobs the cloud said it does not stop. Nobody tells it again but the user, or the next start.
    kept_on: BTreeSet<CloudJobId>,
    /// Runs that left the ledger in this process.
    recent: VecDeque<RunActivity>,
    /// The jobs whose end was on record when the ledger was read.
    ended_earlier: BTreeSet<CloudJobId>,
    /// Earliest monotonic instant each chat session's archive may retry after a 429 `Retry-After`.
    pub(crate) archive_wait_until: BTreeMap<SessionId, (AccountEpoch, MonotonicInstant)>,
    /// Concurrent vision readings currently in flight, shared by `(account, body_digest)` across turns.
    pub(crate) inflight_vision: BTreeMap<(AccountId, Sha256Digest), Arc<VisionFlight>>,
}

impl Ledger {
    pub(crate) fn keep_recent(&mut self, run: RunActivity) {
        self.recent.push_back(run);
        while self.recent.len() > RECENT_RUNS {
            self.recent.pop_front();
        }
    }

    /// Takes the run of `job` out, whose files were not to be had or hit a name conflict.
    pub(crate) fn take_undelivered(&mut self, job: &CloudJobId) -> Option<RunActivity> {
        let is_it = |run: &RunActivity| {
            run.job.as_ref() == Some(job) && matches!(run.delivery, Some(Delivery::Failed | Delivery::Conflict))
        };
        self.recent.iter().position(is_it).and_then(|at| self.recent.remove(at))
    }

    /// Whether `run` is to end, and the cloud has said neither that it did nor that it does not stop it.
    fn is_stopping(&self, run: &PendingRun) -> bool {
        run.job().is_some_and(|job| match self.phases.get(job) {
            Some(JobPhase::Cancelling) => true,
            Some(phase) if phase.is_terminal() => false,
            _ => run.is_unwanted() && !self.kept_on.contains(job),
        })
    }

    fn position(&self, request_id: &RequestId) -> Option<usize> {
        self.document.runs.iter().position(|run| &run.request_id == request_id)
    }

    /// The run of the task `call` asks for, when the same chat or form asked for it before and nobody knows
    /// whether that arrived.
    fn unheard(&self, account: &AccountId, call: &CloudToolCall) -> Option<usize> {
        let (is_task, body) = (call.tool == FirstPartyCloudTool::Dispatch, Sha256Digest::hash_bytes(&call.body));
        let session = |order: &Option<TaskOrder>| order.as_ref().and_then(|order| order.session.clone());
        self.document.runs.iter().position(|run| {
            is_task
                && (run.tool, &run.account, run.body_digest) == (call.tool, account, body)
                && run.state.is_unheard()
                && session(&run.order) == session(&call.order)
                && !self.busy.contains(&run.request_id)
        })
    }

    /// An unresolved or lost scoped synchronous billable call (same account, tool, caller scope,
    /// body digest) so repeating it never mints a second paid request (I-46).
    fn scoped_pending(
        &self,
        account: &AccountId,
        tool: FirstPartyCloudTool,
        scope: Sha256Digest,
        body: Sha256Digest,
    ) -> Option<(RequestId, PendingState, bool)> {
        self.document.runs.iter().find_map(|run| {
            let matches = (run.tool, &run.account, run.body_digest) == (tool, account, body)
                && run.has_caller(scope)
                && run.state.is_unheard();
            matches.then(|| (run.request_id.clone(), run.state.clone(), self.busy.contains(&run.request_id)))
        })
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
    if ctx.account.current_epoch() == epoch {
        outcome
    } else {
        DispatchOutcome::DiscardedStaleEpoch { request_id: request_id.clone() }
    }
}

/// One request id a caller is working on; released when the caller is done, however it ends.
struct Claim<'a> {
    service: &'a CloudJobService,
    request_id: RequestId,
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.service.ledger().busy.remove(&self.request_id);
    }
}

/// Releases an in-flight shared vision entry and wakes all waiting turns even on early return.
struct VisionFlightGuard<'a> {
    service: &'a CloudJobService,
    key: (AccountId, Sha256Digest),
    flight: Arc<VisionFlight>,
    finished: bool,
}

impl VisionFlightGuard<'_> {
    fn finish(mut self, outcome: &Result<DispatchOutcome, DomainError>) {
        self.finished = true;
        self.service.ledger().inflight_vision.remove(&self.key);
        *held(&self.flight.outcome) = Some(outcome.clone());
        self.flight.done.notify_all();
    }
}

impl Drop for VisionFlightGuard<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.service.ledger().inflight_vision.remove(&self.key);
            let fallback = Ok(DispatchOutcome::Unconfirmed {
                request_id: self.flight.request_id.clone(),
                cause: AmbiguousCause::Transport,
            });
            *held(&self.flight.outcome) = Some(fallback);
            self.flight.done.notify_all();
        }
    }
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
        let running = ledger.document.runs.iter().filter(|run| run.account == *account).map(|run| {
            let phase = match &run.state {
                PendingState::Accepted { job, .. } => {
                    ledger.phases.get(job).copied().map_or(RunPhase::Accepted, RunPhase::Job)
                }
                PendingState::NotReceived => RunPhase::NotReceived,
                _ => RunPhase::Unconfirmed,
            };
            RunActivity { is_stopping: ledger.is_stopping(run), ..RunActivity::of(run, phase) }
        });
        let due = ledger.document.due.iter().filter(|due| due.account == *account);
        let due = due.map(|due| due.activity(due.delivery(&ledger.tries)));
        let mut activity: Vec<RunActivity> =
            ledger.recent.iter().filter(|run| run.account == *account).cloned().chain(due).chain(running).collect();
        activity.sort_by_key(|run| std::cmp::Reverse(run.created_at));
        activity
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
    /// answered, is refused. A task that was asked for before, and nobody knows whether that arrived, is
    /// asked for under the key it had. What is billable is not sent while nobody is signed in to pay.
    pub fn dispatch(
        &self,
        call: &CloudToolCall,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<DispatchOutcome, DomainError> {
        self.send_new(None, call, planner, ctx)
    }

    /// [`Self::dispatch`] for the tool call `caller` that waits for the answer to a video question.
    pub(crate) fn send_new(
        &self,
        caller: Option<Sha256Digest>,
        call: &CloudToolCall,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<DispatchOutcome, DomainError> {
        let AccountNow { epoch, id: account } = ctx.account.current();
        let question = account.as_ref().and_then(|account| Question::of(account, call));
        let scope = caller.or(call.caller);
        let body_digest = Sha256Digest::hash_bytes(&call.body);
        let (request, claim, flight_guard) = {
            // The id, the plan and the ledger entry are one step: no other call can take the id, and
            // two that ask the same about the same footage do not both pay for it, also when the
            // other one got its answer since this one looked.
            let mut ledger = self.ledger();
            if question.as_ref().is_some_and(|question| question.is_on_record(&ledger.document)) {
                return Err(DomainError::InvalidState);
            }
            // A picture reading already on its way for `(account, body_digest)` is shared by every
            // concurrent caller regardless of turn; each joining turn's record points to that one run.
            if call.tool == FirstPartyCloudTool::Vision
                && let Some(acct) = account.as_ref()
                && let Some(flight) = ledger.inflight_vision.get(&(acct.clone(), body_digest)).cloned()
            {
                if let Some(s) = scope
                    && let Some(index) = ledger.position(&flight.request_id)
                {
                    ledger.document.runs[index].attach_caller(s);
                }
                // Enter waiter count BEFORE releasing ledger lock so leader sees us even if it cancels right now.
                let waiter = VisionWaiterGuard::enter(&flight);
                drop(ledger);
                let result = Self::wait_vision_flight(&flight, epoch, ctx);
                drop(waiter);
                return result;
            }
            if let Some(index) = account.as_ref().and_then(|account| ledger.unheard(account, call)) {
                let run = &mut ledger.document.runs[index];
                run.order.clone_from(&call.order);
                let request_id = run.request_id.clone();
                drop(ledger);
                return self.send_again(&request_id, call, planner, ctx);
            }
            // Scoped billable synchronous calls (e.g. automatic vision per picture & turn) never
            // mint a second paid request when an earlier attempt is still unresolved or its answer was lost.
            // A recorded `NotReceived` never arrived at the server and IS sent again under its original key.
            if let (Some(account), Some(scope)) = (account.as_ref(), scope)
                && call.tool.is_billable()
                && !matches!(call.tool, FirstPartyCloudTool::Dispatch | FirstPartyCloudTool::VideoUnderstand)
            {
                if let Some(request_id) = ledger.scoped_lost_result(account, call.tool, scope, body_digest) {
                    drop(ledger);
                    self.flush_best_effort(ctx.storage);
                    return Ok(DispatchOutcome::ReceivedWithoutResult { request_id });
                }
                if let Some((request_id, state, is_busy)) =
                    ledger.scoped_pending(account, call.tool, scope, body_digest)
                {
                    drop(ledger);
                    if is_busy {
                        return Ok(DispatchOutcome::Unconfirmed { request_id, cause: AmbiguousCause::Transport });
                    }
                    if state == PendingState::NotReceived {
                        return self.send_again(&request_id, call, planner, ctx);
                    }
                    return self.reconcile(&request_id, ctx);
                }
            }
            let request_id = ledger.mint_free_request_id(ctx.ids)?;
            let request = planner.plan_tool_call(epoch, request_id.clone(), call)?;
            let payer = match account {
                None if call.tool.is_billable() => {
                    return Ok(DispatchOutcome::Refused { request_id, failure: CloudFailure::Unauthorized });
                }
                account => account.filter(|_| call.tool.is_billable()),
            };
            ledger.busy.insert(request_id.clone());
            let claim = Claim { service: self, request_id: request_id.clone() };
            let mut flight_guard = None;
            if let Some(account) = payer {
                if call.tool == FirstPartyCloudTool::Vision {
                    let flight = Arc::new(VisionFlight::new(request_id.clone()));
                    let key = (account.clone(), body_digest);
                    ledger.inflight_vision.insert(key.clone(), Arc::clone(&flight));
                    flight_guard = Some(VisionFlightGuard { service: self, key, flight, finished: false });
                }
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
                    attempts: 0,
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
        let answer = self.send_with_budget(&request, false, shared_flight.as_deref(), ctx);
        let settled = self.settle_answer_raw(&request, answer, shared_flight.as_deref(), ctx);
        if !call.tool.is_billable() {
            self.flush_best_effort(ctx.storage);
        }
        drop(claim);
        if let Some(guard) = flight_guard {
            guard.finish(&settled);
        }
        settled.map(|outcome| heard(outcome, request.request_id(), request.epoch(), ctx))
    }

    fn wait_vision_flight(
        flight: &VisionFlight,
        epoch: AccountEpoch,
        ctx: &CloudContext<'_>,
    ) -> Result<DispatchOutcome, DomainError> {
        let mut guard = held(&flight.outcome);
        loop {
            if let Some(outcome) = guard.as_ref() {
                return outcome.clone().map(|outcome| heard(outcome, &flight.request_id, epoch, ctx));
            }
            if ctx.account.current_epoch() != epoch {
                return Ok(DispatchOutcome::DiscardedStaleEpoch { request_id: flight.request_id.clone() });
            }
            if ctx.transport.is_cancelled() {
                // Only this waiting turn stops; the shared reading itself keeps going for the other turns.
                return Ok(DispatchOutcome::Unconfirmed {
                    request_id: flight.request_id.clone(),
                    cause: AmbiguousCause::Transport,
                });
            }
            let (next, _) = flight
                .done
                .wait_timeout(guard, Duration::from_millis(10))
                .unwrap_or_else(PoisonError::into_inner);
            guard = next;
        }
    }

    /// Looks up a kept run read-only. Never sends the request. Where the cloud answers no such lookup
    /// or the caller cancelled, the run stays as it is.
    pub fn reconcile(&self, request_id: &RequestId, ctx: &CloudContext<'_>) -> Result<DispatchOutcome, DomainError> {
        let _claim = self.claim(request_id)?;
        let (epoch, run) = self.current_run(request_id, ctx)?;
        if !run.state.is_unheard() {
            return Err(DomainError::InvalidState);
        }
        if !ctx.transport.looks_up_requests() || ctx.transport.is_cancelled() {
            let request_id = request_id.clone();
            return Ok(match run.state {
                PendingState::NotReceived => DispatchOutcome::NotReceived { request_id },
                PendingState::Unconfirmed { cause } => DispatchOutcome::Unconfirmed { request_id, cause },
                // The application ended while the request was on its way.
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
        let claim = self.claim(request_id)?;
        let (epoch, run) = self.current_run(request_id, ctx)?;
        let is_unknown = run.state != PendingState::NotReceived;
        if !run.state.is_unheard() || (is_unknown && run.tool != FirstPartyCloudTool::Dispatch) {
            return Err(DomainError::InvalidState);
        }
        if run.tool != call.tool || run.body_digest != Sha256Digest::hash_bytes(&call.body) {
            return Err(DomainError::InvalidCall);
        }
        let request = planner.plan_tool_call(epoch, request_id.clone(), call)?;
        let flight_guard = if call.tool == FirstPartyCloudTool::Vision {
            let flight = Arc::new(VisionFlight::new(request_id.clone()));
            let key = (run.account.clone(), run.body_digest);
            self.ledger().inflight_vision.insert(key.clone(), Arc::clone(&flight));
            Some(VisionFlightGuard { service: self, key, flight, finished: false })
        } else {
            None
        };
        self.replace_state(request_id, PendingState::PreCommitted);
        if let Err(error) = self.persist(ctx.storage) {
            self.replace_state(request_id, run.state);
            drop(claim);
            if let Some(guard) = flight_guard {
                guard.finish(&Err(error.clone()));
            }
            return Err(error);
        }
        let shared_flight = flight_guard.as_ref().map(|guard| Arc::clone(&guard.flight));
        let answer = self.send_with_budget(&request, is_unknown, shared_flight.as_deref(), ctx);
        let settled = if let Err(MutationFailure::Definite { error }) = &answer
            && is_unknown
            && error.leaves_open()
        {
            self.set_state_post_answer(request_id, run.state, ctx.storage);
            Ok(DispatchOutcome::Refused { request_id: request_id.clone(), failure: error.clone() })
        } else {
            self.settle_answer_raw(&request, answer, shared_flight.as_deref(), ctx)
        };
        drop(claim);
        if let Some(guard) = flight_guard {
            guard.finish(&settled);
        }
        settled.map(|outcome| heard(outcome, request_id, epoch, ctx))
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
    pub fn read_artifact_bytes(
        &self,
        artifact: &ArtifactRef,
        ctx: &CloudContext<'_>,
    ) -> Result<Vec<u8>, DomainError> {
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

    /// Sends a tool request under ONE budget owned by `codepuppy-cloud` (I-46):
    /// - Only `JobDispatch` without request-id lookup may repeat an ambiguous send under the same
    ///   key, within ONE budget of [`DISPATCH_MAX_ATTEMPTS`] total HTTP sends (including any 401
    ///   renewal). After the budget is exhausted, an explicit user re-entry sends at most ONE
    ///   single same-key attempt.
    /// - Renewal never permits exceeding the budget and never sends across an account switch.
    /// - Every other route sends once (plus at most one definite-401 renewed resend while the same
    ///   epoch is active; zero retries on ambiguous outcomes).
    fn send_with_budget(
        &self,
        request: &DirectCloudHttpRequest,
        is_unknown_reentry: bool,
        shared_flight: Option<&VisionFlight>,
        ctx: &CloudContext<'_>,
    ) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
        let abandoned = || ctx.transport.is_cancelled() && !shared_flight.is_some_and(VisionFlight::has_waiters);
        let request_id = request.request_id();
        let is_known_by_key =
            request.route() == CloudRoute::JobDispatch && !ctx.transport.looks_up_requests();
        let prior_attempts = self.run(request_id).map_or(0, |run| run.attempts);
        if !is_known_by_key {
            let obs = ctx.transport.send_observed(request);
            let mut paid = prior_attempts;
            if !obs.never_sent {
                paid = paid.saturating_add(1);
                self.set_attempts(request_id, paid);
            }
            if obs.answer == Err(MutationFailure::definite(CloudFailure::Unauthorized))
                && !is_unknown_reentry
                && !abandoned()
                && ctx.account.current_epoch() == request.epoch()
                && ctx.transport.renew(request.epoch(), RenewTarget::Route(request.route()))
                && !abandoned()
                && ctx.account.current_epoch() == request.epoch()
            {
                let obs2 = ctx.transport.send_observed(request);
                if !obs2.never_sent {
                    self.set_attempts(request_id, paid.saturating_add(1));
                }
                return obs2.answer;
            }
            return obs.answer;
        }
        let local_limit = if prior_attempts >= DISPATCH_MAX_ATTEMPTS {
            1
        } else {
            DISPATCH_MAX_ATTEMPTS - prior_attempts
        };
        let mut local_tries: u32 = 0;
        let mut paid_attempts = prior_attempts;
        let mut renewed_once = false;
        let mut pause_step: u32 = 0;
        let mut last_ambiguous: Option<MutationFailure<CloudFailure>> = None;
        loop {
            local_tries = local_tries.saturating_add(1);
            let obs = ctx.transport.send_observed(request);
            if !obs.never_sent {
                paid_attempts = paid_attempts.saturating_add(1);
                self.set_attempts(request_id, paid_attempts);
            }
            match obs.answer {
                Ok(ok) => return Ok(ok),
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
                    return Err(
                        last_ambiguous.unwrap_or_else(|| MutationFailure::definite(CloudFailure::Unauthorized))
                    );
                }
                Err(MutationFailure::Definite { error }) => {
                    if let Some(ambiguous) = last_ambiguous
                        && error.leaves_open()
                    {
                        return Err(ambiguous);
                    }
                    return Err(MutationFailure::Definite { error });
                }
                Err(failure @ MutationFailure::Ambiguous { .. }) => {
                    last_ambiguous = Some(failure);
                    if local_tries >= local_limit || abandoned() || ctx.account.current_epoch() != request.epoch() {
                        return Err(last_ambiguous.unwrap_or(MutationFailure::Ambiguous {
                            correlation_id: request_id.as_str().to_owned(),
                            cause: AmbiguousCause::Transport,
                        }));
                    }
                    pause_step = pause_step.saturating_add(1);
                    let pause = Duration::from_millis(DISPATCH_RETRY_PAUSE_MS.saturating_mul(u64::from(pause_step)));
                    if !ctx.transport.wait(request.epoch(), pause)
                        || abandoned()
                        || ctx.account.current_epoch() != request.epoch()
                    {
                        return Err(last_ambiguous.unwrap_or(MutationFailure::Ambiguous {
                            correlation_id: request_id.as_str().to_owned(),
                            cause: AmbiguousCause::Transport,
                        }));
                    }
                }
            }
        }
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

    /// Accepted runs of `account`, the only ones that may be polled.
    pub fn pollable(&self, account: &AccountId) -> Vec<PendingRun> {
        self.ledger()
            .document
            .runs
            .iter()
            .filter(|run| run.account == *account && matches!(run.state, PendingState::Accepted { .. }))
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

    /// `account` wants `job` to end, which is on record before the cloud is told: until that has said what
    /// became of it, [`Self::unwanted`] has it, also after a restart.
    pub fn want_stop(
        &self,
        job: &CloudJobId,
        account: &AccountId,
        storage: &dyn CloudStoragePorts,
    ) -> Result<(), DomainError> {
        {
            let mut ledger = self.ledger();
            let runs = &mut ledger.document.runs;
            let run = runs.iter_mut().find(|run| run.job() == Some(job)).ok_or(DomainError::UnknownJob)?;
            if run.account != *account {
                return Err(DomainError::StaleEpoch);
            }
            let was_unwanted = run.is_unwanted();
            run.stop_wanted = run.asked_by.is_empty();
            run.asked_by.iter_mut().for_each(|ask| ask.gave_up = true);
            ledger.kept_on.remove(job);
            if was_unwanted && !ledger.unsaved {
                return Ok(());
            }
        }
        // What cannot be written now counts all the same, and is written with the next change.
        self.persist_best_effort(storage);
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
        self.ledger().phases.insert(status.job.clone(), status.phase);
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
            DispatchOutcome::Refused { failure, .. } => Err(DomainError::Refused(failure)),
            DispatchOutcome::DiscardedStaleEpoch { .. } => Err(DomainError::StaleEpoch),
            _ => Err(DomainError::Unreachable),
        }
    }

    /// The cloud does not know `job` any more: the run is over, and what it made is not to be had.
    pub fn lost(&self, job: &CloudJobId, ctx: &CloudContext<'_>) -> Result<(), DomainError> {
        let known = self.runs().into_iter().find(|run| run.job() == Some(job)).ok_or(DomainError::UnknownJob)?;
        self.settle(job, None, None, ctx)?;
        let ended = RunActivity {
            ended_at: Some(ctx.clock.now_utc()),
            delivery: Some(Delivery::Failed),
            ..RunActivity::of(&known, RunPhase::Job(JobPhase::Failed))
        };
        self.ledger().keep_recent(ended);
        Ok(())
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
            match self.want_stop(job, &account, ctx.storage) {
                // None of the runs here: only the cloud knows it.
                Ok(()) | Err(DomainError::UnknownJob) => {}
                Err(error) => return Err(error),
            }
        }
        let about = |tool| CloudToolCall { job: Some(job.clone()), ..CloudToolCall::new(tool, Vec::new()) };
        let stopped = self.dispatch(&about(FirstPartyCloudTool::Cancel), planner, ctx)?;
        let settled = match &stopped {
            DispatchOutcome::Answered { body, .. } => self.record_status(body, ctx).is_ok(),
            DispatchOutcome::Unconfirmed { .. } | DispatchOutcome::Refused { failure: CloudFailure::Conflict, .. } => {
                false
            }
            DispatchOutcome::Refused { failure, .. } => {
                self.stop_refused(job, failure, ctx);
                true
            }
            _ => true,
        };
        if settled {
            return Ok(stopped);
        }
        match self.dispatch(&about(FirstPartyCloudTool::Status), planner, ctx) {
            Ok(DispatchOutcome::Answered { request_id, body }) => {
                self.record_status(&body, ctx).ok();
                Ok(DispatchOutcome::Answered { request_id, body })
            }
            _ => Ok(stopped),
        }
    }

    /// The cloud refused to stop `job`: one it does not know is over. Where it did not look at the job at all it is
    /// told again.
    fn stop_refused(&self, job: &CloudJobId, failure: &CloudFailure, ctx: &CloudContext<'_>) {
        match failure {
            CloudFailure::NotFound => {
                self.lost(job, ctx).ok();
            }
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

    /// Writes an unsaved ledger again.
    pub fn flush(&self, storage: &dyn CloudStoragePorts) -> Result<(), DomainError> {
        let unsaved = self.ledger().unsaved;
        if unsaved { self.persist(storage) } else { Ok(()) }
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
            Ok(Claim { service: self, request_id: request_id.clone() })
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
    /// An answer that has arrived (`Accepted`, `Body`) or a definite refusal is NEVER thrown away
    /// when local ledger persistence fails: memory is settled first and persisted best-effort so
    /// the next write heals disk, and after a crash the pre-committed request id on disk leads only
    /// to a read-only look-up (I-46).
    fn settle_answer_raw(
        &self,
        request: &DirectCloudHttpRequest,
        answer: Result<CloudAnswer, MutationFailure<CloudFailure>>,
        shared_flight: Option<&VisionFlight>,
        ctx: &CloudContext<'_>,
    ) -> Result<DispatchOutcome, DomainError> {
        let request_id = request.request_id().clone();
        match answer {
            Ok(CloudAnswer::Accepted { job }) => {
                let accepted_at = ctx.clock.now_utc();
                self.set_state_post_answer(&request_id, PendingState::Accepted { job: job.clone(), accepted_at }, ctx.storage);
                Ok(DispatchOutcome::Accepted { request_id, job })
            }
            Ok(CloudAnswer::Body(body)) => {
                self.remove_post_answer(&request_id, ctx.storage);
                Ok(DispatchOutcome::Answered { request_id, body })
            }
            Err(MutationFailure::Definite { error }) => {
                self.remove_post_answer(&request_id, ctx.storage);
                Ok(DispatchOutcome::Refused { request_id, failure: error })
            }
            Err(MutationFailure::Ambiguous { cause, .. }) => {
                if self.run(&request_id).is_none() {
                    // A free read: nothing was charged and there is nothing to look up.
                    return Ok(DispatchOutcome::Unconfirmed { request_id, cause });
                }
                let is_here = ctx.account.current_epoch() == request.epoch();
                let abandoned =
                    ctx.transport.is_cancelled() && !shared_flight.is_some_and(VisionFlight::has_waiters);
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
            ReconcileFinding::Received { job: None } => {
                self.record_lost_result(&request_id);
                self.remove(&request_id, ctx.storage)?;
                Ok(DispatchOutcome::ReceivedWithoutResult { request_id })
            }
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

    fn replace_state(&self, request_id: &RequestId, state: PendingState) {
        let mut ledger = self.ledger();
        if let Some(index) = ledger.position(request_id) {
            ledger.document.runs[index].state = state;
        }
    }

    /// Updates a freshly answered run's state in memory and persists best-effort; never throws away
    /// a cloud answer on a local storage error (I-46).
    fn set_state_post_answer(&self, request_id: &RequestId, state: PendingState, storage: &dyn CloudStoragePorts) {
        {
            let mut ledger = self.ledger();
            let Some(index) = ledger.position(request_id) else { return };
            ledger.document.runs[index].state = state;
        }
        self.persist_best_effort(storage);
    }

    /// Removes a freshly answered or refused run from memory and persists best-effort; never throws
    /// away a cloud answer on a local storage error (I-46).
    fn remove_post_answer(&self, request_id: &RequestId, storage: &dyn CloudStoragePorts) {
        {
            let mut ledger = self.ledger();
            let Some(index) = ledger.position(request_id) else { return };
            ledger.document.runs.remove(index);
        }
        self.persist_best_effort(storage);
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

    fn record_lost_result(&self, request_id: &RequestId) {
        let mut ledger = self.ledger();
        let Some(index) = ledger.position(request_id) else { return };
        let run = ledger.document.runs[index].clone();
        for caller in run.caller.into_iter().chain(run.extra_callers) {
            let lost = LostResult {
                request_id: run.request_id.clone(),
                account: run.account.clone(),
                tool: run.tool,
                body_digest: run.body_digest,
                caller,
            };
            if !ledger.document.lost_results.contains(&lost) {
                ledger.document.lost_results.push(lost);
            }
        }
    }

    fn remove(&self, request_id: &RequestId, storage: &dyn CloudStoragePorts) -> Result<(), DomainError> {
        {
            let mut ledger = self.ledger();
            let Some(index) = ledger.position(request_id) else { return Ok(()) };
            ledger.check_binding(index, None)?;
            ledger.document.runs.remove(index);
        }
        self.persist_best_effort(storage);
        Ok(())
    }

    pub(crate) fn persist(&self, storage: &dyn CloudStoragePorts) -> Result<(), DomainError> {
        let _writer = held(&self.shared.writer);
        let bytes =
            serde_json::to_vec_pretty(&self.ledger().document).map_err(|_| DomainError::ContractIncompatible)?;
        let written = storage.write(CloudStateFile::PendingRuns, &bytes);
        self.ledger().unsaved = written.is_err();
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
