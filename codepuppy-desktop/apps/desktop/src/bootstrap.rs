//! Bootstrap: the channel of this build, its data root, the command line and the start facts.
//! The data root is the application's own storage (`U/`); it is never offered as a project. A
//! workspace comes only from an explicit choice: `--workspace <absolute dir>`, a `codepuppy://chat`
//! link or a later choice in a window.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use codepuppy_contracts::entities::{AccountEpoch, CanonicalDirectory, IdError, WindowId};
use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
use codepuppy_models::{AccountFacts, CatalogFacts};
use codepuppy_platform::ProcessSpec;
use codepuppy_ui::Locale;
use codepuppy_ui::host::Env;
use feature_settings::SettingsSectionTab;

use crate::application::DesktopHost;
use crate::composition::engine::{
    CommandEngineActivator, EngineActivatorPort, EngineChild, EngineInstanceId, EngineLauncher, EngineRuntimePorts,
    EngineStart,
};
use crate::composition::production::HostSeams;
use crate::composition::profiles::{CompositionProfile, compose_for_profile};
use crate::composition::{Composition, CompositionError, HostConfig, HostEnvironment, compose};
use crate::navigation::Surface;
use crate::runtime::StartFailure;
use crate::windows::WINDOW_SIZE;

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
    #[error("the --workspace directory is not a canonical absolute directory: {0}")]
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
    #[error("--workspace needs an absolute directory")]
    WorkspaceNotAbsolute,
    #[error("--workspace needs a value")]
    WorkspaceMissing,
    #[error("unknown argument")]
    Unknown,
}

/// What the command line asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchOptions {
    pub mode: LaunchMode,
    /// An explicit data root replacing this build's default (`--data-root <absolute path>`).
    pub data_root: Option<PathBuf>,
    /// The project every new window composes in (`--workspace <absolute path>`); without it no
    /// project is chosen and the windows start with none.
    pub workspace: Option<PathBuf>,
    /// `codepuppy://` links the operating system passed on a cold start, in order. They are
    /// handed to the host before the first frame and land when the first window is ready.
    pub deep_links: Vec<String>,
}

/// Whether `argument` is a `codepuppy://` link (the scheme compares case-insensitively).
fn is_deep_link(argument: &str) -> bool {
    argument.get(..DEEP_LINK_SCHEME.len()).is_some_and(|scheme| scheme.eq_ignore_ascii_case(DEEP_LINK_SCHEME))
}

/// A path flag's value: `--flag <value>` or `--flag=<value>`.
enum PathFlag {
    DataRoot,
    Workspace,
}

impl PathFlag {
    const fn missing(&self) -> ArgumentError {
        match self {
            Self::DataRoot => ArgumentError::DataRootMissing,
            Self::Workspace => ArgumentError::WorkspaceMissing,
        }
    }

    const fn not_absolute(&self) -> ArgumentError {
        match self {
            Self::DataRoot => ArgumentError::DataRootNotAbsolute,
            Self::Workspace => ArgumentError::WorkspaceNotAbsolute,
        }
    }
}

/// Parses the arguments after the program name: `--headless-smoke`, `--data-root <path>` (or
/// `--data-root=<path>`), `--workspace <path>` (or `--workspace=<path>`) and `codepuppy://` links.
/// Anything else is refused rather than guessed. A link is collected as given; the host's link
/// parser decides whether it is valid.
pub fn parse_arguments(arguments: impl IntoIterator<Item = String>) -> Result<LaunchOptions, ArgumentError> {
    let mut options =
        LaunchOptions { mode: LaunchMode::Window, data_root: None, workspace: None, deep_links: Vec::new() };
    let mut arguments = arguments.into_iter();
    while let Some(argument) = arguments.next() {
        let (flag, value) = match argument.as_str() {
            "--headless-smoke" => {
                options.mode = LaunchMode::HeadlessSmoke;
                continue;
            }
            "--data-root" => (PathFlag::DataRoot, arguments.next().ok_or(ArgumentError::DataRootMissing)?),
            "--workspace" => (PathFlag::Workspace, arguments.next().ok_or(ArgumentError::WorkspaceMissing)?),
            link if is_deep_link(link) => {
                options.deep_links.push(argument);
                continue;
            }
            other => match (other.strip_prefix("--data-root="), other.strip_prefix("--workspace=")) {
                (Some(value), _) => (PathFlag::DataRoot, value.to_owned()),
                (None, Some(value)) => (PathFlag::Workspace, value.to_owned()),
                (None, None) => return Err(ArgumentError::Unknown),
            },
        };
        if value.is_empty() {
            return Err(flag.missing());
        }
        let path = PathBuf::from(value);
        if !path.is_absolute() {
            return Err(flag.not_absolute());
        }
        match flag {
            PathFlag::DataRoot => options.data_root = Some(path),
            PathFlag::Workspace => options.workspace = Some(path),
        }
    }
    Ok(options)
}

/// Resolves the data root of this build and composes the adapters. Nothing is written.
pub fn run() -> Result<Composition, CompositionError> {
    run_at(None)
}

/// Composes this build's channel at `data_root`, or at the platform default when absent.
pub fn run_at(data_root: Option<&Path>) -> Result<Composition, CompositionError> {
    compose(&channel_layout(data_root)?, &EngineStorageRoots::IsolatedUnderDataRoot)
}

/// The layout of this build's channel at `data_root`, or at the platform default when absent.
fn channel_layout(data_root: Option<&Path>) -> Result<DataRootLayout, CompositionError> {
    Ok(match data_root {
        Some(root) => DataRootLayout { channel: BUILD_CHANNEL, root: DataRoot::new(root.to_path_buf())? },
        None => codepuppy_platform::default_data_root(BUILD_CHANNEL)?,
    })
}

/// What starts the engine of this build when something first needs it. The engine adapter plugs in
/// here: as the [`EngineLauncher`] of a supervised command, or as an [`EngineActivatorPort`] of its
/// own.
fn engine_activator() -> Arc<dyn EngineActivatorPort> {
    Arc::new(CommandEngineActivator::command(Arc::new(EngineClientMissing)))
}

/// This build does not carry the engine client yet. Every request for the engine is answered with
/// that, and nothing is started; the next request asks again.
struct EngineClientMissing;

impl EngineLauncher for EngineClientMissing {
    fn engine_command(&self, _start: &EngineStart) -> Result<ProcessSpec, StartFailure> {
        Err(StartFailure::clean("engine-client-missing"))
    }

    fn connect_engine(
        &self,
        _start: &EngineStart,
        _instance: EngineInstanceId,
        _child: Option<EngineChild<'_>>,
    ) -> Result<EngineRuntimePorts, StartFailure> {
        Err(StartFailure::clean("engine-client-missing"))
    }
}

/// Builds the desktop host of a real window: the Production profile on this computer's key store,
/// browser and network. Nothing of them is used before the first frame.
pub fn production_host(data_root: Option<&Path>, workspace: Option<&Path>) -> Result<DesktopHost, LaunchError> {
    let layout = channel_layout(data_root)?;
    let seams = HostSeams::system(&layout, engine_activator(), |_| None)?;
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let composed = compose_for_profile(CompositionProfile::Production, &layout, &roots, seams)?;
    Ok(composed.desktop_host(launch_config(workspace)?))
}

/// The facts this build starts with: the chosen workspace (none unless `workspace` names one; the
/// data root is never used as a project) and the signed-out facts of the first epoch until the
/// account domain restores or publishes real ones.
pub fn launch_config(workspace: Option<&Path>) -> Result<HostConfig, LaunchError> {
    let workspace = workspace.map(|path| CanonicalDirectory::new(path.to_string_lossy().into_owned())).transpose()?;
    let account = AccountFacts { epoch: AccountEpoch::new(1), logged_in: false, account_usable: false, verified: true };
    Ok(HostConfig { workspace, account, catalog: CatalogFacts::default(), locale: Locale::ZhCn })
}

/// Builds the desktop host of the headless smoke run, through the one composition path every host
/// takes: the data root's settings, credentials, discovery, app state and memory files and its data
/// clear, without an engine, a key store or a network, so the run touches nothing outside its data
/// root. A send reports that nothing was sent and a sign-in is refused by name. Process endpoint
/// pins are not read in this build: the composition root has no environment reader.
pub fn desktop_host(composition: &Composition, workspace: Option<&Path>) -> Result<DesktopHost, LaunchError> {
    let config = launch_config(workspace)?;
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
    let host = desktop_host(&composition, options.workspace.as_deref())?;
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
            let host = production_host(options.data_root.as_deref(), options.workspace.as_deref())?;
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

    fn window_options() -> LaunchOptions {
        LaunchOptions { mode: LaunchMode::Window, data_root: None, workspace: None, deep_links: Vec::new() }
    }

    #[test]
    fn the_command_line_selects_the_mode_and_an_absolute_data_root() {
        let root = std::env::temp_dir().join("cp-args-root");
        let text = root.to_string_lossy().into_owned();
        assert_eq!(parse(&[]), Ok(window_options()));
        let options = parse(&["--headless-smoke", "--data-root", &text]).unwrap();
        assert_eq!(
            options,
            LaunchOptions { mode: LaunchMode::HeadlessSmoke, data_root: Some(root.clone()), ..window_options() }
        );
        let joined = format!("--data-root={text}");
        assert_eq!(parse(&[&joined]).unwrap().data_root, Some(root));
        assert_eq!(parse(&["--data-root", "relative/dir"]), Err(ArgumentError::DataRootNotAbsolute));
        assert_eq!(parse(&["--data-root"]), Err(ArgumentError::DataRootMissing));
        assert_eq!(parse(&["--data-root="]), Err(ArgumentError::DataRootMissing));
        assert_eq!(parse(&["--surprise"]), Err(ArgumentError::Unknown));
    }

    #[test]
    fn the_command_line_names_a_workspace_only_explicitly() {
        let project = std::env::temp_dir().join("cp-args-project");
        let text = project.to_string_lossy().into_owned();
        assert_eq!(parse(&["--workspace", &text]).unwrap().workspace, Some(project.clone()));
        let joined = format!("--workspace={text}");
        assert_eq!(parse(&[&joined]).unwrap().workspace, Some(project));
        assert_eq!(parse(&["--workspace", "relative/dir"]), Err(ArgumentError::WorkspaceNotAbsolute));
        assert_eq!(parse(&["--workspace"]), Err(ArgumentError::WorkspaceMissing));
        assert_eq!(parse(&["--headless-smoke"]).unwrap().workspace, None, "no flag, no workspace");
    }

    #[test]
    fn the_start_facts_never_offer_the_data_root_as_a_workspace() {
        assert_eq!(launch_config(None).unwrap().workspace, None, "an unchosen project stays unchosen");
        let project = std::env::temp_dir().join("cp-launch-project");
        let chosen = launch_config(Some(&project)).unwrap().workspace.unwrap();
        assert_eq!(chosen.as_str(), project.to_string_lossy());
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
