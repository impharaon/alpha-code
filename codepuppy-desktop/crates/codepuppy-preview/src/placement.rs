//! The single dynamic native web view per window (ADR-058 decision 3).
//!
//! Each window has one slot. At most one native web view (HTML preview or MCP application) is
//! placed in it; placing another replaces it. The view is shown only while nothing covers it: an
//! open popover, modal, menu or command palette occludes it, a different top-level mode or page hides
//! it, and a minimised window minimises it. Native views draw above the window's own UI, so hiding is
//! the only way an overlay stays visible. When the region becomes visible again the focus target
//! saved at the moment it was covered is handed back.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{
    A11yNodeKey, McpAppViewId, OcclusionState, PreviewResourceRef, SurfaceMode, WebSurfaceProfile, WindowId,
};
use codepuppy_contracts::primitives::{EpochFence, Sha256Digest};

use crate::DomainError;
use crate::content::PageFormat;

/// Placement rectangle in logical pixels of the window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct NativeBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// What a native web view shows.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum NativeTarget {
    /// Verified document bytes served to the preview sandbox by digest: HTML, a rich block or, with its
    /// `format`, a document that is laid out or played there.
    Document { resource: PreviewResourceRef, digest: Sha256Digest, format: Option<PageFormat> },
    /// A live MCP application view.
    McpApp { view_id: McpAppViewId },
}

/// How large a document stands in its view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PageZoom {
    /// As wide as the view.
    #[default]
    FitWidth,
    Percent(u16),
}

impl PageZoom {
    pub const ACTUAL_SIZE: Self = Self::Percent(100);
    /// The sizes there are, in percent.
    const STEPS: [u16; 12] = [50, 67, 75, 90, 100, 110, 125, 150, 175, 200, 250, 300];

    const fn percent(self) -> u16 {
        match self {
            Self::FitWidth => 100,
            Self::Percent(percent) => percent,
        }
    }

    /// The next size above this one, counted from the actual size when it fits the width.
    pub fn larger(self) -> Option<Self> {
        Self::STEPS.into_iter().find(|step| *step > self.percent()).map(Self::Percent)
    }

    pub fn smaller(self) -> Option<Self> {
        Self::STEPS.into_iter().rev().find(|step| *step < self.percent()).map(Self::Percent)
    }
}

/// The view placed in a window's slot.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ActiveNativePlacement {
    pub profile: WebSurfaceProfile,
    pub target: NativeTarget,
    /// The mode the view belongs to; any other mode hides it.
    pub mode: SurfaceMode,
    pub bounds: NativeBounds,
    pub zoom: PageZoom,
    /// The authorisation the view was placed under.
    pub fence: EpochFence,
}

/// Window UI drawn above the content that a native view would otherwise cover.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OverlayKind {
    Popover,
    Modal,
    Menu,
    CommandPalette,
}

/// What a window's native region currently does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeView {
    pub placement: Option<ActiveNativePlacement>,
    pub occlusion: OcclusionState,
}

impl NativeView {
    /// True when a native view is placed and nothing covers it.
    pub fn is_visible(&self) -> bool {
        self.placement.is_some() && self.occlusion == OcclusionState::Visible
    }
}

/// Result of a change that may uncover the region.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OcclusionChange {
    pub view: NativeView,
    /// The focus target saved when the region was covered, handed back once it is visible.
    pub restore_focus: Option<A11yNodeKey>,
}

#[derive(Clone, Debug)]
struct WindowSlot {
    slot: Option<ActiveNativePlacement>,
    mode: SurfaceMode,
    overlays: Vec<OverlayKind>,
    /// The window draws the region the view is placed over.
    is_drawn: bool,
    minimized: bool,
    saved_focus: Option<A11yNodeKey>,
}

impl Default for WindowSlot {
    fn default() -> Self {
        Self {
            slot: None,
            mode: SurfaceMode::Chat,
            overlays: Vec::new(),
            is_drawn: true,
            minimized: false,
            saved_focus: None,
        }
    }
}

impl WindowSlot {
    fn occlusion(&self) -> OcclusionState {
        if self.minimized {
            OcclusionState::Minimized
        } else if !self.is_drawn || self.slot.as_ref().is_some_and(|slot| slot.mode != self.mode) {
            OcclusionState::Hidden
        } else if !self.overlays.is_empty() {
            OcclusionState::Occluded
        } else {
            OcclusionState::Visible
        }
    }

    fn view(&self) -> NativeView {
        NativeView { placement: self.slot.clone(), occlusion: self.occlusion() }
    }

    /// Applies `change`, saving `focus` when the region stops being visible and returning the
    /// saved target when it becomes visible again.
    fn transition(&mut self, focus: Option<A11yNodeKey>, change: impl FnOnce(&mut Self)) -> OcclusionChange {
        let before = self.occlusion();
        change(self);
        let after = self.occlusion();
        let mut restore_focus = None;
        if before == OcclusionState::Visible && after != OcclusionState::Visible {
            if self.saved_focus.is_none() {
                self.saved_focus = focus;
            }
        } else if before != OcclusionState::Visible && after == OcclusionState::Visible {
            restore_focus = self.saved_focus.take();
        }
        OcclusionChange { view: self.view(), restore_focus }
    }
}

/// Owner of every window's native slot.
#[derive(Clone, Debug, Default)]
pub struct NativePlacementCoordinator {
    windows: BTreeMap<WindowId, WindowSlot>,
}

impl NativePlacementCoordinator {
    pub fn view(&self, window: WindowId) -> NativeView {
        self.windows
            .get(&window)
            .map_or(NativeView { placement: None, occlusion: OcclusionState::Visible }, WindowSlot::view)
    }

    /// Places `placement` in `window`'s slot, replacing whatever was there. Only the HTML preview
    /// and MCP application sandboxes are placed in a window.
    pub fn place(&mut self, window: WindowId, placement: ActiveNativePlacement) -> Result<NativeView, DomainError> {
        let allowed = matches!(
            (&placement.profile, &placement.target),
            (WebSurfaceProfile::HtmlPreviewSandbox, NativeTarget::Document { .. })
                | (WebSurfaceProfile::McpAppSandbox, NativeTarget::McpApp { .. })
        );
        if !allowed {
            return Err(DomainError::UnsupportedProfile);
        }
        let entry = self.windows.entry(window).or_default();
        entry.slot = Some(placement);
        Ok(entry.view())
    }

    /// The document in `window`'s slot stands at `zoom` now.
    pub fn zoom(&mut self, window: WindowId, zoom: PageZoom) {
        if let Some(placement) = self.windows.get_mut(&window).and_then(|entry| entry.slot.as_mut()) {
            placement.zoom = zoom;
        }
    }

    /// Empties `window`'s slot.
    pub fn clear(&mut self, window: WindowId) -> NativeView {
        match self.windows.get_mut(&window) {
            Some(entry) => {
                entry.slot = None;
                entry.view()
            }
            None => self.view(window),
        }
    }

    /// An overlay opened above `window`'s content; `focus` is where focus was before it opened.
    pub fn open_overlay(
        &mut self,
        window: WindowId,
        overlay: OverlayKind,
        focus: Option<A11yNodeKey>,
    ) -> OcclusionChange {
        self.windows.entry(window).or_default().transition(focus, |entry| entry.overlays.push(overlay))
    }

    /// The most recent overlay of `overlay`'s kind closed.
    pub fn close_overlay(&mut self, window: WindowId, overlay: OverlayKind) -> OcclusionChange {
        self.windows.entry(window).or_default().transition(None, |entry| {
            if let Some(position) = entry.overlays.iter().rposition(|open| *open == overlay) {
                entry.overlays.remove(position);
            }
        })
    }

    /// The window switched to `mode`; `focus` is where focus was before the switch.
    pub fn set_mode(&mut self, window: WindowId, mode: SurfaceMode, focus: Option<A11yNodeKey>) -> OcclusionChange {
        self.windows.entry(window).or_default().transition(focus, |entry| entry.mode = mode)
    }

    /// Whether `window` draws the region of its native view; one that never said otherwise does.
    pub fn is_drawn(&self, window: WindowId) -> bool {
        self.windows.get(&window).is_none_or(|entry| entry.is_drawn)
    }

    /// The window began or ceased to draw the region of its native view.
    pub fn set_drawn(&mut self, window: WindowId, is_drawn: bool) -> OcclusionChange {
        self.windows.entry(window).or_default().transition(None, |entry| entry.is_drawn = is_drawn)
    }

    pub fn set_minimized(&mut self, window: WindowId, minimized: bool) -> NativeView {
        let entry = self.windows.entry(window).or_default();
        entry.minimized = minimized;
        entry.view()
    }

    pub fn close_window(&mut self, window: WindowId) {
        self.windows.remove(&window);
    }
}
