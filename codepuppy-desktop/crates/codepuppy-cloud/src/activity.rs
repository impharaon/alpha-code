//! What the cloud reports about a job (`CloudJobStatusV1`) and how a run of the current account
//! is shown: its tool, its job and how far it got.

use codepuppy_contracts::entities::{AccountId, CloudJobId, RequestId};
use codepuppy_contracts::primitives::UtcTimestamp;
use serde::{Deserialize, Serialize};

use crate::DomainError;
use crate::delivery::Delivery;
use crate::jobs::{CloudFailure, DispatchOutcome, PendingRun};
use crate::tasks::TaskOrder;
use crate::tools::FirstPartyCloudTool;

/// `CloudJobStatusV1.status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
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
    /// Why it failed (`result.failure_code`), when that is a code of the platform.
    pub failure: Option<String>,
}

/// What a code of the platform looks like (`^[a-z][a-z0-9_]{2,63}$`). Anything else may be a text.
fn is_code(code: &str) -> bool {
    (3..=64).contains(&code.len())
        && code.starts_with(|first: char| first.is_ascii_lowercase())
        && code.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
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
        let failure = wire.result.as_ref().and_then(|result| result.get("failure_code")?.as_str());
        let failure = failure.filter(|code| is_code(code)).map(str::to_owned);
        let result = wire.result.map(|value| serde_json::to_vec(&value)).transpose().map_err(incompatible)?;
        Ok(Self { job: CloudJobId::new(wire.job_id)?, phase: wire.status, kind: wire.kind, result, failure })
    }
}

/// Where the kinds of tasks have what they found out (`alpha-platform/packages/gateway/src/pipelines.ts`).
const ANSWERS: [&str; 6] = ["finalAnswer", "docs", "findings", "patch", "result", "stdout"];

impl JobStatus {
    fn result(&self) -> Option<serde_json::Value> {
        serde_json::from_slice(self.result.as_deref()?).ok()
    }

    /// What the job says in words.
    pub fn answer(&self) -> Option<String> {
        let result = self.result()?;
        let said = ANSWERS.iter().find_map(|answer| result.get(answer)).unwrap_or(&result);
        said.as_str().filter(|said| !said.trim().is_empty()).map(str::to_owned)
    }

    /// [`Self::answer`] as a document of its own, with the sources it goes back to and does not name itself.
    pub fn document(&self) -> Option<String> {
        let (mut document, result) = (self.answer()?, self.result()?);
        let sources = result.get("citations").and_then(serde_json::Value::as_array).into_iter().flatten();
        let sources = sources.filter_map(serde_json::Value::as_str).filter(|source| !document.contains(source));
        let listed: String = sources.map(|source| format!("\n- <{source}>")).collect();
        if !listed.is_empty() {
            document = format!("{}\n\n---\n{listed}\n", document.trim_end());
        }
        Some(document)
    }
}

/// What became of a request to stop a job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stopping {
    /// The cloud stops it. It has ended once its status says so.
    Accepted,
    /// It had ended before.
    Ended,
    /// Nobody knows whether the cloud heard it.
    Unknown,
    Refused(CloudFailure),
}

impl Stopping {
    /// What `outcome` of a request to stop, or of the look at the job after one, says.
    pub fn of(outcome: &DispatchOutcome) -> Self {
        #[derive(Deserialize)]
        struct Answer {
            #[serde(default)]
            accepted: bool,
        }
        let body = match outcome {
            DispatchOutcome::Answered { body, .. } => body,
            DispatchOutcome::Refused { failure, .. } => return Self::Refused(failure.clone()),
            _ => return Self::Unknown,
        };
        let is_accepted = serde_json::from_slice::<Answer>(body).is_ok_and(|answer| answer.accepted);
        match JobStatus::decode(body).map(|status| status.phase) {
            Ok(_) if is_accepted => Self::Accepted,
            Ok(JobPhase::Cancelling | JobPhase::Cancelled) => Self::Accepted,
            Ok(JobPhase::Completed | JobPhase::Failed) => Self::Ended,
            _ => Self::Unknown,
        }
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
    /// Answered synchronously and paid, kept in the ledger until delivered or put aside (I-46).
    Answered,
    /// What the cloud last said about its job.
    Job(JobPhase),
}

/// One run of an account, for showing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunActivity {
    pub request_id: RequestId,
    pub account: AccountId,
    pub tool: FirstPartyCloudTool,
    pub job: Option<CloudJobId>,
    pub phase: RunPhase,
    /// What kind of work it is, as far as the cloud or who ordered it said so.
    pub kind: Option<String>,
    pub created_at: UtcTimestamp,
    /// Where what it makes belongs; none for a call whose answer is all there is.
    pub order: Option<TaskOrder>,
    /// Persisted request body for an unconfirmed dispatch so asking again uses the exact same body.
    pub request_body: Option<Vec<u8>>,
    /// Why it made nothing, as the cloud says.
    pub failure: Option<String>,
    pub ended_at: Option<UtcTimestamp>,
    /// How far its files are, once it ended.
    pub delivery: Option<Delivery>,
    /// What the completed job or synchronous call said in words.
    pub answer: Option<String>,
    /// Project-relative paths of files already saved on disk for this run.
    pub saved_files: Vec<String>,
    /// It is to end, and the cloud has not said yet that it did.
    pub is_stopping: bool,
}

/// Extracts a human-readable text answer from a paid synchronous tool response body.
pub(crate) fn extract_answered_text(tool: FirstPartyCloudTool, body: &[u8]) -> Option<String> {
    if tool == FirstPartyCloudTool::ImageGenerate {
        return None;
    }
    if let Ok(val) = serde_json::from_slice::<serde_json::Value>(body) {
        for key in ["text", "explanation", "content", "markdown", "decision"] {
            if let Some(s) = val.get(key).and_then(serde_json::Value::as_str)
                && !s.trim().is_empty()
            {
                return Some(s.to_owned());
            }
        }
        if let Some(items) = val.get("results").and_then(serde_json::Value::as_array) {
            let lines: Vec<String> = items
                .iter()
                .filter_map(|item| {
                    let title = item.get("title").and_then(serde_json::Value::as_str).unwrap_or_default();
                    let url = item.get("url").and_then(serde_json::Value::as_str).unwrap_or_default();
                    (!title.is_empty() || !url.is_empty()).then(|| format!("{title} {url}").trim().to_owned())
                })
                .collect();
            if !lines.is_empty() {
                return Some(lines.join("\n"));
            }
        }
    }
    let raw = String::from_utf8_lossy(body).trim().to_owned();
    (!raw.is_empty()).then_some(raw)
}

/// How it goes on with a run, for a list of all that goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Standing {
    /// It is not known to have begun, or is being stopped.
    Waiting,
    /// The cloud works on it, or its files are on their way.
    Running,
    /// The cloud cannot go on with it by itself.
    Blocked,
    /// It is over and its files are here.
    Done,
    Failed,
    Cancelled,
}

impl Standing {
    pub const fn is_over(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Cancelled)
    }
}

/// How long a task that is over is still listed (`main/activity-ipc.ts`, `retainMs`).
const LISTED_MILLIS: i64 = 10 * 60_000;

/// The tasks among `runs` that are listed at `now`: those that go on, the oldest first, and after them those that ended a
/// short while ago, the last one first. A call whose answer the one who asked waits for is no task. One the cloud was told
/// to stop (`is_stop_asked`) waits for that, and is not stopped a second time.
pub fn listed(
    runs: Vec<RunActivity>,
    now: UtcTimestamp,
    is_stop_asked: impl Fn(&CloudJobId) -> bool,
) -> Vec<(RunActivity, Standing)> {
    let ended = |run: &RunActivity| run.over_at().epoch_millis();
    let tasks = runs.into_iter().filter(|run| run.tool == FirstPartyCloudTool::Dispatch || run.job.is_some());
    let tasks = tasks.map(|mut run| {
        let is_asked = run.job.as_ref().is_some_and(&is_stop_asked);
        let standing = match run.standing() {
            Standing::Running | Standing::Blocked if is_asked => Standing::Waiting,
            standing => standing,
        };
        run.is_stopping |= is_asked;
        (run, standing)
    });
    let (mut over, mut listed): (Vec<_>, Vec<_>) = tasks.partition(|(_, standing)| standing.is_over());
    over.retain(|(run, _)| now.epoch_millis() - ended(run) < LISTED_MILLIS);
    listed.sort_by_key(|(run, _)| run.created_at);
    over.sort_by_key(|(run, _)| std::cmp::Reverse(ended(run)));
    listed.extend(over);
    listed
}

impl RunActivity {
    /// How it goes on with it. What the cloud is done with goes on until its files are here.
    pub const fn standing(&self) -> Standing {
        match (self.phase, self.delivery) {
            (RunPhase::NotReceived, _) => Standing::Failed,
            (RunPhase::Unconfirmed | RunPhase::Accepted, _) => Standing::Waiting,
            (RunPhase::Job(JobPhase::Failed), _) | (_, Some(Delivery::Failed | Delivery::Gone)) => Standing::Failed,
            (RunPhase::Job(JobPhase::Cancelled), _) => Standing::Cancelled,
            (RunPhase::Job(JobPhase::Queued | JobPhase::Cancelling), _) => Standing::Waiting,
            (RunPhase::Job(JobPhase::Running | JobPhase::Blocked), _) if self.is_stopping => Standing::Waiting,
            (RunPhase::Job(JobPhase::Running), _) => Standing::Running,
            (RunPhase::Job(JobPhase::Blocked), _) => Standing::Blocked,
            (_, Some(Delivery::LocalBlocked(_))) => Standing::Failed,
            (_, Some(Delivery::Fetching | Delivery::Retrying)) => Standing::Running,
            (RunPhase::Answered | RunPhase::Job(JobPhase::Completed), Some(Delivery::Saved) | None) => Standing::Done,
        }
    }

    /// When it was over; when it began, where nobody said when that was.
    pub fn over_at(&self) -> UtcTimestamp {
        self.ended_at.unwrap_or(self.created_at)
    }

    /// Whether the cloud can still be told to stop it.
    pub const fn may_be_stopped(&self) -> bool {
        !self.is_stopping
            && self.job.is_some()
            && matches!(
                self.phase,
                RunPhase::Accepted | RunPhase::Job(JobPhase::Queued | JobPhase::Running | JobPhase::Blocked)
            )
    }

    pub(crate) fn of(run: &PendingRun, phase: RunPhase) -> Self {
        let kind = run.order.as_ref().and_then(|order| order.kind.clone()).or_else(|| {
            let parsed: serde_json::Value = serde_json::from_slice(run.request_body.as_deref()?).ok()?;
            parsed.get("kind")?.as_str().map(str::to_owned)
        });
        Self {
            request_id: run.request_id.clone(),
            account: run.account.clone(),
            tool: run.tool,
            job: run.job().cloned(),
            phase,
            kind,
            created_at: run.created_at,
            order: run.order.clone(),
            request_body: run.request_body.clone(),
            failure: None,
            ended_at: None,
            delivery: None,
            answer: None,
            saved_files: Vec::new(),
            is_stopping: false,
        }
    }

    /// Whether the cloud execution is over and this run no longer holds the form from starting another task.
    pub const fn allows_next_task(&self) -> bool {
        match (self.phase, self.delivery) {
            (RunPhase::Job(JobPhase::Completed), d) => {
                matches!(d, Some(Delivery::Saved | Delivery::LocalBlocked(_) | Delivery::Failed))
            }
            (RunPhase::Job(phase), _) => phase.is_terminal(),
            (RunPhase::NotReceived | RunPhase::Answered, _) => true,
            (RunPhase::Unconfirmed | RunPhase::Accepted, _) => false,
        }
    }

    /// Whether an ability page or cloud work list opened after a restart should show/re-attach this run.
    pub const fn needs_attention(&self) -> bool {
        matches!(self.phase, RunPhase::Answered)
            || !self.allows_next_task()
            || matches!(self.delivery, Some(Delivery::LocalBlocked(_) | Delivery::Failed | Delivery::Gone))
    }

    /// Whether this run belongs to `account` and `kind` and still needs progress or retry on the form.
    pub fn reattaches_to(&self, account: &AccountId, kind: &str) -> bool {
        self.account == *account
            && self.needs_attention()
            && self.order.as_ref().and_then(|o| o.kind.as_deref()).or(self.kind.as_deref()) == Some(kind)
    }

    /// Whether this run is an undelivered standalone tool entry not claimed by an ability form. A task the cloud does
    /// not know any more is one as well: no form may be about it, and only the user takes it away.
    pub fn is_unclaimed_attention(&self, claimed: &std::collections::BTreeSet<RequestId>) -> bool {
        let is_entry = self.tool != FirstPartyCloudTool::Dispatch || self.delivery == Some(Delivery::Gone);
        !claimed.contains(&self.request_id) && is_entry && self.needs_attention()
    }

    /// Whether the user may put this entry aside (`LedgerExit::PutAsideByUser`), removing it from
    /// the cloud work list and ledger. Both the page and the action ask this one rule (I-46).
    pub const fn may_put_aside(&self) -> bool {
        matches!(self.phase, RunPhase::Answered | RunPhase::Unconfirmed | RunPhase::NotReceived)
            || matches!(self.delivery, Some(Delivery::Failed | Delivery::Gone | Delivery::LocalBlocked(_)))
    }

    /// Whether an ability form bound to this run may begin a send (either starting a new task once
    /// the previous one ended, or re-asking an unconfirmed send under its persisted key).
    pub const fn may_begin_from_form(&self) -> bool {
        matches!(self.phase, RunPhase::Unconfirmed) || self.allows_next_task()
    }
}
