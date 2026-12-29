//! Extensions from outside the catalogue: from a Git address, a folder on this computer or the list of a marketplace
//! (`packages/ui-mac/src/main/plugin-sources.ts`). What is found becomes a package like any other
//! ([`crate::conversion::plugin`]): it waits for the same consent, stands in the same ledger and is taken away the same.
//!
//! * [`address`]: what a typed address names.
//! * [`desk`]: adding from a source, as the page has it from the press on.
//!
//! Everything that comes from outside is only read here, within limits of size and time, and nothing of it runs. What
//! the network and the computer are needed for goes through [`SourcePorts`].

pub mod address;
mod archive;
pub mod desk;
mod market;

use std::time::Duration;

use codepuppy_contracts::ports::MonotonicInstant;
use serde_json::{Value, json};

use self::address::{Address, GitHubPlace, encoded, is_commit};
use self::archive::{ArchiveFault, Unpacked};
pub use self::archive::{LARGEST_DOWNLOAD, LARGEST_FOLDER};
use self::market::{Entry, LISTS, NPM, Place};
use crate::admission::canonical_json;
use crate::conversion::local::{ConvertedLocal, package_id};
use crate::conversion::plugin::{self, EntryFields, MANIFESTS, Node, PluginOrigin, Tree};
use crate::decoder::Ecosystem;
use crate::encoding::decode_base64;
use crate::programs::needed_by;
use crate::provenance::SourceKind;

/// How long one source may take to come, and our own host before the source itself is asked.
const DOWNLOAD_TIME: Duration = Duration::from_secs(600);
const RELAY_TIME: Duration = Duration::from_secs(10);
/// The repositories our own host has whole.
const RELAYED: [&str; 2] = ["anthropics/claude-plugins-official", "openai/plugins"];

/// Why an address did not answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FetchFault {
    Network,
    Http(u16),
    TooLarge,
}

/// What this needs of the network and the computer. Every call waits.
pub trait SourcePorts {
    /// What `url` answers within `time`, of at most [`LARGEST_DOWNLOAD`] bytes.
    fn fetch(&self, url: &str, time: Duration) -> Result<Vec<u8>, FetchFault>;
    /// The host of ours that has the public sources too.
    fn relay(&self) -> &str;
    fn now(&self) -> MonotonicInstant;
    /// The repository at `url` as it is now, with the commit that is; or what git says.
    fn clone_repository(&self, url: &str) -> Result<(Tree, String), String>;
    /// Where the folder `path` really is, and what is in it; or why it cannot be read.
    fn read_folder(&self, path: &str) -> Result<(String, Tree), String>;
    /// The folder the `command` of a marketplace prints within `time`, with what is in it as one `tar`, all of that below
    /// one name; or what kept it from that. The folder is read by whom the command runs as, so nothing comes this way that
    /// is kept from the command.
    fn locate(&self, command: &str, time: Duration) -> Result<(String, Vec<u8>), String>;
    /// Whether this computer has the program `name`. It is not run to find out.
    fn has_program(&self, name: &str) -> bool;
    fn sha512(&self, content: &[u8]) -> Vec<u8>;
    /// JSON with comments.
    fn read_jsonc(&self, content: &[u8]) -> Option<Value>;
}

/// Why nothing came of a source.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SourceRefusal {
    #[error("this is no address of a repository")]
    Address,
    #[error("the source does not answer")]
    Fetch(FetchFault),
    #[error("what the source sent cannot be read")]
    Unreadable,
    #[error("the source is not what was chosen any more")]
    Changed,
    #[error("there is nothing in it that this app can use")]
    Nothing,
    /// The program or the disk that was asked.
    #[error("{0}")]
    Said(String),
}

impl SourceRefusal {
    /// What the source itself, a program or the disk said of it, on one line and without what an address signs in with.
    /// `None` where the refusal says it all.
    pub fn detail(&self) -> Option<String> {
        const LONGEST: usize = 200;
        let said = match self {
            Self::Fetch(FetchFault::Http(status)) => format!("HTTP {status}"),
            Self::Said(said) => said.split_whitespace().map(without_sign_in).collect::<Vec<_>>().join(" "),
            _ => return None,
        };
        Some(said.chars().take(LONGEST).collect())
    }
}

fn without_sign_in(word: &str) -> String {
    let Some((scheme, rest)) = word.split_once("://") else { return word.to_owned() };
    let end = rest.find('/').unwrap_or(rest.len());
    let (host, path) = rest.split_at(end);
    format!("{scheme}://{}{path}", host.rsplit_once('@').map_or(host, |(_, host)| host))
}

impl From<ArchiveFault> for SourceRefusal {
    fn from(fault: ArchiveFault) -> Self {
        match fault {
            ArchiveFault::Unreadable => Self::Unreadable,
            ArchiveFault::TooLarge => Self::Fetch(FetchFault::TooLarge),
        }
    }
}

/// Where our own host has what is at `url`, if it has it.
fn relayed(url: &str) -> Option<String> {
    let (host, path) = url.strip_prefix("https://")?.split_once('/')?;
    let has = |archive: &str| {
        RELAYED.iter().any(|one| archive.strip_prefix(one).is_some_and(|rest| rest.starts_with("/tar.gz/")))
    };
    match host {
        "registry.npmjs.org" => Some(format!("npmjs/{path}")),
        "codeload.github.com" if has(path) => Some(format!("codeload/{path}")),
        _ => None,
    }
}

/// What `url` has, as `read` reads it: from our own host if that has it and is quick, otherwise from where it is at home,
/// in what is left of `time`.
fn fetch<T>(
    ports: &dyn SourcePorts,
    url: &str,
    time: Duration,
    read: impl Fn(&[u8]) -> Option<T>,
) -> Result<T, SourceRefusal> {
    let began = ports.now();
    if let Some(path) = relayed(url) {
        let here = format!("https://{}/{path}", ports.relay());
        if let Some(found) = ports.fetch(&here, time.min(RELAY_TIME)).ok().and_then(|content| read(&content)) {
            return Ok(found);
        }
    }
    let left = time.saturating_sub(Duration::from_nanos(ports.now().saturating_elapsed_since(began)));
    if left.is_zero() {
        return Err(SourceRefusal::Fetch(FetchFault::Network));
    }
    read(&ports.fetch(url, left).map_err(SourceRefusal::Fetch)?).ok_or(SourceRefusal::Unreadable)
}

/// A folder that was captured, and where it is from (the `source` of a definition).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Captured {
    tree: Tree,
    source: Value,
}

impl Captured {
    fn from_github(place: &GitHubPlace, ports: &dyn SourcePorts) -> Result<Self, SourceRefusal> {
        let packed = fetch(ports, &place.archive(), DOWNLOAD_TIME, |content| Some(content.to_vec()))?;
        let Unpacked { commit, tree } = archive::unpack(&packed, LARGEST_FOLDER)?;
        let commit = commit.filter(|commit| is_commit(commit)).ok_or(SourceRefusal::Unreadable)?;
        if place.is_pinned() && commit != place.reference {
            return Err(SourceRefusal::Changed);
        }
        let mut source = on_github(place);
        source["commit"] = commit.into();
        Ok(Self { tree: below(tree, &place.folder), source })
    }

    fn from_npm(package: &str, version: Option<&str>, ports: &dyn SourcePorts) -> Result<Self, SourceRefusal> {
        let url = format!("{NPM}/{}/{}", encoded(package), encoded(version.unwrap_or("latest")));
        let said: Value = fetch(ports, &url, DOWNLOAD_TIME, |content| serde_json::from_slice(content).ok())?;
        let text = |pointer: &str| said.pointer(pointer).and_then(Value::as_str);
        let version = text("/version").filter(|_| text("/name") == Some(package)).ok_or(SourceRefusal::Changed)?;
        let archive = text("/dist/tarball").filter(|url| url.starts_with(&format!("{NPM}/")));
        let (Some(archive), Some(integrity)) = (archive, text("/dist/integrity")) else {
            return Err(SourceRefusal::Unreadable);
        };
        let expected = integrity.split_whitespace().find_map(|one| decode_base64(one.strip_prefix("sha512-")?));
        let is_it = |content: &[u8]| Some(ports.sha512(content)) == expected;
        let packed = fetch(ports, archive, DOWNLOAD_TIME, |content| is_it(content).then(|| content.to_vec()))?;
        let Unpacked { tree, .. } = archive::unpack(&packed, LARGEST_FOLDER)?;
        let source = json!({ "kind": "npm", "locator": package, "version": version, "integrity": integrity });
        Ok(Self { tree, source })
    }

    /// The package `id` that is made of it. `fields` is what its marketplace says of it.
    fn converted(
        self,
        id: String,
        fields: Option<&EntryFields>,
        ports: &dyn SourcePorts,
    ) -> Result<ConvertedLocal, SourceRefusal> {
        let Self { tree, source } = self;
        let of = |field: &str| source.get(field).and_then(Value::as_str);
        let authored = of("repository").or(of("locator")).unwrap_or_default().to_owned();
        let origin = PluginOrigin { id, authored, source: source.clone() };
        let read_jsonc = |content: &[u8]| ports.read_jsonc(content);
        let made = plugin::convert(&tree, origin, fields, &read_jsonc).map_err(|_| SourceRefusal::Unreadable)?;
        let has_parts = made.plugin.definition["entries"].as_array().is_some_and(|entries| !entries.is_empty());
        if has_parts { Ok(made) } else { Err(SourceRefusal::Nothing) }
    }
}

/// What of `tree` is below `folder`, each by its path in that.
fn below(tree: Tree, folder: &str) -> Tree {
    if folder.is_empty() {
        return tree;
    }
    let inside = |path: String| path.strip_prefix(folder)?.strip_prefix('/').map(str::to_owned);
    tree.into_iter().filter_map(|(path, node)| Some((inside(path)?, node))).collect()
}

/// The `source` of a plugin at `place`, as far as it is known before anything is fetched.
fn on_github(place: &GitHubPlace) -> Value {
    let page = place.page();
    // The branch or tag that was asked for stands beside the commit it was.
    let is_named = !place.is_pinned() && place.reference != "HEAD";
    let locator = if is_named { format!("{page}#{}", encoded(&place.reference)) } else { page.clone() };
    json!({ "kind": "git", "locator": locator, "repository": page, "pluginPath": place.folder })
}

/// The id of the package a plugin from `source` becomes. It is the same for each state of the same place, so that a newer
/// one takes the place of the one that is installed; `is_of_entry` when the entry of a marketplace says what is in it.
fn known_as(source: &Value, is_of_entry: bool) -> String {
    let of = |field: &str| source.get(field).and_then(Value::as_str);
    let entry = of("entryName").filter(|_| is_of_entry);
    match of("kind") {
        Some("git" | "marketplace") => {
            let repository = of("repository").or(of("locator")).unwrap_or_default().to_ascii_lowercase();
            package_id("git", &canonical_json(&json!([repository, of("pluginPath"), entry])))
        }
        Some("npm") => package_id("npm", of("locator").unwrap_or_default()),
        _ => package_id("folder", &canonical_json(&json!([of("locator"), of("entryName")]))),
    }
}

/// What a place turned out to have.
#[derive(Clone, Debug)]
pub enum Found {
    Plugin(Box<Plugin>),
    Market(Box<Market>),
}

/// An extension that came of a source.
#[derive(Clone, Debug)]
pub struct Plugin {
    pub made: ConvertedLocal,
    /// The programs it is started by that this computer does not have. It is installed all the same.
    pub missing: Vec<String>,
}

/// The list of plugins a repository or a folder has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Market {
    captured: Captured,
    ecosystem: Ecosystem,
    entries: Vec<(Entry, Place)>,
    /// The plugin it is itself, which its list does not name.
    itself: Option<ConvertedLocal>,
}

/// One of them, as the user chooses it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    /// The package it becomes.
    pub id: String,
    pub name: String,
    pub description: String,
    pub kind: SourceKind,
}

impl Found {
    fn plugin(made: ConvertedLocal, ports: &dyn SourcePorts) -> Self {
        let missing = needed_by(&made.plugin.definition).into_iter().filter(|program| !ports.has_program(program));
        Self::Plugin(Box::new(Plugin { missing: missing.collect(), made }))
    }

    /// What is at the address somebody `typed`.
    pub fn at_address(typed: &str, ports: &dyn SourcePorts) -> Result<Self, SourceRefusal> {
        let captured = match Address::read(typed).ok_or(SourceRefusal::Address)? {
            Address::GitHub(place) => Captured::from_github(&place, ports)?,
            Address::Clone(url) => {
                let (tree, commit) = ports.clone_repository(&url).map_err(SourceRefusal::Said)?;
                let source =
                    json!({ "kind": "git", "locator": url, "repository": url, "commit": commit, "pluginPath": "" });
                Captured { tree, source }
            }
        };
        Self::of(captured, ports)
    }

    /// What is in the folder `path` of this computer.
    pub fn in_folder(path: &str, ports: &dyn SourcePorts) -> Result<Self, SourceRefusal> {
        let (path, tree) = ports.read_folder(path).map_err(SourceRefusal::Said)?;
        Self::of(Captured { tree, source: json!({ "kind": "folder", "locator": path }) }, ports)
    }

    fn of(captured: Captured, ports: &dyn SourcePorts) -> Result<Self, SourceRefusal> {
        let file = |path: &str| match captured.tree.get(path) {
            Some(Node::File { content, .. }) => Some(content),
            _ => None,
        };
        let id = known_as(&captured.source, false);
        let list = LISTS.into_iter().find_map(|(ecosystem, path)| Some((ecosystem, file(path)?)));
        let Some((ecosystem, list)) = list else {
            return captured.converted(id, None, ports).map(|made| Self::plugin(made, ports));
        };
        let entries = market::read(list, ecosystem).ok_or(SourceRefusal::Unreadable)?.into_iter();
        let entries: Vec<_> = entries.filter_map(|mut entry| entry.place.take().map(|place| (entry, place))).collect();
        let is_listed = entries.iter().any(|(_, place)| *place == Place::Folder(String::new()));
        let is_plugin = !is_listed && MANIFESTS.iter().any(|manifest| file(manifest).is_some());
        let itself = if is_plugin { captured.clone().converted(id, None, ports).ok() } else { None };
        if entries.is_empty() && itself.is_none() {
            return Err(SourceRefusal::Nothing);
        }
        Ok(Self::Market(Box::new(Market { captured, ecosystem, entries, itself })))
    }
}

impl Market {
    /// What it has, in its own order; the plugin it is itself last.
    pub fn offers(&self) -> Vec<Offer> {
        let itself = self.itself.iter().map(|made| {
            let text = |field: &str| made.plugin.definition[field].as_str().unwrap_or_default().to_owned();
            let kind = SourceKind::of(&self.captured.source);
            Offer { id: text("id"), name: text("name"), description: String::new(), kind }
        });
        let listed = self.entries.iter().map(|(entry, place)| Offer {
            id: self.id_of(entry, place),
            name: entry.name.clone(),
            description: entry.description.clone(),
            kind: SourceKind::of(&self.source_of(entry, place)),
        });
        listed.chain(itself).collect()
    }

    /// The one at `at` of [`Self::offers`].
    pub fn take(&self, at: usize, ports: &dyn SourcePorts) -> Result<Found, SourceRefusal> {
        let made = match self.entries.get(at) {
            Some((entry, place)) => {
                let fetched = self.fetched(entry, place, ports)?;
                fetched.converted(self.id_of(entry, place), entry.fields.as_ref(), ports)?
            }
            None => self.itself.clone().ok_or(SourceRefusal::Changed)?,
        };
        Ok(Found::plugin(made, ports))
    }

    /// The `source` of what `entry` has at `place`, as far as it is known before that is fetched.
    fn source_of(&self, entry: &Entry, place: &Place) -> Value {
        let own = &self.captured.source;
        let mut source = match place {
            Place::Folder(_) | Place::Command { .. } => own.clone(),
            Place::Git(place) => on_github(place),
            Place::Npm { package, .. } => {
                let page = format!("{NPM}/{package}");
                json!({ "locator": page, "repository": page })
            }
        };
        if let Place::Folder(folder) = place {
            source["pluginPath"] = folder.as_str().into();
        }
        let is_here = own["kind"] == "folder" && matches!(place, Place::Folder(_) | Place::Command { .. });
        source["kind"] = if is_here { "folder" } else { "marketplace" }.into();
        source["ecosystem"] = json!(self.ecosystem);
        source["entryName"] = entry.name.as_str().into();
        source
    }

    /// Where a command finds its plugin only shows when it runs, so that one goes by its entry.
    fn id_of(&self, entry: &Entry, place: &Place) -> String {
        let is_of_entry = entry.fields.is_some() || matches!(place, Place::Command { .. });
        known_as(&self.source_of(entry, place), is_of_entry)
    }

    /// The plugin `entry` has at `place`.
    fn fetched(&self, entry: &Entry, place: &Place, ports: &dyn SourcePorts) -> Result<Captured, SourceRefusal> {
        let mut source = self.source_of(entry, place);
        let tree = match place {
            Place::Folder(folder) => below(self.captured.tree.clone(), folder),
            Place::Git(place) => {
                let found = Captured::from_github(place, ports)?;
                source["commit"] = found.source["commit"].clone();
                found.tree
            }
            Place::Npm { package, version } => {
                let found = Captured::from_npm(package, version.as_deref(), ports)?;
                for (field, said) in [("commit", "version"), ("version", "version"), ("integrity", "integrity")] {
                    source[field] = found.source[said].clone();
                }
                found.tree
            }
            Place::Command { command, seconds } => {
                let found = ports.locate(command, Duration::from_secs(*seconds)).map_err(SourceRefusal::Said)?;
                source["locator"] = found.0.into();
                archive::read_tar(&found.1).ok_or(SourceRefusal::Unreadable)?.tree
            }
        };
        if tree.is_empty() { Err(SourceRefusal::Changed) } else { Ok(Captured { tree, source }) }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
