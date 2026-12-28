//! JPEG (ITU-T T.81): Huffman-coded pictures of 8 bits a sample, sequential and progressive.
//!
//! The inverse transform, the smoothing of halved colour and the colour conversion are those of the
//! Independent JPEG Group's decoder, step by step, so a picture has the pixels other programs show.

use super::{Canvas, MAX_HELD_BYTES, Picture, turn};
use crate::office::CancellationToken;

/// The place of each coefficient in its block, in the order they are sent.
const ZIGZAG: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21,
    28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54,
    47, 55, 62, 63,
];
const MARKER: u8 = 0xff;
/// Blocks of all components together one unit of a scan may have.
const MAX_UNIT_BLOCKS: usize = 10;

type Block = [i16; 64];

/// The bits of a scan, the most significant of each byte first. They end before the next marker.
struct Bits<'a> {
    data: &'a [u8],
    next: usize,
    /// The next `count` bits are the lowest ones.
    held: u64,
    count: u32,
}

impl<'a> Bits<'a> {
    const fn new(data: &'a [u8]) -> Self {
        Self { data, next: 0, held: 0, count: 0 }
    }

    /// Holds more than 32 bits, or all that are left before the next marker.
    fn fill(&mut self) {
        while self.count <= 32
            && let Some(byte) = self.data.get(self.next)
        {
            if *byte == MARKER {
                // A zero after it says that it is data.
                if self.data.get(self.next + 1) != Some(&0) {
                    return;
                }
                self.next += 1;
            }
            self.next += 1;
            self.held = self.held << 8 | u64::from(*byte);
            self.count += 8;
        }
    }

    /// The next `count` bits, 16 at most, with zeros for those that are missing.
    fn peek(&mut self, count: u32) -> usize {
        self.fill();
        let all =
            if self.count < count { self.held << (count - self.count) } else { self.held >> (self.count - count) };
        (all & ((1 << count) - 1)) as usize
    }

    fn skip(&mut self, count: u32) -> Option<()> {
        self.count = self.count.checked_sub(count)?;
        Some(())
    }

    fn bits(&mut self, count: u32) -> Option<i32> {
        let value = self.peek(count);
        self.skip(count)?;
        i32::try_from(value).ok()
    }

    /// A number of `size` bits whose first bit is its sign.
    fn signed(&mut self, size: u32) -> Option<i32> {
        if size == 0 {
            return Some(0);
        }
        let value = self.bits(size)?;
        Some(if value < 1 << (size - 1) { value - (1 << size) + 1 } else { value })
    }

    /// Goes to the next marker. Whatever is left before it belongs to nothing.
    fn next_marker(&mut self) -> Option<u8> {
        (self.held, self.count) = (0, 0);
        loop {
            let pair = self.data.get(self.next..)?.first_chunk::<2>()?;
            match pair {
                [MARKER, name @ 1..=0xfe] => {
                    self.next += 2;
                    return Some(*name);
                }
                _ => self.next += 1,
            }
        }
    }
}

const SHORT_CODE_BITS: u32 = 9;

/// The prefix code of a Huffman table.
struct Huffman {
    /// The value and the length of the short code the next bits begin with; 0 when it is longer.
    short: Vec<u16>,
    /// Of each longer length: the first code behind its codes, in 16 bits, and what leads from a code to its value.
    longer: Vec<(u32, i32)>,
    values: Vec<u8>,
}

impl Huffman {
    fn new(counts: &[u8; 16], values: &[u8]) -> Option<Self> {
        let mut short = vec![0_u16; 1 << SHORT_CODE_BITS];
        let mut longer = Vec::new();
        let (mut code, mut index) = (0_u32, 0_usize);
        for (count, length) in counts.iter().zip(1_u32..) {
            let offset = i32::try_from(index).ok()? - i32::try_from(code).ok()?;
            for value in values.get(index..index + usize::from(*count))? {
                if let Some(room) = SHORT_CODE_BITS.checked_sub(length) {
                    let first = (code << room) as usize;
                    let entry = u16::from(*value) << 8 | length as u16;
                    short.get_mut(first..first + (1 << room))?.fill(entry);
                }
                code += 1;
            }
            index += usize::from(*count);
            if code > 1 << length {
                return None;
            }
            if length > SHORT_CODE_BITS {
                longer.push((code << (16 - length), offset));
            }
            code <<= 1;
        }
        Some(Self { short, longer, values: values.to_vec() })
    }

    fn read(&self, bits: &mut Bits<'_>) -> Option<u8> {
        let ahead = bits.peek(16) as u32;
        let entry = *self.short.get((ahead >> (16 - SHORT_CODE_BITS)) as usize)?;
        if entry != 0 {
            bits.skip(u32::from(entry & 0xff))?;
            return Some((entry >> 8) as u8);
        }
        let (length, (_, offset)) =
            (SHORT_CODE_BITS + 1..).zip(&self.longer).find(|(_, (behind, _))| ahead < *behind)?;
        bits.skip(length)?;
        let code = i32::try_from(ahead >> (16 - length)).ok()?;
        self.values.get(usize::try_from(code + offset).ok()?).copied()
    }
}

struct Component {
    id: u8,
    /// Blocks across and down in one unit of the picture.
    across: usize,
    down: usize,
    /// Which table its steps are in, and those steps once its first scan began.
    table: usize,
    steps: Option<[u16; 64]>,
    /// Samples that are part of the picture.
    width: usize,
    height: usize,
    /// Blocks held: whole units of the picture.
    blocks_across: usize,
    /// What scans said so far of every block of a progressive picture.
    blocks: Vec<Block>,
    samples: Vec<u8>,
}

impl Component {
    const fn stride(&self) -> usize {
        self.blocks_across * 8
    }

    /// Puts the samples of `block` in their place.
    fn draw(&mut self, column: usize, row: usize, block: &Block) -> Option<()> {
        let stride = self.stride();
        let from = row * 8 * stride + column * 8;
        let rows = self.samples.get_mut(from..)?.chunks_mut(stride);
        let drawn = transform(block, self.steps.as_ref()?);
        rows.zip(drawn.as_chunks::<8>().0.iter()).for_each(|(row, drawn)| row[..8].copy_from_slice(drawn));
        Some(())
    }
}

struct Frame {
    width: usize,
    height: usize,
    progressive: bool,
    /// The most blocks a component has across and down in a unit.
    across: usize,
    down: usize,
    units_across: usize,
    units_down: usize,
    components: Vec<Component>,
}

impl Frame {
    fn read(data: &[u8], progressive: bool) -> Option<Self> {
        let ([8, h0, h1, w0, w1, count], parts) = data.split_first_chunk::<6>()? else { return None };
        let (width, height) =
            (usize::from(u16::from_be_bytes([*w0, *w1])), usize::from(u16::from_be_bytes([*h0, *h1])));
        let parts = parts.as_chunks::<3>().0;
        if parts.len() != usize::from(*count) || !matches!(count, 1 | 3 | 4) || width == 0 || height == 0 {
            return None;
        }
        let factors = |part: &[u8; 3]| (usize::from(part[1] >> 4), usize::from(part[1] & 15));
        if parts.iter().map(factors).any(|(across, down)| !(1..=4).contains(&across) || !(1..=4).contains(&down)) {
            return None;
        }
        let across = parts.iter().map(|part| factors(part).0).max()?;
        let down = parts.iter().map(|part| factors(part).1).max()?;
        let (units_across, units_down) = (width.div_ceil(across * 8), height.div_ceil(down * 8));
        let mut held = 0;
        let mut components = Vec::new();
        for part in parts {
            let (h, v) = factors(part);
            let blocks = units_across * h * units_down * v;
            held += blocks * 64 * if progressive { 3 } else { 1 };
            if held > MAX_HELD_BYTES {
                return None;
            }
            components.push(Component {
                id: part[0],
                across: h,
                down: v,
                table: usize::from(part[2]),
                steps: None,
                width: (width * h).div_ceil(across),
                height: (height * v).div_ceil(down),
                blocks_across: units_across * h,
                blocks: if progressive { vec![[0; 64]; blocks] } else { Vec::new() },
                samples: vec![0; blocks * 64],
            });
        }
        Some(Self { width, height, progressive, across, down, units_across, units_down, components })
    }
}

/// The tables that stand when a scan begins.
#[derive(Default)]
struct Tables {
    steps: [Option<[u16; 64]>; 4],
    dc: [Option<Huffman>; 4],
    ac: [Option<Huffman>; 4],
    /// Units between two restarts; 0 without any.
    interval: usize,
}

impl Tables {
    fn read_steps(&mut self, mut data: &[u8]) -> Option<()> {
        while let Some((kind, rest)) = data.split_first() {
            let bytes = if kind >> 4 == 0 { 64 } else { 128 };
            let (sent, rest) = rest.split_at_checked(bytes)?;
            let mut steps = [0; 64];
            for (at, place) in ZIGZAG.iter().enumerate() {
                steps[usize::from(*place)] = match bytes {
                    64 => u16::from(sent[at]),
                    _ => u16::from_be_bytes([sent[at * 2], sent[at * 2 + 1]]),
                };
            }
            *self.steps.get_mut(usize::from(kind & 15))? = Some(steps);
            data = rest;
        }
        Some(())
    }

    fn read_codes(&mut self, mut data: &[u8]) -> Option<()> {
        while let Some((kind, rest)) = data.split_first() {
            let (counts, rest) = rest.split_first_chunk::<16>()?;
            let (values, rest) = rest.split_at_checked(counts.iter().map(|count| usize::from(*count)).sum())?;
            let tables = if kind >> 4 == 0 { &mut self.dc } else { &mut self.ac };
            *tables.get_mut(usize::from(kind & 15))? = Some(Huffman::new(counts, values)?);
            data = rest;
        }
        Some(())
    }
}

/// Which coefficients a scan sends, and of which of their bits.
#[derive(Clone, Copy)]
struct Band {
    first: usize,
    last: usize,
    /// Whether an earlier scan sent the higher bits.
    refines: bool,
    low: u32,
}

/// What goes on from block to block of a scan.
struct Scan<'a> {
    bits: Bits<'a>,
    band: Band,
    /// The last mean of each component.
    means: [i32; 4],
    /// Blocks that follow without anything new.
    empty: u32,
}

impl Scan<'_> {
    /// The whole block of a sequential picture.
    fn sequential(&mut self, mean: usize, dc: &Huffman, ac: &Huffman) -> Option<Block> {
        let mut block = [0; 64];
        block[0] = self.mean(mean, dc)? as i16;
        let mut at = 1;
        while at < 64 {
            let sent = ac.read(&mut self.bits)?;
            let (zeros, size) = (usize::from(sent >> 4), u32::from(sent & 15));
            if size == 0 {
                if zeros < 15 {
                    break;
                }
                at += 16;
                continue;
            }
            at += zeros;
            block[usize::from(*ZIGZAG.get(at)?)] = self.bits.signed(size)? as i16;
            at += 1;
        }
        Some(block)
    }

    fn mean(&mut self, component: usize, dc: &Huffman) -> Option<i32> {
        let size = u32::from(dc.read(&mut self.bits)?);
        let change = if size <= 15 { self.bits.signed(size)? } else { return None };
        let mean = self.means.get_mut(component)?;
        *mean = mean.wrapping_add(change);
        Some(*mean)
    }

    /// What this scan adds to a block of a progressive picture.
    fn progressive(
        &mut self,
        block: &mut Block,
        component: usize,
        dc: Option<&Huffman>,
        ac: Option<&Huffman>,
    ) -> Option<()> {
        match (self.band.first, self.band.refines) {
            (0, false) => block[0] = (self.mean(component, dc?)? << self.band.low) as i16,
            (0, true) => block[0] |= (self.bits.bits(1)? << self.band.low) as i16,
            (_, false) => self.begin(block, ac?)?,
            (_, true) => self.refine(block, ac?)?,
        }
        Some(())
    }

    /// The number of blocks from this one on that end here.
    fn run(&mut self, size: u8) -> Option<u32> {
        Some((1 << size) + self.bits.bits(u32::from(size))? as u32)
    }

    fn begin(&mut self, block: &mut Block, ac: &Huffman) -> Option<()> {
        if self.empty > 0 {
            self.empty -= 1;
            return Some(());
        }
        let mut at = self.band.first;
        while at <= self.band.last {
            let sent = ac.read(&mut self.bits)?;
            match (sent >> 4, u32::from(sent & 15)) {
                (15, 0) => at += 16,
                (size, 0) => {
                    self.empty = self.run(size)? - 1;
                    break;
                }
                (zeros, size) => {
                    at += usize::from(zeros);
                    let value = self.bits.signed(size)? << self.band.low;
                    block[usize::from(*ZIGZAG.get(at)?)] = value as i16;
                    at += 1;
                }
            }
        }
        Some(())
    }

    /// One more bit of what is there already, and what begins with this bit.
    fn refine(&mut self, block: &mut Block, ac: &Huffman) -> Option<()> {
        let mut at = self.band.first;
        while self.empty == 0 && at <= self.band.last {
            let sent = ac.read(&mut self.bits)?;
            let (mut zeros, mut new) = (sent >> 4, 0);
            if sent & 15 != 0 {
                let sign = if self.bits.bits(1)? == 1 { 1 } else { -1 };
                new = sign << self.band.low;
            } else if zeros < 15 {
                self.empty = self.run(zeros)?;
                break;
            }
            while at <= self.band.last {
                let coefficient = &mut block[usize::from(ZIGZAG[at])];
                if *coefficient != 0 {
                    self.add_bit(coefficient)?;
                } else if zeros == 0 {
                    *coefficient = new;
                    break;
                } else {
                    zeros -= 1;
                }
                at += 1;
            }
            at += 1;
        }
        if self.empty > 0 {
            for place in ZIGZAG.get(at..=self.band.last).unwrap_or_default() {
                let coefficient = &mut block[usize::from(*place)];
                if *coefficient != 0 {
                    self.add_bit(coefficient)?;
                }
            }
            self.empty -= 1;
        }
        Some(())
    }

    fn add_bit(&mut self, coefficient: &mut i16) -> Option<()> {
        let bit = 1_i16 << self.band.low;
        if self.bits.bits(1)? == 1 && *coefficient & bit == 0 {
            *coefficient = coefficient.wrapping_add(if *coefficient > 0 { bit } else { -bit });
        }
        Some(())
    }
}

/// Decodes a whole picture; one that is cut decodes to nothing.
pub(super) fn decode(bytes: &[u8], cancel: &CancellationToken) -> Option<Picture> {
    let mut tables = Tables::default();
    let mut frame: Option<Frame> = None;
    let (mut transform, mut held) = (None, None);
    let mut reader = Bits::new(bytes);
    let mut is_drawn = false;
    if reader.next_marker()? != 0xd8 {
        return None;
    }
    loop {
        let marker = match reader.next_marker() {
            Some(marker) => marker,
            // Nothing but the last marker may be missing, and a progressive picture would lack detail then.
            None if is_drawn => break,
            None => return None,
        };
        // These stand alone.
        match marker {
            0x01 | 0xd0..=0xd7 => continue,
            0xd9 => break,
            _ => {}
        }
        let (length, rest) = bytes.get(reader.next..)?.split_first_chunk::<2>()?;
        let length = usize::from(u16::from_be_bytes(*length)).checked_sub(2)?;
        let data = rest.get(..length)?;
        reader.next += 2 + length;
        match marker {
            0xc0..=0xc2 if frame.is_none() => frame = Some(Frame::read(data, marker == 0xc2)?),
            0xc4 => tables.read_codes(data)?,
            // Another frame, or one that is lossless or coded with arithmetic.
            0xc0..=0xcf => return None,
            0xdb => tables.read_steps(data)?,
            0xdd => tables.interval = usize::from(u16::from_be_bytes(*data.first_chunk()?)),
            0xda => {
                let frame = frame.as_mut()?;
                read_scan(frame, &tables, data, &mut reader, cancel)?;
                is_drawn = !frame.progressive;
            }
            0xe1 => held = held.or_else(|| turn(data)),
            0xee => transform = data.strip_prefix(b"Adobe").and_then(|adobe| adobe.get(6)).copied(),
            _ => {}
        }
    }
    let mut frame = frame?;
    if frame.progressive {
        for component in &mut frame.components {
            let blocks = std::mem::take(&mut component.blocks);
            for (row, blocks) in blocks.chunks_exact(component.blocks_across).enumerate() {
                if cancel.is_cancelled() {
                    return None;
                }
                blocks.iter().enumerate().try_for_each(|(column, block)| component.draw(column, row, block))?;
            }
        }
    }
    // Not every component of the picture was sent.
    if frame.components.iter().any(|component| component.steps.is_none()) {
        return None;
    }
    let picture = paint(&frame, transform, cancel)?;
    match held {
        Some(turn @ 2..) => upright(&picture, turn, cancel),
        _ => Some(picture),
    }
}

/// `picture`, which was taken with the camera held as `turn` says, the way the photographer saw it.
fn upright(picture: &Picture, turn: u32, cancel: &CancellationToken) -> Option<Picture> {
    let (width, height) = (picture.width as usize, picture.height as usize);
    let is_on_its_side = turn >= 5;
    let (across, down) = if is_on_its_side { (height, width) } else { (width, height) };
    let pixels = picture.rgba.as_chunks::<4>().0;
    let mut canvas = Canvas::new(across, down, cancel)?;
    let mut row = vec![[0; 4]; across];
    for y in 0..down {
        for (x, pixel) in row.iter_mut().enumerate() {
            let (x, y) = if is_on_its_side { (y, x) } else { (x, y) };
            let x = if matches!(turn, 2 | 3 | 7 | 8) { width - 1 - x } else { x };
            let y = if matches!(turn, 3 | 4 | 6 | 7) { height - 1 - y } else { y };
            *pixel = pixels[y * width + x];
        }
        canvas.push(row.as_flattened())?;
    }
    canvas.finish()
}

fn read_scan(
    frame: &mut Frame,
    tables: &Tables,
    data: &[u8],
    reader: &mut Bits<'_>,
    cancel: &CancellationToken,
) -> Option<()> {
    let (count, data) = data.split_first()?;
    let (sent, data) = data.split_at_checked(usize::from(*count) * 2)?;
    let [first, last, bits] = *data.first_chunk::<3>()?;
    let mut parts = Vec::new();
    for part in sent.as_chunks::<2>().0.iter() {
        let index = frame.components.iter().position(|component| component.id == part[0])?;
        let component = &mut frame.components[index];
        if component.steps.is_none() {
            component.steps = Some((*tables.steps.get(component.table)?)?);
        }
        let dc = tables.dc.get(usize::from(part[1] >> 4))?.as_ref();
        let ac = tables.ac.get(usize::from(part[1] & 15))?.as_ref();
        if parts.iter().any(|(known, _, _)| *known == index) {
            return None;
        }
        parts.push((index, dc, ac));
    }
    let band =
        Band { first: usize::from(first), last: usize::from(last), refines: bits >> 4 != 0, low: u32::from(bits & 15) };
    let of_unit = |(index, _, _): &(usize, _, _)| frame.components[*index].across * frame.components[*index].down;
    // Means are sent apart from the rest, and the rest of one component at a time.
    let is_right = if frame.progressive {
        let fits = if band.first == 0 { band.last == 0 } else { band.last >= band.first && parts.len() == 1 };
        fits && band.last < 64 && band.low < 14
    } else {
        true
    };
    if parts.is_empty() || !is_right || (parts.len() > 1 && parts.iter().map(of_unit).sum::<usize>() > MAX_UNIT_BLOCKS)
    {
        return None;
    }
    // A component that is sent alone has no more blocks than its samples need.
    let (units_across, units_down) = match parts.as_slice() {
        [(index, _, _)] => {
            let component = &frame.components[*index];
            (component.width.div_ceil(8), component.height.div_ceil(8))
        }
        _ => (frame.units_across, frame.units_down),
    };
    let alone = parts.len() == 1;
    let bits = Bits { data: reader.data, next: reader.next, held: 0, count: 0 };
    let mut scan = Scan { bits, band, means: [0; 4], empty: 0 };
    for unit in 0..units_across * units_down {
        if tables.interval > 0 && unit > 0 && unit % tables.interval == 0 {
            let name = scan.bits.next_marker()?;
            if usize::from(name) != 0xd0 + (unit / tables.interval - 1) % 8 {
                return None;
            }
            (scan.means, scan.empty) = ([0; 4], 0);
        }
        let (column, row) = (unit % units_across, unit / units_across);
        if column == 0 && cancel.is_cancelled() {
            return None;
        }
        for (index, dc, ac) in &parts {
            let component = &mut frame.components[*index];
            let (across, down) = if alone { (1, 1) } else { (component.across, component.down) };
            for part in 0..across * down {
                let (column, row) = (column * across + part % across, row * down + part / across);
                if frame.progressive {
                    let block = component.blocks.get_mut(row * component.blocks_across + column)?;
                    scan.progressive(block, *index, *dc, *ac)?;
                } else {
                    let block = scan.sequential(*index, (*dc)?, (*ac)?)?;
                    component.draw(column, row, &block)?;
                }
            }
        }
    }
    // Bits that are held never reach beyond the next marker.
    reader.next = scan.bits.next;
    Some(())
}

/// The samples of a block of coefficients: the accurate integer transform of the IJG (`jidctint.c`).
fn transform(block: &Block, steps: &[u16; 64]) -> [u8; 64] {
    const EVEN: u32 = 13 - 2;
    let mut held = [0_i64; 64];
    for column in 0..8 {
        let input: [i64; 8] =
            std::array::from_fn(|row| i64::from(block[row * 8 + column]) * i64::from(steps[row * 8 + column]));
        let output = transform_line(input);
        for (row, value) in output.into_iter().enumerate() {
            held[row * 8 + column] = (value + (1 << (EVEN - 1))) >> EVEN;
        }
    }
    const DOWN: u32 = 13 + 2 + 3;
    let mut samples = [0; 64];
    for (line, drawn) in held.as_chunks::<8>().0.iter().zip(samples.as_chunks_mut::<8>().0.iter_mut()) {
        let output = transform_line(std::array::from_fn(|column| line[column]));
        for (sample, value) in drawn.iter_mut().zip(output) {
            *sample = (((value + (1 << (DOWN - 1))) >> DOWN) + 128).clamp(0, 255) as u8;
        }
    }
    samples
}

/// Eight points of the transform, scaled up by 13 bits.
fn transform_line(input: [i64; 8]) -> [i64; 8] {
    let [zero, one, two, three, four, five, six, seven] = input;
    let shared = (two + six) * 4433;
    let (low, high) = (shared - six * 15137, shared + two * 6270);
    let (sum, difference) = ((zero + four) << 13, (zero - four) << 13);
    let even = [sum + high, difference + low, difference - low, sum - high];

    let all = (seven + three + five + one) * 9633;
    let (outer, inner) = ((seven + one) * -7373, (five + three) * -20995);
    let (threes, ones) = ((seven + three) * -16069 + all, (five + one) * -3196 + all);
    let odd = [
        one * 12299 + outer + ones,
        three * 25172 + inner + threes,
        five * 16819 + inner + ones,
        seven * 2446 + outer + threes,
    ];
    let mut output = [0; 8];
    for at in 0..4 {
        output[at] = even[at] + odd[at];
        output[7 - at] = even[at] - odd[at];
    }
    output
}

/// One row of a component as wide as the picture. Colour that was halved is smoothed: a pixel is three
/// parts the sample it lies in and one part the nearest other one.
fn widen(frame: &Frame, component: &Component, y: usize, sums: &mut Vec<i32>, row: &mut Vec<u8>) {
    let (across, down) = (frame.across / component.across, frame.down / component.down);
    let is_whole = across * component.across == frame.across && down * component.down == frame.down;
    let line = |y: usize| {
        let from = y.min(component.height - 1) * component.stride();
        &component.samples[from..from + component.width]
    };
    row.clear();
    let smooth_across = across == 2 && component.width > 2;
    match (across, down) {
        (1, 1) if is_whole => row.extend_from_slice(&line(y)[..frame.width]),
        (1 | 2, 1 | 2) if is_whole && (across == 1 || smooth_across) => {
            sums.clear();
            let near = line(y / down);
            if down == 1 {
                sums.extend(near.iter().map(|sample| i32::from(*sample)));
            } else {
                let far = if y.is_multiple_of(2) { line((y / 2).saturating_sub(1)) } else { line(y / 2 + 1) };
                sums.extend(near.iter().zip(far).map(|(near, far)| i32::from(*near) * 3 + i32::from(*far)));
            }
            let is_even = y.is_multiple_of(2);
            let last = sums.len() - 1;
            for x in 0..frame.width {
                let near = sums[x / across];
                let sample = match (across, down) {
                    (1, _) => (near + if is_even { 1 } else { 2 }) >> 2,
                    (_, down) => {
                        let is_left = x.is_multiple_of(2);
                        let far = if is_left { (x / 2).saturating_sub(1) } else { (x / 2 + 1).min(last) };
                        let sum = near * 3 + sums[far];
                        match (down, is_left) {
                            (1, true) => (sum + 1) >> 2,
                            (1, false) => (sum + 2) >> 2,
                            (_, true) => (sum + 8) >> 4,
                            (_, false) => (sum + 7) >> 4,
                        }
                    }
                };
                row.push(sample as u8);
            }
        }
        _ => {
            let line = line(y * component.down / frame.down);
            row.extend((0..frame.width).map(|x| line[x * component.across / frame.across]));
        }
    }
}

fn paint(frame: &Frame, transform: Option<u8>, cancel: &CancellationToken) -> Option<Picture> {
    let ids: Vec<u8> = frame.components.iter().map(|component| component.id).collect();
    let has_luminance = match (ids.as_slice(), transform) {
        (_, Some(transform)) => transform != 0,
        // Without a word about it four colours are inks, and three are what they are called.
        ([_, _, _, _], None) | (b"RGB", None) => false,
        (_, None) => true,
    };
    let mut canvas = Canvas::new(frame.width, frame.height, cancel)?;
    let mut rows = vec![Vec::with_capacity(frame.width); frame.components.len()];
    let (mut sums, mut drawn) = (Vec::new(), Vec::with_capacity(frame.width * 4));
    for y in 0..frame.height {
        for (component, row) in frame.components.iter().zip(&mut rows) {
            widen(frame, component, y, &mut sums, row);
        }
        drawn.clear();
        match rows.as_slice() {
            [grey] => grey.iter().for_each(|grey| drawn.extend_from_slice(&[*grey, *grey, *grey, 255])),
            [a, b, c, others @ ..] => {
                for (x, ((a, b), c)) in a.iter().zip(b).zip(c).enumerate() {
                    let [r, g, b] = if has_luminance { rgb([*a, *b, *c]) } else { [*a, *b, *c] };
                    let Some(black) = others.first().map(|row| row[x]) else {
                        drawn.extend_from_slice(&[r, g, b, 255]);
                        continue;
                    };
                    // Adobe writes how much light is left and not how much ink there is. What comes from
                    // luminance is the light already.
                    let light = |ink: u8| if transform.is_some() { ink } else { 255 - ink };
                    let colours = if has_luminance { [r, g, b].map(|colour| 255 - colour) } else { [r, g, b] };
                    let of_black = u16::from(light(black));
                    let [r, g, b] = colours.map(|colour| ((u16::from(light(colour)) * of_black + 127) / 255) as u8);
                    drawn.extend_from_slice(&[r, g, b, 255]);
                }
            }
            _ => return None,
        }
        canvas.push(&drawn)?;
    }
    canvas.finish()
}

/// The colour of a luminance and two chrominances (JFIF), in the 16 fraction bits of the IJG.
fn rgb([y, blue, red]: [u8; 3]) -> [u8; 3] {
    const HALF: i32 = 1 << 15;
    let (y, blue, red) = (i32::from(y), i32::from(blue) - 128, i32::from(red) - 128);
    let clip = |value: i32| value.clamp(0, 255) as u8;
    [
        clip(y + ((91_881 * red + HALF) >> 16)),
        clip(y + ((-22_554 * blue - 46_802 * red + HALF) >> 16)),
        clip(y + ((116_130 * blue + HALF) >> 16)),
    ]
}
