//! The blocks of a Markdown text as the released client draws them, in the measures of an answer or of a file.

use std::cell::{Cell, RefCell};
use std::ops::Range;

use rune::text::{RichLayoutOptions, advance, content_widths_styled};
use rune::{
    Align, El, InlineBox, LinkHandler, LinkPaint, Span, SpanBox, SpanStyle, TextDecoration, TextStyle, col, el, rich,
    row, text,
};
use rune_markdown::Alignment;

use super::chart::Chart;
use super::data::Data;
use super::formula::{Set, image};
use super::frame::Frame;
use super::measures::{Heading, Measures, Room};
use super::parse::{Block, Callout, Link, Look, Words};
use super::pictures::{Drawn, Pictures};
use super::reason::Reason;
use super::times::TIME_SIDE;
use super::{LETTERS, WIDEST, link_key};
use crate::components::code::{code_block, code_in_file};
use crate::components::draw::{Draw, empty_cell, outlined, ringed};
use crate::components::drawings::Drawing;
use crate::components::notice::tone_icon;
use crate::components::{InlineNotice, Part};
use crate::i18n::Message;
use crate::icons::{IconName, icon};
use crate::render::UiIntent;
use crate::theme::{Swatch, Tone};
use crate::tokens::{focus, radius};

/// How far before the words of an item its bullet begins, and how wide that is, in sizes of the text.
const BULLET: [f32; 2] = [16.0 / 14.0, 5.0 / 14.0];

/// The line of an answer, in sizes of its text.
pub(super) const LINE: f32 = 1.7;

pub(super) const BOLD: f32 = 700.0;

/// The bar at the left of a quote and of a note, and the height of a line of a note in sizes of its text.
const BAR: f32 = 2.0;
const NOTE_BAR: f32 = 3.0;
const NOTE_LINE: f32 = 1.6;
/// The least room under the title of a note.
const NOTE_TITLE: f32 = 2.0;

/// The room at the sides of code in a line.
const CODE_SIDE: f32 = 5.0;

/// The size of the words, the height of a line and the colour.
#[derive(Clone, Copy)]
struct Prose {
    em: f32,
    line: f32,
    ink: Swatch,
}

/// What the blocks of one text are drawn with.
pub(super) struct Page<'a> {
    pub draw: &'a Draw<'a>,
    /// The key of the text.
    pub key: &'a str,
    /// The name the text sends under, and what is added to the numbers it sends.
    pub list: &'static str,
    pub first: usize,
    /// The pictures, if they are shown.
    pub pictures: Option<Pictures<'a>>,
    /// Whether its times can be pressed.
    pub has_times: bool,
    measures: &'static Measures,
    /// How the words look; in a quote and a note they look different.
    prose: Cell<Prose>,
    /// Sends the number of a pressed link.
    press: LinkHandler,
    /// What copying puts before the next words: the mark of the item they begin.
    mark: RefCell<String>,
    /// The formulas, diagrams and pictures that were asked for since somebody took them.
    pub asked: RefCell<Vec<Drawing>>,
}

/// The number before the words of an item.
fn numbered(number: u64) -> String {
    format!("{number}.\u{a0}")
}

impl<'a> Page<'a> {
    pub fn new(
        draw: &'a Draw<'a>,
        (key, list, first): (&'a str, &'static str, usize),
        measures: &'static Measures,
        press: LinkHandler,
        (pictures, has_times): (Option<Pictures<'a>>, bool),
    ) -> Page<'a> {
        let palette = draw.palette();
        let em = (measures.size)(&draw.theme.typography);
        let ink = if measures.is_quiet { palette.text_secondary } else { palette.text_primary };
        let prose = Cell::new(Prose { em, line: em * measures.line, ink });
        let (mark, asked) = Default::default();
        Page { draw, key, list, first, pictures, has_times, measures, prose, press, mark, asked }
    }

    pub fn em(&self) -> f32 {
        self.prose.get().em
    }

    /// The colour of the words.
    pub fn ink(&self) -> Swatch {
        self.prose.get().ink
    }

    /// The height of a line of the text.
    pub fn line(&self) -> f32 {
        self.prose.get().line
    }

    fn heading(&self, level: u8) -> &'static Heading {
        let headings = &self.measures.headings;
        &headings[usize::from(level).clamp(1, headings.len()) - 1]
    }

    fn points(&self, room: Room) -> (f32, f32) {
        match room {
            Room::Points(above, under) => (above, under),
            Room::Ems(above, under) => (self.em() * above, self.em() * under),
            Room::Mixed(above, under) => (self.em() * above, under),
        }
    }

    /// The room `block` asks for above and under it. The first and the last block in a list or a quote ask
    /// for theirs outside of it. `depth` is the number of lists around.
    pub fn room(&self, block: &Block, depth: usize) -> (f32, f32) {
        let measures = self.measures;
        match block {
            Block::Line(_) | Block::Formula { .. } => (0.0, 0.0),
            Block::Paragraph(_) | Block::Parted(_) => self.points(measures.paragraph),
            Block::Heading(level, _) => self.points(self.heading(*level).room),
            Block::Quote(blocks) if !measures.has_bars => {
                self.room_with(self.points(measures.quote), blocks, blocks, depth)
            }
            Block::Quote(_) | Block::Note(..) => self.points(measures.quote),
            Block::List { items, .. } => {
                let own = self.points(measures.lists[depth.min(1)]);
                let edges = [items.first(), items.last()].map(|item| item.map_or(&[][..], Vec::as_slice));
                self.room_with(own, edges[0], edges[1], depth + 1)
            }
            Block::Code { .. } | Block::Callout { .. } => self.points(measures.code_block),
            Block::Table { .. } => self.points(measures.table),
            Block::Rule => self.points(measures.rule),
        }
    }

    /// The room of something that asks for `own` and begins with `first` and ends with `last`.
    fn room_with(&self, own: (f32, f32), first: &[Block], last: &[Block], depth: usize) -> (f32, f32) {
        let above = first.first().map_or(0.0, |block| self.room(block, depth).0);
        let under = last.last().map_or(0.0, |block| self.room(block, depth).1);
        (own.0.max(above), own.1.max(under))
    }

    /// `blocks` one under the other. Where two meet, the larger room of both is left.
    fn column(&self, key: &str, blocks: &[Block], depth: usize) -> El {
        let mut last: Option<f32> = None;
        let blocks = blocks.iter().enumerate().map(|(index, block)| {
            let (above, under) = self.room(block, depth);
            let gap = last.replace(under).map_or(0.0, |last| last.max(above));
            self.block(&format!("{key}.{index}"), block, depth).mt(gap)
        });
        col().w_full().children(blocks)
    }

    pub fn block(&self, key: &str, block: &Block, depth: usize) -> El {
        let palette = self.draw.palette();
        let scale = &self.draw.theme.typography;
        let prose = scale.regular(self.em()).lh(self.line()).features(LETTERS);
        match block {
            Block::Line(words) => self.words(Some(key), words, prose).copy_breaks(1, 1),
            Block::Paragraph(words) => self.words(Some(key), words, prose).copy_breaks(2, 2),
            Block::Parted(blocks) => self.column(key, blocks, depth),
            Block::Formula { source, tex } => self.formula_apart(key, source, tex, |reason| {
                let words = Words { text: source.replace('\n', " "), ..Words::default() };
                let place = 0..words.text.len();
                let broken = reason.map(|_| place).into_iter().collect();
                self.words_with(Some(key), &words, prose, &Set { broken, ..Set::default() }).copy_breaks(1, 1)
            }),
            Block::Heading(level, words) => self.headline(key, *level, words),
            Block::Quote(blocks) if self.measures.has_bars => {
                let prose = Prose { ink: palette.text_secondary, ..self.prose.get() };
                let quoted = self.apart(prose, || {
                    let (above, under) = self.room_with((0.0, 0.0), blocks, blocks, depth);
                    self.column(key, blocks, depth).pt(2.0 + above).pb(2.0 + under)
                });
                let bar = [0.0, 0.0, 0.0, BAR];
                quoted.pl(14.0).border_sides(bar, palette.border_strong.color()).role("blockquote")
            }
            Block::Quote(blocks) => self.column(key, blocks, depth).px(self.measures.indent).role("blockquote"),
            Block::Note(tone, blocks) => self.note(key, *tone, None, blocks, depth),
            Block::List { start, items } => self.list(key, *start, items, depth),
            Block::Code { language, code, .. } if self.measures.has_code_head => {
                code_in_file(self.draw, key, code, language)
            }
            Block::Code { language, code, .. } => code_block(self.draw, key, code, language, None),
            // One that is not all there yet.
            Block::Callout { source, .. } => code_block(self.draw, key, source, "", None),
            Block::Table { head, rows, sides } => self.table(key, head, rows, sides),
            Block::Rule => el().w_full().h(1.0).fill(palette.border_faint.color()).role("separator"),
        }
    }

    /// The table written as `source`, with a button that sends `open` and one that sends what `export` gives for
    /// its order. What is no table stays as it was written, and under it stands why.
    pub fn data(
        &self,
        key: &str,
        source: &str,
        open: Option<UiIntent>,
        export: impl Fn(Option<(usize, bool)>) -> Option<UiIntent>,
    ) -> El {
        match Data::read(source) {
            Ok(data) => data.table(key, open, export(self.draw.memory.sorted(key))).draw(self.draw),
            Err(reason) => self.broken(key, source, Message::AnswerTableBroken, &reason),
        }
    }

    /// The chart written as `source`, with a button that sends `open` and one that sends `save`.
    pub fn chart(&self, key: &str, source: &str, open: Option<UiIntent>, save: Option<UiIntent>) -> El {
        match Chart::read(source) {
            Ok(chart) => {
                let title = self.draw.say(&chart.name());
                let frame = Frame { key, icon: IconName::Chart, title, source, save, open };
                frame.drawn(self.draw, |width, zoom| chart.drawn(self.draw, key, width, zoom))
            }
            Err(reason) => self.broken(key, source, Message::AnswerChartBroken, &reason),
        }
    }

    /// The note the block `key` with this `source` is.
    pub fn callout(&self, key: &str, source: &str, note: &Result<Callout, Reason>) -> El {
        match note {
            Ok(Callout { tone, title, blocks }) => self.note(key, *tone, title.as_deref(), blocks, 0),
            Err(reason) => self.broken(key, source, Message::AnswerNoteBroken, reason),
        }
    }

    /// What cannot be drawn is there as it was written, and under it `what` that means, and why.
    pub(super) fn broken(&self, key: &str, source: &str, what: Message, reason: &Reason) -> El {
        let reason = InlineNotice::new(format!("{key}:why"), Tone::Warning, reason.said(self.draw.catalog));
        let reason = reason.title(what).draw(self.draw);
        col().w_full().gap(8.0).child(code_block(self.draw, key, source, "", None)).child(reason)
    }

    fn headline(&self, key: &str, level: u8, words: &Words) -> El {
        let palette = self.draw.palette();
        let scale = &self.draw.theme.typography;
        let heading = self.heading(level);
        let size = (heading.size)(scale, self.em());
        let style = TextStyle::new(size, heading.weight).family(scale.sans).lh(size * heading.line);
        let style = style.tracking(size * heading.tracking).features(LETTERS);
        let is_quiet = heading.is_quiet || self.measures.is_quiet;
        let ink = if is_quiet { palette.text_secondary } else { palette.text_primary };
        let words = self.apart(Prose { ink, ..self.prose.get() }, || self.words(Some(key), words, style));
        let words = words.copy_breaks(2, 2).role("heading").level(u32::from(level));
        match heading.underline {
            Some(room) => {
                let line = [0.0, 0.0, 1.0, 0.0];
                col().w_full().pb(room).border_sides(line, palette.border_faint.color()).child(words)
            }
            None => words,
        }
    }

    /// What `made` draws, with words that look like `prose`.
    fn apart(&self, prose: Prose, made: impl FnOnce() -> El) -> El {
        let around = self.prose.replace(prose);
        let drawn = made();
        self.prose.set(around);
        drawn
    }

    fn note(&self, key: &str, tone: Tone, title: Option<&str>, blocks: &[Block], depth: usize) -> El {
        let palette = self.draw.palette();
        let colours = palette.tone(tone);
        let scale = &self.draw.theme.typography;
        let em = (self.measures.note)(scale);
        let words = self.apart(Prose { em, line: em * NOTE_LINE, ink: palette.text_primary }, || {
            let under = match blocks.last() {
                Some(Block::Paragraph(_)) if self.measures.is_note_tight => 0.0,
                _ => self.room_with((0.0, 0.0), &[], blocks, depth).1,
            };
            let above = self.room_with((0.0, 0.0), blocks, &[], depth).0;
            let words = self.column(key, blocks, depth).pb(under);
            let Some(title) = title else { return words.pt(above) };
            let style = TextStyle { weight: BOLD, ..scale.regular(em) }.lh(self.line()).features(LETTERS);
            let title = text(title.to_owned()).font(style).color(palette.text_primary.color()).copy_breaks(1, 1);
            col().w_full().child(title).child(words.mt(above.max(NOTE_TITLE)))
        });
        let mark = icon(tone_icon(tone), 16.0, colours.foreground).mt(2.0);
        let frame = row().w_full().items_start().gap(10.0).px(14.0).py(10.0).radius(radius::MD);
        let frame = frame.clip_rounded(radius::MD).fill(colours.surface.color());
        let frame = frame.border_sides([0.0, 0.0, 0.0, NOTE_BAR], colours.foreground.color());
        frame.role("note").child(mark).child(words.grow(1.0).shrink())
    }

    // ── words ───────────────────────────────────────────────────────────────────────────

    /// The looks of `words` that change how wide they are, among letters of this `size`.
    pub(super) fn looks(&self, words: &Words, size: f32) -> (Vec<Span>, Vec<SpanStyle>) {
        let scale = &self.draw.theme.typography;
        let code = self.measures.code.map_or(scale.small, |share| size * share);
        let mut spans = Vec::new();
        let mut families = Vec::new();
        for (Range { start, end }, look) in &words.looks {
            let span = Span::new(*start, *end);
            match look {
                Look::Strong => spans.push(span.weight(BOLD)),
                Look::Slanted => spans.push(span.italic()),
                Look::Code => {
                    spans.push(span.size(code));
                    families.push(SpanStyle::new(*start, *end).family(scale.mono).feature(*b"liga", 0));
                }
                Look::Struck => {}
            }
        }
        spans.extend(self.times(words).iter().map(|time| self.time_span(time)));
        (spans, families)
    }

    /// `words` in `style`, with their links and pictures. A selection goes over them and the blocks around. A
    /// picture is no wider than what `key` was laid out as; without a key they are in a cell, which is as wide
    /// as they are.
    fn words(&self, key: Option<&str>, words: &Words, style: TextStyle) -> El {
        let set = self.formulas(words, self.room_of(key));
        self.words_with(key, words, style, &set)
    }

    /// How wide what `key` was laid out as is, as far as somebody knows.
    fn room_of(&self, key: Option<&str>) -> Option<f32> {
        let known = key.map(|key| self.draw.memory.width_of(key));
        known.map(|width| if width > 0.0 { width } else { WIDEST })
    }

    /// [`Self::words`] with their formulas as `set` has them.
    fn words_with(&self, key: Option<&str>, words: &Words, style: TextStyle, set: &Set) -> El {
        // One with a mistake is there as it was written, as code is.
        let marked = (!set.broken.is_empty()).then(|| {
            let broken = set.broken.iter().map(|place| (place.clone(), Look::Code));
            Words { looks: words.looks.iter().cloned().chain(broken).collect(), ..words.clone() }
        });
        let words = marked.as_ref().unwrap_or(words);
        let palette = self.draw.palette();
        let accent = palette.accent.color();
        let (mut spans, families) = self.looks(words, style.size);
        spans.extend(words.links.iter().map(|link| Span::new(link.place.start, link.place.end).color(accent)));
        let ground = SpanBox::new().bg(palette.muted_background.color()).pad(CODE_SIDE).vpad(1.0).radius(radius::XS);
        let of =
            |wanted: Look| words.looks.iter().filter(move |(_, look)| *look == wanted).map(|(place, _)| place.clone());

        let drawn = rich(&*words.text, spans).font(style).color(self.prose.get().ink.color());
        let drawn = drawn.wrap_anywhere().selectable(true).copy_prefix(self.mark.take()).span_styles(families);
        let times = self.times(words);
        let boxes = times.iter().map(|time| (time.place.clone(), self.time_box()));
        let drawn = drawn.span_boxes(of(Look::Code).map(|place| (place, ground)).chain(boxes));
        let mut drawn = drawn.strikes(of(Look::Struck).map(|place| (place.start, place.end, None)));
        if !(words.links.is_empty() && times.is_empty()) {
            let ring = LinkPaint::new().ring(palette.focus_ring.color(), focus::WIDTH);
            drawn = drawn.on_link_handler(self.press.clone());
            for time in times {
                drawn = drawn.link(self.time_link(time, ring));
            }
            for link in words.links.iter().filter(|link| !link.place.is_empty()) {
                let line = TextDecoration::underline(link.place.clone()).color(accent);
                let key = link_key(self.key, link.number);
                let link = rune::Link::new(link.place.clone(), key).href(&*link.address).focused(ring);
                drawn = drawn.text_decoration(line).link(link);
            }
        }
        let warning = palette.tone(Tone::Warning).foreground.color();
        for place in &set.broken {
            drawn = drawn.text_decoration(TextDecoration::underline(place.clone()).wavy().color(warning).offset(3.0));
        }
        for (place, formula) in &set.drawn {
            drawn = drawn.inline_image(place.clone(), image(formula, &words.text[place.clone()]));
        }
        if !words.images.is_empty() {
            drawn = self.with_images(key, words, style, drawn);
        }
        match key {
            Some(key) if !(words.images.is_empty() && words.formulas.is_empty()) => {
                self.draw.measured(key, drawn.w_full())
            }
            _ => drawn,
        }
    }

    /// `drawn`, the letters of `words`, with the pictures between them.
    fn with_images(&self, key: Option<&str>, words: &Words, style: TextStyle, mut drawn: El) -> El {
        let room = self.room_of(key);
        let mut last = None;
        for image in &words.images {
            let Some(Drawn { size: [width, height], align, el }) = self.picture(image, style, room) else { continue };
            let link = words.links.iter().find(|link| Some(link.number) == image.link);
            let el = match link {
                Some(Link { number, .. }) => {
                    el.on_press(self.draw.press(UiIntent::Choose { listbox: self.list, index: self.first + *number }))
                }
                None => el,
            };
            // Where a link has no words, its first picture stands for it.
            let link = link.filter(|link| link.place.is_empty() && last.replace(link.number) != Some(link.number));
            let el = match link {
                Some(Link { number, address, .. }) => {
                    let name = if image.words.is_empty() { address } else { &image.words };
                    let el = el.key(link_key(self.key, *number)).role("link").label(&**name).focusable(true);
                    ringed(el, self.draw.palette()).press_on_return()
                }
                None if image.words.is_empty() => el.a11y_hidden(),
                None => el.role("img").label(&*image.words),
            };
            drawn = drawn.inline(image.at, InlineBox::new(width, height).align(align), el);
        }
        drawn
    }

    // ── lists ───────────────────────────────────────────────────────────────────────────

    fn list(&self, key: &str, start: Option<u64>, items: &[Vec<Block>], depth: usize) -> El {
        let mut last: Option<f32> = None;
        let count = items.len();
        let number = |index: usize| start.map(|start| start.saturating_add(index as u64));
        // Of the numbers the last is the widest.
        let widest = number(count.saturating_sub(1)).map(|number| advance(&numbered(number), self.number_style()));
        let room = widest.unwrap_or(self.em() * BULLET[0]).ceil().max(self.measures.indent);
        let items = items.iter().enumerate().map(|(index, item)| {
            let (above, under) = self.room_with((0.0, 0.0), item, item, depth + 1);
            let gap = last.replace(under).map_or(0.0, |last| last.max(above).max(self.measures.item));
            let mark = number(index).map_or_else(|| String::from("- "), |number| format!("{number}. "));
            self.mark.replace("  ".repeat(depth) + &mark);
            let marker = match number(index) {
                Some(number) => self.number(number, room),
                None => self.bullet(depth, room),
            };
            let words = self.column(&format!("{key}.{index}"), item, depth + 1).grow(1.0).shrink();
            // The mark stands at the first line of what it is before, also where that is a picture or code.
            let line = row().w_full().min_h(self.line()).items_baseline().mt(gap).role("listitem");
            line.position_in_set(index + 1, count).child(marker).child(words)
        });
        col().w_full().role("list").children(items)
    }

    fn number_style(&self) -> TextStyle {
        self.draw.theme.typography.regular(self.em()).lh(self.line()).features(LETTERS)
    }

    /// The number of an item, at the right of the `room` before its words.
    fn number(&self, number: u64, room: f32) -> El {
        let ink = self.prose.get().ink.color();
        let words = text(numbered(number)).font(self.number_style()).color(ink).nowrap().role("list-marker");
        row().w(room).shrink_by(0.0).justify_end().child(words)
    }

    /// The bullet of an item in the `room` before its words: a disc, a ring in a list in a list, and a square
    /// further in.
    fn bullet(&self, depth: usize, room: f32) -> El {
        let em = self.em();
        let ink = self.prose.get().ink.color();
        let [before, size] = BULLET.map(|share| em * share);
        let above = em * 10.4 / 14.0 + (self.line() - em * LINE) / 2.0;
        let mark = el().absolute(room - before, above).size(size, size);
        let mark = match depth {
            0 => mark.radius(size / 2.0).fill(ink),
            1 => mark.radius(size / 2.0).border(1.0, ink),
            _ => mark.fill(ink),
        };
        // A space has the line of letters.
        let line = text(" ").font(self.number_style());
        row().w(room).h(self.line()).shrink_by(0.0).a11y_hidden().child(mark).child(line)
    }

    // ── tables ──────────────────────────────────────────────────────────────────────────

    fn cell_style(&self, is_head: bool) -> TextStyle {
        let scale = &self.draw.theme.typography;
        let size = if is_head && self.measures.is_table_wide { scale.caption } else { scale.small };
        let style = if is_head { scale.medium(size) } else { scale.regular(size) };
        style.lh(size * self.measures.line).features(LETTERS)
    }

    /// The narrowest a cell can be and the widest it needs, in half points.
    fn cell_widths(&self, words: &Words, is_head: bool) -> [f32; 2] {
        let widths = |words: &Words| {
            let style = self.cell_style(is_head);
            let (spans, families) = self.looks(words, style.size);
            content_widths_styled(&words.text, &spans, &families, style, RichLayoutOptions::default())
        };
        // A formula is as wide as its picture, and not as its source.
        let set = self.formulas(words, None);
        let ends = set.drawn.iter().map(|(place, _)| place.start).chain([words.text.len()]);
        let starts = [0].into_iter().chain(set.drawn.iter().map(|(place, _)| place.end));
        let pieces = starts.zip(ends).map(|(start, end)| widths(&words.piece(start..end)));
        let formulas = set.drawn.iter().map(|(_, formula)| (formula.width, formula.width));
        let sum = |sum: (f32, f32), piece: (f32, f32)| (sum.0.max(piece.0), sum.1 + piece.1);
        let (mut least, mut most) = pieces.chain(formulas).fold((0.0, 0.0), sum);
        let pictures = words.images.iter().filter_map(|image| self.picture(image, self.cell_style(is_head), None));
        for [width, _] in pictures.map(|picture| picture.size) {
            least = least.max(width);
            most += width;
        }
        let code = words.looks.iter().filter(|(_, look)| *look == Look::Code).map(|(place, _)| (place, CODE_SIDE));
        let times = self.times(words).iter().map(|time| (&time.place, TIME_SIDE));
        for (place, side) in code.chain(times) {
            let (narrow, wide) = widths(&words.piece(place.clone()));
            // Where code goes on in the next line it has room at one side only.
            let sides = if narrow < wide { 1.0 } else { 2.0 };
            least = least.max(narrow + sides * side);
            most += 2.0 * side;
        }
        let least = if is_head && self.measures.is_table_wide { most } else { least };
        [least, most].map(|width| ((width + 2.0 * self.measures.cell[0]) * 2.0).ceil() / 2.0)
    }

    /// Columns as wide as their widest cell, and in a wide table wider by the same share. Where that is too
    /// wide each gives way as far as its longest word lets it, the more the wider it is, and what is still too
    /// wide scrolls in the frame of the table.
    fn table(&self, key: &str, head: &[Words], rows: &[Vec<Words>], sides: &[Alignment]) -> El {
        let palette = self.draw.palette();
        let faint = palette.border_faint.color();
        let (is_wide, [side, edge]) = (self.measures.is_table_wide, self.measures.cell);
        let widths: Vec<[f32; 2]> = (0..head.len())
            .map(|column| {
                let cells = rows.iter().filter_map(|row| row.get(column)).map(|words| self.cell_widths(words, false));
                let head = self.cell_widths(&head[column], true);
                cells.fold(head, |[least, most], cell| [least.max(cell[0]), most.max(cell[1])])
            })
            .collect();
        let line = |cells: &[Words], index: usize| {
            let is_head = index == 0;
            let is_last = index == rows.len();
            let cells = widths.iter().enumerate().map(|(column, [least, most])| {
                let style = self.cell_style(is_head);
                let words = cells.get(column).filter(|words| !words.is_empty());
                let mut prose = self.prose.get();
                if is_head && is_wide {
                    prose.ink = palette.text_muted;
                }
                let words = words
                    .map_or_else(|| empty_cell(style), |words| self.apart(prose, || self.words(None, words, style)));
                let words = match sides.get(column).filter(|_| is_wide) {
                    Some(Alignment::Center) => words.w_full().align(Align::Center),
                    Some(Alignment::Right) => words.w_full().align(Align::End),
                    _ => words,
                };
                let cell = col().role(if is_head { "columnheader" } else { "cell" }).column_index(column + 1);
                // A cell shrinks by this share of its words. In a browser it does by what it can give way.
                let share = (most - least) / (most - 2.0 * side).max(1.0);
                // Growing begins at nothing unless the basis is said after it.
                let cell = if is_wide { cell.grow(*most) } else { cell };
                let cell = cell.flex_basis(*most).min_w(*least).shrink_by(100.0 * share);
                cell.px(side).py(edge).child(words.copy_breaks(1, 1))
            });
            let line = row().role("row").row_index(index + 1).w_full().children(cells);
            let line = if is_head { line.fill(palette.subtle_background.color()) } else { line };
            if is_last { line } else { line.pb(1.0).border_sides([0.0, 0.0, 1.0, 0.0], faint) }
        };
        let lines = std::iter::once(head).chain(rows.iter().map(Vec::as_slice)).enumerate();
        let sum = |which: usize| widths.iter().map(|width| width[which]).sum::<f32>();
        let table = col().role("table").row_count(rows.len() + 1).column_count(head.len());
        // What scrolls gives way only when it says how wide it is itself.
        let width = if is_wide { sum(1).max(WIDEST) } else { sum(1) };
        let table = table.w(width).max_w_full().min_w(sum(0));
        let table = table.children(lines.map(|(index, cells)| line(cells, index)));
        let scroller = col().key(format!("{key}:rows")).w_full().scroll_x().child(table);
        let (frame, line) = match is_wide {
            true => (col().w_full(), palette.border),
            false => (col().w(sum(1) + 2.0).max_w_full(), palette.border_faint),
        };
        let frame = frame.padding(1.0).radius(radius::MD).clip_rounded(radius::MD);
        col().w_full().items_start().child(outlined(frame, line).child(scroller))
    }
}
