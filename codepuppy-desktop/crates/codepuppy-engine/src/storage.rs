//! Engine storage per purpose, derived once per data root (D3).
//!
//! The desktop runs the primary engine alone (U-28): conversations and automation runs keep their
//! sessions in the interactive database, and nothing opens the one of the automation purpose.

use std::io;
use std::path::Path;

use codepuppy_contracts::entities::{CanonicalDirectory, EnginePurpose};
use codepuppy_contracts::layout::{EngineStoragePaths, EngineStorageRoots, ResolvedDataLayout};
use codepuppy_storage::{EngineStorageError, EngineStorageInput, resolve_engine_storage_paths};

/// Engine storage of each purpose; no two share a database.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineStorageSet {
    pub interactive: EngineStoragePaths,
    pub automation: EngineStoragePaths,
}

impl EngineStorageSet {
    pub fn for_purpose(&self, purpose: EnginePurpose) -> &EngineStoragePaths {
        match purpose {
            EnginePurpose::Interactive => &self.interactive,
            EnginePurpose::Automation => &self.automation,
        }
    }
}

/// Resolves both purposes against one data root.
pub fn resolve_engine_storage(
    layout: &ResolvedDataLayout,
    roots: &EngineStorageRoots,
    database_override: Option<&Path>,
) -> Result<EngineStorageSet, EngineStorageError> {
    let resolve =
        |purpose| resolve_engine_storage_paths(&EngineStorageInput { layout, purpose, roots, database_override });
    let interactive = resolve(EnginePurpose::Interactive)?;
    let automation = match database_override {
        // One explicit database cannot serve both purposes; automation keeps its own file.
        Some(_) => resolve_engine_storage_paths(&EngineStorageInput {
            layout,
            purpose: EnginePurpose::Automation,
            roots,
            database_override: None,
        })?,
        None => resolve(EnginePurpose::Automation)?,
    };
    Ok(EngineStorageSet { interactive, automation })
}

/// Creates `directory` when it is missing and returns the real directory it is: a process fence
/// matches real paths only.
pub fn prepare_engine_directory(directory: &Path) -> io::Result<CanonicalDirectory> {
    std::fs::create_dir_all(directory)?;
    let real = codepuppy_platform::directory_identity(directory)?.canonical;
    let real = real.into_os_string().into_string().map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
    CanonicalDirectory::new(real).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout};
    use codepuppy_storage::resolve_data_layout;

    use super::*;

    #[test]
    fn both_purposes_resolve_to_distinct_databases_under_an_isolated_root() {
        let layout = resolve_data_layout(&DataRootLayout {
            channel: BuildChannel::Dev,
            root: DataRoot::new("/tmp/cp-engine").unwrap(),
        })
        .unwrap();
        let set = resolve_engine_storage(&layout, &EngineStorageRoots::IsolatedUnderDataRoot, None).unwrap();
        assert_ne!(
            set.for_purpose(EnginePurpose::Interactive).database,
            set.for_purpose(EnginePurpose::Automation).database
        );
        assert!(set.automation.database.starts_with("/tmp/cp-engine"));
    }
}
