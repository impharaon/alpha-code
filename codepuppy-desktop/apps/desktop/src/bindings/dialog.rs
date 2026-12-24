//! The dialog above the page of a window: what a chat is to be called, or whether it is to be deleted.

use codepuppy_contracts::entities::SessionId;
use codepuppy_session::EngineControl;
use codepuppy_ui::{I18nCatalog, Message, Node, UiIntent};

/// Key of what the dialog says, of the field in it and of its buttons.
pub const DIALOG: &str = "app/chat-dialog";
pub const NAME_KEY: &str = "app/chat-dialog-name";
pub const CONFIRM_KEY: &str = "app/chat-dialog-confirm";
pub const CANCEL_KEY: &str = "app/chat-dialog-cancel";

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
// LOOK: `Dialog` for the name and `AlertDialog` for the other, with their `busy` and `error`.
pub fn view(dialog: &ChatDialog, catalog: &I18nCatalog) -> Node {
    let (title, confirm, failure) = match dialog.question {
        ChatQuestion::Rename(_) => (Message::ShellRenameTitle, Message::ShellSave, Message::ShellRenameFailed),
        ChatQuestion::Delete(_) => (Message::ShellDeleteTitle, Message::ShellChatDelete, Message::ShellDeleteFailed),
    };
    let mut children = vec![Node::Heading { key: "app/chat-dialog-title", message: title.key() }];
    children.push(match &dialog.question {
        ChatQuestion::Rename(name) => Node::TextInput {
            key: NAME_KEY,
            label_message: Message::ShellRenameField.key(),
            value: name.clone(),
            placeholder_message: Message::ShellRenameField.key(),
            editable: !dialog.is_busy,
        },
        ChatQuestion::Delete(name) => {
            let name = name.as_deref().unwrap_or_else(|| catalog.text(Message::ConversationUntitled));
            Node::Text { key: "app/chat-dialog-detail", text: catalog.filled(Message::ShellDeleteDetail, name) }
        }
    });
    if dialog.has_failed {
        children.push(Node::Alert { key: "app/chat-dialog-error", message: failure.key() });
    }
    let button =
        |key, message: Message, command, enabled| Node::Button { key, message: message.key(), command, enabled };
    children.push(Node::Row {
        key: "app/chat-dialog-actions",
        children: vec![
            button(CANCEL_KEY, Message::ShellCancel, CANCEL, true),
            button(CONFIRM_KEY, confirm, CONFIRM, dialog.control().is_some()),
        ],
    });
    Node::Column { key: DIALOG, children }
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
