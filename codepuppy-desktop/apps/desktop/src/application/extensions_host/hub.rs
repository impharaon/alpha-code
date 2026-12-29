//! What the engine's own tools are told of the packages: what is installed, what can be and what fits a search, and how
//! each is, with what it waits for and which part of it keeps it from working.

use std::slice;

use codepuppy_engine::sidecar_wire::{
    HubDiagnosticsRequest, ListedPackage, MissingKey, PackageAuthorizationReply, PackageAuthorizationRequest,
    PackageDiagnosis, PartDiagnosis, Readiness, SearchResult, SourcesSearchReply, SourcesSearchRequest,
};
use codepuppy_extensions::assistant::{Asked, Place};
use codepuppy_extensions::connection::missing_keys;
use codepuppy_extensions::sources::search::Search;
use codepuppy_extensions::sources::searched::{Installed, SearchedSources, candidates};
use codepuppy_extensions::wants::wants;

use super::*;

impl ExtensionsHost {
    /// What is installed and what can be, as the engine's own tools list it for `request`.
    pub fn hub_view(&self, request: &HubViewRequest, language: &str) -> HubViewReply {
        let view = self.view();
        let installed = view.packages.iter().map(|row| {
            let (name, description) = self.texts(&row.package, language);
            HubViewRow::installed(ListedPackage {
                key: &row.package.key,
                name,
                description,
                is_on: row.package.enabled,
                standing: &row.standing,
                is_here: row.package.counts_at(&request.directory),
                connectors: self.runtime_package(&row.package.key).map(RuntimePackage::connectors).unwrap_or_default(),
            })
        });
        let offered = view.catalog.iter().map(|offer| HubViewRow::offered(&offer.definition, language));
        let has_catalog = !self.shelf.packages().is_empty();
        HubViewReply::of(request, installed.collect(), offered, self.store.unavailable_error(), has_catalog)
    }

    /// The state and next actions of the packages that apply at `request.directory`.
    pub fn hub_status(&self, request: &HubStatusRequest, language: &str) -> HubStatusReply {
        if let Some(error) = self.store.unavailable_error() {
            return HubStatusReply::unread(error);
        }
        let asked = |row: &&PackageView| {
            let parts = row.package.components.iter().map(|part| (part.entry_id.as_str(), part.kind.word()));
            row.package.counts_at(&request.directory) && request.is_about(row.package.key.id.as_str(), parts)
        };
        let items = self.view().packages.iter().filter(asked).map(|row| self.status_of(row, language)).collect();
        HubStatusReply::Items { items }
    }

    fn status_of(&self, row: &PackageView, language: &str) -> HubStatusItem {
        let name = self.texts(&row.package, language).0;
        HubStatusItem::of(&row.package.key, name, &row.standing, !row.connectors.is_empty())
    }

    /// What fits what is looked for: in the catalog, and of what `outside` came to. It is kept as `search`.
    pub fn search_sources(
        &mut self,
        request: &SourcesSearchRequest,
        search: String,
        outside: &Search,
        language: &str,
    ) -> SourcesSearchReply {
        let catalog = Asked { place: Place::Catalog, found: self.shelf.search(&request.query, language) };
        self.searches.went_to(&search, slice::from_ref(&catalog));
        let in_catalog = catalog.found.as_ref().map(Vec::len);
        self.outside.keep(search.clone(), SearchedSources::of(outside, in_catalog));
        let here = self.committed.packages.iter().filter(|row| row.counts_at(&request.directory));
        let here = here.map(|row| Installed { id: &row.key.id, facts: &row.facts, is_on: row.enabled });
        let here: Vec<_> = here.collect();
        let candidates = candidates(catalog.found.unwrap_or_default(), self.shelf.packages(), outside, &here);
        let query = request.query.clone();
        SourcesSearchReply::Found { result: SearchResult::of(search, query, in_catalog, outside.told(), candidates) }
    }

    /// What the user has set of an installed package and what it still wants of them. What they typed is not in it, and
    /// neither is a key it does without.
    pub fn package_authorization(
        &self,
        request: &PackageAuthorizationRequest,
        language: &str,
    ) -> PackageAuthorizationReply {
        let rows = self.committed.packages.iter().filter(|row| row.key.id.as_str() == request.package_id);
        // One for all projects before those of single ones.
        let row = rows.min_by_key(|row| row.project_path.is_some());
        let Some((row, package)) = row.and_then(|row| Some((row, self.runtime_package(&row.key)?))) else {
            return PackageAuthorizationReply::failed(String::from("Package is not installed"));
        };
        let unmet = self.unmet(&row.key);
        let connectors = package.connectors().into_iter().filter_map(|connector| {
            let is_waiting = unmet.iter().any(|(own, needs)| *own == connector && needs.login.is_some())
                || self.works(&row.key, package, package.entry_of(&connector)?) == Some(Works::NeedsSignIn);
            Some((connector, is_waiting))
        });
        let rows = options_of(package, row.is_on(), self.committed.secrets.of(&row.key));
        let settings = settings(package.option_defs.as_ref(), &package.secrets).into_iter();
        let settings = settings.zip(rows).map(|(setting, row)| (setting, row.value != OptionValue::Unset));
        let wants = wants(connectors, settings, &package.secrets);
        PackageAuthorizationReply::of(package, &self.texts(row, language).0, wants)
    }

    /// How the packages are that count in the folder `request` names, or all of them, each with its parts.
    pub fn diagnosed(
        &self,
        request: &HubDiagnosticsRequest,
        language: &str,
        at: UtcTimestamp,
    ) -> Vec<PackageDiagnosis> {
        let counts =
            |row: &&PackageView| request.directory.as_deref().is_none_or(|directory| row.package.counts_at(directory));
        self.view().packages.iter().filter(counts).map(|row| self.diagnosis_of(row, language, at)).collect()
    }

    fn diagnosis_of(&self, row: &PackageView, language: &str, at: UtcTimestamp) -> PackageDiagnosis {
        let (key, package) = (&row.package.key, self.runtime_package(&row.package.key));
        let unmet = self.unmet(key);
        let secrets = package.map(|package| package.secrets.as_slice()).unwrap_or_default();
        let missing = |part: Option<&str>| MissingKey::all_of(missing_keys(&unmet, part, secrets));
        // Its publisher lists them for the package as a whole.
        let tools = row.package.facts.tools.len();
        let read = self.loads.read(key, self.present());
        let entries = package.into_iter().flat_map(|package| package.entries.iter().map(move |entry| (package, entry)));
        let parts = entries.filter_map(|(package, entry)| {
            let id = entry.id()?;
            let connector = row.connectors.iter().find(|connector| connector.entry_id == id);
            let own = || row.standing.of_part(read, self.works(key, package, entry));
            let standing = connector.map_or_else(own, |connector| connector.standing).if_on(entry.enabled);
            PartDiagnosis::of(entry, Readiness::of(&standing, missing(Some(id)), tools, connector.is_some()))
        });
        let readiness = Readiness::of(&row.standing, missing(None), tools, !row.connectors.is_empty());
        let (status, is_on) = (self.status_of(row, language), row.package.enabled);
        PackageDiagnosis::of(status, is_on, at.epoch_millis().unsigned_abs(), readiness, parts.collect())
    }
}
