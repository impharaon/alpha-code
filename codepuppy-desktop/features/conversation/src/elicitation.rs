//! The card of a question a connector or a hook asks. Like the approval bar it never traps focus: the
//! timeline and the composer stay usable while it waits.

use codepuppy_ui::{Choice, Message, Node, UiIntent};

use crate::FeatureAction;

/// How many fields of a question the card can hold. The engine sends a form of a few fields; one with more
/// is shown for what it is and can be cancelled.
const FIELDS: usize = 24;

const CARD: &str = "conversation/elicitation";
const TITLE: &str = "conversation/elicitation-title";
const DOCK: &str = "conversation/elicitation-dock";
/// The button that sends what was filled in.
pub const ELICITATION_SUBMIT: &str = "conversation/elicitation-submit";
/// The button that takes the question back unanswered.
pub const ELICITATION_CANCEL: &str = "conversation/elicitation-cancel";
/// Says which subagent asks.
pub const ELICITATION_SOURCE: &str = "conversation/elicitation-source";
/// Says that nobody answered in time.
pub const ELICITATION_TIMED_OUT: &str = "conversation/elicitation-timed-out";
/// Says that the engine did not take the answer.
pub const ELICITATION_REFUSED: &str = "conversation/elicitation-refused";
const SUBMIT_COMMAND: &str = "conversation.elicitation.submit";
const CANCEL_COMMAND: &str = "conversation.elicitation.cancel";

/// The keys of the controls of one field, by its index in the question.
struct FieldKeys {
    title: &'static str,
    help: &'static str,
    options: &'static str,
    option: &'static str,
    input: &'static str,
    /// The button that opens the page of the field, and what a press on it says.
    open: &'static str,
    opens: &'static str,
}

macro_rules! field_keys {
    ($($field:literal)+) => {
        [$(FieldKeys {
            title: concat!("conversation/elicitation-", $field, ":title"),
            help: concat!("conversation/elicitation-", $field, ":help"),
            options: concat!("conversation/elicitation-", $field, ":options"),
            option: concat!("conversation/elicitation-", $field, ":option"),
            input: concat!("conversation/elicitation-", $field, ":input"),
            open: concat!("conversation/elicitation-", $field, ":open"),
            opens: concat!("conversation.elicitation-", $field, ".open"),
        },)+]
    };
}

const KEYS: [FieldKeys; FIELDS] = field_keys!(
    "00" "01" "02" "03" "04" "05" "06" "07" "08" "09" "10" "11"
    "12" "13" "14" "15" "16" "17" "18" "19" "20" "21" "22" "23"
);

/// The key of the text field of the field at `index` of a question.
pub const fn elicitation_input(index: usize) -> &'static str {
    KEYS[index % FIELDS].input
}

/// The key of the button that opens the page the field at `index` of a question points to.
pub const fn elicitation_page(index: usize) -> &'static str {
    KEYS[index % FIELDS].open
}

/// The key of the options of the field at `index` of a question.
pub const fn elicitation_options(index: usize) -> &'static str {
    KEYS[index % FIELDS].options
}

/// The index of the field whose text field is keyed `key`.
pub fn elicitation_field(key: &str) -> Option<usize> {
    KEYS.iter().position(|keys| keys.input == key)
}

/// Where the question stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElicitationStatus {
    /// The asker waits; `refused` when the engine did not take the last answer.
    Open {
        refused: bool,
    },
    /// What the user decided is on its way.
    Settling,
    TimedOut,
}

/// What a field is filled in with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ElicitationControl {
    Typed {
        text: String,
    },
    /// The options by label, each with whether it is picked, and the text of an answer of one's own where
    /// that is allowed.
    Options {
        options: Vec<(String, bool)>,
        own: Option<String>,
    },
    /// A yes or no.
    Switch {
        on: bool,
    },
    /// Something the user does on this page and confirms by sending the answer.
    Page {
        url: String,
    },
}

/// One field that is asked for now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElicitationFieldView {
    /// Its index in the question.
    pub index: usize,
    pub title: String,
    pub help: Option<String>,
    pub required: bool,
    pub control: ElicitationControl,
}

/// The question the page shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElicitationView {
    pub title: String,
    /// Which subagent asks; `None` for the chat itself and for whoever works for no chat.
    pub source: Option<String>,
    pub fields: Vec<ElicitationFieldView>,
    /// Whether what is filled in can be sent.
    pub complete: bool,
    pub status: ElicitationStatus,
}

impl ElicitationView {
    const fn is_open(&self) -> bool {
        matches!(self.status, ElicitationStatus::Open { .. })
    }

    /// Every field is on the card, so nothing is sent that the user did not see.
    fn can_submit(&self) -> bool {
        self.is_open() && self.complete && self.fields.iter().all(|field| field.index < FIELDS)
    }
}

fn field_nodes(field: &ElicitationFieldView, open: bool) -> Vec<Node> {
    let Some(keys) = KEYS.get(field.index) else { return Vec::new() };
    let title = if field.required { format!("{} *", field.title) } else { field.title.clone() };
    let listbox = |choices| Node::Listbox { key: keys.options, message: Message::ElicitationSubmit.key(), choices };
    let input = |text: &str| Node::TextInput {
        key: keys.input,
        label_message: Message::ElicitationSubmit.key(),
        value: text.to_owned(),
        placeholder_message: Message::ElicitationSubmit.key(),
        editable: open,
    };
    let mut nodes = Vec::new();
    if !matches!(field.control, ElicitationControl::Switch { .. }) {
        nodes.push(Node::Text { key: keys.title, text: title.clone() });
    }
    let help = match &field.control {
        ElicitationControl::Page { url } => {
            Some(field.help.as_ref().map_or(url.clone(), |help| format!("{help}\n{url}")))
        }
        _ => field.help.clone(),
    };
    nodes.extend(help.map(|text| Node::Text { key: keys.help, text }));
    match &field.control {
        ElicitationControl::Typed { text } => nodes.push(input(text)),
        ElicitationControl::Options { options, own } => {
            let choices = options.iter().map(|(label, picked)| Choice::text(keys.option, label, *picked, open));
            nodes.push(listbox(choices.collect()));
            nodes.extend(own.as_deref().map(input));
        }
        ElicitationControl::Switch { on } => nodes.push(listbox(vec![Choice::text(keys.option, title, *on, open)])),
        ElicitationControl::Page { .. } => nodes.push(Node::Button {
            key: keys.open,
            message: Message::ElicitationOpenPage.key(),
            command: keys.opens,
            enabled: open,
        }),
    }
    nodes
}

pub(crate) fn node(asked: &ElicitationView) -> Node {
    let mut children = vec![Node::Text { key: TITLE, text: asked.title.clone() }];
    children.extend(asked.source.iter().map(|source| Node::Text { key: ELICITATION_SOURCE, text: source.clone() }));
    if asked.status == ElicitationStatus::TimedOut {
        children.push(Node::Notice { key: ELICITATION_TIMED_OUT, message: Message::ElicitationTimedOut.key() });
        return Node::Column { key: CARD, children };
    }
    children.extend(asked.fields.iter().flat_map(|field| field_nodes(field, asked.is_open())));
    if asked.status == (ElicitationStatus::Open { refused: true }) {
        children.push(Node::Alert { key: ELICITATION_REFUSED, message: Message::ConversationRejectedInvalid.key() });
    }
    let submit = Node::Button {
        key: ELICITATION_SUBMIT,
        message: Message::ElicitationSubmit.key(),
        command: SUBMIT_COMMAND,
        enabled: asked.can_submit(),
    };
    let cancel = Node::Button {
        key: ELICITATION_CANCEL,
        message: Message::ElicitationCancel.key(),
        command: CANCEL_COMMAND,
        enabled: asked.is_open(),
    };
    children.push(Node::Row { key: DOCK, children: vec![submit, cancel] });
    Node::Column { key: CARD, children }
}

/// What a press on the card asks for.
pub(crate) fn intent_action(asked: &ElicitationView, intent: UiIntent) -> Option<FeatureAction> {
    match intent {
        UiIntent::Command(SUBMIT_COMMAND) => asked.can_submit().then_some(FeatureAction::SubmitElicitation),
        UiIntent::Command(CANCEL_COMMAND) => asked.is_open().then_some(FeatureAction::CancelElicitation),
        UiIntent::Command(command) => {
            let pressed = |field: &&ElicitationFieldView| {
                matches!(field.control, ElicitationControl::Page { .. })
                    && KEYS.get(field.index).is_some_and(|keys| keys.opens == command)
            };
            let field = asked.fields.iter().find(pressed).filter(|_| asked.is_open())?;
            Some(FeatureAction::OpenElicitationPage { field: field.index })
        }
        UiIntent::Placed { .. } | UiIntent::Terminal { .. } | UiIntent::Diff { .. } => None,
        UiIntent::Choose { listbox, index } => {
            let pressed =
                |field: &&ElicitationFieldView| KEYS.get(field.index).is_some_and(|keys| keys.options == listbox);
            let field = asked.fields.iter().find(pressed).filter(|_| asked.is_open())?;
            let offered = match &field.control {
                ElicitationControl::Options { options, .. } => options.len(),
                ElicitationControl::Switch { .. } => 1,
                ElicitationControl::Typed { .. } | ElicitationControl::Page { .. } => 0,
            };
            (index < offered).then_some(FeatureAction::PickElicitation { field: field.index, option: index })
        }
    }
}
