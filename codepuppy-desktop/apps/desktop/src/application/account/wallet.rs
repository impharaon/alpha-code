//! The window of the website's pages about the account: the wallet, the plans and the account itself.
//!
//! There is one at most, beside the windows of the host and none of them: every press that asks for such a
//! page has it opened there. The window is there at once. The website is asked for a session of the account
//! meanwhile, and what it or the disk refuses is said in the window, with the way on. The window goes with
//! its account; what the user may have paid for there is read again after every page of it, and at its end.

use codepuppy_account::wallet_flow::{WalletFlow, WalletFollow, WalletIssue};
use codepuppy_platform::web_surface::{SurfaceBounds, ViewContainer, application_draws};
use codepuppy_ui::NativeSlots;
use feature_account::wallet::{WALLET_VIEW_KEY, WalletProps, WalletTrouble, intent_action, view};

use super::*;
use crate::shell::WalletShell;

/// The window that is open.
pub(in crate::application) struct WalletWindow {
    id: WindowId,
    locale: Locale,
    flow: WalletFlow<WebPage, Message>,
    /// It was asked for since it was last in front.
    comes_forward: bool,
    /// It has not drawn yet what it shows.
    is_changed: bool,
}

/// What one frame of the window draws.
pub(crate) struct WalletFrame {
    pub(crate) theme: DesktopTheme,
    pub(crate) locale: Locale,
    /// Nothing once it is closed.
    pub(crate) page: Option<Node>,
}

impl WalletWindow {
    fn props(&self) -> WalletProps {
        let trouble = self.flow.trouble.map(|issue| match issue {
            WalletIssue::SignInOver => WalletTrouble::SignInOver,
            WalletIssue::Failed(reason) => WalletTrouble::Failed(reason),
        });
        WalletProps {
            page: self.flow.page,
            epoch: self.flow.epoch,
            trouble,
            has_page: self.flow.has_page,
            needs_sign_in: self.flow.needs_sign_in,
        }
    }

    fn tell(&mut self, issue: WalletIssue<Message>) {
        self.is_changed |= self.flow.tell(issue);
    }
}

impl AccountScope {
    fn wallet_in(&mut self, window: WindowId) -> Option<&mut WalletWindow> {
        self.wallet.as_mut().filter(|wallet| wallet.id == window)
    }

    pub(super) fn is_wallet(&self, window: WindowId) -> bool {
        self.wallet.as_ref().is_some_and(|wallet| wallet.id == window)
    }

    /// The page asked for as number `asked` did not come.
    fn wallet_refused(&mut self, asked: u32, issue: WalletIssue<Message>) {
        if let Some(wallet) = self.wallet.as_mut() {
            wallet.is_changed |= wallet.flow.refuse(asked, issue);
        }
    }

    /// Closes the page the window has, or is to have.
    fn close_wallet_page(&self) {
        if let (Some(wallet), Some(pages)) = (&self.wallet, &self.wallet_page) {
            pages.close_wallet_page(wallet.id);
        }
    }

    /// Says why what `window` asked of the account failed. A callback belongs to no window: the newest one
    /// says why the sign-in failed.
    pub(super) fn tell_asker(&mut self, windows: &mut WindowManager, window: Option<WindowId>, error: HostError) {
        if let Some(wallet) = window.and_then(|window| self.wallet_in(window)) {
            return wallet.tell(WalletIssue::Failed(status::window_error(&error)));
        }
        if let Some(window) = window.or_else(|| windows.newest()) {
            windows.tell(window, error);
        }
    }
}

impl HostCore {
    /// Opens `page` of the signed-in account's website, for a press of `window`.
    pub(in crate::application) fn open_web(&mut self, window: WindowId, page: WebPage) -> Result<(), HostError> {
        let own = self.account.wallet_in(window).map(|wallet| wallet.locale);
        let locale = self.windows.get(&window).map(|state| state.summary.locale).or(own);
        self.open_page(page, locale.unwrap_or(self.kernel.locale))
    }

    fn open_page(&mut self, page: WebPage, locale: Locale) -> Result<(), HostError> {
        let (service, gateway) = self.account.connection().ok_or(HostError::AccountUnavailable)?;
        let snapshot = service.snapshot();
        let account = snapshot.account.ok_or(HostError::Account(AccountError::NotSignedIn))?;
        let cannot = || HostError::OperationRefused(Message::AccountWalletUnavailable);
        let pages = self.account.wallet_page.clone().ok_or_else(cannot)?;
        let surfaces = self.account.web_surfaces.clone();
        let (epoch, held) = (snapshot.epoch, snapshot.credential_generation);
        let (window, asked) = match self.account.wallet.as_mut() {
            Some(open) => {
                let asked = open.flow.begin_next(account.clone(), epoch, page);
                open.locale = locale;
                open.comes_forward = true;
                open.is_changed = true;
                (open.id, asked)
            }
            None => {
                let id = self.kernel.ids.mint_window_id();
                let flow = WalletFlow::new(account.clone(), epoch, page);
                self.account.wallet = Some(WalletWindow { id, locale, flow, comes_forward: true, is_changed: true });
                (id, 0)
            }
        };
        self.account.reads.note_wallet_activity();
        pages.await_wallet_page(window);
        let path = account_binding::web_path(page);
        let ask = move || -> Settle<AccountScope> {
            let failed = |reason| Some(WalletIssue::Failed(reason));
            let (opened, trouble) = match service.wallet_session(gateway.as_ref(), epoch) {
                Ok(_) if !pages.is_awaited_in(window) => (None, None),
                Ok(session) => {
                    let codepuppy_account::WalletSession { ticket, expires_at } = session;
                    let session = WebsiteSession { account, ticket, expires_at, page: path };
                    let vouched = WalletOwner::Vouched(session);
                    let opened = surfaces.map(|surfaces| surfaces.account_epoch_changed(epoch, vouched));
                    let refused = pages.open_wallet_page(window).err();
                    (opened, refused.and_then(|_| failed(Message::AccountWalletUnavailable)))
                }
                Err(AccountError::StaleEpoch) => (None, None),
                Err(AccountError::Gateway(GatewayError::Refused) | AccountError::ReauthRequired) => {
                    (None, Some(WalletIssue::SignInOver))
                }
                Err(refused) => (None, failed(status::window_error(&refused.into()))),
            };
            Box::new(move |own, standing, effects| {
                effects.look_again(AccountEffect::CredentialsUsed(Some(held)));
                // Nobody waits for the wallet of an account that is gone.
                if standing.is_current() {
                    let current = own.epoch_log.iter_mut().rfind(|change| change.epoch == epoch);
                    if let (Some(current), Some(opened)) = (current, opened) {
                        current.wiped.wallet = opened.wallet;
                    }
                    if let Some(trouble) = trouble {
                        own.wallet_refused(asked, trouble);
                    }
                }
                None
            })
        };
        let lost = WalletIssue::Failed(Message::AccountUnreachable);
        let job = Job::on(LaneName::Cloud, ask).within(&[Scope::Account]);
        if self.submit(job.if_lost(move |own, _, _| own.wallet_refused(asked, lost))).is_err() {
            self.account.wallet_refused(asked, lost);
        }
        Ok(())
    }

    /// Another account is there, or none: the window of the one before goes with it. Where only the sign-in
    /// of the account is over the window stays without its page and says so, and it goes on with the page
    /// that was asked for once that same account signed in again.
    pub(super) fn wallet_follows(&mut self, epoch: AccountEpoch, account: Option<&AccountId>, now: AuthState) {
        self.account.close_wallet_page();
        let Some(mut wallet) = self.account.wallet.take() else { return };
        match wallet.flow.follow_account(epoch, account, now) {
            WalletFollow::StayForReauth => {
                wallet.is_changed = true;
                self.account.wallet = Some(wallet);
                self.account.reads.note_wallet_activity();
            }
            WalletFollow::Reopen(page) => {
                let locale = wallet.locale;
                self.account.wallet = Some(wallet);
                self.open_page(page, locale).ok();
            }
            WalletFollow::Close => {}
        }
    }
}

impl DesktopHost {
    /// The window of the website's pages, if it is open.
    pub fn open_wallet(&self) -> Option<WalletShell> {
        self.wallet_window().map(|window| WalletShell::new(self.clone(), window))
    }

    pub(crate) fn wallet_window(&self) -> Option<WindowId> {
        self.core.borrow().account.wallet.as_ref().map(|wallet| wallet.id)
    }

    /// What the window of the website's pages shows, if `window` is that and it is open.
    pub fn wallet_page(&self, window: WindowId) -> Option<Node> {
        self.core.borrow_mut().account.wallet_in(window).map(|wallet| view(&wallet.props()))
    }

    /// What one frame of `window`, that of the website's pages, draws. It is white in every look, as the
    /// window of a browser is before its page is there, so what it says itself is in the light one.
    pub(crate) fn present_wallet(&self, window: WindowId) -> WalletFrame {
        let mut core = self.core.borrow_mut();
        let look = ui_value(&core.settings.shared_snapshot()).appearance;
        let theme = DesktopTheme::resolve(ThemeChoice::Light, false, look.font_size);
        let mut locale = core.kernel.locale;
        if let Some(wallet) = core.account.wallet_in(window) {
            wallet.is_changed = false;
            locale = wallet.locale;
        }
        drop(core);
        WalletFrame { theme, locale, page: self.wallet_page(window) }
    }

    /// Whether the window of the website's pages has not drawn yet what it shows.
    pub(crate) fn is_wallet_stale(&self, window: WindowId) -> bool {
        self.core.borrow_mut().account.wallet_in(window).is_some_and(|wallet| wallet.is_changed)
    }

    /// Whether the window of the website's pages is to come in front of the others. Said once.
    pub(crate) fn take_wallet_forward(&self, window: WindowId) -> bool {
        self.core.borrow_mut().account.wallet_in(window).is_some_and(|wallet| std::mem::take(&mut wallet.comes_forward))
    }

    /// Takes a press in the window of the website's pages. What is in the way of what it asks for is said there.
    pub fn wallet_intent(&self, window: WindowId, intent: UiIntent) {
        let shown = self.core.borrow_mut().account.wallet_in(window).map(|wallet| wallet.props());
        let Some(action) = shown.and_then(|shown| intent_action(&shown, intent)) else { return };
        if let Err(error) = self.account_action(window, action) {
            let mut core = self.core.borrow_mut();
            let core = &mut *core;
            core.account.tell_asker(&mut core.windows, Some(window), error);
        }
    }

    /// Closes the window of the website's pages, if `window` is that. The account is read again after it, as
    /// after every page of it: it may have paid for something there.
    pub fn close_wallet_window(&self, window: WindowId) {
        let mut core = self.core.borrow_mut();
        if core.account.wallet_in(window).is_some() {
            core.account.close_wallet_page();
            core.account.wallet = None;
            core.account.reads.note_wallet_activity();
            core.look_at_account();
        }
    }

    /// Has the website's page drawn in its place in the `slots` of `window`, and says what it is called if that
    /// is new. Called by the poll of that window, on the thread that draws.
    pub(crate) fn draw_wallet(&self, window: WindowId, slots: &NativeSlots) -> Option<String> {
        application_draws();
        let (pages, has_place) = {
            let mut core = self.core.borrow_mut();
            let has_place = core.account.wallet_in(window)?.flow.has_slot_place();
            (core.account.wallet_page.clone()?, has_place)
        };
        let slot = slots.of(WALLET_VIEW_KEY).filter(|_| has_place);
        let place = slot.as_ref().and_then(|slot| match slot.placed {
            UiIntent::Placed { x, y, width, height, .. } => {
                Some((&slot.container as &dyn ViewContainer, SurfaceBounds { x, y, width, height }))
            }
            _ => None,
        });
        let is_loaded = pages.draw_in(window, place);
        let has_failed = pages.take_failure_in(window);
        let mut core = self.core.borrow_mut();
        if let Some(wallet) = core.account.wallet_in(window) {
            wallet.is_changed |= wallet.flow.note_draw(is_loaded, has_failed.then_some(Message::AccountUnreachable));
        }
        if is_loaded {
            // Something may have been paid for there.
            core.account.reads.note_wallet_activity();
            core.look_at_account();
        }
        pages.take_title_in(window)
    }
}
