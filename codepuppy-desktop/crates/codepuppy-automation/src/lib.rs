//! Automation domain: local schedules, catch-up after sleep and two-phase
//! `queue -> steer` admission (writer `local-schedule`). Design §4.5.
//!
//! - [`schedule`]: deterministic slots over the injected clock, overlap and catch-up policies.
//! - [`runner`]: the write-ahead run ledger. A due slot mints one run id; the prompt is staged
//!   (`resume = false`, queued, with a pre-minted message id) and recorded as staged before it is
//!   steered. A receipt lost across a crash is resolved read-only by the staged reference, so a
//!   slot executes at most once (AC-11). A run ends with its turn and the cloud jobs it started.
//!   Opening a run's report never dispatches anything.
//! - [`summary`]: what the pages say of the tasks, read off the ledger in one pass.
//!
//! Nobody is there to answer what a run asks for, so its engine has to know the run as unattended
//! before the turn starts ([`UnattendedRunsPort`]). A run works in the fenced automatic tier and in no
//! other: a task that asks for no sandbox is refused, on the record and before any engine call. It works
//! in the project its task was made in, whichever one a window shows when it is due, and that engine lets
//! it write there.
//!
//! The domain performs no I/O: the engine, the automation state, the clock and identifiers are
//! ports the composition root supplies; the storage adapter decides where the state lives.
#![forbid(unsafe_code)]

pub mod cron;
pub mod local_time;
pub mod plan;
pub mod reports;
pub mod runner;
pub mod schedule;
pub mod stage;
pub mod summary;
pub mod words;

pub use cron::{Cron, CronDays, CronLimits};
pub use local_time::{LocalTime, LocalZone};
pub use plan::{
    NewTaskDraft, PendingScheduleQuestion, Plan, PlanField, PlanValue, QuestionFailure, Repeat, RowEditState,
    SavingState, TaskPageEdits, TaskSettingChange, Understood, WakeSchedule, WakeSlot, abandoned_questions, cloud_cron,
    limits, upcoming, upcoming_in_cloud,
};
pub use reports::{MAX_CACHED_REPORT_BYTES, MAX_CACHED_REPORTS, ReportCache};
pub use runner::{
    AcceptedChange, AutomationService, AutomationTask, BeginCloudWish, BeginOutcome, CLOUD_JOB_POLL_EVERY,
    CLOUD_SCHEDULE_LOOK_EVERY, CLOUD_SCHEDULE_LOOK_SELDOM, ChangeHeard, ChangeQueue, CloudAnswer, CloudCreateReply,
    CloudJobState, CloudJobSteps, CloudLedgerRecord, CloudLookUpdate, CloudOwner, CloudPass, CloudPlace, CloudRun,
    CloudRunTarget, CloudScheduleSpec, CloudTaskWish, CloudTurn, CloudWish, CloudWishAnswer, CreatedOrphan,
    CreatedSchedulePurpose, DueWork, EndedRun, GONE, InFlightCloudWishSet, InFlightCloudWishes, InFlightWishTag,
    LinkedCloudJob, MAX_LIMIT_MINUTES, OpenCloudWish, OpenCloudWishAction, OrphanRemaining, PendingCloudSchedule,
    RecordedCloudTask, RecoveredRun, RunFailureReason, RunPhase, RunRecord, SCHEDULE_FOLLOW_EVERY,
    SCHEDULE_RETRY_AFTER, ScheduleCadence, SchedulePollStep, SettledCloudWish, StartedBy, TaskEdit, TaskOptions,
    TaskWishSnapshot, TickReport, UnattendedToldCache, ZONE_REFRESH_EVERY, run_id_for,
};
pub use schedule::{CatchUpPolicy, DueAction, DueDecision, DueSlot, ScheduleSpec, evaluate};
pub use stage::{RunLeft, RunRead, RunSheet, RunStage};
pub use summary::{
    AccountSummaries, Hindrance, OpenRun, PendingTaskWish, Ran, RunCounts, RunState, Summary, TaskStanding, TaskSummary,
};
pub use words::{
    ModelSaid, Said, SaidTime, derive_task_text, hear_schedule_sentence, model_schedule_prompt, parse_model_schedule,
    read_schedule,
};

use codepuppy_contracts::entities::{
    AccountId, AutomationId, AutomationRunId, CanonicalDirectory, IdError, PreviewResourceRef, StagedPromptRef, TurnId,
};
use codepuppy_contracts::models::{EngineModelRef, ProviderId};
use codepuppy_contracts::ports::{ClockPort, IdMintPort};
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure};
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};

/// Immutable view published to windows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub tasks: Vec<AutomationTask>,
    /// Every recorded run, newest last.
    pub runs: Vec<RunRecord>,
    /// Whether the user paused all of them: none is due until they go on.
    pub paused: bool,
    /// True when the last change is not yet known to be on disk.
    pub unsaved: bool,
}

impl Snapshot {
    /// References of runs staged and not yet finished.
    pub fn staged(&self) -> Vec<&StagedPromptRef> {
        self.runs.iter().filter(|run| run.phase.is_sent()).map(|run| &run.staged).collect()
    }
}

/// State changes the composition root applies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    SetEnabled {
        id: AutomationId,
        enabled: bool,
    },
    /// The user paused all tasks, or lets them go on.
    SetPaused {
        paused: bool,
    },
    /// The user changed a task.
    UpdateTask {
        id: AutomationId,
        edit: TaskEdit,
    },
    /// The user removed a task. A run of it that has not ended is stopped by the next
    /// [`AutomationService::follow`].
    DeleteTask {
        id: AutomationId,
    },
    /// Evaluate every schedule at the clock's current instant (timer, wake from sleep).
    Tick,
    /// The engine reported the end of a run's turn.
    RunSettled {
        run: AutomationRunId,
        outcome: TurnOutcome,
    },
}

/// Why the automation domain refused or could not finish an operation.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error("the automation does not exist")]
    UnknownAutomation,
    #[error("the run does not exist")]
    UnknownRun,
    #[error("the schedule is not valid")]
    InvalidSchedule,
    #[error("an automation needs a name and instructions")]
    BlankTask,
    /// The engine did not say that it knows the run as unattended. The run was not started: what it
    /// asks for would wait for an answer nobody gives.
    #[error("the engine did not confirm that the run is unattended; it was not started")]
    UnattendedUnconfirmed,
    #[error("a run of this automation is already in progress")]
    AlreadyRunning,
    #[error("the run is in a state that does not allow this")]
    InvalidState,
    #[error("the run has no report")]
    NoReport,
    /// Only the account called so can change it in the cloud.
    #[error("the automation is in the cloud of another account")]
    OfAnotherAccount(String),
    /// Only the account called so has them.
    #[error("the files are in the cloud of another account")]
    FilesOfAnotherAccount(String),
    #[error("the automation state could not be stored")]
    Storage(StorageFailure),
    #[error("the automation state may not have been stored")]
    StorageUnconfirmed,
    #[error("the automation state file is unreadable; it was left untouched")]
    CorruptState,
    #[error("an identifier was malformed")]
    InvalidIdentifier(IdError),
}

impl From<IdError> for DomainError {
    fn from(value: IdError) -> Self {
        Self::InvalidIdentifier(value)
    }
}

impl From<MutationFailure<StorageFailure>> for DomainError {
    fn from(value: MutationFailure<StorageFailure>) -> Self {
        match value {
            MutationFailure::Definite { error } => Self::Storage(error),
            MutationFailure::Ambiguous { .. } => Self::StorageUnconfirmed,
        }
    }
}

/// How a run's turn ended, as the engine reports it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum TurnOutcome {
    /// The turn finished and its report can be reopened.
    Completed {
        report: PreviewResourceRef,
    },
    Failed,
    /// The provider or the moderation list blocked the content.
    BlockedByModeration,
    Cancelled,
    /// The engine it ran on was gone before it was done.
    CutOff,
}

/// The engine definitely refused a staging, steering or cancel request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
pub enum EngineRefusal {
    #[error("the session no longer exists")]
    SessionNotFound,
    #[error("the request conflicts with the session state")]
    Conflict,
    #[error("the request was invalid")]
    InvalidRequest,
    #[error("the signed-in account changed before staging")]
    AccountChanged,
    /// What the user changed since it started only the next one has. The run has not begun, and waits for that.
    #[error("the engine takes nothing new")]
    TakesNothingNew,
}

/// Who pays for a model provider, as handed into the automation start rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelPayer {
    Platform,
    User,
}

/// Why a recorded waiting run cannot begin right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunWaitReason {
    /// Claimed under `Option<AccountId>` (`None` = signed out), while another sign-in state is active.
    ForAccount(Option<AccountId>),
    /// Waiting to restore sign-in or verify the signed-in account's balance before choosing a model.
    ForBalance,
    /// Waiting behind an active or earlier queued run.
    BehindAnotherRun,
    /// Waiting for an engine carrying the latest user settings or permissions.
    ForEngine,
}

/// What the domain's single start-admissibility rule decides at the moment of handing over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartVerdict {
    /// The run may proceed for `account` on `model` (`None` refuses with [`RunFailureReason::EngineRefused`]).
    Proceed { account: Option<AccountId>, model: Option<EngineModelRef> },
    /// Paused, disabled, unknown automation, or asks for no sandbox.
    Refused,
    /// Stored sign-in has not been read yet.
    AwaitAccount,
    /// Signed-in account balance has not been verified yet while platform vs own-key choice depends on it.
    AwaitBalance,
    /// Engine registered models are not known yet.
    AwaitModels,
    /// Must wait on record for `RunWaitReason`.
    Wait(RunWaitReason),
}

/// What one schedule poll has to do next, decided in `codepuppy-automation` from [`StartFacts`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScheduleDecision {
    Zone,
    AwaitAccount { for_start: bool },
    AwaitBalance,
    AwaitModels,
    Ledger,
    LookUp,
    Start,
}

/// Facts the host hands into `codepuppy-automation` so one rule decides every start and wait reason.
#[derive(Clone, Debug)]
pub struct StartFacts {
    pub account_known: bool,
    pub account: Option<AccountId>,
    pub balance_known: bool,
    pub models_known: bool,
    pub saved_default: Option<EngineModelRef>,
    pub default_model: Option<EngineModelRef>,
    pub payer_of: fn(&ProviderId) -> ModelPayer,
    pub engine_takes_runs: bool,
}

const fn user_payer(_: &ProviderId) -> ModelPayer {
    ModelPayer::User
}

impl Default for StartFacts {
    fn default() -> Self {
        Self {
            account_known: true,
            account: None,
            balance_known: true,
            models_known: true,
            saved_default: None,
            default_model: None,
            payer_of: user_payer,
            engine_takes_runs: true,
        }
    }
}

/// The engine's agent of the automatic tier, which every run works as. The session of a run is made with
/// it and the engine is told of the run under it: only when both name it does the engine answer what the
/// run asks for by the rules of that tier (`unattendedProfile` of `packages/ext/src/policy/unattended.ts`).
pub const AUTOMATIC_AGENT: &str = "build";

/// Phase 1 of a run: the prompt to stage as a queued inbox item, never resuming a turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StageRequest {
    pub staged: StagedPromptRef,
    pub automation: AutomationId,
    /// The project the run works in; `None` for the engine's own folder.
    pub workspace_directory: Option<CanonicalDirectory>,
    pub prompt: String,
    /// The model it is for; `None` for the engine's own choice.
    pub model: Option<EngineModelRef>,
    pub delivery: PromptDelivery,
    pub resume: bool,
}

/// Something the desktop itself asks a model, in a session of its own that is gone once it is answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub staged: StagedPromptRef,
    /// The project it is about; `None` for the engine's own folder.
    pub workspace_directory: Option<CanonicalDirectory>,
    /// The model it asks; `None` only when no model is known for the account.
    pub model: Option<EngineModelRef>,
    pub text: String,
}

impl Question {
    /// Mints a new schedule-parsing question for `sentence`.
    pub fn mint_for_schedule(
        ids: &dyn IdMintPort,
        workspace_directory: Option<CanonicalDirectory>,
        model: Option<EngineModelRef>,
        sentence: &str,
    ) -> Result<Self, IdError> {
        let staged = StagedPromptRef {
            run_id: AutomationRunId::new(format!("ask_{}", ids.mint_request_id()?.as_str()))?,
            session_id: ids.mint_session_id()?,
            message_id: ids.mint_message_id()?,
        };
        Ok(Self { staged, workspace_directory, model, text: model_schedule_prompt(sentence) })
    }
}

/// What became of a question asked of a model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuestionAnswer {
    Said(String),
    /// The model turn is known to have completed, and reading its answer text failed this time.
    Unread,
    Blocked,
    Failed,
    Pending,
    Unheard,
}

/// What a read-only probe of a staged item found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StagedProbe {
    /// The engine has no such item: it was never admitted, or it was withdrawn.
    Absent,
    /// The item waits in the session inbox with this delivery.
    Pending { delivery: PromptDelivery },
    /// The engine took the item and runs its turn.
    Running { turn: TurnId },
    /// The item's turn ended.
    Finished { turn: TurnId, outcome: TurnOutcome },
    /// The probe got no answer.
    Unreachable { cause: AmbiguousCause },
}

impl StagedProbe {
    /// Whether nothing of the item is at work or to come.
    pub(crate) const fn is_over(&self) -> bool {
        matches!(self, Self::Absent | Self::Finished { .. })
    }

    /// Whether the engine has the item or had it.
    pub(crate) const fn has_it(&self) -> bool {
        matches!(self, Self::Pending { .. } | Self::Running { .. } | Self::Finished { .. })
    }

    /// The turn it got.
    pub(crate) const fn turn(&self) -> Option<&TurnId> {
        match self {
            Self::Running { turn } | Self::Finished { turn, .. } => Some(turn),
            _ => None,
        }
    }
}

/// The engine's session inbox as automation uses it.
pub trait AutomationEnginePort: Send + Sync {
    /// Phase 1: stage the item. Sent once per run; never repeated automatically.
    fn stage(&self, request: &StageRequest) -> Result<(), MutationFailure<EngineRefusal>>;
    /// Phase 2: switch the same item from `queue` to `steer`. Repeating it is harmless.
    fn steer(&self, staged: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>>;
    /// Withdraw the item or stop its turn.
    fn cancel(&self, staged: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>>;
    /// Read-only state of the item.
    fn probe(&self, staged: &StagedPromptRef) -> StagedProbe;
    /// Asks `question`, whose turn starts at once. What becomes of it is looked up as that of a run.
    fn ask(&self, _question: &Question) -> Result<(), MutationFailure<EngineRefusal>> {
        Err(MutationFailure::definite(EngineRefusal::InvalidRequest))
    }
    /// Removes the session of a question with everything in it. Whether it is gone.
    fn remove(&self, _staged: &StagedPromptRef) -> bool {
        false
    }
    /// The text of the report a turn of the item ended with: `Ok(Some(text))` when read,
    /// `Ok(None)` when confirmed empty/absent, or `Err(cause)` when reading failed this time.
    fn report_text(
        &self,
        _staged: &StagedPromptRef,
        _report: &PreviewResourceRef,
    ) -> Result<Option<String>, AmbiguousCause> {
        Ok(None)
    }
}

/// Stand-in [`AutomationEnginePort`] when no engine is connected: every call is transport-ambiguous.
pub struct DisconnectedEngine;

impl DisconnectedEngine {
    pub fn unanswered() -> MutationFailure<EngineRefusal> {
        MutationFailure::Ambiguous { correlation_id: String::new(), cause: AmbiguousCause::Transport }
    }
}

impl AutomationEnginePort for DisconnectedEngine {
    fn stage(&self, _: &StageRequest) -> Result<(), MutationFailure<EngineRefusal>> {
        Err(Self::unanswered())
    }

    fn steer(&self, _: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
        Err(Self::unanswered())
    }

    fn cancel(&self, _: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
        Err(Self::unanswered())
    }

    fn probe(&self, _: &StagedPromptRef) -> StagedProbe {
        StagedProbe::Unreachable { cause: AmbiguousCause::Transport }
    }

    fn report_text(&self, _: &StagedPromptRef, _: &PreviewResourceRef) -> Result<Option<String>, AmbiguousCause> {
        Err(AmbiguousCause::Transport)
    }
}

/// A run nobody attends, as its engine has to know it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnattendedRun {
    pub staged: StagedPromptRef,
    /// The project it works in; `None` for the engine's own folder.
    pub workspace_directory: Option<CanonicalDirectory>,
}

/// Tells the engine which runs nobody attends: its list decides whether a run that asks for something
/// is answered by policy or waits for a person. An engine that starts knows of none, and writes in none of
/// their projects.
pub trait UnattendedRunsPort: Send + Sync {
    /// Whether a run may start now. `false` while the engine that runs still has a permission the user took
    /// back: nobody is there to say no to the run, so it waits for the engine that takes its place. Nor does
    /// that engine confirm any.
    fn takes_runs(&self) -> bool;
    /// Puts `runs` in place of what the engine was told before, opens their projects in its fence and
    /// waits, for a limited time, until it works by both. `None` when it did not say so: no turn of theirs
    /// may start then. An engine that works by them already is not told again.
    ///
    /// A run is staged and steered through what this returns and through nothing else: that reaches
    /// only an engine that confirmed `runs`. When another one took its place meanwhile, that one
    /// confirms them first, or gets nothing.
    fn confirm(&self, runs: &[UnattendedRun]) -> Option<Box<dyn AutomationEnginePort + '_>>;
    /// The same without waiting, and only for an engine that runs.
    fn tell(&self, runs: &[UnattendedRun]);
    /// Who is signed in right now, if anyone; runs claimed by another account stay frozen.
    fn current_account(&self) -> Option<AccountId> {
        None
    }
    /// The model for an automation without a model of its own (`自动`), resolved by `codepuppy-models`
    /// so an engine fallback never crosses to another payer.
    fn default_model(&self) -> Option<EngineModelRef>;
    /// Snapshot of all start-admissibility facts handed into [`AutomationService::may_start`].
    fn start_facts(&self) -> StartFacts {
        StartFacts {
            account: self.current_account(),
            default_model: self.default_model(),
            engine_takes_runs: self.takes_runs(),
            ..StartFacts::default()
        }
    }
}

/// The automation state document. The storage adapter decides its file.
pub trait AutomationStoragePort: Send + Sync {
    fn read(&self) -> Result<RawReadOutcome, StorageFailure>;
    fn write(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>>;
}

/// Engine and storage operations the automation domain needs.
pub trait Ports: AutomationEnginePort + AutomationStoragePort {}

impl<T: AutomationEnginePort + AutomationStoragePort> Ports for T {}

/// The ports one automation operation uses.
#[derive(Clone, Copy)]
pub struct AutomationContext<'a> {
    pub engine: &'a dyn AutomationEnginePort,
    pub unattended: &'a dyn UnattendedRunsPort,
    pub storage: &'a dyn AutomationStoragePort,
    pub ids: &'a dyn IdMintPort,
    pub clock: &'a dyn ClockPort,
    /// The clock on the user's wall, by which times of the day are meant.
    pub zone: &'a LocalZone,
    /// Nobody is signed in, because what is stored of the sign-in cannot be read.
    pub is_sign_in_unreadable: bool,
}

#[cfg(test)]
mod tests;
