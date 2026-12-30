//! Which services are reached without a question because a connector of the user is there.
//!
//! The policy proxy does not see which command or connector a connection comes from, so what one that is on may
//! reach every command may, in every project. A connector that is off, whose package is quarantined or waits for the
//! user's trust, or that belongs to a project nobody works in, therefore opens nothing (`SPEC-tool-network-egress`
//! AC-02).

use std::collections::BTreeSet;

use codepuppy_contracts::entities::CanonicalDirectory;
use serde_json::Value;

use crate::key::counts_in;
use crate::mirrors::DownloadMirrors;

/// A service a connector goes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectorService {
    /// The project its package is installed for; `None` for all of them.
    pub project: Option<CanonicalDirectory>,
    /// Its address, up to the first part of it that is not written out, such as a key.
    pub url: String,
}

impl ConnectorService {
    /// Everywhere the connector `entry` goes: to the service it is at, and a program to the `mirrors` it is told to
    /// download from. Its package is one of `project`, and `is_bundled` with the application.
    pub fn all(
        entry: &Value,
        is_bundled: bool,
        project: Option<CanonicalDirectory>,
        mirrors: Option<&DownloadMirrors>,
    ) -> Vec<Self> {
        let mirrors = mirrors.filter(|_| DownloadMirrors::serve(entry, is_bundled));
        let from = |url: &str| Self { project: project.clone(), url: url.to_owned() };
        let sources = mirrors.into_iter().flat_map(DownloadMirrors::addresses).map(from).collect::<Vec<_>>();
        Self::of(entry, project).into_iter().chain(sources).collect()
    }

    /// The service the connector `entry` is at, for a package of `project`. `None` for a program, and where what is
    /// written out does not say which computer it is.
    fn of(entry: &Value, project: Option<CanonicalDirectory>) -> Option<Self> {
        let parts = entry.get("url")?.as_array()?;
        let url: String = parts.iter().map_while(Value::as_str).collect();
        let goes_on = || url.split_once("://").is_some_and(|(_, rest)| rest.contains(['/', '?', '#']));
        (parts.iter().all(Value::is_string) || goes_on()).then_some(Self { project, url })
    }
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
            self.shown.iter().chain(&self.worked_in).any(|folder| counts_in(Some(project), folder))
        };
        let on = self.on.iter().filter(move |service| service.project.as_ref().is_none_or(is_open));
        on.map(|service| service.url.as_str())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_key_in_an_address_does_not_hide_which_computer_it_is() {
        let key = json!({ "secret": "need_key" });
        for (entry, url) in [
            (json!({ "url": ["https://a.example"] }), Some("https://a.example")),
            (json!({ "url": ["https://a.example/mcp/?key=", key, "&live=1"] }), Some("https://a.example/mcp/?key=")),
            (json!({ "url": ["https://a.example?key=", key] }), Some("https://a.example?key=")),
            // What follows may still be of the name of the computer.
            (json!({ "url": ["https://a.example", key] }), None),
            (json!({ "url": ["https://", key, "/mcp"] }), None),
            (json!({ "url": [key] }), None),
            (json!({ "command": [["npx"]] }), None),
        ] {
            assert_eq!(ConnectorService::of(&entry, None).map(|service| service.url).as_deref(), url, "{entry}");
        }
    }

    /// The application told it to go there, so nobody asks the user about it.
    #[test]
    fn a_program_that_downloads_in_china_goes_there_as_a_connector_goes_to_its_service() {
        let urls = |entry: &Value, is_bundled, mirrors| {
            let all = ConnectorService::all(entry, is_bundled, None, mirrors);
            all.into_iter().map(|service| service.url).collect::<Vec<_>>()
        };
        let in_china = DownloadMirrors::of("zh");
        let program = json!({ "command": [["uvx"], ["notes-mcp"]] });
        let pypi = "https://pypi.tuna.tsinghua.edu.cn/simple";
        let there = [pypi, pypi, "https://registry.npmmirror.com", "https://cdn.npmmirror.com"];
        assert_eq!(urls(&program, false, in_china), there);
        let nowhere: [&str; 0] = [];
        assert_eq!(urls(&program, false, None), nowhere);
        assert_eq!(urls(&program, true, in_china), nowhere);
        let service = json!({ "url": ["https://a.example/mcp"] });
        assert_eq!(urls(&service, false, in_china), ["https://a.example/mcp"]);
    }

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
        reach.shown = [folder("/work/shopping"), folder("/work"), folder("/work/shop/web")].into();
        assert_eq!(urls(&reach), all, "none is the project, and the engine runs the connector in none of them");
        reach.shown = [folder("/work/shop")].into();
        assert_eq!(urls(&reach), both);
        (reach.shown, reach.worked_in) = (BTreeSet::new(), [folder("/work/shop")].into());
        assert_eq!(urls(&reach), both, "an automation works there");
        reach.on.clear();
        assert!(urls(&reach).is_empty());
    }
}
