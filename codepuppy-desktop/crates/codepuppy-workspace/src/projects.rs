//! The projects the user opened (`child-process-write-fence` BR-03, BR-05).
//!
//! Whoever takes a window to a folder by their own hand has opened it for whatever works for them: chosen in
//! the panel, typed, dropped, named as the application was started, or with a chat of it picked from a list.
//! It is written there without a question from then on, in this run and in the next ones, until the user closes
//! the folder everywhere. A folder only a link named is opened by nobody.
//!
//! The document is the one the released client keeps (`packages/ui-mac/src/main/process-fence-workspaces.ts`),
//! in a place no fenced program writes.

use std::path::Path;

use codepuppy_contracts::entities::CanonicalDirectory;
use serde::{Deserialize, Serialize};

use crate::app_state::AppStateVersion;

/// The folders the user opened by their real paths, the one opened last first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenedProjects {
    v: AppStateVersion,
    workspaces: Vec<CanonicalDirectory>,
}

/// What the user did to one of their projects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectChange {
    Opened(CanonicalDirectory),
    /// In the last place it was open in. Those around it and in it stay.
    Closed(CanonicalDirectory),
}

impl OpenedProjects {
    /// The document as it was stored; `None` for one that is not whole. Nothing of such a one counts.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        serde_json::from_slice(bytes).ok()
    }

    pub fn encode(&self) -> Result<Vec<u8>, serde_json::Error> {
        let mut bytes = serde_json::to_vec(self)?;
        bytes.push(b'\n');
        Ok(bytes)
    }

    pub fn folders(&self) -> &[CanonicalDirectory] {
        &self.workspaces
    }

    /// Whether `folder` is one of them or lies in one.
    pub fn holds(&self, folder: &CanonicalDirectory) -> bool {
        self.workspaces.iter().any(|project| Path::new(folder.as_str()).starts_with(project.as_str()))
    }

    pub fn apply(&mut self, change: &ProjectChange) {
        let (ProjectChange::Opened(folder) | ProjectChange::Closed(folder)) = change;
        self.workspaces.retain(|project| project != folder);
        if matches!(change, ProjectChange::Opened(_)) {
            self.workspaces.insert(0, folder.clone());
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn folder(path: &str) -> CanonicalDirectory {
        CanonicalDirectory::new(path).unwrap()
    }

    #[test]
    fn a_project_holds_what_lies_in_it_until_it_is_closed_and_no_folder_beside_it() {
        let mut projects = OpenedProjects::default();
        for path in ["/work/a", "/work/b", "/work/a"] {
            projects.apply(&ProjectChange::Opened(folder(path)));
        }
        assert_eq!(projects.folders(), [folder("/work/a"), folder("/work/b")], "the last one first, each once");
        assert!(projects.holds(&folder("/work/a")) && projects.holds(&folder("/work/a/src")));
        assert!(!projects.holds(&folder("/work/ab")) && !projects.holds(&folder("/work")));
        projects.apply(&ProjectChange::Closed(folder("/work/a")));
        assert!(!projects.holds(&folder("/work/a/src")) && projects.holds(&folder("/work/b")));
    }

    /// The bytes `writeWorkspaceTruth` writes, and what `readWorkspaceTruth` refuses as a whole.
    #[test]
    fn the_document_is_the_one_of_the_released_client_and_a_broken_one_opens_nothing() {
        let written = b"{\"v\":1,\"workspaces\":[\"/work/a\",\"/work/b\"]}\n";
        let projects = OpenedProjects::decode(written).unwrap();
        assert_eq!(projects.folders(), [folder("/work/a"), folder("/work/b")]);
        assert_eq!(projects.encode().unwrap(), written);
        for broken in [
            r#"{"v":2,"workspaces":["/work/a"]}"#,
            r#"{"v":1,"workspaces":["/work/a","below/me"]}"#,
            r#"{"v":1,"workspaces":["/work/a",7]}"#,
            r#"{"v":1}"#,
            r#"["/work/a"]"#,
            "",
        ] {
            assert_eq!(OpenedProjects::decode(broken.as_bytes()), None, "{broken}");
        }
    }
}
