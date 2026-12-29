//! What becomes of the fields of a skill or an agent that comes from a file, for the user to read before they agree: what
//! each is here, as the converted package has it, and which are left behind.

use serde_json::{Map, Value};

use super::{LocalFile, LocalFileRefusal, Made, SKILL, convert, string, strings};
use crate::conversion::ConvertedPlugin;
use crate::foreign::{UnmappedFieldKind, classify_md_field};

/// No list here is longer, and no text.
const MAX_LISTED: usize = 20;
const MAX_CHARS: usize = 200;

/// What a field of the front matter is here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldUse {
    /// What the skill or the agent is called here. An agent goes by its file, whatever its field says.
    Name(String),
    /// What the pages call it.
    Title(String),
    Description,
    /// `None` for that of the chat.
    Model(Option<String>),
    Effort(String),
    Memory(String),
    Turns(u64),
    /// Whether the chat goes on while it works.
    InBackground(bool),
    /// The tools it has. It has no others.
    Tools(Vec<String>),
    /// Those it uses without asking.
    Allowed(Vec<String>),
    Denied(Vec<String>),
    /// The skills it begins with.
    Skills(Vec<String>),
    Arguments(Vec<String>),
    /// It is done by this agent.
    Agent(String),
    /// It is done in a chat of its own.
    Apart,
    /// The files it is about.
    Files(Vec<String>),
    /// The connectors it works with.
    Connectors(Vec<String>),
    /// Whether the user can call it.
    ByUser(bool),
    /// Whether the model takes it up by itself.
    ByModel(bool),
}

/// One field of the front matter: what it is here, or why it is nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldMatch {
    pub field: String,
    pub becomes: Result<FieldUse, UnmappedFieldKind>,
}

/// [`convert`], and what became of each field of the skill or the agent it is: those that are something here first.
pub fn convert_with_fields(
    path: &str,
    file: LocalFile,
) -> Result<(ConvertedPlugin, Vec<FieldMatch>), LocalFileRefusal> {
    let content = match &file {
        LocalFile::Skill { files, .. } => files.get(SKILL).cloned(),
        LocalFile::Agent(content) => Some(content.clone()),
        LocalFile::Servers(_) | LocalFile::Command { .. } => None,
    };
    let plugin = convert(path, file)?;
    let Some(content) = content else { return Ok((plugin, Vec::new())) };
    let (_, data) = Made::definition(&content)?;
    let entry = plugin.definition.pointer("/entries/0").unwrap_or(&Value::Null);
    let matched = |field: &String| {
        let becomes = used(field, &data, entry);
        FieldMatch {
            field: cut(field),
            becomes: becomes.ok_or(classify_md_field(field).unwrap_or(UnmappedFieldKind::UnsupportedSetting)),
        }
    };
    let mut fields: Vec<FieldMatch> = data.keys().map(matched).collect();
    let place = |own: &FieldMatch| match &own.becomes {
        Ok(FieldUse::Name(_)) => 0,
        Ok(FieldUse::Title(_)) => 1,
        Ok(FieldUse::Description) => 2,
        Ok(_) => 3,
        Err(_) => 4,
    };
    fields.sort_by_key(place);
    Ok((plugin, fields))
}

/// What `field` of `data` is in `entry`, which was made of it. `None` when nothing in there comes of it.
fn used(field: &str, data: &Map<String, Value>, entry: &Value) -> Option<FieldUse> {
    let invocation = entry.get("invocation")?;
    let text = |name: &str| invocation.get(name).and_then(Value::as_str).map(cut);
    let list = |name: &str| listed(strings(invocation.get(name)));
    let is = |name: &str| invocation.get(name).and_then(Value::as_bool);
    let rules = |name: &str| {
        let rules = invocation.get(name).and_then(Value::as_array)?;
        listed(rules.iter().filter_map(rule).map(Value::String).collect())
    };
    Some(match field {
        "name" => FieldUse::Name(entry.get("sourceName")?.as_str().map(cut)?),
        "title" => FieldUse::Title(entry.pointer("/display/displayName")?.as_str().map(cut)?),
        "description" => string(data, field).map(|_| FieldUse::Description)?,
        "model" => match invocation.get("model") {
            None => return (string(data, field) == Some("inherit")).then_some(FieldUse::Model(None)),
            Some(model) => {
                let of = |name: &str| model.get(name).and_then(Value::as_str);
                let named = || Some(format!("{}/{}", of("providerID")?, of("modelID")?));
                FieldUse::Model(Some(cut(&of("alias").map(str::to_owned).or_else(named)?)))
            }
        },
        "effort" => FieldUse::Effort(text(field)?),
        "memory" => FieldUse::Memory(text(field)?),
        "maxTurns" => FieldUse::Turns(invocation.get(field)?.as_u64()?),
        "background" => FieldUse::InBackground(is(field)?),
        // It may name none, and then it has none.
        "tools" => FieldUse::Tools(rules("availableTools").unwrap_or_default()),
        "allowed-tools" => FieldUse::Allowed(rules("allowedTools")?),
        "disallowed-tools" => FieldUse::Denied(rules("deniedTools")?),
        "disallowedTools" if !data.contains_key("disallowed-tools") => FieldUse::Denied(rules("deniedTools")?),
        "skills" => FieldUse::Skills(list("preloadSkills")?),
        "arguments" => FieldUse::Arguments(list(field)?),
        "agent" => FieldUse::Agent(text(field)?),
        "context" => is("fork")?.then_some(FieldUse::Apart)?,
        "paths" => FieldUse::Files(list(field)?),
        "dependencies" => FieldUse::Connectors(listed(strings(entry.get("mcpDependencies")))?),
        "user-invocable" => FieldUse::ByUser(data.get(field)?.is_boolean().then(|| is("userInvocable"))??),
        "disable-model-invocation" | "allow_implicit_invocation" => {
            FieldUse::ByModel(data.get(field)?.is_boolean().then(|| is("implicitInvocation"))??)
        }
        _ => return None,
    })
}

/// A rule as it is written: `Bash(git status)`.
fn rule(rule: &Value) -> Option<String> {
    let of = |name: &str| rule.get(name).and_then(Value::as_str);
    let tool = of("tool")?;
    Some(of("pattern").map_or_else(|| tool.to_owned(), |pattern| format!("{tool}({pattern})")))
}

/// `items` as far as they are shown; `None` for no item.
fn listed(items: Vec<Value>) -> Option<Vec<String>> {
    let more = items.len().saturating_sub(MAX_LISTED);
    let mut shown: Vec<String> = items.iter().take(MAX_LISTED).filter_map(Value::as_str).map(cut).collect();
    shown.extend((more > 0).then(|| format!("+{more}")));
    (!shown.is_empty()).then_some(shown)
}

/// `text` on one line, as far as it is shown.
fn cut(text: &str) -> String {
    let mut chars = text.trim().chars().map(|c| if c.is_control() { ' ' } else { c });
    let mut shown: String = chars.by_ref().take(MAX_CHARS).collect();
    if chars.next().is_some() {
        shown.push('…');
    }
    shown
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;

    fn read(path: &str, file: LocalFile) -> Vec<(String, Result<FieldUse, UnmappedFieldKind>)> {
        let (_, fields) = convert_with_fields(path, file).unwrap();
        fields.into_iter().map(|own| (own.field, own.becomes)).collect()
    }

    fn texts(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    /// What is said of a field is what the package has of it: a value nobody knows is left behind, and so is what this
    /// application has no place for.
    #[test]
    fn each_field_is_what_the_package_has_of_it_or_is_left_behind() {
        use UnmappedFieldKind::{UnknownField, UnsupportedCapability, UnsupportedSetting};
        let agent = "---\nname: reviewer\ndescription: Reads what changed\ntools: Read, Bash(git diff *)\n\
            disallowedTools: Write\nmodel: sonnet\neffort: turbo\nmaxTurns: 4\nmemory: project\nskills: [style]\n\
            background: true\ncolor: red\npet: cat\nhooks:\n  Stop: run\n---\n\nRead it.\n";
        let fields = read("/home/me/agents/code review.md", LocalFile::Agent(agent.into()));
        let expected = [
            ("name", Ok(FieldUse::Name(String::from("code review")))),
            ("description", Ok(FieldUse::Description)),
            ("background", Ok(FieldUse::InBackground(true))),
            ("disallowedTools", Ok(FieldUse::Denied(texts(&["Write"])))),
            ("maxTurns", Ok(FieldUse::Turns(4))),
            ("memory", Ok(FieldUse::Memory(String::from("project")))),
            ("model", Ok(FieldUse::Model(Some(String::from("sonnet"))))),
            ("skills", Ok(FieldUse::Skills(texts(&["style"])))),
            ("tools", Ok(FieldUse::Tools(texts(&["Read", "Bash(git diff *)"])))),
            ("color", Err(UnsupportedSetting)),
            ("effort", Err(UnsupportedSetting)),
            ("hooks", Err(UnsupportedCapability)),
            ("pet", Err(UnknownField)),
        ];
        let mut sorted = fields.clone();
        // Among those of one kind the order is that of the file or of the alphabet: nothing depends on it.
        sorted[2..9].sort_by(|one, other| one.0.cmp(&other.0));
        sorted[9..].sort_by(|one, other| one.0.cmp(&other.0));
        assert_eq!(sorted, expected.map(|(field, becomes)| (field.to_owned(), becomes)));

        let skill = "---\nname: notes\ndescription: Takes notes\nallowed-tools: Bash(date), Write\ntitle: Notes\n\
            model: inherit\nuser-invocable: false\ndisable-model-invocation: true\ndependencies:\n  mcp: [calendar]\n\
            argument-hint: a day\n---\n\nTake them.\n";
        let files = BTreeMap::from([(String::from("SKILL.md"), skill.as_bytes().to_vec())]);
        let fields = read("/home/me/notes/SKILL.md", LocalFile::Skill { files, programs: BTreeSet::new() });
        let of = |name: &str| fields.iter().find(|(field, _)| field == name).unwrap().1.clone();
        assert_eq!(fields[0], (String::from("name"), Ok(FieldUse::Name(String::from("notes")))));
        assert_eq!(of("allowed-tools"), Ok(FieldUse::Allowed(texts(&["Bash(date)", "Write"]))));
        assert_eq!(of("model"), Ok(FieldUse::Model(None)));
        assert_eq!(
            (of("user-invocable"), of("disable-model-invocation")),
            (Ok(FieldUse::ByUser(false)), Ok(FieldUse::ByModel(false)))
        );
        assert_eq!(of("dependencies"), Ok(FieldUse::Connectors(texts(&["calendar"]))));
        // A skill goes by its name, and nobody shows the hint.
        assert_eq!((of("title"), of("argument-hint")), (Err(UnsupportedSetting), Err(UnsupportedSetting)));

        let servers = LocalFile::Servers(serde_json::json!({ "mcpServers": { "notes": { "command": "./notes" } } }));
        assert_eq!(read("/home/me/.mcp.json", servers), []);
    }

    #[test]
    fn a_long_list_and_a_long_text_are_cut() {
        let tools: Vec<String> = (0..25).map(|at| format!("Tool{at}")).collect();
        let long = "x".repeat(500);
        let agent = format!("---\ntools: {}\nagent: {long}\n---\n\nRead it.\n", tools.join(", "));
        let fields = read("/home/me/a.md", LocalFile::Agent(agent.into_bytes()));
        let Some((_, Ok(FieldUse::Tools(shown)))) = fields.iter().find(|(field, _)| field == "tools") else {
            panic!("{fields:?}")
        };
        assert_eq!((shown.len(), shown.last().map(String::as_str)), (MAX_LISTED + 1, Some("+5")));
        let Some((_, Ok(FieldUse::Agent(agent)))) = fields.iter().find(|(field, _)| field == "agent") else {
            panic!("{fields:?}")
        };
        assert_eq!(agent.chars().count(), MAX_CHARS + 1);
    }
}
