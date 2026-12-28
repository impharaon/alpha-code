//! What the application does for itself on this computer: it is replaced by the releases of its channel, from
//! where the released client gets them and under the same key. It writes down what happens in it, for the user to
//! hand on.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use codepuppy_contracts::entities::ReleaseChannel;
use codepuppy_contracts::layout::{BuildChannel, DataRootLayout, EngineStoragePaths, LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::system::SystemFailure;
use codepuppy_platform::login_shell::search_path;
use codepuppy_platform::release_manifest::ReleaseVersion;
use codepuppy_platform::system::app_update::{
    AppUpdatePort, AppUpdates, FailedInstallation, OfferedRelease, ReleaseSource, UpdateFailure,
};
use codepuppy_platform::system::command_line::{CommandLinePort, CommandLineTool};
use codepuppy_platform::system::files::CopyPlace;
use codepuppy_platform::system::log_files::{LogFiles, LogPort};
use codepuppy_platform::system::logs::{ExportedLogs, LogArchivePort, SystemLogArchive};
use codepuppy_platform::system::relaunch::SystemRelaunch;
use codepuppy_platform::{
    Ed25519Verifier, HostTarget, HttpUrl, ReleaseTrustRootV1, SystemClock, host_target, own_executable,
    packaged_resources, updates_dir, user_home,
};
use codepuppy_storage::chats::ChatsDatabase;
use codepuppy_storage::resolve_data_layout;

use super::managed_engine::EngineInstall;
use super::own_tools::own_tools;
use super::production::Watched;
use crate::application::system::SystemPorts;
use crate::application::system::chats::Chats;
use crate::application::system::diagnosis::Logs;
use crate::bootstrap::is_deep_link;
use crate::runtime::diagnostics::{APPLICATION_LOG, RuntimeDiagnostics};

/// The servers that have the releases, in the order they are asked in: the relay in Hong Kong first
/// (`packages/ext/host/main/codepuppy-environment.ts`).
const ORIGINS: [&str; 2] = ["https://github-hk.codepuppy.cn", "https://github.com"];
const REPOSITORY: &str = "impharaon/alpha-code";

/// The keys a release is signed with.
const TRUST: &str = include_str!("../../../../../docs/contracts/desktop-release-manifest.trust.json");

impl SystemPorts {
    /// Those of this computer, for the program that runs on the data root of `layout`.
    pub(super) fn of_this_computer(layout: &ResolvedDataLayout, clock: &Arc<dyn ClockPort>) -> Self {
        let changelog = include_str!("../../../../../CHANGELOG.md");
        let (updates, logs) = (updates(layout.layout().channel, clock), logs(layout, clock));
        let program = own_executable();
        let licences = program.as_deref().and_then(packaged_resources).map(|files| files.join(LICENCES));
        let command_line = program.as_deref().and_then(command_line);
        let relaunch = program.map(|program| Arc::new(SystemRelaunch::new(&program, started_with())) as Arc<_>);
        let own_tools = own_tools(&EngineInstall::of_this_application(layout));
        let own = Self { updates, changelog, logs, relaunch, licences, command_line, own_tools, ..Self::default() };
        Self { welcomes: true, ..own }
    }

    /// The same with the logs of the engines that work on `storage` and the chats they write to `chats`, and with
    /// everything `diagnostics` hear of in the log of this run.
    pub(super) fn kept_by(
        mut self,
        diagnostics: &RuntimeDiagnostics,
        storage: &EngineStoragePaths,
        chats: ChatsDatabase,
    ) -> Self {
        let downloads = downloads().unwrap_or_else(|| chats.backups().to_path_buf());
        self.chats = Some(Chats { database: chats, downloads });
        if let Some(logs) = &mut self.logs {
            diagnostics.write_to(Arc::clone(&logs.log));
            logs.folders.push(("server-1", engine_logs(storage)));
        }
        diagnostics
            .note(|| format!("{} starts", crate::bindings::build_identity::build_line(codepuppy_ui::Locale::EnUs)));
        self
    }

    /// The same, with every use on the thread that draws counted.
    pub(super) fn watched(self, diagnostics: &Arc<RuntimeDiagnostics>) -> Self {
        let watch = |seam| Arc::new(Watched { seam, diagnostics: Arc::clone(diagnostics) }) as Arc<dyn AppUpdatePort>;
        let watch_archive = |logs: Logs| {
            let archive = Watched { seam: logs.archive, diagnostics: Arc::clone(diagnostics) };
            Logs { archive: Arc::new(archive), ..logs }
        };
        Self { updates: self.updates.map(watch), logs: self.logs.map(watch_archive), ..self }
    }
}

/// The logs of a run on `layout`, which begin now. Without a thread to write them there are none.
fn logs(layout: &ResolvedDataLayout, clock: &Arc<dyn ClockPort>) -> Option<Logs> {
    let folder = layout.path(LayoutKey::Logs).to_path_buf();
    let log = LogFiles::start(&folder, Arc::clone(clock)).ok()?;
    let scratch = layout.path(LayoutKey::Cache).join("log-export");
    Some(Logs {
        log: Arc::new(log),
        archive: Arc::new(
            SystemLogArchive::new(scratch, Arc::clone(clock)).with_store(super::system_disk(layout).store),
        ),
        downloads: downloads().unwrap_or_else(|| folder.clone()),
        folders: vec![("desktop", folder)],
    })
}

/// The file with the licences of what is in the application, which the package has beside its other resources
/// (`scripts/native-package/candidate.ts`).
const LICENCES: &str = "NOTICE.txt";

/// What this process was started with, for the next one. A link was followed and is not again.
fn started_with() -> Vec<OsString> {
    std::env::args_os().skip(1).filter(|word| !word.to_str().is_some_and(is_deep_link)).collect()
}

/// The command in a terminal that opens `program`. Only macOS has one.
fn command_line(program: &Path) -> Option<Arc<dyn CommandLinePort>> {
    let home = user_home().ok().filter(|_| host_target() == HostTarget::MacOs)?;
    let folder = home.join(".local").join("bin");
    Some(Arc::new(CommandLineTool::new(program, folder, move || search_path(&home))))
}

fn downloads() -> Option<PathBuf> {
    Some(user_home().ok()?.join("Downloads"))
}

/// Where the engines that work on `storage` write their logs (`packages/util/src/global.ts`).
pub(super) fn engine_logs(storage: &EngineStoragePaths) -> PathBuf {
    storage.data.join("log")
}

/// Writes into the logs of `layout` why the application did not open. No other run has them then: nothing composed
/// one, or what did is gone.
pub(crate) fn log_failed_start(layout: &DataRootLayout, why: &str) {
    let Ok(layout) = resolve_data_layout(layout) else { return };
    if let Ok(log) = LogFiles::start(layout.path(LayoutKey::Logs), Arc::new(SystemClock::new())) {
        log.write(APPLICATION_LOG, why);
    }
}

/// Has every panic of this process written into the log of `diagnostics`, for as long as that is there: where it was,
/// and what it said without what it quotes, which may be anything.
pub(crate) fn log_panics(diagnostics: &Arc<RuntimeDiagnostics>) {
    /// Whoever comes between taking the earlier one and putting the next in its place would be lost.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let (kept, earlier) = (Arc::downgrade(diagnostics), std::panic::take_hook());
    std::panic::set_hook(Box::new(move |panic| {
        if let Some(diagnostics) = kept.upgrade() {
            let place = panic.location().map(ToString::to_string).unwrap_or_default();
            let said = panic.payload_as_str().unwrap_or_default().split(['`', '"']).next().unwrap_or_default();
            diagnostics.failed(&format!("panic at {place}: {said}"));
        }
        earlier(panic);
    }));
}

impl LogArchivePort for Watched<dyn LogArchivePort> {
    fn export(
        &self,
        folders: &[(&str, &Path)],
        about: &BTreeMap<&str, String>,
        to: &CopyPlace,
    ) -> Result<ExportedLogs, SystemFailure> {
        self.diagnostics.frame().note_blocking();
        self.seam.export(folders, about, to)
    }
}

/// Where a build of `channel` finds newer ones of itself. A development build has none.
fn source(channel: BuildChannel) -> Option<ReleaseSource> {
    let channel = match channel {
        BuildChannel::Prod => ReleaseChannel::Stable,
        BuildChannel::Beta => ReleaseChannel::Preview,
        BuildChannel::Dev => return None,
    };
    Some(ReleaseSource {
        origins: ORIGINS.iter().filter_map(|origin| HttpUrl::parse(origin).ok()).collect(),
        repository: REPOSITORY.to_owned(),
        channel,
        trust: ReleaseTrustRootV1::parse(TRUST.as_bytes()).ok()?,
    })
}

fn updates(channel: BuildChannel, clock: &Arc<dyn ClockPort>) -> Option<Arc<dyn AppUpdatePort>> {
    let (source, folder) = (source(channel)?, updates_dir(channel).ok()?);
    let program = std::env::current_exe().ok()?;
    Some(Arc::new(AppUpdates::new(program, folder, source, Arc::new(Ed25519Verifier), Arc::clone(clock))))
}

impl AppUpdatePort for Watched<dyn AppUpdatePort> {
    fn check(&self) -> Result<Option<OfferedRelease>, UpdateFailure> {
        self.diagnostics.frame().note_network();
        self.seam.check()
    }

    fn prepare(&self, release: &OfferedRelease, going: &mut dyn FnMut(u64) -> bool) -> Result<(), UpdateFailure> {
        self.diagnostics.frame().note_network();
        self.seam.prepare(release, going)
    }

    fn prepared(&self) -> Option<ReleaseVersion> {
        self.diagnostics.frame().note_blocking();
        self.seam.prepared()
    }

    fn install_after_quit(&self) -> Result<(), UpdateFailure> {
        self.diagnostics.frame().note_blocking();
        self.seam.install_after_quit()
    }

    fn take_failed_installation(&self) -> Option<FailedInstallation> {
        self.diagnostics.frame().note_blocking();
        self.seam.take_failed_installation()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::panic::catch_unwind;
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use codepuppy_contracts::layout::DataRoot;
    use codepuppy_platform::system::log_files::Record;

    use super::*;

    /// A log that counts what it is given.
    #[derive(Default)]
    struct Told(AtomicUsize);

    impl LogPort for Told {
        fn write(&self, _: &'static str, _: &str) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
        fn keep(&self, _: &'static str, said: &str) -> Arc<Record> {
            panic!("nothing is drawn here: {said}")
        }
        fn keep_again(&self, _: &Arc<Record>) {}
        fn begin(&self) {}
        fn settle(&self, _: Duration) {}
        fn hold(&self) {}
        fn hold_within(&self, _: Duration) -> bool {
            true
        }
        fn go_on(&self) {}
    }

    /// The program has one log, the tests of one process have many: each hears of a panic, also when it began while
    /// others did.
    #[test]
    fn logs_that_begin_at_the_same_moment_all_hear_of_a_panic() {
        const AT_ONCE: usize = 8;
        for round in 0..40 {
            let logs = [(); AT_ONCE].map(|()| (Arc::new(RuntimeDiagnostics::default()), Arc::new(Told::default())));
            let start = Barrier::new(AT_ONCE);
            std::thread::scope(|scope| {
                for (diagnostics, told) in &logs {
                    diagnostics.write_to(told.clone());
                    scope.spawn(|| {
                        start.wait();
                        log_panics(diagnostics);
                    });
                }
            });
            assert!(catch_unwind(|| panic!("it has to be heard")).is_err());
            let told = logs.each_ref().map(|(_, told)| told.0.load(Ordering::Relaxed));
            assert!(told.iter().all(|times| *times > 0), "round {round}: {told:?}");
        }
    }

    /// Whoever opens this application for the first time is led through the first steps. A host that somebody else puts
    /// together leads nobody.
    #[test]
    fn the_application_itself_welcomes_somebody_new() {
        let root = DataRoot::new(std::env::temp_dir().join("cp-nobody-was-here")).unwrap();
        let layout = resolve_data_layout(&DataRootLayout { channel: BuildChannel::Dev, root }).unwrap();
        let clock: Arc<dyn ClockPort> = Arc::new(SystemClock::default());
        assert!(SystemPorts::of_this_computer(&layout, &clock).welcomes);
        assert!(!SystemPorts::default().welcomes);
    }

    /// A development build looks for nothing; the others ask the servers of the released client for the
    /// releases of their own channel.
    #[test]
    fn a_build_looks_for_its_own_releases_where_the_released_client_does() {
        assert!(source(BuildChannel::Dev).is_none());
        let clock: Arc<dyn ClockPort> = Arc::new(SystemClock::default());
        assert!(updates(BuildChannel::Dev, &clock).is_none());
        assert!(include_str!("../../../../../CHANGELOG.md").contains("\n## [0.3.4]"));
        let registry = include_str!(
            "../../../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/config/environments.v1.json"
        );
        let registry: serde_json::Value = serde_json::from_str(registry).unwrap();
        let relay = registry["githubContentRelayHost"].as_str().unwrap();
        for (build, release) in
            [(BuildChannel::Prod, ReleaseChannel::Stable), (BuildChannel::Beta, ReleaseChannel::Preview)]
        {
            let source = source(build).unwrap();
            let origins: Vec<_> = source.origins.iter().map(HttpUrl::as_str).collect();
            assert_eq!(origins, [format!("https://{relay}").as_str(), "https://github.com"]);
            assert_eq!(source.channel, release);
        }
        let hosts = include_str!("../../../../../packages/ext/host/main/codepuppy-environment.ts");
        let [owner, name] = REPOSITORY.split('/').collect::<Vec<_>>()[..] else { panic!("{REPOSITORY}") };
        assert!(hosts.contains(&format!("\"{owner}\"")) && hosts.contains(&format!("\"{name}\"")));
    }
}
