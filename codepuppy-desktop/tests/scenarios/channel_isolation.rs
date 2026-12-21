//! Scenario: two channels and two clients on one machine never share preferences or an
//! engine session database (D3, AC-16).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;

use codepuppy_contracts::entities::EnginePurpose;
use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots, LayoutKey};

/// An absolute path on every platform: the system temporary directory joined with `parts`.
fn scenario_path(parts: &[&str]) -> PathBuf {
    parts.iter().fold(std::env::temp_dir().join("cp-scn"), |path, part| path.join(part))
}

fn layout(channel: BuildChannel, root: &str) -> DataRootLayout {
    let path = scenario_path(&[root]);
    assert!(path.is_absolute());
    DataRootLayout { channel, root: DataRoot::new(path).unwrap() }
}

#[test]
fn channels_resolve_disjoint_roots_and_engine_storage() {
    let dev = codepuppy_desktop::compose(
        &layout(BuildChannel::Dev, "dev"),
        &EngineStorageRoots::IsolatedUnderDataRoot,
    )
    .unwrap();
    let beta = codepuppy_desktop::compose(
        &layout(BuildChannel::Beta, "beta"),
        &EngineStorageRoots::IsolatedUnderDataRoot,
    )
    .unwrap();
    for key in LayoutKey::ALL {
        assert_ne!(dev.layout.path(key), beta.layout.path(key), "{key:?}");
    }
    for purpose in EnginePurpose::ALL {
        let a = dev.engine_storage.for_purpose(purpose);
        let b = beta.engine_storage.for_purpose(purpose);
        assert_ne!(a.database, b.database);
        assert!(a.database.starts_with(scenario_path(&["dev"])) && b.database.starts_with(scenario_path(&["beta"])));
    }
}

#[test]
fn packaged_xdg_storage_is_partitioned_by_channel_and_purpose() {
    let roots = EngineStorageRoots::Xdg {
        data_home_base: scenario_path(&["home", ".local", "share"]),
        cache_home_base: scenario_path(&["home", ".cache"]),
        state_home_base: scenario_path(&["home", ".local", "state"]),
    };
    let prod = codepuppy_desktop::compose(&layout(BuildChannel::Prod, "prod"), &roots).unwrap();
    let beta = codepuppy_desktop::compose(&layout(BuildChannel::Beta, "beta"), &roots).unwrap();
    let databases = [
        prod.engine_storage.interactive.database.clone(),
        prod.engine_storage.automation.database.clone(),
        beta.engine_storage.interactive.database.clone(),
        beta.engine_storage.automation.database.clone(),
    ];
    let unique: std::collections::BTreeSet<_> = databases.iter().collect();
    assert_eq!(unique.len(), 4);
    assert!(prod.engine_storage.interactive.config.starts_with(scenario_path(&["prod"])));
}
