//! File-backed implementation of the settings domain ports for one channel data root.

use std::path::PathBuf;
use std::sync::Arc;

use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};

use crate::io::{WriteHardening, read_raw, write_durable};

/// The preferences document of one data root, committed owner-only and atomically.
#[derive(Clone)]
pub struct SettingsFileStore {
    path: PathBuf,
    hardening: Arc<dyn WriteHardening>,
}

impl SettingsFileStore {
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        Self { path: layout.path(LayoutKey::Settings).to_path_buf(), hardening }
    }
}

impl std::fmt::Debug for SettingsFileStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingsFileStore").field("path", &self.path).finish_non_exhaustive()
    }
}

impl codepuppy_settings::Ports for SettingsFileStore {
    fn read_document(&self) -> Result<RawReadOutcome, StorageFailure> {
        read_raw(&self.path)
    }

    fn commit_document(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        write_durable(&self.path, bytes, Confidentiality::OwnerOnly, self.hardening.as_ref())
    }
}
