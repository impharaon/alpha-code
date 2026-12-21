//! Real-file integration of the settings store: side-effect-free reads, atomic owner-only
//! commits through the platform hardening, and no temporary files left behind.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::path::PathBuf;

use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots, LayoutKey};
use codepuppy_contracts::settings::UserSettingsV1;
use codepuppy_contracts::storage::RawReadOutcome;
use codepuppy_settings::Ports;

struct Root(PathBuf);

impl Root {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("cp-t01-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        Self(path)
    }

    fn layout(&self) -> DataRootLayout {
        DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(self.0.clone()).unwrap() }
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn first_read_of_a_clean_root_is_missing_and_creates_nothing() {
    let root = Root::new("clean");
    let composed = codepuppy_desktop::compose(&root.layout(), &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
    assert_eq!(composed.settings.read_document(), Ok(RawReadOutcome::Missing));
    assert!(!root.0.exists(), "composition and reads must not touch the disk");
}

#[test]
fn commit_is_atomic_owner_only_and_reads_back_exactly() {
    let root = Root::new("commit");
    let composed = codepuppy_desktop::compose(&root.layout(), &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
    let bytes = serde_json::to_vec_pretty(&UserSettingsV1::default()).unwrap();
    composed.settings.commit_document(&bytes).unwrap();
    assert_eq!(composed.settings.read_document(), Ok(RawReadOutcome::Bytes(bytes.clone())));

    let settings_path = composed.layout.path(LayoutKey::Settings);
    if let Some(owner_only) = codepuppy_platform::owner_only_effective(settings_path).unwrap() {
        assert!(owner_only, "settings must be owner-only");
    }
    let names: Vec<String> =
        fs::read_dir(&root.0).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    assert_eq!(names, [settings_path.file_name().unwrap().to_string_lossy().into_owned()]);
}

#[test]
fn corrupt_document_is_read_verbatim_and_never_quarantined() {
    let root = Root::new("corrupt");
    let composed = codepuppy_desktop::compose(&root.layout(), &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
    let path = composed.layout.path(LayoutKey::Settings);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, b"{\"v\":1,").unwrap();
    assert_eq!(composed.settings.read_document(), Ok(RawReadOutcome::Bytes(b"{\"v\":1,".to_vec())));
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 1, "no renamed or repaired copy may appear");
}
