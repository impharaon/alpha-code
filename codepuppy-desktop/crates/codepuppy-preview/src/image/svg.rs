//! A drawing (SVG) where it is only shown small. The system makes a picture of a document that is as large as the
//! document says: so that is what is changed in it, for the rooms it is seen in, and nothing else.

use super::{DrawMedia, PictureRoom, SmallPicture, pixels_of};
use crate::content::MediaFormat;
use crate::convert::xml::{Event, Xml};
use crate::office::CancellationToken;

/// How large a drawing is that does not say it (CSS 2.2, 10.3.2 and 10.6.2).
const UNSAID: (u32, u32) = (300, 150);
/// The most pixels one is drawn with across or down, however long and narrow it is.
const LONGEST_SIDE: f64 = 4096.0;
/// The most pixels a pixel of it is drawn with: nobody shows it larger than it is, and the rooms are those of a screen
/// that has two for one.
const LARGEST_SCALE: f64 = 2.0;
/// What the system leaves out without a word: text that is written as a page, the heads of arrows, and text along a line.
const LEFT_OUT: [&str; 3] = ["foreignObject", "marker", "textPath"];

/// The document `source`, which says it is `size` large, as `draw` draws it for the `rooms`. `None` when nothing of it is
/// to be seen, or not all of it.
pub(super) fn small(
    source: &[u8],
    size: Option<(u32, u32)>,
    rooms: &[PictureRoom],
    draw: DrawMedia,
) -> Option<SmallPicture> {
    let (document, size) = (std::str::from_utf8(source).ok()?, size.unwrap_or(UNSAID));
    if is_left_out_of(document) {
        return None;
    }
    let drawn = draw(resized(document, size, drawn_size(size, rooms))?.as_bytes(), MediaFormat::Svg)?;
    let picture = pixels_of(&drawn, &CancellationToken::default())?;
    let is_seen = picture.rgba.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0);
    is_seen.then_some(SmallPicture { picture, size })
}

/// The document `source` for a page, which draws all of it in the `size` it says; `None` where the system does as well.
pub(super) fn for_page(source: &[u8], size: Option<(u32, u32)>) -> Option<String> {
    let (document, size) = (std::str::from_utf8(source).ok()?, size.unwrap_or(UNSAID));
    if !is_left_out_of(document) {
        return None;
    }
    resized(document, size, size)
}

/// Whether the system leaves something out of `document`.
fn is_left_out_of(document: &str) -> bool {
    Xml::new(document).any(|event| matches!(event, Event::Open(tag) if LEFT_OUT.contains(&tag.name)))
}

/// Width and height a drawing of this `size` is drawn in: as large as it is seen in any of the `rooms`.
fn drawn_size((width, height): (u32, u32), rooms: &[PictureRoom]) -> (u32, u32) {
    let (width, height) = (f64::from(width), f64::from(height));
    let scales = rooms.iter().map(|room| match *room {
        PictureRoom::Whole(across, down) => {
            (f64::from(across) / width).min(f64::from(down) / height).min(LARGEST_SCALE)
        }
        PictureRoom::Covered(across, down) => (f64::from(across) / width).max(f64::from(down) / height),
    });
    let scale = scales.fold(0.0, f64::max).min(LONGEST_SIDE / width.max(height));
    let side = |side: f64| ((side * scale).round() as u32).max(1);
    (side(width), side(height))
}

/// `document`, which is `across` by `down` pixels large, as one that is `width` by `height`.
fn resized(document: &str, (across, down): (u32, u32), (width, height): (u32, u32)) -> Option<String> {
    let mut events = Xml::new(document);
    let root = events.by_ref().find_map(|event| if let Event::Open(tag) = event { Some(tag) } else { None })?;
    let (up_to_root, content) = (document.strip_suffix(events.rest())?, events.rest());
    // No value of an attribute has a `<` in it.
    let (before, tag) = up_to_root.split_at(up_to_root.rfind('<')?);
    let name = tag.split(|end: char| end.is_whitespace() || matches!(end, '/' | '>')).next()?;
    let mut view = format!("0 0 {across} {down}");
    let mut kept = String::new();
    for (name, value) in root.attributes() {
        match name {
            "width" | "height" => {}
            "viewBox" => view = value.to_owned(),
            _ => {
                let quote = if value.contains('"') { '\'' } else { '"' };
                kept.extend([" ", name, "="]);
                kept.extend([quote]);
                kept.push_str(value);
                kept.push(quote);
            }
        }
    }
    Some(format!("{before}{name}{kept} width=\"{width}\" height=\"{height}\" viewBox=\"{view}\">{content}"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::image::decode_shown;
    use crate::image::tests::{bytes_of, stored_png};
    use crate::{Picture, decode_small};

    #[test]
    fn a_drawing_has_the_pixels_it_is_seen_in_however_large_it_says_it_is() {
        let (whole, covered) = (PictureRoom::Whole, PictureRoom::Covered);
        let small = [covered(112, 112), whole(480, 360)];
        for (what, size, rooms, expected) in [
            ("no more than it is seen in", (1000, 500), &small[1..], (480, 240)),
            ("nor than two for one of its own", (30, 20), &small[1..], (60, 40)),
            ("but as many as cover what it covers", (30, 20), &small[..1], (168, 112)),
            ("enough for each room", (30, 20), &small[..], (168, 112)),
            ("whichever that is", (1000, 500), &small[..], (480, 240)),
            ("a line is not longer than any", (1000, 1), &small[..], (4096, 4)),
            ("nor thinner than a pixel", (u32::MAX, 1), &small[..], (4096, 1)),
        ] {
            assert_eq!(drawn_size(size, rooms), expected, "{what}");
        }
    }

    #[test]
    fn a_document_says_another_size_and_all_else_as_before() {
        for (what, document, expected) in [
            (
                "what it says it is large it shows in the other size",
                r#"<svg width="40" height="30px" fill="red"><g width="4"/></svg>"#,
                r#"<svg fill="red" width="80" height="60" viewBox="0 0 40 30"><g width="4"/></svg>"#,
            ),
            (
                "and what it says it shows it still does",
                "<svg viewBox='0 0 400 300' width='100%' height='100%'></svg>",
                r#"<svg width="80" height="60" viewBox="0 0 400 300"></svg>"#,
            ),
            (
                "whatever is before it, and whatever it is called",
                "<?xml version='1.0'?><!-- <svg> --><!DOCTYPE svg [<!ENTITY n 'x>'>]>\n<s:svg\n xmlns:s='&n;'\tid='\"'>A</s:svg>",
                "<?xml version='1.0'?><!-- <svg> --><!DOCTYPE svg [<!ENTITY n 'x>'>]>\n<s:svg xmlns:s=\"&n;\" id='\"' \
                 width=\"80\" height=\"60\" viewBox=\"0 0 40 30\">A</s:svg>",
            ),
        ] {
            assert_eq!(resized(document, (40, 30), (80, 60)).as_deref(), Some(expected), "{what}");
        }
        assert_eq!(resized("no drawing", (40, 30), (80, 60)), None);
    }

    #[test]
    fn a_drawing_the_system_leaves_something_out_of_is_for_a_page_in_the_size_it_says() {
        for (what, document, expected) in [
            (
                "text that is written as a page",
                "<svg width='40' height='30'><foreignObject><p>A</p></foreignObject></svg>",
                Some(
                    "<svg width=\"40\" height=\"30\" viewBox=\"0 0 40 30\"><foreignObject><p>A</p></foreignObject></svg>",
                ),
            ),
            (
                "the heads of arrows, in one that says only what it shows",
                "<svg viewBox='0 0 16 8'><s:marker/></svg>",
                Some(r#"<svg width="16" height="8" viewBox="0 0 16 8"><s:marker/></svg>"#),
            ),
            (
                "text along a line, in one that says nothing",
                "<svg><textPath/></svg>",
                Some(r#"<svg width="300" height="150" viewBox="0 0 300 150"><textPath/></svg>"#),
            ),
            ("the system draws all of it", "<svg><!-- <marker/> --><text>marker</text></svg>", None),
            ("it is none", "<html><marker/></html>", None),
        ] {
            assert_eq!(crate::image::for_page(document.as_bytes()).as_deref(), expected, "{what}");
        }
        assert_eq!(crate::image::for_page(b"<svg><marker/>\xd6\xd0</svg>"), None, "its letters are of another kind");
    }

    /// What `sips` of macOS 26.3.1 makes of a drawing without anything in it, one pixel large.
    const NOTHING: &str = "89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c489000000017352474200aece \
         1ce900000044655849664d4d002a00000008000187690004000000010000001a000000000003a00100030000 \
         000100010000a00200040000000100000001a0030004000000010000000100000000f9229dfe0000000b4944 \
         4154081d6360000200000500018dbb9bf30000000049454e44ae426082";

    #[test]
    fn a_drawing_is_shown_as_the_system_draws_it_and_as_large_as_it_says() {
        /// All white and as large as the document says, unless there is nothing in it.
        fn drawn(document: &[u8], format: MediaFormat) -> Option<Vec<u8>> {
            assert_eq!(format, MediaFormat::Svg);
            let document = std::str::from_utf8(document).unwrap();
            let side = |name: &str| document.split_once(&format!(" {name}=\""))?.1.split_once('"')?.0.parse().ok();
            let (width, height): (u32, usize) = (side("width")?, usize::try_from(side("height")?).ok()?);
            if document.contains("nothing") {
                return Some(bytes_of(NOTHING));
            }
            (!document.contains("broken")).then(|| stored_png(width, &vec![vec![0xff; width as usize / 8]; height]))
        }
        let look = |document: &str| {
            let small = decode_small(document.as_bytes(), &[PictureRoom::Whole(80, 60)], drawn)?;
            let Picture { width, height, rgba } = small.picture;
            assert!(rgba.iter().all(|value| *value == 255));
            Some((small.size, (width, height)))
        };
        assert_eq!(look("<svg width='400' height='300'></svg>"), Some(((400, 300), (80, 60))));
        assert_eq!(look("<svg viewBox='0 0 16 8'></svg>"), Some(((16, 8), (32, 16))));
        assert_eq!(look("<svg></svg>"), Some(((300, 150), (80, 40))), "it does not say how large it is");
        // In its own size it has two pixels for a point, as the screen has.
        let shown = decode_shown(b"<svg width='40' height='30'></svg>", drawn, &CancellationToken::default()).unwrap();
        assert_eq!((shown.size, shown.picture.width, shown.picture.height), ((40, 30), 80, 60));
        for (what, document) in [
            ("there is nothing in it to be seen", "<svg width='400' height='300'><g id='nothing'/></svg>"),
            ("the system cannot draw it", "<svg width='400' height='300'><broken></svg>"),
            ("it draws it without its words", "<svg width='400' height='300'><s:foreignObject/></svg>"),
            ("or its arrows", "<svg width='400' height='300'><defs><marker id='arrow'/></defs></svg>"),
            ("it is none", "<html></html>"),
        ] {
            assert_eq!(look(document), None, "{what}");
        }
        let other = b"<svg width='400' height='300'><text>\xd6\xd0</text></svg>";
        assert_eq!(decode_small(other, &[PictureRoom::Whole(80, 60)], drawn), None, "its letters are of another kind");
    }
}
