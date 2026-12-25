//! Bootstrap: the channel of this build, its data root, the command line and the start facts.
//! The data root is the application's own storage (`U/`); it is never offered as a project. A
//! workspace comes only from an explicit choice: `--workspace <absolute dir>`, a `codepuppy://chat`
//! link or a later choice in a window.

use std::cell::OnceCell;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use codepuppy_contracts::entities::{
    AccountEpoch, CanonicalDirectory, EngineGeneration, EnginePurpose, IdError, WindowId,
};
use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots, LayoutKey};
use codepuppy_engine::sidecar_wire::EngineRuntime;
use codepuppy_models::{AccountFacts, CatalogFacts};
use codepuppy_platform::system::scheduled_wake::{WAKE_LINK, step_out_of_job, wake_launch};
use codepuppy_platform::system::sound_player::SoundPlayer;
use codepuppy_platform::{
    ArrivedLaunch, DirectoryIdentity, HandedLaunch, HostTarget, InstanceClaim, LaunchReceipt, RootOwnership,
    RootPreparationError, RunningInstance, claim_instance, claim_root, directory_identity, host_target,
    installed_program, native_data_dir, own_executable, prepare_channel_root,
};
use codepuppy_storage::resolve_data_layout;
use codepuppy_ui::Locale;
use codepuppy_ui::host::{App, Env, single_instance, url_schemes};
use feature_settings::SettingsSectionTab;

use crate::application::automation_wakes::ScheduledWakes;
use crate::application::notices::Notices;
use crate::application::{DesktopHost, Woken};
use crate::composition::chats::ChatsOfThisStart;
use crate::composition::engine::{EngineActivatorPort, EngineStart};
use crate::composition::managed_engine::{ManagedEngineActivator, end_engines_left_behind};
use crate::composition::production::HostSeams;
use crate::composition::profiles::{CompositionProfile, compose_for_profile};
use crate::composition::system::{log_failed_start, log_panics};
use crate::composition::{Composition, CompositionError, HostConfig, HostEnvironment, compose};
use crate::navigation::{FIRST_PAGE, Surface};
use crate::recovery::{RecoveryWindow, Trouble};
use crate::runtime::resource_registry::CancelFlag;
use crate::runtime::{StartFailure, StopReport};
use crate::shell::WindowShell;
use crate::waiting::WaitingWindow;
use crate::windows::WINDOW_SIZE;

/// The channel the build was told to be, `dev` unless `CODEPUPPY_NATIVE_CHANNEL` named another. A
/// package carries the identifier of the same channel (`scripts/native-package`).
const NAMED_CHANNEL: Option<BuildChannel> = match option_env!("CODEPUPPY_NATIVE_CHANNEL") {
    Some(name) => channel_named(name.as_bytes()),
    None => Some(BuildChannel::Dev),
};
const _: () = assert!(NAMED_CHANNEL.is_some(), "CODEPUPPY_NATIVE_CHANNEL is dev, beta or prod");

/// Channel of this build.
pub const BUILD_CHANNEL: BuildChannel = match NAMED_CHANNEL {
    Some(channel) => channel,
    None => BuildChannel::Dev,
};

const fn channel_named(name: &[u8]) -> Option<BuildChannel> {
    match name {
        b"dev" => Some(BuildChannel::Dev),
        b"beta" => Some(BuildChannel::Beta),
        b"prod" => Some(BuildChannel::Prod),
        _ => None,
    }
}

/// Window title of this build.
pub const WINDOW_TITLE: &str = "Code Puppy";

/// How long the engine of a smoke run has to end by itself.
const ENGINE_SMOKE_DRAIN_MS: u32 = 10_000;

/// The scheme of the links the operating system hands the desktop.
const DEEP_LINK_SCHEME: &str = "codepuppy:";

/// How long a launch waits for the process that runs already before it says so: longer than that one takes
/// to quit.
const HANDED_OVER_WITHIN: Duration = Duration::from_secs(15);

/// How long a process without a window has to end once everything that was due has.
const WOKEN_ENDS_WITHIN: Duration = Duration::from_secs(10);

/// How the process runs its window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchMode {
    /// A real window and event loop.
    Window,
    /// One headless frame, then exit; no operating-system window is created.
    HeadlessSmoke,
    /// Something is due and the system started the program for that: it is done by the process that runs
    /// already, or here without a window.
    Wake,
    /// The engine of this installation is started, asked for its version and ended, then exit; no
    /// window, account or model is involved.
    EngineSmoke,
}

#[derive(Debug, thiserror::Error)]
pub enum LaunchError {
    #[error(transparent)]
    Composition(#[from] CompositionError),
    #[error("the --workspace directory is not a canonical absolute directory: {0}")]
    Workspace(#[from] IdError),
    #[error("the headless frame drew no element")]
    EmptyFrame,
    #[error("the engine of this installation did not start: {}", .0.code.as_str())]
    Engine(StartFailure),
    #[error("the engine of this installation started and did not answer")]
    EngineSilent,
    #[error("the engine of this installation was not confirmed gone")]
    EngineLeft,
    #[error("the program did not start again beside the job of the system: {0}")]
    Wake(io::Error),
    #[error("{0}")]
    Arguments(#[from] ArgumentError),
    /// The directory cannot be told from another, so nobody knows whether another process runs on it.
    #[error("the data root cannot be used: {0}")]
    DataRoot(String),
    /// The window and whoever watches this process know why by now.
    #[error("the application was not opened")]
    NotOpened,
    /// A run without a window waits for nobody and hands nothing over.
    #[error("the data root is in use by another process")]
    DataRootInUse,
}

impl LaunchError {
    /// What the process ends with. Whoever starts one without a window tells by it that the run may be
    /// repeated once the application has quit (`EX_TEMPFAIL` of `sysexits.h`).
    pub const fn exit_code(&self) -> u8 {
        match self {
            Self::DataRootInUse => 75,
            _ => 1,
        }
    }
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
pub(crate) fn is_deep_link(argument: &str) -> bool {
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

/// Parses the arguments after the program name: `--headless-smoke`, `--engine-smoke`,
/// `--data-root <path>` (or `--data-root=<path>`), `--workspace <path>` (or `--workspace=<path>`), the
/// [`WAKE_LINK`] of the system's jobs and `codepuppy://` links.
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
            "--engine-smoke" => {
                options.mode = LaunchMode::EngineSmoke;
                continue;
            }
            "--data-root" => (PathFlag::DataRoot, arguments.next().ok_or(ArgumentError::DataRootMissing)?),
            "--workspace" => (PathFlag::Workspace, arguments.next().ok_or(ArgumentError::WorkspaceMissing)?),
            WAKE_LINK => {
                options.mode = LaunchMode::Wake;
                continue;
            }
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

/// What a later launch of this application asks of the process that runs already.
#[derive(Debug, Default)]
pub(crate) struct LaterLaunch {
    pub(crate) workspace: Option<CanonicalDirectory>,
    pub(crate) links: Vec<String>,
    /// It is no launch but a click on a notice of this process.
    pub(crate) is_click: bool,
    /// For whoever acts on it, once that is done.
    pub(crate) receipt: Option<LaunchReceipt>,
}

impl From<ArrivedLaunch> for LaterLaunch {
    fn from(ArrivedLaunch { launch, receipt }: ArrivedLaunch) -> Self {
        Self { receipt: Some(receipt), ..Self::from(launch) }
    }
}

impl From<HandedLaunch> for LaterLaunch {
    /// A folder that cannot be opened here is not asked for.
    fn from(launch: HandedLaunch) -> Self {
        let workspace = launch.workspace.and_then(|path| chosen_folder(Path::new(&path)).ok());
        Self { workspace, links: launch.deep_links, ..Self::default() }
    }
}

/// What `options` ask of the process that runs already.
fn handed_launch(options: &LaunchOptions) -> HandedLaunch {
    if options.mode == LaunchMode::Wake {
        return wake_launch();
    }
    let workspace = options.workspace.as_deref().map(|path| path.to_string_lossy().into_owned());
    HandedLaunch { workspace, deep_links: options.deep_links.clone() }
}

/// The folder a `--workspace` argument names.
fn chosen_folder(path: &Path) -> Result<CanonicalDirectory, IdError> {
    CanonicalDirectory::new(path.to_string_lossy().into_owned())
}

/// Makes this process the only one of its data root, however that is spelled and wherever the program
/// lies. When another one runs already, this launch's links and folder are with it, or on their way as long
/// as it does not answer. Copies on data roots of their own run side by side. A root that cannot be told
/// from another is an error that says why.
pub fn claim_data_root(options: &LaunchOptions) -> Result<InstanceClaim, LaunchError> {
    // Every argument is read here. The window toolkit would hand on the links among them a second time,
    // so it is told that none is one. Links the system opens in a running application do not come as
    // arguments and are not affected.
    url_schemes(std::iter::empty::<&str>());
    let layout = channel_layout(options.data_root.as_deref())?;
    let claim = on_prepared_root(&layout, |root| claim_instance(root, &handed_launch(options), HANDED_OVER_WITHIN))?;
    if host_target() != HostTarget::MacOs
        && !matches!(claim, InstanceClaim::Unanswered(_))
        && let Ok(root) = directory_identity(layout.root.as_path())
    {
        // Windows and Linux let a window come forward only when the process the user just started passes
        // that right on, which the window toolkit does. It carries nothing else and decides nothing.
        single_instance(&instance_id(&root));
    }
    Ok(claim)
}

/// Runs `claim` on the data root of `layout`, which is there from now on where it can be. One of the released
/// client is refused before anybody claims it. Whatever else is wrong with a root shows when it is used.
fn on_prepared_root<T>(layout: &DataRootLayout, claim: impl FnOnce(&Path) -> io::Result<T>) -> Result<T, LaunchError> {
    let prepared = prepare_channel_root(layout);
    if let Err(released @ RootPreparationError::ElectronRoot(_)) = prepared {
        return Err(LaunchError::DataRoot(released.to_string()));
    }
    claim(layout.root.as_path()).map_err(|error| {
        let reason = prepared.map_or_else(|refused| refused.to_string(), |()| error.to_string());
        LaunchError::DataRoot(reason)
    })
}

/// Makes this process the one of the data root of `options` for a run without a window. Another process that
/// has it keeps it, whether it answers or not.
fn own_data_root(options: &LaunchOptions) -> Result<RootOwnership, LaunchError> {
    let layout = channel_layout(options.data_root.as_deref())?;
    on_prepared_root(&layout, claim_root)?.ok_or(LaunchError::DataRootInUse)
}

/// The name under which the window toolkit finds the process of `root`. It begins with the name of this
/// channel's data and not with the identifier of its package, which the client it replaces has too.
fn instance_id(root: &DirectoryIdentity) -> String {
    let named = format!("{}:{}", root.device, root.inode);
    let digest = codepuppy_platform::crypto::sha256(named.as_bytes()).to_hex();
    format!("{}.{}", native_data_dir(BUILD_CHANNEL), digest.get(..12).unwrap_or_default())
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

/// The layout of the data root this process claimed. The path it was given is not followed a second time:
/// that may lead to another folder by then.
fn claimed_layout(ownership: &RootOwnership) -> Result<DataRootLayout, CompositionError> {
    channel_layout(Some(ownership.directory()))
}

/// A variable of this process's environment. Only the switches of the operator are read from it.
fn process_variable(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// What starts the engine of this build when something first needs it: the engine adapter's own
/// supervisor, on the installation this application was packaged with, under the switches of the operator.
/// A program that is part of no application runs the one this channel's data root carries.
fn engine_activator(
    layout: &DataRootLayout,
    roots: &EngineStorageRoots,
    ownership: &RootOwnership,
) -> Result<Arc<dyn EngineActivatorPort>, CompositionError> {
    Ok(Arc::new(ManagedEngineActivator::bundled(layout, roots, process_variable, ownership)?))
}

/// Builds the desktop host of a real window: the Production profile on this computer's key store,
/// browser and network, on the data root `instance` is this process's place on. Nothing of them is used
/// before the first frame.
pub fn production_host(workspace: Option<&Path>, instance: RunningInstance) -> Result<DesktopHost, LaunchError> {
    let layout = claimed_layout(instance.ownership())?;
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let engine = engine_activator(&layout, &roots, instance.ownership())?;
    let mut seams = HostSeams::system(&layout, engine, process_variable)?;
    seams.user_files.default_folder = user_folder(process_variable);
    let composed = compose_for_profile(CompositionProfile::Production, &layout, &roots, seams, instance)?;
    let languages = codepuppy_ui::host::system_languages();
    let locale = Locale::of_system(languages.iter().map(String::as_str));
    let host = composed.desktop_host(HostConfig { locale, ..launch_config(workspace)? });
    if let Some(program) = own_executable().and_then(|program| installed_program(program, &layout)) {
        if let Some(wakes) = ScheduledWakes::installed(&layout, program) {
            host.wake_by(wakes);
        }
        if let Some(notices) = Notices::installed(&layout) {
            host.notify_by(notices);
        }
        let folder = resolve_data_layout(&layout).ok().map(|files| files.path(LayoutKey::Cache).join("sounds"));
        if let Some(player) = folder.and_then(SoundPlayer::of_this_system) {
            host.connect_sounds(Arc::new(player));
        }
        host.start_at_login_by(Arc::new(codepuppy_ui::system::SystemLoginItem));
    }
    Ok(host)
}

/// Keeps the place of `instance` until this process has ended. Quitting leaves behind what does not end in
/// time, and that may still write.
fn stay(instance: &RunningInstance) -> RootOwnership {
    let ownership = instance.ownership().clone();
    std::mem::forget(ownership.clone());
    ownership
}

/// Where the user works while they have no project: `code-puppy` in their home folder, unless a variable
/// names another place.
fn user_folder(variable: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let named = variable("CODEPUPPY_USER_WORKSPACE_DIR").filter(|path| !path.is_empty()).map(PathBuf::from);
    named.or_else(|| Some(codepuppy_platform::user_home().ok()?.join("code-puppy")))
}

/// The application of a real window, for this process as the one of its data root: the host with the folder
/// of `options`, the links it was started with and those that came `later`.
pub(crate) fn application(
    options: &LaunchOptions,
    later: &[String],
    instance: RunningInstance,
) -> Result<App<WindowShell>, LaunchError> {
    let ownership = stay(&instance);
    let host = production_host(options.workspace.as_deref(), instance)?;
    log_panics(&host.runtime_diagnostics());
    // A refused link changes nothing; the window still opens.
    hand_over_links(&host, &options.deep_links);
    hand_over_links(&host, later);
    Ok(window_of(&host, ownership))
}

/// The application of the first window of `host`.
fn window_of(host: &DesktopHost, ownership: RootOwnership) -> App<WindowShell> {
    let mut window = host.open_window(FIRST_PAGE);
    // Nobody waits for it: a start of an engine tries again.
    window.once_drawn(move || {
        end_engines_left_behind(&ownership);
    });
    window.app(WINDOW_TITLE)
}

/// Does what is due, for a process the system started for that: it goes to the process that has the data root
/// of `options`, or this process becomes that one, without a window, as the host `compose` makes. Returns that
/// host when the user started the application meanwhile, which then opens its window here: there is never a
/// second one. Chats that are the user's to decide on are left as they are; what is due is made up for once the
/// application was opened on them.
pub fn wake(
    options: &LaunchOptions,
    compose: impl FnOnce(RunningInstance) -> Result<DesktopHost, LaunchError>,
) -> Result<Option<DesktopHost>, LaunchError> {
    if step_out_of_job().map_err(LaunchError::Wake)? {
        return Ok(None);
    }
    let instance = match claim_data_root(options)? {
        InstanceClaim::First(instance) => instance,
        InstanceClaim::HandedOver => return Ok(None),
        // It hangs. What is due is made up for by whoever comes next.
        InstanceClaim::Unanswered(_) => return Err(LaunchError::DataRootInUse),
    };
    let (_, trouble) = chats_found(&claimed_layout(instance.ownership())?, &instance)?;
    if trouble.is_some() {
        return Ok(None);
    }
    let host = compose(instance)?;
    match host.run_woken() {
        Woken::WindowAsked => Ok(Some(host)),
        Woken::Done => {
            host.shutdown(WOKEN_ENDS_WITHIN);
            Ok(None)
        }
    }
}

/// What a start opens first: the application, or the window that says why that cannot be opened yet or at all.
pub type FirstWindow = Result<App<WindowShell>, Box<RecoveryWindow>>;

/// The chats a start of `instance` finds below `layout`. Those that are damaged or that a newer application wrote are
/// the user's to decide on before anything opens them: that is their trouble, which the log names.
fn chats_found(
    layout: &DataRootLayout,
    instance: &RunningInstance,
) -> Result<(ChatsOfThisStart, Option<Trouble>), CompositionError> {
    let chats = ChatsOfThisStart::new(layout, &EngineStorageRoots::IsolatedUnderDataRoot, instance.ownership())?;
    let trouble = Trouble::of(chats.standing(), chats.newest_backup().is_some());
    if let Some(trouble) = &trouble {
        log_failed_start(layout, &format!("the application asks before it opens the chats: {trouble:?}"));
    }
    Ok((chats, trouble))
}

/// The first window of this process as the one of its data root. The user decides on chats that are in trouble before
/// anything opens them, and a start that fails says why.
pub fn first_window(options: &LaunchOptions, later: &[String], instance: RunningInstance) -> FirstWindow {
    let layout = claimed_layout(instance.ownership());
    let failed = |error: &LaunchError| {
        if let Ok(layout) = &layout {
            log_failed_start(layout, &format!("the application did not open: {error}"));
        }
        Box::new(RecoveryWindow::not_opened(error))
    };
    let (chats, trouble) = match layout.clone().and_then(|layout| chats_found(&layout, &instance)) {
        Ok(found) => found,
        Err(error) => return Err(failed(&error.into())),
    };
    if let Some(trouble) = trouble {
        let (options, later) = (options.clone(), later.to_vec());
        let opens = move || application(&options, &later, instance);
        return Err(Box::new(RecoveryWindow::of_chats(trouble, Arc::new(chats), Box::new(opens))));
    }
    application(options, later, instance).map_err(|error| failed(&error))
}

/// The facts this build starts with: the chosen workspace (none unless `workspace` names one; the
/// data root is never used as a project) and the signed-out facts of the first epoch until the
/// account domain restores or publishes real ones. It speaks Chinese, on whichever computer; a real window has
/// the language of the system.
pub fn launch_config(workspace: Option<&Path>) -> Result<HostConfig, LaunchError> {
    let workspace = workspace.map(chosen_folder).transpose()?;
    let account = AccountFacts { epoch: AccountEpoch::new(1), logged_in: false, account_usable: false, verified: true };
    Ok(HostConfig { workspace, account, catalog: CatalogFacts::shipped(), locale: Locale::ZhCn })
}

/// Builds the desktop host of the headless smoke run, through the one composition path every host
/// takes: the data root's settings, credentials, discovery, app state and memory files and its data
/// clear, without an engine, a key store or a network, so the run touches nothing outside its data
/// root. A send reports that nothing was sent and a sign-in is refused by name. Process endpoint
/// pins are not read in this build.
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
    /// `headless-smoke surface=Settings section=Memory refused-links=0 version=0.4.0 elements=42`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let section = self.settings_section.map_or_else(|| "-".to_owned(), |section| format!("{section:?}"));
        write!(
            f,
            "headless-smoke surface={:?} section={section} refused-links={} version={} elements={}",
            self.surface,
            self.refused_links,
            env!("CARGO_PKG_VERSION"),
            self.elements
        )
    }
}

/// Hands the command-line links to `host` before any window draws: each waits for the first
/// ready window. Returns how many were refused.
fn hand_over_links(host: &DesktopHost, links: &[String]) -> usize {
    links.iter().filter(|link| host.ingest_deep_link(link).is_err()).count()
}

/// Runs one headless frame of this build at the options' data root, with the options' links.
/// It writes there, so it runs only while no other process does.
pub fn headless_smoke(options: &LaunchOptions) -> Result<HeadlessSummary, LaunchError> {
    let ownership = own_data_root(options)?;
    let composition = compose(&claimed_layout(&ownership)?, &EngineStorageRoots::IsolatedUnderDataRoot)?;
    let host = desktop_host(&composition, options.workspace.as_deref())?;
    let refused_links = hand_over_links(&host, &options.deep_links);
    let window = host.open_window(FIRST_PAGE);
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
    let summary = host.window(id).map_or(FIRST_PAGE, |summary| summary.surface);
    Ok(HeadlessSummary {
        window: id,
        surface: summary,
        settings_section: host.settings_section(id),
        refused_links,
        elements,
    })
}

/// What one engine run found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineSummary {
    /// The script that hosts the engine: which installation was used.
    pub entry: PathBuf,
    /// The version the engine gave of itself.
    pub version: String,
    /// The Node and the build it says it is.
    pub runtime: EngineRuntime,
    /// The engine's process, which is gone by now.
    pub pid: u32,
}

impl std::fmt::Display for EngineSummary {
    /// One line for the smoke run's stdout, e.g. `engine-smoke version=2.6.7 build=native267 sdk=ts
    /// node=24.24.0 pid=4711 stopped=true program=/Applications/…/node entry=/Applications/…/sidecar.js`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { entry, version, runtime: EngineRuntime { node, program, build }, pid } = self;
        let (build, sdk) = build.as_ref().map_or(("-", "-"), |build| (&build.build_id, &build.sdk_mode));
        let (program, entry) = (program.display(), entry.display());
        write!(f, "engine-smoke version={version} build={build} sdk={sdk} node={node} pid={pid} stopped=true ")?;
        write!(f, "program={program} entry={entry}")
    }
}

/// Starts the engine a window of this build would start, at the options' data root, and ends it. It is
/// the same activator, installation, bootstrap and fence, for an account that is signed out. No engine is
/// started beside the one of another process.
pub fn engine_smoke(options: &LaunchOptions) -> Result<EngineSummary, LaunchError> {
    let ownership = own_data_root(options)?;
    let layout = claimed_layout(&ownership)?;
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let activator = ManagedEngineActivator::bundled(&layout, &roots, process_variable, &ownership)?;
    let start = EngineStart {
        purpose: EnginePurpose::Interactive,
        account_epoch: AccountEpoch::new(1),
        generation: EngineGeneration::new(1),
        cancel: CancelFlag::default(),
    };
    let entry = activator.spec(&start).map_err(LaunchError::Engine)?.entry;
    let ports = activator.activate_engine(&start).map_err(LaunchError::Engine)?;
    let answered = activator.process(EnginePurpose::Interactive).and_then(|process| {
        let info = process.connection()?.handshake().ok()?;
        Some((info.version, process.runtime()?, process.pid()))
    });
    if activator.deactivate_engine(ports.instance, ENGINE_SMOKE_DRAIN_MS) != StopReport::Released {
        return Err(LaunchError::EngineLeft);
    }
    let (version, runtime, pid) = answered.ok_or(LaunchError::EngineSilent)?;
    Ok(EngineSummary { entry, version, runtime, pid })
}

/// Runs the desktop: a real window, one headless frame for `--headless-smoke`, or one start of the
/// engine for `--engine-smoke`. While another process that does not answer has the data root, the window
/// says so and nothing else is composed.
pub fn launch(options: &LaunchOptions) -> Result<(), LaunchError> {
    match options.mode {
        LaunchMode::Window => {
            let claimed = match claim_data_root(options) {
                Ok(claimed) => claimed,
                Err(error) => return RecoveryWindow::not_opened(&error).run(WINDOW_TITLE),
            };
            match claimed {
                InstanceClaim::First(instance) => match first_window(options, &[], instance) {
                    Ok(app) => app.run(),
                    Err(window) => window.run(WINDOW_TITLE)?,
                },
                InstanceClaim::HandedOver => {}
                InstanceClaim::Unanswered(pending) => {
                    let data_root = channel_layout(options.data_root.as_deref())?.root.as_path().to_path_buf();
                    let started = options.clone();
                    let opens = move |instance, launch: HandedLaunch, later: Vec<String>| {
                        // What another process took of the options is not asked for again.
                        let workspace = launch.workspace.map(PathBuf::from);
                        let options = LaunchOptions { workspace, deep_links: launch.deep_links, ..started };
                        Ok(first_window(&options, &later, instance))
                    };
                    let launch = handed_launch(options);
                    WaitingWindow::new(data_root, launch, pending, Box::new(opens)).run(WINDOW_TITLE)?;
                }
            }
            Ok(())
        }
        LaunchMode::Wake => {
            let place = OnceCell::new();
            let compose = |instance: RunningInstance| {
                place.get_or_init(|| stay(&instance));
                let host = production_host(options.workspace.as_deref(), instance)?;
                log_panics(&host.runtime_diagnostics());
                Ok(host)
            };
            if let (Some(host), Some(ownership)) = (wake(options, compose)?, place.into_inner()) {
                window_of(&host, ownership).run();
            }
            Ok(())
        }
        LaunchMode::HeadlessSmoke => headless_smoke(options).map(|summary| println!("{summary}")),
        LaunchMode::EngineSmoke => engine_smoke(options).map(|summary| println!("{summary}")),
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
        assert_eq!(parse(&["--engine-smoke"]).unwrap().mode, LaunchMode::EngineSmoke);
        assert_eq!(parse(&["--surprise"]), Err(ArgumentError::Unknown));
    }

    #[test]
    fn a_build_is_of_the_channel_it_was_told_and_no_other_name_is_one() {
        let named = |name: &str| channel_named(name.as_bytes());
        for channel in BuildChannel::ALL {
            assert_eq!(named(serde_json::to_value(channel).unwrap().as_str().unwrap()), Some(channel));
        }
        assert_eq!((named("canary"), named("stable"), named("")), (None, None, None));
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
    fn a_later_launch_asks_for_its_folder_and_links_and_an_unusable_folder_for_nothing() {
        let folder = std::env::temp_dir().join("cp-later-folder");
        let text = folder.to_string_lossy().into_owned();
        let asks = |launch| {
            let LaterLaunch { workspace, links, .. } = LaterLaunch::from(launch);
            (workspace, links)
        };
        let asked = |arguments: &[&str]| asks(handed_launch(&parse(arguments).unwrap()));
        let links = vec![String::from("codepuppy://chat?prompt=hi")];
        assert_eq!(asked(&["--workspace", &text, &links[0]]), (Some(chosen_folder(&folder).unwrap()), links.clone()));
        assert_eq!(asked(&[&links[0]]), (None, links));
        assert_eq!(asked(&[]), (None, Vec::new()));
        let unusable = HandedLaunch { workspace: Some(String::from("beside/me")), deep_links: Vec::new() };
        assert_eq!(asks(unusable), (None, Vec::new()));
    }

    #[test]
    fn copies_on_data_roots_of_their_own_are_applications_of_their_own() {
        let root = |path: &str, inode| DirectoryIdentity { canonical: PathBuf::from(path), device: 1, inode };
        let (one, other) = (instance_id(&root("/data/one", 1)), instance_id(&root("/data/other", 2)));
        assert_eq!(one, instance_id(&root("/data/moved", 1)), "a later launch finds the one that runs");
        assert_ne!(one, other);
        assert!(one.starts_with(native_data_dir(BUILD_CHANNEL)) && one.len() < 48, "{one} names a socket");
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
