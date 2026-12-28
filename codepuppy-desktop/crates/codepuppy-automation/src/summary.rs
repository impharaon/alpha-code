//! What every page says of the automations, read off the ledger in one pass when it changed: the list, the counts,
//! the head of a page and each window's sidebar take it from here. How a run stands, whether it is over, and which
//! of a task's facts comes first is decided here and nowhere else. All the runs of one task are read only for the
//! page that lists them ([`AutomationService::runs_of`]).

use std::collections::BTreeMap;
use std::sync::Arc;

use codepuppy_contracts::entities::{AccountId, AutomationId, AutomationRunId};
use codepuppy_contracts::primitives::UtcTimestamp;

use crate::runner::{
    AutomationService, CloudJobState, CloudPass, CloudRun, RunFailureReason, RunPhase, RunRecord, TaskEntry,
};

/// How a run stands, wherever it was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunState {
    /// It is on record, and nobody was asked to begin it yet.
    Waiting,
    /// It was sent, and nobody could say yet whether it arrived.
    Unknown,
    /// Whoever is to run it has it, and it has not begun.
    Accepted,
    Running,
    Succeeded,
    /// The cloud does not say why.
    Failed(Option<RunFailureReason>),
    Stopped,
    /// The cloud came and started none.
    Skipped,
}

impl RunState {
    /// Whether nothing more becomes of a run that was started.
    pub const fn is_over(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed(_) | Self::Stopped)
    }
}

impl From<&RunPhase> for RunState {
    fn from(phase: &RunPhase) -> Self {
        match phase {
            RunPhase::Queued | RunPhase::WaitsForEngine => Self::Waiting,
            RunPhase::PendingStage => Self::Unknown,
            RunPhase::Staged => Self::Accepted,
            RunPhase::Running { .. } => Self::Running,
            RunPhase::Succeeded { .. } => Self::Succeeded,
            RunPhase::Failed { reason } => Self::Failed(Some(*reason)),
            RunPhase::Cancelled => Self::Stopped,
        }
    }
}

impl From<CloudJobState> for RunState {
    fn from(state: CloudJobState) -> Self {
        match state {
            CloudJobState::Queued => Self::Accepted,
            CloudJobState::Running | CloudJobState::Blocked | CloudJobState::Cancelling => Self::Running,
            CloudJobState::Completed => Self::Succeeded,
            CloudJobState::Failed => Self::Failed(None),
            CloudJobState::Cancelled => Self::Stopped,
            CloudJobState::Gone => Self::Unknown,
        }
    }
}

/// A run of a task, or a time that started none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ran<'a> {
    Here(&'a RunRecord),
    InCloud(&'a CloudRun),
    Passed(&'a CloudPass),
}

impl Ran<'_> {
    pub const fn at(self) -> UtcTimestamp {
        match self {
            Self::Here(run) => run.started_at,
            Self::InCloud(run) => run.at,
            Self::Passed(pass) => pass.at,
        }
    }

    pub fn state(self) -> RunState {
        match self {
            Self::Here(run) => RunState::from(&run.phase),
            Self::InCloud(run) => run.state.into(),
            Self::Passed(pass) if pass.has_failed() => RunState::Failed(None),
            Self::Passed(_) => RunState::Skipped,
        }
    }
}

/// A run made here that has not ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenRun {
    pub run: AutomationRunId,
    pub state: RunState,
    pub since: UtcTimestamp,
    /// The user wants it to end.
    pub is_stopping: bool,
}

/// The latest run of a task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LastRun {
    at: UtcTimestamp,
    state: RunState,
    waits_for_engine: bool,
    was_late: bool,
}

/// How many runs of a task stand how.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RunCounts {
    /// Those nobody has begun yet, as far as anybody knows.
    pub waiting: usize,
    pub unknown: usize,
    pub running: usize,
    /// Those that are over, and how many of them succeeded.
    pub ended: usize,
    pub succeeded: usize,
    pub skipped: usize,
}

impl RunCounts {
    fn add(&mut self, state: RunState) {
        let count = match state {
            RunState::Waiting | RunState::Accepted => &mut self.waiting,
            RunState::Unknown => &mut self.unknown,
            RunState::Running => &mut self.running,
            RunState::Succeeded | RunState::Failed(_) | RunState::Stopped => &mut self.ended,
            RunState::Skipped => &mut self.skipped,
        };
        *count += 1;
        self.succeeded += usize::from(state == RunState::Succeeded);
    }

    pub const fn all(&self) -> usize {
        self.waiting + self.unknown + self.running + self.ended + self.skipped
    }
}

/// An unsettled wish about a plan while the cloud's answer is not yet known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingTaskWish {
    /// Stopping active cloud runs and deleting the plan (`CloudTaskWish::Remove`).
    Removing,
    /// Moving the plan from this computer to the cloud (`PendingCloudSchedule::moving_to_cloud`).
    MovingToCloud,
    /// Bringing the plan from the cloud back to this computer (`CloudTaskWish::BringHome`).
    BringingHome,
    /// Pausing all plans (`pause_wish == Some(true)`).
    Pausing,
    /// Resuming all plans (`pause_wish == Some(false)`).
    Resuming,
}

impl PendingTaskWish {
    /// Whether this wish is changing where the plan runs (`Row::Place`).
    pub const fn moves_place(self) -> bool {
        matches!(self, Self::MovingToCloud | Self::BringingHome)
    }

    fn of(entry: &TaskEntry, is_moving_to_cloud: bool, is_paused: bool, pause_wish: Option<bool>) -> Option<Self> {
        let place = entry.cloud.as_ref();
        match place.and_then(|place| place.wish.as_ref()) {
            Some(crate::CloudTaskWish::Remove { .. }) => Some(Self::Removing),
            Some(crate::CloudTaskWish::BringHome) => Some(Self::BringingHome),
            None if is_moving_to_cloud => Some(Self::MovingToCloud),
            None => match pause_wish {
                Some(true) if is_paused => Some(Self::Pausing),
                Some(false) if !is_paused && entry.task.enabled && place.is_none_or(|p| p.stopped_by.is_none()) => {
                    Some(Self::Resuming)
                }
                _ => None,
            },
        }
    }
}

/// What there is to say of a task first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskStanding<'a> {
    /// An unsettled wish is stopping, moving or resuming it.
    Wish(PendingTaskWish),
    /// A run of it has not ended.
    Open(&'a OpenRun),
    /// The user wants that it does not start by itself.
    Paused,
    /// Its latest run failed, then.
    Failed(UtcTimestamp),
    /// It waits for its time, and this became of its latest run.
    Rests(Option<RunState>),
}

/// What keeps a task from running as it says, or kept its latest run from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hindrance<'a> {
    /// Its run waits for an engine that has what the user changed since.
    WaitsForEngine,
    /// The cloud switched it off, in its own word for why.
    StoppedByCloud(&'a str),
    /// The system does not start the application for it.
    NotWoken,
    /// Its run had to wait for the engine first.
    WasLate,
}

/// What the pages say of one task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskSummary {
    pub id: AutomationId,
    pub name: String,
    pub is_in_cloud: bool,
    pub is_paused: bool,
    pub is_removing: bool,
    pub is_bringing_home: bool,
    pub open_wish: Option<PendingTaskWish>,
    pub counts: RunCounts,
    open: Option<OpenRun>,
    last: Option<LastRun>,
    next_due: Option<UtcTimestamp>,
    stopped_by: Option<String>,
    /// How long the runs took that succeeded, in milliseconds, and how many of them are known to.
    took: (i64, i64),
}

impl TaskSummary {
    /// The task without its runs, reflecting any open wish (`Remove`, `BringHome`, `MoveToCloud`, `pause_wish`) right away.
    fn of(entry: &TaskEntry, is_moving_to_cloud: bool, shown_paused: bool, pause_wish: Option<bool>) -> Self {
        let place = entry.cloud.as_ref();
        let is_paused = entry.is_paused(shown_paused, pause_wish);
        let open_wish = PendingTaskWish::of(entry, is_moving_to_cloud, is_paused, pause_wish);
        let is_removing = open_wish == Some(PendingTaskWish::Removing);
        let is_bringing_home = open_wish == Some(PendingTaskWish::BringingHome);
        let shown_place = place.filter(|_| !is_bringing_home);
        Self {
            id: entry.task.id.clone(),
            name: entry.task.name.clone(),
            is_in_cloud: shown_place.is_some(),
            is_paused,
            is_removing,
            is_bringing_home,
            open_wish,
            counts: RunCounts::default(),
            open: None,
            last: None,
            next_due: if open_wish.is_some() || is_paused {
                None
            } else {
                match shown_place {
                    Some(place) => place.next_due.filter(|_| place.enabled),
                    None => entry.task.next_due,
                }
            },
            stopped_by: shown_place.and_then(|place| place.stopped_by.clone()),
            took: (0, 0),
        }
    }

    /// Takes in one of its runs. Of two that began at the same time the one that comes later is the latest.
    fn take_in(&mut self, ran: Ran<'_>) {
        let (at, state) = (ran.at(), ran.state());
        self.counts.add(state);
        let mut last = LastRun { at, state, waits_for_engine: false, was_late: false };
        if let Ran::Here(run) = ran {
            last.waits_for_engine = run.phase == RunPhase::WaitsForEngine;
            last.was_late = run.waited_for_engine && run.was_accepted;
            if let (RunState::Succeeded, Some(took)) = (state, run.took_millis()) {
                self.took = (self.took.0.saturating_add(took), self.took.1 + 1);
            }
            // The one at work comes before one that waits for its turn.
            let is_first = self.open.as_ref().is_none_or(|open| open.state == RunState::Waiting);
            if !run.phase.is_terminal() && (run.phase.is_sent() || is_first) {
                let (run, is_stopping) = (run.run_id.clone(), run.stop_wanted);
                self.open = Some(OpenRun { run, state, since: at, is_stopping });
            }
        }
        if self.last.is_none_or(|known| at >= known.at) {
            self.last = Some(last);
        }
    }

    /// The first of what is true of it.
    pub fn standing(&self) -> TaskStanding<'_> {
        if self.open_wish == Some(PendingTaskWish::Removing) {
            return TaskStanding::Wish(PendingTaskWish::Removing);
        }
        match (&self.open, self.open_wish, &self.last) {
            (Some(open), _, _) => TaskStanding::Open(open),
            (None, _, _) if self.is_paused => TaskStanding::Paused,
            (None, Some(wish), _) => TaskStanding::Wish(wish),
            (None, None, Some(LastRun { at, state: RunState::Failed(_), .. })) => TaskStanding::Failed(*at),
            (None, None, last) => TaskStanding::Rests(last.map(|last| last.state)),
        }
    }

    /// When it runs next. Of one in the cloud only its own account hears what comes after that.
    pub fn next_run(&self, now: UtcTimestamp) -> Option<UtcTimestamp> {
        self.next_due.filter(|due| !self.is_in_cloud || *due > now)
    }

    /// How long a run takes that succeeds, in milliseconds, as far as that is known.
    pub fn average_millis(&self) -> Option<i64> {
        let (took, runs) = self.took;
        (runs > 0).then(|| took / runs)
    }

    /// The first of what the user has to know of it. One that is paused is not hindered. `is_woken` is whether the
    /// system starts the application when something is due.
    pub fn hindrance(&self, is_woken: bool) -> Option<Hindrance<'_>> {
        if self.is_paused {
            return None;
        }
        let of_last = |says: fn(&LastRun) -> bool| self.last.as_ref().is_some_and(says);
        if of_last(|last| last.waits_for_engine) {
            return Some(Hindrance::WaitsForEngine);
        }
        let is_missed = !self.is_in_cloud && !is_woken;
        let stopped = self.stopped_by.as_deref().map(Hindrance::StoppedByCloud);
        stopped
            .or_else(|| is_missed.then_some(Hindrance::NotWoken))
            .or_else(|| of_last(|last| last.was_late).then_some(Hindrance::WasLate))
    }
}

/// What the pages say of all of them, as the ledger was when this was made.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// In the order of the ledger.
    pub tasks: Vec<TaskSummary>,
    /// How many the cloud starts.
    pub in_cloud: usize,
    /// How many failed when they last ran, as the list marks them.
    pub failed: usize,
    /// The user paused all of them (including an open pause-all wish being settled).
    pub is_paused: bool,
    /// A pause-all or resume-all wish is open on disk awaiting cloud settlement.
    pub is_pausing: bool,
}

impl Summary {
    /// Looks at each of `runs` once. Those of a task come oldest first, the ones made here before those of the cloud.
    pub(crate) fn of<'a>(
        is_paused: bool,
        is_pausing: bool,
        mut tasks: Vec<TaskSummary>,
        runs: impl Iterator<Item = (&'a AutomationId, Ran<'a>)>,
    ) -> Self {
        let places: BTreeMap<_, _> = tasks.iter().enumerate().map(|(at, task)| (task.id.clone(), at)).collect();
        for (id, run) in runs {
            if let Some(task) = places.get(id).and_then(|at| tasks.get_mut(*at)) {
                task.take_in(run);
            }
        }
        let count = |is: fn(&TaskSummary) -> bool| tasks.iter().filter(|task| is(task)).count();
        let failed = count(|task| matches!(task.standing(), TaskStanding::Failed(_)));
        Self { in_cloud: count(|task| task.is_in_cloud), failed, is_paused, is_pausing, tasks }
    }

    pub fn task(&self, id: &AutomationId) -> Option<&TaskSummary> {
        self.tasks.iter().find(|task| &task.id == id)
    }
}

/// Pre-projected [`Summary`] views keyed by the active account's open pause wish (`None`, `Some(true)`, `Some(false)`).
#[derive(Clone, Debug, Default)]
pub struct AccountSummaries {
    plain: Arc<Summary>,
    pausing: Option<Arc<Summary>>,
    resuming: Option<Arc<Summary>>,
}

impl AccountSummaries {
    pub fn of(service: &AutomationService) -> Self {
        let wishes = service.pause_wishes();
        Self {
            plain: Arc::new(service.summary_with_local_pause_wish(None)),
            pausing: wishes.values().any(|w| *w).then(|| Arc::new(service.summary_with_local_pause_wish(Some(true)))),
            resuming: wishes
                .values()
                .any(|w| !*w)
                .then(|| Arc::new(service.summary_with_local_pause_wish(Some(false)))),
        }
    }

    pub fn for_account(&self, service: &AutomationService, account: Option<&AccountId>) -> &Summary {
        match service.pause_wish_for(account) {
            Some(true) => self.pausing.as_deref().unwrap_or(&self.plain),
            Some(false) => self.resuming.as_deref().unwrap_or(&self.plain),
            None => &self.plain,
        }
    }
}

impl AutomationService {
    /// What the pages say of the tasks now (signed-out view), made in one pass over the runs.
    pub fn summary(&self) -> Summary {
        self.summary_for(None)
    }

    /// What the pages say of the tasks when `current_account` is signed in.
    pub fn summary_for(&self, current_account: Option<&AccountId>) -> Summary {
        self.summary_with_local_pause_wish(self.pause_wish_for(current_account))
    }

    /// Builds [`Summary`] using `local_pause_wish` for local tasks and the global toggle, while each cloud task
    /// reads only its own `place.owner.account`'s persisted pause wish.
    pub fn summary_with_local_pause_wish(&self, local_pause_wish: Option<bool>) -> Summary {
        let entries = self.entries();
        let shown_paused = local_pause_wish.unwrap_or(self.paused());
        let here = self.runs().iter().map(|run| (&run.automation, Ran::Here(run)));
        let in_cloud = self.cloud_runs().iter().map(|run| (&run.automation, Ran::InCloud(run)));
        let passes = entries.iter().map(|entry| (&entry.task.id, &entry.cloud_passes));
        let passed = passes.flat_map(|(id, passes)| passes.iter().map(move |pass| (id, Ran::Passed(pass))));
        let tasks = entries
            .iter()
            .map(|entry| {
                let task_pause_wish = match &entry.cloud {
                    Some(place) if !matches!(place.wish, Some(crate::CloudTaskWish::BringHome)) => {
                        self.pause_wish_of(&place.owner.account)
                    }
                    _ => local_pause_wish,
                };
                TaskSummary::of(entry, self.is_moving_to_cloud(&entry.task.id), shown_paused, task_pause_wish)
            })
            .collect();
        Summary::of(shown_paused, local_pause_wish.is_some(), tasks, here.chain(in_cloud).chain(passed))
    }

    /// The runs of a task, the newest first, for the page that lists them. Those that began at the same time keep
    /// their order.
    pub fn runs_of(&self, id: &AutomationId) -> Vec<Ran<'_>> {
        let here = self.runs().iter().filter(|run| &run.automation == id).map(Ran::Here);
        let in_cloud = self.cloud_history(id).map(Ran::InCloud);
        let mut runs: Vec<_> = here.chain(in_cloud).chain(self.cloud_passes(id).iter().map(Ran::Passed)).collect();
        runs.reverse();
        runs.sort_by_key(|run| std::cmp::Reverse(run.at()));
        runs
    }
}
