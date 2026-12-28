//! Formulas in an answer: what is asked of who draws them, and how that stands in the text. As long as
//! nothing is drawn of one, its source stands there.

use std::ops::Range;
use std::sync::Arc;

use rune::{El, InlineImage, Pixels, TextStyle, col, rich, row};

use super::blocks::Page;
use super::parse::{Formula, Words};
use super::reason::Reason;
use super::{LETTERS, WIDEST};
use crate::components::code::code_block;
use crate::components::draw::Picture;
use crate::components::drawings::{Drawing, DrawingKind, DrawingState, Drawn};
use crate::i18n::Message;
use crate::render::raster_pixels;
use crate::theme::ColorMode;

/// The size of a formula between words and of one on its own lines, in sizes of the text (`.ui-math`,
/// `.ui-math-block`).
const IN_LINE: f32 = 15.0 / 14.0;
const APART: f32 = 18.0 / 14.0;
/// The room around one on its own lines, besides a line of its size above and under it.
const ROOM: f32 = 12.0;

/// Stands before the space at the end of a line in the source of a formula, whose picture is in one line. What is
/// copied has a line there again.
pub(crate) const LINE_END: &str = "\u{2064}";

/// What stands in the place of the formulas between some words.
#[derive(Default)]
pub(super) struct Set {
    pub drawn: Vec<(Range<usize>, Drawn)>,
    /// Those with a mistake.
    pub broken: Vec<Range<usize>>,
}

/// What is wrong with a formula that can be told without drawing it (`parseMath` of the released client).
fn fault(tex: &str) -> Option<Reason> {
    if tex.trim().is_empty() {
        return Some(Reason::new(Message::AnswerFormulaEmpty));
    }
    let mut depth = 0_usize;
    let mut letters = tex.chars();
    while let Some(letter) = letters.next() {
        match letter {
            '\\' => drop(letters.next()),
            '{' => depth += 1,
            '}' if depth == 0 => return Some(Reason::new(Message::AnswerFormulaClosed)),
            '}' => depth -= 1,
            _ => {}
        }
    }
    (depth > 0).then(|| Reason::new(Message::AnswerFormulaOpen))
}

/// The pixels of `drawn`, and nothing to see while they are away.
fn pixels(drawn: &Drawn) -> Pixels {
    match &drawn.picture {
        Some(Picture { width, height, rgba }) => raster_pixels(*width, *height, rgba),
        None => Pixels::from_shared(1, 1, Arc::new([0; 4])),
    }
}

/// `drawn` between words, in the place of a formula. A reader hears `source`.
pub(super) fn image(drawn: &Drawn, source: &str) -> InlineImage {
    let Drawn { width, height, ascent, margin, .. } = *drawn;
    let margin = if drawn.picture.is_some() { margin } else { 0.0 };
    InlineImage::new(pixels(drawn), width, ascent, height - ascent).bleed(margin).label(source)
}

impl Page<'_> {
    /// What there is of `source` drawn as `kind`; `None` where nobody draws. A formula has letters of this `size`,
    /// and the drawing is so many hundredths as large as it is.
    fn found(&self, kind: DrawingKind, source: &str, size: f32, width: Option<f32>, zoom: u16) -> Option<DrawingState> {
        let is_diagram = kind == DrawingKind::Diagram;
        let [red, green, blue, _] = self.ink().packed().to_be_bytes();
        let scale = u32::from(self.draw.memory.density()) * u32::from(zoom) / 100;
        let drawing = Drawing {
            kind,
            source: Arc::from(source),
            size: (size * 100.0).round() as u16,
            ink: if is_diagram { [0; 3] } else { [red, green, blue] },
            is_dark: is_diagram && self.draw.theme.mode == ColorMode::Dark,
            width: width.map(|width| width.max(1.0) as u16),
            scale: u16::try_from(scale).unwrap_or(u16::MAX),
        };
        let state = self.draw.memory.find(&drawing)?;
        self.asked.borrow_mut().push(drawing);
        Some(state)
    }

    /// The formula `tex`, no wider than `room` if that can be. `None` says that its source stands there.
    fn formula(&self, tex: &str, is_apart: bool, room: Option<f32>) -> Option<Result<Drawn, Reason>> {
        if let Some(fault) = fault(tex) {
            return Some(Err(fault));
        }
        let (kind, size) = match is_apart {
            true => (DrawingKind::Apart, self.em() * APART),
            false => (DrawingKind::Line, self.em() * IN_LINE),
        };
        // The number of one stands at the edge of its place.
        let at_edge = room.filter(|_| is_apart && tex.contains("\\tag"));
        let drawn = match self.found(kind, tex, size, at_edge, 100)? {
            DrawingState::Drawn(drawn) => drawn,
            DrawingState::Refused(said) => {
                let said = said.strip_prefix("KaTeX parse error:").unwrap_or(&said).trim_start();
                return Some(Err(Reason::at(Message::AnswerFormulaWrong, 0, said)));
            }
            DrawingState::Awaited | DrawingState::Lost | DrawingState::Unloaded => return None,
        };
        let is_wide = |room: &f32| !is_apart && drawn.width > *room;
        let in_lines = room.filter(is_wide).and_then(|room| match self.found(kind, tex, size, Some(room), 100) {
            Some(DrawingState::Drawn(drawn)) => Some(drawn),
            _ => None,
        });
        Some(Ok(in_lines.unwrap_or(drawn)))
    }

    /// What is there of the formulas in `words`, in a place that is `room` wide.
    pub(super) fn formulas(&self, words: &Words, room: Option<f32>) -> Set {
        let mut set = Set::default();
        for Formula { place, tex, is_apart } in &words.formulas {
            match self.formula(tex, *is_apart, room) {
                Some(Ok(drawn)) => set.drawn.push((place.clone(), drawn)),
                Some(Err(_)) => set.broken.push(place.clone()),
                None => {}
            }
        }
        set
    }

    /// The formula `tex` on lines of its own, in the middle; one that is wider than the text scrolls. `source` is
    /// how it was written. `instead` is there as long as it is not, or says what is wrong with it.
    pub(super) fn formula_apart(
        &self,
        key: &str,
        source: &str,
        tex: &str,
        instead: impl FnOnce(Option<&Reason>) -> El,
    ) -> El {
        let known = self.draw.memory.width_of(key);
        let room = if known > 0.0 { known } else { WIDEST } - 2.0 * ROOM;
        let drawn = match self.formula(tex, true, Some(room)) {
            Some(Ok(drawn)) => drawn,
            Some(Err(reason)) => return instead(Some(&reason)),
            None => return instead(None),
        };
        // The picture is in the place of one line, and the source is copied as it was written.
        let line = source.replace('\n', &format!("{LINE_END} "));
        let place = 0..line.len();
        let em = self.em();
        let style = TextStyle::new(em, 400.0).family(self.draw.theme.typography.sans).lh(em).features(LETTERS);
        let words = rich(line, Vec::new()).font(style).nowrap().selectable(true).copy_breaks(2, 2);
        let words = words.inline_image(place, image(&drawn, source));
        let place = row().padding(ROOM).py(ROOM + em * APART).child(words);
        let place = if drawn.width > room { place } else { place.w_full().justify_center() };
        let scroller = col().key(format!("{key}:formula")).w_full().scroll_x().child(place);
        self.draw.measured(key, col().w_full().child(scroller))
    }

    /// The formula in a block of code of its own.
    pub(super) fn formula_block(&self, key: &str, code: &str, language: &str) -> El {
        self.formula_apart(key, code, code, |reason| match reason {
            Some(reason) => self.broken(key, code, Message::AnswerFormulaBroken, reason),
            None => code_block(self.draw, key, code, language, None),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{I18nCatalog, Locale};

    fn said(reason: Option<Reason>) -> Option<String> {
        reason.map(|reason| reason.said(&I18nCatalog::new(Locale::ZhCn)))
    }

    #[test]
    fn braces_that_do_not_match_are_found_without_drawing() {
        for right in ["x", "\\frac{a}{b}", "\\{", "{\\}}", "a\\\\{b}"] {
            assert_eq!(said(fault(right)), None, "{right}");
        }
        for (wrong, why) in [
            (" \n", "公式为空"),
            ("a}", "公式里的右花括号多于左花括号"),
            ("}{", "公式里的右花括号多于左花括号"),
            ("\\frac{a}{b", "公式里的花括号没有配平"),
            ("{\\}", "公式里的花括号没有配平"),
        ] {
            assert_eq!(said(fault(wrong)).as_deref(), Some(why), "{wrong}");
        }
    }
}
