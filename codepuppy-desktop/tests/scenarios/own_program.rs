//! Scenario (`app.relaunch`, `help.static`, `ipc.cli`): the application opens itself again, says what it is, what is
//! in it and how it is removed, and puts its command where a terminal finds it. The host is the production one on a data root of
//! its own, and whatever would start or open something only takes a note.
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

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use codepuppy_contracts::entities::WindowId;
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::system::SystemFailure;
use codepuppy_desktop::application::system::SystemPorts;
use codepuppy_desktop::application::system::command_line::CommandLineEntry;
use codepuppy_desktop::bindings::about::{ABOUT_DIALOG, VERSION_KEY};
use codepuppy_desktop::{CompositionProfile, DesktopHost, HostConfig, HostError, Surface, UserFiles, WindowShell};
use codepuppy_platform::system::command_line::{COMMAND, CommandLineState, CommandLineTool};
use codepuppy_platform::system::editors::InstalledEditor;
use codepuppy_platform::system::files::{CopyPlace, Handed, SystemFilesPort};
use codepuppy_platform::system::relaunch::RelaunchPort;
use codepuppy_ui::host::Runtime;
use codepuppy_ui::{Command, Locale, Message};
use production::{CountingEngine, Outside, open_drawn, poll_until};
use support::{TempRoot, element, press_only, text_of};

/// Starts nothing, and counts how often it was to.
#[derive(Default)]
struct Again {
    refuses: AtomicBool,
    arranged: AtomicUsize,
}

impl RelaunchPort for Again {
    fn once_ended(&self) -> Result<(), SystemFailure> {
        if self.refuses.load(Ordering::SeqCst) {
            return Err(SystemFailure::Unsupported);
        }
        self.arranged.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

/// Opens nothing, and notes what it was to. A file that is not there cannot be opened.
#[derive(Default)]
struct Opened(Mutex<Vec<PathBuf>>);

impl SystemFilesPort for Opened {
    fn editors(&self) -> Vec<InstalledEditor> {
        Vec::new()
    }

    fn open(&self, handed: Handed<'_>, with: Option<&str>) -> Result<(), SystemFailure> {
        let (Handed::Own(file), None) = (handed, with) else { panic!("{handed:?} with {with:?}") };
        if !file.is_file() {
            return Err(SystemFailure::Gone);
        }
        self.0.lock().unwrap().push(file.to_owned());
        Ok(())
    }

    fn look(&self, _: Handed<'_>) -> Result<(), SystemFailure> {
        panic!("nothing looks at a file here")
    }

    fn reveal(&self, _: Handed<'_>) -> Result<(), SystemFailure> {
        panic!("nothing shows a file here")
    }

    fn save_copy(&self, _: Handed<'_>, _: &CopyPlace) -> Result<(), SystemFailure> {
        panic!("nothing copies a file here")
    }
}

struct Desktop {
    host: DesktopHost,
    window: WindowId,
    rt: Runtime<WindowShell>,
    opened: Arc<Opened>,
    _outside: Outside,
    _root: TempRoot,
}

impl Desktop {
    fn new(name: &str, system: SystemPorts) -> Self {
        let (root, mut outside) = (TempRoot::new(name, BuildChannel::Dev), Outside::new(CountingEngine::managed()));
        outside.system = system;
        let mut composed = outside.compose(&root, CompositionProfile::Production).unwrap();
        let opened = Arc::<Opened>::default();
        composed.environment.user_files = UserFiles { system: Some(opened.clone()), default_folder: None };
        let host = composed.desktop_host(HostConfig { locale: Locale::ZhCn, ..outside.config() });
        let (window, rt) = open_drawn(&host, Surface::Conversation);
        Self { host, window, rt, opened, _outside: outside, _root: root }
    }

    /// The menu runs `command`, and what it began has ended.
    fn runs(&mut self, command: Command) {
        self.host.run_command(self.window, command).unwrap();
        self.settles();
    }

    fn settles(&mut self) {
        self.redraw();
        poll_until(&self.host, "the end of it", |host| host.pending_background_jobs() == 0);
        self.redraw();
    }

    fn redraw(&mut self) {
        self.rt.invalidate();
        self.rt.frame(1.0 / 60.0);
        self.rt.settle_all();
        self.rt.frame(0.0);
    }

    fn quits(&mut self) -> bool {
        self.rt.take_shell_request().is_some_and(|asked| format!("{asked:?}") == "Quit")
    }

    fn says(&self) -> Option<HostError> {
        self.host.job_error(self.window)
    }
}

const fn refused(why: Message) -> Option<HostError> {
    Some(HostError::OperationRefused(why))
}

#[test]
fn a_new_start_is_arranged_before_the_application_quits() {
    let again = Arc::<Again>::default();
    let ports = SystemPorts { relaunch: Some(again.clone()), ..SystemPorts::default() };
    let mut desktop = Desktop::new("relaunch", ports);
    desktop.runs(Command::Relaunch);
    assert_eq!((again.arranged.load(Ordering::SeqCst), desktop.says()), (1, None));
    assert!(desktop.quits(), "the application ends the way its menu ends it");

    // Without one the user would have quit and sit there.
    again.refuses.store(true, Ordering::SeqCst);
    desktop.runs(Command::Relaunch);
    assert_eq!((desktop.quits(), desktop.says()), (false, refused(Message::RelaunchFailed)));
}

#[test]
fn a_computer_without_one_says_so_and_nothing_quits() {
    let mut desktop = Desktop::new("relaunch-none", SystemPorts::default());
    assert_eq!(desktop.host.run_command(desktop.window, Command::Relaunch).err(), refused(Message::RelaunchFailed));
    assert!(!desktop.quits());
}

#[test]
fn the_licences_are_the_ones_the_application_carries() {
    let folder = TempRoot::new("licences", BuildChannel::Dev);
    let notice = folder.path.join("NOTICE.txt");
    let ports = SystemPorts { licences: Some(notice.clone()), ..SystemPorts::default() };
    let mut desktop = Desktop::new("licences-open", ports);
    std::fs::create_dir_all(&folder.path).unwrap();
    std::fs::write(&notice, "MIT").unwrap();
    desktop.runs(Command::Licences);
    assert_eq!((desktop.opened.0.lock().unwrap().clone(), desktop.says()), (vec![notice.clone()], None));

    std::fs::remove_file(&notice).unwrap();
    desktop.runs(Command::Licences);
    assert_eq!(desktop.says(), refused(Message::LicencesMissing));
}

#[test]
fn how_it_is_removed_is_read_on_the_web() {
    let mut desktop = Desktop::new("uninstall-help", SystemPorts::default());
    desktop.runs(Command::UninstallHelp);
    let page = "https://github.com/impharaon/alpha-code/blob/alpha/docs/runbooks/uninstall.md";
    assert_eq!(desktop.rt.take_url_requests(), [page]);
}

/// The panel of macOS says it there; the other systems have none.
#[test]
fn a_window_says_what_the_application_is() {
    let mut desktop = Desktop::new("about", SystemPorts { version: String::from("0.4.0"), ..SystemPorts::default() });
    assert!(element(&desktop.rt, ABOUT_DIALOG).is_none());
    desktop.runs(Command::About);
    assert!(element(&desktop.rt, ABOUT_DIALOG).is_some());
    assert_eq!(text_of(&desktop.rt, VERSION_KEY).as_deref(), Some("Code Puppy 0.4.0"));
    press_only(&mut desktop.rt, "app/about:leave");
    desktop.redraw();
    assert!(element(&desktop.rt, ABOUT_DIALOG).is_none());
}

/// It goes into a folder of the user and never in the place of a file of somebody else. Whether a terminal looks
/// there is asked then.
#[cfg(target_os = "macos")]
#[test]
fn the_command_for_a_terminal_is_installed_where_the_user_may_write() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    let home = TempRoot::new("command-home", BuildChannel::Dev);
    let folder = home.path.join(".local/bin");
    let file = folder.join(COMMAND);
    let looks_in = format!("/usr/bin:{}", folder.display());
    let program = home.path.join("Code Puppy.app/Contents/MacOS/Code Puppy");
    let tool = CommandLineTool::new(&program, folder.clone(), move || Some(looks_in.clone()));
    let ports = SystemPorts { command_line: Some(Arc::new(tool)), ..SystemPorts::default() };
    let mut desktop = Desktop::new("command", ports);
    let entry = |desktop: &Desktop| desktop.host.command_line().unwrap();
    assert_eq!(entry(&desktop), CommandLineEntry::Unread);
    desktop.host.look_at_command_line(desktop.window);
    desktop.settles();
    assert_eq!(entry(&desktop), CommandLineEntry::Found(Ok(CommandLineState::Missing)));

    let installs = |desktop: &mut Desktop| {
        desktop.host.install_command_line(desktop.window);
        assert_eq!(entry(desktop), CommandLineEntry::Installing);
        desktop.settles();
        entry(desktop)
    };
    let ready = CommandLineEntry::Found(Ok(CommandLineState::Ready { file: file.clone(), on_path: Some(true) }));
    assert_eq!(installs(&mut desktop), ready);
    assert!(fs::read_to_string(&file).unwrap().contains("Code Puppy.app"));

    fs::write(&file, "echo mine").unwrap();
    assert_eq!(installs(&mut desktop), CommandLineEntry::Found(Ok(CommandLineState::Taken(file.clone()))));
    assert_eq!(fs::read_to_string(&file).unwrap(), "echo mine");

    fs::remove_file(&file).unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o500)).unwrap();
    assert_eq!(installs(&mut desktop), CommandLineEntry::NotInstalled(SystemFailure::NotPermitted));
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(installs(&mut desktop), ready, "it can be tried again");
}

/// The same from its row on the page 运行环境.
#[cfg(target_os = "macos")]
#[test]
fn the_command_for_a_terminal_is_installed_from_its_row() {
    const INSTALL: &str = "settings/command-line-install";
    let home = TempRoot::new("command-row", BuildChannel::Dev);
    let folder = home.path.join(".local/bin");
    let program = home.path.join("Code Puppy.app/Contents/MacOS/Code Puppy");
    let is_silent = Arc::new(AtomicBool::new(false));
    let shell = Arc::clone(&is_silent);
    let said = move || (!shell.load(Ordering::SeqCst)).then(|| String::from("/usr/bin"));
    let tool = CommandLineTool::new(&program, folder.clone(), said);
    let ports = SystemPorts { command_line: Some(Arc::new(tool)), ..SystemPorts::default() };
    let mut desktop = Desktop::new("command-row-root", ports);
    let shows = |desktop: &Desktop, words: &str| {
        let elements = desktop.rt.elements();
        elements.iter().any(|part| part.text.as_deref() == Some(words) || part.label.as_deref() == Some(words))
    };
    desktop.runs(Command::SurfaceSettings);
    press_only(&mut desktop.rt, "settings/tab-runtimes");
    desktop.settles();
    assert!(shows(&desktop, "在终端里使用 Code Puppy") && shows(&desktop, "未安装"));
    press_only(&mut desktop.rt, INSTALL);
    desktop.settles();
    let file = folder.join(COMMAND);
    let not_on_path = format!("已装到 {}；把 ~/.local/bin 加进 PATH 后可在终端里输入 codepuppy", file.display());
    for words in ["命令行工具已就绪", "就绪", &not_on_path] {
        assert!(shows(&desktop, words), "{words}");
    }
    assert!(element(&desktop.rt, INSTALL).is_none());

    // The shell does not say where it looks this time: the user is not told to change that.
    is_silent.store(true, Ordering::SeqCst);
    press_only(&mut desktop.rt, "settings/tab-general");
    press_only(&mut desktop.rt, "settings/tab-runtimes");
    desktop.settles();
    assert_eq!((shows(&desktop, "就绪"), shows(&desktop, &not_on_path)), (true, false));

    // The file of somebody else is named, and there is nothing to press.
    std::fs::write(&file, "echo mine").unwrap();
    press_only(&mut desktop.rt, "settings/tab-general");
    press_only(&mut desktop.rt, "settings/tab-runtimes");
    desktop.settles();
    assert!(shows(&desktop, &format!("{} 已被别的程序占用，没有覆盖", file.display())));
    assert!(element(&desktop.rt, INSTALL).is_none());
}

#[test]
fn a_system_without_such_a_command_has_nothing_to_show() {
    let mut desktop = Desktop::new("command-none", SystemPorts::default());
    desktop.host.look_at_command_line(desktop.window);
    desktop.host.install_command_line(desktop.window);
    desktop.settles();
    assert_eq!((desktop.host.command_line(), desktop.says()), (None, None));
}
