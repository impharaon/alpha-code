//! Shared fixtures of the wave 2 desktop tests: the outside world a second-wave host talks to (the
//! engine's session controls, its approval replies, preview authorisation, the automation inbox and
//! the cloud gateway), and a host started over a real data root through the production composition
//! path. Every store stays the data root's own; only what is named here stands in. Each test binary
//! uses part of it.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use codepuppy_automation::{AutomationEnginePort, EngineRefusal, StageRequest, StagedProbe, TurnOutcome};
use codepuppy_cloud::{CloudAnswer, CloudFailure, CloudTransportPort, DirectCloudHttpRequest, ReconcileFinding};
use codepuppy_contracts::entities::{
    AccountEpoch, ApprovalRequestId, CanonicalDirectory, MessageId, PreviewResourceRef, RequestId, StagedPromptRef,
    TurnId, WorkspaceId,
};
use codepuppy_contracts::layout::CloudStateFile;
use codepuppy_contracts::models::ProviderId;
use codepuppy_contracts::ports::ManualClock;
use codepuppy_contracts::primitives::{AmbiguousCause, EpochFence, MutationFailure, Sha256Digest};
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_desktop::AccountGateway;
use codepuppy_desktop::application::approval_desk::{
    ApprovalReplyPort, ControlFailure, EngineControl, EngineControlPort,
};
use codepuppy_desktop::application::extensions_host::CustomizationServices;
use codepuppy_desktop::{Composition, DesktopHost, HostConfig};
use codepuppy_permissions::DomainError as PermissionsError;
use codepuppy_preview::{
    AuthorisedResource, ContentFacts, DomainError as PreviewError, ExpectedIntegrity, ReadPlan, ResolvedLocation,
};
use codepuppy_storage::PolicyDocument;

use crate::fixtures::{CountingSecrets, ScriptedGateway};
use crate::support::{BYOK, PLATFORM, StepGate, SwitchableRegistration, claim, environment};

// ── engine session controls ─────────────────────────────────────────────────────────────────

/// Engine controls (interrupt, steer, transcripts) as the engine adapter would receive them.
#[derive(Default)]
pub struct RecordingControls {
    pub sent: Mutex<Vec<EngineControl>>,
    /// While set, every control waits its turn here before it is answered.
    gate: Mutex<Option<Arc<StepGate>>>,
    /// Failures of the next controls, in order.
    pub failures: Mutex<VecDeque<ControlFailure>>,
}

impl RecordingControls {
    pub fn sent(&self) -> Vec<EngineControl> {
        self.sent.lock().unwrap().clone()
    }

    /// Holds every later control at a gate the test steps.
    pub fn hold(&self) -> Arc<StepGate> {
        let gate = Arc::new(StepGate::default());
        *self.gate.lock().unwrap() = Some(Arc::clone(&gate));
        gate
    }
}

impl EngineControlPort for RecordingControls {
    fn control(&self, request: &EngineControl) -> Result<(), ControlFailure> {
        self.sent.lock().unwrap().push(request.clone());
        let gate = self.gate.lock().unwrap().clone();
        if let Some(gate) = gate {
            gate.pass();
        }
        self.failures.lock().unwrap().pop_front().map_or(Ok(()), Err)
    }
}

// ── approval replies ────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    Once,
    Reject,
}

/// One reply that reached the engine, and whether the capability rules document was already on
/// disk when it was sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SentReply {
    pub request: ApprovalRequestId,
    pub reply: Reply,
    pub rules_on_disk: bool,
}

/// The engine's approval endpoint. It records every reply with what the data root held then.
pub struct RecordingReplies {
    rules: PathBuf,
    pub sent: Mutex<Vec<SentReply>>,
    /// Replies still to be lost in transit: recorded, then reported as unconfirmed.
    pub lose: Mutex<usize>,
    /// While set, every recorded reply waits its turn here before it is answered.
    pub gate: Mutex<Option<Arc<StepGate>>>,
    /// The next recorded reply ends the thread it runs on.
    pub die: std::sync::atomic::AtomicBool,
}

impl RecordingReplies {
    pub fn new(composition: &Composition) -> Arc<Self> {
        Arc::new(Self {
            rules: composition.policy.path(PolicyDocument::CapabilityRules).to_path_buf(),
            sent: Mutex::new(Vec::new()),
            lose: Mutex::new(0),
            gate: Mutex::new(None),
            die: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// Holds every later reply at a gate the test steps.
    pub fn hold(&self) -> Arc<StepGate> {
        let gate = Arc::new(StepGate::default());
        *self.gate.lock().unwrap() = Some(Arc::clone(&gate));
        gate
    }

    pub fn sent(&self) -> Vec<SentReply> {
        self.sent.lock().unwrap().clone()
    }

    fn record(&self, request: &ApprovalRequestId, reply: Reply) -> Result<(), MutationFailure<PermissionsError>> {
        let rules_on_disk = self.rules.exists();
        self.sent.lock().unwrap().push(SentReply { request: request.clone(), reply, rules_on_disk });
        let gate = self.gate.lock().unwrap().clone();
        if let Some(gate) = gate {
            gate.pass();
        }
        assert!(!self.die.swap(false, Ordering::SeqCst), "the reply ends its thread, as the test asked");
        let mut lose = self.lose.lock().unwrap();
        if *lose == 0 {
            return Ok(());
        }
        *lose -= 1;
        Err(MutationFailure::Ambiguous {
            correlation_id: request.as_str().to_owned(),
            cause: codepuppy_contracts::primitives::AmbiguousCause::Transport,
        })
    }
}

impl ApprovalReplyPort for RecordingReplies {
    fn reply_once(
        &self,
        request: &ApprovalRequestId,
        _fence: &EpochFence,
    ) -> Result<(), MutationFailure<PermissionsError>> {
        self.record(request, Reply::Once)
    }

    fn reply_reject(
        &self,
        request: &ApprovalRequestId,
        _fence: &EpochFence,
    ) -> Result<(), MutationFailure<PermissionsError>> {
        self.record(request, Reply::Reject)
    }
}

// ── preview authorisation ───────────────────────────────────────────────────────────────────

#[derive(Clone)]
struct Served {
    resource: PreviewResourceRef,
    plan: ReadPlan,
    location: Option<ResolvedLocation>,
    /// The account epoch that owns the resource; any other epoch is refused.
    owner: Option<AccountEpoch>,
}

/// The preview adapter: answers authorisation from a table and records every question.
#[derive(Default)]
pub struct TablePreviews {
    served: Mutex<Vec<Served>>,
    pub asked: Mutex<Vec<PreviewResourceRef>>,
}

/// A recorded resource of `bytes`, cut into chunks of `chunk` bytes, every digest recorded.
pub fn recorded(name: &str, bytes: &[u8], chunk: usize) -> (ReadPlan, Vec<Vec<u8>>) {
    let chunks: Vec<Vec<u8>> = bytes.chunks(chunk).map(<[u8]>::to_vec).collect();
    let integrity = ExpectedIntegrity {
        total_bytes: Some(bytes.len() as u64),
        final_digest: Some(Sha256Digest::hash_bytes(bytes)),
        chunk_digests: chunks.iter().map(|piece| Sha256Digest::hash_bytes(piece)).collect(),
    };
    (ReadPlan::Bytes { facts: ContentFacts { name: name.to_owned(), ..ContentFacts::default() }, integrity }, chunks)
}

impl TablePreviews {
    /// Serves a workspace file of `root`; returns the chunks a read delivers.
    pub fn serve_file(
        &self,
        workspace: &WorkspaceId,
        root: &CanonicalDirectory,
        path: &str,
        bytes: &[u8],
    ) -> Vec<Vec<u8>> {
        let (plan, chunks) = recorded(path, bytes, 8);
        let resource =
            PreviewResourceRef::WorkspaceFile { workspace_id: workspace.clone(), relative_path: path.to_owned() };
        let real_path = format!("{}/{path}", root.as_str());
        let location = Some(ResolvedLocation { root: root.clone(), real_path });
        self.served.lock().unwrap().push(Served { resource, plan, location, owner: None });
        chunks
    }

    /// Serves a cloud run artifact that only `owner`'s account may read.
    pub fn serve_artifact(
        &self,
        resource: &PreviewResourceRef,
        name: &str,
        bytes: &[u8],
        owner: AccountEpoch,
    ) -> Vec<Vec<u8>> {
        let (plan, chunks) = recorded(name, bytes, 8);
        self.served.lock().unwrap().push(Served {
            resource: resource.clone(),
            plan,
            location: None,
            owner: Some(owner),
        });
        chunks
    }

    pub fn take_asked(&self) -> Vec<PreviewResourceRef> {
        std::mem::take(&mut *self.asked.lock().unwrap())
    }
}

impl codepuppy_preview::Ports for TablePreviews {
    fn authorise(&self, resource: &PreviewResourceRef, fence: &EpochFence) -> Result<AuthorisedResource, PreviewError> {
        self.asked.lock().unwrap().push(resource.clone());
        let served = self.served.lock().unwrap();
        let entry = served.iter().find(|entry| &entry.resource == resource).ok_or(PreviewError::NotAuthorised)?;
        if entry.owner.is_some_and(|owner| owner != fence.account_epoch) {
            return Err(PreviewError::NotAuthorised);
        }
        Ok(AuthorisedResource { fence: fence.clone(), location: entry.location.clone(), plan: entry.plan.clone() })
    }
}

// ── automation inbox ────────────────────────────────────────────────────────────────────────

/// How the engine answers the next staging request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageScript {
    Ok,
    /// The item is admitted but the receipt is lost.
    LoseReceiptAdmitted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Item {
    Pending(PromptDelivery),
    Running(TurnId),
    Finished(TurnOutcome),
}

/// The engine's session inbox as automations use it. It outlives a desktop restart, like the
/// engine process does.
#[derive(Default)]
pub struct ModelInbox {
    items: Mutex<HashMap<MessageId, Item>>,
    stage_script: Mutex<VecDeque<StageScript>>,
    pub stages: Mutex<Vec<StageRequest>>,
    pub steers: AtomicUsize,
    pub cancels: AtomicUsize,
    pub probes: AtomicUsize,
    /// Turns that actually started: the number of executions.
    pub executions: AtomicUsize,
    unreachable_probes: AtomicUsize,
    steer_receipt_lost: std::sync::atomic::AtomicBool,
    /// While set, every staging request waits its turn here before it is answered.
    gate: Mutex<Option<Arc<StepGate>>>,
}

fn lost() -> MutationFailure<EngineRefusal> {
    MutationFailure::Ambiguous { correlation_id: String::from("inbox"), cause: AmbiguousCause::Timeout }
}

impl ModelInbox {
    /// Holds every later staging request at a gate the test steps.
    pub fn hold(&self) -> Arc<StepGate> {
        let gate = Arc::new(StepGate::default());
        *self.gate.lock().unwrap() = Some(Arc::clone(&gate));
        gate
    }

    pub fn script_stage(&self, script: StageScript) {
        self.stage_script.lock().unwrap().push_back(script);
    }

    /// The next `count` probes get no answer.
    pub fn unreachable_for(&self, count: usize) {
        self.unreachable_probes.store(count, Ordering::SeqCst);
    }

    /// The next steer takes effect but its receipt is lost.
    pub fn lose_next_steer_receipt(&self) {
        self.steer_receipt_lost.store(true, Ordering::SeqCst);
    }

    pub fn finish(&self, staged: &StagedPromptRef, outcome: TurnOutcome) {
        self.items.lock().unwrap().insert(staged.message_id.clone(), Item::Finished(outcome));
    }

    pub fn stage_count(&self) -> usize {
        self.stages.lock().unwrap().len()
    }

    pub fn execution_count(&self) -> usize {
        self.executions.load(Ordering::SeqCst)
    }

    /// `(stages, steers, cancels)` made so far.
    pub fn mutations(&self) -> (usize, usize, usize) {
        (self.stage_count(), self.steers.load(Ordering::SeqCst), self.cancels.load(Ordering::SeqCst))
    }
}

impl AutomationEnginePort for ModelInbox {
    fn stage(&self, request: &StageRequest) -> Result<(), MutationFailure<EngineRefusal>> {
        self.stages.lock().unwrap().push(request.clone());
        let gate = self.gate.lock().unwrap().clone();
        if let Some(gate) = gate {
            gate.pass();
        }
        let script = self.stage_script.lock().unwrap().pop_front().unwrap_or(StageScript::Ok);
        self.items.lock().unwrap().entry(request.staged.message_id.clone()).or_insert(Item::Pending(request.delivery));
        match script {
            StageScript::Ok => Ok(()),
            StageScript::LoseReceiptAdmitted => Err(lost()),
        }
    }

    fn steer(&self, staged: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
        self.steers.fetch_add(1, Ordering::SeqCst);
        let mut items = self.items.lock().unwrap();
        match items.get(&staged.message_id) {
            Some(Item::Pending(_)) => {
                // A steered item is taken at once and starts its turn.
                let turn = TurnId::new(format!("turn_{}", staged.message_id.as_str())).unwrap();
                items.insert(staged.message_id.clone(), Item::Running(turn));
                self.executions.fetch_add(1, Ordering::SeqCst);
            }
            Some(_) => {}
            None => return Err(MutationFailure::definite(EngineRefusal::SessionNotFound)),
        }
        if self.steer_receipt_lost.swap(false, Ordering::SeqCst) { Err(lost()) } else { Ok(()) }
    }

    fn cancel(&self, staged: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
        self.cancels.fetch_add(1, Ordering::SeqCst);
        self.items.lock().unwrap().remove(&staged.message_id);
        Ok(())
    }

    fn probe(&self, staged: &StagedPromptRef) -> StagedProbe {
        self.probes.fetch_add(1, Ordering::SeqCst);
        if self.unreachable_probes.load(Ordering::SeqCst) > 0 {
            self.unreachable_probes.fetch_sub(1, Ordering::SeqCst);
            return StagedProbe::Unreachable { cause: AmbiguousCause::Timeout };
        }
        match self.items.lock().unwrap().get(&staged.message_id) {
            None => StagedProbe::Absent,
            Some(Item::Pending(delivery)) => StagedProbe::Pending { delivery: *delivery },
            Some(Item::Running(turn)) => StagedProbe::Running { turn: turn.clone() },
            Some(Item::Finished(outcome)) => StagedProbe::Finished {
                turn: TurnId::new(format!("turn_{}", staged.message_id.as_str())).unwrap(),
                outcome: outcome.clone(),
            },
        }
    }
}

// ── cloud gateway ───────────────────────────────────────────────────────────────────────────

/// The cloud gateway: answers are scripted in order; every request and lookup is recorded with
/// what the pending-runs file held when the request left.
pub struct ScriptedCloud {
    pending_runs: PathBuf,
    answers: Mutex<VecDeque<Result<CloudAnswer, MutationFailure<CloudFailure>>>>,
    findings: Mutex<VecDeque<ReconcileFinding>>,
    pub sent: Mutex<Vec<DirectCloudHttpRequest>>,
    pub ledger_at_send: Mutex<Vec<Option<String>>>,
    pub lookups: Mutex<Vec<(AccountEpoch, RequestId)>>,
}

impl ScriptedCloud {
    pub fn new(composition: &Composition) -> Arc<Self> {
        Arc::new(Self {
            pending_runs: composition.cloud_state.path(CloudStateFile::PendingRuns),
            answers: Mutex::new(VecDeque::new()),
            findings: Mutex::new(VecDeque::new()),
            sent: Mutex::new(Vec::new()),
            ledger_at_send: Mutex::new(Vec::new()),
            lookups: Mutex::new(Vec::new()),
        })
    }

    pub fn answer(&self, answer: Result<CloudAnswer, MutationFailure<CloudFailure>>) {
        self.answers.lock().unwrap().push_back(answer);
    }

    pub fn find(&self, finding: ReconcileFinding) {
        self.findings.lock().unwrap().push_back(finding);
    }

    pub fn send_count(&self) -> usize {
        self.sent.lock().unwrap().len()
    }

    pub fn lookup_count(&self) -> usize {
        self.lookups.lock().unwrap().len()
    }

    pub fn sent(&self, index: usize) -> DirectCloudHttpRequest {
        self.sent.lock().unwrap()[index].clone()
    }
}

pub fn ambiguous_answer(cause: AmbiguousCause) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
    Err(MutationFailure::Ambiguous { correlation_id: String::from("cloud"), cause })
}

impl CloudTransportPort for ScriptedCloud {
    fn send(&self, request: &DirectCloudHttpRequest) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
        let ledger = std::fs::read_to_string(&self.pending_runs).ok();
        self.ledger_at_send.lock().unwrap().push(ledger);
        self.sent.lock().unwrap().push(request.clone());
        self.answers.lock().unwrap().pop_front().unwrap_or_else(|| ambiguous_answer(AmbiguousCause::Transport))
    }

    fn reconcile_by_request_id(&self, epoch: AccountEpoch, request: &RequestId) -> ReconcileFinding {
        self.lookups.lock().unwrap().push((epoch, request.clone()));
        self.findings
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(ReconcileFinding::Unreachable { cause: AmbiguousCause::Transport })
    }
}

// ── host ────────────────────────────────────────────────────────────────────────────────────

/// What a second-wave test stands in for. `None` leaves that piece of the outside world absent,
/// exactly as the binary starts without it.
pub struct World {
    pub gateway: Arc<ScriptedGateway>,
    pub clock: Arc<ManualClock>,
    pub prompts: Option<Arc<dyn codepuppy_session::Ports>>,
    pub controls: Option<Arc<RecordingControls>>,
    pub replies: Option<Arc<RecordingReplies>>,
    pub previews: Option<Arc<TablePreviews>>,
    pub inbox: Option<Arc<ModelInbox>>,
    pub cloud: Option<Arc<ScriptedCloud>>,
    pub reader: Option<Arc<dyn codepuppy_preview::PreviewReadPort>>,
    pub customization: Option<CustomizationServices>,
}

impl World {
    pub fn new(clock: Arc<ManualClock>) -> Self {
        Self {
            gateway: Arc::new(ScriptedGateway::default()),
            clock,
            prompts: None,
            controls: None,
            replies: None,
            previews: None,
            inbox: None,
            cloud: None,
            reader: None,
            customization: None,
        }
    }
}

/// The host of `composition`'s data root, built through the same composition path as the binary:
/// only the network, the engine, the randomness and the clock differ.
pub fn start_host(composition: &Composition, mut config: HostConfig, world: &World) -> DesktopHost {
    let mut environment = environment(world.prompts.clone());
    environment.gateway = Arc::clone(&world.gateway) as Arc<dyn AccountGateway>;
    environment.secrets = Arc::new(CountingSecrets::default());
    environment.clock = world.clock.clone();
    environment.engine_control = world.controls.clone().map(|port| port as Arc<dyn EngineControlPort>);
    environment.approvals = world.replies.clone().map(|port| port as Arc<dyn ApprovalReplyPort>);
    environment.preview_authority = world.previews.clone().map(|port| port as Arc<dyn codepuppy_preview::Ports>);
    environment.automation_engine = world.inbox.clone().map(|port| port as Arc<dyn AutomationEnginePort>);
    environment.cloud_transport = world.cloud.clone().map(|port| port as Arc<dyn CloudTransportPort>);
    environment.preview_reader = world.reader.clone();
    environment.customization = world.customization.clone();
    if world.inbox.is_some() && !config.account.logged_in {
        config.catalog.configured_providers.push(ProviderId::new(BYOK).unwrap());
        environment.registration =
            Some(Box::new(SwitchableRegistration::ready(&[(PLATFORM, "fable"), (BYOK, "deepseek-chat")])));
    }
    let host = composition.desktop_host(config, environment);
    host.answer_launches(claim(composition.layout.root())).unwrap();
    host
}
