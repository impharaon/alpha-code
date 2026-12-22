//! The text a page's content stream draws, in the order it draws it.
//!
//! A content stream places glyphs and knows neither words nor lines. Both are read off where the
//! next string starts, seen from the end of the last one.

use std::collections::BTreeMap;
use std::rc::Rc;

use super::super::Output;
use super::Document;
use super::font::{Font, document_text};
use super::value::{Map, Reader, Value};
use crate::office::OfficeAdvisory;

/// Graphics states saved at once, marked parts and forms inside one another.
const MAX_SAVED: usize = 256;
const MAX_MARKED: usize = 256;
const MAX_FORMS: usize = 8;
/// Operands kept for one operator; none that matters here takes nearly as many.
const MAX_OPERANDS: usize = 16;

/// Parts of the font size: a gap that separates words, and a step that starts a line.
const WORD_GAP: f64 = 0.15;
const LINE_STEP: f64 = 0.5;

/// How a point moves, as the six numbers of a transformation matrix.
type Matrix = [f64; 6];
const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `first`, then `second`.
fn both([a, b, c, d, x, y]: Matrix, [e, f, g, h, u, v]: Matrix) -> Matrix {
    [a * e + b * g, a * f + b * h, c * e + d * g, c * f + d * h, x * e + y * g + u, x * f + y * h + v]
}

fn moved(x: f64, y: f64, matrix: Matrix) -> Matrix {
    both([1.0, 0.0, 0.0, 1.0, x, y], matrix)
}

fn matrix(values: &[Value]) -> Option<Matrix> {
    let numbers: Vec<f64> = values.iter().filter_map(Value::number).collect();
    numbers.try_into().ok()
}

/// What `q` saves and `Q` restores.
#[derive(Clone)]
struct State {
    page: Matrix,
    font: Option<Rc<Font>>,
    size: f64,
    letter_gap: f64,
    word_gap: f64,
    stretch: f64,
    line_height: f64,
}

/// The end of the last string on the page, and its size there.
#[derive(Clone, Copy)]
struct End {
    x: f64,
    y: f64,
    size: f64,
}

/// A marked part of the content.
enum Marked {
    Plain,
    /// It says this instead of what its glyphs do. `None` once it was said.
    Replaced(Option<String>),
}

/// The fonts read so far, by where the document holds their dictionaries.
pub(super) type Fonts = BTreeMap<*const Map, Rc<Font>>;

pub(super) struct PageText<'d, 'a> {
    document: &'d Document<'a>,
    fonts: &'d mut Fonts,
    pub(super) text: String,
    end: Option<End>,
    marked: Vec<Marked>,
}

impl<'d, 'a> PageText<'d, 'a> {
    pub(super) fn new(document: &'d Document<'a>, fonts: &'d mut Fonts) -> Self {
        Self { document, fonts, text: String::new(), end: None, marked: Vec::new() }
    }

    pub(super) fn read(&mut self, content: &[u8], resources: &Map, output: &mut Output<'_>) {
        let state = State {
            page: IDENTITY,
            font: None,
            size: 0.0,
            letter_gap: 0.0,
            word_gap: 0.0,
            stretch: 1.0,
            line_height: 0.0,
        };
        self.content(content, resources, state, MAX_FORMS, output);
    }

    fn content(&mut self, content: &[u8], resources: &Map, mut state: State, forms: usize, output: &mut Output<'_>) {
        let mut reader = Reader::new(content, 0);
        let (mut saved, mut operands) = (Vec::new(), Vec::new());
        let (mut line, mut at) = (IDENTITY, IDENTITY);
        while let Some(value) = reader.value() {
            let Value::Word(operator) = value else {
                if operands.len() < MAX_OPERANDS {
                    operands.push(value);
                }
                continue;
            };
            if !output.goes_on(&self.text) {
                return;
            }
            if self.marked.len() > MAX_MARKED {
                break;
            }
            let number = |index: usize| operands.get(index).and_then(Value::number).unwrap_or_default();
            match operator.as_str() {
                "q" if saved.len() < MAX_SAVED => saved.push(state.clone()),
                "Q" => state = saved.pop().unwrap_or(state),
                "cm" => state.page = both(matrix(&operands).unwrap_or(IDENTITY), state.page),
                "BT" => (line, at) = (IDENTITY, IDENTITY),
                "Tf" => {
                    state.font =
                        operands.first().and_then(Value::name).and_then(|name| self.font(name, resources, output));
                    state.size = number(1);
                }
                "Tc" => state.letter_gap = number(0),
                "Tw" => state.word_gap = number(0),
                "Tz" => state.stretch = number(0) / 100.0,
                "TL" => state.line_height = number(0),
                "Tm" => {
                    line = matrix(&operands).unwrap_or(line);
                    at = line;
                }
                "Td" | "TD" => {
                    if operator == "TD" {
                        state.line_height = -number(1);
                    }
                    line = moved(number(0), number(1), line);
                    at = line;
                }
                "T*" | "'" | "\"" => {
                    line = moved(0.0, -state.line_height, line);
                    at = line;
                    if operator == "\"" {
                        (state.word_gap, state.letter_gap) = (number(0), number(1));
                    }
                    self.show(operands.last(), &state, &mut at, output);
                }
                "Tj" => self.show(operands.last(), &state, &mut at, output),
                "TJ" => {
                    let parts = if let Some(Value::List(parts)) = operands.last() { parts.as_slice() } else { &[] };
                    for part in parts {
                        match part.number() {
                            Some(back) => at = moved(-back / 1000.0 * state.size * state.stretch, 0.0, at),
                            None => self.show(Some(part), &state, &mut at, output),
                        }
                    }
                }
                "BMC" => self.marked.push(Marked::Plain),
                "BDC" => {
                    let properties = match operands.last() {
                        Some(Value::Map(properties)) => Some(properties.clone()),
                        Some(Value::Name(name)) => {
                            self.document.map(resources, "Properties").and_then(|all| self.document.map(&all, name))
                        }
                        _ => None,
                    };
                    let replaced = properties.and_then(|properties| self.document.field(&properties, "ActualText"));
                    self.marked.push(match replaced {
                        Some(Value::Bytes(text)) => Marked::Replaced(Some(document_text(&text))),
                        _ => Marked::Plain,
                    });
                }
                "EMC" => drop(self.marked.pop()),
                "Do" => {
                    let objects = self.document.map(resources, "XObject").unwrap_or_default();
                    let object = operands.first().and_then(Value::name).and_then(|name| objects.get(name));
                    if let (Some(object), Some(forms)) = (object, forms.checked_sub(1)) {
                        self.object(object, resources, &state, forms, output);
                    }
                }
                "ID" => reader.skip_image(),
                _ => {}
            }
            operands.clear();
        }
        if !reader.is_done() {
            output.advise(OfficeAdvisory::TextOmitted);
        }
    }

    /// Draws a form, which is content of its own, or passes over an image.
    fn object(&mut self, object: &Value, resources: &Map, state: &State, forms: usize, output: &mut Output<'_>) {
        let Some(Value::Map(map)) = self.document.resolved(object) else { return };
        if self.document.field(&map, "Subtype").as_ref().and_then(Value::name) != Some("Form") {
            output.advise(OfficeAdvisory::EmbeddedContentOmitted);
            return;
        }
        let Some(content) = self.document.stream(object, output) else {
            output.advise(OfficeAdvisory::TextOmitted);
            return;
        };
        let own = matrix(&self.document.list(&map, "Matrix")).unwrap_or(IDENTITY);
        let state = State { page: both(own, state.page), ..state.clone() };
        let own = self.document.map(&map, "Resources");
        self.content(&content, own.as_deref().unwrap_or(resources), state, forms, output);
    }

    fn font(&mut self, name: &str, resources: &Map, output: &mut Output<'_>) -> Option<Rc<Font>> {
        let font = self.document.map(&*self.document.map(resources, "Font")?, name)?;
        let known = self.fonts.get(&Rc::as_ptr(&font));
        if let Some(known) = known {
            return Some(Rc::clone(known));
        }
        let read = Rc::new(Font::read(self.document, &font, output));
        self.fonts.insert(Rc::as_ptr(&font), Rc::clone(&read));
        Some(read)
    }

    /// Shows a string at `at` and moves on to its end.
    fn show(&mut self, string: Option<&Value>, state: &State, at: &mut Matrix, output: &mut Output<'_>) {
        let Some(Value::Bytes(codes)) = string else { return };
        let Some(font) = &state.font else {
            output.advise(OfficeAdvisory::TextOmitted);
            return;
        };
        let start = both(*at, state.page);
        let (mut said, mut width, mut is_known) = (String::new(), 0.0, true);
        for code in codes.chunks(if font.is_wide { 2 } else { 1 }) {
            if !output.goes_on(&said) {
                break;
            }
            let gap = if code == b" " { state.word_gap } else { 0.0 };
            let code = code.iter().fold(0, |code, byte| code << 8 | u32::from(*byte));
            width += (font.width(code) * state.size + state.letter_gap + gap) * state.stretch;
            is_known &= font.say(code, &mut said);
        }
        *at = moved(width, 0.0, *at);
        if let Some(Marked::Replaced(text)) =
            self.marked.iter_mut().find(|marked| matches!(marked, Marked::Replaced(_)))
        {
            (said, is_known) = (text.take().unwrap_or_default(), true);
        }
        if !is_known {
            output.advise(OfficeAdvisory::TextOmitted);
        }
        // The direction the string runs in, which need not be along the page.
        let [a, b, _, _, x, y] = start;
        let length = a.hypot(b);
        let size = state.size.abs() * length;
        if let Some(end) = self.end.filter(|_| !said.is_empty()) {
            let (dx, dy) = (x - end.x, y - end.y);
            let (along, across) = ((dx * a + dy * b) / length, (dx * b - dy * a) / length);
            if across.abs() > LINE_STEP * size.max(end.size) || along < -size {
                self.text.push('\n');
            } else if along > WORD_GAP * size && !self.text.ends_with(char::is_whitespace) && !said.starts_with(' ') {
                self.text.push(' ');
            }
        }
        self.text.push_str(&said);
        let [.., x, y] = both(*at, state.page);
        self.end = Some(End { x, y, size });
    }
}
