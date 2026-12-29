//! The catalog payload (`codepuppy.plugin-catalog.v2`) behind a verified channel document: which
//! packages this app can install and where each one's files are.
//!
//! The rules are `decodePluginCatalogV2` of the kernel (`packages/codepuppy-kernel/src/plugin-catalog.ts`):
//! one malformed package refuses the catalog, while a package that needs a newer app is left out by
//! name without being interpreted.

use std::collections::BTreeSet;

use codepuppy_contracts::entities::PackageId;
use codepuppy_contracts::ports::MonotonicInstant;
use codepuppy_contracts::primitives::Sha256Digest;
use serde::Deserialize;
use serde_json::Value;

use crate::admission::InstallRefusal;
use crate::decoder::integer;
use crate::definition::PackageDefinition;
use crate::facts::PackageFacts;
use crate::package_validator::{KERNEL_REVISION, package_id_form};

const CATALOG_SCHEMA: &str = "codepuppy.plugin-catalog.v2";

/// Why a verified payload is not a catalog this app reads.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CatalogRefusal {
    #[error("the catalog payload does not have the published shape")]
    SchemaInvalid,
    #[error("the payload is not the catalog version its channel document names")]
    VersionMismatch,
    #[error("the catalog lists a package twice")]
    DuplicatePackage(PackageId),
    #[error("a catalog package cannot be read")]
    Package { id: PackageId, refusal: InstallRefusal },
}

/// Where a package's ZIP is and what it must be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PayloadRef {
    pub url: String,
    pub sha256: Sha256Digest,
    pub bytes: u64,
}

/// One package this app can install.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogPackage {
    pub definition: PackageDefinition,
    /// `None` for a package without files to fetch.
    pub payload: Option<PayloadRef>,
    /// What its definition tells of it and its parts.
    pub facts: PackageFacts,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginCatalog {
    pub version: String,
    /// Installable packages in catalog order.
    pub packages: Vec<CatalogPackage>,
    /// Packages written for a newer app.
    pub needs_newer_app: Vec<PackageId>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct CatalogWire {
    schema: String,
    version: String,
    generated_at: String,
    kernel_revision: Value,
    packages: Vec<EnvelopeWire>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct EnvelopeWire {
    id: PackageId,
    min_kernel_revision: Value,
    manifest: Value,
    #[serde(default)]
    payload_url: Option<String>,
    #[serde(default)]
    payload_sha256: Option<String>,
    #[serde(default)]
    payload_bytes: Option<Value>,
}

/// A kernel revision: a whole number from 1 that JavaScript holds exactly.
fn revision(value: &Value) -> Option<u64> {
    integer(Some(value)).and_then(|number| u64::try_from(number).ok()).filter(|number| *number > 0)
}

impl PluginCatalog {
    /// Reads the payload of a verified set, which must be the catalog `version` its channel names.
    pub fn read(payload: &[u8], version: &str) -> Result<Self, CatalogRefusal> {
        let wire: CatalogWire = serde_json::from_slice(payload).map_err(|_| CatalogRefusal::SchemaInvalid)?;
        if wire.schema != CATALOG_SCHEMA || wire.generated_at.is_empty() || revision(&wire.kernel_revision).is_none() {
            return Err(CatalogRefusal::SchemaInvalid);
        }
        if wire.version != version {
            return Err(CatalogRefusal::VersionMismatch);
        }
        let mut catalog = Self { version: wire.version, ..Self::default() };
        let mut seen = BTreeSet::new();
        for envelope in wire.packages {
            let Some(needed) = revision(&envelope.min_kernel_revision) else {
                return Err(CatalogRefusal::SchemaInvalid);
            };
            if !package_id_form(envelope.id.as_str()) {
                return Err(CatalogRefusal::SchemaInvalid);
            }
            if !seen.insert(envelope.id.clone()) {
                return Err(CatalogRefusal::DuplicatePackage(envelope.id));
            }
            if needed > u64::from(KERNEL_REVISION) {
                catalog.needs_newer_app.push(envelope.id);
                continue;
            }
            let id = envelope.id.clone();
            catalog
                .packages
                .push(package(envelope, needed).map_err(|refusal| CatalogRefusal::Package { id, refusal })?);
        }
        Ok(catalog)
    }
}

fn package(envelope: EnvelopeWire, needed: u64) -> Result<CatalogPackage, InstallRefusal> {
    let unreadable = InstallRefusal::Unreadable;
    let definition = PackageDefinition::read(&envelope.manifest)?;
    if definition.id != envelope.id {
        return Err(InstallRefusal::Contradicts("packageId"));
    }
    let required = envelope.manifest.pointer("/requires/kernelRevision").and_then(revision);
    if required.is_none_or(|required| required > needed) {
        return Err(InstallRefusal::Contradicts("minKernelRevision"));
    }
    let payload = match (envelope.payload_url, envelope.payload_sha256, envelope.payload_bytes) {
        (None, None, None) => None,
        (Some(url), Some(sha256), Some(bytes)) if !url.is_empty() => Some(PayloadRef {
            url,
            sha256: Sha256Digest::parse_prefixed(&sha256).map_err(|_| unreadable("payloadSha256"))?,
            bytes: integer(Some(&bytes))
                .and_then(|bytes| u64::try_from(bytes).ok())
                .ok_or_else(|| unreadable("payloadBytes"))?,
        }),
        _ => return Err(unreadable("payload")),
    };
    Ok(CatalogPackage { definition, payload, facts: PackageFacts::of(&envelope.manifest) })
}

/// How long a verified catalog check remains fresh for an open Customization Center (10 minutes).
pub const CATALOG_KEPT_NANOS: u64 = 10 * 60 * 1_000_000_000;

/// Reading state of the remote catalog as judged from cached shelf availability and last check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatalogReadingState {
    Known,
    Loading,
    Failed,
}

/// When the published catalog is asked again without anybody pressing for it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CatalogFreshness {
    last: Option<(MonotonicInstant, bool)>,
    /// It is being asked without anybody having pressed for it.
    is_asked: bool,
    /// A window shows the page.
    is_open: bool,
}

impl CatalogFreshness {
    /// Whether a window shows the page now. Returns whether the user has just come to it.
    pub const fn opens(&mut self, is_open: bool) -> bool {
        !std::mem::replace(&mut self.is_open, is_open) && is_open
    }

    /// It is asked now, and nobody pressed for that.
    pub const fn begin(&mut self) {
        self.is_asked = true;
    }

    /// Whether it is being asked without anybody having pressed for it.
    pub const fn is_asked(&self) -> bool {
        self.is_asked
    }

    /// What was asked without a press came to an answer that holds, or to none.
    pub const fn read(&mut self, at: MonotonicInstant, is_good: bool) {
        self.is_asked = false;
        self.record(at, is_good);
    }

    pub const fn record(&mut self, at: MonotonicInstant, is_good: bool) {
        self.last = Some((at, is_good));
    }

    pub fn reset(&mut self) {
        self.last = None;
    }

    /// Whether the catalog is to be asked now. Every run asks once, whatever page is open: what was taken back while the
    /// application was closed is known from then on. Later it is asked for whoever comes to see it (`is_opened`), when
    /// the last answer did not hold or is older than [`CATALOG_KEPT_NANOS`], and not for a page that stays open.
    pub fn is_due(&self, is_opened: bool, now: MonotonicInstant) -> bool {
        match self.last {
            None => true,
            Some((at, is_good)) => is_opened && (!is_good || now.saturating_elapsed_since(at) > CATALOG_KEPT_NANOS),
        }
    }

    /// Reading state shown while the catalog is absent or present.
    pub const fn reading(&self, has_shelf: bool) -> CatalogReadingState {
        match (has_shelf, self.last) {
            (true, _) => CatalogReadingState::Known,
            (false, None | Some((_, true))) => CatalogReadingState::Loading,
            (false, Some((_, false))) => CatalogReadingState::Failed,
        }
    }
}

/// Summary verdict after a manual catalog refresh for the active scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatalogSummary {
    UpToDate,
    NotListed(usize),
    UpdatesFound(usize),
}

impl CatalogSummary {
    /// Prefers reporting available updates over withdrawn listings; up-to-date when neither applies.
    pub const fn of(updates: usize, withdrawn: usize) -> Self {
        match (updates, withdrawn) {
            (0, 0) => Self::UpToDate,
            (0, gone) => Self::NotListed(gone),
            (newer, _) => Self::UpdatesFound(newer),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
