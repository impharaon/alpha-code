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
//! When the account changes, runs of the earlier epoch are frozen: they are never polled,
//! resent or allowed to attach artifacts under the new account.
//!
//! The ledger is one shared handle: a clone is the same ledger. A submission, a lookup or a status
//! read runs on whichever thread may wait for the network, while windows read the runs and an
//! account change freezes them. No lock is held while the network answers, and one request id is
//! only ever worked on by one caller at a time.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use codepuppy_contracts::entities::{AccountEpoch, CloudJobId, RequestId};
use codepuppy_contracts::layout::CloudStateFile;
use codepuppy_contracts::ports::{ClockPort, IdMintPort, MonotonicInstant};
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, Sha256Digest, UtcTimestamp};
use codepuppy_contracts::storage::RawReadOutcome;
use serde::{Deserialize, Serialize};

use crate::activity::{JobPhase, JobStatus, RunActivity, RunPhase};
use crate::delivery::{Delivery, DueRun, Tries};
use crate::tasks::TaskOrder;
use crate::tools::{CloudRequestPlanner, CloudToolCall, DirectCloudHttpRequest, FirstPartyCloudTool, IdempotencyKey};
use crate::video_archive::request::{Question, failure_code};
use crate::video_archive::{
    EndedVideo, ModerationKeywordStore, VideoAsk, VideoCloudRecovery, VideoSource, decode_video_result,
};
use crate::{AccountEpochPort, CloudStoragePorts, CloudTransportPort, Command, DomainError, Snapshot};

/// Version of the pending-runs document this build writes and reads.
pub const PENDING_RUNS_SCHEMA_VERSION: u32 = 1;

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
    /// The account changed; the run belongs to an earlier epoch and is never resumed.
    Frozen {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        job: Option<CloudJobId>,
    },
}

impl PendingState {
    /// The job this state binds its request to, if any.
    pub const fn job(&self) -> Option<&CloudJobId> {
        match self {
            Self::Accepted { job, .. } => Some(job),
            Self::Frozen { job } => job.as_ref(),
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
    pub epoch: AccountEpoch,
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
}

impl PendingRun {
    /// The accepted job, if any.
    pub const fn job(&self) -> Option<&CloudJobId> {
        self.state.job()
    }

    pub const fn is_frozen(&self) -> bool {
        matches!(self.state, PendingState::Frozen { .. })
    }
}

/// The pending-runs file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingRunsDocument {
    pub schema_version: u32,
    pub runs: Vec<PendingRun>,
    /// The video questions of the account whose jobs ended, newest last. Their answers are not kept
    /// here: the jobs have them. Each stays until the account changes or its job is gone, so its
    /// request id finds it however many came after it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ended: Vec<EndedVideo>,
    /// The jobs that ended and whose files are not saved yet, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub due: Vec<DueRun>,
}

impl Default for PendingRunsDocument {
    fn default() -> Self {
        Self { schema_version: PENDING_RUNS_SCHEMA_VERSION, runs: Vec::new(), ended: Vec::new(), due: Vec::new() }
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
    /// The account changed while the request was in flight; nothing was attached.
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
    /// Runs of earlier epochs frozen by this pass.
    pub frozen: usize,
    /// Runs of the current epoch looked up read-only, with their new standing.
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

/// Finished runs of the current account kept in memory, newest last.
const RECENT_RUNS: usize = 20;
/// Finished video transcripts kept in memory. The answer to an older question is read from its job.
const TRANSCRIPTS: usize = 64;

/// What an account change closed off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fenced {
    /// How many runs were frozen.
    pub frozen: usize,
    /// Whether the ledger changed, so that it is to be saved. That is also so when nothing ran any
    /// more and only questions that had ended were taken off the record.
    pub changed: bool,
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
    /// Runs of the current account that left the ledger in this process.
    recent: VecDeque<RunActivity>,
    /// The jobs whose end was on record when the ledger was read.
    ended_earlier: BTreeSet<CloudJobId>,
}

impl Ledger {
    pub(crate) fn keep_recent(&mut self, run: RunActivity) {
        self.recent.push_back(run);
        while self.recent.len() > RECENT_RUNS {
            self.recent.pop_front();
        }
    }

    /// Takes the run of `job` out, whose files were not to be had.
    pub(crate) fn take_undelivered(&mut self, job: &CloudJobId) -> Option<RunActivity> {
        let is_it = |run: &RunActivity| run.job.as_ref() == Some(job) && run.delivery == Some(Delivery::Failed);
        self.recent.iter().position(is_it).and_then(|at| self.recent.remove(at))
    }

    fn position(&self, request_id: &RequestId) -> Option<usize> {
        self.document.runs.iter().position(|run| &run.request_id == request_id)
    }

    /// The run of the task `call` asks for, when the same chat or form asked for it before and nobody knows
    /// whether that arrived.
    fn unheard(&self, epoch: AccountEpoch, call: &CloudToolCall) -> Option<usize> {
        let (is_task, body) = (call.tool == FirstPartyCloudTool::Dispatch, Sha256Digest::hash_bytes(&call.body));
        let session = |order: &Option<TaskOrder>| order.as_ref().and_then(|order| order.session.clone());
        self.document.runs.iter().position(|run| {
            is_task
                && (run.tool, run.epoch, run.body_digest) == (call.tool, epoch, body)
                && run.state.is_unheard()
                && session(&run.order) == session(&call.order)
                && !self.busy.contains(&run.request_id)
        })
    }

    /// Freezes every run of an epoch other than `current` and drops what ended under one.
    fn freeze(&mut self, current: AccountEpoch) -> Fenced {
        let mut frozen = 0;
        for run in self.document.runs.iter_mut().filter(|run| run.epoch != current && !run.is_frozen()) {
            if let Some(job) = run.job() {
                self.phases.remove(job);
                self.asked.remove(job);
            }
            run.state = PendingState::Frozen { job: run.job().cloned() };
            frozen += 1;
        }
        self.recent.retain(|run| run.epoch == current);
        let ended = self.document.ended.len();
        self.document.ended.retain(|ended| ended.epoch == current);
        let changed = frozen > 0 || self.document.ended.len() != ended;
        self.unsaved |= changed;
        Fenced { frozen, changed }
    }

    /// Keeps `run`, whose `job` ended with an answer unless there is a `failure`, on record if it asked
    /// about a video.
    fn remember(&mut self, run: &PendingRun, job: &CloudJobId, failure: Option<String>) {
        let Some(video) = run.video else { return };
        self.document.ended.push(EndedVideo {
            request_id: run.request_id.clone(),
            epoch: run.epoch,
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

    /// What `epoch`'s account runs or ran in the cloud, newest first. Runs of an earlier account
    /// are not its own and are left out.
    pub fn activity(&self, epoch: AccountEpoch) -> Vec<RunActivity> {
        let ledger = self.ledger();
        let running = ledger.document.runs.iter().filter(|run| run.epoch == epoch && !run.is_frozen()).map(|run| {
            let phase = match &run.state {
                PendingState::Accepted { job, .. } => {
                    ledger.phases.get(job).copied().map_or(RunPhase::Accepted, RunPhase::Job)
                }
                PendingState::NotReceived => RunPhase::NotReceived,
                _ => RunPhase::Unconfirmed,
            };
            RunActivity::of(run, phase)
        });
        let due = ledger.document.due.iter().filter(|due| due.epoch == epoch);
        let due = due.map(|due| due.activity(due.delivery(&ledger.tries)));
        let mut activity: Vec<RunActivity> =
            ledger.recent.iter().filter(|run| run.epoch == epoch).cloned().chain(due).chain(running).collect();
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
            Command::AccountChanged(epoch) => {
                self.fence(epoch, ctx.storage);
                // Also what an earlier change left in memory only.
                self.flush(ctx.storage).ok();
            }
            Command::JobSettled { job } => {
                self.settle_job(&job, ctx)?;
            }
            Command::DiscardFrozen => {
                let discarded = {
                    let mut ledger = self.ledger();
                    let before = ledger.document.runs.len();
                    ledger.document.runs.retain(|run| !run.is_frozen());
                    ledger.document.runs.len() != before
                };
                if discarded {
                    self.persist(ctx.storage)?;
                }
            }
        }
        Ok(self.snapshot())
    }

    /// Sends one tool call. Billable calls are ledgered first; if the ledger cannot be
    /// written the call is not sent. A video question that is on record already, on its way or
    /// answered, is refused. A task that was asked for before, and nobody knows whether that arrived, is
    /// asked for under the key it had.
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
        let epoch = ctx.account.current_epoch();
        self.fence(epoch, ctx.storage);
        let question = Question::of(epoch, call);
        let (request, _claim) = {
            // The id, the plan and the ledger entry are one step: no other call can take the id, and
            // two that ask the same about the same footage do not both pay for it, also when the
            // other one got its answer since this one looked.
            let mut ledger = self.ledger();
            if question.is_some_and(|question| question.is_on_record(&ledger.document)) {
                return Err(DomainError::InvalidState);
            }
            if let Some(index) = ledger.unheard(epoch, call) {
                let run = &mut ledger.document.runs[index];
                run.order.clone_from(&call.order);
                let request_id = run.request_id.clone();
                drop(ledger);
                return self.send_again(&request_id, call, planner, ctx);
            }
            let request_id = ledger.mint_free_request_id(ctx.ids)?;
            let request = planner.plan_tool_call(epoch, request_id.clone(), call)?;
            ledger.busy.insert(request_id.clone());
            let claim = Claim { service: self, request_id: request_id.clone() };
            if call.tool.is_billable() {
                let idempotency_key = IdempotencyKey::for_request(&request_id);
                ledger.document.runs.push(PendingRun {
                    request_id,
                    epoch,
                    tool: call.tool,
                    idempotency_key,
                    created_at: ctx.clock.now_utc(),
                    body_digest: Sha256Digest::hash_bytes(&call.body),
                    state: PendingState::PreCommitted,
                    video: call.video,
                    asked_by: call.video.iter().map(|_| VideoAsk::of(caller)).collect(),
                    order: call.order.clone(),
                });
            }
            (request, claim)
        };
        if call.tool.is_billable()
            && let Err(error) = self.persist(ctx.storage)
        {
            let mut ledger = self.ledger();
            if let Some(index) = ledger.position(request.request_id()) {
                ledger.document.runs.remove(index);
            }
            return Err(error);
        }
        let answer = ctx.transport.send(&request);
        self.settle_answer(&request, answer, ctx)
    }

    /// Looks up a kept run read-only. Never sends the request. Where the cloud answers no such lookup
    /// the run stays as it is.
    pub fn reconcile(&self, request_id: &RequestId, ctx: &CloudContext<'_>) -> Result<DispatchOutcome, DomainError> {
        let _claim = self.claim(request_id)?;
        let (epoch, run) = self.current_run(request_id, ctx)?;
        if !run.state.is_unheard() {
            return Err(DomainError::InvalidState);
        }
        if !ctx.transport.looks_up_requests() {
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
        let _claim = self.claim(request_id)?;
        let (epoch, run) = self.current_run(request_id, ctx)?;
        let is_unknown = run.state != PendingState::NotReceived;
        if !run.state.is_unheard() || (is_unknown && run.tool != FirstPartyCloudTool::Dispatch) {
            return Err(DomainError::InvalidState);
        }
        if run.tool != call.tool || run.body_digest != Sha256Digest::hash_bytes(&call.body) {
            return Err(DomainError::InvalidCall);
        }
        let request = planner.plan_tool_call(epoch, request_id.clone(), call)?;
        self.replace_state(request_id, PendingState::PreCommitted);
        if let Err(error) = self.persist(ctx.storage) {
            self.replace_state(request_id, run.state);
            return Err(error);
        }
        let answer = ctx.transport.send(&request);
        if let Err(MutationFailure::Definite { error }) = &answer
            && is_unknown
            && error.leaves_open()
            && ctx.account.current_epoch() == epoch
        {
            self.set_state(request_id, run.state, ctx.storage)?;
            return Ok(DispatchOutcome::Refused { request_id: request_id.clone(), failure: error.clone() });
        }
        self.settle_answer(&request, answer, ctx)
    }

    /// Startup pass: freezes runs of earlier epochs and looks up, read-only, every run of the
    /// current epoch whose outcome is unknown. Nothing is resent.
    pub fn recover_on_startup(&self, ctx: &CloudContext<'_>) -> RecoveryReport {
        let epoch = ctx.account.current_epoch();
        let Fenced { frozen, .. } = self.fence(epoch, ctx.storage);
        let mut report = RecoveryReport { frozen, ..RecoveryReport::default() };
        let unknown = if ctx.transport.looks_up_requests() { self.unknown(epoch) } else { Vec::new() };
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

    /// Runs of `epoch` whose outcome is unknown.
    pub fn unknown(&self, epoch: AccountEpoch) -> Vec<RequestId> {
        self.ledger()
            .document
            .runs
            .iter()
            .filter(|run| run.epoch == epoch)
            .filter(|run| matches!(run.state, PendingState::PreCommitted | PendingState::Unconfirmed { .. }))
            .map(|run| run.request_id.clone())
            .collect()
    }

    /// Accepted runs of `epoch`, the only ones that may be polled.
    pub fn pollable(&self, epoch: AccountEpoch) -> Vec<PendingRun> {
        self.ledger()
            .document
            .runs
            .iter()
            .filter(|run| run.epoch == epoch && matches!(run.state, PendingState::Accepted { .. }))
            .cloned()
            .collect()
    }

    /// Takes in what the cloud answered about a job (`CloudJobStatusV1`). A job that still runs
    /// shows its new phase. One that ended leaves the ledger; a finished video job's transcript is
    /// kept first, and an answer that does not decode leaves the run as it was. A job the ledger
    /// does not hold changes nothing, except that a video question that ended before gets its answer
    /// back. One of an earlier account is refused.
    pub fn record_status(&self, answer: &[u8], ctx: &CloudContext<'_>) -> Result<JobStatus, DomainError> {
        let status = JobStatus::decode(answer)?;
        let Some(run) = self.runs().into_iter().find(|run| run.job() == Some(&status.job)) else {
            self.record_ended(&status, ctx)?;
            return Ok(status);
        };
        if run.is_frozen() || run.epoch != ctx.account.current_epoch() {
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
            self.video().keep(run.epoch, source, run.body_digest, transcript);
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
            if ended.epoch != ctx.account.current_epoch() {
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
            self.video().keep(ended.epoch, ended.video, ended.body_digest, transcript);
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

    /// Stops `job` and takes in what the cloud says about it. Where that does not say how the job
    /// stands, because the answer was lost or the job had ended before, its status is read instead:
    /// the outcome is then the status, and the cancel is not sent again.
    pub fn stop(
        &self,
        job: &CloudJobId,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<DispatchOutcome, DomainError> {
        let about = |tool| CloudToolCall { job: Some(job.clone()), ..CloudToolCall::new(tool, Vec::new()) };
        let stopped = self.dispatch(&about(FirstPartyCloudTool::Cancel), planner, ctx)?;
        let settled = match &stopped {
            DispatchOutcome::Answered { body, .. } => self.record_status(body, ctx).is_ok(),
            DispatchOutcome::Unconfirmed { .. } | DispatchOutcome::Refused { failure: CloudFailure::Conflict, .. } => {
                false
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

    /// Allows attaching `job`'s artifacts only for an accepted run of the current epoch.
    pub fn authorize_artifacts(&self, job: &CloudJobId, ctx: &CloudContext<'_>) -> Result<RequestId, DomainError> {
        let ledger = self.ledger();
        let run = ledger.document.runs.iter().find(|run| run.job() == Some(job)).ok_or(DomainError::UnknownJob)?;
        if run.is_frozen() || run.epoch != ctx.account.current_epoch() {
            return Err(DomainError::StaleEpoch);
        }
        Ok(run.request_id.clone())
    }

    /// Removes the run of a job that reached a terminal state. A run of another epoch stays
    /// frozen and is not settled into the current account.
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
        self.fence(ctx.account.current_epoch(), ctx.storage);
        let run = {
            let mut ledger = self.ledger();
            let index =
                ledger.document.runs.iter().position(|run| run.job() == Some(job)).ok_or(DomainError::UnknownJob)?;
            if ledger.document.runs[index].is_frozen() {
                return Err(DomainError::StaleEpoch);
            }
            ledger.phases.remove(job);
            ledger.asked.remove(job);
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

    /// The account is `current` now: runs, transcripts and keywords of every other one are closed
    /// off, in memory only, so this waits for no disk. A ledger that changed is to be saved
    /// ([`Self::flush`]).
    pub fn account_changed(&self, current: AccountEpoch) -> Fenced {
        let fenced = self.ledger().freeze(current);
        self.video().account_changed(current);
        self.keywords().account_changed(current);
        fenced
    }

    /// [`Self::account_changed`], saved at once.
    pub(crate) fn fence(&self, current: AccountEpoch, storage: &dyn CloudStoragePorts) -> Fenced {
        let fenced = self.account_changed(current);
        if fenced.changed {
            self.persist_best_effort(storage);
        }
        fenced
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
        let current = ctx.account.current_epoch();
        self.fence(current, ctx.storage);
        let run = self.run(request_id).ok_or(DomainError::UnknownRequest)?;
        if run.is_frozen() { Err(DomainError::StaleEpoch) } else { Ok((current, run)) }
    }

    fn settle_answer(
        &self,
        request: &DirectCloudHttpRequest,
        answer: Result<CloudAnswer, MutationFailure<CloudFailure>>,
        ctx: &CloudContext<'_>,
    ) -> Result<DispatchOutcome, DomainError> {
        let request_id = request.request_id().clone();
        if ctx.account.current_epoch() != request.epoch() {
            let job = match &answer {
                Ok(CloudAnswer::Accepted { job }) => Some(job.clone()),
                _ => None,
            };
            self.freeze_late(&request_id, job, ctx.storage)?;
            return Ok(DispatchOutcome::DiscardedStaleEpoch { request_id });
        }
        match answer {
            Ok(CloudAnswer::Accepted { job }) => {
                let accepted_at = ctx.clock.now_utc();
                self.set_state(&request_id, PendingState::Accepted { job: job.clone(), accepted_at }, ctx.storage)?;
                Ok(DispatchOutcome::Accepted { request_id, job })
            }
            Ok(CloudAnswer::Body(body)) => {
                self.remove(&request_id, ctx.storage)?;
                Ok(DispatchOutcome::Answered { request_id, body })
            }
            Err(MutationFailure::Definite { error }) => {
                self.remove(&request_id, ctx.storage)?;
                Ok(DispatchOutcome::Refused { request_id, failure: error })
            }
            Err(MutationFailure::Ambiguous { cause, .. }) => {
                if self.run(&request_id).is_none() {
                    // A free read: nothing was charged and there is nothing to look up.
                    return Ok(DispatchOutcome::Unconfirmed { request_id, cause });
                }
                let finding = if ctx.transport.looks_up_requests() {
                    ctx.transport.reconcile_by_request_id(request.epoch(), &request_id)
                } else {
                    ReconcileFinding::Unreachable { cause }
                };
                self.apply_finding(&request_id, request.epoch(), finding, ctx)
            }
        }
    }

    fn apply_finding(
        &self,
        request_id: &RequestId,
        epoch: AccountEpoch,
        finding: ReconcileFinding,
        ctx: &CloudContext<'_>,
    ) -> Result<DispatchOutcome, DomainError> {
        let request_id = request_id.clone();
        if ctx.account.current_epoch() != epoch {
            let job = match &finding {
                ReconcileFinding::Received { job } => job.clone(),
                _ => None,
            };
            self.freeze_late(&request_id, job, ctx.storage)?;
            return Ok(DispatchOutcome::DiscardedStaleEpoch { request_id });
        }
        match finding {
            ReconcileFinding::Received { job: Some(job) } => {
                let accepted_at = ctx.clock.now_utc();
                self.set_state(&request_id, PendingState::Accepted { job: job.clone(), accepted_at }, ctx.storage)?;
                Ok(DispatchOutcome::Accepted { request_id, job })
            }
            ReconcileFinding::Received { job: None } => {
                self.remove(&request_id, ctx.storage)?;
                Ok(DispatchOutcome::ReceivedWithoutResult { request_id })
            }
            ReconcileFinding::NotReceived => {
                self.set_state(&request_id, PendingState::NotReceived, ctx.storage)?;
                Ok(DispatchOutcome::NotReceived { request_id })
            }
            ReconcileFinding::Unreachable { cause } => {
                self.set_state(&request_id, PendingState::Unconfirmed { cause }, ctx.storage)?;
                Ok(DispatchOutcome::Unconfirmed { request_id, cause })
            }
        }
    }

    /// An answer that arrived after the account changed: the run is frozen and learns its job, so
    /// the record says what the earlier account started. The change may have frozen it already.
    fn freeze_late(
        &self,
        request_id: &RequestId,
        job: Option<CloudJobId>,
        storage: &dyn CloudStoragePorts,
    ) -> Result<(), DomainError> {
        let known = self.run(request_id).and_then(|run| run.job().cloned());
        self.set_state(request_id, PendingState::Frozen { job: job.or(known) }, storage)
    }

    fn replace_state(&self, request_id: &RequestId, state: PendingState) {
        let mut ledger = self.ledger();
        if let Some(index) = ledger.position(request_id) {
            ledger.document.runs[index].state = state;
        }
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
            // An account change that came in between froze the run: it learns its job, no more.
            let frozen = ledger.document.runs[index].is_frozen();
            ledger.document.runs[index].state =
                if frozen { PendingState::Frozen { job: state.job().cloned() } } else { state };
        }
        self.persist_best_effort(storage);
        Ok(())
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
