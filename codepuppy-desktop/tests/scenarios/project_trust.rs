//! Scenario (`SPEC-project-engine-config-takeover` BR-02, BR-04, BR-06, AC-03 to AC-07): a project that brings its
//! own programs along, in `.codepuppy/`. The user is asked about it once, in its first chat, with everything named
//! that would run; the engine works by the answer from the next message on. The other settings of OpenCode a project
//! may hold are not read by this application (`SPEC-desktop-sole-authority-and-ux` BR-01).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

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

use codepuppy_contracts::entities::SessionId;
use codepuppy_desktop::bindings::project_trust::PROJECT_TRUST;
use codepuppy_desktop::bindings::sidebar::NEW_CHAT_KEY;
use codepuppy_desktop::{DesktopHost, Place, Surface, WindowShell};
use codepuppy_ui::Message;
use codepuppy_ui::components::{ConsentDialog, Toasts};
use codepuppy_ui::host::{Env, Runtime};
use entrypoints::*;
use feature_workspace::FeatureAction as WorkspaceAction;
use serde_json::Value;
use support::*;

const ALLOW: &str = "app/project-trust:allow";
const TEXT_ONLY: &str = "app/project-trust:deny";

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
    let dialog = host_of(rt).place(id_of(rt), Place::Dialog)?;
    let dialog = dialog.component::<ConsentDialog>(PROJECT_TRUST)?.clone();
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

fn decided(folder: &Path, decision: &str) -> Vec<(PathBuf, String)> {
    vec![(std::fs::canonicalize(folder).unwrap(), decision.to_owned())]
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
    until(&mut rt, "the answer", |rt| asked(rt).is_none());
    assert_eq!(decisions(&world), decided(&world.folder.path, "trusted"));
    assert_eq!(toast(&rt).as_deref(), Some(Message::ProjectTrustGranted.key()));

    // Neither another chat nor another start asks again, and what the project gets later goes by the same answer.
    write(&world.folder.path.join(".codepuppy/plugins/later.js"), b"export default {}\n");
    press(&mut rt, NEW_CHAT_KEY);
    sent(&world, &mut rt, "and another thing");
    looks(&mut rt);
    assert_eq!(asked(&rt), None);
    host.shutdown(PATIENCE);
    drop((rt, host));
    let host = world.start();
    let mut rt = window(&host);
    sent(&world, &mut rt, "on the next day");
    looks(&mut rt);
    assert_eq!((asked(&rt), decisions(&world)), (None, decided(&world.folder.path, "trusted")));
    world.nothing_left_this_computer();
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

/// What cannot be read whole is not asked about, and nothing is decided: the next time the project is entered it is
/// looked at again. A question whose project has gone from the window goes with it, unanswered.
#[test]
#[cfg(unix)]
fn a_project_that_cannot_be_read_is_asked_about_when_it_can() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new("trust-later");
    brings_programs(&world.folder.path);
    let settings = world.folder.path.join(".codepuppy/codepuppy.jsonc");
    let allows = |mode| std::fs::set_permissions(&settings, std::fs::Permissions::from_mode(mode)).unwrap();
    allows(0o000);
    let host = world.start();
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_t");
    let session = sent(&world, &mut rt, "what is this");
    looks(&mut rt);
    assert_eq!((asked(&rt), decisions(&world)), (None, Vec::new()));

    let elsewhere = world.root.path.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    open(&mut rt, &elsewhere);
    allows(0o644);
    let session = SessionId::new(session).unwrap();
    open(&mut rt, &world.folder.path);
    host.open_chat_session(id_of(&rt), Some(session.clone())).unwrap();
    until(&mut rt, "the question", |rt| asked(rt).is_some());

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
