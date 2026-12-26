//! Session database and data/cache/state/config directories of the one engine (D3, AC-16, U-28).

use std::path::{Component, Path};

use codepuppy_contracts::layout::{EngineStoragePaths, EngineStorageRoots, LayoutKey, ResolvedDataLayout};

/// Why engine storage paths could not be derived.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EngineStorageError {
    #[error("the database override must be an absolute path without `.` or `..` components")]
    OverrideNotCanonical,
    #[error("the database override must stay inside the data root")]
    OverrideEscapesIsolatedRoot,
}

/// Session database of the engine, for conversations and automation runs alike.
const DATABASE: &str = "opencode.db";

/// Where the engine of one data root keeps its storage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineStorageInput<'a> {
    pub layout: &'a ResolvedDataLayout,
    pub roots: &'a EngineStorageRoots,
    /// Explicit database path requested by the operator, if any.
    pub database_override: Option<&'a Path>,
}

fn canonical_absolute(path: &Path) -> bool {
    path.is_absolute()
        && path.components().all(|component| !matches!(component, Component::CurDir | Component::ParentDir))
}

/// Derives the engine storage of a data root: every directory and the database lie in it, so a
/// development build never opens a production database.
pub fn resolve_engine_storage_paths(input: &EngineStorageInput<'_>) -> Result<EngineStoragePaths, EngineStorageError> {
    let layout = input.layout;
    let (data_home, cache_home, state_home) = match input.roots {
        EngineStorageRoots::IsolatedUnderDataRoot => {
            let base = layout.path(LayoutKey::Opencode);
            (base.join("data"), base.join("cache"), base.join("state"))
        }
    };
    let data = data_home.join("opencode");
    let database = match input.database_override {
        None => data.join(DATABASE),
        Some(path) if !canonical_absolute(path) => return Err(EngineStorageError::OverrideNotCanonical),
        Some(path) => {
            if !path.starts_with(layout.root()) {
                return Err(EngineStorageError::OverrideEscapesIsolatedRoot);
            }
            path.to_path_buf()
        }
    };
    Ok(EngineStoragePaths {
        cache: cache_home.join("opencode"),
        state: state_home.join("opencode"),
        data,
        data_home,
        cache_home,
        state_home,
        database,
        config: layout.path(LayoutKey::EngineGlobal).to_path_buf(),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout};

    use super::*;
    use crate::layout::resolve_data_layout;

    fn layout(root: &str, channel: BuildChannel) -> ResolvedDataLayout {
        resolve_data_layout(&DataRootLayout { channel, root: DataRoot::new(root).unwrap() }).unwrap()
    }

    #[test]
    fn isolated_mode_keeps_engine_storage_and_database_inside_the_data_root() {
        let layout = layout("/tmp/cp-iso", BuildChannel::Dev);
        let roots = EngineStorageRoots::IsolatedUnderDataRoot;
        let input = EngineStorageInput { layout: &layout, roots: &roots, database_override: None };
        let paths = resolve_engine_storage_paths(&input).unwrap();
        assert_eq!(paths.database, paths.data.join("opencode.db"));
        for path in [
            &paths.data_home,
            &paths.cache_home,
            &paths.state_home,
            &paths.data,
            &paths.cache,
            &paths.state,
            &paths.database,
            &paths.config,
        ] {
            assert!(path.starts_with("/tmp/cp-iso"), "{path:?}");
        }
    }

    #[test]
    fn isolated_override_outside_the_root_is_refused() {
        let layout = layout("/tmp/cp-iso", BuildChannel::Dev);
        let roots = EngineStorageRoots::IsolatedUnderDataRoot;
        let outside = Path::new("/Users/someone/.local/share/opencode/opencode.db");
        let refused = resolve_engine_storage_paths(&EngineStorageInput {
            layout: &layout,
            roots: &roots,
            database_override: Some(outside),
        });
        assert_eq!(refused, Err(EngineStorageError::OverrideEscapesIsolatedRoot));
        let inside = Path::new("/tmp/cp-iso/custom/engine.db");
        let accepted = resolve_engine_storage_paths(&EngineStorageInput {
            layout: &layout,
            roots: &roots,
            database_override: Some(inside),
        })
        .unwrap();
        assert_eq!(accepted.database, inside);
    }
}
