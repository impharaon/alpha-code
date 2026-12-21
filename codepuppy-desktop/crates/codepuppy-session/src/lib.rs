//! Session domain: drafts, prompt admission and message projection (writers
//! `message-projection`, `media-attachment-prefetch`). Design §4.2, §4.3.
//!
//! A submission is sent once. An ambiguous outcome is reconciled read-only by the
//! pre-minted message id and is never resent automatically (S2).
#![forbid(unsafe_code)]

pub mod prompt;
pub mod recovery;
pub mod service;

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{IdError, MessageId, SessionId, WindowId, WorkspaceId};
use codepuppy_contracts::models::{EngineModelRef, ReasoningVariantId};
use codepuppy_contracts::session::{
    AmbiguousSendCause, DefiniteSendError, PromptAdmission, PromptPartSnapshotV1, PromptSubmissionSnapshot,
};

pub use prompt::{PromptInput, PromptOrigin, prepare_submission};
pub use recovery::{PromptRecoveryAction, ambiguous_recovery, definite_recovery};
pub use service::{SessionService, SubmitOutcome};

/// Draft key: one draft per window, workspace and session (`None` = a new session), so windows
/// never overwrite or clear each other's drafts.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DraftKey {
    pub window: WindowId,
    pub workspace: WorkspaceId,
    pub session: Option<SessionId>,
}

/// A file attached to a draft, by reference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachmentRef {
    pub mime: String,
    pub url: String,
    pub filename: Option<String>,
}

/// Editable content of one draft. The default value is "no draft".
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Draft {
    pub text: String,
    pub attachments: Vec<AttachmentRef>,
    pub agent: Option<String>,
    pub model: Option<EngineModelRef>,
    pub variant: Option<ReasoningVariantId>,
}

impl Draft {
    /// The attachments as submission parts, in draft order.
    pub fn parts(&self) -> Vec<PromptPartSnapshotV1> {
        self.attachments
            .iter()
            .map(|attachment| PromptPartSnapshotV1::File {
                mime: attachment.mime.clone(),
                url: attachment.url.clone(),
                filename: attachment.filename.clone(),
            })
            .collect()
    }
}

/// Why a kept submission was not admitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmissionState {
    /// The engine definitely refused it.
    Rejected { error: DefiniteSendError },
    /// The outcome is unknown; it is reconciled by message id, never resent automatically.
    Unconfirmed { cause: AmbiguousSendCause },
}

/// A submission that was not admitted, with the draft content it was sent from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubmissionRecord {
    pub key: DraftKey,
    pub submission: PromptSubmissionSnapshot,
    /// The draft at send time; only this exact draft is cleared once admitted.
    pub confirmed: Draft,
    pub state: SubmissionState,
}

impl SubmissionRecord {
    pub const fn recovery(&self) -> PromptRecoveryAction {
        match self.state {
            SubmissionState::Rejected { error } => definite_recovery(error),
            SubmissionState::Unconfirmed { cause } => ambiguous_recovery(cause),
        }
    }
}

/// Immutable view published to windows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub drafts: BTreeMap<DraftKey, Draft>,
    /// Submissions not admitted (refused or unconfirmed), keyed by message id.
    pub submissions: BTreeMap<MessageId, SubmissionRecord>,
    /// The last submission prepared for each draft; its ids are reused for unchanged content.
    pub latest: BTreeMap<DraftKey, MessageId>,
    /// Admitted messages per session, each recorded once, in admission order.
    pub admitted: BTreeMap<SessionId, Vec<MessageId>>,
}

impl Snapshot {
    pub fn latest_submission(&self, key: &DraftKey) -> Option<&SubmissionRecord> {
        self.latest.get(key).and_then(|message_id| self.submissions.get(message_id))
    }

    /// Submissions whose outcome is still unknown.
    pub fn unsettled(&self) -> impl Iterator<Item = &SubmissionRecord> {
        self.submissions.values().filter(|record| matches!(record.state, SubmissionState::Unconfirmed { .. }))
    }

    pub fn is_admitted(&self, message_id: &MessageId) -> bool {
        self.admitted.values().any(|messages| messages.contains(message_id))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    EditDraft {
        key: DraftKey,
        text: String,
    },
    SetDraftAttachments {
        key: DraftKey,
        attachments: Vec<AttachmentRef>,
    },
    SetDraftModel {
        key: DraftKey,
        model: Option<EngineModelRef>,
        variant: Option<ReasoningVariantId>,
    },
    SetDraftAgent {
        key: DraftKey,
        agent: Option<String>,
    },
    DiscardDraft {
        key: DraftKey,
    },
    /// An admission outcome learned outside a submit call (event stream); replays are idempotent.
    AdmissionSettled {
        message_id: MessageId,
        admission: PromptAdmission,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error("no draft exists for this window, workspace and session")]
    NoDraft,
    #[error("no submission has this message id")]
    UnknownSubmission,
    #[error(transparent)]
    IdMint(#[from] IdError),
}

/// Result of a read-only reconciliation of an ambiguous submission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReconcileOutcome {
    Accepted,
    Absent,
    StillUnknown,
}

/// Sends one submission to the engine and reports its admission.
pub trait PromptTransportPort: Send + Sync {
    fn submit(&self, submission: &PromptSubmissionSnapshot) -> PromptAdmission;
}

/// Read-only check whether a message was admitted (inbox, exact message read, in-flight
/// events). Reading nothing is not proof of absence.
pub trait PromptReconcilePort: Send + Sync {
    fn probe_admitted(&self, session: &SessionId, message: &MessageId) -> ReconcileOutcome;
}

/// Engine operations the session domain needs.
pub trait Ports: PromptTransportPort + PromptReconcilePort {}

impl<T: PromptTransportPort + PromptReconcilePort> Ports for T {}

#[cfg(test)]
mod tests;
