//! The skill, the agent or the configuration the user takes over from a file: its path is typed or comes from the file
//! window of the system, and what became of its fields is read before anything is installed.

use codepuppy_ui::IconName;
use codepuppy_ui::components::{Align, Button, ConsentItem, Stack, TextField};

use super::*;

/// The button that has the system ask for the file.
pub const IMPORT_CHOOSE_KEY: &str = "customization/import-choose";
pub(crate) const IMPORT_CHOOSE: &str = "customization.import.choose";

/// A field of the front matter of a skill or an agent, and what it is here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldLine {
    pub field: String,
    /// What it is here, or that it was left behind and why.
    pub words: ChoiceLabel,
    pub is_taken: bool,
}

/// The field for the path of the file, and the button beside it.
pub(crate) fn by_path(props: &ViewProps) -> Stack {
    let field = TextField::new(IMPORT_INPUT_KEY, Message::CustomizationImportPath, &props.import_path).submit(IMPORT);
    let is_importing = props.foreign.phase == ForeignPhase::Importing;
    let choose = Button::new(IMPORT_CHOOSE_KEY, Message::CustomizationImportChoose).enabled(!is_importing);
    Stack::row("customization/import-file").gap(8).align(Align::End).children(nodes![
        Stack::column("customization/import-file-path").grow().child(field),
        choose.press(IMPORT_CHOOSE)
    ])
}

/// One line for each field: `tools → …`, or that it does not come along.
pub(crate) fn matched(props: &ViewProps, fields: &[FieldLine]) -> impl Iterator<Item = ConsentItem> {
    let say = props.catalog_of();
    let line = move |own: &FieldLine| {
        let words = list::said(&say, &own.words);
        if own.is_taken {
            ConsentItem::new(format!("{} → {words}", own.field)).icon(IconName::Check)
        } else {
            ConsentItem::new(words).icon(IconName::Info)
        }
    };
    fields.iter().map(line).collect::<Vec<_>>().into_iter()
}
