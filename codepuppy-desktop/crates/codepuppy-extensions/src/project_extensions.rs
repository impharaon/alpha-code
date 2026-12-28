//! What a project brings along in its own folder that runs on this computer or lets an assistant of its decide more
//! than its words, and when the user is asked about it (`SPEC-project-engine-config-takeover` BR-02, BR-04, BR-06).
//!
//! The extension of the engine leaves out exactly this until the user allowed the project
//! (`packages/ext/src/project-config.ts`). The rest a project has are words, a skill, a command, the prompt of an
//! assistant, and wait for nobody. The settings of OpenCode itself are not read of a project
//! (`SPEC-desktop-sole-authority-and-ux` BR-01).

use std::collections::BTreeSet;

use serde_json::Value;

use crate::governance::ProjectTrustState;
use crate::known::Unread;
use crate::project_plugin::ProjectPlugin;

/// The folder a project keeps what is its own in, with its settings and its plugins.
pub const PROJECT_FOLDER: &str = ".codepuppy";
pub const PROJECT_SETTINGS: &str = "codepuppy.jsonc";
pub const PROJECT_PLUGINS: &str = "plugins";

/// What an assistant of a project decides about itself beside its words.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AgentControl {
    Permissions,
    Model,
    Mode,
    Steps,
    Disabled,
}

impl AgentControl {
    fn of(field: &str) -> Option<Self> {
        Some(match field {
            "permission" | "tools" => Self::Permissions,
            "model" => Self::Model,
            "mode" => Self::Mode,
            "steps" | "maxSteps" => Self::Steps,
            "disable" => Self::Disabled,
            _ => return None,
        })
    }
}

/// What a project brings along that waits for the user, each by its name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectExtensions {
    pub connectors: Vec<String>,
    pub plugins: Vec<ProjectPlugin>,
    pub agents: Vec<(String, BTreeSet<AgentControl>)>,
    /// The installed packages that apply in this project alone and run something.
    pub packages: Vec<String>,
}

impl ProjectExtensions {
    /// What its `settings` say and the `files` in the folder of its plugins are. Settings that cannot be understood
    /// bring nothing: the engine takes nothing of them either.
    pub fn read(settings: Option<&Value>, files: impl IntoIterator<Item = ProjectPlugin>) -> Self {
        let named = |kind: &str| settings.and_then(|settings| settings.get(kind)?.as_object()).into_iter().flatten();
        let agents = named("agent").filter_map(|(name, agent)| {
            let controls: BTreeSet<_> = agent.as_object()?.keys().filter_map(|field| AgentControl::of(field)).collect();
            (!controls.is_empty()).then(|| (name.clone(), controls))
        });
        Self {
            connectors: named("mcp").map(|(name, _)| name.clone()).collect(),
            plugins: files.into_iter().filter(|plugin| plugin.file().ends_with(".js")).collect(),
            agents: agents.collect(),
            packages: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        let Self { connectors, plugins, agents, packages } = self;
        connectors.is_empty() && plugins.is_empty() && agents.is_empty() && packages.is_empty()
    }
}

/// The path of `plugin` in its project, as the user is told of it.
pub fn path_of(plugin: &ProjectPlugin) -> String {
    format!("{PROJECT_FOLDER}/{PROJECT_PLUGINS}/{}", plugin.file())
}

/// What the user is asked about a project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asks {
    /// Whether what it brings along may be loaded at all.
    ToLoad(ProjectExtensions),
    /// Whether these of its plugins may run their code, which nothing holds back
    /// (`SPEC-opencode-js-runtime-plugins` BR-01).
    ToRun(Vec<ProjectPlugin>),
}

impl Asks {
    /// Whether the user is asked: about a project that brings nothing along they are not, though it is for them to say
    /// whether they trust it.
    pub fn is_asked(&self) -> bool {
        !matches!(self, Self::ToLoad(brings) if brings.is_empty())
    }
}

/// What the user is asked about a project they decided `trust` about and that brings `found` along. A project is asked
/// about once: what it gets later goes by the answer that is there. To trust it is no consent to the code of its
/// plugins, so one of those `is_decided` says nothing about is asked about after that, also when the project gets it
/// later. Of one that cannot be read nobody knows what there is to ask, unless the user said no to all of it.
pub fn question(
    trust: ProjectTrustState,
    found: Result<ProjectExtensions, Unread>,
    is_decided: impl Fn(&ProjectPlugin) -> bool,
) -> Result<Option<Asks>, Unread> {
    match trust {
        ProjectTrustState::Undecided => found.map(|found| Some(Asks::ToLoad(found))),
        ProjectTrustState::Trusted => found.map(|mut found| {
            found.plugins.retain(|plugin| !is_decided(plugin));
            (!found.plugins.is_empty()).then_some(Asks::ToRun(found.plugins))
        }),
        ProjectTrustState::Denied | ProjectTrustState::NotRequired => Ok(None),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;

    /// The fields are those the extension of the engine takes out (`AGENT_CONTROL_FIELDS` of
    /// `codepuppy-ext-trust.ts`): one more there is a thing the user would not be told of.
    #[test]
    fn everything_the_engine_leaves_out_is_named_and_words_are_not() {
        let settings = json!({
            "mcp": { "github": { "type": "local", "command": ["npx"] }, "docs": { "type": "remote" } },
            "agent": {
                "all": { "permission": {}, "tools": {}, "model": "m", "disable": true, "mode": "primary", "steps": 1 },
                "long": { "maxSteps": 90, "prompt": "Go on." },
                "words": { "prompt": "Take notes.", "description": "Notes", "color": "red" },
                "broken": 1,
            },
            "command": { "ship": { "template": "Ship it." } },
            "skills": { "paths": ["./.codepuppy/skills"] },
        });
        let files = ["sync.js", "raw.ts", "notes.md"].map(|file| ProjectPlugin::new(file, format!("/app/{file}")));
        let found = ProjectExtensions::read(Some(&settings), files.clone());
        use AgentControl::{Disabled, Mode, Model, Permissions, Steps};
        let mut names = found.connectors.clone();
        names.sort();
        assert_eq!(names, ["docs", "github"]);
        assert_eq!(found.plugins.iter().map(path_of).collect::<Vec<_>>(), [".codepuppy/plugins/sync.js"]);
        let all = BTreeSet::from([Permissions, Model, Mode, Steps, Disabled]);
        assert_eq!(found.agents, [(String::from("all"), all), (String::from("long"), BTreeSet::from([Steps]))]);

        let trust = include_str!("../../../../packages/ext/host/main/codepuppy-ext-trust.ts");
        let (_, list) = trust.split_once("AGENT_CONTROL_FIELDS = [").unwrap();
        let fields = list.split_once(']').unwrap().0.split(',').map(|field| field.trim().trim_matches('"'));
        let fields: Vec<_> = fields.collect();
        assert_eq!((fields.len(), fields.iter().filter_map(|field| AgentControl::of(field)).count()), (7, 7));

        for nothing in [None, Some(json!([])), Some(json!({ "mcp": {}, "agent": { "words": { "prompt": "" } } }))] {
            assert!(ProjectExtensions::read(nothing.as_ref(), [files[1].clone()]).is_empty(), "{nothing:?}");
        }
    }

    #[test]
    fn it_is_asked_about_once_and_only_when_it_is_known() {
        use ProjectTrustState::{Denied, Trusted, Undecided};
        let nobody = |_: &ProjectPlugin| false;
        let brings = ProjectExtensions { packages: vec![String::from("Review")], ..ProjectExtensions::default() };
        assert_eq!(question(Undecided, Ok(brings.clone()), nobody), Ok(Some(Asks::ToLoad(brings.clone()))));
        for trust in [Trusted, Denied] {
            assert_eq!(question(trust, Ok(brings.clone()), nobody), Ok(None), "{trust:?}");
        }
        let nothing = question(Undecided, Ok(ProjectExtensions::default()), nobody).unwrap().unwrap();
        assert_eq!((nothing.is_asked(), Asks::ToLoad(brings).is_asked()), (false, true), "it brings nothing");
        // It could not be read whole, which is not that it brings nothing.
        let unread = [Undecided, Trusted, Denied].map(|trust| question(trust, Err(Unread), nobody));
        assert_eq!(unread, [Err(Unread), Err(Unread), Ok(None)]);
    }

    /// `SPEC-opencode-js-runtime-plugins` AC-08.
    #[test]
    fn the_code_of_a_plugin_is_asked_about_after_the_project_and_once_for_each() {
        use ProjectTrustState::{Denied, Trusted, Undecided};
        let [first, later] = ["first.js", "later.js"].map(|file| ProjectPlugin::new(file, format!("/app/{file}")));
        let brings = ProjectExtensions { plugins: vec![first.clone(), later.clone()], ..ProjectExtensions::default() };
        let asks = |trust, decided: &[&ProjectPlugin]| {
            question(trust, Ok(brings.clone()), |plugin| decided.contains(&plugin)).unwrap()
        };
        assert_eq!(asks(Undecided, &[]), Some(Asks::ToLoad(brings.clone())));
        assert_eq!(asks(Trusted, &[]), Some(Asks::ToRun(vec![first.clone(), later.clone()])));
        assert_eq!(asks(Trusted, &[&first]), Some(Asks::ToRun(vec![later.clone()])));
        assert_eq!(asks(Trusted, &[&first, &later]), None);
        assert_eq!(asks(Denied, &[]), None, "nothing of the project runs");
    }
}
