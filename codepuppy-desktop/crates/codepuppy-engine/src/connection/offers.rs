//! What a folder has for a message to name: its commands, its skills and agents, what its connectors let a
//! model read, and its files.

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_extensions::builtin::AGENTS as BUILTIN_AGENTS;
use codepuppy_permissions::rules::wildcard_match;
use codepuppy_session::CallKind;
use codepuppy_session::composer::{AgentRole, ENGINE_AGENT, FILES_LISTED, FolderAgent, FolderOffers, FolderResource};
use serde_json::Value;

use super::EngineConnectionHandle;
use super::history::{EngineReadError, at, await_plugins, read, read_list};
use crate::client::EngineRequest;
use crate::session_shapes::text;

/// The items of `list` with the name each has under `field`, and its description.
fn described(list: Vec<Value>, field: &'static str) -> impl Iterator<Item = (String, Option<String>)> {
    list.into_iter()
        .filter_map(move |item| Some((text(&item, field)?.to_owned(), text(&item, "description").map(str::to_owned))))
}

fn agent(item: &Value) -> Option<FolderAgent> {
    if item.get("hidden").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let role = match text(item, "mode")? {
        "subagent" => AgentRole::Subagent,
        "primary" => AgentRole::Primary,
        _ => AgentRole::Both,
    };
    let id = text(item, "id")?;
    let is_builtin = item.get("native").and_then(Value::as_bool).unwrap_or_else(|| BUILTIN_AGENTS.contains(&id));
    let description = text(item, "description").map(str::to_owned);
    Some(FolderAgent { name: id.to_owned(), description, role, is_builtin })
}

/// Whether the user keeps the skill `name` from the agent that works in the folder: of its rules that fit, the
/// last one holds.
fn is_denied(agents: &[Value], name: &str) -> bool {
    let works = agents.iter().find(|agent| text(agent, "id") == Some(ENGINE_AGENT));
    let rules = works.and_then(|agent| agent.get("permissions")).and_then(Value::as_array);
    let fits = |rule: &&Value| {
        let of = |field| text(rule, field).unwrap_or_default();
        wildcard_match("skill", of("action")) && wildcard_match(name, of("resource"))
    };
    let last = rules.and_then(|rules| rules.iter().rfind(fits));
    last.is_some_and(|rule| text(rule, "effect") == Some("deny"))
}

/// What a connector lets a model read; the address of a template has gaps.
fn resources(catalog: &Value) -> Vec<FolderResource> {
    let listed = |list: &str, address: &'static str| {
        let items = catalog.get("data").and_then(|data| data.get(list)).and_then(Value::as_array);
        items.into_iter().flatten().filter_map(move |item| {
            let part = |field| text(item, field).map(str::to_owned);
            Some(FolderResource { server: part("server")?, name: part("name")?, uri: part(address)? })
        })
    };
    listed("resources", "uri").chain(listed("templates", "uriTemplate")).collect()
}

impl EngineConnectionHandle {
    fn listed_in(&self, folder: &str, path: &[&str]) -> Result<Vec<Value>, EngineReadError> {
        read_list(self, &at(EngineRequest::get(path), Some(folder)))
    }

    /// The connectors of `folder` that are signed in and run. One that does not say so lists none.
    pub(crate) fn connectors_in(&self, folder: &str) -> Vec<String> {
        let is_connected =
            |server: &Value| server.get("status").and_then(|status| text(status, "status")) == Some("connected");
        let servers = self.listed_in(folder, &["api", "mcp"]).unwrap_or_default();
        let servers = servers.iter().filter(|server| is_connected(server));
        servers.filter_map(|server| Some(text(server, "name")?.to_owned())).collect()
    }

    /// What `directory` has for a message to name. Its connectors and its changed files only add to that:
    /// a folder that does not say which there are lists none.
    pub fn folder_offers(&self, directory: &CanonicalDirectory) -> Result<FolderOffers, EngineReadError> {
        let folder = self.directories().to_engine(directory).map_err(|_| EngineReadError::Refused)?;
        await_plugins(self, Some(&folder))?;
        let list = |path: &[&str]| self.listed_in(&folder, path);
        let servers = self.connectors_in(&folder);
        let commands = described(list(&["api", "command"])?, "name");
        let skills = described(list(&["api", "skill"])?, "id");
        let catalog = at(EngineRequest::get(&["api", "mcp", "resource"]), Some(&folder));
        let root = format!("{}/", folder.trim_end_matches('/'));
        let changed = list(&["api", "vcs", "status"]).unwrap_or_default();
        let changed = changed.iter().filter_map(|changed| text(changed, "file"));
        let agents = list(&["api", "agent"])?;
        let mut commands = FolderOffers::commands_of(commands, skills, &servers);
        commands.retain(|command| !is_denied(&agents, &command.name));
        Ok(FolderOffers {
            commands,
            agents: agents.iter().filter_map(agent).collect(),
            resources: read(self, &catalog).map(|catalog| resources(&catalog)).unwrap_or_default(),
            changed_files: changed.map(|file| file.strip_prefix(&root).unwrap_or(file).to_owned()).collect(),
        })
    }

    /// The files and folders of `directory` that fit `query`, the best first, by their paths in it.
    pub fn found_files(&self, directory: &CanonicalDirectory, query: &str) -> Result<Vec<String>, EngineReadError> {
        let folder = self.directories().to_engine(directory).map_err(|_| EngineReadError::Refused)?;
        let find = EngineRequest::get(&["api", "fs", "find"]).query("query", query);
        let found = read_list(self, &at(find.query("limit", &FILES_LISTED.to_string()), Some(&folder)))?;
        let paths = found.iter().filter_map(|entry| text(entry, "path"));
        Ok(paths.filter(|path| !matches!(*path, "" | "/")).map(str::to_owned).collect())
    }

    /// What the chat of a subagent is called that the command `name` of `folder` starts: as the command is
    /// described, or else by its name.
    pub(crate) fn command_title(&self, folder: &str, name: &str) -> Result<Option<String>, EngineReadError> {
        let commands = self.listed_in(folder, &["api", "command"])?;
        let command = commands.iter().find(|command| text(command, "name") == Some(name));
        Ok(command.map(|command| text(command, "description").unwrap_or(name).to_owned()))
    }

    /// What a message in `folder` calls by `name`: what the user `picked`, or else a skill before a command. That
    /// there is none is an answer only once the folder has its plugins, which bring some of them.
    pub(crate) fn called_in(
        &self,
        folder: &str,
        name: &str,
        picked: Option<CallKind>,
    ) -> Result<Option<CallKind>, EngineReadError> {
        let has = |kind: CallKind| -> Result<bool, EngineReadError> {
            let (path, field) = match kind {
                CallKind::Skill => (["api", "skill"], "id"),
                CallKind::Command => (["api", "command"], "name"),
            };
            Ok(self.listed_in(folder, &path)?.iter().any(|item| text(item, field) == Some(name)))
        };
        let look = || -> Result<Option<CallKind>, EngineReadError> {
            for kind in picked.into_iter().chain([CallKind::Skill, CallKind::Command]) {
                if has(kind)? {
                    return Ok(Some(kind));
                }
            }
            Ok(None)
        };
        let found = look()?;
        if found.is_some() && (picked.is_none() || found == picked) {
            return Ok(found);
        }
        await_plugins(self, Some(folder))?;
        look()
    }
}
