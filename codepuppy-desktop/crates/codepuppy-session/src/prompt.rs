//! Prompt submission preparation (`promptSubmission` in `engine-client.ts`): unchanged content
//! reuses the same pre-minted message id, any change mints a new one. The engine is idempotent
//! by message id (first arrival wins), so a user retry of unchanged content never duplicates.

use codepuppy_contracts::entities::{CanonicalDirectory, IdError, SessionId};
use codepuppy_contracts::models::{EngineModelRef, ReasoningVariantId};
use codepuppy_contracts::ports::IdMintPort;
use codepuppy_contracts::session::{PromptDelivery, PromptPartSnapshotV1, PromptSubmissionSnapshot};

/// Where a submission comes from; it fixes the queue delivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PromptOrigin {
    /// An ordinary send from the composer: always queued.
    Composer,
    /// "Insert now" from the session dock: steers the running turn.
    DockImmediateInsert,
}

impl PromptOrigin {
    /// The origin of a composer send while an answer may still be running: it follows the
    /// user's `general.followup` preference (`Queue` joins the queue, `Steer` inserts now).
    pub const fn for_followup(followup: PromptDelivery) -> PromptOrigin {
        match followup {
            PromptDelivery::Queue => Self::Composer,
            PromptDelivery::Steer => Self::DockImmediateInsert,
        }
    }

    pub const fn delivery(self) -> PromptDelivery {
        match self {
            Self::Composer => PromptDelivery::Queue,
            Self::DockImmediateInsert => PromptDelivery::Steer,
        }
    }
}

/// Content and destination of the next submission, before its ids are assigned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptInput {
    pub directory: CanonicalDirectory,
    /// `None` starts a new session; its id is minted with the submission.
    pub session_id: Option<SessionId>,
    pub origin: PromptOrigin,
    pub text: String,
    pub parts: Vec<PromptPartSnapshotV1>,
    pub agent: Option<String>,
    pub model: Option<EngineModelRef>,
    pub variant: Option<ReasoningVariantId>,
}

/// Same destination and content. A new-session input matches the previous submission of the
/// same draft, whose session id was minted for it. Delivery is not content.
fn same_content(previous: &PromptSubmissionSnapshot, next: &PromptInput) -> bool {
    let same_session = match &next.session_id {
        Some(session) => previous.session_id.as_ref() == Some(session),
        None => previous.session_id.is_some(),
    };
    same_session
        && previous.directory == next.directory
        && previous.text == next.text
        && previous.parts == next.parts
        && previous.agent == next.agent
        && previous.model == next.model
        && previous.variant == next.variant
}

/// Assigns the submission ids. `previous` must be the last submission prepared for the same
/// draft. Unchanged content reuses its session and message ids (only the delivery follows the
/// new origin); any change mints a new message id. A new session keeps the id minted for it
/// while the directory is unchanged, so an unconfirmed creation is never duplicated.
pub fn prepare_submission(
    previous: Option<&PromptSubmissionSnapshot>,
    next: PromptInput,
    ids: &dyn IdMintPort,
) -> Result<PromptSubmissionSnapshot, IdError> {
    let delivery = next.origin.delivery();
    if let Some(previous) = previous.filter(|previous| same_content(previous, &next)) {
        return Ok(PromptSubmissionSnapshot { delivery, ..previous.clone() });
    }
    let pending_session = previous
        .filter(|previous| previous.directory == next.directory)
        .and_then(|previous| previous.session_id.clone());
    let session_id = match (next.session_id, pending_session) {
        (Some(session), _) | (None, Some(session)) => session,
        (None, None) => ids.mint_session_id()?,
    };
    Ok(PromptSubmissionSnapshot {
        message_id: ids.mint_message_id()?,
        session_id: Some(session_id),
        directory: next.directory,
        delivery,
        text: next.text,
        parts: next.parts,
        agent: next.agent,
        model: next.model,
        variant: next.variant,
    })
}
