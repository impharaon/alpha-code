//! `Form`, `FormField` and `Fieldset`: things to fill in and to hand over.

use rune::{El, GridTrack, col, row};

use super::draw::{Draw, wrapping_row};
use super::field::Around;
use super::layout::{TextSize, Weight};
use super::{Button, ButtonLook, ChoiceLabel, Fact, InlineNotice, Node, NodeKey, OptionalLabel, Part, Role, UiIntent};
use crate::i18n::Message;
use crate::theme::Tone;

/// Fields one under another, and the buttons that hand them over or leave.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Form {
    pub key: NodeKey,
    pub children: Vec<Node>,
    pub is_in_two_columns: bool,
    pub submit: Option<UiIntent>,
    pub cancel: Option<UiIntent>,
    pub submit_label: ChoiceLabel,
    pub cancel_label: ChoiceLabel,
    pub is_busy: bool,
    pub error: Option<ChoiceLabel>,
    pub note: Option<ChoiceLabel>,
}

impl Form {
    pub fn new(key: impl Into<NodeKey>, children: Vec<Node>) -> Form {
        Form {
            key: key.into(),
            children,
            is_in_two_columns: false,
            submit: None,
            cancel: None,
            submit_label: Message::CommonSubmit.into(),
            cancel_label: Message::CommonCancel.into(),
            is_busy: false,
            error: None,
            note: None,
        }
    }

    with! {
        /// The fields side by side in two columns.
        fn two_columns() => is_in_two_columns = true;
        /// What 「提交」 sends. Without it and [`Form::cancel`] the form has no buttons.
        fn submit(intent: impl Into<UiIntent>) => submit = Some(intent.into());
        fn cancel(intent: impl Into<UiIntent>) => cancel = Some(intent.into());
        fn submit_label(words: impl Into<ChoiceLabel>) => submit_label = words.into();
        fn cancel_label(words: impl Into<ChoiceLabel>) => cancel_label = words.into();
        /// It is being handed over: the button turns.
        fn busy(is_busy: bool) => is_busy = is_busy;
        /// Why it was not taken. The form stays as it is.
        fn error(words: impl Into<OptionalLabel>) => error = words.into().0;
        /// What is said at the left of the buttons.
        fn note(words: impl Into<OptionalLabel>) => note = words.into().0;
    }
}

impl Part for Form {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Form
    }

    fn nodes(&self) -> &[Node] {
        &self.children
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.children
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.submit_label)));
        tell(Fact::Words(Some(&self.cancel_label)));
        tell(Fact::Words(self.error.as_ref()));
        tell(Fact::Words(self.note.as_ref()));
        tell(Fact::Sends(self.submit));
        tell(Fact::Sends(self.cancel));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let fields = if self.is_in_two_columns && draw.has_room_for_columns() {
            let half = GridTrack::new(0.0, 1.0);
            col().grid_columns(&[half, half]).gap(16.0)
        } else {
            col().gap(16.0)
        };
        let error = self
            .error
            .as_ref()
            .map(|error| InlineNotice::new(format!("{}:error", self.key), Tone::Danger, error.clone()).draw(draw));
        let button = |part: &str, label: &ChoiceLabel, look, press: Option<UiIntent>, is_busy: bool| {
            press.map(|press| {
                let button = Button::new(format!("{}:{part}", self.key), label.clone()).sm().look(look);
                let button = if is_busy { button.busy(true) } else { button.enabled(!self.is_busy) };
                button.drawn(draw, Some(draw.press(press)))
            })
        };
        let cancel = button("cancel", &self.cancel_label, ButtonLook::Secondary, self.cancel, false);
        let submit = button("submit", &self.submit_label, ButtonLook::Primary, self.submit, self.is_busy);
        let foot = (cancel.is_some() || submit.is_some()).then(|| {
            let ink = draw.palette().text_muted;
            let note =
                self.note.as_ref().map(|note| draw.words(draw.say(note), TextSize::Caption, Weight::Regular, ink));
            let note = draw.beside_buttons(row()).children(note);
            let foot = wrapping_row().key(format!("{}:foot", self.key)).role("none").justify_end().gap(8.0);
            foot.child(note).children(cancel).children(submit)
        });
        let fields = fields.children(draw.in_column(&self.children));
        col().key(&*self.key).role(Role::Form.aria()).gap(16.0).child(fields).children(error).children(foot)
    }
}

/// The label, the hint and the error around a control that has none of its own: switches, a segmented
/// control, a stepper. A text field and a select have them already.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct FormField {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub control: [Node; 1],
    pub is_required: bool,
    pub hint: Option<ChoiceLabel>,
    pub error: Option<ChoiceLabel>,
    pub is_label_aside: bool,
}

impl FormField {
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, control: impl Into<Node>) -> FormField {
        FormField {
            key: key.into(),
            label: label.into(),
            control: [control.into()],
            is_required: false,
            hint: None,
            error: None,
            is_label_aside: false,
        }
    }

    with! {
        /// It has to be filled in: a star after the label.
        fn required() => is_required = true;
        /// What is said about it, under it.
        fn hint(words: impl Into<OptionalLabel>) => hint = words.into().0;
        /// What is wrong with it, under it in place of the hint.
        fn error(words: impl Into<OptionalLabel>) => error = words.into().0;
        /// The label stands before it instead of above it.
        fn label_aside() => is_label_aside = true;
    }
}

impl Part for FormField {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn nodes(&self) -> &[Node] {
        &self.control
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.control
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        tell(Fact::Words(self.hint.as_ref()));
        tell(Fact::Words(self.error.as_ref()));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let around = Around {
            label: Some(&self.label),
            is_required: self.is_required,
            hint: self.hint.as_ref(),
            error: self.error.as_ref(),
            is_aside: self.is_label_aside,
        };
        let control = col().children(draw.in_column(&self.control));
        let field = around.drawn(draw, &self.key, control);
        let field = field.key(&*self.key).role(Role::Group.aria()).label(draw.say(&self.label));
        match around.described(draw) {
            Some(described) => field.description(described),
            None => field,
        }
    }
}

/// Fields that belong together, under their name.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Fieldset {
    pub key: NodeKey,
    pub legend: ChoiceLabel,
    pub children: Vec<Node>,
}

impl Fieldset {
    pub fn new(key: impl Into<NodeKey>, legend: impl Into<ChoiceLabel>, children: Vec<Node>) -> Fieldset {
        Fieldset { key: key.into(), legend: legend.into(), children }
    }
}

impl Part for Fieldset {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn nodes(&self) -> &[Node] {
        &self.children
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.children
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.legend)));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let legend = draw.say(&self.legend);
        let words = draw.label(legend.clone(), TextSize::Caption, Weight::Strong, draw.palette().text_muted);
        let group = col().key(&*self.key).role(Role::Group.aria()).label(legend).gap(12.0);
        group.child(words.mb(4.0)).children(draw.in_column(&self.children))
    }
}
