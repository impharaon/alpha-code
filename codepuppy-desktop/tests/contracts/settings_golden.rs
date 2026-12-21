//! Shared golden vector: the empty-root settings example equals the native defaults.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

use codepuppy_contracts::settings::UserSettingsV1;
use serde_json::Value;

fn example() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../scripts/native-architecture/baseline/settings.example.json");
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn settings_example_decodes_to_native_defaults() {
    let decoded: UserSettingsV1 = serde_json::from_str(&example()).unwrap();
    assert_eq!(decoded, UserSettingsV1::default());
}

#[test]
fn native_defaults_encode_to_the_settings_example() {
    let expected: Value = serde_json::from_str(&example()).unwrap();
    let encoded = serde_json::to_value(UserSettingsV1::default()).unwrap();
    assert_eq!(encoded, expected);
}

#[test]
fn followup_rejects_unknown_delivery() {
    let mut document: Value = serde_json::from_str(&example()).unwrap();
    document["ui"]["general"]["followup"] = Value::from("later");
    assert!(serde_json::from_value::<UserSettingsV1>(document).is_err());
}
