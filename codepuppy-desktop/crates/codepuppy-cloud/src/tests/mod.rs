//! Unit tests of the cloud domain on in-memory storage, a scripted transport, a manual clock
//! and sequential ids.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod activity;
mod calls;
mod delivery;
mod envelope;
mod follow;
mod form;
mod jobs;
mod limits;
mod progress;
mod returns;
mod schedules;
mod tasks;
mod tools;
mod transcripts;
mod video_archive;
mod video_request;

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use codepuppy_contracts::entities::{AccountEpoch, AccountId, CloudJobId, RequestId};
use codepuppy_contracts::layout::CloudStateFile;
use codepuppy_contracts::ports::{ManualClock, SequentialIdMint};
use codepuppy_contracts::primitives::{MutationFailure, UtcTimestamp};
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};

use crate::jobs::{CloudAnswer, CloudContext, CloudFailure, ReconcileFinding};
use crate::tools::DirectCloudHttpRequest;
use crate::{AccountEpochPort, AccountNow, CloudStoragePorts, CloudTransportPort};

/// Compile check: any type with all three cloud ports is a [`crate::Ports`], usable as `dyn Ports`.
const _: () = {
    fn _ports<T: CloudStoragePorts + CloudTransportPort + AccountEpochPort>(t: &T) -> &dyn crate::Ports {
        t
    }
};

/// Cloud state files in memory, with an optional failure for the next write.
#[derive(Default)]
pub(crate) struct MemoryStorage {
    files: Mutex<HashMap<CloudStateFile, Vec<u8>>>,
    fail_next_write: Mutex<Option<MutationFailure<StorageFailure>>>,
    pub writes: AtomicU64,
}

impl MemoryStorage {
    pub fn get(&self, file: CloudStateFile) -> Option<Vec<u8>> {
        self.files.lock().unwrap().get(&file).cloned()
    }

    pub fn put(&self, file: CloudStateFile, bytes: &[u8]) {
        self.files.lock().unwrap().insert(file, bytes.to_vec());
    }

    pub fn fail_next_write(&self, failure: MutationFailure<StorageFailure>) {
        *self.fail_next_write.lock().unwrap() = Some(failure);
    }

    pub fn text(&self, file: CloudStateFile) -> String {
        String::from_utf8(self.get(file).unwrap_or_default()).unwrap()
    }
}

impl CloudStoragePorts for MemoryStorage {
    fn read(&self, file: CloudStateFile) -> Result<RawReadOutcome, StorageFailure> {
        Ok(self.get(file).map_or(RawReadOutcome::Missing, RawReadOutcome::Bytes))
    }

    fn write(&self, file: CloudStateFile, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        if let Some(failure) = self.fail_next_write.lock().unwrap().take() {
            return Err(failure);
        }
        self.writes.fetch_add(1, Ordering::SeqCst);
        self.put(file, bytes);
        Ok(())
    }
}

/// Who is signed in, settable by tests and by the transport mid-flight.
pub(crate) struct FakeAccount {
    now: Mutex<AccountNow>,
}

impl FakeAccount {
    /// The first sign-in of [`account`]`(number)`.
    pub fn at(number: u64) -> Arc<Self> {
        Arc::new(Self { now: Mutex::new(AccountNow { epoch: epoch(number), id: Some(account(number)) }) })
    }

    pub fn switch_to(&self, number: u64) {
        self.becomes(number, Some(account(number)));
    }

    /// `id` is signed in, by the sign-in `number`; nobody without one.
    pub fn becomes(&self, number: u64, id: Option<AccountId>) {
        *self.now.lock().unwrap() = AccountNow { epoch: epoch(number), id };
    }
}

impl AccountEpochPort for FakeAccount {
    fn current(&self) -> AccountNow {
        self.now.lock().unwrap().clone()
    }
}

/// A transport that answers from a script and records every send and lookup.
pub(crate) struct ScriptedTransport {
    pub sends: Mutex<Vec<DirectCloudHttpRequest>>,
    /// The pending-runs file as it was at the moment of each send.
    pub ledger_at_send: Mutex<Vec<Option<Vec<u8>>>>,
    pub lookups: Mutex<Vec<(AccountEpoch, RequestId)>>,
    answers: Mutex<VecDeque<crate::SendObservation>>,
    findings: Mutex<VecDeque<ReconcileFinding>>,
    storage: Arc<MemoryStorage>,
    account: Arc<FakeAccount>,
    switch_account_on_send: AtomicBool,
}

impl ScriptedTransport {
    pub fn new(storage: Arc<MemoryStorage>, account: Arc<FakeAccount>) -> Self {
        Self {
            sends: Mutex::default(),
            ledger_at_send: Mutex::default(),
            lookups: Mutex::default(),
            answers: Mutex::default(),
            findings: Mutex::default(),
            storage,
            account,
            switch_account_on_send: AtomicBool::new(false),
        }
    }

    pub fn answer(&self, answer: Result<CloudAnswer, MutationFailure<CloudFailure>>) {
        self.answer_observed(crate::SendObservation { answer, retry_after_s: None, never_sent: false });
    }

    pub fn answer_observed(&self, observation: crate::SendObservation) {
        self.answers.lock().unwrap().push_back(observation);
    }

    pub fn find(&self, finding: ReconcileFinding) {
        self.findings.lock().unwrap().push_back(finding);
    }

    /// The next send switches the account to the following epoch before it answers.
    pub fn switch_account_during_next_send(&self) {
        self.switch_account_on_send.store(true, Ordering::SeqCst);
    }

    pub fn send_count(&self) -> usize {
        self.sends.lock().unwrap().len()
    }

    /// How many requests went out on `route`.
    pub fn sent_on(&self, route: crate::CloudRoute) -> usize {
        self.sends.lock().unwrap().iter().filter(|sent| sent.route() == route).count()
    }

    pub fn sent(&self, index: usize) -> DirectCloudHttpRequest {
        self.sends.lock().unwrap()[index].clone()
    }

    pub fn lookup_count(&self) -> usize {
        self.lookups.lock().unwrap().len()
    }
}

impl CloudTransportPort for ScriptedTransport {
    fn send(&self, request: &DirectCloudHttpRequest) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
        self.send_observed(request).answer
    }

    fn send_observed(&self, request: &DirectCloudHttpRequest) -> crate::SendObservation {
        self.sends.lock().unwrap().push(request.clone());
        self.ledger_at_send.lock().unwrap().push(self.storage.get(CloudStateFile::PendingRuns));
        if self.switch_account_on_send.swap(false, Ordering::SeqCst) {
            let next = self.account.current_epoch().next().get();
            self.account.switch_to(next);
        }
        self.answers.lock().unwrap().pop_front().unwrap_or(crate::SendObservation {
            answer: Ok(CloudAnswer::Body(Vec::new())),
            retry_after_s: None,
            never_sent: false,
        })
    }

    fn reconcile_by_request_id(&self, epoch: AccountEpoch, request: &RequestId) -> ReconcileFinding {
        self.lookups.lock().unwrap().push((epoch, request.clone()));
        self.findings.lock().unwrap().pop_front().unwrap_or(ReconcileFinding::NotReceived)
    }
}

/// Every port of one test, owned together.
pub(crate) struct Harness {
    pub storage: Arc<MemoryStorage>,
    pub account: Arc<FakeAccount>,
    pub transport: ScriptedTransport,
    pub clock: ManualClock,
    pub ids: SequentialIdMint,
}

impl Harness {
    pub fn new(epoch: u64) -> Self {
        let storage = Arc::new(MemoryStorage::default());
        let account = FakeAccount::at(epoch);
        let transport = ScriptedTransport::new(Arc::clone(&storage), Arc::clone(&account));
        Self {
            storage,
            account,
            transport,
            clock: ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_784_678_400_000)),
            ids: SequentialIdMint::default(),
        }
    }

    pub fn ctx(&self) -> CloudContext<'_> {
        CloudContext {
            transport: &self.transport,
            storage: self.storage.as_ref(),
            ids: &self.ids,
            clock: &self.clock,
            account: self.account.as_ref(),
        }
    }
}

pub(crate) fn job(id: &str) -> CloudJobId {
    CloudJobId::new(id).unwrap()
}

/// Whose sign-in has this number, unless a test says otherwise.
pub(crate) fn account(number: u64) -> AccountId {
    AccountId::new(format!("acct_{number}")).unwrap()
}

pub(crate) fn epoch(value: u64) -> AccountEpoch {
    AccountEpoch::new(value)
}
