//! 工具与网络: what the assistant may use, and what the user allowed for good.

use codepuppy_ui::components::{Button, SettingGroup};
use codepuppy_ui::{ActionListButton, CodeFace, Message, Node, nodes};

use crate::full::{
    CapabilityDocumentStatus, CapabilityDocumentView, CapabilityProblemView, ClashView, FeatureAction, SavedRuleView,
    SettingsTextField, ViewProps, text_field,
};

/// What the user allowed for good, each with its button to take it back.
pub const SAVED_RULES: &str = "settings/saved-rules";
/// Says from when a folder that is taken back is closed: the engine that runs keeps its fence for the turn
/// it works on.
const FOLDER_RULE_HINT: &str = "settings/folder-rule-hint";
/// The action of the rule that opens a folder outside the project.
pub(crate) const FOLDER_RULE: &str = "external_directory";
const REVOKE_BUTTON: ActionListButton = ActionListButton { part: "revoke", message: Message::ModelsCustomRemove.key() };
/// Says that this system has no sandbox, whatever tier a chat is in.
pub const NO_OS_SANDBOX: &str = "settings/no-os-sandbox";
const CAPABILITY_SAVE: &str = "settings.capability.apply";
const CAPABILITY_OPEN: &str = "settings.capability.open";
/// Says from when the engine works by what was saved.
const CAPABILITY_COUNTS: &str = "settings/capability-counts";
/// What is stored and what was typed, where a save met another change of the document.
pub const CAPABILITY_CLASHES: &str = "settings/capability-clashes";

pub(super) fn contents() -> Vec<Message> {
    vec![Message::ApprovalAllowAlways, Message::SettingsCapabilityLabel]
}

/// What was allowed for good. What a chat may do without asking is its own tier, chosen in the chat (U-27).
fn saved_rules(props: &ViewProps) -> Option<SettingGroup> {
    if props.saved_rules.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    if props.saved_rules.iter().any(|rule| rule.action == FOLDER_RULE) {
        parts.push(Node::Notice { key: FOLDER_RULE_HINT, message: Message::SettingsFolderRuleHint.key() });
    }
    parts.push(Node::ActionList {
        key: SAVED_RULES,
        label_message: Message::ApprovalAllowAlways.key(),
        buttons: vec![REVOKE_BUTTON],
        entries: props.saved_rules.iter().map(SavedRuleView::label).collect(),
        enabled: true,
    });
    Some(SettingGroup::new("settings/saved-rules-section", Message::ApprovalAllowAlways).padded().children(parts))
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
    cards.extend(saved_rules(props).map(Node::from));
    cards.extend(props.capability.as_ref().map(|document| capability(props, document).into()));
    cards
}

pub(super) fn command(props: &ViewProps, id: &str) -> Option<FeatureAction> {
    let document = props.capability.as_ref()?;
    match id {
        CAPABILITY_SAVE => {
            let is_edited = document.status == CapabilityDocumentStatus::Edited;
            is_edited.then(|| FeatureAction::SaveCapability(document.text.clone()))
        }
        CAPABILITY_OPEN => document.problem.is_some().then_some(FeatureAction::OpenCapabilityFile),
        _ => None,
    }
}

pub(super) fn choose(props: &ViewProps, list: &str, index: usize) -> Option<FeatureAction> {
    props.saved_rules.get(index).filter(|_| list == SAVED_RULES).cloned().map(FeatureAction::RevokeRule)
}
