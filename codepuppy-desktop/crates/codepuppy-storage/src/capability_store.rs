//! The user's capability config (`config.jsonc`): side-effect-free reads and an atomic durable
//! commit for the settings domain's capability editor.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};
use codepuppy_settings::CapabilityConfigPorts;

use crate::io::{WriteHardening, read_raw, write_durable};

/// The capability config file of one data root.
#[derive(Clone)]
pub struct CapabilityConfigFileStore {
    path: PathBuf,
    hardening: Arc<dyn WriteHardening>,
}

impl std::fmt::Debug for CapabilityConfigFileStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CapabilityConfigFileStore").field("path", &self.path).finish_non_exhaustive()
    }
}

impl CapabilityConfigFileStore {
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        Self { path: layout.path(LayoutKey::Config).to_path_buf(), hardening }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl CapabilityConfigPorts for CapabilityConfigFileStore {
    fn read_config(&self) -> Result<RawReadOutcome, StorageFailure> {
        read_raw(&self.path)
    }

    fn commit_config(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        write_durable(&self.path, bytes, Confidentiality::OwnerOnly, self.hardening.as_ref())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::test_support::root;

    #[test]
    fn the_capability_config_reads_back_what_was_committed_owner_only() {
        let (_root, layout, hardening) = root("capability");
        let store = CapabilityConfigFileStore::new(&layout, hardening.clone());
        assert_eq!(store.read_config(), Ok(RawReadOutcome::Missing));
        store.commit_config(b"{}").unwrap();
        assert_eq!(store.read_config(), Ok(RawReadOutcome::Bytes(b"{}".to_vec())));
        assert_eq!(hardening.restricted(), 1);
    }
}
