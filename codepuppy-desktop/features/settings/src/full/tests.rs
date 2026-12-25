//! Settings page: every section validates, resolves and renders in a headless Rune runtime,
//! and every control dispatches a typed action whose edit changes exactly its own field.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

use codepuppy_contracts::session::PromptDelivery;
use codepuppy_contracts::settings::{CodePuppySettings, EndpointOverridesV1, TitlebarPosition};
use codepuppy_ui::components::{
    Banner, Button, Component, IconButton, InlineNotice, Mark, NumberStepper, Segmented, Select, SettingRow,
    ShortcutField, Status, StatusMark, Switch,
};
use codepuppy_ui::host::{Cx, El, ElementInfo, Env, Key, KeyEvent, KeyPlatform, Mods, Runtime};
use codepuppy_ui::{
    ChoiceLabel, DesktopTheme, I18nCatalog, Locale, Node, RenderContext, ShortcutReport, ThemeChoice, UiIntent,
    render_node,
};

use super::*;
use crate::{DocumentHealth, NO_OS_SANDBOX, SAVED_RULES, ShortcutProblem, shortcut_taken_by};

/// The hint beside the folders that were allowed for good.
const FOLDER_RULE_HINT: &str = "settings/folder-rule-hint";

fn settings() -> CodePuppySettings {
    let mut ui = CodePuppySettings::default();
    ui.appearance.mono = String::from("JetBrains Mono");
    ui.general.open_files_with = String::from("com.example.editor");
    ui.models.new_chat = String::from("gone-byok/old");
    ui.keybinds = BTreeMap::from([
        (String::from("theme.toggle"), String::from("mod+shift+t")),
        (String::from("rail.toggle"), String::from("mod+shift+r")),
        (String::from("terminal.toggle"), String::from("mod+j")),
    ]);
    ui
}

/// [`settings`] with every field changed: each bool flipped, each text and number different. An
/// edit that writes a sibling field shows up against one of the two.
fn inverted() -> CodePuppySettings {
    let mut ui = settings();
    let general = &mut ui.general;
    for on in [
        &mut general.auto_save,
        &mut general.release_notes,
        &mut general.show_file_tree,
        &mut general.show_navigation,
        &mut general.show_search,
        &mut general.show_status,
        &mut general.show_terminal,
        &mut general.show_reasoning_summaries,
        &mut general.shell_tool_parts_expanded,
        &mut general.edit_tool_parts_expanded,
        &mut general.show_session_progress_bar,
        &mut general.show_custom_agents,
        &mut general.should_display_tabs_toast,
    ] {
        *on = !*on;
    }
    ui.general.followup = PromptDelivery::Steer;
    ui.general.mobile_titlebar_position = TitlebarPosition::Bottom;
    ui.general.open_files_with = String::from("org.other.editor");
    ui.appearance.font_size = 20;
    ui.appearance.mono = String::new();
    ui.appearance.sans = String::from("Inter");
    ui.appearance.terminal = String::from("Menlo");
    ui.keybinds = BTreeMap::from([(String::from("mode.chat"), String::from("mod+shift+1"))]);
    ui.permissions.auto_approve = !ui.permissions.auto_approve;
    ui.memory.inject = !ui.memory.inject;
    ui.memory.max_items = 30;
    ui.models.new_chat = String::new();
    ui.notifications.agent = !ui.notifications.agent;
    ui.notifications.permissions = !ui.notifications.permissions;
    ui.notifications.errors = !ui.notifications.errors;
    ui.sounds.agent_enabled = !ui.sounds.agent_enabled;
    ui.sounds.permissions_enabled = !ui.sounds.permissions_enabled;
    ui.sounds.errors_enabled = !ui.sounds.errors_enabled;
    ui.sounds.agent = String::from("a");
    ui.sounds.permissions = String::from("b");
    ui.sounds.errors = String::from("c");
    ui
}

fn rule(action: &str, resource: &str) -> SavedRuleView {
    SavedRuleView { action: action.to_owned(), resource: resource.to_owned() }
}

fn editor(id: &str, name: &str) -> EditorChoice {
    EditorChoice { id: id.to_owned(), name: name.to_owned(), icon: None }
}

fn props(section: SettingsSectionTab) -> ViewProps {
    let ui = settings();
    let shortcuts = ShortcutReport::new(&ui.keybinds, KeyPlatform::Mac);
    ViewProps {
        section,
        health: DocumentHealth::Healthy,
        settings: Some(ui),
        saves: BTreeMap::new(),
        language: Locale::ZhCn,
        editors: vec![editor("com.microsoft.VSCode", "Visual Studio Code"), editor("com.example.editor", "Example")],
        endpoints: Some(EndpointOverridesV1 {
            platform: Some(String::from("https://relay.example.test")),
            ..Default::default()
        }),
        memory: MemoryProjectionView {
            status: MemoryProjectionStatus::Synced,
            text: String::from("偏好简洁的中文回答"),
            candidates: Vec::new(),
        },
        capability: Some(CapabilityDocumentView {
            status: CapabilityDocumentStatus::Edited,
            text: String::from("{\n  // 我的服务\n  \"permission\": \"ask\"\n}\n"),
            problem: None,
        }),
        saved_rules: vec![rule("shell", "cargo test"), rule("external_directory", "/Users/a/图/*")],
        os_sandbox: false,
        keychain: false,
        export: StartedView::default(),
        restart: StartedView::default(),
        problems: Vec::new(),
        clearing: false,
        version: VersionView::default(),
        has_wsl: false,
        last_error: None,
        unsaved_scheme: None,
        sound_options: vec![String::from("staplebops-01"), String::from("staplebops-02"), String::from("nope-03")],
        can_try_sounds: true,
        shortcuts,
        recording: None,
        text_drafts: BTreeMap::new(),
        composing: None,
    }
}

/// Every field of the `ui` section whose value differs between `a` and `b`.
fn changed_fields(a: &CodePuppySettings, b: &CodePuppySettings) -> Vec<&'static str> {
    let mut changed = Vec::new();
    macro_rules! diff {
        ($($group:ident . $field:ident),+ $(,)?) => {$(
            if a.$group.$field != b.$group.$field {
                changed.push(concat!(stringify!($group), ".", stringify!($field)));
            }
        )+};
    }
    diff!(
        general.auto_save,
        general.release_notes,
        general.followup,
        general.show_file_tree,
        general.show_navigation,
        general.show_search,
        general.show_status,
        general.show_terminal,
        general.show_reasoning_summaries,
        general.shell_tool_parts_expanded,
        general.edit_tool_parts_expanded,
        general.show_session_progress_bar,
        general.show_custom_agents,
        general.open_files_with,
        general.mobile_titlebar_position,
        general.should_display_tabs_toast,
        appearance.font_size,
        appearance.mono,
        appearance.sans,
        appearance.terminal,
        permissions.auto_approve,
        memory.inject,
        memory.max_items,
        models.new_chat,
        notifications.agent,
        notifications.permissions,
        notifications.errors,
        sounds.agent_enabled,
        sounds.agent,
        sounds.permissions_enabled,
        sounds.permissions,
        sounds.errors_enabled,
        sounds.errors,
    );
    if a.keybinds != b.keybinds {
        changed.push("keybinds");
    }
    changed
}

/// The field a document action may change, or `None` for an action that does not edit the `ui` section.
fn expected_field(action: &FeatureAction) -> Option<&'static str> {
    use FeatureAction as A;
    Some(match action {
        A::SetGeneral(toggle, _) => match toggle {
            GeneralToggle::ReleaseNotes => "general.release_notes",
            GeneralToggle::ShowCustomAgents => "general.show_custom_agents",
        },
        A::SetFollowup(_) => "general.followup",
        A::SetOpenFilesWith(_) => "general.open_files_with",
        A::SetFontSize(_) => "appearance.font_size",
        A::SetTheme(_) => "appearance.color_scheme",
        A::SetShortcut(..) | A::ResetKeybinds => "keybinds",
        A::SetMemoryInject(_) => "memory.inject",
        A::SetMemoryMaxItems(_) => "memory.max_items",
        A::SetNotification(AlertKind::Agent, _) => "notifications.agent",
        A::SetNotification(AlertKind::Permissions, _) => "notifications.permissions",
        A::SetNotification(AlertKind::Errors, _) => "notifications.errors",
        A::SetSoundEnabled(AlertKind::Agent, _) => "sounds.agent_enabled",
        A::SetSoundEnabled(AlertKind::Permissions, _) => "sounds.permissions_enabled",
        A::SetSoundEnabled(AlertKind::Errors, _) => "sounds.errors_enabled",
        A::SetSound(AlertKind::Agent, _) => "sounds.agent",
        A::SetSound(AlertKind::Permissions, _) => "sounds.permissions",
        A::SetSound(AlertKind::Errors, _) => "sounds.errors",
        A::SelectSection(_)
        | A::SetLanguage(_)
        | A::RecordShortcut(_)
        | A::TrySound(_)
        | A::ApplyText(_)
        | A::SaveMemory(_)
        | A::ReloadMemory
        | A::ConfirmMemoryCandidate(_)
        | A::DismissMemoryCandidate(_)
        | A::SetEndpoint(..)
        | A::ResetEndpoints
        | A::SaveCapability(_)
        | A::OpenCapabilityFile
        | A::RevokeRule(_)
        | A::ExportLogs
        | A::RestartEngine
        | A::SolveProblem(_)
        | A::CheckForUpdates
        | A::CopyVersion
        | A::ClearCredentials
        | A::ClearData
        | A::Repair
        | A::Reload
        | A::Retry(_) => return None,
    })
}

/// Every intent a rendered control of `node` can raise, with whether the control is enabled.
fn intents(node: &Node, out: &mut Vec<(UiIntent, bool)>) {
    match node {
        Node::Switch { command, .. } => out.push((UiIntent::Command(command), true)),
        Node::Button { command, enabled, .. } => out.push((UiIntent::Command(command), *enabled)),
        Node::Listbox { key, choices, .. } | Node::Tabs { key, tabs: choices, .. } => {
            for (index, choice) in choices.iter().enumerate() {
                out.push((UiIntent::Choose { listbox: key, index }, choice.enabled));
            }
        }
        Node::ActionList { key, buttons, entries, enabled, .. } => {
            for index in 0..buttons.len() * entries.len() {
                out.push((UiIntent::Choose { listbox: key, index }, *enabled));
            }
        }
        Node::Component(component) => {
            let mut choices = |list: &str, count: usize, is_usable: &dyn Fn(usize) -> bool| {
                let listbox: &'static str = Box::leak(list.to_owned().into_boxed_str());
                out.extend((0..count).map(|index| (UiIntent::Choose { listbox, index }, is_usable(index))));
            };
            match component {
                Component::Select(select) => choices(select.key.as_str(), select.items.len(), &|index| {
                    select.is_usable() && select.items[index].is_usable()
                }),
                Component::Segmented(segments) => {
                    choices(segments.key.as_str(), segments.items.len(), &|index| segments.items[index].is_usable())
                }
                Component::NumberStepper(stepper) => choices(stepper.key.as_str(), 40, &|_| stepper.is_usable()),
                Component::ShortcutField(field) => out.push((field.press.unwrap(), true)),
                Component::IconButton(button) => out.push((button.press.unwrap(), button.is_usable())),
                Component::Button(button) => out.push((button.press.unwrap(), button.is_usable())),
                Component::Switch(switch) => out.push((switch.press.unwrap(), switch.is_usable())),
                _ => {}
            }
        }
        _ => {}
    }
    node.children().iter().for_each(|child| intents(child, out));
}

struct Window {
    node: Node,
    locale: Locale,
    font_size: u32,
    intents: Vec<UiIntent>,
}

fn window_view(window: &Window, cx: &mut Cx<Window>) -> El {
    let theme = DesktopTheme::for_env(ThemeChoice::Light, cx.env(), window.font_size);
    let catalog = I18nCatalog::new(window.locale);
    render_node(&window.node, RenderContext { catalog: &catalog, theme: &theme }, |w: &mut Window, intent| {
        w.intents.push(intent);
    })
}

/// Whether the button keyed `key` can be pressed.
fn can_press(page: &Node, key: &str) -> bool {
    page.component::<Button>(key).unwrap_or_else(|| panic!("no button {key}")).is_usable()
}

fn runtime(node: Node, locale: Locale) -> Runtime<Window> {
    runtime_at(node, locale, 14)
}

fn runtime_at(node: Node, locale: Locale, font_size: u32) -> Runtime<Window> {
    let window = Window { node, locale, font_size, intents: Vec::new() };
    let mut rt = Runtime::new(window, window_view, (960.0, 2400.0), Env::new(false, 2.0));
    rt.frame(0.0);
    rt
}

fn element(rt: &Runtime<Window>, key: &str) -> ElementInfo {
    rt.elements()
        .into_iter()
        .find(|info| info.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no element {key}"))
}

const INTERACTIVE: [&str; 8] = ["button", "switch", "tab", "option", "textbox", "radio", "combobox", "spinbutton"];

#[test]
fn every_section_validates_resolves_and_renders_accessibly() {
    for tab in SettingsSectionTab::ALL {
        let tree = view(&props(tab));
        assert_eq!(tree.validate(), Ok(()), "{tab:?}");
        for locale in Locale::ALL {
            assert_eq!(I18nCatalog::new(locale).missing_keys(&tree), Vec::<&str>::new(), "{tab:?} {locale:?}");
        }
        assert_eq!(tree.key(), tab.section_key());
        let rt = runtime(tree, Locale::ZhCn);
        let name = I18nCatalog::new(Locale::ZhCn).text(tab.message());
        let title = rt.elements().into_iter().find(|info| info.role == "heading").unwrap();
        assert_eq!(title.label.or(title.text).as_deref(), Some(name));
        let mut controls = 0;
        let mut keys = std::collections::BTreeSet::new();
        for info in rt.elements().into_iter().filter(|info| INTERACTIVE.contains(&info.role)) {
            let key = info.key.clone().unwrap_or_else(|| panic!("{tab:?}: unkeyed {} {:?}", info.role, info.label));
            assert!(codepuppy_contracts::entities::A11yNodeKey::new(key.as_str()).is_ok(), "{key}");
            assert!(keys.insert(key.clone()), "{tab:?}: two controls share the key {key}");
            assert!(info.label.as_deref().is_some_and(|label| !label.trim().is_empty()), "{tab:?}: {key} unlabelled");
            assert!(info.focusable || info.disabled, "{tab:?}: {key} not focusable");
            controls += 1;
        }
        assert!(controls > 0 || tab == SettingsSectionTab::Runtimes, "{tab:?} has nothing to operate");
    }
}

#[test]
fn every_enabled_control_dispatches_an_action_that_edits_only_its_own_field() {
    let mut seen_groups = std::collections::BTreeSet::new();
    for tab in SettingsSectionTab::ALL {
        let props = props(tab);
        let tree = view(&props);
        let mut raised = Vec::new();
        intents(&tree, &mut raised);
        for (intent, enabled) in raised {
            let action = intent_action(&props, intent);
            if !enabled {
                assert_eq!(action, None, "{tab:?}: disabled {intent:?} still acts");
                continue;
            }
            let action = action.unwrap_or_else(|| panic!("{tab:?}: {intent:?} does nothing"));
            assert_eq!(changed_fields(&settings(), &inverted()).len(), 34, "the inverted fixture differs everywhere");
            for before in [props.settings.clone().unwrap(), inverted()] {
                let mut after = before.clone();
                let edited = action.edit_ui(&mut after);
                match expected_field(&action) {
                    Some(field) => {
                        assert!(edited, "{action:?} edits nothing");
                        let changed = changed_fields(&before, &after);
                        // Writing the value a field already has changes nothing; anything else
                        // changes only the named field.
                        assert!(changed.iter().all(|changed| *changed == field), "{action:?} changed {changed:?}");
                        seen_groups.insert(field.split('.').next().unwrap_or(field).to_owned());
                    }
                    None => {
                        assert!(!edited, "{action:?} must not edit the ui section");
                        assert_eq!(after, before);
                    }
                }
            }
        }
    }
    let groups: Vec<&str> = seen_groups.iter().map(String::as_str).collect();
    assert_eq!(
        groups,
        ["appearance", "general", "keybinds", "memory", "notifications", "sounds"],
        "every preference group has a control but the permissions, which each chat has of its own (U-27), and the \
         models, which have a page of their own"
    );
}

#[test]
fn toggles_flip_the_committed_value_and_lists_pick_their_row() {
    let props = props(SettingsSectionTab::General);
    for toggle in GeneralToggle::ALL {
        let current = toggle.get(&props.settings.as_ref().unwrap().general);
        assert_eq!(
            intent_action(&props, UiIntent::Command(toggle.command())),
            Some(FeatureAction::SetGeneral(toggle, !current)),
            "{toggle:?}"
        );
    }
    let choose = |props: &ViewProps, listbox, index| intent_action(props, UiIntent::Choose { listbox, index });
    assert_eq!(choose(&props, "settings/followup", 1), Some(FeatureAction::SetFollowup(PromptDelivery::Steer)));
    for (index, id) in [(0, ""), (1, "com.microsoft.VSCode"), (2, "com.example.editor")] {
        let picked = Some(FeatureAction::SetOpenFilesWith(String::from(id)));
        assert_eq!(choose(&props, "settings/open-files-with", index), picked);
    }
    assert_eq!(choose(&props, "settings/open-files-with", 3), None);
    for (index, locale) in Locale::ALL.into_iter().enumerate() {
        assert_eq!(choose(&props, "settings/language", index), Some(FeatureAction::SetLanguage(locale)));
    }
    let appearance = props_for(SettingsSectionTab::Appearance);
    assert_eq!(choose(&appearance, "settings/theme", 2), Some(FeatureAction::SetTheme(ThemeChoice::System)));
    let sounds = props_for(SettingsSectionTab::Notifications);
    assert_eq!(
        choose(&sounds, "settings/sound-errors", 1),
        Some(FeatureAction::SetSound(AlertKind::Errors, String::from("staplebops-02")))
    );
    assert_eq!(
        intent_action(&sounds, UiIntent::Command("settings.sound.errors-enabled")),
        Some(FeatureAction::SetSoundEnabled(AlertKind::Errors, false))
    );
    let try_it = |props: &ViewProps| intent_action(props, UiIntent::Command("settings.sound.errors-try"));
    assert_eq!(try_it(&sounds), Some(FeatureAction::TrySound(AlertKind::Errors)));
    let silent = ViewProps { can_try_sounds: false, ..sounds };
    assert_eq!(try_it(&silent), None);
    assert!(view(&silent).find("settings/sound-errors-try").is_none(), "nothing here could play it");
    let notifications = props_for(SettingsSectionTab::Notifications);
    assert_eq!(
        intent_action(&notifications, UiIntent::Command("settings.notify.errors")),
        Some(FeatureAction::SetNotification(AlertKind::Errors, true))
    );
    for section in SettingsSectionTab::ALL {
        assert_eq!(intent_action(&props, section.intent()), Some(FeatureAction::SelectSection(section)));
    }
    assert_eq!(choose(&props, "settings/tabs", 9), None);
    assert_eq!(choose(&props, "models/list-byok", 0), None);
    assert_eq!(intent_action(&props, UiIntent::Command("settings.repair")), None, "a healthy document is not repaired");
    assert_eq!(intent_action(&props, UiIntent::Command("conversation.send")), None);
}

fn props_for(section: SettingsSectionTab) -> ViewProps {
    props(section)
}

#[test]
fn a_silenced_sound_cannot_be_rechosen_until_its_switch_is_on() {
    let mut props = props(SettingsSectionTab::Notifications);
    props.settings.as_mut().unwrap().sounds.agent_enabled = false;
    props.settings.as_mut().unwrap().sounds.agent = String::from("retired-sound");
    let tree = view(&props);
    let list = tree.component::<Select>("settings/sound-agent").unwrap();
    assert_eq!(list.items.len(), 4, "a committed sound outside the offer stays visible");
    assert!(!list.is_usable() && !list.items[3].is_usable());
    assert_eq!((list.chosen, &list.items[3].label), (Some(3), &ChoiceLabel::Text(String::from("retired-sound"))));
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: "settings/sound-agent", index: 0 }), None);
}

/// `props` as its window has them once `action` landed.
fn landed(props: &ViewProps, action: &FeatureAction) -> ViewProps {
    let mut next = props.clone();
    assert!(action.edit_ui(next.settings.as_mut().unwrap()), "{action:?}");
    next.text_drafts.clear();
    next
}

#[test]
fn every_font_size_from_eight_to_seventy_two_can_be_set() {
    let mut props = props(SettingsSectionTab::General);
    let shown = |props: &ViewProps| view(props).component::<NumberStepper>("settings/font-size").unwrap().value;
    let set =
        |props: &ViewProps, index| intent_action(props, UiIntent::Choose { listbox: "settings/font-size", index });
    for size in 8..=72_u32 {
        let action = FeatureAction::SetFontSize(size);
        assert_eq!(set(&props, usize::try_from(size).unwrap() - 8), Some(action.clone()), "size {size}");
        props = landed(&props, &action);
        assert_eq!(shown(&props), i32::try_from(size).unwrap());
    }
    assert_eq!(set(&props, 65), None);
}

/// Everything 常规 shows, in the order and the words of the released page (`sections-personal.tsx`).
#[test]
fn the_general_page_has_the_rows_of_the_released_one() {
    let mut props = props(SettingsSectionTab::General);
    props.editors[0].icon = Some(Picture { width: 1, height: 1, rgba: [0_u8; 4].into() });
    let tree = view(&props);
    let rt = runtime(tree.clone(), Locale::ZhCn);
    let rows: Vec<String> = rt
        .elements()
        .into_iter()
        .filter(|info| info.key.as_deref().is_some_and(|key| key.ends_with(":row")))
        .filter_map(|info| info.label)
        .collect();
    let released = ["回答进行中继续发送", "显示自定义助手", "更新后显示版本说明", "语言", "字号", "打开文件用"];
    assert_eq!(rows, released);
    let editors = tree.component::<Select>("settings/open-files-with").unwrap();
    let names: Vec<&ChoiceLabel> = editors.items.iter().map(|item| &item.label).collect();
    let named = |name: &str| ChoiceLabel::Text(name.to_owned());
    let default = ChoiceLabel::from(Message::SettingsOpenFilesWithDefault);
    assert_eq!(names, [&default, &named("Visual Studio Code"), &named("Example")]);
    assert!(matches!(editors.items[1].mark, Some(Mark::Picture(_))) && editors.items[2].mark.is_none());
    assert_eq!(editors.chosen, Some(2));
    let languages = tree.component::<Select>("settings/language").unwrap();
    assert_eq!(languages.chosen, Some(0));
    assert_eq!(
        languages.items.iter().map(|item| &item.label).collect::<Vec<_>>(),
        [&named("简体中文"), &named("English")]
    );
    props.settings.as_mut().unwrap().general.open_files_with.clear();
    assert_eq!(view(&props).component::<Select>("settings/open-files-with").unwrap().chosen, Some(0));
}

/// Each row says itself how its last change went, and 「重试」 on it asks for that change again.
#[test]
fn a_row_says_how_its_change_went_and_offers_to_try_it_again() {
    let of_row = |props: &ViewProps, key: &str| {
        let page = view(props);
        let row = page.component::<SettingRow>(key).unwrap_or_else(|| panic!("no row {key}"));
        (row.status, row.error.clone(), row.retry)
    };
    for tab in [SettingsSectionTab::General, SettingsSectionTab::Notifications, SettingsSectionTab::Keybinds] {
        let mut props = props(tab);
        let mut raised = Vec::new();
        intents(&view(&props), &mut raised);
        let mut rows: Vec<&'static str> = Vec::new();
        for (intent, _) in raised {
            rows.extend(intent_action(&props, intent).and_then(|action| match action {
                FeatureAction::RecordShortcut(command) => shortcut_field_key(command),
                action => action.saving_row(),
            }));
        }
        rows.dedup();
        assert!(rows.len() >= 6, "{tab:?}: {rows:?}");
        for key in rows {
            let row = format!("{key}:row");
            assert_eq!(of_row(&props, &row).0, SaveStatus::Idle);
            for (status, error) in
                [(SaveStatus::Saving, None), (SaveStatus::Error, Some(Message::SettingsErrorWriteFailed))]
            {
                props.saves = BTreeMap::from([(key, RowSave { status, error })]);
                let (shown, words, retry) = of_row(&props, &row);
                assert_eq!((shown, words), (status, error.map(ChoiceLabel::from)), "{key}");
                let again = intent_action(&props, retry.unwrap());
                assert_eq!(again, error.map(|_| FeatureAction::Retry(key)), "{key}");
            }
            props.saves.clear();
        }
    }
}

#[test]
fn every_memory_limit_from_one_to_forty_can_be_set() {
    let mut props = props(SettingsSectionTab::Memory);
    let shown = |props: &ViewProps| view(props).component::<NumberStepper>("settings/memory-max-items").unwrap().value;
    let set = |props: &ViewProps, index| {
        intent_action(props, UiIntent::Choose { listbox: "settings/memory-max-items", index })
    };
    for limit in 1..=40u32 {
        let action = FeatureAction::SetMemoryMaxItems(limit);
        assert_eq!(set(&props, usize::try_from(limit).unwrap() - 1), Some(action.clone()), "limit {limit}");
        props = landed(&props, &action);
        assert_eq!(shown(&props), i32::try_from(limit).unwrap());
    }
    assert_eq!(set(&props, 40), None);
    let mut ui = CodePuppySettings::default();
    assert!(!FeatureAction::SetMemoryMaxItems(41).edit_ui(&mut ui));
    assert!(!FeatureAction::SetMemoryMaxItems(0).edit_ui(&mut ui));
    assert_eq!(ui, CodePuppySettings::default());
}

#[test]
fn memory_projection_states_gate_save_and_reload() {
    let mut props = props(SettingsSectionTab::Memory);
    let save = |props: &ViewProps| intent_action(props, UiIntent::Command("settings.memory.save"));
    let reload = |props: &ViewProps| intent_action(props, UiIntent::Command("settings.memory.reload"));
    assert_eq!(save(&props), Some(FeatureAction::SaveMemory(String::from("偏好简洁的中文回答"))));
    assert_eq!(reload(&props), Some(FeatureAction::ReloadMemory));
    assert!(matches!(
        view(&props).find("settings/memory-status"),
        Some(Node::Notice { message: "settings.memory.synced", .. })
    ));
    props.memory.status = MemoryProjectionStatus::Conflict;
    let tree = view(&props);
    assert!(matches!(
        tree.find("settings/memory-status"),
        Some(Node::Alert { message: "settings.memory.conflict", .. })
    ));
    assert!(!can_press(&tree, "settings/memory-save"));
    assert_eq!(save(&props), None, "saving over a change made elsewhere is refused");
    assert_eq!(reload(&props), Some(FeatureAction::ReloadMemory));
    props.memory.status = MemoryProjectionStatus::Pending;
    assert_eq!((save(&props), reload(&props)), (None, None));
    // One that was not saved says why instead of being up to date, and the same press saves it.
    props.memory.status = MemoryProjectionStatus::NotSaved(Message::WorkspaceDiskFull);
    assert!(matches!(
        view(&props).find("settings/memory-status"),
        Some(Node::Alert { message: "workspace.disk.full", .. })
    ));
    assert_eq!(save(&props), Some(FeatureAction::SaveMemory(String::from("偏好简洁的中文回答"))));
    props.memory.status = MemoryProjectionStatus::Unavailable(Message::SettingsMemoryUnavailable);
    let tree = view(&props);
    assert!(matches!(tree.find("settings/memory-text"), Some(Node::TextInput { editable: false, .. })));
    assert!(matches!(
        tree.find("settings/memory-status"),
        Some(Node::Alert { message: "settings.memory.unavailable", .. })
    ));
    let rt = runtime(tree, Locale::EnUs);
    assert_eq!(element(&rt, "settings/memory-text").label.as_deref(), Some("Memory"));
}

/// The shortcuts of the released page (`keybinds.ts`) in its groups, each with its keys now.
#[test]
fn the_shortcuts_are_those_of_the_released_page_with_their_first_chord() {
    let props = props(SettingsSectionTab::Keybinds);
    let tree = view(&props);
    let rt = runtime(tree.clone(), Locale::ZhCn);
    let said: Vec<String> = rt
        .elements()
        .into_iter()
        .filter(|info| info.key.as_deref().is_some_and(|key| key.starts_with("settings/keybind-")))
        .filter(|info| info.role == "button")
        .filter_map(|info| info.label)
        .collect();
    let caps = |words: [&str; 11]| words.map(str::to_owned);
    let released = caps([
        "新建对话:⌘⇧S",
        "搜索与命令:⌘K",
        "停止回答:⌘.",
        "打开项目:⌘O",
        "打开设置:⌘,",
        "显示或隐藏左栏:⌘B",
        "显示或隐藏右栏:⌘⇧R",
        "恢复默认",
        "切到对话:⌘1",
        "切到定制中心:⌘2",
        "切到自动化:⌘3",
    ]);
    assert_eq!(said, released);
    let headings: Vec<String> =
        rt.elements().into_iter().filter(|info| info.role == "heading").filter_map(|info| info.text).collect();
    assert_eq!(headings, ["快捷键", "对话", "窗口", "导航"]);
    // Only the one that was set has a way back, and it takes nothing else back.
    let back = tree.component::<IconButton>("settings/keybind-rail-toggle:reset").unwrap().press.unwrap();
    let action = intent_action(&props, back).unwrap();
    assert_eq!(action, FeatureAction::SetShortcut(Command::RailToggle, None));
    let keybinds = |action: &FeatureAction| landed(&props, action).settings.unwrap().keybinds;
    assert_eq!(keybinds(&action).into_keys().collect::<Vec<_>>(), ["terminal.toggle", "theme.toggle"]);
    let all = intent_action(&props, UiIntent::Command("settings.keybinds.reset")).unwrap();
    assert_eq!(all, FeatureAction::ResetKeybinds);
    assert_eq!(keybinds(&all).into_keys().collect::<Vec<_>>(), ["terminal.toggle", "theme.toggle"], "not on this page");
    let set = FeatureAction::SetShortcut(Command::SessionNew, Some(String::from("mod+shift+k")));
    assert_eq!(keybinds(&set).get("session.new").map(String::as_str), Some("mod+shift+k"));
}

#[test]
fn a_shortcut_says_what_it_hears_and_what_is_in_its_way() {
    let mut props = props(SettingsSectionTab::Keybinds);
    let field = |props: &ViewProps| view(props).component::<ShortcutField>("settings/keybind-search").unwrap().clone();
    let press = field(&props).press.unwrap();
    assert_eq!(intent_action(&props, press), Some(FeatureAction::RecordShortcut(Command::ChatSearch)));
    let mut recording = ShortcutRecording {
        command: Command::ChatSearch,
        is_listening: true,
        held: Some(String::from("mod+shift")),
        problem: None,
    };
    props.recording = Some(recording.clone());
    let shown = field(&props);
    assert!(shown.is_recording && shown.conflict.is_none());
    assert_eq!(shown.held.as_deref(), Some("mod+shift"));
    let other = view(&props).component::<ShortcutField>("settings/keybind-stop").unwrap().clone();
    assert!(!other.is_recording, "one at a time");
    let note = |props: &ViewProps| match field(props).conflict {
        Some(ChoiceLabel::Text(words)) => words,
        Some(ChoiceLabel::Message(key)) => I18nCatalog::new(Locale::ZhCn).text(Message::from_key(key).unwrap()).into(),
        None => String::new(),
    };
    recording.problem = Some(ShortcutProblem::Unusable);
    props.recording = Some(recording.clone());
    assert_eq!(note(&props), "这个键不能用,换一个");
    recording.problem = Some(ShortcutProblem::Taken(Command::SurfaceCustomization));
    props.recording = Some(recording.clone());
    assert_eq!(note(&props), "已被「切到定制中心」使用");
    recording.is_listening = false;
    props.recording = Some(recording);
    assert_eq!(note(&props), "没改:已被「切到定制中心」使用");
    // A shortcut of the page is in the way of another, by its first keys; its own is not.
    let taken = |command, combo| shortcut_taken_by(&props.shortcuts, command, combo);
    assert_eq!(taken(Command::ChatSearch, "cmd+2"), Some(Command::SurfaceCustomization));
    assert_eq!(taken(Command::SurfaceCustomization, "mod+2"), None);
    assert_eq!(taken(Command::ChatSearch, "mod+n"), None, "the second one of a new chat");
}

#[test]
fn endpoints_show_manual_overrides_and_edit_only_the_named_one() {
    let mut props = props(SettingsSectionTab::Diagnostics);
    let tree = view(&props);
    assert!(matches!(
        tree.find("settings/endpoints-status"),
        Some(Node::Alert { message: "settings.endpoints.manual", .. })
    ));
    assert!(matches!(
        tree.find("settings/endpoint-platform"),
        Some(Node::TextInput { value, .. }) if value == "https://relay.example.test"
    ));
    assert!(matches!(tree.find("settings/endpoint-web"), Some(Node::TextInput { value, .. }) if value.is_empty()));
    assert_eq!(
        intent_action(&props, UiIntent::Command("settings.endpoints.reset")),
        Some(FeatureAction::ResetEndpoints)
    );
    let base = props.endpoints.clone().unwrap();
    let mut edited = base.clone();
    assert!(
        FeatureAction::SetEndpoint(EndpointKind::Cloud, Some(String::from(" https://cloud.example.test ")))
            .edit_endpoints(&mut edited)
    );
    assert_eq!(edited, EndpointOverridesV1 { cloud: Some(String::from("https://cloud.example.test")), ..base.clone() });
    assert!(FeatureAction::SetEndpoint(EndpointKind::Platform, Some(String::from("   "))).edit_endpoints(&mut edited));
    assert_eq!(edited.platform, None, "a blank override means the default");
    assert!(FeatureAction::ResetEndpoints.edit_endpoints(&mut edited));
    assert_eq!(edited, EndpointOverridesV1::default());
    assert!(!FeatureAction::SetMemoryInject(true).edit_endpoints(&mut edited));
    assert!(!FeatureAction::ResetEndpoints.edit_ui(&mut CodePuppySettings::default()));
    props.endpoints = Some(EndpointOverridesV1::default());
    let tree = view(&props);
    assert!(matches!(
        tree.find("settings/endpoints-status"),
        Some(Node::Notice { message: "settings.endpoints.default", .. })
    ));
    assert_eq!(intent_action(&props, UiIntent::Command("settings.endpoints.reset")), None);
}

/// While the document is damaged the rows show the defaults, and a change of them is what it is built anew from.
#[test]
fn a_damaged_document_shows_the_defaults_and_each_row_can_be_changed() {
    let mut props = props(SettingsSectionTab::General);
    props.health = DocumentHealth::Corrupt;
    props.settings = Some(CodePuppySettings::default());
    props.endpoints = None;
    let tree = view(&props);
    let banner = tree.component::<Banner>("settings/health").unwrap();
    assert_eq!(banner.words, ChoiceLabel::from(Message::SettingsHealthCorrupt));
    assert!(tree.component::<Switch>("settings/show-custom-agents").unwrap().is_usable());
    let action = intent_action(&props, UiIntent::Command("settings.release-notes")).unwrap();
    assert_eq!(action, FeatureAction::SetGeneral(GeneralToggle::ReleaseNotes, false));
}

#[test]
fn what_cannot_be_used_says_so_and_offers_the_way_out() {
    use DocumentHealth as Health;
    for (health, words, way_out, action) in [
        (Health::Unread, Message::SettingsHealthUnread, "settings/reload", FeatureAction::Reload),
        (Health::UiInvalid, Message::SettingsHealthCorrupt, "settings/repair", FeatureAction::Repair),
        (Health::Corrupt, Message::SettingsHealthCorrupt, "settings/repair", FeatureAction::Repair),
    ] {
        let mut props = props(SettingsSectionTab::General);
        props.health = health;
        props.settings = None;
        props.endpoints = None;
        props.last_error = Some(Message::SettingsErrorWriteFailed);
        let tree = view(&props);
        assert_eq!(tree.validate(), Ok(()));
        assert!(tree.find("settings/release-notes").is_none());
        assert!(tree.component::<Select>("settings/language").unwrap().is_usable(), "it has a place of its own");
        let banner = tree.component::<Banner>("settings/health").unwrap();
        assert_eq!((&banner.words, banner.actions.len()), (&ChoiceLabel::from(words), 1), "{health:?}");
        let press = tree.component::<Button>(way_out).unwrap().press.unwrap();
        assert_eq!(intent_action(&props, press), Some(action));
        let error = tree.component::<InlineNotice>("settings/error").unwrap();
        assert_eq!(error.words, ChoiceLabel::from(Message::SettingsErrorWriteFailed));
        for id in
            ["settings.release-notes", "settings.memory.inject", "settings.keybinds.reset", "settings.endpoints.reset"]
        {
            assert_eq!(intent_action(&props, UiIntent::Command(id)), None, "{health:?} {id}");
        }
        // The clears and the capability document do not depend on the preferences.
        props.section = SettingsSectionTab::Diagnostics;
        assert!(can_press(&view(&props), "settings/clear-data"));
        assert_eq!(intent_action(&props, UiIntent::Command("settings.clear.data")), Some(FeatureAction::ClearData));
        // The scheme can be picked, and says beside itself that it is not saved.
        props.section = SettingsSectionTab::Appearance;
        let unsaved = |props: &ViewProps| {
            let page = view(props);
            page.component::<SettingRow>("settings/theme:row").unwrap().error.clone()
        };
        assert_eq!(unsaved(&props), None);
        props.unsaved_scheme = Some(ThemeChoice::Dark);
        let tree = view(&props);
        assert_eq!(tree.validate(), Ok(()));
        assert_eq!(unsaved(&props), Some(Message::SettingsThemeUnsaved.into()));
        assert_eq!(tree.component::<Segmented>("settings/theme").unwrap().chosen, Some(1));
        props.section = SettingsSectionTab::Tools;
        let tree = view(&props);
        assert!(tree.find(SAVED_RULES).is_some(), "what was allowed can be taken back all the same");
        assert!(tree.find("settings/capability-text").is_some());
        props.section = SettingsSectionTab::Memory;
        assert!(view(&props).find("settings/memory-text").is_some(), "memory has its own source");
        assert_eq!(
            intent_action(&props, UiIntent::Choose { listbox: "settings/tabs", index: 4 }),
            Some(FeatureAction::SelectSection(SettingsSectionTab::Tools))
        );
    }
}

#[test]
fn each_memory_candidate_can_be_confirmed_or_dismissed_by_its_own_buttons() {
    let mut props = props(SettingsSectionTab::Memory);
    props.memory.candidates = vec![
        MemoryCandidateView { id: String::from("mem_a"), text: String::from("用两个空格缩进") },
        MemoryCandidateView { id: String::from("mem_b"), text: String::from("提交前先跑测试") },
    ];
    let tree = view(&props);
    tree.validate().unwrap();
    let Some(Node::ActionList { entries, enabled: true, .. }) = tree.find("settings/memory-candidates") else {
        panic!("no candidate list")
    };
    assert_eq!(entries, &["用两个空格缩进", "提交前先跑测试"]);
    let Some(Node::TextInput { value, .. }) = tree.find("settings/memory-text") else { panic!("no memory text") };
    assert_eq!(value, "偏好简洁的中文回答", "candidates are never part of the editable text");
    let choose = |props: &ViewProps, index| {
        intent_action(props, UiIntent::Choose { listbox: "settings/memory-candidates", index })
    };
    assert_eq!(choose(&props, 0), Some(FeatureAction::ConfirmMemoryCandidate(String::from("mem_a"))));
    assert_eq!(choose(&props, 1), Some(FeatureAction::DismissMemoryCandidate(String::from("mem_a"))));
    assert_eq!(choose(&props, 2), Some(FeatureAction::ConfirmMemoryCandidate(String::from("mem_b"))));
    assert_eq!(choose(&props, 3), Some(FeatureAction::DismissMemoryCandidate(String::from("mem_b"))));
    assert_eq!(choose(&props, 4), None);
    let mut rt = runtime(tree, Locale::ZhCn);
    let dismiss = codepuppy_ui::action_list_key("settings/memory-candidates", 1, "dismiss");
    let (x, y) = rt.find(&dismiss).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
    assert_eq!(rt.state.intents, [UiIntent::Choose { listbox: "settings/memory-candidates", index: 3 }]);
    props.memory.status = MemoryProjectionStatus::Conflict;
    assert!(matches!(view(&props).find("settings/memory-candidates"), Some(Node::ActionList { enabled: false, .. })));
    assert_eq!(choose(&props, 0), None, "a candidate is not changed over a memory that changed elsewhere");
    props.memory.candidates.clear();
    assert!(view(&props).find("settings/memory-candidates").is_none());
}

#[test]
fn typed_text_shows_as_the_windows_draft_and_applies_only_what_changed() {
    let mut props = props(SettingsSectionTab::Diagnostics);
    assert!(!can_press(&view(&props), "settings/endpoints-apply"));
    assert_eq!(intent_action(&props, UiIntent::Command("settings.endpoints.apply")), None);
    let cloud = SettingsTextField::Endpoint(EndpointKind::Cloud);
    props.text_drafts.insert(cloud, String::from(" https://c.test "));
    // A draft equal to the committed value is nothing to apply.
    props
        .text_drafts
        .insert(SettingsTextField::Endpoint(EndpointKind::Platform), String::from("https://relay.example.test "));
    let tree = view(&props);
    assert!(
        matches!(tree.find(cloud.key()), Some(Node::TextInput { value, editable: true, .. }) if value == " https://c.test ")
    );
    assert!(can_press(&tree, "settings/endpoints-apply"));
    // The input method's open composition shows in the focused field and is not part of it.
    props.composing = Some((cloud, String::from("zi ti")));
    let tree = view(&props);
    assert!(matches!(
        tree.find(cloud.key()),
        Some(Node::Textbox { value, preedit: Some(preedit), .. }) if value == " https://c.test " && preedit == "zi ti"
    ));
    let apply = intent_action(&props, UiIntent::Command("settings.endpoints.apply")).unwrap();
    assert_eq!(
        apply,
        FeatureAction::ApplyText(vec![(
            SettingsTextField::Endpoint(EndpointKind::Cloud),
            String::from(" https://c.test ")
        )]),
        "a draft that trims to the committed endpoint is nothing to apply"
    );
    let mut endpoints = props.endpoints.clone().unwrap();
    assert!(apply.edit_endpoints(&mut endpoints));
    assert_eq!(endpoints.cloud.as_deref(), Some("https://c.test"));
    assert_eq!(endpoints.platform.as_deref(), Some("https://relay.example.test"));
    assert!(!apply.edit_ui(&mut CodePuppySettings::default()));
    assert_eq!(
        SettingsTextField::from_key("settings/endpoint-cloud"),
        Some(SettingsTextField::Endpoint(EndpointKind::Cloud))
    );
    assert_eq!(SettingsTextField::from_key("settings/font-size"), None, "a number field has its text itself");
    assert_eq!(SettingsTextField::Memory.apply(String::from("x")), None, "the memory text is saved, not applied");
}

/// 导出 and 重启, each with how it went in the words under its name (`sections-system.tsx`, `DiagnosticsSection`).
#[test]
fn the_logs_and_the_engine_have_a_button_each_that_waits_while_it_works_and_say_how_it_ended() {
    let set = |props: &mut ViewProps, key: &str, started: StartedView| match key {
        "settings/logs-export" => props.export = started,
        _ => props.restart = started,
    };
    for (key, title, action) in [
        ("settings/logs-export", Message::SettingsLogsExport, FeatureAction::ExportLogs),
        ("settings/engine-restart", Message::SettingsEngineRestart, FeatureAction::RestartEngine),
    ] {
        let mut props = props(SettingsSectionTab::Diagnostics);
        let shown = |props: &ViewProps| {
            let page = view(props);
            let row = page.component::<SettingRow>(&format!("{key}:row")).unwrap().clone();
            let button = page.component::<Button>(key).unwrap();
            (row.title, row.description, button.press.unwrap(), button.is_busy)
        };
        let (name, words, press, is_busy) = shown(&props);
        assert_eq!((name, words, is_busy), (title.into(), None, false));
        assert_eq!(intent_action(&props, press), Some(action.clone()));
        set(&mut props, key, StartedView { is_running: true, outcome: None });
        assert!(shown(&props).3);
        assert_eq!(intent_action(&props, press), None, "it is on its way");
        let done = StartedView { is_running: false, outcome: Some(Message::SettingsEngineRestarted.into()) };
        set(&mut props, key, done);
        assert_eq!(shown(&props).1, Some(Message::SettingsEngineRestarted.into()));
        assert_eq!(intent_action(&props, press), Some(action), "and can be asked for again");
    }
}

#[test]
fn every_problem_has_a_row_with_what_can_be_done_and_without_one_all_is_well() {
    let mut props = props(SettingsSectionTab::Diagnostics);
    let page = view(&props);
    let none = page.component::<SettingRow>("settings/no-problems").unwrap();
    assert_eq!(none.title, Message::ProblemsNone.into());
    let well = page.component::<StatusMark>("settings/all-well").unwrap();
    assert_eq!((&well.status, &well.label), (&Status::Success, &Some(Message::ProblemsAllWell.into())));

    let problem = |key: &str, title: &str, detail, action| ProblemView {
        key: key.to_owned(),
        title: title.to_owned(),
        detail,
        action,
    };
    props.problems = vec![
        problem("models", "平台模型清单暂时取不到", Some(Message::ProblemServer), Message::CommonRetry),
        problem("github", "GitHub 需要登录", None, Message::ProblemSignIn),
    ];
    let page = view(&props);
    page.validate().unwrap();
    assert!(page.find("settings/no-problems").is_none());
    let row = |key: &str| page.component::<SettingRow>(&format!("settings/problem/{key}:row")).unwrap();
    assert_eq!(row("models").description, Some(Message::ProblemServer.into()));
    assert_eq!((&row("github").title, &row("github").description), (&String::from("GitHub 需要登录").into(), &None));
    let button = page.component::<Button>("settings/problem/github").unwrap();
    assert_eq!(button.label, Message::ProblemSignIn.into());
    let press = button.press.unwrap();
    assert_eq!(intent_action(&props, press), Some(FeatureAction::SolveProblem(String::from("github"))));
    props.problems.pop();
    assert_eq!(intent_action(&props, press), None, "it is gone");
}

/// The card 「版本」 (`RuntimesPage.tsx`, `VersionCard`), and the line about WSL on a system that has none.
#[test]
fn the_page_of_the_runtimes_says_which_build_this_is_and_looks_for_a_newer_one() {
    let mut props = props(SettingsSectionTab::Runtimes);
    props.version = VersionView {
        application: String::from("0.4.0 · 正式版"),
        build: String::from("2026-12-24 · macOS 26.3 arm64"),
        engine: String::from("2.6.7"),
        is_copied: false,
    };
    let page = view(&props);
    page.validate().unwrap();
    let wsl = page.component::<SettingRow>("settings/wsl").unwrap();
    assert_eq!(
        (&wsl.title, &wsl.description),
        (&Message::SettingsWsl.into(), &Some(Message::SettingsWslOnlyThere.into()))
    );
    let rt = runtime(page, Locale::ZhCn);
    let drawn: Vec<String> = rt.elements().into_iter().filter_map(|info| info.text).collect();
    for words in ["Code Puppy", "0.4.0 · 正式版", "构建", "2026-12-24 · macOS 26.3 arm64", "内核", "2.6.7", "不适用"]
    {
        assert!(drawn.iter().any(|text| text == words), "{words} in {drawn:?}");
    }
    let button = |props: &ViewProps, key: &str| view(props).component::<Button>(key).unwrap().clone();
    let check = button(&props, "settings/updates-check").press.unwrap();
    assert_eq!(intent_action(&props, check), Some(FeatureAction::CheckForUpdates));
    let copy = button(&props, "settings/version-copy");
    assert_eq!(copy.label, Message::CommonCopy.into());
    assert_eq!(intent_action(&props, copy.press.unwrap()), Some(FeatureAction::CopyVersion));
    props.version.is_copied = true;
    assert_eq!(button(&props, "settings/version-copy").label, Message::AccountMenuCopied.into());
    props.has_wsl = true;
    assert!(view(&props).find("settings/wsl").is_none(), "nothing is known of one that is there");
}

#[test]
fn each_clear_has_its_own_button_and_none_starts_while_one_runs() {
    let mut props = props(SettingsSectionTab::Diagnostics);
    for (key, command, action) in [
        ("settings/clear-credentials", "settings.clear.credentials", FeatureAction::ClearCredentials),
        ("settings/clear-data", "settings.clear.data", FeatureAction::ClearData),
    ] {
        props.clearing = false;
        let page = view(&props);
        let button = page.component::<Button>(key).unwrap();
        assert_eq!((button.press, button.is_usable()), (Some(UiIntent::Command(command)), true));
        assert_eq!(intent_action(&props, UiIntent::Command(command)), Some(action));
        props.clearing = true;
        assert!(!can_press(&view(&props), key), "{key}");
        assert_eq!(intent_action(&props, UiIntent::Command(command)), None, "{key}");
    }
    assert!(view(&props).find("settings/clear-keeps-key").is_none(), "there is no such entry on this system");
    let page = view(&ViewProps { clearing: false, keychain: true, ..props });
    assert!(matches!(
        page.find("settings/clear-keeps-key"),
        Some(Node::Notice { message, .. }) if *message == Message::SettingsClearKeepsKey.key()
    ));
    let mut rt = runtime(page, Locale::ZhCn);
    let named = |key| element(&rt, key).label;
    assert_eq!(named("settings/clear-credentials").as_deref(), Some("清除登录凭据"));
    assert_eq!(named("settings/clear-data").as_deref(), Some("重置本地应用数据"));
    let (x, y) = rt.find("settings/clear-data").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(0.0);
    assert_eq!(rt.state.intents, [UiIntent::Command("settings.clear.data")]);
}

#[test]
fn the_capability_document_saves_only_a_changed_text_and_says_what_is_wrong_with_the_stored_one() {
    use CapabilityDocumentStatus as Status;
    let mut props = props(SettingsSectionTab::Tools);
    let save = |props: &ViewProps| intent_action(props, UiIntent::Command("settings.capability.apply"));
    let typed = props.capability.clone().unwrap().text;
    for (status, editable, saves) in [
        (Status::Stored, true, false),
        (Status::Edited, true, true),
        (Status::Saving, false, false),
        (Status::Unavailable, false, false),
    ] {
        props.capability.as_mut().unwrap().status = status;
        assert_eq!(props.editable(SettingsTextField::Capability), editable, "{status:?}");
        assert_eq!(save(&props), saves.then(|| FeatureAction::SaveCapability(typed.clone())), "{status:?}");
        let tree = view(&props);
        assert!(tree.find("settings/capability-problem").is_none(), "{status:?}");
        assert!(tree.find("settings/capability-open").is_none(), "{status:?}");
        assert_eq!(can_press(&tree, "settings/capability-save"), saves, "{status:?}");
    }
    let file = String::from("/data/capability");
    let problem = CapabilityProblemView { reason: Message::SettingsCapabilityNoText, file: file.clone() };
    props.capability.as_mut().unwrap().problem = Some(problem);
    let tree = view(&props);
    let reason = tree.find("settings/capability-problem");
    assert!(matches!(reason, Some(Node::Alert { message: "settings.capability.no-text", .. })), "{reason:?}");
    assert!(matches!(tree.find("settings/capability-file"), Some(Node::Text { text, .. }) if *text == file));
    let open = intent_action(&props, UiIntent::Command("settings.capability.open"));
    assert_eq!(open, Some(FeatureAction::OpenCapabilityFile));
    assert!(tree.find("settings/capability-open").is_some());
    assert!(!format!("{props:?}").contains("我的服务"), "a printed page shows none of the document");
    // A page without an editor offers none.
    props.capability = None;
    assert!(view(&props).find("settings/capability-text").is_none());
    assert_eq!((save(&props), props.editable(SettingsTextField::Capability)), (None, false));
}

#[test]
fn nothing_in_any_section_leaves_the_side_of_the_window_at_any_font_size() {
    for tab in SettingsSectionTab::ALL {
        let mut props = props(tab);
        props.memory.candidates = vec![MemoryCandidateView {
            id: String::from("mem_a"),
            text: String::from("提交前先跑测试，再核对每一项改动，最后写清楚为什么要改"),
        }];
        props.capability.as_mut().unwrap().problem = Some(CapabilityProblemView {
            reason: Message::SettingsCapabilityBroken,
            file: format!("/Users/someone{}/capability", "/a folder with a long name".repeat(9)),
        });
        for locale in [Locale::ZhCn, Locale::EnUs] {
            for font_size in [8, 14, 72] {
                let rt = runtime_at(view(&props), locale, font_size);
                let outside: Vec<_> = rt
                    .elements()
                    .into_iter()
                    .filter(|info| info.rect[0] < -0.5 || info.rect[0] + info.rect[2] > 960.5)
                    .map(|info| (info.role, info.key, info.text, info.rect))
                    .collect();
                assert!(outside.is_empty(), "{tab:?} {locale:?} at {font_size}: {outside:?}");
            }
        }
    }
}

#[test]
fn a_section_that_is_not_shown_is_neither_drawn_nor_read_nor_reached_by_keyboard() {
    let controls = |tab| {
        let rt = runtime(view(&props(tab)), Locale::ZhCn);
        let shown = rt.elements().into_iter().filter(|info| INTERACTIVE.contains(&info.role) && info.role != "tab");
        shown.filter_map(|info| info.key).collect::<std::collections::BTreeSet<_>>()
    };
    for tab in SettingsSectionTab::ALL {
        let own = controls(tab);
        let mut rt = runtime(view(&props(tab)), Locale::ZhCn);
        let mut focused = std::collections::BTreeSet::new();
        for _ in 0..64 {
            rt.key(KeyEvent { key: Key::Tab, mods: Mods::NONE });
            rt.frame(1.0 / 60.0);
            focused.extend(rt.elements().into_iter().find(|info| info.focused).and_then(|info| info.key));
        }
        let read = rt.accessibility_tree();
        for other in SettingsSectionTab::ALL.into_iter().filter(|other| *other != tab) {
            for hidden in controls(other).difference(&own) {
                assert!(rt.find(hidden).is_none(), "{tab:?} draws {hidden} of {other:?}");
                assert!(!focused.contains(hidden), "{tab:?} focuses {hidden} of {other:?}");
                let said = read.nodes.iter().any(|(_, node)| node.author_id() == Some(hidden.as_str()));
                assert!(!said, "{tab:?} reads {hidden} of {other:?}");
            }
        }
        // Every section can be used without a pointer.
        assert!(
            own.is_empty() || focused.iter().any(|key| own.contains(key)),
            "{tab:?} has no control Tab reaches: {focused:?}"
        );
    }
}

/// What a chat may do without asking is its own tier; the switch that approved everything is gone (U-27).
#[test]
fn the_permissions_section_has_no_switch_that_approves_everything() {
    let mut props = props(SettingsSectionTab::Tools);
    for on in [false, true] {
        props.settings.as_mut().unwrap().permissions.auto_approve = on;
        let mut found = Vec::new();
        intents(&view(&props), &mut found);
        let switches = found.iter().filter(|(intent, _)| *intent == UiIntent::Command("settings.auto-approve"));
        assert_eq!(switches.count(), 0);
        assert_eq!(intent_action(&props, UiIntent::Command("settings.auto-approve")), None);
    }
}

#[test]
fn what_was_allowed_for_good_is_listed_in_the_users_words_and_each_can_be_taken_back() {
    let mut props = props(SettingsSectionTab::Tools);
    props.saved_rules.extend([rule("shell", "git *"), rule("edit", "*"), rule("webfetch", "https://a.test/*")]);
    let tree = view(&props);
    let Some(Node::ActionList { entries, buttons, enabled: true, .. }) = tree.find(SAVED_RULES) else {
        panic!("no rules")
    };
    assert_eq!(entries, &["cargo test", "/Users/a/图", "git", "edit", "webfetch · https://a.test/*"]);
    assert_eq!(buttons.len(), 1);
    let hint = |props: &ViewProps| view(props).find(FOLDER_RULE_HINT).cloned();
    let from_when = Node::Notice { key: FOLDER_RULE_HINT, message: Message::SettingsFolderRuleHint.key() };
    assert_eq!(hint(&props), Some(from_when), "a folder is not closed to the turn that runs");
    let revoke = |props: &ViewProps, index| intent_action(props, UiIntent::Choose { listbox: SAVED_RULES, index });
    for (index, saved) in props.saved_rules.iter().enumerate() {
        assert_eq!(revoke(&props, index), Some(FeatureAction::RevokeRule(saved.clone())));
    }
    assert_eq!(revoke(&props, props.saved_rules.len()), None);
    props.saved_rules.retain(|rule| rule.action != "external_directory");
    assert_eq!(hint(&props), None, "anything else counts from the next call on");
    props.saved_rules.clear();
    assert!(view(&props).find(SAVED_RULES).is_none());
}

#[test]
fn the_permissions_section_says_when_the_system_has_no_sandbox() {
    let mut props = props(SettingsSectionTab::Tools);
    assert!(
        matches!(view(&props).find(NO_OS_SANDBOX), Some(Node::Notice { message, .. }) if *message == Message::PermissionNoOsSandbox.key())
    );
    props.os_sandbox = true;
    assert!(view(&props).find(NO_OS_SANDBOX).is_none());
}
