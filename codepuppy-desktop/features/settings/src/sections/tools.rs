//! 工具与网络: what the assistant may use, and what the user allowed for good.

use codepuppy_ui::components::{Button, SettingGroup};
use codepuppy_ui::{CodeFace, Message, Node, nodes};

use crate::full::{
    CapabilityDocumentStatus, CapabilityDocumentView, CapabilityProblemView, ClashView, FeatureAction,
    SettingsTextField, ViewProps, text_field,
};
use crate::{allowed, tool_rules};

/// Says that this system has no sandbox, whatever tier a chat is in.
pub const NO_OS_SANDBOX: &str = "settings/no-os-sandbox";
const CAPABILITY_SAVE: &str = "settings.capability.apply";
const CAPABILITY_OPEN: &str = "settings.capability.open";
/// Says from when the engine works by what was saved.
const CAPABILITY_COUNTS: &str = "settings/capability-counts";
/// What is stored and what was typed, where a save met another change of the document.
pub const CAPABILITY_CLASHES: &str = "settings/capability-clashes";

pub(super) fn contents() -> Vec<Message> {
    vec![
        Message::SettingsFindTools,
        Message::SettingsFindBilled,
        Message::SettingsAllowedTitle,
        Message::SettingsFindSites,
        Message::SettingsFindPasses,
        Message::SettingsCapabilityLabel,
    ]
}

pub(super) fn head(props: &ViewProps) -> Vec<Node> {
    tool_rules::head(&props.tools)
}

/// The capability document as text and its save button. A refused save shows where every refused edit does.
fn capability(props: &ViewProps, document: &CapabilityDocumentView) -> SettingGroup {
    let mut parts = Vec::new();
    if let Some(CapabilityProblemView { reason, file }) = &document.problem {
        parts.push(Node::Alert { key: "settings/capability-problem", message: reason.key() });
        parts.push(Node::Text { key: "settings/capability-file", text: file.clone() });
        let open = Button::new("settings/capability-open", Message::ConfigurationOpen);
        parts.push(open.sm().press(CAPABILITY_OPEN).into());
    }
    let label = Message::SettingsCapabilityLabel;
    parts.push(text_field(props, SettingsTextField::Capability, label, label));
    parts.extend(document.counts.map(|counts| Node::Notice { key: CAPABILITY_COUNTS, message: counts.key() }));
    if !document.clashes.is_empty() {
        let lines: Vec<_> = document.clashes.iter().flat_map(ClashView::lines).collect();
        parts.push(Node::Code { key: CAPABILITY_CLASHES, face: CodeFace::Code, text: lines.join("\n") });
    }
    let save = Button::new("settings/capability-save", Message::SettingsCapabilityApply)
        .sm()
        .press(CAPABILITY_SAVE)
        .enabled(document.status == CapabilityDocumentStatus::Edited);
    SettingGroup::new("settings/capability", label).padded().children(parts).actions(nodes![save])
}

/// None of this is a preference: it stays when those cannot be read.
pub(super) fn cards(props: &ViewProps) -> Vec<Node> {
    let mut cards = Vec::new();
    if !props.os_sandbox {
        cards.push(Node::Notice { key: NO_OS_SANDBOX, message: Message::PermissionNoOsSandbox.key() });
    }
    cards.extend(tool_rules::cards(&props.tools));
    cards.push(allowed::rules(&props.allowed));
    cards.extend(props.sites.as_ref().map(allowed::sites));
    cards.extend(props.capability.as_ref().map(|document| capability(props, document).into()));
    cards
}

pub(super) fn command(props: &ViewProps, id: &str) -> Option<FeatureAction> {
    if id == allowed::RETRY_SITE {
        return props.sites.as_ref()?.failed.clone().map(FeatureAction::RevokeSite);
    }
    match id {
        CAPABILITY_SAVE => {
            let document = props.capability.as_ref()?;
            let is_edited = document.status == CapabilityDocumentStatus::Edited;
            is_edited.then(|| FeatureAction::SaveCapability(document.text.clone()))
        }
        CAPABILITY_OPEN => props.capability.as_ref()?.problem.is_some().then_some(FeatureAction::OpenCapabilityFile),
        _ => tool_rules::command(&props.tools, id).map(FeatureAction::Tools),
    }
}

pub(super) fn choose(props: &ViewProps, list: &str, index: usize) -> Option<FeatureAction> {
    match list {
        allowed::ALLOWED => allowed::rule_at(&props.allowed, index).cloned().map(FeatureAction::RevokeRule),
        allowed::SITES => {
            allowed::site_at(props.sites.as_ref()?, index).map(|site| FeatureAction::RevokeSite(site.to_owned()))
        }
        _ => tool_rules::choose(&props.tools, list, index).map(FeatureAction::Tools),
    }
}
