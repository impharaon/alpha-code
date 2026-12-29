//! What the catalog offers that was verified last (writer `mcp-governance`): which packages, whether one is denied or
//! is newer than what is installed, and whether what an install was begun from still holds. The documents and their
//! signatures are in [`crate::catalog_trust`], what a payload lists is in [`crate::catalog`].

use std::collections::BTreeSet;
use std::sync::Arc;

use codepuppy_contracts::entities::{ContentDigest, PackageId};
use codepuppy_contracts::primitives::{Sha256Digest, UtcTimestamp};

use crate::assistant::{self, Found};
use crate::catalog::{CatalogPackage, CatalogRefusal, PluginCatalog};
use crate::catalog_trust::{CatalogTrustState, CoherentCatalogSet, SignatureVerifierPort, TrustRoot, version_less};
use crate::chat_install::ChatInstallFailure;
use crate::definition::PackageDefinition;
use crate::facts::PackageFacts;
use crate::kept_catalog::KeptCatalog;
use crate::preinstalled;

/// A package a verified catalog offers, with the publication that vouches for it.
#[derive(Clone)]
pub struct Offer {
    pub package: Arc<CatalogPackage>,
    pub set: Arc<CoherentCatalogSet>,
}

/// The catalog that was verified last. The trust in it outlives a failed refresh.
#[derive(Default)]
pub struct CatalogShelf {
    trust: Option<CatalogTrustState>,
    /// The publication that holds, with what it lists.
    held: Option<(Arc<CoherentCatalogSet>, Vec<Arc<CatalogPackage>>)>,
    /// What takes the place of the app's own packages waits for the end of the engines.
    own_wait: bool,
}

/// Whether `trust` no longer holds for the publication `set`, which it held for once.
fn takes_back(
    trust: &CatalogTrustState,
    set: &CoherentCatalogSet,
    now: UtcTimestamp,
    verifier: &dyn SignatureVerifierPort,
) -> bool {
    trust.committed_trust().is_some() && trust.vouches_for(set, now, verifier).is_err()
}

impl CatalogShelf {
    /// One that goes by `roots`. The default goes by none and never offers anything.
    pub const fn new(roots: Vec<TrustRoot>) -> Self {
        Self { trust: Some(CatalogTrustState::new(roots)), held: None, own_wait: false }
    }

    /// What a refresh goes on from.
    pub const fn trust(&self) -> Option<&CatalogTrustState> {
        self.trust.as_ref()
    }

    pub const fn has_catalog(&self) -> bool {
        self.held.is_some()
    }

    /// All that is listed, what is denied among it.
    pub fn packages(&self) -> &[Arc<CatalogPackage>] {
        self.held.as_ref().map_or(&[], |(_, packages)| packages)
    }

    pub fn offer(&self, id: &str) -> Option<Offer> {
        let (set, packages) = self.held.as_ref()?;
        let package = packages.iter().find(|package| package.definition.id.as_str() == id)?;
        Some(Offer { package: Arc::clone(package), set: Arc::clone(set) })
    }

    /// The package that is the same extension as `found`, which is from elsewhere, and has all that has. It can be
    /// installed.
    pub fn stands_for(&self, found: &PackageFacts) -> Option<&PackageId> {
        let is_it = |package: &&Arc<CatalogPackage>| {
            found.provenance.is_all_in(&package.facts) && self.is_installable(&package.definition)
        };
        self.packages().iter().find(is_it).map(|package| &package.definition.id)
    }

    /// Whether what is listed as `definition` can be installed: it is not denied, and it has no name that this
    /// application uses itself.
    fn is_installable(&self, definition: &PackageDefinition) -> bool {
        !self.is_denied(definition) && definition.check_names().is_ok()
    }

    /// The package `id` for whoever asks for it in a chat, or why nobody can say what an install of it would be of.
    pub fn offer_in_chat(&self, id: &str) -> Result<Offer, ChatInstallFailure> {
        if !self.has_catalog() {
            return Err(ChatInstallFailure::SourceUnreachable);
        }
        let offer = self.offer(id).filter(|offer| self.is_installable(&offer.package.definition));
        offer.ok_or(ChatInstallFailure::UnknownId)
    }

    /// Those that can be installed and fit `query`, in `language`, the best first. `None` where there is no catalog to
    /// look in, which is not that nothing fits.
    pub fn search(&self, query: &str, language: &str) -> Option<Vec<Found>> {
        let listed = self.packages().iter().filter(|package| self.is_installable(&package.definition));
        self.has_catalog().then(|| assistant::search(listed, query, language))
    }

    /// Offers what was `kept` of an earlier refresh. `seen` says how far a document had gone by then: a publication
    /// that is older or does not hold leaves everything as it is, as the refresh brings another, and so does one of
    /// which that cannot be read, until it can.
    pub fn take_up<E>(
        &mut self,
        kept: &KeptCatalog,
        seen: impl Fn(&str) -> Result<Option<u64>, E>,
        now: UtcTimestamp,
        verifier: &dyn SignatureVerifierPort,
    ) {
        let Some(mut trust) = self.trust.clone() else { return };
        let Ok(set) = trust.restore(&kept.publication, kept.anchor.as_ref(), now, verifier) else { return };
        let documents = [
            ("trust", trust.committed_trust().map(|held| held.document.sequence)),
            ("advisories", trust.committed_advisories().map(|held| held.document.sequence)),
            ("snapshot", Some(set.snapshot.sequence)),
            ("channel:stable", Some(set.metadata.sequence)),
        ];
        let is_latest = documents.into_iter().all(|(document, own)| seen(document).is_ok_and(|seen| seen <= own));
        if is_latest && self.fill(set).is_ok() {
            self.trust = Some(trust);
        }
    }

    /// The trust went on to `trust`, whether or not the publication that brought it holds. What it takes back is not
    /// offered any more.
    pub fn follow(&mut self, trust: CatalogTrustState, now: UtcTimestamp, verifier: &dyn SignatureVerifierPort) {
        self.held.take_if(|(set, _)| takes_back(&trust, set, now, verifier));
        self.trust = Some(trust);
    }

    /// Offers what the verified `set` lists. One that cannot be read leaves what was offered before.
    pub fn fill(&mut self, set: CoherentCatalogSet) -> Result<(), CatalogRefusal> {
        let catalog = PluginCatalog::read(&set.payload.body, &set.metadata.target.catalog_version)?;
        self.held = Some((Arc::new(set), catalog.packages.into_iter().map(Arc::new).collect()));
        Ok(())
    }

    /// Whether the install of `definition` that was begun from `set` may not go on: the trust in that publication was
    /// taken back meanwhile, and none that holds offers the very same.
    pub fn is_taken_back(
        &self,
        definition: &PackageDefinition,
        set: &CoherentCatalogSet,
        now: UtcTimestamp,
        verifier: &dyn SignatureVerifierPort,
    ) -> bool {
        !self.packages().iter().any(|package| package.definition.digest == definition.digest)
            && self.trust.as_ref().is_some_and(|trust| takes_back(trust, set, now, verifier))
    }

    /// Whether the catalog denies the package.
    pub fn is_denied(&self, definition: &PackageDefinition) -> bool {
        self.denies(&definition.id, &definition.content, &definition.file_digests())
    }

    /// Whether it denies this `content` of the package `id`, whose files have the digests `files`.
    pub(crate) fn denies(&self, id: &PackageId, content: &ContentDigest, files: &[Sha256Digest]) -> bool {
        let advisories = self.trust.as_ref().and_then(CatalogTrustState::committed_advisories);
        advisories.is_some_and(|held| held.document.denying_package(id, content, files).is_some())
    }

    /// The version it has of the package `id` when that is newer than the `installed` one.
    pub fn update_of(&self, id: &PackageId, installed: &str) -> Option<String> {
        let definition = &self.offer(id.as_str())?.package.definition;
        let is_newer = version_less(installed, &definition.version) && !self.is_denied(definition);
        is_newer.then(|| definition.version.clone())
    }

    /// What takes the place of the package `id`, which came with the app and is `installed` in this version, by itself:
    /// a newer one that can be installed and [asks the user nothing](preinstalled::asks_nothing) beyond the keys they
    /// have `given` it.
    pub fn own_update(&self, id: &PackageId, installed: &str, given: &BTreeSet<&str>) -> Option<Offer> {
        self.offer(id.as_str()).filter(|offer| {
            let definition = &offer.package.definition;
            version_less(installed, &definition.version)
                && self.is_installable(definition)
                && preinstalled::asks_nothing(definition, given)
        })
    }

    /// Whether [what nobody pressed for](Self::own_update) may come now. An engine keeps what it began with: where one
    /// `is_there`, also one that only starts or has still to end, it waits until none is.
    pub const fn own_may_come(&mut self, is_there: bool) -> bool {
        self.own_wait |= is_there;
        !is_there
    }

    /// Whether some of that waited and no engine `is_there` any more. Says so once.
    pub const fn own_goes_on(&mut self, is_there: bool) -> bool {
        !is_there && std::mem::replace(&mut self.own_wait, false)
    }

    /// Whether the package `id`, which came from the catalog, is offered no more, in any version. Before there is a
    /// catalog nobody knows.
    pub fn is_withdrawn(&self, id: &PackageId) -> bool {
        self.has_catalog() && self.offer(id.as_str()).is_none_or(|offer| self.is_denied(&offer.package.definition))
    }
}
