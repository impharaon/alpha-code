//! What a page tells of a package beside its texts: who stands behind it, its version, what it takes and the
//! parts it is made of; and what its files are known by. All of it is what the signed definition says, for a
//! package of the catalog and for an installed one alike; nothing here decides anything.

use codepuppy_contracts::primitives::Sha256Digest;
use serde_json::{Map, Value};

use crate::admission::{self, LedgerEntryKind};
use crate::connector_tools::{self, DeclaredTool, OfferedTool, ToolPresentation, ToolTexts};
use crate::conversion::frontmatter::frontmatter;
use crate::programs::needs_document_runtime;
use crate::provenance::Provenance;

/// How far the publisher stands behind a package.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SupportTier {
    FirstParty,
    Curated,
    #[default]
    Community,
}

/// What a skill or an agent says about a tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolRule {
    Allowed,
    /// It may be used, and is asked for each time.
    Asked,
    Denied,
}

/// The rule of one tool, or of what of it `pattern` names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleFacts {
    pub tool: String,
    pub pattern: Option<String>,
    pub rule: ToolRule,
}

/// How an agent runs, as far as it says so.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentFacts {
    pub model: Option<String>,
    pub effort: Option<String>,
    pub memory: Option<String>,
    pub turns: Option<u64>,
    /// The skills it starts with.
    pub skills: Vec<String>,
}

/// How a connector is reached.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reach {
    /// By the command that starts it.
    Program(String),
    /// At this address.
    Address(String),
}

/// The port of the server on this computer that `url` is the address of; `None` for any other address.
pub(crate) fn own_port(url: &str) -> Option<u16> {
    let (scheme, rest) = url.split_once("://")?;
    let standard = match scheme.to_ascii_lowercase().as_str() {
        "http" => 80,
        "https" => 443,
        _ => return None,
    };
    let address = rest.split(['/', '?', '#']).next()?;
    let (host, port) = match address.rsplit_once(':') {
        Some((host, port)) if !port.ends_with(']') => (host, port.parse().ok()?),
        _ => (address, standard),
    };
    matches!(host.to_ascii_lowercase().as_str(), "localhost" | "127.0.0.1" | "[::1]").then_some(port)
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
    /// The files that come with a skill beside its text, below its folder, with their bytes.
    pub files: Vec<(String, u64)>,
    pub rules: Vec<RuleFacts>,
    pub agent: AgentFacts,
    pub reach: Option<Reach>,
    /// What its publisher says of the tools of a connector.
    pub tools: Vec<DeclaredTool>,
    /// What leaves this computer when a cloud task runs.
    pub sends: Vec<String>,
    /// How many minutes a cloud task takes at the most.
    pub minutes: Option<u64>,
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
    /// It works with the document runtime this app comes with.
    pub needs_document_runtime: bool,
    /// The tools it says it brings; which it really has shows once it is connected.
    pub tools: Vec<String>,
    tool_texts: ToolTexts,
    /// The keys it needs, by what they are called.
    pub keys: Vec<String>,
    /// Digests of its files, by which the catalog may take it back.
    pub files: Vec<Sha256Digest>,
    pub components: Vec<ComponentFacts>,
    pub provenance: Provenance,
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

/// A kernel `Text` as it reads, with the name of each value that is only known later (`renderPluginText`).
fn read(text: Option<&Value>) -> String {
    let named = |part: &Value| {
        let of = |field: &str| part.get(field).and_then(Value::as_str);
        if let Some(secret) = of("secret") {
            return format!("{{secret:{secret}}}");
        }
        if let Some(option) = of("option") {
            return format!("${{user_config.{option}}}");
        }
        if let Some(program) = of("executable") {
            return format!("${{executable:{program}}}");
        }
        let name = match of("binding") {
            Some("pluginRoot") => "CLAUDE_PLUGIN_ROOT",
            Some("projectDir") => "CLAUDE_PROJECT_DIR",
            Some("skillDir") => "CLAUDE_SKILL_DIR",
            Some("pluginData") => "CLAUDE_PLUGIN_DATA",
            Some(other) => other,
            None => part.pointer("/environment/name").and_then(Value::as_str).unwrap_or_default(),
        };
        format!("${{{name}}}")
    };
    list(text).map(|part| part.as_str().map_or_else(|| named(part), str::to_owned)).collect()
}

/// `text` behind the front matter it may begin with.
fn without_front_matter(text: &str) -> &str {
    let Some(rest) = text.strip_prefix("---\n") else { return text };
    rest.split_once("\n---\n").map_or(text, |(_, body)| body.trim_start())
}

/// What `entry` says about tools: what it allows, then what it only names, then what it forbids.
fn rules(entry: &Value) -> Vec<RuleFacts> {
    let of = |field: &str, rule: ToolRule| {
        let rules = list(entry.pointer("/invocation").and_then(|invocation| invocation.get(field)));
        let facts = rules.map(move |own| {
            let pattern = own.get("pattern").and_then(Value::as_str).map(str::to_owned);
            RuleFacts { tool: string(own.get("tool")), pattern, rule }
        });
        facts.collect::<Vec<_>>()
    };
    let (mut rules, denied) = (of("allowedTools", ToolRule::Allowed), of("deniedTools", ToolRule::Denied));
    let is_ruled = |own: &RuleFacts, rules: &[RuleFacts]| {
        rules.iter().any(|rule| (&rule.tool, &rule.pattern) == (&own.tool, &own.pattern))
    };
    let mut named = of("availableTools", ToolRule::Asked);
    named.retain(|own| !is_ruled(own, &rules) && !is_ruled(own, &denied));
    rules.extend(named);
    rules.extend(denied);
    rules
}

fn agent(invocation: &Value) -> AgentFacts {
    let text = |value: Option<&Value>| value.and_then(Value::as_str).map(str::to_owned);
    let model = invocation.get("model");
    let named = |model: &Value| Some(format!("{}/{}", text(model.get("providerID"))?, text(model.get("modelID"))?));
    AgentFacts {
        model: model.and_then(|model| text(model.get("alias")).or_else(|| named(model))),
        effort: text(invocation.get("effort")),
        memory: text(invocation.get("memory")),
        turns: invocation.get("maxTurns").and_then(Value::as_u64),
        skills: strings(invocation.get("preloadSkills")),
    }
}

impl ComponentFacts {
    fn of(entry: &Value, tree: &[(&str, u64)]) -> Option<Self> {
        let of = |pointer: &str| entry.pointer(pointer);
        let folder = of("/directory").and_then(Value::as_str);
        let folder = folder.map(|folder| if folder.is_empty() { String::new() } else { format!("{folder}/") });
        let below = |folder: String| {
            let files = tree.iter().filter_map(|(path, bytes)| Some((path.strip_prefix(folder.as_str())?, *bytes)));
            files.filter(|(path, _)| *path != "SKILL.md").map(|(path, bytes)| (path.to_owned(), bytes)).collect()
        };
        let instruction = read(of("/instruction"));
        let said = || {
            let fields: Option<Map<String, Value>> = frontmatter(&instruction);
            fields.map(|fields| string(fields.get("description"))).unwrap_or_default()
        };
        let description = string(of("/display/shortDescription"));
        let command = || list(of("/command")).map(|word| read(Some(word))).collect::<Vec<_>>().join(" ");
        Some(Self {
            id: string(of("/id")),
            kind: admission::ledger_entry_kind(of("/kind")?.as_str()?)?,
            name: string(of("/sourceName")),
            title: of("/display/displayName").and_then(Value::as_str).map(str::to_owned),
            description: if description.is_empty() { said() } else { description },
            instruction: without_front_matter(&instruction).to_owned(),
            files: folder.map(below).unwrap_or_default(),
            rules: rules(entry),
            agent: of("/invocation").map(agent).unwrap_or_default(),
            reach: match of("/transport").and_then(Value::as_str) {
                None => None,
                Some("stdio") => Some(Reach::Program(command())),
                Some(_) => Some(Reach::Address(read(of("/url")))),
            },
            tools: DeclaredTool::all(entry),
            sends: strings(of("/behavior/upstreamData")),
            minutes: of("/behavior/budgetDefaults/max_wall_clock_sec").and_then(Value::as_u64).map(|most| most / 60),
        })
    }
}

impl PackageFacts {
    /// Those of the definition `value`. What it does not say stays empty.
    pub fn of(value: &Value) -> Self {
        let of = |pointer: &str| value.pointer(pointer);
        let files = || list(of("/tree")).filter(|entry| entry.get("kind").and_then(Value::as_str) == Some("file"));
        let bytes = |entry: &Value| entry.get("bytes").and_then(Value::as_u64).unwrap_or_default();
        let tree: Vec<_> = files().filter_map(|entry| Some((entry.get("path")?.as_str()?, bytes(entry)))).collect();
        let digest = |entry: &Value| Sha256Digest::parse_prefixed(entry.get("digest")?.as_str()?).ok();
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
            needs_document_runtime: needs_document_runtime(value),
            tools: strings(of("/presentation/tools")),
            tool_texts: connector_tools::texts(value),
            keys: list(of("/secrets")).map(|need| string(need.get("label"))).collect(),
            files: files().filter_map(digest).collect(),
            components: list(of("/entries")).filter_map(|entry| ComponentFacts::of(entry, &tree)).collect(),
            provenance: Provenance::of(value),
        }
    }

    /// What its page in `language` tells of the tool `offered` by the connector `part`.
    pub fn tool(&self, part: &str, offered: &OfferedTool<'_>, language: &str) -> ToolPresentation {
        let connector = self.components.iter().find(|own| own.id == part);
        let declared = connector.and_then(|own| own.tools.iter().find(|tool| tool.name == offered.name));
        offered.presented(declared, self.tool_texts.get(language).and_then(|texts| texts.get(offered.name)))
    }

    /// What the skill is called that an agent of it names as `name`.
    pub fn skill_title<'a>(&'a self, name: &'a str) -> &'a str {
        let is_named = |part: &&ComponentFacts| part.kind == LedgerEntryKind::Skill && part.name == name;
        self.components.iter().find(is_named).and_then(|skill| skill.title.as_deref()).unwrap_or(name)
    }

    /// Whether a part of it is a service somewhere else than on this computer; `None` for a package without parts.
    pub fn is_hosted(&self) -> Option<bool> {
        let is_elsewhere = |part: &ComponentFacts| match &part.reach {
            Some(Reach::Address(address)) => own_port(address).is_none(),
            _ => part.kind == LedgerEntryKind::Cloud,
        };
        (!self.components.is_empty()).then(|| self.components.iter().any(is_elsewhere))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::definition::PackageDefinition;

    /// The definition of `id` as alpha-web published it.
    fn published(id: &str) -> Value {
        let bundle: Value =
            serde_json::from_str(include_str!("../../../tests/samples/catalog-v2/snapshot.json")).unwrap();
        let payload = bundle["channels"]["stable"]["payload"]["body"].as_str().unwrap();
        let payload: Value = serde_json::from_str(payload).unwrap();
        let mut packages = payload["packages"].as_array().unwrap().iter();
        packages.find(|package| package["id"] == id).unwrap()["manifest"].clone()
    }

    /// The catalog takes an installed package back by the same digests as one it offers.
    #[test]
    fn the_files_of_a_package_are_those_an_install_is_judged_by() {
        let definition = published("package:core-skills");
        let files = PackageFacts::of(&definition).files;
        assert_eq!(files, PackageDefinition::read(&definition).unwrap().file_digests());
        assert_eq!(files.len(), 24);
    }

    #[test]
    fn only_a_package_the_document_runtime_starts_needs_it() {
        let needs = |id| PackageFacts::of(&published(id)).needs_document_runtime;
        assert!(needs("package:office"));
        assert_eq!(["mcp:git", "package:computer-use", "package:core-skills", "package:video"].map(needs), [false; 4]);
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
        let command = "uvx mcp-server-git@2026.10.10 --repository ${CLAUDE_PROJECT_DIR}";
        assert_eq!((&only.reach, facts.keys.len()), (&Some(Reach::Program(String::from(command))), 0));

        let facts = PackageFacts::of(&published("package:github"));
        assert_eq!(facts.keys, ["GitHub 令牌"]);
        let address = Reach::Address(String::from("https://api.githubcopilot.com/mcp/"));
        assert_eq!(facts.components[0].reach, Some(address));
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
            assert!(!skill.description.is_empty() && skill.files.is_empty(), "{skill:?}");
        }
        // Its own text says what it is for: the publisher gave it no line for a page.
        let agent = PackageFacts::of(&published("agent:bug-triage")).components.remove(0);
        assert!(agent.description.starts_with("只读问题定位 Agent"), "{}", agent.description);
        let denied: Vec<_> = agent.rules.iter().map(|rule| (rule.tool.as_str(), rule.rule)).collect();
        assert_eq!(denied, ["edit", "write", "patch"].map(|tool| (tool, ToolRule::Denied)));
        assert_eq!(agent.agent, AgentFacts::default());

        let guide = PackageFacts::of(&published("skill:mcp-builder")).components.remove(0);
        assert!(guide.files.iter().all(|(file, bytes)| file != "SKILL.md" && *bytes > 0), "{:?}", guide.files);
        assert!(!guide.files.is_empty());
    }

    /// A definition of the shape `packages/codepuppy-kernel/src/plugin-package.ts` allows; the catalog has none
    /// that says all of it.
    #[test]
    fn an_agent_says_how_it_runs_and_what_it_may_use() {
        let facts = PackageFacts::of(&json!({
            "entries": [{
                "kind": "agent",
                "id": "agent:review",
                "sourceName": "review",
                "instruction": ["Read ", { "binding": "pluginRoot" }, "/notes with ", { "secret": "TOKEN" }],
                "invocation": {
                    "allowedTools": [{ "tool": "read" }],
                    "availableTools": [{ "tool": "read" }, { "tool": "mcp__git__log" }, { "tool": "shell", "pattern": "git *" }],
                    "deniedTools": [{ "tool": "edit" }],
                    "model": { "providerID": "platform", "modelID": "deepseek-v4-pro" },
                    "effort": "high",
                    "memory": "project",
                    "maxTurns": 12,
                    "preloadSkills": ["style"]
                }
            }]
        }));
        let [part] = facts.components.as_slice() else { panic!("{facts:?}") };
        assert_eq!(part.instruction, "Read ${CLAUDE_PLUGIN_ROOT}/notes with {secret:TOKEN}");
        let rules: Vec<_> =
            part.rules.iter().map(|own| (own.tool.as_str(), own.pattern.as_deref(), own.rule)).collect();
        let expected = [
            ("read", None, ToolRule::Allowed),
            ("mcp__git__log", None, ToolRule::Asked),
            ("shell", Some("git *"), ToolRule::Asked),
            ("edit", None, ToolRule::Denied),
        ];
        assert_eq!(rules, expected);
        let AgentFacts { model, effort, memory, turns, skills } = &part.agent;
        assert_eq!((model.as_deref(), effort.as_deref()), (Some("platform/deepseek-v4-pro"), Some("high")));
        assert_eq!(
            (memory.as_deref(), *turns, skills.as_slice()),
            (Some("project"), Some(12), &[String::from("style")][..])
        );
    }

    /// Of the same shape: no skill of the catalog has a title of its own.
    #[test]
    fn a_skill_an_agent_names_is_called_by_its_title_where_it_has_one() {
        let skill = |name: &str, title: Option<&str>| json!({ "kind": "skill", "id": format!("skill:{name}"), "sourceName": name, "display": { "displayName": title } });
        let facts = PackageFacts::of(&json!({ "entries": [skill("style", Some("写作风格")), skill("plain", None)] }));
        let called = ["style", "plain", "elsewhere"].map(|name| facts.skill_title(name));
        assert_eq!(called, ["写作风格", "plain", "elsewhere"]);
    }

    #[test]
    fn a_cloud_task_says_what_it_sends() {
        let facts = PackageFacts::of(&published("package:cloud-tasks"));
        assert_eq!(facts.components.len(), 3);
        assert!(facts.components.iter().all(|part| part.kind == LedgerEntryKind::Cloud && !part.sends.is_empty()));
        assert_eq!(facts.components[0].minutes, Some(10));
    }

    #[test]
    fn a_definition_that_says_nothing_has_nothing_to_tell() {
        assert_eq!(PackageFacts::of(&Value::Null), PackageFacts::default());
    }
}
