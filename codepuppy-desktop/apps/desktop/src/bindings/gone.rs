//! The page of a window that went to a chat the engine does not have.

use codepuppy_ui::components::{Button, EmptyState};
use codepuppy_ui::{IconName, Message, Node, UiIntent, nodes};

pub const GONE_KEY: &str = "app/chat-gone";
pub const HOME_KEY: &str = "app/chat-gone:home";
pub const NEW_KEY: &str = "app/chat-gone:new";

/// What the buttons send.
pub const HOME: &str = "app.gone.home";
pub const NEW_CHAT: &str = "app.gone.new-chat";

pub fn view() -> Node {
    let home = Button::new(HOME_KEY, Message::ShellGoneHome).press(HOME);
    let new = Button::primary(NEW_KEY, Message::ConversationNew).icon(IconName::Plus).press(NEW_CHAT);
    EmptyState::new(GONE_KEY, Message::ShellGoneTitle)
        .icon(IconName::CircleAlert)
        .description(Message::ShellGoneDetail)
        .actions(nodes![home, new])
        .into()
}

/// Whether `intent` is a press on this page.
pub fn is_of(intent: &UiIntent) -> bool {
    matches!(intent, UiIntent::Command(HOME | NEW_CHAT))
}
