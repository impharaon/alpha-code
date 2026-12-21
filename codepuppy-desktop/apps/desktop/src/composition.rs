//! Adapter construction for one channel data root, and the ports a [`crate::DesktopHost`] is
//! built from. Swapping a port (replay or file registration, in-memory or file settings) is a
//! composition-root decision only: no domain, feature or binding changes with it.

use std::io;
use std::path::Path;
use std::sync::Arc;

use codepuppy_account::{
    CredentialRecord, CredentialSlot, DiscoveredEndpoints, EnvironmentTier, EnvironmentsV1, Persisted,
    ProcessEndpointOverrides, RestoredAccount,
};
use codepuppy_contracts::entities::{AccountEpoch, CanonicalDirectory, EngineGeneration, EnginePurpose, WorkspaceId};
use codepuppy_contracts::layout::{DataRootLayout, EngineStorageRoots, LayoutError, LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::ports::{ClockPort, IdMintPort};
use codepuppy_contracts::primitives::{MutationFailure, RevisionToken};
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};
use codepuppy_engine::{
    EngineConfigFiles, EngineConfigPathError, EngineStorageSet, FileRegistrationSource, PerceptionFiles,
    ProjectionReport, project_user_engine_config, resolve_engine_storage,
};
use codepuppy_models::{AccountFacts, CatalogFacts, RegistrationSource};
use codepuppy_platform::web_surface::{EpochWipeReport, ManagedWebSurfaceCarrier, NativeWebViewBackend};
use codepuppy_platform::{EgressProxyHost, OsSecretSource, PlatformError, SecretSource};
use codepuppy_settings::CapabilityEditService;
use codepuppy_storage::{
    AppStateFileStore, CapabilityConfigFileStore, CredentialFileStore, CredentialSealer, EngineInputFiles,
    EngineStorageError, MemoryFileStore, SettingsFileStore, UnavailableSealer, WriteHardening, resolve_data_layout,
    user_memory_dir,
};
use codepuppy_ui::Locale;
use codepuppy_workspace::MemoryPorts;

use crate::bindings::account::{AccountGateway, UnavailableAccountGateway, process_endpoints};

/// Storage hardening backed by the platform adapter (storage may not use OS APIs itself).
#[derive(Clone, Copy, Debug, Default)]
pub struct PlatformWriteHardening;

impl WriteHardening for PlatformWriteHardening {
    fn restrict_to_owner(&self, path: &Path) -> io::Result<()> {
        codepuppy_platform::restrict_file_to_owner(path)
    }

    fn sync_directory(&self, directory: &Path) -> io::Result<()> {
        codepuppy_platform::sync_directory(directory)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CompositionError {
    #[error(transparent)]
    Platform(#[from] PlatformError),
    #[error(transparent)]
    Layout(#[from] LayoutError),
    #[error(transparent)]
    EngineStorage(#[from] EngineStorageError),
    #[error(transparent)]
    EngineConfig(#[from] EngineConfigPathError),
}

/// Adapters composed for one data root.
#[derive(Clone, Debug)]
pub struct Composition {
    pub layout: ResolvedDataLayout,
    pub settings: SettingsFileStore,
    pub engine_storage: EngineStorageSet,
    /// The user capability config and the last-good input of each engine purpose.
    pub engine_config: EngineConfigFiles,
    /// The account's credential files; login credentials are sealed by the key store.
    pub credentials: CredentialFileStore,
    /// The app-shell state file.
    pub app_state: AppStateFileStore,
    /// The user capability config, for the settings domain's capability editor.
    pub capability_config: CapabilityConfigFileStore,
    /// The identity and behavior files the engine reads.
    pub perception: PerceptionFiles,
    /// The endpoint route word and the imported instructions directory the engine reads.
    pub engine_inputs: EngineInputFiles,
    hardening: Arc<PlatformWriteHardening>,
}

/// Composes the adapters of `layout`. Pure construction: nothing is read or written. This build
/// has no operating-system key store, so a sign-in is kept in memory only for the run.
pub fn compose(layout: &DataRootLayout, engine_roots: &EngineStorageRoots) -> Result<Composition, CompositionError> {
    compose_with_sealer(layout, engine_roots, Arc::new(UnavailableSealer))
}

/// [`compose`] with the key store that seals login credentials.
pub fn compose_with_sealer(
    layout: &DataRootLayout,
    engine_roots: &EngineStorageRoots,
    sealer: Arc<dyn CredentialSealer>,
) -> Result<Composition, CompositionError> {
    let resolved = resolve_data_layout(layout)?;
    let hardening = Arc::new(PlatformWriteHardening);
    let settings = SettingsFileStore::new(&resolved, hardening.clone());
    let engine_storage = resolve_engine_storage(&resolved, engine_roots, None)?;
    let engine_config = EngineConfigFiles::new(&resolved, hardening.clone())?;
    let credentials = CredentialFileStore::new(&resolved, hardening.clone(), sealer);
    let app_state = AppStateFileStore::new(&resolved, hardening.clone());
    let capability_config = CapabilityConfigFileStore::new(&resolved, hardening.clone());
    let perception = PerceptionFiles::new(&resolved, hardening.clone())?;
    let engine_inputs = EngineInputFiles::new(&resolved, hardening.clone());
    Ok(Composition {
        layout: resolved,
        settings,
        engine_storage,
        engine_config,
        credentials,
        app_state,
        capability_config,
        perception,
        engine_inputs,
        hardening,
    })
}

impl Composition {
    /// File-backed ports of this data root: the settings document and the engine models file.
    pub fn host_ports(
        &self,
        generation: EngineGeneration,
        clock: Arc<dyn ClockPort>,
        ids: Arc<dyn IdMintPort>,
        prompts: Option<Arc<dyn codepuppy_session::Ports>>,
    ) -> HostPorts {
        HostPorts {
            settings: Box::new(self.settings.clone()),
            registration: Box::new(FileRegistrationSource::new(&self.layout, generation)),
            prompts,
            clock,
            ids,
        }
    }

    /// Projects the user capability config into `purpose`'s last-good engine input. Each
    /// purpose keeps its own last-good document; a broken config never borrows the other's.
    pub fn project_engine_config(&self, purpose: EnginePurpose) -> ProjectionReport {
        project_user_engine_config(&self.engine_config, purpose, None)
    }

    /// The capability editor over this data root's config file.
    pub fn capability_service(&self) -> CapabilityEditService<CapabilityConfigFileStore> {
        CapabilityEditService::new(self.capability_config.clone())
    }

    /// The user's memory files inside `user_workspace` (the user-visible workspace directory).
    pub fn memory_store(&self, user_workspace: &Path) -> MemoryFileStore {
        MemoryFileStore::new(user_memory_dir(user_workspace), self.hardening.clone())
    }

    /// Account, memory and app-state ports of this data root. The credential files are read once
    /// here, without changing them; process endpoint pins come from `read_variable`.
    pub fn wave1_ports(
        &self,
        user_workspace: Option<&Path>,
        read_variable: impl Fn(&str) -> Option<String>,
    ) -> Wave1Ports {
        let report = self.credentials.read_restored();
        let mut ports = Wave1Ports::detached();
        ports.credentials = Box::new(self.credentials.clone());
        ports.restored = report.restored;
        ports.unreadable_credentials = report.unreadable;
        ports.process_endpoints = process_endpoints(read_variable);
        ports.memory = user_workspace.map(|dir| Box::new(self.memory_store(dir)) as Box<dyn MemoryPorts>);
        ports.app_state = Some(self.app_state.clone());
        ports
    }
}

/// Something that must forget the previous account when the account epoch advances.
pub trait AccountEpochSink: Send + Sync {
    /// Closes or wipes whatever belongs to an earlier epoch.
    fn account_epoch_changed(&self, epoch: AccountEpoch) -> EpochWipeReport;
}

impl<B: NativeWebViewBackend> AccountEpochSink for ManagedWebSurfaceCarrier<B> {
    fn account_epoch_changed(&self, epoch: AccountEpoch) -> EpochWipeReport {
        self.on_account_epoch_changed(epoch)
    }
}

/// Credential storage that keeps nothing: every write is refused, so a sign-in lives in memory
/// for the run and a key edit is refused.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoCredentialStorage;

impl codepuppy_account::Ports for NoCredentialStorage {
    fn store(&self, _record: CredentialRecord<'_>) -> Persisted {
        Err(MutationFailure::definite(StorageFailure::Other))
    }

    fn clear(&self, _slot: CredentialSlot) -> Persisted {
        Ok(())
    }

    fn store_discovery(&self, _discovery: &DiscoveredEndpoints) -> Persisted {
        Err(MutationFailure::definite(StorageFailure::Other))
    }
}

/// The account, memory, app-state and fence ports of the first wave of desktop domains.
pub struct Wave1Ports {
    pub credentials: Box<dyn codepuppy_account::Ports>,
    /// What the credential files held at start.
    pub restored: RestoredAccount,
    /// Credential files that exist but could not be read; kept as they are.
    pub unreadable_credentials: Vec<LayoutKey>,
    pub tier: EnvironmentTier,
    pub process_endpoints: ProcessEndpointOverrides,
    pub gateway: Arc<dyn AccountGateway>,
    pub secrets: Arc<dyn SecretSource>,
    /// The user's memory files; `None` shows the memory as unavailable.
    pub memory: Option<Box<dyn MemoryPorts>>,
    pub app_state: Option<AppStateFileStore>,
    /// The web surface carrier whose wallet sessions belong to one account epoch.
    pub web_surfaces: Option<Arc<dyn AccountEpochSink>>,
    /// The engine's egress proxy, fenced by account epoch and engine generation.
    pub egress: Option<Arc<EgressProxyHost>>,
    pub engine_generation: EngineGeneration,
}

impl Wave1Ports {
    /// Ports that keep nothing and reach nothing: no credential is written, no memory file is
    /// read, no network sign-in is possible.
    pub fn detached() -> Wave1Ports {
        Wave1Ports {
            credentials: Box::new(NoCredentialStorage),
            restored: RestoredAccount::default(),
            unreadable_credentials: Vec::new(),
            tier: EnvironmentTier::Prod,
            process_endpoints: ProcessEndpointOverrides::default(),
            gateway: Arc::new(UnavailableAccountGateway),
            secrets: Arc::new(OsSecretSource),
            memory: None,
            app_state: None,
            web_surfaces: None,
            egress: None,
            engine_generation: EngineGeneration::new(1),
        }
    }

    /// The locked endpoint registry of this build.
    pub fn registry() -> Option<EnvironmentsV1> {
        EnvironmentsV1::locked().ok()
    }
}

/// The ports a desktop host is composed from.
pub struct HostPorts {
    pub settings: Box<dyn codepuppy_settings::Ports>,
    pub registration: Box<dyn RegistrationSource>,
    /// The engine prompt transport; `None` until an engine is connected, so sends report
    /// that nothing was sent instead of pretending.
    pub prompts: Option<Arc<dyn codepuppy_session::Ports>>,
    pub clock: Arc<dyn ClockPort>,
    pub ids: Arc<dyn IdMintPort>,
}

/// The workspace windows compose drafts for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workspace {
    pub id: WorkspaceId,
    pub directory: CanonicalDirectory,
}

/// Facts the host starts with that no T05 domain publishes yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostConfig {
    pub workspace: Workspace,
    /// Account facts of the current epoch, as the account domain will publish them.
    pub account: AccountFacts,
    pub catalog: CatalogFacts,
    pub locale: Locale,
}

/// Settings storage behind one trait object, so the serial queue is the same type whichever
/// store the composition root chose.
pub struct SettingsPortsBox(Box<dyn codepuppy_settings::Ports>);

impl SettingsPortsBox {
    pub fn new(ports: Box<dyn codepuppy_settings::Ports>) -> Self {
        Self(ports)
    }
}

impl codepuppy_settings::Ports for SettingsPortsBox {
    fn read_document(&self) -> Result<RawReadOutcome, StorageFailure> {
        self.0.read_document()
    }

    fn commit_document(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        self.0.commit_document(bytes)
    }

    fn quarantine_corrupt(&self, raw: &[u8]) -> Result<(), StorageFailure> {
        self.0.quarantine_corrupt(raw)
    }
}

/// Short, display-only form of a revision token.
pub fn short_revision(revision: &RevisionToken) -> String {
    let text = revision.encode();
    let digest = text.rsplit(':').next().unwrap_or(&text);
    digest.chars().take(12).collect()
}
