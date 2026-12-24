//! What a model wrote, as the released client draws an answer
//! (`codepuppy-ui/session-timeline/timeline-markdown.tsx`).

use std::hash::Hash;
use std::rc::Rc;
use std::sync::Arc;

use rune::{Beat, Easing, El, LinkHandler, LoopSpec, Sequence, col, el, memo, row};

use super::draw::{Draw, Picture, copied_words};
use super::layout::{TextSize, Weight};
use super::{Fact, NodeKey, Part};
use crate::Role;
use crate::i18n::Message;
use crate::render::UiIntent;

mod blocks;
mod data;
mod json;
mod parse;
mod pictures;

use blocks::Page;
use data::Data;
use parse::{blocks, each_words};
use pictures::{Known, Pictures, addresses};

/// The longest text that is drawn, in letters. What is longer is cut there and counts as finished. No text has
/// as many blocks.
const LONGEST: usize = 60_000;

/// The widest an answer gets: longer lines are hard to read.
const WIDEST: f32 = 760.0;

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
/// [`DataTable`](super::DataTable) once all of it is there.
///
/// A press on a link arrives as [`UiIntent::Choose`] with the key of the text and the number of the link;
/// [`markdown_link`] tells its address. [`markdown_pictures`] tells which pictures the page loads. Many texts on
/// one page send under one name and are told apart by their numbers: [`Markdown::among`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Markdown {
    pub key: NodeKey,
    pub list: &'static str,
    pub first: usize,
    pub text: String,
    pub is_streaming: bool,
    pub is_quiet: bool,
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
            export: None,
            pictures: None,
        }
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
        /// The tables written as data have a button that saves them. A press on it arrives as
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
    let mut address = None;
    each_words(&blocks(shown(text)), &mut |words| {
        let link = words.links.iter().find(|link| link.number == number);
        address = address.take().or_else(|| link.map(|link| link.address.clone()));
    });
    address
}

/// The addresses of the pictures in `text` that are shown, each once and in their order. The released client
/// loads them without asking as soon as they are written: `https:` from the web, `data:` from the text itself.
/// Any other address is never loaded.
pub fn markdown_pictures(text: &str) -> Vec<String> {
    addresses(&blocks(shown(text))).into_iter().map(str::to_owned).collect()
}

/// The content of the file for the button with this number of a table in `text`: CSV, the rows as they were
/// sorted when it was pressed. The released client asks where to save it, as 「数据表.csv」
/// ([`Message::AnswerTable`]).
pub fn markdown_table(text: &str, number: usize) -> Option<String> {
    let order = (number / LONGEST).checked_sub(1);
    let blocks = blocks(shown(text));
    let source = blocks.get(number % LONGEST)?.data()?;
    Some(Data::read(source).ok()?.file(order.map(|order| (order / 2, order % 2 == 1))))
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
    (draw.theme.mode, scale.body_font_size, scale.sans, scale.mono, draw.catalog.locale())
}

impl Part for Markdown {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Sends(Some(UiIntent::Choose { listbox: self.list, index: 0 })));
        for list in [self.export, self.pictures.as_ref().map(|(list, _)| *list)] {
            tell(Fact::Sends(list.map(|listbox| UiIntent::Choose { listbox, index: 0 })));
        }
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let (key, export) = (&*self.key, self.export);
        let later = draw.lasting(key);
        let version = (
            (&self.text, self.list, self.first),
            (self.is_streaming, self.is_quiet),
            export,
            self.seen(),
            look(draw),
            draw.memory.digest_in(key),
        );
        memo(key.to_owned(), version, || later.draw(|draw| self.page(draw)))
    }
}

impl Markdown {
    /// All of the text, on a page that lasts.
    fn page(&self, draw: &Draw<'_>) -> El {
        let (key, export, list, first) = (&*self.key, self.export, self.list, self.first);
        let text = shown(&self.text);
        let is_cut = text.len() < self.text.len();
        let is_growing = self.is_streaming && !is_cut;
        let send = Rc::clone(&draw.send);
        let press = LinkHandler::from_erased(move |state, link, _| {
            if let Some(number) = number_of(link) {
                send(state, UiIntent::Choose { listbox: list, index: first + number });
            }
        });
        let blocks = blocks(text);
        let pictures = self.pictures.as_ref();
        let pictures = pictures.map(|(list, known)| Pictures { list, known, addresses: addresses(&blocks) });
        let page = Page::new(draw, (key, list, first), press, pictures, self.is_quiet);
        let seen = self.seen();
        let mut last: Option<f32> = None;
        let drawn = blocks.iter().enumerate().map(|(index, block)| {
            let (above, under) = page.room(block, 0);
            let gap = last.replace(under).map_or(above, |last| last.max(above));
            let key = format!("{key}:block{index}");
            let data = block.data().filter(|_| !(is_growing && block.is_open()));
            let version = (
                block,
                data.is_some(),
                self.is_quiet,
                export,
                &seen,
                gap.to_bits(),
                look(draw),
                draw.memory.digest_in(&key),
            );
            memo(key.clone(), version, || {
                let send =
                    |sorted| Some(UiIntent::Choose { listbox: export?, index: first + table_number(index, sorted) });
                let drawn = match data {
                    Some(source) => page.data(&key, source, send),
                    None => page.block(&key, block, 0),
                };
                drawn.mt(gap)
            })
        });
        let whole = col().w_full().max_w(WIDEST).role(Role::Group.aria());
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
