//! The pages of the operating system's web view: the previews in a window of the host, and the end of the
//! wallet, whose window is the account's own ([`super::account::wallet`]). A window has a place for its page
//! and its poll hands that over; which page is in it, and when, is up to the preview use cases. Nothing is
//! kept here: their state is only read.

use std::time::{Duration, Instant};

use codepuppy_platform::web_surface::{application_draws, application_ends, between_events};
use codepuppy_ui::NativeSlots;

use super::*;

/// How long the thread that draws goes on with its events before it looks again whether a wallet is gone.
const NEXT_LOOK: Duration = Duration::from_millis(20);

impl HostCore {
    /// Whether an account still signs out, or the wallet it had is still there.
    fn is_ending_an_account(&mut self) -> bool {
        let ended = self.kernel.lanes.account.drain();
        self.absorb_jobs(ended);
        self.wipe_ended_epochs();
        self.kernel.lanes.account.pending() > 0
    }
}

impl DesktopHost {
    /// Ends the host as [`Self::shutdown`] does, within `within`, and calls `ended` after it. For the thread
    /// that draws, which alone can have the system remove a wallet, and only between two of its events. While
    /// an account that signed out just now has one it goes on with them, for half of the time at most, and
    /// then waits for the rest. No wipe waits for it any more by then: a wallet that is still there keeps its
    /// directory, by which the next start knows it and removes it before anybody opens one.
    pub(crate) fn end(&self, within: Duration, ended: impl FnOnce() + 'static) {
        let now = Instant::now();
        {
            let mut core = self.core.borrow_mut();
            core.kernel.is_ending = true;
            if let Some(instance) = &core.kernel.instance {
                instance.close();
            }
            // What was refused before is tried once more.
            core.finish_epoch_wipe(now);
        }
        self.clone().end_between_events(now + within / 2, now + within, ended);
    }

    fn end_between_events(self, wiped_by: Instant, deadline: Instant, ended: impl FnOnce() + 'static) {
        if Instant::now() < wiped_by && application_draws() && self.core.borrow_mut().is_ending_an_account() {
            // One type for however many looks it takes.
            let ended: Box<dyn FnOnce()> = Box::new(ended);
            return between_events(NEXT_LOOK, move || self.end_between_events(wiped_by, deadline, ended));
        }
        application_ends();
        self.shutdown(deadline.saturating_duration_since(Instant::now()));
        ended();
    }

    /// Has the previews `window` shows drawn in its `slots`. Called by its poll, on the thread that draws.
    pub(crate) fn draw_web_views(&self, window: WindowId, slots: &NativeSlots) {
        application_draws();
        self.core.borrow_mut().cover_page(window, slots.has_popup());
        let views = {
            let core = self.core.borrow();
            core.workspace.preview_views().filter(|_| core.windows.contains_key(&window)).cloned()
        };
        if let (Some(views), Some(slot)) = (views, slots.of(feature_workspace::PREVIEW_SURFACE_KEY)) {
            views.draw_in(window, &slot.container);
        }
    }
}
