//! The tasks of the account while they run in the cloud, and the way of what they made to the folder each was
//! ordered for. When they are looked after and what a look means says [`codepuppy_cloud::follow`]; here the work goes
//! to the cloud lane, and what it heard to those who wait for it.

use std::path::Path;

use codepuppy_cloud::delivery::{DeliveryOrder, RunDelivery, deliver_answer, deliver_run_files};
use codepuppy_cloud::{Attempt, DueRun, Errand, Heard, MadeFile, TakingEngine};
use codepuppy_extensions::encoding::format_iso_utc;
use codepuppy_platform::network::cloud::runs::RunFolder;

use super::*;
use crate::runtime::lock_at_once;

/// The files of a run that were saved, and what became of the others.
#[derive(Default)]
pub(in crate::application) struct SavedFiles {
    /// Their paths in the project.
    pub(in crate::application) paths: Vec<String>,
    /// How many are no longer to be had from the cloud.
    pub(in crate::application) missing: u32,
    /// Some files are still waited for (from the cloud or because the local folder could not be written).
    pub(in crate::application) awaits: bool,
    /// Whether waiting is caused by a local filesystem failure or missing directory.
    pub(in crate::application) local_blocked: bool,
}

impl From<RunDelivery> for SavedFiles {
    fn from(done: RunDelivery) -> Self {
        let (awaits, local_blocked) = (done.awaits(), done.is_local_blocked());
        Self { paths: done.paths, missing: done.missing, awaits, local_blocked }
    }
}

fn account_folder<'a>(desk: &'a CloudDesk, folder: &'a mut RunFolder) -> (DeliveryOrder<'a>, &'a mut RunFolder) {
    folder.set_store(Arc::clone(&desk.file_store));
    (DeliveryOrder::Account { origin_epoch: desk.line.epoch, account: &desk.live }, folder)
}

/// Saves the files `listed` in `folder`. One that is there already (or modified by the user after delivery)
/// is neither fetched again nor overwritten.
pub(in crate::application) fn save_listed(
    desk: &CloudDesk,
    folder: Option<&mut RunFolder>,
    listed: &[MadeFile],
) -> SavedFiles {
    if listed.is_empty() {
        return SavedFiles::default();
    }
    let Some(folder) = folder else {
        return SavedFiles { awaits: true, local_blocked: true, ..SavedFiles::default() };
    };
    let (order, folder) = account_folder(desk, folder);
    deliver_run_files(&order, folder, None, listed, &|artifact| desk.file(artifact)).into()
}

/// Saves what a run `says` in `folder`, under the same account check as the files. `None` when it
/// cannot be saved there or the account changed.
pub(in crate::application) fn save_answer(
    desk: &CloudDesk,
    folder: Option<&mut RunFolder>,
    says: Option<&str>,
) -> Option<String> {
    let (order, folder) = account_folder(desk, folder?);
    deliver_answer(&order, folder, says)
}

/// Fetches what the task `due` made into its folder ([`CloudJobService::deliver_due`]).
fn fetch(desk: &CloudDesk, due: &DueRun) -> Attempt {
    let open = || {
        let (dir, now) = (Path::new(due.order.folder.as_str()), format_iso_utc(desk.clock.now_utc()));
        let mut folder = RunFolder::open_for_delivery(dir, due.job.as_str(), now, Arc::clone(&desk.file_store))?;
        due.order.session.iter().for_each(|session| folder.ordered_by(session.as_str()));
        Ok(folder)
    };
    desk.run(|jobs, planner, ctx| Ok(jobs.deliver_due(due, desk.line.epoch, open, planner, ctx)))
        .unwrap_or_else(|error| Attempt::of_error(&error))
}

impl HostCore {
    /// Has everything done for the tasks of the account that is due: a paid image fetched, the platform asked about
    /// the kinds of work that are shown, the files of an ended task fetched, and the cloud asked how far the others
    /// are. Returns whether anything began.
    pub(in crate::application) fn follow_cloud_tasks(&mut self) -> bool {
        if !self.start.account_known()
            || (self.account.service().is_some() && self.account.signed_in().is_none())
            || self.may_begin().is_err()
        {
            return false;
        }
        let Some(jobs) = self.cloud.host.read() else { return false };
        let account = self.cloud_account();
        self.fetch_image(&jobs, account.as_ref())
            | self.ask_admissions()
            | self.fetch_files(&jobs, account.as_ref())
            | self.look_at_tasks(&jobs, account.as_ref())
            | self.give_back(&jobs, account.as_ref())
    }

    /// Has the engine that runs given the tasks that are back ([`CloudJobService::back_due`]).
    fn give_back(&mut self, jobs: &CloudJobService, account: Option<&AccountId>) -> bool {
        let running = self.server.live().map(|live| live.generation);
        let live = running.zip(self.server.engine()).and_then(|(generation, engine)| engine.live_of(generation));
        let Some((generation, live)) = running.zip(live) else { return false };
        let now = self.cloud.host.clock.monotonic();
        let due = {
            let engine = TakingEngine {
                generation,
                openings: &|folder| live.openings(folder),
                is_unattended: &|session| live.is_told_unattended(session),
            };
            // Not their copy for the pages: a run that just began is not in that yet, and would be taken for one that is
            // over.
            let automations = lock_at_once(self.automation.shared());
            let goes_on = |run: &AutomationRunId| automations.as_ref()?.goes_on(run);
            account.and_then(|account| self.cloud.follower.back_due(jobs, account, &engine, &goes_on, now))
        };
        let Some(due) = due else { return false };
        let (jobs, storage) = (jobs.clone(), Arc::clone(&self.cloud.host.storage));
        let give = Job::on(LaneName::Engine, move || {
            jobs.give_back(&due, |back| live.gives_task(back), now, storage.as_ref());
            Box::new(|own: &mut Own<'_, CloudScope>, _, _: &mut Effects| {
                own.follower.ended(Errand::Back);
                None
            })
        });
        self.begin(Errand::Back, give)
    }

    /// Has the cloud lane do `work` for the tasks of the account, unless that one leaves. Returns whether it takes it.
    fn begin_errand<T: Send + 'static>(
        &mut self,
        errand: Errand,
        work: impl FnOnce(&CloudDesk) -> T + Send + 'static,
        settle: impl FnOnce(&mut Own<'_, CloudScope>, &mut Effects, T) + Send + 'static,
    ) -> bool {
        let Ok(desk) = self.cloud_desk() else { return false };
        let job = cloud_job(None, desk, work, move |own: &mut Own<'_, CloudScope>, effects, found| {
            own.follower.ended(errand);
            settle(own, effects, found);
            None
        });
        self.begin(errand, job)
    }

    /// Puts `job` on its way as that `errand` of the account, unless that one leaves. Returns whether its lane takes it.
    fn begin(&mut self, errand: Errand, job: Job<CloudScope>) -> bool {
        let job = job.within(&[Scope::Account]).lost_untold();
        let is_begun = self.submit(job.if_lost(move |own, _, _| own.follower.ended(errand))).is_ok();
        if is_begun {
            self.cloud.follower.begun(errand);
        }
        is_begun
    }

    fn look_at_tasks(&mut self, jobs: &CloudJobService, account: Option<&AccountId>) -> bool {
        let clock = Arc::clone(&self.cloud.host.clock);
        let Some(running) = account.and_then(|account| self.cloud.follower.look_due(jobs, account, clock.as_ref()))
        else {
            return false;
        };
        let look = move |desk: &CloudDesk| {
            let heard = desk.run(|jobs, planner, ctx| Ok(jobs.look(&running, planner, ctx))).unwrap_or_default();
            (heard, desk.clock.monotonic())
        };
        self.begin_errand(Errand::Look, look, |own, effects, (heard, at): (Heard, _)| {
            own.heard_of_stops(&heard.stops);
            if own.follower.looked(at, &heard) {
                effects.look_again(CloudEffect::FollowTasks);
            }
            if !heard.ended.is_empty() {
                effects.look_again(AutomationEffect::JobsHeard(heard.ended));
            }
        })
    }

    fn fetch_files(&mut self, jobs: &CloudJobService, account: Option<&AccountId>) -> bool {
        let now = self.cloud.host.clock.monotonic();
        let due = account.and_then(|account| self.cloud.follower.files_due(jobs, account, now));
        due.is_some_and(|due| {
            let fetch = move |desk: &CloudDesk| fetch(desk, &due);
            self.begin_errand(Errand::Files, fetch, |_, effects, _| effects.look_again(CloudEffect::FollowTasks))
        })
    }

    fn fetch_image(&mut self, jobs: &CloudJobService, account: Option<&AccountId>) -> bool {
        let now = self.cloud.host.clock.monotonic();
        let due = account.and_then(|account| self.cloud.follower.image_due(jobs, account, now));
        due.is_some_and(|due| {
            let fetch = move |desk: &CloudDesk| fetch_due_image(desk, &due);
            self.begin_errand(Errand::Image, fetch, |_, effects, ()| {
                effects.look_again(CloudEffect::FollowTasks);
                effects.look_again(ConversationEffect::LookForPictures);
            })
        })
    }

    /// `job` is to end. That counts from now on, whatever comes of it meanwhile. It is on record before the cloud is
    /// told, and that is told until it has answered.
    pub(in crate::application) fn stop_job(&mut self, job: CloudJobId) -> Result<(), HostError> {
        self.record_stop(job, false)
    }

    /// [`Self::stop_job`]; one that makes a transcript ends when nobody has its video attached any more.
    pub(super) fn record_stop(&mut self, job: CloudJobId, is_transcript: bool) -> Result<(), HostError> {
        let jobs = self.cloud.host.readable()?;
        let Some(account) = self.cloud_account() else { return Ok(()) };
        if self.cloud.follower.is_stop_asked(&job) {
            return Ok(());
        }
        let wished = match is_transcript {
            false => jobs.want_stop(&job, &account),
            true if self.cloud.host.held().transcripts.let_go(&job) => jobs.leave(&job, &account),
            // It was attached again since.
            true => return Ok(()),
        };
        wished.map_err(HostError::Cloud)?;
        let storage = Arc::clone(&self.cloud.host.storage);
        let (asked, lost) = (job.clone(), job.clone());
        let write = move || -> Settle<CloudScope> {
            // What cannot be written now counts all the same, and is written with the next change.
            jobs.flush(storage.as_ref()).ok();
            Box::new(move |own, _, effects| {
                own.follower.stop_recorded(&asked);
                effects.look_again(CloudEffect::FollowTasks);
                None
            })
        };
        // It is on record for that account whoever is signed in by then.
        let write = Job::on(LaneName::Host, write).within(&[]).lost_untold();
        // A lane that takes no more leaves it to the next look, which writes it before it tells the cloud.
        if self.submit(write.if_lost(move |own, _, _| own.follower.stop_lost(&lost))).is_ok() {
            self.cloud.follower.stop_asked(job);
        }
        Ok(())
    }

    /// Has the jobs end whose automation runs nobody wants any more. One that has heard that already is left alone.
    pub(super) fn end_jobs_of_runs(&mut self) {
        let given_up = self.automation.view().unwanted_cloud_jobs();
        let runs = self.cloud.host.read().zip(self.cloud_account()).filter(|_| !given_up.is_empty());
        for job in runs.map(|(jobs, account)| jobs.given_up(&account, &given_up)).unwrap_or_default() {
            self.stop_job(job).ok();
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

    /// The task `job_1` that somebody signed in ordered in the cloud, in the application of `core`.
    struct Task {
        jobs: CloudJobService,
        account: Arc<AccountService>,
        storage: Arc<MemCloudStorage>,
        clock: ManualClock,
    }

    impl Task {
        /// Ordered in the project `dir`, by the chat `session` where one did.
        fn ordered(core: &mut HostCore, dir: &TempDir, session: Option<SessionId>) -> Self {
            let now = UtcTimestamp::from_epoch_millis(1_765_000_000_000);
            let account = Arc::clone(core.account.service().expect("composed host has account service"));
            account.complete_sign_in(account.current_epoch(), grant(now)).unwrap();
            core.credentials_used(None);
            let (jobs, storage) = (CloudJobService::default(), Arc::new(MemCloudStorage(Mutex::default())));
            let task = Self { jobs, account, storage, clock: ManualClock::starting_at(now) };
            let order = codepuppy_cloud::TaskOrder {
                kind: Some(String::from("research")),
                folder: CanonicalDirectory::new(dir.0.to_str().unwrap()).unwrap(),
                session,
                run: None,
            };
            let call = CloudToolCall {
                order: Some(order),
                ..CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"research"}"#.to_vec())
            };
            let (limits, consents) = (codepuppy_cloud::CheckedLimits::locked().unwrap(), UploadConsentLedger::new());
            task.hears(|ctx| task.jobs.dispatch(&call, &CloudRequestPlanner::new(&limits, &consents), ctx).unwrap());

            core.cloud.set_storage(Arc::clone(&task.storage) as Arc<dyn codepuppy_cloud::CloudStoragePorts>);
            Arc::get_mut(&mut core.cloud.host).unwrap().transport = Some(Arc::new(StaticTransport));
            core.cloud.host.restored((Ok(task.jobs.clone()), None));
            core.start.account_restored();
            task
        }

        fn hears<T>(&self, of: impl FnOnce(&CloudContext<'_>) -> T) -> T {
            let live = LiveEpoch::Account(Arc::clone(&self.account));
            of(&CloudContext {
                transport: &StaticTransport,
                storage: self.storage.as_ref(),
                ids: &SequentialIdMint::default(),
                clock: &self.clock,
                account: &live,
            })
        }

        /// The cloud says that it is done.
        fn is_done(&self) {
            let status = json!({
                "schema_version": 1, "job_id": "job_1", "status": "completed",
                "result": { "finalAnswer": "ok" }, "error": null
            });
            self.hears(|ctx| self.jobs.record_status(status.to_string().as_bytes(), ctx)).unwrap();
        }
    }

    /// The user presses its stop while the disk is slow, and what it made is here before that wish is written. The chat
    /// does not go on with it, which would cost them another answer of the model.
    #[test]
    fn a_task_the_user_stops_does_not_come_back_to_its_chat_while_that_wish_waits_to_be_written() {
        let dir = TempDir::new("stop-waits");
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(dir.0.clone()).unwrap() };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        for is_stopped in [false, true] {
            let host = crate::desktop_host(&composition, None).unwrap();
            let mut core = host.core.borrow_mut();
            let task = Task::ordered(&mut core, &dir, Some(SessionId::new("ses_1").unwrap()));
            let (disk, is_slow) = std::sync::mpsc::channel::<()>();
            let slow = move || -> Settle<CloudScope> {
                is_slow.recv().ok();
                Box::new(|_, _, _| None)
            };
            core.submit(Job::on(LaneName::Host, slow)).unwrap();
            let job = CloudJobId::new("job_1").unwrap();
            if is_stopped {
                core.stop_job(job.clone()).unwrap();
            }
            task.is_done();
            let (epoch, now) = (task.account.current_epoch(), task.clock.monotonic());
            let saved = task.hears(|ctx| {
                task.jobs.attempted(&job, epoch, codepuppy_cloud::Attempt::Saved, now, ctx.account, ctx.storage)
            });
            assert_eq!(saved, Ok(()));
            let engine = TakingEngine {
                generation: codepuppy_contracts::entities::EngineGeneration::new(1),
                openings: &|_| 1,
                is_unattended: &|_| false,
            };
            let account = core.cloud_account().unwrap();
            let due = core.cloud.follower.back_due(&task.jobs, &account, &engine, &|_| None, now);
            assert_eq!(due.map_or(0, |due| due.go.len()), usize::from(!is_stopped));
            drop(disk);
        }
    }

    #[test]
    fn follow_cloud_tasks_asks_may_begin_and_stops_when_ending() {
        let dir = TempDir::new("may-begin");
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(dir.0.clone()).unwrap() };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let host = crate::desktop_host(&composition, None).unwrap();
        {
            let mut core = host.core.borrow_mut();
            let task = Task::ordered(&mut core, &dir, None);
            task.is_done();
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
            run: None,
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
        let attempt = fetch(&desk, &due);
        assert_eq!(attempt, Attempt::Frozen, "stale account delivery must freeze");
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
            run: None,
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
                if trigger && let codepuppy_workspace::CommitSource::WriteToPath(writer) = &mut request.source {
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
        let mut folder = RunFolder::open(project.clone(), "job_1", format_iso_utc(now)).unwrap().with_store(Arc::new(
            SignOutOnCommit {
                inner: Arc::clone(&real_store),
                account: Arc::clone(&account),
                trigger_on_place: "artifacts/answer.md",
            },
        ));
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
        let mut folder_two = RunFolder::open(project.clone(), "job_1", format_iso_utc(now)).unwrap().with_store(
            Arc::new(SignOutOnCommit {
                inner: Arc::clone(&real_store),
                account: Arc::clone(&account),
                trigger_on_place: "artifacts.json",
            }),
        );
        let order_two = DeliveryOrder::Tracked {
            jobs: &service,
            job: &CloudJobId::new("job_1").unwrap(),
            origin_epoch: epoch_two,
            account: &live,
            storage: storage.as_ref(),
        };
        let done_two = deliver_run_files(&order_two, &mut folder_two, Some("secret answer"), &[], &|_| Ok(Vec::new()));
        assert_eq!(done_two.attempt, Attempt::Frozen);
        assert!(
            !dir.0.join(".codepuppy/runs/job_1/artifacts.json").exists(),
            "artifacts.json must never be written if account changed right before manifest write"
        );

        // 3. Originating account signs back in cleanly: planned `answer.md` is adopted once with no duplicate.
        let resume_epoch = account.current_epoch();
        account.complete_sign_in(resume_epoch, grant(now)).unwrap();
        let epoch_three = account.current_epoch();
        let mut folder_three = RunFolder::open(project, "job_1", format_iso_utc(now)).unwrap().with_store(real_store);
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
