//! Settings use cases: settings writes, the memory editor, the capability document and app-shell state.
//! A clear that is pressed for on the settings page is its own use case ([`super::data_clear`]).

use codepuppy_settings::CapabilityDocument;

use super::settings_writer::DesktopCapabilities;
use super::*;
use crate::composition::local::MemoryContext;

/// The settings of the data root, the memory and the app-shell state.
pub(super) struct SettingsScope {
    pub(super) store: Arc<DesktopSettings>,
    /// Settings actions run on this lane, off the frame and input path.
    pub(super) writer: SettingsWriter,
    pub(super) app_state: AppStateFileStore,
    /// Memory reads and writes run on this lane, off the frame and input path.
    pub(super) memory: MemoryWorker,
    pub(super) memory_scope: MemoryScope,
}

impl SettingsScope {
    pub(super) fn snapshot(&self) -> SettingsSnapshot {
        self.store.snapshot()
    }

    pub(super) fn shared_snapshot(&self) -> Arc<SettingsSnapshot> {
        self.store.shared_snapshot()
    }
}

impl HostCore {
    pub(super) fn settings_props(
        &self,
        state: &WindowState,
        settings: &SettingsSnapshot,
        models: &ModelsSnapshot,
    ) -> feature_settings::ViewProps {
        let window = WindowSettings {
            section: state.section,
            last_error: state.settings_error.error().copied(),
            unsaved_scheme: state.unsaved_scheme,
            memory: settings_binding::memory_view(&state.memory),
            capability: self.settings.writer.capability.view(state.text_drafts.get(&SettingsTextField::Capability)),
            saved_rules: self.saved_rules_of(state),
            os_sandbox: codepuppy_platform::host_target() == codepuppy_platform::HostTarget::MacOs,
            clearing: self.data_clear.clear.is_running(),
            text_drafts: state.text_drafts.clone(),
            composing: state.composing.clone(),
        };
        settings_binding::props(settings, models, window)
    }

    // ── the capability document ──────────────────────────────────────────────────────────────

    /// Reads the capability document in the background; every window takes it when it arrives. A lane
    /// that is full leaves what is shown, and opening the section again asks again.
    pub(super) fn observe_capability(&mut self) {
        let Some(service) = self.settings.writer.capability.service() else { return };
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
        self.settings.writer.capability.read(found, typing);
        self.kernel.generation += 1;
    }

    /// Stores `text` as the capability document, on behalf of `window`. The window keeps its text until
    /// the save lands; a refused one stays as typed and the page says why.
    fn save_capability(&mut self, window: WindowId, text: String) -> Result<(), HostError> {
        let unread =
            HostError::Settings(SettingsError::Write(codepuppy_contracts::settings::SettingsWriteError::ReadFailed));
        let desk = &mut self.settings.writer.capability;
        if desk.is_saving(window) {
            // One text at a time: the window keeps what it typed since and saves it after.
            return Err(TaskSubmitError::QueueFull.into());
        }
        let Some(service) = desk.service() else { return Err(unread) };
        let Some(base) = desk.begin_save(window, &text) else { return Err(unread) };
        let seq = self.settings.writer.number_edit();
        if let Some(state) = self.windows.get_mut(&window) {
            state.text_drafts.insert(SettingsTextField::Capability, text.clone());
        }
        let save = move || -> HostApply {
            let saved = service.replace(&base, &text).map(|_| ()).map_err(|error| error.code());
            let found = service.read_document().map_err(|error| error.code());
            Box::new(move |core, _, _| {
                core.settings.writer.capability.save_ended(window);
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
            core.settings.writer.capability.save_ended(window);
            core.observe_capability();
        };
        let queued = self.submit_lane_work_or(Some(window), LaneName::Host, ended, save);
        if queued.is_err() {
            self.settings.writer.capability.save_ended(window);
        }
        self.kernel.generation += 1;
        queued.map_err(HostError::from)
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
        core.settings.writer.capability.connect(service);
        let context = Arc::new(MemoryContext::new(
            core.data_clear.wiper.root(),
            Arc::clone(&core.settings.store),
            core.settings.memory.service(),
            Arc::clone(&core.workspace.service),
        ));
        core.settings.writer.connect_memory(Arc::clone(&context));
        core.settings.memory.connect(context);
    }

    /// Re-reads the settings document (after a background requester committed) and republishes.
    pub fn reload_settings(&self) -> Result<SettingsSnapshot, SettingsError> {
        let mut core = self.core.borrow_mut();
        let snapshot = core.settings.store.reload()?;
        core.sync_preference(&snapshot);
        core.kernel.generation += 1;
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
        core.kernel.generation += 1;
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
        core.kernel.generation += 1;
        Ok(())
    }

    /// The last memory write of `window` refused for a reason other than a conflict.
    pub fn memory_refusal(&self, window: WindowId) -> Option<codepuppy_workspace::MemoryError> {
        self.core.borrow().windows.get(&window).and_then(|state| state.memory.refused.error().cloned())
    }

    /// The app-shell state as stored.
    pub fn app_state(&self) -> Result<AppStateDocument, codepuppy_contracts::storage::StorageFailure> {
        self.core.borrow().settings.app_state.read()
    }

    /// Applies an app-shell state change against what is stored now.
    pub fn apply_app_state(&self, command: AppStateCommand) -> Result<(), HostError> {
        let core = self.core.borrow();
        let store = &core.settings.app_state;
        let document = store.read().map_err(|failure| HostError::AppState(AppStateWriteError::Read(failure)))?;
        store.apply(app_state_revision(&document), command)?;
        Ok(())
    }

    /// A press on the settings page.
    pub fn settings_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let action = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            let settings = core.settings.shared_snapshot();
            feature_settings::intent_action(&core.settings_props(state, &settings, &core.window_models(window)), intent)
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

    /// Forwards a settings page action: the section stays in the window, the memory
    /// text and the memory candidates go to the memory worker, the capability document to its own
    /// editor, a clear to its own use case, everything else to the settings writer.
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
                core.kernel.generation += 1;
                return Ok(());
            }
            SettingsAction::ReloadMemory => {
                core.submit_memory(MemoryPurpose::Reload(window), MemoryRequest::Read);
                core.kernel.generation += 1;
                return Ok(());
            }
            // The size field shows the size at once and until it lands, so the next step goes on
            // from it.
            SettingsAction::SetFontSize(size) => {
                state.text_drafts.insert(SettingsTextField::FontSize, size.to_string());
                core.kernel.generation += 1;
            }
            _ => {}
        }
        // The window edits what it showed; one that showed none yet edits the current value.
        let shown = state.presented.as_ref().and_then(|presented| presented.settings.clone());
        let base = shown.or_else(|| current.ui.clone());
        // The commit runs on the writer; the window shows its result once the host absorbs it.
        core.kernel.submitted += 1;
        let scheme = match action {
            SettingsAction::SetTheme(scheme) => Some(scheme),
            _ => None,
        };
        let edit = core.settings.writer.submit(WriteJob { window, base, action });
        if let Some(scheme) = scheme {
            state.scheme_edit = Some((edit, scheme));
        }
        let ready = core.settings.writer.drain();
        core.absorb(ready);
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::path::Path;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::time::{Duration, Instant};

    use codepuppy_automation::{
        AutomationTask, CatchUpPolicy, EngineRefusal, OverlapPolicy, ScheduleSpec, StageRequest, StagedProbe,
    };
    use codepuppy_contracts::entities::{
        AccountEpoch, ApprovalRequestId, AutomationId, EnginePurpose, MessageId, ServerOwner, StagedPromptRef,
    };
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_contracts::primitives::{AmbiguousCause, EpochFence, MutationFailure, Sha256Digest, UtcTimestamp};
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
    use crate::application::data_clear::CLEAR_FAILED;
    use crate::composition::engine::{
        EngineActivatorPort, EngineDemand, EngineInstanceId, EngineLivePort, EngineRuntimePorts, EngineSite,
        EngineStart,
    };
    use crate::runtime::resource_registry::DataRootKey;
    use crate::runtime::{ResourceKind, StartFailure, StopReport};

    /// Terminals that run nothing. `left` is what a shutdown leaves; each one waits for the next of
    /// `until_told`, and ends its worker when the test went away instead.
    #[derive(Default)]
    struct Terminals {
        left: usize,
        until_told: Mutex<VecDeque<Receiver<()>>>,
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
            let told = self.until_told.lock().unwrap().pop_front();
            if let Some(told) = told {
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
        let terminals = Arc::new(Terminals { until_told: Mutex::new([told].into()), ..Terminals::default() });
        let engine = Idle::default();
        let (host, lazy) = clearing_host(&root, &terminals, &engine);
        let (window, other) =
            (host.open_window(Surface::Settings).window(), host.open_window(Surface::Settings).window());
        host.workspace_action(other, WorkspaceAction::NewTerminal).unwrap();
        // The engine runs and is in use.
        let used = lazy.request_blocking(LeaseOwner::Window { id: other }, EngineDemand::user("test")).unwrap();
        assert_eq!(engine.started(), 1);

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
        assert_eq!((engine.stopped(), lazy.registry().is_dormant(ResourceKind::Engine)), (1, true));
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
        assert_eq!(engine.started(), 2);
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
            let until_told = Mutex::new((!stays).then(|| channel().1).into_iter().collect());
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

    /// The worker of a clear ends while it wipes, and the files go without it. What another lane had done
    /// for the user until then is heard of only after that, and is not shown again.
    #[test]
    fn what_was_done_before_a_clear_lost_its_worker_does_not_come_back_with_its_receipt() {
        let root = Root::new("clear-late");
        let ((mut tell, told), (hear, heard)) = (channel(), channel::<()>());
        let terminals = Arc::new(Terminals { until_told: Mutex::new([told].into()), ..Terminals::default() });
        let (host, _) = clearing_host(&root, &terminals, &Idle::default());
        let window = host.open_window(Surface::Settings).window();
        let clock = host.core.borrow().kernel.clock.clone();
        host.upsert_automation(hourly(clock.now_utc())).unwrap();
        let tasks = || host.automation_snapshot().map(|automations| automations.tasks.len());
        assert_eq!(tasks(), Some(1));
        let until = |there: &dyn Fn() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !there() {
                assert!(Instant::now() < deadline, "the clear stands at {:?}", host.clear_phase());
                host.poll_background();
            }
        };
        host.settings_action(window, SettingsAction::ClearData).unwrap();
        // The clear may look at the terminals more than once before it wipes, and does as it begins to.
        for looks in 1.. {
            until(&|| terminals.shutdowns.lock().unwrap().len() == looks);
            if matches!(host.clear_phase(), ClearPhase::Wiping { .. }) {
                break;
            }
            let (next, told) = channel();
            terminals.until_told.lock().unwrap().push_back(told);
            tell.send(()).unwrap();
            tell = next;
        }
        let view = host.core.borrow().automation.view.clone();
        let late = move || {
            heard.recv().ok();
            HostOutcome::Automation { result: Ok(()), view }
        };
        host.core.borrow_mut().submit_job(Some(window), HostJob::Automation, late).unwrap();
        drop(tell);
        until(&|| matches!(host.clear_phase(), ClearPhase::Aborted { .. }));
        assert_eq!((host.job_error(window), root.is_filled()), (Some(HostError::Interrupted), Some(false)));
        assert!(tasks() == Some(0) && host.pending_background_jobs() > 0);
        drop(hear);
        host.flush_background();
        assert_eq!((tasks(), host.pending_background_jobs()), (Some(0), 0), "it ended, and brought nothing back");
    }

    fn hourly(anchor: UtcTimestamp) -> AutomationTask {
        AutomationTask {
            id: AutomationId::new("daily").unwrap(),
            name: String::from("daily"),
            prompt: String::from("brief"),
            enabled: true,
            schedule: ScheduleSpec::Interval { every_minutes: 60 },
            overlap: OverlapPolicy::Skip,
            catch_up: CatchUpPolicy::SkipMissed,
            anchor,
            next_due: None,
            queued: None,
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
    fn a_broken_capability_document_is_mended_in_the_page_and_the_engine_keeps_its_last_good() {
        let root = Root::new("last-good");
        root.0.capability_config.commit_config(b"{ \"model\": ").unwrap();
        let (host, [window, _]) = editing(&root);
        let last_good = || match root.0.engine_config.read_last_good().unwrap() {
            RawReadOutcome::Bytes(bytes) => Some(String::from_utf8(bytes).unwrap()),
            _ => None,
        };
        let start = || {
            root.0.project_engine_config();
            last_good()
        };

        // The first start finds a broken document, so there is no last good one yet.
        assert_eq!(start(), None);
        assert_eq!(capability_text(&host, window).as_deref(), Some("{ \"model\": "), "shown, so it can be mended");
        assert_eq!(save(&host, window, "{ \"model\": \"a/one\" }"), None);
        assert!(start().unwrap().contains("a/one"));

        // Broken again outside the desktop: a start keeps the last one it could use.
        root.0.capability_config.commit_config(b"[").unwrap();
        assert!(start().unwrap().contains("a/one"));

        host.settings_action(window, SettingsAction::SelectSection(SettingsSectionTab::Permissions)).unwrap();
        host.flush_background();
        assert_eq!(save(&host, window, "{ \"model\": \"b/two\" }"), None);
        assert!(last_good().unwrap().contains("a/one"), "until the next start");
        assert!(start().unwrap().contains("b/two"));

        // An edit that is no document never reaches the disk, so the engine loses nothing.
        assert_eq!(save(&host, window, "{ broken"), Some(SettingsWriteError::InvalidInput));
        assert!(start().unwrap().contains("b/two"));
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
