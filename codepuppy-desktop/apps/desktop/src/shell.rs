//! Multi-window desktop host. One [`DesktopHost`] per channel data root owns the settings,
//! models and session services; every window is a [`WindowShell`] (Rune state) over it with
//! its own surface, theme, picker and draft. Windows render the services' published snapshots
//! directly, so a commit in one window is what every window shows on its next frame.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use codepuppy_account::{
    AccountService, DomainError as AccountError, PkceCallback, RouteSelection, Snapshot as AccountSnapshot,
};
use codepuppy_contracts::entities::{
    AccountEpoch, ApprovalReceipt, ApprovalRequestId, AutomationId, AutomationRunId, CanonicalDirectory, ContentDigest,
    EngineGeneration, PackageId, PreviewResourceRef, ProjectId, RequestId, ServerOwner, SessionId, SurfaceMode,
    WindowId, WorkspaceId,
};
use codepuppy_contracts::layout::LayoutKey;
use codepuppy_contracts::models::EngineModelRef;
use codepuppy_contracts::ports::{ClockPort, IdMintPort};
use codepuppy_contracts::primitives::{
    EpochFence, LeaseGeneration, LeaseId, LeaseOwner, MutationFailure, Redacted, ResourceLease, RevisionToken,
    Sha256Digest,
};
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_contracts::settings::{CodePuppySettings, SettingsAuthority, SettingsWriteError};
use codepuppy_contracts::telemetry::StartupMilestone;
use codepuppy_models::custom_providers::{CustomProviderEdit, CustomProvidersV1};
use codepuppy_models::{
    AccountFacts, CatalogFacts, Command as ModelsCommand, DomainError as ModelsError, ModelsService,
    RegistrationSource, Snapshot as ModelsSnapshot, preferred_model_ref,
};
use codepuppy_platform::web_surface::EpochWipeReport;
use codepuppy_platform::{EgressProxyHost, ProxyFence, SecretSource};
use codepuppy_session::{
    AttachmentRef, DomainError as SessionError, DraftKey, HistorySnapshot, LiveEvent, LiveOutcome, MergeReport,
    PrefetchKey, ReconcileOutcome, SessionService, Snapshot as SessionSnapshot, TranscriptPrefetchState,
    TrustedBindingSet, ViewportKey,
};
use codepuppy_settings::{DomainError as SettingsError, Snapshot as SettingsSnapshot};
use codepuppy_storage::{
    AppStateFileStore, AppStateWriteError, ApprovalDecisionJournalStore, CustomProvidersDocumentError, DataRootWiper,
    ExtensionRuntimeSnapshotStore, app_state_revision,
};
use codepuppy_ui::host::{App, AppSpec, Cx, El, Env, Ime, Key, KeyEvent, KeyPlatform, Runtime, Tx};
use codepuppy_ui::{
    Command, CommandRegistry, DesktopTheme, I18nCatalog, Locale, Message, NavTab, Node, RenderContext, StartupTimeline,
    ThemeChoice, UiIntent, app_frame, press_scope, render_node,
};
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
use feature_settings::{FullSettingsAction as SettingsAction, SettingsSectionTab, SettingsTextField};
use feature_workspace::FeatureAction as WorkspaceAction;

use crate::bindings::account::{self as account_binding, AccountGateway, GatewayError, NONCE_BYTES, VERIFIER_BYTES};
use crate::bindings::automation::{AutomationError, AutomationHost, AutomationView};
use crate::bindings::conversation::{
    self as conversation_binding, ApprovalChoice, ApprovalDesk, ApprovalError, ApprovalReplyPort, ControlFailure,
    DecisionContext, DecisionStores, EngineControl, EngineControlPort, PendingApproval, PresentedApproval,
};
use crate::bindings::customization::{
    ConnectorFacts, CustomizationError, CustomizationWindow, ExtensionsHost, LedgerRecovery,
};
use crate::bindings::host_worker::{Done, HostWorker, JobTag};
use crate::bindings::local::{LocalDirectoryApprovals, PreviewReadFailure, WorkspaceRoots, read_workspace_file};
use crate::bindings::memory_worker::{MemoryDone, MemoryJob, MemoryPurpose, MemoryRequest, MemoryWorker};
use crate::bindings::models::{self as models_binding, Reconciled, SendResult, SendTarget};
use crate::bindings::settings::{self as settings_binding, DesktopSettings, SettingsEffect, WindowSettings};
use crate::bindings::settings_writer::{SettingsWriter, WriteDone, WriteJob};
use crate::bindings::status::{self as status_binding, StatusSummary};
use crate::bindings::workspace::{
    self as workspace_binding, DesktopMemory, DesktopWorkspaces, LexicalWorkspaces, MemoryPortsBox, SharedClock,
    WindowMemory, WorkspaceFacts, WorkspaceSources, WorkspaceWindow,
};
use crate::composition::{
    AccountEpochSink, HostConfig, HostEnvironment, HostParts, PackagesLedgerSource, SettingsPortsBox,
};
use codepuppy_permissions::directory_fence::ProtectedRoots;

/// Window size of a real window, in points.
pub const WINDOW_SIZE: (f32, f32) = (960.0, 720.0);

/// Title of a headless window; nothing shows it.
const HEADLESS_TITLE: &str = "Code Puppy (headless)";

/// The page a window shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Surface {
    Conversation,
    Models,
    Workspace,
    Customization,
    Automations,
    Account,
    Settings,
}

impl Surface {
    pub const ALL: [Surface; 7] = [
        Surface::Conversation,
        Surface::Models,
        Surface::Workspace,
        Surface::Customization,
        Surface::Automations,
        Surface::Account,
        Surface::Settings,
    ];

    /// Accessibility key of the surface's navigation tab.
    pub const fn tab_key(self) -> &'static str {
        match self {
            Self::Conversation => "nav/conversation",
            Self::Models => "nav/models",
            Self::Workspace => "nav/workspace",
            Self::Customization => "nav/customization",
            Self::Automations => "nav/automations",
            Self::Account => "nav/account",
            Self::Settings => "nav/settings",
        }
    }

    /// The window mode a preview's native view belongs to.
    pub const fn mode(self) -> SurfaceMode {
        match self {
            Self::Conversation | Self::Models | Self::Workspace => SurfaceMode::Chat,
            Self::Customization => SurfaceMode::Extensions,
            Self::Automations => SurfaceMode::Automations,
            Self::Account | Self::Settings => SurfaceMode::Settings,
        }
    }

    pub fn from_tab_key(key: &str) -> Option<Surface> {
        Self::ALL.into_iter().find(|surface| surface.tab_key() == key)
    }

    const fn label(self) -> Message {
        match self {
            Self::Conversation => Message::NavConversation,
            Self::Models => Message::NavModels,
            Self::Workspace => Message::NavWorkspace,
            Self::Customization => Message::NavCustomization,
            Self::Automations => Message::NavAutomations,
            Self::Account => Message::NavAccount,
            Self::Settings => Message::NavSettings,
        }
    }
}

/// How long a pending browser sign-in stays valid: until it is used or replaced, like the
/// desktop baseline.
const PKCE_LIFETIME_MS: Option<u32> = None;

/// What one account epoch change reached.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EpochPropagation {
    pub epoch: AccountEpoch,
    /// The epoch the models domain holds afterwards.
    pub models_epoch: AccountEpoch,
    /// Wallet sessions of earlier epochs closed and their storage wiped.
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
    /// No window is ready yet; it waits in arrival order.
    Queued,
    /// Delivered, but its domain is not connected in this build; nothing changed.
    NotConnected(WindowId),
    /// Delivered, but its target cannot be opened (a chat directory that is not a canonical
    /// absolute path); nothing changed and nothing was written.
    Refused(WindowId),
    /// The sign-in callback completed a sign-in; `stored` says whether it outlives the run.
    SignedIn { stored: bool },
}

/// The window-local choices of one window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowSummary {
    pub surface: Surface,
    pub theme: ThemeChoice,
    pub locale: Locale,
    pub picker_open: bool,
}

/// What a window showed in its last frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Presented {
    pub surface: Surface,
    pub theme: DesktopTheme,
    pub system_dark: bool,
    /// The settings authority the window showed: its edit base.
    pub settings: Option<SettingsAuthority>,
    /// The account epoch the window showed; its account presses carry it, so a press in a window
    /// still showing an earlier account is dropped.
    pub account_epoch: AccountEpoch,
    pub followup: PromptDelivery,
    pub font_size: u32,
    /// The page tree rendered in the body.
    pub page: Node,
    /// The status bar tree rendered under the body.
    pub status: Node,
    /// The approval card the window drew, if any: its buttons decide exactly this request.
    pub approval: Option<PresentedApproval>,
}

/// Failure of a forwarded action. Every case leaves the domains as they were.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HostError {
    #[error("no window has this id")]
    UnknownWindow,
    #[error(transparent)]
    Session(#[from] SessionError),
    #[error("the domain of {0:?} is not connected in this build")]
    NotConnected(Command),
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
    #[error("the stored custom endpoint document cannot be read, so it is left unchanged")]
    CustomProvidersUnreadable,
    #[error("the custom endpoint document could not be saved")]
    CustomProvidersNotSaved(Option<CustomProvidersDocumentError>),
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

/// The first wave of desktop domains a host runs besides settings, models and session.
struct Wave1 {
    account: Option<AccountHost>,
    /// Memory reads and writes run on this worker, off the frame and input path.
    memory: MemoryWorker,
    memory_scope: MemoryScope,
    app_state: AppStateFileStore,
    /// The one-click data clear of the data root.
    wiper: DataRootWiper,
    deep_links: DeepLinkQueue,
    clear: DataClearCoordinator,
    web_surfaces: Option<Arc<dyn AccountEpochSink>>,
    egress: Option<Arc<EgressProxyHost>>,
    engine_generation: EngineGeneration,
    /// The epoch every subscriber was last told about.
    published_epoch: AccountEpoch,
    epoch_log: Vec<EpochPropagation>,
}

/// The cloud domain of a host and its connection.
struct CloudHost {
    service: Result<codepuppy_cloud::CloudJobService, codepuppy_cloud::DomainError>,
    storage: Box<dyn codepuppy_cloud::CloudStoragePorts>,
    transport: Option<Arc<dyn codepuppy_cloud::CloudTransportPort>>,
    limits: Result<codepuppy_cloud::CheckedLimits, codepuppy_cloud::LimitsViolation>,
    consents: codepuppy_cloud::UploadConsentLedger,
    recovery: Option<codepuppy_cloud::RecoveryReport>,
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

/// The second wave of desktop domains: approvals, engine controls, extensions, automations, cloud
/// runs and previews.
struct Wave2 {
    /// The approval desk; its decisions run on the background worker.
    approvals: Arc<Mutex<ApprovalDesk>>,
    /// What the desk held after its last change, for pages and readers.
    approvals_view: ApprovalsView,
    approval_journal: ApprovalDecisionJournalStore,
    replies: Option<Arc<dyn ApprovalReplyPort>>,
    policy: codepuppy_storage::PolicyJsonStores,
    /// Locations no directory-write approval may reach.
    protected: ProtectedRoots,
    /// The canonical directory of every open workspace; previews and approvals are confined to them.
    roots: WorkspaceRoots,
    engine_control: Option<Arc<dyn EngineControlPort>>,
    controls: Vec<(EngineControl, Result<(), ControlFailure>)>,
    extensions: ExtensionsHost,
    /// Opens the extensions ledger again after a data clear.
    packages_source: PackagesLedgerSource,
    runtime_snapshot: ExtensionRuntimeSnapshotStore,
    /// The automation domain; its changes from page presses run on the background worker.
    automations: Arc<Mutex<AutomationHost>>,
    /// The automation state after its last change, for pages and readers.
    automation_view: AutomationView,
    cloud: CloudHost,
    preview: codepuppy_preview::PreviewService,
    preview_authority: Arc<dyn codepuppy_preview::Ports>,
    preview_effects: Vec<codepuppy_preview::Effect>,
    workspace_facts: BTreeMap<WorkspaceId, WorkspaceFacts>,
    /// Terminal leases a PTY backend confirmed are running.
    running_terminals: BTreeSet<LeaseId>,
    /// Whether the host reads the bytes of an authorised workspace file itself.
    local_reads: bool,
    custom_providers: codepuppy_storage::CustomProvidersFileStore,
    /// What the custom endpoint document holds.
    custom_list: CustomListState,
    /// The latest custom endpoint list queued for saving and not yet saved; the next edit builds on it.
    custom_pending: Option<CustomProvidersV1>,
    /// Counts custom endpoint saves; only the latest one clears [`Wave2::custom_pending`].
    custom_seq: u64,
    /// Why the last custom endpoint save failed.
    custom_error: Option<HostError>,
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

    fn first_for(&self, session: &SessionId) -> Option<&PendingApproval> {
        self.pending.iter().find(|pending| &pending.session == session)
    }
}

/// What a background job of the host did.
enum HostOutcome {
    /// A custom endpoint document save; `candidate` is the list it wrote.
    CustomProviders {
        seq: u64,
        candidate: CustomProvidersV1,
        written: Result<(), MutationFailure<CustomProvidersDocumentError>>,
    },
    /// An approval decision (policy rule, fence grant, journal and engine reply).
    Approval { result: Option<Result<Option<ApprovalReceipt>, ApprovalError>>, view: Box<ApprovalsView> },
    /// An automation change written to its ledger.
    Automation { result: Result<(), AutomationError>, view: AutomationView },
    /// The bytes of an authorised workspace file.
    PreviewRead {
        window: WindowId,
        request: codepuppy_preview::PreviewRequestId,
        read: Result<Vec<Vec<u8>>, PreviewReadFailure>,
    },
}

/// The registration source the models domain reads, shared so the domain can be rebuilt over it.
struct SharedRegistration(Arc<dyn RegistrationSource>);

impl RegistrationSource for SharedRegistration {
    fn snapshot(&self) -> Result<codepuppy_models::EngineModelsSnapshot, codepuppy_models::CatalogError> {
        self.0.snapshot()
    }
}

/// The custom endpoint document (`CustomProvidersDocumentV1`, the published truth file) as the host
/// holds it. A document that is read becomes the models domain's list; one that cannot be read or
/// admitted is reported and never overwritten.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CustomListState {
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

/// The window-local choices of the second-wave pages.
#[derive(Clone, Debug, Default)]
struct WindowWave2 {
    picker_query: String,
    customization: CustomizationWindow,
    automation: Option<AutomationId>,
    workspace: WorkspaceWindow,
}

/// The chat a window shows: its workspace, that workspace's directory and the session slot
/// (`None` is the new-chat slot).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatSlot {
    pub workspace: WorkspaceId,
    pub directory: CanonicalDirectory,
    pub session: Option<SessionId>,
}

struct WindowState {
    summary: WindowSummary,
    section: SettingsSectionTab,
    memory: WindowMemory,
    /// The chat this window composes in; `None` when its workspace could not be opened.
    chat: Option<ChatSlot>,
    /// What the window typed into settings text fields and has not applied.
    text_drafts: BTreeMap<SettingsTextField, String>,
    /// The input method's open composition in a settings text field.
    composing: Option<(SettingsTextField, String)>,
    /// The window took the deep-link stream on its first frame.
    links_ready: bool,
    /// A send that never reached the session domain (blocked, or no engine).
    transient: Option<SendNotice>,
    settings_error: Option<SettingsWriteError>,
    /// The input method's open composition in this window's draft.
    preedit: Option<String>,
    presented: Option<Presented>,
    rendered_generation: u64,
    wave2: WindowWave2,
    /// What the window's last background approval decision ended in, until read.
    approval_outcome: Option<Result<Option<ApprovalReceipt>, ApprovalError>>,
    /// Why the window's last background change was refused.
    job_error: Option<HostError>,
}

struct HostCore {
    settings: Arc<DesktopSettings>,
    /// Settings actions run here, off the frame and input path.
    writer: SettingsWriter,
    /// Approval decisions, custom endpoint saves, automation ledger changes and preview reads run
    /// here, off the frame and input path.
    worker: HostWorker<HostOutcome>,
    models: ModelsService,
    /// What the models domain reads its registrations from; a data clear rebuilds the domain over it.
    registration: Arc<dyn RegistrationSource>,
    /// The catalog and start account facts the models domain is rebuilt with.
    catalog: CatalogFacts,
    start_account: AccountFacts,
    /// The tool bindings the host last verified; they outlive a data clear.
    trusted: Option<TrustedBindingSet>,
    session: SessionService,
    prompts: Option<Arc<dyn codepuppy_session::Ports>>,
    clock: Arc<dyn ClockPort>,
    ids: Arc<dyn IdMintPort>,
    /// The open workspaces and the windows attached to each.
    workspaces: DesktopWorkspaces,
    /// The directory a new window opens its chat in.
    default_directory: CanonicalDirectory,
    locale: Locale,
    windows: BTreeMap<WindowId, WindowState>,
    timeline: StartupTimeline,
    published_preference: Option<Option<EngineModelRef>>,
    generation: u64,
    wave1: Wave1,
    wave2: Wave2,
}

impl HostCore {
    fn draft_key(&self, window: WindowId) -> Option<DraftKey> {
        let chat = self.windows.get(&window)?.chat.as_ref()?;
        Some(DraftKey { window, workspace: chat.workspace.clone(), session: chat.session.clone() })
    }

    /// Attaches `window` to the workspace of `directory` on the managed server.
    fn attach(&self, directory: &str, window: WindowId) -> Option<(WorkspaceId, CanonicalDirectory)> {
        let command = WorkspaceCommand::Attach {
            owner: ServerOwner::Managed,
            endpoint: None,
            directory: directory.to_owned(),
            window,
        };
        let outcome = self.workspaces.handle(command).ok()?;
        self.sync_roots();
        let attached = outcome.attached?;
        let open = outcome.snapshot.open.into_iter().find(|open| open.id == attached.workspace)?;
        Some((open.id, open.directory))
    }

    /// Shares the open workspaces with the preview authority and the approval check.
    fn sync_roots(&self) {
        let open = self.workspaces.snapshot().open;
        self.wave2.roots.replace(open.into_iter().map(|open| (open.id, open.directory)));
    }

    /// Queues a memory job of this host's scope.
    fn submit_memory(&mut self, purpose: MemoryPurpose, request: MemoryRequest) {
        let job = MemoryJob { purpose, scope: self.wave1.memory_scope.clone(), request };
        self.wave1.memory.submit(job);
    }

    /// Applies finished memory jobs to the windows they are for. Results of another scope are not
    /// this host's and are dropped.
    fn absorb_memory(&mut self, ready: Vec<MemoryDone>) -> bool {
        if ready.is_empty() {
            return false;
        }
        for MemoryDone { purpose, scope, saved_text, result } in ready {
            if scope != self.wave1.memory_scope {
                continue;
            }
            match purpose {
                MemoryPurpose::Observe(only) => {
                    for (window, state) in &mut self.windows {
                        if only.is_none_or(|only| only == *window) {
                            state.memory.observe(result.clone());
                        }
                    }
                }
                MemoryPurpose::Reload(window) => {
                    if let Some(state) = self.windows.get_mut(&window) {
                        state.memory.reload(result);
                    }
                }
                MemoryPurpose::Write(window) => {
                    // Every other window adopts what the write left, whatever the outcome.
                    let stored = match &result {
                        Ok(projection) => Some(projection.clone()),
                        Err(codepuppy_workspace::MemoryError::RevisionConflict { current }) => {
                            Some((**current).clone())
                        }
                        Err(_) => None,
                    };
                    for (other, state) in &mut self.windows {
                        if *other == window {
                            state.memory.written(saved_text.as_deref(), result.clone());
                        } else if let Some(stored) = &stored {
                            state.memory.observe(Ok(stored.clone()));
                        }
                    }
                }
            }
        }
        self.generation += 1;
        true
    }

    /// Applies finished settings writes to the windows that asked for them.
    fn absorb(&mut self, ready: Vec<WriteDone>) -> bool {
        if ready.is_empty() {
            return false;
        }
        let published = self.settings.shared_snapshot();
        for WriteDone { window, effect } in ready {
            let Some(state) = self.windows.get_mut(&window) else { continue };
            match effect {
                SettingsEffect::Theme(choice) => state.summary.theme = choice,
                SettingsEffect::Committed { .. } => {
                    state.settings_error = None;
                    // The window now shows its own commit; its next edit is based on it.
                    if let Some(presented) = state.presented.as_mut() {
                        presented.settings.clone_from(&published.ui);
                    }
                    // A typed value that is now the committed one is no longer a draft.
                    let ui = published.ui.as_ref().map(|authority| &authority.value);
                    let endpoints = published.endpoints.as_ref();
                    state.text_drafts.retain(|field, draft| {
                        field.committed(ui, endpoints).is_none_or(|committed| !field.settled(draft, &committed))
                    });
                }
                SettingsEffect::Refused(code) => state.settings_error = Some(code),
            }
        }
        self.sync_preference(&published);
        self.generation += 1;
        true
    }

    /// The in-memory state of a data root that was just emptied: the settings document and the
    /// engine facts are read again (nothing is there), every typed draft and memory view goes and
    /// the memory is read again.
    /// Rebuilds every domain after the data root was wiped, from what is on disk now: settings,
    /// models, account (by the caller's publish), cloud, session, permissions, extensions,
    /// workspace, preview and automation. Nothing held from before the clear is written back.
    fn reset_after_data_clear(&mut self) {
        // A missing document reads as the defaults; a read failure leaves it unread and says so.
        let settings = self.settings.reload().unwrap_or_else(|_| self.settings.snapshot());
        // Models: a fresh domain over the same registrations; the custom endpoint file is gone.
        let epoch = self.wave1.published_epoch;
        let mut models = ModelsService::new(Box::new(SharedRegistration(Arc::clone(&self.registration))), epoch);
        // Facts of an earlier epoch are refused; the publish after the clear brings the current ones.
        models.apply(ModelsCommand::AccountFactsArrived(self.start_account.clone())).ok();
        models.apply(ModelsCommand::CatalogChanged(self.catalog.clone())).ok();
        // Missing engine facts are reported by the snapshot itself.
        models.refresh().ok();
        self.models = models;
        self.published_preference = None;
        self.sync_preference(&settings);
        self.wave2.custom_pending = None;
        self.wave2.custom_error = None;
        self.load_custom_providers();
        // Session: drafts, timelines, submissions and scroll positions all go.
        self.session = SessionService::new();
        if let Some(bindings) = self.trusted.clone() {
            self.session.apply(codepuppy_session::Command::SetTrustedToolBindings { bindings }).ok();
        }
        // Permissions: no pending request or receipt survives.
        let desk = ApprovalDesk::new(self.fence(), Some(self.wave2.approval_journal.clone()));
        self.wave2.approvals_view = ApprovalsView::of(&desk);
        self.wave2.approvals = Arc::new(Mutex::new(desk));
        // Extensions: the ledger opens clean.
        self.wave2.extensions = self.open_extensions(self.wave2.packages_source.open());
        // Automation and cloud read their (now empty) ledgers again.
        let view = {
            let mut host = self.automations();
            host.reload();
            host.view()
        };
        self.wave2.automation_view = view;
        self.wave2.cloud.service = codepuppy_cloud::CloudJobService::load(self.wave2.cloud.storage.as_ref());
        self.wave2.cloud.consents = codepuppy_cloud::UploadConsentLedger::new();
        self.wave2.cloud.recovery = None;
        // Workspace and preview: facts, local listings, terminals and open previews go.
        self.wave2.workspace_facts.clear();
        self.wave2.running_terminals.clear();
        // Reads and views asked for before the clear are dropped; the closes below are kept so the
        // native views go.
        self.wave2.preview_effects.clear();
        let windows: Vec<WindowId> = self.windows.keys().copied().collect();
        for window in &windows {
            // A window with nothing open has nothing to close.
            self.preview(codepuppy_preview::Command::Close { window: *window }).ok();
        }
        for state in self.windows.values_mut() {
            state.memory = WindowMemory::default();
            state.text_drafts.clear();
            state.composing = None;
            state.preedit = None;
            state.transient = None;
            state.settings_error = None;
            state.presented = None;
            state.approval_outcome = None;
            state.job_error = None;
            state.wave2 = WindowWave2::default();
            if let Some(chat) = state.chat.as_mut() {
                chat.session = None;
            }
        }
        self.observe_memory(None);
        self.generation += 1;
    }

    /// Opens the extensions host over `ledger` and republishes what it holds.
    fn open_extensions(&self, ledger: crate::composition::PackagesLedger) -> ExtensionsHost {
        let generation = self.wave1.engine_generation;
        ExtensionsHost::open(ledger, self.wave2.runtime_snapshot.clone(), generation, self.clock.as_ref())
    }

    fn mark(&mut self, milestone: StartupMilestone) {
        if self.timeline.elapsed_nanos(milestone).is_none() {
            // Recording twice is the only failure and is ruled out just above.
            self.timeline.mark(milestone, self.clock.monotonic(), None).ok();
        }
    }

    /// Hands the committed new-chat preference to the models domain when it changed.
    fn sync_preference(&mut self, settings: &SettingsSnapshot) {
        let preferred = settings.ui.as_ref().and_then(|ui| preferred_model_ref(&ui.value.models.new_chat));
        if self.published_preference.as_ref() != Some(&preferred) {
            // The preference command cannot fail; it only replaces an input.
            self.models.apply(ModelsCommand::PreferenceChanged(preferred.clone())).ok();
            self.published_preference = Some(preferred);
        }
    }

    /// The fence every second-wave decision is taken under: the current account epoch and engine
    /// generation.
    fn fence(&self) -> EpochFence {
        EpochFence {
            account_epoch: self.wave1.published_epoch,
            engine_generation: self.wave1.engine_generation,
            workspace_id: None,
        }
    }

    /// Hands the session domain's pending work to the engine, in order, and keeps each outcome.
    fn drain_session_effects(&mut self) {
        let effects = self.session.take_effects();
        for control in conversation_binding::controls_of(effects) {
            // Each outcome is kept in the control log; a refused or unconfirmed control is
            // reconciled from the engine's own next snapshot, never retried blind.
            self.send_control(control).ok();
        }
    }

    fn send_control(&mut self, control: EngineControl) -> Result<(), ControlFailure> {
        let result = match &self.wave2.engine_control {
            Some(engine) => engine.control(&control),
            None => Err(ControlFailure::EngineOffline),
        };
        self.wave2.controls.push((control, result));
        result
    }

    /// Applies a preview command and keeps the effects for the native view and read adapters. With
    /// the production preview authority the host reads an authorised workspace file itself, on the
    /// background worker; every other effect is left for its adapter.
    fn preview(&mut self, command: codepuppy_preview::Command) -> Result<codepuppy_preview::Outcome, HostError> {
        let outcome = self.wave2.preview.apply(command, self.wave2.preview_authority.as_ref())?;
        for effect in &outcome.effects {
            match effect {
                codepuppy_preview::Effect::Fetch { window, request, grant }
                    if self.wave2.local_reads
                        && grant.location.is_some()
                        && matches!(grant.resource, PreviewResourceRef::WorkspaceFile { .. }) =>
                {
                    let (window, request, grant) = (*window, *request, grant.clone());
                    self.submit_job(Some(window), move || HostOutcome::PreviewRead {
                        window,
                        request,
                        read: read_workspace_file(&grant),
                    });
                }
                other => self.wave2.preview_effects.push(other.clone()),
            }
        }
        self.generation += 1;
        Ok(outcome)
    }

    /// Queues `work` for the background worker, tagged with `window` and the current fence.
    fn submit_job(&mut self, window: Option<WindowId>, work: impl FnOnce() -> HostOutcome + Send + 'static) {
        let tag = JobTag { window, fence: self.fence() };
        self.worker.submit(tag, work);
    }

    /// Applies finished background jobs, in submission order. Returns whether any finished.
    fn absorb_jobs(&mut self, ready: Vec<Done<HostOutcome>>) -> bool {
        if ready.is_empty() {
            return false;
        }
        for Done { tag, outcome } in ready {
            let current = tag.fence == self.fence();
            match outcome {
                HostOutcome::CustomProviders { seq, candidate, written } => self.custom_saved(seq, candidate, written),
                HostOutcome::Approval { result, view } => {
                    self.wave2.approvals_view = *view;
                    if let (Some(result), Some(window)) = (result, tag.window)
                        && let Some(state) = self.windows.get_mut(&window)
                    {
                        // An answer given under an identity that has gone is not shown as this one's.
                        state.job_error = result.as_ref().err().filter(|_| current).cloned().map(HostError::from);
                        state.approval_outcome = Some(result);
                    }
                }
                HostOutcome::Automation { result, view } => {
                    self.wave2.automation_view = view;
                    if let Some(state) = tag.window.and_then(|window| self.windows.get_mut(&window)) {
                        state.job_error = result.err().filter(|_| current).map(HostError::from);
                    }
                }
                HostOutcome::PreviewRead { window, request, read } => {
                    // A read the pane no longer waits for is refused by the preview domain itself.
                    match read {
                        Ok(chunks) => {
                            for (index, bytes) in chunks.into_iter().enumerate() {
                                let Ok(index) = u32::try_from(index) else { break };
                                let chunk = codepuppy_preview::Command::ChunkArrived { window, request, index, bytes };
                                if self.preview(chunk).is_err() {
                                    break;
                                }
                            }
                            self.preview(codepuppy_preview::Command::FetchFinished { window, request }).ok();
                        }
                        Err(_) => {
                            self.preview(codepuppy_preview::Command::FetchFailed { window, request }).ok();
                        }
                    }
                }
            }
        }
        self.generation += 1;
        true
    }

    /// Waits for every queued background job and applies the results. Never from a press handler:
    /// programmatic calls, engine events, a data clear, tests and shutdown use it, so nothing they
    /// do can overtake a queued job.
    fn finish_jobs(&mut self) {
        let ready = self.worker.finish();
        self.absorb_jobs(ready);
    }

    fn desk(&self) -> MutexGuard<'_, ApprovalDesk> {
        self.wave2.approvals.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Publishes what the desk holds now. The worker is idle whenever this runs on the UI thread.
    fn publish_approvals(&mut self) {
        let view = ApprovalsView::of(&self.desk());
        self.wave2.approvals_view = view;
    }

    /// Advances the desk's fence on the worker, after every decision queued before it. Nothing shown
    /// under the earlier identity can be decided any more, so the published requests go at once.
    fn advance_approval_fence(&mut self, fence: EpochFence) {
        let desk = Arc::clone(&self.wave2.approvals);
        let clock = Arc::clone(&self.clock);
        self.wave2.approvals_view.pending.clear();
        self.submit_job(None, move || {
            let mut desk = desk.lock().unwrap_or_else(PoisonError::into_inner);
            desk.fence_advanced(fence, clock.as_ref());
            HostOutcome::Approval { result: None, view: Box::new(ApprovalsView::of(&desk)) }
        });
    }

    fn automations(&self) -> MutexGuard<'_, AutomationHost> {
        self.wave2.automations.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs an automation change on the UI thread after the worker finished, and publishes it.
    fn automation_inline<T>(
        &mut self,
        act: impl FnOnce(&mut AutomationHost, &dyn IdMintPort, &dyn ClockPort) -> Result<T, AutomationError>,
    ) -> Result<T, AutomationError> {
        self.finish_jobs();
        let (ids, clock) = (Arc::clone(&self.ids), Arc::clone(&self.clock));
        let (result, view) = {
            let mut host = self.automations();
            let result = act(&mut host, ids.as_ref(), clock.as_ref());
            (result, host.view())
        };
        self.wave2.automation_view = view;
        self.generation += 1;
        result
    }

    /// Queues an automation change of `window`'s press on the worker.
    fn automation_job(
        &mut self,
        window: WindowId,
        act: impl FnOnce(&mut AutomationHost, &dyn IdMintPort, &dyn ClockPort) -> Result<(), AutomationError>
        + Send
        + 'static,
    ) {
        let host = Arc::clone(&self.wave2.automations);
        let (ids, clock) = (Arc::clone(&self.ids), Arc::clone(&self.clock));
        self.submit_job(Some(window), move || {
            let mut host = host.lock().unwrap_or_else(PoisonError::into_inner);
            let result = act(&mut host, ids.as_ref(), clock.as_ref());
            HostOutcome::Automation { result, view: host.view() }
        });
    }

    /// Switches `window` to `surface`; a native preview view follows its mode.
    fn switch_surface(&mut self, window: WindowId, surface: Surface) {
        let Some(state) = self.windows.get_mut(&window) else { return };
        let before = state.summary.surface;
        state.summary.surface = surface;
        self.generation += 1;
        if before.mode() != surface.mode() {
            // A native preview view belongs to its mode: leaving the mode hides it, returning shows it.
            self.preview(codepuppy_preview::Command::SetMode { window, mode: surface.mode(), focus: None }).ok();
        }
    }

    /// The first admitted send of a new chat started session `session`: the window's new-chat slot
    /// becomes that session, so its timeline, stop and follow-ups address it. Whatever the window
    /// typed into the slot since the send moves along with it.
    fn bind_new_session(&mut self, window: WindowId, sent_from: &DraftKey, session: SessionId) {
        use codepuppy_session::Command as SessionCommand;
        if sent_from.session.is_some() {
            return;
        }
        let Some(chat) = self.windows.get_mut(&window).and_then(|state| state.chat.as_mut()) else { return };
        if chat.session.is_some() || chat.workspace != sent_from.workspace {
            return;
        }
        chat.session = Some(session.clone());
        let bound = DraftKey { session: Some(session), ..sent_from.clone() };
        if let Some(left) = self.session.snapshot().drafts.get(sent_from).cloned() {
            // Moving a draft between keys cannot fail; each step only replaces a field.
            let key = bound;
            self.session.apply(SessionCommand::EditDraft { key: key.clone(), text: left.text }).ok();
            let attachments = left.attachments;
            self.session.apply(SessionCommand::SetDraftAttachments { key: key.clone(), attachments }).ok();
            let (model, variant) = (left.model, left.variant);
            self.session.apply(SessionCommand::SetDraftModel { key: key.clone(), model, variant }).ok();
            self.session.apply(SessionCommand::SetDraftAgent { key, agent: left.agent }).ok();
            self.session.apply(SessionCommand::DiscardDraft { key: sent_from.clone() }).ok();
            self.drain_session_effects();
        }
        self.generation += 1;
    }

    /// Provider ids the BYOK key table holds a key for.
    fn keyed_providers(&self) -> Vec<codepuppy_contracts::models::ProviderId> {
        self.wave1.account.as_ref().map(|account| account.service.snapshot().byok_providers).unwrap_or_default()
    }

    /// Keeps each custom endpoint's key flag in step with the BYOK key table.
    fn sync_custom_credentials(&mut self) {
        let keyed = self.keyed_providers();
        let Some(list) = self.models.snapshot().custom_providers.clone() else { return };
        for entry in list.entries() {
            let has_credential = keyed.contains(&entry.provider_id);
            if entry.has_credential != has_credential {
                let edit = CustomProviderEdit::SetCredential { provider_id: entry.provider_id.clone(), has_credential };
                // The endpoint exists, so changing its key flag cannot fail.
                self.models.apply(ModelsCommand::EditCustomProviders(edit)).ok();
            }
        }
    }

    /// Validates `edit` against the latest list (the one queued for saving, else the models domain's)
    /// and queues the save of the result. A refused edit writes nothing; the models domain takes the
    /// list once it is on disk.
    fn submit_custom_edit(&mut self, window: Option<WindowId>, edit: CustomProviderEdit) -> Result<(), HostError> {
        let base = match (&self.wave2.custom_pending, self.wave2.custom_list) {
            (Some(pending), _) => pending.clone(),
            (None, CustomListState::StoredUnread | CustomListState::Unreadable) => {
                return Err(HostError::CustomProvidersUnreadable);
            }
            (None, CustomListState::Loaded) => self.models.snapshot().custom_providers.clone().unwrap_or_default(),
            // The first endpoint creates the document.
            (None, CustomListState::NotStored) => CustomProvidersV1::default(),
        };
        let candidate = base.apply(edit).map_err(|error| HostError::Models(ModelsError::CustomProvider(error)))?;
        self.wave2.custom_pending = Some(candidate.clone());
        self.wave2.custom_error = None;
        self.wave2.custom_seq += 1;
        let seq = self.wave2.custom_seq;
        let document = models_binding::document_of(&candidate);
        let store = self.wave2.custom_providers.clone();
        self.submit_job(window, move || HostOutcome::CustomProviders {
            seq,
            candidate,
            written: store.write_document(&document),
        });
        Ok(())
    }

    /// Switches a custom endpoint on or off. The endpoint document has no switch, so this lasts
    /// until the app quits; an endpoint starts switched on.
    fn toggle_custom(
        &mut self,
        provider_id: codepuppy_contracts::models::ProviderId,
        enabled: bool,
    ) -> Result<(), HostError> {
        let refused = |error| HostError::Models(ModelsError::CustomProvider(error));
        let in_models =
            self.models.snapshot().custom_providers.as_ref().is_some_and(|list| list.contains(&provider_id));
        let pending = self.wave2.custom_pending.as_ref().filter(|pending| pending.contains(&provider_id));
        let edit = CustomProviderEdit::SetEnabled { provider_id, enabled };
        if let Some(pending) = pending {
            // An endpoint queued for saving takes its switch along when it is saved.
            self.wave2.custom_pending = Some(pending.apply(edit.clone()).map_err(refused)?);
            if !in_models {
                return Ok(());
            }
        }
        self.models.apply(ModelsCommand::EditCustomProviders(edit))?;
        Ok(())
    }

    /// A custom endpoint save finished: what is on disk is the models domain's list. An unconfirmed
    /// write is read back, so the list is never ahead of or behind the file.
    fn custom_saved(
        &mut self,
        seq: u64,
        candidate: CustomProvidersV1,
        written: Result<(), MutationFailure<CustomProvidersDocumentError>>,
    ) {
        // The switches the user set last: the list still queued, else the models domain's.
        let switches = self.wave2.custom_pending.clone().or_else(|| self.models.snapshot().custom_providers.clone());
        if seq == self.wave2.custom_seq {
            self.wave2.custom_pending = None;
        }
        match written {
            Ok(()) => {
                // Keys and switches are not part of the document; the ones in memory stay.
                let mut saved = candidate;
                if let Some(current) = switches.as_ref() {
                    for entry in current.entries() {
                        let edit = CustomProviderEdit::SetEnabled {
                            provider_id: entry.provider_id.clone(),
                            enabled: entry.enabled,
                        };
                        // An endpoint the save removed has no switch to keep.
                        saved = saved.apply(edit).unwrap_or(saved);
                    }
                }
                self.models.apply(ModelsCommand::CustomProvidersChanged(saved)).ok();
                self.sync_custom_credentials();
                self.wave2.custom_list = CustomListState::Loaded;
            }
            Err(MutationFailure::Definite { error }) => {
                self.wave2.custom_pending = None;
                self.wave2.custom_error = Some(HostError::CustomProvidersNotSaved(Some(error)));
            }
            Err(MutationFailure::Ambiguous { .. }) => {
                self.wave2.custom_pending = None;
                self.wave2.custom_error = Some(HostError::CustomProvidersNotSaved(None));
                self.load_custom_providers();
            }
        }
    }

    fn chat_session(&self, window: WindowId) -> Option<SessionId> {
        self.windows.get(&window)?.chat.as_ref()?.session.clone()
    }

    fn chat_project(&self, window: WindowId) -> Option<(ProjectId, WorkspaceId, CanonicalDirectory)> {
        let chat = self.windows.get(&window)?.chat.as_ref()?;
        let open = self.workspaces.snapshot().open.into_iter().find(|open| open.id == chat.workspace)?;
        Some((open.project, open.id, open.directory))
    }

    fn conversation_props(&self, window: WindowId, state: &WindowState) -> feature_conversation::ViewProps {
        let key = self.draft_key(window);
        let session = state.chat.as_ref().and_then(|chat| chat.session.as_ref());
        let approval = session.and_then(|session| self.wave2.approvals_view.first_for(session));
        let snapshot = self.session.snapshot();
        let mut props = conversation_binding::props(snapshot, key.as_ref(), approval, state.preedit.clone(), false);
        // Where this window scrolled in this session: it outlives a switch to another page.
        if let Some(session) = session {
            let viewport = ViewportKey { window, session: session.clone() };
            props.anchor = conversation_binding::page_anchor(snapshot, session, &snapshot.scroll_anchor(&viewport));
        }
        props
    }

    fn picker_props(&self, state: &WindowState) -> feature_models::PickerProps {
        models_binding::picker_props(self.models.snapshot(), &state.wave2.picker_query)
    }

    fn customization_props(&self, window: WindowId, state: &WindowState) -> feature_customization::ViewProps {
        let project = self.chat_project(window).map(|(project, ..)| project);
        self.wave2.extensions.props(&state.wave2.customization, project.as_ref())
    }

    fn automation_props(&self, state: &WindowState) -> feature_automation::ViewProps {
        self.wave2.automation_view.props(state.wave2.automation.as_ref(), state.summary.locale)
    }

    fn workspace_page_props(&self, window: WindowId, state: &WindowState) -> feature_workspace::WorkspacePageProps {
        let chat = state.chat.as_ref();
        let directory = chat.map_or(&self.default_directory, |chat| &chat.directory);
        let workspace = chat.map(|chat| &chat.workspace);
        let facts = workspace.and_then(|workspace| self.wave2.workspace_facts.get(workspace));
        let snapshot = self.workspaces.snapshot();
        let terminals: Vec<ResourceLease> = snapshot
            .open
            .iter()
            .find(|open| Some(&open.id) == workspace)
            .map(|open| open.terminals.clone())
            .unwrap_or_default();
        let pane = self.wave2.preview.pane(window);
        let sources = WorkspaceSources { facts, terminals: &terminals, running: &self.wave2.running_terminals };
        workspace_binding::page_props(Some(directory), &state.wave2.workspace, sources, pane.as_ref())
    }

    fn settings_props(&self, state: &WindowState, settings: &SettingsSnapshot) -> feature_settings::FullSettingsProps {
        let window = WindowSettings {
            section: state.section,
            theme: state.summary.theme,
            last_error: state.settings_error,
            memory: state.memory.view(),
            text_drafts: state.text_drafts.clone(),
            composing: state.composing.clone(),
        };
        settings_binding::props(settings, self.models.snapshot(), window)
    }

    fn account_props(&self, settings: &SettingsSnapshot) -> feature_account::ViewProps {
        let manual = account_binding::manual_endpoints(settings.endpoints.as_ref());
        match &self.wave1.account {
            Some(account) => {
                let route = self.resolve(settings).ok().map(|selection| selection.route_mode);
                account_binding::props(
                    &account.service.snapshot(),
                    account.edition,
                    route,
                    account.pending_nonce.as_deref(),
                    manual,
                )
            }
            None => account_binding::props(
                &AccountSnapshot::signed_out(self.wave1.published_epoch),
                AccountEditionChoice::default(),
                None,
                None,
                manual,
            ),
        }
    }

    fn resolve(&self, settings: &SettingsSnapshot) -> Result<RouteSelection, HostError> {
        let account = self.wave1.account.as_ref().ok_or(HostError::AccountUnavailable)?;
        let manual = settings.endpoints.clone().unwrap_or_default();
        Ok(account.service.resolve_endpoints(&account.process, &manual)?)
    }

    fn page(&self, window: WindowId, settings: &SettingsSnapshot) -> Option<Node> {
        let state = self.windows.get(&window)?;
        Some(match state.summary.surface {
            Surface::Conversation => feature_conversation::view(&self.conversation_props(window, state)),
            Surface::Models => {
                let picker = state.summary.picker_open.then(|| self.picker_props(state));
                feature_models::view_with_picker(&self.models_props(window, state, settings), picker.as_ref())
            }
            Surface::Workspace => feature_workspace::view_page(&self.workspace_page_props(window, state)),
            Surface::Customization => feature_customization::view(&self.customization_props(window, state)),
            Surface::Automations => feature_automation::view(&self.automation_props(state)),
            Surface::Settings => feature_settings::view_full(&self.settings_props(state, settings)),
            Surface::Account => feature_account::view(&self.account_props(settings)),
        })
    }

    /// Tells every subscriber about the account domain's current state: the models domain its
    /// facts and, when the epoch advanced, the web surfaces and the egress fence.
    fn publish_account(&mut self) {
        let Some(account) = &self.wave1.account else { return };
        let snapshot = account.service.snapshot();
        let facts = account_binding::facts(&snapshot);
        // Facts of the account domain's current epoch are never older than the models domain's.
        self.models.apply(ModelsCommand::AccountFactsArrived(facts)).ok();
        if snapshot.epoch != self.wave1.published_epoch {
            let wiped = self
                .wave1
                .web_surfaces
                .as_ref()
                .map(|sink| sink.account_epoch_changed(snapshot.epoch))
                .unwrap_or_default();
            let fence = ProxyFence { account_epoch: snapshot.epoch, engine_generation: self.wave1.engine_generation };
            let revoked_tunnels = self.wave1.egress.as_ref().map_or(0, |egress| egress.advance_fence(fence).len());
            self.wave1.published_epoch = snapshot.epoch;
            let models_epoch = self.models.snapshot().account_epoch;
            let fence = self.fence();
            let withdrawn_approvals = self.wave2.approvals_view.pending.len();
            self.advance_approval_fence(fence);
            // An upload consent belongs to the account that gave it.
            self.wave2.cloud.consents.retain_epoch(snapshot.epoch);
            let frozen_before = self.cloud_frozen();
            if let Ok(service) = self.wave2.cloud.service.as_mut() {
                let epoch = CurrentEpoch(snapshot.epoch);
                let ctx = codepuppy_cloud::CloudContext {
                    transport: &NoCloud,
                    storage: self.wave2.cloud.storage.as_ref(),
                    ids: self.ids.as_ref(),
                    clock: self.clock.as_ref(),
                    account: &epoch,
                };
                // Fencing only freezes runs of other accounts; it sends nothing.
                service.apply(codepuppy_cloud::Command::AccountChanged(snapshot.epoch), &ctx).ok();
            }
            let frozen_cloud_runs = self.cloud_frozen().saturating_sub(frozen_before);
            let changed = codepuppy_preview::Command::FenceChanged {
                account_epoch: snapshot.epoch,
                engine_generation: self.wave1.engine_generation,
            };
            let preview_effects = self.preview(changed).map(|outcome| outcome.effects).unwrap_or_default();
            self.wave1.epoch_log.push(EpochPropagation {
                epoch: snapshot.epoch,
                models_epoch,
                wiped,
                revoked_tunnels,
                withdrawn_approvals,
                frozen_cloud_runs,
                preview_effects,
            });
        }
        self.sync_custom_credentials();
        self.generation += 1;
    }

    /// A new engine generation started: requests, previews and tunnels of the earlier one can no
    /// longer be decided or served, exactly as when the account changes.
    fn advance_engine_generation(&mut self, generation: EngineGeneration) {
        if generation == self.wave1.engine_generation {
            return;
        }
        self.wave1.engine_generation = generation;
        let account_epoch = self.wave1.published_epoch;
        let proxy = ProxyFence { account_epoch, engine_generation: generation };
        if let Some(egress) = self.wave1.egress.as_ref() {
            egress.advance_fence(proxy);
        }
        let fence = self.fence();
        self.advance_approval_fence(fence);
        let changed = codepuppy_preview::Command::FenceChanged { account_epoch, engine_generation: generation };
        self.preview(changed).ok();
    }

    /// Reads the custom endpoint document into the models domain. A missing document leaves the
    /// engine's registrations in charge; a document that cannot be read or admitted is reported and
    /// left as it is (see [`CustomListState`]).
    fn load_custom_providers(&mut self) {
        let keyed = self.keyed_providers();
        self.wave2.custom_list = match self.wave2.custom_providers.read_document() {
            Ok(None) => CustomListState::NotStored,
            Ok(Some(document)) => match models_binding::custom_list_of(&document, &keyed) {
                Ok(list) => {
                    // A validated list always replaces the stored one.
                    self.models.apply(ModelsCommand::CustomProvidersChanged(list)).ok();
                    CustomListState::Loaded
                }
                Err(_) => CustomListState::StoredUnread,
            },
            Err(CustomProvidersDocumentError::Invalid(_)) => CustomListState::StoredUnread,
            Err(CustomProvidersDocumentError::Storage(_)) => CustomListState::Unreadable,
        };
    }

    fn cloud_frozen(&self) -> usize {
        self.wave2
            .cloud
            .service
            .as_ref()
            .map_or(0, |service| service.runs().iter().filter(|run| run.is_frozen()).count())
    }

    /// Asks for a fresh read of the memory for every window (or only `only`); the windows take it
    /// when it arrives.
    fn observe_memory(&mut self, only: Option<WindowId>) {
        self.submit_memory(MemoryPurpose::Observe(only), MemoryRequest::Read);
    }

    /// Opens the page a delivered link asks for in `window`, with what it names selected: the chat's
    /// directory, session and prompt, the Customization Center's channel and package, the automation
    /// or the settings section.
    fn land(&mut self, window: WindowId, route: DeepLinkRoute) -> LinkOutcome {
        let Some((surface, section)) = workspace_binding::landing(&route) else {
            return LinkOutcome::NotConnected(window);
        };
        match &route {
            DeepLinkRoute::OpenChat { directory, session_id, prompt } => {
                if !self.open_chat(window, directory.as_deref(), session_id.clone()) {
                    return LinkOutcome::Refused(window);
                }
                if let (Some(prompt), Some(key)) = (prompt, self.draft_key(window)) {
                    // A refused edit leaves the draft as it was; the page still opens.
                    models_binding::append_draft(&mut self.session, &key, prompt).ok();
                }
            }
            DeepLinkRoute::OpenExtensions { tab, package_id } => {
                let project = self.chat_project(window).map(|(project, ..)| project);
                // A package the ledger does not hold opens the channel with nothing selected.
                let selected = package_id.as_ref().and_then(|id| {
                    let installed = self.wave2.extensions.installed().unwrap_or_default();
                    let matching: Vec<_> = installed.into_iter().filter(|package| &package.key.id == id).collect();
                    let preferred = matching.iter().find(|package| match &package.key.scope {
                        codepuppy_contracts::entities::InstallScope::Project { project_id } => {
                            project.as_ref() == Some(project_id)
                        }
                        codepuppy_contracts::entities::InstallScope::Global => true,
                    });
                    preferred.or(matching.first()).map(|package| feature_customization::ItemRef {
                        id: package.key.id.clone(),
                        scope: package.key.scope.clone(),
                    })
                });
                if let Some(state) = self.windows.get_mut(&window) {
                    if let Some(tab) = tab {
                        state.wave2.customization.channel = workspace_binding::extension_channel(*tab);
                    }
                    state.wave2.customization.selected = selected;
                }
            }
            DeepLinkRoute::OpenAutomations { automation_id } => {
                if let Some(state) = self.windows.get_mut(&window)
                    && automation_id.is_some()
                {
                    state.wave2.automation.clone_from(automation_id);
                }
            }
            DeepLinkRoute::OpenSettings { .. } | DeepLinkRoute::AuthCallback { .. } => {}
        }
        self.switch_surface(window, surface);
        if let Some(state) = self.windows.get_mut(&window)
            && let Some(section) = section
        {
            state.section = section;
        }
        // A link to the memory section shows the memory as it is now, like a press on its tab.
        if section == Some(SettingsSectionTab::Memory) {
            self.observe_memory(Some(window));
        }
        self.generation += 1;
        LinkOutcome::Delivered(window)
    }

    /// Switches `window` to the chat of a link: the workspace of `directory` (the window's own
    /// when absent) and the session `session` (`None` is the new-chat slot). A directory that is
    /// not a canonical absolute path changes nothing. Leaving a workspace detaches the window from
    /// it; the drafts it left behind stay with their own keys.
    fn open_chat(&mut self, window: WindowId, directory: Option<&str>, session: Option<SessionId>) -> bool {
        let Some(current) = self.windows.get(&window).map(|state| state.chat.clone()) else { return false };
        let (workspace, directory) = match (directory, &current) {
            (Some(raw), _) => {
                let Ok(canonical) = CanonicalDirectory::new(raw) else { return false };
                match self.attach(canonical.as_str(), window) {
                    Some(target) => target,
                    None => return false,
                }
            }
            (None, Some(chat)) => (chat.workspace.clone(), chat.directory.clone()),
            (None, None) => return false,
        };
        if let Some(previous) = current.filter(|chat| chat.workspace != workspace) {
            // Leaving a workspace the window was attached to cannot fail for an attached window.
            self.workspaces.handle(WorkspaceCommand::Detach { workspace: previous.workspace, window }).ok();
            self.sync_roots();
        }
        if let Some(state) = self.windows.get_mut(&window) {
            state.chat = Some(ChatSlot { workspace, directory, session });
        }
        true
    }

    /// The account epoch `window` showed, or the current one before its first frame.
    fn shown_epoch(&self, window: WindowId) -> AccountEpoch {
        let current =
            self.wave1.account.as_ref().map_or(self.wave1.published_epoch, |account| account.service.snapshot().epoch);
        self.windows
            .get(&window)
            .and_then(|state| state.presented.as_ref())
            .map_or(current, |presented| presented.account_epoch)
    }

    fn models_props(
        &self,
        window: WindowId,
        state: &WindowState,
        settings: &SettingsSnapshot,
    ) -> feature_models::ViewProps {
        let models = self.models.snapshot();
        let key = self.draft_key(window);
        // A blocked-send notice is shown only while the models domain still blocks for it.
        let transient = state.transient.filter(|notice| match notice {
            SendNotice::Blocked(reason) => models.send_block == Some(*reason),
            _ => true,
        });
        models_binding::props(
            models,
            self.session.snapshot(),
            key.as_ref(),
            followup(settings),
            state.summary.picker_open,
            state.preedit.clone(),
            transient,
        )
    }
}

fn ui_value(settings: &SettingsSnapshot) -> CodePuppySettings {
    settings.ui.as_ref().map_or_else(CodePuppySettings::default, |ui| ui.value.clone())
}

fn followup(settings: &SettingsSnapshot) -> PromptDelivery {
    ui_value(settings).general.followup
}

/// The desktop host of one channel data root. Cloning shares the same services.
#[derive(Clone)]
pub struct DesktopHost {
    core: Rc<RefCell<HostCore>>,
}

impl DesktopHost {
    /// Builds the services from `parts` and reads the settings document and engine facts once. A
    /// stored sign-in is restored before the first frame. Only [`crate::Composition::desktop_host`]
    /// calls it, so every host keeps its data where its data root says.
    pub(crate) fn assemble(parts: HostParts, config: HostConfig) -> DesktopHost {
        let HostParts {
            settings,
            registration,
            prompts,
            clock,
            ids,
            credentials,
            restored,
            unreadable_credentials,
            tier,
            process_endpoints,
            gateway,
            secrets,
            memory,
            app_state,
            wiper,
            web_surfaces,
            egress,
            engine_generation,
            engine_control,
            approvals,
            automation_engine,
            cloud_transport,
            preview_authority,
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
            local_reads,
        } = parts;
        let registration: Arc<dyn RegistrationSource> = Arc::from(registration);
        let timeline = StartupTimeline::start(clock.monotonic());
        let settings = Arc::new(DesktopSettings::new(SettingsPortsBox::new(settings)));
        // A failed read leaves the document unread; the settings page says so.
        settings.reload().ok();
        let HostConfig { workspace: default_directory, account, catalog, locale } = config;
        let configured_epoch = account.epoch;
        let restoring = restored.auth.is_some();
        let pending_nonce = restored.pending_sign_in.as_ref().map(|pending| pending.state_nonce.clone());
        // The persisted identity is restored first: every service below starts at the account epoch
        // it settles on, so nothing is built for an account that is already gone.
        let mut boot_epoch = configured_epoch;
        let account_host = HostEnvironment::registry().map(|registry| {
            let service = AccountService::new(
                credentials,
                Box::new(SharedClock(Arc::clone(&clock))),
                registry,
                tier,
                configured_epoch,
            );
            let snapshot = service.restore_signed_in(restored);
            boot_epoch = snapshot.epoch;
            AccountHost {
                service: Arc::new(service),
                gateway,
                secrets,
                process: process_endpoints,
                edition: snapshot.edition.map_or_else(AccountEditionChoice::default, account_binding::choice_of),
                pending_nonce: pending_nonce.filter(|_| snapshot.sign_in_pending),
                unreadable: unreadable_credentials,
            }
        });
        let start_epoch = boot_epoch;
        let mut models = ModelsService::new(Box::new(SharedRegistration(Arc::clone(&registration))), start_epoch);
        // Facts of an earlier epoch than the restored one are refused; the restored account's
        // facts follow when the account is published.
        models.apply(ModelsCommand::AccountFactsArrived(account.clone())).ok();
        models.apply(ModelsCommand::CatalogChanged(catalog.clone())).ok();
        // A catalog failure leaves the facts unknown, which the snapshot already says.
        models.refresh().ok();
        let writer = SettingsWriter::start(Arc::clone(&settings));
        let memory: Arc<DesktopMemory> =
            Arc::new(DesktopMemory::new(MemoryPortsBox(memory), SharedClock(Arc::clone(&clock))));
        let wave1 = Wave1 {
            account: account_host,
            memory: MemoryWorker::start(memory),
            memory_scope: MemoryScope::UserPrivate,
            app_state,
            wiper,
            deep_links: DeepLinkQueue::default(),
            clear: DataClearCoordinator::default(),
            web_surfaces,
            egress,
            engine_generation,
            published_epoch: start_epoch,
            epoch_log: Vec::new(),
        };
        // Every ledger starts here, before the first frame: interrupted extension transactions are
        // rolled back and committed ones republished; unfinished automation and cloud runs are
        // reconciled read-only, never resent.
        let extensions = ExtensionsHost::open(packages, runtime_snapshot.clone(), engine_generation, clock.as_ref());
        let automations = AutomationHost::open(automations, automation_engine, ids.as_ref(), clock.as_ref());
        let automation_view = automations.view();
        let mut cloud = CloudHost {
            service: codepuppy_cloud::CloudJobService::load(cloud_state.as_ref()),
            storage: cloud_state,
            transport: cloud_transport,
            limits: codepuppy_cloud::CheckedLimits::locked(),
            consents: codepuppy_cloud::UploadConsentLedger::new(),
            recovery: None,
        };
        if let Some(transport) = cloud.transport.clone() {
            let epoch = CurrentEpoch(start_epoch);
            let ctx = codepuppy_cloud::CloudContext {
                transport: transport.as_ref(),
                storage: cloud.storage.as_ref(),
                ids: ids.as_ref(),
                clock: clock.as_ref(),
                account: &epoch,
            };
            if let Ok(service) = cloud.service.as_mut() {
                cloud.recovery = Some(service.recover_on_startup(&ctx));
            }
        }
        let start_fence = EpochFence { account_epoch: start_epoch, engine_generation, workspace_id: None };
        let desk = ApprovalDesk::new(start_fence, Some(approval_journal.clone()));
        let approvals_view = ApprovalsView::of(&desk);
        let wave2 = Wave2 {
            approvals: Arc::new(Mutex::new(desk)),
            approvals_view,
            approval_journal,
            replies: approvals,
            policy,
            protected,
            roots,
            engine_control,
            controls: Vec::new(),
            extensions,
            packages_source,
            runtime_snapshot,
            automations: Arc::new(Mutex::new(automations)),
            automation_view,
            cloud,
            preview: codepuppy_preview::PreviewService::new(start_epoch, engine_generation),
            preview_authority,
            preview_effects: Vec::new(),
            workspace_facts: BTreeMap::new(),
            running_terminals: BTreeSet::new(),
            local_reads,
            custom_providers,
            custom_list: CustomListState::NotStored,
            custom_pending: None,
            custom_seq: 0,
            custom_error: None,
        };
        let mut core = HostCore {
            settings,
            writer,
            models,
            session: SessionService::new(),
            prompts,
            clock,
            ids,
            workspaces: WorkspaceService::new(LexicalWorkspaces, IdentityOptions::default()),
            default_directory,
            locale,
            windows: BTreeMap::new(),
            timeline,
            published_preference: None,
            generation: 0,
            wave1,
            wave2,
            worker: HostWorker::start("codepuppy-host-worker"),
            registration,
            catalog,
            start_account: account,
            trusted: None,
        };
        core.load_custom_providers();
        let snapshot = core.settings.shared_snapshot();
        core.sync_preference(&snapshot);
        // A restored sign-in is the account's current state: every subscriber hears it before the
        // first frame. Without one, the configured start facts stay as they are.
        if restoring {
            core.publish_account();
        }
        DesktopHost { core: Rc::new(RefCell::new(core)) }
    }

    /// Opens a window on `surface` in the host's locale and the system theme.
    pub fn open_window(&self, surface: Surface) -> WindowShell {
        let locale = self.core.borrow().locale;
        self.open_window_with(surface, locale, ThemeChoice::System)
    }

    pub fn open_window_with(&self, surface: Surface, locale: Locale, theme: ThemeChoice) -> WindowShell {
        let mut core = self.core.borrow_mut();
        let window = core.ids.mint_window_id();
        let summary = WindowSummary { surface, theme, locale, picker_open: false };
        let default_directory = core.default_directory.as_str().to_owned();
        let chat = core.attach(&default_directory, window).map(|(workspace, directory)| ChatSlot {
            workspace,
            directory,
            session: None,
        });
        core.windows.insert(
            window,
            WindowState {
                summary,
                section: SettingsSectionTab::default(),
                memory: WindowMemory::default(),
                chat,
                text_drafts: BTreeMap::new(),
                composing: None,
                links_ready: false,
                transient: None,
                settings_error: None,
                preedit: None,
                presented: None,
                rendered_generation: 0,
                wave2: WindowWave2::default(),
                approval_outcome: None,
                job_error: None,
            },
        );
        core.generation += 1;
        core.observe_memory(Some(window));
        let workspace =
            core.windows.get(&window).and_then(|state| state.chat.as_ref()).map(|chat| chat.workspace.clone());
        // A window's preview pane follows the workspace its chat is in; reads it was not authorised
        // for are refused by the preview domain itself.
        core.preview(codepuppy_preview::Command::WorkspaceChanged { window, workspace }).ok();
        core.preview(codepuppy_preview::Command::SetMode { window, mode: surface.mode(), focus: None }).ok();
        WindowShell { host: self.clone(), window }
    }

    /// Closes `window`: it detaches from its workspace and every draft it composed is discarded.
    pub fn close_window(&self, window: WindowId) {
        let mut core = self.core.borrow_mut();
        core.windows.remove(&window);
        core.wave1.deep_links.window_gone(window);
        // The window's native view and reads go with it.
        core.preview(codepuppy_preview::Command::CloseWindow { window }).ok();
        // Detaching a closed window from every workspace cannot fail.
        core.workspaces.handle(WorkspaceCommand::CloseWindow { window }).ok();
        core.sync_roots();
        let keys: Vec<DraftKey> =
            core.session.snapshot().drafts.keys().filter(|key| key.window == window).cloned().collect();
        for key in keys {
            // Discarding a draft cannot fail.
            core.session.apply(codepuppy_session::Command::DiscardDraft { key }).ok();
        }
        core.generation += 1;
    }

    /// The chat `window` composes in.
    pub fn chat(&self, window: WindowId) -> Option<ChatSlot> {
        self.core.borrow().windows.get(&window).and_then(|state| state.chat.clone())
    }

    /// The open workspaces and the windows attached to each.
    pub fn workspaces_snapshot(&self) -> WorkspaceSnapshot {
        self.core.borrow().workspaces.snapshot()
    }

    /// The settings queue, for background requesters (updater, desktop server/WSL/window).
    pub fn settings_service(&self) -> Arc<DesktopSettings> {
        Arc::clone(&self.core.borrow().settings)
    }

    pub fn settings_snapshot(&self) -> SettingsSnapshot {
        self.core.borrow().settings.snapshot()
    }

    pub fn models_snapshot(&self) -> ModelsSnapshot {
        self.core.borrow().models.snapshot().clone()
    }

    pub fn session_snapshot(&self) -> SessionSnapshot {
        self.core.borrow().session.snapshot().clone()
    }

    /// The status bar summary: a second read-only consumer of both projections.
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

    pub fn window(&self, window: WindowId) -> Option<WindowSummary> {
        self.core.borrow().windows.get(&window).map(|state| state.summary)
    }

    /// What `window` showed in its last frame.
    pub fn presented(&self, window: WindowId) -> Option<Presented> {
        self.core.borrow().windows.get(&window).and_then(|state| state.presented.clone())
    }

    /// The page tree `window` would render now.
    pub fn page(&self, window: WindowId) -> Option<Node> {
        let core = self.core.borrow();
        let settings = core.settings.shared_snapshot();
        core.page(window, &settings)
    }

    /// Whether `window` has not yet shown the current state of the services.
    pub fn is_stale(&self, window: WindowId) -> bool {
        let core = self.core.borrow();
        let Some(state) = core.windows.get(&window) else { return false };
        let published = core.settings.shared_snapshot();
        let shown = state.presented.as_ref().map(|presented| &presented.settings);
        state.rendered_generation != core.generation || shown != Some(&published.ui)
    }

    /// Re-reads the settings document (after a background requester committed) and republishes.
    pub fn reload_settings(&self) -> Result<SettingsSnapshot, SettingsError> {
        let mut core = self.core.borrow_mut();
        let snapshot = core.settings.reload()?;
        core.sync_preference(&snapshot);
        core.generation += 1;
        Ok(snapshot)
    }

    /// Re-reads the engine registration facts from the current source.
    pub fn refresh_models(&self) -> Result<ModelsSnapshot, ModelsError> {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        core.models.refresh().cloned()
    }

    /// Account facts published by the account domain (sign-in, sign-out, credit change). Facts
    /// of an older epoch are refused by the models domain.
    pub fn account_facts_arrived(&self, facts: AccountFacts) -> Result<ModelsSnapshot, ModelsError> {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        core.models.apply(ModelsCommand::AccountFactsArrived(facts)).cloned()
    }

    /// Swaps the registration source (replay or file) and reads it.
    pub fn replace_registration(&self, source: Box<dyn RegistrationSource>) -> Result<ModelsSnapshot, ModelsError> {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        let source: Arc<dyn RegistrationSource> = Arc::from(source);
        core.registration = Arc::clone(&source);
        core.models.replace_source(Box::new(SharedRegistration(source))).cloned()
    }

    /// Selects the surface whose navigation tab is `key`.
    pub fn select_tab(&self, window: WindowId, key: &str) {
        if let Some(surface) = Surface::from_tab_key(key) {
            self.set_surface(window, surface);
        }
    }

    pub fn set_surface(&self, window: WindowId, surface: Surface) {
        self.core.borrow_mut().switch_surface(window, surface);
    }

    /// Runs a closed command in `window`.
    pub fn run_command(&self, window: WindowId, command: Command) -> Result<(), HostError> {
        match command {
            Command::SurfaceConversation => self.set_surface(window, Surface::Conversation),
            Command::SurfaceModels => self.set_surface(window, Surface::Models),
            Command::SurfaceSettings => self.set_surface(window, Surface::Settings),
            Command::SurfaceCustomization => self.set_surface(window, Surface::Customization),
            Command::SurfaceAutomations => self.set_surface(window, Surface::Automations),
            Command::ConversationStop => return self.conversation_action(window, ConversationAction::Stop),
            Command::ApprovalAllowOnce => {
                return self.conversation_action(window, ConversationAction::AnswerApproval(ApprovalAnswer::AllowOnce));
            }
            Command::ApprovalAllowAlways => {
                return self
                    .conversation_action(window, ConversationAction::AnswerApproval(ApprovalAnswer::AllowAlways));
            }
            Command::ApprovalDeny => {
                return self.conversation_action(window, ConversationAction::AnswerApproval(ApprovalAnswer::Deny));
            }
            Command::AutomationRunNow => {
                let selected = {
                    let core = self.core.borrow();
                    let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
                    core.automation_props(state).selected
                };
                let id = selected.ok_or(HostError::NotConnected(command))?;
                return self.automation_action(window, AutomationAction::RunNow(id));
            }
            Command::ModelsCustomAdd => return self.picker_action(window, PickerAction::AddCustomProvider),
            Command::ThemeToggle => {
                let mut core = self.core.borrow_mut();
                let state = core.windows.get_mut(&window).ok_or(HostError::UnknownWindow)?;
                let system_dark = state.presented.as_ref().is_some_and(|presented| presented.system_dark);
                state.summary.theme = state.summary.theme.toggled(system_dark);
                core.generation += 1;
            }
            Command::ModelPickerToggle => return self.models_action(window, ModelsAction::TogglePicker),
            Command::ConversationSend => return self.models_action(window, ModelsAction::Send),
            Command::ConversationSendQueue => {
                return self.models_action(window, ModelsAction::SendWith(PromptDelivery::Queue));
            }
            Command::ConversationSendSteer => {
                return self.models_action(window, ModelsAction::SendWith(PromptDelivery::Steer));
            }
            Command::ConversationReconcile => return self.models_action(window, ModelsAction::Reconcile),
            Command::SettingsRepair => self.settings_action(window, SettingsAction::Repair)?,
            Command::SurfaceAccount => self.set_surface(window, Surface::Account),
            Command::SurfaceWorkspace => self.set_surface(window, Surface::Workspace),
            Command::AccountSignIn => {
                let edition = self.core.borrow().wave1.account.as_ref().map(|account| account.edition);
                let edition = edition.ok_or(HostError::AccountUnavailable)?;
                return self.account_action(window, AccountAction::SignIn(edition));
            }
            Command::AccountSignOut => {
                // The window signs out the account it showed; a window still showing an earlier
                // account signs out nothing.
                let epoch = {
                    let core = self.core.borrow();
                    if core.wave1.account.is_none() {
                        return Err(HostError::AccountUnavailable);
                    }
                    core.shown_epoch(window)
                };
                return self.account_action(window, AccountAction::SignOut { epoch });
            }
            // These domains are not connected in this build: the command is refused by name and
            // nothing changes.
            Command::WorkspaceChoose | Command::ApprovalDismiss | Command::CustomizationRefresh => {
                return Err(HostError::NotConnected(command));
            }
        }
        Ok(())
    }

    /// The account domain's published snapshot; `None` when this build has no account domain.
    pub fn account_snapshot(&self) -> Option<AccountSnapshot> {
        self.core.borrow().wave1.account.as_ref().map(|account| account.service.snapshot())
    }

    /// The account domain itself, for adapters that lease credentials and report expiries from
    /// other threads (renewal coalescing is the domain's).
    pub fn account_service(&self) -> Option<Arc<AccountService>> {
        self.core.borrow().wave1.account.as_ref().map(|account| Arc::clone(&account.service))
    }

    /// Credential files that existed at start but could not be read; left as they are.
    pub fn unreadable_credentials(&self) -> Vec<LayoutKey> {
        self.core.borrow().wave1.account.as_ref().map(|account| account.unreadable.clone()).unwrap_or_default()
    }

    /// Re-publishes the account domain's state after an adapter changed it (a renewal settled,
    /// a status arrived). Subscribers hear an epoch change exactly once.
    pub fn account_changed(&self) {
        self.core.borrow_mut().publish_account();
    }

    /// Every account epoch change the host propagated, oldest first.
    pub fn epoch_log(&self) -> Vec<EpochPropagation> {
        self.core.borrow().wave1.epoch_log.clone()
    }

    /// Resolves the routed endpoints now: process pins, then the settings document's manual pins,
    /// then the last login discovery, then the locked registry.
    pub fn resolve_endpoints(&self) -> Result<RouteSelection, HostError> {
        let core = self.core.borrow();
        let settings = core.settings.shared_snapshot();
        core.resolve(&settings)
    }

    /// A press on the account page. The press carries the account epoch the window showed, not
    /// the current one: a window still drawn for an earlier account cannot sign out or switch the
    /// account that replaced it.
    pub fn account_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let action = {
            let core = self.core.borrow();
            if !core.windows.contains_key(&window) {
                return Err(HostError::UnknownWindow);
            }
            let settings = core.settings.shared_snapshot();
            let shown = core.shown_epoch(window);
            feature_account::intent_action(&core.account_props(&settings), intent).map(|action| match action {
                AccountAction::SignOut { .. } => AccountAction::SignOut { epoch: shown },
                AccountAction::SwitchAccount { .. } => AccountAction::SwitchAccount { epoch: shown },
                AccountAction::Reauthenticate { .. } => AccountAction::Reauthenticate { epoch: shown },
                other => other,
            })
        };
        match action {
            Some(action) => self.account_action(window, action),
            None => Ok(()),
        }
    }

    /// Forwards an account page action to the account domain. A press carrying an earlier
    /// account epoch is dropped: it belongs to an account that is gone.
    pub fn account_action(&self, window: WindowId, action: AccountAction) -> Result<(), HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        if !core.windows.contains_key(&window) {
            return Err(HostError::UnknownWindow);
        }
        core.mark(StartupMilestone::InputReady);
        let account = core.wave1.account.as_mut().ok_or(HostError::AccountUnavailable)?;
        let epoch = account.service.snapshot().epoch;
        let edition = match action {
            AccountAction::ChooseEdition(edition) => {
                account.edition = edition;
                core.generation += 1;
                return Ok(());
            }
            AccountAction::CancelSignIn => {
                // Removing the stored challenge is best effort; the in-memory one is gone.
                let _ = account.service.cancel_pkce_sign_in();
                account.pending_nonce = None;
                core.generation += 1;
                return Ok(());
            }
            AccountAction::SignOut { epoch: shown } => {
                if shown == epoch {
                    // The tokens are gone in memory even when the file could not be removed.
                    let _ = account.service.sign_out();
                    account.pending_nonce = None;
                    core.publish_account();
                }
                return Ok(());
            }
            AccountAction::SignIn(edition) => edition,
            AccountAction::SwitchAccount { epoch: shown } | AccountAction::Reauthenticate { epoch: shown } => {
                if shown != epoch {
                    return Ok(());
                }
                account.edition
            }
        };
        let mut verifier = [0u8; VERIFIER_BYTES];
        let mut nonce = [0u8; NONCE_BYTES];
        account.secrets.fill(&mut verifier).map_err(|_| HostError::RandomSource)?;
        account.secrets.fill(&mut nonce).map_err(|_| HostError::RandomSource)?;
        let verifier = account_binding::base64url(&verifier);
        let nonce = account_binding::base64url(&nonce);
        let challenge = account_binding::code_challenge(&verifier);
        account.service.begin_pkce_sign_in(nonce.clone(), Redacted::new(verifier), PKCE_LIFETIME_MS)?;
        if let Err(error) = account.gateway.open_authorize(account_binding::edition_of(edition), &nonce, &challenge) {
            // Nothing waits for a browser that never opened.
            let _ = account.service.cancel_pkce_sign_in();
            account.pending_nonce = None;
            core.generation += 1;
            return Err(error.into());
        }
        account.edition = edition;
        account.pending_nonce = Some(nonce);
        core.generation += 1;
        Ok(())
    }

    /// Hands a `codepuppy://` link from the operating system (a cold-start argument, a second
    /// instance or open-url) to the host. The sign-in callback goes straight to the account flow;
    /// every other link goes to the newest ready window, or waits for the first one.
    pub fn ingest_deep_link(&self, link: &str) -> Result<LinkOutcome, HostError> {
        let ingested = self.core.borrow_mut().wave1.deep_links.ingest(link)?;
        match ingested {
            Ingested::Queued => Ok(LinkOutcome::Queued),
            Ingested::Deliver { window, route } => Ok(self.core.borrow_mut().land(window, route)),
            Ingested::Auth(route) => self.complete_sign_in(route),
        }
    }

    /// Links waiting for a ready window.
    pub fn pending_deep_links(&self) -> usize {
        self.core.borrow().wave1.deep_links.pending()
    }

    fn complete_sign_in(&self, route: DeepLinkRoute) -> Result<LinkOutcome, HostError> {
        let DeepLinkRoute::AuthCallback { state, code } = route else {
            return Err(HostError::DeepLink(DeepLinkError::UnknownRoute));
        };
        let (service, gateway) = {
            let core = self.core.borrow();
            let account = core.wave1.account.as_ref().ok_or(HostError::AccountUnavailable)?;
            (Arc::clone(&account.service), Arc::clone(&account.gateway))
        };
        let exchange = service.accept_pkce_callback(PkceCallback { state_nonce: state, code })?;
        let mut core = self.core.borrow_mut();
        if let Some(account) = core.wave1.account.as_mut() {
            account.pending_nonce = None;
        }
        core.generation += 1;
        drop(core);
        let grant = gateway.exchange(&exchange)?;
        let applied = service.complete_sign_in(exchange.expected_epoch, grant)?;
        let mut core = self.core.borrow_mut();
        if let Some(account) = core.wave1.account.as_mut()
            && let Some(edition) = applied.snapshot.edition
        {
            account.edition = account_binding::choice_of(edition);
        }
        core.publish_account();
        Ok(LinkOutcome::SignedIn { stored: applied.persisted.is_ok() })
    }

    /// The settings section `window` shows.
    pub fn settings_section(&self, window: WindowId) -> Option<SettingsSectionTab> {
        self.core.borrow().windows.get(&window).map(|state| state.section)
    }

    /// The Customization Center channel `window` shows, with the entry selected in it.
    pub fn customization_choice(
        &self,
        window: WindowId,
    ) -> Option<(feature_customization::CustomizationChannel, Option<feature_customization::ItemRef>)> {
        let core = self.core.borrow();
        let state = core.windows.get(&window)?;
        Some((state.wave2.customization.channel, state.wave2.customization.selected.clone()))
    }

    /// The automation selected on `window`'s automations page.
    pub fn selected_automation(&self, window: WindowId) -> Option<codepuppy_contracts::entities::AutomationId> {
        self.core.borrow().windows.get(&window).and_then(|state| state.wave2.automation.clone())
    }

    /// The window's unsaved memory text, typed by the user.
    pub fn set_memory_draft(&self, window: WindowId, text: &str) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        let state = core.windows.get_mut(&window).ok_or(HostError::UnknownWindow)?;
        if state.memory.base.is_none() {
            return Err(HostError::MemoryUnavailable);
        }
        state.memory.draft = Some(text.to_owned());
        core.generation += 1;
        Ok(())
    }

    /// Re-reads the memory after it changed outside the desktop (the user edited the file). A
    /// window without a draft shows the new text; one with a draft is told it changed.
    pub fn refresh_memory(&self) {
        self.core.borrow_mut().observe_memory(None);
    }

    /// Queues `request` as `window`'s own memory write, guarded by the revision it showed.
    fn write_memory(
        &self,
        window: WindowId,
        request: impl FnOnce(RevisionToken) -> MemoryRequest,
    ) -> Result<(), HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let state = core.windows.get_mut(&window).ok_or(HostError::UnknownWindow)?;
        let revision =
            state.memory.base.as_ref().map(|base| base.revision.clone()).ok_or(HostError::MemoryUnavailable)?;
        let request = request(revision);
        if let MemoryRequest::Edit { text, .. } = &request {
            // The window keeps showing what it saves until the write lands.
            state.memory.draft = Some(text.clone());
        }
        state.memory.writing += 1;
        state.memory.refused = None;
        core.submit_memory(MemoryPurpose::Write(window), request);
        core.generation += 1;
        Ok(())
    }

    /// The last memory write of `window` refused for a reason other than a conflict.
    pub fn memory_refusal(&self, window: WindowId) -> Option<codepuppy_workspace::MemoryError> {
        self.core.borrow().windows.get(&window).and_then(|state| state.memory.refused.clone())
    }

    /// The app-shell state as stored.
    pub fn app_state(&self) -> Result<AppStateDocument, codepuppy_contracts::storage::StorageFailure> {
        self.core.borrow().wave1.app_state.read()
    }

    /// Applies an app-shell state change against what is stored now.
    pub fn apply_app_state(&self, command: AppStateCommand) -> Result<(), HostError> {
        let core = self.core.borrow();
        let store = &core.wave1.app_state;
        let document = store.read().map_err(|failure| HostError::AppState(AppStateWriteError::Read(failure)))?;
        store.apply(app_state_revision(&document), command)?;
        Ok(())
    }

    /// Where the data clear is.
    pub fn clear_phase(&self) -> ClearPhase {
        self.core.borrow().wave1.clear.phase().clone()
    }

    /// Starts a clear of `level`. The host's own background writers (settings and memory) are
    /// drained here; the engine and the package store report for themselves before `deadline_ms`.
    pub fn begin_clear(&self, level: ClearLevel, deadline_ms: u64) -> Result<ClearGeneration, HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let generation = core.wave1.clear.begin(level, core.clock.monotonic(), deadline_ms)?;
        // Every queued settings, memory, policy, approval, automation and endpoint write lands
        // before the writers count as drained.
        let ready = core.writer.finish();
        core.absorb(ready);
        let ready = core.wave1.memory.finish();
        core.absorb_memory(ready);
        core.finish_jobs();
        core.wave1.clear.report_drained(generation, ClearSubsystem::BackgroundWriters, core.clock.monotonic())?;
        core.generation += 1;
        Ok(generation)
    }

    /// A subsystem's quiesce report for `generation`.
    pub fn report_clear(
        &self,
        generation: ClearGeneration,
        subsystem: ClearSubsystem,
        drained: bool,
    ) -> Result<ClearPhase, HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let now = core.clock.monotonic();
        let phase = if drained {
            core.wave1.clear.report_drained(generation, subsystem, now)?.clone()
        } else {
            core.wave1.clear.report_failed(generation, subsystem)?.clone()
        };
        core.generation += 1;
        Ok(phase)
    }

    /// Wipes once every writer drained: the clear refuses before that. A credentials clear drops
    /// every credential in memory and on disk and starts a new account epoch. A data clear also
    /// removes everything inside the data root, and nothing outside it, then shows every window
    /// the first-run state: default settings, no memory, no typed drafts.
    pub fn complete_clear(&self, generation: ClearGeneration) -> Result<ClearPhase, HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let now = core.clock.monotonic();
        core.wave1.clear.check_deadline(now);
        let authorization = core.wave1.clear.authorize_wipe(generation)?;
        let credentials_gone = match &core.wave1.account {
            Some(account) => account.service.forget_all_credentials().persisted.is_ok(),
            None => false,
        };
        if let Some(account) = core.wave1.account.as_mut() {
            account.pending_nonce = None;
        }
        let wiped = match authorization.level() {
            ClearLevel::Credentials => credentials_gone,
            ClearLevel::Data => {
                // Nothing the windows queued since the clear began may land after the wipe.
                let ready = core.writer.finish();
                core.absorb(ready);
                let ready = core.wave1.memory.finish();
                core.absorb_memory(ready);
                core.finish_jobs();
                // The extensions ledger is a database the host holds open: it is closed before the
                // wipe, so nothing of it survives or is written back, and opened clean after.
                core.wave2.extensions = core.open_extensions(core.wave2.packages_source.unopened());
                let removed = core.wave1.wiper.wipe(&authorization).is_ok();
                core.reset_after_data_clear();
                removed
            }
        };
        let phase = core.wave1.clear.finish(authorization, wiped)?.clone();
        core.publish_account();
        Ok(phase)
    }

    /// A press on the models page: the open picker's controls first, then the page's own.
    pub fn models_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let (picker, action) = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            let picker = state
                .summary
                .picker_open
                .then(|| feature_models::picker_intent_action(&core.picker_props(state), intent))
                .flatten();
            let settings = core.settings.shared_snapshot();
            (picker, feature_models::intent_action(&core.models_props(window, state, &settings), intent))
        };
        match (picker, action) {
            (Some(picker), _) => self.picker_action(window, picker),
            (None, Some(action)) => self.models_action(window, action),
            (None, None) => Ok(()),
        }
    }

    /// Forwards a model picker action to the models domain; the search text stays in the window.
    pub fn picker_action(&self, window: WindowId, action: PickerAction) -> Result<(), HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let state = core.windows.get_mut(&window).ok_or(HostError::UnknownWindow)?;
        core.generation += 1;
        match action {
            PickerAction::SetSearchQuery(query) => state.wave2.picker_query = query,
            PickerAction::Select(model) => {
                state.summary.picker_open = false;
                // Selecting only replaces the explicit choice; it cannot fail.
                core.models.apply(ModelsCommand::Select(model)).ok();
            }
            PickerAction::SelectVariant(variant) => {
                core.models.apply(ModelsCommand::SelectVariant(variant)).ok();
            }
            PickerAction::ToggleCustomProvider { provider_id, enabled } => core.toggle_custom(provider_id, enabled)?,
            // The removal is saved on the background worker; the models list follows the saved file.
            PickerAction::RemoveCustomProvider(provider_id) => {
                core.submit_custom_edit(Some(window), CustomProviderEdit::Remove(provider_id))?;
            }
            // Adding an endpoint needs its editor, which no page offers in this build.
            PickerAction::AddCustomProvider => return Err(HostError::NotConnected(Command::ModelsCustomAdd)),
        }
        Ok(())
    }

    /// Adds, replaces, removes or switches a custom endpoint and waits until the endpoint document
    /// is saved: the models domain only takes a list that is on disk. A refused edit writes nothing.
    pub fn edit_custom_providers(&self, edit: CustomProviderEdit) -> Result<ModelsSnapshot, HostError> {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        match edit {
            CustomProviderEdit::SetEnabled { provider_id, enabled } => core.toggle_custom(provider_id, enabled)?,
            CustomProviderEdit::SetCredential { .. } => {
                // A key flag follows the BYOK key table; it is never edited by hand.
                return Err(HostError::Models(ModelsError::CustomProvider(
                    codepuppy_models::custom_providers::CustomProviderError::NotLoaded,
                )));
            }
            edit => {
                core.submit_custom_edit(None, edit)?;
                core.finish_jobs();
                if let Some(error) = core.wave2.custom_error.clone() {
                    return Err(error);
                }
            }
        }
        Ok(core.models.snapshot().clone())
    }

    /// Why the last custom endpoint save failed, if it did.
    pub fn custom_providers_error(&self) -> Option<HostError> {
        self.core.borrow().wave2.custom_error.clone()
    }

    /// A press on the conversation page.
    pub fn conversation_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let (scroll, action) = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            let props = core.conversation_props(window, state);
            let scroll = feature_conversation::scroll_intent(&props, intent);
            (scroll, feature_conversation::intent_action(&props, intent))
        };
        if let Some(scroll) = scroll {
            return self.scroll_conversation(window, scroll);
        }
        match action {
            Some(action) => self.conversation_action(window, action),
            None => Ok(()),
        }
    }

    /// Moves `window`'s view of its chat's history. The position is kept for this window and
    /// session, so it outlives a switch to another page; [`TimelineScroll::Latest`] follows new
    /// messages again.
    pub fn scroll_conversation(&self, window: WindowId, scroll: TimelineScroll) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        let session = core.chat_session(window).ok_or(HostError::NoChatSession)?;
        let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
        let page = core.conversation_props(window, state).scrolled(scroll);
        let anchor = conversation_binding::session_anchor(core.session.snapshot(), &session, page);
        let viewport = ViewportKey { window, session };
        core.session.apply(codepuppy_session::Command::SetScrollAnchor { viewport, anchor })?;
        core.generation += 1;
        Ok(())
    }

    /// Forwards a conversation page action. Drafts and sends go the same way as on the models
    /// page; stop and steer go through the session domain, whose effects reach the engine.
    pub fn conversation_action(&self, window: WindowId, action: ConversationAction) -> Result<(), HostError> {
        let models_action = match action {
            ConversationAction::EditDraft(text) => {
                let mut core = self.core.borrow_mut();
                let key = core.draft_key(window).ok_or(HostError::NoWorkspace)?;
                core.generation += 1;
                core.session.apply(codepuppy_session::Command::EditDraft { key, text })?;
                return Ok(());
            }
            ConversationAction::Send => ModelsAction::Send,
            ConversationAction::SendWith(delivery) => ModelsAction::SendWith(delivery),
            ConversationAction::ReconcileNow => ModelsAction::Reconcile,
            ConversationAction::Stop => {
                let mut core = self.core.borrow_mut();
                let session = core.chat_session(window).ok_or(HostError::NoChatSession)?;
                if core.wave2.engine_control.is_none() {
                    return Err(ControlFailure::EngineOffline.into());
                }
                core.mark(StartupMilestone::InputReady);
                core.generation += 1;
                core.session.apply(codepuppy_session::Command::RequestStop { session })?;
                core.drain_session_effects();
                return Ok(());
            }
            ConversationAction::SteerQueued(item) => {
                let mut core = self.core.borrow_mut();
                let session = core.chat_session(window).ok_or(HostError::NoChatSession)?;
                if core.wave2.engine_control.is_none() {
                    return Err(ControlFailure::EngineOffline.into());
                }
                core.generation += 1;
                core.session.apply(codepuppy_session::Command::RequestSteer { session, item })?;
                core.drain_session_effects();
                return Ok(());
            }
            ConversationAction::CancelQueued(item) => {
                // The engine owns the queue; its inbox event takes the item off the timeline.
                let mut core = self.core.borrow_mut();
                let session = core.chat_session(window).ok_or(HostError::NoChatSession)?;
                core.generation += 1;
                core.send_control(EngineControl::CancelQueued { session, item })?;
                return Ok(());
            }
            ConversationAction::OpenPreview(resource) => return self.open_preview(window, resource),
            // A press queues the decision; its policy rule, journal and reply are written off the
            // frame and the card leaves at once.
            ConversationAction::AnswerApproval(answer) => return self.submit_approval(window, answer),
        };
        self.models_action(window, models_action)
    }

    /// Answers the oldest approval request of the chat `window` shows and waits for the decision.
    /// "Always" is remembered for the project of the chat's workspace, saved before the single
    /// `once` reply. Never from a press handler: a press queues the same decision instead.
    pub fn answer_approval(
        &self,
        window: WindowId,
        answer: ApprovalAnswer,
    ) -> Result<Option<ApprovalReceipt>, HostError> {
        self.submit_approval(window, answer)?;
        let mut core = self.core.borrow_mut();
        core.finish_jobs();
        let state = core.windows.get_mut(&window).ok_or(ApprovalError::Unknown)?;
        state.job_error = None;
        Ok(state.approval_outcome.take().ok_or(ApprovalError::Unknown)??)
    }

    /// Queues the decision of `window`'s approval card on the background worker. The press decides
    /// the card this window drew; a window that never drew one decides the oldest request of its
    /// chat. A card that has gone decides nothing.
    fn submit_approval(&self, window: WindowId, answer: ApprovalAnswer) -> Result<(), HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let session = core.chat_session(window).ok_or(HostError::NoChatSession)?;
        let target = match core.windows.get(&window).and_then(|state| state.presented.as_ref()) {
            Some(presented) => presented.approval.clone().ok_or(ApprovalError::Unknown)?,
            None => core
                .wave2
                .approvals_view
                .first_for(&session)
                .map(PendingApproval::presented)
                .ok_or(ApprovalError::Unknown)?,
        };
        let choice = match answer {
            ApprovalAnswer::AllowOnce => ApprovalChoice::Once,
            ApprovalAnswer::Deny => ApprovalChoice::Deny,
            ApprovalAnswer::AllowAlways => {
                let (project, workspace, _) = core.chat_project(window).ok_or(HostError::NoWorkspace)?;
                ApprovalChoice::Always { project, workspace_key: workspace.as_str().to_owned() }
            }
        };
        let account = core.wave1.account.as_ref().and_then(|account| account.service.snapshot().account.clone());
        core.mark(StartupMilestone::InputReady);
        let desk = Arc::clone(&core.wave2.approvals);
        let policy = core.wave2.policy.clone();
        let replies = core.wave2.replies.clone();
        let protected = core.wave2.protected.clone();
        let (clock, ids) = (Arc::clone(&core.clock), Arc::clone(&core.ids));
        // The card goes at once; the worker's view replaces this one when the decision settled.
        core.wave2.approvals_view.pending.retain(|pending| pending.request != target.request);
        if let Some(state) = core.windows.get_mut(&window) {
            state.job_error = None;
        }
        core.generation += 1;
        core.submit_job(Some(window), move || {
            let mut desk = desk.lock().unwrap_or_else(PoisonError::into_inner);
            let directory = LocalDirectoryApprovals { stores: &policy, account: account.clone() };
            let context = DecisionContext { account };
            let stores = DecisionStores {
                policy: &policy,
                replies: replies.as_ref(),
                directory: &directory,
                protected: &protected,
            };
            let result = desk.decide(&target, choice, &context, &stores, clock.as_ref(), ids.as_ref());
            HostOutcome::Approval { result: Some(result), view: Box::new(ApprovalsView::of(&desk)) }
        });
        Ok(())
    }

    /// The engine asked for approval of a tool call in `session`. The card shows these facts, in a
    /// bar that never blocks the timeline, the tabs or the composer (#1478).
    pub fn approval_asked(
        &self,
        request: ApprovalRequestId,
        session: SessionId,
        facts: codepuppy_permissions::fingerprint::ApprovalFacts,
        title: &str,
    ) -> Result<(), HostError> {
        let generation = self.core.borrow().wave1.engine_generation;
        self.approval_asked_from(generation, request, session, facts, title)
    }

    /// An approval request from the engine of `source`. A request from an engine generation that
    /// has been replaced, or for a workspace that is not open, is refused: it cannot be decided
    /// under the current fence.
    pub fn approval_asked_from(
        &self,
        source: EngineGeneration,
        request: ApprovalRequestId,
        session: SessionId,
        facts: codepuppy_permissions::fingerprint::ApprovalFacts,
        title: &str,
    ) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        if source != core.wave1.engine_generation {
            return Err(ApprovalError::Permissions(codepuppy_permissions::DomainError::StaleFence).into());
        }
        // A request naming a workspace that is not open came from a session of another workspace.
        if facts.workspace_directory.as_ref().is_some_and(|directory| !core.wave2.roots.is_open(directory)) {
            return Err(ApprovalError::Permissions(codepuppy_permissions::DomainError::StaleFence).into());
        }
        // Every queued decision lands before the desk takes a new request.
        core.finish_jobs();
        let fence = core.fence();
        let clock = Arc::clone(&core.clock);
        core.desk().ask(request, session, facts, title.to_owned(), fence, clock.as_ref())?;
        core.publish_approvals();
        core.generation += 1;
        Ok(())
    }

    /// Approval requests waiting for the user, oldest first.
    pub fn pending_approvals(&self) -> Vec<PendingApproval> {
        self.core.borrow().wave2.approvals_view.pending.clone()
    }

    /// The approval receipts and pending requests of the permissions domain.
    pub fn permissions_snapshot(&self) -> codepuppy_permissions::Snapshot {
        self.core.borrow().wave2.approvals_view.snapshot.clone()
    }

    /// Engine controls sent so far, with their outcome, oldest first.
    pub fn engine_controls(&self) -> Vec<(EngineControl, Result<(), ControlFailure>)> {
        self.core.borrow().wave2.controls.clone()
    }

    /// Switches `window` to `session` in its current workspace (`None` is the new-chat slot).
    pub fn open_chat_session(&self, window: WindowId, session: Option<SessionId>) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        if !core.open_chat(window, None, session) {
            return Err(HostError::NoWorkspace);
        }
        core.generation += 1;
        Ok(())
    }

    /// One event of the engine's live stream for `session`.
    pub fn session_live_event(&self, session: SessionId, event: LiveEvent) -> LiveOutcome {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        let outcome = core.session.apply_live_event(session, event);
        core.drain_session_effects();
        outcome
    }

    /// The history snapshot the engine returned for `session` (after a reconnect, or on open).
    pub fn session_history(&self, session: SessionId, snapshot: HistorySnapshot) -> Result<MergeReport, HostError> {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        let report = core.session.apply_history(session, snapshot)?;
        core.drain_session_effects();
        Ok(report)
    }

    /// The engine event stream dropped: every timeline waits for a history snapshot first.
    pub fn session_stream_disconnected(&self) {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        // Marking the stream down cannot fail.
        core.session.apply(codepuppy_session::Command::StreamDisconnected).ok();
    }

    /// The event stream is back under `generation`.
    pub fn session_stream_reconnected(&self, generation: EngineGeneration) {
        let mut core = self.core.borrow_mut();
        core.advance_engine_generation(generation);
        core.generation += 1;
        core.session.apply(codepuppy_session::Command::StreamReconnected { generation }).ok();
    }

    /// The tool bindings the host verified; only these keep a first-party authority (#587).
    pub fn set_trusted_tool_bindings(&self, bindings: TrustedBindingSet) {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        // Kept so a data clear's fresh session domain trusts the same bindings.
        core.trusted = Some(bindings.clone());
        core.session.apply(codepuppy_session::Command::SetTrustedToolBindings { bindings }).ok();
    }

    /// Attaches a file to `window`'s draft; an audio or video file with its digest starts its
    /// transcript at once (#233).
    pub fn attach_to_draft(
        &self,
        window: WindowId,
        attachment: AttachmentRef,
        content: Option<Sha256Digest>,
    ) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        let key = core.draft_key(window).ok_or(HostError::NoWorkspace)?;
        core.generation += 1;
        core.session.apply(codepuppy_session::Command::AttachToDraft { key, attachment, content })?;
        core.drain_session_effects();
        Ok(())
    }

    /// Progress of a transcript the engine is producing.
    pub fn transcript_progress(&self, prefetch: PrefetchKey, state: TranscriptPrefetchState) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        core.session.apply(codepuppy_session::Command::TranscriptProgress { prefetch, state })?;
        Ok(())
    }

    /// A press on the Customization Center.
    pub fn customization_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let action = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            feature_customization::intent_action(&core.customization_props(window, state), intent)
        };
        match action {
            Some(action) => self.customization_action(window, action),
            None => Ok(()),
        }
    }

    /// Forwards a Customization Center action to the extensions ledger.
    pub fn customization_action(&self, window: WindowId, action: CustomizationAction) -> Result<(), HostError> {
        use codepuppy_storage::packages_db::PackageKey;
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let now = core.clock.now_utc();
        let state = core.windows.get_mut(&window).ok_or(HostError::UnknownWindow)?;
        core.generation += 1;
        match action {
            CustomizationAction::SelectChannel(channel) => {
                state.wave2.customization = CustomizationWindow { channel, selected: None };
            }
            CustomizationAction::Select(item) => state.wave2.customization.selected = Some(item),
            CustomizationAction::ToggleEnabled { item, enabled } => {
                let key = PackageKey { id: item.id, scope: item.scope };
                core.wave2.extensions.set_enabled(&key, enabled, now)?;
            }
            CustomizationAction::Uninstall(item) => {
                let key = PackageKey { id: item.id, scope: item.scope };
                core.wave2.extensions.uninstall(&key, now)?;
                if let Some(state) = core.windows.get_mut(&window) {
                    state.wave2.customization.selected = None;
                }
            }
            CustomizationAction::GrantProjectTrust(project) => {
                let directory =
                    core.chat_project(window).map(|(_, _, directory)| directory).ok_or(HostError::NoWorkspace)?;
                core.wave2.extensions.grant_project_trust(project, directory, now)?;
            }
            CustomizationAction::ResetQuarantine(item) => core.wave2.extensions.reset_quarantine(&item.id)?,
            // The catalog, connector authorization and connection tests are not connected yet.
            CustomizationAction::Install(_)
            | CustomizationAction::AuthorizeConnector(_)
            | CustomizationAction::TestConnection(_)
            | CustomizationAction::RefreshCatalog => {
                return Err(HostError::NotConnected(Command::CustomizationRefresh));
            }
        }
        Ok(())
    }

    /// Installs (or updates) one package in a single ledger transaction.
    pub fn install_package(&self, install: &codepuppy_storage::packages_db::PackageInstall) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        let now = core.clock.now_utc();
        core.generation += 1;
        Ok(core.wave2.extensions.install(install, now)?)
    }

    /// The effective state of a package, as the Customization Center and the engine snapshot read it.
    pub fn package_state(
        &self,
        id: &PackageId,
        scope: &codepuppy_contracts::entities::InstallScope,
    ) -> Option<codepuppy_extensions::governance::PackageRuntimeState> {
        self.core.borrow().wave2.extensions.state_of(id, scope)
    }

    /// Whether an uninstalled preinstalled package left its tombstone.
    pub fn package_tombstoned(&self, id: &PackageId) -> Result<bool, HostError> {
        Ok(self.core.borrow().wave2.extensions.is_tombstoned(id)?)
    }

    /// What startup recovery of the extensions ledger found.
    pub fn ledger_recovery(&self) -> LedgerRecovery {
        self.core.borrow().wave2.extensions.recovery()
    }

    /// Starts one host-code load attempt.
    pub fn begin_host_code(&self, attempt: codepuppy_extensions::supervisor::BeginAttempt) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        Ok(core.wave2.extensions.begin_host_code(attempt)?)
    }

    /// A host-code crash the engine adapter observed.
    pub fn report_host_code_crash(
        &self,
        report: &codepuppy_extensions::supervisor::CrashReport,
    ) -> Vec<codepuppy_extensions::supervisor::SupervisorEvent> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        core.generation += 1;
        core.wave2.extensions.host_code_crashed(report, core.clock.as_ref())
    }

    /// What the current engine generation loaded, by package.
    pub fn extensions_loaded(
        &self,
        loaded: std::collections::HashMap<codepuppy_storage::packages_db::PackageKey, ContentDigest>,
    ) {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        core.wave2.extensions.engine_loaded(loaded);
    }

    /// What the engine adapter knows about a connector.
    pub fn report_connector(&self, id: PackageId, facts: ConnectorFacts) {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        core.wave2.extensions.report_connector(id, facts);
    }

    /// A press on the automations page.
    pub fn automation_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let action = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            feature_automation::intent_action(&core.automation_props(state), intent)
        };
        match action {
            Some(action) => self.automation_action(window, action),
            None => Ok(()),
        }
    }

    /// Forwards an automations page action to the automation domain. A change is written to the
    /// run ledger on the background worker, so the press never waits for the disk; its failure
    /// shows on the page. A run's report opens read-only in the window's preview pane; reopening
    /// it never runs anything again.
    pub fn automation_action(&self, window: WindowId, action: AutomationAction) -> Result<(), HostError> {
        let report = {
            let mut guard = self.core.borrow_mut();
            let core = &mut *guard;
            let state = core.windows.get_mut(&window).ok_or(HostError::UnknownWindow)?;
            state.job_error = None;
            core.generation += 1;
            match action {
                AutomationAction::Select(id) => {
                    state.wave2.automation = Some(id);
                    return Ok(());
                }
                AutomationAction::SetEnabled { id, enabled } => {
                    core.automation_job(window, move |host, ids, clock| host.set_enabled(&id, enabled, ids, clock));
                    return Ok(());
                }
                AutomationAction::RunNow(id) => {
                    core.automation_job(window, move |host, ids, clock| host.run_now(&id, ids, clock).map(|_| ()));
                    return Ok(());
                }
                AutomationAction::CancelRun(run) => {
                    core.automation_job(window, move |host, ids, clock| host.cancel(&run, ids, clock).map(|_| ()));
                    return Ok(());
                }
                AutomationAction::OpenRunReport(run) => core.wave2.automation_view.open_report(&run)?,
            }
        };
        self.open_preview(window, report)
    }

    /// Adds or replaces an automation.
    pub fn upsert_automation(&self, task: codepuppy_automation::AutomationTask) -> Result<(), HostError> {
        Ok(self.core.borrow_mut().automation_inline(|host, ids, clock| host.upsert(task, ids, clock))?)
    }

    /// Starts every due automation slot.
    pub fn tick_automations(&self) -> Result<usize, HostError> {
        Ok(self.core.borrow_mut().automation_inline(|host, ids, clock| host.tick(ids, clock))?)
    }

    /// Moves a run forward: a staged prompt is steered once the ledger says it is staged.
    pub fn advance_automation(&self, run: &AutomationRunId) -> Result<codepuppy_automation::RunPhase, HostError> {
        Ok(self.core.borrow_mut().automation_inline(|host, ids, clock| host.advance(run, ids, clock))?)
    }

    /// The engine reported how a run's turn ended.
    pub fn settle_automation(
        &self,
        run: &AutomationRunId,
        outcome: codepuppy_automation::TurnOutcome,
    ) -> Result<codepuppy_automation::RunPhase, HostError> {
        Ok(self.core.borrow_mut().automation_inline(|host, ids, clock| host.settle(run, outcome, ids, clock))?)
    }

    pub fn automation_snapshot(&self) -> Option<codepuppy_automation::Snapshot> {
        self.core.borrow().wave2.automation_view.snapshot()
    }

    /// Unfinished runs the start reconciled.
    pub fn automation_recovered(&self) -> Vec<codepuppy_automation::RecoveredRun> {
        self.core.borrow().wave2.automation_view.recovered().to_vec()
    }

    /// Sends one first-party cloud tool call. A billable call is ledgered before it leaves; an
    /// ambiguous answer is resolved read-only by request id, never by a second send.
    pub fn cloud_dispatch(
        &self,
        call: &codepuppy_cloud::CloudToolCall,
    ) -> Result<codepuppy_cloud::DispatchOutcome, HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let transport = core.wave2.cloud.transport.clone().ok_or(HostError::CloudOffline)?;
        let limits = core.wave2.cloud.limits.map_err(|_| HostError::CloudOffline)?;
        let epoch = CurrentEpoch(core.wave1.published_epoch);
        let CloudHost { service, storage, consents, .. } = &mut core.wave2.cloud;
        let planner = codepuppy_cloud::CloudRequestPlanner::new(&limits, consents);
        let ctx = codepuppy_cloud::CloudContext {
            transport: transport.as_ref(),
            storage: storage.as_ref(),
            ids: core.ids.as_ref(),
            clock: core.clock.as_ref(),
            account: &epoch,
        };
        let service = service.as_mut().map_err(|error| HostError::Cloud(error.clone()))?;
        let outcome = service.dispatch(call, &planner, &ctx)?;
        core.generation += 1;
        Ok(outcome)
    }

    /// Looks up an unconfirmed cloud run by its request id; nothing is sent again.
    pub fn cloud_reconcile(&self, request: &RequestId) -> Result<codepuppy_cloud::DispatchOutcome, HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let transport = core.wave2.cloud.transport.clone().ok_or(HostError::CloudOffline)?;
        let epoch = CurrentEpoch(core.wave1.published_epoch);
        let cloud = &mut core.wave2.cloud;
        let ctx = codepuppy_cloud::CloudContext {
            transport: transport.as_ref(),
            storage: cloud.storage.as_ref(),
            ids: core.ids.as_ref(),
            clock: core.clock.as_ref(),
            account: &epoch,
        };
        let service = cloud.service.as_mut().map_err(|error| HostError::Cloud(error.clone()))?;
        let outcome = service.reconcile(request, &ctx)?;
        core.generation += 1;
        Ok(outcome)
    }

    pub fn cloud_snapshot(&self) -> Option<codepuppy_cloud::Snapshot> {
        self.core.borrow().wave2.cloud.service.as_ref().ok().map(codepuppy_cloud::CloudJobService::snapshot)
    }

    /// What the start found in the custom endpoint document.
    pub fn custom_list(&self) -> CustomListState {
        self.core.borrow().wave2.custom_list
    }

    /// What the start's read-only reconciliation of unfinished cloud runs found.
    pub fn cloud_recovery(&self) -> Option<codepuppy_cloud::RecoveryReport> {
        self.core.borrow().wave2.cloud.recovery.clone()
    }

    /// Opens `resource` in `window`'s preview pane; the preview domain re-authorises it first.
    pub fn open_preview(&self, window: WindowId, resource: PreviewResourceRef) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        if !core.windows.contains_key(&window) {
            return Err(HostError::UnknownWindow);
        }
        core.preview(codepuppy_preview::Command::Open { window, resource })?;
        Ok(())
    }

    /// Applies a preview command from an adapter (read chunks, native placement, overlays).
    pub fn preview_command(
        &self,
        command: codepuppy_preview::Command,
    ) -> Result<codepuppy_preview::Outcome, HostError> {
        self.core.borrow_mut().preview(command)
    }

    pub fn preview_pane(&self, window: WindowId) -> Option<codepuppy_preview::PaneSnapshot> {
        self.core.borrow().wave2.preview.pane(window)
    }

    /// Preview effects (reads to start or cancel, native views to show or hide) since the last take.
    pub fn take_preview_effects(&self) -> Vec<codepuppy_preview::Effect> {
        std::mem::take(&mut self.core.borrow_mut().wave2.preview_effects)
    }

    /// A press on the workspace page.
    pub fn workspace_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let action = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            feature_workspace::intent_action(&core.workspace_page_props(window, state), intent)
        };
        match action {
            Some(action) => self.workspace_action(window, action),
            None => Ok(()),
        }
    }

    /// Forwards a workspace page action: tabs and selections stay in the window, a diff or file
    /// opens in the preview pane, terminals are leases of the workspace.
    pub fn workspace_action(&self, window: WindowId, action: WorkspaceAction) -> Result<(), HostError> {
        let resource = {
            let mut guard = self.core.borrow_mut();
            let core = &mut *guard;
            let workspace = core
                .windows
                .get(&window)
                .ok_or(HostError::UnknownWindow)?
                .chat
                .as_ref()
                .map(|chat| chat.workspace.clone());
            core.generation += 1;
            let state = core.windows.get_mut(&window).ok_or(HostError::UnknownWindow)?;
            match action {
                WorkspaceAction::SelectTab(tab) => {
                    state.wave2.workspace.tab = tab;
                    return Ok(());
                }
                WorkspaceAction::OpenFile { path } => {
                    state.wave2.workspace.selected_file = Some(path.clone());
                    path
                }
                WorkspaceAction::Change { path, action } => {
                    state.wave2.workspace.selected_change = Some(path.clone());
                    if action != feature_workspace::ChangeAction::Open {
                        // Staging and reverting go through the engine's file tools, not connected yet.
                        return Err(HostError::NotConnected(Command::WorkspaceChoose));
                    }
                    path
                }
                WorkspaceAction::SelectTerminal { lease } => {
                    state.wave2.workspace.selected_terminal = Some(lease);
                    return Ok(());
                }
                WorkspaceAction::NewTerminal => {
                    let workspace = workspace.ok_or(HostError::NoWorkspace)?;
                    let lease = ResourceLease {
                        lease_id: core.ids.mint_lease_id(),
                        owner: LeaseOwner::Window { id: window },
                        generation: LeaseGeneration::new(1),
                    };
                    let lease_id = lease.lease_id;
                    core.workspaces.handle(codepuppy_workspace::Command::AcquireLease { workspace, lease })?;
                    if let Some(state) = core.windows.get_mut(&window) {
                        state.wave2.workspace.selected_terminal = Some(lease_id);
                    }
                    return Ok(());
                }
                WorkspaceAction::CloseTerminal { lease } => {
                    let workspace = workspace.ok_or(HostError::NoWorkspace)?;
                    core.workspaces.handle(codepuppy_workspace::Command::ReleaseLease {
                        workspace,
                        lease: lease.lease_id,
                        generation: lease.generation,
                    })?;
                    if let Some(state) = core.windows.get_mut(&window) {
                        state.wave2.workspace.selected_terminal = None;
                    }
                    return Ok(());
                }
                WorkspaceAction::PreviewBack => {
                    core.preview(codepuppy_preview::Command::Back { window })?;
                    return Ok(());
                }
                WorkspaceAction::PreviewForward => {
                    core.preview(codepuppy_preview::Command::Forward { window })?;
                    return Ok(());
                }
                // Listing a folder needs a directory-listing adapter, which no adapter crate offers yet.
                WorkspaceAction::ChooseDirectory
                | WorkspaceAction::CloseWorkspace
                | WorkspaceAction::ToggleFolder { .. } => {
                    return Err(HostError::NotConnected(Command::WorkspaceChoose));
                }
            }
        };
        let workspace = self.chat(window).map(|chat| chat.workspace).ok_or(HostError::NoWorkspace)?;
        self.open_preview(
            window,
            PreviewResourceRef::WorkspaceFile { workspace_id: workspace, relative_path: resource },
        )
    }

    /// What the engine adapter reported about a workspace's files and changes.
    pub fn report_workspace(&self, workspace: WorkspaceId, facts: WorkspaceFacts) {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        core.wave2.workspace_facts.insert(workspace, facts);
    }

    /// A PTY backend reported whether the terminal of `lease` runs. Until one does, a terminal
    /// shows as not running.
    pub fn report_terminal(&self, lease: LeaseId, running: bool) {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        if running {
            core.wave2.running_terminals.insert(lease);
        } else {
            core.wave2.running_terminals.remove(&lease);
        }
    }

    /// The user agreed to upload the attachment with this digest to the cloud under the current
    /// account. A dispatch carrying it is refused until this is recorded; another account's
    /// consent does not count.
    pub fn grant_upload_consent(&self, digest: codepuppy_contracts::primitives::Sha256Digest) {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        let epoch = core.wave1.published_epoch;
        core.wave2.cloud.consents.grant(epoch, digest);
    }

    /// A press on the settings page.
    pub fn settings_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let action = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            let settings = core.settings.shared_snapshot();
            feature_settings::full_intent_action(&core.settings_props(state, &settings), intent)
        };
        match action {
            Some(action) => self.settings_action(window, action),
            None => Ok(()),
        }
    }

    /// Forwards a models page action to the models and session domains. Drafts and sends belong
    /// to the chat the window shows: its workspace and session slot.
    pub fn models_action(&self, window: WindowId, action: ModelsAction) -> Result<(), HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        if !core.windows.contains_key(&window) {
            return Err(HostError::UnknownWindow);
        }
        core.mark(StartupMilestone::InputReady);
        core.generation += 1;
        match action {
            ModelsAction::TogglePicker => {
                if let Some(state) = core.windows.get_mut(&window) {
                    state.summary.picker_open = !state.summary.picker_open;
                }
                return Ok(());
            }
            ModelsAction::Select(model) => {
                // Selecting only replaces the explicit choice; it cannot fail.
                core.models.apply(ModelsCommand::Select(model)).ok();
                if let Some(state) = core.windows.get_mut(&window) {
                    state.summary.picker_open = false;
                }
                return Ok(());
            }
            _ => {}
        }
        let key = core.draft_key(window).ok_or(HostError::NoWorkspace)?;
        let directory = core
            .windows
            .get(&window)
            .and_then(|state| state.chat.as_ref())
            .map(|chat| chat.directory.clone())
            .ok_or(HostError::NoWorkspace)?;
        let settings = core.settings.shared_snapshot();
        let delivery = match action {
            ModelsAction::TogglePicker | ModelsAction::Select(_) => return Ok(()),
            ModelsAction::AppendDraft(typed) => {
                return Ok(models_binding::append_draft(&mut core.session, &key, &typed)?);
            }
            ModelsAction::DeleteBackward => return Ok(models_binding::delete_backward(&mut core.session, &key)?),
            ModelsAction::Reconcile => {
                let prompts = core.prompts.as_deref();
                if let Some(Reconciled { outcome: ReconcileOutcome::Accepted, session }) =
                    models_binding::reconcile(&mut core.session, &key, prompts)?
                {
                    core.mark(StartupMilestone::FirstMessageAdmitted);
                    if let Some(session) = session {
                        core.bind_new_session(window, &key, session);
                    }
                }
                return Ok(());
            }
            ModelsAction::Send => followup(&settings),
            ModelsAction::SendWith(delivery) => delivery,
        };
        let target = SendTarget { key: &key, directory: &directory, delivery };
        let result = models_binding::send(
            core.models.snapshot(),
            &mut core.session,
            target,
            core.prompts.as_deref(),
            core.ids.as_ref(),
        )?;
        match result {
            SendResult::Nothing => {}
            SendResult::Stopped(notice) => {
                if let Some(state) = core.windows.get_mut(&window) {
                    state.transient = Some(notice);
                }
            }
            SendResult::Submitted { admitted } => {
                if let Some(state) = core.windows.get_mut(&window) {
                    state.transient = None;
                }
                if let Some(session) = admitted {
                    core.mark(StartupMilestone::FirstMessageAdmitted);
                    // The first send of a new chat started this session; the window now shows it.
                    core.bind_new_session(window, &key, session);
                }
            }
        }
        Ok(())
    }

    /// Forwards a settings page action: the theme and the section stay in the window, the memory
    /// text and the memory candidates go to the memory worker, everything else to the settings
    /// writer.
    pub fn settings_action(&self, window: WindowId, action: SettingsAction) -> Result<(), HostError> {
        let action = match action {
            SettingsAction::SaveMemory(text) => {
                return self.write_memory(window, |expected| MemoryRequest::Edit { expected, text });
            }
            SettingsAction::ConfirmMemoryCandidate(id) => {
                let id = MemoryEntryId::new(id).ok_or(HostError::MemoryUnavailable)?;
                return self.write_memory(window, |expected| MemoryRequest::Confirm { expected, id });
            }
            SettingsAction::DismissMemoryCandidate(id) => {
                let id = MemoryEntryId::new(id).ok_or(HostError::MemoryUnavailable)?;
                return self.write_memory(window, |expected| MemoryRequest::Dismiss { expected, id });
            }
            other => other,
        };
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        core.mark(StartupMilestone::InputReady);
        let current = core.settings.shared_snapshot();
        let state = core.windows.get_mut(&window).ok_or(HostError::UnknownWindow)?;
        match action {
            // The theme is the window's own choice; nothing is written.
            SettingsAction::SetTheme(choice) => {
                state.summary.theme = choice;
                core.generation += 1;
                return Ok(());
            }
            SettingsAction::SelectSection(section) => {
                state.section = section;
                if section == SettingsSectionTab::Memory {
                    core.observe_memory(Some(window));
                }
                core.generation += 1;
                return Ok(());
            }
            SettingsAction::ReloadMemory => {
                core.submit_memory(MemoryPurpose::Reload(window), MemoryRequest::Read);
                core.generation += 1;
                return Ok(());
            }
            _ => {}
        }
        // The window edits what it showed; before its first frame that is the current value.
        let base = match &state.presented {
            Some(presented) => presented.settings.clone(),
            None => current.ui.clone(),
        };
        // The commit runs on the writer; the window shows its result once the host absorbs it.
        core.writer.submit(WriteJob { window, base, action });
        let ready = core.writer.drain();
        core.absorb(ready);
        Ok(())
    }

    /// Absorbs settings writes that have finished, without waiting. Returns whether any did.
    pub fn poll_settings(&self) -> bool {
        let mut core = self.core.borrow_mut();
        let ready = core.writer.drain();
        core.absorb(ready)
    }

    /// Waits for every queued settings write and absorbs the results. Never called from a frame:
    /// tests, the headless smoke run and shutdown use it.
    pub fn flush_settings(&self) {
        let mut core = self.core.borrow_mut();
        let ready = core.writer.finish();
        core.absorb(ready);
    }

    /// Settings writes queued and not yet absorbed.
    pub fn pending_settings_writes(&self) -> usize {
        self.core.borrow().writer.pending()
    }

    /// Absorbs finished settings writes and memory jobs, without waiting. Returns whether any
    /// finished. A window's poll calls it every frame.
    pub fn poll_background(&self) -> bool {
        let mut core = self.core.borrow_mut();
        let ready = core.writer.drain();
        let settings = core.absorb(ready);
        let ready = core.wave1.memory.drain();
        let memory = core.absorb_memory(ready);
        let ready = core.worker.drain();
        core.absorb_jobs(ready) || memory || settings
    }

    /// Waits for every queued memory job and absorbs the results. Never called from a frame.
    pub fn flush_memory(&self) {
        let mut core = self.core.borrow_mut();
        let ready = core.wave1.memory.finish();
        core.absorb_memory(ready);
    }

    /// Waits for every queued settings write and memory job. Never called from a frame: tests,
    /// the headless smoke run and shutdown use it.
    pub fn flush_background(&self) {
        self.flush_settings();
        self.flush_memory();
        self.core.borrow_mut().finish_jobs();
    }

    /// Memory jobs queued and not yet absorbed.
    pub fn pending_memory_jobs(&self) -> usize {
        self.core.borrow().wave1.memory.pending()
    }

    /// Policy, approval, automation, custom endpoint and preview jobs queued and not yet absorbed.
    pub fn pending_background_jobs(&self) -> usize {
        self.core.borrow().worker.pending()
    }

    /// Why the last background job of `window`'s press failed, if it did.
    pub fn job_error(&self, window: WindowId) -> Option<HostError> {
        self.core.borrow().windows.get(&window).and_then(|state| state.job_error.clone())
    }

    /// The settings text field `focused` names in `window`, when the window shows the settings
    /// page and the field takes typing now; with its current text.
    fn focused_settings_field(&self, window: WindowId, focused: Option<&str>) -> Option<(SettingsTextField, String)> {
        let field = SettingsTextField::from_key(focused?)?;
        let core = self.core.borrow();
        let state = core.windows.get(&window)?;
        if state.summary.surface != Surface::Settings {
            return None;
        }
        let settings = core.settings.shared_snapshot();
        let props = core.settings_props(state, &settings);
        if !props.editable(field) {
            return None;
        }
        Some((field, props.field_text(field)?))
    }

    /// Replaces the text of a settings field with what the user typed: the memory editor's text
    /// is the window's memory draft, every other field's is the window's text draft.
    fn edit_settings_field(&self, window: WindowId, field: SettingsTextField, text: String) {
        if field == SettingsTextField::Memory {
            // A memory that cannot be read takes no typing; the key is still consumed.
            self.set_memory_draft(window, &text).ok();
            return;
        }
        let mut core = self.core.borrow_mut();
        if let Some(state) = core.windows.get_mut(&window) {
            state.text_drafts.insert(field, text);
        }
        core.generation += 1;
    }

    /// Text arriving in a settings field: a single-line field takes no line breaks.
    fn typed_into(field: SettingsTextField, current: &str, typed: &str) -> String {
        let typed: String = if field.multiline() {
            typed.to_owned()
        } else {
            typed.chars().filter(|c| *c != '\n' && *c != '\r').collect()
        };
        format!("{current}{typed}")
    }

    /// Whether `focused` is the window's draft: the models page's draft box or the conversation
    /// composer. Both edit the same draft of the chat the window shows.
    fn draft_focused(&self, window: WindowId, focused: Option<&str>) -> bool {
        let core = self.core.borrow();
        core.windows.get(&window).is_some_and(|state| match state.summary.surface {
            Surface::Models => focused == Some(feature_models::DRAFT_KEY),
            Surface::Conversation => focused == Some(feature_conversation::COMPOSER),
            _ => false,
        })
    }

    /// Whether `focused` is the open model picker's search field.
    fn search_focused(&self, window: WindowId, focused: Option<&str>) -> bool {
        let core = self.core.borrow();
        focused == Some(feature_models::SEARCH_KEY)
            && core
                .windows
                .get(&window)
                .is_some_and(|state| state.summary.surface == Surface::Models && state.summary.picker_open)
    }

    /// Applies one edit of the picker's search field.
    fn edit_search(&self, window: WindowId, edit: SearchEdit) {
        let action = {
            let core = self.core.borrow();
            let Some(state) = core.windows.get(&window) else { return };
            feature_models::edit_search(&core.picker_props(state), edit)
        };
        // Changing the search text cannot fail.
        self.picker_action(window, action).ok();
    }

    /// Routes an input method event to the focused text: the models draft, or a settings text
    /// field. The open composition shows in the field without being part of it, and committed
    /// text is appended to it. Any other event, or one while nothing editable has focus, is not
    /// this window's.
    pub fn handle_ime(&self, window: WindowId, event: &Ime, focused: Option<&str>) -> bool {
        if let Some((field, current)) = self.focused_settings_field(window, focused) {
            let composing = match event {
                Ime::Preedit(text, ..) => Some((!text.is_empty()).then(|| (field, text.clone()))),
                Ime::Commit(_) | Ime::Disabled => Some(None),
                _ => None,
            };
            let Some(composing) = composing else { return false };
            {
                let mut core = self.core.borrow_mut();
                if let Some(state) = core.windows.get_mut(&window) {
                    state.composing = composing;
                }
                core.generation += 1;
            }
            if let Ime::Commit(text) = event {
                self.edit_settings_field(window, field, Self::typed_into(field, &current, text));
            }
            return true;
        }
        if self.search_focused(window, focused) {
            match event {
                Ime::Commit(text) => self.edit_search(window, SearchEdit::Append(text.clone())),
                Ime::Preedit(..) | Ime::Disabled => {}
                _ => return false,
            }
            return true;
        }
        if !self.draft_focused(window, focused) {
            return false;
        }
        let composing = match event {
            Ime::Preedit(text, ..) => Some((!text.is_empty()).then(|| text.clone())),
            Ime::Commit(_) | Ime::Disabled => Some(None),
            _ => None,
        };
        let Some(preedit) = composing else { return false };
        {
            let mut core = self.core.borrow_mut();
            if let Some(state) = core.windows.get_mut(&window) {
                state.preedit = preedit;
            }
            core.generation += 1;
        }
        if let Ime::Commit(text) = event {
            // A refused edit leaves the draft as it was; the commit is still consumed.
            self.models_action(window, ModelsAction::AppendDraft(text.clone())).ok();
        }
        true
    }

    /// Routes a key typed into a settings text field: text and backspace edit the field, Return
    /// starts a new line in the memory editor and applies a single-line field.
    fn handle_settings_key(&self, window: WindowId, field: SettingsTextField, current: String, key: &Key) -> bool {
        match key {
            Key::Text(typed) => self.edit_settings_field(window, field, Self::typed_into(field, &current, typed)),
            Key::Backspace => {
                let mut text = current;
                if text.pop().is_some() {
                    self.edit_settings_field(window, field, text);
                }
            }
            Key::Enter if field.multiline() => self.edit_settings_field(window, field, format!("{current}\n")),
            Key::Enter => {
                if let Some(action) = field.apply(current) {
                    // A refused apply is shown on the page; the key is still consumed.
                    self.settings_action(window, action).ok();
                }
            }
            _ => return false,
        }
        true
    }

    /// Routes a key: typed text and backspace edit the focused models draft or settings text
    /// field; other keys run the command bound to them in the user's keybinds.
    pub fn handle_key(&self, window: WindowId, event: &KeyEvent, focused: Option<&str>) -> bool {
        let plain = !(event.mods.cmd || event.mods.ctrl || event.mods.alt || event.mods.logo);
        if plain
            && let Some((field, current)) = self.focused_settings_field(window, focused)
            && self.handle_settings_key(window, field, current, &event.key)
        {
            return true;
        }
        if plain && self.search_focused(window, focused) {
            let edit = match &event.key {
                Key::Text(text) => Some(SearchEdit::Append(text.clone())),
                Key::Backspace => Some(SearchEdit::DeleteBackward),
                _ => None,
            };
            if let Some(edit) = edit {
                self.edit_search(window, edit);
                return true;
            }
        }
        let typing = self.draft_focused(window, focused);
        let registry = {
            let core = self.core.borrow();
            let settings = core.settings.shared_snapshot();
            match &settings.ui {
                Some(ui) => CommandRegistry::from_overrides(&ui.value.keybinds),
                None => CommandRegistry::with_defaults(),
            }
        };
        if typing && plain {
            let action = match &event.key {
                Key::Text(text) => Some(ModelsAction::AppendDraft(text.clone())),
                Key::Backspace => Some(ModelsAction::DeleteBackward),
                _ => None,
            };
            if let Some(action) = action {
                // A refused edit leaves the draft as it was; the key is still consumed.
                self.models_action(window, action).ok();
                return true;
            }
        }
        match registry.lookup(event, KeyPlatform::current()) {
            Some(command) => {
                // A refused command leaves every domain as it was.
                self.run_command(window, command).ok();
                true
            }
            None => false,
        }
    }

    fn render(&self, window: WindowId, env: Env) -> El {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        core.mark(StartupMilestone::FirstFrame);
        // On its first frame a window takes the deep-link stream and what waited for it.
        if let Some(state) = core.windows.get_mut(&window)
            && !state.links_ready
        {
            state.links_ready = true;
            for route in core.wave1.deep_links.mark_ready(window) {
                core.land(window, route);
            }
        }
        let settings = core.settings.shared_snapshot();
        let ui = ui_value(&settings);
        let status = status_binding::view(&status_binding::summary(core.models.snapshot(), &settings));
        let page = core.page(window, &settings);
        let generation = core.generation;
        let account_epoch = core.wave1.account.as_ref().map(|account| account.service.snapshot().epoch);
        let published_epoch = core.wave1.published_epoch;
        let approval = core
            .windows
            .get(&window)
            .and_then(|state| state.chat.as_ref())
            .and_then(|chat| chat.session.as_ref())
            .and_then(|session| core.wave2.approvals_view.first_for(session))
            .map(PendingApproval::presented);
        let Some(state) = core.windows.get_mut(&window) else {
            // A closed window draws nothing until Rune drops it.
            let catalog = I18nCatalog::new(core.locale);
            let theme = DesktopTheme::for_env(ThemeChoice::System, env, ui.appearance.font_size);
            let closed = Node::Column { key: "app/closed", children: Vec::new() };
            return render_node(&closed, RenderContext { catalog: &catalog, theme: &theme }, ignore);
        };
        let summary = state.summary;
        let theme = DesktopTheme::for_env(summary.theme, env, ui.appearance.font_size);
        let page = page.unwrap_or(Node::Column { key: "app/empty", children: Vec::new() });
        let account_epoch = account_epoch.unwrap_or(published_epoch);
        state.presented = Some(Presented {
            surface: summary.surface,
            theme,
            system_dark: env.system_dark,
            settings: settings.ui.clone(),
            account_epoch,
            followup: ui.general.followup,
            font_size: ui.appearance.font_size,
            page: page.clone(),
            status: status.clone(),
            approval,
        });
        state.rendered_generation = generation;
        drop(guard);

        let catalog = I18nCatalog::new(summary.locale);
        let context = RenderContext { catalog: &catalog, theme: &theme };
        let body = match summary.surface {
            Surface::Models => render_node(&page, context, |shell: &mut WindowShell, intent| {
                // A refused action leaves the domains as they were and the page shows them.
                shell.host.models_intent(shell.window, intent).ok();
            }),
            Surface::Settings => render_node(&page, context, |shell: &mut WindowShell, intent| {
                shell.host.settings_intent(shell.window, intent).ok();
            }),
            // The account page is drawn under its account epoch: a press on a frame of an earlier
            // account never reaches the controls of the account that replaced it.
            Surface::Account => press_scope(
                format!("account-epoch-{}", account_epoch.get()),
                render_node(&page, context, |shell: &mut WindowShell, intent| {
                    shell.host.account_intent(shell.window, intent).ok();
                }),
            ),
            Surface::Conversation => render_node(&page, context, |shell: &mut WindowShell, intent| {
                shell.host.conversation_intent(shell.window, intent).ok();
            }),
            Surface::Workspace => render_node(&page, context, |shell: &mut WindowShell, intent| {
                shell.host.workspace_intent(shell.window, intent).ok();
            }),
            Surface::Customization => render_node(&page, context, |shell: &mut WindowShell, intent| {
                shell.host.customization_intent(shell.window, intent).ok();
            }),
            Surface::Automations => render_node(&page, context, |shell: &mut WindowShell, intent| {
                shell.host.automation_intent(shell.window, intent).ok();
            }),
        };
        let status = render_node(&status, context, ignore);
        let tabs: Vec<NavTab<'_>> = Surface::ALL
            .into_iter()
            .map(|surface| NavTab {
                key: surface.tab_key(),
                label: catalog.text(surface.label()),
                selected: summary.surface == surface,
            })
            .collect();
        app_frame(
            catalog.text(Message::NavLabel),
            &tabs,
            |shell: &mut WindowShell, key| shell.host.select_tab(shell.window, key),
            body,
            Some(status),
            &theme,
        )
        .on_key(|shell: &mut WindowShell, event: &KeyEvent, tx: &mut Tx| {
            shell.host.handle_key(shell.window, event, tx.focused())
        })
    }
}

fn ignore(_: &mut WindowShell, _: UiIntent) {}

/// Rune state of one window: the shared host and this window's id.
#[derive(Clone)]
pub struct WindowShell {
    host: DesktopHost,
    window: WindowId,
}

impl WindowShell {
    /// Waits for this host's queued settings writes; off the frame path only.
    pub fn flush_settings(&self) {
        self.host.flush_settings();
    }

    /// Waits for this host's queued settings writes and memory jobs; off the frame path only.
    pub fn flush_background(&self) {
        self.host.flush_background();
    }

    pub const fn window(&self) -> WindowId {
        self.window
    }

    pub const fn host(&self) -> &DesktopHost {
        &self.host
    }

    /// A headless Rune runtime of this window (tests and `--headless-smoke`): the same
    /// application a real window runs, with its poll, key and input method hooks.
    pub fn headless(self, viewport: (f32, f32), env: Env) -> Runtime<WindowShell> {
        self.app(HEADLESS_TITLE).headless_runtime(viewport, env)
    }

    /// The real Rune application of this window. Rune's own flags are not read from the
    /// process arguments; the application owns its command line.
    pub fn app(self, title: &'static str) -> App<WindowShell> {
        let mut spec = AppSpec::without_init(title, WINDOW_SIZE, window_view);
        spec.poll = Some(window_poll);
        spec.on_key = Some(window_key);
        spec.with_state(self).on_ime(window_ime).args(Vec::new())
    }
}

/// The view function every window runs.
pub fn window_view(shell: &WindowShell, cx: &mut Cx<WindowShell>) -> El {
    shell.host.render(shell.window, cx.env())
}

/// Redraws a window when another window, a background write or a memory read changed what it
/// shows.
fn window_poll(shell: &mut WindowShell, _seconds: f64, _tx: &mut Tx) -> bool {
    shell.host.poll_background();
    shell.host.is_stale(shell.window)
}

/// Input method events for the text fields the window draws itself.
fn window_ime(shell: &mut WindowShell, event: &Ime, tx: &mut Tx) -> bool {
    shell.host.handle_ime(shell.window, event, tx.focused())
}

/// Keys no focused control handled, or every key while nothing has focus.
fn window_key(shell: &mut WindowShell, event: &KeyEvent, tx: &mut Tx) -> bool {
    shell.host.handle_key(shell.window, event, tx.focused())
}
