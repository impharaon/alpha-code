//! Updates of the application, as the user sees them. Where one is and what comes next is the updates' own to say
//! ([`UpdateCourse`]); here its steps are taken on their lane. A check the user asked for says in their window what
//! it came to, the others only show a release that is there.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub use codepuppy_platform::system::app_update::UpdateState;
use codepuppy_platform::system::app_update::{
    AfterHandOver, AppUpdatePort, FailedInstallation, Found, OfferedRelease, UpdateCourse, UpdateStep, look_for_newer,
    put_in_place,
};

use super::super::receipts::{Effects, Job, Settle, Standing};
use super::*;

/// The download that is on its way.
#[derive(Default)]
struct Download {
    /// How many bytes are there.
    there: AtomicU64,
    stops: AtomicBool,
}

pub(in crate::application) struct Updates {
    port: Option<Arc<dyn AppUpdatePort>>,
    course: UpdateCourse,
    download: Arc<Download>,
}

impl Updates {
    pub(super) fn new(port: Option<Arc<dyn AppUpdatePort>>) -> Self {
        Self { course: UpdateCourse::new(port.is_some()), port, download: Arc::default() }
    }

    pub(in crate::application) const fn state(&self) -> &UpdateState {
        self.course.state()
    }

    /// The application quits: what is there of a download stays, and the next run goes on with it.
    pub(in crate::application) fn stop(&self) {
        self.download.stops.store(true, Ordering::Release);
    }
}

impl HostCore {
    /// The user asks in `window` whether there is a newer release.
    pub(in crate::application) fn ask_for_updates(&mut self, window: WindowId) -> Result<(), HostError> {
        if !self.system.updates.course.is_replaced() {
            return Err(HostError::OperationRefused(Message::UpdateUnsupported));
        }
        self.own::<SystemScope>().listen(window);
        if let Some(step) = self.system.updates.course.ask() {
            // Where the lane takes none now, the next one comes by itself.
            self.take_update_step(step, Some(window)).ok();
        }
        Ok(())
    }

    /// The user wants the release that is ready put in place, and says so in `window`.
    pub(in crate::application) fn install_update(&mut self, window: WindowId) -> Result<(), HostError> {
        if !matches!(self.system.updates.state(), UpdateState::Ready { .. }) {
            return Ok(());
        }
        self.own::<SystemScope>().clear_quit();
        match self.system.updates.course.install(window) {
            Some(step @ UpdateStep::PutInPlace { .. }) => self.take_update_step(step, Some(window)),
            looks => {
                self.look_and_install(window, looks);
                Ok(())
            }
        }
    }

    /// Takes `step`, which looks for the newest release: it is put in place then, as the user of `window` wants it.
    fn look_and_install(&mut self, window: WindowId, step: Option<UpdateStep>) {
        self.own::<SystemScope>().listen(window);
        if let Some(step) = step {
            self.take_update_step(step, Some(window)).ok();
        }
    }

    /// The release that was to be put in place for the user of `window` is not on the disk any more.
    pub(super) fn install_newest(&mut self, window: WindowId) {
        let step = self.system.updates.course.want_newest(window);
        self.look_and_install(window, step);
    }

    /// Looks for what is due, and how far a download is. Returns whether a window looks different now.
    pub(in crate::application) fn follow_updates(&mut self) -> bool {
        let is_drawn = self.kernel.timeline.elapsed_nanos(StartupMilestone::FirstFrame).is_some();
        if !is_drawn || self.kernel.has_ended {
            return false;
        }
        self.read_last_version();
        self.read_welcome();
        if let Some(step) = self.system.updates.course.due(self.kernel.clock.monotonic()) {
            self.take_update_step(step, None).ok();
            return false;
        }
        let there = self.system.updates.download.there.load(Ordering::Acquire);
        let changed = self.system.updates.course.has_fetched(there);
        if changed {
            self.kernel.redraw();
        }
        changed
    }

    /// Takes `step`, which the user may have asked for in the window `asked`.
    fn take_update_step(&mut self, step: UpdateStep, asked: Option<WindowId>) -> Result<(), HostError> {
        let now = self.kernel.clock.monotonic();
        let Some(job) = self.system.updates.job(step.clone(), asked, now, &self.kernel.diagnostics) else {
            return Ok(());
        };
        self.submit(job)?;
        let is_look = step == UpdateStep::LookWhatWasLeft;
        if self.system.updates.course.begin(step, asked.is_some(), now) {
            self.own::<SystemScope>().check_begins();
        }
        if !is_look {
            self.kernel.redraw();
        }
        Ok(())
    }
}

impl DesktopHost {
    /// Where the update of the application is.
    pub fn update_state(&self) -> UpdateState {
        self.core.borrow().system.updates.state().clone()
    }

    /// The version of the application that runs.
    pub fn version(&self) -> String {
        self.core.borrow().system.news.version().to_owned()
    }
}

impl Updates {
    /// `step` as its lane takes it, which `asked` hears of; `None` where nothing is replaced.
    fn job(
        &self,
        step: UpdateStep,
        asked: Option<WindowId>,
        now: MonotonicInstant,
        diagnostics: &Arc<RuntimeDiagnostics>,
    ) -> Option<Job<SystemScope>> {
        let (port, diagnostics) = (self.port.clone()?, Arc::clone(diagnostics));
        let job = match step {
            UpdateStep::LookWhatWasLeft => Job::on(LaneName::Update, look_what_was_left(port, diagnostics, now)),
            UpdateStep::Check => Job::on(LaneName::Update, check(port, diagnostics, asked.is_some())).asked_in(asked),
            follows => return self.next_job(follows),
        };
        Some(job.within(&[]).lost_untold().if_lost(lost))
    }

    /// [`Self::job`] of a step that may follow from how another one ended.
    fn next_job(&self, step: UpdateStep) -> Option<Job<SystemScope>> {
        let port = self.port.clone()?;
        let job = match step {
            UpdateStep::Fetch(release) => {
                self.download.there.store(0, Ordering::Release);
                Job::on(LaneName::Update, fetch(port, *release, Arc::clone(&self.download))).lost_untold()
            }
            UpdateStep::PutInPlace { version, window } => {
                Job::on(LaneName::Update, hand_over(port, version, window)).asked_in(window)
            }
            UpdateStep::LookWhatWasLeft | UpdateStep::Check => return None,
        };
        Some(job.within(&[]).if_lost(lost))
    }
}

/// The worker of a step ended first.
fn lost(own: &mut Own<'_, SystemScope>, _: Standing, _: &mut Effects) {
    own.check_ends();
    own.updates.course.lost();
}

/// Reads what an earlier run left.
fn look_what_was_left(
    port: Arc<dyn AppUpdatePort>,
    diagnostics: Arc<RuntimeDiagnostics>,
    now: MonotonicInstant,
) -> impl FnOnce() -> Settle<SystemScope> + Send {
    move || {
        let (failed, ready) = (port.take_failed_installation(), port.prepared());
        if let Some(FailedInstallation { version, how }) = &failed {
            diagnostics.note(|| format!("update: {version} was not put in place: {how:?}"));
        }
        Box::new(move |own, _, _| {
            own.updates.course.found_left(failed.is_some(), ready.map(|version| version.as_str().to_owned()), now);
            if failed.is_some() {
                own.all_listen();
            }
            None
        })
    }
}

/// Looks for a newer release, which somebody may have asked for.
fn check(
    port: Arc<dyn AppUpdatePort>,
    diagnostics: Arc<RuntimeDiagnostics>,
    is_asked: bool,
) -> impl FnOnce() -> Settle<SystemScope> + Send {
    move || {
        let found = look_for_newer(port.as_ref());
        diagnostics.note(|| match &found {
            Ok(Found::Nothing) => String::from("update: this is the newest release"),
            Ok(Found::Ready(release)) => format!("update: {} is ready", release.version.as_str()),
            Ok(Found::Newer(release)) => format!("update: {} is there", release.version.as_str()),
            Err(failure) => format!("update: {failure}"),
        });
        Box::new(move |own, _, effects| {
            own.check_ends();
            let next = own.updates.course.checked(found);
            own.go_on_with(next, effects).filter(|_| is_asked)
        })
    }
}

/// Fetches `release` and has it ready.
fn fetch(
    port: Arc<dyn AppUpdatePort>,
    release: OfferedRelease,
    download: Arc<Download>,
) -> impl FnOnce() -> Settle<SystemScope> + Send {
    move || {
        let fetched = port.prepare(&release, &mut |there| {
            download.there.store(there, Ordering::Release);
            !download.stops.load(Ordering::Acquire)
        });
        Box::new(move |own, _, effects| {
            let next = own.updates.course.fetched(&release, fetched);
            own.go_on_with(next, effects)
        })
    }
}

/// Hands `version` over to what puts it in place when the application has quit. `window` hears why not, unless
/// its files are gone: then it is fetched once more first.
fn hand_over(
    port: Arc<dyn AppUpdatePort>,
    version: String,
    window: WindowId,
) -> impl FnOnce() -> Settle<SystemScope> + Send {
    move || {
        let handed = put_in_place(port.as_ref(), &version);
        Box::new(move |own, _, effects| {
            let after = own.updates.course.handed_over(version, handed);
            if after == AfterHandOver::Quit {
                effects.settle(SystemEffect::Quit);
                return None;
            }
            own.clear_quit();
            match after {
                AfterHandOver::TellRefused => return Some(HostError::OperationRefused(Message::UpdateFailed)),
                AfterHandOver::FetchAgain => effects.settle(SystemEffect::InstallNewest(window)),
                // The title bar says so, as it does of a check.
                AfterHandOver::Quit | AfterHandOver::Nothing => {}
            }
            None
        })
    }
}

impl Own<'_, SystemScope> {
    /// `window` has seen what the check it asked for came to.
    pub(in crate::application) fn dismiss_update(&mut self, window: WindowId) {
        if let Some(own) = self.window(window) {
            own.listens = false;
        }
        self.redraw(window);
    }

    /// What the next check comes to is said in `window`: the user asks for it there.
    fn listen(&mut self, window: WindowId) {
        if let Some(own) = self.window(window) {
            (own.asked, own.listens) = (true, true);
        }
        self.redraw(window);
    }

    /// A check begins: the windows that asked for it say what it comes to, and nobody speaks of one nobody asked for.
    fn check_begins(&mut self) {
        for window in self.windows() {
            if let Some(own) = self.window(window) {
                own.listens = std::mem::take(&mut own.asked);
            }
        }
    }

    /// A check ended: it answered whoever asked while it was on its way.
    fn check_ends(&mut self) {
        for window in self.windows() {
            if let Some(own) = self.window(window) {
                own.asked = false;
            }
        }
    }

    /// The user had an earlier run put a release in place, and that failed: they are told, in every window.
    fn all_listen(&mut self) {
        for window in self.windows() {
            if let Some(own) = self.window(window) {
                own.listens = true;
            }
        }
    }

    /// Goes on with the step that follows from how one ended. Returns what whoever asked for that one is told besides.
    fn go_on_with(&mut self, next: Option<UpdateStep>, effects: &mut Effects) -> Option<HostError> {
        if let Some(job) = next.and_then(|next| self.updates.next_job(next)) {
            effects.go_on(job);
        }
        let is_replaced = self.updates.course.is_replaced();
        (!is_replaced).then_some(HostError::OperationRefused(Message::UpdateUnsupported))
    }
}
