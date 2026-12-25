//! What a model wrote, as the released client draws an answer
//! (`codepuppy-ui/session-timeline/timeline-markdown.tsx`).

use std::borrow::Cow;
use std::hash::Hash;
use std::rc::Rc;

use rune::{Beat, Easing, El, LinkHandler, LoopSpec, Sequence, TxHandler, col, el, memo, row};

use super::code::code_block;
use super::draw::Draw;
use super::layout::{TextSize, Weight};
use super::{Fact, Part};
use crate::Role;
use crate::i18n::Message;
use crate::render::UiIntent;

mod blocks;
mod file;
mod measures;
mod parse;

pub use file::MarkdownFile;

use blocks::Page;
use measures::{ANSWER, FILE};
use parse::{Block, blocks, each_words};

/// The longest text that is drawn, in letters. What is longer is cut there and counts as finished.
const LONGEST: usize = 60_000;

/// The widest an answer gets, and a file: longer lines are hard to read.
const WIDEST: f32 = 760.0;
const WIDEST_FILE: f32 = 656.0;

/// The cursor after a text that is being written: there for half of the time.
const BLINK: &[Beat] = &[
    Beat::new(0.0),
    Beat::new(0.525).easing(Easing::LINEAR),
    Beat::new(0.526).opacity(0.0).easing(Easing::LINEAR),
    Beat::new(1.05).opacity(0.0).easing(Easing::LINEAR),
];

/// A text in Markdown: paragraphs, headings, lists, tables, quotes, code in colours with a button that copies
/// it, and links. A selection goes over all of it, and is copied as text.
///
/// While the text grows only its last block is made again: those before it stay as they are, at their place.
///
/// A press on a link arrives as [`UiIntent::Choose`] with the key of the text and the number of the link;
/// [`markdown_link`] tells its address, and [`MarkdownFile::link`] that of one in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Markdown {
    pub key: &'static str,
    pub text: String,
    pub is_streaming: bool,
    pub file: Option<MarkdownFile>,
    pub opens: Option<&'static str>,
}

impl Markdown {
    pub fn new(key: &'static str, text: impl Into<String>) -> Markdown {
        Markdown { key, text: text.into(), is_streaming: false, file: None, opens: None }
    }

    /// What a file says: set as a page that is read, with its notes, and its HTML as it is written.
    pub fn of_file(key: &'static str, file: MarkdownFile) -> Markdown {
        Markdown { file: Some(file), ..Markdown::new(key, "") }
    }

    with! {
        /// Whether it is still being written: a cursor stands under it.
        fn streaming(is_streaming: bool) => is_streaming = is_streaming;
        /// The blocks that are drawings, charts and tables written as data have a button that opens them by
        /// themselves. A press on it arrives as [`UiIntent::Choose`] with `list` and a number;
        /// [`markdown_block`] tells which block that is.
        fn opens(list: &'static str) => opens = Some(list);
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
    (draw.theme.mode, scale.body_font_size, scale.sans, scale.mono, draw.catalog.locale())
}

/// How many blocks this thread made of texts.
#[cfg(test)]
pub(super) fn blocks_made() -> usize {
    parse::MADE.get()
}

impl Part for Markdown {
    fn key(&self) -> &str {
        self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        for listbox in [Some(self.key), self.opens] {
            tell(Fact::Sends(listbox.map(|listbox| UiIntent::Choose { listbox, index: 0 })));
        }
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let key = self.key;
        let send = draw.memory.sender(key, &draw.send);
        let is_file = self.file.is_some();
        let form = (self.is_streaming, self.file.as_ref().map(MarkdownFile::mark), self.opens);
        let version = (&self.text, form, look(draw), draw.memory.copied_in(key));
        memo(key, version, || {
            let words = shown(&self.text);
            let (blocks, is_cut) = match &self.file {
                Some(file) => (Cow::Borrowed(file.blocks()), file.is_cut()),
                None => (Cow::Owned(blocks(words)), words.len() < self.text.len()),
            };
            let opens = Rc::clone(&send);
            let press = LinkHandler::from_erased(move |state, link, _| {
                if let Some(index) = number_of(link) {
                    send(state, UiIntent::Choose { listbox: key, index });
                }
            });
            let ends = blocks.len();
            let page = Page::new(draw, key, if is_file { &FILE } else { &ANSWER }, press);
            let mut last: Option<f32> = None;
            let drawn = blocks.iter().enumerate().map(|(index, block)| {
                let (above, under) = page.room(block, 0);
                // Whatever the first block of a file asks for, the page has its own edge.
                let first = if is_file { 0.0 } else { above };
                let gap = last.replace(under).map_or(first, |last| last.max(above));
                let key = format!("{key}:block{index}");
                // What is still being written cannot be drawn yet.
                let is_whole = !self.is_streaming || index + 1 < ends;
                let figure = self.opens.filter(|_| is_whole).zip(block.figure());
                let version =
                    (block, is_file, figure.is_some(), gap.to_bits(), look(draw), draw.memory.copied_in(&key));
                memo(key.clone(), version, || {
                    let Some((listbox, (language, source))) = figure else {
                        return page.block(&key, block, 0).mt(gap);
                    };
                    let send = Rc::clone(&opens);
                    let open = TxHandler::from_erased(move |state, _| {
                        send(state, UiIntent::Choose { listbox, index });
                    });
                    code_block(draw, &key, source, language, Some(open)).mt(gap)
                })
            });
            let widest = if is_file { WIDEST_FILE } else { WIDEST };
            let mut whole = col().w_full().max_w(widest).role(Role::Group.aria()).selection_group(true).children(drawn);
            let under = last.unwrap_or_default();
            if self.is_streaming && !is_cut {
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
        })
    }
}
