//! DEFLATE (RFC 1951) with a bound on what it unpacks: the compression of ZIP parts and PDF streams.

use crate::office::CancellationToken;

/// What a stream unpacked to; not `whole` when the limit cut it.
pub(super) struct Inflated {
    pub(super) bytes: Vec<u8>,
    pub(super) whole: bool,
}

const LENGTH_BASE: [u16; 29] =
    [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LENGTH_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DISTANCE_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145,
    8193, 12289, 16385, 24577,
];
const DISTANCE_EXTRA: [u8; 30] =
    [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
/// The order the lengths of the code-length code are sent in.
const CODE_LENGTH_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
const MAX_CODE_BITS: usize = 15;
const END_OF_BLOCK: u16 = 256;

struct Bits<'a> {
    input: &'a [u8],
    /// The next bit, counted from the start of the input.
    at: usize,
}

impl<'a> Bits<'a> {
    fn bit(&mut self) -> Option<u16> {
        let bit = (self.input.get(self.at / 8)? >> (self.at % 8)) & 1;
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

    /// The content of a stored block, which starts at the next whole byte.
    fn stored(&mut self) -> Option<&'a [u8]> {
        let rest = self.input.get(self.at.div_ceil(8)..)?;
        let ([low, high, not_low, not_high], rest) = rest.split_first_chunk::<4>()?;
        if [!low, !high] != [*not_low, *not_high] {
            return None;
        }
        let content = rest.get(..usize::from(u16::from_le_bytes([*low, *high])))?;
        self.at = (self.input.len() - rest.len() + content.len()) * 8;
        Some(content)
    }
}

/// A canonical prefix code: how many codes each length has, and the symbols in code order.
struct Code {
    counts: [u16; MAX_CODE_BITS + 1],
    symbols: Vec<u16>,
}

impl Code {
    /// `None` when the lengths describe more codes than their bits allow.
    fn new(lengths: &[u8]) -> Option<Self> {
        let mut counts = [0_u16; MAX_CODE_BITS + 1];
        for length in lengths.iter().filter(|length| **length > 0) {
            *counts.get_mut(usize::from(*length))? += 1;
        }
        counts.iter().skip(1).try_fold(1_i32, |left, count| {
            let left = left * 2 - i32::from(*count);
            (left >= 0).then_some(left)
        })?;
        let used = lengths.iter().copied().zip(0_u16..).filter(|(length, _)| *length > 0);
        let mut used: Vec<(u8, u16)> = used.collect();
        used.sort_unstable();
        Some(Self { counts, symbols: used.into_iter().map(|(_, symbol)| symbol).collect() })
    }

    fn read(&self, bits: &mut Bits<'_>) -> Option<u16> {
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

/// The literal/length and distance codes of a block with fixed codes.
fn fixed_codes() -> Option<(Code, Code)> {
    let mut lengths = [8_u8; 288];
    lengths.get_mut(144..256)?.fill(9);
    lengths.get_mut(256..280)?.fill(7);
    Some((Code::new(&lengths)?, Code::new(&[5; 30])?))
}

/// The codes a block with its own codes starts with.
fn own_codes(bits: &mut Bits<'_>) -> Option<(Code, Code)> {
    let literals = usize::from(bits.bits(5)?) + 257;
    let distances = usize::from(bits.bits(5)?) + 1;
    let sent = usize::from(bits.bits(4)?) + 4;
    let mut code_lengths = [0_u8; 19];
    for symbol in CODE_LENGTH_ORDER.iter().take(sent) {
        *code_lengths.get_mut(*symbol)? = u8::try_from(bits.bits(3)?).ok()?;
    }
    let code = Code::new(&code_lengths)?;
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
    if lengths.len() != literals + distances {
        return None;
    }
    let (literal, distance) = lengths.split_at(literals);
    Some((Code::new(literal)?, Code::new(distance)?))
}

/// Unpacks one stream, at most `limit` bytes of it. `None` when it is malformed or `cancel` says stop.
pub(super) fn inflate(input: &[u8], limit: usize, cancel: &CancellationToken) -> Option<Inflated> {
    let mut bits = Bits { input, at: 0 };
    let mut bytes = Vec::new();
    loop {
        let last = bits.bit()? == 1;
        let codes = match bits.bits(2)? {
            0 => None,
            1 => Some(fixed_codes()?),
            2 => Some(own_codes(&mut bits)?),
            _ => return None,
        };
        match codes {
            Some((literals, distances)) => {
                inflate_block(&mut bits, &mut bytes, limit, cancel, &literals, &distances)?;
            }
            None => bytes.extend_from_slice(bits.stored()?),
        }
        if bytes.len() > limit {
            bytes.truncate(limit);
            return Some(Inflated { bytes, whole: false });
        }
        if last {
            return Some(Inflated { bytes, whole: true });
        }
        if cancel.is_cancelled() {
            return None;
        }
    }
}

/// Unpacks to the end of the block, or until there is more than `limit`.
fn inflate_block(
    bits: &mut Bits<'_>,
    out: &mut Vec<u8>,
    limit: usize,
    cancel: &CancellationToken,
    literals: &Code,
    distances: &Code,
) -> Option<()> {
    let mut next_look = out.len();
    while out.len() <= limit {
        if out.len() >= next_look {
            if cancel.is_cancelled() {
                return None;
            }
            next_look = out.len() + 64 * 1024;
        }
        let symbol = literals.read(bits)?;
        if symbol == END_OF_BLOCK {
            return Some(());
        }
        if let Ok(literal) = u8::try_from(symbol) {
            out.push(literal);
            continue;
        }
        let index = usize::from(symbol - END_OF_BLOCK - 1);
        let length = usize::from(LENGTH_BASE.get(index)? + bits.bits(*LENGTH_EXTRA.get(index)?)?);
        let index = usize::from(distances.read(bits)?);
        let distance = usize::from(*DISTANCE_BASE.get(index)?) + usize::from(bits.bits(*DISTANCE_EXTRA.get(index)?)?);
        let start = out.len().checked_sub(distance)?;
        // The copy may overlap what it writes, so it goes byte by byte.
        for at in start..start + length {
            out.push(*out.get(at)?);
        }
    }
    Some(())
}
