//! Code: its words in their colours on the ground of code, and the button that copies it. In an answer it is a
//! block, and [`view`] shows a whole file.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use rune::text::advance;
use rune::{AnimExt, ColorSpan, Curve, Easing, El, SpanStyle, TextStyle, TxHandler, col, el, row, text};

use super::button::IconButton;
use super::draw::{Draw, outlined, raised};
use super::layout::{TextSize, Weight};
use crate::i18n::Message;
use crate::icons::IconName;
use crate::theme::{Palette, Swatch};
use crate::tokens::radius;

mod tokens;
mod view;

pub(crate) use tokens::{Token, tokens};
pub use view::CodeView;
pub(crate) use view::{Document, Lines, coloured_line, columns_of, look, pages};

/// How many seconds the copy button says that it copied.
const COPIED_FOR: f32 = 1.5;

/// The letters of an answer (`codepuppy-ui/base.css`): digits of one width, straight sixes and nines, the
/// slanted comma of PingFang; and in code none that is drawn for two.
const LETTERS: &str = "'tnum' 1, 'ss01' 1, 'cv01' 1, 'liga' 0";

/// How many columns a stop of the tabs is from the next in an answer, as in a browser.
const TAB: f32 = 8.0;

impl Token {
    pub(crate) fn ink(self, palette: &Palette) -> Swatch {
        match self {
            Self::Keyword => palette.syntax_keyword,
            Self::Text => palette.syntax_string,
            Self::Function => palette.syntax_function,
            Self::Number => palette.syntax_number,
            Self::Comment => palette.text_muted,
        }
    }
}

/// `code` as it stands in an answer: every line on one line, and what is too wide scrolls in its own frame.
/// The button that copies it, and the one that has it opened by itself, show under the pointer and while the
/// keyboard is on them.
pub(super) fn code_block(draw: &Draw<'_>, key: &str, code: &str, language: &str, open: Option<TxHandler>) -> El {
    let palette = draw.palette();
    let float = row().pin(None, Some(5.0), Some(5.0), None).padding(2.0).radius(radius::MD);
    let float =
        outlined(raised(float.fill(palette.panel_background.color()), draw.theme.shadows.xs), palette.border_faint);
    let float = float.group_opacity(0.0, 1.0).child(copy_button(draw, format!("{key}:copy"), Message::CodeCopy, code));
    let float = float.children(open.map(|open| {
        let button = IconButton::new(format!("{key}:open"), IconName::Maximize, Message::AnswerOpenBlock);
        button.sm().drawn(draw, Some(open))
    }));

    let frame = col().w_full().radius(radius::MD).clip_rounded(radius::MD).hover_group().role("code");
    outlined(frame.fill(palette.subtle_background.color()), palette.border_faint)
        .padding(1.0)
        .child(lines(draw, key, code, language, 1.6))
        .child(float)
}

/// `code` as it stands in a file (`.ui-code`): its language and the button that copies it are over it.
pub(super) fn code_in_file(draw: &Draw<'_>, key: &str, code: &str, language: &str) -> El {
    let palette = draw.palette();
    let name = if language.is_empty() { draw.word(Message::CodeUnnamed) } else { language };
    let name = draw.line(name, TextSize::Caption, Weight::Regular, palette.text_muted);
    let head = row().w_full().h(34.0).shrink_by(0.0).items_center().gap(8.0).pl(12.0).pr(6.0);
    let head = head.border_sides([0.0, 0.0, 1.0, 0.0], palette.border_faint.color());
    let head = head.child(row().min_w(0.0).grow(1.0).shrink().child(name));
    let head = head.child(copy_button(draw, format!("{key}:copy"), Message::CodeCopy, code));

    let frame = col().w_full().radius(radius::LG).clip_rounded(radius::LG).role("code");
    let frame = outlined(frame.fill(palette.code_background.color()), palette.border_faint).padding(1.0);
    frame.child(head).child(lines(draw, key, code, language, 1.65))
}

/// The lines of `code` in their colours, `leading` times as high as its letters.
fn lines(draw: &Draw<'_>, key: &str, code: &str, language: &str, leading: f32) -> El {
    let palette = draw.palette();
    let size = draw.theme.typography.caption;
    let colours: Rc<[ColorSpan]> = tokens(code, language)
        .into_iter()
        .map(|(place, token)| ColorSpan::new(place.start as u32, place.end as u32, token.ink(palette).color()))
        .collect();
    let style = draw.theme.typography.code(size).lh(size * leading).features(LETTERS);
    let lines = text(code).font(style).color(palette.text_primary.color()).nowrap().by_line();
    let lines = lines.color_spans_shared(colours).span_styles(tabs(code, style, TAB));
    let lines = lines.selectable(true).copy_breaks(2, 2);
    let scroller = col().key(format!("{key}:lines")).w_full().scroll_x();
    scroller.child(col().items_start().px(12.0).py(10.0).child(lines))
}

/// The room of every tab in `code` beyond that of a space: it goes on to the next stop, one every `columns`,
/// and to the one after it where that is less than half a column away.
pub(crate) fn tabs(code: &str, style: TextStyle, columns: f32) -> Vec<SpanStyle> {
    let mut tabs = Vec::new();
    if !code.contains('\t') {
        return tabs;
    }
    let column = advance(" ", style);
    let stop = columns * column;
    let mut start = 0;
    for line in code.split('\n') {
        let mut from = 0;
        let mut x = 0.0;
        for (at, _) in line.match_indices('\t') {
            x += advance(&line[from..at], style);
            let next = (((x + column / 2.0) / stop).floor() + 1.0) * stop;
            tabs.push(SpanStyle::new(start + at, start + at + 1).letter_spacing(next - x - column));
            (from, x) = (at + 1, next);
        }
        start += line.len() + 1;
    }
    tabs
}

/// The button that puts `words` on the clipboard, and says so for a moment. When the clipboard does not take
/// them it says nothing.
pub(super) fn copy_button(draw: &Draw<'_>, key: String, label: Message, words: &str) -> El {
    let digest = digest_of(words);
    let is_copied = draw.memory.is_copied(&key, digest);
    let copy = {
        let (memory, key, words) = (draw.memory.clone(), key.clone(), words.to_owned());
        TxHandler::any(move |tx| {
            let (memory, key) = (memory.clone(), key.clone());
            tx.copy_then_erased(words.clone(), move |_, result, tx| {
                if result.is_ok() {
                    memory.copied(&key, Some(digest));
                    tx.animated();
                }
            });
        })
    };
    let (name, label) = if is_copied { (IconName::Check, Message::CommonCopied) } else { (IconName::Copy, label) };
    let button = IconButton::new(key.clone(), name, label).sm().drawn(draw, Some(copy));

    // Nothing to see: it fades when the button says that it copied, and once it has the button stops.
    let forget = |memory: &super::Memory| {
        let (memory, key) = (memory.clone(), key.clone());
        move || memory.copied(&key, None)
    };
    let (faded, gone) = (forget(&draw.memory), forget(&draw.memory));
    let clock = el().size(0.0, 0.0).a11y_hidden().animated_changes().opacity(if is_copied { 0.0 } else { 1.0 });
    let clock =
        clock.on_anim_complete_handler(move |_, _, _, _| faded()).on_unmount_handler(TxHandler::any(move |_| gone()));
    let clock = if is_copied {
        clock.opacity_motion(Curve::tween(0.01, Easing::LINEAR).delay(COPIED_FOR).completion(1))
    } else {
        clock
    };
    row().child(button).child(clock)
}

fn digest_of(words: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    words.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Typography;

    #[test]
    fn a_tab_goes_on_to_the_next_stop() {
        let style = Typography::for_font_size(14).code(12.0);
        let column = advance(" ", style);
        // How many columns wide each tab is.
        let widths = |code: &str| {
            let tabs = tabs(code, style, TAB);
            let width = |tab: &SpanStyle| (1.0 + tab.span_letter_spacing().unwrap_or_default() / column).round();
            tabs.iter().map(|tab| (tab.range(), width(tab))).collect::<Vec<_>>()
        };
        assert_eq!(widths("no tab"), []);
        assert_eq!(widths("\t\ta\n\tb"), [(0..1, 8.0), (1..2, 8.0), (4..5, 8.0)]);
        assert_eq!(widths("ab\tc\td"), [(2..3, 6.0), (4..5, 7.0)]);
        assert_eq!(widths("1234567\t\n12345678\t"), [(7..8, 1.0), (17..18, 8.0)]);
        // A Chinese letter is as wide as the text is high, not as two columns.
        assert_eq!(widths("\u{4e2d}\t"), [(3..4, (8.0 - 12.0 / column).round())]);
    }
}
