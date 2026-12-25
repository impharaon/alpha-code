//! What the cloud reports about a job (`CloudJobStatusV1`) and how a run of the current account
//! is shown: its tool, its job and how far it got.

use codepuppy_contracts::entities::{AccountEpoch, CloudJobId, RequestId};
use codepuppy_contracts::primitives::UtcTimestamp;
use serde::Deserialize;

use crate::DomainError;
use crate::jobs::PendingRun;
use crate::tools::FirstPartyCloudTool;

/// `CloudJobStatusV1.status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobPhase {
    Queued,
    Running,
    Blocked,
    Cancelling,
    Completed,
    Failed,
    Cancelled,
}

impl JobPhase {
    /// True once the job can no longer change.
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

/// One decoded status answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobStatus {
    pub job: CloudJobId,
    pub phase: JobPhase,
    /// What kind of work it is, as far as the cloud says so.
    pub kind: Option<String>,
    /// The job's result document, as the cloud sent it.
    pub result: Option<Vec<u8>>,
}

/// The members of `CloudJobStatusV1` this build uses (POSTEL_READ).
#[derive(Deserialize)]
struct StatusWire {
    schema_version: u32,
    job_id: String,
    status: JobPhase,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    result: Option<serde_json::Value>,
}

impl JobStatus {
    pub fn decode(bytes: &[u8]) -> Result<Self, DomainError> {
        let incompatible = |_| DomainError::ContractIncompatible;
        let wire: StatusWire = serde_json::from_slice(bytes).map_err(incompatible)?;
        if wire.schema_version != 1 {
            return Err(DomainError::ContractIncompatible);
        }
        let result = wire.result.map(|value| serde_json::to_vec(&value)).transpose().map_err(incompatible)?;
        Ok(Self { job: CloudJobId::new(wire.job_id)?, phase: wire.status, kind: wire.kind, result })
    }
}

/// How far a run got, as far as this machine knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RunPhase {
    /// Sent, or about to be, and its outcome is not known.
    Unconfirmed,
    /// The cloud has no record of it.
    NotReceived,
    /// Accepted; its job was not asked about yet.
    Accepted,
    /// What the cloud last said about its job.
    Job(JobPhase),
}

/// One run of an account, for showing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunActivity {
    pub request_id: RequestId,
    pub epoch: AccountEpoch,
    pub tool: FirstPartyCloudTool,
    pub job: Option<CloudJobId>,
    pub phase: RunPhase,
    /// What kind of work it is, once the cloud said so.
    pub kind: Option<String>,
    pub created_at: UtcTimestamp,
}

impl RunActivity {
    pub(crate) fn of(run: &PendingRun, phase: RunPhase) -> Self {
        Self {
            request_id: run.request_id.clone(),
            epoch: run.epoch,
            tool: run.tool,
            job: run.job().cloned(),
            phase,
            kind: None,
            created_at: run.created_at,
        }
    }
}
