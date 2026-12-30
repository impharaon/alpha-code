//! What the bytes of an image say about it: its real type, its size and, for a drawing, its words.
//!
//! The header is all [`ImageSummary`] reads of a raster image. Its pixels are decoded by
//! [`decode_picture`], a pure function of the verified bytes that an adapter runs on any thread but the
//! one that draws. It takes PNG, JPEG, WebP and the picture a GIF begins with; anything else, and an image
//! that is cut or altered, has no pixels. A photo is seen as it was taken, however the camera was held.

use std::sync::Arc;

use codepuppy_contracts::entities::WindowId;
use codepuppy_contracts::primitives::Sha256Digest;

use crate::PreviewRequestId;
use crate::content::MediaFormat;
use crate::convert::xml::{Event, Xml};
use crate::office::CancellationToken;

mod gif;
mod jpeg;
mod png;
mod svg;
mod vp8;
mod vp8_tables;
mod vp8l;
mod webp;

/// The most memory one buffer takes: what a decoder holds of an image, and the pixels of a picture. It is
/// the only bound on the size of an image. A decoder that would hold more reads nothing. A picture has
/// every pixel of its image, up to 67 108 864 of them (8192 by 8192); of a larger image as few pixels
/// become one as make it fit. The renderer brings a side that is too long for the graphics card down by
/// itself.
const MAX_HELD_BYTES: usize = 256 * 1024 * 1024;

/// Has the system make a picture (PNG) of a file of this format, with nothing in it that is not in the file. `None`
/// when it cannot, or takes too long.
pub type DrawMedia = fn(&[u8], MediaFormat) -> Option<Vec<u8>>;

/// The pixels of an image as they are drawn: sRGB red, green, blue and straight alpha, rows from the top.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// Four bytes a pixel.
    pub rgba: Arc<[u8]>,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Picture").field("width", &self.width).field("height", &self.height).finish_non_exhaustive()
    }
}

/// What is there of the pixels of an image that is shown.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PictureState {
    /// Images of its type are not decoded; what its bytes say of it is all there is.
    #[default]
    NotDecoded,
    Decoding(PreviewRequestId),
    Drawn(Picture),
    /// The bytes are cut or altered, too large, or nothing could decode them now.
    Unreadable,
}

/// One image whose pixels the adapter decodes with [`decode_picture`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PictureJob {
    pub window: WindowId,
    pub request: PreviewRequestId,
    /// Verified digest of the image; exactly these bytes are decoded.
    pub source_digest: Sha256Digest,
    pub cancel: CancellationToken,
}

/// The room a small picture is drawn in, in pixels. No side of it is zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureRoom {
    /// All of the picture is seen in it.
    Whole(u32, u32),
    /// The picture covers it, and what stands out over it is not seen.
    Covered(u32, u32),
}

impl PictureRoom {
    /// How many pixels across and down become one, so that a picture of this size still has a pixel for each of the
    /// room it is seen in.
    fn step(self, width: u32, height: u32) -> usize {
        let step = match self {
            Self::Whole(across, down) => (width / across).max(height / down),
            Self::Covered(across, down) => (width / across).min(height / down),
        };
        step.max(1) as usize
    }
}

/// An image where it is only shown small.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SmallPicture {
    pub picture: Picture,
    /// Width and height of the image itself.
    pub size: (u32, u32),
}

/// The pixels of `source`, the verified bytes `job` names; `None` when they are no whole image of a type
/// that is decoded, are too large, or the job was cancelled.
pub fn decode_picture(job: &PictureJob, source: &[u8]) -> Option<Picture> {
    pixels_of(source, &job.cancel)
}

/// The pixels of `source` with no more of them than the `rooms` need that it is seen in; `None` where
/// [`decode_picture`] has none, but for a drawing (SVG) and AVIF: those are drawn by `draw`.
pub fn decode_small(source: &[u8], rooms: &[PictureRoom], draw: DrawMedia) -> Option<SmallPicture> {
    let (summary, cancel) = (ImageSummary::of(source), CancellationToken::default());
    if summary.media() == Some(MediaFormat::Svg) {
        return svg::small(source, summary.size, rooms, draw, &cancel);
    }
    let picture = raster_of(source, draw, &cancel)?;
    // A large AVIF is made of parts, and may say the size of one of them first.
    let size = summary.size.filter(|_| summary.is_decoded()).unwrap_or((picture.width, picture.height));
    let (width, height) = (picture.width as usize, picture.height as usize);
    let step = rooms.iter().map(|room| room.step(picture.width, picture.height)).min().unwrap_or(1);
    if step == 1 {
        return Some(SmallPicture { picture, size });
    }
    let sums = vec![[0; 4]; width.div_ceil(step)];
    let mut canvas = Canvas { step, sums, ..Canvas::new(width, height, &cancel)? };
    picture.rgba.chunks_exact(width * 4).try_for_each(|row| canvas.push(row))?;
    Some(SmallPicture { picture: canvas.finish()?, size })
}

/// `source` as a page shows it in its own size, which has a point for each pixel. Of a drawing (SVG) that is the size it
/// says, with two pixels for a point. `None`, too, once `cancel` says that nobody waits for it.
pub(crate) fn decode_shown(source: &[u8], draw: DrawMedia, cancel: &CancellationToken) -> Option<SmallPicture> {
    let summary = ImageSummary::of(source);
    if summary.media() == Some(MediaFormat::Svg) {
        return svg::small(source, summary.size, &[PictureRoom::Whole(u32::MAX, u32::MAX)], draw, cancel);
    }
    let picture = raster_of(source, draw, cancel)?;
    let size = (picture.width, picture.height);
    Some(SmallPicture { picture, size })
}

/// The drawing (SVG) `source` as a page shows it in its own size; `None` for any other image.
pub(crate) fn for_page(source: &[u8]) -> Option<String> {
    let summary = ImageSummary::of(source);
    if summary.media() == Some(MediaFormat::Svg) { svg::for_page(source, summary.size) } else { None }
}

/// The pixels of any image that has some. AVIF is not decoded here: `draw` makes another of it that is.
fn raster_of(source: &[u8], draw: DrawMedia, cancel: &CancellationToken) -> Option<Picture> {
    match ImageSummary::of(source).media() {
        Some(MediaFormat::Avif) => pixels_of(&draw(source, MediaFormat::Avif)?, cancel),
        _ => pixels_of(source, cancel),
    }
}

/// The size of `source` and how many pictures it has, one after the other; `None` for an image of a type that has never
/// more than one, or whose others are not played.
pub(crate) fn pictures_in(source: &[u8]) -> Option<((u32, u32), usize)> {
    let summary = ImageSummary::of(source);
    let count = match summary.media_type? {
        "image/gif" => gif::count(source),
        "image/webp" => webp::count(source),
        "image/png" => png::count(source),
        _ => return None,
    };
    Some((summary.size?, count))
}

/// The pixels of any bytes that are decoded here.
pub(crate) fn pixels_of(source: &[u8], cancel: &CancellationToken) -> Option<Picture> {
    match ImageSummary::of(source).media_type? {
        "image/png" => png::decode(source, cancel),
        "image/jpeg" => jpeg::decode(source, cancel),
        "image/webp" => webp::decode(source, cancel),
        "image/gif" => gif::decode(source, cancel),
        _ => None,
    }
}

/// `picture` with at most `side` pixels across and down, of which as many become one as that takes.
pub(crate) fn within(picture: Picture, side: usize) -> Option<Picture> {
    let [width, height] = [picture.width, picture.height].map(|side| side as usize);
    let step = width.max(height).div_ceil(side);
    if step <= 1 {
        return Some(picture);
    }
    let cancel = CancellationToken::default();
    let sums = vec![[0; 4]; width.div_ceil(step)];
    let mut canvas = Canvas { step, sums, ..Canvas::new(width, height, &cancel)? };
    picture.rgba.chunks(width * 4).try_for_each(|row| canvas.push(row))?;
    canvas.finish()
}

/// The pixels of `source`, a PNG that came from no document of the user but from an application of this computer.
/// `None` when it is none.
pub fn decode_icon(source: &[u8]) -> Option<Picture> {
    png::decode(source, &CancellationToken::default())
}

/// `picture` as a PNG, as large as its pixels are. `None` when these are not as many as it says.
pub(crate) fn png_of(picture: &Picture) -> Option<Vec<u8>> {
    png::encode(picture)
}

/// The bytes of a buffer of these factors; `None` when it would take more than [`MAX_HELD_BYTES`].
pub(crate) fn held<const N: usize>(factors: [usize; N]) -> Option<usize> {
    let bytes = factors.into_iter().try_fold(1_usize, usize::checked_mul)?;
    (bytes <= MAX_HELD_BYTES).then_some(bytes)
}

/// Takes the rows of an image from the top and makes the picture of them, smaller when it has to be.
struct Canvas<'a> {
    width: usize,
    height: usize,
    /// How many pixels across and down become one.
    step: usize,
    /// The sums of the pixels that become one so far, each colour as strong as its alpha.
    sums: Vec<[u64; 4]>,
    taken: usize,
    rgba: Vec<u8>,
    cancel: &'a CancellationToken,
}

impl<'a> Canvas<'a> {
    /// `None` for an image without pixels.
    fn new(width: usize, height: usize, cancel: &'a CancellationToken) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        let fits = |step: &usize| held([width.div_ceil(*step), height.div_ceil(*step), 4]).is_some();
        let step = (1..=width.max(height)).find(fits)?;
        let sums = if step > 1 { vec![[0; 4]; width.div_ceil(step)] } else { Vec::new() };
        Some(Self { width, height, step, sums, taken: 0, rgba: Vec::new(), cancel })
    }

    /// The next row; `None` when nobody waits for the picture any more.
    fn push(&mut self, row: &[u8]) -> Option<()> {
        if self.cancel.is_cancelled() {
            return None;
        }
        if self.taken == 0 {
            // Only now: an image may say any size and have no pixels.
            self.rgba.reserve_exact(self.width.div_ceil(self.step) * self.height.div_ceil(self.step) * 4);
        }
        self.taken += 1;
        if self.step == 1 {
            self.rgba.extend_from_slice(row);
            return Some(());
        }
        for (sums, pixels) in self.sums.iter_mut().zip(row.chunks(self.step * 4)) {
            for pixel in pixels.as_chunks::<4>().0.iter() {
                let alpha = u64::from(pixel[3]);
                (0..3).for_each(|channel| sums[channel] += u64::from(pixel[channel]) * alpha);
                sums[3] += alpha;
            }
        }
        if self.taken.is_multiple_of(self.step) || self.taken == self.height {
            let rows = (self.taken - 1) % self.step + 1;
            for (at, sums) in self.sums.iter_mut().enumerate() {
                let pixels = (rows * self.step.min(self.width - at * self.step)) as u64;
                let [red, green, blue, alpha] = std::mem::take(sums);
                let colours = [red, green, blue].map(|sum| ((sum + alpha / 2) / alpha.max(1)) as u8);
                self.rgba.extend_from_slice(&colours);
                self.rgba.push(((alpha + pixels / 2) / pixels) as u8);
            }
        }
        Some(())
    }

    fn finish(self) -> Option<Picture> {
        let side = |side: usize| u32::try_from(side.div_ceil(self.step)).ok();
        let (width, height) = (side(self.width)?, side(self.height)?);
        let is_whole = self.rgba.len() == width as usize * height as usize * 4;
        is_whole.then(|| Picture { width, height, rgba: Arc::from(self.rgba) })
    }
}

/// How much of a drawing is read for its size and words, and how much of its words is kept.
const MAX_DRAWING_BYTES: usize = 1024 * 1024;
const MAX_WORDS_BYTES: usize = 16 * 1024;

/// The units a drawing says its size in, and how many pixels each has (CSS Values and Units 3, 6.2).
const UNITS: [(&str, f64); 6] =
    [("px", 1.0), ("pt", 96.0 / 72.0), ("mm", 96.0 / 25.4), ("cm", 96.0 / 2.54), ("in", 96.0), ("pc", 16.0)];

/// A verified image as its own bytes describe it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImageSummary {
    /// The type the bytes are, whatever the name says; `None` when they are no known image.
    pub media_type: Option<&'static str>,
    /// Width and height in pixels.
    pub size: Option<(u32, u32)>,
    /// The title, description and labels of a drawing, a line each.
    pub words: String,
    /// `words` is only the first part of them.
    pub truncated: bool,
}

impl ImageSummary {
    /// Whether [`decode_picture`] takes images of this type.
    pub(crate) fn is_decoded(&self) -> bool {
        matches!(self.media_type, Some("image/png" | "image/jpeg" | "image/webp" | "image/gif"))
    }

    /// What it is for a page that shows it, which is asked first: there it moves, or is drawn.
    pub(crate) fn media(&self) -> Option<MediaFormat> {
        MediaFormat::ALL.into_iter().find(|format| format.is_picture() && Some(format.media_type()) == self.media_type)
    }

    pub(crate) fn of(bytes: &[u8]) -> Self {
        let raster = |media_type, size| Self { media_type: Some(media_type), size, ..Self::default() };
        match bytes {
            [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => raster("image/png", png(bytes)),
            [0xff, 0xd8, 0xff, ..] => raster("image/jpeg", jpeg(bytes)),
            [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => raster("image/gif", gif(bytes)),
            [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => raster("image/webp", webp(bytes)),
            _ if is_avif(bytes) => raster("image/avif", avif(bytes)),
            _ => svg(bytes).unwrap_or_default(),
        }
    }
}

/// The unsigned number of `length` bytes at `at`, most significant first.
fn big(bytes: &[u8], at: usize, length: usize) -> Option<u32> {
    Some(bytes.get(at..at.checked_add(length)?)?.iter().fold(0, |number, byte| number << 8 | u32::from(*byte)))
}

/// The same, least significant first.
fn little(bytes: &[u8], at: usize, length: usize) -> Option<u32> {
    let bytes = bytes.get(at..at.checked_add(length)?)?;
    Some(bytes.iter().rev().fold(0, |number, byte| number << 8 | u32::from(*byte)))
}

fn png(bytes: &[u8]) -> Option<(u32, u32)> {
    bytes.get(12..16).filter(|name| *name == b"IHDR")?;
    Some((big(bytes, 16, 4)?, big(bytes, 20, 4)?))
}

fn gif(bytes: &[u8]) -> Option<(u32, u32)> {
    Some((little(bytes, 6, 2)?, little(bytes, 8, 2)?))
}

/// How the camera was held that took a photo, as the photo says it in `segment` (Exif 2.32, tag 274): 1 is upright, and
/// from 5 on what it sent as rows are columns.
fn turn(segment: &[u8]) -> Option<u32> {
    let said = segment.strip_prefix(b"Exif\0\0")?;
    let number: fn(&[u8], usize, usize) -> Option<u32> = match said.get(..4)? {
        b"II*\0" => little,
        b"MM\0*" => big,
        _ => return None,
    };
    let list = usize::try_from(number(said, 4, 4)?).ok()?;
    let count = usize::try_from(number(said, list, 2)?).ok()?;
    let entry = (0..count).map(|index| list + 2 + index * 12).find(|entry| number(said, *entry, 2) == Some(274))?;
    number(said, entry + 8, 2).filter(|turn| (1..=8).contains(turn))
}

/// The size in the frame header, which follows any number of other segments, as the picture is seen.
fn jpeg(bytes: &[u8]) -> Option<(u32, u32)> {
    let (mut at, mut held) = (2, None);
    loop {
        let marker = big(bytes, at, 2)?;
        match marker {
            // Filling between segments.
            0xffff => at += 1,
            0xffc0..=0xffcf if !matches!(marker, 0xffc4 | 0xffc8 | 0xffcc) => {
                let (across, down) = (big(bytes, at + 7, 2)?, big(bytes, at + 5, 2)?);
                return Some(if held >= Some(5) { (down, across) } else { (across, down) });
            }
            0xffc0..=0xfffe if marker != 0xffd9 => {
                let end = at + 2 + usize::try_from(big(bytes, at + 2, 2)?).ok()?;
                if marker == 0xffe1 {
                    held = held.or_else(|| turn(bytes.get(at + 4..end)?));
                }
                at = end;
            }
            _ => return None,
        }
    }
}

fn webp(bytes: &[u8]) -> Option<(u32, u32)> {
    match bytes.get(12..16)? {
        b"VP8 " => Some((little(bytes, 26, 2)? & 0x3fff, little(bytes, 28, 2)? & 0x3fff)),
        b"VP8L" => {
            let packed = little(bytes, 21, 4)?;
            Some(((packed & 0x3fff) + 1, (packed >> 14 & 0x3fff) + 1))
        }
        b"VP8X" => Some((little(bytes, 24, 3)? + 1, little(bytes, 27, 3)? + 1)),
        _ => None,
    }
}

fn iso_box(bytes: &[u8], at: usize, limit: usize) -> Option<([u8; 4], usize, usize)> {
    if at.checked_add(8)? > limit {
        return None;
    }
    let size32 = big(bytes, at, 4)?;
    let kind: [u8; 4] = bytes.get(at + 4..at + 8)?.try_into().ok()?;
    let (header, end) = match size32 {
        0 => (8_usize, limit),
        1 => {
            let hi = u64::from(big(bytes, at + 8, 4)?);
            let lo = u64::from(big(bytes, at + 12, 4)?);
            let size = usize::try_from((hi << 32) | lo).ok()?;
            (16, at.checked_add(size)?)
        }
        n => (8, at.checked_add(usize::try_from(n).ok()?)?),
    };
    (end >= at.checked_add(header)?).then_some((kind, at + header, end.min(limit)))
}

/// ISO BMFF AVIF container: an `ftyp` box whose major or compatible brand is `avif` or `avis`.
fn is_avif(bytes: &[u8]) -> bool {
    let Some((kind, body, end)) = iso_box(bytes, 0, bytes.len()) else { return false };
    if &kind != b"ftyp" {
        return false;
    }
    let is_brand = |brand: &[u8]| matches!(brand, b"avif" | b"avis");
    if bytes.get(body..body.saturating_add(4)).is_some_and(is_brand) {
        return true;
    }
    let compat_start = body.saturating_add(8);
    bytes.get(compat_start..end).is_some_and(|compat| compat.as_chunks::<4>().0.iter().any(|brand| is_brand(brand)))
}

/// Image Spatial Extents (`ispe`) inside `meta -> iprp -> ipco -> ispe`.
fn avif(bytes: &[u8]) -> Option<(u32, u32)> {
    fn find_box(bytes: &[u8], mut at: usize, limit: usize, wanted: &[u8; 4]) -> Option<(usize, usize)> {
        while let Some((kind, body, end)) = iso_box(bytes, at, limit) {
            if &kind == wanted {
                return Some((body, end));
            }
            if end <= at {
                return None;
            }
            at = end;
        }
        None
    }
    let (meta_body, meta_end) = find_box(bytes, 0, bytes.len(), b"meta")?;
    let (iprp_body, iprp_end) = find_box(bytes, meta_body.checked_add(4)?, meta_end, b"iprp")?;
    let (ipco_body, ipco_end) = find_box(bytes, iprp_body, iprp_end, b"ipco")?;
    let (ispe_body, ispe_end) = find_box(bytes, ipco_body, ipco_end, b"ispe")?;
    let dims = ispe_body.checked_add(4)?;
    if dims.checked_add(8)? > ispe_end {
        return None;
    }
    let (width, height) = (big(bytes, dims, 4)?, big(bytes, dims + 4, 4)?);
    (width > 0 && height > 0).then_some((width, height))
}

fn svg(bytes: &[u8]) -> Option<ImageSummary> {
    let read = String::from_utf8_lossy(bytes.get(..bytes.len().min(MAX_DRAWING_BYTES))?);
    let mut events = Xml::new(&read);
    let root = events.by_ref().find_map(|event| if let Event::Open(tag) = event { Some(tag) } else { None })?;
    if root.name != "svg" {
        return None;
    }
    let pixels = |length: &str| {
        let length = length.trim();
        let in_unit = UNITS.iter().find_map(|(name, pixels)| Some((length.strip_suffix(name)?, *pixels)));
        let (number, unit) = in_unit.unwrap_or((length, 1.0));
        let length = number.trim_end().parse::<f64>().ok()? * unit;
        // A cast that does not fit saturates.
        Some(length.round() as u32).filter(|length| *length > 0)
    };
    let side = |name| root.plain(name).and_then(|length| pixels(&length));
    let size = side("width").zip(side("height")).or_else(|| {
        let view = root.plain("viewBox")?;
        let mut view = view.split([' ', ',', '\n', '\t']).filter(|part| !part.is_empty()).skip(2);
        Some((pixels(view.next()?)?, pixels(view.next()?)?))
    });
    let mut summary = ImageSummary { media_type: Some("image/svg+xml"), size, ..ImageSummary::default() };
    let (mut words, mut inside) = (String::new(), 0_u32);
    let is_said = |name: &str| matches!(name, "title" | "desc" | "text");
    for event in events {
        match event {
            Event::Open(tag) if is_said(tag.name) => inside += 1,
            Event::Close(name) if is_said(name) => {
                inside = inside.saturating_sub(1);
                let line = words.split_whitespace().collect::<Vec<_>>().join(" ");
                words.clear();
                if summary.words.len() + line.len() > MAX_WORDS_BYTES {
                    summary.truncated = true;
                    break;
                }
                if !line.is_empty() {
                    if !summary.words.is_empty() {
                        summary.words.push('\n');
                    }
                    summary.words.push_str(&line);
                }
            }
            Event::Text(text) if inside > 0 => words.push_str(&text),
            _ => {}
        }
    }
    summary.truncated |= bytes.len() > MAX_DRAWING_BYTES;
    Some(summary)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
pub(crate) mod tests {
    use super::*;

    /// Images Pillow 12.2.0 wrote, 48 by 32 pixels each: GIF, and WebP as VP8, VP8L and VP8X. They stand
    /// here in hexadecimal because the repository keeps no such files with NUL bytes.
    const GIF: &str = "47494638376130002000810000c850280000000000000000002c00000000300020004008410001081c48b0a0 \
         c18308132a5cc8b0a1c38710234a9c48b1a2c58b18336adcc8b1a3c78f20438a1c49b2a4c9932853aa5cc9b2 \
         a5cb973063ca9c49b3a6cd990101003b";
    /// Another part of the disc, 20 by 16 pixels of 16 colours in four passes.
    const PASSES_GIF: &str = "47494638376114001000830000e690147bac60e67c14e670147578bf4ea9da5bab425482b6546e9ae66414e6 \
         5514785fbea93b51575a835746665732492c0000000014001000400892001f081c4850208383080f3640c0f0 \
         80430210090c984891a2838b171b68d4b86081828f203f3a2c40b280819327030058c97265418c301b8404e9 \
         60e342861d1724d8c993270287404b9e1440b468d19224511a08c054654b9705076244385320cc8c1b67d2c4 \
         ba3167cfaf1b19fe8c48e06b4fb1400f443460b46d5aa428db1a3d80d4244aa64f59c2bddb3400c9a7010100 \
         3b";
    /// The same in 12 colours with a hole, and then the other way round: one that moves.
    const MOVING_GIF: &str = "4749463839611400100083000057557be69014573249e66414e6551457557b4ea9da547daf5bab42a93b517b \
         ac6000000000000000000000000000000021ff0b4e45545343415045322e30030100000021f9040908000000 \
         2c000000001400100000087d0005081c4850608283080f165c98908043870b05169838f1a14582140168ac68 \
         f1a1c4891a436aecf8902248911a07a85ca9d2244a912c57ba7c9932e68089070ed0ac1933a74f9a3655facc \
         493380d1a3467d1a586a202402a45073323580a06a5505508f1e984ad5aa02ac590370b58ae0ebd7b053c99a \
         fdba146a400021f90409080000002c00000000140010008357557be69014573249e66414e6551457557b4ea9 \
         da547daf5bab42a93b517bac60000000000000000000000000000000087b0013081c285080c183080d1258b8 \
         9060c2870c23169838f1a1c2880c2702d848112146861b4372ac286080c993264586a43811e549952259ba4c \
         097364cb9935371e38701327cc9d4003081d2ab426d09d4493220869a0a981a049852a404095aad3a707a24a \
         9d5af5ea53ad0ac272b57a356953b161ab22b81a10003b";
    const LOSSY_WEBP: &str = "524946464800000057454250565038203c0000007003009d012a300020003ed166ac512825a422a56801001a \
         096700c506800037b9df230000fed0cafd7c014f547fdc199f57607645ee989adcce0000";
    const LOSSLESS_WEBP: &str = "524946461e000000574542505650384c110000002f2fc007000750a82217a5ff8188e87f0000";
    const ALPHA_WEBP: &str = "524946466c00000057454250565038580a000000100000002f00001f0000414c50480a000000010750ad8808 \
         4444ff03565038203c0000007003009d012a300020003ed166ac512825a422a56801001a096700c506800037 \
         b9df230000fed0cafd7c014f547fdc199f57607645ee989adcce0000";

    /// A part of the disc of `samples/README.md`, 20 by 14 pixels, from the same producer.
    const LOSSLESS_DISC: &str = "52494646c6000000574542505650384cb90000002f13400310896588e87fe48b100ba63884ce45ff6394c171 \
         23498a940b2f663061fdb7ea98f9fab7ad250b5a6c22c996d2d14afcd105445f12da10702382556cdb4ace79 \
         f2f570774f4306a8f13ad185261e414890629a7b9d807e0910d2098c0e0483e98455650b483d1c4784990502 \
         2035ab3ba09197f38c88b4685b5daed1187bfc7f9ab800467dfe38c59f8bcf351a678ab80156347e004d2466 \
         808182b84d830f2dd00c189855bbb599d6b8ee6f0402a0a1b88cf3cd0000";
    const LOSSY_DISC: &str = "524946469600000057454250565038208a0000009004009d012a14000e003e9d3e9a48a5a322a1300800b013 \
         896c009d3284703795b2bfec92409deb981431e4b800fee9427482bfa3143b0239fc0f14d7b86cb3e43df73e \
         990ab21760c904632fe9fcd4885f611f011089e602565f85af5bfde29ebf4c4a20f3f41e604327dd600cdf77 \
         edffe26e48081b7eff5747f161e9dd809fd60f994975cc200000";
    const ALPHA_DISC: &str = "52494646c800000057454250565038580a000000100000001300000d0000414c50481800000001b92e44f43f \
         40326032ebdefe877496464c402e4c85c15d565038208a0000005004009d012a14000e003e9d3e9a48a5a322 \
         a1300800b013896c009d32847015fff64a404ef5cc0a18edd000fee9427482bfa3143b0239fc0f14d7b86cb3 \
         e43df73e9afbde3200e26a0f20a7e3f9b31c6f41be66beeabd00541bf6b5ec1bfc68ae663c6662461ef9feff \
         fd2f7fdca71fa9ecffc4eb99cbe8f3fdb8bfd9aff48fa35a4a49815bf3080000";

    /// Real 48 by 32 AVIF encoded by macOS 26.3.1 `/usr/bin/sips -s format avif` from `samples/pillow.png`.
    pub(crate) const AVIF: &str = "000000206674797061766966000000004d695072617669666d6961666d696631000001216d65746100000000 \
         0000002168646c72000000000000000070696374000000000000000000000000000000002464696e660000001c6472656600000000000000 \
         010000000c75726c20000000010000000e7069746d0000000000010000002369696e6600000000000100000015696e666502000000000100 \
         0061763031000000008169707270000000606970636f00000013636f6c726e636c78000200020006800000000c636c6c6900cb0040000000 \
         14697370650000000000000030000000200000000969726f7400000000107069786900000000030808080000000c6176314381000c000000 \
         001969706d6100000000000000010001068102030586840000001e696c6f6300000000440000010001000000010000015100000029000000 \
         016d646174000000000000003912000a0d00000002a5ff3ffe0408081a1032161001920008208220b28b49cf237242568990fb863d5e";

    pub(crate) fn bytes_of(hexadecimal: &str) -> Vec<u8> {
        let digits: Vec<char> = hexadecimal.chars().filter(|digit| !digit.is_whitespace()).collect();
        digits.chunks(2).map(|pair| u8::from_str_radix(&pair.iter().collect::<String>(), 16).unwrap()).collect()
    }

    #[test]
    fn a_picture_is_written_as_a_png_that_has_its_pixels() {
        // More than one part of a file can hold, with and without anything one looks through.
        for is_clear in [false, true] {
            let noise = (0..200_u32 * 150 * 4).map(|at| {
                if at % 4 == 3 && (!is_clear || at < 400) { 255 } else { (at.wrapping_mul(2_654_435_761) >> 24) as u8 }
            });
            let picture = Picture { width: 200, height: 150, rgba: noise.collect::<Vec<u8>>().into() };
            let file = png_of(&picture).unwrap();
            assert_eq!(file[25], if is_clear { 6 } else { 2 }, "what every pixel says is left out");
            assert_eq!(decode_icon(&file), Some(picture));
        }
        for wrong in [vec![0; 7], Vec::new()] {
            assert_eq!(png_of(&Picture { width: 2, height: 1, rgba: wrong.into() }), None);
        }
        assert_eq!(png::adler32(b"Wikipedia"), 0x11e6_0398);
    }

    #[test]
    fn a_picture_is_no_larger_than_what_is_seen_on_it() {
        let mut number = 1_u32;
        let mut noise = move || {
            number ^= number << 13;
            number ^= number >> 17;
            number ^= number << 5;
            number as u8
        };
        // A page in one colour with a square of anything in it.
        let mut page = [250, 250, 250, 255].repeat(1440 * 900);
        for row in 100..150 {
            let from = (row * 1440 + 200) * 4;
            page[from..from + 50 * 4].as_chunks_mut::<4>().0.iter_mut().for_each(|pixel| pixel[1] = noise());
        }
        let page = Picture { width: 1440, height: 900, rgba: page.into() };
        let file = png_of(&page).unwrap();
        assert!(file.len() < 100_000, "{} bytes", file.len());
        assert_eq!(decode_icon(&file), Some(page));

        // One line with every length and every distance something comes again in.
        let mut line: Vec<u8> = (0..40_000).map(|_| noise()).collect();
        for length in 1..600 {
            let back = (length * length * 7919) % 40_000 + 1;
            let from = line.len() - back;
            (from..from + length).for_each(|at| line.push(line[at]));
            line.push(noise());
        }
        line.truncate(line.len() / 3 * 3);
        let rgba: Vec<u8> = line.as_chunks::<3>().0.iter().flat_map(|[r, g, b]| [*r, *g, *b, 255]).collect();
        let line = Picture { width: (rgba.len() / 4) as u32, height: 1, rgba: rgba.into() };
        assert_eq!(decode_icon(&png_of(&line).unwrap()), Some(line));
    }

    #[test]
    fn an_image_says_its_type_and_size() {
        let samples = [
            ("image/png", include_bytes!("../samples/pillow.png").to_vec()),
            ("image/jpeg", include_bytes!("../samples/pillow.jpg").to_vec()),
            ("image/gif", bytes_of(GIF)),
            ("image/webp", bytes_of(LOSSY_WEBP)),
            ("image/webp", bytes_of(LOSSLESS_WEBP)),
            ("image/webp", bytes_of(ALPHA_WEBP)),
            ("image/avif", bytes_of(AVIF)),
        ];
        for (media_type, bytes) in samples {
            let summary = ImageSummary::of(&bytes);
            assert_eq!((summary.media_type, summary.size), (Some(media_type), Some((48, 32))));
            // A cut one still says what it is, and at most its size.
            for end in 0..bytes.len().min(400) {
                let cut = ImageSummary::of(&bytes[..end]);
                assert!(cut.size.is_none_or(|size| size == (48, 32)), "{media_type} cut at {end}");
            }
        }
        assert_eq!(ImageSummary::of(b"not an image"), ImageSummary::default());
        assert_eq!(ImageSummary::of(b"<html><svg/></html>"), ImageSummary::default());
    }

    fn job() -> PictureJob {
        PictureJob {
            window: WindowId::new(1),
            request: PreviewRequestId::new(1),
            source_digest: Sha256Digest::hash_bytes(b"image"),
            cancel: CancellationToken::new(),
        }
    }

    fn decoded(bytes: &[u8]) -> Option<Picture> {
        decode_picture(&job(), bytes)
    }

    /// An image, its size, how many colours it has and the digest of its pixels, as Pillow reads them.
    type Sample = (Vec<u8>, (u32, u32), usize, &'static str);

    /// Every image of the disc.
    fn discs() -> Vec<Sample> {
        vec![
            (
                include_bytes!("../samples/pillow-rgb.png").to_vec(),
                (40, 24),
                642,
                "42d01f2c9086081207f92f432ae26506b1204f700b10a55625bea7e788dc1508",
            ),
            (
                include_bytes!("../samples/pillow-palette.png").to_vec(),
                (40, 24),
                12,
                "a04f9a8f1f3c51d8cfa68fa31664b3e255ec0b7253343ad5ecbe2efe7cb44a4a",
            ),
            (
                include_bytes!("../samples/pillow-grey-alpha.png").to_vec(),
                (40, 24),
                735,
                "4d9af85ee1cb1ddd2722236bbc13b6ce61adf63f1e598a36732c2a3e489d88ba",
            ),
            (
                include_bytes!("../samples/ffmpeg-adam7.png").to_vec(),
                (40, 24),
                832,
                "c2ca86bd562eb582c31741ecfbec2f6b356725bb6741a16b501e3618e9d815bd",
            ),
            (
                include_bytes!("../samples/pillow-baseline.jpg").to_vec(),
                (40, 24),
                949,
                "efd4e0039b2c30bb44450b8bf6eb6661e3fd7361e37ac74a666c87e4ef0f4ca4",
            ),
            (
                include_bytes!("../samples/pillow-progressive.jpg").to_vec(),
                (40, 24),
                889,
                "ef31c91887c06921b3d550becad879c8a88853919f7fa4cbe75f4925419b88be",
            ),
            (
                bytes_of(LOSSLESS_DISC),
                (20, 14),
                280,
                "abc8e6735bf7811eaa8b8605ba56c304f726da6014739c44dcd00ea8d13b1327",
            ),
            (bytes_of(LOSSY_DISC), (20, 14), 234, "b0554105618130c46b46f7c0df11043fa4da1401962abd0509b6858250104130"),
            (bytes_of(ALPHA_DISC), (20, 14), 280, "57c1c44ae8ff2c1926c7b1691fff915bb6200e8b62df7470669aa530f0f25646"),
            (bytes_of(PASSES_GIF), (20, 16), 16, "787a79dbf9eb2f355739c471a95676037e4a67f01194da8b527d120976f0a6cf"),
        ]
    }

    /// The samples of one colour, or of what a lossy encoder made of it.
    fn flat() -> Vec<Sample> {
        let size = (48, 32);
        let exact = "2f0041abc3dd987bf896e66b61838d4826cb1920f7b20d77e376f323131a0cda";
        let jpeg = "8d73960a06a44eb2cd17c86ef2f15467c93ba46061646972ab5a83c94342a664";
        let lossy = "3338768ee14822f2f44eaef200560429d74623ef9895656e6aaffdea58218971";
        let alpha = "508bb6dafde43f8f660fe935ef57db1f1781aa78407cfa445ec1ca661aa2eccd";
        vec![
            (include_bytes!("../samples/pillow.png").to_vec(), size, 1, exact),
            (include_bytes!("../samples/pillow.jpg").to_vec(), size, 1, jpeg),
            (bytes_of(GIF), size, 1, exact),
            (bytes_of(LOSSLESS_WEBP), size, 1, exact),
            (bytes_of(LOSSY_WEBP), size, 5, lossy),
            (bytes_of(ALPHA_WEBP), size, 5, alpha),
        ]
    }

    #[test]
    fn an_image_of_every_type_is_decoded_to_the_pixels_its_producer_reads() {
        for (bytes, size, colours, digest) in discs().into_iter().chain(flat()) {
            let name = format!("{:?}, {} bytes", ImageSummary::of(&bytes).media_type, bytes.len());
            let picture = decoded(&bytes).unwrap_or_else(|| panic!("{name}"));
            assert_eq!((picture.width, picture.height), size, "{name}");
            let seen: std::collections::BTreeSet<&[u8]> = picture.rgba.chunks(4).collect();
            assert_eq!(seen.len(), colours, "{name}");
            assert_eq!(Sha256Digest::hash_bytes(&picture.rgba).to_hex(), digest, "{name}");
        }
    }

    #[test]
    fn a_photo_is_seen_as_it_was_taken_however_the_camera_was_held() {
        let photo = include_bytes!("../samples/pillow-turned.jpg");
        let seen = |bytes: &[u8]| {
            let picture = decoded(bytes).unwrap();
            let size = (picture.width, picture.height);
            assert_eq!(ImageSummary::of(bytes).size, Some(size));
            (size, Sha256Digest::hash_bytes(&picture.rgba).to_hex())
        };
        // What Pillow's own `ImageOps.exif_transpose` makes of it, by the number it says.
        let (wide, high) = ((40, 24), (24, 40));
        let upright = [
            (wide, "efd4e0039b2c30bb44450b8bf6eb6661e3fd7361e37ac74a666c87e4ef0f4ca4"),
            (wide, "6f5cac9dd581694ec50576883c6f7a71eab6c111606464f51ec4b4baa7977503"),
            (wide, "9398ceda314e08f6edead2afdcb3b12eb6501b2f277007042fbe2a2365a74bce"),
            (wide, "ea48a0b7f3748fce2b5066b07384b83acc8acdada8cda87e795d2db67b6df2e1"),
            (high, "562bfd1d6df6fffcc524fa239a2a547d06021719f42872e8812b8cdc29ea90c0"),
            (high, "98ef02696d3d84822b694fe905c2187a800884cc47b66c07937d55dbbff584fb"),
            (high, "b4fb14d250eef9663d460a4780c816976a260035aed1d83dd5e446baf083f648"),
            (high, "ceb4d15dbd9a5b5cf5bfb1de999d93fc7342efbca6abb840dad3e97445614802"),
        ]
        .map(|(size, digest)| (size, digest.to_owned()));
        for (turn, upright) in (1..).zip(&upright) {
            let mut held = photo.to_vec();
            held[49] = turn;
            assert_eq!(seen(&held), *upright, "{turn}");
        }
        // Most phones write the numbers the other way round.
        let mut other = photo.to_vec();
        other[30..56].copy_from_slice(b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0");
        assert_eq!(seen(&other), upright[5]);
        let mut unknown = photo.to_vec();
        unknown[49] = 9;
        assert_eq!(seen(&unknown), upright[0]);
    }

    #[test]
    fn a_gif_is_seen_as_the_picture_it_begins_with_and_in_its_place() {
        let moving = bytes_of(MOVING_GIF);
        let first = decoded(&moving).unwrap();
        assert_eq!((first.width, first.height), (20, 16));
        let digest = "dae11b9b57a095dee087d1630bcc985c429477112a02ff65506d8c248bf89a38";
        assert_eq!(Sha256Digest::hash_bytes(&first.rgba).to_hex(), digest);
        assert!(first.rgba.chunks(4).any(|pixel| pixel[3] == 0), "one sees through its hole");
        let second = moving.windows(3).rposition(|bytes| bytes == [0x21, 0xf9, 4]).unwrap();
        assert_eq!(decoded(&moving[..second]), Some(first), "nothing of the others is waited for");
        assert_eq!(decoded(&moving[..second - 1]), None);

        // Around one that is smaller than the whole there is nothing.
        let mut bytes = bytes_of(PASSES_GIF);
        let part = decoded(&bytes).unwrap();
        (bytes[6], bytes[8], bytes[62], bytes[64]) = (24, 20, 3, 2);
        let whole = decoded(&bytes).unwrap();
        assert_eq!((whole.width, whole.height), (24, 20));
        for (at, pixel) in whole.rgba.chunks(4).enumerate() {
            let place = (at % 24).checked_sub(3).zip((at / 24).checked_sub(2)).filter(|(x, y)| *x < 20 && *y < 16);
            let meant = place.map_or(&[0; 4][..], |(x, y)| &part.rgba[(y * 20 + x) * 4..][..4]);
            assert_eq!(pixel, meant, "{at}");
        }
    }

    /// Whoever writes a GIF may go on with the strings there are once they are as many as can be.
    #[test]
    fn a_gif_is_read_on_when_there_is_no_room_for_another_string() {
        let (width, height) = (80_u16, 60_u16);
        let places = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
        let numbers: Vec<u8> = places.map(|(x, y)| ((x * 7 + y * 3 + x * y) % 4) as u8).collect();
        // Every number stands alone, and each but the first makes one more string.
        let (mut length, mut strings) = (3, 6);
        let mut bits = Vec::new();
        let mut put =
            |code: u8, length: u32| bits.extend((0..length).map(|bit| code.checked_shr(bit).unwrap_or(0) & 1));
        put(4, length);
        for (at, number) in numbers.iter().enumerate() {
            put(*number, length);
            if at > 0 && strings < 1 << 12 {
                strings += 1;
                length += u32::from(strings == 1 << length && length < 12);
            }
        }
        assert_eq!((strings, length), (1 << 12, 12), "they are as many as can be");
        let packed: Vec<u8> =
            bits.chunks(8).map(|bits| bits.iter().rev().fold(0, |byte, bit| byte << 1 | bit)).collect();
        let size = [width.to_le_bytes(), height.to_le_bytes()].concat();
        let mut bytes = [b"GIF89a".as_slice(), &size, &[0x81, 0, 0]].concat();
        bytes.extend((0..4).flat_map(|shade| [shade * 80; 3]));
        bytes.extend([&[0x2c, 0, 0, 0, 0][..], &size, &[0, 2]].concat());
        packed.chunks(255).for_each(|part| bytes.extend([&[part.len() as u8][..], part].concat()));
        bytes.extend([0, 0x3b]);
        let picture = decoded(&bytes).unwrap();
        let seen: Vec<u8> = picture.rgba.chunks(4).map(|pixel| pixel[0] / 80).collect();
        assert_eq!(seen, numbers);
    }

    #[test]
    fn a_sample_of_sixteen_bits_becomes_the_nearest_of_eight() {
        let picture = decoded(include_bytes!("../samples/pillow-grey16.png")).unwrap();
        let meant = (0..24_u32).flat_map(|y| (0..40_u32).map(move |x| (x * 1365 + y * 521) & 0xffff));
        let meant = meant.map(|sample| ((sample * 255 + 32_767) / 65_535) as u8);
        let meant: Vec<u8> = meant.flat_map(|grey| [grey, grey, grey, 255]).collect();
        assert_eq!((picture.width, picture.height, picture.rgba.as_ref()), (40, 24, meant.as_slice()));
    }

    #[test]
    fn an_image_that_is_cut_or_altered_is_drawn_whole_or_not_at_all() {
        for (bytes, ..) in discs() {
            let whole = decoded(&bytes).unwrap();
            for end in 0..bytes.len() {
                let cut = decoded(&bytes[..end]);
                // Only what follows the last pixel may be missing.
                let ends = end + 12 >= bytes.len();
                assert!(cut.as_ref().is_none_or(|cut| ends && *cut == whole), "{end} of {} bytes", bytes.len());
            }
            for at in 0..bytes.len() {
                for value in [0x00, 0xff, bytes[at] ^ 0x10] {
                    let mut altered = bytes.clone();
                    altered[at] = value;
                    // No failure of the application, whatever it says now.
                    if let Some(picture) = decoded(&altered) {
                        assert_eq!(picture.rgba.len(), picture.width as usize * picture.height as usize * 4);
                    }
                }
            }
        }
        // What is altered in a PNG is found by its sums.
        let mut altered = include_bytes!("../samples/pillow-rgb.png").to_vec();
        altered[200] ^= 1;
        assert_eq!(decoded(&altered), None);
        assert_eq!(decoded(b"not an image"), None);
        assert_eq!(decoded(&bytes_of(AVIF)), None, "no pixels are read of a type that is not decoded");
        let stopped = job();
        stopped.cancel.cancel();
        assert_eq!(decode_picture(&stopped, include_bytes!("../samples/pillow-rgb.png")), None);
    }

    /// A black and white PNG with these rows, its pixels packed eight to a byte and not compressed.
    pub(crate) fn stored_png(width: u32, rows: &[Vec<u8>]) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut chunk = |name: &[u8; 4], data: &[u8]| {
            let named = [name.as_slice(), data].concat();
            bytes.extend_from_slice(&u32::try_from(data.len()).unwrap().to_be_bytes());
            bytes.extend_from_slice(&named);
            bytes.extend_from_slice(&png::crc32(&named).to_be_bytes());
        };
        let height = u32::try_from(rows.len()).unwrap();
        chunk(b"IHDR", &[&width.to_be_bytes()[..], &height.to_be_bytes(), &[1, 0, 0, 0, 0]].concat());
        let raw: Vec<u8> = rows.iter().flat_map(|row| [&[0][..], row].concat()).collect();
        let length = u16::try_from(raw.len()).unwrap();
        let block = [&[0x78, 0x01, 1][..], &length.to_le_bytes(), &(!length).to_le_bytes(), &raw].concat();
        let (low, high) = raw.iter().fold((1_u32, 0_u32), |(low, high), byte| {
            let low = (low + u32::from(*byte)) % 65_521;
            (low, (high + low) % 65_521)
        });
        chunk(b"IDAT", &[block, (high << 16 | low).to_be_bytes().to_vec()].concat());
        chunk(b"IEND", &[]);
        bytes
    }

    #[test]
    fn a_large_image_keeps_every_pixel_it_has() {
        // Wider than any screen: a plan or a long chart is read by its single pixels.
        let width = 10_000_u32;
        let rows: Vec<Vec<u8>> = [0b1010_1010, 0b0101_0101].map(|bits| vec![bits; width as usize / 8]).into();
        let picture = decoded(&stored_png(width, &rows)).unwrap();
        assert_eq!((picture.width, picture.height), (width, 2));
        for (at, pixel) in picture.rgba.chunks(4).enumerate() {
            let (x, y) = (at % width as usize, at / width as usize);
            let level = if (x + y) % 2 == 0 { 255 } else { 0 };
            assert_eq!(pixel, [level, level, level, 255], "{x}, {y}");
        }
    }

    #[test]
    fn an_image_that_says_it_is_huge_takes_no_memory() {
        let sized = |width: u32, height: u32| {
            let mut bytes = include_bytes!("../samples/pillow-rgb.png").to_vec();
            bytes[16..20].copy_from_slice(&width.to_be_bytes());
            bytes[20..24].copy_from_slice(&height.to_be_bytes());
            let sum = png::crc32(&bytes[12..29]);
            bytes[29..33].copy_from_slice(&sum.to_be_bytes());
            bytes
        };
        assert!(decoded(&sized(40, 24)).is_some(), "the sample itself");
        for (width, height) in [(0, 24), (u32::MAX, u32::MAX), (1, u32::MAX), (100_000, 100_000), (9_000, 9_000)] {
            assert_eq!(decoded(&sized(width, height)), None, "{width} x {height}");
        }
        // The largest a WebP can say of itself, in either of its kinds: 16384 by 16384 pixels.
        let mut lossless = bytes_of(LOSSLESS_WEBP);
        lossless[21..25].copy_from_slice(&[0xff, 0xff, 0xff, 0x0f]);
        let mut lossy = bytes_of(LOSSY_WEBP);
        lossy[26..30].copy_from_slice(&[0xff, 0x3f, 0xff, 0x3f]);
        // And a GIF, whose only picture is as large as the whole.
        let mut gif = bytes_of(GIF);
        gif[6..10].fill(0xff);
        gif[30..34].fill(0xff);
        for bytes in [lossless, lossy, gif] {
            assert!(ImageSummary::of(&bytes).size.is_some_and(|(width, _)| width >= 16_383));
            assert_eq!(decoded(&bytes), None);
        }
    }

    #[test]
    fn only_a_picture_that_would_not_fit_its_buffer_is_scaled_down_and_by_as_little_as_makes_it_fit() {
        let cancel = CancellationToken::new();
        let most = MAX_HELD_BYTES / 4;
        let step = |width, height| Canvas::new(width, height, &cancel).map(|canvas| canvas.step);
        assert_eq!([step(8_192, 8_192), step(most, 1), step(1, most)], [Some(1); 3]);
        assert_eq!([step(8_193, 8_192), step(most + 1, 1), step(16_384, 16_384)], [Some(2); 3]);
        assert_eq!([step(0, 1), step(1, 0)], [None; 2]);

        // Two rows and columns become one, each colour as strong as its alpha.
        let (width, height) = (5, 3);
        let mut canvas = Canvas { step: 2, sums: vec![[0; 4]; 3], ..Canvas::new(width, height, &cancel).unwrap() };
        for row in 0..height {
            let pixel: [u8; 4] = if row == 0 { [200, 100, 0, 255] } else { [0, 0, 90, 0] };
            canvas.push(&pixel.repeat(width)).unwrap();
        }
        let picture = canvas.finish().unwrap();
        assert_eq!((picture.width, picture.height), (3, 2));
        let (first, second) = picture.rgba.split_at(picture.width as usize * 4);
        assert!(first.chunks(4).all(|pixel| pixel == [200, 100, 0, 128]), "{:?}", &first[..4]);
        assert!(second.iter().all(|value| *value == 0));
    }

    #[test]
    fn a_small_picture_has_the_pixels_its_room_needs_and_says_how_large_the_image_is() {
        let (sample, whole) = (include_bytes!("../samples/pillow-rgb.png"), PictureRoom::Whole);
        let drawn_in = |rooms: &[PictureRoom]| {
            let small = decode_small(sample, rooms, NOT_DRAWN).unwrap();
            assert_eq!(small.size, (40, 24), "{rooms:?}");
            (small.picture.width, small.picture.height)
        };
        let drawn = |room| drawn_in(&[room]);
        // Never fewer pixels than the room has, and never more than the image.
        for (room, expected) in [
            (whole(80, 80), (40, 24)),
            (whole(40, 24), (40, 24)),
            (whole(20, 24), (20, 12)),
            (whole(12, 12), (14, 8)),
            (whole(1, 1), (1, 1)),
            (PictureRoom::Covered(12, 12), (20, 12)),
            (PictureRoom::Covered(12, 24), (40, 24)),
            (PictureRoom::Covered(1, 1), (2, 1)),
        ] {
            assert_eq!(drawn(room), expected, "{room:?}");
        }
        assert_eq!(drawn_in(&[whole(1, 1), whole(20, 24)]), (20, 12), "there are enough for each of them");
        // Four pixels of the image are one of it, in the middle of their colours.
        let small = decode_small(sample, &[whole(20, 12)], NOT_DRAWN).unwrap().picture;
        let large = decoded(sample).unwrap();
        let mean = |channel: usize| {
            let of = |x: usize, y: usize| u32::from(large.rgba[(y * 40 + x) * 4 + channel]);
            (of(0, 0) + of(1, 0) + of(0, 1) + of(1, 1) + 2) / 4
        };
        assert_eq!([0, 1, 2].map(|channel| u32::from(small.rgba[channel])), [0, 1, 2].map(mean));
        assert_eq!(decode_small(&sample[..sample.len() / 2], &[whole(20, 12)], NOT_DRAWN), None);
    }

    /// For what has pixels itself.
    const NOT_DRAWN: DrawMedia = |file, format| panic!("{} bytes of {format:?} are to be drawn", file.len());

    #[test]
    fn what_the_system_makes_of_an_avif_is_shown_small_and_in_its_own_size() {
        /// All white, and larger than what the file says first, as of one that is made of parts.
        fn drawn(file: &[u8], format: MediaFormat) -> Option<Vec<u8>> {
            assert_eq!((file, format), (bytes_of(AVIF).as_slice(), MediaFormat::Avif), "the file itself is drawn");
            assert_eq!(ImageSummary::of(file).size, Some((48, 32)));
            Some(stored_png(96, &vec![vec![0xff; 12]; 64]))
        }
        let cancel = CancellationToken::default();
        let small = decode_small(&bytes_of(AVIF), &[PictureRoom::Whole(48, 48)], drawn).unwrap();
        assert_eq!((small.size, small.picture.width, small.picture.height), ((96, 64), 48, 32));
        let shown = decode_shown(&bytes_of(AVIF), drawn, &cancel).unwrap();
        assert_eq!((shown.size, shown.picture.width, shown.picture.height), ((96, 64), 96, 64));
        assert!(shown.picture.rgba.iter().all(|value| *value == 255));
        // The system may be one that cannot, or make something else of it.
        for nothing in [(|_, _| None) as DrawMedia, |_, _| Some(b"no picture".to_vec())] {
            assert_eq!(decode_small(&bytes_of(AVIF), &[PictureRoom::Whole(48, 48)], nothing), None);
            assert_eq!(decode_shown(&bytes_of(AVIF), nothing, &cancel), None);
        }
    }

    #[test]
    fn a_gif_says_how_many_pictures_it_has_without_any_being_decoded() {
        let moving = bytes_of(MOVING_GIF);
        assert_eq!(pictures_in(&moving), Some(((20, 16), 2)));
        assert_eq!([GIF, PASSES_GIF].map(|one| pictures_in(&bytes_of(one)).map(|(_, count)| count)), [Some(1); 2]);
        assert_eq!(pictures_in(include_bytes!("../samples/pillow.jpg")), None);
        // One that is cut has the pictures that are whole, and what comes after the end of one is none of it.
        let counted = |bytes: &[u8]| pictures_in(bytes).map(|(_, count)| count);
        assert_eq!(counted(&moving[..moving.len() - 3]), Some(1));
        assert_eq!(counted(&[moving.as_slice(), &moving[13..]].concat()), Some(2));
        for end in 0..moving.len() {
            assert!(counted(&moving[..end]).is_none_or(|count| count <= 2), "{end} bytes");
        }
    }

    /// Of a picture of a moving WebP: where its corner is, how large it is, and the file it is in by itself.
    type Frame = ([u32; 2], [u32; 2], &'static str);
    pub(crate) const FRAMES: [Frame; 2] = [([0, 0], [48, 32], LOSSLESS_WEBP), ([0, 0], [48, 32], LOSSY_WEBP)];

    /// A WebP of this size that moves (RFC 9649, 2.7): each of the `pictures` for a tenth of a second.
    pub(crate) fn moving_webp(size: [u32; 2], pictures: &[Frame]) -> Vec<u8> {
        let three = |number: u32| number.to_le_bytes()[..3].to_vec();
        let sides = |[across, down]: [u32; 2]| [three(across - 1), three(down - 1)].concat();
        let part = |name: &[u8; 4], data: &[u8]| {
            assert!(data.len().is_multiple_of(2));
            [name.as_slice(), &u32::try_from(data.len()).unwrap().to_le_bytes(), data].concat()
        };
        let mut parts = part(b"VP8X", &[vec![0x12, 0, 0, 0], sides(size)].concat());
        parts.extend(part(b"ANIM", &[0; 6]));
        for ([left, top], own, file) in pictures {
            let place = [three(left / 2), three(top / 2), sides(*own), three(100), vec![0]].concat();
            parts.extend(part(b"ANMF", &[&place, &bytes_of(file)[12..]].concat()));
        }
        let length = u32::try_from(parts.len() + 4).unwrap().to_le_bytes();
        [b"RIFF".as_slice(), &length, b"WEBP", &parts].concat()
    }

    /// A white PNG of this size that moves (PNG, third edition, 11.3.6): so many `pictures` for a tenth of a second each,
    /// of which the first is also the one that stands still.
    pub(crate) fn moving_png([width, height]: [u32; 2], pictures: u32) -> Vec<u8> {
        let still = stored_png(width, &vec![vec![0xff; width.div_ceil(8) as usize]; height as usize]);
        // It has a head, one part with the pixels and an end.
        let (head, rest) = still.split_at(33);
        let (pixels, end) = rest.split_at(rest.len() - 12);
        let part = |name: &[u8; 4], data: &[u8]| {
            let named = [name.as_slice(), data].concat();
            [&u32::try_from(data.len()).unwrap().to_be_bytes()[..], &named, &png::crc32(&named).to_be_bytes()].concat()
        };
        let mut file = [head, &part(b"acTL", &[pictures.to_be_bytes(), [0; 4]].concat())].concat();
        for picture in 0..pictures {
            // The parts of all pictures have their numbers in one row, and the first picture has one part less.
            let number = (2 * picture).saturating_sub(1);
            let place = [number.to_be_bytes(), width.to_be_bytes(), height.to_be_bytes(), [0; 4], [0; 4]].concat();
            file.extend(part(b"fcTL", &[&place[..], &[0, 1, 0, 10, 0, 0]].concat()));
            if picture == 0 {
                file.extend(pixels);
            } else {
                file.extend(part(b"fdAT", &[&(number + 1).to_be_bytes(), &pixels[8..pixels.len() - 4]].concat()));
            }
        }
        [&file, end].concat()
    }

    #[test]
    fn a_webp_and_a_png_say_as_well_how_many_pictures_they_have() {
        let (webp, png) = (moving_webp([48, 32], &FRAMES), moving_png([48, 32], 3));
        assert_eq!([&webp, &png].map(|file| pictures_in(file)), [Some(((48, 32), 2)), Some(((48, 32), 3))]);
        // The first one of them stands still.
        let white = Picture { width: 48, height: 32, rgba: vec![255; 48 * 32 * 4].into() };
        assert_eq!([decoded(&webp), decoded(&png)], [decoded(&bytes_of(LOSSLESS_WEBP)), Some(white)]);
        let counted = |bytes: &[u8]| pictures_in(bytes).map(|(_, count)| count);
        for still in [LOSSLESS_WEBP, LOSSY_WEBP, ALPHA_WEBP] {
            assert_eq!(counted(&bytes_of(still)), Some(1));
        }
        for still in [&include_bytes!("../samples/pillow.png")[..], include_bytes!("../samples/pillow-rgb.png")] {
            assert_eq!(counted(still), Some(1));
        }
        // The one that stands still may be none of those that move. Behind the 20 bytes that say that they do, 38 say so.
        let (head, moves, rest) = (&png[..33], &png[33..53], &png[91..]);
        assert_eq!(counted(&[head, moves, rest].concat()), Some(2));
        assert_eq!(counted(&[head, rest].concat()), Some(1), "nothing says that they move");
        // One that is cut has the pictures that are there.
        assert_eq!(counted(&webp[..webp.len() - 3]), Some(1));
        for file in [&webp, &png] {
            let whole = counted(file);
            assert!((0..file.len()).all(|end| counted(&file[..end]).is_none_or(|count| Some(count) <= whole)));
        }
    }

    #[test]
    fn a_moving_webp_that_begins_with_a_part_of_it_is_clear_beside_that() {
        let own = decoded(&bytes_of(LOSSLESS_WEBP)).unwrap();
        let at = |corner: [u32; 2]| decoded(&moving_webp([60, 40], &[(corner, [48, 32], LOSSLESS_WEBP)]));
        let whole = at([4, 2]).unwrap();
        assert_eq!((whole.width, whole.height), (60, 40));
        for (index, pixel) in whole.rgba.as_chunks::<4>().0.iter().enumerate() {
            let (x, y) = (index % 60, index / 60);
            let place = x.checked_sub(4).zip(y.checked_sub(2)).filter(|(x, y)| *x < 48 && *y < 32);
            let expected = place.map_or([0; 4], |(x, y)| own.rgba.as_chunks::<4>().0[y * 48 + x]);
            assert_eq!(*pixel, expected, "{x}, {y}");
        }
        assert_eq!([at([14, 0]), at([0, 10])], [None, None], "it stands out over the edge");
        let endless = moving_webp([1 << 24, 1 << 24], &[([0, 0], [48, 32], LOSSLESS_WEBP)]);
        assert_eq!(decoded(&endless), None, "it says that it has more pixels than any may have");
    }

    #[test]
    fn a_drawing_says_its_size_and_its_words() {
        let drawing = r##"<?xml version="1.0"?><!-- <svg> --><!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "svg11.dtd" [
                <!ENTITY big "aaaa">]>
            <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 120.4 80"><title>系统架构</title>
            <style>text { fill: red }</style><text x="1">A &amp;
                <tspan>B</tspan></text><text>&big;</text><script>alert(1)</script></svg>"##;
        let summary = ImageSummary::of(drawing.as_bytes());
        assert_eq!((summary.media_type, summary.size), (Some("image/svg+xml"), Some((120, 80))));
        assert_eq!((summary.words.as_str(), summary.truncated), ("系统架构\nA & B\n&big;", false));

        let sized = r#"<svg width="30px" height="20" viewBox="0 0 1 1"/>"#;
        assert_eq!(ImageSummary::of(sized.as_bytes()).size, Some((30, 20)));
        for (width, height) in [("210mm", "297 mm"), ("21cm", "29.7cm"), ("595.2pt", "842pt"), ("8.27in", "11.7in")] {
            let sheet = format!(r#"<svg width="{width}" height="{height}" viewBox="0 0 210 297"/>"#);
            assert_eq!(ImageSummary::of(sheet.as_bytes()).size, Some((794, 1123)), "{width}");
        }
        let relative = r#"<svg width="100%" height="100%"/>"#;
        assert_eq!(ImageSummary::of(relative.as_bytes()).size, None);

        let long = format!("<svg><text>first</text><text>{}</text></svg>", "a".repeat(MAX_WORDS_BYTES));
        let summary = ImageSummary::of(long.as_bytes());
        assert_eq!((summary.words.as_str(), summary.truncated), ("first", true));
    }
}
