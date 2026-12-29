//! The connectors and the agents the user wrote into the document themselves: what an engine has of them comes with no
//! package. The page of the extensions lists them beside the packages, and what is pressed there changes one of them
//! at its own place.

use std::collections::BTreeMap;

use codepuppy_contracts::primitives::{Redacted, Sha256Digest};
use serde_json::{Map, Value};

use super::{CapabilityDocument, CapabilityEditError, CapabilityKey};
use crate::jsonc::{EditError, JsoncError, parse_object, write_at};

/// What is `true` in an entry that is switched off (`packages/schema/src/{mcp,config/agent}.ts`).
const DISABLED: &str = "disabled";
/// Where a connector works that runs on this computer, and what stands there for the folder that is open.
const WORKS_IN: &str = "cwd";
const OPEN_FOLDER: &str = "{workspace}";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WrittenKind {
    Connector,
    Agent,
}

impl WrittenKind {
    pub(super) const fn key(self) -> CapabilityKey {
        match self {
            Self::Connector => CapabilityKey::Mcp,
            Self::Agent => CapabilityKey::Agents,
        }
    }

    /// The members down to the object that has the entries of this kind by their names.
    const fn place(self) -> &'static [&'static str] {
        match self {
            Self::Connector => &["mcp", "servers"],
            Self::Agent => &["agents"],
        }
    }
}

/// One entry, by its name.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct WrittenRef {
    pub kind: WrittenKind,
    pub name: String,
}

/// What the user asks to be made of an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WrittenChange {
    Switch { is_on: bool },
    Remove,
}

/// Where a connector works that was to work in another folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moved {
    /// There: the document says so by now.
    Now,
    /// There, as the document said before.
    Before,
    /// Wherever it is started: the document says nothing of it.
    Anywhere,
    /// Where somebody wrote since it was to be moved. That stands.
    Elsewhere,
}

impl Moved {
    /// The folder it has to be started in for that, of the one it was started in `before` and the one the user `chose`.
    /// What the document says anew the engine starts by itself.
    pub fn starts_in<F>(self, before: F, chose: F) -> Option<F> {
        match self {
            Self::Now | Self::Elsewhere => None,
            Self::Before => Some(before),
            Self::Anywhere => Some(chose),
        }
    }
}

/// A connector. What it is set to stays in the document: a key may be among it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WrittenConnector {
    pub name: String,
    pub is_on: bool,
    /// Of all that is written of it. What was heard of it before it was written anew says nothing of it now.
    pub revision: Sha256Digest,
    /// The folder it says it works in; `None` for the one that is open.
    works_in: Option<String>,
}

/// Where a connector is reached that is no program the engine starts. There may be a key in the address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WrittenAddress {
    pub url: Redacted<String>,
    /// It speaks in an event stream, and is written to at another path than that of the address.
    pub is_event_stream: bool,
    /// As in [`WrittenConnector`].
    pub revision: Sha256Digest,
}

/// Where the connectors are reached that are on in the document `text`, by name.
pub fn connector_addresses(text: &str) -> Result<BTreeMap<String, WrittenAddress>, JsoncError> {
    let members = parse_object(text)?;
    let on = entries(&members, WrittenKind::Connector).filter(|(_, fields, _)| is_on(fields));
    let reached = on.filter_map(|(name, fields, value)| {
        let said = |member: &str| fields.get(member).and_then(Value::as_str);
        let url = said("url").filter(|_| said("type") == Some("remote"))?;
        let address = WrittenAddress {
            url: Redacted::new(url.to_owned()),
            is_event_stream: said("transport") == Some("sse"),
            revision: revision(value),
        };
        Some((name.clone(), address))
    });
    Ok(reached.collect())
}

/// How an agent is reached.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WrittenMode {
    #[default]
    Primary,
    Subagent,
    All,
}

/// What an agent says of a tool, or of what of it `resource` names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WrittenRule {
    pub tool: String,
    pub resource: String,
    pub effect: WrittenEffect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WrittenEffect {
    Allow,
    Ask,
    Deny,
}

/// An agent, with what it says of itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WrittenAgent {
    pub name: String,
    pub is_on: bool,
    pub description: String,
    pub mode: WrittenMode,
    /// The model with its provider, and how hard it thinks.
    pub model: Option<String>,
    pub variant: Option<String>,
    pub steps: Option<u64>,
    pub instruction: String,
    pub rules: Vec<WrittenRule>,
}

/// The entries of one document.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Written {
    pub connectors: Vec<WrittenConnector>,
    pub agents: Vec<WrittenAgent>,
}

impl Written {
    /// Those of the document with these `members`.
    pub(super) fn of(members: &Map<String, Value>) -> Written {
        let connector = |(name, fields, value): (&String, &Map<String, Value>, &Value)| WrittenConnector {
            name: name.clone(),
            is_on: is_on(fields),
            revision: revision(value),
            works_in: works_in(fields).map(str::to_owned),
        };
        Written {
            connectors: entries(members, WrittenKind::Connector).map(connector).collect(),
            agents: entries(members, WrittenKind::Agent).map(|(name, fields, _)| agent(name, fields)).collect(),
        }
    }

    /// The connectors that are on, by name, each with all that is written of it.
    pub fn connectors_on(&self) -> BTreeMap<String, Sha256Digest> {
        self.connectors.iter().filter(|own| own.is_on).map(|own| (own.name.clone(), own.revision)).collect()
    }

    /// The folder the connector `name` says it works in, which is what it is moved from.
    pub fn works_in(&self, name: &str) -> Option<&str> {
        self.connectors.iter().find(|own| own.name == name)?.works_in.as_deref()
    }

    /// Whether the entry `of` is on; `None` for one that is not there.
    pub fn is_on(&self, of: &WrittenRef) -> Option<bool> {
        match of.kind {
            WrittenKind::Connector => self.connectors.iter().find(|own| own.name == of.name).map(|own| own.is_on),
            WrittenKind::Agent => self.agents.iter().find(|own| own.name == of.name).map(|own| own.is_on),
        }
    }
}

/// Why the document that is stored has no effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoEffect {
    /// Its text is no capability document.
    Broken,
    /// Nobody could read a text of it.
    Unread(CapabilityEditError),
}

/// What is known of the entries of the document that is stored. While that has no effect the engines go on with the
/// last one that had one, and so does every page. Before there was one nobody knows what the user has, which is
/// another answer than that they have nothing.
#[derive(Debug, Default)]
pub struct KnownEntries {
    last: Written,
    is_known: bool,
    why_not: Option<NoEffect>,
}

impl KnownEntries {
    /// The document was read again.
    pub fn read(&mut self, found: &Result<CapabilityDocument, CapabilityEditError>) {
        self.why_not = match found {
            Ok(document) if document.is_usable => {
                self.last.clone_from(&document.written);
                self.is_known = true;
                None
            }
            Ok(_) => Some(NoEffect::Broken),
            Err(error) => Some(NoEffect::Unread(error.clone())),
        };
    }

    /// Those of the last document that had an effect.
    pub const fn entries(&self) -> &Written {
        &self.last
    }

    /// Whether there was one: without it [`Self::entries`] has none because nobody knows them.
    pub const fn is_known(&self) -> bool {
        self.is_known
    }

    /// Why what is stored now has no effect, as far as it was read.
    pub const fn why_not(&self) -> Option<&NoEffect> {
        self.why_not.as_ref()
    }
}

/// The entries of `kind` by their names, each with its fields. What is no object the engine does not read either.
fn entries(
    members: &Map<String, Value>,
    kind: WrittenKind,
) -> impl Iterator<Item = (&String, &Map<String, Value>, &Value)> {
    let (first, below) = kind.place().split_first().map_or(("", &[][..]), |(first, below)| (*first, below));
    let object = below.iter().fold(members.get(first), |within, name| within?.get(name));
    let entries = object.and_then(Value::as_object).into_iter().flatten();
    entries.filter_map(|(name, value)| Some((name, value.as_object()?, value)))
}

fn revision(value: &Value) -> Sha256Digest {
    Sha256Digest::hash_bytes(value.to_string().as_bytes())
}

fn is_on(fields: &Map<String, Value>) -> bool {
    fields.get(DISABLED).and_then(Value::as_bool) != Some(true)
}

/// Where the connector with these `fields` says it works. `None` where it says nothing of that, or that it is the folder
/// that is open: it does wherever it is started then.
fn works_in(fields: &Map<String, Value>) -> Option<&str> {
    let runs_here = fields.get("type").and_then(Value::as_str) != Some("remote");
    let place = fields.get(WORKS_IN)?.as_str()?;
    (runs_here && !place.contains(OPEN_FOLDER)).then_some(place)
}

fn agent(name: &str, fields: &Map<String, Value>) -> WrittenAgent {
    let text = |value: Option<&Value>| value.and_then(Value::as_str).map(str::to_owned);
    let model = fields.get("model");
    let (model, variant) = match model.and_then(Value::as_str) {
        // `provider/model`, with `#` before how hard it thinks (`packages/schema/src/config/model.ts`).
        Some(short) => match short.split_once('#') {
            Some((model, variant)) => (Some(model.to_owned()), Some(variant.to_owned())),
            None => (Some(short.to_owned()), None),
        },
        None => {
            let part = |field: &str| text(model.and_then(|model| model.get(field)));
            let named = part("providerID").zip(part("model")).map(|(provider, model)| format!("{provider}/{model}"));
            (named, part("variant"))
        }
    };
    let rule = |rule: &Value| {
        let part = |field: &str| text(rule.get(field));
        let effect = match rule.get("effect")?.as_str()? {
            "allow" => WrittenEffect::Allow,
            "ask" => WrittenEffect::Ask,
            "deny" => WrittenEffect::Deny,
            _ => return None,
        };
        Some(WrittenRule { tool: part("action")?, resource: part("resource")?, effect })
    };
    let rules = fields.get("permissions").and_then(Value::as_array).into_iter().flatten().filter_map(rule);
    WrittenAgent {
        name: name.to_owned(),
        is_on: is_on(fields),
        description: text(fields.get("description")).unwrap_or_default(),
        mode: match fields.get("mode").and_then(Value::as_str) {
            Some("subagent") => WrittenMode::Subagent,
            Some("all") => WrittenMode::All,
            _ => WrittenMode::Primary,
        },
        model,
        variant,
        steps: fields.get("steps").and_then(Value::as_u64),
        instruction: text(fields.get("system")).unwrap_or_default(),
        rules: rules.collect(),
    }
}

/// `text` with `change` made to the entry `of`, and every other byte as it was. An entry that is not there any more
/// has nothing to change.
pub(super) fn changed(text: &str, of: &WrittenRef, change: WrittenChange) -> Result<String, EditError> {
    let is_on_in = |text: &str| Ok::<_, EditError>(Written::of(&parse_object(text)?).is_on(of));
    let names = of.kind.place().iter().copied().chain([of.name.as_str()]);
    let mut path: Vec<String> = names.map(str::to_owned).collect();
    let (value, wanted) = match (is_on_in(text)?, change) {
        (None, _) => return Ok(text.to_owned()),
        (Some(_), WrittenChange::Remove) => (None, None),
        (Some(now), WrittenChange::Switch { is_on }) if now == is_on => return Ok(text.to_owned()),
        (Some(_), WrittenChange::Switch { is_on }) => {
            path.push(DISABLED.to_owned());
            ((!is_on).then_some("true"), Some(is_on))
        }
    };
    let next = write_at(text, &path, value)?;
    // Whatever the layout is, the text says what was asked for, or it is not stored.
    if is_on_in(&next)? == wanted { Ok(next) } else { Err(JsoncError::Malformed.into()) }
}

/// What becomes of the connector `name` in `text`, which worked in `from` as it was asked to work in `to`, and the text
/// that says so where that is another one, every other byte as it was. Where it works in no folder of its own, or not in
/// `from` any more, the text stays.
pub(super) fn moved(
    text: &str,
    name: &str,
    (from, to): (Option<&str>, &str),
) -> Result<(Moved, Option<String>), EditError> {
    let place = |text: &str| {
        let members = parse_object(text)?;
        let own = entries(&members, WrittenKind::Connector).find(|(own, ..)| *own == name);
        Ok::<_, EditError>(own.and_then(|(_, fields, _)| works_in(fields)).map(str::to_owned))
    };
    match place(text)?.as_deref() {
        now if now != from => return Ok((Moved::Elsewhere, None)),
        None => return Ok((Moved::Anywhere, None)),
        Some(now) if now == to => return Ok((Moved::Before, None)),
        Some(_) => {}
    }
    let names = WrittenKind::Connector.place().iter().copied().chain([name, WORKS_IN]);
    let path: Vec<String> = names.map(str::to_owned).collect();
    let next = write_at(text, &path, Some(&Value::from(to).to_string()))?;
    if place(&next)?.as_deref() == Some(to) { Ok((Moved::Now, Some(next))) } else { Err(JsoncError::Malformed.into()) }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const DOCUMENT: &str = r##"{
  // what I use at work
  "mcp": {
    "servers": {
      "docs": { "type": "remote", "url": "https://docs.example/mcp", "headers": { "Authorization": "Bearer mine" } },
      /* only at home */
      "search": {
        "type": "local",
        "command": ["search-mcp"],
        "disabled": true, // for now
      },
      "broken": "https://no.object",
    },
    "timeout": 30000,
  },
  "agents": {
    "reviewer": {
      "description": "Reads a change before it goes out",
      "mode": "subagent",
      "model": "codepuppy/gpt-5.2#high",
      "steps": 12,
      "system": "Read it twice.",
      "permissions": [
        { "action": "edit", "resource": "*", "effect": "deny" },
        { "action": "bash", "resource": "git *", "effect": "allow" },
        { "action": "read", "resource": "*", "effect": "perhaps" },
      ],
    },
    "writer": { "model": { "providerID": "own", "model": "a/b" }, "disabled": true },
  },
}
"##;

    fn of(kind: WrittenKind, name: &str) -> WrittenRef {
        WrittenRef { kind, name: name.to_owned() }
    }

    fn written(text: &str) -> Written {
        Written::of(&parse_object(text).unwrap())
    }

    #[test]
    fn the_entries_say_what_a_page_shows_of_them_and_never_what_they_are_set_to() {
        let found = written(DOCUMENT);
        let connectors: Vec<_> = found.connectors.iter().map(|own| (own.name.as_str(), own.is_on)).collect();
        assert_eq!(connectors, [("docs", true), ("search", false)], "what is no object reaches no engine");
        assert_eq!(found.connectors_on().into_keys().collect::<Vec<_>>(), ["docs"]);
        assert!(!format!("{found:?}").contains("Bearer"), "a key stays in the document");
        let rule = |tool: &str, resource: &str, effect| WrittenRule {
            tool: tool.to_owned(),
            resource: resource.to_owned(),
            effect,
        };
        let reviewer = WrittenAgent {
            name: "reviewer".to_owned(),
            is_on: true,
            description: "Reads a change before it goes out".to_owned(),
            mode: WrittenMode::Subagent,
            model: Some("codepuppy/gpt-5.2".to_owned()),
            variant: Some("high".to_owned()),
            steps: Some(12),
            instruction: "Read it twice.".to_owned(),
            rules: vec![rule("edit", "*", WrittenEffect::Deny), rule("bash", "git *", WrittenEffect::Allow)],
        };
        assert_eq!(found.agents[0], reviewer);
        let writer = &found.agents[1];
        assert_eq!((writer.name.as_str(), writer.is_on, writer.mode), ("writer", false, WrittenMode::Primary));
        assert_eq!((writer.model.as_deref(), writer.variant.as_deref()), (Some("own/a/b"), None));
        for empty in ["{}", r#"{ "mcp": 1, "agents": [] }"#, r#"{ "mcp": { "servers": null } }"#] {
            assert_eq!(written(empty), Written::default(), "{empty}");
        }
    }

    #[test]
    fn a_connector_that_is_on_is_reached_where_the_document_says() {
        let text = DOCUMENT.replace(
            r#""broken": "#,
            r#""design": { "type": "remote", "url": "http://localhost:3845/mcp?key=mine" },
      "off": { "type": "remote", "url": "http://localhost:3846/mcp", "disabled": true },
      "old": { "type": "remote", "transport": "sse", "url": "http://localhost:3848/sse" },
      "program": { "type": "local", "command": ["serves"], "url": "http://localhost:3847/mcp" },
      "broken": "#,
        );
        let found = connector_addresses(&text).unwrap();
        let reached: Vec<_> = found
            .iter()
            .map(|(name, address)| (name.as_str(), address.url.expose_secret().as_str(), address.is_event_stream))
            .collect();
        let expected = [
            ("design", "http://localhost:3845/mcp?key=mine", false),
            ("docs", "https://docs.example/mcp", false),
            ("old", "http://localhost:3848/sse", true),
        ];
        assert_eq!(reached, expected);
        assert_eq!(found["design"].revision, written(&text).connectors_on()["design"]);
        assert!(!format!("{found:?}").contains("key=mine"), "a key in an address stays out of what is printed");
        assert_eq!(connector_addresses("{}"), Ok(BTreeMap::new()));
        assert!(connector_addresses("{ \"mcp\": ").is_err());
    }

    #[test]
    fn a_connector_written_anew_is_another_and_one_only_laid_out_anew_is_not() {
        let revision = |text: &str| written(text).connectors[0].revision;
        let docs = revision(DOCUMENT);
        assert_eq!(revision(&DOCUMENT.replace(r#""type": "remote", "#, "\n\"type\":\"remote\", // there\n")), docs);
        assert_ne!(revision(&DOCUMENT.replace("docs.example", "docs.example.com")), docs);
    }

    #[test]
    fn a_change_touches_the_place_of_its_entry_alone() {
        let off = WrittenChange::Switch { is_on: false };
        let on = WrittenChange::Switch { is_on: true };
        let docs = of(WrittenKind::Connector, "docs");
        let docs_off = changed(DOCUMENT, &docs, off).unwrap();
        assert_eq!(docs_off, DOCUMENT.replace("mine\" } }", "mine\" }, \"disabled\": true }"));
        assert_eq!(changed(&docs_off, &docs, on).unwrap(), DOCUMENT, "on again it is written as it was");
        let search = of(WrittenKind::Connector, "search");
        let search_on = changed(DOCUMENT, &search, on).unwrap();
        assert_eq!(search_on, DOCUMENT.replace("        \"disabled\": true, // for now\n", "        // for now\n"));
        let writer = of(WrittenKind::Agent, "writer");
        assert_eq!(written(&changed(DOCUMENT, &writer, on).unwrap()).is_on(&writer), Some(true));

        let gone = changed(DOCUMENT, &docs, WrittenChange::Remove).unwrap();
        let line = DOCUMENT.lines().find(|line| line.contains("\"docs\"")).unwrap();
        assert_eq!(gone, DOCUMENT.replace(&format!("{line}\n"), ""));
        // One that is that way already, or that is not there any more, has nothing to change.
        for (entry, change) in [
            (&docs, on),
            (&search, off),
            (&of(WrittenKind::Agent, "docs"), WrittenChange::Remove),
            (&of(WrittenKind::Connector, "elsewhere"), off),
        ] {
            assert_eq!(changed(DOCUMENT, entry, change).unwrap(), DOCUMENT, "{entry:?}");
        }
    }

    #[test]
    fn a_connector_that_says_where_it_works_is_moved_there_and_no_other() {
        let of = |fields: &str| {
            format!("{{\n  // mine\n  \"mcp\": {{ \"servers\": {{ \"notes\": {{ {fields} }} }} }}\n}}\n")
        };
        let own = |place: &str| of(&format!("\"command\": [\"notes\"], \"cwd\": \"{place}\", // there\n"));
        let folder = "/work/\u{56fe} \"1\"";
        let there = own("/work/\u{56fe} \\\"1\\\"");
        let there_now = (Moved::Now, Some(there.clone()));
        assert_eq!(moved(&own("/gone"), "notes", (Some("/gone"), folder)).unwrap(), there_now);
        let before = moved(&there, "notes", (Some(folder), folder)).unwrap();
        assert_eq!(before, (Moved::Before, None), "it works there already");
        for anywhere in [
            own("{workspace}/tools"),
            of("\"command\": [\"notes\"]"),
            of("\"type\": \"remote\", \"url\": \"https://notes.example\", \"cwd\": \"/gone\""),
            String::from("{}"),
        ] {
            assert_eq!(moved(&anywhere, "notes", (None, folder)).unwrap(), (Moved::Anywhere, None), "{anywhere}");
            assert_eq!(written(&anywhere).works_in("notes"), None, "{anywhere}");
            // It said where it works as it was to be moved, and somebody took that away since.
            let since = moved(&anywhere, "notes", (Some("/gone"), folder)).unwrap();
            assert_eq!(since, (Moved::Elsewhere, None), "{anywhere}");
        }
        assert_eq!(written(&own("/gone")).works_in("notes"), Some("/gone"));
        assert_eq!(moved(&own("/gone"), "other", (None, folder)).unwrap(), (Moved::Anywhere, None));
        let twice = of("\"cwd\": \"/a\", \"cwd\": \"/b\"");
        assert!(matches!(moved(&twice, "notes", (Some("/b"), folder)), Err(EditError::Duplicate(_))));

        let starts_in = [Moved::Now, Moved::Before, Moved::Anywhere, Moved::Elsewhere];
        let starts_in = starts_in.map(|moved| moved.starts_in("/open", folder));
        assert_eq!(starts_in, [None, Some("/open"), Some(folder), None]);
    }

    #[test]
    fn a_change_that_would_not_say_what_was_asked_for_is_none() {
        let reviewer = of(WrittenKind::Agent, "reviewer");
        let twice = r#"{ "agents": { "reviewer": {}, "reviewer": { "steps": 1 } } }"#;
        for change in [WrittenChange::Switch { is_on: false }, WrittenChange::Remove] {
            assert!(matches!(changed(twice, &reviewer, change), Err(EditError::Duplicate(_))), "{change:?}");
        }
        let layouts = [r#"{"agents":{"reviewer":{}}}"#, "{\"agents\":{\"reviewer\":{ // note\n}}}"];
        for text in layouts {
            let off = changed(text, &reviewer, WrittenChange::Switch { is_on: false }).unwrap();
            assert_eq!(written(&off).is_on(&reviewer), Some(false), "{off}");
            assert_eq!(written(&changed(text, &reviewer, WrittenChange::Remove).unwrap()).is_on(&reviewer), None);
        }
    }
}
