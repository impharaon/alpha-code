//! The card of something the assistant, a connector or a hook asks. Like the approval it never traps focus: the
//! chat and the composer stay usable while it waits.

use codepuppy_ui::components::{
    ApprovalDockCard, Button, Checkbox, Form, FormField, InlineNotice, Item, Justify, OptionPills, QuestionCard,
    QuestionPart, Select, Stack, Switch, TextField,
};
use codepuppy_ui::{ChoiceLabel, IconName, Message, Node, Tone, UiIntent, nodes};

use crate::{FeatureAction, PageAction, helpers};

/// How many fields the card can hold. The engine sends a form of a few; one with more is shown for what it is
/// and can be cancelled.
const FIELDS: usize = 24;

const CARD: &str = "conversation/elicitation";
const FORM: &str = "conversation/elicitation-form";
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
    part: &'static str,
    options: &'static str,
    input: &'static str,
    /// The button that opens the page of the field, and what a press on it says.
    open: &'static str,
    opens: &'static str,
}

macro_rules! field_keys {
    ($($field:literal)+) => {
        [$(FieldKeys {
            part: concat!("conversation/elicitation-", $field),
            options: concat!("conversation/elicitation-", $field, ":options"),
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

/// One of the answers of a field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElicitationOptionView {
    pub label: String,
    /// What it means.
    pub detail: Option<String>,
    pub is_picked: bool,
}

/// What a field is filled in with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ElicitationControl {
    Typed {
        text: String,
        /// Shown while there is no text.
        placeholder: Option<String>,
    },
    /// The answers, and the text of one of the user's own where that is allowed.
    Options {
        options: Vec<ElicitationOptionView>,
        /// Whether several of them can be picked.
        is_multiple: bool,
        own: Option<String>,
    },
    /// A yes or no.
    Switch { on: bool },
    /// Something the user does on this page and confirms by sending the answer.
    Page { url: String },
}

/// One field that is asked for now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElicitationFieldView {
    /// Its index in the question.
    pub index: usize,
    /// Empty when the asker gave a page no name.
    pub title: String,
    pub help: Option<String>,
    pub required: bool,
    pub control: ElicitationControl,
}

impl ElicitationFieldView {
    fn is_empty(&self) -> bool {
        match &self.control {
            ElicitationControl::Typed { text, .. } => text.is_empty(),
            ElicitationControl::Options { options, own, .. } => {
                options.iter().all(|option| !option.is_picked) && own.as_deref().is_none_or(str::is_empty)
            }
            ElicitationControl::Switch { .. } | ElicitationControl::Page { .. } => false,
        }
    }
}

/// What is asked for now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElicitationView {
    pub title: String,
    /// Which subagent asks; `None` for the chat itself and for whoever works for no chat.
    pub source: Option<String>,
    /// Whether the assistant asks: a heading and a question with answers for each field. Anyone else has a form.
    pub is_question: bool,
    pub fields: Vec<ElicitationFieldView>,
    /// Whether this build can show every field. What it cannot is only ever cancelled.
    pub is_supported: bool,
    /// Whether what is filled in can be sent.
    pub complete: bool,
    /// Whether the user wanted to send it when it could not be: what is missing is said from then on.
    pub is_unfilled: bool,
    pub status: ElicitationStatus,
}

impl ElicitationView {
    pub(crate) const fn is_open(&self) -> bool {
        matches!(self.status, ElicitationStatus::Open { .. })
    }

    /// Whether every field is on the card, so nothing is sent that the user did not see.
    fn is_shown(&self) -> bool {
        self.is_supported && self.fields.iter().all(|field| field.index < FIELDS)
    }

    /// Whether `field` has to be filled in before the form can be sent, and the user is told so.
    fn lacks(&self, field: &ElicitationFieldView) -> bool {
        self.is_unfilled && field.required && field.is_empty()
    }
}

/// The answers of `field` and whether one of them is picked.
fn items(options: &[ElicitationOptionView]) -> impl Iterator<Item = Item> + '_ {
    options.iter().map(|option| Item::new(option.label.clone()).detail(option.detail.clone()))
}

/// What the assistant asks with `field`, as `is_open` allows to answer it; `None` for one the card cannot hold.
fn part(field: &ElicitationFieldView, is_open: bool) -> Option<QuestionPart> {
    let keys = KEYS.get(field.index)?;
    let (kicker, asked) = match (&field.help, field.title.is_empty()) {
        (Some(asked), false) => (ChoiceLabel::from(field.title.clone()), asked),
        (Some(asked), true) => (Message::ElicitationTitle.into(), asked),
        (None, _) => (Message::ElicitationTitle.into(), &field.title),
    };
    let input = |text: &str| {
        let input = TextField::new(keys.input, asked.clone(), text).label_hidden().small();
        input.placeholder(Message::ElicitationOwn).enabled(is_open)
    };
    let answers = match &field.control {
        ElicitationControl::Options { options, is_multiple, own } => {
            let picked = options.iter().map(|option| option.is_picked).collect();
            let pills = OptionPills::new(keys.options, asked.clone(), items(options), picked);
            let pills = (!options.is_empty()).then(|| pills.multiple(*is_multiple).enabled(is_open));
            pills.map(Node::from).into_iter().chain(own.as_deref().map(|text| input(text).into())).collect()
        }
        ElicitationControl::Typed { text, .. } => nodes![input(text)],
        ElicitationControl::Switch { .. } | ElicitationControl::Page { .. } => Vec::new(),
    };
    Some(QuestionPart::new(keys.part, asked.clone(), answers).kicker(kicker))
}

/// The card of questions of the assistant.
fn question(asked: &ElicitationView) -> Node {
    let is_open = asked.is_open();
    let parts = asked.fields.iter().filter_map(|field| part(field, is_open)).map(Node::from);
    let parts = helpers::source(ELICITATION_SOURCE, asked.source.as_ref()).into_iter().chain(parts).collect();
    let submit = Button::new(ELICITATION_SUBMIT, Message::ElicitationSubmit).press(SUBMIT_COMMAND);
    let submit = submit.enabled(is_open && asked.complete).busy(asked.status == ElicitationStatus::Settling);
    let dismiss = Button::new(ELICITATION_CANCEL, Message::ElicitationDismiss).press(CANCEL_COMMAND).enabled(is_open);
    let card = QuestionCard::new(CARD, Message::ElicitationTitle, parts).submit(submit).dismiss(dismiss);
    let card = match asked.status {
        ElicitationStatus::Open { refused: true } => card.error(ELICITATION_REFUSED, Message::ElicitationUnsent),
        _ => card,
    };
    // It keeps more room to the composer than other cards do.
    Stack::column(format!("{CARD}-place")).padding([0, 0, 10, 0]).child(card).into()
}

/// `field` of a form. An answer of the user's own stands under the ones to choose from.
fn entry(asked: &ElicitationView, field: &ElicitationFieldView) -> Vec<Node> {
    let Some(keys) = KEYS.get(field.index) else { return Vec::new() };
    let is_open = asked.is_open();
    let error = asked.lacks(field).then_some(Message::ElicitationMissing);
    let input = |text: &str| TextField::new(keys.input, field.title.clone(), text).enabled(is_open);
    let named = |control: Node| {
        let named = FormField::new(keys.part, field.title.clone(), control).hint(field.help.clone()).error(error);
        if field.required { named.required() } else { named }
    };
    match &field.control {
        ElicitationControl::Typed { text, placeholder } => {
            let input = input(text).placeholder(placeholder.clone()).hint(field.help.clone()).error(error);
            nodes![if field.required { input.required() } else { input }]
        }
        ElicitationControl::Options { options, is_multiple, own } => {
            let own = own.as_deref().map(|text| input(text).label_hidden().placeholder(Message::ElicitationOwn).into());
            let answers = if *is_multiple {
                let boxes = options.iter().enumerate().map(|(index, option)| {
                    let key = format!("{}#{index}", keys.options);
                    let answer = Checkbox::new(key, option.label.clone(), option.is_picked);
                    answer.press((keys.options, index)).enabled(is_open).into()
                });
                named(Stack::column(keys.options).gap(8).children(boxes.collect()).into()).into()
            } else {
                let picked = options.iter().position(|option| option.is_picked);
                let choice = Select::new(keys.options, field.title.clone(), items(options), picked);
                let choice = choice.placeholder(Message::CommonChoose).hint(field.help.clone()).error(error);
                let choice = choice.enabled(is_open);
                if field.required { choice.required().into() } else { choice.into() }
            };
            std::iter::once(answers).chain(own).collect()
        }
        ElicitationControl::Switch { on } => {
            let switch = Switch::bare(keys.options, field.title.clone(), *on).press((keys.options, 0));
            nodes![named(switch.enabled(is_open).into())]
        }
        ElicitationControl::Page { url } => {
            let open = Button::new(keys.open, Message::ElicitationOpenPage).sm().icon(IconName::External);
            let title = Some(field.title.clone()).filter(|title| !title.is_empty()).map(ChoiceLabel::from);
            let words = field.help.clone().unwrap_or_else(|| url.clone());
            let notice = InlineNotice::new(keys.part, Tone::Info, words);
            let notice = notice.title(title.unwrap_or(Message::ElicitationInBrowser.into()));
            nodes![notice.actions(nodes![open.press(keys.opens).enabled(is_open)])]
        }
    }
}

/// The card of the form of a connector or a hook.
fn form(asked: &ElicitationView) -> Node {
    let is_open = asked.is_open();
    let cancel = Button::new(ELICITATION_CANCEL, Message::CommonCancel).sm().press(CANCEL_COMMAND).enabled(is_open);
    let refused = match asked.status {
        ElicitationStatus::Open { refused: true } => Some(Message::ElicitationUnsent),
        _ if asked.is_unfilled && !asked.complete && !asked.fields.iter().any(|field| asked.lacks(field)) => {
            Some(Message::ElicitationUnfit)
        }
        _ => None,
    };
    let refused = refused.map(|why| InlineNotice::new(ELICITATION_REFUSED, Tone::Danger, why).into());
    let (inside, buttons) = if asked.is_shown() {
        let submit = Button::primary(ELICITATION_SUBMIT, Message::CommonSubmit).sm().press(SUBMIT_COMMAND);
        let submit = submit.enabled(is_open).busy(asked.status == ElicitationStatus::Settling);
        let fields = asked.fields.iter().flat_map(|field| entry(asked, field)).collect();
        (Form::new(FORM, fields).into(), nodes![cancel, submit])
    } else {
        (InlineNotice::new(FORM, Tone::Info, Message::ElicitationUnsupported).into(), nodes![cancel])
    };
    let foot = Stack::row(format!("{CARD}-foot")).gap(8).justify(Justify::End).children(buttons).into();
    let all = std::iter::once(inside).chain(refused).chain([foot]).collect();
    let all = Stack::column(format!("{CARD}-body")).gap(16).children(all);
    let source = helpers::source(ELICITATION_SOURCE, asked.source.as_ref());
    let card = ApprovalDockCard::new(CARD, asked.title.clone()).icon(IconName::ListTree).children(nodes![all]);
    card.provenance(source.into_iter().collect()).into()
}

pub(crate) fn node(asked: &ElicitationView) -> Node {
    match asked.status {
        ElicitationStatus::TimedOut => {
            let notice = InlineNotice::new(ELICITATION_TIMED_OUT, Tone::Warning, Message::ElicitationTimedOut);
            // The form of the assistant has no name of its own.
            let title = if asked.is_question { asked.source.clone() } else { Some(asked.title.clone()) };
            notice.title(title).into()
        }
        _ if asked.is_question && asked.is_shown() => question(asked),
        _ => form(asked),
    }
}

/// What a press on the card asks for.
pub(crate) fn intent_action(asked: &ElicitationView, intent: UiIntent) -> Option<FeatureAction> {
    match intent {
        UiIntent::Command(SUBMIT_COMMAND) if !asked.is_open() || !asked.is_shown() => None,
        UiIntent::Command(SUBMIT_COMMAND) if asked.complete => Some(FeatureAction::SubmitElicitation),
        // The button of a form can be pressed at any time.
        UiIntent::Command(SUBMIT_COMMAND) => {
            (!asked.is_question).then_some(FeatureAction::Page(PageAction::NameMissing))
        }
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
