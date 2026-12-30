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
//!
//! What stays here joins several owners for one process: its files, folders, fence and rules in one start, and what it
//! asks and says with whoever answers and takes that in. What it is given, works by and said is kept in
//! [`codepuppy_engine::managed`]; here somebody only goes for it. [`LiveFence`] and the order in which what an engine set
//! going is ended stay as well: both are one order over parts of this folder, which no crate below knows all of.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::ffi::OsStr;
use std::iter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_account::ModelAccess;
use codepuppy_cloud::{CallUnderWay, RunReturn};
use codepuppy_contracts::entities::{
    AccountEpoch, CanonicalDirectory, EngineGeneration, EnginePurpose, InboxItemId, MessageId, ServerOwner, SessionId,
};
use codepuppy_contracts::layout::{
    DataRootLayout, EngineStoragePaths, EngineStorageRoots, LayoutKey, ResolvedDataLayout,
};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::{ClockPort, MonotonicInstant};
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::runtime::RuntimeState;
use codepuppy_contracts::session::{PromptAdmission, PromptSubmissionSnapshot, SendFailure};
use codepuppy_contracts::storage::RawReadOutcome;
use codepuppy_engine::configuration::HandOver;
use codepuppy_engine::jsonc::parse_jsonc;
use codepuppy_engine::managed::{
    Confirmation, CredentialNames, CredentialPipe, EngineCredentials, EngineWord, Line, NoTable, OutsideVariables,
    PackageChanges, RevisionDelivery, ToolSettings, Turn, outside_variables,
};
use codepuppy_engine::sidecar_wire::{
    BootstrapInput, BootstrapPaths, BootstrapSwitches, CloudAccessState, CloudRunReady, ConnectorLaunchRequest,
    ConnectorWays, CredentialRefEntry, CredentialsSnapshot, DocumentRequest, EgressProxyEnv, EngineHeartbeat,
    EngineReload, ExtPluginPaths, FenceRevision, FenceRuntime, HostNotice, LaunchHolding, NetworkActivityReply,
    NetworkActivityReport, PackageLanguageOpen, PackageManagerControl, PackageManagerEnvironment, PackageManagerReply,
    PermissionStep, PlatformBootstrap, ReloadOutcome, UnattendedSession, UnfenceRequest, UnmaskedSecret,
    UserFilesQuestion, WorkspaceWriteProbe, WriteProbeOutcome,
};
use codepuppy_engine::{
    ClientTimeouts, ConfigLayers, EngineApproval, EngineConfigFiles, EngineConnectionHandle, EngineConnections,
    EngineElicitation, EngineEventStream, EngineLiveNotification, EngineLost, EngineReadError, HostReply,
    LiveEngineRegistrationSource, ManagedEngineProcess, ManagedEngineSpec, ManagedEngineSupervisor, ManagedLimits,
    ManagedNodeRuntime, PerceptionFiles, ProjectionOutcome, SessionCapabilities, SessionLine, SidecarCall, SidecarHost,
    SidecarInbound, SidecarReply, StartError, StartedEngine, UnattendedDelivery, factory_commands, pin_catalog,
    plan_instructions, prepare_engine_directory, project_user_engine_config, resolve_engine_storage,
};
use codepuppy_extensions::host_code::CodeTools;
use codepuppy_extensions::local_app::{AppState, NeededApp};
use codepuppy_extensions::process::AppPlaces;
use codepuppy_extensions::published::PublishedList;
use codepuppy_extensions::start::Starts;
use codepuppy_extensions::supervisor::TripReason;
use codepuppy_permissions::directory_fence::{
    CloseFencePlan, FenceRevisionOutcome, OpenFencePlan, OpenedDirectories, directory_covers,
};
use codepuppy_permissions::egress_notice::EgressNotice;
use codepuppy_permissions::free_writes::OpenPlace;
use codepuppy_permissions::network_activity::{EngineWork, RunningWork, WorkReport};
use codepuppy_permissions::partitions::account_partition;
use codepuppy_permissions::protected::{ProtectedRoots, TOOL_POLICY_FOLDER};
use codepuppy_permissions::rules::AccountPartition;
use codepuppy_permissions::unfence::{EngineSessions, WorkOrigin};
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
    resolve_data_layout,
};
use codepuppy_ui::system::show_screen_access;
use codepuppy_workspace::{ChatWrites, TurnPatches};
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
use super::pinned_files::{PINNED_FILES_MANIFEST, PinnedFiles};
use super::runtimes::PinnedRuntimes;
use super::services::{Installed, Services};
use super::system::engine_logs;
use super::{CompositionError, PlatformWriteHardening, host_crew, owned};
use crate::application::approval_desk::{EgressDesk, WriteFence};
use crate::application::{AdmittedAnswer, AskingEngine, MayRead, SidecarAnswers};
use crate::runtime::{AcquireError, Crew, RuntimeDiagnostics, StartFailure, StopReport, Undone};

/// How often a start under way looks whether anybody still waits for it.
const CANCEL_POLL: Duration = Duration::from_millis(10);

/// The user's own working folder in their home, where work without a project runs
/// (ADR-025#workspace).
const USER_WORKSPACE: &str = "code-puppy";

/// The configuration of an engine the user installed themselves, in their home. Named so the engine
/// tells it from its own.
const STANDALONE_CONFIG: &str = ".config/opencode";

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

/// Whether the start that ended with `error` was not begun because nobody could confirm that the engine before
/// it has gone: the system did not say so, or its stop failed or is overdue. The next start looks for that anew, so
/// asking again helps.
pub fn predecessor_may_run(error: &AcquireError) -> bool {
    match error {
        AcquireError::Quarantined | AcquireError::StopTimedOut => true,
        AcquireError::StartFailed(failure) => {
            failure.cleaned_up && failure.code.as_str() == StartError::PredecessorRunning.code()
        }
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

/// The owners of the credentials an engine gets. Neither knows of the other.
struct CredentialSources {
    /// What its engines call them.
    names: CredentialNames,
    /// The account its engines call models as, once the composition handed it over.
    account: OnceLock<Arc<AccountLink>>,
    /// The connectors its engines run, once the composition handed them over.
    connectors: OnceLock<Arc<dyn ConnectorCredentials>>,
}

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

    fn connectors_at_a_start(
        &self,
        epoch: AccountEpoch,
    ) -> Result<Vec<CredentialRefEntry>, ConnectorCredentialsUnavailable> {
        self.connectors.get().ok_or(ConnectorCredentialsUnavailable)?.entries_at_a_start(epoch)
    }

    /// Whose rules an engine of `epoch` goes by.
    fn policy_account(&self, epoch: AccountEpoch) -> Result<AccountPartition, StartFailure> {
        let account = self.account.get().ok_or_else(|| StartFailure::clean("engine-not-wired"))?;
        Ok(account_partition(account.account_id(epoch).as_ref()))
    }
}

/// What counts for one engine now, by the owners of its credentials, and its pipe.
struct CredentialsOf<'a> {
    engine: &'a KnownEngine,
    sources: &'a CredentialSources,
}

impl CredentialPipe for CredentialsOf<'_> {
    fn models(&self) -> Result<Option<ModelAccess>, NoTable> {
        self.sources.models(self.engine.account_epoch).map_err(|_| NoTable)
    }

    fn connectors(&self) -> Result<Vec<CredentialRefEntry>, NoTable> {
        self.sources.connectors(self.engine.account_epoch).map_err(|_| NoTable)
    }

    fn push(&self, snapshot: CredentialsSnapshot) -> Result<Confirmation, NoTable> {
        let (process, _) = self.engine.running.get().ok_or(NoTable)?;
        let pushed = process.push_credentials(snapshot).map_err(|_| NoTable)?;
        Ok(Arc::new(move |limit| pushed.wait(limit)))
    }

    fn reload(&self, revision: u64) {
        if let Some((process, _)) = self.engine.running.get() {
            process.notify(&HostNotice::Reload(EngineReload::Credentials { revision })).ok();
        }
    }

    fn is_gone(&self) -> bool {
        self.engine.is_gone()
    }

    fn rest(&self, time: Duration) {
        self.engine.rest(time);
    }
}

/// How long an answer about leaving the fence may take. The engine waits for five seconds and keeps the
/// call in its fence then, so a yes that comes later would be about nothing.
const UNFENCE_ANSWER: Duration = Duration::from_secs(4);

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
    /// Who writes them now, of all the engines of this data root.
    tool_settings: Arc<ToolSettings>,
    /// What it writes under now; `None` where this system has no fence.
    fence: Mutex<Option<WriteFence>>,
    sessions: Mutex<EngineSessions>,
    work: Mutex<EngineWork>,
    /// Decides about its connections, where they are held.
    egress: Option<Arc<EgressDesk>>,
    /// The folders it has opened that nobody was told of yet, by its own names for them.
    opened: Mutex<VecDeque<String>>,
    /// How often it opened each folder, by its own names for them.
    openings: Mutex<BTreeMap<String, u32>>,
    /// The chats it was told of that nobody attends.
    unattended: Mutex<BTreeSet<SessionId>>,
    /// What it calls models and its connectors with.
    credentials: EngineCredentials,
    /// The variables it was started with, and those of its shells.
    variables: Variables,
    /// What its shells install; `None` where it has no fence or no proxy.
    packages: Option<PackageCommands>,
    /// Itself, once it runs.
    running: OnceLock<(ManagedEngineProcess, EngineConnectionHandle)>,
    /// The sign of life whose words about the packages the host took in last.
    told: Mutex<Option<EngineHeartbeat>>,
    /// The user's own endpoints as they were before it started, which is when it reads them.
    endpoints: FileMark,
    gone: Mutex<bool>,
    /// It runs by now, or it is gone.
    moved: Condvar,
    /// Held while what ran for it is put away.
    put_away: Mutex<()>,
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

    /// Ends what it set going beside its own process: what of the tool settings is still being written and its
    /// installations, which have until `until`, its connectors and what was brought here for its documents, which have the
    /// time each of them says.
    fn put_away(&self, until: Instant) -> EndState {
        let _alone = lock(&self.put_away);
        self.close_packages();
        let settings = self.tool_settings.end(self.generation, until);
        let left = until.saturating_duration_since(Instant::now());
        let installs = self.packages.as_ref().map_or(EndState::Ended, |packages| packages.have_ended(left));
        let connectors = self.launches.close();
        let documents = self.documents.as_ref().map_or(EndState::Ended, |documents| documents.close());
        settings.and(installs).and(connectors).and(documents)
    }

    /// Whether it was started for somebody else, or for another endpoint of the platform, than `models` is for.
    fn is_of_another(&self, models: &ModelAccess, sources: &CredentialSources) -> bool {
        sources.policy_account(self.account_epoch).ok() != Some(self.policy_account.clone())
            || self.credentials.is_for_another(models)
    }

    fn asking(&self) -> AskingEngine {
        let Self { generation, account_epoch, .. } = *self;
        AskingEngine { generation, account_epoch, fence: lock(&self.fence).clone() }
    }

    fn is_gone(&self) -> bool {
        *lock(&self.gone)
    }

    /// From here on nobody waits for it any more.
    fn goes(&self) {
        *lock(&self.gone) = true;
        self.moved.notify_all();
    }

    /// It runs from here on, for whoever waited for that.
    fn runs(&self, process: ManagedEngineProcess, connection: EngineConnectionHandle) {
        self.running.set((process, connection)).ok();
        // Whoever looked before this waits by now.
        drop(lock(&self.gone));
        self.moved.notify_all();
    }

    /// For whoever tries something with it once more after a while: `time`, or until it is gone.
    fn rest(&self, time: Duration) {
        let rested = self.moved.wait_timeout_while(lock(&self.gone), time, |is_gone| !*is_gone);
        drop(rested.unwrap_or_else(PoisonError::into_inner));
    }

    /// Whether `beat` says of the published list it goes by, or of the plugins it would not run, what the host does not
    /// know yet.
    fn is_news(&self, beat: &EngineHeartbeat) -> bool {
        let told = lock(&self.told);
        let told = told.as_ref().map(|told| (told.revision, &told.refusals));
        told != Some((beat.revision, &beat.refusals))
    }

    /// It ended before anybody began with `asked`. What was reserved for that as it asked is free again.
    fn never_began(&self, asked: &SidecarInbound) {
        if let SidecarInbound::ConnectorLaunch(asked @ ConnectorLaunchRequest::ContainerStart { identity, .. }) = asked
        {
            self.launches.ended(LaunchHolding::Container, identity);
            // Given back, it is not made any more: whoever is about to finds that, and lets its place go.
            let (report, may_write): (_, &dyn Fn(&Path) -> bool) = (Arc::new(|_| ()), &|_| false);
            self.launches.answer(asked, &AskingLaunch { programs: &|_| None, report, may_write, opens: &|| None });
        }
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
        let is_neither = |is_gone: &mut bool| !*is_gone && self.running.get().is_none();
        drop(self.moved.wait_while(lock(&self.gone), is_neither).unwrap_or_else(PoisonError::into_inner));
        let (process, _) = self.running.get()?;
        Some(Arc::new(process.open_stream().ok()?))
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
/// answer (before the host took over, or once it is gone) is told so in its own words, so the engine
/// never waits for an answer that will not come, and nothing is reported as done.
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
    changes: PackageChanges,
    tool_settings: Arc<ToolSettings>,
    /// What the thread that reads a pipe must not wait for.
    line: Arc<Line<Asked, Heard>>,
    /// Those who come for it. The line says how many, so nobody it calls finds no place.
    crew: Crew,
    /// Itself, for what the crew does for it. That keeps no data root from being given up.
    own: Weak<Self>,
}

/// How much is done for the engines at once of what may take minutes. What they ask beyond that waits for its turn. A quarter
/// as many places more are for what they wait only seconds for.
const MOST_AT_ONCE: usize = 256;

/// The host's answers and their leave for one of them; `None` before the host took over and while its data root is
/// cleared.
type Leave = Option<(SidecarAnswers, AdmittedAnswer)>;

/// What an engine waits for.
enum Asked {
    Question(Box<Question>),
    /// This one is to have the credentials it had to load without, or that moved since.
    Credentials(Arc<KnownEngine>),
}

/// Who said a word, and the leave to take it in, both as it was heard.
struct Heard {
    /// `None` for what is said of all of them.
    engine: Option<Arc<KnownEngine>>,
    leave: Leave,
}

impl Heard {
    fn take_in(self, word: EngineWord, desk: &Weak<EngineDesk>) {
        match (word, self.engine, self.leave) {
            (EngineWord::Loaded(change), _, Some((answers, admitted))) => answers.packages_loaded(&admitted, change),
            (EngineWord::NotLoaded(change), _, Some((answers, admitted))) => {
                answers.packages_not_loaded(&admitted, change);
            }
            (EngineWord::ConnectorsMoved, ..) => {
                if let Some(desk) = desk.upgrade() {
                    desk.connectors_moved();
                }
            }
            (EngineWord::Lives(beat), Some(engine), Some((answers, admitted))) => {
                // What the host could not take in is news again with the next one.
                if engine.is_news(&beat) && answers.engine_says(&admitted, engine.generation, &beat) {
                    *lock(&engine.told) = Some(beat);
                }
            }
            (EngineWord::Language(said), Some(engine), Some((answers, admitted))) => {
                answers.language_services(&admitted, engine.generation, iter::once(said));
            }
            (EngineWord::CloudTask(said), Some(engine), Some((answers, admitted))) => {
                answers.cloud_task_answered(&admitted, engine.generation, &said);
            }
            (EngineWord::LaunchStopped(start), Some(engine), _) => engine.launches.look_into(&start),
            // The next engine tells the chat again of a check that was not settled by this one.
            (EngineWord::Check(location, admission), Some(engine), Some(_)) if !engine.is_gone() => {
                if let Some(documents) = &engine.documents {
                    documents.admitted(&location, &admission);
                }
            }
            (EngineWord::ChecksGoOn, Some(engine), Some(_)) => {
                if let Some(documents) = &engine.documents {
                    documents.go_on_with_checks();
                }
            }
            // The host takes nothing in while its data root is cleared.
            _ => {}
        }
    }
}

/// One question on its way, with everything its answer needs.
struct Question {
    answers: Leave,
    engine: Arc<KnownEngine>,
    desk: Weak<EngineDesk>,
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
        let engine = &self.engine;
        let known = match (&self.message, &self.answers) {
            (SidecarInbound::Credentials, _) => {
                let Some(sources) = self.desk.upgrade().map(|desk| Arc::clone(&desk.credentials)) else { return };
                let goes_without = engine.credentials.tell(&CredentialsOf { engine, sources: &sources }, |answer| {
                    self.reply.send(&HostReply::Credentials(answer)).ok();
                });
                if goes_without && let Some(desk) = self.desk.upgrade() {
                    desk.recover(engine);
                }
                return;
            }
            (SidecarInbound::PinnedFile(asked), _) => {
                let progress = |progress| drop(self.reply.progress(&progress));
                Some(HostReply::PinnedFile(engine.launches.file(self.reply.request(), asked, &progress)))
            }
            (SidecarInbound::ConnectorLaunch(asked), answers) => {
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
            (SidecarInbound::NetworkActivity(report), _) => {
                Some(HostReply::NetworkActivity(engine.confirm(report.clone())))
            }
            (SidecarInbound::PackageManager(asked), _) => {
                Some(HostReply::PackageManager(engine.package_manager(asked)))
            }
            (SidecarInbound::ToolPolicyWrite(asked), Some((answers, admitted))) => {
                let write = || answers.write_tool_policy(admitted, &engine.tool_policy, asked);
                Some(HostReply::ToolPolicyWrite(engine.tool_settings.write(engine.generation, asked, write)))
            }
            (SidecarInbound::Document(asked), Some((answers, admitted))) => {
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
            (SidecarInbound::Unfence(asked), Some((answers, admitted))) => {
                let sessions = || lock(&engine.sessions).clone();
                let decided = answers.unfence(admitted, &engine.asking(), asked, || engine.origin(asked), sessions);
                if decided.0.is_ok() {
                    engine.tell_user_proxy();
                }
                // Later than that nobody waits for it.
                (self.asked_at.elapsed() < UNFENCE_ANSWER).then_some(HostReply::Unfence(decided))
            }
            (asked, Some((answers, admitted))) => {
                let docker = || engine.launches.docker_state(&|place| engine.reaches(place));
                answers.answer_admitted(admitted, &engine.asking(), asked).map(|answer| answer.with_docker(docker))
            }
            _ => None,
        };
        self.send(known);
    }

    /// Tells the engine what is known, or that nobody can answer. One that ended meanwhile needs no answer.
    fn send(self, known: Option<HostReply>) {
        if let Some(answer) = known.or_else(|| HostReply::not_served(&self.message))
            && !self.engine.is_gone()
        {
            self.reply.send(&answer).ok();
        }
    }
}

/// Among the runtimes of a data root: what the computer driver keeps.
const COMPUTER_DRIVER: &str = "computer-use";

/// The folder of the packages an installation comes with, beside its entry.
const PREINSTALLED_PACKAGES: &str = "catalog-v2";

const NOT_READY: &str = "the engine is still starting";

impl EngineDesk {
    /// The desk of the data root of `ownership`, where `most` are at work for the engines at once.
    fn new(ownership: &RootOwnership, secrets: PathBuf, clock: Arc<dyn ClockPort>, most: usize) -> Arc<Self> {
        let names = CredentialNames::below(secrets);
        let credentials = CredentialSources { names, account: OnceLock::new(), connectors: OnceLock::new() };
        Arc::new_cyclic(|own| Self {
            ownership: ownership.clone(),
            watcher: Mutex::default(),
            answers: OnceLock::new(),
            credentials: Arc::new(credentials),
            diagnostics: OnceLock::new(),
            clock,
            engines: Mutex::default(),
            ending: Arc::default(),
            changes: PackageChanges::default(),
            tool_settings: Arc::default(),
            line: Arc::new(Line::new(most).keeping(most / 4)),
            crew: Crew::new("codepuppy-engine-answer", usize::MAX),
            own: own.clone(),
        })
    }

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

    /// Has the host settle whose the names are in what the user wrote by now. Returns what an engine that starts may read
    /// of it.
    fn settle_names(&self) -> MayRead {
        self.admitted().map_or(MayRead::All, |(answers, admitted)| answers.settle_names(&admitted))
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
        for engine in &self.running() {
            if !engine.credentials.was_told(&CredentialsOf { engine, sources: &self.credentials }) {
                self.recover(engine);
            }
        }
    }

    /// Has `engine` given the credentials it had to load without, or that moved since.
    fn recover(&self, engine: &Arc<KnownEngine>) {
        if engine.credentials.is_to_recover() {
            self.asks(engine, Asked::Credentials(Arc::clone(engine)));
        }
    }

    fn running(&self) -> Vec<Arc<KnownEngine>> {
        lock(&self.engines).values().cloned().collect()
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
        self.changes.ended(engine.generation);
        engine.goes();
        engine.vouch();
        self.waits_no_more(engine);
        self.ending.tell(&ending)
    }

    /// `engine` is gone. What it left waiting is given up, and nobody hears of that.
    fn waits_no_more(&self, engine: &KnownEngine) {
        for left in self.line.ended(engine.generation) {
            if let Turn::Asked(Asked::Question(question)) = left {
                engine.never_began(&question.message);
            }
        }
    }

    /// `engine` could not load its configuration again for `change`.
    fn not_loaded(&self, engine: &KnownEngine, change: u64) {
        self.changes.could_not(engine.generation);
        self.hears(None, EngineWord::NotLoaded(change));
    }

    /// Tells the host which change of the packages every engine works by.
    fn tell_loaded(&self) {
        if let Some(change) = self.changes.all_have() {
            self.hears(None, EngineWord::Loaded(change));
        }
    }

    /// The host takes in `word` beside whoever heard it: from `engine`, or `None` of all of them.
    fn hears(&self, engine: Option<&Arc<KnownEngine>>, word: EngineWord) {
        let heard = Heard { engine: engine.cloned(), leave: self.admitted() };
        self.come(self.line.hears(engine.map(|engine| engine.generation), word, heard));
        self.look_whether_gone(engine);
    }

    /// `engine` has `asked` done beside whoever reads its pipe, as soon as it is its turn.
    fn asks(&self, engine: &Arc<KnownEngine>, asked: Asked) {
        let takes_minutes = matches!(&asked, Asked::Question(question) if question.message.takes_minutes());
        let by = engine.generation;
        self.come(if takes_minutes { self.line.asks_for_minutes(by, asked) } else { self.line.asks(by, asked) });
        self.look_whether_gone(Some(engine));
    }

    /// One that ended while it still asked or said something waits for nothing either.
    fn look_whether_gone(&self, engine: Option<&Arc<KnownEngine>>) {
        if let Some(engine) = engine.filter(|engine| engine.is_gone()) {
            self.waits_no_more(engine);
        }
    }

    /// Has somebody come for what waits, where that `is_called` for.
    fn come(&self, is_called: bool) {
        if !is_called {
            return;
        }
        let (desk, line) = (self.own.clone(), Arc::clone(&self.line));
        let serves = move || {
            line.serve(|turn| match turn {
                Turn::Asked(Asked::Question(question)) => question.answer(),
                Turn::Asked(Asked::Credentials(engine)) => {
                    if let Some(sources) = desk.upgrade().map(|desk| Arc::clone(&desk.credentials)) {
                        engine.credentials.recover(&CredentialsOf { engine: &engine, sources: &sources });
                    }
                }
                Turn::Said(word, heard) => heard.take_in(word, &desk),
            });
        };
        let (desk, line) = (self.own.clone(), Arc::clone(&self.line));
        self.crew.begin(serves, move |undone| match undone {
            // Without a thread now it waits on. Every sign of life of an engine has somebody look again.
            Undone::Refused(_) => line.nobody_comes(),
            Undone::BrokeOff => {
                if let Some(desk) = desk.upgrade() {
                    desk.come(line.calls());
                }
            }
        });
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
        let Some(reply) = reply else {
            match (message, engine) {
                (SidecarInbound::Heartbeat(beat), Some(engine)) => {
                    self.come(self.line.calls());
                    if engine.is_news(&beat) {
                        self.hears(Some(&engine), EngineWord::Lives(beat));
                    }
                }
                (SidecarInbound::CredentialsUnavailable, Some(engine)) => self.recover(&engine),
                (SidecarInbound::FolderReady(ready), Some(engine)) => {
                    *lock(&engine.openings).entry(ready.directory.clone()).or_default() += 1;
                    lock(&engine.opened).push_back(ready.directory);
                }
                (SidecarInbound::CloudRunAdmitted(said), Some(engine)) => {
                    self.hears(Some(&engine), EngineWord::CloudTask(said));
                }
                (SidecarInbound::LanguageService(report), Some(engine)) => {
                    self.hears(Some(&engine), EngineWord::Language(report));
                }
                (SidecarInbound::Reloaded(report), Some(engine)) => match (report.request, report.outcome) {
                    (EngineReload::Packages { change }, ReloadOutcome::Reloaded) => {
                        self.changes.taken_up(engine.generation, change);
                        self.tell_loaded();
                    }
                    (EngineReload::Packages { change }, ReloadOutcome::Failed) => self.not_loaded(&engine, change),
                    (EngineReload::Packages { .. }, ReloadOutcome::Waiting) | (EngineReload::Credentials { .. }, _) => {
                    }
                },
                (SidecarInbound::LaunchChanged(snapshot), Some(engine)) => {
                    if engine.launches.changed(&snapshot) {
                        self.hears(Some(&engine), EngineWord::LaunchStopped(snapshot.identity));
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
                    self.hears(Some(&engine), EngineWord::Check(location, admission));
                }
                _ => {}
            }
            return;
        };
        // One that ended meanwhile needs no answer.
        let Some(engine) = engine else { return };
        let (mut answers, asked_at) = (self.admitted(), Instant::now());
        let documents = engine.documents.as_ref();
        if let (SidecarInbound::Document(asked), Some(documents), Some(_)) = (&message, documents, &answers) {
            // Here, so that a folder that is closed and opened again is open in the end.
            if let Some(answer) = documents.at_once(asked) {
                reply.send(&HostReply::Document(answer)).ok();
                if matches!(asked, DocumentRequest::ReadyRegister { .. }) {
                    self.hears(Some(&engine), EngineWord::ChecksGoOn);
                }
                return;
            }
        }
        if let (SidecarInbound::Document(DocumentRequest::RenderPage { .. }), Some(documents), Some(_)) =
            (&message, documents, &answers)
        {
            // Here, so that nothing that takes it back is read before it.
            documents.pages().awaits(reply.request());
        }
        if let SidecarInbound::PinnedFile(_) = &message {
            // Here, so that nothing that takes it back is read before it.
            engine.launches.awaits(reply.request());
            // It may be on its way for minutes, which nothing of the host waits for.
            answers = None;
        }
        if let SidecarInbound::ConnectorLaunch(ConnectorLaunchRequest::ContainerStart { identity, .. }) = &message {
            // So is an image, and a Docker that has to be opened first.
            engine.launches.awaits_container(identity);
            answers = None;
        }
        let call = match (&message, &answers) {
            // Here, so that nothing that takes it back is read before it.
            (SidecarInbound::CloudCall(_), Some((answers, _))) => {
                Some(answers.accept_cloud_call(generation, reply.request(), engine.account_epoch))
            }
            _ => None,
        };
        let (asks, desk) = (Arc::clone(&engine), self.own.clone());
        let question = Question { answers, engine, desk, asked_at, message, call, reply };
        self.asks(&asks, Asked::Question(Box::new(question)));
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

/// What the engine was handed by a projection that came to `outcome`.
fn handed(outcome: &ProjectionOutcome) -> Result<HandOver, StartFailure> {
    match outcome {
        ProjectionOutcome::WriteFailed(_) => Err(StartFailure::clean("engine-config-unwritable")),
        ProjectionOutcome::Written => Ok(HandOver::Changed),
        ProjectionOutcome::Unchanged | ProjectionOutcome::KeptLastGood { .. } => Ok(HandOver::Same),
    }
}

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

/// How often an engine that starts reads once more what the user wrote since it was settled whose the names in it are.
const WRITTEN_SINCE: u32 = 3;

/// What an engine that starts has read of the packages.
struct ReadAtStart {
    /// The change they are as they were with, or later.
    changes: u64,
    packages: PublishedList,
    /// Nobody could say what is installed.
    is_unlisted: bool,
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
        let clock: Arc<dyn ClockPort> = Arc::new(SystemClock::new());
        let secrets = layout.path(LayoutKey::Secrets).to_path_buf();
        let desk = EngineDesk::new(ownership, secrets, Arc::clone(&clock), MOST_AT_ONCE);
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

    /// What the engine reads around the user's own configuration: the skills and the commands the application comes with
    /// and the skills in `installed` below it, and `builtin` above it, which is what the user decided on the pages.
    fn layers(&self, installed: BTreeSet<String>, builtin: Map<String, Value>) -> Result<ConfigLayers, StartFailure> {
        let factory = self.config.install.factory_skills().iter().map(|skills| text(skills)).collect::<Vec<_>>();
        let factory = factory.into_iter().collect::<Result<Vec<_>, _>>()?;
        let skills: Vec<_> = factory.into_iter().chain(installed).chain([PROJECT_SKILLS.to_owned()]).collect();
        let commands = Value::Object(factory_commands());
        let below = [(String::from("skills"), Value::from(skills)), (String::from("commands"), commands)];
        Ok(ConfigLayers { below: below.into_iter().collect(), above: builtin })
    }

    /// Hands the user's own configuration as it is now to the engine, which reads a copy of it, with `layers` around it.
    /// One that is broken leaves what the last one that was not said. `None` where others are on in it than are `settled`.
    fn hand_over_settled(
        &self,
        settled: &BTreeMap<String, Sha256Digest>,
        layers: &ConfigLayers,
    ) -> Result<Option<HandOver>, StartFailure> {
        self.user_config.project_settled(settled, layers).map(|report| handed(&report.outcome)).transpose()
    }

    /// Hands the engine what is installed now, around what it has of the user's configuration: whose the names are that
    /// they wrote since is for the host to settle first, which has it handed over then
    /// ([`EngineActivatorPort::hand_over_configuration`]). While nobody can say what is installed, the engine keeps what
    /// it has.
    fn hand_over_packages(&self, builtin: Map<String, Value>) -> Result<HandOver, StartFailure> {
        let layers = self.layers(live_packages(&self.layout)?.skill_folders(), builtin)?;
        handed(&self.user_config.renew_layers(&layers))
    }

    /// Hands an engine that starts what it `may_read` of the user's own configuration, with `layers` around it. `None`
    /// where they wrote something else since that was settled: nothing was handed over.
    fn hand_over_at_start(&self, may_read: &MayRead, layers: &ConfigLayers) -> Result<Option<HandOver>, StartFailure> {
        match may_read {
            MayRead::All => handed(&project_user_engine_config(&self.user_config, Some(layers)).outcome).map(Some),
            MayRead::Settled(names) => self.hand_over_settled(names, layers),
            MayRead::WhatOthersHave => handed(&self.user_config.renew_for_start(layers)).map(Some),
        }
    }

    /// Reads the packages for the engine of `generation`, which starts, and hands it what goes with them. `settle` says
    /// what it may read of what the user wrote. Where they write something else before that is handed over, all of it is
    /// done again: the engine has what they wrote last, and no name in it is that of a package as well.
    fn reads_at_start(
        &self,
        generation: EngineGeneration,
        mut settle: impl FnMut() -> MayRead,
    ) -> Result<ReadAtStart, StartFailure> {
        let mut again = 0..WRITTEN_SINCE;
        loop {
            // Before it counts as one that starts: what the others have to load for that, this one reads already.
            let may_read = settle();
            let changes = self.desk.changes.starts(generation);
            // The first start may come before the host needed its packages, and this one needs their credentials.
            let builtin = self.desk.builtin_config();
            self.desk.tell_nothing_installed();
            let listed = live_packages(&self.layout);
            let is_unlisted = listed.is_err();
            let packages = listed.unwrap_or_default();
            let layers = self.layers(packages.skill_folders(), builtin)?;
            if self.hand_over_at_start(&may_read, &layers)?.is_none() {
                if again.next().is_some() {
                    continue;
                }
                // Whoever goes on writing keeps no engine from starting: another reads that with the next message.
                handed(&self.user_config.renew_layers(&layers))?;
            }
            return Ok(ReadAtStart { changes, packages, is_unlisted });
        }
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

    fn bootstrap(
        &self,
        start: &EngineStart,
        install: &EngineInstall,
        prepared: &Prepared,
        proxy_port: Option<u16>,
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
                    .names
                    .platform()
                    .ok_or_else(|| StartFailure::clean("engine-path-not-unicode"))?,
                // Said once it is known what it calls models with.
                model_proxy_base_url: None,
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
        let models = self.models_of(start.account_epoch)?;
        // Without a fence every tool writes where it always did.
        let tools = fence.as_ref().map(|_| tool_variables(&prepared.data_root, &prepared.home)).unwrap_or_default();
        let tools = tools.into_iter().chain(program_folders(&self.layout)).collect();
        let tools = PackageManagerEnvironment::new(tools).map_err(|_| refused())?;
        let mut bootstrap = self.bootstrap(start, install, &prepared, proxy_port, &account)?;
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
        // As late as can be: the engine is told of a change only once it is known.
        let connectors = sources.connectors_at_a_start(start.account_epoch).ok();
        let (credentials, given) = EngineCredentials::at_start(&sources.names, models, connectors)
            .ok_or_else(|| StartFailure::clean("engine-credentials-refused"))?;
        bootstrap.platform.model_proxy_base_url = given.endpoint().map(ToString::to_string);
        let mut known = KnownEngine {
            generation: start.generation,
            account_epoch: start.account_epoch,
            policy_account: account,
            taken_back,
            launches,
            documents,
            tool_policy: Path::new(prepared.data.as_str()).join(TOOL_POLICY_FOLDER),
            tool_settings: Arc::clone(&self.desk.tool_settings),
            fence: Mutex::new(writes),
            sessions: Mutex::default(),
            work: Mutex::default(),
            egress: self.egress.get().and_then(|egress| egress.desk()),
            opened: Mutex::default(),
            openings: Mutex::default(),
            unattended: Mutex::default(),
            credentials: given,
            variables: Variables::new(),
            packages: None,
            running: OnceLock::new(),
            told: Mutex::default(),
            endpoints: FileMark::of(self.layout.path(LayoutKey::CustomProviders)),
            gone: Mutex::default(),
            moved: Condvar::new(),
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
                let reason = failure.cause.breaks_off_loading().filter(|_| !start.cancel.is_cancelled());
                if let Some(reason) = reason {
                    self.desk.start_broke(start.generation, reason);
                }
                failure.cause.code()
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
        self.known.credentials.push(&CredentialsOf { engine: &self.known, sources: &self.credentials }, limit)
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
        // It starts beside what is still there of those before it, which is told so once more.
        self.desk.ending.tell_aside();
        if self.desk.ownership.end_left_behind(self.config.limits.drain) != EndState::Ended {
            return Err(StartFailure::clean(StartError::PredecessorRunning.code()));
        }
        // Before anything is written: nothing is for one that cannot start.
        self.installed()?;
        let read = self.reads_at_start(start.generation, || self.desk.settle_names());
        read.and_then(|read| self.start_with_packages(start, &read)).inspect_err(|_| {
            // One that does not start has nothing to take up.
            self.desk.changes.ended(start.generation);
            self.desk.tell_loaded();
        })
    }

    /// Starts an engine that has `read` the packages.
    fn start_with_packages(&self, start: &EngineStart, read: &ReadAtStart) -> Result<EngineRuntimePorts, StartFailure> {
        let Plan { mut spec, known, fence } = self.plan(start)?;
        known.launches.ways_to(|| self.connector_addresses(), |_, ways| spec.connector_ways = ways);
        self.write_instructions(SessionCapabilities {
            web_search_killed: spec.bootstrap.web_search_kill_switch,
            cloud_ready: self.desk.cloud_ready(&known.asking()),
            computer_use: has_computer_use(&read.packages),
        })?;
        pin_catalog(&self.layout, start.generation, &known.policy_account, &PlatformWriteHardening)
            .map_err(|_| StartFailure::clean("engine-catalog-unwritable"))?;
        let copied = self.chats.back_up_before_change(&self.config.install.migrations(), self.clock.now_utc());
        copied.map_err(|_| StartFailure::clean(CHATS_NOT_COPIED))?;
        rotate_engine_log(&engine_logs(&self.storage), self.clock.now_utc());
        // Preparing it took a while.
        self.models_of(start.account_epoch)?;
        // It asks its host while it starts already.
        let known = Arc::new(known);
        self.desk.tool_settings.begins(start.purpose, start.generation);
        lock(&self.desk.engines).insert(start.generation, Arc::clone(&known));
        self.clean_up_beside(&known);
        let started = self.start_unless_cancelled(&spec, start);
        let StartedEngine { process, connection, events, http_ready_at, extension_ready_at, .. } = started
            .inspect_err(|_| {
                let _ = self.desk.forget(&known, Instant::now());
            })?;
        // From here on the host answers for its sessions, and its extension may ask about them.
        known.runs(process.clone(), connection.clone());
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
        if known.credentials.started_without() {
            self.desk.recover(&known);
        }
        let changed = self.desk.changes.last();
        if changed > read.changes || read.is_unlisted {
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
        let is_replaced = self.desk.changes.waits_for_another(known.generation);
        let left = self.desk.forget(&known, deadline);
        lock(&self.running).remove(&instance);
        // The one that takes its place says so once it runs.
        if !is_replaced {
            self.desk.tell_loaded();
        }
        if left == EndState::Ended { StopReport::Released } else { StopReport::Outlived }
    }

    fn left_over(&self) -> EndState {
        self.desk.ending.tell_all()
    }

    fn decisions_written(&self, until: Instant) -> EndState {
        self.desk.tool_settings.have_ended(until)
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
                    desk.hears(None, EngineWord::ConnectorsMoved);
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
        self.reach.containers.work_beside(crew.clone());
        self.crew.set(crew).ok();
    }

    fn draw_pages_with(&self, drawer: Arc<dyn PagePort>) {
        self.page_drawer.set(drawer).ok();
    }

    fn hand_over_configuration(
        &self,
        builtin: Map<String, Value>,
        written: &BTreeMap<String, Sha256Digest>,
    ) -> HandOver {
        if lock(&self.desk.engines).is_empty() {
            return HandOver::NoneRuns;
        }
        let layers = live_packages(&self.layout).and_then(|packages| self.layers(packages.skill_folders(), builtin));
        let handed = layers.and_then(|layers| self.hand_over_settled(written, &layers));
        // What was written since is read by the engine that answers the next message, once that is settled as well.
        handed.ok().flatten().unwrap_or(HandOver::Failed)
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
                engine.is_of_another(&models, sources) || engine.credentials.has_other_keys(&models)
            }
            Aspect::Folders => self.keeps_a_folder(&engine),
            Aspect::Packages => self.desk.changes.is_behind(engine.generation),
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
        let (credentials, of) = (&engine.credentials, CredentialsOf { engine: &engine, sources });
        let Some(models) = models else {
            // It ends for that, and until then carries nothing of whoever is gone.
            credentials.keep_current(&of);
            return;
        };
        if credentials.has_expired(&models) || engine.is_of_another(&models, sources) || self.keeps_a_folder(&engine) {
            return;
        }
        // The credentials of a connector are no reason for another engine: it gets them when they can be told.
        if credentials.keep_current(&of) {
            self.desk.recover(&engine);
        }
    }

    fn load_packages(&self, builtin: Map<String, Value>, is_new: bool) -> Option<u64> {
        let (change, engines) = (self.desk.changes.note(is_new), self.desk.running());
        if engines.is_empty() {
            return None;
        }
        let handed = self.hand_over_packages(builtin);
        engines.iter().for_each(|engine| self.have_loaded(engine, change, &handed));
        Some(change)
    }

    fn waits_for_another(&self, instance: EngineInstanceId) -> bool {
        self.known(instance).is_some_and(|engine| self.desk.changes.waits_for_another(engine.generation))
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
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_engine::sidecar_wire::{
        LaunchIdentity, PermissionCache, PermissionOutcome, PluginRefusal, ReloadReport,
    };
    use codepuppy_platform::StopOutcome;

    use super::super::terminals::tests::sh;
    use super::*;

    /// What answers the engines of a data root of its own at `root`, `most` at once, before the host took over.
    fn desk(root: &Path, most: usize) -> Arc<EngineDesk> {
        let ownership = codepuppy_platform::claim_root(root).unwrap().unwrap();
        EngineDesk::new(&ownership, PathBuf::new(), Arc::new(SystemClock::new()), most)
    }

    /// An engine that starts.
    fn engine(generation: EngineGeneration) -> KnownEngine {
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new("/nowhere").unwrap() };
        let files = Arc::new(PinnedFiles::new(PathBuf::new(), &resolve_data_layout(&layout).unwrap(), None));
        let computer = ComputerDriver::new(DriverPlan::of(PathBuf::new(), PathBuf::new(), None), || false, None);
        let reach = LocalReach::new(DockerPlan::at(Vec::new(), Box::new(|| false), PathBuf::new()));
        let names = CredentialNames::below(PathBuf::new());
        let credentials = EngineCredentials::at_start(&names, ModelAccess::default(), None).unwrap();
        KnownEngine {
            generation,
            account_epoch: AccountEpoch::new(0),
            policy_account: AccountPartition::Anonymous,
            taken_back: 0,
            launches: Arc::new(Launches::new(files, None, PathBuf::new(), None, computer, reach)),
            documents: None,
            tool_policy: PathBuf::new(),
            tool_settings: Arc::default(),
            fence: Mutex::default(),
            sessions: Mutex::default(),
            work: Mutex::default(),
            egress: None,
            opened: Mutex::default(),
            openings: Mutex::default(),
            unattended: Mutex::default(),
            credentials: credentials.1,
            variables: Variables::new(),
            packages: None,
            running: OnceLock::new(),
            told: Mutex::default(),
            endpoints: FileMark::of(Path::new("")),
            gone: Mutex::default(),
            moved: Condvar::new(),
            put_away: Mutex::default(),
        }
    }

    /// An engine that runs for the host of `answers`, whose extension says what the test does.
    pub(crate) struct ReportingEngine(Arc<EngineDesk>);

    impl ReportingEngine {
        const GENERATION: EngineGeneration = EngineGeneration::new(1);

        pub(crate) fn new(root: &Path, answers: SidecarAnswers) -> Self {
            let root = prepare_engine_directory(root).unwrap();
            let desk = desk(Path::new(root.as_str()), 8);
            desk.answers.set(answers).ok();
            desk.changes.starts(Self::GENERATION);
            lock(&desk.engines).insert(Self::GENERATION, Arc::new(engine(Self::GENERATION)));
            Self(desk)
        }

        /// The packages changed; it is asked to load them again.
        pub(crate) fn is_asked(&self, is_new: bool) -> u64 {
            self.0.changes.note(is_new)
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
        let place = own_executable().unwrap().with_extension("unread-list");
        // What an earlier run of this program left there would be the list the engine has already.
        sh(r#"rm -rf "$1""#, &place);
        let root = folder(&place, "data");
        let root_of = DataRoot::new(root.as_str()).unwrap();
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: root_of };
        let config = ManagedEngineConfig::bundled(&resolve_data_layout(&layout).unwrap());
        let ownership = codepuppy_platform::claim_root(Path::new(root.as_str())).unwrap().unwrap();
        let roots = EngineStorageRoots::IsolatedUnderDataRoot;
        let activator = ManagedEngineActivator::new(&layout, &roots, config, &ownership).unwrap();
        let known = Arc::new(engine(EndingEngine::GENERATION));
        activator.desk.changes.starts(known.generation);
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
        let reads = |what: &str| {
            use codepuppy_engine::projection::EngineConfigStore;
            let Ok(RawReadOutcome::Bytes(bytes)) = activator.user_config.read_last_good() else { panic!("written") };
            String::from_utf8(bytes).unwrap().contains(what)
        };
        let seen = || reads(&skills);
        let hands_over = || activator.hand_over_configuration(Map::new(), &written_in(&activator));
        published(&list.to_string());
        let whole = (hands_over(), seen());
        published("");
        let unread = (hands_over(), seen());
        activator.load_packages(Map::new(), false);
        let has_failed = activator.desk.changes.is_behind(known.generation);
        let after = seen();
        published("no list");
        let damaged = (hands_over(), seen());
        assert_eq!(
            (whole, unread, (has_failed, after), damaged),
            ((HandOver::Changed, true), (HandOver::Failed, true), (true, true), (HandOver::Changed, false))
        );

        // Red where a change of the packages hands over the file of the user too, before the host knows whose the names of
        // the connectors in it are.
        published(&list.to_string());
        let written = r#"{ "mcp": { "servers": { "written-since": { "url": "https://mcp.example.test" } } } }"#;
        sh(&format!("cat > \"$1\" <<'EOF'\n{written}\nEOF"), activator.layout.path(LayoutKey::Config));
        activator.load_packages(Map::new(), false);
        assert_eq!((seen(), reads("written-since")), (true, false));
        assert!(activator.user_config.is_written_since(), "the next message is answered by an engine that reads it");
        assert_eq!((hands_over(), reads("written-since")), (HandOver::Changed, true));

        // Red where an engine that starts reads that file though a name in it has yet to change hands, or counts as behind
        // for that: the next message would have yet another one start.
        let written = written.replace("written-since", "written-much-later");
        sh(&format!("cat > \"$1\" <<'EOF'\n{written}\nEOF"), activator.layout.path(LayoutKey::Config));
        assert!(activator.user_config.is_written_since());
        activator.reads_at_start(EngineGeneration::new(7), || MayRead::WhatOthersHave).unwrap();
        assert_eq!((reads("written-much-later"), activator.user_config.is_written_since()), (false, false));
        assert_eq!((hands_over(), reads("written-much-later")), (HandOver::Changed, true));

        // Red where what they write while an engine starts, after it was settled whose the names are, is read by that
        // engine all the same, or is left to another one: it is settled as well first.
        let before = written_in(&activator);
        let writes = |name: &str| {
            let written = written.replace("written-much-later", name);
            sh(&format!("cat > \"$1\" <<'EOF'\n{written}\nEOF"), activator.layout.path(LayoutKey::Config));
        };
        let mut settled = Vec::new();
        let settle = || {
            settled.push(reads("written-meanwhile"));
            if settled.len() == 1 {
                writes("written-meanwhile");
                return MayRead::Settled(before.clone());
            }
            MayRead::Settled(written_in(&activator))
        };
        activator.reads_at_start(EngineGeneration::new(8), settle).unwrap();
        assert_eq!((settled, reads("written-meanwhile")), (vec![false, false], true));
        assert!(!activator.user_config.is_written_since(), "the next message is answered by the same engine");

        // Nobody who goes on writing keeps an engine from starting, and none has any of that before it is settled.
        writes("written-at-last");
        assert_eq!(activator.hand_over_configuration(Map::new(), &before), HandOver::Failed);
        activator.reads_at_start(EngineGeneration::new(9), || MayRead::Settled(before.clone())).unwrap();
        assert_eq!((reads("written-at-last"), activator.user_config.is_written_since()), (false, true));
    }

    /// The connectors that are on in what the user wrote, as it is stored.
    fn written_in(activator: &ManagedEngineActivator) -> BTreeMap<String, Sha256Digest> {
        use codepuppy_engine::projection::EngineConfigStore;
        codepuppy_settings::connectors_on(activator.user_config.read_user_config().unwrap()).unwrap()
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

    /// The one place there is belongs to the first engine for as long as that runs. Red where what the second one left
    /// waiting stays there, or a container nobody began with keeps its place: the data root could not be cleared, for that
    /// waits for the leave of everything that is still to be answered and for everything that may still run.
    #[test]
    fn what_waits_for_a_place_ends_with_its_engine_and_gives_back_what_was_reserved() {
        let root = folder(&own_executable().unwrap().with_extension("waits-in-line"), "data");
        let desk = desk(Path::new(root.as_str()), 1);
        let [first, second] = [1, 2].map(|generation| Arc::new(engine(EngineGeneration::new(generation))));
        for known in [&first, &second] {
            lock(&desk.engines).insert(known.generation, Arc::clone(known));
            let message = SidecarInbound::CredentialsUnavailable;
            desk.receive(SidecarCall { generation: known.generation, message, reply: None });
        }
        assert_eq!(desk.crew.at_work(), 1, "nobody comes for the second one, and nobody says no to it");
        assert_eq!(desk.forget(&second, Instant::now()), EndState::Ended);
        assert_eq!(Arc::strong_count(&second), 1, "nothing of it waits any more");

        let start = serde_json::json!({ "image": "", "args": [], "environment": {} });
        let (identity, start) = (EndingEngine::container(), serde_json::from_value(start).unwrap());
        first.launches.awaits_container(&identity);
        let asked = ConnectorLaunchRequest::ContainerStart { identity, start, asked: true };
        assert!(first.launches.contains("/project", "notes"));
        first.never_began(&SidecarInbound::ConnectorLaunch(asked));
        assert!(!first.launches.contains("/project", "notes"));
        assert_eq!(desk.forget(&first, Instant::now()), EndState::Ended);
        let deadline = Instant::now() + Duration::from_secs(20);
        while desk.crew.at_work() > 0 {
            assert!(Instant::now() < deadline, "whoever was at it goes with the last engine");
            thread::yield_now();
        }
    }

    /// A late word of an engine that was let go, or of one that never was, measures nothing.
    #[test]
    fn what_an_engine_measured_counts_only_while_the_host_knows_that_engine() {
        let root = folder(&own_executable().unwrap().with_extension("measured-steps"), "data");
        let desk = desk(Path::new(root.as_str()), 0);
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
        let desk = desk(Path::new(root.as_str()), 0);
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
}
