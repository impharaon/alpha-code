//! The parts of a ZIP archive, found through its central directory and unpacked one at a time.

use std::collections::BTreeMap;

use super::inflate::{Inflated, inflate};
use crate::office::CancellationToken;

const END_OF_DIRECTORY: u32 = 0x0605_4b50;
const END_OF_DIRECTORY_BYTES: usize = 22;
const DIRECTORY_ENTRY: u32 = 0x0201_4b50;
const LOCAL_ENTRY: u32 = 0x0403_4b50;
const STORED: u16 = 0;
const DEFLATED: u16 = 8;

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

fn size_at(bytes: &[u8], at: usize) -> Option<usize> {
    usize::try_from(u32_at(bytes, at)?).ok()
}

struct Entry {
    encrypted: bool,
    method: u16,
    packed: usize,
    local: usize,
}

pub(super) struct Archive<'a> {
    zip: &'a [u8],
    entries: BTreeMap<&'a str, Entry>,
}

impl<'a> Archive<'a> {
    /// `None` for bytes that are no ZIP archive.
    pub(super) fn open(zip: &'a [u8]) -> Option<Self> {
        let last = zip.len().checked_sub(END_OF_DIRECTORY_BYTES)?;
        let first = last.saturating_sub(usize::from(u16::MAX));
        let end = (first..=last).rev().find(|at| u32_at(zip, *at) == Some(END_OF_DIRECTORY))?;
        let mut at = size_at(zip, end + 16)?;
        let mut entries = BTreeMap::new();
        for _ in 0..u16_at(zip, end + 10)? {
            let entry = zip.get(at..)?;
            if u32_at(entry, 0)? != DIRECTORY_ENTRY {
                return None;
            }
            let [name, extra, comment] = [u16_at(entry, 28)?, u16_at(entry, 30)?, u16_at(entry, 32)?].map(usize::from);
            // A part this reader looks for has an ASCII name; one it cannot read is none of them.
            if let Ok(name) = std::str::from_utf8(entry.get(46..46 + name)?) {
                let encrypted = u16_at(entry, 8)? & 1 != 0;
                let (packed, local) = (size_at(entry, 20)?, size_at(entry, 42)?);
                entries.insert(name, Entry { encrypted, method: u16_at(entry, 10)?, packed, local });
            }
            at += 46 + name + extra + comment;
        }
        Some(Self { zip, entries })
    }

    pub(super) fn names(&self) -> impl Iterator<Item = &'a str> {
        self.entries.keys().copied()
    }

    /// How many slides the archive has, if it is a presentation.
    pub(super) fn slides(&self) -> usize {
        let number = |name: &'a str| name.strip_prefix("ppt/slides/slide")?.strip_suffix(".xml");
        let is_number = |text: &str| !text.is_empty() && text.bytes().all(|digit| digit.is_ascii_digit());
        self.names().filter_map(number).filter(|number| is_number(number)).count()
    }

    /// Whether the archive lists `name`, readable or not.
    pub(super) fn has(&self, name: &str) -> bool {
        self.entries.contains_key(name)
    }

    /// The unpacked part `name`, at most `limit` bytes of it.
    pub(super) fn part(&self, name: &str, limit: usize, cancel: &CancellationToken) -> Option<Inflated> {
        let entry = self.entries.get(name).filter(|entry| !entry.encrypted)?;
        let local = self.zip.get(entry.local..)?;
        if u32_at(local, 0)? != LOCAL_ENTRY {
            return None;
        }
        let start = 30 + usize::from(u16_at(local, 26)?) + usize::from(u16_at(local, 28)?);
        let packed = local.get(start..start.checked_add(entry.packed)?)?;
        match entry.method {
            STORED => {
                let bytes = packed.get(..packed.len().min(limit))?.to_vec();
                Some(Inflated { whole: bytes.len() == packed.len(), bytes })
            }
            DEFLATED => inflate(packed, limit, cancel),
            _ => None,
        }
    }
}
