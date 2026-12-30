//! Scenario (`logs.export`, the page 诊断与恢复): the application writes down what happens in it, the user hands
//! that on as one file, and starts the engine anew. The host is the production one on a data root of its own;
//! the engine is scripted, and what shows a file in its folder only takes a note.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::collections::BTreeMap;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command as Program;
use std::sync::{Arc, Mutex};

use codepuppy_contracts::entities::{EngineGeneration, WindowId};
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::system::SystemFailure;
use codepuppy_desktop::application::system::diagnosis::{EngineRestart, Logs, LogsExport};
use codepuppy_desktop::runtime::diagnostics::StopReason;
use codepuppy_desktop::runtime::resource_registry::ResourceKind;
use codepuppy_desktop::{CompositionProfile, DesktopHost, HostConfig, HostError, Surface, UserFiles, WindowShell};
use codepuppy_platform::system::editors::InstalledEditor;
use codepuppy_platform::system::files::{CopyPlace, Handed, SystemFilesPort};
use codepuppy_platform::system::log_files::LogFiles;
use codepuppy_platform::system::logs::{ExportedLogs, LogArchivePort, SystemLogArchive};
use codepuppy_ui::components::{Button, SettingRow};
use codepuppy_ui::frame::ACCOUNT_KEY;
use codepuppy_ui::host::{FileDialogKind, Runtime};
use codepuppy_ui::{ChoiceLabel, Command, I18nCatalog, Locale, Message};
use codepuppy_workspace::{ClearLevel, ClearPhase};
use production::{CountingEngine, Outside, after_the_warm_up, open_drawn, poll_until, press_send, sign_in};
use support::{StepGate, TempRoot, press_only};

/// Shows nothing and notes what it was to show.
#[derive(Default)]
struct Folders(Mutex<Vec<PathBuf>>);

impl SystemFilesPort for Folders {
    fn open(&self, _: Handed<'_>, _: Option<&str>) -> Result<(), SystemFailure> {
        panic!("nothing opens a file here")
    }

    fn look(&self, _: Handed<'_>) -> Result<(), SystemFailure> {
        panic!("nothing looks at a file here")
    }

    fn reveal(&self, handed: Handed<'_>) -> Result<(), SystemFailure> {
        let Handed::Own(file) = handed else { panic!("{handed:?} is no file of the application") };
        self.0.lock().unwrap().push(file.to_owned());
        Ok(())
    }

    fn save_copy(&self, _: Handed<'_>, _: &CopyPlace) -> Result<(), SystemFailure> {
        panic!("nothing copies a file here")
    }

    fn editors(&self) -> Vec<InstalledEditor> {
        Vec::new()
    }
}

/// Where another program writes before the next archive is put in its place.
#[derive(Default)]
struct Meanwhile(Mutex<Option<PathBuf>>);

struct Faster {
    archive: Arc<dyn LogArchivePort>,
    meanwhile: Arc<Meanwhile>,
}

impl LogArchivePort for Faster {
    fn export(
        &self,
        folders: &[(&str, &Path)],
        about: &BTreeMap<&str, String>,
        to: &CopyPlace,
    ) -> Result<ExportedLogs, SystemFailure> {
        if let Some(place) = self.meanwhile.0.lock().unwrap().take() {
            fs::write(place, "theirs").unwrap();
        }
        self.archive.export(folders, about, to)
    }
}

/// An archive that is made once the test lets it.
struct Held {
    archive: Arc<dyn LogArchivePort>,
    gate: Arc<StepGate>,
}

impl LogArchivePort for Held {
    fn export(
        &self,
        folders: &[(&str, &Path)],
        about: &BTreeMap<&str, String>,
        to: &CopyPlace,
    ) -> Result<ExportedLogs, SystemFailure> {
        self.gate.pass();
        self.archive.export(folders, about, to)
    }
}

/// The application on a data root of its own, with its logs in it.
struct Desktop {
    root: TempRoot,
    outside: Outside,
    folders: Arc<Folders>,
}

impl Desktop {
    fn new(name: &str) -> Self {
        let root = TempRoot::new(name, BuildChannel::Dev);
        let mut outside = Outside::new(CountingEngine::managed());
        outside.system.logs = Some(Logs {
            log: Arc::new(LogFiles::start(&root.path.join("logs"), outside.clock.clone()).unwrap()),
            archive: Arc::new(SystemLogArchive::new(root.path.join("scratch"), outside.clock.clone())),
            folders: vec![("desktop", root.path.join("logs"))],
            downloads: outside.folder.path.clone(),
        });
        Self { root, outside, folders: Arc::default() }
    }

    fn open(&self, surface: Surface) -> (DesktopHost, WindowId, Runtime<WindowShell>) {
        let mut composed = self.outside.compose(&self.root, CompositionProfile::Production).unwrap();
        composed.environment.user_files = UserFiles { system: Some(self.folders.clone()), default_folder: None };
        let host = composed.desktop_host(HostConfig { locale: Locale::ZhCn, ..self.outside.config() });
        let (window, rt) = open_drawn(&host, surface);
        (host, window, rt)
    }

    /// What is in the log of `part` now.
    fn log(&self, host: &DesktopHost, part: &str) -> String {
        let diagnostics = host.runtime_diagnostics();
        diagnostics.log().unwrap().settle(std::time::Duration::from_secs(10));
        let runs = fs::read_dir(self.root.path.join("logs")).unwrap().map(|run| run.unwrap().path().join(part));
        runs.filter_map(|file| fs::read_to_string(file).ok()).collect()
    }
}

fn redraw(rt: &mut Runtime<WindowShell>) {
    rt.invalidate();
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(0.0);
}

/// Has the menu ask where the logs go: how the dialog begins.
fn asks_for_a_place(host: &DesktopHost, window: WindowId, rt: &mut Runtime<WindowShell>) -> (String, PathBuf, String) {
    host.run_command(window, Command::ExportLogs).unwrap();
    redraw(rt);
    let (kind, options) = rt.file_dialog().expect("the window of the system");
    assert_eq!(kind, FileDialogKind::Save);
    (options.title.clone(), options.directory.clone().unwrap(), options.file_name.clone().unwrap())
}

/// Presses something this copy cannot do, which the window says.
fn is_refused(host: &DesktopHost, window: WindowId, rt: &mut Runtime<WindowShell>) {
    press_only(rt, ACCOUNT_KEY);
    press_only(rt, "account/menu-updates");
    assert_eq!(host.job_error(window), Some(HostError::OperationRefused(Message::UpdateUnsupported)));
}

fn unpacked(archive: &Path, to: &Path) {
    let ditto = Program::new("/usr/bin/ditto").args(["-x", "-k"]).args([archive, to]).status();
    assert!(ditto.unwrap().success());
}

#[test]
fn the_logs_become_one_file_where_the_user_says_and_nothing_secret_is_in_it() {
    let desktop = Desktop::new("logs-export");
    let (host, window, mut rt) = desktop.open(Surface::Settings);
    host.runtime_diagnostics().engine_printed(EngineGeneration::new(3), "listening, apiKey=sk-abc123, for 13800138000");
    let engine_logs = desktop.root.path.join("opencode/data/opencode/log");
    fs::create_dir_all(&engine_logs).unwrap();
    fs::write(engine_logs.join("opencode.log"), "INFO token=eyJhbGciOi loaded\n").unwrap();
    // What is said in a window is written down, too.
    is_refused(&host, window, &mut rt);

    let (title, begins_in, name) = asks_for_a_place(&host, window, &mut rt);
    assert_eq!((title.as_str(), &begins_in), ("导出日志", &desktop.outside.folder.path));
    let stamp = name.strip_prefix("codepuppy-debug-").and_then(|name| name.strip_suffix(".zip")).unwrap();
    assert!(stamp.len() == 15 && stamp.as_bytes()[8] == b'T', "{name}");
    assert_eq!(host.logs_export(), LogsExport::Idle, "nothing is written before the user says where");

    let place = desktop.outside.folder.path.join("给客服.zip");
    rt.resolve_file_dialog(Some(place.clone())).unwrap();
    redraw(&mut rt);
    poll_until(&host, "the export", |host| host.logs_export() != LogsExport::Exporting);
    assert_eq!(host.logs_export(), LogsExport::Done { place: place.clone(), left_out: vec![] });
    assert_eq!(*desktop.folders.0.lock().unwrap(), std::slice::from_ref(&place), "it is shown in its folder");

    let opened = desktop.outside.folder.path.join("opened");
    unpacked(&place, &opened);
    let run = fs::read_dir(opened.join("desktop")).unwrap().next().unwrap().unwrap().path();
    let read = |file: PathBuf| fs::read_to_string(&file).unwrap_or_else(|_| panic!("{}", file.display()));
    let (main, server) = (read(run.join("main.log")), read(run.join("server.log")));
    assert!(main.contains("Code Puppy 0.") && main.contains(" starts\n"), "{main}");
    assert!(main.contains("says: the action was refused: UpdateUnsupported\n"), "{main}");
    assert!(server.ends_with("g3 listening, apiKey=[REDACTED], for [REDACTED]\n"), "{server}");
    assert_eq!(read(opened.join("server-1/opencode.log")), "INFO token=[REDACTED] loaded\n");
    let manifest = read(opened.join("manifest.json"));
    assert!(manifest.contains("\"application\": \"Code Puppy 0."), "{manifest}");

    // The page says how it ended until the user leaves it.
    host.set_surface(window, Surface::Conversation);
    host.poll_background();
    assert_eq!(host.logs_export(), LogsExport::Idle);
}

#[test]
fn an_export_that_does_not_finish_says_so_where_it_was_asked_for_and_can_be_asked_for_again() {
    let desktop = Desktop::new("logs-refused");
    let (host, window, mut rt) = desktop.open(Surface::Settings);
    // Closed without a place.
    asks_for_a_place(&host, window, &mut rt);
    rt.resolve_file_dialog(None).unwrap();
    redraw(&mut rt);
    host.poll_background();
    assert_eq!((host.logs_export(), host.job_error(window)), (LogsExport::Idle, None));

    let nowhere = desktop.outside.folder.path.join("gone/logs.zip");
    let mut fails = |surface: Surface| {
        host.set_surface(window, surface);
        asks_for_a_place(&host, window, &mut rt);
        rt.resolve_file_dialog(Some(nowhere.clone())).unwrap();
        redraw(&mut rt);
        assert_eq!(host.logs_export(), LogsExport::Exporting);
        poll_until(&host, "the export", |host| host.pending_background_jobs() == 0);
    };
    fails(Surface::Settings);
    let why = Message::LogsNotExported;
    assert_eq!((host.logs_export(), host.job_error(window)), (LogsExport::Failed { why }, None), "the page says it");
    fails(Surface::Conversation);
    let said = Some(HostError::OperationRefused(Message::LogsNotExported));
    assert_eq!(host.job_error(window), said, "there is no page that would");
    assert!(desktop.folders.0.lock().unwrap().is_empty());

    host.set_surface(window, Surface::Settings);
    asks_for_a_place(&host, window, &mut rt);
    rt.resolve_file_dialog(Some(desktop.outside.folder.path.join("logs.zip"))).unwrap();
    redraw(&mut rt);
    poll_until(&host, "the export", |host| matches!(host.logs_export(), LogsExport::Done { .. }));
}

/// What was exported may be the very part nobody needs: the user hears that some is missing, on the page by its name
/// and elsewhere that the archive names it. A file another program put there since they chose the place stays.
#[cfg(unix)]
#[test]
fn an_export_says_which_logs_are_missing_and_replaces_nothing_the_user_was_not_asked_about() {
    let mut desktop = Desktop::new("logs-missing");
    let closed = desktop.root.path.join("closed");
    fs::create_dir_all(&closed).unwrap();
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    let meanwhile = Arc::<Meanwhile>::default();
    let logs = desktop.outside.system.logs.as_mut().unwrap();
    logs.folders.push(("closed", closed.clone()));
    logs.archive = Arc::new(Faster { archive: logs.archive.clone(), meanwhile: meanwhile.clone() });
    let (host, window, mut rt) = desktop.open(Surface::Settings);
    let place = desktop.outside.folder.path.join("logs.zip");
    let mut exports = |surface: Surface| {
        host.set_surface(window, surface);
        asks_for_a_place(&host, window, &mut rt);
        rt.resolve_file_dialog(Some(place.clone())).unwrap();
        redraw(&mut rt);
        poll_until(&host, "the export", |host| host.pending_background_jobs() == 0);
        redraw(&mut rt);
        let says = |text: &str| rt.elements().iter().any(|element| element.text.as_deref() == Some(text));
        (host.logs_export(), host.job_error(window), says(I18nCatalog::new(Locale::ZhCn).text(Message::LogsIncomplete)))
    };

    *meanwhile.0.lock().unwrap() = Some(place.clone());
    let why = Message::WorkspaceFileCopyTaken;
    assert_eq!(exports(Surface::Settings), (LogsExport::Failed { why }, None, false));
    assert_eq!(fs::read_to_string(&place).unwrap(), "theirs");

    // The dialog has asked about it now.
    let done = LogsExport::Done { place: place.clone(), left_out: vec![String::from("closed")] };
    assert_eq!(exports(Surface::Settings), (done, None, false), "the page has it to say");
    assert_eq!(exports(Surface::Conversation), (LogsExport::Idle, None, true));
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
}

/// It is a new process also when the one before still works, and the chat it worked for says that it stopped.
#[test]
fn the_engine_is_started_anew_when_the_user_says_so_also_while_it_works() {
    let desktop = Desktop::new("engine-restart");
    let (host, window, _rt) = desktop.open(Surface::Settings);
    let engine = &desktop.outside.engine;
    engine.registers(&[(support::PLATFORM, "fable")]);
    after_the_warm_up(&host, &desktop.outside);
    sign_in(&host, &desktop.outside, window, "alice");
    production::pick_platform_model(&host, window);
    press_send(&host, window, "干活");
    poll_until(&host, "the prompt", |_| !engine.prompts.submitted().is_empty());
    host.flush_background();
    assert_eq!((engine.start_count(), engine.stop_count()), (1, 0));
    assert_eq!(host.engine_restart(), EngineRestart::Idle);

    let starts = engine.hold_starts();
    host.restart_engine(window);
    assert_eq!(host.engine_restart(), EngineRestart::Running);
    poll_until(&host, "the end of the first one", |_| engine.stop_count() == 1);
    // Pressed again meanwhile, it is the same one.
    host.restart_engine(window);
    assert_eq!(host.engine_restart(), EngineRestart::Running);
    starts.open();
    poll_until(&host, "the new engine", |host| host.engine_restart() == EngineRestart::Done);
    assert_eq!((engine.start_count(), engine.stop_count()), (2, 1));
    let stops = host.runtime_diagnostics().stops();
    assert_eq!(stops.get(&StopReason::Fenced), Some(&1), "{stops:?}");
    let log = desktop.log(&host, "main.log");
    assert!(log.contains("Engine starts for engine.restart: "), "{log}");

    engine.fail_next_start("engine-exited");
    host.restart_engine(window);
    poll_until(&host, "the failure", |host| host.engine_restart() == EngineRestart::Failed);
    assert_eq!(host.job_error(window), None, "the page says it");
    let log = desktop.log(&host, "main.log");
    assert!(log.contains("Engine refused: engine-exited"), "{log}");
    host.restart_engine(window);
    poll_until(&host, "the engine", |host| host.engine_restart() == EngineRestart::Done);
    assert_eq!(host.resource_states(ResourceKind::Engine).len(), 1);

    host.set_surface(window, Surface::Conversation);
    host.poll_background();
    assert_eq!(host.engine_restart(), EngineRestart::Idle, "it is said until the user leaves the page");
}

/// The page 诊断与恢复 (`sections-system.tsx`, `DiagnosticsSection`): a button each, which waits while it works,
/// and under the name of the row how it ended, in every window that shows the page.
#[cfg(unix)]
#[test]
fn both_are_a_button_of_the_page_which_says_how_it_went() {
    const EXPORT: &str = "settings/logs-export";
    const RESTART: &str = "settings/engine-restart";
    let mut desktop = Desktop::new("diagnosis-page");
    let exports = Arc::<StepGate>::default();
    let logs = desktop.outside.system.logs.as_mut().unwrap();
    logs.archive = Arc::new(Held { archive: logs.archive.clone(), gate: exports.clone() });
    let (host, window, mut rt) = desktop.open(Surface::Settings);
    let (other, mut there) = open_drawn(&host, Surface::Settings);
    after_the_warm_up(&host, &desktop.outside);
    press_only(&mut rt, "settings/tab-diagnostics");
    press_only(&mut there, "settings/tab-diagnostics");
    // What a row says under its name, and whether its button waits.
    let row = |window: WindowId, key: &str| {
        let page = host.page(window).unwrap();
        let words = page.component::<SettingRow>(&format!("{key}:row")).unwrap().description.clone();
        (words, page.component::<Button>(key).unwrap().is_busy)
    };
    let said = |words: String| (Some(ChoiceLabel::from(words)), false);
    assert_eq!((row(window, EXPORT), row(window, RESTART)), ((None, false), (None, false)));

    let closed = desktop.root.path.join("opencode/data/opencode/log/closed.log");
    fs::create_dir_all(closed.parent().unwrap()).unwrap();
    let mut asked = 0;
    let mut export = |to: &Path| {
        redraw(&mut rt);
        press_only(&mut rt, EXPORT);
        redraw(&mut rt);
        assert!(rt.file_dialog().is_some(), "no window of the system for {}", to.display());
        rt.resolve_file_dialog(Some(to.to_owned())).unwrap();
        redraw(&mut rt);
        assert!(row(window, EXPORT).1, "it waits");
        asked += 1;
        exports.release(asked);
        poll_until(&host, "the export", |host| host.logs_export() != LogsExport::Exporting);
    };
    let downloads = &desktop.outside.folder.path;
    export(&downloads.join("logs.zip"));
    assert_eq!(row(window, EXPORT), said(String::from("已存到「下载」文件夹：logs.zip")));
    assert_eq!(row(other, EXPORT), row(window, EXPORT));
    fs::write(&closed, "INFO loaded\n").unwrap();
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    export(&downloads.join("some.zip"));
    let some = "已存到「下载」文件夹：some.zip；没能放进去的：server-1/closed.log";
    assert_eq!(row(window, EXPORT), said(String::from(some)), "whoever hands it on knows what it lacks");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o600)).unwrap();
    fs::create_dir(downloads.join("给客服")).unwrap();
    export(&downloads.join("给客服/logs.zip"));
    assert_eq!(row(window, EXPORT), said(String::from("已存到「给客服」文件夹：logs.zip")));
    export(&downloads.join("gone/logs.zip"));
    assert_eq!(row(window, EXPORT), (Some(Message::LogsNotExported.into()), false));
    assert_eq!(exports.overstayed(), 0, "each was held until its button was seen");

    let engine = &desktop.outside.engine;
    let starts = engine.hold_starts();
    redraw(&mut rt);
    press_only(&mut rt, RESTART);
    assert_eq!(row(window, RESTART), (None, true));
    starts.open();
    poll_until(&host, "the new engine", |host| host.engine_restart() == EngineRestart::Done);
    assert_eq!(row(window, RESTART), (Some(Message::SettingsEngineRestarted.into()), false));
    engine.fail_next_start("engine-exited");
    redraw(&mut rt);
    press_only(&mut rt, RESTART);
    poll_until(&host, "the failure", |host| host.engine_restart() == EngineRestart::Failed);
    assert_eq!(row(window, RESTART), (Some(Message::SettingsEngineNotRestarted.into()), false));
    assert_eq!(row(other, RESTART), row(window, RESTART));
    assert_eq!(host.job_error(window), None, "it is said once");
}

/// Clearing the data takes the logs along, and what happens from then on is written into a new one.
#[test]
fn a_clear_of_the_data_leaves_nothing_of_the_logs_and_the_log_goes_on_after_it() {
    let desktop = Desktop::new("logs-cleared");
    let (host, window, mut rt) = desktop.open(Surface::Settings);
    is_refused(&host, window, &mut rt);
    assert!(desktop.log(&host, "main.log").contains("UpdateUnsupported"));
    after_the_warm_up(&host, &desktop.outside);

    host.clear_as_asked(window, ClearLevel::Data).unwrap();
    host.flush_background();
    let done = host.clear_phase();
    assert!(matches!(done, ClearPhase::Completed { level: ClearLevel::Data, .. }), "{done:?}");
    host.flush_background();
    host.restart_engine(window);
    poll_until(&host, "the engine", |host| host.engine_restart() == EngineRestart::Done);
    let log = desktop.log(&host, "main.log");
    assert!(log.contains("Engine starts for engine.restart: "), "{log}");
    assert!(!log.contains("UpdateUnsupported") && !log.contains(" starts\n"), "{log}");
}

/// Exported diagnostics never contain account names, user names, project paths or file names in any log line
/// or in the archive manifest, while keeping the diagnostic words and line numbers they are read for.
#[test]
fn exported_diagnosis_strips_user_name_project_path_and_file_name_from_every_log() {
    let desktop = Desktop::new("logs-no-paths");
    let (host, window, mut rt) = desktop.open(Surface::Settings);
    let diagnostics = host.runtime_diagnostics();
    diagnostics.note(|| {
        String::from(
            "startup failed: --workspace /Users/zora_kestrel/nebula-ledger \
             file=\"/Users/zora_kestrel/nebula-ledger/My Notes/quarterly-plan.md\" \
             account=zora.kestrel@acme.example user=zora_kestrel",
        )
    });
    diagnostics.engine_printed(
        EngineGeneration::new(2),
        "watching /Users/zora_kestrel/nebula-ledger/quarterly-plan.md:42: \
         tilde=~/nebula-ledger/quarterly-plan.md \
         win=C:\\Users\\zora_kestrel\\nebula-ledger\\quarterly-plan.md \
         uri=file:///Users/zora_kestrel/nebula-ledger/quarterly-plan.md",
    );
    diagnostics.engine_printed(
        EngineGeneration::new(2),
        r#"{"cwd":"/Users/zora_kestrel/nebula-ledger","file":"quarterly-plan.md","user":"zora_kestrel","email":"zora.kestrel@acme.example"}"#,
    );
    diagnostics.engine_printed(
        EngineGeneration::new(2),
        "GET http://127.0.0.1:4096/v1/files?path=%2FUsers%2Fzora_kestrel%2Fnebula-ledger%2Fquarterly-plan.md&by=zora.kestrel%40acme.example",
    );
    let engine_logs = desktop.root.path.join("opencode/data/opencode/log");
    fs::create_dir_all(&engine_logs).unwrap();
    fs::write(
        engine_logs.join("opencode.log"),
        concat!(
            "INFO service=watcher dir=/Users/zora_kestrel/nebula-ledger file=quarterly-plan.md\n",
            "WARN failed for zora.kestrel@acme.example at /home/zora_kestrel/nebula-ledger/quarterly-plan.md:19: EACCES\n",
            "INFO user=zora_kestrel path=./nebula-ledger/quarterly-plan.md\n",
            "INFO escaped=\\/Users\\/zora_kestrel\\/nebula-ledger\\/quarterly-plan.md\n",
            "WARN message=\"snapshots are off because C:\\\\Users\\\\Zora Kestrel is the home folder\"\n",
            "WARN opening /Users/zora kestrel/My Notes/quarterly-plan.md in the middle of a sentence\n",
            "WARN opening /Users/zora kestrel/My Notes/quarterly-plan.md failed status=500\n",
        ),
    )
    .unwrap();

    asks_for_a_place(&host, window, &mut rt);
    let place = desktop.outside.folder.path.join("redacted.zip");
    rt.resolve_file_dialog(Some(place.clone())).unwrap();
    redraw(&mut rt);
    poll_until(&host, "the export", |host| host.logs_export() != LogsExport::Exporting);
    assert_eq!(host.logs_export(), LogsExport::Done { place: place.clone(), left_out: vec![] });

    let opened = desktop.outside.folder.path.join("opened-redacted");
    unpacked(&place, &opened);

    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, out);
            } else {
                out.push(path);
            }
        }
    }
    let mut archived = Vec::new();
    walk(&opened, &mut archived);
    assert!(archived.len() >= 4, "{archived:?}");

    let forbidden = [
        "zora_kestrel",
        "zora.kestrel@acme.example",
        "nebula-ledger",
        "quarterly-plan.md",
        "Zora",
        "Kestrel",
        "kestrel",
        "My Notes",
    ];
    let mut all_text = String::new();
    for file in &archived {
        let name = file.strip_prefix(&opened).unwrap().to_string_lossy();
        let text = fs::read_to_string(file).unwrap_or_else(|_| panic!("unreadable {name}"));
        for leak in forbidden {
            assert!(!text.contains(leak), "{name} leaked {leak:?}:\n{text}");
        }
        all_text.push_str(&text);
    }
    assert!(all_text.contains("service=watcher"), "{all_text}");
    assert!(all_text.contains("status=500"), "{all_text}");
    assert!(all_text.contains(":42:"), "{all_text}");
    assert!(all_text.contains(":19: EACCES"), "{all_text}");
    assert!(all_text.contains("Code Puppy 0."), "{all_text}");
}
