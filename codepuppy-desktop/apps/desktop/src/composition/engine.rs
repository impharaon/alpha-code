//! The engine as an on-demand resource (ADR-059, design §4.9 RT-04, RT-07, RT-10).
//!
//! Nothing here starts at launch. [`LazyEngine`] registers an [`EngineActivatorPort`] as the driver
//! of the engine category and implements every engine port of the domains over it: the first call
//! that needs the engine starts it once for everybody who is waiting, later calls find it ready,
//! and it is reclaimed when no turn, request or recovery holds it.
//!
//! The adapter that knows how to start and speak to an engine plugs in through
//! [`EngineActivatorPort`] (it owns the whole instance).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_account::AccountService;
use codepuppy_automation::{AutomationEnginePort, EngineRefusal, Question, StageRequest, StagedProbe};
use codepuppy_cloud::RunReturn;
use codepuppy_contracts::entities::{
    AccountEpoch, ApprovalRequestId, CanonicalDirectory, EngineGeneration, EnginePurpose, MessageId,
    PreviewResourceRef, ProjectId, ServerOwner, SessionId, StagedPromptRef,
};
use codepuppy_contracts::layout::{BuildChannel, ResolvedDataLayout};
use codepuppy_contracts::models::{EngineModelFacts, EngineModelRef};
use codepuppy_contracts::ports::{ClockPort, IdMintPort, MonotonicInstant};
use codepuppy_contracts::primitives::{
    AmbiguousCause, EpochFence, LeaseGeneration, LeaseOwner, MutationFailure, ResourceLease,
};
use codepuppy_contracts::runtime::{
    ActivationPolicy, ActivationReason, ActivationRecord, LifecycleScope, RuntimeState, StartupPhase,
};
use codepuppy_contracts::session::{
    ElicitationOwner, ElicitationPrompt, ElicitationRequestId, ElicitationResolution, PromptAdmission,
    PromptSubmissionSnapshot,
};
use codepuppy_contracts::storage::StorageFailure;
use codepuppy_contracts::telemetry::StartupMilestone;
use codepuppy_engine::configuration::HandOver;
pub use codepuppy_engine::life::Aspect;
use codepuppy_engine::life::{Delay, End, Fact, Life, Need, Next};
use codepuppy_engine::managed::RevisionDelivery;
use codepuppy_engine::sidecar_wire::{CredentialRefEntry, PackageLanguageOpen, UnattendedSession};
use codepuppy_engine::{
    EngineApproval, EngineConnectionHandle, EngineElicitation, EngineLiveNotification, EngineReadError, Lineage,
    LiveModelsFileAdapter, RegistersFor, SessionLine, ToolRulesError, ToolRulesOf, TurnLeft, UnattendedDelivery,
};
use codepuppy_extensions::host_code::CodeTools;
use codepuppy_extensions::local_app::{AppState, NeededApp};
use codepuppy_extensions::process::AppPlaces;
use codepuppy_extensions::start::Starts;
use codepuppy_extensions::supervisor::TripReason;
use codepuppy_models::{CatalogError, EngineModelsSnapshot, RegisteredFor, RegistrationSource, StoredModels};
use codepuppy_permissions::ApprovalReplyPort;
use codepuppy_permissions::rules::AccountPartition;
use codepuppy_permissions::tool_inventory::ToolInventory;
use codepuppy_permissions::tool_policy::{KnownRule, ToolPolicyRecord, ToolPolicySelector, ToolRulePlace, ToolRules};
use codepuppy_platform::EndState;
use codepuppy_platform::package_managers::Destination;
use codepuppy_preview::PagePort;
use codepuppy_session::timeline::HistorySnapshot;
use codepuppy_session::{
    CallKind, CallsUnread, ChatListing, ControlFailure, ElicitationReply, EngineControl, EngineControlPort, HeldBack,
    Helper, Looked, NewsOfChat, PromptReceipt, PromptReconcilePort, PromptTransportPort, QueuedProbe, ReconcileOutcome,
    SentCommand, SlashCall, send_prepared,
};
use codepuppy_settings::runtimes::RuntimesPort;
use codepuppy_workspace::{ChatWrites, TurnPatches};

use super::PlatformWriteHardening;
use super::account_link::AccountLink;
use super::documents::SlideKit;
use super::egress::EngineEgress;
use super::local::FENCE_REVISION;
use super::projects::UserProjects;
use crate::application::SidecarAnswers;
use crate::runtime::resource_registry::{CancelFlag, DataRootKey, KeyBase, KeyPart, ScopeField, SlotView};
use crate::runtime::{
    AcquireError, AcquireRequest, Acquisition, Crew, FenceChange, IdleBlocker, Leased, ResourceDriver, ResourceKey,
    ResourceKind, ResourceRegistry, RuntimeDiagnostics, StartContext, StartFailure, StopReport, TaskExecutor,
    ThreadExecutor, WaiterId, WaiterPoll,
};

/// How long one request waits for the engine to become ready.
pub const ENGINE_START_WAIT_MS: u32 = 60_000;
/// How long a turn waits at most for what holds an engine that takes work and runs no turn. A read is over by then. A task
/// of a connector or the slides may go on for minutes, and the turn begins beside them.
const HOLD_WAIT: Duration = Duration::from_secs(3);
/// What an automation run asks for the engine as.
const AUTOMATION_RUN: &str = "automation.run";
/// A message of the user needs the engine.
pub const CONVERSATION_SEND: &str = "conversation.send";
/// What sums a chat up.
const CONVERSATION_COMPACT: &str = "conversation.compact";
/// How long a thread that waits for the work of an engine sleeps between two looks at it.
const WORK_POLL: Duration = Duration::from_millis(10);

/// The registry of this host's on-demand resources. The engine is the one category with a driver;
/// every other category stays dormant until one is registered.
pub type HostResources = ResourceRegistry<EngineRuntimePorts>;

// ── the seam an engine adapter fills ─────────────────────────────────────────────────────────

/// Names one started engine to the activator that started it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EngineInstanceId(pub u64);

/// What one start is for.
#[derive(Clone, Debug)]
pub struct EngineStart {
    pub purpose: EnginePurpose,
    /// The account the engine works for. It is stopped when the account changes.
    pub account_epoch: AccountEpoch,
    /// The generation the new engine has; every start gets a later one.
    pub generation: EngineGeneration,
    /// Set when nobody waits for this start any more.
    pub cancel: CancelFlag,
}

/// The ports of one running engine, as the adapter that started it implements them.
#[derive(Clone)]
pub struct EngineRuntimePorts {
    pub instance: EngineInstanceId,
    pub generation: EngineGeneration,
    pub prompts: Arc<dyn codepuppy_session::Ports>,
    pub control: Arc<dyn EngineControlPort>,
    pub approvals: Arc<dyn ApprovalReplyPort>,
    pub registration: Arc<dyn RegistrationSource>,
    pub automation: Arc<dyn AutomationEnginePort>,
    pub live: Arc<dyn EngineLivePort>,
}

/// What a running engine says by itself, and the reads that make up for what its stream missed.
pub trait EngineLivePort: Send + Sync {
    /// The oldest notification nobody took yet, without waiting for one.
    fn next_notification(&self) -> Option<EngineLiveNotification>;
    /// The stored history of `session`. Waits for the engine, so never on the UI thread.
    fn history(&self, session: &SessionId) -> Result<HistorySnapshot, EngineReadError>;
    /// The approvals `session` waits for. Waits for the engine, so never on the UI thread.
    fn pending_approvals(&self, session: &SessionId) -> Result<Vec<EngineApproval>, EngineReadError>;
    /// Every project the engine keeps with the conversations in it. Waits for the engine, so never on the UI
    /// thread.
    fn chats(&self) -> Result<ChatListing, EngineReadError> {
        self.connection().ok_or(EngineReadError::Refused)?.list_chats()
    }
    /// What the last turn of `session` changed. Waits for the engine, so never on the UI thread.
    fn turn_changes(&self, session: &SessionId) -> Result<TurnPatches, EngineReadError> {
        self.connection().ok_or(EngineReadError::Refused)?.turn_changes(session)
    }
    /// What the tools of `session` and its subagents wrote. Waits for the engine, so never on the UI thread.
    fn tool_writes(&self, session: &SessionId) -> Result<ChatWrites, EngineReadError> {
        self.connection().ok_or(EngineReadError::Refused)?.tool_writes(session)
    }
    /// What the turn left that the prompt `opened` of `session` began; `None` when that prompt is gone. Waits for the
    /// engine, so never on the UI thread.
    fn turn_left(&self, session: &SessionId, opened: &MessageId) -> Result<Option<TurnLeft>, EngineReadError> {
        self.connection().ok_or(EngineReadError::Refused)?.turn_left(session, opened)
    }
    /// The questions that wait for an answer in `directory`. Waits for the engine, so never on the UI thread.
    fn elicitations(&self, directory: &CanonicalDirectory) -> Result<Vec<EngineElicitation>, EngineReadError> {
        self.connection().ok_or(EngineReadError::Refused)?.fetch_pending_elicitations(directory)
    }
    /// Tells the engine that a window has `directory` open, so that it does not take the folder for idle.
    /// Returns whether it took that. Waits for the engine, so never on the UI thread.
    fn folder_viewed(&self, directory: &CanonicalDirectory) -> bool {
        self.connection().is_some_and(|connection| connection.folder_viewed(directory).is_ok())
    }
    /// The connection to the engine itself, for what only its own requests say. An engine that is
    /// reached another way has none.
    fn connection(&self) -> Option<&EngineConnectionHandle> {
        None
    }
    /// `session`, which works in `directory`, and behind it the ones it works for. `None` when the engine does not
    /// name them all, an error while it does not say. Waits for the engine, so never on the UI thread.
    fn lineage(&self, session: &SessionId, directory: &CanonicalDirectory) -> Lineage {
        self.connection().map_or(Ok(None), |connection| connection.session_lineage(session, directory))
    }
    /// The sessions that run now and those of `asked`, each with whom it works for. Waits for the engine, so never
    /// on the UI thread.
    fn session_lines(&self, asked: &BTreeSet<SessionId>) -> Result<Vec<SessionLine>, EngineReadError> {
        self.connection().ok_or(EngineReadError::Refused)?.session_lines(asked)
    }
    /// Whether the engine reported ready with the desktop's own extension active in it.
    fn extension_active(&self) -> bool {
        false
    }
    /// How long ago the start of this engine got where it had to. `None` from an adapter that did not
    /// watch it: all that is known then is that the engine is ready now.
    fn readiness(&self) -> Option<EngineReadiness> {
        None
    }
    /// Tells the engine every session that now runs without anybody to ask, in place of the list
    /// before, and waits up to `limit` until its extension works by it. A session counts as unattended
    /// only from then on, so its prompt waits for [`UnattendedDelivery::Acknowledged`]. Never on the UI
    /// thread.
    fn publish_unattended(&self, _sessions: Vec<UnattendedSession>, _limit: Duration) -> UnattendedDelivery {
        UnattendedDelivery::NotDelivered
    }
    /// Opens every one of `directories` in the fence of the running engine, all by one revision or none,
    /// and waits up to `limit` for it to say so. Whatever runs in it goes on, under the fence it was
    /// started with. Never on the UI thread.
    fn open_directories(&self, _directories: &[CanonicalDirectory], _limit: Duration) -> DirectoryOpened {
        DirectoryOpened::NoFence
    }
    /// Closes `directories` again in the fence of the running engine when an unsaved persistent grant or
    /// unconfirmed open is rolled back before settling or refusing the request. Never on the UI thread.
    fn close_directories(&self, _directories: &[CanonicalDirectory], _limit: Duration) -> DirectoryOpened {
        DirectoryOpened::NoFence
    }
    /// The tools the engine has for `directory`, each with the user's rule about it. Never on the UI thread.
    fn tool_inventory(
        &self,
        directory: Option<&CanonicalDirectory>,
        of: ToolRulesOf,
    ) -> Result<ToolInventory, ToolRulesError> {
        self.connection().ok_or(ToolRulesError::Starting)?.tool_inventory(directory, of)
    }
    /// Saves `rule` in the engine's tool policy store (`setRecord` RPC). Never on the UI thread.
    fn set_tool_rule(
        &self,
        directory: Option<&CanonicalDirectory>,
        of: ToolRulesOf,
        rule: &ToolPolicyRecord,
    ) -> Result<(), ToolRulesError> {
        self.connection().ok_or(ToolRulesError::Starting)?.set_tool_rule(directory, of, rule)
    }
    /// [`Self::open_directories`] for one directory.
    fn open_directory(&self, directory: &CanonicalDirectory, limit: Duration) -> DirectoryOpened {
        self.open_directories(std::slice::from_ref(directory), limit)
    }
    /// Sees to it that the engine writes in `project`, which the user opened, before it works there. It costs
    /// nothing where the engine does already. Whatever becomes of it, the work goes on: it asks about a folder it
    /// may not write in. Never on the UI thread.
    fn open_project(&self, project: &CanonicalDirectory, limit: Duration) {
        self.open_directory(project, limit);
    }
    /// Where what `asked` installs from the project `_cwd` goes, as the package manager says it, for the card that asks
    /// the user. The approval opens that folder for this one command. Never on the UI thread.
    fn destinations(&self, _asked: &EngineApproval, _cwd: &CanonicalDirectory) -> Vec<Destination> {
        Vec::new()
    }
    /// The user allowed `grant` for good, as its card showed it ([`Self::destinations`]). Writes that down, so
    /// never on the UI thread.
    fn allowed_for_good(&self, _grant: &AllowedInstallGrant<'_>) {}
    /// Gives the engine the credentials that count now and waits up to `limit` until its extension works
    /// by them, which whoever saved one of them may need to know. Never on the UI thread.
    fn push_credentials(&self, _limit: Duration) -> RevisionDelivery {
        RevisionDelivery::NotDelivered
    }
    /// Tells the engine's extension that the user opened a file, for the language server of its project.
    /// Returns whether it was sent; nothing answers it.
    fn package_file_opened(&self, _open: PackageLanguageOpen) -> bool {
        false
    }
    /// Has the plugins in the engine hear `news` of a chat. Nobody waits for what they do about it.
    fn plugins_hear(&self, news: &NewsOfChat) {
        self.connection().map(|connection| connection.plugins_hear(news));
    }
    /// How often it opened the project in `_folder` so far. It works in none it did not open.
    fn openings(&self, _folder: &CanonicalDirectory) -> u32 {
        0
    }
    /// Whether it was told that nobody attends `_session`. Before that it would ask somebody.
    fn is_told_unattended(&self, _session: &SessionId) -> bool {
        false
    }
    /// Gives it a task that is back, for the chat that ordered it. Returns whether that was sent: what became of it the
    /// engine says itself.
    fn gives_task(&self, _back: &RunReturn) -> bool {
        false
    }
}

/// What one approved install card carried, so its allowed install is bound directly to its own
/// project and command (never matched by words against another project's card).
#[derive(Clone, Copy, Debug)]
pub struct AllowedInstallGrant<'a> {
    /// What the engine calls the card's project, when known; otherwise derived from `directory`.
    pub project: Option<&'a ProjectId>,
    /// The working directory of the card's workspace.
    pub directory: Option<&'a CanonicalDirectory>,
    /// The shell commands of the card's request (`facts.normalized_resources`).
    pub commands: &'a [String],
    /// The resolved install destinations shown on the card.
    pub installs: &'a [Destination],
}

/// What became of the folders that were to be opened in the fence of a running engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectoryOpened {
    /// The engine writes in all of them from now on.
    Opened,
    /// The engine goes on with the fence it had.
    Refused,
    /// It did not say which of the two in time, or ended before it could be told.
    Unconfirmed,
    /// The engine runs without a fence, as on a system that gives it none.
    NoFence,
}

/// The credentials of the connectors, as whoever keeps them hands them out for the one table an engine
/// gets. The account keeps the others, and neither of the two reads what the other has.
pub(super) trait ConnectorCredentials: Send + Sync {
    /// Those that count now for the account of `epoch`, each under the path a connector names it by. Also
    /// asked for on the UI thread, so they come from memory.
    fn entries(&self, epoch: AccountEpoch) -> Result<Vec<CredentialRefEntry>, ConnectorCredentialsUnavailable>;
}

/// The credentials of the connectors cannot be told now. An engine that loads a folder is then told of
/// none at all, rather than of a table that lacks them; one that starts gets these later.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the credentials of the connectors cannot be told now")]
pub(super) struct ConnectorCredentialsUnavailable;

/// How long ago an engine was seen to be ready. Ages, because its adapter need not share the clock of
/// whoever asks; both are told at the same moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EngineReadiness {
    /// Since it first answered a request.
    pub http_ready: Duration,
    /// Since it was seen to work with the desktop's own extension; `None` for one that has none.
    pub extension_ready: Option<Duration>,
}

/// What an engine holds of one session, read to catch up with it.
pub struct SessionRead {
    pub history: Result<HistorySnapshot, EngineReadError>,
    pub approvals: Result<Vec<EngineApproval>, EngineReadError>,
}

impl std::fmt::Debug for EngineRuntimePorts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineRuntimePorts")
            .field("instance", &self.instance)
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

/// Starts, stops and leaves engines. Called off the UI thread only, once per instance.
pub trait EngineActivatorPort: Send + Sync {
    /// Who runs the engines of this activator: only a managed one is ever stopped.
    fn engine_owner(&self) -> ServerOwner;
    /// Starts (or connects to) an engine and returns when it answers.
    fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure>;
    /// Stops an engine this process started and everything it started, within `within_ms`.
    fn deactivate_engine(&self, instance: EngineInstanceId, within_ms: u32) -> StopReport;
    /// Whether everything has ended that the engines set going which it stopped, also after it [said](StopReport::Outlived)
    /// that something had not. That is told so again. Never on the UI thread.
    fn left_over(&self) -> EndState {
        EndState::Ended
    }
    /// Closes the connection to an engine someone else runs. It must not stop it.
    fn disconnect_engine(&self, instance: EngineInstanceId);
    /// How often an engine that runs gave a sign of life so far, which it does every few seconds while it can.
    /// `None` for one that gives none, whose silence means nothing.
    fn signs_of_life(&self, _instance: EngineInstanceId) -> Option<u64> {
        None
    }
    /// Gives up an engine nothing comes from any more: [ending it](Self::deactivate_engine), which follows, waits for
    /// nothing it would have to hear.
    fn end_hung(&self, _instance: EngineInstanceId) {}
    /// Tells `watcher` from now on about every engine that ends without being asked to. An
    /// activator that cannot notice one has nothing to tell.
    fn watch_losses(&self, _watcher: Arc<dyn EngineLossWatcher>) {}
    /// Hands over where the host keeps what its engines measure, once, before the first start. An activator
    /// whose engines tell their host of nothing has no use for it.
    fn report_to(&self, _diagnostics: Arc<RuntimeDiagnostics>) {}
    /// Hands over what answers the questions its engines ask their host, once, before the first start.
    /// An activator whose engines ask nothing has no use for it.
    fn answer_with(&self, _answers: SidecarAnswers) {}
    /// Hands over the proxies its engines leave through, once, before the first start. An activator
    /// that does not fence its engines has no use for them.
    fn leave_through(&self, _egress: Arc<EngineEgress>) {}
    /// Hands over the account its engines call models as, once, before the first start. An activator
    /// that does not configure its engines has no use for it.
    fn call_models_as(&self, _account: Arc<AccountLink>) {}
    /// Hands over who does what a start of an engine does not wait for, once, before the first. The host ends it. An
    /// activator that has nothing of that kind has no use for it.
    fn work_beside(&self, _crew: Crew) {}
    /// Hands over what draws the pages of HTML its engines ask for, once. An activator whose engines ask for none has no
    /// use for it.
    fn draw_pages_with(&self, _drawer: Arc<dyn PagePort>) {}
    /// Hands the user's own configuration, as it is stored now, to the engines that run, with `builtin` in it. They
    /// work by it once they loaded it, which [`Self::load_packages`] asks them to.
    fn hand_over_configuration(&self, _builtin: serde_json::Map<String, serde_json::Value>) -> HandOver {
        HandOver::NoneRuns
    }
    /// Whether the engine works by an earlier `aspect` than counts now, so that only another one has it throughout.
    /// [`Life`] says what follows from that. It waits for nothing, whichever thread asks. Which projects were closed it
    /// does not know.
    fn is_behind(&self, instance: EngineInstanceId, aspect: Aspect) -> bool;
    /// Brings a running engine up to date with what its account calls models with now, as far as it
    /// takes that while it runs, and without waiting for it.
    fn refresh_models(&self, _instance: EngineInstanceId) {}
    /// The packages changed in a way an engine that runs takes only by loading its configuration again, which
    /// says `builtin` of its own abilities too. Each is asked to, and does as soon as nothing runs in it. The code
    /// of a package an engine takes only as it starts: where that `is_new`, the ones that run have earlier code
    /// from here on ([`Aspect::Packages`]). Returns the number of the change, which
    /// [`SidecarAnswers::packages_loaded`] hears once every engine has it; `None` when none runs, as one that
    /// starts later reads what there is by then.
    fn load_packages(&self, _builtin: serde_json::Map<String, serde_json::Value>, _is_new: bool) -> Option<u64> {
        None
    }
    /// Whether an engine with earlier code of the packages said that nothing runs in it since, so that another can take
    /// its place.
    fn waits_for_another(&self, _instance: EngineInstanceId) -> bool {
        false
    }
    /// A folder the user had opened for good is no longer. No fence in force can give one up, so an engine
    /// that runs or starts now is behind from here on ([`Aspect::Folders`]). An activator that does not fence its
    /// engines has nothing to give up.
    fn folder_taken_back(&self) {}
    /// The variable `name` as the engine has it. A connector it runs is given no other of this process's own
    /// (`publishPluginEnvironment` of `packages/ui-mac/src/main/plugin-package-data.ts`).
    fn variable(&self, _instance: EngineInstanceId, _name: &str) -> Option<String> {
        None
    }
    /// The folder of the packages the installation of the engine comes with.
    fn preinstalled_packages(&self) -> Option<PathBuf> {
        None
    }
    /// The large parts the installation of the engine fetches. An activator that runs no installation of its own
    /// has none.
    fn runtimes(&self) -> Option<Arc<dyn RuntimesPort>> {
        None
    }
    /// What the installation of the engine draws slides with. An activator that runs no installation of its own
    /// has nothing.
    fn slide_kit(&self) -> Option<SlideKit> {
        None
    }
    /// What the code of a plugin is prepared with that needs packages of npm. An activator that runs no installation of
    /// its own has nothing.
    fn code_tools(&self) -> Option<Arc<dyn CodeTools>> {
        None
    }
    /// What the installation of the engine has for `connector`. An activator that runs no installation of its
    /// own has nothing.
    fn app_places(&self, _instance: EngineInstanceId, _connector: &str) -> AppPlaces {
        AppPlaces::default()
    }
    /// How it is with the application on this computer a connector of the engine works in. `None` when nobody
    /// can tell.
    fn app_state(&self, _instance: EngineInstanceId, _app: &NeededApp<'_>) -> Option<AppState> {
        None
    }
    /// Whether a container is made or runs for `connector` in `folder`.
    fn contains(&self, _instance: EngineInstanceId, _folder: &str, _connector: &str) -> bool {
        false
    }
    /// The last start of each connector on this computer, as the engine tells of them.
    fn starts(&self, _instance: EngineInstanceId) -> Arc<Starts> {
        Arc::default()
    }
}

/// Hears that the engine of a generation ended by itself, as soon as that is known. It only notes that: the activator
/// has it still to put away, on the thread that calls.
pub trait EngineLossWatcher: Send + Sync {
    fn engine_lost(&self, generation: EngineGeneration);
}

/// Settles what hung on the engines before the one that is to start ([`LazyEngine::settle_first_with`]).
type SettleFirst = dyn Fn(&EpochFence) + Send + Sync;

/// How long an engine that was out of date before anybody got it has to end.
const SUPERSEDED_GRACE_MS: u32 = 5_000;

/// The engine driver of the registry.
struct EngineDriver {
    activator: Arc<dyn EngineActivatorPort>,
    generations: Arc<Generations>,
    clock: Arc<dyn ClockPort>,
    diagnostics: Arc<RuntimeDiagnostics>,
}

impl EngineDriver {
    /// Notes when the engine that is ready now got there, each milestone at its own instant.
    fn note_readiness(&self, live: &dyn EngineLivePort) {
        let now = self.clock.monotonic();
        let seen = live.readiness().unwrap_or_else(|| EngineReadiness {
            http_ready: Duration::ZERO,
            extension_ready: live.extension_active().then_some(Duration::ZERO),
        });
        let reached = |milestone, ago: Duration| {
            let ago = u64::try_from(ago.as_nanos()).unwrap_or(u64::MAX);
            self.diagnostics.reach(milestone, MonotonicInstant::from_nanos(now.nanos().saturating_sub(ago)));
        };
        reached(StartupMilestone::EngineHttpReady, seen.http_ready);
        if let Some(ago) = seen.extension_ready {
            reached(StartupMilestone::ExtensionActivated, ago);
        }
    }
}

impl ResourceDriver<EngineRuntimePorts> for EngineDriver {
    fn start_instance(&self, context: &StartContext) -> Result<EngineRuntimePorts, StartFailure> {
        let base = context.key.base();
        let (Some(purpose), Some(account_epoch)) = (base.purpose.known(), base.account_epoch.known()) else {
            return Err(StartFailure::clean("engine-key-incomplete"));
        };
        let ports = loop {
            let start = EngineStart {
                purpose: *purpose,
                account_epoch: *account_epoch,
                generation: self.generations.next(),
                cancel: context.cancel.clone(),
            };
            self.generations.starting(&start, context);
            if let Some(settle) = self.generations.settles_first.get() {
                let (account_epoch, engine_generation) = (start.account_epoch, start.generation);
                settle(&EpochFence { account_epoch, engine_generation, workspace_id: None });
            }
            let ports = match self.activator.activate_engine(&start) {
                Ok(ports) => ports,
                Err(failure) => {
                    self.generations.not_started(&start);
                    return Err(failure);
                }
            };
            self.note_readiness(ports.live.as_ref());
            // What the account calls models with may have changed while the engine started. Nobody was given this one yet,
            // so the start goes on with another.
            self.activator.refresh_models(ports.instance);
            let follows = || {
                let generations = &self.generations;
                generations.follows_for(self.activator.as_ref(), ports.generation, ports.instance, Need::Look)
            };
            if context.cancel.is_cancelled() || follows() != Some(Next::Now) {
                break ports;
            }
            self.generations.let_go(ports.generation);
            if self.activator.deactivate_engine(ports.instance, SUPERSEDED_GRACE_MS) == StopReport::Unconfirmed {
                return Err(StartFailure::with_leftovers("engine-superseded"));
            }
        };
        // Read here, off the UI thread; the models domain takes the copy.
        let registered = ports.registration.snapshot();
        if self.generations.has_ended(ports.generation) {
            let released =
                self.activator.deactivate_engine(ports.instance, SUPERSEDED_GRACE_MS) != StopReport::Unconfirmed;
            self.generations.let_go(ports.generation);
            return Err(if released {
                StartFailure::clean("engine-exited")
            } else {
                StartFailure::with_leftovers("engine-exited")
            });
        }
        self.generations.started(&ports);
        self.generations.registered(ports.generation, registered);
        Ok(ports)
    }

    fn stop_instance(&self, handle: &EngineRuntimePorts, within_ms: u32) -> StopReport {
        if self.generations.let_go(handle.generation) == Some(End::Silent) {
            self.activator.end_hung(handle.instance);
        }
        self.activator.deactivate_engine(handle.instance, within_ms)
    }

    fn disconnect_instance(&self, handle: &EngineRuntimePorts) {
        self.generations.let_go(handle.generation);
        self.activator.disconnect_engine(handle.instance);
    }
}

/// The engine generations handed out, what the engine of the latest registered and how each ended. Whatever is to
/// follow from that [`Life`] says.
struct Generations {
    /// The generation of the next start.
    next: AtomicU64,
    registered: Mutex<Option<(EngineGeneration, Result<EngineModelsSnapshot, CatalogError>)>>,
    /// The registry's instance each engine that was started and not stopped is.
    instances: Mutex<BTreeMap<EngineGeneration, Instance>>,
    /// Held as one begins, and for as long as none is to ([`LazyEngine::between_engines`]).
    begins: Mutex<()>,
    /// How often this application kept another list of models.
    lists: AtomicU64,
    /// Says what the engine of a start registers its models for, for a host that keeps them.
    registers_for: OnceLock<RegistersFor>,
    /// The projects of the user ([`EngineOnDemand::open_projects`]).
    projects: OnceLock<UserProjects>,
    clock: Arc<dyn ClockPort>,
    life: Mutex<Life>,
    /// The last one that ended by itself, until it is [asked for](LazyEngine::take_loss).
    lost: Mutex<Option<EngineGeneration>>,
    /// Hears how each engine ended: code of a package may be to blame for that.
    answers: OnceLock<SidecarAnswers>,
    settles_first: OnceLock<Box<SettleFirst>>,
}

struct Instance {
    key: ResourceKey,
    generation: LeaseGeneration,
    /// Its name to the activator, once it runs.
    engine: Option<EngineInstanceId>,
    /// How it ended, once it has.
    end: Option<End>,
    /// What the engine reports, kept until it is stopped, so what it said last can still be
    /// read once it is lost.
    live: Option<Arc<dyn EngineLivePort>>,
    /// What it registers its models for, as that was just before it was started.
    registers_for: Option<RegisteredFor>,
    /// How many lists of models had been kept by then.
    lists: u64,
    /// How often the user had closed a project just before it was started.
    closings: u64,
    /// How often it had given a sign of life by the last look.
    signs: Option<u64>,
}

impl Generations {
    fn next(&self) -> EngineGeneration {
        EngineGeneration::new(self.next.fetch_add(1, Ordering::SeqCst))
    }

    fn latest(&self) -> MutexGuard<'_, Option<(EngineGeneration, Result<EngineModelsSnapshot, CatalogError>)>> {
        self.registered.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn instances(&self) -> MutexGuard<'_, BTreeMap<EngineGeneration, Instance>> {
        self.instances.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn begins(&self) -> MutexGuard<'_, ()> {
        self.begins.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn starting(&self, start: &EngineStart, context: &StartContext) {
        let (key, lease) = (context.key.clone(), context.generation);
        let registers_for = self.registers_for.get().map(|now| now());
        let lists = self.lists.load(Ordering::SeqCst);
        let closings = self.projects.get().map_or(0, UserProjects::closings);
        let (engine, end, live, signs) = (None, None, None, None);
        let instance = Instance { key, generation: lease, engine, end, live, registers_for, lists, closings, signs };
        let begins = self.begins();
        self.instances().insert(start.generation, instance);
        drop(begins);
        self.note(Fact::Starts(start.generation));
    }

    fn life(&self) -> MutexGuard<'_, Life> {
        self.life.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The only way [`Life`] hears of anything. How an engine ended is kept as long as the host has it: that is still
    /// asked once another one was started. Returns it when that is what ended it.
    fn note(&self, fact: Fact) -> Option<End> {
        let mut instances = self.instances();
        let mut life = self.life();
        life.take(fact, self.clock.monotonic());
        let (generation, end) = life.latest()?;
        let instance = instances.get_mut(&generation).filter(|instance| instance.end.is_none())?;
        instance.end = end;
        end
    }

    /// The engine of `generation` is gone by `fact`. If nobody wanted that, whoever used it hears of it.
    fn lose(&self, generation: EngineGeneration, fact: Fact) {
        if self.note(fact).is_some_and(ended_by_itself) {
            self.latest().take_if(|(held, _)| *held == generation);
            *self.lost.lock().unwrap_or_else(PoisonError::into_inner) = Some(generation);
        }
    }

    /// The host looks after `instance`, the engine of `generation`.
    fn look_after(
        &self,
        activator: &dyn EngineActivatorPort,
        generation: EngineGeneration,
        instance: EngineInstanceId,
    ) {
        if let Some(signs) = activator.signs_of_life(instance) {
            let before = self.instances().get_mut(&generation).and_then(|engine| engine.signs.replace(signs));
            if before != Some(signs) {
                self.note(Fact::Heard(generation));
            }
        }
        let runs_code = self.answers.get().and_then(|answers| answers.runs_code(generation));
        self.note(Fact::Looked { engine: generation, runs_code });
        if activator.waits_for_another(instance) {
            self.note(Fact::Waits(generation));
        }
    }

    /// What follows for `need` as it is now.
    fn follows(&self, need: Need) -> Next {
        self.life().next(need, self.clock.monotonic())
    }

    /// The same by all `instance`, the engine of `generation`, is behind in now. `None` when it is not the one that was
    /// started last.
    fn follows_for(
        &self,
        activator: &dyn EngineActivatorPort,
        generation: EngineGeneration,
        instance: EngineInstanceId,
        need: Need,
    ) -> Option<Next> {
        self.note(Fact::Behind(generation, self.behind(activator, generation, instance)));
        let life = self.life();
        let is_last = life.latest().is_some_and(|(last, _)| last == generation);
        is_last.then(|| life.next(need, self.clock.monotonic()))
    }

    /// All `instance`, the engine of `generation`, is behind in: what its activator says, the lists of models this
    /// application kept since, and the projects the user closed since.
    fn behind(
        &self,
        activator: &dyn EngineActivatorPort,
        generation: EngineGeneration,
        instance: EngineInstanceId,
    ) -> BTreeSet<Aspect> {
        let had = self.instances().get(&generation).map(|started| (started.lists, started.closings));
        let (lists, closings) = had.unzip();
        let is_behind = |aspect: &Aspect| {
            activator.is_behind(instance, *aspect)
                || match aspect {
                    Aspect::Files => lists.is_some_and(|had| had != self.lists.load(Ordering::SeqCst)),
                    Aspect::Projects => {
                        closings.zip(self.projects.get()).is_some_and(|(had, projects)| projects.closed_since(had))
                    }
                    Aspect::Account | Aspect::Folders | Aspect::Packages => false,
                }
        };
        Aspect::ALL.into_iter().filter(is_behind).collect()
    }

    fn started(&self, ports: &EngineRuntimePorts) {
        // It may have ended already. Nobody looks after it before that.
        self.note(Fact::Started(ports.generation));
        if let Some(instance) = self.instances().get_mut(&ports.generation) {
            instance.engine = Some(ports.instance);
            instance.live = Some(Arc::clone(&ports.live));
        }
    }

    /// The engine started for `key` that has not ended.
    fn of_key(&self, key: &ResourceKey) -> Option<(EngineGeneration, LeaseGeneration, EngineInstanceId)> {
        let instances = self.instances();
        let mut running = instances.iter().filter(|(_, instance)| &instance.key == key && instance.end.is_none());
        running.find_map(|(engine, instance)| Some((*engine, instance.generation, instance.engine?)))
    }

    fn registered(&self, generation: EngineGeneration, facts: Result<EngineModelsSnapshot, CatalogError>) {
        // Held while writing, so an engine that ends right now is not kept as the running one.
        let instances = self.instances();
        let mut latest = self.latest();
        // A start that was given up may still come up after the one that took its place.
        let superseded = latest.as_ref().is_some_and(|(held, _)| *held > generation);
        if !superseded && instances.get(&generation).is_some_and(|instance| instance.end.is_none()) {
            *latest = Some((generation, facts));
        }
    }

    /// The models the engine that runs now registered, and what for. `None` while there are none, and
    /// once that is another than when the engine started: which of the two it read is not known then.
    fn offered(&self) -> Option<(RegisteredFor, Vec<EngineModelRef>)> {
        let now = (self.registers_for.get()?)();
        let instances = self.instances();
        let latest = self.latest();
        let (generation, facts) = latest.as_ref()?;
        let Ok(EngineModelsSnapshot { facts: EngineModelFacts::Ready(models), .. }) = facts else { return None };
        let started_for = instances.get(generation)?.registers_for.as_ref()?;
        (*started_for == now).then(|| (now, models.clone()))
    }

    /// Whether the engine of `generation` already ended while its start was still being settled.
    fn has_ended(&self, generation: EngineGeneration) -> bool {
        self.instances().get(&generation).is_some_and(|instance| instance.end.is_some())
    }

    /// The start of an engine came to nothing, or nobody waited for it any more.
    fn not_started(&self, start: &EngineStart) {
        if !start.cancel.is_cancelled() {
            self.note(Fact::NotStarted(start.generation));
        }
        self.let_go(start.generation);
    }

    /// The host has the engine of `generation` end, whoever wanted that, and knows it no longer. Code of a package that
    /// is still in it is to blame if nothing came from that engine any more. Returns how it ended. Never on the UI
    /// thread.
    fn let_go(&self, generation: EngineGeneration) -> Option<End> {
        self.note(Fact::LetGo(generation));
        let gone = self.instances().remove(&generation)?;
        self.latest().take_if(|(held, _)| *held == generation);
        if let Some(answers) = self.answers.get() {
            match gone.end {
                Some(End::Broke) => answers.engine_broke(generation, TripReason::SidecarUnexpectedExit),
                Some(End::Silent) => answers.engine_broke(generation, TripReason::HeartbeatStall),
                Some(End::Planned | End::NotStarted) | None => answers.engine_let_go(generation),
            }
        }
        gone.end
    }
}

/// Whether nobody wanted the end of an engine that ran.
const fn ended_by_itself(end: End) -> bool {
    matches!(end, End::Broke | End::Silent)
}

impl EngineLossWatcher for Generations {
    fn engine_lost(&self, generation: EngineGeneration) {
        self.lose(generation, Fact::Ended(generation));
    }
}

// ── the engine every domain port reaches ─────────────────────────────────────────────────────

/// The account some work was asked for. It is done for that one or not at all: once another is signed in it is not begun,
/// and while a thread is at it that thread gets no engine of another account ([`LazyEngine::account`]).
#[derive(Clone)]
pub(crate) struct AskedFor {
    epoch: AccountEpoch,
    /// Knows whether a stored sign-in that was read since goes on with what was asked before.
    account: Option<Arc<AccountService>>,
}

thread_local! {
    /// What the work this thread is at was asked for. None for what is of no account, or only of an engine.
    static ASKED_FOR: RefCell<Option<AskedFor>> = const { RefCell::new(None) };
}

impl AskedFor {
    pub(crate) const fn new(epoch: AccountEpoch, account: Option<Arc<AccountService>>) -> Self {
        Self { epoch, account }
    }

    fn is(&self, current: AccountEpoch) -> bool {
        self.account.as_ref().map_or(self.epoch == current, |account| account.continues_epoch(self.epoch, current))
    }

    /// Does `work` for this account. `None`, and nothing of it is begun, once that is known to have gone.
    pub(crate) fn does<T>(self, work: impl FnOnce() -> T) -> Option<T> {
        let known = self.account.as_ref().map(|account| account.current_epoch());
        if known.is_some_and(|current| !self.is(current)) {
            return None;
        }
        let before = ASKED_FOR.replace(Some(self));
        let done = work();
        ASKED_FOR.set(before);
        Some(done)
    }
}

/// A running engine held for one use; give it back with [`LazyEngine::give_back`].
#[derive(Debug)]
#[must_use]
pub struct HeldEngine {
    key: Arc<ResourceKey>,
    leased: Leased<EngineRuntimePorts>,
}

impl HeldEngine {
    pub const fn ports(&self) -> &EngineRuntimePorts {
        &self.leased.handle
    }

    pub const fn lease(&self) -> &ResourceLease {
        &self.leased.lease
    }
}

/// An engine held for work on another thread. Work that is refused or never runs gives it back too.
pub struct EngineHold {
    engine: Arc<LazyEngine>,
    held: Option<HeldEngine>,
}

impl EngineHold {
    pub const fn new(engine: Arc<LazyEngine>, held: HeldEngine) -> Self {
        Self { engine, held: Some(held) }
    }

    /// Sends `submission` once. See [`LazyEngine::send`].
    pub fn send(mut self, submission: &PromptSubmissionSnapshot, looked: Option<Looked<'_>>) -> PromptReceipt {
        // The hold is full until it is sent on or dropped.
        self.held.take().map_or_else(PromptReceipt::unanswered, |held| self.engine.send(held, submission, looked))
    }
}

impl Drop for EngineHold {
    fn drop(&mut self) {
        if let Some(held) = self.held.take() {
            self.engine.give_back(held);
        }
    }
}

/// A request that waits for the engine to become ready.
#[derive(Debug)]
#[must_use]
pub struct StartingEngine {
    key: Arc<ResourceKey>,
    waits: Mutex<WaitsFor>,
}

/// What a request without an engine waits for.
#[derive(Debug)]
enum WaitsFor {
    /// The end of what an engine still does that is behind: one that is up to date is asked for once it is idle. One that
    /// calls models the way the account did before takes no other prompt until then. Any other is waited for no longer
    /// than [`HOLD_WAIT`] from `since`.
    EarlierWork {
        owner: LeaseOwner,
        demand: EngineDemand,
        since: MonotonicInstant,
    },
    Start(WaiterId),
    /// It was answered or withdrawn.
    Nothing,
}

impl StartingEngine {
    const fn new(key: Arc<ResourceKey>, waits: WaitsFor) -> Self {
        Self { key, waits: Mutex::new(waits) }
    }

    /// From when on it waits for what an earlier engine still does.
    pub fn waits_since(&self) -> Option<MonotonicInstant> {
        match &*self.waits() {
            WaitsFor::EarlierWork { since, .. } => Some(*since),
            WaitsFor::Start(_) | WaitsFor::Nothing => None,
        }
    }

    fn waits(&self) -> MutexGuard<'_, WaitsFor> {
        self.waits.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The immediate answer to a request for the engine.
#[derive(Debug)]
#[must_use]
pub enum EngineAnswer {
    Ready(HeldEngine),
    Starting(StartingEngine),
}

/// Where a request that waits for the engine stands.
#[derive(Debug)]
pub enum EnginePoll {
    Starting,
    Ready(HeldEngine),
    Failed(AcquireError),
}

/// How often the engine is told at most that a question of a run nobody attends is taken back, while it
/// does not say whether it heard that and still names the question.
const TAKE_BACK_ATTEMPTS: usize = 2;

/// The engine ports of the domains, over an engine that starts when one of them is first needed.
/// The blocking calls belong on a background lane.
pub struct LazyEngine {
    registry: HostResources,
    activator: Arc<dyn EngineActivatorPort>,
    ids: Arc<dyn IdMintPort>,
    channel: BuildChannel,
    data_root: DataRootKey,
    owner: ServerOwner,
    account_epoch: AtomicU64,
    generations: Arc<Generations>,
    turns: Mutex<BTreeMap<SessionId, RunningTurn>>,
    /// The sessions of the automation runs nobody attends now, each with the project it works in; `None`
    /// for the engine's own folder.
    unattended: Mutex<BTreeMap<SessionId, Option<CanonicalDirectory>>>,
    /// The questions of those runs that were taken back, or are being.
    taken_back: Mutex<BTreeSet<UnattendedQuestion>>,
    /// The engine that starts although nobody pressed for it, until it runs ([`Self::bring_back`]).
    brought_back: Mutex<Option<StartingEngine>>,
    /// Whose keys, and which data root, tell the models without an engine.
    at_rest: Option<(Arc<AccountLink>, ResolvedDataLayout)>,
    /// Has the engine that runs know what is switched on for a folder ([`Self::prepare_folders_with`]).
    folders: OnceLock<Box<PrepareFolder>>,
}

type PrepareFolder = dyn Fn(&CanonicalDirectory) + Send + Sync;

/// A question of a run nobody attends: the engine that asks, the session it asks for and its id.
type UnattendedQuestion = (EngineGeneration, SessionId, ElicitationRequestId);

/// The engine a turn keeps: one that runs, until an event of the same generation ends it, or one
/// that a prompt may have started, until it is known that the engine never took that prompt.
struct RunningTurn {
    generation: EngineGeneration,
    held: HeldEngine,
    /// The engine is known to run it.
    runs: bool,
    /// The user sent a prompt for it from here.
    prompted: bool,
    /// The prompts sent for it that the engine is not known to have taken.
    unconfirmed: BTreeSet<MessageId>,
}

impl std::fmt::Debug for LazyEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LazyEngine").field("registry", &self.registry).finish_non_exhaustive()
    }
}

/// What a request needs the engine for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EngineDemand {
    pub purpose: EnginePurpose,
    pub policy: ActivationPolicy,
    pub reason: ActivationReason,
    /// The capability asking, for the diagnostics.
    pub subject: &'static str,
}

impl EngineDemand {
    /// Nobody asked yet: the engine is there for whoever does, and nothing else is done on it.
    pub const PREWARM: Self = Self {
        purpose: EnginePurpose::Interactive,
        policy: ActivationPolicy::AfterFirstFrame,
        reason: ActivationReason::Prewarm,
        subject: "conversation.engine",
    };

    /// What an engine that is gone had stored is needed from the next one.
    pub const RECOVERY: Self = Self {
        purpose: EnginePurpose::Interactive,
        policy: ActivationPolicy::OnEvent,
        reason: ActivationReason::Recovery,
        subject: "conversation.recover",
    };

    /// The user asked for something in a conversation.
    pub const fn user(subject: &'static str) -> Self {
        Self {
            purpose: EnginePurpose::Interactive,
            policy: ActivationPolicy::OnDemand,
            reason: ActivationReason::UserAction,
            subject,
        }
    }

    /// An automation run needs the engine: the one the conversations have, never one of its own (U-28).
    pub const fn automation(policy: ActivationPolicy, reason: ActivationReason) -> Self {
        Self { purpose: EnginePurpose::Interactive, policy, reason, subject: AUTOMATION_RUN }
    }

    /// Whether the request waits until an engine that calls models the way the account did before has
    /// done its work. An automation run never does: the runs are looked after through the very engine
    /// they run on, in one turn with the start of the next, so that turn could not end what it waited for.
    fn waits_for_earlier_work(&self) -> bool {
        self.subject != AUTOMATION_RUN
    }

    /// A turn begins with it, of the user or of an automation, or something only reads. A summary calls the model as a
    /// turn does.
    fn need(&self) -> Need {
        let begins = [CONVERSATION_SEND, CONVERSATION_COMPACT, AUTOMATION_RUN].contains(&self.subject);
        if begins { Need::Turn } else { Need::Look }
    }
}

/// Where the engine runs and for whom, before its first start.
pub struct EngineSite {
    pub channel: BuildChannel,
    pub data_root: DataRootKey,
    pub account_epoch: AccountEpoch,
    /// The generation of the first start.
    pub generation: EngineGeneration,
}

impl LazyEngine {
    /// Registers `activator` as what starts engines. Starts nothing.
    pub fn new(
        activator: Arc<dyn EngineActivatorPort>,
        site: EngineSite,
        clock: Arc<dyn ClockPort>,
        ids: Arc<dyn IdMintPort>,
        diagnostics: Arc<RuntimeDiagnostics>,
    ) -> LazyEngine {
        Self::run_by(Arc::new(ThreadExecutor), activator, site, clock, ids, diagnostics)
    }

    /// [`Self::new`], with `executor` for what starts and ends the engines.
    pub(crate) fn run_by(
        executor: Arc<dyn TaskExecutor>,
        activator: Arc<dyn EngineActivatorPort>,
        site: EngineSite,
        clock: Arc<dyn ClockPort>,
        ids: Arc<dyn IdMintPort>,
        diagnostics: Arc<RuntimeDiagnostics>,
    ) -> LazyEngine {
        let (watch, noted) = (Arc::clone(&clock), Arc::clone(&diagnostics));
        let registry = ResourceRegistry::new(clock, Arc::clone(&ids), executor, diagnostics);
        let generations = Arc::new(Generations {
            next: AtomicU64::new(site.generation.get()),
            registered: Mutex::new(None),
            instances: Mutex::new(BTreeMap::new()),
            begins: Mutex::default(),
            lists: AtomicU64::default(),
            registers_for: OnceLock::new(),
            projects: OnceLock::new(),
            clock: Arc::clone(&watch),
            life: Mutex::default(),
            lost: Mutex::default(),
            answers: OnceLock::new(),
            settles_first: OnceLock::new(),
        });
        let owner = activator.engine_owner();
        activator.watch_losses(Arc::clone(&generations) as Arc<dyn EngineLossWatcher>);
        activator.report_to(Arc::clone(&noted));
        let driver = EngineDriver {
            activator: Arc::clone(&activator),
            generations: Arc::clone(&generations),
            clock: watch,
            diagnostics: noted,
        };
        registry.register_driver(ResourceKind::Engine, Arc::new(driver));
        LazyEngine {
            registry,
            activator,
            ids,
            channel: site.channel,
            data_root: site.data_root,
            owner,
            account_epoch: AtomicU64::new(site.account_epoch.get()),
            generations,
            turns: Mutex::new(BTreeMap::new()),
            unattended: Mutex::new(BTreeMap::new()),
            taken_back: Mutex::new(BTreeSet::new()),
            brought_back: Mutex::default(),
            at_rest: None,
            folders: OnceLock::new(),
        }
    }

    /// The same that can tell the models without starting an engine: those an earlier run left in
    /// `layout`, with the keys of `account`. Its own are kept there for the next run.
    #[must_use]
    pub fn with_models_at_rest(self, account: Arc<AccountLink>, layout: ResolvedDataLayout) -> Self {
        let (asked, root) = (Arc::clone(&account), layout.clone());
        self.generations.registers_for.set(Arc::new(move || asked.registers_for(&root))).ok();
        Self { at_rest: Some((account, layout)), ..self }
    }

    /// Keeps the models the running engine registered for the next run ([`RegistrationSource::keep`]).
    fn keep_registration(&self) -> Result<(), CatalogError> {
        let (Some((_, layout)), Some((reported_for, models))) = (&self.at_rest, self.generations.offered()) else {
            return Ok(());
        };
        let record = LiveModelsFileAdapter::new(layout, EngineGeneration::new(0));
        record.keep(&reported_for, &models, &PlatformWriteHardening)
    }

    /// What an earlier run left of the models ([`AccountLink::stored_models`]). Starts nothing. Reads
    /// files, so it is never called from a frame, and only once the stored credentials were restored.
    pub fn stored_models(&self) -> StoredModels {
        self.at_rest.as_ref().map(|(account, layout)| account.stored_models(layout)).unwrap_or_default()
    }

    /// Has `prepare` called for a folder before a prompt or a run goes there, once the engine runs. A step the
    /// engine begins takes the tools it knows at that moment, and what is switched on it knows only once it was
    /// told: whatever goes out later than that finds it. It runs off the frame and may wait for the engine.
    pub fn prepare_folders_with(&self, prepare: impl Fn(&CanonicalDirectory) + Send + Sync + 'static) {
        // The composition hands it over once.
        self.folders.set(Box::new(prepare)).ok();
    }

    /// Whoever works in one of `projects` writes there: every engine has it open before a turn begins in it.
    pub(crate) fn open_projects(&self, projects: UserProjects) {
        // The composition hands them over once.
        self.generations.projects.set(projects).ok();
    }

    /// A window went to `folder`: the engine that runs has it open from now on, if it is a project of the user.
    /// One that starts later finds it on record. Never on the UI thread.
    pub fn folder_entered(&self, folder: &CanonicalDirectory) {
        if let Some(running) = self.running_generation() {
            self.on_live_of(running, "permissions.project", |live| self.open_project(live, folder));
        }
    }

    fn open_project(&self, live: &dyn EngineLivePort, folder: &CanonicalDirectory) {
        if self.generations.projects.get().is_some_and(|projects| projects.holds(folder)) {
            live.open_project(folder, FENCE_REVISION);
        }
    }

    /// Work is about to begin in `folder`, or in the engine's own.
    fn prepare(&self, engine: &EngineRuntimePorts, folder: Option<&CanonicalDirectory>) {
        // First: what is started for the folder next keeps the fence it starts in.
        if let Some(folder) = folder {
            self.open_project(engine.live.as_ref(), folder);
        }
        let own = || engine.live.connection()?.default_directory();
        if let (Some(prepare), Some(folder)) = (self.folders.get(), folder.or_else(own)) {
            prepare(folder);
        }
    }

    /// Has `settle` called before each start, with the fence of the engine that comes. That is given what the user allowed
    /// as it starts, and keeps it: what nobody knows the end of, because the engine it hung on is gone, is decided before
    /// the next one reads it. Every start waits for this, so it waits for no engine.
    pub(crate) fn settle_first_with(&self, settle: impl Fn(&EpochFence) + Send + Sync + 'static) {
        // The host hands it over once.
        self.generations.settles_first.set(Box::new(settle)).ok();
    }

    /// Hands `answers` to what starts the engines, before the first of them is started.
    pub(crate) fn answer_with(&self, answers: SidecarAnswers) {
        // The composition hands them over once.
        self.generations.answers.set(answers.clone()).ok();
        self.activator.answer_with(answers);
    }

    /// Hands `drawer` to what starts the engines.
    pub(super) fn draw_pages_with(&self, drawer: Arc<dyn PagePort>) {
        self.activator.draw_pages_with(drawer);
    }

    /// [`EngineActivatorPort::left_over`].
    pub(crate) fn left_over(&self) -> EndState {
        self.activator.left_over()
    }

    pub const fn registry(&self) -> &HostResources {
        &self.registry
    }

    fn turns(&self) -> MutexGuard<'_, BTreeMap<SessionId, RunningTurn>> {
        self.turns.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn unattended(&self) -> MutexGuard<'_, BTreeMap<SessionId, Option<CanonicalDirectory>>> {
        self.unattended.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn taken_back(&self) -> MutexGuard<'_, BTreeSet<UnattendedQuestion>> {
        self.taken_back.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Nobody attends `sessions`, each with the project it works in, from now on, and somebody every other
    /// one. The engine is told of them by [`Self::publish_unattended`]; this is what the windows go by,
    /// whether or not an engine runs.
    pub fn attend_all_but(&self, sessions: BTreeMap<SessionId, Option<CanonicalDirectory>>) {
        *self.unattended() = sessions;
    }

    /// Where the runs nobody attends work on the engine of `generation`. One without a project works in the
    /// engine's own folder.
    pub(crate) fn unattended_folders(&self, generation: EngineGeneration) -> BTreeSet<CanonicalDirectory> {
        let projects: Vec<_> = self.unattended().values().cloned().collect();
        let own = || self.live_of(generation)?.connection()?.default_directory().cloned();
        projects.into_iter().filter_map(|project| project.or_else(own)).collect()
    }

    /// The key every request for `purpose` under the current account shares. The engine generation
    /// is not part of it: an engine is what has a generation, so asking for one cannot name it.
    pub fn key(&self, purpose: EnginePurpose) -> Result<ResourceKey, AcquireError> {
        let base = KeyBase {
            account_epoch: KeyPart::Known(self.account()?),
            purpose: KeyPart::Known(purpose),
            manager: self.owner.clone(),
            ..KeyBase::local(self.channel, self.data_root)
        };
        let scope = [(ScopeField::ServerId, "local"), (ScopeField::Projection, "interactive")];
        ResourceKey::new(ResourceKind::Engine, base, &scope)
            .map_err(|_| AcquireError::StartFailed(StartFailure::clean("engine-key-refused")))
    }

    fn activation(&self, demand: EngineDemand, scope: LifecycleScope) -> Result<ActivationRecord, AcquireError> {
        let refused = |code: &str| AcquireError::StartFailed(StartFailure::clean(code));
        let trigger = self.ids.mint_request_id().map_err(|_| refused("request-id-unavailable"))?;
        ActivationRecord::new(demand.policy, demand.reason, scope, trigger, demand.subject)
            .map_err(|_| refused("activation-not-admitted"))
    }

    /// Asking for the engine once the start restores its state is what L3 is; asking for it earlier
    /// stays visible as a start nobody intended.
    fn enter_on_demand(&self) {
        let diagnostics = self.registry.diagnostics();
        if diagnostics.phase() >= StartupPhase::L2 {
            diagnostics.enter_phase(StartupPhase::L3);
        }
    }

    /// The engine that ended by itself since this was asked last. It is let go of now, and what it still had to say
    /// may never arrive.
    pub fn take_loss(&self) -> Option<EngineGeneration> {
        self.settle_losses();
        self.generations.lost.lock().unwrap_or_else(PoisonError::into_inner).take()
    }

    /// A chat ran on the engine that is gone, so another one is [brought back](Self::bring_back) however it ended.
    pub fn left_a_chat(&self) {
        // Only an engine that ended is missed, and the thread that ends this one may not be at it yet.
        let is_over = |state: &RuntimeState| !matches!(state, RuntimeState::Starting | RuntimeState::Ready);
        if let Some((generation, _)) = self.latest().filter(|(_, state)| is_over(state)) {
            self.generations.note(Fact::LetGo(generation));
        }
        self.generations.note(Fact::Missed);
    }

    /// Nobody waits any more for what the engine that is gone was at.
    pub fn nobody_waits(&self) {
        self.generations.note(Fact::NotMissed);
    }

    /// Starts the engine that is to come by itself ([`Next::BringBack`]), if any `may_start` now. It never waits, so it
    /// is called again and again. Nothing the earlier engine was asked to do is asked of the next.
    pub fn bring_back(&self, may_start: bool) {
        let mut brought_back = self.brought_back.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(starting) = &*brought_back {
            match self.poll(starting) {
                EnginePoll::Starting => return,
                EnginePoll::Ready(held) => self.give_back(held),
                EnginePoll::Failed(_) => {
                    self.generations.note(Fact::NotBroughtBack);
                }
            }
            *brought_back = None;
        }
        if !may_start || self.generations.follows(Need::Nobody) != Next::BringBack(Duration::ZERO) {
            return;
        }
        self.generations.note(Fact::BringingBack);
        match self.request(LeaseOwner::Application, EngineDemand::RECOVERY) {
            Ok(EngineAnswer::Ready(held)) => self.give_back(held),
            Ok(EngineAnswer::Starting(starting)) => *brought_back = Some(starting),
            Err(_) => {
                self.generations.note(Fact::NotBroughtBack);
            }
        }
    }

    /// Whether so many engines were lost in a row that none is brought back any more until somebody presses for one.
    pub fn stays_down(&self) -> bool {
        self.generations.follows(Need::Nobody) == Next::GiveUp
    }

    /// Reports every engine that ended by itself as broken, so that the next request gets a new one
    /// instead. Nothing is started for that alone.
    fn settle_losses(&self) {
        let lost: Vec<(EngineGeneration, ResourceKey, LeaseGeneration)> = {
            let instances = self.generations.instances();
            let lost = instances.iter().filter(|(_, instance)| instance.end.is_some_and(ended_by_itself));
            lost.map(|(engine, instance)| (*engine, instance.key.clone(), instance.generation)).collect()
        };
        for (engine, key, generation) in lost {
            // Refused while its start is still being settled and once a stop took it over.
            if self.registry.report_fault(&key, generation).is_ok() {
                self.turns_ended_with(engine);
            }
        }
    }

    /// The engine of `generation` ended, and every turn on it.
    fn turns_ended_with(&self, generation: EngineGeneration) {
        let ended: BTreeMap<SessionId, RunningTurn> = {
            let mut turns = self.turns();
            let (ended, kept) =
                std::mem::take(&mut *turns).into_iter().partition(|(_, turn)| turn.generation == generation);
            *turns = kept;
            ended
        };
        ended.into_values().for_each(|turn| self.give_back(turn.held));
    }

    /// What the account calls models with may have changed: every running engine is brought up to date
    /// as far as it can be, also in the middle of a turn. One that needs a new start for the rest goes
    /// on with what it runs, and the next request that finds it idle replaces it.
    pub fn refresh_models(&self) {
        let running: Vec<EngineInstanceId> =
            self.generations.instances().values().filter_map(|instance| instance.engine).collect();
        for engine in running {
            self.activator.refresh_models(engine);
        }
    }

    /// The code of a plugin in the engine of `generation` does not come back, and is not to be loaded any more.
    pub(crate) fn hangs(&self, generation: EngineGeneration) {
        self.generations.note(Fact::Hangs(generation));
    }

    /// The computer `sleeps` from now on, or woke.
    pub(crate) fn power_changed(&self, sleeps: bool) {
        self.generations.note(if sleeps { Fact::Slept } else { Fact::Woke });
    }

    /// Has every engine that runs take up what changed about the packages
    /// ([`EngineActivatorPort::load_packages`]).
    pub fn load_packages(&self, builtin: serde_json::Map<String, serde_json::Value>, is_new: bool) -> Option<u64> {
        self.activator.load_packages(builtin, is_new)
    }

    /// Looks after the engine, as every now and then. One nothing comes from any more is lost here and now, and then
    /// [ended](Self::settle_losses). One that is to make room for another though nobody needs one ends as soon as it has
    /// nothing to do. Returns whether that other one is to start now.
    pub(crate) fn look_after(&self) -> bool {
        let Some((key, (engine, generation, instance))) = self.running() else { return false };
        self.generations.look_after(self.activator.as_ref(), engine, instance);
        match self.generations.follows(Need::Nobody) {
            Next::Now => {
                self.generations.lose(engine, Fact::Replaced(engine));
                return false;
            }
            Next::WhenIdle { .. } => {}
            Next::Keep | Next::BringBack(_) | Next::UntilUsed | Next::GiveUp => return false,
        }
        // It may have taken up meanwhile what it was behind in.
        let follows = self.follows_for(engine, instance, Need::Nobody);
        let Some(Next::WhenIdle { is_awaited, .. }) = follows else { return false };
        // Whether anything holds it is decided as it is stopped.
        self.registry.expire_idle(&key, generation).is_ok() && is_awaited
    }

    /// The engine of the conversations while one runs, with its key.
    fn running(&self) -> Option<(ResourceKey, (EngineGeneration, LeaseGeneration, EngineInstanceId))> {
        let key = self.key(EnginePurpose::Interactive).ok()?;
        let running = self.generations.of_key(&key)?;
        Some((key, running))
    }

    /// What follows for `need` of the engine `instance` of `generation` ([`Generations::follows_for`]).
    fn follows_for(&self, generation: EngineGeneration, instance: EngineInstanceId, need: Need) -> Option<Next> {
        self.generations.follows_for(self.activator.as_ref(), generation, instance, need)
    }

    /// Hands the user's own configuration to every engine that runs
    /// ([`EngineActivatorPort::hand_over_configuration`]).
    pub fn hand_over_configuration(&self, builtin: serde_json::Map<String, serde_json::Value>) -> HandOver {
        self.activator.hand_over_configuration(builtin)
    }

    /// The user took a folder back that was open for good. An engine that has work keeps its fence and goes on until
    /// that is done. One that nothing needs ends now, with the processes it runs inside that fence.
    pub fn folder_taken_back(&self) {
        self.activator.folder_taken_back();
        let Some((key, (engine, generation, instance))) = self.running() else { return };
        // One that another takes the place of ends as it is [looked after](Self::look_after).
        if let Some(Next::WhenIdle { is_awaited: false, .. }) = self.follows_for(engine, instance, Need::Nobody) {
            // Whether anything holds it is decided as it is stopped.
            self.registry.expire_idle(&key, generation).ok();
        }
    }

    /// Whether the engine that runs for `demand` is still at work without what the user changed since: it calls
    /// models with a key or at an address they replaced or removed, or has a folder open they took back. Work
    /// nobody attends does not begin on it. Asking changes nothing, however often: one without work is let go where
    /// work begins ([`Self::outdated_at_work`]).
    pub(crate) fn is_outdated_at_work(&self, demand: EngineDemand) -> bool {
        let Ok(key) = self.key(demand.purpose) else { return false };
        let Some((engine, generation, instance)) = self.generations.of_key(&key) else { return false };
        let follows = self.follows_for(engine, instance, demand.need());
        let has_work = |slot: SlotView| {
            slot.generation == generation && slot.state() == RuntimeState::Ready && !slot.occupancy.is_idle()
        };
        matches!(follows, Some(Next::WhenIdle { takes_work: false, .. }))
            && self.registry.view(&key).is_some_and(has_work)
    }

    /// Whether nothing new may run inside the fence of the engine of `generation`: it still has a folder open the user
    /// took back.
    pub(crate) fn keeps_out_of_the_fence_of(&self, generation: EngineGeneration) -> bool {
        let engine = self.generations.instances().get(&generation).and_then(|instance| instance.engine);
        engine.is_some_and(|engine| {
            let _ = self.follows_for(generation, engine, Need::InTheFence);
            self.activator.is_behind(engine, Aspect::Folders)
        })
    }

    /// The variable `name` as the engine of `generation` has it.
    pub(crate) fn variable_of(&self, generation: EngineGeneration, name: &str) -> Option<String> {
        let engine = self.generations.instances().get(&generation).and_then(|instance| instance.engine);
        engine.and_then(|engine| self.activator.variable(engine, name))
    }

    /// The folder of the packages the installation comes with.
    pub(crate) fn preinstalled_packages(&self) -> Option<PathBuf> {
        self.activator.preinstalled_packages()
    }

    /// The large parts the installation fetches.
    pub(crate) fn runtimes(&self) -> Option<Arc<dyn RuntimesPort>> {
        self.activator.runtimes()
    }

    /// What the code of a plugin is prepared with.
    pub(crate) fn code_tools(&self) -> Option<Arc<dyn CodeTools>> {
        self.activator.code_tools()
    }

    /// What the installation draws slides with.
    pub(super) fn slide_kit(&self) -> Option<SlideKit> {
        self.activator.slide_kit()
    }

    /// What the installation the engine of `generation` runs from has for `connector`.
    pub(crate) fn app_places_in(&self, generation: EngineGeneration, connector: &str) -> AppPlaces {
        let engine = self.generations.instances().get(&generation).and_then(|instance| instance.engine);
        engine.map(|engine| self.activator.app_places(engine, connector)).unwrap_or_default()
    }

    /// How it is with the application a connector of the engine of `generation` works in.
    pub(crate) fn app_state_in(&self, generation: EngineGeneration, app: &NeededApp<'_>) -> Option<AppState> {
        let engine = self.generations.instances().get(&generation).and_then(|instance| instance.engine)?;
        self.activator.app_state(engine, app)
    }

    /// Whether a container is made or runs for `connector` of the engine of `generation` in `folder`.
    pub(crate) fn contains_in(&self, generation: EngineGeneration, folder: &str, connector: &str) -> bool {
        let engine = self.generations.instances().get(&generation).and_then(|instance| instance.engine);
        engine.is_some_and(|engine| self.activator.contains(engine, folder, connector))
    }

    /// The last start of each connector of the engine of `generation`.
    pub(crate) fn starts_in(&self, generation: EngineGeneration) -> Arc<Starts> {
        let engine = self.generations.instances().get(&generation).and_then(|instance| instance.engine);
        engine.map(|engine| self.activator.starts(engine)).unwrap_or_default()
    }

    /// Another list of models was kept: the engines that run have read the one before.
    pub(crate) fn list_kept(&self) {
        self.generations.lists.fetch_add(1, Ordering::SeqCst);
    }

    /// Stops the engine of the conversations if it has read other files than there are now, whoever still reads from
    /// it. For somebody who knows that no work of the user runs in it.
    pub(crate) fn renew_for_files(&self) {
        if let Some((key, (engine, generation, instance))) = self.running()
            && self.generations.behind(self.activator.as_ref(), engine, instance).contains(&Aspect::Files)
        {
            self.registry.retire(&key, generation);
        }
    }

    /// Stops the engine of `key` if another is to take its place for `demand`, so that the request at hand gets that
    /// one. An engine that still has work keeps running, whoever asks: `true` then, where nothing new may begin on it, or
    /// where the turn that is to begin [still waits](Self::waits_for_holder) `since` then.
    fn outdated_at_work(&self, key: &ResourceKey, demand: EngineDemand, since: MonotonicInstant) -> bool {
        let Some((engine, generation, instance)) = self.generations.of_key(key) else { return false };
        self.activator.refresh_models(instance);
        let follows = self.follows_for(engine, instance, demand.need());
        let Some(Next::WhenIdle { takes_work, .. }) = follows else { return false };
        // Whether anything holds it is decided as it is stopped, so no work gets in between.
        if self.registry.expire_idle(key, generation).is_ok() || takes_work && !self.waits_for_holder(demand, since) {
            return false;
        }
        let runs = |slot: SlotView| slot.generation == generation && slot.state() == RuntimeState::Ready;
        self.registry.view(key).is_some_and(runs)
    }

    /// Whether the turn that begins with `demand` waits for what holds an engine that takes work: it would run without
    /// what the user changed before they sent it. It waits for no other turn, which may take long.
    fn waits_for_holder(&self, demand: EngineDemand, since: MonotonicInstant) -> bool {
        let waited = Duration::from_nanos(self.generations.clock.monotonic().saturating_elapsed_since(since));
        demand.need() == Need::Turn && waited < HOLD_WAIT && self.turns().is_empty()
    }

    fn acquire(
        &self,
        key: &ResourceKey,
        owner: LeaseOwner,
        demand: EngineDemand,
    ) -> Result<Acquisition<EngineRuntimePorts>, AcquireError> {
        let activation = self.activation(demand, crate::runtime::scope_of(&owner))?;
        self.registry.acquire(AcquireRequest { key: key.clone(), owner, activation, wait_ms: ENGINE_START_WAIT_MS })
    }

    /// Asks for the engine of `key`; `None` while the request has to wait for earlier work.
    fn acquire_up_to_date(
        &self,
        key: &ResourceKey,
        owner: LeaseOwner,
        demand: EngineDemand,
        since: MonotonicInstant,
    ) -> Result<Option<Acquisition<EngineRuntimePorts>>, AcquireError> {
        self.settle_losses();
        if self.outdated_at_work(key, demand, since) && demand.waits_for_earlier_work() {
            return Ok(None);
        }
        self.acquire(key, owner, demand).map(Some)
    }

    /// Asks for an engine that calls models the way the account does now, without waiting: it is
    /// ready, it starts on another thread, or it starts once the one that runs has done its work.
    pub fn request(&self, owner: LeaseOwner, demand: EngineDemand) -> Result<EngineAnswer, AcquireError> {
        self.request_since(owner, demand, self.generations.clock.monotonic())
    }

    /// [`Self::request`] of who asks more than once for the same, and waits `since` then: it waits no longer for that.
    pub fn request_since(
        &self,
        owner: LeaseOwner,
        demand: EngineDemand,
        since: MonotonicInstant,
    ) -> Result<EngineAnswer, AcquireError> {
        self.enter_on_demand();
        let key = Arc::new(self.key(demand.purpose)?);
        Ok(match self.acquire_up_to_date(&key, owner.clone(), demand, since)? {
            Some(Acquisition::Ready(leased)) => EngineAnswer::Ready(HeldEngine { key, leased }),
            Some(Acquisition::Waiting(waiter)) => {
                EngineAnswer::Starting(StartingEngine::new(key, WaitsFor::Start(waiter)))
            }
            None => EngineAnswer::Starting(StartingEngine::new(key, WaitsFor::EarlierWork { owner, demand, since })),
        })
    }

    /// Where a waiting request stands, without waiting. An answer other than `Starting` is given
    /// once.
    pub fn poll(&self, starting: &StartingEngine) -> EnginePoll {
        let mut waits = starting.waits();
        let answer = match &*waits {
            WaitsFor::EarlierWork { owner, demand, since } => {
                match self.acquire_up_to_date(&starting.key, owner.clone(), *demand, *since) {
                    Ok(None) => return EnginePoll::Starting,
                    Ok(Some(Acquisition::Waiting(waiter))) => {
                        *waits = WaitsFor::Start(waiter);
                        return EnginePoll::Starting;
                    }
                    Ok(Some(Acquisition::Ready(leased))) => Ok(leased),
                    Err(error) => Err(error),
                }
            }
            WaitsFor::Start(waiter) => match self.registry.poll(*waiter) {
                WaiterPoll::Pending => return EnginePoll::Starting,
                WaiterPoll::Ready(leased) => Ok(leased),
                WaiterPoll::Failed(error) => Err(error),
            },
            WaitsFor::Nothing => Err(AcquireError::Cancelled),
        };
        *waits = WaitsFor::Nothing;
        match answer {
            Ok(leased) => EnginePoll::Ready(HeldEngine { key: Arc::clone(&starting.key), leased }),
            Err(error) => EnginePoll::Failed(error),
        }
    }

    /// Waits for a request, for as long as one start may take also when it waits for earlier work.
    /// Never on the UI thread.
    pub fn wait(&self, starting: &StartingEngine) -> Result<HeldEngine, AcquireError> {
        let deadline = Instant::now() + Duration::from_millis(u64::from(ENGINE_START_WAIT_MS));
        loop {
            match self.poll(starting) {
                EnginePoll::Ready(held) => return Ok(held),
                EnginePoll::Failed(error) => return Err(error),
                EnginePoll::Starting => {}
            }
            let start = match &*starting.waits() {
                WaitsFor::Start(waiter) => Some(*waiter),
                WaitsFor::EarlierWork { .. } | WaitsFor::Nothing => None,
            };
            if let Some(waiter) = start {
                let leased = self.registry.wait(waiter)?;
                return Ok(HeldEngine { key: Arc::clone(&starting.key), leased });
            }
            if Instant::now() >= deadline {
                self.cancel(starting);
                return Err(AcquireError::TimedOut);
            }
            thread::sleep(WORK_POLL);
        }
    }

    /// Ends the engine that runs or starts for `demand` whatever it works on, as the user asked for. The next request
    /// gets another one, once this one is gone, and so does whoever waited for its start.
    pub fn end_running(&self, demand: EngineDemand) {
        self.settle_losses();
        self.generations.note(Fact::Anew);
        let Ok(key) = self.key(demand.purpose) else { return };
        let running = self.generations.of_key(&key);
        let ran = self.registry.replace(&key);
        if let Some((engine, ..)) = running.filter(|(_, generation, _)| Some(*generation) == ran) {
            self.turns_ended_with(engine);
        }
    }

    /// How it is for whoever waits for the engine ([`Life::delay`]).
    pub fn delay(&self) -> Option<Delay> {
        self.generations.life().delay(self.generations.clock.monotonic())
    }

    /// Starts the engine without holding it: it is reclaimed when nobody asks for it in time.
    pub fn prewarm(&self, demand: EngineDemand) -> Result<(), AcquireError> {
        self.enter_on_demand();
        self.settle_losses();
        let key = self.key(demand.purpose)?;
        let activation = self.activation(demand, LifecycleScope::Application)?;
        self.registry.prewarm(key, &activation)
    }

    /// Gives up a waiting request. The start goes on only while someone else waits for it.
    pub fn cancel(&self, starting: &StartingEngine) {
        if let WaitsFor::Start(waiter) = std::mem::replace(&mut *starting.waits(), WaitsFor::Nothing) {
            self.registry.cancel_waiter(waiter);
        }
    }

    /// The account epoch this engine supervisor currently leases engines for.
    pub fn current_account_epoch(&self) -> AccountEpoch {
        AccountEpoch::new(self.account_epoch.load(Ordering::SeqCst))
    }

    /// The account whose engine is handed out now. There is none for work that was [asked for](AskedFor) another one:
    /// whatever hands an engine out asks this, last of all as the call begins.
    fn account(&self) -> Result<AccountEpoch, AcquireError> {
        let current = self.current_account_epoch();
        let is_for_it = ASKED_FOR.with_borrow(|asked| asked.as_ref().is_none_or(|asked| asked.is(current)));
        is_for_it.then_some(current).ok_or(AcquireError::Invalidated)
    }

    /// Whether the engine of `key` is handed out now.
    fn is_handed_out(&self, key: &ResourceKey) -> bool {
        self.account().is_ok_and(|account| key.base().account_epoch == KeyPart::Known(account))
    }

    /// Asks for the engine and waits for it. Never on the UI thread. An engine that still has work is
    /// used as it is: the thread that waits here may be the one that would hear of the end of it. Only a turn of the
    /// user never begins on one that takes nothing new: it waits for the next as [`Self::wait`] does.
    pub fn request_blocking(&self, owner: LeaseOwner, demand: EngineDemand) -> Result<HeldEngine, AcquireError> {
        self.enter_on_demand();
        self.settle_losses();
        let key = Arc::new(self.key(demand.purpose)?);
        let is_a_turn = demand.need() == Need::Turn && demand.waits_for_earlier_work();
        let since = self.generations.clock.monotonic();
        if self.outdated_at_work(&key, demand, since) && is_a_turn {
            return self.wait(&StartingEngine::new(key, WaitsFor::EarlierWork { owner, demand, since }));
        }
        let leased = match self.acquire(&key, owner, demand)? {
            Acquisition::Ready(leased) => leased,
            Acquisition::Waiting(waiter) => self.registry.wait(waiter)?,
        };
        Ok(HeldEngine { key, leased })
    }

    /// [`Self::request_blocking`] for the account of `epoch`: an engine of another one is neither given nor started.
    pub fn request_blocking_for(
        &self,
        owner: LeaseOwner,
        demand: EngineDemand,
        epoch: AccountEpoch,
    ) -> Result<HeldEngine, AcquireError> {
        let asks = || self.request_blocking(owner, demand);
        AskedFor::new(epoch, None).does(asks).unwrap_or(Err(AcquireError::Invalidated))
    }

    /// Runs `call` on the engine `held` holds and gives it back. The engine is not reclaimed during
    /// the call, even when the window it was requested for closes meanwhile. An engine that stopped
    /// or that worked for an earlier account is not called at all.
    fn try_using<T>(&self, held: HeldEngine, call: impl FnOnce(&EngineRuntimePorts) -> T) -> Result<T, AcquireError> {
        // `account_changed` moves the epoch before it stops engines, so one of the two sees it.
        let in_flight = self
            .is_handed_out(&held.key)
            .then(|| self.registry.occupy_under(&held.key, &held.leased.lease, IdleBlocker::InFlight))
            .flatten();
        let answer = in_flight.map(|_in_flight| call(&held.leased.handle)).ok_or(AcquireError::Invalidated);
        self.give_back(held);
        answer
    }

    /// Runs `call` on the engine, starting it if needed ([`Self::request_blocking`]).
    fn with_engine<T>(
        &self,
        demand: EngineDemand,
        call: impl FnOnce(&EngineRuntimePorts) -> T,
    ) -> Result<T, AcquireError> {
        let held = self.request_blocking(LeaseOwner::Application, demand)?;
        self.try_using(held, call)
    }

    /// Runs `call` on the engine that has the work it is about: the one that runs, as it is. One is
    /// started only when none does.
    fn with_engine_at_work<T>(
        &self,
        demand: EngineDemand,
        call: impl FnOnce(&EngineRuntimePorts) -> T,
    ) -> Result<T, AcquireError> {
        let running = self.generations.of_key(&self.key(demand.purpose)?);
        match running.and_then(|(engine, ..)| self.join(engine, LeaseOwner::Application, demand)) {
            Some(held) => self.try_using(held, call),
            None => self.with_engine(demand, call),
        }
    }

    /// Runs `call` on an engine that is up to date for `demand`: one that is being replaced and
    /// takes nothing new is waited for until its replacement is ready.
    fn with_up_to_date_engine<T>(
        &self,
        demand: EngineDemand,
        call: impl FnOnce(&EngineRuntimePorts) -> T,
    ) -> Result<T, AcquireError> {
        let held = match self.request(LeaseOwner::Application, demand)? {
            EngineAnswer::Ready(held) => held,
            EngineAnswer::Starting(starting) => self.wait(&starting)?,
        };
        self.try_using(held, call)
    }

    /// Runs `call` on the connection to the engine that runs, or to one started for it. The engine is
    /// not reclaimed meanwhile, however long that takes; one that stops ends the connection. `None`
    /// when no engine can be asked.
    pub fn on_connection<T>(&self, demand: EngineDemand, call: impl FnOnce(&EngineConnectionHandle) -> T) -> Option<T> {
        self.with_engine_at_work(demand, |engine| engine.live.connection().map(call)).ok().flatten()
    }

    /// The same for what is to work inside the fence of the engine: one that still has a folder open the user
    /// took back is waited for until it has done its work, for as long as one start may take.
    pub fn on_connection_inside_the_fence<T>(
        &self,
        demand: EngineDemand,
        call: impl FnOnce(&EngineConnectionHandle) -> T,
    ) -> Option<T> {
        let running = self.key(demand.purpose).ok().and_then(|key| self.generations.of_key(&key));
        if !running.is_some_and(|(engine, ..)| self.keeps_out_of_the_fence_of(engine)) {
            return self.on_connection(demand, call);
        }
        self.with_up_to_date_engine(demand, |engine| engine.live.connection().map(call)).ok().flatten()
    }

    /// Runs `call` on the connection to the engine of `generation`. `None` once that engine is gone:
    /// none is started in its place.
    pub fn on_connection_of<T>(
        &self,
        generation: EngineGeneration,
        demand: EngineDemand,
        call: impl FnOnce(&EngineConnectionHandle) -> T,
    ) -> Option<T> {
        let held = self.join(generation, LeaseOwner::Application, demand)?;
        self.try_using(held, |engine| engine.live.connection().map(call)).ok().flatten()
    }

    /// Runs `request` for the user on the engine of `generation`, without starting another one. `None` once it is gone.
    pub(crate) fn ask_on<T>(
        &self,
        generation: EngineGeneration,
        request: impl FnOnce(&EngineRuntimePorts) -> T,
    ) -> Option<T> {
        let held = self.join(generation, LeaseOwner::Application, EngineDemand::user("conversation.control"))?;
        self.try_using(held, request).ok()
    }

    /// Runs `call` on the connection to the engine of `generation`, for what a page only shows: that is no use of
    /// the engine, which may be reclaimed meanwhile. `None` once it is gone.
    pub fn glance<T>(
        &self,
        generation: EngineGeneration,
        call: impl FnOnce(&EngineConnectionHandle) -> T,
    ) -> Option<T> {
        self.live_of(generation)?.connection().map(call)
    }

    /// The one place where a turn of the user begins on the engine `held` holds: with a message ([`Self::send`]), and with
    /// one that is sent now or a summary ([`Self::begin_by`]). `folder` is made ready first, which may take long. Whatever
    /// the user changed until then counts: an engine that takes nothing new by now is given back and nothing went out
    /// (`Ok(None)`), for the next one to be asked for. It is held for no longer than that, and never by what still
    /// waits for its turn: that would wait for itself.
    fn begin_turn<T>(
        &self,
        held: HeldEngine,
        folder: &CanonicalDirectory,
        begins: impl FnOnce(&EngineRuntimePorts) -> T,
    ) -> Result<Option<T>, AcquireError> {
        self.try_using(held, |engine| self.gets_ready(engine, Some(folder)).then(|| begins(engine)))
    }

    /// Makes `folder`, or the engine's own, ready for a turn on `engine`, and [looks for the last time](Self::takes_turns).
    pub(crate) fn gets_ready(&self, engine: &EngineRuntimePorts, folder: Option<&CanonicalDirectory>) -> bool {
        self.prepare(engine, folder);
        self.takes_turns(engine)
    }

    /// Whether a turn may begin on `engine` by what the user changed until now. An automation asks where it holds that engine.
    pub(crate) fn takes_turns(&self, engine: &EngineRuntimePorts) -> bool {
        let follows = self.follows_for(engine.generation, engine.instance, Need::Turn);
        !matches!(follows, Some(Next::WhenIdle { takes_work: false, .. }))
            && !self.keeps_out_of_the_fence_of(engine.generation)
    }

    /// Has the turn `request` asks for begin, on the next engine where the one that runs takes nothing new by now. The next
    /// one is asked for no later than one start may take. What waits for its turn meanwhile holds none, so this ends;
    /// it is never called on the UI thread. A message that is kept here moves to the next engine by itself, and waits
    /// for nothing.
    fn begin_by(&self, subject: &'static str, request: &EngineControl) -> Option<Result<(), ControlFailure>> {
        let folder = request.goes_on_in()?;
        let is_kept = matches!(request, EngineControl::SendNow(now) if now.is_kept);
        let moves = || is_kept && self.running_generation().is_some_and(|runs| self.keeps_out_of_the_fence_of(runs));
        let until = Instant::now() + Duration::from_millis(u64::from(ENGINE_START_WAIT_MS));
        while Instant::now() < until && !moves() {
            let held = self.request_blocking(LeaseOwner::Application, EngineDemand::user(subject)).ok()?;
            let begun = self.begin_turn(held, folder, |engine| engine.control.control(request)).ok()?;
            if begun.is_some() {
                return begun;
            }
            thread::sleep(WORK_POLL);
        }
        None
    }

    /// Sends `submission` once on the engine `held` holds, by what is known of the command it goes out as
    /// ([`send_prepared`]). The prompt keeps the engine for its turn, unless the engine certainly did not take it.
    /// Nothing is sent to an engine that is no longer the current one, and the receipt then says that no answer came;
    /// nor to one that [takes nothing new](Self::begin_turn), and then it says that.
    pub fn send(
        &self,
        held: HeldEngine,
        submission: &PromptSubmissionSnapshot,
        looked: Option<Looked<'_>>,
    ) -> PromptReceipt {
        let sent = self.begin_turn(held, &submission.directory, |engine| {
            // Held before the prompt is sent: an engine may report the end of a short turn before it
            // answers the prompt that started it.
            let message = &submission.message_id;
            if let Some(session) = &submission.session_id {
                self.hold_turn(session, engine.generation, Some(message));
            }
            let receipt = send_prepared(engine.prompts.as_ref(), submission, looked);
            let known = match (&receipt.admission, receipt.probed) {
                (PromptAdmission::Admitted, _) => ReconcileOutcome::Accepted,
                _ if receipt.definitely_refused() => ReconcileOutcome::Absent,
                (_, looked_up) => looked_up.unwrap_or(ReconcileOutcome::StillUnknown),
            };
            if let Some(session) = &submission.session_id {
                self.prompt_found(session, message, known);
            }
            receipt
        });
        match sent {
            Ok(sent) => sent.unwrap_or_else(|| PromptReceipt::held_back(HeldBack::OldFence)),
            Err(_) => PromptReceipt::unanswered(),
        }
    }

    /// Holds the engine of `generation`, if it is the one that runs, for a message whose turn it is.
    pub(crate) fn hold(self: &Arc<Self>, generation: EngineGeneration) -> Option<EngineHold> {
        let held = self.join(generation, LeaseOwner::Application, EngineDemand::user(CONVERSATION_SEND))?;
        Some(EngineHold::new(Arc::clone(self), held))
    }

    /// Returns an engine nothing needs any more. One that stopped meanwhile took its leases along.
    pub fn give_back(&self, held: HeldEngine) {
        self.registry.release(&held.key, &held.leased.lease).ok();
    }

    /// Whether an engine for `purpose` runs now.
    pub fn is_running(&self, purpose: EnginePurpose) -> bool {
        self.key(purpose)
            .ok()
            .and_then(|key| self.registry.view(&key))
            .is_some_and(|view| view.state() == RuntimeState::Ready)
    }

    /// Holds the engine of `generation` if it is the one that runs. Never starts one.
    fn join(&self, generation: EngineGeneration, owner: LeaseOwner, demand: EngineDemand) -> Option<HeldEngine> {
        let (key, instance) = {
            let instances = self.generations.instances();
            let running = instances.get(&generation).filter(|instance| instance.end.is_none())?;
            (Arc::new(running.key.clone()), running.generation)
        };
        let activation = self.activation(demand, crate::runtime::scope_of(&owner)).ok()?;
        let leased = self.registry.join_ready(&key, instance, owner, &activation)?;
        Some(HeldEngine { key, leased })
    }

    /// What the engine of `generation` says and takes, without holding it: it may end meanwhile. `None` for
    /// an engine of an earlier account.
    pub(crate) fn live_of(&self, generation: EngineGeneration) -> Option<Arc<dyn EngineLivePort>> {
        let instances = self.generations.instances();
        let there = instances.get(&generation).filter(|instance| self.is_handed_out(&instance.key));
        there.and_then(|instance| instance.live.clone())
    }

    /// What the engine of `generation` reported about the conversations and folders since the last call,
    /// oldest first and of at most `limit` reports at once. Nothing comes from an engine of an earlier
    /// account.
    pub fn notifications(&self, generation: EngineGeneration, limit: usize) -> Vec<EngineLiveNotification> {
        let live = self.live_of(generation);
        let said = live.iter().flat_map(|live| std::iter::from_fn(|| live.next_notification()).take(limit));
        said.filter_map(|said| self.for_the_windows(said)).collect()
    }

    /// What the windows hear of `said`. A run nobody attends is looked up, never followed, and what it
    /// asks for is its engine's to decide (EP-10): nothing of its session gets here, except that a question
    /// of it is due to be taken back, which [`Self::elicitations`] does. A session nobody here sent a
    /// prompt to may work for such a run, which only the engine can tell. It is read first then, and what
    /// it asks for comes with that ([`Self::read_session`], [`Self::elicitations`]).
    fn for_the_windows(&self, said: EngineLiveNotification) -> Option<EngineLiveNotification> {
        let unattended = self.unattended();
        let session = match &said {
            EngineLiveNotification::SessionEvent { session, .. }
            | EngineLiveNotification::HistoryRequired { session }
            | EngineLiveNotification::HelperStarted(Helper { works_for: session, .. })
            | EngineLiveNotification::ApprovalSettled { session, .. } => session,
            EngineLiveNotification::ApprovalAsked(asked) => &asked.session,
            EngineLiveNotification::ElicitationAsked(EngineElicitation {
                prompt: ElicitationPrompt { owner: ElicitationOwner::Session(session), .. },
                ..
            })
            | EngineLiveNotification::ElicitationSettled { owner: ElicitationOwner::Session(session), .. } => session,
            _ => return Some(said),
        };
        if unattended.contains_key(session) {
            // A run works in a folder this host named, so the engine's word for it is never one it cannot read.
            return match said {
                EngineLiveNotification::ElicitationAsked(EngineElicitation { directory: Ok(directory), .. }) => {
                    Some(EngineLiveNotification::ElicitationsRequired { directory })
                }
                _ => None,
            };
        }
        let certain = unattended.is_empty() || self.turns().get(session).is_some_and(|turn| turn.prompted);
        Some(match said {
            EngineLiveNotification::ApprovalAsked(asked) if !certain => {
                EngineLiveNotification::HistoryRequired { session: asked.session }
            }
            EngineLiveNotification::ElicitationAsked(EngineElicitation { directory: Ok(directory), .. })
                if !certain =>
            {
                EngineLiveNotification::ElicitationsRequired { directory }
            }
            said => said,
        })
    }

    /// Whether `session`, which works in `directory`, is a run nobody attends or works for one, as the
    /// engine has it. While it does not say, nobody knows whose what the session asks is.
    fn is_unattended(
        &self,
        live: &dyn EngineLivePort,
        session: &SessionId,
        directory: Option<&CanonicalDirectory>,
    ) -> Result<bool, EngineReadError> {
        // Not held while the engine is asked.
        let unattended = self.unattended().clone();
        let is_one = |session: &SessionId| unattended.contains_key(session);
        let asked = directory.filter(|_| !unattended.is_empty() && !is_one(session));
        let works_for = asked.map(|directory| live.lineage(session, directory)).transpose()?.flatten();
        Ok(is_one(session) || works_for.is_some_and(|all| all.iter().any(is_one)))
    }

    /// The sessions the engine of `generation` runs now and those of `asked`, each with whom it works for; `None`
    /// once that engine is gone. A run nobody attends is not among them, nor what works for one. Never on the UI
    /// thread.
    pub fn session_lines(
        &self,
        asked: &BTreeSet<SessionId>,
        generation: EngineGeneration,
    ) -> Option<Result<Vec<SessionLine>, EngineReadError>> {
        let lines = self.on_live_of(generation, "conversation.subagents", |live| live.session_lines(asked))?;
        let unattended = self.unattended().clone();
        let is_of_a_run = |line: &SessionLine| {
            let works_for = line.line.iter().map(|helper| &helper.works_for);
            std::iter::once(&line.session).chain(works_for).any(|session| unattended.contains_key(session))
        };
        Some(lines.map(|lines| lines.into_iter().filter(|line| !is_of_a_run(line)).collect()))
    }

    /// Reads what the engine of `generation` holds of `session`; `None` once that engine is gone. What
    /// a run nobody attends waits for is not among it. Never on the UI thread.
    pub fn read_session(&self, session: &SessionId, generation: EngineGeneration) -> Option<SessionRead> {
        let owner = LeaseOwner::Session { id: session.clone() };
        let held = self.join(generation, owner, EngineDemand::RECOVERY)?;
        let read = |engine: &EngineRuntimePorts| {
            let history = engine.live.history(session);
            let approvals = engine.live.pending_approvals(session).and_then(|waiting| {
                let Some(EngineApproval { session, directory, .. }) = waiting.first() else { return Ok(waiting) };
                let is_of_a_run = self.is_unattended(engine.live.as_ref(), session, directory.as_ref().ok())?;
                Ok(if is_of_a_run { Vec::new() } else { waiting })
            });
            SessionRead { history, approvals }
        };
        self.try_using(held, read).ok()
    }

    /// Tells the running engine of `purpose` which sessions run without anybody to ask. See
    /// [`EngineLivePort::publish_unattended`]. None is started for it, and one started later knows of no
    /// such session until it is told. Never on the UI thread.
    pub fn publish_unattended(
        &self,
        purpose: EnginePurpose,
        sessions: Vec<UnattendedSession>,
        limit: Duration,
    ) -> UnattendedDelivery {
        let demand = EngineDemand {
            purpose,
            policy: ActivationPolicy::OnEvent,
            reason: ActivationReason::RequiredHook,
            subject: "automation.unattended",
        };
        let running = self.key(purpose).ok().and_then(|key| self.generations.of_key(&key));
        let held = running.and_then(|(engine, ..)| self.join(engine, LeaseOwner::Application, demand));
        let told = held.map(|held| self.try_using(held, |engine| engine.live.publish_unattended(sessions, limit)));
        told.and_then(Result::ok).unwrap_or(UnattendedDelivery::NotDelivered)
    }

    /// Runs `call` on what the engine of `generation` says and takes by itself. See [`Self::on_engine_of`].
    fn on_live_of<T>(
        &self,
        generation: EngineGeneration,
        subject: &'static str,
        call: impl FnOnce(&dyn EngineLivePort) -> T,
    ) -> Option<T> {
        self.on_engine_of(generation, subject, |engine| call(engine.live.as_ref()))
    }

    /// Runs `call` on the engine of `generation`, for a hook of the host. `None` once that engine is gone:
    /// none is started in its place.
    fn on_engine_of<T>(
        &self,
        generation: EngineGeneration,
        subject: &'static str,
        call: impl FnOnce(&EngineRuntimePorts) -> T,
    ) -> Option<T> {
        let demand = EngineDemand {
            policy: ActivationPolicy::OnEvent,
            reason: ActivationReason::RequiredHook,
            ..EngineDemand::user(subject)
        };
        let held = self.join(generation, LeaseOwner::Application, demand)?;
        self.try_using(held, call).ok()
    }

    /// The stored history of `session`, for the user, starting the engine if none runs. Never on the UI thread.
    pub fn history_of(&self, session: &SessionId) -> Result<HistorySnapshot, EngineReadError> {
        let demand = EngineDemand::user("conversation.chats");
        self.with_engine(demand, |engine| engine.live.history(session)).unwrap_or(Err(EngineReadError::Refused))
    }

    /// The projects and conversations the engine of `generation` keeps; `None` once that engine is gone. Never
    /// on the UI thread.
    pub fn chats(&self, generation: EngineGeneration) -> Option<Result<ChatListing, EngineReadError>> {
        self.on_live_of(generation, "conversation.chats", |live| live.chats())
    }

    /// What the last turn of `session` changed, as the engine of `generation` says; `None` once that engine
    /// is gone. Never on the UI thread.
    pub fn turn_changes(
        &self,
        session: &SessionId,
        generation: EngineGeneration,
    ) -> Option<Result<TurnPatches, EngineReadError>> {
        self.on_live_of(generation, "conversation.changes", |live| live.turn_changes(session))
    }

    /// What the tools of `session` and its subagents wrote, as the engine of `generation` says; `None` once
    /// that engine is gone. Never on the UI thread.
    pub fn tool_writes(
        &self,
        session: &SessionId,
        generation: EngineGeneration,
    ) -> Option<Result<ChatWrites, EngineReadError>> {
        self.on_live_of(generation, "conversation.files", |live| live.tool_writes(session))
    }

    /// The questions that wait for an answer in `directory` on the engine of `generation`; `None` once that
    /// engine is gone. What a run nobody attends asks is not among them: it is taken back, so that the turn
    /// goes on without an answer. Never on the UI thread.
    pub fn elicitations(
        &self,
        directory: &CanonicalDirectory,
        generation: EngineGeneration,
    ) -> Option<Result<Vec<EngineElicitation>, EngineReadError>> {
        self.on_engine_of(generation, "conversation.questions", |engine| {
            let mut waiting = Vec::new();
            for asked in engine.live.elicitations(directory)? {
                if let ElicitationOwner::Session(session) = &asked.prompt.owner
                    && self.is_unattended(engine.live.as_ref(), session, Some(directory))?
                {
                    self.take_back(engine, directory, (generation, session.clone(), asked.prompt.id.clone()));
                } else {
                    waiting.push(asked);
                }
            }
            Ok(waiting)
        })
    }

    /// Takes `question`, which waits in `directory`, back on the engine that asks it, once however often it
    /// is heard of. Where the engine may not have heard that, it is told again only while it still names the
    /// question. One that is not known to be over then is due again with the next look at its folder.
    fn take_back(&self, engine: &EngineRuntimePorts, directory: &CanonicalDirectory, question: UnattendedQuestion) {
        {
            let mut taken_back = self.taken_back();
            // The questions of an engine are gone with it.
            taken_back.retain(|(generation, ..)| *generation >= question.0);
            if !taken_back.insert(question.clone()) {
                return;
            }
        }
        let (_, session, id) = &question;
        let reply = ElicitationReply {
            id: id.clone(),
            owner: ElicitationOwner::Session(session.clone()),
            resolution: ElicitationResolution::Cancelled { message: None },
        };
        for _ in 0..TAKE_BACK_ATTEMPTS {
            match engine.control.settle_elicitation(&reply) {
                // One that was refused would be again.
                Ok(()) | Err(ControlFailure::Refused | ControlFailure::Busy) => return,
                Err(ControlFailure::EngineOffline) => break,
                Err(ControlFailure::Unconfirmed) => {}
            }
            let Ok(waiting) = engine.live.elicitations(directory) else { break };
            if !waiting.iter().any(|asked| asked.prompt.id == *id) {
                return;
            }
        }
        self.taken_back().remove(&question);
    }

    /// Tells the engine of `generation` that the windows have `folders` open. It is not held for that: a
    /// window that only stays open is no reason to keep an engine nobody uses. Never on the UI thread.
    /// Returns those it did not take.
    pub fn folders_viewed(
        &self,
        generation: EngineGeneration,
        mut folders: Vec<CanonicalDirectory>,
    ) -> Vec<CanonicalDirectory> {
        let live = self.live_of(generation);
        folders.retain(|folder| !live.as_ref().is_some_and(|live| live.folder_viewed(folder)));
        folders
    }

    /// Opens `directories` in the fence of the engine of `generation`. See
    /// [`EngineLivePort::open_directories`]. One that is gone confirms nothing.
    pub fn open_directories(
        &self,
        generation: EngineGeneration,
        directories: &[CanonicalDirectory],
        limit: Duration,
    ) -> DirectoryOpened {
        self.on_live_of(generation, "permissions.directory", |live| live.open_directories(directories, limit))
            .unwrap_or(DirectoryOpened::Unconfirmed)
    }

    /// Closes `directories` again in the fence of the engine of `generation`.
    pub fn close_directories(
        &self,
        generation: EngineGeneration,
        directories: &[CanonicalDirectory],
        limit: Duration,
    ) -> DirectoryOpened {
        let closed =
            self.on_live_of(generation, "permissions.directory", |live| live.close_directories(directories, limit));
        closed.unwrap_or_else(|| {
            // An engine that is gone holds no fence any more. The one that runs may have been given them: their rules could
            // not be taken back before it started.
            self.folder_taken_back();
            DirectoryOpened::Opened
        })
    }

    /// [`Self::open_directories`] for one directory.
    pub fn open_directory(
        &self,
        generation: EngineGeneration,
        directory: &CanonicalDirectory,
        limit: Duration,
    ) -> DirectoryOpened {
        self.open_directories(generation, std::slice::from_ref(directory), limit)
    }

    /// Where what `asked` installs goes. See [`EngineLivePort::destinations`].
    pub fn destinations(&self, asked: &EngineApproval, cwd: &CanonicalDirectory) -> Vec<Destination> {
        self.on_live_of(asked.fence.engine_generation, "permissions.install", |live| live.destinations(asked, cwd))
            .unwrap_or_default()
    }

    /// The user allowed `grant` of the engine of `generation` for good. See [`EngineLivePort::allowed_for_good`].
    pub fn allowed_for_good(&self, generation: EngineGeneration, grant: &AllowedInstallGrant<'_>) {
        // Where the engine is gone, their folders are asked about again.
        self.on_live_of(generation, "permissions.install", |live| live.allowed_for_good(grant));
    }

    /// Gives the running engine of `purpose` the credentials that count now. See
    /// [`EngineLivePort::push_credentials`]. One started later gets them as it starts.
    pub fn push_credentials(&self, purpose: EnginePurpose, limit: Duration) -> RevisionDelivery {
        let running = self.key(purpose).ok().and_then(|key| self.generations.of_key(&key));
        let pushed = running.and_then(|(engine, ..)| {
            self.on_live_of(engine, "extensions.credentials", |live| live.push_credentials(limit))
        });
        pushed.unwrap_or(RevisionDelivery::NotDelivered)
    }

    /// Tells the interactive engine, if one runs, that the user opened a file. See
    /// [`EngineLivePort::package_file_opened`].
    pub fn package_file_opened(&self, open: PackageLanguageOpen) -> bool {
        let running = self.running_generation();
        let told = running
            .and_then(|engine| self.on_live_of(engine, "extensions.language", |live| live.package_file_opened(open)));
        told.unwrap_or(false)
    }

    /// Has the plugins in the interactive engine, if one runs, hear `news` of its chats. See
    /// [`EngineLivePort::plugins_hear`].
    pub fn plugins_hear(&self, news: &[NewsOfChat]) {
        if let Some(live) = self.running_generation().and_then(|engine| self.live_of(engine)) {
            news.iter().for_each(|news| live.plugins_hear(news));
        }
    }

    /// Reads the history of `session`, which an automation run had, from the engine: the runs are not
    /// among the conversations this host follows. Never on the UI thread.
    pub fn run_history(&self, session: &SessionId) -> Option<HistorySnapshot> {
        let demand = EngineDemand::automation(ActivationPolicy::OnDemand, ActivationReason::UserAction);
        self.with_engine_at_work(demand, |engine| engine.live.history(session)).ok()?.ok()
    }

    /// What an automation run left, which was the turn of the prompt `opened` in `session`: the outer `None` while
    /// nobody answers, the inner one when that prompt is gone. Never on the UI thread.
    pub fn run_left(&self, session: &SessionId, opened: &MessageId) -> Option<Option<TurnLeft>> {
        let demand = EngineDemand::automation(ActivationPolicy::OnDemand, ActivationReason::UserAction);
        self.with_engine_at_work(demand, |engine| engine.live.turn_left(session, opened)).ok()?.ok()
    }

    /// Reads again what the engine of `generation` registered. Never on the UI thread.
    pub fn refresh_registration(&self, generation: EngineGeneration) {
        let demand = EngineDemand {
            policy: ActivationPolicy::OnEvent,
            reason: ActivationReason::CapabilityDiscovery,
            ..EngineDemand::user("models.refresh")
        };
        let Some(held) = self.join(generation, LeaseOwner::Application, demand) else { return };
        self.try_using(held, |engine| self.generations.registered(generation, engine.registration.snapshot())).ok();
    }

    /// A turn of `session` runs on the engine of `generation`: it is not reclaimed until the turn
    /// ends. A turn is never a reason to start an engine, and one on a later engine takes the place
    /// of what an earlier engine left. Returns whether the turn was not known before.
    pub fn turn_started_in(&self, session: &SessionId, generation: EngineGeneration) -> bool {
        self.hold_turn(session, generation, None)
    }

    /// Keeps the engine of `generation` for the turn of `session`: one that runs, or the one that
    /// `sent` may start.
    fn hold_turn(&self, session: &SessionId, generation: EngineGeneration, sent: Option<&MessageId>) -> bool {
        // Held while the lease is taken, so an account change ends this turn like every other one.
        let mut turns = self.turns();
        if let Some(turn) = turns.get_mut(session).filter(|turn| turn.generation >= generation) {
            if turn.generation == generation {
                turn.runs |= sent.is_none();
                turn.prompted |= sent.is_some();
                turn.unconfirmed.extend(sent.cloned());
            }
            return false;
        }
        let owner = LeaseOwner::Session { id: session.clone() };
        let Some(held) = self.join(generation, owner, EngineDemand::user("running-turn")) else { return false };
        let (runs, prompted, unconfirmed) = (sent.is_none(), sent.is_some(), sent.cloned().into_iter().collect());
        let turn = RunningTurn { generation, held, runs, prompted, unconfirmed };
        if let Some(earlier) = turns.insert(session.clone(), turn) {
            self.give_back(earlier.held);
        }
        true
    }

    /// What is known now of the prompt `message` of `session`. A turn the engine took no prompt of
    /// does not run and keeps nothing; while that is not known, its engine stays.
    fn prompt_found(&self, session: &SessionId, message: &MessageId, outcome: ReconcileOutcome) {
        let ended = {
            let mut turns = self.turns();
            // The turn may have ended before the answer to its prompt came.
            let Some(turn) = turns.get_mut(session).filter(|turn| turn.unconfirmed.contains(message)) else { return };
            match outcome {
                ReconcileOutcome::StillUnknown => return,
                ReconcileOutcome::Accepted => turn.runs = true,
                ReconcileOutcome::Absent => {}
            }
            turn.unconfirmed.remove(message);
            let over = !turn.runs && turn.unconfirmed.is_empty();
            over.then(|| turns.remove(session)).flatten()
        };
        if let Some(ended) = ended {
            self.give_back(ended.held);
        }
    }

    /// Nobody will look for the prompt `message` of `session` any more: it keeps no engine. A turn it
    /// did start is kept from the moment the engine reports it.
    pub fn prompt_given_up(&self, session: &SessionId, message: &MessageId) {
        self.prompt_found(session, message, ReconcileOutcome::Absent);
    }

    /// The turn of `session` on the engine of `generation` ended; the engine is reclaimed once
    /// nothing else holds it. A turn on another engine goes on.
    pub fn turn_ended_in(&self, session: &SessionId, generation: EngineGeneration) {
        let ended = {
            let mut turns = self.turns();
            let current = turns.get(session).is_some_and(|turn| turn.generation == generation);
            current.then(|| turns.remove(session)).flatten()
        };
        if let Some(ended) = ended {
            self.give_back(ended.held);
        }
    }

    /// The work of `session` is over, whichever engine it ran on.
    pub fn work_settled(&self, session: &SessionId) {
        let ended = self.turns().remove(session);
        if let Some(ended) = ended {
            self.give_back(ended.held);
        }
    }

    /// Sessions whose turn holds an engine now.
    pub fn running_turns(&self) -> Vec<SessionId> {
        self.turns().keys().cloned().collect()
    }

    /// The account changed: engines of the earlier one stop and requests made under it end.
    pub fn account_changed(&self, epoch: AccountEpoch) {
        // At once: the engine of the next one may start before this one has ended, however it does.
        let latest = self.generations.life().latest();
        if let Some((generation, None)) = latest {
            self.generations.note(Fact::LetGo(generation));
        }
        self.account_epoch.store(epoch.get(), Ordering::SeqCst);
        // It may go on for some seconds, but not with the credentials of whoever is gone.
        self.refresh_models();
        self.registry.invalidate(&FenceChange::Account(epoch));
        self.turns().clear();
    }

    /// An engine adapter reported `generation`; later starts get later ones.
    pub fn generation_seen(&self, generation: EngineGeneration) {
        self.generations.next.fetch_max(generation.get().saturating_add(1), Ordering::SeqCst);
    }

    /// The models and tools the running interactive engine registered. One of an earlier account may still be
    /// ending; it says nothing for the account now.
    pub fn registration(&self) -> Option<Result<EngineModelsSnapshot, CatalogError>> {
        let instances = self.generations.instances();
        let latest = self.generations.latest();
        let (generation, facts) = latest.as_ref()?;
        self.is_handed_out(&instances.get(generation)?.key).then(|| facts.clone())
    }

    /// The generation of the interactive engine that runs now. One that was told to stop is none any more, also
    /// before the thread that ends it is at it: nobody gets an answer from it.
    pub fn running_generation(&self) -> Option<EngineGeneration> {
        self.latest().filter(|(_, state)| *state == RuntimeState::Ready).map(|(generation, _)| generation)
    }

    /// The engines that are there, those that still start or end among them. One the host let go of goes by no number
    /// here until it has ended: it may be the first there was.
    pub fn there(&self) -> Vec<EngineGeneration> {
        let mut there: Vec<_> = self.generations.instances().keys().copied().collect();
        // Looked at after the book: whoever had left that by then was ending already.
        if self.registry.is_in_between(ResourceKind::Engine) {
            there.push(EngineGeneration::new(0));
        }
        there
    }

    /// Does `work` where none is [there](Self::there), and lets none begin before it is done. Returns whether it was.
    /// Whoever starts an engine meanwhile waits for it, so it waits for none.
    pub fn between_engines(&self, work: &mut dyn FnMut()) -> bool {
        let begins = self.generations.begins();
        let is_free = self.there().is_empty();
        if is_free {
            work();
        }
        drop(begins);
        is_free
    }

    /// The engine that registered last and was not let go of yet, and how it is with that.
    fn latest(&self) -> Option<(EngineGeneration, RuntimeState)> {
        let generation = self.generations.latest().as_ref().map(|(generation, _)| *generation)?;
        let (key, instance) = {
            let instances = self.generations.instances();
            let latest = instances.get(&generation)?;
            (latest.key.clone(), latest.generation)
        };
        let view = self.registry.view(&key).filter(|view| view.generation == instance);
        Some((generation, view.map_or(RuntimeState::Dormant, |view| view.state())))
    }

    /// The engine port of automation runs that start for `reason`.
    pub fn automation(self: &Arc<Self>, policy: ActivationPolicy, reason: ActivationReason) -> LazyAutomation {
        LazyAutomation { engine: Arc::clone(self), policy, reason }
    }
}

/// Nothing is known to have been sent or not: the receipt is looked up by its id, never resent.
fn unanswered<E>() -> MutationFailure<E> {
    MutationFailure::Ambiguous { correlation_id: String::new(), cause: AmbiguousCause::Transport }
}

impl PromptTransportPort for LazyEngine {
    fn submit(&self, submission: &PromptSubmissionSnapshot) -> PromptAdmission {
        let demand = EngineDemand::user("conversation.send");
        let submit = |engine: &EngineRuntimePorts| {
            self.prepare(engine, Some(&submission.directory));
            engine.prompts.submit(submission)
        };
        self.with_engine(demand, submit).unwrap_or_else(|_| PromptAdmission::Rejected { failure: unanswered() })
    }

    fn called(
        &self,
        directory: &CanonicalDirectory,
        name: &str,
        picked: Option<CallKind>,
    ) -> Result<Option<CallKind>, CallsUnread> {
        let demand = EngineDemand::user("conversation.send");
        self.with_engine(demand, |engine| engine.prompts.called(directory, name, picked)).unwrap_or(Err(CallsUnread))
    }

    fn call(&self, submission: &PromptSubmissionSnapshot, call: &SlashCall<'_>) -> PromptAdmission {
        let demand = EngineDemand::user("conversation.send");
        self.with_engine(demand, |engine| engine.prompts.call(submission, call))
            .unwrap_or_else(|_| PromptAdmission::Rejected { failure: unanswered() })
    }
}

impl PromptReconcilePort for LazyEngine {
    fn probe_admitted(&self, session: &SessionId, message: &MessageId) -> ReconcileOutcome {
        let demand = EngineDemand::user("conversation.send");
        let found = self
            .with_engine_at_work(demand, |engine| engine.prompts.probe_admitted(session, message))
            .unwrap_or(ReconcileOutcome::StillUnknown);
        self.prompt_found(session, message, found);
        found
    }

    fn probe_queued(&self, session: &SessionId, message: &MessageId) -> QueuedProbe {
        let demand = EngineDemand::user("conversation.send");
        self.with_engine_at_work(demand, |engine| engine.prompts.probe_queued(session, message))
            .unwrap_or(QueuedProbe::StillUnknown)
    }

    fn before_command(&self, submission: &PromptSubmissionSnapshot, name: &str) -> Option<SentCommand> {
        let demand = EngineDemand::user("conversation.send");
        self.with_engine(demand, |engine| engine.prompts.before_command(submission, name)).ok().flatten()
    }

    fn probe_command(&self, submission: &PromptSubmissionSnapshot, sent: &SentCommand) -> ReconcileOutcome {
        let demand = EngineDemand::user("conversation.send");
        let found = self
            .with_engine_at_work(demand, |engine| engine.prompts.probe_command(submission, sent))
            .unwrap_or(ReconcileOutcome::StillUnknown);
        if let Some(session) = &submission.session_id {
            self.prompt_found(session, &submission.message_id, found);
        }
        found
    }
}

impl EngineControlPort for LazyEngine {
    /// A transcript of an attached file starts the engine, and so does a change of a chat it keeps: of its name, of
    /// what was said in it, or its end, and a message that waits there. Everything else addresses work of an engine
    /// that already runs: with none running there is nothing to stop, and none is started for it.
    fn control(&self, request: &EngineControl) -> Result<(), ControlFailure> {
        let ask = |engine: &EngineRuntimePorts| engine.control.control(request);
        let answer = match request {
            EngineControl::StartTranscript { .. } => {
                let demand = EngineDemand {
                    policy: ActivationPolicy::OnEvent,
                    reason: ActivationReason::Attachment,
                    ..EngineDemand::user("conversation.attachment")
                };
                self.with_engine(demand, ask).ok()
            }
            EngineControl::Rename { .. } | EngineControl::Delete { .. } => {
                self.with_engine(EngineDemand::user("conversation.chats"), ask).ok()
            }
            // The chat is on screen whether or not its engine still runs.
            EngineControl::Revert { .. } | EngineControl::Unrevert { .. } => {
                self.with_engine(EngineDemand::user("conversation.edit"), ask).ok()
            }
            EngineControl::Compact { .. } => self.begin_by(CONVERSATION_COMPACT, request),
            EngineControl::SendNow(_) => self.begin_by(CONVERSATION_SEND, request),
            EngineControl::Interrupt { .. }
            | EngineControl::StopCommand { .. }
            | EngineControl::CancelQueued { .. }
            | EngineControl::CancelTranscript { .. } => {
                let demand = EngineDemand::user("conversation.control");
                self.at_running(demand, ask)
            }
        };
        let answer = answer.unwrap_or(Err(ControlFailure::EngineOffline));
        // Whoever asked has gone by now, and for whoever is there it confirms nothing.
        if self.account().is_err() { answer.and(Err(ControlFailure::Unconfirmed)) } else { answer }
    }

    /// A question is of the engine that asked it, so none is started to hear the answer. Once the one of
    /// this application has ended nobody waits for it any more: there is nothing left to take back, while
    /// an answer goes nowhere, which the user has to know. Any other engine may only be out of reach.
    fn settle_elicitation(&self, reply: &ElicitationReply) -> Result<(), ControlFailure> {
        let demand = EngineDemand::user("conversation.question");
        let answer = self.at_running(demand, |engine| engine.control.settle_elicitation(reply));
        answer.unwrap_or_else(|| {
            let taken_back = matches!(reply.resolution, ElicitationResolution::Cancelled { .. });
            let ended = self.owner == ServerOwner::Managed && self.running_generation().is_none();
            if taken_back && ended { Ok(()) } else { Err(ControlFailure::EngineOffline) }
        })
    }
}

impl LazyEngine {
    /// Runs `call` on the interactive engine that runs. `None` without one: none is started for it.
    fn at_running<T>(&self, demand: EngineDemand, call: impl FnOnce(&EngineRuntimePorts) -> T) -> Option<T> {
        let held = self.join(self.running_generation()?, LeaseOwner::Application, demand)?;
        self.try_using(held, call).ok()
    }

    /// Gives an answer to the engine that asked under `fence`. Once that is gone, or its account, it reaches nobody.
    fn reply(
        &self,
        fence: &EpochFence,
        reply: impl FnOnce(&dyn ApprovalReplyPort) -> Result<(), MutationFailure<codepuppy_permissions::DomainError>>,
    ) -> Result<(), MutationFailure<codepuppy_permissions::DomainError>> {
        let reply = |engine: &EngineRuntimePorts| reply(engine.approvals.as_ref());
        self.on_engine_of(fence.engine_generation, "conversation.approval", reply)
            .unwrap_or(Err(MutationFailure::definite(codepuppy_permissions::DomainError::StaleFence)))
    }
}

impl ApprovalReplyPort for LazyEngine {
    fn is_there(&self, fence: &EpochFence) -> bool {
        self.on_engine_of(fence.engine_generation, "conversation.approval", |_| ()).is_some()
    }

    fn reply_once(
        &self,
        request: &ApprovalRequestId,
        fence: &EpochFence,
    ) -> Result<(), MutationFailure<codepuppy_permissions::DomainError>> {
        self.reply(fence, |port| port.reply_once(request, fence))
    }

    fn reply_reject(
        &self,
        request: &ApprovalRequestId,
        fence: &EpochFence,
    ) -> Result<(), MutationFailure<codepuppy_permissions::DomainError>> {
        self.reply(fence, |port| port.reply_reject(request, fence))
    }
}

/// The rules of the tools of the `account` under `fence`, as the extension of its engine keeps them.
pub struct EngineToolRules<'a> {
    pub engine: &'a LazyEngine,
    pub fence: &'a EpochFence,
    pub account: AccountPartition,
}

const fn rules_of(place: &ToolRulePlace) -> ToolRulesOf {
    if place.is_everywhere { ToolRulesOf::Everywhere } else { ToolRulesOf::Folder }
}

impl EngineToolRules<'_> {
    /// Runs `call` about the rules of `account` on the engine of the fence, if they are its. Where that is gone it runs on
    /// the one that runs now for the same account, unless it `is_answer` to what that engine asked: nobody else waits for
    /// one. None is started for it: whoever calls this has the desk, and every start waits for that
    /// ([`LazyEngine::settle_first_with`]).
    fn on_engine<T>(
        &self,
        account: &AccountPartition,
        is_answer: bool,
        call: impl FnOnce(&dyn EngineLivePort) -> T,
    ) -> Option<T> {
        let engines = self.engine;
        if *account != self.account {
            return None;
        }
        let joined =
            |engine| engines.join(engine, LeaseOwner::Application, EngineDemand::user("approvals.tool_policy"));
        let calls = || {
            let held = joined(self.fence.engine_generation).or_else(|| {
                let (_, (running, ..)) = engines.running().filter(|_| !is_answer)?;
                joined(running)
            })?;
            engines.try_using(held, |engine| call(engine.live.as_ref())).ok()
        };
        AskedFor::new(self.fence.account_epoch, None).does(calls).flatten()
    }
}

impl ToolRules for EngineToolRules<'_> {
    fn rule(&self, place: &ToolRulePlace, about: &ToolPolicySelector) -> Result<KnownRule, StorageFailure> {
        let (directory, of) = (place.directory.as_ref(), rules_of(place));
        let read = self.on_engine(&place.account, false, |engine| engine.tool_inventory(directory, of));
        read.and_then(Result::ok).map(|rules| rules.known_rule(about)).ok_or(StorageFailure::Other)
    }

    fn set(
        &self,
        place: &ToolRulePlace,
        about: &ToolPolicySelector,
        rule: Option<&ToolPolicyRecord>,
        is_answer: bool,
    ) -> Result<(), MutationFailure<StorageFailure>> {
        let (directory, of) = (place.directory.as_ref(), rules_of(place));
        let done = self.on_engine(&place.account, is_answer, |engine| match rule {
            Some(rule) => engine.set_tool_rule(directory, of, rule),
            None => engine.connection().ok_or(ToolRulesError::Starting)?.remove_tool_rule(directory, of, about),
        });
        done.unwrap_or(Err(ToolRulesError::Starting)).map_err(|error| match error {
            // It may have been written all the same.
            ToolRulesError::NotWritten | ToolRulesError::NoAnswer | ToolRulesError::Malformed => {
                MutationFailure::Ambiguous { correlation_id: about.rule_id(), cause: AmbiguousCause::Timeout }
            }
            _ => MutationFailure::definite(StorageFailure::Other),
        })
    }
}

/// The registrations of the engine that runs, else those of its last run as `at_rest` reads them.
/// Reading them never starts an engine and never waits for one.
pub struct LazyRegistration {
    engine: Arc<LazyEngine>,
    at_rest: Box<dyn RegistrationSource>,
}

impl LazyRegistration {
    pub fn new(engine: Arc<LazyEngine>, at_rest: Box<dyn RegistrationSource>) -> Self {
        Self { engine, at_rest }
    }
}

impl RegistrationSource for LazyRegistration {
    fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
        self.engine.registration().unwrap_or_else(|| self.at_rest.snapshot())
    }

    fn keep(&self) -> Result<(), CatalogError> {
        self.engine.keep_registration()
    }
}

/// The engine as automation runs use it. A run keeps it until the run is settled.
pub struct LazyAutomation {
    engine: Arc<LazyEngine>,
    policy: ActivationPolicy,
    reason: ActivationReason,
}

impl LazyAutomation {
    fn call<T>(&self, call: impl FnOnce(&EngineRuntimePorts) -> T) -> Result<T, AcquireError> {
        self.engine.with_engine(EngineDemand::automation(self.policy, self.reason), call)
    }
}

impl AutomationEnginePort for LazyAutomation {
    /// A run begins nowhere but on an engine that has confirmed it as one nobody attends, which this one was not asked.
    fn stage(&self, _: &StageRequest) -> Result<(), MutationFailure<EngineRefusal>> {
        Err(MutationFailure::definite(EngineRefusal::InvalidRequest))
    }

    fn ask(&self, question: &Question) -> Result<(), MutationFailure<EngineRefusal>> {
        self.call(|engine| {
            let asked = engine.automation.ask(question);
            if !matches!(asked, Err(MutationFailure::Definite { .. })) {
                self.engine.turn_started_in(&question.staged.session_id, engine.generation);
            }
            asked
        })
        .unwrap_or_else(|_| Err(unanswered()))
    }

    /// Only the engine that has it takes it away; one that ended is not started for that.
    fn remove(&self, staged: &StagedPromptRef) -> bool {
        let demand = EngineDemand::automation(ActivationPolicy::OnEvent, ActivationReason::Recovery);
        self.engine.with_engine_at_work(demand, |engine| engine.automation.remove(staged)).unwrap_or(false)
    }

    fn steer(&self, staged: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
        self.call(|engine| {
            let steered = engine.automation.steer(staged);
            if steered.is_ok() {
                self.engine.turn_started_in(&staged.session_id, engine.generation);
            }
            steered
        })
        .unwrap_or_else(|_| Err(unanswered()))
    }

    fn cancel(&self, staged: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
        let demand = EngineDemand::automation(self.policy, self.reason);
        let cancelled = self.engine.with_engine_at_work(demand, |engine| engine.automation.cancel(staged));
        let cancelled = cancelled.unwrap_or_else(|_| Err(unanswered()));
        if cancelled.is_ok() {
            self.engine.work_settled(&staged.session_id);
        }
        cancelled
    }

    /// A run left unfinished is looked up on the engine that holds it, so this is a recovery.
    fn probe(&self, staged: &StagedPromptRef) -> StagedProbe {
        let demand = EngineDemand::automation(ActivationPolicy::OnEvent, ActivationReason::Recovery);
        self.engine
            .with_engine_at_work(demand, |engine| engine.automation.probe(staged))
            .unwrap_or(StagedProbe::Unreachable { cause: AmbiguousCause::Transport })
    }

    /// Read from the engine that just said how the run ended, and from no other.
    fn report_text(
        &self,
        staged: &StagedPromptRef,
        report: &PreviewResourceRef,
    ) -> Result<Option<String>, AmbiguousCause> {
        let demand = EngineDemand::automation(ActivationPolicy::OnEvent, ActivationReason::Recovery);
        self.engine
            .with_engine_at_work(demand, |engine| engine.automation.report_text(staged, report))
            .unwrap_or(Err(AmbiguousCause::Transport))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(crate) mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::{Receiver, Sender, channel};

    use codepuppy_contracts::entities::AccountId;
    use codepuppy_contracts::models::{ModelId, ProviderId};
    use codepuppy_contracts::ports::{ManualClock, SequentialIdMint};
    use codepuppy_contracts::primitives::UtcTimestamp;
    use codepuppy_permissions::partitions::account_partition;
    use codepuppy_platform::{BrowserError, BrowserOpener, HttpUrl};

    use super::super::connectors::{EngineConnectorLauncher, EngineConnectors};
    use super::*;
    use crate::application::extensions_host::ConnectorLauncher;
    use crate::runtime::TaskSubmitError;
    use crate::runtime::resource_registry::RuntimeWork;

    struct StandInPorts {
        generation: EngineGeneration,
        reads_late: Mutex<Option<Late>>,
    }

    /// Says that it is there, and goes on once the other end is told or gone.
    type Late = (Sender<()>, Receiver<()>);

    impl PromptTransportPort for StandInPorts {
        fn submit(&self, _: &PromptSubmissionSnapshot) -> PromptAdmission {
            unreachable!("no prompt is sent in this test")
        }
    }

    impl PromptReconcilePort for StandInPorts {
        fn probe_admitted(&self, _: &SessionId, _: &MessageId) -> ReconcileOutcome {
            unreachable!("no prompt is reconciled in this test")
        }
    }

    impl EngineControlPort for StandInPorts {
        fn control(&self, _: &EngineControl) -> Result<(), ControlFailure> {
            Ok(())
        }

        fn settle_elicitation(&self, _: &ElicitationReply) -> Result<(), ControlFailure> {
            Ok(())
        }
    }

    impl ApprovalReplyPort for StandInPorts {
        fn reply_once(
            &self,
            _: &ApprovalRequestId,
            _: &EpochFence,
        ) -> Result<(), MutationFailure<codepuppy_permissions::DomainError>> {
            Ok(())
        }

        fn reply_reject(
            &self,
            _: &ApprovalRequestId,
            _: &EpochFence,
        ) -> Result<(), MutationFailure<codepuppy_permissions::DomainError>> {
            Ok(())
        }
    }

    impl RegistrationSource for StandInPorts {
        fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
            if let Some((is_there, goes_on)) = self.reads_late.lock().unwrap().take() {
                is_there.send(()).unwrap();
                goes_on.recv().ok();
            }
            let model = EngineModelRef {
                provider_id: ProviderId::new("deepseek-byok").unwrap(),
                model_id: ModelId::new("deepseek-chat").unwrap(),
            };
            Ok(EngineModelsSnapshot { generation: self.generation, facts: EngineModelFacts::Ready(vec![model]) })
        }
    }

    impl AutomationEnginePort for StandInPorts {
        fn stage(&self, _: &StageRequest) -> Result<(), MutationFailure<EngineRefusal>> {
            Ok(())
        }

        fn steer(&self, _: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
            Ok(())
        }

        fn ask(&self, _: &Question) -> Result<(), MutationFailure<EngineRefusal>> {
            Ok(())
        }

        fn remove(&self, _: &StagedPromptRef) -> bool {
            false
        }

        fn cancel(&self, _: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
            Ok(())
        }

        fn probe(&self, _: &StagedPromptRef) -> StagedProbe {
            StagedProbe::Absent
        }

        fn report_text(&self, _: &StagedPromptRef, _: &PreviewResourceRef) -> Result<Option<String>, AmbiguousCause> {
            Ok(None)
        }
    }

    impl EngineLivePort for StandInPorts {
        fn next_notification(&self) -> Option<EngineLiveNotification> {
            None
        }

        fn history(&self, _: &SessionId) -> Result<HistorySnapshot, EngineReadError> {
            Err(EngineReadError::SessionNotFound)
        }

        fn pending_approvals(&self, _: &SessionId) -> Result<Vec<EngineApproval>, EngineReadError> {
            Ok(Vec::new())
        }
    }

    #[derive(Default)]
    struct StandInActivator {
        starts: AtomicUsize,
        stops: AtomicUsize,
        files_behind_through: AtomicU64,
        account_behind_through: AtomicU64,
        /// So many of its first starts go on until they are given up.
        hangs_through: AtomicUsize,
        /// This one of them comes up just then all the same.
        comes_up: AtomicUsize,
        /// What goes on while the next one ends, and what is known of that then.
        ends: Mutex<Option<Box<dyn FnOnce() -> StopReport + Send>>>,
        /// What the next one registers is read late.
        reads_late: Mutex<Option<Late>>,
    }

    impl EngineActivatorPort for StandInActivator {
        fn engine_owner(&self) -> ServerOwner {
            ServerOwner::Managed
        }

        fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
            let ordinal = self.starts.fetch_add(1, Ordering::SeqCst) + 1;
            if ordinal <= self.hangs_through.load(Ordering::SeqCst) {
                by_and_by("its end", || start.cancel.is_cancelled());
                if ordinal != self.comes_up.load(Ordering::SeqCst) {
                    return Err(StartFailure::clean("given-up"));
                }
            }
            let instance = EngineInstanceId(ordinal as u64);
            let reads_late = Mutex::new(self.reads_late.lock().unwrap().take());
            let ports = Arc::new(StandInPorts { generation: start.generation, reads_late });
            Ok(EngineRuntimePorts {
                instance,
                generation: start.generation,
                prompts: ports.clone(),
                control: ports.clone(),
                approvals: ports.clone(),
                registration: ports.clone(),
                automation: ports.clone(),
                live: ports,
            })
        }

        fn deactivate_engine(&self, _: EngineInstanceId, _: u32) -> StopReport {
            self.stops.fetch_add(1, Ordering::SeqCst);
            let ends = self.ends.lock().unwrap().take();
            ends.map_or(StopReport::Released, |ends| ends())
        }

        fn disconnect_engine(&self, _: EngineInstanceId) {}

        fn is_behind(&self, instance: EngineInstanceId, aspect: Aspect) -> bool {
            match aspect {
                Aspect::Files => instance.0 <= self.files_behind_through.load(Ordering::SeqCst),
                Aspect::Account => instance.0 <= self.account_behind_through.load(Ordering::SeqCst),
                Aspect::Folders | Aspect::Projects | Aspect::Packages => false,
            }
        }
    }

    /// The engines of an application, each of which is up for as long as the test likes before anybody can hold it.
    struct ComesUpLate {
        driver: EngineDriver,
        is_up: Sender<()>,
        goes_on: Mutex<Receiver<()>>,
    }

    impl ResourceDriver<EngineRuntimePorts> for ComesUpLate {
        fn start_instance(&self, context: &StartContext) -> Result<EngineRuntimePorts, StartFailure> {
            let started = self.driver.start_instance(context);
            self.is_up.send(()).ok();
            self.goes_on.lock().unwrap().recv().ok();
            started
        }

        fn stop_instance(&self, handle: &EngineRuntimePorts, within_ms: u32) -> StopReport {
            self.driver.stop_instance(handle, within_ms)
        }

        fn disconnect_instance(&self, handle: &EngineRuntimePorts) {
            self.driver.disconnect_instance(handle);
        }
    }

    /// The engines of `lazy` come up late from now on: each says that it is up, and nobody can hold it until the other end
    /// is told or gone.
    pub(crate) fn come_up_late(lazy: &LazyEngine) -> (Receiver<()>, Sender<()>) {
        let ((is_up, comes_up), (go_on, goes_on)) = (channel(), channel());
        let driver = EngineDriver {
            activator: Arc::clone(&lazy.activator),
            generations: Arc::clone(&lazy.generations),
            clock: Arc::clone(&lazy.generations.clock),
            diagnostics: Arc::clone(lazy.registry.diagnostics()),
        };
        let late = ComesUpLate { driver, is_up, goes_on: Mutex::new(goes_on) };
        lazy.registry.register_driver(ResourceKind::Engine, Arc::new(late));
        (comes_up, go_on)
    }

    /// The thread that ends the first engine is at it only once the other end is told or gone.
    struct EndsLate(Mutex<Option<Receiver<()>>>);

    impl TaskExecutor for EndsLate {
        fn execute(&self, label: &'static str, work: RuntimeWork) -> Result<(), TaskSubmitError> {
            let from = (label == "runtime-stop").then(|| self.0.lock().unwrap().take()).flatten();
            let work = move || {
                from.into_iter().for_each(|from| _ = from.recv());
                work();
            };
            ThreadExecutor.execute(label, Box::new(work))
        }
    }

    fn by_and_by(what: &str, is_so: impl Fn() -> bool) {
        let began = std::time::Instant::now();
        while !is_so() {
            assert!(began.elapsed() < Duration::from_secs(10), "{what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// The engines `activator` starts, for the account of the epoch 1.
    fn engines(activator: &Arc<StandInActivator>, data_root: &str) -> LazyEngine {
        engines_at(activator, data_root).0
    }

    /// The same with the clock they go by.
    fn engines_at(activator: &Arc<StandInActivator>, data_root: &str) -> (LazyEngine, Arc<ManualClock>) {
        engines_by(Arc::new(ThreadExecutor), activator, data_root)
    }

    /// The same with `executor` for what starts and ends them.
    fn engines_by(
        executor: Arc<dyn TaskExecutor>,
        activator: &Arc<StandInActivator>,
        data_root: &str,
    ) -> (LazyEngine, Arc<ManualClock>) {
        let clock = Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_765_000_000_000)));
        let ids = Arc::new(SequentialIdMint::default());
        let diagnostics = Arc::new(RuntimeDiagnostics::default());
        let site = EngineSite {
            channel: BuildChannel::Dev,
            data_root: DataRootKey::of_path(std::path::Path::new(data_root)),
            account_epoch: AccountEpoch::new(1),
            generation: EngineGeneration::new(1),
        };
        let activator = Arc::<StandInActivator>::clone(activator);
        (LazyEngine::run_by(executor, activator, site, clock.clone(), ids, diagnostics), clock)
    }

    /// The engines of `data_root`, one of which runs. Its connectors cannot be asked for anything.
    pub(in super::super) fn one_runs(data_root: &str) -> Arc<LazyEngine> {
        let engine = engines(&Arc::default(), data_root);
        let held = engine.request_blocking(LeaseOwner::Application, EngineDemand::user("test")).unwrap();
        engine.give_back(held);
        Arc::new(engine)
    }

    /// An engine runs once it can be held. Before that nobody takes it for one: what is asked of it goes nowhere, and
    /// nobody asks again.
    #[test]
    fn an_engine_runs_once_it_can_be_held() {
        let engine = engines(&Arc::default(), "/test/comes-up-late");
        let (is_up, goes_on) = come_up_late(&engine);
        let demand = EngineDemand::user("test");
        let asked = engine.request(LeaseOwner::Application, demand).unwrap();
        let EngineAnswer::Starting(starting) = asked else { panic!("nobody can hold it yet") };
        is_up.recv_timeout(Duration::from_secs(20)).unwrap();
        let can_be_held = |generation| engine.on_live_of(generation, "test", |_| ()).is_some();
        let first = EngineGeneration::new(1);
        assert_eq!((engine.running_generation(), can_be_held(first)), (None, false));
        goes_on.send(()).unwrap();
        engine.give_back(engine.wait(&starting).unwrap());
        assert_eq!((engine.running_generation(), can_be_held(first)), (Some(first), true));
    }

    /// An answer and its rule are for the engine that asked: once that is gone nobody hears of them. What is left of an
    /// answer is taken back on the engine that runs next, but on none of another account. None is started for either.
    #[test]
    fn an_answer_reaches_only_the_engine_that_asked_and_what_is_left_of_it_only_its_account() {
        let activator = Arc::new(StandInActivator::default());
        let engine = engines(&activator, "/test/answers");
        let demand = EngineDemand::user("test");
        let runs = || {
            let held = engine.request_blocking(LeaseOwner::Application, demand).unwrap();
            let generation = held.ports().generation;
            engine.give_back(held);
            generation
        };
        let fence = EpochFence { account_epoch: AccountEpoch::new(1), engine_generation: runs(), workspace_id: None };
        let request = ApprovalRequestId::new("per_1").unwrap();
        let answers = || [engine.reply_once(&request, &fence), engine.reply_reject(&request, &fence)];
        let account = account_partition(Some(&AccountId::new("usr_1").unwrap()));
        let rules = EngineToolRules { engine: &engine, fence: &fence, account: account.clone() };
        let reaches = |is_answer| rules.on_engine(&account, is_answer, |_| ()).is_some();
        let starts = || activator.starts.load(Ordering::SeqCst);
        assert_eq!((engine.is_there(&fence), answers(), reaches(true), starts()), (true, [Ok(()), Ok(())], true, 1));
        let of_nobody = |is_answer| rules.on_engine(&AccountPartition::Anonymous, is_answer, |_| ()).is_some();
        assert_eq!([true, false].map(of_nobody), [false, false], "they are of another account");

        engine.end_running(demand);
        let nobody_waits = || Err(MutationFailure::definite(codepuppy_permissions::DomainError::StaleFence));
        let unheard = (false, [nobody_waits(), nobody_waits()], false);
        assert_eq!(((engine.is_there(&fence), answers(), reaches(true)), starts()), (unheard, 1));
        assert_eq!((reaches(false), starts()), (false, 1), "nobody waits for an engine with the desk in his hands");
        runs();
        assert_eq!(([true, false].map(reaches), starts()), ([false, true], 2));
        engine.account_changed(AccountEpoch::new(2));
        runs();
        assert_eq!(([true, false].map(reaches), starts()), ([false, false], 3));
    }

    /// The start of an engine does not end, and the user has another one take its place, more than once: whoever waited
    /// for the first gets the last, also when one comes up just as it is given up. None takes the place of one nobody
    /// waits for any more.
    #[test]
    fn another_start_takes_the_place_of_one_that_hangs_for_as_long_as_somebody_waits() {
        let (activator, demand) = (Arc::new(StandInActivator::default()), EngineDemand::user("test"));
        activator.hangs_through.store(2, Ordering::SeqCst);
        activator.comes_up.store(2, Ordering::SeqCst);
        let starts = || activator.starts.load(Ordering::SeqCst);
        let engine = engines(&activator, "/test/anew");
        let got = std::thread::scope(|scope| {
            let waits = scope.spawn(|| {
                let held = engine.request_blocking(LeaseOwner::Application, demand)?;
                let generation = held.ports().generation;
                engine.give_back(held);
                Ok::<_, AcquireError>(generation)
            });
            for nth in [1, 2] {
                by_and_by("the start", || starts() == nth);
                engine.end_running(demand);
            }
            waits.join().unwrap()
        });
        assert_eq!((got.ok(), starts()), (engine.running_generation(), 3));
        assert!(engine.running_generation().is_some());
        assert_eq!(activator.stops.load(Ordering::SeqCst), 1, "the one that came up too late");

        let engine = engines(&activator, "/test/given-up");
        activator.hangs_through.store(4, Ordering::SeqCst);
        let Ok(EngineAnswer::Starting(starting)) = engine.request(LeaseOwner::Application, demand) else {
            panic!("it does not start");
        };
        by_and_by("the start", || starts() == 4);
        engine.cancel(&starting);
        by_and_by("the end of it", || engine.registry.is_dormant(ResourceKind::Engine));
        assert_eq!(starts(), 4);
    }

    /// The user has another engine take the place of one that is as good as there: what it registered is still read, or
    /// only nobody was given it yet. Whoever waited gets the next one and never that one.
    #[test]
    fn another_engine_takes_the_place_of_one_that_is_about_to_be_handed_out() {
        let seen = [true, false].map(|is_still_read| {
            let (activator, demand) = (Arc::new(StandInActivator::default()), EngineDemand::user("test"));
            let engine = engines(&activator, "/test/at-the-end");
            let (is_there, goes_on) = if is_still_read {
                let ((there, is_there), (go_on, goes_on)) = (channel(), channel());
                *activator.reads_late.lock().unwrap() = Some((there, goes_on));
                (is_there, go_on)
            } else {
                come_up_late(&engine)
            };
            let asked = engine.request(LeaseOwner::Application, demand).unwrap();
            let EngineAnswer::Starting(starting) = asked else { panic!("nobody can hold it yet") };
            is_there.recv_timeout(Duration::from_secs(20)).unwrap();
            engine.end_running(demand);
            drop(goes_on);
            let held = engine.wait(&starting).unwrap();
            let got = held.ports().generation;
            engine.give_back(held);
            let count = |of: &AtomicUsize| of.load(Ordering::SeqCst);
            (got.get(), engine.running_generation() == Some(got), count(&activator.starts), count(&activator.stops))
        });
        assert_eq!(seen, [(2, true, 2, 1); 2]);
    }

    /// The user has another engine take the place of one somebody waited for almost as long as they may. They wait for the
    /// next one as long as for any.
    #[test]
    fn whoever_waits_for_an_engine_waits_anew_for_the_one_that_takes_its_place() {
        let (activator, demand) = (Arc::new(StandInActivator::default()), EngineDemand::user("test"));
        activator.hangs_through.store(2, Ordering::SeqCst);
        let (engine, clock) = engines_at(&activator, "/test/waits-anew");
        let asked = engine.request(LeaseOwner::Application, demand).unwrap();
        let EngineAnswer::Starting(starting) = asked else { panic!("it hangs") };
        let hangs = |nth| by_and_by("the start", || activator.starts.load(Ordering::SeqCst) == nth);
        hangs(1);
        clock.advance_millis(ENGINE_START_WAIT_MS - 2_000);
        engine.end_running(demand);
        hangs(2);
        clock.advance_millis(2_001);
        assert!(matches!(engine.poll(&starting), EnginePoll::Starting));
        engine.end_running(demand);
        engine.give_back(engine.wait(&starting).unwrap());
        assert_eq!(activator.starts.load(Ordering::SeqCst), 3);
    }

    /// Nobody can say what the user chose about a tool while the engine that keeps it cannot be asked. "None" is a choice
    /// as well, and nobody said that either.
    #[test]
    fn a_rule_the_engine_cannot_be_asked_for_is_not_known_to_be_none() {
        let engine = engines(&Arc::default(), "/test/rules");
        let fence = EpochFence {
            account_epoch: AccountEpoch::new(1),
            engine_generation: EngineGeneration::new(1),
            workspace_id: None,
        };
        let directory = Some(CanonicalDirectory::new("/work/repo").unwrap());
        let about = ToolPolicySelector::Tool { canonical: String::from("mcp:github:create_issue") };
        for is_everywhere in [false, true] {
            let account = AccountPartition::Anonymous;
            let place = ToolRulePlace { account: account.clone(), directory: directory.clone(), is_everywhere };
            let rules = EngineToolRules { engine: &engine, fence: &fence, account };
            assert_eq!(rules.rule(&place, &about), Err(StorageFailure::Other), "{is_everywhere}");
        }
    }

    /// The account changes while work is done for it: from then on that work gets no engine and starts none, and hears of
    /// none what it registered. What the same thread does after it, or in between for the next account, does.
    #[test]
    fn work_that_was_asked_for_under_an_account_gets_no_engine_of_the_next() {
        let activator = Arc::new(StandInActivator::default());
        let engine = engines(&activator, "/test/asked-for");
        let demand = EngineDemand::user("test");
        let asks = || {
            let held = engine.request_blocking(LeaseOwner::Application, demand).map(|held| engine.give_back(held));
            (held.is_ok(), engine.registration().is_some(), activator.starts.load(Ordering::SeqCst))
        };
        let of = |epoch| AskedFor::new(AccountEpoch::new(epoch), None);
        assert_eq!((of(2).does(asks), of(1).does(asks)), (Some((false, false, 0)), Some((true, true, 1))));

        let seen = of(1).does(|| {
            engine.account_changed(AccountEpoch::new(2));
            [Some(asks()), of(2).does(asks), Some(asks())]
        });
        let nothing = |starts| Some((false, false, starts));
        assert_eq!(seen, Some([nothing(1), Some((true, true, 2)), nothing(2)]));
        assert_eq!(asks(), (true, true, 2));
    }

    /// The thread that ends an engine may come late. Whoever asks meanwhile which engine runs is not sent to that one, which
    /// answers nobody any more.
    #[test]
    fn an_engine_that_was_told_to_stop_runs_no_more_before_its_end_has_begun() {
        let activator = Arc::new(StandInActivator::default());
        let (goes_on, ends_from) = channel::<()>();
        let ends_late = Arc::new(EndsLate(Mutex::new(Some(ends_from))));
        let (engine, _) = engines_by(ends_late, &activator, "/test/told-to-stop");
        let demand = EngineDemand::user("test");
        let start = || engine.request_blocking(LeaseOwner::Application, demand).map(|held| engine.give_back(held));
        start().unwrap();
        let first = engine.running_generation().unwrap();
        let (key, instance) = {
            let instances = engine.generations.instances();
            (instances[&first].key.clone(), instances[&first].generation)
        };
        assert!(engine.registry.retire(&key, instance));
        assert_eq!((engine.is_running(demand.purpose), engine.running_generation()), (false, None));
        assert!(engine.generations.instances().contains_key(&first), "its end has not begun");
        drop(goes_on);
        start().unwrap();
        assert!(engine.running_generation().is_some_and(|next| next > first));
    }

    /// What an engine may still use stays as long as that is there: from before its process begins until it has ended, when
    /// nobody can hold it any more either, and for good where nobody can say that it has.
    #[test]
    fn an_engine_is_there_from_before_it_starts_until_it_has_ended_for_certain() {
        struct NoBrowser;
        impl BrowserOpener for NoBrowser {
            fn open(&self, _: &HttpUrl) -> Result<(), BrowserError> {
                Err(BrowserError::Unavailable)
            }
        }
        let activator = Arc::new(StandInActivator::default());
        let engine = Arc::new(engines(&activator, "/test/there"));
        let connectors = EngineConnectors::new(Arc::clone(&engine), Arc::new(NoBrowser), None);
        let launcher = Arc::new(EngineConnectorLauncher(Arc::new(connectors)));
        let numbers = |numbers: &[u64]| numbers.iter().copied().map(EngineGeneration::new).collect::<Vec<_>>();
        let (looks, looked) = channel();
        let of_it = Arc::downgrade(&launcher);
        let look = move || looks.send(of_it.upgrade().unwrap().engines()).unwrap();
        let seen = || looked.recv_timeout(Duration::from_secs(20)).unwrap();
        let as_it_starts = look.clone();
        assert!(engine.generations.settles_first.set(Box::new(move |_| as_it_starts())).is_ok());
        assert_eq!(launcher.engines(), []);
        for (number, report) in [(1, StopReport::Released), (2, StopReport::Unconfirmed)] {
            let as_it_ends = look.clone();
            *activator.ends.lock().unwrap() = Some(Box::new(move || {
                as_it_ends();
                report
            }));
            engine.give_back(engine.request_blocking(LeaseOwner::Application, EngineDemand::user("test")).unwrap());
            assert_eq!((seen(), launcher.engines()), (numbers(&[number, 0]), numbers(&[number])));
            let (key, instance) = {
                let instances = engine.generations.instances();
                let runs = &instances[&EngineGeneration::new(number)];
                (runs.key.clone(), runs.generation)
            };
            assert!(engine.registry.retire(&key, instance));
            assert_eq!(seen(), numbers(&[0]), "the host let go of it, and it has not ended yet");
            let is_over = |state: &RuntimeState| !matches!(state, RuntimeState::Ready | RuntimeState::Stopping);
            by_and_by("its end", || engine.registry.states(ResourceKind::Engine).iter().all(is_over));
            assert_eq!(launcher.engines(), if report == StopReport::Released { numbers(&[]) } else { numbers(&[0]) });
        }
    }

    /// What is done between the engines is done before the next one can read any of it, and not at all once one is on its
    /// way.
    #[test]
    fn an_engine_begins_only_once_what_is_done_between_them_is_done() {
        let activator = Arc::new(StandInActivator::default());
        let engine = Arc::new(engines(&activator, "/test/between"));
        let starts = || activator.starts.load(Ordering::SeqCst);
        let demand = EngineDemand::user("test");
        let mut asked = None;
        let is_done = engine.between_engines(&mut || {
            let asks = Arc::clone(&engine);
            asked = Some(std::thread::spawn(move || {
                asks.give_back(asks.request_blocking(LeaseOwner::Application, demand).unwrap());
            }));
            by_and_by("its start", || !engine.there().is_empty());
            std::thread::sleep(Duration::from_millis(100));
            assert_eq!(starts(), 0, "it waits until this is done");
        });
        assert!(is_done);
        asked.unwrap().join().unwrap();
        assert_eq!(starts(), 1);
        assert!(!engine.between_engines(&mut || panic!("an engine is there")));
    }

    /// A turn waits for what holds an engine that is behind in the files, but not for long, and neither for another turn
    /// nor where it only reads. With what the user took back it never begins, however long that takes.
    #[test]
    fn a_turn_waits_for_a_moment_for_what_holds_an_engine_and_for_no_other_turn() {
        // What it is behind in, what asks for it, and whether a turn runs in it.
        let ways = [
            ("files", CONVERSATION_SEND, false),
            ("files", CONVERSATION_SEND, true),
            ("files", "test", false),
            ("account", CONVERSATION_SEND, false),
        ];
        let seen = ways.map(|(behind, subject, has_turn)| {
            let activator = Arc::new(StandInActivator::default());
            let (engine, clock) = engines_at(&activator, &format!("/test/held-{behind}-{subject}-{has_turn}"));
            let holds = engine.request_blocking(LeaseOwner::Application, EngineDemand::user("test")).unwrap();
            let first = holds.ports().generation;
            if has_turn {
                assert!(engine.turn_started_in(&SessionId::new("ses_1").unwrap(), first));
            }
            let through =
                if behind == "files" { &activator.files_behind_through } else { &activator.account_behind_through };
            through.store(1, Ordering::SeqCst);
            let owner = LeaseOwner::Application;
            let mut starting = match engine.request(owner, EngineDemand::user(subject)).unwrap() {
                EngineAnswer::Starting(starting) => Some(starting),
                EngineAnswer::Ready(held) => {
                    assert_eq!(held.ports().generation, first);
                    engine.give_back(held);
                    None
                }
            };
            // At once, a moment before the end of the wait, at its end, and long after it.
            let waits = [0, 2_999, 1, 600_000].map(|millis| {
                clock.advance_millis(millis);
                let answer = starting.as_ref().map(|starting| engine.poll(starting));
                if let Some(EnginePoll::Ready(held)) = answer {
                    assert_eq!(held.ports().generation, first);
                    engine.give_back(held);
                    starting = None;
                }
                starting.is_some()
            });
            engine.give_back(holds);
            waits
        });
        assert_eq!(seen, [[true, true, false, false], [false; 4], [false; 4], [true; 4]]);
    }

    #[test]
    fn a_hundred_questions_leave_an_idle_outdated_engine_as_it_is_until_work_begins() {
        let activator = Arc::new(StandInActivator::default());
        let engine = engines(&activator, "/test/outdated-idle");
        let scheduled = EngineDemand::automation(ActivationPolicy::OnSchedule, ActivationReason::ScheduledTask);
        let user_turn = EngineDemand::user(CONVERSATION_SEND);

        // Start generation 1 and release it so it stands idle.
        let held = engine.request_blocking(LeaseOwner::Application, user_turn).unwrap();
        let first = held.ports().generation;
        engine.give_back(held);
        assert_eq!(engine.running_generation(), Some(first));
        assert_eq!((activator.starts.load(Ordering::SeqCst), activator.stops.load(Ordering::SeqCst)), (1, 0));

        // 1. Out of date in Files while idle: 100 questions leave the engine and its generation untouched;
        //    the first real demand replaces it.
        activator.files_behind_through.store(1, Ordering::SeqCst);
        engine.list_kept();
        for _ in 0..100 {
            assert!(!engine.is_outdated_at_work(scheduled));
            assert!(!engine.is_outdated_at_work(user_turn));
        }
        assert_eq!(engine.running_generation(), Some(first));
        assert_eq!((activator.starts.load(Ordering::SeqCst), activator.stops.load(Ordering::SeqCst)), (1, 0));

        let held = engine.request_blocking(LeaseOwner::Application, scheduled).unwrap();
        let second = held.ports().generation;
        assert!(second > first, "{second:?} must replace {first:?}");
        assert_eq!((activator.starts.load(Ordering::SeqCst), activator.stops.load(Ordering::SeqCst)), (2, 1));
        engine.give_back(held);

        // 2. Out of date in Account (`takes_work: false`) while idle: 100 questions still leave it untouched
        //    and answer `false` (it has no work); holding work makes the question answer `true` without
        //    stopping it; releasing it and making a real demand replaces it.
        let occupied = engine.request_blocking(LeaseOwner::Application, user_turn).unwrap();
        assert_eq!(occupied.ports().generation, second);
        activator.account_behind_through.store(2, Ordering::SeqCst);
        assert!(engine.is_outdated_at_work(scheduled));
        engine.give_back(occupied);

        for _ in 0..100 {
            assert!(!engine.is_outdated_at_work(scheduled));
        }
        assert_eq!(engine.running_generation(), Some(second));
        assert_eq!((activator.starts.load(Ordering::SeqCst), activator.stops.load(Ordering::SeqCst)), (2, 1));

        let held = engine.request_blocking(LeaseOwner::Application, user_turn).unwrap();
        let third = held.ports().generation;
        assert!(third > second, "{third:?} must replace {second:?}");
        assert_eq!((activator.starts.load(Ordering::SeqCst), activator.stops.load(Ordering::SeqCst)), (3, 2));
        engine.give_back(held);
    }
}
