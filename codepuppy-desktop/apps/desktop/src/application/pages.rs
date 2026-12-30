//! The places of a window and what stands in them: the one file a page hangs in. [`HostCore::draw`] says
//! what a place shows now and [`DesktopHost::take`] where a press on it goes; the window frame draws every
//! place that has something and needs no change for it (`apps/desktop/README.md`).

use codepuppy_ui::components::Stack;
use codepuppy_ui::{Command, DrawnFor};

use super::*;
use crate::bindings::activity as activity_binding;
use crate::bindings::dialog::{self as dialog_binding, DialogPress};
use crate::bindings::problems as problems_binding;
use crate::bindings::updates::{self as updates_binding, UpdatePress};
use crate::bindings::{
    about as about_binding, broken, connector_sign_in, gone, project_trust as project_trust_binding,
};
use crate::windows::{PresentedPage, PresentedWorkspace};

/// A place of the window frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Place {
    /// The page in the middle.
    Page,
    /// Beside the chat, at the right: files, changes, terminal and preview.
    Rail,
    /// Left of the page: where its mode leads.
    Sidebar,
    /// The foot of the narrow bar: the picture of the account with its menu.
    Account,
    /// The right end of the title bar.
    Tools,
    /// The lower right corner: what became of something the user does not see on the page.
    Notices,
    /// Bottom center over any non-conversation page: the waiting approval of this window's project.
    Approval,
    /// Above everything, until it is answered.
    Dialog,
    /// The search over everything, above that.
    Palette,
    /// Above everything for a moment: something went well.
    Toasts,
}

impl Place {
    pub const ALL: [Place; 10] = [
        Place::Page,
        Place::Rail,
        Place::Sidebar,
        Place::Account,
        Place::Tools,
        Place::Notices,
        Place::Approval,
        Place::Dialog,
        Place::Palette,
        Place::Toasts,
    ];
}

/// What the places of one window are drawn from in one frame.
pub(super) struct Drawing<'a> {
    pub(super) window: WindowId,
    pub(super) state: &'a WindowState,
    pub(super) account: &'a account::AccountFrame,
    /// The models as this window resolves them ([`HostCore::window_models`]).
    pub(super) models: &'a ModelsSnapshot,
    /// What the rail is drawn from, while it is open.
    pub(super) workspace: Option<&'a PresentedWorkspace>,
    /// What the page in the middle is drawn from, where its presses go by it.
    pub(super) page: Option<&'a PresentedPage>,
    /// Where the sidebar leads.
    pub(super) sidebar: &'a Sidebar,
    /// What does not work.
    pub(super) problems: &'a [ProblemView],
}

impl Drawing<'_> {
    /// The page `surface`.
    fn shows(&self, surface: Surface) -> Option<Node> {
        let Drawing { state, page, .. } = *self;
        Some(match surface {
            Surface::Conversation if state.misses_chat() => gone::view(),
            Surface::Conversation => feature_conversation::view(page?.conversation()?),
            Surface::Models => match page? {
                PresentedPage::Providers(props) => feature_models::providers::view(props),
                page => feature_models::view(page.models()?),
            },
            Surface::Workspace => feature_workspace::view(&self.workspace?.props),
            Surface::Customization => feature_customization::view(page?.customization()?),
            Surface::Automations => feature_automation::view(page?.automations()?),
            Surface::Settings => feature_settings::view(&page?.settings()?.props),
            Surface::Account => feature_account::view(page?.account()?),
        })
    }
}

impl HostCore {
    /// Whether `fact` is in `window` still what the page was drawn for that a press was made on. Before anything was
    /// drawn an action is about what is there now.
    fn is_as_drawn(&self, window: WindowId, fact: DrawnFor) -> bool {
        let Some(state) = self.windows.get(&window) else { return true };
        let Some(drawn) = state.pressed(|drawn| Some(drawn)) else { return true };
        match fact {
            DrawnFor::Account => drawn.account_epoch == self.account.live_epoch(),
            DrawnFor::Folder => {
                drawn.draft.as_ref().map(|chat| &chat.workspace) == state.chat.as_ref().map(|chat| &chat.workspace)
            }
            DrawnFor::Chat => drawn.draft == self.draft_key(window),
            DrawnFor::Version => {
                let edited = drawn.workspace.as_ref().and_then(|page| page.props.draft.as_ref());
                edited.is_none_or(|edited| edited.outside == self.written_outside(window, &edited.path))
            }
            DrawnFor::Project => {
                let known = state.parts.extensions().project_known();
                drawn.project.as_ref().map(ProjectQuestion::is_about) == known.map(ProjectQuestion::is_about)
            }
        }
    }

    /// Whose a press in `window` is: of whoever was signed in as the page was drawn that it was made on, which
    /// [`Self::is_as_drawn`] compared. What it asks for is written down for them, whoever is there by then.
    pub(super) fn pressed_by(&self, window: WindowId) -> Option<AccountId> {
        let drawn = self.windows.get(&window).and_then(|state| state.pressed(|drawn| Some(drawn)));
        drawn.map_or_else(|| self.account.signed_in(), |drawn| drawn.account.clone())
    }

    /// What `place` shows under `settings`; `None` leaves it out of the window.
    pub(super) fn draw(&self, place: Place, drawing: &Drawing<'_>, settings: &SettingsSnapshot) -> Option<Node> {
        match place {
            Place::Page => drawing.shows(drawing.state.summary.surface),
            Place::Rail => drawing.shows(Surface::Workspace),
            Place::Sidebar => Some(sidebar_binding::view(drawing.sidebar)),
            Place::Account => {
                Some(feature_account::menu::view(&self.account.menu_from(drawing.account, drawing.state, settings)))
            }
            Place::Notices => {
                let state = drawing.state;
                let failure = state.job_error.clone().or_else(|| self.unsent(drawing));
                let catalog = codepuppy_ui::I18nCatalog::new(state.summary.locale);
                // The guide says itself why a press on it failed.
                let failure = failure.filter(|_| self.guide(drawing, &catalog).is_none());
                failure.map(|failure| status_binding::view(&failure, &catalog))
            }
            Place::Approval => {
                let state = drawing.state;
                if state.summary.surface == Surface::Conversation && !state.misses_chat() {
                    return None;
                }
                let (card, subject) = self.pending_approval_card(state)?;
                Some(feature_conversation::approval_card_node(&card, Some(&subject), state.summary.locale))
            }
            Place::Toasts => drawing.state.parts.shell().toast().cloned().map(status_binding::toasts),
            Place::Dialog => {
                let catalog = codepuppy_ui::I18nCatalog::new(drawing.state.summary.locale);
                let parts = &drawing.state.parts;
                let keychain = codepuppy_platform::host_target() == codepuppy_platform::HostTarget::MacOs;
                let clear =
                    || parts.data_clear().question().map(|asked| dialog_binding::clear_view(asked, keychain, &catalog));
                let project =
                    || parts.extensions().project_question().map(|asked| project_trust_binding::view(asked, &catalog));
                let news = || {
                    let text = self.system.news().text(drawing.state.summary.locale);
                    text.filter(|_| parts.system().reads_news()).map(updates_binding::news_dialog)
                };
                let chat = parts.shell().dialog().map(|asked| dialog_binding::view(asked, &catalog));
                let about = || parts.system().reads_about().then(|| about_binding::view(self.system.news().version()));
                let guide = || self.guide(drawing, &catalog);
                let sign_in = || {
                    let shown = parts.extensions().sign_in()?;
                    Some(connector_sign_in::view(shown, self.extensions.view(), &catalog))
                };
                chat.or_else(clear).or_else(news).or_else(about).or_else(sign_in).or_else(guide).or_else(project)
            }
            Place::Palette => drawing.state.parts.palette().view(),
            Place::Tools => {
                let catalog = codepuppy_ui::I18nCatalog::new(drawing.state.summary.locale);
                let (updates, listens) = (self.system.updates().state(), drawing.state.parts.system().listens());
                let news = || Some(updates_binding::news(self.system.news().offered()?, &catalog));
                let update = updates_binding::update(updates, listens, &catalog).or_else(news);
                let problems = problems_binding::title_bar(drawing.problems, &catalog);
                let goes_on = activity_binding::title_bar(self.shell.goes_on(), &self.activity_folders(), &catalog);
                let chat = drawing.page.and_then(PresentedPage::conversation).and_then(feature_conversation::tools);
                // The problems keep a little away from what comes after them, and so does the list that hangs there.
                let end = if (problems.is_some() || goes_on.is_some()) && chat.is_none() { 4 } else { 0 };
                let tools: Vec<Node> = update.into_iter().chain(goes_on).chain(problems).chain(chat).collect();
                let row = Stack::row("app/tools").gap(8).one_line().padding([0, end, 0, 0]);
                (!tools.is_empty()).then(|| row.children(tools).into())
            }
        }
    }

    /// Why the last send from the chat of a window went nowhere. The conversation page itself shows only what
    /// became of a prompt that left; the models page has a notice of its own for this.
    fn unsent(&self, drawing: &Drawing<'_>) -> Option<HostError> {
        let key = self.draft_key(drawing.window).filter(|_| drawing.state.shows(Surface::Conversation))?;
        let why = self.conversation.unsent(&key)?;
        let still = matches!(why, Unsent::Refused(_)) || self.stopped_send(drawing.window, drawing.models).is_some();
        why.notice(drawing.models.missing_key.is_some()).filter(|_| still)
    }
}

impl Unsent {
    /// What a window says of it beside the chat, if anything. `misses_key` says that the key of the chosen model is
    /// not there.
    pub(super) fn notice(&self, misses_key: bool) -> Option<HostError> {
        let stopped = match self {
            Self::Refused(error) => return Some(error.clone()),
            Self::Stopped(stopped) => *stopped,
        };
        match stopped {
            SendNotice::Blocked(reason) => Some(HostError::OperationRefused(Message::send_block(reason, misses_key))),
            SendNotice::EngineOffline => Some(ControlFailure::EngineOffline.into()),
            SendNotice::EngineStuck => Some(HostError::OperationRefused(Message::ConversationEngineStuck)),
            SendNotice::EngineUnconfirmed => Some(HostError::OperationRefused(Message::ConversationEngineUnconfirmed)),
            SendNotice::NodeMissing => Some(HostError::OperationRefused(Message::ConversationNodeMissing)),
            SendNotice::EngineIncomplete => Some(HostError::OperationRefused(Message::ConversationEngineIncomplete)),
            SendNotice::ChatsNotCopied => Some(HostError::OperationRefused(Message::ConversationChatsNotCopied)),
            SendNotice::CommandUnread => Some(HostError::OperationRefused(Message::ConversationCommandUnread)),
            SendNotice::Held
            | SendNotice::Follows
            | SendNotice::FollowsExtensions
            | SendNotice::AwaitsAccount
            | SendNotice::AwaitsDisk => None,
            SendNotice::Rejected(_) | SendNotice::Unconfirmed(_) => None,
        }
    }
}

impl DesktopHost {
    /// The one place a press is accepted: whether everything it `depends_on` is in `window` still what the page was
    /// drawn for that it was made on. If not, nothing is to be done, and the window is drawn again as it is now.
    pub(super) fn accepts(&self, window: WindowId, depends_on: &[DrawnFor]) -> bool {
        let mut core = self.core.borrow_mut();
        let is_as_drawn = depends_on.iter().all(|fact| core.is_as_drawn(window, *fact));
        if !is_as_drawn {
            core.windows.redraw(window);
        }
        is_as_drawn
    }

    /// Takes a press on `place` of `window`, which showed the page `surface`. A refused one leaves the
    /// domains as they were, and the window says why.
    pub(crate) fn take(&self, window: WindowId, place: Place, surface: Surface, intent: UiIntent) {
        // Where the layout has a region, and what happens on a terminal, is no press.
        match intent {
            UiIntent::Placed { region: feature_workspace::TURN_KEY, width, .. } => {
                return self.place_changes(window, width);
            }
            UiIntent::Placed { region, x, y, width, height } => {
                if place == Place::Rail && region == feature_workspace::PREVIEW_SURFACE_KEY {
                    self.place_preview(window, NativeBounds { x, y, width, height });
                }
                return;
            }
            UiIntent::Terminal { .. } => return self.terminal_act(window, intent),
            _ => {}
        }
        let taken = match place {
            Place::Page | Place::Rail if broken::is_of(&intent) => self.broken_intent(window, place, intent),
            Place::Page => self.take_on_page(window, surface, intent),
            Place::Rail => self.take_on_page(window, Surface::Workspace, intent),
            Place::Sidebar => self.sidebar_intent(window, intent),
            Place::Account => self.account_menu_intent(window, intent),
            Place::Tools if let Some(press) = activity_binding::press(intent) => self.activity_intent(window, press),
            Place::Tools => match problems_binding::press(intent) {
                Some(index) => self.solve_listed(window, index),
                None if updates_binding::press(intent).is_some() => self.update_intent(window, intent),
                None => self.take_on_page(window, surface, intent),
            },
            Place::Dialog if updates_binding::press(intent).is_some() => self.update_intent(window, intent),
            Place::Dialog if about_binding::leaves(intent) => {
                self.core.borrow_mut().own::<SystemScope>().show_about(window, false)
            }
            Place::Dialog if let Some(press) = feature_customization::sign_in::press(intent) => {
                self.core.borrow_mut().press_in_sign_in(window, press)
            }
            Place::Dialog if let Some(answer) = project_trust_binding::press(intent) => {
                let is_as_drawn = self.accepts(window, answer.depends_on());
                if is_as_drawn { self.core.borrow_mut().answer_project_question(window, answer) } else { Ok(()) }
            }
            Place::Dialog => match dialog_binding::press(intent) {
                Some(DialogPress::Confirm) => self.core.borrow_mut().answer_dialog(window),
                Some(DialogPress::Cancel) => self.core.borrow_mut().own::<ShellScope>().leave_dialog(window),
                Some(DialogPress::AskToClear(level)) => self.core.borrow_mut().ask_to_clear(window, level),
                Some(DialogPress::Clear(level)) => self.clear_as_asked(window, level),
                Some(DialogPress::ClearNothing) => self.core.borrow_mut().own::<ClearScope>().clear_nothing(window),
                None => self.guide_intent(window, intent),
            },
            Place::Approval => match intent.command() {
                Some(Command::ApprovalAllowOnce) => self.submit_approval(window, ApprovalAnswer::AllowOnce),
                Some(Command::ApprovalAllowAlways) => self.submit_approval(window, ApprovalAnswer::AllowAlways),
                Some(Command::ApprovalDeny) => self.submit_approval(window, ApprovalAnswer::Deny),
                _ => Ok(()),
            },
            Place::Palette => self.palette_intent(window, intent),
            Place::Notices | Place::Toasts => Ok(()),
        };
        self.record_intent_result(window, taken);
    }

    /// Takes a press on what the window says of an update.
    fn update_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        match updates_binding::press(intent) {
            Some(UpdatePress::Install) => return core.install_update(window),
            Some(UpdatePress::Check) => return core.ask_for_updates(window),
            Some(UpdatePress::Dismiss) => core.own::<SystemScope>().dismiss_update(window),
            Some(UpdatePress::ShowNews) => core.show_news(window),
            Some(UpdatePress::LeaveNews) => core.leave_news(window),
            None => {}
        }
        Ok(())
    }

    /// Takes a press on the page `surface`.
    fn take_on_page(&self, window: WindowId, surface: Surface, intent: UiIntent) -> Result<(), HostError> {
        match surface {
            Surface::Conversation if gone::is_of(&intent) => self.gone_intent(window, intent),
            Surface::Conversation => self.conversation_intent(window, intent),
            Surface::Models => self.models_intent(window, intent),
            Surface::Workspace => self.workspace_intent(window, intent),
            Surface::Customization => self.customization_intent(window, intent),
            Surface::Automations => self.automation_intent(window, intent),
            Surface::Settings => self.settings_intent(window, intent),
            Surface::Account => self.account_intent(window, intent),
        }
    }
}
