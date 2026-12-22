//! The staged start and the end of a host (ADR-059, design §4.9 RT-01 to RT-03, RT-13).
//!
//! ```text
//! L0/L1  settings document, engine facts of the last run, window, first frame, input
//! L2     stored sign-in → pending cloud runs     automations     extensions ledger, metadata index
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
use codepuppy_storage::CredentialFileStore;

use super::*;
use crate::runtime::{CacheCounters, ResourceKind, ShutdownReport};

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

/// What a staged start still has to restore.
pub(super) struct StagedStart {
    order: StartOrder,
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

    /// Whether a part is still to be read. The cloud runs follow the sign-in by themselves.
    const fn is_due(&self) -> bool {
        self.schedule_due || self.extensions_due || self.account_due.is_some()
    }

    pub(super) const fn take_account(&mut self) -> Option<CredentialFileStore> {
        self.account_due.take()
    }

    pub(super) fn account_due(&mut self, credentials: CredentialFileStore) {
        self.account_due = Some(credentials);
    }

    pub(super) const fn account_restored(&mut self) {
        self.account_known = true;
    }
}

impl HostCore {
    /// Notes that `part` of L2 is being restored, and why.
    pub(super) fn note_restore(&self, part: &'static str) {
        self.diagnostics.enter_phase(StartupPhase::L2);
        let (policy, reason) = self.start.trigger;
        let Ok(trigger) = self.ids.mint_request_id() else { return };
        if let Ok(record) = ActivationRecord::new(policy, reason, LifecycleScope::Application, trigger, part) {
            self.diagnostics.record_service(record);
        }
    }

    /// Queues the parts work of `lane` depends on ahead of it. A lane that cannot take them cannot
    /// take the work either.
    pub(super) fn restore_before(&mut self, lane: LaneName) -> Result<(), TaskSubmitError> {
        match lane {
            LaneName::Host => {
                self.restore_schedule()?;
                self.restore_extensions()
            }
            LaneName::Account => self.restore_account(),
            LaneName::Prompt | LaneName::Control | LaneName::Cloud | LaneName::Engine => Ok(()),
        }
    }

    /// Reads the automations and reconciles unfinished runs read-only, on the host lane.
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
        let (ids, clock) = (Arc::clone(&self.ids), Arc::clone(&self.clock));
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
        let host = Arc::clone(&self.extensions.host);
        let (source, snapshot) = (self.extensions.source.clone(), self.extensions.runtime_snapshot.clone());
        let (generation, clock) = (self.server.engine_generation, Arc::clone(&self.clock));
        move || {
            let opened = ExtensionsHost::open(source.open(), snapshot, generation, clock.as_ref());
            let view = opened.view();
            *host.lock().unwrap_or_else(PoisonError::into_inner) = opened;
            view
        }
    }

    /// Reads the pending cloud runs once the account they belong to is known.
    pub(super) fn restore_cloud(&mut self) {
        if !self.start.cloud_due || !self.start.account_known {
            return;
        }
        let epoch = self.account.published_epoch;
        let restore = self.cloud.restore(Arc::clone(&self.ids), Arc::clone(&self.clock), epoch);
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
        if self.timeline.elapsed_nanos(StartupMilestone::FirstFrame).is_none() {
            return;
        }
        if self.start.is_due() {
            // A part a lane refuses stays due.
            self.restore_account().ok();
            self.restore_schedule().ok();
            self.restore_extensions().ok();
        }
        self.restore_cloud();
    }

    /// The parts of the host lane, restored here when the lane cannot take them. Off the frame only.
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

    /// Waits until everything the start restores is there. Off the frame only.
    pub(super) fn finish_start(&mut self) {
        if !self.start.is_staged() {
            return;
        }
        self.finish_jobs();
        self.restore_account().ok();
        let ended = self.accounts.finish();
        self.absorb_jobs(ended);
        self.restore_cloud();
        let ended = self.clouds.finish();
        self.absorb_jobs(ended);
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
        let ended = core.tasks.finish();
        core.absorb_jobs(ended);
        let scheduled = core.automations().has_enabled_schedule();
        if scheduled {
            core.finish_jobs();
            core.start.resumed.insert(plan.id.clone(), plan.revision);
        }
        core.start.trigger = drawn;
        if scheduled { BackgroundResume::Resumed } else { BackgroundResume::NothingScheduled }
    }

    /// Ends the host's background work: settings and memory writes land, waiting requests are told,
    /// engines this process started stop and others are only disconnected, then the lanes finish
    /// what they hold. Work that is not done when the time runs out is left.
    pub fn shutdown(&self, within: Duration) -> ShutdownReport {
        let deadline = Instant::now() + within;
        self.flush_settings();
        self.flush_memory();
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        core.server.starting.clear();
        // Engines go first: a lane may be waiting for one.
        let report = core
            .server
            .engine
            .as_ref()
            .map_or_else(ShutdownReport::default, |engine| engine.registry().shutdown_and_drain(within));
        for lane in [LaneName::Host, LaneName::Prompt, LaneName::Control, LaneName::Account, LaneName::Engine] {
            let left = deadline.saturating_duration_since(Instant::now());
            let ended = core.lane(lane).finish_within(left);
            core.absorb_jobs(ended);
        }
        report
    }

    /// The runtime's redacted diagnostics.
    pub fn runtime_diagnostics(&self) -> Arc<RuntimeDiagnostics> {
        Arc::clone(&self.core.borrow().diagnostics)
    }

    /// The states of every instance of `kind`; empty while nothing ever asked for one.
    pub fn resource_states(&self, kind: ResourceKind) -> Vec<RuntimeState> {
        self.core.borrow().server.engine.as_ref().map(|engine| engine.registry().states(kind)).unwrap_or_default()
    }

    /// What reading and reusing the capability snapshot cost so far.
    pub fn capability_counters(&self) -> CacheCounters {
        self.core.borrow().capabilities.counters()
    }
}
