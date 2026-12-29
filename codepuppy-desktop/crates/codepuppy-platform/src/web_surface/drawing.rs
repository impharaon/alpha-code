//! What the application and its page that draws formulas, diagrams and drawings (`drawing_page/`) say to each other.

use std::borrow::Cow;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use codepuppy_preview::{Drawing, DrawingFailure, DrawingKind, Drawn, Picture};
use serde::Deserialize;

use super::DRAWING_PAGE_CSP;
use super::page::Answer;
use super::partitioned::own_file_of_page;
use crate::crypto::encode_base64;

/// The libraries the page draws with (`packages/ext/package.json`).
pub const DRAWING_LIBRARIES: &str = "katex 0.16.27, mermaid 11.17.2";

/// Where the page has its files, below [`super::DOCUMENT_HOST`].
pub(super) const DRAWING_PAGE: &str = "__codepuppy_drawing__";
pub(super) const DRAWING_PAGE_FILE: &str = "page.html";

const SCRIPT: &str = "text/javascript; charset=utf-8";
const STYLE: &str = "text/css; charset=utf-8";
/// The libraries, which are packaged beside the engine (`packages/ext/scripts/build-drawing-page.ts`).
const LIBRARY_FILES: [(&str, &str); 3] = [("katex.js", SCRIPT), ("katex.css", STYLE), ("mermaid.js", SCRIPT)];

/// The longest edge of a picture and the most pixels it has. One that would be larger is less sharp.
const MAX_EDGE: f32 = 8192.0;
const MAX_PIXELS: f32 = 12_000_000.0;

/// Every file of the page: its own, which are in the program, and the libraries in `folder`. `None` when one of
/// those is missing.
pub(super) fn drawing_page(folder: &Path) -> Option<Vec<Answer>> {
    let file = |name, media_type, body| own_file_of_page(DRAWING_PAGE, name, media_type, DRAWING_PAGE_CSP, body);
    let own = [
        (DRAWING_PAGE_FILE, "text/html; charset=utf-8", include_str!("drawing_page/page.html")),
        ("page.css", STYLE, include_str!("drawing_page/page.css")),
        ("page.js", SCRIPT, include_str!("drawing_page/page.js")),
    ];
    let own = own.map(|(name, media_type, text)| Some(file(name, media_type, Arc::from(text.as_bytes()))));
    let libraries =
        LIBRARY_FILES.map(|(name, media_type)| Some(file(name, media_type, fs::read(folder.join(name)).ok()?.into())));
    own.into_iter().chain(libraries).collect()
}

/// What the page is asked, as JSON.
pub(super) fn request(drawing: &Drawing) -> String {
    let Drawing { kind, source, size, ink: [red, green, blue], is_dark, width, scale: _ } = drawing;
    let written = || Cow::Borrowed(&**source);
    let (kind, source) = match kind {
        DrawingKind::Formula { is_apart: false } => ("line", written()),
        DrawingKind::Formula { is_apart: true } => ("apart", written()),
        DrawingKind::Diagram => ("diagram", written()),
        // As the address of an image nothing in it runs, and it loads nothing.
        DrawingKind::Picture => {
            ("picture", Cow::Owned(format!("data:image/svg+xml;base64,{}", encode_base64(source.as_bytes()))))
        }
    };
    let asked = serde_json::json!({
        "kind": kind,
        "source": source,
        "size": f32::from(*size) / 100.0,
        "ink": format!("#{red:02x}{green:02x}{blue:02x}"),
        "dark": is_dark,
        "width": width,
    });
    asked.to_string()
}

/// How large the page says that a drawing is, in CSS pixels, and how the view is to be for its picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Laid {
    width: f32,
    height: f32,
    ascent: f32,
    margin: f32,
    /// The size of the picture in pixels.
    pub pixels: [u32; 2],
}

impl Laid {
    /// The size of the view that shows the drawing and nothing else.
    pub fn view(&self) -> [f32; 2] {
        [self.width, self.height].map(|side| side + 2.0 * self.margin)
    }

    pub fn drawn(&self, picture: Picture) -> Drawn {
        let Self { width, height, ascent, margin, pixels: _ } = *self;
        Drawn { width, height, ascent, margin, picture: Some(picture), film: None }
    }
}

/// What the page `said` to the [`request`] for `drawing`.
pub(super) fn laid(drawing: &Drawing, said: &str) -> Result<Laid, DrawingFailure> {
    #[derive(Deserialize)]
    struct Said {
        refused: Option<String>,
        #[serde(default)]
        width: f32,
        #[serde(default)]
        height: f32,
        #[serde(default)]
        ascent: f32,
        #[serde(default)]
        margin: f32,
    }
    let Said { refused, width, height, ascent, margin } =
        serde_json::from_str(said).map_err(|_| DrawingFailure::Lost)?;
    if let Some(refused) = refused {
        return Err(DrawingFailure::Refused(refused));
    }
    if ![width, height].iter().all(|side| (1.0..=100_000.0).contains(side)) {
        return Err(DrawingFailure::Lost);
    }
    let view = [width, height].map(|side| side + 2.0 * margin);
    let most = (MAX_EDGE / view[0].max(view[1])).min((MAX_PIXELS / (view[0] * view[1])).sqrt());
    let scale = (f32::from(drawing.scale) / 100.0).min(most);
    let pixels = view.map(|side| (side * scale).round().max(1.0) as u32);
    Ok(Laid { width, height, ascent, margin, pixels })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diagram() -> Drawing {
        Drawing {
            kind: DrawingKind::Diagram,
            source: Arc::from("flowchart TD\n  A[\"</script>\"] --> B"),
            size: 1400,
            ink: [1, 2, 255],
            is_dark: true,
            width: None,
            scale: 200,
        }
    }

    #[test]
    fn the_page_is_told_all_that_a_drawing_depends_on() {
        let asked =
            |drawing: &Drawing| -> serde_json::Value { serde_json::from_str(&request(drawing)).unwrap_or_default() };
        let wanted = serde_json::json!({
            "kind": "diagram", "source": "flowchart TD\n  A[\"</script>\"] --> B",
            "size": 14.0, "ink": "#0102ff", "dark": true, "width": null,
        });
        assert_eq!(asked(&diagram()), wanted);
        let line = asked(&Drawing { kind: DrawingKind::Formula { is_apart: false }, width: Some(680), ..diagram() });
        assert_eq!([&line["kind"], &line["width"]], [&serde_json::json!("line"), &serde_json::json!(680)]);
        // A drawing that came as a file is handed in as an image, which runs nothing and loads nothing.
        let file = asked(&Drawing { kind: DrawingKind::Picture, source: Arc::from("<svg>\u{e9}</svg>"), ..diagram() });
        assert_eq!([&file["kind"], &file["source"]], ["picture", "data:image/svg+xml;base64,PHN2Zz7DqTwvc3ZnPg=="]);
    }

    #[test]
    fn an_answer_is_a_size_or_what_is_wrong_and_anything_else_is_nothing() {
        let said = r#"{"width":120,"height":30,"ascent":22,"margin":4}"#;
        let laid = |said: &str| laid(&diagram(), said);
        let found = laid(said).map(|laid| (laid.view(), laid.pixels));
        assert_eq!(found, Ok(([128.0, 38.0], [256, 76])));
        assert_eq!(laid(r#"{"refused":"Parse error"}"#), Err(DrawingFailure::Refused(String::from("Parse error"))));
        for nothing in
            ["", "{}", "null", r#"{"width":0,"height":3}"#, r#"{"width":null}"#, r#"{"width":1e9,"height":1}"#]
        {
            assert_eq!(laid(nothing), Err(DrawingFailure::Lost), "{nothing}");
        }
    }

    #[test]
    fn a_very_large_drawing_is_less_sharp_and_whole() {
        let pixels = |width: u32, height: u32| {
            let said = format!(r#"{{"width":{width},"height":{height},"ascent":0,"margin":0}}"#);
            laid(&diagram(), &said).map(|laid| laid.pixels)
        };
        assert_eq!(pixels(1000, 800), Ok([2000, 1600]));
        assert_eq!(pixels(10_000, 100), Ok([8192, 82]));
        let [width, height] = pixels(4000, 4000).unwrap_or_default();
        assert!(width == height && (3400..3500).contains(&width), "{width}x{height}");
    }

    #[test]
    fn the_libraries_are_those_the_page_is_built_with() {
        let package: serde_json::Value =
            serde_json::from_str(include_str!("../../../../../packages/ext/package.json")).unwrap_or_default();
        let of = |name: &str| format!("{name} {}", package["dependencies"][name].as_str().unwrap_or_default());
        assert_eq!(DRAWING_LIBRARIES, [of("katex"), of("mermaid")].join(", "));
    }
}
