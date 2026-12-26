//! What the title bar says of an update of the application, and what is new in the one that runs. The words and
//! what shows when are those of the released client (`renderer/shell/rail-menu.tsx` `UpdaterPill`,
//! `renderer/sidebar/updater-state-surface.ts`): a release that is there shows always, how a check goes only
//! to whoever asked for it.

use codepuppy_ui::components::{Align, Button, Dialog, DialogSize, IconButton, Markdown, Stack, Text, TextSize};
use codepuppy_ui::{I18nCatalog, IconName, Message, Node, UiIntent, nodes};

use crate::application::UpdateState;

/// Key of what the title bar says, and of the buttons beside it.
pub const PILL_KEY: &str = "app/update";
pub const WORDS_KEY: &str = "app/update-words";
pub const INSTALL_KEY: &str = "app/update-install";
pub const RETRY_KEY: &str = "app/update-retry";
pub const DISMISS_KEY: &str = "app/update-dismiss";
pub const NEWS_KEY: &str = "app/update-news";
/// Key of what is new in the version that runs.
pub const NEWS_DIALOG: &str = "app/news";

const INSTALL: &str = "app.update.install";
const RETRY: &str = "app.update.retry";
const DISMISS: &str = "app.update.dismiss";
const NEWS: &str = "app.update.news";
const LEAVE_NEWS: &str = "app.update.news.leave";

/// What a press on it means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdatePress {
    Install,
    Check,
    Dismiss,
    ShowNews,
    LeaveNews,
}

/// What `intent` means here.
pub fn press(intent: UiIntent) -> Option<UpdatePress> {
    match intent {
        UiIntent::Command(INSTALL) => Some(UpdatePress::Install),
        UiIntent::Command(RETRY) => Some(UpdatePress::Check),
        UiIntent::Command(DISMISS) => Some(UpdatePress::Dismiss),
        UiIntent::Command(NEWS) => Some(UpdatePress::ShowNews),
        UiIntent::Command(LEAVE_NEWS) => Some(UpdatePress::LeaveNews),
        _ => None,
    }
}

fn dismiss(press: &'static str) -> IconButton {
    IconButton::new(DISMISS_KEY, IconName::X, Message::CommonClose).sm().press(press)
}

fn pill(words: String, rest: Vec<Node>) -> Node {
    let words = Text::new(WORDS_KEY, words).size(TextSize::Small).secondary().one_line();
    let children = std::iter::once(words.into()).chain(rest).collect();
    Stack::row(PILL_KEY).gap(8).align(Align::Center).one_line().children(children).into()
}

/// What the title bar of a window says of `state`; `listens` is whether its user asked for the check.
pub fn update(state: &UpdateState, listens: bool, catalog: &I18nCatalog) -> Option<Node> {
    let (words, rest) = match state {
        UpdateState::Downloading { version, .. } => (catalog.filled(Message::UpdateDownloading, version), Vec::new()),
        UpdateState::Installing { version } => (catalog.filled(Message::UpdateInstalling, version), Vec::new()),
        UpdateState::Ready { version } => {
            let install = Button::primary(INSTALL_KEY, Message::UpdateInstall).xs().press(INSTALL);
            (catalog.filled(Message::UpdateReady, version), nodes![install])
        }
        UpdateState::Checking if listens => (catalog.text(Message::UpdateChecking).to_owned(), Vec::new()),
        UpdateState::UpToDate if listens => (catalog.text(Message::UpdateLatest).to_owned(), nodes![dismiss(DISMISS)]),
        UpdateState::Failed if listens => {
            let retry = Button::new(RETRY_KEY, Message::CommonRetry).xs().press(RETRY);
            (catalog.text(Message::UpdateFailed).to_owned(), nodes![retry, dismiss(DISMISS)])
        }
        UpdateState::Disabled
        | UpdateState::Idle
        | UpdateState::Checking
        | UpdateState::UpToDate
        | UpdateState::Failed => return None,
    };
    Some(pill(words, rest))
}

/// The first start of `version`: what is new in it can be read.
pub fn news(version: &str, catalog: &I18nCatalog) -> Node {
    let read = Button::new(NEWS_KEY, Message::UpdateNewsShow).xs().press(NEWS);
    pill(catalog.filled(Message::UpdateNews, version), nodes![read, dismiss(LEAVE_NEWS)])
}

/// What is new, over the page.
pub fn news_dialog(text: String) -> Node {
    let close = Button::primary("app/news:leave", Message::CommonClose).press(LEAVE_NEWS);
    let dialog = Dialog::new(NEWS_DIALOG, Message::UpdateNewsShow).size(DialogSize::Large).close(LEAVE_NEWS);
    dialog.children(nodes![Markdown::new("app/news-text", text)]).footer(nodes![close]).into()
}
