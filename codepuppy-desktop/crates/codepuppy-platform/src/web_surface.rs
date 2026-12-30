//! The single isolated web surface carrier port (E1). Business and page code never use a
//! web view library directly; they open one of four closed profiles here.
//!
//! [`ManagedWebSurfaceCarrier`] turns each profile into a fixed [`SurfacePolicy`] (partition,
//! network reach, CSP, navigation scope), enforces it on every open and navigation, closes every
//! surface when the account epoch changes, and is the single coordinator of native
//! placement: occluded surfaces are detached at once and restored with their focus when the
//! region is visible again. The operating system web view sits behind
//! [`NativeWebViewBackend`], which performs mechanics and decides nothing.
//!
//! A wallet is signed in with the session its website answered the desktop with
//! ([`ManagedWebSurfaceCarrier::open_wallet`]): one cookie, for the partition of that account under
//! that epoch and for nothing else. The desktop's own tokens never come here.
//!
//! A wallet session ends in two steps. [`ManagedWebSurfaceCarrier::begin_account_epoch`] ends it in
//! memory, on the thread that draws: its views close and its partition is never opened again.
//! [`ManagedWebSurfaceCarrier::wipe_ended_wallets`] removes it from the disk, on any other thread.
//! Each session has a partition name of its own, so the next one never waits for that.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use codepuppy_contracts::entities::{
    AccountEpoch, AccountId, McpAppViewId, OcclusionState, WebSurfaceProfile, WindowId,
};
use codepuppy_contracts::primitives::{EpochFence, Redacted, Sha256Digest, UtcTimestamp};
use codepuppy_preview::{
    Drawing, DrawingFailure, Drawn, NativeTarget, NativeView, OfficeFormat, PageFormat, PageSize, PageZoom, SealedPage,
    Snapshot,
};

use crate::crypto::{OsSecretSource, constant_time_eq, decode_hex, encode_hex, mint_token, sha256};
use crate::proxy::{EgressHost, parse_authority, parse_host};

mod drawing;
mod mcp_app;
#[cfg(not(target_os = "macos"))]
#[path = "web_surface/no_views.rs"]
mod native;
#[cfg(target_os = "macos")]
#[path = "web_surface/webkit.rs"]
mod native;
mod page;
mod page_render;
mod partitioned;

pub use drawing::DRAWING_LIBRARIES;
pub use mcp_app::McpAppProxy;
pub use page::{CapturedImage, PageEvents};
pub use page_render::{PageCut, PageQuestion};
pub use partitioned::{
    CaptureFrame, LoadedDocument, NativeSlotToken, PlatformWebSurfaceBackend, PreviewDocumentSource, WebSurfaceState,
};
/// A place in a window of the shell that a web view is drawn in.
pub use raw_window_handle::HasWindowHandle as ViewContainer;

/// Request to open an isolated web surface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebSurfaceRequest {
    pub profile: WebSurfaceProfile,
    pub account_epoch: AccountEpoch,
    pub view: Option<McpAppViewId>,
}

/// Handle of an open surface; closing releases it exactly once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WebSurfaceHandle(pub u64);

/// A native web view operation that failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BackendOperation {
    Create,
    Load,
    Place,
    Destroy,
    WipePartition,
    StoreCookie,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum WebSurfaceError {
    #[error("web surface profile {0:?} is not available in this build")]
    Unavailable(WebSurfaceProfile),
    #[error("the surface was already closed")]
    AlreadyClosed,
    #[error("web surface profile {0:?} needs an explicit surface specification")]
    SpecRequired(WebSurfaceProfile),
    #[error("the request belongs to an earlier account epoch")]
    StaleAccountEpoch,
    #[error("no wallet origin is configured")]
    NoWalletOrigin,
    #[error("the website session is no cookie")]
    InvalidSession,
    #[error("the origin is not https, or http on an explicit loopback development host")]
    InvalidOrigin,
    #[error("the MCP App binding is invalid")]
    InvalidMcpBinding,
    #[error("an MCP App view, origin or proxy token is already bound to an open surface")]
    McpBindingInUse,
    #[error("the offscreen capture dimensions, scale or timeout are out of bounds")]
    CaptureOutOfBounds,
    #[error("navigation outside the {0:?} profile's scope was refused")]
    NavigationRefused(WebSurfaceProfile),
    #[error("the operation does not apply to a {0:?} surface")]
    WrongProfile(WebSurfaceProfile),
    #[error("the MCP App sent a message without a credit")]
    CreditExhausted,
    #[error("the native web view failed to {0:?}")]
    Backend(BackendOperation),
}

/// Opens and closes isolated web surfaces.
pub trait WebSurfaceCarrier: Send + Sync {
    fn open(&self, request: &WebSurfaceRequest) -> Result<WebSurfaceHandle, WebSurfaceError>;
    fn close(&self, handle: WebSurfaceHandle) -> Result<(), WebSurfaceError>;
}

/// Carrier of a build without web surfaces: every open is refused by name.
#[derive(Debug, Default)]
pub struct UnavailableWebSurfaces;

impl WebSurfaceCarrier for UnavailableWebSurfaces {
    fn open(&self, request: &WebSurfaceRequest) -> Result<WebSurfaceHandle, WebSurfaceError> {
        Err(WebSurfaceError::Unavailable(request.profile))
    }

    fn close(&self, _handle: WebSurfaceHandle) -> Result<(), WebSurfaceError> {
        Err(WebSurfaceError::AlreadyClosed)
    }
}

/// The folder the system keeps the cookies, storage and cache of the wallet's pages in, as they are. It lies
/// outside of the data root, and nobody who works for the user may read it. `None` where the system has no
/// web view of ours, and for a process that was given another home than the system uses: that folder is of
/// another installation.
pub fn web_view_storage() -> Option<PathBuf> {
    native::storage()
}

/// The folders in [`web_view_storage`] of the wallets of one data root, whose partitions are in the folder
/// `partitions`. They are named without it: it may be gone already.
/// [`ManagedWebSurfaceCarrier::wipe_ended_wallets`] removes them.
pub fn web_view_stores(partitions: &Path) -> io::Result<Vec<PathBuf>> {
    Ok(partitioned::stores(partitions)?.into_iter().map(|(_, folder)| folder).collect())
}

/// Tells the web views from the thread that draws, in every frame, that this is an application that runs its
/// events, if it is one, and returns that: only events carry out what is asked of a view.
pub fn application_draws() -> bool {
    native::application_draws()
}

/// Tells the web views from the thread that draws that it runs its events no more. Nothing waits for that
/// thread from now on.
pub fn application_ends() {
    native::application_ends();
}

/// Has the thread that draws do `work` after `delay`, between two of its events. Called by that thread, once
/// [`application_draws`] said that it has events: without them nothing is done.
pub fn between_events(delay: Duration, work: impl FnOnce() + 'static) {
    native::between_events(delay, work);
}

/// Registered scheme of MCP App shells and app documents.
pub const MCP_APP_SCHEME: &str = "codepuppy-mcp-app";
/// Registered scheme of isolated HTML previews and offscreen captures.
pub const HTML_PREVIEW_SCHEME: &str = "codepuppy-artifact-preview";
/// Zero-network, zero-script CSP of HTML previews and offscreen captures (REQ-096).
pub const HTML_PREVIEW_CSP: &str = "default-src 'none'; script-src 'none'; connect-src 'none'; frame-src 'none'; \
     object-src 'none'; form-action 'none'; base-uri 'none'; style-src 'unsafe-inline'; \
     img-src data: codepuppy-artifact-preview:; font-src data: codepuppy-artifact-preview:; media-src 'none'; \
     frame-ancestors 'none'; sandbox";
/// CSP of the page that lays out an Office document. The only scripts there are the page's own, which come
/// with the application; the document is data they read and never one of them. As offline as the other
/// previews.
pub const OFFICE_LAYOUT_CSP: &str = "default-src 'none'; script-src 'self'; style-src 'unsafe-inline' 'self'; \
     img-src data: blob: codepuppy-artifact-preview:; font-src data: codepuppy-artifact-preview:; \
     connect-src 'self'; worker-src 'self' blob:; media-src 'none'; frame-src 'none'; object-src 'none'; \
     form-action 'none'; base-uri 'none'; frame-ancestors 'none'";
/// CSP of the page that plays a recording or a film and shows a picture that moves or is drawn. Its scripts are
/// the application's own; what it shows is an element of the page, never a page or a script of its own.
pub const MEDIA_PAGE_CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src blob:; \
     media-src blob:; connect-src 'self'; frame-src 'none'; object-src 'none'; form-action 'none'; \
     base-uri 'none'; frame-ancestors 'none'";
/// CSP of the page that draws formulas, diagrams and drawings (SVG) of an answer. Its scripts are the application's own,
/// a diagram brings the rules for its colours, an image is one that is handed in whole, and nothing is loaded that is
/// not in the page.
pub const DRAWING_PAGE_CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
     font-src data:; connect-src 'none'; img-src data:; media-src 'none'; frame-src 'none'; object-src 'none'; \
     form-action 'none'; base-uri 'none'; frame-ancestors 'none'";
/// CSP of a page the assistant wrote, while it becomes a picture. Its scripts are its own and those of the files
/// beside it, which its scheme serves; nothing is loaded from anywhere else.
pub const PAGE_RENDER_CSP: &str = "default-src 'none'; script-src 'unsafe-inline' codepuppy-artifact-preview:; \
     style-src 'unsafe-inline' codepuppy-artifact-preview:; img-src data: blob: codepuppy-artifact-preview:; \
     font-src data: codepuppy-artifact-preview:; connect-src codepuppy-artifact-preview:; media-src 'none'; \
     frame-src 'none'; object-src 'none'; form-action 'none'; base-uri 'none'; frame-ancestors 'none'";
/// MCP App messages the shell may forward before the host returns a credit.
pub const MCP_APP_CREDIT_WINDOW: u16 = 1;
/// Largest offscreen capture edge in CSS pixels.
pub const MAX_CAPTURE_EDGE: u32 = 4096;
/// Device scale factors an offscreen capture accepts, in percent.
pub const CAPTURE_SCALE_PERCENT: std::ops::RangeInclusive<u16> = 50..=400;
/// Longest offscreen capture timeout.
pub const MAX_CAPTURE_TIMEOUT_MS: u32 = 60_000;
/// The view of the page that draws, before it has the size of what it drew.
const DRAWING_VIEW: OffscreenCaptureSpec =
    OffscreenCaptureSpec { css_width: 1200, css_height: 800, device_scale_factor_percent: 200, timeout_ms: 10_000 };

/// What the name of every wallet partition begins with, those of earlier builds included.
const WALLET: &str = "wallet-";
/// Name of a wallet partition before its account epoch.
const WALLET_PARTITION: &str = "wallet-epoch-";
/// Hex digits that name a session, and as many that name its owner.
const SESSION_DIGITS: usize = 32;

/// Scheme, host and port of a URL, when it has an authority.
#[derive(Clone, Debug, PartialEq, Eq)]
struct UrlParts {
    scheme: String,
    authority: String,
}

fn url_parts(url: &str) -> Option<UrlParts> {
    if url.chars().any(|character| character.is_control() || character.is_whitespace()) {
        return None;
    }
    let (scheme, rest) = url.split_once("://")?;
    let mut characters = scheme.chars();
    let valid = characters.next().is_some_and(|first| first.is_ascii_alphabetic())
        && characters.all(|character| character.is_ascii_alphanumeric() || "+-.".contains(character));
    if !valid {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    Some(UrlParts { scheme: scheme.to_ascii_lowercase(), authority: authority.to_ascii_lowercase() })
}

/// The pinned origin of a wallet session: https, or http on an explicit loopback dev host.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct WebOrigin {
    secure: bool,
    host: EgressHost,
    port: u16,
}

impl WebOrigin {
    /// Parses a configured origin; a trailing `/` is allowed, any other path is not.
    pub fn parse(text: &str) -> Result<Self, WebSurfaceError> {
        let origin = Self::of_url(text).ok_or(WebSurfaceError::InvalidOrigin)?;
        let authority_end = text.find("://").map_or(0, |at| at + 3);
        let rest = text.get(authority_end..).unwrap_or_default();
        let after = rest.find('/').map_or("", |at| rest.get(at..).unwrap_or_default());
        if after.is_empty() || after == "/" { Ok(origin) } else { Err(WebSurfaceError::InvalidOrigin) }
    }

    /// The origin of an http(s) URL, if it is a permissible wallet origin.
    fn of_url(url: &str) -> Option<Self> {
        let parts = url_parts(url)?;
        let secure = match parts.scheme.as_str() {
            "https" => true,
            "http" => false,
            _ => return None,
        };
        let default_port = if secure { 443 } else { 80 };
        let explicit_port = !parts.authority.ends_with(']') && parts.authority.contains(':');
        let target = if explicit_port {
            parse_authority(&parts.authority).ok()?
        } else {
            crate::proxy::EgressTarget { host: parse_host(&parts.authority).ok()?, port: default_port }
        };
        let loopback = match &target.host {
            EgressHost::Name(name) => name == "localhost",
            EgressHost::Ipv4(address) => address.is_loopback(),
            EgressHost::Ipv6(address) => address.is_loopback(),
        };
        if !secure && !loopback {
            return None;
        }
        Some(Self { secure, host: target.host, port: target.port })
    }

    pub fn is_secure(&self) -> bool {
        self.secure
    }

    /// The serialised origin (`https://host[:port]`).
    pub fn serialize(&self) -> String {
        let scheme = if self.secure { "https" } else { "http" };
        let default_port = if self.secure { 443 } else { 80 };
        let host = match &self.host {
            EgressHost::Name(name) => name.clone(),
            EgressHost::Ipv4(address) => address.to_string(),
            EgressHost::Ipv6(address) => format!("[{address}]"),
        };
        if self.port == default_port {
            format!("{scheme}://{host}")
        } else {
            format!("{scheme}://{host}:{}", self.port)
        }
    }
}

/// Name of the cookie the website keeps its session in.
const SESSION_COOKIE: &str = "alpha_session";

/// The session the website answered with for `account`, for that account's wallet only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebsiteSession {
    pub account: AccountId,
    /// The value of the session cookie.
    pub ticket: Redacted<String>,
    pub expires_at: UtcTimestamp,
    /// The page of the website that is asked for: its path, with what it is to show.
    pub page: &'static str,
}

/// The session cookie of one wallet partition. It goes to `origin` and to no other host, no script of a
/// page can read it, and another site cannot make the wallet send it along with a form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionCookie {
    origin: WebOrigin,
    value: Redacted<String>,
    expires_at: UtcTimestamp,
}

impl SessionCookie {
    /// A value that could say more than itself in a header is refused.
    fn new(origin: WebOrigin, value: Redacted<String>, expires_at: UtcTimestamp) -> Result<Self, WebSurfaceError> {
        let plain = |byte: u8| byte.is_ascii_graphic() && !matches!(byte, b'"' | b',' | b';' | b'\\');
        let text = value.expose_secret();
        if text.is_empty() || !text.bytes().all(plain) {
            return Err(WebSurfaceError::InvalidSession);
        }
        Ok(Self { origin, value, expires_at })
    }

    pub fn origin(&self) -> &WebOrigin {
        &self.origin
    }

    pub fn expires_at(&self) -> UtcTimestamp {
        self.expires_at
    }

    /// The cookie as its origin would set it. Without a `Domain` it is that host's alone.
    pub fn header(&self) -> Redacted<String> {
        let secure = if self.origin.is_secure() { "; Secure" } else { "" };
        let value = self.value.expose_secret();
        Redacted::new(format!("{SESSION_COOKIE}={value}; Path=/; HttpOnly; SameSite=Lax{secure}"))
    }
}

/// How long a surface's storage lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PartitionKind {
    /// Kept on disk until wiped (wallet sessions of one account epoch).
    Persistent,
    /// In memory only; gone when the surface is destroyed.
    Ephemeral,
}

/// The storage partition (cookies, cache, local storage) a surface uses.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PartitionSpec {
    pub name: String,
    pub persistent: bool,
}

/// Where a surface's network traffic may go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetworkAccess {
    /// Direct traffic, with top-level navigation locked to the pinned origin.
    PinnedOrigin(WebOrigin),
    /// Every request through this view's own authenticated loopback proxy, which runs as long as
    /// `server` is held.
    LoopbackProxy { port: u16, token: Redacted<String>, server: Option<Arc<McpAppProxy>> },
    /// No network at all.
    None,
}

/// What a surface's top-level document may navigate to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NavigationScope {
    Origin(WebOrigin),
    /// A registered scheme, optionally restricted to one host.
    Scheme {
        scheme: &'static str,
        host: Option<String>,
    },
}

/// The fixed security policy of one open surface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SurfacePolicy {
    pub profile: WebSurfaceProfile,
    pub partition: PartitionSpec,
    pub network: NetworkAccess,
    /// CSP of the top-level document; `None` leaves the pinned site's own CSP.
    pub document_csp: Option<String>,
    /// The framed app document and its CSP (MCP Apps only).
    pub frame: Option<Arc<[u8]>>,
    pub frame_csp: Option<String>,
    pub navigation: NavigationScope,
    /// Whether cookies and credentials are kept and sent.
    pub credentials: bool,
    /// `file://` access is never granted; kept explicit for the backend.
    pub file_urls: bool,
    /// Declared MCP App origins dropped because they are not exact public https origins.
    pub rejected_origins: usize,
    /// Whether the surface ever appears on screen.
    pub on_screen: bool,
    /// The bounds of an offscreen capture; `None` for every other profile.
    pub capture: Option<OffscreenCaptureSpec>,
}

impl SurfacePolicy {
    /// Whether its page is one of the application's own, which lay out an Office document, play a recording or
    /// draw a formula. No other page of a document runs a script, but for one that [is drawn](Self::renders_page).
    pub fn lays_out(&self) -> bool {
        let own = [OFFICE_LAYOUT_CSP, MEDIA_PAGE_CSP, DRAWING_PAGE_CSP];
        self.document_csp.as_deref().is_some_and(|csp| own.contains(&csp))
    }

    /// Whether its page is one the assistant wrote and has drawn. It runs scripts too, those of the page, and shows
    /// nobody anything.
    pub fn renders_page(&self) -> bool {
        self.document_csp.as_deref() == Some(PAGE_RENDER_CSP)
    }

    /// Whether a top-level navigation to `url` stays inside this surface's scope.
    pub fn admits_navigation(&self, url: &str) -> bool {
        match &self.navigation {
            NavigationScope::Origin(origin) => WebOrigin::of_url(url).is_some_and(|target| target == *origin),
            NavigationScope::Scheme { scheme, host } => url_parts(url).is_some_and(|parts| {
                parts.scheme == *scheme && host.as_ref().is_none_or(|host| parts.authority == *host)
            }),
        }
    }
}

/// The binding of one MCP App view to its private proxy and declared origins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpAppBinding {
    pub view: McpAppViewId,
    /// `[a-z0-9-]{1,64}`; the shell and app origins are minted from it.
    pub origin_id: String,
    pub proxy_port: u16,
    /// 64 lowercase hex characters minted by the egress proxy host for this view only.
    pub proxy_token: Redacted<String>,
    pub connect_origins: Vec<String>,
    pub resource_origins: Vec<String>,
    /// The application itself, as HTML.
    pub document: Arc<[u8]>,
    /// The proxy behind `proxy_port`, if it is to end with the view.
    pub proxy: Option<Arc<McpAppProxy>>,
}

/// Bounds of a deterministic offscreen capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OffscreenCaptureSpec {
    pub css_width: u32,
    pub css_height: u32,
    pub device_scale_factor_percent: u16,
    pub timeout_ms: u32,
}

impl OffscreenCaptureSpec {
    pub fn validate(&self) -> Result<(), WebSurfaceError> {
        let edges =
            (1..=MAX_CAPTURE_EDGE).contains(&self.css_width) && (1..=MAX_CAPTURE_EDGE).contains(&self.css_height);
        let scale = CAPTURE_SCALE_PERCENT.contains(&self.device_scale_factor_percent);
        let timeout = (1..=MAX_CAPTURE_TIMEOUT_MS).contains(&self.timeout_ms);
        if edges && scale && timeout { Ok(()) } else { Err(WebSurfaceError::CaptureOutOfBounds) }
    }
}

/// What to open: one of the four closed profiles with its profile-specific inputs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SurfaceSpec {
    WalletSession,
    McpAppSandbox(McpAppBinding),
    HtmlPreviewSandbox,
    /// The preview sandbox with the page of the application that lays out an Office document.
    OfficeLayout,
    /// The preview sandbox with the page of the application that plays a recording or shows a picture.
    MediaPage,
    OffscreenHtmlCapture(OffscreenCaptureSpec),
    /// A capture of the page of the application that draws the formulas and diagrams of answers.
    DrawingPage,
    /// A capture of a page the assistant wrote, which is seen in a window of this size at first. It runs its scripts.
    PageRender(PageSize),
}

impl SurfaceSpec {
    /// The preview of a document of `format`, or of one that is a page itself.
    pub const fn of_document(format: Option<PageFormat>) -> Self {
        match format {
            None | Some(PageFormat::Office(OfficeFormat::Pdf)) => Self::HtmlPreviewSandbox,
            Some(PageFormat::Office(_)) => Self::OfficeLayout,
            Some(PageFormat::Media(_)) => Self::MediaPage,
        }
    }

    /// The CSP of the page a preview shows.
    pub(crate) const fn preview_csp(&self) -> &'static str {
        match self {
            Self::OfficeLayout => OFFICE_LAYOUT_CSP,
            Self::MediaPage => MEDIA_PAGE_CSP,
            Self::DrawingPage => DRAWING_PAGE_CSP,
            Self::PageRender(_) => PAGE_RENDER_CSP,
            _ => HTML_PREVIEW_CSP,
        }
    }

    pub fn profile(&self) -> WebSurfaceProfile {
        match self {
            Self::WalletSession => WebSurfaceProfile::WalletSession,
            Self::McpAppSandbox(_) => WebSurfaceProfile::McpAppSandbox,
            Self::HtmlPreviewSandbox | Self::OfficeLayout | Self::MediaPage => WebSurfaceProfile::HtmlPreviewSandbox,
            Self::OffscreenHtmlCapture(_) | Self::DrawingPage | Self::PageRender(_) => {
                WebSurfaceProfile::OffscreenHtmlCapture
            }
        }
    }
}

/// Keeps only exact public `https://` origins (optionally with one trailing slash); everything
/// else is dropped and counted, never widened.
pub fn validate_mcp_app_origins(declared: &[String]) -> (Vec<String>, usize) {
    let mut origins = BTreeSet::new();
    let mut rejected = 0;
    for value in declared {
        match public_https_origin(value) {
            Some(origin) => {
                origins.insert(origin);
            }
            None => rejected += 1,
        }
    }
    (origins.into_iter().collect(), rejected)
}

fn public_https_origin(value: &str) -> Option<String> {
    let bare = value.strip_suffix('/').unwrap_or(value);
    let authority = bare.strip_prefix("https://")?;
    if authority.is_empty() || authority.contains(['*', '/', '?', '#', '@']) {
        return None;
    }
    let origin = WebOrigin::of_url(bare)?;
    let public = match &origin.host {
        EgressHost::Name(name) => {
            name.contains('.')
                && name != "localhost"
                && ![".localhost", ".local", ".internal"].iter().any(|suffix| name.ends_with(suffix))
        }
        host => !host.is_non_public(),
    };
    public.then(|| origin.serialize())
}

/// CSP of the trusted MCP App shell: it may only frame this view's exact app origin.
pub fn mcp_app_shell_csp(app_origin: &str) -> String {
    format!(
        "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; frame-src {app_origin}; \
         connect-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none';"
    )
}

/// CSP of the framed MCP App document. Only validated origins are interpolated.
pub fn mcp_app_document_csp(connect_origins: &[String], resource_origins: &[String]) -> String {
    let resources =
        if resource_origins.is_empty() { String::new() } else { format!(" {}", resource_origins.join(" ")) };
    let connect = if connect_origins.is_empty() { String::from("'none'") } else { connect_origins.join(" ") };
    format!(
        "default-src 'none'; script-src 'self' 'unsafe-inline'{resources}; style-src 'self' 'unsafe-inline'{resources}; \
         img-src 'self' data: blob:{resources}; font-src 'self' data:{resources}; media-src 'self' data: blob:{resources}; \
         connect-src {connect}; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none';"
    )
}

fn valid_origin_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn valid_proxy_token(token: &str) -> bool {
    token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Builds the fixed policy of `spec`. Pure: the same inputs always give the same policy.
pub fn policy_for(
    spec: &SurfaceSpec,
    epoch: AccountEpoch,
    handle: WebSurfaceHandle,
    wallet_origin: Option<&WebOrigin>,
) -> Result<SurfacePolicy, WebSurfaceError> {
    let profile = spec.profile();
    let isolated = |prefix: &str| PartitionSpec { name: format!("{prefix}-{}", handle.0), persistent: false };
    let preview_scope = NavigationScope::Scheme { scheme: HTML_PREVIEW_SCHEME, host: None };
    match spec {
        SurfaceSpec::WalletSession => {
            let origin = wallet_origin.ok_or(WebSurfaceError::NoWalletOrigin)?.clone();
            Ok(SurfacePolicy {
                profile,
                partition: wallet_partition(epoch),
                network: NetworkAccess::PinnedOrigin(origin.clone()),
                document_csp: None,
                frame: None,
                frame_csp: None,
                navigation: NavigationScope::Origin(origin),
                credentials: true,
                file_urls: false,
                rejected_origins: 0,
                on_screen: true,
                capture: None,
            })
        }
        SurfaceSpec::McpAppSandbox(binding) => {
            let valid = valid_origin_id(&binding.origin_id)
                && binding.proxy_port != 0
                && valid_proxy_token(binding.proxy_token.expose_secret());
            if !valid {
                return Err(WebSurfaceError::InvalidMcpBinding);
            }
            let (connect, connect_rejected) = validate_mcp_app_origins(&binding.connect_origins);
            let (resource, resource_rejected) = validate_mcp_app_origins(&binding.resource_origins);
            let app_origin = format!("{MCP_APP_SCHEME}://app-{}", binding.origin_id);
            Ok(SurfacePolicy {
                profile,
                partition: PartitionSpec { name: format!("mcp-app-{}", binding.origin_id), persistent: false },
                network: NetworkAccess::LoopbackProxy {
                    port: binding.proxy_port,
                    token: binding.proxy_token.clone(),
                    server: binding.proxy.clone(),
                },
                document_csp: Some(mcp_app_shell_csp(&app_origin)),
                frame: Some(Arc::clone(&binding.document)),
                frame_csp: Some(mcp_app_document_csp(&connect, &resource)),
                navigation: NavigationScope::Scheme {
                    scheme: MCP_APP_SCHEME,
                    host: Some(format!("shell-{}", binding.origin_id)),
                },
                credentials: false,
                file_urls: false,
                rejected_origins: connect_rejected + resource_rejected,
                on_screen: true,
                capture: None,
            })
        }
        SurfaceSpec::HtmlPreviewSandbox | SurfaceSpec::OfficeLayout | SurfaceSpec::MediaPage => Ok(SurfacePolicy {
            profile,
            partition: isolated("html-preview"),
            network: NetworkAccess::None,
            document_csp: Some(String::from(spec.preview_csp())),
            frame: None,
            frame_csp: None,
            navigation: preview_scope,
            credentials: false,
            file_urls: false,
            rejected_origins: 0,
            on_screen: true,
            capture: None,
        }),
        SurfaceSpec::OffscreenHtmlCapture(_) | SurfaceSpec::DrawingPage | SurfaceSpec::PageRender(_) => {
            let (name, capture) = match spec {
                SurfaceSpec::OffscreenHtmlCapture(capture) => ("offscreen-capture", *capture),
                // As large as it was asked for: whoever asks bounds it by the picture and by the time that may take.
                SurfaceSpec::PageRender(PageSize { width, height }) => {
                    ("page-render", OffscreenCaptureSpec { css_width: *width, css_height: *height, ..DRAWING_VIEW })
                }
                _ => ("drawing-page", DRAWING_VIEW),
            };
            if !matches!(spec, SurfaceSpec::PageRender(_)) {
                capture.validate()?;
            }
            Ok(SurfacePolicy {
                profile,
                partition: isolated(name),
                network: NetworkAccess::None,
                document_csp: Some(String::from(spec.preview_csp())),
                frame: None,
                frame_csp: None,
                navigation: preview_scope,
                credentials: false,
                file_urls: false,
                rejected_origins: 0,
                on_screen: false,
                capture: Some(capture),
            })
        }
    }
}

fn wallet_partition(epoch: AccountEpoch) -> PartitionSpec {
    PartitionSpec { name: format!("{WALLET_PARTITION}{}", epoch.get()), persistent: true }
}

/// Whether `partition` is wallet storage, of whichever account, run or build.
fn is_wallet_partition(partition: &PartitionSpec) -> bool {
    partition.persistent && partition.name.starts_with(WALLET)
}

/// The partition named `name` without the owner and session in it, for a report.
fn epoch_partition(name: &str) -> PartitionSpec {
    let epoch = name.strip_prefix(WALLET_PARTITION).and_then(|rest| rest.split('-').next()?.parse().ok());
    epoch.map_or_else(
        || PartitionSpec { name: name.to_owned(), persistent: true },
        |epoch| wallet_partition(AccountEpoch::new(epoch)),
    )
}

/// A rectangle in device-independent window coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SurfaceBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Where the native view currently is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SurfacePlacement {
    Detached,
    Attached { bounds: SurfaceBounds, focused: bool },
}

/// A native web view operation failed; the carrier reports which.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BackendFailure;

/// Operating system web view mechanics. Implementations apply the policy they are handed and
/// must not call back into the carrier. While a partition is made, signed in, loaded, listed or wiped,
/// which waits for the disk, every other call is answered.
pub trait NativeWebViewBackend: Send + Sync {
    /// Whether this system can show a page of `profile`. One it cannot show is not opened.
    fn draws(&self, _profile: WebSurfaceProfile) -> bool {
        true
    }
    fn create(&self, handle: WebSurfaceHandle, policy: &SurfacePolicy) -> Result<(), BackendFailure>;
    fn load(&self, handle: WebSurfaceHandle, url: &str) -> Result<(), BackendFailure>;
    fn place(&self, handle: WebSurfaceHandle, placement: SurfacePlacement) -> Result<(), BackendFailure>;
    fn destroy(&self, handle: WebSurfaceHandle) -> Result<(), BackendFailure>;
    fn wipe_partition(&self, partition: &PartitionSpec) -> Result<(), BackendFailure>;
    /// Draws `handle` in `container` while it is placed. Called on the thread that draws; a backend that
    /// draws nothing has no use for it.
    fn host(&self, _handle: WebSurfaceHandle, _container: &dyn ViewContainer) {}
    /// Gives the MCP App of `handle` a `message` as JSON, a credit for the next one of its own, or both.
    fn tell_app(&self, _handle: WebSurfaceHandle, _message: Option<&str>, _credit: bool) {}
    /// Shows the document of the preview `handle` at `zoom`, now or once it is loaded.
    fn zoom(&self, _handle: WebSurfaceHandle, _zoom: PageZoom) {}
    /// Plays the recording the preview `handle` has laid out from `seconds` on.
    fn play_from(&self, _handle: WebSurfaceHandle, _seconds: u32) {}
    /// Has the [`SurfaceSpec::DrawingPage`] in `handle` draw `drawing`, and waits for it no longer than
    /// `within`. A backend that draws nothing has no such page.
    fn draw(&self, _: WebSurfaceHandle, _: &Drawing, _within: Duration) -> Result<Drawn, DrawingFailure> {
        Err(DrawingFailure::NoPage)
    }
    /// Opens `page` in the [`SurfaceSpec::PageRender`] in `handle`, and says when it is loaded. What says nothing and
    /// ends could not be, here and below. A backend that draws nothing opens none.
    fn open_page(&self, _: WebSurfaceHandle, _page: &SealedPage) -> Result<Receiver<()>, BackendFailure> {
        Err(BackendFailure)
    }
    /// Asks that page something, apart from its own scripts, and hands over what it says.
    fn ask_page(&self, _: WebSurfaceHandle, _: PageQuestion) -> Result<Receiver<String>, BackendFailure> {
        Err(BackendFailure)
    }
    /// Takes a picture of a part of it, with a pixel for each of CSS.
    fn take_page(&self, _: WebSurfaceHandle, _: PageCut) -> Result<Receiver<CapturedImage>, BackendFailure> {
        Err(BackendFailure)
    }
    /// The version of what draws the pages.
    fn version(&self) -> String {
        String::new()
    }
    /// Keeps `cookie` in the persistent partition of the open surface `handle`, instead of the one that is
    /// there. A backend that has no place for it refuses it.
    fn store_cookie(&self, _handle: WebSurfaceHandle, _cookie: &SessionCookie) -> Result<(), BackendFailure> {
        Err(BackendFailure)
    }
    /// The persistent partitions that exist now, those of earlier runs included. A backend that keeps
    /// none has none.
    fn stored_partitions(&self) -> Result<Vec<PartitionSpec>, BackendFailure> {
        Ok(Vec::new())
    }
    /// Removes what is left of persistent partitions that do not exist any more: a run that crashed or a
    /// cleared data root leaves it. A backend that keeps nothing else of a partition has none.
    fn wipe_unnamed(&self) -> Result<(), BackendFailure> {
        Ok(())
    }
}

/// Outcome of an account epoch change: every surface of an earlier epoch is closed and every wallet
/// partition of one wiped, whichever run left it. A wiped partition is named by its epoch. Failed wipes
/// stay pending and are retried on the next change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EpochWipeReport {
    pub closed: Vec<WebSurfaceHandle>,
    pub wiped: Vec<PartitionSpec>,
    pub failures: Vec<BackendOperation>,
    /// The address of the wallet that is open and signed in for the account of the epoch.
    pub wallet: Option<String>,
}

/// Who an account epoch belongs to. Epoch numbers start over with every run, so a number alone says
/// nothing about whose wallet session a directory holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WalletOwner {
    /// Nobody is signed in, or nobody says who is.
    Nobody,
    /// This account signed in during this run. Its wallet starts with nothing.
    SignedIn(AccountId),
    /// The stored sign-in of this very account was restored under the epoch. Its wallet goes on with
    /// the session it left under the same epoch.
    Restored(AccountId),
    /// Still the account the epoch belongs to already, for which its website answered with a session.
    /// This begins no epoch; [`ManagedWebSurfaceCarrier::open_wallet`] takes the session.
    Vouched(WebsiteSession),
}

impl WalletOwner {
    /// The account, if there is one.
    pub fn account(&self) -> Option<&AccountId> {
        match self {
            Self::Nobody => None,
            Self::SignedIn(account) | Self::Restored(account) => Some(account),
            Self::Vouched(session) => Some(&session.account),
        }
    }

    /// What the partitions of this owner under `epoch` begin with. Without an account nobody can take
    /// them up later. The name says which account it is only to who knows the account already.
    fn partition_prefix(&self, epoch: AccountEpoch) -> String {
        let partition = wallet_partition(epoch).name;
        match self.account() {
            None => format!("{partition}-"),
            Some(account) => {
                let digest = sha256(format!("codepuppy wallet owner\n{}", account.as_str()).as_bytes()).to_hex();
                format!("{partition}-{}-", digest.get(..SESSION_DIGITS).unwrap_or(&digest))
            }
        }
    }
}

#[derive(Clone, Debug)]
struct SurfaceEntry {
    policy: SurfacePolicy,
    view: Option<McpAppViewId>,
    bounds: Option<SurfaceBounds>,
    placement: SurfacePlacement,
    credits: u16,
}

#[derive(Debug)]
struct CarrierState {
    epoch: AccountEpoch,
    next_handle: u64,
    occlusion: OcclusionState,
    focused: Option<WebSurfaceHandle>,
    surfaces: BTreeMap<WebSurfaceHandle, SurfaceEntry>,
    /// Who the epoch belongs to.
    owner: WalletOwner,
    /// The wallet partition of the epoch, once its wallet was opened.
    wallet: Option<PartitionSpec>,
    /// The partition an earlier run left for the account of the epoch, once the disk was looked at. It
    /// ends with the epoch even if its wallet was never opened and its directory is gone by then: the web
    /// view keeps storage of its own for it.
    left: Option<PartitionSpec>,
    /// Wallet partitions of ended sessions that are not wiped yet. None is ever opened again.
    ended: BTreeSet<PartitionSpec>,
}

impl CarrierState {
    /// The partition the restored account left under this epoch, among the `stored` ones. Of several
    /// nobody can say which is the last, so there is none then.
    fn left_by_owner(&self, stored: &[PartitionSpec]) -> Option<PartitionSpec> {
        let WalletOwner::Restored(_) = self.owner else { return None };
        let prefix = self.owner.partition_prefix(self.epoch);
        let mut left = stored.iter().filter(|partition| {
            is_wallet_partition(partition) && partition.name.starts_with(&prefix) && !self.ended.contains(partition)
        });
        left.next().filter(|_| left.next().is_none()).cloned()
    }

    /// The partition the wallet of the current epoch is opened in: the one it has, the one its restored
    /// account left among the `stored` ones, or one with a name no session ever had.
    fn wallet_session(&self, stored: &[PartitionSpec]) -> Result<PartitionSpec, BackendFailure> {
        if let Some(known) = self.wallet.clone().or_else(|| self.left_by_owner(stored)) {
            return Ok(known);
        }
        let token = mint_token(&OsSecretSource).map_err(|_| BackendFailure)?;
        let session = token.expose_secret().get(..SESSION_DIGITS).ok_or(BackendFailure)?;
        Ok(PartitionSpec { name: format!("{}{session}", self.owner.partition_prefix(self.epoch)), persistent: true })
    }

    /// A surface that is open from now on, in no place yet.
    fn enter(&mut self, handle: WebSurfaceHandle, policy: SurfacePolicy, view: Option<McpAppViewId>) {
        let placement = SurfacePlacement::Detached;
        let entry = SurfaceEntry { policy, view, bounds: None, placement, credits: MCP_APP_CREDIT_WINDOW };
        self.surfaces.insert(handle, entry);
    }
}

/// Policy-enforcing carrier over a native web view backend.
pub struct ManagedWebSurfaceCarrier<B> {
    backend: B,
    wallet_origin: Option<WebOrigin>,
    /// Never held while the disk is used: who draws asks for it in every frame.
    state: Mutex<CarrierState>,
    /// Whose turn it is with the partitions on the disk: one wallet is opened at a time, and none while
    /// ended ones are wiped, so a wipe finds all that an opening left. Taken before the state, and never by
    /// the thread that draws.
    disk: Mutex<()>,
}

impl<B> std::fmt::Debug for ManagedWebSurfaceCarrier<B> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = self.lock();
        f.debug_struct("ManagedWebSurfaceCarrier")
            .field("wallet_origin", &self.wallet_origin)
            .field("epoch", &state.epoch)
            .field("surfaces", &state.surfaces.len())
            .finish()
    }
}

impl<B> ManagedWebSurfaceCarrier<B> {
    fn lock(&self) -> MutexGuard<'_, CarrierState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn turn_at_the_disk(&self) -> MutexGuard<'_, ()> {
        self.disk.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<B: NativeWebViewBackend> ManagedWebSurfaceCarrier<B> {
    pub fn new(backend: B, wallet_origin: Option<WebOrigin>, epoch: AccountEpoch) -> Self {
        Self {
            backend,
            wallet_origin,
            state: Mutex::new(CarrierState {
                epoch,
                next_handle: 0,
                occlusion: OcclusionState::Visible,
                focused: None,
                surfaces: BTreeMap::new(),
                owner: WalletOwner::Nobody,
                wallet: None,
                left: None,
                ended: BTreeSet::new(),
            }),
            disk: Mutex::default(),
        }
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }

    /// The policy of an open surface.
    pub fn policy(&self, handle: WebSurfaceHandle) -> Option<SurfacePolicy> {
        self.lock().surfaces.get(&handle).map(|entry| entry.policy.clone())
    }

    /// Opens a surface of `spec` for a request issued under `epoch`. That of a wallet waits for the disk, so
    /// never from a frame; any other is all in memory.
    pub fn open_surface(&self, spec: &SurfaceSpec, epoch: AccountEpoch) -> Result<WebSurfaceHandle, WebSurfaceError> {
        if matches!(spec, SurfaceSpec::WalletSession) {
            return self.open_partition(&self.turn_at_the_disk(), epoch, self.wallet_origin.as_ref());
        }
        let mut state = self.lock();
        let (handle, policy) = self.prepare(&mut state, spec, epoch, None, &[])?;
        self.backend.create(handle, &policy).map_err(|_| WebSurfaceError::Backend(BackendOperation::Create))?;
        let view = match spec {
            SurfaceSpec::McpAppSandbox(binding) => Some(binding.view.clone()),
            _ => None,
        };
        state.enter(handle, policy, view);
        Ok(handle)
    }

    /// Opens the page that draws formulas and diagrams, for the account that is there now: it closes with it.
    /// Waits for the disk and for the page, so never from a frame.
    pub fn open_drawing_page(&self) -> Result<WebSurfaceHandle, WebSurfaceError> {
        let epoch = self.lock().epoch;
        let handle = self.open_surface(&SurfaceSpec::DrawingPage, epoch)?;
        self.navigate(handle, &drawing_page_url()).inspect_err(|_| drop(self.close(handle)))?;
        Ok(handle)
    }

    /// Has the page of [`Self::open_drawing_page`] draw `drawing`, and waits for it no longer than `within`.
    pub fn draw(&self, handle: WebSurfaceHandle, drawing: &Drawing, within: Duration) -> Result<Drawn, DrawingFailure> {
        self.backend.draw(handle, drawing, within)
    }

    /// Opens the wallet at `url` with the `session` its website answered with for the account of `epoch`,
    /// and with nothing else of the desktop. The surface is pinned to the origin of `url`; a wallet that
    /// is open for the same account goes on in its partition with the new session. A session that comes
    /// after its epoch ended is dropped, also when that ends meanwhile, and one that cannot be kept or
    /// shown leaves no surface open. Waits for the disk, so never from a frame.
    pub fn open_wallet(
        &self,
        epoch: AccountEpoch,
        url: &str,
        session: WebsiteSession,
    ) -> Result<WebSurfaceHandle, WebSurfaceError> {
        let origin = WebOrigin::of_url(url).ok_or(WebSurfaceError::InvalidOrigin)?;
        let cookie = SessionCookie::new(origin.clone(), session.ticket, session.expires_at)?;
        let turn = self.turn_at_the_disk();
        let is_current = |state: &CarrierState| epoch == state.epoch && state.owner.account() == Some(&session.account);
        let reused = {
            let mut state = self.lock();
            if !is_current(&state) {
                return Err(WebSurfaceError::StaleAccountEpoch);
            }
            let wallet = NavigationScope::Origin(origin.clone());
            let is_wallet = |entry: &SurfaceEntry| entry.policy.profile == WebSurfaceProfile::WalletSession;
            let open: Vec<_> = state.surfaces.iter().filter(|(_, entry)| is_wallet(entry)).collect();
            let reused = open.iter().find(|(_, entry)| entry.policy.navigation == wallet).map(|(handle, _)| **handle);
            let others: Vec<_> =
                open.into_iter().map(|(handle, _)| *handle).filter(|open| Some(*open) != reused).collect();
            // Another website's wallet has no part in this session.
            others.into_iter().for_each(|other| drop(self.close_in(&mut state, other)));
            reused
        };
        let handle = match reused {
            Some(handle) => handle,
            None => self.open_partition(&turn, epoch, Some(&origin))?,
        };
        let failed = |operation| move |_: BackendFailure| WebSurfaceError::Backend(operation);
        let stored = self.backend.store_cookie(handle, &cookie).map_err(failed(BackendOperation::StoreCookie));
        let shown = stored.and_then(|()| self.backend.load(handle, url).map_err(failed(BackendOperation::Load)));
        let mut state = self.lock();
        if !is_current(&state) {
            // It closed with its epoch, and the wipe that is due then waits for this turn.
            return Err(WebSurfaceError::StaleAccountEpoch);
        }
        if let Err(refused) = shown {
            self.close_in(&mut state, handle).ok();
            return Err(refused);
        }
        Ok(handle)
    }

    /// Opens a surface in the partition the wallet of `epoch` has, pinned to `origin` and signed in with
    /// nothing. Whoever has the `turn` at the disk.
    fn open_partition(
        &self,
        _turn: &MutexGuard<'_, ()>,
        epoch: AccountEpoch,
        origin: Option<&WebOrigin>,
    ) -> Result<WebSurfaceHandle, WebSurfaceError> {
        let may_be_left = {
            let state = self.lock();
            epoch == state.epoch && state.wallet.is_none() && matches!(state.owner, WalletOwner::Restored(_))
        };
        let stored = if may_be_left { self.backend.stored_partitions().unwrap_or_default() } else { Vec::new() };
        let (handle, policy) = self.prepare(&mut self.lock(), &SurfaceSpec::WalletSession, epoch, origin, &stored)?;
        let created = self.backend.create(handle, &policy);
        let mut state = self.lock();
        created.map_err(|_| WebSurfaceError::Backend(BackendOperation::Create))?;
        // The epoch ended meanwhile, and what was made for it is wiped with the rest of it.
        if state.wallet.as_ref() != Some(&policy.partition) {
            self.backend.destroy(handle).ok();
            return Err(WebSurfaceError::StaleAccountEpoch);
        }
        state.enter(handle, policy, None);
        Ok(handle)
    }

    /// The handle and the policy of a new surface of `spec`, or why there is none. The partition of a wallet
    /// belongs to the epoch from here on, whatever becomes of the surface: it is one of the `stored` ones or
    /// new.
    fn prepare(
        &self,
        state: &mut CarrierState,
        spec: &SurfaceSpec,
        epoch: AccountEpoch,
        wallet_origin: Option<&WebOrigin>,
        stored: &[PartitionSpec],
    ) -> Result<(WebSurfaceHandle, SurfacePolicy), WebSurfaceError> {
        if epoch != state.epoch {
            return Err(WebSurfaceError::StaleAccountEpoch);
        }
        if let SurfaceSpec::McpAppSandbox(binding) = spec {
            let in_use = state.surfaces.values().any(|entry| {
                entry.view.as_ref() == Some(&binding.view)
                    || entry.policy.partition.name == format!("mcp-app-{}", binding.origin_id)
                    || matches!(&entry.policy.network, NetworkAccess::LoopbackProxy { token, .. }
                        if constant_time_eq(token.expose_secret().as_bytes(), binding.proxy_token.expose_secret().as_bytes()))
            });
            if in_use {
                return Err(WebSurfaceError::McpBindingInUse);
            }
        }
        if !self.backend.draws(spec.profile()) {
            return Err(WebSurfaceError::Unavailable(spec.profile()));
        }
        let handle = WebSurfaceHandle(state.next_handle.saturating_add(1));
        let mut policy = policy_for(spec, epoch, handle, wallet_origin)?;
        if policy.partition.persistent {
            let partition = state.wallet_session(stored);
            policy.partition = partition.map_err(|_| WebSurfaceError::Backend(BackendOperation::Create))?;
            state.wallet = Some(policy.partition.clone());
        }
        state.next_handle = handle.0;
        Ok((handle, policy))
    }

    /// Loads `url` as the top-level document, refusing anything outside the profile's scope.
    pub fn navigate(&self, handle: WebSurfaceHandle, url: &str) -> Result<(), WebSurfaceError> {
        let policy = self.policy(handle).ok_or(WebSurfaceError::AlreadyClosed)?;
        if !policy.admits_navigation(url) {
            return Err(WebSurfaceError::NavigationRefused(policy.profile));
        }
        self.backend.load(handle, url).map_err(|_| WebSurfaceError::Backend(BackendOperation::Load))
    }

    /// Begins `epoch`, which belongs to `owner`: closes every surface of the epoch before it, so that no
    /// page, application or capture of the earlier account stays, and ends its wallet session, whose
    /// partition nothing opens again. Uses no disk, so the thread that draws may call it;
    /// [`Self::wipe_ended_wallets`] removes what is there.
    pub fn begin_account_epoch(&self, epoch: AccountEpoch, owner: WalletOwner) -> EpochWipeReport {
        let mut state = self.lock();
        let mut report = EpochWipeReport::default();
        // A session handed over late says nothing about whose epoch it is now.
        if matches!(owner, WalletOwner::Vouched(_)) || (epoch, &owner) == (state.epoch, &state.owner) {
            return report;
        }
        state.epoch = epoch;
        state.owner = owner;
        let ended = [state.wallet.take(), state.left.take()];
        state.ended.extend(ended.into_iter().flatten());
        state.focused = None;
        for (handle, _) in std::mem::take(&mut state.surfaces) {
            if self.backend.destroy(handle).is_err() {
                report.failures.push(BackendOperation::Destroy);
            }
            report.closed.push(handle);
        }
        report
    }

    /// Removes the storage of every ended wallet session from the disk, whichever run left it: all but
    /// what the current epoch has open, or its restored account may still open. What cannot be removed
    /// is tried again by the next call. Waits for the disk, so never from a frame; what else the
    /// carrier is asked meanwhile does not wait for it.
    pub fn wipe_ended_wallets(&self) -> EpochWipeReport {
        let _turn = self.turn_at_the_disk();
        let mut report = EpochWipeReport::default();
        let stored = self.backend.stored_partitions().unwrap_or_else(|BackendFailure| {
            report.failures.push(BackendOperation::WipePartition);
            Vec::new()
        });
        let ended = {
            let mut state = self.lock();
            let kept = state.wallet.clone().or_else(|| state.left_by_owner(&stored));
            if state.wallet.is_none() && kept.is_some() {
                state.left = kept.clone();
            }
            let left = stored.into_iter().filter(|found| is_wallet_partition(found) && Some(found) != kept.as_ref());
            state.ended.extend(left);
            state.ended.clone()
        };
        for partition in ended {
            if self.backend.wipe_partition(&partition).is_ok() {
                self.lock().ended.remove(&partition);
                report.wiped.push(epoch_partition(&partition.name));
            } else {
                report.failures.push(BackendOperation::WipePartition);
            }
        }
        if self.backend.wipe_unnamed().is_err() {
            report.failures.push(BackendOperation::WipePartition);
        }
        report
    }

    fn close_in(&self, state: &mut CarrierState, handle: WebSurfaceHandle) -> Result<(), WebSurfaceError> {
        state.surfaces.remove(&handle).ok_or(WebSurfaceError::AlreadyClosed)?;
        if state.focused == Some(handle) {
            state.focused = None;
        }
        self.backend.destroy(handle).map_err(|_| WebSurfaceError::Backend(BackendOperation::Destroy))
    }

    /// Sets where a surface sits in its window; `None` while it has no layout.
    pub fn set_bounds(&self, handle: WebSurfaceHandle, bounds: Option<SurfaceBounds>) -> Result<(), WebSurfaceError> {
        let mut state = self.lock();
        let entry = state.surfaces.get_mut(&handle).ok_or(WebSurfaceError::AlreadyClosed)?;
        entry.bounds = bounds;
        self.reconcile(&mut state, handle)
    }

    /// Has an open surface drawn in `container` while it is placed, from the thread that draws. Its bounds
    /// there are the container's: the shell moves and clips that with its page.
    pub fn host(&self, handle: WebSurfaceHandle, container: &dyn ViewContainer) -> Result<(), WebSurfaceError> {
        if !self.lock().surfaces.contains_key(&handle) {
            return Err(WebSurfaceError::AlreadyClosed);
        }
        self.backend.host(handle, container);
        Ok(())
    }

    /// Gives keyboard focus to a surface; it is restored after an occlusion ends.
    pub fn focus(&self, handle: WebSurfaceHandle) -> Result<(), WebSurfaceError> {
        let mut state = self.lock();
        if !state.surfaces.get(&handle).ok_or(WebSurfaceError::AlreadyClosed)?.policy.on_screen {
            return Err(WebSurfaceError::WrongProfile(WebSurfaceProfile::OffscreenHtmlCapture));
        }
        let previous = state.focused.replace(handle);
        if let Some(previous) = previous.filter(|previous| *previous != handle) {
            self.reconcile(&mut state, previous)?;
        }
        self.reconcile(&mut state, handle)
    }

    /// Applies the window region's occlusion to every on-screen surface at once.
    pub fn set_occlusion(&self, occlusion: OcclusionState) -> Result<(), WebSurfaceError> {
        let mut state = self.lock();
        state.occlusion = occlusion;
        let handles: Vec<WebSurfaceHandle> = state.surfaces.keys().copied().collect();
        let mut first_error = None;
        for handle in handles {
            if let Err(error) = self.reconcile(&mut state, handle) {
                first_error.get_or_insert(error);
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    /// The placement last applied to a surface.
    pub fn placement(&self, handle: WebSurfaceHandle) -> Option<SurfacePlacement> {
        self.lock().surfaces.get(&handle).map(|entry| entry.placement)
    }

    fn reconcile(&self, state: &mut CarrierState, handle: WebSurfaceHandle) -> Result<(), WebSurfaceError> {
        let visible = state.occlusion == OcclusionState::Visible;
        let focused = state.focused == Some(handle);
        let Some(entry) = state.surfaces.get_mut(&handle) else {
            return Ok(());
        };
        let desired = match entry.bounds {
            Some(bounds) if visible && entry.policy.on_screen && bounds.width > 0 && bounds.height > 0 => {
                SurfacePlacement::Attached { bounds, focused }
            }
            _ => SurfacePlacement::Detached,
        };
        if desired == entry.placement {
            return Ok(());
        }
        self.backend.place(handle, desired).map_err(|_| WebSurfaceError::Backend(BackendOperation::Place))?;
        entry.placement = desired;
        Ok(())
    }

    /// Shows the document of a preview at `zoom`.
    pub fn zoom(&self, handle: WebSurfaceHandle, zoom: PageZoom) -> Result<(), WebSurfaceError> {
        self.with_preview(handle, |backend| backend.zoom(handle, zoom))
    }

    /// Plays the recording or film a preview has laid out from `seconds` on.
    pub fn play_from(&self, handle: WebSurfaceHandle, seconds: u32) -> Result<(), WebSurfaceError> {
        self.with_preview(handle, |backend| backend.play_from(handle, seconds))
    }

    fn with_preview(&self, handle: WebSurfaceHandle, act: impl FnOnce(&B)) -> Result<(), WebSurfaceError> {
        let state = self.lock();
        let entry = state.surfaces.get(&handle).ok_or(WebSurfaceError::AlreadyClosed)?;
        if entry.policy.profile != WebSurfaceProfile::HtmlPreviewSandbox {
            return Err(WebSurfaceError::WrongProfile(entry.policy.profile));
        }
        act(&self.backend);
        Ok(())
    }

    /// Gives the MCP App of `handle` a message of the host, as JSON.
    pub fn send_app_message(&self, handle: WebSurfaceHandle, message: &str) -> Result<(), WebSurfaceError> {
        let state = self.lock();
        let entry = state.surfaces.get(&handle).ok_or(WebSurfaceError::AlreadyClosed)?;
        if entry.policy.profile != WebSurfaceProfile::McpAppSandbox {
            return Err(WebSurfaceError::WrongProfile(entry.policy.profile));
        }
        self.backend.tell_app(handle, Some(message), false);
        Ok(())
    }

    /// Accepts one message from an MCP App; a message without a credit is a protocol violation.
    pub fn accept_app_message(&self, handle: WebSurfaceHandle) -> Result<(), WebSurfaceError> {
        let mut state = self.lock();
        let entry = state.surfaces.get_mut(&handle).ok_or(WebSurfaceError::AlreadyClosed)?;
        if entry.policy.profile != WebSurfaceProfile::McpAppSandbox {
            return Err(WebSurfaceError::WrongProfile(entry.policy.profile));
        }
        entry.credits = entry.credits.checked_sub(1).ok_or(WebSurfaceError::CreditExhausted)?;
        Ok(())
    }

    /// Returns one credit after the host handled a message; never exceeds the window.
    pub fn return_app_credit(&self, handle: WebSurfaceHandle) -> Result<u16, WebSurfaceError> {
        let mut state = self.lock();
        let entry = state.surfaces.get_mut(&handle).ok_or(WebSurfaceError::AlreadyClosed)?;
        if entry.policy.profile != WebSurfaceProfile::McpAppSandbox {
            return Err(WebSurfaceError::WrongProfile(entry.policy.profile));
        }
        if entry.credits < MCP_APP_CREDIT_WINDOW {
            entry.credits += 1;
            self.backend.tell_app(handle, None, true);
        }
        Ok(entry.credits)
    }
}

impl<B: NativeWebViewBackend> WebSurfaceCarrier for ManagedWebSurfaceCarrier<B> {
    fn open(&self, request: &WebSurfaceRequest) -> Result<WebSurfaceHandle, WebSurfaceError> {
        let spec = match request.profile {
            WebSurfaceProfile::WalletSession => SurfaceSpec::WalletSession,
            WebSurfaceProfile::HtmlPreviewSandbox => SurfaceSpec::HtmlPreviewSandbox,
            profile @ (WebSurfaceProfile::McpAppSandbox | WebSurfaceProfile::OffscreenHtmlCapture) => {
                return Err(WebSurfaceError::SpecRequired(profile));
            }
        };
        self.open_surface(&spec, request.account_epoch)
    }

    fn close(&self, handle: WebSurfaceHandle) -> Result<(), WebSurfaceError> {
        self.close_in(&mut self.lock(), handle)
    }
}

/// Host of every document URL of the HTML preview scheme.
const DOCUMENT_HOST: &str = "document";

/// Where the page that lays out Office documents has its files, below [`DOCUMENT_HOST`]. The page asks for
/// them, and for the document, by these very names (`packages/ext/office-page/wire.ts`).
const OFFICE_PAGE: &str = "__codepuppy_office__";
/// The same for the page that plays recordings (`web_surface/media_page/`).
const MEDIA_PAGE: &str = "__codepuppy_media__";

/// The URL a preview sandbox loads the verified HTML document with `digest` from.
pub fn preview_document_url(digest: &Sha256Digest) -> String {
    preview_page_url(digest, None)
}

/// The URL a preview sandbox loads for the verified document with `digest`: the document itself or, for an
/// Office document or a recording, the page of the application that shows it.
pub fn preview_page_url(digest: &Sha256Digest, format: Option<PageFormat>) -> String {
    let digest = encode_hex(digest.as_bytes());
    let root = format!("{HTML_PREVIEW_SCHEME}://{DOCUMENT_HOST}");
    match format {
        None => format!("{root}/{digest}"),
        Some(PageFormat::Office(OfficeFormat::Pdf)) => format!("{root}/{digest}.pdf"),
        Some(PageFormat::Office(office)) => {
            format!("{root}/{OFFICE_PAGE}/host.html?kind={}&document={digest}", office.name())
        }
        Some(PageFormat::Media(media)) => {
            format!("{root}/{MEDIA_PAGE}/page.html?kind={}&document={digest}", media.name())
        }
    }
}

/// The page that draws formulas and diagrams.
fn drawing_page_url() -> String {
    partitioned::page_file_url(drawing::DRAWING_PAGE, drawing::DRAWING_PAGE_FILE)
}

/// The document `url` asks for and what it is, for the backend that answers the scheme: it serves exactly
/// the bytes the preview domain still holds under this digest and nothing else.
pub fn previewed_document(url: &str) -> Option<(Sha256Digest, Option<PageFormat>)> {
    let named = url.rsplit(['/', '=']).next()?;
    let digest: [u8; 32] = decode_hex(named.strip_suffix(".pdf").unwrap_or(named))?.try_into().ok()?;
    let digest = Sha256Digest::from_bytes(digest);
    let mut formats = std::iter::once(None).chain(PageFormat::all().map(Some));
    formats.find(|format| preview_page_url(&digest, *format) == url).map(|format| (digest, format))
}

#[derive(Clone, Debug)]
struct ShownPreview {
    handle: WebSurfaceHandle,
    target: NativeTarget,
    zoom: PageZoom,
    fence: EpochFence,
}

/// Holds each window's native preview view to what the preview domain says about it: at most one view
/// per window, showing the placed target under the identity it was authorised for. A view that is only
/// covered stays loaded, detached from its window, and comes back with its focus; one whose entry was
/// refused, replaced or closed is destroyed, and so is that of a closed window.
#[derive(Debug)]
pub struct PreviewSurfaces<B> {
    carrier: Arc<ManagedWebSurfaceCarrier<B>>,
    shown: Mutex<BTreeMap<WindowId, ShownPreview>>,
}

impl<B: NativeWebViewBackend> PreviewSurfaces<B> {
    pub fn new(carrier: Arc<ManagedWebSurfaceCarrier<B>>) -> Self {
        Self { carrier, shown: Mutex::default() }
    }

    /// Brings the view of `window` to `view`, the domain's word after a command that told to show or
    /// hide it. Asking again changes nothing. `binding` names the proxy and origins of an MCP
    /// application view; without one the view is not opened.
    pub fn follow(
        &self,
        window: WindowId,
        view: &NativeView,
        binding: impl FnOnce(&McpAppViewId) -> Option<McpAppBinding>,
    ) -> Result<Option<WebSurfaceHandle>, WebSurfaceError> {
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        let wanted = view.placement.as_ref();
        // The carrier closes every surface of an account that is left on its own.
        let stays = |old: &ShownPreview| {
            wanted.is_some_and(|wanted| wanted.target == old.target && wanted.fence == old.fence)
                && self.carrier.policy(old.handle).is_some()
        };
        if shown.get(&window).is_some_and(|old| !stays(old))
            && let Some(old) = shown.remove(&window)
        {
            self.carrier.close(old.handle).or_else(|error| match error {
                WebSurfaceError::AlreadyClosed => Ok(()),
                error => Err(error),
            })?;
        }
        let Some(wanted) = wanted else { return Ok(None) };
        let handle = match shown.get(&window) {
            Some(open) => open.handle,
            None if !view.is_visible() => return Ok(None),
            None => {
                let (target, fence) = (wanted.target.clone(), wanted.fence.clone());
                let handle = self.open(&target, &fence, binding)?;
                shown.insert(window, ShownPreview { handle, target, zoom: PageZoom::default(), fence });
                handle
            }
        };
        let bounds = view.is_visible().then_some(SurfaceBounds {
            x: wanted.bounds.x,
            y: wanted.bounds.y,
            width: wanted.bounds.width,
            height: wanted.bounds.height,
        });
        self.carrier.set_bounds(handle, bounds)?;
        if let Some(open) = shown.get_mut(&window).filter(|open| open.zoom != wanted.zoom) {
            self.carrier.zoom(handle, wanted.zoom)?;
            open.zoom = wanted.zoom;
        }
        Ok(Some(handle))
    }

    /// The window the view `handle` is in, and the document it shows there.
    pub fn document_in(&self, handle: WebSurfaceHandle) -> Option<(WindowId, Sha256Digest)> {
        let shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        shown.iter().find(|(_, shown)| shown.handle == handle).and_then(|(window, shown)| match &shown.target {
            NativeTarget::Document { digest, .. } => Some((*window, *digest)),
            NativeTarget::McpApp { .. } => None,
        })
    }

    /// The application the view `handle` shows, if a window has it.
    pub fn app_in(&self, handle: WebSurfaceHandle) -> Option<McpAppViewId> {
        let shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        shown.values().find(|shown| shown.handle == handle).and_then(|shown| match &shown.target {
            NativeTarget::McpApp { view_id } => Some(view_id.clone()),
            NativeTarget::Document { .. } => None,
        })
    }

    /// Where the application `view` is shown.
    pub fn surface_of(&self, view: &McpAppViewId) -> Option<WebSurfaceHandle> {
        let shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        let is_it =
            |shown: &&ShownPreview| matches!(&shown.target, NativeTarget::McpApp { view_id } if view_id == view);
        shown.values().find(is_it).map(|shown| shown.handle)
    }

    /// The view of `window`, if it has one.
    pub fn shown_in(&self, window: WindowId) -> Option<WebSurfaceHandle> {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner).get(&window).map(|shown| shown.handle)
    }

    /// Plays what the view of `window` has laid out from `seconds` on, if it has one.
    pub fn play_from(&self, window: WindowId, seconds: u32) -> Result<(), WebSurfaceError> {
        self.shown_in(window).map_or(Ok(()), |view| self.carrier.play_from(view, seconds))
    }

    /// Brings the view of every window to what its pane in `panes` says, as [`Self::follow`] does. The
    /// views nobody wants any more go first, those of closed windows among them, so an application that
    /// moved to another window is free there. A view that cannot be shown is named with its window; the
    /// others are not held up by it.
    pub fn follow_panes(
        &self,
        panes: &Snapshot,
        binding: impl Fn(&McpAppViewId) -> Option<McpAppBinding>,
    ) -> Vec<(WindowId, WebSurfaceError)> {
        let nothing = NativeView { placement: None, occlusion: OcclusionState::Visible };
        let of = |window: WindowId| panes.panes.iter().find(|pane| pane.window == window).map(|pane| &pane.native);
        let mut failed = Vec::new();
        let mut follow = |window, view: &NativeView| {
            failed.extend(self.follow(window, view, &binding).err().map(|error| (window, error)));
        };
        let left: Vec<WindowId> = {
            let shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
            let is_left = |old: &ShownPreview, view: Option<&NativeView>| {
                let wanted = view.and_then(|view| view.placement.as_ref());
                wanted.is_none_or(|wanted| wanted.target != old.target || wanted.fence != old.fence)
            };
            shown.iter().filter(|(window, old)| is_left(old, of(**window))).map(|(window, _)| *window).collect()
        };
        left.into_iter().for_each(|window| follow(window, &nothing));
        panes.panes.iter().for_each(|pane| follow(pane.window, &pane.native));
        failed
    }

    fn open(
        &self,
        target: &NativeTarget,
        fence: &EpochFence,
        binding: impl FnOnce(&McpAppViewId) -> Option<McpAppBinding>,
    ) -> Result<WebSurfaceHandle, WebSurfaceError> {
        let (spec, url) = match target {
            NativeTarget::Document { digest, format, .. } => {
                (SurfaceSpec::of_document(*format), preview_page_url(digest, *format))
            }
            NativeTarget::McpApp { view_id } => {
                let bound = binding(view_id).filter(|bound| bound.view == *view_id);
                let bound = bound.ok_or(WebSurfaceError::InvalidMcpBinding)?;
                let url = format!("{MCP_APP_SCHEME}://shell-{}/", bound.origin_id);
                (SurfaceSpec::McpAppSandbox(bound), url)
            }
        };
        let handle = self.carrier.open_surface(&spec, fence.account_epoch)?;
        if let Err(error) = self.carrier.navigate(handle, &url) {
            // A view without its document is not left behind; why it has none is what matters.
            self.carrier.close(handle).ok();
            return Err(error);
        }
        Ok(handle)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::{EngineGeneration, MessageId, PartId, PreviewResourceRef, SurfaceMode};
    use codepuppy_preview::{ActiveNativePlacement, NativeBounds};

    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Call {
        Create(WebSurfaceHandle, String),
        Load(WebSurfaceHandle, String),
        Place(WebSurfaceHandle, SurfacePlacement),
        Destroy(WebSurfaceHandle),
        Wipe(String),
        PlayFrom(WebSurfaceHandle, u32),
    }

    #[derive(Debug, Default)]
    struct Recording {
        calls: Mutex<Vec<Call>>,
        fail_wipe: Mutex<bool>,
        /// What this system cannot show.
        lacks: Mutex<Option<WebSurfaceProfile>>,
    }

    impl Recording {
        fn take(&self) -> Vec<Call> {
            std::mem::take(&mut *self.calls.lock().unwrap())
        }

        fn push(&self, call: Call) {
            self.calls.lock().unwrap().push(call);
        }
    }

    impl NativeWebViewBackend for Recording {
        fn draws(&self, profile: WebSurfaceProfile) -> bool {
            *self.lacks.lock().unwrap() != Some(profile)
        }
        fn create(&self, handle: WebSurfaceHandle, policy: &SurfacePolicy) -> Result<(), BackendFailure> {
            self.push(Call::Create(handle, policy.partition.name.clone()));
            Ok(())
        }
        fn load(&self, handle: WebSurfaceHandle, url: &str) -> Result<(), BackendFailure> {
            self.push(Call::Load(handle, String::from(url)));
            Ok(())
        }
        fn place(&self, handle: WebSurfaceHandle, placement: SurfacePlacement) -> Result<(), BackendFailure> {
            self.push(Call::Place(handle, placement));
            Ok(())
        }
        fn destroy(&self, handle: WebSurfaceHandle) -> Result<(), BackendFailure> {
            self.push(Call::Destroy(handle));
            Ok(())
        }
        fn wipe_partition(&self, partition: &PartitionSpec) -> Result<(), BackendFailure> {
            self.push(Call::Wipe(partition.name.clone()));
            if *self.fail_wipe.lock().unwrap() { Err(BackendFailure) } else { Ok(()) }
        }
        fn play_from(&self, handle: WebSurfaceHandle, seconds: u32) {
            self.push(Call::PlayFrom(handle, seconds));
        }
    }

    const TOKEN: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

    fn carrier() -> ManagedWebSurfaceCarrier<Recording> {
        ManagedWebSurfaceCarrier::new(
            Recording::default(),
            Some(WebOrigin::parse("https://wallet.example.com").unwrap()),
            AccountEpoch::new(1),
        )
    }

    fn binding(view: &str, origin_id: &str, token: &str) -> McpAppBinding {
        McpAppBinding {
            view: McpAppViewId::new(view).unwrap(),
            origin_id: String::from(origin_id),
            proxy_port: 47011,
            proxy_token: Redacted::new(String::from(token)),
            connect_origins: vec![String::from("https://api.example.com"), String::from("http://insecure.example.com")],
            resource_origins: vec![String::from("https://cdn.example.com/")],
            document: Arc::from(*b"<p>app"),
            proxy: None,
        }
    }

    /// An older system has no storage or proxy of its own for a page. Such a page is refused by name, and
    /// nothing of it is begun; the others open.
    #[test]
    fn a_page_the_system_cannot_show_is_not_opened() {
        let carrier = carrier();
        *carrier.backend().lacks.lock().unwrap() = Some(WebSurfaceProfile::WalletSession);
        let epoch = AccountEpoch::new(1);
        let refused = Err(WebSurfaceError::Unavailable(WebSurfaceProfile::WalletSession));
        assert_eq!(carrier.open_surface(&SurfaceSpec::WalletSession, epoch), refused);
        assert_eq!(carrier.backend().take(), []);
        carrier.open_surface(&SurfaceSpec::HtmlPreviewSandbox, epoch).unwrap();
    }

    #[test]
    fn unavailable_carrier_refuses_every_profile_by_name() {
        let carrier = UnavailableWebSurfaces;
        for profile in WebSurfaceProfile::ALL {
            let request = WebSurfaceRequest { profile, account_epoch: AccountEpoch::new(1), view: None };
            assert_eq!(carrier.open(&request), Err(WebSurfaceError::Unavailable(profile)));
        }
    }

    #[test]
    fn wallet_origins_are_https_or_an_explicit_loopback_dev_host() {
        assert_eq!(WebOrigin::parse("https://Wallet.Example.com/").unwrap().serialize(), "https://wallet.example.com");
        assert_eq!(WebOrigin::parse("http://127.0.0.1:5173").unwrap().serialize(), "http://127.0.0.1:5173");
        assert_eq!(WebOrigin::parse("http://[::1]:8080").unwrap().serialize(), "http://[::1]:8080");
        for bad in [
            "http://wallet.example.com",
            "https://wallet.example.com/pay",
            "https://user@wallet.example.com",
            "file:///etc/passwd",
            "javascript://x",
            "wallet.example.com",
        ] {
            assert_eq!(WebOrigin::parse(bad), Err(WebSurfaceError::InvalidOrigin), "{bad}");
        }
    }

    #[test]
    fn wallet_sessions_lock_navigation_to_the_pinned_origin_over_https() {
        let carrier = carrier();
        let request = WebSurfaceRequest {
            profile: WebSurfaceProfile::WalletSession,
            account_epoch: AccountEpoch::new(1),
            view: None,
        };
        let handle = carrier.open(&request).unwrap();
        let policy = carrier.policy(handle).unwrap();
        assert!(policy.partition.name.starts_with("wallet-epoch-1-") && policy.partition.persistent, "{policy:?}");
        assert!(policy.credentials && !policy.file_urls);
        carrier.navigate(handle, "https://wallet.example.com/checkout?plan=pro").unwrap();
        for refused in [
            "http://wallet.example.com/checkout",
            "https://evil.example.com/",
            "https://wallet.example.com.evil.com/",
            "https://wallet.example.com:8443/",
            "https://attacker@wallet.example.com/",
            "file:///Users/a/.ssh/id_rsa",
            "data:text/html,x",
        ] {
            assert_eq!(
                carrier.navigate(handle, refused),
                Err(WebSurfaceError::NavigationRefused(WebSurfaceProfile::WalletSession)),
                "{refused}"
            );
        }
        let stale = WebSurfaceRequest { account_epoch: AccountEpoch::new(0), ..request.clone() };
        assert_eq!(carrier.open(&stale), Err(WebSurfaceError::StaleAccountEpoch));
        let unconfigured = ManagedWebSurfaceCarrier::new(Recording::default(), None, AccountEpoch::new(1));
        assert_eq!(unconfigured.open(&request), Err(WebSurfaceError::NoWalletOrigin));
    }

    #[test]
    fn an_account_epoch_switch_closes_every_earlier_surface_at_once_and_wipes_the_wallet_afterwards() {
        let carrier = carrier();
        let wallet = carrier.open_surface(&SurfaceSpec::WalletSession, AccountEpoch::new(1)).unwrap();
        let storage = carrier.policy(wallet).unwrap().partition;
        let preview = carrier.open_surface(&SurfaceSpec::HtmlPreviewSandbox, AccountEpoch::new(1)).unwrap();
        let app = SurfaceSpec::McpAppSandbox(binding("view-1", "a1", TOKEN));
        let app = carrier.open_surface(&app, AccountEpoch::new(1)).unwrap();
        let capture = OffscreenCaptureSpec {
            css_width: 800,
            css_height: 600,
            device_scale_factor_percent: 100,
            timeout_ms: 1_000,
        };
        let capture = carrier.open_surface(&SurfaceSpec::OffscreenHtmlCapture(capture), AccountEpoch::new(1)).unwrap();
        let closed_earlier = carrier.open_surface(&SurfaceSpec::WalletSession, AccountEpoch::new(1)).unwrap();
        assert_eq!(carrier.policy(closed_earlier).unwrap().partition, storage, "one session of one account");
        carrier.close(closed_earlier).unwrap();
        carrier.backend().take();

        let report = carrier.begin_account_epoch(AccountEpoch::new(2), WalletOwner::Nobody);
        let of_the_account = [wallet, preview, app, capture];
        assert_eq!(report, EpochWipeReport { closed: of_the_account.to_vec(), ..EpochWipeReport::default() });
        assert_eq!(carrier.backend().take(), of_the_account.map(Call::Destroy), "the storage is not touched here");
        assert_eq!(carrier.navigate(wallet, "https://wallet.example.com/"), Err(WebSurfaceError::AlreadyClosed));
        assert!(of_the_account.iter().all(|handle| carrier.policy(*handle).is_none()), "nothing of it stays");
        assert_eq!(
            carrier.open_surface(&SurfaceSpec::WalletSession, AccountEpoch::new(1)),
            Err(WebSurfaceError::StaleAccountEpoch)
        );
        let fresh = carrier.open_surface(&SurfaceSpec::WalletSession, AccountEpoch::new(2)).unwrap();
        let fresh = carrier.policy(fresh).unwrap().partition;
        assert!(fresh.name.starts_with("wallet-epoch-2-") && fresh.persistent, "{fresh:?}");
        carrier.backend().take();

        let report = carrier.wipe_ended_wallets();
        assert_eq!(
            report,
            EpochWipeReport { wiped: vec![wallet_partition(AccountEpoch::new(1))], ..EpochWipeReport::default() }
        );
        assert_eq!(carrier.backend().take(), [Call::Wipe(storage.name)], "what is open now stays");
        assert_eq!(carrier.wipe_ended_wallets(), EpochWipeReport::default(), "it is wiped once");
    }

    #[test]
    fn a_failed_wipe_is_reported_and_retried_on_the_next_change() {
        let carrier = carrier();
        carrier.open_surface(&SurfaceSpec::WalletSession, AccountEpoch::new(1)).unwrap();
        *carrier.backend().fail_wipe.lock().unwrap() = true;
        carrier.begin_account_epoch(AccountEpoch::new(2), WalletOwner::Nobody);
        let report = carrier.wipe_ended_wallets();
        assert_eq!(report.failures, vec![BackendOperation::WipePartition]);
        assert!(report.wiped.is_empty());
        *carrier.backend().fail_wipe.lock().unwrap() = false;
        carrier.begin_account_epoch(AccountEpoch::new(3), WalletOwner::Nobody);
        let retry = carrier.wipe_ended_wallets();
        assert_eq!((retry.wiped, retry.failures), (vec![wallet_partition(AccountEpoch::new(1))], Vec::new()));
    }

    #[test]
    fn mcp_app_views_bind_a_private_proxy_and_dual_frame_csp() {
        let carrier = carrier();
        let handle = carrier
            .open_surface(&SurfaceSpec::McpAppSandbox(binding("view-1", "a1", TOKEN)), AccountEpoch::new(1))
            .unwrap();
        let policy = carrier.policy(handle).unwrap();
        assert_eq!(policy.partition, PartitionSpec { name: String::from("mcp-app-a1"), persistent: false });
        assert_eq!(
            policy.network,
            NetworkAccess::LoopbackProxy { port: 47011, token: Redacted::new(String::from(TOKEN)), server: None }
        );
        assert!(!policy.credentials);
        let shell = policy.document_csp.unwrap();
        assert!(shell.contains("frame-src codepuppy-mcp-app://app-a1;"), "{shell}");
        assert!(
            shell.contains("connect-src 'none'")
                && shell.contains("object-src 'none'")
                && shell.contains("base-uri 'none'")
        );
        let frame = policy.frame_csp.unwrap();
        assert!(frame.contains("connect-src https://api.example.com;"), "{frame}");
        assert!(frame.contains("img-src 'self' data: blob: https://cdn.example.com;"), "{frame}");
        assert!(!frame.contains("insecure"), "{frame}");
        assert!(
            frame.contains("frame-src 'none'")
                && frame.contains("object-src 'none'")
                && frame.contains("base-uri 'none'")
        );
        assert_eq!(policy.rejected_origins, 1);
        carrier.navigate(handle, "codepuppy-mcp-app://shell-a1/index.html").unwrap();
        for refused in ["codepuppy-mcp-app://app-a1/", "codepuppy-mcp-app://shell-b2/", "https://api.example.com/"] {
            assert_eq!(
                carrier.navigate(handle, refused),
                Err(WebSurfaceError::NavigationRefused(WebSurfaceProfile::McpAppSandbox))
            );
        }
        let shown = format!("{policy_network:?}", policy_network = carrier.policy(handle).unwrap().network);
        assert!(!shown.contains(TOKEN), "{shown}");
    }

    #[test]
    fn mcp_app_bindings_are_unique_per_view_origin_and_token_and_validated() {
        let carrier = carrier();
        carrier
            .open_surface(&SurfaceSpec::McpAppSandbox(binding("view-1", "a1", TOKEN)), AccountEpoch::new(1))
            .unwrap();
        let other_token = "ffeeddccbbaa99887766554433221100ffeeddccbbaa99887766554433221100";
        for duplicate in
            [binding("view-1", "b2", other_token), binding("view-2", "a1", other_token), binding("view-2", "b2", TOKEN)]
        {
            assert_eq!(
                carrier.open_surface(&SurfaceSpec::McpAppSandbox(duplicate), AccountEpoch::new(1)),
                Err(WebSurfaceError::McpBindingInUse)
            );
        }
        for invalid in [
            binding("view-3", "C3", other_token),
            binding("view-3", "c3", "short"),
            McpAppBinding { proxy_port: 0, ..binding("view-3", "c3", other_token) },
        ] {
            assert_eq!(
                carrier.open_surface(&SurfaceSpec::McpAppSandbox(invalid), AccountEpoch::new(1)),
                Err(WebSurfaceError::InvalidMcpBinding)
            );
        }
        assert_eq!(
            carrier.open(&WebSurfaceRequest {
                profile: WebSurfaceProfile::McpAppSandbox,
                account_epoch: AccountEpoch::new(1),
                view: None
            }),
            Err(WebSurfaceError::SpecRequired(WebSurfaceProfile::McpAppSandbox))
        );
    }

    #[test]
    fn mcp_app_origins_keep_only_exact_public_https_origins() {
        let declared: Vec<String> = [
            "https://api.example.com",
            "https://api.example.com/",
            "https://API.example.com:8443",
            "https://*.example.com",
            "https://api.example.com/path",
            "https://localhost",
            "https://printer.local",
            "https://metadata.internal",
            "https://169.254.169.254",
            "https://10.0.0.1",
            "https://intranet",
            "http://api.example.com",
            "https://user@api.example.com",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let (origins, rejected) = validate_mcp_app_origins(&declared);
        assert_eq!(
            origins,
            vec![String::from("https://api.example.com"), String::from("https://api.example.com:8443")]
        );
        assert_eq!(rejected, 10);
    }

    #[test]
    fn mcp_apps_forward_one_message_per_credit() {
        let carrier = carrier();
        let handle = carrier
            .open_surface(&SurfaceSpec::McpAppSandbox(binding("view-1", "a1", TOKEN)), AccountEpoch::new(1))
            .unwrap();
        carrier.accept_app_message(handle).unwrap();
        assert_eq!(carrier.accept_app_message(handle), Err(WebSurfaceError::CreditExhausted));
        assert_eq!(carrier.return_app_credit(handle), Ok(1));
        assert_eq!(carrier.return_app_credit(handle), Ok(MCP_APP_CREDIT_WINDOW), "never above the window");
        carrier.accept_app_message(handle).unwrap();
        let preview = carrier.open_surface(&SurfaceSpec::HtmlPreviewSandbox, AccountEpoch::new(1)).unwrap();
        assert_eq!(
            carrier.accept_app_message(preview),
            Err(WebSurfaceError::WrongProfile(WebSurfaceProfile::HtmlPreviewSandbox))
        );
    }

    #[test]
    fn html_previews_have_no_network_scripts_credentials_or_files() {
        let carrier = carrier();
        let handle = carrier
            .open(&WebSurfaceRequest {
                profile: WebSurfaceProfile::HtmlPreviewSandbox,
                account_epoch: AccountEpoch::new(1),
                view: None,
            })
            .unwrap();
        let policy = carrier.policy(handle).unwrap();
        assert_eq!(policy.network, NetworkAccess::None);
        assert!(!policy.credentials && !policy.file_urls && !policy.partition.persistent);
        let csp = policy.document_csp.unwrap();
        for directive in [
            "default-src 'none'",
            "script-src 'none'",
            "connect-src 'none'",
            "frame-src 'none'",
            "object-src 'none'",
            "base-uri 'none'",
            "sandbox",
        ] {
            assert!(csp.split("; ").any(|part| part == directive), "{directive} in {csp}");
        }
        assert!(csp.contains(&format!("img-src data: {HTML_PREVIEW_SCHEME}:")));
        carrier.navigate(handle, "codepuppy-artifact-preview://tok/index.html").unwrap();
        for refused in ["file:///etc/passwd", "https://example.com/", "codepuppy-mcp-app://shell-a1/"] {
            assert_eq!(
                carrier.navigate(handle, refused),
                Err(WebSurfaceError::NavigationRefused(WebSurfaceProfile::HtmlPreviewSandbox))
            );
        }
    }

    #[test]
    fn offscreen_captures_are_bounded_offscreen_and_offline() {
        let carrier = carrier();
        let spec = OffscreenCaptureSpec {
            css_width: 1280,
            css_height: 720,
            device_scale_factor_percent: 200,
            timeout_ms: 10_000,
        };
        let handle = carrier.open_surface(&SurfaceSpec::OffscreenHtmlCapture(spec), AccountEpoch::new(1)).unwrap();
        let policy = carrier.policy(handle).unwrap();
        assert_eq!(policy.network, NetworkAccess::None);
        assert!(!policy.on_screen);
        carrier.set_bounds(handle, Some(SurfaceBounds { x: 0, y: 0, width: 1280, height: 720 })).unwrap();
        assert_eq!(carrier.placement(handle), Some(SurfacePlacement::Detached), "never attached to a window");
        assert_eq!(
            carrier.navigate(handle, "https://example.com/"),
            Err(WebSurfaceError::NavigationRefused(WebSurfaceProfile::OffscreenHtmlCapture))
        );
        for bad in [
            OffscreenCaptureSpec { css_width: 4097, ..spec },
            OffscreenCaptureSpec { css_height: 0, ..spec },
            OffscreenCaptureSpec { css_width: 4096, css_height: 100_000, ..spec },
            OffscreenCaptureSpec { device_scale_factor_percent: 1000, ..spec },
            OffscreenCaptureSpec { timeout_ms: 0, ..spec },
            OffscreenCaptureSpec { timeout_ms: 600_000, ..spec },
        ] {
            assert_eq!(
                carrier.open_surface(&SurfaceSpec::OffscreenHtmlCapture(bad), AccountEpoch::new(1)),
                Err(WebSurfaceError::CaptureOutOfBounds),
                "{bad:?}"
            );
        }
        assert!(OffscreenCaptureSpec { css_width: 4096, css_height: 4096, ..spec }.validate().is_ok());
    }

    #[test]
    fn occlusion_detaches_at_once_and_visibility_restores_bounds_and_focus() {
        let carrier = carrier();
        let a = carrier.open_surface(&SurfaceSpec::HtmlPreviewSandbox, AccountEpoch::new(1)).unwrap();
        let b = carrier.open_surface(&SurfaceSpec::WalletSession, AccountEpoch::new(1)).unwrap();
        let rect_a = SurfaceBounds { x: 10, y: 20, width: 300, height: 200 };
        let rect_b = SurfaceBounds { x: 400, y: 20, width: 300, height: 200 };
        carrier.set_bounds(a, Some(rect_a)).unwrap();
        carrier.set_bounds(b, Some(rect_b)).unwrap();
        carrier.focus(b).unwrap();
        assert_eq!(carrier.placement(b), Some(SurfacePlacement::Attached { bounds: rect_b, focused: true }));
        carrier.backend().take();

        for occlusion in [OcclusionState::Occluded, OcclusionState::Minimized, OcclusionState::Hidden] {
            carrier.set_occlusion(occlusion).unwrap();
            assert_eq!(carrier.placement(a), Some(SurfacePlacement::Detached), "{occlusion:?}");
            assert_eq!(carrier.placement(b), Some(SurfacePlacement::Detached), "{occlusion:?}");
            carrier.set_occlusion(OcclusionState::Visible).unwrap();
            assert_eq!(carrier.placement(a), Some(SurfacePlacement::Attached { bounds: rect_a, focused: false }));
            assert_eq!(carrier.placement(b), Some(SurfacePlacement::Attached { bounds: rect_b, focused: true }));
        }
        let calls = carrier.backend().take();
        assert_eq!(calls.len(), 12, "one placement per surface per transition: {calls:?}");
        assert_eq!(calls[0], Call::Place(a, SurfacePlacement::Detached));
        assert_eq!(calls[1], Call::Place(b, SurfacePlacement::Detached));

        // Bounds that change while occluded are applied when the region is visible again.
        carrier.set_occlusion(OcclusionState::Occluded).unwrap();
        let moved = SurfaceBounds { x: 0, y: 0, width: 640, height: 480 };
        carrier.set_bounds(a, Some(moved)).unwrap();
        assert_eq!(carrier.placement(a), Some(SurfacePlacement::Detached));
        carrier.set_occlusion(OcclusionState::Visible).unwrap();
        assert_eq!(carrier.placement(a), Some(SurfacePlacement::Attached { bounds: moved, focused: false }));
        carrier.set_bounds(a, None).unwrap();
        assert_eq!(carrier.placement(a), Some(SurfacePlacement::Detached));
        carrier.close(b).unwrap();
        assert_eq!(carrier.close(b), Err(WebSurfaceError::AlreadyClosed));
    }

    fn placed(target: NativeTarget, epoch: u64, occlusion: OcclusionState) -> NativeView {
        let profile = match &target {
            NativeTarget::Document { .. } => WebSurfaceProfile::HtmlPreviewSandbox,
            NativeTarget::McpApp { .. } => WebSurfaceProfile::McpAppSandbox,
        };
        let fence = EpochFence {
            account_epoch: AccountEpoch::new(epoch),
            engine_generation: EngineGeneration::new(1),
            workspace_id: None,
        };
        let bounds = NativeBounds { x: 640, y: 48, width: 480, height: 600 };
        let placement = ActiveNativePlacement {
            profile,
            target,
            mode: SurfaceMode::Chat,
            bounds,
            zoom: PageZoom::default(),
            fence,
        };
        NativeView { placement: Some(placement), occlusion }
    }

    fn document(bytes: &[u8]) -> NativeTarget {
        let resource = PreviewResourceRef::RichBlock {
            message_id: MessageId::new("msg_1").unwrap(),
            part_id: PartId::new("prt_1").unwrap(),
        };
        NativeTarget::Document { resource, digest: crate::crypto::sha256(bytes), format: None }
    }

    const NOTHING: NativeView = NativeView { placement: None, occlusion: OcclusionState::Visible };
    const FULL: SurfaceBounds = SurfaceBounds { x: 640, y: 48, width: 480, height: 600 };

    #[test]
    fn a_covered_preview_is_detached_and_comes_back_with_its_focus_without_loading_again() {
        let carrier = Arc::new(carrier());
        let surfaces = PreviewSurfaces::new(Arc::clone(&carrier));
        let (one, two) = (WindowId::new(1), WindowId::new(2));
        let follow = |window, view: &NativeView| surfaces.follow(window, view, |_| None);
        let shown = |bytes| placed(document(bytes), 1, OcclusionState::Visible);
        let first = follow(one, &shown(b"one")).unwrap().unwrap();
        let second = follow(two, &shown(b"two")).unwrap().unwrap();
        carrier.focus(first).unwrap();
        carrier.backend().take();

        for occlusion in [OcclusionState::Occluded, OcclusionState::Hidden] {
            follow(one, &placed(document(b"one"), 1, occlusion)).unwrap();
            follow(one, &placed(document(b"one"), 1, occlusion)).unwrap();
            assert_eq!(carrier.backend().take(), [Call::Place(first, SurfacePlacement::Detached)]);
            assert_eq!(
                carrier.placement(second),
                Some(SurfacePlacement::Attached { bounds: FULL, focused: false }),
                "what covers one window leaves the other window's view alone"
            );
            follow(one, &shown(b"one")).unwrap();
            let back = SurfacePlacement::Attached { bounds: FULL, focused: true };
            assert_eq!(carrier.backend().take(), [Call::Place(first, back)]);
        }
    }

    /// A time that was pressed is for the view of that window, and for a preview: no other page is told of it.
    #[test]
    fn a_time_is_played_by_the_view_of_the_window_it_was_pressed_in() {
        let carrier = Arc::new(carrier());
        let surfaces = PreviewSurfaces::new(Arc::clone(&carrier));
        let (one, two) = (WindowId::new(1), WindowId::new(2));
        let shown = |bytes| placed(document(bytes), 1, OcclusionState::Visible);
        surfaces.follow(one, &shown(b"one"), |_| None).unwrap();
        let second = surfaces.follow(two, &shown(b"two"), |_| None).unwrap().unwrap();
        carrier.backend().take();
        assert_eq!(surfaces.play_from(two, 65), Ok(()));
        assert_eq!(carrier.backend().take(), [Call::PlayFrom(second, 65)]);
        assert_eq!(surfaces.play_from(WindowId::new(3), 65), Ok(()));
        assert!(carrier.backend().take().is_empty(), "a window without a view has none played for it");
        let wallet = carrier.open_surface(&SurfaceSpec::WalletSession, AccountEpoch::new(1)).unwrap();
        carrier.backend().take();
        let refused = Err(WebSurfaceError::WrongProfile(WebSurfaceProfile::WalletSession));
        assert_eq!(carrier.play_from(wallet, 65), refused);
        assert!(carrier.backend().take().is_empty());
    }

    #[test]
    fn a_preview_that_is_revoked_or_replaced_is_destroyed_and_never_shown_under_a_new_account() {
        let carrier = Arc::new(carrier());
        let surfaces = PreviewSurfaces::new(Arc::clone(&carrier));
        let window = WindowId::new(1);
        let follow = |view: &NativeView| surfaces.follow(window, view, |_| None);
        assert_eq!(follow(&placed(document(b"a"), 1, OcclusionState::Occluded)), Ok(None), "nothing to cover yet");
        let first = follow(&placed(document(b"a"), 1, OcclusionState::Visible)).unwrap().unwrap();
        let second = follow(&placed(document(b"b"), 1, OcclusionState::Visible)).unwrap().unwrap();
        let calls = carrier.backend().take();
        let destroyed = calls.iter().position(|call| *call == Call::Destroy(first)).unwrap();
        let created = calls.iter().position(|call| matches!(call, Call::Create(handle, _) if *handle == second));
        assert!(destroyed < created.unwrap(), "the old view goes before the new one comes: {calls:?}");

        assert_eq!(follow(&NOTHING), Ok(None));
        assert_eq!(carrier.backend().take(), [Call::Destroy(second)]);
        assert_eq!(follow(&NOTHING), Ok(None));
        assert!(carrier.backend().take().is_empty());

        let old = follow(&placed(document(b"a"), 1, OcclusionState::Visible)).unwrap().unwrap();
        carrier.backend().take();
        carrier.begin_account_epoch(AccountEpoch::new(2), WalletOwner::Nobody);
        assert_eq!(carrier.backend().take(), [Call::Destroy(old)], "before anybody asks for the next one");
        let stale = follow(&placed(document(b"a"), 1, OcclusionState::Visible));
        assert_eq!(stale, Err(WebSurfaceError::StaleAccountEpoch), "it does not come back for who left");
        let new = follow(&placed(document(b"a"), 2, OcclusionState::Visible)).unwrap().unwrap();
        assert_ne!(new, old, "the same document under another account is another view");
        let stale = follow(&placed(document(b"b"), 1, OcclusionState::Visible));
        assert_eq!(stale, Err(WebSurfaceError::StaleAccountEpoch));
        assert!(follow(&placed(document(b"a"), 2, OcclusionState::Visible)).unwrap().is_some());
    }

    #[test]
    fn an_mcp_application_is_shown_once_and_only_with_its_own_proxy() {
        let carrier = Arc::new(carrier());
        let surfaces = PreviewSurfaces::new(Arc::clone(&carrier));
        let (one, two) = (WindowId::new(1), WindowId::new(2));
        let view = |name: &str| {
            let view_id = McpAppViewId::new(name).unwrap();
            placed(NativeTarget::McpApp { view_id }, 1, OcclusionState::Visible)
        };
        let refused = [None, Some(binding("other", "b", TOKEN))];
        for bound in refused {
            assert_eq!(surfaces.follow(one, &view("app"), |_| bound), Err(WebSurfaceError::InvalidMcpBinding));
        }
        assert!(carrier.backend().take().is_empty(), "no view exists without its proxy");
        let handle = surfaces.follow(one, &view("app"), |_| Some(binding("app", "a", TOKEN))).unwrap().unwrap();
        assert!(matches!(carrier.policy(handle).unwrap().network, NetworkAccess::LoopbackProxy { port: 47011, .. }));
        assert!(carrier.backend().take().contains(&Call::Load(handle, String::from("codepuppy-mcp-app://shell-a/"))));
        let again = surfaces.follow(two, &view("app"), |_| Some(binding("app", "a", TOKEN)));
        assert_eq!(again, Err(WebSurfaceError::McpBindingInUse), "one application view is live in one place");
    }

    #[test]
    fn a_document_url_names_exactly_one_digest() {
        let digest = crate::crypto::sha256(b"document");
        let url = preview_document_url(&digest);
        assert_eq!(previewed_document(&url), Some((digest, None)));
        let mut wrong =
            vec![format!("{url}/"), format!("{url}?x"), url.to_uppercase(), url[..url.len() - 2].to_owned()];
        wrong.push(url.replace("document", "elsewhere"));
        wrong.push(format!("file:///{}", encode_hex(digest.as_bytes())));
        for wrong in wrong {
            assert_eq!(previewed_document(&wrong), None, "{wrong}");
        }
        for format in PageFormat::all() {
            let url = preview_page_url(&digest, Some(format));
            assert_eq!(previewed_document(&url), Some((digest, Some(format))));
            assert_eq!(previewed_document(&format!("{url}&more")), None);
        }
    }
}
