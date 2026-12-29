//! Formulas and diagrams in an answer: what is asked of who draws them, and how that stands in the text. As long as
//! nothing is drawn of one, its source stands there.

use std::ops::Range;
use std::sync::Arc;

use rune::{El, InlineImage, Pixels, SurfaceFit, TextStyle, col, el, rich, row};

use super::blocks::Page;
use super::frame::Frame;
use super::parse::{Formula, Words};
use super::reason::Reason;
use super::{LETTERS, WIDEST};
use crate::Role;
use crate::components::code::code_block;
use crate::components::draw::Picture;
use crate::components::drawings::{Drawing, DrawingKind, DrawingState, Drawn};
use crate::i18n::Message;
use crate::icons::IconName;
use crate::render::{UiIntent, film_pixels, raster_pixels};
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

/// What the released client says for a mistake that Mermaid found (`mermaidErrorText`).
fn diagram_fault(said: &str) -> Reason {
    let lower = said.to_ascii_lowercase();
    let after = lower.split_once("parse error on line ").map(|(_, after)| after);
    let line = after.map(|after| after.chars().take_while(char::is_ascii_digit).collect::<String>());
    if let Some(line) = line.and_then(|line| line.parse().ok()) {
        return Reason::at(Message::AnswerDiagramLine, line, "");
    }
    if lower.contains("no diagram type detected") {
        return Reason::new(Message::AnswerDiagramType);
    }
    let first = said.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default();
    let first = first.strip_suffix([':', '\u{ff1a}']).unwrap_or(first);
    match first.char_indices().nth(157) {
        _ if first.is_empty() => Reason::new(Message::AnswerDiagramWrong),
        Some((end, _)) if first.chars().count() > 160 => {
            Reason::at(Message::AnswerDiagramSyntax, 0, &format!("{}…", &first[..end]))
        }
        _ => Reason::at(Message::AnswerDiagramSyntax, 0, first),
    }
}

/// The pixels of `drawn`, which change by themselves where it moves, and nothing to see while they are away.
pub(super) fn pixels(drawn: &Drawn) -> Pixels {
    match (&drawn.picture, &drawn.film) {
        (Some(still), Some(film)) => film_pixels(film, still),
        (Some(Picture { width, height, rgba }), None) => raster_pixels(*width, *height, rgba),
        (None, _) => Pixels::from_shared(1, 1, Arc::new([0; 4])),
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

    /// The diagram written as `source`, with a button that sends `open`.
    pub(super) fn diagram(&self, key: &str, source: &str, language: &str, open: Option<UiIntent>) -> El {
        let broken = |reason: &Reason| self.broken(key, source, Message::AnswerDiagramBroken, reason);
        if source.trim().is_empty() {
            return broken(&Reason::new(Message::AnswerDiagramEmpty));
        }
        let find = |zoom| self.found(DrawingKind::Diagram, source, 0.0, Some(WIDEST), zoom);
        let drawn = match find(100) {
            Some(DrawingState::Drawn(drawn)) => drawn,
            Some(DrawingState::Refused(said)) => return broken(&diagram_fault(&said)),
            Some(DrawingState::Lost) => return broken(&Reason::new(Message::AnswerDiagramNothing)),
            Some(DrawingState::Unloaded) => return broken(&Reason::new(Message::AnswerDiagramUnloaded)),
            Some(DrawingState::Awaited) | None => {
                return code_block(self.draw, key, source, language, open.map(|open| self.draw.press(open)));
            }
        };
        let title = self.draw.word(Message::AnswerDiagram);
        let frame = Frame { key, icon: IconName::Workflow, title: title.to_owned(), source, save: None, open };
        frame.drawn(self.draw, |width, zoom| {
            let own = drawn.width + 2.0 * drawn.margin;
            let share = (width / own).min(1.0) * zoom;
            // One that is made larger is drawn anew for that, and stays as it is until then.
            let larger = (zoom > 1.0).then(|| find((zoom * 100.0).round() as u16)).flatten();
            let shown = match &larger {
                Some(DrawingState::Drawn(larger)) if larger.picture.is_some() => larger,
                _ => &drawn,
            };
            let picture = el().size(own * share, (drawn.height + 2.0 * drawn.margin) * share).shrink_by(0.0);
            picture.pixels_fit(&pixels(shown), SurfaceFit::Stretch).role(Role::Img.aria()).label(title)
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

    /// The cases of `mermaid.test.ts` of the released client, and the edges of its rule.
    #[test]
    fn a_mistake_in_a_diagram_is_said_in_the_words_of_the_released_client() {
        let long = "x".repeat(161);
        let cut = format!("流程图语法有误:{}…", "x".repeat(157));
        let whole = format!("流程图语法有误:{}", "x".repeat(160));
        for (raw, wanted) in [
            ("Parse error on line 3:\n...A --> B\n---^", "流程图语法有误:第 3 行附近"),
            ("Lexical error. parse ERROR on line 12", "流程图语法有误:第 12 行附近"),
            (
                "No diagram type detected matching given configuration for text: x",
                "流程图语法有误:第一行要写图的类型,例如 flowchart TD",
            ),
            ("\n  Something is odd:\nmore", "流程图语法有误:Something is odd"),
            ("", "流程图语法有误"),
            (&long, &cut),
            (&long[1..], &whole),
        ] {
            assert_eq!(said(Some(diagram_fault(raw))).as_deref(), Some(wanted), "{raw}");
        }
    }
}
