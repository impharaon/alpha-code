//! What a model wrote, as the released client draws an answer
//! (`codepuppy-ui/session-timeline/timeline-markdown.tsx`).

use std::borrow::Cow;
use std::hash::Hash;
use std::rc::Rc;
use std::sync::Arc;

use rune::{Beat, Easing, El, LinkHandler, LoopSpec, Sequence, col, el, memo, row};

use super::code::code_block;
use super::draw::{Draw, Picture, copied_words};
use super::drawings::{block_key, watched};
use super::layout::{TextSize, Weight};
use super::{ChoiceLabel, Fact, NodeKey, Part};
use crate::Role;
use crate::i18n::{I18nCatalog, Message};
use crate::render::UiIntent;

mod blocks;
mod chart;
mod data;
mod file;
mod formula;
mod frame;
mod json;
mod measures;
mod parse;
mod pictures;
mod reason;

pub use file::MarkdownFile;

use blocks::Page;
use chart::Chart;
use data::Data;
pub(crate) use formula::LINE_END;
use measures::{ANSWER, FILE, QUIET};
use parse::{Block, blocks, each_words};
use pictures::{Known, Pictures, addresses};

/// The longest text that is drawn, in letters. What is longer is cut there and counts as finished. No text has
/// as many blocks.
const LONGEST: usize = 60_000;

/// The widest an answer gets, and a file: longer lines are hard to read.
const WIDEST: f32 = 760.0;
const WIDEST_FILE: f32 = 656.0;

/// The letters of the released client (`codepuppy-ui/base.css`): digits of one width, straight sixes and
/// nines, and the slanted comma of PingFang.
const LETTERS: &str = "'tnum' 1, 'ss01' 1, 'cv01' 1";

/// The cursor after a text that is being written: there for half of the time.
const BLINK: &[Beat] = &[
    Beat::new(0.0),
    Beat::new(0.525).easing(Easing::LINEAR),
    Beat::new(0.526).opacity(0.0).easing(Easing::LINEAR),
    Beat::new(1.05).opacity(0.0).easing(Easing::LINEAR),
];

/// A text in Markdown: paragraphs, headings, lists, tables, quotes, code in colours with a button that copies
/// it, links and pictures. A selection goes over all of it, and is copied as text.
///
/// While the text grows only its last block is made again: those before it stay as they are, at their place.
///
/// A block of code in the language `datatable` is a table written as data, and drawn as a
/// [`DataTable`](super::DataTable) once all of it is there. One in the language `chart` is drawn as bars, lines,
/// areas or a ring, in a frame that makes it larger and smaller. A formula between dollars or in the language
/// `math` and a diagram in the language `mermaid` are drawn by whoever does that for the window
/// ([`Drawings`](super::drawings::Drawings)), once somebody is about to see them; their source stands there until then.
///
/// A press on a link arrives as [`UiIntent::Choose`] with the key of the text and the number of the link;
/// [`markdown_link`] tells its address, and [`MarkdownFile::link`] that of one in a file. [`markdown_pictures`]
/// tells which pictures the page loads. Many texts on one page send under one name and are told apart by their
/// numbers: [`Markdown::among`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Markdown {
    pub key: NodeKey,
    pub list: &'static str,
    pub first: usize,
    pub text: String,
    pub is_streaming: bool,
    pub is_quiet: bool,
    pub file: Option<MarkdownFile>,
    pub opens: Option<&'static str>,
    pub export: Option<&'static str>,
    pub pictures: Option<(&'static str, Known)>,
}

impl Markdown {
    pub fn new(key: &'static str, text: impl Into<String>) -> Markdown {
        Markdown {
            key: key.into(),
            list: key,
            first: 0,
            text: text.into(),
            is_streaming: false,
            is_quiet: false,
            file: None,
            opens: None,
            export: None,
            pictures: None,
        }
    }

    /// What a file says: set as a page that is read, with its notes, and its HTML as it is written.
    pub fn of_file(key: &'static str, file: MarkdownFile) -> Markdown {
        Markdown { file: Some(file), ..Markdown::new(key, "") }
    }

    /// One of many that send as this one does: `key` is its own, and `first` is added to the numbers it sends,
    /// which are below 2^32.
    #[must_use]
    pub fn among(self, key: impl Into<NodeKey>, first: usize) -> Markdown {
        Markdown { key: key.into(), first, ..self }
    }

    with! {
        /// Whether it is still being written: a cursor stands under it.
        fn streaming(is_streaming: bool) => is_streaming = is_streaming;
        /// It stands back behind an answer: what was said between two steps, what a shortened history keeps.
        fn quiet() => is_quiet = true;
        /// The blocks that are drawings, charts and tables written as data have a button that opens them by
        /// themselves. A press on it arrives as [`UiIntent::Choose`] with `list` and a number;
        /// [`markdown_block`] tells which block that is.
        fn opens(list: &'static str) => opens = Some(list);
        /// The tables and charts written as data have a button that saves their numbers. A press on it arrives as
        /// [`UiIntent::Choose`] with `list` and a number; [`markdown_table`] tells what the file holds.
        fn export(list: &'static str) => export = Some(list);
        /// The pictures that came, by their addresses, and `None` for one that cannot be shown. One of
        /// [`markdown_pictures`] that is not among them is on its way, and nothing stands in its place yet.
        /// Without a page that loads them there are only their words.
        ///
        /// A right click on a picture offers to copy it, and to save its file: that arrives as
        /// [`UiIntent::Choose`] with `list` and its place in [`markdown_pictures`].
        fn pictures(list: &'static str, known: impl IntoIterator<Item = (String, Option<Picture>)>)
            => pictures = Some((list, known.into_iter().collect()));
    }

    /// What there is of the pictures, to see when one came.
    fn seen(&self) -> impl Hash + use<> {
        let known = self.pictures.iter().flat_map(|(_, known)| known);
        let seen = known.map(|(address, picture)| {
            let pixels = picture.as_ref().map(|Picture { rgba, .. }| Arc::as_ptr(rgba).cast::<u8>() as usize);
            (address.clone(), pixels)
        });
        (self.pictures.is_some(), seen.collect::<Vec<_>>())
    }
}

/// The address of the link with this number in `text`, as it was written: an address of the web, a
/// `mailto:`, or the path of a file.
pub fn markdown_link(text: &str, number: usize) -> Option<String> {
    link_in(&blocks(shown(text)), number)
}

fn link_in(blocks: &[Block], number: usize) -> Option<String> {
    let mut address = None;
    each_words(blocks, &mut |words| {
        let link = words.links.iter().find(|link| link.number == number);
        address = address.take().or_else(|| link.map(|link| link.address.clone()));
    });
    address
}

/// The language and the text of the block for the button with this number in `text`.
pub fn markdown_block(text: &str, number: usize) -> Option<(String, String)> {
    let blocks = blocks(shown(text));
    let (language, source) = blocks.get(number)?.figure()?;
    Some((language.to_owned(), source.to_owned()))
}

/// The addresses of the pictures in `text` that are shown, each once and in their order. The released client
/// loads them without asking as soon as they are written: `https:` from the web, `data:` from the text itself.
/// Any other address is never loaded.
pub fn markdown_pictures(text: &str) -> Vec<String> {
    addresses(&blocks(shown(text))).into_iter().map(str::to_owned).collect()
}

/// The title of a chart as the name of a file, if one is left of it. The browser the released client saves with puts
/// `_` where a letter stands in no name.
fn file_name(title: &str) -> Option<String> {
    const LONGEST: usize = 60;
    let is_none = |letter: char| letter.is_control() || r#"/\:*?"<>|"#.contains(letter);
    let name: String = title.chars().take(LONGEST).collect();
    let name = name.trim_matches(|letter: char| letter == '.' || letter.is_whitespace()).replace(is_none, "_");
    Some(name).filter(|name| !name.is_empty())
}

/// The name and the content of the file for the button with this number of a table or a chart in `text`: CSV,
/// the rows of a table as they were sorted when it was pressed. The released client asks where to save it.
pub fn markdown_table(text: &str, number: usize, catalog: &I18nCatalog) -> Option<(String, String)> {
    let order = (number / LONGEST).checked_sub(1);
    let blocks = blocks(shown(text));
    let (language, source) = blocks.get(number % LONGEST)?.figure()?;
    let (name, content) = if is_chart(language) {
        let chart = Chart::read(source).ok()?;
        let title = match chart.name() {
            ChoiceLabel::Text(title) => file_name(&title),
            ChoiceLabel::Message(_) => None,
        };
        let name = title.unwrap_or_else(|| catalog.text(Message::AnswerChart).to_owned());
        (name, chart.file(catalog.text(Message::AnswerChartItem)))
    } else if is_table(language) {
        let sorted = order.map(|order| (order / 2, order % 2 == 1));
        (catalog.text(Message::AnswerTable).to_owned(), Data::read(source).ok()?.file(sorted))
    } else {
        return None;
    };
    Some((format!("{name}.csv"), content))
}

fn is_chart(language: &str) -> bool {
    language.eq_ignore_ascii_case("chart")
}

fn is_table(language: &str) -> bool {
    language.eq_ignore_ascii_case("datatable")
}

fn is_formula(language: &str) -> bool {
    language.eq_ignore_ascii_case("math")
}

fn is_diagram(language: &str) -> bool {
    language.eq_ignore_ascii_case("mermaid")
}

/// The number that stands for the table in the block `index`, sorted by a column, from the last to the first or
/// not.
fn table_number(index: usize, sorted: Option<(usize, bool)>) -> usize {
    index + LONGEST * sorted.map_or(0, |(column, is_down)| 1 + 2 * column + usize::from(is_down))
}

/// The key of the link with this number in the text `key`.
fn link_key(key: &str, number: usize) -> String {
    format!("{key}:link{number}")
}

fn number_of(link: &str) -> Option<usize> {
    link.rsplit_once(":link")?.1.parse().ok()
}

/// What is drawn of `text`.
fn shown(text: &str) -> &str {
    text.char_indices().nth(LONGEST).map_or(text, |(end, _)| &text[..end])
}

/// What the look of a text depends on besides the text.
fn look(draw: &Draw<'_>) -> impl Hash + use<> {
    let scale = &draw.theme.typography;
    (draw.theme.mode, scale.body_font_size, scale.sans, scale.mono, draw.catalog.locale(), draw.memory.density())
}

/// How many blocks this thread made of texts.
#[cfg(test)]
pub(super) fn blocks_made() -> usize {
    parse::MADE.get()
}

impl Part for Markdown {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        for list in [Some(self.list), self.opens, self.export, self.pictures.as_ref().map(|(list, _)| *list)] {
            tell(Fact::Sends(list.map(|listbox| UiIntent::Choose { listbox, index: 0 })));
        }
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let key = &*self.key;
        let later = draw.lasting(key);
        let version = (
            (&self.text, self.file.as_ref().map(MarkdownFile::mark), self.list, self.first),
            (self.is_streaming, self.is_quiet),
            (self.opens, self.export, self.seen()),
            look(draw),
            draw.memory.digest_in(key),
        );
        memo(key.to_owned(), version, || later.draw(|draw| self.page(draw)))
    }
}

impl Markdown {
    /// All of the text, on a page that lasts.
    fn page(&self, draw: &Draw<'_>) -> El {
        let (key, list, first) = (&*self.key, self.list, self.first);
        let words = shown(&self.text);
        let (blocks, is_cut) = match &self.file {
            Some(file) => (Cow::Borrowed(file.blocks()), file.is_cut()),
            None => (Cow::Owned(blocks(words)), words.len() < self.text.len()),
        };
        let is_growing = self.is_streaming && !is_cut;
        let is_file = self.file.is_some();
        let measures = match self.is_quiet {
            _ if is_file => &FILE,
            true => &QUIET,
            false => &ANSWER,
        };
        let send = Rc::clone(&draw.send);
        let press = LinkHandler::from_erased(move |state, link, _| {
            if let Some(number) = number_of(link) {
                send(state, UiIntent::Choose { listbox: list, index: first + number });
            }
        });
        let pictures = self.pictures.as_ref();
        let pictures = pictures.map(|(list, known)| Pictures { list, known, addresses: addresses(&blocks) });
        let page = Page::new(draw, (key, list, first), measures, press, pictures);
        let seen = self.seen();
        let mut last: Option<f32> = None;
        let text_key = key;
        let drawn = blocks.iter().enumerate().map(|(index, block)| {
            let (above, under) = page.room(block, 0);
            // Whatever the first block of a file asks for, the page has its own edge.
            let top = if is_file { 0.0 } else { above };
            let gap = last.replace(under).map_or(top, |last| last.max(above));
            let key = block_key(text_key, index);
            // What is still being written cannot be drawn yet.
            let is_whole = !(is_growing && block.is_open());
            let figure = block.figure().filter(|_| !is_file && is_whole);
            let version = (
                (block, is_whole),
                (is_file, self.is_quiet),
                (self.opens, self.export, &seen),
                gap.to_bits(),
                look(draw),
                draw.memory.digest_in(&key),
            );
            let made = || {
                if let Block::Callout { source, note, .. } = block
                    && is_whole
                {
                    return page.callout(&key, source, note).mt(gap);
                }
                let Some((language, source)) = figure else { return page.block(&key, block, 0).mt(gap) };
                let sent = |list: Option<&'static str>, number: usize| {
                    list.map(|listbox| UiIntent::Choose { listbox, index: first + number })
                };
                let open = sent(self.opens, index);
                let drawn = if is_table(language) {
                    page.data(&key, source, open, |sorted| sent(self.export, table_number(index, sorted)))
                } else if is_chart(language) {
                    page.chart(&key, source, open, sent(self.export, index))
                } else if is_formula(language) {
                    page.formula_block(&key, source, language)
                } else if is_diagram(language) {
                    page.diagram(&key, source, language, open)
                } else {
                    code_block(draw, &key, source, language, open.map(|open| draw.press(open)))
                };
                drawn.mt(gap)
            };
            memo(key.clone(), version, || {
                let drawn = made();
                watched(&draw.memory, text_key, index, page.asked.take(), drawn)
            })
        });
        let whole = col().w_full().max_w(if is_file { WIDEST_FILE } else { WIDEST }).role(Role::Group.aria());
        let mut whole = whole.selection_group(true).selection_copy(copied_words).children(drawn);
        let under = last.unwrap_or_default();
        if is_growing {
            let accent = draw.palette().accent.color();
            let blink = LoopSpec::sequence(Sequence::new(BLINK).repeating().fps(20.0));
            let cursor = el().size(6.0, 15.0).ml(2.0).mt(5.0).radius(1.0).fill(accent).looping(blink);
            whole = whole.child(row().mt(under).h(page.line()).items_start().a11y_hidden().child(cursor));
        } else if is_cut {
            let ink = draw.palette().text_muted;
            let words = draw.words(draw.word(Message::AnswerCut), TextSize::Caption, Weight::Regular, ink);
            whole = whole.child(words.mt(under.max(6.0)).role("note"));
        } else {
            whole = whole.pb(under);
        }
        whole
    }
}
