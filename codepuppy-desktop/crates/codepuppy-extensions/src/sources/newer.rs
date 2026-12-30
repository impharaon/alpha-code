//! What there is that is newer than what is installed (`createPackageUpdateChecker` of
//! `packages/ui-mac/src/main/package-updates.ts`). Once the user asks, each extension from outside the catalogue is looked
//! for again where it came from. What is found waits beside it until they want it, and is installed like anything else
//! from there.
//!
//! The released client took every later commit for something new. The official marketplaces have several a day, so
//! whenever somebody looked all of their plugins were to be updated, to what they were already. Here what would be
//! installed has to be something else. A place that answers and has the extension no more was one that did not answer.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use codepuppy_contracts::entities::PackageId;
use codepuppy_contracts::primitives::Sha256Digest;
use serde_json::Value;

use super::address::Address;
use super::desk::{Asked, Wanted};
use super::market::{self, OFFICIAL};
use super::search::{Hit, TIME, page_of};
use super::{FetchFault, Found, Market, Reader, SourcePorts, SourceRefusal, on_npm};
use crate::conversion::local::ConvertedLocal;
use crate::decoder::Ecosystem;
use crate::definition::PackageDefinition;
use crate::facts::PackageFacts;
use crate::key::PackageKey;

/// An installed package, as far as a check goes by it.
#[derive(Clone, Copy, Debug)]
pub struct Here<'a> {
    pub key: &'a PackageKey,
    /// The definition that is installed of it.
    pub manifest: &'a Sha256Digest,
    pub facts: &'a PackageFacts,
    pub is_from_catalog: bool,
    /// The newer version of it that the catalogue has.
    pub offered: Option<&'a str>,
    /// The catalogue has it no more.
    pub is_withdrawn: bool,
}

/// What a check came to: the first of these there is anything of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checked {
    /// This many can be brought up to date.
    Newer(usize),
    /// The places of this many did not answer.
    Unreached(usize),
    /// This many are nowhere to be had any more.
    Gone(usize),
    Current,
}

/// One that is looked for where it came from.
#[derive(Clone, Debug)]
struct Own {
    key: PackageKey,
    manifest: Sha256Digest,
    source: Value,
}

/// Where that is.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Place {
    Address(Address),
    Folder(String),
    /// The plugin `name` that another tool has in `folder`, which is the package `id` here.
    Kept {
        folder: String,
        id: String,
        name: String,
    },
    /// The package of this name.
    Npm(String),
    /// The server of this name.
    Registry(String),
    /// The one at this place of a marketplace whose list was read.
    Listed(Arc<Market>, usize),
}

/// One place that is asked what it has now, for all that are from there. Asking waits, runs nothing of what is there and
/// changes nothing.
#[derive(Clone, Debug)]
pub struct Ask {
    check: Asked,
    place: Place,
    of: Vec<Own>,
}

/// What came of it.
#[derive(Debug)]
pub struct Answered {
    check: Asked,
    stands: Vec<(PackageKey, Stand)>,
    /// What is to be asked now that this is known.
    more: Vec<Ask>,
}

/// How one stands beside what its place has now.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Stand {
    /// Nothing newer is known.
    Current,
    Newer(Newer),
    Unreached,
    Gone,
}

/// What waits until the user wants it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Newer {
    /// What it is told from others by: its version, or the beginning of its commit or its digest.
    version: String,
    /// The definition it is newer than.
    than: Sha256Digest,
    wanted: Wanted,
    /// What has to run to find it, where that did not find the one that is installed.
    unseen: Option<Unseen>,
}

/// A command nobody was shown so far. The user agrees to it before it runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unseen {
    pub command: String,
    /// The marketplace that has it.
    pub place: String,
}

/// What a package is to be brought up to.
#[derive(Clone, Debug, PartialEq, Eq)]
enum To {
    /// This version of the catalogue.
    Listed(String),
    Found(Newer),
}

/// One that waits for its turn, as it stood when the user wanted it up to date.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Due {
    key: PackageKey,
    than: Sha256Digest,
    to: To,
}

/// What a place has now.
enum Now {
    Plugin(Arc<ConvertedLocal>),
    Market(Arc<Market>),
    Release(Arc<Hit>),
}

fn text<'a>(source: &'a Value, field: &str) -> Option<&'a str> {
    source.get(field).and_then(Value::as_str)
}

fn beginning(text: &str) -> String {
    text.chars().take(12).collect()
}

impl From<SourceRefusal> for Stand {
    fn from(why: SourceRefusal) -> Self {
        match why {
            // It answers, and what was there is not.
            SourceRefusal::Nothing | SourceRefusal::Changed | SourceRefusal::Fetch(FetchFault::Http(404 | 410)) => {
                Self::Gone
            }
            _ => Self::Unreached,
        }
    }
}

impl Place {
    /// Where what the `source` of the definition of the package `id` names is found again. `None` for what is from nowhere:
    /// the user typed it, or it was taken over from a file that holds more than that.
    fn of(source: &Value, id: &PackageId) -> Option<Self> {
        let locator = text(source, "locator")?;
        let folder = || Self::Folder(locator.to_owned());
        match text(source, "kind")? {
            "git" => Address::recorded(locator, text(source, "pluginPath").unwrap_or_default()).map(Self::Address),
            "marketplace" => Some(Address::recorded(locator, "").map_or_else(folder, Self::Address)),
            "folder" => match text(source, "entryName").filter(|_| text(source, "ecosystem").is_none()) {
                None => Some(folder()),
                Some(name) => text(source, "pluginPath").map(|_| Self::Kept {
                    folder: locator.to_owned(),
                    id: id.as_str().to_owned(),
                    name: name.to_owned(),
                }),
            },
            "npm" => Some(Self::Npm(locator.to_owned())),
            "mcp-registry" => text(source, "serverName").map(|name| Self::Registry(name.to_owned())),
            _ => None,
        }
    }
}

impl Own {
    /// What the list it is on calls it; `None` for one that is on none.
    fn entry(&self) -> Option<&str> {
        text(&self.source, "entryName").filter(|_| text(&self.source, "kind") != Some("npm"))
    }

    fn is_of(&self, commit: &str) -> bool {
        text(&self.source, "commit") == Some(commit)
    }

    /// Whether the definition `made` is the one that is installed in all but the state of its place.
    fn is(&self, made: &Value) -> bool {
        let mut made = made.clone();
        (made["id"], made["source"]) = (self.key.id.as_str().into(), self.source.clone());
        PackageDefinition::read(&made).is_ok_and(|made| made.digest == self.manifest)
    }

    const fn newer(&self, version: String, wanted: Wanted) -> Newer {
        Newer { version, than: self.manifest, wanted, unseen: None }
    }

    /// How it stands beside what is `made` of its place now.
    fn beside(&self, made: &Arc<ConvertedLocal>) -> Stand {
        let definition = &made.plugin.definition;
        if self.is(definition) {
            return Stand::Current;
        }
        let source = &definition["source"];
        let state = text(source, "commit").or_else(|| text(definition, "treeDigest")?.strip_prefix("sha256:"));
        let version = text(source, "version").map(str::to_owned).or(state.map(beginning));
        Stand::Newer(self.newer(version.unwrap_or_default(), Wanted::Made(Arc::clone(made))))
    }

    /// The same beside what `market` has, or which one of that is still to be read.
    fn in_market(&self, market: &Arc<Market>) -> Result<Stand, usize> {
        let at = |is_it: &dyn Fn(&(market::Entry, market::Place)) -> bool| market.entries.iter().position(is_it);
        let at = match self.entry() {
            Some(name) => at(&|(entry, _)| entry.name == name),
            // It is the repository itself, whether that is on its own list or not.
            None => at(&|(_, place)| *place == market::Place::Folder(String::new()))
                .or(market.itself.as_ref().map(|_| market.entries.len())),
        };
        let Some(at) = at else { return Ok(Stand::Gone) };
        let Some((entry, place)) = market.entries.get(at) else { return Err(at) };
        match place {
            // The list alone says that it is the same.
            market::Place::Git(place) if entry.fields.is_none() && self.is_of(&place.reference) => Ok(Stand::Current),
            market::Place::Npm { version: Some(version), .. } if entry.fields.is_none() && self.is_of(version) => {
                Ok(Stand::Current)
            }
            // Only its command knows what it has, and that runs once the user wants it. That a folder of this computer has
            // the list says nothing of what the command finds.
            market::Place::Command { command, .. } => Ok(match text(&market.captured.source, "commit") {
                Some(commit) if !self.is_of(commit) => {
                    let is_known = text(&self.source, "command") == Some(command);
                    let unseen = (!is_known).then(|| Unseen { command: command.clone(), place: market.locator() });
                    let wanted = Wanted::Listed(Arc::clone(market), at);
                    Stand::Newer(Newer { unseen, ..self.newer(beginning(commit), wanted) })
                }
                _ => Stand::Current,
            }),
            _ => Err(at),
        }
    }
}

impl Ask {
    pub fn answer(self, ports: &dyn SourcePorts) -> Answered {
        let now = self.read(ports);
        let Self { check, place, of } = self;
        // It is the one itself: chosen from its list, or by what the other tool calls it.
        let is_itself = matches!(place, Place::Listed(..) | Place::Kept { .. });
        let (mut stands, mut more) = (Vec::new(), Vec::new());
        for own in of {
            let stand = match &now {
                Err(why) => why.clone().into(),
                Ok(Now::Release(hit)) => match hit.found.version.as_deref() {
                    Some(version) if text(&own.source, "version") == Some(version) => Stand::Current,
                    version => {
                        Stand::Newer(own.newer(version.unwrap_or_default().to_owned(), Wanted::Hit(Arc::clone(hit))))
                    }
                },
                // There is no list any more.
                Ok(Now::Plugin(_)) if !is_itself && own.entry().is_some() => Stand::Gone,
                Ok(Now::Plugin(made)) => own.beside(made),
                Ok(Now::Market(market)) => match own.in_market(market) {
                    Ok(stand) => stand,
                    Err(at) => {
                        more.push(Self { check, place: Place::Listed(Arc::clone(market), at), of: vec![own] });
                        continue;
                    }
                },
            };
            stands.push((own.key, stand));
        }
        Answered { check, stands, more }
    }

    /// Nobody could ask, or came to say what was answered.
    pub fn lost(self) -> Answered {
        let stands = self.of.into_iter().map(|own| (own.key, Stand::Unreached)).collect();
        Answered { check: self.check, stands, more: Vec::new() }
    }

    fn read(&self, ports: &dyn SourcePorts) -> Result<Now, SourceRefusal> {
        let reader = Reader::within(TIME, ports);
        let release = |hit: Option<Hit>, name: &String| {
            let hit = hit.filter(|hit| hit.found.name == *name).ok_or(SourceRefusal::Unreadable);
            hit.map(|hit| Now::Release(Arc::new(hit)))
        };
        let found = match &self.place {
            Place::Npm(package) => {
                return release(Hit::of_npm(&reader.read_json(&on_npm(package, None))?), package);
            }
            Place::Registry(name) => {
                return release(Hit::of_registry(&reader.read_json(&page_of(name, "latest"))?), name);
            }
            Place::Folder(folder) => Found::in_folder(folder, ports)?,
            Place::Kept { folder, id, name } => Found::kept_in(folder, id, name, ports)?,
            Place::Listed(market, at) => market.take(*at, ports)?,
            Place::Address(address) => match official(address) {
                Some(ecosystem) => {
                    let list = Market::official(ecosystem, &reader)?;
                    let says_all = !self.of.iter().any(|own| list.is_own(own.entry()));
                    return Ok(Now::Market(Arc::new(if says_all { list } else { list.unpacked(ports)? })));
                }
                None => Found::at(address, ports)?,
            },
        };
        Ok(match found {
            Found::Plugin(plugin) => Now::Plugin(Arc::new(plugin.made)),
            Found::Market(market) => Now::Market(Arc::from(market)),
        })
    }
}

/// The ecosystem whose official marketplace is at `address`. Of most plugins its list alone says which state they are in,
/// and all of it is tens of megabytes. A folder of it that somebody named is looked at like any other.
fn official(address: &Address) -> Option<Ecosystem> {
    let Address::GitHub(place) = address else { return None };
    let of = OFFICIAL.into_iter().find(|(_, repository)| *repository == place.repository);
    of.filter(|_| place.reference == "HEAD" && place.folder.is_empty()).map(|(ecosystem, _)| ecosystem)
}

impl Market {
    /// Whether what it calls `name` is in its own repository, or known by the state of that.
    fn is_own(&self, name: Option<&str>) -> bool {
        let is_it = |place: &market::Place| matches!(place, market::Place::Folder(_) | market::Place::Command { .. });
        name.is_none_or(|name| self.entries.iter().any(|(entry, place)| entry.name == name && is_it(place)))
    }
}

/// A check that is on its way.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Check {
    number: Asked,
    /// What it is about, and whether that is one the user pointed at.
    about: Vec<PackageKey>,
    is_of_one: bool,
    /// How many of them came from the catalogue, and whether that has not answered.
    listed: usize,
    awaits_catalog: bool,
    /// Whether anybody else was asked, and how many of them have not answered.
    asks_others: bool,
    left: usize,
    newer: usize,
    unreached: usize,
    gone: usize,
}

/// What a window knows of what is newer, and what it wants of that.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Updates {
    found: HashMap<PackageKey, Newer>,
    check: Option<Check>,
    /// What is to be brought up to date, one after the other.
    due: VecDeque<Due>,
    /// What the user is asked about before its command runs.
    asks: Option<(PackageKey, Newer)>,
}

impl Updates {
    /// Begins the check `number` of what is `here`, or of `only` that one. Returns whether the catalogue is asked, and who
    /// else is; `None` while there is one on its way.
    pub fn begin<'a>(
        &mut self,
        number: Asked,
        here: impl Iterator<Item = Here<'a>>,
        only: Option<&PackageKey>,
    ) -> Option<(bool, Vec<Ask>)> {
        if self.check.is_some() {
            return None;
        }
        let here: Vec<_> = here.filter(|one| only.is_none_or(|only| one.key == only)).collect();
        let mut asks = Vec::<Ask>::new();
        for Here { key, manifest, facts, .. } in here.iter().filter(|one| !one.is_from_catalog) {
            let source = &facts.provenance.source;
            let Some(place) = Place::of(source, &key.id) else { continue };
            let own = Own { key: (*key).clone(), manifest: **manifest, source: source.clone() };
            match asks.iter_mut().find(|ask| ask.place == place) {
                Some(ask) => ask.of.push(own),
                None => asks.push(Ask { check: number, place, of: vec![own] }),
            }
        }
        let listed = here.iter().filter(|one| one.is_from_catalog).count();
        let awaits_catalog = only.is_none() || listed > 0;
        self.check = Some(Check {
            number,
            about: here.iter().map(|one| one.key.clone()).collect(),
            is_of_one: only.is_some(),
            listed,
            awaits_catalog,
            asks_others: !asks.is_empty(),
            left: asks.len(),
            newer: 0,
            unreached: 0,
            gone: 0,
        });
        Some((awaits_catalog, asks))
    }

    /// What it came to once everybody has answered, which is said once.
    pub fn over(&mut self) -> Option<Checked> {
        let check = self.check.take_if(|check| check.left == 0 && !check.awaits_catalog)?;
        Some(match (check.newer, check.unreached, check.gone) {
            (0, 0, 0) => Checked::Current,
            (0, 0, gone) => Checked::Gone(gone),
            (0, unreached, _) => Checked::Unreached(unreached),
            (newer, ..) => Checked::Newer(newer),
        })
    }

    /// A place answered. Returns who is to be asked now that this is known.
    pub fn answered(&mut self, Answered { check: number, stands, more }: Answered) -> Vec<Ask> {
        let Some(check) = self.check.as_mut().filter(|check| check.number == number) else { return Vec::new() };
        check.left = (check.left + more.len()).saturating_sub(1);
        for (key, stand) in stands {
            self.found.remove(&key);
            match stand {
                Stand::Current => {}
                Stand::Unreached => check.unreached += 1,
                Stand::Gone => check.gone += 1,
                Stand::Newer(newer) => {
                    check.newer += 1;
                    self.found.insert(key, newer);
                }
            }
        }
        more
    }

    /// The catalogue answered, and this is how what is `here` stands since.
    pub fn catalog_answered<'a>(&mut self, here: impl Iterator<Item = Here<'a>>) {
        let Some(check) = self.check.as_mut().filter(|check| check.awaits_catalog) else { return };
        check.awaits_catalog = false;
        for one in here.filter(|one| check.about.contains(one.key)) {
            check.newer += usize::from(one.offered.is_some());
            check.gone += usize::from(one.is_withdrawn && one.offered.is_none());
        }
    }

    /// Whoever asked the catalogue is done, and may have had no answer that holds. Where nobody else was asked that is all
    /// there is to say.
    pub fn catalog_asked(&mut self) {
        let Some(check) = self.check.as_mut().filter(|check| check.awaits_catalog) else { return };
        check.awaits_catalog = false;
        check.unreached += check.listed;
        if !check.asks_others {
            self.check = None;
        }
    }

    /// Whether a check asks somebody beside the catalogue. What it came to is said for all together.
    pub fn asks_others(&self) -> bool {
        self.check.as_ref().is_some_and(|check| check.asks_others)
    }

    pub const fn is_checking(&self) -> bool {
        self.check.is_some()
    }

    /// Whether it is this one alone that is looked for.
    pub fn checks(&self, key: &PackageKey) -> bool {
        self.check.as_ref().is_some_and(|check| check.is_of_one && check.about.contains(key))
    }

    /// What was found that is newer than the definition `manifest` of the package `key`.
    pub fn version(&self, key: &PackageKey, manifest: &Sha256Digest) -> Option<&str> {
        self.found.get(key).filter(|newer| newer.than == *manifest).map(|newer| newer.version.as_str())
    }

    /// What is newer than the package `key`, to be fetched right away. Where a command finds it that nobody was shown, the
    /// user is asked about that first.
    pub fn wanted(&mut self, key: &PackageKey) -> Option<Wanted> {
        let newer = self.found.get(key)?;
        if newer.unseen.is_some() {
            self.asks = Some((key.clone(), newer.clone()));
            return None;
        }
        Some(newer.wanted.clone())
    }

    /// The command the user is asked about, and the package it is for.
    pub fn asks(&self) -> Option<(&PackageKey, &Unseen)> {
        let (key, newer) = self.asks.as_ref()?;
        Some((key, newer.unseen.as_ref()?))
    }

    /// They agreed to that of the package `key`, if it is what they were asked about. What they were shown is what there
    /// is of it from then on, whatever was found meanwhile.
    pub fn agree(&mut self, key: &PackageKey) -> bool {
        let agreed = self.asks.take_if(|(own, _)| own == key);
        let is_agreed = agreed.is_some();
        self.found.extend(agreed.map(|(key, newer)| (key, Newer { unseen: None, ..newer })));
        is_agreed
    }

    /// They did not, if they were asked at all.
    pub fn decline(&mut self) -> bool {
        self.asks.take().is_some()
    }

    /// What `one` is to be brought up to as things stand.
    fn due(&self, one: &Here<'_>) -> Option<Due> {
        let found = || self.found.get(one.key).filter(|newer| newer.than == *one.manifest).cloned().map(To::Found);
        let to = one.offered.map(|version| To::Listed(version.to_owned())).or_else(found)?;
        Some(Due { key: one.key.clone(), than: *one.manifest, to })
    }

    /// The user wants all of `keys` up to date, as they stand `here`.
    pub fn want<'a>(&mut self, keys: impl IntoIterator<Item = PackageKey>, here: impl Iterator<Item = Here<'a>>) {
        let now: Vec<_> = here.filter_map(|one| self.due(&one)).collect();
        self.due = keys.into_iter().filter_map(|key| now.iter().find(|due| due.key == key).cloned()).collect();
    }

    /// Whether the package `key` waits for its turn.
    pub fn is_due(&self, key: &PackageKey) -> bool {
        self.due.iter().any(|due| due.key == *key)
    }

    /// The next of them, for once the one before is done with. One that stands otherwise `here` by now is left to the user,
    /// who wanted something else.
    pub fn next<'a>(&mut self, here: impl Iterator<Item = Here<'a>>) -> Option<PackageKey> {
        if self.due.is_empty() {
            return None;
        }
        let now: Vec<_> = here.filter_map(|one| self.due(&one)).collect();
        std::iter::from_fn(|| self.due.pop_front()).find(|due| now.contains(due)).map(|due| due.key)
    }

    /// Whoever wanted something is gone: nothing begins any more for them.
    pub fn call_off(&mut self) {
        (self.due, self.asks) = (VecDeque::new(), None);
    }

    /// The same once what was on its way came to nothing.
    pub fn come_back(self) -> Self {
        Self { found: self.found, ..Self::default() }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
