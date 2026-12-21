//! Session domain: drafts, prompt admission and message projection (writers
//! `message-projection`, `media-attachment-prefetch`). Design §4.2, §4.3.
//!
//! A submission is sent once. An ambiguous outcome is reconciled read-only by the
//! pre-minted message id and is never resent automatically (S2).
#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{MessageId, SessionId, WindowId};
use codepuppy_contracts::session::{PromptAdmission, PromptSubmissionSnapshot};

/// Draft key: one draft per window and session, so windows never clear each other's drafts.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DraftKey {
    pub window: WindowId,
    pub session: SessionId,
}

/// Immutable view published to windows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub drafts: BTreeMap<DraftKey, String>,
    /// Submissions whose outcome is not yet settled, keyed by message id.
    pub unsettled: BTreeMap<MessageId, PromptSubmissionSnapshot>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    EditDraft { key: DraftKey, text: String },
    Submit { window: WindowId, submission: PromptSubmissionSnapshot },
    AdmissionSettled { message_id: MessageId, admission: PromptAdmission },
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error("a submission with this message id is already unsettled")]
    AlreadyUnsettled,
    #[error("no unsettled submission has this message id")]
    UnknownSubmission,
}

/// Result of a read-only reconciliation of an ambiguous submission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReconcileOutcome {
    Accepted,
    Absent,
    StillUnknown,
}

/// Engine operations the session domain needs.
pub trait Ports: Send + Sync {
    fn submit(&self, submission: &PromptSubmissionSnapshot) -> PromptAdmission;
    fn reconcile(&self, session: &SessionId, message: &MessageId) -> ReconcileOutcome;
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn drafts_are_keyed_per_window_and_session() {
        let session = SessionId::new("ses_1").unwrap();
        let mut snapshot = Snapshot::default();
        snapshot.drafts.insert(DraftKey { window: WindowId::new(1), session: session.clone() }, String::from("a"));
        snapshot.drafts.insert(DraftKey { window: WindowId::new(2), session }, String::from("b"));
        assert_eq!(snapshot.drafts.len(), 2);
    }
}
