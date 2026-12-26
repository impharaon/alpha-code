//! Updates of the application, as the released client has them (`packages/ui-mac/src/main/updater-controller.ts`):
//! after the first frame and every ten minutes from then on it looks for a newer release, fetches it by itself
//! and has it ready; the user says when it is put in place. A check the user asked for says in their window what
//! it came to, the others only show a release that is there.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use codepuppy_platform::system::SystemFailure;
use codepuppy_platform::system::app_update::{AppUpdatePort, FailedInstallation, OfferedRelease, UpdateFailure};

use super::super::receipts::{Effects, Job, Settle};
use super::*;

/// How long after a check the next one begins.
const EVERY_NANOS: u64 = 10 * 60 * 1_000_000_000;

/// Where the update of the application is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateState {
    /// This copy is not replaced: a development build, or a program that lies in no application.
    Disabled,
    Idle,
    Checking,
    Downloading {
        version: String,
        percent: u8,
    },
    Ready {
        version: String,
    },
    UpToDate,
    /// The application quits, and is opened again as `version`.
    Installing {
        version: String,
    },
    Failed,
}

/// The download that is on its way.
#[derive(Default)]
struct Download {
    /// How many bytes are there.
    there: AtomicU64,
    stops: AtomicBool,
}

pub(in crate::application) struct Updates {
    port: Option<Arc<dyn AppUpdatePort>>,
    state: UpdateState,
    /// It was read what an earlier run left: a release that is ready, or an installation that failed.
    has_looked: bool,
    /// Something of it is on its lane.
    is_busy: bool,
    /// When the last check began.
    checked_at: Option<MonotonicInstant>,
    /// The release that is ready is the newest one as far as this run knows. One an earlier run left is looked
    /// at once more before it is put in place.
    is_newest: bool,
    /// The window whose user wants it put in place as soon as that is known.
    installs: Option<WindowId>,
    /// It is fetched once more because its files were gone when it was to be put in place.
    is_fetched_again: bool,
    download: Arc<Download>,
    /// How large the release is that is being fetched.
    size: u64,
}

impl Updates {
    pub(super) fn new(port: Option<Arc<dyn AppUpdatePort>>) -> Self {
        Self {
            state: if port.is_some() { UpdateState::Idle } else { UpdateState::Disabled },
            port,
            has_looked: false,
            is_busy: false,
            checked_at: None,
            is_newest: false,
            installs: None,
            is_fetched_again: false,
            download: Arc::default(),
            size: 0,
        }
    }

    pub(in crate::application) const fn state(&self) -> &UpdateState {
        &self.state
    }

    /// The application quits: what is there of a download stays, and the next run goes on with it.
    pub(in crate::application) fn stop(&self) {
        self.download.stops.store(true, Ordering::Release);
    }
}

/// What a check found.
enum Found {
    Nothing,
    /// The newest release is ready to be put in place.
    Ready(OfferedRelease),
    Newer(OfferedRelease),
}

fn look_for_newer(port: &dyn AppUpdatePort) -> Result<Found, UpdateFailure> {
    Ok(match port.check()? {
        None => Found::Nothing,
        Some(release) if port.prepared().as_ref() == Some(&release.version) => Found::Ready(release),
        Some(release) => Found::Newer(release),
    })
}

impl HostCore {
    /// The user asks in `window` whether there is a newer release.
    pub(in crate::application) fn ask_for_updates(&mut self, window: WindowId) -> Result<(), HostError> {
        if self.system.updates.port.is_none() {
            return Err(HostError::OperationRefused(Message::UpdateUnsupported));
        }
        self.listen(window);
        // One that is on its way answers this, too, and a release that is ready is the answer.
        let updates = &self.system.updates;
        let is_answered = updates.is_newest && matches!(updates.state, UpdateState::Ready { .. });
        if !updates.is_busy && !is_answered {
            self.check_for_updates(Some(window));
        }
        Ok(())
    }

    /// The user wants the release that is ready put in place, and says so in `window`.
    pub(in crate::application) fn install_update(&mut self, window: WindowId) -> Result<(), HostError> {
        let UpdateState::Ready { version } = self.system.updates.state.clone() else { return Ok(()) };
        self.own::<SystemScope>().clear_quit();
        self.system.updates.is_fetched_again = false;
        if self.system.updates.is_newest && !self.system.updates.is_busy {
            let Some(port) = self.system.updates.port.clone() else { return Ok(()) };
            self.submit(put_in_place(port, version.clone(), window))?;
            (self.system.updates.is_busy, self.system.updates.state) = (true, UpdateState::Installing { version });
            self.kernel.redraw();
            return Ok(());
        }
        self.look_and_install(window);
        Ok(())
    }

    /// Looks for the newest release and puts it in place, as the user wants it in `window`.
    pub(in crate::application) fn look_and_install(&mut self, window: WindowId) {
        self.system.updates.installs = Some(window);
        self.listen(window);
        // One that is on its way goes on with it.
        if !self.system.updates.is_busy {
            self.check_for_updates(Some(window));
        }
    }

    /// `window` has seen what the check it asked for came to.
    pub(in crate::application) fn dismiss_update(&mut self, window: WindowId) {
        if let Some(own) = self.own::<SystemScope>().window(window) {
            own.listens = false;
        }
        self.windows.redraw(window);
    }

    fn listen(&mut self, window: WindowId) {
        if let Some(own) = self.own::<SystemScope>().window(window) {
            (own.asked, own.listens) = (true, true);
        }
        self.windows.redraw(window);
    }

    /// Looks for what is due, and how far a download is. Returns whether a window looks different now.
    pub(in crate::application) fn follow_updates(&mut self) -> bool {
        let is_drawn = self.kernel.timeline.elapsed_nanos(StartupMilestone::FirstFrame).is_some();
        if !is_drawn || self.kernel.has_ended {
            return false;
        }
        self.read_last_version();
        if self.system.updates.port.is_none() {
            return false;
        }
        if !self.system.updates.is_busy {
            if !self.system.updates.has_looked {
                self.look_what_was_left();
            } else if self.is_check_due() {
                self.check_for_updates(None);
            }
            return false;
        }
        let (there, size) = (self.system.updates.download.there.load(Ordering::Acquire), self.system.updates.size);
        let UpdateState::Downloading { percent, .. } = &mut self.system.updates.state else { return false };
        let now = u8::try_from(there.min(size).saturating_mul(100).checked_div(size).unwrap_or_default());
        let changed = now.is_ok_and(|now| std::mem::replace(percent, now) != now);
        if changed {
            self.kernel.redraw();
        }
        changed
    }

    fn is_check_due(&self) -> bool {
        let updates = &self.system.updates;
        let now = self.kernel.clock.monotonic();
        let is_due = updates.checked_at.is_none_or(|at| now.saturating_elapsed_since(at) >= EVERY_NANOS);
        is_due && !(updates.is_newest && matches!(updates.state, UpdateState::Ready { .. }))
    }

    /// Reads what an earlier run left.
    fn look_what_was_left(&mut self) {
        let Some(port) = self.system.updates.port.clone() else { return };
        let (now, diagnostics) = (self.kernel.clock.monotonic(), Arc::clone(&self.kernel.diagnostics));
        let look = move || -> Settle<SystemScope> {
            let (failed, ready) = (port.take_failed_installation(), port.prepared());
            if let Some(FailedInstallation { version, how }) = &failed {
                diagnostics.note(|| format!("update: {version} was not put in place: {how:?}"));
            }
            Box::new(move |own, _, _| {
                own.found_left(failed.is_some(), ready.map(|version| version.as_str().to_owned()), now);
                None
            })
        };
        let look = Job::on(LaneName::Update, look).within(&[]).lost_untold().if_lost(|own, _, _| own.lost());
        self.system.updates.is_busy = self.submit(look).is_ok();
    }

    /// Begins a check, which the user may have asked for in the window `asked`. While a release is ready the
    /// windows go on saying that, unless the user asked.
    fn check_for_updates(&mut self, asked: Option<WindowId>) {
        let Some(port) = self.system.updates.port.clone() else { return };
        let diagnostics = Arc::clone(&self.kernel.diagnostics);
        let look = move || -> Settle<SystemScope> {
            let found = look_for_newer(port.as_ref());
            diagnostics.note(|| match &found {
                Ok(Found::Nothing) => String::from("update: this is the newest release"),
                Ok(Found::Ready(release)) => format!("update: {} is ready", release.version.as_str()),
                Ok(Found::Newer(release)) => format!("update: {} is there", release.version.as_str()),
                Err(failure) => format!("update: {failure}"),
            });
            Box::new(move |own, _, effects| own.checked(found, effects).filter(|_| asked.is_some()))
        };
        let look = Job::on(LaneName::Update, look).asked_in(asked).within(&[]).lost_untold();
        if self.submit(look.if_lost(|own, _, _| own.lost())).is_err() {
            return;
        }
        let now = self.kernel.clock.monotonic();
        let updates = &mut self.system.updates;
        (updates.is_busy, updates.checked_at) = (true, Some(now));
        if asked.is_some() || !matches!(updates.state, UpdateState::Ready { .. }) {
            updates.state = UpdateState::Checking;
            // Whoever asked hears of this one, and nobody of one nobody asked for.
            self.own::<SystemScope>().check_begins();
        }
        self.kernel.redraw();
    }
}

impl DesktopHost {
    /// Where the update of the application is.
    pub fn update_state(&self) -> UpdateState {
        self.core.borrow().system.updates.state.clone()
    }

    /// The version of the application that runs.
    pub fn version(&self) -> String {
        self.core.borrow().system.news.version().to_owned()
    }
}

/// Hands `version` over to what puts it in place when the application has quit. `window` hears why not, unless
/// its files are gone: then it is fetched once more first.
fn put_in_place(port: Arc<dyn AppUpdatePort>, version: String, window: WindowId) -> Job<SystemScope> {
    let hand_over = move || -> Settle<SystemScope> {
        let handed = port.install_after_quit();
        let is_there = handed.is_ok() || port.prepared().is_some_and(|ready| ready.as_str() == version);
        Box::new(move |own, _, effects| {
            own.updates.is_busy = false;
            if handed.is_ok() {
                effects.settle(SystemEffect::Quit);
                return None;
            }
            own.clear_quit();
            if is_there {
                own.updates.state = UpdateState::Ready { version };
                return Some(HostError::OperationRefused(Message::UpdateFailed));
            }
            own.updates.is_newest = false;
            if std::mem::replace(&mut own.updates.is_fetched_again, true) {
                // The title bar says so, as it does of a check.
                own.updates.state = UpdateState::Failed;
            } else {
                own.updates.state = UpdateState::Idle;
                effects.settle(SystemEffect::InstallNewest(window));
            }
            None
        })
    };
    Job::on(LaneName::Update, hand_over).asked_in(window).within(&[]).if_lost(|own, _, _| own.lost())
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
            own.updates.is_busy = false;
            match fetched {
                Ok(()) => own.is_ready(&release, effects),
                Err(failure) => return own.failed(&failure),
            }
            None
        })
    }
}

impl Own<'_, SystemScope> {
    /// A check begins: the windows that asked for it say what it comes to.
    fn check_begins(&mut self) {
        for window in self.windows() {
            if let Some(own) = self.window(window) {
                own.listens = std::mem::take(&mut own.asked);
            }
        }
    }

    /// A check ended: it answered whoever asked while it was on its way.
    fn check_ends(&mut self) {
        self.updates.is_busy = false;
        for window in self.windows() {
            if let Some(own) = self.window(window) {
                own.asked = false;
            }
        }
    }

    /// Its worker ended first. The next look begins anew.
    fn lost(&mut self) {
        self.check_ends();
        (self.updates.state, self.updates.installs) = (UpdateState::Idle, None);
    }

    /// The user had an earlier run put a release in place. When that failed they are told, in every window.
    fn found_left(&mut self, has_failed: bool, ready: Option<String>, now: MonotonicInstant) {
        (self.updates.is_busy, self.updates.has_looked) = (false, true);
        if has_failed {
            self.updates.state = UpdateState::Failed;
            // The next check nobody asked for would take the words away at once.
            self.updates.checked_at = Some(now);
            for window in self.windows() {
                if let Some(own) = self.window(window) {
                    own.listens = true;
                }
            }
        } else if let Some(version) = ready {
            self.updates.state = UpdateState::Ready { version };
        }
    }

    /// What a check found. Returns what whoever asked for it is told besides.
    fn checked(&mut self, found: Result<Found, UpdateFailure>, effects: &mut Effects) -> Option<HostError> {
        self.check_ends();
        match found {
            Ok(Found::Nothing) => (self.updates.state, self.updates.installs) = (UpdateState::UpToDate, None),
            Ok(Found::Ready(release)) => self.is_ready(&release, effects),
            Ok(Found::Newer(release)) => self.begin_download(release, effects),
            Err(failure) => return self.failed(&failure),
        }
        None
    }

    fn begin_download(&mut self, release: OfferedRelease, effects: &mut Effects) {
        let Some(port) = self.updates.port.clone() else { return };
        self.updates.download.there.store(0, Ordering::Release);
        self.updates.size = release.size_bytes;
        let version = release.version.as_str().to_owned();
        (self.updates.is_busy, self.updates.state) = (true, UpdateState::Downloading { version, percent: 0 });
        let fetch = fetch(port, release, Arc::clone(&self.updates.download));
        let fetch = Job::on(LaneName::Update, fetch).within(&[]).lost_untold();
        effects.go_on(fetch.if_lost(|own: &mut Own<'_, SystemScope>, _, _| own.lost()));
    }

    /// `release` is ready, and the newest one. Somebody may have asked for it to be put in place meanwhile.
    fn is_ready(&mut self, release: &OfferedRelease, effects: &mut Effects) {
        let version = release.version.as_str().to_owned();
        self.updates.is_newest = true;
        if let (Some(window), Some(port)) = (self.updates.installs.take(), self.updates.port.clone()) {
            effects.go_on(put_in_place(port, version.clone(), window));
            (self.updates.is_busy, self.updates.state) = (true, UpdateState::Installing { version });
        } else {
            self.updates.state = UpdateState::Ready { version };
        }
    }

    fn failed(&mut self, failure: &UpdateFailure) -> Option<HostError> {
        let is_asked_for = self.updates.installs.take().is_some();
        match failure {
            // This program lies in no application: there is nothing to look for, now or later.
            UpdateFailure::System(SystemFailure::Unsupported) => {
                (self.updates.port, self.updates.state) = (None, UpdateState::Disabled);
                return Some(HostError::OperationRefused(Message::UpdateUnsupported));
            }
            // A release that is ready stays so when a check nobody asked for finds no way out.
            _ if matches!(self.updates.state, UpdateState::Ready { .. }) && !is_asked_for => {}
            UpdateFailure::Stopped => self.updates.state = UpdateState::Idle,
            UpdateFailure::Unreachable(_)
            | UpdateFailure::Refused(_)
            | UpdateFailure::NotOurs
            | UpdateFailure::System(_) => self.updates.state = UpdateState::Failed,
        }
        None
    }
}
