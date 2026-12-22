//! Shell: Rune events and view assembly. Every window is a [`WindowShell`] over the shared
//! [`DesktopHost`]: its view draws the frame the application projected, its poll applies finished
//! background work and its key and input-method hooks hand events to the application's input
//! routing. Presses on a page go to that page's intent handler and the host keeps how each was
//! taken; nothing here decides anything.

use std::time::Duration;

use codepuppy_contracts::entities::WindowId;
use codepuppy_ui::host::{App, AppSpec, Cx, El, Env, Ime, Key, KeyEvent, Mods, Runtime, Tx};
use codepuppy_ui::{
    ApprovalEscapeOutcome, Command, I18nCatalog, Message, NavTab, Node, RenderContext, UiIntent, app_frame,
    press_scope, render_node,
};

use crate::application::{DesktopHost, Frame, OpenFrame};
use crate::navigation::Surface;
use crate::windows::WINDOW_SIZE;

/// How long quitting waits for the host's background work and the engines it started.
const QUIT_WITHIN: Duration = Duration::from_secs(10);

/// Title of a headless window; nothing shows it.
const HEADLESS_TITLE: &str = "Code Puppy (headless)";

/// Rune state of one window: the shared host and this window's id.
#[derive(Clone)]
pub struct WindowShell {
    host: DesktopHost,
    window: WindowId,
}

impl WindowShell {
    pub(crate) const fn new(host: DesktopHost, window: WindowId) -> WindowShell {
        WindowShell { host, window }
    }

    /// Waits for this host's queued settings writes; off the frame path only.
    pub fn flush_settings(&self) {
        self.host.flush_settings();
    }

    /// Waits for this host's queued background work; off the frame path only.
    pub fn flush_background(&self) {
        self.host.flush_background();
    }

    pub const fn window(&self) -> WindowId {
        self.window
    }

    pub const fn host(&self) -> &DesktopHost {
        &self.host
    }

    /// A headless Rune runtime of this window (tests and `--headless-smoke`): the same
    /// application a real window runs, with its poll, key and input method hooks.
    pub fn headless(self, viewport: (f32, f32), env: Env) -> Runtime<WindowShell> {
        self.app(HEADLESS_TITLE).headless_runtime(viewport, env)
    }

    /// The real Rune application of this window. Rune's own flags are not read from the
    /// process arguments; the application owns its command line.
    pub fn app(self, title: &'static str) -> App<WindowShell> {
        let mut spec = AppSpec::without_init(title, WINDOW_SIZE, window_view);
        spec.poll = Some(window_poll);
        spec.on_key = Some(window_key);
        spec.with_state(self)
            .on_ime(window_ime)
            .on_quit_cleanup(QUIT_WITHIN + Duration::from_secs(2), |shell, finished, _| {
                shell.host.shutdown(QUIT_WITHIN);
                finished.finish();
            })
            .args(Vec::new())
    }
}

fn ignore(_: &mut WindowShell, _: UiIntent) {}

/// The view function every window runs: the frame the application projected, drawn with the
/// window's own locale and theme.
pub fn window_view(shell: &WindowShell, cx: &mut Cx<WindowShell>) -> El {
    match shell.host.present(shell.window, cx.env()) {
        Frame::Closed { locale, theme } => {
            let catalog = I18nCatalog::new(locale);
            let closed = Node::Column { key: "app/closed", children: Vec::new() };
            render_node(&closed, RenderContext { catalog: &catalog, theme: &theme }, ignore)
        }
        Frame::Open(open) => {
            let OpenFrame { summary, theme, page, status, account_epoch } = *open;
            let catalog = I18nCatalog::new(summary.locale);
            let context = RenderContext { catalog: &catalog, theme: &theme };
            // A refused press leaves the domains as they were; its window says why.
            let body = match summary.surface {
                Surface::Models => render_node(&page, context, |shell: &mut WindowShell, intent| {
                    let taken = shell.host.models_intent(shell.window, intent);
                    shell.host.record_intent_result(shell.window, taken);
                }),
                Surface::Settings => render_node(&page, context, |shell: &mut WindowShell, intent| {
                    let taken = shell.host.settings_intent(shell.window, intent);
                    shell.host.record_intent_result(shell.window, taken);
                }),
                // The account page is drawn under its account epoch: a press on a frame of an
                // earlier account never reaches the controls of the account that replaced it.
                Surface::Account => press_scope(
                    format!("account-epoch-{}", account_epoch.get()),
                    render_node(&page, context, |shell: &mut WindowShell, intent| {
                        let taken = shell.host.account_intent(shell.window, intent);
                        shell.host.record_intent_result(shell.window, taken);
                    }),
                ),
                Surface::Conversation => render_node(&page, context, |shell: &mut WindowShell, intent| {
                    let taken = shell.host.conversation_intent(shell.window, intent);
                    shell.host.record_intent_result(shell.window, taken);
                }),
                Surface::Workspace => render_node(&page, context, |shell: &mut WindowShell, intent| {
                    let taken = shell.host.workspace_intent(shell.window, intent);
                    shell.host.record_intent_result(shell.window, taken);
                }),
                Surface::Customization => render_node(&page, context, |shell: &mut WindowShell, intent| {
                    let taken = shell.host.customization_intent(shell.window, intent);
                    shell.host.record_intent_result(shell.window, taken);
                }),
                Surface::Automations => render_node(&page, context, |shell: &mut WindowShell, intent| {
                    let taken = shell.host.automation_intent(shell.window, intent);
                    shell.host.record_intent_result(shell.window, taken);
                }),
            };
            let status = render_node(&status, context, ignore);
            let tabs: Vec<NavTab<'_>> = Surface::ALL
                .into_iter()
                .map(|surface| NavTab {
                    key: surface.tab_key(),
                    label: catalog.text(surface.label()),
                    selected: summary.surface == surface,
                })
                .collect();
            app_frame(
                catalog.text(Message::NavLabel),
                &tabs,
                |shell: &mut WindowShell, key| shell.host.select_tab(shell.window, key),
                body,
                Some(status),
                &theme,
            )
            .on_key(|shell: &mut WindowShell, event: &KeyEvent, tx: &mut Tx| window_key(shell, event, tx))
        }
    }
}

/// Redraws a window when another window, a background write or a memory read changed what it
/// shows. The automations are due whatever page is open, so every window keeps them going.
fn window_poll(shell: &mut WindowShell, _seconds: f64, _tx: &mut Tx) -> bool {
    shell.host.poll_automation_schedule();
    shell.host.poll_background();
    shell.host.is_stale(shell.window)
}

/// Input method events for the text fields the window draws itself.
fn window_ime(shell: &mut WindowShell, event: &Ime, tx: &mut Tx) -> bool {
    shell.host.handle_ime(shell.window, event, tx.focused())
}

/// Keys no focused control handled, or every key while nothing has focus.
fn window_key(shell: &mut WindowShell, event: &KeyEvent, tx: &mut Tx) -> bool {
    // Escape never answers a waiting request: it returns to the composer, and there collapses the card.
    if event.key == Key::Escape && event.mods == Mods::NONE {
        match shell.host.approval_escape(shell.window, tx.focused()) {
            Some(ApprovalEscapeOutcome::ReturnFocusToComposer) => {
                tx.focus(feature_conversation::COMPOSER, true);
                return true;
            }
            Some(ApprovalEscapeOutcome::Dismiss) => {
                let taken = shell.host.run_command(shell.window, Command::ApprovalDismiss);
                shell.host.record_intent_result(shell.window, taken);
                return true;
            }
            None => {}
        }
    }
    shell.host.handle_key(shell.window, event, tx.focused())
}
