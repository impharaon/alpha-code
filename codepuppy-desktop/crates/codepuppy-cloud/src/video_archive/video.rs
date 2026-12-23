//! Video understanding recovery (writer `video-cloud-recovery`). An in-flight video job is a
//! ledgered run carrying its [`VideoSource`]; after a restart it is resumed by
//! `(AccountEpoch, Sha256Digest, CloudJobId)` instead of being dispatched again. A request whose
//! outcome is unknown is looked up by its request id, never replaced by a new billable request;
//! only one the cloud confirmed it never received is resent, with the same request id and
//! idempotency key. Finished transcripts are cached per account epoch by source digest, range and
//! question, so asking the same about the same footage again reuses the answer rather than paying
//! for it twice, and one account's transcripts are never served to another.

use std::collections::{BTreeMap, VecDeque};

use codepuppy_contracts::entities::{AccountEpoch, CloudJobId, RequestId};
use codepuppy_contracts::primitives::Sha256Digest;
use serde::{Deserialize, Serialize};

use crate::DomainError;
use crate::jobs::{CloudContext, CloudFailure, CloudJobService, DispatchOutcome, PendingRun, PendingState};
use crate::tools::{CloudRequestPlanner, CloudToolCall, FirstPartyCloudTool, IdempotencyKey};

use super::request::Question;

/// A half-open range of the source video in milliseconds; `start_ms < end_ms`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "RawRange", into = "RawRange")]
pub struct SourceRange {
    start_ms: u64,
    end_ms: u64,
}

#[derive(Serialize, Deserialize)]
struct RawRange {
    start_ms: u64,
    end_ms: u64,
}

impl SourceRange {
    pub fn new(start_ms: u64, end_ms: u64) -> Result<Self, DomainError> {
        if start_ms < end_ms { Ok(Self { start_ms, end_ms }) } else { Err(DomainError::InvalidCall) }
    }

    pub const fn start_ms(&self) -> u64 {
        self.start_ms
    }

    pub const fn end_ms(&self) -> u64 {
        self.end_ms
    }
}

impl TryFrom<RawRange> for SourceRange {
    type Error = DomainError;
    fn try_from(value: RawRange) -> Result<Self, Self::Error> {
        Self::new(value.start_ms, value.end_ms)
    }
}

impl From<SourceRange> for RawRange {
    fn from(value: SourceRange) -> Self {
        Self { start_ms: value.start_ms, end_ms: value.end_ms }
    }
}

/// Largest clip the cloud takes (`upload_media_bytes_exclusive` of `VideoModelsV1`, less one).
pub const MAX_CLIP_BYTES: u64 = 99_737_335;

/// A clip on this computer as the caller of a video question named it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipRequest {
    pub path: String,
    /// The part the question is about; without one, all of it.
    pub range: Option<SourceRange>,
}

/// Which footage a video question is about: the local file's digest and the asked range.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoSource {
    pub digest: Sha256Digest,
    pub range: SourceRange,
}

/// A finished answer about a video range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoTranscript {
    pub model: String,
    pub model_revision: String,
    pub text: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// What to do for a video question.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VideoPlan {
    /// The same footage was already answered.
    UseCached(VideoTranscript),
    /// A job for the same footage is already running under this account; follow it.
    AttachInflight { job: CloudJobId },
    /// A request for the same footage under this account was ledgered but its outcome is
    /// unknown. Look it up read-only by its request id; no new request is minted for it.
    ReconcileByRequestId { request_id: RequestId, idempotency_key: IdempotencyKey },
    /// The cloud confirmed it never received the earlier request for the same footage. It may
    /// be resent, on the user's request, with the same request id and idempotency key.
    ResendNotReceived { request_id: RequestId, idempotency_key: IdempotencyKey },
    /// Nothing known; dispatch a new job.
    Dispatch,
}

/// A video job of the current account that survived a restart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResumableVideoJob {
    pub request_id: RequestId,
    pub job: CloudJobId,
    pub source: VideoSource,
}

/// How a video question was answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VideoAnswer {
    /// The answer is known; nothing was sent for it now.
    Transcript(VideoTranscript),
    /// A job works on it; its answer arrives with the job's status.
    Running { job: CloudJobId },
    /// Anything else the submission, the lookup or the resend ended with.
    Open(DispatchOutcome),
}

/// `VideoUnderstandingResultV1`, whose answer is `text`, or `VideoJobResultV1`, the result of a
/// job, whose answer is its `response` (POSTEL_READ: unknown fields are ignored).
#[derive(Deserialize)]
struct VideoResultWire {
    schema_version: u32,
    model: String,
    model_revision: String,
    source_range: SourceRange,
    usage: VideoUsageWire,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    response: Option<VideoResponseWire>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum VideoResponseWire {
    Inline { text: String },
    Artifact { artifact_id: String },
}

#[derive(Deserialize)]
struct VideoUsageWire {
    input_tokens: u64,
    output_tokens: u64,
}

/// Decodes a video result and checks it answers `range`.
pub fn decode_video_result(bytes: &[u8], range: SourceRange) -> Result<VideoTranscript, DomainError> {
    let wire: VideoResultWire = serde_json::from_slice(bytes).map_err(|_| DomainError::ContractIncompatible)?;
    if wire.schema_version != 1 || wire.source_range != range {
        return Err(DomainError::ContractIncompatible);
    }
    let text = match (wire.text, wire.response) {
        (Some(text), None) | (None, Some(VideoResponseWire::Inline { text })) => text,
        (None, Some(VideoResponseWire::Artifact { artifact_id })) => {
            return Err(DomainError::ResultInArtifact { artifact_id });
        }
        _ => return Err(DomainError::ContractIncompatible),
    };
    Ok(VideoTranscript {
        model: wire.model,
        model_revision: wire.model_revision,
        text,
        input_tokens: wire.usage.input_tokens,
        output_tokens: wire.usage.output_tokens,
    })
}

/// A cached transcript belongs to the account epoch that paid for it, and to the request it answers.
type CacheKey = (AccountEpoch, VideoSource, Sha256Digest);

/// Video recovery state: the transcript cache. In-flight jobs live in the ledger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoCloudRecovery {
    transcripts: BTreeMap<CacheKey, VideoTranscript>,
    order: VecDeque<CacheKey>,
    capacity: usize,
}

impl VideoCloudRecovery {
    /// A cache keeping at most `capacity` transcripts, oldest evicted first.
    pub fn new(capacity: usize) -> Self {
        Self { transcripts: BTreeMap::new(), order: VecDeque::new(), capacity: capacity.max(1) }
    }

    /// The transcript `epoch`'s account paid for, if it is still cached.
    pub fn cached(&self, epoch: AccountEpoch, source: &VideoSource) -> Option<&VideoTranscript> {
        self.answer(epoch, source, None)
    }

    /// The transcript for the request whose body has the digest `asked`; for any one without it.
    pub(crate) fn answer(
        &self,
        epoch: AccountEpoch,
        source: &VideoSource,
        asked: Option<Sha256Digest>,
    ) -> Option<&VideoTranscript> {
        let mut kept = self.transcripts.iter();
        kept.find(|((owner, of, body), _)| (*owner, of) == (epoch, source) && asked.is_none_or(|asked| asked == *body))
            .map(|(_, transcript)| transcript)
    }

    /// The account changed to `epoch`: transcripts of every other epoch are dropped.
    pub fn account_changed(&mut self, epoch: AccountEpoch) {
        self.transcripts.retain(|(owner, ..), _| *owner == epoch);
        self.order.retain(|(owner, ..)| *owner == epoch);
    }

    /// Decides how to answer a question about `source` under `epoch`. A ledgered request for the
    /// same footage is always followed: an accepted job is attached, an unknown outcome is looked
    /// up and a request the cloud never received is resent as it was. Only footage with no run of
    /// this account is dispatched anew.
    pub fn plan(&self, jobs: &CloudJobService, epoch: AccountEpoch, source: &VideoSource) -> VideoPlan {
        self.plan_for(jobs, epoch, source, None)
    }

    /// [`Self::plan`] for the request whose body has the digest `asked`: another question about the
    /// same footage has an answer of its own.
    fn plan_for(
        &self,
        jobs: &CloudJobService,
        epoch: AccountEpoch,
        source: &VideoSource,
        asked: Option<Sha256Digest>,
    ) -> VideoPlan {
        if let Some(transcript) = self.answer(epoch, source, asked) {
            return VideoPlan::UseCached(transcript.clone());
        }
        let runs: Vec<PendingRun> = jobs
            .runs()
            .into_iter()
            .filter(|run| run.epoch == epoch && run.tool == FirstPartyCloudTool::VideoUnderstand)
            .filter(|run| run.video.as_ref() == Some(source) && asked.is_none_or(|asked| asked == run.body_digest))
            .collect();
        let accepted = runs.iter().find_map(|run| match &run.state {
            PendingState::Accepted { job, .. } => Some(VideoPlan::AttachInflight { job: job.clone() }),
            _ => None,
        });
        let unknown = || {
            runs.iter().find_map(|run| match run.state {
                PendingState::PreCommitted | PendingState::Unconfirmed { .. } => {
                    Some(VideoPlan::ReconcileByRequestId {
                        request_id: run.request_id.clone(),
                        idempotency_key: run.idempotency_key.clone(),
                    })
                }
                _ => None,
            })
        };
        let not_received = || {
            runs.iter().find_map(|run| match run.state {
                PendingState::NotReceived => Some(VideoPlan::ResendNotReceived {
                    request_id: run.request_id.clone(),
                    idempotency_key: run.idempotency_key.clone(),
                }),
                _ => None,
            })
        };
        accepted.or_else(unknown).or_else(not_received).unwrap_or(VideoPlan::Dispatch)
    }

    /// Accepted video jobs of `epoch`. Runs of earlier accounts are frozen and never listed.
    pub fn resumable(&self, jobs: &CloudJobService, epoch: AccountEpoch) -> Vec<ResumableVideoJob> {
        jobs.runs()
            .into_iter()
            .filter(|run| run.epoch == epoch && run.tool == FirstPartyCloudTool::VideoUnderstand)
            .filter_map(|run| match (run.state, run.video) {
                (PendingState::Accepted { job, .. }, Some(source)) => {
                    Some(ResumableVideoJob { request_id: run.request_id, job, source })
                }
                _ => None,
            })
            .collect()
    }

    /// Settles a finished video job: decodes its result against the run's range, caches the
    /// transcript and removes the run. A result that does not decode keeps the run.
    pub fn complete(
        &mut self,
        jobs: &CloudJobService,
        job: &CloudJobId,
        result: &[u8],
        ctx: &CloudContext<'_>,
    ) -> Result<VideoTranscript, DomainError> {
        let run = jobs.runs().into_iter().find(|run| run.job() == Some(job)).ok_or(DomainError::UnknownJob)?;
        let (epoch, source, asked) = (run.epoch, run.video.ok_or(DomainError::InvalidCall)?, run.body_digest);
        let transcript = decode_video_result(result, source.range)?;
        jobs.settle_job(job, ctx)?;
        self.keep(epoch, source, asked, transcript.clone());
        Ok(transcript)
    }

    /// Keeps the transcript `epoch`'s account paid for with the request whose body has the digest
    /// `asked`.
    pub(crate) fn keep(
        &mut self,
        epoch: AccountEpoch,
        source: VideoSource,
        asked: Sha256Digest,
        transcript: VideoTranscript,
    ) {
        let key: CacheKey = (epoch, source, asked);
        if self.transcripts.insert(key, transcript).is_none() {
            self.order.push_back(key);
        }
        while self.order.len() > self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.transcripts.remove(&oldest);
            }
        }
    }
}

impl CloudJobService {
    /// Answers a question about footage without ever paying twice for it: a kept transcript is
    /// served, a job that already runs is followed, a request whose outcome is unknown is looked
    /// up and one the cloud never received is sent again as it was. `clip` are the bytes the call
    /// uploads; they are checked against its digest before anything is sent.
    pub fn ask_video(
        &self,
        call: &CloudToolCall,
        clip: &[u8],
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<VideoAnswer, DomainError> {
        self.ask(None, call, clip, planner, ctx)
    }

    /// [`Self::ask_video`] for the tool call `caller`, or for the application itself.
    pub(crate) fn ask(
        &self,
        caller: Option<Sha256Digest>,
        call: &CloudToolCall,
        clip: &[u8],
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<VideoAnswer, DomainError> {
        let question = Question::of(ctx.account.current_epoch(), call).ok_or(DomainError::InvalidCall)?;
        let Question { epoch, video: source, body_digest: asked } = question;
        let upload = call.uploads.iter().find(|upload| upload.digest == source.digest);
        let verified = || upload.ok_or(DomainError::InvalidCall).and_then(|upload| upload.verify(clip));
        self.join(&question, caller, ctx)?;
        let known = || self.video().plan_for(self, epoch, &source, Some(asked));
        let mut plan = known();
        if plan == VideoPlan::Dispatch
            && let Some(job) = self.answered(&question)
        {
            // Answered before the application started: the job still has it, and reading it is free.
            match self.query(&job, planner, ctx) {
                Ok(_) => plan = known(),
                Err(DomainError::Refused(CloudFailure::NotFound)) => self.forget_ended(&job, ctx.storage),
                Err(error) => return Err(error),
            }
        }
        let outcome = match plan {
            VideoPlan::UseCached(transcript) => return Ok(VideoAnswer::Transcript(transcript)),
            VideoPlan::AttachInflight { job } => return Ok(VideoAnswer::Running { job }),
            VideoPlan::ReconcileByRequestId { request_id, .. } => self.reconcile(&request_id, ctx)?,
            VideoPlan::ResendNotReceived { request_id, .. } => {
                verified()?;
                self.resend_not_received(&request_id, call, planner, ctx)?
            }
            VideoPlan::Dispatch => {
                verified()?;
                match self.send_new(caller, call, planner, ctx) {
                    // Another call has asked the same since this one looked.
                    Err(DomainError::InvalidState) => match known() {
                        VideoPlan::UseCached(transcript) => return Ok(VideoAnswer::Transcript(transcript)),
                        VideoPlan::AttachInflight { job } => return Ok(VideoAnswer::Running { job }),
                        // It has ended, but its answer is not in memory: following the job reads it.
                        _ => {
                            let job = self.answered(&question).ok_or(DomainError::InvalidState)?;
                            return Ok(VideoAnswer::Running { job });
                        }
                    },
                    sent => sent?,
                }
            }
        };
        Ok(match outcome {
            DispatchOutcome::Accepted { job, .. } => VideoAnswer::Running { job },
            other => VideoAnswer::Open(other),
        })
    }

    /// The answer this account already has to `call`, a video question.
    pub fn answer_to(&self, epoch: AccountEpoch, call: &CloudToolCall) -> Option<VideoTranscript> {
        let asked = Sha256Digest::hash_bytes(&call.body);
        self.video().answer(epoch, call.video.as_ref()?, Some(asked)).cloned()
    }

    /// The transcript of `source` this account already has.
    pub fn transcript(&self, epoch: AccountEpoch, source: &VideoSource) -> Option<VideoTranscript> {
        self.video().cached(epoch, source).cloned()
    }
}
