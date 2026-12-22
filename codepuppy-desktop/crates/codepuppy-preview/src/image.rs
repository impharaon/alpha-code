//! What the bytes of an image say about it: its real type, its size and, for a drawing, its words.
//!
//! The header is all this reads of a raster image; its pixels are decoded where it is drawn.

use crate::convert::xml::{Event, Xml};

/// How much of a drawing is read for its size and words, and how much of its words is kept.
const MAX_DRAWING_BYTES: usize = 1024 * 1024;
const MAX_WORDS_BYTES: usize = 16 * 1024;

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
    pub(crate) fn of(bytes: &[u8]) -> Self {
        let raster = |media_type, size| Self { media_type: Some(media_type), size, ..Self::default() };
        match bytes {
            [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => raster("image/png", png(bytes)),
            [0xff, 0xd8, 0xff, ..] => raster("image/jpeg", jpeg(bytes)),
            [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => raster("image/gif", gif(bytes)),
            [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => raster("image/webp", webp(bytes)),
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

/// The size in the frame header, which follows any number of other segments.
fn jpeg(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut at = 2;
    loop {
        let marker = big(bytes, at, 2)?;
        match marker {
            // Filling between segments.
            0xffff => at += 1,
            0xffc0..=0xffcf if !matches!(marker, 0xffc4 | 0xffc8 | 0xffcc) => {
                return Some((big(bytes, at + 7, 2)?, big(bytes, at + 5, 2)?));
            }
            0xffc0..=0xfffe if marker != 0xffd9 => at += 2 + usize::try_from(big(bytes, at + 2, 2)?).ok()?,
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

fn svg(bytes: &[u8]) -> Option<ImageSummary> {
    let read = String::from_utf8_lossy(bytes.get(..bytes.len().min(MAX_DRAWING_BYTES))?);
    let mut events = Xml::new(&read);
    let root = events.by_ref().find_map(|event| if let Event::Open(tag) = event { Some(tag) } else { None })?;
    if root.name != "svg" {
        return None;
    }
    let pixels = |length: &str| {
        let length: f64 = length.trim().trim_end_matches("px").parse().ok()?;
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
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Images Pillow 12.2.0 wrote, 48 by 32 pixels each: GIF, and WebP as VP8, VP8L and VP8X. They stand
    /// here in hexadecimal because the repository keeps no such files with NUL bytes.
    const GIF: &str = "47494638376130002000810000c850280000000000000000002c00000000300020004008410001081c48b0a0 \
         c18308132a5cc8b0a1c38710234a9c48b1a2c58b18336adcc8b1a3c78f20438a1c49b2a4c9932853aa5cc9b2 \
         a5cb973063ca9c49b3a6cd990101003b";
    const LOSSY_WEBP: &str = "524946464800000057454250565038203c0000007003009d012a300020003ed166ac512825a422a56801001a \
         096700c506800037b9df230000fed0cafd7c014f547fdc199f57607645ee989adcce0000";
    const LOSSLESS_WEBP: &str = "524946461e000000574542505650384c110000002f2fc007000750a82217a5ff8188e87f0000";
    const ALPHA_WEBP: &str = "524946466c00000057454250565038580a000000100000002f00001f0000414c50480a000000010750ad8808 \
         4444ff03565038203c0000007003009d012a300020003ed166ac512825a422a56801001a096700c506800037 \
         b9df230000fed0cafd7c014f547fdc199f57607645ee989adcce0000";

    fn bytes_of(hexadecimal: &str) -> Vec<u8> {
        let digits: Vec<char> = hexadecimal.chars().filter(|digit| !digit.is_whitespace()).collect();
        digits.chunks(2).map(|pair| u8::from_str_radix(&pair.iter().collect::<String>(), 16).unwrap()).collect()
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
        let relative = r#"<svg width="100%" height="100%"/>"#;
        assert_eq!(ImageSummary::of(relative.as_bytes()).size, None);

        let long = format!("<svg><text>first</text><text>{}</text></svg>", "a".repeat(MAX_WORDS_BYTES));
        let summary = ImageSummary::of(long.as_bytes());
        assert_eq!((summary.words.as_str(), summary.truncated), ("first", true));
    }
}
