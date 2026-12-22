//! Scenario (C1, HC-01/HC-04, RT-08..11): the converged host keeps every window-local choice in
//! its window and every business fact in its domain. Two windows of one host navigate, type,
//! open the picker, theme and pick settings sections independently while both draw the one
//! committed settings document; a cold start without a chosen workspace opens no chat (the data
//! root is never a workspace) until a link names one; and a closed window gives back only the
//! leases it held.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/desktop.rs"]
mod support;

use std::sync::Arc;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::session::PromptAdmission;
use codepuppy_desktop::{HostConfig, HostError, LinkOutcome, Surface};
use codepuppy_ui::{Locale, ThemeChoice};
use feature_conversation::FeatureAction as ConversationAction;
use feature_models::PickerAction;
use feature_settings::{FeatureAction as SettingsAction, SettingsSectionTab};
use feature_workspace::FeatureAction as WorkspaceAction;
use support::*;

#[test]
fn two_windows_keep_their_own_page_draft_picker_theme_and_section_but_share_committed_settings() {
    let root = TempRoot::new("c1-windows", BuildChannel::Dev);
    let composition = root.compose();
    write_engine_models(&composition, &[(PLATFORM, "fable"), (BYOK, "deepseek-chat")]);
    let transport = ScriptedTransport::new(vec![PromptAdmission::Admitted], Vec::new());
    let prompts: Arc<dyn codepuppy_session::Ports> = transport;
    let host = file_host(&composition, Some(prompts), config(Locale::ZhCn));

    let w1 = host.open_window_with(Surface::Models, Locale::ZhCn, ThemeChoice::Dark);
    let w2 = host.open_window_with(Surface::Settings, Locale::EnUs, ThemeChoice::Light);
    let (id1, id2) = (w1.window(), w2.window());
    let mut rt1 = runtime(w1, false);
    let mut rt2 = runtime(w2, false);

    // Pages, locales and themes are each window's own.
    let (s1, s2) = (host.window(id1).unwrap(), host.window(id2).unwrap());
    assert_eq!((s1.surface, s1.locale, s1.theme), (Surface::Models, Locale::ZhCn, ThemeChoice::Dark));
    assert_eq!((s2.surface, s2.locale, s2.theme), (Surface::Settings, Locale::EnUs, ThemeChoice::Light));
    assert_ne!(host.presented(id1).unwrap().theme, host.presented(id2).unwrap().theme);

    // Both compose in the same workspace, under their own draft.
    assert_eq!(host.chat(id1).unwrap().workspace, host.chat(id2).unwrap().workspace);
    assert_ne!(host.draft_key(id1), host.draft_key(id2));
    host.conversation_action(id1, ConversationAction::EditDraft(String::from("window one"))).unwrap();
    assert_eq!(host.draft(id1), "window one");
    assert_eq!(host.draft(id2), "", "a draft typed in one window never reaches another");

    // The picker and its search are window 1's.
    press(&mut rt1, "models/picker");
    host.picker_action(id1, PickerAction::SetSearchQuery(String::from("fab"))).unwrap();
    assert!(host.window(id1).unwrap().picker_open);
    assert!(!host.window(id2).unwrap().picker_open);

    // A settings section is window 2's; window 1 opening settings starts on its own section.
    host.settings_action(id2, SettingsAction::SelectSection(SettingsSectionTab::Appearance)).unwrap();
    host.set_surface(id1, Surface::Settings);
    refresh(&mut rt1);
    assert_eq!(host.settings_section(id2), Some(SettingsSectionTab::Appearance));
    assert_ne!(host.settings_section(id1), Some(SettingsSectionTab::Appearance));

    // A theme change in one window writes nothing and changes no other window.
    host.settings_action(id1, SettingsAction::SetTheme(ThemeChoice::System)).unwrap();
    assert_eq!(host.window(id1).unwrap().theme, ThemeChoice::System);
    assert_eq!(host.window(id2).unwrap().theme, ThemeChoice::Light);

    // A committed preference is the one document: both windows draw the same revision of it.
    let before = host.settings_snapshot().ui.map(|authority| authority.revision);
    host.settings_action(id2, SettingsAction::SetFontSize(17)).unwrap();
    refresh(&mut rt2);
    refresh(&mut rt1);
    let (p1, p2) = (host.presented(id1).unwrap(), host.presented(id2).unwrap());
    let (a1, a2) = (p1.settings.unwrap(), p2.settings.unwrap());
    assert_ne!(Some(a2.revision.clone()), before, "the font size was committed");
    assert_eq!(a1.revision, a2.revision);
    assert_eq!((p1.font_size, p2.font_size), (17, 17));
    // ...and neither window's own choices moved with it.
    assert_eq!(host.draft(id1), "window one");
    assert_eq!(host.settings_section(id2), Some(SettingsSectionTab::Appearance));
}

#[test]
fn a_cold_start_without_a_chosen_workspace_opens_no_chat_until_a_link_names_one() {
    let root = TempRoot::new("c1-cold", BuildChannel::Dev);
    let composition = root.compose();
    let data_root = root.path.to_str().unwrap().to_owned();
    let host = file_host(&composition, None, HostConfig { workspace: None, ..config(Locale::ZhCn) });

    let shell = host.open_window(Surface::Conversation);
    let id = shell.window();
    let mut rt = runtime(shell, false);

    // No workspace was chosen: the window has no chat and nothing was opened, least of all the
    // data root.
    assert_eq!(host.chat(id), None);
    assert_eq!(host.draft_key(id), None);
    assert!(host.workspaces_snapshot().open.is_empty());
    assert!(
        host.workspaces_snapshot().open.iter().all(|open| open.directory.as_str() != data_root),
        "the data root is never a workspace"
    );
    assert_eq!(
        host.conversation_action(id, ConversationAction::EditDraft(String::from("x"))),
        Err(HostError::NoWorkspace)
    );
    assert_eq!(host.workspace_action(id, WorkspaceAction::NewTerminal), Err(HostError::NoWorkspace));

    // Pages that need no workspace still work.
    host.set_surface(id, Surface::Settings);
    host.settings_action(id, SettingsAction::SelectSection(SettingsSectionTab::Appearance)).unwrap();
    refresh(&mut rt);
    assert_eq!(host.settings_section(id), Some(SettingsSectionTab::Appearance));
    assert_eq!(host.presented(id).unwrap().surface, Surface::Settings);

    // A chat link that names a directory opens it in the window it lands in.
    let linked = CanonicalDirectory::new("/tmp/cp-c1-linked").unwrap();
    assert_eq!(
        host.ingest_deep_link("codepuppy://chat?directory=%2Ftmp%2Fcp-c1-linked"),
        Ok(LinkOutcome::Delivered(id))
    );
    assert_eq!(host.chat(id).map(|chat| chat.directory), Some(linked));
    host.conversation_action(id, ConversationAction::EditDraft(String::from("linked"))).unwrap();
    assert_eq!(host.draft(id), "linked");
}

#[test]
fn closing_a_window_gives_back_only_the_leases_it_held() {
    let root = TempRoot::new("c1-leases", BuildChannel::Dev);
    let composition = root.compose();
    let host = file_host(&composition, None, config(Locale::ZhCn));
    let (id1, id2) = (host.open_window(Surface::Workspace).window(), host.open_window(Surface::Workspace).window());
    let workspace = host.chat(id1).unwrap().workspace;
    assert_eq!(host.chat(id2).unwrap().workspace, workspace);

    host.workspace_action(id1, WorkspaceAction::NewTerminal).unwrap();
    host.workspace_action(id2, WorkspaceAction::NewTerminal).unwrap();
    let (held1, held2) = (host.window_leases(id1), host.window_leases(id2));
    assert_eq!((held1.len(), held2.len()), (1, 1));
    assert_ne!(held1, held2);
    let terminals = |host: &codepuppy_desktop::DesktopHost| {
        host.workspaces_snapshot()
            .open
            .iter()
            .find(|open| open.id == workspace)
            .map(|open| open.terminals.clone())
            .unwrap_or_default()
    };
    assert_eq!(terminals(&host).len(), 2);

    // Window 1 closes: its terminal lease goes back, window 2's stays with window 2.
    host.close_window(id1);
    assert_eq!(terminals(&host), held2);
    assert_eq!(host.window_leases(id2), held2);
    assert!(host.window_leases(id1).is_empty());

    // The last window closes the workspace with it.
    host.close_window(id2);
    assert!(host.workspaces_snapshot().open.iter().all(|open| open.id != workspace));
}
