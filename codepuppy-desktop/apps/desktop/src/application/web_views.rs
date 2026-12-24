//! The pages of the operating system's web view in a window: the wallet of the account and the previews.
//! The window has a place for each and its poll hands that over; which page is in it, and when, is up
//! to the account and preview use cases. Nothing is kept here: their state is only read.

use codepuppy_platform::web_surface::{SurfaceBounds, ViewContainer};
use codepuppy_ui::NativeSlots;

use super::*;

impl HostCore {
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
    /// Has the pages `window` shows drawn in its `slots`. Called by its poll, on the thread that draws.
    pub(crate) fn draw_web_views(&self, window: WindowId, slots: &NativeSlots) {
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
    }
}
