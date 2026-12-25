//! Tasks the cloud starts by itself: it keeps their schedule, and what it ran while this computer was off is
//! read later. Here they are never due.

use codepuppy_contracts::entities::{AutomationId, CanonicalDirectory, CloudJobId, CloudScheduleId};
use codepuppy_contracts::primitives::UtcTimestamp;
use serde::{Deserialize, Serialize};

use super::{AutomationService, CloudJobState, MAX_HISTORY_PER_AUTOMATION, TaskEntry, TaskOptions};
use crate::{AutomationContext, AutomationTask, DomainError};

/// How far back the cloud is asked for what ran while nobody looked, when nothing is known yet.
const LOOKS_BACK_MILLIS: i64 = 7 * 24 * 3_600_000;

/// The schedule the cloud keeps for a task, as it was last heard of.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudPlace {
    pub schedule: CloudScheduleId,
    /// Whether the cloud starts it. It switches one off by itself that goes on failing.
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_due: Option<UtcTimestamp>,
    /// Why the cloud switched it off by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_by: Option<String>,
}

/// A run the cloud made by itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudRun {
    pub job: CloudJobId,
    pub automation: AutomationId,
    pub at: UtcTimestamp,
    pub state: CloudJobState,
    /// The project it began in, where its files are saved. Its task may have left that since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<CanonicalDirectory>,
    /// The files it made, as paths below that project.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// How many of its files could not be saved.
    #[serde(default, skip_serializing_if = "is_none")]
    pub missing: u32,
    /// It ended, and the cloud did not hand over all of its files yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub awaits_files: bool,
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

    /// The tasks the cloud starts, with where it keeps them.
    pub fn in_the_cloud(&self) -> impl Iterator<Item = (&AutomationId, &CloudPlace)> {
        self.document.tasks.iter().filter_map(|entry| Some((&entry.task.id, entry.cloud.as_ref()?)))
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
        let task = AutomationTask { next_due: None, queued: None, ..task };
        self.document.tasks.push(TaskEntry {
            task,
            agent: None,
            workspace_directory: project,
            options,
            cloud: Some(place),
        });
        let written = self.persist(ctx);
        if written.is_err() {
            self.document.tasks.retain(|entry| entry.task.id != id);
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
        let (now, paused) = (ctx.clock.now_utc(), self.document.paused);
        let entry = self.entry_mut(id).ok_or(DomainError::UnknownAutomation)?;
        let before = entry.clone();
        entry.cloud = place;
        (entry.task.next_due, entry.task.queued) = (entry.next_from(now, ctx.zone, paused), None);
        let written = self.persist(ctx);
        if let (Err(_), Some(entry)) = (&written, self.entry_mut(id)) {
            *entry = before;
        }
        written
    }

    /// Takes in how the cloud has these schedules. One it does not have any more will never start again, which
    /// the task then says. Returns whether anything changed.
    pub fn cloud_has(&mut self, kept: &[CloudPlace], ctx: &AutomationContext<'_>) -> bool {
        let mut changed = false;
        for place in self.document.tasks.iter_mut().filter_map(|entry| entry.cloud.as_mut()) {
            let now = kept.iter().find(|kept| kept.schedule == place.schedule).cloned();
            let gone =
                || CloudPlace { enabled: false, next_due: None, stopped_by: Some(GONE.to_owned()), ..place.clone() };
            let now = now.unwrap_or_else(gone);
            changed |= now != *place;
            *place = now;
        }
        if changed {
            // What cannot be written now is written with the next change.
            self.persist(ctx).ok();
        }
        changed
    }

    /// From when on the cloud is asked for the runs it made: the first that is not settled, or behind the last.
    /// It names only so many at a time, so one that never will be holds up the later ones for some days at most.
    pub fn cloud_runs_since(&self, now: UtcTimestamp) -> UtcTimestamp {
        let runs = || self.document.cloud_runs.iter();
        let back = UtcTimestamp::from_epoch_millis(now.epoch_millis().saturating_sub(LOOKS_BACK_MILLIS));
        let open = runs().filter(|run| !run.is_settled() && run.at >= back).map(|run| run.at).min();
        let last = runs().map(|run| run.at).max();
        open.or(last).unwrap_or(back)
    }

    /// The runs the cloud made of a task, oldest first.
    pub fn cloud_history(&self, id: &AutomationId) -> impl Iterator<Item = &CloudRun> {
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
    /// When it is due here next. What the cloud starts never is.
    pub(super) fn next_from(&self, now: UtcTimestamp, zone: &crate::LocalZone, paused: bool) -> Option<UtcTimestamp> {
        if self.cloud.is_some() { None } else { self.task.next_from(now, zone, paused) }
    }
}
