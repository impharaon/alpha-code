//! Scenario (wave 1, T10/T13): the settings page, the memory file, deep links and data clear as
//! the desktop host composes them. Two windows edit disjoint groups across every settings
//! section and every edit lands exactly once; an edit of the memory file outside the desktop is
//! never overwritten by a window still holding the old text; links that arrive before any window
//! is ready wait and land in arrival order on the first frame; the interactive and automation
//! engines each keep their own projection of the capability config; and a data clear wipes only
//! after every writer drained.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/desktop.rs"]
mod support;

#[path = "../integration/wave1_fixtures.rs"]
mod fixtures;

use std::fs;
use std::path::Path;
use std::sync::Arc;

use codepuppy_account::{AuthState, Edition};
use codepuppy_contracts::entities::{EnginePurpose, WindowId};
use codepuppy_contracts::layout::{BuildChannel, LayoutKey};
use codepuppy_desktop::{DesktopHost, HostError, LinkOutcome, Surface};
use codepuppy_engine::{KeepCause, LastGoodState, ProjectionOutcome};
use codepuppy_settings::{CapabilityEdit, CapabilityEditError, CapabilityKey};
use codepuppy_ui::Node;
use codepuppy_workspace::{ClearAbortReason, ClearError, ClearLevel, ClearPhase, ClearSubsystem, MemoryError};
use feature_settings::{EndpointKind, FullSettingsAction, SettingsSectionTab};
use fixtures::*;
use serde_json::json;
use support::*;

fn memory_file(user_workspace: &Path) -> std::path::PathBuf {
    user_workspace.join("Memory").join("user-private.md")
}

/// The memory text `window` shows, and whether its status is an alert (conflict or unavailable).
fn memory_view(host: &DesktopHost, window: WindowId) -> (String, bool) {
    let page = host.page(window).unwrap();
    let Some(Node::TextInput { value, .. }) = page.find("settings/memory-text") else { panic!("no memory text") };
    let alert = matches!(page.find("settings/memory-status"), Some(Node::Alert { .. }));
    (value.clone(), alert)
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
        "ui": { "keybinds": { "mode.models": "mod+9", "plugin.custom": "mod+8" } },
        "desktop": {},
        "updater": {},
        "endpoints": {},
    });
    write(&settings_path, &serde_json::to_vec_pretty(&seeded).unwrap());
    let user = root.path.join("user-workspace");
    let gateway = Arc::new(ScriptedGateway::default());
    let host = start(&composition, &gateway, Extras { user_workspace: Some(user), ..Extras::none() });
    let (w1, w2) = (host.open_window(Surface::Settings), host.open_window(Surface::Settings));
    let (id1, id2) = (w1.window(), w2.window());
    let mut rt1 = runtime(w1, false);
    let mut rt2 = runtime(w2, false);
    let before = host.settings_snapshot().ui.unwrap().value;
    assert_eq!(before.appearance.font_size, 14);

    // Each round both windows show their section at the same revision; window 1 commits first,
    // so window 2 edits from a revision that is already gone and its edit is merged, not lost.
    let rounds: [(&str, &str, &str, &str); 4] = [
        ("settings/tab-general", "settings/followup-steer", "settings/tab-memory", "settings/memory-inject"),
        (
            "settings/tab-appearance",
            "settings/font-size-option#4",
            "settings/tab-memory",
            "settings/memory-max-items-option#1",
        ),
        ("settings/tab-keybinds", "settings/keybinds-reset", "settings/tab-models", "settings/new-chat-option#2"),
        ("settings/tab-permissions", "settings/auto-approve", "settings/tab-notifications", "settings/notify-errors"),
    ];
    for (tab1, edit1, tab2, edit2) in rounds {
        press_only(&mut rt1, tab1);
        press_only(&mut rt2, tab2);
        let shown = host.presented(id2).unwrap().settings.unwrap().revision;
        press(&mut rt1, edit1);
        assert_ne!(host.settings_snapshot().ui.unwrap().revision, shown, "window 2 now shows an earlier revision");
        press(&mut rt2, edit2);
    }
    press_only(&mut rt2, "settings/tab-sounds");
    press_only(&mut rt1, "settings/tab-endpoints");
    host.settings_action(
        id1,
        FullSettingsAction::SetEndpoint(EndpointKind::Cloud, Some("https://manual-cloud.test".into())),
    )
    .unwrap();
    press(&mut rt2, "settings/sound-agent-enabled");
    host.flush_settings();

    let after = host.settings_snapshot();
    let ui = after.ui.clone().unwrap().value;
    assert_eq!(ui.general.followup, codepuppy_contracts::session::PromptDelivery::Steer);
    assert_eq!(ui.appearance.font_size, 16);
    assert_eq!(
        ui.keybinds.into_iter().collect::<Vec<_>>(),
        [(String::from("plugin.custom"), String::from("mod+8"))],
        "the reset drops listed commands only"
    );
    assert_eq!(ui.permissions.auto_approve, !before.permissions.auto_approve);
    assert_eq!(ui.memory.inject, !before.memory.inject);
    assert_eq!(ui.memory.max_items, 3);
    assert_ne!(ui.models.new_chat, before.models.new_chat);
    assert_eq!(ui.notifications.errors, !before.notifications.errors);
    assert_eq!(ui.sounds.agent_enabled, !before.sounds.agent_enabled);
    assert_eq!(after.endpoints.clone().unwrap().cloud.as_deref(), Some("https://manual-cloud.test"));
    // The section a window shows is that window's own.
    assert_eq!(
        (host.settings_section(id1), host.settings_section(id2)),
        (Some(SettingsSectionTab::Endpoints), Some(SettingsSectionTab::Sounds))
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
    assert_eq!(reread.endpoints, after.endpoints);
}

#[test]
fn a_hand_edit_of_the_memory_file_is_never_overwritten_by_a_window_holding_the_old_text() {
    let root = TempRoot::new("w1-memory", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let user = root.path.join("user-workspace");
    let gateway = Arc::new(ScriptedGateway::default());
    let host = start(&composition, &gateway, Extras { user_workspace: Some(user.clone()), ..Extras::none() });
    let (w1, w2) = (host.open_window(Surface::Settings), host.open_window(Surface::Settings));
    let (id1, id2) = (w1.window(), w2.window());
    let mut rt1 = runtime(w1, false);
    let mut rt2 = runtime(w2, false);
    press(&mut rt1, "settings/tab-memory");
    press(&mut rt2, "settings/tab-memory");
    assert_eq!(memory_view(&host, id1), (String::new(), false));

    // Window 1 writes a first entry; window 2, which has no draft, shows it.
    host.set_memory_draft(id1, "- prefer small commits").unwrap();
    press(&mut rt1, "settings/memory-save");
    let file = memory_file(&user);
    assert!(fs::read_to_string(&file).unwrap().contains("prefer small commits"));
    refresh(&mut rt2);
    assert_eq!(memory_view(&host, id2), (String::from("- prefer small commits\n"), false));

    // Window 1 starts another edit; meanwhile the user edits the file in an editor.
    let draft = "- prefer small commits\n- run the gate before pushing";
    host.set_memory_draft(id1, draft).unwrap();
    let mut by_hand = fs::read_to_string(&file).unwrap();
    by_hand.push_str("- [x] keep the changelog current\n");
    fs::write(&file, &by_hand).unwrap();
    host.refresh_memory();
    refresh(&mut rt1);
    refresh(&mut rt2);
    assert_eq!(memory_view(&host, id1), (draft.to_owned(), true), "window 1 keeps its text and is told");
    let (shown, alert) = memory_view(&host, id2);
    assert!(shown.contains("keep the changelog current") && !alert, "window 2 shows the file as it is: {shown}");

    // Saving the stale text is refused; the hand edit stays.
    let stale = host.settings_action(id1, FullSettingsAction::SaveMemory(draft.to_owned()));
    assert!(matches!(stale, Err(HostError::Memory(MemoryError::RevisionConflict { .. }))), "{stale:?}");
    assert_eq!(fs::read_to_string(&file).unwrap(), by_hand);
    assert_eq!(memory_view(&host, id1).0, draft, "the draft is not thrown away");

    // Reload rebuilds the view from the file; the user re-applies the edit and it lands.
    press(&mut rt1, "settings/memory-reload");
    let (rebuilt, alert) = memory_view(&host, id1);
    assert!(!alert);
    assert_eq!(rebuilt, "- prefer small commits\n- keep the changelog current\n");
    host.set_memory_draft(id1, &format!("{rebuilt}- run the gate before pushing")).unwrap();
    press(&mut rt1, "settings/memory-save");
    let stored = fs::read_to_string(&file).unwrap();
    for entry in ["prefer small commits", "keep the changelog current", "run the gate before pushing"] {
        assert!(stored.contains(entry), "{entry} in {stored}");
    }
    assert!(stored.contains("keep the changelog current <!-- mem:"), "the hand-written entry got an identity");
    refresh(&mut rt2);
    assert_eq!(memory_view(&host, id2).0, format!("{rebuilt}- run the gate before pushing\n"));
}

#[test]
fn links_that_arrive_before_any_window_is_ready_wait_and_land_in_order_on_the_first_frame() {
    let root = TempRoot::new("w1-links", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let user = root.path.join("user-workspace");
    write(&memory_file(&user), b"- answer in English\n");
    let gateway = Arc::new(ScriptedGateway::default());
    let host = start(&composition, &gateway, Extras { user_workspace: Some(user.clone()), ..Extras::none() });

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
    // The user edits the memory file before that window draws: the link shows the file as it is.
    write(&memory_file(&user), b"- answer in English\n- [x] cite the file you changed\n");
    let mut rt = runtime(shell, false);
    let host = host_of(&rt);
    assert_eq!(host.pending_deep_links(), 0, "the first frame took every waiting link");
    assert_eq!(host.draft(window), "Summarize the diff", "the chat link filled the draft");
    assert_eq!(host.window(window).unwrap().surface, Surface::Settings, "the last link decides the page");
    assert_eq!(host.settings_section(window), Some(SettingsSectionTab::Memory));
    refresh(&mut rt);
    let host = host_of(&rt);
    assert_eq!(memory_view(host, window), (String::from("- answer in English\n- cite the file you changed\n"), false));

    // Once a window is ready, a link lands at once.
    assert_eq!(
        host.ingest_deep_link("codepuppy://settings?section=appearance").unwrap(),
        LinkOutcome::Delivered(window)
    );
    assert_eq!(host.settings_section(window), Some(SettingsSectionTab::Appearance));
    assert_eq!(host.ingest_deep_link("codepuppy://extensions").unwrap(), LinkOutcome::NotConnected(window));
    // A window opened later replays nothing.
    let later = host.open_window(Surface::Models);
    let later_id = later.window();
    let _later_rt = runtime(later, false);
    assert_eq!(host.draft(later_id), "");
    assert_eq!(host.window(later_id).unwrap().surface, Surface::Models);
}

#[test]
fn the_interactive_and_automation_engines_each_keep_their_own_projection_of_the_capability_config() {
    let root = TempRoot::new("w1-capability", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let editor = composition.capability_service();
    let config_path = composition.layout.path(LayoutKey::Config).to_path_buf();
    let last_good = |purpose| composition.engine_config.last_good_path(purpose).to_path_buf();
    let kept = |outcome: &ProjectionOutcome, state| matches!(outcome, ProjectionOutcome::KeptLastGood { last_good, .. } if *last_good == state);

    // The editor creates the document; only the interactive engine projects it now.
    let empty = editor.read().unwrap();
    assert!(!empty.exists);
    let servers = json!({ "servers": { "docs": { "type": "remote", "url": "https://mcp.example.test" } } });
    let written =
        editor.apply(&empty.revision, &[CapabilityEdit::Set { key: CapabilityKey::Mcp, value: servers }]).unwrap();
    assert!(written.changed);
    assert_eq!(composition.project_engine_config(EnginePurpose::Interactive).outcome, ProjectionOutcome::Written);
    let interactive = fs::read(last_good(EnginePurpose::Interactive)).unwrap();
    assert!(String::from_utf8_lossy(&interactive).contains("mcp.example.test"));
    assert!(!last_good(EnginePurpose::Automation).exists(), "automation is not projected by an interactive start");

    // An edit from a revision that is gone is refused with the current document.
    let stale =
        editor.apply(&empty.revision, &[CapabilityEdit::Set { key: CapabilityKey::Permission, value: json!("ask") }]);
    assert!(matches!(stale, Err(CapabilityEditError::RevisionConflict { .. })), "{stale:?}");

    // The user breaks the file by hand: nothing overwrites it, and automation borrows nothing.
    write(&config_path, b"{ \"permission\": ");
    let broken = fs::read(&config_path).unwrap();
    assert!(matches!(editor.read(), Err(CapabilityEditError::Malformed { .. })));
    let automation = composition.project_engine_config(EnginePurpose::Automation);
    assert!(
        matches!(&automation.outcome, ProjectionOutcome::KeptLastGood { cause: KeepCause::UserError(_), last_good } if *last_good == LastGoodState::Absent),
        "{:?}",
        automation.outcome
    );
    assert!(!last_good(EnginePurpose::Automation).exists());
    assert!(kept(&composition.project_engine_config(EnginePurpose::Interactive).outcome, LastGoodState::Present));
    assert_eq!(fs::read(last_good(EnginePurpose::Interactive)).unwrap(), interactive);
    assert_eq!(fs::read(&config_path).unwrap(), broken, "a projection never rewrites the user's file");

    // Fixed by hand, with a comment the editor keeps; automation projects its own copy.
    write(&config_path, b"{\n  // reviewed by hand\n  \"permission\": \"ask\"\n}\n");
    let fixed = editor.read().unwrap();
    let servers = json!({ "servers": { "search": { "type": "remote", "url": "https://search.example.test" } } });
    editor.apply(&fixed.revision, &[CapabilityEdit::Set { key: CapabilityKey::Mcp, value: servers }]).unwrap();
    assert!(String::from_utf8_lossy(&fs::read(&config_path).unwrap()).contains("// reviewed by hand"));
    assert_eq!(composition.project_engine_config(EnginePurpose::Automation).outcome, ProjectionOutcome::Written);
    let automation = String::from_utf8(fs::read(last_good(EnginePurpose::Automation)).unwrap()).unwrap();
    assert!(automation.contains("search.example.test") && !automation.contains("mcp.example.test"));
    assert_eq!(fs::read(last_good(EnginePurpose::Interactive)).unwrap(), interactive, "interactive is untouched");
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

    // An engine that never reports holds the wipe; past the deadline the clear aborts.
    let first = host.begin_clear(ClearLevel::Credentials, 5_000).unwrap();
    assert!(matches!(host.complete_clear(first), Err(HostError::Clear(ClearError::WrongPhase))));
    clock.advance_millis(6_000);
    assert!(matches!(host.complete_clear(first), Err(HostError::Clear(_))));
    assert!(
        matches!(host.clear_phase(), ClearPhase::Aborted { reason: ClearAbortReason::QuiesceTimedOut { .. }, .. }),
        "{:?}",
        host.clear_phase()
    );
    assert!(auth.exists() && host.account_snapshot().unwrap().auth_state == AuthState::SignedIn);

    // A settings edit queued before the clear lands before the writers count as drained.
    press_only(&mut settings_rt, "settings/tab-appearance");
    host.settings_action(settings_id, FullSettingsAction::SetFontSize(18)).unwrap();
    let second = host.begin_clear(ClearLevel::Credentials, 5_000).unwrap();
    assert_ne!(second, first);
    assert_eq!(host.pending_settings_writes(), 0);
    assert_eq!(host.settings_snapshot().ui.unwrap().value.appearance.font_size, 18);
    assert!(matches!(
        host.clear_phase(),
        ClearPhase::Quiescing { pending_subsystems, .. }
            if pending_subsystems.iter().copied().collect::<Vec<_>>() == [ClearSubsystem::EngineSidecars, ClearSubsystem::PackageStore]
    ));
    // A report of the earlier attempt does not count.
    assert!(host.report_clear(first, ClearSubsystem::EngineSidecars, true).is_err());
    host.report_clear(second, ClearSubsystem::EngineSidecars, true).unwrap();
    assert!(matches!(host.complete_clear(second), Err(HostError::Clear(ClearError::WrongPhase))), "one still writes");
    assert!(auth.exists());
    host.report_clear(second, ClearSubsystem::PackageStore, true).unwrap();
    let done = host.complete_clear(second).unwrap();
    assert!(matches!(done, ClearPhase::Completed { level: ClearLevel::Credentials, .. }), "{done:?}");
    assert!(!auth.exists(), "the stored login is gone");
    let snapshot = host.account_snapshot().unwrap();
    assert_eq!(snapshot.auth_state, AuthState::SignedOut);
    assert!(snapshot.epoch > signed_in_epoch);
    assert_eq!(host.models_snapshot().account_epoch, snapshot.epoch, "the models domain heard the wipe");
    assert!(matches!(host.begin_clear(ClearLevel::Data, 5_000), Err(HostError::ClearLevelNotConnected)));
}
