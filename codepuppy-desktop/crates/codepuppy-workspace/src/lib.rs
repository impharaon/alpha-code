//! Workspace domain: project identity, memory projection, files, diffs and terminal leases
//! (writers `memory-projection`, `terminal-lease`). Design §4.2.
#![forbid(unsafe_code)]

use codepuppy_contracts::entities::{CanonicalDirectory, ProjectId, WorkspaceId};
use codepuppy_contracts::primitives::ResourceLease;

/// One open workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenWorkspace {
    pub id: WorkspaceId,
    pub project: ProjectId,
    pub directory: CanonicalDirectory,
    pub terminals: Vec<ResourceLease>,
}

/// Immutable view published to windows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub open: Vec<OpenWorkspace>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Open { project: ProjectId, directory: CanonicalDirectory },
    Release { workspace: WorkspaceId },
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error("the workspace is not open")]
    NotOpen,
}

/// Workspace resources owned by adapters.
pub trait Ports: Send + Sync {
    fn release_lease(&self, lease: &ResourceLease) -> Result<(), DomainError>;
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_starts_without_workspaces() {
        assert!(Snapshot::default().open.is_empty());
    }
}
