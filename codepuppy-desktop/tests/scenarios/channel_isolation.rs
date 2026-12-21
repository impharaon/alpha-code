//! Scenario: two channels and two clients on one machine never share preferences or an
//! engine session database (D3, AC-16).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;

use codepuppy_contracts::entities::EnginePurpose;
use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots, LayoutKey};

fn layout(channel: BuildChannel, root: &str) -> DataRootLayout {
    DataRootLayout { channel, root: DataRoot::new(PathBuf::from(root)).unwrap() }
}

#[test]
fn channels_resolve_disjoint_roots_and_engine_storage() {
    let dev = codepuppy_desktop::compose(
        &layout(BuildChannel::Dev, "/tmp/cp-scn/dev"),
        &EngineStorageRoots::IsolatedUnderDataRoot,
    )
    .unwrap();
    let beta = codepuppy_desktop::compose(
        &layout(BuildChannel::Beta, "/tmp/cp-scn/beta"),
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
        assert!(a.database.starts_with("/tmp/cp-scn/dev") && b.database.starts_with("/tmp/cp-scn/beta"));
    }
}

#[test]
fn packaged_xdg_storage_is_partitioned_by_channel_and_purpose() {
    let roots = EngineStorageRoots::Xdg {
        data_home_base: PathBuf::from("/home/u/.local/share"),
        cache_home_base: PathBuf::from("/home/u/.cache"),
        state_home_base: PathBuf::from("/home/u/.local/state"),
    };
    let prod = codepuppy_desktop::compose(&layout(BuildChannel::Prod, "/tmp/cp-scn/prod"), &roots).unwrap();
    let beta = codepuppy_desktop::compose(&layout(BuildChannel::Beta, "/tmp/cp-scn/beta"), &roots).unwrap();
    let databases = [
        prod.engine_storage.interactive.database.clone(),
        prod.engine_storage.automation.database.clone(),
        beta.engine_storage.interactive.database.clone(),
        beta.engine_storage.automation.database.clone(),
    ];
    let unique: std::collections::BTreeSet<_> = databases.iter().collect();
    assert_eq!(unique.len(), 4);
    assert!(prod.engine_storage.interactive.config.starts_with("/tmp/cp-scn/prod"));
}
