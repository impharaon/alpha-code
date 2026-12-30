//! A view that is played here: what counts is what it is asked, and how long somebody waits for it.

use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

use codepuppy_contracts::entities::AccountEpoch;
use codepuppy_preview::PageNeighbours;

use super::super::{
    HTML_PREVIEW_CSP, NetworkAccess, PartitionSpec, SurfacePlacement, SurfacePolicy, WalletOwner, policy_for,
};
use super::*;

const WINDOW: PageSize = PageSize { width: 1440, height: 900 };
const SOON: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Stage {
    said: Mutex<Vec<String>>,
    /// A page that never comes keeps who waits for it here.
    waits: Mutex<Vec<Sender<()>>>,
    is_slow: bool,
    /// How far down the page is after it was scrolled as far as it goes.
    shown: f64,
}

impl Stage {
    fn note(&self, what: String) {
        self.said.lock().unwrap().push(what);
    }

    fn said(&self) -> Vec<String> {
        std::mem::take(&mut *self.said.lock().unwrap())
    }
}

impl NativeWebViewBackend for Stage {
    fn create(&self, _: WebSurfaceHandle, policy: &SurfacePolicy) -> Result<(), BackendFailure> {
        let capture = policy.capture.unwrap();
        self.note(format!("create {} by {}", capture.css_width, capture.css_height));
        Ok(())
    }

    fn load(&self, _: WebSurfaceHandle, _: &str) -> Result<(), BackendFailure> {
        Err(BackendFailure)
    }

    fn place(&self, _: WebSurfaceHandle, _: SurfacePlacement) -> Result<(), BackendFailure> {
        Err(BackendFailure)
    }

    fn destroy(&self, _: WebSurfaceHandle) -> Result<(), BackendFailure> {
        self.waits.lock().unwrap().clear();
        self.note("destroy".into());
        Ok(())
    }

    fn wipe_partition(&self, _: &PartitionSpec) -> Result<(), BackendFailure> {
        Ok(())
    }

    fn open_page(&self, _: WebSurfaceHandle, page: &SealedPage) -> Result<Receiver<()>, BackendFailure> {
        let (loaded, is_there) = mpsc::channel();
        if self.is_slow {
            self.waits.lock().unwrap().push(loaded);
        } else if *page.html != *b"broken" {
            loaded.send(()).unwrap();
        }
        Ok(is_there)
    }

    fn ask_page(&self, _: WebSurfaceHandle, asked: PageQuestion) -> Result<Receiver<String>, BackendFailure> {
        let (name, said) = match asked.script {
            MEASURE => ("measure", r#"{"width":1440,"height":2000,"canvas":[320.5,null],"undrawn":1}"#.to_owned()),
            SIZED => ("sized", String::from("true")),
            SCROLLED => ("scrolled", self.shown.to_string()),
            BLOCKED => ("blocked", String::from(r#"["https:"]"#)),
            _ => panic!(),
        };
        self.note(format!("{name} {} {:?}", asked.given, asked.window.map(|window| window.height)));
        let (done, answer) = mpsc::channel();
        done.send(said).unwrap();
        Ok(answer)
    }

    fn take_page(&self, _: WebSurfaceHandle, cut: PageCut) -> Result<Receiver<CapturedImage>, BackendFailure> {
        let PageSize { width, height } = cut.size;
        self.note(format!("take {width} by {height} from {}", cut.from));
        let (done, taken) = mpsc::channel();
        done.send(CapturedImage { width, height, rgba: Arc::from([]) }).unwrap();
        Ok(taken)
    }
}

struct Beside;

impl PageNeighbours for Beside {
    fn file(&self, path: &str) -> Option<Vec<u8>> {
        (path == "图/a b.png").then(|| b"x".to_vec())
    }
}

fn carrier(stage: Stage) -> ManagedWebSurfaceCarrier<Stage> {
    ManagedWebSurfaceCarrier::new(stage, None, AccountEpoch::new(1))
}

fn page(html: &[u8], within: Duration, stop: &CancellationToken) -> SealedPage {
    let beside = Arc::new(BesidePage::new(Box::new(Beside)));
    let (html, stop) = (html.into(), stop.clone());
    SealedPage { window: WINDOW, html, beside, hides_scrollbars: true, within, stop }
}

#[test]
fn a_page_is_measured_drawn_and_closed() {
    let carrier = carrier(Stage { shown: 1100.0, ..Stage::default() });
    let mut opened = carrier.open_unseen(page(b"<p>", SOON, &CancellationToken::new())).unwrap();
    let measure = PageMeasure { width: 1440.0, height: 2000.0, canvas: [Some(320.5), None], undrawn: 1 };
    assert_eq!(opened.measured(), Ok(measure));
    let size = |picture: Picture| (picture.width, picture.height);
    let canvas = PageSize { width: 321, height: 200 };
    assert_eq!(opened.canvas(canvas).map(size), Ok((321, 200)));
    // The last piece is not at the top of the window: the page goes no further down than its end.
    let piece = PageSize { width: 1440, height: 200 };
    assert_eq!(opened.piece(1800, piece).map(size), Ok((1440, 200)));
    assert_eq!(opened.blocked(), Ok(vec!["https:".into()]));
    drop(opened);
    let sized = format!("sized {} Some(200)", json!({ "width": 321, "height": 200 }));
    assert_eq!(
        carrier.backend().said(),
        [
            "create 1440 by 900",
            r#"measure {"bars":false} None"#,
            &*sized,
            "take 321 by 200 from 0",
            "scrolled 1800 None",
            "take 1440 by 200 from 700",
            "blocked  None",
            "destroy",
        ]
    );
}

#[test]
fn a_page_that_never_comes_ends_with_its_time_and_holds_up_no_other() {
    let carrier = carrier(Stage { is_slow: true, ..Stage::default() });
    let mut late = carrier.open_unseen(page(b"<p>", Duration::ZERO, &CancellationToken::new())).unwrap();
    assert_eq!(late.measured(), Err(PageTrouble::Over));
    let stop = CancellationToken::new();
    thread::scope(|scope| {
        // The second one is there beside it, and ends as soon as nobody waits for it.
        let waiting = scope.spawn(|| carrier.open_unseen(page(b"<p>", SOON, &stop)).unwrap().measured());
        stop.cancel();
        assert_eq!(waiting.join().unwrap(), Err(PageTrouble::Over));
    });
    let said = carrier.backend().said();
    assert_eq!(said.iter().filter(|said| said.starts_with("create")).count(), 2);
    // The account it was opened for is gone, and the page with it.
    let mut left = carrier.open_unseen(page(b"<p>", SOON, &CancellationToken::new())).unwrap();
    carrier.begin_account_epoch(AccountEpoch::new(2), WalletOwner::Nobody);
    assert!(matches!(left.measured(), Err(PageTrouble::Lost(_))));

    let broken = self::carrier(Stage::default());
    let mut broken = broken.open_unseen(page(b"broken", SOON, &CancellationToken::new())).unwrap();
    assert!(matches!(broken.measured(), Err(PageTrouble::Lost(_))));
}

#[test]
fn a_page_that_is_drawn_runs_its_scripts_and_reaches_nothing_else() {
    let large = PageSize { width: 9_933, height: 6_000 };
    let policy = policy_for(&SurfaceSpec::PageRender(large), AccountEpoch::new(1), WebSurfaceHandle(3), None).unwrap();
    assert!(policy.renders_page() && !policy.lays_out() && !policy.on_screen && !policy.credentials);
    assert_eq!((policy.network, policy.partition.persistent), (NetworkAccess::None, false));
    assert_eq!(policy.capture.map(|capture| capture.css_width), Some(9_933), "as large as it was asked for");
    // It says what the preview of a page does, but for its scripts and the files beside it.
    let of = |csp: &str| -> Vec<String> { csp.split(';').map(|part| part.trim().to_owned()).collect() };
    let (page, preview) = (of(PAGE_RENDER_CSP), of(HTML_PREVIEW_CSP));
    let own = "codepuppy-artifact-preview:";
    let wider = [
        format!("script-src 'unsafe-inline' {own}"),
        format!("style-src 'unsafe-inline' {own}"),
        format!("img-src data: blob: {own}"),
        format!("connect-src {own}"),
    ];
    let new: Vec<_> = page.iter().filter(|part| !preview.contains(part)).collect();
    assert_eq!(new, wider.iter().collect::<Vec<_>>());
    let names =
        |parts: &[String]| parts.iter().map(|part| part.split(' ').next().unwrap().to_owned()).collect::<Vec<_>>();
    let missing: Vec<_> = names(&preview).into_iter().filter(|name| !names(&page).contains(name)).collect();
    // A page in a sandbox has no origin, and could read no font and no data beside it.
    assert_eq!(missing, ["sandbox"]);
}

#[test]
fn a_file_beside_a_page_is_named_as_an_address_names_it() {
    let beside = BesidePage::new(Box::new(Beside));
    let address = |rest: &str| format!("{HTML_PREVIEW_SCHEME}://{rest}");
    let there = address("page/%E5%9B%BE/a%20b.png?v=1#top");
    let found = beside_page(&beside, &there).unwrap();
    assert_eq!((&*found.body, &found.url), (b"x".as_slice(), &there));
    assert!(found.headers.contains(&("content-type", "image/png".into())));
    assert!(found.headers.contains(&("content-security-policy", PAGE_RENDER_CSP.into())));
    for none in [address("document/%E5%9B%BE/a%20b.png"), address("page/%E5%9B"), "https://page/a.png".into()] {
        assert!(beside_page(&beside, &none).is_none(), "{none}");
    }
}
