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
    AccountEpoch, ApprovalReceipt, ApprovalRequestId, AutomationRunId, CanonicalDirectory, EngineGeneration, MessageId,
    PackageId, PreviewResourceRef, ProjectId, RequestId, ServerOwner, SessionId, SurfaceMode, WindowId, WorkspaceId,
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
    EngineModelsSnapshot, ModelsService, RegistrationSource, Snapshot as ModelsSnapshot,
};
use codepuppy_platform::web_surface::EpochWipeReport;
use codepuppy_platform::{ProxyFence, PtySupervisor, RunningInstance, SecretSource};
use codepuppy_preview::NativeBounds;
use codepuppy_session::{
    AttachmentRef, DomainError as SessionError, DraftKey, HistorySnapshot, LiveEvent, LiveOutcome, MergeReport,
    PrefetchKey, PromptOrigin, PromptReceipt, ReconcileOutcome, SessionService, SessionTimeline,
    Snapshot as SessionSnapshot, SubmitOutcome, TranscriptPrefetchState, TrustedBindingSet, ViewportKey,
};
use codepuppy_settings::{DomainError as SettingsError, Snapshot as SettingsSnapshot};
use codepuppy_storage::{
    AppStateFileStore, AppStateWriteError, ApprovalDecisionJournalStore, CustomProvidersDocumentError,
    CustomProvidersDocumentV1, DataRootWiper, ExtensionRuntimeSnapshotStore,
};
use codepuppy_ui::host::{Env, Ime, Key, KeyEvent, KeyPlatform};
use codepuppy_ui::{
    Column, Command, CommandRegistry, DesktopTheme, Locale, Message, Node, StartupTimeline, ThemeChoice, UiIntent,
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
use feature_settings::{FeatureAction as SettingsAction, ProblemView, SettingsSectionTab, SettingsTextField};
use feature_workspace::FeatureAction as WorkspaceAction;

use crate::bindings::account::{self as account_binding, AccountGateway, GatewayError, NONCE_BYTES, VERIFIER_BYTES};
use crate::bindings::automation as automation_binding;
use crate::bindings::conversation as conversation_binding;
use crate::bindings::customization as customization_binding;
use crate::bindings::models::{self as models_binding, SendCheck};
use crate::bindings::settings::{self as settings_binding, DesktopSettings, WindowSettings};
use crate::bindings::sidebar::{self as sidebar_binding, Sidebar, SidebarTarget};
use crate::bindings::status as status_binding;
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
    DEFAULT_CAPACITY, LaneOutcome, LeftWork, RuntimeDiagnostics, SerialLane, TaskSubmitError, Waker, WriteGate,
};
use crate::shell::WindowShell;
use crate::windows::{ChatSlot, Opening, Presented, PresentedPage, WindowManager, WindowState, WindowSummary};

use self::account::menu::AccountWindow;
use self::account::{AccountEffect, AccountScope, AccountStart};
use self::approval_desk::{
    ApprovalChoice, ApprovalDesk, ApprovalError, ApprovalOrigin, ApprovalReplyPort, ControlFailure, DecisionContext,
    DecisionStores, EngineControl, EngineControlPort, PendingApproval, PresentedApproval,
};
use self::approvals::{ApprovalHost, ApprovalsEffect, ApprovalsWindow};
use self::automation::{AutomationEffect, AutomationScope, AutomationWindow};
use self::automation_host::{AutomationError, AutomationHost, AutomationView};
use self::background::ScheduleTicker;
use self::cloud::tasks::CloudWindow;
use self::cloud::{CloudEffect, CloudHost, CloudScope};
use self::conversation::{ConversationEffect, ConversationScope, ConversationWindow, LeftChats, Unsent};
use self::customization::{ExtensionsEffect, ExtensionsScope};
pub(crate) use self::customization::{ProjectAnswer, ProjectQuestion};
use self::data_clear::{ClearDone, ClearScope, ClearWindow};
use self::engine_events::{EngineEffect, ServerScope};
use self::extensions_host::{CustomizationError, ExtensionsHost, ExtensionsView, LedgerRecovery};
use self::kernel::{Kernel, LaneName};
use self::models::{ModelsEffect, ModelsScope, ModelsStart, ModelsWindow};
use self::notices::Notices;
use self::pages::{Drawing, Place};
use self::palette::{PaletteEffect, PaletteScope, PaletteWindow};
use self::receipts::{Effects, Job, Scope, Settle, Standing};
use self::runtimes::{RuntimesEffect, RuntimesScope};
use self::settings::{SettingsEffect, SettingsScope, SettingsWindow};
use self::shell::{ShellEffect, ShellScope, ShellWindow};
use self::sites::{SitesEffect, SitesScope, SitesWindow};
use self::startup::StagedStart;
use self::system::{SystemEffect, SystemScope, SystemWindow};
use self::tool_rules::{ToolRulesEffect, ToolRulesScope, ToolRulesWindow};
use self::use_cases::{Own, WindowPart, put_back};
use self::workspace::{WorkspaceEffect, WorkspaceScope, WorkspaceStart};
use codepuppy_permissions::directory_fence::ProtectedRoots;

pub(crate) mod account;
pub mod approval_desk;
pub(crate) mod approvals;
pub(crate) mod automation;
pub mod automation_host;
pub mod automation_wakes;
pub(crate) mod background;
mod begin;
pub(crate) mod cloud;
mod conversation;
mod customization;
mod data_clear;
mod engine_events;
pub mod extensions_host;
mod frame;
mod input;
mod kept;
mod kernel;
mod links;
mod local_import;
mod look_ups;
pub(crate) mod memory_worker;
mod models;
pub mod notices;
pub(crate) mod pages;
mod palette;
mod problems;
mod receipts;
mod runtimes;
mod settings;
pub(crate) mod settings_writer;
mod shell;
mod sidebar;
mod sidecar_answers;
mod sites;
pub mod startup;
pub mod system;
pub(crate) mod tool_rules;
mod use_cases;
mod web_views;
mod window;
mod workspace;

pub(crate) use account::wallet::WalletFrame;
pub(crate) use customization::{CustomizationWindow, language};
pub(crate) use frame::{Frame, OpenFrame};
pub use models::CustomListState;
pub(crate) use models::ServiceTest;
pub(crate) use settings::WindowMemory;
pub use sidecar_answers::{AdmittedAnswer, AskingEngine, SidecarAnswers};
pub use startup::{BackgroundPlan, BackgroundResume, Woken};
pub use system::updates::UpdateState;
pub(crate) use use_cases::WindowParts;
pub use workspace::{FolderLook, PreviewViewsPort, UserFiles, WorkspaceFacts};
pub(crate) use workspace::{WorkspacePart, WorkspaceWindow};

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
    /// Cloud runs that wait until their own account signs in again.
    pub waiting_cloud_runs: usize,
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

/// One independent part of what a clear removes, when it stayed on this computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClearPart {
    Data,
    Credentials,
    Connectors,
    Wallet,
    Wakes,
}

/// Every part that stayed behind after an attempted clear, one flag per part so none hides another.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClearLeftBehind {
    pub data: bool,
    pub credentials: bool,
    pub connectors: bool,
    pub wallet: bool,
    pub wakes: bool,
}

impl ClearLeftBehind {
    pub const fn is_empty(self) -> bool {
        !(self.data || self.credentials || self.connectors || self.wallet || self.wakes)
    }

    pub fn parts(self) -> Vec<ClearPart> {
        [
            (self.data, ClearPart::Data),
            (self.credentials, ClearPart::Credentials),
            (self.connectors, ClearPart::Connectors),
            (self.wallet, ClearPart::Wallet),
            (self.wakes, ClearPart::Wakes),
        ]
        .into_iter()
        .filter_map(|(stayed, part)| stayed.then_some(part))
        .collect()
    }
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
    Memory(#[from] codepuppy_workspace::MemoryError),
    #[error(transparent)]
    Clear(#[from] ClearError),
    #[error("some cleared parts stayed on this computer: {0:?}")]
    ClearStayed(ClearLeftBehind),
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
    #[error("this build has no way to the cloud")]
    CloudNotConnected,
    #[error(transparent)]
    Preview(#[from] codepuppy_preview::DomainError),
    #[error(transparent)]
    Workspace(#[from] codepuppy_workspace::DomainError),
    #[error(transparent)]
    Models(#[from] ModelsError),
    #[error(transparent)]
    Settings(#[from] SettingsError),
    #[error(transparent)]
    Capability(#[from] codepuppy_settings::CapabilityEditError),
    #[error(transparent)]
    Busy(#[from] TaskSubmitError),
    #[error("the engine refused a prompt whose draft was replaced since: {0:?}")]
    PromptRefused(DefiniteSendError),
    #[error("a file does not go along with a message: {0:?}")]
    FileRefused(codepuppy_session::RefusedFile),
    #[error("the background worker ended before the action finished; whether it took effect is not known")]
    Interrupted,
    #[error("the custom endpoint document could not be saved")]
    CustomProvidersNotSaved(Option<CustomProvidersDocumentError>),
    /// Refused for a reason only its own use case knows; the window shows this text.
    #[error("the action was refused: {0:?}")]
    OperationRefused(codepuppy_ui::Message),
}

fn ui_value(settings: &SettingsSnapshot) -> CodePuppySettings {
    settings.ui.as_ref().map_or_else(CodePuppySettings::default, |ui| ui.value.clone())
}

fn followup(settings: &SettingsSnapshot) -> PromptDelivery {
    ui_value(settings).general.followup
}

/// The whole host. Each use case has its state here and in its own file; nobody but the kernel
/// ([`kernel`], [`receipts`], [`use_cases`], [`background`], [`startup`] and this file) hands the whole of
/// it to anything.
struct HostCore {
    kernel: Kernel,
    /// What the start still has to restore.
    start: StagedStart,
    /// Links from the operating system waiting for, or delivered to, a ready window.
    links: DeepLinkQueue,
    windows: WindowManager,
    settings: SettingsScope,
    account: AccountScope,
    server: ServerScope,
    models: ModelsScope,
    conversation: ConversationScope,
    approvals: ApprovalHost,
    extensions: ExtensionsScope,
    automation: AutomationScope,
    cloud: CloudScope,
    workspace: WorkspaceScope,
    shell: ShellScope,
    palette: PaletteScope,
    sites: SitesScope,
    tool_rules: ToolRulesScope,
    data_clear: ClearScope,
    /// Keeps this host's [`WriteGate`] bound to its data root for background writers (`pinned-file`, `login-shell`).
    _root_writes: crate::composition::local::RootWriteRegistration,
    system: SystemScope,
    runtimes: RuntimesScope,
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
            engine_database,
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
            projects,
            approval_journal,
            protected,
            roots,
            automations,
            cloud_state,
            unsent_texts,
            unsaved_files,
            preview_reader,
            engine,
            workspace_fs,
            workspace_disk,
            user_files,
            system,
            pty,
            account_link,
            runtimes,
            diagnostics,
            start: order,
        } = parts;
        let registration: Arc<dyn RegistrationSource> = Arc::from(registration);
        let timeline = StartupTimeline::start(clock.monotonic());
        let settings = Arc::new(DesktopSettings::new(SettingsPortsBox::new(settings)));
        // A failed read leaves the document unread; the settings page says so.
        settings.reload().ok();
        let HostConfig { workspace: default_directory, account: mut facts, catalog, locale: system_language } = config;
        let locale = settings::picked_language(&app_state, system_language);
        let is_staged = order == StartOrder::AfterFirstFrame;
        if is_staged {
            // Whether someone is signed in is not known until the credential files are read.
            facts.verified = false;
        }
        let (restored, unreadable) = restored.unwrap_or_default();
        let is_restoring = restored.auth.is_some();
        // The identity settles first; every scope below starts under it.
        let account = AccountScope::start(AccountStart {
            credentials,
            clock: Arc::clone(&clock),
            tier,
            epoch: facts.epoch,
            restored,
            unreadable,
            settings: Arc::clone(&settings),
            process: process_endpoints,
            link: account_link,
            gateway,
            secrets,
            web_surfaces,
            wallet_page,
            egress,
        });
        let fence = EpochFence { account_epoch: account.epoch(), engine_generation, workspace_id: None };
        let memory: Arc<DesktopMemory> =
            Arc::new(DesktopMemory::new(MemoryPortsBox(memory), SharedClock(Arc::clone(&clock))));
        let writes = Arc::<WriteGate>::default();
        let root_writes = crate::composition::local::register_root_writes(wiper.root(), Arc::clone(&writes));
        let settings =
            SettingsScope::start(settings, app_state.clone(), memory, system_language, &diagnostics, &writes);
        let models = ModelsScope::start(
            ModelsStart {
                registration,
                catalog,
                catalog_feed,
                account: facts,
                endpoints: custom_providers,
                app_state: app_state.clone(),
                is_staged,
            },
            account.epoch(),
        );
        // A staged start opens nothing here and restores the ledgers after the first frame. Otherwise
        // every ledger starts now: interrupted extension transactions are rolled back and committed
        // ones republished; unfinished automation and cloud runs are reconciled read-only, never
        // resent.
        let extensions = ExtensionsScope::start(
            packages,
            packages_source,
            runtime_snapshot,
            engine_generation,
            Arc::clone(&clock),
            is_staged,
        );
        let mut automations = AutomationHost::unread(automations, automation_engine, engine.clone());
        if !is_staged {
            automations.restore(ids.as_ref(), clock.as_ref());
        }
        let automation = AutomationScope::start(automations, Arc::clone(&ids), Arc::clone(&clock));
        let cloud = CloudScope::start(
            cloud_state,
            cloud_transport,
            uploads,
            account.connection(),
            Arc::clone(&ids),
            Arc::clone(&clock),
        );
        if !is_staged {
            cloud.read_here(account.epoch());
        }
        let shell = ShellScope::start(app_state.clone());
        let system = SystemScope::start(system, user_files.system.clone(), app_state.clone());
        let workspace = WorkspaceStart {
            folders: workspace_fs,
            pty,
            roots,
            default_directory,
            disk: workspace_disk,
            app_state,
            projects,
            user_files,
            unsaved: unsaved_files,
            authority: preview_authority,
            reader: preview_reader,
            views: preview_views,
        };
        let mut core = HostCore {
            windows: WindowManager::new(Arc::clone(&diagnostics)),
            kernel: Kernel::start(diagnostics, writes, clock, ids, locale, timeline),
            start: StagedStart::new(order, credential_files),
            links: DeepLinkQueue::default(),
            settings,
            account,
            server: ServerScope::start(engine_generation, prompts, engine_control, engine),
            models,
            conversation: ConversationScope::start(unsent_texts, is_staged),
            approvals: ApprovalHost::start(fence.clone(), approval_journal, replies, policy, protected),
            extensions,
            automation,
            cloud,
            workspace: WorkspaceScope::start(workspace, &fence),
            shell,
            palette: PaletteScope::default(),
            sites: SitesScope::default(),
            tool_rules: ToolRulesScope::default(),
            data_clear: ClearScope::start(wiper, engine_database),
            _root_writes: root_writes,
            system,
            runtimes: RuntimesScope::start(runtimes),
        };
        if !is_staged {
            let protected = Arc::clone(core.approvals.protected());
            core.workspace.start_with_unsaved(&protected);
            core.load_custom_providers();
        }
        // A restored sign-in is the account's current state: every subscriber hears it before the
        // first frame. Without one, the configured start facts stay as they are.
        if is_restoring {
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
        if self.kernel.timeline.elapsed_nanos(milestone).is_none() {
            // Recording twice is the only failure and is ruled out just above.
            self.kernel.timeline.mark(milestone, self.kernel.clock.monotonic(), None).ok();
        }
    }

    /// The fence every approval, preview and background decision is taken under: the current account epoch and engine
    /// generation.
    pub(super) fn fence(&self) -> EpochFence {
        EpochFence {
            account_epoch: self.account.epoch(),
            engine_generation: self.server.generation(),
            workspace_id: None,
        }
    }

    pub(super) fn chat_session(&self, window: WindowId) -> Option<SessionId> {
        self.windows.get(&window)?.chat.as_ref()?.session.clone()
    }

    pub(super) fn chat_project(&self, window: WindowId) -> Option<(ProjectId, WorkspaceId, CanonicalDirectory)> {
        let chat = self.windows.get(&window)?.chat.as_ref()?;
        let open = self.workspace.snapshot().open.into_iter().find(|open| open.id == chat.workspace)?;
        Some((open.project, open.id, open.directory))
    }

    /// The account epoch `window` showed, or the current one before its first frame.
    pub(super) fn shown_epoch(&self, window: WindowId) -> AccountEpoch {
        self.epoch_shown_in(self.windows.get(&window))
    }

    fn epoch_shown_in(&self, window: Option<&WindowState>) -> AccountEpoch {
        let current = self.account.service().map_or(self.account.epoch(), |account| account.snapshot().epoch);
        window.and_then(|state| state.presented.as_ref()).map_or(current, |presented| presented.account_epoch)
    }
}

impl DesktopHost {
    /// The settings queue, for background requesters (updater, desktop server/WSL/window).
    pub fn settings_service(&self) -> Arc<DesktopSettings> {
        self.core.borrow().settings.store()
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
        let core = self.core.borrow();
        core.window_models(window, &core.settings.shared_snapshot())
    }

    pub fn session_snapshot(&self) -> SessionSnapshot {
        self.core.borrow().conversation.snapshot().clone()
    }

    pub fn timeline(&self) -> StartupTimeline {
        self.core.borrow().kernel.timeline.clone()
    }

    /// The draft key of the chat `window` composes in.
    pub fn draft_key(&self, window: WindowId) -> Option<DraftKey> {
        self.core.borrow().draft_key(window)
    }

    /// The draft of `window`'s current chat, verbatim.
    pub fn draft(&self, window: WindowId) -> String {
        let core = self.core.borrow();
        core.draft_key(window)
            .map_or_else(String::new, |key| models_binding::draft_text(core.conversation.snapshot(), &key).to_owned())
    }
}
