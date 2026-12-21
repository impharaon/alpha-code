//! Settings page. It shows the committed preferences and emits field intents; the settings
//! domain alone merges and commits them.
#![forbid(unsafe_code)]

use codepuppy_contracts::session::PromptDelivery;
use codepuppy_contracts::settings::SettingsWriteError;
use codepuppy_ui::{Choice, Node};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewProps {
    pub followup: PromptDelivery,
    pub font_size: u32,
    pub last_error: Option<SettingsWriteError>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeatureAction {
    SetFollowup(PromptDelivery),
    SetFontSize(u32),
}

const fn error_message(error: SettingsWriteError) -> &'static str {
    match error {
        SettingsWriteError::InvalidInput => "settings.error.invalid-input",
        SettingsWriteError::ReadFailed => "settings.error.read-failed",
        SettingsWriteError::RevisionConflict => "settings.error.revision-conflict",
        SettingsWriteError::WriteFailed => "settings.error.write-failed",
    }
}

pub fn view(props: &ViewProps) -> Node {
    let mut children = vec![
        Node::Heading { key: "settings/title", message: "settings.title" },
        Node::Listbox {
            key: "settings/followup",
            message: "settings.followup.label",
            choices: vec![
                Choice {
                    key: "settings/followup-queue",
                    label: String::from("queue"),
                    selected: props.followup == PromptDelivery::Queue,
                    enabled: true,
                },
                Choice {
                    key: "settings/followup-steer",
                    label: String::from("steer"),
                    selected: props.followup == PromptDelivery::Steer,
                    enabled: true,
                },
            ],
        },
        Node::Text { key: "settings/font-size", text: props.font_size.to_string() },
    ];
    if let Some(error) = props.last_error {
        children.push(Node::Notice { key: "settings/error", message: error_message(error) });
    }
    Node::Column { key: "settings/root", children }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn followup_choice_reflects_the_committed_value() {
        let tree = view(&ViewProps {
            followup: PromptDelivery::Steer,
            font_size: 14,
            last_error: Some(SettingsWriteError::RevisionConflict),
        });
        assert_eq!(tree.validate(), Ok(()));
        let Some(Node::Listbox { choices, .. }) = tree.find("settings/followup").cloned() else {
            panic!("listbox missing")
        };
        assert!(!choices[0].selected && choices[1].selected);
        assert!(tree.find("settings/error").is_some());
    }
}
