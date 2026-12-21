//! Engine session database and data/cache/state/config directories per purpose (D3, AC-16).

use std::path::{Component, Path, PathBuf};

use codepuppy_contracts::entities::EnginePurpose;
use codepuppy_contracts::layout::{
    BuildChannel, EngineStoragePaths, EngineStorageRoots, LayoutKey, ResolvedDataLayout, XdgEnvironment,
};

/// Why engine storage paths could not be derived.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EngineStorageError {
    #[error("the database override must be an absolute path without `.` or `..` components")]
    OverrideNotCanonical,
    #[error("in isolated mode the database override must stay inside the data root")]
    OverrideEscapesIsolatedRoot,
    #[error("XDG base directories must be absolute")]
    XdgBaseNotAbsolute,
}

/// Inputs for one engine purpose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineStorageInput<'a> {
    pub layout: &'a ResolvedDataLayout,
    pub purpose: EnginePurpose,
    pub roots: &'a EngineStorageRoots,
    /// Explicit database path requested by the operator, if any.
    pub database_override: Option<&'a Path>,
}

const fn channel_segment(channel: BuildChannel) -> &'static str {
    match channel {
        BuildChannel::Dev => "dev",
        BuildChannel::Beta => "beta",
        BuildChannel::Prod => "prod",
    }
}

const fn database_file(purpose: EnginePurpose) -> &'static str {
    match purpose {
        EnginePurpose::Interactive => "opencode.db",
        EnginePurpose::Automation => "opencode-automation.db",
    }
}

/// Packaged engine roots from the reported XDG variables, falling back to the XDG Base
/// Directory defaults under `home` for every unset variable.
pub fn engine_xdg_roots(environment: &XdgEnvironment) -> EngineStorageRoots {
    let home = &environment.home;
    EngineStorageRoots::Xdg {
        data_home_base: environment.data_home.clone().unwrap_or_else(|| home.join(".local").join("share")),
        cache_home_base: environment.cache_home.clone().unwrap_or_else(|| home.join(".cache")),
        state_home_base: environment.state_home.clone().unwrap_or_else(|| home.join(".local").join("state")),
    }
}

fn canonical_absolute(path: &Path) -> bool {
    path.is_absolute()
        && path.components().all(|component| !matches!(component, Component::CurDir | Component::ParentDir))
}

/// Derives the engine storage of one purpose. Isolated mode anchors every directory and the
/// database under the data root, so a development build never opens a production database.
pub fn resolve_engine_storage_paths(input: &EngineStorageInput<'_>) -> Result<EngineStoragePaths, EngineStorageError> {
    let layout = input.layout;
    let (data_home, cache_home, state_home) = match input.roots {
        EngineStorageRoots::IsolatedUnderDataRoot => {
            let base = layout.path(LayoutKey::Opencode);
            (base.join("data"), base.join("cache"), base.join("state"))
        }
        EngineStorageRoots::Xdg { data_home_base, cache_home_base, state_home_base } => {
            if ![data_home_base, cache_home_base, state_home_base].iter().all(|base| canonical_absolute(base)) {
                return Err(EngineStorageError::XdgBaseNotAbsolute);
            }
            let partition = |base: &PathBuf| base.join("codepuppy").join(channel_segment(layout.layout().channel));
            (partition(data_home_base), partition(cache_home_base), partition(state_home_base))
        }
    };
    let data = data_home.join("opencode");
    let database = match input.database_override {
        None => data.join(database_file(input.purpose)),
        Some(path) if !canonical_absolute(path) => return Err(EngineStorageError::OverrideNotCanonical),
        Some(path) => {
            if matches!(input.roots, EngineStorageRoots::IsolatedUnderDataRoot) && !path.starts_with(layout.root()) {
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
    use codepuppy_contracts::layout::{DataRoot, DataRootLayout};

    use super::*;
    use crate::layout::resolve_data_layout;

    fn layout(root: &str, channel: BuildChannel) -> ResolvedDataLayout {
        resolve_data_layout(&DataRootLayout { channel, root: DataRoot::new(root).unwrap() }).unwrap()
    }

    #[test]
    fn isolated_mode_keeps_engine_storage_and_database_inside_the_data_root() {
        let layout = layout("/tmp/cp-iso", BuildChannel::Dev);
        let roots = EngineStorageRoots::IsolatedUnderDataRoot;
        for purpose in EnginePurpose::ALL {
            let paths = resolve_engine_storage_paths(&EngineStorageInput {
                layout: &layout,
                purpose,
                roots: &roots,
                database_override: None,
            })
            .unwrap();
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
    }

    #[test]
    fn purposes_never_share_a_database() {
        let layout = layout("/tmp/cp-iso", BuildChannel::Dev);
        let roots = EngineStorageRoots::IsolatedUnderDataRoot;
        let interactive = resolve_engine_storage_paths(&EngineStorageInput {
            layout: &layout,
            purpose: EnginePurpose::Interactive,
            roots: &roots,
            database_override: None,
        })
        .unwrap();
        let automation = resolve_engine_storage_paths(&EngineStorageInput {
            layout: &layout,
            purpose: EnginePurpose::Automation,
            roots: &roots,
            database_override: None,
        })
        .unwrap();
        assert_ne!(interactive.database, automation.database);
        assert_eq!(interactive.config, automation.config);
    }

    #[test]
    fn isolated_override_outside_the_root_is_refused() {
        let layout = layout("/tmp/cp-iso", BuildChannel::Dev);
        let roots = EngineStorageRoots::IsolatedUnderDataRoot;
        let outside = Path::new("/Users/someone/.local/share/opencode/opencode.db");
        let refused = resolve_engine_storage_paths(&EngineStorageInput {
            layout: &layout,
            purpose: EnginePurpose::Interactive,
            roots: &roots,
            database_override: Some(outside),
        });
        assert_eq!(refused, Err(EngineStorageError::OverrideEscapesIsolatedRoot));
        let inside = Path::new("/tmp/cp-iso/custom/engine.db");
        let accepted = resolve_engine_storage_paths(&EngineStorageInput {
            layout: &layout,
            purpose: EnginePurpose::Interactive,
            roots: &roots,
            database_override: Some(inside),
        })
        .unwrap();
        assert_eq!(accepted.database, inside);
    }

    #[test]
    fn xdg_mode_partitions_by_channel() {
        let roots = EngineStorageRoots::Xdg {
            data_home_base: PathBuf::from("/home/u/.local/share"),
            cache_home_base: PathBuf::from("/home/u/.cache"),
            state_home_base: PathBuf::from("/home/u/.local/state"),
        };
        let dev = layout("/tmp/cp-dev", BuildChannel::Dev);
        let prod = layout("/tmp/cp-prod", BuildChannel::Prod);
        let a = resolve_engine_storage_paths(&EngineStorageInput {
            layout: &dev,
            purpose: EnginePurpose::Interactive,
            roots: &roots,
            database_override: None,
        })
        .unwrap();
        let b = resolve_engine_storage_paths(&EngineStorageInput {
            layout: &prod,
            purpose: EnginePurpose::Interactive,
            roots: &roots,
            database_override: None,
        })
        .unwrap();
        assert_eq!(a.data_home, Path::new("/home/u/.local/share/codepuppy/dev"));
        assert_ne!(a.database, b.database);
        let relative = EngineStorageRoots::Xdg {
            data_home_base: PathBuf::from("rel"),
            cache_home_base: PathBuf::from("/c"),
            state_home_base: PathBuf::from("/s"),
        };
        assert_eq!(
            resolve_engine_storage_paths(&EngineStorageInput {
                layout: &dev,
                purpose: EnginePurpose::Interactive,
                roots: &relative,
                database_override: None
            }),
            Err(EngineStorageError::XdgBaseNotAbsolute)
        );
    }

    #[test]
    fn unset_xdg_variables_fall_back_under_home() {
        let environment = XdgEnvironment {
            home: PathBuf::from("/home/u"),
            data_home: None,
            cache_home: Some(PathBuf::from("/fast/cache")),
            state_home: None,
        };
        assert_eq!(
            engine_xdg_roots(&environment),
            EngineStorageRoots::Xdg {
                data_home_base: PathBuf::from("/home/u/.local/share"),
                cache_home_base: PathBuf::from("/fast/cache"),
                state_home_base: PathBuf::from("/home/u/.local/state"),
            }
        );
    }
}
