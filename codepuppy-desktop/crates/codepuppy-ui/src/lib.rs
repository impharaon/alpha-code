//! CodePuppy design system (design §6.1, D2, E4).
//!
//! Features describe pages as a declarative tree of [`Node`]s carrying stable accessibility
//! keys (`domain/control`), typed message keys and command identifiers. The tree is inert
//! data: it performs no I/O and can be inspected headlessly in tests. Keyboard behaviour
//! follows Rune's headless WAI-ARIA primitives; rendering the tree with Rune is this crate's
//! job alone (T02). Features never depend on Rune directly.
//!
//! - [`theme`]: the CodePuppy [`DesktopTheme`] (light and dark palettes, type scale).
//! - [`i18n`]: the typed [`I18nCatalog`] over the closed [`Message`] set.
//! - [`commands`]: the closed [`Command`] set and its keyboard shortcuts.
//! - [`timeline`]: the six-milestone [`StartupTimeline`].
//! - [`widgets`]: accessible keyed Rune controls; [`render`] turns [`Node`] trees into them.
#![forbid(unsafe_code)]

pub mod commands;
pub mod i18n;
pub mod render;
pub mod theme;
pub mod timeline;
pub mod widgets;

/// Rune host surface for the composition root. The design system is the only crate that
/// depends on Rune (D2); the application drives its windows and headless frames through these
/// re-exports and never names Rune itself.
pub mod host {
    pub use rune::rune_a11y::{Node as A11yNode, Role as A11yRole};
    pub use rune::{App, AppSpec, Cx, El, ElementInfo, Env, Ime, Key, KeyEvent, KeyPlatform, Mods, Runtime, Tx};
}

pub use commands::{Command, CommandRegistry, InvalidKeybind, KeybindConflict};
pub use i18n::{I18nCatalog, Locale, Message};
pub use render::{RenderContext, UiIntent, choice_text, option_key, render_node};
pub use theme::{ColorMode, DesktopTheme, Palette, Swatch, ThemeChoice, Tone, ToneColors, Typography};
pub use timeline::{DiagnosticLabel, StartupTimeline, TimelineEntry, TimelineError, validate_records};
pub use widgets::{
    BannerRole, NavTab, action_button, app_frame, choice_pill, info_banner, switch_control, text_preview_box,
};

use codepuppy_contracts::entities::{A11yNodeKey, CommandId, I18nKey, IdError};
use rune_headless::list_nav::{NavAction, NavPolicy};

/// WAI-ARIA role of an interactive or structural node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    Group,
    Heading,
    Text,
    Button,
    Switch,
    Listbox,
    Option,
    Textbox,
    Status,
    Alert,
    Radio,
    Tab,
    TabList,
    TabPanel,
}

impl Role {
    /// WAI-ARIA role name given to the rendered element.
    pub const fn aria(self) -> &'static str {
        match self {
            Self::Group => "group",
            Self::Heading => "heading",
            Self::Text => "text",
            Self::Button => "button",
            Self::Switch => "switch",
            Self::Listbox => "listbox",
            Self::Option => "option",
            Self::Textbox => "textbox",
            Self::Status => "status",
            Self::Alert => "alert",
            Self::Radio => "radio",
            Self::Tab => "tab",
            Self::TabList => "tablist",
            Self::TabPanel => "tabpanel",
        }
    }
}

/// What a choice shows: a translated message, or text that is shown as is (model names,
/// numbers, identifiers).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChoiceLabel {
    Message(&'static str),
    Text(String),
}

/// One choice of a selection list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub key: &'static str,
    pub label: ChoiceLabel,
    pub selected: bool,
    pub enabled: bool,
}

impl Choice {
    /// A choice labelled with the message keyed `message`.
    pub const fn message(key: &'static str, message: &'static str, selected: bool, enabled: bool) -> Choice {
        Choice { key, label: ChoiceLabel::Message(message), selected, enabled }
    }

    /// A choice labelled with `text` as is.
    pub fn text(key: &'static str, text: impl Into<String>, selected: bool, enabled: bool) -> Choice {
        Choice { key, label: ChoiceLabel::Text(text.into()), selected, enabled }
    }

    /// The message key of a translated label.
    pub const fn message_key(&self) -> Option<&'static str> {
        match self.label {
            ChoiceLabel::Message(message) => Some(message),
            ChoiceLabel::Text(_) => None,
        }
    }
}

/// Declarative view node. Keys are `&'static str` in `domain/control` form; message keys
/// are resolved by the catalog at render time. [`Node::validate`] checks every key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Column {
        key: &'static str,
        children: Vec<Node>,
    },
    Heading {
        key: &'static str,
        message: &'static str,
    },
    Text {
        key: &'static str,
        text: String,
    },
    Notice {
        key: &'static str,
        message: &'static str,
    },
    /// A refusal or failure announced at once (`role="alert"`).
    Alert {
        key: &'static str,
        message: &'static str,
    },
    Button {
        key: &'static str,
        message: &'static str,
        command: &'static str,
        enabled: bool,
    },
    Switch {
        key: &'static str,
        message: &'static str,
        on: bool,
        command: &'static str,
    },
    Listbox {
        key: &'static str,
        message: &'static str,
        choices: Vec<Choice>,
    },
    /// An editable text box. `value` is the committed text; `preedit` is the input method's
    /// open composition, shown after it and not yet part of it.
    Textbox {
        key: &'static str,
        message: &'static str,
        value: String,
        preedit: Option<String>,
    },
}

/// Which key of a node failed validation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvalidKey {
    pub key: &'static str,
    pub error: IdError,
}

impl Node {
    /// Stable accessibility key of this node.
    pub const fn key(&self) -> &'static str {
        match self {
            Self::Column { key, .. }
            | Self::Heading { key, .. }
            | Self::Text { key, .. }
            | Self::Notice { key, .. }
            | Self::Alert { key, .. }
            | Self::Button { key, .. }
            | Self::Switch { key, .. }
            | Self::Listbox { key, .. }
            | Self::Textbox { key, .. } => key,
        }
    }

    /// Accessibility role of this node.
    pub const fn role(&self) -> Role {
        match self {
            Self::Column { .. } => Role::Group,
            Self::Heading { .. } => Role::Heading,
            Self::Text { .. } => Role::Text,
            Self::Notice { .. } => Role::Status,
            Self::Alert { .. } => Role::Alert,
            Self::Button { .. } => Role::Button,
            Self::Switch { .. } => Role::Switch,
            Self::Listbox { .. } => Role::Listbox,
            Self::Textbox { .. } => Role::Textbox,
        }
    }

    /// Depth-first search by accessibility key.
    pub fn find(&self, key: &str) -> Option<&Node> {
        if self.key() == key {
            return Some(self);
        }
        match self {
            Self::Column { children, .. } => children.iter().find_map(|child| child.find(key)),
            _ => None,
        }
    }

    /// Checks every accessibility key, message key and command id in the tree, and that
    /// accessibility keys are unique.
    pub fn validate(&self) -> Result<(), InvalidKey> {
        let mut seen = std::collections::BTreeSet::new();
        self.validate_into(&mut seen)
    }

    fn validate_into(&self, seen: &mut std::collections::BTreeSet<&'static str>) -> Result<(), InvalidKey> {
        let key = self.key();
        A11yNodeKey::new(key).map_err(|error| InvalidKey { key, error })?;
        if !seen.insert(key) {
            return Err(InvalidKey { key, error: IdError::Malformed });
        }
        let check_message = |message: &'static str| {
            I18nKey::new(message).map(|_| ()).map_err(|error| InvalidKey { key: message, error })
        };
        let check_command = |command: &'static str| {
            CommandId::new(command).map(|_| ()).map_err(|error| InvalidKey { key: command, error })
        };
        match self {
            Self::Column { children, .. } => children.iter().try_for_each(|child| child.validate_into(seen)),
            Self::Heading { message, .. }
            | Self::Notice { message, .. }
            | Self::Alert { message, .. }
            | Self::Textbox { message, .. } => check_message(message),
            Self::Text { .. } => Ok(()),
            Self::Button { message, command, .. } | Self::Switch { message, command, .. } => {
                check_message(message)?;
                check_command(command)
            }
            Self::Listbox { message, choices, .. } => {
                check_message(message)?;
                choices.iter().try_for_each(|choice| {
                    A11yNodeKey::new(choice.key).map_err(|error| InvalidKey { key: choice.key, error })?;
                    choice.message_key().map_or(Ok(()), check_message)
                })
            }
        }
    }
}

/// What a key press asks a focused listbox to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListboxIntent {
    /// Move the highlight to this row (`None` when the list is empty).
    Move(Option<usize>),
    Activate,
    Dismiss,
}

/// Decodes a key press in a single-selection listbox with Rune's WAI-ARIA list policy:
/// arrows, Home/End and Page Up/Down move without wrapping, Enter activates, Escape dismisses.
pub fn listbox_key(event: &rune::KeyEvent, current: Option<usize>, len: usize, page: usize) -> Option<ListboxIntent> {
    match NavPolicy::list(false).decode(event, page)? {
        NavAction::Move { step, .. } => Some(ListboxIntent::Move(step.target(current, len, false))),
        NavAction::Activate => Some(ListboxIntent::Activate),
        NavAction::Escape => Some(ListboxIntent::Dismiss),
        NavAction::SelectAll => None,
    }
}

/// CodePuppy brand design tokens shared by every page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DesignTokens {
    pub body_font_size: u32,
    pub spacing_unit: u32,
    pub corner_radius: u32,
}

impl DesignTokens {
    /// Tokens for a user-chosen body font size.
    pub const fn for_font_size(body_font_size: u32) -> Self {
        Self { body_font_size, spacing_unit: 4, corner_radius: 6 }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn sample() -> Node {
        Node::Column {
            key: "sample/root",
            children: vec![
                Node::Heading { key: "sample/title", message: "sample.title" },
                Node::Button { key: "sample/go", message: "sample.go", command: "sample.go", enabled: true },
            ],
        }
    }

    #[test]
    fn nodes_are_found_by_stable_key_with_their_role() {
        let tree = sample();
        assert_eq!(tree.find("sample/go").map(Node::role), Some(Role::Button));
        assert!(tree.find("sample/missing").is_none());
        assert_eq!(tree.validate(), Ok(()));
    }

    #[test]
    fn listbox_keys_follow_the_rune_list_policy_without_wrapping() {
        let key = |key| rune::KeyEvent { key, mods: rune::Mods::NONE };
        assert_eq!(listbox_key(&key(rune::Key::Down), Some(0), 3, 10), Some(ListboxIntent::Move(Some(1))));
        assert_eq!(listbox_key(&key(rune::Key::Down), Some(2), 3, 10), Some(ListboxIntent::Move(Some(2))));
        assert_eq!(listbox_key(&key(rune::Key::End), None, 3, 10), Some(ListboxIntent::Move(Some(2))));
        assert_eq!(listbox_key(&key(rune::Key::Up), None, 0, 10), Some(ListboxIntent::Move(None)));
        assert_eq!(listbox_key(&key(rune::Key::Enter), Some(1), 3, 10), Some(ListboxIntent::Activate));
        assert_eq!(listbox_key(&key(rune::Key::Escape), Some(1), 3, 10), Some(ListboxIntent::Dismiss));
    }

    #[test]
    fn malformed_or_duplicate_keys_fail_validation() {
        let bad = Node::Text { key: "nodomain", text: String::new() };
        assert_eq!(bad.validate().unwrap_err().key, "nodomain");
        let duplicate = Node::Column {
            key: "dup/root",
            children: vec![
                Node::Text { key: "dup/a", text: String::new() },
                Node::Text { key: "dup/a", text: String::new() },
            ],
        };
        assert_eq!(duplicate.validate().unwrap_err(), InvalidKey { key: "dup/a", error: IdError::Malformed });
    }
}
