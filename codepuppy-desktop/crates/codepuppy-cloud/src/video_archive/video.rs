//! Video understanding recovery (writer `video-cloud-recovery`). An in-flight video job is a
//! ledgered run carrying its [`VideoSource`]; after a restart it is resumed by
//! `(AccountEpoch, Sha256Digest, CloudJobId)` instead of being dispatched again. A request whose
//! outcome is unknown is looked up by its request id, never replaced by a new billable request;
//! only one the cloud confirmed it never received is resent, with the same request id and
//! idempotency key. Finished transcripts are cached per account epoch by source digest and range,
//! so asking about the same footage again reuses the answer rather than paying for it twice, and
//! one account's transcripts are never served to another.

use std::collections::{BTreeMap, VecDeque};

use codepuppy_contracts::entities::{AccountEpoch, CloudJobId, RequestId};
use codepuppy_contracts::primitives::Sha256Digest;
use serde::{Deserialize, Serialize};

use crate::DomainError;
use crate::jobs::{CloudContext, CloudJobService, PendingRun, PendingState};
use crate::tools::{FirstPartyCloudTool, IdempotencyKey};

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

/// `VideoUnderstandingResultV1` (POSTEL_READ: unknown fields are ignored).
#[derive(Deserialize)]
struct VideoResultWire {
    schema_version: u32,
    model_revision: String,
    source_range: SourceRange,
    usage: VideoUsageWire,
    text: String,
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
    Ok(VideoTranscript {
        model_revision: wire.model_revision,
        text: wire.text,
        input_tokens: wire.usage.input_tokens,
        output_tokens: wire.usage.output_tokens,
    })
}

/// A cached transcript belongs to the account epoch that paid for it.
type CacheKey = (AccountEpoch, VideoSource);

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
        self.transcripts.get(&(epoch, *source))
    }

    /// The account changed to `epoch`: transcripts of every other epoch are dropped.
    pub fn account_changed(&mut self, epoch: AccountEpoch) {
        self.transcripts.retain(|(owner, _), _| *owner == epoch);
        self.order.retain(|(owner, _)| *owner == epoch);
    }

    /// Decides how to answer a question about `source` under `epoch`. A ledgered request for the
    /// same footage is always followed: an accepted job is attached, an unknown outcome is looked
    /// up and a request the cloud never received is resent as it was. Only footage with no run of
    /// this account is dispatched anew.
    pub fn plan(&self, jobs: &CloudJobService, epoch: AccountEpoch, source: &VideoSource) -> VideoPlan {
        if let Some(transcript) = self.cached(epoch, source) {
            return VideoPlan::UseCached(transcript.clone());
        }
        let runs: Vec<&PendingRun> = jobs
            .runs()
            .iter()
            .filter(|run| run.epoch == epoch && run.tool == FirstPartyCloudTool::VideoUnderstand)
            .filter(|run| run.video.as_ref() == Some(source))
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
            .iter()
            .filter(|run| run.epoch == epoch && run.tool == FirstPartyCloudTool::VideoUnderstand)
            .filter_map(|run| match (&run.state, run.video) {
                (PendingState::Accepted { job, .. }, Some(source)) => {
                    Some(ResumableVideoJob { request_id: run.request_id.clone(), job: job.clone(), source })
                }
                _ => None,
            })
            .collect()
    }

    /// Settles a finished video job: decodes its result against the run's range, caches the
    /// transcript and removes the run. A result that does not decode keeps the run.
    pub fn complete(
        &mut self,
        jobs: &mut CloudJobService,
        job: &CloudJobId,
        result: &[u8],
        ctx: &CloudContext<'_>,
    ) -> Result<VideoTranscript, DomainError> {
        let run = jobs.runs().iter().find(|run| run.job() == Some(job)).ok_or(DomainError::UnknownJob)?;
        let (epoch, source) = (run.epoch, run.video.ok_or(DomainError::InvalidCall)?);
        let transcript = decode_video_result(result, source.range)?;
        jobs.settle_job(job, ctx)?;
        self.insert((epoch, source), transcript.clone());
        Ok(transcript)
    }

    fn insert(&mut self, key: CacheKey, transcript: VideoTranscript) {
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
