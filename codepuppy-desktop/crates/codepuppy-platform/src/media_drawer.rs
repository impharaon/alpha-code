//! A picture of a kind that is not decoded here, as the system draws it: a drawing (SVG), and AVIF.
//!
//! The file may be anybody's, and some drawings of a few lines take the system forever or break it. So a program of the
//! system draws it, and whatever a file makes of that ends with it, when its [time](drawn_within) is over at the latest.
//! It asks neither the network nor the disk for what a document names.

use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::time::Duration;

use codepuppy_preview::MediaFormat;

use crate::crypto::{OsSecretSource, mint_token};
use crate::hardening::restrict_directory_to_owner;
use crate::subprocess::{ToolRun, run};
use crate::{HostTarget, host_target};

/// Makes a picture of one kind from one of another, as large as that says it is.
const CONVERTER: &str = "/usr/bin/sips";

/// Longer than any file of this format takes that somebody made to be looked at. A photo can have as many pixels as any
/// picture that is shown, and a drawing has no more than it is drawn with.
const fn drawn_within(format: MediaFormat) -> Duration {
    Duration::from_secs(if matches!(format, MediaFormat::Avif) { 20 } else { 10 })
}

/// A picture (PNG) of `file`, as large as that says it is. `None` when it is not of this `format`, breaks the system or
/// takes too long, and where the system draws none: AVIF is drawn by macOS 13 and later.
pub fn draw_media(file: &[u8], format: MediaFormat) -> Option<Vec<u8>> {
    let name = mint_token(&OsSecretSource).ok()?;
    let folder = std::env::temp_dir().join(format!("codepuppy-picture-{}", &name.expose_secret()[..32]));
    convert_in(&folder, file, [format.name(), "png"], drawn_within(format))
}

/// `file` of the first of these formats as one of the second, with what is needed meanwhile in `folder`, which is there
/// no longer than that.
fn convert_in(folder: &Path, file: &[u8], [is, becomes]: [&str; 2], within: Duration) -> Option<Vec<u8>> {
    if host_target() != HostTarget::MacOs {
        return None;
    }
    fs::create_dir(folder).ok()?;
    let [from, to] = [is, becomes].map(|format| folder.join(format!("picture.{format}")));
    let written = restrict_directory_to_owner(folder).and_then(|()| fs::write(&from, file));
    let args = ["-s", "format", becomes].map(OsString::from);
    let args = args.into_iter().chain([from.into(), "--out".into(), to.clone().into()]);
    let tool = ToolRun {
        program: Path::new(CONVERTER),
        args: args.collect(),
        stdin: Vec::new(),
        timeout: within,
        // It says what it does, which nobody reads.
        stdout_cap: 0,
    };
    let done = written.ok().and_then(|()| run(tool).ok()).filter(|done| done.status.success());
    let drawn = done.and_then(|_| fs::read(&to).ok());
    fs::remove_dir_all(folder).ok();
    drawn
}

#[cfg(all(test, target_os = "macos"))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(crate) mod tests {
    use std::io;
    use std::net::TcpListener;
    use std::sync::Arc;

    use codepuppy_preview::{CancellationToken, DrawingState, Drawn, Picture, PictureRoom, decode_small};

    use super::*;
    use crate::crypto::encode_base64;

    const ROOT: &str = "<svg xmlns='http://www.w3.org/2000/svg' xmlns:xlink='http://www.w3.org/1999/xlink'";

    #[test]
    fn a_drawing_is_drawn_with_nothing_but_what_is_in_it() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let folder = std::env::temp_dir().join(format!("cp-svg-in-it-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let blue = format!("{ROOT} width='4' height='4'><rect width='4' height='4' fill='blue'/></svg>");
        let blue = draw_media(blue.as_bytes(), MediaFormat::Svg);
        let (blue, file) = (blue.unwrap(), folder.join("blue.png"));
        fs::write(&file, &blue).unwrap();
        let addresses = [
            format!("data:image/png;base64,{}", encode_base64(&blue)),
            format!("file://{}", file.display()),
            format!("http://{}/blue.png", server.local_addr().unwrap()),
        ];
        let images = (1..).zip(&addresses).map(|(at, address)| {
            format!("<image x='{}' width='10' height='30' preserveAspectRatio='none' xlink:href='{address}'/>", at * 10)
        });
        let red = "<rect width='10' height='30' fill='#d02020'/>";
        let document = format!("{ROOT} width='40' height='30'>{red}{}</svg>", images.collect::<String>());
        let small = decode_small(document.as_bytes(), &[PictureRoom::Whole(480, 360)], draw_media).unwrap();
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!((small.size, small.picture.width, small.picture.height), ((40, 30), 80, 60));
        let middle = &small.picture.rgba[80 * 4 * 30..];
        let seen = [10, 30, 50, 70].map(|across| &middle[across * 4..][..4]);
        assert_eq!(seen[..2], [&[208, 32, 32, 255], &[0, 0, 255, 255]]);
        // The system draws a red cross where a picture is missing.
        assert!(!seen[2..].contains(&seen[1]), "what is on the disk or in the network is not in it: {seen:?}");
        assert_eq!(server.accept().unwrap_err().kind(), io::ErrorKind::WouldBlock, "nobody was asked for one");
    }

    /// A photo in AVIF of 48 by 32 pixels, all of them blue: the system makes it itself. `folder` is not there yet.
    pub(crate) fn blue_photo(folder: &Path) -> Vec<u8> {
        let page = format!("{ROOT} width='48' height='32'><rect width='48' height='32' fill='rgb(40,80,200)'/></svg>");
        let still = draw_media(page.as_bytes(), MediaFormat::Svg).unwrap();
        let limit = drawn_within(MediaFormat::Avif);
        convert_in(folder, &still, ["png", "avif"], limit).expect("macOS 13 and later make one")
    }

    #[test]
    fn a_photo_in_avif_has_the_pixels_and_colours_it_was_made_of() {
        const COLOUR: [u8; 3] = [40, 80, 200];
        let folder = std::env::temp_dir().join(format!("cp-avif-{}", std::process::id()));
        let photo = blue_photo(&folder);
        let cancel = CancellationToken::default();
        let shown = DrawingState::of_picture(&Arc::from(&photo[..]), draw_media, &cancel);
        let DrawingState::Drawn(Drawn { width, height, picture: Some(Picture { rgba, .. }), .. }) = shown else {
            panic!("it is drawn: {shown:?}");
        };
        assert_eq!((width, height, rgba.len()), (48.0, 32.0, 48 * 32 * 4));
        let is_it = |pixel: &[u8]| pixel[3] == 255 && COLOUR.iter().zip(pixel).all(|(one, is)| one.abs_diff(*is) < 8);
        assert!(rgba.chunks(4).all(is_it), "{:?}", &rgba[..4]);
        // Of one that is cut there is nothing, and nothing is left behind.
        let cut: Arc<[u8]> = Arc::from(&photo[..photo.len() / 2]);
        assert_eq!(DrawingState::of_picture(&cut, draw_media, &cancel), DrawingState::Refused("".into()));
        assert_eq!(convert_in(&folder, &cut, ["avif", "png"], drawn_within(MediaFormat::Avif)), None);
        assert!(!folder.exists());
    }

    #[test]
    fn a_document_that_cannot_be_drawn_or_takes_forever_gives_nothing_and_leaves_nothing() {
        const DRAWN_WITHIN: Duration = drawn_within(MediaFormat::Svg);
        let folder = std::env::temp_dir().join(format!("cp-svg-{}", std::process::id()));
        let draws = |document: &str, within| {
            let is_drawn = convert_in(&folder, document.as_bytes(), ["svg", "png"], within).is_some();
            assert!(!folder.exists());
            is_drawn
        };
        let head = format!("{ROOT} width='40' height='30'>");
        let whole = format!("{head}<rect width='40' height='30'/></svg>");
        assert!(draws(&whole, DRAWN_WITHIN));
        assert!(!draws(&whole[..whole.len() - 6], DRAWN_WITHIN), "it is cut");
        assert!(!draws("", DRAWN_WITHIN));
        // Each mask is ten times the one before.
        let shape = "<rect width='40' height='30' fill='white'";
        let masks = (1..9).map(|at| {
            let part = format!("{shape} mask='url(#m{})'/>", at - 1);
            format!("<mask id='m{at}'>{}</mask>", part.repeat(10))
        });
        let masks: String = masks.collect();
        let forever = format!("{head}<mask id='m0'>{shape}/></mask>{masks}{shape} mask='url(#m8)'/></svg>");
        let since = std::time::Instant::now();
        assert!(!draws(&forever, Duration::from_millis(300)));
        assert!(since.elapsed() < DRAWN_WITHIN, "it is not waited for");
    }
}
