//! Platform adapter: the only crate allowed OS-conditional compilation and `std::os` (E5).
//! It performs operating-system mechanics and never decides product rules or retries.
#![deny(unsafe_code)]

use std::path::PathBuf;

use codepuppy_contracts::entities::AccountEpoch;

pub mod addon_runners;
pub mod applications;
pub mod assets;
pub mod clock;
pub mod credentials;
pub mod crypto;
pub mod data_root;
pub mod disk_image;
pub mod docker;
pub mod drawings;
mod ed25519;
pub mod fence;
pub mod filesystem;
pub mod foreign_sources;
pub mod fs_identity;
pub mod hardening;
pub mod line_server;
pub mod login_shell;
pub mod media_drawer;
pub mod network;
pub mod own_files;
pub mod package_managers;
pub mod packaging;
pub mod page_files;
pub mod plugin_code;
pub mod plugin_sources;
pub mod preview_read;
pub mod process;
pub mod programs;
pub mod proxy;
pub mod pty;
pub mod redaction;
pub mod release_manifest;
pub mod repository;
pub mod rpc_child;
pub mod running_programs;
pub mod signature;
pub mod single_instance;
mod subprocess;
pub mod system;
pub mod wake;
pub mod web_surface;

pub use clock::SystemClock;
pub use credentials::{
    InMemoryMasterKeyStore, KeyStoreLabel, LabelError, MASTER_KEY_BYTES, MasterKey, MasterKeyStore, OsMasterKeyStore,
    PlatformCredentialSealer,
};
pub use crypto::{OsSecretSource, SecretSource};
pub use data_root::{
    ELECTRON_DATA_DIRS, PlatformError, RootPreparationError, UserFolders, default_data_root, native_data_dir,
    prepare_channel_root, updates_dir, user_folders, user_home,
};
pub use drawings::{DrawingDesk, DrawingPagePort};
pub use ed25519::Ed25519Verifier;
pub use fence::{
    CompiledSeatbeltProfile, FenceCompileError, FencePolicySpec, FenceTarget, SeatbeltCommand, WindowsFenceInput,
    WindowsFenceSpec, WorkspaceCarveOuts, build_windows_fence, compile_seatbelt_profile,
};
pub use filesystem::{
    DEFAULT_PREVIEW_CHUNK_BYTES, PlacesSought, PlatformFolderGit, PlatformWorkspaceFs, find_place, make_directory,
    own_folder, plan_directory, planned_path, restat_directory, restat_within,
};
pub use foreign_sources::ForeignSourceEnv;
pub use fs_identity::{
    ContainedFile, ContainmentError, DirectoryIdentity, contained_file, digest_contained_file, directory_identity,
    resolve_contained_file,
};
pub use hardening::{
    exchange, make_executable, owner_only_effective, restrict_directory_to_owner, restrict_file_to_owner,
    sync_directory, windows_owner_only_acl_args,
};
pub use login_shell::{LoginShell, ShellExports, user_variable};
pub use network::{
    BrowserError, BrowserOpener, CatalogFetchError, CloudCredentialPort, CloudEndpoint, CloudPath, CloudRouteTable,
    CurlFileFetcher, CurlHttpsClient, EndpointSource, FileFetch, FileFetchFailure, FileFetchPort, HttpExchangePort,
    HttpRequest, HttpResponse, HttpUrl, HttpVerb, LoopbackHttpClient, ModelApi, PictureFilePort,
    PlatformAccountGateway, PlatformCloudTransport, PlatformModelCatalog, ProbeFailure, ProbeTarget, ReconcileEndpoint,
    RequestError, ServiceProbe, SignInClient, SystemBrowserOpener, SystemHttpClient, TransportFailure,
    UploadSourcePort, WebPictures, picture_name, user_proxy,
};
pub use package_managers::{
    EnginePackageManagers, HomebrewInstallation, PackageLease, PackageManagerSetup, PackageManagers, PackageStop,
    PlannedCommand, PlannedKind,
};
pub use packaging::{
    LauncherDescriptorError, PackedPrograms, WINDOWS_LAUNCHER_DESCRIPTOR, WindowsLauncherDescriptor, bundle_identifier,
    installed_program, own_executable, packaged_resources,
};
pub use page_files::PageRequestFiles;
pub use preview_read::PlatformPreviewReader;
pub use process::{
    EndState, ExitCode, ManagedChild, ProcessSpec, ProcessSupervisor, ReleaseOutcome, StopOutcome, SuperviseError,
    SupervisedId,
};
pub use proxy::{
    EgressDecision, EgressDecisionPort, EgressOutcome, EgressProxyHost, EgressTarget, GateRefusal, GateVerdict,
    LoopbackEndpoint, PluginMcpConnector, ProxyFence, parse_request_head,
};
pub use pty::{PtyError, PtyOutputChunk, PtySessionHandle, PtySessionSpec, PtySize, PtySupervisor};
pub use release_manifest::{
    ManifestSignatureVerifier, ReleaseManifestV1, ReleaseTrustRootV1, ReleaseVerifyError, verify_release_manifest,
};
pub use repository::{Unanswered, VersionControl};
pub use signature::{CatalogSignatureVerifier, ED25519_PUBLIC_KEY_BYTES, ED25519_SIGNATURE_BYTES, ed25519_spki_der};
pub use single_instance::{
    ArrivedLaunch, HandedLaunch, InstanceClaim, LaunchReceipt, PendingLaunch, RootOwnership, RunningInstance,
    claim_instance, claim_root,
};
pub use wake::{DEFAULT_WAKE_THRESHOLD, WakeDetector};
pub use web_surface::{
    ManagedWebSurfaceCarrier, NativeWebViewBackend, PlatformWebSurfaceBackend, PreviewDocumentSource, SurfacePolicy,
    SurfaceSpec, WalletOwner, WebOrigin, WebSurfaceCarrier, WebSurfaceError, WebSurfaceHandle, WebSurfaceRequest,
};

/// Operating system the binary was built for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HostTarget {
    MacOs,
    Windows,
    Linux,
    Other,
}

/// The target of this build.
pub const fn host_target() -> HostTarget {
    if cfg!(target_os = "macos") {
        HostTarget::MacOs
    } else if cfg!(target_os = "windows") {
        HostTarget::Windows
    } else if cfg!(target_os = "linux") {
        HostTarget::Linux
    } else {
        HostTarget::Other
    }
}

/// Platform services the composition root hands to adapters and bindings.
pub trait PlatformPorts: Send + Sync {
    fn host_target(&self) -> HostTarget;
    fn web_surfaces(&self) -> &dyn WebSurfaceCarrier;
}

/// Platform services of this build over one channel data root.
#[derive(Debug)]
pub struct SystemPlatform {
    web: ManagedWebSurfaceCarrier<PlatformWebSurfaceBackend>,
}

impl SystemPlatform {
    /// Web surfaces that keep their storage below `partitions` and serve `wallet` to the account of
    /// `epoch`. Creates nothing before a surface is opened.
    pub fn new(partitions: PathBuf, wallet: Option<WebOrigin>, epoch: AccountEpoch) -> Self {
        Self { web: ManagedWebSurfaceCarrier::new(PlatformWebSurfaceBackend::new(partitions), wallet, epoch) }
    }
}

impl PlatformPorts for SystemPlatform {
    fn host_target(&self) -> HostTarget {
        host_target()
    }

    fn web_surfaces(&self) -> &dyn WebSurfaceCarrier {
        &self.web
    }
}
