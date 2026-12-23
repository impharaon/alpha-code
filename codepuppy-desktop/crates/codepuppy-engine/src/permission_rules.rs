//! The permission rules in the user's own configuration, read as the engine reads them
//! (`normalizeConfig`, `packages/core/src/config/normalize.ts`): `tools`, then `permission`, then
//! `permissions`, one list in the order they are written. Of the rules that match a resource the last
//! one counts (`evaluate`, `packages/core/src/permission.ts`).
//!
//! The engine asks by these rules and does not say which one made it ask. The host reads them too, so
//! that a call the user wants to be asked about is theirs to answer.

use std::fmt;

use codepuppy_permissions::rules::{RuleEffect, wildcard_match};
use serde::de::{Deserialize, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::{Value, json};

use crate::jsonc::{JsoncError, strip_jsonc};
use crate::projection::UserConfigError;

/// One rule: what it says of an action of the engine for the resources `resource` covers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionRule {
    pub action: String,
    pub resource: String,
    pub effect: RuleEffect,
}

impl PermissionRule {
    fn matches(&self, action: &str, resource: &str) -> bool {
        wildcard_match(action, &self.action) && wildcard_match(resource, &self.resource)
    }

    /// As a member of `permissions`, the engine's own spelling.
    pub fn to_json(&self) -> Value {
        let effect = match self.effect {
            RuleEffect::Allow => "allow",
            RuleEffect::Ask => "ask",
            RuleEffect::Deny => "deny",
        };
        json!({ "action": self.action, "resource": self.resource, "effect": effect })
    }
}

/// Why the rules of a configuration are not known.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PermissionRulesError {
    #[error(transparent)]
    Config(#[from] UserConfigError),
    /// A rule is written in a way this build does not know. The engine leaves such a rule out.
    #[error("the configuration has a permission rule that cannot be read")]
    Malformed,
}

use PermissionRulesError::Malformed;

/// The rules of one configuration.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PermissionRules {
    everywhere: Vec<PermissionRule>,
    /// The rules of each agent that has its own; they come after those for everyone.
    agents: Vec<Vec<PermissionRule>>,
}

impl PermissionRules {
    /// The rules of the JSONC document `source`.
    pub fn of_config(source: &[u8]) -> Result<Self, PermissionRulesError> {
        let text = strip_jsonc(source).map_err(UserConfigError::from)?;
        let config = serde_json::from_str::<Ordered>(&text).map_err(|error| {
            UserConfigError::from(JsoncError::Syntax { line: error.line(), column: error.column() })
        })?;
        let Ordered::Object(_) = &config else { return Err(UserConfigError::NotAnObject.into()) };
        let mut agents = Vec::new();
        for section in ["mode", "agents"] {
            for (_, agent) in config.member(section).map_or(Ok(&[][..]), Ordered::object)? {
                agent.object()?;
                agents.push(rules_of(agent)?);
            }
        }
        agents.retain(|rules| !rules.is_empty());
        Ok(Self { everywhere: rules_of(&config)?, agents })
    }

    /// Adds the rules the managed policy `governance` gives the agents it rewrites
    /// (`governance-materialized.json`).
    pub fn add_governed_agents(&mut self, governance: &[u8]) -> Result<(), PermissionRulesError> {
        let policy = serde_json::from_slice::<Ordered>(governance).map_err(|_| Malformed)?;
        let agents = policy.member("document").and_then(|document| document.member("agent"));
        for (_, agent) in agents.map_or(Ok(&[][..]), Ordered::object)? {
            if let Some(permission) = agent.member("permission") {
                self.agents.push(legacy_rules(permission)?);
            }
        }
        Ok(())
    }

    /// The rules that hold for every agent.
    pub fn everywhere(&self) -> &[PermissionRule] {
        &self.everywhere
    }

    /// [`RuleEffect::Ask`] or [`RuleEffect::Deny`] when the user wants to be asked about, or refuses, this
    /// call of the engine; `None` when no rule holds it back. Which agent the engine asks for is not known,
    /// so one whose rules ask is enough. One whose rules refuse was not asked for: the engine refuses
    /// without asking.
    pub fn hold_back(&self, action: &str, resources: &[&str]) -> Option<RuleEffect> {
        let of = |own: &[PermissionRule]| {
            let last = |resource: &str| {
                let mut rules = own.iter().rev().chain(self.everywhere.iter().rev());
                rules.find(|rule| rule.matches(action, resource)).map(|rule| rule.effect)
            };
            let effects: Vec<_> = resources.iter().filter_map(|resource| last(resource)).collect();
            [RuleEffect::Deny, RuleEffect::Ask].into_iter().find(|effect| effects.contains(effect))
        };
        let asked_for = |own: &Vec<PermissionRule>| of(own) == Some(RuleEffect::Ask);
        of(&[]).or_else(|| self.agents.iter().any(asked_for).then_some(RuleEffect::Ask))
    }
}

/// The rules of the configuration of everyone, or of one agent.
fn rules_of(section: &Ordered) -> Result<Vec<PermissionRule>, PermissionRulesError> {
    let mut rules = Vec::new();
    for (action, enabled) in section.member("tools").map_or(Ok(&[][..]), Ordered::object)? {
        let Ordered::Flag(enabled) = enabled else { return Err(Malformed) };
        let effect = if *enabled { RuleEffect::Allow } else { RuleEffect::Deny };
        rules.push(PermissionRule { action: renamed(action), resource: "*".to_owned(), effect });
    }
    if let Some(permission) = section.member("permission") {
        rules.extend(legacy_rules(permission)?);
    }
    match section.member("permissions") {
        None => {}
        Some(Ordered::List(listed)) => {
            for rule in listed {
                let text = |name: &str| match rule.member(name) {
                    Some(Ordered::Text(text)) => Ok(text.clone()),
                    _ => Err(Malformed),
                };
                let effect = effect(rule.member("effect").ok_or(Malformed)?)?;
                rules.push(PermissionRule { action: text("action")?, resource: text("resource")?, effect });
            }
        }
        Some(_) => return Err(Malformed),
    }
    Ok(rules)
}

/// The rules of a `permission` section: one effect for everything, or for each action one or one for
/// each resource.
fn legacy_rules(permission: &Ordered) -> Result<Vec<PermissionRule>, PermissionRulesError> {
    let rule = |action: &str, resource: &str, effect| PermissionRule {
        action: renamed(action),
        resource: resource.to_owned(),
        effect,
    };
    if let Ordered::Text(_) = permission {
        return Ok(vec![rule("*", "*", effect(permission)?)]);
    }
    let mut rules = Vec::new();
    for (action, said) in permission.object()? {
        match said {
            Ordered::Object(resources) => {
                for (resource, said) in resources {
                    rules.push(rule(action, resource, effect(said)?));
                }
            }
            said => rules.push(rule(action, "*", effect(said)?)),
        }
    }
    Ok(rules)
}

fn effect(value: &Ordered) -> Result<RuleEffect, PermissionRulesError> {
    match value {
        Ordered::Text(text) if text == "allow" => Ok(RuleEffect::Allow),
        Ordered::Text(text) if text == "ask" => Ok(RuleEffect::Ask),
        Ordered::Text(text) if text == "deny" => Ok(RuleEffect::Deny),
        _ => Err(Malformed),
    }
}

/// What an action of the older sections is called now (`normalizeAction`,
/// `packages/core/src/v1/config/migrate.ts`).
fn renamed(action: &str) -> String {
    match action {
        "write" | "patch" | "apply_patch" => "edit",
        "task" => "subagent",
        "bash" => "shell",
        other => other,
    }
    .to_owned()
}

/// A JSON value whose objects keep the order they were written in, which [`Value`] does not.
#[derive(Clone, Debug)]
enum Ordered {
    Object(Vec<(String, Ordered)>),
    List(Vec<Ordered>),
    Text(String),
    Flag(bool),
    /// A number or `null`: no rule has one.
    Other,
}

impl Ordered {
    fn member(&self, name: &str) -> Option<&Self> {
        self.object().ok()?.iter().find(|(key, _)| key == name).map(|(_, value)| value)
    }

    fn object(&self) -> Result<&[(String, Self)], PermissionRulesError> {
        match self {
            Self::Object(entries) => Ok(entries),
            _ => Err(Malformed),
        }
    }
}

impl<'de> Deserialize<'de> for Ordered {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Any;

        impl<'de> Visitor<'de> for Any {
            type Value = Ordered;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON value")
            }

            fn visit_bool<E: Error>(self, flag: bool) -> Result<Ordered, E> {
                Ok(Ordered::Flag(flag))
            }

            fn visit_i64<E: Error>(self, _: i64) -> Result<Ordered, E> {
                Ok(Ordered::Other)
            }

            fn visit_u64<E: Error>(self, _: u64) -> Result<Ordered, E> {
                Ok(Ordered::Other)
            }

            fn visit_f64<E: Error>(self, _: f64) -> Result<Ordered, E> {
                Ok(Ordered::Other)
            }

            fn visit_unit<E: Error>(self) -> Result<Ordered, E> {
                Ok(Ordered::Other)
            }

            fn visit_str<E: Error>(self, text: &str) -> Result<Ordered, E> {
                Ok(Ordered::Text(text.to_owned()))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Ordered, A::Error> {
                let mut list = Vec::new();
                while let Some(item) = items.next_element()? {
                    list.push(item);
                }
                Ok(Ordered::List(list))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Ordered, A::Error> {
                let mut entries: Vec<(String, Ordered)> = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, Ordered>()? {
                    // Written twice, a key keeps its first place and its last value, as `JSON.parse` has it.
                    match entries.iter_mut().find(|(known, _)| *known == key) {
                        Some(known) => known.1 = value,
                        None => entries.push((key, value)),
                    }
                }
                Ok(Ordered::Object(entries))
            }
        }

        deserializer.deserialize_any(Any)
    }
}
