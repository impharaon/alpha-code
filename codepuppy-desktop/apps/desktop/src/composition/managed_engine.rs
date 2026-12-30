//! The engine Production starts: the sidecar that hosts it, run and stopped by the engine adapter's
//! own supervisor (ADR-059#runtime, ADR-061#rust, design §4.9 RT-04, RT-07..RT-11).
//!
//! Building the activator looks at nothing and writes nothing. A start looks for the installed
//! files each time, so an installation that arrives later is found by the next request. An application runs
//! what it was packaged with and nothing else, whatever lies in its data root: only what is in the
//! package was checked and signed. The data root carries the engine of a program that is part of no
//! application, as in development. A start then
//! prepares the engine's own directories, compiles the fence of this data root and hands both to
//! [`ManagedEngineSupervisor`], with the model route and the credentials of the account the engine is
//! started for. What the engine only reads (its instructions, its configuration, the models of the
//! platform) is written before the process exists. The connection that comes back is every engine port
//! at once.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::ffi::OsStr;
use std::iter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use codepuppy_account::{EndpointUrl, ModelAccess, ServiceAt};
use codepuppy_cloud::{CallUnderWay, RunReturn};
use codepuppy_contracts::entities::{
    AccountEpoch, CanonicalDirectory, EngineGeneration, EnginePurpose, InboxItemId, MessageId, ServerOwner, SessionId,
};
use codepuppy_contracts::layout::{
    DataRootLayout, EngineStoragePaths, EngineStorageRoots, LayoutKey, ResolvedDataLayout,
};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::{ClockPort, MonotonicInstant};
use codepuppy_contracts::primitives::{Redacted, Sha256Digest, Sha256Hasher, UtcTimestamp};
use codepuppy_contracts::runtime::RuntimeState;
use codepuppy_contracts::session::{PromptAdmission, PromptSubmissionSnapshot, SendFailure};
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome};
use codepuppy_engine::configuration::HandOver;
use codepuppy_engine::jsonc::parse_jsonc;
use codepuppy_engine::managed::{OutsideVariables, PushedRevision, RevisionDelivery, outside_variables};
use codepuppy_engine::sidecar_wire::{
    BootstrapInput, BootstrapPaths, BootstrapSwitches, CloudAccessReply, CloudAccessState, CloudCallReply,
    CloudFailureNext, CloudRunReady, CloudToolFailure, ConnectorLaunchReply, ConnectorLaunchRequest, ConnectorWays,
    CredentialRefEntry, CredentialUse, CredentialsReply, CredentialsSnapshot, CredentialsTable, DocumentAnswer,
    DocumentRequest, EgressProxyEnv, EngineHeartbeat, EngineReload, ExtPluginPaths, FenceRevision, FenceRuntime,
    HostCodeBeginReply, HostCodeError, HostCodeSettleReply, HostNotice, HubDiagnosticsReply, HubInstallRefusal,
    HubInstallReply, HubInstallSubjectReply, HubRequestReply, HubStatusReply, HubViewReply, InstallSubjectFailure,
    NativeFileSyncFailure, NativeFileSyncReply, NetworkActivityReply, NetworkActivityReport, PackageAuthorizationReply,
    PackageLanguageOpen, PackageManagerControl, PackageManagerEnvironment, PackageManagerReply, PermissionStep,
    PinnedFileDelivery, PlatformBootstrap, ReloadOutcome, SkillConsentFailure, SkillConsentReply, SourcesSearchReply,
    ToolPolicyWriteReply, UnattendedSession, UnfenceReply, UnfenceRequest, UnmaskedSecret, UserFilesQuestion,
    VideoUnderstandReply, WorkspaceWriteProbe, WorkspaceWriteProbeReply, WriteProbeOutcome, WriteScopeReply,
    WriteScopeResult, WriteScopeUnavailable,
};
use codepuppy_engine::{
    ClientTimeouts, ConfigLayers, EngineApproval, EngineConfigFiles, EngineConnectionHandle, EngineConnections,
    EngineElicitation, EngineEventStream, EngineLiveNotification, EngineLost, EngineReadError, HostReply,
    LiveEngineRegistrationSource, ManagedEngineProcess, ManagedEngineSpec, ManagedEngineSupervisor, ManagedLimits,
    ManagedNodeRuntime, PerceptionFiles, ProjectionOutcome, SessionCapabilities, SessionLine, SidecarCall, SidecarHost,
    SidecarInbound, SidecarReply, StartError, StartedEngine, UnattendedDelivery, factory_commands, plan_instructions,
    prepare_engine_directory, project_user_engine_config, resolve_engine_storage,
};
use codepuppy_extensions::encoding::format_iso_utc;
use codepuppy_extensions::host_code::CodeTools;
use codepuppy_extensions::language_service::LanguageReport;
use codepuppy_extensions::local_app::{AppState, NeededApp};
use codepuppy_extensions::process::AppPlaces;
use codepuppy_extensions::published::PublishedList;
use codepuppy_extensions::start::Starts;
use codepuppy_extensions::supervisor::TripReason;
use codepuppy_models::{
    KeptOffer, applied_platform_catalog, byok_adapter, decode_byok_catalog_v2, packaged_byok_catalog,
};
use codepuppy_permissions::directory_fence::{
    CloseFencePlan, FenceRevisionOutcome, OpenFencePlan, OpenedDirectories, directory_covers,
};
use codepuppy_permissions::egress_notice::EgressNotice;
use codepuppy_permissions::free_writes::OpenPlace;
use codepuppy_permissions::network_activity::{EngineWork, RunningWork, WorkReport};
use codepuppy_permissions::partitions::account_partition;
use codepuppy_permissions::protected::{ProtectedRoots, TOOL_POLICY_FOLDER};
use codepuppy_permissions::rules::AccountPartition;
use codepuppy_permissions::unfence::{EngineSessions, UnfenceRefusal, WorkOrigin};
use codepuppy_platform::package_managers::{Destination, Variables, helper_beside};
use codepuppy_platform::plugin_code::SystemCodeTools;
use codepuppy_platform::process::LetGo;
use codepuppy_platform::proxy::ProxyFence;
use codepuppy_platform::system::log_files::rotate_engine_log;
use codepuppy_platform::{
    CurlFileFetcher, EndState, FenceTarget, FileFetchPort, HomebrewInstallation, HostTarget, LoginShell,
    PackageManagerSetup, RootOwnership, SystemClock, compile_seatbelt_profile, host_target, make_directory,
    own_executable, own_folder, packaged_resources, prepare_channel_root, user_home, user_proxy,
};
use codepuppy_preview::PagePort;
use codepuppy_session::timeline::{HistoryExecution, HistorySnapshot, TimelineEvent};
use codepuppy_session::{
    CallKind, CallsUnread, ChatListing, ControlFailure, ElicitationReply, EngineControl, EngineControlPort, InboxEvent,
    PromptReconcilePort, PromptTransportPort, ReconcileOutcome, SendNow, SentCommand, SlashCall, WaitsThere,
};
use codepuppy_settings::runtimes::RuntimesPort;
use codepuppy_settings::{WrittenAddress, connector_addresses};
use codepuppy_storage::chats::{ChatsDatabase, EngineMigrations};
use codepuppy_storage::runtime_snapshot::read_what_counts;
use codepuppy_storage::{
    ExtensionRuntimeSnapshotStore, FileMark, PolicyJsonStores, ProjectsFileStore, read_raw, relative_path,
    resolve_data_layout, write_durable,
};
use codepuppy_ui::system::show_screen_access;
use codepuppy_workspace::{ChatWrites, TurnPatches};
use serde::Serialize;
use serde_json::{Map, Value};

use super::account_link::AccountLink;
use super::chats::database_of;
use super::computer::{ComputerDriver, DriverPlan, ShowsAccess};
use super::connectors::{PackagedCredentials, programs_of};
use super::containers::{DockerPlan, LinePipe};
use super::documents::{Asking, DocumentKit, Documents, InUse, PageDrawer, SlideKit};
use super::egress::EngineEgress;
use super::engine::{
    AllowedInstallGrant, Aspect, ConnectorCredentials, ConnectorCredentialsUnavailable, DirectoryOpened,
    EngineActivatorPort, EngineInstanceId, EngineLivePort, EngineLossWatcher, EngineReadiness, EngineRuntimePorts,
    EngineStart,
};
use super::free_places::{self, HOMEBREW, places_for, program_folders, tool_variables};
use super::launches::{AskingLaunch, Launches, Proxied};
use super::local::{data_root_fence_of, protected_in};
use super::local_reach::LocalReach;
use super::login_shell;
use super::package_commands::PackageCommands;
use super::pinned_files::{NotThere, PINNED_FILES_MANIFEST, PinnedFiles};
use super::runtimes::PinnedRuntimes;
use super::services::{Installed, Services};
use super::system::engine_logs;
use super::{CompositionError, PlatformWriteHardening, host_crew, owned};
use crate::application::approval_desk::{EgressDesk, WriteFence};
use crate::application::{AdmittedAnswer, AskingEngine, SidecarAnswers};
use crate::runtime::{AcquireError, Crew, RuntimeDiagnostics, StartFailure, StopReport};

/// How often a start under way looks whether anybody still waits for it.
const CANCEL_POLL: Duration = Duration::from_millis(10);

/// The user's own working folder in their home, where work without a project runs
/// (ADR-025#workspace).
const USER_WORKSPACE: &str = "code-puppy";

/// The configuration of an engine the user installed themselves, in their home. Named so the engine
/// tells it from its own.
const STANDALONE_CONFIG: &str = ".config/opencode";

/// The credential file names the engine asks for (`codepuppy-secret-files.ts`): the platform's, and
/// what stands before the id and the address of a custom endpoint. A built-in provider has its own name.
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
    /// `None` for a program that is part of no application.
    pub fn packaged(executable: &Path) -> Option<Self> {
        packaged_resources(executable).map(|own| Self::in_runtimes(&own.join(relative_path(LayoutKey::Runtimes))))
    }

    /// The one a start of this application uses: its own, or that of the data root for a program that is part
    /// of no application.
    pub fn of_this_application(layout: &ResolvedDataLayout) -> Self {
        let own = own_executable().and_then(|program| Self::packaged(&program));
        own.unwrap_or_else(|| Self::bundled(layout))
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

    /// What a start needs and does not find now.
    pub fn missing(&self) -> Option<MissingEngine> {
        let (ManagedNodeRuntime::Node(program) | ManagedNodeRuntime::ElectronAsNode(program)) = &self.runtime;
        let fence = (host_target() == HostTarget::MacOs).then_some(&self.fence_addon);
        let ext = self.ext_plugin.as_ref().map(|ext| ext.join("server.js"));
        let mut files = [Some(&self.entry), fence, ext.as_ref()].into_iter().flatten();
        match (program.is_file(), files.clone().all(|file| file.is_file())) {
            (true, true) => None,
            (true, false) => Some(MissingEngine::Files),
            (false, _) if files.any(|file| file.is_file()) => Some(MissingEngine::Node),
            (false, _) => Some(MissingEngine::Whole),
        }
    }

    /// Whether everything a start needs is there now.
    pub fn is_materialized(&self) -> bool {
        self.missing().is_none()
    }

    /// The migrations its engine runs on the database of the chats, from the list beside its entry.
    pub fn migrations(&self) -> EngineMigrations {
        EngineMigrations::read(&self.entry.with_file_name(MIGRATIONS))
    }

    /// The skills that come with this installation, beside its entry; `None` for one without any.
    fn factory_skills(&self) -> Option<PathBuf> {
        Some(self.entry.with_file_name("skills")).filter(|skills| skills.is_dir())
    }

    /// The Node that runs the engine and every connector that needs one, and what the installation has for them.
    fn services(&self) -> Option<Installed<'_>> {
        let (ManagedNodeRuntime::Node(node) | ManagedNodeRuntime::ElectronAsNode(node)) = &self.runtime;
        // The engine finds its connectors from there too.
        Some(Installed { node, resources: self.office_manifest.parent()?.parent()? })
    }
}

/// What of an installation is not there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MissingEngine {
    /// All of it.
    Whole,
    /// The Node that runs the engine.
    Node,
    /// A file of the engine itself, of its fence or of its extension.
    Files,
}

impl MissingEngine {
    const ALL: [Self; 3] = [Self::Whole, Self::Node, Self::Files];

    /// What a start that failed for it says.
    const fn code(self) -> &'static str {
        match self {
            Self::Whole => "engine-not-installed",
            Self::Node => "engine-node-missing",
            Self::Files => "engine-files-missing",
        }
    }

    /// What was missing for the start that ended with `error`, if that was the reason.
    pub fn of(error: &AcquireError) -> Option<Self> {
        let AcquireError::StartFailed(failure) = error else { return None };
        Self::ALL.into_iter().find(|missing| missing.code() == failure.code.as_str())
    }
}

/// The list of the migrations an engine runs, beside its entry (`scripts/native-package/engine-runtime.ts`).
const MIGRATIONS: &str = "migrations.json";

/// What a start says that was not begun because the chats could not be copied before an engine changes them.
const CHATS_NOT_COPIED: &str = "engine-chats-not-copied";

/// Whether the start that ended with `error` was not begun for want of a copy of the chats. The next one tries
/// again.
pub fn chats_were_not_copied(error: &AcquireError) -> bool {
    matches!(error, AcquireError::StartFailed(failure) if failure.code.as_str() == CHATS_NOT_COPIED)
}

/// What a start says that was not begun because an engine that ran before may still run.
const PREDECESSOR_RUNNING: &str = "engine-predecessor-running";

/// Whether the start that ended with `error` was not begun because nobody could confirm that the engine before
/// it has gone: the system did not say so, or its stop failed or is overdue. The next start looks for that anew, so
/// asking again helps.
pub fn predecessor_may_run(error: &AcquireError) -> bool {
    match error {
        AcquireError::Quarantined | AcquireError::StopTimedOut => true,
        AcquireError::StartFailed(failure) => failure.cleaned_up && failure.code.as_str() == PREDECESSOR_RUNNING,
        _ => false,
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

/// The credentials an engine was given, told apart without keeping one.
#[derive(Clone, PartialEq, Eq)]
struct Given {
    /// The platform's endpoint, while there is a credential that goes with it.
    platform: Option<EndpointUrl>,
    /// Of the entries of the connectors; `None` where they could not be told.
    connectors: Option<Sha256Digest>,
    /// Of the whole table; `None` for one without the entries of the connectors.
    table: Option<Sha256Digest>,
}

/// Where `models` calls the platform, while it has a credential for it.
fn usable_endpoint(models: &ModelAccess) -> Option<&EndpointUrl> {
    models.platform.as_ref().filter(|platform| platform.credential.is_some()).map(|platform| &platform.base_url)
}

/// Tells the keys the user has for providers of their own from any others.
fn told_apart(models: &ModelAccess) -> Sha256Digest {
    let mut keys = Sha256Hasher::new();
    let known = models.provider_keys.iter().map(|(provider, key)| [provider.as_str(), "", key.expose_secret()]);
    let services = models.service_keys.iter();
    let services = services.map(|(at, key)| [at.provider.as_str(), at.address.as_str(), key.expose_secret()]);
    for part in known.chain(services).flatten() {
        // Of equal length each, so that no two lists read the same.
        keys.update(Sha256Digest::hash_bytes(part.as_bytes()).as_bytes());
    }
    keys.finalize()
}

/// The name the engine looks up the key of a service the user added by: of the service and the address the key was
/// given for (`customProviderSecretName`). An engine that has read another address finds none.
fn service_credential(service: &ServiceAt) -> String {
    let address = Sha256Digest::hash_bytes(service.address.as_bytes());
    format!("{CUSTOM_PROVIDER_CREDENTIAL}{}@{address}", service.provider.as_str())
}

/// Where the one table of credentials an engine gets comes from. Neither owner of a part of it knows of
/// the other.
struct CredentialSources {
    /// The folder the engine names its credentials in. Nothing is stored there for it: the values travel
    /// over its pipe only.
    secrets: PathBuf,
    /// The account its engines call models as, once the composition handed it over.
    account: OnceLock<Arc<AccountLink>>,
    /// The connectors its engines run, once the composition handed them over.
    connectors: OnceLock<Arc<dyn ConnectorCredentials>>,
}

/// There is no table for an engine now: one of the owners cannot tell its part, or the engine does not run yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NoTable;

impl CredentialSources {
    /// What the engine of `epoch` calls models with; `Err` when no account port was wired, and
    /// `Ok(None)` once another account is the current one.
    fn models(&self, epoch: AccountEpoch) -> Result<Option<ModelAccess>, StartFailure> {
        let account = self.account.get().ok_or_else(|| StartFailure::clean("engine-not-wired"))?;
        Ok(account.model_access(epoch))
    }

    fn connectors(&self, epoch: AccountEpoch) -> Result<Vec<CredentialRefEntry>, ConnectorCredentialsUnavailable> {
        self.connectors.get().ok_or(ConnectorCredentialsUnavailable)?.entries(epoch)
    }

    /// Whose rules an engine of `epoch` goes by.
    fn policy_account(&self, epoch: AccountEpoch) -> Result<AccountPartition, StartFailure> {
        let account = self.account.get().ok_or_else(|| StartFailure::clean("engine-not-wired"))?;
        Ok(account_partition(account.account_id(epoch).as_ref()))
    }

    /// Where the engine names the credential `name`.
    fn path(&self, name: &str) -> Option<String> {
        self.secrets.join(name).to_str().map(str::to_owned)
    }

    /// The credentials of `models` under the names the engine looks them up by, and those of
    /// `connectors`. `None` when two of them claim one name: one would be read for the other.
    fn table(&self, models: ModelAccess, connectors: Vec<CredentialRefEntry>) -> Option<(CredentialsTable, Given)> {
        let of_connectors = CredentialsTable::new(connectors.clone()).ok()?.digest();
        let mut entries = connectors;
        let mut add = |name: &str, value| -> Option<()> {
            entries.push(CredentialRefEntry::new(self.path(name)?, value, CredentialUse::Inline).ok()?);
            Some(())
        };
        for (provider, key) in models.provider_keys {
            if let Some(adapter) = byok_adapter(provider.as_str()) {
                add(adapter.key_env, key)?;
            }
        }
        for (service, key) in models.service_keys {
            add(&service_credential(&service), key)?;
        }
        let mut platform = None;
        if let Some(access) = models.platform {
            platform = access.credential.is_some().then_some(access.base_url);
            // An empty one says that it has ended: a call waits for the next one (`platform-credential-header.ts`).
            add(PLATFORM_CREDENTIAL, access.credential.unwrap_or_else(|| Redacted::new(String::new())))?;
        }
        let table = CredentialsTable::new(entries).ok()?;
        let given = Given { platform, connectors: Some(of_connectors), table: Some(table.digest()) };
        Some((table, given))
    }
}

/// How long an answer about leaving the fence may take. The engine waits for five seconds and keeps the
/// call in its fence then, so a yes that comes later would be about nothing.
const UNFENCE_ANSWER: Duration = Duration::from_secs(4);
/// How long the extension of an engine may take to work by a table.
const CREDENTIALS_RECEIPT: Duration = Duration::from_secs(10);
/// Between two attempts to give an engine credentials it had to load without or did not confirm, at first
/// and at most (`createCredentialRecovery` of `sidecar-credentials.ts`).
const RECOVERY_PAUSE: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(10)];

/// One engine of this desktop as its host knows it, from before its start until it is gone.
struct KnownEngine {
    generation: EngineGeneration,
    account_epoch: AccountEpoch,
    /// Whose rules it goes by. It is told once, as it starts.
    policy_account: AccountPartition,
    /// How many folders the user had taken back by then.
    taken_back: u64,
    /// The starts of its connectors, and the files it asks for.
    launches: Arc<Launches>,
    /// `None` for an installation that makes no documents.
    documents: Option<Arc<Documents>>,
    /// Where its extension reads the user's tool settings.
    tool_policy: PathBuf,
    /// What it writes under now; `None` where this system has no fence.
    fence: Mutex<Option<WriteFence>>,
    sessions: Mutex<EngineSessions>,
    work: Mutex<EngineWork>,
    /// Decides about its connections, where they are held.
    egress: Option<Arc<EgressDesk>>,
    /// The folders it has opened that nobody was told of yet, by its own names for them.
    opened: Mutex<VecDeque<String>>,
    /// What it said of language services that the host has not taken in yet, the oldest first.
    languages: Mutex<VecDeque<LanguageReport>>,
    /// How often it opened each folder, by its own names for them.
    openings: Mutex<BTreeMap<String, u32>>,
    /// The chats it was told of that nobody attends.
    unattended: Mutex<BTreeSet<SessionId>>,
    /// The platform's endpoint it was started for.
    endpoint: Option<EndpointUrl>,
    /// The keys of providers it was started with, as [`told_apart`]. They are part of what it loaded then.
    provider_keys: Sha256Digest,
    /// Held from the moment a table is put together until it was sent, so none overtakes a later one.
    handed: Mutex<Handed>,
    /// The variables it was started with, and those of its shells.
    variables: Variables,
    /// What its shells install; `None` where it has no fence or no proxy.
    packages: Option<PackageCommands>,
    /// Itself, once it runs.
    running: OnceLock<(ManagedEngineProcess, EngineConnectionHandle)>,
    /// It is being given the credentials it had to load without.
    recovering: AtomicBool,
    /// The last change of the packages it works by, as [`EngineDesk::changes`] counts them.
    loaded: AtomicU64,
    /// The sign of life whose words about the packages the host took in last. Held while it takes in the next.
    told: Mutex<Option<EngineHeartbeat>>,
    /// The user's own endpoints as they were before it started, which is when it reads them.
    endpoints: FileMark,
    /// It had nothing to do when it was asked to take up a change that only another engine does.
    waits_for_another: AtomicBool,
    /// It could not load its configuration again the last time it was to.
    failed_to_load: AtomicBool,
    gone: AtomicBool,
    /// Held while what ran for it is put away.
    put_away: Mutex<()>,
}

/// The tables an engine was handed since its start.
struct Handed {
    /// The last one that was sent, which says nothing yet of what the engine works by.
    last: Given,
    /// Those of its connectors in the one it was to load its configuration by last: it reads them only then.
    loads: Option<Sha256Digest>,
    /// The number of the last one that was pushed.
    revision: u64,
    /// The word of the engine that it works by that one, until it was heard, and since when it is due.
    receipt: Option<(Arc<PushedRevision>, Instant)>,
}

impl Handed {
    /// Whether the engine should have said by now that it works by the last table it was pushed.
    fn is_overdue(&mut self) -> bool {
        self.receipt.take_if(|(pushed, _)| pushed.wait(Duration::ZERO) == RevisionDelivery::Applied);
        self.receipt.as_ref().is_some_and(|(_, since)| since.elapsed() >= RECOVERY_PAUSE[0])
    }
}

impl KnownEngine {
    /// Runs the package managers of a command of its shells, or notes how that command goes.
    fn package_manager(&self, request: &PackageManagerControl) -> PackageManagerReply {
        let writes = lock(&self.fence).clone();
        let chat_workspace = |session_id: &str| {
            let session = SessionId::new(session_id).ok()?;
            let (_, connection) = self.running.get()?;
            let directory = connection.session_directory(&session)?;
            let project = codepuppy_engine::project_opened_by(connection, &directory).flatten();
            Some(super::package_commands::workspace_of_chat(project.as_ref(), &directory))
        };
        let answer = self.packages.as_ref().map(|packages| packages.answer(request, writes.as_ref(), chat_workspace));
        answer.unwrap_or(PackageManagerReply::UNAVAILABLE)
    }

    /// Ends what runs outside its fence. Nothing new is started for it.
    fn close_packages(&self) {
        if let Some(packages) = &self.packages {
            packages.close();
        }
    }

    /// Ends what it set going beside its own process: its installations, which have until `until`, its connectors and
    /// what was brought here for its documents, which have the time each of them says.
    fn put_away(&self, until: Instant) -> EndState {
        let _alone = lock(&self.put_away);
        self.close_packages();
        let left = until.saturating_duration_since(Instant::now());
        let installs = self.packages.as_ref().map_or(EndState::Ended, |packages| packages.have_ended(left));
        let connectors = self.launches.close();
        let documents = self.documents.as_ref().map_or(EndState::Ended, |documents| documents.close());
        installs.and(connectors).and(documents)
    }

    /// Whether it calls the platform, whose credential ended by now.
    fn has_expired(&self, models: &ModelAccess) -> bool {
        self.endpoint.is_some() && usable_endpoint(models).is_none()
    }

    /// Whether it was started for somebody else, or for another endpoint of the platform, than `models` is for. One
    /// whose credential ended is still for the same.
    fn is_of_another(&self, models: &ModelAccess, sources: &CredentialSources) -> bool {
        sources.policy_account(self.account_epoch).ok() != Some(self.policy_account.clone())
            || !self.has_expired(models) && usable_endpoint(models) != self.endpoint.as_ref()
    }

    fn asking(&self) -> AskingEngine {
        let Self { generation, account_epoch, .. } = *self;
        AskingEngine { generation, account_epoch, fence: lock(&self.fence).clone() }
    }

    fn is_gone(&self) -> bool {
        self.gone.load(Ordering::SeqCst)
    }

    /// Whether it may write at `path` itself, as it is told when it asks that.
    fn may_write(&self, answers: &SidecarAnswers, admitted: &AdmittedAnswer, path: &Path) -> bool {
        let (asking, target_path) = (self.asking(), path.to_string_lossy().into_owned());
        let Ok(directory) = CanonicalDirectory::new(&*target_path) else { return false };
        let asked = SidecarInbound::WriteProbe(WorkspaceWriteProbe { directory, target_path });
        let told = asking.fence.is_some().then(|| answers.answer_admitted(admitted, &asking, &asked));
        // Without a fence it writes where the user does.
        told.is_none_or(
            |told| matches!(told, Some(HostReply::WriteProbe(told)) if told.outcome == WriteProbeOutcome::Writable),
        )
    }

    /// Whether its commands may have a part in what is at `place`. Without a fence they are the user's own.
    fn reaches(&self, place: &Path) -> bool {
        lock(&self.fence).as_ref().is_some_and(|fence| fence.reaches(place, codepuppy_platform::planned_path))
    }

    /// A stream to it. Its connectors start as it does, and one may be ready before it is known to run.
    fn open_stream(&self) -> Option<Arc<dyn LinePipe>> {
        while self.running.get().is_none() && !self.is_gone() {
            thread::sleep(Duration::from_millis(20));
        }
        let (process, _) = self.running.get()?;
        Some(Arc::new(process.open_stream().ok()?))
    }

    /// The table that counts for it now. What goes with one endpoint is never handed to an engine that
    /// calls another, and one whose account is gone has an empty table until it has ended.
    fn table(&self, sources: &CredentialSources) -> Result<(CredentialsTable, Given), NoTable> {
        let Some(mut models) = sources.models(self.account_epoch).map_err(|_| NoTable)? else {
            return sources.table(ModelAccess::default(), Vec::new()).ok_or(NoTable);
        };
        models.platform.take_if(|platform| Some(&platform.base_url) != self.endpoint.as_ref());
        let connectors = sources.connectors(self.account_epoch).map_err(|_| NoTable)?;
        sources.table(models, connectors).ok_or(NoTable)
    }

    /// Gives it the table that counts now, which it takes for its next call.
    fn push(&self, sources: &CredentialSources) -> Result<Arc<PushedRevision>, NoTable> {
        let mut handed = lock(&self.handed);
        let (credentials, given) = self.table(sources)?;
        self.send(&mut handed, credentials, given)
    }

    /// Gives it the table that counts now when that is another than it was sent, or one it did not
    /// confirm in time. `false` when it has to load once more for it: it may have loaded without the
    /// credential of the platform.
    fn keep_current(&self, sources: &CredentialSources) -> Result<bool, NoTable> {
        let mut handed = lock(&self.handed);
        let (credentials, given) = self.table(sources)?;
        if handed.last == given && !handed.is_overdue() {
            return Ok(true);
        }
        let went_without = handed.last.platform != given.platform;
        self.send(&mut handed, credentials, given)?;
        Ok(!went_without)
    }

    fn send(
        &self,
        handed: &mut Handed,
        credentials: CredentialsTable,
        given: Given,
    ) -> Result<Arc<PushedRevision>, NoTable> {
        let (process, _) = self.running.get().ok_or(NoTable)?;
        let revision = handed.revision.saturating_add(1);
        let pushed = process.push_credentials(CredentialsSnapshot { revision, credentials });
        let pushed = Arc::new(pushed.map_err(|_| NoTable)?);
        (handed.last, handed.revision) = (given, revision);
        handed.receipt = Some((Arc::clone(&pushed), Instant::now()));
        Ok(pushed)
    }

    /// Answers its question for the credentials that count now, which it asks whenever it loads the
    /// configuration of a folder: with those, or with none, but never with what it once had.
    fn tell_credentials(self: &Arc<Self>, sources: &Arc<CredentialSources>, reply: SidecarReply) {
        let mut handed = lock(&self.handed);
        let table = self.table(sources);
        let missing = table.is_err();
        let answer = table.map_or(CredentialsReply::Unavailable, |(credentials, given)| {
            handed.last = given;
            CredentialsReply::Current(credentials)
        });
        reply.send(&HostReply::Credentials(answer)).ok();
        drop(handed);
        if missing {
            self.recover(sources);
        }
    }

    /// It loaded without credentials. It gets them as soon as they can be told, and is asked to load once
    /// more when nothing runs in it. Nobody ends it for that.
    fn recover(self: &Arc<Self>, sources: &Arc<CredentialSources>) {
        if self.recovering.swap(true, Ordering::SeqCst) {
            return;
        }
        let tried = aside((Arc::clone(self), Arc::clone(sources)), |(engine, sources)| {
            loop {
                engine.give_again(&sources);
                engine.recovering.store(false, Ordering::SeqCst);
                // What moved while it was being told: whoever told it so left it to this thread.
                if engine.was_told(&sources) || engine.recovering.swap(true, Ordering::SeqCst) {
                    return;
                }
            }
        });
        if tried.is_err() {
            self.recovering.store(false, Ordering::SeqCst);
        }
    }

    /// Whether it was sent the table that counts now and was to load what its connectors have there, or nothing is sent to
    /// it any more. Whoever sent it the table may have had another reason.
    fn was_told(&self, sources: &CredentialSources) -> bool {
        let handed = lock(&self.handed);
        match self.table(sources) {
            Ok((_, given)) => handed.last == given && handed.loads == given.connectors || self.is_gone(),
            Err(NoTable) => self.is_gone(),
        }
    }

    fn give_again(&self, sources: &CredentialSources) {
        let [mut pause, longest] = RECOVERY_PAUSE;
        while !self.is_gone() {
            match self.push(sources) {
                Ok(pushed) if pushed.wait(CREDENTIALS_RECEIPT) == RevisionDelivery::Applied => {
                    let reload = HostNotice::Reload(EngineReload::Credentials { revision: pushed.revision() });
                    let mut handed = lock(&self.handed);
                    handed.loads = handed.last.connectors;
                    self.running.get().map(|(process, _)| process.notify(&reload));
                    return;
                }
                Ok(_) | Err(NoTable) => {}
            }
            let until = Instant::now() + pause;
            while !self.is_gone() && Instant::now() < until {
                thread::sleep(CANCEL_POLL);
            }
            pause = longest.min(pause * 2);
        }
    }

    /// Asks it to load its configuration once more for `change`, when nothing runs in it. One that still
    /// starts is asked once it runs.
    fn load_packages(&self, change: u64) {
        if let Some((process, _)) = self.running.get() {
            process.notify(&HostNotice::Reload(EngineReload::Packages { change })).ok();
        }
    }

    /// The step a call goes back to that wants to leave the fence, as the engine itself has it.
    fn origin(&self, asked: &UnfenceRequest) -> Option<WorkOrigin> {
        let (_, connection) = self.running.get()?;
        let session = SessionId::new(asked.session.session_id.as_str()).ok()?;
        connection.origin_of_call(&session, &asked.session.directory, &MessageId::new(asked.message_id.as_str()).ok()?)
    }

    /// Tells the engine what became of a connection nobody had allowed, for the assistant to read.
    fn tell_of(&self, notice: EgressNotice) {
        if let Some((process, _)) = self.running.get() {
            process.notify(&HostNotice::Egress(notice)).ok();
        }
    }

    /// Tells the engine the proxy of the user as it is now, for the call that is about to leave the fence.
    fn tell_user_proxy(&self) {
        let Some((process, _)) = self.running.get() else { return };
        // Not known now, it stays what the engine was told last.
        let Ok(proxy) = user_proxy() else { return };
        let proxy = proxy.and_then(|proxy| EgressProxyEnv::new(proxy.url, proxy.bypass).ok());
        process.notify(&HostNotice::EgressProxy(proxy.unwrap_or_default())).ok();
    }

    /// Takes what its extension says is running. It waits for the answer before the tool goes on, so the
    /// first connection of that is decided by its own tier already.
    fn confirm(&self, NetworkActivityReport { seq, work }: NetworkActivityReport) -> NetworkActivityReply {
        // One whose end nobody heard of. What the engine does not say counts as running.
        let is_over = |work: &RunningWork| {
            let session = work.session();
            let shell = work.shell().zip(self.running.get());
            let runs = shell.and_then(|(shell, (_, connection))| {
                connection.shell_runs(&session.session, &session.directory, shell)
            });
            runs == Some(false)
        };
        // Only what begins now is known to come from a call that runs now.
        let is_new = matches!(work, WorkReport::Began(_));
        let at_work: Vec<_> = lock(&self.work).running().filter(|_| is_new).cloned().collect();
        // Asks the engine, so not under the lock.
        let work = work.without(is_over).traced(|work| {
            let found = lock(&self.work).origin_of(work);
            found.or_else(|| self.running.get()?.1.origin_of(work, &at_work))
        });
        let ok = lock(&self.work).take(self.generation.get(), seq, work);
        self.vouch();
        NetworkActivityReply { seq, ok }
    }

    /// Notes where the turns of its sessions stand: that says how long a chat is outside the fence.
    fn follow_turns(&self, said: &EngineLiveNotification) {
        let EngineLiveNotification::SessionEvent { session, event, .. } = said else { return };
        match &event.event {
            TimelineEvent::ExecutionStarted { .. } => lock(&self.sessions).turn_began(session),
            TimelineEvent::Inbox(InboxEvent::Delivered { id }) => {
                lock(&self.sessions).taken_up(session, InboxItemId::as_str(id));
            }
            TimelineEvent::ExecutionIdle | TimelineEvent::ExecutionInterrupted | TimelineEvent::ExecutionCutOff => {
                self.turn_ended(session);
            }
            _ => {}
        }
    }

    fn turn_ended(&self, session: &SessionId) {
        let leaves_work = lock(&self.work).is_for(session);
        lock(&self.sessions).turn_ended(session, leaves_work);
    }

    /// Says what runs in it, and whether its connections need a question now: that depends on the step each goes
    /// back to.
    fn vouch(&self) {
        let Some(egress) = &self.egress else { return };
        // Held until it was said, so that the last to look is the last to speak.
        let work = lock(&self.work);
        egress.set_running(self.generation, work.running().cloned().collect());
        let basis = work.basis_by_step(&lock(&self.sessions)).filter(|_| !self.is_gone());
        egress.set_pass_basis(self.generation, basis);
    }
}

/// Ends the engines a process that died left on the data root of `ownership`. It takes as long as they have to end.
pub(crate) fn end_engines_left_behind(ownership: &RootOwnership) -> EndState {
    ownership.end_left_behind(ManagedLimits::DEFAULT.drain)
}

/// Answers what a running engine asks its host: the host's own state through [`SidecarAnswers`], the
/// pinned files from the installation and the credentials from their owners. A question nobody can
/// answer (before the host took over, or once it is gone) is told so in its own words at once, so the
/// engine never waits for an answer that will not come, and nothing is reported as done.
struct EngineDesk {
    /// This process as the one of the data root the engines run on. It goes with the last of them.
    ownership: RootOwnership,
    watcher: Mutex<Option<Arc<dyn EngineLossWatcher>>>,
    /// The host's answers, once the composition handed them over.
    answers: OnceLock<SidecarAnswers>,
    credentials: Arc<CredentialSources>,
    /// Where what an engine measured is kept, once the composition handed it over.
    diagnostics: OnceLock<Arc<RuntimeDiagnostics>>,
    clock: Arc<dyn ClockPort>,
    /// The engines that may ask.
    engines: Mutex<HashMap<EngineGeneration, Arc<KnownEngine>>>,
    /// Those that were let go, each until everything it set going is known to have ended.
    ending: Arc<LetGo>,
    /// How often the packages changed in a way an engine that runs has to load its configuration again for.
    changes: AtomicU64,
    /// Those of the changes that were of the code of a package. An engine takes it as it starts, and only then.
    code_changes: Mutex<BTreeSet<u64>>,
}

/// One question on its way, with everything its answer needs.
struct Question {
    /// The host's answers and their leave to answer this question; `None` before the host took over
    /// and while its data root is cleared.
    answers: Option<(SidecarAnswers, AdmittedAnswer)>,
    engine: Option<Arc<KnownEngine>>,
    credentials: Arc<CredentialSources>,
    asked_at: Instant,
    message: SidecarInbound,
    /// The cloud call it is, from the moment it was read.
    call: Option<CallUnderWay>,
    reply: SidecarReply,
}

impl Question {
    fn answer(self) {
        if let (SidecarInbound::CloudCall(asked), Some((answers, admitted)), Some(under_way)) =
            (&self.message, &self.answers, &self.call)
        {
            let (reply, paid) = answers.answer_cloud_call(admitted, under_way, asked);
            let Some(paid) = paid else { return self.send(Some(reply)) };
            // What was paid for stays on record until the engine has it, and also where that wants it no more.
            if let (Ok(written), false) = (self.reply.hand_over(&reply), under_way.signal().is_cancelled()) {
                answers.note_cloud_handed_over(admitted, &paid, written);
            }
            return;
        }
        let known = match (&self.message, &self.answers, &self.engine) {
            (SidecarInbound::Credentials, _, Some(engine)) => {
                return engine.tell_credentials(&self.credentials, self.reply);
            }
            (SidecarInbound::PinnedFile(asked), _, Some(engine)) => {
                let progress = |progress| drop(self.reply.progress(&progress));
                Some(HostReply::PinnedFile(engine.launches.file(self.reply.request(), asked, &progress)))
            }
            (SidecarInbound::ConnectorLaunch(asked), answers, Some(engine)) => {
                let of = Arc::downgrade(engine);
                let report = move |evidence| {
                    if let Some((process, _)) = of.upgrade().as_ref().and_then(|engine| engine.running.get()) {
                        process.notify(&HostNotice::EgressEvidence(evidence)).ok();
                    }
                };
                let by = AskingLaunch {
                    programs: &|of| programs_of(&answers.as_ref()?.0, &of.server, &of.directory),
                    report: Arc::new(report),
                    may_write: &|place| engine.reaches(place),
                    opens: &|| engine.open_stream(),
                };
                Some(HostReply::ConnectorLaunch(engine.launches.answer(asked, &by)))
            }
            (SidecarInbound::NetworkActivity(report), _, Some(engine)) => {
                Some(HostReply::NetworkActivity(engine.confirm(report.clone())))
            }
            (SidecarInbound::PackageManager(asked), _, Some(engine)) => {
                Some(HostReply::PackageManager(engine.package_manager(asked)))
            }
            (SidecarInbound::ToolPolicyWrite(asked), Some((answers, admitted)), Some(engine)) => {
                Some(HostReply::ToolPolicyWrite(answers.write_tool_policy(admitted, &engine.tool_policy, asked)))
            }
            (SidecarInbound::Document(asked), Some((answers, admitted)), Some(engine)) => {
                engine.documents.as_ref().map(|documents| {
                    let writes = |path: &Path| engine.may_write(answers, admitted, path);
                    let files = |asked: &UserFilesQuestion| {
                        let (_, connection) = engine.running.get().ok_or(NOT_READY)?;
                        connection.user_files(asked).map_err(|error| error.to_string())
                    };
                    let request = self.reply.request();
                    let host = Asking { request, may_write: &writes, user_files: &files };
                    HostReply::Document(documents.answer(asked, &host))
                })
            }
            (SidecarInbound::Unfence(asked), Some((answers, admitted)), Some(engine)) => {
                let sessions = || lock(&engine.sessions).clone();
                let decided = answers.unfence(admitted, &engine.asking(), asked, || engine.origin(asked), sessions);
                if decided.0.is_ok() {
                    engine.tell_user_proxy();
                }
                // Later than that nobody waits for it.
                (self.asked_at.elapsed() < UNFENCE_ANSWER).then_some(HostReply::Unfence(decided))
            }
            (asked, Some((answers, admitted)), Some(engine)) => {
                let docker = || engine.launches.docker_state(&|place| engine.reaches(place));
                answers.answer_admitted(admitted, &engine.asking(), asked).map(|answer| answer.with_docker(docker))
            }
            _ => None,
        };
        self.send(known);
    }

    /// Tells the engine what is known, or that nobody can answer. One that ended meanwhile needs no answer.
    fn send(self, known: Option<HostReply>) {
        if let Some(answer) = known.or_else(|| not_served(&self.message))
            && self.engine.is_some_and(|engine| !engine.is_gone())
        {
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

/// Among the runtimes of a data root: what the computer driver keeps.
const COMPUTER_DRIVER: &str = "computer-use";

/// The folder of the packages an installation comes with, beside its entry.
const PREINSTALLED_PACKAGES: &str = "catalog-v2";

const NOT_SERVED: &str = "this host does not serve the request";
const NOT_READY: &str = "the engine is still starting";

fn not_served(message: &SidecarInbound) -> Option<HostReply> {
    let error = || NOT_SERVED.to_owned();
    Some(match message {
        SidecarInbound::WriteProbe(_) => HostReply::WriteProbe(WorkspaceWriteProbeReply {
            outcome: WriteProbeOutcome::Unknown,
            detail: Some(error()),
        }),
        SidecarInbound::HostCodeBegin(_) => {
            HostReply::HostCodeBegin(HostCodeBeginReply::refused(HostCodeError::RuntimeUnavailable))
        }
        SidecarInbound::HostCodeSettle(_) => HostReply::HostCodeSettle(HostCodeSettleReply { ok: false }),
        SidecarInbound::HubView(_) => HostReply::HubView(HubViewReply::Failed { error: error() }),
        SidecarInbound::HubStatus(_) => HostReply::HubStatus(HubStatusReply::Failed { error: error() }),
        SidecarInbound::HubRequest(_) => HostReply::HubRequest(HubRequestReply::Failed { error: error() }),
        SidecarInbound::HubDiagnostics(_) => HostReply::HubDiagnostics(HubDiagnosticsReply::Failed { error: error() }),
        SidecarInbound::SourcesSearch(_) => HostReply::SourcesSearch(SourcesSearchReply::Failed { error: error() }),
        SidecarInbound::PackageAuthorization(_) => {
            HostReply::PackageAuthorization(PackageAuthorizationReply::failed(error()))
        }
        SidecarInbound::HubInstallSubject(_) => {
            HostReply::HubInstallSubject(HubInstallSubjectReply::failed(InstallSubjectFailure::Unavailable))
        }
        SidecarInbound::WriteScope(_) => HostReply::WriteScope(WriteScopeReply {
            result: WriteScopeResult::Failed { error: WriteScopeUnavailable::Unavailable },
        }),
        SidecarInbound::PackageManager(_) => HostReply::PackageManager(PackageManagerReply::UNAVAILABLE),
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
            let NotThere { error, failure } = NotThere::unknown(NOT_SERVED);
            HostReply::PinnedFile(PinnedFileDelivery::Failed { error, failure })
        }
        SidecarInbound::ConnectorLaunch(_) => HostReply::ConnectorLaunch(ConnectorLaunchReply::Failed(error())),
        SidecarInbound::Document(_) => HostReply::Document(DocumentAnswer::Failed(error())),
        SidecarInbound::Credentials => HostReply::Credentials(CredentialsReply::Unavailable),
        // Whatever nobody knows stays in the fence.
        SidecarInbound::Unfence(_) => HostReply::Unfence(UnfenceReply(Err(UnfenceRefusal::UnknownSession))),
        SidecarInbound::NetworkActivity(report) => {
            HostReply::NetworkActivity(NetworkActivityReply { seq: report.seq, ok: false })
        }
        SidecarInbound::ToolPolicyWrite(_) => HostReply::ToolPolicyWrite(ToolPolicyWriteReply::failed(NOT_SERVED)),
        SidecarInbound::HubInstall(_) => {
            HostReply::HubInstall(HubInstallReply::refused(HubInstallRefusal::Unavailable))
        }
        SidecarInbound::SkillConsent(_) => {
            HostReply::SkillConsent(SkillConsentReply::failed(SkillConsentFailure::StoreUnavailable))
        }
        SidecarInbound::VideoUnderstand(_) => HostReply::VideoUnderstand(VideoUnderstandReply::failed("unavailable")),
        SidecarInbound::Ready(_)
        | SidecarInbound::Heartbeat(_)
        | SidecarInbound::FatalStartup(_)
        | SidecarInbound::UnattendedAck(_)
        | SidecarInbound::CredentialsUnavailable
        | SidecarInbound::CredentialsPublished(_)
        | SidecarInbound::Reloaded(_)
        | SidecarInbound::FenceRevised(_)
        | SidecarInbound::FolderReady(_)
        | SidecarInbound::Connectors(_)
        | SidecarInbound::LanguageService(_)
        | SidecarInbound::LaunchChanged(_)
        | SidecarInbound::LaunchEnded { .. }
        | SidecarInbound::PinnedFileCancelled { .. }
        | SidecarInbound::DocumentCancelled { .. }
        | SidecarInbound::CloudCallCancelled { .. }
        | SidecarInbound::CloudRunAdmitted(_)
        | SidecarInbound::OfficeTried(_)
        | SidecarInbound::CheckAdmitted { .. } => return None,
    })
}

impl EngineDesk {
    /// The host's answers, with the leave to give one now. It is taken on the thread that was asked, so
    /// a data clear knows of every answer from the moment its question arrived.
    fn admitted(&self) -> Option<(SidecarAnswers, AdmittedAnswer)> {
        let answers = self.answers.get()?;
        Some((answers.clone(), answers.admit()?))
    }

    /// What the user changed about the engine's own abilities, as its configuration says it. Reads the
    /// packages of the host.
    fn builtin_config(&self) -> Map<String, Value> {
        self.admitted().map(|(answers, admitted)| answers.builtin_config(&admitted)).unwrap_or_default()
    }

    /// Has the packages of the host say so to an engine that starts when none was ever installed.
    fn tell_nothing_installed(&self) {
        if let Some((answers, admitted)) = self.admitted() {
            answers.tell_nothing_installed(&admitted);
        }
    }

    /// Whether the cloud tools would answer `engine` now: what it is told when it asks that itself.
    fn cloud_ready(&self, engine: &AskingEngine) -> bool {
        let Some((answers, admitted)) = self.admitted() else { return false };
        let access = answers.answer_admitted(&admitted, engine, &SidecarInbound::CloudAccess);
        matches!(access, Some(HostReply::CloudAccess(access)) if access.state == CloudAccessState::Ready)
    }

    /// A credential of a package was added, replaced or taken away. Every engine is given the table without
    /// what counts no more, and loads once more for it when nothing runs in it: it reads those of a
    /// connector as it connects it.
    fn connectors_moved(&self) {
        let engines: Vec<_> = lock(&self.engines).values().cloned().collect();
        for engine in engines.iter().filter(|engine| !engine.was_told(&self.credentials)) {
            engine.recover(&self.credentials);
        }
    }

    /// Nothing asks for `engine` any more, and nothing is given to it. That is so once this returns, whoever began with
    /// it: of one that crashed both who saw that and who has it end say so. What it set going is ended, its
    /// installations until `until`; what is not known to have is kept, and told so again by whoever asks for it.
    fn forget(&self, engine: &Arc<KnownEngine>, until: Instant) -> EndState {
        if let Some(answers) = self.answers.get() {
            answers.cancel_engine_cloud_calls(engine.generation);
        }
        let known = Arc::clone(engine);
        let ending = self.ending.add(move || known.put_away(until));
        lock(&self.engines).remove(&engine.generation);
        engine.gone.store(true, Ordering::SeqCst);
        engine.vouch();
        self.ending.tell(&ending)
    }

    /// Notes that the packages changed: the number of that, and the engines it is a change for.
    fn note_change(&self, is_new: bool) -> (u64, Vec<Arc<KnownEngine>>) {
        let change = self.changes.fetch_add(1, Ordering::SeqCst).saturating_add(1);
        if is_new {
            lock(&self.code_changes).insert(change);
        }
        (change, lock(&self.engines).values().cloned().collect())
    }

    /// The first change `engine` did not take and never will.
    fn missed_by(&self, engine: &KnownEngine) -> Option<u64> {
        let next = engine.loaded.load(Ordering::SeqCst).saturating_add(1);
        lock(&self.code_changes).range(next..).next().copied()
    }

    /// `engine` loaded its configuration again for `change`, as nothing ran in it. It has the code of the packages
    /// that it started with.
    fn loaded(&self, engine: &KnownEngine, change: u64) {
        let missed = self.missed_by(engine).filter(|missed| *missed <= change);
        engine.loaded.fetch_max(missed.map_or(change, |missed| missed.saturating_sub(1)), Ordering::SeqCst);
        engine.waits_for_another.fetch_or(missed.is_some(), Ordering::SeqCst);
        engine.failed_to_load.store(false, Ordering::SeqCst);
        self.tell_loaded();
    }

    /// `engine` could not load its configuration again for `change`. It may try a few times more by itself; the
    /// next message has another engine in its place at the latest.
    fn not_loaded(&self, engine: &KnownEngine, change: u64) {
        engine.failed_to_load.store(true, Ordering::SeqCst);
        if let Some(admitted) = self.admitted() {
            aside(admitted, move |(answers, admitted)| answers.packages_not_loaded(&admitted, change)).ok();
        }
    }

    /// Tells the host which change of the packages every engine works by. One that starts later reads them as
    /// they are.
    fn tell_loaded(&self) {
        let changes = self.changes.load(Ordering::SeqCst);
        let loaded = lock(&self.engines).values().map(|engine| engine.loaded.load(Ordering::SeqCst)).min();
        let loaded = loaded.unwrap_or(changes);
        if let Some(admitted) = self.admitted().filter(|_| loaded > 0) {
            aside(admitted, move |(answers, admitted)| answers.packages_loaded(&admitted, loaded)).ok();
        }
    }

    /// `engine` says with a sign of life which list of the packages it goes by and which plugins it would not run.
    /// What the host has no leave to take in now, or comes while it takes in the last, is told with a later one.
    fn hear(&self, engine: Arc<KnownEngine>, beat: EngineHeartbeat) {
        let is_told = |told: &EngineHeartbeat| (told.revision, &told.refusals) == (beat.revision, &beat.refusals);
        let is_news = engine.told.try_lock().is_ok_and(|told| !told.as_ref().is_some_and(is_told));
        if is_news && let Some((answers, admitted)) = self.admitted() {
            let tell = move |(engine, answers, admitted): (Arc<KnownEngine>, SidecarAnswers, _)| {
                let mut told = lock(&engine.told);
                if answers.engine_says(&admitted, engine.generation, &beat) {
                    *told = Some(beat);
                }
            };
            aside((engine, answers, admitted), tell).ok();
        }
    }

    /// The start of the engine of `generation` broke. Whether a package it was loading is to blame is the host's to find
    /// out, and it has before anybody hears that the start is over: what is left of the loads is not to blame.
    fn start_broke(&self, generation: EngineGeneration, reason: TripReason) {
        if let Some(answers) = self.answers.get() {
            answers.engine_broke(generation, reason);
        }
    }
}

impl SidecarHost for EngineDesk {
    /// An engine must not run beside the one the next process starts, however this one ends.
    fn process_started(&self, pid: u32) {
        self.ownership.child_started(pid);
    }

    /// The thread that reads the engine's pipe only takes the question: an answer may need the disk
    /// or the cloud.
    fn receive(&self, call: SidecarCall) {
        let SidecarCall { generation, message, reply } = call;
        let engine = lock(&self.engines).get(&generation).cloned();
        let credentials = Arc::clone(&self.credentials);
        let Some(reply) = reply else {
            match (message, engine) {
                (SidecarInbound::Heartbeat(beat), Some(engine)) => self.hear(engine, beat),
                (SidecarInbound::CredentialsUnavailable, Some(engine)) => engine.recover(&credentials),
                (SidecarInbound::FolderReady(ready), Some(engine)) => {
                    *lock(&engine.openings).entry(ready.directory.clone()).or_default() += 1;
                    lock(&engine.opened).push_back(ready.directory);
                }
                (SidecarInbound::CloudRunAdmitted(said), Some(_)) => {
                    if let Some(answers) = self.admitted() {
                        aside(answers, move |(answers, admitted)| {
                            answers.cloud_task_answered(&admitted, generation, &said);
                        })
                        .ok();
                    }
                }
                (SidecarInbound::LanguageService(report), Some(engine)) => {
                    // In line here, so that nothing older is taken in after it.
                    lock(&engine.languages).push_back(report);
                    let tell = |(engine, (answers, admitted)): (Arc<KnownEngine>, (SidecarAnswers, _))| {
                        let said = iter::from_fn(|| lock(&engine.languages).pop_front());
                        answers.language_services(&admitted, engine.generation, said);
                    };
                    if let Some(answers) = self.admitted() {
                        aside((engine, answers), tell).ok();
                    }
                }
                (SidecarInbound::Reloaded(report), Some(engine)) => match (report.request, report.outcome) {
                    (EngineReload::Packages { change }, ReloadOutcome::Reloaded) => self.loaded(&engine, change),
                    (EngineReload::Packages { change }, ReloadOutcome::Failed) => self.not_loaded(&engine, change),
                    (EngineReload::Packages { .. }, ReloadOutcome::Waiting) | (EngineReload::Credentials { .. }, _) => {
                    }
                },
                (SidecarInbound::LaunchChanged(snapshot), Some(engine)) => {
                    if engine.launches.changed(&snapshot) {
                        aside(engine, move |engine| engine.launches.look_into(&snapshot.identity)).ok();
                    }
                }
                (SidecarInbound::LaunchEnded { holding, identity }, Some(engine)) => {
                    engine.launches.ended(holding, &identity);
                }
                (SidecarInbound::PinnedFileCancelled { request }, Some(engine)) => engine.launches.cancelled(request),
                (SidecarInbound::DocumentCancelled { request }, Some(engine)) => {
                    if let Some(documents) = &engine.documents {
                        documents.pages().take_back(request);
                    }
                }
                (SidecarInbound::Connectors(news), _) => {
                    if let Some(answers) = self.answers.get() {
                        answers.connectors_told(generation, *news);
                    }
                }
                (SidecarInbound::CloudCallCancelled { request }, _) => {
                    if let Some(answers) = self.answers.get() {
                        answers.cancel_cloud_call(generation, request);
                    }
                }
                (SidecarInbound::OfficeTried(receipt), Some(engine)) => {
                    if let Some(documents) = &engine.documents {
                        documents.tried(*receipt);
                    }
                }
                (SidecarInbound::CheckAdmitted { location, admission }, Some(engine)) => {
                    let write = move |(engine, _admitted): (Arc<KnownEngine>, _)| {
                        if let Some(documents) = &engine.documents {
                            documents.admitted(&location, &admission);
                        }
                    };
                    if let Some(admitted) = self.admitted() {
                        aside((engine, admitted), write).ok();
                    }
                }
                _ => {}
            }
            return;
        };
        let (mut answers, asked_at) = (self.admitted(), Instant::now());
        let documents = engine.as_ref().and_then(|engine| engine.documents.clone());
        if let (SidecarInbound::Document(asked), Some(documents), Some(_)) = (&message, &documents, &answers) {
            // Here, so that a folder that is closed and opened again is open in the end.
            if let Some(answer) = documents.at_once(asked) {
                reply.send(&HostReply::Document(answer)).ok();
                if matches!(asked, DocumentRequest::ReadyRegister { .. }) {
                    aside((Arc::clone(documents), answers), |(documents, _)| documents.go_on_with_checks()).ok();
                }
                return;
            }
        }
        if let (SidecarInbound::Document(DocumentRequest::RenderPage { .. }), Some(documents), Some(_)) =
            (&message, &documents, &answers)
        {
            // Here, so that nothing that takes it back is read before it.
            documents.pages().awaits(reply.request());
        }
        if let (SidecarInbound::PinnedFile(_), Some(engine)) = (&message, &engine) {
            // Here, so that nothing that takes it back is read before it.
            engine.launches.awaits(reply.request());
            // It may be on its way for minutes, which nothing of the host waits for.
            answers = None;
        }
        if let (
            SidecarInbound::ConnectorLaunch(ConnectorLaunchRequest::ContainerStart { identity, .. }),
            Some(engine),
        ) = (&message, &engine)
        {
            // So is an image, and a Docker that has to be opened first.
            engine.launches.awaits_container(identity);
            answers = None;
        }
        let call = match (&message, &answers, &engine) {
            // Here, so that nothing that takes it back is read before it.
            (SidecarInbound::CloudCall(_), Some((answers, _)), Some(engine)) => {
                Some(answers.accept_cloud_call(generation, reply.request(), engine.account_epoch))
            }
            _ => None,
        };
        let question = Question { answers, engine, credentials, asked_at, message, call, reply };
        if let Err(question) = aside(question, Question::answer) {
            question.send(None);
        }
    }

    fn printed(&self, generation: EngineGeneration, line: &str) {
        let Some(kept) = self.diagnostics.get() else { return };
        kept.engine_printed(generation, line);
        let at = self.clock.now_utc().epoch_millis().unsigned_abs();
        UnmaskedSecret::told_in(line, at).into_iter().for_each(|told| kept.record_unmasked(told));
    }

    /// Not of an engine that was let go: what counts by now is another's.
    fn step_measured(&self, generation: EngineGeneration, step: PermissionStep) {
        if let (true, Some(kept)) = (lock(&self.engines).contains_key(&generation), self.diagnostics.get()) {
            kept.record_engine_permission(generation, step);
        }
    }

    fn engine_ends(&self, generation: EngineGeneration) {
        let watcher = lock(&self.watcher).clone();
        if let Some(watcher) = watcher {
            watcher.engine_lost(generation);
        }
    }

    fn engine_lost(&self, lost: EngineLost) {
        let engine = lock(&self.engines).get(&lost.report.generation).cloned();
        // Who has it end, or clears the data root, asks what became of the rest.
        let _ = engine.map(|engine| self.forget(&engine, Instant::now()));
        self.tell_loaded();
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
    storage: EngineStoragePaths,
    /// What its engines write the chats into.
    chats: ChatsDatabase,
    policy: PolicyJsonStores,
    projects: ProjectsFileStore,
    user_config: EngineConfigFiles,
    /// What the engines read first of all.
    instructions: PerceptionFiles,
    config: ManagedEngineConfig,
    /// Where a Homebrew may be that this process runs for a shell of its engines.
    homebrew: Vec<PathBuf>,
    /// Whether the login shell of the user is asked what they have in a terminal.
    asks_login_shell: bool,
    /// The files the installation pins, for all of its engines.
    files: Arc<PinnedFiles>,
    /// The one computer driver of every engine.
    computer: Arc<ComputerDriver>,
    /// What the connectors of every engine reach on this computer.
    reach: Arc<LocalReach>,
    /// The folders its engines make documents in now.
    documents: Arc<InUse>,
    /// What draws pages of HTML for them, once the composition handed it over.
    page_drawer: PageDrawer,
    /// The proxies its engines leave through, once the composition handed them over.
    egress: OnceLock<Arc<EngineEgress>>,
    /// Does what a start does not wait for, once the composition handed it over.
    crew: OnceLock<Crew>,
    /// The one its supervisor tells the time by.
    clock: Arc<dyn ClockPort>,
    next: AtomicU64,
    /// How many folders the user took back that were open for good.
    taken_back: AtomicU64,
    running: Mutex<HashMap<EngineInstanceId, Running>>,
}

/// An engine that was started and is not confirmed gone.
struct Running {
    purpose: EnginePurpose,
    known: Arc<KnownEngine>,
}

/// What an engine is started with, and what its host keeps to know it by.
struct Plan {
    spec: ManagedEngineSpec,
    known: KnownEngine,
    /// `None` where this system has no fence.
    fence: Option<Arc<LiveFence>>,
}

/// What the fence of one engine is compiled from, now and whenever the user opens another folder.
struct FenceInputs {
    layout: ResolvedDataLayout,
    /// The folders its account had opened for good as it started, and the projects of the user.
    folders: Vec<CanonicalDirectory>,
    prepared: Prepared,
    /// The one way to the network.
    proxy_port: Option<u16>,
}

impl FenceInputs {
    /// The Seatbelt profile of the engine: it writes its own storage, its scratch folder, the user's
    /// working folder, the folders the user granted and those of `opened`. The rest of the data root stays
    /// read-only and the credential files are out of reach (ADR-051#sandbox). With it comes what the engine
    /// is told of where it may write. Every folder is looked at each time, those that are open already
    /// included: what is no longer what the user opened is closed.
    fn compile(&self, opened: &[CanonicalDirectory]) -> Option<(String, WriteFence)> {
        self.compile_with(opened, &[])
    }

    /// The same with `places` open beside those of the list.
    fn compile_with(&self, opened: &[CanonicalDirectory], places: &[OpenPlace]) -> Option<(String, WriteFence)> {
        let Self { layout, folders, prepared, proxy_port } = self;
        let folders = [folders, opened].concat();
        let (data_root, scratch) = (prepared.data_root.clone(), prepared.scratch.clone());
        let (home, data) = (Some(prepared.home.as_path()), Some(&prepared.data));
        let mut spec = data_root_fence_of(layout, &folders, data_root, scratch, home, data)?;
        spec.writable_roots.push(prepared.workspace.clone());
        spec.engine_storage.extend_from_slice(&prepared.storage);
        // The programs in there are delivered, and only what works with them is written.
        spec.protected.push(FenceTarget::Subtree(format!(
            "{}/{}",
            prepared.data_root.as_str(),
            relative_path(LayoutKey::Libreoffice)
        )));
        spec.free_places.extend_from_slice(places);
        spec.loopback_egress_proxy_port = *proxy_port;
        let profile = compile_seatbelt_profile(&spec).ok()?;
        let (writable, free) = spec.into_writes();
        Some((profile.text, WriteFence { revision: 0, writable, free }))
    }
}

/// The fence of a running engine, which opens with every folder the user grants while it runs.
pub(super) struct LiveFence {
    inputs: FenceInputs,
    /// Writable roots of the base profile (`opened = &[]`), fixed when this engine starts.
    base_writable: Vec<CanonicalDirectory>,
    /// Held while the engine takes a revision: each holds everything the ones before it opened.
    opened: Mutex<OpenedDirectories>,
}

impl LiveFence {
    /// What its engine may write goes on record before there is one: any of its tools brings something there, and that is
    /// still there when nothing of it is open any more.
    fn new(inputs: FenceInputs, base_writable: Vec<CanonicalDirectory>) -> Self {
        // A folder that is not there now is open again in the next fence that finds it.
        free_places::record(&inputs.layout, inputs.folders.iter().chain(&base_writable));
        Self { inputs, base_writable, opened: Mutex::default() }
    }

    /// The profile a program is started under now.
    pub fn profile(&self) -> Option<String> {
        self.profile_with(&[])
    }

    /// The same with `places` open too, for one command. What is protected stays closed in them.
    fn profile_with(&self, places: &[OpenPlace]) -> Option<String> {
        let opened = lock(&self.opened).directories();
        self.inputs.compile_with(&opened, places).map(|(profile, _)| profile)
    }

    /// The places an installation that writes `writes` needs, `None` when one of them never opens.
    pub fn places_for(&self, writes: &[OpenPlace]) -> Option<Vec<OpenPlace>> {
        places_for(writes, &self.listed()?, &self.inputs.prepared.home)
    }

    /// What is protected now.
    fn listed(&self) -> Option<ProtectedRoots> {
        let Prepared { home, data, data_root, .. } = &self.inputs.prepared;
        protected_in(&self.inputs.layout, data_root, Some(home), Some(data))
    }

    /// The profile of one command that `places` open for, which is on record then. `None` when they do not.
    pub fn opened_for(&self, places: &[OpenPlace]) -> Option<String> {
        let profile = self.profile_with(places)?;
        free_places::open(&self.inputs.layout, places).then_some(profile)
    }

    /// The places that were ever open to an installation.
    pub fn were_open(&self) -> Vec<OpenPlace> {
        free_places::were_open(&self.inputs.layout)
    }

    /// Opens every one of `wanted` by one revision, which `revise` hands to the engine and hears back
    /// about; `in_force` is the fence the engine works under. One that may not be opened keeps the others
    /// closed too: the user agreed to all of them at once. Nothing is sent for folders that are open. A folder that is not
    /// there is made first: nobody in the fence may make what lies on the way to it. All of them are on record before the
    /// engine hears of them, and only one that says it did not open them takes that back.
    pub(super) fn open(
        &self,
        wanted: &[CanonicalDirectory],
        in_force: &Mutex<Option<WriteFence>>,
        revise: impl FnOnce(FenceRevision) -> RevisionDelivery,
    ) -> DirectoryOpened {
        let mut opened = lock(&self.opened);
        let is_made = |directory: &CanonicalDirectory, listed: &ProtectedRoots| {
            listed.is_right_in_home(directory.as_str()) || make_directory(directory)
        };
        if !self.listed().is_some_and(|listed| wanted.iter().all(|directory| is_made(directory, &listed))) {
            return DirectoryOpened::Refused;
        }
        let check = opened.candidate_open(wanted);
        let Some((_, check_writes)) = self.inputs.compile(&check) else { return DirectoryOpened::Refused };
        if !wanted.iter().all(|directory| check_writes.writable.contains(directory)) {
            return DirectoryOpened::Refused;
        }
        let is_base_open = |dir: &CanonicalDirectory| self.base_writable.iter().any(|root| directory_covers(root, dir));
        let pending = match opened.plan_open(wanted, is_base_open, |dir| check_writes.writable.contains(dir)) {
            OpenFencePlan::AlreadyOpen => return DirectoryOpened::Opened,
            OpenFencePlan::Revise(pending) => pending,
        };
        let Some((profile, writes)) = self.inputs.compile(pending.minimal()) else { return DirectoryOpened::Refused };
        if !wanted.iter().all(|directory| writes.writable.iter().any(|root| directory_covers(root, directory))) {
            return DirectoryOpened::Refused;
        }
        // Each attempt has a number of its own, so that a late answer to one says nothing about the next.
        let revision = opened.next_revision();
        // One that is not there now is kept, and open again in the next fence that finds it.
        let granted =
            pending.minimal().iter().filter(|directory| writes.writable.contains(directory)).cloned().collect();
        let held = opened.directories();
        let asked = pending.minimal().iter().chain(&writes.writable);
        free_places::ask_for(&self.inputs.layout, self.base_writable.iter().chain(&held), asked.clone());
        match revise(FenceRevision { revision, profile, granted }) {
            RevisionDelivery::Applied => {
                opened.finish_open(pending, FenceRevisionOutcome::Applied);
                *lock(in_force) = Some(WriteFence { revision, ..writes });
                DirectoryOpened::Opened
            }
            RevisionDelivery::Refused => {
                free_places::refused(&self.inputs.layout, asked);
                opened.finish_open(pending, FenceRevisionOutcome::Refused);
                DirectoryOpened::Refused
            }
            RevisionDelivery::Unanswered | RevisionDelivery::NotDelivered => {
                opened.finish_open(pending, FenceRevisionOutcome::Unconfirmed);
                DirectoryOpened::Unconfirmed
            }
        }
    }

    /// Closes `unwanted` again by pushing a revised fence without them when rolling back an unsaved
    /// persistent grant or unconfirmed open. Directories still held by an earlier grant or startup
    /// rule remain open, and a refused or unanswered revision leaves the directory counted as open.
    fn close(
        &self,
        unwanted: &[CanonicalDirectory],
        in_force: &Mutex<Option<WriteFence>>,
        revise: impl FnOnce(FenceRevision) -> RevisionDelivery,
    ) -> DirectoryOpened {
        let mut opened = lock(&self.opened);
        let current = opened.directories();
        let Some((_, check_writes)) = self.inputs.compile(&current) else {
            return DirectoryOpened::Refused;
        };
        let pending = match opened.plan_close(unwanted, |dir| check_writes.writable.contains(dir)) {
            CloseFencePlan::AlreadyClosed => return DirectoryOpened::Opened,
            CloseFencePlan::Revise(pending) => pending,
        };
        let Some((profile, writes)) = self.inputs.compile(pending.minimal()) else {
            return DirectoryOpened::Refused;
        };
        let revision = opened.next_revision();
        let granted =
            pending.minimal().iter().filter(|directory| writes.writable.contains(directory)).cloned().collect();
        match revise(FenceRevision { revision, profile, granted }) {
            RevisionDelivery::Applied => {
                opened.finish_close(pending, FenceRevisionOutcome::Applied);
                *lock(in_force) = Some(WriteFence { revision, ..writes });
                DirectoryOpened::Opened
            }
            RevisionDelivery::Refused => {
                opened.finish_close(pending, FenceRevisionOutcome::Refused);
                DirectoryOpened::Refused
            }
            RevisionDelivery::Unanswered | RevisionDelivery::NotDelivered => {
                opened.finish_close(pending, FenceRevisionOutcome::Unconfirmed);
                DirectoryOpened::Unconfirmed
            }
        }
    }

    #[cfg(test)]
    pub(super) fn for_test(layout: ResolvedDataLayout, home: PathBuf, workspace: CanonicalDirectory) -> Self {
        let data_root =
            CanonicalDirectory::new(layout.root().to_string_lossy().into_owned()).unwrap_or_else(|_| workspace.clone());
        let prepared = Prepared {
            home,
            data_root: data_root.clone(),
            storage: Vec::new(),
            data: data_root,
            scratch: workspace.clone(),
            workspace,
        };
        let inputs = FenceInputs { layout, folders: Vec::new(), prepared, proxy_port: None };
        let base_writable = inputs.compile(&[]).map_or_else(Vec::new, |(_, writes)| writes.writable);
        Self::new(inputs, base_writable)
    }
}

/// Whether the fence `in_force` has every one of `wanted` open.
fn is_open(wanted: &[CanonicalDirectory], in_force: &Mutex<Option<WriteFence>>) -> bool {
    let is_open = |fence: &WriteFence| {
        wanted.iter().all(|directory| fence.writable.iter().any(|root| directory_covers(root, directory)))
    };
    lock(in_force).as_ref().is_some_and(is_open)
}

/// The models an engine is started with (`codepuppy-applied-catalog.json`). Without a list of the direct
/// providers it takes those it was built with, which are the ones this application comes with.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppliedCatalog<'a, P> {
    generation: u64,
    /// Whose list `platform` is, by the name of their rules.
    account: Option<&'a str>,
    platform: Option<P>,
    #[serde(skip_serializing_if = "Option::is_none")]
    byok: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    byok_source: Option<&'static str>,
}

/// The list of direct providers a fetch kept in `bytes`, when it is newer than the one this application
/// comes with.
fn fetched_providers(bytes: &[u8]) -> Option<Value> {
    let kept = decode_byok_catalog_v2(std::str::from_utf8(bytes).ok()?).ok()?;
    kept.in_place_of(packaged_byok_catalog().as_ref())?;
    serde_json::from_slice(bytes).ok()
}

/// What the installed packages mean for an engine that starts now, as the extension reads the same list.
fn live_packages(layout: &ResolvedDataLayout) -> Result<PublishedList, StartFailure> {
    let counts = read_what_counts(layout.path(LayoutKey::RuntimeSnapshot));
    counts.map_err(|_| StartFailure::clean("package-list-unreadable"))
}

/// The computer-use package that comes with the application is on.
fn has_computer_use(packages: &PublishedList) -> bool {
    let is_connector = |entry: &Value| entry.get("sourceName").is_some_and(|name| name == COMPUTER_USE_CONNECTOR);
    let of_ours = packages.packages.iter().filter(|package| package.provider() == "bundled");
    of_ours.filter(|package| package.id() == COMPUTER_USE_PACKAGE).any(|package| package.live("mcp").any(is_connector))
}

/// The directories one engine works in, as they really are.
#[derive(Clone)]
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
        StartError::PredecessorRunning => PREDECESSOR_RUNNING,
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
    /// Whether the fence of `engine` still has a folder open the user took back.
    fn keeps_a_folder(&self, engine: &KnownEngine) -> bool {
        self.taken_back.load(Ordering::SeqCst) != engine.taken_back
    }

    /// The activator of the installation this application was packaged with. A program that is part of no
    /// application runs the one its data root carries. The switches of the operator come from
    /// `read_variable`.
    pub fn bundled(
        layout: &DataRootLayout,
        roots: &EngineStorageRoots,
        read_variable: impl Fn(&str) -> Option<String>,
        ownership: &RootOwnership,
    ) -> Result<Self, CompositionError> {
        let data = resolve_data_layout(layout)?;
        let mut config = ManagedEngineConfig::bundled(&data).switched_by(read_variable);
        config.install = EngineInstall::of_this_application(&data);
        let own = Self::new(layout, roots, config, ownership)?.asking_the_login_shell();
        let own = own.fetching_with(Arc::new(CurlFileFetcher::default()));
        let docker = DockerPlan::of(&own.home().unwrap_or_default());
        Ok(Self { reach: LocalReach::new(docker), ..own.driving_with(None, Arc::new(show_screen_access)) })
    }

    /// The same, whose connectors run in the containers of the Docker that listens at one of `places`. `opens`
    /// opens it, and says no when that did not begin. Installed are the applications in `folder`. Without this
    /// there are neither, and nothing opens one.
    #[must_use]
    pub fn containing_with(
        self,
        places: Vec<PathBuf>,
        opens: Box<dyn Fn() -> bool + Send + Sync>,
        folder: PathBuf,
    ) -> Self {
        Self { reach: LocalReach::new(DockerPlan::at(places, opens, folder)), ..self }
    }

    /// The same for a user who has in a chat what they have in a terminal: their login shell is asked for it
    /// before the first engine of this process starts.
    pub fn asking_the_login_shell(self) -> Self {
        Self { asks_login_shell: true, ..self }
    }

    /// The same on a computer whose Homebrew is in one of `prefixes`.
    pub fn with_homebrew(self, prefixes: Vec<PathBuf>) -> Self {
        Self { homebrew: prefixes, ..self }
    }

    /// The same, which shows the user by `shows` what its computer driver may do only once they switched it on.
    /// `program` takes the place of the driver of the installation. Without this the user is shown nothing.
    #[must_use]
    pub fn driving_with(self, program: Option<PathBuf>, shows: ShowsAccess) -> Self {
        let computer = Self::computer(&self.config, &self.layout, program, Some(shows));
        Self { computer, ..self }
    }

    fn computer(
        config: &ManagedEngineConfig,
        layout: &ResolvedDataLayout,
        program: Option<PathBuf>,
        shows: Option<ShowsAccess>,
    ) -> Arc<ComputerDriver> {
        // Beside what the engine and its connectors keep, which run in the fence.
        let keeps = layout.path(LayoutKey::Runtimes).join(COMPUTER_DRIVER);
        let resources = config.install.services().map(|own| own.resources.to_owned());
        let mut plan = DriverPlan::of(resources.unwrap_or_default(), keeps, config.home.clone());
        plan.program = program.unwrap_or(plan.program);
        let layout = layout.clone();
        ComputerDriver::new(
            plan,
            move || live_packages(&layout).is_ok_and(|packages| has_computer_use(&packages)),
            shows,
        )
    }

    /// The same, which has the pinned files its connectors need fetched by `fetcher`. Without one only those that
    /// are there already count.
    #[must_use]
    pub fn fetching_with(self, fetcher: Arc<dyn FileFetchPort>) -> Self {
        let files = Self::files(&self.config.install, &self.layout, Some(fetcher));
        Self { files, ..self }
    }

    fn files(
        install: &EngineInstall,
        layout: &ResolvedDataLayout,
        fetcher: Option<Arc<dyn FileFetchPort>>,
    ) -> Arc<PinnedFiles> {
        Arc::new(PinnedFiles::new(install.entry.with_file_name(PINNED_FILES_MANIFEST), layout, fetcher))
    }

    /// The activator of an explicitly configured installation, and of no other. Only the one process of
    /// the data root starts engines on it, which `ownership` proves.
    pub fn new(
        layout: &DataRootLayout,
        roots: &EngineStorageRoots,
        config: ManagedEngineConfig,
        ownership: &RootOwnership,
    ) -> Result<Self, CompositionError> {
        owned(layout, ownership)?;
        let layout = resolve_data_layout(layout)?;
        let credentials = CredentialSources {
            secrets: layout.path(LayoutKey::Secrets).to_path_buf(),
            account: OnceLock::new(),
            connectors: OnceLock::new(),
        };
        let clock: Arc<dyn ClockPort> = Arc::new(SystemClock::new());
        let desk = Arc::new(EngineDesk {
            ownership: ownership.clone(),
            watcher: Mutex::default(),
            answers: OnceLock::new(),
            credentials: Arc::new(credentials),
            diagnostics: OnceLock::new(),
            clock: Arc::clone(&clock),
            engines: Mutex::default(),
            ending: Arc::default(),
            changes: AtomicU64::default(),
            code_changes: Mutex::default(),
        });
        let supervisor = ManagedEngineSupervisor::new(
            Arc::new(EngineConnections::new()),
            Arc::clone(&desk) as Arc<dyn SidecarHost>,
            Arc::clone(&clock),
        );
        Ok(Self {
            supervisor,
            desk,
            storage: resolve_engine_storage(&layout, roots, None)?,
            chats: database_of(&layout, roots)?,
            policy: PolicyJsonStores::new(&layout, Arc::new(PlatformWriteHardening)),
            projects: ProjectsFileStore::new(&layout, Arc::new(PlatformWriteHardening)),
            user_config: EngineConfigFiles::new(&layout, Arc::new(PlatformWriteHardening))?,
            instructions: PerceptionFiles::new(&layout, Arc::new(PlatformWriteHardening))?,
            files: Self::files(&config.install, &layout, None),
            computer: Self::computer(&config, &layout, None, None),
            reach: LocalReach::new(DockerPlan::at(Vec::new(), Box::new(|| false), PathBuf::new())),
            documents: Arc::default(),
            page_drawer: Arc::default(),
            layout,
            config,
            homebrew: HOMEBREW.map(PathBuf::from).to_vec(),
            asks_login_shell: false,
            egress: OnceLock::new(),
            crew: OnceLock::new(),
            clock,
            next: AtomicU64::new(0),
            taken_back: AtomicU64::new(0),
            running: Mutex::new(HashMap::new()),
        })
    }

    /// The process of the engine that serves `purpose`, while it is not confirmed gone.
    pub fn process(&self, purpose: EnginePurpose) -> Option<ManagedEngineProcess> {
        self.supervisor.process(purpose).filter(|process| process.state() != RuntimeState::Dormant)
    }

    /// The engine that runs as `instance`.
    fn known(&self, instance: EngineInstanceId) -> Option<Arc<KnownEngine>> {
        lock(&self.running).get(&instance).map(|engine| Arc::clone(&engine.known))
    }

    /// The installation a start of now uses.
    fn installed(&self) -> Result<&EngineInstall, StartFailure> {
        let install = &self.config.install;
        install.missing().map_or(Ok(install), |missing| Err(StartFailure::clean(missing.code())))
    }

    /// The home of the user its engines work for.
    fn home(&self) -> Option<PathBuf> {
        self.config.home.clone().or_else(|| user_home().ok())
    }

    fn prepare(&self) -> Result<Prepared, StartFailure> {
        let home = self.home().ok_or_else(|| StartFailure::clean("engine-home-unknown"))?;
        prepare_channel_root(self.layout.layout()).map_err(|_| StartFailure::clean("engine-data-root-refused"))?;
        let directory = |path: &Path| {
            prepare_engine_directory(path).map_err(|_| StartFailure::clean("engine-directory-unavailable"))
        };
        let storage = &self.storage;
        for own in [&storage.data, &storage.cache, &storage.state, &storage.config] {
            directory(own)?;
        }
        // What runs in the fence may have put a link there, which is not followed.
        let data_root = directory(self.layout.root())?;
        let own = [LayoutKey::ConnectorRuntime, LayoutKey::DocumentRuntime].map(|key| {
            let folder = own_folder(&data_root, relative_path(key));
            folder.ok_or_else(|| StartFailure::clean("engine-directory-unavailable"))
        });
        let homes = [&storage.data_home, &storage.cache_home, &storage.state_home];
        Ok(Prepared {
            data_root,
            data: directory(&storage.data)?,
            storage: homes.into_iter().map(|home| directory(home)).chain(own).collect::<Result<_, _>>()?,
            scratch: directory(self.layout.path(LayoutKey::EngineScratchCwd))?,
            workspace: directory(&home.join(USER_WORKSPACE))?,
            home,
        })
    }

    /// Writes the instruction files an engine reads first. It cannot write them itself, so one without
    /// them would not know what it runs in.
    fn write_instructions(&self, capabilities: SessionCapabilities) -> Result<(), StartFailure> {
        let unwritten = || StartFailure::clean("engine-instructions-unwritable");
        let plan = plan_instructions(capabilities).map_err(|_| unwritten())?;
        self.instructions.materialize(&plan, None).map(drop).map_err(|_| unwritten())
    }

    /// Hands the user's own configuration to the engine, which reads a copy of it: with the skills and the
    /// commands the application comes with and the skills in `installed` below it, and `builtin` above it,
    /// which is what the user decided on the pages. One that is broken leaves what the last one that was not
    /// said.
    fn hand_over_user_config(
        &self,
        installed: BTreeSet<String>,
        builtin: Map<String, Value>,
    ) -> Result<HandOver, StartFailure> {
        let factory = self.config.install.factory_skills().iter().map(|skills| text(skills)).collect::<Vec<_>>();
        let factory = factory.into_iter().collect::<Result<Vec<_>, _>>()?;
        let skills: Vec<_> = factory.into_iter().chain(installed).chain([PROJECT_SKILLS.to_owned()]).collect();
        let commands = Value::Object(factory_commands());
        let below = [(String::from("skills"), Value::from(skills)), (String::from("commands"), commands)];
        let layers = ConfigLayers { below: below.into_iter().collect(), above: builtin };
        match project_user_engine_config(&self.user_config, Some(&layers)).outcome {
            ProjectionOutcome::WriteFailed(_) => Err(StartFailure::clean("engine-config-unwritable")),
            ProjectionOutcome::Written => Ok(HandOver::Changed),
            ProjectionOutcome::Unchanged | ProjectionOutcome::KeptLastGood { .. } => Ok(HandOver::Same),
        }
    }

    /// The same with what is installed now. While nobody can say what that is, the engine keeps what it has.
    fn hand_over_packages(&self, builtin: Map<String, Value>) -> Result<HandOver, StartFailure> {
        self.hand_over_user_config(live_packages(&self.layout)?.skill_folders(), builtin)
    }

    /// Has `engine` load its configuration again for `change`, once that was `handed` over. When it was not, the
    /// engine would take up the one it has and call that a success.
    fn have_loaded(&self, engine: &KnownEngine, change: u64, handed: &Result<HandOver, StartFailure>) {
        match handed {
            Ok(_) => {
                if let Some((process, _)) = engine.running.get() {
                    let tell = |revision, ways| drop(process.notify(&HostNotice::ConnectorWays { revision, ways }));
                    engine.launches.ways_to(|| self.connector_addresses(), tell);
                }
                engine.load_packages(change);
            }
            Err(_) => self.desk.not_loaded(engine, change),
        }
    }

    /// Where the connectors are reached that are on in the configuration the engines read.
    fn connector_addresses(&self) -> Option<BTreeMap<String, WrittenAddress>> {
        let Ok(RawReadOutcome::Bytes(read)) = read_raw(self.user_config.last_good_path()) else { return None };
        connector_addresses(std::str::from_utf8(&read).ok()?).ok()
    }

    /// Writes the platform's models and the direct providers as the engine of `generation` gets to know them.
    /// An engine reads them as it starts, from a copy of its own: the kept lists may be replaced by a fetch
    /// meanwhile (`pinAppliedCatalog` of `codepuppy-live-allowlist.ts`). Without a catalog of `account` it knows none
    /// of the platform's. A list that is there and cannot be read is the one the engine before had for `account`.
    fn pin_catalog(&self, generation: EngineGeneration, account: &AccountPartition) -> Result<(), StartFailure> {
        let (path, hardening) = (self.layout.path(LayoutKey::AppliedCatalog), &PlatformWriteHardening);
        let unwritten = || StartFailure::clean("engine-catalog-unwritable");
        let before = |list: &str| match read_raw(path) {
            Ok(RawReadOutcome::Bytes(bytes)) => {
                Some(serde_json::from_slice::<Value>(&bytes).ok()?.get_mut(list)?.take())
            }
            Ok(RawReadOutcome::Missing) | Err(_) => None,
        };
        let account = (*account != AccountPartition::Anonymous).then(|| account.key());
        let kept = self.layout.path(LayoutKey::LiveModels);
        let platform = match read_raw(kept) {
            Ok(RawReadOutcome::Bytes(bytes)) => {
                // It is written once, when it was fetched.
                let written = kept.metadata().and_then(|file| file.modified()).ok();
                let fetched =
                    written.and_then(|at| i64::try_from(at.duration_since(UNIX_EPOCH).ok()?.as_millis()).ok());
                let fetched = format_iso_utc(UtcTimestamp::from_epoch_millis(fetched.unwrap_or_default()));
                let catalog = KeptOffer::read(&bytes).and_then(|kept| kept.seen_by(account));
                let applied = catalog.map(|catalog| serde_json::to_value(applied_platform_catalog(&catalog, &fetched)));
                applied.transpose().map_err(|_| unwritten())?
            }
            Ok(RawReadOutcome::Missing) => None,
            Err(_) => before("account").filter(|of| of.as_str() == account).and_then(|_| before("platform")),
        };
        let byok = match read_raw(self.layout.path(LayoutKey::ByokCatalog)) {
            Ok(RawReadOutcome::Bytes(bytes)) => fetched_providers(&bytes),
            Ok(RawReadOutcome::Missing) => None,
            // The application may come with a newer one by now.
            Err(_) => before("byok").and_then(|had| fetched_providers(had.to_string().as_bytes())),
        };
        let byok_source = byok.is_some().then_some("remote");
        let applied =
            serde_json::to_vec(&AppliedCatalog { generation: generation.get(), account, platform, byok, byok_source });
        write_durable(path, &applied.map_err(|_| unwritten())?, Confidentiality::Ordinary, hardening)
            .map_err(|_| unwritten())
    }

    fn bootstrap(
        &self,
        start: &EngineStart,
        install: &EngineInstall,
        prepared: &Prepared,
        proxy_port: Option<u16>,
        models: &ModelAccess,
        account: &AccountPartition,
    ) -> Result<BootstrapInput, StartFailure> {
        let at = |key| text(self.layout.path(key));
        let ext = install.ext_plugin.as_ref().map(|ext| -> Result<ExtPluginPaths, StartFailure> {
            Ok(ExtPluginPaths { plugin: text(ext)?, bundled_manifest: text(&ext.join("bundled-tools.json"))? })
        });
        Ok(BootstrapInput {
            purpose: start.purpose,
            paths: BootstrapPaths {
                user_data: text(self.layout.root())?,
                // The extension takes a data root only under the name it really has.
                global_root: prepared.data_root.as_str().to_owned(),
                runtime_snapshot: Some(at(LayoutKey::RuntimeSnapshot)?),
                user_config: Some(at(LayoutKey::Config)?),
                initial_directory: prepared.workspace.as_str().to_owned(),
                engine_storage: self.storage.clone(),
                standalone_config_directory: text(&prepared.home.join(STANDALONE_CONFIG))?,
                ext: ext.transpose()?,
                office_mcp_manifest: text(&install.office_manifest)?,
            },
            registry_channel: None,
            filewatcher: true,
            platform: PlatformBootstrap {
                credential_file: self
                    .desk
                    .credentials
                    .path(PLATFORM_CREDENTIAL)
                    .ok_or_else(|| StartFailure::clean("engine-path-not-unicode"))?,
                model_proxy_base_url: models.platform.as_ref().map(|platform| platform.base_url.to_string()),
                direct_model_proxy_base_url: None,
                route_file: None,
                default_model_override: None,
            },
            web_search_kill_switch: false,
            factory_skill_dirs: install.factory_skills().iter().map(|skills| text(skills)).collect::<Result<_, _>>()?,
            policy_account: (*account != AccountPartition::Anonymous).then(|| account.key().to_owned()),
            permission_ask_timeout_ms: None,
            egress_proxy_port: proxy_port,
            switches: BootstrapSwitches::default(),
            // The supervisor's own to fill in.
            sidecar_generation: None,
            model_timeouts: None,
            memory_inject_disabled: self.config.memory_inject_disabled,
            // Said once it is known what the installation carries.
            launchers: None,
            documents: None,
        })
    }

    /// Everything the engine for `start` is started with. The engine never runs without its fence
    /// where there is one, and is told of the same proxy port that fence lets it reach.
    pub fn spec(&self, start: &EngineStart) -> Result<ManagedEngineSpec, StartFailure> {
        self.plan(start).map(|plan| plan.spec)
    }

    /// What the engine of `epoch` calls models with. An engine is never started for an account that
    /// is no longer the current one, or without an account port wired.
    fn models_of(&self, epoch: AccountEpoch) -> Result<ModelAccess, StartFailure> {
        self.desk.credentials.models(epoch)?.ok_or_else(|| StartFailure::clean("engine-account-changed"))
    }

    fn plan(&self, start: &EngineStart) -> Result<Plan, StartFailure> {
        let install = self.installed()?;
        let prepared = self.prepare()?;
        let way_out = match self.egress.get() {
            Some(egress) => egress.way_out(start)?,
            None => None,
        };
        let proxy_port = way_out.as_ref().map(|way_out| way_out.port);
        let sources = &self.desk.credentials;
        // Before the folders: one that is taken back from here on ends this engine too.
        let taken_back = self.taken_back.load(Ordering::SeqCst);
        // The fence and the rules are one account's, also when a sign-in is restored meanwhile.
        let account = sources.policy_account(start.account_epoch)?;
        let fence = (host_target() == HostTarget::MacOs).then(|| FenceInputs {
            layout: self.layout.clone(),
            folders: [self.policy.folders_of(&account), self.projects.folders()].concat(),
            prepared: prepared.clone(),
            proxy_port,
        });
        let refused = || StartFailure::clean("engine-fence-refused");
        let fence_runtime = match &fence {
            Some(_) => Some(FenceRuntime::new(&text(&install.fence_addon)?, BTreeMap::new()).map_err(|_| refused())?),
            None => None,
        };
        let compiled = fence.as_ref().map(|inputs| inputs.compile(&[]).ok_or_else(refused)).transpose()?;
        let (seatbelt_profile, writes) = compiled.unzip();
        let fence = fence.map(|inputs| {
            let base_writable = writes.as_ref().map_or_else(Vec::new, |writes| writes.writable.clone());
            Arc::new(LiveFence::new(inputs, base_writable))
        });
        // Before anything below is made of the variables of the user. It is held by the fence of the engine and
        // leaves as that does.
        if let Some(shell) = LoginShell::of_the_user(&prepared.home).filter(|_| self.asks_login_shell) {
            let leaves = way_out.as_ref().map(|way_out| (way_out.port, &way_out.credential));
            let shell = match &seatbelt_profile {
                Some(profile) => shell.fenced(profile, leaves),
                None => shell,
            };
            login_shell::ask(&self.layout, shell, || !start.cancel.is_cancelled(), self.crew());
        }
        let mut models = self.models_of(start.account_epoch)?;
        // One that starts without a good credential is replaced once there is one.
        models.platform.take_if(|platform| platform.credential.is_none());
        let provider_keys = told_apart(&models);
        // Without a fence every tool writes where it always did.
        let tools = fence.as_ref().map(|_| tool_variables(&prepared.data_root, &prepared.home)).unwrap_or_default();
        let tools = tools.into_iter().chain(program_folders(&self.layout)).collect();
        let tools = PackageManagerEnvironment::new(tools).map_err(|_| refused())?;
        let mut bootstrap = self.bootstrap(start, install, &prepared, proxy_port, &models, &account)?;
        let services = install.services();
        let services =
            services.and_then(|own| Services::of(own, &self.files, &prepared.data_root, &prepared.home, tools.clone()));
        let documents = services.as_ref().and_then(|services| {
            let kit = DocumentKit::of(services, &self.files, &prepared.data_root, &prepared.home)?;
            let (in_use, drawer) = (Arc::clone(&self.documents), Arc::clone(&self.page_drawer));
            Some(Arc::new(Documents::new(kit, account.clone(), start.generation, in_use, drawer)))
        });
        bootstrap.documents = documents.as_ref().map(|documents| documents.bootstrap());
        let fence_of = ProxyFence { account_epoch: start.account_epoch, engine_generation: start.generation };
        let proxied = self.egress.get().zip(proxy_port).map(|(egress, port)| Proxied {
            proxy: Arc::clone(egress.proxy()),
            port,
            fence: fence_of,
        });
        let launches = Arc::new(Launches::new(
            Arc::clone(&self.files),
            services,
            prepared.home.clone(),
            proxied,
            Arc::clone(&self.computer),
            Arc::clone(&self.reach),
        ));
        bootstrap.launchers = launches.launchers().cloned();
        // Without those of the connectors it starts all the same: a chat needs none of them, and they
        // follow as soon as they can be told.
        let connectors = sources.connectors(start.account_epoch);
        let whole = connectors.is_ok();
        let table = sources.table(models, connectors.unwrap_or_default());
        let (credentials, mut given) = table.ok_or_else(|| StartFailure::clean("engine-credentials-refused"))?;
        if !whole {
            (given.connectors, given.table) = (None, None);
        }
        let mut known = KnownEngine {
            generation: start.generation,
            account_epoch: start.account_epoch,
            policy_account: account,
            taken_back,
            launches,
            documents,
            tool_policy: Path::new(prepared.data.as_str()).join(TOOL_POLICY_FOLDER),
            fence: Mutex::new(writes),
            sessions: Mutex::default(),
            work: Mutex::default(),
            egress: self.egress.get().and_then(|egress| egress.desk()),
            opened: Mutex::default(),
            languages: Mutex::default(),
            openings: Mutex::default(),
            unattended: Mutex::default(),
            endpoint: given.platform.clone(),
            provider_keys,
            handed: Mutex::new(Handed { loads: given.connectors, last: given, revision: 0, receipt: None }),
            variables: Variables::new(),
            packages: None,
            running: OnceLock::new(),
            recovering: AtomicBool::new(false),
            loaded: AtomicU64::default(),
            told: Mutex::default(),
            endpoints: FileMark::of(self.layout.path(LayoutKey::CustomProviders)),
            waits_for_another: AtomicBool::new(false),
            failed_to_load: AtomicBool::new(false),
            gone: AtomicBool::new(false),
            put_away: Mutex::default(),
        };
        let spec = ManagedEngineSpec {
            runtime: install.runtime.clone(),
            entry: install.entry.clone(),
            root_mark: self.desk.ownership.mark(),
            working_directory: prepared.scratch.as_str().into(),
            generation: start.generation,
            account_epoch: start.account_epoch,
            bootstrap,
            egress_credential: way_out.map(|way_out| way_out.credential),
            package_manager_environment: tools,
            // They are known once its configuration is handed over.
            connector_ways: ConnectorWays::default(),
            credentials,
            fence_required: true,
            seatbelt_profile,
            fence_runtime,
            default_directory: Some(prepared.workspace),
            timeouts: ClientTimeouts::DEFAULT,
            limits: self.config.limits,
            home: prepared.home,
        };
        let OutsideVariables { of_the_engine, of_the_user } = outside_variables(&spec);
        known.variables.clone_from(&of_the_engine);
        if let (Some(fence), Some(port), Some(egress)) = (&fence, proxy_port, self.egress.get()) {
            let launches = Arc::clone(&known.launches);
            // Without a service of their own the package managers stay in the fence, and the engine starts all the same.
            let opened = egress.package_managers().open(PackageManagerSetup {
                helper: helper_beside(&install.fence_addon),
                port,
                installations: self.homebrew.iter().filter_map(|at| HomebrewInstallation::read(at)).collect(),
                variables: of_the_engine,
                own_variables: of_the_user,
                user_proxy,
                addons: Arc::new(move || launches.addon_runners()),
            });
            let extensions = ExtensionRuntimeSnapshotStore::new(&self.layout, Arc::new(PlatformWriteHardening));
            let whose = (self.layout.clone(), known.policy_account.clone());
            known.packages =
                opened.ok().map(|opened| PackageCommands::new(opened, extensions, Arc::clone(fence), whose));
        }
        Ok(Plan { spec, known, fence })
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
                    if let Some(answers) = self.desk.answers.get() {
                        answers.cancel_engine_cloud_calls(start.generation);
                    }
                    self.supervisor.stop_generation(start.purpose, start.generation, self.config.limits.drain);
                }
                thread::sleep(CANCEL_POLL);
            }
            starting.join()
        });
        let code = match ended {
            Ok(Ok(started)) => return Ok(started),
            Ok(Err(failure)) => {
                // One nobody waits for any more was to end.
                let reason = broken_by(&failure.cause).filter(|_| !start.cancel.is_cancelled());
                if let Some(reason) = reason {
                    self.desk.start_broke(start.generation, reason);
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
    known: Arc<KnownEngine>,
    credentials: Arc<CredentialSources>,
    fence: Option<Arc<LiveFence>>,
    events: EngineEventStream,
    /// On `clock`, the supervisor's own.
    http_ready_at: MonotonicInstant,
    /// `None` when it was not given the extension, without which its sidecar does not report ready.
    extension_ready_at: Option<MonotonicInstant>,
    clock: Arc<dyn ClockPort>,
}

impl EngineLivePort for LiveConnection {
    fn next_notification(&self) -> Option<EngineLiveNotification> {
        while let Some(opened) = lock(&self.known.opened).pop_front() {
            // One this host has no name for is none of its folders.
            if let Ok(directory) = self.connection.directories().to_host(&opened) {
                return Some(EngineLiveNotification::FolderReady { directory });
            }
        }
        let said = self.events.recv_timeout(Duration::ZERO)?;
        self.known.follow_turns(&said);
        Some(said)
    }

    fn history(&self, session: &SessionId) -> Result<HistorySnapshot, EngineReadError> {
        let history = self.connection.fetch_history_snapshot(session)?;
        if matches!(history.execution, HistoryExecution::Idle | HistoryExecution::CutOff) {
            // Its end may be among the events that were missed.
            self.known.turn_ended(session);
        }
        Ok(history)
    }

    fn pending_approvals(&self, session: &SessionId) -> Result<Vec<EngineApproval>, EngineReadError> {
        self.connection.fetch_pending_approvals(session)
    }

    fn chats(&self) -> Result<ChatListing, EngineReadError> {
        self.connection.list_chats()
    }

    fn turn_changes(&self, session: &SessionId) -> Result<TurnPatches, EngineReadError> {
        self.connection.turn_changes(session)
    }

    fn tool_writes(&self, session: &SessionId) -> Result<ChatWrites, EngineReadError> {
        self.connection.tool_writes(session)
    }

    fn elicitations(&self, directory: &CanonicalDirectory) -> Result<Vec<EngineElicitation>, EngineReadError> {
        self.connection.fetch_pending_elicitations(directory)
    }

    fn folder_viewed(&self, directory: &CanonicalDirectory) -> bool {
        self.connection.folder_viewed(directory).is_ok()
    }

    fn connection(&self) -> Option<&EngineConnectionHandle> {
        Some(&self.connection)
    }

    fn session_lines(&self, asked: &BTreeSet<SessionId>) -> Result<Vec<SessionLine>, EngineReadError> {
        self.connection.session_lines(asked)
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
        // Before the engine hears of it: from then on none of them leaves the fence.
        let ids = sessions.iter().filter_map(|session| SessionId::new(session.session_id.as_str()).ok());
        let ids: BTreeSet<_> = ids.collect();
        lock(&self.known.sessions).set_unattended(ids.iter().cloned());
        self.known.vouch();
        let published = self.process.publish_unattended(sessions);
        if published.is_ok() {
            *lock(&self.known.unattended) = ids;
        }
        published.map_or(UnattendedDelivery::NotDelivered, |published| published.wait(limit))
    }

    fn open_directories(&self, directories: &[CanonicalDirectory], limit: Duration) -> DirectoryOpened {
        let Some(fence) = &self.fence else { return DirectoryOpened::NoFence };
        fence.open(directories, &self.known.fence, |revision| {
            self.process.revise_fence(revision).map_or(RevisionDelivery::NotDelivered, |pushed| pushed.wait(limit))
        })
    }

    fn open_directory(&self, directory: &CanonicalDirectory, limit: Duration) -> DirectoryOpened {
        self.open_directories(std::slice::from_ref(directory), limit)
    }

    fn close_directories(&self, directories: &[CanonicalDirectory], limit: Duration) -> DirectoryOpened {
        let Some(fence) = &self.fence else { return DirectoryOpened::NoFence };
        fence.close(directories, &self.known.fence, |revision| {
            self.process.revise_fence(revision).map_or(RevisionDelivery::NotDelivered, |pushed| pushed.wait(limit))
        })
    }

    fn open_project(&self, project: &CanonicalDirectory, limit: Duration) {
        // The extension is what changes the fence of an engine that runs.
        if self.extension_active() && !is_open(std::slice::from_ref(project), &self.known.fence) {
            self.open_directory(project, limit);
        }
    }

    fn destinations(&self, asked: &EngineApproval, cwd: &CanonicalDirectory) -> Vec<Destination> {
        self.known.packages.as_ref().map(|packages| packages.destinations(asked, cwd)).unwrap_or_default()
    }

    fn allowed_for_good(&self, grant: &AllowedInstallGrant<'_>) {
        if let Some(packages) = &self.known.packages {
            packages.allowed_for_good(grant);
        }
    }

    fn push_credentials(&self, limit: Duration) -> RevisionDelivery {
        self.known.push(&self.credentials).map_or(RevisionDelivery::NotDelivered, |pushed| pushed.wait(limit))
    }

    fn package_file_opened(&self, open: PackageLanguageOpen) -> bool {
        self.process.notify(&HostNotice::PackageLanguageOpen(open)).is_ok()
    }

    fn openings(&self, folder: &CanonicalDirectory) -> u32 {
        let named = self.connection.directories().to_engine(folder);
        named.ok().and_then(|named| lock(&self.known.openings).get(&named).copied()).unwrap_or_default()
    }

    fn is_told_unattended(&self, session: &SessionId) -> bool {
        lock(&self.known.unattended).contains(session)
    }

    fn gives_task(&self, back: &RunReturn) -> bool {
        let Ok(directory) = self.connection.directories().to_engine(&back.folder) else { return false };
        let run = CloudRunReady {
            dir: format!("{directory}/{}", back.saved_in().join("/")),
            directory,
            session_id: back.session.as_str().to_owned(),
            run_id: back.job.as_str().to_owned(),
            files: back.files.clone(),
        };
        self.process.notify(&HostNotice::CloudRunReady(run)).is_ok()
    }
}

/// Sends the prompts of the user, those that waited included, and what else brings a chat on, and knows by the time the
/// engine has it whether the chat works outside the fence. An engine that took the place of another one was told
/// nothing of that yet.
struct WatchedPrompts {
    connection: Arc<EngineConnectionHandle>,
    known: Arc<KnownEngine>,
}

impl WatchedPrompts {
    /// Has `send` have `message` go out in `session`, in `tier` (from the submission, when known) and for
    /// `agent` to work on. No turn comes of it when its answer `is_refused`.
    fn watch<T>(
        &self,
        session: &SessionId,
        tier: Option<PermissionTier>,
        agent: Option<&str>,
        message: Option<&MessageId>,
        send: impl FnOnce() -> T,
        is_refused: impl FnOnce(&T) -> bool,
    ) -> T {
        let (_, checkpoint) = lock(&self.known.sessions).prompted_with_checkpoint(session, tier, agent, message);
        self.known.vouch();
        let sent = send();
        if is_refused(&sent) {
            lock(&self.known.sessions).rollback_prompt(checkpoint);
            self.known.vouch();
        }
        sent
    }

    /// Has `send` send `submission`, whose message is called `message` there.
    fn watch_prompt(
        &self,
        submission: &PromptSubmissionSnapshot,
        message: Option<&MessageId>,
        send: impl FnOnce() -> PromptAdmission,
    ) -> PromptAdmission {
        let Some(session) = &submission.session_id else { return send() };
        self.watch(session, submission.tier, submission.agent.as_deref(), message, send, |sent| {
            matches!(sent, PromptAdmission::Rejected { failure: SendFailure::Definite { .. } })
        })
    }
}

impl EngineControlPort for WatchedPrompts {
    fn control(&self, request: &EngineControl) -> Result<(), ControlFailure> {
        let control = || self.connection.control(request);
        let (session, tier, message) = match request {
            // What waits has the name of the message it becomes.
            EngineControl::SendNow(SendNow { session, item, tier: Some(tier), .. }) => {
                (session, tier, MessageId::new(item.as_str()).ok())
            }
            // The engine names what it sums up.
            EngineControl::Compact { session, tier: Some(tier), .. } => (session, tier, None),
            _ => return control(),
        };
        self.watch(session, Some(*tier), tier.agent_name(), message.as_ref(), control, |sent| {
            matches!(sent, Err(ControlFailure::Refused | ControlFailure::Busy | ControlFailure::EngineOffline))
        })
    }

    fn settle_elicitation(&self, reply: &ElicitationReply) -> Result<(), ControlFailure> {
        self.connection.settle_elicitation(reply)
    }
}

impl PromptTransportPort for WatchedPrompts {
    fn submit(&self, submission: &PromptSubmissionSnapshot) -> PromptAdmission {
        self.watch_prompt(submission, Some(&submission.message_id), || self.connection.submit(submission))
    }

    fn called(
        &self,
        directory: &CanonicalDirectory,
        name: &str,
        picked: Option<CallKind>,
    ) -> Result<Option<CallKind>, CallsUnread> {
        self.connection.called(directory, name, picked)
    }

    fn call(&self, submission: &PromptSubmissionSnapshot, call: &SlashCall<'_>) -> PromptAdmission {
        // The engine names what a command makes.
        let message = (call.kind != CallKind::Command).then_some(&submission.message_id);
        self.watch_prompt(submission, message, || self.connection.call(submission, call))
    }
}

impl PromptReconcilePort for WatchedPrompts {
    fn probe_admitted(&self, session: &SessionId, message: &MessageId) -> ReconcileOutcome {
        self.connection.probe_admitted(session, message)
    }

    fn probe_queued(&self, session: &SessionId, message: &MessageId) -> codepuppy_session::QueuedProbe {
        self.connection.probe_queued(session, message)
    }

    fn in_queue(&self, session: &SessionId) -> Option<Vec<WaitsThere>> {
        self.connection.in_queue(session)
    }

    fn before_command(&self, submission: &PromptSubmissionSnapshot, name: &str) -> Option<SentCommand> {
        self.connection.before_command(submission, name)
    }

    fn probe_command(&self, submission: &PromptSubmissionSnapshot, sent: &SentCommand) -> ReconcileOutcome {
        self.connection.probe_command(submission, sent)
    }
}

impl ManagedEngineActivator {
    /// Has the containers of a run that crashed taken away while `engine` starts. Docker is not asked by an app that
    /// has nothing in it.
    fn clean_up_beside(&self, engine: &Arc<KnownEngine>) {
        if self.desk.answers.get().is_some_and(SidecarAnswers::has_a_contained_connector) {
            let engine = Arc::clone(engine);
            // Where nobody can now, it is done as soon as Docker is asked for something.
            self.crew().begin(move || engine.launches.clean_up(&|place| engine.reaches(place)), |_| ());
        }
    }

    /// That of the host, or one of its own where a start has none.
    fn crew(&self) -> &Crew {
        self.crew.get_or_init(host_crew)
    }

    fn is_host_wiring_complete(&self) -> bool {
        self.egress.get().is_some()
            && self.desk.credentials.account.get().is_some()
            && self.desk.credentials.connectors.get().is_some()
            && self.desk.answers.get().is_some()
            && self.desk.diagnostics.get().is_some()
            && lock(&self.desk.watcher).is_some()
    }

    /// Standalone signed-out start used exclusively by `--engine-smoke` (`bootstrap::engine_smoke`),
    /// which exercises the bundled installation, bootstrap and fence without composing a desktop host.
    pub fn activate_for_smoke(&self, start: &EngineStart) -> Result<(EngineInstanceId, PathBuf), StartFailure> {
        let _ = self.desk.credentials.account.set(Arc::new(AccountLink::default()));
        let entry = self.spec(start)?.entry;
        let ports = self.start_configured_engine(start)?;
        Ok((ports.instance, entry))
    }

    fn start_configured_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
        let changes = self.desk.changes.load(Ordering::SeqCst);
        // The first start may come before the host needed its packages, and this one needs their credentials.
        let builtin = self.desk.builtin_config();
        self.desk.tell_nothing_installed();
        // It starts beside what is still there of those before it, which is told so once more.
        self.desk.ending.tell_aside();
        if self.desk.ownership.end_left_behind(self.config.limits.drain) != EndState::Ended {
            return Err(StartFailure::clean(failure_code(&StartError::PredecessorRunning)));
        }
        let Plan { mut spec, mut known, fence } = self.plan(start)?;
        known.loaded = AtomicU64::new(changes);
        let listed = live_packages(&self.layout);
        let is_unlisted = listed.is_err();
        let packages = listed.unwrap_or_default();
        self.hand_over_user_config(packages.skill_folders(), builtin)?;
        known.launches.ways_to(|| self.connector_addresses(), |_, ways| spec.connector_ways = ways);
        self.write_instructions(SessionCapabilities {
            web_search_killed: spec.bootstrap.web_search_kill_switch,
            cloud_ready: self.desk.cloud_ready(&known.asking()),
            computer_use: has_computer_use(&packages),
        })?;
        self.pin_catalog(start.generation, &known.policy_account)?;
        let copied = self.chats.back_up_before_change(&self.config.install.migrations(), self.clock.now_utc());
        copied.map_err(|_| StartFailure::clean(CHATS_NOT_COPIED))?;
        rotate_engine_log(&engine_logs(&self.storage), self.clock.now_utc());
        // Preparing it took a while.
        self.models_of(start.account_epoch)?;
        // It asks its host while it starts already.
        let known = Arc::new(known);
        lock(&self.desk.engines).insert(start.generation, Arc::clone(&known));
        self.clean_up_beside(&known);
        let started = self.start_unless_cancelled(&spec, start);
        let StartedEngine { process, connection, events, http_ready_at, extension_ready_at, .. } = started
            .inspect_err(|_| {
                let _ = self.desk.forget(&known, Instant::now());
                self.desk.tell_loaded();
            })?;
        // From here on the host answers for its sessions, and its extension may ask about them.
        known.running.set((process.clone(), connection.clone())).ok();
        if let Some(documents) = &known.documents {
            let process = process.clone();
            documents.speak_by(Box::new(move |notice| drop(process.notify(&HostNotice::Document(notice)))));
        }
        if let Some(egress) = self.egress.get() {
            let of = Arc::downgrade(&known);
            let tell = move |notice| {
                if let Some(engine) = of.upgrade() {
                    engine.tell_of(notice);
                }
            };
            egress.speak_to(start.generation, Arc::new(tell));
        }
        process.notify(&HostNotice::NetworkAttached).ok();
        if lock(&known.handed).last.table.is_none() {
            known.recover(&self.desk.credentials);
        }
        let changed = self.desk.changes.load(Ordering::SeqCst);
        if changed > changes || is_unlisted {
            // While it started, so what it read may be older, or nothing was read of it.
            self.have_loaded(&known, changed, &self.hand_over_packages(self.desk.builtin_config()));
        }
        self.desk.tell_loaded();
        let clock = Arc::clone(&self.clock);
        let live = LiveConnection {
            process,
            connection: connection.clone(),
            known: Arc::clone(&known),
            credentials: Arc::clone(&self.desk.credentials),
            fence,
            events,
            http_ready_at,
            extension_ready_at,
            clock,
        };
        let connection = Arc::new(connection);
        let mut registration =
            LiveEngineRegistrationSource::new(connection.as_ref().clone(), spec.default_directory.clone());
        if let Some(account) = self.desk.credentials.account.get().cloned() {
            let layout = self.layout.clone();
            registration =
                registration.with_models_file(&self.layout, Arc::new(move || account.registers_for(&layout)));
        }
        let instance = EngineInstanceId(self.next.fetch_add(1, Ordering::SeqCst).saturating_add(1));
        let superseded: Vec<(EngineInstanceId, Arc<KnownEngine>)> = {
            let mut running = lock(&self.running);
            let old = running
                .iter()
                .filter(|(_, r)| r.purpose == start.purpose && r.known.generation != start.generation)
                .map(|(&id, r)| (id, Arc::clone(&r.known)))
                .collect();
            running.insert(instance, Running { purpose: start.purpose, known: Arc::clone(&known) });
            old
        };
        for (old_id, old) in superseded {
            let _ = self.desk.forget(&old, Instant::now());
            lock(&self.running).remove(&old_id);
        }
        let watched = Arc::new(WatchedPrompts { connection: Arc::clone(&connection), known });
        Ok(EngineRuntimePorts {
            instance,
            generation: start.generation,
            prompts: watched.clone(),
            control: watched,
            approvals: connection.clone(),
            registration: Arc::new(registration),
            automation: connection,
            live: Arc::new(live),
        })
    }
}

impl EngineActivatorPort for ManagedEngineActivator {
    fn engine_owner(&self) -> ServerOwner {
        ServerOwner::Managed
    }

    fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
        if !self.is_host_wiring_complete() {
            return Err(StartFailure::clean("engine-not-wired"));
        }
        self.start_configured_engine(start)
    }

    fn deactivate_engine(&self, instance: EngineInstanceId, within_ms: u32) -> StopReport {
        let known = lock(&self.running).get(&instance).map(|engine| (engine.purpose, Arc::clone(&engine.known)));
        // It was let go before: what may be still there of it is kept.
        let let_go = || if self.desk.ending.is_empty() { StopReport::Released } else { StopReport::Outlived };
        let Some((purpose, known)) = known else { return let_go() };
        if let Some(answers) = self.desk.answers.get() {
            answers.cancel_engine_cloud_calls(known.generation);
        }
        let within = Duration::from_millis(u64::from(within_ms));
        let deadline = Instant::now() + within;
        // They have the same time to end.
        known.close_packages();
        // An engine that is not the supervisor's any more was replaced, and stopped for that.
        let stopped = self.supervisor.stop_generation(purpose, known.generation, within);
        if stopped.is_some_and(|report| !report.is_released()) {
            return StopReport::Unconfirmed;
        }
        let left = self.desk.forget(&known, deadline);
        lock(&self.running).remove(&instance);
        // The one that takes its place says so once it runs.
        if !known.waits_for_another.load(Ordering::SeqCst) {
            self.desk.tell_loaded();
        }
        if left == EndState::Ended { StopReport::Released } else { StopReport::Outlived }
    }

    fn left_over(&self) -> EndState {
        self.desk.ending.tell_all()
    }

    /// Never asked of a managed engine; there is no connection to someone else's here.
    fn disconnect_engine(&self, instance: EngineInstanceId) {
        if let Some(removed) = lock(&self.running).remove(&instance) {
            let _ = self.desk.forget(&removed.known, Instant::now());
        }
    }

    fn signs_of_life(&self, instance: EngineInstanceId) -> Option<u64> {
        let known = self.known(instance)?;
        let (process, _) = known.running.get()?;
        Some(process.heartbeats())
    }

    fn end_hung(&self, instance: EngineInstanceId) {
        if let Some(known) = self.known(instance) {
            if let Some(answers) = self.desk.answers.get() {
                answers.cancel_engine_cloud_calls(known.generation);
            }
            if let Some((process, _)) = known.running.get() {
                process.give_up();
            }
        }
    }

    fn watch_losses(&self, watcher: Arc<dyn EngineLossWatcher>) {
        *lock(&self.desk.watcher) = Some(watcher);
    }

    fn report_to(&self, diagnostics: Arc<RuntimeDiagnostics>) {
        self.desk.diagnostics.set(diagnostics).ok();
    }

    fn answer_with(&self, answers: SidecarAnswers) {
        let packaged = Arc::new(PackagedCredentials(answers.clone()));
        if self.desk.credentials.connectors.set(packaged).is_ok() {
            let desk = Arc::downgrade(&self.desk);
            answers.watch_package_credentials(move || {
                if let Some(desk) = desk.upgrade() {
                    aside(desk, |desk| desk.connectors_moved()).ok();
                }
            });
        }
        self.desk.answers.set(answers).ok();
    }

    fn leave_through(&self, egress: Arc<EngineEgress>) {
        // The composition hands them over once.
        self.egress.set(egress).ok();
    }

    fn call_models_as(&self, account: Arc<AccountLink>) {
        self.desk.credentials.account.set(account).ok();
    }

    fn work_beside(&self, crew: Crew) {
        self.crew.set(crew).ok();
    }

    fn draw_pages_with(&self, drawer: Arc<dyn PagePort>) {
        self.page_drawer.set(drawer).ok();
    }

    fn hand_over_configuration(&self, builtin: Map<String, Value>) -> HandOver {
        if lock(&self.desk.engines).is_empty() {
            return HandOver::NoneRuns;
        }
        self.hand_over_packages(builtin).unwrap_or(HandOver::Failed)
    }

    /// The engine reads the platform's credential for every call. The keys of the providers it reads
    /// as it loads the configuration of a folder, and keeps them with it: those it is handed later
    /// reach the folders it opens from then on, and the others only in an engine started anew. Its
    /// endpoint it reads as it starts, and whom it works for: a sign-in restored under the epoch the
    /// engine was started in makes it another's. Its fence never gets narrower.
    fn is_behind(&self, instance: EngineInstanceId, aspect: Aspect) -> bool {
        let Some(engine) = self.known(instance) else { return false };
        match aspect {
            Aspect::Account => {
                let sources = &self.desk.credentials;
                let Ok(Some(models)) = sources.models(engine.account_epoch) else {
                    return true;
                };
                engine.is_of_another(&models, sources) || told_apart(&models) != engine.provider_keys
            }
            Aspect::Folders => self.keeps_a_folder(&engine),
            Aspect::Packages => self.desk.missed_by(&engine).is_some() || engine.failed_to_load.load(Ordering::SeqCst),
            Aspect::Files => {
                self.user_config.is_written_since()
                    || engine.endpoints != FileMark::of(self.layout.path(LayoutKey::CustomProviders))
            }
            Aspect::Projects => false,
        }
    }

    /// What goes with one account or endpoint is never handed to an engine that works for another. An expired
    /// credential is replaced once it was renewed; the turn that runs keeps it.
    fn refresh_models(&self, instance: EngineInstanceId) {
        let Some(engine) = self.known(instance) else { return };
        let sources = &self.desk.credentials;
        let Ok(models) = sources.models(engine.account_epoch) else {
            return;
        };
        let Some(models) = models else {
            // It ends for that, and until then carries nothing of whoever is gone.
            engine.keep_current(sources).ok();
            return;
        };
        if engine.has_expired(&models) || engine.is_of_another(&models, sources) || self.keeps_a_folder(&engine) {
            return;
        }
        // The credentials of a connector are no reason for another engine: it gets them when they can be told.
        if let Ok(false) | Err(NoTable) = engine.keep_current(sources) {
            engine.recover(sources);
        }
    }

    fn load_packages(&self, builtin: Map<String, Value>, is_new: bool) -> Option<u64> {
        let (change, engines) = self.desk.note_change(is_new);
        if engines.is_empty() {
            return None;
        }
        let handed = self.hand_over_packages(builtin);
        engines.iter().for_each(|engine| self.have_loaded(engine, change, &handed));
        Some(change)
    }

    fn waits_for_another(&self, instance: EngineInstanceId) -> bool {
        let running = lock(&self.running);
        running.get(&instance).is_some_and(|engine| engine.known.waits_for_another.load(Ordering::SeqCst))
    }

    fn folder_taken_back(&self) {
        self.taken_back.fetch_add(1, Ordering::SeqCst);
    }

    fn variable(&self, instance: EngineInstanceId, name: &str) -> Option<String> {
        lock(&self.running).get(&instance)?.known.variables.get(OsStr::new(name))?.to_str().map(str::to_owned)
    }

    fn preinstalled_packages(&self) -> Option<PathBuf> {
        let folder = self.config.install.entry.with_file_name(PREINSTALLED_PACKAGES);
        folder.is_dir().then_some(folder)
    }

    fn runtimes(&self) -> Option<Arc<dyn RuntimesPort>> {
        let resources = self.config.install.entry.parent()?;
        Some(Arc::new(PinnedRuntimes::of(&self.files, resources, &self.layout, self.crew().clone())))
    }

    fn code_tools(&self) -> Option<Arc<dyn CodeTools>> {
        let (install, files) = (self.config.install.clone(), Arc::clone(&self.files));
        let (root, home) = (self.layout.root().to_path_buf(), self.home()?);
        // The npm of the installation is read through before it runs.
        let runners = move || {
            let root = prepare_engine_directory(&root).ok()?;
            Services::of(install.services()?, &files, &root, &home, PackageManagerEnvironment::default())?
                .addon_runners()
        };
        Some(SystemCodeTools::new(runners, |content| parse_jsonc(content).ok()))
    }

    fn slide_kit(&self) -> Option<SlideKit> {
        Some(SlideKit::of(&self.files, self.config.install.entry.parent()?, &self.layout))
    }

    fn app_places(&self, instance: EngineInstanceId, connector: &str) -> AppPlaces {
        let running = lock(&self.running);
        running.get(&instance).map(|engine| engine.known.launches.app_places(connector)).unwrap_or_default()
    }

    fn app_state(&self, instance: EngineInstanceId, app: &NeededApp<'_>) -> Option<AppState> {
        // It looks at all that runs, which nothing else waits for.
        let known = lock(&self.running).get(&instance).map(|engine| Arc::clone(&engine.known))?;
        known.launches.app_state(app, &|place| known.reaches(place))
    }

    fn contains(&self, instance: EngineInstanceId, folder: &str, connector: &str) -> bool {
        lock(&self.running).get(&instance).is_some_and(|engine| engine.known.launches.contains(folder, connector))
    }

    fn starts(&self, instance: EngineInstanceId) -> Arc<Starts> {
        lock(&self.running).get(&instance).map(|engine| engine.known.launches.starts()).unwrap_or_default()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(crate) mod tests {
    use std::io::Read;

    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_engine::sidecar_wire::{
        LaunchIdentity, PermissionCache, PermissionOutcome, PluginRefusal, ReloadReport,
    };
    use codepuppy_platform::{ManagedChild, ProcessSpec, StopOutcome};

    use super::super::terminals::tests::sh;
    use super::*;

    /// What answers the engines of a data root of its own at `root`, before the host took over.
    fn desk(root: &Path) -> EngineDesk {
        EngineDesk {
            ownership: codepuppy_platform::claim_root(root).unwrap().unwrap(),
            watcher: Mutex::default(),
            answers: OnceLock::new(),
            credentials: Arc::new(CredentialSources {
                secrets: PathBuf::new(),
                account: OnceLock::new(),
                connectors: OnceLock::new(),
            }),
            diagnostics: OnceLock::new(),
            clock: Arc::new(SystemClock::new()),
            engines: Mutex::default(),
            ending: Arc::default(),
            changes: AtomicU64::default(),
            code_changes: Mutex::default(),
        }
    }

    /// An engine that starts.
    fn engine(generation: EngineGeneration) -> KnownEngine {
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new("/nowhere").unwrap() };
        let files = Arc::new(PinnedFiles::new(PathBuf::new(), &resolve_data_layout(&layout).unwrap(), None));
        let computer = ComputerDriver::new(DriverPlan::of(PathBuf::new(), PathBuf::new(), None), || false, None);
        let reach = LocalReach::new(DockerPlan::at(Vec::new(), Box::new(|| false), PathBuf::new()));
        KnownEngine {
            generation,
            account_epoch: AccountEpoch::new(0),
            policy_account: AccountPartition::Anonymous,
            taken_back: 0,
            launches: Arc::new(Launches::new(files, None, PathBuf::new(), None, computer, reach)),
            documents: None,
            tool_policy: PathBuf::new(),
            fence: Mutex::default(),
            sessions: Mutex::default(),
            work: Mutex::default(),
            egress: None,
            opened: Mutex::default(),
            languages: Mutex::default(),
            openings: Mutex::default(),
            unattended: Mutex::default(),
            endpoint: None,
            provider_keys: Sha256Digest::from_bytes([0; 32]),
            handed: Mutex::new(Handed {
                last: Given { platform: None, connectors: None, table: None },
                loads: None,
                revision: 0,
                receipt: None,
            }),
            variables: Variables::new(),
            packages: None,
            running: OnceLock::new(),
            recovering: AtomicBool::new(false),
            loaded: AtomicU64::default(),
            told: Mutex::default(),
            endpoints: FileMark::of(Path::new("")),
            waits_for_another: AtomicBool::new(false),
            failed_to_load: AtomicBool::new(false),
            gone: AtomicBool::new(false),
            put_away: Mutex::default(),
        }
    }

    /// An engine that runs for the host of `answers`, whose extension says what the test does.
    pub(crate) struct ReportingEngine(EngineDesk);

    impl ReportingEngine {
        const GENERATION: EngineGeneration = EngineGeneration::new(1);

        pub(crate) fn new(root: &Path, answers: SidecarAnswers) -> Self {
            let root = prepare_engine_directory(root).unwrap();
            let desk = desk(Path::new(root.as_str()));
            desk.answers.set(answers).ok();
            lock(&desk.engines).insert(Self::GENERATION, Arc::new(engine(Self::GENERATION)));
            Self(desk)
        }

        /// The packages changed; it is asked to load them again.
        pub(crate) fn is_asked(&self, is_new: bool) -> u64 {
            self.0.note_change(is_new).0
        }

        pub(crate) fn reports(&self, change: u64, outcome: ReloadOutcome) {
            let report = ReloadReport { request: EngineReload::Packages { change }, outcome };
            let message = SidecarInbound::Reloaded(report);
            self.0.receive(SidecarCall { generation: Self::GENERATION, message, reply: None });
        }

        /// It says with a sign of life which published `list` it goes by and which plugins it did `not_run`.
        pub(crate) fn says(&self, list: Option<u64>, not_run: &[PluginRefusal]) {
            let beat = EngineHeartbeat { monotonic_ms: 1, active_turns: 0, refusals: not_run.to_vec(), revision: list };
            let message = SidecarInbound::Heartbeat(beat);
            self.0.receive(SidecarCall { generation: Self::GENERATION, message, reply: None });
        }

        /// The same with every sign of life, until the host has taken it in.
        pub(crate) fn keeps_saying(&self, list: Option<u64>, not_run: &[PluginRefusal]) {
            let engine = lock(&self.0.engines).get(&Self::GENERATION).cloned().unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            let is_told = |told: &EngineHeartbeat| (told.revision, &told.refusals[..]) == (list, not_run);
            while !lock(&engine.told).as_ref().is_some_and(is_told) {
                assert!(Instant::now() < deadline, "{list:?} {not_run:?}");
                self.says(list, not_run);
                thread::sleep(Duration::from_millis(2));
            }
        }

        /// It ended, and none has taken its place.
        pub(crate) fn ends(&self) {
            let engine = lock(&self.0.engines).get(&Self::GENERATION).cloned();
            assert_eq!(self.0.forget(&engine.unwrap(), Instant::now()), EndState::Ended);
            self.0.tell_loaded();
        }
    }

    /// An engine that runs on the data root at `root` and makes its documents with `documents`. A container of it stays
    /// until it is [let go](Self::container_goes).
    pub(in super::super) struct EndingEngine(ManagedEngineActivator, Arc<Launches>);

    impl EndingEngine {
        const GENERATION: EngineGeneration = EngineGeneration::new(7);
        const INSTANCE: EngineInstanceId = EngineInstanceId(1);

        pub(in super::super) fn new(root: &Path, documents: Arc<Documents>) -> Self {
            let root_of = DataRoot::new(root.to_str().unwrap()).unwrap();
            let layout = DataRootLayout { channel: BuildChannel::Dev, root: root_of };
            let config = ManagedEngineConfig::bundled(&resolve_data_layout(&layout).unwrap());
            let ownership = codepuppy_platform::claim_root(root).unwrap().unwrap();
            let roots = EngineStorageRoots::IsolatedUnderDataRoot;
            let activator = ManagedEngineActivator::new(&layout, &roots, config, &ownership).unwrap();
            let known = Arc::new(KnownEngine { documents: Some(documents), ..engine(Self::GENERATION) });
            let launches = Arc::clone(&known.launches);
            launches.awaits_container(&Self::container());
            lock(&activator.desk.engines).insert(Self::GENERATION, Arc::clone(&known));
            lock(&activator.running).insert(Self::INSTANCE, Running { purpose: EnginePurpose::Interactive, known });
            Self(activator, launches)
        }

        fn container() -> LaunchIdentity {
            let [directory, server, attempt] = ["/project", "notes", "1"].map(String::from);
            LaunchIdentity { directory, server, attempt }
        }

        /// The thread that was about to make its container finds that nobody wants it any more.
        pub(in super::super) fn container_goes(&self) {
            let start = serde_json::json!({ "image": "", "args": [], "environment": {} });
            let start = serde_json::from_value(start).unwrap();
            let asked = ConnectorLaunchRequest::ContainerStart { identity: Self::container(), start, asked: true };
            let (report, may_write): (_, &dyn Fn(&Path) -> bool) = (Arc::new(|_| {}), &|_| false);
            self.1.answer(&asked, &AskingLaunch { programs: &|_| None, report, may_write, opens: &|| None });
        }

        /// It crashes. The thread that saw that lets go of it when this returns.
        pub(in super::super) fn breaks(&self) -> thread::JoinHandle<()> {
            let report = codepuppy_engine::StopReport {
                generation: Self::GENERATION,
                process: StopOutcome::Killed,
                unconfirmed_requests: 0,
                unconfirmed_messages: 0,
            };
            let lost = EngineLost { purpose: EnginePurpose::Interactive, report, output: Vec::new() };
            let desk = Arc::clone(&self.0.desk);
            let sees = thread::spawn(move || desk.engine_lost(lost));
            let deadline = Instant::now() + Duration::from_secs(10);
            while lock(&self.0.desk.engines).contains_key(&Self::GENERATION) {
                assert!(Instant::now() < deadline, "nobody saw that");
                thread::sleep(Duration::from_millis(2));
            }
            sees
        }

        /// It is ended, as before a data clear.
        pub(in super::super) fn stops(&self) -> StopReport {
            self.0.deactivate_engine(Self::INSTANCE, 10_000)
        }

        /// What a data clear is told of what it set going.
        pub(in super::super) fn left_over(&self) -> EndState {
            self.0.left_over()
        }
    }

    /// The folder `name` of `root`, made and by its real path.
    fn folder(root: &Path, name: &str) -> CanonicalDirectory {
        prepare_engine_directory(&root.join(name)).unwrap()
    }

    /// The fence of an engine whose data root is below `root` and which was opened no folder yet.
    fn fence_below(root: &Path) -> LiveFence {
        let data_root = folder(root, "data");
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(data_root.as_str()).unwrap() };
        crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let prepared = Prepared {
            home: root.join("home"),
            data: folder(root, "data/engine"),
            storage: Vec::new(),
            scratch: folder(root, "data/scratch"),
            workspace: folder(root, "home/workspace"),
            data_root,
        };
        let layout = resolve_data_layout(&layout).unwrap();
        let inputs = FenceInputs { layout, folders: Vec::new(), prepared, proxy_port: None };
        let base_writable = inputs.compile(&[]).map_or_else(Vec::new, |(_, writes)| writes.writable);
        LiveFence::new(inputs, base_writable)
    }

    /// The list of the installed packages is there and cannot be read for a moment. That is not that nothing is installed:
    /// the engine keeps the skills it has, and the change is one it has yet to take. In a damaged one nothing counts, as
    /// for the extension.
    #[test]
    fn a_list_of_packages_that_cannot_be_read_takes_no_skill_from_the_engine() {
        let root = folder(&own_executable().unwrap().with_extension("unread-list"), "data");
        let root_of = DataRoot::new(root.as_str()).unwrap();
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: root_of };
        let config = ManagedEngineConfig::bundled(&resolve_data_layout(&layout).unwrap());
        let ownership = codepuppy_platform::claim_root(Path::new(root.as_str())).unwrap().unwrap();
        let roots = EngineStorageRoots::IsolatedUnderDataRoot;
        let activator = ManagedEngineActivator::new(&layout, &roots, config, &ownership).unwrap();
        let known = Arc::new(engine(EndingEngine::GENERATION));
        lock(&activator.desk.engines).insert(known.generation, Arc::clone(&known));

        let seed = include_str!("../../../../tests/samples/catalog-v2/preinstall-seed.json");
        let seed: Value = serde_json::from_str(seed).unwrap();
        let packages = seed["packages"].as_array().unwrap();
        let manifest = &packages.iter().find(|package| package["id"] == "package:dev-kit").unwrap()["manifest"];
        let skill = manifest["entries"].as_array().unwrap().iter().find(|entry| entry["kind"] == "skill").unwrap();
        let mut list = serde_json::json!({ "v": 1, "revision": 1, "projectTrust": [], "enabledSkillDirs": [], "packages": [{
            "packageId": "package:dev-kit", "provider": "bundled", "name": manifest["name"], "scope": "global",
            "manifestDigest": manifest["treeDigest"], "packageRoot": "/packages/dev", "pluginData": "/plugin-data/dev",
            "hostCode": false, "secrets": [], "options": {}, "secretRefs": {}, "grants": [],
            "entries": [{ "entry": skill, "hostName": skill["sourceName"], "enabled": true, "tripped": false }],
        }] });
        let package = PublishedList::read(list.to_string().as_bytes()).unwrap().packages.remove(0).key;
        let leaf = codepuppy_extensions::key::part_folder(skill["id"].as_str().unwrap());
        let skills = format!("/skills/{package}/{leaf}");
        list["enabledSkillDirs"] = serde_json::json!([{ "scope": "global", "dir": skills }]);
        let at = activator.layout.path(LayoutKey::RuntimeSnapshot).to_path_buf();
        let published = |what: &str| {
            sh(r#"rm -rf "$1" && mkdir -p "$(dirname "$1")""#, &at);
            match what {
                "" => sh(r#"mkdir "$1""#, &at),
                what => sh(&format!("cat > \"$1\" <<'EOF'\n{what}\nEOF"), &at),
            }
        };
        let seen = || {
            use codepuppy_engine::projection::EngineConfigStore;
            let Ok(RawReadOutcome::Bytes(bytes)) = activator.user_config.read_last_good() else { panic!("written") };
            String::from_utf8(bytes).unwrap().contains(&skills)
        };
        published(&list.to_string());
        let whole = (activator.hand_over_configuration(Map::new()), seen());
        published("");
        let unread = (activator.hand_over_configuration(Map::new()), seen());
        activator.load_packages(Map::new(), false);
        let has_failed = known.failed_to_load.load(Ordering::SeqCst);
        let after = seen();
        published("no list");
        let damaged = (activator.hand_over_configuration(Map::new()), seen());
        assert_eq!(
            (whole, unread, (has_failed, after), damaged),
            ((HandOver::Changed, true), (HandOver::Failed, true), (true, true), (HandOver::Changed, false))
        );
    }

    /// The kept lists of models are there and cannot be read for a moment. That is not that there are none: the engine
    /// that starts then knows those the one before it had. Where there is no list there is nothing to know.
    #[test]
    fn a_list_of_models_that_cannot_be_read_is_the_one_the_engine_before_had() {
        const PLATFORM: &str = include_str!(
            "../../../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v4/fixtures/producer/model-catalog.json"
        );
        const DIRECT: &str = include_str!(
            "../../../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v2/fixtures/producer/byok-catalog.json"
        );
        let root = folder(&own_executable().unwrap().with_extension("unread-models"), "data");
        let root_of = DataRoot::new(root.as_str()).unwrap();
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: root_of };
        let config = ManagedEngineConfig::bundled(&resolve_data_layout(&layout).unwrap());
        let ownership = codepuppy_platform::claim_root(Path::new(root.as_str())).unwrap().unwrap();
        let roots = EngineStorageRoots::IsolatedUnderDataRoot;
        let activator = ManagedEngineActivator::new(&layout, &roots, config, &ownership).unwrap();
        let of = |producer: &str| serde_json::from_str::<Value>(producer).unwrap()["value"].take();
        let (platform, mut direct) = (of(PLATFORM), of(DIRECT));
        // It is newer than the one the application comes with.
        direct["catalog_version"] = serde_json::json!(1_000_000);
        let account = |id: &str| account_partition(Some(&codepuppy_contracts::entities::AccountId::new(id).unwrap()));
        let (own, other) = (account("acct_a"), account("acct_b"));
        let platform = serde_json::json!({ "account": own.key(), "catalog": platform });
        let lists = [(LayoutKey::LiveModels, platform), (LayoutKey::ByokCatalog, direct)];
        let kept = |put: &dyn Fn(&Value) -> String| {
            for (key, list) in &lists {
                let at = activator.layout.path(*key);
                sh(&format!("rm -rf \"$1\" && mkdir -p \"$(dirname \"$1\")\"\n{}", put(list)), at);
            }
        };
        // The models of the platform and the version of the list of the direct providers the engine `number` knows that
        // starts for `account`.
        let knows_for = |number: u64, account: &AccountPartition| {
            activator.pin_catalog(EngineGeneration::new(number), account).unwrap();
            let Ok(RawReadOutcome::Bytes(bytes)) = read_raw(activator.layout.path(LayoutKey::AppliedCatalog)) else {
                panic!("written")
            };
            let applied: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(applied["generation"], number);
            let models = applied["platform"]["models"].as_array().map_or(0, Vec::len);
            (models, applied["byok"]["catalog_version"].as_u64(), applied["byokSource"].as_str().map(str::to_owned))
        };
        let knows = |number: u64| knows_for(number, &own);
        let unread = |_: &Value| String::from("mkdir \"$1\"");
        kept(&|list| format!("cat > \"$1\" <<'EOF'\n{list}\nEOF"));
        let whole = knows(1);
        let without_the_platform = (0, whole.1, whole.2.clone());
        assert_eq!(knows_for(1, &other), without_the_platform, "the list of the platform is of somebody else");
        assert_eq!(knows_for(1, &AccountPartition::Anonymous), whole, "nobody is signed in");
        knows(1);
        kept(&unread);
        let while_unread = [knows(2), knows(3)];
        assert_eq!(knows_for(3, &other), without_the_platform);
        knows_for(3, &own);
        kept(&unread);
        kept(&|_| String::new());
        let gone = knows(4);
        kept(&unread);
        let nothing = (0, None, None);
        assert_eq!((while_unread, gone, knows(5)), ([whole.clone(), whole.clone()], nothing.clone(), nothing));
        assert!(whole.0 > 0 && whole.1 == Some(1_000_000) && whole.2.as_deref() == Some("remote"), "{whole:?}");
    }

    /// The engine reads by itself where a service of the user is, and asks for the key by that address: of the keys
    /// a service has while it moves it takes the one of the address it read, and without that one none.
    #[test]
    fn the_engine_asks_for_the_key_of_the_address_it_has_read() {
        let root = own_executable().unwrap().with_extension("key-names");
        let service = |address: &str| ServiceAt {
            provider: codepuppy_contracts::models::ProviderId::new("relay").unwrap(),
            address: format!("https://{address}.example.com/v1"),
        };
        let asks = |read: &str, keyed: &[&str]| -> Option<String> {
            let names: Vec<String> = keyed.iter().map(|address| service_credential(&service(address))).collect();
            let input = serde_json::json!({
                "root": root.to_str().unwrap(), "names": names, "document": { "v": 1, "providers": [
                    { "id": "relay", "name": "Relay", "compat": "openai", "baseURL": service(read).address, "models": ["m"] }
                ] },
            });
            let imports = "import { mkdirSync, writeFileSync } from 'node:fs'\n\
                import { basename, dirname } from 'node:path'\n\
                import { buildCodePuppyModelConfig } from './host/main/codepuppy-models'\n\
                import { customProviderTruthPath } from './host/main/custom-provider-truth'";
            let main = "const path = customProviderTruthPath(root)\n\
                mkdirSync(dirname(path), { recursive: true })\n\
                writeFileSync(path, JSON.stringify(document) + '\\n')\n\
                const credential = (file) => (names.includes(basename(file)) ? 'sk-some' : undefined)\n\
                const { provider } = buildCodePuppyModelConfig(root, { credential })\n\
                const key = provider.relay?.options.apiKey\n\
                console.log(JSON.stringify(key ? basename(key.slice(0, -1)) : null))";
            let script = format!("{imports}\nconst {{ root, names, document }} = {input}\n{main}");
            let ext = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../packages/ext");
            let bun = ProcessSpec::new("/bin/sh", ext).arg("-c").arg("exec \"${BUN:-bun}\" -e \"$1\"").arg("sh");
            let bun = bun.arg(&script).inherit_env(&["PATH", "TMPDIR", "BUN"]);
            let mut printed = String::new();
            ManagedChild::spawn(&bun).unwrap().take_stdout().unwrap().read_to_string(&mut printed).unwrap();
            serde_json::from_str(&printed).unwrap()
        };
        assert_eq!(asks("a", &["a", "b"]), Some(service_credential(&service("a"))), "it has not moved yet");
        assert_eq!(asks("b", &["a", "b"]), Some(service_credential(&service("b"))));
        assert_eq!(asks("a", &["b"]), None, "an engine that read the address before gets no key of the new one");
        sh("rm -r \"$1\"", &root);
    }

    /// AC-09: the engine hears of all the folders of one request in one revision, or of none.
    #[test]
    fn the_folders_of_one_request_go_to_the_engine_in_one_revision_or_not_at_all() {
        // Beside this test program: the temporary folders are open in every fence.
        let root = own_executable().unwrap().with_extension("live-fence");
        let fence = fence_below(&root);
        let parent = folder(&root, "work");
        let [one, two, three] = ["work/one", "work/two", "work/three"].map(|name| folder(&root, name));
        let in_force = Mutex::new(Some(WriteFence::default()));
        let sent = Mutex::new(Vec::new());
        let open = |wanted: &[&CanonicalDirectory], answer: RevisionDelivery| {
            let wanted: Vec<_> = wanted.iter().map(|wanted| (*wanted).clone()).collect();
            fence.open(&wanted, &in_force, |revision| {
                lock(&sent).push((revision.revision, revision.granted, revision.profile));
                answer
            })
        };
        let sent_so_far = || lock(&sent).iter().map(|(revision, granted, _)| (*revision, granted.clone())).collect();
        let writes =
            |folder: &CanonicalDirectory| lock(&in_force).as_ref().is_some_and(|fence| fence.writable.contains(folder));

        // What the engine did not take opened neither of them, and is asked for again as a whole.
        assert_eq!(open(&[&one, &two], RevisionDelivery::Refused), DirectoryOpened::Refused);
        assert_eq!(open(&[&one, &two], RevisionDelivery::Unanswered), DirectoryOpened::Unconfirmed);
        assert!(!writes(&one) && !writes(&two));
        assert_eq!(open(&[&one, &two], RevisionDelivery::Applied), DirectoryOpened::Opened);
        assert!(writes(&one) && writes(&two));
        let both = vec![one.clone(), two.clone()];
        let first: Vec<(u64, Vec<CanonicalDirectory>)> = sent_so_far();
        assert_eq!(first, [(1, both.clone()), (2, both.clone()), (3, both)]);
        // Each new fence looks again at those that are open. One that is gone, or leads elsewhere, is closed in
        // it, and open again in the next one once it is what it was.
        let changes = [("mv one away", "four"), ("ln -s away one", "five"), ("rm one && mv away one", "six")];
        let changed = changes.map(|(change, name)| {
            sh(&format!("cd \"$1\" && {change}"), Path::new(parent.as_str()));
            let next = folder(&root, &format!("work/{name}"));
            assert_eq!(open(&[&next], RevisionDelivery::Applied), DirectoryOpened::Opened, "{change}");
            assert!(writes(&two) && writes(&next), "{change}");
            (next, writes(&one))
        });
        assert_eq!(changed.each_ref().map(|(_, one)| *one), [false, false, true]);
        for (_, granted, profile) in lock(&sent).iter() {
            assert!(granted.iter().all(|folder| profile.contains(&format!("\"{}\"", folder.as_str()))), "{profile}");
            assert!(!profile.contains(&format!("\"{}\"", parent.as_str())), "never the folder they share: {profile}");
        }

        // One that may not be opened keeps the others closed, wherever it stands; nothing is sent.
        sh("touch \"$1/file\"", Path::new(parent.as_str()));
        let never = CanonicalDirectory::new(format!("{}/file/never", parent.as_str())).unwrap();
        for wanted in [[&three, &fence.inputs.prepared.data_root], [&never, &three]] {
            assert_eq!(open(&wanted, RevisionDelivery::Applied), DirectoryOpened::Refused, "{wanted:?}");
        }
        assert!(!writes(&three));
        // Of what is open already nothing is said again; what is not goes with all that is.
        assert_eq!(open(&[&two, &one], RevisionDelivery::Refused), DirectoryOpened::Opened);
        assert_eq!(open(&[&one, &three], RevisionDelivery::Applied), DirectoryOpened::Opened);
        let revisions: Vec<(u64, Vec<CanonicalDirectory>)> = sent_so_far();
        let [four, five, six] = changed.map(|(next, _)| next);
        let after = [
            vec![two.clone(), four.clone()],
            vec![two.clone(), four.clone(), five.clone()],
            vec![one.clone(), two.clone(), four.clone(), five.clone(), six.clone()],
            vec![one.clone(), two.clone(), four.clone(), five.clone(), six.clone(), three.clone()],
        ];
        assert_eq!(revisions[3..], [4, 5, 6, 7].into_iter().zip(after).collect::<Vec<_>>());

        // Opening a sub-folder of an already-open folder neither sends a revision nor adds a duplicate grant.
        let within_two = folder(&root, "work/two/within");
        let seven = folder(&root, "work/seven");
        assert_eq!(open(&[&within_two], RevisionDelivery::Refused), DirectoryOpened::Opened);
        assert_eq!(open(&[&seven], RevisionDelivery::Applied), DirectoryOpened::Opened);
        assert_eq!(
            sent_so_far().last().unwrap(),
            &(8, vec![one, two, four, five, six, three, seven]),
            "sub-folder of open parent must not add a grant of its own"
        );
        sh("rm -r \"$1\"", &root);
    }

    #[test]
    fn a_folder_whose_closing_was_refused_or_unanswered_stays_open_and_is_asked_to_close_again() {
        let root = own_executable().unwrap().with_extension("live-fence-close");
        let fence = fence_below(&root);
        let one = folder(&root, "work/one");
        let in_force = Mutex::new(Some(WriteFence::default()));
        let sent = Mutex::new(Vec::new());
        let writes =
            |dir: &CanonicalDirectory| lock(&in_force).as_ref().is_some_and(|active| active.writable.contains(dir));

        assert_eq!(
            fence.open(std::slice::from_ref(&one), &in_force, |rev| {
                lock(&sent).push((rev.revision, rev.granted));
                RevisionDelivery::Applied
            }),
            DirectoryOpened::Opened
        );
        assert!(writes(&one));

        // First rollback close is Refused by the engine: folder still counts as open.
        assert_eq!(
            fence.close(std::slice::from_ref(&one), &in_force, |rev| {
                lock(&sent).push((rev.revision, rev.granted));
                RevisionDelivery::Refused
            }),
            DirectoryOpened::Refused
        );
        assert!(writes(&one), "refused fence revision leaves folder writable in force");

        // Second close is Unanswered: still counts as open.
        assert_eq!(
            fence.close(std::slice::from_ref(&one), &in_force, |rev| {
                lock(&sent).push((rev.revision, rev.granted));
                RevisionDelivery::Unanswered
            }),
            DirectoryOpened::Unconfirmed
        );
        assert!(writes(&one));

        // Third close is Applied: MUST send the narrower revision (granted == []) and close the folder.
        let before = lock(&sent).len();
        assert_eq!(
            fence.close(std::slice::from_ref(&one), &in_force, |rev| {
                lock(&sent).push((rev.revision, rev.granted));
                RevisionDelivery::Applied
            }),
            DirectoryOpened::Opened
        );
        assert_eq!(lock(&sent).len(), before + 1, "subsequent close after Refused must re-send narrower revision");
        assert!(lock(&sent).last().unwrap().1.is_empty(), "narrowed fence grants no extra directory");
        assert!(!writes(&one), "confirmed close removes folder from in-force WriteFence");
        sh("rm -r \"$1\"", &root);
    }

    #[test]
    fn paired_directory_opens_and_releases_close_fence_after_two_failed_saves_and_retries() {
        use codepuppy_contracts::entities::{
            ApprovalRequestId, ApprovalScope, CanonicalToolId, DecisionId, ToolOrigin,
        };
        use codepuppy_contracts::ports::ManualClock;
        use codepuppy_contracts::primitives::{EpochFence, MutationFailure, UtcTimestamp};
        use codepuppy_contracts::storage::StorageFailure;
        use codepuppy_permissions::directory_fence::{
            DirectoryApprovalPorts, DirectoryStat, DirectoryStatFailure, DirectoryTargetIdentity, DirectoryTargets,
            DirectoryWriteDecision, FenceGrantFailure,
        };
        use codepuppy_permissions::fingerprint::{ApprovalAction, ApprovalFacts, canonical_permission_fingerprint};
        use codepuppy_permissions::{
            Command as PermissionsCommand, DecisionsOnDisk, DomainError, PermissionsService, PolicyWriteDelta, Ports,
            RequestKind, UnconfirmedDecisions,
        };
        use std::collections::VecDeque;

        struct NoopPorts;
        impl Ports for NoopPorts {
            fn plan_policy(
                &self,
                _: &ApprovalScope,
                _: &codepuppy_contracts::entities::PermissionFingerprint,
            ) -> Result<PolicyWriteDelta, StorageFailure> {
                Ok(PolicyWriteDelta::default())
            }
            fn persist_policy(&self, _: &PolicyWriteDelta) -> Result<(), MutationFailure<StorageFailure>> {
                Err(MutationFailure::definite(StorageFailure::StorageFull))
            }
            fn reply_once(&self, _: &ApprovalRequestId, _: &EpochFence) -> Result<(), MutationFailure<DomainError>> {
                Ok(())
            }
            fn reply_reject(&self, _: &ApprovalRequestId, _: &EpochFence) -> Result<(), MutationFailure<DomainError>> {
                Ok(())
            }
            fn look(&self) -> DecisionsOnDisk {
                DecisionsOnDisk::default()
            }
            fn record_decision_state(&self, _: &UnconfirmedDecisions) -> Result<(), MutationFailure<StorageFailure>> {
                Ok(())
            }
            fn rollback_persisted_policy(&self, _: &PolicyWriteDelta) -> Result<(), MutationFailure<StorageFailure>> {
                Ok(())
            }
        }

        struct LiveFencePorts<'a> {
            live: &'a LiveFence,
            in_force: &'a Mutex<Option<WriteFence>>,
            deliveries: Mutex<VecDeque<RevisionDelivery>>,
            engine_granted: Mutex<Vec<CanonicalDirectory>>,
        }
        impl LiveFencePorts<'_> {
            fn next_delivery(&self, granted: Vec<CanonicalDirectory>) -> RevisionDelivery {
                let d = lock(&self.deliveries).pop_front().unwrap_or(RevisionDelivery::Applied);
                if d != RevisionDelivery::Refused {
                    *lock(&self.engine_granted) = granted;
                }
                d
            }
        }
        impl DirectoryApprovalPorts for LiveFencePorts<'_> {
            fn restat(&self, path: &str) -> Result<DirectoryStat, DirectoryStatFailure> {
                Ok(DirectoryStat {
                    canonical_dir: CanonicalDirectory::new(path).unwrap(),
                    device_id: 1,
                    inode_id: 7,
                    is_there: true,
                })
            }
            fn grant_fence_directories(
                &self,
                directories: &[CanonicalDirectory],
                _: &EpochFence,
            ) -> Result<(), MutationFailure<FenceGrantFailure>> {
                match self.live.open(directories, self.in_force, |rev| self.next_delivery(rev.granted)) {
                    DirectoryOpened::Opened | DirectoryOpened::NoFence => Ok(()),
                    DirectoryOpened::Refused => Err(MutationFailure::definite(FenceGrantFailure::Refused)),
                    DirectoryOpened::Unconfirmed => Err(MutationFailure::Ambiguous {
                        correlation_id: String::from("open"),
                        cause: codepuppy_contracts::primitives::AmbiguousCause::Timeout,
                    }),
                }
            }
            fn revoke_fence_directories(
                &self,
                directories: &[CanonicalDirectory],
                _: &EpochFence,
            ) -> Result<(), MutationFailure<FenceGrantFailure>> {
                match self.live.close(directories, self.in_force, |rev| self.next_delivery(rev.granted)) {
                    DirectoryOpened::Opened | DirectoryOpened::NoFence => Ok(()),
                    DirectoryOpened::Refused => Err(MutationFailure::definite(FenceGrantFailure::Refused)),
                    DirectoryOpened::Unconfirmed => Err(MutationFailure::Ambiguous {
                        correlation_id: String::from("close"),
                        cause: codepuppy_contracts::primitives::AmbiguousCause::Timeout,
                    }),
                }
            }
        }

        let root = own_executable().unwrap().with_extension("live-fence-b3");
        let fence = fence_below(&root);
        let shared = folder(&root, "work/shared");
        let in_force = Mutex::new(Some(WriteFence::default()));
        let dir_ports = LiveFencePorts {
            live: &fence,
            in_force: &in_force,
            deliveries: Mutex::new(VecDeque::from([
                RevisionDelivery::Applied,
                RevisionDelivery::Refused,
                RevisionDelivery::Refused,
            ])),
            engine_granted: Mutex::new(Vec::new()),
        };
        let clock = ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_765_000_000_000));
        let epoch = EpochFence {
            account_epoch: AccountEpoch::new(1),
            engine_generation: EngineGeneration::new(1),
            workspace_id: None,
        };
        let mut service = PermissionsService::new(epoch.clone());
        let target = DirectoryTargetIdentity {
            requested_path: shared.as_str().to_owned(),
            canonical_dir: shared.clone(),
            device_id: 1,
            inode_id: 7,
            is_there: true,
            is_protected_subpath: false,
        };
        let facts = ApprovalFacts {
            canonical_tool_id: CanonicalToolId::new("builtin::write").unwrap(),
            origin: ToolOrigin::Builtin,
            namespace: None,
            action: ApprovalAction::Write,
            normalized_resources: vec![format!("{}/*", shared.as_str())],
            binding_evidence_digest: None,
            workspace_directory: None,
            target_identity: DirectoryTargets::new(vec![target]),
        };
        let fp = canonical_permission_fingerprint(&facts);
        let (per_1, per_2) = (ApprovalRequestId::new("per_1").unwrap(), ApprovalRequestId::new("per_2").unwrap());
        for req in [&per_1, &per_2] {
            service
                .handle(
                    PermissionsCommand::Asked {
                        request: req.clone(),
                        fingerprint: fp,
                        fence: epoch.clone(),
                        kind: RequestKind::DirectoryWrite,
                    },
                    &NoopPorts,
                    &clock,
                )
                .unwrap();
        }
        let protected = ProtectedRoots::default();
        let try_always = |svc: &mut PermissionsService, req: &ApprovalRequestId, dec: &str| {
            let dec = DecisionId::new(dec).unwrap();
            let d = DirectoryWriteDecision {
                request: req,
                decision: &dec,
                facts: &facts,
                scope: &ApprovalScope::User,
                fence: &epoch,
            };
            svc.decide_directory_write(&d, &protected, &NoopPorts, &dir_ports, &clock)
        };

        // Card 1 opens `shared` (Applied), save fails, close Refused; Card 1 retries Always, save fails, close Refused!
        assert_eq!(try_always(&mut service, &per_1, "dec_1a"), Err(DomainError::SaveFailed));
        assert_eq!(try_always(&mut service, &per_1, "dec_1b"), Err(DomainError::SaveFailed));
        // Card 2 also tries Always on `shared`: already open, save fails, close releases Card 2's hold!
        assert_eq!(try_always(&mut service, &per_2, "dec_2a"), Err(DomainError::SaveFailed));

        // Now both cards click Deny: once the last holder rejects, the engine MUST receive a narrowing to `[]`!
        for (request, decision) in [(&per_2, "dec_2b"), (&per_1, "dec_1c")] {
            let decision = DecisionId::new(decision).unwrap();
            service.reject_directory_write(request, &decision, &epoch, &NoopPorts, &dir_ports).unwrap();
        }
        assert!(
            lock(&dir_ports.engine_granted).is_empty(),
            "paired releases must narrow the engine fence back to empty after all holders reject"
        );
        assert!(
            !lock(&in_force).as_ref().unwrap().writable.contains(&shared),
            "in_force WriteFence must no longer hold `shared` after both cards rejected"
        );
        sh("rm -r \"$1\"", &root);
    }

    #[test]
    fn unconfirmed_fence_narrowing_reconfirms_open_when_user_switches_to_allow_once() {
        use codepuppy_contracts::entities::{
            ApprovalRequestId, ApprovalScope, CanonicalToolId, DecisionId, ToolOrigin,
        };
        use codepuppy_contracts::ports::ManualClock;
        use codepuppy_contracts::primitives::{EpochFence, MutationFailure, UtcTimestamp};
        use codepuppy_contracts::storage::StorageFailure;
        use codepuppy_permissions::directory_fence::{
            DirectoryApprovalPorts, DirectoryStat, DirectoryStatFailure, DirectoryTargetIdentity, DirectoryTargets,
            DirectoryWriteDecision, FenceGrantFailure,
        };
        use codepuppy_permissions::fingerprint::{ApprovalAction, ApprovalFacts, canonical_permission_fingerprint};
        use codepuppy_permissions::{
            Command as PermissionsCommand, DecisionsOnDisk, DomainError, PermissionsService, PolicyWriteDelta, Ports,
            RequestKind, UnconfirmedDecisions,
        };
        use std::collections::VecDeque;

        struct NoopPorts;
        impl Ports for NoopPorts {
            fn plan_policy(
                &self,
                _: &ApprovalScope,
                _: &codepuppy_contracts::entities::PermissionFingerprint,
            ) -> Result<PolicyWriteDelta, StorageFailure> {
                Ok(PolicyWriteDelta::default())
            }
            fn persist_policy(&self, _: &PolicyWriteDelta) -> Result<(), MutationFailure<StorageFailure>> {
                Err(MutationFailure::definite(StorageFailure::StorageFull))
            }
            fn reply_once(&self, _: &ApprovalRequestId, _: &EpochFence) -> Result<(), MutationFailure<DomainError>> {
                Ok(())
            }
            fn reply_reject(&self, _: &ApprovalRequestId, _: &EpochFence) -> Result<(), MutationFailure<DomainError>> {
                Ok(())
            }
            fn look(&self) -> DecisionsOnDisk {
                DecisionsOnDisk::default()
            }
            fn record_decision_state(&self, _: &UnconfirmedDecisions) -> Result<(), MutationFailure<StorageFailure>> {
                Ok(())
            }
            fn rollback_persisted_policy(&self, _: &PolicyWriteDelta) -> Result<(), MutationFailure<StorageFailure>> {
                Ok(())
            }
        }

        struct TimeoutClosePorts<'a> {
            live: &'a LiveFence,
            in_force: &'a Mutex<Option<WriteFence>>,
            deliveries: Mutex<VecDeque<RevisionDelivery>>,
            engine_granted: Mutex<Vec<CanonicalDirectory>>,
        }
        impl DirectoryApprovalPorts for TimeoutClosePorts<'_> {
            fn restat(&self, path: &str) -> Result<DirectoryStat, DirectoryStatFailure> {
                Ok(DirectoryStat {
                    canonical_dir: CanonicalDirectory::new(path).unwrap(),
                    device_id: 1,
                    inode_id: 9,
                    is_there: true,
                })
            }
            fn grant_fence_directories(
                &self,
                directories: &[CanonicalDirectory],
                _: &EpochFence,
            ) -> Result<(), MutationFailure<FenceGrantFailure>> {
                match self.live.open(directories, self.in_force, |rev| {
                    let d = lock(&self.deliveries).pop_front().unwrap_or(RevisionDelivery::Applied);
                    if d != RevisionDelivery::Refused {
                        *lock(&self.engine_granted) = rev.granted;
                    }
                    d
                }) {
                    DirectoryOpened::Opened | DirectoryOpened::NoFence => Ok(()),
                    DirectoryOpened::Refused => Err(MutationFailure::definite(FenceGrantFailure::Refused)),
                    DirectoryOpened::Unconfirmed => Err(MutationFailure::Ambiguous {
                        correlation_id: String::from("open"),
                        cause: codepuppy_contracts::primitives::AmbiguousCause::Timeout,
                    }),
                }
            }
            fn revoke_fence_directories(
                &self,
                directories: &[CanonicalDirectory],
                _: &EpochFence,
            ) -> Result<(), MutationFailure<FenceGrantFailure>> {
                match self.live.close(directories, self.in_force, |rev| {
                    let d = lock(&self.deliveries).pop_front().unwrap_or(RevisionDelivery::Applied);
                    // Even on `Unanswered`, the engine actually narrowed its profile before the reply timed out!
                    if d != RevisionDelivery::Refused {
                        *lock(&self.engine_granted) = rev.granted;
                    }
                    d
                }) {
                    DirectoryOpened::Opened | DirectoryOpened::NoFence => Ok(()),
                    DirectoryOpened::Refused => Err(MutationFailure::definite(FenceGrantFailure::Refused)),
                    DirectoryOpened::Unconfirmed => Err(MutationFailure::Ambiguous {
                        correlation_id: String::from("close"),
                        cause: codepuppy_contracts::primitives::AmbiguousCause::Timeout,
                    }),
                }
            }
        }

        let root = own_executable().unwrap().with_extension("live-fence-b4");
        let fence = fence_below(&root);
        let reconfirm = folder(&root, "work/reconfirm");
        let in_force = Mutex::new(Some(WriteFence::default()));
        let dir_ports = TimeoutClosePorts {
            live: &fence,
            in_force: &in_force,
            deliveries: Mutex::new(VecDeque::from([
                RevisionDelivery::Applied,
                RevisionDelivery::Unanswered,
                RevisionDelivery::Applied,
            ])),
            engine_granted: Mutex::new(Vec::new()),
        };
        let clock = ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_765_000_000_000));
        let epoch = EpochFence {
            account_epoch: AccountEpoch::new(1),
            engine_generation: EngineGeneration::new(1),
            workspace_id: None,
        };
        let mut service = PermissionsService::new(epoch.clone());
        let target = DirectoryTargetIdentity {
            requested_path: reconfirm.as_str().to_owned(),
            canonical_dir: reconfirm.clone(),
            device_id: 1,
            inode_id: 9,
            is_there: true,
            is_protected_subpath: false,
        };
        let facts = ApprovalFacts {
            canonical_tool_id: CanonicalToolId::new("builtin::write").unwrap(),
            origin: ToolOrigin::Builtin,
            namespace: None,
            action: ApprovalAction::Write,
            normalized_resources: vec![format!("{}/*", reconfirm.as_str())],
            binding_evidence_digest: None,
            workspace_directory: None,
            target_identity: DirectoryTargets::new(vec![target]),
        };
        let per_1 = ApprovalRequestId::new("per_b4").unwrap();
        service
            .handle(
                PermissionsCommand::Asked {
                    request: per_1.clone(),
                    fingerprint: canonical_permission_fingerprint(&facts),
                    fence: epoch.clone(),
                    kind: RequestKind::DirectoryWrite,
                },
                &NoopPorts,
                &clock,
            )
            .unwrap();
        let protected = ProtectedRoots::default();

        // 1) Always opens `reconfirm` (Applied), save fails, close actually narrows engine to `[]` but times out (Unanswered)!
        let d_always = DirectoryWriteDecision {
            request: &per_1,
            decision: &DecisionId::new("dec_b4_1").unwrap(),
            facts: &facts,
            scope: &ApprovalScope::User,
            fence: &epoch,
        };
        assert_eq!(
            service.decide_directory_write(&d_always, &protected, &NoopPorts, &dir_ports, &clock),
            Err(DomainError::SaveFailed)
        );
        assert!(lock(&dir_ports.engine_granted).is_empty(), "engine narrowed before reply timeout");

        // 2) User switches to `Once`: must NOT return AlreadyOpen from stale `in_force`; must re-send and confirm `[reconfirm]`!
        let d_once = DirectoryWriteDecision {
            request: &per_1,
            decision: &DecisionId::new("dec_b4_2").unwrap(),
            facts: &facts,
            scope: &ApprovalScope::Once,
            fence: &epoch,
        };
        let receipt = service
            .decide_directory_write(&d_once, &protected, &NoopPorts, &dir_ports, &clock)
            .expect("Once after unconfirmed narrowing must re-send and settle");
        assert_eq!(receipt.scope, ApprovalScope::Once);
        assert_eq!(
            lock(&dir_ports.engine_granted).as_slice(),
            std::slice::from_ref(&reconfirm),
            "engine must receive and confirm `[reconfirm]` again before Once settles"
        );
        sh("rm -r \"$1\"", &root);
    }

    /// A late word of an engine that was let go, or of one that never was, measures nothing.
    #[test]
    fn what_an_engine_measured_counts_only_while_the_host_knows_that_engine() {
        let root = folder(&own_executable().unwrap().with_extension("measured-steps"), "data");
        let desk = desk(Path::new(root.as_str()));
        let [known, other] = [1, 2].map(EngineGeneration::new);
        let runs = Arc::new(engine(known));
        lock(&desk.engines).insert(known, Arc::clone(&runs));
        let step = PermissionStep {
            request_id: 1,
            step_id: "msg_one".to_owned(),
            duration_us: 700,
            cache: PermissionCache::Hit,
            outcome: PermissionOutcome::Ok,
        };
        desk.step_measured(known, step.clone());
        let kept = Arc::new(RuntimeDiagnostics::default());
        desk.diagnostics.set(Arc::clone(&kept)).ok().unwrap();
        assert_eq!(kept.engine_permissions(), []);

        desk.step_measured(other, step.clone());
        assert_eq!(kept.engine_permissions(), []);
        desk.step_measured(known, step.clone());
        assert_eq!(desk.forget(&runs, Instant::now()), EndState::Ended);
        desk.step_measured(known, PermissionStep { request_id: 2, step_id: "msg_two".to_owned(), ..step.clone() });
        assert_eq!(kept.engine_permissions(), [(known, step)]);
    }

    /// The assistant is told of it when it asks why something does not work: by the names of the failure, and of
    /// nothing else an engine prints.
    #[test]
    fn what_an_engine_could_not_mask_is_kept_as_it_prints_that() {
        let root = folder(&own_executable().unwrap().with_extension("unmasked"), "data");
        let desk = desk(Path::new(root.as_str()));
        let kept = Arc::new(RuntimeDiagnostics::default());
        desk.diagnostics.set(Arc::clone(&kept)).ok().unwrap();
        let line = "[@codepuppy/ext] {\"event\":\"secret-mask.failed\",\"phase\":\"read\",\"errorCode\":\"EIO\",\
                    \"sourceKind\":\"npmrc\",\"outcome\":\"file-deferred\"}";
        desk.printed(EngineGeneration::new(1), "listening on a port");
        assert_eq!(kept.unmasked(), []);
        desk.printed(EngineGeneration::new(1), line);
        // With the time it was printed at.
        let told = serde_json::to_value(kept.unmasked()).unwrap();
        assert_eq!((told.as_array().unwrap().len(), told[0]["errorCode"].as_str()), (1, Some("EIO")));
        assert!(told[0]["at"].as_u64().unwrap() > 1_700_000_000_000, "{told}");
    }

    /// While package credentials cannot be told, the table is refused rather than built without them.
    #[test]
    fn unavailable_connector_credentials_withhold_the_whole_table_until_available() {
        struct Toggle(Mutex<Option<&'static str>>);
        impl ConnectorCredentials for Toggle {
            fn entries(&self, _: AccountEpoch) -> Result<Vec<CredentialRefEntry>, ConnectorCredentialsUnavailable> {
                let value = lock(&self.0).ok_or(ConnectorCredentialsUnavailable)?;
                let entry = CredentialRefEntry::new(
                    "/connectors/notes",
                    Redacted::new(value.to_owned()),
                    CredentialUse::Inline,
                )
                .unwrap();
                Ok(vec![entry])
            }
        }
        let toggle = Arc::new(Toggle(Mutex::new(None)));
        let sources = CredentialSources {
            secrets: PathBuf::from("/secrets"),
            account: OnceLock::new(),
            connectors: OnceLock::new(),
        };
        let known = engine(EngineGeneration::new(1));
        assert!(known.table(&sources).is_err(), "unwired sources must never produce a default table");
        sources.account.set(Arc::new(AccountLink::default())).ok().unwrap();
        assert!(known.table(&sources).is_err(), "unwired connectors must never produce an empty table");
        sources.connectors.set(toggle.clone()).ok().unwrap();
        assert!(known.table(&sources).is_err(), "partial table must not be returned while connectors cannot tell");
        *lock(&toggle.0) = Some("ready");
        let (table, given) = known.table(&sources).unwrap();
        assert_eq!(table.len(), 1);
        assert!(given.table.is_some());
    }
}
