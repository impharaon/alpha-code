//! Settings page: every section validates, resolves and renders in a headless Rune runtime,
//! and every control dispatches a typed action whose edit changes exactly its own field.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

use codepuppy_contracts::primitives::RevisionToken;
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_contracts::settings::CodePuppySettings;
use codepuppy_ui::components::{
    Banner, Button, Component, Dialog, IconButton, InlineNotice, Mark, NumberStepper, Segmented, Select, SettingRow,
    ShortcutField, Status, StatusMark, Switch, TextArea, TextField,
};
use codepuppy_ui::host::{Cx, El, ElementInfo, Env, Key, KeyEvent, KeyPlatform, Mods, Runtime};
use codepuppy_ui::{
    ChoiceLabel, DesktopTheme, I18nCatalog, Locale, Node, RenderContext, ShortcutReport, ThemeChoice, UiIntent,
    render_node,
};

use super::*;
use crate::tool_rules::tests::{rules, view as tools};
use crate::{
    CAPABILITY_CLASHES, ComponentAction, ComponentState, DocumentHealth, MemoryCounts, MemoryDraftView, MemoryListView,
    MemoryRowView, NO_OS_SANDBOX, ShortcutProblem, Told, shortcut_taken_by,
};

fn settings() -> CodePuppySettings {
    let mut ui = CodePuppySettings::default();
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
    ui.general.release_notes = !ui.general.release_notes;
    ui.general.show_custom_agents = !ui.general.show_custom_agents;
    ui.general.followup = PromptDelivery::Steer;
    ui.general.open_files_with = String::from("org.other.editor");
    ui.appearance.font_size = 20;
    ui.keybinds = BTreeMap::from([(String::from("mode.chat"), String::from("mod+shift+1"))]);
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

fn editor(id: &str, name: &str) -> EditorChoice {
    EditorChoice { id: id.to_owned(), name: name.to_owned(), icon: None }
}

fn memory(file: &str, title: &str, scope: MemoryScopeView) -> MemoryRowView {
    let (file, title, day) = (file.to_owned(), title.to_owned(), String::from("12-28"));
    MemoryRowView { revision: RevisionToken::of_bytes(file.as_bytes()), file, title, scope, day, waits: false }
}

/// One that waits and two of the user, in a window with a project.
fn memories() -> MemoryListView {
    let rows = vec![
        MemoryRowView { waits: true, ..memory("a.md", "提交前先跑测试", MemoryScopeView::Here) },
        memory("b.md", "用两个空格缩进", MemoryScopeView::Project(String::from("report"))),
        memory("c.md", "回答用中文", MemoryScopeView::Everywhere),
    ];
    let counts = Some(MemoryCounts { all: 3, of_project: 2 });
    MemoryListView { rows, unread: Vec::new(), waiting: 1, counts, is_of_project: false }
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
        memory: MemoryView { list: Some(Ok(memories())), draft: None },
        capability: Some(CapabilityDocumentView {
            status: CapabilityDocumentStatus::Edited,
            text: String::from("{\n  // 我的服务\n  \"permission\": \"ask\"\n}\n"),
            counts: None,
            problem: None,
            clashes: Vec::new(),
        }),
        tools: ToolsView::default(),
        allowed: AllowedView::default(),
        sites: None,
        os_sandbox: false,
        export: StartedView::default(),
        restart: StartedView::default(),
        storage: Some(StorageView {
            kinds: Some(vec![
                (Message::SettingsStorageChats, 3 << 29),
                (Message::SettingsStorageExtensions, 212 << 20),
                (Message::SettingsStorageCache, 9_000),
                (Message::SettingsStorageBackups, 0),
            ]),
            said: String::from("2 个可回收 · 共 14 个 · 已安装的扩展不受影响"),
            can_free: true,
            ..StorageView::default()
        }),
        problems: Vec::new(),
        components: Some(Vec::new()),
        version: VersionView::default(),
        has_wsl: false,
        last_error: None,
        unsaved_scheme: None,
        sound_options: vec![String::from("staplebops-01"), String::from("staplebops-02"), String::from("nope-03")],
        can_try_sounds: true,
        shortcuts,
        recording: None,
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
        general.release_notes,
        general.followup,
        general.show_custom_agents,
        general.open_files_with,
        appearance.font_size,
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
        | A::OpenMemoryFolder
        | A::ReviewMemories
        | A::ListMemories { .. }
        | A::AddMemory
        | A::EditMemory(_)
        | A::GiveMemoryTo(_)
        | A::SaveMemory
        | A::CloseMemory
        | A::ConfirmMemory { .. }
        | A::DeleteMemory { .. }
        | A::SaveCapability(_)
        | A::OpenCapabilityFile
        | A::RevokeRule(_)
        | A::RevokeSite(_)
        | A::Tools(_)
        | A::CheckStorage
        | A::FreeStorage
        | A::ExportLogs
        | A::RestartEngine
        | A::SolveProblem(_)
        | A::InstallComponent(_)
        | A::StopComponent(_)
        | A::CheckForUpdates
        | A::CopyVersion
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
fn named(words: &str) -> ChoiceLabel {
    ChoiceLabel::Text(words.to_owned())
}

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
            assert_eq!(changed_fields(&settings(), &inverted()).len(), 18, "the inverted fixture differs everywhere");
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
    next
}

/// What the user notices is the switches' to say, one for the notice and one for the sound.
#[test]
fn a_notice_and_a_sound_go_by_their_own_switches() {
    let sound = |told: Told| told.sound;
    for kind in AlertKind::ALL {
        for (notified, heard) in [(true, true), (true, false), (false, true), (false, false)] {
            let mut ui = settings();
            for change in [FeatureAction::SetNotification(kind, notified), FeatureAction::SetSoundEnabled(kind, heard)]
            {
                assert!(change.edit_ui(&mut ui));
            }
            let told = |is_always_shown, is_seen| kind.told(Some(&ui), is_always_shown, is_seen);
            // It is heard wherever the user is.
            let chosen = heard.then(|| kind.sound(&ui.sounds).to_owned());
            for (always, seen) in [(false, false), (false, true), (true, false), (true, true)] {
                assert_eq!(sound(told(always, seen)), chosen, "{kind:?}");
            }
            assert_eq!(told(false, false).is_shown, notified, "{kind:?}");
            assert!(!told(false, true).is_shown, "{kind:?}: they look at it");
            assert!(told(true, false).is_shown && told(true, true).is_shown, "{kind:?}");
        }
        // While the settings cannot be read nobody knows what they want to hear.
        assert_eq!(kind.told(None, false, false), Told { sound: None, is_shown: false });
        assert_eq!(kind.told(None, true, true), Told { sound: None, is_shown: true });
    }
}

#[test]
fn the_memory_that_goes_along_may_be_another_one_after_its_own_changes_and_after_a_look_at_the_file() {
    for action in [
        FeatureAction::SetMemoryInject(true),
        FeatureAction::SetMemoryInject(false),
        FeatureAction::SetMemoryMaxItems(7),
        FeatureAction::Repair,
        FeatureAction::Reload,
    ] {
        assert!(action.sets_memory(), "{action:?}");
    }
    for action in [
        FeatureAction::SetFontSize(14),
        FeatureAction::ResetKeybinds,
        FeatureAction::SetNotification(AlertKind::Agent, true),
        FeatureAction::SetLanguage(Locale::EnUs),
    ] {
        assert!(!action.sets_memory(), "{action:?}");
    }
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
    for (tab, min_rows) in [
        (SettingsSectionTab::General, 6),
        (SettingsSectionTab::Notifications, 6),
        (SettingsSectionTab::Keybinds, 6),
        (SettingsSectionTab::Memory, 2),
    ] {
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
        assert!(rows.len() >= min_rows, "{tab:?}: {rows:?}");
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

/// The memories one by one, each with its own buttons, as the released page has them.
#[test]
fn every_memory_is_listed_with_where_it_belongs_and_its_own_buttons() {
    let mut props = props(SettingsSectionTab::Memory);
    let tree = view(&props);
    assert_eq!(tree.validate(), Ok(()));
    let rt = runtime(tree, Locale::ZhCn);
    let read = |key: &str| element(&rt, key).label.unwrap_or_default();
    let choose = |props: &ViewProps, list, index| intent_action(props, UiIntent::Choose { listbox: list, index });
    for (index, (title, where_and_when)) in
        [("提交前先跑测试", "本项目 · 12-28"), ("用两个空格缩进", "report · 12-28"), ("回答用中文", "所有项目 · 12-28")]
            .into_iter()
            .enumerate()
    {
        let row = view(&props).component::<SettingRow>(&format!("settings/memory-item:{index}")).cloned().unwrap();
        assert_eq!((row.title, row.description), (named(title), Some(named(where_and_when))));
        assert_eq!(read(&format!("settings/memory-edit:{index}")), format!("编辑 {title}"));
        assert_eq!(read(&format!("settings/memory-delete:{index}")), format!("删除 {title}"));
        let file = ["a.md", "b.md", "c.md"][index].to_owned();
        let shown = RevisionToken::of_bytes(file.as_bytes());
        assert_eq!(choose(&props, "settings/memory-edit", index), Some(FeatureAction::EditMemory(file.clone())));
        let delete = Some(FeatureAction::DeleteMemory { file, shown });
        assert_eq!(choose(&props, "settings/memory-delete", index), delete, "the version the row shows");
    }
    // Only the one that waits can be confirmed, as it is shown; the notice above the list leads to it.
    let confirm = |props: &ViewProps, index| choose(props, "settings/memory-confirm", index);
    let shown = RevisionToken::of_bytes(b"a.md");
    assert_eq!(confirm(&props, 0), Some(FeatureAction::ConfirmMemory { file: String::from("a.md"), shown }));
    assert_eq!(confirm(&props, 1), None);
    let drawn = |key: &str| rt.elements().iter().any(|info| info.key.as_deref() == Some(key));
    assert!(drawn("settings/memory-confirm:0") && !drawn("settings/memory-confirm:1"));
    assert_eq!(crate::first_waiting_memory(&props).as_deref(), Some("settings/memory-confirm:0"));
    let notice = view(&props).component::<InlineNotice>("settings/memory-waiting").cloned().unwrap();
    assert_eq!(notice.words, named("有 1 条来自对话的新记忆等你确认"));

    // Which are listed can be chosen in a window with a project.
    let which = |props: &ViewProps| {
        let page = view(props);
        let which = page.component::<Segmented>("settings/memory-filter")?;
        Some((which.chosen, which.items.iter().map(|item| item.count).collect::<Vec<_>>()))
    };
    assert_eq!(which(&props), Some((Some(0), vec![Some(3), Some(2)])));
    let of_project = Some(FeatureAction::ListMemories { of_project: true });
    assert_eq!(choose(&props, "settings/memory-filter", 1), of_project);
    let list = |props: &mut ViewProps, change: &dyn Fn(&mut MemoryListView)| {
        let mut list = memories();
        change(&mut list);
        props.memory.list = Some(Ok(list));
    };
    list(&mut props, &|list| list.counts = None);
    assert_eq!(which(&props), None);

    // A file nobody can read is named with the reason and hides no other. An empty list says how to begin.
    list(&mut props, &|list| list.unread = vec![(String::from("photo.md"), Message::SettingsMemoryNoText)]);
    let page = view(&props);
    let file = page.component::<SettingRow>("settings/memory-file:0").unwrap();
    assert_eq!((&file.title, file.is_alert), (&named("photo.md"), true));
    assert_eq!(file.description, Some(Message::SettingsMemoryNoText.into()));
    assert!(page.find("settings/memory-item:2").is_some() && page.find("settings/memory-empty").is_none());
    props.memory.list = Some(Ok(MemoryListView::default()));
    let page = view(&props);
    assert!(page.find("settings/memory-empty").is_some() && page.find("settings/memory-waiting").is_none());
    props.memory.list = Some(Err(Message::SettingsMemoryUnavailable));
    let page = view(&props);
    let why = page.component::<InlineNotice>("settings/memory-unread").unwrap();
    assert_eq!(why.words, Message::SettingsMemoryUnavailable.into());
    assert!(page.find("settings/memory-empty").is_none(), "one that cannot be read is not empty");
    for command in ["open-folder", "review", "add"] {
        let press = UiIntent::Command(Box::leak(format!("settings.memory.{command}").into_boxed_str()));
        assert!(intent_action(&props, press).is_some(), "{command}");
    }
}

#[test]
fn a_memory_is_written_in_a_dialog_that_needs_a_title() {
    let mut props = props(SettingsSectionTab::Memory);
    let press = |props: &ViewProps, id| intent_action(props, UiIntent::Command(id));
    assert_eq!(press(&props, "settings.memory.save"), None, "nothing is open");
    let scopes = vec![MemoryScopeView::Here, MemoryScopeView::Everywhere, MemoryScopeView::Nowhere];
    let (title, body) = (String::from(" "), String::from("先结论\n再细节"));
    let draft = MemoryDraftView { is_new: true, title, body, scope: MemoryScopeView::Here, scopes, is_saving: false };
    props.memory.draft = Some(draft);
    let change = |props: &mut ViewProps, change: &dyn Fn(&mut MemoryDraftView)| {
        change(props.memory.draft.as_mut().unwrap());
    };
    let dialog = |props: &ViewProps| view(props).component::<Dialog>("settings/memory-dialog").unwrap().title.clone();
    assert_eq!(dialog(&props), Message::SettingsMemoryNew.into());
    assert!(!can_press(&view(&props), "settings/memory-save"));
    assert_eq!(press(&props, "settings.memory.save"), None);
    change(&mut props, &|draft| (draft.is_new, draft.title) = (false, String::from("周报格式")));
    assert_eq!(dialog(&props), Message::SettingsMemoryChange.into());
    assert!(can_press(&view(&props), "settings/memory-save"));
    assert_eq!(press(&props, "settings.memory.save"), Some(FeatureAction::SaveMemory));
    assert_eq!(press(&props, "settings.memory.close"), Some(FeatureAction::CloseMemory));
    let give =
        |props: &ViewProps, index| intent_action(props, UiIntent::Choose { listbox: "settings/memory-scope", index });
    assert_eq!(give(&props, 2), Some(FeatureAction::GiveMemoryTo(MemoryScopeView::Nowhere)));
    assert_eq!(give(&props, 3), None);
    let text = [SettingsTextField::MemoryTitle, SettingsTextField::MemoryBody].map(|field| props.field_text(field));
    assert_eq!(text, [Some(String::from("周报格式")), Some(String::from("先结论\n再细节"))]);

    props.composing = Some((SettingsTextField::MemoryTitle, String::from("er")));
    let page = view(&props);
    let title = page.component::<TextField>("settings/memory-title").unwrap();
    assert_eq!((title.value.as_str(), title.preedit.as_deref()), ("周报格式", Some("er")));
    assert_eq!(page.component::<TextArea>("settings/memory-body").unwrap().preedit, None);

    // While it is stored nothing of it changes.
    change(&mut props, &|draft| draft.is_saving = true);
    assert_eq!(press(&props, "settings.memory.save"), None);
    assert!(!props.editable(SettingsTextField::MemoryTitle) && !props.editable(SettingsTextField::MemoryBody));
    let rt = runtime(view(&props), Locale::ZhCn);
    assert_eq!(element(&rt, "settings/memory-title").label.as_deref(), Some("标题"));
    props.memory.draft = None;
    assert_eq!((props.field_text(SettingsTextField::MemoryBody), give(&props, 0)), (None, None));
}

/// 本机存储 of the released page (`StorageSection.tsx`): how much of each kind there is and how much of all, and what of
/// the extensions can go. That is freed only where there is something, and one thing is done at a time.
#[test]
fn what_is_kept_here_is_shown_by_kind_and_what_no_extension_needs_can_go() {
    let mut props = props(SettingsSectionTab::Memory);
    let pressed = |props: &ViewProps| {
        ["settings.storage.check", "settings.storage.free"].map(|id| intent_action(props, UiIntent::Command(id)))
    };
    let usable = |props: &ViewProps| {
        let page = view(props);
        ["settings/storage-check", "settings/storage-free"].map(|key| can_press(&page, key))
    };
    let drawn = |props: &ViewProps| -> Vec<String> {
        runtime(view(props), Locale::ZhCn).elements().into_iter().filter_map(|info| info.text).collect()
    };
    let said = drawn(&props);
    let of_each = ["会话记录", "1.5 GB", "扩展与组件", "212 MB", "缓存", "9 KB", "备份", "0 B"];
    for words in of_each.into_iter().chain(["本机存储", "1.7 GB", "2 个可回收 · 共 14 个 · 已安装的扩展不受影响"])
    {
        assert!(said.iter().any(|said| said == words), "{words}: {said:?}");
    }
    let (check, free) = (Some(FeatureAction::CheckStorage), Some(FeatureAction::FreeStorage));
    assert_eq!((pressed(&props), usable(&props)), ([check.clone(), free], [true, true]));

    let mut storage = props.storage.take().unwrap();
    storage.can_free = false;
    props.storage = Some(storage.clone());
    assert_eq!((pressed(&props), usable(&props)), ([check, None], [true, false]));
    let nodes = runtime(view(&props), Locale::ZhCn).accessibility_tree().nodes;
    let mut buttons = nodes.iter().filter(|(_, node)| node.author_id() == Some("settings/storage-free"));
    assert_eq!(buttons.next().and_then(|(_, node)| node.description()), Some("没有可回收的缓存"), "it says why");
    for (is_checking, is_freeing) in [(true, false), (false, true)] {
        props.storage = Some(StorageView { is_checking, is_freeing, can_free: true, ..storage.clone() });
        assert_eq!((pressed(&props), usable(&props)), ([None, None], [false, false]), "one is under way");
    }
    // Before anybody looked there is nothing to say of how much there is, and where nobody can look no card.
    props.storage = Some(StorageView::default());
    assert!(!drawn(&props).iter().any(|said| said == "会话记录"));
    props.storage = None;
    assert!(view(&props).find("settings/storage").is_none());
    assert_eq!(pressed(&props), [None, None]);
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

/// While the document is damaged the rows show the defaults, and a change of them is what it is built anew from.
#[test]
fn a_damaged_document_shows_the_defaults_and_each_row_can_be_changed() {
    let mut props = props(SettingsSectionTab::General);
    props.health = DocumentHealth::Corrupt;
    props.settings = Some(CodePuppySettings::default());
    let tree = view(&props);
    let banner = tree.component::<Banner>("settings/health").unwrap();
    assert_eq!(banner.words, ChoiceLabel::from(Message::SettingsHealthCorrupt));
    assert!(tree.component::<Switch>("settings/show-custom-agents").unwrap().is_usable());
    let action = intent_action(&props, UiIntent::Command("settings.release-notes")).unwrap();
    assert_eq!(action, FeatureAction::SetGeneral(GeneralToggle::ReleaseNotes, false));
}

/// Of a document that cannot be read again the page shows what was read before.
#[test]
fn what_was_read_before_stays_on_the_page_that_says_it_cannot_be_read() {
    let mut props = props(SettingsSectionTab::Appearance);
    props.health = DocumentHealth::Unread;
    props.settings.as_mut().unwrap().appearance.color_scheme = ThemeChoice::Dark;
    let tree = view(&props);
    let banner = tree.component::<Banner>("settings/health").unwrap();
    assert_eq!(banner.words, ChoiceLabel::from(Message::SettingsHealthUnread));
    assert_eq!(tree.component::<Segmented>("settings/theme").unwrap().chosen, Some(1));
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
        for id in ["settings.release-notes", "settings.memory.inject", "settings.keybinds.reset"] {
            assert_eq!(intent_action(&props, UiIntent::Command(id)), None, "{health:?} {id}");
        }
        // The logs and the engine do not depend on the preferences.
        props.section = SettingsSectionTab::Diagnostics;
        assert!(
            can_press(&view(&props), "settings/logs-export") && can_press(&view(&props), "settings/engine-restart")
        );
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
        assert!(tree.find("settings/allowed").is_some(), "what was allowed can be taken back all the same");
        assert!(tree.find("settings/capability-text").is_some());
        props.section = SettingsSectionTab::Memory;
        assert!(view(&props).find("settings/memory-item:0").is_some(), "memory has its own source");
        assert_eq!(
            intent_action(&props, UiIntent::Choose { listbox: "settings/tabs", index: 4 }),
            Some(FeatureAction::SelectSection(SettingsSectionTab::Tools))
        );
    }
}

/// The input method's open composition shows in the text it is in, after what is typed there, and is not part of it.
#[test]
fn what_is_composed_shows_after_the_text_it_is_in() {
    let mut props = props(SettingsSectionTab::Tools);
    let (field, typed) = (SettingsTextField::Capability, props.capability.clone().unwrap().text);
    let shown = |props: &ViewProps| view(props).find(field.key()).cloned();
    assert!(matches!(shown(&props), Some(Node::TextInput { value, editable: true, .. }) if value == typed));
    props.composing = Some((field, String::from("zi ti")));
    assert!(matches!(
        shown(&props),
        Some(Node::Textbox { value, preedit: Some(preedit), .. }) if value == typed && preedit == "zi ti"
    ));
    for field in SettingsTextField::ALL {
        assert_eq!(SettingsTextField::from_key(field.key()), Some(field));
    }
    assert_eq!(SettingsTextField::from_key("settings/font-size"), None, "a number field has its text itself");
}

/// 诊断 and 未恢复问题, and nothing after them (`sections-system.tsx`, `DiagnosticsSection`).
#[test]
fn the_page_of_the_diagnosis_has_the_two_cards_of_the_released_one() {
    let page = view(&props(SettingsSectionTab::Diagnostics));
    let rt = runtime(page, Locale::ZhCn);
    let headings: Vec<String> =
        rt.elements().into_iter().filter(|info| info.role == "heading").filter_map(|info| info.text).collect();
    assert_eq!(headings, ["诊断与恢复", "诊断", "未恢复问题"]);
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

    let problem = |key: &str, title: &str, detail: Option<Message>, action| ProblemView {
        key: key.to_owned(),
        title: title.to_owned(),
        detail: detail.map(Into::into),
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
}

/// Whoever has the Linux subsystem reads that no project runs in it yet, and nobody that it is for Windows only.
#[test]
fn windows_reads_that_no_project_runs_in_its_linux_subsystem_yet() {
    let mut props = props(SettingsSectionTab::Runtimes);
    for (has_wsl, state, line) in
        [(false, "不适用", "只在 Windows 上可用"), (true, "暂不支持", "在 Windows 的 Linux 子系统里运行项目")]
    {
        props.has_wsl = has_wsl;
        let page = view(&props);
        page.validate().unwrap();
        let drawn: Vec<String> =
            runtime(page, Locale::ZhCn).elements().into_iter().filter_map(|info| info.text).collect();
        for words in ["WSL", state, line] {
            assert!(drawn.iter().any(|text| text == words), "{words} in {drawn:?}");
        }
    }
}

/// The rows of the parts (`RuntimeCard`): in each state the word, the line under it and what the user can do.
#[test]
fn every_part_of_the_computer_says_how_it_stands_and_what_can_be_done() {
    use ComponentState as State;
    let mut props = props(SettingsSectionTab::Runtimes);
    let part = |state, detail: Option<&str>, action| ComponentView {
        id: ComponentId::Documents,
        state,
        detail: detail.map(String::from),
        version: String::from("26.8.3"),
        bytes: 299_927_705,
        action,
        is_busy: false,
    };
    let install = Some(FeatureAction::InstallComponent(ComponentId::Documents));
    let purpose = "生成与转换 Word、Excel、PPT、PDF";
    let of = "143 MB / 286 MB";
    let fetching = State::Fetching { received: 149_963_852, total: 299_927_705 };
    let there = "版本 26.8.3 · 286 MB";
    for (view, word, line, below, button) in [
        (
            part(State::Missing, None, Some(ComponentAction::Install)),
            "未安装",
            purpose,
            there,
            Some(Message::SettingsRuntimeInstall),
        ),
        (
            part(State::Missing, Some("可更新到 27"), Some(ComponentAction::Update)),
            "未安装",
            "可更新到 27",
            there,
            Some(Message::SettingsRuntimeUpdate),
        ),
        (part(fetching, None, None), "正在下载", of, "", None),
        (
            part(State::Failed, Some("下载服务返回 HTTP 503"), Some(ComponentAction::Retry)),
            "安装失败",
            "下载服务返回 HTTP 503",
            there,
            Some(Message::CommonRetry),
        ),
        (part(State::Ready, None, None), "就绪", purpose, there, None),
        (
            part(State::Unsupported, Some("这个平台没有发布文档转换组件"), None),
            "不适用",
            "这个平台没有发布文档转换组件",
            there,
            None,
        ),
    ] {
        props.components = Some(vec![view.clone()]);
        let page = super::view(&props);
        page.validate().unwrap();
        let rt = runtime(page.clone(), Locale::ZhCn);
        let drawn: Vec<String> = rt.elements().into_iter().filter_map(|info| info.text).collect();
        for words in ["文档转换组件", word, line, below].into_iter().filter(|words| !words.is_empty()) {
            assert!(drawn.iter().any(|text| text == words), "{words} in {drawn:?}");
        }
        let pressed = page.component::<Button>("settings/documents-install");
        assert_eq!(pressed.map(|it| it.label.clone()), button.map(ChoiceLabel::from));
        let press = UiIntent::Choose { listbox: "settings/runtimes-install", index: 0 };
        assert_eq!(pressed.and_then(|it| it.press), button.map(|_| press));
        assert_eq!(intent_action(&props, press), install.clone().filter(|_| button.is_some()));
        // Only what is on its way can be given up.
        let is_fetching = matches!(view.state, State::Fetching { .. });
        let stop = page.component::<IconButton>("settings/documents-stop").map(|it| it.press.unwrap());
        assert_eq!(stop.is_some(), is_fetching);
        let has_meter = rt.elements().iter().any(|info| info.key.as_deref() == Some("settings/documents-meter"));
        assert_eq!(has_meter, is_fetching);
        let asked = intent_action(&props, UiIntent::Choose { listbox: "settings/runtimes-stop", index: 0 });
        assert_eq!(asked, is_fetching.then_some(FeatureAction::StopComponent(ComponentId::Documents)));
    }
    // The button that was pressed goes on saying what it does, and takes no second press.
    let busy = ComponentView { is_busy: true, ..part(State::Missing, None, Some(ComponentAction::Install)) };
    props.components = Some(vec![busy]);
    assert!(super::view(&props).component::<Button>("settings/documents-install").unwrap().is_busy);
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: "settings/runtimes-install", index: 0 }), None);
    // Before anybody looked nothing is said of any of them, and nothing can be asked for.
    props.components = None;
    let page = super::view(&props);
    assert!(page.find("settings/runtimes-loading").is_some() && page.find("settings/wsl").is_none());
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: "settings/runtimes-install", index: 0 }), None);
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
    // From when what was saved counts is said under the text.
    assert!(tree.find("settings/capability-counts").is_none());
    props.capability.as_mut().unwrap().counts = Some(Message::SettingsCapabilityCountsOnceIdle);
    let counts = view(&props).find("settings/capability-counts").cloned();
    assert!(matches!(counts, Some(Node::Notice { message: "settings.capability.counts.once-idle", .. })), "{counts:?}");
    // What a save met is shown under the text: what is stored, and what was typed.
    let clash = |place: &str, stored: &str, typed: Option<&str>| ClashView {
        place: String::from(place),
        stored: Some(String::from(stored)),
        typed: typed.map(String::from),
    };
    assert!(view(&props).find(CAPABILITY_CLASHES).is_none());
    let address = clash("mcp.servers.docs.url", "\"https://a\"", Some("\"https://b\""));
    props.capability.as_mut().unwrap().clashes = vec![address, clash("", "// 备注\n// 我的服务", None)];
    let tree = view(&props);
    let Some(Node::Code { text, .. }) = tree.find(CAPABILITY_CLASHES) else { panic!("{tree:?}") };
    assert_eq!(text, "mcp.servers.docs.url\n- \"https://a\"\n+ \"https://b\"\n- // 备注\n- // 我的服务");
    assert!(!format!("{props:?}").contains("我的服务"), "a printed page shows none of it either");
    // A page without an editor offers none.
    props.capability = None;
    assert!(view(&props).find("settings/capability-text").is_none());
    assert_eq!((save(&props), props.editable(SettingsTextField::Capability)), (None, false));
}

/// With names that are too long for the page. A table of them scrolls in its own frame.
#[test]
fn nothing_in_any_section_leaves_the_side_of_the_window_at_any_font_size() {
    for tab in SettingsSectionTab::ALL {
        let mut props = props(tab);
        let title = "提交前先跑测试，再核对每一项改动，最后写清楚为什么要改";
        let mut list = memories();
        list.rows[0].title = title.repeat(3);
        list.rows[1].scope = MemoryScopeView::Project("weekly-report".repeat(9));
        list.unread = vec![(format!("{}.md", "photo".repeat(30)), Message::SettingsMemoryNoText)];
        props.memory.list = Some(Ok(list));
        props.capability.as_mut().unwrap().problem = Some(CapabilityProblemView {
            reason: Message::SettingsCapabilityBroken,
            file: format!("/Users/someone{}/capability", "/a folder with a long name".repeat(9)),
        });
        let mut rules = rules();
        rules.groups[0].row.title = "cloud_video_understand_with_a_name_that_goes_on_and_on".repeat(3).into();
        rules.groups[0].row.failed = Some(Message::SettingsToolsNotSaved);
        rules.groups[0].row.confirm = Some([Message::SettingsToolsConfirm, Message::SettingsFolderRuleHint]);
        props.tools = ToolsView { project: Some("weekly-report".repeat(9)), ..tools(rules) };
        props.capability.as_mut().unwrap().clashes = vec![ClashView {
            place: String::from("mcp.servers.docs.url"),
            stored: Some(format!("\"https://example.com{}\"", "/part".repeat(60))),
            typed: None,
        }];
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
    let props = props(SettingsSectionTab::Tools);
    let mut found = Vec::new();
    intents(&view(&props), &mut found);
    let switches = found.iter().filter(|(intent, _)| *intent == UiIntent::Command("settings.auto-approve"));
    assert_eq!(switches.count(), 0);
    assert_eq!(intent_action(&props, UiIntent::Command("settings.auto-approve")), None);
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
