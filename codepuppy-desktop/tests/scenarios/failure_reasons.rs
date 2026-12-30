//! Scenario (T10, T14, T16, T18): a failure with a next step of its own is told in words of its own, and the
//! step it names works in that window. What the user typed and what is on the disk stay as they were.
#![cfg(unix)]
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

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use codepuppy_contracts::entities::{
    ApprovalRequestId, ApprovalScope, CanonicalToolId, InstallScope, ServerOwner, SessionId, ToolOrigin,
};
use codepuppy_contracts::layout::{BuildChannel, LayoutKey};
use codepuppy_contracts::models::ProviderId;
use codepuppy_contracts::runtime::RuntimeState;
use codepuppy_desktop::bindings::status::WINDOW_ERROR_KEY;
use codepuppy_desktop::composition::egress::EngineEgress;
use codepuppy_desktop::composition::engine::{
    Aspect, EngineActivatorPort, EngineInstanceId, EngineRuntimePorts, EngineStart,
};
use codepuppy_desktop::runtime::{ResourceKind, StartFailure, StopReport};
use codepuppy_desktop::{Composition, DesktopHost, Surface, WindowShell};
use codepuppy_permissions::fingerprint::{ApprovalAction, ApprovalFacts};
use codepuppy_permissions::partitions::partition_of;
use codepuppy_permissions::rules::{CapabilityGrant, CapabilityRule, SavedAt};
use codepuppy_storage::PolicyDocument;
use codepuppy_ui::components::close_key;
use codepuppy_ui::host::{Env, Runtime};
use codepuppy_ui::{I18nCatalog, Locale, Message, Node, action_list_key, list_item_key};
use entrypoints::*;
use feature_conversation::{ApprovalAnswer, COMPOSER, FeatureAction};
use feature_customization::{FeatureAction as CustomizationAction, ItemRef};
use feature_settings::CAPABILITY_CLASHES;
use feature_settings::allowed::ALLOWED;
use feature_workspace::WorkspaceTab;
use packages::pid;
use production::account_of;
use serde_json::json;
use support::*;
use wave2::{RecordingReplies, Reply, start_host};

fn window(host: &DesktopHost, surface: Surface) -> Runtime<WindowShell> {
    opened(host.open_window(surface).headless(VIEWPORT, Env::new(false, 2.0)))
}

/// Why the last press of the window failed, as its status line says it.
fn failure(rt: &Runtime<WindowShell>) -> Option<Message> {
    let said = label_of(rt, WINDOW_ERROR_KEY)?;
    let is_said = |message: &&Message| Locale::ALL.iter().any(|to| I18nCatalog::new(*to).text(**message) == said);
    Some(*Message::ALL.iter().find(is_said).unwrap_or_else(|| panic!("no message reads {said:?}")))
}

fn allow(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn stored(world: &World, key: LayoutKey) -> std::path::PathBuf {
    world.root.compose().layout.path(key).to_owned()
}

// ── a file in the preview ───────────────────────────────────────────────────────────────────

/// A file that was moved away and one in a folder that was closed are two reasons, and neither is a
/// refusal of this application. Once it is back, the button beside the reason shows it.
#[test]
fn a_file_that_is_gone_or_closed_to_the_user_says_so_and_loads_again_from_there() {
    let world = World::new("reasons-preview");
    let folder = &world.folder.path;
    write(&folder.join("notes.md"), b"the notes\n");
    write(&folder.join("closed/plan.md"), b"the plan\n");
    let host = world.start();
    let mut rt = window(&host, Surface::Workspace);
    let text = rail::reads;
    let reason = |rt: &Runtime<WindowShell>| {
        ["workspace/preview-failed", "workspace/preview-blocked"].iter().find_map(|key| says(rt, key))
    };

    let (kept, away) = (folder.join("notes.md"), folder.join("notes.away"));
    rail::finds(&mut rt, "notes.md");
    std::fs::rename(&kept, &away).unwrap();
    press(&mut rt, &rail::file("notes.md"));
    assert_eq!(reason(&rt), Some(Message::WorkspaceFileGone.key()));
    assert_eq!(text(&rt), None);
    std::fs::rename(&away, &kept).unwrap();
    press(&mut rt, "workspace/preview-reload");
    until(&mut rt, "the notes", |rt| text(rt).is_some());
    assert_eq!((text(&rt).as_deref(), reason(&rt)), (Some("the notes\n"), None));
    assert!(element(&rt, "workspace/preview-reload").is_none(), "there is nothing to load again");

    // A folder that is closed says so where its files would be, and shows them once it is open.
    allow(&folder.join("closed"), 0o000);
    rail::enter(&mut rt, "closed");
    until(&mut rt, "the closed folder", |rt| element(rt, "workspace/files-read").is_some());
    allow(&folder.join("closed"), 0o700);
    press(&mut rt, "workspace/files-read");
    rail::finds(&mut rt, "plan.md");
    allow(&folder.join("closed"), 0o000);
    press(&mut rt, &rail::file("plan.md"));
    let closed = reason(&rt);
    allow(&folder.join("closed"), 0o700);
    assert_eq!(closed, Some(Message::WorkspaceFileNoPermission.key()));
    press(&mut rt, "workspace/preview-reload");
    until(&mut rt, "the plan", |rt| text(rt).is_some());
    assert_eq!(text(&rt).as_deref(), Some("the plan\n"));

    // Back at the notes they are what is loaded again, not the file that was chosen last.
    std::fs::rename(&kept, &away).unwrap();
    rail::of_file(&mut rt, Message::WorkspaceFilePrevious);
    assert_eq!(reason(&rt), Some(Message::WorkspaceFileGone.key()));
    std::fs::rename(&away, &kept).unwrap();
    press(&mut rt, "workspace/preview-reload");
    until(&mut rt, "the notes again", |rt| text(rt).as_deref() == Some("the notes\n"));
    assert_eq!(host.job_error(id_of(&rt)), None);
}

/// A file that became one nobody writes here takes no save, whatever is pressed. The page offers what
/// helps, keeps the text, and lets it be saved once the file is one of the folder again.
#[test]
fn an_edit_whose_file_is_written_here_no_more_is_kept_and_offers_another_file_instead_of_a_save() {
    let world = World::new("reasons-elsewhere");
    let folder = &world.folder.path;
    let outside = world.root.path.join("outside.txt");
    for path in [folder.join("notes.md"), folder.join("other.md"), folder.join(".git/config"), outside.clone()] {
        write(&path, b"one\n");
    }
    let host = world.start();
    let mut rt = window(&host, Surface::Workspace);
    let notes = folder.join("notes.md");
    let line = |rt: &Runtime<WindowShell>| match node(rt, feature_workspace::FOLDER_INPUT_KEY)? {
        Node::TextInput { value, .. } => Some(value),
        other => panic!("{other:?}"),
    };
    let link = |to: &Path| std::os::unix::fs::symlink(to, &notes).unwrap();
    let becomes: [(&dyn Fn(), Message); 3] = [
        (&|| link(Path::new(".git/config")), Message::WorkspaceFileProtected),
        (&|| link(&outside), Message::WorkspaceFileOutside),
        (&|| std::fs::create_dir(&notes).unwrap(), Message::WorkspaceFileNoText),
    ];
    for (happens, reason) in becomes {
        rail::enter(&mut rt, "notes.md");
        until(&mut rt, "the text", |rt| rail::reads(rt).is_some());
        rail::of_file(&mut rt, Message::WorkspaceFileEdit);
        until(&mut rt, "the line", |rt| line(rt).as_deref() == Some("one"));
        press(&mut rt, feature_workspace::FOLDER_INPUT_KEY);
        type_text(&mut rt, " mine");
        std::fs::remove_file(&notes).unwrap();
        happens();
        press(&mut rt, "workspace/file-save");
        until(&mut rt, "the reason", |rt| says(rt, "workspace/draft-problem").is_some());
        assert_eq!(says(&rt, "workspace/draft-problem"), Some(reason.key()));
        assert_eq!(says(&rt, "workspace/draft-elsewhere"), Some(Message::WorkspaceFileElsewhere.key()), "{reason:?}");
        for save in ["workspace/file-save", "workspace/file-overwrite"] {
            assert!(element(&rt, save).is_none(), "{reason:?} offers {save}, which can only fail again");
        }
        assert_eq!(line(&rt).as_deref(), Some("one mine"), "{reason:?}");
        for kept in [&outside, &folder.join(".git/config")] {
            assert_eq!(std::fs::read(kept).unwrap(), b"one\n", "{reason:?} wrote {kept:?}");
        }

        // Another file is a way out, and the text is there when the window comes back to it.
        rail::enter(&mut rt, "other.md");
        until(&mut rt, "the other file", |rt| rail::reads(rt).is_some());
        rail::of_file(&mut rt, Message::WorkspaceFilePrevious);
        until(&mut rt, "the edit again", |rt| offers(rt, "workspace/draft-line", "1  one mine").is_some());
        choose(&mut rt, "workspace/draft-line", "1  one mine");
        until(&mut rt, "its line", |rt| line(rt).as_deref() == Some("one mine"));
        if reason == Message::WorkspaceFileNoText {
            press(&mut rt, "workspace/file-discard");
            until(&mut rt, "the edit to end", |rt| line(rt).as_deref() != Some("one mine"));
            assert!(element(&rt, "workspace/editor").is_none() && notes.is_dir());
            return;
        }
        // The file is one of the folder again: what is typed from now on is saved like anything else.
        std::fs::remove_file(&notes).unwrap();
        write(&notes, b"one\n");
        press(&mut rt, feature_workspace::FOLDER_INPUT_KEY);
        type_text(&mut rt, "!");
        assert_eq!(says(&rt, "workspace/draft-elsewhere"), None);
        press(&mut rt, "workspace/file-save");
        until(&mut rt, "the save", |_| std::fs::read(&notes).unwrap() == b"one mine!\n");
        until(&mut rt, "the edit to end", |rt| element(rt, "workspace/editor").is_none());
        write(&notes, b"one\n");
    }
}

// ── the settings file ───────────────────────────────────────────────────────────────────────

/// A settings file that was damaged while a window shows what was in it takes no change. Every section says so from
/// then on, with the repair beside the reason. It keeps the old file, and what was picked can be saved after it.
#[test]
fn a_damaged_settings_file_is_named_and_repaired_from_any_section() {
    const ROW: &str = "settings/followup:row";
    let damaged: [&[u8]; 2] = [br#"{"v":1,"ui":{"appear"#, br#"{"v":1,"ui":{"general":{"followup":"later"}}}"#];
    for bytes in damaged {
        let world = World::new("reasons-settings");
        let path = stored(&world, LayoutKey::Settings);
        let host = world.start();
        let mut rt = window(&host, Surface::Settings);
        write(&path, bytes);
        press(&mut rt, "settings/followup#1");
        until(&mut rt, "the refusal", |rt| says(rt, ROW).is_some());
        assert_eq!(says(&rt, ROW), Some(Message::SettingsErrorNeedsRepair.key()));
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "the refused save wrote nothing");
        for tab in ["appearance", "keybinds", "tools", "general"] {
            press(&mut rt, &format!("settings/tab-{tab}"));
            let [reason, repair] = ["settings/health", "settings/repair"].map(|key| element(&rt, key).unwrap().rect);
            let is_in_it = reason[1] <= repair[1] && repair[1] + repair[3] <= reason[1] + reason[3];
            assert!(is_in_it, "{tab}: the repair is not beside the reason: {reason:?} {repair:?}");
            assert_eq!(out_of_view(&rt, &["settings/health", "settings/repair"]), [""; 0], "{tab}");
        }
        press(&mut rt, "settings/repair");
        until(&mut rt, "the repair", |rt| host_of(rt).settings_snapshot().ui.is_some());
        assert_eq!((says(&rt, "settings/health"), says(&rt, "settings/error")), (None, None));
        // What was picked is still there, and its row has it saved.
        press(&mut rt, &format!("{ROW}:retry"));
        until(&mut rt, "the save", |_| std::fs::read_to_string(&path).is_ok_and(|text| text.contains("\"steer\"")));
        assert_eq!(says(&rt, ROW), None);
        let backups = std::fs::read_dir(stored(&world, LayoutKey::Backups)).unwrap();
        let kept: Vec<Vec<u8>> = backups.map(|entry| std::fs::read(entry.unwrap().path()).unwrap()).collect();
        assert_eq!(kept, [bytes], "the old file is kept as it was");
    }
}

/// The settings file is whole and the disk stands in the way of it: the row that was not saved names what does,
/// and the same press works once that is mended.
#[test]
fn a_settings_file_the_disk_does_not_give_or_take_names_what_stands_in_the_way() {
    let world = World::new("reasons-settings-disk");
    let path = stored(&world, LayoutKey::Settings);
    let away = path.with_extension("away");
    let host = world.start();
    let mut rt = window(&host, Surface::Settings);
    press(&mut rt, "settings/release-notes");
    until(&mut rt, "a settings file", |_| path.exists());

    let unreadable = |is_so| allow(&path, if is_so { 0o000 } else { 0o600 });
    let read_only = |is_so| allow(&world.root.path, if is_so { 0o500 } else { 0o700 });
    let occupied = |is_so| {
        let is_folder = path.is_dir();
        if is_so {
            std::fs::rename(&path, &away).unwrap();
            std::fs::create_dir(&path).unwrap();
        } else if is_folder {
            std::fs::remove_dir(&path).unwrap();
            std::fs::rename(&away, &path).unwrap();
        }
    };
    let ways: [(Message, &dyn Fn(bool)); 3] = [
        (Message::SettingsErrorNoReadPermission, &unreadable),
        (Message::AppDataNoPermission, &read_only),
        (Message::AppDataBlocked, &occupied),
    ];
    const ROW: &str = "settings/followup:row";
    press(&mut rt, "settings/tab-general");
    // Each save has another value to write.
    for (at, (reason, happens)) in ways.iter().enumerate() {
        happens(true);
        press(&mut rt, ["settings/followup#1", "settings/followup#0"][at % 2]);
        until(&mut rt, "a reason", |rt| says(rt, ROW).is_some());
        let said = says(&rt, ROW);
        happens(false);
        assert_eq!(said, Some(reason.key()));
        press(&mut rt, "settings/followup:row:retry");
        until(&mut rt, "the save", |rt| says(rt, ROW).is_none());
    }
    let kept = std::fs::read_to_string(&path).unwrap();
    assert!(kept.contains("\"steer\""), "{kept}");
}

// ── the capability configuration ────────────────────────────────────────────────────────────

const CAPABILITY: &str = "settings/capability-text";
const CAPABILITY_PROBLEM: &str = "settings/capability-problem";
const CAPABILITY_FILE: &str = "settings/capability-file";

/// The user broke the configuration by hand. The engine goes on with the last one it could use, and the page
/// says so above the text, where it is mended. The file itself is never moved aside.
#[test]
fn a_capability_configuration_with_a_mistake_in_it_is_called_that_and_mended_in_its_field() {
    let world = World::new("reasons-capability");
    let path = stored(&world, LayoutKey::Config);
    let shown = |rt: &Runtime<WindowShell>| node(rt, CAPABILITY).is_some();
    for broken in [r#"{"mcp":"#, "[1]"] {
        write(&path, broken.as_bytes());
        let host = world.start();
        let mut rt = window(&host, Surface::Settings);
        press(&mut rt, "settings/tab-tools");
        until(&mut rt, "the configuration", shown);
        assert_eq!(says(&rt, CAPABILITY_PROBLEM), Some(Message::SettingsCapabilityBroken.key()), "{broken}");
        assert_eq!(value(&rt, CAPABILITY), broken);
        assert_eq!(text_of(&rt, CAPABILITY_FILE).as_deref(), path.to_str(), "the file it is in");

        // Mended half, it is not saved, and that is no matter of trying again either.
        press(&mut rt, CAPABILITY);
        type_text(&mut rt, "x");
        press(&mut rt, "settings/capability-save");
        until(&mut rt, "the refusal", |rt| says(rt, "settings/error").is_some());
        assert_eq!(says(&rt, "settings/error"), Some(Message::SettingsCapabilityInvalid.key()), "{broken}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);

        empty(&mut rt, CAPABILITY);
        fill(&mut rt, CAPABILITY, r#"{"permission":"ask"}"#);
        press(&mut rt, "settings/capability-save");
        until(&mut rt, "the save", |rt| says(rt, "settings/error").is_none());
        assert_eq!(says(&rt, CAPABILITY_PROBLEM), None, "{broken}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), r#"{"permission":"ask"}"#);
        assert!(!stored(&world, LayoutKey::Backups).exists(), "the user's own file was put aside");
    }
}

/// What cannot be shown as text here is mended elsewhere: the page names the file, and what keeps it.
#[test]
fn a_capability_configuration_that_cannot_be_shown_names_its_file_and_the_reason() {
    let world = World::new("reasons-capability-closed");
    let path = stored(&world, LayoutKey::Config);
    write(&path, b"{}");
    let host = world.start();
    let mut rt = window(&host, Surface::Settings);
    let ways: [(Message, &dyn Fn()); 3] = [
        (Message::SettingsErrorNoReadPermission, &|| allow(&path, 0o000)),
        (Message::SettingsCapabilityNoText, &|| write(&path, &[0xff, 0xfe, b'{', 0])),
        (Message::AppDataBlocked, &|| {
            std::fs::remove_file(&path).unwrap();
            std::fs::create_dir(&path).unwrap();
        }),
    ];
    for (reason, happens) in ways {
        happens();
        press(&mut rt, "settings/tab-general");
        press(&mut rt, "settings/tab-tools");
        until(&mut rt, "a reason", |rt| says(rt, CAPABILITY_PROBLEM).is_some());
        assert_eq!(says(&rt, CAPABILITY_PROBLEM), Some(reason.key()));
        let file = text_of(&rt, CAPABILITY_FILE);
        assert_eq!(file.as_deref(), path.to_str(), "{reason:?}");
        if path.is_file() {
            allow(&path, 0o600);
        }
    }
    std::fs::remove_dir(&path).unwrap();
    press(&mut rt, "settings/tab-general");
    press(&mut rt, "settings/tab-tools");
    until(&mut rt, "the text", |rt| says(rt, CAPABILITY_PROBLEM).is_none());
    assert!(element(&rt, CAPABILITY_FILE).is_none());
}

/// Broken by hand while a window was typing: its text is not written over that, and the page shows what is
/// there now. Saving once more is its decision.
#[test]
fn a_capability_configuration_broken_meanwhile_is_a_change_elsewhere_and_no_unreadable_file() {
    let world = World::new("reasons-capability-meanwhile");
    let path = stored(&world, LayoutKey::Config);
    let host = world.start();
    let mut rt = window(&host, Surface::Settings);
    press(&mut rt, "settings/tab-tools");
    until(&mut rt, "the configuration", |rt| node(rt, CAPABILITY).is_some());
    empty(&mut rt, CAPABILITY);
    fill(&mut rt, CAPABILITY, r#"{"permission":"ask"}"#);
    write(&path, br#"{"mcp":"#);
    press(&mut rt, "settings/capability-save");
    until(&mut rt, "the refusal", |rt| says(rt, "settings/error").is_some());
    assert_eq!(says(&rt, "settings/error"), Some(Message::SettingsCapabilityClash.key()));
    assert_eq!(std::fs::read(&path).unwrap(), br#"{"mcp":"#);
    let Some(Node::Code { text, .. }) = node(&rt, CAPABILITY_CLASHES) else { panic!("nothing to compare") };
    assert_eq!((text.as_str(), value(&rt, CAPABILITY).as_str()), (r#"- {"mcp":"#, r#"{"permission":"ask"}"#));
    press(&mut rt, "settings/capability-save");
    until(&mut rt, "the save", |rt| says(rt, "settings/error").is_none());
    assert_eq!(std::fs::read(&path).unwrap(), br#"{"permission":"ask"}"#);
}

// ── the memory ──────────────────────────────────────────────────────────────────────────────

/// A memory that was not saved stays in its dialog as it was typed: the page says why, for the press that works.
#[test]
fn a_memory_the_disk_did_not_take_says_why_and_stays_typed() {
    let mut world = World::new("reasons-memory");
    let user = TempRoot::new("reasons-memory-user", BuildChannel::Dev);
    world.user_files.default_folder = Some(user.path.clone());
    let host = world.start();
    let folder = user.path.join("Memory");
    std::fs::create_dir_all(&folder).unwrap();
    let mut rt = window(&host, Surface::Settings);
    press(&mut rt, "settings/tab-memory");
    press(&mut rt, "settings/memory-add");
    fill(&mut rt, "settings/memory-title", "small commits");
    allow(&folder, 0o500);
    press(&mut rt, "settings/memory-save");
    let is_said = |rt: &Runtime<WindowShell>, message: Message| {
        let words = I18nCatalog::new(Locale::EnUs).text(message);
        rt.elements().iter().any(|info| info.text.as_deref() == Some(words))
    };
    until(&mut rt, "its end", |rt| is_said(rt, Message::SettingsMemoryNotSaved));
    allow(&folder, 0o700);
    assert!(is_said(&rt, Message::WorkspaceFileNoPermission) || is_said(&rt, Message::AppDataNoPermission));
    assert_eq!(value(&rt, "settings/memory-title"), "small commits");
    press(&mut rt, "settings/memory-save");
    until(&mut rt, "the save", |rt| element(rt, "settings/memory-item:0").is_some());
    let stored = std::fs::read_dir(&folder).unwrap().next().unwrap().unwrap().path();
    assert!(std::fs::read_to_string(stored).unwrap().contains("title: small commits"));
}

// ── what was allowed for good ───────────────────────────────────────────────────────────────

fn allowed_command(command: &str) -> CapabilityRule {
    let saved_at = SavedAt::parse("2026-12-01").unwrap();
    let (action, resource) = (String::from("shell"), command.to_owned());
    CapabilityRule::from(CapabilityGrant { action, resource, exact: true, saved_at })
}

/// A rule that could not be taken back holds, so what keeps it matters: a folder that is closed is opened,
/// and a document nobody can read is not one to try again.
#[test]
fn a_rule_that_could_not_be_taken_back_names_what_keeps_it() {
    let world = World::new("reasons-rules");
    let path = stored(&world, LayoutKey::PolicyCapabilityRules);
    let composition = world.root.compose();
    let user = partition_of(&ApprovalScope::User, None).unwrap();
    composition.policy.save_rules(&[user], &[allowed_command("ls")]).unwrap();
    let whole = std::fs::read(&path).unwrap();
    let host = world.start();
    let mut rt = window(&host, Surface::Settings);
    press(&mut rt, "settings/tab-tools");
    let is_listed = |rt: &Runtime<WindowShell>| node(rt, &list_item_key(ALLOWED, 0)).is_some();
    until(&mut rt, "the rule", |rt| is_listed(rt));
    let folder = path.parent().unwrap();
    let ways: [(Message, &dyn Fn(bool)); 2] = [
        (Message::AppDataNoPermission, &|is_so| allow(folder, if is_so { 0o500 } else { 0o700 })),
        (Message::AppRecordUnreadable, &|is_so| write(&path, if is_so { b"{ \"version\": 99 }" } else { &whole })),
    ];
    let take_back = list_item_key(ALLOWED, 0);
    let why = |rt: &Runtime<WindowShell>| says(rt, "settings/allowed-failed");
    for (reason, happens) in ways {
        happens(true);
        press(&mut rt, &take_back);
        until(&mut rt, "a reason", |rt| why(rt).is_some());
        let said = why(&rt);
        happens(false);
        assert_eq!((said, failure(&rt)), (Some(reason.key()), None), "it is said where the rule is");
        press(&mut rt, "settings/tab-general");
        press(&mut rt, "settings/tab-tools");
        until(&mut rt, "the rule again", |rt| is_listed(rt));
    }
    press(&mut rt, &take_back);
    until(&mut rt, "the rule to go", |rt| !is_listed(rt));
    assert_eq!((why(&rt), failure(&rt)), (None, None));
}

/// A damaged document of the tools is put aside after what was allowed for good in the same place has gone. As long as
/// one of the two could not be written the page says that this was not saved, and the next press does the rest. What
/// was allowed for every place stays.
#[test]
fn a_reset_of_the_tools_that_ended_half_way_says_so_and_the_next_press_ends_it() {
    let mut world = World::new("reasons-reset");
    let [is_damaged, is_closed] = [true, false].map(|is_so| Arc::new(AtomicBool::new(is_so)));
    let (damaged, closed, engine) = (is_damaged.clone(), is_closed.clone(), world.engine.state.clone());
    let said = |status, answer| entrypoints::Reply::Json(status, answer);
    // The engine has a project for every folder, also where there is no repository.
    let project = codepuppy_engine::project_of(&world.directory()).unwrap().unwrap().as_str().to_owned();
    // The extension of the engine moves the document away, unless its folder is closed.
    let answer = move |asked: &Asked| match asked.line.strip_prefix("POST /api/rpc/codepuppy.tool-policy/") {
        None => Engine::answer(&mut engine.lock().unwrap(), asked),
        Some("reset") if closed.load(Ordering::SeqCst) => said(400, json!({ "type": "write-failed" })),
        Some("reset") => {
            damaged.store(false, Ordering::SeqCst);
            said(200, json!({ "output": { "workspace": project } }))
        }
        Some(_) => {
            let damage = json!({ "status": "quarantined", "reason": "no JSON" });
            let user = if damaged.load(Ordering::SeqCst) { damage } else { json!({ "status": "absent" }) };
            let rules = json!({
                "version": 1, "partition": { "account": "anonymous", "workspace": project }, "user": user,
                "managed": { "status": "ok" }, "classRecords": [], "services": [],
                "invalid": { "count": 0, "entries": [] },
            });
            said(200, json!({ "output": rules }))
        }
    };
    Arc::get_mut(&mut world.engine).unwrap().url = serve(answer);
    let host = world.start();
    let mut rt = window(&host, Surface::Settings);
    let project_id = host.workspaces_snapshot().open[0].project.clone();
    let here = ApprovalScope::Project { workspace_key: project_id.as_str().to_owned(), project_id };
    let policy = world.root.compose().policy;
    for (scope, commands) in [(ApprovalScope::User, &["date"][..]), (here, &["ls", "pwd"])] {
        let rules: Vec<_> = commands.iter().copied().map(allowed_command).collect();
        policy.save_rules(&[partition_of(&scope, None).unwrap()], &rules).unwrap();
    }
    press(&mut rt, "settings/tab-tools");
    let is_listed = |rt: &Runtime<WindowShell>, at| node(rt, &list_item_key(ALLOWED, at)).is_some();
    let listed = |rt: &Runtime<WindowShell>| (0..).take_while(|at| is_listed(rt, *at)).count();
    until(&mut rt, "the damage", |rt| listed(rt) == 3 && node(rt, "settings/tools-reset").is_some());

    // What the page says then, whether the document is still there, and how many rules it lists.
    let mut comes_of = |key: &str| {
        press(&mut rt, key);
        until(&mut rt, "the end of it", |rt| host_of(rt).pending_background_jobs() == 0);
        (says(&rt, "settings/tools-reset-failed"), is_damaged.load(Ordering::SeqCst), listed(&rt))
    };
    let not_saved = Some(Message::SettingsToolsNotSaved.key());
    let rules = stored(&world, LayoutKey::PolicyCapabilityRules);
    allow(rules.parent().unwrap(), 0o500);
    let said = comes_of("settings/tools-reset");
    allow(rules.parent().unwrap(), 0o700);
    assert_eq!(said, (not_saved, true, 3), "the rules hold, so the document stays too");
    is_closed.store(true, Ordering::SeqCst);
    assert_eq!(comes_of("settings/tools-reset-retry"), (not_saved, true, 1));
    is_closed.store(false, Ordering::SeqCst);
    assert_eq!(comes_of("settings/tools-reset-retry"), (None, false, 1));
    assert_eq!(says(&rt, "settings/tools-damaged"), None);
}

// ── the sign-in and the keys of the user's own ──────────────────────────────────────────────

/// The keys are sealed with the keychain. When it is closed, or the disk is, the form and the window name
/// that, and the same press stores the key once it is open.
#[test]
fn a_key_that_was_not_stored_names_the_keychain_or_the_disk_and_the_same_press_stores_it() {
    let world = World::new("reasons-keys");
    let folder = stored(&world, LayoutKey::ByokKeys).parent().unwrap().to_path_buf();
    std::fs::create_dir_all(&folder).unwrap();
    let locked = |is_so| world.keys.locked.store(is_so, Ordering::SeqCst);
    let closed = |is_so| allow(&folder, if is_so { 0o500 } else { 0o700 });
    let ways: [(Message, &dyn Fn(bool)); 2] =
        [(Message::AppKeychainUnavailable, &locked), (Message::AppDataNoPermission, &closed)];
    let host = world.start();
    let mut rt = window(&host, Surface::Models);
    press(&mut rt, "models/picker");
    for (reason, happens) in ways {
        // A provider the application knows, and an endpoint of the user's own, whose document is stored.
        press(&mut rt, "models/byok-missing#0:edit");
        fill(&mut rt, "models/custom-key", "sk-typed-0001");
        let known = entries(&rt, "models/byok-configured").len();
        happens(true);
        press(&mut rt, "models/byok-save");
        until(&mut rt, "a reason", |rt| says(rt, "models/custom-problem").is_some());
        let said = (failure(&rt), says(&rt, "models/custom-problem"));
        happens(false);
        assert_eq!(said, (Some(reason), Some(reason.key())));
        press(&mut rt, "models/byok-save");
        until(&mut rt, "the key", |rt| entries(rt, "models/byok-configured").len() == known + 1);
    }
}

/// Nobody has to sign in again now, and the user hears why it will have to be done the next time.
#[test]
fn a_sign_in_that_was_not_kept_says_what_stood_in_the_way_and_until_when_it_holds() {
    let locked = |world: &World, is_so| world.keys.locked.store(is_so, Ordering::SeqCst);
    let closed = |world: &World, is_so| {
        let folder = stored(world, LayoutKey::Auth).parent().unwrap().to_path_buf();
        std::fs::create_dir_all(&folder).unwrap();
        allow(&folder, if is_so { 0o500 } else { 0o700 });
    };
    let occupied = |world: &World, is_so| {
        let auth = stored(world, LayoutKey::Auth);
        if is_so { std::fs::create_dir_all(&auth).unwrap() } else { std::fs::remove_dir(&auth).unwrap() }
    };
    type Way<'a> = &'a dyn Fn(&World, bool);
    let ways: [(&str, Message, Way); 3] = [
        ("reasons-sign-in-locked", Message::AccountNotKeptKeychain, &locked),
        ("reasons-sign-in-closed", Message::AccountNotKeptNoPermission, &closed),
        ("reasons-sign-in-occupied", Message::AccountNotKept, &occupied),
    ];
    for (name, reason, happens) in ways {
        let world = World::new(name);
        let host = world.start();
        let mut rt = window(&host, Surface::Account);
        // The challenge of the sign-in is stored too, before the browser opens.
        world.platform.state().signing_in = String::from("alice");
        press(&mut rt, "account/sign-in");
        happens(&world, true);
        let link = format!("codepuppy://auth/callback?state={}&code=code-alice", world.browser.last_state());
        host.ingest_deep_link(&link).unwrap();
        until(&mut rt, "a reason", |rt| failure(rt).is_some());
        let said = failure(&rt);
        happens(&world, false);
        assert_eq!(said, Some(reason), "{name}");
        assert_eq!(account_of(&host).as_deref(), Some("alice"), "{name}: it holds until the application ends");
        host.shutdown(std::time::Duration::from_secs(5));
        drop((rt, host));
        let host = world.start();
        let mut rt = window(&host, Surface::Account);
        // Where nothing could be written, the challenge that was answered is still there as well.
        until(&mut rt, "what was stored", |rt| {
            ["account/sign-in", "account/pkce-cancel"].iter().any(|key| element(rt, key).is_some())
        });
        assert_eq!(account_of(&host), None, "{name}");
        if element(&rt, "account/pkce-cancel").is_some() {
            press(&mut rt, "account/pkce-cancel");
        }
        until(&mut rt, "the sign-in button", |rt| element(rt, "account/sign-in").is_some());
    }
}

// ── the endpoints of the user's own ─────────────────────────────────────────────────────────

fn type_endpoint(rt: &mut Runtime<WindowShell>) {
    press(rt, "models/picker");
    press(rt, "models/custom-add");
    fill(rt, "models/custom-id", "my-lab");
    fill(rt, "models/custom-name", "Lab");
    fill(rt, "models/custom-url", "https://lab.example.test/v1");
    fill(rt, "models/custom-model", "lab-large");
}

/// The document took the endpoint and nobody could confirm that it lasts. That is not "not saved": the
/// document is read, the endpoint is in the list, and what was typed is still in the form.
#[test]
fn an_endpoint_whose_save_nobody_confirmed_is_looked_up_and_not_called_lost() {
    let world = World::new("reasons-unconfirmed");
    let host = world.start();
    let mut rt = window(&host, Surface::Models);
    type_endpoint(&mut rt);
    let document = stored(&world, LayoutKey::CustomProviders);
    let folder = document.parent().unwrap();
    // It can be written and looked up in, but not opened to have it put on the disk.
    allow(folder, 0o300);
    press(&mut rt, "models/custom-save");
    until(&mut rt, "the end of the save", |rt| host_of(rt).job_error(id_of(rt)).is_some());
    allow(folder, 0o700);
    assert_eq!(failure(&rt), Some(Message::ModelsCustomUnconfirmed));
    let bytes = std::fs::read(&document).unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("lab-large"));
    let lab = ProviderId::new("my-lab").unwrap();
    assert!(host.models_snapshot().custom_providers.unwrap().contains(&lab), "it was read again");
    assert_eq!(entries(&rt, "models/custom-enabled"), ["Lab"]);
    assert_eq!(value(&rt, "models/custom-model"), "lab-large");

    press(&mut rt, "models/custom-save");
    until(&mut rt, "the confirmed save", |rt| element(rt, "models/custom-id").is_none());
    assert_eq!((failure(&rt), entries(&rt, "models/custom-enabled")), (None, vec![String::from("Lab")]));
    assert_eq!(std::fs::read(&document).unwrap(), bytes, "one endpoint, once");
}

/// Endpoints that are stored and cannot be read are neither the settings nor lost: they are never
/// written over.
#[test]
fn endpoints_that_cannot_be_read_are_named_and_kept() {
    let world = World::new("reasons-endpoints");
    let document = stored(&world, LayoutKey::CustomProviders);
    // Of another version than this build knows.
    let foreign = br#"{"v":9,"providers":[]}"#;
    write(&document, foreign);
    let host = world.start();
    let mut rt = window(&host, Surface::Models);
    type_endpoint(&mut rt);
    press(&mut rt, "models/custom-save");
    until(&mut rt, "the refusal", |rt| host_of(rt).job_error(id_of(rt)).is_some());
    assert_eq!(failure(&rt), Some(Message::ModelsCustomUnreadable));
    assert_eq!(std::fs::read(&document).unwrap(), foreign);
    assert_eq!(value(&rt, "models/custom-url"), "https://lab.example.test/v1");
}

/// Another window removed the endpoint first. Pressing again would never work; choosing again does. The one
/// that has its place by then is not meant.
#[test]
fn an_endpoint_another_window_removed_is_not_there_to_be_removed() {
    let world = World::new("reasons-removed");
    let host = world.start();
    let mut rt = window(&host, Surface::Models);
    type_endpoint(&mut rt);
    press(&mut rt, "models/custom-save");
    until(&mut rt, "the endpoint", |rt| entries(rt, "models/custom-enabled") == ["Lab"]);
    press(&mut rt, "models/custom-add");
    for (field, text) in [("id", "my-shop"), ("name", "Shop"), ("url", "https://shop.example.test"), ("model", "till")]
    {
        fill(&mut rt, &format!("models/custom-{field}"), text);
    }
    press(&mut rt, "models/custom-save");
    until(&mut rt, "the other endpoint", |rt| entries(rt, "models/custom-enabled") == ["Lab", "Shop"]);
    let mut other = window(&host, Surface::Models);
    press(&mut other, "models/picker");
    let remove = action_list_key("models/custom-enabled", 0, "remove");
    press_only(&mut rt, &remove);
    settle_writes(&mut rt);
    // The picture this window shows has them both.
    press_only(&mut other, &remove);
    settle_writes(&mut other);
    assert_eq!((failure(&rt), failure(&other)), (None, Some(Message::AppItemChanged)));
    assert_eq!(entries(&other, "models/custom-enabled"), ["Shop"]);
}

// ── extensions ──────────────────────────────────────────────────────────────────────────────

/// A folder that cannot be written and a package another window took away are two reasons with two ways
/// out, and neither is a save to press again.
#[test]
fn an_extension_that_could_not_change_says_what_stands_in_the_way() {
    let world = World::new("reasons-extensions");
    publish_catalog(&world.platform);
    let host = world.start();
    let mut rt = window(&host, Surface::Customization);
    show_catalog(&mut rt);
    let video = pid("package:video");
    let packages = stored(&world, LayoutKey::Packages);
    std::fs::create_dir_all(&packages).unwrap();
    allow(&packages, 0o500);
    let install = install_key(&rt, "Audio and video");
    press(&mut rt, &install);
    until(&mut rt, "the refusal", |rt| host_of(rt).job_error(id_of(rt)).is_some());
    allow(&packages, 0o700);
    assert_eq!(failure(&rt), Some(Message::AppDataNoPermission));
    assert_eq!(host.package_state(&video, &InstallScope::Global), None, "nothing is installed");
    install_offered(&mut rt, "Audio and video", &video);
    assert_eq!(failure(&rt), None);

    let mut other = window(&host, Surface::Customization);
    open_installed(&mut other, &video);
    choose_in(&mut rt, DETAIL_MENU, Message::CustomizationRemove);
    // This window was pressed before it drew that.
    let item = ItemRef { id: video.clone(), scope: InstallScope::Global };
    host.customization_action(id_of(&other), CustomizationAction::Uninstall(item)).unwrap();
    settle_writes(&mut other);
    assert_eq!((failure(&rt), failure(&other)), (None, Some(Message::AppItemChanged)));
    assert_eq!(host.package_state(&video, &InstallScope::Global), None);
}

// ── approvals ───────────────────────────────────────────────────────────────────────────────

struct Asking {
    composition: Composition,
    replies: Arc<RecordingReplies>,
    host: DesktopHost,
    _root: TempRoot,
}

fn asking(name: &str) -> Asking {
    let root = TempRoot::new(name, BuildChannel::Dev);
    let composition = fixtures::sealed_composition(&root);
    let replies = RecordingReplies::new(&composition);
    let mut world = wave2::World::new(clock());
    world.replies = Some(Arc::clone(&replies));
    let host = start_host(&composition, config(Locale::ZhCn), &world);
    Asking { composition, replies, host, _root: root }
}

fn chat(host: &DesktopHost) -> Runtime<WindowShell> {
    let mut rt = runtime(host.open_window(Surface::Conversation), false);
    host.open_chat_session(rt.state.window(), Some(SessionId::new("ses_reasons").unwrap())).unwrap();
    refresh(&mut rt);
    rt
}

/// The engine asks to run `line` in the chat of `rt`.
fn ask(rt: &mut Runtime<WindowShell>, name: &str, line: &str) {
    let host = host_of(rt).clone();
    let chat = host.chat(rt.state.window()).unwrap();
    let facts = ApprovalFacts {
        canonical_tool_id: CanonicalToolId::new("builtin:shell").unwrap(),
        origin: ToolOrigin::Builtin,
        namespace: None,
        action: ApprovalAction::Shell { program: String::from("cargo") },
        normalized_resources: vec![line.to_owned()],
        binding_evidence_digest: None,
        workspace_directory: Some(chat.directory),
        target_identity: None,
    };
    host.approval_asked(ApprovalRequestId::new(name).unwrap(), chat.session.unwrap(), facts, name).unwrap();
    refresh(rt);
}

/// An answer that was not remembered, one that nobody confirmed and one that came too late are three
/// reasons. The first two leave the request to be answered in the way they name, the last needs nothing.
#[test]
fn an_answer_that_did_not_settle_says_how_the_request_is_settled() {
    let Asking { composition, replies, host, _root } = asking("reasons-approval");
    let (mut rt, mut other) = (chat(&host), chat(&host));
    let sent = || replies.sent().into_iter().map(|sent| sent.reply).collect::<Vec<_>>();
    press(&mut rt, COMPOSER);
    type_text(&mut rt, "meanwhile");

    ask(&mut rt, "apr_kept", "cargo build");
    let rules = composition.policy.path(PolicyDocument::CapabilityRules).to_path_buf();
    let folder = rules.parent().unwrap();
    std::fs::create_dir_all(folder).unwrap();
    allow(folder, 0o500);
    press(&mut rt, &card("allow-always"));
    allow(folder, 0o700);
    assert_eq!(failure(&rt), Some(Message::ApprovalNotRemembered));
    assert!(sent().is_empty() && !rules.exists());
    press(&mut rt, &card("allow-once"));
    assert_eq!((failure(&rt), sent()), (None, vec![Reply::Once]));

    ask(&mut rt, "apr_lost", "cargo test");
    *replies.lose.lock().unwrap() = 1;
    press(&mut rt, &card("allow-once"));
    assert_eq!(failure(&rt), Some(Message::ApprovalUnconfirmed));
    press(&mut rt, &card("allow-once"));
    assert_eq!((failure(&rt), host.pending_approvals().len()), (None, 0), "the same answer settles it");

    ask(&mut rt, "apr_late", "cargo doc");
    refresh(&mut other);
    press_only(&mut rt, &card("deny"));
    // As a press on the card the other window still draws: the button goes with the next frame.
    let late = FeatureAction::AnswerApproval(ApprovalAnswer::AllowOnce);
    host.conversation_action(other.state.window(), late).unwrap();
    settle_writes(&mut rt);
    settle_writes(&mut other);
    assert_eq!(failure(&other), Some(Message::ApprovalGone));
    assert_eq!(sent().last(), Some(&Reply::Reject), "the late answer reached nobody");
    assert_eq!(host.draft(rt.state.window()), "meanwhile");
}

// ── what the host hears from an adapter ─────────────────────────────────────────────────────

/// A file that is found and then not read, and a document nothing makes pages of: each says which, and
/// the button beside it loads the same file once that is mended.
#[test]
fn a_file_that_is_not_read_and_a_document_that_is_not_converted_are_two_reasons() {
    let world = World::new("reasons-read");
    let folder = &world.folder.path;
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/codepuppy-preview/samples");
    write(&folder.join("notes.md"), b"the notes\n");
    write(&folder.join("minutes.docx"), b"no document");
    let host = world.start();
    let mut rt = window(&host, Surface::Workspace);
    let reason = |rt: &Runtime<WindowShell>| says(rt, "workspace/preview-failed");
    let shows_text = |rt: &Runtime<WindowShell>, text: &str| {
        rt.elements().iter().any(|info| info.text.as_deref().is_some_and(|shown| shown.contains(text)))
    };

    allow(&folder.join("notes.md"), 0o000);
    rail::enter(&mut rt, "notes.md");
    until(&mut rt, "a reason", |rt| reason(rt).is_some());
    allow(&folder.join("notes.md"), 0o600);
    assert_eq!(reason(&rt), Some(Message::WorkspaceFileNoPermission.key()));
    press(&mut rt, "workspace/preview-reload");
    until(&mut rt, "the notes", |rt| shows_text(rt, "the notes"));

    rail::enter(&mut rt, "minutes.docx");
    until(&mut rt, "a reason", |rt| reason(rt).is_some());
    assert_eq!(reason(&rt), Some(Message::WorkspacePreviewNotConverted.key()));
    std::fs::copy(samples.join("textutil.docx"), folder.join("minutes.docx")).unwrap();
    press(&mut rt, "workspace/preview-reload");
    until(&mut rt, "the pages", |rt| shows_text(rt, "会议纪要"));
    assert_eq!(reason(&rt), None);
}

/// A file that is not attached is not a run that failed. What was typed stays, and the same file is attached
/// once it is there, may be read, or is one.
#[test]
fn a_file_that_could_not_be_attached_says_why_and_can_be_dropped_again() {
    let world = World::new("reasons-attach");
    let folder = &world.folder.path;
    write(&folder.join("closed.mp3"), b"no tune");
    allow(&folder.join("closed.mp3"), 0o000);
    let pipe = folder.join("pipe.txt");
    assert!(std::process::Command::new("/usr/bin/mkfifo").arg(&pipe).status().unwrap().success());
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation);
    fill(&mut rt, COMPOSER, "typed before");
    let mends: [(&str, Message, &dyn Fn()); 3] = [
        ("later.txt", Message::ConversationFileGone, &|| write(&folder.join("later.txt"), b"here")),
        ("closed.mp3", Message::ConversationFileNoPermission, &|| allow(&folder.join("closed.mp3"), 0o600)),
        ("pipe.txt", Message::ConversationAttachmentUnusable, &|| {
            std::fs::remove_file(&pipe).unwrap();
            write(&pipe, b"a file now");
        }),
    ];
    for (before, (name, reason, mend)) in mends.into_iter().enumerate() {
        rt.drop_files(vec![folder.join(name)], None);
        until(&mut rt, "a reason", |rt| label_of(rt, WINDOW_ERROR_KEY).is_some());
        assert_eq!(label_of(&rt, WINDOW_ERROR_KEY), Some(I18nCatalog::new(Locale::EnUs).filled(reason, name)));
        assert_eq!((attached(&rt).len(), value(&rt, COMPOSER).as_str()), (before, "typed before"));
        mend();
        attach(&mut rt, &folder.join(name));
        assert_eq!((attached(&rt).pop().as_deref(), failure(&rt)), (Some(name), None));
    }
}

/// No terminal starts in a folder that is gone or closed. That is not one to simply try again, and a
/// terminal starts there once the folder is as it was.
#[test]
fn a_terminal_without_its_folder_names_the_folder() {
    let world = World::new("reasons-terminal");
    let mut composed = world.compose();
    let terminals = composed.environment.pty.take().unwrap();
    composed.environment.pty = Some(Arc::new(PlainShells(terminals)));
    let host = composed.desktop_host(world.config(Some(world.directory())));
    let mut rt = window(&host, Surface::Workspace);
    until(&mut rt, "the folder", |rt| element(rt, "workspace/tab-terminal").is_some());
    let folder = &world.folder.path;
    let away = folder.with_extension("away");
    let gone = |is_gone| {
        let (from, to) = if is_gone { (folder, &away) } else { (&away, folder) };
        std::fs::rename(from, to).unwrap();
    };
    let closed = |is_closed| allow(folder, if is_closed { 0o000 } else { 0o700 });
    let ways: [(Message, &dyn Fn(bool)); 2] =
        [(Message::WorkspaceFolderMissing, &gone), (Message::WorkspaceAuthorizationRequired, &closed)];
    for (reason, happens) in ways {
        rail::turn_to(&mut rt, WorkspaceTab::Terminal);
        happens(true);
        press(&mut rt, "workspace/terminal-new");
        until(&mut rt, "a reason", |rt| failure(rt).is_some());
        let said = failure(&rt);
        happens(false);
        assert_eq!(said, Some(reason));
        assert!(element(&rt, "workspace/terminal-none").is_some(), "nothing runs");
        terminal(&mut rt);
        press(&mut rt, &close_key(feature_workspace::TERMINALS_KEY, 0));
        until(&mut rt, "its end", |rt| element(rt, "workspace/terminal-none").is_some());
    }
}

/// The engine, of which nobody can say that it ended when it was told to.
struct Lingering {
    engine: Arc<Engine>,
}

impl EngineActivatorPort for Lingering {
    fn engine_owner(&self) -> ServerOwner {
        self.engine.engine_owner()
    }

    fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
        self.engine.activate_engine(start)
    }

    fn deactivate_engine(&self, instance: EngineInstanceId, within_ms: u32) -> StopReport {
        self.engine.deactivate_engine(instance, within_ms);
        StopReport::Unconfirmed
    }

    fn disconnect_engine(&self, instance: EngineInstanceId) {
        self.engine.disconnect_engine(instance);
    }

    fn leave_through(&self, egress: Arc<EngineEgress>) {
        self.engine.leave_through(egress);
    }

    fn is_behind(&self, instance: EngineInstanceId, aspect: Aspect) -> bool {
        self.engine.is_behind(instance, aspect)
    }
}

/// A chat page on which every engine so far was told to end, and none did for all that is known.
fn no_engine_ended(name: &str) -> (World, DesktopHost, Runtime<WindowShell>) {
    let world = World::new(name);
    let host = world.compose_with(Arc::new(Lingering { engine: world.engine.clone() }));
    let host = host.desktop_host(world.config(Some(world.directory())));
    let mut rt = window(&host, Surface::Conversation);
    ready_to_chat(&world, &mut rt, "acct_c");
    // The one that was warmed up was told to end with the sign-in. Nobody uses the account's, so it is, too.
    let engines = |rt: &Runtime<WindowShell>| host_of(rt).resource_states(ResourceKind::Engine);
    // They are listed in no order.
    until(&mut rt, "the end of the first", |rt| {
        let states = engines(rt);
        states.len() == 2 && [RuntimeState::Degraded, RuntimeState::Ready].iter().all(|state| states.contains(state))
    });
    until(&mut rt, "the idle stop", |rt| {
        world.clock.advance_millis(60_000);
        engines(rt) == [RuntimeState::Degraded; 2]
    });
    (world, host, rt)
}

/// While an engine of before may still run no other one starts, however often it is asked for. The window
/// says so instead of "not connected yet", and the reopened app has the text again and sends it.
#[test]
fn a_prompt_no_engine_can_take_any_more_says_to_reopen_the_app() {
    let (world, host, mut rt) = no_engine_ended("reasons-stuck");
    fill(&mut rt, COMPOSER, "整理会议记录");
    for press_of in ["the first press", "the next one"] {
        press(&mut rt, "conversation/send");
        until(&mut rt, press_of, |rt| failure(rt).is_some() && host_of(rt).pending_background_jobs() == 0);
        assert_eq!(failure(&rt), Some(Message::ConversationEngineStuck), "{press_of}");
        assert_eq!(value(&rt, COMPOSER), "整理会议记录");
    }
    go(&mut rt, Surface::Models);
    assert_eq!(says(&rt, "models/send-blocked"), Some(Message::ConversationEngineStuck.key()));
    drop((rt, host));

    let host = world.start();
    let mut rt = window(&host, Surface::Models);
    press(&mut rt, "models/picker");
    until(&mut rt, "the models", |rt| offers(rt, "models/picker-option-platform", "DeepSeek V4 Flash").is_some());
    choose(&mut rt, "models/picker-option-platform", "DeepSeek V4 Flash");
    go(&mut rt, Surface::Conversation);
    assert_eq!(value(&rt, COMPOSER), "整理会议记录", "the text is there again");
    press(&mut rt, "conversation/send");
    until(&mut rt, "the turn", |_| world.engine.prompts_of("整理会议记录") == 1);
}

/// A chat of before is read by an engine, too. Where none starts for the same reason the window names that one, and
/// not a connection that is missing.
#[test]
fn a_chat_of_before_names_the_engine_that_may_still_run() {
    let (world, host, mut rt) = no_engine_ended("reasons-stuck-chat");
    let directory = world.directory().as_str().replace('/', "%2F");
    host.ingest_deep_link(&format!("codepuppy://chat?directory={directory}&session=ses_before")).unwrap();
    until(&mut rt, "a reason", |rt| failure(rt).is_some() && host_of(rt).pending_background_jobs() == 0);
    assert_eq!(failure(&rt), Some(Message::AppEngineUnconfirmed));
}
