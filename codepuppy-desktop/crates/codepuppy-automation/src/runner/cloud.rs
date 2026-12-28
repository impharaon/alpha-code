//! Tasks the cloud starts by itself: it keeps their schedule, and what it ran while this computer was off is
//! read later. Here they are never due.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{
    AccountId, ArtifactId, AutomationId, CanonicalDirectory, CloudJobId, CloudScheduleId, PreviewResourceRef, RequestId,
};
use codepuppy_contracts::primitives::UtcTimestamp;
use serde::{Deserialize, Serialize};

use super::{
    AutomationService, CloudJobState, MAX_HISTORY_PER_AUTOMATION, RunFailureReason, RunPhase, TaskEdit, TaskEntry,
    TaskOptions, first_line,
};
use crate::{AutomationContext, AutomationTask, DomainError, LocalZone};

/// How far back the cloud is asked for what ran while nobody looked, when nothing is known yet.
const LOOKS_BACK_MILLIS: i64 = 7 * 24 * 3_600_000;

/// The account in whose cloud a schedule is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudOwner {
    pub account: AccountId,
    /// What its user knows it by.
    pub name: String,
}

/// An unsettled user wish on a cloud-hosted schedule, persisted on disk until the cloud confirms all of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CloudTaskWish {
    /// Save finished files, stop active jobs and await their end, end the cloud schedule, then delete locally.
    Remove {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        jobs: Vec<CloudJobId>,
    },
    /// Gather newly fired jobs without stopping them, end the cloud schedule, then move the task home.
    BringHome,
}

/// The schedule the cloud keeps for a task, as it was last heard of.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudPlace {
    pub schedule: CloudScheduleId,
    /// Whose it is. To every other account the cloud says that there is no such schedule.
    pub owner: CloudOwner,
    /// Whether the cloud starts it. It switches one off by itself that goes on failing.
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_due: Option<UtcTimestamp>,
    /// Why the cloud switched it off by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_by: Option<String>,
    /// It was due, and nobody asked the cloud since what became of that.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub was_due: bool,
    /// An open wish (`Remove` or `BringHome`) kept on disk until confirmed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wish: Option<CloudTaskWish>,
}

/// A time the cloud came for a task and started nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudPass {
    pub at: UtcTimestamp,
    /// Why, in the word of the cloud.
    pub reason: String,
}

/// What the cloud calls a time it wanted to start a run and could not.
const FAILED_TO_BEGIN: [&str; 2] = ["error", "invalid_envelope"];

impl CloudPass {
    /// Whether the run was to start and could not. Otherwise the cloud passed over it on purpose.
    pub fn has_failed(&self) -> bool {
        FAILED_TO_BEGIN.contains(&self.reason.as_str())
    }
}

impl CloudPlace {
    /// Constructs a [`CloudPlace`] from the cloud's reported schedule fields before merging local wish/due state.
    pub const fn of_remote(
        schedule: CloudScheduleId,
        owner: CloudOwner,
        enabled: bool,
        next_due: Option<UtcTimestamp>,
        stopped_by: Option<String>,
    ) -> Self {
        Self { schedule, owner, enabled, next_due, stopped_by, was_due: false, wish: None }
    }

    /// Whether the cloud came for it by `now`, as far as is known, and was not asked since what became of that.
    pub fn was_due_by(&self, now: UtcTimestamp) -> bool {
        self.was_due || (self.enabled && self.next_due.is_some_and(|due| due <= now))
    }

    /// The same schedule as it is known now, after it was known as `before`.
    fn after(self, before: Option<&Self>, now: UtcTimestamp) -> Self {
        let same = before.filter(|before| before.schedule == self.schedule);
        Self {
            was_due: self.was_due || same.is_some_and(|before| before.was_due_by(now)),
            wish: self.wish.or_else(|| before.and_then(|before| before.wish.clone())),
            ..self
        }
    }

    /// Whether the cloud does not have it any more, as its own account heard.
    pub fn is_gone(&self) -> bool {
        self.stopped_by.as_deref() == Some(GONE)
    }

    fn is_of(&self, account: Option<&AccountId>) -> bool {
        Some(&self.owner.account) == account
    }
}

/// A schedule the cloud is to switch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudTurn {
    pub id: AutomationId,
    pub schedule: CloudScheduleId,
    pub on: bool,
}

/// Remaining schedule id and active jobs of an orphan cloud schedule (`None` once completely removed).
pub type OrphanRemaining = Option<(Option<CloudScheduleId>, Vec<CloudJobId>)>;

/// A cloud schedule creation attempt initiated by this machine, persisted with its own [`RequestId`]
/// before anything leaves and kept until the cloud confirms what became of THAT attempt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingCloudSchedule {
    pub attempt: RequestId,
    pub account: AccountId,
    pub automation: AutomationId,
    pub since: UtcTimestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_slot: Option<UtcTimestamp>,
    pub seen_until: UtcTimestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<CanonicalDirectory>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<CloudScheduleId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jobs: Vec<CloudJobId>,
    /// True while an open `MoveToCloud` wish holds local execution of this plan so at most one executor runs a slot.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub moving_to_cloud: bool,
}

/// Cloud wishes currently being executed directly on a user press and therefore excluded from concurrent background looks.
#[derive(Clone, Copy, Debug, Default)]
pub struct InFlightCloudWishes<'a> {
    pub makes: &'a [(RequestId, AccountId, AutomationId)],
    pub tasks: &'a [AutomationId],
    pub pauses: &'a [AccountId],
}

/// Token identifying one in-flight [`OpenCloudWish`] inside [`InFlightCloudWishSet`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InFlightWishTag {
    make: Option<(RequestId, AccountId, AutomationId)>,
    task: Option<AutomationId>,
    pub pause_want: Option<bool>,
    pub counts_as_look: bool,
    pub owner_account: Option<AccountId>,
}

/// Tracks open cloud wishes currently executing on a direct user press so background looks do not race them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InFlightCloudWishSet {
    makes: Vec<(RequestId, AccountId, AutomationId)>,
    tasks: Vec<AutomationId>,
    pauses: Vec<AccountId>,
}

impl InFlightCloudWishSet {
    pub fn as_ref(&self) -> InFlightCloudWishes<'_> {
        InFlightCloudWishes { makes: &self.makes, tasks: &self.tasks, pauses: &self.pauses }
    }

    pub fn acquire(&mut self, wish: &OpenCloudWish) -> InFlightWishTag {
        let tag = wish.in_flight_tag();
        if let Some(entry) = &tag.make
            && !self.makes.contains(entry)
        {
            self.makes.push(entry.clone());
        }
        if let Some(id) = &tag.task
            && !self.tasks.contains(id)
        {
            self.tasks.push(id.clone());
        }
        if tag.pause_want.is_some()
            && let Some(acc) = &tag.owner_account
            && !self.pauses.contains(acc)
        {
            self.pauses.push(acc.clone());
        }
        tag
    }

    pub fn release(&mut self, tag: &InFlightWishTag) {
        if let Some(entry) = &tag.make
            && let Some(pos) = self.makes.iter().position(|kept| kept == entry)
        {
            self.makes.remove(pos);
        }
        if let Some(id) = &tag.task
            && let Some(pos) = self.tasks.iter().position(|kept| kept == id)
        {
            self.tasks.remove(pos);
        }
        if tag.pause_want.is_some()
            && let Some(acc) = &tag.owner_account
            && let Some(pos) = self.pauses.iter().position(|kept| kept == acc)
        {
            self.pauses.remove(pos);
        }
    }
}

/// Results of a background cloud look ready to be applied to [`AutomationService`].
#[derive(Clone, Debug, Default)]
pub struct CloudLookUpdate {
    pub places: Vec<CloudPlace>,
    pub orphans: Vec<(RequestId, OrphanRemaining)>,
    pub removed_wishes: Vec<(AutomationId, OrphanRemaining)>,
    pub brought_home: Vec<AutomationId>,
    pub pause_settled: Option<(bool, bool)>,
    pub passes: Vec<(AutomationId, Vec<CloudPass>)>,
    pub runs: Vec<CloudRun>,
    pub has_deferred_wishes: bool,
}

/// A task's schedule in the cloud as recorded in the ledger when a cloud look begins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedCloudTask {
    pub automation: AutomationId,
    pub project: Option<CanonicalDirectory>,
    pub enabled: bool,
    pub was_due: bool,
    pub wish: Option<CloudTaskWish>,
}

/// Snapshot of one account's cloud tasks, open/known runs, and pending wishes in the ledger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudLedgerRecord {
    pub owner: CloudOwner,
    pub since: UtcTimestamp,
    pub tasks: BTreeMap<CloudScheduleId, RecordedCloudTask>,
    pub local_tasks: Vec<(AutomationId, Option<CanonicalDirectory>)>,
    pub runs: BTreeMap<CloudJobId, CloudRun>,
    pub orphans: Vec<PendingCloudSchedule>,
    pub pause_wish: Option<bool>,
}

impl CloudLedgerRecord {
    /// Unsettled known runs plus newly fired jobs belonging to this machine's cloud tasks or orphans.
    pub fn open_runs_with_fired(
        &self,
        fired: &[(CloudScheduleId, CloudJobId, UtcTimestamp)],
        schedule_matches: impl Fn(&CloudScheduleId, &AutomationId) -> bool,
    ) -> Vec<CloudRun> {
        let mut open: Vec<CloudRun> = self.runs.values().filter(|run| !run.is_settled()).cloned().collect();
        for (schedule, job, at) in fired {
            if self.runs.contains_key(job) {
                continue;
            }
            let orphan_found = (!self.tasks.contains_key(schedule))
                .then(|| {
                    self.orphans.iter().find_map(|o| {
                        (o.schedule.as_ref() == Some(schedule) || schedule_matches(schedule, &o.automation)).then(
                            || {
                                let project = self
                                    .local_tasks
                                    .iter()
                                    .find(|(k, _)| k == &o.automation)
                                    .and_then(|(_, p)| p.clone())
                                    .or_else(|| o.project.clone());
                                (o.automation.clone(), project)
                            },
                        )
                    })
                })
                .flatten();
            let found = self.tasks.get(schedule).map(|t| (t.automation.clone(), t.project.clone())).or(orphan_found);
            if let Some((automation, project)) = found {
                open.push(CloudRun::queued(automation, self.owner.clone(), project, job.clone(), *at));
            }
        }
        open
    }

    /// Partitions pending attempts of this machine into `(adopted_attempt_ids, orphans_to_reconcile)`:
    /// an attempt whose schedule is now live in `self.tasks` settles without deleting the live schedule
    /// once `fired_jobs` since `self.since` have been read.
    pub fn partition_orphans(
        &self,
        kept_matches: impl Fn(&AutomationId, &BTreeMap<CloudScheduleId, RecordedCloudTask>) -> bool,
    ) -> (Vec<RequestId>, Vec<&PendingCloudSchedule>) {
        let mut adopted = Vec::new();
        let mut to_reconcile = Vec::new();
        for item in &self.orphans {
            let matches_kept = kept_matches(&item.automation, &self.tasks);
            let same_or_unknown = item.schedule.as_ref().is_none_or(|sid| self.tasks.contains_key(sid));
            if matches_kept && same_or_unknown {
                adopted.push(item.attempt.clone());
            } else {
                to_reconcile.push(item);
            }
        }
        (adopted, to_reconcile)
    }

    /// Recorded cloud tasks carrying an open [`CloudTaskWish::Remove`].
    pub fn removal_wishes(&self) -> Vec<(AutomationId, CloudScheduleId, Vec<CloudJobId>)> {
        self.tasks
            .iter()
            .filter_map(|(sid, task)| match &task.wish {
                Some(CloudTaskWish::Remove { jobs }) => Some((task.automation.clone(), sid.clone(), jobs.clone())),
                _ => None,
            })
            .collect()
    }

    /// Recorded cloud tasks carrying an open [`CloudTaskWish::BringHome`].
    pub fn bring_home_wishes(&self) -> Vec<(AutomationId, CloudScheduleId)> {
        self.tasks
            .iter()
            .filter_map(|(sid, task)| match &task.wish {
                Some(CloudTaskWish::BringHome) => Some((task.automation.clone(), sid.clone())),
                _ => None,
            })
            .collect()
    }

    /// Whether `fired` contains any job of `schedule` that is not yet recorded on disk in `self.runs`.
    pub fn has_unrecorded_runs(
        &self,
        schedule: &CloudScheduleId,
        fired: &[(CloudScheduleId, CloudJobId, UtcTimestamp)],
    ) -> bool {
        fired.iter().any(|(sid, job, _)| sid == schedule && !self.runs.contains_key(job))
    }

    /// Classifies the outcome of switching cloud schedules for `pause_wish` (`Err(true)` = cloud refused,
    /// `Err(false)` = transient error leaving `pause_wish` open for the next look).
    pub const fn classify_pause_outcome(want: bool, outcome: Result<(), bool>) -> Option<(bool, bool)> {
        match outcome {
            Ok(()) => Some((want, true)),
            Err(true) => Some((want, false)),
            Err(false) => None,
        }
    }

    /// Recorded cloud tasks that were due and still exist in `kept_ids`.
    pub fn due_schedules(&self, kept_ids: &[CloudScheduleId]) -> Vec<(AutomationId, CloudScheduleId)> {
        self.tasks
            .iter()
            .filter(|(id, task)| task.was_due && kept_ids.contains(id))
            .map(|(id, task)| (task.automation.clone(), id.clone()))
            .collect()
    }

    /// Schedules in `kept` (`(id, enabled, has_stopped_by)`) that still need switching to settle `want`.
    pub fn pause_turns(
        &self,
        want: bool,
        kept: &[(CloudScheduleId, bool, bool)],
    ) -> Vec<(AutomationId, CloudScheduleId, bool)> {
        self.tasks
            .iter()
            .filter(|(_, task)| task.wish.is_none())
            .filter_map(|(sid, task)| {
                let (_, cur_enabled, is_stopped) = kept.iter().find(|(id, _, _)| id == sid)?;
                if *is_stopped {
                    return None;
                }
                let on = !want && task.enabled;
                (*cur_enabled != on).then(|| (task.automation.clone(), sid.clone(), on))
            })
            .collect()
    }
}

/// Ledger snapshot captured atomically when `begin_remove_wish` or `begin_bring_home_wish` persists a wish.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskWishSnapshot {
    pub id: AutomationId,
    pub owner: CloudOwner,
    pub place: CloudPlace,
    pub project: Option<CanonicalDirectory>,
    pub since: UtcTimestamp,
    pub known_runs: Vec<CloudRun>,
}

impl TaskWishSnapshot {
    /// Newly fired jobs of `self.place.schedule` not already in `self.known_runs`.
    pub fn newly_fired(&self, fired: &[(CloudScheduleId, CloudJobId, UtcTimestamp)]) -> Vec<CloudRun> {
        fired
            .iter()
            .filter(|(sid, job, _)| *sid == self.place.schedule && !self.known_runs.iter().any(|run| &run.job == job))
            .map(|(_, job, at)| {
                CloudRun::queued(self.id.clone(), self.owner.clone(), self.project.clone(), job.clone(), *at)
            })
            .collect()
    }

    /// Unsettled known runs plus newly fired jobs of `self.place.schedule`.
    pub fn open_and_fired(&self, fired: &[(CloudScheduleId, CloudJobId, UtcTimestamp)]) -> Vec<CloudRun> {
        let mut runs: Vec<CloudRun> = self.known_runs.iter().filter(|run| !r_settled(run)).cloned().collect();
        runs.extend(self.newly_fired(fired));
        runs
    }

    pub fn remove_jobs(&self) -> Vec<CloudJobId> {
        match &self.place.wish {
            Some(CloudTaskWish::Remove { jobs }) => jobs.clone(),
            _ => Vec::new(),
        }
    }

    /// Returns an updated snapshot after `runs` have been persisted to disk.
    pub fn with_persisted_runs(mut self, runs: &[CloudRun]) -> Self {
        for run in runs {
            match self.known_runs.iter_mut().find(|k| k.job == run.job) {
                Some(slot) => *slot = run.clone(),
                None => self.known_runs.push(run.clone()),
            }
        }
        self
    }

    /// Builds the write-ahead [`CloudWishAnswer::PersistRunsFirst`] step before schedule deletion.
    pub fn persist_runs_answer(
        self,
        owner: CloudOwner,
        elsewhere: Option<String>,
        runs: Vec<CloudRun>,
        remove: bool,
    ) -> CloudWishAnswer {
        let next = Box::new(self.with_persisted_runs(&runs));
        let action = if remove { OpenCloudWishAction::Remove(next) } else { OpenCloudWishAction::BringHome(next) };
        CloudWishAnswer::PersistRunsFirst { runs, resume: Box::new(OpenCloudWish { owner, elsewhere, action }) }
    }
}

/// What opening a cloud run's output resolves to from the ledger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CloudRunTarget {
    Answer { automation: AutomationId, report: PreviewResourceRef, text: String },
    ProjectFile { project: CanonicalDirectory, file: String },
}

const fn r_settled(run: &CloudRun) -> bool {
    run.is_settled()
}

/// Cloud schedule parameters derived from an [`AutomationTask`] and an optional [`TaskEdit`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudScheduleSpec {
    pub name: String,
    pub cron: String,
    pub prompt: String,
    pub timed_anew: bool,
}

impl CloudScheduleSpec {
    pub fn of_task(task: &AutomationTask, edit: Option<&TaskEdit>) -> Option<Self> {
        let name = edit.and_then(|e| e.name.as_deref()).unwrap_or(&task.name).to_owned();
        let schedule = edit.and_then(|e| e.schedule.as_ref()).unwrap_or(&task.schedule);
        let prompt = edit.and_then(|e| e.prompt.as_deref()).unwrap_or(&task.prompt).to_owned();
        let cron = crate::cloud_cron(schedule)?;
        let timed_anew = edit.is_some_and(|e| e.schedule.is_some());
        Some(Self { name, cron, prompt, timed_anew })
    }
}

/// How a newly created cloud schedule is attached in the ledger once confirmed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CreatedSchedulePurpose {
    Make { task: Box<AutomationTask>, project: Option<CanonicalDirectory>, options: TaskOptions },
    MoveToCloud,
    RecreateGone { enabled: bool },
}

/// A user wish on cloud-hosted automations persisted or validated in the ledger before contacting the cloud.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CloudWish {
    Make { task: Box<AutomationTask>, project: Option<CanonicalDirectory>, options: TaskOptions },
    Save { id: AutomationId, change: crate::TaskSettingChange },
    MoveToCloud(AutomationId),
    Change { id: AutomationId, schedule: CloudScheduleId, edit: Box<TaskEdit> },
    Turn { id: AutomationId, enabled: bool },
    PauseAll(bool),
    Remove(AutomationId),
    BringHome(AutomationId),
}

/// What the cloud must be asked to carry out for an open wish.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenCloudWish {
    pub owner: CloudOwner,
    pub elsewhere: Option<String>,
    pub action: OpenCloudWishAction,
}

impl OpenCloudWish {
    pub fn in_flight_tag(&self) -> InFlightWishTag {
        let make = match &self.action {
            OpenCloudWishAction::CreateSchedule { attempt, id, .. } => {
                Some((attempt.clone(), self.owner.account.clone(), id.clone()))
            }
            _ => None,
        };
        let task = match &self.action {
            OpenCloudWishAction::Remove(snap) | OpenCloudWishAction::BringHome(snap) => Some(snap.id.clone()),
            _ => None,
        };
        let pause_want = match self.action {
            OpenCloudWishAction::PauseAll { paused, .. } => Some(paused),
            _ => None,
        };
        let counts_as_look = matches!(
            self.action,
            OpenCloudWishAction::Remove(_) | OpenCloudWishAction::BringHome(_) | OpenCloudWishAction::PauseAll { .. }
        );
        InFlightWishTag { make, task, pause_want, counts_as_look, owner_account: Some(self.owner.account.clone()) }
    }
}

/// Which cloud operation [`OpenCloudWish`] carries out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenCloudWishAction {
    CreateSchedule {
        attempt: RequestId,
        id: AutomationId,
        spec: CloudScheduleSpec,
        on: bool,
        purpose: CreatedSchedulePurpose,
    },
    ChangeSchedule {
        id: AutomationId,
        schedule: CloudScheduleId,
        spec: CloudScheduleSpec,
        edit: Box<TaskEdit>,
    },
    TurnSchedule {
        id: AutomationId,
        schedule: CloudScheduleId,
        on: bool,
        enabled: bool,
    },
    PauseAll {
        paused: bool,
        turns: Vec<CloudTurn>,
    },
    Remove(Box<TaskWishSnapshot>),
    BringHome(Box<TaskWishSnapshot>),
}

/// Outcome of persisting or validating a [`CloudWish`] before talking to the cloud.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BeginCloudWish {
    Open(Box<OpenCloudWish>),
    Settled(SettledCloudWish),
    UnsupportedCloudInterval,
}

/// Domain classification of a schedule-creation response from the cloud.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CloudCreateReply {
    Made(Box<CloudPlace>),
    CertainlyNotMade,
    Unclear,
}

/// Newly created cloud schedule that could not be attached locally and must be torn down as an orphan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreatedOrphan {
    pub attempt: RequestId,
    pub account: AccountId,
    pub automation: AutomationId,
    pub schedule: CloudScheduleId,
}

/// What the cloud answered for an [`OpenCloudWish`], ready for the ledger to settle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CloudWishAnswer {
    Created {
        attempt: RequestId,
        account: AccountId,
        id: AutomationId,
        purpose: CreatedSchedulePurpose,
        reply: CloudCreateReply,
    },
    Changed {
        id: AutomationId,
        edit: Box<TaskEdit>,
        place: Box<CloudPlace>,
    },
    Turned {
        id: AutomationId,
        enabled: bool,
        place: Box<CloudPlace>,
    },
    PauseAll {
        account: AccountId,
        paused: bool,
        places: Vec<(AutomationId, CloudPlace)>,
        settled: Option<(bool, bool)>,
        elsewhere: Option<String>,
    },
    Remove {
        id: AutomationId,
        remaining: OrphanRemaining,
        runs: Vec<CloudRun>,
    },
    BringHome {
        id: AutomationId,
        runs: Vec<CloudRun>,
    },
    /// Newly discovered run IDs must be persisted on disk before any schedule deletion leaves to the cloud.
    PersistRunsFirst {
        runs: Vec<CloudRun>,
        resume: Box<OpenCloudWish>,
    },
}

impl CloudWishAnswer {
    /// Returns the created schedule info when this answer carries a `Made` schedule (for `if_lost` orphan handling).
    pub fn created_orphan(&self) -> Option<CreatedOrphan> {
        match self {
            Self::Created { attempt, account, id, reply: CloudCreateReply::Made(place), .. } => Some(CreatedOrphan {
                attempt: attempt.clone(),
                account: account.clone(),
                automation: id.clone(),
                schedule: place.schedule.clone(),
            }),
            _ => None,
        }
    }
}

/// Ledger settlement summary after a [`CloudWish`] completes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SettledCloudWish {
    pub deleted: Option<AutomationId>,
    pub elsewhere: Option<String>,
    pub stale_epoch: bool,
    pub continue_with: Option<Box<OpenCloudWish>>,
}

/// What a run found out, in words.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAnswer {
    /// Its first line.
    pub summary: String,
    /// All of it, when that could not be saved in the project: then this record is where it is read. Otherwise it is
    /// the first of the files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

impl CloudAnswer {
    pub fn new(text: String, is_saved: bool) -> Option<Self> {
        Some(Self { summary: first_line(&text)?, text: (!is_saved).then_some(text) })
    }
}

/// A run the cloud made by itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudRun {
    pub job: CloudJobId,
    pub automation: AutomationId,
    /// In whose cloud it ran. Only for this account the cloud has it, wherever its task is by now.
    pub owner: CloudOwner,
    pub at: UtcTimestamp,
    pub state: CloudJobState,
    /// The project it began in, where its files are saved. Its task may have left that since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<CanonicalDirectory>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<CloudAnswer>,
    /// The files it made, as paths below that project.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// How many of its files could not be saved because the cloud no longer has them.
    #[serde(default, skip_serializing_if = "is_none")]
    pub missing: u32,
    /// How many of its files are still waiting to be saved while `awaits_files` is true.
    #[serde(default, skip_serializing_if = "is_none")]
    pub pending_files: u32,
    /// It ended, and its files are still waited for.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub awaits_files: bool,
    /// Its files are waited for because the local project folder cannot be opened or written right now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub awaits_folder: bool,
    /// Whether the cloud's artifact list (`jobs.made`) has been successfully read at least once.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub files_listed: bool,
}

impl CloudRun {
    /// A newly discovered cloud schedule job before its live status is queried.
    pub fn queued(
        automation: AutomationId,
        owner: CloudOwner,
        project: Option<CanonicalDirectory>,
        job: CloudJobId,
        at: UtcTimestamp,
    ) -> Self {
        Self {
            job,
            automation,
            owner,
            at,
            state: CloudJobState::Queued,
            project,
            answer: None,
            files: Vec::new(),
            missing: 0,
            pending_files: 0,
            awaits_files: false,
            awaits_folder: false,
            files_listed: false,
        }
    }

    /// Whether nothing more is to be heard of it.
    pub const fn is_settled(&self) -> bool {
        self.state.is_terminal() && !self.awaits_files
    }

    /// Transitions a non-terminal run from a live status query (`Err(true)` = 404 NotFound -> `Failed`;
    /// `Err(false)` = transient error -> keeps current `state`). Terminal runs never regress.
    pub fn with_queried_state(self, queried: Result<CloudJobState, bool>) -> Self {
        if self.state.is_terminal() {
            return self;
        }
        let state = match queried {
            Ok(next) => next,
            Err(true) => CloudJobState::Failed,
            Err(false) => self.state,
        };
        Self { state, ..self }
    }

    /// Updates a completed run with its inline/saved answer before fetching its files, preserving any files
    /// already saved on an earlier attempt.
    pub fn with_completed_answer(self, says: Option<String>, saved_path: Option<String>) -> Self {
        let already_saved_answer = self.answer.as_ref().is_some_and(|a| a.text.is_none());
        let is_saved = saved_path.is_some() || already_saved_answer;
        let answer_text = says.or_else(|| self.answer.as_ref().and_then(|a| a.text.clone()));
        let answer = answer_text.and_then(|text| CloudAnswer::new(text, is_saved)).or(self.answer);
        let mut files = self.files;
        if let Some(path) = saved_path
            && !files.contains(&path)
        {
            files.insert(0, path);
        }
        Self { state: CloudJobState::Completed, answer, files, ..self }
    }

    /// Handles a failure reading the job's artifact list (`jobs.made`): until the list has been read at least once
    /// (`files_listed`), any failure — including `404 NotFound` — means the list could not be had yet and keeps the
    /// run waiting for delivery (`awaits_files = true`). Once `files_listed` is true, `404` marks remaining pending
    /// files lost.
    pub fn with_file_list_failure(self, not_found: bool) -> Self {
        if not_found && self.files_listed {
            let pending = self.pending_files;
            self.with_files_lost(pending)
        } else {
            self.with_cloud_wait()
        }
    }

    /// Marks remaining files lost when the cloud no longer has an already-listed job (404) or no project exists.
    pub fn with_files_lost(self, extra_lost: u32) -> Self {
        Self {
            missing: self.missing.saturating_add(extra_lost),
            pending_files: 0,
            awaits_files: false,
            awaits_folder: false,
            files_listed: true,
            ..self
        }
    }

    /// Marks the run waiting on a cloud error while fetching its file list.
    pub fn with_cloud_wait(self) -> Self {
        Self { awaits_files: true, awaits_folder: false, ..self }
    }

    /// Applies the outcome of saving `listed_len` artifacts into the run folder.
    pub fn with_saved_files(
        self,
        listed_len: usize,
        paths: Vec<String>,
        missing: u32,
        awaits: bool,
        local_blocked: bool,
    ) -> Self {
        let pending_files = if awaits { (listed_len as u32).saturating_sub(paths.len() as u32 + missing) } else { 0 };
        let mut files = self.files;
        for path in paths {
            if !files.contains(&path) {
                files.push(path);
            }
        }
        Self {
            files,
            missing,
            pending_files,
            awaits_files: awaits,
            awaits_folder: awaits && local_blocked,
            files_listed: true,
            ..self
        }
    }
}

const fn is_none(count: &u32) -> bool {
    *count == 0
}

impl AutomationService {
    /// Where the cloud keeps the schedule of a task; `None` for one that is started here.
    pub fn cloud_place(&self, id: &AutomationId) -> Option<&CloudPlace> {
        self.entry(id).and_then(|entry| entry.cloud.as_ref())
    }

    /// Whether the pages show `id` as running in the cloud right now (an open `BringHome` wish
    /// already shows it on this computer until settled).
    pub fn shown_in_cloud(&self, id: &AutomationId) -> bool {
        self.cloud_place(id).is_some_and(|place| !matches!(place.wish, Some(CloudTaskWish::BringHome)))
    }

    /// Whether a cloud schedule of `account` should run (`task_enabled` while `account` is not effectively paused).
    pub fn cloud_schedule_enabled(&self, task_enabled: bool, account: Option<&AccountId>) -> bool {
        task_enabled && !self.is_effectively_paused_for(account)
    }

    /// Builds the cloud schedule parameters for `id` with `edit`, returning `Ok(None)` when its schedule
    /// cannot be expressed as a cloud cron.
    pub fn cloud_schedule_spec(
        &self,
        id: &AutomationId,
        edit: Option<&TaskEdit>,
    ) -> Result<Option<CloudScheduleSpec>, DomainError> {
        let task = self.task(id).ok_or(DomainError::UnknownAutomation)?;
        Ok(CloudScheduleSpec::of_task(task, edit))
    }

    /// [`Self::cloud_place`] for `asker`, who wants to change it there. Only the account that made it can: to any
    /// other one the cloud says that there is nothing, which would look as if it had ended.
    pub fn cloud_place_for(
        &self,
        id: &AutomationId,
        asker: Option<&AccountId>,
    ) -> Result<Option<&CloudPlace>, DomainError> {
        match self.cloud_place(id) {
            Some(place) if !place.is_gone() && !place.is_of(asker) => {
                Err(DomainError::OfAnotherAccount(place.owner.name.clone()))
            }
            place => Ok(place),
        }
    }

    /// The tasks the cloud starts for `account`, with where it keeps them.
    pub fn in_cloud_of(&self, account: &AccountId) -> impl Iterator<Item = (&AutomationId, &CloudPlace)> {
        self.in_the_cloud().filter(move |(_, place)| place.is_of(Some(account)))
    }

    fn in_the_cloud(&self) -> impl Iterator<Item = (&AutomationId, &CloudPlace)> {
        self.document.tasks.iter().filter_map(|entry| Some((&entry.task.id, entry.cloud.as_ref()?)))
    }

    /// What `asker` has to switch in the cloud when all tasks are paused, or with `false` go on. With it the name
    /// of an account that has some there which stay as they are, because only it can switch them.
    pub fn turns_in_cloud(&self, paused: bool, asker: Option<&AccountId>) -> (Vec<CloudTurn>, Option<String>) {
        let wish_open = self.pause_wish_for(asker).is_some();
        let (mut turns, mut stays) = (Vec::new(), None);
        for (id, place) in self.in_the_cloud() {
            let on = !paused && self.task(id).is_some_and(|task| task.enabled);
            let remote_unknown = wish_open && place.is_of(asker);
            // One the cloud stopped by itself, or that already carries an open Remove/BringHome wish, stays untouched.
            // While a pause_wish is open on disk, what the cloud holds for `asker` is unknown so the next wish is always sent.
            if (!remote_unknown && place.enabled == on) || place.stopped_by.is_some() || place.wish.is_some() {
                continue;
            }
            if place.is_of(asker) {
                turns.push(CloudTurn { id: id.clone(), schedule: place.schedule.clone(), on });
            } else {
                stays = Some(place.owner.name.clone());
            }
        }
        (turns, stays)
    }

    fn note_unasked_cloud_place(&mut self, place: &CloudPlace) {
        if let Some(due) = place.next_due.filter(|_| place.enabled) {
            self.document
                .unasked_cloud_since
                .entry(place.schedule.clone())
                .and_modify(|s| *s = (*s).min(due))
                .or_insert(due);
        }
    }

    /// A new task the cloud starts at `place`. When that cannot be written there is none: this machine would
    /// start it by itself, which nobody asked for.
    pub fn add_in_cloud(
        &mut self,
        task: AutomationTask,
        project: Option<CanonicalDirectory>,
        options: TaskOptions,
        place: CloudPlace,
        ctx: &AutomationContext<'_>,
    ) -> Result<(), DomainError> {
        task.schedule.validate()?;
        let before = self.document.clone();
        self.note_unasked_cloud_place(&place);
        let task = AutomationTask { next_due: None, ..task };
        self.document.tasks.push(TaskEntry {
            task,
            agent: None,
            workspace_directory: project,
            options,
            cloud: Some(place),
            cloud_passes: Vec::new(),
        });
        self.persist_or_restore(before, ctx)
    }

    /// The cloud starts the task from now on, or with `None` this machine does. When that cannot be written
    /// the task stays where it was.
    pub fn move_task(
        &mut self,
        id: &AutomationId,
        place: Option<CloudPlace>,
        ctx: &AutomationContext<'_>,
    ) -> Result<(), DomainError> {
        let (now, paused) = (ctx.clock.now_utc(), self.document.paused);
        let before = self.document.clone();
        if let Some(p) = &place {
            self.note_unasked_cloud_place(p);
        }
        let cloud_runs = &self.document.cloud_runs;
        let Some(entry) = self.document.tasks.iter_mut().find(|entry| &entry.task.id == id) else {
            self.document = before;
            return Err(DomainError::UnknownAutomation);
        };
        let prev_cloud = entry.cloud.clone();
        entry.cloud = place.map(|place| place.after(prev_cloud.as_ref(), now));
        entry.task.next_due = entry.next_from(now, ctx.zone, paused, cloud_runs);
        self.persist_or_restore(before, ctx)
    }

    /// Whether any cloud wish (`PendingCloudSchedule`, `pause_wishes`, `Remove`, `BringHome`) is open on disk.
    pub fn has_open_cloud_wishes(&self) -> bool {
        !self.document.pending_cloud_schedules.is_empty()
            || !self.document.pause_wishes.is_empty()
            || self.in_the_cloud().any(|(_, place)| place.wish.is_some())
    }

    /// Whether an open `MoveToCloud` wish currently holds local execution of `id` so at most one executor runs a slot.
    pub fn is_moving_to_cloud(&self, id: &AutomationId) -> bool {
        self.cloud_place(id).is_none()
            && self.document.pending_cloud_schedules.iter().any(|item| item.moving_to_cloud && &item.automation == id)
    }

    /// Records an open `Remove` wish on disk before telling the cloud (or deletes immediately when local/settled).
    pub fn begin_remove_task(
        &mut self,
        id: &AutomationId,
        asker: Option<&AccountId>,
        ctx: &AutomationContext<'_>,
    ) -> Result<Option<CloudPlace>, DomainError> {
        let place = self.cloud_place_for(id, asker)?.cloned();
        if self.task(id).is_none() {
            return Err(DomainError::UnknownAutomation);
        }
        let active_jobs: Vec<CloudJobId> =
            self.cloud_history(id).filter(|run| !run.state.is_terminal()).map(|run| run.job.clone()).collect();
        let awaits_completed =
            self.cloud_history(id).any(|run| run.state == CloudJobState::Completed && run.awaits_files);
        let Some(mut place) = place else {
            self.delete_task(id, ctx)?;
            return Ok(None);
        };
        if place.is_gone() && active_jobs.is_empty() && !awaits_completed {
            self.delete_task(id, ctx)?;
            return Ok(None);
        }
        let mut jobs = match &place.wish {
            Some(CloudTaskWish::Remove { jobs }) => jobs.clone(),
            _ => Vec::new(),
        };
        for job in active_jobs {
            if !jobs.contains(&job) {
                jobs.push(job);
            }
        }
        place.wish = Some(CloudTaskWish::Remove { jobs });
        let before = self.document.clone();
        let now = ctx.clock.now_utc();
        if let Some(entry) = self.entry_mut(id) {
            entry.task.enabled = false;
            entry.task.next_due = None;
            entry.cloud = Some(place.clone());
        }
        self.cancel_waiting(now, |automation| automation == id);
        self.persist_or_restore(before, ctx)?;
        Ok(Some(place))
    }

    /// Persists an open `Remove` wish and snapshots the task's cloud runs for immediate execution.
    pub fn begin_remove_wish(
        &mut self,
        id: &AutomationId,
        owner: CloudOwner,
        asker: Option<&AccountId>,
        ctx: &AutomationContext<'_>,
    ) -> Result<Option<TaskWishSnapshot>, DomainError> {
        let now = ctx.clock.now_utc();
        let Some(place) = self.begin_remove_task(id, asker, ctx)? else { return Ok(None) };
        Ok(Some(self.wish_snapshot(id, owner, place, now)))
    }

    /// Records runs discovered during a `Remove` step and deletes the task once all active jobs ended,
    /// the cloud schedule is deleted, and any previously completed run has finished delivering its files.
    pub fn settle_remove_task(
        &mut self,
        id: &AutomationId,
        remaining: OrphanRemaining,
        runs: Vec<CloudRun>,
        ctx: &AutomationContext<'_>,
    ) -> Result<bool, DomainError> {
        self.record_cloud_runs(runs, ctx)?;
        if self.task(id).is_none() {
            return Ok(true);
        }
        let awaits_completed =
            self.cloud_history(id).any(|run| run.state == CloudJobState::Completed && run.awaits_files);
        if remaining.is_none() && !awaits_completed {
            self.delete_task(id, ctx)?;
            return Ok(true);
        }
        let before = self.document.clone();
        if let Some(place) = self.entry_mut(id).and_then(|entry| entry.cloud.as_mut()) {
            match remaining {
                None => {
                    place.enabled = false;
                    place.next_due = None;
                    place.stopped_by = Some(GONE.to_owned());
                    place.wish = Some(CloudTaskWish::Remove { jobs: Vec::new() });
                }
                Some((_, jobs)) => {
                    place.wish = Some(CloudTaskWish::Remove { jobs });
                }
            }
        }
        self.persist_or_restore(before, ctx)?;
        Ok(false)
    }

    /// Records an open `BringHome` wish on disk before ending the cloud schedule.
    pub fn begin_bring_home(
        &mut self,
        id: &AutomationId,
        asker: Option<&AccountId>,
        ctx: &AutomationContext<'_>,
    ) -> Result<Option<CloudPlace>, DomainError> {
        let place = self.cloud_place_for(id, asker)?.cloned();
        if self.task(id).is_none() {
            return Err(DomainError::UnknownAutomation);
        }
        let Some(mut place) = place else { return Ok(None) };
        if place.is_gone() {
            self.move_task(id, None, ctx)?;
            return Ok(None);
        }
        place.wish = Some(CloudTaskWish::BringHome);
        let before = self.document.clone();
        if let Some(entry) = self.entry_mut(id) {
            entry.cloud = Some(place.clone());
        }
        self.persist_or_restore(before, ctx)?;
        Ok(Some(place))
    }

    /// Persists an open `BringHome` wish and snapshots the task's cloud runs for immediate execution.
    pub fn begin_bring_home_wish(
        &mut self,
        id: &AutomationId,
        owner: CloudOwner,
        asker: Option<&AccountId>,
        ctx: &AutomationContext<'_>,
    ) -> Result<Option<TaskWishSnapshot>, DomainError> {
        let now = ctx.clock.now_utc();
        let Some(place) = self.begin_bring_home(id, asker, ctx)? else { return Ok(None) };
        Ok(Some(self.wish_snapshot(id, owner, place, now)))
    }

    fn wish_snapshot(
        &self,
        id: &AutomationId,
        owner: CloudOwner,
        place: CloudPlace,
        now: UtcTimestamp,
    ) -> TaskWishSnapshot {
        let project = self.workspace_directory(id).cloned();
        let since = self.cloud_runs_since(&owner.account, now);
        let known_runs = self.cloud_runs_of(&owner.account).cloned().collect();
        TaskWishSnapshot { id: id.clone(), owner, place, project, since, known_runs }
    }

    /// Records any newly fired jobs discovered before schedule deletion and moves the task home.
    pub fn settle_bring_home(
        &mut self,
        id: &AutomationId,
        runs: Vec<CloudRun>,
        ctx: &AutomationContext<'_>,
    ) -> Result<(), DomainError> {
        self.record_cloud_runs(runs, ctx)?;
        self.move_task(id, None, ctx)
    }

    /// Persists `wish` on disk under the account it was pressed under (`owner` / `asker`) and hands over the one
    /// [`OpenCloudWish`] value to execute in the cloud (or [`BeginCloudWish::Settled`] when no cloud request leaves now).
    pub fn begin_cloud_wish(
        &mut self,
        wish: CloudWish,
        owner: Option<CloudOwner>,
        asker: Option<&AccountId>,
        is_current: bool,
        ctx: &AutomationContext<'_>,
    ) -> Result<BeginCloudWish, DomainError> {
        let stale =
            || Ok(BeginCloudWish::Settled(SettledCloudWish { stale_epoch: true, ..SettledCloudWish::default() }));
        match wish {
            CloudWish::Save { id, change } => {
                let place =
                    if change.is_told_to_the_cloud() { self.cloud_place_for(&id, asker)?.cloned() } else { None };
                match (&change, place) {
                    (crate::TaskSettingChange::InCloud(true), None) => {
                        self.begin_cloud_wish(CloudWish::MoveToCloud(id), owner, asker, is_current, ctx)
                    }
                    (crate::TaskSettingChange::InCloud(true), Some(p)) if p.is_gone() => {
                        self.begin_cloud_wish(CloudWish::MoveToCloud(id), owner, asker, is_current, ctx)
                    }
                    (crate::TaskSettingChange::InCloud(false), Some(_)) => {
                        self.begin_cloud_wish(CloudWish::BringHome(id), owner, asker, is_current, ctx)
                    }
                    (
                        crate::TaskSettingChange::When(_)
                        | crate::TaskSettingChange::Name(_)
                        | crate::TaskSettingChange::Prompt(_),
                        Some(p),
                    ) => self.begin_cloud_wish(
                        CloudWish::Change { id, schedule: p.schedule, edit: Box::new(change.edit()) },
                        owner,
                        asker,
                        is_current,
                        ctx,
                    ),
                    _ if !is_current => stale(),
                    (crate::TaskSettingChange::InCloud(true), Some(p)) => {
                        self.move_task(&id, Some(p), ctx)?;
                        Ok(BeginCloudWish::Settled(SettledCloudWish::default()))
                    }
                    _ => {
                        self.update_task(&id, change.edit(), ctx)?;
                        Ok(BeginCloudWish::Settled(SettledCloudWish::default()))
                    }
                }
            }
            CloudWish::Make { task, project, options } => {
                if !is_current {
                    return stale();
                }
                let Some(spec) = CloudScheduleSpec::of_task(&task, None) else {
                    return Ok(BeginCloudWish::UnsupportedCloudInterval);
                };
                let owner = owner.ok_or(DomainError::InvalidState)?;
                let (id, on) = (task.id.clone(), self.cloud_schedule_enabled(task.enabled, Some(&owner.account)));
                let attempt =
                    self.open_cloud_attempt(owner.account.clone(), id.clone(), project.clone(), false, None, ctx)?;
                let purpose = CreatedSchedulePurpose::Make { task, project, options };
                Ok(BeginCloudWish::Open(Box::new(OpenCloudWish {
                    owner,
                    elsewhere: None,
                    action: OpenCloudWishAction::CreateSchedule { attempt, id, spec, on, purpose },
                })))
            }
            CloudWish::MoveToCloud(id) => {
                if !is_current {
                    return stale();
                }
                let task = self.task(&id).ok_or(DomainError::UnknownAutomation)?;
                let (task_enabled, due) = (task.enabled, task.next_due);
                let Some(spec) = self.cloud_schedule_spec(&id, None)? else {
                    return Ok(BeginCloudWish::UnsupportedCloudInterval);
                };
                let owner = owner.ok_or(DomainError::InvalidState)?;
                let on = self.cloud_schedule_enabled(task_enabled, Some(&owner.account));
                let project = self.workspace_directory(&id).cloned();
                let first_slot = on.then_some(due).flatten();
                let attempt =
                    self.open_cloud_attempt(owner.account.clone(), id.clone(), project, true, first_slot, ctx)?;
                Ok(BeginCloudWish::Open(Box::new(OpenCloudWish {
                    owner,
                    elsewhere: None,
                    action: OpenCloudWishAction::CreateSchedule {
                        attempt,
                        id,
                        spec,
                        on,
                        purpose: CreatedSchedulePurpose::MoveToCloud,
                    },
                })))
            }
            CloudWish::Change { id, schedule, edit } => {
                if !is_current {
                    return stale();
                }
                let Some(spec) = self.cloud_schedule_spec(&id, Some(&edit))? else {
                    return Ok(BeginCloudWish::UnsupportedCloudInterval);
                };
                let owner = owner.ok_or(DomainError::InvalidState)?;
                Ok(BeginCloudWish::Open(Box::new(OpenCloudWish {
                    owner,
                    elsewhere: None,
                    action: OpenCloudWishAction::ChangeSchedule { id, schedule, spec, edit },
                })))
            }
            CloudWish::Turn { id, enabled } => {
                if !is_current {
                    return stale();
                }
                let on = self.cloud_schedule_enabled(enabled, asker);
                let Some(place) = self.cloud_place_for(&id, asker)?.cloned().filter(|p| on || !p.is_gone()) else {
                    self.set_enabled(&id, enabled, ctx)?;
                    return Ok(BeginCloudWish::Settled(SettledCloudWish::default()));
                };
                if place.is_gone() {
                    let Some(spec) = self.cloud_schedule_spec(&id, None)? else {
                        return Ok(BeginCloudWish::UnsupportedCloudInterval);
                    };
                    let owner = owner.ok_or(DomainError::InvalidState)?;
                    let project = self.workspace_directory(&id).cloned();
                    let attempt =
                        self.open_cloud_attempt(owner.account.clone(), id.clone(), project, false, None, ctx)?;
                    return Ok(BeginCloudWish::Open(Box::new(OpenCloudWish {
                        owner,
                        elsewhere: None,
                        action: OpenCloudWishAction::CreateSchedule {
                            attempt,
                            id,
                            spec,
                            on,
                            purpose: CreatedSchedulePurpose::RecreateGone { enabled },
                        },
                    })));
                }
                let owner = owner.ok_or(DomainError::InvalidState)?;
                Ok(BeginCloudWish::Open(Box::new(OpenCloudWish {
                    owner,
                    elsewhere: None,
                    action: OpenCloudWishAction::TurnSchedule { id, schedule: place.schedule, on, enabled },
                })))
            }
            CloudWish::PauseAll(paused) => {
                let (turns, elsewhere) = self.turns_in_cloud(paused, asker);
                if !is_current {
                    if let Some(acc) = asker {
                        self.begin_pause_wish_for(acc, paused, true, ctx)?;
                    }
                    return stale();
                }
                if turns.is_empty() {
                    self.set_paused_for(asker, paused, ctx)?;
                    return Ok(BeginCloudWish::Settled(SettledCloudWish { elsewhere, ..SettledCloudWish::default() }));
                }
                let owner = owner.ok_or(DomainError::InvalidState)?;
                self.begin_pause_wish_for(&owner.account, paused, true, ctx)?;
                Ok(BeginCloudWish::Open(Box::new(OpenCloudWish {
                    owner,
                    elsewhere,
                    action: OpenCloudWishAction::PauseAll { paused, turns },
                })))
            }
            CloudWish::Remove(id) => {
                if !is_current {
                    if self.cloud_place(&id).is_some_and(|p| !p.is_gone() && p.is_of(asker)) {
                        self.begin_remove_task(&id, asker, ctx)?;
                    }
                    return stale();
                }
                let now = ctx.clock.now_utc();
                let Some(place) = self.begin_remove_task(&id, asker, ctx)? else {
                    return Ok(BeginCloudWish::Settled(SettledCloudWish {
                        deleted: self.task(&id).is_none().then_some(id),
                        ..SettledCloudWish::default()
                    }));
                };
                let owner = owner.ok_or(DomainError::InvalidState)?;
                let snap = self.wish_snapshot(&id, owner.clone(), place, now);
                Ok(BeginCloudWish::Open(Box::new(OpenCloudWish {
                    owner,
                    elsewhere: None,
                    action: OpenCloudWishAction::Remove(Box::new(snap)),
                })))
            }
            CloudWish::BringHome(id) => {
                if !is_current {
                    if self.cloud_place(&id).is_some_and(|p| !p.is_gone() && p.is_of(asker)) {
                        self.begin_bring_home(&id, asker, ctx)?;
                    }
                    return stale();
                }
                let now = ctx.clock.now_utc();
                let Some(place) = self.begin_bring_home(&id, asker, ctx)? else {
                    return Ok(BeginCloudWish::Settled(SettledCloudWish::default()));
                };
                let owner = owner.ok_or(DomainError::InvalidState)?;
                let snap = self.wish_snapshot(&id, owner.clone(), place, now);
                Ok(BeginCloudWish::Open(Box::new(OpenCloudWish {
                    owner,
                    elsewhere: None,
                    action: OpenCloudWishAction::BringHome(Box::new(snap)),
                })))
            }
        }
    }

    /// Commits or rolls back a [`CloudWishAnswer`] in the ledger, returning `(outcome, created_orphan_if_unwritten)`.
    pub fn settle_cloud_wish(
        &mut self,
        answer: CloudWishAnswer,
        is_current: bool,
        ctx: &AutomationContext<'_>,
    ) -> (Result<SettledCloudWish, DomainError>, Option<CreatedOrphan>) {
        match answer {
            CloudWishAnswer::Created { attempt, account, id, purpose, reply } => match (reply, is_current) {
                (CloudCreateReply::Made(place), false) => (
                    self.update_cloud_attempt(&attempt, Some(place.schedule), Vec::new(), ctx)
                        .map(|()| SettledCloudWish { stale_epoch: true, ..SettledCloudWish::default() }),
                    None,
                ),
                (CloudCreateReply::CertainlyNotMade, true) => {
                    (self.settle_cloud_attempt(&attempt, false, ctx).map(|()| SettledCloudWish::default()), None)
                }
                (CloudCreateReply::CertainlyNotMade, false) | (CloudCreateReply::Unclear, _) => {
                    (Ok(SettledCloudWish { stale_epoch: !is_current, ..SettledCloudWish::default() }), None)
                }
                (CloudCreateReply::Made(place), true) => {
                    let schedule = place.schedule.clone();
                    let res = self.attach_created_schedule(&attempt, &id, purpose, *place, ctx);
                    if res.is_err() {
                        if let Some(item) =
                            self.document.pending_cloud_schedules.iter_mut().find(|item| item.attempt == attempt)
                        {
                            item.schedule = Some(schedule.clone());
                        }
                        self.persist(ctx).ok();
                    }
                    let orphan = res.is_err().then_some(CreatedOrphan { attempt, account, automation: id, schedule });
                    (res.map(|()| SettledCloudWish::default()), orphan)
                }
            },
            CloudWishAnswer::Changed { id, edit, place } => {
                if !is_current {
                    return (Ok(SettledCloudWish { stale_epoch: true, ..SettledCloudWish::default() }), None);
                }
                (
                    self.update_task(&id, *edit, ctx)
                        .and_then(|()| self.move_task(&id, Some(*place), ctx))
                        .map(|()| SettledCloudWish::default()),
                    None,
                )
            }
            CloudWishAnswer::Turned { id, enabled, place } => {
                if !is_current {
                    return (Ok(SettledCloudWish { stale_epoch: true, ..SettledCloudWish::default() }), None);
                }
                (
                    self.set_enabled(&id, enabled, ctx)
                        .and_then(|()| self.move_task(&id, Some(*place), ctx))
                        .map(|()| SettledCloudWish::default()),
                    None,
                )
            }
            CloudWishAnswer::PauseAll { account, paused: _, places, settled, elsewhere } => {
                for (id, place) in places {
                    if self.cloud_place(&id).is_some_and(|p| p.owner.account == account)
                        && let Err(err) = self.move_task(&id, Some(place), ctx)
                    {
                        return (Err(err), None);
                    }
                }
                if !is_current {
                    if let Some((want, false)) = settled {
                        let _ = self.finish_pause_wish_for(&account, want, false, ctx);
                    }
                    return (Ok(SettledCloudWish { stale_epoch: true, ..SettledCloudWish::default() }), None);
                }
                match settled {
                    Some((want, succeeded)) => (
                        self.finish_pause_wish_for(&account, want, succeeded, ctx).map(|()| SettledCloudWish {
                            elsewhere: succeeded.then_some(elsewhere).flatten(),
                            ..SettledCloudWish::default()
                        }),
                        None,
                    ),
                    None => (Ok(SettledCloudWish::default()), None),
                }
            }
            CloudWishAnswer::Remove { id, remaining, runs } => {
                if !is_current {
                    return (Ok(SettledCloudWish { stale_epoch: true, ..SettledCloudWish::default() }), None);
                }
                (
                    self.settle_remove_task(&id, remaining, runs, ctx).map(|deleted| SettledCloudWish {
                        deleted: deleted.then_some(id),
                        ..SettledCloudWish::default()
                    }),
                    None,
                )
            }
            CloudWishAnswer::BringHome { id, runs } => {
                if !is_current {
                    return (Ok(SettledCloudWish { stale_epoch: true, ..SettledCloudWish::default() }), None);
                }
                (self.settle_bring_home(&id, runs, ctx).map(|()| SettledCloudWish::default()), None)
            }
            CloudWishAnswer::PersistRunsFirst { runs, resume } => {
                if !is_current {
                    return (Ok(SettledCloudWish { stale_epoch: true, ..SettledCloudWish::default() }), None);
                }
                (
                    self.record_cloud_runs(runs, ctx)
                        .map(|()| SettledCloudWish { continue_with: Some(resume), ..SettledCloudWish::default() }),
                    None,
                )
            }
        }
    }

    /// Cloud schedule creation attempts started by this machine whose outcome or orphan teardown is not yet settled.
    pub fn pending_cloud_schedules(&self) -> &[PendingCloudSchedule] {
        &self.document.pending_cloud_schedules
    }

    pub(super) fn note_pending_attempt_clock(&mut self, now: UtcTimestamp) -> bool {
        let mut changed = false;
        for item in &mut self.document.pending_cloud_schedules {
            let since = item.since.min(now);
            let seen_until = item.seen_until.max(now);
            if (since, seen_until) != (item.since, item.seen_until) {
                (item.since, item.seen_until) = (since, seen_until);
                changed = true;
            }
        }
        changed
    }

    fn open_cloud_attempt(
        &mut self,
        account: AccountId,
        automation: AutomationId,
        project: Option<CanonicalDirectory>,
        moving_to_cloud: bool,
        first_slot: Option<UtcTimestamp>,
        ctx: &AutomationContext<'_>,
    ) -> Result<RequestId, DomainError> {
        let attempt = ctx.ids.mint_request_id()?;
        let now = ctx.clock.now_utc();
        let since = first_slot.map_or(now, |due| now.min(due));
        let before = self.document.clone();
        self.note_pending_attempt_clock(now);
        self.document.pending_cloud_schedules.push(PendingCloudSchedule {
            attempt: attempt.clone(),
            account,
            automation,
            since,
            first_slot,
            seen_until: now,
            project,
            schedule: None,
            jobs: Vec::new(),
            moving_to_cloud,
        });
        self.persist_or_restore(before, ctx)?;
        Ok(attempt)
    }

    fn attach_created_schedule(
        &mut self,
        attempt: &RequestId,
        id: &AutomationId,
        purpose: CreatedSchedulePurpose,
        place: CloudPlace,
        ctx: &AutomationContext<'_>,
    ) -> Result<(), DomainError> {
        let before = self.document.clone();
        let now = ctx.clock.now_utc();
        self.note_pending_attempt_clock(now);
        self.note_unasked_cloud_place(&place);
        let owner_account = place.owner.account.clone();
        self.document.pending_cloud_schedules.retain(|item| &item.attempt != attempt);
        for item in &mut self.document.pending_cloud_schedules {
            if item.account == owner_account && &item.automation == id {
                item.moving_to_cloud = false;
            }
        }
        match purpose {
            CreatedSchedulePurpose::Make { task, project, options } => {
                task.schedule.validate()?;
                let task = AutomationTask { next_due: None, ..*task };
                self.document.tasks.push(TaskEntry {
                    task,
                    agent: None,
                    workspace_directory: project,
                    options,
                    cloud: Some(place),
                    cloud_passes: Vec::new(),
                });
            }
            CreatedSchedulePurpose::MoveToCloud => {
                let paused = self.document.paused;
                let cloud_runs = &self.document.cloud_runs;
                let entry = self
                    .document
                    .tasks
                    .iter_mut()
                    .find(|entry| &entry.task.id == id)
                    .ok_or(DomainError::UnknownAutomation)?;
                entry.cloud = Some(place.after(entry.cloud.as_ref(), now));
                entry.task.next_due = entry.next_from(now, ctx.zone, paused, cloud_runs);
            }
            CreatedSchedulePurpose::RecreateGone { enabled } => {
                let paused = self.document.paused;
                let cloud_runs = &self.document.cloud_runs;
                let entry = self
                    .document
                    .tasks
                    .iter_mut()
                    .find(|entry| &entry.task.id == id)
                    .ok_or(DomainError::UnknownAutomation)?;
                entry.task.enabled = enabled;
                entry.cloud = Some(place.after(entry.cloud.as_ref(), now));
                entry.task.next_due = entry.next_from(now, ctx.zone, paused, cloud_runs);
                if !enabled {
                    self.cancel_waiting(now, |automation| automation == id);
                }
            }
        }
        self.persist_or_restore(before, ctx)
    }

    /// Records the discovered cloud schedule id and remaining active jobs on `attempt`.
    pub fn update_cloud_attempt(
        &mut self,
        attempt: &RequestId,
        schedule: Option<CloudScheduleId>,
        jobs: Vec<CloudJobId>,
        ctx: &AutomationContext<'_>,
    ) -> Result<(), DomainError> {
        let before = self.document.clone();
        self.note_pending_attempt_clock(ctx.clock.now_utc());
        if let Some(existing) = self.document.pending_cloud_schedules.iter_mut().find(|item| &item.attempt == attempt) {
            if schedule.is_some() {
                existing.schedule = schedule;
            }
            existing.jobs = jobs;
        }
        if self.document == before {
            return Ok(());
        }
        self.persist_or_restore(before, ctx)
    }

    /// Settles `attempt` once its outcome is known: removes only `attempt`, marks any unconfirmed due slots
    /// during an open `MoveToCloud` attempt as served via [`CloudPass`], and advances `next_due` past all
    /// cloud-served slots in the same ledger commit.
    pub fn settle_cloud_attempt(
        &mut self,
        attempt: &RequestId,
        count_unknown_slots: bool,
        ctx: &AutomationContext<'_>,
    ) -> Result<(), DomainError> {
        let before = self.document.clone();
        let now = ctx.clock.now_utc();
        self.note_pending_attempt_clock(now);
        let Some(pos) = self.document.pending_cloud_schedules.iter().position(|item| &item.attempt == attempt) else {
            return Ok(());
        };
        let removed = self.document.pending_cloud_schedules.remove(pos);
        if count_unknown_slots && removed.moving_to_cloud && self.cloud_place(&removed.automation).is_none() {
            let horizon = removed.seen_until.max(now);
            let cloud_runs = &self.document.cloud_runs;
            if let Some(entry) = self.document.tasks.iter_mut().find(|entry| entry.task.id == removed.automation)
                && let Some(mut slot) = removed.first_slot.filter(|first| *first <= horizon)
            {
                let mut added = false;
                for _ in 0..=MAX_HISTORY_PER_AUTOMATION {
                    if entry.cloud_served_phase(slot, ctx.zone, cloud_runs).is_none() {
                        entry.cloud_passes.push(CloudPass { at: slot, reason: String::from("unknown") });
                        added = true;
                    }
                    let Some(next) = entry.task.schedule.next_after(slot, entry.task.anchor, ctx.zone) else {
                        break;
                    };
                    if next > horizon {
                        break;
                    }
                    slot = next;
                }
                if added {
                    entry.cloud_passes.sort_by_key(|pass| pass.at);
                    entry.cloud_passes.dedup_by_key(|pass| pass.at);
                    let excess = entry.cloud_passes.len().saturating_sub(MAX_HISTORY_PER_AUTOMATION);
                    entry.cloud_passes.drain(..excess);
                }
            }
            if !self.is_moving_to_cloud(&removed.automation) {
                let paused = self.document.paused;
                let cloud_runs = &self.document.cloud_runs;
                if let Some(entry) = self.document.tasks.iter_mut().find(|entry| entry.task.id == removed.automation) {
                    entry.task.next_due = entry.next_from(now, ctx.zone, paused, cloud_runs);
                }
            }
        }
        if self.document == before {
            return Ok(());
        }
        self.persist_or_restore(before, ctx)
    }

    /// Snapshots what the ledger knows of `owner`'s cloud tasks, runs, and open wishes,
    /// returning `None` when there is nothing in the cloud for `owner` to follow.
    pub fn cloud_ledger_record(
        &self,
        owner: CloudOwner,
        now: UtcTimestamp,
        in_flight: InFlightCloudWishes<'_>,
    ) -> Option<CloudLedgerRecord> {
        let runs: BTreeMap<_, _> =
            self.cloud_runs_of(&owner.account).map(|run| (run.job.clone(), run.clone())).collect();
        let tasks: BTreeMap<_, _> = self
            .in_cloud_of(&owner.account)
            .map(|(id, place)| {
                let project = self.workspace_directory(id).cloned();
                let enabled = self.task(id).is_some_and(|task| task.enabled);
                let wish = place.wish.clone().filter(|_| !in_flight.tasks.contains(id));
                (
                    place.schedule.clone(),
                    RecordedCloudTask {
                        automation: id.clone(),
                        project,
                        enabled,
                        was_due: place.was_due_by(now),
                        wish,
                    },
                )
            })
            .collect();
        let orphans: Vec<PendingCloudSchedule> = self
            .pending_cloud_schedules()
            .iter()
            .filter(|item| item.account == owner.account)
            .filter(|item| {
                !in_flight.makes.iter().any(|(_, acc, auto)| acc == &item.account && auto == &item.automation)
            })
            .cloned()
            .collect();
        let pause_wish = self.pause_wish_of(&owner.account).filter(|_| !in_flight.pauses.contains(&owner.account));
        let is_any = !tasks.is_empty()
            || !orphans.is_empty()
            || pause_wish.is_some()
            || runs.values().any(|run| !run.is_settled());
        if !is_any {
            return None;
        }
        let local_tasks =
            self.tasks().map(|task| (task.id.clone(), self.workspace_directory(&task.id).cloned())).collect();
        let since = self.cloud_runs_since(&owner.account, now);
        Some(CloudLedgerRecord { owner, since, tasks, local_tasks, runs, orphans, pause_wish })
    }

    /// Applies one orphan reconciliation step (`None` = gone, `Some((schedule, jobs))` = remaining) to `attempt`.
    pub fn apply_orphan_outcome(
        &mut self,
        attempt: &RequestId,
        remaining: OrphanRemaining,
        ctx: &AutomationContext<'_>,
    ) -> Result<(), DomainError> {
        match remaining {
            None => self.settle_cloud_attempt(attempt, true, ctx),
            Some((schedule, jobs)) => self.update_cloud_attempt(attempt, schedule, jobs, ctx),
        }
    }

    /// Applies the results of a cloud look to the ledger in one place, returning ids of tasks whose `Remove` wish completed.
    pub fn apply_cloud_look(
        &mut self,
        account: &AccountId,
        update: CloudLookUpdate,
        ctx: &AutomationContext<'_>,
    ) -> Result<Vec<AutomationId>, DomainError> {
        let CloudLookUpdate {
            places,
            orphans,
            removed_wishes,
            brought_home,
            pause_settled,
            passes,
            runs,
            has_deferred_wishes: _,
        } = update;
        self.cloud_has(account, &places, ctx);
        let unsettled_without_task: Vec<(AutomationId, CloudJobId)> = runs
            .iter()
            .filter(|run| !run.is_settled() && self.task(&run.automation).is_none())
            .map(|run| (run.automation.clone(), run.job.clone()))
            .collect();
        self.record_cloud_passes(passes, ctx)?;
        self.record_cloud_runs(runs, ctx)?;
        for (attempt, remaining) in orphans {
            let remaining = match remaining {
                None => {
                    let keep_jobs: Vec<CloudJobId> = self
                        .document
                        .pending_cloud_schedules
                        .iter()
                        .find(|item| item.attempt == attempt)
                        .map(|item| {
                            unsettled_without_task
                                .iter()
                                .filter(|(auto, _)| auto == &item.automation)
                                .map(|(_, job)| job.clone())
                                .collect()
                        })
                        .unwrap_or_default();
                    (!keep_jobs.is_empty()).then_some((None, keep_jobs))
                }
                some => some,
            };
            self.apply_orphan_outcome(&attempt, remaining, ctx)?;
        }
        for id in brought_home {
            if self.cloud_place(&id).and_then(|place| place.wish.as_ref()) == Some(&CloudTaskWish::BringHome) {
                self.move_task(&id, None, ctx)?;
            }
        }
        let mut deleted = Vec::new();
        for (id, remaining) in removed_wishes {
            let still_removing = matches!(
                self.cloud_place(&id).and_then(|place| place.wish.as_ref()),
                Some(CloudTaskWish::Remove { .. })
            );
            if still_removing && self.settle_remove_task(&id, remaining, Vec::new(), ctx)? {
                deleted.push(id);
            }
        }
        if let Some((want, ok)) = pause_settled
            && self.pause_wish_of(account) == Some(want)
        {
            self.finish_pause_wish_for(account, want, ok, ctx)?;
        }
        Ok(deleted)
    }

    /// Takes in how the cloud has the schedules of `account`. One it does not have any more will never start again,
    /// which the task then says. Of those of other accounts this says nothing. Returns whether anything changed.
    pub fn cloud_has(&mut self, account: &AccountId, kept: &[CloudPlace], ctx: &AutomationContext<'_>) -> bool {
        let (mut changed, time) = (false, ctx.clock.now_utc());
        let places = self.document.tasks.iter_mut().filter_map(|entry| entry.cloud.as_mut());
        for place in places.filter(|place| place.is_of(Some(account))) {
            let now = kept.iter().find(|kept| kept.schedule == place.schedule).cloned();
            let gone =
                || CloudPlace { enabled: false, next_due: None, stopped_by: Some(GONE.to_owned()), ..place.clone() };
            let now = now.unwrap_or_else(gone).after(Some(&*place), time);
            let prev_unasked = self.document.unasked_cloud_since.remove(&now.schedule);
            let next_unasked = now.next_due.filter(|_| now.enabled);
            if let Some(due) = next_unasked {
                self.document.unasked_cloud_since.insert(now.schedule.clone(), due);
            }
            changed |= now != *place || prev_unasked != next_unasked;
            *place = now;
        }
        if changed {
            // What cannot be written now is written with the next change.
            self.persist(ctx).ok();
        }
        changed
    }

    /// From when on the cloud is asked for the runs it made for `account`: the first that is not settled, or behind
    /// the last. It names only so many at a time, so one that never will be holds up the later ones for some days
    /// at most.
    pub fn cloud_runs_since(&self, account: &AccountId, now: UtcTimestamp) -> UtcTimestamp {
        let runs = || self.cloud_runs_of(account);
        let back = UtcTimestamp::from_epoch_millis(now.epoch_millis().saturating_sub(LOOKS_BACK_MILLIS));
        let open = runs().filter(|run| !run.is_settled() && run.at >= back).map(|run| run.at).min();
        let last = runs().map(|run| run.at).max();
        let earliest_attempt = self
            .document
            .pending_cloud_schedules
            .iter()
            .filter(|item| &item.account == account)
            .map(|item| item.since)
            .min();
        let earliest_schedule = self
            .in_cloud_of(account)
            .filter_map(|(_, place)| {
                let recorded = self.document.unasked_cloud_since.get(&place.schedule).copied();
                let live = place.next_due.filter(|_| place.enabled);
                match (recorded, live) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                }
            })
            .filter(|at| *at >= back)
            .min();
        let earliest = match (earliest_attempt, earliest_schedule) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let base = open.or(last).unwrap_or(back);
        earliest.map_or(base, |since| base.min(since))
    }

    /// The runs the cloud made for `account`, oldest first, also of tasks that have left it since.
    pub fn cloud_runs_of(&self, account: &AccountId) -> impl Iterator<Item = &CloudRun> {
        self.document.cloud_runs.iter().filter(move |run| run.owner.account == *account)
    }

    /// The run `job`, whose files `asker` wants. Only the account it ran for has them.
    pub fn cloud_run_for(&self, job: &CloudJobId, asker: Option<&AccountId>) -> Result<&CloudRun, DomainError> {
        let run = self.cloud_run(job).ok_or(DomainError::UnknownRun)?;
        if asker == Some(&run.owner.account) {
            Ok(run)
        } else {
            Err(DomainError::FilesOfAnotherAccount(run.owner.name.clone()))
        }
    }

    /// The runs the cloud made, oldest first.
    pub(crate) fn cloud_runs(&self) -> &[CloudRun] {
        &self.document.cloud_runs
    }

    /// The runs the cloud made of a task, oldest first.
    pub(crate) fn cloud_history(&self, id: &AutomationId) -> impl Iterator<Item = &CloudRun> {
        self.document.cloud_runs.iter().filter(move |run| &run.automation == id)
    }

    pub fn cloud_run(&self, job: &CloudJobId) -> Option<&CloudRun> {
        self.document.cloud_runs.iter().find(|run| &run.job == job)
    }

    /// Resolves whether opening `job`'s output displays its inline answer report or its first saved project file.
    pub fn cloud_run_target(&self, job: &CloudJobId) -> Result<CloudRunTarget, DomainError> {
        let run = self.cloud_run(job).ok_or(DomainError::NoReport)?;
        if let Some(text) = run.answer.as_ref().and_then(|answer| answer.text.clone()) {
            let artifact_id = ArtifactId::new("answer").map_err(|_| DomainError::NoReport)?;
            let report = PreviewResourceRef::RunArtifact { job_id: job.clone(), artifact_id };
            return Ok(CloudRunTarget::Answer { automation: run.automation.clone(), report, text });
        }
        let (project, file) = run.project.clone().zip(run.files.first().cloned()).ok_or(DomainError::NoReport)?;
        Ok(CloudRunTarget::ProjectFile { project, file })
    }

    /// Records runs the cloud made. One that ended stays as it ended, and one of a task that is gone is none.
    pub fn record_cloud_runs(&mut self, runs: Vec<CloudRun>, ctx: &AutomationContext<'_>) -> Result<(), DomainError> {
        let mut changed = false;
        for run in runs.into_iter().filter(|run| self.task(&run.automation).is_some()).collect::<Vec<_>>() {
            let known = self.document.cloud_runs.iter_mut().find(|known| known.job == run.job);
            changed |= match known {
                Some(known) if known.is_settled() || *known == run => false,
                Some(known) => {
                    *known = run;
                    true
                }
                None => {
                    self.document.cloud_runs.push(run);
                    true
                }
            };
        }
        if !changed {
            return Ok(());
        }
        self.document.cloud_runs.sort_by_key(|run| run.at);
        self.prune_cloud_runs();
        self.persist(ctx)
    }

    /// The times the cloud came for a task and started nothing, oldest first.
    pub(crate) fn cloud_passes(&self, id: &AutomationId) -> &[CloudPass] {
        self.entry(id).map_or(&[], |entry| &entry.cloud_passes)
    }

    /// Records what the cloud said of the times each of these tasks was due. It names one again and again.
    pub fn record_cloud_passes(
        &mut self,
        heard: Vec<(AutomationId, Vec<CloudPass>)>,
        ctx: &AutomationContext<'_>,
    ) -> Result<(), DomainError> {
        if heard.is_empty() {
            return Ok(());
        }
        for (id, passes) in heard {
            let Some(entry) = self.entry_mut(&id) else { continue };
            if let Some(place) = &mut entry.cloud {
                place.was_due = false;
            }
            let known = &mut entry.cloud_passes;
            known.extend(passes);
            known.sort_by_key(|pass| pass.at);
            known.dedup_by_key(|pass| pass.at);
            known.drain(..known.len().saturating_sub(MAX_HISTORY_PER_AUTOMATION));
        }
        self.persist(ctx)
    }

    fn prune_cloud_runs(&mut self) {
        let ids: Vec<_> = self.document.tasks.iter().map(|entry| entry.task.id.clone()).collect();
        for id in ids {
            let mut excess = self.cloud_history(&id).count().saturating_sub(MAX_HISTORY_PER_AUTOMATION);
            self.document.cloud_runs.retain(|run| {
                let goes = excess > 0 && run.automation == id && run.state.is_terminal();
                excess -= usize::from(goes);
                !goes
            });
        }
    }
}

/// Why a schedule never starts again that the cloud does not have any more.
pub const GONE: &str = "gone";

impl TaskEntry {
    /// Whether the pages show it as paused right now (`shown_paused` already reflects an open `pause_wish`).
    /// In the cloud it follows what the cloud confirmed, except while a `BringHome` or `pause_wish` is open.
    pub(crate) fn is_paused(&self, shown_paused: bool, pause_wish: Option<bool>) -> bool {
        match &self.cloud {
            Some(place) if !matches!(place.wish, Some(CloudTaskWish::BringHome)) && place.stopped_by.is_none() => {
                pause_wish.map_or(!place.enabled, |want| want || !self.task.enabled)
            }
            _ => shown_paused || !self.task.enabled,
        }
    }

    /// Representative terminal [`RunPhase`] when `slot` of `self` was already served in the cloud
    /// (`cloud_runs` or `self.cloud_passes` within `[slot, next_slot)`), read solely by `slot`'s own time.
    pub(super) fn cloud_served_phase(
        &self,
        slot: UtcTimestamp,
        zone: &LocalZone,
        cloud_runs: &[CloudRun],
    ) -> Option<RunPhase> {
        let next_slot = self.task.schedule.next_after(slot, self.task.anchor, zone);
        let in_slot = |at: UtcTimestamp| at >= slot && next_slot.is_none_or(|next| at < next);
        if let Some(run) = cloud_runs.iter().find(|run| run.automation == self.task.id && in_slot(run.at)) {
            let phase = match run.state {
                CloudJobState::Failed => RunPhase::Failed { reason: RunFailureReason::TurnFailed },
                _ => RunPhase::Cancelled,
            };
            return Some(phase);
        }
        if self.cloud_passes.iter().any(|pass| in_slot(pass.at)) {
            return Some(RunPhase::Cancelled);
        }
        None
    }

    /// Next due slot here after `now` that has not already been served in the cloud. What the cloud starts never is.
    pub(super) fn next_from(
        &self,
        now: UtcTimestamp,
        zone: &LocalZone,
        paused: bool,
        cloud_runs: &[CloudRun],
    ) -> Option<UtcTimestamp> {
        if self.cloud.is_some() || paused || !self.task.enabled {
            return None;
        }
        let mut cursor = now;
        for _ in 0..=MAX_HISTORY_PER_AUTOMATION {
            let cand = self.task.schedule.next_after(cursor, self.task.anchor, zone)?;
            if self.cloud_served_phase(cand, zone, cloud_runs).is_none() {
                return Some(cand);
            }
            cursor = cand;
        }
        None
    }
}
