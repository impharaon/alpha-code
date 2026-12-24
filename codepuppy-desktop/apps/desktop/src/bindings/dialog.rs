//! The dialog above the page of a window: what a chat is to be called, or whether it is to be deleted.

use codepuppy_contracts::entities::SessionId;
use codepuppy_session::EngineControl;
use codepuppy_ui::components::{AlertDialog, Button, Dialog, TextField};
use codepuppy_ui::{I18nCatalog, Message, Node, UiIntent, nodes};

/// Key of the dialog, of the field in it and of its buttons.
pub const DIALOG: &str = "app/chat-dialog";
pub const NAME_KEY: &str = "app/chat-dialog-name";
pub const CONFIRM_KEY: &str = "app/chat-dialog:confirm";
pub const CANCEL_KEY: &str = "app/chat-dialog:cancel";

const CONFIRM: &str = "app.dialog.confirm";
const CANCEL: &str = "app.dialog.cancel";

/// What is asked about a chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatQuestion {
    /// What it is to be called: what is typed so far.
    Rename(String),
    /// Whether it is to be deleted, with its name if it has one.
    Delete(Option<String>),
}

/// A question about one chat, with what became of the answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatDialog {
    pub session: SessionId,
    pub question: ChatQuestion,
    /// The answer is on its way to the engine.
    pub is_busy: bool,
    pub has_failed: bool,
}

/// What a press in the dialog means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogPress {
    Confirm,
    Cancel,
}

impl ChatDialog {
    pub const fn new(session: SessionId, question: ChatQuestion) -> ChatDialog {
        ChatDialog { session, question, is_busy: false, has_failed: false }
    }

    /// What is typed in its field, if it has one.
    pub fn name(&self) -> Option<&str> {
        match &self.question {
            ChatQuestion::Rename(name) => Some(name),
            ChatQuestion::Delete(_) => None,
        }
    }

    pub fn type_name(&mut self, typed: String) {
        if let ChatQuestion::Rename(name) = &mut self.question {
            *name = typed;
            self.has_failed = false;
        }
    }

    /// Whether `other` asks the same about the same chat, whatever is typed or came of it.
    pub fn is_about(&self, other: &ChatDialog) -> bool {
        self.session == other.session
            && std::mem::discriminant(&self.question) == std::mem::discriminant(&other.question)
    }

    /// What the engine is asked to do; `None` while there is nothing to do or it is being done.
    pub fn control(&self) -> Option<EngineControl> {
        let session = self.session.clone();
        match &self.question {
            _ if self.is_busy => None,
            ChatQuestion::Rename(name) => {
                let name = name.trim();
                (!name.is_empty()).then(|| EngineControl::Rename { session, name: name.to_owned() })
            }
            ChatQuestion::Delete(_) => Some(EngineControl::Delete { session }),
        }
    }
}

/// What `intent` means in the dialog.
pub fn press(intent: UiIntent) -> Option<DialogPress> {
    match intent {
        UiIntent::Command(CONFIRM) => Some(DialogPress::Confirm),
        UiIntent::Command(CANCEL) => Some(DialogPress::Cancel),
        _ => None,
    }
}

/// Draws `dialog`.
pub fn view(dialog: &ChatDialog, catalog: &I18nCatalog) -> Node {
    let failure = |message| dialog.has_failed.then_some(message);
    match &dialog.question {
        ChatQuestion::Rename(name) => {
            let field = TextField::new(NAME_KEY, Message::ShellRenameField, name.clone())
                .error(failure(Message::ShellRenameFailed))
                .read_only(dialog.is_busy)
                .submit(CONFIRM);
            let save = Button::primary(CONFIRM_KEY, Message::ShellSave)
                .busy(dialog.is_busy)
                .enabled(dialog.is_busy || dialog.control().is_some())
                .press(CONFIRM);
            Dialog::new(DIALOG, Message::ShellRenameTitle)
                .children(nodes![field])
                .footer(nodes![Button::ghost(CANCEL_KEY, Message::CommonCancel).press(CANCEL), save])
                .close(CANCEL)
                .into()
        }
        ChatQuestion::Delete(name) => {
            let name = name.as_deref().unwrap_or_else(|| catalog.text(Message::ConversationUntitled));
            let detail = catalog.filled(Message::ShellDeleteDetail, name);
            AlertDialog::new(DIALOG, Message::ShellDeleteTitle, detail)
                .danger()
                .confirm(Message::ShellChatDelete, CONFIRM)
                .cancel(CANCEL)
                .busy(dialog.is_busy)
                .error(failure(Message::ShellDeleteFailed))
                .into()
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_name_without_a_word_is_none_and_one_answer_is_sent_at_a_time() {
        let session = SessionId::new("ses_1").unwrap();
        let mut dialog = ChatDialog::new(session.clone(), ChatQuestion::Rename(String::from("  ")));
        assert_eq!(dialog.control(), None);
        dialog.type_name(String::from(" 周报 "));
        let renamed = EngineControl::Rename { session: session.clone(), name: String::from("周报") };
        assert_eq!(dialog.control(), Some(renamed));
        dialog.is_busy = true;
        assert_eq!(dialog.control(), None);
        let catalog = I18nCatalog::default();
        for question in [ChatQuestion::Rename(String::new()), ChatQuestion::Delete(None)] {
            let failed = ChatDialog { has_failed: true, ..ChatDialog::new(session.clone(), question) };
            let node = view(&failed, &catalog);
            node.validate().unwrap();
            assert!(catalog.missing_keys(&node).is_empty());
        }
    }
}
