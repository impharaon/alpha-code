//! Customization Center use cases: page presses change the extensions ledger on the background
//! lane; programmatic changes and engine reports run off the frame.

use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_storage::packages_db::PackageKey;
use feature_customization::ItemRef;

use super::*;

impl HostCore {
    pub(super) fn extensions_host(&self) -> MutexGuard<'_, ExtensionsHost> {
        self.extensions.host.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens the extensions host over `ledger` in place of the one held (whose ledger closes with
    /// it) and shows what it holds. The worker is idle whenever this runs: a data clear finished
    /// every queued job first.
    pub(super) fn reopen_extensions(&mut self, ledger: crate::composition::PackagesLedger) {
        let generation = self.server.engine_generation;
        let snapshot = self.extensions.runtime_snapshot.clone();
        let host = ExtensionsHost::open(ledger, snapshot, generation, self.clock.as_ref());
        let view = host.view();
        *self.extensions_host() = host;
        self.show_extensions(view);
    }

    /// Runs an extensions change on the UI thread after the worker finished, and publishes it.
    pub(super) fn extensions_inline<T>(&mut self, act: impl FnOnce(&mut ExtensionsHost, &dyn ClockPort) -> T) -> T {
        self.finish_jobs();
        let clock = Arc::clone(&self.clock);
        let (result, view) = {
            let mut host = self.extensions_host();
            let result = act(&mut host, clock.as_ref());
            (result, host.view())
        };
        self.show_extensions(view);
        self.generation += 1;
        result
    }

    /// Queues a ledger change of `window`'s press on the background lane; a lane that cannot take
    /// it refuses the press by name. `removing` is the entry the change takes off the page.
    fn extensions_job(
        &mut self,
        window: WindowId,
        removing: Option<ItemRef>,
        act: impl FnOnce(&mut ExtensionsHost, UtcTimestamp) -> Result<(), CustomizationError> + Send + 'static,
    ) -> Result<(), HostError> {
        let host = Arc::clone(&self.extensions.host);
        let now = self.clock.now_utc();
        self.submit_job(Some(window), HostJob::Extensions, move || {
            let mut host = host.lock().unwrap_or_else(PoisonError::into_inner);
            let result = act(&mut host, now);
            let removed = removing.filter(|_| result.is_ok());
            HostOutcome::Extensions { result, removed, view: host.view() }
        })?;
        Ok(())
    }

    pub(super) fn customization_props(
        &self,
        window: WindowId,
        state: &WindowState,
    ) -> feature_customization::ViewProps {
        let project = self.chat_project(window).map(|(project, ..)| project);
        customization_binding::props(&self.extensions.view, &state.customization, project.as_ref())
    }
}

impl DesktopHost {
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

    /// Forwards a Customization Center action. A change is written to the extensions ledger on the
    /// background worker, so the press never waits for the disk; the page shows the committed rows
    /// until it lands, and its failure is named in the window.
    pub fn customization_action(&self, window: WindowId, action: CustomizationAction) -> Result<(), HostError> {
        let key = |item: ItemRef| PackageKey { id: item.id, scope: item.scope };
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let state = core.windows.get_mut(&window).ok_or(HostError::UnknownWindow)?;
        core.generation += 1;
        match action {
            CustomizationAction::SelectChannel(channel) => {
                state.customization = CustomizationWindow { channel, ..CustomizationWindow::default() };
            }
            CustomizationAction::Select(item) => state.customization.selected = Some(item),
            CustomizationAction::ToggleEnabled { item, enabled } => {
                let key = key(item);
                core.extensions_job(window, None, move |host, now| host.set_enabled(&key, enabled, now))?;
            }
            CustomizationAction::Uninstall(item) => {
                let key = key(item.clone());
                core.extensions_job(window, Some(item), move |host, now| host.uninstall(&key, now))?;
            }
            CustomizationAction::GrantProjectTrust(project) => {
                let directory =
                    core.chat_project(window).map(|(_, _, directory)| directory).ok_or(HostError::NoWorkspace)?;
                core.extensions_job(window, None, move |host, now| host.grant_project_trust(project, directory, now))?;
            }
            CustomizationAction::ResetQuarantine(item) => {
                core.extensions_job(window, None, move |host, _| host.reset_quarantine(&item.id))?;
            }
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

    /// Installs (or updates) one package in a single ledger transaction, after every change queued
    /// before it. Never from a press handler.
    pub fn install_package(&self, install: &codepuppy_storage::packages_db::PackageInstall) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        Ok(core.extensions_inline(|host, clock| host.install(install, clock.now_utc()))?)
    }

    /// The effective state of a package, as the Customization Center and the engine snapshot read it.
    pub fn package_state(
        &self,
        id: &PackageId,
        scope: &codepuppy_contracts::entities::InstallScope,
    ) -> Option<codepuppy_extensions::governance::PackageRuntimeState> {
        self.core.borrow().extensions.view.state_of(id, scope)
    }

    /// Whether an uninstalled preinstalled package left its tombstone. Reads the ledger, so never
    /// from a frame or a press handler.
    pub fn package_tombstoned(&self, id: &PackageId) -> Result<bool, HostError> {
        Ok(self.core.borrow_mut().extensions_inline(|host, _| host.is_tombstoned(id))?)
    }

    /// What startup recovery of the extensions ledger found.
    pub fn ledger_recovery(&self) -> LedgerRecovery {
        self.core.borrow_mut().extensions_inline(|host, _| host.recovery())
    }

    /// Starts one host-code load attempt.
    pub fn begin_host_code(&self, attempt: codepuppy_extensions::supervisor::BeginAttempt) -> Result<(), HostError> {
        Ok(self.core.borrow_mut().extensions_inline(|host, _| host.begin_host_code(attempt))?)
    }

    /// A host-code crash the engine adapter observed.
    pub fn report_host_code_crash(
        &self,
        report: &codepuppy_extensions::supervisor::CrashReport,
    ) -> Vec<codepuppy_extensions::supervisor::SupervisorEvent> {
        self.core.borrow_mut().extensions_inline(|host, clock| host.host_code_crashed(report, clock))
    }

    /// What the current engine generation loaded, by package.
    pub fn extensions_loaded(&self, loaded: std::collections::HashMap<PackageKey, ContentDigest>) {
        self.core.borrow_mut().extensions_inline(|host, _| host.engine_loaded(loaded));
    }

    /// What the engine adapter knows about a connector.
    pub fn report_connector(&self, id: PackageId, facts: ConnectorFacts) {
        self.core.borrow_mut().extensions_inline(|host, _| host.report_connector(id, facts));
    }
}
