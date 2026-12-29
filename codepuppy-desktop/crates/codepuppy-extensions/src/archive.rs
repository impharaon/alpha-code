//! Reads a package's ZIP payload against the tree its signed definition pins.
//!
//! The rules are `readPluginPackageArchive` and `packageFilesFromArchive` of the desktop client
//! (`packages/ext/host/shared/ooxml.ts`, `packages/ui-mac/src/main/first-party-seed.ts`): the
//! archive holds exactly the tree's files, no entry leaves the package or is a link, and no entry
//! grows past the size the definition signs. Every file is returned only after its SHA-256 matched,
//! so a wrong decoder can fail an install but never change what is installed.

use std::collections::{BTreeMap, BTreeSet};

use crate::package_validator::{ArchiveEntry, ArchiveNode, check_relative_path};
use crate::sha256::sha256;

/// Why a payload does not carry the package its definition describes.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ArchiveRefusal {
    #[error("the payload is not a readable ZIP archive")]
    Malformed,
    #[error("the ZIP archive uses a feature packages do not use")]
    Unsupported,
    #[error("the ZIP archive holds an entry the package does not list")]
    UnexpectedEntry(String),
    #[error("the ZIP archive lacks an entry the package lists")]
    MissingEntry(String),
    #[error("a ZIP entry differs from the file the package lists")]
    ContentMismatch(String),
}

const END_OF_DIRECTORY: u32 = 0x0605_4b50;
const DIRECTORY_ENTRY: u32 = 0x0201_4b50;
const LOCAL_ENTRY: u32 = 0x0403_4b50;
const END_OF_DIRECTORY_BYTES: usize = 22;
/// The bits of a Unix mode that name the file type, and the value of a symbolic link.
const FILE_TYPE: u32 = 0o170_000;
const SYMBOLIC_LINK: u32 = 0o120_000;
const STORED: u16 = 0;
const DEFLATED: u16 = 8;

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

fn size_at(bytes: &[u8], at: usize) -> Option<usize> {
    usize::try_from(u32_at(bytes, at)?).ok()
}

/// One central directory entry.
struct ZipEntry<'a> {
    name: &'a str,
    encrypted: bool,
    method: u16,
    packed: usize,
    unpacked: u64,
    unix_mode: u32,
    local: usize,
}

/// The central directory, in archive order.
fn directory(zip: &[u8]) -> Result<Vec<ZipEntry<'_>>, ArchiveRefusal> {
    let read = || {
        let last = zip.len().checked_sub(END_OF_DIRECTORY_BYTES)?;
        let first = last.saturating_sub(usize::from(u16::MAX));
        let end = (first..=last).rev().find(|at| {
            u32_at(zip, *at) == Some(END_OF_DIRECTORY)
                && u16_at(zip, at + 20).is_some_and(|comment| at + 22 + usize::from(comment) == zip.len())
        })?;
        let count = usize::from(u16_at(zip, end + 10)?);
        let mut at = size_at(zip, end + 16)?;
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            if u32_at(zip, at)? != DIRECTORY_ENTRY {
                return None;
            }
            let length = |offset| u16_at(zip, at + offset).map(usize::from);
            let name = at + 46..at + 46 + length(28)?;
            entries.push(ZipEntry {
                name: std::str::from_utf8(zip.get(name.clone())?).ok()?,
                encrypted: u16_at(zip, at + 8)? & 1 != 0,
                method: u16_at(zip, at + 10)?,
                packed: size_at(zip, at + 20)?,
                unpacked: u64::from(u32_at(zip, at + 24)?),
                unix_mode: u32_at(zip, at + 38)? >> 16,
                local: size_at(zip, at + 42)?,
            });
            at = name.end + length(30)? + length(32)?;
        }
        Some(entries)
    };
    read().ok_or(ArchiveRefusal::Malformed)
}

/// The unpacked bytes of `entry`, never more than `limit`.
fn unpack(zip: &[u8], entry: &ZipEntry<'_>, limit: usize) -> Result<Vec<u8>, ArchiveRefusal> {
    let packed = || {
        if u32_at(zip, entry.local)? != LOCAL_ENTRY {
            return None;
        }
        let length = |offset| u16_at(zip, entry.local + offset).map(usize::from);
        let start = entry.local + 30 + length(26)? + length(28)?;
        zip.get(start..start.checked_add(entry.packed)?)
    };
    let packed = packed().ok_or(ArchiveRefusal::Malformed)?;
    match entry.method {
        STORED if packed.len() <= limit => Ok(packed.to_vec()),
        STORED => Err(ArchiveRefusal::ContentMismatch(entry.name.to_owned())),
        DEFLATED => inflate(packed, limit).ok_or_else(|| ArchiveRefusal::ContentMismatch(entry.name.to_owned())),
        _ => Err(ArchiveRefusal::Unsupported),
    }
}

/// The files of `tree` out of the ZIP archive `zip`, by package path. The archive must hold the tree
/// exactly: every file with its size and digest, every directory itself or a file below it, and
/// nothing else.
pub fn read_package_archive(zip: &[u8], tree: &[ArchiveEntry]) -> Result<BTreeMap<String, Vec<u8>>, ArchiveRefusal> {
    let nodes: BTreeMap<&str, &ArchiveNode> = tree.iter().map(|entry| (entry.path.as_str(), &entry.node)).collect();
    let mut seen = BTreeSet::new();
    let mut files = BTreeMap::new();
    for entry in directory(zip)? {
        let (path, is_directory) = entry.name.strip_suffix('/').map_or((entry.name, false), |path| (path, true));
        let unexpected = || ArchiveRefusal::UnexpectedEntry(entry.name.to_owned());
        if check_relative_path(path).is_err() || entry.unix_mode & FILE_TYPE == SYMBOLIC_LINK || !seen.insert(path) {
            return Err(unexpected());
        }
        let (bytes, digest) = match nodes.get(path) {
            Some(ArchiveNode::Directory { .. }) if is_directory => continue,
            Some(ArchiveNode::File { bytes, digest, .. }) if !is_directory => (*bytes, digest),
            _ => return Err(unexpected()),
        };
        let mismatch = || ArchiveRefusal::ContentMismatch(path.to_owned());
        if entry.encrypted {
            return Err(ArchiveRefusal::Unsupported);
        }
        if entry.unpacked != bytes {
            return Err(mismatch());
        }
        let content = unpack(zip, &entry, usize::try_from(bytes).map_err(|_| mismatch())?)?;
        if u64::try_from(content.len()) != Ok(bytes) || &sha256(&content) != digest {
            return Err(mismatch());
        }
        files.insert(path.to_owned(), content);
    }
    for entry in tree {
        let present = seen.contains(entry.path.as_str())
            || (matches!(entry.node, ArchiveNode::Directory { .. })
                && files.keys().any(|file| file.strip_prefix(&entry.path).is_some_and(|rest| rest.starts_with('/'))));
        if !present {
            return Err(ArchiveRefusal::MissingEntry(entry.path.clone()));
        }
    }
    Ok(files)
}

// ── DEFLATE (RFC 1951) ───────────────────────────────────────────────────────────────────

const LENGTH_BASE: [u16; 29] =
    [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LENGTH_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DISTANCE_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145,
    8193, 12289, 16385, 24577,
];
const DISTANCE_EXTRA: [u8; 30] =
    [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
/// The order code-length codes are transmitted in.
const CODE_LENGTH_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
const MAX_CODE_BITS: usize = 15;
const END_OF_BLOCK: u16 = 256;

struct BitReader<'a> {
    input: &'a [u8],
    /// Next bit, counted from the start of the input.
    at: usize,
}

impl BitReader<'_> {
    fn bit(&mut self) -> Option<u16> {
        let byte = *self.input.get(self.at / 8)?;
        let bit = (byte >> (self.at % 8)) & 1;
        self.at += 1;
        Some(u16::from(bit))
    }

    fn bits(&mut self, count: u8) -> Option<u16> {
        let mut value = 0;
        for shift in 0..count {
            value |= self.bit()? << shift;
        }
        Some(value)
    }

    /// The four length bytes and content of a stored block, from the next byte boundary.
    fn stored(&mut self) -> Option<&[u8]> {
        let start = self.at.div_ceil(8);
        let length = u16_at(self.input, start)?;
        if u16_at(self.input, start + 2)? != !length {
            return None;
        }
        let content = start + 4..start + 4 + usize::from(length);
        self.at = content.end * 8;
        self.input.get(content)
    }
}

/// A canonical prefix code: how many codes each length has, and the symbols in code order.
struct PrefixCode {
    counts: [u16; MAX_CODE_BITS + 1],
    symbols: Vec<u16>,
}

impl PrefixCode {
    /// `None` when the lengths describe more codes than their bits allow.
    fn new(lengths: &[u8]) -> Option<Self> {
        let mut counts = [0_u16; MAX_CODE_BITS + 1];
        for length in lengths {
            *counts.get_mut(usize::from(*length))? += 1;
        }
        counts[0] = 0;
        counts.iter().skip(1).try_fold(1_i32, |left, count| {
            let left = left * 2 - i32::from(*count);
            (left >= 0).then_some(left)
        })?;
        let mut coded: Vec<(u8, u16)> =
            lengths.iter().copied().zip(0_u16..).filter(|(length, _)| *length > 0).collect();
        coded.sort_unstable();
        Some(Self { counts, symbols: coded.into_iter().map(|(_, symbol)| symbol).collect() })
    }

    fn read(&self, bits: &mut BitReader<'_>) -> Option<u16> {
        let (mut code, mut first, mut index) = (0_i32, 0_i32, 0_i32);
        for count in self.counts.iter().skip(1).map(|count| i32::from(*count)) {
            code |= i32::from(bits.bit()?);
            if code - count < first {
                return self.symbols.get(usize::try_from(index + code - first).ok()?).copied();
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }
}

/// The literal/length and distance codes of a fixed block.
fn fixed_codes() -> Option<(PrefixCode, PrefixCode)> {
    let lengths: Vec<u8> = (0..288)
        .map(|symbol| match symbol {
            0..=143 => 8,
            144..=255 => 9,
            256..=279 => 7,
            _ => 8,
        })
        .collect();
    Some((PrefixCode::new(&lengths)?, PrefixCode::new(&[5; 30])?))
}

/// The codes a dynamic block starts with.
fn dynamic_codes(bits: &mut BitReader<'_>) -> Option<(PrefixCode, PrefixCode)> {
    let literals = usize::from(bits.bits(5)?) + 257;
    let distances = usize::from(bits.bits(5)?) + 1;
    let transmitted = usize::from(bits.bits(4)?) + 4;
    let mut code_lengths = [0_u8; 19];
    for symbol in CODE_LENGTH_ORDER.iter().take(transmitted) {
        code_lengths[*symbol] = u8::try_from(bits.bits(3)?).ok()?;
    }
    let code = PrefixCode::new(&code_lengths)?;
    let mut lengths: Vec<u8> = Vec::with_capacity(literals + distances);
    while lengths.len() < literals + distances {
        let (value, times) = match code.read(bits)? {
            16 => (*lengths.last()?, 3 + bits.bits(2)?),
            17 => (0, 3 + bits.bits(3)?),
            18 => (0, 11 + bits.bits(7)?),
            length => (u8::try_from(length).ok()?, 1),
        };
        lengths.extend(std::iter::repeat_n(value, usize::from(times)));
    }
    if lengths.len() != literals + distances || lengths.get(usize::from(END_OF_BLOCK)) == Some(&0) {
        return None;
    }
    let (literal, distance) = lengths.split_at(literals);
    Some((PrefixCode::new(literal)?, PrefixCode::new(distance)?))
}

/// Decompresses one DEFLATE stream; `None` when it is malformed or longer than `limit` bytes.
pub(crate) fn inflate(input: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut bits = BitReader { input, at: 0 };
    let mut out: Vec<u8> = Vec::new();
    loop {
        let last = bits.bit()? == 1;
        let codes = match bits.bits(2)? {
            0 => None,
            1 => Some(fixed_codes()?),
            2 => Some(dynamic_codes(&mut bits)?),
            _ => return None,
        };
        if let Some((literals, distances)) = codes {
            inflate_block(&mut bits, &mut out, limit, &literals, &distances)?;
        } else {
            let content = bits.stored()?;
            if out.len() + content.len() > limit {
                return None;
            }
            out.extend_from_slice(content);
        }
        if last {
            return Some(out);
        }
    }
}

fn inflate_block(
    bits: &mut BitReader<'_>,
    out: &mut Vec<u8>,
    limit: usize,
    literals: &PrefixCode,
    distances: &PrefixCode,
) -> Option<()> {
    loop {
        let symbol = literals.read(bits)?;
        if symbol == END_OF_BLOCK {
            return Some(());
        }
        if let Ok(literal) = u8::try_from(symbol) {
            if out.len() == limit {
                return None;
            }
            out.push(literal);
            continue;
        }
        let index = usize::from(symbol - END_OF_BLOCK - 1);
        let length = usize::from(LENGTH_BASE.get(index)? + bits.bits(*LENGTH_EXTRA.get(index)?)?);
        let index = usize::from(distances.read(bits)?);
        let distance = usize::from(*DISTANCE_BASE.get(index)?) + usize::from(bits.bits(*DISTANCE_EXTRA.get(index)?)?);
        let start = out.len().checked_sub(distance)?;
        if out.len() + length > limit {
            return None;
        }
        // The copy may overlap what it writes, so it goes byte by byte.
        for at in start..start + length {
            out.push(*out.get(at)?);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
