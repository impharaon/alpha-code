//! Multi-window desktop host. One [`DesktopHost`] per channel data root owns the settings,
//! models and session services; every window is a [`WindowShell`] (Rune state) over it with
//! its own surface, theme, picker and draft. Windows render the services' published snapshots
//! directly, so a commit in one window is what every window shows on its next frame.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use codepuppy_account::{
    AccountService, DomainError as AccountError, PkceCallback, RouteSelection, Snapshot as AccountSnapshot,
};
use codepuppy_contracts::entities::{
    AccountEpoch, CanonicalDirectory, EngineGeneration, ServerOwner, SessionId, WindowId, WorkspaceId,
};
use codepuppy_contracts::layout::LayoutKey;
use codepuppy_contracts::models::EngineModelRef;
use codepuppy_contracts::ports::{ClockPort, IdMintPort};
use codepuppy_contracts::primitives::{Redacted, RevisionToken};
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_contracts::settings::{CodePuppySettings, SettingsAuthority, SettingsWriteError};
use codepuppy_contracts::telemetry::StartupMilestone;
use codepuppy_models::{
    AccountFacts, Command as ModelsCommand, DomainError as ModelsError, ModelsService, RegistrationSource,
    Snapshot as ModelsSnapshot, preferred_model_ref,
};
use codepuppy_platform::web_surface::EpochWipeReport;
use codepuppy_platform::{EgressProxyHost, ProxyFence, SecretSource};
use codepuppy_session::{
    DomainError as SessionError, DraftKey, ReconcileOutcome, SessionService, Snapshot as SessionSnapshot,
};
use codepuppy_settings::{DomainError as SettingsError, Snapshot as SettingsSnapshot};
use codepuppy_storage::{AppStateFileStore, AppStateWriteError, DataRootWiper, app_state_revision};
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
use feature_models::{FeatureAction as ModelsAction, SendNotice};
use feature_settings::{FullSettingsAction as SettingsAction, SettingsSectionTab, SettingsTextField};

use crate::bindings::account::{self as account_binding, AccountGateway, GatewayError, NONCE_BYTES, VERIFIER_BYTES};
use crate::bindings::memory_worker::{MemoryDone, MemoryJob, MemoryPurpose, MemoryRequest, MemoryWorker};
use crate::bindings::models::{self as models_binding, SendResult, SendTarget};
use crate::bindings::settings::{self as settings_binding, DesktopSettings, SettingsEffect, WindowSettings};
use crate::bindings::settings_writer::{SettingsWriter, WriteDone, WriteJob};
use crate::bindings::status::{self as status_binding, StatusSummary};
use crate::bindings::workspace::{
    self as workspace_binding, DesktopMemory, DesktopWorkspaces, LexicalWorkspaces, MemoryPortsBox, SharedClock,
    WindowMemory,
};
use crate::composition::{AccountEpochSink, HostConfig, HostEnvironment, HostParts, SettingsPortsBox};

/// Window size of a real window, in points.
pub const WINDOW_SIZE: (f32, f32) = (960.0, 720.0);

/// Title of a headless window; nothing shows it.
const HEADLESS_TITLE: &str = "Code Puppy (headless)";

/// The page a window shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Surface {
    Models,
    Settings,
    Account,
    Workspace,
}

impl Surface {
    pub const ALL: [Surface; 4] = [Surface::Models, Surface::Settings, Surface::Account, Surface::Workspace];

    /// Accessibility key of the surface's navigation tab.
    pub const fn tab_key(self) -> &'static str {
        match self {
            Self::Models => "nav/models",
            Self::Settings => "nav/settings",
            Self::Account => "nav/account",
            Self::Workspace => "nav/workspace",
        }
    }

    pub fn from_tab_key(key: &str) -> Option<Surface> {
        Self::ALL.into_iter().find(|surface| surface.tab_key() == key)
    }

    const fn label(self) -> Message {
        match self {
            Self::Models => Message::NavModels,
            Self::Settings => Message::NavSettings,
            Self::Account => Message::NavAccount,
            Self::Workspace => Message::NavWorkspace,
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
}

struct HostCore {
    settings: Arc<DesktopSettings>,
    /// Settings actions run here, off the frame and input path.
    writer: SettingsWriter,
    models: ModelsService,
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
        let attached = outcome.attached?;
        let open = outcome.snapshot.open.into_iter().find(|open| open.id == attached.workspace)?;
        Some((open.id, open.directory))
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
    fn reset_after_data_clear(&mut self) {
        // A missing document reads as the defaults; a read failure leaves it unread and says so.
        let settings = self.settings.reload().unwrap_or_else(|_| self.settings.snapshot());
        self.sync_preference(&settings);
        // Missing engine facts are reported by the snapshot itself.
        self.models.refresh().ok();
        let keys: Vec<DraftKey> = self.session.snapshot().drafts.keys().cloned().collect();
        for key in keys {
            // Discarding a draft cannot fail.
            self.session.apply(codepuppy_session::Command::DiscardDraft { key }).ok();
        }
        for state in self.windows.values_mut() {
            state.memory = WindowMemory::default();
            state.text_drafts.clear();
            state.composing = None;
            state.preedit = None;
            state.transient = None;
            state.settings_error = None;
        }
        self.observe_memory(None);
        self.generation += 1;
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
            Surface::Models => feature_models::view(&self.models_props(window, state, settings)),
            Surface::Settings => feature_settings::view_full(&self.settings_props(state, settings)),
            Surface::Account => feature_account::view(&self.account_props(settings)),
            Surface::Workspace => {
                let directory = state.chat.as_ref().map_or(&self.default_directory, |chat| &chat.directory);
                feature_workspace::view(&workspace_binding::workspace_props(directory))
            }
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
            self.wave1.epoch_log.push(EpochPropagation { epoch: snapshot.epoch, models_epoch, wiped, revoked_tunnels });
        }
        self.generation += 1;
    }

    /// Asks for a fresh read of the memory for every window (or only `only`); the windows take it
    /// when it arrives.
    fn observe_memory(&mut self, only: Option<WindowId>) {
        self.submit_memory(MemoryPurpose::Observe(only), MemoryRequest::Read);
    }

    /// Opens the page a delivered link asks for in `window`.
    fn land(&mut self, window: WindowId, route: DeepLinkRoute) -> LinkOutcome {
        let Some((surface, section)) = workspace_binding::landing(&route) else {
            return LinkOutcome::NotConnected(window);
        };
        if let DeepLinkRoute::OpenChat { directory, session_id, prompt } = &route {
            if !self.open_chat(window, directory.as_deref(), session_id.clone()) {
                return LinkOutcome::Refused(window);
            }
            if let (Some(prompt), Some(key)) = (prompt, self.draft_key(window)) {
                // A refused edit leaves the draft as it was; the page still opens.
                models_binding::append_draft(&mut self.session, &key, prompt).ok();
            }
        }
        if let Some(state) = self.windows.get_mut(&window) {
            state.summary.surface = surface;
            if let Some(section) = section {
                state.section = section;
            }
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
        } = parts;
        let timeline = StartupTimeline::start(clock.monotonic());
        let settings = Arc::new(DesktopSettings::new(SettingsPortsBox::new(settings)));
        // A failed read leaves the document unread; the settings page says so.
        settings.reload().ok();
        let HostConfig { workspace: default_directory, account, catalog, locale } = config;
        let start_epoch = account.epoch;
        let mut models = ModelsService::new(registration, account.epoch);
        // Facts of the epoch the service was built for are accepted; nothing can be stale yet.
        models.apply(ModelsCommand::AccountFactsArrived(account)).ok();
        models.apply(ModelsCommand::CatalogChanged(catalog)).ok();
        // A catalog failure leaves the facts unknown, which the snapshot already says.
        models.refresh().ok();
        let writer = SettingsWriter::start(Arc::clone(&settings));
        let restoring = restored.auth.is_some();
        let pending_nonce = restored.pending_sign_in.as_ref().map(|pending| pending.state_nonce.clone());
        let account_host = HostEnvironment::registry().map(|registry| {
            let service = AccountService::new(
                credentials,
                Box::new(SharedClock(Arc::clone(&clock))),
                registry,
                tier,
                start_epoch,
            );
            let snapshot = service.restore_signed_in(restored);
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
        };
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
            },
        );
        core.generation += 1;
        core.observe_memory(Some(window));
        WindowShell { host: self.clone(), window }
    }

    /// Closes `window`: it detaches from its workspace and every draft it composed is discarded.
    pub fn close_window(&self, window: WindowId) {
        let mut core = self.core.borrow_mut();
        core.windows.remove(&window);
        core.wave1.deep_links.window_gone(window);
        // Detaching a closed window from every workspace cannot fail.
        core.workspaces.handle(WorkspaceCommand::CloseWindow { window }).ok();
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
        core.models.replace_source(source).cloned()
    }

    /// Selects the surface whose navigation tab is `key`.
    pub fn select_tab(&self, window: WindowId, key: &str) {
        if let Some(surface) = Surface::from_tab_key(key) {
            self.set_surface(window, surface);
        }
    }

    pub fn set_surface(&self, window: WindowId, surface: Surface) {
        let mut core = self.core.borrow_mut();
        if let Some(state) = core.windows.get_mut(&window) {
            state.summary.surface = surface;
        }
        core.generation += 1;
    }

    /// Runs a closed command in `window`.
    pub fn run_command(&self, window: WindowId, command: Command) -> Result<(), HostError> {
        match command {
            Command::SurfaceConversation | Command::SurfaceModels => self.set_surface(window, Surface::Models),
            Command::SurfaceSettings => self.set_surface(window, Surface::Settings),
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
            Command::WorkspaceChoose
            | Command::SurfaceCustomization
            | Command::SurfaceAutomations
            | Command::ConversationStop
            | Command::ApprovalAllowOnce
            | Command::ApprovalAllowAlways
            | Command::ApprovalDeny
            | Command::ApprovalDismiss
            | Command::AutomationRunNow
            | Command::CustomizationRefresh
            | Command::ModelsCustomAdd => return Err(HostError::NotConnected(command)),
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
        // Every queued settings and memory write lands before the writers count as drained.
        let ready = core.writer.finish();
        core.absorb(ready);
        let ready = core.wave1.memory.finish();
        core.absorb_memory(ready);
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
                let removed = core.wave1.wiper.wipe(&authorization).is_ok();
                core.reset_after_data_clear();
                removed
            }
        };
        let phase = core.wave1.clear.finish(authorization, wiped)?.clone();
        core.publish_account();
        Ok(phase)
    }

    /// A press on the models page.
    pub fn models_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let action = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            let settings = core.settings.shared_snapshot();
            feature_models::intent_action(&core.models_props(window, state, &settings), intent)
        };
        match action {
            Some(action) => self.models_action(window, action),
            None => Ok(()),
        }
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
                if models_binding::reconcile(&mut core.session, &key, prompts)? == Some(ReconcileOutcome::Accepted) {
                    core.mark(StartupMilestone::FirstMessageAdmitted);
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
                if admitted {
                    core.mark(StartupMilestone::FirstMessageAdmitted);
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
        core.absorb_memory(ready) || settings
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
    }

    /// Memory jobs queued and not yet absorbed.
    pub fn pending_memory_jobs(&self) -> usize {
        self.core.borrow().wave1.memory.pending()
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
        let typing = {
            let core = self.core.borrow();
            let on_models = core.windows.get(&window).is_some_and(|state| state.summary.surface == Surface::Models);
            on_models && focused == Some(feature_models::DRAFT_KEY)
        };
        if !typing {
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
        let (typing, registry) = {
            let core = self.core.borrow();
            let on_models = core.windows.get(&window).is_some_and(|state| state.summary.surface == Surface::Models);
            let settings = core.settings.shared_snapshot();
            let registry = match &settings.ui {
                Some(ui) => CommandRegistry::from_overrides(&ui.value.keybinds),
                None => CommandRegistry::with_defaults(),
            };
            (on_models && focused == Some(feature_models::DRAFT_KEY), registry)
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
            Surface::Workspace => render_node(&page, context, ignore),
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
