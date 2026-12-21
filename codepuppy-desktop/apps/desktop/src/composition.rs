//! Adapter construction for one channel data root.

use std::io;
use std::path::Path;
use std::sync::Arc;

use codepuppy_contracts::layout::{DataRootLayout, EngineStorageRoots, LayoutError, ResolvedDataLayout};
use codepuppy_engine::{EngineStorageSet, resolve_engine_storage};
use codepuppy_platform::PlatformError;
use codepuppy_storage::{EngineStorageError, SettingsFileStore, WriteHardening, resolve_data_layout};

/// Storage hardening backed by the platform adapter (storage may not use OS APIs itself).
#[derive(Clone, Copy, Debug, Default)]
pub struct PlatformWriteHardening;

impl WriteHardening for PlatformWriteHardening {
    fn restrict_to_owner(&self, path: &Path) -> io::Result<()> {
        codepuppy_platform::restrict_file_to_owner(path)
    }

    fn sync_directory(&self, directory: &Path) -> io::Result<()> {
        codepuppy_platform::sync_directory(directory)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CompositionError {
    #[error(transparent)]
    Platform(#[from] PlatformError),
    #[error(transparent)]
    Layout(#[from] LayoutError),
    #[error(transparent)]
    EngineStorage(#[from] EngineStorageError),
}

/// Adapters composed for one data root.
#[derive(Clone, Debug)]
pub struct Composition {
    pub layout: ResolvedDataLayout,
    pub settings: SettingsFileStore,
    pub engine_storage: EngineStorageSet,
}

/// Composes the adapters of `layout`. Pure construction: nothing is read or written.
pub fn compose(layout: &DataRootLayout, engine_roots: &EngineStorageRoots) -> Result<Composition, CompositionError> {
    let resolved = resolve_data_layout(layout)?;
    let settings = SettingsFileStore::new(&resolved, Arc::new(PlatformWriteHardening));
    let engine_storage = resolve_engine_storage(&resolved, engine_roots, None)?;
    Ok(Composition { layout: resolved, settings, engine_storage })
}
