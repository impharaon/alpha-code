//! The production backend of the web surface carrier: real storage partitions below the data root,
//! the surface policy enforced a second time, and the documents of the two registered schemes.
//!
//! What it does itself, on every target and without `unsafe`:
//! - a wallet session owns the directory of its partition below `Partitions/`, readable by its owner
//!   only, and a wipe removes that directory from the disk; every other profile leaves nothing there;
//! - the cookie a wallet is signed in with is kept in that directory, sealed with a key that only this
//!   process has: other processes of the same user, those the engine starts included, can read files
//!   below the data root, and learn nothing from this one;
//! - a load is answered from the bytes registered for it, with the response headers its policy
//!   demands, and is refused outside the policy's scope whatever the caller checked before;
//! - each on-screen surface has a [`NativeSlotToken`] and its placement, and an offscreen capture has
//!   the exact frame it will be captured in.
//!
//! What it does not do: it draws no page. The operating system's web view (`WKWebView`, `WebView2`)
//! is a child of the native container the shell reserves for a slot, and creating one needs the
//! system's own foreign interface, which this `#![forbid(unsafe_code)]` crate cannot call. That
//! adapter attaches to the slot, reads [`WebSurfaceState`] and gives its cookie store what
//! [`PlatformWebSurfaceBackend::session_cookie`] answers. Until it exists a wallet page is an
//! admitted address and not a drawn page, and a [`CaptureFrame`] is a layout without pixels. No
//! browser process is started in its place.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::{fmt, fs, io};

use codepuppy_account::{CredentialSealer, SealError};
use codepuppy_contracts::entities::WebSurfaceProfile;
use codepuppy_contracts::primitives::{Redacted, Sha256Digest, UtcTimestamp};

use super::{
    BackendFailure, HTML_PREVIEW_CSP, MCP_APP_SCHEME, NativeWebViewBackend, NavigationScope, NetworkAccess,
    OffscreenCaptureSpec, PartitionSpec, SessionCookie, SurfacePlacement, SurfacePolicy, WebOrigin, WebSurfaceHandle,
    preview_document_digest,
};
use crate::credentials::{InMemoryMasterKeyStore, KeyStoreLabel, PlatformCredentialSealer};
use crate::crypto::{OsSecretSource, sha256};
use crate::hardening::{restrict_directory_to_owner, restrict_file_to_owner, sync_directory};

/// Longest partition directory name.
const MAX_PARTITION_NAME: usize = 128;
/// The file of a wallet partition with its sealed session cookie.
const SESSION_FILE: &str = "session";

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
    /// Response headers of the framed MCP App document; empty for every other profile.
    pub frame_headers: Vec<(&'static str, String)>,
}

/// The frame an offscreen capture of one document is taken in: the same document and bounds always
/// give the same frame. It holds the layout and no pixels.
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

/// One open surface, for the shell that attaches its native view.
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
}

/// Hears of every use of the disk, on the thread that is about to make it.
type DiskWatch = Arc<dyn Fn() + Send + Sync>;

/// Web surfaces over the `Partitions/` directory of one channel data root.
pub struct PlatformWebSurfaceBackend {
    partitions: PathBuf,
    disk: Mutex<Option<DiskWatch>>,
    documents: Mutex<Option<Arc<dyn PreviewDocumentSource>>>,
    /// Its key was made in this process and is written nowhere. What an earlier run sealed stays sealed:
    /// its wallet is signed in anew.
    sealer: Option<PlatformCredentialSealer>,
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
        let label = KeyStoreLabel::new("com.tide.codepuppy.desktop.wallet", "session").ok();
        let keys = Arc::new(InMemoryMasterKeyStore::new());
        let sealer = label.map(|label| PlatformCredentialSealer::new(keys, label, Arc::new(OsSecretSource)));
        Self { partitions, disk: Mutex::default(), documents: Mutex::default(), sealer, open: Mutex::default() }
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
        let shown = state.document.as_ref().and_then(|document| preview_document_digest(&document.url));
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
    /// page; `None` without one, for a surface of another profile and once it closed. Reads a file.
    pub fn session_cookie(&self, handle: WebSurfaceHandle) -> Option<SessionCookie> {
        let state = self.surface(handle)?;
        self.note_disk();
        let sealed = fs::read(state.storage?.join(SESSION_FILE)).ok()?;
        let opened = Redacted::new(String::from_utf8(self.sealer.as_ref()?.open(&sealed).ok()?).ok()?);
        let mut parts = opened.expose_secret().splitn(3, '\n');
        let origin = WebOrigin::parse(parts.next()?).ok()?;
        let expires_at = UtcTimestamp::from_epoch_millis(parts.next()?.parse().ok()?);
        let cookie = SessionCookie::new(origin, Redacted::new(parts.next()?.to_owned()), expires_at).ok()?;
        is_pinned_to(&state.policy, cookie.origin()).then_some(cookie)
    }

    fn sealed(&self, cookie: &SessionCookie) -> Result<Vec<u8>, SealError> {
        let SessionCookie { origin, value, expires_at } = cookie;
        let text = format!("{}\n{}\n{}", origin.serialize(), expires_at.epoch_millis(), value.expose_secret());
        self.sealer.as_ref().ok_or(SealError::Unavailable)?.seal(text.as_bytes())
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

    /// The directory of the partition `name`. A name is one plain path segment, so no name leaves
    /// `Partitions/`.
    fn storage_of(&self, name: &str) -> io::Result<PathBuf> {
        let plain = (1..=MAX_PARTITION_NAME).contains(&name.len())
            && name.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
        if plain { Ok(self.partitions.join(name)) } else { Err(io::Error::from(io::ErrorKind::InvalidInput)) }
    }

    /// Creates the directory of the partition `name`, or takes the one an earlier run left.
    fn create_storage(&self, name: &str) -> io::Result<PathBuf> {
        let directory = self.storage_of(name)?;
        self.note_disk();
        if let Some(root) = self.partitions.parent().filter(|root| !root.exists()) {
            fs::create_dir_all(root)?;
            restrict_directory_to_owner(root)?;
        }
        own_directory(&self.partitions)?;
        own_directory(&directory)?;
        sync_directory(&self.partitions)?;
        Ok(directory)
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
                && policy.frame_csp.is_some()
        }
        WebSurfaceProfile::HtmlPreviewSandbox | WebSurfaceProfile::OffscreenHtmlCapture => {
            policy.network == NetworkAccess::None && policy.document_csp.as_deref() == Some(HTML_PREVIEW_CSP)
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
fn app_origin_of(policy: &SurfacePolicy) -> Option<String> {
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

/// Whether `url` names the root document of its origin, the only one an MCP App shell has.
fn is_origin_root(url: &str) -> bool {
    let after_scheme = url.split_once("://").map_or("", |(_, rest)| rest);
    let path = after_scheme.split(['?', '#']).next().unwrap_or_default();
    path.split_once('/').is_none_or(|(_, path)| path.is_empty())
}

impl NativeWebViewBackend for PlatformWebSurfaceBackend {
    fn create(&self, handle: WebSurfaceHandle, policy: &SurfacePolicy) -> Result<(), BackendFailure> {
        let mut open = self.open();
        let taken = open.surfaces.contains_key(&handle) || open.wiping.contains(&policy.partition.name);
        if taken || !is_closed_profile(policy) {
            return Err(BackendFailure);
        }
        let storage = if policy.partition.persistent {
            Some(self.create_storage(&policy.partition.name).map_err(|_| BackendFailure)?)
        } else {
            None
        };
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
        Ok(())
    }

    fn load(&self, handle: WebSurfaceHandle, url: &str) -> Result<(), BackendFailure> {
        let policy = self.surface(handle).ok_or(BackendFailure)?.policy;
        if !policy.admits_navigation(url) {
            return Err(BackendFailure);
        }
        let mut capture = None;
        let body = match policy.profile {
            WebSurfaceProfile::WalletSession => None,
            WebSurfaceProfile::McpAppSandbox => {
                let origin = app_origin_of(&policy).filter(|_| is_origin_root(url)).ok_or(BackendFailure)?;
                Some(Arc::from(mcp_app_shell(&origin).into_bytes()))
            }
            WebSurfaceProfile::HtmlPreviewSandbox | WebSurfaceProfile::OffscreenHtmlCapture => {
                let digest = preview_document_digest(url).ok_or(BackendFailure)?;
                let bytes = self.verified_document(&digest).ok_or(BackendFailure)?;
                capture = policy.capture.as_ref().map(|spec| CaptureFrame::of(digest, spec));
                Some(bytes)
            }
        };
        let document = LoadedDocument {
            url: url.to_owned(),
            body,
            headers: html_headers(policy.document_csp.as_ref()),
            frame_headers: html_headers(policy.frame_csp.as_ref()),
        };
        // Closed while its document was read: there is nothing left to load it into.
        let mut open = self.open();
        let state = open.surfaces.get_mut(&handle).ok_or(BackendFailure)?;
        state.document = Some(document);
        state.capture = capture;
        Ok(())
    }

    fn place(&self, handle: WebSurfaceHandle, placement: SurfacePlacement) -> Result<(), BackendFailure> {
        let mut open = self.open();
        let state = open.surfaces.get_mut(&handle).ok_or(BackendFailure)?;
        if state.slot.is_none() && placement != SurfacePlacement::Detached {
            return Err(BackendFailure);
        }
        state.placement = placement;
        Ok(())
    }

    fn destroy(&self, handle: WebSurfaceHandle) -> Result<(), BackendFailure> {
        self.open().surfaces.remove(&handle).map(drop).ok_or(BackendFailure)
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
        // The disk may take its time: no other surface waits for it.
        let removed = self.remove_storage(&partition.name);
        self.open().wiping.remove(&partition.name);
        removed.map_err(|_| BackendFailure)
    }

    fn store_cookie(&self, handle: WebSurfaceHandle, cookie: &SessionCookie) -> Result<(), BackendFailure> {
        let state = self.surface(handle).filter(|state| is_pinned_to(&state.policy, cookie.origin()));
        let storage = state.and_then(|state| state.storage).ok_or(BackendFailure)?;
        let sealed = self.sealed(cookie).map_err(|_| BackendFailure)?;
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
