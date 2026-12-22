//! The text of a PDF (ISO 32000-1), page by page.
//!
//! Objects are found by reading the file from its start instead of trusting its cross-reference
//! table, so a file with a damaged one still opens. An encrypted file does not.

mod font;
mod text;
mod value;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use self::text::PageText;
use self::value::{Map, Reader, Value, find};
use super::Output;
use super::inflate::{Inflated, inflate};
use crate::office::OfficeAdvisory;

/// The first bytes, in which a file says that it is a PDF.
const HEADER_BYTES: usize = 1024;
/// Values held of all objects that pages asked for. The pages shown of a real document need far fewer.
const MAX_HELD_VALUES: usize = 1_000_000;
/// Filters one on top of the other; real streams have one or two.
const MAX_FILTERS: usize = 8;

/// Where an object is written: in the file, or in an unpacked object stream.
#[derive(Clone, Copy)]
struct Place {
    unpacked: Option<usize>,
    at: usize,
}

#[derive(Clone)]
struct Object {
    value: Value,
    /// Where the file goes on after the value, which is where its stream starts.
    end: usize,
}

struct Document<'a> {
    file: &'a [u8],
    unpacked: Vec<Vec<u8>>,
    /// The last place of every object, which is its newest version.
    places: BTreeMap<u32, Place>,
    trailer: Map,
    /// The objects that were asked for, `None` for an unreadable one. Each is read once, so what pages
    /// ask for again and again costs its size only the first time.
    objects: RefCell<BTreeMap<u32, Option<Object>>>,
    held_values: Cell<usize>,
}

impl<'a> Document<'a> {
    fn open(file: &'a [u8], output: &mut Output<'_>) -> Option<Self> {
        find(file.get(..file.len().min(HEADER_BYTES))?, b"%PDF-")?;
        let mut document = Self {
            file,
            unpacked: Vec::new(),
            places: BTreeMap::new(),
            trailer: Map::new(),
            objects: RefCell::default(),
            held_values: Cell::default(),
        };
        let mut at = 0;
        while let Some(rest) = file.get(at..).filter(|rest| !rest.is_empty()) {
            if output.cancel.is_cancelled() {
                return None;
            }
            // Nothing of interest starts before the next of these letters.
            let step = rest.iter().position(|byte| matches!(byte, b'o' | b't')).unwrap_or(rest.len());
            at += step;
            let rest = rest.get(step..).unwrap_or_default();
            if rest.starts_with(b"trailer") {
                let mut reader = Reader::new(file, at + 7);
                if let Some(Value::Map(map)) = reader.value() {
                    document.trailer.extend(Rc::unwrap_or_clone(map));
                }
                at = reader.at;
            } else if rest.starts_with(b"obj")
                && let Some(number) = object_number(file.get(..at).unwrap_or_default())
            {
                at = document.take_in(number, at + 3, output);
            } else {
                at += 1;
            }
        }
        (!document.trailer.contains_key("Encrypt")).then_some(document)
    }

    /// Takes in the object `number` at `at`, and gives where it ends.
    fn take_in(&mut self, number: u32, at: usize, output: &mut Output<'_>) -> usize {
        self.places.insert(number, Place { unpacked: None, at });
        let mut reader = Reader::new(self.file, at);
        if let Some(Value::Map(map)) = reader.value()
            && let Some(raw) = reader.stream(&map)
        {
            match map.get("Type").and_then(Value::name) {
                Some("ObjStm") => {
                    if let Some(bytes) = self.decoded(&map, raw, output) {
                        self.object_stream(&map, bytes);
                    }
                }
                Some("XRef") => self.trailer.extend(Rc::unwrap_or_clone(map)),
                _ => {}
            }
        }
        reader.at
    }

    /// Takes in the objects packed together in `bytes`: pairs of number and place come first.
    fn object_stream(&mut self, map: &Map, bytes: Vec<u8>) {
        let first = map.get("First").and_then(Value::whole).unwrap_or_default();
        let mut reader = Reader::new(&bytes, 0);
        for _ in 0..map.get("N").and_then(Value::whole).unwrap_or_default() {
            let mut next = || reader.value().as_ref().and_then(Value::whole);
            let (Some(number), Some(at)) = (next(), next()) else { break };
            if let Ok(at) = usize::try_from(first.saturating_add(at)) {
                self.places.insert(number, Place { unpacked: Some(self.unpacked.len()), at });
            }
        }
        self.unpacked.push(bytes);
    }

    fn object(&self, number: u32) -> Option<Object> {
        if let Some(known) = self.objects.borrow().get(&number) {
            return known.clone();
        }
        let place = self.places.get(&number)?;
        let bytes = place.unpacked.map_or(Some(self.file), |index| self.unpacked.get(index).map(Vec::as_slice))?;
        let mut reader = Reader::new(bytes, place.at);
        let value = reader.value();
        self.held_values.set(self.held_values.get() + reader.values);
        let value = value.filter(|_| self.held_values.get() <= MAX_HELD_VALUES);
        let object = value.map(|value| Object { value, end: reader.at });
        self.objects.borrow_mut().insert(number, object.clone());
        object
    }

    /// `value`, or what it refers to.
    fn resolved(&self, value: &Value) -> Option<Value> {
        let mut value = value.clone();
        // A reference leads to a value; a few more steps are a damaged file, more a loop.
        for _ in 0..8 {
            let Value::Reference(number) = value else { return Some(value) };
            value = self.object(number)?.value;
        }
        None
    }

    fn field(&self, map: &Map, key: &str) -> Option<Value> {
        self.resolved(map.get(key)?)
    }

    fn map(&self, map: &Map, key: &str) -> Option<Rc<Map>> {
        if let Some(Value::Map(map)) = self.field(map, key) { Some(map) } else { None }
    }

    fn list(&self, map: &Map, key: &str) -> Rc<Vec<Value>> {
        if let Some(Value::List(list)) = self.field(map, key) { list } else { Rc::default() }
    }

    /// The decoded bytes of the stream `value` refers to.
    fn stream(&self, value: &Value, output: &mut Output<'_>) -> Option<Vec<u8>> {
        let Value::Reference(number) = value else { return None };
        self.places.get(number).filter(|place| place.unpacked.is_none())?;
        let object = self.object(*number)?;
        let Value::Map(map) = object.value else { return None };
        self.decoded(&map, Reader::new(self.file, object.end).stream(&map)?, output)
    }

    /// `None` for a filter that packs no text, or one this reader does not know.
    fn decoded(&self, map: &Map, raw: &[u8], output: &mut Output<'_>) -> Option<Vec<u8>> {
        let filters = match self.field(map, "Filter") {
            Some(Value::List(filters)) => filters,
            filter => Rc::new(filter.into_iter().collect()),
        };
        if filters.len() > MAX_FILTERS {
            return None;
        }
        let shown = raw.get(..raw.len().min(output.unpack_room))?;
        let mut bytes = output.unpacked(Inflated { bytes: shown.to_vec(), whole: shown.len() == raw.len() });
        for filter in filters.iter() {
            let decoded = match filter.name()? {
                // The two bytes before the packed data say how it is packed, which is always the same.
                "FlateDecode" | "Fl" => inflate(bytes.get(2..)?, output.unpack_room, output.cancel)?,
                "ASCII85Decode" | "A85" => ascii85(&bytes, output.unpack_room),
                _ => return None,
            };
            bytes = output.unpacked(decoded);
        }
        Some(bytes)
    }
}

/// The number of the object that `before` ends with the number and generation of.
fn object_number(before: &[u8]) -> Option<u32> {
    let last = |bytes: &'_ [u8]| {
        let bytes = bytes.trim_ascii_end();
        let digits = bytes.iter().rev().take(10).take_while(|byte| byte.is_ascii_digit()).count();
        let start = bytes.len() - digits;
        let number: u32 = std::str::from_utf8(bytes.get(start..)?).ok()?.parse().ok()?;
        Some((number, start))
    };
    let (_, start) = last(before)?;
    Some(last(before.get(..start)?)?.0)
}

/// Four bytes for every five digits of base 85.
fn ascii85(digits: &[u8], limit: usize) -> Inflated {
    let mut bytes = Vec::new();
    let mut group = Vec::with_capacity(5);
    let decode = |group: &[u8]| {
        let digits = group.iter().chain(std::iter::repeat(&84)).take(5);
        digits.fold(0_u32, |value, digit| value.wrapping_mul(85).wrapping_add(u32::from(*digit))).to_be_bytes()
    };
    for digit in digits {
        match digit {
            b'z' if group.is_empty() => bytes.extend_from_slice(&[0; 4]),
            b'!'..=b'u' => group.push(digit - b'!'),
            b'~' => break,
            _ => {}
        }
        if group.len() == 5 {
            bytes.extend_from_slice(&decode(&group));
            group.clear();
        }
        if bytes.len() > limit {
            bytes.truncate(limit);
            return Inflated { bytes, whole: false };
        }
    }
    bytes.extend(decode(&group).into_iter().take(group.len().saturating_sub(1)));
    Inflated { bytes, whole: true }
}

pub(super) fn pdf(source: &[u8], output: &mut Output<'_>) -> Option<()> {
    let document = Document::open(source, output)?;
    let root = document.map(&document.trailer, "Root")?;
    // What is left of the page tree, first page last, with the resources a page inherits.
    let mut nodes = vec![(root.get("Pages")?.clone(), Rc::new(Map::new()))];
    let mut seen = BTreeSet::new();
    let mut fonts = BTreeMap::new();
    while let Some((node, inherited)) = nodes.pop() {
        if output.cancel.is_cancelled() {
            break;
        }
        if let Value::Reference(number) = node
            && !seen.insert(number)
        {
            continue;
        }
        let Some(Value::Map(node)) = document.resolved(&node) else { continue };
        let resources = document.map(&node, "Resources").unwrap_or(inherited);
        if node.contains_key("Kids") {
            let kids = document.list(&node, "Kids");
            nodes.extend(kids.iter().rev().map(|kid| (kid.clone(), Rc::clone(&resources))));
            continue;
        }
        if !output.has_room_for_page() {
            break;
        }
        let parts = match document.field(&node, "Contents") {
            Some(Value::List(parts)) => parts,
            _ => Rc::new(node.get("Contents").cloned().into_iter().collect()),
        };
        let mut content = Vec::new();
        for part in parts.iter() {
            match document.stream(part, output) {
                Some(bytes) => content.extend(bytes),
                None => output.advise(OfficeAdvisory::TextOmitted),
            }
            // A part may end inside a line, never inside a word.
            content.push(b'\n');
        }
        let mut page = PageText::new(&document, &mut fonts);
        page.read(&content, &resources, output);
        let text = page.text;
        output.push(None, &text);
    }
    (!output.pages.is_empty()).then_some(())
}
