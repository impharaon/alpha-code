//! The way of what a task made from the cloud to the folder it was ordered for. A job that ended with an
//! order stays on record until its files are saved, also over a restart. An answer that was lost is asked for
//! again: soon at first, then seldom, and never by sending the task anew.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{AccountId, CloudJobId, RequestId};
use codepuppy_contracts::ports::MonotonicInstant;
use codepuppy_contracts::primitives::UtcTimestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::activity::{JobPhase, JobStatus, RunActivity, RunPhase};
use crate::artifact::ArtifactRef;
use crate::jobs::{CloudContext, CloudJobService, PendingRun};
use crate::schedules::{About, read};
use crate::tasks::TaskOrder;
use crate::tools::{CloudRequestPlanner, CloudRoute, FirstPartyCloudTool};
use crate::{CloudStoragePorts, DomainError};

/// The pauses after the first attempts that got no answer, and the pause after any later one.
const SOON: [u64; 4] = [1, 2, 4, 8];
const SELDOM: u64 = 120;
const SECOND: u64 = 1_000_000_000;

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
}

/// How far the files of a job that ended are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// On their way.
    Fetching,
    /// The cloud did not answer the first times; it is asked again.
    Retrying,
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
    Failed,
}

/// The attempts at the files of one job.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Tries {
    count: usize,
    /// When the last one ended.
    at: MonotonicInstant,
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
        let is_slow = tries.get(&self.job).is_some_and(|tries| tries.count > SOON.len());
        if is_slow { Delivery::Retrying } else { Delivery::Fetching }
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

    /// The user wants the files of `job` now, also those that were not to be had before. Whether they are on
    /// their way.
    pub fn hurry(&self, job: &CloudJobId) -> bool {
        let mut ledger = self.ledger();
        ledger.tries.remove(job);
        let failed = ledger.take_undelivered(job);
        ledger.document.due.extend(failed.as_ref().and_then(DueRun::again));
        ledger.document.due.iter().any(|due| due.job == *job)
    }

    /// Takes in what became of an attempt at the files of `job`. Without an answer they stay due.
    pub fn attempted(
        &self,
        job: &CloudJobId,
        attempt: Attempt,
        now: MonotonicInstant,
        storage: &dyn CloudStoragePorts,
    ) {
        {
            let mut ledger = self.ledger();
            if attempt == Attempt::Unanswered {
                let count = ledger.tries.get(job).map_or(0, |tries| tries.count) + 1;
                ledger.tries.insert(job.clone(), Tries { count, at: now });
                return;
            }
            ledger.tries.remove(job);
            let Some(index) = ledger.document.due.iter().position(|due| due.job == *job) else { return };
            let due = ledger.document.due.remove(index);
            let delivery = if attempt == Attempt::Saved { Delivery::Saved } else { Delivery::Failed };
            ledger.keep_recent(due.activity(delivery));
        }
        self.persist_best_effort(storage);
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
