//! A video question an engine's tool call asks step by step (`codepuppy.video.understand`): it
//! starts one about a clip its media service cut, asks how far it is and may stop it.
//!
//! The request id of the ledgered run is the one the call is given, so it is found again after a
//! restart, and so is its answer: what a job that ended was asked stays on record, and an answer
//! that is not in memory any more is read from the job again, which is free. Calls that ask the same
//! about the same clip share one job, which is stopped when the last of them gives up. A call only
//! hears about what it asked itself, under the account it asked with.

use codepuppy_contracts::entities::{AccountId, CloudJobId, RequestId};
use codepuppy_contracts::primitives::Sha256Digest;
use serde::{Deserialize, Serialize};

use super::video::{SourceRange, VideoAnswer, VideoSource, VideoTranscript};
use crate::DomainError;
use crate::activity::JobPhase;
use crate::jobs::{
    CloudContext, CloudFailure, CloudJobService, DispatchOutcome, Ledger, PendingRun, PendingRunsDocument, PendingState,
};
use crate::tools::{CloudRequestPlanner, CloudToolCall};

/// How long a job is left alone before a call that waits for it asks the cloud about it again.
const ASK_AGAIN_NANOS: u64 = 1_000_000_000;

/// Someone who waits for the answer to a video question.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VideoAsk {
    /// The digest of the tool call that asks; `None` for the application itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller: Option<Sha256Digest>,
    /// It wants no answer any more.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gave_up: bool,
}

impl VideoAsk {
    pub(crate) const fn of(caller: Option<Sha256Digest>) -> Self {
        Self { caller, gave_up: false }
    }
}

/// A video question whose job ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EndedVideo {
    pub request_id: RequestId,
    /// Whose it is.
    pub account: AccountId,
    pub job: CloudJobId,
    pub video: VideoSource,
    /// Digest of the question.
    pub body_digest: Sha256Digest,
    pub asked_by: Vec<VideoAsk>,
    /// Why there is no answer; `None` when the job has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
}

/// What a video question is: whose, about which footage, and the digest of what is asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Question {
    pub account: AccountId,
    pub video: VideoSource,
    pub body_digest: Sha256Digest,
}

impl Question {
    pub fn of(account: &AccountId, call: &CloudToolCall) -> Option<Self> {
        let body_digest = Sha256Digest::hash_bytes(&call.body);
        Some(Self { account: account.clone(), video: call.video?, body_digest })
    }

    /// `call` as the account that is signed in asks it.
    pub fn now(call: &CloudToolCall, ctx: &CloudContext<'_>) -> Result<Self, DomainError> {
        let account = ctx.account.current().id.ok_or(DomainError::Refused(CloudFailure::Unauthorized))?;
        Self::of(&account, call).ok_or(DomainError::InvalidCall)
    }

    /// Whether `run` asks it and may still have an answer.
    pub fn is_run(&self, run: &PendingRun) -> bool {
        !run.is_lost() && self.is_asked_by(run)
    }

    fn is_asked_by(&self, run: &PendingRun) -> bool {
        (&run.account, run.video, run.body_digest) == (&self.account, Some(self.video), self.body_digest)
    }

    pub fn is_answered(&self, ended: &EndedVideo) -> bool {
        ended.failure.is_none()
            && (&ended.account, ended.video, ended.body_digest) == (&self.account, self.video, self.body_digest)
    }

    /// Whether asking it again would pay a second time: a run asks it, or it was answered.
    pub fn is_on_record(&self, document: &PendingRunsDocument) -> bool {
        document.runs.iter().any(|run| self.is_run(run)) || document.ended.iter().any(|ended| self.is_answered(ended))
    }
}

/// How far a video question is for the call that asked it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VideoState {
    /// It is on its way to the cloud with the footage `clip`, sent by this call or by another one that asks the same.
    Sending { clip: Sha256Digest },
    /// The answer to sending it was lost. It is only looked up, never sent again.
    Unconfirmed,
    /// The cloud never received it. Starting it again sends it as it was.
    NotReceived,
    /// `job` works on it, or has an answer that is still to be read.
    Running { job: CloudJobId, phase: Option<JobPhase> },
    Answered {
        transcript: VideoTranscript,
        range: SourceRange,
        job: CloudJobId,
        /// Another call had asked for it, so this one cost nothing.
        cached: bool,
    },
    /// The job ended without an answer, for the reason the cloud gave.
    Failed { code: String },
    /// The call gave it up.
    Cancelled,
}

/// A video question as the call that asked it sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoStanding {
    /// Finds the question again, also after a restart.
    pub request_id: RequestId,
    pub state: VideoState,
}

impl VideoStanding {
    /// Projects a domain [`VideoStanding`] into the engine tool result for `gives_up` (`Cancel`)
    /// under a transport with `looks_up` request-id reconciliation.
    pub fn into_tool_result(self, gives_up: bool, looks_up: bool) -> Result<Self, VideoFailure> {
        match self.state {
            VideoState::Unconfirmed if !looks_up => Err(VideoFailure::OutcomeUnknown),
            VideoState::NotReceived => Err(VideoFailure::Unavailable),
            VideoState::Failed { code } if code == VideoFailure::Cancelled.code() => Err(VideoFailure::Cancelled),
            VideoState::Failed { code } => Err(VideoFailure::Cloud(code)),
            VideoState::Cancelled if !gives_up => Err(VideoFailure::Cancelled),
            _ => Ok(self),
        }
    }
}

impl CloudToolCall {
    /// Builds a validated cut-clip video question call, refusing empty questions or invalid cuts.
    pub fn cut_video_question(
        question: &str,
        model: Option<&str>,
        clip: &[u8],
        range: SourceRange,
    ) -> Result<Self, VideoFailure> {
        if question.is_empty() {
            return Err(VideoFailure::InvalidRequest("question must not be empty"));
        }
        Self::video_question(question, model)
            .with_cut(clip, range)
            .map_err(|refusal| VideoFailure::InvalidRequest(refusal.message))
    }
}

/// A clip the media service of the app cut out of a video, as the engine names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CutClip {
    /// Where it is below the folder of that service.
    pub path: String,
    pub digest: Sha256Digest,
    pub byte_size: u64,
}

/// What an engine's tool call wants of a video question.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VideoAction {
    Start {
        question: String,
        model: Option<String>,
        clip: CutClip,
        /// The part of the source video `clip` was cut from.
        range: SourceRange,
    },
    Query(RequestId),
    Cancel(RequestId),
}

impl VideoAction {
    /// Whether it takes footage to the cloud, which takes a while.
    pub const fn sends(&self) -> bool {
        matches!(self, Self::Start { .. })
    }
}

/// Why a call gets no answer to its video question.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum VideoFailure {
    #[error("the cloud cannot be reached now; nothing was charged for this")]
    Unavailable,
    #[error("nobody is signed in, or the question is not one this call asked")]
    Unauthorized,
    #[error("the account changed since the question was asked")]
    AccountChanged,
    #[error("{0}")]
    InvalidRequest(&'static str),
    #[error("the clip must be a file inside the folder of the media service")]
    ClipOutside,
    #[error("the clip is not the file that was cut any more")]
    ClipChanged,
    #[error("the clip is larger than the cloud takes; ask about a shorter part")]
    ClipTooLarge,
    #[error("the cloud did not answer and may have charged this question; it is not sent again")]
    OutcomeUnknown,
    #[error("the question was cancelled")]
    Cancelled,
    #[error("the cloud answer does not match its contract")]
    ContractIncompatible,
    /// Refused, or failed in the cloud, with the code it gave.
    #[error("the cloud refused or failed the question: {0}")]
    Cloud(String),
    #[error("the question could not be asked: {0}")]
    Failed(String),
}

impl VideoFailure {
    /// The code an engine is told: `[a-z][a-z0-9_-]+`.
    pub fn code(&self) -> &str {
        match self {
            Self::Unavailable => "unavailable",
            Self::Unauthorized => "unauthorized",
            Self::AccountChanged => "account-changed",
            Self::InvalidRequest(_) => "video_request_invalid",
            Self::ClipOutside => "upload-path-invalid",
            Self::ClipChanged => "snapshot-changed",
            Self::ClipTooLarge => "video_input_exceeds_upstream",
            Self::OutcomeUnknown => "outcome-unknown",
            Self::Cancelled => "cancelled",
            Self::ContractIncompatible => "contract-incompatible",
            Self::Cloud(code) if is_code(code) => code,
            Self::Cloud(_) | Self::Failed(_) => FAILED,
        }
    }
}

/// The code of a failure the cloud gave none for.
const FAILED: &str = "cloud_failed";

fn is_code(code: &str) -> bool {
    let mut bytes = code.bytes();
    bytes.next().is_some_and(|first| first.is_ascii_lowercase())
        && code.len() > 1
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-'))
}

impl From<CloudFailure> for VideoFailure {
    fn from(refusal: CloudFailure) -> Self {
        let code = match refusal {
            CloudFailure::Unauthorized => return Self::Unauthorized,
            CloudFailure::ContractIncompatible => return Self::ContractIncompatible,
            CloudFailure::PaymentRequired { .. } => "payment-required",
            CloudFailure::Forbidden => "forbidden",
            CloudFailure::RateLimited => "rate-limited",
            CloudFailure::NotFound => "not-found",
            CloudFailure::Conflict => "conflict",
            CloudFailure::InvalidRequest { code } => return Self::Cloud(code.unwrap_or_else(|| FAILED.to_owned())),
        };
        Self::Cloud(code.to_owned())
    }
}

impl From<DomainError> for VideoFailure {
    fn from(error: DomainError) -> Self {
        match error {
            DomainError::Refused(refusal) => refusal.into(),
            DomainError::StaleEpoch => Self::AccountChanged,
            DomainError::UnknownRequest => Self::Unauthorized,
            // Nothing is sent that could not be put on record first.
            DomainError::Unreachable | DomainError::Storage(_) | DomainError::StorageUnconfirmed => Self::Unavailable,
            DomainError::UploadChanged => Self::ClipChanged,
            DomainError::ContractIncompatible => Self::ContractIncompatible,
            DomainError::Payload(_) => Self::InvalidRequest("the question is too long"),
            DomainError::InvalidCall => Self::InvalidRequest("the question does not carry what it needs"),
            error => Self::Failed(error.to_string()),
        }
    }
}

/// Why a job ended without an answer (`result.failure_code` of a failed video job).
pub(crate) fn failure_code(phase: JobPhase, result: Option<&[u8]>) -> String {
    #[derive(Deserialize)]
    struct Failure {
        failure_code: String,
    }
    if phase == JobPhase::Cancelled {
        return String::from("cancelled");
    }
    let failure = result.and_then(|result| serde_json::from_slice::<Failure>(result).ok());
    failure.map_or_else(|| FAILED.to_owned(), |failure| failure.failure_code)
}

impl Ledger {
    /// The question `run` leaves the record without an answer. Whoever waits for it may have been told that it goes, and
    /// hears `why` by its id from the moment it is not found any more; without one, what was said before counts.
    pub(crate) fn came_to_nothing(&mut self, run: &PendingRun, why: Option<VideoFailure>) {
        if run.video.is_none() {
            return;
        }
        for caller in run.asked_by.iter().filter(|ask| !ask.gave_up).filter_map(|ask| ask.caller) {
            let heard = self.unheard.entry((run.request_id.clone(), caller));
            let code = why.as_ref().unwrap_or(&VideoFailure::Unavailable).code().to_owned();
            if why.is_some() {
                heard.insert_entry(code);
            } else {
                heard.or_insert(code);
            }
        }
    }
}

impl CloudJobService {
    /// Asks the question `call` about `clip` for `caller`, the way [`Self::ask_video`] does. A question
    /// that was asked before is joined, wherever it is by now. `caller` gets a request id only once it
    /// is on record as one that waits for it: after a restart the id finds nothing otherwise.
    pub fn start_video(
        &self,
        caller: Sha256Digest,
        call: &CloudToolCall,
        clip: &[u8],
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<VideoStanding, DomainError> {
        let question = Question::now(call, ctx)?;
        let is_lost_to = |run: &PendingRun| {
            run.is_lost() && question.is_asked_by(run) && run.asked_by.iter().any(|ask| ask.caller == Some(caller))
        };
        if let Some(lost) = self.runs().into_iter().find(is_lost_to) {
            // This very call paid for it, and does not pay a second time.
            return self.video_standing(caller, &lost.request_id, ctx);
        }
        let asked = self.ask(Some(caller), call, clip, planner, ctx);
        if let Some(request_id) = self.is_left_by(&question, caller) {
            // While its footage went. The job it has by now is nobody's, unless another call waits for it.
            return self.cancel_video(caller, &request_id, planner, ctx);
        }
        match asked {
            Ok(VideoAnswer::Open(DispatchOutcome::Refused { failure, .. })) => {
                return Err(DomainError::Refused(failure));
            }
            Ok(VideoAnswer::Open(DispatchOutcome::NotReceived { request_id })) => {
                if let Some(joined) = self.join(&question, Some(caller), ctx)? {
                    return self.video_standing(caller, &joined, ctx);
                }
                return Ok(VideoStanding { request_id, state: VideoState::NotReceived });
            }
            Ok(VideoAnswer::Open(DispatchOutcome::DiscardedStaleEpoch { .. })) => return Err(DomainError::StaleEpoch),
            Ok(VideoAnswer::Open(DispatchOutcome::CancelledBeforeSend)) => {
                return Ok(VideoStanding { request_id: ctx.ids.mint_request_id()?, state: VideoState::Cancelled });
            }
            Ok(VideoAnswer::Open(DispatchOutcome::Answered { .. } | DispatchOutcome::ReceivedWithoutResult { .. })) => {
                return Err(DomainError::ContractIncompatible);
            }
            // Another call that asks the same sends it, or looks it up, right now.
            Ok(_) | Err(DomainError::InvalidState) => {}
            Err(error) => return Err(error),
        }
        let request_id = self.join(&question, Some(caller), ctx)?.ok_or(DomainError::UnknownRequest)?;
        self.video_standing(caller, &request_id, ctx)
    }

    /// The question of `caller` that is on its way to the cloud now. Its footage takes a while, and whoever asked can be
    /// told meanwhile that it goes: [`Self::follow_video`] says how it went on, also when nothing is left of it.
    pub fn video_on_its_way(&self, caller: Sha256Digest) -> Option<VideoStanding> {
        let ledger = self.ledger();
        let waits = |run: &&PendingRun| run.asked_by.iter().any(|ask| ask.caller == Some(caller) && !ask.gave_up);
        let run = ledger.document.runs.iter().filter(waits).find(|run| ledger.busy.contains(&run.request_id))?;
        Some(VideoStanding {
            request_id: run.request_id.clone(),
            state: VideoState::Sending { clip: run.video?.digest },
        })
    }

    /// The request of `question` that `caller` waited for and does no more.
    fn is_left_by(&self, question: &Question, caller: Sha256Digest) -> Option<RequestId> {
        let ledger = self.ledger();
        let run = ledger.document.runs.iter().find(|run| question.is_run(run))?;
        let has_left = run.asked_by.iter().any(|ask| ask.caller == Some(caller) && ask.gave_up);
        has_left.then(|| run.request_id.clone())
    }

    /// The cloud, or the way to it, said no to the request `request_id`, which is on record for now: `why`, or nobody was
    /// there.
    pub(crate) fn is_refused(&self, request_id: &RequestId, why: Option<&CloudFailure>) {
        let mut ledger = self.ledger();
        if let Some(run) = ledger.document.runs.iter().find(|run| run.request_id == *request_id).cloned() {
            ledger.came_to_nothing(&run, why.cloned().map(VideoFailure::from));
        }
    }

    /// How far the question `request_id` of `caller` is. The cloud is asked where that can have
    /// changed; one that does not answer changes nothing, because the job goes on without it.
    pub fn follow_video(
        &self,
        caller: Sha256Digest,
        request_id: &RequestId,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<VideoStanding, DomainError> {
        let standing = self.video_standing(caller, request_id, ctx)?;
        let heard = match &standing.state {
            VideoState::Unconfirmed => self.reconcile(request_id, ctx).map(drop),
            VideoState::Running { job, .. } if self.is_due(job, ctx) => self.query(job, planner, ctx).map(drop),
            _ => return Ok(standing),
        };
        match heard {
            Ok(())
            | Err(
                DomainError::Unreachable
                | DomainError::Refused(CloudFailure::RateLimited)
                // Another call looks it up right now.
                | DomainError::InvalidState,
            ) => self.video_standing(caller, request_id, ctx),
            Err(error) => Err(error),
        }
    }

    /// `caller` wants no answer to its question `request_id` any more. With the last call that waits
    /// for it, its job is stopped. That is on record first: a cloud that does not hear of it now is
    /// told later ([`Self::unwanted`]).
    pub fn cancel_video(
        &self,
        caller: Sha256Digest,
        request_id: &RequestId,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<VideoStanding, DomainError> {
        self.video_standing(caller, request_id, ctx)?;
        if self.ledger().unheard.remove(&(request_id.clone(), caller)).is_some() {
            return Ok(VideoStanding { request_id: request_id.clone(), state: VideoState::Cancelled });
        }
        if let Some(job) = self.give_up(caller, request_id, ctx) {
            self.stop(&job, planner, ctx).ok();
        }
        self.video_standing(caller, request_id, ctx)
    }

    /// Adds `caller` to those who wait for the answer to `question`, if it was asked before. Returns
    /// the request that asks it. A call that cannot be put on record does not wait for it, and the
    /// others go on as before. The application itself needs no id to find a question again, so it
    /// waits either way.
    pub(crate) fn join(
        &self,
        question: &Question,
        caller: Option<Sha256Digest>,
        ctx: &CloudContext<'_>,
    ) -> Result<Option<RequestId>, DomainError> {
        let (request_id, before) = {
            let mut ledger = self.ledger();
            let document = &mut ledger.document;
            let found = match document.runs.iter_mut().find(|run| question.is_run(run)) {
                Some(run) => Some((&run.request_id, &mut run.asked_by)),
                None => {
                    let ended = document.ended.iter_mut().rev().find(|ended| question.is_answered(ended));
                    ended.map(|ended| (&ended.request_id, &mut ended.asked_by))
                }
            };
            let Some((request_id, asked_by)) = found else { return Ok(None) };
            let before = match asked_by.iter_mut().find(|ask| ask.caller == caller) {
                Some(ask) if !ask.gave_up => {
                    let id = request_id.clone();
                    drop(ledger);
                    self.flush_best_effort(ctx.storage);
                    return Ok(Some(id));
                }
                Some(ask) => Some(std::mem::replace(ask, VideoAsk::of(caller))),
                None => {
                    asked_by.push(VideoAsk::of(caller));
                    None
                }
            };
            (request_id.clone(), before)
        };
        match self.persist(ctx.storage) {
            Err(error) if caller.is_some() => {
                self.leave_as(&request_id, caller, before);
                Err(error)
            }
            _ => Ok(Some(request_id)),
        }
    }

    /// Puts back what was known of `caller` as one that waits for `request_id`, whose job may have ended
    /// meanwhile: `None` when it did not.
    fn leave_as(&self, request_id: &RequestId, caller: Option<Sha256Digest>, before: Option<VideoAsk>) {
        let document = &mut self.ledger().document;
        let runs = document.runs.iter_mut().map(|run| (&run.request_id, &mut run.asked_by));
        let ended = document.ended.iter_mut().map(|ended| (&ended.request_id, &mut ended.asked_by));
        for (_, asked_by) in runs.chain(ended).filter(|(id, _)| *id == request_id) {
            match before {
                Some(before) => asked_by.iter_mut().filter(|ask| ask.caller == caller).for_each(|ask| *ask = before),
                None => asked_by.retain(|ask| ask.caller != caller),
            }
        }
    }

    /// Records that `caller` gave up `request_id`. Returns its job when nobody waits for that any more.
    fn give_up(&self, caller: Sha256Digest, request_id: &RequestId, ctx: &CloudContext<'_>) -> Option<CloudJobId> {
        let leave = |asked_by: &mut Vec<VideoAsk>| {
            for ask in asked_by.iter_mut().filter(|ask| ask.caller == Some(caller)) {
                ask.gave_up = true;
            }
            asked_by.iter().all(|ask| ask.gave_up)
        };
        let job = {
            let document = &mut self.ledger().document;
            if let Some(run) = document.runs.iter_mut().find(|run| run.request_id == *request_id) {
                leave(&mut run.asked_by).then(|| run.job().cloned()).flatten()
            } else {
                if let Some(ended) = document.ended.iter_mut().find(|ended| ended.request_id == *request_id) {
                    leave(&mut ended.asked_by);
                }
                None
            }
        };
        self.persist_best_effort(ctx.storage);
        job
    }

    /// Whether `job` was not asked about just now. If so, it is now.
    fn is_due(&self, job: &CloudJobId, ctx: &CloudContext<'_>) -> bool {
        let now = ctx.clock.monotonic();
        let mut ledger = self.ledger();
        let due = ledger.asked.get(job).is_none_or(|at| now.saturating_elapsed_since(*at) >= ASK_AGAIN_NANOS);
        if due {
            ledger.asked.insert(job.clone(), now);
        }
        due
    }

    /// How far `request_id` is, as far as this machine knows. Somebody else's is as unknown as none.
    fn video_standing(
        &self,
        caller: Sha256Digest,
        request_id: &RequestId,
        ctx: &CloudContext<'_>,
    ) -> Result<VideoStanding, DomainError> {
        let now = ctx.account.current();
        // `None` for a call that did not ask it, otherwise whether it gave up.
        let gave_up = |asked_by: &[VideoAsk]| {
            asked_by
                .iter()
                .find(|ask| ask.caller == Some(caller))
                .map(|ask| ask.gave_up)
                .ok_or(DomainError::UnknownRequest)
        };
        let standing = |state| Ok(VideoStanding { request_id: request_id.clone(), state });
        let ended = {
            let ledger = self.ledger();
            if let Some(run) = ledger.document.runs.iter().find(|run| run.request_id == *request_id) {
                let gave_up = gave_up(&run.asked_by)?;
                if !now.is(&run.account) {
                    return Err(DomainError::StaleEpoch);
                }
                let on_its_way = run.video.filter(|_| ledger.busy.contains(request_id));
                return standing(match (&run.state, on_its_way) {
                    _ if gave_up => VideoState::Cancelled,
                    _ if run.is_lost() => {
                        VideoState::Failed { code: VideoFailure::from(CloudFailure::NotFound).code().to_owned() }
                    }
                    (PendingState::Accepted { job, .. }, _) => {
                        VideoState::Running { job: job.clone(), phase: ledger.phases.get(job).copied() }
                    }
                    (_, Some(video)) => VideoState::Sending { clip: video.digest },
                    (PendingState::NotReceived, _) => VideoState::NotReceived,
                    _ => VideoState::Unconfirmed,
                });
            }
            if let Some(code) = ledger.unheard.get(&(request_id.clone(), caller)) {
                return standing(VideoState::Failed { code: code.clone() });
            }
            let ended = ledger.document.ended.iter().find(|ended| ended.request_id == *request_id);
            ended.cloned().ok_or(DomainError::UnknownRequest)?
        };
        if gave_up(&ended.asked_by)? {
            return standing(VideoState::Cancelled);
        }
        if !now.is(&ended.account) {
            return Err(DomainError::StaleEpoch);
        }
        if let Some(code) = ended.failure {
            return standing(VideoState::Failed { code });
        }
        let kept = self.video().answer(&ended.account, &ended.video, Some(ended.body_digest)).cloned();
        standing(match kept {
            Some(transcript) => VideoState::Answered {
                transcript,
                range: ended.video.range,
                job: ended.job,
                cached: ended.asked_by.first().is_some_and(|first| first.caller != Some(caller)),
            },
            None => VideoState::Running { job: ended.job, phase: Some(JobPhase::Completed) },
        })
    }
}
