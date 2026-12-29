//! PNG (ISO/IEC 15948): every colour type and depth, rows in order or interlaced.

use super::{Canvas, Picture, held};
use crate::convert::inflate::inflate;
use crate::office::CancellationToken;

pub(super) const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
/// Where the passes of an interlaced picture begin and how far apart their pixels are: x, y, then both steps.
const PASSES: [[usize; 4]; 7] =
    [[0, 0, 8, 8], [4, 0, 8, 8], [0, 4, 4, 8], [2, 0, 4, 4], [0, 2, 2, 4], [1, 0, 2, 2], [0, 1, 1, 2]];
const CLEAR: u8 = 0;
const OPAQUE: u8 = 255;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Colour {
    Grey,
    Rgb,
    Palette,
    GreyAlpha,
    Rgba,
}

impl Colour {
    const fn channels(self) -> usize {
        match self {
            Self::Grey | Self::Palette => 1,
            Self::GreyAlpha => 2,
            Self::Rgb => 3,
            Self::Rgba => 4,
        }
    }
}

struct Header {
    width: usize,
    height: usize,
    /// Bits of one sample.
    depth: usize,
    colour: Colour,
    interlaced: bool,
}

impl Header {
    fn read(data: &[u8]) -> Option<Self> {
        let [w0, w1, w2, w3, h0, h1, h2, h3, depth, colour, 0, 0, interlaced @ (0 | 1)] = *data else { return None };
        let colour = match (colour, depth) {
            (0, 1 | 2 | 4 | 8 | 16) => Colour::Grey,
            (2, 8 | 16) => Colour::Rgb,
            (3, 1 | 2 | 4 | 8) => Colour::Palette,
            (4, 8 | 16) => Colour::GreyAlpha,
            (6, 8 | 16) => Colour::Rgba,
            _ => return None,
        };
        let side = |bytes| usize::try_from(u32::from_be_bytes(bytes)).ok();
        Some(Self {
            width: side([w0, w1, w2, w3])?,
            height: side([h0, h1, h2, h3])?,
            depth: usize::from(depth),
            colour,
            interlaced: interlaced == 1,
        })
    }

    const fn row_bytes(&self, width: usize) -> usize {
        (width * self.colour.channels() * self.depth).div_ceil(8)
    }

    /// The width and height of every pass that has pixels, with where it begins and its steps.
    fn passes(&self) -> Vec<(usize, usize, [usize; 4])> {
        if !self.interlaced {
            return vec![(self.width, self.height, [0, 0, 1, 1])];
        }
        let size = |pass: [usize; 4]| {
            let [x, y, across, down] = pass;
            (self.width.saturating_sub(x).div_ceil(across), self.height.saturating_sub(y).div_ceil(down), pass)
        };
        PASSES.into_iter().map(size).filter(|(width, height, _)| *width > 0 && *height > 0).collect()
    }
}

/// What a sample means that is no colour of its own.
#[derive(Default)]
struct Colours {
    palette: Vec<[u8; 4]>,
    /// The one colour that is clear, as the samples say it.
    clear: Option<Vec<u16>>,
}

impl Colours {
    /// The chunk that makes colours clear: an alpha for each colour of a palette, else one whole colour.
    fn read_clear(&mut self, colour: Colour, data: &[u8]) -> Option<()> {
        if colour == Colour::Palette {
            self.palette.iter_mut().zip(data).for_each(|(entry, alpha)| entry[3] = *alpha);
        } else {
            let samples: Vec<u16> =
                data.as_chunks::<2>().0.iter().map(|pair| u16::from_be_bytes([pair[0], pair[1]])).collect();
            // A picture with an alpha of its own has no such chunk.
            let fits = matches!(colour, Colour::Grey | Colour::Rgb) && samples.len() == colour.channels();
            self.clear = Some(fits.then_some(samples)?);
        }
        Some(())
    }
}

pub(super) fn crc32(bytes: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut at = 0;
        while at < table.len() {
            let (mut sum, mut bit) = (at as u32, 0);
            while bit < 8 {
                sum = if sum & 1 == 1 { sum >> 1 ^ 0xedb8_8320 } else { sum >> 1 };
                bit += 1;
            }
            table[at] = sum;
            at += 1;
        }
        table
    };
    !bytes.iter().fold(!0, |sum, byte| sum >> 8 ^ TABLE[usize::from(sum as u8 ^ byte)])
}

/// `picture` as a file. Each line is what changed since the one above it, which is little on a page or in a drawing.
pub(super) fn encode(picture: &Picture) -> Option<Vec<u8>> {
    let [width, height] = [picture.width, picture.height].map(|side| side as usize);
    if picture.rgba.is_empty() || held([width, height, 4])? != picture.rgba.len() {
        return None;
    }
    let is_clear = picture.rgba.iter().skip(3).step_by(4).any(|alpha| *alpha != OPAQUE);
    let (kind, taken) = if is_clear { (6, 4) } else { (2, 3) };
    let mut lines = Vec::with_capacity(held([height, width * taken + 1])?);
    let mut above = vec![0_u8; width * 4];
    for row in picture.rgba.chunks_exact(width * 4) {
        const UP: u8 = 2;
        lines.push(UP);
        let pixels = row.as_chunks::<4>().0.iter().zip(above.as_chunks::<4>().0);
        lines.extend(pixels.flat_map(|(now, above)| (0..taken).map(move |part| now[part].wrapping_sub(above[part]))));
        above.copy_from_slice(row);
    }

    let mut packed = vec![0x78, 0x01];
    packed.extend(deflate(&lines));
    packed.extend(adler32(&lines).to_be_bytes());

    let mut head = [picture.width.to_be_bytes(), picture.height.to_be_bytes()].concat();
    head.extend([8, kind, 0, 0, 0]);
    let mut file = SIGNATURE.to_vec();
    for (name, data) in [(b"IHDR", &head), (b"IDAT", &packed), (b"IEND", &Vec::new())] {
        file.extend(u32::try_from(data.len()).ok()?.to_be_bytes());
        let from = file.len();
        file.extend_from_slice(name);
        file.extend_from_slice(data);
        file.extend(crc32(&file[from..]).to_be_bytes());
    }
    Some(file)
}

/// The bits of a packed stream, the lowest of a byte first (RFC 1951, 3.1.1).
#[derive(Default)]
struct Bits {
    done: Vec<u8>,
    open: u64,
    count: u32,
}

impl Bits {
    fn put(&mut self, value: u32, count: u32) {
        self.open |= u64::from(value) << self.count;
        self.count += count;
        while self.count >= 8 {
            self.done.push(self.open as u8);
            self.open >>= 8;
            self.count -= 8;
        }
    }

    /// A code, which stands there from its highest bit.
    fn code(&mut self, code: u32, count: u32) {
        self.put(code.reverse_bits() >> (32 - count), count);
    }

    /// A byte or a length in the fixed codes (RFC 1951, 3.2.6).
    fn symbol(&mut self, symbol: u32) {
        match symbol {
            0..=143 => self.code(0x30 + symbol, 8),
            144..=255 => self.code(0x190 + symbol - 144, 9),
            256..=279 => self.code(symbol - 256, 7),
            _ => self.code(0xc0 + symbol - 280, 8),
        }
    }
}

/// How far back a packed stream names what was there before, and the shortest and the longest it says of it at once.
const REACH: usize = 32 * 1024;
const SHORTEST: usize = 4;
const LONGEST: usize = 258;

/// Where in `bytes` something begins that begins again later.
struct Beginnings<'a> {
    bytes: &'a [u8],
    /// The last place of each beginning, by a number made of it.
    last: Vec<u32>,
    /// The place before each one that is still within reach.
    before: Vec<u32>,
}

impl<'a> Beginnings<'a> {
    const NUMBERS: u32 = 15;
    const NOWHERE: u32 = u32::MAX;

    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, last: vec![Self::NOWHERE; 1 << Self::NUMBERS], before: vec![Self::NOWHERE; REACH] }
    }

    /// Notes what begins at `at` and returns the last place where that did, as far as its number tells.
    fn note(&mut self, at: usize) -> Option<usize> {
        let start = self.bytes.get(at..at + SHORTEST)?.try_into().ok()?;
        let number = u32::from_le_bytes(start).wrapping_mul(0x9e37_79b1) >> (32 - Self::NUMBERS);
        let earlier = std::mem::replace(&mut self.last[number as usize], at as u32);
        self.before[at % REACH] = earlier;
        (earlier != Self::NOWHERE).then_some(earlier as usize)
    }

    fn before(&self, at: usize) -> Option<usize> {
        let earlier = self.before[at % REACH];
        (earlier != Self::NOWHERE).then_some(earlier as usize)
    }

    /// How much of what begins at `at` was there before, and how far back.
    fn seen(&mut self, at: usize) -> Option<(usize, usize)> {
        /// How many places are looked at.
        const LOOKS: usize = 8;
        let ahead = &self.bytes[at..self.bytes.len().min(at + LONGEST)];
        let (mut longest, mut earlier) = ((0, 0), self.note(at));
        for _ in 0..LOOKS {
            let Some(from) = earlier.filter(|from| at - from < REACH) else { break };
            let length = ahead.iter().zip(&self.bytes[from..]).take_while(|(now, then)| now == then).count();
            if length > longest.0 {
                longest = (length, at - from);
            }
            if length == ahead.len() {
                break;
            }
            earlier = self.before(from);
        }
        (longest.0 >= SHORTEST).then_some(longest)
    }
}

/// `bytes` packed (RFC 1951): what was there before is named and not said again.
fn deflate(bytes: &[u8]) -> Vec<u8> {
    let (mut bits, mut beginnings) = (Bits::default(), Beginnings::new(bytes));
    // One part, which is the last, in the fixed codes.
    bits.put(0b011, 3);
    let mut at = 0;
    while let Some(byte) = bytes.get(at) {
        let Some((length, distance)) = beginnings.seen(at) else {
            bits.symbol(u32::from(*byte));
            at += 1;
            continue;
        };
        // Both have a code for a range, and say where in it in as many bits as that has (RFC 1951, 3.2.5).
        let (over, back) = (length as u32 - 3, distance as u32 - 1);
        let width = over.checked_ilog2().unwrap_or(0).saturating_sub(2);
        match length {
            LONGEST => bits.symbol(285),
            _ => bits.symbol(257 + 4 * width + (over >> width)),
        }
        if length < LONGEST {
            bits.put(over & ((1 << width) - 1), width);
        }
        let width = back.checked_ilog2().unwrap_or(0).saturating_sub(1);
        bits.code(2 * width + (back >> width), 5);
        bits.put(back & ((1 << width) - 1), width);
        for passed in at + 1..at + length {
            beginnings.note(passed);
        }
        at += length;
    }
    const END: u32 = 256;
    bits.symbol(END);
    // The last byte is filled up.
    bits.put(0, 7);
    bits.done
}

/// The sum at the end of what is packed (RFC 1950, 8.2).
pub(super) fn adler32(bytes: &[u8]) -> u32 {
    const MODULUS: u32 = 65_521;
    let (mut low, mut high) = (1_u32, 0_u32);
    // So many can be added before a sum is too large for its place.
    for part in bytes.chunks(5_552) {
        for byte in part {
            low += u32::from(*byte);
            high += low;
        }
        (low, high) = (low % MODULUS, high % MODULUS);
    }
    high << 16 | low
}

/// Takes the next part of `rest`, with its name, and the sum of both.
fn chunk<'a>(rest: &mut &'a [u8]) -> Option<(&'a [u8], u32)> {
    let (length, named) = rest.split_first_chunk::<4>()?;
    let end = usize::try_from(u32::from_be_bytes(*length)).ok()?.checked_add(4)?;
    let (sum, next) = named.get(end..)?.split_first_chunk::<4>()?;
    *rest = next;
    Some((named.get(..end)?, u32::from_be_bytes(*sum)))
}

/// How many pictures there are in `bytes`, which are played one after the other (PNG, third edition, 4.9). One that does
/// not move is one.
pub(super) fn count(bytes: &[u8]) -> usize {
    let mut rest = bytes.strip_prefix(SIGNATURE).unwrap_or_default();
    let names = std::iter::from_fn(|| chunk(&mut rest)?.0.first_chunk::<4>());
    let mut names = names.take_while(|name| *name != b"IEND");
    // That it moves is said before the picture that stands still, which is only sometimes the first of those that move.
    let (mut moves, mut count) = (false, 0);
    for name in names.by_ref().take_while(|name| *name != b"IDAT") {
        moves |= name == b"acTL";
        count += usize::from(name == b"fcTL");
    }
    if moves { count + names.filter(|name| *name == b"fcTL").count() } else { 1 }
}

/// Decodes a whole picture; one that is cut or altered decodes to nothing.
pub(super) fn decode(bytes: &[u8], cancel: &CancellationToken) -> Option<Picture> {
    let mut rest = bytes.strip_prefix(SIGNATURE)?;
    let mut header: Option<Header> = None;
    let mut colours = Colours::default();
    let mut packed = Vec::new();
    loop {
        let (named, sum) = chunk(&mut rest)?;
        let (name, data) = named.split_first_chunk::<4>()?;
        // A name in lower case says that the pixels are right without the chunk.
        let is_needed = name[0].is_ascii_uppercase() || name == b"tRNS";
        if is_needed && crc32(named) != sum {
            return None;
        }
        match (name, &header) {
            (b"IHDR", None) => header = Some(Header::read(data)?),
            (b"PLTE", Some(_)) => {
                colours.palette =
                    data.as_chunks::<3>().0.iter().map(|entry| [entry[0], entry[1], entry[2], OPAQUE]).collect();
            }
            (b"tRNS", Some(header)) => colours.read_clear(header.colour, data)?,
            (b"IDAT", Some(_)) => packed.extend_from_slice(data),
            (b"IEND", Some(_)) => break,
            _ if is_needed => return None,
            _ => {}
        }
    }
    unpack(&header?, &colours, &packed, cancel)
}

fn unpack(header: &Header, colours: &Colours, packed: &[u8], cancel: &CancellationToken) -> Option<Picture> {
    let mut canvas = Canvas::new(header.width, header.height, cancel)?;
    let passes = header.passes();
    let size = passes.iter().try_fold(0_usize, |size, (width, height, _)| {
        let lines = held([1 + header.row_bytes(*width), *height])?;
        held([size + lines])
    })?;
    let ([method, flags], packed) = packed.split_first_chunk::<2>()?;
    let is_zlib = method & 15 == 8 && flags & 32 == 0 && u16::from_be_bytes([*method, *flags]) % 31 == 0;
    if !is_zlib {
        return None;
    }
    let mut raw = inflate(packed, size, cancel)?.bytes;
    if raw.len() < size {
        return None;
    }
    let mut rest = raw.as_mut_slice();
    let mut row = Vec::with_capacity(header.width * 4);
    // The passes of an interlaced picture fill all of it together.
    let mut whole = if header.interlaced { vec![0; held([header.width, header.height, 4])?] } else { Vec::new() };
    for (width, height, [left, top, across, down]) in passes {
        let line_bytes = 1 + header.row_bytes(width);
        let (lines, others) = rest.split_at_mut(line_bytes * height);
        rest = others;
        let first = vec![0; line_bytes - 1];
        let mut above = first.as_slice();
        for (line, y) in lines.chunks_exact_mut(line_bytes).zip((top..).step_by(down)) {
            let (filter, line) = line.split_first_mut()?;
            unfilter(*filter, line, above, (header.colour.channels() * header.depth / 8).max(1))?;
            above = line;
            row.clear();
            expand(header, colours, line, width, &mut row);
            if !header.interlaced {
                canvas.push(&row)?;
                continue;
            }
            let places = whole.as_chunks_mut::<4>().0.iter_mut().skip(y * header.width + left).step_by(across);
            places.zip(row.as_chunks::<4>().0.iter()).for_each(|(place, pixel)| place.copy_from_slice(pixel));
            if cancel.is_cancelled() {
                return None;
            }
        }
    }
    whole.chunks_exact(header.width * 4).try_for_each(|row| canvas.push(row))?;
    canvas.finish()
}

/// Puts back what `filter` took from `line`: a guess from the byte `step` before, the one above and the one before that.
fn unfilter(filter: u8, line: &mut [u8], above: &[u8], step: usize) -> Option<()> {
    match filter {
        0 => {}
        1 => (step..line.len()).for_each(|at| line[at] = line[at].wrapping_add(line[at - step])),
        2 => line.iter_mut().zip(above).for_each(|(byte, above)| *byte = byte.wrapping_add(*above)),
        3 => {
            for at in 0..line.len() {
                let left = if at < step { 0 } else { u16::from(line[at - step]) };
                line[at] = line[at].wrapping_add(((left + u16::from(above[at])) / 2) as u8);
            }
        }
        4 => {
            for at in 0..line.len() {
                let (left, corner) = if at < step { (0, 0) } else { (line[at - step], above[at - step]) };
                line[at] = line[at].wrapping_add(paeth(left, above[at], corner));
            }
        }
        _ => return None,
    }
    Some(())
}

/// The one of the three that is nearest to `left + above - corner`.
fn paeth(left: u8, above: u8, corner: u8) -> u8 {
    let [a, b, c] = [left, above, corner].map(i16::from);
    let [to_left, to_above, to_corner] = [(b - c).abs(), (a - c).abs(), (a + b - 2 * c).abs()];
    if to_left <= to_above && to_left <= to_corner {
        left
    } else if to_above <= to_corner {
        above
    } else {
        corner
    }
}

/// The sample at `index` of a row, as its bits say it.
fn sample(line: &[u8], index: usize, depth: usize) -> u16 {
    match depth {
        8 => u16::from(line[index]),
        16 => u16::from_be_bytes([line[index * 2], line[index * 2 + 1]]),
        _ => {
            let bit = index * depth;
            u16::from(line[bit / 8]) >> (8 - depth - bit % 8) & ((1 << depth) - 1)
        }
    }
}

/// Adds the pixels of `line` to `row`, four bytes each.
fn expand(header: &Header, colours: &Colours, line: &[u8], width: usize, row: &mut Vec<u8>) {
    let (channels, depth) = (header.colour.channels(), header.depth);
    let most = (1_u32 << depth) - 1;
    // The nearest of the 256 steps.
    let level = |sample: u16| ((u32::from(sample) * 255 + most / 2) / most) as u8;
    for x in 0..width {
        let mut samples = [0; 4];
        samples
            .iter_mut()
            .zip(x * channels..(x + 1) * channels)
            .for_each(|(value, at)| *value = sample(line, at, depth));
        let is_clear = colours.clear.as_ref().is_some_and(|clear| samples[..channels] == clear[..]);
        let alpha = if is_clear { CLEAR } else { OPAQUE };
        let [a, b, c, d] = samples.map(level);
        row.extend_from_slice(&match header.colour {
            Colour::Grey => [a, a, a, alpha],
            Colour::Rgb => [a, b, c, alpha],
            // Decoders show a colour the palette has not as black.
            Colour::Palette => colours.palette.get(usize::from(samples[0])).copied().unwrap_or([0, 0, 0, OPAQUE]),
            Colour::GreyAlpha => [a, a, a, b],
            Colour::Rgba => [a, b, c, d],
        });
    }
}
