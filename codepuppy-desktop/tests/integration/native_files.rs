//! Folders and files as the user of the workspace page has them: chosen in the dialog of the system, gone
//! back to from the list, handed to another application, copied elsewhere and opened from a link of an
//! answer. Real files on this disk; only what would show something on the screen is recorded instead.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/home.rs"]
mod home;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/processes.rs"]
mod processes;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/rail.rs"]
mod rail;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::system::SystemFailure;
use codepuppy_desktop::{DesktopHost, HostError, Surface, UserFiles, WindowShell};
use codepuppy_platform::system::editors::InstalledEditor;
use codepuppy_platform::system::files::{CopyPlace, Handed, SystemFiles, SystemFilesPort};
use codepuppy_preview::{CancellationToken, ContentKind, PictureJob, PreviewRequestId, PreviewStatus};
use codepuppy_ui::components::{CodeView, Markdown, Picture, PreviewPicture, open_key, panel_key};
use codepuppy_ui::host::{CopyError, Env, FileDialogKind, Key, Mods, Runtime};
use codepuppy_ui::{Message, Node, list_item_key};
use feature_conversation::FeatureAction as ConversationAction;
use feature_workspace::{FeatureAction as WorkspaceAction, READ_AS_KEY, WorkspaceTab};
use serde_json::{Value, json};

use crate::entrypoints::*;
use crate::packages::repo;
use crate::processes::Started;
use crate::support::*;

/// Has the operating system hand over the link to the chat `session` of the open folder.
fn open_chat(world: &World, rt: &Runtime<WindowShell>, session: &str) {
    let directory = world.directory().as_str().replace('/', "%2F");
    host_of(rt).ingest_deep_link(&format!("codepuppy://chat?directory={directory}&session={session}")).unwrap();
}

const EDITOR: &str = "com.microsoft.VSCode";

/// The applications of this computer. They are only written down; copies are real.
#[derive(Default)]
struct Applications {
    given: Mutex<Vec<(PathBuf, String)>>,
    /// Why the next one does not take its file.
    refuses: Mutex<Vec<SystemFailure>>,
    /// What another program does before the next copy is made.
    before_a_copy: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Applications {
    /// Each is a file of the workspace and handed over as one, so that nothing else in its place goes along;
    /// but for the configuration, which is the application's own, and the folder of the memories, the user's own.
    fn take(&self, handed: Handed<'_>, by: &str) -> Result<(), SystemFailure> {
        let file = match handed {
            Handed::OfWorkspace { workspace, file } => workspace.join(file),
            Handed::Own(path) if path.ends_with("config.jsonc") || path.ends_with("Memory") => path.to_owned(),
            Handed::Own(_) => panic!("{handed:?} goes to {by}"),
        };
        self.given.lock().unwrap().push((file, by.to_owned()));
        self.refuses.lock().unwrap().pop().map_or(Ok(()), Err)
    }

    fn given(&self) -> Vec<(PathBuf, String)> {
        std::mem::take(&mut *self.given.lock().unwrap())
    }
}

impl SystemFilesPort for Applications {
    fn editors(&self) -> Vec<InstalledEditor> {
        vec![InstalledEditor { id: EDITOR, name: "Visual Studio Code", icon: None }]
    }

    fn open(&self, handed: Handed<'_>, with: Option<&str>) -> Result<(), SystemFailure> {
        self.take(handed, with.unwrap_or("the default one"))
    }

    fn look(&self, handed: Handed<'_>) -> Result<(), SystemFailure> {
        self.take(handed, "quick look")
    }

    fn reveal(&self, handed: Handed<'_>) -> Result<(), SystemFailure> {
        self.take(handed, "the file manager")
    }

    fn save_copy(&self, from: Handed<'_>, to: &CopyPlace) -> Result<(), SystemFailure> {
        if let Some(act) = self.before_a_copy.lock().unwrap().take() {
            act();
        }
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

/// The user broke the configuration by hand: home says that it has no effect and why, and so does the page that lists
/// what they have in it, in the same words. It opens there and in the settings with their editor. Home also names the
/// parts the engine does not take. Mended, both are quiet again.
#[test]
fn a_configuration_without_effect_is_named_on_home_and_opened() {
    use feature_conversation::CONFIGURATION;
    let desktop = Desktop::new("files-configuration");
    let path = desktop.world.root.compose().layout.path(codepuppy_contracts::layout::LayoutKey::Config).to_owned();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, r#"{"mcp":"#).unwrap();
    let (_host, mut rt) = desktop.start(true, Surface::Conversation);
    let is_named = |rt: &Runtime<WindowShell>| element(rt, CONFIGURATION).is_some();
    until(&mut rt, "the line on home", is_named);
    let says = |rt: &Runtime<WindowShell>, words: &str| {
        rt.elements().iter().any(|info| info.text.as_ref().is_some_and(|text| text.contains(words)))
    };
    let catalog = codepuppy_ui::I18nCatalog::new(codepuppy_ui::Locale::EnUs);
    let why = catalog.filled(Message::ConfigurationNotLoaded, catalog.text(Message::ConfigurationMalformed));
    assert!(says(&rt, &why), "{why}");
    let opened = |rt: &mut Runtime<WindowShell>, button: &str, by: &[&str]| {
        press(rt, button);
        rt.state.host().flush_background();
        let given = desktop.applications.given();
        assert_eq!(given, by.iter().map(|by| (path.clone(), (*by).to_owned())).collect::<Vec<_>>(), "{button}");
        assert_eq!(error(rt), None);
    };
    opened(&mut rt, "home/configuration-open", &["the default one"]);
    // Nothing opens a file of its kind: the user sees where it is.
    desktop.applications.refuses.lock().unwrap().push(SystemFailure::Unsupported);
    opened(&mut rt, "home/configuration-open", &["the default one", "the file manager"]);

    go(&mut rt, Surface::Settings);
    press(&mut rt, "settings/tab-tools");
    until(&mut rt, "the page", |rt| element(rt, "settings/capability-open").is_some());
    opened(&mut rt, "settings/capability-open", &["the default one"]);
    let is_told = |rt: &Runtime<WindowShell>| element(rt, feature_customization::UNREAD_KEY).is_some();
    go(&mut rt, Surface::Customization);
    until(&mut rt, "the line on the page of the extensions", |rt| is_told(rt) && says(rt, &why));
    opened(&mut rt, "customization/configuration-open", &["the default one"]);

    fs::write(&path, r#"{"agent":{"old":{}},"mcp":{"servers":{},"docs":{"url":"https://mcp.example.test"}}}"#).unwrap();
    go(&mut rt, Surface::Conversation);
    let parts = "agent → agents, mcp.docs → mcp.servers.docs";
    let ignored = catalog.filled(Message::ConfigurationPartsIgnored, parts);
    until(&mut rt, "the parts that have no effect", |rt| is_named(rt) && says(rt, &ignored));
    opened(&mut rt, "home/configuration-open", &["the default one"]);

    fs::write(&path, r#"{"mcp":{"servers":{"docs":{"type":"local","command":["docs"],"disabled":true}}}}"#).unwrap();
    go(&mut rt, Surface::Models);
    go(&mut rt, Surface::Conversation);
    until(&mut rt, "a quiet home", |rt| !is_named(rt));
    go(&mut rt, Surface::Customization);
    let docs = feature_customization::written_key(&feature_customization::Written::Connector(String::from("docs")));
    until(&mut rt, "their own connector", |rt| element(rt, &docs).is_some() && !is_told(rt));
}

/// The memories are files in the folder of the user. The button opens it, also before there is a memory.
#[test]
fn the_folder_of_the_memories_is_opened_from_the_settings() {
    let desktop = Desktop::new("files-memories");
    let folder = desktop.default_folder().join("Memory");
    let (_host, mut rt) = desktop.start(false, Surface::Settings);
    press(&mut rt, "settings/tab-memory");
    until(&mut rt, "the page", |rt| element(rt, "settings/memory-empty").is_some());
    assert!(!folder.exists(), "nothing is made before it is needed");
    press(&mut rt, "settings/memory-folder");
    rt.state.host().flush_background();
    assert_eq!(desktop.applications.given(), [(folder.clone(), String::from("the default one"))]);
    assert_eq!((error(&rt), folder.is_dir()), (None, true));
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
    rail::of_folder(&mut rt, Message::WorkspaceSwitchFolder);
    let name = |path: &Path| path.file_name().unwrap().to_str().unwrap().to_owned();
    let default_label = String::from("Code Puppy · Default workspace");
    until(&mut rt, "the list", |rt| folders(rt).len() == 2);
    assert_eq!(folders(&rt), [default_label.clone(), name(&project)]);
    press(&mut rt, "workspace/open-project");
    dialog(&mut rt);
    answer(&mut rt, Some(&other));
    until(&mut rt, "the other folder", |rt| directory(rt).as_ref() == Some(&other));
    assert!(host.shows(id_of(&rt), Surface::Workspace));

    // One that is gone: the window says so and stays where it is.
    let gone = project.join("gone");
    rail::of_folder(&mut rt, Message::WorkspaceSwitchFolder);
    press(&mut rt, "workspace/open-project");
    dialog(&mut rt);
    answer(&mut rt, Some(&gone));
    until(&mut rt, "the refusal", |rt| matches!(error(rt), Some(HostError::Workspace(_))));
    assert_eq!(directory(&rt).as_ref(), Some(&other));
    drop((rt, host));

    // The next start is in the default one and knows them all.
    let (_host, mut rt) = desktop.start(false, Surface::Workspace);
    until(&mut rt, "the default folder", |rt| directory(rt).as_ref() == Some(&default));
    rail::of_folder(&mut rt, Message::WorkspaceSwitchFolder);
    until(&mut rt, "the list", |rt| folders(rt).len() == 3);
    assert_eq!(folders(&rt), [default_label.clone(), name(&other), name(&project)]);
    choose(&mut rt, feature_workspace::FOLDER_OPTION_KEY, &name(&project));
    until(&mut rt, "the first folder", |rt| directory(rt).as_ref() == Some(&project));

    // The default one is made again when it is gone, and is no second entry once it was used.
    fs::remove_dir(&default).unwrap();
    rail::of_folder(&mut rt, Message::WorkspaceSwitchFolder);
    choose(&mut rt, feature_workspace::FOLDER_OPTION_KEY, &default_label);
    until(&mut rt, "the default folder", |rt| directory(rt).as_ref() == Some(&default));
    rail::of_folder(&mut rt, Message::WorkspaceSwitchFolder);
    until(&mut rt, "the list", |rt| folders(rt).first() == Some(&default_label));
    assert_eq!(folders(&rt), [default_label.clone(), name(&project), name(&other)]);

    // Something else in its place stays what it is, and another folder can be chosen.
    choose(&mut rt, feature_workspace::FOLDER_OPTION_KEY, &name(&project));
    until(&mut rt, "the first folder", |rt| directory(rt).as_ref() == Some(&project));
    fs::remove_dir(&default).unwrap();
    fs::write(&default, "a file").unwrap();
    rail::of_folder(&mut rt, Message::WorkspaceSwitchFolder);
    choose(&mut rt, feature_workspace::FOLDER_OPTION_KEY, &default_label);
    until(&mut rt, "the refusal", |rt| error(rt) == refused(Message::WorkspaceDefaultFolderFailed));
    assert_eq!(fs::read_to_string(&default).unwrap(), "a file");
    press(&mut rt, "workspace/open-project");
    assert_eq!(dialog(&mut rt), (FileDialogKind::Folder, None, None), "it opens all the same");
    answer(&mut rt, None);
    fs::remove_dir_all(default.parent().unwrap()).unwrap();
}

/// A folder is the same one whatever it is called, here by way of a link to the user's home. The default one is made
/// when they type it below `~`, and one that the start named stays closed. Only a process of its own can have another
/// home, so the test starts itself again.
#[cfg(unix)]
#[test]
fn a_folder_is_the_same_one_whatever_it_is_called() {
    const INNER: &str = "CODEPUPPY_FILES_LINKED_HOME";
    if std::env::var_os(INNER).is_none() {
        let place = TempRoot::new("files-called", BuildChannel::Dev);
        let [real, link, said] = ["real", "link", "said.txt"].map(|name| place.path.join(name));
        fs::create_dir_all(&real).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let mut inner = Command::new(std::env::current_exe().unwrap());
        inner.args(["--exact", "a_folder_is_the_same_one_whatever_it_is_called", "--nocapture"]).env(INNER, "1");
        let output = fs::File::create(&said).unwrap();
        home::live_in(&mut inner, &link).stdout(output.try_clone().unwrap()).stderr(output);
        let ended = Started(inner.spawn().unwrap()).ended(PATIENCE * 4, || {});
        let said = fs::read_to_string(&said).unwrap();
        assert!(ended.is_some_and(|ended| ended.success()) && said.contains("1 passed"), "{ended:?}\n{said}");
        return;
    }
    let world = World::new("files-called");
    let home = codepuppy_platform::user_home().unwrap();
    let [default, project] = ["code-puppy", "project"].map(|name| fs::canonicalize(&home).unwrap().join(name));
    fs::create_dir(&project).unwrap();
    let start = |named: Option<&str>| {
        let mut composed = world.compose();
        composed.environment.user_files = UserFiles { system: None, default_folder: Some(home.join("code-puppy")) };
        let named = named.map(|name| CanonicalDirectory::new(home.join(name).to_str().unwrap()).unwrap());
        composed.desktop_host(world.config(named))
    };
    let window = |host: &DesktopHost| {
        opened(host.open_window(Surface::Workspace).headless((1280.0, 2400.0), Env::new(false, 2.0)))
    };

    // Something else has the place of the default one, until the user puts it away.
    fs::write(&default, "a file").unwrap();
    let mut rt = window(&start(None));
    until(&mut rt, "the refusal", |rt| error(rt) == refused(Message::WorkspaceDefaultFolderFailed));
    fs::remove_file(&default).unwrap();
    fill(&mut rt, feature_workspace::FOLDER_INPUT_KEY, "~/code-puppy");
    press(&mut rt, "workspace/open-folder");
    until(&mut rt, "the default folder", |rt| directory(rt).as_ref() == Some(&default));
    assert!(default.is_dir());
    drop(rt);

    let host = start(Some("project"));
    let mut rt = window(&host);
    until(&mut rt, "the project", |rt| directory(rt).as_ref() == Some(&project));
    host.workspace_action(id_of(&rt), WorkspaceAction::CloseWorkspace).unwrap();
    let mut beside = window(&host);
    until(&mut beside, "the default folder", |rt| directory(rt).as_ref() == Some(&default));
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
    rail::finds(&mut rt, "main.rs");
    let applications = &desktop.applications;
    let taken = |rt: &mut Runtime<WindowShell>, words: Message| {
        rail::of_file(rt, words);
        refresh(rt);
        applications.given()
    };
    let by = |name: &str, application: &str| (desktop.real(name), application.to_owned());
    assert!(element(&rt, feature_workspace::FILE_MENU_KEY).is_none(), "there is no file yet");

    rail::enter(&mut rt, "main.rs");
    until(&mut rt, "the text", |rt| rail::reads(rt).is_some());
    assert_eq!(taken(&mut rt, Message::WorkspaceFileOpenWith), [by("main.rs", "the default one")]);
    assert_eq!(taken(&mut rt, Message::WorkspaceFileRevealInFinder), [by("main.rs", "the file manager")]);
    assert_eq!(taken(&mut rt, Message::WorkspaceFileQuickLook), [by("main.rs", "quick look")]);

    // Text goes to the editor of the settings, or to the default application when that one is gone.
    go(&mut rt, Surface::Settings);
    press(&mut rt, "settings/open-files-with");
    until(&mut rt, "the editors", |rt| element(rt, "settings/open-files-with#1").is_some());
    press(&mut rt, "settings/open-files-with#1");
    go(&mut rt, Surface::Workspace);
    assert_eq!(taken(&mut rt, Message::WorkspaceFileOpenWith), [by("main.rs", EDITOR)]);
    applications.refuses.lock().unwrap().push(SystemFailure::Gone);
    let given = taken(&mut rt, Message::WorkspaceFileOpenWith);
    assert_eq!((given, error(&rt)), (vec![by("main.rs", EDITOR), by("main.rs", "the default one")], None));
    rail::enter(&mut rt, "table.csv");
    until(&mut rt, "the table", |rt| element(rt, "workspace/preview-table").is_some());
    assert_eq!(taken(&mut rt, Message::WorkspaceFileOpenWith), [by("table.csv", "the default one")]);

    // What has no preview can be opened all the same.
    rail::enter(&mut rt, "film.bin");
    until(&mut rt, "no preview", |rt| node(rt, "workspace/preview-unsupported").is_some());
    applications.refuses.lock().unwrap().push(SystemFailure::Unsupported);
    assert_eq!(taken(&mut rt, Message::WorkspaceFileOpenWith), [by("film.bin", "the default one")]);
    assert_eq!(error(&rt), refused(Message::WorkspaceFileNoApplication));

    // A copy: closed without a place, in a place, and in one that takes nothing.
    let copy = desktop.default_folder().parent().unwrap().join("copy.bin");
    fs::create_dir_all(copy.parent().unwrap()).unwrap();
    rail::of_file(&mut rt, Message::WorkspaceFileSaveCopy);
    assert_eq!(dialog(&mut rt), (FileDialogKind::Save, None, Some(String::from("film.bin"))));
    answer(&mut rt, None);
    assert_eq!((copy.exists(), error(&rt)), (false, None));
    rail::of_file(&mut rt, Message::WorkspaceFileSaveCopy);
    dialog(&mut rt);
    answer(&mut rt, Some(&copy));
    refresh(&mut rt);
    assert_eq!((fs::read(&copy).unwrap(), error(&rt)), (vec![0, 1, 2], None));
    rail::of_file(&mut rt, Message::WorkspaceFileSaveCopy);
    dialog(&mut rt);
    answer(&mut rt, Some(&copy.join("below a file")));
    until(&mut rt, "the refusal", |rt| error(rt) == refused(Message::WorkspaceFileCopyRefused));

    // A program that took the place of the file is not started.
    fs::remove_file(folder.join("film.bin")).unwrap();
    fs::create_dir(folder.join("film.bin")).unwrap();
    assert_eq!(taken(&mut rt, Message::WorkspaceFileOpenWith), []);
    until(&mut rt, "the refusal", |rt| matches!(error(rt), Some(HostError::Workspace(_))));
    rail::of_file(&mut rt, Message::WorkspaceFileSaveCopy);
    refresh(&mut rt);
    assert!(rt.file_dialog().is_none() && error(&rt).is_some(), "there is nothing to copy");
    fs::remove_dir_all(copy.parent().unwrap()).unwrap();
}

/// A copy is of what the page shows: the text that is typed there, saved or not, and also when the file is gone.
#[test]
fn a_copy_holds_the_text_of_the_page_and_the_file_stays_as_it_is() {
    let desktop = Desktop::new("files-copy-typed");
    let file = desktop.world.folder.path.join("notes.txt");
    fs::write(&file, "one\ntwo\n").unwrap();
    let (_host, mut rt) = desktop.start(true, Surface::Workspace);
    rail::enter(&mut rt, "notes.txt");
    until(&mut rt, "the text", |rt| rail::reads(rt).is_some());
    let place = desktop.default_folder().parent().unwrap().to_owned();
    fs::create_dir_all(&place).unwrap();
    let save = |rt: &mut Runtime<WindowShell>, copy: &Path| {
        rail::of_file(rt, Message::WorkspaceFileSaveCopy);
        assert_eq!(dialog(rt), (FileDialogKind::Save, None, Some(String::from("notes.txt"))));
        answer(rt, Some(copy));
        refresh(rt);
        assert_eq!(error(rt), None);
        fs::read_to_string(copy).unwrap()
    };
    let copy = |name: &str| place.join(name);
    assert_eq!(save(&mut rt, &copy("as it was.txt")), "one\ntwo\n");
    rail::of_file(&mut rt, Message::WorkspaceFileEdit);
    until(&mut rt, "the lines", |rt| element(rt, feature_workspace::FOLDER_INPUT_KEY).is_some());
    fill(&mut rt, feature_workspace::FOLDER_INPUT_KEY, " mine");
    assert_eq!(save(&mut rt, &copy("typed.txt")), "one mine\ntwo\n");
    assert_eq!(fs::read_to_string(&file).unwrap(), "one\ntwo\n", "a copy saves nothing");
    // The dialog has asked about the one that is there.
    fs::write(copy("old.txt"), "old").unwrap();
    assert_eq!(save(&mut rt, &copy("old.txt")), "one mine\ntwo\n");

    fs::remove_file(&file).unwrap();
    assert_eq!(save(&mut rt, &copy("gone.txt")), "one mine\ntwo\n");
    assert_eq!(fs::read_dir(&place).unwrap().count(), 4, "nothing it began is left");
    assert!(!file.exists());
    fs::remove_dir_all(&place).unwrap();
}

/// The user chooses where a copy goes, and the dialog of the system asks when something is there. What another
/// program puts there after that is not what they agreed to lose.
#[test]
fn a_copy_replaces_what_the_user_agreed_to_and_nothing_that_came_there_since() {
    let desktop = Desktop::new("files-copy");
    let file = desktop.world.folder.path.join("film.bin");
    fs::write(&file, [0_u8, 1, 2]).unwrap();
    let (_host, mut rt) = desktop.start(true, Surface::Workspace);
    rail::enter(&mut rt, "film.bin");
    until(&mut rt, "no preview", |rt| node(rt, "workspace/preview-unsupported").is_some());
    let place = desktop.default_folder().parent().unwrap().to_owned();
    fs::create_dir_all(&place).unwrap();
    let copy = place.join("copy.bin");
    let save = |rt: &mut Runtime<WindowShell>| {
        rail::of_file(rt, Message::WorkspaceFileSaveCopy);
        dialog(rt);
        answer(rt, Some(&copy));
        refresh(rt);
    };

    // The lane is still at something else while another program writes there.
    let other = copy.clone();
    *desktop.applications.before_a_copy.lock().unwrap() = Some(Box::new(move || fs::write(other, "theirs").unwrap()));
    save(&mut rt);
    assert_eq!(fs::read_to_string(&copy).unwrap(), "theirs");
    assert_eq!(error(&rt), Some(HostError::OperationRefused(Message::WorkspaceFileCopyTaken)));
    assert_eq!(fs::read(&file).unwrap(), [0, 1, 2]);
    assert_eq!(fs::read_dir(&place).unwrap().count(), 1, "nothing it began is left");

    // The same place once more: the dialog has asked about what is there now.
    save(&mut rt);
    assert_eq!((fs::read(&copy).unwrap(), error(&rt)), (vec![0, 1, 2], None));
    fs::remove_dir_all(&place).unwrap();
}

/// Two windows export at the same time to one place, and both users agreed to lose the file that was there. The one that
/// comes second finds another file and leaves it.
#[test]
fn of_two_exports_to_one_place_the_second_one_leaves_what_the_first_one_wrote() {
    use codepuppy_platform::system::files::save_bytes_with;
    use codepuppy_storage::WorkspaceFileStore;
    let place = std::env::temp_dir().join(format!("cp-two-exports-{}", std::process::id()));
    fs::create_dir_all(&place).unwrap();
    let place = fs::canonicalize(&place).unwrap();
    let store = Arc::new(WorkspaceFileStore::in_record_file(
        place.join("commits.json"),
        Arc::new(codepuppy_desktop::composition::PlatformWriteHardening),
        codepuppy_platform::pty::keep_permissions,
    ));
    let (from, folder) = (place.join("from.md"), place.join("to"));
    let to = folder.join("bills.csv");
    fs::create_dir_all(&folder).unwrap();
    fs::write(&from, "a copy").unwrap();
    let files = SystemFiles::with_store(store.clone());
    // Also a folder that takes no other file, so that each writes into the one that is there.
    let takes_more = |takes: bool| {
        #[cfg(unix)]
        fs::set_permissions(&folder, std::os::unix::fs::PermissionsExt::from_mode(if takes { 0o700 } else { 0o500 }))
            .unwrap();
        takes || cfg!(unix)
    };
    for round in 0..80 {
        fs::write(&to, "older").unwrap();
        if !takes_more(round % 2 == 0) {
            continue;
        }
        let (one, other) = (CopyPlace::chosen_now(to.clone()), CopyPlace::chosen_now(to.clone()));
        let both = std::sync::Barrier::new(2);
        let done = std::thread::scope(|scope| {
            let words = scope.spawn(|| {
                both.wait();
                save_bytes_with(b"words", &one, Some(store.as_ref()))
            });
            both.wait();
            [files.save_copy(Handed::Own(&from), &other), words.join().unwrap()]
        });
        let (first, wrote) = if done[0].is_ok() { (done, "a copy") } else { ([done[1], done[0]], "words") };
        assert_eq!(first, [Ok(()), Err(SystemFailure::Taken)], "round {round}");
        assert_eq!(fs::read_to_string(&to).unwrap(), wrote, "round {round}");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1, "nothing it began is left");
    }
    takes_more(true);
    fs::remove_dir_all(&place).unwrap();
}

/// The largest file the released client shows is checked and put together away from the window: none of its
/// turns takes a good part of what that takes.
#[test]
fn a_large_file_is_checked_while_the_window_goes_on() {
    let desktop = Desktop::new("files-large");
    let bytes = vec![7_u8; 32 * 1024 * 1024];
    fs::write(desktop.world.folder.path.join("scan.png"), &bytes).unwrap();
    let (host, rt) = desktop.start(true, Surface::Workspace);
    let since = Instant::now();
    let digest = Sha256Digest::hash_bytes(&bytes);
    let takes = since.elapsed();

    let window = id_of(&rt);
    let open = feature_workspace::FeatureAction::OpenFile { path: String::from("scan.png") };
    host.workspace_action(window, open).unwrap();
    let (mut longest, since) = (Duration::ZERO, Instant::now());
    while host.preview_document(&digest).is_none() {
        let turn = Instant::now();
        host.poll_background();
        longest = longest.max(turn.elapsed());
        let pane = host.preview_pane(window).map(|pane| pane.status);
        assert!(since.elapsed() < PATIENCE * 3, "the file did not open: {pane:?}");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(*host.preview_document(&digest).unwrap(), *bytes);
    assert!(longest < takes / 10, "a turn of the window took {longest:?}, the check alone takes {takes:?}");
}

/// An answer is drawn as Markdown, with a cursor while the turn writes it. A link in it opens the browser,
/// or the file of the folder in the preview. Anything else opens nothing, and the window says so.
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
        "## 结论\n\n见 [报告](docs/%E6%8A%A5%E5%91%8A%201.md#top)、[网站](https://example.com/a?b=1)、[别处](/etc/passwd)、\
         [脚本](javascript:alert(1))、[上面](#top) 和 [没有]({})",
        whole.display()
    );
    desktop.world.engine.say(&session, &said);
    let shown = "见 报告、网站、别处、脚本、上面 和 没有";
    until(&mut rt, "the answer", |rt| shows(rt, shown));
    let of = |rt: &Runtime<WindowShell>, words: &str| drawn(rt).into_iter().find(|(_, text)| text == words).unwrap().0;
    let (heading, words) = (of(&rt, "结论"), of(&rt, shown));
    let answer = heading.strip_suffix(":block0").unwrap();
    assert_eq!(words, format!("{answer}:block1"), "two blocks of one answer");
    let is_written =
        |rt: &Runtime<WindowShell>| <&Markdown>::try_from(&node(rt, answer).unwrap()).unwrap().is_streaming;
    assert!(is_written(&rt));
    desktop.world.engine.end_turn(&session);
    until(&mut rt, "the end of the turn", |rt| !is_written(rt));
    let press_link = |rt: &mut Runtime<WindowShell>, index: usize| {
        press(rt, &format!("{answer}:link{index}"));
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
    until(&mut rt, "the report", |rt| rail::reads(rt).as_deref() == Some("# 报告\n"));
    assert!(node(&rt, feature_workspace::MARKDOWN_KEY).is_some(), "as it reads, and not as it is written");
    assert_eq!(error(&rt), None);
    go(&mut rt, Surface::Conversation);
    until(&mut rt, "the answer", |rt| shows(rt, shown));
    press_link(&mut rt, 5);
    until(&mut rt, "that it is gone", |rt| {
        says(rt, "workspace/preview-failed") == Some(Message::WorkspaceFileGone.key())
    });
    assert!(desktop.applications.given().is_empty());
}

/// The report of a run names files of the project the run worked in, whichever folder the window is in: the
/// window goes there with the file. Once that folder is gone the window says so, stays where it is and opens
/// nothing, also when a file of that name lies in its own folder.
#[test]
fn a_link_in_the_report_of_a_run_leads_to_the_project_the_run_worked_in() {
    let desktop = Desktop::new("files-report");
    let world = &desktop.world;
    let here = PathBuf::from(world.directory().as_str());
    let project = here.join("reports");
    for (folder, words) in [(&here, "# 这里\n"), (&project, "# 那里\n")] {
        fs::create_dir_all(folder.join("docs")).unwrap();
        fs::write(folder.join("docs/list.md"), words).unwrap();
    }
    let (host, mut rt) = desktop.start(true, Surface::Account);
    sign_in(world, &mut rt, "account/sign-in", "acct_report");
    go(&mut rt, Surface::Automations);
    let settled = |rt: &mut Runtime<WindowShell>| {
        until(rt, "the end of the press", |rt| host_of(rt).pending_background_jobs() == 0);
    };
    fill(&mut rt, "automation/sentence", "每天 9 点写日报");
    press(&mut rt, "automation/project");
    dialog(&mut rt);
    answer(&mut rt, Some(&project));
    press(&mut rt, "automation/new-create");
    settled(&mut rt);
    press(&mut rt, "automation/run-now");
    until(&mut rt, "the prompt", |_| world.engine.prompts_of("写日报") == 1);
    let session = world.engine.session_of("写日报");
    keep_going(world, &host, "the turn", |_| world.engine.is_running(&session));
    world.engine.say(&session, "见 [清单](docs/list.md) 和 [别处](../secret.md)");
    world.engine.end_turn(&session);
    keep_going(world, &host, "the end of the run", |host| has_ended(host, 0));

    let show_report = |rt: &mut Runtime<WindowShell>| {
        go(rt, Surface::Automations);
        press(rt, "automation/result#0");
        press(rt, "automation/run-report");
        until(rt, "the report", |rt| rail::reads(rt).is_some_and(|text| text.starts_with("见 ")));
    };
    let link = |rt: &mut Runtime<WindowShell>, index: usize| {
        press(rt, &format!("{}:link{index}", feature_workspace::MARKDOWN_KEY));
        settled(rt);
        refresh(rt);
    };
    show_report(&mut rt);
    assert_eq!(directory(&rt).as_ref(), Some(&here), "a report is read where the window is");
    link(&mut rt, 1);
    assert_eq!(error(&rt), refused(Message::WorkspaceLinkOutside));
    assert_eq!(directory(&rt).as_ref(), Some(&here));
    link(&mut rt, 0);
    until(&mut rt, "the file", |rt| rail::reads(rt).is_some_and(|text| !text.starts_with("见 ")));
    assert_eq!((rail::reads(&rt).as_deref(), error(&rt)), (Some("# 那里\n"), None));
    assert_eq!(directory(&rt).as_ref(), Some(&project), "the window is in the project of the file");

    // The same from the folder the window works in, once the project of the run is gone.
    let folder = here.to_str().unwrap().replace('/', "%2F");
    host.ingest_deep_link(&format!("codepuppy://chat?directory={folder}")).unwrap();
    until(&mut rt, "the first folder", |rt| directory(rt).as_ref() == Some(&here));
    fs::rename(&project, here.join("gone")).unwrap();
    show_report(&mut rt);
    link(&mut rt, 0);
    until(&mut rt, "that it is gone", |rt| error(rt).is_some());
    host.run_due_work();
    settled(&mut rt);
    refresh(&mut rt);
    assert!(matches!(error(&rt), Some(HostError::Workspace(_))), "{:?}", error(&rt));
    assert_eq!(directory(&rt).as_ref(), Some(&here));
    assert!(rail::reads(&rt).is_some_and(|text| text.starts_with("见 ")), "{:?}", rail::reads(&rt));
    assert!(desktop.applications.given().is_empty());
}

/// A run is looked at by itself: what it answered and the files it wrote, and neither what the user had its chat do
/// afterwards. A file of it opens in the project it worked in. What cannot be read now is said and read again when the
/// user wants it, its reference is copied with the rest of what helps to find a fault, and nothing runs for any of it.
#[test]
fn a_run_is_looked_at_by_itself_with_its_answer_and_the_files_it_wrote() {
    let desktop = Desktop::new("files-run");
    let world = &desktop.world;
    let here = PathBuf::from(world.directory().as_str());
    let project = here.join("reports");
    fs::create_dir_all(project.join("out")).unwrap();
    fs::write(project.join("out/brief.md"), "# 简报\n").unwrap();
    let (host, mut rt) = desktop.start(true, Surface::Account);
    sign_in(world, &mut rt, "account/sign-in", "acct_run");
    go(&mut rt, Surface::Automations);
    fill(&mut rt, "automation/sentence", "每天 9 点写日报");
    press(&mut rt, "automation/project");
    dialog(&mut rt);
    answer(&mut rt, Some(&project));
    press(&mut rt, "automation/new-create");
    until(&mut rt, "the end of the press", |rt| host_of(rt).pending_background_jobs() == 0);
    press(&mut rt, "automation/run-now");
    until(&mut rt, "the prompt", |_| world.engine.prompts_of("写日报") == 1);
    let session = world.engine.session_of("写日报");
    keep_going(world, &host, "the turn", |_| world.engine.is_running(&session));

    // Still at work there is nothing to read, but the way to stop it.
    press(&mut rt, "automation/result#0");
    assert!(element(&rt, "automation/run-end").is_some() && element(&rt, "automation/run-reply").is_none());
    let wrote = |id: &str, path: &str, words: &str| {
        let display = json!({
            "identity": { "source": "builtin", "origin": "", "name": "write" }, "technicalId": "write",
            "authority": { "kind": "not-asserted" }, "location": { "kind": "local" },
        });
        let input = json!({ "path": project.join(path), "content": "" });
        let metadata = json!({ "codepuppyDisplay": display });
        let state = json!({ "status": "completed", "input": input, "metadata": metadata, "content": [] });
        let time = json!({ "created": NOW, "ran": NOW, "completed": NOW });
        let call = json!({ "type": "tool", "id": format!("call_{id}"), "name": "write", "time": time, "state": state });
        let content = json!([call, { "type": "text", "text": words }]);
        json!({ "id": id, "type": "assistant", "time": { "created": NOW }, "content": content })
    };
    let store = |message: Value| world.engine.state().chats.get_mut(&session).unwrap().messages.push(message);
    store(wrote("msg_wrote", "out/brief.md", "三件事都写好了"));
    world.engine.end_turn(&session);
    // It is there as soon as the run has ended, without another press.
    let said = |rt: &Runtime<WindowShell>| text_of(rt, "automation/run-said");
    keep_going(world, &host, "the end of the run", |host| has_ended(host, 0));
    until(&mut rt, "its answer", |rt| said(rt).is_some());
    assert_eq!(said(&rt).as_deref(), Some("三件事都写好了"));
    let files = |rt: &Runtime<WindowShell>| text_of(rt, "automation/run-files-title");
    assert_eq!(files(&rt).as_deref(), Some("Confirmed files 1"));
    assert!(element(&rt, "automation/run-end").is_none() && element(&rt, "automation/run-look").is_none());
    assert_accessible(&rt);

    press(&mut rt, "automation/run-diagnosis");
    press(&mut rt, "automation/run-copy");
    let copied = rt.take_copy_request().expect("nothing was copied").content().text().to_owned();
    let run = runs_of(&host)[0].run_id.clone();
    assert!(copied.lines().any(|line| line == format!("Reference: {run}")), "{copied}");
    assert!(!copied.contains("三件事") && !copied.contains("brief.md"), "nothing of what it did: {copied}");

    press(&mut rt, "automation/run-file#0");
    until(&mut rt, "the file", |rt| rail::reads(rt).as_deref() == Some("# 简报\n"));
    assert_eq!((directory(&rt).as_ref(), error(&rt)), (Some(&project), None));

    // The user goes on in the same chat. That is no part of the run.
    store(json!({ "id": "msg_more", "type": "user", "time": { "created": NOW + 1 }, "text": "再写一份" }));
    store(wrote("msg_other", "out/other.md", "另一份也好了"));
    world.engine.state().mute = true;
    go(&mut rt, Surface::Automations);
    assert!(element(&rt, "automation/run-said").is_none(), "the page is as it was entered");
    press(&mut rt, "automation/result#0");
    until(&mut rt, "that it cannot be read", |rt| element(rt, "automation/run-read").is_some());
    world.engine.state().mute = false;
    press(&mut rt, "automation/run-read");
    until(&mut rt, "its answer", |rt| said(rt).is_some());
    assert_eq!((said(&rt).as_deref(), files(&rt).as_deref()), (Some("三件事都写好了"), Some("Confirmed files 1")));

    // Its prompt is taken out of the chat: then nothing else stands for it.
    world.engine.state().chats.get_mut(&session).unwrap().messages.retain(|message| message["text"] != "写日报");
    press(&mut rt, "automation/run:close");
    press(&mut rt, "automation/result#0");
    until(&mut rt, "that it is gone", |rt| element(rt, "automation/run-gone").is_some());
    assert!(said(&rt).is_none() && files(&rt).is_none());
    assert_eq!((world.engine.prompts_of("写日报"), runs_of(&host).len()), (1, 1), "nothing ran again");
}

/// A block of an answer is open by itself, drawn as what it is, and there again on the way back, when another
/// chat is shown.
#[test]
fn a_block_of_an_answer_is_open_by_itself_and_there_again_on_the_way_back() {
    let desktop = Desktop::new("files-blocks");
    let (host, mut rt) = desktop.start(true, Surface::Conversation);
    ready_to_chat(&desktop.world, &mut rt, "acct_blocks");
    let session = send(&desktop.world, &mut rt, "画出来");
    desktop.world.engine.say(&session, "画好了\n\n```mermaid\ngraph TD\n  A --> B\n```\n");
    desktop.world.engine.end_turn(&session);
    let open = |rt: &mut Runtime<WindowShell>, info: &str, source: &str| {
        let block = ConversationAction::OpenBlock { info: info.to_owned(), source: source.to_owned() };
        host.conversation_action(id_of(rt), block).unwrap();
        refresh(rt);
    };
    let tab = |rt: &Runtime<WindowShell>| label_of(rt, WorkspaceTab::Preview.key()).unwrap();
    let kind = |rt: &Runtime<WindowShell>| match host.preview_pane(id_of(rt)).unwrap().status {
        PreviewStatus::Ready(ready) => Some((ready.kind, ready.content.unwrap().digest)),
        _ => None,
    };

    // A page is a page: the view that shows it gets the very text.
    let page = "<p>一页</p>";
    open(&mut rt, "html", page);
    until(&mut rt, "the page", |rt| kind(rt).is_some_and(|(kind, _)| kind == ContentKind::SandboxedHtml));
    let digest = kind(&rt).unwrap().1;
    assert_eq!(host.preview_document(&digest).as_deref(), Some(page.as_bytes()));
    assert_eq!(tab(&rt), "From the answer");

    // A table has its rows, and code its colours.
    open(&mut rt, "csv", "a,b\n1,2");
    until(&mut rt, "the table", |rt| node(rt, "workspace/preview-table").is_some());
    let source = "fn main() {}";
    open(&mut rt, "rust", source);
    until(&mut rt, "the code", |rt| rail::reads(rt).as_deref() == Some(source));
    let code = node(&rt, "workspace/preview-text").unwrap();
    assert_eq!(<&CodeView>::try_from(&code).unwrap().language.as_deref(), Some("rust"));

    // What an answer draws has a button there, and is drawn by itself with no text to turn to. One that is open
    // stays where it is.
    let steps = "graph TD\n  A --> B";
    until(&mut rt, "the answer", |rt| shows(rt, "画好了"));
    let words = drawn(&rt).into_iter().find(|(_, text)| text == "画好了").unwrap().0;
    let button = format!("{}:block1:open", words.strip_suffix(":block0").unwrap());
    until(&mut rt, "its button", |rt| element(rt, &button).is_some());
    (0..2).for_each(|_| press(&mut rt, &button));
    let drawn = format!("```mermaid\n{steps}\n```\n");
    until(&mut rt, "the steps", |rt| rail::reads(rt).as_deref() == Some(drawn.as_str()));
    assert_eq!((tab(&rt).as_str(), element(&rt, READ_AS_KEY).is_none()), ("Diagram", true));
    let grey = codepuppy_ui::Palette::LIGHT.subtle_background.color();
    assert_eq!(element(&rt, &panel_key("workspace/root")).unwrap().fill, grey, "down to the end of the page");
    assert_eq!(host.preview_pane(id_of(&rt)).unwrap().history.len(), 4);
    assert_accessible(&rt);

    // The chat is another one, and what was open is still there.
    host.conversation_action(id_of(&rt), ConversationAction::NewChat).unwrap();
    refresh(&mut rt);
    let back = |rt: &mut Runtime<WindowShell>| {
        host.workspace_action(id_of(rt), WorkspaceAction::PreviewBack).unwrap();
        refresh(rt);
    };
    back(&mut rt);
    until(&mut rt, "the code again", |rt| {
        kind(rt) == Some((ContentKind::PlainCodeOrDiff, codepuppy_platform::crypto::sha256(source.as_bytes())))
    });
    (0..2).for_each(|_| back(&mut rt));
    until(&mut rt, "the page again", |rt| kind(rt) == Some((ContentKind::SandboxedHtml, digest)));
    assert_eq!(error(&rt), None);
}

/// A picture is copied as a PNG whatever its file is, and a double press hands the file on.
#[test]
fn a_picture_goes_on_the_clipboard_and_with_a_double_press_to_its_application() {
    let desktop = Desktop::new("files-picture");
    let samples = repo().join("codepuppy-desktop/crates/codepuppy-preview/samples");
    for name in ["pillow-rgb.png", "pillow.jpg"] {
        fs::copy(samples.join(name), desktop.world.folder.path.join(name)).unwrap();
    }
    let (_host, mut rt) = desktop.start(true, Surface::Workspace);
    let show = |rt: &mut Runtime<WindowShell>, name: &str| {
        rail::enter(rt, name);
        until(rt, "the picture", |rt| node(rt, feature_workspace::PICTURE_KEY).is_some());
    };
    // Copies the picture on screen and answers for the clipboard.
    let copied = |rt: &mut Runtime<WindowShell>, takes: Result<(), CopyError>| {
        rail::of_file(rt, Message::WorkspaceImageCopy);
        let since = Instant::now();
        let asked = loop {
            refresh(rt);
            if let Some(asked) = rt.take_copy_request() {
                break asked;
            }
            assert!(since.elapsed() < Duration::from_secs(20), "no picture came for the clipboard");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(rt.complete_copy(asked.id().unwrap(), takes));
        refresh(rt);
        asked.content().image().unwrap().png().to_vec()
    };

    show(&mut rt, "pillow-rgb.png");
    assert_eq!(copied(&mut rt, Ok(())), fs::read(samples.join("pillow-rgb.png")).unwrap(), "it is that file");
    assert_eq!(error(&rt), None);
    show(&mut rt, "pillow.jpg");
    let png = copied(&mut rt, Err(CopyError::Failed(String::from("no"))));
    assert_eq!(error(&rt), refused(Message::WorkspaceImageNotCopied));
    let shown = node(&rt, feature_workspace::PICTURE_KEY).expect("the picture is gone");
    let Picture { width, height, rgba } = <&PreviewPicture>::try_from(&shown).unwrap().picture.clone();
    let job = PictureJob {
        window: id_of(&rt),
        request: PreviewRequestId::new(1),
        source_digest: Sha256Digest::hash_bytes(&png),
        cancel: CancellationToken::default(),
    };
    let of_png = codepuppy_preview::decode_picture(&job, &png).unwrap();
    assert_eq!((of_png.width, of_png.height, &of_png.rgba), (width, height, &rgba), "with the same pixels");

    assert_eq!(desktop.applications.given(), []);
    let (x, y) = rt.find(feature_workspace::PICTURE_KEY).unwrap();
    for _ in 0..2 {
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
    }
    refresh(&mut rt);
    let given = (desktop.real("pillow.jpg"), String::from("the default one"));
    assert_eq!(desktop.applications.given(), [given]);
}

/// The run `run`, which the chat `by` ordered, saved `text` under `name` in `folder` at `at`. The product's own hand
/// writes it.
fn saved_by_task(folder: &Path, run: &str, at: &str, by: Option<&str>, (name, text): (&str, &str)) {
    use codepuppy_cloud::delivery::{DeliveryOrder, FileBytes, FileSpec, FileStep, deliver_file};
    use codepuppy_platform::network::cloud::output::ProjectFolder;
    use codepuppy_platform::network::cloud::runs::RunFolder;
    use codepuppy_storage::WorkspaceFileStore;

    let store = Arc::new(WorkspaceFileStore::in_record_file(
        folder.join(".codepuppy/commits.json"),
        Arc::new(codepuppy_desktop::composition::PlatformWriteHardening),
        codepuppy_platform::pty::keep_permissions,
    ));
    let project = ProjectFolder::open(folder).unwrap();
    let mut saved = RunFolder::open(project, run, at.to_owned()).unwrap().with_store(store);
    by.into_iter().for_each(|by| saved.ordered_by(by));
    let id = format!("art_{run}");
    let sha256 = Sha256Digest::hash_bytes(text.as_bytes()).to_hex();
    let descriptor = json!({
        "schemaVersion": 1, "id": id, "source": "cloud", "name": name, "size": text.len(), "sha256": sha256,
    });
    let file = FileSpec { id: &id, name, descriptor: &descriptor };
    let step = deliver_file(&DeliveryOrder::Local, &mut saved, file, FileBytes::Inline(text.as_bytes()));
    assert_eq!(step, FileStep::Done(format!(".codepuppy/runs/{run}/artifacts/{name}")));
}

/// The files of the tasks of a project are listed with the task that made them: those of the chat and of whom it sent
/// out, and all of them once the user turns to the whole project, with what they take. A press opens one. What is gone
/// from the disk is said the next time the user looks.
#[test]
fn the_files_of_every_task_are_listed_when_the_user_turns_to_the_whole_project() {
    const SCOPE: &str = feature_workspace::PRODUCED_SCOPE_KEY;
    let desktop = Desktop::new("files-tasks");
    let world = &desktop.world;
    let folder = world.folder.path.clone();
    let (_host, mut rt) = desktop.start(true, Surface::Conversation);
    ready_to_chat(world, &mut rt, "acct_tasks");
    let session = send(world, &mut rt, "write a plan");
    let display = json!({
        "identity": { "source": "builtin", "origin": "", "name": "subagent" }, "technicalId": "subagent",
        "authority": { "kind": "not-asserted" }, "location": { "kind": "local" },
    });
    let state = json!({
        "status": "completed", "input": {}, "content": [],
        "metadata": { "codepuppyDisplay": display, "sessionID": "ses_sent_out" },
    });
    let time = json!({ "created": 10, "ran": 10, "completed": 20 });
    let call = json!({ "type": "tool", "id": "call_1", "name": "subagent", "time": time, "state": state });
    let said = json!({ "id": "msg_sent", "type": "assistant", "time": { "created": 20 }, "content": [call] });
    world.engine.state().chats.get_mut(&session).unwrap().messages.push(said);
    let (location, model) = {
        let state = world.engine.state();
        (state.chats[&session].location.clone(), state.chats[&session].model.clone())
    };
    let sent_out = Chat { location, model, ..Chat::default() };
    world.engine.state().chats.insert(String::from("ses_sent_out"), sent_out);
    world.engine.end_turn(&session);
    saved_by_task(&folder, "job_1", "2026-12-20T08:00:00.000Z", Some(&session), ("plan.md", "# plan\n"));
    saved_by_task(&folder, "job_2", "2026-12-20T09:00:00.000Z", Some("ses_sent_out"), ("found.md", "# found\n"));
    saved_by_task(&folder, "job_3", "2025-12-20T09:00:00.000Z", Some("ses_other"), ("report.md", "# report\n"));
    saved_by_task(&folder, "job_4", "2026-12-20T10:00:00.000Z", None, ("form.md", "# of a form\n"));

    go(&mut rt, Surface::Workspace);
    press(&mut rt, &list_item_key(feature_workspace::FILES_SHOWN_KEY, 1));
    let listed = |rt: &Runtime<WindowShell>| {
        let row = |index| {
            let key = list_item_key(feature_workspace::RUN_FILES_KEY, index);
            Some(format!("{} {}", label_of(rt, &open_key(&key))?, label_of(rt, &format!("{key}:check"))?))
        };
        (0..).map_while(row).collect::<Vec<String>>()
    };
    let usage = |rt: &Runtime<WindowShell>| text_of(rt, "workspace/project-usage:used");
    until(&mut rt, "the tasks of the chat", |rt| listed(rt).len() >= 2);
    assert_eq!(listed(&rt), ["found.md Verified", "plan.md Verified"]);
    assert_eq!(usage(&rt).as_deref(), Some("36 B · Files: 4"), "that is of the project");

    let turns_to = |rt: &mut Runtime<WindowShell>, index| {
        press(rt, SCOPE);
        press(rt, &list_item_key(SCOPE, index));
    };
    turns_to(&mut rt, 1);
    until(&mut rt, "the tasks of the project", |rt| listed(rt).len() == 4);
    assert_eq!(listed(&rt), ["form.md Verified", "found.md Verified", "plan.md Verified", "report.md Verified"]);
    let titles = |rt: &Runtime<WindowShell>| {
        let title = |index| text_of(rt, &format!("{}:title", list_item_key(feature_workspace::RUN_FETCH_KEY, index)));
        (0..).map_while(title).collect::<Vec<String>>()
    };
    assert!(titles(&rt)[3].starts_with("Task from 2025/12/"), "{:?}", titles(&rt));
    assert_accessible(&rt);

    press(&mut rt, &list_item_key(feature_workspace::RUN_FILES_KEY, 3));
    until(&mut rt, "the report", |rt| rail::reads(rt).is_some_and(|text| text.contains("report")));
    fs::remove_file(folder.join(".codepuppy/runs/job_3/artifacts/report.md")).unwrap();
    rail::turn_to(&mut rt, WorkspaceTab::Files);
    until(&mut rt, "that it is gone", |rt| listed(rt).last().is_some_and(|row| row == "report.md Not on this Mac"));
    assert_eq!(usage(&rt).as_deref(), Some("27 B · Files: 3"));

    turns_to(&mut rt, 0);
    until(&mut rt, "the tasks of the chat", |rt| listed(rt).len() == 2);
}

/// What the tools of a chat wrote is listed with what is known of its check, opens in the preview, and
/// loses the mark once it is another file. The calls are as `packages/schema/src/session-message.ts` has
/// them, with the metadata of `packages/util/src/codepuppy-document.ts`.
#[test]
fn the_documents_a_chat_wrote_are_listed_with_their_check_and_open_in_the_preview() {
    const SHOWN: &str = feature_workspace::FILES_SHOWN_KEY;
    let (all, produced) = (list_item_key(SHOWN, 0), list_item_key(SHOWN, 1));
    let desktop = Desktop::new("files-produced");
    let world = &desktop.world;
    let folder = world.folder.path.clone();
    fs::create_dir(folder.join("out")).unwrap();
    fs::write(folder.join("notes.md"), "# notes\n").unwrap();
    fs::write(folder.join("out/plan.md"), "# plan\n").unwrap();
    let (_host, mut rt) = desktop.start(true, Surface::Conversation);
    ready_to_chat(world, &mut rt, "acct_produced");
    go(&mut rt, Surface::Workspace);
    let on_page =
        |rt: &Runtime<WindowShell>, words: &str| rt.elements().iter().any(|info| info.text.as_deref() == Some(words));
    let empty = |rt: &Runtime<WindowShell>| on_page(rt, "This chat hasn’t written any files yet");
    press(&mut rt, &produced);
    assert!(empty(&rt), "nothing was asked yet");
    go(&mut rt, Surface::Conversation);
    let session = send(world, &mut rt, "write a plan");
    go(&mut rt, Surface::Workspace);
    until(&mut rt, "that nothing was written yet", empty);

    let call = |source: &str, name: &str, authority: Value, at: u32, input: Value, mut metadata: Value| {
        metadata["codepuppyDisplay"] = json!({
            "identity": { "source": source, "origin": "", "name": name }, "technicalId": name,
            "authority": authority, "location": { "kind": "local" },
            "readable": (source == "plugin").then_some("codepuppy:document"),
        });
        let state = json!({ "status": "completed", "input": input, "metadata": metadata, "content": [] });
        let time = json!({ "created": at, "ran": at, "completed": at });
        json!({ "type": "tool", "id": format!("call_{at}"), "name": name, "time": time, "state": state })
    };
    let plan = desktop.real("out/plan.md");
    let digest = Sha256Digest::hash_bytes(&fs::read(&plan).unwrap()).to_hex();
    let bundled = json!({
        "kind": "codepuppy-bundled", "bindingId": "plugin:codepuppy-ext",
        "evidenceDigest": format!("sha256:{digest}"),
    });
    let artifact = json!({
        "checkId": "check_1", "kind": "html", "sourcePath": plan, "sourceSha256": digest,
        "artifactPath": plan, "artifactSha256": digest,
    });
    let document = json!({ "codepuppyDocument": { "schemaVersion": 1, "artifact": artifact, "outcome": "rendered" } });
    let own = json!({ "kind": "not-asserted" });
    let content = json!([
        call("builtin", "write", own, 10, json!({ "path": desktop.real("notes.md"), "content": "" }), json!({})),
        call("plugin", "codepuppy_document", bundled, 20, json!({}), document),
    ]);
    let said = json!({ "id": "msg_wrote", "type": "assistant", "time": { "created": 20 }, "content": content });
    world.engine.state().chats.get_mut(&session).unwrap().messages.push(said);
    world.engine.end_turn(&session);
    // The rows in their order: the name, and what is known of its check.
    let listed = |rt: &Runtime<WindowShell>| {
        let row = |index| {
            let key = list_item_key(feature_workspace::PRODUCED_KEY, index);
            Some(format!("{} {}", label_of(rt, &open_key(&key))?, label_of(rt, &format!("{key}:check"))?))
        };
        (0..).map_while(row).collect::<Vec<String>>()
    };
    until(&mut rt, "the documents", |rt| listed(rt).len() == 2);
    assert_eq!(listed(&rt), ["plan.md Checked", "notes.md Structure not checked"]);
    assert!(on_page(&rt, "out/plan.md"), "where it lies");
    assert_accessible(&rt);

    press(&mut rt, &list_item_key(feature_workspace::PRODUCED_KEY, 0));
    until(&mut rt, "the plan", |rt| rail::reads(rt).is_some_and(|text| text.contains("plan")));
    // Somebody else writes over it, and the folder says so.
    fs::write(&plan, "# another plan\n").unwrap();
    let changed = json!({ "file": plan, "event": "change" });
    world.engine.state().publish("filesystem.changed", &changed, &session);
    rail::turn_to(&mut rt, WorkspaceTab::Files);
    until(&mut rt, "the lost mark", |rt| listed(rt).iter().all(|row| row.contains("Structure not checked")));

    press(&mut rt, &all);
    rail::finds(&mut rt, "notes.md");

    // What cannot be read is said, and read again when the user wants it.
    let (_host, mut rt) = (drop((rt, _host)), desktop.start(true, Surface::Conversation)).1;
    world.engine.state().mute = true;
    open_chat(world, &rt, &session);
    go(&mut rt, Surface::Workspace);
    press(&mut rt, &produced);
    until(&mut rt, "the failure", |rt| element(rt, "workspace/produced-read").is_some());
    assert!(on_page(&rt, "Couldn’t read the files this chat wrote"));
    world.engine.state().mute = false;
    press(&mut rt, "workspace/produced-read");
    until(&mut rt, "the documents", |rt| listed(rt).len() == 2);
}
