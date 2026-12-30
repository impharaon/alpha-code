//! When the tasks of an account are looked after, and what a look at them means. A task goes on without this
//! application; what it made is fetched then as soon as it runs again.

use std::collections::BTreeSet;

use codepuppy_contracts::entities::{AccountId, AutomationRunId, CloudJobId, RequestId};
use codepuppy_contracts::ports::{ClockPort, MonotonicInstant};

use crate::AccountNow;
use crate::activity::{JobStatus, RunActivity, Stopping};
use crate::delivery::DueRun;
use crate::jobs::{CloudContext, CloudJobService, DispatchOutcome, PendingRun};
use crate::progress::{Stage, StopWish};
use crate::returns::{BackDue, TakingEngine};
use crate::tools::CloudRequestPlanner;

/// How often the cloud is asked about one task: at first, and once the youngest of them is this old.
pub(crate) const LOOK_SOON: u64 = 3_000_000_000;
const LOOK_LATER: u64 = 10_000_000_000;
const YOUNG_MILLIS: i64 = 60_000;

/// What is done for the tasks of an account away from the user. Of each kind one is on its way at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Errand {
    /// Asking how far they are, and telling the cloud which to stop.
    Look,
    /// Fetching the files of one that ended.
    Files,
    /// Fetching one image that was paid for and is not saved.
    Image,
    /// Giving those that are back to the engine that has their chats.
    Back,
}

/// What this process knows of the tasks beyond the ledger.
#[derive(Debug, Default)]
pub struct TaskFollower {
    /// When the cloud was last asked how far they are.
    looked: Option<MonotonicInstant>,
    /// Something is to be told that does not wait for the next look.
    is_due: bool,
    under_way: BTreeSet<Errand>,
    /// The jobs whose wish to end is on its way to the record.
    stops: BTreeSet<CloudJobId>,
}

impl TaskFollower {
    /// The tasks of `account` the cloud is to be asked about now: those something was ordered of, and any that is to
    /// end. All of them together ask as often as one alone.
    pub fn look_due(
        &self,
        jobs: &CloudJobService,
        account: &AccountId,
        clock: &dyn ClockPort,
    ) -> Option<Vec<PendingRun>> {
        let (mut running, unwanted) = (jobs.pollable(account), jobs.unwanted(account));
        running.retain(|run| run.order.is_some() || run.job().is_some_and(|job| unwanted.contains(job)));
        let youngest = running.iter().map(|run| run.created_at.epoch_millis()).max()?;
        let is_young = clock.now_utc().epoch_millis().saturating_sub(youngest) < YOUNG_MILLIS;
        let pause = if is_young { LOOK_SOON } else { LOOK_LATER } * running.len() as u64;
        let is_early = |at: MonotonicInstant| clock.monotonic().saturating_elapsed_since(at) < pause;
        let waits = self.under_way.contains(&Errand::Look) || (!self.is_due && self.looked.is_some_and(is_early));
        (!waits).then_some(running)
    }

    /// The ended task of `account` whose files are to be fetched next.
    pub fn files_due(&self, jobs: &CloudJobService, account: &AccountId, now: MonotonicInstant) -> Option<DueRun> {
        if self.under_way.contains(&Errand::Files) { None } else { jobs.due(account, now).into_iter().next() }
    }

    /// The paid image of `account` that is to be fetched next.
    pub fn image_due(&self, jobs: &CloudJobService, account: &AccountId, now: MonotonicInstant) -> Option<PendingRun> {
        if self.under_way.contains(&Errand::Image) { None } else { jobs.due_images(account, now).into_iter().next() }
    }

    /// What is to be done about the tasks of `account` that are back ([`CloudJobService::back_due`]).
    pub fn back_due(
        &self,
        jobs: &CloudJobService,
        account: &AccountId,
        engine: &TakingEngine<'_>,
        goes_on: &dyn Fn(&AutomationRunId) -> Option<bool>,
        now: MonotonicInstant,
    ) -> Option<BackDue> {
        if self.under_way.contains(&Errand::Back) { None } else { jobs.back_due(account, engine, goes_on, now) }
    }

    /// `errand` is on its way. A look takes along whatever was to be told.
    pub fn begun(&mut self, errand: Errand) {
        self.under_way.insert(errand);
        self.is_due &= errand != Errand::Look;
    }

    /// `errand` ended, or nobody will hear of it.
    pub fn ended(&mut self, errand: Errand) {
        self.under_way.remove(&errand);
    }

    /// The look that ended `at` heard this. Returns whether something is due because of it: the files of a task that
    /// ended, or a stop that was wished for meanwhile.
    pub fn looked(&mut self, at: MonotonicInstant, heard: &Heard) -> bool {
        self.looked = Some(at);
        !heard.ended.is_empty() || self.is_due
    }

    /// Whether the user just wanted `job` to end, and that is not on record yet.
    pub fn is_stop_asked(&self, job: &CloudJobId) -> bool {
        self.stops.contains(job)
    }

    /// How far a wish to stop `run` is. One that is on record says more than the one the user just had.
    pub fn stop_of(&self, run: &RunActivity) -> StopWish {
        if run.stage().0 == Stage::Fetching {
            StopWish::Over
        } else if run.is_stopping {
            StopWish::Stopping
        } else if run.job.as_ref().is_some_and(|job| self.is_stop_asked(job)) {
            StopWish::Asked
        } else {
            StopWish::No
        }
    }

    /// The wish that `job` ends is on its way to the record.
    pub fn stop_asked(&mut self, job: CloudJobId) {
        self.stops.insert(job);
    }

    /// That wish is on record: the cloud is told with the next look, which is due now.
    pub fn stop_recorded(&mut self, job: &CloudJobId) {
        self.stop_lost(job);
        self.is_due = true;
    }

    /// Nobody put that wish on record. The user may ask again.
    pub fn stop_lost(&mut self, job: &CloudJobId) {
        self.stops.remove(job);
    }
}

/// What the cloud said of the jobs it was asked about.
#[derive(Debug, Default)]
pub struct Heard {
    pub ended: Vec<JobStatus>,
    /// What became of telling it to stop one, by the request that started it.
    pub stops: Vec<(RequestId, Stopping)>,
}

impl CloudJobService {
    /// Asks how far `runs` are, and has those stopped that are to end. What the cloud does not know any more
    /// is not asked about again; what it did not answer is asked again with the next look. Nobody is asked for an account that left.
    pub fn look(&self, runs: &[PendingRun], planner: &CloudRequestPlanner<'_>, ctx: &CloudContext<'_>) -> Heard {
        let (mut heard, mut said) = (Heard::default(), Vec::new());
        let AccountNow { epoch, id } = ctx.account.current();
        // Asked for each: while the cloud answers for one, somebody may come to wait for another.
        let is_unwanted = |job| id.as_ref().is_some_and(|account| self.unwanted(account).contains(job));
        for (run, job) in runs.iter().filter_map(|run| Some((run, run.job()?))) {
            if ctx.account.current_epoch() != epoch {
                break;
            }
            if is_unwanted(job) {
                let told = self.stop(job, planner, ctx);
                heard.stops.push((run.request_id.clone(), told.as_ref().map_or(Stopping::Unknown, Stopping::of)));
                if let Ok(DispatchOutcome::Answered { body, .. }) = told {
                    said.extend(JobStatus::decode(&body));
                }
                continue;
            }
            said.extend(self.query(job, planner, ctx).ok());
        }
        heard.ended = said.into_iter().filter(|status| status.phase.is_terminal()).collect();
        heard
    }

    /// The jobs of `account` that still run although whoever started them has `given_up`, and nobody has said so yet.
    pub fn given_up(&self, account: &AccountId, given_up: &[CloudJobId]) -> Vec<CloudJobId> {
        let runs = self.pollable(account).into_iter().filter(|run| !run.is_unwanted());
        runs.filter_map(|run| run.job().cloned()).filter(|job| given_up.contains(job)).collect()
    }

    /// How many runs wait until the account that started them signs in again.
    pub fn waiting_for_others(&self, account: Option<&AccountId>) -> usize {
        self.ledger().document.runs.iter().filter(|run| Some(&run.account) != account).count()
    }
}
