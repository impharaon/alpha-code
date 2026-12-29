//! Scenario (wave 1, T10/T13): the settings page, the memories, deep links and data clear as
//! the desktop host composes them. Two windows edit disjoint groups across every settings
//! section and every edit lands exactly once; text typed into the settings fields through keys
//! and the input method stays the window's until it is applied; every memory is a file in the
//! folder of the user, which the page lists, adds, changes, gives to a project and deletes; an
//! edit of that file outside the desktop is never overwritten by a window still holding the old
//! text, and a proposed memory is confirmed or deleted with its own buttons; links that arrive before
//! any window is ready wait and land in arrival order on the first frame, and a chat link opens its
//! own workspace and session without touching another draft; the engine keeps its projection of the
//! capability config while the user mends it; and a clear wipes only after every writer drained,
//! a data clear emptying the data root and nothing outside it, the memories included.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/desktop.rs"]
mod support;

#[path = "../support/wave1.rs"]
mod fixtures;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use codepuppy_account::{AuthState, Edition};
use codepuppy_contracts::entities::{SessionId, WindowId};
use codepuppy_contracts::layout::{BuildChannel, LayoutKey};
use codepuppy_desktop::bindings::status::TOAST_KEY;
use codepuppy_desktop::{DesktopHost, LinkOutcome, Surface, WindowShell};
use codepuppy_engine::{KeepCause, LastGoodState, ProjectionOutcome};
use codepuppy_settings::{CapabilityEdit, CapabilityEditError, CapabilityKey};
use codepuppy_ui::components::{Component, SettingRow};
use codepuppy_ui::host::{Ime, Key, Mods, Runtime};
use codepuppy_ui::{ChoiceLabel, I18nCatalog, Locale, Node};
use codepuppy_workspace::{ClearAbortReason, ClearLevel, ClearPhase, InterfaceLanguage};
use feature_conversation::COMPOSER;
use feature_models::DRAFT_KEY;
use feature_settings::{FeatureAction as SettingsAction, SettingsSectionTab};
use fixtures::*;
use serde_json::json;
use support::*;

/// The memories `rt` lists: what each is called and which chats use it.
fn memories(rt: &Runtime<WindowShell>) -> Vec<[String; 2]> {
    let host = host_of(rt);
    let page = host.page(rt.state.window()).unwrap();
    let say = I18nCatalog::new(Locale::EnUs);
    let text = |label: ChoiceLabel| match label {
        ChoiceLabel::Text(text) => text,
        ChoiceLabel::Message(key) => say.text_or_key(key).to_owned(),
    };
    let row = |index| page.component::<SettingRow>(&format!("settings/memory-item:{index}")).cloned();
    let said = |row: SettingRow| {
        let about = text(row.description.unwrap());
        [text(row.title), about.rsplit_once(" · ").unwrap().0.to_owned()]
    };
    (0..).map_while(row).map(said).collect()
}

/// Redraws `rt` as the loop of the application does until `done`: what another program wrote is found by itself.
fn follow(rt: &mut Runtime<WindowShell>, what: &str, done: impl Fn(&Runtime<WindowShell>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done(rt) {
        assert!(Instant::now() < deadline, "no {what}: {:?}", memories(rt));
        std::thread::sleep(Duration::from_millis(5));
        refresh(rt);
    }
}

/// The names of the files in the folder of the memories.
fn memory_files(user: &TempRoot) -> Vec<PathBuf> {
    let Ok(listed) = fs::read_dir(user.path.join("Memory")) else { return Vec::new() };
    let mut files: Vec<_> = listed.map(|file| file.unwrap().path()).collect();
    files.sort();
    files
}

/// The lines of the head of `file` without its identity, and the text below it.
fn memory_text(file: &Path) -> (Vec<String>, String) {
    let text = fs::read_to_string(file).unwrap();
    let (head, body) = text.strip_prefix("---\n").unwrap().split_once("---\n").unwrap();
    let head = head.lines().filter(|line| !line.starts_with("id: ")).map(str::to_owned).collect();
    (head, body.to_owned())
}

const PRIVATE: [&str; 2] = ["user-private", "active"];

/// The memories in the folder the user sees, by the page: one is added, changed, given to another project's chats and
/// deleted, each in its own file, and every window and the engines follow.
#[test]
fn every_memory_is_a_file_of_the_user_and_the_page_adds_changes_gives_and_deletes_it() {
    let (root, user) = (TempRoot::new("w1-memories", BuildChannel::Dev), TempRoot::new("w1-user", BuildChannel::Dev));
    let composition = sealed_composition(&root);
    let of_before =
        write_memory(&user.path, "847b96a2", "Use small commits", ["project:/repo/b", "active"], "One each.");
    let gateway = Arc::new(ScriptedGateway::default());
    let host = start(&composition, &gateway, Extras::of_user(&user));
    let (w1, w2) = (host.open_window(Surface::Settings), host.open_window(Surface::Settings));
    let mut rt1 = runtime(w1, false);
    let mut rt2 = runtime(w2, false);
    press(&mut rt1, "settings/tab-memory");
    press(&mut rt2, "settings/tab-memory");
    let say = I18nCatalog::new(Locale::EnUs);
    let [here, everywhere] =
        [codepuppy_ui::Message::SettingsMemoryHere, codepuppy_ui::Message::SettingsMemoryEverywhere]
            .map(|message| say.text(message).to_owned());
    let shown = |rows: &[[&str; 2]]| rows.iter().map(|row| row.map(str::to_owned)).collect::<Vec<_>>();
    follow(&mut rt1, "memory of before", |rt| memories(rt) == shown(&[["Use small commits", "b"]]));

    // A new one belongs to the project of the window. It is stored in a file of its own, named after its title.
    press(&mut rt1, "settings/memory-add");
    press(&mut rt1, "settings/memory-title");
    type_text(&mut rt1, "Answer in Chinese");
    press(&mut rt1, "settings/memory-body");
    type_text(&mut rt1, "First the answer");
    key(&mut rt1, Key::Enter, Mods::NONE);
    ime(&mut rt1, Ime::Commit(String::from("再说原因")));
    assert_eq!(memory_files(&user), std::slice::from_ref(&of_before), "typing writes nothing");
    press(&mut rt1, "settings/memory-save");
    assert!(element(&rt1, "settings/memory-dialog").is_none());
    let files = memory_files(&user);
    let added = files.iter().find(|file| **file != of_before).unwrap().clone();
    assert_eq!(files.len(), 2);
    assert!(added.file_name().unwrap().to_str().unwrap().starts_with("answer-in-chinese-"), "{added:?}");
    let of_window = format!("scope: project:{}", workspace().as_str());
    let head = |scope: &str| {
        ["title: Answer in Chinese", scope, "state: active"].into_iter().map(str::to_owned).collect::<Vec<_>>()
    };
    assert_eq!(memory_text(&added), (head(&of_window), String::from("First the answer\n再说原因\n")));
    refresh(&mut rt2);
    for rt in [&rt1, &rt2] {
        assert_eq!(memories(rt), shown(&[["Answer in Chinese", &here], ["Use small commits", "b"]]));
    }
    // The window lists those its project carries, or all.
    press(&mut rt2, "settings/memory-filter#1");
    assert_eq!(memories(&rt2), shown(&[["Answer in Chinese", &here]]));
    press(&mut rt2, "settings/memory-filter#0");

    // It is given to every project, and its text is changed: the same file.
    let carried = || {
        let own = root.path.join("memory-context").join("fbe36458120d71342f60b678619dd8fc.md");
        fs::read_to_string(own).unwrap_or_default()
    };
    assert!(!carried().contains("First the answer"));
    press(&mut rt2, "settings/memory-edit:0");
    assert_eq!(field(&host, rt2.state.window(), "settings/memory-title").0, "Answer in Chinese");
    pick_option(&mut rt2, "settings/memory-scope", &everywhere);
    press(&mut rt2, "settings/memory-body");
    type_text(&mut rt2, ". ");
    press(&mut rt2, "settings/memory-save");
    assert_eq!(memory_files(&user), files);
    let (stored, body) = memory_text(&added);
    assert_eq!(stored, head("scope: user-private"));
    assert!(body.contains(". ") && body.contains("再说原因"), "{body}");
    assert_eq!(memories(&rt2)[0], ["Answer in Chinese", &everywhere]);
    assert!(carried().contains("再说原因"), "the engines are told of it at once: {}", carried());

    // Deleted, by the button of its row.
    press(&mut rt2, "settings/memory-delete:0");
    let words = say.filled(codepuppy_ui::Message::SettingsMemoryDeleted, "Answer in Chinese");
    assert!(rt2.elements().iter().any(|info| info.text.as_deref() == Some(&words)), "{TOAST_KEY} says so");
    assert_eq!(memory_files(&user), std::slice::from_ref(&of_before));
    assert!(!carried().contains("再说原因"));
    refresh(&mut rt1);
    assert_eq!(memories(&rt1), shown(&[["Use small commits", "b"]]));
    assert_eq!(memory_text(&of_before).1, "One each.\n", "nobody touched that one");
    assert!(!root.path.join("state/memory").exists(), "nothing of them is kept a second time");
}

#[test]
fn two_windows_edit_disjoint_groups_on_every_section_and_every_edit_lands_once() {
    let root = TempRoot::new("w1-sections", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    write_engine_models(&composition, &[(PLATFORM, "fable"), (BYOK, "deepseek-chat")]);
    let settings_path = composition.layout.path(LayoutKey::Settings).to_path_buf();
    // A shortcut override of a listed command and one of a command this build does not list.
    let seeded = json!({
        "v": 1,
        "ui": { "keybinds": { "mode.chat": "mod+9", "plugin.custom": "mod+8" } },
        "desktop": {},
        "updater": {},
        "endpoints": {},
    });
    write(&settings_path, &serde_json::to_vec_pretty(&seeded).unwrap());
    let gateway = Arc::new(ScriptedGateway::default());
    let host = start(&composition, &gateway, Extras::none());
    let (w1, w2) = (host.open_window(Surface::Settings), host.open_window(Surface::Settings));
    let (id1, id2) = (w1.window(), w2.window());
    let mut rt1 = runtime(w1, false);
    let mut rt2 = runtime(w2, false);
    let before = host.settings_snapshot().ui.unwrap().value;
    assert_eq!(before.appearance.font_size, 14);

    // Each round both windows show their section at the same revision; window 1 commits first,
    // so window 2 edits from a revision that is already gone and its edit is merged, not lost.
    let rounds: [(&str, &str, &str, &str); 4] = [
        ("settings/tab-general", "settings/followup#1", "settings/tab-memory", "settings/memory-inject"),
        ("settings/tab-general", "settings/font-size:more", "settings/tab-memory", "settings/memory-max-items:more"),
        ("settings/tab-keybinds", "settings/keybinds-reset", "settings/tab-notifications", "settings/notify-agent"),
        ("settings/tab-general", "settings/release-notes", "settings/tab-notifications", "settings/notify-errors"),
    ];
    for (tab1, edit1, tab2, edit2) in rounds {
        press_only(&mut rt1, tab1);
        press_only(&mut rt2, tab2);
        let shown = host.presented(id2).unwrap().settings.unwrap().revision;
        press(&mut rt1, edit1);
        assert_ne!(host.settings_snapshot().ui.unwrap().revision, shown, "window 2 now shows an earlier revision");
        press(&mut rt2, edit2);
    }
    press_only(&mut rt1, "settings/tab-diagnostics");
    press(&mut rt2, "settings/sound-agent-enabled");
    host.flush_settings();

    let after = host.settings_snapshot();
    let ui = after.ui.clone().unwrap().value;
    assert_eq!(ui.general.followup, codepuppy_contracts::session::PromptDelivery::Steer);
    assert_eq!(ui.appearance.font_size, 15);
    assert_eq!(
        ui.keybinds.into_iter().collect::<Vec<_>>(),
        [(String::from("plugin.custom"), String::from("mod+8"))],
        "the reset drops listed commands only"
    );
    assert_eq!(ui.general.release_notes, !before.general.release_notes);
    assert_eq!(ui.memory.inject, !before.memory.inject);
    assert_eq!(ui.memory.max_items, before.memory.max_items + 1);
    assert_eq!(ui.notifications.agent, !before.notifications.agent);
    assert_eq!(ui.notifications.errors, !before.notifications.errors);
    assert_eq!(ui.sounds.agent_enabled, !before.sounds.agent_enabled);
    // The section a window shows is that window's own.
    assert_eq!(
        (host.settings_section(id1), host.settings_section(id2)),
        (Some(SettingsSectionTab::Diagnostics), Some(SettingsSectionTab::Notifications))
    );
    for (rt, id) in [(&mut rt1, id1), (&mut rt2, id2)] {
        refresh(rt);
        assert!(!host.is_stale(id));
        assert_eq!(host.presented(id).unwrap().settings, after.ui);
    }
    drop((rt1, rt2, host));

    // Cold restart on the same root: every edit is in the one document.
    let restarted = start(&composition, &gateway, Extras::none());
    let reread = restarted.settings_snapshot();
    assert_eq!(reread.ui, after.ui);
}

/// The page still shows the memory as it was when the user presses delete, while their editor has just saved another
/// text, or made a copy that takes the first place among the files with this identity. The press is about what the row
/// showed.
#[test]
fn a_memory_that_was_changed_since_it_was_listed_is_not_deleted_and_the_page_shows_what_it_says_now() {
    let (root, user) =
        (TempRoot::new("w1-memory-shown", BuildChannel::Dev), TempRoot::new("w1-shown-user", BuildChannel::Dev));
    let composition = sealed_composition(&root);
    let file = write_memory(&user.path, "commits", "Commits", PRIVATE, "prefer small ones");
    let first = fs::read_to_string(&file).unwrap();
    let gateway = Arc::new(ScriptedGateway::default());
    let host = start(&composition, &gateway, Extras::of_user(&user));
    let mut rt = runtime(host.open_window(Surface::Settings), false);
    press(&mut rt, "settings/tab-memory");
    follow(&mut rt, "list", |rt| memories(rt).len() == 1);

    // The button is pressed before the page heard of the new text.
    let (x, y) = rt.find("settings/memory-delete:0").unwrap();
    let by_hand = first.replace("title: Commits", "title: Commit rules").replace("small", "one at a time, small");
    fs::write(&file, &by_hand).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    refresh(&mut rt);
    assert_eq!(fs::read_to_string(&file).ok().as_deref(), Some(by_hand.as_str()), "the editor's text is there");
    let say = |message| I18nCatalog::new(Locale::EnUs).text(message);
    let says =
        |rt: &Runtime<WindowShell>, words: &str| rt.elements().iter().any(|info| info.text.as_deref() == Some(words));
    assert!(says(&rt, say(codepuppy_ui::Message::SettingsMemoryChangedKept)), "the user is told why");
    assert_eq!(memories(&rt).iter().map(|row| row[0].as_str()).collect::<Vec<_>>(), ["Commit rules"]);

    // A copy is made in the file manager. The row is that of the file it was listed for.
    let (x, y) = rt.find("settings/memory-delete:0").unwrap();
    let copy = file.with_file_name("a copy.md");
    fs::write(&copy, &by_hand).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    refresh(&mut rt);
    assert_eq!(memory_files(&user), std::slice::from_ref(&copy), "nothing is left beside it either");
    follow(&mut rt, "copy", |rt| memories(rt).len() == 1);
}

#[test]
fn a_hand_edit_of_a_memory_is_never_overwritten_by_a_window_holding_the_old_text() {
    let (root, user) =
        (TempRoot::new("w1-memory", BuildChannel::Dev), TempRoot::new("w1-memory-user", BuildChannel::Dev));
    let composition = sealed_composition(&root);
    let file = write_memory(&user.path, "commits", "Commits", PRIVATE, "prefer small ones");
    let gateway = Arc::new(ScriptedGateway::default());
    let host = start(&composition, &gateway, Extras::of_user(&user));
    let shell = host.open_window(Surface::Settings);
    let window = shell.window();
    let mut rt = runtime(shell, false);
    press(&mut rt, "settings/tab-memory");
    follow(&mut rt, "list", |rt| memories(rt).len() == 1);
    press(&mut rt, "settings/memory-edit:0");
    assert_eq!(field(&host, window, "settings/memory-body").0, "prefer small ones\n");

    // The user edits the file in an editor meanwhile, with a line of their own in its head.
    let by_hand =
        "---\nid: commits\ntitle: Commit rules\nscope: user-private\ntags: git\n---\nkeep the changelog current\n";
    fs::write(&file, by_hand).unwrap();
    follow(&mut rt, "edit", |rt| memories(rt)[0][0] == "Commit rules");
    press(&mut rt, "settings/memory-title");
    type_text(&mut rt, "!");
    let typed = field(&host, window, "settings/memory-title").0;
    press(&mut rt, "settings/memory-save");
    let changed = I18nCatalog::new(Locale::EnUs).text(codepuppy_ui::Message::SettingsMemoryChanged);
    assert!(rt.elements().iter().any(|info| info.text.as_deref() == Some(changed)), "the user is told why");
    assert_eq!(fs::read_to_string(&file).unwrap(), by_hand);
    assert_eq!(field(&host, window, "settings/memory-title").0, typed, "what was typed stays");

    // Opened again it shows the file as it is, the edit lands, and the line of the user stays.
    press(&mut rt, "settings/memory-dialog:close");
    press(&mut rt, "settings/memory-edit:0");
    assert_eq!(field(&host, window, "settings/memory-body").0, "keep the changelog current\n");
    press(&mut rt, "settings/memory-title");
    type_text(&mut rt, "!");
    press(&mut rt, "settings/memory-save");
    let (head, body) = memory_text(&file);
    assert_eq!(body, "keep the changelog current\n");
    assert_eq!(head[1..], ["scope: user-private", "state: active", "tags: git"], "{head:?}");
    assert!(head[0].contains('!'), "{head:?}");
}

#[test]
fn links_that_arrive_before_any_window_is_ready_wait_and_land_in_order_on_the_first_frame() {
    let root = TempRoot::new("w1-links", BuildChannel::Dev);
    let user = TempRoot::new("w1-links-user", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    write_memory(&user.path, "language", "Answer in English", PRIVATE, "");
    let gateway = Arc::new(ScriptedGateway::default());
    let host = start(&composition, &gateway, Extras::of_user(&user));

    // Cold start: the operating system hands over links before the first window exists.
    assert_eq!(host.ingest_deep_link("codepuppy://chat?prompt=Summarize%20the%20diff").unwrap(), LinkOutcome::Queued);
    assert_eq!(host.ingest_deep_link("codepuppy://automations").unwrap(), LinkOutcome::Queued);
    assert_eq!(host.ingest_deep_link("codepuppy://settings?section=memory").unwrap(), LinkOutcome::Queued);
    assert!(host.ingest_deep_link("codepuppy://chat/../etc").is_err(), "a malformed link is refused, not queued");
    let callback = host.ingest_deep_link("codepuppy://auth/callback?state=s&code=c");
    assert!(callback.is_err(), "a callback without a pending sign-in is refused and never queued: {callback:?}");
    assert_eq!(host.pending_deep_links(), 3);

    // A window that has not drawn yet is not ready either.
    let shell = host.open_window(Surface::Models);
    let window = shell.window();
    assert_eq!(host.pending_deep_links(), 3);
    // The user edits the memory before that window draws: the link shows the file as it is.
    write_memory(&user.path, "language", "Answer in Welsh", PRIVATE, "");
    let mut rt = runtime(shell, false);
    let host = host_of(&rt);
    assert_eq!(host.pending_deep_links(), 0, "the first frame took every waiting link");
    assert_eq!(host.draft(window), "Summarize the diff", "the chat link filled the draft");
    assert_eq!(host.window(window).unwrap().surface, Surface::Settings, "the last link decides the page");
    assert_eq!(host.settings_section(window), Some(SettingsSectionTab::Memory));
    follow(&mut rt, "memory", |rt| !memories(rt).is_empty());
    assert_eq!(memories(&rt)[0][0], "Answer in Welsh");
    let host = host_of(&rt);

    // Once a window is ready, a link lands at once.
    assert_eq!(
        host.ingest_deep_link("codepuppy://settings?section=appearance").unwrap(),
        LinkOutcome::Delivered(window)
    );
    assert_eq!(host.settings_section(window), Some(SettingsSectionTab::Appearance));
    assert_eq!(host.ingest_deep_link("codepuppy://extensions").unwrap(), LinkOutcome::Delivered(window));
    assert_eq!(host.window(window).unwrap().surface, Surface::Customization);
    // A window opened later replays nothing.
    let later = host.open_window(Surface::Models);
    let later_id = later.window();
    let _later_rt = runtime(later, false);
    assert_eq!(host.draft(later_id), "");
    assert_eq!(host.window(later_id).unwrap().surface, Surface::Models);
}

#[test]
fn the_engine_keeps_its_projection_of_the_capability_config_while_the_user_mends_it() {
    let root = TempRoot::new("w1-capability", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let editor = composition.capability_service();
    let config_path = composition.layout.path(LayoutKey::Config).to_path_buf();
    let last_good = || fs::read_to_string(composition.engine_config.last_good_path()).unwrap();

    // The editor creates the document, and the engine projects it.
    let empty = editor.read().unwrap();
    assert!(!empty.exists);
    let servers = json!({ "servers": { "docs": { "type": "remote", "url": "https://mcp.example.test" } } });
    let written =
        editor.apply(&empty.revision, &[CapabilityEdit::Set { key: CapabilityKey::Mcp, value: servers }]).unwrap();
    assert!(written.changed);
    assert_eq!(composition.project_engine_config().outcome, ProjectionOutcome::Written);
    let first = last_good();
    assert!(first.contains("mcp.example.test"));

    // An edit from a revision that is gone is refused with the current document.
    let stale =
        editor.apply(&empty.revision, &[CapabilityEdit::Set { key: CapabilityKey::Permission, value: json!("ask") }]);
    assert!(matches!(stale, Err(CapabilityEditError::RevisionConflict { .. })), "{stale:?}");

    // The user breaks the file by hand: nothing overwrites it, and the engine keeps what it has.
    write(&config_path, b"{ \"permission\": ");
    let broken = fs::read(&config_path).unwrap();
    assert!(matches!(editor.read(), Err(CapabilityEditError::Malformed { .. })));
    let kept = composition.project_engine_config().outcome;
    assert!(
        matches!(&kept, ProjectionOutcome::KeptLastGood { cause: KeepCause::UserError(_), last_good } if *last_good == LastGoodState::Present),
        "{kept:?}"
    );
    assert_eq!(last_good(), first);
    assert_eq!(fs::read(&config_path).unwrap(), broken, "a projection never rewrites the user's file");

    // Fixed by hand, with a comment the editor keeps; the engine takes it over.
    write(&config_path, b"{\n  // reviewed by hand\n  \"permission\": \"ask\"\n}\n");
    let fixed = editor.read().unwrap();
    let servers = json!({ "servers": { "search": { "type": "remote", "url": "https://search.example.test" } } });
    editor.apply(&fixed.revision, &[CapabilityEdit::Set { key: CapabilityKey::Mcp, value: servers }]).unwrap();
    assert!(String::from_utf8_lossy(&fs::read(&config_path).unwrap()).contains("// reviewed by hand"));
    assert_eq!(composition.project_engine_config().outcome, ProjectionOutcome::Written);
    let mended = last_good();
    assert!(mended.contains("search.example.test") && !mended.contains("mcp.example.test"));
}

#[test]
fn a_credentials_clear_wipes_only_after_every_writer_drained() {
    let root = TempRoot::new("w1-clear", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let gateway = Arc::new(ScriptedGateway::default());
    let clock = clock();
    let host = start(&composition, &gateway, Extras { clock: Arc::clone(&clock), ..Extras::none() });
    let account = host.open_window(Surface::Account);
    let settings = host.open_window(Surface::Settings);
    let settings_id = settings.window();
    let mut rt = runtime(account, false);
    let mut settings_rt = runtime(settings, false);
    gateway.will_grant(grant("a", Edition::Cn, Some(found())));
    browser_sign_in(&mut rt, &gateway, "account/sign-in", "code-a");
    let host = host_of(&rt);
    let auth = composition.layout.path(LayoutKey::Auth).to_path_buf();
    assert!(auth.exists());
    let signed_in_epoch = host.account_snapshot().unwrap().epoch;

    // What it waits for is only heard of past the deadline: the clear aborts.
    host.clear_as_asked(settings_id, ClearLevel::Credentials).unwrap();
    clock.advance_millis(30_000);
    host.flush_background();
    assert!(
        matches!(host.clear_phase(), ClearPhase::Aborted { reason: ClearAbortReason::QuiesceTimedOut { .. }, .. }),
        "{:?}",
        host.clear_phase()
    );
    assert!(auth.exists() && host.account_snapshot().unwrap().auth_state == AuthState::SignedIn);

    // A settings edit queued before the clear lands before the writers count as drained.
    press_only(&mut settings_rt, "settings/tab-appearance");
    host.settings_action(settings_id, SettingsAction::SetFontSize(18)).unwrap();
    host.clear_as_asked(settings_id, ClearLevel::Credentials).unwrap();
    assert!(auth.exists() && matches!(host.clear_phase(), ClearPhase::Quiescing { .. }), "{:?}", host.clear_phase());
    while matches!(host.clear_phase(), ClearPhase::Quiescing { .. }) {
        host.poll_background();
    }
    assert_eq!(host.pending_settings_writes(), 0);
    assert_eq!(host.settings_snapshot().ui.unwrap().value.appearance.font_size, 18);
    host.flush_background();
    let done = host.clear_phase();
    assert!(matches!(done, ClearPhase::Completed { level: ClearLevel::Credentials, .. }), "{done:?}");
    assert!(!auth.exists(), "the stored login is gone");
    let snapshot = host.account_snapshot().unwrap();
    assert_eq!(snapshot.auth_state, AuthState::SignedOut);
    assert!(snapshot.epoch > signed_in_epoch);
    assert_eq!(host.models_snapshot().account_epoch, snapshot.epoch, "the models domain heard the wipe");
    assert!(composition.layout.path(LayoutKey::Settings).exists(), "a credentials clear keeps the settings");
}

/// The node keyed `key` on `window`'s current page.
fn node(host: &DesktopHost, window: WindowId, key: &str) -> Node {
    host.page(window).unwrap().find(key).cloned().unwrap_or_else(|| panic!("{key} not on the page"))
}

/// The value a settings text field shows, and the open composition drawn in it.
fn field(host: &DesktopHost, window: WindowId, key: &str) -> (String, Option<String>) {
    match node(host, window, key) {
        Node::TextInput { value, .. } => (value, None),
        Node::Textbox { value, preedit, .. } => (value, preedit),
        Node::Component(Component::TextField(field)) => (field.value, field.preedit),
        Node::Component(Component::TextArea(area)) => (area.value, area.preedit),
        other => panic!("{key} is not a text field: {other:?}"),
    }
}

#[test]
fn app_state_applied_through_the_host_is_written_inside_the_data_root_and_read_after_a_restart() {
    let root = TempRoot::new("w1-app-state", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let gateway = Arc::new(ScriptedGateway::default());
    let host = start(&composition, &gateway, Extras::none());
    let window = host.open_window(Surface::Settings).window();
    assert_eq!(host.app_state().unwrap().state().language, None, "a first run");
    host.settings_action(window, SettingsAction::SetLanguage(Locale::ZhCn)).unwrap();
    host.flush_background();
    let file = composition.layout.path(LayoutKey::App).to_path_buf();
    assert!(file.starts_with(&root.path) && file.is_file(), "{file:?}");
    drop(host);

    let restarted = start(&composition, &gateway, Extras::none());
    assert_eq!(restarted.app_state().unwrap().state().language, Some(InterfaceLanguage::Chinese));
}

#[test]
fn every_built_in_sound_is_offered_and_choosing_one_saves_it() {
    let root = TempRoot::new("w1-sounds", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let gateway = Arc::new(ScriptedGateway::default());
    let host = start(&composition, &gateway, Extras::none());
    let window = host.open_window(Surface::Settings);
    let id = window.window();
    let mut rt = runtime(window, false);
    press_only(&mut rt, "settings/tab-notifications");

    let Node::Component(Component::Select(list)) = node(&host, id, "settings/sound-agent") else {
        panic!("the agent sound is a list")
    };
    let offered: Vec<String> = list
        .items
        .iter()
        .filter(|sound| sound.is_usable())
        .map(|sound| match &sound.label {
            ChoiceLabel::Text(text) => text.clone(),
            ChoiceLabel::Message(message) => panic!("a sound is named by its id, not {message}"),
        })
        .collect();
    // The desktop ships the same 45 sounds as the Electron app, the defaults among them.
    assert_eq!(offered.len(), 45, "{offered:?}");
    for sound in ["alert-01", "bip-bop-10", "staplebops-01", "staplebops-02", "nope-03", "yup-06"] {
        assert!(offered.iter().any(|offer| offer == sound), "{sound} is offered");
    }

    let index = offered.iter().position(|offer| offer == "yup-02").unwrap();
    press(&mut rt, "settings/sound-agent");
    let option = format!("settings/sound-agent#{index}");
    scroll_to(&mut rt, &option);
    press(&mut rt, &option);
    host.flush_settings();
    assert_eq!(host.settings_snapshot().ui.unwrap().value.sounds.agent, "yup-02");
}

#[test]
fn text_typed_into_the_settings_with_keys_and_the_input_method_stays_the_windows_until_it_is_saved() {
    let root = TempRoot::new("w1-typing", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let gateway = Arc::new(ScriptedGateway::default());
    let host = start(&composition, &gateway, Extras::none());
    let (w1, w2) = (host.open_window(Surface::Settings), host.open_window(Surface::Settings));
    let (id1, id2) = (w1.window(), w2.window());
    let mut rt1 = runtime(w1, false);
    let mut rt2 = runtime(w2, false);
    const TEXT: &str = "settings/capability-text";
    const SAVE: &str = "settings/capability-save";
    press(&mut rt1, "settings/tab-tools");
    press(&mut rt2, "settings/tab-tools");
    let stored = || fs::read_to_string(composition.layout.path(LayoutKey::Config)).ok();
    let (at_first, committed) = (stored(), field(&host, id1, TEXT).0);

    // Window 1 clears the text with Backspace and types another, part of it through the input method.
    press(&mut rt1, TEXT);
    assert_eq!(focused(&rt1).as_deref(), Some(TEXT), "a press focuses the field");
    for _ in committed.chars() {
        key(&mut rt1, Key::Backspace, Mods::NONE);
    }
    type_text(&mut rt1, "{} // ");
    ime(&mut rt1, Ime::Preedit(String::from("song ti"), Some((7, 7)), Vec::new()));
    assert_eq!(field(&host, id1, TEXT), (String::from("{} // "), Some(String::from("song ti"))));
    assert_eq!(focused(&rt1).as_deref(), Some(TEXT), "the composition keeps the focus");
    ime(&mut rt1, Ime::Commit(String::from("宋体")));
    assert_eq!(field(&host, id1, TEXT), (String::from("{} // 宋体"), None));
    // Typing is the window's own: nothing is written and window 2 shows what is stored.
    assert_eq!(stored(), at_first);
    refresh(&mut rt2);
    assert_eq!(field(&host, id2, TEXT), (committed, None));
    assert!(!element(&rt1, SAVE).unwrap().disabled && element(&rt2, SAVE).unwrap().disabled);

    // Return starts a new line, and Save writes the text; every window then shows it.
    key(&mut rt1, Key::Enter, Mods::NONE);
    press(&mut rt1, SAVE);
    assert_eq!(stored().as_deref(), Some("{} // 宋体\n"));
    refresh(&mut rt2);
    for id in [id1, id2] {
        assert_eq!(field(&host, id, TEXT), (String::from("{} // 宋体\n"), None));
    }
    assert!(element(&rt1, SAVE).unwrap().disabled);
}

/// The assistant may write a memory for the user to decide about. It is told above the list, and each has its own
/// buttons.
#[test]
fn a_proposed_memory_is_confirmed_or_deleted_with_its_own_button() {
    let (root, user) =
        (TempRoot::new("w1-proposed", BuildChannel::Dev), TempRoot::new("w1-proposed-user", BuildChannel::Dev));
    let composition = sealed_composition(&root);
    let proposed = ["user-private", "candidate"];
    let kept = write_memory(&user.path, "kept", "Prefer small commits", PRIVATE, "");
    let indents = write_memory(&user.path, "indents", "Use two-space indents", proposed, "never tabs");
    let gate = write_memory(&user.path, "gate", "Run the gate before pushing", proposed, "all of it");
    let gateway = Arc::new(ScriptedGateway::default());
    let host = start(&composition, &gateway, Extras::of_user(&user));
    let (w1, w2) = (host.open_window(Surface::Settings), host.open_window(Surface::Settings));
    let mut rt1 = runtime(w1, false);
    let mut rt2 = runtime(w2, false);
    press(&mut rt1, "settings/tab-memory");
    press(&mut rt2, "settings/tab-memory");
    follow(&mut rt1, "list", |rt| memories(rt).len() == 3);
    let index = |rt: &Runtime<WindowShell>, title: &str| memories(rt).iter().position(|row| row[0] == title).unwrap();
    let carried = || {
        let own = root.path.join("memory-context").join("fbe36458120d71342f60b678619dd8fc.md");
        fs::read_to_string(own).unwrap_or_default()
    };
    follow(&mut rt1, "copy of the engine", |_| carried().contains("Prefer small commits"));
    assert!(!carried().contains("never tabs"), "nobody confirmed it");
    assert!(index(&rt1, "Prefer small commits") == 2, "those that wait are first");
    let says = |rt: &Runtime<WindowShell>, waiting: usize| {
        let words =
            I18nCatalog::new(Locale::EnUs).filled(codepuppy_ui::Message::SettingsMemoryWaiting, &waiting.to_string());
        rt.elements().iter().any(|info| info.text.as_deref() == Some(&words))
    };
    assert!(says(&rt1, 2));
    press(&mut rt1, "settings/memory-review");
    assert_eq!(focused(&rt1).as_deref(), Some("settings/memory-confirm:0"));

    let first = index(&rt1, "Use two-space indents");
    press(&mut rt1, &format!("settings/memory-confirm:{first}"));
    assert_eq!(memory_text(&indents).0[2], "state: active");
    assert_eq!(memory_text(&gate).0[2], "state: candidate");
    assert!(carried().contains("never tabs") && says(&rt1, 1), "{}", carried());

    // Window 2 still shows both. A press on the first is about that one, which waits no more.
    let (x, y) = rt2.find(&format!("settings/memory-confirm:{first}")).unwrap();
    let before = fs::read_to_string(&indents).unwrap();
    rt2.pointer_down(x, y);
    rt2.pointer_up(x, y);
    refresh(&mut rt2);
    assert_eq!(fs::read_to_string(&indents).unwrap(), before);
    assert_eq!(memory_text(&gate).0[2], "state: candidate", "the other keeps waiting");
    let other = index(&rt2, "Run the gate before pushing");
    press(&mut rt2, &format!("settings/memory-delete:{other}"));
    let mut left = [kept, indents];
    left.sort();
    assert_eq!(memory_files(&user), left);
    assert!(element(&rt2, "settings/memory-waiting").is_none());
}

#[test]
fn a_chat_link_opens_its_workspace_and_session_and_leaves_every_other_draft_alone() {
    let root = TempRoot::new("w1-chat-link", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let gateway = Arc::new(ScriptedGateway::default());
    let host = start(&composition, &gateway, Extras::none());
    let (wa, wb) = (host.open_window(Surface::Models), host.open_window(Surface::Models));
    let (a, b) = (wa.window(), wb.window());
    let mut rta = runtime(wa, false);
    let mut rtb = runtime(wb, false);
    let home = host.chat(a).unwrap();
    assert_eq!((home.directory.clone(), home.session.clone()), (workspace(), None));
    assert_eq!(host.chat(b).unwrap().workspace, home.workspace, "both windows open the same workspace");
    press(&mut rta, DRAFT_KEY);
    type_text(&mut rta, "draft A");
    press(&mut rtb, DRAFT_KEY);
    type_text(&mut rtb, "draft B");

    // A link to another directory and session lands in the newest ready window and switches it.
    let link = "codepuppy://chat?directory=%2Ftmp%2Fcp-t05-other&session=ses_review&prompt=Review%20this";
    assert_eq!(host.ingest_deep_link(link).unwrap(), LinkOutcome::Delivered(b));
    let review = host.chat(b).unwrap();
    assert_eq!(review.directory.as_str(), "/tmp/cp-t05-other");
    assert_eq!(review.session, Some(SessionId::new("ses_review").unwrap()));
    assert_ne!(review.workspace, home.workspace);
    assert_eq!(host.draft(b), "Review this");
    assert_eq!(host.draft(a), "draft A", "another window's draft is untouched");
    let drafts = host.session_snapshot().drafts;
    let text = |workspace: &codepuppy_contracts::entities::WorkspaceId, session: Option<&str>| {
        let key = codepuppy_session::DraftKey {
            window: b,
            workspace: workspace.clone(),
            session: session.map(|id| SessionId::new(id).unwrap()),
        };
        drafts.get(&key).map(|draft| draft.text.clone())
    };
    assert_eq!(text(&home.workspace, None).as_deref(), Some("draft B"), "the left draft keeps its own key");
    assert_eq!(text(&review.workspace, Some("ses_review")).as_deref(), Some("Review this"));
    let open = host.workspaces_snapshot().open;
    assert_eq!(open.len(), 2);
    assert!(open.iter().any(|workspace| workspace.id == home.workspace && workspace.windows == [a]));
    assert!(open.iter().any(|workspace| workspace.id == review.workspace && workspace.windows == [b]));

    // The link opened the chat itself, and typing goes to the chat the window now shows.
    assert_eq!(host.window(b).unwrap().surface, Surface::Conversation);
    refresh(&mut rtb);
    press(&mut rtb, COMPOSER);
    type_text(&mut rtb, ", please");
    assert_eq!(host.draft(b), "Review this, please");

    // A link without a directory changes only the session, in the window's workspace.
    assert_eq!(host.ingest_deep_link("codepuppy://chat?prompt=Fresh%20start").unwrap(), LinkOutcome::Delivered(b));
    let fresh = host.chat(b).unwrap();
    assert_eq!((fresh.workspace.clone(), fresh.session.clone()), (review.workspace.clone(), None));
    assert_eq!(host.draft(b), "Fresh start");

    // A directory that is not a canonical absolute path opens nothing and writes nothing.
    let refused = host.ingest_deep_link("codepuppy://chat?directory=%2Ftmp%2Fcp-t05-other%2F&prompt=lost");
    assert_eq!(refused.unwrap(), LinkOutcome::Refused(b));
    assert_eq!(host.chat(b).unwrap(), fresh);
    assert_eq!(host.draft(b), "Fresh start");
    assert!(!host.session_snapshot().drafts.values().any(|draft| draft.text.contains("lost")));

    // Closing the window discards every draft it composed and closes the workspace only it had.
    drop(rtb);
    host.close_window(b);
    let left: Vec<_> =
        host.session_snapshot().drafts.into_iter().map(|(key, draft)| (key.window, draft.text)).collect();
    assert_eq!(left, [(a, String::from("draft A"))]);
    assert_eq!(host.workspaces_snapshot().open.len(), 1);
    drop(rta);
}

#[test]
fn a_data_clear_empties_the_data_root_and_nothing_outside_it() {
    let root = TempRoot::new("w1-data-clear", BuildChannel::Dev);
    let outside = TempRoot::new("w1-data-clear-outside", BuildChannel::Dev);
    write(&outside.path.join("keep.txt"), b"not the desktop's");
    let user = TempRoot::new("w1-data-clear-user", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let memory = write_memory(&user.path, "language", "Answer in English", PRIVATE, "");
    write(composition.layout.path(LayoutKey::Config), b"{}");
    let bytes = composition.wiper.bytes();
    assert!(bytes > Some(0));
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside.path, root.path.join("linked-elsewhere")).unwrap();
    assert_eq!(composition.wiper.bytes(), bytes, "what a link leads to does not go and does not count");
    let gateway = Arc::new(ScriptedGateway::default());
    let clock = clock();
    let host = start(&composition, &gateway, Extras { clock: Arc::clone(&clock), ..Extras::of_user(&user) });
    let account = host.open_window(Surface::Account);
    let settings = host.open_window(Surface::Settings);
    let chat = host.open_window(Surface::Models);
    let (settings_id, chat_id) = (settings.window(), chat.window());
    let mut rt = runtime(account, false);
    let mut settings_rt = runtime(settings, false);
    let mut chat_rt = runtime(chat, false);
    gateway.will_grant(grant("a", Edition::Cn, Some(found())));
    browser_sign_in(&mut rt, &gateway, "account/sign-in", "code-a");
    let host = host_of(&rt);
    let signed_in_epoch = host.account_snapshot().unwrap().epoch;
    press(&mut settings_rt, "settings/tab-appearance");
    host.settings_action(settings_id, SettingsAction::SetFontSize(18)).unwrap();
    press(&mut settings_rt, "settings/tab-memory");
    follow(&mut settings_rt, "memory", |rt| memories(rt).len() == 1);
    press(&mut settings_rt, "settings/memory-add");
    press(&mut settings_rt, "settings/memory-title");
    type_text(&mut settings_rt, "Saved while clearing");
    press(&mut chat_rt, DRAFT_KEY);
    type_text(&mut chat_rt, "an unsent prompt");
    assert!(composition.layout.path(LayoutKey::Auth).exists());
    assert!(composition.layout.path(LayoutKey::Settings).exists());

    // A settings edit queued after the clear began still lands before the wipe and goes with it: nothing written for
    // the old data reappears after the clear. The memories are files of the user in their own folder: every one stays.
    host.clear_as_asked(settings_id, ClearLevel::Data).unwrap();
    host.settings_action(settings_id, SettingsAction::SetFontSize(20)).unwrap();
    host.settings_action(settings_id, SettingsAction::SaveMemory).unwrap();
    host.flush_background();
    let done = host.clear_phase();
    assert!(matches!(done, ClearPhase::Completed { level: ClearLevel::Data, .. }), "{done:?}");
    assert_eq!(host.pending_settings_writes(), 0);
    host.flush_background();
    assert!(memory_files(&user).contains(&memory) && memory_files(&user).len() == 2, "{:?}", memory_files(&user));

    // The data root is empty; what a link inside it pointed at is not the desktop's and stays.
    assert!(root.path.is_dir(), "the root itself stays for the next start");
    assert_eq!(fs::read_dir(&root.path).unwrap().count(), 0, "every entry inside the data root is gone");
    assert_eq!(fs::read(outside.path.join("keep.txt")).unwrap(), b"not the desktop's");

    // Every service shows the first run: signed out in a new epoch, default settings, no typed drafts.
    let snapshot = host.account_snapshot().unwrap();
    assert_eq!(snapshot.auth_state, AuthState::SignedOut);
    assert!(snapshot.epoch > signed_in_epoch);
    assert_eq!(host.models_snapshot().account_epoch, snapshot.epoch);
    assert_eq!(host.settings_snapshot().ui.map(|ui| ui.value.appearance.font_size).unwrap_or(14), 14);
    refresh(&mut settings_rt);
    refresh(&mut chat_rt);
    follow(&mut settings_rt, "memories", |rt| memories(rt).len() == 2);
    assert_eq!(host.draft(chat_id), "");
    drop((rt, settings_rt, chat_rt));

    // A cold start on the same root is a first run too.
    let restarted = start(&composition, &gateway, Extras::none());
    assert_eq!(restarted.account_snapshot().unwrap().auth_state, AuthState::SignedOut);
    assert!(restarted.settings_snapshot().ui.is_none_or(|ui| ui.value.appearance.font_size == 14));
}

#[test]
fn a_link_on_the_command_line_lands_before_the_first_frame() {
    let root = TempRoot::new("w1-cli", BuildChannel::Dev);
    let arguments = [
        String::from("--headless-smoke"),
        String::from("--data-root"),
        root.path.to_string_lossy().into_owned(),
        String::from("codepuppy://settings?section=memory"),
        String::from("codepuppy://chat/../etc"),
    ];
    let options = codepuppy_desktop::parse_arguments(arguments).unwrap();
    assert_eq!(options.deep_links.len(), 2);
    let summary = codepuppy_desktop::headless_smoke(&options).unwrap();
    assert_eq!(summary.surface, Surface::Settings, "the link opened the settings page");
    assert_eq!(summary.settings_section, Some(SettingsSectionTab::Memory));
    assert_eq!(summary.refused_links, 1, "the malformed link was refused, not queued");
    assert!(summary.elements > 0);
    let written = std::fs::read_dir(&root.path).unwrap().count();
    assert_eq!(written, 0, "a headless run without anything stored reads; it writes nothing");
}
