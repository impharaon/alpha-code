//! `StepProcessRow` and `CollapsibleGroup`: folded to one line until the user looks at it.

use rune::{El, TxHandler, col, el, row};

use super::draw::{Draw, rest, ringed, soft};
use super::layout::{TextSize, Weight};
use super::{ChoiceLabel, Fact, Node, NodeKey, OptionalLabel, Part, Places, Role, Status, Width};
use crate::icons::{IconName, icon};
use crate::tokens::{leading, radius};

/// The key of the line that folds and unfolds the group keyed `key`.
pub fn fold_key(key: &str) -> String {
    format!("{key}:fold")
}

/// The line that folds and unfolds what is under it.
struct Fold<'a> {
    key: &'a str,
    is_open: bool,
}

impl<'a> Fold<'a> {
    fn new(draw: &Draw<'_>, key: &'a str, is_open_at_first: bool) -> Fold<'a> {
        Fold { key, is_open: draw.memory.is_unfolded(key, is_open_at_first) }
    }

    /// The key of what is folded.
    fn body_key(&self) -> String {
        format!("{}:body", self.key)
    }

    /// `line` as the button, with the arrow before `inside`.
    fn drawn(&self, draw: &Draw<'_>, line: El, inside: Vec<El>) -> El {
        let palette = draw.palette();
        let arrow = if self.is_open { IconName::ChevronDown } else { IconName::ChevronRight };
        let (memory, key, is_open) = (draw.memory.clone(), self.key.to_owned(), self.is_open);
        let turn = TxHandler::any(move |_| memory.unfold(&key, !is_open));
        let line = line
            .key(fold_key(self.key))
            .role(Role::Button.aria())
            .focusable(true)
            .expanded(is_open)
            .controls(self.body_key())
            .items_center()
            .gap(6.0)
            .radius(radius::SM)
            .hover_group_pointer()
            .hover_fill(palette.overlay_hover.color());
        ringed(soft(line), palette)
            .child(icon(arrow, 14.0, palette.text_muted))
            .children(inside)
            .press_on_return()
            .on_press(turn)
    }
}

/// How far a [`ProcessStep`] is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StepState {
    #[default]
    Done,
    Running,
    Pending,
}

impl StepState {
    /// The status with the same word.
    const fn status(self) -> Status {
        match self {
            Self::Done => Status::Success,
            Self::Running => Status::Running,
            Self::Pending => Status::Pending,
        }
    }
}

/// One step of a [`StepProcessRow`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProcessStep {
    pub label: ChoiceLabel,
    /// What it is about, in the font of code after the words: a file, a command.
    pub code: Option<String>,
    pub icon: Option<IconName>,
    pub time: Option<ChoiceLabel>,
    pub state: StepState,
}

impl ProcessStep {
    pub fn new(label: impl Into<ChoiceLabel>, state: StepState) -> ProcessStep {
        ProcessStep { label: label.into(), code: None, icon: None, time: None, state }
    }

    with! {
        /// What it is about, in the font of code after the words: a file, a command.
        fn code(code: impl Into<String>) => code = Some(code.into());
        fn icon(name: IconName) => icon = Some(name);
        /// How long it took, at the end of the line. One that runs shows that it does instead.
        fn time(words: impl Into<OptionalLabel>) => time = words.into().0;
    }
}

/// What was done, folded to one line; unfolded, step by step.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct StepProcessRow {
    pub key: NodeKey,
    pub summary: ChoiceLabel,
    pub steps: Vec<ProcessStep>,
    pub is_open_at_first: bool,
}

impl StepProcessRow {
    pub fn new(key: impl Into<NodeKey>, summary: impl Into<ChoiceLabel>, steps: Vec<ProcessStep>) -> StepProcessRow {
        StepProcessRow { key: key.into(), summary: summary.into(), steps, is_open_at_first: false }
    }

    with! {
        /// Unfolded until the user folds it.
        fn open_at_first() => is_open_at_first = true;
    }
}

/// How far the bullets stand before the words of the steps.
const BULLET: f32 = 16.0;

fn drawn_step(draw: &Draw<'_>, step: &ProcessStep) -> El {
    let palette = draw.palette();
    let bullet = el().size(7.0, 7.0).radius(3.5).ml(-BULLET).mr(BULLET - 7.0 - 8.0).a11y_hidden();
    let bullet = match step.state {
        StepState::Done => bullet.fill(palette.text_muted.color()),
        StepState::Running => {
            let info = palette.info;
            bullet.fill(info.foreground.color()).outline(3.0, 0.0, info.surface.color())
        }
        StepState::Pending => bullet.fill(palette.canvas.color()).border(1.5, palette.border_strong.color()),
    };
    let label = draw.say(&step.label);
    let quiet = |words: String| {
        draw.label(words, TextSize::Caption, Weight::Regular, palette.text_muted).font_features([(*b"tnum", 1)])
    };
    let code = step.code.as_ref().map(|code| {
        let scale = &draw.theme.typography;
        let style = scale.code(TextSize::Small.points(scale) * (11.5 / 12.5));
        let code = rune::text(code.clone()).font(style.lh(style.size * leading::SNUG)).shrink().wrap().a11y_hidden();
        let ground = row().shrink().px(5.0).py(1.0).radius(radius::XS).fill(palette.muted_background.color());
        ground.child(code.color(palette.text_primary.color()))
    });
    let time = match step.state {
        StepState::Running => Some(draw.loader(12.0, palette.text_muted)),
        _ => step.time.as_ref().map(|time| quiet(draw.say(time))),
    };
    let read = [Some(label.clone()), step.code.clone(), step.time.as_ref().map(|time| draw.say(time))];
    let read = read.into_iter().flatten().collect::<Vec<_>>().join(" ");
    row()
        .role(Role::ListItem.aria())
        .label(format!("{}: {read}", step.state.status().word(draw)))
        .items_center()
        .gap(8.0)
        .min_h(28.0)
        .child(bullet)
        .children(step.icon.map(|name| icon(name, 14.0, palette.text_muted)))
        .child(draw.label(label, TextSize::Small, Weight::Regular, palette.text_secondary))
        .children(code)
        .child(rest(8.0))
        .children(time)
}

impl Part for StepProcessRow {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.summary)));
        for step in &self.steps {
            tell(Fact::Words(Some(&step.label)));
            tell(Fact::Words(step.time.as_ref()));
        }
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let fold = Fold::new(draw, &self.key, self.is_open_at_first);
        let summary = draw.say(&self.summary);
        let words = draw.label(summary.clone(), TextSize::Label, Weight::Regular, palette.text_muted);
        let line = row().self_start().max_w_full().pl(6.0).pr(8.0).ml(-6.0).py(draw.inset(28.0, TextSize::Label));
        let line = fold.drawn(draw, line, vec![words.group_color(palette.text_secondary.color())]).label(summary);
        let steps = fold.is_open.then(|| {
            let thread = el().pin(Some(5.0), Some(6.0), None, Some(10.0)).w(1.0).fill(palette.border.color());
            col()
                .key(fold.body_key())
                .role(Role::List.aria())
                .mt(2.0)
                .mb(4.0)
                .ml(1.0)
                .pl(18.0)
                .child(thread.a11y_hidden())
                .children(self.steps.iter().map(|step| drawn_step(draw, step)))
        });
        col().key(&*self.key).child(line).children(steps)
    }
}

/// Anything folded under a line that says what it is.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CollapsibleGroup {
    pub key: NodeKey,
    pub title: ChoiceLabel,
    pub icon: Option<IconName>,
    pub detail: Option<ChoiceLabel>,
    pub note: Option<ChoiceLabel>,
    pub is_open_at_first: bool,
    pub is_section: bool,
    pub places: Places<2>,
}

impl CollapsibleGroup {
    pub fn new(key: impl Into<NodeKey>, title: impl Into<ChoiceLabel>) -> CollapsibleGroup {
        let key = key.into();
        let places = Places::new(&key);
        let title = title.into();
        CollapsibleGroup {
            key,
            title,
            icon: None,
            detail: None,
            note: None,
            is_open_at_first: false,
            is_section: false,
            places,
        }
    }

    with! {
        fn icon(name: IconName) => icon = Some(name);
        /// What it is about, after the title on the same line.
        fn detail(words: impl Into<OptionalLabel>) => detail = words.into().0;
        /// What is said at the end of the line.
        fn note(words: impl Into<OptionalLabel>) => note = words.into().0;
        /// Unfolded until the user folds it.
        fn open_at_first() => is_open_at_first = true;
        /// A part of a page: its head is small and quiet, and what is under it is as wide as the page.
        fn section() => is_section = true;
    }
    places! {
        /// What is folded.
        fn children => 0;
        /// A status or a badge at the end of the line.
        fn meta => 1;
    }
}

impl Part for CollapsibleGroup {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn nodes(&self) -> &[Node] {
        &self.places.0
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.places.0
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.title)));
        tell(Fact::Words(self.detail.as_ref()));
        tell(Fact::Words(self.note.as_ref()));
    }

    fn width(&self) -> Width {
        Width::Full
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let fold = Fold::new(draw, &self.key, self.is_open_at_first);
        let title = draw.say(&self.title);
        let detail = self.detail.as_ref().map(|detail| draw.say(detail));
        let lit = |part: El| part.group_color(palette.text_primary.color());
        // With something after it the title is the name of a thing, and stands out.
        let (size, weight, ink) = match (self.is_section, detail.is_some()) {
            (true, _) => (TextSize::Caption, Weight::Medium, palette.text_muted),
            (false, true) => (TextSize::Label, Weight::Strong, palette.text_secondary),
            (false, false) => (TextSize::Label, Weight::Regular, palette.text_secondary),
        };
        let mark = self.icon.map(|name| lit(icon(name, 14.0, palette.text_secondary)));
        let words = lit(draw.label(title.clone(), size, weight, palette.text_secondary));
        let rest_of_it = detail.clone().map(|detail| {
            let line = draw.line(detail.clone(), size, Weight::Regular, ink);
            lit(line).help_when_truncated(detail)
        });
        let note = self
            .note
            .as_ref()
            .map(|note| draw.label(draw.say(note), TextSize::Label, Weight::Regular, palette.text_muted));
        let line = if self.is_section {
            row().self_start().pr(6.0).py(draw.inset(28.0, size))
        } else {
            row().px(8.0).py(draw.inset(32.0, size))
        };
        let gap = (!self.is_section).then(|| rest(6.0));
        let inside = mark.into_iter().chain([words]).chain(rest_of_it).chain(gap).chain(note);
        let inside = inside.chain(draw.nodes(self.places.at(1))).collect();
        let name = detail.map_or_else(|| title.clone(), |detail| format!("{title} {detail}"));
        let line = fold.drawn(draw, line, inside).label(name);
        let body = fold.is_open.then(|| {
            let body = col().key(fold.body_key()).pt(4.0).gap(8.0);
            let body = if self.is_section { body } else { body.pr(8.0).pb(8.0).pl(28.0) };
            body.children(draw.in_column(self.places.at(0)))
        });
        col().key(&*self.key).radius(radius::MD).child(line).children(body)
    }
}
