//! The dialog above the page of a window: what a chat is to be called, whether it is to be deleted, or whether
//! what is stored is to be cleared.

use codepuppy_contracts::entities::SessionId;
use codepuppy_session::EngineControl;
use codepuppy_ui::components::{AlertDialog, Button, Dialog, TextField};
use codepuppy_ui::{I18nCatalog, Message, Node, UiIntent, nodes};
use codepuppy_workspace::ClearLevel;

/// Key of the dialog, of the field in it and of its buttons.
pub const DIALOG: &str = "app/chat-dialog";
pub const NAME_KEY: &str = "app/chat-dialog-name";
pub const CONFIRM_KEY: &str = "app/chat-dialog:confirm";
pub const CANCEL_KEY: &str = "app/chat-dialog:cancel";

/// Key of the question before a clear, and of its buttons.
pub const CLEAR_DIALOG: &str = "app/clear-dialog";
pub const CLEAR_CONFIRM_KEY: &str = "app/clear-dialog:confirm";
pub const CLEAR_CANCEL_KEY: &str = "app/clear-dialog:cancel";
/// Keys of the buttons of the question that comes first: what is to be cleared.
pub const CLEAR_CREDENTIALS_KEY: &str = "app/clear-dialog:credentials";
pub const CLEAR_DATA_KEY: &str = "app/clear-dialog:data";

const CONFIRM: &str = "app.dialog.confirm";
const CANCEL: &str = "app.dialog.cancel";
const ASK_CREDENTIALS: &str = "app.clear.ask.credentials";
const ASK_DATA: &str = "app.clear.ask.data";
const CLEAR_CREDENTIALS: &str = "app.clear.credentials";
const CLEAR_DATA: &str = "app.clear.data";
const CLEAR_NOTHING: &str = "app.clear.cancel";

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
    /// Which question of its window it is. An answer ends the one it was given to, and no other.
    pub number: u64,
    pub session: SessionId,
    pub question: ChatQuestion,
    /// The answer is on its way to the engine.
    pub is_busy: bool,
    pub has_failed: bool,
}

/// What is asked before a clear.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClearQuestion {
    /// What is to be cleared.
    What,
    /// Whether the credentials are to go.
    Credentials,
    /// Whether everything is to go, with how many bytes that is, once it was counted.
    Data(Option<u64>),
}

impl ClearQuestion {
    pub const fn about(level: ClearLevel) -> ClearQuestion {
        match level {
            ClearLevel::Credentials => ClearQuestion::Credentials,
            ClearLevel::Data => ClearQuestion::Data(None),
        }
    }
}

/// What a press in the dialog means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogPress {
    Confirm,
    Cancel,
    AskToClear(ClearLevel),
    Clear(ClearLevel),
    ClearNothing,
}

impl ChatDialog {
    pub const fn new(number: u64, session: SessionId, question: ChatQuestion) -> ChatDialog {
        ChatDialog { number, session, question, is_busy: false, has_failed: false }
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
        UiIntent::Command(ASK_CREDENTIALS) => Some(DialogPress::AskToClear(ClearLevel::Credentials)),
        UiIntent::Command(ASK_DATA) => Some(DialogPress::AskToClear(ClearLevel::Data)),
        UiIntent::Command(CLEAR_CREDENTIALS) => Some(DialogPress::Clear(ClearLevel::Credentials)),
        UiIntent::Command(CLEAR_DATA) => Some(DialogPress::Clear(ClearLevel::Data)),
        UiIntent::Command(CLEAR_NOTHING) => Some(DialogPress::ClearNothing),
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

/// Draws the question before a clear. `keychain` is whether what opens the stored credentials is in the keychain of
/// the system, where a clear leaves it.
pub fn clear_view(asked: ClearQuestion, keychain: bool, catalog: &I18nCatalog) -> Node {
    let (title, detail, confirm, command) = match asked {
        ClearQuestion::What => {
            let level = |key, words: Message, ask| Button::new(key, words).press(ask);
            return Dialog::new(CLEAR_DIALOG, Message::SettingsClearTitle)
                .description(Message::SettingsClearDetail)
                .footer(nodes![
                    Button::ghost(CLEAR_CANCEL_KEY, Message::CommonCancel).press(CLEAR_NOTHING),
                    level(CLEAR_CREDENTIALS_KEY, Message::SettingsClearCredentialsOnly, ASK_CREDENTIALS),
                    level(CLEAR_DATA_KEY, Message::SettingsClearAllData, ASK_DATA),
                ])
                .close(CLEAR_NOTHING)
                .into();
        }
        ClearQuestion::Credentials => (
            Message::SettingsClearCredentialsTitle,
            catalog.text(Message::SettingsClearCredentialsDetail).to_owned(),
            Message::SettingsClearCredentialsConfirm,
            CLEAR_CREDENTIALS,
        ),
        ClearQuestion::Data(bytes) => {
            let much = match bytes {
                Some(bytes) => catalog.filled(Message::SettingsClearDataSize, &size_text(bytes)),
                None => catalog.text(Message::SettingsClearDataAll).to_owned(),
            };
            let detail = format!("{much}\n\n{}", catalog.text(Message::SettingsClearDataDetail));
            (Message::SettingsClearDataTitle, detail, Message::SettingsClearDataConfirm, CLEAR_DATA)
        }
    };
    let kept = keychain.then(|| catalog.text(Message::SettingsClearKeepsKey));
    let detail = kept.into_iter().fold(detail, |detail, kept| format!("{detail}\n\n{kept}"));
    let asks = AlertDialog::new(CLEAR_DIALOG, title, detail).danger();
    asks.confirm(confirm, command).cancel(CLEAR_NOTHING).into()
}

/// A size as in the released client.
#[allow(clippy::cast_precision_loss, reason = "it is rounded to a few digits")]
pub(super) fn size_text(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let size = bytes as f64;
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{} KB", (size / KB).round()),
        1_048_576..1_073_741_824 => format!("{} MB", (size / KB.powi(2) * 10.0).round() / 10.0),
        _ => format!("{} GB", (size / KB.powi(3) * 100.0).round() / 100.0),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_ui::Locale;

    use super::*;

    /// Each clear says what goes and what stays, and its button starts that one and no other.
    #[test]
    fn the_question_before_a_clear_says_what_goes_and_what_stays() {
        let catalog = I18nCatalog::new(Locale::ZhCn);
        let kept = catalog.text(Message::SettingsClearKeepsKey);
        for (asked, keychain, says) in [
            (ClearQuestion::Credentials, true, "连接器的登录也将清除,需重新授权。"),
            (ClearQuestion::Data(None), false, "将删除全部数据。此操作不可撤销。"),
            (ClearQuestion::Data(Some(13_002_342)), true, "将删除约 12.4 MB 数据。此操作不可撤销。"),
        ] {
            let node = clear_view(asked, keychain, &catalog);
            node.validate().unwrap();
            assert!(catalog.missing_keys(&node).is_empty());
            let drawn = format!("{node:?}");
            assert!(drawn.contains(says), "{asked:?}: {drawn}");
            assert_eq!(drawn.contains(kept), keychain, "{asked:?}");
            let sends = [CLEAR_CREDENTIALS, CLEAR_DATA].map(|command| drawn.contains(command));
            assert_eq!(sends, [asked == ClearQuestion::Credentials, asked != ClearQuestion::Credentials]);
        }
        assert_eq!(press(UiIntent::Command(CLEAR_DATA)), Some(DialogPress::Clear(ClearLevel::Data)));
        assert_eq!(press(UiIntent::Command(CLEAR_CREDENTIALS)), Some(DialogPress::Clear(ClearLevel::Credentials)));
        let sizes = [900, 2_048, 1_572_864, 12 << 20, 1_610_612_736].map(size_text);
        assert_eq!(sizes, ["900 B", "2 KB", "1.5 MB", "12 MB", "1.5 GB"]);
    }

    /// What is to be cleared is asked first (`data-clear-boot.ts`), and nothing is by that.
    #[test]
    fn what_is_to_be_cleared_is_asked_first_and_clears_nothing_itself() {
        let catalog = I18nCatalog::new(Locale::ZhCn);
        let node = clear_view(ClearQuestion::What, true, &catalog);
        node.validate().unwrap();
        assert!(catalog.missing_keys(&node).is_empty());
        let of = |key: &str| {
            let button = node.component::<Button>(key).unwrap();
            let codepuppy_ui::ChoiceLabel::Message(words) = button.label else { panic!("{key}: {:?}", button.label) };
            (catalog.text(Message::from_key(words).unwrap()), press(button.press.unwrap()))
        };
        assert_eq!(of(CLEAR_CANCEL_KEY), ("取消", Some(DialogPress::ClearNothing)));
        let credentials = Some(DialogPress::AskToClear(ClearLevel::Credentials));
        assert_eq!(of(CLEAR_CREDENTIALS_KEY), ("仅凭证(登出并删除密钥)", credentials));
        assert_eq!(of(CLEAR_DATA_KEY), ("全部数据(为卸载做准备)…", Some(DialogPress::AskToClear(ClearLevel::Data))));
    }

    #[test]
    fn a_name_without_a_word_is_none_and_one_answer_is_sent_at_a_time() {
        let session = SessionId::new("ses_1").unwrap();
        let mut dialog = ChatDialog::new(1, session.clone(), ChatQuestion::Rename(String::from("  ")));
        assert_eq!(dialog.control(), None);
        dialog.type_name(String::from(" 周报 "));
        let renamed = EngineControl::Rename { session: session.clone(), name: String::from("周报") };
        assert_eq!(dialog.control(), Some(renamed));
        dialog.is_busy = true;
        assert_eq!(dialog.control(), None);
        let catalog = I18nCatalog::default();
        for question in [ChatQuestion::Rename(String::new()), ChatQuestion::Delete(None)] {
            let failed = ChatDialog { has_failed: true, ..ChatDialog::new(1, session.clone(), question) };
            let node = view(&failed, &catalog);
            node.validate().unwrap();
            assert!(catalog.missing_keys(&node).is_empty());
        }
    }
}
