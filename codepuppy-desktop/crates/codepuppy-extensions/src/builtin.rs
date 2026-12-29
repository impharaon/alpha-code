//! What the user changed about the abilities the engine brings itself: its agents hidden, switched off or given
//! another instruction, its commands given another template (`codepuppy-builtin-policy.ts` of the released
//! client). The packages ledger keeps it, and an engine takes it with its configuration.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::known::{Known, Unread};

/// The agents of the engine a user may meet, by name (`packages/core/src/plugin/{agent,plan}.ts`). Those it uses
/// by itself, for a title or a summary, and those of this application are not among them: without them the
/// functions that need them break.
pub const AGENTS: [&str; 4] = [DEFAULT_AGENT, "explore", "general", "plan"];
/// The agents the engine uses by itself.
const INNER_AGENTS: [&str; 3] = ["compaction", "title", "summary"];
/// The agent an engine works with unless it is told another. Without it chats may fail.
pub const DEFAULT_AGENT: &str = "build";
/// Those it uses by itself.
pub(crate) const HIDDEN_AGENTS: [&str; 3] = ["compaction", "summary", "title"];
/// The commands of the engine (`packages/core/src/plugin/command.ts`).
pub const COMMANDS: [&str; 2] = ["init", "review"];

/// One change of the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BuiltinEdit {
    /// Takes the agent out of what the user and a model can choose from, or shows it again.
    Hide {
        agent: String,
        is_hidden: bool,
    },
    /// Takes the agent away from the engine, or gives it back.
    Disable {
        agent: String,
        is_disabled: bool,
    },
    /// What the agent is told in place of its own instruction; nothing brings that back.
    Instruct {
        agent: String,
        text: String,
    },
    /// The template that takes the place of the command's own; nothing brings that back.
    Template {
        command: String,
        text: String,
    },
    Reset,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BuiltinPolicy {
    pub hidden: BTreeSet<String>,
    pub disabled: BTreeSet<String>,
    /// Instructions of agents, by their name.
    pub instructions: BTreeMap<String, String>,
    /// Templates of commands, by their name.
    pub templates: BTreeMap<String, String>,
}

/// Whether the engine brings an agent called `name`: what a configuration says of that is a change of it, and no agent
/// of the user's own.
pub fn is_agent(name: &str) -> bool {
    AGENTS.contains(&name) || INNER_AGENTS.contains(&name)
}

fn put(names: &mut BTreeSet<String>, name: &str, is_in: bool) {
    if is_in {
        names.insert(name.to_owned());
    } else {
        names.remove(name);
    }
}

fn write(texts: &mut BTreeMap<String, String>, name: &str, text: &str) {
    if text.trim().is_empty() {
        texts.remove(name);
    } else {
        texts.insert(name.to_owned(), text.to_owned());
    }
}

impl BuiltinPolicy {
    /// What the ledger keeps as `document`, if the user changed anything so far.
    pub fn read(document: Option<&str>) -> serde_json::Result<Self> {
        document.map_or_else(|| Ok(Self::default()), serde_json::from_str)
    }

    /// This with `edit`. One about anything but the abilities above changes nothing.
    #[must_use]
    pub fn with(&self, edit: &BuiltinEdit) -> BuiltinPolicy {
        let mut policy = self.clone();
        match edit {
            BuiltinEdit::Hide { agent, is_hidden } if AGENTS.contains(&agent.as_str()) => {
                put(&mut policy.hidden, agent, *is_hidden);
            }
            BuiltinEdit::Disable { agent, is_disabled } if AGENTS.contains(&agent.as_str()) => {
                put(&mut policy.disabled, agent, *is_disabled);
            }
            BuiltinEdit::Instruct { agent, text } if AGENTS.contains(&agent.as_str()) => {
                write(&mut policy.instructions, agent, text);
            }
            BuiltinEdit::Template { command, text } if COMMANDS.contains(&command.as_str()) => {
                write(&mut policy.templates, command, text);
            }
            BuiltinEdit::Reset => policy = BuiltinPolicy::default(),
            _ => {}
        }
        policy
    }

    /// What of the engine's configuration says so (`agents` and `commands` of `packages/schema/src/config`).
    pub fn engine_config(&self) -> Map<String, Value> {
        let mut agents: BTreeMap<&str, Map<String, Value>> = BTreeMap::new();
        for (names, field) in [(&self.hidden, "hidden"), (&self.disabled, "disabled")] {
            for name in names {
                agents.entry(name).or_default().insert(field.to_owned(), Value::Bool(true));
            }
        }
        for (name, text) in &self.instructions {
            agents.entry(name).or_default().insert(String::from("system"), text.clone().into());
        }
        let commands = self.templates.iter().map(|(name, text)| (name.clone(), json!({ "template": text })));
        let agents = agents.into_iter().map(|(name, fields)| (name.to_owned(), Value::Object(fields)));
        let sections = [("agents", agents.collect::<Map<_, _>>()), ("commands", commands.collect())];
        let said = sections.into_iter().filter(|(_, section)| !section.is_empty());
        said.map(|(name, section)| (name.to_owned(), Value::Object(section))).collect()
    }
}

impl Known<BuiltinPolicy> {
    /// What is to be kept after `edit`; `None` where that is what there is. What cannot be read is not written over
    /// with one change more: the user can only begin anew.
    pub fn after(&self, edit: &BuiltinEdit) -> Result<Option<BuiltinPolicy>, Unread> {
        if self.is_unread() && *edit != BuiltinEdit::Reset {
            return Err(Unread);
        }
        let policy = self.get().with(edit);
        Ok((self.is_unread() || policy != *self.get()).then_some(policy))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn agent(name: &str) -> String {
        name.to_owned()
    }

    #[test]
    fn what_the_user_changed_becomes_configuration_of_the_engine_and_goes_again() {
        let edits = [
            BuiltinEdit::Hide { agent: agent("explore"), is_hidden: true },
            BuiltinEdit::Disable { agent: agent("explore"), is_disabled: true },
            BuiltinEdit::Instruct { agent: agent("plan"), text: String::from("先问清楚。") },
            BuiltinEdit::Template { command: agent("init"), text: String::from("写一份说明") },
        ];
        let policy = edits.iter().fold(BuiltinPolicy::default(), |policy, edit| policy.with(edit));
        let config = Value::Object(policy.engine_config());
        let expected = json!({
            "agents": { "explore": { "hidden": true, "disabled": true }, "plan": { "system": "先问清楚。" } },
            "commands": { "init": { "template": "写一份说明" } },
        });
        assert_eq!(config, expected);
        let kept = serde_json::to_string(&policy).unwrap();
        assert_eq!(serde_json::from_str::<BuiltinPolicy>(&kept).unwrap(), policy);

        let back = [
            BuiltinEdit::Hide { agent: agent("explore"), is_hidden: false },
            BuiltinEdit::Disable { agent: agent("explore"), is_disabled: false },
            BuiltinEdit::Instruct { agent: agent("plan"), text: String::from("  ") },
        ];
        let policy = back.iter().fold(policy, |policy, edit| policy.with(edit));
        assert_eq!(
            Value::Object(policy.engine_config()),
            json!({ "commands": { "init": { "template": "写一份说明" } } })
        );
        assert_eq!(policy.with(&BuiltinEdit::Reset), BuiltinPolicy::default());
        assert!(BuiltinPolicy::default().engine_config().is_empty());
    }

    /// That what they changed cannot be read is not that they changed nothing. Until it was read once, everything is
    /// there as the engine brings it: what they hid was no matter of permission.
    #[test]
    fn what_the_user_changed_is_not_written_over_while_it_cannot_be_read() {
        let hide = |name: &str| BuiltinEdit::Hide { agent: agent(name), is_hidden: true };
        let hidden = |policy: &BuiltinPolicy| Vec::from_iter(policy.hidden.clone()).join(" ");
        let read = |known: &mut Known<_>, document| {
            known.take(BuiltinPolicy::read(document), BuiltinPolicy::default);
        };
        let mut known = Known::default();
        read(&mut known, Some(r#"{"hidden":3}"#));
        assert_eq!((known.get(), known.after(&hide("plan"))), (&BuiltinPolicy::default(), Err(Unread)));
        assert_eq!(known.after(&BuiltinEdit::Reset), Ok(Some(BuiltinPolicy::default())), "they can begin anew");

        read(&mut known, Some(r#"{"hidden":["plan"]}"#));
        assert_eq!(known.after(&hide("plan")), Ok(None), "it is hidden");
        let both = known.after(&hide("explore")).unwrap().unwrap();
        assert_eq!(hidden(&both), "explore plan");
        read(&mut known, Some("{"));
        assert_eq!((hidden(known.get()).as_str(), known.after(&hide("explore"))), ("plan", Err(Unread)));

        read(&mut known, None);
        assert_eq!((known.get(), known.after(&BuiltinEdit::Reset)), (&BuiltinPolicy::default(), Ok(None)));
        read(&mut known, Some("{"));
        assert_eq!(known.after(&BuiltinEdit::Reset), Ok(Some(BuiltinPolicy::default())), "something else is kept");
    }

    #[test]
    fn an_ability_the_engine_needs_by_itself_cannot_be_changed() {
        for name in ["compaction", "title", "summary", "codepuppy-readonly", "codepuppy-automation-x", "mine"] {
            let agent = name.to_owned();
            let edit = BuiltinEdit::Disable { agent, is_disabled: true };
            assert_eq!(BuiltinPolicy::default().with(&edit), BuiltinPolicy::default(), "{name}");
        }
    }

    /// The agents and the commands are those of the engine in this repository.
    #[test]
    fn the_abilities_are_the_ones_the_engine_brings() {
        let agents = concat!(
            include_str!("../../../../packages/core/src/plugin/agent.ts"),
            include_str!("../../../../packages/core/src/plugin/plan.ts")
        );
        let named = |name: &str| agents.contains(&format!("Agent.ID.make(\"{name}\")"));
        for name in AGENTS.into_iter().filter(|name| *name != DEFAULT_AGENT).chain(INNER_AGENTS) {
            assert!(named(name) && is_agent(name), "{name}");
        }
        assert_eq!(agents.matches("Agent.ID.make(\"").count(), AGENTS.len() - 1 + INNER_AGENTS.len(), "another agent");
        assert!(agents.contains("editor.update(Agent.defaultID"));
        assert!(is_agent(DEFAULT_AGENT) && !is_agent("reviewer"));
        let commands = include_str!("../../../../packages/core/src/plugin/command.ts");
        for name in COMMANDS {
            assert!(commands.contains(&format!("\"{name}\"")), "{name}");
        }
    }
}
