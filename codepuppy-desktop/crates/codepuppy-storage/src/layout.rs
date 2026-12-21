//! The only place in the native workspace that knows the relative path of a layout key
//! (G1). Mirrors `LAYER_LAYOUT` in `packages/ui-mac/src/main/user-data-layout.ts`, with the
//! native relocation of the chat archive cursor into the cloud state directory (D3).

use std::path::{Path, PathBuf};

use codepuppy_contracts::entities::EnginePurpose;
use codepuppy_contracts::layout::{CloudStateFile, DataRootLayout, LayoutError, LayoutKey, ResolvedDataLayout};

/// Cloud-owned state directory (D3).
const CLOUD_STATE_DIR: &str = "state/cloud";
/// Last-good engine input of the automation purpose; the interactive purpose uses
/// [`LayoutKey::EngineConfig`]. The two purposes never share a file (G1).
const AUTOMATION_ENGINE_CONFIG: &str = "state/engine/user-last-good-automation.jsonc";

/// Relative path of `key` under the data root, using `/` separators.
pub const fn relative_path(key: LayoutKey) -> &'static str {
    match key {
        LayoutKey::Settings => "settings.json",
        LayoutKey::Config => "config.jsonc",
        LayoutKey::Credentials => "credentials",
        LayoutKey::Auth => "credentials/auth.json",
        LayoutKey::Pkce => "credentials/pkce.json",
        LayoutKey::ByokKeys => "credentials/byok-keys.json",
        LayoutKey::EnvFile => "credentials/codepuppy.env",
        LayoutKey::Secrets => "credentials/secrets",
        LayoutKey::McpSecrets => "credentials/mcp",
        LayoutKey::PackageSecrets => "credentials/packages",
        LayoutKey::ConnectorSecrets => "credentials/connectors",
        LayoutKey::State => "state",
        LayoutKey::PackagesDb => "state/packages.db",
        LayoutKey::Packages => "state/packages",
        LayoutKey::Runtime => "state/runtime",
        LayoutKey::Staging => "state/staging",
        LayoutKey::RuntimeSnapshot => "state/engine/runtime-snapshot.json",
        LayoutKey::Engine => "state/engine",
        LayoutKey::EngineSkills => "state/engine/skills",
        LayoutKey::EndpointRoute => "state/engine/endpoint-route",
        LayoutKey::Instructions => "state/engine/instructions",
        LayoutKey::Behavior => "state/engine/codepuppy-behavior.md",
        LayoutKey::Identity => "state/engine/codepuppy-identity.md",
        LayoutKey::Connectors => "state/connectors",
        LayoutKey::Automations => "state/automations",
        LayoutKey::Fence => "state/fence",
        LayoutKey::Workspaces => "state/fence/workspaces.json",
        LayoutKey::WriteLocations => "state/fence/write-locations.json",
        LayoutKey::CustomProviders => "state/custom-providers.json",
        LayoutKey::Egress => "state/egress",
        LayoutKey::EgressSites => "state/egress/sites.json",
        LayoutKey::EgressPasses => "state/egress/passes.jsonl",
        LayoutKey::PolicyCapabilityRules => "state/policy/capability-rules.json",
        LayoutKey::EcosystemImport => "state/ecosystem-import.json",
        LayoutKey::Ui => "state/ui",
        LayoutKey::App => "state/app.json",
        LayoutKey::Backups => "state/backups",
        LayoutKey::Migrations => "state/migrations",
        LayoutKey::Cache => "cache",
        LayoutKey::OfficePreview => "cache/office-preview",
        LayoutKey::Catalog => "cache/catalog",
        LayoutKey::RemoteCatalog => "cache/catalog/remote-catalog.json",
        LayoutKey::CatalogChannels => "cache/catalog/catalog-channel-state.json",
        LayoutKey::Models => "cache/models",
        LayoutKey::LiveModels => "cache/models/codepuppy-live-models.json",
        LayoutKey::ByokCatalog => "cache/models/codepuppy-byok-catalog.json",
        LayoutKey::AppliedCatalog => "cache/models/codepuppy-applied-catalog.json",
        LayoutKey::EngineConfig => "state/engine/user-last-good.jsonc",
        LayoutKey::EngineModels => "state/engine/models.json",
        LayoutKey::EngineGlobal => "state/engine/engine-global",
        LayoutKey::GovernanceMaterialized => "state/engine/governance-materialized.json",
        LayoutKey::LayoutCleanup => "state/layout-cleanup-v1.json",
        LayoutKey::DiscoveredEndpoints => "cache/endpoints-discovered.json",
        LayoutKey::ShellEnv => "cache/shell-env.json",
        LayoutKey::Runtimes => "runtimes",
        LayoutKey::PinnedFiles => "runtimes/pinned-files",
        LayoutKey::ConnectorLaunchers => "runtimes/connector-launchers",
        LayoutKey::ConnectorRuntime => "runtimes/connector-runtime",
        LayoutKey::DocumentRuntime => "runtimes/document-runtime",
        LayoutKey::Libreoffice => "runtimes/document-runtime/libreoffice",
        LayoutKey::DocumentJobs => "runtimes/document-runtime/jobs",
        LayoutKey::Crashpad => "Crashpad",
        LayoutKey::Logs => "logs",
        LayoutKey::Partitions => "Partitions",
        LayoutKey::EngineScratchCwd => "engine-scratch-cwd",
        LayoutKey::PackageManagers => "package-managers",
        LayoutKey::Opencode => "opencode",
        LayoutKey::ChatArchiveCursor => "state/cloud/chat-archive-cursor.json",
    }
}

/// Relative path of a cloud-owned state file.
pub const fn cloud_state_relative_path(file: CloudStateFile) -> &'static str {
    match file {
        CloudStateFile::PendingRuns => "state/cloud/pending-runs.json",
        CloudStateFile::ChatArchiveCursor => relative_path(LayoutKey::ChatArchiveCursor),
    }
}

/// Relative path of the cloud state directory.
pub const fn cloud_state_dir_relative_path() -> &'static str {
    CLOUD_STATE_DIR
}

/// Keys that exist in the shared table but have no native reader or writer.
pub const fn is_retired_in_native(key: LayoutKey) -> bool {
    matches!(key, LayoutKey::Ui)
}

fn join_relative(root: &Path, relative: &str) -> PathBuf {
    relative.split('/').fold(root.to_path_buf(), |path, segment| path.join(segment))
}

/// Resolves every layout key of a channel data root. Pure path arithmetic: nothing is
/// created, read or checked on disk.
pub fn resolve_data_layout(layout: &DataRootLayout) -> Result<ResolvedDataLayout, LayoutError> {
    let root = layout.root.as_path();
    let paths: [PathBuf; LayoutKey::COUNT] = LayoutKey::ALL.map(|key| join_relative(root, relative_path(key)));
    ResolvedDataLayout::new(layout.clone(), paths)
}

/// Path of a key that may be written in the native desktop.
pub fn writable_path(resolved: &ResolvedDataLayout, key: LayoutKey) -> Result<&Path, LayoutError> {
    if is_retired_in_native(key) {
        return Err(LayoutError::RetiredInNative { key });
    }
    Ok(resolved.path(key))
}

/// Last-good engine config of `purpose`: the single path authority both engine projections and
/// every reader use (G1, dual-purpose isolation).
pub fn engine_config_path(layout: &ResolvedDataLayout, purpose: EnginePurpose) -> PathBuf {
    match purpose {
        EnginePurpose::Interactive => layout.path(LayoutKey::EngineConfig).to_path_buf(),
        EnginePurpose::Automation => join_relative(layout.root(), AUTOMATION_ENGINE_CONFIG),
    }
}

/// Path of a cloud-owned state file.
pub fn cloud_state_path(resolved: &ResolvedDataLayout, file: CloudStateFile) -> PathBuf {
    join_relative(resolved.root(), cloud_state_relative_path(file))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::layout::{BuildChannel, DataRoot};

    use super::*;

    fn resolved(root: &str) -> ResolvedDataLayout {
        resolve_data_layout(&DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root).unwrap() }).unwrap()
    }

    #[test]
    fn every_key_resolves_to_a_distinct_path_inside_the_root() {
        let layout = resolved("/tmp/cp-u");
        let unique: std::collections::BTreeSet<&Path> = LayoutKey::ALL.iter().map(|key| layout.path(*key)).collect();
        assert_eq!(unique.len(), LayoutKey::COUNT);
        assert_eq!(layout.path(LayoutKey::Settings), Path::new("/tmp/cp-u/settings.json"));
        assert_eq!(layout.path(LayoutKey::PackagesDb), Path::new("/tmp/cp-u/state/packages.db"));
    }

    #[test]
    fn cloud_state_is_separate_from_the_application_lifecycle_file() {
        let layout = resolved("/tmp/cp-u");
        let pending = cloud_state_path(&layout, CloudStateFile::PendingRuns);
        let cursor = cloud_state_path(&layout, CloudStateFile::ChatArchiveCursor);
        let cloud_dir = layout.root().join("state").join("cloud");
        assert!(pending.starts_with(&cloud_dir) && cursor.starts_with(&cloud_dir));
        assert_eq!(cursor, layout.path(LayoutKey::ChatArchiveCursor));
        assert!(!layout.path(LayoutKey::App).starts_with(&cloud_dir));
        assert_eq!(cloud_state_dir_relative_path(), "state/cloud");
    }

    #[test]
    fn retired_state_ui_is_not_writable() {
        let layout = resolved("/tmp/cp-u");
        assert_eq!(writable_path(&layout, LayoutKey::Ui), Err(LayoutError::RetiredInNative { key: LayoutKey::Ui }));
        assert!(writable_path(&layout, LayoutKey::Settings).is_ok());
    }

    #[test]
    fn each_engine_purpose_has_its_own_last_good_config() {
        let layout = resolved("/tmp/cp-u");
        let interactive = engine_config_path(&layout, EnginePurpose::Interactive);
        let automation = engine_config_path(&layout, EnginePurpose::Automation);
        assert_eq!(interactive, Path::new("/tmp/cp-u/state/engine/user-last-good.jsonc"));
        assert_eq!(automation, Path::new("/tmp/cp-u/state/engine/user-last-good-automation.jsonc"));
        assert_eq!(interactive.parent(), automation.parent());
        assert!(
            LayoutKey::ALL.iter().all(|key| layout.path(*key) != automation),
            "automation file is not a shared key"
        );
    }

    #[test]
    fn two_channels_never_share_a_path() {
        let dev = resolved("/tmp/cp-dev");
        let prod = resolved("/tmp/cp-prod");
        for key in LayoutKey::ALL {
            assert_ne!(dev.path(key), prod.path(key), "{key:?}");
        }
    }
}
