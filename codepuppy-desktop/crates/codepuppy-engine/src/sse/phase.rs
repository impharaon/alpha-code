//! What a turn that runs is at, told from the engine's events by the rules of the released client
//! (`packages/ui-mac/src/renderer/services/engine-events.ts`, `nextPhase` and `phase`).

use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_session::timeline::{TimelineEvent, TurnPhase};
use serde_json::Value;

use crate::session_shapes::failure::of_turn;
use crate::session_shapes::text;

/// What was told last, with the call it was about.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Told {
    Admitted,
    AwaitsReply,
    Writes,
    UsesTool(String),
    Retries,
}

/// What the turn of one session is at.
#[derive(Debug, Default)]
pub(super) struct Phases {
    told: Option<Told>,
    /// The calls that began and did not end, the latest one last.
    calls: Vec<String>,
    /// The turn is over: what still comes of it says nothing of the next one.
    is_over: bool,
}

impl Phases {
    /// What the event `kind` changes. `None` when the turn is still at the same.
    pub fn after(&mut self, kind: &str, data: &Value, since: UtcTimestamp) -> Option<TimelineEvent> {
        match kind {
            "execution.succeeded" | "execution.failed" | "execution.interrupted" => {
                *self = Self { is_over: true, ..Self::default() };
                return None;
            }
            // Only what the user sends to a chat that rests: the rest need not begin a turn.
            "inbox.enqueued" => {
                let is_users = data.get("item").and_then(|item| text(item, "type")) == Some("user");
                if !is_users || self.told.is_some() {
                    return None;
                }
                self.is_over = false;
                return self.enter(Told::Admitted, TurnPhase::Admitted, since);
            }
            "execution.started" => self.is_over = false,
            _ => {}
        }
        if self.is_over {
            return None;
        }
        match kind {
            "execution.started" | "step.started" => {
                self.calls.clear();
                self.enter(Told::AwaitsReply, TurnPhase::AwaitsReply, since)
            }
            "text.started" | "text.delta" | "reasoning.started" | "reasoning.delta" => {
                self.enter(Told::Writes, TurnPhase::Writes, since)
            }
            "tool.input.started" | "tool.called" => {
                let call = text(data, "id")?;
                if !self.calls.iter().any(|open| open == call) {
                    self.calls.push(call.to_owned());
                }
                self.enter(Told::UsesTool(call.to_owned()), TurnPhase::UsesTool, since)
            }
            "tool.success" | "tool.failed" => {
                let call = text(data, "id")?;
                self.calls.retain(|open| open != call);
                let Some(Told::UsesTool(told)) = &mut self.told else { return None };
                match self.calls.last() {
                    None => self.enter(Told::AwaitsReply, TurnPhase::AwaitsReply, since),
                    // It goes on with the latest of the others, and since the same time.
                    Some(other) => {
                        if told == call {
                            other.clone_into(told);
                        }
                        None
                    }
                }
            }
            // The event after it says what the turn is at then.
            "retry.scheduled" => {
                self.calls.clear();
                self.told = Some(Told::Retries);
                let attempt = data.get("attempt").and_then(Value::as_u64).and_then(|times| times.try_into().ok())?;
                let cause = data.get("error").and_then(|error| of_turn(error).cause);
                Some(TimelineEvent::PhaseChanged { phase: TurnPhase::Retries { attempt, cause }, since })
            }
            _ => None,
        }
    }

    /// The last message that waited was taken back.
    pub fn rests(&mut self) {
        self.told.take_if(|told| *told == Told::Admitted);
    }

    fn enter(&mut self, told: Told, phase: TurnPhase, since: UtcTimestamp) -> Option<TimelineEvent> {
        if self.told.as_ref() == Some(&told) {
            return None;
        }
        self.told = Some(told);
        Some(TimelineEvent::PhaseChanged { phase, since })
    }
}
