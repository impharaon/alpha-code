//! Word, Excel and PowerPoint documents: XML parts in a ZIP archive that name each other through
//! relationships (ECMA-376).

use std::collections::BTreeMap;

use super::Output;
use super::xml::{Event, Xml};
use super::zip::Archive;
use crate::office::OfficeAdvisory;

/// The end of the relationship type that leads to a document's main part.
const MAIN_PART: &str = "/officeDocument";

struct Parts<'a> {
    archive: Archive<'a>,
}

impl<'a> Parts<'a> {
    fn open(source: &'a [u8], output: &mut Output<'_>) -> Option<Self> {
        let archive = Archive::open(source)?;
        for name in archive.names() {
            if name.ends_with("/vbaProject.bin") {
                output.advise(OfficeAdvisory::MacrosIgnored);
            }
            if ["/media/", "/embeddings/", "/charts/"].iter().any(|folder| name.contains(folder)) {
                output.advise(OfficeAdvisory::EmbeddedContentOmitted);
            }
        }
        Some(Self { archive })
    }

    fn text(&self, name: &str, output: &mut Output<'_>) -> Option<String> {
        let unpacked = self.archive.part(name, output.unpack_room, output.cancel)?;
        let bytes = output.unpacked(unpacked);
        // A part that was cut may end inside a character.
        Some(String::from_utf8(bytes).unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned()))
    }

    /// What `part` refers to: the path and the type of each relationship, by its id. A target
    /// outside the archive leads nowhere.
    fn related(&self, part: &str, output: &mut Output<'_>) -> BTreeMap<String, (String, String)> {
        let (folder, file) = part.rsplit_once('/').unwrap_or(("", part));
        let relationships = [folder, "_rels", &format!("{file}.rels")].join("/");
        let Some(xml) = self.text(relationships.trim_start_matches('/'), output) else { return BTreeMap::new() };
        let mut found = BTreeMap::new();
        for event in Xml::new(&xml) {
            let Event::Open(tag) = event else { continue };
            let (Some(id), Some(target)) = (tag.plain("Id"), tag.plain("Target")) else { continue };
            if tag.plain("TargetMode").is_none_or(|mode| mode != "External") {
                found.insert(id, (resolved(folder, &target), tag.plain("Type").unwrap_or_default()));
            }
        }
        found
    }

    /// The path of the document's main part; `usual` when the archive names none.
    fn main(&self, usual: &str, output: &mut Output<'_>) -> String {
        let named = self.related("", output).into_values().find(|(_, kind)| kind.ends_with(MAIN_PART));
        named.map_or_else(|| usual.to_owned(), |(path, _)| path)
    }
}

/// The part `target` names from a part in `folder`.
fn resolved(folder: &str, target: &str) -> String {
    let start = if target.starts_with('/') { "" } else { folder };
    let mut path: Vec<&str> = Vec::new();
    for name in start.split('/').chain(target.split('/')) {
        match name {
            "" | "." => {}
            ".." => drop(path.pop()),
            name => path.push(name),
        }
    }
    path.join("/")
}

/// Running text: paragraphs on lines of their own, the cells of a table row on one line.
#[derive(Default)]
struct Flow {
    text: String,
    /// The table cells that are open, one inside the other.
    cells: usize,
}

impl Flow {
    /// Takes the end of an element that lays text out.
    fn close(&mut self, name: &str) {
        match name {
            "p" => self.text.push(if self.cells > 0 { ' ' } else { '\n' }),
            "tc" => {
                self.cells = self.cells.saturating_sub(1);
                self.text.truncate(self.text.trim_end_matches(' ').len());
                self.text.push(if self.cells > 0 { ' ' } else { '\t' });
            }
            "tr" if self.cells == 0 => self.text.push('\n'),
            _ => {}
        }
    }
}

pub(super) fn docx(source: &[u8], output: &mut Output<'_>) -> Option<()> {
    let parts = Parts::open(source, output)?;
    let main = parts.main("word/document.xml", output);
    let xml = parts.text(&main, output)?;
    let (mut flow, mut is_document, mut is_text) = (Flow::default(), false, false);
    let mut events = Xml::new(&xml);
    while let Some(event) = events.next() {
        match event {
            Event::Open(tag) => match tag.name {
                "document" => is_document = true,
                // The same content for readers that do not know the first choice, and how a
                // paragraph looks, which defines tabs of its own.
                "Fallback" | "pPr" => events.pass(tag.name),
                "t" => is_text = true,
                "tab" => flow.text.push('\t'),
                "noBreakHyphen" => flow.text.push('-'),
                "cr" => flow.text.push('\n'),
                "tc" => flow.cells += 1,
                // Where Word broke the page when it saved; right after a break of the author's own
                // it is the same one.
                "lastRenderedPageBreak" if flow.text.trim().is_empty() => flow.text.clear(),
                "br" if tag.plain("type").or_else(|| tag.prefixed("type")).as_deref() != Some("page") => {
                    flow.text.push('\n');
                }
                "br" | "lastRenderedPageBreak" => {
                    if !output.has_room_for_page() {
                        return Some(());
                    }
                    output.push(None, &std::mem::take(&mut flow.text));
                }
                _ => {}
            },
            Event::Close("t") => is_text = false,
            Event::Close(name) => flow.close(name),
            Event::Text(text) if is_text => flow.text.push_str(&text),
            Event::Text(_) => {}
        }
        if !output.goes_on(&flow.text) {
            break;
        }
    }
    let is_rest = !flow.text.trim().is_empty() || output.pages.is_empty();
    if is_document && is_rest && output.has_room_for_page() {
        output.push(None, &flow.text);
    }
    is_document.then_some(())
}

/// The strings the cells of a workbook share, as one text and where each ends.
#[derive(Default)]
struct SharedStrings {
    text: String,
    ends: Vec<u32>,
}

impl SharedStrings {
    fn read(xml: &str) -> Self {
        let (mut strings, mut is_text) = (Self::default(), false);
        let mut events = Xml::new(xml);
        while let Some(event) = events.next() {
            match event {
                // How a word is pronounced is not part of it.
                Event::Open(tag) if tag.name == "rPh" => events.pass("rPh"),
                Event::Open(tag) => is_text = tag.name == "t",
                Event::Close("si") => strings.ends.push(super::count(strings.text.len())),
                Event::Close(_) => is_text = false,
                Event::Text(text) if is_text => strings.text.push_str(&text),
                Event::Text(_) => {}
            }
        }
        strings
    }

    fn get(&self, index: &str) -> Option<&str> {
        let index: usize = index.trim().parse().ok()?;
        let end = |index: usize| self.ends.get(index).and_then(|end| usize::try_from(*end).ok());
        let start = index.checked_sub(1).map_or(Some(0), end)?;
        self.text.get(start..end(index)?)
    }
}

pub(super) fn xlsx(source: &[u8], output: &mut Output<'_>) -> Option<()> {
    let parts = Parts::open(source, output)?;
    let main = parts.main("xl/workbook.xml", output);
    let xml = parts.text(&main, output)?;
    let related = parts.related(&main, output);
    let (mut is_workbook, mut sheets) = (false, Vec::new());
    for event in Xml::new(&xml) {
        let Event::Open(tag) = event else { continue };
        is_workbook |= tag.name == "workbook";
        if tag.name == "sheet"
            && let Some((path, _)) = tag.prefixed("id").and_then(|id| related.get(&id))
        {
            sheets.push((tag.plain("name"), path));
        }
    }
    let shared = related.values().find(|(_, kind)| kind.ends_with("/sharedStrings"));
    let shared = shared.and_then(|(path, _)| parts.text(path, output));
    let strings = shared.map(|xml| SharedStrings::read(&xml)).unwrap_or_default();
    for (name, path) in sheets {
        if output.cancel.is_cancelled() || !output.has_room_for_page() {
            break;
        }
        let xml = parts.text(path, output).unwrap_or_default();
        let text = sheet(&xml, &strings, output);
        output.push(name, &text);
    }
    is_workbook.then_some(())
}

/// The zero-based column of a cell reference such as `AB12`.
fn column(reference: &str) -> Option<usize> {
    let letters = reference.bytes().take_while(u8::is_ascii_alphabetic);
    let number = letters.map(|letter| usize::from(letter.to_ascii_uppercase() - b'A') + 1);
    // Three letters name the last column there is.
    number.take(3).fold(0, |column, letter| column * 26 + letter).checked_sub(1)
}

/// The cells of a worksheet: a row on a line, a tab from one column to the next, and an empty line
/// for rows that are left out.
fn sheet(xml: &str, strings: &SharedStrings, output: &Output<'_>) -> String {
    let mut text = String::new();
    let (mut kind, mut value, mut is_value) = (String::new(), String::new(), false);
    // The column the next cell stands in without a reference, and the one the line has reached.
    let (mut next, mut reached) = (0, 0);
    let mut last_row = 0_u32;
    let mut events = Xml::new(xml);
    while let Some(event) = events.next() {
        match event {
            Event::Open(tag) => match tag.name {
                "row" => {
                    let row = tag.plain("r").and_then(|row| row.parse().ok()).unwrap_or(last_row.saturating_add(1));
                    if last_row > 0 && row > last_row.saturating_add(1) {
                        text.push('\n');
                    }
                    (last_row, next, reached) = (row, 0, 0);
                }
                "c" => {
                    kind = tag.plain("t").unwrap_or_default();
                    next = tag.plain("r").as_deref().and_then(column).unwrap_or(next);
                    value.clear();
                }
                "rPh" => events.pass("rPh"),
                "v" | "t" => is_value = true,
                _ => {}
            },
            Event::Close("v" | "t") => is_value = false,
            Event::Close("c") => {
                let shown = match (kind.as_str(), value.as_str()) {
                    ("s", index) => strings.get(index).unwrap_or_default(),
                    ("b", "0") => "FALSE",
                    ("b", "1") => "TRUE",
                    (_, value) => value,
                };
                if !shown.is_empty() {
                    text.extend(std::iter::repeat_n('\t', next.saturating_sub(reached)));
                    reached = reached.max(next);
                    // A cell keeps to its line.
                    text.extend(shown.chars().map(|letter| if letter == '\n' { ' ' } else { letter }));
                }
                next += 1;
            }
            Event::Close("row") => text.push('\n'),
            Event::Close(_) => {}
            Event::Text(part) if is_value => value.push_str(&part),
            Event::Text(_) => {}
        }
        if !output.goes_on(&text) {
            break;
        }
    }
    text
}

pub(super) fn pptx(source: &[u8], output: &mut Output<'_>) -> Option<()> {
    let parts = Parts::open(source, output)?;
    let main = parts.main("ppt/presentation.xml", output);
    let xml = parts.text(&main, output)?;
    let related = parts.related(&main, output);
    let (mut is_presentation, mut slides) = (false, Vec::new());
    for event in Xml::new(&xml) {
        let Event::Open(tag) = event else { continue };
        is_presentation |= tag.name == "presentation";
        if tag.name == "sldId"
            && let Some((path, _)) = tag.prefixed("id").and_then(|id| related.get(&id))
        {
            slides.push(path);
        }
    }
    for path in slides {
        if output.cancel.is_cancelled() || !output.has_room_for_page() {
            break;
        }
        let xml = parts.text(path, output).unwrap_or_default();
        let (title, text) = slide(&xml, output);
        output.push(title, &text);
    }
    is_presentation.then_some(())
}

/// The title of a slide and the text of everything else on it.
fn slide(xml: &str, output: &Output<'_>) -> (Option<String>, String) {
    let (mut flow, mut title, mut is_text) = (Flow::default(), None, false);
    // Where the text of the open shape starts, and whether it is the slide's title.
    let (mut shape, mut is_title) = (0, false);
    let mut events = Xml::new(xml);
    while let Some(event) = events.next() {
        match event {
            Event::Open(tag) => match tag.name {
                "Fallback" => events.pass("Fallback"),
                "sp" => (shape, is_title) = (flow.text.len(), false),
                "ph" => is_title = tag.plain("type").is_some_and(|kind| matches!(kind.as_str(), "title" | "ctrTitle")),
                "t" => is_text = true,
                "br" => flow.text.push('\n'),
                "tc" => flow.cells += 1,
                _ => {}
            },
            Event::Close("t") => is_text = false,
            Event::Close("sp") if std::mem::take(&mut is_title) && title.is_none() => {
                title = Some(flow.text.split_off(shape.min(flow.text.len())));
            }
            Event::Close(name) => flow.close(name),
            Event::Text(text) if is_text => flow.text.push_str(&text),
            Event::Text(_) => {}
        }
        if !output.goes_on(&flow.text) {
            break;
        }
    }
    (title, flow.text)
}
