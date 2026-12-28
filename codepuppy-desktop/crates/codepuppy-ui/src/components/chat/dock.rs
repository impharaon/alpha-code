//! What stands over the composer besides an approval: a question of the assistant with its answers, and a line
//! about the chat with a way back, and the tasks the assistant plans to do.

use codepuppy_contracts::session::{PlannedTask, TaskState};
use rune::{El, Icon, ScrollSpec, col, row};

use super::super::draw::{Draw, outlined, raised, rest, ringed, soft};
use super::super::item::{Item, entry_key, item_key, items};
use super::super::layout::{TextSize, Weight};
use super::super::{Button, ChoiceLabel, Fact, ListKey, Node, NodeKey, OptionalLabel, Part, Role, Width};
use crate::i18n::Message;
use crate::icons::stroked;
use crate::tokens::radius;

/// The ground of what stands over the composer.
fn card(draw: &Draw<'_>) -> El {
    let palette = draw.palette();
    let card = col().w_full().radius(radius::LG).fill(palette.panel_background.color());
    raised(outlined(card, palette.border_faint), draw.theme.shadows.edge_light)
}

/// A question of the assistant that waits for the user: what is asked, what can be answered and the buttons. The
/// chat goes on around it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct QuestionCard {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub error: Option<(NodeKey, ChoiceLabel)>,
    pub children: Vec<Node>,
    pub submit: Option<Button>,
    pub dismiss: Option<Button>,
}

impl QuestionCard {
    /// `label` is read. `children` is what is asked: [`QuestionPart`]s.
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, children: Vec<Node>) -> QuestionCard {
        QuestionCard { key: key.into(), label: label.into(), error: None, children, submit: None, dismiss: None }
    }

    with! {
        /// The button that sends the answer. The card gives both the look they have here.
        fn submit(button: Button) => submit = Some(button);
        /// The one that leaves the question unanswered.
        fn dismiss(button: Button) => dismiss = Some(button);
    }

    /// Why the answer did not arrive, under the buttons; the words have the key `key`.
    #[must_use]
    pub fn error(mut self, key: impl Into<NodeKey>, words: impl Into<ChoiceLabel>) -> QuestionCard {
        self.error = Some((key.into(), words.into()));
        self
    }
}

/// `button` as it stands in a [`QuestionCard`]: as high as the field over it.
fn answer(draw: &Draw<'_>, button: &Button, is_main: bool) -> El {
    let palette = draw.palette();
    let is_usable = button.is_usable() && !button.is_busy;
    let ink = match (is_usable, is_main) {
        (false, _) => palette.text_disabled,
        (true, true) => palette.text_on_accent,
        (true, false) => palette.text_primary,
    };
    let name = draw.say(&button.label);
    let side = if is_main { 12.0 } else { 13.0 };
    let drawn = row()
        .key(&*button.key)
        .role(Role::Button.aria())
        .label(name.clone())
        .focusable(true)
        .items_center()
        .justify_center()
        .max_w_full()
        .px(side)
        .py(draw.inset(30.0, TextSize::Small))
        .radius(radius::MD)
        .child(draw.label(name, TextSize::Small, Weight::Medium, ink));
    let (ground, hovered) = match (is_main, is_usable) {
        (true, true) => (palette.accent_solid, palette.accent_solid_hover),
        (true, false) => (palette.inset_background, palette.inset_background),
        (false, _) => (palette.panel_background, palette.muted_background),
    };
    let drawn = ringed(drawn.fill(ground.color()), palette);
    let drawn = if is_main { drawn } else { outlined(drawn, palette.border) };
    let drawn = if button.is_busy { drawn.busy(true) } else { drawn };
    match button.press {
        Some(press) if is_usable => {
            let drawn = soft(drawn).hover_fill(hovered.color()).press_on_return().on_press(draw.press(press));
            if is_main { drawn } else { drawn.hover_border(palette.border_strong.color()) }
        }
        _ => drawn.aria_disabled(!is_usable),
    }
}

impl Part for QuestionCard {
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
        tell(Fact::Words(Some(&self.label)));
        tell(Fact::Words(self.error.as_ref().map(|(_, words)| words)));
        for button in [&self.submit, &self.dismiss].into_iter().flatten() {
            button.facts(tell);
        }
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let submit = self.submit.as_ref().map(|button| answer(draw, button, true));
        let dismiss = self.dismiss.as_ref().map(|button| answer(draw, button, false));
        let actions = (submit.is_some() || dismiss.is_some()).then(|| {
            let line = row().mt(10.0).flex_wrap().items_center().gap(8.0);
            line.children(submit).children(dismiss)
        });
        let error = self.error.as_ref().map(|(key, words)| {
            let words = draw.words(draw.say(words), TextSize::Caption, Weight::Regular, palette.danger.on_surface);
            words.key(&**key).role(Role::Alert.aria()).mt(8.0)
        });
        // A long form keeps its buttons in view.
        let asked = col().w_full().shrink().min_h(0.0).max_h(320.0).scroll(ScrollSpec::default()).gap(10.0);
        card(draw)
            .key(&*self.key)
            .role(Role::Group.aria())
            .label(draw.say(&self.label))
            .px(15.0)
            .py(13.0)
            .child(asked.children(draw.in_column(&self.children)))
            .children(actions)
            .children(error)
    }
}

/// One thing a question asks: the words over it, the question, and what it is answered with.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct QuestionPart {
    pub key: NodeKey,
    pub words: ChoiceLabel,
    pub kicker: Option<ChoiceLabel>,
    pub help: Option<ChoiceLabel>,
    pub children: Vec<Node>,
}

impl QuestionPart {
    pub fn new(key: impl Into<NodeKey>, words: impl Into<ChoiceLabel>, children: Vec<Node>) -> QuestionPart {
        QuestionPart { key: key.into(), words: words.into(), kicker: None, help: None, children }
    }

    with! {
        /// Small words over the question: what it is about.
        fn kicker(words: impl Into<OptionalLabel>) => kicker = words.into().0;
        /// More about it, under the question.
        fn help(words: impl Into<OptionalLabel>) => help = words.into().0;
    }
}

impl Part for QuestionPart {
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
        tell(Fact::Words(Some(&self.words)));
        tell(Fact::Words(self.kicker.as_ref()));
        tell(Fact::Words(self.help.as_ref()));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let asked = draw.say(&self.words);
        let kicker = self
            .kicker
            .as_ref()
            .map(|words| draw.words(draw.say(words), TextSize::Micro, Weight::Strong, palette.text_muted));
        let help = self.help.as_ref().map(|words| {
            let words = draw.words(draw.say(words), TextSize::Caption, Weight::Regular, palette.text_muted);
            words.selectable(true).wrap_anywhere()
        });
        let question = draw.words(asked.clone(), TextSize::Small, Weight::Regular, palette.text_primary);
        let question = question.selectable(true).key(format!("{}:asked", self.key));
        let head = col().w_full().gap(3.0).children(kicker).child(question).children(help);
        let answers = col().w_full().gap(10.0).items_start().children(draw.in_column(&self.children));
        let part = col().key(&*self.key).role(Role::Group.aria()).label(asked).w_full().gap(8.0).child(head);
        if self.children.is_empty() { part } else { part.child(answers) }
    }
}

/// The answers of a question to pick from, side by side.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct OptionPills {
    pub key: ListKey,
    pub label: ChoiceLabel,
    pub items: Vec<Item>,
    /// Which of them are picked.
    pub picked: Vec<bool>,
    pub is_multiple: bool,
    pub is_enabled: bool,
}

impl OptionPills {
    /// `label` is read. A press arrives as [`crate::UiIntent::Choose`] with `key` and the index of the answer.
    pub fn new<T: Into<Item>>(
        key: impl Into<ListKey>,
        label: impl Into<ChoiceLabel>,
        options: impl IntoIterator<Item = T>,
        picked: Vec<bool>,
    ) -> OptionPills {
        let (key, label, items) = (key.into(), label.into(), items(options));
        OptionPills { key, label, items, picked, is_multiple: false, is_enabled: true }
    }

    with! {
        /// Several of them can be picked.
        fn multiple(is_multiple: bool) => is_multiple = is_multiple;
        fn enabled(is_enabled: bool) => is_enabled = is_enabled;
    }

    fn pill(&self, draw: &Draw<'_>, index: usize, item: &Item) -> El {
        let palette = draw.palette();
        let is_on = self.picked.get(index).copied().unwrap_or_default();
        let is_usable = self.is_enabled && item.gate.is_usable();
        let (ink, weight) = match (is_usable, is_on) {
            (false, _) => (palette.text_disabled, Weight::Regular),
            (true, true) => (palette.accent, Weight::Medium),
            (true, false) => (palette.text_secondary, Weight::Regular),
        };
        let name = draw.say(&item.label);
        let words = draw.label(name.clone(), TextSize::Small, weight, ink).shrink();
        let role = if self.is_multiple { Role::Checkbox } else { Role::Radio };
        let pill = row()
            .key(item_key(self.key.as_str(), index))
            .role(role.aria())
            .label(name)
            .checked(is_on)
            .items_center()
            .max_w_full()
            .px(12.0)
            .py(draw.inset(28.0, TextSize::Small))
            .radius(radius::FULL)
            .child(words);
        let pill = match &item.detail {
            Some(more) => {
                let more = draw.say(more);
                pill.description(more.clone()).help(more)
            }
            None => pill,
        };
        let pill = if is_on {
            outlined(pill.fill(palette.accent_subtle.color()), palette.accent_border)
        } else {
            outlined(pill.fill(palette.panel_background.color()), palette.border)
        };
        if !is_usable {
            return pill.disabled(true);
        }
        let press = draw.press(self.key.choice(index, self.items.len()));
        ringed(soft(pill).hover_fill(palette.overlay_hover.color()).focusable(true), palette)
            .press_on_return()
            .on_press(press)
    }
}

impl Part for OptionPills {
    fn key(&self) -> &str {
        self.key.as_str()
    }

    fn role(&self) -> Role {
        if self.is_multiple { Role::Group } else { Role::RadioGroup }
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        self.items.iter().for_each(|item| item.facts(tell));
        tell(Fact::Sends(Some(self.key.choice(0, self.items.len()))));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let count = self.items.len();
        let pills = self.items.iter().enumerate().map(|(index, item)| self.pill(draw, index, item));
        let group = row().key(self.key.as_str()).role(self.role().aria()).label(draw.say(&self.label));
        let group = group.flex_wrap().gap(6.0).max_w_full();
        if self.is_multiple {
            return group.children(pills);
        }
        let first = self.picked.iter().position(|is_on| *is_on);
        let group = group.focus_group().focus_group_wrap(true);
        let group = match entry_key(self.key.as_str(), &self.items, first) {
            Some(entry) => group.focus_group_active(entry),
            None => group,
        };
        group.children(pills.enumerate().map(|(index, pill)| pill.position_in_set(index + 1, count)))
    }
}

static BACK: Icon = stroked!("dock-back", "1.7", r#"<path d="M9 14L4 9l5-5"/><path d="M4 9h11a5 5 0 0 1 5 5v1"/>"#);

/// A line over the composer about where the chat stands, with a way back.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DockLine {
    pub key: NodeKey,
    pub words: ChoiceLabel,
    pub detail: Option<(NodeKey, ChoiceLabel)>,
    pub action: Option<Button>,
}

impl DockLine {
    pub fn new(key: impl Into<NodeKey>, words: impl Into<ChoiceLabel>) -> DockLine {
        DockLine { key: key.into(), words: words.into(), detail: None, action: None }
    }

    with! {
        /// The button at its end.
        fn action(button: Button) => action = Some(button);
    }

    /// What follows from it, under the words; it has the key `key`.
    #[must_use]
    pub fn detail(mut self, key: impl Into<NodeKey>, words: impl Into<ChoiceLabel>) -> DockLine {
        self.detail = Some((key.into(), words.into()));
        self
    }
}

impl Part for DockLine {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Status
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.words)));
        tell(Fact::Words(self.detail.as_ref().map(|(_, words)| words)));
        if let Some(button) = &self.action {
            button.facts(tell);
        }
    }

    fn width(&self) -> Width {
        Width::Full
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let sign = rune::icon(&BACK, 15.0).color(palette.accent.color()).shrink_by(0.0).a11y_hidden();
        let title = draw.words(draw.say(&self.words), TextSize::Small, Weight::Medium, palette.text_primary);
        let detail = self.detail.as_ref().map(|(key, words)| {
            draw.words(draw.say(words), TextSize::Caption, Weight::Regular, palette.text_muted).key(&**key)
        });
        let words = draw.beside_buttons(col().gap(1.0)).child(title).children(detail);
        let action = self.action.as_ref().map(|button| button.draw(draw));
        let line = row().w_full().items_center().gap(10.0).px(13.0).py(10.0).radius(radius::LG);
        let line = outlined(line.fill(palette.accent_subtle.color()), palette.accent_border);
        line.key(&*self.key).role(Role::Status.aria()).child(sign).child(words).children(action)
    }
}

static LIST: Icon = stroked!(
    "dock-tasks",
    "1.7",
    r#"<path d="M9 11l3 3L22 4"/><path d="M21 12v7a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11"/>"#
);
static DONE: Icon = stroked!("dock-done", "2", r#"<path d="M20 6L9 17l-5-5"/>"#);

/// How high the list of tasks gets before it scrolls.
const TASKS_HIGH: f32 = 168.0;

/// The tasks the assistant plans to do, with what is done, what it is at and how far it is.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TaskList {
    pub key: NodeKey,
    pub tasks: Vec<PlannedTask>,
}

impl TaskList {
    pub fn new(key: impl Into<NodeKey>, tasks: Vec<PlannedTask>) -> TaskList {
        TaskList { key: key.into(), tasks }
    }

    fn task(&self, draw: &Draw<'_>, index: usize, task: &PlannedTask) -> El {
        let palette = draw.palette();
        let (said, edge, ink, weight) = match task.state {
            TaskState::Waits => (Message::StatusPending, palette.border_strong, palette.text_primary, Weight::Regular),
            TaskState::Now => (Message::StatusRunning, palette.accent, palette.text_primary, Weight::Medium),
            TaskState::Done => {
                (Message::StatusSuccess, palette.success.foreground, palette.text_muted, Weight::Regular)
            }
            TaskState::Dropped => {
                (Message::StatusCancelled, palette.border_strong, palette.text_muted, Weight::Regular)
            }
        };
        let sign = row().size(16.0, 16.0).shrink_by(0.0).items_center().justify_center().radius(radius::XS);
        let sign = outlined(sign, edge).a11y_hidden();
        let sign = if task.state == TaskState::Done {
            let tick = rune::icon(&DONE, 11.0).color(palette.text_on_accent.color());
            sign.fill(edge.color()).child(tick)
        } else {
            sign
        };
        let words = draw.words(task.words.clone(), TextSize::Small, weight, ink).wrap_anywhere();
        let words = if task.state.is_over() { words.strike(0, task.words.len(), None) } else { words };
        let line = row().key(format!("{}:{index}", self.key)).role("listitem").label(task.words.clone());
        let line = line.description(draw.word(said).to_owned()).w_full().items_center().gap(10.0);
        line.px(8.0).py(5.0).child(sign).child(words.shrink())
    }
}

impl Part for TaskList {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&Message::ConversationTasks.into())));
    }

    fn width(&self) -> Width {
        Width::Full
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let title = draw.word(Message::ConversationTasks).to_owned();
        let done = self.tasks.iter().filter(|task| task.state.is_over()).count();
        let done = format!("{done} / {}", self.tasks.len());
        let head = row().w_full().items_center().gap(8.0).px(8.0).py(6.0);
        let head = head.child(rune::icon(&LIST, 13.0).color(palette.text_primary.color()).shrink_by(0.0).a11y_hidden());
        let head = head.child(draw.line(title.clone(), TextSize::Small, Weight::Medium, palette.text_primary));
        let head = head.child(rest(0.0)).child(draw.line(done, TextSize::Micro, Weight::Regular, palette.text_muted));
        let tasks = self.tasks.iter().enumerate().map(|(index, task)| self.task(draw, index, task));
        let list = col().w_full().max_h(TASKS_HIGH).scroll(ScrollSpec::default()).role("list");
        let card = card(draw).key(&*self.key).role(Role::Group.aria()).label(title).padding(6.0);
        card.child(head).child(list.children(tasks))
    }
}
