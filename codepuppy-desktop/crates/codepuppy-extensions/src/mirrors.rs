//! Where a connector downloads its packages from while the application speaks Chinese. The registries of npm and of
//! Python are far from China, and copies of both are kept there: whoever starts a connector for the first time gets it
//! from those (`toMcpConfig` of `packages/ui-mac/src/renderer/extensions/use-extensions.ts`).
//!
//! A connector is told so in its variables, and only what nobody said yet: what the user gave it, and what they tell
//! their package managers on this computer, counts.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde::Deserialize;
use serde_json::Value;

/// The list the released client reads as well.
const LIST: &str = include_str!("../../../../packages/ext/host/shared/cn-mirrors.v1.json");
/// The other name by which a tool takes the same.
const ALSO_SAID_BY: [(&str, &str); 2] =
    [("npm_config_registry", "NPM_CONFIG_REGISTRY"), ("UV_DEFAULT_INDEX", "UV_INDEX_URL")];
/// Where the copy of npm sends whoever downloads a package.
const SENDS_ON_TO: &str = "https://cdn.npmmirror.com";

/// The copies, each by the variable that has a package manager ask it.
#[derive(Debug, PartialEq, Eq, Deserialize)]
pub struct DownloadMirrors {
    environment: BTreeMap<String, String>,
}

impl DownloadMirrors {
    /// Those for an application that speaks `language`.
    pub fn of(language: &str) -> Option<&'static Self> {
        static IN_CHINA: LazyLock<Option<DownloadMirrors>> = LazyLock::new(|| serde_json::from_str(LIST).ok());
        IN_CHINA.as_ref().filter(|_| language == "zh")
    }

    /// Whether the connector `entry` is one that downloads: a program on this computer. What the application brings
    /// itself (`is_bundled`) is all there, and so is what an image holds.
    pub(crate) fn serve(entry: &Value, is_bundled: bool) -> bool {
        !is_bundled && entry.get("command").is_some() && entry.get("container").is_none()
    }

    /// Tells it in `environment` where neither that nor `variable`, which reads those of this computer, says it.
    pub(crate) fn tell(&self, environment: &mut BTreeMap<String, String>, variable: &dyn Fn(&str) -> Option<String>) {
        for (name, address) in &self.environment {
            let also = ALSO_SAID_BY.iter().filter(|(own, _)| own == name).map(|(_, also)| *also);
            let is_said = |name: &str| environment.contains_key(name) || variable(name).is_some();
            if ![name.as_str()].into_iter().chain(also).any(is_said) {
                environment.insert(name.clone(), address.clone());
            }
        }
    }

    /// Everywhere a download goes then.
    pub(crate) fn addresses(&self) -> impl Iterator<Item = &str> {
        self.environment.values().map(String::as_str).chain([SENDS_ON_TO])
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;

    const NPM: (&str, &str) = ("npm_config_registry", "https://registry.npmmirror.com");
    const PIP: (&str, &str) = ("PIP_INDEX_URL", "https://pypi.tuna.tsinghua.edu.cn/simple");
    const UV: (&str, &str) = ("UV_DEFAULT_INDEX", PIP.1);

    /// What a connector that is told `own` is told in all, on a computer that says `here`.
    fn told(own: &[(&str, &str)], here: &[&str]) -> Vec<(String, String)> {
        let mut environment = own.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect();
        let variable = |name: &str| here.contains(&name).then(|| String::from("https://own.example"));
        DownloadMirrors::of("zh").unwrap().tell(&mut environment, &variable);
        environment.into_iter().collect()
    }

    fn all(of: &[(&str, &str)]) -> Vec<(String, String)> {
        of.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect()
    }

    #[test]
    fn an_application_that_speaks_chinese_has_connectors_download_in_china() {
        assert_eq!(told(&[], &[]), all(&[PIP, UV, NPM]));
        assert_eq!(told(&[("KEY", "FAKE-1")], &[]), all(&[("KEY", "FAKE-1"), PIP, UV, NPM]));
        assert_eq!(DownloadMirrors::of("en"), None);
    }

    #[test]
    fn what_the_user_says_of_a_package_manager_counts() {
        let own = |name| [(name, "https://own.example")];
        // The connector was given it, by either name.
        assert_eq!(told(&own(NPM.0), &[]), all(&[PIP, UV, (NPM.0, "https://own.example")]));
        assert_eq!(told(&own("NPM_CONFIG_REGISTRY"), &[]), all(&[own("NPM_CONFIG_REGISTRY")[0], PIP, UV]));
        assert_eq!(told(&own("UV_INDEX_URL"), &[]), all(&[PIP, own("UV_INDEX_URL")[0], NPM]));
        // It has it from the computer, where nothing is said over that.
        for (said, left) in [
            (NPM.0, [PIP, UV]),
            ("NPM_CONFIG_REGISTRY", [PIP, UV]),
            (PIP.0, [UV, NPM]),
            (UV.0, [PIP, NPM]),
            ("UV_INDEX_URL", [PIP, NPM]),
        ] {
            assert_eq!(told(&[], &[said]), all(&left), "{said}");
        }
    }

    #[test]
    fn what_has_everything_it_needs_downloads_nothing() {
        let program = json!({ "command": [["npx"], ["-y"], ["notes-mcp"]] });
        assert!(DownloadMirrors::serve(&program, false));
        assert!(!DownloadMirrors::serve(&program, true), "it came with the application");
        let contained = json!({ "command": [["docker"], ["run"]], "container": { "image": "notes" } });
        assert!(!DownloadMirrors::serve(&contained, false));
        assert!(!DownloadMirrors::serve(&json!({ "url": ["https://a.example/mcp"] }), false));
    }
}
