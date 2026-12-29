//! A plugin of the user's own that the assistant makes for them in a chat, after a search found none that does it (BR-08
//! of `plugin-helper-and-hub`; `created-plugin.ts` and `planConvertedInstall` of `packages/ui-mac/src/main`). Its files
//! become a package the way a folder does ([`plugin`]). By what it is known, and that it is the user's own, says this
//! application and nobody who hands it files.

use std::collections::VecDeque;

use codepuppy_contracts::entities::PackageId;
use serde_json::{Map, Value, json};

use crate::assistant::Asked;
use crate::catalog_shelf::CatalogShelf;
use crate::conversion::local::{ConvertedLocal, package_id};
use crate::conversion::plugin::{self, Node, PluginOrigin, ReadJsonc, Tree};
use crate::facts::PackageFacts;
use crate::foreign_import::prepare_foreign_secrets;
use crate::own_connector::OwnPackage;
use crate::provenance::InstalledAs;

const MANIFEST: &str = ".claude-plugin/plugin.json";
/// Of a longer name a page shows this much.
const LONGEST_NAME: usize = 256;
/// What only the installer of a connector that is a program can say of it, by the members of its entry.
const NEEDS: [&str; 3] = ["loopbackPorts", "setup", "appEndpoints"];
/// What the assistant is told who says so of a plugin without such a connector or with several
/// (`ONE_LOCAL_CONNECTOR_NEEDED` of `packages/ext/host/shared/plugin-install.ts`): its tool hands on no other reason.
pub const ONE_CONNECTOR_NEEDED: &str = "loopbackPorts, appEndpoints and setup go on a package with exactly one local MCP server, and this one has none or more than one. Install it without them, or build your own plugin with a single local server";

/// What the assistant made.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    pub name: String,
    /// What it is for.
    pub description: String,
    /// The path and the text of each.
    pub files: Vec<(String, String)>,
    /// What its connector needs of this computer, as far as the assistant says: some of [`NEEDS`].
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

/// What an install of a draft is of.
#[derive(Clone, Debug)]
pub enum Made {
    /// The catalogue has the same.
    Listed(PackageId),
    Own(Box<OwnPackage>),
}

impl Draft {
    /// The name it goes by on every page.
    pub fn shown_name(&self) -> String {
        self.name.trim().chars().take(LONGEST_NAME).collect()
    }

    /// Its package. `shelf` is what the catalogue has, `others` are those installed from elsewhere, and `installed` has
    /// the parts of the package it takes the place of: what that says its connector needs still holds where the
    /// assistant says nothing else.
    pub fn package<'a>(
        &self,
        shelf: &CatalogShelf,
        others: impl IntoIterator<Item = (&'a PackageId, &'a PackageFacts)>,
        installed: impl FnOnce(&PackageId) -> Vec<Value>,
        read_jsonc: ReadJsonc<'_>,
    ) -> Result<Made, DraftRefusal> {
        let mut made = self.converted(read_jsonc)?;
        // What its connector may do here tells it from one that may do less.
        if let Some(entry) = made.plugin.definition["entries"].as_array_mut().and_then(|entries| programs(entries)) {
            self.needs.iter().for_each(|(member, value)| entry[member] = value.clone());
        }
        let mut id = made.plugin.package_id().map_err(|_| DraftRefusal::Invalid)?;
        let installed_as = InstalledAs::of_made(&made, shelf, others).map_err(|_| DraftRefusal::Invalid)?;
        let definition = &mut made.plugin.definition;
        match installed_as {
            InstalledAs::Listed(id) => return Ok(Made::Listed(id)),
            InstalledAs::Instead(other) => {
                definition["id"] = other.as_str().into();
                id = other;
            }
            InstalledAs::Itself => {}
        }
        let mut needs = programs(&mut installed(&id)).map(|entry| needs_of(entry)).unwrap_or_default();
        needs.extend(self.needs.clone());
        let entries = definition["entries"].as_array_mut().map(Vec::as_mut_slice).unwrap_or_default();
        if entries.is_empty() {
            return Err(DraftRefusal::Nothing);
        }
        match programs(entries) {
            Some(entry) => needs.into_iter().for_each(|(member, value)| entry[member] = value),
            // Those of the last one have no place in it any more.
            None if self.needs.is_empty() => {}
            None => return Err(DraftRefusal::NotOneConnector),
        }
        let secrets = prepare_foreign_secrets(&made.secrets).map_err(|_| DraftRefusal::Invalid)?;
        let accepted = made.plugin.accept_own().map_err(|_| DraftRefusal::Invalid)?;
        Ok(Made::Own(Box::new(OwnPackage { definition: accepted.definition, files: accepted.files, secrets })))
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

/// The one of `entries` that is a connector and a program of this computer, where there is no other.
fn programs(entries: &mut [Value]) -> Option<&mut Value> {
    let mut programs = entries.iter_mut().filter(|entry| entry["kind"] == "mcp" && entry["transport"] == "stdio");
    programs.next().filter(|_| programs.next().is_none())
}

fn needs_of(entry: &Value) -> Map<String, Value> {
    NEEDS.iter().filter_map(|member| Some(((*member).to_owned(), entry.get(*member)?.clone()))).collect()
}

/// How many searches are remembered. The oldest is forgotten first.
const REMEMBERED: usize = 256;

/// The searches every place answered that was asked. The assistant makes a plugin only after one of them: what a place
/// has that could not say so is not missing.
#[derive(Debug, Default)]
pub struct Searches(VecDeque<String>);

impl Searches {
    /// The search `id` went to these places.
    pub fn went_to(&mut self, id: &str, asked: &[Asked]) {
        if asked.iter().any(|one| one.found.is_none()) {
            return;
        }
        self.0.push_back(id.to_owned());
        if self.0.len() > REMEMBERED {
            self.0.pop_front();
        }
    }

    /// Whether a plugin may be made after the search `id`.
    pub fn check(&self, id: &str) -> Result<(), DraftRefusal> {
        if self.0.iter().any(|known| known == id) { Ok(()) } else { Err(DraftRefusal::NotSearched) }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::slice;

    use super::*;
    use crate::assistant::Place;
    use crate::provenance::SourceKind;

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

    fn needs(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    /// What becomes of `draft` where `others` are installed from elsewhere.
    fn made_beside(draft: &Draft, others: &[(PackageId, PackageFacts)]) -> Result<OwnPackage, DraftRefusal> {
        let others = others.iter().map(|(id, facts)| (id, facts));
        match draft.package(&CatalogShelf::default(), others, |_| Vec::new(), &|_| None)? {
            Made::Own(own) => Ok(*own),
            Made::Listed(id) => panic!("{id:?} is of nobody"),
        }
    }

    fn made(draft: &Draft) -> Result<OwnPackage, DraftRefusal> {
        made_beside(draft, &[])
    }

    fn written(own: &OwnPackage) -> Value {
        serde_json::from_str(&own.definition.json).unwrap()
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
        assert_eq!(own.files["skills/report/SKILL.md"], REPORT.as_bytes());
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
            assert_eq!(made(&draft("own-report", &[(path, "x")])).unwrap_err(), DraftRefusal::Invalid, "{path}");
        }
        let twice = draft("own-report", &[("skills/report/SKILL.md", REPORT), ("skills/report/SKILL.md", REPORT)]);
        assert_eq!(made(&twice).unwrap_err(), DraftRefusal::Invalid);
        assert_eq!(made(&report("  ")).unwrap_err(), DraftRefusal::Invalid);
        let words_alone = draft("own-report", &[("README.md", "Use my report format.")]);
        assert_eq!(made(&words_alone).unwrap_err(), DraftRefusal::Nothing);
    }

    #[test]
    fn one_that_is_there_from_elsewhere_is_not_installed_beside_it() {
        let own = made(&kit(&["my-server"])).unwrap();
        let mut said = written(&own);
        said["source"] = json!({ "kind": "folder", "locator": "/me/kit" });
        let (id, facts) = (PackageId::new("folder:kit").unwrap(), PackageFacts::of(&said));
        let beside = |draft: &Draft| made_beside(draft, &[(id.clone(), facts.clone())]).unwrap().definition.id;
        assert_eq!(beside(&kit(&["my-server"])), id);
        assert_eq!(beside(&kit(&["other-server"])), own.definition.id, "it runs something else");
        assert_eq!(beside(&report("own-report")), made(&report("own-report")).unwrap().definition.id);
    }

    #[test]
    fn what_its_connector_needs_is_what_was_said_of_it_last() {
        let own = |draft: &Draft, there: &Value| {
            let there = there.clone();
            let installed = move |_: &PackageId| vec![there];
            match draft.package(&CatalogShelf::default(), [], installed, &|_| None) {
                Ok(Made::Own(own)) => Ok(written(&own)["entries"].clone()),
                Ok(Made::Listed(id)) => panic!("{id:?} is of nobody"),
                Err(refusal) => Err(refusal),
            }
        };
        let setup = json!({ "finalStep": "Press Start in the app" });
        let there = json!({ "kind": "mcp", "transport": "stdio", "loopbackPorts": [3000], "setup": setup });
        let mut one = kit(&["my-server"]);
        let said = own(&one, &there).unwrap();
        assert_eq!((&said[0]["loopbackPorts"], &said[0]["setup"]), (&json!([3000]), &there["setup"]));
        one.needs = needs(json!({ "loopbackPorts": [8080] }));
        let said = own(&one, &there).unwrap();
        assert_eq!((&said[0]["loopbackPorts"], &said[0]["setup"]), (&json!([8080]), &there["setup"]));

        // Nobody knows which of several it is said of, and one that has none has nothing it could be said of.
        for mut other in [kit(&["my-server", "other-server"]), report("own-report")] {
            assert!(own(&other, &there).is_ok(), "that the last one had is no fault of this one");
            other.needs = one.needs.clone();
            assert_eq!(own(&other, &there).unwrap_err(), DraftRefusal::NotOneConnector);
        }
    }

    #[test]
    fn a_plugin_is_made_only_after_every_place_said_what_it_has() {
        let [silent, there] = [None, Some(Vec::new())].map(|found| Asked { place: Place::Catalog, found });
        let mut searches = Searches::default();
        searches.went_to("silent", slice::from_ref(&silent));
        searches.went_to("answered", slice::from_ref(&there));
        searches.went_to("half", &[there.clone(), silent]);
        let not = Err(DraftRefusal::NotSearched);
        assert_eq!(["silent", "answered", "half", "unknown"].map(|id| searches.check(id)), [not, Ok(()), not, not]);
        for at in 0..REMEMBERED {
            searches.went_to(&at.to_string(), slice::from_ref(&there));
        }
        assert_eq!(["answered", "0"].map(|id| searches.check(id)), [not, Ok(())]);
    }
}
