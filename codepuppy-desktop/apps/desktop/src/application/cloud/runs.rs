//! The tasks of the account while they run in the cloud, and the way of what they made to the folder each was
//! ordered for. One look and one fetch are on their way at a time. A task goes on without this application;
//! what it made is fetched then as soon as it runs again.

use std::path::Path;

use codepuppy_cloud::{Attempt, DueRun, JobPhase, MadeFile, Stopping};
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

/// How far a request to stop a task is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Stop {
    #[default]
    No,
    Asked,
    /// The cloud stops it.
    Accepted,
}

/// What this process knows of the tasks beyond the ledger.
#[derive(Default)]
pub(super) struct Followed {
    /// When the cloud was last asked how far they are.
    looked: Option<MonotonicInstant>,
    is_looking: bool,
    is_fetching: bool,
    made: BTreeMap<CloudJobId, Made>,
    stops: BTreeMap<CloudJobId, Stop>,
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

/// Asks how far `jobs` are. What the cloud does not know any more has ended.
fn look(desk: &CloudDesk, jobs: &[CloudJobId]) -> Vec<JobStatus> {
    let ask = |job: &CloudJobId| match desk.run(|runs, planner, ctx| runs.query(job, planner, ctx)) {
        Ok(status) => Some(status),
        Err(CloudError::Refused(CloudFailure::NotFound)) => {
            desk.run(|runs, _, ctx| runs.lost(job, ctx)).ok();
            None
        }
        Err(_) => None,
    };
    jobs.iter().filter_map(ask).collect()
}

impl CloudScope {
    pub(super) fn made(&self, job: &CloudJobId) -> Option<&Made> {
        self.followed.made.get(job)
    }

    pub(super) fn stop_of(&self, job: &CloudJobId) -> Stop {
        self.followed.stops.get(job).copied().unwrap_or_default()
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
        let running: Vec<_> = jobs.pollable(&account).into_iter().filter(|run| run.order.is_some()).collect();
        let known: BTreeSet<_> = jobs.activity(&account).into_iter().filter_map(|run| run.job).collect();
        let followed = &mut self.cloud.followed;
        followed.stops.retain(|job, _| known.contains(job));
        followed.made.retain(|job, _| known.contains(job));
        let Some(youngest) = running.iter().map(|run| run.created_at.epoch_millis()).max() else { return false };
        let is_young = clock.now_utc().epoch_millis().saturating_sub(youngest) < YOUNG_MILLIS;
        // All of them together ask as often as one alone.
        let pause = if is_young { LOOK_SOON } else { LOOK_LATER } * running.len() as u64;
        let is_early = |at: MonotonicInstant| clock.monotonic().saturating_elapsed_since(at) < pause;
        if followed.is_looking || followed.looked.is_some_and(is_early) {
            return false;
        }
        let Ok(desk) = self.cloud_desk() else { return false };
        let running: Vec<CloudJobId> = running.iter().filter_map(codepuppy_cloud::PendingRun::job).cloned().collect();
        let job = cloud_job(
            None,
            desk,
            move |desk| (look(desk, &running), desk.clock.monotonic()),
            |own: &mut Own<'_, CloudScope>, effects, (heard, at): (Vec<JobStatus>, _)| {
                (own.followed.looked, own.followed.is_looking) = (Some(at), false);
                let ended: Vec<_> = heard.into_iter().filter(|status| status.phase.is_terminal()).collect();
                if !ended.is_empty() {
                    effects.look_again(AutomationEffect::JobsHeard(ended));
                    effects.look_again(CloudEffect::FollowTasks);
                }
                None
            },
        );
        let is_asked = self.submit(job.lost_untold().if_lost(|own, _, _| own.followed.is_looking = false)).is_ok();
        self.cloud.followed.is_looking |= is_asked;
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

    /// Asks the cloud to stop `job`. `heard` learns what became of that, where the account is still there.
    pub(super) fn stop_job(
        &mut self,
        window: Option<WindowId>,
        job: CloudJobId,
        heard: impl FnOnce(&mut Own<'_, CloudScope>, &mut Effects, Stopping) + Send + 'static,
    ) -> Result<(), HostError> {
        if self.cloud.stop_of(&job) != Stop::No {
            return Ok(());
        }
        let desk = self.cloud_desk()?;
        let (asked, told, lost) = (job.clone(), job.clone(), job.clone());
        let work = move |desk: &CloudDesk| {
            let outcome = desk.run(|jobs, planner, ctx| jobs.stop(&asked, planner, ctx));
            outcome.as_ref().map_or(Stopping::Unknown, Stopping::of)
        };
        let work = cloud_job(window, desk, work, move |own: &mut Own<'_, CloudScope>, effects, came| {
            let stop = if came == Stopping::Accepted { Stop::Accepted } else { Stop::No };
            own.followed.stops.insert(told, stop);
            effects.look_again(CloudEffect::FollowTasks);
            heard(own, effects, came);
            None
        });
        let work = work.if_lost(move |own, _, _| {
            own.followed.stops.remove(&lost);
        });
        self.submit(work)?;
        self.cloud.followed.stops.insert(job, Stop::Asked);
        Ok(())
    }
}
