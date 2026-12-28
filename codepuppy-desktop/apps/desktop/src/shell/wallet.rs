//! The window of the website's pages about the account: the wallet, the plans and the account itself. It has
//! the frame of the system and is none of the windows of the host: what is in it, and whether it is there, is
//! up to the account.

use codepuppy_ui::host::Chrome;
use codepuppy_ui::page_window;

use super::*;
use crate::application::WalletFrame;

/// The size of the page: the window of the released client is 440 by 760 with its title bar, which macOS makes
/// 32 high, and never smaller than 380 by 560.
pub const WALLET_SIZE: (f32, f32) = (440.0, 728.0);
const LEAST_SIZE: (f32, f32) = (380.0, 528.0);

/// Rune state of that window.
#[derive(Clone)]
pub struct WalletShell {
    host: DesktopHost,
    window: WindowId,
    /// Where the window is shown; `None` headless.
    screen: Option<Screen>,
    /// Where the page goes in the window.
    slots: NativeSlots,
}

impl WalletShell {
    pub(crate) fn new(host: DesktopHost, window: WindowId) -> Self {
        Self { host, window, screen: None, slots: NativeSlots::default() }
    }

    /// The real Rune application of this window, as one of the windows of `screen`.
    pub(super) fn on_screen(mut self, screen: Screen) -> App<Self> {
        let title = screen.title;
        self.screen = Some(screen);
        self.drawn(title)
    }

    pub const fn window(&self) -> WindowId {
        self.window
    }

    pub const fn host(&self) -> &DesktopHost {
        &self.host
    }

    /// Where the page goes in this window.
    pub const fn native_slots(&self) -> &NativeSlots {
        &self.slots
    }

    /// A headless Rune runtime of this window, for tests and pictures.
    pub fn headless(self, env: Env) -> Runtime<Self> {
        self.drawn(HEADLESS_TITLE).headless_runtime(WALLET_SIZE, env)
    }

    fn drawn(self, title: &'static str) -> App<Self> {
        let mut spec = AppSpec::without_init(title, WALLET_SIZE, wallet_view);
        spec.min_size = Some(LEAST_SIZE);
        spec.poll = Some(wallet_poll);
        dress_app(spec.with_state(self))
            // The page begins below the title bar, which says what it is called.
            .chrome(Chrome { full_size_content: false, ..Chrome::DEFAULT })
            .standard_menus()
            .on_close(|shell, _| {
                shell.host.close_wallet_window(shell.window);
                if let Some(screen) = &shell.screen {
                    screen.wallet_gone(shell.window);
                }
            })
            .on_quit_cleanup(QUIT_WITHIN + Duration::from_secs(2), |shell, finished, _| {
                quits(&shell.host, shell.screen.as_ref(), || finished.finish());
            })
            .args(Vec::new())
    }
}

fn wallet_view(shell: &WalletShell, cx: &mut Cx<WalletShell>) -> El {
    let WalletFrame { theme, locale, page } = shell.host.present_wallet(shell.window);
    theme.dress(cx);
    let Some(page) = page else { return page_window(col(), &theme) };
    let context = RenderContext { catalog: &I18nCatalog::new(locale), theme: &theme };
    let parts = WindowParts { selected: None, slots: Some(&shell.slots) };
    let take = |shell: &mut WalletShell, intent| shell.host.wallet_intent(shell.window, intent);
    page_window(render_node_in(&page, context, parts, take), &theme)
}

/// Has the page drawn where the window has a place for it, and what the user did in it carried out.
fn wallet_poll(shell: &mut WalletShell, _seconds: f64, tx: &mut Tx) -> bool {
    shell.host.run_due_work();
    if let Some(title) = shell.host.draw_wallet(shell.window, &shell.slots) {
        tx.set_title(title);
    }
    // Not while it is open: it would wake itself for as long as something covers it and it cannot draw.
    let gone_from = shell.screen.as_ref().filter(|_| shell.host.wallet_window() != Some(shell.window));
    if let Some(screen) = gone_from {
        screen.follow_wallet(&shell.host);
    }
    shell.host.is_wallet_stale(shell.window)
}
