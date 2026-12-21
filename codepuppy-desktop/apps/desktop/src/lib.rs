//! CodePuppy native desktop composition root (design §6.1). It constructs adapters, builds the
//! domain services once per channel data root, registers features, forwards page actions to
//! their owning domain and releases resources. It makes no business decision itself.
#![forbid(unsafe_code)]

pub mod composition;
pub mod shell;

/// Per-feature read-only projections and action forwarding.
pub mod bindings {
    pub mod models;
    pub mod settings;
    pub mod status;
}

use std::sync::Arc;

use codepuppy_contracts::entities::{AccountEpoch, CanonicalDirectory, EngineGeneration, IdError, WorkspaceId};
use codepuppy_contracts::layout::{BuildChannel, EngineStorageRoots};
use codepuppy_contracts::ports::SequentialIdMint;
use codepuppy_models::{AccountFacts, CatalogFacts};
use codepuppy_platform::SystemClock;
use codepuppy_ui::Locale;
use codepuppy_ui::host::Env;

pub use composition::{
    Composition, CompositionError, HostConfig, HostPorts, PlatformWriteHardening, SettingsPortsBox, Workspace, compose,
};
pub use shell::{DesktopHost, HostError, Presented, Surface, WINDOW_SIZE, WindowShell, WindowSummary};

/// Channel of this build.
pub const BUILD_CHANNEL: BuildChannel = BuildChannel::Dev;

/// Window title of this build.
pub const WINDOW_TITLE: &str = "Code Puppy";

/// How the process runs its window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchMode {
    /// A real window and event loop.
    Window,
    /// One headless frame, then exit; no operating-system window is created.
    HeadlessSmoke,
}

#[derive(Debug, thiserror::Error)]
pub enum LaunchError {
    #[error(transparent)]
    Composition(#[from] CompositionError),
    #[error("the data root is not a usable workspace directory: {0}")]
    Workspace(#[from] IdError),
    #[error("the headless frame drew no element")]
    EmptyFrame,
}

/// Resolves the data root of this build and composes the adapters. Nothing is written.
pub fn run() -> Result<Composition, CompositionError> {
    let layout = codepuppy_platform::default_data_root(BUILD_CHANNEL)?;
    compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot)
}

/// Builds the desktop host of this build's data root.
///
/// No engine is connected in this slice, so the prompt transport is absent and a send reports
/// that nothing was sent; the account facts are the signed-out facts of the first epoch until
/// the account domain publishes real ones; the workspace is the data root until the workspace
/// domain opens one.
pub fn desktop_host(composition: &Composition) -> Result<DesktopHost, LaunchError> {
    let root = composition.layout.root();
    let workspace = Workspace {
        id: WorkspaceId::new("default")?,
        directory: CanonicalDirectory::new(root.to_string_lossy().into_owned())?,
    };
    let account = AccountFacts { epoch: AccountEpoch::new(1), logged_in: false, account_usable: false, verified: true };
    let config = HostConfig { workspace, account, catalog: CatalogFacts::default(), locale: Locale::ZhCn };
    let ports = composition.host_ports(
        EngineGeneration::new(1),
        Arc::new(SystemClock::new()),
        Arc::new(SequentialIdMint::default()),
        None,
    );
    Ok(DesktopHost::new(ports, config))
}

/// Runs the desktop: a real window, or one headless frame for `--headless-smoke`.
pub fn launch(mode: LaunchMode) -> Result<(), LaunchError> {
    let composition = run()?;
    let host = desktop_host(&composition)?;
    let window = host.open_window(Surface::Models);
    match mode {
        LaunchMode::Window => {
            window.app(WINDOW_TITLE).run();
            Ok(())
        }
        LaunchMode::HeadlessSmoke => {
            let mut runtime = window.headless(WINDOW_SIZE, Env::new(false, 2.0));
            runtime.frame(0.0);
            if runtime.elements().is_empty() {
                return Err(LaunchError::EmptyFrame);
            }
            Ok(())
        }
    }
}
