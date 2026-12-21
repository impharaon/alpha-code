//! Default channel data root and XDG bases from the user's environment (ADR-053).
//! This is the only place that reads the home directory and XDG variables.

use std::path::PathBuf;

use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, LayoutError, XdgEnvironment};

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PlatformError {
    #[error("the user's home directory is unknown")]
    HomeUnknown,
    #[error(transparent)]
    Layout(#[from] LayoutError),
}

/// Directory names of the live Electron client (`packages/ui-mac/src/main/index.ts` `APP_IDS`).
/// The native candidate runs beside it and must never open these roots (AC-16, BR-16).
pub const ELECTRON_DATA_DIRS: [&str; 3] = ["com.tide.codepuppy", "com.tide.codepuppy.beta", "com.tide.codepuppy.dev"];

/// Directory name of the native candidate's data root while it coexists with Electron.
pub const fn native_data_dir(channel: BuildChannel) -> &'static str {
    match channel {
        BuildChannel::Prod => "com.tide.codepuppy.native",
        BuildChannel::Beta => "com.tide.codepuppy.native.beta",
        BuildChannel::Dev => "com.tide.codepuppy.native.dev",
    }
}

fn absolute_var(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from).filter(|path| path.is_absolute())
}

fn home() -> Result<PathBuf, PlatformError> {
    absolute_var("HOME").or_else(|| absolute_var("USERPROFILE")).ok_or(PlatformError::HomeUnknown)
}

/// Per-channel application data directory of this operating system.
pub fn default_data_root(channel: BuildChannel) -> Result<DataRootLayout, PlatformError> {
    let base = if cfg!(target_os = "macos") {
        home()?.join("Library").join("Application Support")
    } else if cfg!(target_os = "windows") {
        absolute_var("APPDATA").map_or_else(|| home().map(|home| home.join("AppData").join("Roaming")), Ok)?
    } else {
        absolute_var("XDG_CONFIG_HOME").map_or_else(|| home().map(|home| home.join(".config")), Ok)?
    };
    let root = DataRoot::new(base.join(native_data_dir(channel)))?;
    Ok(DataRootLayout { channel, root })
}

/// The user's XDG base directory variables, as reported; fallbacks belong to the storage layout.
pub fn xdg_environment() -> Result<XdgEnvironment, PlatformError> {
    Ok(XdgEnvironment {
        home: home()?,
        data_home: absolute_var("XDG_DATA_HOME"),
        cache_home: absolute_var("XDG_CACHE_HOME"),
        state_home: absolute_var("XDG_STATE_HOME"),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn channels_use_distinct_native_roots() {
        let names: std::collections::BTreeSet<&str> =
            BuildChannel::ALL.iter().map(|channel| native_data_dir(*channel)).collect();
        assert_eq!(names.len(), 3);
    }

    #[test]
    fn native_default_roots_never_collide_with_the_live_electron_roots() {
        for channel in BuildChannel::ALL {
            let native = native_data_dir(channel);
            assert!(!ELECTRON_DATA_DIRS.contains(&native), "{channel:?} reuses an Electron root");
            let root = default_data_root(channel).unwrap();
            let name = root.root.as_path().file_name().unwrap().to_string_lossy().into_owned();
            assert_eq!(name, native);
            for electron in ELECTRON_DATA_DIRS {
                let electron_root = root.root.as_path().with_file_name(electron);
                assert!(!root.root.as_path().starts_with(&electron_root), "{channel:?} is inside {electron}");
                assert!(!electron_root.starts_with(root.root.as_path()), "{electron} is inside {channel:?}");
            }
        }
    }
}
