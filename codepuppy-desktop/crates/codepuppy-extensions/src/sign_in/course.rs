//! A sign-in that goes on, as the one who carries it out and the window that shows it have it together.

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use super::{SignIn, SignInWish};

#[derive(Clone, Default)]
pub struct SignInCourse(Arc<Shared>);

#[derive(Default)]
struct Shared {
    sign_in: Mutex<SignIn>,
    /// Rings once the user wants something of it.
    wanted: Condvar,
    /// It is not any more as the window drew it.
    is_news: AtomicBool,
    /// Has the window draw it again.
    shows: Option<Box<dyn Fn() + Send + Sync>>,
}

impl fmt::Debug for SignInCourse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SignInCourse").field(&self.now()).finish()
    }
}

impl PartialEq for SignInCourse {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for SignInCourse {}

impl SignInCourse {
    /// `shows` is called on whichever thread has news of it.
    pub fn new(sign_in: SignIn, shows: impl Fn() + Send + Sync + 'static) -> Self {
        let shows: Box<dyn Fn() + Send + Sync> = Box::new(shows);
        Self(Arc::new(Shared { sign_in: Mutex::new(sign_in), shows: Some(shows), ..Shared::default() }))
    }

    /// How it is now.
    pub fn now(&self) -> SignIn {
        self.sign_in().clone()
    }

    /// Whoever carries it out says how it goes.
    pub fn tell(&self, how: impl FnOnce(&mut SignIn)) {
        how(&mut self.sign_in());
        self.0.is_news.store(true, Ordering::SeqCst);
        if let Some(shows) = &self.0.shows {
            shows();
        }
    }

    /// The user wants `wish` of it. Whether that can be.
    pub fn ask(&self, wish: SignInWish) -> bool {
        let is_possible = self.sign_in().wants(wish);
        self.0.wanted.notify_all();
        is_possible
    }

    /// What the user wants of it next, which is waited for `at_most` so long.
    pub fn wait(&self, at_most: Duration) -> Option<SignInWish> {
        let idle = |sign_in: &mut SignIn| !sign_in.has_wish();
        let waited = self.0.wanted.wait_timeout_while(self.sign_in(), at_most, idle);
        waited.unwrap_or_else(PoisonError::into_inner).0.next_wish()
    }

    /// Whether it went on since this was asked last.
    pub(super) fn take_news(&self) -> bool {
        self.0.is_news.swap(false, Ordering::SeqCst)
    }

    fn sign_in(&self) -> MutexGuard<'_, SignIn> {
        self.0.sign_in.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc::channel;
    use std::thread;

    use super::*;
    use crate::sign_in::SignInStage;

    #[test]
    fn whoever_carries_it_out_hears_at_once_what_the_user_wants_and_the_window_draws_its_news_once() {
        let drawn = Arc::new(AtomicUsize::new(0));
        let counts = Arc::clone(&drawn);
        let course = SignInCourse::new(SignIn::default(), move || {
            counts.fetch_add(1, Ordering::SeqCst);
        });
        assert_eq!(course.wait(Duration::ZERO), None);
        assert!(!course.ask(SignInWish::OpenAgain), "there is no page yet");
        assert!(!course.take_news(), "the user knows what they pressed");

        course.tell(|sign_in| sign_in.is_shown(true));
        assert_eq!(course.now().stage(), &SignInStage::InBrowser { takes_address: true });
        assert_eq!((course.take_news(), course.take_news(), drawn.load(Ordering::SeqCst)), (true, false, 1));

        let ((hears, heard), carries_out) = (channel(), course.clone());
        thread::spawn(move || hears.send(carries_out.wait(Duration::from_secs(60))));
        // It waits by now.
        thread::sleep(Duration::from_millis(100));
        assert!(course.ask(SignInWish::OpenAgain));
        let heard = heard.recv_timeout(Duration::from_secs(20));
        assert_eq!(heard, Ok(Some(SignInWish::OpenAgain)), "it waited for the end of its time");
        assert_ne!(course, SignInCourse::default(), "another one that looks the same is another one");
    }
}
