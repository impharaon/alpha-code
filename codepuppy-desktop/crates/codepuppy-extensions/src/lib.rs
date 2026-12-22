//! Extensions domain: package admission, the packages ledger, MCP governance and the
//! host-code supervisor (writers `package-admission`, `packages-ledger`,
//! `mcp-governance`, `host-code-supervisor`). Design §4.5.
//!
//! * [`package_validator`]: `PluginPackageV2` admission (T08).
//! * [`admission`]: the ledger row an install may commit, derived from its validated definition.
//! * [`catalog_trust`]: TUF-lite signed catalog verification with anti-rollback.
//! * [`supervisor`]: host-code crash quarantine and the sleep/wake grace window.
//! * [`governance`]: the one projection of each package's runtime state (AC-14).
#![forbid(unsafe_code)]

pub mod admission;
pub mod catalog_trust;
pub mod governance;
pub mod package_validator;
mod sha256;
pub mod supervisor;

use codepuppy_contracts::entities::{ContentDigest, HostCodeAttemptId, InstallScope, PackageId};
use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::StorageFailure;

/// One installed package as recorded in the ledger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledPackage {
    pub id: PackageId,
    pub scope: InstallScope,
    pub content: ContentDigest,
    pub enabled: bool,
}

/// Immutable view published to windows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub installed: Vec<InstalledPackage>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    SetEnabled { id: PackageId, scope: InstallScope, enabled: bool },
    HostCodeSettled { attempt: HostCodeAttemptId, crashed: bool },
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error("the package is not installed in this scope")]
    NotInstalled,
    #[error("the ledger transaction failed")]
    Ledger(StorageFailure),
}

/// Ledger transactions.
pub trait Ports: Send + Sync {
    fn commit_enabled(
        &self,
        id: &PackageId,
        scope: &InstallScope,
        enabled: bool,
    ) -> Result<(), MutationFailure<StorageFailure>>;
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_starts_empty() {
        assert!(Snapshot::default().installed.is_empty());
    }
}
