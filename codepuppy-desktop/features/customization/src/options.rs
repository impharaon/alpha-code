//! What the package that is shown lets the user set, as a form: a text field for a text or a number, a switch
//! for a yes or no, and one button that saves what was changed.

use codepuppy_ui::components::{Button, Dialog, SettingRow, Text, TextField};

use super::*;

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
    switch: &'static str,
    input: &'static str,
}

macro_rules! field_keys {
    ($($field:literal)+) => {
        [$(FieldKeys {
            switch: concat!("customization/option-", $field, ":switch"),
            input: concat!("customization/option-", $field, ":input"),
        },)+]
    };
}

static KEYS: [FieldKeys; FIELDS] = field_keys!(
    "00" "01" "02" "03" "04" "05" "06" "07" "08" "09" "10" "11"
    "12" "13" "14" "15" "16" "17" "18" "19" "20" "21" "22" "23"
);

/// The key of the text field of the option at `index`.
pub const fn option_input(index: usize) -> &'static str {
    KEYS[index % FIELDS].input
}

/// The key of the switch of the option at `index`.
pub const fn option_switch(index: usize) -> &'static str {
    KEYS[index % FIELDS].switch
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
}

fn has_changes(rows: &[OptionRow]) -> bool {
    rows.iter().take(FIELDS).any(|row| row.draft.is_some())
}

fn field(row: &OptionRow, keys: &'static FieldKeys) -> Node {
    let help = (!row.help.trim().is_empty()).then(|| row.help.clone());
    if row.kind == OptionKind::Switch {
        return SettingRow::switch(keys.switch, row.title.clone(), row.is_on(), (keys.switch, 0))
            .description(help)
            .into();
    }
    let field = TextField::new(keys.input, row.title.clone(), row.shown()).hint(help).submit(SAVE_COMMAND);
    if row.required { field.required().into() } else { field.into() }
}

/// The form of the package `name` with the options `rows`.
pub(crate) fn dialog(name: &str, rows: &[OptionRow]) -> Option<Node> {
    let line = |row: &OptionRow| {
        let shown = if row.shown().is_empty() { "—" } else { row.shown() };
        format!("{}: {shown}", row.title)
    };
    let mut children: Vec<Node> = rows.iter().zip(&KEYS).map(|(row, keys)| field(row, keys)).collect();
    let beyond: Vec<String> = rows.iter().skip(FIELDS).map(line).collect();
    if !beyond.is_empty() {
        children.push(Text::new(OPTIONS_BEYOND, beyond.join("\n")).muted().into());
    }
    let cancel = Button::ghost("customization/options-cancel", Message::CommonCancel).press(CLOSE_DIALOG);
    let save = Button::primary(OPTIONS_SAVE, Message::CustomizationOptionsSave).enabled(has_changes(rows));
    let dialog = Dialog::new("customization/options", Message::CustomizationOptionsOpen).description(name.to_owned());
    let dialog = dialog.close(CLOSE_DIALOG).children(children).footer(nodes![cancel, save.press(SAVE_COMMAND)]);
    (!rows.is_empty()).then(|| dialog.into())
}

/// What a press on the form asks for.
pub(crate) fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    let (_, package) = props.package().filter(|_| props.dialog == Some(PageDialog::Options))?;
    match intent {
        UiIntent::Command(SAVE_COMMAND) => {
            has_changes(&props.options).then(|| FeatureAction::SaveOptions(package.item.clone()))
        }
        UiIntent::Choose { listbox, index: 0 } => {
            let mut rows = props.options.iter().zip(&KEYS);
            let (row, _) = rows.find(|(row, keys)| row.kind == OptionKind::Switch && keys.switch == listbox)?;
            Some(FeatureAction::SwitchOption { key: row.key.clone(), on: !row.is_on() })
        }
        _ => None,
    }
}
