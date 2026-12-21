//! CodePuppy native desktop composition root (design §6.1). It constructs adapters, builds the
//! domain services once per channel data root, registers features, forwards page actions to
//! their owning domain and releases resources. It makes no business decision itself.
#![forbid(unsafe_code)]

pub mod composition;
pub mod shell;

/// Per-feature read-only projections and action forwarding.
pub mod bindings {
    pub mod account;
    pub mod models;
    pub mod settings;
    pub mod settings_writer;
    pub mod status;
    pub mod workspace;
}

use std::path::{Path, PathBuf};
use std::sync::Arc;

use codepuppy_contracts::entities::{AccountEpoch, CanonicalDirectory, EngineGeneration, IdError, WorkspaceId};
use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
use codepuppy_contracts::ports::SequentialIdMint;
use codepuppy_models::{AccountFacts, CatalogFacts};
use codepuppy_platform::SystemClock;
use codepuppy_ui::Locale;
use codepuppy_ui::host::Env;

pub use bindings::account::{AccountGateway, GatewayError, UnavailableAccountGateway};
pub use composition::{
    AccountEpochSink, Composition, CompositionError, HostConfig, HostPorts, NoCredentialStorage,
    PlatformWriteHardening, SettingsPortsBox, Wave1Ports, Workspace, compose, compose_with_sealer,
};
pub use shell::{
    DesktopHost, EpochPropagation, HostError, LinkOutcome, Presented, Surface, WINDOW_SIZE, WindowShell, WindowSummary,
};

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
    #[error("{0}")]
    Arguments(#[from] ArgumentError),
}

/// A command line the desktop does not accept.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ArgumentError {
    #[error("--data-root needs an absolute directory")]
    DataRootNotAbsolute,
    #[error("--data-root needs a value")]
    DataRootMissing,
    #[error("unknown argument")]
    Unknown,
}

/// What the command line asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchOptions {
    pub mode: LaunchMode,
    /// An explicit data root replacing this build's default (`--data-root <absolute path>`).
    pub data_root: Option<PathBuf>,
}

/// Parses the arguments after the program name: `--headless-smoke` and `--data-root <path>`
/// (or `--data-root=<path>`). Anything else is refused rather than guessed.
pub fn parse_arguments(arguments: impl IntoIterator<Item = String>) -> Result<LaunchOptions, ArgumentError> {
    let mut options = LaunchOptions { mode: LaunchMode::Window, data_root: None };
    let mut arguments = arguments.into_iter();
    while let Some(argument) = arguments.next() {
        let value = match argument.as_str() {
            "--headless-smoke" => {
                options.mode = LaunchMode::HeadlessSmoke;
                continue;
            }
            "--data-root" => arguments.next().ok_or(ArgumentError::DataRootMissing)?,
            other => match other.strip_prefix("--data-root=") {
                Some(value) => value.to_owned(),
                None => return Err(ArgumentError::Unknown),
            },
        };
        let path = PathBuf::from(value);
        if !path.is_absolute() {
            return Err(ArgumentError::DataRootNotAbsolute);
        }
        options.data_root = Some(path);
    }
    Ok(options)
}

/// Resolves the data root of this build and composes the adapters. Nothing is written.
pub fn run() -> Result<Composition, CompositionError> {
    run_at(None)
}

/// Composes this build's channel at `data_root`, or at the platform default when absent.
pub fn run_at(data_root: Option<&Path>) -> Result<Composition, CompositionError> {
    let layout = match data_root {
        Some(root) => DataRootLayout { channel: BUILD_CHANNEL, root: DataRoot::new(root.to_path_buf())? },
        None => codepuppy_platform::default_data_root(BUILD_CHANNEL)?,
    };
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
pub fn launch(options: &LaunchOptions) -> Result<(), LaunchError> {
    let composition = run_at(options.data_root.as_deref())?;
    let host = desktop_host(&composition)?;
    let window = host.open_window(Surface::Models);
    match options.mode {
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn parse(arguments: &[&str]) -> Result<LaunchOptions, ArgumentError> {
        parse_arguments(arguments.iter().map(|argument| (*argument).to_owned()))
    }

    #[test]
    fn the_command_line_selects_the_mode_and_an_absolute_data_root() {
        let root = std::env::temp_dir().join("cp-args-root");
        let text = root.to_string_lossy().into_owned();
        assert_eq!(parse(&[]), Ok(LaunchOptions { mode: LaunchMode::Window, data_root: None }));
        let options = parse(&["--headless-smoke", "--data-root", &text]).unwrap();
        assert_eq!(options, LaunchOptions { mode: LaunchMode::HeadlessSmoke, data_root: Some(root.clone()) });
        let joined = format!("--data-root={text}");
        assert_eq!(parse(&[&joined]).unwrap().data_root, Some(root));
        assert_eq!(parse(&["--data-root", "relative/dir"]), Err(ArgumentError::DataRootNotAbsolute));
        assert_eq!(parse(&["--data-root"]), Err(ArgumentError::DataRootMissing));
        assert_eq!(parse(&["--surprise"]), Err(ArgumentError::Unknown));
    }
}
