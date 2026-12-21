//! Channel data root, the 68 layout keys and engine storage paths (design §4.7, D3).
//!
//! This module names the keys only. The relative path of every key, and the resolution of
//! a data root into concrete paths, belongs exclusively to `codepuppy-storage` (G1).

use std::fmt;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Build channel of the running application; each channel owns an independent data root.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BuildChannel {
    Dev,
    Beta,
    Prod,
}

impl BuildChannel {
    pub const ALL: [BuildChannel; 3] = [BuildChannel::Dev, BuildChannel::Beta, BuildChannel::Prod];
}

/// Failure to accept a data root or resolve a layout.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LayoutError {
    #[error("the data root must be an absolute path without `.` or `..` components")]
    RootNotCanonical,
    #[error("layout key {key:?} resolved outside the data root")]
    PathOutsideRoot { key: LayoutKey },
    #[error("layout key {key:?} is retired in the native desktop")]
    RetiredInNative { key: LayoutKey },
}

/// Absolute, normalised desktop data root `U` of one channel.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "PathBuf", into = "PathBuf")]
pub struct DataRoot(PathBuf);

impl DataRoot {
    pub fn new(path: impl Into<PathBuf>) -> Result<Self, LayoutError> {
        let path = path.into();
        let canonical = path.is_absolute()
            && path.components().all(|component| !matches!(component, Component::CurDir | Component::ParentDir));
        if canonical { Ok(Self(path)) } else { Err(LayoutError::RootNotCanonical) }
    }

    pub fn as_path(&self) -> &Path {
        &self.0
    }
}

impl TryFrom<PathBuf> for DataRoot {
    type Error = LayoutError;
    fn try_from(value: PathBuf) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<DataRoot> for PathBuf {
    fn from(value: DataRoot) -> Self {
        value.0
    }
}

impl fmt::Debug for DataRoot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DataRoot({:?})", self.0)
    }
}

/// The data root of one channel. Two channels never share a root or a snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataRootLayout {
    pub channel: BuildChannel,
    pub root: DataRoot,
}

macro_rules! layout_keys {
    ($($variant:ident),+ $(,)?) => {
        /// Every key of `LAYER_LAYOUT` (`packages/ui-mac/src/main/user-data-layout.ts`), in order.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase")]
        pub enum LayoutKey { $($variant),+ }

        impl LayoutKey {
            pub const ALL: [LayoutKey; LayoutKey::COUNT] = [$(LayoutKey::$variant),+];
        }
    };
}

layout_keys!(
    Settings,
    Config,
    Credentials,
    Auth,
    Pkce,
    ByokKeys,
    EnvFile,
    Secrets,
    McpSecrets,
    PackageSecrets,
    ConnectorSecrets,
    State,
    PackagesDb,
    Packages,
    Runtime,
    Staging,
    RuntimeSnapshot,
    Engine,
    EngineSkills,
    EndpointRoute,
    Instructions,
    Behavior,
    Identity,
    Connectors,
    Automations,
    Fence,
    Workspaces,
    WriteLocations,
    CustomProviders,
    Egress,
    EgressSites,
    EgressPasses,
    PolicyCapabilityRules,
    EcosystemImport,
    Ui,
    App,
    Backups,
    Migrations,
    Cache,
    OfficePreview,
    Catalog,
    RemoteCatalog,
    CatalogChannels,
    Models,
    LiveModels,
    ByokCatalog,
    AppliedCatalog,
    EngineConfig,
    EngineModels,
    EngineGlobal,
    GovernanceMaterialized,
    LayoutCleanup,
    DiscoveredEndpoints,
    ShellEnv,
    Runtimes,
    PinnedFiles,
    ConnectorLaunchers,
    ConnectorRuntime,
    DocumentRuntime,
    Libreoffice,
    DocumentJobs,
    Crashpad,
    Logs,
    Partitions,
    EngineScratchCwd,
    PackageManagers,
    Opencode,
    ChatArchiveCursor,
);

impl LayoutKey {
    pub const COUNT: usize = 68;

    /// Position of the key in [`LayoutKey::ALL`].
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// Cloud-owned state files grouped under the cloud state directory (D3). The application
/// lifecycle file (`LayoutKey::App`) is a separate owner and never holds cloud records.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CloudStateFile {
    PendingRuns,
    ChatArchiveCursor,
}

/// A data root resolved into the concrete path of every layout key.
#[derive(Clone, PartialEq, Eq)]
pub struct ResolvedDataLayout {
    layout: DataRootLayout,
    paths: [PathBuf; LayoutKey::COUNT],
}

impl ResolvedDataLayout {
    /// Accepts paths indexed by [`LayoutKey::index`]; every path must lie inside the root.
    pub fn new(layout: DataRootLayout, paths: [PathBuf; LayoutKey::COUNT]) -> Result<Self, LayoutError> {
        for key in LayoutKey::ALL {
            let path = &paths[key.index()];
            let inside = path.starts_with(layout.root.as_path())
                && path != layout.root.as_path()
                && path.components().all(|component| !matches!(component, Component::CurDir | Component::ParentDir));
            if !inside {
                return Err(LayoutError::PathOutsideRoot { key });
            }
        }
        Ok(Self { layout, paths })
    }

    pub fn layout(&self) -> &DataRootLayout {
        &self.layout
    }

    pub fn root(&self) -> &Path {
        self.layout.root.as_path()
    }

    pub fn path(&self, key: LayoutKey) -> &Path {
        &self.paths[key.index()]
    }
}

impl fmt::Debug for ResolvedDataLayout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedDataLayout").field("layout", &self.layout).finish_non_exhaustive()
    }
}

/// Session database and engine data/cache/state/config directories for one engine purpose.
/// Mirrors `EngineStoragePaths` in `packages/util/src/codepuppy-bootstrap.ts`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineStoragePaths {
    pub data_home: PathBuf,
    pub cache_home: PathBuf,
    pub state_home: PathBuf,
    pub data: PathBuf,
    pub cache: PathBuf,
    pub state: PathBuf,
    pub database: PathBuf,
    pub config: PathBuf,
}

/// Where engine data, cache and state live.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum EngineStorageRoots {
    /// Development and isolated acceptance: every engine directory and the session database
    /// are anchored under the data root `U`, so two clients never share one database (D3).
    IsolatedUnderDataRoot,
    /// Packaged default: the user's XDG base directories, partitioned by channel.
    Xdg {
        #[serde(rename = "dataHomeBase")]
        data_home_base: PathBuf,
        #[serde(rename = "cacheHomeBase")]
        cache_home_base: PathBuf,
        #[serde(rename = "stateHomeBase")]
        state_home_base: PathBuf,
    },
}

/// Raw XDG base directories reported by the operating system. Unset or relative
/// variables stay `None`; the storage layer owns the fallback paths under `home`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XdgEnvironment {
    pub home: PathBuf,
    pub data_home: Option<PathBuf>,
    pub cache_home: Option<PathBuf>,
    pub state_home: Option<PathBuf>,
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn layout_keys_are_68_unique_camel_case_names() {
        assert_eq!(LayoutKey::ALL.len(), 68);
        let names: std::collections::BTreeSet<String> =
            LayoutKey::ALL.iter().map(|key| serde_json::to_string(key).unwrap()).collect();
        assert_eq!(names.len(), 68);
        assert_eq!(serde_json::to_string(&LayoutKey::PackagesDb).unwrap(), "\"packagesDb\"");
        assert_eq!(serde_json::to_string(&LayoutKey::EngineScratchCwd).unwrap(), "\"engineScratchCwd\"");
        for (position, key) in LayoutKey::ALL.iter().enumerate() {
            assert_eq!(key.index(), position);
        }
    }

    #[test]
    fn data_root_must_be_absolute_and_normalised() {
        assert!(DataRoot::new("/tmp/cp-root").is_ok());
        assert_eq!(DataRoot::new("relative"), Err(LayoutError::RootNotCanonical));
        assert_eq!(DataRoot::new("/tmp/../etc"), Err(LayoutError::RootNotCanonical));
    }

    #[test]
    fn resolved_layout_rejects_paths_outside_the_root() {
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new("/tmp/u").unwrap() };
        let inside: [PathBuf; LayoutKey::COUNT] =
            std::array::from_fn(|index| PathBuf::from(format!("/tmp/u/k{index}")));
        assert!(ResolvedDataLayout::new(layout.clone(), inside.clone()).is_ok());
        let mut escaped = inside;
        escaped[3] = PathBuf::from("/tmp/other/k3");
        assert_eq!(
            ResolvedDataLayout::new(layout, escaped),
            Err(LayoutError::PathOutsideRoot { key: LayoutKey::ALL[3] })
        );
    }
}
