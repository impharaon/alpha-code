//! Word, Excel and PowerPoint documents: XML parts in a ZIP archive that name each other through
//! relationships (ECMA-376).

use std::collections::{BTreeMap, BTreeSet};

use super::xml::{Event, Xml};
use super::zip::Archive;
use super::{Output, layout};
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
    /// outside the archive leads nowhere. `None` when what says so is there and cannot be read.
    fn related(&self, part: &str, output: &mut Output<'_>) -> Option<BTreeMap<String, (String, String)>> {
        let (folder, file) = part.rsplit_once('/').unwrap_or(("", part));
        let relationships = [folder, "_rels", &format!("{file}.rels")].join("/");
        let relationships = relationships.trim_start_matches('/');
        let mut found = BTreeMap::new();
        let Some(xml) = self.text(relationships, output) else {
            return (!self.archive.has(relationships)).then_some(found);
        };
        for event in Xml::new(&xml) {
            let Event::Open(tag) = event else { continue };
            let (Some(id), Some(target)) = (tag.plain("Id"), tag.plain("Target")) else { continue };
            if tag.plain("TargetMode").is_none_or(|mode| mode != "External") {
                found.insert(id, (resolved(folder, &target), tag.plain("Type").unwrap_or_default()));
            }
        }
        Some(found)
    }

    /// The text of `name`, which has text of the document. One that cannot be read is not an empty one: its text is missing.
    fn page(&self, name: &str, output: &mut Output<'_>) -> String {
        let text = self.text(name, output);
        if text.is_none() {
            output.advise(OfficeAdvisory::TextOmitted);
        }
        text.unwrap_or_default()
    }

    /// The path of the document's main part; `usual` when the archive names none.
    fn main(&self, usual: &str, output: &mut Output<'_>) -> String {
        let mut named = self.related("", output).into_iter().flat_map(BTreeMap::into_values);
        let named = named.find(|(_, kind)| kind.ends_with(MAIN_PART));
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

/// Running text: paragraphs on lines of their own, each table laid out as one.
#[derive(Default)]
struct Flow {
    text: String,
    /// The table cells that are open, one inside the other.
    cells: usize,
    /// Where the rows of the open table start in `text`, a line each with tabs between the cells.
    table: Option<usize>,
    /// The open paragraph is a heading.
    is_heading: bool,
}

impl Flow {
    /// Takes the start of an element that lays text out.
    fn open(&mut self, name: &str) {
        match name {
            "tbl" if self.cells == 0 => {
                self.text.push('\n');
                self.table = Some(self.text.len());
            }
            "tc" => self.cells += 1,
            _ => {}
        }
    }

    /// Takes the end of one. A table is laid out within `room` bytes.
    fn close(&mut self, name: &str, room: usize) {
        match name {
            "p" if std::mem::take(&mut self.is_heading) && self.cells == 0 => {
                let rule = layout::rule(self.text.rsplit('\n').next().unwrap_or_default());
                self.text.extend(["\n", &rule, "\n\n"]);
            }
            "p" => self.text.push(if self.cells > 0 { ' ' } else { '\n' }),
            "tc" => {
                self.cells = self.cells.saturating_sub(1);
                self.text.truncate(self.text.trim_end_matches(' ').len());
                self.text.push(if self.cells > 0 { ' ' } else { '\t' });
            }
            "tr" if self.cells == 0 => self.text.push('\n'),
            "tbl" if self.cells == 0 => {
                self.lay_out(room);
                self.table = None;
                self.text.push('\n');
            }
            _ => {}
        }
    }

    /// The paragraph that is open is a heading, set apart from what is before it.
    fn head(&mut self) {
        self.is_heading = true;
        if self.cells == 0 {
            self.text.push('\n');
        }
    }

    /// A tab or the end of a line. A cell keeps to its line and its column.
    fn mark(&mut self, mark: char) {
        self.text.push(if self.cells > 0 { ' ' } else { mark });
    }

    fn lay_out(&mut self, room: usize) {
        if let Some(start) = self.table {
            let rows = self.text.split_off(start.min(self.text.len()));
            self.text.push_str(&layout::table(&rows, room));
        }
    }

    /// The text so far. A table that is still open goes on after it.
    fn take(&mut self, room: usize) -> String {
        self.lay_out(room);
        self.table = self.table.map(|_| 0);
        std::mem::take(&mut self.text)
    }
}

/// The ids of the paragraph styles of `xml` that are headings, by the names they have in every language
/// of Word or by the level they take in the outline.
fn heading_styles(xml: &str) -> BTreeSet<String> {
    let (mut styles, mut style) = (BTreeSet::new(), None);
    for event in Xml::new(xml) {
        let Event::Open(tag) = event else { continue };
        let value = || tag.prefixed("val").unwrap_or_default();
        let is_heading = match tag.name {
            "style" => {
                style = tag.prefixed("styleId").filter(|_| tag.prefixed("type").as_deref() == Some("paragraph"));
                false
            }
            "name" => {
                let name = value().to_lowercase();
                name.starts_with("heading ") || matches!(name.as_str(), "title" | "subtitle")
            }
            "outlineLvl" => is_outlined(&value()),
            _ => false,
        };
        if is_heading {
            styles.extend(style.take());
        }
    }
    styles
}

/// Whether `level` is one of the nine of an outline; the tenth is that of plain text.
fn is_outlined(level: &str) -> bool {
    level.parse().is_ok_and(|level: u8| level < 9)
}

pub(super) fn docx(source: &[u8], output: &mut Output<'_>) -> Option<()> {
    let parts = Parts::open(source, output)?;
    let main = parts.main("word/document.xml", output);
    let xml = parts.text(&main, output)?;
    // They lead to how it looks. Its text is all there without them.
    let related = parts.related(&main, output).unwrap_or_default();
    let styles = related.values().find(|(_, kind)| kind.ends_with("/styles"));
    let styles = styles.and_then(|(path, _)| parts.text(path, output));
    let headings = styles.map(|xml| heading_styles(&xml)).unwrap_or_default();
    let (mut flow, mut is_document, mut is_text) = (Flow::default(), false, false);
    // How the open paragraph looks is read for whether it is a heading; it defines tabs of its own.
    let mut is_look = false;
    let mut events = Xml::new(&xml);
    while let Some(event) = events.next() {
        match event {
            Event::Open(tag) => match tag.name {
                "document" => is_document = true,
                // The same content for readers that do not know the first choice, and how a paragraph
                // looked before a change.
                "Fallback" | "pPrChange" => events.pass(tag.name),
                "pPr" => is_look = true,
                "pStyle" | "outlineLvl" if is_look && !flow.is_heading => {
                    let value = tag.prefixed("val").unwrap_or_default();
                    if headings.contains(&value) || tag.name == "outlineLvl" && is_outlined(&value) {
                        flow.head();
                    }
                }
                _ if is_look => {}
                "t" => is_text = true,
                "tab" => flow.mark('\t'),
                "noBreakHyphen" => flow.text.push('-'),
                "cr" => flow.mark('\n'),
                // Where Word broke the page when it saved; right after a break of the author's own
                // it is the same one.
                "lastRenderedPageBreak" if flow.text.trim().is_empty() => drop(flow.take(0)),
                "br" if tag.plain("type").or_else(|| tag.prefixed("type")).as_deref() != Some("page") => {
                    flow.mark('\n');
                }
                "br" | "lastRenderedPageBreak" => {
                    if !output.has_room_for_page() {
                        return Some(());
                    }
                    let text = flow.take(output.text_room);
                    output.push(None, &text);
                }
                name => flow.open(name),
            },
            Event::Close("t") => is_text = false,
            Event::Close("pPr") => is_look = false,
            Event::Close(name) => flow.close(name, output.text_room),
            Event::Text(text) if is_text => flow.text.push_str(&text),
            Event::Text(_) => {}
        }
        if !output.goes_on(&flow.text) {
            break;
        }
    }
    let rest = flow.take(output.text_room);
    let is_rest = !rest.trim().is_empty() || output.pages.is_empty();
    if is_document && is_rest && output.has_room_for_page() {
        output.push(None, &rest);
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
    let related = parts.related(&main, output)?;
    let (mut is_workbook, mut sheets) = (false, Vec::new());
    for event in Xml::new(&xml) {
        let Event::Open(tag) = event else { continue };
        is_workbook |= tag.name == "workbook";
        if tag.name == "sheet" {
            match tag.prefixed("id").and_then(|id| related.get(&id)) {
                Some((path, _)) => sheets.push((tag.plain("name"), path)),
                None => output.advise(OfficeAdvisory::TextOmitted),
            }
        }
    }
    let shared = related.values().find(|(_, kind)| kind.ends_with("/sharedStrings"));
    let strings = shared.map(|(path, _)| SharedStrings::read(&parts.page(path, output))).unwrap_or_default();
    for (name, path) in sheets {
        if output.cancel.is_cancelled() || !output.has_room_for_page() {
            break;
        }
        let xml = parts.page(path, output);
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

/// The cells of a worksheet as a table: a row on a line, and an empty line for rows that are left out.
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
    layout::table(&text, output.text_room)
}

pub(super) fn pptx(source: &[u8], output: &mut Output<'_>) -> Option<()> {
    let parts = Parts::open(source, output)?;
    let main = parts.main("ppt/presentation.xml", output);
    let xml = parts.text(&main, output)?;
    let related = parts.related(&main, output)?;
    let (mut is_presentation, mut slides) = (false, Vec::new());
    for event in Xml::new(&xml) {
        let Event::Open(tag) = event else { continue };
        is_presentation |= tag.name == "presentation";
        if tag.name == "sldId" {
            match tag.prefixed("id").and_then(|id| related.get(&id)) {
                Some((path, _)) => slides.push(path),
                None => output.advise(OfficeAdvisory::TextOmitted),
            }
        }
    }
    for path in slides {
        if output.cancel.is_cancelled() || !output.has_room_for_page() {
            break;
        }
        let xml = parts.page(path, output);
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
                "br" => flow.mark('\n'),
                name => flow.open(name),
            },
            Event::Close("t") => is_text = false,
            Event::Close("sp") if std::mem::take(&mut is_title) && title.is_none() => {
                title = Some(flow.text.split_off(shape.min(flow.text.len())));
            }
            Event::Close(name) => flow.close(name, output.text_room),
            Event::Text(text) if is_text => flow.text.push_str(&text),
            Event::Text(_) => {}
        }
        if !output.goes_on(&flow.text) {
            break;
        }
    }
    (title, flow.take(output.text_room))
}
