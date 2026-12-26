//! Prompt submission preparation (`promptSubmission` in `engine-client.ts`): unchanged content
//! reuses the same pre-minted message id, any change mints a new one. The engine is idempotent
//! by message id (first arrival wins), so a user retry of unchanged content never duplicates.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{CanonicalDirectory, IdError, SessionId};
use codepuppy_contracts::models::{EngineModelRef, ReasoningVariantId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::IdMintPort;
use codepuppy_contracts::primitives::Sha256Digest;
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
    /// The agent the user explicitly picked (`None` counts as a pick). Part of message identity (U-39).
    pub picked_agent: Option<String>,
    /// The execution agent sent to the engine, computed anew from the present tier and `picked_agent`.
    pub agent: Option<String>,
    /// What the chat shows as the tier of this submission.
    pub tier: Option<PermissionTier>,
    pub model: Option<EngineModelRef>,
    pub variant: Option<ReasoningVariantId>,
    /// Content revisions of attachments in this submission, by attachment URL.
    pub attachment_revisions: BTreeMap<String, Sha256Digest>,
}

/// Previous submission of a draft, together with the draft-side identity facts (user-picked agent and
/// attachment revisions) kept outside the wire snapshot (U-39, design §4.12).
#[derive(Clone, Copy, Debug)]
pub struct PreviousSubmission<'a> {
    pub snapshot: &'a PromptSubmissionSnapshot,
    /// The agent the user picked when `snapshot` was sent (`SubmissionRecord::confirmed.agent`).
    pub picked_agent: Option<&'a str>,
    /// Content revisions of attachments when `snapshot` was sent (`SubmissionRecord::confirmed.revisions`).
    pub attachment_revisions: &'a BTreeMap<String, Sha256Digest>,
}

/// Whether `after` agrees with `before` on a file's revision. `before == None` means the revision
/// was not known when the earlier attempt was sent, so a digest arriving later is "not known then",
/// not "changed".
pub(crate) fn same_revision(before: Option<&Sha256Digest>, after: Option<&Sha256Digest>) -> bool {
    match (before, after) {
        (Some(a), Some(b)) => a == b,
        (None, _) => true,
        (Some(_), None) => false,
    }
}

/// Whether every attachment revision known when the earlier attempt was sent still matches `after`.
pub(crate) fn same_revisions(before: &BTreeMap<String, Sha256Digest>, after: &BTreeMap<String, Sha256Digest>) -> bool {
    before.iter().all(|(url, digest)| same_revision(Some(digest), after.get(url)))
}

/// Same destination and content. A new-session input matches the previous submission of the
/// same draft, whose session id was minted for it. Delivery, tier and the tier-derived execution
/// agent are not content; the agent the user picked (`picked_agent`) and attachment revisions are
/// (U-39, design §4.12). Identity is decided when send is pressed by comparing what is being sent
/// with what was sent, never by keystroke history.
fn same_content(previous: PreviousSubmission<'_>, next: &PromptInput) -> bool {
    let same_session = match &next.session_id {
        Some(session) => previous.snapshot.session_id.as_ref() == Some(session),
        None => previous.snapshot.session_id.is_some(),
    };
    same_session
        && previous.snapshot.directory == next.directory
        && previous.snapshot.text == next.text
        && previous.snapshot.parts == next.parts
        && same_revisions(previous.attachment_revisions, &next.attachment_revisions)
        && previous.picked_agent == next.picked_agent.as_deref()
        && previous.snapshot.model == next.model
        && previous.snapshot.variant == next.variant
}

/// Assigns the submission ids. `previous` must be the last submission prepared for the same
/// draft. Unchanged content reuses its session and message ids (delivery, tier and the tier-derived
/// execution agent are those of now); any content change mints a new message id. A new session keeps
/// the id minted for it while the directory is unchanged, so an unconfirmed creation is never duplicated.
pub fn prepare_submission(
    previous: Option<PreviousSubmission<'_>>,
    next: PromptInput,
    ids: &dyn IdMintPort,
) -> Result<PromptSubmissionSnapshot, IdError> {
    let delivery = next.origin.delivery();
    if let Some(previous) = previous.filter(|previous| same_content(*previous, &next)) {
        return Ok(PromptSubmissionSnapshot {
            delivery,
            agent: next.agent,
            tier: next.tier,
            ..previous.snapshot.clone()
        });
    }
    let pending_session = previous
        .map(|previous| previous.snapshot)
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
