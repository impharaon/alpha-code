//! Customization centre page: installed packages and enable/disable intents.
#![forbid(unsafe_code)]

use codepuppy_contracts::entities::PackageId;
use codepuppy_ui::{Choice, Node};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageRow {
    pub id: PackageId,
    pub name: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewProps {
    pub packages: Vec<PackageRow>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeatureAction {
    SetEnabled { id: PackageId, enabled: bool },
}

pub fn view(props: &ViewProps) -> Node {
    let children = if props.packages.is_empty() {
        vec![Node::Notice { key: "customization/empty", message: "customization.empty" }]
    } else {
        vec![Node::Listbox {
            key: "customization/packages",
            message: "customization.packages.label",
            choices: props
                .packages
                .iter()
                .map(|row| Choice {
                    key: "customization/package",
                    label: row.name.clone(),
                    selected: row.enabled,
                    enabled: true,
                })
                .collect(),
        }]
    };
    Node::Column { key: "customization/root", children }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn empty_ledger_shows_the_empty_notice() {
        let tree = view(&ViewProps { packages: Vec::new() });
        assert_eq!(tree.validate(), Ok(()));
        assert!(tree.find("customization/empty").is_some());
    }
}
