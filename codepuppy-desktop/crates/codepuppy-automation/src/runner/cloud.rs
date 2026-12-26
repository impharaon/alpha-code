//! Tasks the cloud starts by itself: it keeps their schedule, and what it ran while this computer was off is
//! read later. Here they are never due.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{AccountId, AutomationId, CanonicalDirectory, CloudJobId, CloudScheduleId};
use codepuppy_contracts::primitives::UtcTimestamp;
use serde::{Deserialize, Serialize};

use super::{AutomationService, CloudJobState, MAX_HISTORY_PER_AUTOMATION, TaskEntry, TaskOptions, first_line};
use crate::{AutomationContext, AutomationTask, DomainError};

/// How far back the cloud is asked for what ran while nobody looked, when nothing is known yet.
const LOOKS_BACK_MILLIS: i64 = 7 * 24 * 3_600_000;

/// The account in whose cloud a schedule is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudOwner {
    pub account: AccountId,
    /// What its user knows it by.
    pub name: String,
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
    /// Whether the cloud came for it by `now`, as far as is known, and was not asked since what became of that.
    pub fn was_due_by(&self, now: UtcTimestamp) -> bool {
        self.was_due || (self.enabled && self.next_due.is_some_and(|due| due <= now))
    }

    /// The same schedule as it is known now, after it was known as `before`.
    fn after(self, before: Option<&Self>, now: UtcTimestamp) -> Self {
        let before = before.filter(|before| before.schedule == self.schedule);
        Self { was_due: self.was_due || before.is_some_and(|before| before.was_due_by(now)), ..self }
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

/// A cloud schedule creation initiated by this machine whose outcome or orphan cleanup is not yet settled.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingCloudSchedule {
    pub account: AccountId,
    pub automation: AutomationId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<CloudScheduleId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jobs: Vec<CloudJobId>,
}

/// A task's schedule in the cloud as recorded in the ledger when a cloud look begins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedCloudTask {
    pub automation: AutomationId,
    pub project: Option<CanonicalDirectory>,
    pub was_due: bool,
}

/// Snapshot of one account's cloud tasks, open/known runs, and pending orphan creations in the ledger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudLedgerRecord {
    pub owner: CloudOwner,
    pub since: UtcTimestamp,
    pub tasks: BTreeMap<CloudScheduleId, RecordedCloudTask>,
    pub local_tasks: Vec<(AutomationId, Option<CanonicalDirectory>)>,
    pub runs: BTreeMap<CloudJobId, CloudRun>,
    pub orphans: Vec<PendingCloudSchedule>,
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
            let orphan_id = (!self.tasks.contains_key(schedule))
                .then(|| {
                    self.orphans.iter().find_map(|o| {
                        (o.schedule.as_ref() == Some(schedule) || schedule_matches(schedule, &o.automation))
                            .then_some(&o.automation)
                    })
                })
                .flatten();
            let found = self
                .tasks
                .get(schedule)
                .map(|t| (t.automation.clone(), t.project.clone()))
                .or_else(|| orphan_id.and_then(|id| self.local_tasks.iter().find(|(k, _)| k == id).cloned()));
            if let Some((automation, project)) = found {
                open.push(CloudRun {
                    job: job.clone(),
                    automation,
                    owner: self.owner.clone(),
                    at: *at,
                    state: CloudJobState::Queued,
                    project,
                    answer: None,
                    files: Vec::new(),
                    missing: 0,
                    pending_files: 0,
                    awaits_files: false,
                    awaits_folder: false,
                });
            }
        }
        open
    }

    /// Pending orphan entries of this machine that are not already adopted by a recorded cloud task.
    pub fn active_orphans(
        &self,
        kept_matches: impl Fn(&AutomationId, &BTreeMap<CloudScheduleId, RecordedCloudTask>) -> bool,
    ) -> Vec<&PendingCloudSchedule> {
        self.orphans.iter().filter(|o| !kept_matches(&o.automation, &self.tasks)).collect()
    }

    /// Recorded cloud tasks that were due and still exist in `kept_ids`.
    pub fn due_schedules(&self, kept_ids: &[CloudScheduleId]) -> Vec<(AutomationId, CloudScheduleId)> {
        self.tasks
            .iter()
            .filter(|(id, task)| task.was_due && kept_ids.contains(id))
            .map(|(id, task)| (task.automation.clone(), id.clone()))
            .collect()
    }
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
}

impl CloudRun {
    /// Whether nothing more is to be heard of it.
    pub const fn is_settled(&self) -> bool {
        self.state.is_terminal() && !self.awaits_files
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
        let (mut turns, mut stays) = (Vec::new(), None);
        for (id, place) in self.in_the_cloud() {
            let on = !paused && self.task(id).is_some_and(|task| task.enabled);
            // One the cloud stopped by itself waits for the user to look at it.
            if place.enabled == on || place.stopped_by.is_some() {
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
        let id = task.id.clone();
        let owner_account = place.owner.account.clone();
        let before_pending = self.document.pending_cloud_schedules.clone();
        let task = AutomationTask { next_due: None, ..task };
        self.document.tasks.push(TaskEntry {
            task,
            agent: None,
            workspace_directory: project,
            options,
            cloud: Some(place),
            cloud_passes: Vec::new(),
        });
        self.document.pending_cloud_schedules.retain(|entry| entry.account != owner_account || entry.automation != id);
        let written = self.persist(ctx);
        if written.is_err() {
            self.document.tasks.retain(|entry| entry.task.id != id);
            self.document.pending_cloud_schedules = before_pending;
        }
        written
    }

    /// The cloud starts the task from now on, or with `None` this machine does. When that cannot be written
    /// the task stays where it was.
    pub fn move_task(
        &mut self,
        id: &AutomationId,
        place: Option<CloudPlace>,
        ctx: &AutomationContext<'_>,
    ) -> Result<(), DomainError> {
        let (now, paused) = (ctx.clock.now_utc(), self.is_effectively_paused());
        let owner_account = place.as_ref().map(|place| place.owner.account.clone());
        let before_pending = self.document.pending_cloud_schedules.clone();
        let entry = self.entry_mut(id).ok_or(DomainError::UnknownAutomation)?;
        let before = entry.clone();
        entry.cloud = place.map(|place| place.after(before.cloud.as_ref(), now));
        entry.task.next_due = entry.next_from(now, ctx.zone, paused);
        if let Some(account) = &owner_account {
            self.document.pending_cloud_schedules.retain(|item| &item.account != account || &item.automation != id);
        }
        let written = self.persist(ctx);
        if let (Err(_), Some(entry)) = (&written, self.entry_mut(id)) {
            *entry = before;
            self.document.pending_cloud_schedules = before_pending;
        }
        written
    }

    /// Cloud schedule creations started by this machine whose outcome or orphan teardown is not yet settled.
    pub fn pending_cloud_schedules(&self) -> &[PendingCloudSchedule] {
        &self.document.pending_cloud_schedules
    }

    /// Persists a pending cloud schedule creation on disk BEFORE any `POST` leaves to the cloud.
    pub fn note_pending_cloud_schedule(
        &mut self,
        account: AccountId,
        automation: AutomationId,
        ctx: &AutomationContext<'_>,
    ) -> Result<(), DomainError> {
        if self
            .document
            .pending_cloud_schedules
            .iter()
            .any(|item| item.account == account && item.automation == automation)
        {
            return Ok(());
        }
        let before = self.document.pending_cloud_schedules.clone();
        self.document.pending_cloud_schedules.push(PendingCloudSchedule {
            account,
            automation,
            schedule: None,
            jobs: Vec::new(),
        });
        let written = self.persist(ctx);
        if written.is_err() {
            self.document.pending_cloud_schedules = before;
        }
        written
    }

    /// Records the discovered cloud schedule id and remaining active jobs of a pending orphan entry.
    pub fn update_pending_cloud_schedule(
        &mut self,
        account: &AccountId,
        automation: &AutomationId,
        schedule: Option<CloudScheduleId>,
        jobs: Vec<CloudJobId>,
        ctx: &AutomationContext<'_>,
    ) -> Result<(), DomainError> {
        let before = self.document.pending_cloud_schedules.clone();
        match self
            .document
            .pending_cloud_schedules
            .iter_mut()
            .find(|item| &item.account == account && &item.automation == automation)
        {
            Some(existing) => {
                if schedule.is_some() {
                    existing.schedule = schedule;
                }
                existing.jobs = jobs;
            }
            None => self.document.pending_cloud_schedules.push(PendingCloudSchedule {
                account: account.clone(),
                automation: automation.clone(),
                schedule,
                jobs,
            }),
        }
        if self.document.pending_cloud_schedules == before {
            return Ok(());
        }
        let written = self.persist(ctx);
        if written.is_err() {
            self.document.pending_cloud_schedules = before;
        }
        written
    }

    /// Clears a pending cloud schedule entry once creation was definitely refused or its orphan teardown finished.
    pub fn clear_pending_cloud_schedule(
        &mut self,
        account: &AccountId,
        automation: &AutomationId,
        ctx: &AutomationContext<'_>,
    ) -> Result<(), DomainError> {
        let before = self.document.pending_cloud_schedules.clone();
        self.document.pending_cloud_schedules.retain(|item| &item.account != account || &item.automation != automation);
        if self.document.pending_cloud_schedules == before {
            return Ok(());
        }
        let written = self.persist(ctx);
        if written.is_err() {
            self.document.pending_cloud_schedules = before;
        }
        written
    }

    /// Snapshots what the ledger knows of `owner`'s cloud tasks, runs, and pending orphan schedules,
    /// returning `None` when there is nothing in the cloud for `owner` to follow.
    pub fn cloud_ledger_record(
        &self,
        owner: CloudOwner,
        now: UtcTimestamp,
        in_flight: &[(AccountId, AutomationId)],
    ) -> Option<CloudLedgerRecord> {
        let runs: BTreeMap<_, _> =
            self.cloud_runs_of(&owner.account).map(|run| (run.job.clone(), run.clone())).collect();
        let tasks: BTreeMap<_, _> = self
            .in_cloud_of(&owner.account)
            .map(|(id, place)| {
                let project = self.workspace_directory(id).cloned();
                (
                    place.schedule.clone(),
                    RecordedCloudTask { automation: id.clone(), project, was_due: place.was_due_by(now) },
                )
            })
            .collect();
        let orphans: Vec<PendingCloudSchedule> = self
            .pending_cloud_schedules()
            .iter()
            .filter(|item| item.account == owner.account)
            .filter(|item| !in_flight.contains(&(item.account.clone(), item.automation.clone())))
            .cloned()
            .collect();
        let is_any = !tasks.is_empty() || !orphans.is_empty() || runs.values().any(|run| !run.is_settled());
        if !is_any {
            return None;
        }
        let local_tasks =
            self.tasks().map(|task| (task.id.clone(), self.workspace_directory(&task.id).cloned())).collect();
        let since = self.cloud_runs_since(&owner.account, now);
        Some(CloudLedgerRecord { owner, since, tasks, local_tasks, runs, orphans })
    }

    /// Applies one orphan reconciliation step (`None` = gone, `Some((schedule, jobs))` = remaining).
    pub fn apply_orphan_outcome(
        &mut self,
        account: &AccountId,
        automation: &AutomationId,
        remaining: OrphanRemaining,
        ctx: &AutomationContext<'_>,
    ) -> Result<(), DomainError> {
        match remaining {
            None => self.clear_pending_cloud_schedule(account, automation, ctx),
            Some((schedule, jobs)) => self.update_pending_cloud_schedule(account, automation, schedule, jobs, ctx),
        }
    }

    /// Applies the results of a cloud look to the ledger in one place.
    pub fn apply_cloud_look(
        &mut self,
        account: &AccountId,
        places: &[CloudPlace],
        orphans: Vec<(AutomationId, OrphanRemaining)>,
        passes: Vec<(AutomationId, Vec<CloudPass>)>,
        runs: Vec<CloudRun>,
        ctx: &AutomationContext<'_>,
    ) -> Result<(), DomainError> {
        self.cloud_has(account, places, ctx);
        for (automation, remaining) in orphans {
            self.apply_orphan_outcome(account, &automation, remaining, ctx).ok();
        }
        self.record_cloud_passes(passes, ctx)?;
        self.record_cloud_runs(runs, ctx)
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
            changed |= now != *place;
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
        open.or(last).unwrap_or(back)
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
    /// Whether it does not start by itself because the user wants that, who may have paused all. In the cloud it is
    /// what the cloud was told: one that could not be told goes on.
    pub(crate) fn is_paused(&self, all_paused: bool) -> bool {
        match &self.cloud {
            Some(place) if place.stopped_by.is_none() => !place.enabled,
            _ => all_paused || !self.task.enabled,
        }
    }

    /// When it is due here next. What the cloud starts never is.
    pub(super) fn next_from(&self, now: UtcTimestamp, zone: &crate::LocalZone, paused: bool) -> Option<UtcTimestamp> {
        if self.cloud.is_some() { None } else { self.task.next_from(now, zone, paused) }
    }
}
