//! Starts that wait for a Docker which does not answer: whether it is opened for one, how long everybody waits for it then,
//! and what ends that. Whoever reaches this computer takes each step ([`DockerSteps`]) and decides on none.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use codepuppy_contracts::ports::MonotonicInstant;

use super::DockerState;

/// Docker Desktop starts a whole system first.
const OPENS_WITHIN: Duration = Duration::from_secs(120);
const LOOKS_EVERY: Duration = Duration::from_secs(1);
/// Between two looks at whether somebody still waits.
const HEARS_WITHIN: Duration = Duration::from_millis(100);

/// What a start asks of this computer.
pub trait DockerSteps {
    /// Docker, once it answers.
    type Docker;
    /// Why nobody can say how it is with it.
    type Error;

    fn look(&self) -> Result<(DockerState, Option<Self::Docker>), Self::Error>;

    /// Has it opened behind what the user looks at. `false` when the system did not begin to.
    fn open(&self) -> bool;

    /// Whether the user waits for it. The engine starts others by itself.
    fn is_asked_for(&self) -> bool;

    /// Whether anybody still wants it.
    fn is_wanted(&self) -> bool;

    /// By one clock for all starts.
    fn now(&self) -> MonotonicInstant;

    /// Lets `time` pass.
    fn pause(&self, time: Duration);
}

/// Why a start has no Docker.
#[derive(Debug, PartialEq, Eq)]
pub enum NoDocker<E> {
    /// Nobody wants it any more.
    GivenBack,
    NotInstalled,
    NotRunning,
    Unseen(E),
}

/// How far this app is with opening Docker.
#[derive(Debug, Default)]
pub struct DockerOpening {
    /// Until when it may take that somebody is waiting for to open.
    until: Mutex<Option<MonotonicInstant>>,
    /// It was open at some time in the life of this process.
    has_answered: AtomicBool,
}

/// `time` after `now`.
fn after(now: MonotonicInstant, time: Duration) -> MonotonicInstant {
    let time = u64::try_from(time.as_nanos()).unwrap_or(u64::MAX);
    MonotonicInstant::from_nanos(now.nanos().saturating_add(time))
}

impl DockerOpening {
    /// It was seen to answer, by whoever looked.
    pub fn answered(&self) {
        self.has_answered.store(true, Ordering::SeqCst);
    }

    /// Docker, once it answers. One that is installed and not open is opened, unless the user closed it and nobody asks
    /// for this start.
    pub fn ready<S: DockerSteps>(&self, by: &S) -> Result<S::Docker, NoDocker<S::Error>> {
        let (state, docker) = by.look().map_err(NoDocker::Unseen)?;
        if let Some(docker) = docker {
            return Ok(docker);
        }
        if state == DockerState::Missing {
            return Err(NoDocker::NotInstalled);
        }
        let until = self.opens(state, by).ok_or(NoDocker::NotRunning)?;
        loop {
            let looks = after(by.now(), LOOKS_EVERY);
            while by.now() < looks {
                if !by.is_wanted() {
                    return Err(NoDocker::GivenBack);
                }
                by.pause(HEARS_WITHIN);
            }
            if let (_, Some(docker)) = by.look().map_err(NoDocker::Unseen)? {
                // Closed again, it is opened anew.
                *self.until() = None;
                return Ok(docker);
            }
            if by.now() >= until {
                return Err(NoDocker::NotRunning);
            }
        }
    }

    /// Until when it is waited for, once it opens: for this start, or for another that waits for the same. `None` when it
    /// stays closed.
    fn opens<S: DockerSteps>(&self, state: DockerState, by: &S) -> Option<MonotonicInstant> {
        let mut opening = self.until();
        if let Some(until) = opening.filter(|until| *until > by.now()) {
            return Some(until);
        }
        let opens = may_open(state, by.is_asked_for(), self.has_answered.load(Ordering::SeqCst)) && by.open();
        opens.then(|| *opening.insert(after(by.now(), OPENS_WITHIN)))
    }

    fn until(&self) -> MutexGuard<'_, Option<MonotonicInstant>> {
        self.until.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Whether Docker may be opened for a start. The first one that needs it opens it (`connector-local-reach` C-2). What
/// the user closed after it `has_answered` stays closed for what the engine starts by itself: only a use of the
/// connector or a test opens it again, which `is_asked_for` says. Nor does the engine by itself open one that is
/// not known to be here.
const fn may_open(state: DockerState, is_asked_for: bool, has_answered: bool) -> bool {
    is_asked_for || (matches!(state, DockerState::Stopped) && !has_answered)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::cell::Cell;

    use super::DockerState::{Answers, Missing, Stopped, Unclear};
    use super::*;

    /// How it is with Docker after so many seconds.
    type Says<'a> = dyn Fn(u64) -> Result<DockerState, &'static str> + 'a;

    /// This computer, for one start after another.
    #[derive(Default)]
    struct Computer {
        opening: DockerOpening,
        passed: Cell<Duration>,
        opened: Cell<u32>,
    }

    /// A start on it.
    struct Start<'a> {
        on: &'a Computer,
        is: &'a Says<'a>,
        is_asked_for: bool,
        /// The system begins to open it.
        opens: bool,
        /// Until when anybody wants it.
        wanted: Duration,
    }

    impl<'a> Start<'a> {
        fn of(on: &'a Computer, is: &'a Says<'a>, is_asked_for: bool) -> Self {
            Self { on, is, is_asked_for, opens: true, wanted: Duration::MAX }
        }

        /// What comes of it, how long it waited and how often Docker was opened for it.
        fn ready(&self) -> (Result<(), NoDocker<&'static str>>, Duration, u32) {
            let (passed, opened) = (self.on.passed.get(), self.on.opened.get());
            let ready = self.on.opening.ready(self);
            (ready, self.on.passed.get() - passed, self.on.opened.get() - opened)
        }
    }

    impl DockerSteps for Start<'_> {
        type Docker = ();
        type Error = &'static str;

        fn look(&self) -> Result<(DockerState, Option<()>), &'static str> {
            let is = (self.is)(self.on.passed.get().as_secs())?;
            if is == Answers {
                self.on.opening.answered();
            }
            Ok((is, (is == Answers).then_some(())))
        }

        fn open(&self) -> bool {
            self.on.opened.set(self.on.opened.get() + 1);
            self.opens
        }

        fn is_asked_for(&self) -> bool {
            self.is_asked_for
        }

        fn is_wanted(&self) -> bool {
            self.on.passed.get() < self.wanted
        }

        fn now(&self) -> MonotonicInstant {
            after(MonotonicInstant::from_nanos(0), self.on.passed.get())
        }

        fn pause(&self, time: Duration) {
            self.on.passed.set(self.on.passed.get() + time);
        }
    }

    const fn seconds(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    #[test]
    fn docker_is_opened_for_the_first_start_and_after_that_only_for_one_that_is_asked_for() {
        let on = Computer::default();
        let opens_at = |second: u64| move |now: u64| Ok(if now < second { Stopped } else { Answers });
        for (what, is, is_asked_for, ready, waited, opened) in [
            ("nobody knows if it is here", &(|_| Ok(Unclear)) as &Says<'_>, false, Err(NoDocker::NotRunning), 0, 0),
            ("it is not here", &|_| Ok(Missing), true, Err(NoDocker::NotInstalled), 0, 0),
            ("the first start opens it", &opens_at(20), false, Ok(()), 20, 1),
            ("it is open", &|_| Ok(Answers), true, Ok(()), 0, 0),
            ("the user closed it", &|_| Ok(Stopped), false, Err(NoDocker::NotRunning), 0, 0),
            ("somebody asks for it again", &opens_at(50), true, Ok(()), 30, 1),
            ("and once more", &opens_at(60), true, Ok(()), 10, 1),
        ] {
            assert_eq!(Start::of(&on, is, is_asked_for).ready(), (ready, seconds(waited), opened), "{what}");
        }
    }

    /// Two that need it at the same time would open it twice, and the second would wait for longer than the first.
    #[test]
    fn whoever_starts_while_docker_opens_waits_for_the_same() {
        let (on, others) = (Computer::default(), Cell::new(0));
        let is_stopped = |_| Ok(Stopped);
        let meanwhile = |second| {
            if second == 50 && others.replace(1) == 0 {
                let another = Start::of(&on, &is_stopped, true).ready();
                assert_eq!(another, (Err(NoDocker::NotRunning), seconds(70), 0));
            }
            Ok(Stopped)
        };
        let first = Start::of(&on, &meanwhile, false).ready();
        assert_eq!((first, others.get()), ((Err(NoDocker::NotRunning), seconds(120), 1), 1));
        assert_eq!(Start::of(&on, &is_stopped, true).ready().2, 1, "that did not open it, so it is opened anew");
    }

    #[test]
    fn a_start_that_waits_ends_when_nobody_wants_it_when_its_time_is_over_and_when_docker_cannot_be_seen() {
        let (anybody, wanted) = (NoDocker::Unseen("anybody"), Duration::MAX);
        for (what, is, opens, wanted, why, waited) in [
            (
                "nobody wants it any more",
                &(|_| Ok(Stopped)) as &Says<'_>,
                true,
                Duration::from_millis(1_250),
                NoDocker::GivenBack,
                Duration::from_millis(1_300),
            ),
            ("it takes too long", &|_| Ok(Stopped), true, wanted, NoDocker::NotRunning, seconds(120)),
            ("the system does not open it", &|_| Ok(Stopped), false, wanted, NoDocker::NotRunning, seconds(0)),
            ("anybody may answer there", &|_| Err("anybody"), true, wanted, NoDocker::Unseen("anybody"), seconds(0)),
            (
                "the same later",
                &|now| if now < 2 { Ok(Stopped) } else { Err("anybody") },
                true,
                wanted,
                anybody,
                seconds(2),
            ),
        ] {
            let on = Computer::default();
            let (ready, passed, _) = Start { opens, wanted, ..Start::of(&on, is, true) }.ready();
            assert_eq!((ready, passed), (Err(why), waited), "{what}");
        }
    }
}
