//! Prompt submission contract (design §4.3, `engine-client.ts`). An unconfirmed submission is
//! reconciled read-only by its pre-minted message id and is never resent automatically.

use serde::{Deserialize, Serialize};

pub use crate::entities::ElicitationRequestId;
use crate::entities::{CanonicalDirectory, MessageId, SessionId};
use crate::models::{EngineModelRef, ReasoningVariantId};
use crate::permissions::PermissionTier;
use crate::primitives::{AmbiguousCause, MutationFailure};

mod comments;
mod elicitation;
mod failure;
mod installs;
mod results;

pub use comments::{ChangeSide, CommentId, CommentedLine, SentComment};
pub use elicitation::{
    ElicitationAnswer, ElicitationCondition, ElicitationField, ElicitationFieldKind, ElicitationNumber,
    ElicitationOperator, ElicitationOption, ElicitationOwner, ElicitationPrompt, ElicitationResolution,
    ElicitationTextFormat, ElicitationTextRules, ElicitationValue, NonFiniteNumber,
};
pub use failure::{FailureCause, KeptIn, NetLayer};
pub use installs::{InstallCall, InstallStage};
pub use results::{
    AnsweredQuestion, ChangedRow, Excerpt, FileFate, FoundLine, FoundPage, GivenFile, GivenFrom, LineChange,
    PlannedTask, StepFile, StepResult, TaskState,
};

/// How a prompt joins the session queue. Ordinary sends are always `Queue`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PromptDelivery {
    Queue,
    Steer,
}

/// The engine definitely refused the submission; the draft is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "kebab-case")]
pub enum DefiniteSendError {
    #[error("the submission conflicts with the session state")]
    Conflict,
    #[error("the submission was invalid")]
    InvalidRequest,
    #[error("the session no longer exists")]
    SessionNotFound,
    #[error("the model or agent selection failed")]
    SelectionFailed,
}

/// Why the outcome of a submission is unknown.
pub type AmbiguousSendCause = AmbiguousCause;

/// Failure of a prompt submission: definite refusal or ambiguous outcome keyed by message id.
pub type SendFailure = MutationFailure<DefiniteSendError>;

/// Result of one submission attempt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum PromptAdmission {
    Admitted,
    Rejected { failure: SendFailure },
}

/// One part of a submitted prompt (R1: closed, versioned shape instead of `unknown[]`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum PromptPartSnapshotV1 {
    Text {
        text: String,
    },
    File {
        mime: String,
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filename: Option<String>,
    },
    /// The subagent the user asked for in the message. Its text shows it as `text`, from `start` to `end`
    /// in the units JavaScript counts in.
    Agent {
        name: String,
        start: usize,
        end: usize,
        text: String,
    },
    /// The user picked what the text calls by its name, so it is this and nothing else of the name.
    Call {
        kind: CallKind,
    },
    /// The user pressed that the last turn is to go on. The text says so to the model, and nobody wrote it.
    GoesOn,
}

/// What a message calls by the name after its `/`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CallKind {
    /// The model reads it, and what is said to it is the message.
    Skill,
    /// The engine makes the message of it.
    Command,
}

/// Content and destination of a submission. One that is sent again as it was reuses the same message id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptSubmissionSnapshot {
    pub message_id: MessageId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    pub directory: CanonicalDirectory,
    pub delivery: PromptDelivery,
    pub text: String,
    pub parts: Vec<PromptPartSnapshotV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The tier its chat showed as it was sent. `None`: the chat showed none and goes on as the engine has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<PermissionTier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<EngineModelRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<ReasoningVariantId>,
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn admission_failures_match_the_recovery_table() {
        let definite = PromptAdmission::Rejected { failure: SendFailure::definite(DefiniteSendError::SessionNotFound) };
        assert_eq!(
            serde_json::to_string(&definite).unwrap(),
            r#"{"kind":"rejected","failure":{"kind":"definite","error":"session-not-found"}}"#
        );
        let ambiguous = PromptAdmission::Rejected {
            failure: SendFailure::Ambiguous {
                correlation_id: String::from("msg_1"),
                cause: AmbiguousCause::ServerError,
            },
        };
        assert_eq!(
            serde_json::to_string(&ambiguous).unwrap(),
            r#"{"kind":"rejected","failure":{"kind":"ambiguous","correlationId":"msg_1","cause":"server-error"}}"#
        );
        assert_eq!(serde_json::to_string(&PromptDelivery::Queue).unwrap(), "\"queue\"");
    }
}
