//! Shared golden vector: the empty-root settings example equals the native defaults.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

use codepuppy_contracts::settings::{ColorScheme, UserSettingsV1};
use serde_json::Value;

fn example() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../scripts/native-architecture/baseline/settings.example.json");
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn settings_example_decodes_to_native_defaults() {
    let decoded: UserSettingsV1 = serde_json::from_str(&example()).unwrap();
    let mut expected = UserSettingsV1::default();
    // The frozen baseline sample predates the showCustomAgents=true default.
    expected.ui.general.show_custom_agents = false;
    assert_eq!(decoded, expected);
}

#[test]
fn native_defaults_encode_to_the_settings_example() {
    let mut expected: Value = serde_json::from_str(&example()).unwrap();
    // A document without a colour scheme means this one, and so does the sample until it names it.
    let appearance = expected["ui"]["appearance"].as_object_mut().unwrap();
    appearance.entry("colorScheme").or_insert_with(|| Value::from("system"));
    expected["ui"]["general"]["showCustomAgents"] = Value::from(true);
    let encoded = serde_json::to_value(UserSettingsV1::default()).unwrap();
    assert_eq!(encoded, expected);
}

#[test]
fn a_colour_scheme_is_one_of_three_and_missing_means_the_system() {
    let with = |scheme: Option<&str>| {
        let mut document: Value = serde_json::from_str(&example()).unwrap();
        let appearance = document["ui"]["appearance"].as_object_mut().unwrap();
        appearance.remove("colorScheme");
        appearance.extend(scheme.map(|scheme| (String::from("colorScheme"), Value::from(scheme))));
        serde_json::from_value::<UserSettingsV1>(document).map(|settings| settings.ui.appearance.color_scheme)
    };
    for (scheme, read) in [
        (None, ColorScheme::System),
        (Some("system"), ColorScheme::System),
        (Some("light"), ColorScheme::Light),
        (Some("dark"), ColorScheme::Dark),
    ] {
        assert_eq!(with(scheme).unwrap(), read);
    }
    assert!(with(Some("sepia")).is_err());
}

#[test]
fn followup_rejects_unknown_delivery() {
    let mut document: Value = serde_json::from_str(&example()).unwrap();
    document["ui"]["general"]["followup"] = Value::from("later");
    assert!(serde_json::from_value::<UserSettingsV1>(document).is_err());
}
