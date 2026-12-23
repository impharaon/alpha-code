//! Lossless WebP (RFC 9649, 3): a stream of pixels, also used for the alpha of a lossy picture.

use super::held;
use crate::convert::inflate::{Bits, Code};
use crate::office::CancellationToken;

const LITERALS: usize = 256;
const LENGTHS: usize = 24;
const DISTANCES: usize = 40;
/// The order the lengths of the code-length code are sent in.
const CODE_LENGTH_ORDER: [usize; 19] = [17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
/// The near pixels the first distance codes mean, to the left and up (3.6.2.2).
const NEAR: [(isize, isize); 120] = [
    (0, 1),
    (1, 0),
    (1, 1),
    (-1, 1),
    (0, 2),
    (2, 0),
    (1, 2),
    (-1, 2),
    (2, 1),
    (-2, 1),
    (2, 2),
    (-2, 2),
    (0, 3),
    (3, 0),
    (1, 3),
    (-1, 3),
    (3, 1),
    (-3, 1),
    (2, 3),
    (-2, 3),
    (3, 2),
    (-3, 2),
    (0, 4),
    (4, 0),
    (1, 4),
    (-1, 4),
    (4, 1),
    (-4, 1),
    (3, 3),
    (-3, 3),
    (2, 4),
    (-2, 4),
    (4, 2),
    (-4, 2),
    (0, 5),
    (3, 4),
    (-3, 4),
    (4, 3),
    (-4, 3),
    (5, 0),
    (1, 5),
    (-1, 5),
    (5, 1),
    (-5, 1),
    (2, 5),
    (-2, 5),
    (5, 2),
    (-5, 2),
    (4, 4),
    (-4, 4),
    (3, 5),
    (-3, 5),
    (5, 3),
    (-5, 3),
    (0, 6),
    (6, 0),
    (1, 6),
    (-1, 6),
    (6, 1),
    (-6, 1),
    (2, 6),
    (-2, 6),
    (6, 2),
    (-6, 2),
    (4, 5),
    (-4, 5),
    (5, 4),
    (-5, 4),
    (3, 6),
    (-3, 6),
    (6, 3),
    (-6, 3),
    (0, 7),
    (7, 0),
    (1, 7),
    (-1, 7),
    (5, 5),
    (-5, 5),
    (7, 1),
    (-7, 1),
    (4, 6),
    (-4, 6),
    (6, 4),
    (-6, 4),
    (2, 7),
    (-2, 7),
    (7, 2),
    (-7, 2),
    (3, 7),
    (-3, 7),
    (7, 3),
    (-7, 3),
    (5, 6),
    (-5, 6),
    (6, 5),
    (-6, 5),
    (8, 0),
    (4, 7),
    (-4, 7),
    (7, 4),
    (-7, 4),
    (8, 1),
    (8, 2),
    (6, 6),
    (-6, 6),
    (8, 3),
    (5, 7),
    (-5, 7),
    (7, 5),
    (-7, 5),
    (8, 4),
    (6, 7),
    (-6, 7),
    (7, 6),
    (-7, 6),
    (8, 5),
    (7, 7),
    (-7, 7),
    (8, 6),
    (8, 7),
];
const BLACK: u32 = 0xff00_0000;

/// The code of one kind of symbol.
enum Symbols {
    /// There is only this one, which takes no bits.
    Only(u16),
    Coded(Code),
}

impl Symbols {
    fn new(lengths: &[u8]) -> Option<Self> {
        let mut used = lengths.iter().zip(0_u16..).filter(|(length, _)| **length > 0);
        let (_, first) = used.next()?;
        if used.next().is_none() {
            return Some(Self::Only(first));
        }
        Code::new(lengths).filter(Code::is_complete).map(Self::Coded)
    }

    fn read(&self, bits: &mut Bits<'_>) -> Option<u16> {
        match self {
            Self::Only(symbol) => Some(*symbol),
            Self::Coded(code) => code.read(bits),
        }
    }
}

/// The code of `count` symbols that comes next.
fn read_symbols(bits: &mut Bits<'_>, count: usize) -> Option<Symbols> {
    let mut lengths = vec![0_u8; count];
    if bits.bits(1)? == 1 {
        let has_second = bits.bits(1)? == 1;
        let first = if bits.bits(1)? == 1 { 8 } else { 1 };
        *lengths.get_mut(usize::from(bits.bits(first)?))? = 1;
        if has_second {
            *lengths.get_mut(usize::from(bits.bits(8)?))? = 1;
        }
        return Symbols::new(&lengths);
    }
    let sent = 4 + usize::from(bits.bits(4)?);
    let mut code_lengths = [0_u8; 19];
    for symbol in CODE_LENGTH_ORDER.into_iter().take(sent) {
        code_lengths[symbol] = bits.bits(3)? as u8;
    }
    let code = Symbols::new(&code_lengths)?;
    let mut left = count;
    if bits.bits(1)? == 1 {
        let size = 2 + 2 * bits.bits(3)? as u8;
        left = 2 + usize::from(bits.bits(size)?);
        if left > count {
            return None;
        }
    }
    let (mut at, mut before) = (0, 8);
    while at < count && left > 0 {
        left -= 1;
        let (length, times) = match code.read(bits)? {
            16 => (before, 3 + bits.bits(2)?),
            17 => (0, 3 + bits.bits(3)?),
            18 => (0, 11 + bits.bits(7)?),
            length => {
                let length = length as u8;
                before = if length == 0 { before } else { length };
                (length, 1)
            }
        };
        let times = usize::from(times);
        lengths.get_mut(at..at + times)?.fill(length);
        at += times;
    }
    Symbols::new(&lengths)
}

/// The five codes the pixels of a part of the picture are in.
struct Group {
    /// Greens, lengths of copies and remembered colours.
    green: Symbols,
    red: Symbols,
    blue: Symbols,
    alpha: Symbols,
    distance: Symbols,
}

impl Group {
    fn read(bits: &mut Bits<'_>, colours: usize) -> Option<Self> {
        Some(Self {
            green: read_symbols(bits, LITERALS + LENGTHS + colours)?,
            red: read_symbols(bits, LITERALS)?,
            blue: read_symbols(bits, LITERALS)?,
            alpha: read_symbols(bits, LITERALS)?,
            distance: read_symbols(bits, DISTANCES)?,
        })
    }
}

/// The number a length or distance symbol begins, from 1 on.
fn read_number(symbol: u16, bits: &mut Bits<'_>) -> Option<usize> {
    if symbol < 4 {
        return Some(usize::from(symbol) + 1);
    }
    let extra = ((symbol - 2) >> 1) as u8;
    let low = extra.min(16);
    let mut number = usize::from(bits.bits(low)?);
    number |= usize::from(bits.bits(extra - low)?) << low;
    Some(((2 + usize::from(symbol & 1)) << extra) + number + 1)
}

/// Which group a pixel is in, for squares of pixels.
struct Parts {
    bits: usize,
    across: usize,
    groups: Vec<u32>,
}

/// The pixels of a picture as they are sent, which is before its transforms are undone.
fn read_pixels(
    bits: &mut Bits<'_>,
    (width, height): (usize, usize),
    has_parts: bool,
    cancel: &CancellationToken,
) -> Option<Vec<u32>> {
    let cache_bits = if bits.bits(1)? == 1 { bits.bits(4)? } else { 0 };
    if cache_bits > 11 {
        return None;
    }
    let parts = if has_parts && bits.bits(1)? == 1 {
        let size = usize::from(bits.bits(3)?) + 2;
        let (across, down) = (width.div_ceil(1 << size), height.div_ceil(1 << size));
        let groups = read_pixels(bits, (across, down), false, cancel)?;
        Some(Parts { bits: size, across, groups: groups.into_iter().map(|pixel| pixel >> 8 & 0xffff).collect() })
    } else {
        None
    };
    let count = parts.as_ref().and_then(|parts| parts.groups.iter().max()).map_or(1, |last| last + 1);
    let mut cache = vec![0_u32; if cache_bits > 0 { 1 << cache_bits } else { 0 }];
    let mut groups = Vec::new();
    for _ in 0..count {
        groups.push(Group::read(bits, cache.len())?);
    }
    let total = width * height;
    let mut pixels: Vec<u32> = Vec::with_capacity(total);
    let remember = |pixel: u32, cache: &mut [u32]| {
        if let Some(entry) =
            cache.get_mut((pixel.wrapping_mul(0x1e35_a7bd) >> (32 - u32::from(cache_bits).max(1))) as usize)
        {
            *entry = pixel;
        }
    };
    let mut next_look = 0;
    while pixels.len() < total {
        let at = pixels.len();
        if at >= next_look {
            if cancel.is_cancelled() {
                return None;
            }
            next_look = at + 64 * 1024;
        }
        let group = match &parts {
            Some(parts) => {
                parts.groups[((at / width) >> parts.bits) * parts.across + ((at % width) >> parts.bits)] as usize
            }
            None => 0,
        };
        let group = groups.get(group)?;
        let symbol = usize::from(group.green.read(bits)?);
        if let Some(remembered) = symbol.checked_sub(LITERALS + LENGTHS) {
            pixels.push(*cache.get(remembered)?);
        } else if let Some(length) = symbol.checked_sub(LITERALS) {
            let length = read_number(length as u16, bits)?;
            let distance = group.distance.read(bits)?;
            let distance = read_number(distance, bits)?;
            let distance = match NEAR.get(distance - 1) {
                Some((left, up)) => (left + up * width as isize).max(1) as usize,
                None => distance - NEAR.len(),
            };
            let start = at.checked_sub(distance)?;
            if length > total - at {
                return None;
            }
            // The copy may overlap what it writes.
            for from in start..start + length {
                let pixel = pixels[from];
                pixels.push(pixel);
                remember(pixel, &mut cache);
            }
        } else {
            let red = u32::from(group.red.read(bits)?);
            let blue = u32::from(group.blue.read(bits)?);
            let alpha = u32::from(group.alpha.read(bits)?);
            let pixel = alpha << 24 | red << 16 | (symbol as u32) << 8 | blue;
            pixels.push(pixel);
            remember(pixel, &mut cache);
        }
    }
    Some(pixels)
}

/// Something the encoder did to the pixels to pack them better.
enum Transform {
    /// Each pixel is what differs from a guess; how to guess is said for squares of pixels.
    Predict {
        bits: usize,
        modes: Vec<u32>,
    },
    /// Red and blue are what differs from a share of the other colours, said for squares as well.
    Colour {
        bits: usize,
        shares: Vec<u32>,
    },
    SubtractGreen,
    /// Greens are places in a palette, more than one to a pixel when it is small.
    Palette {
        colours: Vec<u32>,
        bits: usize,
        width: usize,
    },
}

/// Adds the four channels of two pixels, each by itself.
const fn add(one: u32, other: u32) -> u32 {
    const HALF: u32 = 0x00ff_00ff;
    let low = (one & HALF).wrapping_add(other & HALF) & HALF;
    let high = (one & !HALF).wrapping_add(other & !HALF) & !HALF;
    low | high
}

const fn mean(one: u32, other: u32) -> u32 {
    (((one ^ other) & 0xfefe_fefe) >> 1) + (one & other)
}

fn each(channel: impl Fn(usize) -> i32) -> u32 {
    u32::from_le_bytes(std::array::from_fn(|at| channel(at).clamp(0, 255) as u8))
}

/// The guess for a pixel from the ones to its left, above it, and beside that one.
fn guess(mode: u32, left: u32, above: u32, right: u32, corner: u32) -> u32 {
    let channels = |pixel: u32| pixel.to_le_bytes().map(i32::from);
    match mode {
        1 => left,
        2 => above,
        3 => right,
        4 => corner,
        5 => mean(mean(left, right), above),
        6 => mean(left, corner),
        7 => mean(left, above),
        8 => mean(corner, above),
        9 => mean(above, right),
        10 => mean(mean(left, corner), mean(above, right)),
        11 => {
            let (l, a, c) = (channels(left), channels(above), channels(corner));
            let far =
                |one: [i32; 4], other: [i32; 4]| -> i32 { one.iter().zip(other).map(|(a, b)| (a - b).abs()).sum() };
            if far(a, c) < far(l, c) { left } else { above }
        }
        12 => {
            let (l, a, c) = (channels(left), channels(above), channels(corner));
            each(|at| l[at] + a[at] - c[at])
        }
        13 => {
            let (m, c) = (channels(mean(left, above)), channels(corner));
            each(|at| m[at] + (m[at] - c[at]) / 2)
        }
        _ => BLACK,
    }
}

impl Transform {
    /// Reads the transform that comes next in a picture `width` wide.
    fn read(bits: &mut Bits<'_>, (width, height): (usize, usize), cancel: &CancellationToken) -> Option<(u16, Self)> {
        let kind = bits.bits(2)?;
        let squares = |bits: &mut Bits<'_>| {
            let size = usize::from(bits.bits(3)?) + 2;
            Some((size, read_pixels(bits, (width.div_ceil(1 << size), height.div_ceil(1 << size)), false, cancel)?))
        };
        let transform = match kind {
            0 => squares(bits).map(|(bits, modes)| Self::Predict { bits, modes })?,
            1 => squares(bits).map(|(bits, shares)| Self::Colour { bits, shares })?,
            2 => Self::SubtractGreen,
            _ => {
                let count = usize::from(bits.bits(8)?) + 1;
                let mut colours = read_pixels(bits, (count, 1), false, cancel)?;
                for at in 1..count {
                    colours[at] = add(colours[at], colours[at - 1]);
                }
                let bits = match count {
                    0..=2 => 3,
                    3..=4 => 2,
                    5..=16 => 1,
                    _ => 0,
                };
                Self::Palette { colours, bits, width }
            }
        };
        Some((kind, transform))
    }

    /// The pixels before the encoder did it. They are `width` wide now.
    fn undo(&self, mut pixels: Vec<u32>, width: usize, cancel: &CancellationToken) -> Option<Vec<u32>> {
        match self {
            Self::Predict { bits, modes } => {
                let across = width.div_ceil(1 << bits);
                for at in 0..pixels.len() {
                    let (x, y) = (at % width, at / width);
                    if x == 0 && cancel.is_cancelled() {
                        return None;
                    }
                    let before = match (x, y) {
                        (0, 0) => BLACK,
                        (_, 0) => pixels[at - 1],
                        (0, _) => pixels[at - width],
                        _ => {
                            let mode = modes[(y >> bits) * across + (x >> bits)] >> 8 & 15;
                            // Beside the last pixel of a row stands the first one of the next.
                            let above = at - width;
                            guess(mode, pixels[at - 1], pixels[above], pixels[above + 1], pixels[above - 1])
                        }
                    };
                    pixels[at] = add(pixels[at], before);
                }
            }
            Self::Colour { bits, shares } => {
                let across = width.div_ceil(1 << bits);
                let share =
                    |share: u32, colour: u32| (i32::from(share as u8 as i8) * i32::from(colour as u8 as i8)) >> 5;
                for (at, pixel) in pixels.iter_mut().enumerate() {
                    let shares = shares[((at / width) >> bits) * across + ((at % width) >> bits)];
                    let green = *pixel >> 8;
                    let red = (*pixel >> 16).wrapping_add_signed(share(shares, green)) & 0xff;
                    let blue = pixel.wrapping_add_signed(share(shares >> 8, green) + share(shares >> 16, red)) & 0xff;
                    *pixel = *pixel & 0xff00_ff00 | red << 16 | blue;
                }
            }
            Self::SubtractGreen => {
                for pixel in &mut pixels {
                    let green = *pixel >> 8 & 0xff;
                    *pixel = add(*pixel, green << 16 | green);
                }
            }
            Self::Palette { colours, bits, width: whole } => {
                let (each, mask) = (8 >> bits, (1_u32 << (8 >> bits)) - 1);
                let mut unpacked = Vec::with_capacity(pixels.len() / width * whole);
                for row in pixels.chunks_exact(width) {
                    let place = |x: usize| (row[x >> bits] >> 8 >> ((x & ((1 << bits) - 1)) * each) & mask) as usize;
                    // A place outside the palette is clear.
                    unpacked.extend((0..*whole).map(|x| colours.get(place(x)).copied().unwrap_or_default()));
                }
                return Some(unpacked);
            }
        }
        Some(pixels)
    }
}

/// The pixels of a stream without its header: alpha, red, green and blue from the highest byte down.
pub(super) fn read_stream(bits: &mut Bits<'_>, size: (usize, usize), cancel: &CancellationToken) -> Option<Vec<u32>> {
    let (mut width, height) = size;
    held([width, height, size_of::<u32>()])?;
    let mut transforms: Vec<(u16, Transform)> = Vec::new();
    while bits.bits(1)? == 1 {
        let (kind, transform) = Transform::read(bits, (width, height), cancel)?;
        if transforms.iter().any(|(known, _)| *known == kind) {
            return None;
        }
        if let Transform::Palette { bits, .. } = &transform {
            width = width.div_ceil(1 << bits);
        }
        transforms.push((kind, transform));
    }
    let mut pixels = read_pixels(bits, (width, height), true, cancel)?;
    for (_, transform) in transforms.iter().rev() {
        pixels = transform.undo(pixels, width, cancel)?;
        if let Transform::Palette { width: whole, .. } = transform {
            width = *whole;
        }
    }
    Some(pixels)
}

/// The size in the header of a stream, and the bits after it.
pub(super) fn open(data: &[u8]) -> Option<((usize, usize), Bits<'_>)> {
    let mut bits = Bits::new(data.strip_prefix(&[0x2f])?);
    let size = (usize::from(bits.bits(14)?) + 1, usize::from(bits.bits(14)?) + 1);
    // Whether there is alpha is only a hint; the version is 0.
    (bits.bits(4)? >> 1 == 0).then_some((size, bits))
}
