//! The calls of cloud tools: which of them a stop reaches, whose call it is, and when a paid answer counts as
//! with the user.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use codepuppy_contracts::entities::{AccountEpoch, CloudJobId, EngineGeneration, RequestId};
use codepuppy_contracts::primitives::Sha256Digest;

use crate::activity::JobStatus;
use crate::artifact::SavedImage;
use crate::jobs::{CloudContext, CloudJobService, DeliveryClaim, DispatchOutcome};
use crate::tools::{CloudRequestPlanner, CloudToolCall, FirstPartyCloudTool};
use crate::{CancelSignal, DomainError};

/// One call as the engine of `generation` names it. An equal call under another frame is another call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EngineCall {
    pub generation: EngineGeneration,
    /// `None` for a caller that names none: only the end of its engine or account stops it.
    pub frame: Option<u64>,
}

/// The calls of engines that are under way. Every clone is a handle to the same calls.
#[derive(Clone, Debug, Default)]
pub struct CallsUnderWay(Arc<Mutex<Board>>);

#[derive(Debug, Default)]
struct Board {
    running: Vec<Running>,
    /// The engines that are gone. An engine is used once, so none of them asks again.
    gone: BTreeSet<EngineGeneration>,
}

#[derive(Debug)]
struct Running {
    call: EngineCall,
    epoch: AccountEpoch,
    signal: CancelSignal,
}

impl CallsUnderWay {
    fn board(&self) -> MutexGuard<'_, Board> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `call` was asked for by an engine of the account of `epoch`. It is under way from here on, whoever answers it and
    /// whenever that begins, until what this returns is dropped. One of an engine that is gone is stopped already.
    ///
    /// Has to be told in the order in which the engine speaks: it cannot take back a call nobody has heard of.
    #[must_use]
    pub fn accept(&self, call: EngineCall, epoch: AccountEpoch) -> CallUnderWay {
        let signal = CancelSignal::new();
        let mut board = self.board();
        if board.gone.contains(&call.generation) {
            signal.cancel();
        } else {
            board.running.push(Running { call, epoch, signal: signal.clone() });
        }
        drop(board);
        CallUnderWay { calls: self.clone(), call, epoch, signal }
    }

    /// The engine wants `call` to stop: that one, and none that only equals it. One that has ended waits for nobody.
    pub fn stop(&self, call: EngineCall) {
        if call.frame.is_some() {
            self.board().running.iter().filter(|one| one.call == call).for_each(|one| one.signal.cancel());
        }
    }

    /// The engine of `generation` is gone or let go: nobody waits for its calls any more, and it makes no other.
    pub fn engine_ended(&self, generation: EngineGeneration) {
        let mut board = self.board();
        board.gone.insert(generation);
        board.running.extract_if(.., |one| one.call.generation == generation).for_each(|one| one.signal.cancel());
    }

    /// The sign-in is `epoch` now: the calls of an earlier one wait for nothing any more.
    pub fn account_is(&self, epoch: AccountEpoch) {
        let board = self.board();
        board.running.iter().filter(|one| one.epoch != epoch).for_each(|one| one.signal.cancel());
    }

    /// Everything the calls were about is gone: all of them stop.
    pub fn stop_all(&self) {
        self.board().running.iter().for_each(|one| one.signal.cancel());
    }
}

/// One call that is under way ([`CallsUnderWay::accept`]).
#[derive(Debug)]
pub struct CallUnderWay {
    calls: CallsUnderWay,
    call: EngineCall,
    epoch: AccountEpoch,
    signal: CancelSignal,
}

impl CallUnderWay {
    /// The sign-in of the engine that makes it.
    pub const fn epoch(&self) -> AccountEpoch {
        self.epoch
    }

    /// Says when nobody waits for it any more.
    pub fn signal(&self) -> CancelSignal {
        self.signal.clone()
    }

    /// Who hears its answer: a call under a frame is answered through the pipe of its engine.
    pub const fn hearer(&self) -> Hearer {
        if self.call.frame.is_some() { Hearer::Engine } else { Hearer::Caller }
    }
}

impl Drop for CallUnderWay {
    fn drop(&mut self) {
        self.calls.board().running.retain(|one| !one.signal.same_as(&self.signal));
    }
}

/// Which tool call asks: the same one of the same message, in the same session and project. Two that are equal in
/// everything they ask for stay two, and one that is repeated finds what it asked for.
pub fn caller_of(directory: &str, session: &str, agent: &str, call: &str, message: &str) -> Sha256Digest {
    Sha256Digest::hash_bytes(serde_json::json!([directory, session, agent, call, message]).to_string().as_bytes())
}

/// Who hears the answer to a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hearer {
    /// Whoever asked, who has it as soon as it is told.
    Caller,
    /// An engine, which has it once its pipe took the reply.
    Engine,
}

/// What came of a call ([`CloudJobService::call`]).
#[derive(Debug)]
pub struct CallAnswer {
    pub outcome: DispatchOutcome,
    /// What it says about a job.
    pub news: Option<JobNews>,
    /// Keeps everybody else from fetching the file this call paid for while whoever asked saves it.
    pub claim: Option<DeliveryClaim>,
    /// What was paid for and is not with the user yet.
    pub owed: Option<OwedAnswer>,
}

/// A paid answer that is not with the user yet. It stays on record until [`CloudJobService::told`] or
/// [`CloudJobService::note_handed_over`] says that it is. One nobody can read is none ([`crate::LostResult`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwedAnswer {
    request_id: RequestId,
    hearer: Hearer,
    /// It is a file: words about it are not the thing itself.
    is_file: bool,
}

/// What the cloud said about a job as one of the tools was called.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobNews {
    /// The call started it.
    Accepted(CloudJobId),
    Status(JobStatus),
}

impl JobNews {
    fn of(tool: FirstPartyCloudTool, outcome: &DispatchOutcome) -> Option<Self> {
        match outcome {
            DispatchOutcome::Accepted { job, .. } => Some(Self::Accepted(job.clone())),
            DispatchOutcome::Answered { body, .. } if tool.targets_job() => {
                JobStatus::decode(body).ok().map(Self::Status)
            }
            _ => None,
        }
    }
}

impl CloudJobService {
    /// Sends `call`, whose answer goes to `hearer`. What the cloud says about a job also updates the run it is
    /// about, and a job that is to be stopped is asked about where the cloud did not say what became of that.
    ///
    /// What was paid for stays on record until it is with the user: an answer an engine waits for, and a file
    /// whoever waits.
    pub fn call(
        &self,
        call: &CloudToolCall,
        hearer: Hearer,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<CallAnswer, DomainError> {
        let is_file = call.tool == FirstPartyCloudTool::ImageGenerate;
        let (outcome, claim) = match (call.tool, &call.job) {
            (FirstPartyCloudTool::Cancel, Some(job)) => (self.stop(job, planner, ctx)?, None),
            _ => self.dispatch_kept(call, is_file || hearer == Hearer::Engine, is_file, planner, ctx)?,
        };
        match (call.tool, &call.job, &outcome) {
            // The caller gets the answer as it is; a run it cannot update is left as it was.
            (FirstPartyCloudTool::Status, _, DispatchOutcome::Answered { body, .. }) => {
                self.record_status(body, ctx).ok();
            }
            (FirstPartyCloudTool::Status, Some(job), DispatchOutcome::Refused { failure, .. }) => {
                self.refused_about(job, failure, ctx);
            }
            _ => {}
        }
        let owed = match &outcome {
            DispatchOutcome::Answered { request_id, .. } | DispatchOutcome::Accepted { request_id, .. }
                if call.tool.is_billable() =>
            {
                Some(OwedAnswer { request_id: request_id.clone(), hearer, is_file })
            }
            _ => None,
        };
        Ok(CallAnswer { news: JobNews::of(call.tool, &outcome), outcome, claim, owed })
    }

    /// The reply to a call is on its way with the answer it was `owed`. Returns the request whose answer is with the
    /// user only once the pipe of the engine took that reply; whoever waits for no pipe has it now.
    ///
    /// A caller that stopped waiting has nothing, and words are no file: that is with the user only where this very
    /// call `saved` it. What was saved for an earlier one may be gone. All of that stays on record.
    pub fn told(
        &self,
        owed: Option<OwedAnswer>,
        saved: Option<&SavedImage>,
        ctx: &CloudContext<'_>,
    ) -> Option<RequestId> {
        let OwedAnswer { request_id, hearer, is_file } = owed?;
        let is_there = !is_file || saved.is_some_and(|saved| saved.request_id == request_id);
        if ctx.transport.is_cancelled() || !is_there {
            return None;
        }
        match hearer {
            Hearer::Engine => Some(request_id),
            Hearer::Caller => {
                self.note_handed_over(&request_id, ctx.storage);
                None
            }
        }
    }
}
