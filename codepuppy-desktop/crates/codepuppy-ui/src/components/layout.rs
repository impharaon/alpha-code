//! The ground a page is laid out on: words, pictures, rows and columns, lines and gaps.

use rune::{El, ScrollSpec, col, el, row};

use super::draw::{Draw, Mark, first_letter, outlined};
use super::{ChoiceLabel, Fact, Node, NodeKey, OptionalLabel, Part, Role};

use crate::theme::{Palette, Swatch, Tone, Typography};
use crate::tokens::{leading, radius, tracking};

/// The sizes of text of the design system. They grow with the size the user chose; the points are those
/// at the usual one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextSize {
    /// 11: key caps, counters.
    Micro,
    /// 12: what is said about a thing, heads of tables.
    Caption,
    /// 12.5: labels of fields, second rank.
    Small,
    /// 13: names, controls, most text of a page.
    #[default]
    Label,
    /// 14: the text of a chat, the title of an empty place.
    Body,
    /// 16: titles of dialogs.
    Title,
    /// 20: the name at the head of a detail page.
    Heading,
    /// 24: titles of pages.
    Display,
    /// 30: the question of the first page.
    Hero,
}

impl TextSize {
    /// The points at the usual size of text.
    pub(crate) const fn design(self) -> f32 {
        match self {
            Self::Micro => 11.0,
            Self::Caption => 12.0,
            Self::Small => 12.5,
            Self::Label => 13.0,
            Self::Body => 14.0,
            Self::Title => 16.0,
            Self::Heading => 20.0,
            Self::Display => 24.0,
            Self::Hero => 30.0,
        }
    }

    /// Titles, whose letters stand closer and whose lines are lower.
    pub(crate) const fn is_large(self) -> bool {
        matches!(self, Self::Heading | Self::Display | Self::Hero)
    }

    pub(crate) const fn points(self, scale: &Typography) -> f32 {
        match self {
            Self::Micro => scale.micro,
            Self::Caption => scale.caption,
            Self::Small => scale.small,
            Self::Label => scale.label,
            Self::Body => scale.body,
            Self::Title => scale.title,
            Self::Heading => scale.heading,
            Self::Display => scale.display,
            Self::Hero => scale.hero,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Weight {
    #[default]
    Regular,
    Medium,
    Strong,
}

/// The colour of words and line icons.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Ink {
    #[default]
    Primary,
    Secondary,
    Muted,
    Disabled,
    /// The words of a tone: a failure, a success.
    Tone(Tone),
}

impl Ink {
    pub(crate) const fn swatch(self, palette: &Palette) -> Swatch {
        match self {
            Self::Primary => palette.text_primary,
            Self::Secondary => palette.text_secondary,
            Self::Muted => palette.text_muted,
            Self::Disabled => palette.text_disabled,
            Self::Tone(tone) => palette.tone(tone).on_surface,
        }
    }
}

/// Words of the page: a paragraph, a value, a heading.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Text {
    pub key: NodeKey,
    pub words: ChoiceLabel,
    pub size: TextSize,
    pub weight: Weight,
    pub ink: Ink,
    pub is_code: bool,
    pub is_one_line: bool,
    pub is_tabular: bool,
    pub heading: Option<u8>,
}

impl Text {
    pub fn new(key: impl Into<NodeKey>, words: impl Into<ChoiceLabel>) -> Text {
        Text {
            key: key.into(),
            words: words.into(),
            size: TextSize::default(),
            weight: Weight::default(),
            ink: Ink::default(),
            is_code: false,
            is_one_line: false,
            is_tabular: false,
            heading: None,
        }
    }

    with! {
        fn size(size: TextSize) => size = size;
        fn medium() => weight = Weight::Medium;
        fn strong() => weight = Weight::Strong;
        fn ink(ink: Ink) => ink = ink;
        /// Of the second rank.
        fn secondary() => ink = Ink::Secondary;
        /// What is said about something.
        fn muted() => ink = Ink::Muted;
        /// In the font of code.
        fn code() => is_code = true;
        /// On one line that ends in "…" where the room does; the whole of it is the tooltip then.
        fn one_line() => is_one_line = true;
        /// Each digit as wide as the others, so that numbers and times stand under one another.
        fn digits() => is_tabular = true;
        /// Read as a heading of this level, 1 for the page.
        fn heading(level: u8) => heading = Some(level);
    }
}

impl Part for Text {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        if self.heading.is_some() { Role::Heading } else { Role::Text }
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.words)));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let shown = draw.say(&self.words);
        let mut style = draw.style(self.size, self.weight);
        if self.is_code {
            style = draw.theme.typography.as_code(style);
        }
        let large = self.size.is_large();
        if large {
            style = style.tracking(style.size * tracking::TIGHT);
        }
        let line = if large { leading::TIGHT } else { leading::NORMAL };
        let words = rune::text(shown.clone())
            .key(&*self.key)
            .font(style.lh(style.size * line))
            .color(self.ink.swatch(draw.palette()).color())
            .shrink();
        let words = if self.is_tabular {
            // Only the digits: the marks between them stay as they are.
            let digits = shown.match_indices(|letter: char| letter.is_ascii_digit()).map(|(at, _)| at);
            digits.fold(words, |words, at| words.span_feature(at..at + 1, *b"tnum", 1))
        } else {
            words
        };
        let words = if self.is_one_line { words.truncate().help_when_truncated(shown) } else { words.wrap() };
        match self.heading {
            Some(level) => words.role(Role::Heading.aria()).level(u32::from(level.max(1))),
            None => words,
        }
    }
}

/// How large the frame around a [`Glyph`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LogoSize {
    /// 28 points.
    Small,
    /// 36 points.
    Medium,
    /// 48 points.
    Large,
}

/// A line icon, or the mark of a product, a vendor or an extension, alone or in the frame lists give it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Glyph {
    pub key: NodeKey,
    pub mark: Mark,
    pub size: u16,
    pub ink: Ink,
    pub frame: Option<LogoSize>,
    pub is_quiet: bool,
    pub label: Option<ChoiceLabel>,
}

impl Glyph {
    pub fn new(key: impl Into<NodeKey>, mark: impl Into<Mark>) -> Glyph {
        let (key, mark, label) = (key.into(), mark.into(), None);
        Glyph { key, mark, size: 16, ink: Ink::Secondary, frame: None, is_quiet: false, label }
    }

    with! {
        /// 12, 14, 16, 18, 20 or 24 points.
        fn size(points: u16) => size = points;
        fn ink(ink: Ink) => ink = ink;
        /// In a rounded frame.
        fn framed(size: LogoSize) => frame = Some(size);
        /// The frame is a grey ground without a line, a little smaller, and a letter in it is small: as the
        /// customize centre has it.
        fn quiet() => is_quiet = true;
        /// What it says where no words do; it is read.
        fn label(words: impl Into<OptionalLabel>) => label = words.into().0;
    }
}

impl Part for Glyph {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Img
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(self.label.as_ref()));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let size = f32::from(self.size);
        let mark = match self.frame {
            None => draw.mark(&self.mark, size, self.ink.swatch(palette)),
            Some(frame) => framed(draw, &self.mark, frame, self.is_quiet),
        };
        match &self.label {
            None => mark.key(&*self.key),
            Some(label) => {
                row().key(&*self.key).role(Role::Img.aria()).label(draw.say(label)).child(mark.a11y_hidden())
            }
        }
    }
}

/// `mark` in the rounded frame lists of products give it.
pub(crate) fn framed(draw: &Draw<'_>, mark: &Mark, frame: LogoSize, is_quiet: bool) -> El {
    let palette = draw.palette();
    let (side, corner, inner) = match (frame, is_quiet) {
        // A line icon on the grey ground is one size smaller than the mark of a product.
        (LogoSize::Small, false) => (28.0, radius::SM, 16.0),
        (LogoSize::Small, true) => (28.0, radius::SM, 14.0),
        (LogoSize::Medium, false) => (36.0, radius::MD, 20.0),
        (LogoSize::Medium, true) => (34.0, radius::MD, 18.0),
        (LogoSize::Large, false) => (48.0, radius::LG, 24.0),
        (LogoSize::Large, true) => (44.0, radius::LG, 20.0),
    };
    let ink = if is_quiet { palette.text_secondary } else { palette.text_primary };
    let ground = row().size(side, side).items_center().justify_center().radius(corner).a11y_hidden();
    let ground = if is_quiet {
        ground.fill(palette.muted_background.color())
    } else {
        outlined(ground.fill(palette.panel_background.color()), palette.border)
    };
    // A picture fills its frame.
    match mark {
        Mark::Letters(name) if is_quiet => {
            let size = if frame == LogoSize::Large { TextSize::Title } else { TextSize::Label };
            ground.child(draw.label(first_letter(name), size, Weight::Medium, ink))
        }
        Mark::Picture(_) | Mark::Letters(_) => draw.mark(mark, side, ink).radius(corner),
        _ => ground.child(draw.mark(mark, inner, ink)),
    }
}

/// Where children lie across the direction of a [`Stack`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Align {
    Start,
    Center,
    End,
    Stretch,
    Baseline,
}

/// Where children lie along the direction of a [`Stack`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Justify {
    #[default]
    Start,
    Center,
    End,
    /// The first at the start, the last at the end.
    Between,
}

/// Children side by side or one under another.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Stack {
    pub key: NodeKey,
    pub is_row: bool,
    pub gap: u16,
    pub padding: [u16; 4],
    pub align: Align,
    pub justify: Justify,
    pub is_wrapping: bool,
    pub is_growing: bool,
    pub width: Option<u16>,
    pub max_width: Option<u16>,
    pub scrolls_at: Option<u16>,
    pub is_dashed: bool,
    pub children: Vec<Node>,
}

impl Stack {
    fn new(key: impl Into<NodeKey>, is_row: bool, align: Align) -> Stack {
        Stack {
            key: key.into(),
            is_row,
            gap: 8,
            padding: [0; 4],
            align,
            justify: Justify::Start,
            is_wrapping: is_row,
            is_growing: false,
            width: None,
            max_width: None,
            scrolls_at: None,
            is_dashed: false,
            children: Vec::new(),
        }
    }

    /// Side by side, centred on one line. What does not fit goes on the next.
    pub fn row(key: impl Into<NodeKey>) -> Stack {
        Stack::new(key, true, Align::Center)
    }

    /// One under another, each as wide as the column.
    pub fn column(key: impl Into<NodeKey>) -> Stack {
        Stack::new(key, false, Align::Stretch)
    }

    with! {
        /// Points between two children: 8 unless given.
        fn gap(points: u16) => gap = points;
        /// Points around the children: top, right, bottom, left.
        fn padding(sides: [u16; 4]) => padding = sides;
        fn align(align: Align) => align = align;
        fn justify(justify: Justify) => justify = justify;
        /// A row stays on one line; what is too wide shrinks.
        fn one_line() => is_wrapping = false;
        /// With a dashed line around it, for a place that is still empty.
        fn dashed() => is_dashed = true;
        /// Takes the room its neighbours leave.
        fn grow() => is_growing = true;
        /// As wide as this whatever is in it, where there is room.
        fn width(points: u16) => width = Some(points);
        fn max_width(points: u16) => max_width = Some(points);
        /// Higher than this it scrolls.
        fn scrolls_at(points: u16) => scrolls_at = Some(points);
        fn children(children: Vec<Node>) => children = children;
    }

    #[must_use]
    pub fn child(mut self, child: impl Into<Node>) -> Stack {
        self.children.push(child.into());
        self
    }
}

impl Part for Stack {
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

    fn draw(&self, draw: &Draw<'_>) -> El {
        let children = match (self.is_row, self.align) {
            (true, _) => draw.in_row(&self.children),
            (false, Align::Stretch) => draw.in_column(&self.children),
            (false, _) => draw.nodes(&self.children),
        };
        let mut stack = if self.is_row { row() } else { col() };
        stack = match self.align {
            Align::Start => stack.items_start(),
            Align::Center => stack.items_center(),
            Align::End => stack.items_end(),
            Align::Stretch => stack.items_stretch(),
            Align::Baseline => stack.items_baseline(),
        };
        stack = match self.justify {
            Justify::Start => stack.justify_start(),
            Justify::Center => stack.justify_center(),
            Justify::End => stack.justify_end(),
            Justify::Between => stack.justify_between(),
        };
        if self.is_row && self.is_wrapping {
            stack = stack.flex_wrap();
        }
        let [top, right, bottom, left] = self.padding.map(f32::from);
        stack = stack.gap(f32::from(self.gap)).pt(top).pr(right).pb(bottom).pl(left).children(children);
        if let Some(most) = self.scrolls_at {
            let whole = col().w_full().max_h(f32::from(most)).scroll(ScrollSpec::default());
            stack = whole.child(stack.w_full());
        } else if !self.is_growing {
            stack = if self.is_row { stack.max_w_full() } else { stack.w_full() };
        }
        if self.is_growing {
            stack = stack.grow(1.0).shrink();
        }
        if let Some(wide) = self.width {
            stack = stack.w(f32::from(wide));
        }
        if let Some(most) = self.max_width {
            stack = stack.max_w(f32::from(most));
        }
        if self.is_dashed {
            stack = outlined(stack.radius(radius::LG), draw.palette().border).border_dash(4.0, 3.0);
        }
        stack.key(&*self.key)
    }
}

/// A thin line between two parts of a page.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Divider {
    pub key: NodeKey,
    pub label: Option<ChoiceLabel>,
}

impl Divider {
    pub fn new(key: impl Into<NodeKey>) -> Divider {
        Divider { key: key.into(), label: None }
    }

    with! {
        /// A few small words in its middle: what begins under it.
        fn label(words: impl Into<OptionalLabel>) => label = words.into().0;
    }
}

impl Part for Divider {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Separator
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(self.label.as_ref()));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let line = || el().h(1.0).fill(palette.border_faint.color());
        let Some(label) = &self.label else {
            return line().key(&*self.key).role(Role::Separator.aria()).w_full();
        };
        let words = draw.say(label);
        let divider = row().key(&*self.key).role(Role::Separator.aria()).label(words.clone());
        let words = draw.words(words, TextSize::Micro, Weight::Regular, palette.text_disabled).a11y_hidden();
        divider.w_full().items_center().gap(12.0).children([line().grow(1.0), words, line().grow(1.0)])
    }
}

/// The empty room between two groups of a row.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Spacer {
    pub key: NodeKey,
}

impl Spacer {
    pub fn new(key: impl Into<NodeKey>) -> Spacer {
        Spacer { key: key.into() }
    }
}

impl Part for Spacer {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Presentation
    }

    fn draw(&self, _draw: &Draw<'_>) -> El {
        el().key(&*self.key).grow(1.0).a11y_hidden()
    }
}
