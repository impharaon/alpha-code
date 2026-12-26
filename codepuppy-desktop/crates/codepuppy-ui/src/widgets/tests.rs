//! Headless `rune::Runtime` tests: real frames, keyed lookups, pointer presses and keyboard
//! input against the CodePuppy controls, in both colour modes at 2× scale.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use codepuppy_contracts::session::PromptDelivery;
use rune::rune_a11y::Role as A11yRole;
use rune::{Cx, El, ElementInfo, Env, Key, KeyEvent, KeyPlatform, Mods, Runtime, col};

use super::*;
use crate::commands::{Command, CommandRegistry};
use crate::frame::{
    BODY_KEY, FRAME_KEY, FrameIntent, ModeButton, NAV_KEY, PageRoom, PageSlot, SURFACE_KEY, WindowFrame, window_frame,
};
use crate::i18n::{I18nCatalog, Locale, Message};
use crate::icons::IconName;
use crate::render::{RenderContext, UiIntent, render_node};
use crate::theme::{DesktopTheme, Palette, ThemeChoice, Tone};
use crate::{Choice, Node};

const VIEWPORT: (f32, f32) = (720.0, 560.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Surface {
    Conversation,
    Models,
    Settings,
}

impl Surface {
    const fn key(self) -> &'static str {
        match self {
            Self::Conversation => "nav/conversation",
            Self::Models => "nav/models",
            Self::Settings => "nav/settings",
        }
    }

    fn from_key(key: &str) -> Option<Surface> {
        [Self::Conversation, Self::Models, Self::Settings].into_iter().find(|surface| surface.key() == key)
    }
}

struct Shell {
    choice: ThemeChoice,
    system_dark: bool,
    font_size: u32,
    locale: Locale,
    surface: Surface,
    auto_save: bool,
    followup: PromptDelivery,
    draft: String,
    send_presses: u32,
    commands: Vec<Command>,
    intents: Vec<UiIntent>,
    registry: CommandRegistry,
    node: Option<Node>,
}

impl Shell {
    fn new() -> Shell {
        Shell {
            choice: ThemeChoice::System,
            system_dark: false,
            font_size: 14,
            locale: Locale::ZhCn,
            surface: Surface::Conversation,
            auto_save: false,
            followup: PromptDelivery::Queue,
            draft: String::from("你好，世界！这是一段中文草稿：模型选好后再发送。"),
            send_presses: 0,
            commands: Vec::new(),
            intents: Vec::new(),
            registry: CommandRegistry::with_defaults(),
            node: None,
        }
    }

    fn run(&mut self, command: Command) {
        self.commands.push(command);
        match command {
            Command::SurfaceConversation => self.surface = Surface::Conversation,
            Command::SurfaceModels => self.surface = Surface::Models,
            Command::SurfaceSettings => self.surface = Surface::Settings,
            Command::ThemeToggle => self.choice = self.choice.toggled(self.system_dark),
            _ => {}
        }
    }
}

fn shell_view(shell: &Shell, cx: &mut Cx<Shell>) -> El {
    let theme = DesktopTheme::for_env(shell.choice, cx.env(), shell.font_size);
    let catalog = I18nCatalog::new(shell.locale);
    let modes = [
        (Surface::Conversation, IconName::Message, Message::NavConversation),
        (Surface::Models, IconName::Cpu, Message::NavModels),
        (Surface::Settings, IconName::Settings, Message::NavSettings),
    ]
    .map(|(surface, icon, label)| ModeButton {
        key: surface.key(),
        icon,
        label: catalog.text(label),
        shortcut: None,
        attention: None,
        is_selected: shell.surface == surface,
        is_last: false,
    });
    let followup_pill = |delivery: PromptDelivery, key: &'static str| {
        choice_pill(
            key,
            catalog.text(Message::followup(delivery)),
            shell.followup == delivery,
            &theme,
            move |s: &mut Shell| {
                s.followup = delivery;
            },
        )
    };
    let status = info_banner(
        "conversation/reconciling",
        BannerRole::Status,
        catalog.text(Message::ConversationReconciling),
        catalog.text(Message::ModelsPreflightNotReady),
        Tone::Warning,
        &theme,
    );
    let body = col()
        .gap(theme.space(3))
        .child(status)
        .child(switch_control(
            "settings/auto-save",
            catalog.text(Message::SettingsReleaseNotes),
            shell.auto_save,
            &theme,
            |s: &mut Shell| s.auto_save = !s.auto_save,
        ))
        .child(followup_pill(PromptDelivery::Queue, "settings/followup-queue"))
        .child(followup_pill(PromptDelivery::Steer, "settings/followup-steer"))
        .child(action_button(
            "settings/theme-toggle",
            catalog.text(Message::CommandThemeToggle),
            true,
            false,
            &theme,
            |s: &mut Shell| s.run(Command::ThemeToggle),
        ))
        .child(text_preview_box(
            "conversation/draft",
            catalog.text(Message::ConversationComposerLabel),
            &shell.draft,
            catalog.text(Message::ConversationComposerPlaceholder),
            &theme,
        ))
        .child(action_button(
            "conversation/send",
            catalog.text(Message::ConversationSend),
            false,
            true,
            &theme,
            |s: &mut Shell| {
                s.send_presses += 1;
            },
        ));
    let frame = WindowFrame {
        modes_label: catalog.text(Message::NavLabel),
        modes: &modes,
        account: Some(action_button("app/account", "u", true, false, &theme, |_: &mut Shell| {})),
        controls_end: 0.0,
        title_within: None,
        title: "",
        title_status: None,
        is_narrow: false,
        tools: None,
        rail_toggle: None,
        sidebar: None,
        page: PageSlot { key: shell.surface.key(), body, is_subtle: false, room: PageRoom::Column },
        rail: None,
        notice: None,
        over: Vec::new(),
    };
    window_frame(frame, &theme, |s: &mut Shell, intent| {
        if let FrameIntent::Pressed(key) = intent
            && let Some(surface) = Surface::from_key(key)
        {
            s.surface = surface;
        }
    })
    .on_key(|s: &mut Shell, event: &KeyEvent, _tx| match s.registry.lookup(event, KeyPlatform::current()) {
        Some(command) => {
            s.run(command);
            true
        }
        None => false,
    })
}

fn runtime(mut shell: Shell, system_dark: bool) -> Runtime<Shell> {
    shell.system_dark = system_dark;
    let mut rt = Runtime::new(shell, shell_view, VIEWPORT, Env::new(system_dark, 2.0));
    rt.frame(0.0);
    rt
}

fn element(rt: &Runtime<Shell>, key: &str) -> ElementInfo {
    rt.elements()
        .into_iter()
        .find(|info| info.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no element {key}"))
}

fn press_at(rt: &mut Runtime<Shell>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} not drawn"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    // Fills animate between states; land them before reading painted colours.
    rt.settle_all();
    rt.frame(0.0);
}

const INTERACTIVE: [&str; 6] = ["button", "switch", "radio", "tab", "option", "textbox"];

/// Every interactive control is keyed `domain/control`, labelled and keyboard-focusable.
fn assert_accessible(rt: &Runtime<Shell>) -> Vec<String> {
    let mut keys = Vec::new();
    for info in rt.elements().into_iter().filter(|info| INTERACTIVE.contains(&info.role)) {
        let key = info.key.clone().unwrap_or_else(|| panic!("unkeyed {} {:?}", info.role, info.label));
        assert!(codepuppy_contracts::entities::A11yNodeKey::new(key.as_str()).is_ok(), "{key}");
        assert!(info.label.as_deref().is_some_and(|label| !label.trim().is_empty()), "{key} unlabelled");
        assert!(info.focusable || info.disabled, "{key} not focusable");
        keys.push(key);
    }
    keys
}

#[test]
fn switch_toggles_from_a_pointer_press_and_paints_its_state() {
    let mut rt = runtime(Shell::new(), true);
    let switch = element(&rt, "settings/auto-save");
    assert_eq!((switch.role, switch.label.as_deref(), switch.focusable), ("switch", Some("更新后显示版本说明"), true));
    press_at(&mut rt, "settings/auto-save");
    assert!(rt.state.auto_save);
    let palette = Palette::DARK;
    let elements = rt.elements();
    let index = elements.iter().position(|info| info.key.as_deref() == Some("settings/auto-save")).unwrap();
    let track = elements.iter().find(|info| info.parent == Some(index) && info.role != "text").unwrap();
    assert_eq!(track.fill, palette.primary.color());
    press_at(&mut rt, "settings/auto-save");
    assert!(!rt.state.auto_save);
    let elements = rt.elements();
    let track = elements.iter().find(|info| info.parent == Some(index) && info.role != "text").unwrap();
    assert_eq!(track.fill, palette.inset_background.color());
}

#[test]
fn palette_follows_the_system_appearance_and_the_theme_toggle() {
    let dark = runtime(Shell::new(), true);
    assert_eq!(element(&dark, FRAME_KEY).fill, Palette::DARK.window_background.color());
    assert_eq!(element(&dark, SURFACE_KEY).fill, Palette::DARK.canvas.color());
    let mut light = runtime(Shell::new(), false);
    assert_eq!(element(&light, FRAME_KEY).fill, Palette::LIGHT.window_background.color());
    // The toggle picks the opposite of what the window shows and overrides the system.
    press_at(&mut light, "settings/theme-toggle");
    assert_eq!(light.state.choice, ThemeChoice::Dark);
    assert_eq!(element(&light, FRAME_KEY).fill, Palette::DARK.window_background.color());
    let mut explicit = Shell::new();
    explicit.choice = ThemeChoice::Light;
    let pinned = runtime(explicit, true);
    assert_eq!(element(&pinned, FRAME_KEY).fill, Palette::LIGHT.window_background.color());
}

#[test]
fn chinese_draft_renders_verbatim_and_empty_drafts_show_the_placeholder() {
    let rt = runtime(Shell::new(), true);
    let draft = element(&rt, "conversation/draft");
    assert_eq!((draft.role, draft.label.as_deref()), ("textbox", Some("输入消息")));
    let shown = element(&rt, &preview_text_key("conversation/draft"));
    assert_eq!(shown.text.as_deref(), Some("你好，世界！这是一段中文草稿：模型选好后再发送。"));
    assert_eq!(shown.text_color, Some(Palette::DARK.text_primary.color()));
    let mut empty = Shell::new();
    empty.draft.clear();
    let rt = runtime(empty, false);
    let shown = element(&rt, &preview_text_key("conversation/draft"));
    assert_eq!(shown.text.as_deref(), Some("问点什么，输入 / 调命令，@ 引用上下文…"));
    assert_eq!(shown.text_color, Some(Palette::LIGHT.text_muted.color()));
}

#[test]
fn choice_pills_form_a_radio_group_and_disabled_buttons_ignore_presses() {
    let mut rt = runtime(Shell::new(), false);
    let steer = element(&rt, "settings/followup-steer");
    assert_eq!((steer.role, steer.label.as_deref()), ("radio", Some("插入")));
    press_at(&mut rt, "settings/followup-steer");
    assert_eq!(rt.state.followup, PromptDelivery::Steer);
    assert_eq!(element(&rt, "settings/followup-steer").fill, Palette::LIGHT.primary.color());
    assert_eq!(element(&rt, "settings/followup-queue").fill, Color::TRANSPARENT);
    let send = element(&rt, "conversation/send");
    assert_eq!((send.role, send.disabled), ("button", true));
    press_at(&mut rt, "conversation/send");
    assert_eq!(rt.state.send_presses, 0);
}

#[test]
fn the_modes_switch_surfaces_and_the_status_banner_is_announced() {
    let mut rt = runtime(Shell::new(), true);
    assert_eq!(element(&rt, NAV_KEY).role, "navigation");
    assert_eq!(element(&rt, BODY_KEY).role, "main");
    let mode = element(&rt, "nav/models");
    assert_eq!((mode.role, mode.label.as_deref()), ("button", Some("模型")));
    press_at(&mut rt, "nav/models");
    assert_eq!(rt.state.surface, Surface::Models);
    press_at(&mut rt, "nav/settings");
    assert_eq!(rt.state.surface, Surface::Settings);
    let banner = element(&rt, "conversation/reconciling");
    assert_eq!(banner.role, "status");
    assert!(banner.label.as_deref().is_some_and(|label| label.contains("不会自动重发")));
    assert_eq!(banner.fill, Palette::DARK.tone(Tone::Warning).surface.color());
}

#[test]
fn keyboard_reaches_every_control_and_shortcuts_run_commands() {
    let mut rt = runtime(Shell::new(), true);
    let keys = assert_accessible(&rt);
    assert!(keys.len() >= 9, "{keys:?}");
    // Tab walks focus through every enabled control.
    let mut reached = std::collections::BTreeSet::new();
    for _ in 0..(keys.len() * 2) {
        rt.key(KeyEvent { key: Key::Tab, mods: Mods::NONE });
        rt.frame(1.0 / 60.0);
        if let Some(focused) = rt.elements().into_iter().find(|info| info.focused) {
            reached.insert(focused.key.unwrap_or_default());
        }
    }
    for key in
        ["nav/conversation", "app/account", "settings/auto-save", "settings/followup-steer", "conversation/draft"]
    {
        assert!(reached.contains(key), "{key} unreachable: {reached:?}");
    }
    // A focused switch toggles from the keyboard.
    while rt.elements().into_iter().find(|info| info.focused).and_then(|info| info.key).as_deref()
        != Some("settings/auto-save")
    {
        rt.key(KeyEvent { key: Key::Tab, mods: Mods::NONE });
        rt.frame(1.0 / 60.0);
    }
    rt.key(KeyEvent { key: Key::Text(String::from(" ")), mods: Mods::NONE });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.auto_save);
    // The primary-modifier shortcut opens settings through the command registry.
    rt.key(KeyEvent { key: Key::Command(','), mods: Mods::CMD });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.surface, Surface::Settings);
    assert_eq!(rt.state.commands.last(), Some(&Command::SurfaceSettings));
    rt.key(KeyEvent { key: Key::Command('1'), mods: Mods::CMD });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.surface, Surface::Conversation);
}

#[test]
fn larger_font_sizes_scale_rendered_text() {
    let mut big = Shell::new();
    big.font_size = 28;
    let small = runtime(Shell::new(), true);
    let big = runtime(big, true);
    let size = |rt: &Runtime<Shell>| {
        element(rt, &preview_text_key("conversation/draft")).text_style.map(|style| style.size).unwrap()
    };
    assert_eq!(size(&small), 14.0);
    assert_eq!(size(&big), 28.0);
}

fn page_view(shell: &Shell, cx: &mut Cx<Shell>) -> El {
    let theme = DesktopTheme::for_env(shell.choice, cx.env(), shell.font_size);
    let catalog = I18nCatalog::new(shell.locale);
    let Some(node) = &shell.node else { return col() };
    col().w_full().h_full().child(render_node(
        node,
        RenderContext { catalog: &catalog, theme: &theme },
        |s: &mut Shell, intent| {
            s.intents.push(intent);
            if let Some(command) = intent.command() {
                s.run(command);
            }
        },
    ))
}

fn settings_page(followup: PromptDelivery, auto_save: bool) -> Node {
    Node::Column {
        key: "settings/root",
        children: vec![
            Node::Heading { key: "settings/title", message: "settings.title" },
            Node::Listbox {
                key: "settings/followup",
                message: "settings.followup.label",
                choices: vec![
                    Choice::message(
                        "settings/followup-queue",
                        "settings.followup.queue",
                        followup == PromptDelivery::Queue,
                        true,
                    ),
                    Choice::message(
                        "settings/followup-steer",
                        "settings.followup.steer",
                        followup == PromptDelivery::Steer,
                        true,
                    ),
                ],
            },
            Node::Listbox {
                key: "models/list",
                message: "models.list.label",
                choices: vec![
                    Choice::text("models/option", "深度求索 Chat", true, true),
                    Choice::text("models/option", "不可用模型", false, false),
                ],
            },
            Node::Switch {
                key: "settings/auto-save",
                message: "settings.release-notes",
                on: auto_save,
                command: "theme.toggle",
            },
            Node::Button {
                key: "models/picker",
                message: "models.picker.open",
                command: "models.picker.toggle",
                enabled: true,
            },
            Node::Button {
                key: "conversation/send",
                message: "conversation.send",
                command: "conversation.send",
                enabled: false,
            },
            Node::Notice { key: "models/preflight", message: "models.preflight.needs-login" },
            Node::Textbox {
                key: "conversation/composer",
                message: "conversation.composer.label",
                value: String::from("帮我重构这个函数"),
                preedit: None,
            },
        ],
    }
}

#[test]
fn feature_trees_render_into_accessible_rune_elements_that_dispatch_intents() {
    let page = settings_page(PromptDelivery::Queue, false);
    assert_eq!(page.validate(), Ok(()));
    assert_eq!(I18nCatalog::new(Locale::ZhCn).missing_keys(&page), Vec::<&str>::new());
    let mut shell = Shell::new();
    shell.node = Some(page);
    let mut rt = Runtime::new(shell, page_view, VIEWPORT, Env::new(false, 2.0));
    rt.frame(0.0);
    assert_accessible(&rt);
    let title = element(&rt, "settings/title");
    assert_eq!((title.role, title.text.as_deref()), ("heading", Some("设置")));
    assert_eq!(element(&rt, "settings/followup").label.as_deref(), Some("回答进行中继续发送"));
    let option = element(&rt, "settings/followup-steer");
    assert_eq!((option.role, option.label.as_deref()), ("option", Some("插入")));
    press_at(&mut rt, "settings/followup-steer");
    assert_eq!(rt.state.intents.last(), Some(&UiIntent::Choose { listbox: "settings/followup", index: 1 }));
    // Shared choice keys are made unique; a disabled choice dispatches nothing.
    assert_eq!(element(&rt, "models/option#0").role, "option");
    let before = rt.state.intents.len();
    press_at(&mut rt, "models/option#1");
    assert_eq!(rt.state.intents.len(), before);
    press_at(&mut rt, "models/picker");
    assert_eq!(rt.state.intents.last(), Some(&UiIntent::Command("models.picker.toggle")));
    assert_eq!(rt.state.commands.last(), Some(&Command::ModelPickerToggle));
    press_at(&mut rt, "conversation/send");
    assert_eq!(rt.state.intents.last(), Some(&UiIntent::Command("models.picker.toggle")));
    press_at(&mut rt, "settings/auto-save");
    assert_eq!(rt.state.commands.last(), Some(&Command::ThemeToggle));
    let notice = element(&rt, "models/preflight");
    assert_eq!((notice.role, notice.label.as_deref()), ("status", Some("登录解锁 Code Puppy 模型")));
    let composer = element(&rt, &preview_text_key("conversation/composer"));
    assert_eq!(composer.text.as_deref(), Some("帮我重构这个函数"));
}

#[test]
fn rendered_trees_follow_the_locale() {
    let mut shell = Shell::new();
    shell.locale = Locale::EnUs;
    shell.node = Some(settings_page(PromptDelivery::Steer, true));
    let mut rt = Runtime::new(shell, page_view, VIEWPORT, Env::new(true, 2.0));
    rt.frame(0.0);
    assert_eq!(element(&rt, "settings/title").text.as_deref(), Some("Settings"));
    assert_eq!(element(&rt, "models/picker").label.as_deref(), Some("Choose model"));
    assert_eq!(element(&rt, "models/preflight").label.as_deref(), Some("Sign in to unlock Code Puppy models"));
}

/// One turn of the runtime after an input: the handlers' change is on screen and at rest.
fn settle<S: 'static>(rt: &mut Runtime<S>) {
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(0.0);
}

fn type_key(rt: &mut Runtime<Shell>, key: Key) {
    rt.key(KeyEvent { key, mods: Mods::NONE });
    settle(rt);
}

fn focused(rt: &Runtime<Shell>) -> Option<String> {
    rt.elements().into_iter().find(|info| info.focused).and_then(|info| info.key)
}

/// Moves focus to `target` with Tab and gives back every stop on the way, `target` included.
fn tab_to(rt: &mut Runtime<Shell>, target: &str) -> Vec<String> {
    let mut stops = Vec::new();
    for _ in 0..64 {
        type_key(rt, Key::Tab);
        stops.extend(focused(rt));
        if stops.last().is_some_and(|stop| stop == target) {
            return stops;
        }
    }
    panic!("{target} is not reachable with Tab: {stops:?}")
}

fn page_runtime(shell: Shell, viewport: (f32, f32)) -> Runtime<Shell> {
    let mut rt = Runtime::new(shell, page_view, viewport, Env::new(false, 2.0));
    rt.frame(0.0);
    rt
}

fn right(info: &ElementInfo) -> f32 {
    info.rect[0] + info.rect[2]
}

fn bottom(info: &ElementInfo) -> f32 {
    info.rect[1] + info.rect[3]
}

/// Whether `inner` lies inside `outer`, to the rounding of a device pixel.
fn lies_in(inner: &ElementInfo, outer: &ElementInfo) -> bool {
    inner.rect[0] >= outer.rect[0] - 0.5
        && inner.rect[1] >= outer.rect[1] - 0.5
        && right(inner) <= right(outer) + 0.5
        && bottom(inner) <= bottom(outer) + 0.5
}

#[test]
fn a_listbox_is_one_tab_stop_whose_options_move_with_arrows_and_are_picked_by_a_press() {
    let choice = |key, label, selected, enabled| Choice::text(key, label, selected, enabled);
    let mut shell = Shell::new();
    shell.node = Some(Node::Column {
        key: "page/root",
        children: vec![
            Node::Listbox {
                key: "models/list",
                message: "models.list.label",
                choices: vec![
                    choice("models/first", "甲", false, true),
                    choice("models/second", "乙", true, true),
                    choice("models/third", "丙", false, false),
                    choice("models/fourth", "丁", false, true),
                ],
            },
            Node::Button {
                key: "models/picker",
                message: "models.picker.open",
                command: "models.picker.toggle",
                enabled: true,
            },
        ],
    });
    let mut rt = page_runtime(shell, VIEWPORT);
    // Tab enters at the chosen option and leaves the whole list with the next press.
    assert_eq!(tab_to(&mut rt, "models/picker"), ["models/second", "models/picker"]);
    tab_to(&mut rt, "models/second");
    type_key(&mut rt, Key::Down);
    assert_eq!(focused(&rt).as_deref(), Some("models/fourth"), "an option that cannot be picked is passed over");
    type_key(&mut rt, Key::Home);
    assert_eq!(focused(&rt).as_deref(), Some("models/first"));
    assert!(rt.state.intents.is_empty(), "moving picks nothing: {:?}", rt.state.intents);
    type_key(&mut rt, Key::Enter);
    type_key(&mut rt, Key::End);
    type_key(&mut rt, Key::Text(String::from(" ")));
    let pick = |index| UiIntent::Choose { listbox: "models/list", index };
    assert_eq!(rt.state.intents, [pick(0), pick(3)]);
}

#[test]
fn a_banner_and_a_field_say_their_text_once_to_a_screen_reader() {
    let rt = runtime(Shell::new(), false);
    let tree = rt.accessibility_tree();
    let said = |words: &str| {
        let holds = |text: Option<&str>| text.is_some_and(|text| text.contains(words));
        // The lines of a text input are how its text is walked; no platform names them as a thing of their own.
        let named = tree.nodes.iter().filter(|(_, node)| node.role() != A11yRole::TextRun);
        named.filter(|(_, node)| holds(node.label()) || holds(node.value())).count()
    };
    let catalog = I18nCatalog::new(Locale::ZhCn);
    assert_eq!(said(catalog.text(Message::ConversationReconciling)), 1, "the banner's title is its name");
    assert_eq!(said(catalog.text(Message::ModelsPreflightNotReady)), 1, "its detail is read as its content");
    assert_eq!(said("这是一段中文草稿"), 1);
    let models = catalog.text(Message::NavModels);
    let named = tree.nodes.iter().filter(|(_, node)| node.label() == Some(models) || node.value() == Some(models));
    assert_eq!(named.count(), 1, "a tab is read by its name alone");
}

/// What an input method composes for a long Chinese sentence before it is committed.
const COMPOSITION: &str = "zhe shi yi duan hen chang de zhong wen shu ru guo cheng, hai mei you xuan ding hou xuan ci";

#[test]
fn a_chinese_composition_shows_inside_the_field_and_leaves_no_trace_when_cancelled() {
    const FIELD: &str = "conversation/composer";
    let field = |value: &str, preedit: Option<&str>| Node::Textbox {
        key: FIELD,
        message: "conversation.composer.label",
        value: value.to_owned(),
        preedit: preedit.map(str::to_owned),
    };
    for choice in [ThemeChoice::Light, ThemeChoice::Dark] {
        let palette = if choice == ThemeChoice::Dark { Palette::DARK } else { Palette::LIGHT };
        for font_size in [8, 14, 24, 72] {
            let case = format!("{choice:?} at {font_size}");
            let mut shell = Shell::new();
            shell.choice = choice;
            shell.font_size = font_size;
            shell.node = Some(field("你好，", None));
            let mut rt = page_runtime(shell, VIEWPORT);
            let accessible_value = |rt: &Runtime<Shell>| {
                let tree = rt.accessibility_tree();
                let node = tree.nodes.iter().map(|(_, node)| node).find(|node| node.author_id() == Some(FIELD));
                node.and_then(|node| node.value().map(str::to_owned))
            };
            let shown = |rt: &Runtime<Shell>| element(rt, &preview_text_key(FIELD)).text;
            let before = element(&rt, FIELD).rect;

            for composition in ["ni", COMPOSITION] {
                rt.state.node = Some(field("你好，", Some(composition)));
                rt.invalidate();
                settle(&mut rt);
                let frame = element(&rt, FIELD);
                let composed = element(&rt, &preedit_text_key(FIELD));
                assert_eq!(composed.text.as_deref(), Some(composition), "{case}");
                assert_eq!(composed.text_color, Some(palette.accent.color()), "{case}");
                assert_eq!(composed.text_style.as_ref().map(|style| style.size), Some(font_size as f32), "{case}");
                assert!(lies_in(&composed, &frame), "{case}: {:?} outside {:?}", composed.rect, frame.rect);
                let caret = element(&rt, &caret_key(FIELD));
                assert!(lies_in(&caret, &frame), "{case}: caret {:?} outside {:?}", caret.rect, frame.rect);
                assert_eq!(shown(&rt).as_deref(), Some("你好，"), "{case}");
                assert_eq!(
                    accessible_value(&rt).as_deref(),
                    Some("你好，"),
                    "{case}: only committed text is the value"
                );
            }

            // Cancelled: the field is what it was. Committed: the text is the value.
            rt.state.node = Some(field("你好，", None));
            rt.invalidate();
            settle(&mut rt);
            assert!(rt.find(&preedit_text_key(FIELD)).is_none(), "{case}");
            assert_eq!(element(&rt, FIELD).rect, before, "{case}");
            rt.state.node = Some(field("你好，世界", None));
            rt.invalidate();
            settle(&mut rt);
            assert_eq!(shown(&rt).as_deref(), Some("你好，世界"), "{case}");
            assert_eq!(accessible_value(&rt).as_deref(), Some("你好，世界"), "{case}");
            assert_eq!(element(&rt, &preview_text_key(FIELD)).text_color, Some(palette.text_primary.color()), "{case}");
        }
    }
}

#[test]
fn a_long_draft_wraps_inside_its_field_with_its_caret() {
    const FIELD: &str = "conversation/composer";
    for font_size in [8, 14, 72] {
        for preedit in [None, Some("ni"), Some(COMPOSITION)] {
            let mut shell = Shell::new();
            shell.font_size = font_size;
            shell.node = Some(Node::Textbox {
                key: FIELD,
                message: "conversation.composer.label",
                value: "帮我重构这个函数，并补上测试；".repeat(12),
                preedit: preedit.map(str::to_owned),
            });
            let rt = page_runtime(shell, VIEWPORT);
            let frame = element(&rt, FIELD);
            assert!(right(&frame) <= VIEWPORT.0 + 0.5, "{font_size}: {:?}", frame.rect);
            let preedit_key = preedit.map(|_| preedit_text_key(FIELD));
            for key in [Some(preview_text_key(FIELD)), preedit_key, Some(caret_key(FIELD))].into_iter().flatten() {
                let part = element(&rt, &key);
                assert!(lies_in(&part, &frame), "{font_size} {preedit:?}: {key} {:?} in {:?}", part.rect, frame.rect);
            }
        }
    }
}

#[test]
fn the_caret_and_the_composition_follow_the_last_letter_of_a_draft_of_several_lines() {
    const FIELD: &str = "conversation/composer";
    let drawn = |value: &str, preedit: Option<&str>| {
        let mut shell = Shell::new();
        shell.node = Some(Node::Textbox {
            key: FIELD,
            message: "conversation.composer.label",
            value: value.to_owned(),
            preedit: preedit.map(str::to_owned),
        });
        let mut rt = page_runtime(shell, VIEWPORT);
        settle(&mut rt);
        rt
    };
    let place = |rt: &Runtime<Shell>, key: String| element(rt, &key).rect;
    let last = "最后补一句下周要做什么。";
    let longer = "把三件事改成一段话，语气平实一点，再说说为什么要这样改，";
    let wide = "帮我重构这个函数，并补上测试；".repeat(5);
    for preedit in [None, Some("ni hao")] {
        // What stands behind the last line when there is no other.
        let alone = drawn(last, preedit);
        let line = place(&alone, preview_text_key(FIELD))[3];
        for before in [format!("{longer}\n"), format!("{longer}\n\n"), String::from("好\n"), format!("{wide}\n")] {
            let rt = drawn(&format!("{before}{last}"), preedit);
            let text = place(&rt, preview_text_key(FIELD));
            for key in [Some(caret_key(FIELD)), preedit.map(|_| preedit_text_key(FIELD))].into_iter().flatten() {
                let (wanted, stands) = (place(&alone, key.clone()), place(&rt, key.clone()));
                assert!((stands[0] - wanted[0]).abs() < 1.0, "{key} after {before:?}: {stands:?}, alone {wanted:?}");
                let above = text[1] + text[3] - line;
                assert!(stands[1] >= above - 0.5, "{key} after {before:?}: {stands:?} is over the last line, {above}");
            }
        }
    }
    // Return begins a line, and the caret stands at its beginning.
    let rt = drawn(&format!("{longer}\n"), None);
    let (text, caret) = (place(&rt, preview_text_key(FIELD)), place(&rt, caret_key(FIELD)));
    assert!((caret[0] - text[0]).abs() < 1.0, "{caret:?} in {text:?}");
    assert!(caret[1] > place(&drawn(longer, None), caret_key(FIELD))[1] + 10.0, "{caret:?}");
}
