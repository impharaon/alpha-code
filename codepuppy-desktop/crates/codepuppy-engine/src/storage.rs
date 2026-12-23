//! Engine storage, derived once per data root (D3).
//!
//! The desktop runs the primary engine alone (U-28): conversations and automation runs keep their
//! sessions in its one database.

use std::io;
use std::path::Path;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::layout::{EngineStoragePaths, EngineStorageRoots, ResolvedDataLayout};
use codepuppy_storage::{EngineStorageError, EngineStorageInput, resolve_engine_storage_paths};

/// Resolves the storage of the engine of one data root.
pub fn resolve_engine_storage(
    layout: &ResolvedDataLayout,
    roots: &EngineStorageRoots,
    database_override: Option<&Path>,
) -> Result<EngineStoragePaths, EngineStorageError> {
    resolve_engine_storage_paths(&EngineStorageInput { layout, roots, database_override })
}

/// Creates `directory` when it is missing and returns the real directory it is: a process fence
/// matches real paths only.
pub fn prepare_engine_directory(directory: &Path) -> io::Result<CanonicalDirectory> {
    std::fs::create_dir_all(directory)?;
    let real = codepuppy_platform::directory_identity(directory)?.canonical;
    let real = real.into_os_string().into_string().map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
    CanonicalDirectory::new(real).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))
}
