//! Which services are reached without a question because a connector of the user is there.
//!
//! The policy proxy does not see which command or connector a connection comes from, so what one that is on may
//! reach every command may, in every project. A connector that is off, whose package is quarantined or waits for the
//! user's trust, or that belongs to a project nobody works in, therefore opens nothing (`SPEC-tool-network-egress`
//! AC-02).

use std::collections::BTreeSet;
use std::path::Path;

use codepuppy_contracts::entities::CanonicalDirectory;

/// Whether a package that is installed for `project` applies in `folder`; without one it applies everywhere.
pub fn applies(project: Option<&CanonicalDirectory>, folder: &CanonicalDirectory) -> bool {
    project.is_none_or(|project| Path::new(folder.as_str()).starts_with(project.as_str()))
}

/// The service of a remote connector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectorService {
    /// The project its package is installed for; `None` for all of them.
    pub project: Option<CanonicalDirectory>,
    pub url: String,
}

/// What decides which services are reached.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConnectorReach {
    /// The services of the connectors that are on.
    pub on: Vec<ConnectorService>,
    /// The folders the user has open.
    pub shown: BTreeSet<CanonicalDirectory>,
    /// The folders the engine works in, for the user or by itself.
    pub worked_in: BTreeSet<CanonicalDirectory>,
}

impl ConnectorReach {
    /// The addresses that are reached without a question now.
    pub fn urls(&self) -> impl Iterator<Item = &str> {
        let is_open = |project: &CanonicalDirectory| {
            self.shown.iter().chain(&self.worked_in).any(|folder| applies(Some(project), folder))
        };
        let on = self.on.iter().filter(move |service| service.project.as_ref().is_none_or(is_open));
        on.map(|service| service.url.as_str())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_service_of_a_project_is_reached_while_somebody_works_there() {
        let folder = |path: &str| CanonicalDirectory::new(path).unwrap();
        let service =
            |project: Option<&str>, url: &str| ConnectorService { project: project.map(folder), url: url.to_owned() };
        let on =
            vec![service(None, "https://all.example/mcp"), service(Some("/work/shop"), "https://shop.example/mcp")];
        let mut reach = ConnectorReach { on, ..ConnectorReach::default() };
        let urls = |reach: &ConnectorReach| reach.urls().map(str::to_owned).collect::<Vec<_>>();
        let (all, both) = (["https://all.example/mcp"], ["https://all.example/mcp", "https://shop.example/mcp"]);
        assert_eq!(urls(&reach), all);
        reach.shown = [folder("/work/shopping"), folder("/work")].into();
        assert_eq!(urls(&reach), all, "neither is in the project");
        reach.shown = [folder("/work/shop/web")].into();
        assert_eq!(urls(&reach), both);
        (reach.shown, reach.worked_in) = (BTreeSet::new(), [folder("/work/shop")].into());
        assert_eq!(urls(&reach), both, "an automation works there");
        reach.on.clear();
        assert!(urls(&reach).is_empty());
    }
}
