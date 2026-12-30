//! The staged start and the end of a host (ADR-059, design §4.9 RT-01 to RT-03, RT-13).
//!
//! ```text
//! L0/L1  settings document, window, first frame, input
//! L2     models of the last run and custom endpoints     folders the windows open
//!        stored sign-in → pending cloud runs     automations     extensions ledger, metadata index
//! L3     the engine, once all of that was read     everything else when something needs it
//! ```
//!
//! L2 runs on the background lanes and only starts once the first frame is drawn, or when the
//! operating system resumes an existing schedule without a window. Each part is restored once,
//! whatever asked for it first. Work that needs a part queues it ahead of itself, so nothing ever
//! runs on state that was not read yet.
//!
//! All of it is the host's: what is due is of the start, what is read is of the use case it belongs to, and the order
//! in which they come and end is of neither.

use std::cell::Cell;
use std::time::{Duration, Instant};

use codepuppy_contracts::runtime::{
    ActivationPolicy, ActivationReason, ActivationRecord, LifecycleScope, RuntimeState, StartupPhase,
};
use codepuppy_platform::process::EndState;
use codepuppy_platform::system::scheduled_wake::wake_launch;
use codepuppy_storage::CredentialLook;

use super::*;
use crate::bootstrap::LaterLaunch;
use crate::composition::CompositionError;
use crate::composition::engine::{EngineAnswer, EngineDemand, EngineHold, EnginePoll, StartingEngine};
use crate::runtime::{DROP_GRACE, ResourceKind, ShutdownReport};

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

/// Why a process the system started without a window goes on or ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Woken {
    /// Everything that was due has ended.
    Done,
    /// The user started the application meanwhile: this is the process that opens its window.
    WindowAsked,
}

/// How long a wake stays for something due that does not start, as without a network. What is still due then
/// is made up for by the next wake or the next start.
pub(crate) const GIVES_UP_AFTER: Duration = Duration::from_secs(600);

/// Where the start of the engine nobody asked for yet stands.
enum WarmUp {
    Over,
    Due,
    /// Once what a sign-in has fetched is there: an engine started before would be of no use after it.
    DueAfterSignIn,
    Starting(StartingEngine),
}

/// What a staged start still has to restore.
pub(super) struct StagedStart {
    order: StartOrder,
    models_due: bool,
    layout_due: bool,
    schedule_due: bool,
    extensions_due: bool,
    /// The looks at the stored sign-in: the first one restores it, a later one what could not be read by then.
    pub(super) sign_in: CredentialLook,
    /// The sign-in is restored; the cloud runs are read under its epoch.
    account_known: bool,
    cloud_due: bool,
    warm_up: WarmUp,
    kept_due: bool,
    /// Why the parts are restored: a drawn frame, or a resumed schedule.
    trigger: (ActivationPolicy, ActivationReason),
    /// The latest revision of each background plan that was resumed.
    resumed: BTreeMap<String, u64>,
}

impl StagedStart {
    pub(super) fn new(order: StartOrder, sign_in: CredentialLook) -> Self {
        let staged = order == StartOrder::AfterFirstFrame;
        Self {
            order,
            models_due: staged,
            layout_due: staged,
            schedule_due: staged,
            extensions_due: staged,
            sign_in,
            account_known: !staged,
            cloud_due: staged,
            warm_up: if staged { WarmUp::Due } else { WarmUp::Over },
            kept_due: staged,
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
        self.models_due
            || self.layout_due
            || self.schedule_due
            || self.extensions_due
            || self.kept_due
            || !self.account_known && !self.sign_in.is_under_way()
    }

    /// Whether it was read who is signed in.
    pub(super) const fn account_known(&self) -> bool {
        self.account_known
    }

    pub(super) const fn account_restored(&mut self) {
        self.account_known = true;
    }

    /// Whether an engine starts that nobody asked for yet.
    pub(super) const fn is_warming_up(&self) -> bool {
        matches!(self.warm_up, WarmUp::Starting(_))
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
            LaneName::Request(_)
            | LaneName::Decision
            | LaneName::Prompt
            | LaneName::Command(_)
            | LaneName::Control
            | LaneName::Renewal
            | LaneName::Cloud
            | LaneName::Files
            | LaneName::Slides
            | LaneName::Folder
            | LaneName::Terminal
            | LaneName::Engine
            | LaneName::ConnectorSignIn
            | LaneName::ExtensionIo
            | LaneName::ExtensionCall
            | LaneName::Source(_)
            | LaneName::Models
            | LaneName::Update => Ok(()),
        }
    }

    /// Reads the custom endpoint document on the host lane. What an engine registers follows once it is known
    /// who is signed in ([`Self::look_up_registration`]).
    fn restore_models(&mut self) -> Result<(), TaskSubmitError> {
        if !self.start.models_due {
            return Ok(());
        }
        self.read_stored_endpoints()?;
        self.start.models_due = false;
        self.note_restore("model-catalog");
        Ok(())
    }

    /// Queues the restore of the stored models, which a start without a window leaves alone until a run is due.
    /// Returns whether it did.
    pub(super) fn look_which_models_there_are(&mut self) -> bool {
        self.start.models_due && self.restore_models().is_ok()
    }

    /// Reads how the windows were arranged, on the host lane.
    fn restore_layout(&mut self) -> Result<(), TaskSubmitError> {
        if !self.start.layout_due {
            return Ok(());
        }
        self.read_arrangement()?;
        self.start.layout_due = false;
        self.note_restore("window-layout");
        Ok(())
    }

    /// Reads what was typed and not sent or not saved before, on the host lane.
    fn restore_kept(&mut self) -> Result<(), TaskSubmitError> {
        if self.start.kept_due {
            self.read_kept()?;
            self.start.kept_due = false;
        }
        Ok(())
    }

    /// Waits until the custom endpoint document was read. Off the frame only.
    pub(super) fn finish_endpoints(&mut self) -> Result<(), TaskSubmitError> {
        self.restore_models()?;
        if self.models.custom_list() == CustomListState::NotRead {
            let ended = self.kernel.lanes.host.finish();
            self.absorb_jobs(ended);
        }
        Ok(())
    }

    /// Waits until what is stored about models is known, which takes knowing who is signed in. Off the frame
    /// only.
    pub(super) fn finish_models(&mut self) -> Result<(), TaskSubmitError> {
        self.finish_endpoints()?;
        if !self.models.is_known() {
            self.restore_account()?;
            for lane in [LaneName::Account, LaneName::Host] {
                let ended = self.kernel.lane(lane).finish();
                self.absorb_jobs(ended);
            }
        }
        Ok(())
    }

    /// Reads the automations and reconciles unfinished runs read-only, on the automation lane.
    fn restore_schedule(&mut self) -> Result<(), TaskSubmitError> {
        if !self.start.schedule_due {
            return Ok(());
        }
        self.open_stored_automations()?;
        self.start.schedule_due = false;
        self.note_restore("scheduler");
        Ok(())
    }

    /// Opens the extensions ledger, recovers it and publishes the runtime snapshot, on the host lane.
    fn restore_extensions(&mut self) -> Result<(), TaskSubmitError> {
        if !self.start.extensions_due {
            return Ok(());
        }
        self.open_stored_extensions()?;
        self.start.extensions_due = false;
        self.note_restore("sqlite");
        Ok(())
    }

    /// Reads the pending cloud runs once the account they belong to is known.
    pub(super) fn restore_cloud(&mut self) {
        if !self.start.cloud_due || !self.start.account_known {
            return;
        }
        // A lane that cannot take it now is offered it again on the next poll.
        if self.read_cloud_runs().is_ok() {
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
            // A part a lane refuses stays due. What a page is waiting for goes first: its text and the models.
            self.restore_kept().ok();
            self.restore_models().ok();
            self.restore_layout().ok();
            self.restore_schedule().ok();
            self.restore_extensions().ok();
        }
        self.restore_account().ok();
        self.restore_cloud();
        self.start_warm_up();
    }

    /// Starts the engine as soon as it is known what it starts with: the projects and chats come from it, and
    /// the first message finds it running. It signs nobody in, asks no model and takes no lane away from what
    /// the user does, whose own work joins the same start.
    fn start_warm_up(&mut self) {
        let is_due = match self.start.warm_up {
            WarmUp::Due => true,
            WarmUp::DueAfterSignIn => !self.kernel.is_fetching(),
            WarmUp::Over | WarmUp::Starting(_) => false,
        };
        let is_known = !self.start.is_due() && self.start.account_known && self.models.is_known();
        if !is_due || !is_known || self.may_begin().is_err() {
            return;
        }
        self.start.warm_up = WarmUp::Over;
        let Some(engine) = self.server.engine().cloned() else { return };
        self.server.chats_are_due();
        match engine.request(LeaseOwner::Application, EngineDemand::PREWARM) {
            Ok(EngineAnswer::Ready(held)) => drop(EngineHold::new(engine, held)),
            Ok(EngineAnswer::Starting(starting)) => self.start.warm_up = WarmUp::Starting(starting),
            Err(_) => self.chats_unlisted(None),
        }
    }

    /// The engine ended for one that is to take its place, which starts as soon as it is gone. What asks for an
    /// engine meanwhile joins that start.
    pub(super) fn start_next_engine(&mut self) {
        if matches!(self.start.warm_up, WarmUp::Over) {
            self.start.warm_up = WarmUp::Due;
            self.start_warm_up();
        }
    }

    /// Only an engine can say what became of something in `chat`. Once the start is over one comes by itself as after a
    /// loss, with the same pauses, and after the last of them with a press on the page.
    pub(super) fn chat_waits_for_engine(&mut self, chat: Option<SessionId>) {
        if let (WarmUp::Over, Some(engine)) = (&self.start.warm_up, self.server.engine()) {
            engine.left_a_chat();
            self.server.leaves_open(chat);
        }
    }

    /// The engine that was warmed up is of no use any more, and nobody said yet which chats there are: the
    /// next one is warmed up as the first was.
    pub(super) fn warm_up_again(&mut self) {
        let next = if self.start.is_staged() { WarmUp::DueAfterSignIn } else { WarmUp::Over };
        if let WarmUp::Starting(starting) = std::mem::replace(&mut self.start.warm_up, next)
            && let Some(engine) = self.server.engine()
        {
            engine.cancel(&starting);
        }
    }

    /// Lets go of the engine that was warmed up once it runs. No window is told when it does not, which the
    /// list of the chats says.
    pub(super) fn follow_warm_up(&mut self, engine: &Arc<LazyEngine>) {
        let WarmUp::Starting(starting) = &self.start.warm_up else { return };
        let answer = engine.poll(starting);
        self.warmed_up(engine, answer);
    }

    /// Waits for the engine that is warmed up. Off the frame only.
    pub(super) fn finish_warm_up(&mut self) {
        let Some(engine) = self.server.engine().cloned() else { return };
        let WarmUp::Starting(starting) = &self.start.warm_up else { return };
        let answer = engine.wait(starting).map_or_else(EnginePoll::Failed, EnginePoll::Ready);
        self.warmed_up(&engine, answer);
        self.follow_engine();
    }

    fn warmed_up(&mut self, engine: &Arc<LazyEngine>, answer: EnginePoll) {
        match answer {
            EnginePoll::Starting => return,
            EnginePoll::Ready(held) => drop(EngineHold::new(Arc::clone(engine), held)),
            EnginePoll::Failed(_) => self.chats_unlisted(None),
        }
        self.start.warm_up = WarmUp::Over;
        self.kernel.redraw();
    }

    /// Both ledgers, restored here when their lanes cannot take them. Off the frame only.
    pub(super) fn finish_ledgers(&mut self) {
        self.restore_schedule().ok();
        self.restore_extensions().ok();
        if self.start.schedule_due {
            self.start.schedule_due = false;
            self.automation.open_here();
        }
        if self.start.extensions_due {
            self.start.extensions_due = false;
            self.extensions.open_here();
        }
    }

    /// Applies what every lane finishes by `deadline`.
    fn finish_lanes(&mut self, deadline: Instant) {
        self.finish_settings_until(deadline);
        for lane in LaneName::all().filter(|lane| !lane.is_left()) {
            let ended = self.kernel.lane(lane).finish_until(deadline);
            self.absorb_jobs(ended);
        }
    }

    /// Settles what the stopped lanes have left, each job by the rule of its use case: what was begun and
    /// did not come back as unknown, what was not as not carried out. No job is without an end after this.
    fn end_lanes(&mut self) -> LeftWork {
        self.kernel.has_ended = true;
        let mut left = LeftWork::default();
        self.end_settings(&mut left);
        let waiting = self.kernel.look_ups.end();
        left.count(&waiting);
        self.absorb_jobs(waiting);
        for lane in LaneName::all() {
            let ended = self.kernel.lane(lane).end();
            left.count(&ended);
            self.absorb_jobs(ended);
        }
        left
    }

    /// Ends every background worker, all of them by `deadline`. One that does not return is left
    /// behind. Returns how many of those worked beside the lanes.
    fn stop_lanes(&mut self, deadline: Instant) -> usize {
        // None accepts anything more before the first is waited for, so they end side by side.
        self.kernel.crew.close();
        self.settings.close();
        for lane in LaneName::all() {
            self.kernel.lane(lane).close();
        }
        self.settings.stop_until(deadline);
        for lane in LaneName::all() {
            // Whatever an update is at, the next start goes on from there.
            let soon = deadline.min(Instant::now() + DROP_GRACE);
            self.kernel.lane(lane).stop_until(if lane.is_left() { soon } else { deadline });
        }
        self.kernel.crew.stop_until(deadline)
    }

    /// Waits until everything the start restores is there. Off the frame only.
    pub(super) fn finish_start(&mut self) {
        if !self.start.is_staged() {
            return;
        }
        self.restore_kept().ok();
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
        let is_warm_up_due = matches!(core.start.warm_up, WarmUp::Due | WarmUp::DueAfterSignIn);
        !core.start.is_due() && !core.start.cloud_due && !is_warm_up_due
    }

    /// Resumes an existing background schedule without a window: the automations and the extensions
    /// ledger are restored and nothing else, no credentials, no models, no cloud and no page. A run that is due
    /// has the sign-in and the models restored before its engine starts. Each revision of a plan is resumed
    /// once. Never called from a frame.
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
        if std::mem::take(&mut core.start.schedule_due) {
            // The lane did not take it, and it may be all this process is there for.
            core.automation.open_here();
        }
        let scheduled = core.automation.has_schedule();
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
            // Whoever has something for this thread wakes it.
            std::thread::park_timeout(if self.pending_background_jobs() == 0 { IDLE_TICK } else { BUSY_TICK });
        }
        resumed
    }

    /// Does what is due in a process the system started for that alone, without a window, and says whether a
    /// window is asked for by then. It ends nothing: [`Self::shutdown`] does.
    pub fn run_woken(&self) -> Woken {
        let itself = std::thread::current();
        self.wake_on_launch(move || itself.unpark());
        let clock = Arc::clone(&self.core.borrow().kernel.clock);
        // When the last run was on its way.
        let worked = Cell::new(clock.monotonic());
        let is_over = || {
            if self.keep_launches() {
                return true;
            }
            let core = self.core.borrow();
            let view = core.automation.view();
            if view.has_unfinished() {
                worked.set(clock.monotonic());
            }
            let waited = u128::from(clock.monotonic().saturating_elapsed_since(worked.get()));
            let rests = view.is_at_rest(clock.as_ref()) || waited >= GIVES_UP_AFTER.as_nanos();
            drop(core);
            rests && self.pending_background_jobs() == 0
        };
        let plan = BackgroundPlan { id: String::from("wake"), revision: 1 };
        self.run_background_schedule(&plan, is_over);
        if self.keep_launches() { Woken::WindowAsked } else { Woken::Done }
    }

    /// Keeps the launches that arrived for the window that takes them. Whether there are any.
    fn keep_launches(&self) -> bool {
        let arrived = self.later_launches();
        let mut core = self.core.borrow_mut();
        core.kernel.kept_launches.extend(arrived);
        !core.kernel.kept_launches.is_empty()
    }

    /// Has this host take the launches that reach `instance`, the place of this process on its data root.
    /// It keeps that place until it has gone. The place on another data root is no leave to write here, so
    /// it is refused, and free again with that.
    pub fn answer_launches(&self, instance: RunningInstance) -> Result<(), CompositionError> {
        let mut core = self.core.borrow_mut();
        if !instance.ownership().is_of(core.data_clear.root()) {
            return Err(CompositionError::OtherDataRoot);
        }
        core.kernel.instance = Some(instance);
        Ok(())
    }

    /// Has `wake` called, on any thread, when a later launch has arrived.
    pub(crate) fn wake_on_launch(&self, wake: impl Fn() + Send + Sync + 'static) {
        let core = self.core.borrow();
        let wake = Arc::new(wake);
        if let Some(notices) = core.system.notices() {
            let wake = Arc::clone(&wake);
            notices.clicks.on_click(move || wake());
        }
        if let Some(instance) = &core.kernel.instance {
            instance.on_launch(move || wake());
        }
    }

    /// Has `work` done beside the lanes ([`crate::runtime::Crew`]). Returns whether somebody is at it.
    pub(crate) fn beside(&self, work: impl FnOnce() + Send + 'static) -> bool {
        self.core.borrow().kernel.crew.begin(work, |_| ())
    }

    /// Has `wake` called, on any thread, when a lane has finished something or a terminal has output: a
    /// window nobody touches draws nothing by itself.
    pub(crate) fn wake_on_news(&self, wake: impl Fn() + Send + Sync + 'static) {
        let core = self.core.borrow();
        core.kernel.waker.wakes(wake);
        if let Some(pty) = core.workspace.terminals() {
            let waker = core.kernel.waker.clone();
            pty.wake_on_output(Arc::new(move || waker.wake()));
        }
        if let Some(drawings) = core.workspace.drawings() {
            let waker = core.kernel.waker.clone();
            drawings.wake_on_news(Arc::new(move || waker.wake()));
        }
    }

    /// The later launches that arrived since the last look, in order, and the clicks on notices, each of
    /// which asks for what its link says. A wake of the system is none: what is due starts here, and nothing
    /// comes forward.
    pub(crate) fn later_launches(&self) -> Vec<LaterLaunch> {
        let (mut launches, arrived) = {
            let mut core = self.core.borrow_mut();
            let arrived = core.kernel.instance.as_ref().map(RunningInstance::take_launches);
            let mut launches = std::mem::take(&mut core.kernel.kept_launches);
            launches.extend(core.system.notices().map(|notices| notices.clicks.take()).unwrap_or_default());
            (launches, arrived.unwrap_or_default())
        };
        for arrived in arrived {
            if arrived.launch == wake_launch() {
                self.on_system_wake();
                arrived.receipt.acted();
            } else {
                launches.push(LaterLaunch::from(arrived));
            }
        }
        launches
    }

    /// Ends the host's background work: later launches are not taken any more, waiting requests are told,
    /// engines and terminals this process started stop and other engines are only disconnected, settings
    /// and memory writes land and the lanes finish what they hold. All of it shares the one deadline
    /// `within` from now. What is not done by then is never waited for: work that was not begun never is,
    /// what was begun is left behind, and either has its end where its use case keeps it.
    pub fn shutdown(&self, within: Duration) -> ShutdownReport {
        let deadline = Instant::now() + within;
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        // What of the approvals could not be settled so far is tried once more: the next run knows only what is on the disk.
        if core.may_begin().is_ok() {
            core.settle_leftovers();
        }
        core.kernel.is_ending = true;
        // A launch from now on waits for the end of this process and runs after it.
        if let Some(instance) = &core.kernel.instance {
            instance.close();
        }
        // Nothing due starts any more, and what waits for somebody outside waits no longer.
        core.kernel.ticker = None;
        core.kernel.crew.close();
        core.system.updates().stop();
        core.runtimes.stop();
        core.take_back_sends(|_| true);
        core.own::<ConversationScope>().put_comments_down();
        core.kept_is_due();
        core.store_kept();
        // Engines go first: a lane may be waiting for one. The lanes keep working meanwhile.
        let left = deadline.saturating_duration_since(Instant::now());
        let engines = core
            .server
            .engine()
            .map_or_else(ShutdownReport::default, |engine| engine.registry().shutdown_and_drain(left));
        let terminals = core.workspace.terminals().cloned();
        let end_terminals = || terminals.as_ref().map_or(0, |pty| pty.shutdown(deadline));
        end_terminals();
        core.finish_lanes(deadline);
        // What was changed last is told to the system as well: nobody is here when it is due. So is the user of
        // what ended last, and what the end of that work left unsent is written, too. So is what a write that was on its
        // way did not get onto the disk.
        core.kept_is_due();
        let is_late = core.tell_again() | core.keep_guide_left();
        if is_late | core.tell_when_to_wake() | core.tell_of_ended_runs() | core.store_kept() {
            core.finish_lanes(deadline);
        }
        let unwiped = core.finish_epoch_wipe(deadline);
        let beside = core.stop_lanes(deadline);
        // What was decided in an engine that ended earlier may still be on its way to the disk. That of one that ended now is
        // counted with it.
        let unwritten =
            core.server.engine().is_some_and(|engine| engine.decisions_written(deadline) != EndState::Ended);
        // A lane may have opened one that was asked for before.
        let terminals = end_terminals();
        let left = core.end_lanes();
        ShutdownReport {
            owned_children_remaining: engines.owned_children_remaining + terminals,
            unconfirmed_work: engines.unconfirmed_work.max(usize::from(unwritten))
                + left.unconfirmed
                + beside
                + usize::from(unwiped),
            work_not_begun: left.not_begun,
            ..engines
        }
    }

    /// The runtime's redacted diagnostics.
    pub fn runtime_diagnostics(&self) -> Arc<RuntimeDiagnostics> {
        Arc::clone(&self.core.borrow().kernel.diagnostics)
    }

    /// The states of every instance of `kind`; empty while nothing ever asked for one.
    pub fn resource_states(&self, kind: ResourceKind) -> Vec<RuntimeState> {
        self.core.borrow().server.engine().map(|engine| engine.registry().states(kind)).unwrap_or_default()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, mpsc};
    use std::time::{Duration, Instant};

    use codepuppy_contracts::entities::{AccountEpoch, CanonicalDirectory, EngineGeneration, ServerOwner};
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_platform::process::EndState;
    use codepuppy_platform::{InstanceClaim, claim_root};
    use codepuppy_ui::host::Env;

    use crate::HostEnvironment;
    use crate::bootstrap::{
        LaunchMode, LaunchOptions, application, claim_data_root, desktop_host, launch_config, run_at,
    };
    use crate::composition::CompositionError;
    use crate::composition::engine::{
        Aspect, EngineActivatorPort, EngineInstanceId, EngineRuntimePorts, EngineSite, EngineStart, LazyEngine,
    };
    use crate::runtime::resource_registry::DataRootKey;
    use crate::runtime::{StartFailure, StopReport};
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
        assert_eq!(host.core.borrow().workspace.first_folder(), Some((project, true)), "the user named it");
        drop(runtime);
        // The place stays taken until the process has ended.
        assert!(claim_root(&root).unwrap().is_none());
    }

    /// The proof of one data root says nothing about another: a host that took it would run automations and
    /// clear data where a second process may do the same.
    #[test]
    fn a_host_takes_no_place_but_the_one_on_its_own_data_root() {
        let name = HostEnvironment::system(|_| None).ids.mint_request_id().unwrap();
        let [own, other] =
            ["own", "other"].map(|which| std::env::temp_dir().join(format!("cp-place-{}-{which}", name.as_str())));
        let claim = |root: &std::path::Path| {
            let (mode, data_root) = (LaunchMode::Window, Some(root.to_path_buf()));
            let options = LaunchOptions { mode, data_root, workspace: None, deep_links: Vec::new() };
            let InstanceClaim::First(instance) = claim_data_root(&options).unwrap() else { panic!("it is taken") };
            instance
        };
        let host = desktop_host(&run_at(Some(&own)).unwrap(), None).unwrap();
        assert_eq!(host.answer_launches(claim(&other)), Err(CompositionError::OtherDataRoot));
        assert!(host.core.borrow().kernel.root_ownership().is_none(), "it goes by the place on another data root");
        assert!(claim_root(&other).unwrap().is_some(), "a place nobody goes by is still taken");
        host.answer_launches(claim(&own)).unwrap();
        assert!(host.core.borrow().kernel.root_ownership().is_some_and(|ownership| ownership.is_of(&own)));
    }

    /// What waits for somebody outside is told to end with the host, and waited for. Red where it has a thread nobody knows
    /// of: the host would be gone while it goes on. What does not end is said to be left.
    #[test]
    fn the_end_of_a_host_waits_for_what_is_done_beside_its_lanes() {
        let name = HostEnvironment::system(|_| None).ids.mint_request_id().unwrap();
        let open = |which: &str| {
            let root = std::env::temp_dir().join(format!("cp-beside-{}-{which}", name.as_str()));
            desktop_host(&run_at(Some(&root)).unwrap(), None).unwrap()
        };
        let host = open("rests");
        let (crew, has_ended) = (host.core.borrow().kernel.crew.clone(), Arc::new(AtomicBool::new(false)));
        let (rests, ends) = (crew.clone(), Arc::clone(&has_ended));
        let work = move || {
            // As whoever asks an engine once more after a while.
            while rests.rest(Duration::from_secs(60)) {}
            ends.store(true, Ordering::SeqCst);
        };
        assert!(host.beside(work));
        let report = host.shutdown(Duration::from_secs(30));
        assert!(has_ended.load(Ordering::SeqCst), "the host is gone before it");
        assert_eq!((report.unconfirmed_work, crew.at_work()), (0, 0));
        assert!(!host.beside(|| panic!("the host has ended")));

        let host = open("does-not-end");
        let (goes_on, waits) = mpsc::channel::<()>();
        let work = move || {
            waits.recv().ok();
        };
        assert!(host.beside(work));
        assert_eq!(host.shutdown(Duration::from_secs(1)).unconfirmed_work, 1);
        drop(goes_on);
    }

    /// Red where only the engine that ends with the host is asked: none runs here, and what was decided in an earlier one
    /// would be cut off on its way to the disk, and nobody would say so.
    #[test]
    fn the_end_of_a_host_names_what_is_still_written_for_an_engine_that_ended_before() {
        struct Writes(EndState);
        impl EngineActivatorPort for Writes {
            fn engine_owner(&self) -> ServerOwner {
                ServerOwner::Managed
            }
            fn activate_engine(&self, _: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
                Err(StartFailure::clean("not-asked-for"))
            }
            fn deactivate_engine(&self, _: EngineInstanceId, _: u32) -> StopReport {
                StopReport::Released
            }
            fn decisions_written(&self, _: Instant) -> EndState {
                self.0
            }
            fn disconnect_engine(&self, _: EngineInstanceId) {}
            fn is_behind(&self, _: EngineInstanceId, _: Aspect) -> bool {
                false
            }
        }

        let name = HostEnvironment::system(|_| None).ids.mint_request_id().unwrap();
        let left = |writes: EndState| {
            let root = std::env::temp_dir().join(format!("cp-decided-{}-{writes:?}", name.as_str()));
            let site = EngineSite {
                channel: BuildChannel::Dev,
                data_root: DataRootKey::of_path(&root),
                account_epoch: AccountEpoch::new(1),
                generation: EngineGeneration::new(1),
            };
            let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root).unwrap() };
            let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
            let mut environment = HostEnvironment::system(|_| None);
            let (clock, ids) = (environment.clock.clone(), environment.ids.clone());
            let engine = LazyEngine::new(Arc::new(Writes(writes)), site, clock, ids, environment.diagnostics.clone());
            environment.engine = Some(Arc::new(engine));
            let host = composition.desktop_host(launch_config(None).unwrap(), environment);
            host.shutdown(Duration::from_secs(30)).unconfirmed_work
        };
        assert_eq!([EndState::Ended, EndState::StillThere].map(left), [0, 1]);
    }
}
