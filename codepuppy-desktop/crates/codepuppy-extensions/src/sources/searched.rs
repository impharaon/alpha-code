//! What the assistant is told of a search, and what is kept of it: whoever makes an extension of their own has to know that
//! nobody has one yet (`decorate`, `searchedSources` and `allPluginSourcesSucceeded` of
//! `packages/ui-mac/src/main/plugin-sources.ts`).

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use codepuppy_contracts::entities::PackageId;

use super::Kept;
use super::search::{Outside, Search};
use crate::assistant::Found;
use crate::catalog::CatalogPackage;
use crate::facts::PackageFacts;
use crate::own_plugin::DraftRefusal;
use crate::provenance::SourceKind;

/// A package that is installed where the assistant works.
#[derive(Clone, Copy, Debug)]
pub struct Installed<'a> {
    pub id: &'a PackageId,
    pub facts: &'a PackageFacts,
    pub is_on: bool,
}

/// One that was found, with what is known of it here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub found: Found,
    /// What it is installed as, and whether that is on.
    pub installed: Option<(PackageId, bool)>,
    /// The id of the one before it that is the same.
    pub same_as: Option<String>,
}

/// Those `of_catalog`, which lists `packages`, and those `search` found, with what of `installed` each of them is.
///
/// The released client fetched every one that is called as another is, to see whether it is the same. Here that shows
/// where a source says enough of it: a server of the registry by what it runs, the others by where they are.
pub fn candidates(
    of_catalog: Vec<Found>,
    packages: &[Arc<CatalogPackage>],
    search: &Search,
    installed: &[Installed<'_>],
) -> Vec<Candidate> {
    let is_there = |is_it: &dyn Fn(&Installed<'_>) -> bool| {
        let mut own = installed.iter().filter(|package| is_it(package));
        let first = own.next()?;
        Some((first.id.clone(), first.is_on || own.any(|package| package.is_on)))
    };
    let facts = |id: &PackageId| packages.iter().find(|package| package.definition.id == *id).map(|own| &own.facts);
    let listed: Vec<_> = of_catalog.iter().map(|found| (found.id.clone(), facts(&found.package))).collect();
    let mut before: BTreeMap<PackageId, String> = BTreeMap::new();
    let mut all: Vec<Candidate> = Vec::with_capacity(of_catalog.len());
    all.extend(of_catalog.into_iter().map(|found| Candidate {
        installed: is_there(&|own| *own.id == found.package),
        found,
        same_as: None,
    }));
    for hit in search.hits() {
        let is_listed = |(_, facts): &&(String, Option<&PackageFacts>)| {
            hit.facts.as_ref().zip(*facts).is_some_and(|(own, listed)| own.provenance.is_all_in(listed))
        };
        let same = listed.iter().find(is_listed).map(|(id, _)| id).or_else(|| before.get(&hit.found.package));
        all.push(Candidate {
            same_as: same.cloned(),
            installed: is_there(&|own| hit.is_of(own.id, own.facts)),
            found: hit.found.clone(),
        });
        before.entry(hit.found.package.clone()).or_insert_with(|| hit.found.id.clone());
    }
    all
}

/// What a source said when somebody looked for some words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceSaid {
    /// Nobody asked it.
    NotAsked,
    /// It did not say everything it has. What it has is not known then: that is something else than nothing.
    NotAnswered,
    /// It said everything it has, and so much of it fits.
    Answered(usize),
}

/// Which of the five sources were asked for some words, and which of them answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchedSources {
    words: String,
    said: [(SourceKind, SourceSaid); 5],
}

impl SearchedSources {
    /// What `search` came to outside the catalogue. In that so much fits as `in_catalog` says, which is `None` where there
    /// was none to look in.
    pub fn of(search: &Search, in_catalog: Option<usize>) -> Self {
        let outside = |from: Outside| {
            let said = search.told().find(|told| told.from == from).map_or(SourceSaid::NotAsked, |told| {
                if told.is_whole() { SourceSaid::Answered(told.found) } else { SourceSaid::NotAnswered }
            });
            (from.kind(), said)
        };
        let [claude, codex, npm, registry] = Outside::ALL.map(outside);
        let catalog = in_catalog.map_or(SourceSaid::NotAnswered, SourceSaid::Answered);
        Self { words: search.words().to_owned(), said: [(SourceKind::Catalog, catalog), claude, codex, npm, registry] }
    }

    /// What was looked for.
    pub fn words(&self) -> &str {
        &self.words
    }

    /// What each of the five said, in the order they are shown.
    pub const fn said(&self) -> &[(SourceKind, SourceSaid)] {
        &self.said
    }

    /// Whether all five of them were asked and every one answered. Only then is something that was not found not there.
    pub fn were_all_searched(&self) -> bool {
        self.said.iter().all(|(_, said)| matches!(said, SourceSaid::Answered(_)))
    }
}

/// How many searches are remembered beside those a card rests on. The oldest is forgotten first.
pub const REMEMBERED: usize = 256;

/// Those of the assistant, by name, or what was read for it. The card of an install rests on one of them, and has it for
/// as long as it waits for the user.
pub(super) type Remembered<T> = VecDeque<(String, Arc<T>)>;

/// Forgets the oldest of `all` that no card rests on, until there are fewer than `most` of these.
pub(super) fn make_room<T>(all: &mut Remembered<T>, most: usize) {
    let is_free = |(_, one): &(String, Arc<T>)| Arc::strong_count(one) == 1;
    while all.iter().filter(|one| is_free(one)).count() >= most
        && let Some(oldest) = all.iter().position(is_free)
    {
        all.remove(oldest);
    }
}

/// What is kept of the sources for as long as the app runs.
#[derive(Debug, Default)]
pub struct Searches {
    pub kept: Kept,
    of_assistant: Remembered<SearchedSources>,
}

impl Searches {
    /// The assistant knows what it looked for as `search`.
    pub fn keep(&mut self, search: String, searched: SearchedSources) {
        make_room(&mut self.of_assistant, REMEMBERED);
        self.of_assistant.push_back((search, Arc::new(searched)));
    }

    /// What came of the one that is called `search`. `None` where nobody looked for anything under that name.
    pub fn of(&self, search: &str) -> Option<&Arc<SearchedSources>> {
        self.of_assistant.iter().find(|(known, _)| known == search).map(|(_, searched)| searched)
    }

    /// Whether the assistant may make a plugin for the user after the one that is called `search`: what a source has that
    /// did not say so is not missing.
    pub fn check(&self, search: &str) -> Result<(), DraftRefusal> {
        let were_all = self.of(search).is_some_and(|searched| searched.were_all_searched());
        if were_all { Ok(()) } else { Err(DraftRefusal::NotSearched) }
    }
}
