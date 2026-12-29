//! What an install is of that a chat asks for: a package the catalogue lists, or a plugin the assistant made.

use std::collections::BTreeMap;
use std::sync::Arc;

use codepuppy_contracts::entities::PackageId;
use codepuppy_contracts::primitives::Redacted;
use serde_json::Value;

use super::ChatInstallFailure;
use crate::assistant::InstallPlan;
use crate::catalog_shelf::{CatalogShelf, Offer};
use crate::conversion::plugin::ReadJsonc;
use crate::definition::PackageDefinition;
use crate::facts::PackageFacts;
use crate::own_connector::OwnPackage;
use crate::own_plugin::{Draft, DraftRefusal, Made};
use crate::sources::searched::Searches;

/// What a chat asks to install.
#[derive(Clone, Debug, PartialEq)]
pub enum AskedInstall<'a> {
    /// The package of this id.
    Listed(&'a str),
    /// What the assistant made for the user, after the search of this name.
    Made { search: &'a str, draft: Draft },
}

/// Why nothing becomes of one, with what the log says of that.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoInstall {
    pub failure: ChatInstallFailure,
    pub detail: String,
}

impl From<DraftRefusal> for NoInstall {
    fn from(refusal: DraftRefusal) -> Self {
        Self { failure: refusal.into(), detail: refusal.to_string() }
    }
}

/// Where the files of a package come from.
#[derive(Clone)]
pub enum PackageSource {
    Catalog(Offer),
    /// From elsewhere: they are what it was converted to, and these are the keys that stood in it.
    Import(BTreeMap<String, Vec<u8>>, BTreeMap<String, Redacted<String>>),
}

/// A package a chat wants installed.
#[derive(Clone)]
pub struct ChatPackage {
    pub definition: Arc<PackageDefinition>,
    pub source: PackageSource,
}

impl From<Offer> for ChatPackage {
    fn from(offer: Offer) -> Self {
        Self { definition: Arc::new(offer.package.definition.clone()), source: PackageSource::Catalog(offer) }
    }
}

impl From<OwnPackage> for ChatPackage {
    fn from(OwnPackage { definition, files, secrets }: OwnPackage) -> Self {
        Self { definition: Arc::new(definition), source: PackageSource::Import(files, secrets) }
    }
}

impl ChatPackage {
    /// What the user is told of it before they agree to it, in `language`.
    pub fn plan(&self, language: &str) -> InstallPlan {
        match &self.source {
            PackageSource::Catalog(offer) => InstallPlan::of(&offer.package, language),
            PackageSource::Import(..) => InstallPlan::of_own(&self.definition, language),
        }
    }
}

impl AskedInstall<'_> {
    /// What it goes by as long as nobody knows its package.
    pub fn name(&self) -> String {
        match self {
            Self::Listed(id) => (*id).to_owned(),
            Self::Made { draft, .. } => draft.shown_name(),
        }
    }

    /// Whether it may be installed by now: what the assistant makes is for what no place had.
    pub fn is_due(&self, searches: &Searches) -> Result<(), NoInstall> {
        match self {
            Self::Listed(_) => Ok(()),
            Self::Made { search, .. } => Ok(searches.check(search)?),
        }
    }

    /// The package it is of now. What a plugin the assistant made goes by is asked as in [`Draft::package`]; one that the
    /// catalogue has as well is the catalogue's.
    pub fn package<'a>(
        &self,
        shelf: &CatalogShelf,
        others: impl IntoIterator<Item = (&'a PackageId, &'a PackageFacts)>,
        installed: impl FnOnce(&PackageId) -> Vec<Value>,
        read_jsonc: ReadJsonc<'_>,
    ) -> Result<ChatPackage, NoInstall> {
        let listed = |id: &str| {
            let detail = || String::from("the catalog does not offer this package");
            let offer = shelf.offer_in_chat(id).map_err(|failure| NoInstall { failure, detail: detail() })?;
            Ok(offer.into())
        };
        match self {
            Self::Listed(id) => listed(id),
            Self::Made { draft, .. } => match draft.package(shelf, others, installed, read_jsonc)? {
                Made::Listed(id) => listed(id.as_str()),
                Made::Own(own) => Ok((*own).into()),
            },
        }
    }
}
