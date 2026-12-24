//! Settings page: every section validates, resolves and renders in a headless Rune runtime,
//! and every control dispatches a typed action whose edit changes exactly its own field.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

use codepuppy_contracts::session::PromptDelivery;
use codepuppy_contracts::settings::{CodePuppySettings, EndpointOverridesV1, TitlebarPosition};
use codepuppy_ui::host::{Cx, El, ElementInfo, Env, Key, KeyEvent, KeyPlatform, Mods, Runtime};
use codepuppy_ui::{
    ChoiceLabel, DesktopTheme, I18nCatalog, Locale, Node, RenderContext, ShortcutReport, ThemeChoice, UiIntent,
    render_node,
};

use super::*;
use crate::{DocumentHealth, ModelOption};

fn settings() -> CodePuppySettings {
    let mut ui = CodePuppySettings::default();
    ui.appearance.mono = String::from("JetBrains Mono");
    ui.general.open_files_with = String::from("com.example.editor");
    ui.models.new_chat = String::from("gone-byok/old");
    ui.keybinds = BTreeMap::from([
        (String::from("theme.toggle"), String::from("mod+shift+t")),
        (String::from("terminal.toggle"), String::from("mod+j")),
    ]);
    ui
}

/// [`settings`] with every field changed: each bool flipped, each text and number different. An
/// edit that writes a sibling field shows up against one of the two.
fn inverted() -> CodePuppySettings {
    let mut ui = settings();
    for toggle in GeneralToggle::ALL {
        let on = toggle.get(&ui.general);
        assert!(FeatureAction::SetGeneral(toggle, !on).edit_ui(&mut ui));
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

fn props(section: SettingsSectionTab) -> ViewProps {
    let ui = settings();
    let shortcuts = ShortcutReport::new(&ui.keybinds, KeyPlatform::Mac);
    ViewProps {
        section,
        health: DocumentHealth::Healthy,
        settings: Some(ui),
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
        clearing: false,
        needs_credit: true,
        revision: Some(String::from("rev 1a2b3c4d")),
        last_error: None,
        unsaved_scheme: None,
        new_chat_options: vec![ModelOption {
            reference: String::from("deepseek-byok/deepseek-chat"),
            name: String::from("deepseek-chat"),
            unavailable: None,
        }],
        sound_options: vec![String::from("staplebops-01"), String::from("staplebops-02"), String::from("nope-03")],
        shortcuts,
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

/// The fields a document action may change (one, except the font reset that clears the font
/// group), or `None` for an action that does not edit the `ui` section.
fn expected_field(action: &FeatureAction) -> Option<Vec<&'static str>> {
    use FeatureAction as A;
    let field = match action {
        A::SetGeneral(toggle, _) => match toggle {
            GeneralToggle::AutoSave => "general.auto_save",
            GeneralToggle::ReleaseNotes => "general.release_notes",
            GeneralToggle::ShowFileTree => "general.show_file_tree",
            GeneralToggle::ShowNavigation => "general.show_navigation",
            GeneralToggle::ShowSearch => "general.show_search",
            GeneralToggle::ShowStatus => "general.show_status",
            GeneralToggle::ShowTerminal => "general.show_terminal",
            GeneralToggle::ShowReasoningSummaries => "general.show_reasoning_summaries",
            GeneralToggle::ShellToolPartsExpanded => "general.shell_tool_parts_expanded",
            GeneralToggle::EditToolPartsExpanded => "general.edit_tool_parts_expanded",
            GeneralToggle::ShowSessionProgressBar => "general.show_session_progress_bar",
            GeneralToggle::ShowCustomAgents => "general.show_custom_agents",
            GeneralToggle::ShouldDisplayTabsToast => "general.should_display_tabs_toast",
        },
        A::SetFollowup(_) => "general.followup",
        A::SetTitlebar(_) => "general.mobile_titlebar_position",
        A::SetOpenFilesWith(_) => "general.open_files_with",
        A::SetFontSize(_) => "appearance.font_size",
        A::SetFont(FontSlot::Sans, _) => "appearance.sans",
        A::SetFont(FontSlot::Mono, _) => "appearance.mono",
        A::ResetFonts => return Some(vec!["appearance.mono", "appearance.sans", "appearance.terminal"]),
        A::SetFont(FontSlot::Terminal, _) => "appearance.terminal",
        A::SetTheme(_) => "appearance.color_scheme",
        A::ResetKeybinds => "keybinds",
        A::SetMemoryInject(_) => "memory.inject",
        A::SetMemoryMaxItems(_) => "memory.max_items",
        A::SetNewChatModel(_) => "models.new_chat",
        A::SetNotification(AlertKind::Agent, _) => "notifications.agent",
        A::SetNotification(AlertKind::Permissions, _) => "notifications.permissions",
        A::SetNotification(AlertKind::Errors, _) => "notifications.errors",
        A::SetSoundEnabled(AlertKind::Agent, _) => "sounds.agent_enabled",
        A::SetSoundEnabled(AlertKind::Permissions, _) => "sounds.permissions_enabled",
        A::SetSoundEnabled(AlertKind::Errors, _) => "sounds.errors_enabled",
        A::SetSound(AlertKind::Agent, _) => "sounds.agent",
        A::SetSound(AlertKind::Permissions, _) => "sounds.permissions",
        A::SetSound(AlertKind::Errors, _) => "sounds.errors",
        A::ApplyText(fields) => {
            let mut changed: Vec<&'static str> = fields
                .iter()
                .filter_map(|(field, _)| match field {
                    SettingsTextField::OpenFilesWith => Some("general.open_files_with"),
                    SettingsTextField::FontSize => Some("appearance.font_size"),
                    SettingsTextField::Font(FontSlot::Sans) => Some("appearance.sans"),
                    SettingsTextField::Font(FontSlot::Mono) => Some("appearance.mono"),
                    SettingsTextField::Font(FontSlot::Terminal) => Some("appearance.terminal"),
                    SettingsTextField::Endpoint(_) | SettingsTextField::Memory | SettingsTextField::Capability => None,
                })
                .collect();
            changed.sort_unstable();
            return (!changed.is_empty()).then_some(changed);
        }
        A::SelectSection(_)
        | A::SaveMemory(_)
        | A::ReloadMemory
        | A::ConfirmMemoryCandidate(_)
        | A::DismissMemoryCandidate(_)
        | A::SetEndpoint(..)
        | A::ResetEndpoints
        | A::SaveCapability(_)
        | A::OpenCapabilityFile
        | A::RevokeRule(_)
        | A::OpenAccount
        | A::ClearCredentials
        | A::ClearData
        | A::Repair => return None,
    };
    Some(vec![field])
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

#[test]
fn the_default_model_that_cannot_be_used_says_why_and_stays_choosable() {
    use codepuppy_contracts::models::SelectedInvalidReason as Reason;

    let badge = |unavailable| {
        let mut props = props_for(SettingsSectionTab::Models);
        props.new_chat_options[0].unavailable = unavailable;
        props.settings.as_mut().unwrap().models.new_chat = props.new_chat_options[0].reference.clone();
        assert!(intent_action(&props, UiIntent::Choose { listbox: NEW_CHAT_KEY, index: 1 }).is_some());
        match view(&props).find(NEW_CHAT_UNAVAILABLE_KEY) {
            Some(Node::Badge { label: ChoiceLabel::Message(message), .. }) => Some(*message),
            _ => None,
        }
    };
    assert_eq!(badge(None), None);
    for reason in [Reason::NeedsLogin, Reason::NeedsCredit, Reason::ProviderGone] {
        assert_eq!(badge(Some(reason)), Some(Message::selected_invalid(reason).key()));
    }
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

const INTERACTIVE: [&str; 6] = ["button", "switch", "tab", "option", "textbox", "radio"];

#[test]
fn every_section_validates_resolves_and_renders_accessibly() {
    for tab in SettingsSectionTab::ALL {
        let tree = view(&props(tab));
        assert_eq!(tree.validate(), Ok(()), "{tab:?}");
        for locale in Locale::ALL {
            assert_eq!(I18nCatalog::new(locale).missing_keys(&tree), Vec::<&str>::new(), "{tab:?} {locale:?}");
        }
        let section = tree.find(tab.section_key()).unwrap_or_else(|| panic!("{tab:?} has no section"));
        assert!(!section.children().is_empty(), "{tab:?} shows nothing");
        let rt = runtime(tree, Locale::ZhCn);
        let rendered = element(&rt, tab.section_key());
        assert_eq!(
            (rendered.role, rendered.label.as_deref()),
            ("group", Some(I18nCatalog::new(Locale::ZhCn).text(tab.message())))
        );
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
        assert!(controls > 0, "{tab:?} has nothing to operate");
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
                    Some(fields) => {
                        assert!(edited, "{action:?} edits nothing");
                        let changed = changed_fields(&before, &after);
                        // Writing the value a field already has changes nothing; anything else
                        // changes only the named fields.
                        assert!(changed.iter().all(|field| fields.contains(field)), "{action:?} changed {changed:?}");
                        if let Some(field) = fields.first() {
                            seen_groups.insert(field.split('.').next().unwrap_or(field).to_owned());
                        }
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
        ["appearance", "general", "keybinds", "memory", "models", "notifications", "sounds"],
        "every preference group but the permissions, which each chat has of its own (U-27), has a control"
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
    assert_eq!(choose(&props, "settings/titlebar", 1), Some(FeatureAction::SetTitlebar(TitlebarPosition::Bottom)));
    assert_eq!(
        intent_action(&props, UiIntent::Command("settings.open-files-with.reset")),
        Some(FeatureAction::SetOpenFilesWith(String::new()))
    );
    let appearance = props_for(SettingsSectionTab::Appearance);
    for (command, size) in [("settings.font-size.decrease", 13), ("settings.font-size.increase", 15)] {
        assert_eq!(intent_action(&appearance, UiIntent::Command(command)), Some(FeatureAction::SetFontSize(size)));
    }
    assert_eq!(choose(&appearance, "settings/theme", 2), Some(FeatureAction::SetTheme(ThemeChoice::Dark)));
    assert_eq!(intent_action(&appearance, UiIntent::Command("settings.fonts.reset")), Some(FeatureAction::ResetFonts));
    let models = props_for(SettingsSectionTab::Models);
    assert_eq!(choose(&models, "settings/new-chat", 0), Some(FeatureAction::SetNewChatModel(String::new())));
    assert_eq!(
        choose(&models, "settings/new-chat", 1),
        Some(FeatureAction::SetNewChatModel(String::from("deepseek-byok/deepseek-chat")))
    );
    assert_eq!(choose(&models, "settings/new-chat", 2), None, "an unlisted committed model cannot be chosen again");
    let sounds = props_for(SettingsSectionTab::Sounds);
    assert_eq!(
        choose(&sounds, "settings/sound-errors", 1),
        Some(FeatureAction::SetSound(AlertKind::Errors, String::from("staplebops-02")))
    );
    assert_eq!(
        intent_action(&sounds, UiIntent::Command("settings.sound.errors-enabled")),
        Some(FeatureAction::SetSoundEnabled(AlertKind::Errors, false))
    );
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
    let mut props = props(SettingsSectionTab::Sounds);
    props.settings.as_mut().unwrap().sounds.agent_enabled = false;
    props.settings.as_mut().unwrap().sounds.agent = String::from("retired-sound");
    let tree = view(&props);
    let Some(Node::Listbox { choices, .. }) = tree.find("settings/sound-agent") else { panic!("no agent sound list") };
    assert_eq!(choices.len(), 4, "a committed sound outside the offer stays visible");
    assert!(choices.iter().all(|choice| !choice.enabled));
    assert!(choices[3].selected && choices[3].label == ChoiceLabel::Text(String::from("retired-sound")));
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
fn every_font_size_from_eight_to_seventy_two_can_be_stepped_to_and_typed() {
    let mut props = props(SettingsSectionTab::Appearance);
    let step = |props: &ViewProps, command| intent_action(props, UiIntent::Command(command));
    let enabled = |props: &ViewProps, key| match view(props).find(key) {
        Some(Node::Button { enabled, .. }) => *enabled,
        other => panic!("{key}: {other:?}"),
    };
    let shown = |props: &ViewProps| match view(props).find("settings/font-size") {
        Some(Node::TextInput { value, editable: true, .. }) => value.clone(),
        other => panic!("no font size field: {other:?}"),
    };

    // Up from the smallest size to the largest and back, one press at a time.
    props.settings.as_mut().unwrap().appearance.font_size = 8;
    assert!(!enabled(&props, "settings/font-size-decrease"));
    assert_eq!(step(&props, "settings.font-size.decrease"), None);
    for size in 9..=72 {
        let action = step(&props, "settings.font-size.increase").unwrap();
        assert_eq!(action, FeatureAction::SetFontSize(size));
        props = landed(&props, &action);
        assert_eq!(shown(&props), size.to_string());
    }
    assert!(!enabled(&props, "settings/font-size-increase"));
    assert_eq!(step(&props, "settings.font-size.increase"), None);
    for size in (8..=71).rev() {
        let action = step(&props, "settings.font-size.decrease").unwrap();
        assert_eq!(action, FeatureAction::SetFontSize(size));
        props = landed(&props, &action);
    }

    // Typed, with Return and with the section's button.
    for size in 8..=72_u32 {
        let action = SettingsTextField::FontSize.apply(size.to_string()).unwrap();
        assert_eq!(landed(&props, &action).settings.unwrap().appearance.font_size, size);
    }
    props.text_drafts.insert(SettingsTextField::FontSize, String::from("17"));
    let action = step(&props, "settings.fonts.apply").unwrap();
    assert_eq!(landed(&props, &action).settings.unwrap().appearance.font_size, 17);

    // A step goes on from the size shown; from the committed one when no size is typed.
    assert_eq!(step(&props, "settings.font-size.increase"), Some(FeatureAction::SetFontSize(18)));
    for text in ["", "7", "73", "abc"] {
        props.text_drafts.insert(SettingsTextField::FontSize, String::from(text));
        assert_eq!(shown(&props), text);
        assert_eq!(step(&props, "settings.font-size.increase"), Some(FeatureAction::SetFontSize(9)), "{text:?}");
        let mut ui = props.settings.clone().unwrap();
        let typed = SettingsTextField::FontSize.apply(String::from(text)).unwrap();
        assert!(!typed.edit_ui(&mut ui), "{text:?} is no font size");
        assert_eq!(Some(ui), props.settings);
    }
}

#[test]
fn every_memory_limit_from_one_to_forty_can_be_chosen() {
    let mut props = props(SettingsSectionTab::Memory);
    props.settings.as_mut().unwrap().memory.max_items = 0;
    let tree = view(&props);
    let Some(Node::Listbox { choices, .. }) = tree.find("settings/memory-max-items") else { panic!("no limit list") };
    assert_eq!(choices.len(), 41, "all forty limits and the out-of-range committed one");
    assert!(choices[0].selected && !choices[0].enabled, "an out-of-range committed limit is shown but not offered");
    let choose = |index| intent_action(&props, UiIntent::Choose { listbox: "settings/memory-max-items", index });
    assert_eq!(choose(0), None);
    for limit in 1..=40u32 {
        let index = usize::try_from(limit).unwrap();
        assert_eq!(choose(index), Some(FeatureAction::SetMemoryMaxItems(limit)), "limit {limit}");
        assert_eq!(choices[index].label, ChoiceLabel::Text(limit.to_string()));
    }
    props.settings.as_mut().unwrap().memory.max_items = 7;
    let Some(Node::Listbox { choices, .. }) = view(&props).find("settings/memory-max-items").cloned() else {
        panic!("no limit list")
    };
    assert_eq!(choices.len(), 40);
    assert!(choices[6].selected && choices[6].enabled, "a committed 7 is one of the offered limits");
    let mut ui = CodePuppySettings::default();
    assert!(!FeatureAction::SetMemoryMaxItems(41).edit_ui(&mut ui));
    assert!(!FeatureAction::SetMemoryMaxItems(0).edit_ui(&mut ui));
    assert_eq!(ui, CodePuppySettings::default());
    assert!(FeatureAction::SetMemoryMaxItems(40).edit_ui(&mut ui));
    assert_eq!(ui.memory.max_items, 40);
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
    assert!(matches!(tree.find("settings/memory-save"), Some(Node::Button { enabled: false, .. })));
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

#[test]
fn shortcuts_show_every_chord_with_diagnostics_and_reset_only_this_pages_overrides() {
    let mut props = props(SettingsSectionTab::Keybinds);
    let tree = view(&props);
    let Some(Node::VirtualList { items, total_count, .. }) = tree.find("settings/keybinds") else { panic!("no list") };
    assert_eq!((items.len(), *total_count), (codepuppy_ui::Command::ALL.len(), codepuppy_ui::Command::ALL.len()));
    assert!(matches!(
        tree.find("settings/keybind-repair"),
        Some(Node::TextInput { value, editable: false, placeholder_message: "settings.keybinds.unbound", .. }) if value.is_empty()
    ));
    assert!(matches!(tree.find("settings/keybinds-valid"), Some(Node::Notice { .. })));
    assert!(matches!(tree.find("settings/keybinds-reset"), Some(Node::Button { enabled: true, .. })));
    let rt = runtime(tree, Locale::ZhCn);
    let theme_row = element(&rt, "settings/keybind-theme");
    assert_eq!((theme_row.role, theme_row.label.as_deref()), ("textbox", Some("切换浅色与深色")));
    let action = intent_action(&props, UiIntent::Command("settings.keybinds.reset")).unwrap();
    let mut ui = props.settings.clone().unwrap();
    assert!(action.edit_ui(&mut ui));
    assert_eq!(
        ui.keybinds,
        BTreeMap::from([(String::from("terminal.toggle"), String::from("mod+j"))]),
        "overrides of other surfaces are kept"
    );
    // Broken and clashing overrides are both reported.
    let keybinds = BTreeMap::from([
        (String::from("theme.toggle"), String::from("mod+shift+")),
        (String::from("account.sign-in"), String::from("mod+1")),
    ]);
    props.shortcuts = ShortcutReport::new(&keybinds, KeyPlatform::Mac);
    let tree = view(&props);
    assert!(matches!(tree.find("settings/keybinds-invalid"), Some(Node::Alert { .. })));
    assert!(matches!(tree.find("settings/keybinds-conflict"), Some(Node::Alert { .. })));
    assert!(tree.find("settings/keybinds-valid").is_none());
    props.shortcuts = ShortcutReport::new(&BTreeMap::new(), KeyPlatform::Mac);
    assert!(matches!(view(&props).find("settings/keybinds-reset"), Some(Node::Button { enabled: false, .. })));
    assert_eq!(intent_action(&props, UiIntent::Command("settings.keybinds.reset")), None);
}

#[test]
fn endpoints_show_manual_overrides_and_edit_only_the_named_one() {
    let mut props = props(SettingsSectionTab::Endpoints);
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

#[test]
fn an_unreadable_document_keeps_tabs_theme_memory_and_repair() {
    for health in [DocumentHealth::UiInvalid, DocumentHealth::Corrupt] {
        let mut props = props(SettingsSectionTab::General);
        props.health = health;
        props.settings = None;
        props.endpoints = None;
        props.last_error = Some(Message::SettingsErrorWriteFailed);
        let tree = view(&props);
        assert_eq!(tree.validate(), Ok(()));
        assert!(tree.find("settings/auto-save").is_none());
        assert!(matches!(tree.find("settings/health"), Some(Node::Alert { .. })));
        assert!(matches!(tree.find("settings/repair"), Some(Node::Button { enabled: true, .. })));
        assert_eq!(intent_action(&props, UiIntent::Command("settings.repair")), Some(FeatureAction::Repair));
        let Node::Column { children, .. } = &tree else { panic!("{tree:?}") };
        let place = |key| children.iter().position(|child| child.key() == key);
        assert_eq!(place("settings/repair"), place("settings/health").map(|reason| reason + 1), "{health:?}");
        assert!(matches!(
            tree.find("settings/error"),
            Some(Node::Alert { message: "settings.error.write-failed", .. })
        ));
        for id in
            ["settings.auto-save", "settings.memory.inject", "settings.keybinds.reset", "settings.endpoints.reset"]
        {
            assert_eq!(intent_action(&props, UiIntent::Command(id)), None, "{health:?} {id}");
        }
        // The clears and the capability document do not depend on the preferences.
        assert!(matches!(tree.find("settings/clear-data"), Some(Node::Button { enabled: true, .. })));
        assert_eq!(intent_action(&props, UiIntent::Command("settings.clear.data")), Some(FeatureAction::ClearData));
        // The scheme can be picked, and says beside itself that it is not saved.
        props.section = SettingsSectionTab::Appearance;
        assert!(view(&props).find("settings/theme-unsaved").is_none());
        props.unsaved_scheme = Some(ThemeChoice::Dark);
        let tree = view(&props);
        assert_eq!(tree.validate(), Ok(()));
        assert!(matches!(tree.find("settings/theme-unsaved"), Some(Node::Badge { .. })));
        assert!(matches!(tree.find("settings/theme-repair"), Some(Node::Button { enabled: true, .. })));
        assert!(matches!(tree.find("settings/theme"), Some(Node::Listbox { choices, .. }) if choices[2].selected));
        props.section = SettingsSectionTab::Permissions;
        let tree = view(&props);
        assert!(tree.find(SAVED_RULES).is_some(), "what was allowed can be taken back all the same");
        assert!(tree.find("settings/capability-text").is_some());
        props.section = SettingsSectionTab::Appearance;
        let tree = view(&props);
        assert!(tree.find("settings/theme").is_some(), "the window theme stays available");
        assert!(tree.find("settings/font-size").is_none());
        props.section = SettingsSectionTab::Memory;
        assert!(view(&props).find("settings/memory-text").is_some(), "memory has its own source");
        assert_eq!(
            intent_action(&props, UiIntent::Choose { listbox: "settings/tabs", index: 3 }),
            Some(FeatureAction::SelectSection(SettingsSectionTab::Permissions))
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
    let mut props = props(SettingsSectionTab::Appearance);
    assert!(matches!(view(&props).find("settings/fonts-apply"), Some(Node::Button { enabled: false, .. })));
    assert_eq!(intent_action(&props, UiIntent::Command("settings.fonts.apply")), None);
    props.text_drafts.insert(SettingsTextField::Font(FontSlot::Sans), String::from("Inter"));
    // A draft equal to the committed value is nothing to apply.
    props.text_drafts.insert(SettingsTextField::Font(FontSlot::Mono), String::from("JetBrains Mono"));
    let tree = view(&props);
    assert!(
        matches!(tree.find("settings/font-sans"), Some(Node::TextInput { value, editable: true, .. }) if value == "Inter")
    );
    assert!(matches!(tree.find("settings/fonts-apply"), Some(Node::Button { enabled: true, .. })));
    let action = intent_action(&props, UiIntent::Command("settings.fonts.apply")).unwrap();
    assert_eq!(
        action,
        FeatureAction::ApplyText(vec![(SettingsTextField::Font(FontSlot::Sans), String::from("Inter"))])
    );
    let mut ui = props.settings.clone().unwrap();
    assert!(action.edit_ui(&mut ui));
    assert_eq!(changed_fields(props.settings.as_ref().unwrap(), &ui), ["appearance.sans"]);
    assert!(!action.edit_endpoints(&mut EndpointOverridesV1::default()));

    // The input method's open composition shows in the focused field and is not part of it.
    props.composing = Some((SettingsTextField::Font(FontSlot::Sans), String::from("zi ti")));
    let tree = view(&props);
    assert!(matches!(
        tree.find("settings/font-sans"),
        Some(Node::Textbox { value, preedit: Some(preedit), .. }) if value == "Inter" && preedit == "zi ti"
    ));
    assert_eq!(
        intent_action(&props, UiIntent::Command("settings.fonts.apply")),
        Some(action),
        "the composition is not applied"
    );

    let mut props = props_for(SettingsSectionTab::Endpoints);
    props.text_drafts.insert(SettingsTextField::Endpoint(EndpointKind::Cloud), String::from(" https://c.test "));
    props
        .text_drafts
        .insert(SettingsTextField::Endpoint(EndpointKind::Platform), String::from("https://relay.example.test "));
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
    assert_eq!(SettingsTextField::from_key("settings/keybind-theme"), None, "a shortcut row is read-only");
    assert_eq!(SettingsTextField::Memory.apply(String::from("x")), None, "the memory text is saved, not applied");
}

#[test]
fn each_clear_has_its_own_button_and_none_starts_while_one_runs() {
    let mut props = props(SettingsSectionTab::General);
    for (key, command, action) in [
        ("settings/clear-credentials", "settings.clear.credentials", FeatureAction::ClearCredentials),
        ("settings/clear-data", "settings.clear.data", FeatureAction::ClearData),
    ] {
        props.clearing = false;
        let Some(Node::Button { command: raised, enabled: true, .. }) = view(&props).find(key).cloned() else {
            panic!("{key} is no enabled button")
        };
        assert_eq!((raised, intent_action(&props, UiIntent::Command(raised))), (command, Some(action)));
        props.clearing = true;
        assert!(matches!(view(&props).find(key), Some(Node::Button { enabled: false, .. })), "{key}");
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
fn a_model_without_credit_is_explained_and_leads_to_the_code_puppy_account() {
    let mut props = props(SettingsSectionTab::Models);
    // The reason and the way out do not depend on the preferences being readable.
    for settings in [props.settings.clone(), None] {
        props.settings = settings;
        let tree = view(&props);
        let Some(Node::Alert { message, .. }) = tree.find("settings/models-needs-credit") else { panic!("no reason") };
        assert!(I18nCatalog::new(Locale::ZhCn).text_or_key(message).contains("Code Puppy 账户"));
        let Some(Node::Button { command, enabled: true, .. }) = tree.find("settings/models-open-account") else {
            panic!("no way to the account")
        };
        assert_eq!(intent_action(&props, UiIntent::Command(command)), Some(FeatureAction::OpenAccount));
    }
    props.needs_credit = false;
    assert!(view(&props).find("settings/models-needs-credit").is_none());
    assert_eq!(intent_action(&props, UiIntent::Command("account.open")), None);
}

#[test]
fn the_capability_document_saves_only_a_changed_text_and_says_what_is_wrong_with_the_stored_one() {
    use CapabilityDocumentStatus as Status;
    let mut props = props(SettingsSectionTab::Permissions);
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
        assert!(
            matches!(tree.find("settings/capability-save"), Some(Node::Button { enabled, .. }) if *enabled == saves)
        );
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
        assert!(focused.iter().any(|key| own.contains(key)), "{tab:?} has no control Tab reaches: {focused:?}");
    }
}

/// What a chat may do without asking is its own tier; the switch that approved everything is gone (U-27).
#[test]
fn the_permissions_section_has_no_switch_that_approves_everything() {
    let mut props = props(SettingsSectionTab::Permissions);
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
    let mut props = props(SettingsSectionTab::Permissions);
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
    let mut props = props(SettingsSectionTab::Permissions);
    assert!(
        matches!(view(&props).find(NO_OS_SANDBOX), Some(Node::Notice { message, .. }) if *message == Message::PermissionNoOsSandbox.key())
    );
    props.os_sandbox = true;
    assert!(view(&props).find(NO_OS_SANDBOX).is_none());
}
