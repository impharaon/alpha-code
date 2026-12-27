//! The menu of the picture at the foot of a window, and what a window has the system do for the account: the
//! bills as a file, the version on the clipboard, the page for feedback.

use std::path::PathBuf;

use codepuppy_contracts::system::SystemFailure;
use codepuppy_platform::system::files::{CopyPlace, save_bytes_with};
use codepuppy_ui::I18nCatalog;
use feature_account::menu::{MenuAction, MenuProps};
use feature_account::{AccountViewState, Loaded};
use feature_settings::FeatureAction as SettingsAction;

use super::*;
use crate::bindings::build_identity::build_line;
use crate::shell::SystemAsk;

/// Where the user says what is wrong or missing.
const FEEDBACK_URL: &str = "https://codepuppy.cn/feedback";
/// How long the menu says that the version was copied.
const COPIED_FOR_NS: u64 = 1_500_000_000;

/// What the account keeps in a window.
#[derive(Default)]
pub(crate) struct AccountWindow {
    is_menu_open: bool,
    /// When the clipboard took the version.
    copied_at: Option<MonotonicInstant>,
}

impl AccountWindow {
    /// The version was put on the clipboard a moment ago.
    pub(crate) const fn has_copied(&self) -> bool {
        self.copied_at.is_some()
    }
}

impl WindowPart for AccountWindow {
    fn take_back(&mut self, left: Self, _: bool) {
        self.is_menu_open |= left.is_menu_open;
        self.copied_at = self.copied_at.or(left.copied_at);
    }
}

impl HostCore {
    /// What the picture of `state`'s window and its menu show under one `frame` reading.
    pub(in crate::application) fn account_menu_from(
        &self,
        frame: &AccountFrame,
        state: &WindowState,
        settings: &SettingsSnapshot,
    ) -> MenuProps {
        let scheme = state.scheme(settings.ui.as_ref().map(|ui| ui.value.appearance.color_scheme));
        let part = state.parts.account();
        account_binding::menu_props(
            frame.reading.as_ref(),
            self.start.account_known(),
            frame.epoch,
            &self.account.reads,
            state.summary.locale,
            scheme,
            part.is_menu_open,
            part.has_copied(),
        )
    }

    /// Opens the menu of `window`, or closes it. What the account has is asked for as it opens.
    fn show_account_menu(&mut self, window: WindowId, is_open: bool) {
        if let Some(own) = self.own::<AccountScope>().window(window) {
            own.is_menu_open = is_open;
        }
        self.windows.redraw(window);
        if is_open {
            self.look_at_account();
        }
    }

    /// Has the system ask where the bills `window` shows for `shown` go as a table.
    pub(super) fn export_bills(&mut self, window: WindowId, shown: AccountEpoch) {
        let Some(state) = self.windows.get(&window) else { return };
        let locale = state.summary.locale;
        let props = state
            .pressed(|drawn| drawn.page.as_ref()?.account())
            .cloned()
            .unwrap_or_else(|| self.account_props_from(&self.account_frame(), locale));
        let AccountViewState::SignedIn(view) = props.state else { return };
        if view.epoch != shown {
            self.windows.redraw(window);
            return;
        }
        let Loaded::Ready(bills) = view.bills else { return };
        let catalog = I18nCatalog::new(locale);
        let name = format!("{}.csv", catalog.text(Message::AccountBills));
        let text = feature_account::bills_file(&bills, &catalog);
        self.windows.ask_system(window, SystemAsk::SaveText { name, text });
    }

    /// The menus that said that the version was copied say it no longer after a moment. Returns whether one
    /// changed.
    pub(in crate::application) fn forget_copied(&mut self) -> bool {
        let now = self.kernel.clock.monotonic();
        let mut changed = false;
        for window in self.windows.ids() {
            let mut own = self.own::<AccountScope>();
            let Some(own) = own.window(window) else { continue };
            let is_over = |copied: &mut MonotonicInstant| now.saturating_elapsed_since(*copied) >= COPIED_FOR_NS;
            if own.copied_at.take_if(is_over).is_some() {
                self.windows.redraw(window);
                changed = true;
            }
        }
        changed
    }
    /// Reads the menu props of `window` and `(shown, current)` epochs from one atomic reading.
    fn pressed_account_menu(&self, window: WindowId) -> Result<(MenuProps, AccountEpoch, AccountEpoch), HostError> {
        let settings = self.settings.shared_snapshot();
        let frame = self.account_frame();
        let state = self.windows.get(&window).ok_or(HostError::UnknownWindow)?;
        let shown = state.pressed(|drawn| Some(&drawn.account_epoch)).copied().unwrap_or(frame.epoch);
        let props = MenuProps { epoch: shown, ..self.account_menu_from(&frame, state, &settings) };
        Ok((props, shown, frame.epoch))
    }

    fn finish_menu_press(
        &mut self,
        window: WindowId,
        action: &MenuAction,
        shown: AccountEpoch,
        current: AccountEpoch,
    ) -> bool {
        if *action != MenuAction::Toggle && !action.stays_open() {
            self.show_account_menu(window, false);
        }
        if matches!(action, MenuAction::Account(_)) && shown != current {
            self.windows.redraw(window);
            return false;
        }
        true
    }
}

impl DesktopHost {
    /// A press on the picture of `window` or in its menu.
    pub(in crate::application) fn account_menu_intent(
        &self,
        window: WindowId,
        intent: UiIntent,
    ) -> Result<(), HostError> {
        let (props, shown, current) = self.core.borrow().pressed_account_menu(window)?;
        let is_open = props.is_open;
        let Some(action) = feature_account::menu::intent_action(&props, intent) else { return Ok(()) };
        if !self.core.borrow_mut().finish_menu_press(window, &action, shown, current) {
            return Ok(());
        }
        let ask = |ask| {
            self.core.borrow_mut().windows.ask_system(window, ask);
            Ok(())
        };
        match action {
            MenuAction::Toggle => {
                self.core.borrow_mut().show_account_menu(window, !is_open);
                Ok(())
            }
            MenuAction::Account(action) => self.account_action(window, action),
            MenuAction::ShowPage => {
                self.set_surface(window, Surface::Account);
                Ok(())
            }
            MenuAction::ShowSettings => {
                self.set_surface(window, Surface::Settings);
                Ok(())
            }
            MenuAction::Scheme(scheme) => self.settings_action(window, SettingsAction::SetTheme(scheme)),
            MenuAction::CheckForUpdates => self.core.borrow_mut().ask_for_updates(window),
            MenuAction::Help => ask(SystemAsk::OpenLink(FEEDBACK_URL.to_owned())),
            MenuAction::CopyVersion => self.copy_version(window),
        }
    }

    /// Has the system put what this build says of itself on the clipboard, for `window`.
    pub(in crate::application) fn copy_version(&self, window: WindowId) -> Result<(), HostError> {
        let locale = self.window(window).ok_or(HostError::UnknownWindow)?.locale;
        self.core.borrow_mut().windows.ask_system(window, SystemAsk::CopyVersion(build_line(locale)));
        Ok(())
    }

    /// The clipboard took the version `window` had copied, or not.
    pub(crate) fn version_copied(&self, window: WindowId, is_copied: bool) {
        let mut core = self.core.borrow_mut();
        let now = core.kernel.clock.monotonic();
        if !is_copied {
            core.windows.tell(window, HostError::OperationRefused(Message::AccountMenuNotCopied));
        } else if let Some(own) = core.own::<AccountScope>().window(window) {
            own.copied_at = Some(now);
        }
        core.windows.redraw(window);
    }

    /// The system could not ask where the text of `window` goes.
    pub(crate) fn text_not_saved(&self, window: WindowId) {
        self.record_intent_result(window, Err(HostError::OperationRefused(Message::AccountBillsNotExported)));
    }

    /// The user said where `text` goes, in a dialog of `window`.
    pub(crate) fn save_text(&self, window: WindowId, place: PathBuf, text: String) {
        let place = CopyPlace::chosen_now(place);
        let store = self.core.borrow().cloud.file_store();
        let save = move || -> Settle<AccountScope> {
            let saved = save_bytes_with(text.as_bytes(), &place, Some(store.as_ref()));
            let failed = |failure| {
                HostError::OperationRefused(match failure {
                    SystemFailure::Taken => Message::WorkspaceFileCopyTaken,
                    _ => Message::AccountBillsNotExported,
                })
            };
            Box::new(move |_, _, _| saved.err().map(failed))
        };
        // The user has the file whoever is signed in by then.
        let save = Job::on(LaneName::Folder, save).asked_in(window).within(&[]);
        let queued = self.core.borrow_mut().submit(save);
        self.record_intent_result(window, queued.map_err(HostError::from));
    }
}
