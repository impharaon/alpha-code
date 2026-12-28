//! The preview service: per-window history, re-authorisation, verified reads, Office conversion
//! and the native slot, as one serial state machine.
//!
//! Invariant after every command: a window's native view is placed only while its pane shows that
//! very target, ready, under the pane's current identity. Everything that leaves `Ready` (a new
//! entry, a refusal, a mismatch, a failure) therefore takes the native view down in the same
//! command, before any later answer could be shown.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use codepuppy_contracts::entities::{
    AccountEpoch, EngineGeneration, PreviewResourceRef, WebSurfaceProfile, WindowId, WorkspaceId,
};
use codepuppy_contracts::primitives::{EpochFence, Sha256Digest};

use crate::content::{Carrier, ContentKind, MediaFormat, OfficeFormat, PageFormat, TextForm, classify};
use crate::image::{ImageSummary, PictureJob, PictureState};
use crate::integrity::{ChunkProgress, MAX_PREVIEW_BYTES, VerifiedContent};
use crate::office::{
    CancellationToken, OfficeAdvisory, OfficeConversionJob, OfficeLimits, OfficeRendition, OfficeRenditionCache,
    RenderedPage,
};
use crate::path::{WorkspaceRelativePath, lies_within};
use crate::placement::{
    ActiveNativePlacement, NativeBounds, NativePlacementCoordinator, NativeTarget, NativeView, PageZoom,
};
use crate::read::{CheckedRead, Kept, ReadCheck};
use crate::{
    AuthorisedResource, Command, DomainError, Effect, Outcome, PaneSnapshot, Ports, PreviewBody, PreviewDescriptor,
    PreviewFailure, PreviewReadError, PreviewRequestId, PreviewStatus, ReadGrant, ReadPlan, ReadyPreview, Snapshot,
};

#[derive(Clone, Debug)]
enum Stage {
    Fetching {
        cancel: CancellationToken,
    },
    Converting {
        job: Box<OfficeConversionJob>,
        content: VerifiedContent,
        pages: Vec<RenderedPage>,
        advisories: Vec<OfficeAdvisory>,
    },
}

#[derive(Clone, Debug)]
struct Load {
    request: PreviewRequestId,
    resource: PreviewResourceRef,
    kind: ContentKind,
    stage: Stage,
}

#[derive(Clone, Debug, Default)]
struct Pane {
    workspace: Option<WorkspaceId>,
    history: Vec<PreviewDescriptor>,
    cursor: Option<usize>,
    status: PreviewStatus,
    load: Option<Load>,
    /// The pixels being decoded of the image that is shown.
    decoding: Option<PictureJob>,
    zoom: PageZoom,
    /// The document its view has laid out.
    laid_out: Option<Sha256Digest>,
    /// From which second its recording is to be played once that is done.
    starts_at: Option<u32>,
    /// Its window is on another page.
    is_left: bool,
}

impl Pane {
    /// Digest of the bytes a view or a converter may still ask for.
    fn document_digest(&self) -> Option<Sha256Digest> {
        if self.is_stopped() {
            return None;
        }
        match (&self.status, &self.load) {
            (PreviewStatus::Ready(ready), _) => ready.content.map(|content| content.digest),
            (_, Some(Load { stage: Stage::Converting { content, .. }, .. })) => Some(content.digest),
            _ => None,
        }
    }

    /// Whether the pixels `request` was made for are still waited for.
    fn waits_for_picture(&self, request: PreviewRequestId) -> bool {
        matches!(
            &self.status,
            PreviewStatus::Ready(ReadyPreview { body: PreviewBody::Image { picture: PictureState::Decoding(waiting), .. }, .. })
                if *waiting == request
        )
    }

    fn current(&self) -> Option<&PreviewResourceRef> {
        self.cursor.and_then(|cursor| self.history.get(cursor)).map(|entry| &entry.resource)
    }

    /// Whether what it shows was played until its window left it.
    fn is_stopped(&self) -> bool {
        let of_document = |target: &NativeTarget| match target {
            NativeTarget::Document { format, .. } => *format,
            NativeTarget::McpApp { .. } => None,
        };
        let format = self.web().and_then(|(_, target)| of_document(target));
        self.is_left && matches!(format, Some(PageFormat::Media(_)))
    }

    /// Whether it is on a recording or a film that is played there, or is on its way.
    fn has_recording(&self) -> bool {
        matches!(
            &self.status,
            PreviewStatus::Loading { kind: ContentKind::Recording { .. }, .. }
                | PreviewStatus::Ready(ReadyPreview { kind: ContentKind::Recording { .. }, .. })
        )
    }

    /// From which second its view is to play what it has laid out. Told once.
    fn due_start(&mut self) -> Option<u32> {
        if !self.has_recording() {
            self.starts_at = None;
        }
        let is_there = self.layout().is_some_and(|(_, _, content)| self.laid_out == Some(content.digest));
        self.starts_at.take_if(|_| is_there)
    }

    /// The document its view lays out or plays, as it stands there or is about to.
    fn layout(&self) -> Option<(&PreviewResourceRef, PageFormat, VerifiedContent)> {
        let PreviewStatus::Ready(ReadyPreview { content: Some(content), .. }) = &self.status else { return None };
        match self.ready_web() {
            Some((_, NativeTarget::Document { resource, format: Some(format), .. })) => {
                Some((resource, *format, *content))
            }
            _ => None,
        }
    }

    fn ready_web(&self) -> Option<(WebSurfaceProfile, &NativeTarget)> {
        self.web().filter(|_| !self.is_stopped())
    }

    fn web(&self) -> Option<(WebSurfaceProfile, &NativeTarget)> {
        match &self.status {
            PreviewStatus::Ready(ReadyPreview { body: PreviewBody::Web { profile, target }, .. }) => {
                Some((*profile, target))
            }
            _ => None,
        }
    }
}

/// The verified bytes behind what the panes show now: a ready document or image, or a document that is
/// being converted. Clones share them, so whoever draws or converts them asks from any thread. They
/// passed every recorded check, and they go in the command that takes their entry off its pane.
#[derive(Clone, Default)]
pub struct PreviewDocuments(Arc<Mutex<Shelf>>);

type Shelf = BTreeMap<WindowId, (Sha256Digest, Arc<[u8]>)>;

impl std::fmt::Debug for PreviewDocuments {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("PreviewDocuments").field(&self.held().len()).finish()
    }
}

impl PreviewDocuments {
    fn held(&self) -> MutexGuard<'_, Shelf> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The bytes with `digest`, while some pane shows them.
    pub fn document(&self, digest: &Sha256Digest) -> Option<Arc<[u8]>> {
        self.held().values().find(|(known, _)| known == digest).map(|(_, bytes)| Arc::clone(bytes))
    }

    /// Drops what `window` holds unless it is the document with `digest`.
    fn keep(&self, window: WindowId, digest: Option<Sha256Digest>) {
        let mut held = self.held();
        if held.get(&window).is_some_and(|(known, _)| Some(*known) != digest) {
            held.remove(&window);
        }
    }
}

/// Owner of every window's preview pane.
#[derive(Debug)]
pub struct PreviewService {
    account_epoch: AccountEpoch,
    engine_generation: EngineGeneration,
    panes: BTreeMap<WindowId, Pane>,
    documents: PreviewDocuments,
    placement: NativePlacementCoordinator,
    office_cache: OfficeRenditionCache,
    office_limits: OfficeLimits,
    /// The documents the native views lay out or play.
    laid_out: Vec<PageFormat>,
    next_request: u64,
}

impl PreviewService {
    pub fn new(account_epoch: AccountEpoch, engine_generation: EngineGeneration) -> Self {
        Self::with_office_limits(account_epoch, engine_generation, OfficeLimits::default())
    }

    pub fn with_office_limits(
        account_epoch: AccountEpoch,
        engine_generation: EngineGeneration,
        office_limits: OfficeLimits,
    ) -> Self {
        Self {
            account_epoch,
            engine_generation,
            panes: BTreeMap::new(),
            documents: PreviewDocuments::default(),
            placement: NativePlacementCoordinator::default(),
            office_cache: OfficeRenditionCache::default(),
            office_limits,
            laid_out: Vec::new(),
            next_request: 0,
        }
    }

    /// The native views lay out or play documents of these `formats`. Of the others the text is shown, if they
    /// have any.
    pub fn lay_out_documents(&mut self, formats: Vec<PageFormat>) {
        self.laid_out = formats;
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot { panes: self.panes.keys().filter_map(|window| self.pane(*window)).collect() }
    }

    pub fn pane(&self, window: WindowId) -> Option<PaneSnapshot> {
        let pane = self.panes.get(&window)?;
        Some(PaneSnapshot {
            window,
            history: pane.history.clone(),
            cursor: pane.cursor,
            status: pane.status.clone(),
            native: self.placement.view(window),
            zoom: pane.zoom,
            laying_out: pane.layout().map(|(_, _, of)| of.digest).filter(|digest| pane.laid_out != Some(*digest)),
            fence: self.fence_of(pane),
        })
    }

    /// The bytes with `digest` that some pane shows now, for the adapter that draws or converts them.
    /// They passed every recorded check; an entry that was refused, replaced or closed has none.
    pub fn document(&self, digest: &Sha256Digest) -> Option<Arc<[u8]>> {
        self.documents.document(digest)
    }

    /// The same documents for an adapter that asks for them on its own, such as the web view that loads
    /// a page.
    pub fn documents(&self) -> PreviewDocuments {
        self.documents.clone()
    }

    /// Whether `window` last said that it draws the region of its native view.
    pub fn shows_region(&self, window: WindowId) -> bool {
        self.placement.is_drawn(window)
    }

    /// Whether `window` last said that it is on the page of its preview; `None` if it has none.
    pub fn page_is_shown(&self, window: WindowId) -> Option<bool> {
        self.panes.get(&window).map(|pane| !pane.is_left)
    }

    /// Whether `window` is on a recording or a film, so that it can be played from a time.
    pub fn has_recording(&self, window: WindowId) -> bool {
        self.panes.get(&window).is_some_and(Pane::has_recording)
    }

    /// Whether the entry of `window` is shown in a native view that is not at `bounds` yet.
    pub fn wants_place(&self, window: WindowId, bounds: NativeBounds) -> bool {
        self.panes.get(&window).is_some_and(|pane| pane.ready_web().is_some())
            && self.placement.view(window).placement.is_none_or(|placed| placed.bounds != bounds)
    }

    /// Whether any window has a native view, shown or hidden.
    pub fn has_native_views(&self) -> bool {
        self.panes.keys().any(|window| self.placement.view(*window).placement.is_some())
    }

    /// Number of finished Office renditions kept for reuse.
    pub fn cached_renditions(&self) -> usize {
        self.office_cache.len()
    }

    fn fence_of(&self, pane: &Pane) -> EpochFence {
        self.fence_for(pane.workspace.clone())
    }

    const fn fence_for(&self, workspace_id: Option<WorkspaceId>) -> EpochFence {
        EpochFence { account_epoch: self.account_epoch, engine_generation: self.engine_generation, workspace_id }
    }

    fn mint_request(&mut self) -> PreviewRequestId {
        self.next_request = self.next_request.saturating_add(1);
        PreviewRequestId::new(self.next_request)
    }

    pub fn apply(&mut self, command: Command, ports: &dyn Ports) -> Result<Outcome, DomainError> {
        let touched: Vec<WindowId> = match command.window() {
            Some(window) => vec![window],
            None => self.panes.keys().copied().collect(),
        };
        let before: Vec<(WindowId, NativeView)> =
            touched.iter().map(|window| (*window, self.placement.view(*window))).collect();
        let mut out = Outcome::default();
        let result = self.dispatch(command, ports, &mut out);
        for (window, before) in before {
            self.reconcile_native(window, &before, &mut out);
            let shown = self.panes.get(&window).and_then(Pane::document_digest);
            self.documents.keep(window, shown);
            if let Some(pane) = self.panes.get_mut(&window)
                && pane.decoding.as_ref().is_some_and(|job| !pane.waits_for_picture(job.request))
                && let Some(job) = pane.decoding.take()
            {
                job.cancel.cancel();
            }
            if let Some(seconds) = self.panes.get_mut(&window).and_then(Pane::due_start) {
                out.effects.push(Effect::PlayFrom { window, seconds });
            }
        }
        result.map(|()| out)
    }

    fn dispatch(&mut self, command: Command, ports: &dyn Ports, out: &mut Outcome) -> Result<(), DomainError> {
        match command {
            Command::Open { window, resource } => self.open(window, resource, ports, out),
            Command::Back { window } => self.step(window, false, ports, out)?,
            Command::Forward { window } => self.step(window, true, ports, out)?,
            Command::Close { window } => {
                self.abort_load(window, out);
                if let Some(pane) = self.panes.get_mut(&window) {
                    pane.history.clear();
                    pane.cursor = None;
                    pane.status = PreviewStatus::Empty;
                }
            }
            Command::Cancel { window } => {
                if self.abort_load(window, out)
                    && let Some(pane) = self.panes.get_mut(&window)
                {
                    pane.status = PreviewStatus::Failed(PreviewFailure::Cancelled);
                }
            }
            Command::ReadGoesOn { window, request, progress } => {
                if let Some(PreviewStatus::Loading { request: read, progress: shown, .. }) =
                    self.panes.get_mut(&window).map(|pane| &mut pane.status)
                    && *read == request
                {
                    *shown = progress;
                }
            }
            Command::ReadEnded { window, request, read } => self.read_ended(window, request, read, out),
            Command::FetchFailed { window, request } => {
                if self.take_load(window, request).is_some() {
                    self.set_status(window, PreviewStatus::Failed(PreviewFailure::FetchFailed));
                }
            }
            Command::OfficePagesArrived { window, request, source_digest, pages, advisories, finished } => {
                self.office_pages(window, request, &source_digest, pages, advisories, finished, out);
            }
            Command::OfficeFailed { window, request } => {
                if self.take_load(window, request).is_some() {
                    self.set_status(window, PreviewStatus::Failed(PreviewFailure::ConversionFailed));
                }
            }
            Command::LayoutEnded { window, source_digest, is_drawn } => {
                self.layout_ended(window, source_digest, is_drawn, out);
            }
            Command::Zoom { window, zoom } => {
                if let Some(pane) = self.panes.get_mut(&window) {
                    pane.zoom = zoom;
                }
                self.placement.zoom(window, zoom);
            }
            Command::PlayFrom { window, seconds } => {
                if let Some(pane) = self.panes.get_mut(&window) {
                    pane.starts_at = Some(seconds);
                }
            }
            Command::PictureDecoded { window, request, source_digest, picture } => {
                if let Some(pane) = self.panes.get_mut(&window)
                    && pane.waits_for_picture(request)
                    && pane.decoding.take().is_some()
                    && let PreviewStatus::Ready(ready) = &mut pane.status
                    && let PreviewBody::Image { picture: shown, .. } = &mut ready.body
                {
                    let of_these = ready.content.is_some_and(|content| content.digest == source_digest);
                    let decoded = picture.filter(|_| of_these);
                    *shown = decoded.map_or(PictureState::Unreadable, PictureState::Drawn);
                }
            }
            Command::FenceChanged { account_epoch, engine_generation } => {
                self.account_epoch = account_epoch;
                self.engine_generation = engine_generation;
                let windows: Vec<WindowId> = self.panes.keys().copied().collect();
                for window in windows {
                    self.reauthorise(window, true, ports, out);
                }
            }
            Command::WorkspaceChanged { window, workspace } => {
                self.panes.entry(window).or_default().workspace = workspace;
                self.reauthorise(window, true, ports, out);
            }
            Command::Reauthorise => {
                let windows: Vec<WindowId> = self.panes.keys().copied().collect();
                for window in windows {
                    self.reauthorise(window, false, ports, out);
                }
            }
            Command::PlaceNative { window, mode, bounds } => self.place_native(window, mode, bounds)?,
            Command::OpenOverlay { window, overlay, focus } => {
                out.restore_focus = self.placement.open_overlay(window, overlay, focus).restore_focus;
            }
            Command::CloseOverlay { window, overlay } => {
                out.restore_focus = self.placement.close_overlay(window, overlay).restore_focus;
            }
            Command::SetMode { window, mode, focus } => {
                out.restore_focus = self.placement.set_mode(window, mode, focus).restore_focus;
            }
            Command::ShowRegion { window, shown } => {
                out.restore_focus = self.placement.set_drawn(window, shown).restore_focus;
            }
            Command::ShowPage { window, shown } => {
                let Some(pane) = self.panes.get_mut(&window) else { return Ok(()) };
                let is_over = pane.is_stopped();
                pane.is_left = !shown;
                pane.starts_at = pane.starts_at.filter(|_| shown);
                if shown && is_over {
                    pane.laid_out = None;
                    self.reauthorise(window, true, ports, out);
                }
            }
            Command::SetMinimized { window, minimized } => {
                self.placement.set_minimized(window, minimized);
            }
            Command::CloseWindow { window } => {
                self.abort_load(window, out);
                if let Some(job) = self.panes.remove(&window).and_then(|pane| pane.decoding) {
                    job.cancel.cancel();
                }
                self.placement.close_window(window);
            }
        }
        Ok(())
    }

    fn open(&mut self, window: WindowId, resource: PreviewResourceRef, ports: &dyn Ports, out: &mut Outcome) {
        let pane = self.panes.entry(window).or_default();
        if pane.current() != Some(&resource) {
            pane.zoom = PageZoom::default();
            let keep = pane.cursor.map_or(0, |cursor| cursor.saturating_add(1));
            pane.history.truncate(keep);
            // No count or age limit (`preview-history.ts`): every entry stays reopenable, and each
            // reopening is authorised again.
            pane.history.push(PreviewDescriptor { resource });
            pane.cursor = pane.history.len().checked_sub(1);
        }
        self.navigate(window, ports, out);
    }

    fn step(
        &mut self,
        window: WindowId,
        forward: bool,
        ports: &dyn Ports,
        out: &mut Outcome,
    ) -> Result<(), DomainError> {
        let pane = self.panes.get_mut(&window).ok_or(DomainError::NoHistory)?;
        let cursor = pane.cursor.ok_or(DomainError::NoHistory)?;
        let target = if forward { cursor.checked_add(1) } else { cursor.checked_sub(1) };
        let target = target.filter(|target| *target < pane.history.len()).ok_or(DomainError::NoHistory)?;
        pane.cursor = Some(target);
        pane.zoom = PageZoom::default();
        self.navigate(window, ports, out);
        Ok(())
    }

    /// Shows the pane's current entry from scratch: the previous content is dropped first, then
    /// the entry is re-authorised under the current identity and read again.
    fn navigate(&mut self, window: WindowId, ports: &dyn Ports, out: &mut Outcome) {
        self.abort_load(window, out);
        let Some(pane) = self.panes.get_mut(&window) else { return };
        pane.status = PreviewStatus::Empty;
        (pane.laid_out, pane.starts_at) = (None, None);
        let Some(resource) = pane.current().cloned() else { return };
        let workspace = pane.workspace.clone();
        let fence = self.fence_for(workspace);
        match authorise(&resource, &fence, ports) {
            Ok(grant) => self.start(window, resource, fence, grant, out),
            Err(refusal) => self.set_status(window, refused_status(&refusal)),
        }
    }

    /// Re-checks access to the current entry. A refusal clears it at once; when `reload` (the
    /// identity moved) or the entry was refused before, an authorised entry is read again.
    fn reauthorise(&mut self, window: WindowId, reload: bool, ports: &dyn Ports, out: &mut Outcome) {
        let Some(pane) = self.panes.get(&window) else { return };
        let Some(resource) = pane.current().cloned() else { return };
        let fence = self.fence_of(pane);
        let refused = matches!(
            pane.status,
            PreviewStatus::BlockedNotAuthorised
                | PreviewStatus::Failed(PreviewFailure::Gone | PreviewFailure::NoPermission)
        );
        match authorise(&resource, &fence, ports) {
            Err(refusal) => {
                self.abort_load(window, out);
                self.set_status(window, refused_status(&refusal));
            }
            Ok(grant) if reload || refused => {
                self.abort_load(window, out);
                self.set_status(window, PreviewStatus::Empty);
                self.start(window, resource, fence, grant, out);
            }
            Ok(_) => {}
        }
    }

    fn start(
        &mut self,
        window: WindowId,
        resource: PreviewResourceRef,
        fence: EpochFence,
        grant: AuthorisedResource,
        out: &mut Outcome,
    ) {
        let read = ReadGrant { resource: resource.clone(), fence, location: grant.location };
        let cancel = CancellationToken::new();
        let (kind, progress, check) = match grant.plan {
            ReadPlan::McpApp { view_id } => {
                let body = PreviewBody::Web {
                    profile: WebSurfaceProfile::McpAppSandbox,
                    target: NativeTarget::McpApp { view_id },
                };
                let ready = ReadyPreview { kind: ContentKind::McpInteractiveApp, content: None, body };
                self.set_status(window, PreviewStatus::Ready(ready));
                return;
            }
            ReadPlan::Bytes { facts, integrity }
                if read.location.is_some()
                    && facts.detected_media_type.is_none()
                    && facts.claimed_media_type.is_none() =>
            {
                let progress = ChunkProgress { total_bytes: integrity.total_bytes, ..ChunkProgress::default() };
                let provisional = classify(&facts).unwrap_or(ContentKind::PlainCodeOrDiff);
                let check = match ReadCheck::for_workspace_file(
                    facts,
                    integrity,
                    MAX_PREVIEW_BYTES,
                    self.office_limits.max_bytes,
                    cancel.clone(),
                ) {
                    Ok(check) => check,
                    Err(_) => {
                        self.set_status(window, PreviewStatus::Failed(PreviewFailure::TooLarge));
                        return;
                    }
                };
                (provisional, progress, check)
            }
            plan => {
                let (kind, form, integrity) = match plan {
                    ReadPlan::RichBlock { kind, integrity } => {
                        (ContentKind::RichBlock { kind }, TextForm::Lines, integrity)
                    }
                    ReadPlan::Bytes { facts, integrity } => match classify(&facts) {
                        Some(kind) => (kind, TextForm::of(&facts), integrity),
                        None => {
                            self.set_status(window, PreviewStatus::Unsupported);
                            return;
                        }
                    },
                    ReadPlan::McpApp { .. } => unreachable!(),
                };
                if let ContentKind::Recording { format } = kind
                    && !self.laid_out.contains(&PageFormat::Media(format))
                {
                    self.set_status(window, PreviewStatus::Unsupported);
                    return;
                }
                if let ContentKind::OfficeDocument { format } = kind
                    && let Some(digest) =
                        integrity.final_digest.filter(|_| !self.laid_out.contains(&PageFormat::Office(format)))
                    && let Some(rendition) = self.office_cache.get(&digest, format)
                {
                    // The recorded digest of the current bytes already has pages: nothing is read again.
                    let content = VerifiedContent {
                        digest,
                        byte_len: integrity.total_bytes.unwrap_or_default(),
                        status: crate::IntegrityStatus::Verified,
                        file_revision: None,
                    };
                    let ready = ReadyPreview { kind, content: Some(content), body: PreviewBody::Office(rendition) };
                    self.set_status(window, PreviewStatus::Ready(ready));
                    return;
                }
                let ceiling = match kind {
                    ContentKind::OfficeDocument { .. } => self.office_limits.max_bytes,
                    _ => MAX_PREVIEW_BYTES,
                };
                let progress = ChunkProgress { total_bytes: integrity.total_bytes, ..ChunkProgress::default() };
                let check = match ReadCheck::new(kind, form, integrity, ceiling, cancel.clone()) {
                    Ok(check) => check,
                    Err(_) => {
                        self.set_status(window, PreviewStatus::Failed(PreviewFailure::TooLarge));
                        return;
                    }
                };
                (kind, progress, check)
            }
        };
        let request = self.mint_request();
        if let Some(pane) = self.panes.get_mut(&window) {
            pane.status = PreviewStatus::Loading { request, kind, progress };
            pane.load = Some(Load { request, resource, kind, stage: Stage::Fetching { cancel } });
            out.effects.push(Effect::Fetch { window, request, grant: read, check });
        }
    }

    /// The read `request` ended with what its check left of it: nothing here goes through the bytes again.
    fn read_ended(
        &mut self,
        window: WindowId,
        request: PreviewRequestId,
        read: Result<CheckedRead, DomainError>,
        out: &mut Outcome,
    ) {
        let Some(Load { resource, .. }) = self.take_load(window, request) else { return };
        let CheckedRead { kind, content, kept } = match read {
            Ok(read) => read,
            Err(DomainError::Unread(error)) => return self.set_status(window, unread_status(error)),
            Err(error) => return self.set_status(window, failure_status(&error)),
        };
        let Some(kind) = kind else {
            return self.set_status(window, PreviewStatus::Unsupported);
        };
        if let ContentKind::Recording { format } = kind
            && !self.laid_out.contains(&PageFormat::Media(format))
        {
            return self.set_status(window, PreviewStatus::Unsupported);
        }
        let ready = |body| PreviewStatus::Ready(ReadyPreview { kind, content: Some(content), body });
        let shown = |profile, format| {
            let target = NativeTarget::Document { resource: resource.clone(), digest: content.digest, format };
            ready(PreviewBody::Web { profile, target })
        };
        let image = match kept {
            Kept::Text { text, truncated, laid } => {
                let text = text.map(|text| ready(PreviewBody::Text { text, truncated, laid }));
                return self.set_status(window, text.unwrap_or(PreviewStatus::Unsupported));
            }
            Kept::Document { bytes, image } => {
                self.documents.held().insert(window, (content.digest, bytes));
                image
            }
        };
        let status = match kind.carrier() {
            Carrier::Native
                if image.media().is_some_and(|format| self.laid_out.contains(&PageFormat::Media(format))) =>
            {
                shown(WebSurfaceProfile::HtmlPreviewSandbox, image.media().map(PageFormat::Media))
            }
            Carrier::Native if image.media() == Some(MediaFormat::Avif) => PreviewStatus::Unsupported,
            Carrier::Native => {
                let picture = if image.is_decoded() {
                    self.decode(window, content.digest, out)
                } else {
                    PictureState::NotDecoded
                };
                ready(PreviewBody::Image { summary: image, picture })
            }
            Carrier::Web(profile) => shown(profile, None),
            Carrier::Player => {
                let ContentKind::Recording { format } = kind else {
                    self.set_status(window, PreviewStatus::Unsupported);
                    return;
                };
                shown(WebSurfaceProfile::HtmlPreviewSandbox, Some(PageFormat::Media(format)))
            }
            Carrier::OfficePages => {
                let ContentKind::OfficeDocument { format } = kind else {
                    self.set_status(window, PreviewStatus::Unsupported);
                    return;
                };
                if self.laid_out.contains(&PageFormat::Office(format)) {
                    shown(WebSurfaceProfile::HtmlPreviewSandbox, Some(PageFormat::Office(format)))
                } else {
                    self.convert(window, resource, format, content, Vec::new(), out)
                }
            }
        };
        self.set_status(window, status);
    }

    /// The text of the document `content`, which has to be converted when that was not done before.
    /// `advisories` are what there is to say of it already.
    fn convert(
        &mut self,
        window: WindowId,
        resource: PreviewResourceRef,
        format: OfficeFormat,
        content: VerifiedContent,
        advisories: Vec<OfficeAdvisory>,
        out: &mut Outcome,
    ) -> PreviewStatus {
        let kind = ContentKind::OfficeDocument { format };
        if let Some(rendition) = self.office_cache.get(&content.digest, format) {
            return PreviewStatus::Ready(ReadyPreview {
                kind,
                content: Some(content),
                body: PreviewBody::Office(rendition),
            });
        }
        let request = self.mint_request();
        let job = OfficeConversionJob {
            window,
            request,
            format,
            source_digest: content.digest,
            source_bytes: content.byte_len,
            limits: self.office_limits,
            cancel: CancellationToken::new(),
        };
        out.effects.push(Effect::ConvertOffice(job.clone()));
        if let Some(pane) = self.panes.get_mut(&window) {
            let stage = Stage::Converting { job: Box::new(job), content, pages: Vec::new(), advisories };
            pane.load = Some(Load { request, resource, kind, stage });
        }
        PreviewStatus::Converting { request, format, pages_ready: 0 }
    }

    /// The view of `window` has laid out its document, or its text is shown because it could not. A recording
    /// the system does not play has none. News of another one than it shows now changes nothing here.
    fn layout_ended(&mut self, window: WindowId, source_digest: Sha256Digest, is_drawn: bool, out: &mut Outcome) {
        let Some(pane) = self.panes.get_mut(&window) else { return };
        let shown = pane.layout().filter(|(_, _, content)| content.digest == source_digest);
        let Some((resource, format, content)) = shown.map(|(of, format, content)| (of.clone(), format, content)) else {
            return;
        };
        if is_drawn {
            pane.laid_out = Some(source_digest);
            return;
        }
        let status = match format {
            PageFormat::Office(format) => {
                self.convert(window, resource, format, content, vec![OfficeAdvisory::LayoutFailed], out)
            }
            PageFormat::Media(MediaFormat::Avif) => PreviewStatus::Unsupported,
            PageFormat::Media(format) if format.is_picture() => {
                let bytes = self.documents.document(&source_digest).unwrap_or_default();
                let body = PreviewBody::Image { summary: ImageSummary::of(&bytes), picture: PictureState::NotDecoded };
                PreviewStatus::Ready(ReadyPreview { kind: ContentKind::ImageMedia, content: Some(content), body })
            }
            PageFormat::Media(_) => PreviewStatus::Unsupported,
        };
        self.set_status(window, status);
    }

    /// Has the pixels of the image with `source_digest` decoded; its facts are shown meanwhile.
    fn decode(&mut self, window: WindowId, source_digest: Sha256Digest, out: &mut Outcome) -> PictureState {
        let request = self.mint_request();
        let job = PictureJob { window, request, source_digest, cancel: CancellationToken::new() };
        out.effects.push(Effect::DecodePicture(job.clone()));
        if let Some(pane) = self.panes.get_mut(&window) {
            pane.decoding = Some(job);
        }
        PictureState::Decoding(request)
    }

    #[allow(clippy::too_many_arguments, reason = "one delivery of pages is these facts together")]
    fn office_pages(
        &mut self,
        window: WindowId,
        request: PreviewRequestId,
        source_digest: &Sha256Digest,
        pages: Vec<RenderedPage>,
        advisories: Vec<OfficeAdvisory>,
        finished: bool,
        out: &mut Outcome,
    ) {
        let Some(pane) = self.panes.get_mut(&window) else { return };
        let Some(load) = pane.load.as_mut().filter(|load| load.request == request) else { return };
        let kind = load.kind;
        let Stage::Converting { job, content, pages: shown, advisories: notes } = &mut load.stage else { return };
        let max_pages = usize::try_from(job.limits.max_pages).unwrap_or(usize::MAX);
        let mut truncated = false;
        let mut mismatch = &job.source_digest != source_digest;
        for page in pages {
            if mismatch {
                break;
            }
            if usize::try_from(page.index).ok() != Some(shown.len()) {
                mismatch = true;
                break;
            }
            if shown.len() >= max_pages {
                truncated = true;
                break;
            }
            shown.push(page);
        }
        if mismatch {
            job.cancel.cancel();
            out.effects.push(Effect::CancelConversion { window, request });
            pane.load = None;
            pane.status = PreviewStatus::IntegrityMismatch;
            return;
        }
        for advisory in advisories {
            if !notes.contains(&advisory) {
                notes.push(advisory);
            }
        }
        if truncated {
            job.cancel.cancel();
            out.effects.push(Effect::CancelConversion { window, request });
            notes.push(OfficeAdvisory::PagesTruncated { shown: job.limits.max_pages });
        }
        if !(finished || truncated) {
            let pages_ready = u32::try_from(shown.len()).unwrap_or(u32::MAX);
            pane.status = PreviewStatus::Converting { request, format: job.format, pages_ready };
            return;
        }
        let rendition = OfficeRendition {
            source_digest: job.source_digest,
            format: job.format,
            pages: std::mem::take(shown),
            advisories: std::mem::take(notes),
        };
        let content = *content;
        pane.load = None;
        pane.status = PreviewStatus::Ready(ReadyPreview {
            kind,
            content: Some(content),
            body: PreviewBody::Office(rendition.clone()),
        });
        self.office_cache.insert(rendition);
    }

    fn place_native(
        &mut self,
        window: WindowId,
        mode: codepuppy_contracts::entities::SurfaceMode,
        bounds: NativeBounds,
    ) -> Result<(), DomainError> {
        let Some(pane) = self.panes.get(&window) else {
            self.placement.clear(window);
            return Ok(());
        };
        let fence = self.fence_of(pane);
        match pane.ready_web() {
            Some((profile, target)) => {
                let placement =
                    ActiveNativePlacement { profile, target: target.clone(), mode, bounds, zoom: pane.zoom, fence };
                self.placement.place(window, placement)?;
            }
            None => {
                self.placement.clear(window);
            }
        }
        Ok(())
    }

    /// Keeps the native slot only for the pane's ready web target under its current identity,
    /// then reports the change in what is visible.
    fn reconcile_native(&mut self, window: WindowId, before: &NativeView, out: &mut Outcome) {
        let current = self.placement.view(window);
        if let Some(slot) = &current.placement {
            let keep = self.panes.get(&window).is_some_and(|pane| {
                pane.ready_web().is_some_and(|(profile, target)| profile == slot.profile && target == &slot.target)
                    && slot.fence == self.fence_of(pane)
            });
            if !keep {
                self.placement.clear(window);
            }
        }
        let after = self.placement.view(window);
        if after.is_visible() && (!before.is_visible() || before.placement != after.placement) {
            if let Some(placement) = after.placement {
                out.effects.push(Effect::ShowNative { window, placement });
            }
        } else if before.is_visible() && !after.is_visible() {
            out.effects.push(Effect::HideNative { window });
        }
    }

    fn set_status(&mut self, window: WindowId, status: PreviewStatus) {
        if let Some(pane) = self.panes.get_mut(&window) {
            pane.status = status;
        }
    }

    fn take_load(&mut self, window: WindowId, request: PreviewRequestId) -> Option<Load> {
        let pane = self.panes.get_mut(&window)?;
        if pane.load.as_ref().is_some_and(|load| load.request == request) { pane.load.take() } else { None }
    }

    /// Stops the in-flight read or conversion of `window`; true when there was one.
    fn abort_load(&mut self, window: WindowId, out: &mut Outcome) -> bool {
        let Some(load) = self.panes.get_mut(&window).and_then(|pane| pane.load.take()) else { return false };
        match load.stage {
            Stage::Fetching { cancel } => {
                cancel.cancel();
                out.effects.push(Effect::CancelFetch { window, request: load.request });
            }
            Stage::Converting { job, .. } => {
                job.cancel.cancel();
                out.effects.push(Effect::CancelConversion { window, request: load.request });
            }
        }
        true
    }
}

/// Re-authorises `resource` under `fence`: spelling first, then the adapter, then the adapter's
/// answer against the request.
fn authorise(
    resource: &PreviewResourceRef,
    fence: &EpochFence,
    ports: &dyn Ports,
) -> Result<AuthorisedResource, DomainError> {
    if let PreviewResourceRef::WorkspaceFile { workspace_id, relative_path } = resource {
        WorkspaceRelativePath::parse(relative_path)?;
        if fence.workspace_id.as_ref() != Some(workspace_id) {
            return Err(DomainError::NotAuthorised);
        }
    }
    let grant = ports.authorise(resource, fence).map_err(|refusal| match refusal {
        DomainError::Unread(_) => refusal,
        _ => DomainError::NotAuthorised,
    })?;
    if !grant.fence.admits(fence) {
        return Err(DomainError::NotAuthorised);
    }
    let consistent = match (resource, &grant.plan) {
        (PreviewResourceRef::WorkspaceFile { .. }, ReadPlan::Bytes { .. }) => {
            grant.location.as_ref().is_some_and(|location| lies_within(&location.root, &location.real_path))
        }
        // A part of a message is a rich block or, like the report of a run, a text of its own.
        (PreviewResourceRef::RunArtifact { .. } | PreviewResourceRef::AnswerBlock { .. }, ReadPlan::Bytes { .. })
        | (PreviewResourceRef::RichBlock { .. }, ReadPlan::RichBlock { .. } | ReadPlan::Bytes { .. }) => true,
        (PreviewResourceRef::McpAppView { view_id }, ReadPlan::McpApp { view_id: granted }) => view_id == granted,
        _ => false,
    };
    if consistent { Ok(grant) } else { Err(DomainError::NotAuthorised) }
}

/// What a pane says of an entry it may not show, or that is not there to be shown.
fn refused_status(refusal: &DomainError) -> PreviewStatus {
    match refusal {
        DomainError::Unread(error) => unread_status(*error),
        _ => PreviewStatus::BlockedNotAuthorised,
    }
}

const fn unread_status(error: PreviewReadError) -> PreviewStatus {
    match error {
        PreviewReadError::NotFound => PreviewStatus::Failed(PreviewFailure::Gone),
        PreviewReadError::NoPermission => PreviewStatus::Failed(PreviewFailure::NoPermission),
        PreviewReadError::TooLarge => PreviewStatus::Failed(PreviewFailure::TooLarge),
        PreviewReadError::Io => PreviewStatus::Failed(PreviewFailure::FetchFailed),
        PreviewReadError::NotAFile => PreviewStatus::Unsupported,
        PreviewReadError::NotContained => PreviewStatus::BlockedNotAuthorised,
    }
}

fn failure_status(error: &DomainError) -> PreviewStatus {
    match error {
        DomainError::TooLarge => PreviewStatus::Failed(PreviewFailure::TooLarge),
        _ => PreviewStatus::IntegrityMismatch,
    }
}
