//! Package and connector runtime state (writers `mcp-governance`, `packages-ledger`).
//!
//! One pure projection decides each package's effective [`PackageRuntimeState`] from the ledger
//! record and the facts that gate it. The runtime snapshot handed to the engine and every
//! Customization Center channel read this same projection, so no surface can disagree about
//! whether a package runs (AC-14). Only committed ledger rows take part, and the next engine
//! generation receives only rows that are `Active` or waiting to load their committed content.

use codepuppy_contracts::entities::{ContentDigest, InstallScope};

use crate::InstalledPackage;
use crate::supervisor::{QuarantineState, TripReason};

/// Whether the ledger transaction that wrote a row has committed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LedgerCommit {
    Committed,
    /// Prepared but not committed; invisible to every reader.
    Uncommitted,
}

/// Project trust for project-scoped packages; global packages need none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProjectTrustState {
    NotRequired,
    Trusted,
    Denied,
    Undecided,
}

/// Consent for what a package asks to run (host code, remote MCP skills).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum McpSkillConsentState {
    NotRequired,
    Granted,
    Pending,
    Denied,
}

/// Connection state of a package's connector, when it has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConnectorHealth {
    NotApplicable,
    Connected,
    Starting,
    /// No instance runs because nobody uses it. That says nothing about its authorization
    /// (ADR-059#runtime): the next use starts it again.
    Dormant,
    NeedsAuth,
    Failed,
}

/// The one effective state every reader shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PackageRuntimeState {
    Active,
    Disabled,
    NeedsAuth,
    NeedsConsent,
    Quarantined(TripReason),
    /// Committed but the engine has not loaded this content yet.
    PendingReload,
}

/// Facts about one ledger row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageRuntimeInputs {
    pub package: InstalledPackage,
    pub commit: LedgerCommit,
    pub trust: ProjectTrustState,
    pub consent: McpSkillConsentState,
    pub quarantine: QuarantineState,
    pub connector: ConnectorHealth,
    /// Content digest the current engine generation loaded for this package, if any.
    pub loaded: Option<ContentDigest>,
}

/// Effective state of one row, or `None` when the row is not committed and so does not exist
/// for any reader. Precedence: disabled, quarantined, project trust, consent, connector auth,
/// reload, active.
pub fn project_package_state(inputs: &PackageRuntimeInputs) -> Option<PackageRuntimeState> {
    if inputs.commit == LedgerCommit::Uncommitted {
        return None;
    }
    let package = &inputs.package;
    if !package.enabled {
        return Some(PackageRuntimeState::Disabled);
    }
    if let QuarantineState::Tripped { reason, .. } = inputs.quarantine {
        return Some(PackageRuntimeState::Quarantined(reason));
    }
    let trusted = match (&package.scope, inputs.trust) {
        (InstallScope::Global, _) => true,
        (InstallScope::Project { .. }, trust) => trust == ProjectTrustState::Trusted,
    };
    if !trusted || matches!(inputs.consent, McpSkillConsentState::Pending | McpSkillConsentState::Denied) {
        return Some(PackageRuntimeState::NeedsConsent);
    }
    if inputs.connector == ConnectorHealth::NeedsAuth {
        return Some(PackageRuntimeState::NeedsAuth);
    }
    if inputs.loaded != Some(package.content) {
        return Some(PackageRuntimeState::PendingReload);
    }
    Some(PackageRuntimeState::Active)
}

/// One projected row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectedPackage {
    pub package: InstalledPackage,
    pub state: PackageRuntimeState,
}

/// The canonical extension runtime view: every committed package with its state, and the
/// subset the engine may load.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExtensionRuntimeProjection {
    pub packages: Vec<ProjectedPackage>,
}

impl ExtensionRuntimeProjection {
    /// Packages the next engine generation loads: committed, enabled, unquarantined, trusted,
    /// consented and authenticated. A `PendingReload` package is admitted so the reload can
    /// pick up its committed content.
    pub fn runtime_packages(&self) -> Vec<&InstalledPackage> {
        self.packages
            .iter()
            .filter(|row| matches!(row.state, PackageRuntimeState::Active | PackageRuntimeState::PendingReload))
            .map(|row| &row.package)
            .collect()
    }

    pub fn state_of(&self, package: &InstalledPackage) -> Option<PackageRuntimeState> {
        self.packages.iter().find(|row| &row.package == package).map(|row| row.state)
    }
}

fn sort_key(package: &InstalledPackage) -> (String, u8, String) {
    match &package.scope {
        InstallScope::Global => (package.id.as_str().to_owned(), 0, String::new()),
        InstallScope::Project { project_id } => (package.id.as_str().to_owned(), 1, project_id.as_str().to_owned()),
    }
}

/// Projects every row; the result is ordered by package id, then scope.
pub fn project_runtime(rows: &[PackageRuntimeInputs]) -> ExtensionRuntimeProjection {
    let mut packages: Vec<ProjectedPackage> = rows
        .iter()
        .filter_map(|row| {
            project_package_state(row).map(|state| ProjectedPackage { package: row.package.clone(), state })
        })
        .collect();
    packages.sort_by_key(|row| sort_key(&row.package));
    ExtensionRuntimeProjection { packages }
}

#[cfg(test)]
mod tests;
