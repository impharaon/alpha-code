//! The recovery mapping must equal the frozen recovery table, entry for entry.

use codepuppy_contracts::entities::AccountEpoch;
use codepuppy_contracts::models::{PreflightBlockReason, SelectedInvalidReason, SendBlockReason};

use crate::recovery::{RecoveryPage, preflight_recovery, selected_recovery};
use crate::{SendPress, Snapshot};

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

#[test]
fn a_blocked_send_leads_to_the_page_that_can_change_it() {
    let page = |block| Snapshot { send_block: block, ..Snapshot::initial(AccountEpoch::new(1)) }.send_recovery_page();
    for (block, expected) in [
        (SendBlockReason::Selected(SelectedInvalidReason::NeedsLogin), Some(RecoveryPage::Account)),
        (SendBlockReason::Selected(SelectedInvalidReason::NeedsCredit), Some(RecoveryPage::Account)),
        (SendBlockReason::Selected(SelectedInvalidReason::ProviderGone), None),
        (SendBlockReason::Preflight(PreflightBlockReason::NotReady), None),
        (SendBlockReason::Preflight(PreflightBlockReason::PlatformNeedsLogin), Some(RecoveryPage::SignIn)),
        (SendBlockReason::Preflight(PreflightBlockReason::NothingUsable), Some(RecoveryPage::SignIn)),
        (SendBlockReason::Preflight(PreflightBlockReason::ByokNotRegistered), None),
        (SendBlockReason::NoModel, None),
    ] {
        assert_eq!(page(Some(block)), expected, "{block:?}");
    }
    assert_eq!(page(None), None);
}

#[test]
fn a_send_without_a_target_always_names_what_stops_it() {
    let initial = Snapshot::initial(AccountEpoch::new(1));
    let not_ready = SendBlockReason::Preflight(PreflightBlockReason::NotReady);
    assert_eq!(initial.send_target(), Err(not_ready));
    let gone = SendBlockReason::Selected(SelectedInvalidReason::ProviderGone);
    assert_eq!(Snapshot { send_block: Some(gone), ..initial.clone() }.send_target(), Err(gone));
    // A snapshot that says nothing is not known yet; it never passes for one that can send.
    assert_eq!(Snapshot { send_block: None, ..initial }.send_target(), Err(not_ready));
}

/// What stops a message that may wait does not turn away who presses, and what is not known yet turns away nobody.
#[test]
fn a_press_of_send_is_taken_or_told_why_it_is_not() {
    let model = (Some(super::mref("deepseek-byok", "deepseek-chat")), None);
    let unregistered = SendBlockReason::Preflight(PreflightBlockReason::ByokNotRegistered);
    let gone = SendBlockReason::Selected(SelectedInvalidReason::ProviderGone);
    let may_wait = |reason| reason == unregistered;
    for (said, comes_to) in [
        (Some(Ok(())), SendPress::Goes(model.clone())),
        (None, SendPress::Waits(model.clone())),
        (Some(Err(unregistered)), SendPress::Waits(model.clone())),
        (Some(Err(gone)), SendPress::Stays(gone)),
    ] {
        assert_eq!(SendPress::of((model.clone(), said), may_wait), comes_to, "{said:?}");
    }
    assert_eq!(SendPress::of((model, Some(Err(unregistered))), |_| false), SendPress::Stays(unregistered));
}
