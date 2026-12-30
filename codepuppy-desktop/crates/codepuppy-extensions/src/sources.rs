//! Extensions from outside the catalogue: from a Git address, a folder on this computer or the list of a marketplace, and
//! what a search finds in the official marketplaces, npm and the MCP registry
//! (`packages/ui-mac/src/main/plugin-sources.ts`). What is found becomes a package like any other
//! ([`crate::conversion::plugin`]): it waits for the same consent, stands in the same ledger and is taken away the same.
//!
//! * [`address`]: what a typed address names.
//! * [`search`]: what the sources have for some words, and the extension a hit is of.
//! * [`newer`]: what they have that is newer than what is installed from them.
//! * [`desk`]: adding from a source, as the page has it from the press on.
//! * [`ahead`]: what a chat wants installed, read before the user is asked about it.
//!
//! Everything that comes from outside is only read here, within limits of size and time, and nothing of it runs. What
//! the network and the computer are needed for goes through [`SourcePorts`].

pub mod address;
pub mod ahead;
mod archive;
pub mod desk;
mod images;
mod market;
pub mod newer;
pub mod search;
pub mod searched;

use std::cell::Cell;
use std::sync::{Arc, Weak};
use std::time::Duration;

use codepuppy_contracts::ports::MonotonicInstant;
use codepuppy_contracts::primitives::Redacted;
use serde_json::{Value, json};

use self::address::{Address, GitHubPlace, encoded, is_commit};
use self::ahead::Ahead;
use self::archive::{ArchiveFault, Unpacked};
pub use self::archive::{LARGEST_DOWNLOAD, LARGEST_FOLDER};
use self::market::{Entry, LISTS, NPM, OFFICIAL, Place};
use self::search::Lists;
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
/// The MCP registry, below which each server has a page of its own.
const REGISTRY: &str = "https://registry.modelcontextprotocol.io/v0.1/servers";

/// Why an address did not answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FetchFault {
    #[error("the source cannot be reached")]
    Network,
    #[error("the source did not finish in time")]
    Slow,
    #[error("HTTP {0}")]
    Http(u16),
    #[error("the source sent more than this app takes")]
    TooLarge,
}

/// Whoever waits for something. Once they are gone nothing is gained by going on with it.
#[derive(Clone, Debug, Default)]
pub struct Waiter(Option<Weak<()>>);

impl Waiter {
    fn of(one: &Arc<()>) -> Self {
        Self(Some(Arc::downgrade(one)))
    }

    pub fn is_gone(&self) -> bool {
        self.0.as_ref().is_some_and(|one| one.strong_count() == 0)
    }

    /// Whether it is `one` who waits.
    fn is(&self, one: &Arc<()>) -> bool {
        self.0.as_ref().is_some_and(|waits| waits.ptr_eq(&Arc::downgrade(one)))
    }
}

/// What is asked of a server whose address came of a source.
#[derive(Clone, Copy, Debug)]
pub struct Question<'a> {
    pub url: &'a str,
    /// The kinds of answer that are taken.
    pub accepts: &'a str,
    /// What such a server hands out to anybody and wants to see again.
    pub pass: Option<&'a Redacted<String>>,
    pub time: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Answer {
    const fn is_success(&self) -> bool {
        matches!(self.status, 200..=299)
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(own, _)| own.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }
}

/// What was read of the sources before, for as long as the app runs.
#[derive(Clone, Debug, Default)]
pub struct Kept {
    /// What the official marketplaces have.
    lists: Lists,
    pub(crate) ahead: Ahead,
}

/// What this needs of the network and the computer. Every call waits.
pub trait SourcePorts {
    /// What `url` answers within `time`, of at most [`LARGEST_DOWNLOAD`] bytes. It is given up once `waiter` is gone.
    fn fetch(&self, url: &str, time: Duration, waiter: &Waiter) -> Result<Vec<u8>, FetchFault>;
    /// What a server answers, whatever that is. One that is not out in public is not asked.
    fn ask(&self, question: &Question<'_>) -> Result<Answer, FetchFault>;
    /// Lets `time` pass.
    fn pause(&self, time: Duration);
    /// The host of ours that has the public sources too.
    fn relay(&self) -> &str;
    fn now(&self) -> MonotonicInstant;
    /// What was read before. It is the same every time.
    fn kept(&self) -> &Kept;
    /// The repository at `url` as it is now, with the commit that is; or what git says.
    fn clone_repository(&self, url: &str) -> Result<(Tree, String), String>;
    /// Where the folder `path` really is, and what is in it; or why it cannot be read.
    fn read_folder(&self, path: &str) -> Result<(String, Tree), String>;
    /// What is in the folder the `command` of a marketplace prints within `time`, as one `tar`, all of it below one name;
    /// or what kept it from that. The folder is read by whom the command runs as, so nothing comes this way that is kept
    /// from the command.
    fn locate(&self, command: &str, time: Duration) -> Result<Vec<u8>, String>;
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
    #[error("{0}")]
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
    // Of GitHub it has the official marketplaces.
    let has =
        |what: &str| OFFICIAL.iter().any(|(_, one)| path.strip_prefix(one).is_some_and(|rest| rest.starts_with(what)));
    match host {
        "registry.npmjs.org" => Some(format!("npmjs/{path}")),
        "registry.modelcontextprotocol.io" if path.starts_with("v0.1/") => Some(format!("mcp-registry/{path}")),
        "codeload.github.com" if has("/tar.gz/") => Some(format!("codeload/{path}")),
        "raw.githubusercontent.com" if has("/main/") => Some(format!("raw/{path}")),
        _ => None,
    }
}

/// Reads what a source has, for as long as that may take.
struct Reader<'a> {
    ports: &'a dyn SourcePorts,
    waiter: Waiter,
    began: MonotonicInstant,
    time: Duration,
    /// Our own host did not have the last of it, or was slow: the rest comes from where it is at home.
    is_without_relay: Cell<bool>,
}

impl<'a> Reader<'a> {
    fn within(time: Duration, ports: &'a dyn SourcePorts) -> Self {
        Self { ports, waiter: Waiter::default(), began: ports.now(), time, is_without_relay: Cell::new(false) }
    }

    fn left(&self) -> Duration {
        self.time.saturating_sub(Duration::from_nanos(self.ports.now().saturating_elapsed_since(self.began)))
    }

    /// What `url` has, as `read` reads it: from our own host if that has it and is quick, otherwise from where it is at
    /// home, in what is left of the time.
    fn read<T>(&self, url: &str, read: impl Fn(&[u8]) -> Option<T>) -> Result<T, SourceRefusal> {
        if let Some(path) = relayed(url).filter(|_| !self.is_without_relay.get() && !self.left().is_zero()) {
            let here = format!("https://{}/{path}", self.ports.relay());
            let found = self.ports.fetch(&here, self.left().min(RELAY_TIME), &self.waiter).ok();
            if let Some(found) = found.and_then(|content| read(&content)) {
                return Ok(found);
            }
            self.is_without_relay.set(true);
        }
        let left = self.left();
        if left.is_zero() {
            return Err(SourceRefusal::Fetch(FetchFault::Slow));
        }
        read(&self.ports.fetch(url, left, &self.waiter).map_err(SourceRefusal::Fetch)?).ok_or(SourceRefusal::Unreadable)
    }

    fn read_json(&self, url: &str) -> Result<Value, SourceRefusal> {
        self.read(url, |content| serde_json::from_slice(content).ok())
    }
}

/// A folder that was captured, and where it is from (the `source` of a definition).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Captured {
    tree: Tree,
    source: Value,
}

impl Captured {
    fn from_github(place: &GitHubPlace, ports: &dyn SourcePorts) -> Result<Self, SourceRefusal> {
        let packed = Reader::within(DOWNLOAD_TIME, ports).read(&place.archive(), |content| Some(content.to_vec()))?;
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
        let said = Reader::within(DOWNLOAD_TIME, ports).read_json(&on_npm(package, version))?;
        let text = |pointer: &str| said.pointer(pointer).and_then(Value::as_str);
        let version = text("/version").filter(|_| text("/name") == Some(package)).ok_or(SourceRefusal::Changed)?;
        let archive = text("/dist/tarball").filter(|url| url.starts_with(&format!("{NPM}/")));
        let (Some(archive), Some(integrity)) = (archive, text("/dist/integrity")) else {
            return Err(SourceRefusal::Unreadable);
        };
        let expected = integrity.split_whitespace().find_map(|one| decode_base64(one.strip_prefix("sha512-")?));
        let is_it = |content: &[u8]| Some(ports.sha512(content)) == expected;
        let packed = |content: &[u8]| is_it(content).then(|| content.to_vec());
        let packed = Reader::within(DOWNLOAD_TIME, ports).read(archive, packed)?;
        let Unpacked { tree, .. } = archive::unpack(&packed, LARGEST_FOLDER)?;
        // What npm has for this app is made for OpenCode.
        let source = json!({
            "kind": "npm", "locator": package, "ecosystem": Ecosystem::Opencode, "entryName": package,
            "version": version, "integrity": integrity,
        });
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

/// Where npm says what `version` of `package` is, or its newest one.
fn on_npm(package: &str, version: Option<&str>) -> String {
    format!("{NPM}/{}/{}", encoded(package), encoded(version.unwrap_or("latest")))
}

/// What of `tree` is below `folder`, each by its path in that.
fn below(tree: impl IntoIterator<Item = (String, Node)>, folder: &str) -> Tree {
    let inside = |path: String| match folder {
        "" => Some(path),
        folder => path.strip_prefix(folder)?.strip_prefix('/').map(str::to_owned),
    };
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
        Some("mcp-registry") => package_id("registry", of("serverName").unwrap_or_default()),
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
    /// Nothing is in it when only the list of an official marketplace was fetched.
    captured: Captured,
    ecosystem: Ecosystem,
    entries: Vec<(Entry, Place)>,
    /// What it lists besides, of which this app gets nothing.
    others: Vec<Entry>,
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
        Self::at(&Address::read(typed).ok_or(SourceRefusal::Address)?, ports)
    }

    fn at(address: &Address, ports: &dyn SourcePorts) -> Result<Self, SourceRefusal> {
        let captured = match address {
            Address::GitHub(place) => Captured::from_github(place, ports)?,
            Address::Clone(url) => {
                let (tree, commit) = ports.clone_repository(url).map_err(SourceRefusal::Said)?;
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

    /// The plugin `name` that another tool keeps in `folder`, as the package `id`. The list of plugins that may lie beside
    /// it is that of its marketplace. That it is all of the folder tells it from what a file there says.
    pub fn kept_in(folder: &str, id: &str, name: &str, ports: &dyn SourcePorts) -> Result<Self, SourceRefusal> {
        let (folder, tree) = ports.read_folder(folder).map_err(SourceRefusal::Said)?;
        let source = json!({ "kind": "folder", "locator": folder, "pluginPath": "", "entryName": name });
        Captured { tree, source }.converted(id.to_owned(), None, ports).map(|made| Self::plugin(made, ports))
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
        let of_plugin = MANIFESTS.iter().any(|manifest| file(manifest).is_some()).then(|| captured.clone());
        let mut market = Market::listing(list, ecosystem, captured.source.clone()).ok_or(SourceRefusal::Unreadable)?;
        let is_listed = market.entries.iter().any(|(_, place)| *place == Place::Folder(String::new()));
        market.captured = captured;
        market.itself = of_plugin.filter(|_| !is_listed).and_then(|plugin| plugin.converted(id, None, ports).ok());
        if market.entries.is_empty() && market.itself.is_none() {
            return Err(SourceRefusal::Nothing);
        }
        Ok(Self::Market(Box::new(market)))
    }
}

impl Market {
    /// The one at `source` whose list is `content`, by that alone.
    fn listing(content: &[u8], ecosystem: Ecosystem, source: Value) -> Option<Self> {
        let (mut entries, mut others) = (Vec::new(), Vec::new());
        for mut entry in market::read(content, ecosystem)? {
            match entry.place.take() {
                Some(place) => entries.push((entry, place)),
                None => others.push(entry),
            }
        }
        Some(Self { captured: Captured { tree: Tree::new(), source }, ecosystem, entries, others, itself: None })
    }

    /// The official one for `ecosystem` by its list alone, which says of each plugin where it is.
    fn official(ecosystem: Ecosystem, reader: &Reader<'_>) -> Result<Self, SourceRefusal> {
        let of = |known: [(Ecosystem, &'static str); 2]| known.into_iter().find(|(own, _)| *own == ecosystem);
        let nothing = SourceRefusal::Nothing;
        let ((_, repository), (_, list)) = of(OFFICIAL).zip(of(LISTS)).ok_or(nothing)?;
        let url = format!("https://raw.githubusercontent.com/{repository}/main/{list}");
        let (repository, reference) = (repository.to_owned(), String::from("HEAD"));
        let source = on_github(&GitHubPlace { repository, reference, folder: String::new() });
        reader.read(&url, |content| Self::listing(content, ecosystem, source.clone()))
    }

    /// The same one with everything that is in its repository now.
    fn unpacked(&self, ports: &dyn SourcePorts) -> Result<Self, SourceRefusal> {
        let page = self.captured.source["repository"].as_str().and_then(GitHubPlace::read);
        let place = page.map(|page| GitHubPlace { reference: String::from("refs/heads/main"), ..page });
        let mut captured = Captured::from_github(&place.ok_or(SourceRefusal::Changed)?, ports)?;
        // It is the marketplace whichever branch that is on.
        captured.source["locator"] = self.captured.source["locator"].clone();
        match Found::of(captured, ports)? {
            Found::Market(market) => Ok(*market),
            Found::Plugin(_) => Err(SourceRefusal::Changed),
        }
    }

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
            Some(chosen @ (entry, place)) => {
                let is_its_own = matches!(place, Place::Folder(_) | Place::Command { .. });
                let whole =
                    if is_its_own && self.captured.tree.is_empty() { Some(self.unpacked(ports)?) } else { None };
                // Its repository still has it as it was shown.
                if whole.as_ref().is_some_and(|whole| !whole.entries.contains(chosen)) {
                    return Err(SourceRefusal::Changed);
                }
                let fetched = whole.as_ref().unwrap_or(self).fetched(entry, place, ports)?;
                fetched.converted(self.id_of(entry, place), entry.fields.as_ref(), ports)?
            }
            None => self.itself.clone().ok_or(SourceRefusal::Changed)?,
        };
        Ok(Found::plugin(made, ports))
    }

    fn text(&self, field: &str) -> &str {
        self.captured.source.get(field).and_then(Value::as_str).unwrap_or_default()
    }

    /// Where its list is, by which it is found again. That of a folder of a repository is not at the root of that.
    fn locator(&self) -> String {
        match Address::recorded(self.text("locator"), self.text("pluginPath")) {
            Some(Address::GitHub(place)) if !place.folder.is_empty() => place.folder_page(),
            _ => self.text("locator").to_owned(),
        }
    }

    /// The `source` of what `entry` has at `place`, as far as it is known before that is fetched. Its `locator` is where
    /// the list is, by which the entry is found again; its `repository` is what it is of, and its `pluginPath` where it
    /// lies in that.
    fn source_of(&self, entry: &Entry, place: &Place) -> Value {
        let own = &self.captured.source;
        let mut source = match place {
            Place::Folder(_) | Place::Command { .. } => own.clone(),
            Place::Git(place) => on_github(place),
            Place::Npm { package, .. } => json!({ "repository": format!("{NPM}/{package}") }),
        };
        source["locator"] = self.locator().into();
        if let Place::Folder(folder) = place {
            let path = [self.text("pluginPath"), folder].into_iter().filter(|part| !part.is_empty());
            source["pluginPath"] = path.collect::<Vec<_>>().join("/").into();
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
            Place::Folder(folder) => {
                let own = self.captured.tree.iter().filter(|(path, _)| path.starts_with(folder.as_str()));
                below(own.map(|(path, node)| (path.clone(), node.clone())), folder)
            }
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
                // A later one of it is told by this from one that another command finds.
                source["command"] = command.as_str().into();
                let packed = ports.locate(command, Duration::from_secs(*seconds)).map_err(SourceRefusal::Said)?;
                archive::read_tar(&packed).ok_or(SourceRefusal::Unreadable)?.tree
            }
        };
        if tree.is_empty() { Err(SourceRefusal::Changed) } else { Ok(Captured { tree, source }) }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(crate) mod tests;
