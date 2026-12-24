//! The staged start and the end of a host (ADR-059, design §4.9 RT-01 to RT-03, RT-13).
//!
//! ```text
//! L0/L1  settings document, window, first frame, input
//! L2     models of the last run and custom endpoints     folders the windows open
//!        stored sign-in → pending cloud runs     automations     extensions ledger, metadata index
//! L3     the engine and everything else, each when something needs it
//! ```
//!
//! L2 runs on the background lanes and only starts once the first frame is drawn, or when the
//! operating system resumes an existing schedule without a window. Each part is restored once,
//! whatever asked for it first. Work that needs a part queues it ahead of itself, so nothing ever
//! runs on state that was not read yet.

use std::time::{Duration, Instant};

use codepuppy_contracts::runtime::{
    ActivationPolicy, ActivationReason, ActivationRecord, LifecycleScope, RuntimeState, StartupPhase,
};
use codepuppy_platform::RootOwnership;
use codepuppy_storage::CredentialFileStore;

use super::*;
use crate::bootstrap::LaterLaunch;
use crate::runtime::{CacheCounters, DROP_GRACE, ResourceKind, ShutdownReport};

/// How long the schedule without a window rests between two looks while work is on its way, and while
/// there is none.
const BUSY_TICK: Duration = Duration::from_millis(20);
const IDLE_TICK: Duration = Duration::from_millis(500);

/// An existing background schedule the operating system asks the application to resume.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackgroundPlan {
    pub id: String,
    pub revision: u64,
}

/// What became of a [`BackgroundPlan`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackgroundResume {
    /// The schedule is loaded and its unfinished runs are reconciled.
    Resumed,
    /// This revision of the plan, or a later one, was resumed before.
    AlreadyResumed,
    /// No automation is switched on: there is nothing to resume.
    NothingScheduled,
}

/// A send pressed before it was known which models there are.
pub(super) struct HeldSend {
    pub(super) window: WindowId,
    pub(super) key: DraftKey,
    pub(super) directory: CanonicalDirectory,
    pub(super) delivery: PromptDelivery,
}

/// What a staged start still has to restore.
pub(super) struct StagedStart {
    order: StartOrder,
    models_due: bool,
    /// What is stored about models was read, or is known not to be readable.
    models_known: bool,
    /// Somebody asked which models there are before that.
    models_asked: bool,
    /// Sends pressed before that, one per draft. They go out once it is known.
    held: Vec<HeldSend>,
    schedule_due: bool,
    extensions_due: bool,
    /// Where the stored sign-in is read from, until it is.
    account_due: Option<CredentialFileStore>,
    /// The sign-in is restored; the cloud runs are read under its epoch.
    account_known: bool,
    cloud_due: bool,
    /// Why the parts are restored: a drawn frame, or a resumed schedule.
    trigger: (ActivationPolicy, ActivationReason),
    /// The latest revision of each background plan that was resumed.
    resumed: BTreeMap<String, u64>,
}

impl StagedStart {
    pub(super) fn new(order: StartOrder, credentials: CredentialFileStore) -> Self {
        let staged = order == StartOrder::AfterFirstFrame;
        Self {
            order,
            models_due: staged,
            models_known: !staged,
            models_asked: false,
            held: Vec::new(),
            schedule_due: staged,
            extensions_due: staged,
            account_due: staged.then_some(credentials),
            account_known: !staged,
            cloud_due: staged,
            trigger: (ActivationPolicy::AfterFirstFrame, ActivationReason::FirstFrameReady),
            resumed: BTreeMap::new(),
        }
    }

    pub(super) fn is_staged(&self) -> bool {
        self.order == StartOrder::AfterFirstFrame
    }

    /// Whether the extensions are still to be restored, and no job was asked to yet.
    pub(super) const fn extensions_due(&self) -> bool {
        self.extensions_due
    }

    /// Whether a part is still to be read. The cloud runs follow the sign-in by themselves.
    const fn is_due(&self) -> bool {
        self.models_due || self.schedule_due || self.extensions_due || self.account_due.is_some()
    }

    /// Whether it was read who is signed in.
    pub(super) const fn account_known(&self) -> bool {
        self.account_known
    }

    /// Whether that is still to be read, and no job was asked to yet.
    pub(super) const fn account_is_due(&self) -> bool {
        self.account_due.is_some()
    }

    pub(super) const fn take_account(&mut self) -> Option<CredentialFileStore> {
        self.account_due.take()
    }

    pub(super) fn account_due(&mut self, credentials: CredentialFileStore) {
        self.account_due = Some(credentials);
    }

    /// Whether the models of the last run are still to be read; the question is kept until they are.
    pub(super) const fn waits_for_models(&mut self) -> bool {
        self.models_asked |= !self.models_known;
        !self.models_known
    }

    /// Keeps `send` until the models of the last run are read. A second press on the same draft is
    /// the same send. Hands it back when they are.
    pub(super) fn hold(&mut self, send: HeldSend) -> Result<(), HeldSend> {
        if self.models_known {
            return Err(send);
        }
        self.held.retain(|held| held.key != send.key);
        self.held.push(send);
        Ok(())
    }

    /// The models are read. Returns whether somebody asked for them before, and the sends that wait.
    pub(super) fn models_restored(&mut self) -> (bool, Vec<HeldSend>) {
        self.models_known = true;
        (std::mem::replace(&mut self.models_asked, false), std::mem::take(&mut self.held))
    }

    pub(super) const fn account_restored(&mut self) {
        self.account_known = true;
    }
}

/// Opens the extensions ledger of a staged start, once, for whoever needs it first: the host after
/// its first frame, or an engine that asks about the installed packages before that.
pub(super) struct ExtensionsRestore {
    pub(super) due: Mutex<bool>,
    pub(super) source: PackagesLedgerSource,
    pub(super) snapshot: ExtensionRuntimeSnapshotStore,
    pub(super) generation: EngineGeneration,
    pub(super) clock: Arc<dyn ClockPort>,
}

impl ExtensionsRestore {
    /// Opens, recovers and publishes the ledger into `host` unless that was done. Whoever comes
    /// meanwhile waits for it.
    pub(super) fn run(&self, host: &Mutex<ExtensionsHost>) {
        let mut due = self.due.lock().unwrap_or_else(PoisonError::into_inner);
        if !std::mem::replace(&mut *due, false) {
            return;
        }
        let ledger = self.source.open();
        let mut opened = ExtensionsHost::open(ledger, self.snapshot.clone(), self.generation, self.clock.as_ref());
        let mut held = host.lock().unwrap_or_else(PoisonError::into_inner);
        opened.take_over(&mut held);
        *held = opened;
    }
}

impl HostCore {
    /// Notes that `part` of L2 is being restored, and why.
    pub(super) fn note_restore(&self, part: &'static str) {
        self.kernel.diagnostics.enter_phase(StartupPhase::L2);
        let (policy, reason) = self.start.trigger;
        let Ok(trigger) = self.kernel.ids.mint_request_id() else { return };
        if let Ok(record) = ActivationRecord::new(policy, reason, LifecycleScope::Application, trigger, part) {
            self.kernel.diagnostics.record_service(record);
        }
    }

    /// Queues the parts work of `lane` depends on ahead of it. A lane that cannot take them cannot
    /// take the work either.
    pub(super) fn restore_before(&mut self, lane: LaneName) -> Result<(), TaskSubmitError> {
        match lane {
            LaneName::Host => self.restore_extensions(),
            LaneName::Automation => self.restore_schedule(),
            LaneName::Account => self.restore_account(),
            LaneName::Decision
            | LaneName::Prompt
            | LaneName::Control
            | LaneName::Cloud
            | LaneName::Files
            | LaneName::Folder
            | LaneName::Engine
            | LaneName::ConnectorSignIn
            | LaneName::ExtensionIo => Ok(()),
        }
    }

    /// Reads what the last engine run registered and the custom endpoint document, on the host lane.
    fn restore_models(&mut self) -> Result<(), TaskSubmitError> {
        if !self.start.models_due {
            return Ok(());
        }
        let (registration, custom) = (Arc::clone(&self.models.registration), self.models.custom.store.clone());
        self.queue_job(None, HostJob::Models, move || HostOutcome::Models {
            engine: registration.snapshot(),
            custom: custom.read_document(),
        })?;
        self.start.models_due = false;
        self.note_restore("model-catalog");
        Ok(())
    }

    /// Waits until what is stored about models is known. Off the frame only.
    pub(super) fn finish_models(&mut self) -> Result<(), TaskSubmitError> {
        self.restore_models()?;
        if !self.start.models_known {
            let ended = self.kernel.lanes.host.finish();
            self.absorb_jobs(ended);
        }
        Ok(())
    }

    /// The proof that this process is the one of the data root; `None` for a host that only looks at it.
    pub(super) fn root_ownership(&self) -> Option<RootOwnership> {
        self.kernel.instance.as_ref().map(|instance| instance.ownership().clone())
    }

    /// Reads the automations and reconciles unfinished runs read-only, on the automation lane.
    fn restore_schedule(&mut self) -> Result<(), TaskSubmitError> {
        if !self.start.schedule_due {
            return Ok(());
        }
        let work = self.schedule_restore();
        self.queue_job(None, HostJob::Automation, move || HostOutcome::Automation { result: Ok(()), view: work() })?;
        self.start.schedule_due = false;
        self.note_restore("scheduler");
        Ok(())
    }

    fn schedule_restore(&self) -> impl FnOnce() -> AutomationView + Send + use<> {
        let host = Arc::clone(&self.automation.host);
        let (ids, clock) = (Arc::clone(&self.kernel.ids), Arc::clone(&self.kernel.clock));
        move || {
            let mut host = host.lock().unwrap_or_else(PoisonError::into_inner);
            host.restore(ids.as_ref(), clock.as_ref());
            host.view()
        }
    }

    /// Opens the extensions ledger, recovers it and publishes the runtime snapshot, on the host lane.
    fn restore_extensions(&mut self) -> Result<(), TaskSubmitError> {
        if !self.start.extensions_due {
            return Ok(());
        }
        let work = self.extensions_restore();
        self.queue_job(None, HostJob::Extensions, move || HostOutcome::Extensions {
            result: Ok(()),
            removed: None,
            view: work(),
        })?;
        self.start.extensions_due = false;
        self.note_restore("sqlite");
        Ok(())
    }

    fn extensions_restore(&self) -> impl FnOnce() -> ExtensionsView + Send + use<> {
        let (host, restore) = (Arc::clone(&self.extensions.host), Arc::clone(&self.extensions.restore));
        move || {
            restore.run(&host);
            host.lock().unwrap_or_else(PoisonError::into_inner).view()
        }
    }

    /// Reads the pending cloud runs once the account they belong to is known.
    pub(super) fn restore_cloud(&mut self) {
        if !self.start.cloud_due || !self.start.account_known {
            return;
        }
        let epoch = self.account.published_epoch;
        let restore = self.cloud.host.restore(epoch);
        let queued = self.queue_job(None, HostJob::Cloud, move || {
            let (service, recovery) = restore();
            HostOutcome::Cloud { service: Box::new(service), recovery, epoch }
        });
        // A lane that cannot take it now is offered it again on the next poll.
        if queued.is_ok() {
            self.start.cloud_due = false;
            self.note_restore("cloud-runs");
        }
    }

    /// Queues every part that is still to be restored, once a frame was drawn.
    pub(super) fn restore_after_frame(&mut self) {
        if self.kernel.timeline.elapsed_nanos(StartupMilestone::FirstFrame).is_none() {
            return;
        }
        if self.start.is_due() {
            // A part a lane refuses stays due. The models go first: a page is waiting for them.
            self.restore_models().ok();
            self.restore_account().ok();
            self.restore_schedule().ok();
            self.restore_extensions().ok();
        }
        self.restore_cloud();
    }

    /// Both ledgers, restored here when their lanes cannot take them. Off the frame only.
    pub(super) fn finish_ledgers(&mut self) {
        self.restore_schedule().ok();
        self.restore_extensions().ok();
        if self.start.schedule_due {
            self.start.schedule_due = false;
            self.automation.view = self.schedule_restore()();
        }
        if self.start.extensions_due {
            self.start.extensions_due = false;
            let view = self.extensions_restore()();
            self.show_extensions(view);
        }
    }

    /// Applies what every lane finishes by `deadline`. Returns how much of their work is not
    /// confirmed then.
    fn finish_lanes(&mut self, deadline: Instant) -> usize {
        let settings = self.settings.writer.finish_until(deadline);
        self.absorb(settings.ended);
        let memory = self.settings.memory.finish_until(deadline);
        self.absorb_memory(memory.ended);
        let mut unconfirmed = settings.unconfirmed + memory.unconfirmed;
        for lane in LaneName::ALL {
            let jobs = self.lane(lane).finish_until(deadline);
            self.absorb_jobs(jobs.ended);
            unconfirmed += jobs.unconfirmed;
        }
        unconfirmed
    }

    /// Ends every background worker, all of them by `deadline`. One that does not return is left
    /// behind.
    fn stop_lanes(&mut self, deadline: Instant) {
        // None accepts anything more before the first is waited for, so they end side by side.
        self.settings.writer.close();
        self.settings.memory.close();
        for lane in LaneName::ALL {
            self.lane(lane).close();
        }
        self.settings.writer.stop_until(deadline);
        self.settings.memory.stop_until(deadline);
        for lane in LaneName::ALL {
            self.lane(lane).stop_until(deadline);
        }
    }

    /// Waits until everything the start restores is there. Off the frame only.
    pub(super) fn finish_start(&mut self) {
        if !self.start.is_staged() {
            return;
        }
        self.finish_models().ok();
        self.finish_jobs();
        self.restore_account().ok();
        let ended = self.kernel.lanes.account.finish();
        self.absorb_jobs(ended);
        self.restore_cloud();
        let ended = self.kernel.lanes.cloud.finish();
        self.absorb_jobs(ended);
    }
}

impl Drop for HostCore {
    /// A host nobody shut down gives all its workers one short grace together.
    fn drop(&mut self) {
        self.stop_lanes(Instant::now() + DROP_GRACE);
    }
}

impl DesktopHost {
    /// Starts restoring what the data root holds, in the background, once the first frame is drawn.
    /// Every window's poll calls it; each part is restored once. Returns whether nothing is left to
    /// start.
    pub fn schedule_l2_restore(&self) -> bool {
        let mut core = self.core.borrow_mut();
        core.restore_after_frame();
        !core.start.is_due() && !core.start.cloud_due
    }

    /// Resumes an existing background schedule without a window: the automations and the extensions
    /// ledger are restored and nothing else, no credentials, no cloud and no page. Each revision of
    /// a plan is resumed once. Never called from a frame.
    pub fn resume_background_schedule(&self, plan: &BackgroundPlan) -> BackgroundResume {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        if core.start.resumed.get(&plan.id).is_some_and(|resumed| *resumed >= plan.revision) {
            return BackgroundResume::AlreadyResumed;
        }
        let drawn = std::mem::replace(&mut core.start.trigger, (ActivationPolicy::OnEvent, ActivationReason::Recovery));
        core.restore_schedule().ok();
        let ended = core.kernel.lanes.automation.finish();
        core.absorb_jobs(ended);
        let scheduled = core.automations().has_enabled_schedule();
        if scheduled {
            core.finish_jobs();
            core.start.resumed.insert(plan.id.clone(), plan.revision);
        }
        core.start.trigger = drawn;
        if scheduled { BackgroundResume::Resumed } else { BackgroundResume::NothingScheduled }
    }

    /// Keeps the resumed schedule of `plan` going without a window until `stop` says so: every due slot
    /// starts its run, runs and the cloud jobs they wait for are followed to their end, and what they
    /// changed is taken in. Returns at once when there is nothing to resume. It ends nothing itself:
    /// [`Self::shutdown`] does.
    pub fn run_background_schedule(&self, plan: &BackgroundPlan, stop: impl Fn() -> bool) -> BackgroundResume {
        let resumed = self.resume_background_schedule(plan);
        if resumed == BackgroundResume::NothingScheduled {
            return resumed;
        }
        // The operating system runs this process now because something may be due now.
        self.on_system_wake();
        while !stop() {
            self.poll_background();
            self.poll_automation_schedule();
            std::thread::sleep(if self.pending_background_jobs() == 0 { IDLE_TICK } else { BUSY_TICK });
        }
        resumed
    }

    /// Has this host take the launches that reach `instance`, the place of this process on its data root.
    /// It keeps that place until it has gone.
    pub fn answer_launches(&self, instance: RunningInstance) {
        self.core.borrow_mut().kernel.instance = Some(instance);
    }

    /// Has `wake` called, on any thread, when a later launch has arrived.
    pub(crate) fn wake_on_launch(&self, wake: impl Fn() + Send + Sync + 'static) {
        if let Some(instance) = &self.core.borrow().kernel.instance {
            instance.on_launch(wake);
        }
    }

    /// The later launches that arrived since the last look, in order.
    pub(crate) fn later_launches(&self) -> Vec<LaterLaunch> {
        let launches = self.core.borrow().kernel.instance.as_ref().map(RunningInstance::take_launches);
        launches.unwrap_or_default().into_iter().map(LaterLaunch::from).collect()
    }

    /// Ends the host's background work: later launches are not taken any more, waiting requests are told,
    /// engines and terminals this process started stop and other engines are only disconnected, settings
    /// and memory writes land and the lanes finish what they hold. All of it shares the one deadline
    /// `within` from now. What is not done by then is left behind and counted in the report, never waited
    /// for.
    pub fn shutdown(&self, within: Duration) -> ShutdownReport {
        let deadline = Instant::now() + within;
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        // A launch from now on waits for the end of this process and runs after it.
        if let Some(instance) = &core.kernel.instance {
            instance.close();
        }
        // Nothing due starts any more.
        core.kernel.ticker = None;
        core.conversation.starting.clear();
        // Engines go first: a lane may be waiting for one. The lanes keep working meanwhile.
        let left = deadline.saturating_duration_since(Instant::now());
        let engines = core
            .server
            .engine
            .as_ref()
            .map_or_else(ShutdownReport::default, |engine| engine.registry().shutdown_and_drain(left));
        let terminals = core.workspace.pty.clone();
        let end_terminals = || terminals.as_ref().map_or(0, |pty| pty.shutdown(deadline));
        end_terminals();
        core.finish_lanes(deadline);
        let unwiped = core.finish_epoch_wipe(deadline);
        core.stop_lanes(deadline);
        // A lane may have opened one that was asked for before.
        let terminals = end_terminals();
        ShutdownReport {
            owned_children_remaining: engines.owned_children_remaining + terminals,
            // Asked again: what landed while another lane was waited for is confirmed too.
            unconfirmed_work: core.finish_lanes(deadline) + usize::from(unwiped),
            ..engines
        }
    }

    /// The runtime's redacted diagnostics.
    pub fn runtime_diagnostics(&self) -> Arc<RuntimeDiagnostics> {
        Arc::clone(&self.core.borrow().kernel.diagnostics)
    }

    /// The states of every instance of `kind`; empty while nothing ever asked for one.
    pub fn resource_states(&self, kind: ResourceKind) -> Vec<RuntimeState> {
        self.core.borrow().server.engine.as_ref().map(|engine| engine.registry().states(kind)).unwrap_or_default()
    }

    /// What reading and reusing the capability snapshot cost so far.
    pub fn capability_counters(&self) -> CacheCounters {
        self.core.borrow().extensions.capabilities.counters()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::CanonicalDirectory;
    use codepuppy_platform::{InstanceClaim, claim_root};
    use codepuppy_ui::host::Env;

    use crate::HostEnvironment;
    use crate::bootstrap::{LaunchMode, LaunchOptions, application, claim_data_root};
    use crate::windows::WINDOW_SIZE;

    /// What the program makes of a data root once it has it, at its start or in the place of a process that
    /// stood still.
    #[test]
    fn the_application_opens_in_the_folder_of_its_launch_with_every_link() {
        let name = HostEnvironment::system(|_| None).ids.mint_request_id().unwrap();
        let root = std::env::temp_dir().join(format!("cp-application-{}", name.as_str()));
        let project = root.with_extension("project");
        let options = LaunchOptions {
            mode: LaunchMode::Window,
            data_root: Some(root.clone()),
            workspace: Some(project.clone()),
            deep_links: vec![String::from("codepuppy://settings?section=memory")],
        };
        let InstanceClaim::First(instance) = claim_data_root(&options).unwrap() else { panic!("nobody runs there") };
        let later = [String::from("codepuppy://chat?prompt=hi"), String::from("codepuppy://chat/../etc")];
        // Nothing is drawn, so nothing of this computer is used.
        let runtime =
            application(&options, &later, instance).unwrap().headless_runtime(WINDOW_SIZE, Env::new(false, 2.0));
        let host = runtime.state.host();
        assert_eq!(host.pending_deep_links(), 2, "a refused link takes no other with it");
        let project = CanonicalDirectory::new(project.to_string_lossy().into_owned()).unwrap();
        assert_eq!(host.core.borrow().workspace.default_directory, Some(project));
        drop(runtime);
        // The place stays taken until the process has ended.
        assert!(claim_root(&root).unwrap().is_none());
    }
}
