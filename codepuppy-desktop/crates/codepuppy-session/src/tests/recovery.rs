//! The admission recovery mapping must equal the frozen recovery table, entry for entry.

use codepuppy_contracts::session::{AmbiguousSendCause, DefiniteSendError};

use crate::recovery::{PromptRecoveryAction, ambiguous_recovery, definite_recovery};

const RECOVERY_TABLE: &str = include_str!("../../../../../scripts/native-architecture/baseline/recovery.json");

/// `"key": "value"` pairs of the flat object `"<name>": { ... }` inside `PromptAdmission`.
fn admission_section(name: &str) -> Vec<(String, String)> {
    let admission = &RECOVERY_TABLE[RECOVERY_TABLE.find("\"PromptAdmission\": {").unwrap()..];
    let header = format!("\"{name}\": {{");
    let body = &admission[admission.find(&header).unwrap() + header.len()..];
    let body = &body[..body.find('}').unwrap()];
    body.split(',')
        .filter(|entry| !entry.trim().is_empty())
        .map(|entry| {
            let (key, value) = entry.split_once(':').unwrap();
            (key.trim().trim_matches('"').to_owned(), value.trim().trim_matches('"').to_owned())
        })
        .collect()
}

fn action(section: &[(String, String)], wire: &str) -> String {
    section.iter().find(|(key, _)| key == wire).map(|(_, value)| value.clone()).unwrap()
}

#[test]
fn definite_recovery_matches_the_table() {
    let errors = [
        ("conflict", DefiniteSendError::Conflict),
        ("invalid-request", DefiniteSendError::InvalidRequest),
        ("session-not-found", DefiniteSendError::SessionNotFound),
        ("selection-failed", DefiniteSendError::SelectionFailed),
    ];
    let table = admission_section("definite");
    assert_eq!(table.len(), errors.len(), "the table and the closed error set differ in size");
    for (wire, error) in errors {
        assert_eq!(definite_recovery(error).as_str(), action(&table, wire), "{wire}");
    }
}

#[test]
fn ambiguous_recovery_matches_the_table_and_never_resends() {
    let causes = [
        ("transport", AmbiguousSendCause::Transport),
        ("timeout", AmbiguousSendCause::Timeout),
        ("server-error", AmbiguousSendCause::ServerError),
    ];
    let table = admission_section("ambiguous");
    assert_eq!(table.len(), causes.len(), "the table and the wire cause set differ in size");
    for (wire, cause) in causes {
        assert_eq!(ambiguous_recovery(cause).as_str(), action(&table, wire), "{wire}");
    }
    // The local-durability cause is ambiguous too and is reconciled the same way.
    assert_eq!(
        ambiguous_recovery(AmbiguousSendCause::DurabilityUnconfirmed),
        PromptRecoveryAction::ReconcileByMessageId
    );
}
