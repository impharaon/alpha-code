//! Platform adapter: the only crate allowed OS-conditional compilation and `std::os` (E5).
//! It performs operating-system mechanics and never decides product rules or retries.
#![forbid(unsafe_code)]

pub mod clock;
pub mod crypto;
pub mod data_root;
pub mod fence;
pub mod fs_identity;
pub mod hardening;
pub mod proxy;
pub mod release_manifest;
pub mod web_surface;

pub use clock::SystemClock;
pub use crypto::{OsSecretSource, SecretSource};
pub use data_root::{
    ELECTRON_DATA_DIRS, PlatformError, RootPreparationError, default_data_root, native_data_dir, prepare_channel_root,
    xdg_environment,
};
pub use fence::{
    CompiledSeatbeltProfile, FenceCompileError, FencePolicySpec, FenceTarget, SeatbeltCommand, WindowsFenceInput,
    WindowsFenceSpec, WorkspaceCarveOuts, build_windows_fence, compile_seatbelt_profile,
};
pub use fs_identity::{ContainedFile, DirectoryIdentity, contained_file, directory_identity};
pub use hardening::{
    owner_only_effective, restrict_directory_to_owner, restrict_file_to_owner, sync_directory,
    windows_owner_only_acl_args,
};
pub use proxy::{
    EgressDecision, EgressDecisionPort, EgressProxyHost, EgressTarget, GateRefusal, GateVerdict, LoopbackEndpoint,
    PluginMcpConnector, ProxyFence, parse_request_head,
};
pub use release_manifest::{
    ManifestSignatureVerifier, ReleaseManifestV1, ReleaseTrustRootV1, ReleaseVerifyError, verify_release_manifest,
};
pub use web_surface::{
    ManagedWebSurfaceCarrier, NativeWebViewBackend, SurfacePolicy, SurfaceSpec, WebOrigin, WebSurfaceCarrier,
    WebSurfaceError, WebSurfaceHandle, WebSurfaceRequest,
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

/// Default platform services of this build.
#[derive(Debug, Default)]
pub struct SystemPlatform {
    web: web_surface::UnavailableWebSurfaces,
}

impl PlatformPorts for SystemPlatform {
    fn host_target(&self) -> HostTarget {
        host_target()
    }

    fn web_surfaces(&self) -> &dyn WebSurfaceCarrier {
        &self.web
    }
}
