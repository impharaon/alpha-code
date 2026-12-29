//! A drawing (SVG) as the system draws it.
//!
//! The document may be anybody's, and some of a few lines take the system forever or break it. So a program of the
//! system draws it, and whatever a document makes of that ends with it, after [`DRAWN_WITHIN`] at the latest. It asks
//! neither the network nor the disk for what a document names.

use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::time::Duration;

use crate::crypto::{OsSecretSource, mint_token};
use crate::hardening::restrict_directory_to_owner;
use crate::subprocess::{ToolRun, run};
use crate::{HostTarget, host_target};

/// Makes a picture of one kind from one of another, as large as that says it is.
const CONVERTER: &str = "/usr/bin/sips";
/// Longer than any drawing takes that somebody made to be looked at.
const DRAWN_WITHIN: Duration = Duration::from_secs(10);

/// A picture (PNG) of `document`, as large as that says it is. `None` when it is no drawing, breaks the system or takes
/// too long, and where the system draws none.
pub fn draw_svg(document: &str) -> Option<Vec<u8>> {
    let name = mint_token(&OsSecretSource).ok()?;
    draw_in(
        &std::env::temp_dir().join(format!("codepuppy-svg-{}", &name.expose_secret()[..32])),
        document,
        DRAWN_WITHIN,
    )
}

/// The same with what it needs meanwhile in `folder`, which is there no longer than that.
fn draw_in(folder: &Path, document: &str, within: Duration) -> Option<Vec<u8>> {
    if host_target() != HostTarget::MacOs {
        return None;
    }
    fs::create_dir(folder).ok()?;
    let (from, to) = (folder.join("drawing.svg"), folder.join("drawing.png"));
    let written = restrict_directory_to_owner(folder).and_then(|()| fs::write(&from, document));
    let args =
        ["-s", "format", "png"].map(OsString::from).into_iter().chain([from.into(), "--out".into(), to.clone().into()]);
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
#[allow(clippy::unwrap_used)]
mod tests {
    use std::io;
    use std::net::TcpListener;

    use codepuppy_preview::{PictureRoom, decode_small};

    use super::*;
    use crate::crypto::encode_base64;

    const ROOT: &str = "<svg xmlns='http://www.w3.org/2000/svg' xmlns:xlink='http://www.w3.org/1999/xlink'";

    #[test]
    fn a_drawing_is_drawn_with_nothing_but_what_is_in_it() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let folder = std::env::temp_dir().join(format!("cp-svg-in-it-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let blue = draw_svg(&format!("{ROOT} width='4' height='4'><rect width='4' height='4' fill='blue'/></svg>"));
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
        let small = decode_small(document.as_bytes(), &[PictureRoom::Whole(480, 360)], draw_svg).unwrap();
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!((small.size, small.picture.width, small.picture.height), ((40, 30), 80, 60));
        let middle = &small.picture.rgba[80 * 4 * 30..];
        let seen = [10, 30, 50, 70].map(|across| &middle[across * 4..][..4]);
        assert_eq!(seen[..2], [&[208, 32, 32, 255], &[0, 0, 255, 255]]);
        // The system draws a red cross where a picture is missing.
        assert!(!seen[2..].contains(&seen[1]), "what is on the disk or in the network is not in it: {seen:?}");
        assert_eq!(server.accept().unwrap_err().kind(), io::ErrorKind::WouldBlock, "nobody was asked for one");
    }

    #[test]
    fn a_document_that_cannot_be_drawn_or_takes_forever_gives_nothing_and_leaves_nothing() {
        let folder = std::env::temp_dir().join(format!("cp-svg-{}", std::process::id()));
        let draws = |document: &str, within| {
            let is_drawn = draw_in(&folder, document, within).is_some();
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
