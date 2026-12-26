//! The tasks of the account while they run in the cloud, and the way of what they made to the folder each was
//! ordered for. One look and one fetch are on their way at a time. A task goes on without this application;
//! what it made is fetched then as soon as it runs again.

use std::path::Path;

use codepuppy_cloud::delivery::{DeliveryOrder, LocalIoFailure, deliver_answer, deliver_run_files};
use codepuppy_cloud::{Attempt, DueRun, JobPhase, MadeFile, PendingRun, Stopping};
use codepuppy_extensions::encoding::format_iso_utc;
use codepuppy_platform::network::cloud::runs::{CommitAbort, RunFolder, disk_failure};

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

/// Saves the files `listed` in `folder`. One that is there already (or modified by the user after delivery)
/// is neither fetched again nor overwritten.
pub(in crate::application) fn save_listed(
    desk: &CloudDesk,
    folder: Option<&mut RunFolder>,
    listed: &[MadeFile],
) -> SavedFiles {
    let Some(folder) = folder else {
        return SavedFiles { missing: listed.len() as u32, ..SavedFiles::default() };
    };
    folder.set_store(Arc::clone(&desk.file_store));
    let order = DeliveryOrder::Account { origin_epoch: desk.line.epoch, account: &desk.live };
    let done = deliver_run_files(&order, folder, None, listed, &|artifact| desk.file(artifact));
    SavedFiles {
        paths: done.paths,
        missing: done.missing,
        awaits: matches!(done.attempt, Attempt::Unanswered | Attempt::LocalFailed(_) | Attempt::Frozen),
    }
}

/// Saves what a run `says` in `folder`, under the same account check as the files. `None` when it
/// cannot be saved there or the account changed.
pub(in crate::application) fn save_answer(
    desk: &CloudDesk,
    folder: Option<&mut RunFolder>,
    says: Option<&str>,
) -> Option<String> {
    let folder = folder?;
    folder.set_store(Arc::clone(&desk.file_store));
    let order = DeliveryOrder::Account { origin_epoch: desk.line.epoch, account: &desk.live };
    deliver_answer(&order, folder, says)
}

fn local_attempt(error: &OutputRefusal, is_write: bool) -> Attempt {
    match disk_failure(error) {
        Some(disk) if is_write => Attempt::LocalFailed(LocalIoFailure::Write(disk)),
        Some(disk) => Attempt::LocalFailed(LocalIoFailure::Read(disk)),
        None => Attempt::Failed,
    }
}

/// Fetches what the task `due` made and saves it with what the cloud says of its end.
fn fetch(desk: &CloudDesk, due: &DueRun) -> (Attempt, Option<Made>) {
    let order = DeliveryOrder::Tracked {
        jobs: &desk.jobs,
        job: &due.job,
        origin_epoch: desk.line.epoch,
        account: &desk.live,
        storage: desk.storage.as_ref(),
    };
    if let Err(error) = order.authorize() {
        return (Attempt::of_error(&error), None);
    }
    let now = format_iso_utc(desk.clock.now_utc());
    let mut folder = match ProjectFolder::open(Path::new(due.order.folder.as_str()))
        .and_then(|folder| RunFolder::open(folder, due.job.as_str(), now))
    {
        Ok(folder) => folder.with_store(Arc::clone(&desk.file_store)),
        Err(error) => return (local_attempt(&error, false), None),
    };
    if let Some(session) = &due.order.session {
        folder.ordered_by(session.as_str());
    }
    let about =
        CloudToolCall { job: Some(due.job.clone()), ..CloudToolCall::new(FirstPartyCloudTool::Status, Vec::new()) };
    let said = match desk.send(&about) {
        Ok(DispatchOutcome::Answered { body, .. }) => body,
        Ok(DispatchOutcome::DiscardedStaleEpoch { .. }) => return (Attempt::Frozen, None),
        Ok(DispatchOutcome::Refused { failure, .. }) => return (Attempt::of_refusal(&failure), None),
        Err(error) => return (Attempt::of_error(&error), None),
        _ => return (Attempt::Unanswered, None),
    };
    let (Ok(status), Ok(document)) = (JobStatus::decode(&said), serde_json::from_slice(&said)) else {
        return (Attempt::Failed, None);
    };
    if let Err(error) = order.authorize() {
        return (Attempt::of_error(&error), None);
    }
    match folder.write_authorized("status.json", &document, &|| order.authorize().is_ok()) {
        Ok(()) => {}
        Err(CommitAbort::Frozen) => return (Attempt::Frozen, None),
        Err(CommitAbort::Refused(error)) => return (local_attempt(&error, true), None),
    }
    let mut made = Made { folder: due.order.folder.clone(), files: Vec::new(), answer: None };
    if due.phase != JobPhase::Completed {
        return (Attempt::Saved, Some(made));
    }
    let listed = match desk.run(|jobs, planner, ctx| jobs.made(&due.job, planner, ctx)) {
        Ok(listed) => listed,
        Err(error) => return (Attempt::of_error(&error), None),
    };
    let done =
        deliver_run_files(&order, &mut folder, status.document().as_deref(), &listed, &|artifact| desk.file(artifact));
    if matches!(done.attempt, Attempt::Unanswered | Attempt::LocalFailed(_) | Attempt::Frozen) {
        return (done.attempt, None);
    }
    (made.files, made.answer) = (done.paths, status.answer());
    (done.attempt, Some(made))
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
            && self.may_begin().is_ok();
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
        )
        .for_its_account()
        .within(&[Scope::Account]);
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
        let origin_epoch = desk.line.epoch;
        let (jobs, storage) = (jobs.clone(), Arc::clone(&self.cloud.host.storage));
        let job = cloud_job(
            None,
            desk,
            move |desk| {
                let (attempt, made) = fetch(desk, &due);
                let settled = jobs.attempted(
                    &due.job,
                    origin_epoch,
                    attempt,
                    desk.clock.monotonic(),
                    &desk.live,
                    storage.as_ref(),
                );
                (due.job, settled.ok().and(made))
            },
            |own: &mut Own<'_, CloudScope>, effects, (job, made): (CloudJobId, Option<Made>)| {
                own.followed.is_fetching = false;
                own.followed.made.extend(made.map(|made| (job, made)));
                effects.look_again(CloudEffect::FollowTasks);
                None
            },
        )
        .for_its_account()
        .within(&[Scope::Account]);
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::collections::HashMap;
    use std::path::PathBuf;

    use codepuppy_account::{AccountService, EnvironmentTier, EnvironmentsV1};
    use codepuppy_cloud::{CloudAnswer, CloudJobService, CloudRequestPlanner, UploadConsentLedger};
    use codepuppy_contracts::entities::{AccountEpoch, AccountId, CanonicalDirectory, CloudJobId};
    use codepuppy_contracts::layout::{BuildChannel, CloudStateFile, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_contracts::ports::{ManualClock, SequentialIdMint};
    use codepuppy_contracts::primitives::{MutationFailure, UtcTimestamp};
    use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};
    use codepuppy_workspace::{ClearLevel, ClearSubsystem, DataClearCoordinator};
    use serde_json::json;

    use super::*;
    use crate::PlatformWriteHardening;
    use crate::application::cloud::tests::grant;
    use crate::application::cloud::{AccountLine, CloudDesk, LiveEpoch};

    struct MemCloudStorage(Mutex<HashMap<CloudStateFile, Vec<u8>>>);

    impl codepuppy_cloud::CloudStoragePorts for MemCloudStorage {
        fn read(&self, file: CloudStateFile) -> Result<RawReadOutcome, StorageFailure> {
            Ok(self.0.lock().unwrap().get(&file).cloned().map_or(RawReadOutcome::Missing, RawReadOutcome::Bytes))
        }

        fn write(&self, file: CloudStateFile, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
            self.0.lock().unwrap().insert(file, bytes.to_vec());
            Ok(())
        }
    }

    struct StaticTransport;

    impl CloudTransportPort for StaticTransport {
        fn send(
            &self,
            _: &codepuppy_cloud::DirectCloudHttpRequest,
        ) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
            Ok(CloudAnswer::Accepted { job: CloudJobId::new("job_1").unwrap() })
        }

        fn reconcile_by_request_id(&self, _: AccountEpoch, _: &RequestId) -> codepuppy_cloud::ReconcileFinding {
            codepuppy_cloud::ReconcileFinding::NotReceived
        }
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let id = crate::HostEnvironment::system(|_| None).ids.mint_request_id().unwrap();
            let path = std::env::temp_dir().join(format!("cp-cloud-runs-{name}-{}", id.as_str()));
            codepuppy_storage::write_durable(
                &path.join("README.md"),
                b"project",
                Confidentiality::Ordinary,
                &PlatformWriteHardening,
            )
            .unwrap();
            Self(codepuppy_platform::directory_identity(&path).unwrap().canonical)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(self.0.clone()).unwrap() };
            let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
            let now = ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_765_000_000_000)).monotonic();
            let mut clear = DataClearCoordinator::default();
            let generation = clear.begin(ClearLevel::Data, now, 5_000).unwrap();
            for subsystem in ClearSubsystem::ALL {
                clear.report_drained(generation, subsystem, now).unwrap();
            }
            composition.wiper.wipe(&clear.authorize_wipe(generation).unwrap()).ok();
        }
    }

    struct ForgetsAccount;

    impl codepuppy_account::Ports for ForgetsAccount {
        fn store(&self, _: codepuppy_account::CredentialRecord<'_>) -> codepuppy_account::Persisted {
            Ok(())
        }

        fn clear(&self, _: codepuppy_account::CredentialSlot) -> codepuppy_account::Persisted {
            Ok(())
        }

        fn note_sign_in_over(&self, _: AccountEpoch) -> codepuppy_account::Persisted {
            Ok(())
        }

        fn store_discovery(&self, _: &codepuppy_account::DiscoveredEndpoints) -> codepuppy_account::Persisted {
            Ok(())
        }
    }

    #[test]
    fn follow_cloud_tasks_asks_may_begin_and_stops_when_ending() {
        let dir = TempDir::new("may-begin");
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(dir.0.clone()).unwrap() };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let host = crate::desktop_host(&composition, None).unwrap();
        let now = UtcTimestamp::from_epoch_millis(1_765_000_000_000);
        {
            let mut core = host.core.borrow_mut();
            let account = Arc::clone(core.account.service().expect("composed host has account service"));
            let epoch = account.current_epoch();
            account.complete_sign_in(epoch, grant(now)).unwrap();
            core.credentials_used(None);
            let storage = Arc::new(MemCloudStorage(Mutex::default()));
            let service = CloudJobService::default();
            let clock = ManualClock::starting_at(now);
            let ids = SequentialIdMint::default();
            let live = LiveEpoch::Account(Arc::clone(&account));
            let ctx = CloudContext {
                transport: &StaticTransport,
                storage: storage.as_ref(),
                ids: &ids,
                clock: &clock,
                account: &live,
            };
            let limits = codepuppy_cloud::CheckedLimits::locked().unwrap();
            let consents = UploadConsentLedger::new();
            let planner = CloudRequestPlanner::new(&limits, &consents);
            let order = codepuppy_cloud::TaskOrder {
                kind: Some(String::from("research")),
                folder: CanonicalDirectory::new(dir.0.to_str().unwrap()).unwrap(),
                session: None,
            };
            let call = CloudToolCall {
                order: Some(order),
                ..CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"research"}"#.to_vec())
            };
            service.dispatch(&call, &planner, &ctx).unwrap();
            let status = serde_json::to_vec(&json!({
                "schema_version": 1, "job_id": "job_1", "status": "completed",
                "result": { "finalAnswer": "ok" }, "error": null
            }))
            .unwrap();
            service.record_status(&status, &ctx).unwrap();

            core.cloud.set_storage(storage);
            Arc::get_mut(&mut core.cloud.host).unwrap().transport = Some(Arc::new(StaticTransport));
            core.cloud.host.restored((Ok(service), None));
            core.start.account_restored();
            core.kernel.is_ending = true;
            assert_eq!(core.may_begin(), Err(crate::application::begin::NotNow::Ending));
            assert!(
                !core.follow_cloud_tasks(),
                "follow_cloud_tasks must consult may_begin() and refuse to start while ending"
            );
            core.kernel.is_ending = false;
            assert!(core.follow_cloud_tasks(), "follow_cloud_tasks must run once may_begin() is Ok");
        }
    }

    #[test]
    fn stale_account_cannot_write_answer_or_settle_delivery() {
        let dir = TempDir::new("stale-settle");
        let now = UtcTimestamp::from_epoch_millis(1_765_000_000_000);
        let clock = Arc::new(ManualClock::starting_at(now));
        let ids = Arc::new(SequentialIdMint::default());
        let storage = Arc::new(MemCloudStorage(Mutex::default()));
        let account = Arc::new(AccountService::new(
            Box::new(ForgetsAccount),
            Box::new(ManualClock::starting_at(now)),
            EnvironmentsV1::locked().unwrap(),
            EnvironmentTier::Dev,
            AccountEpoch::new(1),
        ));
        account.complete_sign_in(AccountEpoch::new(1), grant(now)).unwrap();
        let origin_epoch = account.current_epoch();
        let service = CloudJobService::default();
        let live = LiveEpoch::Account(Arc::clone(&account));
        let ctx = CloudContext {
            transport: &StaticTransport,
            storage: storage.as_ref(),
            ids: ids.as_ref(),
            clock: clock.as_ref(),
            account: &live,
        };
        let limits = codepuppy_cloud::CheckedLimits::locked().unwrap();
        let consents = UploadConsentLedger::new();
        let planner = CloudRequestPlanner::new(&limits, &consents);
        let order = codepuppy_cloud::TaskOrder {
            kind: Some(String::from("research")),
            folder: CanonicalDirectory::new(dir.0.to_str().unwrap()).unwrap(),
            session: None,
        };
        let call = CloudToolCall {
            order: Some(order),
            ..CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"research"}"#.to_vec())
        };
        service.dispatch(&call, &planner, &ctx).unwrap();
        let status = serde_json::to_vec(&json!({
            "schema_version": 1, "job_id": "job_1", "status": "completed",
            "result": { "finalAnswer": "secret of account A" }, "error": null
        }))
        .unwrap();
        service.record_status(&status, &ctx).unwrap();
        let due = service.due(&AccountId::new("acct_a").unwrap(), clock.monotonic()).remove(0);

        let desk = CloudDesk {
            jobs: service.clone(),
            line: AccountLine {
                transport: Arc::new(StaticTransport),
                account: Some((Arc::clone(&account), Arc::new(codepuppy_account::UnavailableAccountGateway))),
                epoch: origin_epoch,
                last_generation: std::sync::atomic::AtomicU64::new(0),
                cancel: codepuppy_cloud::CancelSignal::default(),
            },
            storage: Arc::clone(&storage) as Arc<dyn codepuppy_cloud::CloudStoragePorts>,
            file_store: crate::composition::test_system_disk(dir.0.join("file-commits.json")).store,
            limits,
            consents,
            ids,
            clock: Arc::clone(&clock) as Arc<dyn ClockPort>,
            account: Some(AccountId::new("acct_a").unwrap()),
            live: LiveEpoch::Account(Arc::clone(&account)),
            credentials: None,
        };

        // Account A signs out right before delivery touches disk or settles.
        let _ = account.sign_out();
        let (attempt, made) = fetch(&desk, &due);
        assert_eq!(attempt, Attempt::Frozen, "stale account delivery must freeze");
        assert!(made.is_none(), "stale account delivery must return no Made");
        assert!(
            !dir.0.join(".codepuppy").exists(),
            "stale account delivery must not create .codepuppy or write any file on disk"
        );
        // Even if attempted is called with Attempt::Saved after sign-out, domain freezes with StaleEpoch.
        assert_eq!(
            service.attempted(&due.job, origin_epoch, Attempt::Saved, clock.monotonic(), &desk.live, storage.as_ref()),
            Err(CloudError::StaleEpoch)
        );
        assert_eq!(
            service.due(&AccountId::new("acct_a").unwrap(), clock.monotonic()).len(),
            1,
            "due job of account A must stay immediately due without backoff penalty after sign-out"
        );
    }

    #[test]
    fn stale_account_save_answer_must_not_write_to_disk() {
        let dir = TempDir::new("stale-answer");
        let now = UtcTimestamp::from_epoch_millis(1_765_000_000_000);
        let clock = Arc::new(ManualClock::starting_at(now));
        let ids = Arc::new(SequentialIdMint::default());
        let storage = Arc::new(MemCloudStorage(Mutex::default()));
        let account = Arc::new(AccountService::new(
            Box::new(ForgetsAccount),
            Box::new(ManualClock::starting_at(now)),
            EnvironmentsV1::locked().unwrap(),
            EnvironmentTier::Dev,
            AccountEpoch::new(1),
        ));
        account.complete_sign_in(AccountEpoch::new(1), grant(now)).unwrap();
        let origin_epoch = account.current_epoch();
        let desk = CloudDesk {
            jobs: CloudJobService::default(),
            line: AccountLine {
                transport: Arc::new(StaticTransport),
                account: Some((Arc::clone(&account), Arc::new(codepuppy_account::UnavailableAccountGateway))),
                epoch: origin_epoch,
                last_generation: std::sync::atomic::AtomicU64::new(0),
                cancel: codepuppy_cloud::CancelSignal::default(),
            },
            storage: storage as Arc<dyn codepuppy_cloud::CloudStoragePorts>,
            file_store: crate::composition::test_system_disk(dir.0.join("file-commits.json")).store,
            limits: codepuppy_cloud::CheckedLimits::locked().unwrap(),
            consents: UploadConsentLedger::new(),
            ids,
            clock: clock as Arc<dyn ClockPort>,
            account: Some(AccountId::new("acct_a").unwrap()),
            live: LiveEpoch::Account(Arc::clone(&account)),
            credentials: None,
        };
        let project = ProjectFolder::open(&dir.0).unwrap();
        let mut folder = RunFolder::open(project, "job_auto_1", format_iso_utc(now)).unwrap();

        let _ = account.sign_out();
        let saved = save_answer(&desk, Some(&mut folder), Some("secret of account A"));
        assert!(saved.is_none(), "save_answer must check account and refuse after sign-out");
        assert!(
            !dir.0.join(".codepuppy").exists(),
            "save_answer must not create .codepuppy or write answer.md after account left"
        );
    }

    #[test]
    fn account_switch_after_download_right_before_publish_freezes_before_file_is_visible() {
        let dir = TempDir::new("switch-before-publish");
        let now = UtcTimestamp::from_epoch_millis(1_765_000_000_000);
        let clock = Arc::new(ManualClock::starting_at(now));
        let ids = Arc::new(SequentialIdMint::default());
        let storage = Arc::new(MemCloudStorage(Mutex::default()));
        let account = Arc::new(AccountService::new(
            Box::new(ForgetsAccount),
            Box::new(ManualClock::starting_at(now)),
            EnvironmentsV1::locked().unwrap(),
            EnvironmentTier::Dev,
            AccountEpoch::new(1),
        ));
        account.complete_sign_in(AccountEpoch::new(1), grant(now)).unwrap();
        let origin_epoch = account.current_epoch();
        let service = CloudJobService::default();
        let live = LiveEpoch::Account(Arc::clone(&account));
        let ctx = CloudContext {
            transport: &StaticTransport,
            storage: storage.as_ref(),
            ids: ids.as_ref(),
            clock: clock.as_ref(),
            account: &live,
        };
        let limits = codepuppy_cloud::CheckedLimits::locked().unwrap();
        let consents = UploadConsentLedger::new();
        let planner = CloudRequestPlanner::new(&limits, &consents);
        let order = codepuppy_cloud::TaskOrder {
            kind: Some(String::from("research")),
            folder: CanonicalDirectory::new(dir.0.to_str().unwrap()).unwrap(),
            session: None,
        };
        let call = CloudToolCall {
            order: Some(order),
            ..CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"research"}"#.to_vec())
        };
        service.dispatch(&call, &planner, &ctx).unwrap();
        let status = serde_json::to_vec(&json!({
            "schema_version": 1, "job_id": "job_1", "status": "completed",
            "result": { "finalAnswer": "secret answer" }, "error": null
        }))
        .unwrap();
        service.record_status(&status, &ctx).unwrap();

        // Real WorkspaceFileStore wrapped only to simulate an account sign-out during slow disk staging
        // (after `deliver_file`'s pre-place authorize check, right before the file becomes visible)
        // AND on the second run right before `artifacts.json` is written.
        struct SignOutOnCommit {
            inner: Arc<dyn codepuppy_workspace::FileReplacePort>,
            account: Arc<AccountService>,
            trigger_on_place: &'static str,
        }
        impl codepuppy_workspace::FileReplacePort for SignOutOnCommit {
            fn replace(
                &self,
                root: &CanonicalDirectory,
                place: &str,
                expected: Option<&[u8]>,
                bytes: &[u8],
            ) -> Result<(), MutationFailure<codepuppy_workspace::FileFailure>> {
                self.inner.replace(root, place, expected, bytes)
            }
            fn commit_file(
                &self,
                request: &mut codepuppy_workspace::FileCommitRequest<'_>,
                files: &dyn codepuppy_workspace::FolderFilesPort,
            ) -> codepuppy_workspace::CommitOutcome {
                let trigger = request.place.ends_with(self.trigger_on_place);
                if trigger
                    && let codepuppy_workspace::CommitSource::WriteToPath(writer) = &mut request.source
                {
                    let account = Arc::clone(&self.account);
                    let mut wrapped = |staged: &Path| {
                        let _ = account.sign_out();
                        writer(staged)
                    };
                    let mut sub = codepuppy_workspace::FileCommitRequest {
                        root: request.root,
                        place: request.place,
                        kind: request.kind,
                        expected: request.expected.clone(),
                        source: codepuppy_workspace::CommitSource::WriteToPath(&mut wrapped),
                    };
                    return self.inner.commit_file(&mut sub, files);
                }
                self.inner.commit_file(request, files)
            }
        }

        let real_store = crate::composition::test_system_disk(dir.0.join("file-commits.json")).store;

        // 1. Account switches during staged disk write right before `answer.md` becomes visible:
        //    frozen before `answer.md` is published on disk.
        let project = ProjectFolder::open(&dir.0).unwrap();
        let mut folder = RunFolder::open(project.clone(), "job_1", format_iso_utc(now))
            .unwrap()
            .with_store(Arc::new(SignOutOnCommit {
                inner: Arc::clone(&real_store),
                account: Arc::clone(&account),
                trigger_on_place: "artifacts/answer.md",
            }));
        let delivery_order = DeliveryOrder::Tracked {
            jobs: &service,
            job: &CloudJobId::new("job_1").unwrap(),
            origin_epoch,
            account: &live,
            storage: storage.as_ref(),
        };
        let done = deliver_run_files(&delivery_order, &mut folder, Some("secret answer"), &[], &|_| Ok(Vec::new()));
        assert_eq!(done.attempt, Attempt::Frozen);
        assert!(
            !dir.0.join(".codepuppy/runs/job_1/artifacts/answer.md").exists(),
            "file must never become visible on disk if account changed right before publish"
        );

        // 2. Originating account signs back in, and switches right after `answer.md` lands and right
        //    before `artifacts.json` becomes visible: frozen before `artifacts.json` is published.
        let next_epoch = account.current_epoch();
        account.complete_sign_in(next_epoch, grant(now)).unwrap();
        let epoch_two = account.current_epoch();
        let mut folder_two = RunFolder::open(project.clone(), "job_1", format_iso_utc(now))
            .unwrap()
            .with_store(Arc::new(SignOutOnCommit {
                inner: Arc::clone(&real_store),
                account: Arc::clone(&account),
                trigger_on_place: "artifacts.json",
            }));
        let order_two = DeliveryOrder::Tracked {
            jobs: &service,
            job: &CloudJobId::new("job_1").unwrap(),
            origin_epoch: epoch_two,
            account: &live,
            storage: storage.as_ref(),
        };
        let done_two =
            deliver_run_files(&order_two, &mut folder_two, Some("secret answer"), &[], &|_| Ok(Vec::new()));
        assert_eq!(done_two.attempt, Attempt::Frozen);
        assert!(
            !dir.0.join(".codepuppy/runs/job_1/artifacts.json").exists(),
            "artifacts.json must never be written if account changed right before manifest write"
        );

        // 3. Originating account signs back in cleanly: planned `answer.md` is adopted once with no duplicate.
        let resume_epoch = account.current_epoch();
        account.complete_sign_in(resume_epoch, grant(now)).unwrap();
        let epoch_three = account.current_epoch();
        let mut folder_three =
            RunFolder::open(project, "job_1", format_iso_utc(now)).unwrap().with_store(real_store);
        let order_three = DeliveryOrder::Tracked {
            jobs: &service,
            job: &CloudJobId::new("job_1").unwrap(),
            origin_epoch: epoch_three,
            account: &live,
            storage: storage.as_ref(),
        };
        let done_three =
            deliver_run_files(&order_three, &mut folder_three, Some("secret answer"), &[], &|_| Ok(Vec::new()));
        assert_eq!(done_three.attempt, Attempt::Saved);
        assert!(dir.0.join(".codepuppy/runs/job_1/artifacts.json").exists());
    }
}
