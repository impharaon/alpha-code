//! The page a new automation is made on: one sentence says what it does and when, and what was understood
//! can be changed below.

use codepuppy_ui::components::{
    Align, Badge, BadgeLook, Button, FilterBar, FilterChip, Glyph, Ink, InlineNotice, Justify, PageScaffold,
    SettingGroup, Stack, Text, TextArea, TextSize,
};
use codepuppy_ui::{ChoiceLabel, IconName, Message, Node, Tone, UiIntent, nodes};

use crate::plan::{self, SettingsView};
use crate::{FeatureAction, TextInput};

const ASK_MODEL: &str = "automation/ask-model";
const TEMPLATES: &str = "automation/template";
const CANCEL: &str = "automation/new-cancel";
const CREATE: &str = "automation/new-create";

/// What was understood of the sentence.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Reading {
    /// Nothing is written yet.
    #[default]
    Nothing,
    /// When it runs, in words.
    Heard(String),
    /// It names a time there is not.
    NoSuchTime(String),
    /// It says nothing of when: a model may find it.
    NoTime {
        /// It is being asked.
        is_asked: bool,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewView {
    pub sentence: String,
    pub reading: Reading,
    /// The names of the templates with their icons, and which of them the sentence is.
    pub templates: Vec<(String, IconName)>,
    pub template: Option<usize>,
    pub settings: SettingsView,
    /// The next times it would run.
    pub upcoming: Vec<String>,
    /// The time of the day has to be chosen first.
    pub asks_clock: bool,
    pub failure: Option<ChoiceLabel>,
    /// It is being made.
    pub is_busy: bool,
}

pub(crate) fn view(new: &NewView) -> Node {
    let sentence = TextArea::new(TextInput::Sentence.key(), Message::AutomationSentence, new.sentence.clone());
    let sentence = sentence.rows(3).placeholder(Message::AutomationSentenceHint);
    let mut children = match &new.reading {
        Reading::Heard(said) => nodes![sentence.hint(said.clone())],
        Reading::NoSuchTime(said) => nodes![sentence.error(said.clone())],
        Reading::Nothing => nodes![sentence],
        Reading::NoTime { is_asked } => {
            let words =
                Text::new("automation/no-time", Message::AutomationNoTimeSaid).size(TextSize::Small).secondary();
            let label = if *is_asked { Message::AutomationAskingModel } else { Message::AutomationAskModel };
            let ask = Button::ghost(ASK_MODEL, label).xs().icon(IconName::Zap).busy(*is_asked).press(ASK_MODEL);
            nodes![
                sentence,
                Stack::row("automation/no-time-row").gap(4).align(Align::Center).children(nodes![words, ask])
            ]
        }
    };
    let title = Text::new("automation/templates-title", Message::AutomationTemplates).size(TextSize::Caption).muted();
    let chips = new.templates.iter().enumerate().map(|(index, (name, icon))| {
        let chip = FilterChip::new(format!("{TEMPLATES}#{index}"), name.clone(), new.template == Some(index));
        chip.icon(*icon).press((TEMPLATES, index)).into()
    });
    let chips = nodes![title].into_iter().chain(chips).collect();
    children.push(FilterBar::new("automation/templates", Message::AutomationTemplates, chips).into());
    let plan = SettingGroup::new("automation/plan", Message::AutomationPlan);
    let plan = plan.children(plan::rows(&new.settings, new.asks_clock));
    children.push(Stack::column("automation/plan-part").padding([8, 0, 0, 0]).children(nodes![plan]).into());
    if !new.upcoming.is_empty() {
        let head = nodes![
            Glyph::new("automation/upcoming-icon", IconName::Calendar).size(14).ink(Ink::Muted),
            Text::new("automation/upcoming-title", Message::AutomationUpcoming).size(TextSize::Small).muted(),
        ];
        let times = new.upcoming.iter().enumerate();
        let times = times.map(|(index, time)| {
            Badge::new(format!("automation/upcoming-{index}"), time.clone()).look(BadgeLook::Outline).into()
        });
        let row = Stack::row("automation/upcoming").align(Align::Center);
        children.push(row.children(head.into_iter().chain(times).collect()).into());
    }
    if let Some(why) = &new.failure {
        children.push(InlineNotice::new("automation/new-failure", Tone::Danger, why.clone()).into());
    }
    let cancel = Button::new(CANCEL, Message::CommonCancel).press(CANCEL);
    let create = Button::primary(CREATE, Message::AutomationCreate).busy(new.is_busy).press(CREATE);
    let create = create.blocked(new.asks_clock.then_some(Message::AutomationCreateWaits));
    let buttons = Stack::row("automation/new-buttons").justify(Justify::End).padding([12, 0, 0, 0]);
    children.push(buttons.children(nodes![cancel, create]).into());
    PageScaffold::new("automation/new-page", Message::AutomationNew)
        .centered()
        .children(nodes![Stack::column("automation/new-parts").gap(16).children(children)])
        .into()
}

pub(crate) fn action(new: &NewView, intent: UiIntent) -> Option<FeatureAction> {
    match intent {
        UiIntent::Choose { listbox: TEMPLATES, index } => Some(FeatureAction::UseTemplate(index)),
        UiIntent::Command(ASK_MODEL) => Some(FeatureAction::AskModel),
        UiIntent::Command(CANCEL) => Some(FeatureAction::CancelNew),
        UiIntent::Command(CREATE) => Some(FeatureAction::Create),
        _ => plan::action(&new.settings, None, intent),
    }
}
