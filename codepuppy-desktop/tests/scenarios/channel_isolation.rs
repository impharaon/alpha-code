//! Scenario: two channels and two clients on one machine never share preferences or an
//! engine session database (D3, AC-16).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;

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
    let dev = codepuppy_desktop::compose(&layout(BuildChannel::Dev, "dev"), &EngineStorageRoots::IsolatedUnderDataRoot)
        .unwrap();
    let beta =
        codepuppy_desktop::compose(&layout(BuildChannel::Beta, "beta"), &EngineStorageRoots::IsolatedUnderDataRoot)
            .unwrap();
    for key in LayoutKey::ALL {
        assert_ne!(dev.layout.path(key), beta.layout.path(key), "{key:?}");
    }
    let (a, b) = (&dev.engine_storage.database, &beta.engine_storage.database);
    assert_ne!(a, b);
    assert!(a.starts_with(scenario_path(&["dev"])) && b.starts_with(scenario_path(&["beta"])));
}

#[test]
fn packaged_xdg_storage_is_partitioned_by_channel() {
    let roots = EngineStorageRoots::Xdg {
        data_home_base: scenario_path(&["home", ".local", "share"]),
        cache_home_base: scenario_path(&["home", ".cache"]),
        state_home_base: scenario_path(&["home", ".local", "state"]),
    };
    let prod = codepuppy_desktop::compose(&layout(BuildChannel::Prod, "prod"), &roots).unwrap();
    let beta = codepuppy_desktop::compose(&layout(BuildChannel::Beta, "beta"), &roots).unwrap();
    assert_ne!(prod.engine_storage.database, beta.engine_storage.database);
    assert!(prod.engine_storage.config.starts_with(scenario_path(&["prod"])));
}
