//! Workspace binding: the workspace page and its preview pane. The workspace and preview domains
//! own the files, leases and panes; this binding only projects them.

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::primitives::ResourceLease;

use crate::application::WorkspaceFacts;
use crate::windows::WorkspaceWindow;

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
) -> feature_workspace::ViewProps {
    let WorkspaceSources { facts, terminals, running } = sources;
    let mut props = feature_workspace::ViewProps::for_directory(directory.cloned());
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
