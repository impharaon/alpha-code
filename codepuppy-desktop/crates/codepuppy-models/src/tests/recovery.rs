//! The recovery mapping must equal the frozen recovery table, entry for entry.

use codepuppy_contracts::models::{PreflightBlockReason, SelectedInvalidReason};

use crate::recovery::{preflight_recovery, selected_recovery};

const RECOVERY_TABLE: &str = include_str!("../../../../../scripts/native-architecture/baseline/recovery.json");

/// `"key": "value"` pairs of the flat object `"<name>": { ... }` in the recovery table.
fn section(name: &str) -> Vec<(String, String)> {
    let header = format!("\"{name}\": {{");
    let start = RECOVERY_TABLE.find(&header).map(|at| at + header.len()).unwrap();
    let body = &RECOVERY_TABLE[start..];
    let body = &body[..body.find('}').unwrap()];
    body.split(',')
        .filter(|entry| !entry.trim().is_empty())
        .map(|entry| {
            let (key, value) = entry.split_once(':').unwrap();
            (key.trim().trim_matches('"').to_owned(), value.trim().trim_matches('"').to_owned())
        })
        .collect()
}

#[test]
fn selected_verdict_recovery_matches_the_table() {
    let reasons = [
        ("needs-login", SelectedInvalidReason::NeedsLogin),
        ("needs-credit", SelectedInvalidReason::NeedsCredit),
        ("provider-gone", SelectedInvalidReason::ProviderGone),
    ];
    let expected = section("SelectedVerdict");
    assert_eq!(expected.len(), reasons.len(), "the table and the closed reason set differ in size");
    for (wire, reason) in reasons {
        let (_, action) = expected.iter().find(|(key, _)| key == wire).unwrap();
        assert_eq!(selected_recovery(reason).as_str(), action, "{wire}");
    }
}

#[test]
fn preflight_recovery_matches_the_table() {
    let reasons = [
        ("not-ready", PreflightBlockReason::NotReady),
        ("platform-needs-login", PreflightBlockReason::PlatformNeedsLogin),
        ("nothing-usable", PreflightBlockReason::NothingUsable),
        ("byok-not-registered", PreflightBlockReason::ByokNotRegistered),
    ];
    let expected = section("PreflightBlockReason");
    assert_eq!(expected.len(), reasons.len(), "the table and the closed reason set differ in size");
    for (wire, reason) in reasons {
        let (_, action) = expected.iter().find(|(key, _)| key == wire).unwrap();
        assert_eq!(preflight_recovery(reason).as_str(), action, "{wire}");
    }
}
