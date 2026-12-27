//! The calls of cloud tools: which of them a stop reaches, whose call it is, and when a paid answer counts as
//! with the user.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use codepuppy_contracts::entities::{AccountEpoch, CloudJobId, EngineGeneration, RequestId};
use codepuppy_contracts::primitives::Sha256Digest;

use crate::activity::JobStatus;
use crate::artifact::SavedImage;
use crate::jobs::{CloudContext, CloudJobService, DeliveryClaim, DispatchOutcome};
use crate::tools::{CloudRequestPlanner, CloudToolCall, FirstPartyCloudTool};
use crate::{CancelSignal, DomainError};

/// How many finished calls of one engine are remembered. A stop that comes later than that is kept for nobody.
const REMEMBERED: usize = 256;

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
    /// Stops that came before the call they name began.
    early: BTreeSet<EngineCall>,
    /// The frames that are over, by engine: a stop of one of them is late, not early.
    over: BTreeMap<EngineGeneration, BTreeSet<u64>>,
}

#[derive(Debug)]
struct Running {
    call: EngineCall,
    epoch: AccountEpoch,
    signal: CancelSignal,
}

impl Board {
    fn is_over(&mut self, call: EngineCall) {
        let Some(frame) = call.frame else { return };
        let over = self.over.entry(call.generation).or_default();
        over.insert(frame);
        while over.len() > REMEMBERED {
            over.pop_first();
        }
    }
}

impl CallsUnderWay {
    fn board(&self) -> MutexGuard<'_, Board> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `call` begins for the account of `epoch` and stops waiting as soon as `signal` says so. One whose stop came
    /// first is stopped as it begins. It is under way until what this returns is dropped.
    #[must_use]
    pub fn begin(&self, call: EngineCall, epoch: AccountEpoch, signal: CancelSignal) -> CallUnderWay {
        let mut board = self.board();
        if board.early.remove(&call) {
            signal.cancel();
        }
        board.running.push(Running { call, epoch, signal: signal.clone() });
        drop(board);
        CallUnderWay { calls: self.clone(), call, signal }
    }

    /// The engine wants `call` to stop: that one, and none that only equals it. Before it began that is kept for it;
    /// after it ended there is nothing to stop.
    pub fn stop(&self, call: EngineCall) {
        let Some(frame) = call.frame else { return };
        let mut board = self.board();
        let mut is_known = board.over.get(&call.generation).is_some_and(|over| over.contains(&frame));
        for one in board.running.iter().filter(|one| one.call == call) {
            one.signal.cancel();
            is_known = true;
        }
        if !is_known {
            board.early.insert(call);
        }
    }

    /// The engine of `generation` is gone or let go: nobody waits for its calls any more, and it names no other.
    pub fn engine_ended(&self, generation: EngineGeneration) {
        let mut board = self.board();
        board.early.retain(|call| call.generation != generation);
        board.over.remove(&generation);
        board.running.extract_if(.., |one| one.call.generation == generation).for_each(|one| one.signal.cancel());
    }

    /// The sign-in is `epoch` now: the calls of an earlier one wait for nothing any more.
    pub fn account_is(&self, epoch: AccountEpoch) {
        let board = self.board();
        board.running.iter().filter(|one| one.epoch != epoch).for_each(|one| one.signal.cancel());
    }

    /// Everything the calls were about is gone: all of them stop, and no stop is kept.
    pub fn stop_all(&self) {
        let mut board = self.board();
        board.running.iter().for_each(|one| one.signal.cancel());
        (board.early, board.over) = (BTreeSet::new(), BTreeMap::new());
    }
}

/// One call that is under way ([`CallsUnderWay::begin`]).
#[derive(Debug)]
pub struct CallUnderWay {
    calls: CallsUnderWay,
    call: EngineCall,
    signal: CancelSignal,
}

impl Drop for CallUnderWay {
    fn drop(&mut self) {
        let mut board = self.calls.board();
        let at = board.running.iter().position(|one| one.signal.same_as(&self.signal));
        // One whose engine went before it is on nobody's board any more.
        if let Some(at) = at {
            board.running.swap_remove(at);
            board.is_over(self.call);
        }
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
        if let (FirstPartyCloudTool::Status, DispatchOutcome::Answered { body, .. }) = (call.tool, &outcome) {
            // The caller gets the answer as it is; a run it cannot update is left as it was.
            self.record_status(body, ctx).ok();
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
