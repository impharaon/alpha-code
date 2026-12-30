//! The page, the disk and the view are played here: what counts is what is asked of them and what is said of it.

use std::cell::RefCell;
use std::collections::BTreeMap;

use serde_json::json;

use super::*;
use crate::image::decode_icon;

const HTML: &[u8] = b"<!doctype html><canvas width=320 height=200></canvas>";

fn order(is_for: PageUse) -> PageOrder {
    PageOrder {
        check: "chk_1".into(),
        revision: 0,
        is_for,
        source: "/u/repo/poster.html".into(),
        source_digest: Sha256Digest::hash_bytes(HTML),
        target: (is_for == PageUse::Design).then(|| "/u/repo/poster.png".into()),
        viewport: None,
    }
}

/// A disk with the page on it.
struct Disk {
    source: RefCell<Result<Vec<u8>, String>>,
    /// What it says of the folder, and of the place of the picture.
    folder: Result<(), String>,
    target: Result<(), String>,
    written: RefCell<BTreeMap<String, Vec<u8>>>,
    /// What the page is by the time it is drawn.
    then: Option<Vec<u8>>,
    /// What lies in the place of the picture, and by the time that is finished beside it.
    there: RefCell<Option<Sha256Digest>>,
    there_then: Option<Sha256Digest>,
}

impl Disk {
    fn new() -> Self {
        let (source, written, there) = (RefCell::new(Ok(HTML.to_vec())), RefCell::default(), RefCell::default());
        Self { source, folder: Ok(()), target: Ok(()), written, then: None, there, there_then: None }
    }

    fn names(&self) -> Vec<String> {
        self.written.borrow().keys().cloned().collect()
    }
}

impl PageFiles for Disk {
    fn source(&self) -> Result<Vec<u8>, String> {
        let now = self.source.borrow().clone();
        if let Some(then) = &self.then {
            *self.source.borrow_mut() = Ok(then.clone());
        }
        now
    }

    fn prepare(&self) -> Result<(), String> {
        self.folder.clone()
    }

    fn lies_there(&self) -> Option<Sha256Digest> {
        *self.there.borrow()
    }

    fn put_design(&self, png: &[u8], if_so: &dyn Fn() -> bool) -> Result<Sha256Digest, String> {
        self.target.clone()?;
        if self.there_then.is_some() {
            *self.there.borrow_mut() = self.there_then;
        }
        if !if_so() {
            return Err("it was not to be".into());
        }
        self.written.borrow_mut().insert("poster.png".into(), png.to_vec());
        Ok(Sha256Digest::hash_bytes(png))
    }

    fn put(&self, name: &str, bytes: &[u8]) -> Result<String, String> {
        self.written.borrow_mut().insert(name.into(), bytes.to_vec());
        Ok(format!("/u/repo/.document-output/chk_1/0/job/{name}"))
    }
}

struct Nothing;

impl PageNeighbours for Nothing {
    fn file(&self, path: &str) -> Option<Vec<u8>> {
        path.starts_with("there").then(|| b"x".to_vec())
    }
}

/// A view that shows a page of one size, and notes what it was asked.
struct View {
    measure: Result<PageMeasure, PageTrouble>,
    asked: Mutex<Vec<String>>,
    is_open: Mutex<bool>,
    /// The picture has so many lines less than it should.
    lacks: u32,
    /// What it looks for beside it.
    wants: Vec<&'static str>,
    /// Given up while the picture is taken.
    gives_up: bool,
}

impl View {
    fn showing(width: f64, height: f64, canvas: [Option<f64>; 2]) -> Self {
        let measure = Ok(PageMeasure { width, height, canvas, undrawn: 0 });
        let (asked, is_open) = Default::default();
        Self { measure, asked, is_open, lacks: 0, wants: Vec::new(), gives_up: false }
    }

    fn note(&self, what: String) {
        self.asked.lock().unwrap().push(what);
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

struct Opened<'a> {
    of: &'a View,
    page: SealedPage,
}

impl Drop for Opened<'_> {
    fn drop(&mut self) {
        *self.of.is_open.lock().unwrap() = false;
    }
}

impl Opened<'_> {
    fn picture(&self, PageSize { width, height }: PageSize) -> Result<Picture, PageTrouble> {
        if self.of.gives_up {
            self.page.stop.cancel();
        }
        let height = height - self.of.lacks;
        Ok(Picture { width, height, rgba: vec![255; (width * height * 4) as usize].into() })
    }
}

impl UnseenPage for Opened<'_> {
    fn measured(&mut self) -> Result<PageMeasure, PageTrouble> {
        self.of.wants.iter().for_each(|path| drop(self.page.beside.file(path)));
        self.of.measure.clone()
    }

    fn canvas(&mut self, canvas: PageSize) -> Result<Picture, PageTrouble> {
        self.of.note(format!("canvas {} {}", canvas.width, canvas.height));
        self.picture(canvas)
    }

    fn piece(&mut self, from: u32, piece: PageSize) -> Result<Picture, PageTrouble> {
        self.of.note(format!("{from}: {} {}", piece.width, piece.height));
        self.picture(piece)
    }

    fn blocked(&mut self) -> Result<Vec<String>, PageTrouble> {
        Ok(vec!["https:".into()])
    }
}

impl PagePort for View {
    fn version(&self) -> String {
        "621.1".into()
    }

    fn open_unseen<'a>(&'a self, page: SealedPage) -> Result<Box<dyn UnseenPage + 'a>, PageTrouble> {
        let bars = if page.hides_scrollbars { "without bars" } else { "with bars" };
        self.note(format!("open {} {} {bars}", page.window.width, page.window.height));
        assert_eq!((&*page.html, page.within), (HTML, PAGE_RENDER_WITHIN));
        *self.is_open.lock().unwrap() = true;
        Ok(Box::new(Opened { of: self, page }))
    }
}

fn drawn(order: &PageOrder, disk: &Disk, view: &View) -> Result<PageReceipt, NotDrawn> {
    let beside = BesidePage::new(Box::new(Nothing));
    let drawn = PagesUnderWay::default().draw(7, (order, "job"), disk, beside, Some(view));
    assert!(!*view.is_open.lock().unwrap(), "the view is closed, whatever became of the page");
    drawn
}

fn fault(order: &PageOrder, disk: &Disk, view: &View) -> (PageFault, String) {
    let refused = drawn(order, disk, view).unwrap_err();
    (refused.fault, refused.detail)
}

#[test]
fn a_design_becomes_one_picture_as_large_as_its_canvas() {
    let (disk, mut view) = (Disk::new(), View::showing(1440.0, 900.0, [Some(319.5), Some(200.0)]));
    view.wants = vec!["there.png", "gone.png", "there.exe"];
    let receipt = drawn(&order(PageUse::Design), &disk, &view).unwrap();
    assert_eq!(view.asked(), ["open 1440 900 with bars", "canvas 320 200"]);
    let written = disk.written.borrow();
    let [target, first] = ["poster.png", "1.png"].map(|name| &written[name]);
    let picture = decode_icon(target).unwrap();
    assert_eq!((target, picture.width, picture.height), (first, 320, 200));
    // It is in the folder of the job as it is said, for whoever looks at the document later.
    let digest = Sha256Digest::hash_bytes(target);
    let expected = json!({
        "checkId": "chk_1",
        "kind": "design",
        "sourcePath": "/u/repo/poster.html",
        "sourceSha256": Sha256Digest::hash_bytes(HTML),
        "artifactPath": "/u/repo/poster.png",
        "artifactSha256": digest,
        "id": "job",
        "revision": 0,
        "renderer": "webkit",
        "rendererVersion": "621.1",
        "pages": [{
            "number": 1,
            "path": "/u/repo/.document-output/chk_1/0/job/1.png",
            "sha256": digest,
            "width": 320,
            "height": 200,
        }],
        "pageCount": 1,
        "template": null,
        "diagnostics": ["local reference unavailable: gone.png", "external reference blocked: https:"],
    });
    assert_eq!(serde_json::to_value(&receipt).unwrap(), expected);
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&written["receipt.json"]).unwrap(), expected);
}

#[test]
fn a_design_has_the_size_it_is_asked_for_in_and_needs_one() {
    let (disk, view) = (Disk::new(), View::showing(1440.0, 900.0, [None, Some(200.0)]));
    let viewport = Some(PageSize { width: 40, height: 5000 });
    let asked = PageOrder { viewport, ..order(PageUse::Design) };
    assert_eq!(drawn(&asked, &disk, &view).unwrap().pages[0].height, 5000);
    assert_eq!(view.asked(), ["open 40 5000 with bars", "canvas 40 5000"]);

    let refused = drawn(&order(PageUse::Design), &Disk::new(), &view).unwrap_err();
    let detail = "design source has no declared canvas; specify its viewport".into();
    assert_eq!(refused, NotDrawn { fault: PageFault::InvalidInput, detail, artifact: None });

    // More than this computer can hold at once is not tried.
    let (before, viewport) = (view.asked(), Some(PageSize { width: u32::MAX, height: u32::MAX }));
    let endless = PageOrder { viewport, ..order(PageUse::Design) };
    assert_eq!(fault(&endless, &Disk::new(), &view).0, PageFault::Raster);
    assert_eq!(view.asked(), before);
}

#[test]
fn a_page_is_looked_at_in_pieces_of_its_window() {
    let (disk, view) = (Disk::new(), View::showing(1440.0, 2000.0, [None; 2]));
    let receipt = drawn(&order(PageUse::Html), &disk, &view).unwrap();
    assert_eq!(view.asked(), ["open 1440 900 without bars", "0: 1440 900", "900: 1440 900", "1800: 1440 200"]);
    assert_eq!(
        receipt.pages.iter().map(|page| (page.number, page.height)).collect::<Vec<_>>(),
        [(1, 900), (2, 900), (3, 200)]
    );
    assert_eq!(disk.names(), ["1.png", "2.png", "3.png", "receipt.json"]);
    // What was made is the page itself.
    let PageArtifact { source_path, artifact_path, artifact_sha256, .. } = &receipt.artifact;
    assert_eq!((source_path, *artifact_sha256), (artifact_path, Sha256Digest::hash_bytes(HTML)));

    // As wide as it is asked for, whatever the page would like.
    let view = View::showing(900.0, 800.0, [None; 2]);
    let viewport = Some(PageSize { width: 390, height: 844 });
    drawn(&PageOrder { viewport, ..order(PageUse::Html) }, &Disk::new(), &view).unwrap();
    assert_eq!(view.asked(), ["open 390 844 without bars", "0: 390 800"]);
}

#[test]
fn what_is_no_page_of_html_is_not_opened() {
    let view = View::showing(1440.0, 900.0, [None; 2]);
    let of = |html: &[u8]| {
        let disk = Disk::new();
        *disk.source.borrow_mut() = Ok(html.to_vec());
        let source_digest = Sha256Digest::hash_bytes(html);
        fault(&PageOrder { source_digest, ..order(PageUse::Html) }, &disk, &view).0
    };
    assert_eq!([b"%PDF-1.7".as_slice(), b"PK\x03\x04", b"<p>\xff"].map(of), [PageFault::Raster; 3]);
    let missing = Disk::new();
    *missing.source.borrow_mut() = Err("symlink".into());
    assert_eq!(fault(&order(PageUse::Html), &missing, &view), (PageFault::SourceMissing, "symlink".into()));
    let wrong = |change: fn(&mut PageOrder)| {
        let mut asked = order(PageUse::Html);
        change(&mut asked);
        fault(&asked, &Disk::new(), &view).0
    };
    let wrong = [
        wrong(|asked| asked.check = "../chk".into()),
        wrong(|asked| asked.check = "..".into()),
        wrong(|asked| asked.revision = 2),
        wrong(|asked| asked.target = Some("/u/repo/a.png".into())),
        wrong(|asked| asked.is_for = PageUse::Design),
    ];
    assert_eq!(wrong, [PageFault::InvalidInput; 5]);
    assert!(view.asked().is_empty());
}

#[test]
fn a_page_that_changes_is_not_said_to_be_drawn() {
    let view = View::showing(1440.0, 900.0, [None; 2]);
    let earlier = Disk::new();
    *earlier.source.borrow_mut() = Ok(b"<p>another".to_vec());
    let before = (PageFault::SourceChanged, "HTML source changed before capture".into());
    assert_eq!(fault(&order(PageUse::Html), &earlier, &view), before);
    assert!(view.asked().is_empty());

    let meanwhile = || Disk { then: Some(b"<p>another".to_vec()), ..Disk::new() };
    let disk = meanwhile();
    let refused = drawn(&order(PageUse::Html), &disk, &view).unwrap_err();
    assert_eq!((refused.fault, &*refused.detail), (PageFault::SourceChanged, "HTML source changed during capture"));
    assert_eq!(refused.artifact.unwrap().artifact_path, "/u/repo/poster.html");
    assert!(disk.names().is_empty(), "nobody finds a picture of it");

    let view = View::showing(1440.0, 900.0, [Some(320.0), Some(200.0)]);
    let disk = meanwhile();
    let refused = drawn(&order(PageUse::Design), &disk, &view).unwrap_err();
    let detail = "HTML source changed during capture".into();
    assert_eq!(refused, NotDrawn { fault: PageFault::SourceChanged, detail, artifact: None });
    assert!(disk.names().is_empty());
}

#[test]
fn a_design_takes_the_place_of_what_lay_there_from_the_beginning_and_of_nothing_newer() {
    let view = View::showing(1440.0, 900.0, [Some(320.0), Some(200.0)]);
    let [earlier, newer] = ["earlier", "newer"].map(|png| Some(Sha256Digest::hash_bytes(png.as_bytes())));
    let of = |lay: Option<_>, then| {
        let disk = Disk { there: RefCell::new(lay), there_then: then, ..Disk::new() };
        (drawn(&order(PageUse::Design), &disk, &view), disk.names())
    };
    let (first, written) = of(None, None);
    assert_eq!(written, ["1.png", "poster.png", "receipt.json"]);
    assert!(of(earlier, None).0.is_ok(), "it was to be replaced");
    for lay in [None, earlier] {
        let detail = "design PNG target changed during capture".into();
        let refused = NotDrawn { fault: PageFault::SourceChanged, detail, artifact: None };
        assert_eq!(of(lay, newer), (Err(refused), Vec::new()));
    }
    // The picture of another request for the same page, which is this one.
    assert!(of(earlier, Some(first.unwrap().artifact.artifact_sha256)).0.is_ok());
}

#[test]
fn a_design_goes_to_a_png_in_the_project_and_nowhere_else() {
    let may = |target| is_design_target("/u/repo", "/u/repo/poster.html", target);
    assert!(may("/u/repo/poster.png") && may("/u/repo/out/POSTER.PNG"));
    for refused in ["/u/repo", "/u/repository/a.png", "/u/a.png", "/u/repo/a.jpg", "/u/repo/poster.html"] {
        assert!(!may(refused), "{refused}");
    }
    assert!(!is_design_target("/u/repo", "/u/repo/a.png", "/u/repo/a.png"), "the page itself");

    let view = View::showing(1440.0, 900.0, [Some(320.0), Some(200.0)]);
    let protected = Disk { folder: Err("invalid design PNG target".into()), ..Disk::new() };
    let refused = (PageFault::Raster, "invalid design PNG target".into());
    assert_eq!(fault(&order(PageUse::Design), &protected, &view), refused);
    assert!(view.asked().is_empty(), "nothing is opened for a picture that has no place");
    // It is looked at once more as the picture is put there.
    let protected = Disk { target: Err("design PNG target is a protected location".into()), ..Disk::new() };
    let refused = drawn(&order(PageUse::Design), &protected, &view).unwrap_err();
    assert_eq!((refused.fault, refused.artifact), (PageFault::Raster, None));
    assert!(protected.names().is_empty());
}

#[test]
fn what_becomes_of_a_page_that_cannot_be_drawn_is_said() {
    let page = order(PageUse::Html);
    let of = |trouble| {
        let mut view = View::showing(1.0, 1.0, [None; 2]);
        view.measure = Err(trouble);
        fault(&page, &Disk::new(), &view).0
    };
    let troubles = [PageTrouble::Over, PageTrouble::NoView, PageTrouble::Lost("it was closed".into())];
    assert_eq!(troubles.map(of), [PageFault::Timeout, PageFault::Runtime, PageFault::Raster]);
    for [width, height] in [[f64::NAN, 900.0], [1440.0, 0.0], [1440.0, f64::INFINITY], [-1.0, 900.0]] {
        assert_eq!(fault(&page, &Disk::new(), &View::showing(width, height, [None; 2])).0, PageFault::Raster);
    }
    let cut = View { lacks: 1, ..View::showing(1440.0, 900.0, [None; 2]) };
    assert_eq!(fault(&page, &Disk::new(), &cut), (PageFault::Raster, "the picture is not all of the page".into()));

    // Nothing is left where the picture of a design was to be, once nobody waits for it.
    let (disk, canvas) = (Disk::new(), [Some(320.0), Some(200.0)]);
    let given_up = View { gives_up: true, ..View::showing(1440.0, 900.0, canvas) };
    assert_eq!(fault(&order(PageUse::Design), &disk, &given_up).0, PageFault::Timeout);
    assert!(disk.names().is_empty());

    let broken = PageMeasure { width: 1440.0, height: 900.0, canvas: [None; 2], undrawn: 2 };
    let view = View { measure: Ok(broken), ..View::showing(1.0, 1.0, [None; 2]) };
    assert_eq!(
        drawn(&page, &Disk::new(), &view).unwrap().diagnostics,
        ["2 image decode(s) failed", "external reference blocked: https:"]
    );
}

#[test]
fn a_page_nobody_waits_for_ends_and_no_other_does() {
    let (pages, page) = (PagesUnderWay::default(), order(PageUse::Html));
    let view = View::showing(1440.0, 900.0, [None; 2]);
    let draw = |request, port: Option<&dyn PagePort>| {
        let beside = BesidePage::new(Box::new(Nothing));
        pages.draw(request, (&page, "job"), &Disk::new(), beside, port).map_err(|refused| refused.fault)
    };
    (1..=3).for_each(|request| pages.awaits(request));
    // It was taken back before it was its turn, and says so to nobody.
    pages.take_back(1);
    pages.take_back(9);
    assert_eq!(draw(1, Some(&view)).unwrap_err(), PageFault::Timeout);
    assert!(view.asked().is_empty());
    assert!(draw(2, Some(&view)).is_ok());
    assert_eq!(draw(4, None).unwrap_err(), PageFault::Runtime, "a host without web views");
    // The engine is gone: neither what it asked for nor what it asks for later is drawn.
    let before = view.asked();
    pages.end();
    pages.awaits(5);
    assert_eq!([3, 5, 6].map(|request| draw(request, Some(&view)).unwrap_err()), [PageFault::Timeout; 3]);
    assert_eq!(view.asked(), before);
}
