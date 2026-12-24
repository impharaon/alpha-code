//! Application: the use cases of the desktop host (design §6.6). One [`DesktopHost`] per channel
//! data root holds the domain services and the six lifecycle scopes; each use-case module forwards
//! a window's typed action to the domain that owns it and applies the receipt it gets back. It
//! decides no business rule: domains decide, bindings project, windows keep their own state.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use codepuppy_account::{
    AccountService, DomainError as AccountError, PkceCallback, RouteSelection, Snapshot as AccountSnapshot,
};
use codepuppy_contracts::entities::{
    AccountEpoch, ApprovalReceipt, ApprovalRequestId, AutomationRunId, CanonicalDirectory, ContentDigest,
    EngineGeneration, MessageId, PackageId, PreviewResourceRef, ProjectId, RequestId, ServerOwner, SessionId, WindowId,
    WorkspaceId,
};
use codepuppy_contracts::layout::LayoutKey;
use codepuppy_contracts::models::{EngineModelRef, ModelKey};
use codepuppy_contracts::ports::{ClockPort, IdMintPort, MonotonicInstant};
use codepuppy_contracts::primitives::{
    EpochFence, LeaseGeneration, LeaseId, LeaseOwner, MutationFailure, Redacted, ResourceLease, RevisionToken,
    Sha256Digest,
};
use codepuppy_contracts::session::{DefiniteSendError, PromptDelivery};
use codepuppy_contracts::settings::CodePuppySettings;
use codepuppy_contracts::telemetry::StartupMilestone;
use codepuppy_models::custom_providers::{CustomProviderEdit, CustomProvidersV1};
use codepuppy_models::{
    AccountFacts, CatalogError, CatalogFacts, Command as ModelsCommand, DomainError as ModelsError,
    EngineModelsSnapshot, ModelsService, RegistrationSource, Snapshot as ModelsSnapshot, preferred_model_ref,
};
use codepuppy_platform::web_surface::{EpochWipeReport, ViewContainer};
use codepuppy_platform::{
    PreviewDocumentSource, ProxyFence, PtySupervisor, RunningInstance, SecretSource, WebSurfaceError,
};
use codepuppy_session::{
    AttachmentRef, DomainError as SessionError, DraftKey, HistorySnapshot, LiveEvent, LiveOutcome, MergeReport,
    PrefetchKey, PromptOrigin, PromptReceipt, ReconcileOutcome, SessionService, SessionTimeline,
    Snapshot as SessionSnapshot, SubmitOutcome, TranscriptPrefetchState, TrustedBindingSet, ViewportKey,
};
use codepuppy_settings::{DomainError as SettingsError, Snapshot as SettingsSnapshot};
use codepuppy_storage::{
    AppStateFileStore, AppStateWriteError, ApprovalDecisionJournalStore, CustomProvidersDocumentError,
    CustomProvidersDocumentV1, DataRootWiper, ExtensionRuntimeSnapshotStore, app_state_revision,
};
use codepuppy_ui::host::{Env, Ime, Key, KeyEvent, KeyPlatform};
use codepuppy_ui::{Command, CommandRegistry, DesktopTheme, Locale, Node, StartupTimeline, ThemeChoice, UiIntent};
use codepuppy_workspace::{
    AppStateCommand, AppStateDocument, ClearError, ClearGeneration, ClearLevel, ClearPhase, ClearSubsystem,
    Command as WorkspaceCommand, DataClearCoordinator, DeepLinkError, DeepLinkQueue, DeepLinkRoute, IdentityOptions,
    Ingested, MemoryEntryId, MemoryScope, Snapshot as WorkspaceSnapshot, WorkspaceService,
};
use feature_account::{AccountEditionChoice, FeatureAction as AccountAction};
use feature_automation::FeatureAction as AutomationAction;
use feature_conversation::{ApprovalAnswer, FeatureAction as ConversationAction, TimelineScroll};
use feature_customization::FeatureAction as CustomizationAction;
use feature_models::{FeatureAction as ModelsAction, PickerAction, SearchEdit, SendNotice};
use feature_settings::{FeatureAction as SettingsAction, SettingsSectionTab, SettingsTextField};
use feature_workspace::FeatureAction as WorkspaceAction;

use crate::bindings::account::{self as account_binding, AccountGateway, GatewayError, NONCE_BYTES, VERIFIER_BYTES};
use crate::bindings::automation as automation_binding;
use crate::bindings::conversation as conversation_binding;
use crate::bindings::customization as customization_binding;
use crate::bindings::models::{self as models_binding, SendCheck};
use crate::bindings::settings::{self as settings_binding, DesktopSettings, SettingsEffect, WindowSettings};
use crate::bindings::status::{self as status_binding, StatusSummary};
use crate::bindings::workspace::{self as workspace_binding, WorkspaceSources};
use crate::commands::{CommandRoute, route as command_route};
use crate::composition::account_link::{AccountFactsSource, CatalogFeedPort};
use crate::composition::egress::EngineEgress;
use crate::composition::engine::{LazyEngine, SessionRead};
use crate::composition::local::{
    DesktopMemory, DesktopWorkspaces, HostWorkspaces, LocalDirectoryApprovals, MemoryPortsBox, SharedClock,
    SharedRegistration, WorkspaceRoots,
};
use crate::composition::uploads::UploadShelf;
use crate::composition::{
    AccountEpochSink, HostConfig, HostEnvironment, HostParts, PackagesLedgerSource, SettingsPortsBox, StartOrder,
    WalletPagePort,
};
use crate::navigation::{self, Surface};
use crate::runtime::{
    CapabilityCache, DEFAULT_CAPACITY, LaneOutcome, Receipt, ReceiptTag, RuntimeDiagnostics, SerialLane,
    TaskSubmitError,
};
use crate::shell::WindowShell;
use crate::windows::{ChatSlot, CustomizationWindow, Opening, Presented, WindowManager, WindowState, WindowSummary};

use self::account::AccountDone;
use self::approval_desk::{
    ApprovalChoice, ApprovalDesk, ApprovalError, ApprovalOrigin, ApprovalReplyPort, ControlFailure, DecisionContext,
    DecisionStores, EngineControl, EngineControlPort, PendingApproval, PresentedApproval,
};
use self::automation_host::{AutomationError, AutomationHost, AutomationView};
use self::background::{HostAbort, HostApply, ScheduleTicker};
use self::cloud::CloudHost;
use self::data_clear::{ClearReceipt, ClearTicket, DataClear};
use self::engine_events::EngineNews;
use self::engine_use::StartingSend;
use self::extensions_host::{ConnectorFacts, CustomizationError, ExtensionsHost, ExtensionsView, LedgerRecovery};
use self::memory_worker::{MemoryDone, MemoryJob, MemoryPurpose, MemoryRequest, MemoryWorker};
use self::settings_writer::{SettingsWriter, WriteDone, WriteJob};
use self::sidecar_answers::{AnswerGate, AnswerNotes, FencedCloudState};
use self::startup::{ExtensionsRestore, HeldSend, StagedStart};
use codepuppy_permissions::directory_fence::ProtectedRoots;

mod account;
pub mod approval_desk;
mod approvals;
mod automation;
pub mod automation_host;
pub(crate) mod background;
mod capabilities;
mod cloud;
mod conversation;
mod customization;
mod data_clear;
mod engine_events;
mod engine_use;
pub mod extensions_host;
mod frame;
mod input;
mod links;
mod local_import;
pub(crate) mod memory_worker;
mod models;
mod settings;
pub(crate) mod settings_writer;
mod sidecar_answers;
pub mod startup;
mod web_views;
mod window;
mod workspace;

pub(crate) use frame::{Frame, OpenFrame};
pub use sidecar_answers::{AdmittedAnswer, AskingEngine, SidecarAnswers};
pub use startup::{BackgroundPlan, BackgroundResume};

/// How long a pending browser sign-in stays valid: until it is used or replaced, like the
/// desktop baseline.
const PKCE_LIFETIME_MS: Option<u32> = None;

/// What one account epoch change reached.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EpochPropagation {
    pub epoch: AccountEpoch,
    /// The epoch the models domain holds afterwards.
    pub models_epoch: AccountEpoch,
    /// Wallet sessions of earlier epochs closed, and their storage once the account lane has wiped it.
    pub wiped: EpochWipeReport,
    /// Egress tunnels of the previous fence that were revoked.
    pub revoked_tunnels: usize,
    /// Approval requests shown under the previous account that can no longer be decided.
    pub withdrawn_approvals: usize,
    /// Cloud runs of earlier accounts that are now frozen.
    pub frozen_cloud_runs: usize,
    /// Preview reads and native views the previous account's grants no longer cover.
    pub preview_effects: Vec<codepuppy_preview::Effect>,
}

/// What became of a deep link handed to the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkOutcome {
    /// Delivered to a ready window.
    Delivered(WindowId),
    /// Taken by a ready window that is still finding the folder it opens, this link's or an earlier
    /// one's, in the background. A folder that cannot be opened changes nothing and the window says
    /// so.
    Opening(WindowId),
    /// No window is ready yet; it waits in arrival order.
    Queued,
    /// Delivered, but its domain is not connected in this build; nothing changed.
    NotConnected(WindowId),
    /// Delivered, but its target cannot be opened (a chat directory that is not a canonical
    /// absolute path); nothing changed and nothing was written.
    Refused(WindowId),
    /// The sign-in callback completed a sign-in; `stored` says whether it outlives the run.
    SignedIn { stored: bool },
    /// The sign-in callback is being exchanged in the background; the account page shows the result.
    SigningIn,
}

/// Failure of a forwarded action. Every case leaves the domains as they were.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HostError {
    #[error("no window has this id")]
    UnknownWindow,
    #[error(transparent)]
    Session(#[from] SessionError),
    #[error("no account domain is available")]
    AccountUnavailable,
    #[error(transparent)]
    Account(#[from] AccountError),
    #[error(transparent)]
    Gateway(#[from] GatewayError),
    #[error(transparent)]
    DeepLink(#[from] DeepLinkError),
    #[error("no memory is available")]
    MemoryUnavailable,
    #[error(transparent)]
    Clear(#[from] ClearError),
    #[error("the window has no chat workspace")]
    NoWorkspace,
    #[error(transparent)]
    AppState(#[from] AppStateWriteError),
    #[error("the operating system's random source failed")]
    RandomSource,
    #[error("the window shows no chat session")]
    NoChatSession,
    #[error(transparent)]
    Control(#[from] ControlFailure),
    #[error(transparent)]
    Approval(#[from] ApprovalError),
    #[error(transparent)]
    Customization(#[from] CustomizationError),
    #[error(transparent)]
    Automation(#[from] AutomationError),
    #[error(transparent)]
    Cloud(#[from] codepuppy_cloud::DomainError),
    #[error("no cloud connection is available")]
    CloudOffline,
    #[error(transparent)]
    Preview(#[from] codepuppy_preview::DomainError),
    #[error(transparent)]
    Workspace(#[from] codepuppy_workspace::DomainError),
    #[error(transparent)]
    Models(#[from] ModelsError),
    #[error(transparent)]
    Settings(#[from] SettingsError),
    #[error("the stored custom endpoint document cannot be read, so it is left unchanged")]
    CustomProvidersUnreadable,
    #[error(transparent)]
    Busy(#[from] TaskSubmitError),
    #[error("the engine refused a prompt whose draft was replaced since: {0:?}")]
    PromptRefused(DefiniteSendError),
    #[error("the background worker ended before the action finished; whether it took effect is not known")]
    Interrupted,
    #[error("the custom endpoint document could not be saved")]
    CustomProvidersNotSaved(Option<CustomProvidersDocumentError>),
    /// Refused for a reason only its own use case knows; the window shows this text.
    #[error("the action was refused: {0:?}")]
    OperationRefused(codepuppy_ui::Message),
}

/// The account domain of a host and its sign-in seams.
struct AccountHost {
    service: Arc<AccountService>,
    gateway: Arc<dyn AccountGateway>,
    secrets: Arc<dyn SecretSource>,
    process: codepuppy_account::ProcessEndpointOverrides,
    /// The region the next sign-in uses.
    edition: AccountEditionChoice,
    /// The public nonce of the pending sign-in, for the short code the page shows.
    pending_nonce: Option<String>,
    unreadable: Vec<LayoutKey>,
}

/// The account epoch the cloud domain fences its runs with.
struct CurrentEpoch(AccountEpoch);

impl codepuppy_cloud::AccountEpochPort for CurrentEpoch {
    fn current_epoch(&self) -> AccountEpoch {
        self.0
    }
}

/// A cloud transport that never connects; used only to fence runs, which sends nothing.
struct NoCloud;

impl codepuppy_cloud::CloudTransportPort for NoCloud {
    fn send(
        &self,
        _request: &codepuppy_cloud::DirectCloudHttpRequest,
    ) -> Result<
        codepuppy_cloud::CloudAnswer,
        codepuppy_contracts::primitives::MutationFailure<codepuppy_cloud::CloudFailure>,
    > {
        Err(codepuppy_contracts::primitives::MutationFailure::Ambiguous {
            correlation_id: String::new(),
            cause: codepuppy_contracts::primitives::AmbiguousCause::Transport,
        })
    }

    fn reconcile_by_request_id(&self, _epoch: AccountEpoch, _request: &RequestId) -> codepuppy_cloud::ReconcileFinding {
        codepuppy_cloud::ReconcileFinding::Unreachable {
            cause: codepuppy_contracts::primitives::AmbiguousCause::Transport,
        }
    }
}

/// What the approval desk held after its last change.
#[derive(Clone, Debug, Default)]
struct ApprovalsView {
    pending: Vec<PendingApproval>,
    snapshot: codepuppy_permissions::Snapshot,
}

impl ApprovalsView {
    fn of(desk: &ApprovalDesk) -> Self {
        Self { pending: desk.pending().to_vec(), snapshot: desk.service().snapshot().clone() }
    }

    /// The card a window shows: the oldest request of its chat that it has not collapsed.
    fn shown_in(&self, state: &WindowState) -> Option<&PendingApproval> {
        let session = state.chat.as_ref()?.session.as_ref()?;
        let mut waiting = self.pending.iter().filter(|pending| &pending.session == session);
        waiting.find(|pending| !state.collapsed_approvals.contains(&pending.request))
    }
}

/// What a background job is for. The host keeps it until the job ends, so a job whose worker ended
/// first still settles.
enum HostJob {
    /// The custom endpoint document save `seq`.
    CustomProviders { seq: u64 },
    /// A window's approval decision.
    Approval,
    /// The approval desk moves on to the fence the job is tagged with.
    FenceAdvance,
    /// A window's automation change.
    Automation,
    /// A window's change to the extensions ledger.
    Extensions,
    /// The read of an authorised workspace file.
    PreviewRead { window: WindowId, request: codepuppy_preview::PreviewRequestId },
    /// The prompt `message_id`, sent from the draft of `key`.
    Prompt { key: DraftKey, message_id: MessageId },
    /// Work a session handed the engine: stop, steer, a queued follow-up or a transcript.
    Control(EngineControl),
    /// A sign-in, a sign-out or the restore of the stored sign-in.
    Account,
    /// The restore of the pending cloud runs.
    Cloud,
    /// The restore of the engine's last registrations and the custom endpoint document.
    Models,
    /// The lookup of the folder the job's window opens next.
    Folder,
    /// The read that catches up with a session after events of it were missed.
    SessionRead { session: SessionId },
    /// A step of the clear a window pressed for ([`data_clear`]).
    DataClear(ClearTicket),
    /// Work a use case settles itself ([`HostCore::submit_lane_work`]). `on_abort` puts back what the
    /// use case marked as on its way.
    Work { lane: LaneName, on_abort: Option<HostAbort> },
}

/// The background lanes. Work of one lane runs in order; no lane waits for another. What writes one
/// document, or moves one generation on, stays in one lane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LaneName {
    /// Short commits to the stores of this computer.
    Host,
    /// Approvals, the generation the desk decides under and the rules that are kept for good.
    Decision,
    /// The automations ledger. A run that starts may wait here for its engine.
    Automation,
    Prompt,
    /// What is asked of a turn that runs: it never waits for a prompt on its way.
    Control,
    Account,
    Cloud,
    /// Files are read and converted for the preview here, however large they are.
    Files,
    /// Folders are looked up here: a volume that does not answer holds up nothing else.
    Folder,
    Engine,
    /// Waits for a user who signs in with a connector's service, or closed that page: nothing else
    /// may wait with it.
    ConnectorSignIn,
    /// Packages are fetched, checked and unpacked here, however long that takes. While none is, what else
    /// a plugin needs of the outside is done here. Its ledger is written on the host lane, afterwards.
    ExtensionIo,
}

impl LaneName {
    /// In the order the end of the host waits for them: a finished sign-in hands the cloud lane
    /// work.
    const ALL: [LaneName; 12] = [
        Self::Host,
        Self::Decision,
        Self::Automation,
        Self::Prompt,
        Self::Control,
        Self::Account,
        Self::Cloud,
        Self::Files,
        Self::Folder,
        Self::Engine,
        Self::ConnectorSignIn,
        Self::ExtensionIo,
    ];

    /// What the lane is called where its load is reported.
    const fn name(self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Decision => "decision",
            Self::Automation => "automation",
            Self::Prompt => "prompt",
            Self::Control => "control",
            Self::Account => "account",
            Self::Cloud => "cloud",
            Self::Files => "files",
            Self::Folder => "folder",
            Self::Engine => "engine",
            Self::ConnectorSignIn => "connector-sign-in",
            Self::ExtensionIo => "extension-io",
        }
    }

    /// Starts the lane, counted in `diagnostics` from now on.
    fn start(self, diagnostics: &RuntimeDiagnostics) -> SerialLane<HostOutcome, JobTicket> {
        let lane = SerialLane::start(&format!("codepuppy-{}-worker", self.name()), DEFAULT_CAPACITY);
        // A turn can always be stopped, however much else is asked of the engine.
        let lane = if self == Self::Control { lane.keeping(CONTROL_RESERVE) } else { lane };
        diagnostics.watch_lane(self.name(), lane.gauge());
        lane
    }
}

/// Places of the control lane that only the stop of a turn may use.
const CONTROL_RESERVE: usize = 16;

impl HostJob {
    /// What talks to the engine, the browser and token endpoint, or the cloud never holds up the
    /// local changes of the host lane, and no two of them each other.
    const fn lane(&self) -> LaneName {
        match self {
            // A transcript may start the engine first, as a prompt may, and is withdrawn after it.
            Self::Prompt { .. }
            | Self::Control(EngineControl::StartTranscript { .. } | EngineControl::CancelTranscript { .. }) => {
                LaneName::Prompt
            }
            Self::Control(
                EngineControl::Interrupt { .. }
                | EngineControl::SetDelivery { .. }
                | EngineControl::CancelQueued { .. },
            ) => LaneName::Control,
            Self::Account => LaneName::Account,
            Self::Cloud => LaneName::Cloud,
            Self::Folder => LaneName::Folder,
            Self::SessionRead { .. } | Self::DataClear(_) => LaneName::Engine,
            Self::Work { lane, .. } => *lane,
            Self::Approval | Self::FenceAdvance => LaneName::Decision,
            Self::Automation => LaneName::Automation,
            Self::PreviewRead { .. } => LaneName::Files,
            Self::CustomProviders { .. } | Self::Models | Self::Extensions => LaneName::Host,
        }
    }

    /// Whether the job stops a turn. It gets through while the lane is full of other requests, and there is
    /// one of it for each turn that runs.
    const fn stops_a_turn(&self) -> bool {
        matches!(self, Self::Control(EngineControl::Interrupt { .. }))
    }
}

/// How a background job of the host ended.
enum HostOutcome {
    /// A custom endpoint document save, with the list it wrote.
    CustomProviders { seq: u64, written: Result<CustomProvidersV1, MutationFailure<CustomProvidersDocumentError>> },
    /// An approval decision (policy rule, fence grant, journal and engine reply).
    Approval { result: Result<Option<ApprovalReceipt>, ApprovalError>, view: Box<ApprovalsView> },
    /// The approval desk is under the current fence. Every decision queued before it has landed, so the
    /// view it read holds what receipts of the earlier fence were not allowed to publish.
    FenceAdvanced(Box<ApprovalsView>),
    /// An automation change written to its ledger.
    Automation { result: Result<(), AutomationError>, view: AutomationView },
    /// A change written to the extensions ledger, its runtime snapshot published; `removed` is the
    /// entry it took off the page.
    Extensions {
        result: Result<(), CustomizationError>,
        removed: Option<feature_customization::ItemRef>,
        view: ExtensionsView,
    },
    /// The bytes of an authorised workspace file.
    PreviewRead {
        window: WindowId,
        request: codepuppy_preview::PreviewRequestId,
        read: Result<Vec<Vec<u8>>, codepuppy_preview::PreviewReadError>,
    },
    /// What sending a prompt came back with.
    Prompt { key: DraftKey, message_id: MessageId, receipt: PromptReceipt },
    /// What the engine answered to a control.
    Control { control: EngineControl, result: Result<(), ControlFailure> },
    /// How a change of the sign-in ended.
    Account(Result<AccountDone, HostError>),
    /// The pending cloud runs as they were read and reconciled under `epoch`.
    Cloud {
        service: Box<Result<codepuppy_cloud::CloudJobService, codepuppy_cloud::DomainError>>,
        recovery: Option<codepuppy_cloud::RecoveryReport>,
        epoch: AccountEpoch,
    },
    /// What the last engine run registered and what the custom endpoint document holds.
    Models { engine: Result<EngineModelsSnapshot, CatalogError>, custom: StoredCustomProviders },
    /// The workspace the job's window is attached to now.
    Folder(Result<(WorkspaceId, CanonicalDirectory), HostError>),
    /// What the engine holds of a session; `None` when that engine was gone.
    SessionRead { session: SessionId, read: Option<Box<SessionRead>> },
    /// How the step of [`HostJob::DataClear`] ended.
    DataClear(ClearReceipt),
    /// What the work of [`HostJob::Work`] found, as the change it makes to the host.
    Apply(HostApply),
    /// The worker ended before this job did: what it changed is read back, never assumed.
    Aborted(HostJob),
}

/// Who asked for a background job, under which identity, and what for.
type JobTicket = (ReceiptTag, HostJob);

/// The custom endpoint document as it was read.
type StoredCustomProviders = Result<Option<CustomProvidersDocumentV1>, CustomProvidersDocumentError>;

/// The custom endpoint document (`CustomProvidersDocumentV1`, the published truth file) as the host
/// holds it. A document that is read becomes the models domain's list; one that cannot be read or
/// admitted is reported and never overwritten.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CustomListState {
    /// The start has not read the document yet.
    NotRead,
    /// No document: the engine's registrations decide which custom endpoints are offered until the
    /// first one is added, which creates it.
    #[default]
    NotStored,
    /// The document was read and is the models domain's list.
    Loaded,
    /// A document exists that this build cannot accept (it fails the published reader's checks, or
    /// an endpoint is not admitted); it is left untouched and edits are refused.
    StoredUnread,
    /// The document could not be read at all; edits are refused.
    Unreadable,
}

fn ui_value(settings: &SettingsSnapshot) -> CodePuppySettings {
    settings.ui.as_ref().map_or_else(CodePuppySettings::default, |ui| ui.value.clone())
}

fn followup(settings: &SettingsSnapshot) -> PromptDelivery {
    ui_value(settings).general.followup
}

// ── lifecycle scopes ─────────────────────────────────────────────────────────────────────────────
// Each scope owns its facts; the window scope is `crate::windows::WindowManager` and the session
// scope is the session domain keyed by session.

/// The application scope (`LifecycleScope::Application`): data-root stores every window shares and
/// the memory lane.
struct ApplicationScope {
    app_state: AppStateFileStore,
    /// The one-click data clear of the data root.
    wiper: DataRootWiper,
    clear: DataClear,
    /// Links from the operating system waiting for, or delivered to, a ready window.
    deep_links: DeepLinkQueue,
    /// Memory reads and writes run on this lane, off the frame and input path.
    memory: MemoryWorker,
    memory_scope: MemoryScope,
}

/// The account scope (`LifecycleScope::Account`): the identity, the epoch every subscriber was last
/// told about and what must forget an earlier account.
struct AccountScope {
    host: Option<AccountHost>,
    published_epoch: AccountEpoch,
    epoch_log: Vec<EpochPropagation>,
    /// The epoch the stored sign-in was restored under. Any later one is of a sign-in of this run.
    restored_epoch: Option<AccountEpoch>,
    web_surfaces: Option<Arc<dyn AccountEpochSink>>,
    wipe: EpochWipe,
    wallet_page: Option<Arc<dyn WalletPagePort>>,
    egress: Option<Arc<EngineEgress>>,
}

/// How far the wipe of what ended account epochs left on the disk is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EpochWipe {
    /// Everything known of is wiped, or the account lane has it.
    Settled,
    /// The account lane is still to be asked.
    Due,
    /// Something could not be removed. The next account change and the end of the host try again.
    Failed,
}

/// The server scope (`LifecycleScope::Server`): the engine generation and what reaches the engine.
struct ServerScope {
    engine_generation: EngineGeneration,
    /// The engine prompt transport; `None` until an engine is connected.
    prompts: Option<Arc<dyn codepuppy_session::Ports>>,
    engine_control: Option<Arc<dyn EngineControlPort>>,
    controls: Vec<(EngineControl, Result<(), ControlFailure>)>,
    /// The engine behind the ports above when it starts on demand.
    engine: Option<Arc<LazyEngine>>,
    /// Prompts that wait for it to start, in the order they were sent.
    starting: Vec<StartingSend>,
    /// The running engine generation the host last took the registrations of.
    registered: Option<EngineGeneration>,
    /// What the engine reported and the host still has to act on.
    news: EngineNews,
}

/// What the engine adapter reported about one workspace's files and changes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkspaceFacts {
    pub files: Vec<feature_workspace::FileTreeItemView>,
    pub changes: Vec<feature_workspace::ChangedFileView>,
    /// Hunks of each changed path.
    pub hunks: std::collections::BTreeMap<String, Vec<feature_workspace::UnifiedDiffHunkView>>,
}

/// The workspace scope (`LifecycleScope::Workspace`): the open workspaces, their canonical roots,
/// the facts the engine reported and the terminals a PTY backend confirmed.
struct WorkspaceScope {
    /// Shared with the folder lane, which attaches windows after a lookup.
    service: Arc<DesktopWorkspaces>,
    /// Shared with the preview authority and the approval check.
    roots: WorkspaceRoots,
    /// The workspace a new window composes in; `None` until one was chosen. Never the data root.
    default_directory: Option<CanonicalDirectory>,
    /// The files and the git of the open folders. Off the frame only.
    disk: codepuppy_workspace::FolderDisk,
    facts: BTreeMap<WorkspaceId, WorkspaceFacts>,
    running_terminals: BTreeSet<LeaseId>,
    /// Runs the terminals; `None` when nothing can. The registry ends a session with its lease.
    pub(super) pty: Option<Arc<dyn PtySupervisor>>,
}

/// The approval desk of the permissions domain and the stores its decisions write.
struct ApprovalHost {
    /// Its decisions run on the background lane.
    desk: Arc<Mutex<ApprovalDesk>>,
    /// What the desk held after its last change, for pages and readers.
    view: ApprovalsView,
    journal: ApprovalDecisionJournalStore,
    replies: Option<Arc<dyn ApprovalReplyPort>>,
    policy: codepuppy_storage::PolicyJsonStores,
    /// Names the locations no directory-write approval may reach, as they are when one is decided.
    protected: Arc<dyn Fn() -> ProtectedRoots + Send + Sync>,
    /// A fence advance the background lane has not accepted yet; offered again on the next poll.
    fence_due: Option<EpochFence>,
}

/// The extensions ledger and where it opens from; page presses change it on the background lane.
struct ExtensionsScope {
    host: Arc<Mutex<ExtensionsHost>>,
    /// The installed packages after the last change, for pages and readers.
    view: ExtensionsView,
    /// Opens the ledger of a staged start, for the host or for an engine that asks first.
    restore: Arc<ExtensionsRestore>,
    /// Opens the ledger again after a data clear.
    source: PackagesLedgerSource,
    runtime_snapshot: ExtensionRuntimeSnapshotStore,
    /// When idle connectors were last looked for.
    swept: Option<MonotonicInstant>,
    /// The packages whose files are on their way.
    fetching: usize,
}

/// The automation domain; page presses change it on the background lane.
struct AutomationScope {
    host: Arc<Mutex<AutomationHost>>,
    /// The automation state after its last change, for pages and readers.
    view: AutomationView,
    /// The reports of runs that were read from the engine, so opening one again asks it nothing.
    reports: Vec<(PreviewResourceRef, String)>,
}

/// The preview domain and the effects its adapters still have to carry out.
struct PreviewScope {
    service: codepuppy_preview::PreviewService,
    authority: Arc<dyn codepuppy_preview::Ports>,
    effects: Vec<codepuppy_preview::Effect>,
    /// Reads the bytes of an authorised workspace file; `None` leaves the read to an adapter.
    reader: Option<Arc<dyn codepuppy_preview::PreviewReadPort>>,
    /// What shows web pages and applications; `None` leaves the panes to whoever asks for them.
    views: Option<Arc<dyn PreviewViewsPort>>,
    /// Whether any pane had a native view when `views` was last brought up to date.
    had_views: bool,
}

/// The native views of the preview panes.
pub trait PreviewViewsPort: Send + Sync {
    /// Where the views load their documents from, on any thread.
    fn serve_documents(&self, source: Arc<dyn PreviewDocumentSource>);
    /// Opens, places, hides and closes the view of every window as its pane in `panes` says. Returns the
    /// views that could not be shown.
    fn follow_panes(&self, panes: &codepuppy_preview::Snapshot) -> Vec<(WindowId, WebSurfaceError)>;
    /// Has the view of `window`, if it has one, drawn in `container`. Called on the thread that draws.
    fn draw_in(&self, window: WindowId, container: &dyn ViewContainer);
}

/// The custom endpoint document and the saves queued for it.
struct CustomEndpoints {
    store: codepuppy_storage::CustomProvidersFileStore,
    /// What the custom endpoint document holds.
    list: CustomListState,
    /// The latest list queued for saving and not yet saved; the next edit builds on it.
    pending: Option<CustomProvidersV1>,
    /// Counts accepted saves; only the latest one clears `pending`.
    seq: u64,
    /// Why the last save failed.
    error: Option<HostError>,
}

struct HostCore {
    // Application scope.
    app: ApplicationScope,
    settings: Arc<DesktopSettings>,
    /// Settings actions run on this lane, off the frame and input path.
    settings_writer: SettingsWriter,
    /// Custom endpoint saves and extensions ledger changes run on this lane, off the frame and input
    /// path.
    tasks: SerialLane<HostOutcome, JobTicket>,
    /// Approval decisions, the fence advances of the desk and the changes of its saved rules.
    decisions: SerialLane<HostOutcome, JobTicket>,
    /// Automation ledger changes, the start of a run among them.
    automation_jobs: SerialLane<HostOutcome, JobTicket>,
    /// Prompt sends and their read-only checks run on this lane: an engine that answers slowly holds
    /// up neither the frame nor the jobs above, which engine events wait for.
    prompts: SerialLane<HostOutcome, JobTicket>,
    /// Stop, steer and the withdrawal of a queued follow-up run on this lane: a prompt that takes
    /// long to be sent never holds up the stop of the turn that runs.
    controls: SerialLane<HostOutcome, JobTicket>,
    /// Sign-ins and sign-outs run on this lane: the key store, the browser and the token endpoint
    /// answer when they do.
    accounts: SerialLane<HostOutcome, JobTicket>,
    /// The restore of the pending cloud runs.
    clouds: SerialLane<HostOutcome, JobTicket>,
    /// Files are read and converted for the preview on this lane.
    files: SerialLane<HostOutcome, JobTicket>,
    /// The folders windows open are looked up on this lane.
    folders: SerialLane<HostOutcome, JobTicket>,
    /// The reads that follow from what the engine reports: a long history holds up no prompt and no
    /// decision.
    engine_reads: SerialLane<HostOutcome, JobTicket>,
    /// The sign-ins with the services of connectors.
    connector_sign_ins: SerialLane<HostOutcome, JobTicket>,
    /// The files of the packages that are being installed, and what else a plugin needs of the outside.
    extension_io: SerialLane<HostOutcome, JobTicket>,
    /// How much work the lanes were ever given; a data clear tells by it whether anything ran beside
    /// its last wipe.
    submitted: u64,
    /// What keeps a live application going while no window draws.
    ticker: Option<ScheduleTicker>,
    /// This process as the one of its data root: where later launches arrive.
    instance: Option<RunningInstance>,
    /// What the start still has to restore.
    start: StagedStart,
    diagnostics: Arc<RuntimeDiagnostics>,
    clock: Arc<dyn ClockPort>,
    ids: Arc<dyn IdMintPort>,
    locale: Locale,
    timeline: StartupTimeline,
    /// Bumped whenever something any window shows changed.
    generation: u64,
    // Account and server scopes.
    account: AccountScope,
    server: ServerScope,
    // Window scope.
    windows: WindowManager,
    // Workspace scope.
    workspace: WorkspaceScope,
    // Session scope: drafts, timelines and submissions keyed by window, workspace and session.
    session: SessionService,
    /// The tool bindings the host last verified; they outlive a data clear.
    trusted: Option<TrustedBindingSet>,
    // Domain services.
    models: ModelsService,
    /// What the models domain reads its registrations from; a data clear rebuilds the domain over it.
    registration: Arc<dyn RegistrationSource>,
    /// The catalog and start account facts the models domain is rebuilt with.
    catalog: CatalogFacts,
    /// Where the platform's own catalog is read from.
    catalog_feed: Option<Arc<dyn CatalogFeedPort>>,
    start_account: AccountFacts,
    published_preference: Option<Option<EngineModelRef>>,
    custom: CustomEndpoints,
    approvals: ApprovalHost,
    extensions: ExtensionsScope,
    automation: AutomationScope,
    cloud: Arc<CloudHost>,
    /// What engines were told that a page may show.
    answered: Arc<AnswerNotes>,
    /// What engines are being told, which a data clear waits for.
    answering: Arc<AnswerGate>,
    previews: PreviewScope,
    /// What the installed packages offer, for sends.
    capabilities: CapabilityCache,
    /// Counts the registrations the engine published.
    registrations: u64,
}

/// The desktop host of one channel data root. Cloning shares the same services.
#[derive(Clone)]
pub struct DesktopHost {
    core: Rc<RefCell<HostCore>>,
}

impl DesktopHost {
    /// Builds the services from `parts` and reads the settings document once. The engine facts of the
    /// last run, the custom endpoints, the stored sign-in, the ledgers and the pending runs are
    /// restored here or, in a staged start, once the first frame is drawn. Only
    /// [`crate::Composition::desktop_host`]
    /// calls it, so every host keeps its data where its data root says.
    pub(crate) fn assemble(parts: HostParts, config: HostConfig) -> DesktopHost {
        let HostParts {
            settings,
            registration,
            prompts,
            clock,
            ids,
            credentials,
            credential_files,
            restored,
            tier,
            process_endpoints,
            gateway,
            secrets,
            memory,
            app_state,
            wiper,
            web_surfaces,
            wallet_page,
            catalog_feed,
            uploads,
            egress,
            engine_generation,
            engine_control,
            approvals: replies,
            automation_engine,
            cloud_transport,
            preview_authority,
            preview_views,
            packages,
            packages_source,
            runtime_snapshot,
            custom_providers,
            policy,
            approval_journal,
            protected,
            roots,
            automations,
            cloud_state,
            preview_reader,
            engine,
            workspace_fs,
            workspace_disk,
            pty,
            account_link,
            diagnostics,
            start: order,
        } = parts;
        let registration: Arc<dyn RegistrationSource> = Arc::from(registration);
        let timeline = StartupTimeline::start(clock.monotonic());
        let settings = Arc::new(DesktopSettings::new(SettingsPortsBox::new(settings)));
        // A failed read leaves the document unread; the settings page says so.
        settings.reload().ok();
        let HostConfig { workspace: default_directory, mut account, catalog, locale } = config;
        let configured_epoch = account.epoch;
        let staged = order == StartOrder::AfterFirstFrame;
        if staged {
            // Whether someone is signed in is not known until the credential files are read.
            account.verified = false;
        }
        let (restored, unreadable) = restored.unwrap_or_default();
        let restoring = restored.auth.is_some();
        let pending_nonce = restored.pending_sign_in.as_ref().map(|pending| pending.state_nonce.clone());
        // The persisted identity is restored first: every service below starts at the account epoch
        // it settles on, so nothing is built for an account that is already gone.
        let mut boot_epoch = configured_epoch;
        let account_host = HostEnvironment::registry().map(|registry| {
            let service = Arc::new(AccountService::new(
                credentials,
                Box::new(SharedClock(Arc::clone(&clock))),
                registry.clone(),
                tier,
                configured_epoch,
            ));
            let snapshot = service.restore_signed_in(restored);
            boot_epoch = snapshot.epoch;
            if let Some(link) = account_link {
                link.bind(AccountFactsSource {
                    service: Arc::clone(&service),
                    settings: Arc::clone(&settings),
                    registry,
                    tier,
                    process: process_endpoints.clone(),
                });
            }
            AccountHost {
                service,
                gateway,
                secrets,
                process: process_endpoints,
                edition: snapshot.edition.map_or_else(AccountEditionChoice::default, account_binding::choice_of),
                pending_nonce: pending_nonce.filter(|_| snapshot.sign_in_pending),
                unreadable,
            }
        });
        let start_epoch = boot_epoch;
        let mut models = ModelsService::new(Box::new(SharedRegistration(Arc::clone(&registration))), start_epoch);
        // Facts of an earlier epoch than the restored one are refused; the restored account's
        // facts follow when the account is published.
        models.apply(ModelsCommand::AccountFactsArrived(account.clone())).ok();
        models.apply(ModelsCommand::CatalogChanged(catalog.clone())).ok();
        if !staged {
            // A catalog failure leaves the facts unknown, which the snapshot already says.
            models.refresh().ok();
        }
        let settings_writer = SettingsWriter::start(Arc::clone(&settings));
        let memory: Arc<DesktopMemory> =
            Arc::new(DesktopMemory::new(MemoryPortsBox(memory), SharedClock(Arc::clone(&clock))));
        let memory = MemoryWorker::start(memory);
        diagnostics.watch_lane("settings", settings_writer.gauge());
        diagnostics.watch_lane("memory", memory.gauge());
        let app = ApplicationScope {
            app_state,
            wiper,
            clear: DataClear::default(),
            deep_links: DeepLinkQueue::default(),
            memory,
            memory_scope: MemoryScope::UserPrivate,
        };
        let account_scope = AccountScope {
            host: account_host,
            published_epoch: start_epoch,
            epoch_log: Vec::new(),
            restored_epoch: None,
            web_surfaces,
            wipe: EpochWipe::Settled,
            wallet_page,
            egress,
        };
        let server = ServerScope {
            engine_generation,
            prompts,
            engine_control,
            controls: Vec::new(),
            engine: engine.clone(),
            starting: Vec::new(),
            registered: None,
            news: EngineNews::default(),
        };
        // A staged start opens nothing here and restores the ledgers after the first frame. Otherwise
        // every ledger starts now: interrupted extension transactions are rolled back and committed
        // ones republished; unfinished automation and cloud runs are reconciled read-only, never
        // resent.
        let extensions = ExtensionsHost::open(packages, runtime_snapshot.clone(), engine_generation, clock.as_ref());
        let extensions_restore = ExtensionsRestore {
            due: Mutex::new(staged),
            source: packages_source.clone(),
            snapshot: runtime_snapshot.clone(),
            generation: engine_generation,
            clock: Arc::clone(&clock),
        };
        let mut automations = AutomationHost::unread(automations, automation_engine, engine);
        if !staged {
            automations.restore(ids.as_ref(), clock.as_ref());
        }
        let automation_view = automations.view();
        let answering = Arc::<AnswerGate>::default();
        let cloud = Arc::new(CloudHost {
            storage: Arc::new(FencedCloudState { files: cloud_state, gate: Arc::clone(&answering) }),
            transport: cloud_transport,
            limits: codepuppy_cloud::CheckedLimits::locked(),
            uploads,
            account: account_scope.host.as_ref().map(|host| (Arc::clone(&host.service), Arc::clone(&host.gateway))),
            ids: Arc::clone(&ids),
            clock: Arc::clone(&clock),
            held: Mutex::default(),
        });
        if !staged {
            cloud.restored(cloud.restore(start_epoch)());
        }
        let start_fence = EpochFence { account_epoch: start_epoch, engine_generation, workspace_id: None };
        let desk = ApprovalDesk::new(start_fence, Some(approval_journal.clone()));
        let approvals = ApprovalHost {
            view: ApprovalsView::of(&desk),
            desk: Arc::new(Mutex::new(desk)),
            journal: approval_journal,
            replies,
            policy,
            protected,
            fence_due: None,
        };
        let mut core = HostCore {
            app,
            settings,
            settings_writer,
            tasks: LaneName::Host.start(&diagnostics),
            decisions: LaneName::Decision.start(&diagnostics),
            automation_jobs: LaneName::Automation.start(&diagnostics),
            prompts: LaneName::Prompt.start(&diagnostics),
            controls: LaneName::Control.start(&diagnostics),
            accounts: LaneName::Account.start(&diagnostics),
            clouds: LaneName::Cloud.start(&diagnostics),
            files: LaneName::Files.start(&diagnostics),
            folders: LaneName::Folder.start(&diagnostics),
            engine_reads: LaneName::Engine.start(&diagnostics),
            connector_sign_ins: LaneName::ConnectorSignIn.start(&diagnostics),
            extension_io: LaneName::ExtensionIo.start(&diagnostics),
            submitted: 0,
            ticker: None,
            instance: None,
            start: StagedStart::new(order, credential_files),
            diagnostics,
            clock,
            ids,
            locale,
            timeline,
            generation: 0,
            account: account_scope,
            server,
            windows: WindowManager::default(),
            workspace: WorkspaceScope {
                service: Arc::new(WorkspaceService::new(
                    HostWorkspaces { folders: workspace_fs, pty: pty.clone() },
                    IdentityOptions::default(),
                )),
                roots,
                default_directory,
                disk: workspace_disk,
                facts: BTreeMap::new(),
                running_terminals: BTreeSet::new(),
                pty,
            },
            session: SessionService::new(),
            trusted: None,
            models,
            registration,
            catalog,
            catalog_feed,
            start_account: account,
            published_preference: None,
            custom: CustomEndpoints {
                store: custom_providers,
                list: CustomListState::NotRead,
                pending: None,
                seq: 0,
                error: None,
            },
            approvals,
            extensions: ExtensionsScope {
                view: extensions.view(),
                host: Arc::new(Mutex::new(extensions)),
                restore: Arc::new(extensions_restore),
                source: packages_source,
                runtime_snapshot,
                swept: None,
                fetching: 0,
            },
            automation: AutomationScope {
                host: Arc::new(Mutex::new(automations)),
                view: automation_view,
                reports: Vec::new(),
            },
            cloud,
            answered: Arc::default(),
            answering,
            previews: PreviewScope {
                service: codepuppy_preview::PreviewService::new(start_epoch, engine_generation),
                authority: preview_authority,
                effects: Vec::new(),
                reader: preview_reader,
                views: preview_views,
                had_views: false,
            },
            capabilities: CapabilityCache::default(),
            registrations: 0,
        };
        if let Some(views) = &core.previews.views {
            views.serve_documents(Arc::new(core.previews.service.documents()));
        }
        if !staged {
            core.load_custom_providers();
        }
        let snapshot = core.settings.shared_snapshot();
        core.sync_preference(&snapshot);
        // A restored sign-in is the account's current state: every subscriber hears it before the
        // first frame. Without one, the configured start facts stay as they are.
        if restoring {
            core.publish_account();
        }
        DesktopHost { core: Rc::new(RefCell::new(core)) }
    }
}

impl HostCore {
    pub(super) fn draft_key(&self, window: WindowId) -> Option<DraftKey> {
        let chat = self.windows.get(&window)?.chat.as_ref()?;
        Some(DraftKey { window, workspace: chat.workspace.clone(), session: chat.session.clone() })
    }

    pub(super) fn mark(&mut self, milestone: StartupMilestone) {
        if self.timeline.elapsed_nanos(milestone).is_none() {
            // Recording twice is the only failure and is ruled out just above.
            self.timeline.mark(milestone, self.clock.monotonic(), None).ok();
        }
    }

    /// Hands the committed new-chat preference to the models domain when it changed.
    pub(super) fn sync_preference(&mut self, settings: &SettingsSnapshot) {
        let preferred = settings.ui.as_ref().and_then(|ui| preferred_model_ref(&ui.value.models.new_chat));
        if self.published_preference.as_ref() != Some(&preferred) {
            // The preference command cannot fail; it only replaces an input.
            self.models.apply(ModelsCommand::PreferenceChanged(preferred.clone())).ok();
            self.published_preference = Some(preferred);
        }
    }

    /// The fence every approval, preview and background decision is taken under: the current account epoch and engine
    /// generation.
    pub(super) fn fence(&self) -> EpochFence {
        EpochFence {
            account_epoch: self.account.published_epoch,
            engine_generation: self.server.engine_generation,
            workspace_id: None,
        }
    }

    pub(super) fn chat_session(&self, window: WindowId) -> Option<SessionId> {
        self.windows.get(&window)?.chat.as_ref()?.session.clone()
    }

    pub(super) fn chat_project(&self, window: WindowId) -> Option<(ProjectId, WorkspaceId, CanonicalDirectory)> {
        let chat = self.windows.get(&window)?.chat.as_ref()?;
        let open = self.workspace.service.snapshot().open.into_iter().find(|open| open.id == chat.workspace)?;
        Some((open.project, open.id, open.directory))
    }

    /// The account epoch `window` showed, or the current one before its first frame.
    pub(super) fn shown_epoch(&self, window: WindowId) -> AccountEpoch {
        let current =
            self.account.host.as_ref().map_or(self.account.published_epoch, |account| account.service.snapshot().epoch);
        self.windows
            .get(&window)
            .and_then(|state| state.presented.as_ref())
            .map_or(current, |presented| presented.account_epoch)
    }
}

impl DesktopHost {
    /// The settings queue, for background requesters (updater, desktop server/WSL/window).
    pub fn settings_service(&self) -> Arc<DesktopSettings> {
        Arc::clone(&self.core.borrow().settings)
    }

    pub fn settings_snapshot(&self) -> SettingsSnapshot {
        self.core.borrow().settings.snapshot()
    }

    /// The models domain's published snapshot: what a new chat nobody picked a model for runs on.
    pub fn models_snapshot(&self) -> ModelsSnapshot {
        self.core.borrow().models.snapshot().clone()
    }

    /// The same facts resolved for the chat `window` shows: what its pages show and its sends run on.
    pub fn window_models(&self, window: WindowId) -> ModelsSnapshot {
        self.core.borrow().window_models(window)
    }

    pub fn session_snapshot(&self) -> SessionSnapshot {
        self.core.borrow().session.snapshot().clone()
    }

    /// The summary of the published snapshots: a second read-only consumer of both projections. Each
    /// window's status bar shows the summary of its own chat's model.
    pub fn status(&self) -> StatusSummary {
        let core = self.core.borrow();
        status_binding::summary(core.models.snapshot(), &core.settings.shared_snapshot())
    }

    pub fn timeline(&self) -> StartupTimeline {
        self.core.borrow().timeline.clone()
    }

    /// The draft key of the chat `window` composes in.
    pub fn draft_key(&self, window: WindowId) -> Option<DraftKey> {
        self.core.borrow().draft_key(window)
    }

    /// The draft of `window`'s current chat, verbatim.
    pub fn draft(&self, window: WindowId) -> String {
        let core = self.core.borrow();
        core.draft_key(window)
            .map_or_else(String::new, |key| models_binding::draft_text(core.session.snapshot(), &key).to_owned())
    }
}
