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

const fn bundle_identity(channel: BuildChannel) -> &'static str {
    match channel {
        BuildChannel::Prod => "com.tide.codepuppy",
        BuildChannel::Beta => "com.tide.codepuppy.beta",
        BuildChannel::Dev => "com.tide.codepuppy.dev",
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
    let root = DataRoot::new(base.join(bundle_identity(channel)))?;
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
    fn channels_use_distinct_bundle_identities() {
        let names: std::collections::BTreeSet<&str> =
            BuildChannel::ALL.iter().map(|channel| bundle_identity(*channel)).collect();
        assert_eq!(names.len(), 3);
    }
}
