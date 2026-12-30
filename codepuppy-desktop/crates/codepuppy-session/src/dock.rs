//! Active turn controls of one session: the queued follow-ups, sending a queued one at once, and
//! stopping the turn.
//!
//! Whether a turn runs is owned by the timeline's [`ExecutionStatus`]; the dock only reads it. A
//! request only asks the engine; the queue changes when the engine reports it. Repeated presses
//! are idempotent: an item is asked for once at a time, one stop request per turn, and withdrawing
//! a queued item names it by id, so asking again only repeats the same request.

use std::collections::BTreeSet;

use codepuppy_contracts::entities::{CanonicalDirectory, InboxItemId, SessionId, TurnId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::session::PromptDelivery;

use crate::DraftKey;
use crate::timeline::{AttachmentPart, ExecutionStatus};

/// One follow-up waiting in the session inbox. It is not part of the timeline until delivered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueuedPrompt {
    pub id: InboxItemId,
    pub text: String,
    /// The files that go along with it, as the engine has them.
    pub files: Vec<AttachmentPart>,
    pub delivery: PromptDelivery,
}

/// Inbox changes reported by the engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InboxEvent {
    Enqueued {
        item: QueuedPrompt,
    },
    DeliveryChanged {
        id: InboxItemId,
        delivery: PromptDelivery,
    },
    /// The item became a message of the timeline.
    Delivered {
        id: InboxItemId,
    },
    Cancelled {
        id: InboxItemId,
    },
}

/// What the host must ask the engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DockEffect {
    SendNow(SendNow),
    Interrupt { session: SessionId, turn_id: Option<TurnId> },
}

/// The request to send a queued follow-up at once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendNow {
    /// The chat of the window it was asked for in.
    pub key: DraftKey,
    pub session: SessionId,
    /// The folder that chat works in.
    pub directory: CanonicalDirectory,
    pub item: InboxItemId,
    /// The tier that window shows: the message runs in it. `None` where nobody here knows one.
    pub tier: Option<PermissionTier>,
    /// Nothing was sent in that tier since it was chosen: the press submits it.
    pub is_chosen: bool,
    /// It is a message of this application, which goes out on the next engine by itself when this one takes nothing new.
    pub is_kept: bool,
}

/// The request to withdraw a queued follow-up before the engine delivers it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CancelQueuedRequest {
    pub session: SessionId,
    pub item: InboxItemId,
}

/// Why a dock request was not sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockRefusal {
    /// No turn is running, so there is nothing to stop.
    NotRunning,
    UnknownItem,
}

/// The queued follow-ups of one session and the requests in flight.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionDock {
    queue: Vec<QueuedPrompt>,
    /// The items the engine is asked to send at once, until it has answered.
    sending: BTreeSet<InboxItemId>,
}

impl SessionDock {
    pub fn queue(&self) -> &[QueuedPrompt] {
        &self.queue
    }

    /// Replaces the queue with the engine's inbox (reconnect).
    pub fn reset(&mut self, items: Vec<QueuedPrompt>) {
        let mut seen = BTreeSet::new();
        self.queue = items.into_iter().filter(|item| seen.insert(item.id.clone())).collect();
    }

    pub fn apply(&mut self, event: InboxEvent) {
        match event {
            InboxEvent::Enqueued { item } => match self.queue.iter_mut().find(|queued| queued.id == item.id) {
                Some(queued) => *queued = item,
                None => self.queue.push(item),
            },
            InboxEvent::DeliveryChanged { id, delivery } => {
                if let Some(queued) = self.queue.iter_mut().find(|queued| queued.id == id) {
                    queued.delivery = delivery;
                }
            }
            InboxEvent::Delivered { id } | InboxEvent::Cancelled { id } => {
                self.queue.retain(|queued| queued.id != id);
            }
        }
    }

    /// Asks the engine to end what it does now and go on with a queued item, whether or not the item steers
    /// already and also when a stop left it waiting. While the engine is asked for it another press sends nothing.
    pub fn send_now(&mut self, request: SendNow) -> Result<Option<DockEffect>, DockRefusal> {
        if !self.queue.iter().any(|queued| queued.id == request.item) {
            return Err(DockRefusal::UnknownItem);
        }
        let is_new = self.sending.insert(request.item.clone());
        Ok(is_new.then_some(DockEffect::SendNow(request)))
    }

    /// The engine has answered [`DockEffect::SendNow`], or never will: an item that still waits can be asked for again.
    pub fn send_now_answered(&mut self, id: &InboxItemId) {
        self.sending.remove(id);
    }

    /// Asks the engine to withdraw a queued item. Whether a turn runs does not matter; the item
    /// leaves the queue when the engine reports it cancelled.
    pub fn request_cancel(&self, session: &SessionId, id: &InboxItemId) -> Result<CancelQueuedRequest, DockRefusal> {
        if !self.queue.iter().any(|queued| &queued.id == id) {
            return Err(DockRefusal::UnknownItem);
        }
        Ok(CancelQueuedRequest { session: session.clone(), item: id.clone() })
    }
}

/// The stop request for the running turn: `Stopping` once, then nothing until the turn ends.
pub fn request_stop(session: &SessionId, status: &mut ExecutionStatus) -> Result<Option<DockEffect>, DockRefusal> {
    match status {
        ExecutionStatus::Running { turn_id } => {
            let turn_id = turn_id.take();
            *status = ExecutionStatus::Stopping;
            Ok(Some(DockEffect::Interrupt { session: session.clone(), turn_id }))
        }
        ExecutionStatus::Stopping => Ok(None),
        ExecutionStatus::Idle | ExecutionStatus::CutOff | ExecutionStatus::Disconnected { .. } => {
            Err(DockRefusal::NotRunning)
        }
    }
}
