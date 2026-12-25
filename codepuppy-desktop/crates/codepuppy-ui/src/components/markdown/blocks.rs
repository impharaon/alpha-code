//! The blocks of a Markdown text as the released client draws them: the styles of a browser with what
//! `.a-tl-md-engine` changes in them (`session-timeline.css`).

use std::cell::RefCell;
use std::ops::Range;

use rune::text::{RichLayoutOptions, advance, content_widths_styled};
use rune::{
    El, InlineBox, LinkHandler, LinkPaint, Span, SpanBox, SpanStyle, TextDecoration, TextStyle, col, el, rich, row,
    text,
};

use super::data::Data;
use super::parse::{Block, Link, Look, Words};
use super::pictures::{Drawn, Pictures};
use super::{WIDEST, link_key};
use crate::components::code::code_block;
use crate::components::draw::{Draw, empty_cell, outlined, ringed};
use crate::components::layout::{TextSize, Weight};
use crate::components::{InlineNotice, Part};
use crate::i18n::Message;
use crate::render::UiIntent;
use crate::theme::{Swatch, Tone};
use crate::tokens::{focus, leading, radius, tracking};

/// How far a quote stands in, and a list whose marks have room there.
const INDENT: f32 = 40.0;

/// How far before the words of an item its bullet begins, and how wide that is, in sizes of the text.
const BULLET: [f32; 2] = [16.0 / 14.0, 5.0 / 14.0];

/// The letters of the released client (`codepuppy-ui/base.css`): digits of one width, straight sixes and
/// nines, and the slanted comma of PingFang.
const LETTERS: &str = "'tnum' 1, 'ss01' 1, 'cv01' 1";

/// The line of an answer, in sizes of its text.
const LINE: f32 = 1.7;

/// Under a paragraph of an answer, a table and code.
const UNDER: f32 = 10.0;

/// The size of the headings in sizes of the text, and the room above and under each in its own size.
const HEADINGS: [(f32, f32); 6] = [(2.0, 0.0), (1.5, 0.0), (1.17, 0.0), (1.0, 0.0), (0.83, 1.67), (0.67, 2.33)];

const BOLD: f32 = 700.0;

/// The room at the sides of a cell, and above and under its words.
const CELL: [f32; 2] = [10.0, 6.0];

/// The room at the sides of code in a line.
const CODE_SIDE: f32 = 5.0;

/// What the blocks of one text are drawn with.
pub(super) struct Page<'a> {
    pub draw: &'a Draw<'a>,
    /// The key of the text.
    pub key: &'a str,
    /// The name the text sends under, and what is added to the numbers it sends.
    pub list: &'static str,
    pub first: usize,
    /// The pictures, if the page loads any.
    pub pictures: Option<Pictures<'a>>,
    /// The size of its text, the height of a line, the colour, and the room under a paragraph.
    em: f32,
    line: f32,
    ink: Swatch,
    under: f32,
    /// Sends the number of a pressed link.
    press: LinkHandler,
    /// What copying puts before the next words: the mark of the item they begin.
    mark: RefCell<String>,
}

/// The number before the words of an item.
fn numbered(number: u64) -> String {
    format!("{number}.\u{a0}")
}

fn size_of(level: u8) -> (f32, f32) {
    HEADINGS[usize::from(level).clamp(1, HEADINGS.len()) - 1]
}

impl<'a> Page<'a> {
    pub fn new(
        draw: &'a Draw<'a>,
        (key, list, first): (&'a str, &'static str, usize),
        press: LinkHandler,
        pictures: Option<Pictures<'a>>,
        is_quiet: bool,
    ) -> Page<'a> {
        let (size, line, ink) = match is_quiet {
            true => (TextSize::Small, leading::NORMAL, draw.palette().text_secondary),
            false => (TextSize::Body, LINE, draw.palette().text_primary),
        };
        let em = draw.style(size, Weight::Regular).size;
        let under = if is_quiet { em } else { UNDER };
        Page { draw, key, list, first, pictures, em, line: em * line, ink, under, press, mark: RefCell::default() }
    }

    fn em(&self) -> f32 {
        self.em
    }

    /// The height of a line of an answer.
    pub fn line(&self) -> f32 {
        self.line
    }

    /// The room `block` asks for above and under it. The first and the last block in a list or a quote ask
    /// for theirs outside of it. `depth` is the number of lists around.
    pub fn room(&self, block: &Block, depth: usize) -> (f32, f32) {
        let em = self.em();
        match block {
            Block::Line(_) => (0.0, 0.0),
            Block::Paragraph(_) => (em, self.under),
            Block::Heading(level, _) => {
                let (size, room) = size_of(*level);
                (em * size * room, em * size * room)
            }
            Block::Quote(blocks) => self.room_with(em, blocks, blocks, depth),
            Block::List { items, .. } => {
                let own = if depth == 0 { em } else { 0.0 };
                let edges = [items.first(), items.last()].map(|item| item.map_or(&[][..], Vec::as_slice));
                self.room_with(own, edges[0], edges[1], depth + 1)
            }
            Block::Code { .. } | Block::Table { .. } => (0.0, UNDER),
            Block::Rule => (em / 2.0, em / 2.0),
        }
    }

    /// The room of something that asks for `own` and begins with `first` and ends with `last`.
    fn room_with(&self, own: f32, first: &[Block], last: &[Block], depth: usize) -> (f32, f32) {
        let above = first.first().map_or(0.0, |block| self.room(block, depth).0);
        let under = last.last().map_or(0.0, |block| self.room(block, depth).1);
        (own.max(above), own.max(under))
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
            Block::Heading(level, words) => {
                let size = self.em() * size_of(*level).0;
                let style = if *level < 5 {
                    scale.strong(size).lh(size * leading::TIGHT).tracking(size * tracking::TIGHT)
                } else {
                    TextStyle::new(size, BOLD).family(scale.sans).lh(size * LINE)
                };
                let words = self.words(Some(key), words, style.features(LETTERS)).copy_breaks(2, 2);
                words.role("heading").level(u32::from(*level))
            }
            Block::Quote(blocks) => self.column(key, blocks, depth).px(INDENT).role("blockquote"),
            Block::List { start, items } => self.list(key, *start, items, depth),
            Block::Code { language, code, .. } => code_block(self.draw, key, code, language),
            Block::Table { head, rows } => self.table(key, head, rows),
            Block::Rule => el().w_full().h(1.0).fill(palette.border_faint.color()).role("separator"),
        }
    }

    /// The table written as `source`, with a button that sends what `export` gives for its order. What is no
    /// table stays as it was written, and under it stands why.
    pub fn data(&self, key: &str, source: &str, export: impl Fn(Option<(usize, bool)>) -> Option<UiIntent>) -> El {
        match Data::read(source) {
            Ok(data) => data.table(key, export(self.draw.memory.sorted(key))).draw(self.draw),
            Err(reason) => {
                let reason = InlineNotice::new(format!("{key}:why"), Tone::Warning, reason.said(self.draw.catalog));
                let reason = reason.title(Message::AnswerTableBroken).draw(self.draw);
                col().w_full().gap(8.0).child(code_block(self.draw, key, source, "")).child(reason)
            }
        }
    }

    // ── words ───────────────────────────────────────────────────────────────────────────

    /// The looks of `words` that change how wide they are.
    pub(super) fn looks(&self, words: &Words) -> (Vec<Span>, Vec<SpanStyle>) {
        let scale = &self.draw.theme.typography;
        let mut spans = Vec::new();
        let mut families = Vec::new();
        for (Range { start, end }, look) in &words.looks {
            let span = Span::new(*start, *end);
            match look {
                Look::Strong => spans.push(span.weight(BOLD)),
                Look::Slanted => spans.push(span.italic()),
                Look::Code => {
                    spans.push(span.size(scale.small));
                    families.push(SpanStyle::new(*start, *end).family(scale.mono).feature(*b"liga", 0));
                }
                Look::Struck => {}
            }
        }
        (spans, families)
    }

    /// `words` in `style`, with their links and pictures. A selection goes over them and the blocks around. A
    /// picture is no wider than what `key` was laid out as; without a key they are in a cell, which is as wide
    /// as they are.
    fn words(&self, key: Option<&str>, words: &Words, style: TextStyle) -> El {
        let palette = self.draw.palette();
        let accent = palette.accent.color();
        let (mut spans, families) = self.looks(words);
        spans.extend(words.links.iter().map(|link| Span::new(link.place.start, link.place.end).color(accent)));
        let ground = SpanBox::new().bg(palette.muted_background.color()).pad(CODE_SIDE).vpad(1.0).radius(radius::XS);
        let of =
            |wanted: Look| words.looks.iter().filter(move |(_, look)| *look == wanted).map(|(place, _)| place.clone());

        let drawn = rich(&*words.text, spans).font(style).color(self.ink.color());
        let drawn = drawn.wrap_anywhere().selectable(true).copy_prefix(self.mark.take()).span_styles(families);
        let drawn = drawn.span_boxes(of(Look::Code).map(|place| (place, ground)));
        let mut drawn = drawn.strikes(of(Look::Struck).map(|place| (place.start, place.end, None)));
        if !words.links.is_empty() {
            let ring = LinkPaint::new().ring(palette.focus_ring.color(), focus::WIDTH);
            drawn = drawn.on_link_handler(self.press.clone());
            for link in words.links.iter().filter(|link| !link.place.is_empty()) {
                let line = TextDecoration::underline(link.place.clone()).color(accent);
                let key = link_key(self.key, link.number);
                let link = rune::Link::new(link.place.clone(), key).href(&*link.address).focused(ring);
                drawn = drawn.text_decoration(line).link(link);
            }
        }
        if !words.images.is_empty() {
            drawn = self.with_images(key, words, style, drawn);
        }
        drawn
    }

    /// `drawn`, the letters of `words`, with the pictures between them.
    fn with_images(&self, key: Option<&str>, words: &Words, style: TextStyle, mut drawn: El) -> El {
        let known = key.map(|key| self.draw.memory.width_of(key));
        let room = known.map(|width| if width > 0.0 { width } else { WIDEST });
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
        match key {
            Some(key) => self.draw.measured(key, drawn.w_full()),
            None => drawn,
        }
    }

    // ── lists ───────────────────────────────────────────────────────────────────────────

    fn list(&self, key: &str, start: Option<u64>, items: &[Vec<Block>], depth: usize) -> El {
        let mut last: Option<f32> = None;
        let count = items.len();
        let number = |index: usize| start.map(|start| start.saturating_add(index as u64));
        // Of the numbers the last is the widest.
        let widest = number(count.saturating_sub(1)).map(|number| advance(&numbered(number), self.number_style()));
        let room = widest.unwrap_or(self.em() * BULLET[0]).ceil().max(INDENT);
        let items = items.iter().enumerate().map(|(index, item)| {
            let (above, under) = self.room_with(0.0, item, item, depth + 1);
            let gap = last.replace(under).map_or(0.0, |last| last.max(above));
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
        let ink = self.ink.color();
        let words = text(numbered(number)).font(self.number_style()).color(ink).nowrap().role("list-marker");
        row().w(room).shrink_by(0.0).justify_end().child(words)
    }

    /// The bullet of an item in the `room` before its words: a disc, a ring in a list in a list, and a square
    /// further in.
    fn bullet(&self, depth: usize, room: f32) -> El {
        let em = self.em();
        let ink = self.ink.color();
        let [before, size] = BULLET.map(|share| em * share);
        let mark = el().absolute(room - before, em * 10.4 / 14.0).size(size, size);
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
        let style = if is_head { scale.medium(scale.small) } else { scale.regular(scale.small) };
        style.lh(scale.small * LINE).features(LETTERS)
    }

    /// The narrowest a cell can be and the widest it needs, in half points.
    fn cell_widths(&self, words: &Words, is_head: bool) -> [f32; 2] {
        let widths = |words: &Words| {
            let (spans, families) = self.looks(words);
            let style = self.cell_style(is_head);
            content_widths_styled(&words.text, &spans, &families, style, RichLayoutOptions::default())
        };
        let (mut least, mut most) = widths(words);
        let pictures = words.images.iter().filter_map(|image| self.picture(image, self.cell_style(is_head), None));
        for [width, _] in pictures.map(|picture| picture.size) {
            least = least.max(width);
            most += width;
        }
        for (place, _) in words.looks.iter().filter(|(_, look)| *look == Look::Code) {
            let looks = vec![(0..place.len(), Look::Code)];
            let code = Words { text: words.text[place.clone()].to_owned(), looks, ..Words::default() };
            let (narrow, wide) = widths(&code);
            // Where code goes on in the next line it has room at one side only.
            let sides = if narrow < wide { 1.0 } else { 2.0 };
            least = least.max(narrow + sides * CODE_SIDE);
            most += 2.0 * CODE_SIDE;
        }
        [least, most].map(|width| ((width + 2.0 * CELL[0]) * 2.0).ceil() / 2.0)
    }

    /// Columns as wide as their widest cell. Where that is too wide each gives way as far as its longest
    /// word lets it, the more the wider it is, and what is still too wide scrolls in the frame of the table.
    fn table(&self, key: &str, head: &[Words], rows: &[Vec<Words>]) -> El {
        let palette = self.draw.palette();
        let faint = palette.border_faint.color();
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
                let words = words.map_or_else(|| empty_cell(style), |words| self.words(None, words, style));
                let cell = col().role(if is_head { "columnheader" } else { "cell" }).column_index(column + 1);
                // A cell shrinks by this share of its words. In a browser it does by what it can give way.
                let share = (most - least) / (most - 2.0 * CELL[0]).max(1.0);
                let cell = cell.flex_basis(*most).min_w(*least).shrink_by(100.0 * share);
                cell.px(CELL[0]).py(CELL[1]).child(words.copy_breaks(1, 1))
            });
            let line = row().role("row").row_index(index + 1).w_full().children(cells);
            let line = if is_head { line.fill(palette.subtle_background.color()) } else { line };
            if is_last { line } else { line.pb(1.0).border_sides([0.0, 0.0, 1.0, 0.0], faint) }
        };
        let lines = std::iter::once(head).chain(rows.iter().map(Vec::as_slice)).enumerate();
        let sum = |which: usize| widths.iter().map(|width| width[which]).sum::<f32>();
        let table = col().role("table").row_count(rows.len() + 1).column_count(head.len());
        // What scrolls gives way only when it says how wide it is itself.
        let table = table.w(sum(1)).max_w_full().min_w(sum(0));
        let table = table.children(lines.map(|(index, cells)| line(cells, index)));
        let scroller = col().key(format!("{key}:rows")).w_full().scroll_x().child(table);
        let frame = col().w(sum(1) + 2.0).max_w_full().padding(1.0).radius(radius::MD).clip_rounded(radius::MD);
        col().w_full().items_start().child(outlined(frame, palette.border_faint).child(scroller))
    }
}
