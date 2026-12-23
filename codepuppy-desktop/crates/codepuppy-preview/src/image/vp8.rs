//! The key frame of a VP8 stream (RFC 6386), which is a lossy WebP picture.
//!
//! The whole frame is predicted and corrected first, from neighbours nobody smoothed yet, and its edges
//! are smoothed after that.

use super::held;
use super::vp8_tables::{AC_STEPS, BLOCK_MODES, COEFFICIENT_UPDATES, Coefficients, DC_STEPS, DEFAULT_COEFFICIENTS};
use crate::office::CancellationToken;

/// The place of each coefficient in its block, in the order they are sent.
const ZIGZAG: [usize; 16] = [0, 1, 4, 8, 5, 2, 3, 6, 9, 12, 13, 10, 7, 11, 14, 15];
/// The band each coefficient is in; one more, because the last one looks at what would follow.
const BANDS: [usize; 17] = [0, 1, 2, 3, 6, 4, 5, 6, 6, 6, 6, 6, 6, 6, 6, 7, 0];
/// What is known of the bits of large coefficients, by their size.
const LARGE: [&[u8]; 4] = [
    &[173, 148, 140],
    &[176, 155, 140, 135],
    &[180, 157, 141, 134, 130],
    &[254, 254, 243, 230, 196, 177, 153, 140, 133, 130, 129],
];
const EVEN: u8 = 128;
/// What stands above the picture and to the left of it.
const ABOVE: u8 = 127;
const LEFT: u8 = 129;

/// The arithmetic decoder of the format (7).
struct Bools<'a> {
    data: &'a [u8],
    next: usize,
    /// The next `count` bits, from the highest place down.
    held: u64,
    count: u32,
    range: u32,
    /// More was read than there is.
    is_cut: bool,
}

impl<'a> Bools<'a> {
    const fn new(data: &'a [u8]) -> Self {
        Self { data, next: 0, held: 0, count: 0, range: 255, is_cut: false }
    }

    /// A bit that is 0 `chance` times in 256.
    fn read(&mut self, chance: u8) -> bool {
        if self.count < 8 {
            while self.count <= 56 {
                let byte = self.data.get(self.next).copied();
                if byte.is_none() && self.count >= 8 {
                    break;
                }
                self.is_cut |= byte.is_none();
                self.held |= u64::from(byte.unwrap_or_default()) << (56 - self.count);
                self.count += 8;
                self.next += 1;
            }
        }
        let split = 1 + (((self.range - 1) * u32::from(chance)) >> 8);
        let is_one = self.held >= u64::from(split) << 56;
        if is_one {
            self.held -= u64::from(split) << 56;
            self.range -= split;
        } else {
            self.range = split;
        }
        // Back to a range with its highest bit set.
        let shift = self.range.leading_zeros() - 24;
        self.range <<= shift;
        self.held <<= shift;
        self.count -= shift;
        is_one
    }

    fn flag(&mut self) -> bool {
        self.read(EVEN)
    }

    fn number(&mut self, bits: u8) -> i32 {
        (0..bits).fold(0, |number, _| number << 1 | i32::from(self.flag()))
    }

    /// A number with its sign behind it.
    fn signed(&mut self, bits: u8) -> i32 {
        let number = self.number(bits);
        if self.flag() { -number } else { number }
    }

    /// The same if it is there at all.
    fn optional(&mut self, bits: u8) -> Option<i32> {
        self.flag().then(|| self.signed(bits))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Dc,
    Vertical,
    Horizontal,
    /// Along both edges at once.
    True,
}

impl Mode {
    /// What a large block counts as for the modes of small ones beside it.
    const fn as_small(self) -> u8 {
        match self {
            Self::Dc => DC,
            Self::True => TRUE,
            Self::Vertical => VERTICAL,
            Self::Horizontal => HORIZONTAL,
        }
    }
}

/// The modes of a small block, as the tables count them.
const DC: u8 = 0;
const TRUE: u8 = 1;
const VERTICAL: u8 = 2;
const HORIZONTAL: u8 = 3;
const LEFT_DOWN: u8 = 4;
const RIGHT_DOWN: u8 = 5;
const VERTICAL_RIGHT: u8 = 6;
const VERTICAL_LEFT: u8 = 7;
const HORIZONTAL_DOWN: u8 = 8;
const HORIZONTAL_UP: u8 = 9;

fn read_small_mode(bits: &mut Bools<'_>, above: u8, left: u8) -> u8 {
    let chances = &BLOCK_MODES[usize::from(above)][usize::from(left)];
    let mut is = |at: usize| bits.read(chances[at]);
    if !is(0) {
        DC
    } else if !is(1) {
        TRUE
    } else if !is(2) {
        VERTICAL
    } else if !is(3) {
        if !is(4) {
            HORIZONTAL
        } else if is(5) {
            VERTICAL_RIGHT
        } else {
            RIGHT_DOWN
        }
    } else if !is(6) {
        LEFT_DOWN
    } else if !is(7) {
        VERTICAL_LEFT
    } else if is(8) {
        HORIZONTAL_UP
    } else {
        HORIZONTAL_DOWN
    }
}

/// How coarse the coefficients of a block are: the mean, then the others.
#[derive(Clone, Copy, Default)]
struct Steps {
    luma: [i32; 2],
    means: [i32; 2],
    chroma: [i32; 2],
}

impl Steps {
    fn new(base: i32, changes: [i32; 5]) -> Self {
        let dc = |change: i32, last: i32| i32::from(DC_STEPS[(base + change).clamp(0, last) as usize]);
        let ac = |change: i32| i32::from(AC_STEPS[(base + change).clamp(0, 127) as usize]);
        let [luma_dc, means_dc, means_ac, chroma_dc, chroma_ac] = changes;
        Self {
            luma: [dc(luma_dc, 127), ac(0)],
            means: [dc(means_dc, 127) * 2, (ac(means_ac) * 155 / 100).max(8)],
            chroma: [dc(chroma_dc, 117), ac(chroma_ac)],
        }
    }
}

/// How the edges of a block are smoothed; a limit of 0 leaves them alone.
#[derive(Clone, Copy, Default)]
struct Smoothing {
    limit: i32,
    inner: i32,
    /// From which step on an edge is one of the picture itself.
    high: i32,
    /// Whether the edges of its small blocks are smoothed too.
    has_small: bool,
}

/// What the header of the frame says for all its blocks.
struct Header {
    /// How likely each part of the frame is, when blocks say which they are in.
    parts: Option<[u8; 3]>,
    steps: [Steps; 4],
    is_simple: bool,
    /// By part, and by whether the block is predicted in small ones.
    smoothing: [[Smoothing; 2]; 4],
    coefficients: Coefficients,
    /// How likely a block has no coefficients, when blocks say so.
    empty: Option<u8>,
}

impl Header {
    /// Reads the header, and into how many streams the coefficients are divided.
    fn read(bits: &mut Bools<'_>) -> (Self, usize) {
        // The colour space, and that nothing has to be clipped, make no difference here.
        bits.number(2);
        let (mut parts, mut is_absolute) = (None, false);
        let (mut part_steps, mut part_levels) = ([0; 4], [0; 4]);
        let is_divided = bits.flag();
        if is_divided {
            let (has_parts, has_values) = (bits.flag(), bits.flag());
            if has_values {
                is_absolute = bits.flag();
                part_steps = std::array::from_fn(|_| bits.optional(7).unwrap_or_default());
                part_levels = std::array::from_fn(|_| bits.optional(6).unwrap_or_default());
            }
            if has_parts {
                parts = Some(std::array::from_fn(|_| if bits.flag() { bits.number(8) as u8 } else { 255 }));
            }
        }
        let is_simple = bits.flag();
        let (level, sharpness) = (bits.number(6), bits.number(3));
        let (mut of_key_frame, mut of_small) = (0, 0);
        if bits.flag() && bits.flag() {
            let changes: [i32; 8] = std::array::from_fn(|_| bits.optional(6).unwrap_or_default());
            (of_key_frame, of_small) = (changes[0], changes[4]);
        }
        let streams = 1 << bits.number(2);
        let base = bits.number(7);
        let changes = std::array::from_fn(|_| bits.optional(4).unwrap_or_default());
        // What the frame leaves for the next one.
        bits.flag();
        let mut coefficients = DEFAULT_COEFFICIENTS;
        let chances = coefficients.iter_mut().flatten().flatten().flatten();
        for (chance, update) in chances.zip(COEFFICIENT_UPDATES.iter().flatten().flatten().flatten()) {
            if bits.read(*update) {
                *chance = bits.number(8) as u8;
            }
        }
        let empty = bits.flag().then(|| bits.number(8) as u8);
        let of_part = |values: [i32; 4], base: i32, part: usize| match (is_divided, is_absolute) {
            (true, true) => values[part],
            (true, false) => values[part] + base,
            (false, _) => base,
        };
        let smoothing = |part: usize, is_small: bool| {
            let level_of = of_part(part_levels, level, part) + of_key_frame + if is_small { of_small } else { 0 };
            let level_of = level_of.clamp(0, 63);
            if level == 0 || level_of == 0 {
                return Smoothing::default();
            }
            let mut inner = level_of;
            if sharpness > 0 {
                inner = (inner >> if sharpness > 4 { 2 } else { 1 }).min(9 - sharpness);
            }
            let inner = inner.max(1);
            let high = i32::from(level_of >= 15) + i32::from(level_of >= 40);
            Smoothing { limit: 2 * level_of + inner, inner, high, has_small: is_small }
        };
        let header = Self {
            parts,
            steps: std::array::from_fn(|part| Steps::new(of_part(part_steps, base, part), changes)),
            is_simple,
            smoothing: std::array::from_fn(|part| [smoothing(part, false), smoothing(part, true)]),
            coefficients,
            empty,
        };
        (header, streams)
    }
}

/// How large a coefficient of more than 1 is.
fn read_large(bits: &mut Bools<'_>, chance: &[u8; 11]) -> i32 {
    if !bits.read(chance[3]) {
        return if bits.read(chance[4]) { 3 + i32::from(bits.read(chance[5])) } else { 2 };
    }
    if !bits.read(chance[6]) {
        return if bits.read(chance[7]) {
            7 + 2 * i32::from(bits.read(165)) + i32::from(bits.read(145))
        } else {
            5 + i32::from(bits.read(159))
        };
    }
    let is_high = bits.read(chance[8]);
    let size = usize::from(is_high) * 2 + usize::from(bits.read(chance[9 + usize::from(is_high)]));
    let more = LARGE[size].iter().fold(0, |number, chance| number << 1 | i32::from(bits.read(*chance)));
    3 + (8 << size) + more
}

type Block = [i32; 16];

/// Reads the coefficients of a small block from `first` on; whether there are any.
fn read_block(
    bits: &mut Bools<'_>,
    chances: &[[[u8; 11]; 3]; 8],
    before: usize,
    steps: [i32; 2],
    first: usize,
    block: &mut Block,
) -> bool {
    let mut at = first;
    let mut chance = &chances[BANDS[at]][before];
    while at < 16 {
        if !bits.read(chance[0]) {
            return at > first;
        }
        while !bits.read(chance[1]) {
            at += 1;
            if at == 16 {
                return true;
            }
            chance = &chances[BANDS[at]][0];
        }
        let is_large = bits.read(chance[2]);
        let size = if is_large { read_large(bits, chance) } else { 1 };
        let value = if bits.flag() { -size } else { size } * steps[usize::from(at > 0)];
        // No encoder sends more than 16 bits hold.
        block[ZIGZAG[at]] = i32::from(value as i16);
        at += 1;
        chance = &chances[BANDS[at]][if is_large { 2 } else { 1 }];
    }
    true
}

/// The sixteen means of a large block from the coefficients they are sent in (14.3).
fn means_of(block: &Block) -> Block {
    let mut held = [0; 16];
    for at in 0..4 {
        let [one, two, three, four] = [0, 4, 8, 12].map(|row| block[row + at]);
        let (outer, inner) = (one + four, two + three);
        let (inner_change, outer_change) = (two - three, one - four);
        held[at] = outer + inner;
        held[4 + at] = outer_change + inner_change;
        held[8 + at] = outer - inner;
        held[12 + at] = outer_change - inner_change;
    }
    let mut means = [0; 16];
    for (line, means) in held.as_chunks::<4>().0.iter().zip(means.as_chunks_mut::<4>().0.iter_mut()) {
        let first = line[0] + 3;
        let (outer, inner) = (first + line[3], line[1] + line[2]);
        let (inner_change, outer_change) = (line[1] - line[2], first - line[3]);
        means[0] = (outer + inner) >> 3;
        means[1] = (outer_change + inner_change) >> 3;
        means[2] = (outer - inner) >> 3;
        means[3] = (outer_change - inner_change) >> 3;
    }
    means
}

/// Four points of the transform of a small block (14.4).
fn transform_line([one, two, three, four]: [i32; 4]) -> [i32; 4] {
    // By the square root of two, times the cosine and the sine of an eighth of a turn.
    let cosine = |value: i32| (value.wrapping_mul(20_091) >> 16) + value;
    let sine = |value: i32| value.wrapping_mul(35_468) >> 16;
    let (sum, difference) = (one + three, one - three);
    let (low, high) = (sine(two) - cosine(four), cosine(two) + sine(four));
    [sum + high, difference + low, difference - low, sum - high]
}

/// The samples of one component, for whole blocks.
struct Plane {
    samples: Vec<u8>,
    stride: usize,
}

impl Plane {
    fn new(across: usize, down: usize, size: usize) -> Self {
        Self { samples: vec![0; across * down * size * size], stride: across * size }
    }

    /// `N` samples above the one at `x` and `y`.
    fn above<const N: usize>(&self, x: usize, y: usize) -> [u8; N] {
        if y == 0 { [ABOVE; N] } else { std::array::from_fn(|at| self.samples[(y - 1) * self.stride + x + at]) }
    }

    fn left<const N: usize>(&self, x: usize, y: usize) -> [u8; N] {
        if x == 0 { [LEFT; N] } else { std::array::from_fn(|at| self.samples[(y + at) * self.stride + x - 1]) }
    }

    fn corner(&self, x: usize, y: usize) -> u8 {
        match (x, y) {
            (_, 0) => ABOVE,
            (0, _) => LEFT,
            _ => self.samples[(y - 1) * self.stride + x - 1],
        }
    }

    /// Predicts the `N` by `N` samples at `x` and `y` from those above and to the left (12.2, 12.3).
    fn predict<const N: usize>(&mut self, x: usize, y: usize, mode: Mode) {
        let (above, left, corner) = (self.above::<N>(x, y), self.left::<N>(x, y), self.corner(x, y));
        let sum = |edge: [u8; N]| edge.into_iter().map(u32::from).sum::<u32>();
        let half = N as u32 / 2;
        // An edge of the picture says nothing of the mean.
        let mean = match (x, y) {
            (0, 0) => 128,
            (0, _) => (sum(above) + half) / N as u32,
            (_, 0) => (sum(left) + half) / N as u32,
            _ => (sum(above) + sum(left) + N as u32) / (2 * N as u32),
        };
        for (row, left) in left.into_iter().enumerate() {
            let from = (y + row) * self.stride + x;
            let line = &mut self.samples[from..from + N];
            match mode {
                Mode::Dc => line.fill(mean as u8),
                Mode::Vertical => line.copy_from_slice(&above),
                Mode::Horizontal => line.fill(left),
                Mode::True => {
                    line.iter_mut().zip(above).for_each(|(sample, above)| *sample = along(above, left, corner))
                }
            }
        }
    }

    /// The same for a small block. `right` are the four samples above that follow its own.
    fn predict_small(&mut self, x: usize, y: usize, mode: u8, right: [u8; 4]) {
        let (above, left, corner) = (self.above::<4>(x, y), self.left::<4>(x, y), self.corner(x, y));
        // The edge from the lowest sample on the left to the last one above.
        let mut edge = [0; 13];
        edge[..4].copy_from_slice(&[left[3], left[2], left[1], left[0]]);
        edge[4] = corner;
        edge[5..9].copy_from_slice(&above);
        edge[9..].copy_from_slice(&right);
        let two = |at: usize| (u32::from(edge[at]) + u32::from(edge[at + 1])).div_ceil(2) as u8;
        // Around the sample at `at`; the last one stands for what would follow it.
        let three = |at: usize| {
            let [before, here, after] = [at - 1, at, (at + 1).min(12)].map(|at| u32::from(edge[at]));
            ((before + 2 * here + after + 2) / 4) as u8
        };
        // Down the left side, where the lowest one stands for what would follow it.
        let up = |at: usize| match at {
            0 | 2 | 4 => two(2 - at / 2),
            1 | 3 => three(2 - at / 2),
            5 => ((u32::from(edge[1]) + 3 * u32::from(edge[0]) + 2) / 4) as u8,
            _ => edge[0],
        };
        let mean = (above.into_iter().chain(left).map(u32::from).sum::<u32>() + 4) / 8;
        for row in 0..4 {
            for column in 0..4 {
                let sample = match mode {
                    TRUE => along(above[column], left[row], corner),
                    VERTICAL => three(5 + column),
                    HORIZONTAL if row == 3 => up(5),
                    HORIZONTAL => three(3 - row),
                    LEFT_DOWN => three(6 + row + column),
                    RIGHT_DOWN => three(4 + column - row),
                    VERTICAL_RIGHT => match (row, column) {
                        (3, 0) => three(2),
                        (2, 0) => three(3),
                        (row, column) if row % 2 == 0 => two(4 + column - row / 2),
                        (row, column) => three(4 + column - row / 2),
                    },
                    VERTICAL_LEFT => match (row, column) {
                        (2, 3) => three(10),
                        (3, 3) => three(11),
                        (row, column) if row % 2 == 0 => two(5 + column + row / 2),
                        (row, column) => three(6 + column + row / 2),
                    },
                    HORIZONTAL_DOWN => match 2 * row as isize - column as isize {
                        -3 => three(6),
                        -2 => three(5),
                        -1 => three(4),
                        at if at % 2 == 0 => two(3 - at as usize / 2),
                        at => three(3 - at as usize / 2),
                    },
                    HORIZONTAL_UP => up(2 * row + column),
                    _ => mean as u8,
                };
                self.samples[(y + row) * self.stride + x + column] = sample;
            }
        }
    }

    /// Adds what the coefficients of a small block say to its prediction.
    fn correct(&mut self, x: usize, y: usize, block: &Block) {
        if block.iter().all(|coefficient| *coefficient == 0) {
            return;
        }
        let columns: [[i32; 4]; 4] =
            std::array::from_fn(|at| transform_line([block[at], block[4 + at], block[8 + at], block[12 + at]]));
        for row in 0..4 {
            let mut line = columns.map(|column| column[row]);
            line[0] += 4;
            let from = (y + row) * self.stride + x;
            for (sample, change) in self.samples[from..from + 4].iter_mut().zip(transform_line(line)) {
                *sample = clip(i32::from(*sample) + (change >> 3));
            }
        }
    }

    /// Smooths across an edge of `length` samples from `at` on. Samples of a line across the edge are
    /// `step` apart, and the lines `next` (15).
    fn smooth(&mut self, at: usize, (step, next): (usize, usize), length: usize, smoothing: Smoothing, edge: Edge) {
        let Smoothing { limit, inner, high, .. } = smoothing;
        let limit = if edge.is_outer() { limit + 4 } else { limit };
        for at in (at..).step_by(next).take(length) {
            let line: [i32; 8] = match edge {
                // The samples further away are not looked at, and may not be there.
                Edge::SimpleOuter | Edge::SimpleInner => {
                    std::array::from_fn(|place| i32::from(self.samples[at + place.clamp(2, 5) * step - 4 * step]))
                }
                _ => std::array::from_fn(|place| i32::from(self.samples[at + place * step - 4 * step])),
            };
            let [p3, p2, p1, p0, q0, q1, q2, q3] = line;
            if 4 * (p0 - q0).abs() + (p1 - q1).abs() > 2 * limit + 1 {
                continue;
            }
            let mut set = |place: usize, value: i32| self.samples[at + place * step - 4 * step] = clip(value);
            let near = |value: i32| value.clamp(-128, 127);
            let is_high = (p1 - p0).abs() > high || (q1 - q0).abs() > high;
            if matches!(edge, Edge::SimpleOuter | Edge::SimpleInner) {
                let change = near(3 * (q0 - p0) + near(p1 - q1));
                set(3, p0 + (near(change + 3) >> 3));
                set(4, q0 - (near(change + 4) >> 3));
                continue;
            }
            let steps = [p3 - p2, p2 - p1, p1 - p0, q3 - q2, q2 - q1, q1 - q0];
            if steps.into_iter().any(|step| step.abs() > inner) {
                continue;
            }
            if is_high {
                let change = near(3 * (q0 - p0) + near(p1 - q1));
                set(3, p0 + (near(change + 3) >> 3));
                set(4, q0 - (near(change + 4) >> 3));
            } else if edge == Edge::Outer {
                let change = near(3 * (q0 - p0) + near(p1 - q1));
                for (place, share) in [(3, 27), (2, 18), (1, 9)] {
                    let change = (share * change + 63) >> 7;
                    set(place, line[place] + change);
                    set(7 - place, line[7 - place] - change);
                }
            } else {
                let change = near(3 * (q0 - p0));
                let more = near(change + 4) >> 3;
                set(3, p0 + (near(change + 3) >> 3));
                set(4, q0 - more);
                set(2, p1 + ((more + 1) >> 1));
                set(5, q1 - ((more + 1) >> 1));
            }
        }
    }
}

/// Which edge is smoothed, and how.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Edge {
    /// Between two large blocks.
    Outer,
    /// Between two small ones of the same.
    Inner,
    /// The same with only the two samples beside the edge.
    SimpleOuter,
    SimpleInner,
}

impl Edge {
    const fn is_outer(self) -> bool {
        matches!(self, Self::Outer | Self::SimpleOuter)
    }
}

fn clip(value: i32) -> u8 {
    value.clamp(0, 255) as u8
}

fn along(above: u8, left: u8, corner: u8) -> u8 {
    clip(i32::from(above) + i32::from(left) - i32::from(corner))
}

/// What is known of the blocks beside the next one: the mode of each small one and whether it has
/// coefficients. Four of luma, then two of each chroma, and at last the means.
#[derive(Clone, Copy, Default)]
struct Beside {
    modes: [u8; 4],
    has: [bool; 9],
}

pub(super) struct Frame {
    width: usize,
    height: usize,
    luma: Plane,
    chroma: [Plane; 2],
}

/// The size in the header of a key frame; `None` for anything else.
pub(super) fn size(data: &[u8]) -> Option<(usize, usize)> {
    let [first, _, _, 0x9d, 0x01, 0x2a, w0, w1, h0, h1] = *data.first_chunk::<10>()? else { return None };
    let side = |low, high| usize::from(u16::from_le_bytes([low, high]) & 0x3fff);
    let size = (side(w0, w1), side(h0, h1));
    // A key frame, of a version that is known, that is to be shown.
    (first & 1 == 0 && first >> 1 & 7 <= 3 && first >> 4 & 1 == 1 && size.0 > 0 && size.1 > 0).then_some(size)
}

/// Decodes a whole frame; one that is cut decodes to nothing.
pub(super) fn decode(data: &[u8], cancel: &CancellationToken) -> Option<Frame> {
    let (width, height) = size(data)?;
    let first = usize::from(data[0] >> 5) | usize::from(data[1]) << 3 | usize::from(data[2]) << 11;
    let (modes, rest) = data.get(10..)?.split_at_checked(first)?;
    let mut modes = Bools::new(modes);
    let (header, count) = Header::read(&mut modes);
    let (sizes, mut rest) = rest.split_at_checked((count - 1) * 3)?;
    let mut streams = Vec::new();
    for size in sizes.as_chunks::<3>().0.iter() {
        let size = usize::from(size[0]) | usize::from(size[1]) << 8 | usize::from(size[2]) << 16;
        let (stream, others) = rest.split_at_checked(size)?;
        streams.push(Bools::new(stream));
        rest = others;
    }
    streams.push(Bools::new(rest));

    let (across, down) = (width.div_ceil(16), height.div_ceil(16));
    // A block has 256 samples of luma and 64 of either chroma.
    held([across, down, 256 + 2 * 64])?;
    let chroma = [(); 2].map(|()| Plane::new(across, down, 8));
    let mut frame = Frame { width, height, luma: Plane::new(across, down, 16), chroma };
    let mut above = vec![Beside::default(); across];
    let mut smoothing = Vec::with_capacity(across * down);
    for row in 0..down {
        let stream = &mut streams[row % count];
        let mut left = Beside::default();
        for (column, above) in above.iter_mut().enumerate() {
            smoothing.push(frame.read_large_block(&header, &mut modes, stream, (column, row), above, &mut left));
        }
        if modes.is_cut || stream.is_cut || cancel.is_cancelled() {
            return None;
        }
    }
    for (at, smoothing) in smoothing.into_iter().enumerate().filter(|(_, smoothing)| smoothing.limit > 0) {
        frame.smooth(at % across, at / across, smoothing, header.is_simple);
    }
    Some(frame)
}

impl Frame {
    /// Reads, predicts and corrects one block of 16 by 16 pixels; how its edges are smoothed later.
    fn read_large_block(
        &mut self,
        header: &Header,
        modes: &mut Bools<'_>,
        stream: &mut Bools<'_>,
        (column, row): (usize, usize),
        above: &mut Beside,
        left: &mut Beside,
    ) -> Smoothing {
        let part = header.parts.map_or(0, |chances| {
            let is_high = modes.read(chances[0]);
            usize::from(is_high) * 2 + usize::from(modes.read(chances[1 + usize::from(is_high)]))
        });
        let mut is_empty = header.empty.is_some_and(|chance| modes.read(chance));
        let large = if !modes.read(145) {
            None
        } else if !modes.read(156) {
            Some(if modes.read(163) { Mode::Vertical } else { Mode::Dc })
        } else {
            Some(if modes.read(128) { Mode::True } else { Mode::Horizontal })
        };
        let mut small = [0; 16];
        match large {
            Some(mode) => (above.modes, left.modes) = ([mode.as_small(); 4], [mode.as_small(); 4]),
            None => {
                for (at, small) in small.iter_mut().enumerate() {
                    *small = read_small_mode(modes, above.modes[at % 4], left.modes[at / 4]);
                    (above.modes[at % 4], left.modes[at / 4]) = (*small, *small);
                }
            }
        }
        let chroma = if !modes.read(142) {
            Mode::Dc
        } else if !modes.read(114) {
            Mode::Vertical
        } else if modes.read(183) {
            Mode::True
        } else {
            Mode::Horizontal
        };

        let mut blocks = [[0; 16]; 24];
        if is_empty {
            // A block without means says nothing of those beside it.
            let kept = if large.is_some() { 9 } else { 8 };
            above.has[..kept].fill(false);
            left.has[..kept].fill(false);
        } else {
            read_coefficients(header, stream, &header.steps[part], large.is_some(), above, left, &mut blocks);
            is_empty = blocks.iter().flatten().all(|coefficient| *coefficient == 0);
        }

        let (x, y) = (column * 16, row * 16);
        if let Some(mode) = large {
            self.luma.predict::<16>(x, y, mode);
        }
        // Small blocks on the right see what is above the next large one, all four of them the same.
        let right = if y > 0 && x + 16 == self.luma.stride {
            [self.luma.samples[y * self.luma.stride - 1]; 4]
        } else {
            self.luma.above::<4>(x + 16, y)
        };
        for (at, block) in blocks[..16].iter().enumerate() {
            let (x, y) = (x + at % 4 * 4, y + at / 4 * 4);
            if large.is_none() {
                let right = if at % 4 == 3 { right } else { self.luma.above::<4>(x + 4, y) };
                self.luma.predict_small(x, y, small[at], right);
            }
            self.luma.correct(x, y, block);
        }
        for (plane, blocks) in self.chroma.iter_mut().zip(blocks[16..].as_chunks::<4>().0.iter()) {
            let (x, y) = (column * 8, row * 8);
            plane.predict::<8>(x, y, chroma);
            for (at, block) in blocks.iter().enumerate() {
                plane.correct(x + at % 2 * 4, y + at / 2 * 4, block);
            }
        }
        let mut smoothing = header.smoothing[part][usize::from(large.is_none())];
        smoothing.has_small |= !is_empty;
        smoothing
    }

    /// Smooths the edges of one large block: on its left, between its columns, above it, between its rows.
    fn smooth(&mut self, column: usize, row: usize, smoothing: Smoothing, is_simple: bool) {
        let (outer, inner) =
            if is_simple { (Edge::SimpleOuter, Edge::SimpleInner) } else { (Edge::Outer, Edge::Inner) };
        let [blue, red] = &mut self.chroma;
        let planes = [(&mut self.luma, 16), (blue, 8), (red, 8)];
        // The simple way leaves the colours alone.
        for (plane, size) in planes.into_iter().take(if is_simple { 1 } else { 3 }) {
            let stride = plane.stride;
            let at = row * size * stride + column * size;
            for ((is_first, along), step) in [((column == 0, (1, stride)), 1), ((row == 0, (stride, 1)), stride)] {
                if !is_first {
                    plane.smooth(at, along, size, smoothing, outer);
                }
                if smoothing.has_small {
                    for place in (4..size).step_by(4) {
                        plane.smooth(at + place * step, along, size, smoothing, inner);
                    }
                }
            }
        }
    }

    /// Writes the pixels of row `y`, four bytes each. A pixel takes nine parts of sixteen of its colour
    /// from the sample it lies in and the rest from the three nearest others.
    pub(super) fn draw(&self, y: usize, drawn: &mut Vec<u8>) {
        let last = self.height.div_ceil(2) - 1;
        let far = |at: usize, last: usize| {
            if at.is_multiple_of(2) { (at / 2).saturating_sub(1) } else { (at / 2 + 1).min(last) }
        };
        let line = |plane: &'_ Plane, row: usize| row * plane.stride..row * plane.stride + self.width.div_ceil(2);
        let rows = [y / 2, far(y, last)];
        let lines = self.chroma.each_ref().map(|plane| rows.map(|row| &plane.samples[line(plane, row)]));
        let luma = &self.luma.samples[y * self.luma.stride..][..self.width];
        let last = self.width.div_ceil(2) - 1;
        drawn.clear();
        for (x, luma) in luma.iter().enumerate() {
            let beside = far(x, last);
            let [blue, red] = lines.map(|[near, other]| {
                let [here, across, down, both] =
                    [near[x / 2], near[beside], other[x / 2], other[beside]].map(i32::from);
                (((here + 3 * (across + down) + both + 8) >> 3) + here) >> 1
            });
            drawn.extend_from_slice(&rgb(i32::from(*luma), blue, red));
        }
    }
}

fn read_coefficients(
    header: &Header,
    stream: &mut Bools<'_>,
    steps: &Steps,
    has_means: bool,
    above: &mut Beside,
    left: &mut Beside,
    blocks: &mut [Block; 24],
) {
    let mut read = |kind: usize, (up, side): (usize, usize), steps: [i32; 2], first: usize, block: &mut Block| {
        let before = usize::from(above.has[up]) + usize::from(left.has[side]);
        let has = read_block(stream, &header.coefficients[kind], before, steps, first, block);
        (above.has[up], left.has[side]) = (has, has);
    };
    let (luma, colours) = blocks.split_at_mut(16);
    let (kind, first) = if has_means { (0, 1) } else { (3, 0) };
    let mut means = [0; 16];
    if has_means {
        read(1, (8, 8), steps.means, 0, &mut means);
        means = means_of(&means);
    }
    for (at, block) in luma.iter_mut().enumerate() {
        read(kind, (at % 4, at / 4), steps.luma, first, block);
        if has_means {
            block[0] = means[at];
        }
    }
    for (at, block) in colours.iter_mut().enumerate() {
        let plane = 4 + at / 4 * 2;
        read(2, (plane + at % 2, plane + at % 4 / 2), steps.chroma, 0, block);
    }
}

/// The colour of a luminance and two chrominances of the range of television, in 6 fraction bits.
fn rgb(luma: i32, blue: i32, red: i32) -> [u8; 4] {
    let part = |value: i32, share: i32| (value * share) >> 8;
    let luma = part(luma, 19_077);
    [
        clip((luma + part(red, 26_149) - 14_234) >> 6),
        clip((luma - part(blue, 6_419) - part(red, 13_320) + 8_708) >> 6),
        clip((luma + part(blue, 33_050) - 17_685) >> 6),
        255,
    ]
}
