//! The automation service: task definitions, the write-ahead run ledger and the two-phase
//! `queue -> steer` executor (writer `local-schedule`, AC-11).
//!
//! A due slot mints a deterministic [`AutomationRunId`], so duplicate timer wakeups for one slot
//! start one run. Each run is written to the ledger *before* every engine call:
//!
//! `PendingStage → Staged → Running { session, turn } → Succeeded { report } | Failed { reason } | Cancelled`
//!
//! Phase 1 stages the prompt as a queued inbox item (`resume = false`) under a pre-minted
//! message id and records `Staged`; only then does phase 2 switch the same item to `steer`.
//! Staging is sent once. When its receipt is lost, the item is probed read-only by its staged
//! reference: an admitted item is followed, an absent one is reported, and nothing is staged
//! again. After a restart, [`AutomationService::recover_on_startup`] does the same probes and no
//! engine writes. Opening a report reads the ledger only.
//!
//! Before the run is recorded, and again before it is steered, the engine confirms that it knows the
//! run as unattended. One that does not say so gets no turn to run: the slot stays due, or the run
//! stays staged, until an engine does. A task that asks for no sandbox never gets that far; its run is
//! recorded as refused.
//!
//! From then on [`AutomationService::follow`] looks the unfinished runs up until each has ended.
//! A run whose turn completed while a cloud job it started has not ended is not done: that the
//! cloud accepted a job is no result. Nor is it done before its chat went on with what the job made, which
//! is the same turn. A turn that is at work for longer than its task lets one run is
//! stopped there.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use codepuppy_contracts::entities::{
    AccountEpoch, AccountId, AutomationId, AutomationRunId, CanonicalDirectory, CloudJobId, CloudScheduleId, IdError,
    PreviewResourceRef, SessionId, StagedPromptRef, TurnId,
};
use codepuppy_contracts::models::EngineModelRef;
use codepuppy_contracts::ports::{ClockPort, MonotonicInstant};
use codepuppy_contracts::primitives::{MutationFailure, Sha256Digest, UtcTimestamp};
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_contracts::storage::RawReadOutcome;
use serde::{Deserialize, Serialize};

pub use self::accepted::{AcceptedChange, ChangeHeard, ChangeQueue, CloudWish, StartedBy};
pub use self::cloud::{
    BeginCloudWish, CloudAnswer, CloudCreateReply, CloudLedgerRecord, CloudLookUpdate, CloudOwner, CloudPass,
    CloudPlace, CloudRun, CloudRunTarget, CloudScheduleSpec, CloudTaskWish, CloudTurn, CloudWishAnswer, CreatedOrphan,
    CreatedSchedulePurpose, GONE, InFlightCloudWishSet, InFlightCloudWishes, InFlightWishTag, OpenCloudWish,
    OpenCloudWishAction, OrphanRemaining, PendingCloudSchedule, RecordedCloudTask, SettledCloudWish, TaskWishSnapshot,
};
use crate::local_time::LocalZone;
use crate::schedule::{CatchUpPolicy, DueAction, DueSlot, ScheduleSpec, ScheduleState, evaluate};
use crate::{
    AutomationContext, AutomationEnginePort, AutomationStoragePort, Command, DomainError, EngineRefusal, ModelPayer,
    Question, QuestionAnswer, RunWaitReason, ScheduleDecision, Snapshot, StageRequest, StagedProbe, StartFacts,
    StartVerdict, TurnOutcome, UnattendedRun,
};

mod accepted;
mod cloud;

/// Version of the automation state document.
pub const AUTOMATIONS_SCHEMA_VERSION: u32 = 1;
/// Finished runs kept per automation; older ones are dropped.
pub const MAX_HISTORY_PER_AUTOMATION: usize = 100;
/// The minutes one run may work, unless its task says otherwise, and the most a task may say.
pub const DEFAULT_LIMIT_MINUTES: u16 = 15;
pub const MAX_LIMIT_MINUTES: u16 = 120;
/// How often unfinished local runs are probed while the schedule polls.
pub const SCHEDULE_FOLLOW_EVERY: Duration = Duration::from_secs(5);
/// Backoff before retrying a failed start or recording a prolonged prerequisite wait as [`RunFailureReason::NotStarted`].
pub const SCHEDULE_RETRY_AFTER: Duration = Duration::from_secs(30);
/// How often linked cloud jobs of unfinished local runs are queried.
pub const CLOUD_JOB_POLL_EVERY: Duration = Duration::from_secs(15);
/// How often the local wall-clock timezone is re-read while a wall-clock schedule is due later.
pub const ZONE_REFRESH_EVERY: Duration = Duration::from_secs(600);
/// How often cloud schedules are polled while an Automations page is shown vs in the background.
pub const CLOUD_SCHEDULE_LOOK_EVERY: Duration = Duration::from_secs(60);
pub const CLOUD_SCHEDULE_LOOK_SELDOM: Duration = Duration::from_secs(900);

fn cadence_rested(now: MonotonicInstant, since: Option<MonotonicInstant>, pause: Duration) -> bool {
    since.is_none_or(|since| u128::from(now.saturating_elapsed_since(since)) >= pause.as_nanos())
}

/// Concrete action the host executes for one schedule poll turn, with wait escalation decided in the domain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SchedulePollStep {
    ReadZone,
    AwaitAccount { record_not_started: bool },
    AwaitBalance { record_not_started: bool, refresh_balance: bool },
    AwaitModels { record_not_started: bool },
    RunLedger,
    LookUpRuns,
    StartDueRuns,
}

/// Monotonic cadence and prerequisite-wait tracker for local and cloud schedule polling.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScheduleCadence {
    pub under_way: bool,
    pub followed: Option<MonotonicInstant>,
    followed_account: Option<Option<AccountId>>,
    pub failed: Option<MonotonicInstant>,
    pub asking_cloud: bool,
    pub asked_cloud: Option<MonotonicInstant>,
    pub zone_read: Option<MonotonicInstant>,
    waits: BTreeMap<AutomationRunId, (MonotonicInstant, bool)>,
    pub looking_schedules: bool,
    pub looked_schedules: Option<(AccountEpoch, MonotonicInstant)>,
}

impl ScheduleCadence {
    pub const fn on_wake(&mut self) {
        self.followed = None;
        self.failed = None;
        self.zone_read = None;
    }

    fn advance_wait(&mut self, run_id: &AutomationRunId, now: MonotonicInstant, for_balance: bool) -> (bool, bool) {
        let (since, asked_balance) = self.waits.entry(run_id.clone()).or_insert((now, false));
        let is_long = cadence_rested(now, Some(*since), SCHEDULE_RETRY_AFTER);
        if is_long {
            *since = now;
        }
        let refresh_balance = for_balance && (!*asked_balance || is_long);
        if for_balance {
            *asked_balance = true;
        }
        (refresh_balance, is_long)
    }

    /// Evaluates whether a schedule poll turn starts now and which step the host should carry out.
    pub fn begin_turn(
        &mut self,
        service: &AutomationService,
        zone: Option<&LocalZone>,
        clock: &dyn ClockPort,
        woke: bool,
        facts: &StartFacts,
    ) -> Option<SchedulePollStep> {
        if woke {
            self.on_wake();
        }
        let now = clock.monotonic();
        if self.under_way || !cadence_rested(now, self.failed, SCHEDULE_RETRY_AFTER) {
            return None;
        }
        let Some(zone) = zone else {
            self.under_way = true;
            return Some(SchedulePollStep::ReadZone);
        };
        if facts.account_known && self.followed_account.as_ref() != Some(&facts.account) {
            self.followed = None;
            self.followed_account = Some(facts.account.clone());
        }
        let looks_again = cadence_rested(now, self.followed, SCHEDULE_FOLLOW_EVERY);
        let zone_rested = cadence_rested(now, self.zone_read, ZONE_REFRESH_EVERY);
        let candidates =
            service.runnable_candidates(clock.now_utc(), zone, facts.account.as_ref(), facts.account_known);
        let cand_id = candidates.first().map(|cand| cand.run_id.clone());
        let active_waits: BTreeSet<AutomationRunId> = candidates.into_iter().map(|cand| cand.run_id).collect();
        self.waits.retain(|id, _| active_waits.contains(id));
        let decision = service.decide_schedule(clock, zone, looks_again, zone_rested, facts)?;
        self.under_way = true;
        Some(match decision {
            ScheduleDecision::Zone => SchedulePollStep::ReadZone,
            ScheduleDecision::AwaitAccount { for_start } => {
                let record_not_started =
                    for_start && cand_id.as_ref().is_some_and(|id| self.advance_wait(id, now, false).1);
                SchedulePollStep::AwaitAccount { record_not_started }
            }
            ScheduleDecision::AwaitBalance => {
                let (refresh_balance, record_not_started) =
                    cand_id.as_ref().map_or((true, false), |id| self.advance_wait(id, now, true));
                SchedulePollStep::AwaitBalance { record_not_started, refresh_balance }
            }
            ScheduleDecision::AwaitModels => {
                let record_not_started = cand_id.as_ref().is_some_and(|id| self.advance_wait(id, now, false).1);
                SchedulePollStep::AwaitModels { record_not_started }
            }
            ScheduleDecision::Start | ScheduleDecision::Ledger | ScheduleDecision::LookUp => {
                self.waits.clear();
                match decision {
                    ScheduleDecision::Start => SchedulePollStep::StartDueRuns,
                    ScheduleDecision::Ledger => SchedulePollStep::RunLedger,
                    ScheduleDecision::LookUp => SchedulePollStep::LookUpRuns,
                    _ => unreachable!(),
                }
            }
        })
    }

    pub const fn end_turn(&mut self) {
        self.under_way = false;
    }

    pub const fn note_turn_failed(&mut self, now: MonotonicInstant) {
        self.failed = Some(now);
    }

    pub const fn note_zone_read(&mut self, now: MonotonicInstant) {
        self.zone_read = Some(now);
    }

    pub const fn note_followed(&mut self, now: MonotonicInstant) {
        self.followed = Some(now);
    }

    pub const fn follow_immediately(&mut self, clear_failed: bool) {
        self.followed = None;
        if clear_failed {
            self.failed = None;
        }
    }

    pub fn begin_cloud_job_poll(&mut self, now: MonotonicInstant) -> bool {
        if self.asking_cloud || !cadence_rested(now, self.asked_cloud, CLOUD_JOB_POLL_EVERY) {
            return false;
        }
        (self.asking_cloud, self.asked_cloud) = (true, Some(now));
        true
    }

    pub const fn end_cloud_job_poll(&mut self) {
        self.asking_cloud = false;
    }

    pub fn begin_schedule_look(
        &mut self,
        now: MonotonicInstant,
        epoch: AccountEpoch,
        on_automations_page: bool,
    ) -> bool {
        let pause = if on_automations_page { CLOUD_SCHEDULE_LOOK_EVERY } else { CLOUD_SCHEDULE_LOOK_SELDOM };
        let last = self.looked_schedules.filter(|(of, _)| *of == epoch).map(|(_, at)| at);
        if self.looking_schedules || !cadence_rested(now, last, pause) {
            return false;
        }
        (self.looking_schedules, self.looked_schedules) = (true, Some((epoch, now)));
        true
    }

    pub const fn end_schedule_look(&mut self) {
        self.looking_schedules = false;
    }

    pub const fn note_schedule_attempt(&mut self, now: MonotonicInstant, epoch: AccountEpoch) {
        self.looked_schedules = Some((epoch, now));
    }

    pub const fn look_schedules_now(&mut self) {
        self.looked_schedules = None;
    }
}

/// Who goes on with what a cloud job made, in the chat that started it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobWaiter {
    /// The user reads that chat, or will.
    Chat,
    /// A run that is not over. Nobody attends its chat.
    Run,
    /// Nobody: the run is over, and its chat with it.
    Nobody,
}

/// Remembers the last unattended session list published to a running engine instance `K` so identical
/// acknowledged lists are not re-sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnattendedToldCache<K> {
    last: Option<(K, Vec<UnattendedRun>, bool)>,
}

impl<K> Default for UnattendedToldCache<K> {
    fn default() -> Self {
        Self { last: None }
    }
}

impl<K: PartialEq> UnattendedToldCache<K> {
    pub fn already_told(&self, engine: &K, runs: &[UnattendedRun], zero_limit: bool) -> Option<bool> {
        let last = self.last.as_ref().filter(|(k, ..)| k == engine);
        let (same, confirmed) = last.map_or((runs.is_empty(), true), |(_, prev, ok)| (prev == runs, *ok));
        (same && (confirmed || zero_limit)).then_some(confirmed)
    }

    pub fn record(&mut self, engine: K, runs: Vec<UnattendedRun>, delivered: bool, confirmed: bool) {
        if delivered {
            self.last = Some((engine, runs, confirmed));
        }
    }
}
/// Characters kept of the first line a run answered.
const SUMMARY_CHARS: usize = 120;
/// Wall-clock setbacks larger than this mark future-dated runs as belonging to another clock so
/// their slots are no longer blocked; smaller steps are clock corrections whose slots already ran.
pub const SETBACK_RELEASE_GRACE_MS: i64 = 5 * 60_000;
/// The agents of the tier without a sandbox, by the engine's name for it and by the tier's own.
const UNSANDBOXED_AGENTS: [&str; 2] = ["codepuppy-unsandboxed", "unsandboxed"];

/// The run id of `automation` at `slot`: the same slot always yields the same id.
pub fn run_id_for(automation: &AutomationId, slot: UtcTimestamp) -> Result<AutomationRunId, IdError> {
    let identity = format!("{}\n{}", automation.as_str(), slot.epoch_millis());
    AutomationRunId::new(format!("run_{}", Sha256Digest::hash_bytes(identity.as_bytes()).to_hex()))
}

/// The run id for the `occurrence`-th run of `(automation, slot)` (0 is the canonical [`run_id_for`];
/// later occurrences arise only after a wall-clock setback released an earlier run of another clock).
fn run_id_for_occurrence(
    automation: &AutomationId,
    slot: UtcTimestamp,
    occurrence: u32,
) -> Result<AutomationRunId, IdError> {
    if occurrence == 0 {
        return run_id_for(automation, slot);
    }
    let identity = format!("{}\n{}\n{occurrence}", automation.as_str(), slot.epoch_millis());
    AutomationRunId::new(format!("run_{}", Sha256Digest::hash_bytes(identity.as_bytes()).to_hex()))
}

/// One automation the user defined.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationTask {
    pub id: AutomationId,
    pub name: String,
    pub prompt: String,
    pub enabled: bool,
    pub schedule: ScheduleSpec,
    #[serde(default)]
    pub catch_up: CatchUpPolicy,
    /// Aligns interval schedules; normally the creation instant.
    pub anchor: UtcTimestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_due: Option<UtcTimestamp>,
}

impl AutomationTask {
    const fn schedule_state(&self) -> ScheduleState<'_> {
        ScheduleState {
            automation: &self.id,
            enabled: self.enabled,
            spec: &self.schedule,
            catch_up: self.catch_up,
            anchor: self.anchor,
            next_due: self.next_due,
        }
    }

    const fn is_on_the_wall(&self) -> bool {
        matches!(self.schedule, ScheduleSpec::Cron { .. })
    }
}

/// What the user changes of a task; what is `None` stays as it is. So does whether it is switched on, how
/// it treats slots that were missed, and the runs it had.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TaskEdit {
    pub name: Option<String>,
    pub prompt: Option<String>,
    pub schedule: Option<ScheduleSpec>,
    /// The project its next runs work in.
    pub project: Option<CanonicalDirectory>,
    /// Whether the user hears of the end of a run.
    pub notify: Option<bool>,
    /// How long one run may work.
    pub max_minutes: Option<u16>,
}

/// How the runs of a task are handled.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TaskOptions {
    /// The user hears of the end of a run.
    pub notify: bool,
    /// How long one may work.
    pub max_minutes: u16,
    /// The model they ask; `None` leaves it to the engine, as a chat without one does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<EngineModelRef>,
}

impl Default for TaskOptions {
    fn default() -> Self {
        Self { notify: true, max_minutes: DEFAULT_LIMIT_MINUTES, model: None }
    }
}

impl TaskOptions {
    fn limit(&self) -> Duration {
        Duration::from_secs(60 * u64::from(self.max_minutes.clamp(1, MAX_LIMIT_MINUTES)))
    }
}

/// A task as it is stored: with the project it was made in, and with the agent it asks to run as when it
/// names one. Every run works in the automatic tier whatever that says, except that asking for no sandbox
/// is refused.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskEntry {
    #[serde(flatten)]
    pub task: AutomationTask,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The project its runs work in; `None` for one made while no project was open.
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "workspaceDirectory")]
    pub workspace_directory: Option<CanonicalDirectory>,
    #[serde(default)]
    pub options: TaskOptions,
    /// Where the cloud starts it; `None` for one this machine starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud: Option<CloudPlace>,
    /// The times the cloud came and started nothing, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cloud_passes: Vec<CloudPass>,
}

impl TaskEntry {
    fn asks_for_no_sandbox(&self) -> bool {
        self.agent.as_deref().is_some_and(|agent| UNSANDBOXED_AGENTS.contains(&agent))
    }
}

/// What the next [`AutomationService::tick`] has to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DueWork {
    /// No slot has come.
    Nothing,
    /// Slots have passed, and none of them needs an engine now (missed, another run is at work, or the task's
    /// runs are refused).
    Passed,
    /// Runs on record wait for the end of another one or for another engine ([`RunPhase::is_waiting`]). Whether
    /// they may start is to be asked again now and then.
    Waits,
    /// A run starts.
    Start,
}

/// Where a cloud job stands, in the words of the cloud's public job status. A job the cloud only
/// accepted is `Queued`; `Cancelling` is not `Cancelled` yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CloudJobState {
    Queued,
    Running,
    Blocked,
    Cancelling,
    Completed,
    Failed,
    Cancelled,
    /// The cloud does not have it any more. It only drops one that ended, and nobody can say how that did.
    Gone,
}

impl CloudJobState {
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled | Self::Gone)
    }
}

/// How many of a cloud job's steps are done.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudJobSteps {
    pub completed: u32,
    pub total: u32,
}

/// A cloud job a run started, as the cloud last reported it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkedCloudJob {
    pub job: CloudJobId,
    pub state: CloudJobState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<CloudJobSteps>,
}

/// Why a run failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RunFailureReason {
    /// Its slot came and there was no engine to start it. The slot stays due, and the run that starts for it
    /// after all takes the place of this one.
    NotStarted,
    /// The same with an engine that did not confirm what it has to know before a run is sent to it.
    NotReady,
    /// The engine definitely refused to stage the prompt.
    EngineRefused,
    /// The staging receipt was lost and the engine has no such item; nothing ran.
    NotAdmitted,
    /// The provider or the moderation list blocked the content.
    BlockedByModeration,
    /// The turn ended with an error.
    TurnFailed,
    /// The staged item disappeared before its turn ended.
    Interrupted,
    /// The engine ended before its turn did.
    EngineGone,
    /// Its turn was at work for as long as the task lets one run, and was stopped.
    TooLong,
    /// The task asks to run without a sandbox, which no automation may. Nothing was sent.
    UnsandboxedRefused,
}

/// Where a run stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum RunPhase {
    /// On record and sent to nobody: another run is at work or came before it.
    Queued,
    /// On record and sent to nobody: the engine that runs is without what the user changed since. The run
    /// starts on the one that takes its place.
    WaitsForEngine,
    /// Ids minted and recorded; staging sent or about to be sent.
    PendingStage,
    /// The engine holds the queued item; it is not steered yet.
    Staged,
    /// The item was steered; its turn runs.
    Running {
        #[serde(rename = "sessionId")]
        session_id: SessionId,
        #[serde(rename = "turnId", default, skip_serializing_if = "Option::is_none")]
        turn_id: Option<TurnId>,
    },
    Succeeded {
        report: PreviewResourceRef,
    },
    Failed {
        reason: RunFailureReason,
    },
    Cancelled,
}

impl RunPhase {
    pub const fn is_terminal(&self) -> bool {
        matches!(self, Self::Succeeded { .. } | Self::Failed { .. } | Self::Cancelled)
    }

    /// Whether an engine may have it and has not ended it.
    pub const fn is_sent(&self) -> bool {
        !self.is_terminal() && !self.is_waiting()
    }

    /// Whether it is on record and nobody was asked to begin it yet.
    pub const fn is_waiting(&self) -> bool {
        matches!(self, Self::Queued | Self::WaitsForEngine)
    }

    fn settled(outcome: TurnOutcome) -> Self {
        match outcome {
            TurnOutcome::Completed { report } => Self::Succeeded { report },
            TurnOutcome::Failed => Self::Failed { reason: RunFailureReason::TurnFailed },
            TurnOutcome::BlockedByModeration => Self::Failed { reason: RunFailureReason::BlockedByModeration },
            TurnOutcome::Cancelled => Self::Cancelled,
            TurnOutcome::CutOff => Self::Failed { reason: RunFailureReason::EngineGone },
        }
    }
}

/// One run of an automation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunRecord {
    pub run_id: AutomationRunId,
    pub automation: AutomationId,
    pub slot: UtcTimestamp,
    pub catch_up: bool,
    /// It had to wait first ([`RunPhase::WaitsForEngine`]), so it began later than it was due.
    #[serde(default)]
    pub waited_for_engine: bool,
    /// An engine has or had it, as that engine said. One that none ever had has neither a chat nor a time it took.
    #[serde(default)]
    pub was_accepted: bool,
    /// The project it worked in, which its task may have left since; `None` for the engine's own folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<CanonicalDirectory>,
    pub staged: StagedPromptRef,
    pub phase: RunPhase,
    /// The user wants it to end. It takes no step any more but the one that ends it, whoever hears of that when.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stop_wanted: bool,
    pub started_at: UtcTimestamp,
    pub updated_at: UtcTimestamp,
    /// The cloud jobs it started, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cloud_jobs: Vec<LinkedCloudJob>,
    /// The ended ones of them nobody waits for any more: its chat went on with what they made, or never will.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub taken_in: BTreeSet<CloudJobId>,
    /// The first line of what it answered, once it succeeded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// It answered, and what it said could not be read so far: that is no answer without text.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_answer_unread: bool,
    /// It failed while nobody was signed in, because what is stored of the sign-in could not be read.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub was_sign_in_unreadable: bool,
    /// Who was signed in when this run was claimed (I-46). Under another account this run stays
    /// frozen with its original `run_id` until its originating account returns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountId>,
    /// Recorded under an earlier wall clock before a setback of more than [`SETBACK_RELEASE_GRACE_MS`];
    /// stays in history but no longer blocks its slot from running once under the corrected clock.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub from_other_clock: bool,
    /// Started explicitly by the user (`run_now`), so it runs even if the task was already disabled
    /// or automations were already paused when requested (a later pause/disable still cancels it).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_hand: bool,
}

impl RunRecord {
    /// Single domain rule deciding whether a run belonging to `claimed_by` may be started, steered and paid
    /// under `account` (once `account_known` is true).
    pub fn check_account(
        claimed_by: Option<&AccountId>,
        account: Option<&AccountId>,
        account_known: bool,
    ) -> Result<(), StartVerdict> {
        if !account_known {
            Err(StartVerdict::AwaitAccount)
        } else if claimed_by != account {
            Err(StartVerdict::Wait(RunWaitReason::ForAccount(claimed_by.cloned())))
        } else {
            Ok(())
        }
    }

    /// Whether this run belongs to the currently active account (`None` when signed out).
    pub fn is_of_account(&self, current: Option<&AccountId>) -> bool {
        Self::check_account(self.account.as_ref(), current, true).is_ok()
    }

    /// Whether this run may be started, steered and paid under `facts`.
    pub fn may_run_under(&self, facts: &StartFacts) -> bool {
        Self::check_account(self.account.as_ref(), facts.account.as_ref(), facts.account_known).is_ok()
    }

    /// Whether this run belongs to an earlier wall clock before a setback beyond [`SETBACK_RELEASE_GRACE_MS`].
    /// A waiting run was never handed over: it still IS the run of its slot and is never freed by a setback.
    fn is_of_other_clock(&self, now: UtcTimestamp) -> bool {
        if self.phase.is_waiting() {
            return false;
        }
        self.from_other_clock
            || self.started_at.epoch_millis().saturating_sub(now.epoch_millis()) > SETBACK_RELEASE_GRACE_MS
    }
    /// Asks `engine` for the answer that is still to be read. Returns whether it is known now, also that there is none.
    fn read_answer(&mut self, engine: &dyn AutomationEnginePort) -> bool {
        let RunPhase::Succeeded { report } = &self.phase else { return false };
        let Some(said) = self.is_answer_unread.then(|| engine.report_text(&self.staged, report).ok()).flatten() else {
            return false;
        };
        (self.summary, self.is_answer_unread) = (said.as_deref().and_then(first_line), false);
        true
    }

    /// How long it took, once it is over.
    pub fn took_millis(&self) -> Option<i64> {
        let took = self.updated_at.epoch_millis().saturating_sub(self.started_at.epoch_millis());
        (self.phase.is_terminal() && self.was_accepted && took >= 0).then_some(took)
    }

    /// Its chat with the project that is in, for the user to go on in once it is over.
    pub fn chat(&self) -> Option<(&SessionId, &CanonicalDirectory)> {
        let is_there = self.phase.is_terminal() && self.was_accepted;
        self.project.as_ref().filter(|_| is_there).map(|project| (&self.staged.session_id, project))
    }

    /// Whether nothing ever started for its slot.
    fn is_unstarted(&self) -> bool {
        matches!(self.phase, RunPhase::Failed { reason: RunFailureReason::NotStarted | RunFailureReason::NotReady })
    }

    /// Whether a cloud job of this run has not ended. When the run belongs to another sign-in state
    /// (`!is_own_account`), active cloud jobs cannot be asked right now and are never treated as abandoned.
    fn waits_for_cloud(&self, abandoned: &BTreeSet<CloudJobId>, is_own_account: bool) -> bool {
        self.cloud_jobs
            .iter()
            .any(|linked| !linked.state.is_terminal() && (!is_own_account || !abandoned.contains(&linked.job)))
    }

    /// Whether a cloud job of it ended and its chat is still to go on with what that made. Its turn goes on then.
    pub(crate) fn waits_for_return(&self) -> bool {
        self.cloud_jobs.iter().any(|linked| linked.state.is_terminal() && !self.taken_in.contains(&linked.job))
    }

    /// The phase of a run whose turn is over and whose cloud jobs are not.
    fn waiting_for_cloud(&self, turn: Option<TurnId>) -> RunPhase {
        let known = match &self.phase {
            RunPhase::Running { turn_id, .. } => turn_id.clone(),
            _ => None,
        };
        RunPhase::Running { session_id: self.staged.session_id.clone(), turn_id: turn.or(known) }
    }
}

/// The automation state file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AutomationsDocument {
    pub schema_version: u32,
    /// The user paused all tasks.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
    /// What the user changed that has not taken effect, in the order it was made.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accepted: Vec<AcceptedChange>,
    pub tasks: Vec<TaskEntry>,
    pub runs: Vec<RunRecord>,
    /// The runs the cloud made by itself, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cloud_runs: Vec<CloudRun>,
    /// Cloud schedule creations started by this machine whose outcome or orphan teardown is not yet settled.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_cloud_schedules: Vec<PendingCloudSchedule>,
    /// Earliest unpolled `next_due` of each cloud schedule, kept across local disable/pause until `look()` queries `fired_jobs`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub unasked_cloud_since: BTreeMap<CloudScheduleId, UtcTimestamp>,
}

impl Default for AutomationsDocument {
    fn default() -> Self {
        Self {
            schema_version: AUTOMATIONS_SCHEMA_VERSION,
            paused: false,
            accepted: Vec::new(),
            tasks: Vec::new(),
            runs: Vec::new(),
            cloud_runs: Vec::new(),
            pending_cloud_schedules: Vec::new(),
            unasked_cloud_since: BTreeMap::new(),
        }
    }
}

/// What starting a slot did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BeginOutcome {
    /// A new run was recorded; `phase` is where it stands after the engine calls.
    Started { run_id: AutomationRunId, phase: RunPhase },
    /// The slot already has a run, or one of its task still waits and stands for this slot as well; nothing was
    /// sent.
    Duplicate { run_id: AutomationRunId, phase: RunPhase },
}

/// A run's standing after the startup probe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveredRun {
    pub run_id: AutomationRunId,
    pub phase: RunPhase,
}

/// What a probe just said about a staged item. The ledger's `Staged` is no such answer: it also stays
/// when nobody answered, and the switch to `steer` may have taken by then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Standing {
    /// The engine still has it waiting as `queue`.
    Queued,
    /// Its turn runs, or is about to.
    AtWork,
    /// It is over or gone, or nobody answered.
    Other,
}

/// What one tick did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TickReport {
    pub started: Vec<BeginOutcome>,
    pub skipped_missed: u32,
}

/// A run that came to its end by itself while this process looked after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndedRun {
    pub run: RunRecord,
    /// The task as it was called then.
    pub name: String,
    /// Whether the user wants to hear of it.
    pub notify: bool,
}

/// Next runnable candidate considered by [`AutomationService::decide_schedule`].
struct StartCandidate<'a> {
    run_id: AutomationRunId,
    automation: &'a AutomationId,
    claimant: Option<(&'a Option<AccountId>, Option<&'a AutomationRunId>)>,
    by_hand: bool,
}

/// Owns the automation state for one application instance.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AutomationService {
    document: AutomationsDocument,
    unsaved: bool,
    /// Since when this process sees the turns at work.
    at_work: BTreeMap<AutomationRunId, MonotonicInstant>,
    /// Since when this process observed each unfinished sent run (monotonic, immune to wall-clock setbacks).
    seen_since: BTreeMap<AutomationRunId, MonotonicInstant>,
    /// The runs that ended and nobody was told of.
    ended: Vec<EndedRun>,
    /// Runs of an account that is away which the engine of now says it does not have.
    not_here: BTreeSet<AutomationRunId>,
}

impl AutomationService {
    /// Reads the state. A missing file is empty; an unreadable one is an error and is never
    /// silently replaced.
    pub fn load(storage: &dyn AutomationStoragePort) -> Result<Self, DomainError> {
        let document = match storage.read().map_err(DomainError::Storage)? {
            RawReadOutcome::Missing => AutomationsDocument::default(),
            RawReadOutcome::Bytes(bytes) => serde_json::from_slice::<AutomationsDocument>(&bytes)
                .ok()
                .filter(|document| document.schema_version == AUTOMATIONS_SCHEMA_VERSION)
                .ok_or(DomainError::CorruptState)?,
        };
        Ok(Self { document, ..Self::default() })
    }

    pub fn snapshot(&self) -> Snapshot {
        let AutomationsDocument { paused, tasks, runs, .. } = &self.document;
        let tasks = tasks.iter().map(|entry| entry.task.clone()).collect();
        Snapshot { tasks, runs: runs.clone(), paused: *paused, unsaved: self.unsaved }
    }

    pub fn tasks(&self) -> impl Iterator<Item = &AutomationTask> {
        self.document.tasks.iter().map(|entry| &entry.task)
    }

    pub fn task(&self, id: &AutomationId) -> Option<&AutomationTask> {
        self.entry(id).map(|entry| &entry.task)
    }

    fn entry(&self, id: &AutomationId) -> Option<&TaskEntry> {
        self.document.tasks.iter().find(|entry| &entry.task.id == id)
    }

    /// The project the runs of a task work in; `None` for the engine's own folder.
    pub fn workspace_directory(&self, id: &AutomationId) -> Option<&CanonicalDirectory> {
        self.entry(id).and_then(|entry| entry.workspace_directory.as_ref())
    }

    /// How the runs of a task are handled.
    pub fn options(&self, id: &AutomationId) -> TaskOptions {
        self.entry(id).map(|entry| entry.options.clone()).unwrap_or_default()
    }

    /// The runs that ended since the last time this was asked, oldest first. One the user stopped, or whose
    /// task is gone, is none of them.
    pub fn take_ended(&mut self) -> Vec<EndedRun> {
        std::mem::take(&mut self.ended)
    }

    /// Whether every run of the task is refused, so starting one needs no engine.
    pub fn refuses_to_run(&self, id: &AutomationId) -> bool {
        self.entry(id).is_some_and(TaskEntry::asks_for_no_sandbox)
    }

    pub fn run(&self, run_id: &AutomationRunId) -> Option<&RunRecord> {
        self.document.runs.iter().find(|run| &run.run_id == run_id)
    }

    pub(crate) fn entries(&self) -> &[TaskEntry] {
        &self.document.tasks
    }

    /// The runs made here, in the order they were put on record.
    pub(crate) fn runs(&self) -> &[RunRecord] {
        &self.document.runs
    }

    /// Whether the user paused all tasks.
    pub const fn paused(&self) -> bool {
        self.document.paused
    }

    /// What the accounts want whose pause of all tasks, or whose end of it, has not taken effect.
    pub fn pause_wishes(&self) -> impl Iterator<Item = bool> {
        self.document.accepted.iter().filter(|change| change.account.is_some()).filter_map(|change| match change.wish {
            CloudWish::PauseAll(paused) => Some(paused),
            _ => None,
        })
    }

    /// Whether `account` wants all tasks paused, or to go on, and that has not taken effect.
    pub fn pause_wish_of(&self, account: &AccountId) -> Option<bool> {
        self.open_pause(Some(account)).map(|(_, paused)| paused)
    }

    /// Open pause/unpause wish persisted for `account` (`None` when signed out).
    pub fn pause_wish_for(&self, account: Option<&AccountId>) -> Option<bool> {
        account.and_then(|acc| self.pause_wish_of(acc))
    }

    /// Whether the pages show local tasks and the global toggle as paused under `account`.
    pub fn shown_paused_for(&self, account: Option<&AccountId>) -> bool {
        self.pause_wish_for(account).unwrap_or(self.document.paused)
    }

    /// Whether tasks are paused or a pause-all wish of `account` is persisted on disk awaiting cloud confirmation.
    pub fn is_effectively_paused_for(&self, account: Option<&AccountId>) -> bool {
        self.document.paused || self.pause_wish_for(account) == Some(true)
    }

    /// Whether a pause-all wish of `account` is on disk awaiting cloud confirmation, holding its waiting/due starts.
    pub fn has_pause_wish_for(&self, account: Option<&AccountId>) -> bool {
        self.pause_wish_for(account) == Some(true)
    }

    /// The model `id` would run on right now: its own explicit choice, or `default_model` when left on `自动`.
    pub fn effective_model(&self, id: &AutomationId, default_model: Option<&EngineModelRef>) -> Option<EngineModelRef> {
        self.entry(id).and_then(|entry| entry.options.model.clone()).or_else(|| default_model.cloned())
    }

    /// Whether `self` holds any local task or recorded run (avoiding unnecessary engine-outdated probes when empty).
    pub const fn has_local_work(&self) -> bool {
        !self.document.tasks.is_empty() || !self.document.runs.is_empty()
    }

    /// Whether an enabled local schedule or an open cloud wish requires background schedule supervision.
    pub fn has_active_local_or_wish_schedule(&self) -> bool {
        self.has_open_cloud_wishes()
            || self.document.tasks.iter().any(|entry| entry.cloud.is_none() && entry.task.enabled)
    }

    /// Whether a synchronous `tick` must acquire/warm an engine first (`!engine_ready_with_models` and a slot is due to start).
    pub fn needs_engine_for_sync_tick(
        &self,
        clock: &dyn ClockPort,
        zone: Option<&LocalZone>,
        account: Option<&AccountId>,
        engine_ready_with_models: bool,
    ) -> bool {
        !engine_ready_with_models && zone.is_some_and(|z| self.due_at_for(clock, z, account) == DueWork::Start)
    }

    /// Whether a failed `StartDueRuns` turn should record an unstarted run (storage failures cannot write one).
    pub const fn should_record_unstarted_error(error: &DomainError) -> bool {
        !matches!(error, DomainError::Storage(_) | DomainError::StorageUnconfirmed)
    }

    /// Engine sessions in `held` whose runs no longer hold the engine: terminal runs, plus `Staged`
    /// runs whose turn has not begun when `engine_outdated` requires retiring the engine.
    pub fn sessions_freeing_engine(&self, held: &[SessionId], engine_outdated: bool) -> Vec<SessionId> {
        if held.is_empty() {
            return Vec::new();
        }
        self.document
            .runs
            .iter()
            .filter(|run| run.phase.is_terminal() || (engine_outdated && run.phase == RunPhase::Staged))
            .map(|run| &run.staged.session_id)
            .filter(|session| held.contains(*session))
            .cloned()
            .collect()
    }

    /// Splits awaited linked cloud jobs against `tracked` (`None` while cloud runs are not loaded yet,
    /// or `Some` pairs of `(job, owner_account)`):
    /// - `abandoned`: jobs absent for ALL accounts (safe to stop waiting for, also for what they made);
    /// - `follow_now`: jobs tracked under `signed_in` that have not ended (or all of those while `tracked` is `None`).
    pub fn partition_awaited_cloud_jobs(
        &self,
        tracked: Option<&[(CloudJobId, AccountId)]>,
        signed_in: Option<&AccountId>,
    ) -> (BTreeSet<CloudJobId>, Vec<CloudJobId>) {
        let mut abandoned = BTreeSet::new();
        let mut follow_now = Vec::new();
        let unfinished = self.document.runs.iter().filter(|run| !run.phase.is_terminal());
        let linked =
            unfinished.flat_map(|run| run.cloud_jobs.iter().filter(|linked| !run.taken_in.contains(&linked.job)));
        for LinkedCloudJob { job, state, .. } in linked {
            if tracked.is_some_and(|known| !known.iter().any(|(k, _)| k == job)) {
                abandoned.insert(job.clone());
            } else if !state.is_terminal() && Self::is_cloud_job_followed(tracked, job, signed_in) {
                follow_now.push(job.clone());
            }
        }
        (abandoned, follow_now)
    }

    /// Whether a linked cloud `job` can still receive updates under `signed_in` given `tracked` (`None` before restore).
    pub fn is_cloud_job_followed(
        tracked: Option<&[(CloudJobId, AccountId)]>,
        job: &CloudJobId,
        signed_in: Option<&AccountId>,
    ) -> bool {
        tracked.is_none_or(|known| known.iter().any(|(k, acc)| k == job && Some(acc) == signed_in))
    }

    /// Whether a waiting run is held by an open wish: a pause of its account it was there before, or for a scheduled run
    /// that nobody starts its automation yet. Manual `run_now` runs requested after the wish are never held.
    fn is_held_by_open_wish(&self, run: &RunRecord) -> bool {
        self.is_held_by_pause_wish(run.account.as_ref(), Some(&run.run_id), run.by_hand)
            || (!run.by_hand && self.is_held(&run.automation))
    }

    fn is_held_by_pause_wish(
        &self,
        account: Option<&AccountId>,
        run_id: Option<&AutomationRunId>,
        by_hand: bool,
    ) -> bool {
        let pause = account.and_then(|_| self.open_pause(account)).filter(|(_, paused)| *paused);
        pause.is_some_and(|(pause, _)| !by_hand || run_id.is_none_or(|id| pause.runs.contains(id)))
    }

    /// Single domain rule deciding whether a run of `automation` (claimed by `claimant` if already on record,
    /// or to be claimed by `facts.account` if `None`) may be handed over right now.
    pub fn may_start(
        &self,
        automation: &AutomationId,
        claimant: Option<&Option<AccountId>>,
        by_hand: bool,
        now: UtcTimestamp,
        monotonic: MonotonicInstant,
        facts: &StartFacts,
    ) -> StartVerdict {
        self.may_start_run(automation, claimant.map(|account| (account, None)), by_hand, now, monotonic, facts)
    }

    fn may_start_run(
        &self,
        automation: &AutomationId,
        claimant: Option<(&Option<AccountId>, Option<&AutomationRunId>)>,
        by_hand: bool,
        now: UtcTimestamp,
        monotonic: MonotonicInstant,
        facts: &StartFacts,
    ) -> StartVerdict {
        let Some(entry) = self.entry(automation) else {
            return StartVerdict::Refused;
        };
        if entry.asks_for_no_sandbox() || (!by_hand && self.is_held(automation)) {
            return StartVerdict::Refused;
        }
        let effective_account = claimant.map_or(facts.account.as_ref(), |(claimed, _)| claimed.as_ref());
        if let Some((_, run_id)) = claimant
            && self.is_held_by_pause_wish(effective_account, run_id, by_hand)
        {
            return StartVerdict::Wait(RunWaitReason::BehindAnotherRun);
        }
        if !by_hand && (self.is_effectively_paused_for(effective_account) || !entry.task.enabled) {
            return StartVerdict::Refused;
        }
        match claimant {
            Some((claimed_by, _)) => {
                if let Err(wait) =
                    RunRecord::check_account(claimed_by.as_ref(), facts.account.as_ref(), facts.account_known)
                {
                    return wait;
                }
            }
            None if !by_hand => {
                if let Err(wait) =
                    RunRecord::check_account(facts.account.as_ref(), facts.account.as_ref(), facts.account_known)
                {
                    return wait;
                }
            }
            None => {}
        }
        if self.is_taken_at(now, monotonic, facts.account.as_ref(), facts.account_known) {
            return StartVerdict::Wait(RunWaitReason::BehindAnotherRun);
        }
        let needs_balance = !by_hand
            && !facts.balance_known
            && entry
                .options
                .model
                .as_ref()
                .or(facts.saved_default.as_ref())
                .is_none_or(|model| (facts.payer_of)(&model.provider_id) == ModelPayer::Platform);
        if needs_balance {
            return StartVerdict::AwaitBalance;
        }
        if !by_hand && !facts.models_known {
            return StartVerdict::AwaitModels;
        }
        if !facts.engine_takes_runs {
            return StartVerdict::Wait(RunWaitReason::ForEngine);
        }
        StartVerdict::Proceed {
            account: facts.account.clone(),
            model: self.effective_model(automation, facts.default_model.as_ref()),
        }
    }

    /// Why a recorded waiting run is waiting right now (`None` when the run is not waiting).
    pub fn run_wait_reason(
        &self,
        run: &RunRecord,
        now: UtcTimestamp,
        monotonic: MonotonicInstant,
        facts: &StartFacts,
    ) -> Option<RunWaitReason> {
        if !run.phase.is_waiting() {
            return None;
        }
        if let Err(StartVerdict::Wait(reason)) =
            RunRecord::check_account(run.account.as_ref(), facts.account.as_ref(), true)
        {
            return Some(reason);
        }
        let ahead_in_queue = self
            .document
            .runs
            .iter()
            .find(|other| {
                other.phase.is_waiting()
                    && !self.is_held_by_open_wish(other)
                    && other.is_of_account(facts.account.as_ref())
            })
            .is_some_and(|first| first.run_id != run.run_id);
        if ahead_in_queue {
            return Some(RunWaitReason::BehindAnotherRun);
        }
        Some(
            match self.may_start_run(
                &run.automation,
                Some((&run.account, Some(&run.run_id))),
                run.by_hand,
                now,
                monotonic,
                facts,
            ) {
                StartVerdict::Wait(reason) => reason,
                StartVerdict::AwaitAccount | StartVerdict::AwaitBalance => RunWaitReason::ForBalance,
                StartVerdict::Proceed { .. } | StartVerdict::AwaitModels | StartVerdict::Refused => match run.phase {
                    RunPhase::WaitsForEngine => RunWaitReason::ForEngine,
                    _ => RunWaitReason::BehindAnotherRun,
                },
            },
        )
    }

    /// Decides what the next schedule poll must do from `facts`, unifying prerequisite and due checks.
    pub fn decide_schedule(
        &self,
        clock: &dyn ClockPort,
        zone: &LocalZone,
        looks_again: bool,
        zone_rested: bool,
        facts: &StartFacts,
    ) -> Option<ScheduleDecision> {
        let due = self.due_at_for(clock, zone, facts.account.as_ref());
        let has_unfinished = self.has_unfinished_for(facts.account.as_ref(), facts.account_known);
        let need = match due {
            DueWork::Start => ScheduleDecision::Start,
            DueWork::Waits if looks_again => ScheduleDecision::Start,
            DueWork::Passed if has_unfinished => ScheduleDecision::LookUp,
            DueWork::Passed => ScheduleDecision::Ledger,
            DueWork::Nothing if looks_again && has_unfinished => ScheduleDecision::LookUp,
            // Once the disk takes something again, so that what was changed here is carried out.
            DueWork::Nothing if looks_again && self.owes_here(facts.account.as_ref()) => ScheduleDecision::Ledger,
            DueWork::Nothing if self.goes_by_the_wall() && zone_rested => ScheduleDecision::Zone,
            DueWork::Waits | DueWork::Nothing => return None,
        };
        if need == ScheduleDecision::LookUp && !facts.account_known {
            return Some(ScheduleDecision::AwaitAccount { for_start: false });
        }
        if need != ScheduleDecision::Start {
            return Some(need);
        }
        if !facts.account_known {
            return Some(ScheduleDecision::AwaitAccount { for_start: true });
        }
        let (now, monotonic) = (clock.now_utc(), clock.monotonic());
        if let Some(cand) = self.runnable_candidates(now, zone, facts.account.as_ref(), true).into_iter().next() {
            match self.may_start_run(cand.automation, cand.claimant, cand.by_hand, now, monotonic, facts) {
                StartVerdict::AwaitAccount => return Some(ScheduleDecision::AwaitAccount { for_start: true }),
                StartVerdict::AwaitBalance => return Some(ScheduleDecision::AwaitBalance),
                StartVerdict::AwaitModels => return Some(ScheduleDecision::AwaitModels),
                StartVerdict::Proceed { .. } | StartVerdict::Wait(_) | StartVerdict::Refused => {}
            }
        } else if !facts.models_known {
            return Some(ScheduleDecision::AwaitModels);
        }
        Some(ScheduleDecision::Start)
    }

    /// Whether a task that is due has a time of the day, which the clock on the wall decides.
    pub fn goes_by_the_wall(&self) -> bool {
        self.document.tasks.iter().any(|TaskEntry { task, .. }| task.next_due.is_some() && task.is_on_the_wall())
    }

    /// The run of `automation` that waits to begin for `account`. It stands for every slot that comes meanwhile.
    fn in_line(&self, automation: &AutomationId, account: Option<&AccountId>) -> Option<&RunRecord> {
        self.document
            .runs
            .iter()
            .find(|run| &run.automation == automation && run.phase.is_waiting() && run.is_of_account(account))
    }

    /// The oldest waiting run belonging to `account` that may still start: a scheduled waiting run
    /// requires automations not paused for `account`, one that is started here, and its task still enabled;
    /// a manual `run_now` run starts unless it was already waiting before `account`'s open `pause_wish(true)` was pressed.
    fn next_waiting_to_start(&self, account: Option<&AccountId>) -> Option<&RunRecord> {
        self.document.runs.iter().find(|run| {
            run.phase.is_waiting()
                && !self.is_held_by_open_wish(run)
                && run.is_of_account(account)
                && (run.by_hand
                    || (!self.is_effectively_paused_for(account)
                        && self.task(&run.automation).is_some_and(|task| task.enabled)))
        })
    }

    /// Single ordered list of runnable waiting runs and due task slots at `now`, read by both
    /// [`Self::decide_schedule`] and [`ScheduleCadence::begin_turn`].
    fn runnable_candidates(
        &self,
        now: UtcTimestamp,
        zone: &LocalZone,
        account: Option<&AccountId>,
        account_known: bool,
    ) -> Vec<StartCandidate<'_>> {
        let mut out = Vec::new();
        for run in &self.document.runs {
            let eligible = run.phase.is_waiting()
                && !self.is_held_by_open_wish(run)
                && (!account_known || run.is_of_account(account))
                && (run.by_hand
                    || (!self.is_effectively_paused_for(run.account.as_ref())
                        && self.task(&run.automation).is_some_and(|task| task.enabled)));
            if eligible {
                out.push(StartCandidate {
                    run_id: run.run_id.clone(),
                    automation: &run.automation,
                    claimant: Some((&run.account, Some(&run.run_id))),
                    by_hand: run.by_hand,
                });
            }
        }
        if !self.is_effectively_paused_for(account.filter(|_| account_known)) {
            let mut due: Vec<_> = self
                .document
                .tasks
                .iter()
                .filter(|entry| entry.task.next_due.is_some() && !self.is_held(&entry.task.id))
                .collect();
            due.sort_by_key(|entry| entry.task.next_due);
            for entry in due {
                let task = &entry.task;
                if let DueAction::Fire(slot) = evaluate(&task.schedule_state(), now, zone).action
                    && !entry.asks_for_no_sandbox()
                    && self.blocking_run_for_slot(&task.id, slot.slot, now, zone).is_none()
                    && (!account_known || self.in_line(&task.id, account).is_none())
                    && let Ok(run_id) = self.next_run_id_for_slot(&task.id, slot.slot, now)
                {
                    out.push(StartCandidate { run_id, automation: &task.id, claimant: None, by_hand: false });
                }
            }
        }
        out
    }

    /// Marks any run whose start lies more than [`SETBACK_RELEASE_GRACE_MS`] ahead of `now` as
    /// belonging to another clock so its slot is released while its record stays in history.
    fn release_other_clock_runs(&mut self, now: UtcTimestamp) -> bool {
        let mut released = false;
        for run in &mut self.document.runs {
            if !run.from_other_clock && run.is_of_other_clock(now) {
                run.from_other_clock = true;
                released = true;
            }
        }
        released
    }

    fn has_unreleased_other_clock_runs(&self, now: UtcTimestamp) -> bool {
        self.document.runs.iter().any(|run| !run.from_other_clock && run.is_of_other_clock(now))
    }

    /// An earlier local run on the current clock or a cloud-served record (`cloud_runs` / `cloud_passes`,
    /// checked by `slot`'s own time) that blocks running `(automation, slot)` again.
    fn blocking_run_for_slot(
        &self,
        automation: &AutomationId,
        slot: UtcTimestamp,
        now: UtcTimestamp,
        zone: &LocalZone,
    ) -> Option<(AutomationRunId, RunPhase)> {
        if let Some(run) = self.document.runs.iter().find(|run| {
            &run.automation == automation && run.slot == slot && !run.is_unstarted() && !run.is_of_other_clock(now)
        }) {
            return Some((run.run_id.clone(), run.phase.clone()));
        }
        let entry = self.entry(automation)?;
        let phase = entry.cloud_served_phase(slot, zone, &self.document.cloud_runs)?;
        let run_id = run_id_for(automation, slot).ok()?;
        Some((run_id, phase))
    }

    fn unstarted_run_for_slot(
        &self,
        automation: &AutomationId,
        slot: UtcTimestamp,
        now: UtcTimestamp,
    ) -> Option<AutomationRunId> {
        self.document
            .runs
            .iter()
            .find(|run| {
                &run.automation == automation && run.slot == slot && run.is_unstarted() && !run.is_of_other_clock(now)
            })
            .map(|run| run.run_id.clone())
    }

    fn next_run_id_for_slot(
        &self,
        automation: &AutomationId,
        slot: UtcTimestamp,
        now: UtcTimestamp,
    ) -> Result<AutomationRunId, IdError> {
        for occurrence in 0u32.. {
            let candidate = run_id_for_occurrence(automation, slot, occurrence)?;
            match self.run(&candidate) {
                None => return Ok(candidate),
                Some(run) if run.is_unstarted() && !run.is_of_other_clock(now) => return Ok(candidate),
                Some(_) => continue,
            }
        }
        unreachable!("u32 occurrence space exhausted")
    }

    /// Whether `run` rests while `account` is signed in: it belongs to another one, and no turn of it can be at work.
    /// It keeps its place in line until that account is back. One that is staged waits for its switch; one that was
    /// being sent as this ended is known to rest once the engine says that it does not have it.
    fn rests(&self, run: &RunRecord, account: Option<&AccountId>, account_known: bool) -> bool {
        account_known
            && !run.is_of_account(account)
            && !self.is_unwanted(run)
            && (run.phase == RunPhase::Staged || self.not_here.contains(&run.run_id))
    }

    /// Whether any sent run occupies the engine for `account`, so the next one has to wait: it is to find what
    /// that one leaves. One that [`Self::rests`] does not block `account`. One whose turn is over and that only waits
    /// for the cloud is waited for as long as its task lets a run work (timed monotonically so wall-clock setbacks
    /// cannot extend the wait), and not at all once nobody wants it any more.
    fn is_taken_for(&self, clock: &dyn ClockPort, account: Option<&AccountId>, account_known: bool) -> bool {
        self.is_taken_at(clock.now_utc(), clock.monotonic(), account, account_known)
    }

    fn is_taken_at(
        &self,
        now: UtcTimestamp,
        monotonic: MonotonicInstant,
        account: Option<&AccountId>,
        account_known: bool,
    ) -> bool {
        self.document.runs.iter().filter(|run| run.phase.is_sent()).any(|run| {
            if self.rests(run, account, account_known) {
                return false;
            }
            let only_waits = run.waits_for_cloud(&BTreeSet::new(), true) || run.waits_for_return();
            let is_at_work = !only_waits || self.at_work.contains_key(&run.run_id);
            let limit_ms = self.options(&run.automation).limit().as_millis();
            let wall_ms = u128::try_from(now.epoch_millis().saturating_sub(run.started_at.epoch_millis())).unwrap_or(0);
            let mono_ms = self
                .seen_since
                .get(&run.run_id)
                .map_or(0, |since| u128::from(monotonic.saturating_elapsed_since(*since)) / 1_000_000);
            let may_work = wall_ms.max(mono_ms) < limit_ms;
            is_at_work || (may_work && !self.is_unwanted(run))
        })
    }

    /// Whether a run that was sent has not ended.
    pub fn has_unfinished(&self) -> bool {
        self.document.runs.iter().any(|run| run.phase.is_sent())
    }

    /// Whether a sent run needs following under `account`: every one but those of another account that rest, and one of
    /// `account` that is over with an answer still to be read.
    pub fn has_unfinished_for(&self, account: Option<&AccountId>, account_known: bool) -> bool {
        self.document.runs.iter().any(|run| {
            (run.phase.is_sent() && !self.rests(run, account, account_known))
                || (run.is_answer_unread && (!account_known || run.is_of_account(account)))
        })
    }

    /// The cloud jobs of runs nobody wants any more, as far as they are not known to have ended.
    pub fn unwanted_cloud_jobs(&self) -> impl Iterator<Item = &CloudJobId> {
        let unwanted = self.document.runs.iter().filter(|run| !run.cloud_jobs.is_empty() && self.is_unwanted(run));
        unwanted.flat_map(|run| &run.cloud_jobs).filter(|linked| !linked.state.is_terminal()).map(|linked| &linked.job)
    }

    /// Who goes on with what `job` made.
    pub fn waiter_of(&self, job: &CloudJobId) -> JobWaiter {
        let of = self.document.runs.iter().find(|run| run.cloud_jobs.iter().any(|linked| linked.job == *job));
        match of {
            None => JobWaiter::Chat,
            Some(run) if run.phase.is_terminal() || self.is_unwanted(run) => JobWaiter::Nobody,
            Some(_) => JobWaiter::Run,
        }
    }

    /// What a tick at `clock` has to do (signed-out / account-less view). Changes nothing.
    pub fn due_at(&self, clock: &dyn ClockPort, zone: &LocalZone) -> DueWork {
        self.due_at_for(clock, zone, None)
    }

    /// What a tick at `clock` has to do for `account`. Waiting runs of another account stay frozen and do not trigger
    /// an engine start under `account`; slots that will be refused (`Duplicate` or unsandboxed) never ask for an engine.
    pub fn due_at_for(&self, clock: &dyn ClockPort, zone: &LocalZone, account: Option<&AccountId>) -> DueWork {
        let now = clock.now_utc();
        let is_taken = self.is_taken_for(clock, account, true);
        let mut due = match self.next_waiting_to_start(account).map(|run| &run.phase) {
            Some(RunPhase::Queued) if !is_taken => return DueWork::Start,
            Some(_) => DueWork::Waits,
            None => DueWork::Nothing,
        };
        if due == DueWork::Nothing && self.has_unreleased_other_clock_runs(now) {
            due = DueWork::Passed;
        }
        if self.is_effectively_paused_for(account) {
            return due;
        }
        for entry in
            self.document.tasks.iter().filter(|entry| entry.task.next_due.is_some() && !self.is_held(&entry.task.id))
        {
            let task = &entry.task;
            let decision = evaluate(&task.schedule_state(), now, zone);
            match decision.action {
                DueAction::Fire(slot) => {
                    let starts = !entry.asks_for_no_sandbox()
                        && self.blocking_run_for_slot(&task.id, slot.slot, now, zone).is_none()
                        && self.in_line(&task.id, account).is_none();
                    if starts && !is_taken {
                        return DueWork::Start;
                    }
                    if due == DueWork::Nothing {
                        due = DueWork::Passed;
                    }
                }
                DueAction::SkipMissed { .. } => {
                    if due == DueWork::Nothing {
                        due = DueWork::Passed;
                    }
                }
                DueAction::Wait if decision.next_due != task.next_due => {
                    if due == DueWork::Nothing {
                        due = DueWork::Passed;
                    }
                }
                DueAction::Wait => {}
            }
        }
        due
    }

    pub fn apply(&mut self, command: Command, ctx: &AutomationContext<'_>) -> Result<Snapshot, DomainError> {
        match command {
            Command::SetEnabled { id, enabled } => self.set_enabled(&id, enabled, ctx)?,
            Command::SetPaused { paused } => self.set_paused(paused, ctx)?,
            Command::UpdateTask { id, edit } => self.update_task(&id, edit, ctx)?,
            Command::DeleteTask { id } => self.delete_task(&id, ctx)?,
            Command::Tick => {
                self.tick(ctx)?;
            }
            Command::RunSettled { run, outcome } => {
                self.settle(&run, outcome, ctx)?;
            }
        }
        Ok(self.snapshot())
    }

    /// Adds or replaces a task, which runs in the automatic tier. An enabled task is next due at its
    /// first slot after now. One that is replaced stays in its project, and its runs are handled as before.
    pub fn upsert_task(&mut self, task: AutomationTask, ctx: &AutomationContext<'_>) -> Result<(), DomainError> {
        let (project, options) = (self.workspace_directory(&task.id).cloned(), self.options(&task.id));
        self.upsert_task_in(task, project, options, ctx)
    }

    /// The same for a task whose runs work in `project`, `None` for the engine's own folder, and are
    /// handled as `options` say. One that cannot be written is not there.
    pub fn upsert_task_in(
        &mut self,
        task: AutomationTask,
        project: Option<CanonicalDirectory>,
        options: TaskOptions,
        ctx: &AutomationContext<'_>,
    ) -> Result<(), DomainError> {
        task.schedule.validate()?;
        let (cloud, cloud_passes) = (self.cloud_place(&task.id).cloned(), self.cloud_passes(&task.id).to_vec());
        let mut entry = TaskEntry { task, agent: None, workspace_directory: project, options, cloud, cloud_passes };
        entry.task.next_due =
            entry.next_from(ctx.clock.now_utc(), ctx.zone, self.document.paused, &self.document.cloud_runs);
        let before = self.document.clone();
        match self.document.tasks.iter_mut().find(|existing| existing.task.id == entry.task.id) {
            Some(existing) => *existing = entry,
            None => self.document.tasks.push(entry),
        }
        self.persist_or_restore(before, ctx)
    }

    /// Changes a task. A run it already has goes on with what it was told, and one that has yet to begin is told
    /// what the task says then. A new schedule counts from now. When the change cannot be written the task stays
    /// as it was.
    pub fn update_task(
        &mut self,
        id: &AutomationId,
        edit: TaskEdit,
        ctx: &AutomationContext<'_>,
    ) -> Result<(), DomainError> {
        let TaskEdit { name, prompt, schedule, project, notify, max_minutes } = edit;
        if [&name, &prompt].into_iter().flatten().any(|text| text.trim().is_empty()) {
            return Err(DomainError::BlankTask);
        }
        schedule.as_ref().map_or(Ok(()), ScheduleSpec::validate)?;
        let (now, paused) = (ctx.clock.now_utc(), self.document.paused);
        let cloud_runs = &self.document.cloud_runs;
        let entry =
            self.document.tasks.iter_mut().find(|entry| &entry.task.id == id).ok_or(DomainError::UnknownAutomation)?;
        let before = entry.clone();
        let task = &mut entry.task;
        task.name = name.unwrap_or_else(|| std::mem::take(&mut task.name));
        task.prompt = prompt.unwrap_or_else(|| std::mem::take(&mut task.prompt));
        if let Some(schedule) = schedule.filter(|schedule| *schedule != task.schedule) {
            (task.schedule, task.anchor) = (schedule, now);
            entry.task.next_due = entry.next_from(now, ctx.zone, paused, cloud_runs);
        }
        entry.workspace_directory = project.or_else(|| entry.workspace_directory.take());
        let options = &mut entry.options;
        options.notify = notify.unwrap_or(options.notify);
        options.max_minutes = max_minutes.unwrap_or(options.max_minutes);
        let written = self.persist(ctx);
        if let (Err(_), Some(entry)) = (&written, self.entry_mut(id)) {
            *entry = before;
        }
        written
    }

    /// Removes a task with the runs it had. One that was sent and has not ended stays on the record until
    /// [`Self::follow`] has stopped it and [`Self::forget_deleted`] lets it go. When the removal cannot
    /// be written the task stays.
    pub fn delete_task(&mut self, id: &AutomationId, ctx: &AutomationContext<'_>) -> Result<(), DomainError> {
        if self.task(id).is_none() {
            return Err(DomainError::UnknownAutomation);
        }
        let before = self.document.clone();
        self.document.tasks.retain(|entry| &entry.task.id != id);
        self.document.runs.retain(|run| &run.automation != id || run.phase.is_sent());
        self.document.cloud_runs.retain(|run| &run.automation != id);
        self.document.accepted.retain(|change| change.wish.target() != Some(id));
        self.persist_or_restore(before, ctx)
    }

    /// Lets go of the runs of removed tasks that have ended.
    pub fn forget_deleted(&mut self, ctx: &AutomationContext<'_>) {
        let ended = self.document.runs.iter().filter(|run| run.phase.is_terminal());
        let gone: BTreeSet<AutomationRunId> =
            ended.filter(|run| self.task(&run.automation).is_none()).map(|run| run.run_id.clone()).collect();
        if !gone.is_empty() {
            self.document.runs.retain(|run| !gone.contains(&run.run_id));
            // What cannot be written now is written with the next change.
            self.persist(ctx).ok();
        }
    }

    /// Turns a task on or off. Slots that passed while it was off are not caught up, and what waited for its turn for
    /// whoever is signed in as it was switched off does not begin. When it cannot be written the task stays as it was.
    pub fn set_enabled(
        &mut self,
        id: &AutomationId,
        enabled: bool,
        ctx: &AutomationContext<'_>,
    ) -> Result<(), DomainError> {
        let ends = self.runs_a_stop_ends(Some(id), ctx.unattended.current_account().as_ref());
        self.turn_task(id, enabled, &ends, ctx)
    }

    /// [`Self::set_enabled`], which `ends` these runs when it was wanted while they waited.
    fn turn_task(
        &mut self,
        id: &AutomationId,
        enabled: bool,
        ends: &BTreeSet<AutomationRunId>,
        ctx: &AutomationContext<'_>,
    ) -> Result<(), DomainError> {
        let (now, paused) = (ctx.clock.now_utc(), self.document.paused);
        let before = self.document.clone();
        self.note_pending_attempt_clock(now);
        let cloud_runs = &self.document.cloud_runs;
        let entry =
            self.document.tasks.iter_mut().find(|entry| &entry.task.id == id).ok_or(DomainError::UnknownAutomation)?;
        entry.task.enabled = enabled;
        entry.task.next_due = entry.next_from(now, ctx.zone, paused, cloud_runs);
        if !enabled {
            self.cancel_waiting(now, |run| ends.contains(&run.run_id));
        }
        self.persist_or_restore(before, ctx)
    }

    /// The runs `of` that wait for their turn do not begin.
    fn cancel_waiting(&mut self, now: UtcTimestamp, of: impl Fn(&RunRecord) -> bool) {
        let runs = self.document.runs.iter_mut().filter(|run| run.phase.is_waiting() && of(run));
        for run in runs {
            (run.phase, run.updated_at) = (RunPhase::Cancelled, now);
        }
    }

    /// Pauses all tasks or lets them go on. While they are paused none is due; a run that has started goes
    /// on, one that waits for its turn does not begin, and the user can still start one. What passed meanwhile is
    /// not made up for. When it cannot be stored, everything stays as it was.
    pub fn set_paused(&mut self, paused: bool, ctx: &AutomationContext<'_>) -> Result<(), DomainError> {
        let current = ctx.unattended.current_account();
        self.set_paused_for(current.as_ref(), paused, ctx)
    }

    /// `paused` takes effect for `account`, with what it wanted of that before. It ends the runs of that account that
    /// waited as it was wanted, and no other.
    pub fn set_paused_for(
        &mut self,
        account: Option<&AccountId>,
        paused: bool,
        ctx: &AutomationContext<'_>,
    ) -> Result<(), DomainError> {
        let wanted = self.open_pause(account).map(|(change, paused)| (paused, change.runs.clone()));
        if self.document.paused == paused && wanted.is_none() {
            return Ok(());
        }
        let ends = match wanted {
            Some((true, runs)) => runs,
            _ => self.runs_a_stop_ends(None, account),
        };
        let before = self.document.clone();
        let now = ctx.clock.now_utc();
        self.note_pending_attempt_clock(now);
        self.forget_pause(account);
        self.document.paused = paused;
        let cloud_runs = &self.document.cloud_runs;
        for entry in &mut self.document.tasks {
            entry.task.next_due = entry.next_from(now, ctx.zone, paused, cloud_runs);
        }
        if paused {
            self.cancel_waiting(now, |run| ends.contains(&run.run_id));
        }
        self.persist_or_restore(before, ctx)
    }

    fn forget_pause(&mut self, account: Option<&AccountId>) {
        self.document
            .accepted
            .retain(|change| !matches!(change.wish, CloudWish::PauseAll(_)) || change.account.as_ref() != account);
    }

    /// The cloud of `account` is asked to do as it wants now, which is on disk first.
    fn pause_is_sent(&mut self, account: Option<&AccountId>, ctx: &AutomationContext<'_>) -> Result<(), DomainError> {
        let before = self.document.clone();
        for change in &mut self.document.accepted {
            change.is_sent |= matches!(change.wish, CloudWish::PauseAll(_)) && change.account.as_ref() == account;
        }
        self.persist_or_restore(before, ctx)
    }

    /// The cloud of `account` answered to its wish for `paused`, unless it wants something else by now.
    fn finish_pause(
        &mut self,
        account: &AccountId,
        paused: bool,
        succeeded: bool,
        ctx: &AutomationContext<'_>,
    ) -> Result<(), DomainError> {
        if self.pause_wish_of(account) != Some(paused) {
            return Ok(());
        }
        if succeeded {
            return self.set_paused_for(Some(account), paused, ctx);
        }
        let before = self.document.clone();
        self.forget_pause(Some(account));
        self.persist_or_restore(before, ctx)
    }

    /// The clock on the wall is in another time zone now: what still has to come at a time of the day comes
    /// at that time there. What is due already stays due.
    pub fn moved_to_zone(&mut self, ctx: &AutomationContext<'_>) {
        let (now, paused) = (ctx.clock.now_utc(), self.document.paused);
        let mut moved = false;
        let cloud_runs = &self.document.cloud_runs;
        for entry in &mut self.document.tasks {
            if entry.task.is_on_the_wall() && entry.task.next_due.is_some_and(|due| due > now) {
                let next_due = entry.next_from(now, ctx.zone, paused, cloud_runs);
                moved |= next_due != entry.task.next_due;
                entry.task.next_due = next_due;
            }
        }
        if moved {
            // What cannot be written now is written with the next change.
            self.persist(ctx).ok();
        }
    }

    /// Re-evaluates future `next_due` cursors against `ctx.clock`, pulls back any schedule left past its
    /// next slot after a wall-clock setback, settles the active account's leftover `pause_wish` when it has
    /// no cloud schedules, and releases runs from another clock (> 5 min ahead of `now`).
    pub fn realign_schedules(&mut self, ctx: &AutomationContext<'_>) {
        if let Some(acc) = ctx.unattended.current_account()
            && let Some(want) = self.pause_wish_of(&acc)
            && self.in_cloud_of(&acc).next().is_none()
        {
            self.set_paused_for(Some(&acc), want, ctx).ok();
        }
        let now = ctx.clock.now_utc();
        let mut moved = self.release_other_clock_runs(now) | self.note_pending_attempt_clock(now);
        let paused = self.document.paused;
        let cloud_runs = &self.document.cloud_runs;
        for entry in &mut self.document.tasks {
            if let Some(due) = entry.task.next_due.filter(|due| *due > now) {
                if matches!(entry.task.schedule, ScheduleSpec::Interval { .. }) && entry.task.anchor > now {
                    let decision = evaluate(&entry.task.schedule_state(), now, ctx.zone);
                    if decision.next_due != entry.task.next_due {
                        entry.task.anchor = now;
                        moved = true;
                    }
                }
                let next_due =
                    Some(entry.next_from(now, ctx.zone, paused, cloud_runs).map_or(due, |cand| cand.min(due)));
                if next_due != entry.task.next_due {
                    entry.task.next_due = next_due;
                    moved = true;
                }
            }
        }
        if moved {
            self.persist(ctx).ok();
        }
    }

    /// Evaluates every schedule at the clock's instant and starts what is due, one after the other in the order
    /// it came: a run that finds another one at work waits on record. A slot is used up only together with its
    /// recorded run: when the run cannot be recorded, the task's due cursor stays as it was and the next tick
    /// starts the same slot.
    pub fn tick(&mut self, ctx: &AutomationContext<'_>) -> Result<TickReport, DomainError> {
        let now = ctx.clock.now_utc();
        let before = self.document.clone();
        self.release_other_clock_runs(now);
        self.note_pending_attempt_clock(now);
        let mut report = TickReport::default();
        self.start_waiting(&mut report, ctx)?;
        let tasks = self.document.tasks.iter().map(|entry| &entry.task);
        let mut due: Vec<_> = tasks.map(|task| (task.next_due, task.id.clone())).collect();
        due.sort_by_key(|(due, _)| *due);
        for (_, id) in due {
            self.apply_due(&id, now, &mut report, ctx)?;
        }
        // Looking whether a run still has to wait changes nothing.
        if self.unsaved || self.document != before {
            self.persist(ctx)?;
        }
        Ok(report)
    }

    /// Starts a run on the user's request: now, or once the runs before it have ended. One of the task that waits
    /// already is that run. Refused while the task has one at work.
    pub fn run_now(&mut self, id: &AutomationId, ctx: &AutomationContext<'_>) -> Result<BeginOutcome, DomainError> {
        self.run_now_for(id, None, ctx)
    }

    /// [`Self::run_now`], which `by` pressed while they were signed in: theirs, and it waits for them when somebody else
    /// is by now.
    pub fn run_now_for(
        &mut self,
        id: &AutomationId,
        by: Option<&AccountId>,
        ctx: &AutomationContext<'_>,
    ) -> Result<BeginOutcome, DomainError> {
        if self.task(id).is_none() {
            return Err(DomainError::UnknownAutomation);
        }
        let facts = ctx.unattended.start_facts();
        let is_at_work =
            |run: &RunRecord| run.phase.is_sent() && !self.rests(run, facts.account.as_ref(), facts.account_known);
        if self.document.runs.iter().any(|run| &run.automation == id && is_at_work(run)) {
            return Err(DomainError::AlreadyRunning);
        }
        let slot = DueSlot { automation: id.clone(), slot: ctx.clock.now_utc(), catch_up: false, coalesced: 1 };
        self.begin_as(&slot, by, true, ctx)
    }

    /// Puts on record that what was due at `at` got no engine because of `reason`. It stays due: the next tick
    /// starts it, for as long as its task makes up for a slot that late.
    pub fn record_unstarted(
        &mut self,
        at: UtcTimestamp,
        reason: RunFailureReason,
        ctx: &AutomationContext<'_>,
    ) -> Result<(), DomainError> {
        let mut unstarted = Vec::new();
        for entry in
            self.document.tasks.iter().filter(|entry| !entry.asks_for_no_sandbox() && !self.is_held(&entry.task.id))
        {
            let task = &entry.task;
            let has_one = self.document.runs.iter().any(|run| run.automation == task.id && !run.phase.is_terminal());
            let DueAction::Fire(DueSlot { slot, catch_up, .. }) = evaluate(&task.schedule_state(), at, ctx.zone).action
            else {
                continue;
            };
            if has_one || self.blocking_run_for_slot(&task.id, slot, at, ctx.zone).is_some() {
                continue;
            }
            let run_id = self.next_run_id_for_slot(&task.id, slot, at)?;
            if self.run(&run_id).is_some() {
                continue;
            }
            unstarted.push(RunRecord {
                run_id: run_id.clone(),
                automation: task.id.clone(),
                slot,
                catch_up,
                staged: StagedPromptRef {
                    run_id,
                    session_id: ctx.ids.mint_session_id()?,
                    message_id: ctx.ids.mint_message_id()?,
                },
                phase: RunPhase::Failed { reason },
                stop_wanted: false,
                waited_for_engine: false,
                was_accepted: false,
                project: None,
                started_at: at,
                updated_at: at,
                cloud_jobs: Vec::new(),
                taken_in: BTreeSet::new(),
                summary: None,
                is_answer_unread: false,
                was_sign_in_unreadable: false,
                account: ctx.unattended.current_account(),
                from_other_clock: false,
                by_hand: false,
            });
        }
        if unstarted.is_empty() {
            return Ok(());
        }
        let tasks: BTreeSet<AutomationId> = unstarted.iter().map(|run| run.automation.clone()).collect();
        self.document.runs.extend(unstarted);
        tasks.iter().for_each(|task| self.prune_history(task));
        self.persist(ctx)
    }

    /// Starts the run of `slot` unless the slot already has one or a run of its task still waits. The run is
    /// recorded before staging; if it cannot be recorded, or the engine does not confirm that it is unattended,
    /// nothing is sent and the slot has no run. While another run is at work or waits, and while the engine
    /// takes no run, it is only recorded and waits. One of a task that asks for no sandbox is recorded as
    /// refused, and nothing else happens.
    pub fn begin(&mut self, slot: &DueSlot, ctx: &AutomationContext<'_>) -> Result<BeginOutcome, DomainError> {
        self.begin_as(slot, None, false, ctx)
    }

    fn begin_as(
        &mut self,
        slot: &DueSlot,
        by: Option<&AccountId>,
        by_hand: bool,
        ctx: &AutomationContext<'_>,
    ) -> Result<BeginOutcome, DomainError> {
        let (now, monotonic) = (ctx.clock.now_utc(), ctx.clock.monotonic());
        self.release_other_clock_runs(now);
        let facts = ctx.unattended.start_facts();
        let current = by.cloned().or_else(|| facts.account.clone());
        let is_away = facts.account_known && current != facts.account;
        let existing = if by_hand {
            self.in_line(&slot.automation, current.as_ref())
                .filter(|run| !self.is_held_by_open_wish(run))
                .map(|run| (run.run_id.clone(), run.phase.clone()))
        } else {
            self.blocking_run_for_slot(&slot.automation, slot.slot, now, ctx.zone).or_else(|| {
                self.in_line(&slot.automation, current.as_ref()).map(|r| (r.run_id.clone(), r.phase.clone()))
            })
        };
        if let Some((run_id, phase)) = existing {
            return Ok(BeginOutcome::Duplicate { run_id, phase });
        }
        let run_id = self.next_run_id_for_slot(&slot.automation, slot.slot, now)?;
        let entry = self.entry(&slot.automation).ok_or(DomainError::UnknownAutomation)?;
        let refused = entry.asks_for_no_sandbox();
        let staged = StagedPromptRef {
            run_id: run_id.clone(),
            session_id: ctx.ids.mint_session_id()?,
            message_id: ctx.ids.mint_message_id()?,
        };
        let has_waiting = self.next_waiting_to_start(current.as_ref()).is_some();
        let verdict = self.may_start(&slot.automation, None, by_hand, now, monotonic, &facts);
        let phase = if refused {
            RunPhase::Failed { reason: RunFailureReason::UnsandboxedRefused }
        } else if has_waiting || is_away {
            RunPhase::Queued
        } else {
            match verdict {
                StartVerdict::Proceed { .. } => RunPhase::PendingStage,
                StartVerdict::Wait(RunWaitReason::ForEngine) => RunPhase::WaitsForEngine,
                StartVerdict::Wait(_)
                | StartVerdict::AwaitAccount
                | StartVerdict::AwaitBalance
                | StartVerdict::AwaitModels
                | StartVerdict::Refused => RunPhase::Queued,
            }
        };
        let run = RunRecord {
            run_id: run_id.clone(),
            automation: slot.automation.clone(),
            slot: slot.slot,
            catch_up: slot.catch_up,
            waited_for_engine: phase == RunPhase::WaitsForEngine,
            was_accepted: false,
            project: None,
            staged,
            phase,
            stop_wanted: false,
            started_at: now,
            updated_at: now,
            cloud_jobs: Vec::new(),
            taken_in: BTreeSet::new(),
            summary: None,
            is_answer_unread: false,
            was_sign_in_unreadable: false,
            account: current,
            from_other_clock: false,
            by_hand,
        };
        let phase = if run.phase == RunPhase::PendingStage {
            self.start(run, ctx)?
        } else {
            let phase = run.phase.clone();
            self.record(run, ctx).map(|()| {
                if refused {
                    self.has_ended(&run_id);
                    // The next change writes the shorter history.
                    self.prune_history(&slot.automation);
                }
                phase
            })?
        };
        Ok(BeginOutcome::Started { run_id, phase })
    }

    /// Starts the run of the current account that waits longest once [`Self::may_start`] permits it (I-46).
    /// Waiting runs claimed by any other account stay frozen with their original `run_id`.
    fn start_waiting(&mut self, report: &mut TickReport, ctx: &AutomationContext<'_>) -> Result<(), DomainError> {
        loop {
            let facts = ctx.unattended.start_facts();
            if self.is_taken_for(ctx.clock, facts.account.as_ref(), facts.account_known) {
                break;
            }
            let Some(candidate) = self.next_waiting_to_start(facts.account.as_ref()).cloned() else {
                break;
            };
            let run_id = candidate.run_id.clone();
            match self.may_start_run(
                &candidate.automation,
                Some((&candidate.account, Some(&run_id))),
                candidate.by_hand,
                ctx.clock.now_utc(),
                ctx.clock.monotonic(),
                &facts,
            ) {
                StartVerdict::Proceed { .. } => {
                    let run = RunRecord { phase: RunPhase::PendingStage, ..candidate };
                    let phase = self.start(run, ctx)?;
                    let still_waiting = phase.is_waiting();
                    report.started.push(BeginOutcome::Started { run_id, phase });
                    if still_waiting {
                        break;
                    }
                }
                StartVerdict::Wait(RunWaitReason::ForEngine) => {
                    if let Some(next) = self.document.runs.iter_mut().find(|run| run.run_id == run_id) {
                        (next.phase, next.waited_for_engine) = (RunPhase::WaitsForEngine, true);
                    }
                    break;
                }
                StartVerdict::AwaitAccount
                | StartVerdict::AwaitBalance
                | StartVerdict::AwaitModels
                | StartVerdict::Wait(_)
                | StartVerdict::Refused => break,
            }
        }
        Ok(())
    }

    /// Records `run` and hands it to an engine that confirms it as unattended. Asks [`Self::may_start`] at the
    /// moment of handing over, and returns the run to waiting if the account changed before the engine's lease.
    fn start(&mut self, mut run: RunRecord, ctx: &AutomationContext<'_>) -> Result<RunPhase, DomainError> {
        let facts = ctx.unattended.start_facts();
        let (now, monotonic) = (ctx.clock.now_utc(), ctx.clock.monotonic());
        let model = match self.may_start_run(
            &run.automation,
            Some((&run.account, Some(&run.run_id))),
            run.by_hand,
            now,
            monotonic,
            &facts,
        ) {
            StartVerdict::Proceed { model, .. } => model,
            StartVerdict::Wait(RunWaitReason::ForAccount(_)) => return Err(DomainError::InvalidState),
            StartVerdict::Wait(RunWaitReason::ForEngine) => {
                (run.phase, run.waited_for_engine, run.updated_at) = (RunPhase::WaitsForEngine, true, now);
                self.record(run.clone(), ctx)?;
                return Ok(run.phase);
            }
            StartVerdict::AwaitAccount
            | StartVerdict::AwaitBalance
            | StartVerdict::AwaitModels
            | StartVerdict::Wait(_)
            | StartVerdict::Refused => {
                (run.phase, run.updated_at) = (RunPhase::Queued, now);
                self.record(run.clone(), ctx)?;
                return Ok(run.phase);
            }
        };
        let entry = self.entry(&run.automation).ok_or(DomainError::UnknownAutomation)?;
        let (run_id, workspace_directory, automation) =
            (run.run_id.clone(), entry.workspace_directory.clone(), run.automation.clone());
        let Some(model) = model else {
            let now = ctx.clock.now_utc();
            (run.started_at, run.updated_at, run.project) = (now, now, workspace_directory);
            run.phase = RunPhase::Failed { reason: RunFailureReason::EngineRefused };
            run.was_sign_in_unreadable = ctx.is_sign_in_unreadable;
            self.record(run, ctx)?;
            self.has_ended(&run_id);
            self.prune_history(&automation);
            return Ok(self.phase_of(&run_id));
        };
        let request = StageRequest {
            staged: run.staged.clone(),
            automation,
            workspace_directory: workspace_directory.clone(),
            prompt: entry.task.prompt.clone(),
            model: Some(model),
            delivery: PromptDelivery::Queue,
            resume: false,
        };
        let mut unattended = self.unattended();
        unattended.push(UnattendedRun { staged: run.staged.clone(), workspace_directory: workspace_directory.clone() });
        let Some(engine) = ctx.unattended.confirm(&unattended) else {
            self.tell_unattended(ctx);
            if !run.may_run_under(&ctx.unattended.start_facts()) {
                (run.phase, run.updated_at) = (RunPhase::Queued, ctx.clock.now_utc());
                self.record(run, ctx)?;
                return Ok(self.phase_of(&run_id));
            }
            return Err(DomainError::UnattendedUnconfirmed);
        };
        let now = ctx.clock.now_utc();
        (run.started_at, run.updated_at, run.project, run.from_other_clock) = (now, now, workspace_directory, false);
        if let Err(error) = self.record(run, ctx) {
            self.tell_unattended(ctx);
            return Err(error);
        }
        self.seen_since.insert(run_id.clone(), ctx.clock.monotonic());
        match engine.stage(&request) {
            Ok(()) => {
                self.has_arrived(&run_id);
                self.set_phase(&run_id, RunPhase::Staged, ctx);
            }
            Err(MutationFailure::Definite {
                error: EngineRefusal::AccountChanged | EngineRefusal::TakesNothingNew,
            }) => {
                self.seen_since.remove(&run_id);
                self.set_phase(&run_id, RunPhase::Queued, ctx);
            }
            Err(MutationFailure::Definite { .. }) => {
                self.set_phase(&run_id, RunPhase::Failed { reason: RunFailureReason::EngineRefused }, ctx);
            }
            Err(MutationFailure::Ambiguous { .. }) => {
                let probe = ctx.engine.probe(&request.staged);
                self.apply_probe(&run_id, probe, &BTreeSet::new(), ctx);
            }
        }
        if self.run(&run_id).is_some_and(|run| run.phase == RunPhase::Staged) {
            self.steer(&run_id, ctx);
        }
        Ok(self.phase_of(&run_id))
    }

    /// Writes `run` down, in the place of what was on record of it. When that fails, nothing changed.
    fn record(&mut self, run: RunRecord, ctx: &AutomationContext<'_>) -> Result<(), DomainError> {
        let before = self.document.runs.clone();
        match self.document.runs.iter_mut().find(|known| known.run_id == run.run_id) {
            Some(known) => *known = run,
            None => self.document.runs.push(run),
        }
        let written = self.persist(ctx);
        if written.is_err() {
            self.document.runs = before;
        }
        written
    }

    /// Phase 2 for a run left staged (after recovery, or when the switch did not take yet). The item
    /// is looked up first: an earlier switch may have taken although its receipt never arrived.
    pub fn advance(&mut self, run_id: &AutomationRunId, ctx: &AutomationContext<'_>) -> Result<RunPhase, DomainError> {
        let run = self.run(run_id).ok_or(DomainError::UnknownRun)?;
        if run.phase != RunPhase::Staged {
            return Err(DomainError::InvalidState);
        }
        if !self.is_unwanted(run) && !run.may_run_under(&ctx.unattended.start_facts()) {
            return Ok(RunPhase::Staged);
        }
        let staged = run.staged.clone();
        if self.look_up(run_id, &staged, &BTreeSet::new(), ctx) == Standing::Queued {
            self.steer(run_id, ctx);
        }
        Ok(self.phase_of(run_id))
    }

    /// Records the end of a run's turn. A completed turn does not end the run while a cloud job it
    /// started has not ended, or its chat is still to go on with one that has.
    pub fn settle(
        &mut self,
        run_id: &AutomationRunId,
        outcome: TurnOutcome,
        ctx: &AutomationContext<'_>,
    ) -> Result<RunPhase, DomainError> {
        let run = self.run(run_id).ok_or(DomainError::UnknownRun)?;
        if run.phase.is_terminal() {
            return Err(DomainError::InvalidState);
        }
        let (is_unwanted, is_done) = (self.is_unwanted(run), matches!(outcome, TurnOutcome::Completed { .. }));
        let waits = (is_done || is_unwanted) && run.waits_for_cloud(&BTreeSet::new(), true)
            || is_done && !is_unwanted && run.waits_for_return();
        let phase = if waits { run.waiting_for_cloud(None) } else { RunPhase::settled(outcome) };
        if phase.is_sent() {
            self.seen_since.entry(run_id.clone()).or_insert_with(|| ctx.clock.monotonic());
        }
        self.has_arrived(run_id);
        self.set_phase(run_id, phase, ctx);
        Ok(self.phase_of(run_id))
    }

    /// The user wants a run to end, which is on record before anybody is asked for it: [`Self::follow`] ends one
    /// that was sent, however long nobody answers for it. One that was not is over at once. The account never
    /// refuses stopping a run.
    pub fn stop(&mut self, run_id: &AutomationRunId, ctx: &AutomationContext<'_>) -> Result<RunPhase, DomainError> {
        let run = self.document.runs.iter_mut().find(|run| &run.run_id == run_id).ok_or(DomainError::UnknownRun)?;
        if run.phase.is_terminal() {
            return Err(DomainError::InvalidState);
        }
        if run.phase.is_waiting() {
            self.set_phase(run_id, RunPhase::Cancelled, ctx);
        } else {
            run.stop_wanted = true;
            // What cannot be written now counts all the same, and is written with the next change.
            self.persist(ctx).ok();
        }
        Ok(self.phase_of(run_id))
    }

    /// Withdraws the staged item of a run or stops its turn, then reads where it stands; it ended `as_what`. The
    /// turn of one that only waits for its cloud jobs is over, and whatever its chat does now is not the run's.
    fn withdraw(&mut self, run_id: &AutomationRunId, as_what: RunPhase, ctx: &AutomationContext<'_>) {
        let Some(run) = self.run(run_id) else { return };
        let (staged, waits) = (run.staged.clone(), run.waits_for_cloud(&BTreeSet::new(), true));
        let over = waits.then(|| ctx.engine.probe(&staged)).filter(StagedProbe::is_over);
        let probe = over.unwrap_or_else(|| {
            // The receipt does not decide; the probe does.
            let _ = ctx.engine.cancel(&staged);
            ctx.engine.probe(&staged)
        });
        self.take_in(run_id, probe, Some(as_what), &BTreeSet::new(), ctx);
    }

    /// Startup pass: probes every unfinished run read-only and records what the engine holds.
    /// Nothing is staged, steered or cancelled here; the engine only hears which runs are unattended.
    pub fn recover_on_startup(&mut self, ctx: &AutomationContext<'_>) -> Vec<RecoveredRun> {
        self.note_seen_sent(ctx.clock.monotonic());
        self.realign_schedules(ctx);
        let looked_up = self.look_up_unfinished(&BTreeSet::new(), ctx);
        self.tell_unattended(ctx);
        looked_up.into_iter().map(|(run, _)| run).collect()
    }

    /// Looks up every unfinished run by its original ids and records where it stands. A run whose
    /// item the engine says still waits as `queue` gets the one step it lacks, the switch to `steer`;
    /// a run nobody answered for stays as recorded and gets nothing. Nothing is ever staged here. A
    /// cloud job in `abandoned` is not waited for any more. A run nobody wants any more is ended instead.
    ///
    /// An engine that took the place of another one is told here which runs are unattended, and
    /// nothing is steered on one that does not confirm it.
    pub fn follow(&mut self, abandoned: &BTreeSet<CloudJobId>, ctx: &AutomationContext<'_>) -> Vec<RecoveredRun> {
        self.note_seen_sent(ctx.clock.monotonic());
        if self.release_other_clock_runs(ctx.clock.now_utc()) {
            self.unsaved = true;
        }
        for run in self.document.runs.iter_mut().filter(|run| !run.phase.is_terminal()) {
            let ended = run.cloud_jobs.iter().filter(|linked| linked.state.is_terminal()).map(|linked| &linked.job);
            for job in ended.filter(|job| abandoned.contains(*job)) {
                self.unsaved |= run.taken_in.insert(job.clone());
            }
        }
        // A state that still cannot be written stays marked as unsaved.
        self.flush(ctx).ok();
        for run_id in self.unfinished_unwanted() {
            // One the engine does not answer for now is ended the next time.
            self.withdraw(&run_id, RunPhase::Cancelled, ctx);
        }
        self.read_what_was_answered(ctx);
        let mut looked_up = self.look_up_unfinished(abandoned, ctx);
        let unwanted = self.unfinished_unwanted();
        looked_up.retain(|(run, _)| !unwanted.contains(&run.run_id));
        self.stop_overlong(&mut looked_up, ctx);
        let facts = ctx.unattended.start_facts();
        let may_steer_any = looked_up
            .iter()
            .any(|(run, standing)| *standing == Standing::Queued && self.may_steer_run(&run.run_id, &facts).is_some());
        if !may_steer_any {
            self.tell_unattended(ctx);
        } else if ctx.unattended.confirm(&self.unattended()).is_some() {
            for (run, _) in looked_up.iter_mut().filter(|(_, standing)| *standing == Standing::Queued) {
                self.steer(&run.run_id, ctx);
                run.phase = self.phase_of(&run.run_id);
            }
        }
        looked_up.into_iter().map(|(run, _)| run).collect()
    }

    /// Stops every turn of `looked_up` that is at work for as long as its task lets one run. What counts is
    /// the time this process saw it there, while the computer was awake: a run cannot work while it sleeps.
    fn stop_overlong(&mut self, looked_up: &mut [(RecoveredRun, Standing)], ctx: &AutomationContext<'_>) {
        let now = ctx.clock.monotonic();
        let mut before = std::mem::take(&mut self.at_work);
        for (run, _) in looked_up.iter_mut().filter(|(_, standing)| *standing == Standing::AtWork) {
            let since = before.remove(&run.run_id).unwrap_or(now);
            self.at_work.insert(run.run_id.clone(), since);
            let limit = self.run(&run.run_id).map(|record| self.options(&record.automation).limit());
            let worked = u128::from(now.saturating_elapsed_since(since));
            if limit.is_none_or(|limit| worked < limit.as_nanos()) {
                continue;
            }
            // One the engine does not answer for now is stopped the next time.
            self.withdraw(&run.run_id, RunPhase::Failed { reason: RunFailureReason::TooLong }, ctx);
            run.phase = self.phase_of(&run.run_id);
        }
    }

    /// The runs that were sent and have not ended, as the engine has to know them.
    pub fn unattended(&self) -> Vec<UnattendedRun> {
        let unfinished = self.document.runs.iter().filter(|run| run.phase.is_sent());
        let known =
            |run: &RunRecord| UnattendedRun { staged: run.staged.clone(), workspace_directory: run.project.clone() };
        unfinished.map(known).collect()
    }

    fn tell_unattended(&self, ctx: &AutomationContext<'_>) {
        ctx.unattended.tell(&self.unattended());
    }

    /// Whether nobody wants `run` any more: the user stopped it or removed its task.
    fn is_unwanted(&self, run: &RunRecord) -> bool {
        run.stop_wanted || self.task(&run.automation).is_none()
    }

    fn unfinished_unwanted(&self) -> Vec<AutomationRunId> {
        let unfinished = self.document.runs.iter().filter(|run| !run.phase.is_terminal());
        unfinished.filter(|run| self.is_unwanted(run)).map(|run| run.run_id.clone()).collect()
    }

    /// Records what the cloud reported about a job the run of `session` started. A job that ended
    /// stays as it ended, whatever arrives late. Returns whether anything changed; a session no run
    /// has changes nothing.
    pub fn record_cloud_job(
        &mut self,
        session: &SessionId,
        report: LinkedCloudJob,
        ctx: &AutomationContext<'_>,
    ) -> Result<bool, DomainError> {
        let Some(run) = self.document.runs.iter_mut().find(|run| &run.staged.session_id == session) else {
            return Ok(false);
        };
        match run.cloud_jobs.iter_mut().find(|linked| linked.job == report.job) {
            Some(linked) if linked.state.is_terminal() || *linked == report => return Ok(false),
            Some(linked) => *linked = report,
            None => run.cloud_jobs.push(report),
        }
        run.updated_at = ctx.clock.now_utc();
        self.persist(ctx)?;
        Ok(true)
    }

    /// Updates cloud job progress across every run that started `report.job`, preserving step counts
    /// when a follow-up status omits them.
    pub fn record_cloud_progress(
        &mut self,
        report: &LinkedCloudJob,
        ctx: &AutomationContext<'_>,
    ) -> Result<(), DomainError> {
        let updates: Vec<_> = self
            .document
            .runs
            .iter()
            .filter_map(|run| {
                let linked = run.cloud_jobs.iter().find(|linked| linked.job == report.job)?;
                Some((
                    run.staged.session_id.clone(),
                    LinkedCloudJob { steps: report.steps.or(linked.steps), ..report.clone() },
                ))
            })
            .collect();
        for (session, next) in updates {
            self.record_cloud_job(&session, next, ctx)?;
        }
        Ok(())
    }

    /// Asks a model `question` on a confirmed unattended engine, requiring a model resolved by `codepuppy-models`.
    pub fn ask_question(&self, question: &Question, ctx: &AutomationContext<'_>) -> Result<(), DomainError> {
        let model =
            question.model.clone().or_else(|| ctx.unattended.default_model()).ok_or(DomainError::InvalidState)?;
        let engine = ctx.unattended.confirm(&self.unattended()).ok_or(DomainError::UnattendedUnconfirmed)?;
        let resolved = Question { model: Some(model), ..question.clone() };
        match engine.ask(&resolved) {
            Err(MutationFailure::Definite { .. }) => Err(DomainError::InvalidState),
            Ok(()) | Err(MutationFailure::Ambiguous { .. }) => Ok(()),
        }
    }

    /// Classifies the current probe state of a model question `staged`.
    pub fn question_answer(engine: Option<&dyn AutomationEnginePort>, staged: &StagedPromptRef) -> QuestionAnswer {
        let Some(engine) = engine else { return QuestionAnswer::Failed };
        match engine.probe(staged) {
            StagedProbe::Pending { .. } | StagedProbe::Running { .. } => QuestionAnswer::Pending,
            StagedProbe::Unreachable { .. } => QuestionAnswer::Unheard,
            StagedProbe::Finished { outcome: TurnOutcome::Completed { report }, .. } => {
                match engine.report_text(staged, &report) {
                    Ok(Some(text)) => QuestionAnswer::Said(text),
                    Ok(None) => QuestionAnswer::Said(String::new()),
                    Err(_) => QuestionAnswer::Unread,
                }
            }
            StagedProbe::Finished { outcome: TurnOutcome::BlockedByModeration, .. } => QuestionAnswer::Blocked,
            StagedProbe::Absent | StagedProbe::Finished { .. } => QuestionAnswer::Failed,
        }
    }

    /// Probes every unfinished sent run read-only regardless of sign-in state, and says what this probe found.
    fn look_up_unfinished(
        &mut self,
        abandoned: &BTreeSet<CloudJobId>,
        ctx: &AutomationContext<'_>,
    ) -> Vec<(RecoveredRun, Standing)> {
        let open: Vec<(AutomationRunId, StagedPromptRef)> = self
            .document
            .runs
            .iter()
            .filter(|run| run.phase.is_sent())
            .map(|run| (run.run_id.clone(), run.staged.clone()))
            .collect();
        open.into_iter()
            .map(|(run_id, staged)| {
                let standing = self.look_up(&run_id, &staged, abandoned, ctx);
                (RecoveredRun { phase: self.phase_of(&run_id), run_id }, standing)
            })
            .collect()
    }

    /// Probes one run, read-only, and records what the engine holds.
    fn look_up(
        &mut self,
        run_id: &AutomationRunId,
        staged: &StagedPromptRef,
        abandoned: &BTreeSet<CloudJobId>,
        ctx: &AutomationContext<'_>,
    ) -> Standing {
        let probe = ctx.engine.probe(staged);
        let standing = match &probe {
            StagedProbe::Pending { delivery: PromptDelivery::Queue } => Standing::Queued,
            StagedProbe::Pending { delivery: PromptDelivery::Steer } | StagedProbe::Running { .. } => Standing::AtWork,
            StagedProbe::Absent | StagedProbe::Finished { .. } | StagedProbe::Unreachable { .. } => Standing::Other,
        };
        self.apply_probe(run_id, probe, abandoned, ctx);
        standing
    }

    /// The stored report of a finished run. Reads the ledger only; it takes no engine port and
    /// cannot start anything.
    pub fn open_report(&self, run_id: &AutomationRunId) -> Result<&PreviewResourceRef, DomainError> {
        match &self.run(run_id).ok_or(DomainError::UnknownRun)?.phase {
            RunPhase::Succeeded { report } => Ok(report),
            _ => Err(DomainError::NoReport),
        }
    }

    /// The run that ended with `report`.
    pub fn run_of_report(&self, report: &PreviewResourceRef) -> Option<&RunRecord> {
        let ended_with = |run: &&RunRecord| matches!(&run.phase, RunPhase::Succeeded { report: own } if own == report);
        self.document.runs.iter().find(ended_with)
    }

    /// Writes an unsaved state again.
    pub fn flush(&mut self, ctx: &AutomationContext<'_>) -> Result<(), DomainError> {
        if self.unsaved { self.persist(ctx) } else { Ok(()) }
    }

    /// Applies `id`'s schedule decision at `now`. The due cursor moves in the same write that
    /// records a fired slot's run; if that write fails the cursor is put back, so the slot is
    /// still due on the next tick.
    fn apply_due(
        &mut self,
        id: &AutomationId,
        now: UtcTimestamp,
        report: &mut TickReport,
        ctx: &AutomationContext<'_>,
    ) -> Result<(), DomainError> {
        let current_account = ctx.unattended.current_account();
        if self.is_effectively_paused_for(current_account.as_ref()) || self.is_held(id) {
            return Ok(());
        }
        let Some(task) = self.task(id) else { return Ok(()) };
        let previous_due = task.next_due;
        let decision = evaluate(&task.schedule_state(), now, ctx.zone);
        if let DueAction::Fire(slot) = &decision.action {
            let facts = ctx.unattended.start_facts();
            let would_claim = self.entry(id).is_some_and(|entry| !entry.asks_for_no_sandbox())
                && self.blocking_run_for_slot(id, slot.slot, now, ctx.zone).is_none()
                && self.in_line(id, facts.account.as_ref()).is_none()
                && self.next_waiting_to_start(facts.account.as_ref()).is_none();
            if would_claim
                && matches!(
                    self.may_start(id, None, false, now, ctx.clock.monotonic(), &facts),
                    StartVerdict::AwaitAccount | StartVerdict::AwaitBalance | StartVerdict::AwaitModels
                )
            {
                return Ok(());
            }
        }
        let next_unserved =
            self.entry(id).and_then(|e| e.next_from(now, ctx.zone, self.document.paused, &self.document.cloud_runs));
        if let Some(task) = self.task_mut(id) {
            if matches!(task.schedule, ScheduleSpec::Interval { .. })
                && task.anchor > now
                && decision.next_due != previous_due
            {
                task.anchor = now;
            }
            task.next_due = next_unserved.or(decision.next_due).filter(|_| next_unserved.is_some());
        }
        match decision.action {
            DueAction::Wait => {}
            DueAction::Fire(slot) => {
                let served_in_cloud = self
                    .entry(id)
                    .and_then(|e| e.cloud_served_phase(slot.slot, ctx.zone, &self.document.cloud_runs))
                    .is_some();
                if !served_in_cloud {
                    match self.begin(&slot, ctx) {
                        Ok(outcome) => report.started.push(outcome),
                        Err(error) => {
                            if let Some(task) = self.task_mut(id) {
                                task.next_due = previous_due;
                            }
                            return Err(error);
                        }
                    }
                }
            }
            DueAction::SkipMissed { missed } => {
                report.skipped_missed = report.skipped_missed.saturating_add(missed);
                // It is too late now for one that could not start, which is the end of it.
                if let Some(run) = previous_due.and_then(|due| self.unstarted_run_for_slot(id, due, now)) {
                    self.has_ended(&run);
                }
            }
        }
        Ok(())
    }

    fn entry_mut(&mut self, id: &AutomationId) -> Option<&mut TaskEntry> {
        self.document.tasks.iter_mut().find(|entry| &entry.task.id == id)
    }

    fn task_mut(&mut self, id: &AutomationId) -> Option<&mut AutomationTask> {
        self.entry_mut(id).map(|entry| &mut entry.task)
    }

    fn phase_of(&self, run_id: &AutomationRunId) -> RunPhase {
        self.run(run_id).map_or(RunPhase::PendingStage, |run| run.phase.clone())
    }

    fn may_steer_run(&self, run_id: &AutomationRunId, facts: &StartFacts) -> Option<StagedPromptRef> {
        self.run(run_id).filter(|run| !self.is_unwanted(run) && run.may_run_under(facts)).map(|run| run.staged.clone())
    }

    /// Switches the staged item to `steer` and reads where it stands. The switch's receipt
    /// does not count: an item still queued is switched once more and probed again, and the run
    /// records what the latest probe shows, so a switch that took is Running at once. On an engine that
    /// does not know the run as unattended, or under another account than the one the run belongs to,
    /// nothing is switched and the run stays staged; that is as true of an engine or account change
    /// between the two switches.
    fn steer(&mut self, run_id: &AutomationRunId, ctx: &AutomationContext<'_>) {
        let Some(staged) = self.may_steer_run(run_id, &ctx.unattended.start_facts()) else { return };
        let Some(engine) = ctx.unattended.confirm(&self.unattended()) else { return };
        if self.may_steer_run(run_id, &ctx.unattended.start_facts()).is_none() {
            return;
        }
        let _ = engine.steer(&staged);
        let mut probe = ctx.engine.probe(&staged);
        if probe == (StagedProbe::Pending { delivery: PromptDelivery::Queue })
            && self.may_steer_run(run_id, &ctx.unattended.start_facts()).is_some()
        {
            let _ = engine.steer(&staged);
            probe = ctx.engine.probe(&staged);
        }
        self.apply_probe(run_id, probe, &BTreeSet::new(), ctx);
    }

    fn apply_probe(
        &mut self,
        run_id: &AutomationRunId,
        probe: StagedProbe,
        abandoned: &BTreeSet<CloudJobId>,
        ctx: &AutomationContext<'_>,
    ) {
        let stopped = self.run(run_id).filter(|run| self.is_unwanted(run)).map(|_| RunPhase::Cancelled);
        self.take_in(run_id, probe, stopped, abandoned, ctx);
    }

    /// Records what `probe` says of a run. One that is over without an end of its own ended as `stopped`, when it
    /// was to be stopped. One nobody wants any more has not ended before its cloud jobs, which end with it.
    fn take_in(
        &mut self,
        run_id: &AutomationRunId,
        probe: StagedProbe,
        stopped: Option<RunPhase>,
        abandoned: &BTreeSet<CloudJobId>,
        ctx: &AutomationContext<'_>,
    ) {
        if probe.has_it() {
            self.has_arrived(run_id);
            self.not_here.remove(run_id);
        }
        let Some(run) = self.run(run_id) else { return };
        let current = ctx.unattended.current_account();
        let is_own_account = run.is_of_account(current.as_ref());
        let session_id = run.staged.session_id.clone();
        let is_unwanted = stopped == Some(RunPhase::Cancelled);
        if is_unwanted && probe.is_over() && run.waits_for_cloud(abandoned, is_own_account) {
            let next = run.waiting_for_cloud(probe.turn().cloned());
            if run.phase != next {
                self.set_phase(run_id, next, ctx);
            }
            return;
        }
        let was_cut_off = |linked: &LinkedCloudJob| {
            !linked.state.is_terminal() || (is_unwanted && linked.state == CloudJobState::Cancelled)
        };
        let is_stopped = match &probe {
            StagedProbe::Absent | StagedProbe::Finished { outcome: TurnOutcome::Cancelled, .. } => true,
            StagedProbe::Finished { outcome: TurnOutcome::Completed { .. }, .. } => {
                run.cloud_jobs.iter().any(was_cut_off)
            }
            _ => false,
        };
        if let Some(stopped) = stopped.filter(|_| is_stopped) {
            self.set_phase(run_id, stopped, ctx);
            return;
        }
        let next = match (probe, &run.phase) {
            (StagedProbe::Unreachable { .. }, _) => return,
            (StagedProbe::Absent, RunPhase::Staged | RunPhase::PendingStage) if !is_own_account && !is_unwanted => {
                self.not_here.insert(run_id.clone());
                return;
            }
            (StagedProbe::Absent, RunPhase::PendingStage) => RunPhase::Failed { reason: RunFailureReason::NotAdmitted },
            (StagedProbe::Absent, _) => RunPhase::Failed { reason: RunFailureReason::Interrupted },
            (StagedProbe::Pending { delivery: PromptDelivery::Queue }, _) => RunPhase::Staged,
            (StagedProbe::Pending { delivery: PromptDelivery::Steer }, RunPhase::Running { turn_id, .. }) => {
                RunPhase::Running { session_id, turn_id: turn_id.clone() }
            }
            (StagedProbe::Pending { delivery: PromptDelivery::Steer }, _) => {
                RunPhase::Running { session_id, turn_id: None }
            }
            (StagedProbe::Running { turn }, _) => RunPhase::Running { session_id, turn_id: Some(turn) },
            (StagedProbe::Finished { turn, outcome: TurnOutcome::Completed { .. } }, _)
                if run.waits_for_cloud(abandoned, is_own_account) || !is_unwanted && run.waits_for_return() =>
            {
                run.waiting_for_cloud(Some(turn))
            }
            (StagedProbe::Finished { outcome, .. }, _) => RunPhase::settled(outcome),
        };
        if run.phase != next {
            self.set_phase(run_id, next, ctx);
        }
    }

    /// An engine said that it has the run, which stays true whatever becomes of it. The phase that goes with it is
    /// written with it.
    fn has_arrived(&mut self, run_id: &AutomationRunId) {
        if let Some(run) = self.document.runs.iter_mut().find(|run| &run.run_id == run_id) {
            run.was_accepted = true;
        }
    }

    fn set_phase(&mut self, run_id: &AutomationRunId, phase: RunPhase, ctx: &AutomationContext<'_>) {
        let now = ctx.clock.now_utc();
        let Some(run) = self.document.runs.iter_mut().find(|run| &run.run_id == run_id) else { return };
        run.phase = phase;
        run.was_sign_in_unreadable = ctx.is_sign_in_unreadable && matches!(run.phase, RunPhase::Failed { .. });
        run.updated_at = now;
        let ended = run.phase.is_terminal();
        run.is_answer_unread = matches!(run.phase, RunPhase::Succeeded { .. });
        run.read_answer(ctx.engine);
        if ended {
            let automation = run.automation.clone();
            self.has_ended(run_id);
            self.prune_history(&automation);
        }
        if self.persist(ctx).is_err() {
            self.unsaved = true;
        }
        if ended {
            // Whoever goes on in its session is there to be asked.
            self.tell_unattended(ctx);
        }
    }

    /// Reads the answers of the runs of the current account that could not be read as those ended: its engine has them.
    fn read_what_was_answered(&mut self, ctx: &AutomationContext<'_>) {
        let account = ctx.unattended.current_account();
        let mut is_read = false;
        for run in self.document.runs.iter_mut().filter(|run| run.is_answer_unread) {
            is_read |= run.is_of_account(account.as_ref()) && run.read_answer(ctx.engine);
        }
        if is_read && self.persist(ctx).is_err() {
            self.unsaved = true;
        }
    }

    /// Records a monotonic observation baseline for every unfinished sent run and drops entries
    /// for runs that are no longer sent.
    fn note_seen_sent(&mut self, now: MonotonicInstant) {
        let active: BTreeSet<AutomationRunId> =
            self.document.runs.iter().filter(|run| run.phase.is_sent()).map(|run| run.run_id.clone()).collect();
        self.seen_since.retain(|id, _| active.contains(id));
        for id in active {
            self.seen_since.entry(id).or_insert(now);
        }
    }

    /// Notes the end of a run for whoever tells the user. One the user stopped is no news.
    fn has_ended(&mut self, run_id: &AutomationRunId) {
        self.at_work.remove(run_id);
        self.seen_since.remove(run_id);
        let Some(run) = self.run(run_id).filter(|run| run.phase != RunPhase::Cancelled) else { return };
        let Some(entry) = self.entry(&run.automation) else { return };
        let ended = EndedRun { run: run.clone(), name: entry.task.name.clone(), notify: entry.options.notify };
        self.ended.push(ended);
    }

    fn prune_history(&mut self, automation: &AutomationId) {
        // One whose answer is still to be read is not done with.
        let is_done =
            |run: &RunRecord| &run.automation == automation && run.phase.is_terminal() && !run.is_answer_unread;
        let finished = self.document.runs.iter().filter(|run| is_done(run)).count();
        let mut excess = finished.saturating_sub(MAX_HISTORY_PER_AUTOMATION);
        self.document.runs.retain(|run| {
            if excess > 0 && is_done(run) {
                excess -= 1;
                false
            } else {
                true
            }
        });
    }

    /// Writes what was changed since `before`. What cannot be written has not happened.
    fn persist_or_restore(
        &mut self,
        before: AutomationsDocument,
        ctx: &AutomationContext<'_>,
    ) -> Result<(), DomainError> {
        let written = self.persist(ctx);
        if written.is_err() {
            self.document = before;
        }
        written
    }

    fn persist(&mut self, ctx: &AutomationContext<'_>) -> Result<(), DomainError> {
        let bytes = serde_json::to_vec_pretty(&self.document).map_err(|_| DomainError::CorruptState)?;
        match ctx.storage.write(&bytes) {
            Ok(()) => {
                self.unsaved = false;
                Ok(())
            }
            Err(failure) => {
                self.unsaved = true;
                Err(failure.into())
            }
        }
    }
}

/// The first line of `text` with something on it, as long as a line of the page.
fn first_line(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    Some(line.chars().take(SUMMARY_CHARS).collect())
}
