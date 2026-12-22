//! Headless `rune::Runtime` tests: real frames, keyed lookups, pointer presses and keyboard
//! input against the CodePuppy controls, in both colour modes at 2× scale.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use codepuppy_contracts::session::PromptDelivery;
use rune::{Cx, El, ElementInfo, Env, Key, KeyEvent, KeyPlatform, Mods, Runtime, col};

use super::*;
use crate::commands::{Command, CommandRegistry};
use crate::i18n::{I18nCatalog, Locale, Message};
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
    let tabs = [
        NavTab {
            key: Surface::Conversation.key(),
            label: catalog.text(Message::NavConversation),
            selected: shell.surface == Surface::Conversation,
        },
        NavTab {
            key: Surface::Models.key(),
            label: catalog.text(Message::NavModels),
            selected: shell.surface == Surface::Models,
        },
        NavTab {
            key: Surface::Settings.key(),
            label: catalog.text(Message::NavSettings),
            selected: shell.surface == Surface::Settings,
        },
    ];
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
    let body = col()
        .gap(theme.space(3))
        .child(switch_control(
            "settings/auto-save",
            catalog.text(Message::SettingsAutoSaveLabel),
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
    let status = info_banner(
        "conversation/reconciling",
        BannerRole::Status,
        catalog.text(Message::ConversationReconciling),
        catalog.text(Message::ModelsPreflightNotReady),
        Tone::Warning,
        &theme,
    );
    app_frame(
        catalog.text(Message::NavSettings),
        &tabs,
        |s: &mut Shell, key| {
            if let Some(surface) = Surface::from_key(key) {
                s.surface = surface;
            }
        },
        body,
        Some(status),
        &theme,
    )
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
    assert_eq!((switch.role, switch.label.as_deref(), switch.focusable), ("switch", Some("自动保存"), true));
    press_at(&mut rt, "settings/auto-save");
    assert!(rt.state.auto_save);
    let palette = Palette::DARK;
    let elements = rt.elements();
    let index = elements.iter().position(|info| info.key.as_deref() == Some("settings/auto-save")).unwrap();
    let track = elements.iter().find(|info| info.parent == Some(index) && info.role != "text").unwrap();
    assert_eq!(track.fill, palette.accent_solid.color());
    press_at(&mut rt, "settings/auto-save");
    assert!(!rt.state.auto_save);
    let elements = rt.elements();
    let track = elements.iter().find(|info| info.parent == Some(index) && info.role != "text").unwrap();
    assert_eq!(track.fill, palette.border_strong.color());
}

#[test]
fn palette_follows_the_system_appearance_and_the_theme_toggle() {
    let dark = runtime(Shell::new(), true);
    assert_eq!(element(&dark, FRAME_KEY).fill, Palette::DARK.window_background.color());
    assert_eq!(element(&dark, BODY_KEY).fill, Palette::DARK.canvas.color());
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
    assert_eq!(element(&rt, "settings/followup-steer").fill, Palette::LIGHT.accent_subtle.color());
    assert_eq!(element(&rt, "settings/followup-queue").fill, Palette::LIGHT.muted_background.color());
    let send = element(&rt, "conversation/send");
    assert_eq!((send.role, send.disabled), ("button", true));
    press_at(&mut rt, "conversation/send");
    assert_eq!(rt.state.send_presses, 0);
}

#[test]
fn navigation_tabs_switch_surfaces_and_the_status_banner_is_announced() {
    let mut rt = runtime(Shell::new(), true);
    assert_eq!(element(&rt, NAV_KEY).role, "tablist");
    assert_eq!(element(&rt, BODY_KEY).role, "tabpanel");
    let tab = element(&rt, "nav/models");
    assert_eq!((tab.role, tab.label.as_deref()), ("tab", Some("模型")));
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
    for key in [
        "nav/conversation",
        "nav/models",
        "nav/settings",
        "settings/auto-save",
        "settings/followup-steer",
        "conversation/draft",
    ] {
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
    rt.key(KeyEvent { key: Key::Command('2'), mods: Mods::CMD });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.surface, Surface::Models);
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
                message: "settings.auto-save.label",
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

#[test]
fn a_page_taller_than_the_window_scrolls_between_the_tabs_and_the_status_strip() {
    const ROWS: usize = 40;
    fn view(selected: &&'static str, _cx: &mut Cx<&'static str>) -> El {
        let theme = DesktopTheme::resolve(ThemeChoice::Light, false, 14);
        let tab = |key| NavTab { key, label: key, selected: *selected == key };
        let rows = (0..ROWS).map(|row| {
            action_button(&format!("page/row-{row}"), "row", true, false, &theme, |_: &mut &'static str| {})
        });
        let body = col().w_full().children(rows.collect::<Vec<_>>());
        let status = text("status").key("page/status");
        app_frame(
            "tabs",
            &[tab("nav/models"), tab("nav/settings")],
            |selected: &mut &'static str, key| *selected = key,
            body,
            Some(status),
            &theme,
        )
    }
    let mut rt = Runtime::new("nav/models", view, VIEWPORT, Env::new(false, 2.0));
    rt.frame(0.0);
    let rect = |rt: &Runtime<&'static str>, key: &str| {
        rt.elements().into_iter().find(|info| info.key.as_deref() == Some(key)).unwrap().rect
    };
    let bottom = |[_, y, _, h]: [f32; 4]| y + h;
    let turn = |rt: &mut Runtime<&'static str>| {
        rt.frame(1.0 / 60.0);
        rt.settle_all();
        rt.frame(0.0);
    };
    let last = format!("page/row-{}", ROWS - 1);
    assert!(bottom(rect(&rt, "page/status")) <= VIEWPORT.1, "the strip stays in the window");
    let page = rect(&rt, BODY_KEY);
    assert!(bottom(rect(&rt, &last)) > VIEWPORT.1, "the page is taller than the window");

    rt.wheel(page[0] + page[2] / 2.0, page[1] + page[3] / 2.0, -10_000.0);
    turn(&mut rt);
    assert!(rect(&rt, &last)[1] >= page[1] && bottom(rect(&rt, &last)) <= bottom(page), "its end can be reached");
    assert_eq!(rect(&rt, BODY_KEY), page);

    // Another page starts at its own top.
    let (x, y) = rt.find("nav/settings").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    turn(&mut rt);
    assert_eq!(rt.state, "nav/settings");
    assert!(rect(&rt, "page/row-0")[1] >= page[1]);
}
