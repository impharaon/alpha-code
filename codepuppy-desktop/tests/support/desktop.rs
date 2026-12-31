//! Shared fixtures of the T05 desktop tests: temporary data roots, in-memory and scripted
//! ports, catalog facts and headless Rune helpers. Each test binary uses part of it.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use codepuppy_contracts::entities::{
    AccountEpoch, CanonicalDirectory, EngineGeneration, MessageId, SessionId, WindowId,
};
use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout};
use codepuppy_contracts::models::{EngineModelFacts, EngineModelRef, ModelId, ModelKey, ModelSource, ProviderId};
use codepuppy_contracts::ports::{ManualClock, SequentialIdMint};
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, Sha256Digest, UtcTimestamp};
use codepuppy_contracts::runtime::ActivationReason;
use codepuppy_contracts::session::{PromptAdmission, PromptSubmissionSnapshot, SendFailure};
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};
use codepuppy_desktop::runtime::ResourceKind;
use codepuppy_desktop::{
    Composition, DesktopHost, HostConfig, HostEnvironment, PlatformWriteHardening, Surface, WindowShell,
};
use codepuppy_engine::FileRegistrationSource;
use codepuppy_models::{
    AccountFacts, ByokCatalogProvider, ByokModelMeta, CatalogError, CatalogFacts, CatalogModel, EngineModelsSnapshot,
    ModelCatalog, RegisteredFor, RegistrationSource,
};
use codepuppy_permissions::directory_fence::{DirectoryTargets, ProtectedRoots};
use codepuppy_platform::{HandedLaunch, InstanceClaim, RunningInstance, claim_instance};
use codepuppy_session::{PromptReconcilePort, PromptTransportPort, QueuedProbe, ReconcileOutcome, WaitsThere};
use codepuppy_ui::components::Component;
use codepuppy_ui::frame::ACCOUNT_KEY;
use codepuppy_ui::host::{A11yNode, ElementInfo, Env, Ime, Key, KeyEvent, Mods, Runtime};
use codepuppy_ui::{ChoiceLabel, Command, Locale, Node};

/// Every process of this computer that runs, each by its number and its command line. For a moment macOS does not tell
/// the command line of one that runs all the while, and `ps` has the name of the program in brackets in its place: an
/// engine was `15447 (bun)` once and itself again 37 ms later (2026-12-28). Such a one is asked for again until its line
/// is told or it has ended. One that ends just then never says it, and is waited for no longer than this.
pub fn command_lines() -> Vec<String> {
    let list = |of: &str| {
        let which = if of.is_empty() { vec!["-A"] } else { vec!["-p", of] };
        let listed = std::process::Command::new("/bin/ps").args(["-wwo", "pid=,stat=,command="]).args(which).output();
        String::from_utf8_lossy(&listed.unwrap().stdout).into_owned()
    };
    command_lines_of(list)
}

/// The same by what `list` prints: of all, or of those it is given.
pub fn command_lines_of(list: impl Fn(&str) -> String) -> Vec<String> {
    let (mut told, mut rows) = (Vec::new(), list(""));
    for _ in 0..40 {
        let mut untold = Vec::new();
        for row in rows.lines() {
            let (pid, rest) = row.trim_start().split_once(' ').unwrap();
            let (stat, command) = rest.trim_start().split_once(' ').unwrap_or((rest, ""));
            match command.trim_start() {
                _ if stat.starts_with('Z') => {}
                command if command.starts_with('(') => untold.push(pid),
                command => told.push(format!("{pid} {command}")),
            }
        }
        if untold.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
        rows = list(&untold.join(","));
    }
    told
}

/// Tall enough that every settings section, with its full option lists, is drawn without scrolling.
pub const VIEWPORT: (f32, f32) = (960.0, 4000.0);
pub const GENERATION: EngineGeneration = EngineGeneration::new(1);
pub const PLATFORM: &str = "codepuppy";
pub const BYOK: &str = "deepseek-byok";

static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

/// The target of a card about the one directory `path`, as it is now.
pub fn identified(path: &str) -> Option<DirectoryTargets> {
    DirectoryTargets::identify(&[path.to_owned()], &ProtectedRoots::default(), codepuppy_platform::restat_directory)
}

/// A data root for one test. Dropping it removes only a folder that it made itself.
pub struct TempRoot {
    pub path: PathBuf,
    pub channel: BuildChannel,
    owned: bool,
}

impl TempRoot {
    /// A fresh one under the system temporary directory.
    pub fn new(name: &str, channel: BuildChannel) -> TempRoot {
        Self::under(&std::env::temp_dir(), name, channel)
    }

    /// A fresh one under `parent`.
    pub fn under(parent: &Path, name: &str, channel: BuildChannel) -> TempRoot {
        let unique = NEXT_ROOT.fetch_add(1, Ordering::SeqCst);
        let path = parent.join(format!("cp-t05-{}-{unique}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        TempRoot { path, channel, owned: true }
    }

    /// One in a folder that belongs to somebody else, who also removes it.
    pub fn borrowed(path: PathBuf, channel: BuildChannel) -> TempRoot {
        TempRoot { path, channel, owned: false }
    }

    pub fn layout(&self) -> DataRootLayout {
        DataRootLayout { channel: self.channel, root: DataRoot::new(self.path.clone()).unwrap() }
    }

    pub fn compose(&self) -> Composition {
        codepuppy_desktop::compose(
            &self.layout(),
            &codepuppy_contracts::layout::EngineStorageRoots::IsolatedUnderDataRoot,
        )
        .unwrap()
    }
}

impl TempRoot {
    /// [`claim`] of this data root.
    pub fn claim(&self) -> RunningInstance {
        claim(&self.path)
    }
}

/// This process as the one of the data root at `path`, once whoever had it before has let go of it.
pub fn claim(path: &Path) -> RunningInstance {
    fs::create_dir_all(path).unwrap();
    match claim_instance(path, &HandedLaunch::default(), Duration::from_secs(20)).unwrap() {
        InstanceClaim::First(instance) => instance,
        taken => panic!("another host has {}: {taken:?}", path.display()),
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        if self.owned {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

pub fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

/// Puts the memory `id` of the user into `folder`, their own one, as 0.3.10 writes it, and returns its file. `scope` is
/// `user-private`, `project:<directory>` or `unassigned`; `state` is `active` or `candidate`.
pub fn write_memory(folder: &Path, id: &str, title: &str, [scope, state]: [&str; 2], body: &str) -> PathBuf {
    let file = folder.join("Memory").join(format!("{id}.md"));
    let head = format!("---\nid: {id}\ntitle: {title}\nscope: {scope}\nstate: {state}\n---\n");
    write(&file, format!("{head}{body}\n").as_bytes());
    file
}

/// Leaves `models` in the data root of `composition` as what an engine registered. For a host without an
/// engine of its own, which does not ask what it registered them for. The application leaves its own.
pub fn write_engine_models(composition: &Composition, models: &[(&str, &str)]) {
    let models: Vec<_> = models.iter().map(|(provider, model)| model_ref(provider, model)).collect();
    let anything = RegisteredFor { account: None, configuration: Sha256Digest::hash_bytes(b"") };
    let record = FileRegistrationSource::new(&composition.layout, GENERATION);
    record.keep(&anything, &models, &PlatformWriteHardening).unwrap();
}

/// Settings storage held in memory, with the same contract as the settings file store.
#[derive(Default)]
pub struct MemoryDocument {
    pub document: Mutex<Option<Vec<u8>>>,
    pub quarantined: Mutex<Vec<Vec<u8>>>,
}

/// A shared handle to one in-memory settings document.
#[derive(Clone, Default)]
pub struct MemorySettings(pub Arc<MemoryDocument>);

impl MemorySettings {
    pub fn bytes(&self) -> Option<Vec<u8>> {
        self.0.document.lock().unwrap().clone()
    }

    pub fn quarantined(&self) -> Vec<Vec<u8>> {
        self.0.quarantined.lock().unwrap().clone()
    }

    pub fn seed(bytes: &[u8]) -> MemorySettings {
        let settings = MemorySettings::default();
        *settings.0.document.lock().unwrap() = Some(bytes.to_vec());
        settings
    }
}

impl codepuppy_settings::Ports for MemorySettings {
    fn read_document(&self) -> Result<RawReadOutcome, StorageFailure> {
        Ok(match self.0.document.lock().unwrap().clone() {
            Some(bytes) => RawReadOutcome::Bytes(bytes),
            None => RawReadOutcome::Missing,
        })
    }

    fn commit_document(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        *self.0.document.lock().unwrap() = Some(bytes.to_vec());
        Ok(())
    }

    fn quarantine_corrupt(&self, raw: &[u8]) -> Result<(), StorageFailure> {
        self.0.quarantined.lock().unwrap().push(raw.to_vec());
        Ok(())
    }
}

/// Registration facts the test can change between refreshes.
#[derive(Clone)]
pub struct SwitchableRegistration(pub Arc<Mutex<Result<EngineModelsSnapshot, CatalogError>>>);

impl SwitchableRegistration {
    pub fn ready(models: &[(&str, &str)]) -> SwitchableRegistration {
        SwitchableRegistration(Arc::new(Mutex::new(Ok(ready(models)))))
    }

    pub fn set_ready(&self, models: &[(&str, &str)]) {
        *self.0.lock().unwrap() = Ok(ready(models));
    }
}

impl RegistrationSource for SwitchableRegistration {
    fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
        self.0.lock().unwrap().clone()
    }
}

pub fn model_ref(provider: &str, model: &str) -> EngineModelRef {
    EngineModelRef { provider_id: ProviderId::new(provider).unwrap(), model_id: ModelId::new(model).unwrap() }
}

pub fn model_key(source: ModelSource, provider: &str, model: &str) -> ModelKey {
    ModelKey { source, provider_id: ProviderId::new(provider).unwrap(), model_id: ModelId::new(model).unwrap() }
}

pub fn ready(models: &[(&str, &str)]) -> EngineModelsSnapshot {
    EngineModelsSnapshot {
        generation: GENERATION,
        facts: EngineModelFacts::Ready(models.iter().map(|(provider, model)| model_ref(provider, model)).collect()),
    }
}

/// Engine transport whose admissions and read-only probe answers are scripted in order.
#[derive(Default)]
pub struct ScriptedTransport {
    pub admissions: Mutex<VecDeque<PromptAdmission>>,
    pub probes: Mutex<VecDeque<ReconcileOutcome>>,
    pub queued_probes: Mutex<VecDeque<QueuedProbe>>,
    pub submitted: Mutex<Vec<PromptSubmissionSnapshot>>,
    pub probed: Mutex<Vec<(SessionId, MessageId)>>,
    /// What it answered that it let go of. It has nothing of that where no answer is scripted.
    pub let_go: Mutex<BTreeSet<MessageId>>,
    /// While set, every submission waits its turn here before it is answered.
    pub gate: Mutex<Option<Arc<StepGate>>>,
    /// While set, every probe waits its turn here before it is answered.
    pub probe_gate: Mutex<Option<Arc<StepGate>>>,
    /// The next submission ends the thread it runs on.
    pub die: std::sync::atomic::AtomicBool,
}

impl ScriptedTransport {
    /// Holds every later submission at a gate the test steps, like an engine that answers slowly.
    pub fn hold(&self) -> Arc<StepGate> {
        let gate = Arc::new(StepGate::default());
        *self.gate.lock().unwrap() = Some(Arc::clone(&gate));
        gate
    }

    /// Holds every later probe at a gate the test steps.
    pub fn hold_probes(&self) -> Arc<StepGate> {
        let gate = Arc::new(StepGate::default());
        *self.probe_gate.lock().unwrap() = Some(Arc::clone(&gate));
        gate
    }

    pub fn new(admissions: Vec<PromptAdmission>, probes: Vec<ReconcileOutcome>) -> Arc<ScriptedTransport> {
        Arc::new(ScriptedTransport {
            admissions: Mutex::new(admissions.into()),
            probes: Mutex::new(probes.into()),
            ..ScriptedTransport::default()
        })
    }

    pub fn submitted(&self) -> Vec<PromptSubmissionSnapshot> {
        self.submitted.lock().unwrap().clone()
    }

    pub fn probe_count(&self) -> usize {
        self.probed.lock().unwrap().len()
    }
}

pub fn ambiguous(cause: AmbiguousCause) -> PromptAdmission {
    PromptAdmission::Rejected { failure: SendFailure::Ambiguous { correlation_id: String::from("corr-t05"), cause } }
}

impl PromptTransportPort for ScriptedTransport {
    fn submit(&self, submission: &PromptSubmissionSnapshot) -> PromptAdmission {
        self.submitted.lock().unwrap().push(submission.clone());
        self.let_go.lock().unwrap().remove(&submission.message_id);
        let gate = self.gate.lock().unwrap().clone();
        if let Some(gate) = gate {
            gate.pass();
        }
        let die = self.die.swap(false, std::sync::atomic::Ordering::SeqCst);
        assert!(!die, "the submission ends its thread, as the test asked");
        self.admissions.lock().unwrap().pop_front().unwrap_or(PromptAdmission::Admitted)
    }
}

impl PromptReconcilePort for ScriptedTransport {
    fn probe_admitted(&self, session: &SessionId, message: &MessageId) -> ReconcileOutcome {
        self.probed.lock().unwrap().push((session.clone(), message.clone()));
        let gate = self.probe_gate.lock().unwrap().clone();
        if let Some(gate) = gate {
            gate.pass();
        }
        let is_out = self.let_go.lock().unwrap().contains(message);
        let unscripted = if is_out { ReconcileOutcome::Absent } else { ReconcileOutcome::StillUnknown };
        self.probes.lock().unwrap().pop_front().unwrap_or(unscripted)
    }

    fn probe_queued(&self, session: &SessionId, message: &MessageId) -> QueuedProbe {
        let scripted = self.queued_probes.lock().unwrap().pop_front();
        if let Some(outcome) = scripted {
            self.probed.lock().unwrap().push((session.clone(), message.clone()));
            let gate = self.probe_gate.lock().unwrap().clone();
            if let Some(gate) = gate {
                gate.pass();
            }
            return outcome;
        }
        match self.probe_admitted(session, message) {
            ReconcileOutcome::Absent => QueuedProbe::Absent,
            ReconcileOutcome::Accepted => QueuedProbe::Delivered,
            ReconcileOutcome::StillUnknown => QueuedProbe::StillUnknown,
        }
    }

    fn in_queue(&self, _: &SessionId) -> Option<Vec<WaitsThere>> {
        Some(Vec::new())
    }
}

/// Platform catalog with one model, the local BYOK catalog provider `deepseek` and its local
/// key (#595): the BYOK model is offered whether or not the engine registered it.
pub fn catalog() -> CatalogFacts {
    let mut model_meta = BTreeMap::new();
    model_meta.insert(ModelId::new("deepseek-chat").unwrap(), ByokModelMeta::default());
    CatalogFacts {
        platform_provider_id: Some(ProviderId::new(PLATFORM).unwrap()),
        catalog: Some(ModelCatalog {
            default_platform_model: Some(ModelId::new("fable").unwrap()),
            platform_models: vec![CatalogModel {
                id: ModelId::new("fable").unwrap(),
                name: String::from("Fable"),
                variants: Vec::new(),
            }],
            byok_providers: vec![ByokCatalogProvider {
                id: ProviderId::new("deepseek").unwrap(),
                name: String::from("DeepSeek"),
                model_meta,
            }],
        }),
        configured_providers: Vec::new(),
        local_keyed_byok_providers: vec![ProviderId::new(BYOK).unwrap()],
        ..CatalogFacts::default()
    }
}

pub fn signed_in() -> AccountFacts {
    AccountFacts { epoch: AccountEpoch::new(1), account: None, logged_in: true, account_usable: true, verified: true }
}

/// The directory every test window opens its chat in.
pub fn workspace() -> CanonicalDirectory {
    CanonicalDirectory::new("/tmp/cp-t05-workspace").unwrap()
}

pub fn config(locale: Locale) -> HostConfig {
    HostConfig { workspace: Some(workspace()), account: signed_in(), catalog: catalog(), locale }
}

pub fn clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_765_000_000_000)))
}

/// This build's environment with the test clock, deterministic ids and the test generation.
/// Every store the host keeps is still its data root's; only what is named here stands in for
/// the outside world.
pub fn environment(prompts: Option<Arc<dyn codepuppy_session::Ports>>) -> HostEnvironment {
    let mut environment = HostEnvironment::system(|_| None);
    environment.clock = clock();
    environment.ids = Arc::new(SequentialIdMint::default());
    // What the settings list of this computer is no part of a test.
    environment.user_files.system = None;
    environment.engine_generation = GENERATION;
    environment.prompts = prompts;
    environment
}

/// [`environment`] with an in-memory settings document and replayed registration facts in place
/// of the data root's settings and engine models files.
pub fn memory_environment(
    settings: MemorySettings,
    registration: Box<dyn RegistrationSource>,
    prompts: Option<Arc<dyn codepuppy_session::Ports>>,
) -> HostEnvironment {
    environment_with_settings(Box::new(settings), registration, prompts)
}

/// [`environment`] with any settings store and replayed registration facts.
pub fn environment_with_settings(
    settings: Box<dyn codepuppy_settings::Ports>,
    registration: Box<dyn RegistrationSource>,
    prompts: Option<Arc<dyn codepuppy_session::Ports>>,
) -> HostEnvironment {
    let mut environment = environment(prompts);
    environment.settings = Some(settings);
    environment.registration = Some(registration);
    environment
}

/// The host of `root`, built the way the binary builds it.
pub fn host_in(root: &TempRoot, config: HostConfig, environment: HostEnvironment) -> DesktopHost {
    root.compose().desktop_host(config, environment)
}

/// A gate a settings commit waits at, like an fsync that has not returned yet.
#[derive(Default)]
pub struct CommitGate {
    state: Mutex<(bool, usize)>,
    changed: std::sync::Condvar,
    rescued: std::sync::atomic::AtomicBool,
}

impl CommitGate {
    /// Opens the gate after `after` from a separate thread, so a test whose own thread is stuck
    /// behind the commit fails instead of hanging. [`CommitGate::rescued`] reports it.
    pub fn watchdog(gate: &Arc<CommitGate>, after: std::time::Duration) {
        let gate = Arc::clone(gate);
        std::thread::spawn(move || {
            std::thread::sleep(after);
            if !gate.state.lock().unwrap().0 {
                gate.rescued.store(true, Ordering::SeqCst);
                gate.open();
            }
        });
    }

    /// Whether the watchdog had to open the gate.
    pub fn rescued(&self) -> bool {
        self.rescued.load(Ordering::SeqCst)
    }

    /// Lets every waiting and later commit through.
    pub fn open(&self) {
        self.state.lock().unwrap().0 = true;
        self.changed.notify_all();
    }

    /// How many commits have reached the gate.
    pub fn entered(&self) -> usize {
        self.state.lock().unwrap().1
    }

    /// Waits until a commit has reached the gate.
    pub fn wait_entered(&self) {
        let mut state = self.state.lock().unwrap();
        while state.1 == 0 {
            state = self.changed.wait(state).unwrap();
        }
    }

    fn pass(&self) {
        let mut state = self.state.lock().unwrap();
        state.1 += 1;
        self.changed.notify_all();
        while !state.0 {
            state = self.changed.wait(state).unwrap();
        }
    }
}

/// A gate background calls pass one at a time: the n-th caller waits until `release(n)`. A caller
/// or a test waits at most [`StepGate::PATIENCE`], so a test stuck behind the gate fails instead of
/// hanging.
#[derive(Default)]
pub struct StepGate {
    /// Callers that arrived, and how many may leave.
    state: Mutex<(usize, usize)>,
    changed: std::sync::Condvar,
    /// Callers that left without being let go.
    overstayed: AtomicU64,
}

impl StepGate {
    pub const PATIENCE: std::time::Duration = std::time::Duration::from_secs(30);

    /// Arrives at the gate and waits for its turn to leave.
    pub fn pass(&self) {
        let mut state = self.state.lock().unwrap();
        state.0 += 1;
        let place = state.0;
        self.changed.notify_all();
        let (_state, waited) = self.changed.wait_timeout_while(state, Self::PATIENCE, |state| state.1 < place).unwrap();
        if waited.timed_out() {
            self.overstayed.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// Callers that left because their patience ended, not because the test let them go. A test that
    /// proves something happens while a caller waits asserts that there is none.
    pub fn overstayed(&self) -> u64 {
        self.overstayed.load(Ordering::SeqCst)
    }

    /// Waits until `count` callers have arrived.
    pub fn wait_entered(&self, count: usize) {
        let state = self.state.lock().unwrap();
        let (state, _) = self.changed.wait_timeout_while(state, Self::PATIENCE, |state| state.0 < count).unwrap();
        assert!(state.0 >= count, "only {} of {count} calls arrived", state.0);
    }

    pub fn entered(&self) -> usize {
        self.state.lock().unwrap().0
    }

    /// Lets the first `count` callers leave.
    pub fn release(&self, count: usize) {
        self.state.lock().unwrap().1 = count;
        self.changed.notify_all();
    }

    /// Lets every caller leave.
    pub fn open(&self) {
        self.release(usize::MAX);
    }
}

/// In-memory settings whose commits wait at a [`CommitGate`].
pub struct GatedSettings {
    pub inner: MemorySettings,
    pub gate: Arc<CommitGate>,
}

impl codepuppy_settings::Ports for GatedSettings {
    fn read_document(&self) -> Result<RawReadOutcome, StorageFailure> {
        codepuppy_settings::Ports::read_document(&self.inner)
    }

    fn commit_document(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        self.gate.pass();
        codepuppy_settings::Ports::commit_document(&self.inner, bytes)
    }
}

/// The host of `composition` over its own settings and engine models files.
pub fn file_host(
    composition: &Composition,
    prompts: Option<Arc<dyn codepuppy_session::Ports>>,
    config: HostConfig,
) -> DesktopHost {
    composition.desktop_host(config, environment(prompts))
}

// ── headless Rune helpers ───────────────────────────────────────────────────────────────

pub fn runtime(shell: WindowShell, system_dark: bool) -> Runtime<WindowShell> {
    let mut rt = shell.headless(VIEWPORT, Env::new(system_dark, 2.0));
    rt.frame(0.0);
    rt
}

/// Redraws `rt` after another window or a background requester changed the services, once every
/// queued settings write and memory job has landed.
pub fn refresh(rt: &mut Runtime<WindowShell>) {
    rt.state.flush_background();
    rt.invalidate();
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(0.0);
}

pub fn element<S>(rt: &Runtime<S>, key: &str) -> Option<ElementInfo> {
    rt.elements().into_iter().find(|info| info.key.as_deref() == Some(key) && !info.exiting)
}

/// The text a keyed text element shows.
pub fn text_of<S>(rt: &Runtime<S>, key: &str) -> Option<String> {
    element(rt, key).and_then(|info| info.text)
}

/// Accessible name of a keyed element.
pub fn label_of(rt: &Runtime<WindowShell>, key: &str) -> Option<String> {
    element(rt, key).and_then(|info| info.label.or(info.accessible_name))
}

/// Presses `key` and draws the next frames, without waiting for queued settings writes.
pub fn press_only<S>(rt: &mut Runtime<S>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} not drawn"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(0.0);
}

/// The messages of the chat of `window` the engine did not say it has yet.
pub fn on_its_way(host: &DesktopHost, window: WindowId) -> Vec<String> {
    let (session, key) = (host.session_snapshot(), host.draft_key(window).unwrap());
    session.on_its_way(&key).into_iter().map(|sent| sent.said.text.clone()).collect()
}

/// Lets queued settings writes and memory jobs land and redraws, as the window's poll would.
pub fn settle_writes(rt: &mut Runtime<WindowShell>) {
    rt.state.flush_background();
    rt.invalidate();
    rt.frame(0.0);
}

pub fn press(rt: &mut Runtime<WindowShell>, key: &str) {
    press_only(rt, key);
    settle_writes(rt);
}

/// Unfolds what was done on the way to the answer `rt` shows: the line of the steps, then the first of them.
/// Where nothing was done there is nothing to unfold.
pub fn unfold_steps(rt: &mut Runtime<WindowShell>) {
    let keys = |rt: &Runtime<WindowShell>| rt.elements().into_iter().filter_map(|info| info.key);
    let steps = keys(rt).find(|key| key.starts_with("conversation/turn-") && key.ends_with(":steps"));
    let Some(steps) = steps else { return };
    press_only(rt, &steps);
    let mut listed = keys(rt).skip_while(|key| *key != format!("{steps}:list"));
    let step = listed.find(|key| key.starts_with("conversation/item-")).unwrap();
    press_only(rt, &step);
}

/// Shows the picker page of the models, which no entry leads to: its command does.
pub fn show_models(rt: &mut Runtime<WindowShell>) {
    host_of(rt).run_command(rt.state.window(), Command::SurfaceModels).unwrap();
    refresh(rt);
}

/// Presses the option `text` of the drop-down `select`.
pub fn pick_option(rt: &mut Runtime<WindowShell>, select: &str, text: &str) {
    press_only(rt, select);
    let option = rt.elements().into_iter().find(|info| {
        let named = info.key.as_deref().is_some_and(|key| key.split('#').next() == Some(select) && key != select);
        named && [&info.label, &info.accessible_name, &info.text].into_iter().flatten().any(|said| said == text)
    });
    press(rt, &option.and_then(|info| info.key).unwrap_or_else(|| panic!("{select} does not offer {text}")));
}

/// The choice of the model new chats start on.
pub const NEW_CHAT_MODEL: &str = "models/new-chat";

/// Not a button of the page: signing in as somebody else goes by its command while an account is signed in.
pub const OTHER_ACCOUNT: &str = "command:account.sign-in";

/// Starts a sign-in with `button` of the page, or as somebody else ([`OTHER_ACCOUNT`]).
pub fn start_sign_in(rt: &mut Runtime<WindowShell>, button: &str) {
    if button != OTHER_ACCOUNT {
        return press_only(rt, button);
    }
    let window = rt.state.window();
    rt.state.host().run_command(window, Command::AccountSignIn).unwrap();
    rt.invalidate();
    rt.frame(0.0);
}

/// Signs out the way a user does: at the end of the menu of the picture.
pub fn sign_out_by_menu(rt: &mut Runtime<WindowShell>) {
    press_only(rt, ACCOUNT_KEY);
    press(rt, "account/sign-out");
}

/// The balance the page of the account shows; empty while it is not read.
pub fn balance(rt: &Runtime<WindowShell>) -> String {
    let page = rt.state.host().page(rt.state.window()).unwrap();
    match page.find("account/balance") {
        Some(Node::Component(Component::Figure(balance))) => match &balance.value {
            ChoiceLabel::Text(shown) => shown.clone(),
            other => panic!("{other:?}"),
        },
        None => String::new(),
        other => panic!("{other:?}"),
    }
}

/// Leaves the page of the account and opens it again, which has everything asked for anew. Waits for no answer.
pub fn reopen_account(rt: &mut Runtime<WindowShell>) {
    let window = rt.state.window();
    for surface in [Surface::Conversation, Surface::Account] {
        rt.state.host().set_surface(window, surface);
    }
    rt.invalidate();
    rt.frame(1.0 / 60.0);
}

/// The same, and waits for the answers.
pub fn look_at_account_again(rt: &mut Runtime<WindowShell>) {
    reopen_account(rt);
    settle_writes(rt);
}

pub fn key(rt: &mut Runtime<WindowShell>, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(0.0);
    settle_writes(rt);
}

/// Delivers an input method event through Rune's dispatch, as the platform input method would.
pub fn ime(rt: &mut Runtime<WindowShell>, event: Ime) {
    rt.ime(event);
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(0.0);
    settle_writes(rt);
}

/// The accessibility tree node Rune publishes for the element keyed `key`.
pub fn a11y_node(rt: &Runtime<WindowShell>, key: &str) -> Option<A11yNode> {
    rt.accessibility_tree().nodes.into_iter().map(|(_, node)| node).find(|node| node.author_id() == Some(key))
}

pub fn focused(rt: &Runtime<WindowShell>) -> Option<String> {
    rt.elements().into_iter().find(|info| info.focused).and_then(|info| info.key)
}

/// Moves keyboard focus to `target` with Tab, as a keyboard user would.
pub fn tab_to(rt: &mut Runtime<WindowShell>, target: &str) -> Vec<String> {
    let mut visited = Vec::new();
    for _ in 0..64 {
        if focused(rt).as_deref() == Some(target) {
            return visited;
        }
        key(rt, Key::Tab, Mods::NONE);
        if let Some(now) = focused(rt) {
            visited.push(now);
        }
    }
    panic!("{target} is not reachable with Tab; visited {visited:?}")
}

/// Types `text` into the focused control.
pub fn type_text(rt: &mut Runtime<WindowShell>, text: &str) {
    key(rt, Key::Text(text.to_owned()), Mods::NONE);
}

/// Keys of the parts of the window that scroll: the page, and the columns beside it.
const PLACES: [&str; 3] = ["app/body", "app/rail", "app/sidebar"];

/// Where the part of the window is that `key` is drawn in.
fn place_of(rt: &Runtime<WindowShell>, key: &str) -> [f32; 4] {
    let [x, _, width, _] = element(rt, key).unwrap_or_else(|| panic!("{key} not drawn")).rect;
    let middle = x + width / 2.0;
    let places = PLACES.into_iter().filter_map(|place| element(rt, place)).map(|place| place.rect);
    let mut holding = places.filter(|[left, _, width, _]| (*left..=left + width).contains(&middle));
    holding.next().unwrap_or_else(|| panic!("{key} is in no part of the window"))
}

/// Every control of the page the settings open with.
pub const GENERAL_CONTROLS: [&str; 9] = [
    "settings/followup#0",
    "settings/followup#1",
    "settings/show-custom-agents",
    "settings/release-notes",
    "settings/language",
    "settings/font-size:less",
    "settings/font-size",
    "settings/font-size:more",
    "settings/open-files-with",
];

/// The `keys` that are not wholly inside the part of the window they are drawn in.
pub fn out_of_view<'a>(rt: &Runtime<WindowShell>, keys: &[&'a str]) -> Vec<&'a str> {
    let inside = |key: &str| {
        let [left, top, width, height] = place_of(rt, key);
        let [x, y, w, h] = element(rt, key).unwrap_or_else(|| panic!("{key} not drawn")).rect;
        x >= left && y >= top && x + w <= left + width && y + h <= top + height
    };
    keys.iter().copied().filter(|key| !inside(key)).collect()
}

/// Turns the wheel over the part of the window `key` is in until `key` is wholly in view, however long the page is. It
/// cannot be scrolled there once a turn moves nothing any more.
pub fn scroll_to(rt: &mut Runtime<WindowShell>, key: &str) {
    let [left, top, width, height] = place_of(rt, key);
    while !out_of_view(rt, &[key]).is_empty() {
        let before = element(rt, key).unwrap().rect;
        let above = before[1] < top;
        rt.wheel(left + width / 2.0, top + height / 2.0, if above { 80.0 } else { -80.0 });
        rt.frame(1.0 / 60.0);
        rt.settle_all();
        rt.frame(0.0);
        let after = element(rt, key).unwrap_or_else(|| panic!("{key} not drawn")).rect;
        assert!(after != before, "{key} cannot be scrolled into view: {after:?}");
    }
}

/// Types `size` over the font size `rt` shows and applies it with Return, without waiting for the
/// queued write.
pub fn type_font_size(rt: &mut Runtime<WindowShell>, size: u32) {
    press_only(rt, "settings/font-size");
    let typed = [Key::Backspace, Key::Backspace, Key::Text(size.to_string()), Key::Enter];
    for key in typed {
        rt.key(KeyEvent { key, mods: Mods::NONE });
        rt.frame(1.0 / 60.0);
    }
}

/// Everything that can have the focus or be operated has an accessible name.
pub fn assert_accessible(rt: &Runtime<WindowShell>) {
    const INTERACTIVE: [&str; 6] = ["button", "switch", "option", "textbox", "tab", "radio"];
    let nameless = |info: &ElementInfo| {
        let name = info.label.as_ref().or(info.accessible_name.as_ref());
        name.is_none_or(|name| name.trim().is_empty())
    };
    let elements = rt.elements();
    // The box of a text has the keyboard and puts the reader on the text itself, which has its key.
    let is_text = |info: &ElementInfo| info.role == "textbox" && !nameless(info);
    let texts: Vec<_> = elements.iter().filter(|info| is_text(info)).filter_map(|info| info.key.clone()).collect();
    let is_box = |info: &ElementInfo| info.role == "group" && info.key.as_ref().is_some_and(|key| texts.contains(key));
    let asked = |info: &ElementInfo| (info.focusable && !is_box(info)) || INTERACTIVE.contains(&info.role);
    let nameless = elements.iter().filter(|info| asked(info) && nameless(info));
    let nameless: Vec<_> = nameless.map(|info| (&info.key, info.role)).collect();
    assert_eq!(nameless, [], "without an accessible name");
}

/// One drawn element as the tests compare it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drawn {
    pub key: Option<String>,
    pub role: &'static str,
    pub label: Option<String>,
    pub text: Option<String>,
    pub disabled: bool,
}

/// Keys, roles, names, texts and disabled flags of every drawn element: the rendered tree.
pub fn rendered(rt: &Runtime<WindowShell>) -> Vec<Drawn> {
    rt.elements()
        .into_iter()
        .map(|info| Drawn {
            key: info.key,
            role: info.role,
            label: info.label,
            text: info.text,
            disabled: info.disabled,
        })
        .collect()
}

/// Why the engines of `host` were started or asked for, in order.
pub fn engine_asked_for(host: &DesktopHost) -> Vec<ActivationReason> {
    let activations = host.runtime_diagnostics().activations();
    let engines = activations.iter().filter(|entry| entry.kind == Some(ResourceKind::Engine));
    engines.map(|entry| entry.record.reason).collect()
}

pub fn host_of(rt: &Runtime<WindowShell>) -> &DesktopHost {
    rt.state.host()
}
