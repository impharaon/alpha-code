//! The `tar.gz` a repository on GitHub or a package of npm comes as, read as the folder it holds (`readArchive` of
//! `packages/ui-mac/src/main/plugin-sources.ts`). Nothing of it is written anywhere: a path that leads out of the folder,
//! two things at one place, a file that is cut off or anything that is neither file, folder nor link refuses all of it.

use std::collections::BTreeMap;

use crate::archive::inflate;
use crate::conversion::plugin::{Node, Tree};
use crate::package_validator::check_kernel_path;

/// How much may be fetched of one source, and how much that may unpack to.
pub const LARGEST_DOWNLOAD: usize = 128 * 1024 * 1024;
pub const LARGEST_FOLDER: usize = 512 * 1024 * 1024;
const BLOCK: usize = 512;
const LARGEST_MODE: u64 = 0o7777;

/// What an archive holds, below the one folder that all of it is in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Unpacked {
    /// The commit GitHub says it is of.
    pub commit: Option<String>,
    pub tree: Tree,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ArchiveFault {
    Unreadable,
    TooLarge,
}

pub(super) fn unpack(packed: &[u8], limit: usize) -> Result<Unpacked, ArchiveFault> {
    let stream = compressed(packed).ok_or(ArchiveFault::Unreadable)?;
    if stream.length > limit {
        return Err(ArchiveFault::TooLarge);
    }
    let unpacked = inflate(stream.content, stream.length)
        .filter(|unpacked| unpacked.len() == stream.length && checksum(unpacked) == stream.checksum);
    read_tar(&unpacked.ok_or(ArchiveFault::Unreadable)?).ok_or(ArchiveFault::Unreadable)
}

/// What gzip wraps up (RFC 1952), with what it says of it.
struct Compressed<'a> {
    content: &'a [u8],
    checksum: u32,
    length: usize,
}

fn compressed(packed: &[u8]) -> Option<Compressed<'_>> {
    let (header, mut rest) = packed.split_at_checked(10)?;
    let flags = *header.get(3)?;
    if !header.starts_with(&[0x1f, 0x8b, 8]) || flags & 0xe0 != 0 {
        return None;
    }
    if flags & 4 != 0 {
        let (length, after) = rest.split_first_chunk::<2>()?;
        rest = after.get(usize::from(u16::from_le_bytes(*length))..)?;
    }
    // A name and a comment, each up to a zero.
    for flag in [8, 16] {
        if flags & flag != 0 {
            rest = rest.get(rest.iter().position(|byte| *byte == 0)? + 1..)?;
        }
    }
    if flags & 2 != 0 {
        rest = rest.get(2..)?;
    }
    let (rest, length) = rest.split_last_chunk::<4>()?;
    let (content, checksum) = rest.split_last_chunk::<4>()?;
    let length = usize::try_from(u32::from_le_bytes(*length)).ok()?;
    Some(Compressed { content, checksum: u32::from_le_bytes(*checksum), length })
}

/// CRC-32 as gzip has it.
pub(super) fn checksum(content: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0_u32; 256];
        let mut at = 0;
        while at < 256 {
            let (mut value, mut bit) = (at as u32, 0);
            while bit < 8 {
                value = if value & 1 == 1 { 0xedb8_8320 ^ (value >> 1) } else { value >> 1 };
                bit += 1;
            }
            table[at] = value;
            at += 1;
        }
        table
    };
    let next = |value: u32, byte: &u8| {
        let [low, ..] = value.to_le_bytes();
        TABLE.get(usize::from(low ^ byte)).copied().unwrap_or_default() ^ (value >> 8)
    };
    !content.iter().fold(u32::MAX, next)
}

/// What stands in a field of a header before its first zero.
fn text(field: &[u8]) -> Option<String> {
    let end = field.iter().position(|byte| *byte == 0).unwrap_or(field.len());
    String::from_utf8(field.get(..end)?.to_vec()).ok()
}

fn number(field: &[u8]) -> Option<u64> {
    let text = text(field)?;
    let digits = text.trim();
    (!digits.is_empty() && digits.bytes().all(|byte| matches!(byte, b'0'..=b'7')))
        .then(|| u64::from_str_radix(digits, 8).ok())
        .flatten()
}

/// What a `pax` header says: `length name=value` and a line end, one after the other.
fn records(mut content: &[u8]) -> Option<BTreeMap<String, String>> {
    let mut found = BTreeMap::new();
    while !content.is_empty() {
        let blank = content.iter().position(|byte| *byte == b' ')?;
        let length = std::str::from_utf8(content.get(..blank)?).ok()?;
        let length: usize = length.bytes().all(|byte| byte.is_ascii_digit()).then(|| length.parse().ok()).flatten()?;
        let (record, rest) = content.split_at_checked(length)?;
        let record = std::str::from_utf8(record.get(blank + 1..)?.strip_suffix(b"\n")?).ok()?;
        let (name, value) = record.split_once('=').filter(|(name, _)| !name.is_empty())?;
        found.insert(name.to_owned(), value.to_owned());
        content = rest;
    }
    Some(found)
}

pub(super) fn read_tar(content: &[u8]) -> Option<Unpacked> {
    let mut found = Unpacked::default();
    let (mut own, mut root) = (BTreeMap::new(), None::<String>);
    let mut at = 0;
    while at < content.len() {
        let header = content.get(at..at + BLOCK)?;
        if header.iter().all(|byte| *byte == 0) {
            break;
        }
        let field = |from: usize, length: usize| header.get(from..from + length).unwrap_or_default();
        let sum: u64 = header.iter().map(|byte| u64::from(*byte)).sum();
        let written: u64 = field(148, 8).iter().map(|byte| u64::from(*byte)).sum();
        if number(field(148, 8))? != sum - written + 8 * u64::from(b' ') {
            return None;
        }
        let size = usize::try_from(number(field(124, 12))?).ok()?;
        let body = content.get(at + BLOCK..(at + BLOCK).checked_add(size)?)?;
        at += BLOCK + size.div_ceil(BLOCK) * BLOCK;
        let kind = field(156, 1).first().copied().unwrap_or_default();
        match kind {
            b'g' => {
                found.commit = records(body)?.remove("comment").or(found.commit);
                continue;
            }
            b'x' => {
                own = records(body)?;
                continue;
            }
            // The long names of GNU tar.
            b'L' | b'K' => {
                let name = if kind == b'L' { "path" } else { "linkpath" };
                own.insert(name.to_owned(), text(body)?.trim_end_matches('\n').to_owned());
                continue;
            }
            _ => {}
        }
        let mut of_own = std::mem::take(&mut own);
        let (folder, name) = (text(field(345, 155))?, text(field(0, 100))?);
        let name = if folder.is_empty() { name } else { format!("{folder}/{name}") };
        let path = of_own.remove("path").unwrap_or(name);
        let path = path.strip_suffix('/').unwrap_or(&path);
        check_kernel_path(path).ok()?;
        let (first, inner) = path.split_once('/').map_or((path, ""), |(first, inner)| (first, inner));
        if root.get_or_insert_with(|| first.to_owned()) != first {
            return None;
        }
        if inner.is_empty() {
            continue;
        }
        let mode =
            number(field(100, 8)).filter(|mode| *mode <= LARGEST_MODE).and_then(|mode| u32::try_from(mode).ok())?;
        let node = match kind {
            b'5' => Node::Folder { mode },
            b'2' => Node::Link { target: of_own.remove("linkpath").map_or_else(|| text(field(157, 100)), Some)? },
            b'0' | 0 => Node::File { mode, content: body.to_vec() },
            _ => return None,
        };
        if found.tree.insert(inner.to_owned(), node).is_some() {
            return None;
        }
    }
    Some(found)
}
