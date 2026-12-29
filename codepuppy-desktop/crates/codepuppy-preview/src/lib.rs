//! Preview domain: preview resource identity, reopenable history and the single dynamic
//! native view (writer `preview-identity`). ADR-058.
//!
//! Every preview entry is a reopenable [`PreviewDescriptor`] naming a durable
//! [`PreviewResourceRef`]; history never holds content or a transient view handle. Opening,
//! going back or forward, and every account, engine or workspace change re-authorise the entry
//! through [`Ports::authorise`] before anything is shown, and a refusal clears what was shown.
//! Bytes are read only through a read-only [`Effect::Fetch`] and verified by its [`ReadCheck`]; nothing
//! here can run a tool or a cloud job again. Office documents are converted by the bundled port
//! under bounds and cached by their verified digest ([`convert_office`]). One native web view per window is
//! coordinated by [`NativePlacementCoordinator`], hidden whenever window UI covers it.
//!
//! The domain is pure: it performs no I/O and reads no clock. Adapters answer
//! [`Ports::authorise`] synchronously and carry out the returned [`Effect`]s, reporting back with
//! commands that name the request they answer; answers to a superseded request are ignored.
//!
//! An Office document or PDF is laid out in the native view where the host has one that does
//! ([`PreviewService::lay_out_documents`]), and shown as pages of its text everywhere else, after a
//! layout that failed too. A presentation is shown as an office program draws it, once one did ([`SlidesPort`]).
//! Recordings, films and pictures that move are shown there likewise; nothing else shows
//! a recording.
#![forbid(unsafe_code)]

mod answer;
mod connector_icon;
mod connector_view;
mod content;
mod convert;
mod drawing;
mod image;
mod integrity;
mod office;
mod page_render;
mod path;
mod placement;
mod read;
mod service;
mod sheet;
mod shelf;
mod shown;
mod slides;
mod view_book;

pub use answer::{AnswerBlocks, answer_block, answer_language, picture_ending};
pub use connector_icon::{ConnectorIcon, GivenIcons, IconBook};
pub use connector_view::{
    ConnectorView, NewViews, VIEW_FAREWELL, ViewContents, ViewFailure, ViewStage, call_of_view, connector_view_of,
    view_in,
};
pub use content::{
    Carrier, ContentFacts, ContentKind, MediaFormat, OfficeFormat, PageFormat, RichBlockKind, classify, is_document,
    kind_of_extension, kind_of_media_type, opens_in_editor,
};
pub use convert::{ConversionError, ConvertedDocument, convert_office};
pub use drawing::{
    Drawing, DrawingFailure, DrawingKind, DrawingShelf, DrawingState, Drawn, Film, PageStep, PictureFile, PictureFound,
    PictureWork, SeenPicture, Sight,
};
pub use image::{
    DrawMedia, ImageSummary, Picture, PictureJob, PictureRoom, PictureState, SmallPicture, decode_icon, decode_picture,
    decode_small,
};
pub use integrity::{
    ChunkProgress, ExpectedIntegrity, IntegrityStatus, IntegrityVerifier, MAX_PREVIEW_BYTES, VerifiedContent,
};
pub use office::{
    CancellationToken, OFFICE_CACHE_CAPACITY, OfficeAdvisory, OfficeConversionJob, OfficeLimits, OfficeRendition,
    OfficeRenditionCache, RenderedPage,
};
pub use page_render::{
    BesidePage, DrawnPage, NotDrawn, PAGE_RENDER_WITHIN, PageArtifact, PageFault, PageFiles, PageMeasure,
    PageNeighbours, PageOrder, PagePort, PageReceipt, PageSize, PageTrouble, PageUse, PagesUnderWay, RENDERED_PAGE,
    SealedPage, UnseenPage, is_design_target,
};
pub use path::{WorkspaceRelativePath, lies_within};
pub use placement::{
    ActiveNativePlacement, NativeBounds, NativePlacementCoordinator, NativeTarget, NativeView, OcclusionChange,
    OverlayKind, PageZoom,
};
pub use read::{CheckedRead, MAX_TEXT_PREVIEW_BYTES, ReadCheck, ReadLimit, ReadPart, TextLayout};
pub use service::{PanePicture, PreviewDocuments, PreviewService};
pub use sheet::{JsonLine, JsonTree, JsonValue, TextTable};
pub use shelf::{MAX_SHELF_BYTES, OnShelf, PictureShelf, ShelfPicture};
pub use shown::{DueLook, FileLook, LargePicture, ShownFile, ShownFiles};
pub use slides::{DrawnSlides, SlidesJob, SlidesPort, is_slides_folder};
pub use view_book::{EndedView, Opening, ShownView, Speaker, ViewBook, ViewSource, is_open_in};

use std::sync::Arc;

use codepuppy_contracts::entities::{
    A11yNodeKey, AccountEpoch, CanonicalDirectory, EngineGeneration, McpAppViewId, PreviewResourceRef, SurfaceMode,
    WebSurfaceProfile, WindowId, WorkspaceId,
};
use codepuppy_contracts::primitives::{EpochFence, Sha256Digest};

/// Identity of one read or conversion; answers carrying another id are stale and ignored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PreviewRequestId(u64);

impl PreviewRequestId {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(&self) -> u64 {
        self.0
    }
}

/// A history entry: what to reopen, never what was shown.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PreviewDescriptor {
    pub resource: PreviewResourceRef,
}

/// Why a preview could not be shown, other than access or integrity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PreviewFailure {
    /// The file was deleted or moved away.
    Gone,
    /// The operating system does not let this user read it.
    NoPermission,
    /// The adapter could not read the bytes.
    FetchFailed,
    /// The source is larger than the preview reads.
    TooLarge,
    /// The bundled Office port could not convert the document.
    ConversionFailed,
    /// The user stopped the load.
    Cancelled,
}

/// What the preview shows of a ready entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewBody {
    /// Verified text; `truncated` when only its first [`MAX_TEXT_PREVIEW_BYTES`] are shown.
    Text { text: Arc<str>, truncated: bool, laid: TextLayout },
    /// A verified image: what its bytes say of it, and its pixels once they are decoded.
    Image { summary: ImageSummary, picture: PictureState },
    /// Pages converted by the bundled Office port.
    Office(OfficeRendition),
    /// Content hosted in an isolated web surface placed through the native coordinator.
    Web { profile: WebSurfaceProfile, target: NativeTarget },
}

/// A ready entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadyPreview {
    pub kind: ContentKind,
    /// The verified bytes behind the body; `None` for a live MCP application view.
    pub content: Option<VerifiedContent>,
    pub body: PreviewBody,
}

/// The state of a window's current entry. Only `Ready` carries content.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PreviewStatus {
    #[default]
    Empty,
    Loading {
        request: PreviewRequestId,
        kind: ContentKind,
        progress: ChunkProgress,
    },
    Converting {
        request: PreviewRequestId,
        format: OfficeFormat,
        pages_ready: u32,
    },
    Ready(ReadyPreview),
    /// Access was refused or lost; nothing of the entry is shown.
    BlockedNotAuthorised,
    /// The bytes did not match their record; nothing of the entry is shown.
    IntegrityMismatch,
    Unsupported,
    Failed(PreviewFailure),
}

/// What one window's preview pane shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneSnapshot {
    pub window: WindowId,
    pub history: Vec<PreviewDescriptor>,
    pub cursor: Option<usize>,
    pub status: PreviewStatus,
    pub native: NativeView,
    /// How large its document stands in the view.
    pub zoom: PageZoom,
    /// The document the view still lays out. It shows nothing of it before that is done.
    pub laying_out: Option<Sha256Digest>,
    /// The identity every entry of this pane is authorised under.
    pub fence: EpochFence,
}

impl PaneSnapshot {
    pub fn current(&self) -> Option<&PreviewDescriptor> {
        self.cursor.and_then(|cursor| self.history.get(cursor))
    }

    pub fn can_go_back(&self) -> bool {
        self.cursor.is_some_and(|cursor| cursor > 0)
    }

    pub fn can_go_forward(&self) -> bool {
        self.cursor.is_some_and(|cursor| cursor.saturating_add(1) < self.history.len())
    }
}

/// Immutable view published to windows. History stores reopenable descriptors only.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub panes: Vec<PaneSnapshot>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Open `resource` in `window`'s pane, after the current entry.
    Open {
        window: WindowId,
        resource: PreviewResourceRef,
    },
    Back {
        window: WindowId,
    },
    Forward {
        window: WindowId,
    },
    /// Close the pane: its history and content are dropped.
    Close {
        window: WindowId,
    },
    /// Stop the current load.
    Cancel {
        window: WindowId,
    },
    /// How far the read `request` is, from a reader that takes its time.
    ReadGoesOn {
        window: WindowId,
        request: PreviewRequestId,
        progress: ChunkProgress,
    },
    /// The read `request` ended: its bytes passed their [`ReadCheck`], or this is why there are none to show.
    ReadEnded {
        window: WindowId,
        request: PreviewRequestId,
        read: Result<CheckedRead, DomainError>,
    },
    FetchFailed {
        window: WindowId,
        request: PreviewRequestId,
    },
    /// Pages of the conversion `request`, rendered from `source_digest`.
    OfficePagesArrived {
        window: WindowId,
        request: PreviewRequestId,
        source_digest: Sha256Digest,
        pages: Vec<RenderedPage>,
        advisories: Vec<OfficeAdvisory>,
        finished: bool,
    },
    OfficeFailed {
        window: WindowId,
        request: PreviewRequestId,
    },
    /// The view of `window` has laid out the document with `source_digest`, or could not: its text is shown
    /// instead then.
    LayoutEnded {
        window: WindowId,
        source_digest: Sha256Digest,
        is_drawn: bool,
    },
    /// What an office program made of the slides `request` was for; `None` when there is nothing of it.
    SlidesDrawn {
        window: WindowId,
        request: PreviewRequestId,
        pages: Option<DrawnSlides>,
    },
    /// The document in the view of `window` is shown at `zoom`, until another one is opened there.
    Zoom {
        window: WindowId,
        zoom: PageZoom,
    },
    /// The recording or film `window` is on is to be played from there: as soon as its view has laid it out, unless
    /// the window is on something else by then.
    PlayFrom {
        window: WindowId,
        seconds: u32,
    },
    /// The pixels of the image `request` was made for, decoded from `source_digest`; `None` when its
    /// bytes are no whole image.
    PictureDecoded {
        window: WindowId,
        request: PreviewRequestId,
        source_digest: Sha256Digest,
        picture: Option<Picture>,
    },
    /// The account or engine identity changed; every pane re-authorises and reloads.
    FenceChanged {
        account_epoch: AccountEpoch,
        engine_generation: EngineGeneration,
    },
    /// `window` now shows `workspace`; its entry re-authorises and reloads.
    WorkspaceChanged {
        window: WindowId,
        workspace: Option<WorkspaceId>,
    },
    /// Access may have changed without an identity change (workspace trust revoked, a package
    /// disabled); every pane re-authorises and is cleared when refused.
    Reauthorise,
    /// The layout reserved `bounds` in `mode` for `window`'s native view.
    PlaceNative {
        window: WindowId,
        mode: SurfaceMode,
        bounds: NativeBounds,
    },
    OpenOverlay {
        window: WindowId,
        overlay: OverlayKind,
        focus: Option<A11yNodeKey>,
    },
    CloseOverlay {
        window: WindowId,
        overlay: OverlayKind,
    },
    SetMode {
        window: WindowId,
        mode: SurfaceMode,
        focus: Option<A11yNodeKey>,
    },
    /// Whether `window` draws the region of its native view now: not while it is on another page, nor
    /// while its own UI covers the page.
    ShowRegion {
        window: WindowId,
        shown: bool,
    },
    /// Whether `window` is on the page of its preview now. When it goes to another page or chat, what is played
    /// there ends and nothing is held of it; it is read again on the way back. Something over the page is
    /// [`Command::ShowRegion`] alone.
    ShowPage {
        window: WindowId,
        shown: bool,
    },
    SetMinimized {
        window: WindowId,
        minimized: bool,
    },
    CloseWindow {
        window: WindowId,
    },
}

impl Command {
    /// The window the command concerns; `None` concerns every pane.
    pub fn window(&self) -> Option<WindowId> {
        match self {
            Self::FenceChanged { .. } | Self::Reauthorise => None,
            Self::Open { window, .. }
            | Self::Back { window }
            | Self::Forward { window }
            | Self::Close { window }
            | Self::Cancel { window }
            | Self::ReadGoesOn { window, .. }
            | Self::ReadEnded { window, .. }
            | Self::FetchFailed { window, .. }
            | Self::OfficePagesArrived { window, .. }
            | Self::OfficeFailed { window, .. }
            | Self::LayoutEnded { window, .. }
            | Self::SlidesDrawn { window, .. }
            | Self::Zoom { window, .. }
            | Self::PlayFrom { window, .. }
            | Self::PictureDecoded { window, .. }
            | Self::WorkspaceChanged { window, .. }
            | Self::PlaceNative { window, .. }
            | Self::OpenOverlay { window, .. }
            | Self::CloseOverlay { window, .. }
            | Self::SetMode { window, .. }
            | Self::ShowRegion { window, .. }
            | Self::ShowPage { window, .. }
            | Self::SetMinimized { window, .. }
            | Self::CloseWindow { window } => Some(*window),
        }
    }
}

/// The read-only access an adapter uses to fetch authorised bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGrant {
    pub resource: PreviewResourceRef,
    pub fence: EpochFence,
    /// The real path of a workspace file, as authorised.
    pub location: Option<ResolvedLocation>,
}

/// Work the adapters carry out for the domain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Read the authorised bytes, without running anything, and put them through `check`: both take their
    /// time, and neither is done where windows are drawn.
    Fetch {
        window: WindowId,
        request: PreviewRequestId,
        grant: ReadGrant,
        check: ReadCheck,
    },
    CancelFetch {
        window: WindowId,
        request: PreviewRequestId,
    },
    ConvertOffice(OfficeConversionJob),
    /// Have an office program draw the slides that are shown already, as [`SlidesPort`] does. It is answered with
    /// [`Command::SlidesDrawn`] also where nothing does that.
    DrawSlides(SlidesJob),
    CancelConversion {
        window: WindowId,
        request: PreviewRequestId,
    },
    /// Decode the pixels of an image that is already shown with its facts. Its token is cancelled as
    /// soon as the entry leaves the pane.
    DecodePicture(PictureJob),
    ShowNative {
        window: WindowId,
        placement: ActiveNativePlacement,
    },
    HideNative {
        window: WindowId,
    },
    /// Play what the view of `window` has laid out from there.
    PlayFrom {
        window: WindowId,
        seconds: u32,
    },
}

/// Result of one command.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub effects: Vec<Effect>,
    /// The focus target to restore now that the native region is visible again.
    pub restore_focus: Option<A11yNodeKey>,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error("access to the preview resource was not re-authorised")]
    NotAuthorised,
    /// Nobody refused it, and there is nothing to read.
    #[error(transparent)]
    Unread(#[from] PreviewReadError),
    #[error("there is no history entry in that direction")]
    NoHistory,
    #[error("the preview bytes do not match their record")]
    IntegrityMismatch,
    #[error("the preview resource is larger than a preview reads")]
    TooLarge,
    #[error("only the HTML preview and MCP application sandboxes are placed in a window")]
    UnsupportedProfile,
}

/// Where a workspace file really resolves, after links.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedLocation {
    pub root: CanonicalDirectory,
    pub real_path: String,
}

/// How an authorised resource is read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadPlan {
    /// Bytes of a workspace file or a cloud run artifact.
    Bytes { facts: ContentFacts, integrity: ExpectedIntegrity },
    /// Source bytes of a rich block of a message.
    RichBlock { kind: RichBlockKind, integrity: ExpectedIntegrity },
    /// A live MCP application view; nothing is fetched.
    McpApp { view_id: McpAppViewId },
}

/// The adapter's answer to [`Ports::authorise`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthorisedResource {
    /// The identity the adapter authorised under; it must be the current one.
    pub fence: EpochFence,
    /// Required for workspace files.
    pub location: Option<ResolvedLocation>,
    pub plan: ReadPlan,
}

/// Re-authorisation of a descriptor before it is reopened. Account, workspace trust and package
/// state live in the adapters; the domain asks before every open and after every change.
pub trait Ports: Send + Sync {
    fn authorise(&self, resource: &PreviewResourceRef, fence: &EpochFence) -> Result<AuthorisedResource, DomainError>;
}

/// Why a resource delivered no bytes. Every case reads nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PreviewReadError {
    #[error("the granted resource no longer exists")]
    NotFound,
    #[error("the granted path is not a regular file")]
    NotAFile,
    #[error("the granted path no longer resolves inside its authorised root")]
    NotContained,
    #[error("the granted resource is larger than a preview reads")]
    TooLarge,
    #[error("the operating system does not let this user read the granted resource")]
    NoPermission,
    #[error("the granted resource could not be read")]
    Io,
}

/// The preview domain's need to read the bytes of a resource it granted ([`Effect::Fetch`]).
/// `codepuppy-platform` implements it; the [`ReadCheck`] of the domain still verifies every chunk against
/// the record it authorised before anything is shown, so a reader is trusted with access, never with
/// integrity. Proposed name in the module standards, pending its platform implementation.
pub trait PreviewReadPort: Send + Sync {
    fn read_chunks(&self, grant: &ReadGrant) -> Result<Vec<Vec<u8>>, PreviewReadError>;

    /// Reads granted bytes in chunks, stopping when `cancel` is triggered (`Ok(None)`) or after
    /// `limit` bytes (`ReadPart::more == true` when more bytes follow).
    fn read_bounded(
        &self,
        grant: &ReadGrant,
        limit: ReadLimit,
        cancel: &CancellationToken,
    ) -> Result<Option<ReadPart>, PreviewReadError> {
        if cancel.is_cancelled() {
            return Ok(None);
        }
        let max = match limit {
            ReadLimit::Whole => None,
            ReadLimit::AtMost(max) => Some(max),
            ReadLimit::ByResolvedName { text_excerpt } => match &grant.resource {
                PreviewResourceRef::WorkspaceFile { relative_path, .. } => match kind_of_extension(relative_path) {
                    None => return Ok(Some(ReadPart::default())),
                    Some(kind) if kind.is_text() => text_excerpt,
                    Some(_) => None,
                },
                _ => None,
            },
        };
        let chunks = self.read_chunks(grant)?;
        if cancel.is_cancelled() {
            return Ok(None);
        }
        let Some(limit) = max else {
            return Ok(Some(ReadPart { chunks, more: false, ..ReadPart::default() }));
        };
        let mut kept = Vec::new();
        let mut total = 0_u64;
        let mut more = false;
        for mut chunk in chunks {
            let remaining = limit.saturating_sub(total);
            if remaining == 0 {
                if !chunk.is_empty() {
                    more = true;
                    break;
                }
                continue;
            }
            let take = usize::try_from(remaining).unwrap_or(usize::MAX).min(chunk.len());
            if take < chunk.len() {
                more = true;
                chunk.truncate(take);
            }
            total = total.saturating_add(chunk.len() as u64);
            kept.push(chunk);
            if more {
                break;
            }
        }
        Ok(Some(ReadPart { chunks: kept, more, ..ReadPart::default() }))
    }
}

#[cfg(test)]
mod tests;
