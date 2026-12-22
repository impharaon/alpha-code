//! CodePuppy native desktop composition root (design §6.1). It constructs adapters, builds the
//! domain services once per channel data root, registers features, forwards page actions to
//! their owning domain and releases resources. It makes no business decision itself.
#![forbid(unsafe_code)]

pub mod commands;
pub mod composition;
pub mod navigation;
pub mod runtime;
pub mod shell;

/// Per-feature read-only projections and action forwarding.
pub mod bindings {
    pub mod account;
    pub mod automation;
    pub mod conversation;
    pub mod customization;
    pub mod host_worker;
    pub mod local;
    pub mod memory_worker;
    pub mod models;
    pub mod settings;
    pub mod settings_writer;
    pub mod status;
    pub mod workspace;
}

use std::path::{Path, PathBuf};

use codepuppy_contracts::entities::{AccountEpoch, CanonicalDirectory, IdError, WindowId};
use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
use codepuppy_models::{AccountFacts, CatalogFacts};
use codepuppy_ui::Locale;
use codepuppy_ui::host::Env;
use feature_settings::SettingsSectionTab;

pub use bindings::account::{AccountGateway, GatewayError, UnavailableAccountGateway};
pub use composition::{
    AccountEpochSink, Composition, CompositionError, HostConfig, HostEnvironment, PlatformWriteHardening,
    SettingsPortsBox, compose, compose_with_sealer,
};
pub use navigation::Surface;
pub use shell::{
    ChatSlot, CustomListState, DesktopHost, EpochPropagation, HostError, LinkOutcome, Presented, WINDOW_SIZE,
    WindowShell, WindowSummary,
};

/// Channel of this build.
pub const BUILD_CHANNEL: BuildChannel = BuildChannel::Dev;

/// Window title of this build.
pub const WINDOW_TITLE: &str = "Code Puppy";

/// The scheme of the links the operating system hands the desktop.
const DEEP_LINK_SCHEME: &str = "codepuppy:";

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
    /// `codepuppy://` links the operating system passed on a cold start, in order. They are
    /// handed to the host before the first frame and land when the first window is ready.
    pub deep_links: Vec<String>,
}

/// Whether `argument` is a `codepuppy://` link (the scheme compares case-insensitively).
fn is_deep_link(argument: &str) -> bool {
    argument.get(..DEEP_LINK_SCHEME.len()).is_some_and(|scheme| scheme.eq_ignore_ascii_case(DEEP_LINK_SCHEME))
}

/// Parses the arguments after the program name: `--headless-smoke`, `--data-root <path>` (or
/// `--data-root=<path>`) and `codepuppy://` links. Anything else is refused rather than guessed.
/// A link is collected as given; the host's link parser decides whether it is valid.
pub fn parse_arguments(arguments: impl IntoIterator<Item = String>) -> Result<LaunchOptions, ArgumentError> {
    let mut options = LaunchOptions { mode: LaunchMode::Window, data_root: None, deep_links: Vec::new() };
    let mut arguments = arguments.into_iter();
    while let Some(argument) = arguments.next() {
        let value = match argument.as_str() {
            "--headless-smoke" => {
                options.mode = LaunchMode::HeadlessSmoke;
                continue;
            }
            "--data-root" => arguments.next().ok_or(ArgumentError::DataRootMissing)?,
            link if is_deep_link(link) => {
                options.deep_links.push(argument);
                continue;
            }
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

/// The facts this build starts with: the data root is the chat directory until the user opens
/// another, and the account facts are the signed-out facts of the first epoch until the account
/// domain restores or publishes real ones.
pub fn launch_config(composition: &Composition) -> Result<HostConfig, LaunchError> {
    let root = composition.layout.root();
    let workspace = CanonicalDirectory::new(root.to_string_lossy().into_owned())?;
    let account = AccountFacts { epoch: AccountEpoch::new(1), logged_in: false, account_usable: false, verified: true };
    Ok(HostConfig { workspace, account, catalog: CatalogFacts::default(), locale: Locale::ZhCn })
}

/// Builds the desktop host of this build's data root, through the one composition path every
/// host takes: the data root's settings, credentials, discovery, app state and memory files and
/// its data clear, with this build's environment (no engine and no sign-in network connection
/// yet, so a send reports that nothing was sent and a sign-in is refused by name). Process
/// endpoint pins are not read in this build: the composition root has no environment reader.
pub fn desktop_host(composition: &Composition) -> Result<DesktopHost, LaunchError> {
    let config = launch_config(composition)?;
    Ok(composition.desktop_host(config, HostEnvironment::system(|_| None)))
}

/// What one headless run drew.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadlessSummary {
    pub window: WindowId,
    pub surface: Surface,
    pub settings_section: Option<SettingsSectionTab>,
    /// Command-line links the host refused (malformed, or a callback with no sign-in waiting).
    pub refused_links: usize,
    /// Elements drawn in the last frame.
    pub elements: usize,
}

impl std::fmt::Display for HeadlessSummary {
    /// One line for the smoke run's stdout, e.g.
    /// `headless-smoke surface=Settings section=Memory refused-links=0 elements=42`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let section = self.settings_section.map_or_else(|| "-".to_owned(), |section| format!("{section:?}"));
        write!(
            f,
            "headless-smoke surface={:?} section={section} refused-links={} elements={}",
            self.surface, self.refused_links, self.elements
        )
    }
}

/// Hands the command-line links to `host` before any window draws: each waits for the first
/// ready window. Returns how many were refused.
fn hand_over_links(host: &DesktopHost, links: &[String]) -> usize {
    links.iter().filter(|link| host.ingest_deep_link(link).is_err()).count()
}

/// Runs one headless frame of this build at the options' data root, with the options' links.
pub fn headless_smoke(options: &LaunchOptions) -> Result<HeadlessSummary, LaunchError> {
    let composition = run_at(options.data_root.as_deref())?;
    let host = desktop_host(&composition)?;
    let refused_links = hand_over_links(&host, &options.deep_links);
    let window = host.open_window(Surface::Models);
    let id = window.window();
    let mut runtime = window.headless(WINDOW_SIZE, Env::new(false, 2.0));
    runtime.frame(0.0);
    // What the first frame's links asked to read lands before the run reports.
    host.flush_background();
    runtime.invalidate();
    runtime.frame(0.0);
    let elements = runtime.elements().len();
    if elements == 0 {
        return Err(LaunchError::EmptyFrame);
    }
    let summary = host.window(id).map_or(Surface::Models, |summary| summary.surface);
    Ok(HeadlessSummary {
        window: id,
        surface: summary,
        settings_section: host.settings_section(id),
        refused_links,
        elements,
    })
}

/// Runs the desktop: a real window, or one headless frame for `--headless-smoke`.
pub fn launch(options: &LaunchOptions) -> Result<(), LaunchError> {
    match options.mode {
        LaunchMode::Window => {
            let composition = run_at(options.data_root.as_deref())?;
            let host = desktop_host(&composition)?;
            // A refused link changes nothing; the window still opens.
            hand_over_links(&host, &options.deep_links);
            host.open_window(Surface::Models).app(WINDOW_TITLE).run();
            Ok(())
        }
        LaunchMode::HeadlessSmoke => headless_smoke(options).map(|summary| println!("{summary}")),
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
        assert_eq!(parse(&[]), Ok(LaunchOptions { mode: LaunchMode::Window, data_root: None, deep_links: Vec::new() }));
        let options = parse(&["--headless-smoke", "--data-root", &text]).unwrap();
        assert_eq!(
            options,
            LaunchOptions { mode: LaunchMode::HeadlessSmoke, data_root: Some(root.clone()), deep_links: Vec::new() }
        );
        let joined = format!("--data-root={text}");
        assert_eq!(parse(&[&joined]).unwrap().data_root, Some(root));
        assert_eq!(parse(&["--data-root", "relative/dir"]), Err(ArgumentError::DataRootNotAbsolute));
        assert_eq!(parse(&["--data-root"]), Err(ArgumentError::DataRootMissing));
        assert_eq!(parse(&["--surprise"]), Err(ArgumentError::Unknown));
    }

    #[test]
    fn links_on_the_command_line_are_collected_in_order() {
        let options = parse(&[
            "codepuppy://chat?prompt=hi",
            "--headless-smoke",
            "CodePuppy://settings?section=memory",
            "codepuppy://chat/../etc",
        ])
        .unwrap();
        assert_eq!(options.mode, LaunchMode::HeadlessSmoke);
        assert_eq!(
            options.deep_links,
            ["codepuppy://chat?prompt=hi", "CodePuppy://settings?section=memory", "codepuppy://chat/../etc"],
            "a link is collected as given; the host's parser refuses the malformed one"
        );
        assert_eq!(parse(&["https://example.test"]), Err(ArgumentError::Unknown), "only codepuppy links");
    }
}
