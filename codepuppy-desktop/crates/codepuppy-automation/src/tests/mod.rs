//! Unit tests of the automation domain on an in-memory state file, a modelled engine inbox, a
//! manual clock and sequential ids.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod cloud;
mod runner;
mod schedule;
mod summary;

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};

use codepuppy_contracts::entities::{
    AccountId, AutomationId, CanonicalDirectory, MessageId, PreviewResourceRef, StagedPromptRef, TurnId,
};
use codepuppy_contracts::models::{EngineModelRef, ModelId, ProviderId};
use codepuppy_contracts::ports::{ClockPort, ManualClock, MonotonicInstant, SequentialIdMint};
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, UtcTimestamp};
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};

use crate::local_time::LocalZone;
use crate::{
    AutomationContext, AutomationEnginePort, AutomationService, AutomationStoragePort, EngineRefusal, RunRecord,
    StageRequest, StagedProbe, TurnOutcome, UnattendedRun, UnattendedRunsPort,
};

/// Compile check: any type with both automation ports is a [`crate::Ports`], usable as `dyn Ports`.
const _: () = {
    fn _ports<T: AutomationEnginePort + AutomationStoragePort>(t: &T) -> &dyn crate::Ports {
        t
    }
};

/// The automation state file in memory.
#[derive(Default)]
pub(crate) struct MemoryStorage {
    bytes: Mutex<Option<Vec<u8>>>,
    fail_next_write: Mutex<Option<MutationFailure<StorageFailure>>>,
}

impl MemoryStorage {
    pub fn fail_next_write(&self, failure: MutationFailure<StorageFailure>) {
        *self.fail_next_write.lock().unwrap() = Some(failure);
    }

    /// Whether the failure of the next write is still to come. It does not any more.
    pub fn was_left_alone(&self) -> bool {
        self.fail_next_write.lock().unwrap().take().is_some()
    }

    pub fn put(&self, bytes: &[u8]) {
        *self.bytes.lock().unwrap() = Some(bytes.to_vec());
    }

    pub fn get(&self) -> Option<Vec<u8>> {
        self.bytes.lock().unwrap().clone()
    }
}

impl AutomationStoragePort for MemoryStorage {
    fn read(&self) -> Result<RawReadOutcome, StorageFailure> {
        Ok(self.get().map_or(RawReadOutcome::Missing, RawReadOutcome::Bytes))
    }

    fn write(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        if let Some(failure) = self.fail_next_write.lock().unwrap().take() {
            return Err(failure);
        }
        self.put(bytes);
        Ok(())
    }
}

/// How the engine answers the next staging request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StageScript {
    Ok,
    /// The item is admitted but the receipt is lost.
    LoseReceiptAdmitted,
    /// The request never reached the engine and the receipt is lost.
    LoseReceiptNotAdmitted,
    Refuse,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Item {
    Pending(PromptDelivery),
    Running(TurnId),
    Finished(TurnOutcome),
}

/// A session inbox model: admitted items, the turns they started, and every call made.
pub(crate) struct ModelEngine {
    items: Mutex<HashMap<MessageId, Item>>,
    /// What it answers every run.
    pub answer: Mutex<Option<String>>,
    stage_script: Mutex<VecDeque<StageScript>>,
    pub stages: Mutex<Vec<StageRequest>>,
    pub steers: AtomicUsize,
    pub cancels: AtomicUsize,
    pub probes: AtomicUsize,
    /// Turns that actually started: the number of executions.
    pub executions: AtomicUsize,
    unreachable_probes: AtomicUsize,
    /// How many of the next answers it does not hand over although their runs are over.
    pub unread_answers: AtomicUsize,
    steer_ignored: AtomicBool,
    steer_receipt_lost: AtomicBool,
    cancel_lost: AtomicBool,
    /// The runs it knows as unattended.
    known: Mutex<Vec<UnattendedRun>>,
    /// How many engines ended before this one.
    ended: AtomicUsize,
    /// Turns that started while it did not know that nobody attends them.
    attended: AtomicUsize,
    /// How many of the next lists it does not confirm.
    unconfirmed_lists: AtomicUsize,
    /// It ends before the next switch, and the one after it does not confirm that many lists.
    ends_before_steer: Mutex<Option<usize>>,
    /// It has a permission the user took back.
    pub has_taken_back: AtomicBool,
    /// Who is signed in right now in the test environment.
    account: Mutex<Option<AccountId>>,
    /// The resolved default model for `自动` automations.
    default_model: Mutex<Option<EngineModelRef>>,
}

impl Default for ModelEngine {
    fn default() -> Self {
        Self {
            items: Mutex::default(),
            answer: Mutex::default(),
            stage_script: Mutex::default(),
            stages: Mutex::default(),
            steers: AtomicUsize::default(),
            cancels: AtomicUsize::default(),
            probes: AtomicUsize::default(),
            executions: AtomicUsize::default(),
            unreachable_probes: AtomicUsize::default(),
            unread_answers: AtomicUsize::default(),
            steer_ignored: AtomicBool::default(),
            steer_receipt_lost: AtomicBool::default(),
            cancel_lost: AtomicBool::default(),
            known: Mutex::default(),
            ended: AtomicUsize::default(),
            attended: AtomicUsize::default(),
            unconfirmed_lists: AtomicUsize::default(),
            ends_before_steer: Mutex::default(),
            has_taken_back: AtomicBool::default(),
            account: Mutex::default(),
            default_model: Mutex::new(Some(EngineModelRef {
                provider_id: ProviderId::new("test-byok").unwrap(),
                model_id: ModelId::new("test-model").unwrap(),
            })),
        }
    }
}

impl ModelEngine {
    pub fn set_account(&self, account: Option<AccountId>) {
        *self.account.lock().unwrap() = account;
    }

    pub fn set_default_model(&self, model: Option<EngineModelRef>) {
        *self.default_model.lock().unwrap() = model;
    }
    pub fn script_stage(&self, script: StageScript) {
        self.stage_script.lock().unwrap().push_back(script);
    }

    /// The next `count` probes get no answer.
    pub fn unreachable_for(&self, count: usize) {
        self.unreachable_probes.store(count, Ordering::SeqCst);
    }

    /// The next steer request is lost before it takes effect.
    pub fn ignore_next_steer(&self) {
        self.steer_ignored.store(true, Ordering::SeqCst);
    }

    /// The next steer takes effect but its receipt is lost.
    pub fn lose_next_steer_receipt(&self) {
        self.steer_receipt_lost.store(true, Ordering::SeqCst);
    }

    /// The next cancel is lost before it takes effect.
    pub fn lose_next_cancel(&self) {
        self.cancel_lost.store(true, Ordering::SeqCst);
    }

    /// The next `count` lists of unattended runs are not confirmed, and not taken in.
    pub fn confirm_none_of_the_next(&self, count: usize) {
        self.unconfirmed_lists.store(count, Ordering::SeqCst);
    }

    /// Ends before the next steer takes effect. The engine that takes its place does not confirm the
    /// first `unconfirmed` lists.
    pub fn end_before_next_steer(&self, unconfirmed: usize) {
        *self.ends_before_steer.lock().unwrap() = Some(unconfirmed);
    }

    /// Another engine takes its place: the inbox outlives it, what it was told does not.
    pub fn restart(&self) {
        self.known.lock().unwrap().clear();
        self.has_taken_back.store(false, Ordering::SeqCst);
        self.ended.fetch_add(1, Ordering::SeqCst);
    }

    /// The runs it knows as unattended.
    pub fn unattended(&self) -> Vec<StagedPromptRef> {
        self.known.lock().unwrap().iter().map(|run| run.staged.clone()).collect()
    }

    /// Where it knows each of them to work.
    pub fn projects(&self) -> Vec<Option<CanonicalDirectory>> {
        self.known.lock().unwrap().iter().map(|run| run.workspace_directory.clone()).collect()
    }

    pub fn finish(&self, staged: &StagedPromptRef, outcome: TurnOutcome) {
        self.items.lock().unwrap().insert(staged.message_id.clone(), Item::Finished(outcome));
    }

    /// Something woke the chat of the run, and its turn goes on.
    pub fn goes_on(&self, staged: &StagedPromptRef) {
        let turn = TurnId::new(format!("turn_{}", staged.message_id)).unwrap();
        self.items.lock().unwrap().insert(staged.message_id.clone(), Item::Running(turn));
    }

    pub fn calls(&self) -> (usize, usize, usize, usize) {
        (
            self.stages.lock().unwrap().len(),
            self.steers.load(Ordering::SeqCst),
            self.cancels.load(Ordering::SeqCst),
            self.probes.load(Ordering::SeqCst),
        )
    }

    pub fn stage_count(&self) -> usize {
        self.stages.lock().unwrap().len()
    }

    /// The turns that started, none of which waits for a person.
    pub fn execution_count(&self) -> usize {
        assert_eq!(self.attended.load(Ordering::SeqCst), 0, "a turn started that nobody was known to be absent from");
        self.executions.load(Ordering::SeqCst)
    }
}

impl UnattendedRunsPort for ModelEngine {
    fn takes_runs(&self) -> bool {
        !self.has_taken_back.load(Ordering::SeqCst)
    }

    fn confirm(&self, runs: &[UnattendedRun]) -> Option<Box<dyn AutomationEnginePort + '_>> {
        let by = self.take_in(runs)?;
        Some(Box::new(Confirmed { engine: self, runs: runs.to_vec(), by: AtomicUsize::new(by) }))
    }

    fn tell(&self, runs: &[UnattendedRun]) {
        *self.known.lock().unwrap() = runs.to_vec();
    }

    fn current_account(&self) -> Option<AccountId> {
        self.account.lock().unwrap().clone()
    }

    fn default_model(&self) -> Option<EngineModelRef> {
        self.default_model.lock().unwrap().clone()
    }
}

impl ModelEngine {
    /// Takes `runs` in and confirms them, unless it is not to. Returns which engine did.
    fn take_in(&self, runs: &[UnattendedRun]) -> Option<usize> {
        if !self.takes_runs() {
            return None;
        }
        if self.unconfirmed_lists.load(Ordering::SeqCst) > 0 {
            self.unconfirmed_lists.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        self.tell(runs);
        Some(self.ended.load(Ordering::SeqCst))
    }
}

/// The engine that confirmed `runs`, or one that does before it gets anything.
struct Confirmed<'a> {
    engine: &'a ModelEngine,
    runs: Vec<UnattendedRun>,
    by: AtomicUsize,
}

impl Confirmed<'_> {
    fn engine(&self) -> Result<&ModelEngine, MutationFailure<EngineRefusal>> {
        if self.by.load(Ordering::SeqCst) != self.engine.ended.load(Ordering::SeqCst) {
            self.by.store(self.engine.take_in(&self.runs).ok_or_else(lost)?, Ordering::SeqCst);
        }
        Ok(self.engine)
    }
}

impl AutomationEnginePort for Confirmed<'_> {
    fn stage(&self, request: &StageRequest) -> Result<(), MutationFailure<EngineRefusal>> {
        self.engine()?.stage(request)
    }

    fn steer(&self, staged: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
        self.engine()?.steer(staged)
    }

    fn cancel(&self, staged: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
        self.engine.cancel(staged)
    }

    fn probe(&self, staged: &StagedPromptRef) -> StagedProbe {
        self.engine.probe(staged)
    }
}

fn lost() -> MutationFailure<EngineRefusal> {
    MutationFailure::Ambiguous { correlation_id: String::from("msg"), cause: AmbiguousCause::Timeout }
}

impl AutomationEnginePort for ModelEngine {
    fn stage(&self, request: &StageRequest) -> Result<(), MutationFailure<EngineRefusal>> {
        self.stages.lock().unwrap().push(request.clone());
        let script = self.stage_script.lock().unwrap().pop_front().unwrap_or(StageScript::Ok);
        let admit = || {
            self.items
                .lock()
                .unwrap()
                .entry(request.staged.message_id.clone())
                .or_insert(Item::Pending(request.delivery));
        };
        match script {
            StageScript::Ok => {
                admit();
                Ok(())
            }
            StageScript::LoseReceiptAdmitted => {
                admit();
                Err(lost())
            }
            StageScript::LoseReceiptNotAdmitted => Err(lost()),
            StageScript::Refuse => Err(MutationFailure::definite(EngineRefusal::Conflict)),
        }
    }

    fn steer(&self, staged: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
        self.steers.fetch_add(1, Ordering::SeqCst);
        if let Some(unconfirmed) = self.ends_before_steer.lock().unwrap().take() {
            self.restart();
            self.confirm_none_of_the_next(unconfirmed);
            return Err(lost());
        }
        if self.steer_ignored.swap(false, Ordering::SeqCst) {
            return Err(lost());
        }
        let mut items = self.items.lock().unwrap();
        match items.get(&staged.message_id) {
            Some(Item::Pending(_)) => {
                // The engine takes a steered item at once and starts its turn.
                let turn = TurnId::new(format!("turn_{}", staged.message_id)).unwrap();
                items.insert(staged.message_id.clone(), Item::Running(turn));
                self.executions.fetch_add(1, Ordering::SeqCst);
                if !self.unattended().contains(staged) {
                    self.attended.fetch_add(1, Ordering::SeqCst);
                }
            }
            Some(_) => {}
            None => return Err(MutationFailure::definite(EngineRefusal::SessionNotFound)),
        }
        if self.steer_receipt_lost.swap(false, Ordering::SeqCst) { Err(lost()) } else { Ok(()) }
    }

    fn cancel(&self, staged: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
        self.cancels.fetch_add(1, Ordering::SeqCst);
        if self.cancel_lost.swap(false, Ordering::SeqCst) {
            return Err(lost());
        }
        let mut items = self.items.lock().unwrap();
        match items.get(&staged.message_id) {
            Some(Item::Pending(_)) => {
                items.remove(&staged.message_id);
            }
            Some(Item::Running(_)) => {
                items.insert(staged.message_id.clone(), Item::Finished(TurnOutcome::Cancelled));
            }
            _ => {}
        }
        Ok(())
    }

    fn probe(&self, staged: &StagedPromptRef) -> StagedProbe {
        self.probes.fetch_add(1, Ordering::SeqCst);
        if self.unreachable_probes.load(Ordering::SeqCst) > 0 {
            self.unreachable_probes.fetch_sub(1, Ordering::SeqCst);
            return StagedProbe::Unreachable { cause: AmbiguousCause::Transport };
        }
        match self.items.lock().unwrap().get(&staged.message_id) {
            None => StagedProbe::Absent,
            Some(Item::Pending(delivery)) => StagedProbe::Pending { delivery: *delivery },
            Some(Item::Running(turn)) => StagedProbe::Running { turn: turn.clone() },
            Some(Item::Finished(outcome)) => StagedProbe::Finished {
                turn: TurnId::new(format!("turn_{}", staged.message_id)).unwrap(),
                outcome: outcome.clone(),
            },
        }
    }

    fn report_text(&self, _: &StagedPromptRef, _: &PreviewResourceRef) -> Result<Option<String>, AmbiguousCause> {
        if self.unread_answers.load(Ordering::SeqCst) > 0 {
            self.unread_answers.fetch_sub(1, Ordering::SeqCst);
            return Err(AmbiguousCause::Transport);
        }
        Ok(self.answer.lock().unwrap().clone())
    }
}

/// A manual clock whose wall clock can also jump independently of its monotonic half.
pub(crate) struct AdjustableClock {
    base: ManualClock,
    wall_shift_ms: AtomicI64,
}

impl AdjustableClock {
    pub fn starting_at(start: UtcTimestamp) -> Self {
        Self { base: ManualClock::starting_at(start), wall_shift_ms: AtomicI64::new(0) }
    }

    pub fn advance_millis(&self, millis: u32) {
        self.base.advance_millis(millis);
    }

    pub fn shift_wall_millis(&self, delta_ms: i64) {
        self.wall_shift_ms.fetch_add(delta_ms, Ordering::SeqCst);
    }
}

impl ClockPort for AdjustableClock {
    fn now_utc(&self) -> UtcTimestamp {
        UtcTimestamp::from_epoch_millis(self.base.now_utc().epoch_millis() + self.wall_shift_ms.load(Ordering::SeqCst))
    }

    fn monotonic(&self) -> MonotonicInstant {
        self.base.monotonic()
    }
}

/// Every port of one test.
pub(crate) struct Harness {
    pub storage: MemoryStorage,
    pub engine: ModelEngine,
    pub clock: AdjustableClock,
    pub ids: SequentialIdMint,
    pub zone: LocalZone,
}

impl Harness {
    pub fn at(millis: i64) -> Self {
        Self {
            storage: MemoryStorage::default(),
            engine: ModelEngine::default(),
            clock: AdjustableClock::starting_at(UtcTimestamp::from_epoch_millis(millis)),
            ids: SequentialIdMint::default(),
            zone: LocalZone::fixed(480),
        }
    }

    pub fn ctx(&self) -> AutomationContext<'_> {
        let (engine, storage) = (&self.engine, &self.storage);
        AutomationContext {
            engine,
            unattended: engine,
            storage,
            ids: &self.ids,
            clock: &self.clock,
            zone: &self.zone,
            is_sign_in_unreadable: false,
        }
    }
}

pub(crate) fn automation(id: &str) -> AutomationId {
    AutomationId::new(id).unwrap()
}

impl AutomationService {
    /// The runs made here of one task, oldest first.
    fn history(&self, id: &AutomationId) -> Vec<&RunRecord> {
        self.runs().iter().filter(|run| &run.automation == id).collect()
    }
}

pub(crate) fn at(millis: i64) -> UtcTimestamp {
    UtcTimestamp::from_epoch_millis(millis)
}
