//! Model picker page. It shows what the models domain decided and emits selection intents;
//! it never computes defaults, entitlement or executability itself.
#![forbid(unsafe_code)]

use codepuppy_contracts::models::{ModelKey, PreflightBlockReason, SelectedInvalidReason};
use codepuppy_ui::{Choice, Node};

/// Readiness of the engine registration facts as decided by the models domain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readiness {
    Loading,
    Ready,
}

/// One row of the picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelRow {
    pub key: ModelKey,
    pub name: String,
    pub selectable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewProps {
    pub readiness: Readiness,
    pub rows: Vec<ModelRow>,
    pub selected: Option<ModelKey>,
    pub selected_invalid: Option<SelectedInvalidReason>,
    pub preflight: Option<PreflightBlockReason>,
    pub picker_open: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeatureAction {
    OpenPicker,
    ClosePicker,
    Select(ModelKey),
}

const fn notice_for(reason: PreflightBlockReason) -> &'static str {
    match reason {
        PreflightBlockReason::NotReady => "models.preflight.not-ready",
        PreflightBlockReason::PlatformNeedsLogin => "models.preflight.needs-login",
        PreflightBlockReason::NothingUsable => "models.preflight.nothing-usable",
        PreflightBlockReason::ByokNotRegistered => "models.preflight.byok-not-registered",
    }
}

pub fn view(props: &ViewProps) -> Node {
    let mut children = vec![Node::Button {
        key: "models/picker",
        message: "models.picker.open",
        command: "models.picker.toggle",
        enabled: props.readiness == Readiness::Ready,
    }];
    if props.picker_open {
        children.push(Node::Listbox {
            key: "models/list",
            message: "models.list.label",
            choices: props
                .rows
                .iter()
                .map(|row| Choice {
                    key: "models/option",
                    label: row.name.clone(),
                    selected: props.selected.as_ref() == Some(&row.key),
                    enabled: row.selectable,
                })
                .collect(),
        });
    }
    if let Some(reason) = props.preflight {
        children.push(Node::Notice { key: "models/preflight", message: notice_for(reason) });
    }
    Node::Column { key: "models/root", children }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::models::{ModelId, ModelSource, ProviderId};

    use super::*;

    fn key() -> ModelKey {
        ModelKey {
            source: ModelSource::Byok,
            provider_id: ProviderId::new("deepseek").unwrap(),
            model_id: ModelId::new("chat").unwrap(),
        }
    }

    #[test]
    fn picker_is_disabled_until_facts_are_ready() {
        let props = ViewProps {
            readiness: Readiness::Loading,
            rows: Vec::new(),
            selected: None,
            selected_invalid: None,
            preflight: Some(PreflightBlockReason::NotReady),
            picker_open: false,
        };
        let tree = view(&props);
        assert_eq!(tree.validate(), Ok(()));
        assert!(matches!(tree.find("models/picker"), Some(Node::Button { enabled: false, .. })));
        assert!(matches!(
            tree.find("models/preflight"),
            Some(Node::Notice { message: "models.preflight.not-ready", .. })
        ));
    }

    #[test]
    fn open_picker_marks_the_kept_selection() {
        let props = ViewProps {
            readiness: Readiness::Ready,
            rows: vec![ModelRow { key: key(), name: String::from("chat"), selectable: true }],
            selected: Some(key()),
            selected_invalid: None,
            preflight: None,
            picker_open: true,
        };
        let Some(Node::Listbox { choices, .. }) = view(&props).find("models/list").cloned() else {
            panic!("listbox missing")
        };
        assert!(choices.first().unwrap().selected);
    }
}
