//! Scenario (`data.backup`): the menu 数据 copies the chats, opens the folder of the copies and leads to where
//! data is cleared. The host is the production one on a data root of its own; the database is a real one, and
//! what opens or shows a file only takes a note.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/told.rs"]
mod told;
#[path = "../support/wave2.rs"]
mod wave2;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command as Program, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::WindowId;
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::system::SystemFailure;
use codepuppy_desktop::{
    CompositionProfile, DesktopHost, HostConfig, HostError, Notices, Surface, UserFiles, WindowShell,
};
use codepuppy_platform::system::editors::InstalledEditor;
use codepuppy_platform::system::files::{CopyPlace, Handed, SystemFilesPort};
use codepuppy_ui::host::{FileDialogKind, Runtime};
use codepuppy_ui::{Command, Locale, Message};
use production::{CountingEngine, Outside, open_drawn, poll_until};
use support::TempRoot;
use told::Told;

/// Opens and shows nothing, and notes what it was to.
#[derive(Default)]
struct Folders {
    /// Runs before the next one is opened, which keeps the lane from what comes after it.
    before_opening: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    opened: Mutex<Vec<PathBuf>>,
    shown: Mutex<Vec<PathBuf>>,
}

fn own(handed: Handed<'_>) -> PathBuf {
    let Handed::Own(path) = handed else { panic!("{handed:?} is nothing of the application") };
    assert!(path.exists(), "{} is not there", path.display());
    path.to_owned()
}

impl SystemFilesPort for Folders {
    fn editors(&self) -> Vec<InstalledEditor> {
        Vec::new()
    }

    fn open(&self, handed: Handed<'_>, with: Option<&str>) -> Result<(), SystemFailure> {
        assert_eq!(with, None);
        let before = self.before_opening.lock().unwrap().take();
        before.into_iter().for_each(|before| before());
        self.opened.lock().unwrap().push(own(handed));
        Ok(())
    }

    fn look(&self, _: Handed<'_>) -> Result<(), SystemFailure> {
        panic!("nothing looks at a file here")
    }

    fn reveal(&self, handed: Handed<'_>) -> Result<(), SystemFailure> {
        self.shown.lock().unwrap().push(own(handed));
        Ok(())
    }

    fn save_copy(&self, _: Handed<'_>, _: &CopyPlace) -> Result<(), SystemFailure> {
        panic!("nothing copies a file here")
    }
}

const SQLITE: &str = "/usr/bin/sqlite3";

/// Has a database open and a chat in it that is not in the file yet, as an engine has.
struct Writer(Child);

impl Writer {
    fn of(database: &Path) -> Self {
        let mut writer = Program::new(SQLITE);
        let mut writer = writer.arg(database).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let says = "PRAGMA journal_mode = wal; CREATE TABLE session (title TEXT);
            INSERT INTO session VALUES ('第一条对话'); SELECT 'written';\n";
        writer.stdin.as_mut().unwrap().write_all(says.as_bytes()).unwrap();
        let mut lines = BufReader::new(writer.stdout.as_mut().unwrap()).lines().map(Result::unwrap);
        assert!(lines.any(|line| line == "written"));
        Self(writer)
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

struct Desktop {
    root: TempRoot,
    outside: Outside,
    folders: Arc<Folders>,
    host: DesktopHost,
    window: WindowId,
    rt: Runtime<WindowShell>,
}

impl Desktop {
    fn new(name: &str) -> Self {
        let (root, outside) = (TempRoot::new(name, BuildChannel::Dev), Outside::new(CountingEngine::managed()));
        let folders = Arc::<Folders>::default();
        let mut composed = outside.compose(&root, CompositionProfile::Production).unwrap();
        composed.environment.user_files = UserFiles { system: Some(folders.clone()), default_folder: None };
        let host = composed.desktop_host(HostConfig { locale: Locale::ZhCn, ..outside.config() });
        let (window, rt) = open_drawn(&host, Surface::Conversation);
        Self { root, outside, folders, host, window, rt }
    }

    fn database(&self) -> PathBuf {
        self.root.path.join("opencode/data/opencode/opencode.db")
    }

    /// The engine kept a chat. It has its database open for as long as this lives.
    fn keeps_a_chat(&self) -> Writer {
        fs::create_dir_all(self.database().parent().unwrap()).unwrap();
        Writer::of(&self.database())
    }

    /// The menu runs `command`, and what it began has ended.
    fn runs(&mut self, command: Command) {
        self.host.run_command(self.window, command).unwrap();
        self.settles();
    }

    /// What was pressed or chosen has begun and has ended, and the window shows it.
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

    fn says(&self) -> Option<HostError> {
        self.host.job_error(self.window)
    }

    fn shows(&self, text: &str) -> bool {
        self.rt.elements().iter().any(|element| element.text.as_deref() == Some(text))
    }

    fn backups(&self) -> Vec<PathBuf> {
        let folder = fs::read_dir(self.root.path.join("state/backups")).into_iter().flatten();
        folder.map(|copy| copy.unwrap().path()).collect()
    }
}

fn chats_in(database: &Path) -> String {
    let titles = Program::new(SQLITE).arg(database).arg("SELECT title FROM session").output().unwrap();
    String::from_utf8(titles.stdout).unwrap()
}

const fn refused(why: Message) -> Option<HostError> {
    Some(HostError::OperationRefused(why))
}

#[test]
fn the_menu_copies_the_chats_into_the_folder_of_the_backups_and_opens_that() {
    let mut desktop = Desktop::new("chats-backup");
    let told = Arc::<Told>::default();
    desktop.host.notify_by(Notices { port: told.clone(), clicks: Arc::default() });
    desktop.runs(Command::BackUpChats);
    assert_eq!(desktop.says(), refused(Message::ChatsNothingToCopy));
    // The folder can be opened before there is a copy.
    desktop.runs(Command::OpenBackups);
    let folder = desktop.root.path.join("state/backups");
    assert_eq!(*desktop.folders.opened.lock().unwrap(), std::slice::from_ref(&folder));

    let _engine = desktop.keeps_a_chat();
    desktop.runs(Command::BackUpChats);
    assert!(desktop.shows("备份完成"), "it is said in the window");
    let [copy] = desktop.backups().try_into().unwrap();
    assert_eq!(chats_in(&copy), "第一条对话\n", "also what the engine has not written into the file yet");
    desktop.settles();
    let [notice] = std::mem::take(&mut *told.notices.lock().unwrap()).try_into().unwrap();
    let place = copy.display().to_string();
    assert_eq!(
        (notice.title, notice.body, notice.sound),
        (String::from("备份完成"), place, true),
        "nothing else sounds"
    );
}

#[test]
fn an_export_goes_where_the_user_says_and_is_shown_there() {
    let mut desktop = Desktop::new("chats-export");
    desktop.runs(Command::ExportChats);
    assert_eq!(desktop.says(), refused(Message::ChatsNothingToCopy));
    assert!(desktop.rt.file_dialog().is_none(), "nobody is asked where nothing is to go");

    let engine = desktop.keeps_a_chat();
    desktop.runs(Command::ExportChats);
    let (kind, options) = desktop.rt.file_dialog().expect("the window of the system");
    assert_eq!((kind, options.title.as_str()), (FileDialogKind::Save, "导出会话数据库"));
    let name = options.file_name.clone().unwrap();
    assert!(name.starts_with("opencode-export-20") && name.ends_with(".db"), "{name}");
    assert!(options.directory.as_ref().unwrap().ends_with("Downloads"));

    let place = desktop.outside.folder.path.join("对话.db");
    desktop.rt.resolve_file_dialog(Some(place.clone())).unwrap();
    desktop.settles();
    assert_eq!(chats_in(&place), "第一条对话\n");
    assert_eq!(*desktop.folders.shown.lock().unwrap(), std::slice::from_ref(&place));
    assert!(desktop.backups().is_empty(), "it is no backup");

    // Closed without a place.
    desktop.runs(Command::ExportChats);
    desktop.rt.resolve_file_dialog(None).unwrap();
    desktop.settles();
    assert_eq!((desktop.says(), desktop.folders.shown.lock().unwrap().len()), (None, 1));

    // The chats were gone before the user said where, in the place of the first export.
    desktop.runs(Command::ExportChats);
    drop(engine);
    fs::remove_file(desktop.database()).unwrap();
    desktop.rt.resolve_file_dialog(Some(place.clone())).unwrap();
    desktop.settles();
    assert_eq!(desktop.says(), refused(Message::ChatsNothingToCopy));
    assert_eq!(chats_in(&place), "第一条对话\n");
}

/// The user agreed to replace what the dialog showed them, and nothing that came there since.
#[test]
fn an_export_leaves_what_another_program_put_there_meanwhile() {
    let mut desktop = Desktop::new("chats-taken");
    let _engine = desktop.keeps_a_chat();
    let place = desktop.outside.folder.path.join("chats.db");
    for shown in [None, Some("what the dialog asked about")] {
        fs::remove_file(&place).ok();
        shown.into_iter().for_each(|shown| fs::write(&place, shown).unwrap());
        desktop.runs(Command::ExportChats);
        // The lane is at something else until the other program was there.
        let (goes_on, waits) = std::sync::mpsc::channel::<()>();
        *desktop.folders.before_opening.lock().unwrap() = Some(Box::new(move || waits.recv().unwrap()));
        desktop.host.run_command(desktop.window, Command::OpenBackups).unwrap();
        desktop.rt.resolve_file_dialog(Some(place.clone())).unwrap();
        desktop.redraw();
        fs::write(place.with_extension("new"), "theirs").unwrap();
        fs::rename(place.with_extension("new"), &place).unwrap();
        goes_on.send(()).unwrap();
        desktop.settles();
        assert_eq!(desktop.says(), refused(Message::WorkspaceFileCopyTaken), "{shown:?}");
        assert_eq!(fs::read_to_string(&place).unwrap(), "theirs", "{shown:?}");
        assert!(desktop.folders.shown.lock().unwrap().is_empty());
    }

    // The dialog has asked about it now.
    desktop.runs(Command::ExportChats);
    desktop.rt.resolve_file_dialog(Some(place.clone())).unwrap();
    desktop.settles();
    assert_eq!((desktop.says(), chats_in(&place)), (None, String::from("第一条对话\n")));
}

/// Another program saves under the very name the copy is about to take, as soon as something stands there.
#[test]
fn what_another_program_saves_at_the_moment_of_an_export_is_not_replaced() {
    let mut desktop = Desktop::new("chats-same-moment");
    let _engine = desktop.keeps_a_chat();
    let place = desktop.outside.folder.path.join("chats.db");
    let theirs = place.with_extension("new");
    let mut gone = 0;
    for _ in 0..200 {
        fs::remove_file(&place).ok();
        fs::write(&theirs, "theirs").unwrap();
        desktop.runs(Command::ExportChats);
        let other = std::thread::spawn({
            let (place, theirs) = (place.clone(), theirs.clone());
            move || {
                let until = Instant::now() + Duration::from_secs(10);
                while !place.exists() {
                    assert!(Instant::now() < until, "nothing came to the place");
                }
                fs::rename(theirs, place).unwrap();
            }
        });
        desktop.rt.resolve_file_dialog(Some(place.clone())).unwrap();
        desktop.settles();
        other.join().unwrap();
        gone += usize::from(fs::read(&place).unwrap() != b"theirs");
    }
    assert_eq!(gone, 0, "of 200 files of the other program");
    let left = fs::read_dir(&desktop.outside.folder.path).unwrap().count();
    assert_eq!(left, 1, "nothing it began is left");
}

/// A copy of a damaged database would be believed.
#[test]
fn a_copy_that_is_not_whole_is_not_kept_and_said() {
    let mut desktop = Desktop::new("chats-damaged");
    fs::create_dir_all(desktop.database().parent().unwrap()).unwrap();
    fs::write(desktop.database(), "no database at all, and longer than its header is\n".repeat(20)).unwrap();
    desktop.runs(Command::BackUpChats);
    assert_eq!((desktop.says(), desktop.backups()), (refused(Message::ChatsNotBackedUp), Vec::new()));

    let place = desktop.outside.folder.path.join("chats.db");
    for there in [None, Some("what the user has there")] {
        there.into_iter().for_each(|there| fs::write(&place, there).unwrap());
        desktop.runs(Command::ExportChats);
        desktop.rt.resolve_file_dialog(Some(place.clone())).unwrap();
        desktop.settles();
        assert_eq!(desktop.says(), refused(Message::ChatsNotExported), "{there:?}");
        assert_eq!(fs::read_to_string(&place).ok().as_deref(), there);
        assert!(desktop.folders.shown.lock().unwrap().is_empty(), "{there:?}");
    }
}

#[test]
fn the_menu_leads_to_where_data_is_cleared() {
    let mut desktop = Desktop::new("chats-clear");
    desktop.runs(Command::ClearData);
    for button in ["app/clear-dialog:credentials", "app/clear-dialog:data"] {
        assert!(desktop.rt.find(button).is_some(), "{button} is not there");
    }
    assert!(desktop.root.path.exists());
}
