//! A plugin of the user's own that the assistant makes for them in a chat, after a search found none that does it (BR-08
//! of `plugin-helper-and-hub`; `created-plugin.ts` and `planConvertedInstall` of `packages/ui-mac/src/main`). Its files
//! become a package the way a folder does ([`plugin`]). By what it is known, and that it is the user's own, says this
//! application and nobody who hands it files.

use serde_json::{Map, Value, json};

use crate::conversion::local::{ConvertedLocal, package_id};
use crate::conversion::plugin::{self, Node, PluginOrigin, ReadJsonc, Tree};
use crate::declared::ONE_CONNECTOR_NEEDED;
use crate::to_install::{Here, PlaceRefusal, ToInstall};

const MANIFEST: &str = ".claude-plugin/plugin.json";
/// Of a longer name a page shows this much.
const LONGEST_NAME: usize = 256;

/// What the assistant made.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    pub name: String,
    /// What it is for.
    pub description: String,
    /// The path and the text of each.
    pub files: Vec<(String, String)>,
    /// What its connector needs of this computer, as far as the assistant says ([`crate::declared`]).
    pub needs: Map<String, Value>,
}

/// Why nothing becomes of a draft.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DraftRefusal {
    #[error("Every applicable source must have a successful recorded query")]
    NotSearched,
    #[error("Created plugin draft is invalid")]
    Invalid,
    #[error("{ONE_CONNECTOR_NEEDED}")]
    NotOneConnector,
    #[error("No runnable components in this source")]
    Nothing,
}

impl From<PlaceRefusal> for DraftRefusal {
    fn from(refusal: PlaceRefusal) -> Self {
        match refusal {
            PlaceRefusal::NotOneConnector => Self::NotOneConnector,
            PlaceRefusal::Import(_) | PlaceRefusal::Key(_) => Self::Invalid,
        }
    }
}

impl Draft {
    /// The name it goes by on every page.
    pub fn shown_name(&self) -> String {
        self.name.trim().chars().take(LONGEST_NAME).collect()
    }

    /// What is installed of it beside what is `here`.
    pub fn package(&self, here: &Here<'_>, read_jsonc: ReadJsonc<'_>) -> Result<ToInstall, DraftRefusal> {
        let made = self.converted(read_jsonc)?;
        if made.plugin.definition["entries"].as_array().is_none_or(Vec::is_empty) {
            return Err(DraftRefusal::Nothing);
        }
        Ok(here.place_made(made, &self.needs)?)
    }

    /// The package its files are, by themselves.
    fn converted(&self, read_jsonc: ReadJsonc<'_>) -> Result<ConvertedLocal, DraftRefusal> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err(DraftRefusal::Invalid);
        }
        let manifest = json!({ "name": name, "description": self.description, "version": "1.0.0" }).to_string();
        let mut tree = Tree::new();
        let own = [(MANIFEST, manifest.as_str())];
        let files = self.files.iter().map(|(path, text)| (path.as_str(), text.as_str()));
        for (path, text) in own.into_iter().chain(files) {
            let file = Node::File { mode: 0o644, content: text.as_bytes().to_vec() };
            // Of two at one place nobody knows which is meant.
            if tree.insert(path.to_owned(), file).is_some() {
                return Err(DraftRefusal::Invalid);
            }
        }
        let origin = PluginOrigin {
            id: package_id("mine", name),
            authored: String::from("user"),
            source: json!({ "kind": "created", "locator": name }),
        };
        let mut made = plugin::convert(&tree, origin, None, read_jsonc).map_err(|_| DraftRefusal::Invalid)?;
        let shown = self.shown_name();
        if made.plugin.definition["name"] != shown {
            made.plugin.definition["presentation"]["displayName"] = shown.into();
        }
        Ok(made)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::PackageId;

    use super::*;
    use crate::catalog_shelf::CatalogShelf;
    use crate::facts::PackageFacts;
    use crate::provenance::SourceKind;
    use crate::to_install::{Files, PackageSource};

    const REPORT: &str = "---\nname: report\ndescription: Apply my report format\n---\nUse my report format.\n";

    fn draft(name: &str, files: &[(&str, &str)]) -> Draft {
        let files = files.iter().map(|(path, text)| ((*path).to_owned(), (*text).to_owned()));
        let description = String::from("My report format");
        Draft { name: name.to_owned(), description, files: files.collect(), needs: Map::new() }
    }

    fn report(name: &str) -> Draft {
        draft(name, &[("skills/report/SKILL.md", REPORT)])
    }

    /// One with connectors that these programs are.
    fn kit(programs: &[&str]) -> Draft {
        let servers = programs.iter().map(|program| ((*program).to_owned(), json!({ "command": program })));
        let servers = json!({ "mcpServers": Map::from_iter(servers) }).to_string();
        draft("kit", &[(".mcp.json", servers.as_str())])
    }

    /// What becomes of `draft` where `others` are installed from elsewhere.
    fn made_beside(draft: &Draft, others: &[(PackageId, PackageFacts)]) -> Result<ToInstall, DraftRefusal> {
        let others = others.iter().map(|(id, facts)| (id, facts)).collect();
        let here = Here { shelf: &CatalogShelf::default(), others, parts: Box::new(|_| Vec::new()) };
        draft.package(&here, &|_| None)
    }

    fn made(draft: &Draft) -> Result<ToInstall, DraftRefusal> {
        made_beside(draft, &[])
    }

    fn written(own: &ToInstall) -> Value {
        serde_json::from_str(&own.definition.json).unwrap()
    }

    fn files(own: &ToInstall) -> &Files {
        let PackageSource::Import(files, _) = &own.source else { panic!("it is of nobody") };
        files
    }

    /// `created-plugin.test.ts`, "created drafts use the shared converter and retain their real files".
    #[test]
    fn what_the_assistant_makes_is_a_package_of_the_users_own() {
        let own = made(&report("own-report")).unwrap();
        let said = written(&own);
        assert_eq!(said["source"], json!({ "kind": "created", "locator": "own-report" }));
        assert_eq!((&said["ownership"]["authored"], &said["version"]), (&json!("user"), &json!("1.0.0")));
        assert_eq!((&said["name"], &said["description"]), (&json!("own-report"), &json!("My report format")));
        let [skill] = said["entries"].as_array().unwrap().as_slice() else { panic!("{said}") };
        assert_eq!((&skill["kind"], &skill["sourceName"]), (&json!("skill"), &json!("report")));
        assert_eq!(files(&own)["skills/report/SKILL.md"], REPORT.as_bytes());
        assert_eq!(PackageFacts::of(&said).provenance.kind, SourceKind::Own);

        // The name is all it is known by: one that is made again takes the place of the first.
        let mut again = report(" own-report ");
        again.files[0].1.push_str("Always.\n");
        let again = made(&again).unwrap();
        assert_eq!(again.definition.id, own.definition.id);
        assert_ne!(again.definition.digest, own.definition.digest);
        assert_ne!(made(&report("Own-report")).unwrap().definition.id, own.definition.id);
        // What it is called with is what the user reads, also where that is no name of a package.
        assert_eq!(made(&report("我的 报告")).unwrap().definition.text("zh").name, "我的 报告");
        assert_eq!(made(&report(&"长".repeat(300))).unwrap().definition.text("zh").name, "长".repeat(256));
    }

    /// The same file, "created draft rejects invalid or duplicate path before writes".
    #[test]
    fn a_draft_that_is_no_plugin_becomes_none() {
        for path in ["../escape", "/absolute", "skills/../escape", ".claude-plugin/plugin.json"] {
            assert_eq!(made(&draft("own-report", &[(path, "x")])).err(), Some(DraftRefusal::Invalid), "{path}");
        }
        let twice = draft("own-report", &[("skills/report/SKILL.md", REPORT), ("skills/report/SKILL.md", REPORT)]);
        assert_eq!(made(&twice).err(), Some(DraftRefusal::Invalid));
        assert_eq!(made(&report("  ")).err(), Some(DraftRefusal::Invalid));
        let words_alone = draft("own-report", &[("README.md", "Use my report format.")]);
        assert_eq!(made(&words_alone).err(), Some(DraftRefusal::Nothing));
        // Nobody knows which of several its needs are of, and one without a connector has nothing they could be of.
        for mut other in [kit(&["my-server", "other-server"]), report("own-report")] {
            assert!(made(&other).is_ok());
            other.needs = json!({ "loopbackPorts": [8080] }).as_object().unwrap().clone();
            assert_eq!(made(&other).err(), Some(DraftRefusal::NotOneConnector));
        }
    }

    #[test]
    fn one_that_is_there_from_elsewhere_is_not_installed_beside_it() {
        let own = made(&kit(&["my-server"])).unwrap();
        let mut said = written(&own);
        said["source"] = json!({ "kind": "folder", "locator": "/me/kit" });
        let (id, facts) = (PackageId::new("folder:kit").unwrap(), PackageFacts::of(&said));
        let is_of = |made: Result<ToInstall, DraftRefusal>| made.unwrap().definition.id.clone();
        let beside = |draft: &Draft| is_of(made_beside(draft, &[(id.clone(), facts.clone())]));
        assert_eq!(beside(&kit(&["my-server"])), id);
        assert_eq!(beside(&kit(&["other-server"])), own.definition.id, "it runs something else");
        assert_eq!(beside(&report("own-report")), is_of(made(&report("own-report"))));
    }
}
