//! What became of the fields of a file that is imported, in the words of the page.

use codepuppy_extensions::conversion::local::{FieldMatch, FieldUse};
use codepuppy_extensions::foreign::UnmappedField;
use codepuppy_ui::{ChoiceLabel, I18nCatalog, Message};
use feature_customization::{FieldLine, effort_words, memory_words};

pub(super) fn line(say: &I18nCatalog, own: &FieldMatch) -> FieldLine {
    let words = match &own.becomes {
        Ok(becomes) => taken(say, becomes),
        Err(kind) => super::unmapped_words(say, &UnmappedField { field: own.field.clone(), kind: *kind }),
    };
    FieldLine { field: own.field.clone(), words, is_taken: own.becomes.is_ok() }
}

fn taken(say: &I18nCatalog, becomes: &FieldUse) -> ChoiceLabel {
    let of = |message, text: &str| ChoiceLabel::from(say.filled(message, text));
    let all = |message, items: &[String]| of(message, &items.join(", "));
    match becomes {
        FieldUse::Name(name) => of(Message::CustomizationFieldName, name),
        FieldUse::Title(title) => of(Message::CustomizationFieldTitle, title),
        FieldUse::Description => Message::CustomizationFieldDescription.into(),
        FieldUse::Model(None) => Message::CustomizationModelOfChat.into(),
        FieldUse::Model(Some(model)) => of(Message::CustomizationModel, model),
        FieldUse::Effort(effort) => effort_words(say, effort),
        FieldUse::Memory(memory) => memory_words(memory).unwrap_or_else(|| memory.clone().into()),
        FieldUse::Turns(turns) => of(Message::CustomizationTurns, &turns.to_string()),
        FieldUse::InBackground(true) => Message::CustomizationFieldBackground.into(),
        FieldUse::InBackground(false) => Message::CustomizationFieldForeground.into(),
        FieldUse::Tools(tools) if tools.is_empty() => Message::CustomizationFieldNoTools.into(),
        FieldUse::Tools(tools) => all(Message::CustomizationFieldTools, tools),
        FieldUse::Allowed(tools) => all(Message::CustomizationForeignAllowedTools, tools),
        FieldUse::Denied(tools) => all(Message::CustomizationFieldDenied, tools),
        FieldUse::Skills(skills) => all(Message::CustomizationFieldSkills, skills),
        FieldUse::Arguments(names) => all(Message::CustomizationFieldArguments, names),
        FieldUse::Agent(agent) => of(Message::CustomizationFieldAgent, agent),
        FieldUse::Apart => Message::CustomizationFieldApart.into(),
        FieldUse::Files(files) => all(Message::CustomizationFieldFiles, files),
        FieldUse::Connectors(connectors) => all(Message::CustomizationFieldConnectors, connectors),
        FieldUse::ByUser(true) => Message::CustomizationFieldByUser.into(),
        FieldUse::ByUser(false) => Message::CustomizationFieldNotByUser.into(),
        FieldUse::ByModel(true) => Message::CustomizationFieldByModel.into(),
        FieldUse::ByModel(false) => Message::CustomizationFieldNotByModel.into(),
    }
}
