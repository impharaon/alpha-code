//! `CodeView`: a file with the numbers of its lines, as the preview shows it.

use std::hash::Hash;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use rune::text::advance;
use rune::{ColorSpan, El, GrowthSpec, Key, KeyHandler, TextStyle, TxHandler, col, memo, row, text};

use super::{Token, copy_button, digest_of, tabs, tokens};
use crate::Role;
use crate::components::draw::{Draw, outlined, raised};
use crate::components::{ChoiceLabel, Fact, NodeKey, Part, TextSize};
use crate::i18n::Message;
use crate::theme::Palette;
use crate::tokens::radius;

/// How high a line is at the usual size of text, and the room over the first and under the last.
const LINE: f32 = 20.0;
const ABOVE: f32 = 12.0;
const UNDER: f32 = 24.0;

/// How many columns a stop of the tabs is from the next in a file.
const TAB: usize = 4;

/// The text of a file: its words in the colours of its language, a number before every line, and a button
/// that copies the whole of it. Long lines are not broken: they scroll sideways while the numbers stay.
///
/// It is as high as its lines, and makes those in view of the page around it. Another text begins at its left
/// edge again.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CodeView {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub code: Arc<str>,
    pub language: Option<String>,
}

impl CodeView {
    /// `label` is read: the name of the file. Give the same `Arc` while the text is the same.
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, code: impl Into<Arc<str>>) -> CodeView {
        CodeView { key: key.into(), label: label.into(), code: code.into(), language: None }
    }

    with! {
        /// The ending of the file's name (`rs`, `md`), or the name of its language. Without one it is plain text.
        fn language(name: impl Into<Option<String>>) => language = name.into();
    }
}

/// A text made ready to be shown line by line.
pub(crate) struct Document {
    source: Arc<str>,
    language: Option<String>,
    /// The text with `\n` after every line but the last.
    text: Arc<str>,
    /// Where every line begins.
    starts: Vec<usize>,
    colours: Vec<(Range<usize>, Token)>,
    /// How many columns the widest line has.
    pub columns: usize,
    pub digest: u64,
}

impl Document {
    pub fn new(source: &Arc<str>, language: Option<&str>) -> Document {
        let text = if source.contains('\r') {
            source.replace("\r\n", "\n").replace('\r', "\n").into()
        } else {
            Arc::clone(source)
        };
        let starts = std::iter::once(0).chain(text.match_indices('\n').map(|(at, _)| at + 1)).collect();
        let columns = text.split('\n').map(|line| columns_of(line, TAB)).max().unwrap_or_default();
        let colours = language.map(|language| tokens(&text, language)).unwrap_or_default();
        let language = language.map(str::to_owned);
        Document { source: Arc::clone(source), language, starts, colours, columns, digest: digest_of(&text), text }
    }

    /// Whether it was made of `source`.
    pub fn is_of(&self, source: &Arc<str>, language: Option<&str>) -> bool {
        self.language.as_deref() == language && (Arc::ptr_eq(&self.source, source) || self.source == *source)
    }

    /// How many lines there are; an empty text has one.
    pub fn count(&self) -> usize {
        self.starts.len()
    }

    fn place(&self, index: usize) -> Range<usize> {
        let start = self.starts.get(index).copied().unwrap_or(self.text.len());
        let end = self.starts.get(index + 1).map_or(self.text.len(), |next| next - 1);
        start..end.max(start)
    }

    pub fn line(&self, index: usize) -> &str {
        &self.text[self.place(index)]
    }

    /// The words with a colour in a line, and where they are in it.
    pub fn colours_of(&self, index: usize) -> impl Iterator<Item = (Range<usize>, Token)> {
        let place = self.place(index);
        let first = self.colours.partition_point(|(word, _)| word.end <= place.start);
        let words = self.colours[first..].iter().take_while({
            let end = place.end;
            move |(word, _)| word.start < end
        });
        words.map(move |(word, token)| {
            (word.start.max(place.start) - place.start..word.end.min(place.end) - place.start, *token)
        })
    }

    /// What lies between two places of the text, each a line and the letters before it there.
    fn between(&self, start: (usize, usize), end: (usize, usize)) -> Option<String> {
        let at = |(line, letters): (usize, usize)| self.starts.get(line).map(|start| start + letters);
        self.text.get(at(start)?..at(end)?).map(str::to_owned)
    }
}

/// How many columns `line` takes at most: a tab goes on to the next stop, one every `stop` columns, and a
/// Chinese letter counts as two.
pub(crate) fn columns_of(line: &str, stop: usize) -> usize {
    line.chars().fold(0, |columns, letter| match letter {
        '\t' => columns + stop - columns % stop,
        '\u{1100}'..='\u{115f}'
        | '\u{2e80}'..='\u{a4cf}'
        | '\u{ac00}'..='\u{d7a3}'
        | '\u{f900}'..='\u{faff}'
        | '\u{fe30}'..='\u{fe4f}'
        | '\u{ff00}'..='\u{ff60}'
        | '\u{ffe0}'..='\u{ffe6}' => columns + 2,
        '\u{1f000}'..='\u{1faff}' => columns + 3,
        _ => columns + 1,
    })
}

/// One line of code in its colours, on one line however long it is. A tab goes on to the next stop, one every
/// `stop` columns.
pub(crate) fn coloured_line(
    line: &str,
    colours: impl Iterator<Item = (Range<usize>, Token)>,
    style: TextStyle,
    stop: usize,
    palette: &Palette,
) -> El {
    let colours: Rc<[ColorSpan]> = colours
        .map(|(place, token)| ColorSpan::new(place.start as u32, place.end as u32, token.ink(palette).color()))
        .collect();
    let words = text(line).font(style).color(palette.text_primary.color()).nowrap().color_spans_shared(colours);
    if line.contains('\t') { words.span_styles(tabs(line, style, stop as f32)) } else { words }
}

/// What the look of code depends on besides the code.
pub(crate) fn look(draw: &Draw<'_>) -> impl Hash + use<> {
    let scale = &draw.theme.typography;
    (draw.theme.mode, scale.body_font_size, scale.mono, draw.catalog.locale())
}

/// The lines of code of one font, one under another, of which those in view are made.
pub(crate) struct Lines {
    pub key: String,
    pub count: usize,
    pub height: f32,
    /// Changes whenever the lines do.
    pub version: u64,
}

impl Lines {
    pub fn made(self, build: impl Fn(usize) -> El + 'static) -> El {
        let Lines { key, count, height, version } = self;
        let list = col().key(key.clone()).growth(GrowthSpec::default());
        list.virtual_rows_erased_key_with(
            count,
            height,
            move |_, index, emit| emit(&format!("{key}{}", index + 1)),
            move |_, index| build(index),
        )
        .virtual_rows_version((version, count))
        .virtual_row_heights_erased(move |_, _| height)
        .virtual_row_heights_version((version, count, height.to_bits()))
    }
}

impl Part for CodeView {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Region
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let key = &*self.key;
        let document = draw.memory.document(key, &self.code, self.language.as_deref());
        let label = draw.say(&self.label);
        let version = (document.digest, self.language.as_deref(), &label, look(draw), draw.memory.digest_in(key));
        memo(key.to_owned(), version, || drawn(draw, key, &label, &document, &self.code))
    }
}

fn drawn(draw: &Draw<'_>, key: &str, label: &str, document: &Rc<Document>, source: &str) -> El {
    let palette = draw.palette();
    let scale = &draw.theme.typography;
    let style = scale.code(scale.caption);
    let height = (LINE * style.size / TextSize::Caption.design()).round();
    let style = style.lh(height);
    let column = advance("0", style);
    let count = document.count();
    let digest = document.digest;
    let lines = |part: &str| Lines { key: format!("{key}:{part}"), count, height, version: digest };

    let numbers = lines("number")
        .made(move |index| {
            let number = text((index + 1).to_string()).font(style).color(palette.text_muted.color());
            row().h(height).justify_end().pl(14.0).pr(10.0).child(number)
        })
        .w(count.to_string().len().max(2) as f32 * column + 25.0)
        .pt(ABOVE)
        .pb(UNDER)
        .fill(palette.code_background.color())
        .border_sides([0.0, 1.0, 0.0, 0.0], palette.border_faint.color())
        .sticky_left(0.0)
        .selection_enabled(false)
        .a11y_hidden();
    let words = {
        let (shown, copied) = (Rc::clone(document), Rc::clone(document));
        lines("line")
            .made(move |index| {
                let line = coloured_line(shown.line(index), shown.colours_of(index), style, TAB, palette);
                line.h(height).pl(14.0).pr(56.0).selectable(true)
            })
            .grow(1.0)
            .min_w(document.columns as f32 * column + 70.0)
            .pt(ABOVE)
            .pb(UNDER)
            // A selection goes over lines that are not made, too.
            .selection_group(true)
            .virtual_document_copy(digest, move |range| {
                let [start, end] = [range.start(), range.end()].map(|end| (end.row_index(), end.byte_offset()));
                copied.between(start, end)
            })
    };
    // Its key is another one for another text, which is not scrolled yet.
    let scroller = col()
        .key(format!("{key}:lines{digest:x}"))
        .role(Role::Region.aria())
        .label(label.to_owned())
        .w_full()
        .scroll_x()
        .focusable(true)
        .focus_ring(1.5, -1.5, palette.focus_ring.color())
        .on_key_handler(pages(key.to_owned()))
        .child(row().items_start().child(numbers).child(words));

    let float = row().padding(2.0).radius(radius::MD).fill(palette.panel_background.color().alpha(0.86));
    let float = outlined(raised(float, draw.theme.shadows.xs), palette.border_faint);
    let float = float.child(copy_button(draw, format!("{key}:copy"), Message::CommonCopy, source));
    // It takes no room and stays at the top of what is seen of the file.
    let float = row().w_full().h(0.0).mt(8.0).mb(-8.0).items_start().justify_end().pr(18.0).child(float);
    let float = float.sticky_top(8.0);

    let forget = {
        let (memory, key) = (draw.memory.clone(), key.to_owned());
        TxHandler::any(move |_| memory.forget_document(&key))
    };
    let frame = col().key(key.to_owned()).w_full().fill(palette.code_background.color());
    frame.child(float).child(scroller).on_unmount_handler(forget)
}

/// The keys that go through a long text up and down while the keyboard is on it: they scroll the page around
/// `key`. To the left and right it scrolls itself.
pub(crate) fn pages(key: String) -> KeyHandler {
    KeyHandler::from_erased(move |_, event, tx| {
        let is_space = matches!(&event.key, Key::Text(text) if text == " ");
        let pages = match event.key {
            Key::PageDown => 1,
            Key::PageUp => -1,
            _ if is_space => {
                if event.mods.shift {
                    -1
                } else {
                    1
                }
            }
            Key::Home => {
                tx.scroll_to_y(key.clone(), 0.0);
                return true;
            }
            Key::End => {
                tx.scroll_to_bottom_instant(key.clone());
                return true;
            }
            _ => return false,
        };
        tx.scroll_page(key.clone(), pages);
        true
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(text: &str, language: Option<&str>) -> Document {
        Document::new(&Arc::from(text), language)
    }

    #[test]
    fn a_line_has_its_words_in_their_colours_wherever_they_began() {
        let shown = document("let a = 1;\n/* one\ntwo */ let", Some("js"));
        let words = |index: usize| {
            let line = shown.line(index);
            shown.colours_of(index).map(|(place, token)| (&line[place], token)).collect::<Vec<_>>()
        };
        assert_eq!(shown.count(), 3);
        assert_eq!(words(0), [("let", Token::Keyword), ("1", Token::Number)]);
        assert_eq!(words(1), [("/* one", Token::Comment)]);
        assert_eq!(words(2), [("two */", Token::Comment), ("let", Token::Keyword)]);
        // Without a language it is a text.
        assert_eq!(document("let a = 1;", None).colours_of(0).count(), 0);
    }

    #[test]
    fn lines_end_as_files_of_every_system_end_them() {
        let shown = document("a\r\nb\rc\n", None);
        assert_eq!((0..shown.count()).map(|index| shown.line(index)).collect::<Vec<_>>(), ["a", "b", "c", ""]);
        assert_eq!(shown.between((0, 1), (2, 1)).as_deref(), Some("\nb\nc"));
        assert_eq!(document("", None).count(), 1);
    }

    #[test]
    fn the_widest_line_is_counted_in_columns() {
        let words = ["", "ab", "\t", "ab\tc", "abcd\t", "\u{4e2d}\u{6587}a", "\u{1f600}"];
        assert_eq!(words.map(|line| columns_of(line, 4)), [0, 2, 4, 5, 8, 5, 3]);
        assert_eq!(columns_of("ab\tc", 8), 9);
        assert_eq!(document("a\n\u{4e2d}\u{6587}\nabc", None).columns, 4);
    }
}
