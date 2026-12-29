//! The production backend of the web surface carrier: real storage partitions below the data root,
//! the surface policy enforced a second time, the documents of the two registered schemes, and the
//! orders that have the system's web view (`WKWebView`) draw them.
//!
//! What it does itself, on every target:
//! - a wallet session owns the directory of its partition below `Partitions/`, readable by its owner
//!   only, and a wipe removes that directory from the disk; every other profile leaves nothing there;
//! - the cookie a wallet is signed in with is kept in that directory, sealed with a key that only this
//!   process has: other processes of the same user, those the engine starts included, can read files
//!   below the data root, and learn nothing from this one;
//! - a load is answered from the bytes registered for it, with the response headers its policy
//!   demands, and is refused outside the policy's scope whatever the caller checked before;
//! - each on-screen surface has a [`NativeSlotToken`] and its placement, and an offscreen capture has
//!   the exact frame it is captured in.
//!
//! The web views live on the main thread and this answers on any, so what it knows here is what they
//! are told: every change of a surface is an order for [`native`], in the order the changes were made,
//! and nobody waits for it. Two callers wait, and never from a frame: who wipes a partition, because
//! the web view's own storage of it goes too, and who asks for the pixels of a capture. Without a web
//! view for the system, or in a process that runs no application, the surfaces are only known here.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, mpsc};
use std::time::{Duration, Instant};
use std::{fmt, fs, io};

use codepuppy_account::{CredentialSealer, SealError};
use codepuppy_contracts::entities::WebSurfaceProfile;
use codepuppy_contracts::primitives::{Redacted, Sha256Digest, UtcTimestamp};
use codepuppy_preview::{Drawing, Drawn, OfficeFormat, PageFormat, PageZoom, SealedPage};

use super::drawing::{DRAWING_PAGE, drawing_page};
use super::page::{Answer, Order, Page, StoreId, store_family, store_id};
use super::page_render::{PageCut, PageQuestion, file_of_page, rendered_page_url};
use super::{
    BackendFailure, CapturedImage, DRAWING_PAGE_CSP, DrawingFailure, HTML_PREVIEW_CSP, MCP_APP_SCHEME, MEDIA_PAGE_CSP,
    NativeWebViewBackend, NavigationScope, NetworkAccess, OFFICE_LAYOUT_CSP, OffscreenCaptureSpec, PageEvents,
    PartitionSpec, SessionCookie, SurfacePlacement, SurfacePolicy, SurfaceSpec, ViewContainer, WebOrigin,
    WebSurfaceHandle, drawing_page_url, native, previewed_document,
};
use crate::credentials::{InMemoryMasterKeyStore, KeyStoreLabel, MasterKeyStore, PlatformCredentialSealer};
use crate::crypto::{OsSecretSource, sha256};
use crate::hardening::{restrict_directory_to_owner, restrict_file_to_owner, sync_directory};

/// Longest partition directory name.
const MAX_PARTITION_NAME: usize = 128;
/// The file of a wallet partition with its sealed session cookie.
const SESSION_FILE: &str = "session";
/// How long the page that draws may take to be there.
const LOADED_WITHIN: Duration = Duration::from_secs(20);

/// The verified documents a preview may show, by the digest of their bytes.
pub trait PreviewDocumentSource: Send + Sync {
    /// The bytes held under `digest` now, or `None` when no preview shows them any more.
    fn document(&self, digest: &Sha256Digest) -> Option<Arc<[u8]>>;
}

/// What the preview panes show now: a document that was refused, replaced or closed is not served.
impl PreviewDocumentSource for codepuppy_preview::PreviewDocuments {
    fn document(&self, digest: &Sha256Digest) -> Option<Arc<[u8]>> {
        Self::document(self, digest)
    }
}

/// The page of the application that lays out Office documents: its files, as their scheme answers for them.
type OfficePage = Vec<Answer>;

/// The files of [`OfficePage`] and their types (`packages/ext/office-page/wire.ts`). Nothing
/// else there is ever served.
const OFFICE_FILES: [(&str, &str); 4] = [
    ("host.html", "text/html; charset=utf-8"),
    ("app.js", "text/javascript; charset=utf-8"),
    ("pptx.worker.js", "text/javascript; charset=utf-8"),
    ("sheet.worker.js", "text/javascript; charset=utf-8"),
];

/// Reads the page from `folder`; `None` when a file of it is missing.
fn read_office_page(folder: &Path) -> Option<OfficePage> {
    let of = |(name, media_type): (&str, &str)| {
        let body = Arc::from(fs::read(folder.join(name)).ok()?);
        Some(own_file_of_page(super::OFFICE_PAGE, name, media_type, OFFICE_LAYOUT_CSP, body))
    };
    OFFICE_FILES.into_iter().map(of).collect()
}

/// The page that plays recordings and shows pictures that move, whose files are in the program.
fn media_page() -> Vec<Answer> {
    let files = [
        ("page.html", "text/html; charset=utf-8", include_str!("media_page/page.html")),
        ("page.css", "text/css; charset=utf-8", include_str!("media_page/page.css")),
        ("page.js", "text/javascript; charset=utf-8", include_str!("media_page/page.js")),
    ];
    let of = |(name, media_type, text): (&str, &str, &str)| {
        own_file_of_page(super::MEDIA_PAGE, name, media_type, MEDIA_PAGE_CSP, Arc::from(text.as_bytes()))
    };
    files.into_iter().map(of).collect()
}

/// The file `name` of the page of the application that is served below `page`.
pub(super) fn own_file_of_page(page: &str, name: &str, media_type: &str, csp: &str, body: Arc<[u8]>) -> Answer {
    let mut headers = html_headers(Some(&csp.to_owned()));
    headers.retain(|(name, _)| *name != "content-type");
    headers.push(("content-type", media_type.to_owned()));
    Answer { url: page_file_url(page, name), headers, body }
}

/// Where the page of the application that is served below `page` finds its file `name`.
pub(super) fn page_file_url(page: &str, name: &str) -> String {
    format!("{}://{}/{page}/{name}", super::HTML_PREVIEW_SCHEME, super::DOCUMENT_HOST)
}

/// The native container of one on-screen surface. The shell reserves the container and the operating
/// system's web view goes into it; a token is never given out twice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NativeSlotToken(u64);

/// The top-level document of a surface, as its scheme answers for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedDocument {
    pub url: String,
    /// The bytes; `None` for a wallet page, which only its web view may ask the pinned origin for.
    pub body: Option<Arc<[u8]>>,
    /// Response headers of the document.
    pub headers: Vec<(&'static str, String)>,
    /// The framed MCP App document, and its response headers; nothing for every other profile.
    pub frame: Option<Arc<[u8]>>,
    pub frame_headers: Vec<(&'static str, String)>,
}

/// The frame an offscreen capture of one document is taken in: the same document and bounds always
/// give the same frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureFrame {
    pub document: Sha256Digest,
    pub css_width: u32,
    pub css_height: u32,
    pub pixel_width: u32,
    pub pixel_height: u32,
    /// How long the capture may take.
    pub timeout_ms: u32,
}

impl CaptureFrame {
    fn of(document: Sha256Digest, spec: &OffscreenCaptureSpec) -> Self {
        let scaled = |edge: u32| (edge * u32::from(spec.device_scale_factor_percent)).div_ceil(100);
        Self {
            document,
            css_width: spec.css_width,
            css_height: spec.css_height,
            pixel_width: scaled(spec.css_width),
            pixel_height: scaled(spec.css_height),
            timeout_ms: spec.timeout_ms,
        }
    }
}

/// One open surface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebSurfaceState {
    pub policy: SurfacePolicy,
    /// Where the native view goes; `None` for a surface that is never on screen.
    pub slot: Option<NativeSlotToken>,
    pub placement: SurfacePlacement,
    /// The directory of a persistent partition; `None` for one in memory.
    pub storage: Option<PathBuf>,
    pub document: Option<LoadedDocument>,
    pub capture: Option<CaptureFrame>,
}

#[derive(Default)]
struct Open {
    slots: u64,
    surfaces: BTreeMap<WebSurfaceHandle, WebSurfaceState>,
    /// The partitions being removed from the disk now: no surface may open one.
    wiping: BTreeSet<String>,
    /// Where the pixels of the last document of a capture arrive, and until when. They are taken once.
    captures: BTreeMap<WebSurfaceHandle, (Instant, mpsc::Receiver<CapturedImage>)>,
}

/// Hears of every use of the disk, on the thread that is about to make it.
type DiskWatch = Arc<dyn Fn() + Send + Sync>;

/// Web surfaces over the `Partitions/` directory of one channel data root.
pub struct PlatformWebSurfaceBackend {
    partitions: PathBuf,
    disk: Mutex<Option<DiskWatch>>,
    documents: Mutex<Option<Arc<dyn PreviewDocumentSource>>>,
    events: Mutex<Option<Arc<dyn PageEvents>>>,
    /// The folder of the page that lays out Office documents, and that page once it was read.
    office_page: OnceLock<(PathBuf, Arc<OnceLock<Option<OfficePage>>>)>,
    /// The folder of the libraries the page that draws formulas and diagrams needs.
    drawing_libraries: OnceLock<PathBuf>,
    /// Process-only keys, one per wallet partition and page handle, written nowhere. What an
    /// earlier run, another account or another page sealed cannot be opened here.
    keys: Arc<InMemoryMasterKeyStore>,
    open: Mutex<Open>,
}

impl fmt::Debug for PlatformWebSurfaceBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlatformWebSurfaceBackend")
            .field("partitions", &self.partitions)
            .field("surfaces", &self.open().surfaces.len())
            .finish_non_exhaustive()
    }
}

impl PlatformWebSurfaceBackend {
    /// A backend that keeps persistent partitions below `partitions`. Nothing is created or read
    /// before a surface is opened.
    pub fn new(partitions: PathBuf) -> Self {
        Self {
            partitions,
            disk: Mutex::default(),
            documents: Mutex::default(),
            events: Mutex::default(),
            office_page: OnceLock::new(),
            drawing_libraries: OnceLock::new(),
            keys: Arc::new(InMemoryMasterKeyStore::new()),
            open: Mutex::default(),
        }
    }

    fn key_label_for(handle: WebSurfaceHandle, partition: &str) -> Result<KeyStoreLabel, SealError> {
        let digest = sha256(format!("{partition}\0{}", handle.0).as_bytes()).to_hex();
        KeyStoreLabel::new("com.tide.codepuppy.desktop.wallet", &digest[..32]).map_err(|_| SealError::Unavailable)
    }

    fn sealer_for(&self, handle: WebSurfaceHandle, partition: &str) -> Result<PlatformCredentialSealer, SealError> {
        let label = Self::key_label_for(handle, partition)?;
        let store: Arc<dyn MasterKeyStore> = self.keys.clone();
        Ok(PlatformCredentialSealer::new(store, label, Arc::new(OsSecretSource)).with_purpose("wallet-session"))
    }

    /// Has the pages opened from now on ask `events`.
    pub fn report_to(&self, events: Arc<dyn PageEvents>) {
        *self.events.lock().unwrap_or_else(PoisonError::into_inner) = Some(events);
    }

    /// Lays out Office documents with the page in `folder`. It is read when the first one is opened.
    pub fn lay_out_with(&self, folder: PathBuf) {
        self.office_page.set((folder, Arc::default())).ok();
    }

    /// Whether previews show documents of `format` as they are laid out, or play them. The system does that for
    /// a PDF.
    pub fn lays_out(&self, format: PageFormat) -> bool {
        match format {
            PageFormat::Office(OfficeFormat::Pdf) => native::draws(WebSurfaceProfile::HtmlPreviewSandbox),
            PageFormat::Office(_) => self.office_page.get().is_some() && native::lays_out(),
            PageFormat::Media(_) => native::lays_out(),
        }
    }

    /// Loads `page` into the view `handle` with the files of the page that lays it out. They come from the
    /// disk the first time, so another thread does it.
    fn load_office(&self, handle: WebSurfaceHandle, mut page: Page) -> Result<(), BackendFailure> {
        let (folder, known) = self.office_page.get().cloned().ok_or(BackendFailure)?;
        let events = self.events.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let load = move || match known.get_or_init(|| read_office_page(&folder)) {
            Some(files) => {
                page.answers.extend(files.iter().cloned());
                native::give(Order::Load { handle, page });
            }
            None => {
                if let Some(events) = events {
                    events.not_laid_out(handle);
                }
            }
        };
        let thread = std::thread::Builder::new().name(String::from("office-page"));
        thread.spawn(load).map(drop).map_err(|_| BackendFailure)
    }

    /// Draws formulas and diagrams with the libraries in `folder`. They are read whenever the page that does is
    /// opened.
    pub fn draw_with(&self, folder: PathBuf) {
        self.drawing_libraries.set(folder).ok();
    }

    /// Whether [`SurfaceSpec::DrawingPage`] draws anything here.
    pub fn draws_formulas(&self) -> bool {
        self.drawing_libraries.get().is_some() && native::draws_formulas()
    }

    /// Loads the page that draws into the view `handle` and waits until it is there.
    fn load_drawing_page(&self, handle: WebSurfaceHandle, url: &str) -> Result<(), BackendFailure> {
        // Nobody would load it in a process that runs no events.
        let folder = self.drawing_libraries.get().filter(|_| native::runs()).ok_or(BackendFailure)?;
        if url != drawing_page_url() {
            return Err(BackendFailure);
        }
        self.note_disk();
        let answers = drawing_page(folder).ok_or(BackendFailure)?;
        let (loaded, is_there) = mpsc::channel();
        let loaded = Cell::new(Some(loaded));
        let (url, capture) = (url.to_owned(), Cell::default());
        let page = Page { url, answers, format: None, cookie: None, capture, loaded, beside: None };
        native::give(Order::Load { handle, page });
        is_there.recv_timeout(LOADED_WITHIN).map_err(|_| BackendFailure)
    }

    /// Whether `handle` is open for a page the assistant wrote, and somebody carries out what is asked of it.
    fn asks_page(&self, handle: WebSurfaceHandle) -> Result<(), BackendFailure> {
        let is_open = self.open().surfaces.get(&handle).is_some_and(|state| state.policy.renders_page());
        (is_open && native::runs()).then_some(()).ok_or(BackendFailure)
    }

    /// The pixels of the document the capture `handle` loaded last, in its [`CaptureFrame`]. Waits for
    /// them as long as the capture may take, so never from a frame; they are handed out once. A document
    /// that could not be drawn, or whose surface closed meanwhile, has none.
    pub fn captured(&self, handle: WebSurfaceHandle) -> Result<CapturedImage, BackendFailure> {
        let (deadline, pixels) = self.open().captures.remove(&handle).ok_or(BackendFailure)?;
        pixels.recv_timeout(deadline.saturating_duration_since(Instant::now())).map_err(|_| BackendFailure)
    }

    /// Has `watch` called before every use of the disk, on the thread that makes it.
    pub fn watch_disk(&self, watch: impl Fn() + Send + Sync + 'static) {
        *self.disk.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(watch));
    }

    fn note_disk(&self) {
        let watch = self.disk.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if let Some(watch) = watch {
            watch();
        }
    }

    /// Registers where preview documents come from. Without a source none can be loaded.
    pub fn serve_documents(&self, source: Arc<dyn PreviewDocumentSource>) {
        *self.documents.lock().unwrap_or_else(PoisonError::into_inner) = Some(source);
    }

    /// An open surface as it is now. A preview or a capture has its document only while the source still
    /// holds it: one that was withdrawn is gone from here at once, before its surface is closed.
    pub fn surface(&self, handle: WebSurfaceHandle) -> Option<WebSurfaceState> {
        let mut state = self.open().surfaces.get(&handle).cloned()?;
        let shown = state.document.as_ref().and_then(|document| previewed_document(&document.url)).map(|(of, _)| of);
        if let Some(digest) = shown
            && self.held_document(&digest).is_none()
        {
            let withdrawn = state.document.take();
            state.capture = None;
            // Only that document goes: the surface may have been placed or loaded anew meanwhile.
            if let Some(open) = self.open().surfaces.get_mut(&handle)
                && open.document == withdrawn
            {
                (open.document, open.capture) = (None, None);
            }
        }
        Some(state)
    }

    /// The cookie the open wallet `handle` is signed in with, for the web view that shows it and for no
    /// script; `None` without one, for a surface of another profile and once it closed. Reads a file.
    pub fn session_cookie(&self, handle: WebSurfaceHandle) -> Option<SessionCookie> {
        let state = self.surface(handle)?;
        let storage = state.storage?;
        let sealer = self.sealer_for(handle, &state.policy.partition.name).ok()?;
        self.note_disk();
        let sealed = fs::read(storage.join(SESSION_FILE)).ok()?;
        let opened = Redacted::new(String::from_utf8(sealer.open(&sealed).ok()?).ok()?);
        let mut parts = opened.expose_secret().splitn(3, '\n');
        let origin = WebOrigin::parse(parts.next()?).ok()?;
        let expires_at = UtcTimestamp::from_epoch_millis(parts.next()?.parse().ok()?);
        let cookie = SessionCookie::new(origin, Redacted::new(parts.next()?.to_owned()), expires_at).ok()?;
        is_pinned_to(&state.policy, cookie.origin()).then_some(cookie)
    }

    fn sealed(&self, handle: WebSurfaceHandle, partition: &str, cookie: &SessionCookie) -> Result<Vec<u8>, SealError> {
        let SessionCookie { origin, value, expires_at } = cookie;
        let text = format!("{}\n{}\n{}", origin.serialize(), expires_at.epoch_millis(), value.expose_secret());
        self.sealer_for(handle, partition)?.seal(text.as_bytes())
    }

    fn open(&self) -> MutexGuard<'_, Open> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The bytes with `digest`, compared with it once more: a source cannot serve anything else.
    fn verified_document(&self, digest: &Sha256Digest) -> Option<Arc<[u8]>> {
        self.held_document(digest).filter(|bytes| sha256(bytes) == *digest)
    }

    fn held_document(&self, digest: &Sha256Digest) -> Option<Arc<[u8]>> {
        let source = self.documents.lock().unwrap_or_else(PoisonError::into_inner).clone()?;
        source.document(digest)
    }

    /// What the web view knows the storage of the partition `name` by.
    fn store_of(&self, name: &str) -> StoreId {
        store_id(&self.partitions, name)
    }

    /// The directory of the partition `name`. A name is one plain path segment, so no name leaves
    /// `Partitions/`.
    fn storage_of(&self, name: &str) -> io::Result<PathBuf> {
        let plain = (1..=MAX_PARTITION_NAME).contains(&name.len())
            && name.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
        if plain { Ok(self.partitions.join(name)) } else { Err(io::Error::from(io::ErrorKind::InvalidInput)) }
    }

    /// Creates the directory of the partition `name`, or takes the one an earlier run left.
    fn create_storage(&self, name: &str) -> io::Result<()> {
        let directory = self.storage_of(name)?;
        self.note_disk();
        if let Some(root) = self.partitions.parent().filter(|root| !root.exists()) {
            fs::create_dir_all(root)?;
            restrict_directory_to_owner(root)?;
        }
        own_directory(&self.partitions)?;
        own_directory(&directory)?;
        sync_directory(&self.partitions)
    }

    /// Removes the directory of the partition `name` from the disk. One that is not there is wiped.
    fn remove_storage(&self, name: &str) -> io::Result<()> {
        let directory = self.storage_of(name)?;
        self.note_disk();
        let Some(root) = existing(&self.partitions)? else { return Ok(()) };
        if !root.is_dir() {
            return Err(io::Error::from(io::ErrorKind::NotADirectory));
        }
        match existing(&directory)? {
            None => return Ok(()),
            // A link is removed itself; what it points at is not this partition.
            Some(found) if found.is_dir() || found.is_symlink() => fs::remove_dir_all(&directory)?,
            Some(_) => fs::remove_file(&directory)?,
        }
        sync_directory(&self.partitions)
    }
}

/// The storages the system's web view has on the disk for the partitions in the folder `partitions`, whether
/// their directories are still there or not.
pub(super) fn stores(partitions: &Path) -> io::Result<Vec<(StoreId, PathBuf)>> {
    let family = store_family(partitions);
    Ok(native::stores()?.into_iter().filter(|(store, _)| store.starts_with(&family)).collect())
}

/// What is at `path`, without following a link there.
fn existing(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(found) => Ok(Some(found)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Makes `path` a real directory only its owner can enter; a link in its place is refused.
fn own_directory(path: &Path) -> io::Result<()> {
    match fs::create_dir(path) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
        _ => {}
    }
    if !fs::symlink_metadata(path)?.is_dir() {
        return Err(io::Error::from(io::ErrorKind::NotADirectory));
    }
    restrict_directory_to_owner(path)
}

/// Puts `bytes` in the file at `path`, which only its owner can read. A link in its place is not followed.
fn own_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if existing(path)?.is_some() {
        fs::remove_file(path)?;
    }
    let mut file = fs::OpenOptions::new().write(true).create_new(true).open(path)?;
    restrict_file_to_owner(path)?;
    file.write_all(bytes)
}

/// Whether `policy` is the wallet's and its web view may go to `origin` and nowhere else.
fn is_pinned_to(policy: &SurfacePolicy, origin: &WebOrigin) -> bool {
    policy.profile == WebSurfaceProfile::WalletSession
        && matches!(&policy.navigation, NavigationScope::Origin(pinned) if pinned == origin)
}

/// Whether `policy` is one of the four closed profiles. The carrier builds only those; the backend
/// creates nothing for anything wider.
fn is_closed_profile(policy: &SurfacePolicy) -> bool {
    let wallet = policy.profile == WebSurfaceProfile::WalletSession;
    let reach = match policy.profile {
        WebSurfaceProfile::WalletSession => matches!(
            (&policy.network, &policy.navigation),
            (NetworkAccess::PinnedOrigin(pinned), NavigationScope::Origin(scope)) if pinned == scope
        ),
        WebSurfaceProfile::McpAppSandbox => {
            matches!(policy.network, NetworkAccess::LoopbackProxy { .. })
                && app_origin_of(policy).is_some()
                && policy.document_csp.is_some()
                && policy.frame.is_some()
                && policy.frame_csp.is_some()
        }
        WebSurfaceProfile::HtmlPreviewSandbox | WebSurfaceProfile::OffscreenHtmlCapture => {
            let csp = policy.document_csp.as_deref();
            let is_preview = policy.profile == WebSurfaceProfile::HtmlPreviewSandbox;
            let is_layout = policy.lays_out() && is_preview == (csp != Some(DRAWING_PAGE_CSP));
            let is_page = policy.renders_page() && !is_preview;
            policy.network == NetworkAccess::None && (csp == Some(HTML_PREVIEW_CSP) || is_layout || is_page)
        }
    };
    let offscreen = policy.profile == WebSurfaceProfile::OffscreenHtmlCapture;
    reach
        && !policy.file_urls
        && policy.credentials == wallet
        && policy.partition.persistent == wallet
        && policy.on_screen != offscreen
        && policy.capture.is_some() == offscreen
}

/// The origin of the application framed by the MCP App shell of `policy`.
pub(super) fn app_origin_of(policy: &SurfacePolicy) -> Option<String> {
    let NavigationScope::Scheme { scheme: MCP_APP_SCHEME, host: Some(shell) } = &policy.navigation else { return None };
    Some(format!("{MCP_APP_SCHEME}://app-{}", shell.strip_prefix("shell-")?))
}

/// The trusted shell around an MCP App: one frame with the application, and nothing else.
fn mcp_app_shell(app_origin: &str) -> String {
    format!(
        "<!doctype html><meta charset=\"utf-8\">\
         <style>html,body,iframe{{margin:0;border:0;width:100%;height:100%}}</style>\
         <iframe src=\"{app_origin}/\" sandbox=\"allow-scripts allow-same-origin\"></iframe>"
    )
}

/// Response headers of an HTML document under `csp`.
fn html_headers(csp: Option<&String>) -> Vec<(&'static str, String)> {
    let Some(csp) = csp else { return Vec::new() };
    vec![
        ("content-type", "text/html; charset=utf-8".to_owned()),
        ("content-security-policy", csp.clone()),
        ("referrer-policy", "no-referrer".to_owned()),
    ]
}

/// Response headers of a document that is no HTML. A PDF runs nothing, and the system's own view of it takes
/// no part in a CSP.
fn document_headers(format: PageFormat) -> Vec<(&'static str, String)> {
    let media_type = match format {
        PageFormat::Office(OfficeFormat::Pdf) => "application/pdf",
        PageFormat::Office(_) => "application/octet-stream",
        PageFormat::Media(format) => format.media_type(),
    };
    vec![("content-type", media_type.to_owned()), ("referrer-policy", String::from("no-referrer"))]
}

/// Whether `url` names the root document of its origin, the only one an MCP App shell has.
fn is_origin_root(url: &str) -> bool {
    let after_scheme = url.split_once("://").map_or("", |(_, rest)| rest);
    let path = after_scheme.split(['?', '#']).next().unwrap_or_default();
    path.split_once('/').is_none_or(|(_, path)| path.is_empty())
}

/// The page of the application that `policy` is for, if it is for one.
fn own_page(policy: &SurfacePolicy) -> Option<&'static str> {
    match policy.document_csp.as_deref() {
        Some(OFFICE_LAYOUT_CSP) => Some(super::OFFICE_PAGE),
        Some(MEDIA_PAGE_CSP) => Some(super::MEDIA_PAGE),
        Some(DRAWING_PAGE_CSP) => Some(DRAWING_PAGE),
        _ => None,
    }
}

/// What the web view of `policy` loads for `document`, and what its scheme answers meanwhile.
fn page(policy: &SurfacePolicy, document: &LoadedDocument, cookie: Option<SessionCookie>) -> Page {
    let answer = |url: &str, headers: &[(&'static str, String)], body: &Option<Arc<[u8]>>| {
        let body = body.clone()?;
        Some(Answer { url: url.to_owned(), headers: headers.to_vec(), body })
    };
    let app = app_origin_of(policy).unwrap_or_default();
    let answers = [
        answer(&document.url, &document.headers, &document.body),
        answer(&app, &document.frame_headers, &document.frame),
    ];
    let mut answers: Vec<Answer> = answers.into_iter().flatten().collect();
    let format = previewed_document(&document.url).and_then(|(_, format)| format);
    if let Some(own) = own_page(policy) {
        // The page is the application's own. It gets the document as data, wherever that came from.
        answers.iter_mut().for_each(|answer| answer.url = page_file_url(own, "document"));
        if own == super::MEDIA_PAGE {
            answers.extend(media_page());
        }
    }
    let (capture, loaded) = Default::default();
    Page { url: document.url.clone(), answers, format, cookie, capture, loaded, beside: None }
}

impl NativeWebViewBackend for PlatformWebSurfaceBackend {
    fn draws(&self, profile: WebSurfaceProfile) -> bool {
        native::draws(profile)
    }

    fn host(&self, handle: WebSurfaceHandle, container: &dyn ViewContainer) {
        native::host(handle, container);
    }

    fn zoom(&self, handle: WebSurfaceHandle, zoom: PageZoom) {
        native::give(Order::Zoom { handle, zoom });
    }

    fn play_from(&self, handle: WebSurfaceHandle, seconds: u32) {
        native::give(Order::PlayFrom { handle, seconds });
    }

    fn draw(&self, handle: WebSurfaceHandle, drawing: &Drawing, within: Duration) -> Result<Drawn, DrawingFailure> {
        let is_open =
            || self.open().surfaces.get(&handle).is_some_and(|state| own_page(&state.policy) == Some(DRAWING_PAGE));
        if !is_open() || !native::runs() {
            return Err(DrawingFailure::NoPage);
        }
        let (done, drawn) = mpsc::channel();
        native::give(Order::Draw { handle, drawing: drawing.clone(), done });
        // One whose page was closed meanwhile was not lost by itself.
        let silent = |_| if is_open() { DrawingFailure::Lost } else { DrawingFailure::NoPage };
        drawn.recv_timeout(within).map_err(silent)?
    }

    fn open_page(&self, handle: WebSurfaceHandle, sealed: &SealedPage) -> Result<mpsc::Receiver<()>, BackendFailure> {
        self.asks_page(handle)?;
        let url = rendered_page_url();
        let answers = vec![file_of_page(url.clone(), "text/html; charset=utf-8", sealed.html.to_vec())];
        let (loaded, is_there) = mpsc::channel();
        let (capture, loaded) = (Cell::default(), Cell::new(Some(loaded)));
        let beside = Some(Arc::clone(&sealed.beside));
        let page = Page { url, answers, format: None, cookie: None, capture, loaded, beside };
        native::give(Order::Load { handle, page });
        Ok(is_there)
    }

    fn ask_page(
        &self,
        handle: WebSurfaceHandle,
        asked: PageQuestion,
    ) -> Result<mpsc::Receiver<String>, BackendFailure> {
        self.asks_page(handle)?;
        let (done, said) = mpsc::channel();
        native::give(Order::Ask { handle, asked, done });
        Ok(said)
    }

    fn take_page(
        &self,
        handle: WebSurfaceHandle,
        cut: PageCut,
    ) -> Result<mpsc::Receiver<CapturedImage>, BackendFailure> {
        self.asks_page(handle)?;
        let (done, taken) = mpsc::channel();
        native::give(Order::Take { handle, cut, done });
        Ok(taken)
    }

    fn version(&self) -> String {
        native::version()
    }

    fn tell_app(&self, handle: WebSurfaceHandle, message: Option<&str>, credit: bool) {
        native::give(Order::Tell { handle, message: message.map(str::to_owned), credit });
    }

    fn create(&self, handle: WebSurfaceHandle, policy: &SurfacePolicy) -> Result<(), BackendFailure> {
        let name = &policy.partition.name;
        let persistent = policy.partition.persistent;
        let storage = persistent.then(|| self.storage_of(name)).transpose().map_err(|_| BackendFailure)?;
        {
            let mut open = self.open();
            let taken = open.surfaces.contains_key(&handle) || open.wiping.contains(name);
            // The scripts of a page the assistant wrote need the switches that keep them in.
            let is_kept_in = !policy.renders_page() || native::lays_out();
            if taken || !is_closed_profile(policy) || !is_kept_in {
                return Err(BackendFailure);
            }
            let slot = policy.on_screen.then(|| {
                open.slots += 1;
                NativeSlotToken(open.slots)
            });
            let state = WebSurfaceState {
                policy: policy.clone(),
                slot,
                placement: SurfacePlacement::Detached,
                storage,
                document: None,
                capture: None,
            };
            open.surfaces.insert(handle, state);
        }
        // The surface has its partition by now, so no wipe takes that away; the other surfaces do not wait
        // for the disk.
        if persistent && self.create_storage(name).is_err() {
            self.open().surfaces.remove(&handle);
            return Err(BackendFailure);
        }
        let events = self.events.lock().unwrap_or_else(PoisonError::into_inner).clone();
        // The page that draws answers who asked it, and so does one that is drawn.
        let events = events.filter(|_| own_page(policy) != Some(DRAWING_PAGE) && !policy.renders_page());
        let store = persistent.then(|| self.store_of(name));
        native::give(Order::Create { handle, policy: Box::new(policy.clone()), store, events });
        Ok(())
    }

    fn load(&self, handle: WebSurfaceHandle, url: &str) -> Result<(), BackendFailure> {
        let policy = self.surface(handle).ok_or(BackendFailure)?.policy;
        if !policy.admits_navigation(url) {
            return Err(BackendFailure);
        }
        if own_page(&policy) == Some(DRAWING_PAGE) {
            return self.load_drawing_page(handle, url);
        }
        let mut capture = None;
        let mut headers = html_headers(policy.document_csp.as_ref());
        let body = match policy.profile {
            WebSurfaceProfile::WalletSession => None,
            WebSurfaceProfile::McpAppSandbox => {
                let origin = app_origin_of(&policy).filter(|_| is_origin_root(url)).ok_or(BackendFailure)?;
                Some(Arc::from(mcp_app_shell(&origin).into_bytes()))
            }
            WebSurfaceProfile::HtmlPreviewSandbox | WebSurfaceProfile::OffscreenHtmlCapture => {
                let (digest, format) = previewed_document(url).ok_or(BackendFailure)?;
                // Scripts run in the pages of the application and in no other one, and each has a policy of its own.
                if policy.document_csp.as_deref() != Some(SurfaceSpec::of_document(format).preview_csp()) {
                    return Err(BackendFailure);
                }
                if let Some(format) = format {
                    headers = document_headers(format);
                }
                let bytes = self.verified_document(&digest).ok_or(BackendFailure)?;
                capture = policy.capture.as_ref().map(|spec| CaptureFrame::of(digest, spec));
                Some(bytes)
            }
        };
        let document = LoadedDocument {
            url: url.to_owned(),
            body,
            headers,
            frame: policy.frame.clone(),
            frame_headers: html_headers(policy.frame_csp.as_ref()),
        };
        let page = page(&policy, &document, self.session_cookie(handle));
        // Closed while its document was read: there is nothing left to load it into.
        let mut open = self.open();
        let state = open.surfaces.get_mut(&handle).ok_or(BackendFailure)?;
        state.document = Some(document);
        state.capture = capture;
        if let Some(frame) = capture {
            let (taken, pixels) = mpsc::channel();
            page.capture.set(Some((frame, taken)));
            let deadline = Instant::now() + Duration::from_millis(frame.timeout_ms.into());
            open.captures.insert(handle, (deadline, pixels));
        }
        drop(open);
        if own_page(&policy) == Some(super::OFFICE_PAGE) {
            return self.load_office(handle, page);
        }
        native::give(Order::Load { handle, page });
        Ok(())
    }

    fn place(&self, handle: WebSurfaceHandle, placement: SurfacePlacement) -> Result<(), BackendFailure> {
        let mut open = self.open();
        let state = open.surfaces.get_mut(&handle).ok_or(BackendFailure)?;
        if state.slot.is_none() && placement != SurfacePlacement::Detached {
            return Err(BackendFailure);
        }
        state.placement = placement;
        native::give(Order::Place { handle, placement });
        Ok(())
    }

    fn destroy(&self, handle: WebSurfaceHandle) -> Result<(), BackendFailure> {
        let mut open = self.open();
        open.captures.remove(&handle);
        let removed = open.surfaces.remove(&handle).ok_or(BackendFailure)?;
        if let Ok(label) = Self::key_label_for(handle, &removed.policy.partition.name) {
            self.keys.remove(&label);
        }
        native::give(Order::Destroy { handle });
        Ok(())
    }

    fn wipe_partition(&self, partition: &PartitionSpec) -> Result<(), BackendFailure> {
        if !partition.persistent {
            return Ok(());
        }
        {
            let mut open = self.open();
            // Storage a surface still writes to would be back after the wipe.
            let used = open.surfaces.values().any(|state| state.policy.partition.name == partition.name);
            if used || !open.wiping.insert(partition.name.clone()) {
                return Err(BackendFailure);
            }
        }
        // The disk may take its time: no other surface waits for it. The directory goes last: as long as
        // it is there, the next wipe knows that the web view may still have storage of the partition.
        let released = native::remove_store(self.store_of(&partition.name));
        let removed = released && self.remove_storage(&partition.name).is_ok();
        self.open().wiping.remove(&partition.name);
        removed.then_some(()).ok_or(BackendFailure)
    }

    fn wipe_unnamed(&self) -> Result<(), BackendFailure> {
        self.note_disk();
        // The storages first: a partition has its directory before the web view has anything of it.
        let stored = stores(&self.partitions).map_err(|_| BackendFailure)?;
        let named: BTreeSet<_> = self.stored_partitions()?.iter().map(|found| self.store_of(&found.name)).collect();
        let unnamed = stored.into_iter().filter(|(store, _)| !named.contains(store));
        // Each is tried, whatever became of the one before.
        let left = unnamed.filter(|(store, _)| !native::remove_store(*store)).count();
        if left == 0 { Ok(()) } else { Err(BackendFailure) }
    }

    fn store_cookie(&self, handle: WebSurfaceHandle, cookie: &SessionCookie) -> Result<(), BackendFailure> {
        let state = self.surface(handle).filter(|state| is_pinned_to(&state.policy, cookie.origin()));
        let state = state.ok_or(BackendFailure)?;
        let storage = state.storage.ok_or(BackendFailure)?;
        let sealed = self.sealed(handle, &state.policy.partition.name, cookie).map_err(|_| BackendFailure)?;
        self.note_disk();
        own_file(&storage.join(SESSION_FILE), &sealed).map_err(|_| BackendFailure)
    }

    fn stored_partitions(&self) -> Result<Vec<PartitionSpec>, BackendFailure> {
        self.note_disk();
        let entries = match fs::read_dir(&self.partitions) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(_) => return Err(BackendFailure),
        };
        let names = entries.map(|entry| Ok(entry?.file_name().into_string().ok()));
        let names: Vec<Option<String>> = names.collect::<io::Result<_>>().map_err(|_| BackendFailure)?;
        Ok(names.into_iter().flatten().map(|name| PartitionSpec { name, persistent: true }).collect())
    }
}

#[cfg(test)]
mod tests;
