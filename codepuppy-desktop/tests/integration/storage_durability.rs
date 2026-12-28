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

#[test]
fn platform_sealer_and_credential_file_store_roundtrip_and_reject_tampering_without_side_effects() {
    use codepuppy_account::{ByokKeyTable, CredentialRecord, Ports as AccountPorts};
    use codepuppy_contracts::models::ProviderId;
    use codepuppy_contracts::primitives::Redacted;
    use codepuppy_platform::OsSecretSource;
    use codepuppy_platform::credentials::{InMemoryMasterKeyStore, KeyStoreLabel, PlatformCredentialSealer};
    use std::sync::Arc;

    let root = Root::new("sealer-roundtrip");
    let keys = Arc::new(InMemoryMasterKeyStore::new());
    let label = KeyStoreLabel::new("codepuppy.test", "dev-root").unwrap();
    let sealer = Arc::new(PlatformCredentialSealer::new(keys, label, Arc::new(OsSecretSource)));
    let composed = codepuppy_desktop::compose_with_sealer(
        &root.layout(),
        &EngineStorageRoots::IsolatedUnderDataRoot,
        sealer.clone(),
    )
    .unwrap()
    .with_package_sealer(sealer);

    let provider = ProviderId::new("deepseek").unwrap();
    let mut table = ByokKeyTable::default();
    table.set(provider.clone(), Redacted::new(String::from("sk-test-secret-key"))).unwrap();
    composed.credentials.store(CredentialRecord::ByokKeys(&table)).unwrap();

    let byok_path = composed.layout.path(LayoutKey::ByokKeys);
    let raw_on_disk = fs::read_to_string(byok_path).unwrap();
    assert!(!raw_on_disk.contains("sk-test-secret-key"), "sealed file must never hold plaintext");

    let report = composed.credentials.read_restored();
    assert!(report.unreadable.is_empty());
    assert_eq!(
        report.restored.byok.key(&provider).map(Redacted::expose_secret).map(String::as_str),
        Some("sk-test-secret-key"),
    );

    // Tamper the sealed envelope in place: read_restored must report ByokKeys unreadable and leave the file intact.
    let mut tampered = raw_on_disk.into_bytes();
    if let Some(pos) = tampered.windows(5).position(|w| w == b"\"enc\"") {
        let idx = pos + 8;
        tampered[idx] = if tampered[idx] == b'A' { b'B' } else { b'A' };
    }
    fs::write(byok_path, &tampered).unwrap();
    let after_tamper = composed.credentials.read_restored();
    assert_eq!(after_tamper.unreadable, vec![LayoutKey::ByokKeys]);
    assert_eq!(fs::read(byok_path).unwrap(), tampered, "tampered credential file must not be renamed or overwritten");
}
