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
use crate::composition::PackagesLedger;
use crate::composition::local::MemoryContext;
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
            saved_rules: self.saved_rules_of(state),
            os_sandbox: codepuppy_platform::host_target() == codepuppy_platform::HostTarget::MacOs,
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

    /// Forgets the credentials and, for a data clear, empties the data root and reads every domain again,
    /// off the frame.
    fn wipe_for(&mut self, mut clear: PressedClear, held: HeldWipe, pause: Duration) -> Option<HostError> {
        let mut alone = true;
        if clear.level == ClearLevel::Data {
            // The terminals have ended: one that runs after this was opened since.
            self.release_terminals();
            alone = !self.is_writing();
        }
        let account = self.account.host.as_ref().map(|account| Arc::clone(&account.service));
        let (root, window) = (self.cleared_root(), clear.window);
        let (wiping, ending) = (Arc::clone(&held), Arc::clone(&held));
        let answers = clear.answers.clone();
        let step = move || -> HostApply {
            std::thread::sleep(pause);
            let quiet = clear.quiesce();
            if clear.credentials.is_none() {
                let gone = |account: Arc<AccountService>| account.forget_all_credentials().persisted.is_ok();
                clear.credentials = Some(account.is_some_and(gone));
            }
            let emptied = match wiping.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
                Some(authorization) if authorization.level() == ClearLevel::Data => {
                    // The ledger is a database this host holds open; nothing of it may be written back.
                    root.reopen_ledger(root.packages.unopened());
                    Some(root.empty(authorization))
                }
                _ => None,
            };
            Box::new(move |core, _, _| core.clear_wiped(clear, wiping, quiet, emptied))
        };
        let ended = move |core: &mut HostCore, _: &ReceiptTag| {
            core.clear_without_worker(&ending);
            drop(answers);
        };
        let queued = self.submit_lane_work_or(Some(window), LaneName::Engine, ended, step);
        self.app.wiped_at = alone.then_some(self.submitted);
        queued.is_err().then(|| self.clear_without_worker(&held)).flatten()
    }

    /// The step that wipes ended. Whatever a window started beside it lands first and is wiped too: only
    /// contents that were read with nothing else running are the first-run state the windows show.
    fn clear_wiped(
        &mut self,
        clear: PressedClear,
        held: HeldWipe,
        quiet: bool,
        emptied: Option<Emptied>,
    ) -> Option<HostError> {
        let Some(Emptied { removed, domains }) = emptied else {
            return self.settle_clear(&held, clear.credentials == Some(true), None);
        };
        let alone = !self.is_writing()
            && self.workspace.running_terminals.is_empty()
            && self.app.wiped_at == Some(self.submitted);
        if quiet && !alone && Instant::now() < clear.until {
            return self.wipe_for(clear, held, CLEAR_RECHECK);
        }
        self.settle_clear(&held, removed && quiet && alone, Some(domains))
    }

    /// Ends the clear whose authorization is `held`. Returns why, when it did not do all of it.
    fn settle_clear(&mut self, held: &HeldWipe, done: bool, domains: Option<ClearedDomainBundle>) -> Option<HostError> {
        let authorization = held.lock().unwrap_or_else(PoisonError::into_inner).take()?;
        let ended = self.publish_cleared(authorization, done, domains);
        (!matches!(ended, Ok(ClearPhase::Completed { .. }))).then_some(CLEAR_FAILED)
    }

    /// The worker of the clear whose authorization is `held` ended before the step that wipes did, and
    /// the lane takes no other: what is left of the data root is emptied here, and the clear says that
    /// it did not finish.
    fn clear_without_worker(&mut self, held: &HeldWipe) -> Option<HostError> {
        let authorization = held.lock().unwrap_or_else(PoisonError::into_inner).take()?;
        self.clear_here(authorization, false, false).ok();
        Some(CLEAR_FAILED)
    }

    /// Does on this thread what `authorization` allows. `credentials_gone` is whether the credentials
    /// went, `quiet` whether nothing could write any more; only then are terminals waited for. Off the
    /// frame only, or without a worker to do it.
    fn clear_here(
        &mut self,
        authorization: WipeAuthorization,
        credentials_gone: bool,
        quiet: bool,
    ) -> Result<ClearPhase, HostError> {
        if authorization.level() == ClearLevel::Credentials {
            return self.publish_cleared(authorization, credentials_gone, None);
        }
        let until = Instant::now() + if quiet { TERMINALS_WITHIN } else { Duration::ZERO };
        let terminals_ended = self.workspace.pty.as_ref().is_none_or(|pty| pty.shutdown(until) == 0);
        self.reopen_extensions(self.extensions.source.unopened());
        let Emptied { removed, domains } = self.cleared_root().empty(&authorization);
        self.publish_cleared(authorization, removed && terminals_ended && quiet, Some(domains))
    }

    /// Ends the clear of `authorization`: shows every window what is left and tells every subscriber of
    /// the account. `done` is whether all of it went and nothing could write any more. Reads and writes
    /// no file.
    fn publish_cleared(
        &mut self,
        authorization: WipeAuthorization,
        done: bool,
        domains: Option<ClearedDomainBundle>,
    ) -> Result<ClearPhase, HostError> {
        if let Some(account) = self.account.host.as_mut() {
            account.pending_nonce = None;
        }
        if let Some(domains) = domains {
            self.show_cleared(domains);
        }
        self.generation += 1;
        let phase = self.app.clear.finish(authorization, done)?.clone();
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
                // A session that could not be released is still the supervisor's, which ends it.
                self.workspace.service.handle(release).ok();
                self.windows.lease_released(&held.lease);
            }
        }
        self.workspace.running_terminals.clear();
    }

    fn cleared_root(&self) -> ClearedRoot {
        ClearedRoot {
            wiper: self.app.wiper.clone(),
            settings: Arc::clone(&self.settings),
            registration: Arc::clone(&self.registration),
            custom: self.custom.store.clone(),
            fence: self.fence(),
            journal: self.approvals.journal.clone(),
            egress: self.account.egress.clone(),
            extensions: Arc::clone(&self.extensions.host),
            packages: self.extensions.source.clone(),
            runtime_snapshot: self.extensions.runtime_snapshot.clone(),
            automations: Arc::clone(&self.automation.host),
            cloud: Arc::clone(&self.cloud),
            clock: Arc::clone(&self.clock),
            diagnostics: Arc::clone(&self.diagnostics),
        }
    }

    /// Takes the domains of the emptied data root into use: settings, models, account (by the caller's
    /// publish), cloud, session, permissions, extensions, workspace, preview and automation. Nothing held
    /// from before the clear is written back.
    fn show_cleared(&mut self, domains: ClearedDomainBundle) {
        let ClearedDomainBundle { engine, custom, approvals, extensions, automation } = domains;
        self.release_terminals();
        // Models: a fresh domain over the same registrations; the custom endpoint file is gone.
        let epoch = self.account.published_epoch;
        let mut models = ModelsService::new(Box::new(SharedRegistration(Arc::clone(&self.registration))), epoch);
        // Facts of an earlier epoch are refused; the publish after the clear brings the current ones.
        models.apply(ModelsCommand::AccountFactsArrived(self.start_account.clone())).ok();
        models.apply(ModelsCommand::CatalogChanged(self.catalog.clone())).ok();
        self.models = models;
        self.published_preference = None;
        let settings = self.settings.shared_snapshot();
        self.sync_preference(&settings);
        self.custom.pending = None;
        self.custom.error = None;
        // Missing engine facts are reported by the snapshot itself.
        self.models_restored(engine, custom);
        // Session: drafts, timelines, submissions and scroll positions all go.
        self.session = SessionService::new();
        if let Some(bindings) = self.trusted.clone() {
            self.session.apply(codepuppy_session::Command::SetTrustedToolBindings { bindings }).ok();
        }
        // Permissions: no pending request or receipt survives.
        self.approvals.view = ApprovalsView::of(&approvals);
        self.approvals.desk = Arc::new(Mutex::new(approvals));
        self.approvals.fence_due = None;
        self.show_extensions(extensions);
        self.automation.view = automation;
        self.automation.reports.clear();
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
    }
}

/// Every domain of an emptied data root as it was read right after, for the host to take into use
/// without reading anything itself. What windows and lanes share (the settings, the cloud runs, the
/// ledgers) was read again in place.
struct ClearedDomainBundle {
    engine: Result<EngineModelsSnapshot, CatalogError>,
    custom: StoredCustomProviders,
    approvals: ApprovalDesk,
    extensions: ExtensionsView,
    automation: AutomationView,
}

/// What became of the data root a clear emptied.
struct Emptied {
    /// Whether nothing is left in it.
    removed: bool,
    domains: ClearedDomainBundle,
}

/// The data root as a clear empties it and reads it again, on any thread but the one that draws.
struct ClearedRoot {
    wiper: DataRootWiper,
    settings: Arc<DesktopSettings>,
    registration: Arc<dyn RegistrationSource>,
    custom: codepuppy_storage::CustomProvidersFileStore,
    /// The identity the new approval desk starts under.
    fence: EpochFence,
    journal: ApprovalDecisionJournalStore,
    egress: Option<Arc<EngineEgress>>,
    extensions: Arc<Mutex<ExtensionsHost>>,
    packages: PackagesLedgerSource,
    runtime_snapshot: ExtensionRuntimeSnapshotStore,
    automations: Arc<Mutex<AutomationHost>>,
    cloud: Arc<CloudHost>,
    clock: Arc<dyn ClockPort>,
    diagnostics: Arc<RuntimeDiagnostics>,
}

impl ClearedRoot {
    /// Opens the extensions host over `ledger` in place of the one in use, whose ledger closes.
    fn reopen_ledger(&self, ledger: PackagesLedger) -> ExtensionsView {
        self.diagnostics.frame().note_blocking();
        let (snapshot, generation) = (self.runtime_snapshot.clone(), self.fence.engine_generation);
        let mut opened = ExtensionsHost::open(ledger, snapshot, generation, self.clock.as_ref());
        let mut host = self.extensions.lock().unwrap_or_else(PoisonError::into_inner);
        opened.take_over(&mut host);
        *host = opened;
        host.view()
    }

    /// Removes everything `authorization` allows and reads every domain from what is there then. The
    /// extensions ledger was closed before.
    fn empty(&self, authorization: &WipeAuthorization) -> Emptied {
        self.diagnostics.frame().note_blocking();
        if let Some(egress) = &self.egress {
            egress.reset();
        }
        let removed = self.wiper.wipe(authorization).is_ok();
        // A missing document reads as the defaults; a read failure leaves it unread and says so.
        self.settings.reload().ok();
        let mut approvals = ApprovalDesk::new(self.fence.clone(), Some(self.journal.clone()));
        if let Some(desk) = self.egress.as_ref().and_then(|egress| egress.desk()) {
            approvals.serve_egress(desk);
        }
        let automation = {
            let mut host = self.automations.lock().unwrap_or_else(PoisonError::into_inner);
            host.reload();
            host.view()
        };
        self.cloud.reset();
        let domains = ClearedDomainBundle {
            engine: self.registration.snapshot(),
            custom: self.custom.read_document(),
            approvals,
            extensions: self.reopen_ledger(self.packages.open()),
            automation,
        };
        Emptied { removed, domains }
    }
}

impl DesktopHost {
    /// Connects what the settings page edits that running engines read from this data root's files: the
    /// capability document (`config.jsonc`) through `service`, the one
    /// [`crate::Composition::capability_service`] builds, and the memory. Until then the page offers no
    /// document and engines carry no memory. Nothing is read or written here: the document is read when
    /// a window opens its section, and the memory files follow once a window polls.
    pub fn connect_capability_editor(&self, service: DesktopCapabilities) {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        core.settings_writer.capability.connect(service);
        let context = Arc::new(MemoryContext::new(
            core.app.wiper.root(),
            Arc::clone(&core.settings),
            core.app.memory.service(),
            Arc::clone(&core.workspace.service),
        ));
        core.settings_writer.connect_memory(Arc::clone(&context));
        core.app.memory.connect(context);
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
        core.clear_here(authorization, credentials_gone, true)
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
            SettingsAction::RevokeRule(rule) => {
                return self.with_window(window, |core| core.revoke_rule(window, rule));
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
                    SettingsSectionTab::Permissions => {
                        core.observe_capability();
                        core.observe_saved_rules(window);
                    }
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
        core.submitted += 1;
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
        let waited = terminals.shutdowns.lock().unwrap().clone();
        assert!(!waited.is_empty() && !waited.contains(&std::thread::current().id()), "not waited for in a frame");
        assert_eq!(root.is_filled(), Some(false), "nothing is left of the user");
        assert_eq!((host.job_error(window), host.job_error(other)), (None, None));
        // The page is ready for the next one, and an engine starts again when it is needed.
        assert!(!is_off(&host, window, "settings/clear-data"));
        drop(used);
        lazy.give_back(lazy.request_blocking(LeaseOwner::Window { id: window }, EngineDemand::user("test")).unwrap());
        assert_eq!(engine.started(), 3);
    }

    /// The data root is emptied on a worker while the windows go on: whatever one of them saves beside
    /// that, before or after the files went, goes too.
    #[test]
    fn what_a_window_saves_while_the_data_root_is_emptied_is_gone_with_it() {
        let root = Root::new("clear-beside");
        let (terminals, engine) = (Arc::new(Terminals::default()), Idle::default());
        let (host, _) = clearing_host(&root, &terminals, &engine);
        let [window, other] = [(); 2].map(|()| host.open_window(Surface::Settings).window());
        let unsaved = host.settings_snapshot().ui.map(|ui| ui.value);
        host.settings_action(window, SettingsAction::ClearData).unwrap();
        while !matches!(host.clear_phase(), ClearPhase::Wiping { .. }) {
            host.poll_background();
        }
        // The step that empties it is on its way; its end is only heard of once the host looks again.
        std::thread::sleep(Duration::from_millis(50));
        host.settings_action(other, SettingsAction::SetFontSize(19)).unwrap();
        host.flush_settings();
        assert_eq!(host.settings_snapshot().ui.map(|ui| ui.value.appearance.font_size), Some(19));

        host.flush_background();
        assert!(matches!(host.clear_phase(), ClearPhase::Completed { .. }), "{:?}", host.clear_phase());
        assert_eq!(root.is_filled(), Some(false));
        assert!(!root.0.settings.path().exists(), "saved after the files went, and gone as well");
        assert_eq!(host.settings_snapshot().ui.map(|ui| ui.value), unsaved);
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

    /// The files a running engine reads its memories from before every model call, by name.
    fn carried(root: &Root) -> BTreeMap<String, String> {
        let folder = root.0.layout.root().join("memory-context");
        let Ok(found) = codepuppy_platform::directory_identity(&folder) else { return BTreeMap::new() };
        let real = CanonicalDirectory::new(found.canonical.to_string_lossy()).unwrap();
        let files = codepuppy_platform::filesystem::list_tree(&real, &BTreeSet::new()).unwrap();
        let text = |name: &str| match codepuppy_storage::read_raw(&folder.join(name)).unwrap() {
            RawReadOutcome::Bytes(bytes) => String::from_utf8(bytes).unwrap(),
            RawReadOutcome::Missing => panic!("{name} was just listed"),
        };
        files.into_iter().map(|file| (file.name.clone(), text(&file.name))).collect()
    }

    #[test]
    fn a_running_engine_is_given_the_memory_as_it_is_now_and_as_the_settings_allow() {
        const ITEM: &str = "<!-- codepuppy-memory item -->\n";
        const OWN: &str = "fbe36458120d71342f60b678619dd8fc.md";
        let own_header = "<!-- codepuppy-memory projectKey:user-private -->\n";
        let root = Root::new("carried");
        let config = crate::bootstrap::launch_config(Some(Path::new("/tmp/cp-settings-workspace"))).unwrap();
        let host = root.0.desktop_host(config, HostEnvironment::system(|_| None));
        let window = host.open_window(Surface::Conversation).window();
        let act = |action| {
            host.settings_action(window, action).unwrap();
            host.flush_background();
        };
        act(SettingsAction::SelectSection(SettingsSectionTab::Memory));
        assert_eq!(carried(&root), BTreeMap::new(), "a data root with nothing to carry gets no files");

        // The project's own memory is the user's file; the page edits what goes along everywhere.
        let open = host.workspaces_snapshot().open;
        let project = MemoryScope::Project(open[0].project.clone());
        root.0.memory.commit_memory(&project, None, b"- [x] of the project\n- [ ] only proposed\n").unwrap();
        act(SettingsAction::SaveMemory(String::from("- of the user\n")));
        let theirs = format!("<!-- codepuppy-memory projectKey:{} -->\n", open[0].directory.as_str());
        let files = carried(&root);
        assert_eq!(files.len(), 3, "{files:?}");
        assert_eq!(files["limit.json"], "{\"maxItems\":5}\n");
        assert_eq!(files[OWN], format!("{own_header}{ITEM}of the user\n"));
        assert!(files.values().any(|text| *text == format!("{theirs}{ITEM}of the project\n")), "{files:?}");

        // Each setting holds once it is saved: nothing but the settings writer has run since.
        let set = |action| {
            host.settings_action(window, action).unwrap();
            host.flush_settings();
        };
        set(SettingsAction::SetMemoryMaxItems(1));
        assert_eq!(carried(&root)["limit.json"], "{\"maxItems\":1}\n");
        set(SettingsAction::SetMemoryInject(false));
        let mut silent: Vec<String> = carried(&root).into_values().collect();
        silent.sort();
        let mut headers = vec![own_header.to_owned(), theirs, String::from("{\"maxItems\":1}\n")];
        headers.sort();
        assert_eq!(silent, headers, "no memory is left for the engine to read");
        let kept = root.0.memory.read_memory(&project).unwrap();
        assert!(matches!(kept, RawReadOutcome::Bytes(kept) if kept.starts_with(b"- [x] of the project")));

        // An edit made while it is off is not carried either, and is there once it is on again.
        act(SettingsAction::SaveMemory(String::from("- changed\n")));
        assert_eq!(carried(&root)[OWN], own_header);
        set(SettingsAction::SetMemoryInject(true));
        assert_eq!(carried(&root)[OWN], format!("{own_header}{ITEM}changed\n"));
        act(SettingsAction::SaveMemory(String::new()));
        assert_eq!(carried(&root)[OWN], own_header, "what the user removed is gone from the next call on");
    }

    /// The file a chat in `directory` is given, below its header.
    fn carried_in(root: &Root, directory: &str) -> Option<String> {
        let key = codepuppy_workspace::MemoryContextKey::of_directory(&CanonicalDirectory::new(directory).unwrap());
        carried(root).get(&key.file_name()).map(|text| text.split_once('\n').unwrap().1.to_owned())
    }

    /// Opens `directory` in `window` and stores `text` as its project's memory.
    fn open_with_memory(host: &DesktopHost, root: &Root, window: WindowId, directory: &str, text: &str) {
        let attach = WorkspaceCommand::Attach {
            owner: ServerOwner::Managed,
            endpoint: None,
            directory: directory.to_owned(),
            window,
        };
        let open = host.core.borrow().workspace.service.handle(attach).unwrap().snapshot.open;
        let open = open.iter().find(|open| open.directory.as_str() == directory).unwrap();
        root.0.memory.commit_memory(&MemoryScope::Project(open.project.clone()), None, text.as_bytes()).unwrap();
        // Written outside the desktop, so it is told.
        host.refresh_memory();
    }

    #[test]
    fn a_closed_project_stops_and_starts_carrying_its_memory_with_the_others() {
        let root = Root::new("carried-closed");
        let host = crate::desktop_host(&root.0, None).unwrap();
        let window = host.open_window(Surface::Settings).window();
        open_with_memory(&host, &root, window, "/work/open", "- [x] kept open\n");
        open_with_memory(&host, &root, WindowId::new(900), "/work/closed", "- [x] of a chat still running\n");
        host.flush_background();
        let close = WorkspaceCommand::CloseWindow { window: WindowId::new(900) };
        host.core.borrow().workspace.service.handle(close).unwrap();
        host.flush_background();

        let item = |text: &str| Some(format!("<!-- codepuppy-memory item -->\n{text}\n"));
        let both = || ["/work/open", "/work/closed"].map(|directory| carried_in(&root, directory));
        let all = [item("kept open"), item("of a chat still running")];
        assert_eq!(both(), all);
        for (inject, expected) in [(false, [(); 2].map(|()| Some(String::new()))), (true, all)] {
            host.settings_action(window, SettingsAction::SetMemoryInject(inject)).unwrap();
            host.flush_settings();
            assert_eq!(both(), expected);
        }
    }

    /// The user edits these files in other programs too. Nobody tells the application: it finds out by
    /// itself, as long as it is polled. A file that is removed is `foundation_proof_c5`'s.
    #[test]
    fn a_memory_file_that_is_changed_outside_is_followed_without_being_told() {
        const OWN: &str = "fbe36458120d71342f60b678619dd8fc.md";
        let root = Root::new("carried-outside");
        let host = crate::desktop_host(&root.0, None).unwrap();
        let window = host.open_window(Surface::Settings).window();
        root.0.memory.commit_memory(&MemoryScope::UserPrivate, None, b"- [x] of the user\n").unwrap();
        open_with_memory(&host, &root, window, "/work/open", "- [x] of the project\n");
        host.flush_background();
        let project = MemoryScope::Project(host.workspaces_snapshot().open[0].project.clone());
        let own = || carried(&root).get(OWN).map(|text| text.split_once('\n').unwrap().1.to_owned());
        let both = || (own(), carried_in(&root, "/work/open"));
        let item = |text: &str| Some(format!("<!-- codepuppy-memory item -->\n{text}\n"));
        let nothing = || Some(String::new());
        let follows = |expected: (Option<String>, Option<String>)| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while both() != expected {
                assert!(Instant::now() < deadline, "{:?} did not become {expected:?}", both());
                std::thread::sleep(Duration::from_millis(5));
                host.poll_background();
            }
        };
        assert_eq!(both(), (item("of the user"), item("of the project")));

        // Past the memory domain, as another program writes them.
        let edit = |scope: &MemoryScope, text: &str| {
            root.0.memory.commit_memory(scope, None, text.as_bytes()).unwrap();
        };
        // As long as before, so only what it says is different.
        edit(&project, "- [x] of the PROJECT\n");
        follows((item("of the user"), item("of the PROJECT")));
        // The last entry goes, in one file and then in the other.
        edit(&project, "");
        follows((item("of the user"), nothing()));
        edit(&MemoryScope::UserPrivate, "");
        follows((nothing(), nothing()));
        // What is written anew is carried again.
        edit(&MemoryScope::UserPrivate, "- [x] once more\n");
        follows((item("once more"), nothing()));

        // At rest nothing is left to do, and a memory that is switched off is not even followed.
        host.settings_action(window, SettingsAction::SetMemoryInject(false)).unwrap();
        host.flush_settings();
        edit(&MemoryScope::UserPrivate, "- [x] while it is off\n");
        let watched = Instant::now() + 3 * crate::application::background::TICK_EVERY;
        while Instant::now() < watched {
            host.poll_background();
            assert_eq!(both(), (nothing(), nothing()));
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn memory_that_was_turned_off_stays_off_while_the_settings_cannot_be_read() {
        let root = Root::new("carried-unread");
        let host = crate::desktop_host(&root.0, None).unwrap();
        let window = host.open_window(Surface::Settings).window();
        open_with_memory(&host, &root, window, "/work/open", "- [x] mine\n");
        host.flush_background();
        host.settings_action(window, SettingsAction::SetMemoryInject(false)).unwrap();
        host.flush_background();
        assert_eq!(carried_in(&root, "/work/open").as_deref(), Some(""));

        codepuppy_settings::Ports::commit_document(&root.0.settings, b"{ broken").unwrap();
        host.reload_settings().unwrap();
        host.refresh_memory();
        host.flush_background();
        assert!(host.settings_snapshot().ui.is_none());
        assert_eq!(carried_in(&root, "/work/open").as_deref(), Some(""));
    }

    #[test]
    fn a_choice_running_engines_cannot_hear_of_is_refused_and_can_be_made_again() {
        let root = Root::new("carried-refused");
        let host = crate::desktop_host(&root.0, None).unwrap();
        let window = host.open_window(Surface::Settings).window();
        host.settings_action(window, SettingsAction::SelectSection(SettingsSectionTab::Memory)).unwrap();
        host.flush_background();
        // A file where the folder belongs: nothing can be written where the engine reads.
        let folder = root.0.layout.root().join("memory-context");
        let ordinary = codepuppy_contracts::storage::Confidentiality::Ordinary;
        codepuppy_storage::write_durable(&folder, b"in the way", ordinary, &crate::PlatformWriteHardening).unwrap();
        let choose = |action| {
            host.settings_action(window, action).unwrap();
            host.flush_background();
            host.core.borrow().windows.get(&window).unwrap().settings_error.error().copied()
        };
        assert_eq!(choose(SettingsAction::SetMemoryInject(false)), Some(SettingsWriteError::WriteFailed));
        assert_eq!(choose(SettingsAction::SetFontSize(19)), None, "another setting has nothing to do with it");
        choose(SettingsAction::SaveMemory(String::from("- of the user\n")));
        assert_eq!(host.memory_refusal(window), Some(codepuppy_workspace::MemoryError::WriteFailed));
        // The same choice is not taken for one that was made already.
        assert_eq!(choose(SettingsAction::SetMemoryInject(false)), Some(SettingsWriteError::WriteFailed));
        root.empty();
        assert_eq!(choose(SettingsAction::SetMemoryInject(false)), None);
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
