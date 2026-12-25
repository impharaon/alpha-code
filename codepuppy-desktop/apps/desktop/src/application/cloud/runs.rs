//! The tasks of the account while they run in the cloud, and the way of what they made to the folder each was
//! ordered for. One look and one fetch are on their way at a time. A task goes on without this application;
//! what it made is fetched then as soon as it runs again.

use std::path::Path;

use codepuppy_cloud::{Attempt, DueRun, JobPhase, MadeFile, PendingRun, Stopping};
use codepuppy_extensions::encoding::format_iso_utc;
use codepuppy_platform::network::cloud::runs::{NewFile, RunFolder};

use super::*;

/// How often the cloud is asked about one task: at first, and once the youngest of them is this old.
const LOOK_SOON: u64 = 3_000_000_000;
const LOOK_LATER: u64 = 10_000_000_000;
const YOUNG_MILLIS: i64 = 60_000;

/// What a task made, where it is saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Made {
    /// The folder it was ordered for.
    pub(crate) folder: CanonicalDirectory,
    /// Its files there.
    pub(crate) files: Vec<String>,
    /// What it says in words.
    pub(crate) answer: Option<String>,
}

/// What this process knows of the tasks beyond the ledger.
#[derive(Default)]
pub(super) struct Followed {
    /// When the cloud was last asked how far they are.
    looked: Option<MonotonicInstant>,
    /// Something is to be told that does not wait for the next look.
    is_due: bool,
    is_looking: bool,
    is_fetching: bool,
    made: BTreeMap<CloudJobId, Made>,
    /// The jobs whose wish to end is on its way to the record.
    stops: BTreeSet<CloudJobId>,
}

/// What the cloud said of the jobs it was asked about.
#[derive(Default)]
pub(super) struct Heard {
    ended: Vec<JobStatus>,
    /// What became of telling it to stop one, by the request that started it.
    stops: Vec<(RequestId, Stopping)>,
}

/// The files of a run that were saved, and what became of the others.
#[derive(Default)]
pub(in crate::application) struct SavedFiles {
    /// Their paths in the project.
    pub(in crate::application) paths: Vec<String>,
    /// How many are not to be had, or not to be saved.
    pub(in crate::application) missing: u32,
    /// The cloud did not hand over the rest now.
    pub(in crate::application) awaits: bool,
}

/// Saves the files `listed` in `folder`. One that is there already is not fetched again.
pub(in crate::application) fn save_listed(
    desk: &CloudDesk,
    mut folder: Option<&mut RunFolder>,
    listed: &[MadeFile],
) -> SavedFiles {
    let mut saved = SavedFiles::default();
    for MadeFile { name, descriptor, artifact } in listed {
        let (Some(folder), Some(artifact)) = (&mut folder, artifact) else {
            saved.missing += 1;
            continue;
        };
        if let Some(path) = folder.saved(artifact.id()) {
            saved.paths.push(path);
            continue;
        }
        match desk.file(artifact) {
            Ok(bytes) => match folder.save(NewFile { name, id: artifact.id(), descriptor, bytes: &bytes }) {
                Ok(path) => saved.paths.push(path),
                Err(_) => saved.missing += 1,
            },
            Err(error) if is_final(&error) => saved.missing += 1,
            Err(_) => {
                saved.awaits = true;
                break;
            }
        }
    }
    saved
}

/// What the record of a run calls its answer. No file of the cloud has such an id.
const ANSWER: &str = "answer";

/// Saves what a run `says` in `folder`, where it stays to be read. `None` when it cannot be saved there. Once saved
/// it is found again although the cloud says nothing any more.
pub(in crate::application) fn save_answer(folder: Option<&mut RunFolder>, says: Option<&str>) -> Option<String> {
    let folder = folder?;
    folder.saved(ANSWER).or_else(|| {
        let (name, bytes) = ("answer.md", says?.as_bytes());
        let descriptor =
            serde_json::json!({ "id": ANSWER, "name": name, "mime": "text/markdown", "size": bytes.len() });
        folder.save(NewFile { name, id: ANSWER, descriptor: &descriptor, bytes }).ok()
    })
}

/// Whether asking again would bring the same.
fn is_final(error: &CloudError) -> bool {
    let is_refused = |failure: &CloudFailure| {
        matches!(
            failure,
            CloudFailure::NotFound | CloudFailure::InvalidRequest { .. } | CloudFailure::ContractIncompatible
        )
    };
    matches!(error, CloudError::Refused(failure) if is_refused(failure)) || *error == CloudError::ContractIncompatible
}

/// Fetches what the task `due` made and saves it with what the cloud says of its end.
fn fetch(desk: &CloudDesk, due: &DueRun) -> (Attempt, Option<Made>) {
    let folder = ProjectFolder::open(Path::new(due.order.folder.as_str())).ok();
    let now = format_iso_utc(desk.clock.now_utc());
    let Some(mut folder) = folder.and_then(|folder| RunFolder::open(folder, due.job.as_str(), now).ok()) else {
        return (Attempt::Failed, None);
    };
    if let Some(session) = &due.order.session {
        folder.ordered_by(session.as_str());
    }
    let about =
        CloudToolCall { job: Some(due.job.clone()), ..CloudToolCall::new(FirstPartyCloudTool::Status, Vec::new()) };
    let said = match desk.send(&about) {
        Ok(DispatchOutcome::Answered { body, .. }) => body,
        Ok(DispatchOutcome::Refused { failure, .. }) if is_final(&CloudError::Refused(failure.clone())) => {
            return (Attempt::Failed, None);
        }
        _ => return (Attempt::Unanswered, None),
    };
    let (Ok(status), Ok(document)) = (JobStatus::decode(&said), serde_json::from_slice(&said)) else {
        return (Attempt::Failed, None);
    };
    if folder.write("status.json", &document).is_err() {
        return (Attempt::Failed, None);
    }
    let mut made = Made { folder: due.order.folder.clone(), files: Vec::new(), answer: None };
    if due.phase != JobPhase::Completed {
        return (Attempt::Saved, Some(made));
    }
    let listed = match desk.run(|jobs, planner, ctx| jobs.made(&due.job, planner, ctx)) {
        Ok(listed) => listed,
        Err(error) if is_final(&error) => return (Attempt::Failed, None),
        Err(_) => return (Attempt::Unanswered, None),
    };
    let says = status.document();
    let answer = save_answer(Some(&mut folder), says.as_deref());
    let mut saved = save_listed(desk, Some(&mut folder), &listed);
    saved.missing += u32::from(says.is_some() && answer.is_none());
    (made.files, made.answer) = (answer.into_iter().chain(saved.paths).collect(), status.answer());
    match saved {
        SavedFiles { awaits: true, .. } => (Attempt::Unanswered, None),
        SavedFiles { missing: 0, .. } if folder.close().is_ok() => (Attempt::Saved, Some(made)),
        _ => (Attempt::Failed, Some(made)),
    }
}

/// Asks how far `runs` are, and has those stopped that are to end. What the cloud does not know any more has ended.
pub(super) fn look(desk: &CloudDesk, runs: &[PendingRun]) -> Heard {
    let (mut heard, mut said) = (Heard::default(), Vec::new());
    let unwanted = desk.account.as_ref().map(|account| desk.jobs.unwanted(account)).unwrap_or_default();
    for (run, job) in runs.iter().filter_map(|run| Some((run, run.job()?))) {
        if unwanted.contains(job) {
            let told = desk.run(|runs, planner, ctx| runs.stop(job, planner, ctx));
            heard.stops.push((run.request_id.clone(), told.as_ref().map_or(Stopping::Unknown, Stopping::of)));
            if let Ok(DispatchOutcome::Answered { body, .. }) = told {
                said.extend(JobStatus::decode(&body));
            }
            continue;
        }
        match desk.run(|runs, planner, ctx| runs.query(job, planner, ctx)) {
            Ok(status) => said.push(status),
            Err(CloudError::Refused(CloudFailure::NotFound)) => {
                desk.run(|runs, _, ctx| runs.lost(job, ctx)).ok();
            }
            Err(_) => {}
        }
    }
    heard.ended = said.into_iter().filter(|status| status.phase.is_terminal()).collect();
    heard
}

impl CloudScope {
    pub(super) fn made(&self, job: &CloudJobId) -> Option<&Made> {
        self.followed.made.get(job)
    }

    /// Whether the user just wanted `job` to end, and that is not on record yet.
    pub(super) fn is_stop_asked(&self, job: &CloudJobId) -> bool {
        self.followed.stops.contains(job)
    }
}

impl HostCore {
    /// Has the cloud asked how far the tasks of the account are, and what the ended ones made fetched, when
    /// that is due. Returns whether it asked.
    pub(in crate::application) fn follow_cloud_tasks(&mut self) -> bool {
        let is_in = self.start.account_known()
            && (self.account.service().is_none() || self.account.signed_in().is_some())
            && !self.data_clear.is_running();
        if !is_in {
            return false;
        }
        let Some(jobs) = self.cloud.host.read() else { return false };
        self.ask_admissions() | self.fetch_due(&jobs) | self.look_at_tasks(&jobs)
    }

    fn look_at_tasks(&mut self, jobs: &CloudJobService) -> bool {
        let Some(account) = self.cloud_account() else { return false };
        let clock = Arc::clone(&self.cloud.host.clock);
        let (mut running, unwanted) = (jobs.pollable(&account), jobs.unwanted(&account));
        running.retain(|run| run.order.is_some() || run.job().is_some_and(|job| unwanted.contains(job)));
        let known: BTreeSet<_> = jobs.activity(&account).into_iter().filter_map(|run| run.job).collect();
        let followed = &mut self.cloud.followed;
        followed.made.retain(|job, _| known.contains(job));
        let Some(youngest) = running.iter().map(|run| run.created_at.epoch_millis()).max() else { return false };
        let is_young = clock.now_utc().epoch_millis().saturating_sub(youngest) < YOUNG_MILLIS;
        // All of them together ask as often as one alone.
        let pause = if is_young { LOOK_SOON } else { LOOK_LATER } * running.len() as u64;
        let is_early = |at: MonotonicInstant| clock.monotonic().saturating_elapsed_since(at) < pause;
        if followed.is_looking || (!followed.is_due && followed.looked.is_some_and(is_early)) {
            return false;
        }
        let Ok(desk) = self.cloud_desk() else { return false };
        let job = cloud_job(
            None,
            desk,
            move |desk| (look(desk, &running), desk.clock.monotonic()),
            |own: &mut Own<'_, CloudScope>, effects, (heard, at): (Heard, _)| {
                (own.followed.looked, own.followed.is_looking) = (Some(at), false);
                own.heard_of_stops(&heard.stops);
                if !heard.ended.is_empty() || own.followed.is_due {
                    effects.look_again(CloudEffect::FollowTasks);
                }
                if !heard.ended.is_empty() {
                    effects.look_again(AutomationEffect::JobsHeard(heard.ended));
                }
                None
            },
        );
        let is_asked = self.submit(job.lost_untold().if_lost(|own, _, _| own.followed.is_looking = false)).is_ok();
        let followed = &mut self.cloud.followed;
        (followed.is_looking, followed.is_due) = (is_asked, followed.is_due && !is_asked);
        is_asked
    }

    /// Fetches what the first of the ended tasks made that is due.
    fn fetch_due(&mut self, jobs: &CloudJobService) -> bool {
        let (account, now) = (self.cloud_account(), self.cloud.host.clock.monotonic());
        let due = account.and_then(|account| jobs.due(&account, now).into_iter().next());
        let Some(due) = due.filter(|_| !self.cloud.followed.is_fetching) else { return false };
        let Ok(desk) = self.cloud_desk() else { return false };
        let (jobs, storage) = (jobs.clone(), Arc::clone(&self.cloud.host.storage));
        let job = cloud_job(
            None,
            desk,
            move |desk| {
                let (attempt, made) = fetch(desk, &due);
                jobs.attempted(&due.job, attempt, desk.clock.monotonic(), storage.as_ref());
                (due.job, made)
            },
            |own: &mut Own<'_, CloudScope>, effects, (job, made): (CloudJobId, Option<Made>)| {
                own.followed.is_fetching = false;
                own.followed.made.extend(made.map(|made| (job, made)));
                effects.look_again(CloudEffect::FollowTasks);
                None
            },
        );
        let is_begun = self.submit(job.lost_untold().if_lost(|own, _, _| own.followed.is_fetching = false)).is_ok();
        self.cloud.followed.is_fetching |= is_begun;
        is_begun
    }

    /// `job` is to end. That is on record before the cloud is told, and it is told until it has answered.
    pub(super) fn stop_job(&mut self, window: Option<WindowId>, job: CloudJobId) -> Result<(), HostError> {
        let jobs = self.cloud.host.readable()?;
        let Some(account) = self.cloud_account() else { return Ok(()) };
        if self.cloud.is_stop_asked(&job) {
            return Ok(());
        }
        let storage = Arc::clone(&self.cloud.host.storage);
        let (asked, lost) = (job.clone(), job.clone());
        let store = move || -> Settle<CloudScope> {
            let stored = jobs.want_stop(&asked, &account, storage.as_ref());
            Box::new(move |own, _, effects| {
                own.followed.stops.remove(&asked);
                own.followed.is_due = true;
                effects.look_again(CloudEffect::FollowTasks);
                // One that is not on record any more has ended meanwhile.
                stored.err().filter(|error| *error != CloudError::UnknownJob).map(HostError::Cloud)
            })
        };
        let store = Job::on(LaneName::Host, store).asked_in(window);
        self.submit(store.if_lost(move |own, _, _| {
            own.followed.stops.remove(&lost);
        }))?;
        self.cloud.followed.stops.insert(job);
        Ok(())
    }

    /// Has the jobs end whose automation runs nobody wants any more. One that has heard that already is left alone.
    pub(super) fn end_jobs_of_runs(&mut self) {
        let unwanted = self.automations().unwanted_cloud_jobs();
        let runs = self.cloud.host.read().zip(self.cloud_account()).filter(|_| !unwanted.is_empty());
        let runs = runs.map(|(jobs, account)| jobs.pollable(&account)).unwrap_or_default();
        let wanted = runs.iter().filter(|run| !run.is_unwanted()).filter_map(PendingRun::job);
        for job in wanted.filter(|job| unwanted.contains(job)) {
            self.stop_job(None, job.clone()).ok();
        }
    }
}
