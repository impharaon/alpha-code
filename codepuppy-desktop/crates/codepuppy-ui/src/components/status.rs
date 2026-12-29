//! `StatusIndicator`, `Skeleton`, the turning loader and the meters: how something is going.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, TAU};

use rune::{Beat, El, LoopSpec, Sequence, col, el, row};

use super::chart::ems;
use super::draw::{Draw, pulse};
use super::layout::{TextSize, Weight};
use super::{ChoiceLabel, Fact, NodeKey, OptionalLabel, Part, Role, Width};
use crate::i18n::{Message, grouped};
use crate::icons::{IconName, icon};
use crate::theme::{Palette, Swatch};
use crate::tokens::radius;

/// How something is going: the closed set of the design system.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Status {
    Idle,
    Pending,
    Running,
    Success,
    Warning,
    Error,
    Cancelled,
    /// A value nobody knows: shown as a failure, with the value.
    Unknown(String),
}

impl Status {
    /// The word it is called by unless the page has a better one.
    pub(crate) fn word(&self, draw: &Draw<'_>) -> String {
        let word = match self {
            Self::Idle => Message::StatusIdle,
            Self::Pending => Message::StatusPending,
            Self::Running => Message::StatusRunning,
            Self::Success => Message::StatusSuccess,
            Self::Warning => Message::StatusWarning,
            Self::Error => Message::StatusError,
            Self::Cancelled => Message::StatusCancelled,
            Self::Unknown(value) => return draw.catalog.unknown_status(value),
        };
        draw.word(word).to_owned()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StatusLook {
    /// A dot and the word.
    #[default]
    Dot,
    /// On a grey ground with round ends.
    Pill,
    /// The dot alone; the word is read.
    Only,
}

/// How something is going: a dot and a word, never a colour alone.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct StatusMark {
    pub key: NodeKey,
    pub status: Status,
    pub label: Option<ChoiceLabel>,
    pub look: StatusLook,
    pub since: Option<i64>,
}

impl StatusMark {
    pub fn new(key: impl Into<NodeKey>, status: Status) -> StatusMark {
        StatusMark { key: key.into(), status, label: None, look: StatusLook::default(), since: None }
    }

    with! {
        /// Other words than those of the status.
        fn label(words: impl Into<OptionalLabel>) => label = words.into().0;
        /// On a grey ground with round ends.
        fn pill() => look = StatusLook::Pill;
        /// The dot alone; the word is read.
        fn only() => look = StatusLook::Only;
        /// Since when it is at that, in milliseconds since the epoch: it says how long, behind the word.
        fn since(began: Option<i64>) => since = began;
    }
}

/// The ring around the dot of something that runs, once a period.
const PING: &[Beat] = &[Beat::new(0.0).scale(0.6).opacity(0.5), Beat::new(1.6).scale(1.5).opacity(0.0)];

/// The dot of `status`.
pub(crate) fn status_dot(draw: &Draw<'_>, status: &Status) -> El {
    let palette = draw.palette();
    let dot = el().size(8.0, 8.0).radius(4.0).a11y_hidden();
    let hollow = |ink: Swatch| el().size(8.0, 8.0).radius(4.0).a11y_hidden().border(1.5, ink.color());
    match status {
        Status::Idle => hollow(palette.text_muted),
        Status::Pending => hollow(palette.warning.foreground),
        Status::Running => {
            let ring = el().absolute(-3.0, -3.0).size(14.0, 14.0).radius(7.0);
            let ring = ring.border(1.5, palette.info.foreground.color());
            let ring = ring.looping(LoopSpec::sequence(Sequence::new(PING).repeating()));
            dot.fill(palette.info.foreground.color()).child(ring)
        }
        Status::Success => dot.fill(palette.success.foreground.color()),
        Status::Warning => dot.fill(palette.warning.foreground.color()),
        Status::Error | Status::Unknown(_) => dot.fill(palette.danger.foreground.color()),
        Status::Cancelled => {
            let stroke = el().absolute(1.0, 3.25).size(6.0, 1.5).fill(palette.text_disabled.color());
            hollow(palette.text_disabled).child(stroke.rotate(-FRAC_PI_4))
        }
    }
}

/// A status as it is drawn, saying `words`.
pub(crate) fn drawn_status(draw: &Draw<'_>, status: &Status, words: String, look: StatusLook) -> El {
    let palette = draw.palette();
    let mark = row().role(Role::Text.aria()).label(words.clone()).items_center().child(status_dot(draw, status));
    if look == StatusLook::Only {
        return mark;
    }
    let mark = mark.gap(6.0).max_w_full();
    let mark = mark.child(draw.line(words, TextSize::Small, Weight::Regular, palette.text_secondary));
    if look == StatusLook::Dot {
        return mark;
    }
    let mark = mark.pl(7.0).pr(8.0).py(draw.inset(22.0, TextSize::Small));
    mark.radius(radius::FULL).fill(palette.muted_background.color())
}

impl Part for StatusMark {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Text
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(self.label.as_ref()));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let words = self.label.as_ref().map_or_else(|| self.status.word(draw), |label| draw.say(label));
        let clock = self.since.map(|since| {
            let (key, catalog, ink) = (format!("{}:clock", self.key), *draw.catalog, draw.palette().text_secondary);
            let says = move |millis| catalog.duration(millis);
            draw.clock(key, since, says, TextSize::Small, Weight::Regular, ink)
        });
        drawn_status(draw, &self.status, words, self.look).key(&*self.key).children(clock)
    }
}

/// What a chat is at, behind its name in the title bar: that an answer is made, or that the user is waited for.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ChatStatus {
    pub key: NodeKey,
    pub words: ChoiceLabel,
    pub is_waiting: bool,
    pub since: Option<i64>,
}

impl ChatStatus {
    pub fn new(key: impl Into<NodeKey>, words: impl Into<ChoiceLabel>) -> ChatStatus {
        ChatStatus { key: key.into(), words: words.into(), is_waiting: false, since: None }
    }

    with! {
        /// It goes on when the user has done something: in the colour of a warning, and it does not move.
        fn waiting() => is_waiting = true;
        /// Since when it is at that, in milliseconds since the epoch: it says how long.
        fn since(began: Option<i64>) => since = began;
    }
}

impl Part for ChatStatus {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Status
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.words)));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let (ink, ground) = if self.is_waiting {
            (palette.warning.foreground, palette.warning.surface)
        } else {
            (palette.accent, palette.accent_subtle)
        };
        let dot = if self.is_waiting {
            el().size(6.0, 6.0).shrink_by(0.0).radius(radius::FULL).fill(ink.color()).a11y_hidden()
        } else {
            pulse(palette, 6.0)
        };
        let words = draw.say(&self.words);
        let clock = self.since.map(|since| {
            let (key, catalog) = (format!("{}:clock", self.key), *draw.catalog);
            let says = move |millis| catalog.duration(millis);
            draw.clock(key, since, says, TextSize::Caption, Weight::Medium, palette.text_muted)
        });
        let status = row().key(&*self.key).role(Role::Status.aria()).label(words.clone()).items_center().gap(6.0);
        let status = status.shrink_by(0.0).px(9.0).py(draw.inset(24.0, TextSize::Caption)).radius(radius::FULL);
        let words = draw.line(words, TextSize::Caption, Weight::Medium, ink).shrink_by(0.0);
        status.fill(ground.color()).child(dot).child(words).children(clock)
    }
}

/// Something is going on: a turning icon and what it is.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Loader {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub is_only: bool,
}

impl Loader {
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>) -> Loader {
        Loader { key: key.into(), label: label.into(), is_only: false }
    }

    with! {
        /// The icon alone; the words are read.
        fn only() => is_only = true;
    }
}

impl Part for Loader {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Status
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let ink = draw.palette().text_muted;
        let words = draw.say(&self.label);
        let loader = row()
            .key(&*self.key)
            .role(Role::Status.aria())
            .label(words.clone())
            .busy(true)
            .items_center()
            .gap(6.0)
            .max_w_full()
            .child(draw.loader(14.0, ink));
        if self.is_only { loader } else { loader.child(draw.label(words, TextSize::Small, Weight::Regular, ink)) }
    }
}

/// Where the content of a page will be, while it is loaded: grey lines. The first moment (0.3 s) shows
/// nothing, so that a short wait does not flicker.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Skeleton {
    pub key: NodeKey,
    pub lines: usize,
    pub height: u16,
    pub width: Option<u16>,
    pub is_quiet: bool,
}

impl Skeleton {
    pub fn new(key: impl Into<NodeKey>) -> Skeleton {
        Skeleton { key: key.into(), lines: 3, height: 12, width: None, is_quiet: true }
    }

    with! {
        /// How many lines there are: three unless given. The last of several is shorter.
        fn lines(count: usize) => lines = count;
        /// How high each is: 12 points unless given.
        fn height(points: u16) => height = points;
        /// As wide as this instead of the whole line.
        fn width(points: u16) => width = Some(points);
        /// Shown at once.
        fn at_once() => is_quiet = false;
    }
}

/// Nothing for the first moment, then what is loaded.
const QUIET: &[Beat] = &[Beat::new(0.0).opacity(0.0), Beat::new(0.01).opacity(1.0)];

impl Part for Skeleton {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let (rest, light) = (draw.palette().muted_background.color(), draw.palette().inset_background.color());
        let bars = (0..self.lines).map(|line| {
            // Twice the pattern on a strip four bars wide, which slides by one pattern.
            let strip = el().absolute(0.0, 0.0).w_frac(4.0).h_full();
            let strip =
                strip.linear_gradient(FRAC_PI_2, [(0.0, rest), (0.25, light), (0.5, rest), (0.75, light), (1.0, rest)]);
            let strip = strip.looping(LoopSpec::slide(1.4, [-0.75, 0.0], [-0.25, 0.0]));
            let bar = el().h(f32::from(self.height)).clip_rounded(radius::XS).fill(rest).child(strip);
            match self.width {
                _ if self.lines > 1 && line + 1 == self.lines => bar.w_frac(0.6),
                Some(width) => bar.w(f32::from(width)).max_w_full(),
                None => bar.w_full(),
            }
        });
        let lines = col()
            .key(&*self.key)
            .role(Role::Group.aria())
            .label(draw.word(Message::CommonLoading))
            .busy(true)
            .w_full()
            .gap(8.0)
            .children(bars);
        if self.is_quiet { lines.looping(LoopSpec::sequence(Sequence::new(QUIET).delay(0.3))) } else { lines }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MeterLook {
    /// The name, the numbers and a bar.
    #[default]
    Bar,
    /// The bar alone, where the numbers are beside it already; the name and the share are read.
    Track,
    /// Such a bar of 108 by 4 points: in a panel, under its numbers.
    Slim,
    /// A small ring, where there is little room.
    Ring,
}

/// How much of something is used. From 80 percent on it is in the colour of a warning, from 95 in that of
/// a failure.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Meter {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub used: u64,
    pub total: u64,
    pub look: MeterLook,
    pub value: Option<ChoiceLabel>,
    pub note: Option<ChoiceLabel>,
    pub foot: [Option<ChoiceLabel>; 2],
    pub warns_at: u8,
    pub fails_at: u8,
    pub is_plain: bool,
}

impl Meter {
    /// `used` of `total`, in any unit.
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, used: u64, total: u64) -> Meter {
        Meter {
            key: key.into(),
            label: label.into(),
            used,
            total,
            look: MeterLook::default(),
            value: None,
            note: None,
            foot: [None, None],
            warns_at: 80,
            fails_at: 95,
            is_plain: false,
        }
    }

    with! {
        /// The bar alone, where the numbers are beside it already.
        fn track() => look = MeterLook::Track;
        /// Such a bar of 108 by 4 points: in a panel, under its numbers.
        fn slim() => look = MeterLook::Slim;
        /// A small ring, where there is little room.
        fn ring() => look = MeterLook::Ring;
        /// What the end of the first line says instead of the two numbers: `86 MB`, `16%`.
        fn value(words: impl Into<OptionalLabel>) => value = words.into().0;
        /// The quiet words after the value: `/ 212 MB`, `· 16:40 重置`.
        fn note(words: impl Into<OptionalLabel>) => note = words.into().0;
        /// The words under the bar, at its start and at its end.
        fn foot(start: impl Into<OptionalLabel>) => foot = [start.into().0, None];
        /// The percentage from which it is a warning.
        fn warns_at(percent: u8) => warns_at = percent;
        /// The percentage from which it is a failure.
        fn fails_at(percent: u8) => fails_at = percent;
        /// Being full is good here: a download. It never warns.
        fn plain() => is_plain = true;
    }

    /// The words under the end of the bar.
    #[must_use]
    pub fn foot_end(mut self, words: impl Into<OptionalLabel>) -> Meter {
        self.foot[1] = words.into().0;
        self
    }

    fn ratio(&self) -> f32 {
        if self.total == 0 { 0.0 } else { (self.used as f64 / self.total as f64).clamp(0.0, 1.0) as f32 }
    }

    /// The colour of the used part, `rest` while it is no warning.
    fn ink(&self, draw: &Draw<'_>, rest: Swatch) -> Swatch {
        let percent = self.ratio() * 100.0;
        if self.is_plain {
            rest
        } else if percent >= f32::from(self.fails_at) {
            draw.palette().danger.foreground
        } else if percent >= f32::from(self.warns_at) {
            draw.palette().warning.foreground
        } else {
            rest
        }
    }
}

/// A ring of `side` points and `stroke` width with `ratio` of it in `ink`, from the top on.
fn drawn_ring(side: f32, stroke: f32, ratio: f32, ground: Swatch, ink: Swatch) -> El {
    let circle = |ink: Swatch| el().absolute(0.0, 0.0).size(side, side).radius(side / 2.0).border(stroke, ink.color());
    let whole = el().size(side, side).child(circle(ground));
    if ratio <= 0.0 {
        return whole;
    }
    if ratio >= 1.0 {
        return whole.child(circle(ink));
    }
    // The dashes of the outline start at the top; one of them is as long as the used part, and its ends
    // are round.
    let reach = (side - stroke) / 2.0;
    let length = TAU * reach;
    let end = |turn: f32| {
        let (sin, cos) = (turn * TAU).sin_cos();
        let (x, y) = (side / 2.0 + reach * sin, side / 2.0 - reach * cos);
        el().absolute(x - stroke / 2.0, y - stroke / 2.0).size(stroke, stroke).radius(stroke / 2.0).fill(ink.color())
    };
    let arc = circle(ink).border_dash(length * ratio, length * (1.0 - ratio));
    whole.child(arc).child(end(0.0)).child(end(ratio))
}

/// The small ring of what is in use, `percent` of all of it.
pub(super) fn drawn_share(draw: &Draw<'_>, percent: u8) -> El {
    let palette = draw.palette();
    let ratio = f32::from(percent.min(100)) / 100.0;
    drawn_ring(18.0, 18.0 / 8.0, ratio, palette.inset_background, palette.text_secondary)
}

impl Part for Meter {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Meter
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        let more = [&self.value, &self.note, &self.foot[0], &self.foot[1]];
        more.into_iter().for_each(|words| tell(Fact::Words(words.as_ref())));
    }

    fn width(&self) -> Width {
        if matches!(self.look, MeterLook::Ring | MeterLook::Slim) { Width::Own } else { Width::Full }
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let percent = format!("{:.0}%", self.ratio() * 100.0);
        let value = self.value.as_ref().map(|words| draw.say(words));
        let note = self.note.as_ref().map(|words| draw.say(words));
        let (value, note) = match (value, note) {
            (None, None) => (grouped(self.used), format!("/ {}", grouped(self.total))),
            (value, note) => (value.unwrap_or_else(|| percent.clone()), note.unwrap_or_default()),
        };
        // Beside a track the numbers stand already.
        let is_beside = matches!(self.look, MeterLook::Track | MeterLook::Slim);
        let read = if is_beside { percent } else { format!("{value} {note}({percent})") };
        let meter = |el: El| {
            el.key(&*self.key)
                .role(Role::Meter.aria())
                .label(draw.say(&self.label))
                .range_value(self.used as f64, 0.0, self.total as f64)
                .a11y_value(read)
        };
        if self.look == MeterLook::Ring {
            let ink = self.ink(draw, palette.text_secondary);
            return meter(drawn_ring(18.0, 18.0 / 8.0, self.ratio(), palette.inset_background, ink));
        }
        let ink = self.ink(draw, palette.primary);
        let is_slim = self.look == MeterLook::Slim;
        let height = if is_slim { 4.0 } else { 6.0 };
        let used = el().absolute(0.0, 0.0).h_full().w_frac(self.ratio()).radius(height / 2.0).fill(ink.color());
        let bar = el().w_full().h(height).clip_rounded(height / 2.0).fill(palette.inset_background.color()).child(used);
        let lines = col().gap(6.0);
        let mut lines = if is_slim { lines.w(108.0) } else { lines.w_full() };
        if self.look == MeterLook::Bar {
            let said = |words, size, weight, ink| draw.words(words, size, weight, ink).a11y_hidden();
            let name = said(draw.say(&self.label), TextSize::Label, Weight::Medium, palette.text_primary);
            let value = said(value, TextSize::Label, Weight::Medium, palette.text_primary);
            let value = row().shrink().items_baseline().gap(4.0).child(value.font_features([(*b"tnum", 1)]));
            let note = (!note.is_empty()).then(|| {
                let note = said(note, TextSize::Caption, Weight::Regular, palette.text_muted);
                note.font_features([(*b"tnum", 1)])
            });
            let head = row().w_full().items_baseline().justify_between().gap(8.0);
            lines = lines.child(head.child(name).child(value.children(note)));
        }
        lines = lines.child(bar);
        if self.foot.iter().any(Option::is_some) {
            let words = |words: &Option<ChoiceLabel>| {
                let words = words.as_ref().map(|words| draw.say(words)).unwrap_or_default();
                draw.words(words, TextSize::Caption, Weight::Regular, palette.text_muted).a11y_hidden()
            };
            let foot = row().w_full().justify_between().gap(8.0);
            lines = lines.child(foot.child(words(&self.foot[0])).child(words(&self.foot[1])));
        }
        meter(lines)
    }
}

/// The colour of the series at `index` of a chart.
pub(crate) fn series(palette: &Palette, index: usize) -> Swatch {
    let colors = palette.chart();
    colors[index % colors.len()]
}

/// One part of a [`StackedMeter`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeterPart {
    pub label: ChoiceLabel,
    pub value: u64,
    /// How much that is, in words: `1.2 GB`.
    pub shown: ChoiceLabel,
}

/// What something is used for: one bar of parts in the colours of a chart, and what each is and how much.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct StackedMeter {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub total: u64,
    pub parts: Vec<MeterPart>,
    pub rest: Option<(ChoiceLabel, ChoiceLabel)>,
    pub is_in_columns: bool,
}

impl StackedMeter {
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, total: u64) -> StackedMeter {
        let (key, label) = (key.into(), label.into());
        StackedMeter { key, label, total, parts: Vec::new(), rest: None, is_in_columns: false }
    }

    with! {
        /// The legend in equal columns beside each other, as many as have room, instead of a line for each part.
        fn in_columns() => is_in_columns = true;
    }

    /// The next part, `value` of the total, `shown` as words: `1.2 GB`.
    #[must_use]
    pub fn part(mut self, label: impl Into<ChoiceLabel>, value: u64, shown: impl Into<ChoiceLabel>) -> StackedMeter {
        self.parts.push(MeterPart { label: label.into(), value, shown: shown.into() });
        self
    }

    /// What is left, named and `shown` after the parts.
    #[must_use]
    pub fn rest(mut self, label: impl Into<ChoiceLabel>, shown: impl Into<ChoiceLabel>) -> StackedMeter {
        self.rest = Some((label.into(), shown.into()));
        self
    }
}

impl Part for StackedMeter {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Meter
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        for part in &self.parts {
            tell(Fact::Words(Some(&part.label)));
            tell(Fact::Words(Some(&part.shown)));
        }
        if let Some((label, shown)) = &self.rest {
            tell(Fact::Words(Some(label)));
            tell(Fact::Words(Some(shown)));
        }
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let share = |value: u64| {
            if self.total == 0 { 0.0 } else { (value as f64 / self.total as f64).clamp(0.0, 1.0) as f32 }
        };
        let used = self.parts.iter().fold(0_u64, |used, part| used.saturating_add(part.value));
        let read: Vec<String> =
            self.parts.iter().map(|part| format!("{} {}", draw.say(&part.label), draw.say(&part.shown))).collect();
        let parts = self
            .parts
            .iter()
            .enumerate()
            .map(|(at, part)| el().h_full().w_frac(share(part.value)).shrink().fill(series(palette, at).color()));
        let bar = row().w_full().h(8.0).gap(2.0).clip_rounded(3.0).fill(palette.inset_background.color());
        // Each column has room for the longest words, with what stands before and between them: how much it is has to
        // be read whole.
        let shown = self.parts.iter().map(|part| (&part.label, &part.shown));
        let shown = shown.chain(self.rest.iter().map(|(label, shown)| (label, shown)));
        let widest = shown.map(|(label, shown)| ems(&draw.say(label)) + ems(&draw.say(shown))).fold(0.0, f32::max);
        let column = widest * draw.theme.typography.caption + 20.0;
        let line = |ink: Swatch, label: String, shown: String| {
            let swatch = el().size(8.0, 8.0).radius(2.0).fill(ink.color());
            let name = draw.line(label, TextSize::Caption, Weight::Regular, palette.text_secondary);
            let shown = draw.line(shown, TextSize::Caption, Weight::Medium, palette.text_primary);
            let name = row().items_center().gap(6.0).shrink().child(swatch).child(name);
            let line = row().items_center().gap(6.0).child(name).child(shown.font_features([(*b"tnum", 1)]));
            if self.is_in_columns {
                line.grow(1.0).shrink().flex_basis(column)
            } else {
                line.w_full().justify_between()
            }
        };
        let named = self
            .parts
            .iter()
            .enumerate()
            .map(|(at, part)| line(series(palette, at), draw.say(&part.label), draw.say(&part.shown)));
        let rest =
            self.rest.iter().map(|(label, shown)| line(palette.inset_background, draw.say(label), draw.say(shown)));
        let legend = if self.is_in_columns { row().flex_wrap().gaps(6.0, 12.0) } else { col().gap(6.0) };
        let legend = legend.w_full().mt(10.0).a11y_hidden().children(named).children(rest);
        col()
            .key(&*self.key)
            .role(Role::Meter.aria())
            .label(draw.say(&self.label))
            .range_value(used as f64, 0.0, self.total as f64)
            .a11y_value(read.join(","))
            .w_full()
            .gap(6.0)
            .child(bar.children(parts))
            .child(legend)
    }
}

/// How far a file is on its way, beside its name.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct UploadRing {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    /// 0 to 100.
    pub percent: u8,
}

impl UploadRing {
    /// `label` is what is going on, for a reader.
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, percent: u8) -> UploadRing {
        UploadRing { key: key.into(), label: label.into(), percent }
    }
}

impl Part for UploadRing {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Progressbar
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let percent = f32::from(self.percent.min(100));
        // A stroke of 2 around a radius of 5.5 in a box of 14.
        let ring = drawn_ring(13.0, 2.0, percent / 100.0, palette.border, palette.text_secondary);
        row()
            .key(&*self.key)
            .role(Role::Progressbar.aria())
            .label(draw.say(&self.label))
            .range_value(f64::from(percent), 0.0, 100.0)
            .size(14.0, 14.0)
            .items_center()
            .justify_center()
            .child(ring)
    }
}

/// A number of a page: what it is, how much, and how it changed.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Figure {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub value: ChoiceLabel,
    /// Whether it went up, and by how much.
    pub change: Option<(bool, ChoiceLabel)>,
}

impl Figure {
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, value: impl Into<ChoiceLabel>) -> Figure {
        Figure { key: key.into(), label: label.into(), value: value.into(), change: None }
    }

    /// It went up by this much.
    #[must_use]
    pub fn up(mut self, by: impl Into<ChoiceLabel>) -> Figure {
        self.change = Some((true, by.into()));
        self
    }

    /// It went down by this much.
    #[must_use]
    pub fn down(mut self, by: impl Into<ChoiceLabel>) -> Figure {
        self.change = Some((false, by.into()));
        self
    }
}

impl Part for Figure {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        tell(Fact::Words(Some(&self.value)));
        tell(Fact::Words(self.change.as_ref().map(|(_, by)| by)));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let number = draw.style(TextSize::Heading, Weight::Strong);
        let number = number.lh(number.size * 1.2).tracking(number.size * -0.01).features("'tnum' 1");
        let change = self.change.as_ref().map(|(is_up, by)| {
            let (name, tone) = if *is_up {
                (IconName::ArrowUpRight, palette.success)
            } else {
                (IconName::ArrowDownRight, palette.danger)
            };
            let by = draw.words(draw.say(by), TextSize::Caption, Weight::Regular, tone.on_surface);
            row().items_center().gap(2.0).child(icon(name, 12.0, tone.on_surface)).child(by)
        });
        col()
            .key(&*self.key)
            .role(Role::Group.aria())
            .label(draw.say(&self.label))
            .max_w_full()
            .gap(2.0)
            .child(
                draw.words(draw.say(&self.label), TextSize::Caption, Weight::Regular, palette.text_muted).a11y_hidden(),
            )
            .child(rune::text(draw.say(&self.value)).font(number).color(palette.text_primary.color()).shrink().wrap())
            .children(change)
    }
}
