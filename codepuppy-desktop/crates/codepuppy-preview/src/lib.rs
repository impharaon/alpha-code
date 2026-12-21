//! Preview domain: preview resource identity, reopenable history and the single dynamic
//! native view (writer `preview-identity`). ADR-058.
#![forbid(unsafe_code)]

use codepuppy_contracts::entities::PreviewResourceRef;

/// Immutable view published to windows. History stores reopenable descriptors only.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub history: Vec<PreviewResourceRef>,
    pub cursor: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Open(PreviewResourceRef),
    Back,
    Forward,
    Close,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error("access to the preview resource was not re-authorised")]
    NotAuthorised,
    #[error("there is no history entry in that direction")]
    NoHistory,
}

/// Re-authorisation of a descriptor before it is reopened.
pub trait Ports: Send + Sync {
    fn authorise(&self, resource: &PreviewResourceRef) -> Result<(), DomainError>;
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_starts_without_history() {
        let snapshot = Snapshot::default();
        assert!(snapshot.history.is_empty() && snapshot.cursor.is_none());
    }
}
