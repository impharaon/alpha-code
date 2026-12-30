//! What is known of something that was told to end, and who keeps it until it has.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// Between two times something is told by itself.
const TOLD_EVERY: Duration = Duration::from_secs(1);

/// Whether something that ran, or worked in the background, is over. It is handed on as it is to whoever decides what
/// may follow: what is not [`Ended`](Self::Ended) stays with the one that keeps it, and is looked at again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[must_use = "what has not ended is still somebody's to keep"]
pub enum EndState {
    /// Confirmed: nothing of it runs, or writes, any more.
    Ended,
    /// The system could not be asked, or did not say.
    Unknown,
    /// Something of it is still there.
    StillThere,
}

impl EndState {
    /// That of both together.
    pub fn and(self, other: Self) -> Self {
        self.max(other)
    }
}

/// Tells something to end, once more if need be, and says what became of that.
pub type Ends = Arc<dyn Fn() -> EndState + Send + Sync>;

/// What was let go, each until it is known to have ended: also while somebody tells it to.
#[derive(Default)]
pub struct LetGo {
    kept: Mutex<Vec<Ends>>,
    turn: Mutex<()>,
    /// A thread waits for its turn to tell all of it.
    is_awaited: AtomicBool,
}

impl LetGo {
    fn kept(&self) -> MutexGuard<'_, Vec<Ends>> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// While this is held nobody [tells all of it](Self::tell_all).
    pub fn turn(&self) -> MutexGuard<'_, ()> {
        self.turn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps what `ends` tells to end. That is still to be [told](Self::tell).
    pub fn add(&self, ends: impl Fn() -> EndState + Send + Sync + 'static) -> Ends {
        let ends: Ends = Arc::new(ends);
        self.kept().push(Arc::clone(&ends));
        ends
    }

    pub fn tell(&self, ends: &Ends) -> EndState {
        let state = ends();
        if state == EndState::Ended {
            self.kept().retain(|kept| !Arc::ptr_eq(kept, ends));
        }
        state
    }

    /// Tells it now, and where it has not ended then again and again for `within`, on a thread of its own. After that it is
    /// told with everything else.
    pub fn tell_for(self: &Arc<Self>, ends: Ends, within: Duration) {
        if self.tell(&ends) == EndState::Ended {
            return;
        }
        let (kept, until) = (Arc::clone(self), Instant::now() + within);
        let tells = move || {
            while kept.tell(&ends) != EndState::Ended && Instant::now() < until {
                thread::sleep(TOLD_EVERY);
            }
        };
        // Without a thread it is told with everything else from the start.
        thread::Builder::new().name(String::from("codepuppy-let-go")).spawn(tells).ok();
    }

    /// Tells everything that is kept, also what was told before.
    pub fn tell_all(&self) -> EndState {
        let _turn = self.turn();
        self.is_awaited.store(false, Ordering::SeqCst);
        let kept = self.kept().clone();
        kept.iter().map(|ends| self.tell(ends)).fold(EndState::Ended, EndState::and)
    }

    /// The same on a thread of its own, which nobody waits for.
    pub fn tell_aside(self: &Arc<Self>) {
        if !self.is_empty() && !self.is_awaited.swap(true, Ordering::SeqCst) {
            let kept = Arc::clone(self);
            let tells = thread::Builder::new().name(String::from("codepuppy-let-go"));
            if tells.spawn(move || kept.tell_all()).is_err() {
                // Nobody is at it, so whoever comes next may have it done.
                self.is_awaited.store(false, Ordering::SeqCst);
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.kept().is_empty()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn what_was_let_go_is_kept_until_it_has_ended_also_while_it_is_told_to() {
        let (kept, is_over) = (Arc::new(LetGo::default()), Arc::new(AtomicBool::new(false)));
        let over = Arc::clone(&is_over);
        let one = kept.add(move || if over.load(Ordering::SeqCst) { EndState::Ended } else { EndState::Unknown });
        assert_eq!([kept.tell(&one), kept.tell_all()], [EndState::Unknown; 2]);
        let (goes_on, waits) = mpsc::channel::<()>();
        let waits = Mutex::new(waits);
        let other = kept.add(move || waits.lock().unwrap().recv().map_or(EndState::StillThere, |()| EndState::Ended));
        let telling = {
            let (kept, other) = (Arc::clone(&kept), Arc::clone(&other));
            thread::spawn(move || kept.tell(&other))
        };
        is_over.store(true, Ordering::SeqCst);
        assert_eq!((kept.tell(&one), kept.is_empty()), (EndState::Ended, false));
        goes_on.send(()).unwrap();
        assert_eq!((telling.join().unwrap(), kept.is_empty()), (EndState::Ended, true));
        assert_eq!(kept.tell_all(), EndState::Ended);

        // Nobody asks for it any more, and it is told again all the same.
        let (tells, told) = mpsc::channel();
        let says = Mutex::new([EndState::StillThere, EndState::Unknown, EndState::Ended].into_iter());
        let late = kept.add(move || {
            tells.send(()).unwrap();
            says.lock().unwrap().next().unwrap()
        });
        kept.tell_for(late, Duration::from_secs(60));
        (0..3).for_each(|_| told.recv_timeout(Duration::from_secs(20)).unwrap());
        while !kept.is_empty() {
            thread::sleep(Duration::from_millis(10));
        }
    }
}
