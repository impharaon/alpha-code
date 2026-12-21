//! Automations page: schedules and run/enable intents.
#![forbid(unsafe_code)]

use codepuppy_contracts::entities::AutomationId;
use codepuppy_ui::Node;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutomationRow {
    pub id: AutomationId,
    pub name: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewProps {
    pub automations: Vec<AutomationRow>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeatureAction {
    RunNow(AutomationId),
    SetEnabled { id: AutomationId, enabled: bool },
}

pub fn view(props: &ViewProps) -> Node {
    let count = Node::Text { key: "automation/count", text: props.automations.len().to_string() };
    Node::Column { key: "automation/root", children: vec![count] }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn view_reports_the_number_of_automations() {
        let tree = view(&ViewProps { automations: Vec::new() });
        assert_eq!(tree.validate(), Ok(()));
        assert!(matches!(tree.find("automation/count"), Some(Node::Text { text, .. }) if text == "0"));
    }
}
