//! Active turn controls of one session: the queued follow-ups, promoting a queued item to steer
//! the running turn, and stopping the turn.
//!
//! Whether a turn runs is owned by the timeline's [`ExecutionStatus`]; the dock only reads it. A
//! request only asks the engine; the queue changes when the engine reports it. Repeated presses
//! are idempotent: one steer request per item, one stop request per turn, and withdrawing a queued
//! item names it by id, so asking again only repeats the same request.

use std::collections::BTreeSet;

use codepuppy_contracts::entities::{InboxItemId, SessionId, TurnId};
use codepuppy_contracts::session::PromptDelivery;

use crate::timeline::ExecutionStatus;

/// One follow-up waiting in the session inbox. It is not part of the timeline until delivered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueuedPrompt {
    pub id: InboxItemId,
    pub text: String,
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
    SetDelivery { session: SessionId, item: InboxItemId, delivery: PromptDelivery },
    Interrupt { session: SessionId, turn_id: Option<TurnId> },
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
    /// No turn is running, so there is nothing to steer or stop.
    NotRunning,
    UnknownItem,
    /// The item already steers.
    AlreadySteering,
}

/// The queued follow-ups of one session and the requests in flight.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionDock {
    queue: Vec<QueuedPrompt>,
    steer_requested: BTreeSet<InboxItemId>,
}

impl SessionDock {
    pub fn queue(&self) -> &[QueuedPrompt] {
        &self.queue
    }

    pub fn steer_requested(&self, id: &InboxItemId) -> bool {
        self.steer_requested.contains(id)
    }

    /// Replaces the queue with the engine's inbox (reconnect). Requests for items that left are
    /// dropped.
    pub fn reset(&mut self, items: Vec<QueuedPrompt>) {
        let mut seen = BTreeSet::new();
        self.queue = items.into_iter().filter(|item| seen.insert(item.id.clone())).collect();
        self.retain_requests();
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
                if delivery == PromptDelivery::Steer {
                    self.steer_requested.remove(&id);
                }
            }
            InboxEvent::Delivered { id } | InboxEvent::Cancelled { id } => {
                self.queue.retain(|queued| queued.id != id);
                self.steer_requested.remove(&id);
            }
        }
    }

    /// Asks the engine to let a queued item steer the running turn. A second press while the
    /// first is in flight sends nothing.
    pub fn request_steer(
        &mut self,
        session: &SessionId,
        id: &InboxItemId,
        status: &ExecutionStatus,
    ) -> Result<Option<DockEffect>, DockRefusal> {
        if !matches!(status, ExecutionStatus::Running { .. }) {
            return Err(DockRefusal::NotRunning);
        }
        let item = self.queue.iter().find(|queued| &queued.id == id).ok_or(DockRefusal::UnknownItem)?;
        if item.delivery == PromptDelivery::Steer {
            return Err(DockRefusal::AlreadySteering);
        }
        if !self.steer_requested.insert(id.clone()) {
            return Ok(None);
        }
        Ok(Some(DockEffect::SetDelivery {
            session: session.clone(),
            item: id.clone(),
            delivery: PromptDelivery::Steer,
        }))
    }

    /// Asks the engine to withdraw a queued item. Whether a turn runs does not matter; the item
    /// leaves the queue when the engine reports it cancelled.
    pub fn request_cancel(&self, session: &SessionId, id: &InboxItemId) -> Result<CancelQueuedRequest, DockRefusal> {
        if !self.queue.iter().any(|queued| &queued.id == id) {
            return Err(DockRefusal::UnknownItem);
        }
        Ok(CancelQueuedRequest { session: session.clone(), item: id.clone() })
    }

    /// The turn went idle: requests for items that are gone are dropped.
    pub fn settle_idle(&mut self) {
        self.retain_requests();
    }

    fn retain_requests(&mut self) {
        let queue = &self.queue;
        self.steer_requested
            .retain(|id| queue.iter().any(|queued| &queued.id == id && queued.delivery == PromptDelivery::Queue));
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
