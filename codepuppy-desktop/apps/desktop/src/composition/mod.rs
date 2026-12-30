//! Adapter construction for one channel data root, and the one place a [`DesktopHost`] is built.
//! Swapping a port (replay or file registration, in-memory or file settings) is a composition-root
//! decision only: no domain, feature or binding changes with it.
//!
//! [`profiles`] names the four compositions, [`production`] wires every capability to its real
//! adapter and refuses one that is missing, [`engine`] holds the engine as an on-demand resource,
//! [`managed_engine`] starts it and [`local`] has the adapters that need nothing but this machine and
//! the data root.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use codepuppy_account::{EnvironmentTier, EnvironmentsV1, ProcessEndpointOverrides};
use codepuppy_contracts::entities::{AccountEpoch, CanonicalDirectory, EngineGeneration, WindowId};
use codepuppy_contracts::layout::{
    DataRootLayout, EngineStoragePaths, EngineStorageRoots, LayoutError, ResolvedDataLayout,
};
use codepuppy_contracts::ports::{ClockPort, IdMintPort, TimestampedIdMint};
use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};
use codepuppy_engine::{
    EngineConfigFiles, EngineConfigPathError, FileRegistrationSource, PerceptionFiles, ProjectionReport,
    project_user_engine_config, resolve_engine_storage,
};
use codepuppy_models::{AccountFacts, CatalogFacts, RegistrationSource};
use codepuppy_platform::network::UploadShelf;
use codepuppy_platform::web_surface::{
    EpochWipeReport, ManagedWebSurfaceCarrier, NativeWebViewBackend, SurfaceBounds, ViewContainer, WalletOwner,
};
use codepuppy_platform::{
    DrawingDesk, OsSecretSource, PlatformAccountGateway, PlatformError, PtySupervisor, RootOwnership, SecretSource,
    SystemClock,
};
use codepuppy_preview::{PreviewReadPort, SlidesPort};
use codepuppy_settings::CapabilityEditService;
use codepuppy_settings::runtimes::RuntimesPort;
use codepuppy_storage::{
    AppStateFileStore, ApprovalDecisionJournalStore, AutomationsFileStore, CapabilityConfigFileStore,
    CloudStateFileStore, CredentialFileStore, CredentialLook, CredentialSealer, CustomProvidersFileStore,
    DataRootWiper, EngineInputFiles, EngineStorageError, ExtensionRuntimeSnapshotStore, MemoryFileStore, PackagesDb,
    PackagesDbError, PolicyJsonStores, ProjectsFileStore, SettingsFileStore, UnavailableSealer, UnsavedFilesStore,
    UnsentTextsFileStore, WorkspaceFileStore, WriteHardening, resolve_data_layout,
};
use codepuppy_ui::Locale;
use codepuppy_workspace::{FolderDisk, MemoryPorts, WorkspaceFsPorts};

use codepuppy_permissions::ApprovalReplyPort;
use codepuppy_permissions::directory_fence::ProtectedRoots;
use codepuppy_session::EngineControlPort;

use crate::application::ConnectorAppsPort;
use crate::application::extensions_host::CustomizationServices;
use crate::application::system::SystemPorts;
use crate::application::{DesktopHost, PreviewViewsPort, UserFiles};
use crate::bindings::account::{AccountGateway, GatewayError, UnavailableAccountGateway, process_endpoints};

pub mod account_link;
pub mod chats;
mod computer;
mod connector_apps;
pub mod connectors;
mod containers;
mod documents;
pub mod egress;
pub mod engine;
mod free_places;
mod launches;
pub mod local;
mod local_reach;
mod login_shell;
pub mod managed_engine;
pub mod own_tools;
mod package_commands;
mod pinned_files;
pub mod production;
pub mod profiles;
pub mod projects;
mod runtimes;
mod services;
pub(crate) mod system;
mod terminals;

use self::account_link::{AccountLink, CatalogFeedPort};
use self::egress::EngineEgress;
use self::engine::LazyEngine;
use self::local::{LexicalWorkspaces, LocalPreviewAuthority, WorkspaceRoots, workspace_file_reader};
use self::projects::UserProjects;
use crate::runtime::{Crew, DEFAULT_CAPACITY, RuntimeDiagnostics};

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

    fn exchange(&self, one: &Path, other: &Path) -> io::Result<()> {
        codepuppy_platform::exchange(one, other)
    }
}

/// The files and the git of this computer, for the folders that are open. Pending commit records
/// live in `<data root>/state/file-commits.json` and both save and Git restore share one executor.
pub(crate) fn system_disk(layout: &ResolvedDataLayout) -> FolderDisk {
    let keep_permissions = codepuppy_platform::pty::keep_permissions;
    let files: Arc<dyn codepuppy_workspace::FolderFilesPort> = Arc::new(codepuppy_platform::PlatformWorkspaceFs);
    let store: Arc<dyn codepuppy_workspace::FileReplacePort> =
        Arc::new(WorkspaceFileStore::new(layout, Arc::new(PlatformWriteHardening), keep_permissions));
    let git = Arc::new(codepuppy_platform::PlatformFolderGit::new(Arc::clone(&store), Arc::clone(&files)));
    FolderDisk { files, store, git }
}

#[cfg(test)]
pub(crate) fn test_system_disk(record_file: PathBuf) -> FolderDisk {
    let keep_permissions = codepuppy_platform::pty::keep_permissions;
    let files: Arc<dyn codepuppy_workspace::FolderFilesPort> = Arc::new(codepuppy_platform::PlatformWorkspaceFs);
    let store: Arc<dyn codepuppy_workspace::FileReplacePort> =
        Arc::new(WorkspaceFileStore::in_record_file(record_file, Arc::new(PlatformWriteHardening), keep_permissions));
    let git = Arc::new(codepuppy_platform::PlatformFolderGit::new(Arc::clone(&store), Arc::clone(&files)));
    FolderDisk { files, store, git }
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
    /// Production serves every capability or is not composed at all.
    #[error("{capability}: no provider for {port}")]
    MissingProvider { capability: &'static str, port: &'static str },
    #[error("{capability}: {adapter} is not the production adapter of {port}")]
    NotAProductionAdapter { capability: &'static str, port: &'static str, adapter: &'static str },
    /// This process claimed another data root than the one it is about to write.
    #[error("the data root is not the one this process holds")]
    OtherDataRoot,
}

/// Whether `ownership` is about the data root of `layout`: only its one process writes it.
fn owned(layout: &DataRootLayout, ownership: &RootOwnership) -> Result<(), CompositionError> {
    ownership.is_of(layout.root.as_path()).then_some(()).ok_or(CompositionError::OtherDataRoot)
}

/// Adapters composed for one data root.
#[derive(Clone, Debug)]
pub struct Composition {
    pub layout: ResolvedDataLayout,
    pub settings: SettingsFileStore,
    pub engine_storage: EngineStoragePaths,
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
    /// The one-click data clear of this data root.
    pub wiper: DataRootWiper,
    /// The engine's extension runtime snapshot, published only from committed ledger rows.
    pub runtime_snapshot: ExtensionRuntimeSnapshotStore,
    /// The user's custom model endpoints.
    pub custom_providers: CustomProvidersFileStore,
    /// Saved capability rules, write locations and egress documents.
    pub policy: PolicyJsonStores,
    /// The projects the user opened.
    pub projects: ProjectsFileStore,
    /// Automation definitions, run files and the tasks-and-runs ledger.
    pub automations: AutomationsFileStore,
    /// Pending cloud runs and the chat archive cursor.
    pub cloud_state: CloudStateFileStore,
    /// What was typed in the chats and not sent.
    pub unsent_texts: UnsentTextsFileStore,
    pub unsaved_files: UnsavedFilesStore,
    /// The write-ahead record of approval decisions whose engine reply is not yet confirmed.
    pub approval_journal: ApprovalDecisionJournalStore,
    /// How every store of this data root restricts and syncs its files; the extensions ledger
    /// opens with it when a host is built.
    hardening: Hardening,
    /// Seals package credentials in the extensions ledger.
    package_sealer: Sealer,
}

/// A data root whose account credential sealer is wired and which requires an explicit package
/// credential sealer via [`Self::with_package_sealer`] before becoming a [`Composition`].
#[derive(Debug)]
pub struct SealedAccountComposition {
    layout: ResolvedDataLayout,
    settings: SettingsFileStore,
    engine_storage: EngineStoragePaths,
    engine_config: EngineConfigFiles,
    credentials: CredentialFileStore,
    app_state: AppStateFileStore,
    capability_config: CapabilityConfigFileStore,
    perception: PerceptionFiles,
    engine_inputs: EngineInputFiles,
    wiper: DataRootWiper,
    runtime_snapshot: ExtensionRuntimeSnapshotStore,
    custom_providers: CustomProvidersFileStore,
    policy: PolicyJsonStores,
    projects: ProjectsFileStore,
    automations: AutomationsFileStore,
    cloud_state: CloudStateFileStore,
    unsent_texts: UnsentTextsFileStore,
    unsaved_files: UnsavedFilesStore,
    approval_journal: ApprovalDecisionJournalStore,
    hardening: Hardening,
}

impl SealedAccountComposition {
    /// Hands `sealer` into the extensions ledger for package credentials, completing the composition.
    pub fn with_package_sealer(self, sealer: Arc<dyn CredentialSealer>) -> Composition {
        Composition {
            layout: self.layout,
            settings: self.settings,
            engine_storage: self.engine_storage,
            engine_config: self.engine_config,
            credentials: self.credentials,
            app_state: self.app_state,
            capability_config: self.capability_config,
            perception: self.perception,
            engine_inputs: self.engine_inputs,
            wiper: self.wiper,
            runtime_snapshot: self.runtime_snapshot,
            custom_providers: self.custom_providers,
            policy: self.policy,
            projects: self.projects,
            automations: self.automations,
            cloud_state: self.cloud_state,
            unsent_texts: self.unsent_texts,
            unsaved_files: self.unsaved_files,
            approval_journal: self.approval_journal,
            hardening: self.hardening,
            package_sealer: Sealer(sealer),
        }
    }
}

/// The write hardening a composition keeps for the stores it opens later.
#[derive(Clone)]
struct Hardening(Arc<dyn WriteHardening>);

impl std::fmt::Debug for Hardening {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Hardening")
    }
}

/// The sealer a composition keeps for the extensions ledger it opens later.
#[derive(Clone)]
struct Sealer(Arc<dyn CredentialSealer>);

impl std::fmt::Debug for Sealer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sealer")
    }
}

/// Composes the adapters of `layout`. Pure construction: nothing is read or written. This build
/// has no operating-system key store, so a sign-in is kept in memory only for the run.
pub fn compose(layout: &DataRootLayout, engine_roots: &EngineStorageRoots) -> Result<Composition, CompositionError> {
    let unavailable: Arc<dyn CredentialSealer> = Arc::new(UnavailableSealer);
    Ok(compose_with_sealer(layout, engine_roots, Arc::clone(&unavailable))?.with_package_sealer(unavailable))
}

/// [`compose`] with the key store that seals login credentials; callers must finish wiring by
/// passing an explicit package credential sealer via [`SealedAccountComposition::with_package_sealer`].
pub fn compose_with_sealer(
    layout: &DataRootLayout,
    engine_roots: &EngineStorageRoots,
    sealer: Arc<dyn CredentialSealer>,
) -> Result<SealedAccountComposition, CompositionError> {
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
    let wiper = DataRootWiper::new(&resolved, hardening.clone());
    let runtime_snapshot = ExtensionRuntimeSnapshotStore::new(&resolved, hardening.clone());
    let custom_providers = CustomProvidersFileStore::new(&resolved, hardening.clone());
    let policy = PolicyJsonStores::new(&resolved, hardening.clone());
    let projects = ProjectsFileStore::new(&resolved, hardening.clone());
    let automations = AutomationsFileStore::new(&resolved, hardening.clone());
    let cloud_state = CloudStateFileStore::new(&resolved, hardening.clone());
    let unsent_texts = UnsentTextsFileStore::new(&resolved, hardening.clone());
    let unsaved_files = UnsavedFilesStore::new(&resolved, hardening.clone());
    let approval_journal = ApprovalDecisionJournalStore::new(&resolved, hardening.clone());
    Ok(SealedAccountComposition {
        layout: resolved,
        settings,
        engine_storage,
        engine_config,
        credentials,
        app_state,
        capability_config,
        perception,
        engine_inputs,
        wiper,
        runtime_snapshot,
        custom_providers,
        policy,
        projects,
        automations,
        cloud_state,
        unsent_texts,
        unsaved_files,
        approval_journal,
        hardening: Hardening(hardening),
    })
}

impl Composition {
    /// Replaces the sealer wired into the extensions ledger for package credentials.
    pub fn with_package_sealer(mut self, sealer: Arc<dyn CredentialSealer>) -> Self {
        self.package_sealer = Sealer(sealer);
        self
    }

    /// Where the extensions ledger of this data root opens from.
    pub(crate) fn packages_source(&self) -> PackagesLedgerSource {
        PackagesLedgerSource {
            layout: self.layout.clone(),
            hardening: self.hardening.clone(),
            sealer: self.package_sealer.clone(),
        }
    }

    /// Projects the user capability config into the last-good input of the engine, which a broken
    /// config leaves as it was.
    pub fn project_engine_config(&self) -> ProjectionReport {
        project_user_engine_config(&self.engine_config, None)
    }

    /// The capability editor over this data root's config file.
    pub fn capability_service(&self) -> CapabilityEditService<CapabilityConfigFileStore> {
        CapabilityEditService::new(self.capability_config.clone())
    }

    /// The data root as no directory-write approval may reach it. It is looked up when an approval is
    /// decided, off the frame: a first run has no data root to look up when it starts.
    fn protected_roots(&self) -> impl Fn() -> ProtectedRoots + Send + Sync + use<> {
        let root = self.layout.root().to_path_buf();
        move || {
            let canonical = codepuppy_platform::directory_identity(&root).map_or_else(
                |_| root.to_string_lossy().into_owned(),
                |identity| identity.canonical.to_string_lossy().into_owned(),
            );
            ProtectedRoots::new(CanonicalDirectory::new(canonical).into_iter().collect())
        }
    }

    /// Builds the desktop host of this data root. Every store the host keeps (settings,
    /// credentials, discovery, app state, memory) and the data-clear wipe are this data root's;
    /// `environment` supplies only what lies outside it and says whether the stored state is
    /// restored here, before the first frame, or right after it. Credential files are read without
    /// changing them. The binary and every test build their host here: there is no second way to
    /// assemble one.
    pub fn desktop_host(&self, config: HostConfig, environment: HostEnvironment) -> DesktopHost {
        let packages_source = self.packages_source();
        // Only an existing extensions ledger is opened (and recovered) at startup; a fresh data root
        // gets its ledger from the first install.
        let packages = match environment.start {
            StartOrder::BeforeFirstFrame => packages_source.open(),
            StartOrder::AfterFirstFrame => packages_source.unopened(),
        };
        let roots = WorkspaceRoots::default();
        let HostEnvironment {
            clock,
            ids,
            engine_generation,
            prompts,
            gateway,
            secrets,
            process_endpoints,
            tier,
            web_surfaces,
            wallet_page,
            catalog_feed,
            uploads,
            egress,
            registration,
            settings,
            engine_control,
            approvals,
            automation_engine,
            cloud_transport,
            preview_authority,
            engine,
            workspace_fs,
            workspace_disk,
            user_files,
            system,
            pty,
            customization,
            preview_reader,
            preview_views,
            slides,
            connector_apps,
            drawings,
            account_link,
            runtimes,
            diagnostics,
            crew,
            start,
        } = environment;
        // The host's own preview authority names real workspace files, so they are read here too; an
        // injected authority comes with its own reader, or leaves the reads to its adapter.
        let preview_reader = preview_reader.or_else(|| {
            preview_authority.is_none().then(|| Arc::new(workspace_file_reader()) as Arc<dyn PreviewReadPort>)
        });
        let egress_desk = egress.as_ref().and_then(|egress| egress.desk());
        let engines = engine.clone();
        let own_tools = system.own_tools.clone();
        let projects = UserProjects::new(self.projects.clone(), self.protected_roots());
        let memory = MemoryFileStore::new(user_files.default_folder.as_deref(), &self.layout, self.hardening.0.clone());
        let parts = HostParts {
            settings: settings.unwrap_or_else(|| Box::new(self.settings.clone())),
            registration: registration
                .unwrap_or_else(|| Box::new(FileRegistrationSource::new(&self.layout, engine_generation))),
            prompts,
            clock,
            ids,
            credentials: Box::new(self.credentials.clone()),
            sign_in: CredentialLook::new(self.credentials.clone()),
            tier,
            process_endpoints,
            gateway,
            secrets,
            memory: Box::new(memory),
            app_state: self.app_state.clone(),
            wiper: self.wiper.clone(),
            engine_database: self.engine_storage.database.clone(),
            web_surfaces,
            wallet_page,
            catalog_feed,
            uploads,
            egress,
            engine_generation,
            engine_control,
            approvals,
            automation_engine,
            cloud_transport,
            preview_authority: preview_authority.unwrap_or_else(|| Arc::new(LocalPreviewAuthority::new(roots.clone()))),
            packages,
            packages_source,
            preview_reader,
            preview_views,
            slides,
            connector_apps,
            drawings,
            engine,
            workspace_fs: workspace_fs.unwrap_or_else(|| Arc::new(LexicalWorkspaces)),
            workspace_disk: workspace_disk.unwrap_or_else(|| system_disk(&self.layout)),
            user_files,
            system,
            pty,
            account_link,
            runtimes,
            diagnostics,
            crew,
            start,
            runtime_snapshot: self.runtime_snapshot.clone(),
            custom_providers: self.custom_providers.clone(),
            policy: self.policy.clone(),
            projects: projects.clone(),
            automations: Box::new(self.automations.clone()),
            approval_journal: self.approval_journal.clone(),
            protected: Arc::new(self.protected_roots()),
            roots,
            cloud_state: Arc::new(self.cloud_state.clone()),
            unsent_texts: self.unsent_texts.clone(),
            unsaved_files: self.unsaved_files.clone(),
        };
        let host = DesktopHost::assemble(parts, config);
        // Before any chat is read: whose a call was is decided when it is first heard of.
        host.set_trusted_tool_bindings(own_tools);
        host.connect_capability_editor(self.capability_service());
        if let Some(engines) = engines {
            engines.open_projects(projects);
            let answers = host.sidecar_answers();
            // Weakly: what runs the connectors holds the engines.
            let launcher = customization.as_ref().and_then(|services| services.launcher.as_ref()).map(Arc::downgrade);
            if let Some(launcher) = launcher {
                let answers = answers.clone();
                engines.prepare_folders_with(move |folder| {
                    let Some(launcher) = launcher.upgrade() else { return };
                    launcher.prepare_with(folder, &|| answers.connectors_on());
                });
            }
            engines.answer_with(answers);
        }
        if let Some(desk) = egress_desk {
            host.serve_egress(desk);
        }
        if let Some(services) = customization {
            // Refused only by a lane that is full, and no lane of a new host is.
            host.connect_customization(services).ok();
        }
        host
    }
}

/// Something that must forget the previous account when the account epoch advances.
pub trait AccountEpochSink: Send + Sync {
    /// Ends whatever belongs to an earlier epoch than `epoch`, which is `owner`'s. Called on the thread
    /// that draws: it only changes what is in memory.
    fn account_epoch_changed(&self, epoch: AccountEpoch, owner: WalletOwner) -> EpochWipeReport;
    /// Removes what ended epochs left on the disk, those of earlier runs included. Never called from a
    /// frame.
    fn wipe_ended_epochs(&self) -> EpochWipeReport;
}

impl<B: NativeWebViewBackend> AccountEpochSink for ManagedWebSurfaceCarrier<B> {
    fn account_epoch_changed(&self, epoch: AccountEpoch, owner: WalletOwner) -> EpochWipeReport {
        self.begin_account_epoch(epoch, owner)
    }

    fn wipe_ended_epochs(&self) -> EpochWipeReport {
        self.wipe_ended_wallets()
    }
}

/// Shows the pages of the signed-in account's website in the window there is for them, the wallet above all.
pub trait WalletPagePort: Send + Sync {
    /// `window` asks for one, and waits until it closes. The website is asked first.
    fn await_wallet_page(&self, _window: WindowId) {}
    /// Whether `window` still waits for it. Without one that does there is nothing to open.
    fn is_awaited_in(&self, _window: WindowId) -> bool {
        true
    }
    /// Opens it for `window`, if that still waits for it. Never called from a frame.
    fn open_wallet_page(&self, window: WindowId) -> Result<(), GatewayError>;
    /// Draws the page of `window` in `place`, or nowhere while the window shows no place for it. Called on
    /// the thread that draws. Returns whether a page of it was loaded since: the account may have changed
    /// there.
    fn draw_in(&self, _window: WindowId, _place: Option<(&dyn ViewContainer, SurfaceBounds)>) -> bool {
        false
    }
    /// Whether the page `window` was to show could not be loaded, and no other was since. Said once.
    fn take_failure_in(&self, _window: WindowId) -> bool {
        false
    }
    /// What the page of `window` is called, if that is new.
    fn take_title_in(&self, _window: WindowId) -> Option<String> {
        None
    }
    /// Closes the page of `window`, if it has one.
    fn close_wallet_page(&self, _window: WindowId) {}
}

impl WalletPagePort for PlatformAccountGateway {
    fn open_wallet_page(&self, _window: WindowId) -> Result<(), GatewayError> {
        Self::open_wallet_page(self)
    }
}

/// When a host restores what the data root holds: the models of the last run and the custom
/// endpoints, the stored sign-in, the extensions ledger, the automations and the pending cloud runs
/// (ADR-059, L0 to L2). The settings document is read before the first window either way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StartOrder {
    /// Before the first window, on the calling thread.
    #[default]
    BeforeFirstFrame,
    /// On the background lanes once the first frame is drawn. The first frame waits for none of it.
    AfterFirstFrame,
}

/// What a desktop host takes from outside its data root: time, identities, the engine and the
/// network. Everything a host stores comes from its [`Composition`].
pub struct HostEnvironment {
    pub clock: Arc<dyn ClockPort>,
    pub ids: Arc<dyn IdMintPort>,
    pub engine_generation: EngineGeneration,
    /// The engine prompt transport; `None` until an engine is connected, so sends report that
    /// nothing was sent instead of pretending.
    pub prompts: Option<Arc<dyn codepuppy_session::Ports>>,
    /// The browser and token endpoint of the sign-in. Without the network connection a sign-in
    /// is refused by name, while a stored sign-in, the discovery and every local store still work.
    pub gateway: Arc<dyn AccountGateway>,
    pub secrets: Arc<dyn SecretSource>,
    pub process_endpoints: ProcessEndpointOverrides,
    pub tier: EnvironmentTier,
    /// The web surface carrier whose wallet sessions belong to one account epoch.
    pub web_surfaces: Option<Arc<dyn AccountEpochSink>>,
    /// Shows the wallet; `None` says that it is not available.
    pub wallet_page: Option<Arc<dyn WalletPagePort>>,
    /// Where the platform's model catalog comes from; `None` leaves the one of the last run.
    pub catalog_feed: Option<Arc<dyn CatalogFeedPort>>,
    /// The files being uploaded, where the cloud transport looks for them.
    pub uploads: Arc<UploadShelf>,
    /// The engines' egress proxies, fenced by account epoch and engine generation.
    pub egress: Option<Arc<EngineEgress>>,
    /// Registration facts standing in for this data root's engine models file (an engine replay);
    /// `None` reads the file.
    pub registration: Option<Box<dyn RegistrationSource>>,
    /// A settings store standing in for this data root's settings file (an in-memory document or
    /// an injected storage fault); `None` uses the file.
    pub settings: Option<Box<dyn codepuppy_settings::Ports>>,
    /// The engine controls a session needs besides sending (stop, steer, withdraw a queued
    /// follow-up, transcripts); `None` until an engine is connected, so they are refused by name.
    pub engine_control: Option<Arc<dyn EngineControlPort>>,
    /// The engine's approval replies; `None` refuses every decision before anything is saved.
    pub approvals: Option<Arc<dyn ApprovalReplyPort>>,
    /// The engine side of automation runs; `None` refuses a run by name.
    pub automation_engine: Option<Arc<dyn codepuppy_automation::AutomationEnginePort>>,
    /// The direct cloud transport; `None` refuses a dispatch by name and leaves pending runs as
    /// they are.
    pub cloud_transport: Option<Arc<dyn codepuppy_cloud::CloudTransportPort>>,
    /// Who may read a preview resource now; `None` is the host's own authority over the files of its
    /// open workspaces.
    pub preview_authority: Option<Arc<dyn codepuppy_preview::Ports>>,
    /// The engine behind the engine ports above when it starts on demand; `None` when they reach an
    /// engine that is always there.
    pub engine: Option<Arc<LazyEngine>>,
    /// How a chosen directory becomes a workspace; `None` takes its spelling as it is.
    pub workspace_fs: Option<Arc<dyn WorkspaceFsPorts>>,
    /// The files and the git of the open folders; `None` uses those of this computer.
    pub workspace_disk: Option<FolderDisk>,
    /// What opens the user's files and where they work without a project; nothing unless given.
    pub user_files: UserFiles,
    /// The release that runs, and what the application does for itself; nothing of it unless given.
    pub system: SystemPorts,
    /// What runs terminals; `None` leaves every terminal not running.
    pub pty: Option<Arc<dyn PtySupervisor>>,
    /// What the Customization Center needs from outside this process; `None` refuses what needs it
    /// by name.
    pub customization: Option<CustomizationServices>,
    /// Reads the bytes of what the preview authority granted; `None` reads the host's own workspace
    /// files and leaves the grants of an injected authority to its adapter.
    pub preview_reader: Option<Arc<dyn PreviewReadPort>>,
    /// The native views of the preview panes; `None` opens none.
    pub preview_views: Option<Arc<dyn PreviewViewsPort>>,
    /// Has an office program draw the slides they show; `None` leaves them as the views lay them out.
    pub slides: Option<Arc<dyn SlidesPort>>,
    /// The tasks of connectors, and the views they have for results; `None` shows neither.
    pub connector_apps: Option<Arc<dyn ConnectorAppsPort>>,
    /// Has the formulas and diagrams of answers drawn and their pictures loaded; `None` leaves what is written.
    pub drawings: Option<Arc<DrawingDesk>>,
    /// Where the network adapters ask the account domain, bound when the host is assembled.
    pub account_link: Option<Arc<AccountLink>>,
    /// The large parts of the application that are fetched; `None` where nothing fetches them.
    pub runtimes: Option<Arc<dyn RuntimesPort>>,
    pub diagnostics: Arc<RuntimeDiagnostics>,
    /// Does what the adapters above wait with for somebody outside. The host ends it.
    pub crew: Crew,
    pub start: StartOrder,
}

impl HostEnvironment {
    /// The environment of this build: the system clock and random source, no engine and no
    /// sign-in network connection yet. Process endpoint pins come from `read_variable`.
    pub fn system(read_variable: impl Fn(&str) -> Option<String>) -> HostEnvironment {
        let clock: Arc<dyn ClockPort> =
            Arc::new(SystemClock::new().on_a_wall(codepuppy_ui::system::local_offset_seconds));
        HostEnvironment {
            clock: Arc::clone(&clock),
            ids: Arc::new(boot_id_mint(clock.as_ref())),
            engine_generation: EngineGeneration::new(1),
            prompts: None,
            gateway: Arc::new(UnavailableAccountGateway),
            secrets: Arc::new(OsSecretSource),
            process_endpoints: process_endpoints(read_variable),
            tier: EnvironmentTier::Prod,
            web_surfaces: None,
            wallet_page: None,
            catalog_feed: None,
            uploads: Arc::default(),
            egress: None,
            registration: None,
            settings: None,
            engine_control: None,
            approvals: None,
            automation_engine: None,
            cloud_transport: None,
            preview_authority: None,
            engine: None,
            workspace_fs: None,
            workspace_disk: None,
            user_files: UserFiles::default(),
            system: SystemPorts::default(),
            pty: None,
            customization: None,
            preview_reader: None,
            preview_views: None,
            slides: None,
            connector_apps: None,
            drawings: None,
            account_link: None,
            runtimes: None,
            diagnostics: Arc::new(RuntimeDiagnostics::default()),
            crew: host_crew(),
            start: StartOrder::BeforeFirstFrame,
        }
    }

    /// The locked endpoint registry of this build.
    pub fn registry() -> Option<EnvironmentsV1> {
        EnvironmentsV1::locked().ok()
    }
}

/// The one that works beside the lanes of a host.
fn host_crew() -> Crew {
    Crew::new("codepuppy-beside", DEFAULT_CAPACITY)
}

/// Ids unique across restarts: seeded with the boot time and a random nonce, so an id minted in
/// this run never equals one an earlier run journaled.
fn boot_id_mint(clock: &dyn ClockPort) -> TimestampedIdMint {
    let mut nonce = [0_u8; 8];
    let seeded = OsSecretSource.fill(&mut nonce).is_ok();
    let millis = clock.now_utc().epoch_millis();
    let nonce =
        if seeded { u64::from_le_bytes(nonce) } else { millis.unsigned_abs().rotate_left(17) ^ 0x9e37_79b9_7f4a_7c15 };
    TimestampedIdMint::new(millis, nonce)
}

/// Everything one host is assembled from; only [`Composition::desktop_host`] fills it.
pub(crate) struct HostParts {
    pub settings: Box<dyn codepuppy_settings::Ports>,
    pub registration: Box<dyn RegistrationSource>,
    pub prompts: Option<Arc<dyn codepuppy_session::Ports>>,
    pub clock: Arc<dyn ClockPort>,
    pub ids: Arc<dyn IdMintPort>,
    pub credentials: Box<dyn codepuppy_account::Ports>,
    /// The looks at the same files, the first of them before or after the first frame.
    pub sign_in: CredentialLook,
    pub tier: EnvironmentTier,
    pub process_endpoints: ProcessEndpointOverrides,
    pub gateway: Arc<dyn AccountGateway>,
    pub secrets: Arc<dyn SecretSource>,
    pub memory: Box<dyn MemoryPorts>,
    pub app_state: AppStateFileStore,
    pub wiper: DataRootWiper,
    /// What engines keep, once one ran on the data root.
    pub engine_database: PathBuf,
    pub web_surfaces: Option<Arc<dyn AccountEpochSink>>,
    pub wallet_page: Option<Arc<dyn WalletPagePort>>,
    pub catalog_feed: Option<Arc<dyn CatalogFeedPort>>,
    pub uploads: Arc<UploadShelf>,
    pub egress: Option<Arc<EngineEgress>>,
    pub engine_generation: EngineGeneration,
    pub engine_control: Option<Arc<dyn EngineControlPort>>,
    pub approvals: Option<Arc<dyn ApprovalReplyPort>>,
    pub automation_engine: Option<Arc<dyn codepuppy_automation::AutomationEnginePort>>,
    pub cloud_transport: Option<Arc<dyn codepuppy_cloud::CloudTransportPort>>,
    pub preview_authority: Arc<dyn codepuppy_preview::Ports>,
    /// The extensions ledger as it opened; a ledger that cannot be opened is reported, never
    /// replaced by an empty one.
    pub packages: PackagesLedger,
    /// Opens the extensions ledger of this data root again (after a data clear emptied it).
    pub packages_source: PackagesLedgerSource,
    /// Reads the bytes of an authorised workspace file; `None` leaves them to the authority's adapter.
    pub preview_reader: Option<Arc<dyn PreviewReadPort>>,
    pub preview_views: Option<Arc<dyn PreviewViewsPort>>,
    pub slides: Option<Arc<dyn SlidesPort>>,
    pub connector_apps: Option<Arc<dyn ConnectorAppsPort>>,
    pub drawings: Option<Arc<DrawingDesk>>,
    pub engine: Option<Arc<LazyEngine>>,
    pub workspace_fs: Arc<dyn WorkspaceFsPorts>,
    pub workspace_disk: FolderDisk,
    pub user_files: UserFiles,
    pub system: SystemPorts,
    pub pty: Option<Arc<dyn PtySupervisor>>,
    pub account_link: Option<Arc<AccountLink>>,
    pub runtimes: Option<Arc<dyn RuntimesPort>>,
    pub diagnostics: Arc<RuntimeDiagnostics>,
    pub crew: Crew,
    pub start: StartOrder,
    pub runtime_snapshot: ExtensionRuntimeSnapshotStore,
    pub custom_providers: CustomProvidersFileStore,
    pub policy: PolicyJsonStores,
    pub projects: UserProjects,
    pub automations: Box<dyn codepuppy_automation::AutomationStoragePort>,
    pub cloud_state: Arc<dyn codepuppy_cloud::CloudStoragePorts>,
    pub unsent_texts: UnsentTextsFileStore,
    pub unsaved_files: UnsavedFilesStore,
    /// The write-ahead record of approval decisions whose reply is unconfirmed.
    pub approval_journal: ApprovalDecisionJournalStore,
    /// Names the locations no directory-write approval may reach: the data root itself.
    pub protected: Arc<dyn Fn() -> ProtectedRoots + Send + Sync>,
    /// The open workspaces, shared with the local preview authority.
    pub roots: WorkspaceRoots,
}

/// The extensions ledger of a data root: the one that exists (if any) and how the first change
/// creates it.
pub struct PackagesLedger {
    pub existing: Result<Option<PackagesDb>, PackagesDbError>,
    pub create: Box<dyn Fn() -> Result<PackagesDb, PackagesDbError> + Send>,
}

/// Where the extensions ledger of a data root opens from.
#[derive(Clone, Debug)]
pub struct PackagesLedgerSource {
    layout: ResolvedDataLayout,
    hardening: Hardening,
    sealer: Sealer,
}

impl PackagesLedgerSource {
    /// The ledger as it is on disk now: the existing one opened (and recovered later), or none yet,
    /// with how the first change creates it.
    pub fn open(&self) -> PackagesLedger {
        let layout = self.layout.clone();
        let hardening = Arc::clone(&self.hardening.0);
        let sealer = Arc::clone(&self.sealer.0);
        PackagesLedger {
            existing: PackagesDb::open_existing_with_sealer(
                &self.layout,
                Arc::clone(&self.hardening.0),
                Arc::clone(&self.sealer.0),
            ),
            create: Box::new(move || {
                PackagesDb::open_with_sealer(&layout, Arc::clone(&hardening), Arc::clone(&sealer))
            }),
        }
    }

    /// What a data clear holds while the data root is emptied, so no connection to the old ledger stays
    /// open. Whether there is one is not known until [`Self::open`] looks again.
    pub fn closed(&self) -> PackagesLedger {
        PackagesLedger { existing: Err(PackagesDbError::Busy), ..self.unopened() }
    }

    /// A ledger that opens nothing now; its first change would create one.
    pub fn unopened(&self) -> PackagesLedger {
        let layout = self.layout.clone();
        let hardening = Arc::clone(&self.hardening.0);
        let sealer = Arc::clone(&self.sealer.0);
        PackagesLedger {
            existing: Ok(None),
            create: Box::new(move || {
                PackagesDb::open_with_sealer(&layout, Arc::clone(&hardening), Arc::clone(&sealer))
            }),
        }
    }
}

impl std::fmt::Debug for PackagesLedger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PackagesLedger")
            .field("existing", &self.existing.as_ref().map(Option::is_some))
            .finish_non_exhaustive()
    }
}

/// Without a preview authority nothing is authorised: a preview shows that it is blocked.
#[derive(Clone, Copy, Debug, Default)]
pub struct DenyPreviews;

impl codepuppy_preview::Ports for DenyPreviews {
    fn authorise(
        &self,
        _resource: &codepuppy_contracts::entities::PreviewResourceRef,
        _fence: &codepuppy_contracts::primitives::EpochFence,
    ) -> Result<codepuppy_preview::AuthorisedResource, codepuppy_preview::DomainError> {
        Err(codepuppy_preview::DomainError::NotAuthorised)
    }
}

/// Facts the host starts with that no domain publishes yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostConfig {
    /// The workspace every new window opens its chat in until a link opens another; `None` when
    /// no project was chosen. The data root is the application's own storage and never a
    /// workspace: without a choice a window starts with no chat and says so.
    pub workspace: Option<CanonicalDirectory>,
    /// Account facts of the current epoch, as the account domain will publish them.
    pub account: AccountFacts,
    pub catalog: CatalogFacts,
    /// The language while the user picked none.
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
