//! WebP (RFC 9649): the container, and its pictures as they are, with their alpha.

use super::vp8;
use super::vp8l;
use super::{Canvas, Picture};
use crate::convert::inflate::Bits;
use crate::office::CancellationToken;

/// The parts of a container, each with its name.
struct Chunks<'a>(&'a [u8]);

impl<'a> Chunks<'a> {
    /// The next part; `None` behind the last one, and inside one that is cut.
    fn next(&mut self) -> Option<(&'a [u8; 4], &'a [u8])> {
        let (name, rest) = self.0.split_first_chunk::<4>()?;
        let (size, rest) = rest.split_first_chunk::<4>()?;
        let size = usize::try_from(u32::from_le_bytes(*size)).ok()?;
        let content = rest.get(..size)?;
        // One of an odd size is followed by a byte that says nothing.
        self.0 = rest.get(size + size % 2..).unwrap_or_default();
        Some((name, content))
    }
}

fn side(bytes: [u8; 3]) -> usize {
    let [low, middle, high] = bytes.map(usize::from);
    (high << 16 | middle << 8 | low) + 1
}

/// Decodes a whole picture, or the first one of an animation that covers all of it. One that is cut
/// decodes to nothing.
pub(super) fn decode(bytes: &[u8], cancel: &CancellationToken) -> Option<Picture> {
    let mut chunks = Chunks(bytes.get(12..)?);
    let (mut size, mut alpha) = (None, None);
    loop {
        let (name, content) = chunks.next()?;
        match (name, content) {
            (b"VP8X", [_, _, _, _, w0, w1, w2, h0, h1, h2, ..]) => {
                size = Some((side([*w0, *w1, *w2]), side([*h0, *h1, *h2])))
            }
            // Where it stands, its size and how long it is shown come before its own parts.
            (b"ANMF", content) => chunks = Chunks(content.get(16..)?),
            (b"ALPH", content) => alpha = Some(content),
            (b"VP8L", content) => return lossless(content, size, cancel),
            (b"VP8 ", content) => return lossy(content, alpha, size, cancel),
            _ => {}
        }
    }
}

fn lossless(data: &[u8], whole: Option<(usize, usize)>, cancel: &CancellationToken) -> Option<Picture> {
    let ((width, height), mut bits) = vp8l::open(data)?;
    if whole.is_some_and(|whole| whole != (width, height)) {
        return None;
    }
    let mut canvas = Canvas::new(width, height, cancel)?;
    let pixels = vp8l::read_stream(&mut bits, (width, height), cancel)?;
    let mut drawn = Vec::with_capacity(width * 4);
    for row in pixels.chunks_exact(width) {
        drawn.clear();
        drawn.extend(row.iter().flat_map(|pixel| {
            let [blue, green, red, alpha] = pixel.to_le_bytes();
            [red, green, blue, alpha]
        }));
        canvas.push(&drawn)?;
    }
    canvas.finish()
}

fn lossy(
    data: &[u8],
    alpha: Option<&[u8]>,
    whole: Option<(usize, usize)>,
    cancel: &CancellationToken,
) -> Option<Picture> {
    let (width, height) = vp8::size(data)?;
    if whole.is_some_and(|whole| whole != (width, height)) {
        return None;
    }
    let mut canvas = Canvas::new(width, height, cancel)?;
    let alpha = match alpha {
        Some(alpha) => Some(read_alpha(alpha, (width, height), cancel)?),
        None => None,
    };
    let frame = vp8::decode(data, cancel)?;
    let mut drawn = Vec::with_capacity(width * 4);
    for y in 0..height {
        frame.draw(y, &mut drawn);
        if let Some(alpha) = &alpha {
            drawn
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(&alpha[y * width..])
                .for_each(|(pixel, alpha)| pixel[3] = *alpha);
        }
        canvas.push(&drawn)?;
    }
    canvas.finish()
}

/// The alpha of every pixel, which is packed apart from the picture.
fn read_alpha(data: &[u8], (width, height): (usize, usize), cancel: &CancellationToken) -> Option<Vec<u8>> {
    let (kind, data) = data.split_first()?;
    let mut alpha = match kind & 3 {
        0 => data.get(..width * height)?.to_vec(),
        1 => {
            let pixels = vp8l::read_stream(&mut Bits::new(data), (width, height), cancel)?;
            pixels.into_iter().map(|pixel| (pixel >> 8) as u8).collect()
        }
        _ => return None,
    };
    let filter = kind >> 2 & 3;
    if filter == 0 {
        return Some(alpha);
    }
    // Each is what differs from a guess: the one to the left, the one above, or where both lead.
    for at in 1..alpha.len() {
        let guess = match (at % width, at / width) {
            (_, 0) => alpha[at - 1],
            (0, _) => alpha[at - width],
            _ => match filter {
                1 => alpha[at - 1],
                2 => alpha[at - width],
                _ => {
                    let [left, above, corner] = [at - 1, at - width, at - width - 1].map(|at| i16::from(alpha[at]));
                    (left + above - corner).clamp(0, 255) as u8
                }
            },
        };
        alpha[at] = alpha[at].wrapping_add(guess);
    }
    Some(alpha)
}
