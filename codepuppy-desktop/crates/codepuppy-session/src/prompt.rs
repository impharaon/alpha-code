//! Prompt submission preparation (`promptSubmission` in `engine-client.ts`): unchanged content
//! reuses the same pre-minted message id, any change mints a new one. The engine is idempotent
//! by message id (first arrival wins), so a user retry of unchanged content never duplicates.

use codepuppy_contracts::entities::{CanonicalDirectory, IdError, SessionId};
use codepuppy_contracts::models::{EngineModelRef, ReasoningVariantId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::IdMintPort;
use codepuppy_contracts::session::{PromptDelivery, PromptPartSnapshotV1, PromptSubmissionSnapshot};

use crate::composer::ENGINE_AGENT;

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
    /// What the chat shows as the tier of this submission.
    pub tier: Option<PermissionTier>,
    pub model: Option<EngineModelRef>,
    pub variant: Option<ReasoningVariantId>,
}

/// Same destination and content. A new-session input matches the previous submission of the
/// same draft, whose session id was minted for it. Delivery and tier are not content.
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
/// draft. Unchanged content reuses its session and message ids (only the delivery and the tier are
/// those of now); any change mints a new message id. A new session keeps the id minted for it
/// while the directory is unchanged, so an unconfirmed creation is never duplicated.
pub fn prepare_submission(
    previous: Option<&PromptSubmissionSnapshot>,
    next: PromptInput,
    ids: &dyn IdMintPort,
) -> Result<PromptSubmissionSnapshot, IdError> {
    let delivery = next.origin.delivery();
    if let Some(previous) = previous.filter(|previous| same_content(previous, &next)) {
        return Ok(PromptSubmissionSnapshot { delivery, tier: next.tier, ..previous.clone() });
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
        tier: next.tier,
        model: next.model,
        variant: next.variant,
    })
}

/// The agent to put in force before `submission` goes to a session that has `current`. The tier the user sees is
/// the one their message runs in, whatever an earlier message that was not sent after all left behind. `None`:
/// the session has the right one, or nobody knows which that is.
pub fn agent_to_select<'a>(submission: &'a PromptSubmissionSnapshot, current: Option<&str>) -> Option<&'a str> {
    let of_tier = || agent_of_tier(submission.tier?, current);
    submission.agent.as_deref().or_else(of_tier).filter(|agent| current != Some(*agent))
}

/// The agent that works in `tier` in a session that has `current`. One that was never given an agent works as the
/// engine's own, so that is not named to it.
pub fn agent_of_tier(tier: PermissionTier, current: Option<&str>) -> Option<&'static str> {
    tier.agent_name().or_else(|| current.map(|_| ENGINE_AGENT))
}
