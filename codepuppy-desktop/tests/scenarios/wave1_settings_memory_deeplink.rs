//! Scenario (wave 1, T10/T13): the settings page, the memory file, deep links and data clear as
//! the desktop host composes them. Two windows edit disjoint groups across every settings
//! section and every edit lands exactly once; text typed into the settings fields through keys
//! and the input method stays the window's until it is applied; an edit of the memory file
//! outside the desktop is never overwritten by a window still holding the old text, and memory
//! candidates are confirmed or dismissed one by one; links that arrive before any window is ready
//! wait and land in arrival order on the first frame, and a chat link opens its own workspace and
//! session without touching another draft; the interactive and automation engines each keep their
//! own projection of the capability config; and a clear wipes only after every writer drained,
//! a data clear emptying the data root and nothing outside it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/desktop.rs"]
mod support;

#[path = "../support/wave1.rs"]
mod fixtures;

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use codepuppy_account::{AuthState, Edition};
use codepuppy_contracts::entities::{EnginePurpose, SessionId, WindowId};
use codepuppy_contracts::layout::{BuildChannel, LayoutKey};
use codepuppy_desktop::{Composition, DesktopHost, HostError, LinkOutcome, Surface};
use codepuppy_engine::{KeepCause, LastGoodState, ProjectionOutcome};
use codepuppy_settings::{CapabilityEdit, CapabilityEditError, CapabilityKey};
use codepuppy_ui::host::{Ime, Key, Mods};
use codepuppy_ui::{ChoiceLabel, Node};
use codepuppy_workspace::{
    AppStateCommand, ClearAbortReason, ClearError, ClearLevel, ClearPhase, ClearSubsystem, MemoryScope,
};
use feature_conversation::COMPOSER;
use feature_models::DRAFT_KEY;
use feature_settings::{EndpointKind, FeatureAction as SettingsAction, SettingsSectionTab};
use fixtures::*;
use serde_json::json;
use support::*;

/// The user's private memory file: inside the data root, so a data clear takes it with the rest.
fn memory_file(composition: &Composition) -> PathBuf {
    composition.memory.path(&MemoryScope::UserPrivate)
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
        ("settings/tab-general", "settings/followup-steer", "settings/tab-memory", "settings/memory-inject"),
        (
            "settings/tab-appearance",
            "settings/font-size-increase",
            "settings/tab-memory",
            "settings/memory-max-items-option#2",
        ),
        ("settings/tab-keybinds", "settings/keybinds-reset", "settings/tab-models", "settings/new-chat-option#2"),
        (
            "settings/tab-general",
            "settings/show-reasoning-summaries",
            "settings/tab-notifications",
            "settings/notify-errors",
        ),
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
        SettingsAction::SetEndpoint(EndpointKind::Cloud, Some("https://manual-cloud.test".into())),
    )
    .unwrap();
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
    assert_eq!(ui.general.show_reasoning_summaries, !before.general.show_reasoning_summaries);
    assert_eq!(ui.permissions, before.permissions, "no control of any page edits them (U-27)");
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
    let gateway = Arc::new(ScriptedGateway::default());
    let host = start(&composition, &gateway, Extras::none());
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
    let file = memory_file(&composition);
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

    // Saving the stale text is refused off the frame path; the hand edit stays.
    host.settings_action(id1, SettingsAction::SaveMemory(draft.to_owned())).unwrap();
    refresh(&mut rt1);
    assert_eq!(fs::read_to_string(&file).unwrap(), by_hand);
    assert_eq!(memory_view(&host, id1), (draft.to_owned(), true), "the draft is kept and the conflict shown");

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
    write(&memory_file(&composition), b"- answer in English\n");
    let gateway = Arc::new(ScriptedGateway::default());
    let host = start(&composition, &gateway, Extras::none());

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
    write(&memory_file(&composition), b"- answer in English\n- [x] cite the file you changed\n");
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
    host.settings_action(settings_id, SettingsAction::SetFontSize(18)).unwrap();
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
        other => panic!("{key} is not a text field: {other:?}"),
    }
}

#[test]
fn app_state_applied_through_the_host_is_written_inside_the_data_root_and_read_after_a_restart() {
    let root = TempRoot::new("w1-app-state", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let gateway = Arc::new(ScriptedGateway::default());
    let host = start(&composition, &gateway, Extras::none());
    assert!(!host.app_state().unwrap().state().onboarding_completed, "a first run");
    host.apply_app_state(AppStateCommand::CompleteOnboarding).unwrap();
    let file = composition.layout.path(LayoutKey::App).to_path_buf();
    assert!(file.starts_with(&root.path) && file.is_file(), "{file:?}");
    drop(host);

    let restarted = start(&composition, &gateway, Extras::none());
    assert!(restarted.app_state().unwrap().state().onboarding_completed);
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
    press_only(&mut rt, "settings/tab-sounds");

    let Node::Listbox { choices, .. } = node(&host, id, "settings/sound-agent") else {
        panic!("the agent sound is a list")
    };
    let offered: Vec<String> = choices
        .iter()
        .filter(|choice| choice.enabled)
        .map(|choice| match &choice.label {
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
    press(&mut rt, &format!("settings/sound-agent-option#{index}"));
    host.flush_settings();
    assert_eq!(host.settings_snapshot().ui.unwrap().value.sounds.agent, "yup-02");
}

#[test]
fn text_typed_into_settings_fields_with_keys_and_the_input_method_stays_the_windows_until_applied() {
    let root = TempRoot::new("w1-typing", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let gateway = Arc::new(ScriptedGateway::default());
    let host = start(&composition, &gateway, Extras::none());
    let (w1, w2) = (host.open_window(Surface::Settings), host.open_window(Surface::Settings));
    let (id1, id2) = (w1.window(), w2.window());
    let mut rt1 = runtime(w1, false);
    let mut rt2 = runtime(w2, false);
    press(&mut rt1, "settings/tab-appearance");
    press(&mut rt2, "settings/tab-appearance");
    let committed = host.settings_snapshot().ui.unwrap().value.appearance.sans;

    // Window 1 clears the sans font field with Backspace and types a new name, part of it through
    // the input method.
    press(&mut rt1, "settings/font-sans");
    assert_eq!(focused(&rt1).as_deref(), Some("settings/font-sans"), "a press focuses the field");
    for _ in committed.chars() {
        key(&mut rt1, Key::Backspace, Mods::NONE);
    }
    type_text(&mut rt1, "Noto ");
    ime(&mut rt1, Ime::Preedit(String::from("song ti"), Some((7, 7)), Vec::new()));
    assert_eq!(field(&host, id1, "settings/font-sans"), (String::from("Noto "), Some(String::from("song ti"))));
    assert_eq!(focused(&rt1).as_deref(), Some("settings/font-sans"), "the composition keeps the focus");
    ime(&mut rt1, Ime::Commit(String::from("宋体")));
    assert_eq!(field(&host, id1, "settings/font-sans"), (String::from("Noto 宋体"), None));
    // Typing is the window's own: nothing is written and window 2 shows the committed value.
    assert_eq!(host.settings_snapshot().ui.unwrap().value.appearance.sans, committed);
    refresh(&mut rt2);
    assert_eq!(field(&host, id2, "settings/font-sans"), (committed.clone(), None));
    assert!(matches!(node(&host, id1, "settings/fonts-apply"), Node::Button { enabled: true, .. }));
    assert!(matches!(node(&host, id2, "settings/fonts-apply"), Node::Button { enabled: false, .. }));

    // Return applies the field; every window then shows the committed value.
    key(&mut rt1, Key::Enter, Mods::NONE);
    assert_eq!(host.settings_snapshot().ui.unwrap().value.appearance.sans, "Noto 宋体");
    refresh(&mut rt2);
    assert_eq!(field(&host, id1, "settings/font-sans"), (String::from("Noto 宋体"), None));
    assert_eq!(field(&host, id2, "settings/font-sans"), (String::from("Noto 宋体"), None));
    assert!(matches!(node(&host, id1, "settings/fonts-apply"), Node::Button { enabled: false, .. }));

    // The editor field takes its text the same way and the Apply button submits it. A value the
    // settings domain refuses is shown as refused and stays typed, so it can be corrected.
    press(&mut rt2, "settings/tab-general");
    press(&mut rt2, "settings/open-files-with");
    type_text(&mut rt2, "zed");
    press(&mut rt2, "settings/open-files-with-apply");
    assert!(matches!(node(&host, id2, "settings/error"), Node::Alert { .. }));
    assert_eq!(field(&host, id2, "settings/open-files-with"), (String::from("zed"), None));
    assert_eq!(host.settings_snapshot().ui.unwrap().value.general.open_files_with, "");
    press(&mut rt2, "settings/open-files-with");
    for _ in "zed".chars() {
        key(&mut rt2, Key::Backspace, Mods::NONE);
    }
    type_text(&mut rt2, "dev.zed.Zed");
    press(&mut rt2, "settings/open-files-with-apply");
    assert_eq!(host.settings_snapshot().ui.unwrap().value.general.open_files_with, "dev.zed.Zed");
    assert!(host.page(id2).unwrap().find("settings/error").is_none());

    // In the memory editor Return starts a new line, and Save writes the text.
    press(&mut rt1, "settings/tab-memory");
    press(&mut rt1, "settings/memory-text");
    type_text(&mut rt1, "- answer in English");
    key(&mut rt1, Key::Enter, Mods::NONE);
    ime(&mut rt1, Ime::Commit(String::from("- 引用改动的文件")));
    assert_eq!(field(&host, id1, "settings/memory-text").0, "- answer in English\n- 引用改动的文件");
    assert!(!memory_file(&composition).exists(), "typing writes nothing");
    press(&mut rt1, "settings/memory-save");
    let stored = fs::read_to_string(memory_file(&composition)).unwrap();
    assert!(stored.contains("answer in English") && stored.contains("引用改动的文件"), "{stored}");
}

#[test]
fn each_memory_candidate_is_confirmed_or_dismissed_with_its_own_button() {
    let root = TempRoot::new("w1-candidates", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let file = memory_file(&composition);
    write(&file, b"- prefer small commits\n- [ ] use two-space indents\n- [ ] run the gate before pushing\n");
    let gateway = Arc::new(ScriptedGateway::default());
    let host = start(&composition, &gateway, Extras::none());
    let (w1, w2) = (host.open_window(Surface::Settings), host.open_window(Surface::Settings));
    let (id1, id2) = (w1.window(), w2.window());
    let mut rt1 = runtime(w1, false);
    let mut rt2 = runtime(w2, false);
    press(&mut rt1, "settings/tab-memory");
    press(&mut rt2, "settings/tab-memory");
    let candidates = |window| match host.page(window).unwrap().find("settings/memory-candidates") {
        Some(Node::ActionList { entries, .. }) => entries.clone(),
        _ => Vec::new(),
    };
    assert_eq!(candidates(id1), ["use two-space indents", "run the gate before pushing"]);
    assert_eq!(memory_view(&host, id1).0, "- prefer small commits\n", "candidates are not part of the text");

    // Window 1 confirms the first candidate: it joins the memory text, in the file and on screen.
    press(&mut rt1, &codepuppy_ui::action_list_key("settings/memory-candidates", 0, "confirm"));
    assert_eq!(candidates(id1), ["run the gate before pushing"]);
    assert_eq!(memory_view(&host, id1), (String::from("- prefer small commits\n- use two-space indents\n"), false));
    let stored = fs::read_to_string(&file).unwrap();
    assert!(stored.contains("- [x] use two-space indents"), "{stored}");
    assert!(stored.contains("- [ ] run the gate before pushing"), "{stored}");

    // Window 2 sees it and dismisses the other: it is deleted from the file.
    refresh(&mut rt2);
    assert_eq!(candidates(id2), ["run the gate before pushing"]);
    press(&mut rt2, &codepuppy_ui::action_list_key("settings/memory-candidates", 0, "dismiss"));
    assert!(candidates(id2).is_empty());
    let stored = fs::read_to_string(&file).unwrap();
    assert!(!stored.contains("run the gate before pushing"), "{stored}");
    assert_eq!(memory_view(&host, id2), (String::from("- prefer small commits\n- use two-space indents\n"), false));
    refresh(&mut rt1);
    assert!(candidates(id1).is_empty());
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
    let composition = sealed_composition(&root);
    write(&memory_file(&composition), b"- answer in English\n");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside.path, root.path.join("linked-elsewhere")).unwrap();
    let gateway = Arc::new(ScriptedGateway::default());
    let clock = clock();
    let host = start(&composition, &gateway, Extras { clock: Arc::clone(&clock), ..Extras::none() });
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
    assert_eq!(memory_view(host, settings_id).0, "- answer in English\n");
    host.set_memory_draft(settings_id, "- an unsaved thought").unwrap();
    press(&mut chat_rt, DRAFT_KEY);
    type_text(&mut chat_rt, "an unsent prompt");
    assert!(composition.layout.path(LayoutKey::Auth).exists());
    assert!(composition.layout.path(LayoutKey::Settings).exists());

    // A settings edit and a memory save queued after the clear began still land before the wipe,
    // and go with it: nothing written for the old data reappears after the clear.
    let generation = host.begin_clear(ClearLevel::Data, 5_000).unwrap();
    host.settings_action(settings_id, SettingsAction::SetFontSize(20)).unwrap();
    host.settings_action(settings_id, SettingsAction::SaveMemory(String::from("- saved while clearing"))).unwrap();
    host.report_clear(generation, ClearSubsystem::EngineSidecars, true).unwrap();
    host.report_clear(generation, ClearSubsystem::PackageStore, true).unwrap();
    let done = host.complete_clear(generation).unwrap();
    assert!(matches!(done, ClearPhase::Completed { level: ClearLevel::Data, .. }), "{done:?}");
    assert_eq!(host.pending_settings_writes(), 0);
    host.flush_background();
    assert!(!memory_file(&composition).exists(), "the memory saved while clearing went with the wipe");

    // The data root is empty; what a link inside it pointed at is not the desktop's and stays.
    assert!(root.path.is_dir(), "the root itself stays for the next start");
    assert_eq!(fs::read_dir(&root.path).unwrap().count(), 0, "every entry inside the data root is gone");
    assert_eq!(fs::read(outside.path.join("keep.txt")).unwrap(), b"not the desktop's");

    // Every service shows the first run: signed out in a new epoch, default settings, no memory,
    // no typed drafts.
    let snapshot = host.account_snapshot().unwrap();
    assert_eq!(snapshot.auth_state, AuthState::SignedOut);
    assert!(snapshot.epoch > signed_in_epoch);
    assert_eq!(host.models_snapshot().account_epoch, snapshot.epoch);
    assert_eq!(host.settings_snapshot().ui.map(|ui| ui.value.appearance.font_size).unwrap_or(14), 14);
    refresh(&mut settings_rt);
    refresh(&mut chat_rt);
    assert_eq!(memory_view(host, settings_id), (String::new(), false));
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
    assert!(!root.path.exists(), "a headless run reads; it writes nothing");
}
