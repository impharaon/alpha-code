//! GIF (CompuServe, version 89a): the picture it begins with, which is what stands still of one that moves.

use super::{Canvas, Picture, held};
use crate::convert::inflate::Bits;
use crate::office::CancellationToken;

const EXTENSION: u8 = 0x21;
/// The extension that names the clear colour of the picture behind it.
const CONTROL: u8 = 0xf9;
const IMAGE: u8 = 0x2c;
/// The first row and the step of each pass of an interlaced picture.
const PASSES: [(usize, usize); 4] = [(0, 8), (4, 8), (2, 4), (1, 2)];
const IN_ORDER: [(usize, usize); 1] = [(0, 1)];
const MAX_CODE_BITS: u8 = 12;
const CLEAR: u8 = 0;
const OPAQUE: u8 = 255;

/// What is not read yet.
struct Rest<'a>(&'a [u8]);

impl<'a> Rest<'a> {
    fn bytes(&mut self, count: usize) -> Option<&'a [u8]> {
        let (bytes, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(bytes)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.bytes(N)?.try_into().ok()
    }

    fn number(&mut self) -> Option<usize> {
        self.array().map(|bytes| usize::from(u16::from_le_bytes(bytes)))
    }

    /// The colours that stand here when `flags` say that there are any.
    fn colours(&mut self, flags: u8) -> Option<Option<&'a [[u8; 3]]>> {
        if flags & 0x80 == 0 {
            return Some(None);
        }
        Some(Some(self.bytes(3 << ((flags & 7) + 1))?.as_chunks().0))
    }

    /// Data of any length, which is sent in parts up to an empty one.
    fn data(&mut self) -> Option<Vec<u8>> {
        let mut data = Vec::new();
        loop {
            let [length] = self.array()?;
            if length == 0 {
                return Some(data);
            }
            data.extend_from_slice(self.bytes(usize::from(length))?);
        }
    }

    /// Goes past the next part and says whether that is a picture. `None` at the end of all, and where a part is cut.
    fn is_picture(&mut self) -> Option<bool> {
        let [kind] = self.array()?;
        match kind {
            EXTENSION => self.bytes(1)?,
            IMAGE => {
                let [_, _, _, _, _, _, _, _, flags] = self.array()?;
                self.colours(flags)?;
                self.bytes(1)?
            }
            _ => return None,
        };
        loop {
            let [length] = self.array()?;
            if length == 0 {
                return Some(kind == IMAGE);
            }
            self.bytes(usize::from(length))?;
        }
    }
}

/// How many whole pictures there are in `bytes`, which are played one after the other.
pub(super) fn count(bytes: &[u8]) -> usize {
    let mut rest = Rest(bytes.get(10..).unwrap_or_default());
    let is_gif = rest.array().and_then(|[flags, _, _]| rest.colours(flags)).is_some();
    std::iter::from_fn(|| rest.is_picture()).filter(|is_picture| is_gif && *is_picture).count()
}

/// Decodes the first picture; one that is cut decodes to nothing.
pub(super) fn decode(bytes: &[u8], cancel: &CancellationToken) -> Option<Picture> {
    let mut rest = Rest(bytes.get(6..)?);
    let (width, height) = (rest.number()?, rest.number()?);
    let [flags, _, _] = rest.array()?;
    let of_all = rest.colours(flags)?;
    let mut clear = None;
    loop {
        match rest.array()? {
            [EXTENSION] => {
                let [name] = rest.array()?;
                let data = rest.data()?;
                if let (CONTROL, [flags, _, _, colour]) = (name, data.as_slice()) {
                    clear = (flags & 1 == 1).then_some(*colour);
                }
            }
            [IMAGE] => break,
            _ => return None,
        }
    }
    let (left, top, across, down) = (rest.number()?, rest.number()?, rest.number()?, rest.number()?);
    let [flags] = rest.array()?;
    let colours = rest.colours(flags)?.or(of_all)?;
    let [bits] = rest.array()?;
    let size = held([across, down]).filter(|size| *size > 0)?;
    let numbers = unpack(&rest.data()?, bits, size, cancel)?;
    let mut rows = vec![[].as_slice(); down];
    let passes = if flags & 0x40 == 0 { IN_ORDER.as_slice() } else { &PASSES };
    let order = passes.iter().flat_map(|(first, step)| (*first..down).step_by(*step));
    order.zip(numbers.chunks_exact(across)).for_each(|(y, row)| rows[y] = row);

    // It may cover only a part of the whole.
    let mut canvas = Canvas::new(width, height, cancel)?;
    let mut drawn = vec![[CLEAR; 4]; width];
    for y in 0..height {
        drawn.fill([CLEAR; 4]);
        let row = y.checked_sub(top).and_then(|y| rows.get(y).copied()).unwrap_or_default();
        for (pixel, number) in drawn.iter_mut().skip(left).zip(row) {
            // Black is what other programs show for a number without a colour.
            let [red, green, blue] = colours.get(usize::from(*number)).copied().unwrap_or_default();
            *pixel = [red, green, blue, if Some(*number) == clear { CLEAR } else { OPAQUE }];
        }
        canvas.push(drawn.as_flattened())?;
    }
    canvas.finish()
}

/// The first `size` numbers in `packed`, which is compressed after Lempel, Ziv and Welch: a code is a number of `bits`
/// bits, or stands for a string of them that was there before.
fn unpack(packed: &[u8], bits: u8, size: usize, cancel: &CancellationToken) -> Option<Vec<u8>> {
    if !(1..=8).contains(&bits) {
        return None;
    }
    let forget = 1_usize << bits;
    let (end, first) = (forget + 1, forget + 2);
    let mut codes = Bits::new(packed);
    let mut width = bits + 1;
    let mut numbers = Vec::new();
    // Where each string begins in `numbers`, and its length. The next one is the last that was read and one number more.
    let mut strings: Vec<(usize, usize)> = Vec::new();
    let mut last: Option<(usize, usize)> = None;
    while numbers.len() < size {
        if cancel.is_cancelled() {
            return None;
        }
        let code = usize::from(codes.bits(width)?);
        if code == forget {
            (width, last) = (bits + 1, None);
            strings.clear();
            continue;
        }
        if code == end {
            return None;
        }
        let count = first + strings.len();
        if let Some((from, length)) = last.filter(|_| count < 1 << MAX_CODE_BITS) {
            strings.push((from, length + 1));
            if count + 1 == 1 << width && width < MAX_CODE_BITS {
                width += 1;
            }
        }
        let at = numbers.len();
        let length = if code < forget {
            numbers.push(code as u8);
            1
        } else {
            let (from, length) = *strings.get(code - first)?;
            // One by one: the string that was added just now ends with what it begins with.
            (from..from + length).for_each(|from| numbers.push(numbers[from]));
            length
        };
        last = Some((at, length));
    }
    numbers.truncate(size);
    Some(numbers)
}
