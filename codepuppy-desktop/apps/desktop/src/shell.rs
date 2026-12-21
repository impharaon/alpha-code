//! Multi-window desktop host. One [`DesktopHost`] per channel data root owns the settings,
//! models and session services; every window is a [`WindowShell`] (Rune state) over it with
//! its own surface, theme, picker and draft. Windows render the services' published snapshots
//! directly, so a commit in one window is what every window shows on its next frame.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use codepuppy_contracts::entities::WindowId;
use codepuppy_contracts::models::EngineModelRef;
use codepuppy_contracts::ports::{ClockPort, IdMintPort};
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_contracts::settings::{CodePuppySettings, SettingsAuthority, SettingsWriteError};
use codepuppy_contracts::telemetry::StartupMilestone;
use codepuppy_models::{
    AccountFacts, Command as ModelsCommand, DomainError as ModelsError, ModelsService, RegistrationSource,
    Snapshot as ModelsSnapshot, preferred_model_ref,
};
use codepuppy_session::{
    DomainError as SessionError, DraftKey, ReconcileOutcome, SessionService, Snapshot as SessionSnapshot,
};
use codepuppy_settings::{DomainError as SettingsError, Snapshot as SettingsSnapshot};
use codepuppy_ui::host::{App, AppSpec, Cx, El, Env, Ime, Key, KeyEvent, KeyPlatform, Runtime, Tx};
use codepuppy_ui::{
    Command, CommandRegistry, DesktopTheme, I18nCatalog, Locale, Message, NavTab, Node, RenderContext, StartupTimeline,
    ThemeChoice, UiIntent, app_frame, render_node,
};
use feature_models::{FeatureAction as ModelsAction, SendNotice};
use feature_settings::FeatureAction as SettingsAction;

use crate::bindings::models::{self as models_binding, SendResult, SendTarget};
use crate::bindings::settings::{self as settings_binding, DesktopSettings, SettingsEffect};
use crate::bindings::settings_writer::{SettingsWriter, WriteDone, WriteJob};
use crate::bindings::status::{self as status_binding, StatusSummary};
use crate::composition::{HostConfig, HostPorts, SettingsPortsBox, Workspace};

/// Window size of a real window, in points.
pub const WINDOW_SIZE: (f32, f32) = (960.0, 720.0);

/// Title of a headless window; nothing shows it.
const HEADLESS_TITLE: &str = "Code Puppy (headless)";

/// The page a window shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Surface {
    Models,
    Settings,
}

impl Surface {
    pub const ALL: [Surface; 2] = [Surface::Models, Surface::Settings];

    /// Accessibility key of the surface's navigation tab.
    pub const fn tab_key(self) -> &'static str {
        match self {
            Self::Models => "nav/models",
            Self::Settings => "nav/settings",
        }
    }

    pub fn from_tab_key(key: &str) -> Option<Surface> {
        Self::ALL.into_iter().find(|surface| surface.tab_key() == key)
    }

    const fn label(self) -> Message {
        match self {
            Self::Models => Message::NavModels,
            Self::Settings => Message::NavSettings,
        }
    }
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
}

struct WindowState {
    summary: WindowSummary,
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
    workspace: Workspace,
    locale: Locale,
    windows: BTreeMap<WindowId, WindowState>,
    timeline: StartupTimeline,
    published_preference: Option<Option<EngineModelRef>>,
    generation: u64,
}

impl HostCore {
    fn draft_key(&self, window: WindowId) -> DraftKey {
        DraftKey { window, workspace: self.workspace.id.clone(), session: None }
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
                }
                SettingsEffect::Refused(code) => state.settings_error = Some(code),
            }
        }
        self.sync_preference(&published);
        self.generation += 1;
        true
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

    fn page(&self, window: WindowId, settings: &SettingsSnapshot) -> Option<Node> {
        let state = self.windows.get(&window)?;
        let models = self.models.snapshot();
        Some(match state.summary.surface {
            Surface::Models => feature_models::view(&self.models_props(window, state, settings)),
            Surface::Settings => feature_settings::view(&settings_binding::props(
                settings,
                models,
                state.summary.theme,
                state.settings_error,
            )),
        })
    }

    fn models_props(
        &self,
        window: WindowId,
        state: &WindowState,
        settings: &SettingsSnapshot,
    ) -> feature_models::ViewProps {
        let models = self.models.snapshot();
        // A blocked-send notice is shown only while the models domain still blocks for it.
        let transient = state.transient.filter(|notice| match notice {
            SendNotice::Blocked(reason) => models.send_block == Some(*reason),
            _ => true,
        });
        models_binding::props(
            models,
            self.session.snapshot(),
            &self.draft_key(window),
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
    /// Builds the services from `ports` and reads the settings document and engine facts once.
    pub fn new(ports: HostPorts, config: HostConfig) -> DesktopHost {
        let HostPorts { settings, registration, prompts, clock, ids } = ports;
        let timeline = StartupTimeline::start(clock.monotonic());
        let settings = Arc::new(DesktopSettings::new(SettingsPortsBox::new(settings)));
        // A failed read leaves the document unread; the settings page says so.
        settings.reload().ok();
        let HostConfig { workspace, account, catalog, locale } = config;
        let mut models = ModelsService::new(registration, account.epoch);
        // Facts of the epoch the service was built for are accepted; nothing can be stale yet.
        models.apply(ModelsCommand::AccountFactsArrived(account)).ok();
        models.apply(ModelsCommand::CatalogChanged(catalog)).ok();
        // A catalog failure leaves the facts unknown, which the snapshot already says.
        models.refresh().ok();
        let writer = SettingsWriter::start(Arc::clone(&settings));
        let mut core = HostCore {
            settings,
            writer,
            models,
            session: SessionService::new(),
            prompts,
            clock,
            ids,
            workspace,
            locale,
            windows: BTreeMap::new(),
            timeline,
            published_preference: None,
            generation: 0,
        };
        let snapshot = core.settings.shared_snapshot();
        core.sync_preference(&snapshot);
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
        core.windows.insert(
            window,
            WindowState {
                summary,
                transient: None,
                settings_error: None,
                preedit: None,
                presented: None,
                rendered_generation: 0,
            },
        );
        core.generation += 1;
        WindowShell { host: self.clone(), window }
    }

    /// Closes `window` and discards its draft.
    pub fn close_window(&self, window: WindowId) {
        let mut core = self.core.borrow_mut();
        let key = core.draft_key(window);
        core.windows.remove(&window);
        // Discarding a draft cannot fail.
        core.session.apply(codepuppy_session::Command::DiscardDraft { key }).ok();
        core.generation += 1;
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

    pub fn draft_key(&self, window: WindowId) -> DraftKey {
        self.core.borrow().draft_key(window)
    }

    /// The draft of `window`, verbatim.
    pub fn draft(&self, window: WindowId) -> String {
        let core = self.core.borrow();
        models_binding::draft_text(core.session.snapshot(), &core.draft_key(window)).to_owned()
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
            // Workspace choice and sign-in arrive with their domains.
            Command::WorkspaceChoose | Command::AccountSignIn => {}
        }
        Ok(())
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
            let props =
                settings_binding::props(&settings, core.models.snapshot(), state.summary.theme, state.settings_error);
            feature_settings::intent_action(&props, intent)
        };
        match action {
            Some(action) => self.settings_action(window, action),
            None => Ok(()),
        }
    }

    /// Forwards a models page action to the models and session domains.
    pub fn models_action(&self, window: WindowId, action: ModelsAction) -> Result<(), HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        if !core.windows.contains_key(&window) {
            return Err(HostError::UnknownWindow);
        }
        core.mark(StartupMilestone::InputReady);
        core.generation += 1;
        let key = core.draft_key(window);
        let settings = core.settings.shared_snapshot();
        let delivery = match action {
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
        let target = SendTarget { key: &key, directory: &core.workspace.directory, delivery };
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

    /// Forwards a settings page action to the settings domain (the theme stays in the window).
    pub fn settings_action(&self, window: WindowId, action: SettingsAction) -> Result<(), HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        core.mark(StartupMilestone::InputReady);
        let current = core.settings.shared_snapshot();
        let state = core.windows.get_mut(&window).ok_or(HostError::UnknownWindow)?;
        // The theme is the window's own choice; nothing is written.
        if let SettingsAction::SetTheme(choice) = action {
            state.summary.theme = choice;
            core.generation += 1;
            return Ok(());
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

    /// Routes an input method event: while the draft has focus, the open composition shows in
    /// the draft without being part of it, and committed text is appended to it. Any other
    /// event, or one while the draft lacks focus, is not this window's.
    pub fn handle_ime(&self, window: WindowId, event: &Ime, focused: Option<&str>) -> bool {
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

    /// Routes a key: typed text and backspace edit the draft while it has focus; other keys
    /// run the command bound to them in the user's keybinds.
    pub fn handle_key(&self, window: WindowId, event: &KeyEvent, focused: Option<&str>) -> bool {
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
        let plain = !(event.mods.cmd || event.mods.ctrl || event.mods.alt || event.mods.logo);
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
        let settings = core.settings.shared_snapshot();
        let ui = ui_value(&settings);
        let status = status_binding::view(&status_binding::summary(core.models.snapshot(), &settings));
        let page = core.page(window, &settings);
        let generation = core.generation;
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
        state.presented = Some(Presented {
            surface: summary.surface,
            theme,
            system_dark: env.system_dark,
            settings: settings.ui.clone(),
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

/// Redraws a window when another window or a background requester changed what it shows.
fn window_poll(shell: &mut WindowShell, _seconds: f64, _tx: &mut Tx) -> bool {
    shell.host.poll_settings();
    shell.host.is_stale(shell.window)
}

/// Input method events for the draft the window draws itself.
fn window_ime(shell: &mut WindowShell, event: &Ime, tx: &mut Tx) -> bool {
    shell.host.handle_ime(shell.window, event, tx.focused())
}

/// Keys no focused control handled, or every key while nothing has focus.
fn window_key(shell: &mut WindowShell, event: &KeyEvent, tx: &mut Tx) -> bool {
    shell.host.handle_key(shell.window, event, tx.focused())
}
