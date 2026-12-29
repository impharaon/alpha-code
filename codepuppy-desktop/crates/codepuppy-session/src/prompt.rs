//! Prompt submission preparation: what a press of send makes of a draft.

use std::path::Path;

use codepuppy_contracts::entities::{CanonicalDirectory, IdError, MessageId, SessionId};
use codepuppy_contracts::models::{EngineModelRef, ReasoningVariantId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::IdMintPort;
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::session::{PromptDelivery, PromptPartSnapshotV1, PromptSubmissionSnapshot};
use serde::{Deserialize, Serialize};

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
    /// The message it is another attempt of. `None`: one of its own, whose id is made with the submission.
    pub message_id: Option<MessageId>,
    pub directory: CanonicalDirectory,
    /// `None` starts a new session whose id is made with the submission.
    pub session_id: Option<SessionId>,
    pub origin: PromptOrigin,
    pub text: String,
    pub parts: Vec<PromptPartSnapshotV1>,
    /// The execution agent sent to the engine, by the present tier and the agent the user picked.
    pub agent: Option<String>,
    /// What the chat shows as the tier of this submission.
    pub tier: Option<PermissionTier>,
    pub model: Option<EngineModelRef>,
    pub variant: Option<ReasoningVariantId>,
}

/// The `file://` address of an absolute path: `/work/图 1.png` is `file:///work/%E5%9B%BE%201.png`,
/// `C:\work\a.png` is `file:///C:/work/a.png` and `\\server\share\a.png` is
/// `file://server/share/a.png`.
pub fn file_url(path: &str) -> String {
    let plain = if path.starts_with('/') { path.to_owned() } else { path.replace('\\', "/") };
    let lead = match plain.as_str() {
        share if share.starts_with("//") => "file:",
        rooted if rooted.starts_with('/') => "file://",
        _ => "file:///",
    };
    let mut url = String::from(lead);
    for byte in plain.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/:".contains(&byte) {
            url.push(char::from(byte));
        } else {
            url.push_str(&format!("%{byte:02X}"));
        }
    }
    url
}

/// The address of the file at `path` of `folder`.
pub fn address_in(folder: &CanonicalDirectory, path: &str) -> String {
    file_url(&Path::new(folder.as_str()).join(path).to_string_lossy())
}

/// What is known of a file as it was at one time: what the system said of it, and what was in it where that was read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileVersion {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told: Option<Sha256Digest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read: Option<Sha256Digest>,
    /// What was in it before, where nobody read it since the system says something else of it: that may be nothing new.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<Sha256Digest>,
}

impl From<Sha256Digest> for FileVersion {
    fn from(read: Sha256Digest) -> Self {
        Self { read: Some(read), ..Self::default() }
    }
}

fn is_one(was: Option<Sha256Digest>, now: Option<Sha256Digest>) -> bool {
    was.is_some() && was == now
}

impl FileVersion {
    /// Whether the file is known to be the same as it is `now`.
    pub fn is_still(self, now: Self) -> bool {
        is_one(self.told, now.told) || is_one(self.read, now.read)
    }

    /// What was in it as somebody read it last. A transcript that goes along with it is of that.
    pub(crate) fn last_read(self) -> Option<Sha256Digest> {
        self.read.or(self.before)
    }

    /// Whether nobody knows it to be another one `now`.
    pub(crate) fn may_be_still(self, now: Self) -> bool {
        match (self.last_read(), now.last_read()) {
            (Some(was), Some(now)) => was == now,
            _ => self.is_still(now),
        }
    }
}

/// Whether `after` agrees with `before` on a file's revision. `before == None` means the revision
/// was not known when the earlier attempt was sent, so a digest arriving later is "not known then",
/// not "changed".
pub(crate) fn same_revision(before: Option<&FileVersion>, after: Option<&FileVersion>) -> bool {
    match (before, after) {
        (Some(before), Some(after)) => before.is_still(*after),
        (None, _) => true,
        (Some(_), None) => false,
    }
}

/// Assigns the ids of a submission. That two say the same makes them no less two; another attempt of one keeps its id, by
/// which the engine takes it once, and says the delivery, the tier and the execution agent of now. A new chat gets its
/// session id with its first message.
pub fn prepare_submission(next: PromptInput, ids: &dyn IdMintPort) -> Result<PromptSubmissionSnapshot, IdError> {
    let session_id = match next.session_id {
        Some(session) => session,
        None => ids.mint_session_id()?,
    };
    let message_id = match next.message_id {
        Some(message) => message,
        None => ids.mint_message_id()?,
    };
    Ok(PromptSubmissionSnapshot {
        message_id,
        session_id: Some(session_id),
        directory: next.directory,
        delivery: next.origin.delivery(),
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
