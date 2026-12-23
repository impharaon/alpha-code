//! The engine Production starts: the sidecar that hosts it, run and stopped by the engine adapter's
//! own supervisor (ADR-059#runtime, ADR-061#rust, design §4.9 RT-04, RT-07..RT-11).
//!
//! Building the activator looks at nothing and writes nothing. A start looks for the installed
//! files each time, so an installation that arrives later is found by the next request: first in the
//! data root, then in the resources the application was packaged with. It then
//! prepares the engine's own directories, compiles the fence of this data root and hands both to
//! [`ManagedEngineSupervisor`], with the model route and the credentials of the account the engine is
//! started for. What the engine only reads (its instructions, its configuration, the models of the
//! platform) is written before the process exists. The connection that comes back is every engine port
//! at once.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, UNIX_EPOCH};

use codepuppy_account::{EndpointUrl, ModelAccess};
use codepuppy_contracts::entities::{
    AccountEpoch, CanonicalDirectory, EngineGeneration, EnginePurpose, ServerOwner, SessionId,
};
use codepuppy_contracts::layout::{DataRootLayout, EngineStorageRoots, LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::ports::{ClockPort, MonotonicInstant};
use codepuppy_contracts::primitives::{Sha256Digest, Sha256Hasher, UtcTimestamp};
use codepuppy_contracts::runtime::RuntimeState;
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome};
use codepuppy_engine::sidecar_wire::{
    BootstrapInput, BootstrapPaths, BootstrapSwitches, CloudAccessReply, CloudAccessState, CloudCallReply,
    CloudFailureNext, CloudToolFailure, CredentialRefEntry, CredentialUse, CredentialsSnapshot, CredentialsTable,
    ExtPluginPaths, FenceRuntime, HostCodeBeginReply, HostCodeError, HostCodeSettleReply, HostNotice,
    HubInstallSubjectReply, HubStatusReply, HubViewReply, InstallSubjectFailure, NativeFileSyncFailure,
    NativeFileSyncReply, PackageManagerEnvironment, PackageManagerReply, PinnedFileFailure, PinnedFileResult,
    PlatformBootstrap, ProjectConfigSections, ProjectConfigViewReply, UnattendedSession, WorkspaceWriteProbeReply,
    WriteProbeOutcome, WriteScopeReply, WriteScopeResult, WriteScopeUnavailable,
};
use codepuppy_engine::{
    ClientTimeouts, EngineApproval, EngineConfigFiles, EngineConnectionHandle, EngineConnections, EngineEventStream,
    EngineLiveNotification, EngineLost, EngineReadError, EngineStorageSet, HostReply, LiveEngineRegistrationSource,
    ManagedEngineProcess, ManagedEngineSpec, ManagedEngineSupervisor, ManagedLimits, ManagedNodeRuntime,
    PerceptionFiles, ProjectionOutcome, SessionCapabilities, SidecarCall, SidecarHost, SidecarInbound, SidecarReply,
    StartError, StartedEngine, UnattendedDelivery, plan_instructions, prepare_engine_directory,
    project_user_engine_config, resolve_engine_storage,
};
use codepuppy_extensions::decoder::{KernelError, KernelErrorCode, decode_package};
use codepuppy_extensions::encoding::format_iso_utc;
use codepuppy_extensions::supervisor::TripReason;
use codepuppy_models::{applied_platform_catalog, byok_adapter, decode_model_catalog_v4};
use codepuppy_platform::{
    HostTarget, SystemClock, compile_seatbelt_profile, host_target, own_executable, packaged_resources,
    prepare_channel_root, xdg_environment,
};
use codepuppy_session::timeline::HistorySnapshot;
use codepuppy_storage::{PolicyJsonStores, read_raw, relative_path, resolve_data_layout, write_durable};
use serde::Serialize;
use serde_json::{Map, Value, json};

use super::account_link::AccountLink;
use super::egress::EngineEgress;
use super::engine::{
    EngineActivatorPort, EngineInstanceId, EngineLivePort, EngineLossWatcher, EngineReadiness, EngineRuntimePorts,
    EngineStart,
};
use super::local::{data_root_fence_of, policy_account};
use super::pinned_files::{PINNED_FILES_MANIFEST, PinnedFiles};
use super::{CompositionError, PlatformWriteHardening};
use crate::application::approval_desk::WriteFence;
use crate::application::{AdmittedAnswer, AskingEngine, SidecarAnswers};
use crate::runtime::{StartFailure, StopReport};

/// How often a start under way looks whether anybody still waits for it.
const CANCEL_POLL: Duration = Duration::from_millis(10);

/// The user's own working folder in their home, where work without a project runs
/// (ADR-025#workspace).
const USER_WORKSPACE: &str = "code-puppy";

/// The configuration of an engine the user installed themselves, in their home. Named so the engine
/// tells it from its own.
const STANDALONE_CONFIG: &str = ".config/opencode";

/// The credential file names the engine asks for (`codepuppy-secret-files.ts`): the platform's, and
/// what stands before the id of a custom endpoint. A built-in provider has its own name.
const PLATFORM_CREDENTIAL: &str = "CODEPUPPY_API_KEY";
const CUSTOM_PROVIDER_CREDENTIAL: &str = "custom-provider--";

/// The package that operates the windows of this computer, and the connector it brings
/// (`computer-use-service.ts`).
const COMPUTER_USE_PACKAGE: &str = "package:computer-use";
const COMPUTER_USE_CONNECTOR: &str = "codepuppy-computer-use";

/// Where a project keeps skills of its own (`PROJECT_SKILLS_ENTRY` of `engine-explicit-config.ts`). The
/// engine looks a relative folder up in the project a session works in, so each project has its own.
const PROJECT_SKILLS: &str = "./.codepuppy/skills";

/// What the operator of this computer sets to keep every engine from taking memories along, whatever
/// the user's settings say (engine:ADR-045#injection).
const MEMORY_INJECT_DISABLE: [&str; 2] = ["CODEPUPPY_MEMORY_INJECT_DISABLE", "ALPHA_MEMORY_INJECT_DISABLE"];

/// Whether the variable `value` switches something on, as every switch is read (`exportedFlag` of
/// `codepuppy-bootstrap.ts`).
fn switched_on(value: &str) -> bool {
    ["1", "true", "yes", "on"].contains(&value.trim().to_lowercase().as_str())
}

// ── the installation ─────────────────────────────────────────────────────────────────────────

/// The files of one engine installation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineInstall {
    /// The Node that runs the entry.
    pub runtime: ManagedNodeRuntime,
    /// The sidecar script that hosts the engine.
    pub entry: PathBuf,
    /// The native module with which the sidecar enters its fence on macOS.
    pub fence_addon: PathBuf,
    /// The folder of the ext plugin; a sidecar without it refuses to report ready.
    pub ext_plugin: Option<PathBuf>,
    pub office_manifest: PathBuf,
}

impl EngineInstall {
    /// The installation in the data root's `runtimes/`, under the names the packaged desktop gives
    /// its resources.
    pub fn bundled(layout: &ResolvedDataLayout) -> Self {
        Self::in_runtimes(layout.path(LayoutKey::Runtimes))
    }

    /// The installation packaged with the application around `executable`, under the same names.
    /// `None` when there is no such program.
    pub fn packaged(executable: &Path) -> Option<Self> {
        packaged_resources(executable).map(|own| Self::in_runtimes(&own.join(relative_path(LayoutKey::Runtimes))))
    }

    fn in_runtimes(runtimes: &Path) -> Self {
        let engine = runtimes.join("engine");
        let node = match host_target() {
            HostTarget::Windows => engine.join("node").join("node.exe"),
            HostTarget::MacOs | HostTarget::Linux | HostTarget::Other => engine.join("node").join("bin").join("node"),
        };
        Self {
            runtime: ManagedNodeRuntime::Node(node),
            entry: engine.join("sidecar.js"),
            fence_addon: engine.join("codepuppy-fence").join("codepuppy_fence.node"),
            ext_plugin: Some(engine.join("codepuppy-ext")),
            office_manifest: engine.join("office-mcp").join("tools.json"),
        }
    }

    /// Whether everything a start needs is there now.
    pub fn is_materialized(&self) -> bool {
        let (ManagedNodeRuntime::Node(program) | ManagedNodeRuntime::ElectronAsNode(program)) = &self.runtime;
        program.is_file()
            && self.entry.is_file()
            && (host_target() != HostTarget::MacOs || self.fence_addon.is_file())
            && self.ext_plugin.as_ref().is_none_or(|ext| ext.join("server.js").is_file())
    }

    /// The skills that come with this installation, beside its entry; `None` for one without any.
    fn factory_skills(&self) -> Option<PathBuf> {
        Some(self.entry.with_file_name("skills")).filter(|skills| skills.is_dir())
    }

    /// The pinned files this installation names, as the data root has them.
    fn pinned_files(&self, layout: &ResolvedDataLayout) -> PinnedFiles {
        let manifest = self.entry.with_file_name(PINNED_FILES_MANIFEST);
        PinnedFiles::new(manifest, layout.path(LayoutKey::PinnedFiles).to_path_buf())
    }
}

/// What an activator is told about this computer.
#[derive(Clone, Debug)]
pub struct ManagedEngineConfig {
    pub install: EngineInstall,
    /// The user's home directory; `None` asks the operating system when an engine starts.
    pub home: Option<PathBuf>,
    pub limits: ManagedLimits,
    /// The operator switched the memories off for every engine. What the user chose in the settings is
    /// not said here: a running engine follows that by itself, by what its host writes for it to read.
    pub memory_inject_disabled: bool,
}

impl ManagedEngineConfig {
    /// The installation the data root carries, for the user who runs this process.
    pub fn bundled(layout: &ResolvedDataLayout) -> Self {
        let install = EngineInstall::bundled(layout);
        Self { install, home: None, limits: ManagedLimits::DEFAULT, memory_inject_disabled: false }
    }

    /// The same with the switches of the operator, which `read_variable` finds in the environment.
    pub fn switched_by(self, read_variable: impl Fn(&str) -> Option<String>) -> Self {
        let on = |name: &str| read_variable(name).is_some_and(|value| switched_on(&value));
        Self { memory_inject_disabled: MEMORY_INJECT_DISABLE.into_iter().any(on), ..self }
    }
}

// ── the host's side of a running engine ──────────────────────────────────────────────────────

/// Answers what a running engine asks its host: the host's own state through [`SidecarAnswers`], the
/// pinned files from the installation. A question nobody can answer (before the host took over, or
/// once it is gone) is told so in its own words at once, so the engine never waits for an answer
/// that will not come, and nothing is reported as done.
struct EngineDesk {
    watcher: Mutex<Option<Arc<dyn EngineLossWatcher>>>,
    /// The host's answers, once the composition handed them over.
    answers: OnceLock<SidecarAnswers>,
    /// What each engine that may ask was started with, and the files its installation pins.
    engines: Mutex<HashMap<EngineGeneration, (AskingEngine, PinnedFiles)>>,
}

/// One question on its way, with everything its answer needs.
struct Question {
    /// The host's answers and their leave to answer this question; `None` before the host took over
    /// and while its data root is cleared.
    answers: Option<(SidecarAnswers, AdmittedAnswer)>,
    engine: Option<(AskingEngine, PinnedFiles)>,
    message: SidecarInbound,
    reply: SidecarReply,
}

impl Question {
    fn answer(self) {
        let known = match (&self.message, &self.answers, &self.engine) {
            (SidecarInbound::PinnedFile(asked), _, Some((_, pinned))) => {
                Some(HostReply::PinnedFile(pinned.deliver(&asked.file_id)))
            }
            (asked, Some((answers, admitted)), Some((engine, _))) => answers.answer_admitted(admitted, engine, asked),
            _ => None,
        };
        self.send(known);
    }

    /// Tells the engine what is known, or that nobody can answer.
    fn send(self, known: Option<HostReply>) {
        if let Some(answer) = known.or_else(|| not_served(&self.message)) {
            // An engine that ended meanwhile needs no answer.
            self.reply.send(&answer).ok();
        }
    }
}

/// Runs `work` with `given` on a thread of its own; hands `given` back when there is none to have.
fn aside<T: Send + 'static>(given: T, work: impl FnOnce(T) + Send + 'static) -> Result<(), T> {
    let handed = Arc::new(Mutex::new(Some(given)));
    let taken = Arc::clone(&handed);
    let run = move || {
        let given = lock(&taken).take();
        if let Some(given) = given {
            work(given);
        }
    };
    match thread::Builder::new().name(String::from("codepuppy-engine-answer")).spawn(run) {
        Ok(_) => Ok(()),
        Err(_) => lock(&handed).take().map_or(Ok(()), Err),
    }
}

const NOT_SERVED: &str = "this host does not serve the request";

fn not_served(message: &SidecarInbound) -> Option<HostReply> {
    let error = || NOT_SERVED.to_owned();
    Some(match message {
        SidecarInbound::WriteProbe(_) => HostReply::WriteProbe(WorkspaceWriteProbeReply {
            outcome: WriteProbeOutcome::Unknown,
            detail: Some(error()),
        }),
        // Untrusted: nothing executable of a project is let through unasked (ADR-049#project-trust).
        SidecarInbound::ProjectConfigView(asked) => HostReply::ProjectConfigView(ProjectConfigViewReply::new(
            asked.directory.clone(),
            false,
            ProjectConfigSections::default(),
        )),
        SidecarInbound::HostCodeBegin(_) => {
            HostReply::HostCodeBegin(HostCodeBeginReply::refused(HostCodeError::RuntimeUnavailable))
        }
        SidecarInbound::HostCodeSettle(_) => HostReply::HostCodeSettle(HostCodeSettleReply { ok: false }),
        SidecarInbound::HubView(_) => HostReply::HubView(HubViewReply::Failed { error: error() }),
        SidecarInbound::HubStatus(_) => HostReply::HubStatus(HubStatusReply::Failed { error: error() }),
        SidecarInbound::HubInstallSubject(_) => {
            HostReply::HubInstallSubject(HubInstallSubjectReply::failed(InstallSubjectFailure::Unavailable))
        }
        SidecarInbound::WriteScope(_) => HostReply::WriteScope(WriteScopeReply {
            result: WriteScopeResult::Failed { error: WriteScopeUnavailable::Unavailable },
        }),
        SidecarInbound::PackageManager => HostReply::PackageManager(PackageManagerReply::UNAVAILABLE),
        SidecarInbound::CloudAccess => {
            HostReply::CloudAccess(CloudAccessReply { state: CloudAccessState::LoggedOut, host: None })
        }
        SidecarInbound::CloudCall(_) => HostReply::CloudCall(CloudCallReply::failed(
            CloudToolFailure::new("unavailable", NOT_SERVED, CloudFailureNext::None),
            None,
        )),
        SidecarInbound::PackageSource(_) => HostReply::PackageSource(NativeFileSyncReply::Failed {
            code: NativeFileSyncFailure::Unavailable,
            message: error(),
        }),
        SidecarInbound::PinnedFile(_) => {
            HostReply::PinnedFile(PinnedFileResult::Failed { failure: PinnedFileFailure::Other, detail: error() })
        }
        SidecarInbound::Ready(_)
        | SidecarInbound::Heartbeat(_)
        | SidecarInbound::FatalStartup(_)
        | SidecarInbound::UnattendedAck(_) => return None,
    })
}

impl EngineDesk {
    /// The host's answers, with the leave to give one now. It is taken on the thread that was asked, so
    /// a data clear knows of every answer from the moment its question arrived.
    fn admitted(&self) -> Option<(SidecarAnswers, AdmittedAnswer)> {
        let answers = self.answers.get()?;
        Some((answers.clone(), answers.admit()?))
    }

    /// Whether the cloud tools would answer `engine` now: what it is told when it asks that itself.
    fn cloud_ready(&self, engine: &AskingEngine) -> bool {
        let Some((answers, admitted)) = self.admitted() else { return false };
        let access = answers.answer_admitted(&admitted, engine, &SidecarInbound::CloudAccess);
        matches!(access, Some(HostReply::CloudAccess(access)) if access.state == CloudAccessState::Ready)
    }

    /// The engine of `generation` broke. Whether a package it had loaded is to blame is the host's to
    /// find out.
    fn broke(&self, generation: EngineGeneration, reason: TripReason) {
        lock(&self.engines).remove(&generation);
        if let Some(admitted) = self.admitted() {
            aside(admitted, move |(answers, admitted)| answers.engine_broke_admitted(&admitted, generation, reason))
                .ok();
        }
    }
}

impl SidecarHost for EngineDesk {
    /// The thread that reads the engine's pipe only takes the question: an answer may need the disk
    /// or the cloud.
    fn receive(&self, call: SidecarCall) {
        let SidecarCall { generation, message, reply: Some(reply) } = call else { return };
        let engine = lock(&self.engines).get(&generation).cloned();
        let answers = self.admitted();
        if let Err(question) = aside(Question { answers, engine, message, reply }, Question::answer) {
            question.send(None);
        }
    }

    fn engine_lost(&self, lost: EngineLost) {
        let watcher = lock(&self.watcher).clone();
        if let Some(watcher) = watcher {
            watcher.engine_lost(lost.report.generation);
        }
        self.broke(lost.report.generation, TripReason::SidecarUnexpectedExit);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

// ── the activator ────────────────────────────────────────────────────────────────────────────

/// Starts the engines of one data root as processes of their own, on [`ManagedEngineSupervisor`].
pub struct ManagedEngineActivator {
    supervisor: ManagedEngineSupervisor,
    desk: Arc<EngineDesk>,
    layout: ResolvedDataLayout,
    storage: EngineStorageSet,
    policy: PolicyJsonStores,
    user_config: EngineConfigFiles,
    /// What the engines read first of all.
    instructions: PerceptionFiles,
    config: ManagedEngineConfig,
    /// The installation the application was packaged with, for a data root that carries none.
    packaged: Option<EngineInstall>,
    /// The proxies its engines leave through, once the composition handed them over.
    egress: OnceLock<Arc<EngineEgress>>,
    /// The account its engines call models as, once the composition handed it over.
    account: OnceLock<Arc<AccountLink>>,
    /// The one its supervisor tells the time by.
    clock: Arc<dyn ClockPort>,
    next: AtomicU64,
    running: Mutex<HashMap<EngineInstanceId, Running>>,
}

/// An engine that was started and is not confirmed gone.
struct Running {
    purpose: EnginePurpose,
    generation: EngineGeneration,
    account_epoch: AccountEpoch,
    /// Whose rules it goes by. It is told once, as it starts.
    policy_account: Option<String>,
    /// What it was started with. The keys of the providers are part of what it loaded then.
    started_with: ModelsGiven,
    /// What it was handed last.
    given: ModelsGiven,
    /// The credential tables it was handed since its start.
    revision: u64,
}

/// What an engine was given to call models with, told apart without keeping a credential.
#[derive(Clone, PartialEq, Eq)]
struct ModelsGiven {
    /// The platform's endpoint and which credential goes with it.
    platform: Option<(EndpointUrl, Sha256Digest)>,
    provider_keys: Sha256Digest,
}

impl ModelsGiven {
    fn of(models: &ModelAccess) -> Self {
        let mut provider_keys = Sha256Hasher::new();
        for (provider, key) in &models.provider_keys {
            // Of equal length each, so that no two lists read the same.
            provider_keys.update(Sha256Digest::hash_bytes(provider.as_str().as_bytes()).as_bytes());
            provider_keys.update(Sha256Digest::hash_bytes(key.expose_secret().as_bytes()).as_bytes());
        }
        let platform = models.platform.as_ref().map(|platform| {
            let credential = Sha256Digest::hash_bytes(platform.credential.expose_secret().as_bytes());
            (platform.base_url.clone(), credential)
        });
        Self { platform, provider_keys: provider_keys.finalize() }
    }
}

/// What an engine is started with, and what its host keeps to know it by.
struct Plan {
    spec: ManagedEngineSpec,
    given: ModelsGiven,
    /// `None` where this system has no fence.
    fence: Option<WriteFence>,
    pinned: PinnedFiles,
}

/// The models an engine is started with (`codepuppy-applied-catalog.json`). Of the direct providers it
/// takes those it was built with, as this document names none.
#[derive(Serialize)]
struct AppliedCatalog<P> {
    generation: u64,
    platform: Option<P>,
}

/// What the installed packages mean for an engine that starts now, read from the same snapshot the
/// extension goes by and as it reads it (`buildIndex` of `extension-runtime-snapshot-read.ts`): a broken
/// file means nothing at all, and a package it would not trust brings nothing here either.
#[derive(Debug, Default)]
struct LivePackages {
    /// The folder of every skill that is installed, switched on and not quarantined.
    skills: BTreeSet<String>,
    /// The computer-use package that comes with the application is enabled.
    computer_use: bool,
}

impl LivePackages {
    fn of(snapshot: &Value) -> Self {
        let list = |name: &str| snapshot.get(name).and_then(Value::as_array);
        let revision =
            snapshot.get("revision").and_then(Value::as_u64).filter(|revision| *revision <= MAX_SAFE_INTEGER);
        let (Some(1), Some(_), Some(packages), Some(_), Some(folders)) = (
            snapshot.get("v").and_then(Value::as_u64),
            revision,
            list("packages"),
            list("projectTrust"),
            list("enabledSkillDirs"),
        ) else {
            return Self::default();
        };
        let whole = packages.iter().filter(|package| is_whole(package));
        let whole: Vec<_> = whole.map(|package| (package_key(package), package)).collect();
        // Of several that claim to be the same package none is taken, nor one that names a skill file twice.
        let claims = |key: &str| whole.iter().filter(|(known, _)| known == key).count();
        let distinct = |package: &Value| {
            let mut files = BTreeSet::new();
            live_entries(package, "skill").all(|skill| files.insert(string_at(skill, "/sourcePath")))
        };
        let trusted: Vec<_> = whole.iter().filter(|(key, package)| claims(key) == 1 && distinct(package)).collect();
        let projected: BTreeSet<_> = trusted
            .iter()
            .flat_map(|(key, package)| {
                live_entries(package, "skill").map(move |skill| (key.as_str(), short_hash(string_at(skill, "/id"))))
            })
            .collect();
        let live = |folder: &&str| {
            let folder = Path::new(folder);
            let name = |path: &Path| path.file_name().and_then(|name| name.to_str()).map(str::to_owned);
            let package = folder.parent().and_then(name);
            package.zip(name(folder)).is_some_and(|(package, skill)| projected.contains(&(package.as_str(), skill)))
        };
        let scoped = |folder: &&Value| {
            folder
                .get("scope")
                .is_some_and(|scope| scope == "global" || scope.get("scopeKey").is_some_and(Value::is_string))
        };
        let folders = folders.iter().filter(scoped).filter_map(|folder| folder.get("dir")?.as_str());
        let computer_use = trusted.iter().any(|(_, package)| {
            string_at(package, "/packageId") == COMPUTER_USE_PACKAGE
                && string_at(package, "/provider") == "bundled"
                && live_entries(package, "mcp").any(|entry| string_at(entry, "/sourceName") == COMPUTER_USE_CONNECTOR)
        });
        Self { skills: folders.filter(live).map(str::to_owned).collect(), computer_use }
    }
}

/// `Number.MAX_SAFE_INTEGER`.
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// The text at `at`; nothing of a package that [`is_whole`] is read as empty when it is not.
fn string_at<'a>(of: &'a Value, at: &str) -> &'a str {
    of.pointer(at).and_then(Value::as_str).unwrap_or_default()
}

/// The entries of `package` of this kind that are switched on and not quarantined.
fn live_entries<'a>(package: &'a Value, kind: &'a str) -> impl Iterator<Item = &'a Value> {
    let is = |item: &Value, field: &str, expected: bool| item.get(field) == Some(&Value::Bool(expected));
    let entries = package.get("entries").and_then(Value::as_array).into_iter().flatten();
    let live = entries.filter(move |item| is(item, "enabled", true) && is(item, "tripped", false));
    live.filter_map(|item| item.get("entry")).filter(move |entry| string_at(entry, "/kind") == kind)
}

/// `sha256` hex of `text`, cut to what the layout names folders with (`packageKey`,
/// `skillProjectionLeaf`).
fn short_hash(text: &str) -> String {
    let mut hex = Sha256Digest::hash_bytes(text.as_bytes()).to_hex();
    hex.truncate(32);
    hex
}

fn package_key(package: &Value) -> String {
    let scope = package.pointer("/scope/scopeKey").map_or("global", |_| "project");
    short_hash(&format!("{scope}\n{}\n{}", string_at(package, "/scope/scopeKey"), string_at(package, "/packageId")))
}

/// Whether `package` is a whole record of an installed package (`validPackage` of the same reader).
fn is_whole(package: &Value) -> bool {
    let texts = |of: &Value, names: &[&str]| names.iter().all(|name| of.get(name).is_some_and(Value::is_string));
    let record = |name: &str| package.get(name).and_then(Value::as_object);
    let list = |name: &str| package.get(name).and_then(Value::as_array);
    // What may be absent; `null` is not.
    let maybe = |name: &str, valid: &dyn Fn(&Map<String, Value>) -> bool| match package.get(name) {
        None => true,
        Some(value) => value.as_object().is_some_and(valid),
    };
    let reference = |value: &Value| {
        let file = value.as_str().and_then(|value| value.strip_prefix("{file:")?.strip_suffix('}'));
        file.is_some_and(|file| !file.is_empty() && !file.contains('}'))
    };
    let (Some(entries), Some(grants), Some(host_code)) =
        (list("entries"), list("grants"), package.get("hostCode").and_then(Value::as_bool))
    else {
        return false;
    };
    let switches =
        |item: &Value| ["enabled", "tripped"].iter().all(|name| item.get(name).is_some_and(Value::is_boolean));
    let entry = |item: &Value| switches(item) && item.get("hostName").is_none_or(Value::is_string);
    let scope = package.get("scope");
    texts(package, &["packageId", "name", "provider", "packageRoot", "pluginData", "manifestDigest"])
        && scope.is_some_and(|scope| scope == "global" || texts(scope, &["scopeKey", "projectPath"]))
        && entries.iter().all(entry)
        && entries_have_a_known_shape(entries)
        && list("secrets").is_some()
        && record("options").is_some()
        && record("secretRefs").is_some_and(|references| references.values().all(reference))
        && grants.iter().all(Value::is_string)
        && (!host_code || grants.iter().any(|grant| grant == "host-code"))
        && maybe("mcpVersions", &|versions| versions.values().all(Value::is_string))
        && maybe("defaults", &|defaults| defaults.get("agent").is_none_or(Value::is_string))
        && maybe("executables", &|files| {
            files.iter().all(|(name, path)| is_executable_name(name) && path.as_str().is_some_and(is_below_a_package))
        })
}

/// Whether the package grammar knows the shape of every entry. What the grammar says of a whole
/// definition is not asked: the snapshot carries its entries only.
fn entries_have_a_known_shape(entries: &[Value]) -> bool {
    let definitions = entries.iter().map(|item| item.get("entry").cloned().unwrap_or_default());
    let of_an_entry = |error: &KernelError| {
        error.path.strip_prefix("/entries/").is_some_and(|place| match error.code {
            KernelErrorCode::UnknownField => true,
            KernelErrorCode::Schema => !place.contains('/'),
            _ => false,
        })
    };
    let judged = decode_package(&json!({ "entries": definitions.collect::<Vec<_>>() }));
    judged.err().is_none_or(|errors| !errors.iter().any(of_an_entry))
}

/// `pluginExecutableName` of the kernel.
fn is_executable_name(name: &str) -> bool {
    let plain = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';
    name.len() <= 63 && name.starts_with(|first: char| first.is_ascii_lowercase()) && name.bytes().all(plain)
}

/// `pluginRelativePath` of the kernel.
fn is_below_a_package(path: &str) -> bool {
    let drive = path.as_bytes().get(1) == Some(&b':') && path.starts_with(|first: char| first.is_ascii_alphabetic());
    !drive && !path.contains(['\0', '\\']) && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

/// The directories one engine works in, as they really are.
struct Prepared {
    home: PathBuf,
    data_root: CanonicalDirectory,
    /// Where the engine keeps its data, cache and state.
    storage: Vec<CanonicalDirectory>,
    /// The folder of its database, and of the tool policy it goes by.
    data: CanonicalDirectory,
    scratch: CanonicalDirectory,
    workspace: CanonicalDirectory,
}

fn text(path: &Path) -> Result<String, StartFailure> {
    path.to_str().map(str::to_owned).ok_or_else(|| StartFailure::clean("engine-path-not-unicode"))
}

/// What a start that failed is called in the diagnostics; the engine's own words stay out of them.
const fn failure_code(cause: &StartError) -> &'static str {
    match cause {
        StartError::Retired => "engine-start-superseded",
        StartError::Cancelled => "engine-start-cancelled",
        StartError::PredecessorRunning => "engine-predecessor-running",
        StartError::Command(_) => "engine-start-refused",
        StartError::Launch(_) => "engine-spawn-failed",
        StartError::Fatal(_) => "engine-startup-failed",
        StartError::Exited => "engine-exited",
        StartError::TimedOut => "engine-start-timed-out",
        StartError::OtherAddress => "engine-other-address",
        StartError::Connection(_) | StartError::Handshake(_) => "engine-connect-failed",
        StartError::NoEvents => "engine-no-events",
    }
}

/// How a start that broke counts against what the engine was loading; `None` for a start that did not
/// happen or that the engine gave up by itself, for a reason it names.
const fn broken_by(cause: &StartError) -> Option<TripReason> {
    match cause {
        StartError::Exited => Some(TripReason::SidecarUnexpectedExit),
        StartError::TimedOut => Some(TripReason::HandshakeTimeout),
        _ => None,
    }
}

impl ManagedEngineActivator {
    /// The activator of the installation the data root carries, or else of the one this application was
    /// packaged with. The switches of the operator come from `read_variable`.
    pub fn bundled(
        layout: &DataRootLayout,
        roots: &EngineStorageRoots,
        read_variable: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, CompositionError> {
        let config = ManagedEngineConfig::bundled(&resolve_data_layout(layout)?).switched_by(read_variable);
        let packaged = own_executable().and_then(|program| EngineInstall::packaged(&program));
        Ok(Self { packaged, ..Self::new(layout, roots, config)? })
    }

    /// The activator of an explicitly configured installation, and of no other.
    pub fn new(
        layout: &DataRootLayout,
        roots: &EngineStorageRoots,
        config: ManagedEngineConfig,
    ) -> Result<Self, CompositionError> {
        let layout = resolve_data_layout(layout)?;
        let desk =
            Arc::new(EngineDesk { watcher: Mutex::default(), answers: OnceLock::new(), engines: Mutex::default() });
        let clock: Arc<dyn ClockPort> = Arc::new(SystemClock::new());
        let supervisor = ManagedEngineSupervisor::new(
            Arc::new(EngineConnections::new()),
            Arc::clone(&desk) as Arc<dyn SidecarHost>,
            Arc::clone(&clock),
        );
        Ok(Self {
            supervisor,
            desk,
            storage: resolve_engine_storage(&layout, roots, None)?,
            policy: PolicyJsonStores::new(&layout, Arc::new(PlatformWriteHardening)),
            user_config: EngineConfigFiles::new(&layout, Arc::new(PlatformWriteHardening))?,
            instructions: PerceptionFiles::new(&layout, Arc::new(PlatformWriteHardening))?,
            layout,
            config,
            packaged: None,
            egress: OnceLock::new(),
            account: OnceLock::new(),
            clock,
            next: AtomicU64::new(0),
            running: Mutex::new(HashMap::new()),
        })
    }

    /// The process of the engine that serves `purpose`, while it is not confirmed gone.
    pub fn process(&self, purpose: EnginePurpose) -> Option<ManagedEngineProcess> {
        self.supervisor.process(purpose).filter(|process| process.state() != RuntimeState::Dormant)
    }

    /// The installation a start of now uses, or `None` when no engine is installed.
    pub fn installed(&self) -> Option<&EngineInstall> {
        [Some(&self.config.install), self.packaged.as_ref()]
            .into_iter()
            .flatten()
            .find(|install| install.is_materialized())
    }

    fn prepare(&self, purpose: EnginePurpose) -> Result<Prepared, StartFailure> {
        let home = match &self.config.home {
            Some(home) => home.clone(),
            None => xdg_environment().map_err(|_| StartFailure::clean("engine-home-unknown"))?.home,
        };
        prepare_channel_root(self.layout.layout()).map_err(|_| StartFailure::clean("engine-data-root-refused"))?;
        let directory = |path: &Path| {
            prepare_engine_directory(path).map_err(|_| StartFailure::clean("engine-directory-unavailable"))
        };
        let storage = self.storage.for_purpose(purpose);
        for own in [&storage.data, &storage.cache, &storage.state, &storage.config] {
            directory(own)?;
        }
        Ok(Prepared {
            data_root: directory(self.layout.root())?,
            data: directory(&storage.data)?,
            storage: [&storage.data_home, &storage.cache_home, &storage.state_home]
                .into_iter()
                .map(|home| directory(home))
                .collect::<Result<_, _>>()?,
            scratch: directory(self.layout.path(LayoutKey::EngineScratchCwd))?,
            workspace: directory(&home.join(USER_WORKSPACE))?,
            home,
        })
    }

    /// What the installed packages mean for an engine started now. Without a readable snapshot there are
    /// none, as for the extension.
    fn live_packages(&self) -> LivePackages {
        let Ok(RawReadOutcome::Bytes(bytes)) = read_raw(self.layout.path(LayoutKey::RuntimeSnapshot)) else {
            return LivePackages::default();
        };
        serde_json::from_slice(&bytes).map_or_else(|_| LivePackages::default(), |snapshot| LivePackages::of(&snapshot))
    }

    /// Writes the instruction files an engine reads first. It cannot write them itself, so one without
    /// them would not know what it runs in.
    fn write_instructions(&self, capabilities: SessionCapabilities) -> Result<(), StartFailure> {
        let unwritten = || StartFailure::clean("engine-instructions-unwritable");
        let plan = plan_instructions(capabilities).map_err(|_| unwritten())?;
        self.instructions.materialize(&plan, None).map(drop).map_err(|_| unwritten())
    }

    /// Hands the user's own configuration to the engine of `purpose`, which reads a copy of it that names
    /// `skills` too. Without one the copy names nothing else; one that is broken leaves the copy of the
    /// last one that was not.
    fn hand_over_user_config(&self, purpose: EnginePurpose, skills: Vec<String>) -> Result<(), StartFailure> {
        let overlay = Map::from_iter([(String::from("skills"), Value::from(skills))]);
        match project_user_engine_config(&self.user_config, purpose, Some(&overlay)).outcome {
            ProjectionOutcome::WriteFailed(_) => Err(StartFailure::clean("engine-config-unwritable")),
            ProjectionOutcome::Written | ProjectionOutcome::Unchanged | ProjectionOutcome::KeptLastGood { .. } => {
                Ok(())
            }
        }
    }

    /// Writes the platform's models as the engine of `generation` gets to know them. An engine reads them
    /// as it starts, from a copy of its own: the kept catalog may be replaced by a fetch meanwhile
    /// (`pinAppliedCatalog` of `codepuppy-live-allowlist.ts`). Without a catalog it knows none of them; the
    /// providers it comes with are its own.
    fn pin_catalog(&self, generation: EngineGeneration) -> Result<(), StartFailure> {
        let kept = self.layout.path(LayoutKey::LiveModels);
        let catalog = match read_raw(kept) {
            Ok(RawReadOutcome::Bytes(bytes)) => {
                std::str::from_utf8(&bytes).ok().and_then(|text| decode_model_catalog_v4(text).ok())
            }
            Ok(RawReadOutcome::Missing) | Err(_) => None,
        };
        // It is written once, when it was fetched.
        let written = kept.metadata().and_then(|file| file.modified()).ok();
        let fetched = written.and_then(|at| i64::try_from(at.duration_since(UNIX_EPOCH).ok()?.as_millis()).ok());
        let fetched = format_iso_utc(UtcTimestamp::from_epoch_millis(fetched.unwrap_or_default()));
        let platform = catalog.as_ref().map(|catalog| applied_platform_catalog(catalog, &fetched));
        let unwritten = || StartFailure::clean("engine-catalog-unwritable");
        let applied = serde_json::to_vec(&AppliedCatalog { generation: generation.get(), platform });
        let (path, hardening) = (self.layout.path(LayoutKey::AppliedCatalog), &PlatformWriteHardening);
        write_durable(path, &applied.map_err(|_| unwritten())?, Confidentiality::Ordinary, hardening)
            .map_err(|_| unwritten())
    }

    /// The Seatbelt profile of an engine: it writes its own storage, its scratch folder, the user's
    /// working folder and the folders the user granted. The rest of the data root stays read-only
    /// and the credential files are out of reach (ADR-051#sandbox). `proxy_port` is the one way to
    /// the network. With it comes what the engine is told of where it may write.
    fn fence_profile(
        &self,
        prepared: &Prepared,
        proxy_port: Option<u16>,
    ) -> Result<(String, WriteFence), StartFailure> {
        let refused = || StartFailure::clean("engine-fence-refused");
        let (data_root, scratch) = (prepared.data_root.clone(), prepared.scratch.clone());
        let (home, data) = (Some(prepared.home.as_path()), Some(&prepared.data));
        let mut spec =
            data_root_fence_of(&self.layout, &self.policy, data_root, scratch, home, data).ok_or_else(refused)?;
        spec.writable_roots.push(prepared.workspace.clone());
        spec.engine_storage.clone_from(&prepared.storage);
        spec.loopback_egress_proxy_port = proxy_port;
        let profile = compile_seatbelt_profile(&spec).map_err(|_| refused())?;
        let own = spec.engine_storage.into_iter().chain([spec.scratch]);
        // The fence of a running engine never changes.
        let fence = WriteFence { revision: 0, writable: spec.writable_roots.into_iter().chain(own).collect() };
        Ok((profile.text, fence))
    }

    /// Where the engine names the credential `name`. Nothing is stored there: the values travel in
    /// the start message only.
    fn credential_path(&self, name: &str) -> Result<String, StartFailure> {
        text(&self.layout.path(LayoutKey::Secrets).join(name))
    }

    /// The credentials of `models` under the names the engine looks them up by.
    fn credentials(&self, models: ModelAccess) -> Result<CredentialsTable, StartFailure> {
        let refused = |_| StartFailure::clean("engine-credentials-refused");
        let own = models.provider_keys.into_iter().map(|(provider, key)| {
            let id = provider.as_str();
            let built_in = byok_adapter(id).map(|adapter| adapter.key_env.to_owned());
            (built_in.unwrap_or_else(|| format!("{CUSTOM_PROVIDER_CREDENTIAL}{id}")), key)
        });
        let platform = models.platform.map(|platform| (PLATFORM_CREDENTIAL.to_owned(), platform.credential));
        let entries = platform.into_iter().chain(own).map(|(name, value)| {
            CredentialRefEntry::new(self.credential_path(&name)?, value, CredentialUse::Inline).map_err(refused)
        });
        CredentialsTable::new(entries.collect::<Result<_, _>>()?).map_err(refused)
    }

    /// Whose rules an engine of `epoch` goes by; `None` when nobody is signed in.
    fn policy_account(&self, epoch: AccountEpoch) -> Option<String> {
        let account = self.account.get()?.account_id(epoch)?;
        Some(policy_account(&account)?.key().to_owned())
    }

    fn bootstrap(
        &self,
        start: &EngineStart,
        install: &EngineInstall,
        prepared: &Prepared,
        proxy_port: Option<u16>,
        models: &ModelAccess,
    ) -> Result<BootstrapInput, StartFailure> {
        let purpose = start.purpose;
        let at = |key| text(self.layout.path(key));
        let ext = install.ext_plugin.as_ref().map(|ext| -> Result<ExtPluginPaths, StartFailure> {
            Ok(ExtPluginPaths { plugin: text(ext)?, bundled_manifest: text(&ext.join("bundled-tools.json"))? })
        });
        Ok(BootstrapInput {
            purpose,
            paths: BootstrapPaths {
                user_data: text(self.layout.root())?,
                // The extension takes a data root only under the name it really has.
                global_root: prepared.data_root.as_str().to_owned(),
                runtime_snapshot: Some(at(LayoutKey::RuntimeSnapshot)?),
                user_config: Some(at(LayoutKey::Config)?),
                initial_directory: prepared.workspace.as_str().to_owned(),
                engine_storage: self.storage.for_purpose(purpose).clone(),
                standalone_config_directory: text(&prepared.home.join(STANDALONE_CONFIG))?,
                ext: ext.transpose()?,
                office_mcp_manifest: text(&install.office_manifest)?,
            },
            registry_channel: None,
            filewatcher: true,
            platform: PlatformBootstrap {
                credential_file: self.credential_path(PLATFORM_CREDENTIAL)?,
                model_proxy_base_url: models.platform.as_ref().map(|platform| platform.base_url.to_string()),
                direct_model_proxy_base_url: None,
                route_file: None,
                default_model_override: None,
            },
            web_search_kill_switch: false,
            factory_skill_dirs: install.factory_skills().iter().map(|skills| text(skills)).collect::<Result<_, _>>()?,
            policy_account: self.policy_account(start.account_epoch),
            permission_ask_timeout_ms: None,
            egress_proxy_port: proxy_port,
            switches: BootstrapSwitches::default(),
            // The supervisor's own to fill in.
            sidecar_generation: None,
            model_timeouts: None,
            memory_inject_disabled: self.config.memory_inject_disabled,
        })
    }

    /// Everything the engine for `start` is started with. The engine never runs without its fence
    /// where there is one, and is told of the same proxy port that fence lets it reach.
    pub fn spec(&self, start: &EngineStart) -> Result<ManagedEngineSpec, StartFailure> {
        self.plan(start).map(|plan| plan.spec)
    }

    /// What the engine of `epoch` calls models with. An engine is never started for an account that
    /// is no longer the current one.
    fn models_of(&self, epoch: AccountEpoch) -> Result<ModelAccess, StartFailure> {
        let Some(account) = self.account.get() else { return Ok(ModelAccess::default()) };
        account.model_access(epoch).ok_or_else(|| StartFailure::clean("engine-account-changed"))
    }

    fn plan(&self, start: &EngineStart) -> Result<Plan, StartFailure> {
        let install = self.installed().ok_or_else(|| StartFailure::clean("engine-not-installed"))?;
        let prepared = self.prepare(start.purpose)?;
        let way_out = match self.egress.get() {
            Some(egress) => egress.way_out(start)?,
            None => None,
        };
        let proxy_port = way_out.as_ref().map(|way_out| way_out.port);
        let (fenced, fence_runtime) = if host_target() == HostTarget::MacOs {
            let runtime = FenceRuntime::new(&text(&install.fence_addon)?, BTreeMap::new())
                .map_err(|_| StartFailure::clean("engine-fence-refused"))?;
            (Some(self.fence_profile(&prepared, proxy_port)?), Some(runtime))
        } else {
            (None, None)
        };
        let (seatbelt_profile, fence) = fenced.unzip();
        let models = self.models_of(start.account_epoch)?;
        let given = ModelsGiven::of(&models);
        let spec = ManagedEngineSpec {
            runtime: install.runtime.clone(),
            entry: install.entry.clone(),
            working_directory: prepared.scratch.as_str().into(),
            generation: start.generation,
            account_epoch: start.account_epoch,
            bootstrap: self.bootstrap(start, install, &prepared, proxy_port, &models)?,
            egress_credential: way_out.map(|way_out| way_out.credential),
            package_manager_environment: PackageManagerEnvironment::default(),
            credentials: self.credentials(models)?,
            fence_required: true,
            seatbelt_profile,
            fence_runtime,
            default_directory: Some(prepared.workspace),
            timeouts: ClientTimeouts::DEFAULT,
            limits: self.config.limits,
            home: prepared.home,
        };
        Ok(Plan { spec, given, fence, pinned: install.pinned_files(&self.layout) })
    }

    /// Hands `models` to the running `engine`, which takes them for its next call.
    fn hand_over(&self, engine: &mut Running, models: ModelAccess) -> bool {
        let process = self.process(engine.purpose).filter(|process| process.generation() == engine.generation);
        let (Some(process), Ok(credentials)) = (process, self.credentials(models)) else { return false };
        engine.revision = engine.revision.saturating_add(1);
        let snapshot = CredentialsSnapshot { revision: engine.revision, credentials };
        process.notify(&HostNotice::Credentials(snapshot)).is_ok()
    }

    /// Starts `spec` and ends the start as soon as nobody waits for it any more.
    fn start_unless_cancelled(
        &self,
        spec: &ManagedEngineSpec,
        start: &EngineStart,
    ) -> Result<StartedEngine, StartFailure> {
        let ended = thread::scope(|scope| {
            let starting = scope.spawn(|| self.supervisor.start(spec));
            while !starting.is_finished() {
                if start.cancel.is_cancelled() {
                    self.supervisor.stop_generation(start.purpose, start.generation, self.config.limits.drain);
                }
                thread::sleep(CANCEL_POLL);
            }
            starting.join()
        });
        let code = match ended {
            Ok(Ok(started)) => return Ok(started),
            Ok(Err(failure)) => {
                if let Some(reason) = broken_by(&failure.cause) {
                    self.desk.broke(start.generation, reason);
                }
                failure_code(&failure.cause)
            }
            Err(_) => "engine-start-broke",
        };
        // The supervisor ended the process; one it could not confirm gone is said to be left.
        let left = self.process(start.purpose).is_some_and(|process| process.generation() == start.generation);
        Err(if left { StartFailure::with_leftovers(code) } else { StartFailure::clean(code) })
    }
}

/// The one event stream of a connection and the reads beside it. Ending the connection, which every
/// stop does, ends the thread that reads the stream.
struct LiveConnection {
    process: ManagedEngineProcess,
    connection: EngineConnectionHandle,
    events: Option<EngineEventStream>,
    /// On `clock`, the supervisor's own.
    http_ready_at: MonotonicInstant,
    /// `None` when it was not given the extension, without which its sidecar does not report ready.
    extension_ready_at: Option<MonotonicInstant>,
    clock: Arc<dyn ClockPort>,
}

impl EngineLivePort for LiveConnection {
    fn next_notification(&self) -> Option<EngineLiveNotification> {
        self.events.as_ref()?.recv_timeout(Duration::ZERO)
    }

    fn history(&self, session: &SessionId) -> Result<HistorySnapshot, EngineReadError> {
        self.connection.fetch_history_snapshot(session)
    }

    fn pending_approvals(&self, session: &SessionId) -> Result<Vec<EngineApproval>, EngineReadError> {
        self.connection.fetch_pending_approvals(session)
    }

    fn connection(&self) -> Option<&EngineConnectionHandle> {
        Some(&self.connection)
    }

    fn extension_active(&self) -> bool {
        self.extension_ready_at.is_some()
    }

    fn readiness(&self) -> Option<EngineReadiness> {
        let now = self.clock.monotonic();
        let since = |at: MonotonicInstant| Duration::from_nanos(now.saturating_elapsed_since(at));
        let (http_ready, extension_ready) = (since(self.http_ready_at), self.extension_ready_at.map(since));
        Some(EngineReadiness { http_ready, extension_ready })
    }

    fn publish_unattended(&self, sessions: Vec<UnattendedSession>, limit: Duration) -> UnattendedDelivery {
        let published = self.process.publish_unattended(sessions);
        published.map_or(UnattendedDelivery::NotDelivered, |published| published.wait(limit))
    }
}

impl EngineActivatorPort for ManagedEngineActivator {
    fn engine_owner(&self) -> ServerOwner {
        ServerOwner::Managed
    }

    fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
        let Plan { spec, given, fence, pinned } = self.plan(start)?;
        let engine = AskingEngine { generation: start.generation, account_epoch: start.account_epoch, fence };
        let LivePackages { skills, computer_use } = self.live_packages();
        let factory = spec.bootstrap.factory_skill_dirs.iter().cloned();
        let skills = factory.chain(skills).chain([PROJECT_SKILLS.to_owned()]).collect();
        self.hand_over_user_config(start.purpose, skills)?;
        self.write_instructions(SessionCapabilities {
            web_search_killed: spec.bootstrap.web_search_kill_switch,
            cloud_ready: self.desk.cloud_ready(&engine),
            computer_use,
        })?;
        self.pin_catalog(start.generation)?;
        // Preparing it took a while.
        self.models_of(start.account_epoch)?;
        // It asks its host while it starts already.
        lock(&self.desk.engines).insert(start.generation, (engine, pinned));
        let started = self.start_unless_cancelled(&spec, start);
        let StartedEngine { process, connection, events, http_ready_at, extension_ready_at, .. } = started
            .inspect_err(|_| {
                lock(&self.desk.engines).remove(&start.generation);
            })?;
        // Automation runs are looked up, never followed: a queue nobody reads would only fill up.
        let events = (start.purpose == EnginePurpose::Interactive).then_some(events);
        let clock = Arc::clone(&self.clock);
        let live = LiveConnection {
            process,
            connection: connection.clone(),
            events,
            http_ready_at,
            extension_ready_at,
            clock,
        };
        let connection = Arc::new(connection);
        let registration =
            LiveEngineRegistrationSource::new(connection.as_ref().clone(), spec.default_directory.clone())
                .with_models_file(&self.layout);
        let instance = EngineInstanceId(self.next.fetch_add(1, Ordering::SeqCst).saturating_add(1));
        let EngineStart { purpose, generation, account_epoch, .. } = *start;
        let (started_with, policy_account) = (given.clone(), spec.bootstrap.policy_account);
        let running = Running { purpose, generation, account_epoch, policy_account, started_with, given, revision: 0 };
        lock(&self.running).insert(instance, running);
        Ok(EngineRuntimePorts {
            instance,
            generation: start.generation,
            prompts: connection.clone(),
            control: connection.clone(),
            approvals: connection.clone(),
            registration: Arc::new(registration),
            automation: connection,
            live: Arc::new(live),
        })
    }

    fn deactivate_engine(&self, instance: EngineInstanceId, within_ms: u32) -> StopReport {
        let known = lock(&self.running).get(&instance).map(|engine| (engine.purpose, engine.generation));
        let Some((purpose, generation)) = known else { return StopReport::Released };
        let within = Duration::from_millis(u64::from(within_ms));
        // An engine that is not the supervisor's any more was replaced, and stopped for that.
        let stopped = self.supervisor.stop_generation(purpose, generation, within);
        if stopped.is_none_or(|report| report.is_released()) {
            lock(&self.running).remove(&instance);
            lock(&self.desk.engines).remove(&generation);
            StopReport::Released
        } else {
            StopReport::Unconfirmed
        }
    }

    /// Never asked of a managed engine; there is no connection to someone else's here.
    fn disconnect_engine(&self, instance: EngineInstanceId) {
        lock(&self.running).remove(&instance);
    }

    fn watch_losses(&self, watcher: Arc<dyn EngineLossWatcher>) {
        *lock(&self.desk.watcher) = Some(watcher);
    }

    fn answer_with(&self, answers: SidecarAnswers) {
        self.desk.answers.set(answers).ok();
    }

    fn leave_through(&self, egress: Arc<EngineEgress>) {
        // The composition hands them over once.
        self.egress.set(egress).ok();
    }

    fn call_models_as(&self, account: Arc<AccountLink>) {
        self.account.set(account).ok();
    }

    /// The engine reads the platform's credential for every call. The keys of the providers it reads
    /// as it loads the configuration of a folder, and keeps them with it: those it is handed later
    /// reach the folders it opens from then on, and the others only in an engine started anew. Its
    /// endpoint it reads as it starts, and whom it works for: a sign-in restored under the epoch the
    /// engine was started in makes it another's.
    fn refresh_models(&self, instance: EngineInstanceId) -> bool {
        let mut running = lock(&self.running);
        let Some(engine) = running.get_mut(&instance) else { return true };
        let Ok(models) = self.models_of(engine.account_epoch) else { return false };
        if self.policy_account(engine.account_epoch) != engine.policy_account {
            return false;
        }
        let now = ModelsGiven::of(&models);
        let same_keys = now.provider_keys == engine.started_with.provider_keys;
        match (&engine.given.platform, &now.platform) {
            // An expired credential is replaced once it was renewed; the turn that runs keeps it.
            (Some(_), None) => return same_keys,
            (Some((given, _)), Some((now, _))) if given == now => {}
            (None, None) => {}
            // What goes with one endpoint is never handed to an engine that calls another.
            _ => return false,
        }
        if now != engine.given {
            if !self.hand_over(engine, models) {
                return false;
            }
            engine.given = now;
        }
        same_keys
    }
}
