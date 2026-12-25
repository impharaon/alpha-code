//! What a request of the engine is about is looked at here: the folders it names and the project it came
//! from. Their drive may be slow, or gone without a word, and nothing can take back a look that has begun.
//!
//! So [`LOOK_UPS`] lanes look, and each is given one look-up at a time. Those of one folder follow each other
//! in the order they were asked for, whichever engine asked, and one that does not answer keeps its lane and
//! those behind it, nobody else. What waits is still here: once what it is for has gone it is never begun.

use super::kernel::LOOK_UPS;
use super::receipts::{Job, Ticket};
use super::use_cases::{HostReceipt, UseCase};
use super::*;
use crate::runtime::LaneWork;

/// Whose look-ups wait for each other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum LookUpOf {
    Folder(CanonicalDirectory),
    /// Of a chat whose folder is not known.
    Chat(SessionId),
}

impl LookUpOf {
    /// Those of `origin`, or of the chat `session` when nobody knows where that is.
    pub(super) fn origin_or(origin: Option<&ApprovalOrigin>, session: &SessionId) -> Self {
        origin.map_or_else(|| Self::Chat(session.clone()), |origin| Self::Folder(origin.directory.clone()))
    }
}

struct Waiting {
    of: LookUpOf,
    ticket: Ticket,
    work: LaneWork<Option<HostReceipt>>,
}

#[derive(Default)]
pub(super) struct LookUps {
    waiting: VecDeque<Waiting>,
    /// Whose look-up each lane was given last. It counts until that lane has come back.
    given: [Option<LookUpOf>; LOOK_UPS],
}

impl LookUps {
    pub(super) fn waiting(&self) -> usize {
        self.waiting.len()
    }
}

impl HostCore {
    /// Does `job` ([`Job::look`]) on the first lane that is free, after every look-up of the same folder.
    pub(super) fn look_up<S: UseCase>(&mut self, of: LookUpOf, job: Job<S>) -> Result<(), TaskSubmitError> {
        if self.kernel.is_over {
            return Err(TaskSubmitError::Superseded);
        }
        let (ticket, work) = self.ticketed(job.into(), false);
        self.kernel.look_ups.waiting.push_back(Waiting { of, ticket, work });
        self.begin_look_ups();
        Ok(())
    }

    /// Begins what waits and can begin. Whenever a lane has come back, and on every poll: a lane that could not
    /// be started may be by then.
    pub(super) fn begin_look_ups(&mut self) {
        if self.kernel.look_ups.waiting.is_empty() {
            return;
        }
        let lanes = self.kernel.lanes.request.iter().zip(&mut self.kernel.look_ups.given);
        let mut held = Vec::new();
        let mut free = VecDeque::new();
        for (lane, (request, given)) in lanes.enumerate() {
            if request.pending() == 0 {
                *given = None;
                free.push_back(lane);
            }
            held.extend(given.clone());
        }
        let mut over = Vec::new();
        for Waiting { of, ticket, work } in std::mem::take(&mut self.kernel.look_ups.waiting) {
            if !self.is_wanted(&ticket) {
                over.push(LaneOutcome::NotBegun { meta: ticket });
                continue;
            }
            let lane = if held.contains(&of) { None } else { free.pop_front() };
            held.push(of.clone());
            let left = match lane {
                None => Some((ticket, work)),
                Some(lane) => match self.kernel.lanes.request[lane].submit(ticket, work) {
                    Ok(()) => {
                        self.kernel.look_ups.given[lane] = Some(of.clone());
                        None
                    }
                    Err(refused) => Some((refused.meta, refused.work)),
                },
            };
            self.kernel.look_ups.waiting.extend(left.map(|(ticket, work)| Waiting { of, ticket, work }));
        }
        self.absorb_jobs(over);
    }

    /// Waits for the look-ups that were begun, and for those behind them. Off the frame only.
    pub(super) fn finish_look_ups(&mut self) {
        while self.kernel.lanes.request.iter().any(|lane| lane.pending() > 0) {
            for lane in LaneName::REQUESTS {
                let ended = self.kernel.lane(lane).finish();
                self.absorb_jobs(ended);
            }
        }
    }

    /// Gives up what was not begun, as the application quits.
    pub(super) fn end_look_ups(&mut self) -> Vec<LaneOutcome<Option<HostReceipt>, Ticket>> {
        let waiting = std::mem::take(&mut self.kernel.look_ups.waiting);
        waiting.into_iter().map(|waiting| LaneOutcome::NotBegun { meta: waiting.ticket }).collect()
    }
}
