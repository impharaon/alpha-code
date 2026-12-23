//! Answers what a running engine asks its host: from the ledgers, the fences and the account the
//! host itself works with, on whichever thread asks.
//!
//! Nothing here waits for the host's own thread, which may be waiting for that very engine. What an
//! answer changed that a page shows is noted, and the host shows it at its next poll
//! ([`HostCore::show_answered`]).
//!
//! An engine is started by the host that answers it, so what is held of the parts an engine hangs on
//! is weak: a host that ended answers nothing any more.
//!
//! Some answers write to the data root, and one that waits for the cloud does so late. The host counts
//! what it answers ([`AnswerGate`]): a data clear takes no new question, removes nothing before the
//! last answer is given, and an answer of before it writes nothing after it.

use std::cell::Cell;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Weak};
use std::time::Instant;

use codepuppy_automation::{CloudJobState, LinkedCloudJob};
use codepuppy_cloud::CloudStoragePorts;
use codepuppy_contracts::layout::CloudStateFile;
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};
use codepuppy_engine::managed::write_tool_policy;
use codepuppy_engine::sidecar_wire::{
    CloudCallReply, CloudCallRequest, HubInstallReply, HubInstallRequest, PackageManagerControl, PackageManagerReply,
    ProjectConfigSections, SkillConsentReply, SkillConsentRequest, ToolPolicyWriteReply, ToolPolicyWriteRequest,
    UnfenceReply, UnfenceRequest, VideoUnderstandReply, VideoUnderstandRequest,
};
use codepuppy_engine::{HostReply, SidecarInbound};
use codepuppy_extensions::supervisor::{CrashReport, TripReason};
use codepuppy_permissions::unfence::{EngineSessions, UnfenceRefusal};

use super::approval_desk::{SidecarWrites, WriteFence};
use super::background::HostApply;
use super::cloud::{EngineCloudCall, JobNews};
use super::startup::ExtensionsRestore;
use super::*;
use crate::composition::PlatformWriteHardening;
use crate::composition::local::protected_for_user;

/// What the engine that asks was started with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AskingEngine {
    pub generation: EngineGeneration,
    pub account_epoch: AccountEpoch,
    /// The fence it writes under; `None` where this system gives it none.
    pub fence: Option<WriteFence>,
}

// ── answers and the data clear ───────────────────────────────────────────────────────────────

/// Counts the answers under way and knows which contents of the data root each was admitted to.
#[derive(Default)]
pub(super) struct AnswerGate {
    state: Mutex<GateState>,
    /// The last answer under way was given.
    drained: Condvar,
}

#[derive(Default)]
struct GateState {
    /// How often the data root was emptied.
    data_root_epoch: u64,
    /// The clears that take no question now.
    shut: usize,
    under_way: usize,
}

impl AnswerGate {
    fn state(&self) -> MutexGuard<'_, GateState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn admit(self: &Arc<Self>) -> Option<AdmittedAnswer> {
        let mut state = self.state();
        if state.shut > 0 {
            return None;
        }
        state.under_way += 1;
        Some(AdmittedAnswer { data_root_epoch: state.data_root_epoch, gate: Arc::clone(self) })
    }

    /// Takes no question until what this returns is dropped.
    pub(super) fn shut(self: &Arc<Self>) -> ShutAnswers {
        self.state().shut += 1;
        ShutAnswers(Arc::clone(self))
    }

    fn is_current(&self, data_root_epoch: u64) -> bool {
        self.state().data_root_epoch == data_root_epoch
    }
}

/// The leave to answer one question, given as it arrives and counted until it is dropped.
pub struct AdmittedAnswer {
    gate: Arc<AnswerGate>,
    data_root_epoch: u64,
}

impl AdmittedAnswer {
    /// Whether the data root still is the one the question was asked about.
    fn is_current(&self) -> bool {
        self.gate.is_current(self.data_root_epoch)
    }
}

impl Drop for AdmittedAnswer {
    fn drop(&mut self) {
        let mut state = self.gate.state();
        state.under_way -= 1;
        if state.under_way == 0 {
            self.gate.drained.notify_all();
        }
    }
}

/// Keeps every question of an engine out while a clear holds it.
pub(super) struct ShutAnswers(Arc<AnswerGate>);

impl ShutAnswers {
    /// Waits until every answer under way was given, at the latest until `until`. Returns whether none
    /// is left. Off the frame only.
    pub(super) fn drained(&self, until: Instant) -> bool {
        let within = until.saturating_duration_since(Instant::now());
        let waited = self.0.drained.wait_timeout_while(self.0.state(), within, |state| state.under_way > 0);
        waited.unwrap_or_else(PoisonError::into_inner).0.under_way == 0
    }

    /// The data root is emptied from here on: what was admitted before may not write there any more.
    pub(super) fn data_root_emptied(&self) {
        self.0.state().data_root_epoch += 1;
    }
}

impl Drop for ShutAnswers {
    fn drop(&mut self) {
        self.0.state().shut -= 1;
    }
}

thread_local! {
    /// The data root epoch of the answer this thread works on.
    static ANSWERING: Cell<Option<u64>> = const { Cell::new(None) };
}

/// The cloud state files as the cloud domain writes them, which knows nothing of answers: a write of
/// an answer admitted to contents that are gone is refused, any other passes.
pub(super) struct FencedCloudState {
    pub(super) files: Arc<dyn CloudStoragePorts>,
    pub(super) gate: Arc<AnswerGate>,
}

impl CloudStoragePorts for FencedCloudState {
    fn read(&self, file: CloudStateFile) -> Result<RawReadOutcome, StorageFailure> {
        self.files.read(file)
    }

    fn write(&self, file: CloudStateFile, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        if ANSWERING.get().is_some_and(|epoch| !self.gate.is_current(epoch)) {
            return Err(MutationFailure::definite(StorageFailure::Interrupted));
        }
        self.files.write(file, bytes)
    }
}

/// What answers changed that the host has not shown yet.
#[derive(Default)]
pub(super) struct AnswerNotes {
    extensions: AtomicBool,
    automations: AtomicBool,
    account: AtomicBool,
}

// ── questions other domains answer ───────────────────────────────────────────────────────────

/// Answers what belongs to the domains of the packages, the skills and the cloud, on the thread that
/// asks. `None` is said for a question nobody answers here; the engine is then told so in the words of
/// that question, and nothing of it was done. The question is `engine`'s, which may be gone by the time
/// its answer comes.
pub trait DelegatedAnswers: Send + Sync {
    /// Takes on the installation the user agreed to. How it goes is told later, by its own name.
    fn install(&self, _engine: &AskingEngine, _request: &HubInstallRequest) -> Option<HubInstallReply> {
        None
    }

    /// What the user decided about a skill of a connector. Never a decision of its own.
    fn skill_consent(&self, _engine: &AskingEngine, _request: &SkillConsentRequest) -> Option<SkillConsentReply> {
        None
    }

    /// Whether the host runs the package managers of a command, or notes how that command goes.
    fn package_manager(&self, _engine: &AskingEngine, _request: &PackageManagerControl) -> Option<PackageManagerReply> {
        None
    }

    /// What the platform makes of a video.
    fn video(&self, _engine: &AskingEngine, _request: &VideoUnderstandRequest) -> Option<VideoUnderstandReply> {
        None
    }
}

/// No domain has taken any of these questions on.
struct Undelegated;

impl DelegatedAnswers for Undelegated {}

/// The host's side of every question a running engine asks. Every clone answers alike.
#[derive(Clone)]
pub struct SidecarAnswers {
    extensions: Weak<Mutex<ExtensionsHost>>,
    restore: Arc<ExtensionsRestore>,
    automations: Weak<Mutex<AutomationHost>>,
    cloud: Arc<CloudHost>,
    writes: SidecarWrites,
    language: &'static str,
    ids: Arc<dyn IdMintPort>,
    clock: Arc<dyn ClockPort>,
    notes: Arc<AnswerNotes>,
    gate: Arc<AnswerGate>,
    delegated: Arc<dyn DelegatedAnswers>,
}

impl SidecarAnswers {
    /// The same answers, with `delegated` for the questions of the other domains.
    #[must_use]
    pub fn delegating_to(self, delegated: Arc<dyn DelegatedAnswers>) -> Self {
        Self { delegated, ..self }
    }

    /// The leave to answer a question that arrives now; `None` while the data root is cleared.
    pub fn admit(&self) -> Option<AdmittedAnswer> {
        self.gate.admit()
    }

    /// The answer to a question that arrives now; `None` when it waits for none, is not this host's to
    /// answer, the host is gone or its data root is being cleared. A cloud tool is answered once the
    /// cloud has.
    pub fn answer(&self, engine: &AskingEngine, asked: &SidecarInbound) -> Option<HostReply> {
        self.answer_admitted(&self.admit()?, engine, asked)
    }

    /// [`Self::answer`] to a question that was admitted as it arrived.
    pub fn answer_admitted(
        &self,
        admitted: &AdmittedAnswer,
        engine: &AskingEngine,
        asked: &SidecarInbound,
    ) -> Option<HostReply> {
        let fence = engine.fence.as_ref();
        Some(match asked {
            SidecarInbound::WriteProbe(probe) => HostReply::WriteProbe(self.writes.write_probe(probe, fence)),
            SidecarInbound::WriteScope(request) => HostReply::WriteScope(self.writes.write_scope(request, fence)),
            SidecarInbound::ProjectConfigView(request) => {
                // The host reads none of a project's own configuration, so it has no section to hand on.
                let sections = ProjectConfigSections::default();
                HostReply::ProjectConfigView(
                    self.extensions(admitted, |host| host.project_config_view(&request.directory, sections))?,
                )
            }
            SidecarInbound::HostCodeBegin(request) => {
                let at = self.clock.now_utc();
                let reply = self.extensions(admitted, |host| host.host_code_begin(engine.generation, request, at))?;
                self.notes.extensions.store(true, Ordering::SeqCst);
                HostReply::HostCodeBegin(reply)
            }
            SidecarInbound::HostCodeSettle(request) => {
                let clock = self.clock.as_ref();
                let reply =
                    self.extensions(admitted, |host| host.host_code_settle(engine.generation, request, clock))?;
                self.notes.extensions.store(true, Ordering::SeqCst);
                HostReply::HostCodeSettle(reply)
            }
            SidecarInbound::HubView(request) => {
                HostReply::HubView(self.extensions(admitted, |host| host.hub_view(request, self.language))?)
            }
            SidecarInbound::HubStatus(request) => {
                HostReply::HubStatus(self.extensions(admitted, |host| host.hub_status(request, self.language))?)
            }
            SidecarInbound::HubInstallSubject(request) => {
                HostReply::HubInstallSubject(self.extensions(admitted, |host| host.hub_install_subject(request))?)
            }
            SidecarInbound::PackageSource(_) => {
                HostReply::PackageSource(self.extensions(admitted, |host| host.package_source())?)
            }
            SidecarInbound::CloudAccess => HostReply::CloudAccess(self.cloud.access(engine.account_epoch)),
            SidecarInbound::CloudCall(request) => HostReply::CloudCall(self.cloud_call(admitted, engine, request)),
            SidecarInbound::HubInstall(request) => HostReply::HubInstall(self.delegated.install(engine, request)?),
            SidecarInbound::SkillConsent(request) => {
                HostReply::SkillConsent(self.delegated.skill_consent(engine, request)?)
            }
            SidecarInbound::PackageManager(request) => {
                HostReply::PackageManager(self.delegated.package_manager(engine, request)?)
            }
            SidecarInbound::VideoUnderstand(request) => {
                HostReply::VideoUnderstand(self.delegated.video(engine, request)?)
            }
            // Whoever started the engine answers these, with what it alone knows of it.
            SidecarInbound::PinnedFile(_)
            | SidecarInbound::Credentials
            | SidecarInbound::Unfence(_)
            | SidecarInbound::NetworkActivity(_)
            | SidecarInbound::ToolPolicyWrite(_)
            | SidecarInbound::Ready(_)
            | SidecarInbound::Heartbeat(_)
            | SidecarInbound::FatalStartup(_)
            | SidecarInbound::UnattendedAck(_)
            | SidecarInbound::CredentialsUnavailable
            | SidecarInbound::CredentialsPublished(_)
            | SidecarInbound::FenceRevised(_) => return None,
        })
    }

    /// Whether the one call `request` asks about leaves the fence of `engine`. `lineage` is the session
    /// that makes the call and the ones it works for, as the engine itself names them, or `None` when it
    /// does not; `sessions` is what the host knows of them by the time they are known.
    pub fn unfence(
        &self,
        admitted: &AdmittedAnswer,
        engine: &AskingEngine,
        request: &UnfenceRequest,
        lineage: impl FnOnce() -> Option<Vec<SessionId>>,
        sessions: impl FnOnce() -> EngineSessions,
    ) -> UnfenceReply {
        let registered = request.session.generation == engine.generation.get();
        let lineage = if registered { lineage() } else { None };
        let decided = sessions().may_leave_fence(&request.tool, &lineage.unwrap_or_default());
        // The data root may have been emptied, and every choice with it.
        UnfenceReply(decided.and(if admitted.is_current() { Ok(()) } else { Err(UnfenceRefusal::UnknownSession) }))
    }

    /// Writes the user's tool settings into `folder` ([`write_tool_policy`]).
    pub fn write_tool_policy(
        &self,
        admitted: &AdmittedAnswer,
        folder: &Path,
        request: &ToolPolicyWriteRequest,
    ) -> ToolPolicyWriteReply {
        if !admitted.is_current() {
            return ToolPolicyWriteReply::failed("the data of this application was reset meanwhile");
        }
        write_tool_policy(folder, request, self.clock.now_utc(), &PlatformWriteHardening)
    }

    /// The engine of `generation` ended without being asked to. What it had loaded of the packages
    /// may have brought it down, and one that keeps doing so is not loaded again.
    pub fn engine_broke(&self, generation: EngineGeneration, reason: TripReason) {
        // While the data root is cleared there is nothing of a package left to find.
        if let Some(admitted) = self.admit() {
            self.engine_broke_admitted(&admitted, generation, reason);
        }
    }

    /// [`Self::engine_broke`] for an end that was admitted as it was heard of.
    pub fn engine_broke_admitted(&self, admitted: &AdmittedAnswer, generation: EngineGeneration, reason: TripReason) {
        let report = CrashReport { generation, attempt: None, reason };
        if self.extensions(admitted, |host| host.host_code_crashed(&report, self.clock.as_ref())).is_some() {
            self.notes.extensions.store(true, Ordering::SeqCst);
        }
    }

    /// Asks the extensions host, whose ledger a staged start may not have opened yet.
    fn extensions<T>(&self, admitted: &AdmittedAnswer, ask: impl FnOnce(&mut ExtensionsHost) -> T) -> Option<T> {
        let host = self.extensions.upgrade().filter(|_| admitted.is_current())?;
        self.restore.run(&host);
        let mut host = host.lock().unwrap_or_else(PoisonError::into_inner);
        Some(ask(&mut host))
    }

    fn cloud_call(
        &self,
        admitted: &AdmittedAnswer,
        engine: &AskingEngine,
        request: &CloudCallRequest,
    ) -> CloudCallReply {
        // The cloud domain sends and records on this thread.
        let before = ANSWERING.replace(Some(admitted.data_root_epoch));
        let EngineCloudCall { reply, news, credentials_moved } = self.cloud.call(engine.account_epoch, request);
        ANSWERING.set(before);
        if let Some(news) = news
            && admitted.is_current()
        {
            // Recorded before the engine hears of it: a run whose turn ends right after still waits
            // for the job it started.
            self.record_job(&request.call.session_id, news);
        }
        if credentials_moved {
            self.notes.account.store(true, Ordering::SeqCst);
        }
        reply
    }

    fn record_job(&self, session: &str, news: JobNews) {
        let Some(host) = self.automations.upgrade() else { return };
        let (ids, clock) = (self.ids.as_ref(), self.clock.as_ref());
        let mut host = host.lock().unwrap_or_else(PoisonError::into_inner);
        // What could not be written stays part of the state and is written with the next change.
        match news {
            JobNews::Accepted(job) => {
                let Ok(session) = SessionId::new(session) else { return };
                let job = LinkedCloudJob { job, state: CloudJobState::Queued, steps: None };
                host.record_cloud_job(&session, job, ids, clock).ok();
            }
            JobNews::Status(status) => {
                host.record_cloud_progress(&linked(&status), ids, clock).ok();
            }
        }
        self.notes.automations.store(true, Ordering::SeqCst);
    }
}

/// How far a cloud job is, as the automations keep it. The status names no steps.
pub(super) fn linked(status: &codepuppy_cloud::JobStatus) -> LinkedCloudJob {
    use codepuppy_cloud::JobPhase;
    let state = match status.phase {
        JobPhase::Queued => CloudJobState::Queued,
        JobPhase::Running => CloudJobState::Running,
        JobPhase::Blocked => CloudJobState::Blocked,
        JobPhase::Cancelling => CloudJobState::Cancelling,
        JobPhase::Completed => CloudJobState::Completed,
        JobPhase::Failed => CloudJobState::Failed,
        JobPhase::Cancelled => CloudJobState::Cancelled,
    };
    LinkedCloudJob { job: status.job.clone(), state, steps: None }
}

impl HostCore {
    fn sidecar_answers(&self) -> SidecarAnswers {
        let protected = Arc::clone(&self.approvals.protected);
        SidecarAnswers {
            extensions: Arc::downgrade(&self.extensions.host),
            restore: Arc::clone(&self.extensions.restore),
            automations: Arc::downgrade(&self.automation.host),
            cloud: Arc::clone(&self.cloud),
            writes: SidecarWrites::new(Arc::new(move || protected_for_user(protected()))),
            language: customization::language(self.locale),
            ids: Arc::clone(&self.ids),
            clock: Arc::clone(&self.clock),
            notes: Arc::clone(&self.answered),
            gate: Arc::clone(&self.answering),
            delegated: Arc::new(Undelegated),
        }
    }

    /// Shows what engines were told since the last look. The ledgers are read on the host lane, in
    /// order with every other change of them. Returns whether anything changed already.
    pub(super) fn show_answered(&mut self) -> bool {
        let notes = Arc::clone(&self.answered);
        if notes.extensions.swap(false, Ordering::SeqCst) {
            let host = Arc::clone(&self.extensions.host);
            let queued = self.submit_lane_work(None, LaneName::Host, move || -> HostApply {
                let view = host.lock().unwrap_or_else(PoisonError::into_inner).view();
                Box::new(move |core, _, current| {
                    if current {
                        core.show_extensions(view);
                    }
                    None
                })
            });
            // A lane that is full is asked again.
            notes.extensions.fetch_or(queued.is_err(), Ordering::SeqCst);
        }
        if notes.automations.swap(false, Ordering::SeqCst) {
            notes.automations.fetch_or(!self.reread_automations(), Ordering::SeqCst);
        }
        let account = notes.account.swap(false, Ordering::SeqCst);
        if account {
            self.publish_account();
        }
        account
    }
}

impl DesktopHost {
    /// What answers the engines of this host, for the threads that serve them.
    pub fn sidecar_answers(&self) -> SidecarAnswers {
        self.core.borrow().sidecar_answers()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};

    use super::*;

    /// Cloud state files that count what is written to them.
    #[derive(Default)]
    struct Files(Mutex<usize>);

    impl CloudStoragePorts for Files {
        fn read(&self, _: CloudStateFile) -> Result<RawReadOutcome, StorageFailure> {
            Ok(RawReadOutcome::Missing)
        }

        fn write(&self, _: CloudStateFile, _: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
            *self.0.lock().unwrap() += 1;
            Ok(())
        }
    }

    #[test]
    fn a_clear_waits_for_the_answers_under_way_and_takes_none_until_it_ended() {
        let gate = Arc::<AnswerGate>::default();
        let admitted = gate.admit().unwrap();
        let shut = gate.shut();
        assert!(gate.admit().is_none());
        assert!(!shut.drained(Instant::now()), "one answer is still under way");
        std::thread::scope(|scope| {
            let waits = scope.spawn(|| shut.drained(Instant::now() + Duration::from_secs(10)));
            drop(admitted);
            assert!(waits.join().unwrap());
        });
        drop(shut);
        assert!(gate.admit().is_some());
    }

    #[test]
    fn an_answer_admitted_before_the_data_root_was_emptied_writes_nothing_after_it() {
        let (files, gate) = (Arc::new(Files::default()), Arc::<AnswerGate>::default());
        let state = FencedCloudState { files: files.clone(), gate: Arc::clone(&gate) };
        let write_as = |admitted: Option<&AdmittedAnswer>| {
            ANSWERING.set(admitted.map(|admitted| admitted.data_root_epoch));
            let written = state.write(CloudStateFile::PendingRuns, b"{}").is_ok();
            ANSWERING.set(None);
            (written, *files.0.lock().unwrap())
        };
        let before = gate.admit().unwrap();
        assert_eq!(write_as(Some(&before)), (true, 1));
        let shut = gate.shut();
        assert_eq!(write_as(Some(&before)), (true, 2), "a clear that is not removing anything yet loses nothing");
        shut.data_root_emptied();
        assert_eq!(write_as(Some(&before)), (false, 2));
        drop(shut);
        assert_eq!(write_as(Some(&gate.admit().unwrap())), (true, 3), "the next one belongs to the new contents");
        assert_eq!(write_as(None), (true, 4), "the host's own writes are not an answer");
    }

    /// A host over a data root of its own at `root`.
    fn host(root: &Path) -> DesktopHost {
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root).unwrap() };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let config = crate::HostConfig {
            workspace: None,
            account: AccountFacts {
                epoch: AccountEpoch::new(1),
                logged_in: false,
                account_usable: false,
                verified: false,
            },
            catalog: CatalogFacts::default(),
            locale: Locale::ZhCn,
        };
        composition.desktop_host(config, crate::HostEnvironment::system(|_| None))
    }

    /// A folder no other test and no earlier run uses.
    fn place(test: &str) -> PathBuf {
        let started = codepuppy_platform::SystemClock::new().now_utc().epoch_millis();
        std::env::temp_dir().join(format!("cp-sidecar-answers-{started}-{test}"))
    }

    fn engine() -> AskingEngine {
        AskingEngine { generation: EngineGeneration::new(3), account_epoch: AccountEpoch::new(1), fence: None }
    }

    /// The domain of the packages, which takes what it is asked and leaves the rest.
    #[derive(Default)]
    struct Packages(Mutex<Vec<String>>);

    impl DelegatedAnswers for Packages {
        fn install(&self, engine: &AskingEngine, request: &HubInstallRequest) -> Option<HubInstallReply> {
            self.0.lock().unwrap().push(format!("{} for {}", request.request_id, engine.generation.get()));
            Some(HubInstallReply::ACCEPTED)
        }

        fn package_manager(&self, _: &AskingEngine, request: &PackageManagerControl) -> Option<PackageManagerReply> {
            matches!(request, PackageManagerControl::Finish { .. }).then_some(PackageManagerReply::NOTED)
        }
    }

    #[test]
    fn what_belongs_to_another_domain_is_answered_by_it_and_by_nobody_while_it_is_not_there() {
        let host = host(&place("delegated"));
        let install = SidecarInbound::HubInstall(
            serde_json::from_value(serde_json::json!({
                "requestId": "install_0001", "directory": "/work/repo", "sessionID": "ses_1", "agent": "build",
                "ref": { "kind": "id", "id": "catalog:x" }, "scope": "this-project",
            }))
            .unwrap(),
        );
        let finish = SidecarInbound::PackageManager(PackageManagerControl::Finish { execution_id: "x".into() });
        let bind = SidecarInbound::PackageManager(PackageManagerControl::Bind { execution_id: "x".into(), pid: 7 });
        let consent = SidecarInbound::SkillConsent(Box::new(SkillConsentRequest { command: None }));

        let answers = host.sidecar_answers();
        for asked in [&install, &finish, &bind, &consent] {
            assert_eq!(answers.answer(&engine(), asked), None, "{asked:?}");
        }
        let packages = Arc::<Packages>::default();
        let answers = answers.delegating_to(packages.clone());
        assert_eq!(answers.answer(&engine(), &install), Some(HostReply::HubInstall(HubInstallReply::ACCEPTED)));
        assert_eq!(
            answers.clone().answer(&engine(), &finish),
            Some(HostReply::PackageManager(PackageManagerReply::NOTED))
        );
        assert_eq!((answers.answer(&engine(), &bind), answers.answer(&engine(), &consent)), (None, None));
        assert_eq!(*packages.0.lock().unwrap(), ["install_0001 for 3"]);
    }

    #[test]
    fn nothing_admitted_before_the_data_root_was_emptied_writes_settings_or_leaves_the_fence_after_it() {
        let folder = place("emptied");
        let host = host(&folder);
        let (answers, chat) = (host.sidecar_answers(), SessionId::new("ses_1").unwrap());
        let partition = codepuppy_permissions::tool_policy::ToolPolicyPartition::new("a", "w").unwrap();
        let written = folder.join(partition.file_name());
        let request = ToolPolicyWriteRequest::Save { partition, records: Vec::new() };
        let save = |admitted: &AdmittedAnswer| {
            let reply = answers.write_tool_policy(admitted, &folder, &request);
            (reply == ToolPolicyWriteReply::written(None), written.exists())
        };
        let unfence = |admitted: &AdmittedAnswer, generation: u64| {
            let mut sessions = EngineSessions::default();
            sessions.prompted(&chat, Some(codepuppy_permissions::unfence::UNSANDBOXED_AGENT));
            let request: UnfenceRequest = serde_json::from_value(serde_json::json!({
                "id": "u-1", "messageID": "msg_1", "callID": "call_1", "tool": "shell",
                "session": { "generation": generation, "sessionID": "ses_1", "directory": "/work" },
            }))
            .unwrap();
            answers.unfence(admitted, &engine(), &request, || Some(vec![chat.clone()]), || sessions).0
        };
        let before = answers.admit().unwrap();
        assert_eq!((unfence(&before, 3), unfence(&before, 2)), (Ok(()), Err(UnfenceRefusal::UnknownSession)));
        let shut = answers.gate.shut();
        shut.data_root_emptied();
        assert_eq!(save(&before), (false, false));
        assert_eq!(unfence(&before, 3), Err(UnfenceRefusal::UnknownSession));
        drop(shut);
        assert_eq!(save(&answers.admit().unwrap()), (true, true));
    }
}
