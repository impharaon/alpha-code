//! Recovery actions for prompt admission failures, as frozen in the recovery table
//! (`scripts/native-architecture/baseline/recovery.json`, section `PromptAdmission`).

use codepuppy_contracts::session::{AmbiguousSendCause, DefiniteSendError};

/// What the user is offered after a submission was not admitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PromptRecoveryAction {
    KeepDraftShowConflict,
    KeepDraftCorrectInput,
    ReturnToSessionRecovery,
    KeepDraftCheckSelection,
    /// The outcome is unknown: check by the original message id, never resend automatically.
    ReconcileByMessageId,
}

impl PromptRecoveryAction {
    /// Wire name used by the recovery table.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::KeepDraftShowConflict => "keep-draft-show-conflict",
            Self::KeepDraftCorrectInput => "keep-draft-correct-input",
            Self::ReturnToSessionRecovery => "return-to-session-recovery",
            Self::KeepDraftCheckSelection => "keep-draft-check-selection",
            Self::ReconcileByMessageId => "reconcile-by-message-id",
        }
    }
}

/// Recovery for a definite refusal; the draft is always kept.
pub const fn definite_recovery(error: DefiniteSendError) -> PromptRecoveryAction {
    match error {
        DefiniteSendError::Conflict => PromptRecoveryAction::KeepDraftShowConflict,
        DefiniteSendError::InvalidRequest => PromptRecoveryAction::KeepDraftCorrectInput,
        DefiniteSendError::SessionNotFound => PromptRecoveryAction::ReturnToSessionRecovery,
        DefiniteSendError::SelectionFailed => PromptRecoveryAction::KeepDraftCheckSelection,
    }
}

/// Recovery for an ambiguous outcome: always read-only reconciliation by message id.
pub const fn ambiguous_recovery(cause: AmbiguousSendCause) -> PromptRecoveryAction {
    match cause {
        AmbiguousSendCause::Transport
        | AmbiguousSendCause::Timeout
        | AmbiguousSendCause::ServerError
        | AmbiguousSendCause::DurabilityUnconfirmed => PromptRecoveryAction::ReconcileByMessageId,
    }
}
