//! Shared fixtures of the runtime tests: what lies outside a composed host (the engine, the
//! network, the browser and the key store) as doubles that count what they were asked, and the host
//! of any profile over them. Everything between these seams and the host is the build's own. Each
//! test binary uses part of it.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use codepuppy_account::{KeyMark, PlatformPurposeScope, ProcessEndpointOverrides, ServiceAt, base64url};
use codepuppy_contracts::entities::{
    ApprovalRequestId, CanonicalDirectory, EngineGeneration, MessageId, ServerOwner, SessionId, WindowId,
};
use codepuppy_contracts::layout::{BuildChannel, EngineStorageRoots, LayoutKey};
use codepuppy_contracts::models::{EngineModelFacts, ModelSource, ProviderId};
use codepuppy_contracts::ports::{ManualClock, SequentialIdMint};
use codepuppy_contracts::primitives::{EpochFence, MutationFailure};
use codepuppy_contracts::runtime::RuntimeState;
use codepuppy_contracts::session::{PromptAdmission, PromptSubmissionSnapshot};
use codepuppy_desktop::application::system::SystemPorts;
use codepuppy_desktop::composition::CompositionError;
use codepuppy_desktop::composition::account_link::AccountLink;
use codepuppy_desktop::composition::engine::{
    Aspect, EngineActivatorPort, EngineInstanceId, EngineLivePort, EngineRuntimePorts, EngineStart,
};
use codepuppy_desktop::runtime::{ResourceKind, StartFailure, StopReport};
use codepuppy_desktop::{
    ComposedHost, CompositionProfile, DesktopHost, HostConfig, HostSeams, LinkOutcome, Surface, UserFiles,
    compose_for_profile,
};
use codepuppy_engine::{EngineApproval, EngineLiveNotification, EngineReadError};
use codepuppy_models::{CatalogError, EngineModelsSnapshot, RegistrationSource};
use codepuppy_permissions::{ApprovalReplyPort, DomainError as PermissionsError};
use codepuppy_platform::{
    BrowserError, BrowserOpener, EndState, HttpExchangePort, HttpRequest, HttpResponse, HttpUrl,
    InMemoryMasterKeyStore, KeyStoreLabel, MASTER_KEY_BYTES, MasterKey, MasterKeyStore, OsSecretSource, SecretSource,
    TransportFailure,
};
use codepuppy_preview::PagePort;
use codepuppy_session::{
    CallKind, CallsUnread, ChatListing, ControlFailure, ElicitationReply, EngineControl, EngineControlPort,
    HistorySnapshot, PromptReconcilePort, PromptTransportPort, QueuedProbe, ReconcileOutcome, SentCommand, SlashCall,
    WaitsThere,
};
use codepuppy_storage::SealError;
use codepuppy_ui::host::Env;
use codepuppy_ui::host::Runtime;
use feature_account::{AccountEditionChoice, FeatureAction as AccountAction};
use feature_conversation::FeatureAction as ConversationAction;
use feature_models::FeatureAction as ModelsAction;
use serde_json::{Map, Value, json};

use crate::fixtures::{CountingSecrets, NOW_MS, signed_out_config};
use crate::support::{BYOK, PLATFORM, ScriptedTransport, StepGate, TempRoot, VIEWPORT, clock, model_key, model_ref};
use crate::wave2::{ModelInbox, RecordingControls};
use codepuppy_desktop::bindings::account::environment_keys;

const ACCOUNT_STATUS_FIXTURE: &str = include_str!(
    "../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v1/fixtures/producer/account-status.json"
);

// ── the engine ──────────────────────────────────────────────────────────────────────────────

/// Replies the engine received, in order: `(request, allowed once)`.
#[derive(Default)]
pub struct RecordedReplies(pub Mutex<Vec<(ApprovalRequestId, bool)>>);

impl ApprovalReplyPort for RecordedReplies {
    fn reply_once(
        &self,
        request: &ApprovalRequestId,
        _fence: &EpochFence,
    ) -> Result<(), MutationFailure<PermissionsError>> {
        self.0.lock().unwrap().push((request.clone(), true));
        Ok(())
    }

    fn reply_reject(
        &self,
        request: &ApprovalRequestId,
        _fence: &EpochFence,
    ) -> Result<(), MutationFailure<PermissionsError>> {
        self.0.lock().unwrap().push((request.clone(), false));
        Ok(())
    }
}

/// What a started engine registers: always what the test says now.
struct Registered {
    generation: EngineGeneration,
    models: Arc<Mutex<Vec<(String, String)>>>,
}

impl RegistrationSource for Registered {
    fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
        let models = self.models.lock().unwrap();
        let models = models.iter().map(|(provider, model)| model_ref(provider, model)).collect();
        Ok(EngineModelsSnapshot { generation: self.generation, facts: EngineModelFacts::Ready(models) })
    }
}

/// What the engine reports, as a test queues it, and the sessions whose history was read. A history
/// that was not scripted does not exist.
#[derive(Default)]
pub struct ScriptedLive {
    pub reports: Mutex<VecDeque<EngineLiveNotification>>,
    pub histories: Mutex<BTreeMap<SessionId, HistorySnapshot>>,
    pub approvals: Mutex<Vec<EngineApproval>>,
    pub read: Mutex<Vec<SessionId>>,
    /// The projects and chats it keeps.
    pub chats: Mutex<ChatListing>,
    /// The folders it was told a window has open.
    pub viewed: Mutex<Vec<CanonicalDirectory>>,
    /// While set, every history waits its turn here before it is read.
    gate: Mutex<Option<Arc<StepGate>>>,
}

impl ScriptedLive {
    pub fn report(&self, report: EngineLiveNotification) {
        self.reports.lock().unwrap().push_back(report);
    }

    /// Holds every later read of a history at a gate the test steps.
    pub fn hold_histories(&self) -> Arc<StepGate> {
        let gate = Arc::new(StepGate::default());
        *self.gate.lock().unwrap() = Some(Arc::clone(&gate));
        gate
    }
}

impl EngineLivePort for ScriptedLive {
    fn next_notification(&self) -> Option<EngineLiveNotification> {
        self.reports.lock().unwrap().pop_front()
    }

    fn history(&self, session: &SessionId) -> Result<HistorySnapshot, EngineReadError> {
        self.read.lock().unwrap().push(session.clone());
        let gate = self.gate.lock().unwrap().clone();
        if let Some(gate) = gate {
            gate.pass();
        }
        self.histories.lock().unwrap().get(session).cloned().ok_or(EngineReadError::SessionNotFound)
    }

    fn pending_approvals(&self, session: &SessionId) -> Result<Vec<EngineApproval>, EngineReadError> {
        let approvals = self.approvals.lock().unwrap();
        Ok(approvals.iter().filter(|asked| &asked.session == session).cloned().collect())
    }

    fn chats(&self) -> Result<ChatListing, EngineReadError> {
        Ok(self.chats.lock().unwrap().clone())
    }

    fn folder_viewed(&self, directory: &CanonicalDirectory) -> bool {
        self.viewed.lock().unwrap().push(directory.clone());
        true
    }
}

/// An engine that counts its starts, stops and disconnects. Its ports outlive one instance, so a
/// test reads everything any instance received.
pub struct CountingEngine {
    owner: ServerOwner,
    pub starts: Mutex<Vec<EngineStart>>,
    pub stops: AtomicUsize,
    pub disconnects: AtomicUsize,
    /// While set, every start waits its turn here.
    gate: Mutex<Option<Arc<StepGate>>>,
    /// Failures of the next starts, in order.
    failures: Mutex<VecDeque<StartFailure>>,
    /// Something the engines it stopped had set going is still there while this is set.
    pub outlived: AtomicBool,
    pub models: Arc<Mutex<Vec<(String, String)>>>,
    pub prompts: Arc<ScriptedTransport>,
    pub controls: Arc<RecordingControls>,
    /// Prompts submitted to each engine generation, in order.
    pub submitted_by_generation: Arc<Mutex<Vec<(EngineGeneration, PromptSubmissionSnapshot)>>>,
    /// Probes made on each engine generation, in order.
    pub probed_by_generation: Arc<Mutex<Vec<(EngineGeneration, SessionId, MessageId)>>>,
    /// Controls sent to each engine generation, in order.
    pub controls_by_generation: Arc<Mutex<Vec<(EngineGeneration, EngineControl)>>>,
    pub approvals: Arc<RecordedReplies>,
    pub inbox: Arc<ModelInbox>,
    pub live: Arc<ScriptedLive>,
    account: OnceLock<Arc<AccountLink>>,
    /// What draws pages of HTML for it.
    pub page_drawer: OnceLock<Arc<dyn PagePort>>,
    /// How often what models are called with changed in a way only a new engine takes.
    access: AtomicUsize,
    /// How often a folder was taken back from the fence.
    taken_back: AtomicUsize,
    /// Whether the user's own configuration was written since an engine was started.
    pub is_configured_anew: AtomicBool,
    /// What each engine was started with.
    started_with: Mutex<BTreeMap<EngineInstanceId, StartedWith>>,
    /// Where that document is.
    endpoints: Mutex<Option<PathBuf>>,
    /// The starts, stops and disconnects that are not counted: of the engine that was warmed up and what was
    /// before it.
    warm_up: Mutex<[usize; 3]>,
}

/// Which key each provider has, and each service of the user at its address.
type KeyMarks = (BTreeMap<ProviderId, KeyMark>, BTreeMap<ServiceAt, KeyMark>);

/// The count of the ways models are called, the user's own keys and the document of his endpoints, as an engine was
/// started.
struct StartedWith {
    access: usize,
    taken_back: usize,
    keys: KeyMarks,
    endpoints: Option<Vec<u8>>,
}

struct TaggedTransport {
    generation: EngineGeneration,
    inner: Arc<ScriptedTransport>,
    submitted: Arc<Mutex<Vec<(EngineGeneration, PromptSubmissionSnapshot)>>>,
    probed: Arc<Mutex<Vec<(EngineGeneration, SessionId, MessageId)>>>,
}

impl PromptTransportPort for TaggedTransport {
    fn submit(&self, submission: &PromptSubmissionSnapshot) -> PromptAdmission {
        self.submitted.lock().unwrap().push((self.generation, submission.clone()));
        self.inner.submit(submission)
    }

    fn called(
        &self,
        directory: &CanonicalDirectory,
        name: &str,
        picked: Option<CallKind>,
    ) -> Result<Option<CallKind>, CallsUnread> {
        self.inner.called(directory, name, picked)
    }

    fn call(&self, submission: &PromptSubmissionSnapshot, call: &SlashCall<'_>) -> PromptAdmission {
        self.submitted.lock().unwrap().push((self.generation, submission.clone()));
        self.inner.call(submission, call)
    }
}

impl PromptReconcilePort for TaggedTransport {
    fn probe_admitted(&self, session: &SessionId, message: &MessageId) -> ReconcileOutcome {
        self.probed.lock().unwrap().push((self.generation, session.clone(), message.clone()));
        self.inner.probe_admitted(session, message)
    }

    fn probe_queued(&self, session: &SessionId, message: &MessageId) -> QueuedProbe {
        self.probed.lock().unwrap().push((self.generation, session.clone(), message.clone()));
        self.inner.probe_queued(session, message)
    }

    fn in_queue(&self, session: &SessionId) -> Option<Vec<WaitsThere>> {
        self.inner.in_queue(session)
    }

    fn before_command(&self, submission: &PromptSubmissionSnapshot, name: &str) -> Option<SentCommand> {
        self.inner.before_command(submission, name)
    }

    fn probe_command(&self, submission: &PromptSubmissionSnapshot, sent: &SentCommand) -> ReconcileOutcome {
        self.inner.probe_command(submission, sent)
    }
}

struct TaggedControls {
    prompts: Arc<ScriptedTransport>,
    generation: EngineGeneration,
    inner: Arc<RecordingControls>,
    sent: Arc<Mutex<Vec<(EngineGeneration, EngineControl)>>>,
}

impl EngineControlPort for TaggedControls {
    fn control(&self, request: &EngineControl) -> Result<(), ControlFailure> {
        self.sent.lock().unwrap().push((self.generation, request.clone()));
        let answer = self.inner.control(request);
        if let (Ok(()), EngineControl::CancelQueued { item, .. }) = (&answer, request) {
            self.prompts.let_go.lock().unwrap().insert(MessageId::new(item.as_str()).unwrap());
        }
        answer
    }

    fn settle_elicitation(&self, reply: &ElicitationReply) -> Result<(), ControlFailure> {
        self.inner.settle_elicitation(reply)
    }
}

impl CountingEngine {
    pub fn managed() -> Arc<Self> {
        Self::owned_by(ServerOwner::Managed)
    }

    /// An engine someone else runs.
    pub fn external() -> Arc<Self> {
        Self::owned_by(ServerOwner::External)
    }

    fn owned_by(owner: ServerOwner) -> Arc<Self> {
        Arc::new(Self {
            owner,
            starts: Mutex::default(),
            stops: AtomicUsize::new(0),
            disconnects: AtomicUsize::new(0),
            gate: Mutex::default(),
            failures: Mutex::default(),
            outlived: AtomicBool::new(false),
            models: Arc::default(),
            prompts: ScriptedTransport::new(Vec::new(), Vec::new()),
            controls: Arc::default(),
            submitted_by_generation: Arc::default(),
            probed_by_generation: Arc::default(),
            controls_by_generation: Arc::default(),
            approvals: Arc::default(),
            inbox: Arc::default(),
            live: Arc::default(),
            account: OnceLock::new(),
            page_drawer: OnceLock::new(),
            access: AtomicUsize::new(0),
            taken_back: AtomicUsize::new(0),
            is_configured_anew: AtomicBool::new(false),
            started_with: Mutex::default(),
            endpoints: Mutex::default(),
            warm_up: Mutex::default(),
        })
    }

    /// The document of the user's endpoints as it is now.
    fn endpoints(&self) -> Option<Vec<u8>> {
        self.endpoints.lock().unwrap().as_ref().and_then(|document| std::fs::read(document).ok())
    }

    /// The keys the user has now, by their marks.
    fn keys(&self) -> KeyMarks {
        let status = self.account.get().map(|account| account.byok_status()).unwrap_or_default();
        (status.marks, status.services)
    }

    /// From now on models are called in a way that no engine started before knows.
    pub fn change_access(&self) {
        self.access.fetch_add(1, Ordering::SeqCst);
    }

    /// A folder was taken back from the fence: any engine started before is outdated for new work.
    pub fn take_folder_back(&self) {
        self.taken_back.fetch_add(1, Ordering::SeqCst);
    }

    /// The account the composition told it to call models as.
    pub fn account(&self) -> Arc<AccountLink> {
        Arc::clone(self.account.get().expect("the composition hands the account over"))
    }

    /// Holds every later start at a gate the test steps.
    pub fn hold_starts(&self) -> Arc<StepGate> {
        let gate = Arc::new(StepGate::default());
        *self.gate.lock().unwrap() = Some(Arc::clone(&gate));
        gate
    }

    pub fn fail_next_start(&self, code: &str) {
        self.failures.lock().unwrap().push_back(StartFailure::clean(code));
    }

    pub fn registers(&self, models: &[(&str, &str)]) {
        *self.models.lock().unwrap() =
            models.iter().map(|(provider, model)| ((*provider).to_owned(), (*model).to_owned())).collect();
    }

    pub fn start_count(&self) -> usize {
        self.started().len()
    }

    /// The starts [`Self::start_count`] counts.
    pub fn started(&self) -> Vec<EngineStart> {
        self.starts.lock().unwrap()[self.warm_up.lock().unwrap()[0]..].to_vec()
    }

    pub fn stop_count(&self) -> usize {
        self.stops.load(Ordering::SeqCst) - self.warm_up.lock().unwrap()[1]
    }

    pub fn disconnect_count(&self) -> usize {
        self.disconnects.load(Ordering::SeqCst) - self.warm_up.lock().unwrap()[2]
    }

    /// Counts from here on, as the next run of the application does that has this engine, too.
    pub fn count_from_here(&self) {
        let [stops, disconnects] = [&self.stops, &self.disconnects].map(|count| count.load(Ordering::SeqCst));
        *self.warm_up.lock().unwrap() = [self.starts.lock().unwrap().len(), stops, disconnects];
    }
}

impl EngineActivatorPort for CountingEngine {
    fn engine_owner(&self) -> ServerOwner {
        self.owner.clone()
    }

    fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
        let instance = {
            let mut starts = self.starts.lock().unwrap();
            starts.push(start.clone());
            EngineInstanceId(starts.len() as u64)
        };
        let access = self.access.load(Ordering::SeqCst);
        let taken_back = self.taken_back.load(Ordering::SeqCst);
        let gate = self.gate.lock().unwrap().clone();
        if let Some(gate) = gate {
            gate.pass();
        }
        // It reads them as it gets going.
        let read = StartedWith { access, taken_back, keys: self.keys(), endpoints: self.endpoints() };
        self.started_with.lock().unwrap().insert(instance, read);
        if let Some(failure) = self.failures.lock().unwrap().pop_front() {
            return Err(failure);
        }
        let models = Arc::clone(&self.models);
        let prompts = Arc::new(TaggedTransport {
            generation: start.generation,
            inner: Arc::clone(&self.prompts),
            submitted: Arc::clone(&self.submitted_by_generation),
            probed: Arc::clone(&self.probed_by_generation),
        });
        let control = Arc::new(TaggedControls {
            generation: start.generation,
            inner: Arc::clone(&self.controls),
            prompts: Arc::clone(&self.prompts),
            sent: Arc::clone(&self.controls_by_generation),
        });
        Ok(EngineRuntimePorts {
            instance,
            generation: start.generation,
            prompts,
            control,
            approvals: self.approvals.clone(),
            registration: Arc::new(Registered { generation: start.generation, models }),
            automation: self.inbox.clone(),
            live: self.live.clone(),
        })
    }

    fn deactivate_engine(&self, _instance: EngineInstanceId, _within_ms: u32) -> StopReport {
        self.stops.fetch_add(1, Ordering::SeqCst);
        if self.left_over() == EndState::Ended { StopReport::Released } else { StopReport::Outlived }
    }

    fn left_over(&self) -> EndState {
        if self.outlived.load(Ordering::SeqCst) { EndState::StillThere } else { EndState::Ended }
    }

    fn disconnect_engine(&self, _instance: EngineInstanceId) {
        self.disconnects.fetch_add(1, Ordering::SeqCst);
    }

    fn call_models_as(&self, account: Arc<AccountLink>) {
        self.account.set(account).ok();
    }

    fn draw_pages_with(&self, drawer: Arc<dyn PagePort>) {
        self.page_drawer.set(drawer).ok();
    }

    fn is_behind(&self, instance: EngineInstanceId, aspect: Aspect) -> bool {
        match aspect {
            Aspect::Account => {
                let started_with = &self.started_with.lock().unwrap()[&instance];
                started_with.access != self.access.load(Ordering::SeqCst) || started_with.keys != self.keys()
            }
            Aspect::Files => {
                self.is_configured_anew.load(Ordering::SeqCst)
                    || self.started_with.lock().unwrap()[&instance].endpoints != self.endpoints()
            }
            Aspect::Folders => {
                self.started_with.lock().unwrap()[&instance].taken_back != self.taken_back.load(Ordering::SeqCst)
            }
            Aspect::Packages | Aspect::Projects => false,
        }
    }

    fn folder_taken_back(&self) {
        self.take_folder_back();
    }
}

// ── the network, the browser and the key store ──────────────────────────────────────────────

/// One request that left the host. Of a credential only its presence is kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SentRequest {
    pub verb: &'static str,
    pub url: String,
    pub bearer: bool,
}

/// The network: answers are scripted in order; without one the network is unreachable.
#[derive(Default)]
pub struct ScriptedHttp {
    /// What the addresses that end so always say, at once.
    always: Mutex<Vec<(&'static str, String)>>,
    answers: Mutex<VecDeque<Result<HttpResponse, TransportFailure>>>,
    pub sent: Mutex<Vec<SentRequest>>,
    /// The requests for what is published for everybody: the list of the providers a user can bring a key of, and the
    /// catalog of the extensions. Every start sends them without a credential, whoever is signed in, and no answer that
    /// was scripted is for them: they find no network.
    pub public: Mutex<Vec<SentRequest>>,
    /// While set, every request waits its turn here before it is answered.
    gate: Mutex<Option<Arc<StepGate>>>,
}

impl ScriptedHttp {
    pub fn answer(&self, status: u16, body: &Value) {
        self.answer_with(HttpResponse { status, headers: Vec::new(), body: body.to_string().into_bytes() });
    }

    /// An address that ends in `path` says `body` whenever it is asked, whatever else is scripted or held.
    pub fn always(&self, path: &'static str, body: &Value) {
        let mut always = self.always.lock().unwrap();
        if let Some((_, existing)) = always.iter_mut().find(|(kept, _)| *kept == path) {
            *existing = body.to_string();
        } else {
            always.push((path, body.to_string()));
        }
    }

    pub fn answer_with(&self, response: HttpResponse) {
        self.answers.lock().unwrap().push_back(Ok(response));
    }

    pub fn fail(&self, failure: TransportFailure) {
        self.answers.lock().unwrap().push_back(Err(failure));
    }

    pub fn hold(&self) -> Arc<StepGate> {
        let gate = Arc::new(StepGate::default());
        *self.gate.lock().unwrap() = Some(Arc::clone(&gate));
        gate
    }

    pub fn sent(&self) -> Vec<SentRequest> {
        self.sent.lock().unwrap().clone()
    }
}

impl HttpExchangePort for ScriptedHttp {
    fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportFailure> {
        let sent = SentRequest {
            verb: request.verb().as_str(),
            url: request.url().as_str().to_owned(),
            bearer: request.has_bearer(),
        };
        if sent.url.contains("/v1/byok-catalog?") || sent.url.contains("/catalog/v2/") {
            self.public.lock().unwrap().push(sent);
            return Err(TransportFailure::Unreachable);
        }
        self.sent.lock().unwrap().push(sent);
        let always = self.always.lock().unwrap();
        if let Some((_, body)) = always.iter().find(|(path, _)| request.url().as_str().ends_with(path)) {
            return Ok(HttpResponse { status: 200, headers: Vec::new(), body: body.clone().into_bytes() });
        }
        drop(always);
        let gate = self.gate.lock().unwrap().clone();
        if let Some(gate) = gate {
            gate.pass();
        }
        self.answers.lock().unwrap().pop_front().unwrap_or(Err(TransportFailure::Unreachable))
    }
}

/// The browser: keeps every address it was asked to open.
#[derive(Default)]
pub struct RecordingBrowser(pub Mutex<Vec<String>>, pub AtomicBool);

impl RecordingBrowser {
    pub fn opened(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }

    /// The state nonce of the authorize page opened last.
    pub fn last_state(&self) -> String {
        let url = self.opened().pop().expect("no authorize page was opened");
        let query = url.split_once('?').unwrap().1;
        query.split('&').find_map(|pair| pair.strip_prefix("state=")).unwrap().to_owned()
    }
}

impl BrowserOpener for RecordingBrowser {
    fn open(&self, url: &HttpUrl) -> Result<(), BrowserError> {
        if self.1.load(Ordering::SeqCst) {
            return Err(BrowserError::LaunchFailed);
        }
        self.0.lock().unwrap().push(url.as_str().to_owned());
        Ok(())
    }
}

/// A key store in memory that counts how often it was asked.
#[derive(Default)]
pub struct CountingKeys {
    keys: InMemoryMasterKeyStore,
    pub asked: AtomicUsize,
    /// The user locked the key store: it gives nobody a key until it is opened again.
    pub locked: AtomicBool,
    /// It holds the same key in every process, as the key store of one computer does.
    lasting: bool,
    /// Where its one key is kept, so that the next process finds the key this one made.
    file: Option<PathBuf>,
}

/// Hands out the bytes it was given.
struct Given([u8; MASTER_KEY_BYTES]);

impl SecretSource for Given {
    fn fill(&self, out: &mut [u8]) -> std::io::Result<()> {
        out.copy_from_slice(&self.0);
        Ok(())
    }
}

impl CountingKeys {
    pub fn lasting() -> Self {
        Self { lasting: true, ..Self::default() }
    }

    /// One whose key lies in `file` from the moment it is made. Without the file no process opens what
    /// another one sealed.
    pub fn kept_in(file: PathBuf) -> Self {
        Self { file: Some(file), ..Self::default() }
    }

    /// Takes over the key an earlier process left.
    fn recall(&self, label: &KeyStoreLabel) -> Result<(), SealError> {
        let Some(bytes) = self.file.as_ref().and_then(|file| std::fs::read(file).ok()) else { return Ok(()) };
        self.keys.load_or_create_key(label, &Given(bytes.try_into().unwrap())).map(drop)
    }

    pub fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    fn answers(&self) -> Result<(), SealError> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        if self.locked.load(Ordering::SeqCst) { Err(SealError::Unavailable) } else { Ok(()) }
    }
}

impl MasterKeyStore for CountingKeys {
    fn load_key(&self, label: &KeyStoreLabel) -> Result<Option<MasterKey>, SealError> {
        self.answers()?;
        if self.lasting {
            return self.keys.load_or_create_key(label, &CountingSecrets::default()).map(Some);
        }
        self.recall(label)?;
        self.keys.load_key(label)
    }

    fn load_or_create_key(&self, label: &KeyStoreLabel, source: &dyn SecretSource) -> Result<MasterKey, SealError> {
        self.answers()?;
        if self.lasting {
            return self.keys.load_or_create_key(label, &CountingSecrets::default());
        }
        self.recall(label)?;
        let Some(file) = self.file.as_ref().filter(|file| !file.exists()) else {
            return self.keys.load_or_create_key(label, source);
        };
        let mut made = [0; MASTER_KEY_BYTES];
        OsSecretSource.fill(&mut made).map_err(|_| SealError::Unavailable)?;
        std::fs::write(file, made).map_err(|_| SealError::Unavailable)?;
        self.keys.load_or_create_key(label, &Given(made))
    }
}

/// An access token as the platform issues it at `at_ms`, unsigned: its claims are what the client decodes.
fn access_token(subject: &str, purpose: &str, at_ms: i64) -> String {
    let payload = json!({
        "schema_version": 1, "sub": subject, "scope": [purpose], "iat": at_ms / 1000, "exp": at_ms / 1000 + 3_600,
        "iss": "codepuppy-web", "aud": "codepuppy-platform-api", "token_use": "platform_access",
        "purpose": purpose, "edition": "intl",
    });
    format!("{}.{}.sig", base64url(b"{\"alg\":\"EdDSA\"}"), base64url(payload.to_string().as_bytes()))
}

/// The token endpoint's answer to a completed sign-in of `subject`.
pub fn token_response(subject: &str) -> Value {
    token_response_at(subject, NOW_MS)
}

/// The same with tokens that are good for an hour from `at_ms`.
pub fn token_response_at(subject: &str, at_ms: i64) -> Value {
    let tokens: Map<String, Value> = PlatformPurposeScope::ROUTE_BUNDLE
        .iter()
        .map(|scope| (scope.wire().to_owned(), Value::String(access_token(subject, scope.wire(), at_ms))))
        .collect();
    json!({
        "platform_access_tokens": tokens,
        "refresh_token": "test-refresh",
        "email": format!("{subject}@example.test"),
    })
}

// ── the host ────────────────────────────────────────────────────────────────────────────────

/// Everything outside one data root. It outlives a restart of the host, like the real one does.
pub struct Outside {
    /// The folder the user works in: a real directory, which is what Production identifies it by.
    pub folder: TempRoot,
    pub engine: Arc<CountingEngine>,
    pub http: Arc<ScriptedHttp>,
    pub browser: Arc<RecordingBrowser>,
    pub keys: Arc<CountingKeys>,
    pub clock: Arc<ManualClock>,
    /// The release that runs, and what it does for itself: nothing unless a test gives it.
    pub system: SystemPorts,
    own_key: AtomicBool,
}

impl Outside {
    pub fn new(engine: Arc<CountingEngine>) -> Self {
        let folder = TempRoot::new("folder", BuildChannel::Dev);
        std::fs::create_dir_all(&folder.path).unwrap();
        let (http, browser, keys) = Default::default();
        Self {
            folder,
            engine,
            http,
            browser,
            keys,
            clock: clock(),
            system: SystemPorts::default(),
            own_key: AtomicBool::new(false),
        }
    }

    /// Gives a signed-out stand-in a usable built-in `deepseek` BYOK key and registered model.
    pub fn give_own_model(&self) {
        self.own_key.store(true, Ordering::SeqCst);
        self.engine.registers(&[(BYOK, "deepseek-chat")]);
    }

    /// A first start in [`Self::folder`] with nobody signed in.
    pub fn config(&self) -> HostConfig {
        let folder = std::fs::canonicalize(&self.folder.path).unwrap();
        let workspace = CanonicalDirectory::new(folder.to_str().unwrap().replace('\\', "/")).unwrap();
        HostConfig { workspace: Some(workspace), ..signed_out_config() }
    }

    pub fn seams(&self) -> HostSeams {
        HostSeams {
            clock: self.clock.clone(),
            ids: Arc::new(SequentialIdMint::default()),
            secrets: Arc::new(CountingSecrets::default()),
            key_store: self.keys.clone(),
            http: self.http.clone(),
            browser: self.browser.clone(),
            engine: Some(self.engine.clone()),
            egress_listener: None,
            process_endpoints: ProcessEndpointOverrides::default(),
            environment_keys: if self.own_key.load(Ordering::SeqCst) {
                environment_keys(|name| (name == "DEEPSEEK_API_KEY").then(|| String::from("sk-own")))
            } else {
                Vec::new()
            },
            user_files: UserFiles::default(),
            system: self.system.clone(),
        }
    }

    pub fn compose(&self, root: &TempRoot, profile: CompositionProfile) -> Result<ComposedHost, CompositionError> {
        let roots = EngineStorageRoots::IsolatedUnderDataRoot;
        *self.engine.endpoints.lock().unwrap() =
            Some(root.path.join(codepuppy_storage::relative_path(LayoutKey::CustomProviders)));
        compose_for_profile(profile, &root.layout(), &roots, self.seams(), root.claim())
    }

    /// The Production host of `root`, as the application starts it. No window is open yet.
    pub fn start(&self, root: &TempRoot) -> DesktopHost {
        self.compose(root, CompositionProfile::Production).unwrap().desktop_host(self.config())
    }

    /// Moves the clock past every idle limit.
    pub fn idle(&self) {
        self.clock.advance_millis(3_600_000);
    }
}

/// Opens a window on `surface` and draws its first frame, without waiting for background work.
pub fn open_drawn(host: &DesktopHost, surface: Surface) -> (WindowId, Runtime<codepuppy_desktop::WindowShell>) {
    open_drawn_in(host, surface, VIEWPORT)
}

/// [`open_drawn`] in a window of `size`.
pub fn open_drawn_in(
    host: &DesktopHost,
    surface: Surface,
    size: (f32, f32),
) -> (WindowId, Runtime<codepuppy_desktop::WindowShell>) {
    let shell = host.open_window(surface);
    let window = shell.window();
    let mut rt = shell.headless(size, Env::new(false, 2.0));
    rt.frame(0.0);
    (window, rt)
}

/// Polls `host` the way its windows do until `done`, for at most thirty seconds.
#[track_caller]
pub fn poll_until(host: &DesktopHost, what: &str, done: impl Fn(&DesktopHost) -> bool) {
    poll_within(host, Duration::from_secs(30), what, done);
}

/// [`poll_until`] for what may take longer, like the start of a real engine.
#[track_caller]
pub fn poll_within(host: &DesktopHost, patience: Duration, what: &str, done: impl Fn(&DesktopHost) -> bool) {
    let deadline = Instant::now() + patience;
    while !done(host) {
        assert!(Instant::now() < deadline, "{what} did not happen");
        host.poll_background();
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Waits for the engine that is warmed up after the first frame and until it is gone again, as nobody wanted
/// anything of it. What `outside` counts from then on is what somebody asked for. A host that has no engine
/// warms none up.
pub fn after_the_warm_up(host: &DesktopHost, outside: &Outside) {
    let engine = &outside.engine;
    poll_until(host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
    let states = host.resource_states(ResourceKind::Engine);
    assert_eq!(engine.start_count(), states.len(), "one engine is warmed up");
    if states.is_empty() {
        return;
    }
    assert_eq!(states, [RuntimeState::Ready]);
    engine_idles_out(host, outside);
    engine.count_from_here();
}

/// Waits until the engine of `host` is gone again, as nobody wants anything of it: just past its limit, so
/// that an account signed in before still is.
pub fn engine_idles_out(host: &DesktopHost, outside: &Outside) {
    poll_until(host, "what was begun", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
    outside.clock.advance_millis(11 * 60_000);
    poll_until(host, "the end of the engine nobody uses", |host| {
        host.resource_states(ResourceKind::Engine).iter().all(|state| *state == RuntimeState::Dormant)
    });
    host.flush_background();
}

/// Picks the platform model in `window`. An account whose credit is not known yet has no default.
pub fn pick_platform_model(host: &DesktopHost, window: WindowId) {
    let model = model_key(ModelSource::Platform, PLATFORM, "fable");
    host.models_action(window, ModelsAction::Select(model)).unwrap();
}

/// Types `text` into `window`'s draft, which takes it once its folder is open, and presses send.
/// The press itself waits for nothing.
pub fn press_send(host: &DesktopHost, window: WindowId, text: &str) {
    poll_until(host, "the window's folder", |host| host.chat(window).is_some());
    host.conversation_action(window, ConversationAction::EditDraft(text.to_owned())).unwrap();
    host.models_action(window, ModelsAction::Send).unwrap();
}

/// Gives `outside` the producer `AccountStatusV1` fixture so a signed-in stand-in knows its balance.
pub fn give_balance(outside: &Outside) {
    let fixture: Value = serde_json::from_str(ACCOUNT_STATUS_FIXTURE).unwrap();
    outside.http.always("/v1/cloud/account-status", &fixture["value"]);
}

/// Signs `subject` in the way a user does: a press opens the authorize page, the operating system
/// hands the callback link back and the token endpoint answers. Waits until the account is known.
pub fn sign_in(host: &DesktopHost, outside: &Outside, window: WindowId, subject: &str) {
    give_balance(outside);
    let opened = outside.browser.opened().len();
    host.account_action(window, AccountAction::SignIn(AccountEditionChoice::Intl)).unwrap();
    poll_until(host, "the authorize page", |_| outside.browser.opened().len() > opened);
    outside.http.answer(200, &token_response(subject));
    let link = callback_link(outside, "code-1");
    assert_eq!(host.ingest_deep_link(&link).unwrap(), LinkOutcome::SigningIn, "the exchange never holds up the link");
    poll_until(host, "the sign-in", |host| {
        published_account(host).as_deref() == Some(subject)
            && codepuppy_desktop::bindings::account::facts(&host.account_snapshot().unwrap()).verified
    });
}

/// Signs out the account that is signed in and waits until everybody heard it.
pub fn sign_out(host: &DesktopHost, window: WindowId) {
    let epoch = host.account_snapshot().unwrap().epoch;
    host.account_action(window, AccountAction::SignOut { epoch }).unwrap();
    poll_until(host, "the sign-out", |host| {
        account_of(host).is_none() && host.epoch_log().last().is_some_and(|change| change.epoch > epoch)
    });
}

/// The link the browser hands back for the authorize page opened last.
pub fn callback_link(outside: &Outside, code: &str) -> String {
    format!("codepuppy://auth/callback?state={}&code={code}", outside.browser.last_state())
}

/// The id of the signed-in account.
pub fn account_of(host: &DesktopHost) -> Option<String> {
    host.account_snapshot().unwrap().account.map(|account| account.as_str().to_owned())
}

/// The signed-in account once the host told every domain about it.
pub fn published_account(host: &DesktopHost) -> Option<String> {
    let known = host.models_snapshot().account_epoch == host.account_snapshot().unwrap().epoch;
    account_of(host).filter(|_| known && host.pending_background_jobs() == 0)
}
