//! A server of the MCP registry as the connector it becomes (ADR-023#import): `convertMcpServerDefinition` of the kernel's
//! converter (`packages/codepuppy-kernel/src/plugin-conversion.ts`), held to it by what it made of recorded records
//! (`testdata/converted-plugins.json`).
//!
//! A record says at which address its server is and which packages start it on this computer, and what has to be filled in
//! for that. The first of these ways that this app can go counts, an address before a package. The record is installed with
//! the connector, with a need in the place of each credential.
//!
//! That converter leaves out what the record says of a value that is filled in: what it is for, what it is unless somebody
//! says otherwise, and that the server does without it. Here a variable or a header the server does without is left out
//! until somebody fills it in, and the connector starts before. It also calls a server by the end of its name, whatever
//! its title is: the one of Figma was found as "Figma MCP Server" and stood on the page as "mcp" once it was installed.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::primitives::Sha256Digest;
use serde_json::{Map, Value, json};

use super::local::{ConvertedLocal, Field, Made, Origin, escaped, is_credential_field, sign_in, spelled, text_parts};
use super::plugin::{PluginOrigin, needed_kernel};
use crate::decoder::{Provider, image_name, is_web_address, text_parts as parts_of};
use crate::facts::own_port;
use crate::receiver::receiver;

/// The file the record is installed as.
const RECORD: &str = "server.json";
/// What a container is started with anyway.
const ALWAYS: [&str; 4] = ["-i", "--interactive", "--rm", "--init"];

/// The connector that the server of `record` becomes. `None` when this app can go none of the ways the record names.
pub fn convert(record: &Value, origin: PluginOrigin) -> Option<ConvertedLocal> {
    let name = record.get("name").and_then(Value::as_str)?;
    let name = name.rsplit('/').next().unwrap_or(name);
    // What it asks for is for what is started or reached of it in the end, which reading it once says.
    let aside = Reading::of(record, name, String::new()).connector()?;
    let mut reading = Reading::of(record, name, receiver(&aside));
    let connector = reading.connector()?;
    let Reading { record: said, mut made, required, .. } = reading;
    for need in &mut made.needs {
        if !need["id"].as_str().is_some_and(|id| required.contains(id)) {
            need["optional"] = true.into();
        }
    }
    let kernel = needed_kernel(std::slice::from_ref(&connector), &made.needs);
    made.entries.push(connector);
    made.files.insert(RECORD.to_owned(), serde_json::to_vec(&said).ok()?);
    let origin = Origin { id: origin.id, authored: &origin.authored, source: origin.source };
    let mut converted = made.package(Provider::McpRegistry, name, origin, &BTreeSet::new()).ok()?;
    let definition = &mut converted.plugin.definition;
    definition["requires"]["kernelRevision"] = kernel.into();
    for field in ["version", "description"] {
        if let Some(text) = record.get(field).filter(|text| text.is_string()) {
            definition[field] = text.clone();
        }
    }
    if let Some(title) = title(record) {
        definition["presentation"] = json!({ "displayName": title });
    }
    Some(converted)
}

/// What the server of `record` is called, for one that says so in as many characters as a definition takes.
pub(crate) fn title(record: &Value) -> Option<&str> {
    text(record, "title").filter(|title| (1..=256).contains(&title.encode_utf16().count()))
}

/// Whether `record` says `field` of itself.
fn says(record: &Value, field: &str) -> bool {
    record.get(field) == Some(&Value::Bool(true))
}

fn text<'a>(record: &'a Value, field: &str) -> Option<&'a str> {
    record.get(field).and_then(Value::as_str)
}

/// The list in `field`; `None` when it is something else, or something in it is not one of what `is_one` knows.
fn list<'a>(record: &'a Value, field: &str, is_one: fn(&Value) -> bool) -> Option<&'a [Value]> {
    let Some(list) = record.get(field) else { return Some(&[]) };
    list.as_array().filter(|list| list.iter().all(is_one)).map(Vec::as_slice)
}

fn is_named(input: &Value) -> bool {
    text(input, "name").is_some()
}

/// What `input` holds unless somebody says otherwise. Of its two fields `value` is the one that nobody changes.
fn given(input: &Value) -> Option<&str> {
    let value = input.get("value").filter(|value| !value.is_null());
    let default = || input.get("default").filter(|default| *default != "");
    value.or_else(default)?.as_str()
}

fn has_variables(input: &Value) -> bool {
    input.get("variables").is_some_and(Value::is_object)
}

/// The first `{name}` in `text`, with what is before it and after it.
fn variable(text: &str) -> Option<(&str, &str, &str)> {
    let mut open = None;
    for (at, c) in text.char_indices() {
        match c {
            '{' => open = Some(at),
            '}' => {
                if let Some(from) = open.take().filter(|from| from + 1 < at) {
                    return Some((text.get(..from)?, text.get(from + 1..at)?, text.get(at + 1..)?));
                }
            }
            _ => {}
        }
    }
    None
}

/// Whether the server at `remote` is reached as it stands there: an address with a gap is that of somebody's own server.
fn is_reachable(remote: &Value) -> bool {
    let url = text(remote, "url").unwrap_or_default();
    matches!(text(remote, "type"), Some("streamable-http" | "sse"))
        && variable(url).is_none()
        && is_web_address(url)
        && list(remote, "headers", is_named).is_some()
}

/// Whether Docker takes `name` for that of a variable.
fn is_variable_name(name: &str) -> bool {
    let odd = |c: char| matches!(c, '=' | '{' | '\u{feff}') || c.is_whitespace() || c < ' ';
    (1..=256).contains(&name.encode_utf16().count()) && !name.contains(odd)
}

/// Whether the flag `argument` is followed by a value where one is filled in.
fn takes_a_value(argument: &Value) -> bool {
    ["valueHint", "placeholder", "choices"].iter().any(|field| argument.get(field).is_some())
        || text(argument, "format").is_some_and(|format| format != "boolean")
}

/// The place of an input in the record.
struct Place<'a> {
    pointer: String,
    /// What the user knows it by.
    label: &'a str,
    /// What stands before the value in the same text.
    before: &'a str,
    /// The server does without it.
    is_optional: bool,
}

/// What an input holds, or one of the variables in it.
struct Held<'a> {
    /// `None` when nobody has given it yet.
    text: Option<&'a str>,
    label: &'a str,
    description: Option<&'a str>,
    is_secret: bool,
    is_optional: bool,
}

/// A record while it is read.
struct Reading {
    /// As it is installed.
    record: Value,
    id: String,
    name: String,
    made: Made,
    /// What the user is asked for already, by what it goes by.
    asked: BTreeMap<String, Sha256Digest>,
    /// The needs the server does not do without.
    required: BTreeSet<String>,
}

impl Reading {
    /// Reads `record` for the connector `name`, which gives what it is given to `receiver`.
    fn of(record: &Value, name: &str, receiver: String) -> Self {
        let mut made = Made::of_plugin();
        made.receiver = receiver;
        Self {
            record: record.clone(),
            id: format!("mcp:{RECORD}#{name}"),
            name: name.to_owned(),
            made,
            asked: BTreeMap::new(),
            required: BTreeSet::new(),
        }
    }

    /// The connector by the first way this app can go. The others ask for nothing.
    fn connector(&mut self) -> Option<Value> {
        let record = self.record.clone();
        let ways = |field: &str| record.get(field).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        if let Some((at, remote)) = ways("remotes").iter().enumerate().find(|(_, remote)| is_reachable(remote)) {
            return Some(self.reached(at, remote));
        }
        ways("packages").iter().enumerate().find_map(|(at, package)| self.started(at, package))
    }

    fn entry(&self, transport: &str) -> Value {
        json!({
            "kind": "mcp", "id": self.id, "sourcePath": RECORD, "sourceName": self.name, "transport": transport,
        })
    }

    /// The connector to the server at `remote`, which [`is_reachable`].
    fn reached(&mut self, at: usize, remote: &Value) -> Value {
        let url = text(remote, "url").unwrap_or_default();
        // An app's own server on this computer has no account to sign in to.
        let mut has_key = own_port(url).is_some();
        let mut headers = Map::new();
        for (header_at, header) in list(remote, "headers", is_named).into_iter().flatten().enumerate() {
            let name = text(header, "name").unwrap_or_default();
            let is_secret = says(header, "isSecret");
            has_key |= is_secret || is_credential_field(name);
            let place = Place {
                pointer: format!("/remotes/{at}/headers/{header_at}"),
                label: name,
                before: "",
                // Servers that need a key say so of it by calling it secret, and turn away who has none.
                is_optional: !is_secret,
            };
            let mut value = self.filled(header, &place);
            if is_secret && name.eq_ignore_ascii_case("authorization") && given(header).is_none() {
                value.insert(0, "Bearer ".into());
            }
            headers.insert(name.to_owned(), value.into());
        }
        let mut entry = self.entry(if text(remote, "type") == Some("sse") { "sse" } else { "http" });
        entry["url"] = json!([url]);
        entry["headers"] = headers.into();
        if !has_key {
            entry["oauth"] = sign_in(&self.id, &self.name, url);
        }
        entry
    }

    /// The connector that `package` starts. `None`, with nothing asked for, when this app cannot start it.
    fn started(&mut self, at: usize, package: &Value) -> Option<Value> {
        let identifier = text(package, "identifier").filter(|identifier| !identifier.is_empty())?;
        let of_runner = list(package, "runtimeArguments", Value::is_object)?;
        let of_server = list(package, "packageArguments", Value::is_object)?;
        let variables = list(package, "environmentVariables", is_named)?;
        if package.pointer("/transport/type").and_then(Value::as_str) != Some("stdio") {
            return None;
        }
        let kind = text(package, "registryType")?;
        if kind == "oci" {
            return self.contained(at, package);
        }
        let version = text(package, "version")?;
        let (mut command, package) = match kind {
            "npm" => (vec![json!(["npx"]), json!(["-y"])], format!("{identifier}@{version}")),
            "pypi" => (vec![json!(["uvx"])], format!("{identifier}=={version}")),
            _ => return None,
        };
        let from = format!("/packages/{at}");
        command.extend(self.arguments(&format!("{from}/runtimeArguments"), of_runner));
        command.push(json!([package]));
        command.extend(self.arguments(&format!("{from}/packageArguments"), of_server));
        let mut entry = self.entry("stdio");
        entry["command"] = command.into();
        entry["environment"] = self.variables(&from, variables, &BTreeSet::new()).into();
        Some(entry)
    }

    /// The connector that is a container of the image `package` names. Docker is told nothing else for it than variables:
    /// where the record wants more, such as a port or a folder of this computer, this is no way to go.
    fn contained(&mut self, at: usize, package: &Value) -> Option<Value> {
        let identifier = text(package, "identifier")?;
        let name = image_name(identifier)?;
        let version = text(package, "version").filter(|_| name.tag.is_none() && name.digest.is_none());
        let image = version.map_or_else(|| identifier.to_owned(), |version| format!("{identifier}:{version}"));
        image_name(&image)?;
        let is_word = |argument: &Value| match text(argument, "type") {
            Some("positional") => true,
            Some("named") => is_named(argument),
            _ => false,
        };
        let words = list(package, "packageArguments", is_word)?;
        let variables = list(package, "environmentVariables", is_named)?;
        if !variables.iter().filter_map(|variable| text(variable, "name")).all(is_variable_name) {
            return None;
        }
        let mut told = Vec::new();
        for (argument_at, argument) in list(package, "runtimeArguments", is_word)?.iter().enumerate() {
            let flag = text(argument, "name").filter(|_| text(argument, "type") == Some("named"))?;
            if ALWAYS.contains(&flag) && given(argument).is_none() && !has_variables(argument) {
                continue;
            }
            let variable = given(argument).filter(|_| matches!(flag, "-e" | "--env"))?;
            let (name, has_value) = variable.split_once('=').map_or((variable, false), |(name, _)| (name, true));
            if !is_variable_name(name) {
                return None;
            }
            // One that has only its name would be that of Docker's own surroundings.
            if has_value {
                told.push((argument_at, argument, name));
            }
        }
        let from = format!("/packages/{at}");
        let names = told.iter().map(|(_, _, name)| *name).collect();
        let mut environment = self.variables(&from, variables, &names);
        for (argument_at, argument, name) in told {
            let pointer = format!("{from}/runtimeArguments/{argument_at}");
            let place = Place { pointer, label: name, before: &format!("{name}="), is_optional: true };
            environment.insert(name.to_owned(), self.filled(argument, &place).into());
        }
        let mut command = vec![json!(["docker"]), json!([image])];
        command.extend(self.arguments(&format!("{from}/packageArguments"), words));
        let mut entry = self.entry("stdio");
        entry["container"] = json!({ "image": image });
        entry["command"] = command.into();
        entry["environment"] = environment.into();
        Some(entry)
    }

    /// The `variables` of a package but those that are `told` in another way.
    fn variables(&mut self, from: &str, variables: &[Value], told: &BTreeSet<&str>) -> Map<String, Value> {
        let mut environment = Map::new();
        for (at, variable) in variables.iter().enumerate() {
            let name = text(variable, "name").unwrap_or_default();
            if !told.contains(name) {
                let pointer = format!("{from}/environmentVariables/{at}");
                let place = Place { pointer, label: name, before: "", is_optional: true };
                environment.insert(name.to_owned(), self.filled(variable, &place).into());
            }
        }
        environment
    }

    /// The words of `arguments`. One that nobody gave a value is asked for where the server needs it, and is left out
    /// where it does not: a word cannot be left out later.
    fn arguments(&mut self, pointer: &str, arguments: &[Value]) -> Vec<Value> {
        let mut words = Vec::new();
        for (at, argument) in arguments.iter().enumerate() {
            let flag = text(argument, "name").filter(|_| text(argument, "type") == Some("named"));
            let takes_a_value = flag.is_none() || takes_a_value(argument);
            let is_needed = says(argument, "isSecret") || says(argument, "isRequired") && takes_a_value;
            let has_value = is_needed || given(argument).is_some() || has_variables(argument);
            if !has_value && takes_a_value {
                continue;
            }
            words.extend(flag.map(|flag| json!([flag])));
            if has_value {
                let label = flag.or(text(argument, "valueHint")).unwrap_or("argument");
                let place = Place { pointer: format!("{pointer}/{at}"), label, before: "", is_optional: false };
                words.push(self.filled(argument, &place).into());
            }
        }
        words
    }

    /// What `input` holds as its parts, with a need for each credential in it and for what nobody has given yet. The
    /// record says so in its place then.
    fn filled(&mut self, input: &Value, place: &Place) -> Vec<Value> {
        let whole = Held {
            text: given(input).map(|text| text.strip_prefix(place.before).unwrap_or(text)),
            label: place.label,
            description: text(input, "description"),
            is_secret: says(input, "isSecret"),
            is_optional: place.is_optional && !says(input, "isRequired"),
        };
        let (mut parts, mut said, mut rest) = (Vec::new(), String::new(), whole.text.unwrap_or_default());
        while let Some((before, name, after)) = variable(rest).filter(|_| has_variables(input)) {
            let pointer = format!("/variables/{}", escaped(name));
            let own = input.pointer(&pointer).unwrap_or(&Value::Null);
            let held = Held {
                text: given(own),
                label: name,
                description: text(own, "description").or(whole.description),
                is_secret: whole.is_secret || says(own, "isSecret"),
                is_optional: whole.is_optional && !says(own, "isRequired"),
            };
            let needs = self.needs(&held, &place.pointer);
            if let Some(needs) = needs.as_ref().filter(|_| held.text.is_some()) {
                self.write(&format!("{}{pointer}", place.pointer), spelled(needs));
            }
            if !before.is_empty() {
                parts.extend(text_parts(before, false));
            }
            said += before;
            said += &needs.as_ref().map_or_else(|| format!("{{{name}}}"), |needs| spelled(needs));
            parts.extend(needs.unwrap_or_else(|| text_parts(held.text.unwrap_or_default(), false)));
            rest = after;
        }
        if parts.is_empty() {
            let Some(needs) = self.needs(&whole, &place.pointer) else { return text_parts(rest, false) };
            said = spelled(&needs);
            parts = needs;
        } else if !rest.is_empty() {
            said += rest;
            parts.extend(text_parts(rest, false));
        }
        if whole.text != Some(&said) {
            self.write(&place.pointer, format!("{}{said}", place.before));
        }
        parts
    }

    /// What is `held` in the input at `pointer` as its parts, with a need for each credential in it or, where nobody has
    /// given it yet, for all of it. `None` when it holds nothing of the kind.
    fn needs(&mut self, held: &Held, pointer: &str) -> Option<Vec<Value>> {
        let pointer = format!("{pointer}/value");
        let field = Field { component: &self.id, file: RECORD, pointer, sensitive: held.is_secret };
        let parts = match held.text {
            Some(text) => self.made.credentials_in(text, held.label, &field, &mut self.asked)?,
            None => vec![self.made.need(held.label, &field, None)],
        };
        let (all, mut ids) = (parts.clone().into(), BTreeSet::new());
        parts_of(&all, "", &mut |part, _| ids.extend(part.get("secret").and_then(Value::as_str).map(str::to_owned)));
        let own = self.made.needs.iter_mut().filter(|need| need["id"].as_str().is_some_and(|id| ids.contains(id)));
        for need in own.filter(|need| need.get("description").is_none()) {
            if let Some(description) = held.description.filter(|description| !description.is_empty()) {
                need["description"] = description.into();
            }
        }
        if !held.is_optional {
            self.required.extend(ids);
        }
        Some(parts)
    }

    /// Has the record say `value` of the input at `pointer`.
    fn write(&mut self, pointer: &str, value: String) {
        if let Some(input) = self.record.pointer_mut(pointer).and_then(Value::as_object_mut) {
            input.insert(String::from("value"), value.into());
            input.remove("default");
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
