//! Workspace page: the open project directory and open/close intents.
#![forbid(unsafe_code)]

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_ui::Node;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewProps {
    pub directory: Option<CanonicalDirectory>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeatureAction {
    ChooseDirectory,
    CloseWorkspace,
}

pub fn view(props: &ViewProps) -> Node {
    let child = match &props.directory {
        Some(directory) => Node::Text { key: "workspace/directory", text: directory.as_str().to_owned() },
        None => Node::Button {
            key: "workspace/choose",
            message: "workspace.choose",
            command: "workspace.choose",
            enabled: true,
        },
    };
    Node::Column { key: "workspace/root", children: vec![child] }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn open_workspace_shows_its_directory() {
        let directory = CanonicalDirectory::new("/Users/a/project").unwrap();
        let tree = view(&ViewProps { directory: Some(directory) });
        assert_eq!(tree.validate(), Ok(()));
        assert!(tree.find("workspace/directory").is_some());
    }
}
