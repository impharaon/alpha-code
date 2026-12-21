//! Adapter construction for one channel data root, and the ports a [`crate::DesktopHost`] is
//! built from. Swapping a port (replay or file registration, in-memory or file settings) is a
//! composition-root decision only: no domain, feature or binding changes with it.

use std::io;
use std::path::Path;
use std::sync::Arc;

use codepuppy_contracts::entities::{CanonicalDirectory, EngineGeneration, EnginePurpose, WorkspaceId};
use codepuppy_contracts::layout::{DataRootLayout, EngineStorageRoots, LayoutError, ResolvedDataLayout};
use codepuppy_contracts::ports::{ClockPort, IdMintPort};
use codepuppy_contracts::primitives::{MutationFailure, RevisionToken};
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};
use codepuppy_engine::{
    EngineConfigFiles, EngineConfigPathError, EngineStorageSet, FileRegistrationSource, ProjectionReport,
    project_user_engine_config, resolve_engine_storage,
};
use codepuppy_models::{AccountFacts, CatalogFacts, RegistrationSource};
use codepuppy_platform::PlatformError;
use codepuppy_storage::{EngineStorageError, SettingsFileStore, WriteHardening, resolve_data_layout};
use codepuppy_ui::Locale;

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
}

/// Composes the adapters of `layout`. Pure construction: nothing is read or written.
pub fn compose(layout: &DataRootLayout, engine_roots: &EngineStorageRoots) -> Result<Composition, CompositionError> {
    let resolved = resolve_data_layout(layout)?;
    let hardening = Arc::new(PlatformWriteHardening);
    let settings = SettingsFileStore::new(&resolved, hardening.clone());
    let engine_storage = resolve_engine_storage(&resolved, engine_roots, None)?;
    let engine_config = EngineConfigFiles::new(&resolved, hardening)?;
    Ok(Composition { layout: resolved, settings, engine_storage, engine_config })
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
