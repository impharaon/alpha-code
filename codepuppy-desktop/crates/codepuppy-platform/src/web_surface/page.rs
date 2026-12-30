//! What crosses between the backend, on any thread, and the system's web views, on the main thread:
//! orders one way, what a page asks for the other way, and every decision that needs no view.

use std::cell::Cell;
use std::fmt;
use std::path::Path;
use std::sync::{Arc, mpsc};

use codepuppy_contracts::entities::WebSurfaceProfile;
use codepuppy_preview::{BesidePage, Drawing, Drawn, PageFormat, PageZoom};

use super::page_render::{PageCut, PageQuestion};
use super::partitioned::app_origin_of;
use super::{
    CaptureFrame, DrawingFailure, SessionCookie, SurfacePlacement, SurfacePolicy, WebSurfaceHandle, url_parts,
};
use crate::crypto::sha256;

/// What a drawn page asks of the application. Called on the thread that draws, so it only notes the
/// request or hands it on.
pub trait PageEvents: Send + Sync {
    /// A page of `handle` is there, in the place of what was shown: it stays when the next one does not come.
    /// It may still be loading.
    fn came(&self, _handle: WebSurfaceHandle) {}
    /// The page of `handle` was loaded.
    fn loaded(&self, _handle: WebSurfaceHandle) {}
    /// A page of `handle` could not be loaded. What it showed before is still there, if anything.
    fn failed(&self, _handle: WebSurfaceHandle) {}
    /// The document of the preview `handle` could not be laid out, and nothing of it is shown. May come
    /// from any thread.
    fn not_laid_out(&self, _handle: WebSurfaceHandle) {}
    /// The page the wallet `handle` shows is called `title` now.
    fn titled(&self, _handle: WebSurfaceHandle, _title: &str) {}
    /// The wallet `handle` was to go to `url`, another website's page: that one is for the user's browser.
    fn leaves(&self, _handle: WebSurfaceHandle, _url: &str) {}
    /// The MCP App of `handle` sent `message`, as JSON.
    fn app_message(&self, _handle: WebSurfaceHandle, _message: &str) {}
}

/// The pixels of a captured document, row by row from its top: red, green, blue and alpha, a byte each.
#[derive(Clone, PartialEq, Eq)]
pub struct CapturedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
}

impl fmt::Debug for CapturedImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CapturedImage({}x{})", self.width, self.height)
    }
}

/// An order of the backend. The orders are carried out one after the other on the main thread, and only
/// who wipes a partition waits for one.
pub(super) enum Order {
    Create {
        handle: WebSurfaceHandle,
        policy: Box<SurfacePolicy>,
        /// The storage of a persistent partition.
        store: Option<StoreId>,
        events: Option<Arc<dyn PageEvents>>,
    },
    Load {
        handle: WebSurfaceHandle,
        page: Page,
    },
    Place {
        handle: WebSurfaceHandle,
        placement: SurfacePlacement,
    },
    /// Shows the document of a preview at another size.
    Zoom {
        handle: WebSurfaceHandle,
        zoom: PageZoom,
    },
    /// Plays the recording of a preview from there.
    PlayFrom {
        handle: WebSurfaceHandle,
        seconds: u32,
    },
    /// Has the page of the application that draws formulas and diagrams draw one.
    Draw {
        handle: WebSurfaceHandle,
        drawing: Drawing,
        done: mpsc::Sender<Result<Drawn, DrawingFailure>>,
    },
    /// Asks the page the assistant wrote something.
    Ask {
        handle: WebSurfaceHandle,
        asked: PageQuestion,
        done: mpsc::Sender<String>,
    },
    /// Takes a picture of a part of that page.
    Take {
        handle: WebSurfaceHandle,
        cut: PageCut,
        done: mpsc::Sender<CapturedImage>,
    },
    /// Answers the page that asked for the file at `address` beside it, and waits as `task`.
    Serve {
        task: u64,
        address: String,
        found: Option<Answer>,
    },
    /// Gives the MCP App a message, a credit for the next one of its own, or both.
    Tell {
        handle: WebSurfaceHandle,
        message: Option<String>,
        credit: bool,
    },
    Destroy {
        handle: WebSurfaceHandle,
    },
    /// Removes what the system's web view keeps on the disk under `store` and says whether it is gone.
    Remove {
        store: StoreId,
        done: mpsc::Sender<bool>,
    },
}

/// The name the system's web view knows the storage of a persistent partition by.
pub(super) type StoreId = [u8; 16];

/// What the storages of all partitions in the folder `partitions` begin with, and no other's: the system
/// keeps those of every data root of this application side by side.
pub(super) fn store_family(partitions: &Path) -> [u8; 6] {
    let digest = sha256(&[b"codepuppy web storages\n", partitions.as_os_str().as_encoded_bytes()].concat());
    std::array::from_fn(|at| digest.as_bytes()[at])
}

/// The storage of the partition `name` in the folder `partitions`: a UUID of its own (RFC 9562, version 8),
/// the same in every run.
pub(super) fn store_id(partitions: &Path, name: &str) -> StoreId {
    let digest = sha256(format!("codepuppy web storage\n{name}").as_bytes());
    let mut id = std::array::from_fn(|at| digest.as_bytes()[at]);
    id[..6].copy_from_slice(&store_family(partitions));
    id[6] = id[6] & 0x0f | 0x80;
    id[8] = id[8] & 0x3f | 0x80;
    id
}

/// What a web view loads, and all that its registered scheme answers meanwhile.
pub(super) struct Page {
    pub(super) url: String,
    pub(super) answers: Vec<Answer>,
    /// The format of a document that is laid out or played. Its view is seen once that is done.
    pub(super) format: Option<PageFormat>,
    /// What a wallet is signed in with before it is loaded.
    pub(super) cookie: Option<SessionCookie>,
    /// Where the pixels go once the page is loaded. Dropped without them, there are none.
    pub(super) capture: Cell<Option<(CaptureFrame, mpsc::Sender<CapturedImage>)>>,
    /// Who waits until it is loaded. Dropped without a word, it could not be.
    pub(super) loaded: Cell<Option<mpsc::Sender<()>>>,
    /// The files beside a page the assistant wrote, which are read when it asks for them.
    pub(super) beside: Option<Arc<BesidePage>>,
}

/// One document of a registered scheme.
#[derive(Clone)]
pub(super) struct Answer {
    pub(super) url: String,
    pub(super) headers: Vec<(&'static str, String)>,
    pub(super) body: Arc<[u8]>,
}

impl Page {
    /// The document at `url`. A page has its own documents and no other file beside them. What a page of the
    /// application is asked to show is in the query of its own address.
    pub(super) fn answer(&self, url: &str) -> Option<Answer> {
        let asked = without_fragment(url).trim_end_matches('/');
        let asked =
            if self.format.is_some() && url == self.url { asked.split('?').next().unwrap_or(asked) } else { asked };
        self.answers.iter().find(|answer| answer.url.trim_end_matches('/') == asked).cloned()
    }
}

fn without_fragment(url: &str) -> &str {
    url.split('#').next().unwrap_or(url)
}

/// Where a navigation would show its page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// In the view itself.
    Page,
    /// In a frame of the page.
    Frame,
    NewWindow,
}

/// What becomes of a navigation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    Allow,
    Refuse,
    /// A window of its own is not opened: the view itself goes there.
    LoadHere,
    /// Another website's page is shown in the user's browser and not here.
    Leave,
}

/// Decides a navigation of a page of `policy` that was loaded from `loaded`.
///
/// A wallet moves within its origin, whatever frames it has, and other websites open in the browser. A
/// preview, a capture and the shell of an MCP App are the one document they were opened with, and the
/// application in that shell stays at its own origin.
pub(super) fn judge(policy: &SurfacePolicy, loaded: &str, url: &str, place: Place) -> Verdict {
    let origin = url_parts(url).map(|parts| format!("{}://{}", parts.scheme, parts.authority));
    let allowed = match (policy.profile, place) {
        (WebSurfaceProfile::WalletSession, Place::Frame) => true,
        (WebSurfaceProfile::WalletSession, _) => {
            let is_web = ["http://", "https://"].iter().any(|scheme| url.starts_with(scheme));
            match (policy.admits_navigation(url), place) {
                (true, Place::NewWindow) => return Verdict::LoadHere,
                (false, _) if is_web => return Verdict::Leave,
                (admitted, _) => admitted,
            }
        }
        (WebSurfaceProfile::McpAppSandbox, Place::Frame) => origin.is_some() && origin == app_origin_of(policy),
        (_, Place::Page) => without_fragment(url) == loaded,
        _ => false,
    };
    if allowed { Verdict::Allow } else { Verdict::Refuse }
}

/// A key that was pressed while a page had the keyboard.
#[derive(Clone, Copy, Debug)]
pub(super) struct PagePress<'a> {
    /// What it types without its modifiers.
    pub(super) typed: &'a str,
    /// ⌘ or ⌃ is held with it.
    pub(super) with_command: bool,
    /// ⌥ is held with it.
    pub(super) with_option: bool,
    /// It is held on and comes again.
    pub(super) is_repeated: bool,
    /// An entry of the menu has it. The menu gets every key that a page has no use for.
    pub(super) is_in_menu: bool,
}

/// Who gets a key besides the page that has the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HandedOn {
    /// The window, at once.
    ToTheWindow,
    /// The menu and then the window, when the page has no use for it.
    WhenUnused,
    ToNobody,
}

/// Decides who gets `press` too. A key with a modifier may be a shortcut, and only the window knows which are. What
/// edits text is for the page or for the menu, and what the menu has would run twice. A key that is held on runs its
/// command once. ⌘↩ sends off what was written in the page, and in the window it would send the draft of the chat.
pub(super) fn handed_on(press: PagePress<'_>) -> HandedOn {
    const EDITS: [&str; 6] = ["c", "v", "x", "a", "z", "y"];
    const RETURNS: [&str; 2] = ["\r", "\u{3}"];
    let is_one_of = |keys: &[&str]| press.with_command && keys.iter().any(|key| press.typed.eq_ignore_ascii_case(key));
    if !(press.with_command || press.with_option) || press.is_in_menu || is_one_of(&EDITS) {
        HandedOn::WhenUnused
    } else if press.is_repeated || is_one_of(&RETURNS) {
        HandedOn::ToNobody
    } else {
        HandedOn::ToTheWindow
    }
}

/// The script of the trusted shell. It runs in a world of its own, which no page can reach, and its only
/// ability is to hand on messages: what the framed application at `origin` posts goes to the host one at
/// a time, the next one only after the host gave a credit for it, and what the host says goes to that
/// origin and to no other.
pub(super) fn bridge_script(origin: &str) -> String {
    format!(
        r#"(() => {{
  const origin = "{origin}", queue = [];
  let credit = true;
  const frame = () => document.querySelector("iframe")?.contentWindow;
  const pump = () => {{
    if (!credit || !queue.length) return;
    credit = false;
    webkit.messageHandlers.{BRIDGE}.postMessage(queue.shift());
  }};
  globalThis.fromHost = (message, given) => {{
    if (message) frame()?.postMessage(JSON.parse(message), origin);
    if (given) {{ credit = true; pump(); }}
  }};
  addEventListener("message", (event) => {{
    const source = frame();
    if (!source || event.source !== source || event.origin !== origin) return;
    const message = JSON.stringify(event.data);
    if (message !== undefined) {{ queue.push(message); pump(); }}
  }});
}})();"#
    )
}

/// The name of the world of [`bridge_script`] and of its only message handler.
pub(super) const BRIDGE: &str = "codepuppy";

#[cfg(test)]
mod tests;
