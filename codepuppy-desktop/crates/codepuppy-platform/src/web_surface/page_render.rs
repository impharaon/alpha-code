//! A page the assistant wrote, in a view nobody sees: what is said to the page, and how long is waited for what it
//! says. The page is code of anybody. It has its own scripts and the files beside it, and no way to the network; what
//! the application asks of it runs in a world those scripts cannot reach.

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use codepuppy_preview::{
    BesidePage, CancellationToken, PageMeasure, PagePort, PageSize, PageTrouble, Picture, RENDERED_PAGE, SealedPage,
    UnseenPage,
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;

use super::page::{Answer, CapturedImage};
use super::{
    BackendFailure, HTML_PREVIEW_SCHEME, ManagedWebSurfaceCarrier, NativeWebViewBackend, PAGE_RENDER_CSP, SurfaceSpec,
    WebSurfaceCarrier, WebSurfaceHandle,
};
use crate::network::percent_decode;

/// Where the page and the files beside it are, below its scheme.
const PAGE_HOST: &str = "page";
/// How soon it is noticed that nobody waits for a page any more.
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// A page in no window has no frames: what waits for one would wait for ever. It gets one as often as a screen would
/// give it. Runs in the page, before its own scripts.
pub(super) const FRAMES: &str =
    "globalThis.requestAnimationFrame = (then) => setTimeout(() => then(performance.now()), 16);
globalThis.cancelAnimationFrame = (frame) => clearTimeout(frame);";

/// Notes what the page asks for and does not get, by its scheme. Runs in the world of the application, before the
/// scripts of the page.
pub(super) const WATCH: &str = r#"globalThis.blocked = [];
document.addEventListener("securitypolicyviolation", ({ blockedURI: uri }) => {
  // What has no host is said without a colon, and so is what is no address, such as `inline`.
  const scheme = uri.includes(":") ? uri.slice(0, uri.indexOf(":")) : ["ws", "wss", "http", "https"].find((name) => name === uri);
  if (scheme && `${scheme}:` !== location.protocol) globalThis.blocked.push(`${scheme}:`);
}, true);"#;

/// Waits for the fonts and pictures of the page and measures it.
const MEASURE: &str = r#"const { bars } = JSON.parse(given);
const frame = () => new Promise((go) => setTimeout(go, 16));
if (!bars) {
  const style = document.createElement("style");
  style.textContent = "html{scrollbar-width:none}::-webkit-scrollbar{display:none}";
  document.documentElement.append(style);
}
// A font is only loaded once something is laid out in it, and in no window nothing is before it is asked for. A picture
// further down would wait until somebody scrolls to it.
const laid = () => document.documentElement.getBoundingClientRect().height;
laid();
const pictures = await Promise.allSettled(Array.from(document.images, (image) => {
  image.loading = "eager";
  return image.decode();
}));
laid();
await document.fonts.ready;
await frame();
await frame();
const canvas = document.querySelector("canvas");
const bounds = (canvas ?? document.body).getBoundingClientRect();
return JSON.stringify({
  width: Math.max(document.documentElement.scrollWidth, document.body.scrollWidth),
  height: Math.max(document.documentElement.scrollHeight, document.body.scrollHeight),
  canvas: [canvas?.width || bounds.width || null, canvas?.height || bounds.height || null],
  undrawn: pictures.filter(({ status }) => status === "rejected").length,
});"#;

/// Waits until the page knows how large its window is now, and says whether it does.
const SIZED: &str = "const { width, height } = JSON.parse(given);
const frame = () => new Promise((go) => setTimeout(go, 16));
const is_so = () => innerWidth === width && innerHeight === height;
for (const end = Date.now() + 5000; !is_so() && Date.now() < end; ) await frame();
await frame();
await frame();
return JSON.stringify(is_so());";

/// Shows the page from there on, and says how far down it is then: the end of a page is not at the top of its window.
const SCROLLED: &str = r#"const frame = () => new Promise((go) => setTimeout(go, 16));
scrollTo({ left: 0, top: JSON.parse(given), behavior: "instant" });
await frame();
await frame();
return JSON.stringify(scrollY);"#;

const BLOCKED: &str = "return JSON.stringify(globalThis.blocked);";

/// What the page is asked at once: `script` is the body of a function that is called with `given`, and returns JSON.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageQuestion {
    /// Its window is made that large first.
    pub window: Option<PageSize>,
    pub script: &'static str,
    pub given: String,
}

/// The part of the window a picture is taken of. It is as wide as `size` from the left edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageCut {
    pub from: f64,
    pub size: PageSize,
}

/// The address of the page.
pub(super) fn rendered_page_url() -> String {
    format!("{HTML_PREVIEW_SCHEME}://{PAGE_HOST}/{RENDERED_PAGE}")
}

/// What the scheme answers with `body`, a file of the page or the page itself. Each has the policy of the page.
pub(super) fn file_of_page(url: String, media_type: &str, body: Vec<u8>) -> Answer {
    let headers = vec![
        ("content-type", media_type.to_owned()),
        ("content-security-policy", PAGE_RENDER_CSP.to_owned()),
        ("referrer-policy", String::from("no-referrer")),
    ];
    Answer { url, headers, body: body.into() }
}

/// What the page gets for `address`, if that is a file beside it. Reads the disk.
pub(super) fn beside_page(beside: &BesidePage, address: &str) -> Option<Answer> {
    let path = address.strip_prefix(HTML_PREVIEW_SCHEME)?.strip_prefix("://")?.strip_prefix(PAGE_HOST)?;
    let path = percent_decode(path.strip_prefix('/')?.split(['?', '#']).next()?)?;
    let (media_type, bytes) = beside.file(&path)?;
    Some(file_of_page(address.to_owned(), media_type, bytes))
}

/// The page in the view `handle`, which closes with this.
struct RenderedPage<'a, B: NativeWebViewBackend> {
    carrier: &'a ManagedWebSurfaceCarrier<B>,
    handle: WebSurfaceHandle,
    /// Says that it was loaded.
    loaded: Receiver<()>,
    hides_scrollbars: bool,
    until: Instant,
    stop: CancellationToken,
}

impl<B: NativeWebViewBackend> Drop for RenderedPage<'_, B> {
    fn drop(&mut self) {
        self.carrier.close(self.handle).ok();
    }
}

fn lost(BackendFailure: BackendFailure) -> PageTrouble {
    PageTrouble::Lost(String::from("the page was closed"))
}

impl<B: NativeWebViewBackend> RenderedPage<'_, B> {
    /// What `said` brings, unless the time of the page is over before or nobody waits for it any more. A view that
    /// closed, or whose page ended, brings nothing.
    fn wait<T>(&self, said: &Receiver<T>) -> Result<T, PageTrouble> {
        loop {
            let left = self.until.saturating_duration_since(Instant::now());
            if left.is_zero() || self.stop.is_cancelled() {
                return Err(PageTrouble::Over);
            }
            match said.recv_timeout(left.min(LOOK_EVERY)) {
                Ok(said) => return Ok(said),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err(lost(BackendFailure)),
            }
        }
    }

    fn ask<T: DeserializeOwned>(&self, asked: PageQuestion) -> Result<T, PageTrouble> {
        let said = self.wait(&self.carrier.backend.ask_page(self.handle, asked).map_err(lost)?)?;
        serde_json::from_str(&said).map_err(|_| PageTrouble::Lost(String::from("the page does not answer")))
    }

    fn take(&self, cut: PageCut) -> Result<Picture, PageTrouble> {
        let taken = self.carrier.backend.take_page(self.handle, cut).map_err(lost)?;
        let CapturedImage { width, height, rgba } = self.wait(&taken)?;
        Ok(Picture { width, height, rgba })
    }
}

impl<B: NativeWebViewBackend> UnseenPage for RenderedPage<'_, B> {
    fn measured(&mut self) -> Result<PageMeasure, PageTrouble> {
        #[derive(Deserialize)]
        struct Said {
            width: f64,
            height: f64,
            canvas: [Option<f64>; 2],
            undrawn: u32,
        }
        self.wait(&self.loaded)?;
        let given = json!({ "bars": !self.hides_scrollbars }).to_string();
        let Said { width, height, canvas, undrawn } =
            self.ask(PageQuestion { window: None, script: MEASURE, given })?;
        Ok(PageMeasure { width, height, canvas, undrawn })
    }

    fn canvas(&mut self, canvas: PageSize) -> Result<Picture, PageTrouble> {
        let given = json!({ "width": canvas.width, "height": canvas.height }).to_string();
        if !self.ask(PageQuestion { window: Some(canvas), script: SIZED, given })? {
            return Err(PageTrouble::Lost(String::from("the page does not take the size of its canvas")));
        }
        self.take(PageCut { from: 0.0, size: canvas })
    }

    fn piece(&mut self, from: u32, piece: PageSize) -> Result<Picture, PageTrouble> {
        let shown: f64 = self.ask(PageQuestion { window: None, script: SCROLLED, given: from.to_string() })?;
        self.take(PageCut { from: f64::from(from) - shown, size: piece })
    }

    fn blocked(&mut self) -> Result<Vec<String>, PageTrouble> {
        self.ask(PageQuestion { window: None, script: BLOCKED, given: String::new() })
    }
}

impl<B: NativeWebViewBackend> PagePort for ManagedWebSurfaceCarrier<B> {
    fn version(&self) -> String {
        self.backend.version()
    }

    /// For the account that is there now: the page closes with it.
    fn open_unseen<'a>(&'a self, page: SealedPage) -> Result<Box<dyn UnseenPage + 'a>, PageTrouble> {
        let until = Instant::now() + page.within;
        let epoch = self.lock().epoch;
        let handle = self.open_surface(&SurfaceSpec::PageRender(page.window), epoch);
        let handle = handle.map_err(|_| PageTrouble::NoView)?;
        let Ok(loaded) = self.backend.open_page(handle, &page) else {
            self.close(handle).ok();
            return Err(PageTrouble::NoView);
        };
        let SealedPage { hides_scrollbars, stop, .. } = page;
        Ok(Box::new(RenderedPage { carrier: self, handle, loaded, hides_scrollbars, until, stop }))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
