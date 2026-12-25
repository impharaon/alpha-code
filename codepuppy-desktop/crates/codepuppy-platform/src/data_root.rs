//! Default channel data root and the folders of the user from their environment (ADR-053).
//! This is the only place that reads the home directory and XDG variables.

use std::io;
use std::path::{Path, PathBuf};

use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, LayoutError};

use crate::hardening::{owner_only_effective, restrict_directory_to_owner};

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PlatformError {
    #[error("the user's home directory is unknown")]
    HomeUnknown,
    #[error(transparent)]
    Layout(#[from] LayoutError),
}

/// Directory names of the live Electron client (`packages/ui-mac/src/main/index.ts` `APP_IDS`).
/// The native client takes its place under the same identifiers and must never open these roots (AC-16, BR-16).
pub const ELECTRON_DATA_DIRS: [&str; 3] = ["com.tide.codepuppy", "com.tide.codepuppy.beta", "com.tide.codepuppy.dev"];

/// Directory name of the native client's data root. It is none of the identifiers of its package: what the
/// replaced client left lies in the folders of that name, and is neither read nor moved nor removed.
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

/// The home of the user who runs this process, as it was given to it: everything of the application lies below
/// it.
pub fn user_home() -> Result<PathBuf, PlatformError> {
    absolute_var("HOME").or_else(|| absolute_var("USERPROFILE")).ok_or(PlatformError::HomeUnknown)
}

/// Where Windows keeps what is this user's on this computer only: the same directory in every shell of
/// theirs, which the temporary one is not.
pub(crate) fn local_data_dir() -> Option<PathBuf> {
    absolute_var("LOCALAPPDATA").or_else(|| Some(absolute_var("USERPROFILE")?.join("AppData").join("Local")))
}

/// Per-channel application data directory of this operating system.
pub fn default_data_root(channel: BuildChannel) -> Result<DataRootLayout, PlatformError> {
    let base = if cfg!(target_os = "macos") {
        user_home()?.join("Library").join("Application Support")
    } else if cfg!(target_os = "windows") {
        absolute_var("APPDATA").map_or_else(|| user_home().map(|home| home.join("AppData").join("Roaming")), Ok)?
    } else {
        absolute_var("XDG_CONFIG_HOME").map_or_else(|| user_home().map(|home| home.join(".config")), Ok)?
    };
    let root = DataRoot::new(base.join(native_data_dir(channel)))?;
    Ok(DataRootLayout { channel, root })
}

/// Where a newer release of the application waits until it is put in place. It is outside the data root: a
/// clear takes nothing of it, and what the system removes there is fetched again.
pub fn updates_dir(channel: BuildChannel) -> Result<PathBuf, PlatformError> {
    let caches = if cfg!(target_os = "macos") {
        user_home()?.join("Library").join("Caches")
    } else if cfg!(target_os = "windows") {
        local_data_dir().ok_or(PlatformError::HomeUnknown)?
    } else {
        absolute_var("XDG_CACHE_HOME").map_or_else(|| user_home().map(|home| home.join(".cache")), Ok)?
    };
    Ok(caches.join(native_data_dir(channel)).join("updates"))
}

/// Failure to prepare a channel data root.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RootPreparationError {
    #[error("the data root lies inside the live Electron client's root {0}")]
    ElectronRoot(&'static str),
    #[error("the data root could not be created or restricted ({0:?})")]
    Io(io::ErrorKind),
    #[error("the data root remains accessible to other users")]
    NotOwnerOnly,
}

/// The live Electron client root `path` lies in, as it is spelled. The names are compared
/// case-insensitively because the default macOS volume is case-insensitive.
fn electron_root(path: &Path) -> Option<&'static str> {
    path.components().find_map(|component| {
        let name = component.as_os_str().to_string_lossy();
        ELECTRON_DATA_DIRS.into_iter().find(|electron| name.eq_ignore_ascii_case(electron))
    })
}

/// Creates the channel data root and restricts it to the current user. A root inside a live
/// Electron client root, by its name or through a link, is refused before anything is created
/// (AC-16, BR-16).
pub fn prepare_channel_root(layout: &DataRootLayout) -> Result<(), RootPreparationError> {
    let root = layout.root.as_path();
    // Of a root that is not there yet, the directory it would be made in.
    let leads_to = root.ancestors().find_map(|directory| directory.canonicalize().ok());
    if let Some(electron) = electron_root(root).or_else(|| electron_root(&leads_to?)) {
        return Err(RootPreparationError::ElectronRoot(electron));
    }
    std::fs::create_dir_all(root).map_err(|error| RootPreparationError::Io(error.kind()))?;
    restrict_directory_to_owner(root).map_err(|error| RootPreparationError::Io(error.kind()))?;
    match owner_only_effective(root) {
        Ok(Some(false)) => Err(RootPreparationError::NotOwnerOnly),
        Ok(_) => Ok(()),
        Err(error) => Err(RootPreparationError::Io(error.kind())),
    }
}

/// Where the user told their tools to keep what is theirs; each `None` is the usual place in the home. Only what this
/// process was started with counts: a fence leaves these places open, and also the files the shells of the user read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UserFolders {
    pub config: Option<PathBuf>,
    pub cache: Option<PathBuf>,
    pub data: Option<PathBuf>,
    pub bun: Option<PathBuf>,
    pub cargo: Option<PathBuf>,
}

pub fn user_folders() -> UserFolders {
    UserFolders {
        config: absolute_var("XDG_CONFIG_HOME"),
        cache: absolute_var("XDG_CACHE_HOME"),
        data: absolute_var("XDG_DATA_HOME"),
        bun: absolute_var("BUN_INSTALL"),
        cargo: absolute_var("CARGO_HOME"),
    }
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

    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn scratch(name: &str) -> Scratch {
        let base = std::env::temp_dir().join(format!("cp-root-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        Scratch(base)
    }

    #[test]
    fn every_channel_gets_its_own_owner_only_root_beside_the_electron_roots() {
        let base = scratch("channels");
        let mut roots = Vec::new();
        for channel in BuildChannel::ALL {
            let layout =
                DataRootLayout { channel, root: DataRoot::new(base.0.join(native_data_dir(channel))).unwrap() };
            prepare_channel_root(&layout).unwrap();
            prepare_channel_root(&layout).unwrap();
            let root = layout.root.as_path().to_path_buf();
            assert!(root.is_dir());
            assert!(owner_only_effective(&root).unwrap().unwrap_or(true), "{channel:?}");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(std::fs::metadata(&root).unwrap().permissions().mode() & 0o777, 0o700, "{channel:?}");
                let secret = root.join("probe.secret");
                std::fs::write(&secret, "x").unwrap();
                crate::hardening::restrict_file_to_owner(&secret).unwrap();
                assert_eq!(std::fs::metadata(&secret).unwrap().permissions().mode() & 0o777, 0o600);
            }
            roots.push(root);
        }
        for (index, root) in roots.iter().enumerate() {
            for other in roots.iter().skip(index + 1) {
                assert!(!root.starts_with(other) && !other.starts_with(root), "{root:?} and {other:?} overlap");
            }
            for electron in ELECTRON_DATA_DIRS {
                let electron_root = base.0.join(electron);
                assert!(!root.starts_with(&electron_root) && !electron_root.starts_with(root));
            }
        }
        for electron in ELECTRON_DATA_DIRS {
            assert!(!base.0.join(electron).exists(), "preparing the native roots touched {electron}");
        }
    }

    #[test]
    fn roots_inside_an_electron_root_are_refused_before_anything_is_created() {
        let base = scratch("electron");
        let refused = [
            (base.0.join("com.tide.codepuppy"), "com.tide.codepuppy"),
            (base.0.join("com.tide.codepuppy.beta").join("nested"), "com.tide.codepuppy.beta"),
            (base.0.join("COM.TIDE.CODEPUPPY.DEV"), "com.tide.codepuppy.dev"),
        ];
        for (path, electron) in refused {
            let layout = DataRootLayout { channel: BuildChannel::Prod, root: DataRoot::new(path.clone()).unwrap() };
            assert_eq!(prepare_channel_root(&layout), Err(RootPreparationError::ElectronRoot(electron)), "{path:?}");
            assert!(!path.exists());
        }
        assert!(std::fs::read_dir(&base.0).unwrap().next().is_none(), "nothing was created");
    }
}
