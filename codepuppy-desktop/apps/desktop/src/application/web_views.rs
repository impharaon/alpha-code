//! The pages of the operating system's web view in a window: the wallet of the account and the previews.
//! The window has a place for each and its poll hands that over; which page is in it, and when, is up
//! to the account and preview use cases. Nothing is kept here: their state is only read.

use std::time::{Duration, Instant};

use codepuppy_platform::web_surface::{
    SurfaceBounds, ViewContainer, application_draws, application_ends, between_events,
};
use codepuppy_ui::{Message, NativeSlots};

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

    /// The account page of `window`: an open wallet is shown in the window that opened it, and nowhere else.
    pub(super) fn account_page(&self, window: WindowId, settings: &SettingsSnapshot) -> feature_account::ViewProps {
        let mut props = self.account_props(settings);
        let shown = self.account.wallet_page().is_some_and(|page| page.is_shown_in(window));
        props.wallet = props.wallet.filter(|_| shown);
        props
    }

    /// Closes the wallet `window` shows, if it does. The account is read again after it, as after every
    /// page of it: it may have paid for something there.
    pub(super) fn close_wallet(&mut self, window: WindowId) {
        if let Some(page) = self.account.wallet_page() {
            page.close_wallet_page(window);
            self.windows.redraw(window);
        }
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

    /// Has the pages `window` shows drawn in its `slots`. Called by its poll, on the thread that draws.
    pub(crate) fn draw_web_views(&self, window: WindowId, slots: &NativeSlots) {
        application_draws();
        self.core.borrow_mut().cover_page(window, slots.has_popup());
        let (views, wallet, on_account) = {
            let core = self.core.borrow();
            let Some(state) = core.windows.get(&window) else { return };
            let on_account = state.summary.surface == Surface::Account;
            (core.workspace.preview_views().cloned(), core.account.wallet_page().cloned(), on_account)
        };
        if let (Some(views), Some(slot)) = (views, slots.of(feature_workspace::PREVIEW_SURFACE_KEY)) {
            views.draw_in(window, &slot.container);
        }
        let Some(wallet) = wallet else { return };
        let slot = slots.of(feature_account::WALLET_VIEW_KEY).filter(|_| on_account);
        let place = slot.as_ref().and_then(|slot| match slot.placed {
            UiIntent::Placed { x, y, width, height, .. } => {
                Some((&slot.container as &dyn ViewContainer, SurfaceBounds { x, y, width, height }))
            }
            _ => None,
        });
        if wallet.draw_in(window, place) {
            // Nobody pressed for it, so what fails is no news of this window.
            self.core.borrow_mut().read_account_status(None).ok();
        }
        // The button that opened it loads it again.
        if wallet.take_failure_in(window) {
            self.record_intent_result(window, Err(HostError::OperationRefused(Message::AccountUnreachable)));
        }
    }
}
