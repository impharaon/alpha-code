//! What stands in the place of a page that failed: the words of the released client
//! (`renderer/codepuppy-ui/surface-boundary.tsx`), and the page can be drawn again right there.

use codepuppy_ui::components::{Button, EmptyState};
use codepuppy_ui::{IconName, Message, Node, UiIntent, nodes};

pub const BROKEN_KEY: &str = "app/broken";
pub const RELOAD_KEY: &str = "app/broken:reload";
pub const HOME_KEY: &str = "app/broken:home";
/// Beside a page.
pub const RAIL_KEY: &str = "app/rail-broken";
pub const RELOAD_RAIL_KEY: &str = "app/rail-broken:reload";

/// What the buttons send.
pub const RELOAD: &str = "app.broken.reload";
pub const HOME: &str = "app.broken.home";

pub fn page() -> Node {
    let home = Button::new(HOME_KEY, Message::ShellGoneHome).press(HOME);
    broken(BROKEN_KEY, nodes![home, reload(RELOAD_KEY)])
}

/// The rail, which is no page anybody could be sent home from.
pub fn rail() -> Node {
    broken(RAIL_KEY, nodes![reload(RELOAD_RAIL_KEY)])
}

fn reload(key: &'static str) -> Button {
    Button::primary(key, Message::ShellBrokenReload).icon(IconName::Refresh).press(RELOAD)
}

fn broken(key: &'static str, actions: Vec<Node>) -> Node {
    EmptyState::new(key, Message::ShellBrokenTitle)
        .icon(IconName::CircleAlert)
        .description(Message::ShellBrokenDetail)
        .actions(actions)
        .into()
}

/// Whether `intent` is a press on one of them.
pub fn is_of(intent: &UiIntent) -> bool {
    matches!(intent, UiIntent::Command(RELOAD | HOME))
}
