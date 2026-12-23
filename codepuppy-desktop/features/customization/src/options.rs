//! What the package of the selected entry lets the user set, as a form: a text field for a text or a
//! number, a switch for a yes or no, and one button that saves what was changed. The star is for what the
//! package cannot do without.

use codepuppy_ui::{Choice, Message, Node, UiIntent};

use crate::{FeatureAction, ItemRef, ViewProps};

/// How many options have fields. No published package comes near it; what a package has beyond them is
/// shown and not edited here.
const FIELDS: usize = 24;

/// The button that saves the options.
pub const OPTIONS_SAVE: &str = "customization/options-save";
/// The options without a field, one line each.
pub const OPTIONS_BEYOND: &str = "customization/options-values";
const SAVE_COMMAND: &str = "customization.options.save";
/// What stands for a value that is never shown.
const HIDDEN: &str = "••••••";

/// The keys of the controls of one option, by its index.
struct FieldKeys {
    title: &'static str,
    help: &'static str,
    options: &'static str,
    option: &'static str,
    input: &'static str,
}

macro_rules! field_keys {
    ($($field:literal)+) => {
        [$(FieldKeys {
            title: concat!("customization/option-", $field, ":title"),
            help: concat!("customization/option-", $field, ":help"),
            options: concat!("customization/option-", $field, ":options"),
            option: concat!("customization/option-", $field, ":option"),
            input: concat!("customization/option-", $field, ":input"),
        },)+]
    };
}

const KEYS: [FieldKeys; FIELDS] = field_keys!(
    "00" "01" "02" "03" "04" "05" "06" "07" "08" "09" "10" "11"
    "12" "13" "14" "15" "16" "17" "18" "19" "20" "21" "22" "23"
);

/// The key of the text field of the option at `index`.
pub const fn option_input(index: usize) -> &'static str {
    KEYS[index % FIELDS].input
}

/// The key of the switch of the option at `index`.
pub const fn option_switch(index: usize) -> &'static str {
    KEYS[index % FIELDS].options
}

/// The index of the option whose text field is keyed `key`.
pub fn option_field(key: &str) -> Option<usize> {
    KEYS.iter().position(|keys| keys.input == key)
}

/// What an option takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptionKind {
    Text,
    Number,
    Switch,
}

/// One option of the selected entry, as it applies now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OptionRow {
    /// Tells it from the other options of its package.
    pub key: String,
    pub title: String,
    /// More about it; may be empty.
    pub help: String,
    pub kind: OptionKind,
    /// What it is set to, or the package's own default. A sensitive one only says that it has a value.
    pub value: OptionValue,
    /// What the user typed and did not save. That of a sensitive one is as many dots.
    pub draft: Option<String>,
    pub sensitive: bool,
    pub required: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OptionValue {
    Unset,
    Shown(String),
    Hidden,
}

impl OptionRow {
    /// The text its field shows.
    fn shown(&self) -> &str {
        match (&self.draft, &self.value) {
            (Some(draft), _) => draft,
            (None, OptionValue::Shown(value)) => value,
            (None, OptionValue::Hidden) => HIDDEN,
            (None, OptionValue::Unset) => "",
        }
    }

    fn is_on(&self) -> bool {
        self.shown() == "true"
    }

    fn starred(&self) -> String {
        if self.required { format!("{} *", self.title) } else { self.title.clone() }
    }
}

fn has_changes(rows: &[OptionRow]) -> bool {
    rows.iter().take(FIELDS).any(|row| row.draft.is_some())
}

fn field(row: &OptionRow, keys: &FieldKeys) -> Vec<Node> {
    let help = || (!row.help.trim().is_empty()).then(|| Node::Text { key: keys.help, text: row.help.clone() });
    if row.kind == OptionKind::Switch {
        let choices = vec![Choice::text(keys.option, row.starred(), row.is_on(), true)];
        let message = Message::CustomizationOptionsLabel.key();
        return help().into_iter().chain([Node::Listbox { key: keys.options, message, choices }]).collect();
    }
    let mut nodes = vec![Node::Text { key: keys.title, text: row.starred() }];
    nodes.extend(help());
    nodes.push(Node::TextInput {
        key: keys.input,
        label_message: Message::CustomizationOptionsLabel.key(),
        value: row.shown().to_owned(),
        placeholder_message: Message::CustomizationOptionsLabel.key(),
        editable: true,
    });
    nodes
}

pub(crate) fn node(rows: &[OptionRow]) -> Option<Node> {
    let line = |row: &OptionRow| {
        let shown = if row.shown().is_empty() { "—" } else { row.shown() };
        format!("{}: {shown}", row.starred())
    };
    let mut children: Vec<Node> = rows.iter().zip(&KEYS).flat_map(|(row, keys)| field(row, keys)).collect();
    let beyond: Vec<String> = rows.iter().skip(FIELDS).map(line).collect();
    if !beyond.is_empty() {
        children.push(Node::Text { key: OPTIONS_BEYOND, text: beyond.join("\n") });
    }
    children.push(Node::Button {
        key: OPTIONS_SAVE,
        message: Message::CustomizationOptionsSave.key(),
        command: SAVE_COMMAND,
        enabled: has_changes(rows),
    });
    (!rows.is_empty()).then(|| Node::Section {
        key: "customization/options",
        title_message: Message::CustomizationOptionsLabel.key(),
        children,
    })
}

/// What a press on the form of `item` asks for.
pub(crate) fn intent_action(props: &ViewProps, item: &ItemRef, intent: UiIntent) -> Option<FeatureAction> {
    match intent {
        UiIntent::Command(SAVE_COMMAND) => {
            has_changes(&props.options).then(|| FeatureAction::SaveOptions(item.clone()))
        }
        UiIntent::Choose { listbox, index: 0 } => {
            let mut rows = props.options.iter().zip(&KEYS);
            let (row, _) = rows.find(|(row, keys)| row.kind == OptionKind::Switch && keys.options == listbox)?;
            Some(FeatureAction::SwitchOption { key: row.key.clone(), on: !row.is_on() })
        }
        _ => None,
    }
}
