//! The searchable model picker, the keys of the built-in providers and the custom endpoint list (T14).
//! Like the composer page, it
//! shows what the models domain decided (which models exist, which can be chosen and why not,
//! which reasoning variants the target model has, how a blocked send recovers) and turns presses
//! into [`PickerAction`]s. Filtering by the search text is the only thing it computes.
//!
//! Model status badges belong to the selected model: the design system's listbox options carry
//! text only, so per-option badges are not expressible yet.

use codepuppy_contracts::models::{
    ModelKey, ModelSource, ProviderId, ReasoningVariantId, SelectedInvalidReason, SendBlockReason,
};
use codepuppy_ui::{
    ActionListButton, Choice, ChoiceLabel, Command, DrawnFor, I18nCatalog, Locale, Message, Node, Tone, UiIntent,
};

use crate::Readiness;
use crate::form::{CustomProviderForm, EndpointProtocol, form_intent_action, view_form};

/// Accessibility key of the search field; the shell routes typed text to it while focused and
/// turns each edit into [`PickerAction::SetSearchQuery`] with [`edit_search`].
pub const SEARCH_KEY: &str = "models/search";

/// Command id of the "add custom endpoint" button: the closed [`Command::ModelsCustomAdd`].
pub const ADD_CUSTOM_PROVIDER_COMMAND: &str = Command::ModelsCustomAdd.id_str();

/// Command id of the button beside a damaged endpoint file. It belongs to this page and has no keybind.
const REPAIR_CUSTOM_PROVIDERS_COMMAND: &str = "models.custom.repair";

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
const CUSTOM_DAMAGED_KEY: &str = "models/custom-damaged";
const UNREAD_KEY: &str = "models/unread";
const CUSTOM_REPAIR_KEY: &str = "models/custom-repair";
const BYOK_SECTION_KEY: &str = "models/byok";
const BYOK_CONFIGURED_KEY: &str = "models/byok-configured";
const BYOK_MISSING_KEY: &str = "models/byok-missing";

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

/// A button every endpoint of the custom endpoint lists has.
#[derive(Clone, Copy)]
enum RowButton {
    Edit,
    Toggle,
    Remove,
}

impl RowButton {
    /// In the order they are drawn, which is how a press names them.
    const ALL: [RowButton; 3] = [Self::Edit, Self::Toggle, Self::Remove];

    const fn part(self) -> &'static str {
        match self {
            Self::Edit => "edit",
            Self::Toggle => "toggle",
            Self::Remove => "remove",
        }
    }

    const fn message(self, enabled: bool) -> Message {
        match self {
            Self::Edit => Message::ModelsCustomEdit,
            Self::Toggle if enabled => Message::CustomizationDisable,
            Self::Toggle => Message::CustomizationEnable,
            Self::Remove => Message::ModelsCustomRemove,
        }
    }
}

/// The buttons of a built-in provider that has a key, in the order they are drawn. One without a key has
/// the first alone.
const BYOK_BUTTONS: [ActionListButton; 2] = [
    ActionListButton { part: "edit", message: Message::ModelsByokKeyPlaceholder.key() },
    ActionListButton { part: "remove", message: Message::ModelsByokRemove.key() },
];

/// One model as the models domain decided it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickerRow {
    pub key: ModelKey,
    pub name: String,
    /// What its supplier is called, where the user brings the key.
    pub supplier: Option<String>,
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

/// One built-in provider the user can bring a key of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ByokProviderRow {
    pub provider_id: ProviderId,
    /// A key of it is stored.
    pub configured: bool,
}

/// The recovery the models domain offers for a blocked send, as a control this page can show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryLink {
    /// Sign in (keeps the draft).
    SignIn,
    /// Open the account page (account state or the existing billing entry).
    OpenAccount,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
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
    /// The selected model is one of a provider whose key the user has not entered, or not any more.
    pub misses_key: bool,
    pub recovery: Option<RecoveryLink>,
    pub custom_providers: Vec<CustomProviderRow>,
    /// Every built-in provider; empty until it is known which of them have a key.
    pub byok_providers: Vec<ByokProviderRow>,
    /// The custom endpoint the window is adding or editing, or the built-in provider it types a key of.
    pub form: Option<CustomProviderForm>,
    /// The file of the custom endpoints is damaged: none can be saved before it is set aside.
    pub is_custom_damaged: bool,
    /// That file, or that of the keys, could not be read: what is missing here may be there.
    pub is_unread: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickerAction {
    Select(ModelKey),
    /// `None` asks for the model's default level.
    SelectVariant(Option<ReasoningVariantId>),
    SetSearchQuery(String),
    /// Opens the form for a new endpoint.
    AddCustomProvider,
    /// Opens the form with what is stored of this endpoint.
    EditCustomProvider(ProviderId),
    SetCustomProviderProtocol(EndpointProtocol),
    SaveCustomProvider,
    /// Closes the form and forgets what was typed into it.
    CancelCustomProvider,
    ToggleCustomProvider {
        provider_id: ProviderId,
        enabled: bool,
    },
    RemoveCustomProvider(ProviderId),
    /// Sets the damaged file of the endpoints aside, so that the next one starts a new file.
    RepairCustomProviders,
    /// Opens the form that takes the key of this built-in provider, whether or not it has one.
    EditByokKey(ProviderId),
    SaveByokKey,
    RemoveByokKey(ProviderId),
}

impl PickerAction {
    /// What of the page it was pressed on it counts for. The own services and their keys are the user's, whoever is
    /// signed in, and each is named.
    pub const fn depends_on(&self) -> &'static [DrawnFor] {
        match self {
            Self::Select(_) | Self::SelectVariant(_) => &[DrawnFor::Chat],
            Self::SetSearchQuery(_)
            | Self::AddCustomProvider
            | Self::EditCustomProvider(_)
            | Self::SetCustomProviderProtocol(_)
            | Self::SaveCustomProvider
            | Self::CancelCustomProvider
            | Self::ToggleCustomProvider { .. }
            | Self::RemoveCustomProvider(_)
            | Self::RepairCustomProviders
            | Self::EditByokKey(_)
            | Self::SaveByokKey
            | Self::RemoveByokKey(_) => &[],
        }
    }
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
        || row.supplier.as_ref().is_some_and(|supplier| supplier.to_lowercase().contains(&needle))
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

/// The button of `link`, keyed `key`. The shell opens the account page for either command.
pub(crate) const fn recovery_node(key: &'static str, link: RecoveryLink) -> Node {
    let command = match link {
        RecoveryLink::SignIn => Command::AccountSignIn,
        RecoveryLink::OpenAccount => Command::SurfaceAccount,
    };
    Node::Button { key, message: command.label().key(), command: command.id_str(), enabled: true }
}

/// The endpoints that are switched on, or the ones that are not; `None` without any.
fn custom_list(props: &PickerProps, enabled: bool) -> Option<Node> {
    let entries: Vec<String> = custom_rows(props, enabled).map(|row| row.display_name.clone()).collect();
    let (key, label) = if enabled {
        (CUSTOM_ENABLED_KEY, Message::ModelsCustomEnabled)
    } else {
        (CUSTOM_DISABLED_KEY, Message::ModelsCustomDisabled)
    };
    let button = |button: RowButton| ActionListButton { part: button.part(), message: button.message(enabled).key() };
    (!entries.is_empty()).then(|| Node::ActionList {
        key,
        label_message: label.key(),
        buttons: RowButton::ALL.into_iter().map(button).collect(),
        entries,
        enabled: true,
    })
}

fn custom_section(props: &PickerProps) -> Node {
    let mut children: Vec<Node> = [true, false].into_iter().filter_map(|enabled| custom_list(props, enabled)).collect();
    let unread = || Node::Alert { key: UNREAD_KEY, message: Message::AppRecordUnreadable.key() };
    children.extend(props.is_unread.then(unread));
    if props.is_custom_damaged {
        children.push(Node::Alert { key: CUSTOM_DAMAGED_KEY, message: Message::ModelsCustomDamaged.key() });
        children.push(Node::Button {
            key: CUSTOM_REPAIR_KEY,
            message: Message::ModelsCustomRepair.key(),
            command: REPAIR_CUSTOM_PROVIDERS_COMMAND,
            enabled: true,
        });
    }
    // The open form takes the place of the button that opens one.
    children.push(props.form.as_ref().filter(|form| form.built_in.is_none()).map_or(
        Node::Button {
            key: CUSTOM_ADD_KEY,
            message: Message::ModelsCustomAdd.key(),
            command: ADD_CUSTOM_PROVIDER_COMMAND,
            enabled: true,
        },
        view_form,
    ));
    Node::Section { key: CUSTOM_SECTION_KEY, title_message: Message::ModelsSourceCustom.key(), children }
}

fn byok_rows(props: &PickerProps, configured: bool) -> impl Iterator<Item = &ByokProviderRow> {
    props.byok_providers.iter().filter(move |row| row.configured == configured)
}

/// The built-in providers by whether they have a key, and the form that takes one while it is open.
fn byok_section(props: &PickerProps) -> Option<Node> {
    let list = |configured: bool| {
        let entries: Vec<String> =
            byok_rows(props, configured).map(|row| row.provider_id.as_str().to_owned()).collect();
        let (key, label, buttons) = if configured {
            (BYOK_CONFIGURED_KEY, Message::ModelsByokConfigured, BYOK_BUTTONS.to_vec())
        } else {
            (BYOK_MISSING_KEY, Message::ModelsByokNotConfigured, BYOK_BUTTONS.iter().take(1).copied().collect())
        };
        let label_message = label.key();
        (!entries.is_empty()).then_some(Node::ActionList { key, label_message, buttons, entries, enabled: true })
    };
    let mut children: Vec<Node> = [true, false].into_iter().filter_map(list).collect();
    children.extend(props.form.as_ref().filter(|form| form.built_in.is_some()).map(view_form));
    (!children.is_empty()).then(|| Node::Section {
        key: BYOK_SECTION_KEY,
        title_message: Message::ModelsByokLabel.key(),
        children,
    })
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
        children.push(Node::Alert { key: BLOCKED_KEY, message: Message::send_block(reason, props.misses_key).key() });
        if let Some(link) = props.recovery {
            children.push(recovery_node(RECOVERY_KEY, link));
        }
    }
    children.extend(byok_section(props));
    children.push(custom_section(props));
    Node::Column { key: ROOT_KEY, children }
}

/// The picker action a rendered control asks for, or `None` when the intent is not this view's
/// (the recovery button's sign-in and account commands are the shell's). Callers outside this
/// feature reach it through [`crate::intent_action`], as [`crate::FeatureAction::Picker`].
pub(crate) fn picker_intent_action(props: &PickerProps, intent: UiIntent) -> Option<PickerAction> {
    if let Some(action) = props.form.as_ref().and_then(|form| form_intent_action(form, intent)) {
        return Some(action);
    }
    match intent {
        UiIntent::Command(ADD_CUSTOM_PROVIDER_COMMAND) => Some(PickerAction::AddCustomProvider),
        UiIntent::Command(REPAIR_CUSTOM_PROVIDERS_COMMAND) => Some(PickerAction::RepairCustomProviders),
        UiIntent::Command(_) | UiIntent::Placed { .. } | UiIntent::Terminal { .. } | UiIntent::Diff { .. } => None,
        UiIntent::Choose { listbox: VARIANT_KEY, index } => match index.checked_sub(1) {
            None => Some(PickerAction::SelectVariant(None)),
            Some(position) => {
                props.variant_choices.get(position).cloned().map(|v| PickerAction::SelectVariant(Some(v)))
            }
        },
        UiIntent::Choose { listbox, index } if listbox == CUSTOM_ENABLED_KEY || listbox == CUSTOM_DISABLED_KEY => {
            let enabled = listbox == CUSTOM_ENABLED_KEY;
            let row = custom_rows(props, enabled).nth(index / RowButton::ALL.len())?;
            let provider_id = row.provider_id.clone();
            RowButton::ALL.get(index % RowButton::ALL.len()).map(|button| match button {
                RowButton::Edit => PickerAction::EditCustomProvider(provider_id),
                RowButton::Toggle => PickerAction::ToggleCustomProvider { provider_id, enabled: !enabled },
                RowButton::Remove => PickerAction::RemoveCustomProvider(provider_id),
            })
        }
        UiIntent::Choose { listbox: BYOK_CONFIGURED_KEY, index } => {
            let row = byok_rows(props, true).nth(index / BYOK_BUTTONS.len())?;
            let edits = index.is_multiple_of(BYOK_BUTTONS.len());
            let action = if edits { PickerAction::EditByokKey } else { PickerAction::RemoveByokKey };
            Some(action(row.provider_id.clone()))
        }
        UiIntent::Choose { listbox: BYOK_MISSING_KEY, index } => {
            byok_rows(props, false).nth(index).map(|row| PickerAction::EditByokKey(row.provider_id.clone()))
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
