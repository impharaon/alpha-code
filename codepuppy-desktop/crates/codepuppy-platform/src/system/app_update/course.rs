//! Where the update of the application is and what comes next, as the released client has it
//! (`packages/ui-mac/src/main/updater-controller.ts`): a newer release is looked for every ten minutes, fetched by
//! itself and had ready; the user says when it is put in place.
//!
//! [`UpdateCourse`] hears what happened and answers with the one step to take. Whoever holds it takes that step on a
//! lane, says that it did ([`UpdateCourse::begin`]) and reports how it ended.

use codepuppy_contracts::entities::WindowId;
use codepuppy_contracts::ports::MonotonicInstant;

use super::{AppUpdatePort, OfferedRelease, SystemFailure, UpdateFailure};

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

/// The one thing to do next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateStep {
    /// Reads what an earlier run left; ends with [`UpdateCourse::found_left`].
    LookWhatWasLeft,
    /// Looks for a newer release; ends with [`UpdateCourse::checked`].
    Check,
    /// Fetches the release and has it ready; ends with [`UpdateCourse::fetched`].
    Fetch(Box<OfferedRelease>),
    /// Has `version` put in place when the application has quit, as the user of `window` wants it; ends with
    /// [`UpdateCourse::handed_over`].
    PutInPlace { version: String, window: WindowId },
}

/// What a check found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    Nothing,
    /// The newest release is ready to be put in place.
    Ready(OfferedRelease),
    Newer(OfferedRelease),
}

/// Looks for a release newer than the one that runs.
pub fn look_for_newer(port: &dyn AppUpdatePort) -> Result<Found, UpdateFailure> {
    Ok(match port.check()? {
        None => Found::Nothing,
        Some(release) if port.prepared().as_ref() == Some(&release.version) => Found::Ready(release),
        Some(release) => Found::Newer(release),
    })
}

/// What became of a release that was to be put in place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandedOver {
    /// It is put in place once the application has quit.
    Taken,
    /// It is not, and still ready.
    Refused,
    /// Its files are gone.
    Gone,
}

/// Has `version` put in place when the application has quit.
pub fn put_in_place(port: &dyn AppUpdatePort, version: &str) -> HandedOver {
    match port.install_after_quit() {
        Ok(()) => HandedOver::Taken,
        Err(_) if port.prepared().is_some_and(|ready| ready.as_str() == version) => HandedOver::Refused,
        Err(_) => HandedOver::Gone,
    }
}

/// What follows from [`UpdateCourse::handed_over`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AfterHandOver {
    Quit,
    /// The user is told that it did not work, and may try again.
    TellRefused,
    /// Its files were gone: it is fetched once more and put in place then ([`UpdateCourse::want_newest`]).
    FetchAgain,
    /// That was so before: nothing more is tried.
    Nothing,
}

#[derive(Debug)]
pub struct UpdateCourse {
    state: UpdateState,
    /// It was read what an earlier run left: a release that is ready, or an installation that failed.
    has_looked: bool,
    /// A step is on its way.
    is_busy: bool,
    /// When the last check began.
    checked_at: Option<MonotonicInstant>,
    /// The release that is ready is the newest one as far as this run knows. One an earlier run left is looked
    /// at once more before it is put in place.
    is_newest: bool,
    /// The window whose user wants it put in place as soon as that is known.
    wanted_in: Option<WindowId>,
    /// It is fetched once more because its files were gone when it was to be put in place.
    is_fetched_again: bool,
    /// How large the release is that is being fetched.
    size: u64,
}

impl UpdateCourse {
    /// The course of an application that is replaced, or of one that is not.
    pub const fn new(is_replaced: bool) -> Self {
        Self {
            state: if is_replaced { UpdateState::Idle } else { UpdateState::Disabled },
            has_looked: false,
            is_busy: false,
            checked_at: None,
            is_newest: false,
            wanted_in: None,
            is_fetched_again: false,
            size: 0,
        }
    }

    pub const fn state(&self) -> &UpdateState {
        &self.state
    }

    /// Whether this copy is replaced at all.
    pub const fn is_replaced(&self) -> bool {
        !matches!(self.state, UpdateState::Disabled)
    }

    const fn is_ready(&self) -> bool {
        matches!(self.state, UpdateState::Ready { .. })
    }

    /// What is due at `now` though nobody asked.
    pub fn due(&self, now: MonotonicInstant) -> Option<UpdateStep> {
        if self.is_busy || !self.is_replaced() {
            return None;
        }
        if !self.has_looked {
            return Some(UpdateStep::LookWhatWasLeft);
        }
        let is_due = self.checked_at.is_none_or(|at| now.saturating_elapsed_since(at) >= EVERY_NANOS);
        (is_due && !(self.is_newest && self.is_ready())).then_some(UpdateStep::Check)
    }

    /// The user asks for a newer release. One that is on its way answers this, too, and the newest one that is ready
    /// is the answer.
    pub fn ask(&self) -> Option<UpdateStep> {
        let is_answered = self.is_busy || !self.is_replaced() || (self.is_newest && self.is_ready());
        (!is_answered).then_some(UpdateStep::Check)
    }

    /// The user of `window` wants the release that is ready put in place. One an earlier run left may not be the
    /// newest: it is looked for first.
    pub fn install(&mut self, window: WindowId) -> Option<UpdateStep> {
        let UpdateState::Ready { version } = &self.state else { return None };
        self.is_fetched_again = false;
        if self.is_newest && !self.is_busy {
            return Some(UpdateStep::PutInPlace { version: version.clone(), window });
        }
        self.want_newest(window)
    }

    /// The newest release is put in place as soon as it is known and ready, as the user of `window` wants it.
    pub fn want_newest(&mut self, window: WindowId) -> Option<UpdateStep> {
        self.wanted_in = Some(window);
        // One that is on its way goes on with it.
        (!self.is_busy).then_some(UpdateStep::Check)
    }

    /// A lane took `step` at `now`; `is_asked` for by the user. Returns whether it is a check the windows speak of:
    /// while a release is ready they go on saying that, unless the user asked. A step that follows from how another
    /// one ended has begun already.
    pub fn begin(&mut self, step: UpdateStep, is_asked: bool, now: MonotonicInstant) -> bool {
        let is_check = step == UpdateStep::Check;
        let is_spoken_of = is_check && (is_asked || !self.is_ready());
        if is_check {
            self.checked_at = Some(now);
        }
        if is_spoken_of {
            self.state = UpdateState::Checking;
        }
        self.go_on(step);
        is_spoken_of
    }

    /// `step` is on its way.
    fn go_on(&mut self, step: UpdateStep) -> Option<UpdateStep> {
        self.is_busy = true;
        match &step {
            UpdateStep::Fetch(release) => {
                self.size = release.size_bytes;
                self.state = UpdateState::Downloading { version: release.version.as_str().to_owned(), percent: 0 };
            }
            UpdateStep::PutInPlace { version, .. } => self.state = UpdateState::Installing { version: version.clone() },
            UpdateStep::LookWhatWasLeft | UpdateStep::Check => {}
        }
        Some(step)
    }

    /// `there` bytes are fetched. Returns whether the windows say another number now.
    pub fn has_fetched(&mut self, there: u64) -> bool {
        let UpdateState::Downloading { percent, .. } = &mut self.state else { return false };
        let now = there.min(self.size).saturating_mul(100).checked_div(self.size).unwrap_or_default();
        u8::try_from(now).is_ok_and(|now| std::mem::replace(percent, now) != now)
    }

    /// The step on its way was lost with its worker. The next look begins anew.
    pub fn lost(&mut self) {
        (self.is_busy, self.wanted_in, self.state) = (false, None, UpdateState::Idle);
    }

    /// What an earlier run left at `now`: a release that is `ready`, or one that was not put in place.
    pub fn found_left(&mut self, has_failed: bool, ready: Option<String>, now: MonotonicInstant) {
        (self.is_busy, self.has_looked) = (false, true);
        if has_failed {
            self.state = UpdateState::Failed;
            // The next check nobody asked for would take the words away at once.
            self.checked_at = Some(now);
        } else if let Some(version) = ready {
            self.state = UpdateState::Ready { version };
        }
    }

    /// What a check found.
    pub fn checked(&mut self, found: Result<Found, UpdateFailure>) -> Option<UpdateStep> {
        self.is_busy = false;
        match found {
            Ok(Found::Nothing) => (self.state, self.wanted_in) = (UpdateState::UpToDate, None),
            Ok(Found::Ready(release)) => return self.has_ready(&release),
            Ok(Found::Newer(release)) => return self.go_on(UpdateStep::Fetch(Box::new(release))),
            Err(failure) => self.failed(&failure),
        }
        None
    }

    /// How fetching `release` ended.
    pub fn fetched(&mut self, release: &OfferedRelease, fetched: Result<(), UpdateFailure>) -> Option<UpdateStep> {
        self.is_busy = false;
        match fetched {
            Ok(()) => return self.has_ready(release),
            Err(failure) => self.failed(&failure),
        }
        None
    }

    /// `release` is ready, and the newest one. The user may have asked for it to be put in place meanwhile.
    fn has_ready(&mut self, release: &OfferedRelease) -> Option<UpdateStep> {
        let version = release.version.as_str().to_owned();
        self.is_newest = true;
        if let Some(window) = self.wanted_in.take() {
            return self.go_on(UpdateStep::PutInPlace { version, window });
        }
        self.state = UpdateState::Ready { version };
        None
    }

    fn failed(&mut self, failure: &UpdateFailure) {
        let is_wanted = self.wanted_in.take().is_some();
        match failure {
            // This program lies in no application: there is nothing to look for, now or later.
            UpdateFailure::System(SystemFailure::Unsupported) => self.state = UpdateState::Disabled,
            // A release that is ready stays so when a check nobody asked for finds no way out.
            _ if self.is_ready() && !is_wanted => {}
            UpdateFailure::Stopped => self.state = UpdateState::Idle,
            UpdateFailure::Unreachable(_)
            | UpdateFailure::Refused(_)
            | UpdateFailure::NotOurs
            | UpdateFailure::System(_) => self.state = UpdateState::Failed,
        }
    }

    /// What became of `version`, which was to be put in place. One that is taken stays on its way until the
    /// application has quit.
    pub fn handed_over(&mut self, version: String, handed: HandedOver) -> AfterHandOver {
        self.is_busy = handed == HandedOver::Taken;
        match handed {
            HandedOver::Taken => AfterHandOver::Quit,
            HandedOver::Refused => {
                self.state = UpdateState::Ready { version };
                AfterHandOver::TellRefused
            }
            HandedOver::Gone => {
                self.is_newest = false;
                if std::mem::replace(&mut self.is_fetched_again, true) {
                    self.state = UpdateState::Failed;
                    AfterHandOver::Nothing
                } else {
                    self.state = UpdateState::Idle;
                    AfterHandOver::FetchAgain
                }
            }
        }
    }
}

#[cfg(test)]
#[cfg(target_os = "macos")]
mod tests;
