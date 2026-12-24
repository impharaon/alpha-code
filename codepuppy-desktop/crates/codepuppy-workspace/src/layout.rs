//! How the user arranged the sidebar: which projects are put away or folded, whether it is closed and how wide
//! it is. It is a part of the application state document and holds nothing of any project itself.

use std::collections::BTreeSet;

use codepuppy_contracts::entities::CanonicalDirectory;
use serde::{Deserialize, Serialize};

/// The sidebar and the size of the windows as the user left them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct SidebarLayoutV1 {
    /// Projects the user put away, in the order that was done. Nothing of them is deleted.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub archived_projects: Vec<CanonicalDirectory>,
    /// Projects whose chats are folded.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub folded_projects: BTreeSet<CanonicalDirectory>,
    pub is_closed: bool,
    /// In points; `None` until the user drags its edge.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u16>,
    /// How large every window is drawn, in percent; `None` is as it was made.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zoom: Option<u16>,
}

/// One step of the size everything is drawn in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoomStep {
    Reset,
    In,
    Out,
}

const FULL_SIZE: u16 = 100;
const ZOOM_STEP: u16 = 20;
/// The least and the most of it, in percent.
const ZOOM_BOUNDS: (u16, u16) = (20, 1000);

/// One change of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LayoutChange {
    FoldProject {
        folder: CanonicalDirectory,
        is_folded: bool,
    },
    ArchiveProject(CanonicalDirectory),
    RestoreProject(CanonicalDirectory),
    RestoreEveryProject,
    CloseSidebar(bool),
    ResizeSidebar(u16),
    /// In percent.
    Zoom(u16),
}

impl SidebarLayoutV1 {
    /// Whether nobody arranged anything yet.
    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn change(&mut self, change: LayoutChange) {
        match change {
            LayoutChange::FoldProject { folder, is_folded: true } => {
                self.folded_projects.insert(folder);
            }
            LayoutChange::FoldProject { folder, is_folded: false } => {
                self.folded_projects.remove(&folder);
            }
            LayoutChange::ArchiveProject(folder) => {
                if !self.archived_projects.contains(&folder) {
                    self.archived_projects.push(folder);
                }
            }
            LayoutChange::RestoreProject(folder) => {
                self.archived_projects.retain(|archived| *archived != folder);
            }
            LayoutChange::RestoreEveryProject => self.archived_projects.clear(),
            LayoutChange::CloseSidebar(is_closed) => self.is_closed = is_closed,
            LayoutChange::ResizeSidebar(width) => self.width = Some(width),
            LayoutChange::Zoom(percent) => self.zoom = (percent != FULL_SIZE).then_some(percent),
        }
    }

    /// How large every window is drawn, in percent.
    pub fn zoom_percent(&self) -> u16 {
        let (least, most) = ZOOM_BOUNDS;
        self.zoom.unwrap_or(FULL_SIZE).clamp(least, most)
    }

    /// How large it is after `step`, in percent.
    pub fn zoomed(&self, step: ZoomStep) -> u16 {
        let (least, most) = ZOOM_BOUNDS;
        let now = self.zoom_percent();
        match step {
            ZoomStep::Reset => FULL_SIZE,
            ZoomStep::In => (now + ZOOM_STEP).min(most),
            ZoomStep::Out => now.saturating_sub(ZOOM_STEP).max(least),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_project_that_was_put_away_comes_back_as_it_was() {
        let folder = |path: &str| CanonicalDirectory::new(path).unwrap();
        let mut layout = SidebarLayoutV1::default();
        assert_eq!(serde_json::to_string(&layout).unwrap(), r#"{"isClosed":false}"#);
        layout.change(LayoutChange::FoldProject { folder: folder("/work/a"), is_folded: true });
        for path in ["/work/b", "/work/a", "/work/b"] {
            layout.change(LayoutChange::ArchiveProject(folder(path)));
        }
        layout.change(LayoutChange::CloseSidebar(true));
        layout.change(LayoutChange::ResizeSidebar(300));
        let stored = serde_json::to_string(&layout).unwrap();
        assert_eq!(
            stored,
            r#"{"archivedProjects":["/work/b","/work/a"],"foldedProjects":["/work/a"],"isClosed":true,"width":300}"#
        );
        assert_eq!(serde_json::from_str::<SidebarLayoutV1>(&stored).unwrap(), layout);

        layout.change(LayoutChange::RestoreProject(folder("/work/a")));
        assert_eq!(layout.archived_projects, [folder("/work/b")]);
        assert!(layout.folded_projects.contains(&folder("/work/a")));
        layout.change(LayoutChange::RestoreEveryProject);
        layout.change(LayoutChange::FoldProject { folder: folder("/work/a"), is_folded: false });
        assert_eq!((layout.archived_projects.len(), layout.folded_projects.len()), (0, 0));
    }

    #[test]
    fn the_size_goes_in_steps_between_its_bounds_and_is_kept() {
        let mut layout = SidebarLayoutV1::default();
        let mut go = |step| {
            layout.change(LayoutChange::Zoom(layout.zoomed(step)));
            layout.zoom_percent()
        };
        assert_eq!([ZoomStep::In, ZoomStep::In, ZoomStep::Out].map(&mut go), [120, 140, 120]);
        assert_eq!((0..60).map(|_| go(ZoomStep::In)).max(), Some(1000));
        assert_eq!((0..60).map(|_| go(ZoomStep::Out)).min(), Some(20));
        assert_eq!(go(ZoomStep::In), 40);
        let stored = serde_json::to_string(&layout).unwrap();
        assert_eq!(stored, r#"{"isClosed":false,"zoom":40}"#);
        assert_eq!(serde_json::from_str::<SidebarLayoutV1>(&stored).unwrap(), layout);
        layout.change(LayoutChange::Zoom(layout.zoomed(ZoomStep::Reset)));
        assert_eq!(layout, SidebarLayoutV1::default());
        // A number nobody could have chosen is the nearest one.
        layout.zoom = Some(5);
        assert_eq!(layout.zoom_percent(), 20);
    }
}
