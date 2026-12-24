//! What a page tells of a package beside its texts: who stands behind it, its version, what it takes and the
//! parts it is made of. All of it is what the signed definition says, for a package of the catalog and for an
//! installed one alike; nothing here decides anything.

use serde_json::Value;

use crate::admission::{self, LedgerEntryKind};

/// How far the publisher stands behind a package.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SupportTier {
    FirstParty,
    Curated,
    #[default]
    Community,
}

/// One part of a package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentFacts {
    /// Its id in the definition, which the ledger keeps as `entry_id`.
    pub id: String,
    pub kind: LedgerEntryKind,
    /// What the engine calls it.
    pub name: String,
    /// What a page calls it, when its publisher named it for one.
    pub title: Option<String>,
    pub description: String,
    /// What the model is told: the text of a skill or an agent without its front matter.
    pub instruction: String,
    /// The files that come with a skill, below its folder.
    pub files: Vec<String>,
    /// What an agent must not use.
    pub denied_tools: Vec<String>,
    /// What leaves this computer when a cloud task runs.
    pub sends: Vec<String>,
}

/// What a page tells of one package.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackageFacts {
    pub version: String,
    /// Who wrote it, as the publisher says.
    pub author: String,
    pub support: SupportTier,
    /// Whether it was reviewed for the catalog.
    pub is_reviewed: bool,
    /// The shelf it is on (`dev`, `office`); empty for one that names none.
    pub category: String,
    pub licence: String,
    /// The programs it needs on this computer.
    pub programs: Vec<String>,
    /// The tools it says it brings; which it really has shows once it is connected.
    pub tools: Vec<String>,
    pub components: Vec<ComponentFacts>,
}

fn string(value: Option<&Value>) -> String {
    value.and_then(Value::as_str).unwrap_or_default().trim().to_owned()
}

fn list(value: Option<&Value>) -> impl Iterator<Item = &Value> {
    value.and_then(Value::as_array).into_iter().flatten()
}

fn strings(value: Option<&Value>) -> Vec<String> {
    list(value).filter_map(Value::as_str).map(str::to_owned).collect()
}

/// A kernel `Text` as it reads: what stands in for a value that is only known later is left out.
fn read(text: Option<&Value>) -> String {
    list(text).filter_map(Value::as_str).collect()
}

/// `text` behind the front matter it may begin with.
fn without_front_matter(text: &str) -> &str {
    let Some(rest) = text.strip_prefix("---\n") else { return text };
    rest.split_once("\n---\n").map_or(text, |(_, body)| body.trim_start())
}

impl ComponentFacts {
    fn of(entry: &Value, tree: &[&str]) -> Option<Self> {
        let of = |pointer: &str| entry.pointer(pointer);
        let folder = of("/directory").and_then(Value::as_str).map(|folder| format!("{folder}/"));
        let below = |folder: String| {
            let files = tree.iter().filter_map(|path| path.strip_prefix(folder.as_str()));
            files.map(str::to_owned).collect()
        };
        Some(Self {
            id: string(of("/id")),
            kind: admission::ledger_entry_kind(of("/kind")?.as_str()?)?,
            name: string(of("/sourceName")),
            title: of("/display/displayName").and_then(Value::as_str).map(str::to_owned),
            description: string(of("/display/shortDescription")),
            instruction: without_front_matter(&read(of("/instruction"))).to_owned(),
            files: folder.map(below).unwrap_or_default(),
            denied_tools: list(of("/invocation/deniedTools")).map(|rule| string(rule.get("tool"))).collect(),
            sends: strings(of("/behavior/upstreamData")),
        })
    }
}

impl PackageFacts {
    /// Those of the definition `value`. What it does not say stays empty.
    pub fn of(value: &Value) -> Self {
        let of = |pointer: &str| value.pointer(pointer);
        let tree: Vec<&str> = list(of("/tree")).filter_map(|entry| entry.get("path")?.as_str()).collect();
        let programs = string(of("/presentation/runtimeDep"));
        Self {
            version: string(of("/version")),
            author: string(of("/ownership/authored")),
            support: match of("/ownership/supportTier").and_then(Value::as_str) {
                Some("first-party") => SupportTier::FirstParty,
                Some("curated") => SupportTier::Curated,
                _ => SupportTier::Community,
            },
            is_reviewed: of("/ownership/curated").and_then(Value::as_bool).unwrap_or_default(),
            category: string(of("/presentation/category")),
            licence: string(of("/presentation/license")),
            programs: programs.split([',', ' ']).filter(|name| !name.is_empty()).map(str::to_owned).collect(),
            tools: strings(of("/presentation/tools")),
            components: list(of("/entries")).filter_map(|entry| ComponentFacts::of(entry, &tree)).collect(),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The definition of `id` as alpha-web published it.
    fn published(id: &str) -> Value {
        let bundle: Value =
            serde_json::from_str(include_str!("../../../tests/samples/catalog-v2/snapshot.json")).unwrap();
        let payload = bundle["channels"]["stable"]["payload"]["body"].as_str().unwrap();
        let payload: Value = serde_json::from_str(payload).unwrap();
        let mut packages = payload["packages"].as_array().unwrap().iter();
        packages.find(|package| package["id"] == id).unwrap()["manifest"].clone()
    }

    #[test]
    fn a_connector_says_who_wrote_it_and_what_it_needs() {
        let facts = PackageFacts::of(&published("mcp:git"));
        assert_eq!((facts.version.as_str(), facts.author.as_str()), ("1.0.1", "official"));
        assert_eq!((facts.category.as_str(), facts.licence.as_str()), ("dev", "MIT"));
        assert_eq!((facts.support, facts.is_reviewed), (SupportTier::Community, false));
        assert_eq!(facts.programs, ["uv", "git"]);
        assert_eq!(facts.tools.len(), 5);
        let [only] = facts.components.as_slice() else { panic!("{:?}", facts.components) };
        assert_eq!((only.kind, only.name.as_str(), &only.title), (LedgerEntryKind::Mcp, "git", &None));
    }

    #[test]
    fn a_skill_is_told_with_its_text_and_its_files_and_an_agent_with_what_it_may_not_do() {
        let facts = PackageFacts::of(&published("package:dev-kit"));
        let count = |kind| facts.components.iter().filter(|part| part.kind == kind).count();
        assert_eq!((count(LedgerEntryKind::Skill), count(LedgerEntryKind::Agent)), (2, 1));
        for part in &facts.components {
            assert!(!part.instruction.is_empty() && !part.instruction.starts_with("---"), "{}", part.name);
        }
        for skill in facts.components.iter().filter(|part| part.kind == LedgerEntryKind::Skill) {
            assert!(!skill.description.is_empty() && skill.files.iter().any(|file| file == "SKILL.md"), "{skill:?}");
        }
        let agent = PackageFacts::of(&published("agent:bug-triage")).components.remove(0);
        assert_eq!(agent.denied_tools, ["edit", "write", "patch"]);
    }

    #[test]
    fn a_cloud_task_says_what_it_sends() {
        let facts = PackageFacts::of(&published("package:cloud-tasks"));
        assert_eq!(facts.components.len(), 3);
        assert!(facts.components.iter().all(|part| part.kind == LedgerEntryKind::Cloud && !part.sends.is_empty()));
    }

    #[test]
    fn a_definition_that_says_nothing_has_nothing_to_tell() {
        assert_eq!(PackageFacts::of(&Value::Null), PackageFacts::default());
    }
}
