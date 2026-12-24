//! Folders and files as the user of the workspace page has them: chosen in the dialog of the system, gone
//! back to from the list, handed to another application, copied elsewhere and opened from a link of an
//! answer. Real files on this disk; only what would show something on the screen is recorded instead.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/entrypoints.rs"]
mod entrypoints;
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

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use codepuppy_contracts::system::SystemFailure;
use codepuppy_desktop::{DesktopHost, HostError, Surface, UserFiles, WindowShell};
use codepuppy_platform::system::files::{SystemFiles, SystemFilesPort};
use codepuppy_ui::host::{Env, FileDialogKind, Key, Mods, Runtime};
use codepuppy_ui::{Message, Node, link_key};

use crate::entrypoints::*;
use crate::support::*;

const EDITOR: &str = "com.microsoft.VSCode";

/// The applications of this computer. They are only written down; copies are real.
#[derive(Default)]
struct Applications {
    given: Mutex<Vec<(PathBuf, String)>>,
    /// Why the next one does not take its file.
    refuses: Mutex<Vec<SystemFailure>>,
}

impl Applications {
    fn take(&self, path: &Path, by: &str) -> Result<(), SystemFailure> {
        self.given.lock().unwrap().push((path.to_owned(), by.to_owned()));
        self.refuses.lock().unwrap().pop().map_or(Ok(()), Err)
    }

    fn given(&self) -> Vec<(PathBuf, String)> {
        std::mem::take(&mut *self.given.lock().unwrap())
    }
}

impl SystemFilesPort for Applications {
    fn open(&self, path: &Path, with: Option<&str>) -> Result<(), SystemFailure> {
        self.take(path, with.unwrap_or("the default one"))
    }

    fn reveal(&self, path: &Path) -> Result<(), SystemFailure> {
        self.take(path, "the file manager")
    }

    fn save_copy(&self, from: &Path, to: &Path) -> Result<(), SystemFailure> {
        SystemFiles::default().save_copy(from, to)
    }
}

struct Desktop {
    world: World,
    applications: Arc<Applications>,
}

impl Desktop {
    fn new(name: &str) -> Desktop {
        Desktop { world: World::new(name), applications: Arc::default() }
    }

    /// The folder for whoever has no project. Nobody made it yet.
    fn default_folder(&self) -> PathBuf {
        fs::canonicalize(self.world.folder.path.parent().unwrap())
            .unwrap()
            .join(format!("{}-home/code-puppy", self.world.folder.path.file_name().unwrap().to_str().unwrap()))
    }

    /// The application, on the page `surface`, with the folder of the last run or `folder`.
    fn start(&self, folder: bool, surface: Surface) -> (DesktopHost, Runtime<WindowShell>) {
        let mut composed = self.world.compose();
        composed.environment.user_files =
            UserFiles { system: Some(self.applications.clone()), default_folder: Some(self.default_folder()) };
        let host = composed.desktop_host(self.world.config(folder.then(|| self.world.directory())));
        let rt = opened(host.open_window(surface).headless((1280.0, 2400.0), Env::new(false, 2.0)));
        (host, rt)
    }

    fn real(&self, name: &str) -> PathBuf {
        PathBuf::from(self.world.directory().as_str()).join(name)
    }
}

fn error(rt: &Runtime<WindowShell>) -> Option<HostError> {
    host_of(rt).job_error(id_of(rt))
}

fn refused(message: Message) -> Option<HostError> {
    Some(HostError::OperationRefused(message))
}

fn directory(rt: &Runtime<WindowShell>) -> Option<PathBuf> {
    Some(PathBuf::from(host_of(rt).chat(id_of(rt))?.directory.as_str()))
}

/// The dialog of the system that is open: what it is for, where it begins and the name it proposes.
fn dialog(rt: &mut Runtime<WindowShell>) -> (FileDialogKind, Option<PathBuf>, Option<String>) {
    until(rt, "the dialog", |rt| rt.file_dialog().is_some());
    let (kind, options) = rt.file_dialog().unwrap();
    (kind, options.directory.clone(), options.file_name.clone())
}

/// Closes the dialog that is open with `answer`; `None` is its cancel button.
fn answer(rt: &mut Runtime<WindowShell>, answer: Option<&Path>) {
    rt.resolve_file_dialog(answer.map(Path::to_owned)).unwrap();
    refresh(rt);
}

/// The folders the page lists.
fn folders(rt: &Runtime<WindowShell>) -> Vec<String> {
    match node(rt, feature_workspace::FOLDERS_KEY) {
        Some(Node::Listbox { choices, .. }) => choices.iter().map(label).collect(),
        shown => panic!("{shown:?}"),
    }
}

fn label(choice: &codepuppy_ui::Choice) -> String {
    codepuppy_ui::render::choice_text(choice, &codepuppy_ui::I18nCatalog::new(codepuppy_ui::Locale::EnUs))
}

/// The key that opens a project asks the system for the folder, a new chat begins in the one that was
/// chosen, and the folders worked in are there to go back to, also after a restart.
#[test]
fn a_folder_is_chosen_in_the_dialog_of_the_system_and_gone_back_to_from_the_list() {
    let desktop = Desktop::new("files-folders");
    let (default, project) = (desktop.default_folder(), desktop.real(""));
    let project = project.parent().unwrap().join(project.file_name().unwrap());
    let other = project.join("other");
    fs::create_dir(&other).unwrap();
    let (host, mut rt) = desktop.start(false, Surface::Models);
    assert!(!default.exists(), "nobody asked for a folder yet");

    // Nothing was chosen: nothing changes, and nothing is said.
    key(&mut rt, Key::Command('o'), Mods::CMD);
    assert_eq!(dialog(&mut rt), (FileDialogKind::Folder, Some(default.clone()), None));
    assert!(default.is_dir(), "the dialog begins there");
    // A second press opens no second dialog and says no failure.
    key(&mut rt, Key::Command('o'), Mods::CMD);
    answer(&mut rt, None);
    assert!(rt.file_dialog().is_none());
    assert_eq!((directory(&rt), rt.state.window(), error(&rt)), (None, id_of(&rt), None));
    assert_eq!(host.window(id_of(&rt)).unwrap().surface, Surface::Models);

    key(&mut rt, Key::Command('o'), Mods::CMD);
    dialog(&mut rt);
    answer(&mut rt, Some(&project));
    until(&mut rt, "the project", |rt| directory(rt).as_ref() == Some(&project));
    assert_eq!(host.window(id_of(&rt)).unwrap().surface, Surface::Conversation, "a new chat begins in it");

    // Another one from the page of the folders, which stays.
    go(&mut rt, Surface::Workspace);
    press(&mut rt, "workspace/switch");
    let name = |path: &Path| path.file_name().unwrap().to_str().unwrap().to_owned();
    let default_label = String::from("Code Puppy · Default workspace");
    until(&mut rt, "the list", |rt| folders(rt).len() == 2);
    assert_eq!(folders(&rt), [default_label.clone(), name(&project)]);
    press(&mut rt, "workspace/open-project");
    dialog(&mut rt);
    answer(&mut rt, Some(&other));
    until(&mut rt, "the other folder", |rt| directory(rt).as_ref() == Some(&other));
    assert_eq!(host.window(id_of(&rt)).unwrap().surface, Surface::Workspace);

    // One that is gone: the window says so and stays where it is.
    let gone = project.join("gone");
    press(&mut rt, "workspace/switch");
    press(&mut rt, "workspace/open-project");
    dialog(&mut rt);
    answer(&mut rt, Some(&gone));
    until(&mut rt, "the refusal", |rt| matches!(error(rt), Some(HostError::Workspace(_))));
    assert_eq!(directory(&rt).as_ref(), Some(&other));
    drop((rt, host));

    // The next start is in the last one and knows them all.
    let (_host, mut rt) = desktop.start(false, Surface::Workspace);
    until(&mut rt, "the last folder", |rt| directory(rt).as_ref() == Some(&other));
    press(&mut rt, "workspace/switch");
    until(&mut rt, "the list", |rt| folders(rt).len() == 3);
    assert_eq!(folders(&rt), [default_label.clone(), name(&other), name(&project)]);
    choose(&mut rt, feature_workspace::FOLDER_OPTION_KEY, &name(&project));
    until(&mut rt, "the first folder", |rt| directory(rt).as_ref() == Some(&project));

    // The default one is made again when it is gone, and is no second entry once it was used.
    fs::remove_dir(&default).unwrap();
    press(&mut rt, "workspace/switch");
    choose(&mut rt, feature_workspace::FOLDER_OPTION_KEY, &default_label);
    until(&mut rt, "the default folder", |rt| directory(rt).as_ref() == Some(&default));
    press(&mut rt, "workspace/switch");
    until(&mut rt, "the list", |rt| folders(rt).first() == Some(&default_label));
    assert_eq!(folders(&rt), [default_label.clone(), name(&project), name(&other)]);

    // Something else in its place stays what it is, and another folder can be chosen.
    choose(&mut rt, feature_workspace::FOLDER_OPTION_KEY, &name(&project));
    until(&mut rt, "the first folder", |rt| directory(rt).as_ref() == Some(&project));
    fs::remove_dir(&default).unwrap();
    fs::write(&default, "a file").unwrap();
    press(&mut rt, "workspace/switch");
    choose(&mut rt, feature_workspace::FOLDER_OPTION_KEY, &default_label);
    until(&mut rt, "the refusal", |rt| error(rt) == refused(Message::WorkspaceDefaultFolderFailed));
    assert_eq!(fs::read_to_string(&default).unwrap(), "a file");
    press(&mut rt, "workspace/open-project");
    assert_eq!(dialog(&mut rt), (FileDialogKind::Folder, None, None), "it opens all the same");
    answer(&mut rt, None);
    fs::remove_dir_all(default.parent().unwrap()).unwrap();
}

/// The file of the preview goes to the application that is meant, shows in its folder and is copied where
/// the user says. Whatever keeps the system from it is said.
#[test]
fn the_file_of_the_preview_goes_to_an_application_to_its_folder_and_to_a_copy() {
    let desktop = Desktop::new("files-hand-on");
    let folder = desktop.world.folder.path.clone();
    fs::write(folder.join("main.rs"), "fn main() {}\n").unwrap();
    fs::write(folder.join("table.csv"), "a,b\n").unwrap();
    fs::write(folder.join("film.bin"), [0_u8, 1, 2]).unwrap();
    let (_host, mut rt) = desktop.start(true, Surface::Workspace);
    until(&mut rt, "the files", |rt| offers(rt, "workspace/file", "main.rs").is_some());
    let applications = &desktop.applications;
    let taken = |rt: &mut Runtime<WindowShell>, button: &str| {
        press(rt, button);
        refresh(rt);
        applications.given()
    };
    let by = |name: &str, application: &str| (desktop.real(name), application.to_owned());
    assert!(element(&rt, "workspace/file-open-with").is_none(), "there is no file yet");

    choose(&mut rt, "workspace/file", "main.rs");
    until(&mut rt, "the text", |rt| node(rt, "workspace/preview-text").is_some());
    assert_eq!(taken(&mut rt, "workspace/file-open-with"), [by("main.rs", "the default one")]);
    assert_eq!(taken(&mut rt, "workspace/file-reveal"), [by("main.rs", "the file manager")]);

    // Text goes to the editor of the settings, or to the default application when that one is gone.
    go(&mut rt, Surface::Settings);
    fill(&mut rt, "settings/open-files-with", EDITOR);
    press(&mut rt, "settings/open-files-with-apply");
    go(&mut rt, Surface::Workspace);
    assert_eq!(taken(&mut rt, "workspace/file-open-with"), [by("main.rs", EDITOR)]);
    applications.refuses.lock().unwrap().push(SystemFailure::Gone);
    let given = taken(&mut rt, "workspace/file-open-with");
    assert_eq!((given, error(&rt)), (vec![by("main.rs", EDITOR), by("main.rs", "the default one")], None));
    choose(&mut rt, "workspace/file", "table.csv");
    until(&mut rt, "the table", |rt| node(rt, "workspace/preview-text").is_some());
    assert_eq!(taken(&mut rt, "workspace/file-open-with"), [by("table.csv", "the default one")]);

    // What has no preview can be opened all the same.
    choose(&mut rt, "workspace/file", "film.bin");
    until(&mut rt, "no preview", |rt| node(rt, "workspace/preview-unsupported").is_some());
    applications.refuses.lock().unwrap().push(SystemFailure::Unsupported);
    assert_eq!(taken(&mut rt, "workspace/file-open-with"), [by("film.bin", "the default one")]);
    assert_eq!(error(&rt), refused(Message::WorkspaceFileNoApplication));

    // A copy: closed without a place, in a place, and in one that takes nothing.
    let copy = desktop.default_folder().parent().unwrap().join("copy.bin");
    fs::create_dir_all(copy.parent().unwrap()).unwrap();
    press(&mut rt, "workspace/file-save-copy");
    assert_eq!(dialog(&mut rt), (FileDialogKind::Save, None, Some(String::from("film.bin"))));
    answer(&mut rt, None);
    assert_eq!((copy.exists(), error(&rt)), (false, None));
    press(&mut rt, "workspace/file-save-copy");
    dialog(&mut rt);
    answer(&mut rt, Some(&copy));
    refresh(&mut rt);
    assert_eq!((fs::read(&copy).unwrap(), error(&rt)), (vec![0, 1, 2], None));
    press(&mut rt, "workspace/file-save-copy");
    dialog(&mut rt);
    answer(&mut rt, Some(&copy.join("below a file")));
    until(&mut rt, "the refusal", |rt| error(rt) == refused(Message::WorkspaceFileCopyRefused));

    // A program that took the place of the file is not started.
    fs::remove_file(folder.join("film.bin")).unwrap();
    fs::create_dir(folder.join("film.bin")).unwrap();
    assert_eq!(taken(&mut rt, "workspace/file-open-with"), []);
    until(&mut rt, "the refusal", |rt| matches!(error(rt), Some(HostError::Workspace(_))));
    press(&mut rt, "workspace/file-save-copy");
    refresh(&mut rt);
    assert!(rt.file_dialog().is_none() && error(&rt).is_some(), "there is nothing to copy");
    fs::remove_dir_all(copy.parent().unwrap()).unwrap();
}

/// A link of an answer opens the browser, or the file of the folder in the preview. Anything else opens
/// nothing, and the window says so.
#[test]
fn a_link_of_an_answer_opens_the_browser_or_a_file_of_the_folder_and_nothing_else() {
    let desktop = Desktop::new("files-links");
    fs::create_dir(desktop.world.folder.path.join("docs")).unwrap();
    fs::write(desktop.world.folder.path.join("docs/报告 1.md"), "# 报告\n").unwrap();
    let (host, mut rt) = desktop.start(true, Surface::Conversation);
    ready_to_chat(&desktop.world, &mut rt, "acct_links");
    let session = send(&desktop.world, &mut rt, "写报告");
    let whole = desktop.real("docs/none.md");
    let said = format!(
        "见 [报告](docs/%E6%8A%A5%E5%91%8A%201.md#top)、[网站](https://example.com/a?b=1)、[别处](/etc/passwd)、\
         [脚本](javascript:alert(1))、[上面](#top) 和 [没有]({})",
        whole.display()
    );
    desktop.world.engine.say(&session, &said);
    let shown = "见 报告、网站、别处、脚本、上面 和 没有";
    until(&mut rt, "the answer", |rt| shows(rt, shown));
    let row = drawn(&rt).into_iter().find(|(_, text)| text == shown).unwrap().0;
    let press_link = |rt: &mut Runtime<WindowShell>, index: usize| {
        press(rt, &link_key(&row, index));
        refresh(rt);
    };

    press_link(&mut rt, 1);
    assert_eq!((rt.take_url_requests(), error(&rt)), (vec![String::from("https://example.com/a?b=1")], None));
    for (index, said) in
        [(2, refused(Message::WorkspaceLinkOutside)), (4, None), (3, refused(Message::WorkspaceLinkOutside))]
    {
        press_link(&mut rt, index);
        assert_eq!((error(&rt), rt.take_url_requests().len()), (said, 0), "link {index}");
        assert_eq!(host.window(id_of(&rt)).unwrap().surface, Surface::Conversation);
    }

    press_link(&mut rt, 0);
    until(&mut rt, "the report", |rt| {
        matches!(node(rt, "workspace/preview-text"), Some(Node::Text { text, .. }) if text == "# 报告\n")
            || text_of(rt, "workspace/preview-text").as_deref() == Some("# 报告\n")
    });
    assert_eq!(error(&rt), None);
    go(&mut rt, Surface::Conversation);
    until(&mut rt, "the answer", |rt| shows(rt, shown));
    press_link(&mut rt, 5);
    until(&mut rt, "that it is gone", |rt| {
        says(rt, "workspace/preview-failed") == Some(Message::WorkspaceFileGone.key())
    });
    assert!(desktop.applications.given().is_empty());
}
