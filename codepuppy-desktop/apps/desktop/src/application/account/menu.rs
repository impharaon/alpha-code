//! The menu of the picture at the foot of a window, and what a window has the system do for the account: the
//! bills as a file, the version on the clipboard, the page for feedback.

use std::path::PathBuf;

use codepuppy_contracts::system::SystemFailure;
use codepuppy_platform::system::files::{CopyPlace, save_bytes_with};
use codepuppy_ui::I18nCatalog;
use feature_account::AccountViewState;
use feature_account::menu::{MenuAction, MenuProps};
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
            self.account.is_sign_in_unreadable(),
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

    /// Has the system ask where the bills of the account `window` shows go as a table: all that were said, however
    /// many of them the page has.
    pub(super) fn export_bills(&mut self, window: WindowId) -> Result<(), HostError> {
        let props = self.pressed_account_page(window)?;
        let locale = self.windows.get(&window).map(|state| state.summary.locale).unwrap_or_default();
        let AccountViewState::SignedIn(view) = props.state else { return Ok(()) };
        let Some(said) = &self.account.reads.shown(Some(view.epoch)).ledger.said else { return Ok(()) };
        let catalog = I18nCatalog::new(locale);
        let name = format!("{}.csv", catalog.text(Message::AccountBills));
        let text = feature_account::bills_file(&account_binding::bills(said, locale, usize::MAX), &catalog);
        let failed = Message::AccountBillsNotExported;
        self.windows.ask_system(window, SystemAsk::SaveText { name, text, failed });
        Ok(())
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
}

impl DesktopHost {
    /// A press on the picture of `window` or in its menu.
    pub(in crate::application) fn account_menu_intent(
        &self,
        window: WindowId,
        intent: UiIntent,
    ) -> Result<(), HostError> {
        let props = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            core.account_menu_from(&core.account_frame(), state, &core.settings.shared_snapshot())
        };
        let is_open = props.is_open;
        let Some(action) = feature_account::menu::intent_action(&props, intent) else { return Ok(()) };
        if action != MenuAction::Toggle && !action.stays_open() {
            self.core.borrow_mut().show_account_menu(window, false);
        }
        if !self.accepts(window, action.depends_on()) {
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

    /// The system could not ask where the text of `window` goes, which says `failed`.
    pub(crate) fn text_not_saved(&self, window: WindowId, failed: Message) {
        self.record_intent_result(window, Err(HostError::OperationRefused(failed)));
    }

    /// The user said where `text` goes, in a dialog of `window`. That says `failed` when it is not there then.
    pub(crate) fn save_text(&self, window: WindowId, place: PathBuf, text: String, failed: Message) {
        let place = CopyPlace::chosen_now(place);
        let store = self.core.borrow().cloud.file_store();
        let save = move || -> Settle<AccountScope> {
            let saved = save_bytes_with(text.as_bytes(), &place, Some(store.as_ref()));
            let refused = move |failure| {
                HostError::OperationRefused(match failure {
                    SystemFailure::Taken => Message::WorkspaceFileCopyTaken,
                    _ => failed,
                })
            };
            Box::new(move |_, _, _| saved.err().map(refused))
        };
        // The user has the file whoever is signed in by then.
        let save = Job::on(LaneName::Folder, save).asked_in(window).within(&[]);
        let queued = self.core.borrow_mut().submit(save);
        self.record_intent_result(window, queued.map_err(HostError::from));
    }
}
