//! What was done in a turn before its answer, as the released client folds it (`process-fold.tsx`): one line
//! says how much it was, behind it stands one line for each step, and behind that what there is to know.

use std::rc::Rc;
use std::sync::Arc;

use codepuppy_contracts::session::{AnsweredQuestion, ChangedRow, Excerpt, FoundLine, FoundPage, StepFile};
use rune::{ColorSpan, El, Icon, TxHandler, col, el, row};

use super::super::button::Button;
use super::super::changes::counts;
use super::super::clock::running_time;
use super::super::code::copy_button;
use super::super::draw::{Draw, Picture, around, dot, pulse, rest};
use super::super::layout::{TextSize, Weight};
use super::super::{ChoiceLabel, Fact, Node, NodeKey, OptionalLabel, Part, Places, Role, UiIntent};
use super::results::{answers, change, files, found_lines, found_pages, text_of, written};
use crate::diff::diff_count;
use crate::i18n::Message;
use crate::icons::stroked;
use crate::theme::{Palette, Swatch};
use crate::tokens::{focus, leading, radius};

/// What stands before a step: what is done in it, or whose it is when it is not ours.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StepIcon {
    Read,
    List,
    Glob,
    Search,
    Link,
    Web,
    Terminal,
    Edit,
    Write,
    Skill,
    Task,
    Question,
    Cloud,
    /// Something of ours without a drawing of its own.
    Own,
    /// Of a connected service.
    Connector,
    Plugin,
    /// Nobody vouches for whose it is.
    Unknown,
    Thought,
}

macro_rules! drawings {
    ($($name:ident $id:literal $body:literal)+) => {
        $(static $name: Icon = stroked!($id, "2.05", $body);)+
    };
}

drawings! {
    READ "step-read" r#"<path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7-10-7-10-7z"/><circle cx="12" cy="12" r="2.5"/>"#
    LIST "step-list" r#"<path d="M8 6h13M8 12h13M8 18h13M3 6h.01M3 12h.01M3 18h.01"/>"#
    GLOB "step-glob" r#"<path d="M3 7l2-3h5l2 3h7v11H3z"/><path d="M8 13h8"/>"#
    SEARCH "step-search" r#"<circle cx="11" cy="11" r="7"/><path d="M21 21l-4.3-4.3"/>"#
    LINK "step-link" r#"<path d="M10 13a5 5 0 0 0 7.5.5l3-3a5 5 0 0 0-7-7l-1.7 1.7"/><path d="M14 11a5 5 0 0 0-7.5-.5l-3 3a5 5 0 0 0 7 7l1.7-1.7"/>"#
    WEB "step-web" r#"<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a15 15 0 0 1 0 18 15 15 0 0 1 0-18z"/>"#
    TERMINAL "step-terminal" r#"<path d="M4 17l6-6-6-6M12 19h8"/>"#
    EDIT "step-edit" r#"<path d="M12 20h9M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z"/>"#
    WRITE "step-write" r#"<path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z"/><path d="M14 3v6h6"/>"#
    SKILL "step-skill" r#"<path d="M12 3l2.5 5.5L20 11l-5.5 2.5L12 19l-2.5-5.5L4 11l5.5-2.5z"/>"#
    TASK "step-task" r#"<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>"#
    CLOUD "step-cloud" r#"<path d="M17.5 19a4.5 4.5 0 0 0 .8-8.94 6 6 0 0 0-11.7 1.4A3.75 3.75 0 0 0 7 19z"/>"#
    OWN "step-own" r#"<path d="M4 7l8-4 8 4-8 4z"/><path d="M4 7v10l8 4 8-4V7"/><path d="M12 11v10"/>"#
    CONNECTOR "step-connector" r#"<path d="M9 2v5M15 2v5M6 7h12v4a6 6 0 0 1-12 0zM12 17v5"/>"#
    PLUGIN "step-plugin" r#"<path d="M10 3a2 2 0 0 1 4 0v2h4a1 1 0 0 1 1 1v4h-2a2 2 0 0 0 0 4h2v4a1 1 0 0 1-1 1h-4v-2a2 2 0 0 0-4 0v2H6a1 1 0 0 1-1-1v-4h2a2 2 0 0 0 0-4H5V6a1 1 0 0 1 1-1h4z"/>"#
    UNKNOWN "step-unknown" r#"<circle cx="12" cy="12" r="9"/><path d="M9.5 9a2.5 2.5 0 0 1 4.8 1c0 1.7-2.3 2.2-2.3 3.6M12 17h.01"/>"#
    THOUGHT "step-thought" r#"<path d="M9.5 2a4.5 4.5 0 0 0-4.3 5.8A4 4 0 0 0 6 15.5a4 4 0 0 0 7 1 4 4 0 0 0 7-1 4 4 0 0 0 .8-7.7A4.5 4.5 0 0 0 14.5 2 4.5 4.5 0 0 0 12 3.3 4.5 4.5 0 0 0 9.5 2z"/>"#
}
/// After how many milliseconds a step that goes on says how long it does.
const LONG: i64 = 10_000;

static CLOSED: Icon = stroked!("step-closed", "2.4", r#"<path d="M9 6l6 6-6 6"/>"#);
static OPEN: Icon = stroked!("step-open", "2.4", r#"<path d="M6 9l6 6 6-6"/>"#);
static FAILED: Icon =
    stroked!("step-went-wrong", "1.7", r#"<circle cx="12" cy="12" r="9"/><path d="M4.9 4.9l14.2 14.2"/>"#);
static OPENS: Icon = stroked!(
    "step-opens",
    "1.7",
    r#"<path d="M15 3h6v6M10 14L21 3M21 14v5a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5"/>"#
);
static PAUSE: Icon = stroked!("step-pause", "2.2", r#"<path d="M9 5v14M15 5v14"/>"#);

impl StepIcon {
    pub(super) fn drawn(self, ink: Swatch) -> El {
        let drawing = match self {
            Self::Read => &READ,
            Self::List => &LIST,
            Self::Glob => &GLOB,
            Self::Search => &SEARCH,
            Self::Link => &LINK,
            Self::Web => &WEB,
            Self::Terminal => &TERMINAL,
            Self::Edit => &EDIT,
            Self::Write => &WRITE,
            Self::Skill => &SKILL,
            Self::Task => &TASK,
            Self::Cloud => &CLOUD,
            Self::Own | Self::Question => &OWN,
            Self::Connector => &CONNECTOR,
            Self::Plugin => &PLUGIN,
            Self::Unknown => &UNKNOWN,
            Self::Thought => &THOUGHT,
        };
        rune::icon(drawing, 14.0).color(ink.color()).shrink_by(0.0).a11y_hidden()
    }
}

/// The arrow of something that folds.
pub(super) fn arrow(is_open: bool, size: f32, ink: Swatch) -> El {
    let drawing = if is_open { &OPEN } else { &CLOSED };
    rune::icon(drawing, size).color(ink.color()).shrink_by(0.0).a11y_hidden()
}

/// The ring around a line that folds while the keyboard is on it.
pub(super) fn step_ring(line: El, palette: &Palette) -> El {
    line.focus_ring(focus::WIDTH, 0.0, palette.focus_ring.color())
}

/// How a step stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TurnStepState {
    #[default]
    Done,
    Running,
    /// It waits for the user to allow it.
    Waiting,
    Failed,
}

/// What an open step shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepDetail {
    /// A command, and what it wrote if that is known, letter by letter.
    Command { line: String, wrote: Excerpt<str> },
    /// What a program was given or wrote, letter by letter.
    Output(String),
    /// What was changed in a file, line by line.
    Change(Excerpt<[ChangedRow]>),
    /// The files it was about, with what became of them.
    Files(Excerpt<[StepFile]>),
    /// Lines that were found in files.
    Lines(Excerpt<[FoundLine]>),
    /// Pages of the web that were found. A press on one chooses it from `list`, the first of them as `from`.
    Pages { pages: Excerpt<[FoundPage]>, list: &'static str, from: usize },
    /// The file that was written: how it begins, and how many lines it has.
    Written { path: String, text: Excerpt<str>, lines: usize },
    /// What the user was asked, and which of the options they chose or what they wrote.
    Answers(Arc<[AnsweredQuestion]>),
    /// What the model thought.
    Thought(String),
    /// What went wrong, in the words of the tool. It can be copied.
    Error(Excerpt<str>),
    /// The same with why, as the user understands it. Where that `is_enough` the words of the tool are only copied.
    Because { why: ChoiceLabel, said: Excerpt<str>, is_enough: bool },
    /// A sentence about the step.
    Note(ChoiceLabel),
    /// A button for what gets it going: these words, which send the intent.
    Act { words: ChoiceLabel, press: UiIntent },
    /// The way to what the step made or began: these words, which send the intent.
    Open { words: ChoiceLabel, press: UiIntent },
    /// Where it comes from and where it ran, at the foot.
    Origin(ChoiceLabel),
}

/// One step of a turn: a line with what was done to what and how it ended. It opens to what there is to know,
/// or to the steps it stands for.
///
/// It opens and closes by itself; a page that has to know gives it [`TurnStep::open`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TurnStep {
    pub key: NodeKey,
    pub icon: Option<StepIcon>,
    pub picture: Option<Picture>,
    pub verb: Option<ChoiceLabel>,
    pub object: Option<String>,
    pub is_code: bool,
    pub state: TurnStepState,
    pub since: Option<i64>,
    pub changed: Option<(u32, u32)>,
    pub end: Vec<ChoiceLabel>,
    pub detail: Vec<StepDetail>,
    pub is_open: Option<bool>,
    pub toggle: Option<UiIntent>,
    pub places: Places<2>,
}

impl TurnStep {
    pub fn new(key: impl Into<NodeKey>) -> TurnStep {
        let key = key.into();
        let places = Places::new(&key);
        TurnStep {
            key,
            icon: None,
            picture: None,
            verb: None,
            object: None,
            is_code: false,
            state: TurnStepState::default(),
            since: None,
            changed: None,
            end: Vec::new(),
            detail: Vec::new(),
            is_open: None,
            toggle: None,
            places,
        }
    }

    with! {
        fn icon(icon: StepIcon) => icon = Some(icon);
        /// The picture what it uses has of its own. It stands before the object.
        fn picture(picture: Option<Picture>) => picture = picture;
        /// What was done.
        fn verb(words: impl Into<OptionalLabel>) => verb = words.into().0;
        /// To what: a path, a command, words that were searched for.
        fn object(object: impl Into<String>) => object = Some(object.into()).filter(|object| !object.is_empty());
        /// The object is written letter by letter: a path, a command.
        fn code(is_code: bool) => is_code = is_code;
        fn state(state: TurnStepState) => state = state;
        /// When it began, in milliseconds since the epoch. One that runs says after a while how long it does, in
        /// the place of the last words at its end.
        fn since(began: Option<i64>) => since = began;
        /// How many lines came and went.
        fn changed(lines: Option<(u32, u32)>) => changed = lines.filter(|lines| *lines != (0, 0));
        /// A few words each at its end: where it ran, how it ended.
        fn end(words: Vec<ChoiceLabel>) => end = words;
        /// What it shows when it is open.
        fn detail(detail: Vec<StepDetail>) => detail = detail;
    }

    /// The page says whether it is open; `toggle` is sent when it is to change.
    #[must_use]
    pub fn open(mut self, is_open: bool, toggle: impl Into<UiIntent>) -> TurnStep {
        self.is_open = Some(is_open);
        self.toggle = Some(toggle.into());
        self
    }

    places! {
        /// The steps it stands for: several of one kind, one after another.
        fn steps => 0;
        /// What stands under its line whether it is open or not: what goes on since, what there is to open.
        fn under => 1;
    }

    /// Whether there is anything behind it.
    fn opens(&self) -> bool {
        !self.detail.is_empty() || !self.places.at(0).is_empty()
    }

    fn drawn(&self, draw: &Draw<'_>, is_sub: bool, is_live: bool) -> El {
        let palette = draw.palette();
        let key = &*self.key;
        let is_open = self.opens() && self.is_open.unwrap_or_else(|| draw.memory.is_unfolded(key, false));
        let is_thought = self.icon == Some(StepIcon::Thought);
        let is_quiet = is_live && self.state == TurnStepState::Done;
        let ink = match self.state {
            TurnStepState::Failed | TurnStepState::Waiting => palette.warning.foreground,
            _ => palette.text_muted,
        };
        let size = if is_sub { TextSize::Caption } else { TextSize::Small };
        let icon = self.icon.filter(|_| !is_sub).map(|icon| icon.drawn(ink));
        let picture = self.picture.clone().map(|picture| draw.mark(&picture.into(), 16.0, ink).shrink_by(0.0));
        let verb = self.verb.as_ref().filter(|_| !is_sub).map(|words| {
            let (weight, ink) = match (is_thought, self.state) {
                (true, TurnStepState::Running) => (Weight::Regular, palette.accent),
                (true, _) => (Weight::Regular, palette.text_secondary),
                (false, _) if is_quiet => (Weight::Medium, palette.text_muted),
                (false, _) => (Weight::Medium, palette.text_primary),
            };
            draw.line(draw.say(words), size, weight, ink).shrink_by(0.0)
        });
        let object = self.object.as_ref().map(|object| object.split_whitespace().collect::<Vec<_>>().join(" "));
        let words = self.verb.as_ref().map(|words| draw.say(words)).into_iter().chain(object.clone());
        let words = words.chain(self.changed.map(|(added, removed)| diff_count(added, removed)));
        let said = words.chain(self.end.iter().map(|words| draw.say(words))).collect::<Vec<_>>().join(" ");
        let object = object.map(|object| {
            let ink = if is_sub { palette.text_secondary } else { palette.text_muted };
            if !self.is_code {
                return draw.line(object, size, Weight::Regular, ink);
            }
            let style = draw.theme.typography.as_code(draw.style(TextSize::Caption, Weight::Regular));
            let object = rune::text(object).font(style.lh(style.size * leading::SNUG)).color(ink.color());
            object.shrink().truncate()
        });
        let clock = self.since.filter(|_| self.state == TurnStepState::Running).map(|since| {
            let (catalog, goes_on) = (*draw.catalog, self.end.last().map(|words| draw.say(words)).unwrap_or_default());
            let says = move |millis| {
                let waited = || catalog.filled(Message::StepWaited, &running_time(millis));
                if millis > LONG { waited() } else { goes_on.clone() }
            };
            draw.clock(format!("{key}:clock"), since, says, TextSize::Caption, Weight::Regular, ink)
        });
        let stays = self.end.len().saturating_sub(usize::from(clock.is_some()));
        let end = self.end[..stays].iter().map(|words| {
            let line = draw.line(draw.say(words), TextSize::Caption, Weight::Regular, ink);
            line.font_features([(*b"tnum", 1)]).shrink_by(0.0).a11y_hidden()
        });
        let end = end.chain(clock);
        let changed = self.changed.map(|(added, removed)| counts(draw, TextSize::Micro, added, removed));
        let changed = changed.map(El::a11y_hidden);
        let ring = (self.state == TurnStepState::Running && !is_thought).then(|| draw.ring(true));
        let has_arrow = self.opens().then(|| {
            let arrow = arrow(is_open, 11.0, palette.text_muted);
            if is_open { arrow } else { arrow.group_opacity(0.0, 1.0) }
        });
        let under = self.places.at(1);
        let under = (!under.is_empty()).then(|| {
            let under = under.iter().map(|node| draw.host.node(node));
            col().w_full().items_start().gap(6.0).pl(if is_sub { 0.0 } else { 22.0 }).mt(2.0).mb(6.0).children(under)
        });
        let least = if is_sub { 24.0 } else { 26.0 };
        let mut line = row()
            .key(key)
            .role(Role::Button.aria())
            .label(said)
            .min_h(least)
            .items_center()
            .gap(8.0)
            .ml(-6.0)
            .px(6.0)
            .py(2.0)
            .radius(radius::SM)
            .children(icon)
            .children(verb.map(El::a11y_hidden))
            .children(picture)
            .children(object.map(El::a11y_hidden))
            .child(rest(0.0))
            .child(
                row()
                    .items_center()
                    .shrink_by(0.0)
                    .gap(6.0)
                    .children(ring)
                    .children(changed)
                    .children(end)
                    .children(has_arrow),
            );
        if self.state == TurnStepState::Waiting {
            line = line.fill(palette.warning.surface.color());
        }
        if !self.opens() {
            return around(key, col().w_full().child(line.role(Role::Group.aria())).children(under));
        }
        let press = self.toggle.map_or_else(|| fold(draw, key, !is_open), |toggle| draw.press(toggle));
        line = step_ring(line.focusable(true).expanded(is_open), palette).hover_group_pointer();
        line = line.hover_fill(palette.overlay_hover.color()).press_on_return().on_press(press);
        around(key, col().w_full().child(line).children(under).children(is_open.then(|| self.behind(draw))))
    }

    /// What it opens to.
    fn behind(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let steps = self.places.at(0);
        if !steps.is_empty() {
            let steps = steps.iter().filter_map(|step| <&TurnStep>::try_from(step).ok());
            return col().ml(16.0).mb(4.0).children(steps.map(|step| step.drawn(draw, true, false)));
        }
        let detail = self.detail.iter().enumerate().map(|(index, detail)| {
            let code = || {
                let style = draw.theme.typography.as_code(draw.style(TextSize::Small, Weight::Regular));
                style.lh(style.size * 1.6)
            };
            let words_of = |text: &str, style| rune::text(text.to_owned()).font(style).selectable(true).wrap();
            let place = format!("{}:detail-{index}", self.key);
            let scrolls_from = |height: f32, inside: El| {
                col().key(place.clone()).w_full().max_h(height).scroll(rune::ScrollSpec::default()).child(inside)
            };
            let scrolls = |inside| scrolls_from(240.0, inside);
            match detail {
                StepDetail::Command { line, wrote } => {
                    let (wrote, more) = text_of(draw, &place, wrote, None);
                    let shown = format!("$ {line}\n{wrote}");
                    let sign = ColorSpan::new(0, 1, palette.accent.color());
                    let words = words_of(shown.trim_end(), code()).color(palette.text_secondary.color());
                    let words = words.color_spans_shared(Rc::from([sign]));
                    scrolls(col().w_full().px(14.0).py(11.0).child(words).children(more))
                }
                StepDetail::Output(text) => {
                    let words = words_of(text, code()).color(palette.text_secondary.color());
                    scrolls(words.px(14.0).py(11.0))
                }
                StepDetail::Thought(text) => {
                    let style = draw.style(TextSize::Small, Weight::Regular);
                    let words = words_of(text, style.lh(style.size * 1.6)).color(palette.text_secondary.color());
                    scrolls(words.px(12.0).py(9.0))
                }
                StepDetail::Error(text) | StepDetail::Because { said: text, .. } => {
                    let (why, is_enough) = match detail {
                        StepDetail::Because { why, is_enough, .. } => (Some(why), *is_enough),
                        _ => (None, false),
                    };
                    let ink = palette.text_primary;
                    let why = why.map(|why| draw.words(draw.say(why), TextSize::Small, Weight::Regular, ink));
                    let style = draw.theme.typography.as_code(draw.style(TextSize::Caption, Weight::Regular));
                    let (said, more) = text_of(draw, &place, text, None);
                    let words = words_of(said, style.lh(style.size * 1.6)).color(palette.danger.foreground.color());
                    let sign = rune::icon(&FAILED, 15.0).color(palette.danger.foreground.color()).shrink_by(0.0);
                    let failed = draw.word(Message::StepWentWrong);
                    let failed = draw.line(failed, TextSize::Small, Weight::Medium, palette.text_primary);
                    let copy = copy_button(draw, format!("{place}:copy"), Message::StepCopyError, &text.all);
                    let head = row().w_full().items_center().gap(9.0).pt(6.0).pl(13.0).pr(8.0);
                    let head = head.child(sign.a11y_hidden()).child(failed).child(rest(0.0)).child(copy);
                    // The words stand under those of the head.
                    let body = col().w_full().gap(4.0).pt(4.0).pr(14.0).pb(10.0).pl(37.0).children(why);
                    let body = if is_enough { body } else { body.child(words).children(more) };
                    col().w_full().child(head).child(scrolls(body))
                }
                StepDetail::Change(rows) => scrolls_from(280.0, change(draw, &place, rows)),
                StepDetail::Files(all) => scrolls(files(draw, &place, all)),
                StepDetail::Lines(all) => scrolls(found_lines(draw, &place, all)),
                StepDetail::Pages { pages, list, from } => scrolls(found_pages(draw, &place, pages, (*list, *from))),
                StepDetail::Written { path, text, lines } => scrolls(written(draw, &place, path, text, *lines)),
                StepDetail::Answers(asked) => scrolls(answers(draw, asked)),
                StepDetail::Note(words) => {
                    let ink = palette.text_secondary;
                    draw.words(draw.say(words), TextSize::Caption, Weight::Regular, ink).px(12.0).py(9.0)
                }
                StepDetail::Act { words, press } => {
                    let act = Button::new(format!("{place}:act"), words.clone()).xs().press(*press);
                    row().px(12.0).py(8.0).child(act.draw(draw))
                }
                StepDetail::Open { words, press } => {
                    let words = draw.say(words);
                    let sign = rune::icon(&OPENS, 12.0).color(palette.accent.color()).shrink_by(0.0).a11y_hidden();
                    let name = draw.line(words.clone(), TextSize::Micro, Weight::Medium, palette.accent);
                    let open =
                        row().key(format!("{place}:open")).role(Role::Button.aria()).label(words).focusable(true);
                    let open = open.items_center().gap(4.0).px(8.0).py(2.0).radius(radius::FULL);
                    let open = open.focus_ring(focus::WIDTH, focus::GAP, palette.focus_ring.color());
                    let open = open.hover_fill(palette.accent_subtle.color()).child(sign).child(name);
                    row().px(6.0).py(6.0).child(open.press_on_return().on_press(draw.press(*press)))
                }
                StepDetail::Origin(words) => {
                    let words = draw.words(draw.say(words), TextSize::Micro, Weight::Regular, palette.text_muted);
                    let foot = col().w_full().px(12.0).py(7.0).child(words);
                    if index == 0 {
                        foot
                    } else {
                        foot.border_sides([1.0, 0.0, 0.0, 0.0], palette.border_faint.color())
                    }
                }
            }
        });
        let ground = col().ml(22.0).mt(2.0).mb(8.0).padding(1.0).radius(radius::MD);
        let ground = ground.fill(palette.subtle_background.color());
        ground.border(1.0, palette.border_faint.color()).clip_rounded(radius::MD).children(detail)
    }
}

/// Folds or unfolds the group `key` of the window.
pub(super) fn fold(draw: &Draw<'_>, key: &str, unfolds: bool) -> TxHandler {
    let (memory, key) = (draw.memory.clone(), key.to_owned());
    TxHandler::from_erased(move |_, _| memory.unfold(&key, unfolds))
}

impl Part for TurnStep {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Button
    }

    fn nodes(&self) -> &[Node] {
        &self.places.0
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.places.0
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(self.verb.as_ref()));
        self.end.iter().for_each(|words| tell(Fact::Words(Some(words))));
        for detail in &self.detail {
            if let StepDetail::Note(words)
            | StepDetail::Origin(words)
            | StepDetail::Act { words, .. }
            | StepDetail::Open { words, .. } = detail
            {
                tell(Fact::Words(Some(words)));
            }
            if let StepDetail::Act { press, .. } | StepDetail::Open { press, .. } = detail {
                tell(Fact::Sends(Some(*press)));
            }
        }
        tell(Fact::Sends(self.toggle));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        self.drawn(draw, false, false)
    }
}

/// What a turn that goes on is at. The line over its steps says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepsNow {
    /// What is done now, to what, and which step it is. It is said while the steps stand open.
    Doing { words: ChoiceLabel, object: Option<String>, step: Option<ChoiceLabel> },
    /// The turn goes on when the user has decided something, and where that is asked.
    Waiting { words: ChoiceLabel, hint: ChoiceLabel },
}

/// The steps of a turn, folded behind one line. They stand open while they are done and fold when the answer
/// begins; what the user chose holds. While the turn runs only the last two that are done stay beside those
/// that go on.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TurnSteps {
    pub key: NodeKey,
    pub words: ChoiceLabel,
    pub failed: Option<ChoiceLabel>,
    pub now: Option<StepsNow>,
    pub status: Option<ChoiceLabel>,
    pub is_answering: bool,
    pub took: Option<ChoiceLabel>,
    pub since: Option<i64>,
    pub places: Places<1>,
}

impl TurnSteps {
    /// `words` say how much it was.
    pub fn new(key: impl Into<NodeKey>, words: impl Into<ChoiceLabel>) -> TurnSteps {
        let key = key.into();
        let places = Places::new(&key);
        TurnSteps {
            key,
            words: words.into(),
            failed: None,
            now: None,
            status: None,
            is_answering: false,
            took: None,
            since: None,
            places,
        }
    }

    with! {
        /// What did not go well, said in its colour.
        fn failed(words: impl Into<OptionalLabel>) => failed = words.into().0;
        /// The answer has begun: they fold.
        fn answering(is_answering: bool) => is_answering = is_answering;
        /// How long the turn took, once it is over.
        fn took(words: impl Into<OptionalLabel>) => took = words.into().0;
        /// When the turn began, in milliseconds since the epoch. While it goes on the line says how long it does.
        fn since(began: Option<i64>) => since = began;
    }

    /// The turn goes on. `status` is what a reader is told when it changes: that it does, or what it waits for.
    #[must_use]
    pub fn running(self, now: StepsNow, status: impl Into<ChoiceLabel>) -> TurnSteps {
        TurnSteps { now: Some(now), status: Some(status.into()), ..self }
    }

    places! {
        /// [`TurnStep`]s and, between them, what the model said in passing.
        fn steps => 0;
    }

    /// The steps that stand in the list while the turn runs, and how many are before them.
    fn latest(&self) -> (Vec<&Node>, usize) {
        let nodes = self.places.at(0);
        let is_done = |node: &Node| {
            <&TurnStep>::try_from(node)
                .map_or(true, |step| step.state == TurnStepState::Done || step.state == TurnStepState::Failed)
        };
        let done = nodes.iter().filter(|node| is_done(node)).count();
        let mut hidden = done.saturating_sub(2);
        let count = hidden;
        let left = nodes.iter().filter(|node| {
            let is_hidden = is_done(node) && hidden > 0;
            hidden -= usize::from(is_hidden);
            !is_hidden
        });
        (left.collect(), count)
    }

    fn line(&self, draw: &Draw<'_>, is_open: bool) -> El {
        let palette = draw.palette();
        let key = &*self.key;
        let is_waiting = matches!(self.now, Some(StepsNow::Waiting { .. }));
        // Folded it says how much it was, but never keeps from the user that he is asked something.
        let now = self.now.as_ref().filter(|_| is_open || is_waiting);
        let quiet = if now.is_some() { palette.text_secondary } else { palette.text_muted };
        let say =
            |words: &ChoiceLabel, weight, ink| draw.line(draw.say(words), TextSize::Small, weight, ink).shrink_by(0.0);
        let turns = |line: El| line.group_color(palette.text_primary.color());
        // How long the turn goes on, behind the words `before`. A time is the first to give way in a window that is
        // too narrow for the line, after what is worked on.
        let clock = |before: String, ink| {
            let says = move |millis| format!("{before}{}", running_time(millis));
            let clock = |since| draw.clock(format!("{key}:clock"), since, says, TextSize::Small, Weight::Regular, ink);
            self.since.map(clock).map(|clock| clock.shrink().truncate())
        };
        let mut said = Vec::new();
        let mut hear = |words: &ChoiceLabel| said.push(draw.say(words));
        let tall = draw.style(TextSize::Small, Weight::Regular).size * leading::NORMAL;
        let line = row().key(key).items_center().gap(7.0).px(8.0).min_h(tall + 8.0).radius(radius::MD).max_w_full();
        let mut line = line.child(arrow(is_open, 12.0, palette.text_muted));
        match now {
            None => {
                hear(&self.words);
                let words = say(&self.words, Weight::Regular, quiet).font_features([(*b"tnum", 1)]);
                line = line.child(turns(words));
                if let Some(failed) = &self.failed {
                    hear(failed);
                    line = line.child(dot(palette)).child(say(failed, Weight::Regular, palette.warning.foreground));
                }
                if let Some(took) = self.took.as_ref().filter(|_| self.now.is_none()) {
                    hear(took);
                    let took = say(took, Weight::Regular, quiet).font_features([(*b"tnum", 1)]).shrink();
                    line = line.child(dot(palette)).child(turns(took));
                }
                if self.now.is_some() {
                    if let Some(clock) = clock(String::new(), quiet) {
                        line = line.child(dot(palette)).child(turns(clock));
                    }
                    line = line.child(pulse(palette, 7.0));
                }
            }
            Some(StepsNow::Doing { words, object, step }) => {
                hear(words);
                line = line.child(pulse(palette, 7.0)).child(say(words, Weight::Medium, palette.text_primary));
                if let Some(object) = object {
                    hear(&object.clone().into());
                    let object = draw.line(object.clone(), TextSize::Small, Weight::Regular, palette.text_muted);
                    line = line.child(object.max_w(350.0).shrink_by(1000.0));
                }
                step.iter().for_each(&mut hear);
                let at = match (step, self.since) {
                    (None, None) => None,
                    (Some(step), None) => Some(say(step, Weight::Regular, quiet).font_features([(*b"tnum", 1)])),
                    (step, Some(_)) => {
                        let before = step.as_ref().map(|step| format!("{} · ", draw.say(step)));
                        clock(before.unwrap_or_default(), quiet)
                    }
                };
                if let Some(at) = at {
                    line = line.child(dot(palette)).child(at);
                }
            }
            Some(StepsNow::Waiting { words, hint }) => {
                hear(words);
                hear(hint);
                let sign = rune::icon(&PAUSE, 12.0).color(palette.warning.foreground.color());
                let hint = draw.line(draw.say(hint), TextSize::Caption, Weight::Regular, palette.text_muted);
                line = line.child(sign.shrink_by(0.0).a11y_hidden());
                line = line.child(say(words, Weight::Medium, palette.text_primary)).child(dot(palette)).child(hint);
                line = line.px(14.0).min_h(tall + 18.0).radius(radius::LG).fill(palette.warning.surface.color());
                line = line.border(1.0, palette.warning.foreground.color().alpha(0.4));
            }
        }
        let line = line.ml(if is_waiting { 0.0 } else { -8.0 }).role(Role::Button.aria()).label(said.join(" "));
        let line = step_ring(line.focusable(true).expanded(is_open), palette).hover_group_pointer();
        let line = if is_waiting { line } else { line.hover_fill(palette.overlay_hover.color()) };
        line.press_on_return().on_press(fold(draw, key, !is_open))
    }
}

impl Part for TurnSteps {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Button
    }

    fn nodes(&self) -> &[Node] {
        &self.places.0
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.places.0
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        let now = match &self.now {
            Some(StepsNow::Doing { words, step, .. }) => [Some(words), step.as_ref()],
            Some(StepsNow::Waiting { words, hint }) => [Some(words), Some(hint)],
            None => [None, None],
        };
        let words = [Some(&self.words), self.failed.as_ref(), self.took.as_ref(), self.status.as_ref()];
        words.into_iter().chain(now).for_each(|words| tell(Fact::Words(words)));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let key = &*self.key;
        let has_steps = !self.places.at(0).is_empty();
        let is_running = self.now.is_some();
        let is_open = draw.memory.is_unfolded(key, is_running && !self.is_answering);
        let whole = format!("{key}:all");
        let is_short = is_running && !draw.memory.is_unfolded(&whole, false);
        let list = (is_open && has_steps).then(|| {
            let (steps, hidden) = if is_short { self.latest() } else { (self.places.at(0).iter().collect(), 0) };
            let more = (hidden > 0).then(|| {
                let words = draw.catalog.filled(Message::ConversationStepsEarlier, &hidden.to_string());
                let line = draw.line(words.clone(), TextSize::Small, Weight::Regular, palette.text_muted);
                let more = row().key(whole.clone()).role(Role::Button.aria()).label(words).expanded(false);
                let tall = draw.style(TextSize::Small, Weight::Regular).size * leading::NORMAL + 6.0;
                let more = more.items_center().gap(7.0).px(8.0).min_h(tall).radius(radius::MD).focusable(true);
                // It stands under the signs of the steps, without one of its own.
                let more = more.child(el().size(11.0, 1.0).shrink_by(0.0));
                let more = more.child(line.group_color(palette.text_secondary.color())).hover_group_pointer();
                let more = step_ring(more, palette).hover_fill(palette.overlay_hover.color());
                around(&whole, row().child(more.press_on_return().on_press(fold(draw, &whole, true))))
            });
            let steps = steps.into_iter().map(|step| match <&TurnStep>::try_from(step) {
                Ok(step) => step.drawn(draw, false, is_running),
                Err(_) => around(step.key(), col().w_full().my(3.0).child(draw.host.node(step))),
            });
            let list = col().key(format!("{key}:list")).role("none").mt(2.0).mb(2.0).ml(5.0).pl(15.0);
            let rail = el().pin(Some(0.0), Some(0.0), None, Some(0.0)).w(1.0).fill(palette.hairline.color());
            list.child(rail).children(more).children(steps)
        });
        let status = self.status.as_ref().filter(|_| is_running).map(|words| {
            let words = draw.say(words);
            el().key(format!("{key}:status")).size(0.0, 0.0).role(Role::Status.aria()).label(words)
        });
        let line = row().child(self.line(draw, is_open));
        around(key, col().w_full().min_w(0.0).child(line).children(status).children(list))
    }
}
