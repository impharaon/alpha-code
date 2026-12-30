//! Model picker and composer page. It shows what the models and session domains decided and
//! emits intents; it never computes defaults, entitlement, executability or delivery itself.
#![forbid(unsafe_code)]

use codepuppy_contracts::models::{
    ModelKey, ModelSource, PreflightBlockReason, SelectedInvalidReason, SendBlockReason,
};
use codepuppy_contracts::primitives::AmbiguousCause;
use codepuppy_contracts::session::{DefiniteSendError, PromptDelivery};
use codepuppy_ui::{Choice, Command, DrawnFor, Message, Node, UiIntent};

pub mod form;
pub mod picker;
pub mod providers;

pub use form::{CustomProviderField, CustomProviderForm, EndpointProtocol, FormProblem, FormSeen, StoredPart};
pub use picker::{
    ADD_CUSTOM_PROVIDER_COMMAND, ByokProviderRow, CustomProviderRow, PickerAction, PickerProps, PickerRow,
    RecoveryLink, SEARCH_KEY, SearchEdit, edit_search, matches_query,
};

/// Accessibility key of the draft text box; the shell routes typed text to it while focused.
pub const DRAFT_KEY: &str = "models/draft";

const PICKER_KEY: &str = "models/picker";
/// The recovery next to a blocked send, while no open picker offers it.
const RECOVERY_KEY: &str = "models/recovery";
const LIST_KEYS: [(ModelSource, &str, &str); 3] = [
    (ModelSource::Platform, "models/list-platform", "models/option-platform"),
    (ModelSource::Byok, "models/list-byok", "models/option-byok"),
    (ModelSource::Custom, "models/list-custom", "models/option-custom"),
];

/// Readiness of the engine registration facts as decided by the models domain.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Readiness {
    #[default]
    Loading,
    Ready,
}

/// One row of the picker, as the models domain decided it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelRow {
    pub key: ModelKey,
    pub name: String,
    pub selectable: bool,
}

/// Why the last send did not go out, or what became of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendNotice {
    /// It waits to be sent: for the engine, or until it is known which models there are.
    Held,
    /// It waits for the end of a command.
    Follows,
    /// It waits for what was pressed of the extensions before it.
    FollowsExtensions,
    /// It waits for the sign-in, which could not be read.
    AwaitsAccount,
    /// It waits for the disk, which did not take it.
    AwaitsDisk,
    /// The send was stopped before the transport: the models domain has no executable target.
    Blocked(SendBlockReason),
    /// No engine is connected; nothing was sent.
    EngineOffline,
    /// One that ran before may still run, and none starts beside it; nothing was sent.
    EngineStuck,
    /// Nobody could confirm that the one that ran before has gone; nothing was sent, and the next send looks
    /// again.
    EngineUnconfirmed,
    /// The application lacks the Node that runs its engine, which only another installation brings back.
    NodeMissing,
    /// The application lacks its engine or a part of it, which only another installation brings back.
    EngineIncomplete,
    /// The engine would change the chats of an older one, and they could not be copied before; nothing was sent.
    ChatsNotCopied,
    /// The engine did not say whether the message calls a command; nothing was sent.
    CommandUnread,
    /// The engine definitely refused it; the draft is kept.
    Rejected(DefiniteSendError),
    /// The outcome is unknown and is checked read-only; it is never resent automatically.
    Unconfirmed(AmbiguousCause),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewProps {
    pub readiness: Readiness,
    pub rows: Vec<ModelRow>,
    pub selected: Option<ModelKey>,
    pub selected_invalid: Option<SelectedInvalidReason>,
    /// The selected model is one of a provider whose key the user has not entered, or not any more.
    pub misses_key: bool,
    pub preflight: Option<PreflightBlockReason>,
    pub picker_open: bool,
    /// The draft of this window, workspace and session, verbatim.
    pub draft: String,
    /// The input method's open composition in this window's draft, not yet committed to it.
    pub preedit: Option<String>,
    /// The follow-up delivery `mod+enter` and the main send button use (settings domain).
    pub followup: PromptDelivery,
    pub notice: Option<SendNotice>,
    /// What gets a blocked send going again, as the models domain decided it.
    pub recovery: Option<RecoveryLink>,
    /// The searchable picker (T14) drawn in place of the plain source lists while the picker is
    /// open; `None` draws the plain lists.
    pub picker: Option<PickerProps>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeatureAction {
    TogglePicker,
    Select(ModelKey),
    /// Text committed into the draft (typing or an input method), appended.
    AppendDraft(String),
    /// Remove the last character of the draft.
    DeleteBackward,
    /// Send with the user's follow-up delivery.
    Send,
    /// Send with an explicitly chosen delivery.
    SendWith(PromptDelivery),
    /// Check the unconfirmed submission read-only; never resends.
    Reconcile,
    /// What a control of the open searchable picker asks for.
    Picker(PickerAction),
    /// What a control of the page 「模型与服务商」 asks for.
    Providers(providers::ProvidersAction),
}

impl FeatureAction {
    /// What of the page it was pressed on it counts for.
    pub const fn depends_on(&self) -> &'static [DrawnFor] {
        match self {
            Self::Send | Self::SendWith(_) => &[DrawnFor::Account, DrawnFor::Chat],
            Self::Select(_) | Self::AppendDraft(_) | Self::DeleteBackward => &[DrawnFor::Chat],
            Self::Picker(action) => action.depends_on(),
            Self::Providers(action) => action.depends_on(),
            Self::TogglePicker | Self::Reconcile => &[],
        }
    }
}

/// Whether `action` is a picker form save pressed against a drawn `FormSeen` that no longer matches `current`.
pub fn is_stale_picker_save(
    drawn: &ViewProps,
    current: Option<&CustomProviderForm>,
    action: Option<&FeatureAction>,
) -> bool {
    matches!(action, Some(FeatureAction::Picker(PickerAction::SaveCustomProvider | PickerAction::SaveByokKey)))
        && drawn.picker.as_ref().and_then(|p| p.form.as_ref()).map(|f| f.seen) != current.map(|f| f.seen)
}

fn rows_of(props: &ViewProps, source: ModelSource) -> impl Iterator<Item = &ModelRow> {
    props.rows.iter().filter(move |row| row.key.source == source)
}

/// The searchable picker this page draws now: given, and open. Only a drawn picker takes presses.
fn drawn_picker(props: &ViewProps) -> Option<&PickerProps> {
    props.picker.as_ref().filter(|_| props.picker_open)
}

fn notice_node(notice: SendNotice, misses_key: bool) -> Node {
    match notice {
        SendNotice::Held => Node::Notice { key: "models/send-held", message: Message::ConversationHeld.key() },
        SendNotice::Follows => Node::Notice { key: "models/send-held", message: Message::ConversationFollows.key() },
        SendNotice::FollowsExtensions => {
            Node::Notice { key: "models/send-held", message: Message::ConversationFollowsExtensions.key() }
        }
        SendNotice::AwaitsAccount => {
            Node::Notice { key: "models/send-held", message: Message::ModelsPurseUnread.key() }
        }
        SendNotice::AwaitsDisk => Node::Notice { key: "models/send-held", message: Message::CommonSaveFailed.key() },
        SendNotice::Blocked(reason) => {
            Node::Alert { key: "models/send-blocked", message: Message::send_block(reason, misses_key).key() }
        }
        SendNotice::EngineOffline => {
            Node::Alert { key: "models/send-blocked", message: Message::ConversationEngineOffline.key() }
        }
        SendNotice::EngineStuck => {
            Node::Alert { key: "models/send-blocked", message: Message::ConversationEngineStuck.key() }
        }
        SendNotice::EngineUnconfirmed => {
            Node::Alert { key: "models/send-blocked", message: Message::ConversationEngineUnconfirmed.key() }
        }
        SendNotice::NodeMissing => {
            Node::Alert { key: "models/send-blocked", message: Message::ConversationNodeMissing.key() }
        }
        SendNotice::EngineIncomplete => {
            Node::Alert { key: "models/send-blocked", message: Message::ConversationEngineIncomplete.key() }
        }
        SendNotice::ChatsNotCopied => {
            Node::Alert { key: "models/send-blocked", message: Message::ConversationChatsNotCopied.key() }
        }
        SendNotice::CommandUnread => {
            Node::Alert { key: "models/send-blocked", message: Message::ConversationCommandUnread.key() }
        }
        SendNotice::Rejected(error) => {
            Node::Alert { key: "models/send-rejected", message: Message::send_rejected(error).key() }
        }
        SendNotice::Unconfirmed(cause) => {
            Node::Notice { key: "models/send-unconfirmed", message: Message::reconciling(cause).key() }
        }
    }
}

/// The composer page. While the picker is open it shows the searchable picker when one is given,
/// right under the control that opened it, and the plain source lists otherwise. The picker opens
/// before the engine said which models it has: opening it is what asks, and a custom endpoint can be
/// added without an answer.
pub fn view(props: &ViewProps) -> Node {
    let mut children = vec![Node::Button {
        key: PICKER_KEY,
        message: Message::ModelsPickerOpen.key(),
        command: Command::ModelPickerToggle.id_str(),
        enabled: true,
    }];
    if let Some(picker) = drawn_picker(props) {
        children.push(picker::view_picker(picker));
    } else if props.picker_open {
        for (source, list_key, option_key) in LIST_KEYS {
            let choices: Vec<Choice> = rows_of(props, source)
                .map(|row| {
                    Choice::text(
                        option_key,
                        row.name.clone(),
                        props.selected.as_ref() == Some(&row.key),
                        row.selectable,
                    )
                })
                .collect();
            if !choices.is_empty() {
                children.push(Node::Listbox { key: list_key, message: Message::model_source(source).key(), choices });
            }
        }
    }
    if let Some(selected) = &props.selected {
        let name = props.rows.iter().find(|row| &row.key == selected).map_or_else(
            || format!("{}/{}", selected.provider_id.as_str(), selected.model_id.as_str()),
            |row| row.name.clone(),
        );
        children.push(Node::Text { key: "models/selected", text: name });
    }
    if let Some(reason) = props.selected_invalid {
        children.push(Node::Notice {
            key: "models/selected-invalid",
            message: Message::send_block(SendBlockReason::Selected(reason), props.misses_key).key(),
        });
    }
    if let Some(reason) = props.preflight {
        children.push(Node::Notice { key: "models/preflight", message: Message::preflight(reason).key() });
    }
    children.push(Node::Textbox {
        key: DRAFT_KEY,
        message: Message::ConversationComposerLabel.key(),
        value: props.draft.clone(),
        preedit: props.preedit.clone(),
    });
    let has_draft = !props.draft.trim().is_empty();
    children.push(Node::Button {
        key: "models/send",
        message: Message::ConversationSend.key(),
        command: Command::ConversationSend.id_str(),
        enabled: has_draft,
    });
    for (delivery, key, command) in [
        (PromptDelivery::Queue, "models/send-queue", Command::ConversationSendQueue),
        (PromptDelivery::Steer, "models/send-steer", Command::ConversationSendSteer),
    ] {
        children.push(Node::Button {
            key,
            message: Message::send_with(delivery).key(),
            command: command.id_str(),
            enabled: has_draft,
        });
    }
    children.push(Node::Notice { key: "models/followup", message: Message::status_followup(props.followup).key() });
    if let Some(notice) = props.notice {
        children.push(notice_node(notice, props.misses_key));
        // An open picker already offers it next to the same reason.
        if let (SendNotice::Blocked(_), None, Some(link)) = (notice, drawn_picker(props), props.recovery) {
            children.push(picker::recovery_node(RECOVERY_KEY, link));
        }
        if matches!(notice, SendNotice::Unconfirmed(_)) {
            children.push(Node::Button {
                key: "models/reconcile",
                message: Message::ConversationReconcileNow.key(),
                command: Command::ConversationReconcile.id_str(),
                enabled: true,
            });
        }
    }
    Node::Column { key: "models/root", children }
}

/// The page action a rendered control asks for, or `None` when the intent is not this page's. The
/// controls of the open searchable picker come first and arrive as [`FeatureAction::Picker`].
pub fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    if let Some(action) = drawn_picker(props).and_then(|picker| picker::picker_intent_action(picker, intent)) {
        return Some(FeatureAction::Picker(action));
    }
    match intent {
        UiIntent::Command(id) => match Command::from_id_str(id)? {
            Command::ModelPickerToggle => Some(FeatureAction::TogglePicker),
            Command::ConversationSend => Some(FeatureAction::Send),
            Command::ConversationSendQueue => Some(FeatureAction::SendWith(PromptDelivery::Queue)),
            Command::ConversationSendSteer => Some(FeatureAction::SendWith(PromptDelivery::Steer)),
            Command::ConversationReconcile => Some(FeatureAction::Reconcile),
            _ => None,
        },
        UiIntent::Choose { listbox, index } => {
            let (source, _, _) = LIST_KEYS.iter().find(|(_, list_key, _)| *list_key == listbox)?;
            let row = rows_of(props, *source).nth(index)?;
            row.selectable.then(|| FeatureAction::Select(row.key.clone()))
        }
        UiIntent::Placed { .. } | UiIntent::Terminal { .. } | UiIntent::Diff { .. } => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::models::{ModelId, ProviderId};
    use codepuppy_ui::{I18nCatalog, Locale};

    use super::*;

    fn key(source: ModelSource, provider: &str, model: &str) -> ModelKey {
        ModelKey { source, provider_id: ProviderId::new(provider).unwrap(), model_id: ModelId::new(model).unwrap() }
    }

    fn props() -> ViewProps {
        ViewProps {
            readiness: Readiness::Ready,
            rows: vec![
                ModelRow {
                    key: key(ModelSource::Platform, "codepuppy", "fable"),
                    name: String::from("Fable"),
                    selectable: false,
                },
                ModelRow {
                    key: key(ModelSource::Byok, "deepseek-byok", "deepseek-chat"),
                    name: String::from("deepseek-chat"),
                    selectable: true,
                },
                ModelRow { key: key(ModelSource::Custom, "lab", "qwen"), name: String::from("qwen"), selectable: true },
            ],
            selected: Some(key(ModelSource::Byok, "deepseek-byok", "deepseek-chat")),
            selected_invalid: None,
            misses_key: false,
            preflight: Some(PreflightBlockReason::ByokNotRegistered),
            picker_open: true,
            draft: String::from("请帮我验证五层原生架构"),
            preedit: None,
            followup: PromptDelivery::Queue,
            notice: Some(SendNotice::Blocked(SendBlockReason::Preflight(PreflightBlockReason::ByokNotRegistered))),
            recovery: None,
            picker: None,
        }
    }

    #[test]
    fn the_picker_opens_before_the_engine_said_which_models_it_has() {
        for readiness in [Readiness::Loading, Readiness::Ready] {
            let closed = ViewProps { readiness, picker_open: false, ..props() };
            let tree = view(&closed);
            assert_eq!(tree.validate(), Ok(()));
            assert!(matches!(tree.find("models/picker"), Some(Node::Button { enabled: true, .. })), "{readiness:?}");
            assert!(tree.find("models/list-byok").is_none());
        }
    }

    #[test]
    fn open_picker_groups_rows_by_source_and_marks_the_kept_selection() {
        let tree = view(&props());
        assert_eq!(tree.validate(), Ok(()));
        assert_eq!(I18nCatalog::new(Locale::ZhCn).missing_keys(&tree), Vec::<&str>::new());
        let Some(Node::Listbox { choices, message, .. }) = tree.find("models/list-byok").cloned() else {
            panic!("byok list missing")
        };
        assert_eq!(message, "models.source.byok");
        assert!(choices[0].selected && choices[0].enabled);
        let Some(Node::Listbox { choices, .. }) = tree.find("models/list-platform").cloned() else { panic!() };
        assert!(!choices[0].enabled, "the domain said not selectable");
        assert!(matches!(
            tree.find("models/send-blocked"),
            Some(Node::Alert { message: "models.preflight.byok-not-registered", .. })
        ));
        assert!(matches!(tree.find(DRAFT_KEY), Some(Node::Textbox { value, .. }) if value == "请帮我验证五层原生架构"));
    }

    #[test]
    fn intents_map_to_page_actions_without_deciding_anything() {
        let props = props();
        assert_eq!(intent_action(&props, UiIntent::Command("conversation.send")), Some(FeatureAction::Send));
        assert_eq!(
            intent_action(&props, UiIntent::Command("conversation.send-steer")),
            Some(FeatureAction::SendWith(PromptDelivery::Steer))
        );
        assert_eq!(intent_action(&props, UiIntent::Command("models.picker.toggle")), Some(FeatureAction::TogglePicker));
        assert_eq!(
            intent_action(&props, UiIntent::Choose { listbox: "models/list-custom", index: 0 }),
            Some(FeatureAction::Select(key(ModelSource::Custom, "lab", "qwen")))
        );
        assert_eq!(intent_action(&props, UiIntent::Choose { listbox: "models/list-platform", index: 0 }), None);
        assert_eq!(intent_action(&props, UiIntent::Choose { listbox: "settings/followup", index: 0 }), None);
        assert_eq!(intent_action(&props, UiIntent::Command("settings.open")), None);
    }

    #[test]
    fn an_unconfirmed_send_offers_only_a_read_only_check() {
        let tree = view(&ViewProps { notice: Some(SendNotice::Unconfirmed(AmbiguousCause::Timeout)), ..props() });
        assert!(matches!(
            tree.find("models/send-unconfirmed"),
            Some(Node::Notice { message: "conversation.reconcile.timeout", .. })
        ));
        assert!(matches!(tree.find("models/reconcile"), Some(Node::Button { command: "conversation.reconcile", .. })));
        let empty = view(&ViewProps { draft: String::from("  "), notice: None, ..props() });
        assert!(matches!(empty.find("models/send"), Some(Node::Button { enabled: false, .. })));
        assert!(empty.find("models/reconcile").is_none());
    }
}
