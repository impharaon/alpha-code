//! Settings use cases: settings writes, the memory editor, the capability document, app-shell state and
//! the data clear.
//!
//! A clear a window presses for never holds up a frame: engines and terminals are ended, credentials
//! forgotten and the data root emptied on a background lane, step by step, and the host moves on when a
//! step ended. [`DesktopHost::begin_clear`], [`DesktopHost::report_clear`] and
//! [`DesktopHost::complete_clear`] are the same clear for callers off the frame, which may wait.

use std::time::{Duration, Instant};

use codepuppy_contracts::entities::EnginePurpose;
use codepuppy_settings::CapabilityDocument;
use codepuppy_workspace::WipeAuthorization;

use super::settings_writer::DesktopCapabilities;
use super::sidecar_answers::ShutAnswers;
use super::*;
use crate::runtime::ResourceKind;

/// How long a pressed clear waits for what still writes before it gives up with nothing removed, and
/// again for what was started while it removed.
const CLEAR_WITHIN: Duration = Duration::from_secs(20);
/// The pause between two looks at whether everything has come to rest.
const CLEAR_RECHECK: Duration = Duration::from_millis(20);
/// How long terminals may take to end once a data clear closed them.
const TERMINALS_WITHIN: Duration = Duration::from_secs(3);
/// What a window shows when the clear it pressed for did not finish; [`DesktopHost::clear_phase`] says
/// what it stopped at.
const CLEAR_FAILED: HostError = HostError::OperationRefused(codepuppy_ui::Message::AutomationRunFailed);

/// A clear a window pressed for, and what has to end before anything is removed.
#[derive(Clone)]
struct PressedClear {
    window: WindowId,
    generation: ClearGeneration,
    level: ClearLevel,
    /// When the step under way gives up.
    until: Instant,
    engine: Option<Arc<LazyEngine>>,
    /// Only a data clear ends the terminals; signing out leaves the user's shells alone.
    pty: Option<Arc<dyn PtySupervisor>>,
    /// Keeps the questions of engines out until a data clear ended, whichever way. What an engine asked
    /// before that is still answered, and the answer may write.
    answers: Option<Arc<ShutAnswers>>,
    /// Whether the credentials are gone; `None` until they were asked to go.
    credentials: Option<bool>,
}

impl PressedClear {
    /// Ends the engines and terminals and waits for their end, and for the last answer an engine was
    /// given, until the step gives up. Returns whether none is left. Off the frame only.
    fn quiesce(&self) -> bool {
        let engines = self.engine.as_ref().is_none_or(|engine| engines_ended(engine, self.until));
        let terminals = self.pty.as_ref().is_none_or(|pty| pty.shutdown(self.until) == 0);
        let answers = self.answers.as_ref().is_none_or(|answers| answers.drained(self.until));
        engines && terminals && answers
    }
}

/// Stops every engine of this host, whatever holds it, and waits for its end until `until`. The keys
/// stay, so the next request starts a new one. Off the frame only.
fn engines_ended(engine: &LazyEngine, until: Instant) -> bool {
    let registry = engine.registry();
    loop {
        registry.tick();
        for purpose in [EnginePurpose::Interactive, EnginePurpose::Automation] {
            if let Ok(key) = engine.key(purpose)
                && let Some(running) = registry.view(&key)
            {
                registry.retire(&key, running.generation);
            }
        }
        if registry.is_dormant(ResourceKind::Engine) {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(CLEAR_RECHECK);
    }
}

/// The one authorization of a wipe: held where the step that wipes and the one that settles both reach
/// it, also when the worker ended in between.
type HeldWipe = Arc<Mutex<Option<WipeAuthorization>>>;

impl HostCore {
    pub(super) fn settings_props(
        &self,
        state: &WindowState,
        settings: &SettingsSnapshot,
    ) -> feature_settings::ViewProps {
        let window = WindowSettings {
            section: state.section,
            theme: state.summary.theme,
            last_error: state.settings_error.error().copied(),
            memory: settings_binding::memory_view(&state.memory),
            capability: self.settings_writer.capability.view(state.text_drafts.get(&SettingsTextField::Capability)),
            clearing: self.is_clearing(),
            text_drafts: state.text_drafts.clone(),
            composing: state.composing.clone(),
        };
        let models = self.models.snapshot_for(state.selected_model.as_ref(), state.selected_variant.as_ref());
        settings_binding::props(settings, &models, window)
    }

    // ── the capability document ──────────────────────────────────────────────────────────────

    /// Reads the capability document in the background; every window takes it when it arrives. A lane
    /// that is full leaves what is shown, and opening the section again asks again.
    fn observe_capability(&mut self) {
        let Some(service) = self.settings_writer.capability.service() else { return };
        let read = move || -> HostApply {
            let found = service.read_document().map_err(|error| error.code());
            Box::new(move |core, _, _| {
                core.capability_read(found, None);
                None
            })
        };
        self.submit_lane_work(None, LaneName::Host, read).ok();
    }

    /// The document as it is stored now. `settled` is the window whose own save was just answered: its
    /// text is an edit of this document from now on.
    fn capability_read(
        &mut self,
        found: Result<CapabilityDocument, codepuppy_contracts::settings::SettingsWriteError>,
        settled: Option<WindowId>,
    ) {
        let mut typing = self.windows.ids();
        typing.retain(|window| {
            let state = self.windows.get(window);
            Some(*window) != settled
                && state.is_some_and(|state| state.text_drafts.contains_key(&SettingsTextField::Capability))
        });
        self.settings_writer.capability.read(found, typing);
        self.generation += 1;
    }

    /// Stores `text` as the capability document, on behalf of `window`. The window keeps its text until
    /// the save lands; a refused one stays as typed and the page says why.
    fn save_capability(&mut self, window: WindowId, text: String) -> Result<(), HostError> {
        let unread =
            HostError::Settings(SettingsError::Write(codepuppy_contracts::settings::SettingsWriteError::ReadFailed));
        let desk = &mut self.settings_writer.capability;
        if desk.is_saving(window) {
            // One text at a time: the window keeps what it typed since and saves it after.
            return Err(TaskSubmitError::QueueFull.into());
        }
        let Some(service) = desk.service() else { return Err(unread) };
        let Some(base) = desk.begin_save(window, &text) else { return Err(unread) };
        let seq = self.settings_writer.number_edit();
        if let Some(state) = self.windows.get_mut(&window) {
            state.text_drafts.insert(SettingsTextField::Capability, text.clone());
        }
        let save = move || -> HostApply {
            let saved = service.replace(&base, &text).map(|_| ()).map_err(|error| error.code());
            let found = service.read_document().map_err(|error| error.code());
            Box::new(move |core, _, _| {
                core.settings_writer.capability.save_ended(window);
                if let Some(state) = core.windows.get_mut(&window) {
                    match saved {
                        Ok(()) => {
                            state.settings_error.committed(seq);
                            // What was typed since stays, as an edit of the document that was saved.
                            if state.text_drafts.get(&SettingsTextField::Capability) == Some(&text) {
                                state.text_drafts.remove(&SettingsTextField::Capability);
                            }
                        }
                        Err(code) => state.settings_error.refused(seq, code),
                    }
                }
                core.capability_read(found, Some(window));
                None
            })
        };
        // Whether it landed is not known when the worker ended first: the document is read again.
        let ended = move |core: &mut HostCore, _: &ReceiptTag| {
            core.settings_writer.capability.save_ended(window);
            core.observe_capability();
        };
        let queued = self.submit_lane_work_or(Some(window), LaneName::Host, ended, save);
        if queued.is_err() {
            self.settings_writer.capability.save_ended(window);
        }
        self.generation += 1;
        queued.map_err(HostError::from)
    }

    // ── the pressed clear ────────────────────────────────────────────────────────────────────

    fn is_clearing(&self) -> bool {
        matches!(
            self.app.clear.phase(),
            ClearPhase::Quiescing { .. } | ClearPhase::ReadyToWipe { .. } | ClearPhase::Wiping { .. }
        )
    }

    /// Starts the clear `window` pressed for and returns at once.
    fn press_clear(&mut self, window: WindowId, level: ClearLevel) -> Result<(), HostError> {
        let within = u64::try_from(CLEAR_WITHIN.as_millis()).unwrap_or(u64::MAX);
        let generation = self.app.clear.begin(level, self.clock.monotonic(), within)?;
        // A prompt that waits for an engine is not sent: its draft stays, and no engine is held for it.
        self.server.starting.clear();
        let clear = PressedClear {
            window,
            generation,
            level,
            until: Instant::now() + CLEAR_WITHIN,
            engine: self.server.engine.clone(),
            pty: self.workspace.pty.clone().filter(|_| level == ClearLevel::Data),
            answers: (level == ClearLevel::Data).then(|| Arc::new(self.answering.shut())),
            credentials: None,
        };
        self.generation += 1;
        self.quiesce_for(clear, Duration::ZERO).map_err(HostError::from)
    }

    /// Ends what `clear` waits for, after `pause`, on the engine lane: a poll drains that one last, so
    /// everything the other lanes had finished by then is applied when the step is.
    fn quiesce_for(&mut self, clear: PressedClear, pause: Duration) -> Result<(), TaskSubmitError> {
        let (window, generation) = (clear.window, clear.generation);
        let step = move || -> HostApply {
            std::thread::sleep(pause);
            let quiet = clear.quiesce();
            Box::new(move |core, _, _| core.clear_quiesced(clear, quiet))
        };
        let ended = move |core: &mut HostCore, _: &ReceiptTag| {
            core.app.clear.report_failed(generation, ClearSubsystem::EngineSidecars).ok();
        };
        let queued = self.submit_lane_work_or(Some(window), LaneName::Engine, ended, step);
        if queued.is_err() {
            self.app.clear.cancel(generation).ok();
        }
        queued
    }

    /// Whether anything of this host still runs that could write to the data root.
    fn is_writing(&mut self) -> bool {
        let ready = self.settings_writer.drain();
        self.absorb(ready);
        let ready = self.app.memory.drain();
        self.absorb_memory(ready);
        self.settings_writer.pending() + self.app.memory.pending() > 0
            || !self.server.starting.is_empty()
            || LaneName::ALL.into_iter().any(|lane| self.lane(lane).pending() > 0)
            || self.server.engine.as_ref().is_some_and(|engine| !engine.registry().is_dormant(ResourceKind::Engine))
    }

    /// The engines and terminals of `clear` ended, or did not. The writes queued before land first; once
    /// nothing is left the coordinator hands out the wipe.
    fn clear_quiesced(&mut self, clear: PressedClear, quiet: bool) -> Option<HostError> {
        let writing = self.is_writing();
        if quiet && writing && Instant::now() < clear.until {
            return self.quiesce_for(clear, CLEAR_RECHECK).err().map(|_| CLEAR_FAILED);
        }
        self.generation += 1;
        let (generation, now) = (clear.generation, self.clock.monotonic());
        for (subsystem, drained) in [
            (ClearSubsystem::EngineSidecars, quiet),
            (ClearSubsystem::PackageStore, !writing),
            (ClearSubsystem::BackgroundWriters, !writing),
        ] {
            if !drained {
                self.app.clear.report_failed(generation, subsystem).ok();
                return Some(CLEAR_FAILED);
            }
            // Refused when the deadline of the clear passed meanwhile: then nothing is authorized below.
            self.app.clear.report_drained(generation, subsystem, now).ok();
        }
        let Ok(authorization) = self.app.clear.authorize_wipe(generation) else { return Some(CLEAR_FAILED) };
        if let Some(engine) = &self.server.engine {
            // The turns ended with their engines and hold nothing any more.
            engine.running_turns().iter().for_each(|session| engine.work_settled(session));
        }
        if let Some(answers) = &clear.answers {
            answers.data_root_emptied();
        }
        let clear = PressedClear { until: Instant::now() + CLEAR_WITHIN, ..clear };
        self.wipe_for(clear, Arc::new(Mutex::new(Some(authorization))), Duration::ZERO)
    }

    /// Forgets the credentials and, for a data clear, empties the data root, off the frame.
    fn wipe_for(&mut self, mut clear: PressedClear, held: HeldWipe, pause: Duration) -> Option<HostError> {
        if clear.level == ClearLevel::Data {
            // The ledger is a database this host holds open; nothing of it may be written back.
            self.reopen_extensions(self.extensions.source.unopened());
            // The terminals have ended: one that runs after this was opened since.
            self.release_terminals();
        }
        let account = self.account.host.as_ref().map(|account| Arc::clone(&account.service));
        let (wiper, wiping, ending, window) =
            (self.app.wiper.clone(), Arc::clone(&held), Arc::clone(&held), clear.window);
        let answers = clear.answers.clone();
        let step = move || -> HostApply {
            std::thread::sleep(pause);
            let quiet = clear.quiesce();
            if clear.credentials.is_none() {
                let gone = |account: Arc<AccountService>| account.forget_all_credentials().persisted.is_ok();
                clear.credentials = Some(account.is_some_and(gone));
            }
            if let Some(authorization) = wiping.lock().unwrap_or_else(PoisonError::into_inner).as_ref()
                && authorization.level() == ClearLevel::Data
            {
                // What could not go, or came back meanwhile, is met again by the last look below.
                wiper.wipe(authorization).ok();
            }
            Box::new(move |core, _, _| core.clear_wiped(clear, wiping, quiet))
        };
        let ended = move |core: &mut HostCore, _: &ReceiptTag| {
            core.settle_clear(&ending, false, false);
            drop(answers);
        };
        let queued = self.submit_lane_work_or(Some(window), LaneName::Engine, ended, step);
        queued.is_err().then(|| self.settle_clear(&held, false, false)).flatten()
    }

    /// The step that wipes ended. Whatever a window started meanwhile lands first and is wiped too; the
    /// last wipe runs here, over what is then next to nothing, so nothing can come between it and the
    /// first-run state the windows show.
    fn clear_wiped(&mut self, clear: PressedClear, held: HeldWipe, quiet: bool) -> Option<HostError> {
        let writing =
            clear.level == ClearLevel::Data && (self.is_writing() || !self.workspace.running_terminals.is_empty());
        if quiet && writing && Instant::now() < clear.until {
            return self.wipe_for(clear, held, CLEAR_RECHECK);
        }
        self.settle_clear(&held, clear.credentials == Some(true), quiet && !writing)
    }

    /// Ends the clear whose authorization is `held`. Returns why, when it did not do all of it.
    fn settle_clear(&mut self, held: &HeldWipe, credentials_gone: bool, quiet: bool) -> Option<HostError> {
        let authorization = held.lock().unwrap_or_else(PoisonError::into_inner).take()?;
        let ended = self.wipe_and_publish(authorization, credentials_gone, quiet);
        (!matches!(ended, Ok(ClearPhase::Completed { .. }))).then_some(CLEAR_FAILED)
    }

    /// Wipes what `authorization` allows, shows every window what is left and tells every subscriber of
    /// the account. `quiet` is whether nothing could write any more.
    fn wipe_and_publish(
        &mut self,
        authorization: WipeAuthorization,
        credentials_gone: bool,
        quiet: bool,
    ) -> Result<ClearPhase, HostError> {
        if let Some(account) = self.account.host.as_mut() {
            account.pending_nonce = None;
        }
        let wiped = match authorization.level() {
            ClearLevel::Credentials => credentials_gone,
            ClearLevel::Data => {
                // The extensions ledger is a database the host holds open: it is closed before the
                // wipe, so nothing of it survives or is written back, and opened clean after.
                self.reopen_extensions(self.extensions.source.unopened());
                let removed = self.app.wiper.wipe(&authorization).is_ok();
                // A pressed clear has waited for the terminals already and does not wait here again.
                let terminals_ended =
                    self.reset_after_data_clear(if quiet { TERMINALS_WITHIN } else { Duration::ZERO });
                removed && terminals_ended && quiet
            }
        };
        self.generation += 1;
        let phase = self.app.clear.finish(authorization, wiped)?.clone();
        self.publish_account();
        self.answer_after_clear();
        Ok(phase)
    }

    /// Lets engines ask again once no clear of [`DesktopHost::begin_clear`] runs any more.
    fn answer_after_clear(&mut self) {
        if !self.is_clearing() {
            self.app.answers_shut = None;
        }
    }

    /// Gives back the terminals of every window, each ending what runs in it.
    fn release_terminals(&mut self) {
        for window in self.windows.ids() {
            for held in self.windows.leases_of(window) {
                let release = WorkspaceCommand::ReleaseLease {
                    workspace: held.workspace,
                    lease: held.lease.lease_id,
                    generation: held.lease.generation,
                };
                // A session that could not be released is still the supervisor's, which ends it below.
                self.workspace.service.handle(release).ok();
                self.windows.lease_released(&held.lease);
            }
        }
        self.workspace.running_terminals.clear();
    }

    /// Rebuilds every domain after the data root was wiped, from what is on disk now: settings,
    /// models, account (by the caller's publish), cloud, session, permissions, extensions,
    /// workspace, preview and automation. Nothing held from before the clear is written back, and what
    /// ran in a terminal ends. Returns whether every terminal did `within` the time they get.
    pub(super) fn reset_after_data_clear(&mut self, within: Duration) -> bool {
        self.release_terminals();
        let terminals_ended = self.workspace.pty.as_ref().is_none_or(|pty| pty.shutdown(Instant::now() + within) == 0);
        // A missing document reads as the defaults; a read failure leaves it unread and says so.
        let settings = self.settings.reload().unwrap_or_else(|_| self.settings.snapshot());
        // Models: a fresh domain over the same registrations; the custom endpoint file is gone.
        let epoch = self.account.published_epoch;
        let mut models = ModelsService::new(Box::new(SharedRegistration(Arc::clone(&self.registration))), epoch);
        // Facts of an earlier epoch are refused; the publish after the clear brings the current ones.
        models.apply(ModelsCommand::AccountFactsArrived(self.start_account.clone())).ok();
        models.apply(ModelsCommand::CatalogChanged(self.catalog.clone())).ok();
        // Missing engine facts are reported by the snapshot itself.
        models.refresh().ok();
        self.models = models;
        self.published_preference = None;
        self.sync_preference(&settings);
        self.custom.pending = None;
        self.custom.error = None;
        self.load_custom_providers();
        // Session: drafts, timelines, submissions and scroll positions all go.
        self.session = SessionService::new();
        if let Some(bindings) = self.trusted.clone() {
            self.session.apply(codepuppy_session::Command::SetTrustedToolBindings { bindings }).ok();
        }
        // Permissions: no pending request or receipt survives.
        let desk = ApprovalDesk::new(self.fence(), Some(self.approvals.journal.clone()));
        self.approvals.view = ApprovalsView::of(&desk);
        self.approvals.desk = Arc::new(Mutex::new(desk));
        self.approvals.fence_due = None;
        // Extensions: the ledger opens clean.
        self.reopen_extensions(self.extensions.source.open());
        // Automation and cloud read their (now empty) ledgers again.
        let view = {
            let mut host = self.automations();
            host.reload();
            host.view()
        };
        self.automation.view = view;
        self.automation.reports.clear();
        self.cloud.reset();
        // Workspace and preview: facts, local listings and open previews go.
        self.workspace.facts.clear();
        // Reads and views asked for before the clear are dropped; the closes below are kept so the
        // native views go.
        self.previews.effects.clear();
        let windows: Vec<WindowId> = self.windows.ids();
        for window in &windows {
            // A window with nothing open has nothing to close.
            self.preview(codepuppy_preview::Command::Close { window: *window }).ok();
        }
        for state in self.windows.values_mut() {
            state.reset_after_data_clear();
        }
        self.observe_memory(None);
        self.settings_writer.capability.reset();
        if self.windows.values().any(|state| state.section == SettingsSectionTab::Permissions) {
            self.observe_capability();
        }
        self.generation += 1;
        terminals_ended
    }
}

impl DesktopHost {
    /// Connects the editor of this data root's capability document (`config.jsonc`), the one
    /// [`crate::Composition::capability_service`] builds. Until then the settings page offers none.
    /// Nothing is read here: the document is read when a window opens its section.
    pub fn connect_capability_editor(&self, service: DesktopCapabilities) {
        self.core.borrow_mut().settings_writer.capability.connect(service);
    }

    /// Re-reads the settings document (after a background requester committed) and republishes.
    pub fn reload_settings(&self) -> Result<SettingsSnapshot, SettingsError> {
        let mut core = self.core.borrow_mut();
        let snapshot = core.settings.reload()?;
        core.sync_preference(&snapshot);
        core.generation += 1;
        Ok(snapshot)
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
    pub(super) fn write_memory(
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
        state.memory.refused.clear();
        core.submit_memory(MemoryPurpose::Write(window), request);
        core.generation += 1;
        Ok(())
    }

    /// The last memory write of `window` refused for a reason other than a conflict.
    pub fn memory_refusal(&self, window: WindowId) -> Option<codepuppy_workspace::MemoryError> {
        self.core.borrow().windows.get(&window).and_then(|state| state.memory.refused.error().cloned())
    }

    /// The app-shell state as stored.
    pub fn app_state(&self) -> Result<AppStateDocument, codepuppy_contracts::storage::StorageFailure> {
        self.core.borrow().app.app_state.read()
    }

    /// Applies an app-shell state change against what is stored now.
    pub fn apply_app_state(&self, command: AppStateCommand) -> Result<(), HostError> {
        let core = self.core.borrow();
        let store = &core.app.app_state;
        let document = store.read().map_err(|failure| HostError::AppState(AppStateWriteError::Read(failure)))?;
        store.apply(app_state_revision(&document), command)?;
        Ok(())
    }

    /// Where the data clear is.
    pub fn clear_phase(&self) -> ClearPhase {
        self.core.borrow().app.clear.phase().clone()
    }

    /// Starts a clear of `level`. The host's own background writers (settings and memory) are
    /// drained here; the engine and the package store report for themselves before `deadline_ms`. What
    /// an engine asked before a data clear is answered first: an answer that is not given before
    /// `deadline_ms` may still write, so the clear ends there with nothing removed.
    pub fn begin_clear(&self, level: ClearLevel, deadline_ms: u64) -> Result<ClearGeneration, HostError> {
        let until = Instant::now() + Duration::from_millis(deadline_ms);
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let generation = core.app.clear.begin(level, core.clock.monotonic(), deadline_ms)?;
        if level == ClearLevel::Data {
            let shut = core.answering.shut();
            if !shut.drained(until) {
                core.app.clear.report_failed(generation, ClearSubsystem::EngineSidecars)?;
                core.generation += 1;
                return Err(CLEAR_FAILED);
            }
            core.app.answers_shut = Some(shut);
        }
        // Every queued settings, memory, policy, approval, automation, extensions and endpoint
        // write lands before the writers count as drained, and every accepted prompt has been
        // handed to the engine, which reports for itself.
        let ready = core.settings_writer.finish();
        core.absorb(ready);
        let ready = core.app.memory.finish();
        core.absorb_memory(ready);
        core.finish_all();
        let now = core.clock.monotonic();
        let reported = core.app.clear.report_drained(generation, ClearSubsystem::BackgroundWriters, now).map(|_| ());
        core.answer_after_clear();
        core.generation += 1;
        reported?;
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
        let reported = if drained {
            core.app.clear.report_drained(generation, subsystem, now)
        } else {
            core.app.clear.report_failed(generation, subsystem)
        };
        let reported = reported.cloned();
        core.answer_after_clear();
        core.generation += 1;
        Ok(reported?)
    }

    /// Wipes once every writer drained: the clear refuses before that. A credentials clear drops
    /// every credential in memory and on disk and starts a new account epoch. A data clear also
    /// removes everything inside the data root, and nothing outside it, then shows every window
    /// the first-run state: default settings, no memory, no typed drafts.
    pub fn complete_clear(&self, generation: ClearGeneration) -> Result<ClearPhase, HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let now = core.clock.monotonic();
        core.app.clear.check_deadline(now);
        let authorized = core.app.clear.authorize_wipe(generation);
        core.answer_after_clear();
        let authorization = authorized?;
        let credentials_gone = match &core.account.host {
            Some(account) => account.service.forget_all_credentials().persisted.is_ok(),
            None => false,
        };
        if authorization.level() == ClearLevel::Data {
            // Nothing the windows queued since the clear began may land after the wipe.
            let ready = core.settings_writer.finish();
            core.absorb(ready);
            let ready = core.app.memory.finish();
            core.absorb_memory(ready);
            core.finish_all();
            if let Some(shut) = &core.app.answers_shut {
                shut.data_root_emptied();
            }
        }
        core.wipe_and_publish(authorization, credentials_gone, true)
    }

    /// A press on the settings page.
    pub fn settings_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let action = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            let settings = core.settings.shared_snapshot();
            feature_settings::intent_action(&core.settings_props(state, &settings), intent)
        };
        match action {
            Some(action) => self.settings_action(window, action),
            None => Ok(()),
        }
    }

    /// Runs `act` for an open window.
    fn with_window(
        &self,
        window: WindowId,
        act: impl FnOnce(&mut HostCore) -> Result<(), HostError>,
    ) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        if core.windows.contains_key(&window) { act(&mut core) } else { Err(HostError::UnknownWindow) }
    }

    /// Forwards a settings page action: the theme and the section stay in the window, the memory
    /// text and the memory candidates go to the memory worker, the capability document to its own
    /// editor, a clear to the clear coordinator, everything else to the settings writer.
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
            SettingsAction::SaveCapability(text) => {
                return self.with_window(window, |core| core.save_capability(window, text));
            }
            SettingsAction::OpenAccount => {
                return self.with_window(window, |core| {
                    core.open_account(window);
                    Ok(())
                });
            }
            SettingsAction::ClearCredentials => {
                return self.with_window(window, |core| core.press_clear(window, ClearLevel::Credentials));
            }
            SettingsAction::ClearData => {
                return self.with_window(window, |core| core.press_clear(window, ClearLevel::Data));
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
                match section {
                    SettingsSectionTab::Memory => core.observe_memory(Some(window)),
                    SettingsSectionTab::Permissions => core.observe_capability(),
                    _ => {}
                }
                core.generation += 1;
                return Ok(());
            }
            SettingsAction::ReloadMemory => {
                core.submit_memory(MemoryPurpose::Reload(window), MemoryRequest::Read);
                core.generation += 1;
                return Ok(());
            }
            // The size field shows the size at once and until it lands, so the next step goes on
            // from it.
            SettingsAction::SetFontSize(size) => {
                state.text_drafts.insert(SettingsTextField::FontSize, size.to_string());
                core.generation += 1;
            }
            _ => {}
        }
        // The window edits what it showed; before its first frame that is the current value.
        let base = match &state.presented {
            Some(presented) => presented.settings.clone(),
            None => current.ui.clone(),
        };
        // The commit runs on the writer; the window shows its result once the host absorbs it.
        core.settings_writer.submit(WriteJob { window, base, action });
        let ready = core.settings_writer.drain();
        core.absorb(ready);
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::path::Path;
    use std::sync::mpsc::{Receiver, Sender, channel};

    use codepuppy_automation::{EngineRefusal, StageRequest, StagedProbe};
    use codepuppy_contracts::entities::{AccountEpoch, ApprovalRequestId, MessageId, ServerOwner, StagedPromptRef};
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_contracts::primitives::{AmbiguousCause, EpochFence, MutationFailure, Sha256Digest};
    use codepuppy_contracts::session::{PromptAdmission, PromptSubmissionSnapshot};
    use codepuppy_contracts::settings::SettingsWriteError;
    use codepuppy_contracts::storage::RawReadOutcome;
    use codepuppy_engine::projection::EngineConfigStore;
    use codepuppy_engine::{EngineApproval, EngineLiveNotification, EngineReadError};
    use codepuppy_models::EngineModelsSnapshot;
    use codepuppy_platform::{PtyError, PtyOutputChunk, PtySessionHandle, PtySessionSpec, PtySize};
    use codepuppy_session::{ControlFailure, EngineControl, HistorySnapshot, ReconcileOutcome};
    use codepuppy_settings::CapabilityConfigPorts;
    use codepuppy_ui::Node;
    use codepuppy_workspace::MemoryPorts;

    use super::*;
    use crate::composition::engine::{
        EngineActivatorPort, EngineDemand, EngineInstanceId, EngineLivePort, EngineRuntimePorts, EngineSite,
        EngineStart,
    };
    use crate::runtime::resource_registry::DataRootKey;
    use crate::runtime::{StartFailure, StopReport};

    /// Terminals that run nothing. `left` is what a shutdown leaves; one that finds `until_told` waits
    /// for the test, and ends its worker when the test went away instead.
    #[derive(Default)]
    struct Terminals {
        left: usize,
        until_told: Mutex<Option<Receiver<()>>>,
        shutdowns: Mutex<Vec<std::thread::ThreadId>>,
        released: Mutex<Vec<PtySessionHandle>>,
    }

    impl PtySupervisor for Terminals {
        fn open(&self, lease: &ResourceLease, _: &PtySessionSpec) -> Result<PtySessionHandle, PtyError> {
            Ok(PtySessionHandle::from(lease))
        }

        fn write(&self, _: PtySessionHandle, _: &[u8]) -> Result<(), PtyError> {
            Err(PtyError::UnknownSession)
        }

        fn resize(&self, _: PtySessionHandle, _: PtySize) -> Result<(), PtyError> {
            Err(PtyError::UnknownSession)
        }

        fn take_output(&self, _: PtySessionHandle) -> Result<Vec<PtyOutputChunk>, PtyError> {
            Err(PtyError::UnknownSession)
        }

        fn release(&self, session: PtySessionHandle, _: Duration) -> Result<(), PtyError> {
            self.released.lock().unwrap().push(session);
            Ok(())
        }

        fn shutdown(&self, _: Instant) -> usize {
            self.shutdowns.lock().unwrap().push(std::thread::current().id());
            if let Some(told) = self.until_told.lock().unwrap().take() {
                told.recv().expect("the test tells the terminals to end");
            }
            self.left
        }
    }

    /// An engine that does nothing but run.
    #[derive(Clone, Default)]
    struct Idle(Arc<Mutex<Vec<EnginePurpose>>>, Arc<Mutex<usize>>);

    impl Idle {
        fn started(&self) -> usize {
            self.0.lock().unwrap().len()
        }

        fn stopped(&self) -> usize {
            *self.1.lock().unwrap()
        }
    }

    impl codepuppy_session::PromptTransportPort for Idle {
        fn submit(&self, _: &PromptSubmissionSnapshot) -> PromptAdmission {
            PromptAdmission::Admitted
        }
    }

    impl codepuppy_session::PromptReconcilePort for Idle {
        fn probe_admitted(&self, _: &SessionId, _: &MessageId) -> ReconcileOutcome {
            ReconcileOutcome::StillUnknown
        }
    }

    impl EngineControlPort for Idle {
        fn control(&self, _: &EngineControl) -> Result<(), ControlFailure> {
            Ok(())
        }
    }

    impl ApprovalReplyPort for Idle {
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

    impl RegistrationSource for Idle {
        fn snapshot(&self) -> Result<EngineModelsSnapshot, codepuppy_models::CatalogError> {
            Err(codepuppy_models::CatalogError::Unavailable)
        }
    }

    impl codepuppy_automation::AutomationEnginePort for Idle {
        fn stage(&self, _: &StageRequest) -> Result<(), MutationFailure<EngineRefusal>> {
            Ok(())
        }

        fn steer(&self, _: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
            Ok(())
        }

        fn cancel(&self, _: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
            Ok(())
        }

        fn probe(&self, _: &StagedPromptRef) -> StagedProbe {
            StagedProbe::Unreachable { cause: AmbiguousCause::Transport }
        }
    }

    impl EngineLivePort for Idle {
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

    impl EngineActivatorPort for Idle {
        fn engine_owner(&self) -> ServerOwner {
            ServerOwner::Managed
        }

        fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
            self.0.lock().unwrap().push(start.purpose);
            let port = Arc::new(self.clone());
            Ok(EngineRuntimePorts {
                instance: EngineInstanceId(self.started() as u64),
                generation: start.generation,
                prompts: port.clone(),
                control: port.clone(),
                approvals: port.clone(),
                registration: port.clone(),
                automation: port.clone(),
                live: port,
            })
        }

        fn deactivate_engine(&self, _: EngineInstanceId, _: u32) -> StopReport {
            *self.1.lock().unwrap() += 1;
            StopReport::Released
        }

        fn disconnect_engine(&self, _: EngineInstanceId) {}
    }

    /// The data root of one test of this checkout, empty before and after it.
    struct Root(crate::Composition);

    impl Root {
        fn new(name: &str) -> Self {
            let checkout = Sha256Digest::hash_bytes(env!("CARGO_MANIFEST_DIR").as_bytes()).to_string();
            let root = std::env::temp_dir().join(format!("cp-settings-{}-{name}", &checkout[..12]));
            let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root).unwrap() };
            let root = Self(crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap());
            root.empty();
            root
        }

        fn empty(&self) {
            let host = crate::desktop_host(&self.0, None).unwrap();
            let generation = host.begin_clear(ClearLevel::Data, 60_000).unwrap();
            for subsystem in [ClearSubsystem::EngineSidecars, ClearSubsystem::PackageStore] {
                host.report_clear(generation, subsystem, true).unwrap();
            }
            host.complete_clear(generation).unwrap();
        }

        /// Puts what a clear has to take into the data root.
        fn fill(&self) {
            self.0.memory.commit_memory(&MemoryScope::UserPrivate, None, b"- [x] of the user").unwrap();
            self.0.capability_config.commit_config(b"{}").unwrap();
        }

        /// Whether what [`Self::fill`] put there is all there (`Some(true)`) or all gone (`Some(false)`).
        fn is_filled(&self) -> Option<bool> {
            let memory = self.0.memory.read_memory(&MemoryScope::UserPrivate).unwrap() != RawReadOutcome::Missing;
            let config = self.0.capability_config.read_config().unwrap() != RawReadOutcome::Missing;
            (memory == config).then_some(memory)
        }

        fn config_text(&self) -> String {
            match self.0.capability_config.read_config().unwrap() {
                RawReadOutcome::Bytes(bytes) => String::from_utf8(bytes).unwrap(),
                other => panic!("there is a document: {other:?}"),
            }
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            if !std::thread::panicking() {
                self.empty();
            }
        }
    }

    /// A host over `root` that runs `terminals` and starts `engine` on demand, with something in its
    /// data root.
    fn clearing_host(root: &Root, terminals: &Arc<Terminals>, engine: &Idle) -> (DesktopHost, Arc<LazyEngine>) {
        root.fill();
        let mut environment = HostEnvironment::system(|_| None);
        let site = EngineSite {
            channel: BuildChannel::Dev,
            data_root: DataRootKey::of_path(root.0.layout.root()),
            account_epoch: AccountEpoch::new(1),
            generation: EngineGeneration::new(1),
        };
        let lazy = Arc::new(LazyEngine::new(
            Arc::new(engine.clone()),
            site,
            environment.clock.clone(),
            environment.ids.clone(),
            environment.diagnostics.clone(),
        ));
        environment.engine = Some(lazy.clone());
        environment.pty = Some(terminals.clone());
        let config = crate::bootstrap::launch_config(Some(Path::new("/tmp/cp-settings-workspace"))).unwrap();
        (root.0.desktop_host(config, environment), lazy)
    }

    fn node(host: &DesktopHost, window: WindowId, key: &str) -> Option<Node> {
        host.page(window).unwrap().find(key).cloned()
    }

    fn is_off(host: &DesktopHost, window: WindowId, key: &str) -> bool {
        match node(host, window, key) {
            Some(Node::Button { enabled, .. }) => !enabled,
            other => panic!("{key} is a button: {other:?}"),
        }
    }

    #[test]
    fn a_pressed_data_clear_ends_engines_and_terminals_and_empties_the_data_root_without_holding_the_caller() {
        let root = Root::new("data-clear");
        let (tell, told): (Sender<()>, _) = channel();
        let terminals = Arc::new(Terminals { until_told: Mutex::new(Some(told)), ..Terminals::default() });
        let engine = Idle::default();
        let (host, lazy) = clearing_host(&root, &terminals, &engine);
        let (window, other) =
            (host.open_window(Surface::Settings).window(), host.open_window(Surface::Settings).window());
        host.workspace_action(other, WorkspaceAction::NewTerminal).unwrap();
        // Both engines run and the interactive one is in use.
        let used = lazy.request_blocking(LeaseOwner::Window { id: other }, EngineDemand::user("test")).unwrap();
        let scheduled = EngineDemand { purpose: EnginePurpose::Automation, ..EngineDemand::user("test") };
        lazy.give_back(lazy.request_blocking(LeaseOwner::Window { id: other }, scheduled).unwrap());
        assert_eq!(engine.started(), 2);

        // The terminals have not ended yet: the press has returned, every window says that a clear runs,
        // and nothing is removed.
        host.settings_action(window, SettingsAction::ClearData).unwrap();
        assert!(matches!(host.clear_phase(), ClearPhase::Quiescing { level: ClearLevel::Data, .. }));
        host.poll_background();
        for window in [window, other] {
            assert!(
                is_off(&host, window, "settings/clear-data") && is_off(&host, window, "settings/clear-credentials")
            );
        }
        assert!(host.settings_action(other, SettingsAction::ClearData).is_err(), "one clear at a time");
        assert_eq!(root.is_filled(), Some(true));

        tell.send(()).unwrap();
        host.flush_background();
        assert!(matches!(host.clear_phase(), ClearPhase::Completed { level: ClearLevel::Data, .. }));
        assert_eq!((engine.stopped(), lazy.registry().is_dormant(ResourceKind::Engine)), (2, true));
        assert!(host.window_leases(other).is_empty(), "no terminal is left in any window");
        assert_eq!(terminals.released.lock().unwrap().len(), 1);
        assert_ne!(terminals.shutdowns.lock().unwrap()[0], std::thread::current().id(), "not waited for in a frame");
        assert_eq!(root.is_filled(), Some(false), "nothing is left of the user");
        assert_eq!((host.job_error(window), host.job_error(other)), (None, None));
        // The page is ready for the next one, and an engine starts again when it is needed.
        assert!(!is_off(&host, window, "settings/clear-data"));
        drop(used);
        lazy.give_back(lazy.request_blocking(LeaseOwner::Window { id: window }, EngineDemand::user("test")).unwrap());
        assert_eq!(engine.started(), 3);
    }

    #[test]
    fn a_pressed_credentials_clear_leaves_the_files_and_the_terminals_alone() {
        let root = Root::new("credentials-clear");
        let (terminals, engine) = (Arc::new(Terminals::default()), Idle::default());
        let (host, lazy) = clearing_host(&root, &terminals, &engine);
        let window = host.open_window(Surface::Settings).window();
        host.workspace_action(window, WorkspaceAction::NewTerminal).unwrap();
        lazy.give_back(lazy.request_blocking(LeaseOwner::Window { id: window }, EngineDemand::user("test")).unwrap());

        host.settings_action(window, SettingsAction::ClearCredentials).unwrap();
        host.flush_background();
        assert!(matches!(host.clear_phase(), ClearPhase::Completed { level: ClearLevel::Credentials, .. }));
        assert_eq!(engine.stopped(), 1, "an engine works for the account that was signed in");
        assert!(terminals.shutdowns.lock().unwrap().is_empty() && terminals.released.lock().unwrap().is_empty());
        assert_eq!(host.window_leases(window).len(), 1);
        assert_eq!(root.is_filled(), Some(true));
    }

    #[test]
    fn a_pressed_clear_that_cannot_end_the_terminals_removes_nothing_and_says_so() {
        // A terminal that stays, and one whose end is never heard of because the worker went first.
        for stays in [true, false] {
            let root = Root::new(if stays { "clear-stays" } else { "clear-aborted" });
            let until_told = Mutex::new((!stays).then(|| channel().1));
            let terminals = Arc::new(Terminals { left: usize::from(stays), until_told, ..Terminals::default() });
            let (host, _) = clearing_host(&root, &terminals, &Idle::default());
            let window = host.open_window(Surface::Settings).window();
            host.settings_action(window, SettingsAction::ClearData).unwrap();
            host.flush_background();
            assert!(matches!(host.clear_phase(), ClearPhase::Aborted { .. }), "{:?}", host.clear_phase());
            assert_eq!(host.job_error(window), Some(if stays { CLEAR_FAILED } else { HostError::Interrupted }));
            assert_eq!(root.is_filled(), Some(true), "nothing goes while something may still write");
            assert!(!is_off(&host, window, "settings/clear-data"), "it can be tried again");
        }
    }

    /// A host over `root` with its capability editor connected, and two windows on the settings page.
    fn editing(root: &Root) -> (DesktopHost, [WindowId; 2]) {
        let host = crate::desktop_host(&root.0, None).unwrap();
        let windows = [(); 2].map(|()| host.open_window(Surface::Settings).window());
        for window in windows {
            host.settings_action(window, SettingsAction::SelectSection(SettingsSectionTab::Permissions)).unwrap();
        }
        host.flush_background();
        (host, windows)
    }

    /// Types `text` over the capability document `window` shows.
    fn typed(host: &DesktopHost, window: WindowId, text: &str) {
        let mut core = host.core.borrow_mut();
        let state = core.windows.get_mut(&window).unwrap();
        state.text_drafts.insert(SettingsTextField::Capability, text.to_owned());
    }

    fn capability_text(host: &DesktopHost, window: WindowId) -> Option<String> {
        match node(host, window, SettingsTextField::Capability.key())? {
            Node::TextInput { value, .. } => Some(value),
            other => panic!("the capability document is a text field: {other:?}"),
        }
    }

    fn save(host: &DesktopHost, window: WindowId, text: &str) -> Option<SettingsWriteError> {
        typed(host, window, text);
        host.settings_action(window, SettingsAction::SaveCapability(text.to_owned())).unwrap();
        host.flush_background();
        host.core.borrow().windows.get(&window).unwrap().settings_error.error().copied()
    }

    #[test]
    fn a_capability_document_is_saved_as_typed_and_never_over_what_another_window_saved() {
        const FIRST: &str = "{\n  // mine\n  \"model\": \"a/one\"\n}\n";
        const SECOND: &str = "{ \"model\": \"b/two\" }";
        let root = Root::new("capability");
        let (host, [window, other]) = editing(&root);

        // The other window types first and saves last: it hears of the conflict and keeps its text.
        typed(&host, other, SECOND);
        assert_eq!(save(&host, window, FIRST), None);
        assert_eq!(root.config_text(), FIRST, "every byte as typed, the comment too");
        assert_eq!(capability_text(&host, window).as_deref(), Some(FIRST));
        assert_eq!(save(&host, other, SECOND), Some(SettingsWriteError::RevisionConflict));
        assert_eq!((root.config_text().as_str(), capability_text(&host, other).as_deref()), (FIRST, Some(SECOND)));
        // It has been told: saving again is its decision over the document as it is now.
        assert_eq!(save(&host, other, SECOND), None);
        assert_eq!(root.config_text(), SECOND);
        assert_eq!(capability_text(&host, window).as_deref(), Some(SECOND), "every window shows it");
    }

    #[test]
    fn a_broken_capability_document_is_mended_in_the_page_and_each_engine_purpose_keeps_its_own_last_good() {
        let root = Root::new("purposes");
        root.0.capability_config.commit_config(b"{ \"model\": ").unwrap();
        let (host, [window, _]) = editing(&root);
        let last_good = |purpose| match root.0.engine_config.read_last_good(purpose).unwrap() {
            RawReadOutcome::Bytes(bytes) => Some(String::from_utf8(bytes).unwrap()),
            _ => None,
        };
        let start = |purpose| {
            root.0.project_engine_config(purpose);
            last_good(purpose)
        };

        // The first start of either purpose finds a broken document: neither gets one.
        assert_eq!(EnginePurpose::ALL.map(start), [None, None]);
        assert_eq!(capability_text(&host, window).as_deref(), Some("{ \"model\": "), "shown, so it can be mended");
        assert_eq!(save(&host, window, "{ \"model\": \"a/one\" }"), None);
        assert!(start(EnginePurpose::Interactive).unwrap().contains("a/one"));

        // Broken again outside the desktop: automation still has none and does not take the other's.
        root.0.capability_config.commit_config(b"[").unwrap();
        assert_eq!(start(EnginePurpose::Automation), None);
        assert!(start(EnginePurpose::Interactive).unwrap().contains("a/one"));

        host.settings_action(window, SettingsAction::SelectSection(SettingsSectionTab::Permissions)).unwrap();
        host.flush_background();
        assert_eq!(save(&host, window, "{ \"model\": \"b/two\" }"), None);
        assert!(start(EnginePurpose::Automation).unwrap().contains("b/two"));
        assert!(last_good(EnginePurpose::Interactive).unwrap().contains("a/one"), "until its own next start");

        // An edit that is no document never reaches the disk, so neither purpose loses what it has.
        assert_eq!(save(&host, window, "{ broken"), Some(SettingsWriteError::InvalidInput));
        assert!(start(EnginePurpose::Interactive).unwrap().contains("b/two"));
        assert!(start(EnginePurpose::Automation).unwrap().contains("b/two"));
    }

    #[test]
    fn a_composed_host_edits_its_capability_document_and_reads_it_only_when_its_section_opens() {
        const STORED: &str = "{ \"permission\": \"ask\" }";
        let root = Root::new("connected");
        root.0.capability_config.commit_config(STORED.as_bytes()).unwrap();
        let host = crate::desktop_host(&root.0, None).unwrap();
        assert_eq!(host.pending_background_jobs(), 0, "building the host reads nothing");
        let window = host.open_window(Surface::Settings).window();
        let refused = host.settings_action(window, SettingsAction::SaveCapability(String::from("{}")));
        let unread = SettingsError::Write(SettingsWriteError::ReadFailed);
        assert_eq!(refused, Err(HostError::Settings(unread)), "a document nobody saw is not replaced");

        host.settings_action(window, SettingsAction::SelectSection(SettingsSectionTab::Permissions)).unwrap();
        host.flush_background();
        assert_eq!(capability_text(&host, window).as_deref(), Some(STORED));
        host.settings_action(window, SettingsAction::SaveCapability(String::from("{}"))).unwrap();
        host.flush_background();
        assert_eq!(root.config_text(), "{}");
    }

    #[test]
    fn a_missing_balance_leads_to_the_account_page_of_that_window_only() {
        let root = Root::new("credit");
        let host = crate::desktop_host(&root.0, None).unwrap();
        let [window, other] = [(); 2].map(|()| host.open_window(Surface::Settings).window());
        host.settings_action(window, SettingsAction::OpenAccount).unwrap();
        assert_eq!(host.window(window).unwrap().surface, Surface::Account);
        assert_eq!(host.window(other).unwrap().surface, Surface::Settings);
    }
}
