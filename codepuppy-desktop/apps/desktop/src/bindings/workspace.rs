//! Workspace binding: the workspace page, the memory projection a window edits, and where a
//! deep link lands. The memory domain owns the files and their revisions; the deep-link queue
//! owns ordering and single delivery. This binding only projects and forwards.

use std::sync::Arc;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::ports::{ClockPort, MonotonicInstant};
use codepuppy_contracts::primitives::{MutationFailure, ResourceLease, RevisionToken, UtcTimestamp};
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};
use codepuppy_workspace::{
    DeepLinkRoute, DomainError as WorkspaceError, ExtensionDeepLinkTab, MemoryCommitError, MemoryError, MemoryPorts,
    MemoryProjection, MemoryScope, MemoryService, SettingsSectionId, WorkspaceFsPorts, WorkspaceService,
};
use feature_settings::{MemoryCandidateView, MemoryProjectionStatus, MemoryProjectionView, SettingsSectionTab};
use feature_workspace::ViewProps as WorkspaceProps;

use crate::shell::Surface;

/// Memory storage behind one trait object, so the service is the same type whichever store the
/// composition root chose.
pub struct MemoryPortsBox(pub Box<dyn MemoryPorts>);

impl MemoryPorts for MemoryPortsBox {
    fn read_memory(&self, scope: &MemoryScope) -> Result<RawReadOutcome, StorageFailure> {
        self.0.read_memory(scope)
    }

    fn commit_memory(
        &self,
        scope: &MemoryScope,
        expected: Option<&RevisionToken>,
        bytes: &[u8],
    ) -> Result<(), MutationFailure<MemoryCommitError>> {
        self.0.commit_memory(scope, expected, bytes)
    }
}

/// Workspace identity as this build resolves it: a directory names a workspace only when it is
/// already a canonical absolute path. Nothing is read from the disk, so a link spelled
/// differently opens its own workspace until the platform resolves real paths; and no resource
/// lease is taken yet, so there is nothing to release.
#[derive(Clone, Copy, Debug, Default)]
pub struct LexicalWorkspaces;

impl WorkspaceFsPorts for LexicalWorkspaces {
    fn resolve_realpath(&self, raw: &str) -> Result<CanonicalDirectory, StorageFailure> {
        CanonicalDirectory::new(raw).map_err(|_| StorageFailure::NotAFile)
    }
}

impl codepuppy_workspace::Ports for LexicalWorkspaces {
    fn release_lease(&self, _lease: &ResourceLease) -> Result<(), WorkspaceError> {
        Ok(())
    }
}

/// The workspace registry of one desktop host.
pub type DesktopWorkspaces = WorkspaceService<LexicalWorkspaces>;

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
    /// The window's own writes still with the memory worker.
    pub writing: usize,
    /// The last write of this window refused for a reason other than a conflict.
    pub refused: Option<MemoryError>,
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
        self.refused = None;
        self.base = current.ok();
    }

    /// The result of this window's own write. A text typed while the write was in flight stays.
    pub fn written(&mut self, saved_text: Option<&str>, result: Result<MemoryProjection, MemoryError>) {
        self.writing = self.writing.saturating_sub(1);
        match result {
            Ok(projection) => {
                if self.draft.as_deref() == saved_text {
                    self.draft = None;
                }
                self.base = Some(projection);
                self.conflict = false;
                self.refused = None;
            }
            Err(conflict @ MemoryError::RevisionConflict { .. }) => self.observe(Err(conflict)),
            Err(error) => self.refused = Some(error),
        }
    }

    pub fn view(&self) -> MemoryProjectionView {
        let Some(base) = &self.base else {
            return MemoryProjectionView {
                status: MemoryProjectionStatus::Unavailable,
                text: String::new(),
                candidates: Vec::new(),
            };
        };
        let status = if self.conflict {
            MemoryProjectionStatus::Conflict
        } else if self.writing > 0 {
            MemoryProjectionStatus::Pending
        } else {
            MemoryProjectionStatus::Synced
        };
        let candidates = base
            .candidates
            .iter()
            .map(|entry| MemoryCandidateView { id: entry.id.as_str().to_owned(), text: entry.text.clone() })
            .collect();
        MemoryProjectionView { status, text: self.draft.clone().unwrap_or_else(|| base.text.clone()), candidates }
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
/// this build (the link is still consumed: it is never replayed). Every route has a page now: a
/// chat link opens the conversation, an extensions link the Customization Center, an automations
/// link the automations page and a settings link the settings page.
pub fn landing(route: &DeepLinkRoute) -> Option<(Surface, Option<SettingsSectionTab>)> {
    match route {
        DeepLinkRoute::OpenChat { .. } => Some((Surface::Conversation, None)),
        DeepLinkRoute::OpenSettings { section } => Some((Surface::Settings, section.map(settings_tab))),
        DeepLinkRoute::OpenExtensions { .. } => Some((Surface::Customization, None)),
        DeepLinkRoute::OpenAutomations { .. } => Some((Surface::Automations, None)),
        // The account flow takes the callback before any window sees it.
        DeepLinkRoute::AuthCallback { .. } => Some((Surface::Account, None)),
    }
}

/// The Customization Center channel an extensions link's tab opens.
pub const fn extension_channel(tab: ExtensionDeepLinkTab) -> feature_customization::CustomizationChannel {
    use feature_customization::CustomizationChannel;
    match tab {
        ExtensionDeepLinkTab::Connectors => CustomizationChannel::Connectors,
        ExtensionDeepLinkTab::Skills => CustomizationChannel::Skills,
        ExtensionDeepLinkTab::Agents => CustomizationChannel::Agents,
        ExtensionDeepLinkTab::Packages => CustomizationChannel::Packages,
    }
}

/// What the engine adapter reported about one workspace's files and changes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkspaceFacts {
    pub files: Vec<feature_workspace::FileTreeItemView>,
    pub changes: Vec<feature_workspace::ChangedFileView>,
    /// Hunks of each changed path.
    pub hunks: std::collections::BTreeMap<String, Vec<feature_workspace::UnifiedDiffHunkView>>,
}

/// The window-local choices of the workspace page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkspaceWindow {
    pub tab: feature_workspace::WorkspaceTab,
    pub selected_file: Option<String>,
    pub selected_change: Option<String>,
    pub selected_terminal: Option<codepuppy_contracts::primitives::LeaseId>,
}

const fn preview_format(kind: &codepuppy_preview::ContentKind) -> feature_workspace::PreviewFormat {
    use codepuppy_preview::{ContentKind, OfficeFormat};
    use feature_workspace::{OfficeKindView, PreviewFormat};
    match kind {
        ContentKind::PlainCodeOrDiff => PreviewFormat::Code,
        ContentKind::MarkdownDoc => PreviewFormat::Markdown,
        ContentKind::ImageMedia => PreviewFormat::Image,
        ContentKind::OfficeDocument { format: OfficeFormat::Docx } => PreviewFormat::Office(OfficeKindView::Docx),
        ContentKind::OfficeDocument { format: OfficeFormat::Xlsx } => PreviewFormat::Office(OfficeKindView::Xlsx),
        ContentKind::OfficeDocument { format: OfficeFormat::Pptx } => PreviewFormat::Office(OfficeKindView::Pptx),
        ContentKind::OfficeDocument { format: OfficeFormat::Pdf } => PreviewFormat::Office(OfficeKindView::Pdf),
        ContentKind::SandboxedHtml | ContentKind::RichBlock { .. } => PreviewFormat::HtmlSandbox,
        ContentKind::McpInteractiveApp => PreviewFormat::McpApp,
    }
}

/// The preview pane of one window, from the preview domain's pane.
pub fn preview_pane(pane: Option<&codepuppy_preview::PaneSnapshot>) -> feature_workspace::PreviewPaneView {
    use codepuppy_preview::{IntegrityStatus, PreviewBody, PreviewStatus};
    use feature_workspace::{IntegrityBadge, PreviewBodyView, PreviewPaneState, PreviewPaneView};
    let Some(pane) = pane else { return PreviewPaneView::default() };
    let state = match &pane.status {
        PreviewStatus::Empty => PreviewPaneState::Empty,
        PreviewStatus::Loading { kind, progress, .. } => {
            PreviewPaneState::Loading { format: Some(preview_format(kind)), percent: progress.percent() }
        }
        PreviewStatus::Converting { format, .. } => PreviewPaneState::Loading {
            format: Some(preview_format(&codepuppy_preview::ContentKind::OfficeDocument { format: *format })),
            percent: None,
        },
        PreviewStatus::Ready(ready) => PreviewPaneState::Ready {
            format: preview_format(&ready.kind),
            integrity: ready.content.as_ref().map(|content| match content.status {
                IntegrityStatus::Verified => IntegrityBadge::Verified,
                IntegrityStatus::Unverified => IntegrityBadge::Unverified,
            }),
            body: match &ready.body {
                PreviewBody::Text { text, .. } => PreviewBodyView::Text { text: text.clone() },
                PreviewBody::Image | PreviewBody::Office(_) => PreviewBodyView::Canvas,
                PreviewBody::Web { .. } => PreviewBodyView::NativeSurface,
            },
        },
        PreviewStatus::BlockedNotAuthorised => PreviewPaneState::NotAuthorised,
        PreviewStatus::IntegrityMismatch => PreviewPaneState::IntegrityMismatch,
        PreviewStatus::Unsupported => PreviewPaneState::Unsupported,
        PreviewStatus::Failed(_) => PreviewPaneState::Failed,
    };
    PreviewPaneView { can_back: pane.can_go_back(), can_forward: pane.can_go_forward(), state }
}

/// What the workspace page reads besides the window's own choices.
#[derive(Clone, Copy, Debug)]
pub struct WorkspaceSources<'a> {
    /// What the engine adapter reported about the workspace's files and changes.
    pub facts: Option<&'a WorkspaceFacts>,
    /// The workspace's terminal leases.
    pub terminals: &'a [ResourceLease],
    /// Leases whose terminal a PTY backend confirmed is running.
    pub running: &'a std::collections::BTreeSet<codepuppy_contracts::primitives::LeaseId>,
}

/// The full workspace page of a window. A terminal shows as running only when a PTY backend
/// confirmed it; a lease no backend took is shown as not running, never as a live shell.
pub fn page_props(
    directory: Option<&CanonicalDirectory>,
    window: &WorkspaceWindow,
    sources: WorkspaceSources<'_>,
    pane: Option<&codepuppy_preview::PaneSnapshot>,
) -> feature_workspace::WorkspacePageProps {
    let WorkspaceSources { facts, terminals, running } = sources;
    let mut props = feature_workspace::WorkspacePageProps::for_directory(directory.cloned());
    props.tab = window.tab;
    props.selected_file.clone_from(&window.selected_file);
    props.selected_change.clone_from(&window.selected_change);
    if let Some(facts) = facts {
        props.files.clone_from(&facts.files);
        props.changes.clone_from(&facts.changes);
        if let Some(change) = &window.selected_change {
            props.hunks = facts.hunks.get(change).cloned().unwrap_or_default();
        }
    }
    props.terminals = terminals
        .iter()
        .enumerate()
        .map(|(index, lease)| feature_workspace::TerminalTabView {
            lease: lease.clone(),
            title: format!("{}", index + 1),
            running: running.contains(&lease.lease_id),
        })
        .collect();
    props.selected_terminal = window.selected_terminal.or_else(|| terminals.first().map(|lease| lease.lease_id));
    props.preview = preview_pane(pane);
    props
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::collections::BTreeSet;

    use codepuppy_contracts::primitives::{LeaseGeneration, LeaseId, LeaseOwner, ResourceLease};

    use super::*;

    #[test]
    fn a_terminal_shows_as_running_only_once_its_backend_confirmed_it() {
        let lease = |id: u64| ResourceLease {
            lease_id: LeaseId::new(id),
            owner: LeaseOwner::Application,
            generation: LeaseGeneration::new(1),
        };
        let terminals = [lease(1), lease(2)];
        let running: BTreeSet<LeaseId> = [LeaseId::new(2)].into();
        let sources = WorkspaceSources { facts: None, terminals: &terminals, running: &running };
        let props = page_props(None, &WorkspaceWindow::default(), sources, None);
        let shown: Vec<(u64, bool)> =
            props.terminals.iter().map(|tab| (tab.lease.lease_id.get(), tab.running)).collect();
        assert_eq!(shown, [(1, false), (2, true)], "a lease no backend took is not a live shell");
    }
}
