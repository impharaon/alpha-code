//! The permission rules in the user's own configuration, read as the engine reads them
//! (`normalizeConfig`, `packages/core/src/config/normalize.ts`): `tools`, then `permission`, then
//! `permissions`, one list in the order they are written. Of the rules that match a resource the last
//! one counts (`evaluate`, `packages/core/src/permission.ts`), so the order is part of what they say and
//! the engine is given the list in it.

use std::fmt;

use codepuppy_permissions::rules::RuleEffect;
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
}

impl PermissionRules {
    /// The rules of the JSONC document `source`.
    pub fn of_config(source: &[u8]) -> Result<Self, PermissionRulesError> {
        let text = strip_jsonc(source).map_err(UserConfigError::from)?;
        let config = serde_json::from_str::<Ordered>(&text).map_err(|error| {
            UserConfigError::from(JsoncError::Syntax { line: error.line(), column: error.column() })
        })?;
        let Ordered::Object(_) = &config else { return Err(UserConfigError::NotAnObject.into()) };
        Ok(Self { everywhere: rules_of(&config)? })
    }

    /// The rules that hold for every agent.
    pub fn everywhere(&self) -> &[PermissionRule] {
        &self.everywhere
    }
}

/// The rules `section` has for everyone.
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
