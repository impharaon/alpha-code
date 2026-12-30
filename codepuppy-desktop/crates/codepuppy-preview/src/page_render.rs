//! A page of HTML the assistant wrote, as pictures: a design becomes one picture of its whole canvas and is put where
//! it was asked for, any other page is looked at piece by piece as in a window. The engine asks for it, and the model
//! sees what comes of it.
//!
//! What is asked for, how large the pictures are, what is said when there are none and the receipt that says how they
//! were made are decided here ([`PagesUnderWay::draw`]). The page itself is code of anybody: whoever draws it ([`PagePort`])
//! gives it no network and no file but those that lie beside it ([`BesidePage`]).

use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use codepuppy_contracts::primitives::Sha256Digest;
use serde::Serialize;

use crate::image::{Picture, held, png_of};
use crate::office::CancellationToken;

/// How long one request may take. The engine waits for three minutes, and what it is told then is told before.
pub const PAGE_RENDER_WITHIN: Duration = Duration::from_secs(178);

/// The name the page has for itself, whatever its file is called.
pub const RENDERED_PAGE: &str = "source.html";

/// A size in CSS pixels, which is the size of the picture on every screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageSize {
    pub width: u32,
    pub height: u32,
}

impl PageSize {
    /// The window a page is looked at in when nobody asks for another.
    pub const USUAL: Self = Self { width: 1440, height: 900 };
}

/// What a page is drawn for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PageUse {
    /// It is looked at before it is handed over.
    Html,
    /// It becomes a picture.
    Design,
}

/// One request, with the paths as it names them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageOrder {
    pub check: String,
    pub revision: u8,
    pub is_for: PageUse,
    pub source: String,
    /// What the source was when it was asked for. No other is drawn.
    pub source_digest: Sha256Digest,
    /// Where the picture of a design goes.
    pub target: Option<String>,
    pub viewport: Option<PageSize>,
}

impl PageOrder {
    fn is_meant(&self) -> bool {
        let is_name = !matches!(self.check.as_str(), "" | "." | "..") && !self.check.contains(['/', '\\']);
        is_name && self.revision <= 1 && self.target.is_some() == (self.is_for == PageUse::Design)
    }

    fn artifact(&self, path: &str, digest: Sha256Digest) -> PageArtifact {
        PageArtifact {
            check_id: self.check.clone(),
            kind: self.is_for,
            source_path: self.source.clone(),
            source_sha256: self.source_digest,
            artifact_path: path.to_owned(),
            artifact_sha256: digest,
        }
    }
}

/// Whether the picture of a design may be put at `target`: a PNG in the folder `project`, and not the page itself. All
/// three are real paths, with `/` between their names.
pub fn is_design_target(project: &str, source: &str, target: &str) -> bool {
    let inside = target.strip_prefix(project).and_then(|rest| rest.strip_prefix('/'));
    inside.is_some() && target != source && target.to_lowercase().ends_with(".png")
}

/// The type of a file a page may have beside it, by its ending. A page gets no other.
fn type_beside(path: &str) -> Option<&'static str> {
    let (_, ending) = path.rsplit_once('.')?;
    Some(match ending.to_lowercase().as_str() {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "svg" => "image/svg+xml",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        _ => return None,
    })
}

/// The files in the folder of a page.
pub trait PageNeighbours: Send + Sync {
    /// The file at `path`, seen from that folder. `None` for one that is not there, is a link or lies out of it.
    fn file(&self, path: &str) -> Option<Vec<u8>>;
}

/// What a page finds beside it, and what it asked for in vain.
pub struct BesidePage {
    files: Box<dyn PageNeighbours>,
    missing: Mutex<Vec<String>>,
}

impl BesidePage {
    pub fn new(files: Box<dyn PageNeighbours>) -> Self {
        Self { files, missing: Mutex::default() }
    }

    /// The type and the bytes of the file at `path`. Reads the disk.
    pub fn file(&self, path: &str) -> Option<(&'static str, Vec<u8>)> {
        let found = self.files.file(path);
        if found.is_none() {
            self.missing.lock().unwrap_or_else(PoisonError::into_inner).push(path.to_owned());
        }
        Some((type_beside(path)?, found?))
    }

    fn missing(&self) -> Vec<String> {
        self.missing.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// The files of one request. An adapter follows no link to write, and writes nothing where the engine that asks may not.
/// What it says when it fails goes to the model.
pub trait PageFiles {
    /// The page as it is on the disk now, or what is wrong with its path.
    fn source(&self) -> Result<Vec<u8>, String>;
    /// Looks whether the pictures may go where they are to. Writes nothing.
    fn prepare(&self) -> Result<(), String>;
    /// What lies in the place of the picture of a design: the digest of a file, one of its own for anything else and
    /// `None` for nothing.
    fn lies_there(&self) -> Option<Sha256Digest>;
    /// Finishes the picture of a design beside its place, asks `if_so`, and puts it there in one step. Nothing is
    /// touched or left where that says no. Returns the digest of what is there now.
    fn put_design(&self, png: &[u8], if_so: &dyn Fn() -> bool) -> Result<Sha256Digest, String>;
    /// Puts the file `name` in the folder of the pictures, which it makes, and returns its path.
    fn put(&self, name: &str, bytes: &[u8]) -> Result<String, String>;
}

/// A page for [`PagePort::open_unseen`].
pub struct SealedPage {
    /// The window it is opened in.
    pub window: PageSize,
    pub html: Arc<[u8]>,
    pub beside: Arc<BesidePage>,
    /// A bar at its edge is no part of a page that is looked at.
    pub hides_scrollbars: bool,
    /// How long it may stay open.
    pub within: Duration,
    /// Cancelled once nobody waits for it.
    pub stop: CancellationToken,
}

/// What a page is once its fonts and pictures are there, in CSS pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PageMeasure {
    pub width: f64,
    pub height: f64,
    /// The size of its canvas, or else of its body. A side that has none is `None`.
    pub canvas: [Option<f64>; 2],
    /// How many of its pictures are there and cannot be drawn.
    pub undrawn: u32,
}

/// Why a page is not drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageTrouble {
    /// Its time is over, or nobody waits for it any more.
    Over,
    /// Nothing here draws a page.
    NoView,
    /// It could not be loaded or drawn.
    Lost(String),
}

/// A page in a view nobody sees. The view goes with it.
pub trait UnseenPage {
    /// Waits until the page has its fonts and pictures.
    fn measured(&mut self) -> Result<PageMeasure, PageTrouble>;
    /// Makes the window as large as `canvas` and takes a picture of all it shows.
    fn canvas(&mut self, canvas: PageSize) -> Result<Picture, PageTrouble>;
    /// Takes a picture of `piece` of the page, as far down as `from`.
    fn piece(&mut self, from: u32, piece: PageSize) -> Result<Picture, PageTrouble>;
    /// The scheme of each reference that was not followed, such as `https:`.
    fn blocked(&mut self) -> Result<Vec<String>, PageTrouble>;
}

/// Opens pages in views nobody sees. Each waits for its page and for nothing else, so never from a frame.
pub trait PagePort: Send + Sync {
    /// The version of what draws them.
    fn version(&self) -> String;
    fn open_unseen<'a>(&'a self, page: SealedPage) -> Result<Box<dyn UnseenPage + 'a>, PageTrouble>;
}

/// Why there are no pictures (`RenderResult` of `packages/util/src/codepuppy-document.ts`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageFault {
    InvalidInput,
    SourceMissing,
    SourceChanged,
    /// Nothing here draws pages.
    Runtime,
    Raster,
    Timeout,
}

/// What is said when there are none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotDrawn {
    pub fault: PageFault,
    pub detail: String,
    /// What there is all the same: the page itself, or a design whose picture is in its place already.
    pub artifact: Option<Box<PageArtifact>>,
}

/// What was made, from what (`DocumentArtifactRecord`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PageArtifact {
    pub check_id: String,
    pub kind: PageUse,
    pub source_path: String,
    pub source_sha256: Sha256Digest,
    pub artifact_path: String,
    pub artifact_sha256: Sha256Digest,
}

/// One picture (`RenderPage`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DrawnPage {
    pub number: usize,
    pub path: String,
    pub sha256: Sha256Digest,
    pub width: u32,
    pub height: u32,
}

/// How the pictures were made (`RenderReceipt`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PageReceipt {
    #[serde(flatten)]
    pub artifact: PageArtifact,
    pub id: String,
    pub revision: u8,
    pub renderer: &'static str,
    pub renderer_version: String,
    pub pages: Vec<DrawnPage>,
    pub page_count: usize,
    /// A page follows no template.
    pub template: Option<()>,
    /// What is missing in the pictures.
    pub diagnostics: Vec<String>,
}

type Trouble = (PageFault, String);

fn raster(detail: impl Into<String>) -> Trouble {
    (PageFault::Raster, detail.into())
}

/// `what` is another than when the drawing began.
fn changed(what: &str) -> Trouble {
    (PageFault::SourceChanged, format!("{what} changed during capture"))
}

fn said(trouble: PageTrouble) -> Trouble {
    match trouble {
        PageTrouble::Over => (PageFault::Timeout, String::from("HTML document rendering timeout")),
        PageTrouble::NoView => (PageFault::Runtime, String::from("this computer does not draw pages of HTML now")),
        PageTrouble::Lost(detail) => raster(detail),
    }
}

/// Where each piece of a page begins that is `height` high and seen in `window`, and how large it is.
fn pieces(window: PageSize, height: u32) -> impl Iterator<Item = (u32, PageSize)> {
    let step = usize::try_from(window.height).unwrap_or(usize::MAX).max(1);
    let of = move |from| (from, PageSize { width: window.width, height: window.height.min(height - from) });
    (0..height).step_by(step).map(of)
}

/// A side the page gave, in whole pixels.
fn whole(side: f64) -> Option<u32> {
    // What is larger than that is as good as endless, and ends with its time.
    (side.is_finite() && side > 0.0).then(|| side.ceil().min(f64::from(u32::MAX)) as u32)
}

/// Whether a picture of `size` can be had. What bounds it is the memory it takes.
fn fits(size: PageSize) -> Result<(), Trouble> {
    let PageSize { width, height } = size;
    let bytes = held([width, height, 4].map(|side| usize::try_from(side).unwrap_or(usize::MAX)));
    bytes.map(drop).ok_or_else(|| raster(format!("a picture of {width} by {height} is too large")))
}

/// The pages one engine has drawn now, each by the number of the request that waits for it. They are drawn side by
/// side.
#[derive(Default)]
pub struct PagesUnderWay(Mutex<UnderWay>);

#[derive(Default)]
struct UnderWay {
    /// Cancelled once nobody waits for the page.
    pages: BTreeMap<u64, CancellationToken>,
    is_over: bool,
}

impl PagesUnderWay {
    fn now(&self) -> MutexGuard<'_, UnderWay> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes `request` as it arrives, before anything that takes it back can.
    pub fn awaits(&self, request: u64) {
        self.token(request);
    }

    fn token(&self, request: u64) -> CancellationToken {
        let mut now = self.now();
        let token = now.pages.entry(request).or_default().clone();
        if now.is_over {
            token.cancel();
        }
        token
    }

    /// Nobody waits for `request` any more: its page ends, and also one that was to be drawn.
    pub fn take_back(&self, request: u64) {
        if let Some(token) = self.now().pages.get(&request) {
            token.cancel();
        }
    }

    /// The engine is gone, and nothing is drawn for it from here on.
    pub fn end(&self) {
        let mut now = self.now();
        now.is_over = true;
        now.pages.values().for_each(CancellationToken::cancel);
    }

    /// Has the page of `order` drawn by `port` for `request`, puts its pictures and their receipt in `files` and returns
    /// that. `id` is the name of its folder there, and `beside` what lies in the folder of the page. The view is closed
    /// by then, whatever became of the page. It takes as long as that does.
    pub fn draw(
        &self,
        request: u64,
        (order, id): (&PageOrder, &str),
        files: &dyn PageFiles,
        beside: BesidePage,
        port: Option<&dyn PagePort>,
    ) -> Result<PageReceipt, NotDrawn> {
        let (stop, mut artifact) = (self.token(request), None);
        let drawn = Drawing { order, id, files, port, stop: &stop }.done(beside, &mut artifact);
        self.now().pages.remove(&request);
        drawn.map_err(|(fault, detail)| NotDrawn { fault, detail, artifact: artifact.map(Box::new) })
    }
}

struct Drawing<'a> {
    order: &'a PageOrder,
    id: &'a str,
    files: &'a dyn PageFiles,
    port: Option<&'a dyn PagePort>,
    stop: &'a CancellationToken,
}

impl Drawing<'_> {
    fn done(&self, beside: BesidePage, artifact: &mut Option<PageArtifact>) -> Result<PageReceipt, Trouble> {
        let Self { order, id, files, port, stop } = *self;
        if !order.is_meant() {
            return Err((PageFault::InvalidInput, String::from("invalid HTML document request")));
        }
        self.still()?;
        let port = port.ok_or_else(|| said(PageTrouble::NoView))?;
        let html = files.source().map_err(|detail| (PageFault::SourceMissing, detail))?;
        if std::str::from_utf8(&html).is_err() {
            return Err(raster("the HTML source is not encoded in UTF-8"));
        }
        if html.starts_with(b"%PDF-") || html.starts_with(b"PK") {
            return Err(raster("HTML request does not match the source format"));
        }
        if Sha256Digest::hash_bytes(&html) != order.source_digest {
            return Err((PageFault::SourceChanged, String::from("HTML source changed before capture")));
        }
        if order.is_for == PageUse::Html {
            *artifact = Some(order.artifact(&order.source, order.source_digest));
        }
        let window = order.viewport.unwrap_or(PageSize::USUAL);
        fits(window)?;
        files.prepare().map_err(raster)?;
        let lay_there = files.lies_there();

        let beside = Arc::new(beside);
        let page = SealedPage {
            window,
            html: html.into(),
            beside: Arc::clone(&beside),
            hides_scrollbars: order.is_for == PageUse::Html,
            within: PAGE_RENDER_WITHIN,
            stop: stop.clone(),
        };
        let mut page = port.open_unseen(page).map_err(said)?;
        let measure = page.measured().map_err(said)?;
        let sides = whole(measure.width).zip(whole(measure.height));
        let (_, height) = sides.ok_or_else(|| raster("invalid HTML document dimensions"))?;
        // Kept here until the page was looked at again: what is written in the project is found there.
        let mut drawn = Vec::new();
        match order.is_for {
            PageUse::Design => {
                let declared = || {
                    let [width, height] = measure.canvas.map(|side| side.and_then(whole));
                    Some(PageSize { width: width?, height: height? })
                };
                let canvas = order.viewport.or_else(declared).ok_or_else(|| {
                    let detail = "design source has no declared canvas; specify its viewport";
                    (PageFault::InvalidInput, String::from(detail))
                })?;
                fits(canvas)?;
                drawn.push((png(&page.canvas(canvas).map_err(said)?, canvas)?, canvas));
            }
            PageUse::Html => {
                for (from, piece) in pieces(window, height) {
                    drawn.push((png(&page.piece(from, piece).map_err(said)?, piece)?, piece));
                }
            }
        }
        let blocked = page.blocked().map_err(said)?;
        drop(page);
        match (&order.target, &drawn[..]) {
            (Some(target), [(png, _), ..]) => {
                let refused = Cell::new(None);
                let if_so = || {
                    let looked = self.is_as_it_was().and_then(|()| {
                        // What came there meanwhile stays, unless it is this very picture, which another request made.
                        let may_lie = [None, lay_there, Some(Sha256Digest::hash_bytes(png))];
                        if may_lie.contains(&files.lies_there()) { Ok(()) } else { Err(changed("design PNG target")) }
                    });
                    let is_so = looked.is_ok();
                    refused.set(looked.err());
                    is_so
                };
                let put = files.put_design(png, &if_so);
                let digest = put.map_err(|detail| refused.take().unwrap_or_else(|| raster(detail)))?;
                *artifact = Some(order.artifact(target, digest));
            }
            _ => self.is_as_it_was()?,
        }
        let kept = drawn.iter().zip(1..).map(|((png, size), number)| self.keep(number, png, *size));
        let pages = kept.collect::<Result<Vec<_>, _>>()?;
        let mut diagnostics = Vec::new();
        if measure.undrawn > 0 {
            diagnostics.push(format!("{} image decode(s) failed", measure.undrawn));
        }
        diagnostics.extend(beside.missing().iter().map(|path| format!("local reference unavailable: {path}")));
        diagnostics.extend(blocked.iter().map(|scheme| format!("external reference blocked: {scheme}")));
        let receipt = PageReceipt {
            artifact: artifact.clone().ok_or_else(|| raster("nothing was made of the page"))?,
            id: id.to_owned(),
            revision: order.revision,
            renderer: "webkit",
            renderer_version: port.version(),
            page_count: pages.len(),
            pages,
            template: None,
            diagnostics,
        };
        let written = serde_json::to_vec(&receipt).map_err(|error| raster(error.to_string()))?;
        files.put("receipt.json", &written).map_err(raster)?;
        Ok(receipt)
    }

    /// Whether somebody waits for the page.
    fn still(&self) -> Result<(), Trouble> {
        if self.stop.is_cancelled() { Err(said(PageTrouble::Over)) } else { Ok(()) }
    }

    /// Whether somebody waits for the pictures, and the page is still the one they show.
    fn is_as_it_was(&self) -> Result<(), Trouble> {
        self.still()?;
        let now = self.files.source().map(|html| Sha256Digest::hash_bytes(&html));
        if now == Ok(self.order.source_digest) { Ok(()) } else { Err(changed("HTML source")) }
    }

    fn keep(&self, number: usize, png: &[u8], size: PageSize) -> Result<DrawnPage, Trouble> {
        let path = self.files.put(&format!("{number}.png"), png).map_err(raster)?;
        let PageSize { width, height } = size;
        Ok(DrawnPage { number, path, sha256: Sha256Digest::hash_bytes(png), width, height })
    }
}

/// `picture` as a file, if it is all of `size`.
fn png(picture: &Picture, size: PageSize) -> Result<Vec<u8>, Trouble> {
    if (picture.width, picture.height) != (size.width, size.height) {
        return Err(raster("the picture is not all of the page"));
    }
    png_of(picture).ok_or_else(|| raster("the picture has not all of its pixels"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
