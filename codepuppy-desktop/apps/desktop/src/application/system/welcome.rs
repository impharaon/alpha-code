//! Somebody opens the application for the first time: the guide is over its windows until they leave it, once and for
//! good. It says of the account what the page of the account does.

use codepuppy_ui::I18nCatalog;
use feature_account::guide::{self, GuideAction};
use feature_conversation::PageAction;

use super::super::pages::Drawing;
use super::super::receipts::{Job, Settle, nothing};
use super::*;
use crate::bindings::status::failure_words;

impl HostCore {
    /// Looks once whether the user is to be led.
    pub(super) fn read_welcome(&mut self) {
        if !self.system.welcome.is_unread() {
            return;
        }
        let store = self.system.news.app_state().clone();
        let read = move || -> Settle<SystemScope> {
            let was_left = store.read().ok().map(|document| document.state().onboarding_completed);
            Box::new(move |own, _, _| {
                own.welcome.told(was_left);
                None
            })
        };
        let read = Job::on(LaneName::Host, read).within(&[]).lost_untold().by_itself();
        if self.submit(read).is_ok() {
            self.system.welcome.asked();
        }
    }

    /// The guide in a window, while the user is led.
    pub(in crate::application) fn guide(&self, drawing: &Drawing<'_>, catalog: &I18nCatalog) -> Option<Node> {
        if !self.system.welcome.is_due() {
            return None;
        }
        let account = self.account_props_from(drawing.account, drawing.state.summary.locale);
        let failed = drawing.state.job_error.as_ref().map(|failure| failure_words(failure, catalog));
        guide::view(&account, failed)
    }

    /// The user leaves the guide, in all windows at once.
    fn leave_guide(&mut self) {
        if !self.system.welcome.leave() {
            return;
        }
        let store = self.system.news.app_state().clone();
        let keep = move || -> Settle<SystemScope> {
            // What cannot be written now goes along with the next change of the same file.
            store.update_or_defer(AppStateCommand::CompleteOnboarding).ok();
            nothing()
        };
        self.submit(Job::on(LaneName::Host, keep).within(&[]).lost_untold()).ok();
        self.kernel.redraw();
    }
}

impl DesktopHost {
    /// A press on the guide in `window`.
    pub(in crate::application) fn guide_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let account = {
            let core = self.core.borrow();
            let locale = core.windows.get(&window).ok_or(HostError::UnknownWindow)?.summary.locale;
            core.account_props_from(&core.account_frame(), locale)
        };
        match guide::intent_action(&account, intent) {
            Some(GuideAction::Account(action)) => self.account_action(window, action),
            Some(GuideAction::GoOn) => {
                self.core.borrow_mut().leave_guide();
                self.set_surface(window, Surface::Conversation);
                if self.window(window).is_some_and(|window| window.picks_model()) {
                    return Ok(());
                }
                self.chat_page_action(window, PageAction::ToggleModels)
            }
            Some(GuideAction::Skip) => {
                let mut core = self.core.borrow_mut();
                core.leave_guide();
                core.windows.ask_system(window, SystemAsk::Focus(feature_conversation::COMPOSER));
                Ok(())
            }
            None => Ok(()),
        }
    }
}
