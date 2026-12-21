//! Workspace binding: the workspace page, the memory projection a window edits, and where a
//! deep link lands. The memory domain owns the files and their revisions; the deep-link queue
//! owns ordering and single delivery. This binding only projects and forwards.

use std::sync::Arc;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::ports::{ClockPort, MonotonicInstant};
use codepuppy_contracts::primitives::{MutationFailure, UtcTimestamp};
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};
use codepuppy_workspace::{
    DeepLinkRoute, MemoryError, MemoryPorts, MemoryProjection, MemoryScope, MemoryService, SettingsSectionId,
};
use feature_settings::{MemoryProjectionStatus, MemoryProjectionView, SettingsSectionTab};
use feature_workspace::ViewProps as WorkspaceProps;

use crate::shell::Surface;

/// Memory storage behind one trait object, so the service is the same type whichever store the
/// composition root chose.
pub struct MemoryPortsBox(pub Box<dyn MemoryPorts>);

impl MemoryPorts for MemoryPortsBox {
    fn read_memory(&self, scope: &MemoryScope) -> Result<RawReadOutcome, StorageFailure> {
        self.0.read_memory(scope)
    }

    fn commit_memory(&self, scope: &MemoryScope, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        self.0.commit_memory(scope, bytes)
    }
}

/// The host clock handed to services that take a clock by value.
#[derive(Clone)]
pub struct SharedClock(pub Arc<dyn ClockPort>);

impl ClockPort for SharedClock {
    fn now_utc(&self) -> UtcTimestamp {
        self.0.now_utc()
    }

    fn monotonic(&self) -> MonotonicInstant {
        self.0.monotonic()
    }
}

/// The memory domain of one desktop host.
pub type DesktopMemory = MemoryService<MemoryPortsBox, SharedClock>;

/// What one window shows of the memory projection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WindowMemory {
    /// The projection the window's draft is based on; `None` while it cannot be read.
    pub base: Option<MemoryProjection>,
    /// The window's unsaved text; `None` shows the base text.
    pub draft: Option<String>,
    /// The memory changed elsewhere while the window held a draft (or a save was refused for it).
    pub conflict: bool,
}

impl WindowMemory {
    /// Adopts a fresh read: a window without a draft simply shows it; a window with a draft keeps
    /// its text and is told the memory changed underneath it.
    pub fn observe(&mut self, current: Result<MemoryProjection, MemoryError>) {
        match current {
            Ok(projection) => {
                let moved = self.base.as_ref().is_some_and(|base| base.revision != projection.revision);
                if self.draft.is_some() && moved {
                    self.conflict = true;
                } else if self.draft.is_none() {
                    self.base = Some(projection);
                    self.conflict = false;
                }
            }
            Err(MemoryError::RevisionConflict { current }) => {
                self.conflict = true;
                if self.draft.is_none() {
                    self.base = Some(*current);
                }
            }
            Err(_) => {
                if self.draft.is_none() {
                    self.base = None;
                }
            }
        }
    }

    /// Throws the draft away and shows `current`.
    pub fn reload(&mut self, current: Result<MemoryProjection, MemoryError>) {
        self.draft = None;
        self.conflict = false;
        self.base = current.ok();
    }

    pub fn view(&self) -> MemoryProjectionView {
        let Some(base) = &self.base else {
            return MemoryProjectionView { status: MemoryProjectionStatus::Unavailable, text: String::new() };
        };
        let status = if self.conflict { MemoryProjectionStatus::Conflict } else { MemoryProjectionStatus::Synced };
        MemoryProjectionView { status, text: self.draft.clone().unwrap_or_else(|| base.text.clone()) }
    }
}

pub fn workspace_props(directory: &CanonicalDirectory) -> WorkspaceProps {
    WorkspaceProps { directory: Some(directory.clone()) }
}

/// Settings tab a deep-link section opens. Sections the page does not have land on the tab
/// whose content they belong to.
pub const fn settings_tab(section: SettingsSectionId) -> SettingsSectionTab {
    match section {
        SettingsSectionId::General | SettingsSectionId::Diagnostics | SettingsSectionId::Runtimes => {
            SettingsSectionTab::General
        }
        SettingsSectionId::Appearance => SettingsSectionTab::Appearance,
        SettingsSectionId::Notifications => SettingsSectionTab::Notifications,
        SettingsSectionId::Shortcuts => SettingsSectionTab::Keybinds,
        SettingsSectionId::Account | SettingsSectionId::ToolsNetwork => SettingsSectionTab::Endpoints,
        SettingsSectionId::Models => SettingsSectionTab::Models,
        SettingsSectionId::Memory => SettingsSectionTab::Memory,
    }
}

/// Where a delivered deep link takes the window, or `None` when its domain is not connected in
/// this build (the link is still consumed: it is never replayed).
pub fn landing(route: &DeepLinkRoute) -> Option<(Surface, Option<SettingsSectionTab>)> {
    match route {
        DeepLinkRoute::OpenChat { .. } => Some((Surface::Models, None)),
        DeepLinkRoute::OpenSettings { section } => Some((Surface::Settings, section.map(settings_tab))),
        DeepLinkRoute::OpenExtensions { .. } | DeepLinkRoute::OpenAutomations { .. } => None,
        // The account flow takes the callback before any window sees it.
        DeepLinkRoute::AuthCallback { .. } => Some((Surface::Account, None)),
    }
}
