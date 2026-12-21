//! Settings page. It shows the committed preferences and the document's health and emits field
//! intents; the settings domain alone merges, validates, commits and repairs them. The theme is
//! a per-window choice the shell owns; it is shown here but never written to the document.
//!
//! [`view`] is the compact page over [`ViewProps`]; [`view_full`] is the full page over
//! [`FullSettingsProps`]: nine sections covering every preference group, the manual service
//! endpoints and the memory projection.
#![forbid(unsafe_code)]

use codepuppy_contracts::session::PromptDelivery;
use codepuppy_contracts::settings::SettingsWriteError;
use codepuppy_ui::{Choice, Command, Message, Node, ThemeChoice, UiIntent};

mod full;

pub use full::{
    AlertKind, EndpointKind, FontSlot, FullSettingsAction, FullSettingsProps, GeneralToggle, MEMORY_MAX_ITEMS,
    MemoryCandidateView, MemoryProjectionStatus, MemoryProjectionView, SettingsSectionTab, SettingsTextField,
    full_intent_action, view_full,
};

/// Font sizes offered by the page; a committed size outside the list is shown too.
pub const FONT_SIZES: [u32; 8] = [12, 13, 14, 15, 16, 18, 20, 24];

const FOLLOWUP_KEY: &str = "settings/followup";
const FONT_SIZE_KEY: &str = "settings/font-size";
const THEME_KEY: &str = "settings/theme";
const NEW_CHAT_KEY: &str = "settings/new-chat";
/// Command id of the auto-save switch.
pub const AUTO_SAVE_COMMAND: &str = "settings.auto-save";
const FOLLOWUPS: [PromptDelivery; 2] = [PromptDelivery::Queue, PromptDelivery::Steer];

/// The state of the preferences document as the settings domain classified it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentHealth {
    /// Not read yet.
    Loading,
    /// Valid, or absent (defaults in effect, nothing written yet).
    Healthy,
    /// The document parses but its `ui` section is invalid; other sections are kept.
    UiInvalid,
    /// The document cannot be parsed.
    Corrupt,
}

/// The committed UI preferences the page edits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Values {
    pub followup: PromptDelivery,
    pub font_size: u32,
    pub auto_save: bool,
    /// New-chat default model as `provider/model`; empty means automatic.
    pub new_chat: String,
}

/// A model the new-chat default may name, as the models domain lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelOption {
    /// `provider/model`, the persisted form.
    pub reference: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewProps {
    pub health: DocumentHealth,
    /// `None` while no valid UI authority is readable (loading, invalid or corrupt).
    pub values: Option<Values>,
    pub theme: ThemeChoice,
    /// Short form of the current revision token, when there is one.
    pub revision: Option<String>,
    pub last_error: Option<SettingsWriteError>,
    pub new_chat_options: Vec<ModelOption>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeatureAction {
    SetFollowup(PromptDelivery),
    SetFontSize(u32),
    SetTheme(ThemeChoice),
    SetAutoSave(bool),
    /// `provider/model`, or empty for automatic.
    SetNewChatModel(String),
    /// Explicit repair: back up the unusable document, then rebuild it.
    Repair,
}

fn font_sizes(current: Option<u32>) -> Vec<u32> {
    let mut sizes = FONT_SIZES.to_vec();
    if let Some(size) = current.filter(|size| !sizes.contains(size)) {
        sizes.push(size);
        sizes.sort_unstable();
    }
    sizes
}

/// `provider/model` references of the new-chat list after "automatic", in order. A committed
/// reference the models domain no longer lists is kept visible (and chosen) as is.
fn new_chat_references(props: &ViewProps) -> Vec<String> {
    let mut references: Vec<String> = props.new_chat_options.iter().map(|option| option.reference.clone()).collect();
    if let Some(values) = &props.values
        && !values.new_chat.is_empty()
        && !references.contains(&values.new_chat)
    {
        references.push(values.new_chat.clone());
    }
    references
}

fn health_notice(health: DocumentHealth) -> Option<Node> {
    let message = match health {
        DocumentHealth::Loading | DocumentHealth::Healthy => return None,
        DocumentHealth::UiInvalid => Message::SettingsHealthUiInvalid,
        DocumentHealth::Corrupt => Message::SettingsHealthCorrupt,
    };
    Some(Node::Alert { key: "settings/health", message: message.key() })
}

fn value_controls(props: &ViewProps, values: &Values) -> Vec<Node> {
    let followup = Node::Listbox {
        key: FOLLOWUP_KEY,
        message: Message::SettingsFollowupLabel.key(),
        choices: vec![
            Choice::message(
                "settings/followup-queue",
                Message::SettingsFollowupQueue.key(),
                values.followup == PromptDelivery::Queue,
                true,
            ),
            Choice::message(
                "settings/followup-steer",
                Message::SettingsFollowupSteer.key(),
                values.followup == PromptDelivery::Steer,
                true,
            ),
        ],
    };
    let font_size = Node::Listbox {
        key: FONT_SIZE_KEY,
        message: Message::SettingsFontSizeLabel.key(),
        choices: font_sizes(Some(values.font_size))
            .into_iter()
            .map(|size| Choice::text("settings/font-size-option", size.to_string(), size == values.font_size, true))
            .collect(),
    };
    let auto_save = Node::Switch {
        key: "settings/auto-save",
        message: Message::SettingsAutoSaveLabel.key(),
        on: values.auto_save,
        command: AUTO_SAVE_COMMAND,
    };
    let mut new_chat_choices = vec![Choice::message(
        "settings/new-chat-automatic",
        Message::SettingsNewChatModelAutomatic.key(),
        values.new_chat.is_empty(),
        true,
    )];
    for reference in new_chat_references(props) {
        let listed = props.new_chat_options.iter().find(|option| option.reference == reference);
        let name = listed.map_or_else(|| reference.clone(), |option| option.name.clone());
        new_chat_choices.push(Choice::text(
            "settings/new-chat-option",
            name,
            values.new_chat == reference,
            listed.is_some(),
        ));
    }
    let new_chat = Node::Listbox {
        key: NEW_CHAT_KEY,
        message: Message::SettingsNewChatModelLabel.key(),
        choices: new_chat_choices,
    };
    vec![followup, font_size, auto_save, new_chat]
}

fn theme_control(theme: ThemeChoice) -> Node {
    Node::Listbox {
        key: THEME_KEY,
        message: Message::SettingsThemeLabel.key(),
        choices: ThemeChoice::ALL
            .into_iter()
            .map(|choice| {
                Choice::message("settings/theme-option", Message::theme_choice(choice).key(), choice == theme, true)
            })
            .collect(),
    }
}

pub fn view(props: &ViewProps) -> Node {
    let mut children = vec![Node::Heading { key: "settings/title", message: Message::SettingsTitle.key() }];
    children.extend(health_notice(props.health));
    if let Some(values) = &props.values {
        children.extend(value_controls(props, values));
    }
    children.push(theme_control(props.theme));
    if let Some(revision) = &props.revision {
        children.push(Node::Text { key: "settings/revision", text: revision.clone() });
    }
    if let Some(error) = props.last_error {
        children.push(Node::Alert { key: "settings/error", message: Message::settings_error(error).key() });
    }
    children.push(Node::Button {
        key: "settings/repair",
        message: Message::SettingsRepair.key(),
        command: Command::SettingsRepair.id_str(),
        enabled: matches!(props.health, DocumentHealth::UiInvalid | DocumentHealth::Corrupt),
    });
    Node::Column { key: "settings/root", children }
}

/// The page action a rendered control asks for, or `None` when the intent is not this page's.
pub fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    match intent {
        UiIntent::Command(AUTO_SAVE_COMMAND) => {
            props.values.as_ref().map(|values| FeatureAction::SetAutoSave(!values.auto_save))
        }
        UiIntent::Command(id) => match Command::from_id_str(id)? {
            Command::SettingsRepair => Some(FeatureAction::Repair),
            _ => None,
        },
        UiIntent::Choose { listbox: FOLLOWUP_KEY, index } => {
            FOLLOWUPS.get(index).copied().map(FeatureAction::SetFollowup)
        }
        UiIntent::Choose { listbox: FONT_SIZE_KEY, index } => {
            let current = props.values.as_ref().map(|values| values.font_size);
            font_sizes(current).get(index).copied().map(FeatureAction::SetFontSize)
        }
        UiIntent::Choose { listbox: THEME_KEY, index } => {
            ThemeChoice::ALL.get(index).copied().map(FeatureAction::SetTheme)
        }
        UiIntent::Choose { listbox: NEW_CHAT_KEY, index: 0 } => Some(FeatureAction::SetNewChatModel(String::new())),
        UiIntent::Choose { listbox: NEW_CHAT_KEY, index } => {
            let reference = new_chat_references(props).get(index.checked_sub(1)?)?.clone();
            props
                .new_chat_options
                .iter()
                .any(|option| option.reference == reference)
                .then_some(FeatureAction::SetNewChatModel(reference))
        }
        UiIntent::Choose { .. } => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_ui::{I18nCatalog, Locale};

    use super::*;

    fn props() -> ViewProps {
        ViewProps {
            health: DocumentHealth::Healthy,
            values: Some(Values {
                followup: PromptDelivery::Steer,
                font_size: 17,
                auto_save: true,
                new_chat: String::from("gone-byok/old"),
            }),
            theme: ThemeChoice::Dark,
            revision: Some(String::from("rev 1a2b3c4d")),
            last_error: Some(SettingsWriteError::RevisionConflict),
            new_chat_options: vec![ModelOption {
                reference: String::from("deepseek-byok/deepseek-chat"),
                name: String::from("deepseek-chat"),
            }],
        }
    }

    #[test]
    fn every_control_reflects_the_committed_value() {
        let tree = view(&props());
        assert_eq!(tree.validate(), Ok(()));
        assert_eq!(I18nCatalog::new(Locale::EnUs).missing_keys(&tree), Vec::<&str>::new());
        let Some(Node::Listbox { choices, .. }) = tree.find(FOLLOWUP_KEY).cloned() else { panic!("followup missing") };
        assert!(!choices[0].selected && choices[1].selected);
        let Some(Node::Listbox { choices, .. }) = tree.find(FONT_SIZE_KEY).cloned() else { panic!() };
        assert_eq!(choices.len(), FONT_SIZES.len() + 1, "an off-list size is shown");
        assert!(
            choices
                .iter()
                .any(|choice| choice.selected && choice.label == codepuppy_ui::ChoiceLabel::Text(String::from("17")))
        );
        let Some(Node::Listbox { choices, .. }) = tree.find(NEW_CHAT_KEY).cloned() else { panic!() };
        assert_eq!(choices.len(), 3);
        assert!(choices[2].selected && !choices[2].enabled, "an unlisted committed model stays visible");
        assert!(matches!(tree.find("settings/auto-save"), Some(Node::Switch { on: true, .. })));
        assert!(matches!(
            tree.find("settings/error"),
            Some(Node::Alert { message: "settings.error.revision-conflict", .. })
        ));
        assert!(matches!(tree.find("settings/repair"), Some(Node::Button { enabled: false, .. })));
    }

    #[test]
    fn an_invalid_document_hides_the_fields_and_offers_repair() {
        let tree = view(&ViewProps { health: DocumentHealth::UiInvalid, values: None, revision: None, ..props() });
        assert!(tree.find(FOLLOWUP_KEY).is_none());
        assert!(tree.find(THEME_KEY).is_some(), "the window theme stays available");
        assert!(matches!(
            tree.find("settings/health"),
            Some(Node::Alert { message: "settings.health.ui-invalid", .. })
        ));
        assert!(matches!(tree.find("settings/repair"), Some(Node::Button { enabled: true, .. })));
        assert_eq!(intent_action(&props(), UiIntent::Command("settings.repair")), Some(FeatureAction::Repair));
    }

    #[test]
    fn intents_map_to_field_actions() {
        let props = props();
        let choose = |listbox, index| intent_action(&props, UiIntent::Choose { listbox, index });
        assert_eq!(choose(FOLLOWUP_KEY, 0), Some(FeatureAction::SetFollowup(PromptDelivery::Queue)));
        assert_eq!(choose(FONT_SIZE_KEY, 5), Some(FeatureAction::SetFontSize(17)));
        assert_eq!(choose(THEME_KEY, 1), Some(FeatureAction::SetTheme(ThemeChoice::Light)));
        assert_eq!(choose(NEW_CHAT_KEY, 0), Some(FeatureAction::SetNewChatModel(String::new())));
        assert_eq!(
            choose(NEW_CHAT_KEY, 1),
            Some(FeatureAction::SetNewChatModel(String::from("deepseek-byok/deepseek-chat")))
        );
        assert_eq!(choose(NEW_CHAT_KEY, 2), None, "an unlisted model cannot be chosen again");
        assert_eq!(choose("models/list-byok", 0), None);
        assert_eq!(
            intent_action(&props, UiIntent::Command(AUTO_SAVE_COMMAND)),
            Some(FeatureAction::SetAutoSave(false))
        );
    }
}
