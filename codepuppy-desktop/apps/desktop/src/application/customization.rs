//! Customization Center use cases: the extensions ledger and host-code supervision.

use super::*;

impl HostCore {
    /// Opens the extensions host over `ledger` and republishes what it holds.
    pub(super) fn open_extensions(&self, ledger: crate::composition::PackagesLedger) -> ExtensionsHost {
        let generation = self.server.engine_generation;
        ExtensionsHost::open(ledger, self.extensions.runtime_snapshot.clone(), generation, self.clock.as_ref())
    }

    pub(super) fn customization_props(
        &self,
        window: WindowId,
        state: &WindowState,
    ) -> feature_customization::ViewProps {
        let project = self.chat_project(window).map(|(project, ..)| project);
        customization_binding::props(&self.extensions.host, &state.customization, project.as_ref())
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
                state.customization = CustomizationWindow { channel, selected: None };
            }
            CustomizationAction::Select(item) => state.customization.selected = Some(item),
            CustomizationAction::ToggleEnabled { item, enabled } => {
                let key = PackageKey { id: item.id, scope: item.scope };
                core.extensions.host.set_enabled(&key, enabled, now)?;
            }
            CustomizationAction::Uninstall(item) => {
                let key = PackageKey { id: item.id, scope: item.scope };
                core.extensions.host.uninstall(&key, now)?;
                if let Some(state) = core.windows.get_mut(&window) {
                    state.customization.selected = None;
                }
            }
            CustomizationAction::GrantProjectTrust(project) => {
                let directory =
                    core.chat_project(window).map(|(_, _, directory)| directory).ok_or(HostError::NoWorkspace)?;
                core.extensions.host.grant_project_trust(project, directory, now)?;
            }
            CustomizationAction::ResetQuarantine(item) => core.extensions.host.reset_quarantine(&item.id)?,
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
        Ok(core.extensions.host.install(install, now)?)
    }

    /// The effective state of a package, as the Customization Center and the engine snapshot read it.
    pub fn package_state(
        &self,
        id: &PackageId,
        scope: &codepuppy_contracts::entities::InstallScope,
    ) -> Option<codepuppy_extensions::governance::PackageRuntimeState> {
        self.core.borrow().extensions.host.state_of(id, scope)
    }

    /// Whether an uninstalled preinstalled package left its tombstone.
    pub fn package_tombstoned(&self, id: &PackageId) -> Result<bool, HostError> {
        Ok(self.core.borrow().extensions.host.is_tombstoned(id)?)
    }

    /// What startup recovery of the extensions ledger found.
    pub fn ledger_recovery(&self) -> LedgerRecovery {
        self.core.borrow().extensions.host.recovery()
    }

    /// Starts one host-code load attempt.
    pub fn begin_host_code(&self, attempt: codepuppy_extensions::supervisor::BeginAttempt) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        Ok(core.extensions.host.begin_host_code(attempt)?)
    }

    /// A host-code crash the engine adapter observed.
    pub fn report_host_code_crash(
        &self,
        report: &codepuppy_extensions::supervisor::CrashReport,
    ) -> Vec<codepuppy_extensions::supervisor::SupervisorEvent> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        core.generation += 1;
        core.extensions.host.host_code_crashed(report, core.clock.as_ref())
    }

    /// What the current engine generation loaded, by package.
    pub fn extensions_loaded(
        &self,
        loaded: std::collections::HashMap<codepuppy_storage::packages_db::PackageKey, ContentDigest>,
    ) {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        core.extensions.host.engine_loaded(loaded);
    }

    /// What the engine adapter knows about a connector.
    pub fn report_connector(&self, id: PackageId, facts: ConnectorFacts) {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        core.extensions.host.report_connector(id, facts);
    }
}
