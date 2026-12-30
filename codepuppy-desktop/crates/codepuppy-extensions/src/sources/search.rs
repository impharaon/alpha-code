//! What the sources outside the catalogue have for some words (`searchSources` of
//! `packages/ui-mac/src/main/plugin-sources.ts`): the official marketplaces for Claude and for Codex, npm and the MCP
//! registry. Each is asked for itself: what one has shows as soon as it has come, and one that does not answer says so
//! while what the others have stays.
//!
//! The released client showed what a source has once it had read all of it, and nothing of it when the time was up before.
//! But npm answers any words with every plugin it has, the best first, and the registry looks for the words in the whole
//! name of a server, which begins with `io.github.` for most of them: `git` and `github` never came to an end there. Here
//! one [`Query`] is one page of a source. What has come stays, only what has not is asked for again, and words the
//! registry finds in every such name are looked for where a part of a name begins.

use std::cell::Cell;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use codepuppy_contracts::entities::PackageId;
use codepuppy_contracts::primitives::UtcTimestamp;
use serde_json::{Value, json};

use super::address::{GitHubPlace, encoded};
use super::market::{self, Entry, NPM, OFFICIAL};
use super::{Captured, FetchFault, Found, Market, REGISTRY, Reader, SourcePorts, SourceRefusal, Waiter};
use super::{images, known_as, on_npm};
use crate::assistant::{self, Author, PackageKind, fit};
use crate::conversion::plugin::PluginOrigin;
use crate::conversion::registry;
use crate::decoder::Ecosystem;
use crate::definition::PackageText;
use crate::facts::PackageFacts;
use crate::provenance::SourceKind;

/// How long a source may take for all it has.
pub const TIME: Duration = Duration::from_secs(30);
/// How long the words stay the same before anybody is asked for them, and how often is looked whether they do.
const PAUSE: Duration = Duration::from_millis(250);
const LOOK: Duration = Duration::from_millis(25);
/// What npm gives at once, and how many such pages are asked for beside each other.
const PAGE: usize = 250;
const BESIDE: usize = 4;
/// What the name of every server begins with that was published with an account at GitHub.
const BY_GITHUB: &str = "io.github.";

/// A source that can be searched, in the order they are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Outside {
    Claude,
    Codex,
    Npm,
    Registry,
}

impl Outside {
    pub const ALL: [Self; 4] = [Self::Claude, Self::Codex, Self::Npm, Self::Registry];

    /// Where it stands in [`Self::ALL`].
    pub const fn place(self) -> usize {
        self as usize
    }

    pub const fn kind(self) -> SourceKind {
        match self {
            Self::Claude => SourceKind::ClaudeMarket,
            Self::Codex => SourceKind::CodexMarket,
            Self::Npm => SourceKind::Npm,
            Self::Registry => SourceKind::Registry,
        }
    }

    const fn of(ecosystem: Ecosystem) -> Self {
        match ecosystem {
            Ecosystem::Codex => Self::Codex,
            Ecosystem::Claude | Ecosystem::Opencode => Self::Claude,
        }
    }
}

// ── What is found ───────────────────────────────────────────────────────────────────────────

/// An extension that one of them has, as far as it says before anything of it is fetched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub found: assistant::Found,
    /// What is in it, by which the same one of the catalogue is told; `None` where only its files would say.
    pub facts: Option<PackageFacts>,
    what: What,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum What {
    /// The one at this place of a marketplace.
    Listed(Arc<Market>, usize),
    /// Exactly this version.
    Npm { package: String, version: String },
    /// The server as the registry has it.
    Record(Value),
}

/// What the plugins of an official marketplace are asked for by, before the name of each.
fn marketplace(ecosystem: Ecosystem) -> String {
    let repository = OFFICIAL.iter().find(|(own, _)| *own == ecosystem).map_or("", |(_, repository)| repository);
    format!("marketplace:{}:{repository}#", if ecosystem == Ecosystem::Codex { "codex" } else { "claude" })
}

/// Who publishes the server `name`. The registry lets nobody use a name that is not of their account or domain.
fn publisher(name: &str) -> Option<Author> {
    let (space, server) = name.split_once('/')?;
    let is_label = |label: &str| {
        label.starts_with(|c: char| c.is_ascii_alphanumeric())
            && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    };
    if server.is_empty() || server.contains('/') {
        return None;
    }
    if let Some(account) = space.strip_prefix(BY_GITHUB) {
        return is_label(account).then(|| Author::GitHub(account.to_owned()));
    }
    let labels: Vec<&str> = space.split('.').rev().collect();
    let domain = labels.join(".");
    let domain = domain.strip_prefix("mcp.").unwrap_or(&domain);
    (labels.len() > 1 && labels.iter().all(|label| is_label(label))).then(|| Author::Domain(domain.to_owned()))
}

/// Who keeps the package `said` at npm. What published it may be a service that did so for them.
fn maintainer(said: &Value) -> Option<Author> {
    let name = |person: &Value| {
        let name = person.get("username").or_else(|| person.get("name"));
        name.and_then(Value::as_str).map(str::to_owned)
    };
    let keepers = said.get("maintainers").and_then(Value::as_array).into_iter().flatten();
    let keepers: Vec<String> = keepers.filter_map(name).collect();
    let publisher = said.get("publisher").or_else(|| said.get("_npmUser")).and_then(name);
    publisher.filter(|by| keepers.contains(by)).or_else(|| keepers.first().cloned()).map(Author::Named)
}

fn text<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    value.get(field).and_then(Value::as_str)
}

impl Hit {
    /// The one at `at` of `market`.
    fn listed(market: &Arc<Market>, at: usize) -> Option<Self> {
        let (entry, place) = market.entries.get(at)?;
        let source = market.source_of(entry, place);
        let owner = || {
            let repository = GitHubPlace::read(text(&source, "repository")?)?.repository;
            repository.split_once('/').map(|(owner, _)| Author::GitHub(owner.to_owned()))
        };
        let from = Outside::of(market.ecosystem).kind();
        let id = format!("{}{}", marketplace(market.ecosystem), entry.name);
        let shown = PackageText { name: entry.name.clone(), description: entry.description.clone() };
        let package = PackageId::new(market.id_of(entry, place)).ok()?;
        let mut found = assistant::Found::unread(id, from, package, entry.name.clone(), shown, PackageKind::Package);
        found.publisher = entry.author.clone().map(Author::Named).or_else(owner);
        found.source = Some(source);
        Some(Self { found, facts: None, what: What::Listed(Arc::clone(market), at) })
    }

    /// The package npm says this of.
    pub(super) fn of_npm(said: &Value) -> Option<Self> {
        let (package, version) = (text(said, "name")?.to_owned(), text(said, "version")?.to_owned());
        let source = json!({ "kind": "npm", "locator": package, "version": version });
        let description = text(said, "description").unwrap_or_default().to_owned();
        let shown = PackageText { name: package.clone(), description };
        let (id, own) = (format!("npm:{package}@{version}"), PackageId::new(known_as(&source, false)).ok()?);
        let mut found =
            assistant::Found::unread(id, SourceKind::Npm, own, package.clone(), shown, PackageKind::Package);
        (found.version, found.publisher, found.source) = (Some(version.clone()), maintainer(said), Some(source));
        Some(Self { found, facts: None, what: What::Npm { package, version } })
    }

    /// The server the registry says this of. Its record says all of it: there is nothing more to fetch.
    pub(super) fn of_registry(said: &Value) -> Option<Self> {
        let record = said.get("server")?;
        let (name, version) = (text(record, "name")?, text(record, "version").filter(|version| !version.is_empty())?);
        let origin = origin(record)?;
        let shown = PackageText {
            name: registry::title(record).unwrap_or(name).to_owned(),
            description: text(record, "description").unwrap_or_default().to_owned(),
        };
        let (id, own) = (format!("mcp-registry:{name}@{version}"), PackageId::new(origin.id.clone()).ok()?);
        let (from, kind) = (SourceKind::Registry, PackageKind::Connector);
        let mut found = assistant::Found::unread(id, from, own, name.to_owned(), shown, kind);
        (found.version, found.publisher) = (Some(version.to_owned()), publisher(name));
        found.source = Some(origin.source.clone());
        let made = registry::convert(record, origin).map(|made| made.plugin.definition);
        let facts = made.as_ref().map(PackageFacts::of);
        if let Some((made, facts)) = made.as_ref().zip(facts.as_ref()) {
            found = found.read(made, facts);
        }
        Some(Self { found, facts, what: What::Record(record.clone()) })
    }

    /// Whether `id` names one that a source has, as those of the catalogue never do.
    pub(crate) fn is_named(id: &str) -> bool {
        ["marketplace:", "npm:", "mcp-registry:"].iter().any(|source| id.starts_with(source))
    }

    /// The version its source lists it with, where it names one.
    pub(crate) fn version(&self) -> Option<&str> {
        let What::Listed(market, at) = &self.what else { return self.found.version.as_deref() };
        market.entries.get(*at)?.0.fields.as_ref()?.fields.get("version")?.as_str()
    }

    /// Whether only a command of its marketplace says where it is, which runs on this computer.
    pub(super) fn runs_command(&self) -> bool {
        let What::Listed(market, at) = &self.what else { return false };
        matches!(market.entries.get(*at), Some((_, market::Place::Command { .. })))
    }

    /// The one `id` names, for whoever has nothing but that. `None` where there is no such thing.
    pub fn find(id: &str, ports: &dyn SourcePorts) -> Result<Option<Arc<Self>>, SourceRefusal> {
        let reader = Reader::within(TIME, ports);
        let listed = OFFICIAL.iter().find_map(|(own, _)| Some((*own, id.strip_prefix(&marketplace(*own))?)));
        let hit = if let Some((ecosystem, name)) = listed {
            let market = ports.kept().lists.read(ecosystem, &reader)?;
            let at = market.entries.iter().position(|(entry, _)| entry.name == name);
            at.and_then(|at| Self::listed(&market, at))
        } else if let Some((package, Some(version))) = id.strip_prefix("npm:").and_then(market::package) {
            Self::of_npm(&reader.read_json(&on_npm(package, Some(version)))?)
        } else if let Some((name, version)) = id.strip_prefix("mcp-registry:").and_then(|named| named.split_once('@')) {
            Self::of_registry(&reader.read_json(&page_of(name, version))?)
        } else {
            None
        };
        Ok(hit.filter(|hit| hit.found.id == id).map(Arc::new))
    }

    /// Whether it is what is installed or listed as `package`, of which `facts` are known: that came of the same place, or
    /// is the same and has all of it.
    pub fn is_of(&self, package: &PackageId, facts: &PackageFacts) -> bool {
        self.found.package == *package || self.facts.as_ref().is_some_and(|own| own.provenance.is_all_in(facts))
    }

    /// The extension itself, as it was shown.
    pub fn take(&self, ports: &dyn SourcePorts) -> Result<Found, SourceRefusal> {
        match &self.what {
            What::Listed(market, at) => {
                let taken = market.take(*at, ports);
                if matches!(taken, Err(SourceRefusal::Changed)) {
                    // The list has something else to show by now.
                    ports.kept().lists.forget(market.ecosystem);
                }
                taken
            }
            What::Npm { package, version } => {
                let captured = Captured::from_npm(package, Some(version), ports)?;
                if captured.source["version"] != version.as_str() {
                    return Err(SourceRefusal::Changed);
                }
                let id = known_as(&captured.source, false);
                captured.converted(id, None, ports).map(|made| Found::plugin(made, ports))
            }
            What::Record(record) => {
                let made = origin(record).and_then(|origin| registry::convert(record, origin));
                let mut made = made.ok_or(SourceRefusal::Nothing)?;
                images::pin(&mut made.plugin.definition, ports)?;
                Ok(Found::plugin(made, ports))
            }
        }
    }
}

/// Where the registry has `version` of the server `name`.
pub(super) fn page_of(name: &str, version: &str) -> String {
    format!("{REGISTRY}/{}/versions/{}", encoded(name), encoded(version))
}

/// What the package of the server of `record` is known by. `None` for one that says nothing by which it could be.
fn origin(record: &Value) -> Option<PluginOrigin> {
    let (name, version) = (text(record, "name")?, text(record, "version")?);
    let source = json!({
        "kind": "mcp-registry", "locator": page_of(name, version), "serverName": name, "version": version,
    });
    let authored = match publisher(name)? {
        Author::GitHub(account) => format!("github:{account}"),
        Author::Domain(domain) => format!("domain:{domain}"),
        Author::Named(name) => name,
    };
    Some(PluginOrigin { id: known_as(&source, false), authored, source })
}

/// The lists of the official marketplaces. Each is fetched once for as long as the app runs.
#[derive(Clone, Debug, Default)]
pub struct Lists(Arc<Mutex<BTreeMap<Outside, Arc<Market>>>>);

impl Lists {
    fn kept(&self) -> MutexGuard<'_, BTreeMap<Outside, Arc<Market>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn read(&self, ecosystem: Ecosystem, reader: &Reader<'_>) -> Result<Arc<Market>, SourceRefusal> {
        let from = Outside::of(ecosystem);
        if let Some(market) = self.kept().get(&from) {
            return Ok(Arc::clone(market));
        }
        let market = Arc::new(Market::official(ecosystem, reader)?);
        self.kept().insert(from, Arc::clone(&market));
        Ok(market)
    }

    fn forget(&self, ecosystem: Ecosystem) {
        self.kept().remove(&Outside::of(ecosystem));
    }
}

// ── What is asked ───────────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ask {
    /// All of them, once the words have stayed the same for a moment.
    All,
    Market(Ecosystem),
    /// npm, from this place on.
    Npm(usize),
    /// The registry, for `words` in the name of a server, from where the page before ended.
    Registry {
        words: String,
        after: Option<String>,
    },
}

impl Ask {
    /// What every source is asked for `words` first.
    fn first(words: &str) -> Vec<Self> {
        let is_everywhere = !words.is_empty() && BY_GITHUB.contains(&words.to_lowercase());
        // Where an account, a server or a further word of one begins.
        let before: &[&str] = if is_everywhere { &["github.", "/", "-", "_"] } else { &[""] };
        let of_registry = before.iter().map(|before| Self::Registry { words: format!("{before}{words}"), after: None });
        let markets = OFFICIAL.iter().map(|(ecosystem, _)| Self::Market(*ecosystem));
        markets.chain([Self::Npm(0)]).chain(of_registry).collect()
    }

    /// The source that is asked, where it is one.
    const fn from(&self) -> Option<Outside> {
        match self {
            Self::All => None,
            Self::Market(ecosystem) => Some(Outside::of(*ecosystem)),
            Self::Npm(_) => Some(Outside::Npm),
            Self::Registry { .. } => Some(Outside::Registry),
        }
    }
}

/// One thing that is asked. Asking waits, and what is asked beside each other does not wait for each other.
#[derive(Clone, Debug)]
pub struct Query {
    ask: Ask,
    words: Arc<str>,
    /// What is left of the time of its source.
    left: Duration,
    is_without_relay: bool,
    waiter: Waiter,
}

/// A hit and how good it is: how well it fits, and then where its source has it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Ranked {
    fit: u8,
    at: usize,
    hit: Arc<Hit>,
}

/// What one page of a source has that fits.
#[derive(Debug, Default)]
struct Page {
    hits: Vec<Ranked>,
    /// How much of it cannot be read, or be got by this app.
    skipped: usize,
}

/// What came of a [`Query`].
#[derive(Debug)]
pub struct Answered {
    query: Query,
    said: Result<Page, SourceRefusal>,
    /// What is to be asked now that this is known.
    more: Vec<Query>,
}

impl Query {
    /// Asks. What nobody waits for any more is not asked.
    pub fn answer(self, ports: &dyn SourcePorts) -> Answered {
        let is_without_relay = Cell::new(self.is_without_relay);
        let waiter = self.waiter.clone();
        let reader = Reader { ports, waiter, began: ports.now(), time: self.left, is_without_relay };
        let said = match &self.ask {
            Ask::All => {
                let mut waited = Duration::ZERO;
                while waited < PAUSE && !self.waiter.is_gone() {
                    ports.pause(LOOK);
                    waited += LOOK;
                }
                Ok((Page::default(), Vec::new()))
            }
            _ if self.waiter.is_gone() => return self.lost(),
            Ask::Market(ecosystem) => {
                ports.kept().lists.read(*ecosystem, &reader).map(|market| (self.of_market(&market), Vec::new()))
            }
            Ask::Npm(from) => self.of_npm(*from, &reader),
            Ask::Registry { words, after } => self.of_registry(words, after.as_deref(), &reader),
        };
        let (left, is_without_relay) = (reader.left(), reader.is_without_relay.get());
        let (said, more) = said.map_or_else(|why| (Err(why), Vec::new()), |(page, more)| (Ok(page), more));
        let more = more.into_iter().map(|ask| Self { ask, left, is_without_relay, ..self.clone() }).collect();
        Answered { said, more, query: self }
    }

    /// Nobody could ask, or came to say what was answered.
    pub fn lost(self) -> Answered {
        Answered { query: self, said: Err(SourceRefusal::Fetch(FetchFault::Network)), more: Vec::new() }
    }

    fn wanted(&self) -> String {
        self.words.to_lowercase()
    }

    fn of_market(&self, market: &Arc<Market>) -> Page {
        let wanted = self.wanted();
        let fits = |entry: &Entry| fit(&wanted, [&entry.name, ""], &entry.description);
        let hits = market.entries.iter().enumerate().filter_map(|(at, (entry, _))| {
            Some(Ranked { fit: fits(entry)?, at, hit: Arc::new(Hit::listed(market, at)?) })
        });
        Page { hits: hits.collect(), skipped: market.others.iter().filter_map(fits).count() }
    }

    fn of_npm(&self, from: usize, reader: &Reader<'_>) -> Result<(Page, Vec<Ask>), SourceRefusal> {
        let words = encoded(&format!("{} keywords:opencode-plugin", self.words));
        let page = reader.read_json(&format!("{NPM}/-/v1/search?text={words}&size={PAGE}&from={from}"))?;
        let (Some(listed), Some(total)) = (page["objects"].as_array(), page["total"].as_u64()) else {
            return Err(SourceRefusal::Unreadable);
        };
        let total = usize::try_from(total).unwrap_or(usize::MAX);
        if listed.is_empty() && from < total {
            return Err(SourceRefusal::Unreadable);
        }
        let wanted = self.wanted();
        let mut found = Page::default();
        for (at, listed) in listed.iter().enumerate() {
            let Some(hit) = listed.get("package").and_then(Hit::of_npm) else {
                found.skipped += 1;
                continue;
            };
            let fit = fit(&wanted, [&hit.found.name, ""], &hit.found.shown.description);
            found.hits.extend(fit.map(|fit| Ranked { fit, at: from + at, hit: Arc::new(hit) }));
        }
        // The first page says how many there are. From then on each goes on where none of the others does.
        let pages = if from == 0 { 1..=BESIDE } else { BESIDE..=BESIDE };
        let more = pages.map(|page| from + page * PAGE).filter(|next| *next < total).map(Ask::Npm);
        Ok((found, more.collect()))
    }

    fn of_registry(
        &self,
        words: &str,
        after: Option<&str>,
        reader: &Reader<'_>,
    ) -> Result<(Page, Vec<Ask>), SourceRefusal> {
        let from = after.map(|after| format!("&cursor={}", encoded(after))).unwrap_or_default();
        let page = reader.read_json(&format!("{REGISTRY}?search={}&version=latest&limit=100{from}", encoded(words)))?;
        let servers = page["servers"].as_array().ok_or(SourceRefusal::Unreadable)?;
        let next = page["metadata"]["nextCursor"].as_str().filter(|next| !next.is_empty());
        if next.is_some() && next == after {
            return Err(SourceRefusal::Unreadable);
        }
        let wanted = self.wanted();
        let is_everywhere = !wanted.is_empty() && BY_GITHUB.contains(&wanted);
        let mut found = Page::default();
        for said in servers {
            let Some(hit) = Hit::of_registry(said) else {
                found.skipped += 1;
                continue;
            };
            // One without a title is shown by its name.
            let names = [hit.found.name.as_str(), &hit.found.shown.name];
            let own = names.map(|name| name.strip_prefix(BY_GITHUB).filter(|_| is_everywhere).unwrap_or(name));
            let fit = fit(&wanted, own, &hit.found.shown.description);
            found.hits.extend(fit.map(|fit| Ranked { fit, at: 0, hit: Arc::new(hit) }));
        }
        let more = next.map(|next| Ask::Registry { words: words.to_owned(), after: Some(next.to_owned()) });
        Ok((found, more.into_iter().collect()))
    }
}

// ── What somebody looks for ─────────────────────────────────────────────────────────────────

/// Writes down what a source failed at, and says under which number that is found again.
pub type Refer<'a> = dyn Fn(&str) -> String + 'a;

/// Why a source did not say everything it has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failed {
    pub why: SourceRefusal,
    pub at: UtcTimestamp,
    /// The number it was written down under.
    pub reference: String,
    /// Whether what is known of it is shown, and was copied.
    pub is_open: bool,
    pub is_copied: bool,
}

/// What a source did not come through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// It was reached and answered.
    Connection,
    /// It said that it has it.
    Status,
    /// What it sent can be read.
    Content,
}

impl Failed {
    pub const fn stage(&self) -> Stage {
        match self.why {
            SourceRefusal::Fetch(FetchFault::Network | FetchFault::Slow) => Stage::Connection,
            SourceRefusal::Fetch(FetchFault::Http(_)) => Stage::Status,
            _ => Stage::Content,
        }
    }

    /// What is known of it besides, in one line and without what an address signs in with.
    pub fn detail(&self) -> String {
        self.why.detail().unwrap_or_else(|| self.why.to_string())
    }
}

/// How the asking of one source goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Told<'a> {
    pub from: Outside,
    /// How many were found, and how many more there are that cannot be read or be got by this app.
    pub found: usize,
    pub skipped: usize,
    /// Something of it is still on its way.
    pub is_asking: bool,
    pub failed: Option<&'a Failed>,
}

impl Told<'_> {
    /// Whether it said everything it has.
    pub const fn is_whole(&self) -> bool {
        !self.is_asking && self.failed.is_none()
    }
}

/// What a source has said so far.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Said {
    /// How much of it is on its way.
    waits: usize,
    /// The best first.
    hits: Vec<Ranked>,
    /// What they are installed as.
    known: BTreeSet<PackageId>,
    skipped: usize,
    /// What did not come.
    missing: Vec<Ask>,
    failed: Option<Failed>,
}

/// What somebody looks for outside the catalogue, and what has come of it so far.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Search {
    /// The words as they were typed.
    typed: String,
    /// Whoever looks for them. As soon as they look for something else, what is on its way is not waited for.
    waits: Arc<()>,
    /// Nobody was asked yet: the words may still change.
    is_new: bool,
    /// What did not come was asked for once more.
    is_again: bool,
    said: BTreeMap<Outside, Said>,
}

impl Search {
    /// Looks for `words`, which nobody types any more, and what every source is asked first. Without any they are asked
    /// for all they have.
    pub fn at_once(words: &str) -> (Self, Vec<Query>) {
        let mut search = Self { typed: words.to_owned(), ..Self::default() };
        let first = search.begin();
        (search, first)
    }

    /// Looks for the words in `typed`, and what that begins with. Without any nothing is looked for.
    pub fn of(typed: &str) -> (Self, Option<Query>) {
        let search = Self { typed: typed.to_owned(), is_new: !typed.trim().is_empty(), ..Self::default() };
        let query = search.is_new.then(|| search.query(Ask::All));
        (search, query)
    }

    fn query(&self, ask: Ask) -> Query {
        let (words, waiter) = (Arc::from(self.words()), Waiter::of(&self.waits));
        Query { ask, words, left: TIME, is_without_relay: false, waiter }
    }

    /// Every source is asked from now on: for what first.
    fn begin(&mut self) -> Vec<Query> {
        self.is_new = false;
        let first = Ask::first(self.words());
        first.iter().filter_map(Ask::from).for_each(|from| self.said.entry(from).or_default().waits += 1);
        first.into_iter().map(|ask| self.query(ask)).collect()
    }

    pub fn typed(&self) -> &str {
        &self.typed
    }

    pub fn words(&self) -> &str {
        self.typed.trim()
    }

    /// Looks for the words in `typed` from now on. The same ones are looked for already.
    pub(super) fn turn_to(&mut self, typed: &str) -> Option<Query> {
        if typed.trim() == self.words() {
            typed.clone_into(&mut self.typed);
            return None;
        }
        let (search, query) = Self::of(typed);
        *self = search;
        query
    }

    /// Whether something of it is still on its way.
    pub fn is_asking(&self) -> bool {
        self.is_new || self.said.values().any(|said| said.waits > 0)
    }

    /// Whether what is on its way did not come before.
    pub const fn is_again(&self) -> bool {
        self.is_again
    }

    /// Everything that was found, in the order of the sources and the best of each first.
    pub fn hits(&self) -> impl Iterator<Item = &Arc<Hit>> {
        self.said.values().flat_map(|said| said.hits.iter().map(|ranked| &ranked.hit))
    }

    pub fn hit(&self, id: &str) -> Option<&Arc<Hit>> {
        self.hits().find(|hit| hit.found.id == id)
    }

    /// What every source that is asked has said so far.
    pub fn told(&self) -> impl Iterator<Item = Told<'_>> {
        self.said.iter().map(|(from, said)| Told {
            from: *from,
            found: said.hits.len(),
            skipped: said.skipped,
            is_asking: said.waits > 0,
            failed: said.failed.as_ref(),
        })
    }

    /// The sources that did not say everything they have.
    pub fn failed(&self) -> impl Iterator<Item = (Outside, &Failed)> {
        self.told().filter_map(|told| Some((told.from, told.failed?)))
    }

    /// Whether every source outside the catalogue said all it has.
    pub fn is_whole(&self) -> bool {
        self.said.len() == Outside::ALL.len() && self.told().all(|told| told.is_whole())
    }

    /// Takes in what came of a query by `at`, and says what is asked next. What somebody else looked for is nothing to it.
    pub fn take_in(&mut self, answered: Answered, at: UtcTimestamp, refer: &Refer<'_>) -> Vec<Query> {
        let Answered { query, said, more } = answered;
        if !query.waiter.is(&self.waits) {
            return Vec::new();
        }
        let first = if query.ask == Ask::All { self.begin() } else { Vec::new() };
        match (said, query.ask.from()) {
            (Ok(page), Some(from)) => {
                let own = self.said.entry(from).or_default();
                own.waits = own.waits.saturating_sub(1) + more.len();
                own.add(page);
                more
            }
            (Err(why), Some(from)) => {
                self.said.entry(from).or_default().fail(from, query.ask, why, at, refer);
                Vec::new()
            }
            // The words stayed the same.
            (Ok(_), None) => first,
            // Nobody took up the asking.
            (Err(why), None) => {
                for Query { ask, .. } in first {
                    if let Some(from) = ask.from() {
                        self.said.entry(from).or_default().fail(from, ask, why.clone(), at, refer);
                    }
                }
                Vec::new()
            }
        }
    }

    /// Asks once more for all that did not come. What came stays.
    pub fn again(&mut self) -> Vec<Query> {
        let mut missing = Vec::new();
        for said in self.said.values_mut() {
            said.failed = None;
            said.waits += said.missing.len();
            missing.append(&mut said.missing);
        }
        self.is_again |= !missing.is_empty();
        missing.into_iter().map(|ask| self.query(ask)).collect()
    }

    /// Shows what is known of why `from` did not answer, or no longer.
    pub fn turn(&mut self, from: Outside) {
        if let Some(failed) = self.said.get_mut(&from).and_then(|said| said.failed.as_mut()) {
            (failed.is_open, failed.is_copied) = (!failed.is_open, false);
        }
    }

    /// The user has it in another place now.
    pub fn copied(&mut self, from: Outside) {
        if let Some(failed) = self.said.get_mut(&from).and_then(|said| said.failed.as_mut()) {
            failed.is_copied = true;
        }
    }
}

impl Said {
    fn add(&mut self, mut page: Page) {
        let by_rank = |one: &Ranked, other: &Ranked| {
            let of = |ranked: &Ranked| (Reverse(ranked.fit), ranked.at);
            of(one).cmp(&of(other)).then_with(|| one.hit.found.id.cmp(&other.hit.found.id))
        };
        self.skipped += page.skipped;
        page.hits.sort_by(by_rank);
        // A list that grows while it is read has one on two of its pages, and a list may have two names for one.
        self.hits.extend(page.hits.into_iter().filter(|ranked| self.known.insert(ranked.hit.found.package.clone())));
        self.hits.sort_by(by_rank);
    }

    fn fail(&mut self, from: Outside, ask: Ask, why: SourceRefusal, at: UtcTimestamp, refer: &Refer<'_>) {
        self.waits = self.waits.saturating_sub(1);
        self.missing.push(ask);
        self.failed.get_or_insert_with(|| {
            let mut failed = Failed { why, at, reference: String::new(), is_open: false, is_copied: false };
            failed.reference = refer(&format!("extension source {from:?}: {:?}: {}", failed.stage(), failed.detail()));
            failed
        });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
