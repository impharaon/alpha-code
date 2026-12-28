//! What this application is, where the system has no panel for it.

use codepuppy_ui::components::{Button, Dialog, Text};
use codepuppy_ui::{Message, Node, UiIntent, nodes};

/// Key of the dialog, and of its lines.
pub const ABOUT_DIALOG: &str = "app/about";
pub const VERSION_KEY: &str = "app/about-version";

/// Whose work it is. The panel of macOS says the same.
pub const COPYRIGHT: &str = "© 2025 opencode (MIT). Code Puppy fork build.";

const LEAVE: &str = "app.about.leave";

/// Whether `intent` closes it.
pub fn leaves(intent: UiIntent) -> bool {
    matches!(intent, UiIntent::Command(LEAVE))
}

pub fn view(version: &str) -> Node {
    let close = Button::primary("app/about:leave", Message::CommonClose).press(LEAVE);
    let lines = nodes![
        Text::new(VERSION_KEY, format!("Code Puppy {version}")),
        Text::new("app/about-copyright", String::from(COPYRIGHT)).secondary(),
        Text::new("app/about-licences", Message::AboutLicences).secondary(),
    ];
    Dialog::new(ABOUT_DIALOG, Message::MenuAbout).close(LEAVE).children(lines).footer(nodes![close]).into()
}
