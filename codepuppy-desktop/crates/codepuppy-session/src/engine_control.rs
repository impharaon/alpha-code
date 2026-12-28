//! The engine controls a session needs besides sending (design §6.7 `EngineControlPort`). The
//! session domain decides which controls its effects ask for; `codepuppy-engine` carries them out
//! and the composition root injects the port.

use codepuppy_contracts::entities::{CanonicalDirectory, CloudJobId, InboxItemId, MessageId, SessionId, TurnId};
use codepuppy_contracts::permissions::PermissionTier;

use crate::dock::SendNow;
use crate::{DockEffect, ElicitationReply, MediaKind, PrefetchEffect, PrefetchKey, SessionEffect};

/// One engine control the session domain or the page asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineControl {
    /// Stop the running turn.
    Interrupt { session: SessionId, turn: Option<TurnId> },
    /// Stop the command that went out as `message`, whatever it waits for, and the turn it began.
    StopCommand { session: SessionId, message: MessageId },
    /// End what the engine does in the chat now and go on with a queued follow-up.
    SendNow(SendNow),
    /// Withdraw a queued follow-up before it is delivered.
    CancelQueued { session: SessionId, item: InboxItemId },
    /// Call the chat `name`.
    Rename { session: SessionId, name: String },
    /// Delete the chat with everything said in it.
    Delete { session: SessionId },
    /// Take the chat back to before `message`, and the files with it. A running turn is stopped first. The next
    /// prompt discards what came after.
    Revert { session: SessionId, message: MessageId },
    /// Let a chat that was taken back go on from its end again.
    Unrevert { session: SessionId },
    /// Sum up the chat so far, which works in `directory`, to make room in the context of its model, switching
    /// the session to `tier` first when it may be in another tier; `None` where nobody here knows one.
    Compact { session: SessionId, directory: CanonicalDirectory, tier: Option<PermissionTier> },
    /// Start transcribing an attached audio or video file (#233).
    StartTranscript { key: PrefetchKey, kind: MediaKind, url: String },
    /// Stop the transcript of a file no draft holds any more.
    CancelTranscript { key: PrefetchKey, job: Option<CloudJobId> },
}

impl EngineControl {
    /// The folder of the chat a turn may begin in because of this, as it does because of a prompt.
    pub fn goes_on_in(&self) -> Option<&CanonicalDirectory> {
        match self {
            Self::SendNow(SendNow { directory, .. }) | Self::Compact { directory, .. } => Some(directory),
            _ => None,
        }
    }

    /// The chat it changes the course of: there it comes after what was pressed before, and what is pressed later after it.
    pub(crate) const fn place_in(&self) -> Option<&SessionId> {
        match self {
            Self::SendNow(SendNow { session, .. })
            | Self::Compact { session, .. }
            | Self::Revert { session, .. }
            | Self::Unrevert { session } => Some(session),
            _ => None,
        }
    }
}

/// Why an engine control did not take effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ControlFailure {
    #[error("the engine refused the request")]
    Refused,
    #[error("the chat is still finishing a turn")]
    Busy,
    #[error("the request was sent but its effect is not confirmed")]
    Unconfirmed,
    #[error("no engine is connected")]
    EngineOffline,
}

/// The engine controls a session needs besides sending.
pub trait EngineControlPort: Send + Sync {
    fn control(&self, request: &EngineControl) -> Result<(), ControlFailure>;
    /// Tells the engine what the user made of a question it asked, once. An engine that asks none takes
    /// no answer.
    fn settle_elicitation(&self, _reply: &ElicitationReply) -> Result<(), ControlFailure> {
        Err(ControlFailure::Refused)
    }
}

/// The engine control for each piece of work the session domain handed back, in order.
pub fn controls_of(effects: Vec<SessionEffect>) -> Vec<EngineControl> {
    effects
        .into_iter()
        .map(|effect| match effect {
            SessionEffect::Dock(DockEffect::Interrupt { session, turn_id }) => {
                EngineControl::Interrupt { session, turn: turn_id }
            }
            SessionEffect::Dock(DockEffect::SendNow(request)) => EngineControl::SendNow(request),
            SessionEffect::Prefetch(PrefetchEffect::Start { key, kind, url }) => {
                EngineControl::StartTranscript { key, kind, url }
            }
            SessionEffect::Prefetch(PrefetchEffect::Cancel { key, job_id }) => {
                EngineControl::CancelTranscript { key, job: job_id }
            }
            SessionEffect::Control(control) => control,
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::{WindowId, WorkspaceId};
    use codepuppy_contracts::primitives::Sha256Digest;

    use super::*;
    use crate::DraftKey;

    #[test]
    fn every_session_effect_becomes_its_engine_control_in_order() {
        let session = SessionId::new("s-1").unwrap();
        let item = InboxItemId::new("inbox-1").unwrap();
        let key = PrefetchKey { workspace: WorkspaceId::new("ws").unwrap(), digest: Sha256Digest::hash_bytes(b"clip") };
        let job = CloudJobId::new("job-1").unwrap();
        let chat =
            DraftKey { window: WindowId::new(1), workspace: key.workspace.clone(), session: Some(session.clone()) };
        let directory = CanonicalDirectory::new("/work/repo").unwrap();
        let now = SendNow {
            key: chat,
            session: session.clone(),
            directory,
            item,
            tier: None,
            is_chosen: false,
            is_kept: false,
        };
        let controls = controls_of(vec![
            SessionEffect::Dock(DockEffect::SendNow(now.clone())),
            SessionEffect::Prefetch(PrefetchEffect::Start {
                key: key.clone(),
                kind: MediaKind::Audio,
                url: String::from("file:///clip.m4a"),
            }),
            SessionEffect::Prefetch(PrefetchEffect::Cancel { key: key.clone(), job_id: Some(job.clone()) }),
            SessionEffect::Dock(DockEffect::Interrupt { session: session.clone(), turn_id: None }),
        ]);
        assert_eq!(
            controls,
            [
                EngineControl::SendNow(now),
                EngineControl::StartTranscript {
                    key: key.clone(),
                    kind: MediaKind::Audio,
                    url: String::from("file:///clip.m4a")
                },
                EngineControl::CancelTranscript { key, job: Some(job) },
                EngineControl::Interrupt { session, turn: None },
            ]
        );
        assert!(controls_of(Vec::new()).is_empty());
    }
}
