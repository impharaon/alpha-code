//! Who may write to what one data root holds: everybody, or nobody but the one who empties it.
//!
//! Work that writes there passes the gate as it begins and has it behind it as it ends. A data clear shuts the
//! gate, which waits for whoever is inside, and removes what is stored while it is shut. What comes to the gate
//! meanwhile waits there, untouched, and goes on when the clear is over with the disk.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

/// The gate of one data root.
#[derive(Debug, Default)]
pub struct WriteGate {
    at: Mutex<AtGate>,
    moved: Condvar,
}

#[derive(Debug, Default)]
struct AtGate {
    /// How many write now.
    inside: usize,
    is_shut: bool,
}

/// Somebody writes, for as long as this lives.
#[derive(Debug)]
pub struct Writing<'a>(&'a WriteGate);

/// Nobody writes, for as long as this lives.
#[derive(Debug)]
pub struct Shut<'a>(&'a WriteGate);

impl WriteGate {
    /// Goes in. Waits while the gate is shut, and says that first: `held` hears whether it waits.
    pub fn enter(&self, held: impl Fn(bool)) -> Writing<'_> {
        let mut at = self.lock();
        if at.is_shut {
            held(true);
            at = self.moved.wait_while(at, |at| at.is_shut).unwrap_or_else(PoisonError::into_inner);
            held(false);
        }
        at.inside += 1;
        Writing(self)
    }

    /// Lets nobody in any more and waits until `deadline` for those inside. `None` when one is still there, or
    /// when somebody else has it shut: it is as it was then.
    pub fn shut(&self, deadline: Instant) -> Option<Shut<'_>> {
        let left = || deadline.saturating_duration_since(Instant::now());
        let at = self.lock();
        let (mut at, _) =
            self.moved.wait_timeout_while(at, left(), |at| at.is_shut).unwrap_or_else(PoisonError::into_inner);
        if at.is_shut {
            return None;
        }
        at.is_shut = true;
        let (at, _) =
            self.moved.wait_timeout_while(at, left(), |at| at.inside > 0).unwrap_or_else(PoisonError::into_inner);
        let is_alone = at.inside == 0;
        drop(at);
        let shut = Shut(self);
        is_alone.then_some(shut)
    }

    fn lock(&self) -> MutexGuard<'_, AtGate> {
        self.at.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for Writing<'_> {
    fn drop(&mut self) {
        self.0.lock().inside -= 1;
        self.0.moved.notify_all();
    }
}

impl Drop for Shut<'_> {
    fn drop(&mut self) {
        self.0.lock().is_shut = false;
        self.0.moved.notify_all();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::Arc;
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    const LONG: Duration = Duration::from_secs(60);

    #[test]
    fn nobody_is_inside_while_it_is_shut_and_who_came_meanwhile_goes_on_afterwards() {
        let gate = Arc::new(WriteGate::default());
        let first = gate.enter(|_| panic!("it is open"));
        assert!(gate.shut(Instant::now()).is_none(), "one is inside");
        let second = gate.enter(|_| panic!("a shut that was given up leaves it open"));
        drop((first, second));

        let shut = gate.shut(Instant::now()).unwrap();
        assert!(gate.shut(Instant::now()).is_none(), "only one can have it shut");
        let (said, heard) = mpsc::channel();
        let writer = std::thread::spawn({
            let gate = Arc::clone(&gate);
            move || drop(gate.enter(|waits| said.send(waits).unwrap()))
        });
        assert!(heard.recv_timeout(LONG).unwrap(), "it waits");
        assert_eq!(gate.lock().inside, 0);
        drop(shut);
        assert!(!heard.recv_timeout(LONG).unwrap());
        writer.join().unwrap();
        assert!(gate.shut(Instant::now()).is_some(), "it went out again");
    }

    #[test]
    fn it_shuts_behind_the_last_one_inside_and_lets_nobody_in_before_that() {
        let gate = Arc::new(WriteGate::default());
        let inside = gate.enter(|_| {});
        let shutting = std::thread::spawn({
            let gate = Arc::clone(&gate);
            move || gate.shut(Instant::now() + LONG).map(|_| gate.lock().inside)
        });
        while !gate.lock().is_shut {
            std::thread::yield_now();
        }
        let (said, heard) = mpsc::channel();
        let late = std::thread::spawn({
            let gate = Arc::clone(&gate);
            move || drop(gate.enter(|waits| said.send(waits).unwrap()))
        });
        assert!(heard.recv_timeout(LONG).unwrap(), "one who comes later waits behind the shut");
        drop(inside);
        assert_eq!(shutting.join().unwrap(), Some(0));
        late.join().unwrap();
    }

    #[test]
    fn work_that_breaks_off_is_out_again() {
        let gate = Arc::new(WriteGate::default());
        let broken = std::thread::spawn({
            let gate = Arc::clone(&gate);
            move || {
                let _writing = gate.enter(|_| {});
                panic!("the worker ends inside");
            }
        });
        assert!(broken.join().is_err());
        assert!(gate.shut(Instant::now()).is_some());
    }
}
