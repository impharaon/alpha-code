//! Why a block of an answer cannot be drawn as what its language says it is.

use super::json::Fault;
use crate::i18n::{I18nCatalog, Message};

/// A sentence, with the place and the name it speaks of.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Reason {
    message: Message,
    index: usize,
    name: String,
}

impl Reason {
    pub fn new(message: Message) -> Reason {
        Reason::at(message, 0, "")
    }

    pub fn at(message: Message, index: usize, name: &str) -> Reason {
        Reason { message, index, name: name.to_owned() }
    }

    pub fn said(&self, catalog: &I18nCatalog) -> String {
        // The name last: it may have braces of its own.
        catalog.text(self.message).replace("{index}", &self.index.to_string()).replace("{name}", &self.name)
    }
}

impl From<Fault> for Reason {
    fn from(fault: Fault) -> Reason {
        Reason::at(Message::AnswerTableNotJson, fault.line, &fault.letter.to_string())
    }
}
