//! An office program as an engine tries it out: for which folder, how long that is waited for, and what follows once that
//! folder closes. Whoever has the program and speaks with the engine takes each step ([`TrialSteps`]) and decides on none.

use std::time::Duration;

use crate::sidecar_wire::{OfficeTrialOutcome, OfficeTrialRef};

/// The engine ends a trial itself at that time.
const TRIED_WITHIN: Duration = Duration::from_secs(178);
/// For one that was called off.
const STOPPED_WITHIN: Duration = Duration::from_secs(2);

/// What a trial asks of whoever has the program.
pub trait TrialSteps {
    /// What one trial is done with. It goes with it.
    type Job;
    /// Why nobody tries it out.
    type Ended;

    /// Waits for a folder that is open and whose chats need the program, and has a trial for it ready.
    fn prepare(&self) -> Result<(OfficeTrialRef, Self::Job), Self::Ended>;

    /// Has the engine begin with `trial`. `false` where its folder closed since.
    fn begin(&self, trial: &OfficeTrialRef, job: &Self::Job) -> Result<bool, Self::Ended>;

    /// What came of it, which is waited for at most `within`, and whether that passed. One that was not `called_off` is
    /// waited for only while its folder is open, and none once the engine is gone.
    fn outcome(&self, within: Duration, called_off: bool) -> (Option<OfficeTrialOutcome>, bool);

    fn call_off(&self, trial: OfficeTrialRef);

    /// Nothing that is still said of it counts.
    fn is_over(&self);

    /// Whether the engine is gone.
    fn is_closed(&self) -> bool;
}

/// Why nothing came of the trials.
#[derive(Debug, PartialEq, Eq)]
pub enum NotTried<E> {
    /// The engine is gone.
    Closed,
    /// The engine did not say in time what came of it.
    Late,
    Ended(E),
}

/// Has a program tried out, for one folder after another until one of them stays open for as long as that takes. Returns
/// what came of it, and what it was done with.
pub fn try_out<S: TrialSteps>(by: &S) -> Result<(OfficeTrialOutcome, S::Job), NotTried<S::Ended>> {
    loop {
        let (trial, job) = by.prepare().map_err(NotTried::Ended)?;
        if !by.begin(&trial, &job).map_err(NotTried::Ended)? {
            continue;
        }
        let (outcome, is_late) = by.outcome(TRIED_WITHIN, false);
        if outcome.is_none() && !by.is_closed() {
            by.call_off(trial);
            // Nothing is taken from under a program that still ends.
            by.outcome(STOPPED_WITHIN, true);
        }
        by.is_over();
        match outcome {
            Some(outcome) => return Ok((outcome, job)),
            None if by.is_closed() => return Err(NotTried::Closed),
            None if is_late => return Err(NotTried::Late),
            None => {}
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;

    use codepuppy_contracts::primitives::Sha256Digest;

    use super::*;
    use crate::sidecar_wire::{DocumentPlace, OfficeTrialFault, PinnedFileKey};

    /// How it goes with the trial for one folder.
    #[derive(Clone, Copy, PartialEq)]
    enum Goes {
        /// The folder closed before it began.
        ClosedBefore,
        /// It closes meanwhile.
        ClosesMeanwhile,
        /// The engine says what came of it.
        IsSaid,
        /// The engine says nothing.
        IsLate,
        /// The engine ends meanwhile.
        EngineEnds,
    }

    /// The folders that need the program, one after another, and what was done for each.
    struct Folders {
        go: RefCell<VecDeque<Goes>>,
        now: Cell<Option<Goes>>,
        done: RefCell<Vec<String>>,
    }

    impl Folders {
        fn does(&self, step: &str) {
            self.done.borrow_mut().push(step.to_owned());
        }
    }

    impl TrialSteps for Folders {
        type Job = usize;
        type Ended = &'static str;

        fn prepare(&self) -> Result<(OfficeTrialRef, usize), &'static str> {
            let left = self.go.borrow().len();
            self.now.set(Some(self.go.borrow_mut().pop_front().ok_or("no folder needs it")?));
            let trial = OfficeTrialRef {
                task_id: left.to_string(),
                sidecar_generation: 1,
                registration_id: String::from("first"),
                location: DocumentPlace { directory: String::from("/u/repo"), workspace: None },
                pin_id: PinnedFileKey::try_from(String::from("office")).unwrap(),
                pin_sha256: Sha256Digest::hash_bytes(b"office"),
            };
            Ok((trial, left))
        }

        fn begin(&self, trial: &OfficeTrialRef, _: &usize) -> Result<bool, &'static str> {
            let begins = self.now.get() != Some(Goes::ClosedBefore);
            if begins {
                self.does(&format!("begins {}", trial.task_id));
            }
            Ok(begins)
        }

        fn outcome(&self, within: Duration, called_off: bool) -> (Option<OfficeTrialOutcome>, bool) {
            self.does(&format!("waits {}{}", within.as_secs(), if called_off { " more" } else { "" }));
            let is_said = self.now.get() == Some(Goes::IsSaid) || called_off;
            (is_said.then(failed), self.now.get() == Some(Goes::IsLate))
        }

        fn call_off(&self, trial: OfficeTrialRef) {
            self.does(&format!("calls off {}", trial.task_id));
        }

        fn is_over(&self) {
            self.does("over");
        }

        fn is_closed(&self) -> bool {
            self.now.get() == Some(Goes::EngineEnds)
        }
    }

    fn failed() -> OfficeTrialOutcome {
        let (detail, stderr) = (String::from("no document"), String::new());
        OfficeTrialOutcome::Failed { reason: OfficeTrialFault::Conversion, detail, exit_code: None, stderr }
    }

    /// Only a folder that closes leaves it to the next one. One that was called off may still end, and what it says then is
    /// no word about the program.
    #[test]
    fn a_program_is_tried_out_for_one_folder_after_another_until_one_of_them_stays_open() {
        use Goes::{ClosedBefore, ClosesMeanwhile, EngineEnds, IsLate, IsSaid};
        for (go, comes_to, done) in [
            (vec![IsSaid], Ok((failed(), 1)), &["begins 1", "waits 178", "over"][..]),
            (
                vec![ClosedBefore, ClosesMeanwhile, IsSaid],
                Ok((failed(), 1)),
                &["begins 2", "waits 178", "calls off 2", "waits 2 more", "over", "begins 1", "waits 178", "over"],
            ),
            (
                vec![IsLate, IsSaid],
                Err(NotTried::Late),
                &["begins 2", "waits 178", "calls off 2", "waits 2 more", "over"],
            ),
            (vec![EngineEnds, IsSaid], Err(NotTried::Closed), &["begins 2", "waits 178", "over"]),
            (vec![ClosedBefore], Err(NotTried::Ended("no folder needs it")), &[]),
        ] {
            let folders = Folders { go: RefCell::new(go.into()), now: Cell::new(None), done: RefCell::default() };
            assert_eq!(try_out(&folders), comes_to);
            assert_eq!(*folders.done.borrow(), done);
        }
    }
}
