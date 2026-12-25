//! 运行环境: the parts of this computer the application runs on.

use codepuppy_ui::components::EmptyState;
use codepuppy_ui::{IconName, Message, Node, nodes};

use crate::full::ViewProps;

pub(super) fn contents() -> Vec<Message> {
    Vec::new()
}

pub(super) fn cards(_: &ViewProps) -> Vec<Node> {
    nodes![EmptyState::new("settings/runtimes", Message::SettingsSectionLoading).icon(IconName::Info)]
}
