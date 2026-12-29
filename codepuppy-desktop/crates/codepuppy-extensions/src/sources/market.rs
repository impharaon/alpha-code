//! What a marketplace lists (`readMarketplace` of `packages/codepuppy-kernel/src/plugin-conversion.ts`).

use serde_json::{Map, Value};

use crate::conversion::plugin::EntryFields;
use crate::decoder::Ecosystem;
use crate::package_validator::check_kernel_path;

use super::address::{GitHubPlace, is_reference};

/// The only registry a marketplace names packages of.
pub(super) const NPM: &str = "https://registry.npmjs.org";
/// What an entry can say of a plugin that changes what is installed of it.
const FIELDS: [&str; 10] = [
    "version",
    "commands",
    "agents",
    "skills",
    "hooks",
    "outputStyles",
    "mcpServers",
    "lspServers",
    "userConfig",
    "experimental",
];

/// Where a repository has its list, by whose form that has.
pub(super) const LISTS: [(Ecosystem, &str); 2] =
    [(Ecosystem::Claude, ".claude-plugin/marketplace.json"), (Ecosystem::Codex, ".agents/plugins/marketplace.json")];
/// The repository of the official marketplace of each.
pub(super) const OFFICIAL: [(Ecosystem, &str); 2] =
    [(Ecosystem::Claude, "anthropics/claude-plugins-official"), (Ecosystem::Codex, "openai/plugins")];

/// Where the plugin of an entry is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// In the same repository or folder; empty for the whole of it.
    Folder(String),
    Git(GitHubPlace),
    Npm {
        package: String,
        version: Option<String>,
    },
    /// What a command of the entry prints on this computer.
    Command {
        command: String,
        seconds: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Entry {
    pub name: String,
    pub description: String,
    /// Who made it, as the marketplace says.
    pub author: Option<String>,
    pub fields: Option<EntryFields>,
    /// `None` for a source this app gets nothing from.
    pub place: Option<Place>,
}

/// The entries of the list `content`; `None` when it is none.
pub(super) fn read(content: &[u8], ecosystem: Ecosystem) -> Option<Vec<Entry>> {
    let content = content.strip_prefix("\u{feff}".as_bytes()).unwrap_or(content);
    let document: Value = serde_json::from_slice(content).ok()?;
    let entries = document.get("plugins")?.as_array()?.iter().filter_map(|entry| {
        let text = |field: &str| entry.get(field).and_then(Value::as_str);
        let name = text("name").filter(|name| !name.is_empty())?;
        let is_strict = entry.get("strict") != Some(&Value::Bool(false));
        let own = entry.as_object()?.iter().filter(|(field, _)| FIELDS.contains(&field.as_str()));
        let own: Map<String, Value> = own.map(|(field, value)| (field.clone(), value.clone())).collect();
        let fields = (ecosystem == Ecosystem::Claude && (!own.is_empty() || !is_strict))
            .then_some(EntryFields { is_strict, fields: own });
        let source = entry.get("source")?;
        let is_local = ecosystem == Ecosystem::Codex && source.get("source").is_some_and(|kind| kind == "local");
        let place = place(if is_local { source.get("path")? } else { source });
        let author = entry.pointer("/author/name").or(entry.get("author")).and_then(Value::as_str);
        Some(Entry {
            name: name.to_owned(),
            description: text("description").unwrap_or_default().to_owned(),
            author: author.filter(|author| !author.trim().is_empty()).map(str::to_owned),
            fields,
            place,
        })
    });
    Some(entries.collect())
}

fn place(source: &Value) -> Option<Place> {
    let inside = |path: &str| {
        let path = path.strip_prefix("./").unwrap_or(path);
        let path = path.strip_suffix('/').unwrap_or(path);
        (path.is_empty() || path == "." || check_kernel_path(path).is_ok())
            .then(|| path.strip_prefix('.').filter(|rest| rest.is_empty()).unwrap_or(path).to_owned())
    };
    if let Some(path) = source.as_str() {
        return inside(path).filter(|folder| !folder.is_empty() || matches!(path, "." | "./")).map(Place::Folder);
    }
    let text = |field: &str| source.get(field).and_then(Value::as_str);
    match text("source")? {
        "command" => {
            let is_known = source.get("mode").is_none_or(|mode| mode == "copy" || mode == "link");
            let command = text("command").filter(|command| is_known && !command.trim().is_empty())?.to_owned();
            let seconds = source.get("timeout").and_then(Value::as_u64).filter(|seconds| *seconds > 0).unwrap_or(60);
            Some(Place::Command { command, seconds })
        }
        "npm" => {
            let registry =
                source.get("registry").map(|registry| registry.as_str().map(|text| text.trim_end_matches('/')));
            let (package, version) = package(text("package")?)?;
            registry.is_none_or(|registry| registry == Some(NPM)).then(|| Place::Npm {
                package: package.to_owned(),
                version: version.or(text("version")).map(str::to_owned),
            })
        }
        kind @ ("github" | "url" | "git-subdir") => {
            let address = if kind == "github" { text("repo")?.to_owned() } else { on_github(text("url")?) };
            let is_short = address.split('/').count() == 2;
            let place = GitHubPlace::read(&address).filter(|place| {
                (kind != "github" || is_short) && place.reference == "HEAD" && place.folder.is_empty()
            })?;
            let folder = text("path").filter(|_| kind != "github").map_or(Some(String::new()), inside)?;
            let reference = text("sha").or(text("ref")).map_or(place.reference, str::to_owned);
            is_reference(&reference).then_some(Place::Git(GitHubPlace { reference, folder, ..place }))
        }
        _ => None,
    }
}

/// The name of a package and the version that stands after it.
pub(super) fn package(named: &str) -> Option<(&str, Option<&str>)> {
    let split = named.rsplit_once('@').filter(|(package, _)| !package.is_empty());
    let (package, version) = split.map_or((named, None), |(package, version)| (package, Some(version)));
    let is_part = |part: &str| {
        part.starts_with(|c: char| c.is_ascii_alphanumeric())
            && part.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    };
    let is_named = match package.strip_prefix('@') {
        Some(scoped) => scoped.split_once('/').is_some_and(|(scope, name)| is_part(scope) && is_part(name)),
        None => is_part(package),
    };
    let is_version = version.is_none_or(|version| {
        !version.is_empty() && !version.contains(|c: char| c.is_whitespace() || matches!(c, '/' | ':'))
    });
    (is_named && is_version && !named.contains("..")).then_some((package, version))
}

/// An address git signs in to GitHub with, as the page of the same public repository.
fn on_github(address: &str) -> String {
    let rest = address.strip_prefix("ssh://").unwrap_or(address);
    let path = rest.strip_prefix("git@github.com").and_then(|rest| rest.strip_prefix([':', '/']));
    path.map_or_else(|| address.to_owned(), |path| format!("https://github.com/{}", path.trim_end_matches('/')))
}
