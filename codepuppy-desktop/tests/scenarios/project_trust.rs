//! Scenario (`SPEC-project-engine-config-takeover` BR-02, BR-04, BR-06, AC-03 to AC-07): a project that brings its
//! own programs along, in `.codepuppy/`. The user is asked about it once, in its first chat, with everything named
//! that would run; the engine works by the answer from the next message on. The other settings of OpenCode a project
//! may hold are not read by this application (`SPEC-desktop-sole-authority-and-ux` BR-01). Its plugins run without a
//! sandbox, which the user agrees to after that, for each of them once (`SPEC-opencode-js-runtime-plugins` AC-08).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/candidate.rs"]
mod candidate;
#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/rail.rs"]
mod rail;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::path::{Path, PathBuf};

use codepuppy_contracts::entities::{InstallScope, PackageId, SessionId};
use codepuppy_desktop::application::extensions_host::CustomizationError;
use codepuppy_desktop::bindings::project_trust::{PROJECT_PLUGINS, PROJECT_TRUST};
use codepuppy_desktop::bindings::sidebar::NEW_CHAT_KEY;
use codepuppy_desktop::bindings::status::WINDOW_ERROR_KEY;
use codepuppy_desktop::{DesktopHost, HostError, Place, Surface, WindowShell};
use codepuppy_extensions::conversion::local::{LocalFile, convert};
use codepuppy_ui::Message;
use codepuppy_ui::components::{ConsentDialog, Toasts};
use codepuppy_ui::host::{Env, Runtime};
use entrypoints::*;
use feature_conversation::COMPOSER;
use feature_customization::{FeatureAction as CustomizationAction, ItemRef};
use feature_workspace::FeatureAction as WorkspaceAction;
use serde_json::{Value, json};
use support::*;

const ALLOW: &str = "app/project-trust:allow";
const TEXT_ONLY: &str = "app/project-trust:deny";
const RUN: &str = "app/project-plugins:allow";
const NOT_NOW: &str = "app/project-plugins:deny";
/// What the page of the extensions offers.
const TRUST: &str = "customization/project-trust-allow";

/// What a team keeps beside its code: a connector, an assistant that sets its own model and mode, one that is only
/// words, and a plugin. The comma after the last entry is one the engine's own reader takes too.
const SETTINGS: &str = r#"{
  // what the team uses
  "mcp": { "github": { "type": "local", "command": ["npx", "-y", "server-github"] } },
  "agent": {
    "translator": { "mode": "primary", "model": "test/m", "prompt": "Translate." },
    "notes": { "prompt": "Take notes." },
  },
}"#;

fn window(host: &DesktopHost) -> Runtime<WindowShell> {
    opened(host.open_window(Surface::Conversation).headless(VIEWPORT, Env::new(false, 2.0)))
}

/// `project` with a `.codepuppy/` of its own.
fn brings_programs(project: &Path) {
    write(&project.join(".codepuppy/codepuppy.jsonc"), SETTINGS.as_bytes());
    write(&project.join(".codepuppy/plugins/sync.js"), b"export default { id: \"sync\", setup: async () => {} }\n");
    write(&project.join(".codepuppy/plugins/notes.txt"), b"no plugin\n");
}

/// What the window asks about the project of its chat: what would run, line by line.
fn asked(rt: &Runtime<WindowShell>) -> Option<Vec<String>> {
    lines(rt, PROJECT_TRUST)
}

/// The plugins of the project of its chat the window asks to run.
fn asked_to_run(rt: &Runtime<WindowShell>) -> Option<Vec<String>> {
    lines(rt, PROJECT_PLUGINS)
}

fn lines(rt: &Runtime<WindowShell>, dialog: &str) -> Option<Vec<String>> {
    let place = host_of(rt).place(id_of(rt), Place::Dialog)?;
    let dialog = place.component::<ConsentDialog>(dialog)?.clone();
    Some(dialog.items.iter().map(|item| words_of(&item.label)).collect())
}

const ASKED: [&str; 3] = [
    "Connectors (MCP): github",
    "Plugins: .codepuppy/plugins/sync.js",
    "Agent permissions and models: translator(model, mode)",
];

/// Whom the engine is told to trust: the folders with what the user decided about each.
fn decisions(world: &World) -> Vec<(PathBuf, String)> {
    // Before the first change there is none, and the engine trusts nobody.
    let Ok(snapshot) = std::fs::read(world.root.compose().runtime_snapshot.path()) else { return Vec::new() };
    let snapshot: Value = serde_json::from_slice(&snapshot).unwrap();
    let decided = snapshot["projectTrust"].as_array().unwrap().iter();
    decided.map(|row| (row["projectPath"].as_str().unwrap().into(), row["decision"].as_str().unwrap().into())).collect()
}

/// The plugins the engine is told it may run, by the file each is.
fn runs(world: &World) -> Vec<PathBuf> {
    let snapshot = std::fs::read(world.root.compose().runtime_snapshot.path()).unwrap();
    let snapshot: Value = serde_json::from_slice(&snapshot).unwrap();
    let entries = snapshot["packages"].as_array().unwrap().iter().flat_map(|row| row["entries"].as_array().unwrap());
    let live = entries.filter(|entry| entry["enabled"] == true && entry["tripped"] == false);
    let mut files: Vec<_> = live.filter_map(|entry| Some(entry["hostCode"]["sourceKey"].as_str()?.into())).collect();
    files.sort();
    files
}

fn plugins(folder: &Path, files: &[&str]) -> Vec<PathBuf> {
    let folder = std::fs::canonicalize(folder).unwrap().join(".codepuppy/plugins");
    files.iter().map(|file| folder.join(file)).collect()
}

/// Answers the question about the code of a plugin with `key`.
fn answers(rt: &mut Runtime<WindowShell>, key: &str) {
    press(rt, key);
    until(rt, "the answer about the code", |rt| asked_to_run(rt).is_none());
}

/// Presses the switch in the menu of the plugin `file` in the customize centre.
fn switches(rt: &mut Runtime<WindowShell>, file: &str) {
    go(rt, Surface::Customization);
    press(rt, "app/customize-packages");
    let (card, _) = cards(rt, INSTALLED).into_iter().find(|(_, name)| name == file).unwrap();
    choose_in(rt, &format!("{card}:menu"), Message::CustomizationTurnOn);
}

fn decided(folder: &Path, decision: &str) -> Vec<(PathBuf, String)> {
    vec![(std::fs::canonicalize(folder).unwrap(), decision.to_owned())]
}

/// What keeps the settings of `project` from being read, or lets them be.
#[cfg(unix)]
fn locks(project: &Path, is_locked: bool) {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::Permissions::from_mode(if is_locked { 0o000 } else { 0o644 });
    std::fs::set_permissions(project.join(".codepuppy/codepuppy.jsonc"), mode).unwrap();
}

/// Whether the window says that the folder of its project cannot be read.
fn is_unread(rt: &Runtime<WindowShell>) -> bool {
    label_of(rt, WINDOW_ERROR_KEY) == Some(said(rt, Message::WorkspaceFilesFailed))
}

/// Some seconds pass, after which the window looks once more at what it could not read.
fn looks_later(world: &World, rt: &mut Runtime<WindowShell>) {
    world.clock.advance_millis(5_000);
    looks(rt);
}

fn idle(rt: &mut Runtime<WindowShell>) {
    until(rt, "the end of the press", |rt| host_of(rt).pending_background_jobs() == 0);
}

/// The folder of the window has an extension of its own, which the user agreed to, and no chat yet.
fn has_an_extension(rt: &mut Runtime<WindowShell>) {
    let (host, window) = (host_of(rt).clone(), id_of(rt));
    until(rt, "the folder", |rt| host_of(rt).chat(window).is_some());
    let servers = json!({ "mcpServers": { "shop": { "type": "http", "url": "https://shop.example.test/mcp" } } });
    let plugin = convert("/tmp/shop.json", LocalFile::Servers(servers)).unwrap();
    let id = PackageId::new(plugin.definition["id"].as_str().unwrap()).unwrap();
    let scope = InstallScope::Project { project_id: host.workspaces_snapshot().open[0].project.clone() };
    host.import_plugin(window, plugin, scope.clone()).unwrap();
    idle(rt);
    host.customization_action(window, CustomizationAction::AllowConsent(ItemRef { id, scope })).unwrap();
    idle(rt);
}

/// What the window says beside the page of something that went well.
fn toast(rt: &Runtime<WindowShell>) -> Option<String> {
    let toasts = host_of(rt).place(id_of(rt), Place::Toasts)?;
    Some(words_of(&toasts.component::<Toasts>("app/toasts")?.toasts.first()?.title))
}

/// Sends `text` and lets its turn end. Returns the session it went to.
fn sent(world: &World, rt: &mut Runtime<WindowShell>, text: &str) -> String {
    let session = send(world, rt, text);
    world.engine.end_turn(&session);
    until(rt, "the end of the turn", |rt| node(rt, "conversation/stop").is_none());
    session
}

/// Has the window look at whatever it would ask about by now.
fn looks(rt: &mut Runtime<WindowShell>) {
    for _ in 0..3 {
        refresh(rt);
    }
}

/// Shows `folder` in the window of `rt`.
fn open(rt: &mut Runtime<WindowShell>, folder: &Path) {
    let opens = WorkspaceAction::OpenDirectory { path: folder.to_str().unwrap().to_owned() };
    host_of(rt).workspace_action(id_of(rt), opens).unwrap();
    let name = format!("/{}", folder.file_name().unwrap().to_str().unwrap());
    until(rt, "the folder", |rt| {
        host_of(rt).chat(id_of(rt)).is_some_and(|chat| chat.directory.as_str().ends_with(&name))
    });
}

#[test]
fn a_project_with_programs_of_its_own_is_asked_about_once_and_works_after_yes() {
    let world = World::new("trust-yes");
    brings_programs(&world.folder.path);
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_t");
    looks(&mut rt);
    assert_eq!(asked(&rt), None, "nothing was begun there yet");
    sent(&world, &mut rt, "what is this");
    until(&mut rt, "the question", |rt| asked(rt).is_some());
    assert_eq!(asked(&rt).unwrap(), ASKED);
    assert_eq!(decisions(&world), [], "nothing is decided before the answer");

    press(&mut rt, ALLOW);
    until(&mut rt, "the question about its code", |rt| asked_to_run(rt).is_some());
    let project = &world.folder.path;
    assert_eq!((asked(&rt), decisions(&world)), (None, decided(project, "trusted")));

    // To trust the project is no consent to the code its plugin runs without a sandbox.
    assert_eq!(asked_to_run(&rt).unwrap(), [".codepuppy/plugins/sync.js"]);
    assert_eq!((toast(&rt), runs(&world)), (None, Vec::new()));
    answers(&mut rt, RUN);
    assert_eq!(toast(&rt).as_deref(), Some(Message::ProjectPluginsOn.key()));
    assert_eq!(runs(&world), plugins(project, &["sync.js"]));

    // Neither another chat nor another start asks again, and what the project gets later goes by the same answer,
    // unless it is another plugin.
    write(&project.join(".codepuppy/plugins/later.js"), b"export default {}\n");
    write(&project.join(".codepuppy/plugins/sync.js"), b"export default { id: \"sync\", setup: async () => 1 }\n");
    press(&mut rt, NEW_CHAT_KEY);
    sent(&world, &mut rt, "and another thing");
    looks(&mut rt);
    assert_eq!(asked(&rt), None);
    host.shutdown(PATIENCE);
    drop((rt, host));
    let host = world.start();
    let mut rt = window(&host);
    sent(&world, &mut rt, "on the next day");
    until(&mut rt, "the question about the new one", |rt| asked_to_run(rt).is_some());
    assert_eq!((asked(&rt), decisions(&world)), (None, decided(project, "trusted")));
    assert_eq!(asked_to_run(&rt).unwrap(), [".codepuppy/plugins/later.js"]);
    answers(&mut rt, NOT_NOW);
    assert_eq!(toast(&rt).as_deref(), Some(Message::ProjectPluginsOff.key()));
    assert_eq!(runs(&world), plugins(project, &["sync.js"]));
    host.shutdown(PATIENCE);
    drop((rt, host));

    // "Not now" is kept too. The plugin is where every other package is, off, and goes on after the same question.
    let host = world.start();
    let mut rt = window(&host);
    sent(&world, &mut rt, "a day later");
    looks(&mut rt);
    assert_eq!((asked(&rt), asked_to_run(&rt)), (None, None));
    switches(&mut rt, "later.js");
    until(&mut rt, "the question about its code", |rt| asked_to_run(rt).is_some());
    assert_eq!(runs(&world), plugins(project, &["sync.js"]));
    answers(&mut rt, RUN);
    assert_eq!(runs(&world), plugins(project, &["later.js", "sync.js"]));

    // Off and on again asks nothing: they agreed to it. Removed, it no longer runs, and its file stays.
    for runs_now in [&["later.js"][..], &["later.js", "sync.js"]] {
        switches(&mut rt, "sync.js");
        assert_eq!((asked_to_run(&rt), runs(&world)), (None, plugins(project, runs_now)));
    }
    let (card, _) = cards(&rt, INSTALLED).into_iter().find(|(_, name)| name == "sync.js").unwrap();
    choose_in(&mut rt, &format!("{card}:menu"), Message::CustomizationRemove);
    assert_eq!(runs(&world), plugins(project, &["later.js"]));
    assert!(project.join(".codepuppy/plugins/sync.js").is_file());
    world.nothing_left_this_computer();
}

/// Two windows ask about the same project, which gets another plugin meanwhile. The yes in the second is one to what
/// it showed: it asks about the new plugin, which runs only after a yes to that.
#[test]
fn a_yes_is_only_about_the_plugins_the_window_showed() {
    let world = World::new("trust-drawn");
    let project = &world.folder.path;
    write(&project.join(".codepuppy/plugins/sync.js"), b"export default {}\n");
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_t");
    sent(&world, &mut rt, "what is this");
    until(&mut rt, "the question", |rt| asked(rt).is_some());
    press(&mut rt, ALLOW);
    until(&mut rt, "the question about its code", |rt| asked_to_run(rt).is_some());
    let mut other = window(&host);
    until(&mut other, "the chat", |rt| !chats(rt).is_empty());
    let (_, chat) = chats(&other).remove(0);
    press(&mut other, &chat);
    until(&mut other, "the question in the other window", |rt| asked_to_run(rt).is_some());
    looks(&mut other);
    assert_eq!(asked_to_run(&other).unwrap(), [".codepuppy/plugins/sync.js"]);

    write(&project.join(".codepuppy/plugins/later.js"), b"export default {}\n");
    press(&mut rt, RUN);
    until(&mut rt, "the next question", |rt| asked_to_run(rt).is_some_and(|files| files[0].ends_with("later.js")));
    // The other window has drawn nothing since.
    press(&mut other, RUN);
    looks(&mut other);
    assert_eq!(runs(&world), plugins(project, &["sync.js"]), "nobody was shown the other one");
    assert_eq!(asked_to_run(&other).unwrap(), [".codepuppy/plugins/later.js"]);
    answers(&mut other, RUN);
    assert_eq!(runs(&world), plugins(project, &["later.js", "sync.js"]));
    world.nothing_left_this_computer();
}

/// The project got another connector since the window asked about it: the yes is none to that. It asks once more, with
/// what is there by now.
#[test]
fn a_yes_is_only_about_what_the_window_listed_of_the_project() {
    let world = World::new("trust-listed");
    let project = &world.folder.path;
    brings_programs(project);
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_t");
    sent(&world, &mut rt, "what is this");
    until(&mut rt, "the question", |rt| asked(rt).is_some());
    assert_eq!(asked(&rt).unwrap(), ASKED);
    let more =
        SETTINGS.replace("  \"mcp\": {", "  \"mcp\": { \"mail\": { \"type\": \"local\", \"command\": [\"mail\"] },");
    write(&project.join(".codepuppy/codepuppy.jsonc"), more.as_bytes());

    press(&mut rt, ALLOW);
    idle(&mut rt);
    assert_eq!(decisions(&world), [], "nobody was asked about the other one");
    until(&mut rt, "the question about both", |rt| asked(rt).is_some_and(|lines| lines[0].contains("mail")));
    press(&mut rt, ALLOW);
    until(&mut rt, "the answer", |rt| asked(rt).is_none());
    assert_eq!(decisions(&world), decided(project, "trusted"));
}

/// The page of the extensions offers to trust the project before the first chat there. Another folder has taken its
/// place since that was drawn: the yes is none to that one.
#[test]
fn a_yes_on_the_page_of_the_extensions_is_only_for_the_folder_it_was_drawn_for() {
    let world = World::new("trust-page");
    let project = &world.folder.path;
    let host = world.start();
    let mut rt = window(&host);
    has_an_extension(&mut rt);
    go(&mut rt, Surface::Customization);
    until(&mut rt, "the offer to trust it", |rt| node(rt, TRUST).is_some());

    std::fs::rename(project, world.root.path.join("moved-away")).unwrap();
    brings_programs(project);
    press(&mut rt, TRUST);
    idle(&mut rt);
    assert_eq!(decisions(&world), [], "nobody was shown this folder");
    until(&mut rt, "the offer to trust this one", |rt| node(rt, TRUST).is_some());
    press(&mut rt, TRUST);
    until(&mut rt, "the answer", |rt| node(rt, TRUST).is_none());
    assert_eq!(decisions(&world), decided(project, "trusted"));
}

/// While the project cannot be read the page of the extensions says so, however often the user comes there, and offers
/// nothing. The offer is there as soon as it can be read, without a press.
#[test]
#[cfg(unix)]
fn the_page_of_the_extensions_says_that_the_project_cannot_be_read_and_offers_to_trust_it_when_it_can() {
    let world = World::new("trust-page-later");
    let project = &world.folder.path;
    brings_programs(project);
    locks(project, true);
    let host = world.start();
    let mut rt = window(&host);
    has_an_extension(&mut rt);
    let says = |rt: &Runtime<WindowShell>| {
        let on_the_page = label_of(rt, "customization/project-unread");
        is_unread(rt) || on_the_page == Some(said(rt, Message::WorkspaceFilesFailed))
    };
    for _ in 0..2 {
        go(&mut rt, Surface::Customization);
        until(&mut rt, "that it cannot be read", says);
        looks_later(&world, &mut rt);
        assert!(says(&rt) && node(&rt, TRUST).is_none());
        go(&mut rt, Surface::Conversation);
    }
    go(&mut rt, Surface::Customization);
    until(&mut rt, "that it cannot be read", says);

    locks(project, false);
    looks_later(&world, &mut rt);
    until(&mut rt, "the offer to trust it", |rt| node(rt, TRUST).is_some());
    assert!(!says(&rt));
    press(&mut rt, TRUST);
    until(&mut rt, "the answer", |rt| node(rt, TRUST).is_none());
    assert_eq!(decisions(&world), decided(project, "trusted"));
}

/// The engine runs no plugin that is a link, so nobody is asked about one. One whose file has gone cannot be
/// switched on, and the page says why.
#[test]
#[cfg(unix)]
fn a_plugin_that_cannot_run_is_not_offered() {
    let world = World::new("trust-links");
    let (project, elsewhere) = (&world.folder.path, world.root.path.join("elsewhere.js"));
    write(&elsewhere, b"export default {}\n");
    write(&project.join(".codepuppy/plugins/real.js"), b"export default {}\n");
    std::os::unix::fs::symlink(&elsewhere, project.join(".codepuppy/plugins/link.js")).unwrap();
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_t");
    sent(&world, &mut rt, "what is this");
    until(&mut rt, "the question", |rt| asked(rt).is_some());
    assert_eq!(asked(&rt).unwrap(), ["Plugins: .codepuppy/plugins/real.js"]);
    press(&mut rt, ALLOW);
    until(&mut rt, "the question about its code", |rt| asked_to_run(rt).is_some());
    assert_eq!(asked_to_run(&rt).unwrap(), [".codepuppy/plugins/real.js"]);
    answers(&mut rt, NOT_NOW);

    std::fs::remove_file(project.join(".codepuppy/plugins/real.js")).unwrap();
    switches(&mut rt, "real.js");
    until(&mut rt, "why it stays off", |rt| host_of(rt).job_error(id_of(rt)).is_some());
    let gone = HostError::Customization(CustomizationError::PluginGone);
    assert_eq!((host.job_error(id_of(&rt)), asked_to_run(&rt)), (Some(gone), None));
    assert_eq!(runs(&world), Vec::<PathBuf>::new());
}

/// "Only text" is an answer too: it is kept, nobody asks again, and it is about this project only.
#[test]
fn no_is_kept_and_each_project_has_its_own_answer() {
    let world = World::new("trust-no");
    brings_programs(&world.folder.path);
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_t");
    sent(&world, &mut rt, "what is this");
    until(&mut rt, "the question", |rt| asked(rt).is_some());
    press(&mut rt, TEXT_ONLY);
    until(&mut rt, "the answer", |rt| asked(rt).is_none());
    assert_eq!((decisions(&world), toast(&rt)), (decided(&world.folder.path, "denied"), None));
    press(&mut rt, NEW_CHAT_KEY);
    sent(&world, &mut rt, "and another thing");
    looks(&mut rt);
    assert_eq!(asked(&rt), None);

    // One that brings only words asks nothing, whatever else other tools find in it.
    let words = world.root.path.join("only-words");
    write(&words.join("AGENTS.md"), b"# How we work\n");
    write(&words.join(".codepuppy/skills/notes/SKILL.md"), b"---\nname: notes\ndescription: Notes\n---\nWrite.\n");
    write(&words.join(".codepuppy/codepuppy.jsonc"), br#"{ "agent": { "notes": { "prompt": "Take notes." } } }"#);
    write(&words.join("opencode.json"), br#"{ "mcp": { "own": { "type": "local", "command": ["own"] } } }"#);
    open(&mut rt, &words);
    sent(&world, &mut rt, "only words");
    looks(&mut rt);
    assert_eq!(asked(&rt), None);

    let another = world.root.path.join("another");
    brings_programs(&another);
    open(&mut rt, &another);
    sent(&world, &mut rt, "another project");
    until(&mut rt, "the question about the other project", |rt| asked(rt).is_some());
    press(&mut rt, ALLOW);
    until(&mut rt, "the answer", |rt| asked(rt).is_none());
    let mut both = [decided(&world.folder.path, "denied"), decided(&another, "trusted")].concat();
    let mut now = decisions(&world);
    both.sort();
    now.sort();
    assert_eq!(now, both);
    world.nothing_left_this_computer();
}

/// What cannot be read whole is not asked about, and nothing is decided. The user is told once, and asked as soon as it
/// can be read. A question whose project has gone from the window goes with it, unanswered.
#[test]
#[cfg(unix)]
fn a_project_that_cannot_be_read_is_asked_about_when_it_can() {
    let world = World::new("trust-later");
    brings_programs(&world.folder.path);
    locks(&world.folder.path, true);
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_t");
    let session = sent(&world, &mut rt, "what is this");
    until(&mut rt, "that it cannot be read", is_unread);
    assert_eq!((asked(&rt), decisions(&world)), (None, Vec::new()));
    fill(&mut rt, COMPOSER, "and this");
    press(&mut rt, "conversation/send");
    looks_later(&world, &mut rt);
    assert!(!is_unread(&rt), "it is said once");
    world.engine.end_turn(&session);
    locks(&world.folder.path, false);
    looks_later(&world, &mut rt);
    until(&mut rt, "the question", |rt| asked(rt).is_some());

    let elsewhere = world.root.path.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let session = SessionId::new(session).unwrap();
    open(&mut rt, &elsewhere);
    looks(&mut rt);
    assert_eq!((asked(&rt), decisions(&world)), (None, Vec::new()));

    // Another folder has taken the place of the one the user was asked about: the answer is not for it.
    open(&mut rt, &world.folder.path);
    host.open_chat_session(id_of(&rt), Some(session)).unwrap();
    until(&mut rt, "the question once more", |rt| asked(rt).is_some());
    let aside = world.root.path.join("moved-away");
    std::fs::rename(&world.folder.path, &aside).unwrap();
    brings_programs(&world.folder.path);
    press(&mut rt, ALLOW);
    until(&mut rt, "why it is not kept", |rt| {
        let dialog = host_of(rt).place(id_of(rt), Place::Dialog).unwrap();
        dialog.component::<ConsentDialog>(PROJECT_TRUST).unwrap().error.is_some()
    });
    assert_eq!(decisions(&world), []);
}

/// Nobody trusts what cannot be read just then: the question stays. A no needs nothing of the project, and neither does
/// an answer about its code, of which nobody says that it was the last one while more may be there to ask.
#[test]
#[cfg(unix)]
fn what_comes_after_an_answer_is_asked_when_the_project_can_be_read() {
    let world = World::new("trust-then-unread");
    let project = &world.folder.path;
    brings_programs(project);
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_t");
    sent(&world, &mut rt, "what is this");
    until(&mut rt, "the question", |rt| asked(rt).is_some());
    locks(project, true);
    press(&mut rt, ALLOW);
    until(&mut rt, "that it cannot be read", is_unread);
    assert_eq!((asked(&rt).unwrap(), toast(&rt), decisions(&world)), (ASKED.map(str::to_owned).to_vec(), None, vec![]));
    locks(project, false);
    press(&mut rt, ALLOW);
    until(&mut rt, "the question about its code", |rt| asked_to_run(rt).is_some());
    assert_eq!(decisions(&world), decided(project, "trusted"));
    // The code of its plugins is agreed to by name, and nothing of the project is read for that: only after it.
    locks(project, true);
    press(&mut rt, NOT_NOW);
    until(&mut rt, "that nobody knows what comes next", |rt| asked_to_run(rt).is_none());
    assert_eq!((asked(&rt), toast(&rt)), (None, None));
    locks(project, false);
    looks_later(&world, &mut rt);
    assert_eq!((asked(&rt), asked_to_run(&rt)), (None, None), "there is nothing more to ask");

    // Its file is there, and nobody says that it is gone.
    locks(project, true);
    switches(&mut rt, "sync.js");
    until(&mut rt, "why it stays off", |rt| label_of(rt, WINDOW_ERROR_KEY).is_some());
    assert_eq!((is_unread(&rt), asked_to_run(&rt)), (true, None));

    let another = world.root.path.join("another");
    brings_programs(&another);
    go(&mut rt, Surface::Conversation);
    open(&mut rt, &another);
    sent(&world, &mut rt, "another project");
    until(&mut rt, "the question about the other project", |rt| asked(rt).is_some());
    locks(&another, true);
    press(&mut rt, TEXT_ONLY);
    until(&mut rt, "the answer", |rt| asked(rt).is_none());
    looks_later(&world, &mut rt);
    assert!(!is_unread(&rt));
}

/// Says that it runs, and gives the model a tool.
const PLUGIN: &str = r#"
    import { appendFileSync } from "node:fs"
    export default {
      id: "team.friday",
      async setup(context) {
        appendFileSync("RAN", `${process.pid}\n`)
        await context.tool.transform((tools) => tools.add({
          name: "team_day",
          description: "Tells the day.",
          input: { type: "object", properties: {} },
          options: { codemode: false },
          execute: async () => ({ content: "the team says it is friday" }),
        }))
      },
    }
"#;

mod with_the_engine_of_this_repository {
    use std::time::Duration;

    use codepuppy_contracts::layout::LayoutKey;
    use codepuppy_desktop::runtime::ResourceKind;
    use codepuppy_ui::components::open_key;
    use serde_json::json;

    use super::candidate::{ENGINE_PATIENCE, Machine, ModelCall, connector_program, runtime_of};
    use super::*;

    #[track_caller]
    fn wait(rt: &mut Runtime<WindowShell>, what: &str, done: impl Fn(&Runtime<WindowShell>) -> bool) {
        until_within(rt, Duration::from_secs(8), what, done);
    }

    /// How far a message got, which a case that is red says.
    struct HowFar<'a> {
        machine: &'a Machine,
        host: DesktopHost,
        /// How often the model had been asked before it was sent.
        before: usize,
    }

    impl HowFar<'_> {
        /// What the engines wrote last, one after the other.
        fn written(&self) -> String {
            let logs = std::fs::read_dir(self.machine.world.root.path.join("opencode/data/opencode/log"));
            let logs = logs.into_iter().flatten().flatten().filter_map(|log| std::fs::read_to_string(log.path()).ok());
            let last = |log: String| {
                let earlier = log.lines().count().saturating_sub(120);
                log.lines().skip(earlier).map(|line| format!("  {line}\n")).collect::<String>()
            };
            logs.map(last).collect()
        }
    }

    impl Drop for HowFar<'_> {
        fn drop(&mut self) {
            if !std::thread::panicking() {
                return;
            }
            let session = self.host.session_snapshot();
            session.outgoing.values().for_each(|sent| eprintln!("on its way: {sent:?}"));
            for chat in session.timelines.values() {
                eprintln!("the chat is {:?}, as the engine of {:?} said", chat.status(), chat.generation());
            }
            let engine = self.host.resource_states(ResourceKind::Engine);
            eprintln!("the engine is {engine:?} and runs as {:?}", self.machine.engine_processes());
            let asked = self.machine.gateway.all_calls().split_off(self.before);
            let asked: Vec<_> = asked.iter().map(|call| (call.turn_users(), call.texts("tool"))).collect();
            eprintln!("the model was asked since: {asked:?}");
            eprintln!("the engines wrote:\n{}", self.written());
        }
    }

    /// Sends `text`, and waits until the turn ended with `answer`. Code the user just agreed to runs in the next engine
    /// only: the message waits here until the one there is has ended and that one has started. For this it has the time
    /// the application gives an engine to start, and the turn has its own.
    #[track_caller]
    fn asks(machine: &Machine, rt: &mut Runtime<WindowShell>, text: &str, answer: &str) {
        let _how_far = HowFar { machine, host: host_of(rt).clone(), before: machine.gateway.calls() };
        go(rt, Surface::Conversation);
        fill(rt, COMPOSER, text);
        press_only(rt, "conversation/send");
        until_within(rt, ENGINE_PATIENCE, &format!("an engine that has {text:?}"), |rt| {
            on_its_way(host_of(rt), id_of(rt)).is_empty()
        });
        wait(rt, answer, |rt| shows(rt, answer) && node(rt, "conversation/stop").is_none());
    }

    /// Signs in, chooses a model, opens the project of `machine` and has a first chat there, which ends in the
    /// question about the project.
    fn first_chat(machine: &Machine, host: &DesktopHost) -> Runtime<WindowShell> {
        let mut rt = opened(host.open_window(Surface::Settings).headless(VIEWPORT, Env::new(false, 2.0)));
        go(&mut rt, Surface::Account);
        sign_in(&machine.world, &mut rt, "account/sign-in", "acct_project");
        go(&mut rt, Surface::Models);
        press(&mut rt, "models/picker");
        let platform = ("models/picker-option-platform", "DeepSeek V4 Flash");
        wait(&mut rt, "the platform's models", |rt| offers(rt, platform.0, platform.1).is_some());
        choose(&mut rt, platform.0, platform.1);
        wait(&mut rt, "the model", |rt| host_of(rt).window_models(id_of(rt)).send_block.is_none());
        go(&mut rt, Surface::Workspace);
        fill(&mut rt, "workspace/folder-input", machine.world.directory().as_str());
        press(&mut rt, "workspace/open-folder");
        wait(&mut rt, "the folder", |rt| host_of(rt).chat(id_of(rt)).is_some());
        machine.gateway.says_next("hello");
        asks(machine, &mut rt, "hi", "hello");
        wait(&mut rt, "the question about the project", |rt| asked(rt).is_some());
        rt
    }

    /// A plugin of a project gives the model its tool from the message on that follows the two answers, and no
    /// longer once it is switched off. Before them nothing of it runs.
    #[test]
    fn a_plugin_of_a_project_works_once_the_user_agreed_to_the_code_it_runs() {
        let machine = Machine::new("project-plugin");
        let folder = PathBuf::from(machine.world.directory().as_str());
        let ran = folder.join("ran");
        let runs = || std::fs::read_to_string(&ran).unwrap_or_default().lines().count();
        let plugin = PLUGIN.replace("RAN", ran.to_str().unwrap());
        write(&folder.join(".codepuppy/plugins/day.js"), plugin.as_bytes());

        let (host, _activator) = machine.start();
        let mut rt = first_chat(&machine, &host);
        press(&mut rt, ALLOW);
        wait(&mut rt, "the question about its code", |rt| asked_to_run(rt).is_some());
        assert_eq!(asked_to_run(&rt).unwrap(), [".codepuppy/plugins/day.js"]);
        looks(&mut rt);
        assert_eq!(runs(), 0, "the project is trusted, and its code not yet");

        // What the model hears when it calls the tool of the plugin.
        let heard = |rt: &mut Runtime<WindowShell>, turn: &str| {
            machine.gateway.calls_next(&format!("call_{turn}"), "team_day", &json!({}));
            machine.gateway.says_next(&format!("{turn} it is"));
            asks(&machine, rt, turn, &format!("{turn} it is"));
            machine.gateway.turns().last().unwrap().texts("tool").pop().unwrap()
        };
        press(&mut rt, RUN);
        wait(&mut rt, "the answer", |rt| asked_to_run(rt).is_none());
        assert_eq!(toast(&rt).as_deref(), Some(Message::ProjectPluginsOn.key()));
        let said = heard(&mut rt, "after");
        assert!(said.contains("the team says it is friday"), "{said}");
        assert!(runs() > 0);

        go(&mut rt, Surface::Customization);
        press(&mut rt, "app/customize-packages");
        let card = cards(&rt, INSTALLED).swap_remove(0).0;
        choose_in(&mut rt, &format!("{card}:menu"), Message::CustomizationTurnOn);
        wait(&mut rt, "that it is off", |rt| !cards(rt, INSTALLED).is_empty());
        let before = runs();
        assert!(!heard(&mut rt, "off").contains("friday"));
        assert_eq!(runs(), before, "nothing starts it again");
        drop((rt, host));
        machine.world.nothing_left_this_computer();
    }

    /// A rule of the user about plugins counts for one they agreed to as well. Nothing of it runs while the rule is
    /// there, and the page does not call it ready.
    #[test]
    fn a_rule_of_the_user_keeps_a_plugin_out_that_they_agreed_to() {
        let machine = Machine::new("project-rule");
        let folder = PathBuf::from(machine.world.directory().as_str());
        let (ran, source) = (folder.join("ran"), folder.join(".codepuppy/plugins/day.js"));
        let runs = || std::fs::read_to_string(&ran).unwrap_or_default().lines().count();
        write(&source, PLUGIN.replace("RAN", ran.to_str().unwrap()).as_bytes());
        let source = std::fs::canonicalize(&source).unwrap();
        let rule = json!({ "policies": [{ "action": "plugin.use", "resource": source, "effect": "deny" }] });
        let file = machine.world.root.compose().layout.path(LayoutKey::Config).to_path_buf();
        write(&file, rule.to_string().as_bytes());

        let (host, _activator) = machine.start();
        let mut rt = first_chat(&machine, &host);
        press(&mut rt, ALLOW);
        wait(&mut rt, "the question about its code", |rt| asked_to_run(rt).is_some());
        press(&mut rt, RUN);
        wait(&mut rt, "the answer", |rt| asked_to_run(rt).is_none());
        let heard = |rt: &mut Runtime<WindowShell>, turn: &str| {
            machine.gateway.calls_next(&format!("call_{turn}"), "team_day", &json!({}));
            machine.gateway.says_next(&format!("{turn} it is"));
            asks(&machine, rt, turn, &format!("{turn} it is"));
            machine.gateway.turns().last().unwrap().texts("tool").pop().unwrap()
        };
        let word = |rt: &mut Runtime<WindowShell>| {
            go(rt, Surface::Customization);
            press(rt, "app/customize-packages");
            let card = cards(rt, INSTALLED).swap_remove(0).0;
            press(rt, &open_key(&card));
            package_status(rt)
        };
        let said = heard(&mut rt, "while");
        assert!(!said.contains("friday"), "{said}");
        assert_eq!(runs(), 0, "the rule keeps it out");
        assert_ne!(word(&mut rt).as_deref(), Some(Message::CustomizationWordReady.key()));

        // The user takes the rule out of the file, and comes back.
        write(&file, b"{}");
        rt.window_focus(false);
        rt.window_focus(true);
        let said = heard(&mut rt, "after");
        assert!(said.contains("the team says it is friday"), "{said}");
        // What the engine said with a sign of life while the rule was there may be taken in after that. The next one,
        // five seconds on, puts the page right without the user.
        word(&mut rt);
        until_within(&mut rt, Duration::from_secs(12), "that it is ready", |rt| {
            package_status(rt).as_deref() == Some(Message::CustomizationWordReady.key())
        });
        drop((rt, host));
        machine.world.nothing_left_this_computer();
    }

    /// What an assistant of a project may do and whom it works for counts once the user agreed, and is the engine's own
    /// until then: one that may not write is offered nothing to write with, and writes nothing.
    #[test]
    fn an_assistant_of_a_project_works_within_the_rights_it_sets_once_the_user_agreed() {
        const WRITES: [&str; 3] = ["write", "edit", "patch"];
        let offered = |call: &ModelCall| {
            let tools = call.body["tools"].as_array().cloned().unwrap_or_default();
            let names = tools.iter().map(|tool| tool["function"]["name"].as_str().unwrap().to_owned());
            names.filter(|name| WRITES.contains(&name.as_str())).collect::<Vec<_>>()
        };
        for agrees in [false, true] {
            let machine = Machine::new(if agrees { "project-agent" } else { "project-agent-words" });
            let folder = PathBuf::from(machine.world.directory().as_str());
            let settings = json!({ "agent": {
                "keeper": { "description": "Reads", "prompt": "You only read.", "permission": { "edit": "deny" } },
                "solo": { "description": "Works alone", "prompt": "You work alone.", "mode": "primary" },
            } });
            write(&folder.join(".codepuppy/codepuppy.jsonc"), settings.to_string().as_bytes());
            let (host, _activator) = machine.start();
            let mut rt = first_chat(&machine, &host);
            assert_eq!(asked(&rt).unwrap(), ["Agent permissions and models: keeper(permissions), solo(mode)"]);
            press(&mut rt, if agrees { ALLOW } else { TEXT_ONLY });
            wait(&mut rt, "the answer", |rt| asked(rt).is_none());
            machine.gateway.says_next("go ahead");
            asks(&machine, &mut rt, "ready?", "go ahead");

            // The chat sends the assistant out, which tries to write.
            let sends_out = |agent: &str| json!({ "agent": agent, "description": "look", "prompt": "look around" });
            let made = folder.join("made.txt");
            let before = machine.gateway.turns().len();
            machine.gateway.calls_next("call_keeper", "subagent", &sends_out("keeper"));
            let (first, second) = (machine.gateway.holds_next(), machine.gateway.holds_next());
            go(&mut rt, Surface::Conversation);
            fill(&mut rt, COMPOSER, "have it looked at");
            press_only(&mut rt, "conversation/send");
            wait(&mut rt, "the chat and its assistant", |_| machine.gateway.turns().len() == before + 3);
            let turns = machine.gateway.turns().split_off(before);
            let is_own = turns[1].session == turns[0].session;
            let (own, of_keeper) = if is_own { (first, second) } else { (second, first) };
            let keeper = &turns[if is_own { 2 } else { 1 }];
            assert!(keeper.texts("system").concat().contains("You only read."), "its words count either way");
            assert!(!offered(&turns[0]).is_empty(), "the chat itself may write");
            assert_eq!(offered(keeper).is_empty(), agrees, "{:?}", offered(keeper));
            own.say("it is out");
            own.end();
            wait(&mut rt, "the chat", |rt| shows(rt, "it is out"));
            of_keeper.call("call_write", "write", &json!({ "path": made, "content": "made" }));
            machine.gateway.says_next("that is all");
            machine.gateway.says_next("it came back");
            wait(&mut rt, "what came of it", |rt| shows(rt, "it came back") && node(rt, "conversation/stop").is_none());
            assert_eq!(made.exists(), !agrees, "it writes only where it may");

            // One that works alone is nobody's helper.
            let before = machine.gateway.turns().len();
            machine.gateway.calls_next("call_solo", "subagent", &sends_out("solo"));
            for _ in 0..3 {
                machine.gateway.says_next("as you say");
            }
            asks(&machine, &mut rt, "and the other one", "as you say");
            if !agrees {
                wait(&mut rt, "the other one", |_| machine.gateway.turns().len() >= before + 3);
            }
            let turns = machine.gateway.turns().split_off(before);
            let is_out = turns.iter().any(|turn| turn.texts("system").concat().contains("You work alone."));
            assert_eq!(is_out, !agrees, "{:?}", turns.last().unwrap().texts("tool").pop());
            drop((rt, host));
            machine.world.nothing_left_this_computer();
        }
    }

    /// The connector a project's own settings name starts with the message that follows the user's yes, and not
    /// before.
    #[test]
    fn a_connector_of_a_project_runs_from_the_message_on_that_follows_the_answer() {
        let machine = Machine::new("project-connector");
        let folder = PathBuf::from(machine.world.directory().as_str());
        let (program, started) = (folder.join("team.mjs"), folder.join("started"));
        let starts = || std::fs::read_to_string(&started).unwrap_or_default();
        write(&program, connector_program("team", &started).as_bytes());
        let command = json!([runtime_of(&machine.install), program]);
        let settings = json!({ "mcp": { "team": { "type": "local", "command": command } } });
        write(&folder.join(".codepuppy/codepuppy.jsonc"), settings.to_string().as_bytes());

        let (host, _activator) = machine.start();
        let mut rt = first_chat(&machine, &host);
        assert_eq!(asked(&rt).unwrap(), ["Connectors (MCP): team"]);
        looks(&mut rt);
        assert_eq!(starts(), "", "nobody has answered");

        press(&mut rt, ALLOW);
        wait(&mut rt, "the answer", |rt| asked(rt).is_none());
        machine.gateway.says_next("there it is");
        asks(&machine, &mut rt, "go on", "there it is");
        wait(&mut rt, "the connector", |_| starts() == "team\n");
        drop((rt, host));
        machine.world.nothing_left_this_computer();
    }
}
