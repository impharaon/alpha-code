//! What the codes of a PDF font mean, and how wide their glyphs are.

use std::collections::BTreeMap;
use std::rc::Rc;

use super::super::Output;
use super::Document;
use super::value::{Map, Reader, Value};

/// Values kept of one section of a character map, entries kept of all, and bytes of what one code
/// means: a map has sections of a hundred entries, at most one entry for every code of two bytes, and
/// a code means a few letters.
const MAX_SECTION_VALUES: usize = 200_000;
const MAX_MEANINGS: usize = 0x1_0000;
const MAX_MEANING_BYTES: usize = 512;
/// The width of a glyph, in thousandths of the font size, when the font does not say.
const USUAL_WIDTH: f64 = 500.0;

/// The upper halves of the two encodings simple fonts name, code 0x80 first (ISO 32000-1, annex D).
const WINDOWS: &str = "€\u{fffd}‚ƒ„…†‡ˆ‰Š‹Œ\u{fffd}Ž\u{fffd}\u{fffd}‘’“”•–—˜™š›œ\u{fffd}žŸ";
const MACINTOSH: &str = "ÄÅÇÉÑÖÜáàâäãåçéèêëíìîïñóòôöõúùûü†°¢£§•¶ß®©™´¨≠ÆØ∞±≤≥¥µ∂∑∏π∫ªºΩæø¿¡¬√ƒ≈∆«»…\u{a0}ÀÃÕŒœ–—“”‘’÷◊ÿŸ⁄€‹›ﬁﬂ‡·‚„‰ÂÊÁËÈÍÎÏÌÓÔ\u{f8ff}ÒÚÛÙıˆ˜¯˘˙˚¸˝˛ˇ";

/// The names fonts give the characters from a code on, one after another (Adobe Glyph List).
const GLYPH_NAMES: [(u32, &str); 5] = [
    (
        0x20,
        "space exclam quotedbl numbersign dollar percent ampersand quotesingle parenleft parenright asterisk plus \
         comma hyphen period slash zero one two three four five six seven eight nine colon semicolon less equal \
         greater question at",
    ),
    (0x5b, "bracketleft backslash bracketright asciicircum underscore grave"),
    (0x7b, "braceleft bar braceright asciitilde"),
    (
        0xa1,
        "exclamdown cent sterling currency yen brokenbar section dieresis copyright ordfeminine guillemotleft \
         logicalnot sfthyphen registered macron degree plusminus twosuperior threesuperior acute mu paragraph \
         periodcentered cedilla onesuperior ordmasculine guillemotright onequarter onehalf threequarters questiondown \
         Agrave Aacute Acircumflex Atilde Adieresis Aring AE Ccedilla Egrave Eacute Ecircumflex Edieresis Igrave \
         Iacute Icircumflex Idieresis Eth Ntilde Ograve Oacute Ocircumflex Otilde Odieresis multiply Oslash Ugrave \
         Uacute Ucircumflex Udieresis Yacute Thorn germandbls agrave aacute acircumflex atilde adieresis aring ae \
         ccedilla egrave eacute ecircumflex edieresis igrave iacute icircumflex idieresis eth ntilde ograve oacute \
         ocircumflex otilde odieresis divide oslash ugrave uacute ucircumflex udieresis yacute thorn ydieresis",
    ),
    (0xfb00, "ff fi fl ffi ffl"),
];
const OTHER_GLYPH_NAMES: [(&str, char); 24] = [
    ("quoteleft", '‘'),
    ("quoteright", '’'),
    ("quotedblleft", '“'),
    ("quotedblright", '”'),
    ("quotesinglbase", '‚'),
    ("quotedblbase", '„'),
    ("guilsinglleft", '‹'),
    ("guilsinglright", '›'),
    ("endash", '–'),
    ("emdash", '—'),
    ("minus", '−'),
    ("bullet", '•'),
    ("ellipsis", '…'),
    ("dagger", '†'),
    ("daggerdbl", '‡'),
    ("perthousand", '‰'),
    ("trademark", '™'),
    ("Euro", '€'),
    ("dotlessi", 'ı'),
    ("OE", 'Œ'),
    ("oe", 'œ'),
    ("Scaron", 'Š'),
    ("scaron", 'š'),
    ("Lslash", 'Ł'),
];

/// Something about every code of a range, by the first code: the last one and what it is.
type Ranges<T> = BTreeMap<u32, (u32, T)>;

fn of_code<T>(ranges: &Ranges<T>, code: u32) -> Option<(u32, &T)> {
    let (first, (last, value)) = ranges.range(..=code).next_back()?;
    (code <= *last).then_some((code - first, value))
}

pub(super) struct Font {
    /// Codes of two bytes, as composite fonts have them.
    pub(super) is_wide: bool,
    /// The text of codes; along a range, its last character counts up.
    meanings: Ranges<String>,
    /// What the codes stand for that have no meaning of their own.
    otherwise: Codes,
    widths: Ranges<f64>,
    usual_width: f64,
    /// The size of a glyph's unit.
    scale: f64,
}

/// An encoding known by name.
enum Codes {
    Windows,
    Macintosh,
    Unicode,
    Unknown,
}

fn code(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0, |code, byte| code << 8 | u32::from(*byte))
}

/// Text in big-endian UTF-16.
fn utf16(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes.as_chunks().0.iter().map(|unit| u16::from_be_bytes(*unit)).collect();
    String::from_utf16_lossy(&units)
}

fn upper_half(table: &str, code: u32) -> Option<char> {
    let index = usize::try_from(code.checked_sub(0x80)?).ok()?;
    table.chars().nth(index).filter(|letter| *letter != char::REPLACEMENT_CHARACTER)
}

/// A character of the encoding Windows uses for western European text.
fn windows(code: u32) -> Option<char> {
    if (0x80..0xa0).contains(&code) { upper_half(WINDOWS, code) } else { char::from_u32(code) }
}

/// A string of the document itself rather than of a font (ISO 32000-1, 7.9.2.2).
pub(super) fn document_text(bytes: &[u8]) -> String {
    match bytes.strip_prefix(b"\xfe\xff") {
        Some(text) => utf16(text),
        None => bytes.iter().filter_map(|byte| windows(u32::from(*byte))).collect(),
    }
}

fn glyph(name: &str) -> Option<char> {
    // A suffix after a dot tells the shapes of one character apart.
    let name = name.split('.').next().filter(|name| !name.is_empty())?;
    let mut letters = name.chars();
    if let (Some(letter), None) = (letters.next(), letters.next()) {
        return Some(letter);
    }
    for (first, names) in GLYPH_NAMES {
        if let Some((code, _)) = (first..).zip(names.split_whitespace()).find(|(_, known)| *known == name) {
            return char::from_u32(code);
        }
    }
    if let Some((_, letter)) = OTHER_GLYPH_NAMES.iter().find(|(known, _)| *known == name) {
        return Some(*letter);
    }
    let code = name.strip_prefix("uni").or_else(|| name.strip_prefix('u')).filter(|code| code.len() >= 4)?;
    char::from_u32(u32::from_str_radix(code, 16).ok()?)
}

/// What a `ToUnicode` character map says its codes mean.
fn meanings(map: &[u8]) -> Ranges<String> {
    let mut meanings = Ranges::new();
    let mut section: Vec<Value> = Vec::new();
    let mut reader = Reader::new(map, 0);
    let utf16 = |text: &[u8]| utf16(text.get(..MAX_MEANING_BYTES).unwrap_or(text));
    while let Some(value) = reader.value().filter(|_| meanings.len() < MAX_MEANINGS) {
        let Value::Word(word) = value else {
            if section.len() < MAX_SECTION_VALUES {
                section.push(value);
            }
            continue;
        };
        for entry in section.chunks(if word == "endbfrange" { 3 } else { 2 }) {
            match (word.as_str(), entry) {
                ("endbfchar", [Value::Bytes(from), Value::Bytes(text)]) => {
                    meanings.insert(code(from), (code(from), utf16(text)));
                }
                ("endbfrange", [Value::Bytes(from), Value::Bytes(to), Value::Bytes(text)]) => {
                    meanings.insert(code(from), (code(to), utf16(text)));
                }
                ("endbfrange", [Value::Bytes(from), Value::Bytes(_), Value::List(texts)]) => {
                    for (code, text) in (code(from)..).zip(texts.iter()) {
                        if let Value::Bytes(text) = text {
                            meanings.insert(code, (code, utf16(text)));
                        }
                    }
                }
                _ => {}
            }
        }
        section.clear();
    }
    meanings
}

impl Font {
    pub(super) fn read(document: &Document<'_>, font: &Map, output: &mut Output<'_>) -> Self {
        let subtype = document.field(font, "Subtype");
        let is_wide = subtype.as_ref().and_then(Value::name) == Some("Type0");
        let encoding = document.field(font, "Encoding");
        let (named, differences) = match &encoding {
            Some(Value::Name(name)) => (Some(name.clone()), Rc::default()),
            Some(Value::Map(map)) => {
                let base = document.field(map, "BaseEncoding");
                (base.as_ref().and_then(Value::name).map(str::to_owned), document.list(map, "Differences"))
            }
            _ => (None, Rc::default()),
        };
        let otherwise = match named.as_deref() {
            Some(name) if name.starts_with("Uni") && (name.contains("UCS2") || name.contains("UTF16")) => {
                Codes::Unicode
            }
            _ if is_wide => Codes::Unknown,
            Some("MacRomanEncoding") => Codes::Macintosh,
            _ => Codes::Windows,
        };
        let map = font.get("ToUnicode").and_then(|map| document.stream(map, output));
        let mut meanings = map.map(|map| meanings(&map)).unwrap_or_default();
        let mut next = 0;
        for difference in differences.iter() {
            match difference {
                Value::Name(name) => {
                    if of_code(&meanings, next).is_none() {
                        meanings.insert(next, (next, glyph(name).map(String::from).unwrap_or_default()));
                    }
                    next = next.saturating_add(1);
                }
                first => next = first.whole().unwrap_or(next),
            }
        }
        let (widths, usual_width) = if is_wide { wide_widths(document, font) } else { simple_widths(document, font) };
        // Only a font drawn by content streams has units of its own.
        let own_unit = document.list(font, "FontMatrix").first().and_then(Value::number);
        Self { is_wide, meanings, otherwise, widths, usual_width, scale: own_unit.unwrap_or(0.001) }
    }

    /// The width of `code`'s glyph for a font size of one.
    pub(super) fn width(&self, code: u32) -> f64 {
        of_code(&self.widths, code).map_or(self.usual_width, |(_, width)| *width) * self.scale
    }

    /// Adds what `code` says to `text`; false when the document does not tell.
    pub(super) fn say(&self, code: u32, text: &mut String) -> bool {
        if let Some((offset, meaning)) = of_code(&self.meanings, code) {
            let last = meaning.chars().next_back();
            let counted = last.and_then(|last| char::from_u32(u32::from(last).checked_add(offset)?));
            text.push_str(meaning.strip_suffix(|_: char| true).unwrap_or_default());
            text.extend(counted);
            return counted.is_some();
        }
        let letter = match self.otherwise {
            Codes::Windows => windows(code),
            Codes::Macintosh => upper_half(MACINTOSH, code).or_else(|| char::from_u32(code)),
            Codes::Unicode => char::from_u32(code),
            Codes::Unknown => None,
        };
        text.extend(letter);
        letter.is_some()
    }
}

fn simple_widths(document: &Document<'_>, font: &Map) -> (Ranges<f64>, f64) {
    let first = document.field(font, "FirstChar").as_ref().and_then(Value::whole).unwrap_or_default();
    let widths = document.list(font, "Widths");
    let widths = (first..).zip(widths.iter()).filter_map(|(code, width)| Some((code, (code, width.number()?))));
    (widths.collect(), USUAL_WIDTH)
}

/// Widths of a composite font: `first [width …]` and `first last width` in any order.
fn wide_widths(document: &Document<'_>, font: &Map) -> (Ranges<f64>, f64) {
    let descendant = document.list(font, "DescendantFonts").first().and_then(|font| document.resolved(font));
    let Some(Value::Map(descendant)) = descendant else { return (Ranges::new(), 1000.0) };
    let mut widths = Ranges::new();
    let listed = document.list(&descendant, "W");
    let mut listed = listed.iter();
    while let (Some(first), Some(second)) = (listed.next(), listed.next()) {
        let Some(first) = first.whole() else { break };
        match document.resolved(second) {
            Some(Value::List(each)) => {
                let each = (first..).zip(each.iter());
                widths.extend(each.filter_map(|(code, width)| Some((code, (code, width.number()?)))));
            }
            Some(last) => {
                let (Some(last), Some(width)) = (last.whole(), listed.next().and_then(Value::number)) else {
                    break;
                };
                widths.insert(first, (last, width));
            }
            None => break,
        }
    }
    let usual = document.field(&descendant, "DW").as_ref().and_then(Value::number);
    (widths, usual.unwrap_or(1000.0))
}
