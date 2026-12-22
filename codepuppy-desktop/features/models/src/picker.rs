//! The searchable model picker and the custom endpoint list (T14). Like the composer page, it
//! shows what the models domain decided (which models exist, which can be chosen and why not,
//! which reasoning variants the target model has, how a blocked send recovers) and turns presses
//! into [`PickerAction`]s. Filtering by the search text is the only thing it computes.
//!
//! Model status badges belong to the selected model: the design system's listbox options carry
//! text only, so per-option badges are not expressible yet.

use codepuppy_contracts::models::{
    ModelKey, ModelSource, ProviderId, ReasoningVariantId, SelectedInvalidReason, SendBlockReason,
};
use codepuppy_contracts::primitives::Redacted;
use codepuppy_ui::{
    ActionListButton, Choice, ChoiceLabel, Command, I18nCatalog, Locale, Message, Node, Tone, UiIntent,
};

use crate::Readiness;

/// Accessibility key of the search field; the shell routes typed text to it while focused and
/// turns each edit into [`PickerAction::SetSearchQuery`] with [`edit_search`].
pub const SEARCH_KEY: &str = "models/search";

/// Command id of the "add custom endpoint" button: the closed [`Command::ModelsCustomAdd`].
pub const ADD_CUSTOM_PROVIDER_COMMAND: &str = Command::ModelsCustomAdd.id_str();

const ROOT_KEY: &str = "models/picker-root";
const SELECTED_KEY: &str = "models/picker-selected";
const VARIANT_KEY: &str = "models/variant";
const VARIANT_OPTION_KEY: &str = "models/variant-option";
const BLOCKED_KEY: &str = "models/picker-send-blocked";
const RECOVERY_KEY: &str = "models/picker-recovery";
const CUSTOM_SECTION_KEY: &str = "models/custom";
const CUSTOM_ENABLED_KEY: &str = "models/custom-enabled";
const CUSTOM_DISABLED_KEY: &str = "models/custom-disabled";
const CUSTOM_ADD_KEY: &str = "models/custom-add";

/// One source group: its section, listbox and option keys.
struct Group {
    source: ModelSource,
    section: &'static str,
    list: &'static str,
    option: &'static str,
}

const GROUPS: [Group; 3] = [
    Group {
        source: ModelSource::Platform,
        section: "models/group-platform",
        list: "models/picker-list-platform",
        option: "models/picker-option-platform",
    },
    Group {
        source: ModelSource::Byok,
        section: "models/group-byok",
        list: "models/picker-list-byok",
        option: "models/picker-option-byok",
    },
    Group {
        source: ModelSource::Custom,
        section: "models/group-custom",
        list: "models/picker-list-custom",
        option: "models/picker-option-custom",
    },
];

/// The two per-endpoint buttons of a custom endpoint list: toggle, then remove.
const TOGGLE_PART: &str = "toggle";
const REMOVE_PART: &str = "remove";

/// One model as the models domain decided it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickerRow {
    pub key: ModelKey,
    pub name: String,
    /// Why it cannot be chosen now; `None` when it can.
    pub unavailable: Option<SelectedInvalidReason>,
    pub image_input: bool,
    pub reasoning: bool,
}

impl PickerRow {
    pub const fn selectable(&self) -> bool {
        self.unavailable.is_none()
    }
}

/// One custom endpoint of the user's list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomProviderRow {
    pub provider_id: ProviderId,
    pub display_name: String,
    pub enabled: bool,
}

/// A text field of the custom endpoint form.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CustomProviderField {
    Id,
    Name,
    BaseUrl,
    Model,
    ApiKey,
}

impl CustomProviderField {
    pub const ALL: [CustomProviderField; 5] = [Self::Id, Self::Name, Self::BaseUrl, Self::Model, Self::ApiKey];

    /// Accessibility key of the field; the shell routes typed text to it while focused.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Id => "models/custom-id",
            Self::Name => "models/custom-name",
            Self::BaseUrl => "models/custom-url",
            Self::Model => "models/custom-model",
            Self::ApiKey => "models/custom-key",
        }
    }

    /// The field keyed `key`.
    pub fn from_key(key: &str) -> Option<CustomProviderField> {
        Self::ALL.into_iter().find(|field| field.key() == key)
    }

    pub const fn label(self) -> Message {
        match self {
            Self::Id => Message::ModelsCustomIdLabel,
            Self::Name => Message::ModelsCustomNameLabel,
            Self::BaseUrl => Message::ModelsCustomUrlLabel,
            Self::Model => Message::ModelsCustomModelLabel,
            Self::ApiKey => Message::ModelsCustomKeyLabel,
        }
    }
}

/// What a window typed into the custom endpoint form and has not saved.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CustomProviderForm {
    /// The endpoint being edited; `None` adds a new one.
    pub editing: Option<ProviderId>,
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub model: String,
    pub api_key: Redacted<String>,
}

impl CustomProviderForm {
    pub fn text(&self, field: CustomProviderField) -> &str {
        match field {
            CustomProviderField::Id => &self.id,
            CustomProviderField::Name => &self.name,
            CustomProviderField::BaseUrl => &self.base_url,
            CustomProviderField::Model => &self.model,
            CustomProviderField::ApiKey => self.api_key.expose_secret(),
        }
    }

    pub fn set_text(&mut self, field: CustomProviderField, text: String) {
        match field {
            CustomProviderField::Id => self.id = text,
            CustomProviderField::Name => self.name = text,
            CustomProviderField::BaseUrl => self.base_url = text,
            CustomProviderField::Model => self.model = text,
            CustomProviderField::ApiKey => self.api_key = Redacted::new(text),
        }
    }
}

/// The recovery the models domain offers for a blocked send, as a control this page can show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryLink {
    /// Sign in (keeps the draft).
    SignIn,
    /// Open the account page (account state or the existing billing entry).
    OpenAccount,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickerProps {
    pub readiness: Readiness,
    pub rows: Vec<PickerRow>,
    pub selected: Option<ModelKey>,
    /// The search text, verbatim.
    pub query: String,
    /// Reasoning variants of the model a send would use, in catalog order.
    pub variant_choices: Vec<ReasoningVariantId>,
    /// The active variant; `None` is the model's default level.
    pub variant: Option<ReasoningVariantId>,
    pub send_block: Option<SendBlockReason>,
    pub recovery: Option<RecoveryLink>,
    pub custom_providers: Vec<CustomProviderRow>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickerAction {
    Select(ModelKey),
    /// `None` asks for the model's default level.
    SelectVariant(Option<ReasoningVariantId>),
    SetSearchQuery(String),
    AddCustomProvider,
    ToggleCustomProvider {
        provider_id: ProviderId,
        enabled: bool,
    },
    RemoveCustomProvider(ProviderId),
}

/// An edit typed into the focused search field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchEdit {
    /// Committed text (typing or an input method), appended.
    Append(String),
    /// Remove the last character.
    DeleteBackward,
    Clear,
}

/// The query after `edit`.
pub fn edit_search(props: &PickerProps, edit: SearchEdit) -> PickerAction {
    let mut query = props.query.clone();
    match edit {
        SearchEdit::Append(text) => query.push_str(&text),
        SearchEdit::DeleteBackward => {
            query.pop();
        }
        SearchEdit::Clear => query.clear(),
    }
    PickerAction::SetSearchQuery(query)
}

/// Whether `row` matches `query`: case-insensitively, in its name, its `provider/model`
/// reference, or its source group's name in any display language. A blank query matches all.
pub fn matches_query(row: &PickerRow, query: &str) -> bool {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return true;
    }
    let reference = format!("{}/{}", row.key.provider_id.as_str(), row.key.model_id.as_str());
    let group = Message::model_source(row.key.source);
    row.name.to_lowercase().contains(&needle)
        || reference.to_lowercase().contains(&needle)
        || Locale::ALL.iter().any(|locale| I18nCatalog::new(*locale).text(group).to_lowercase().contains(&needle))
}

/// The rows of `source` that match the query, in the domain's order.
fn group_rows(props: &PickerProps, source: ModelSource) -> impl Iterator<Item = &PickerRow> {
    props.rows.iter().filter(move |row| row.key.source == source && matches_query(row, &props.query))
}

fn custom_rows(props: &PickerProps, enabled: bool) -> impl Iterator<Item = &CustomProviderRow> {
    props.custom_providers.iter().filter(move |row| row.enabled == enabled)
}

fn selected_node(props: &PickerProps, selected: &ModelKey) -> Node {
    let row = props.rows.iter().find(|row| &row.key == selected);
    let name = row.map_or_else(
        || format!("{}/{}", selected.provider_id.as_str(), selected.model_id.as_str()),
        |row| row.name.clone(),
    );
    let mut children = vec![Node::Text { key: "models/picker-selected-name", text: name }];
    if let Some(row) = row {
        if let Some(reason) = row.unavailable {
            let label = ChoiceLabel::Message(Message::selected_invalid(reason).key());
            children.push(Node::Badge { key: "models/badge-unavailable", tone: Tone::Warning, label });
        }
        if row.image_input {
            let label = ChoiceLabel::Message(Message::ModelsBadgeImage.key());
            children.push(Node::Badge { key: "models/badge-image", tone: Tone::Info, label });
        }
        if row.reasoning {
            let label = ChoiceLabel::Message(Message::ModelsBadgeReasoning.key());
            children.push(Node::Badge { key: "models/badge-reasoning", tone: Tone::Info, label });
        }
    }
    Node::Row { key: SELECTED_KEY, children }
}

fn variant_node(props: &PickerProps) -> Node {
    let mut tabs =
        vec![Choice::message(VARIANT_OPTION_KEY, Message::ModelsVariantDefault.key(), props.variant.is_none(), true)];
    tabs.extend(props.variant_choices.iter().map(|variant| {
        Choice::text(VARIANT_OPTION_KEY, variant.as_str(), props.variant.as_ref() == Some(variant), true)
    }));
    Node::Tabs { key: VARIANT_KEY, label_message: Message::ModelsVariantLabel.key(), tabs }
}

fn recovery_node(link: RecoveryLink) -> Node {
    let command = match link {
        RecoveryLink::SignIn => Command::AccountSignIn,
        RecoveryLink::OpenAccount => Command::SurfaceAccount,
    };
    Node::Button { key: RECOVERY_KEY, message: command.label().key(), command: command.id_str(), enabled: true }
}

fn custom_list(key: &'static str, label: Message, toggle: Message, rows: Vec<String>) -> Node {
    Node::ActionList {
        key,
        label_message: label.key(),
        buttons: vec![
            ActionListButton { part: TOGGLE_PART, message: toggle.key() },
            ActionListButton { part: REMOVE_PART, message: Message::ModelsCustomRemove.key() },
        ],
        entries: rows,
        enabled: true,
    }
}

fn custom_section(props: &PickerProps) -> Node {
    let mut children = Vec::new();
    let enabled: Vec<String> = custom_rows(props, true).map(|row| row.display_name.clone()).collect();
    if !enabled.is_empty() {
        children.push(custom_list(
            CUSTOM_ENABLED_KEY,
            Message::ModelsCustomEnabled,
            Message::CustomizationDisable,
            enabled,
        ));
    }
    let disabled: Vec<String> = custom_rows(props, false).map(|row| row.display_name.clone()).collect();
    if !disabled.is_empty() {
        children.push(custom_list(
            CUSTOM_DISABLED_KEY,
            Message::ModelsCustomDisabled,
            Message::CustomizationEnable,
            disabled,
        ));
    }
    children.push(Node::Button {
        key: CUSTOM_ADD_KEY,
        message: Message::ModelsCustomAdd.key(),
        command: ADD_CUSTOM_PROVIDER_COMMAND,
        enabled: true,
    });
    Node::Section { key: CUSTOM_SECTION_KEY, title_message: Message::ModelsSourceCustom.key(), children }
}

/// The picker tree.
pub(crate) fn view_picker(props: &PickerProps) -> Node {
    let mut children = vec![Node::TextInput {
        key: SEARCH_KEY,
        label_message: Message::ModelsSearchLabel.key(),
        value: props.query.clone(),
        placeholder_message: Message::ModelsSearchPlaceholder.key(),
        editable: true,
    }];
    match props.readiness {
        Readiness::Loading => {
            children.push(Node::Notice { key: "models/picker-loading", message: Message::CommonLoading.key() });
        }
        Readiness::Ready => {
            for group in &GROUPS {
                let choices: Vec<Choice> = group_rows(props, group.source)
                    .map(|row| {
                        let selected = props.selected.as_ref() == Some(&row.key);
                        Choice::text(group.option, row.name.clone(), selected, row.selectable())
                    })
                    .collect();
                if choices.is_empty() {
                    continue;
                }
                children.push(Node::Section {
                    key: group.section,
                    title_message: Message::model_source(group.source).key(),
                    children: vec![Node::Listbox { key: group.list, message: Message::ModelsListLabel.key(), choices }],
                });
            }
        }
    }
    if let Some(selected) = &props.selected {
        children.push(selected_node(props, selected));
    }
    if !props.variant_choices.is_empty() {
        children.push(variant_node(props));
    }
    if let Some(reason) = props.send_block {
        children.push(Node::Alert { key: BLOCKED_KEY, message: Message::send_block(reason).key() });
        if let Some(link) = props.recovery {
            children.push(recovery_node(link));
        }
    }
    children.push(custom_section(props));
    Node::Column { key: ROOT_KEY, children }
}

/// The picker action a rendered control asks for, or `None` when the intent is not this view's
/// (the recovery button's sign-in and account commands are the shell's). Callers outside this
/// feature reach it through [`crate::intent_action`], as [`crate::FeatureAction::Picker`].
pub(crate) fn picker_intent_action(props: &PickerProps, intent: UiIntent) -> Option<PickerAction> {
    match intent {
        UiIntent::Command(ADD_CUSTOM_PROVIDER_COMMAND) => Some(PickerAction::AddCustomProvider),
        UiIntent::Command(_) => None,
        UiIntent::Choose { listbox: VARIANT_KEY, index } => match index.checked_sub(1) {
            None => Some(PickerAction::SelectVariant(None)),
            Some(position) => {
                props.variant_choices.get(position).cloned().map(|v| PickerAction::SelectVariant(Some(v)))
            }
        },
        UiIntent::Choose { listbox, index } if listbox == CUSTOM_ENABLED_KEY || listbox == CUSTOM_DISABLED_KEY => {
            let enabled = listbox == CUSTOM_ENABLED_KEY;
            let row = custom_rows(props, enabled).nth(index / 2)?;
            let provider_id = row.provider_id.clone();
            Some(if index % 2 == 0 {
                PickerAction::ToggleCustomProvider { provider_id, enabled: !enabled }
            } else {
                PickerAction::RemoveCustomProvider(provider_id)
            })
        }
        UiIntent::Choose { listbox, index } => {
            let group = GROUPS.iter().find(|group| group.list == listbox)?;
            let row = group_rows(props, group.source).nth(index)?;
            row.selectable().then(|| PickerAction::Select(row.key.clone()))
        }
    }
}

#[cfg(test)]
mod tests;
