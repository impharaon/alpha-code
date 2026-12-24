//! Headless `rune::Runtime` tests of the composite nodes: layout, WAI-ARIA roles and states read
//! back from the published accessibility tree, keyboard behaviour and dispatched intents.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use codepuppy_contracts::entities::{IdError, RiskClassification};
use codepuppy_contracts::settings::AppearanceSettings;
use rune::rune_a11y::{Node as A11yNode, Role as A11yRole};
use rune::{Cx, El, ElementInfo, Env, Key, KeyEvent, Mods, Runtime, col};

use super::*;
use crate::commands::Command as UiCommand;
use crate::components::{Stack, Text};
use crate::i18n::{I18nCatalog, Locale, Message};
use crate::theme::{DesktopTheme, Palette, ThemeChoice, Tone, risk_tone};
use crate::widgets::preview_text_key;
use crate::{
    ActionListButton, ApprovalEscapeOutcome, Choice, ChoiceLabel, CodeFace, InvalidKey, Node, TabsIntent,
    handle_approval_escape, tabs_key,
};

const VIEWPORT: (f32, f32) = (960.0, 1600.0);
const COMPOSER: &str = "conversation/composer";
const TABS: &str = "workspace/tabs";
const TIMELINE: &str = "conversation/timeline";
const BAR: &str = "approval/bar";

struct Page {
    node: Node,
    locale: Locale,
    font_size: u32,
    intents: Vec<UiIntent>,
    escapes: Vec<ApprovalEscapeOutcome>,
    slots: NativeSlots,
}

impl Page {
    fn new(node: Node) -> Page {
        Page {
            node,
            locale: Locale::ZhCn,
            font_size: 14,
            intents: Vec::new(),
            escapes: Vec::new(),
            slots: NativeSlots::default(),
        }
    }
}

/// Renders the page and wires Escape the way the conversation surface does: through
/// [`handle_approval_escape`], with the composer as the focus-return target.
fn page_view(page: &Page, cx: &mut Cx<Page>) -> El {
    let theme = DesktopTheme::for_env(ThemeChoice::Light, cx.env(), page.font_size);
    let catalog = I18nCatalog::new(page.locale);
    let context = RenderContext { catalog: &catalog, theme: &theme };
    let parts = WindowParts { slots: Some(&page.slots), ..WindowParts::default() };
    col()
        .key("page/root")
        .w_full()
        .h_full()
        .child(render_node_in(&page.node, context, parts, |p: &mut Page, intent| p.intents.push(intent)))
        .on_key(|p: &mut Page, event: &KeyEvent, tx| {
            if event.key != Key::Escape || event.mods != Mods::NONE {
                return false;
            }
            let outcome = handle_approval_escape(tx.focused() == Some(COMPOSER));
            p.escapes.push(outcome);
            if outcome == ApprovalEscapeOutcome::ReturnFocusToComposer {
                tx.focus(COMPOSER, true);
            }
            true
        })
}

fn runtime(page: Page) -> Runtime<Page> {
    let mut rt = Runtime::new(page, page_view, VIEWPORT, Env::new(false, 2.0));
    rt.frame(0.0);
    rt
}

fn element(rt: &Runtime<Page>, key: &str) -> ElementInfo {
    rt.elements()
        .into_iter()
        .find(|info| info.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no element {key}"))
}

fn a11y(rt: &Runtime<Page>, key: &str) -> A11yNode {
    rt.accessibility_tree()
        .nodes
        .into_iter()
        .map(|(_, node)| node)
        .find(|node| node.author_id() == Some(key))
        .unwrap_or_else(|| panic!("{key} is not in the accessibility tree"))
}

fn press_at(rt: &mut Runtime<Page>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} not drawn"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(0.0);
}

fn key(rt: &mut Runtime<Page>, key: Key) {
    rt.key(KeyEvent { key, mods: Mods::NONE });
    rt.frame(1.0 / 60.0);
}

fn focused(rt: &Runtime<Page>) -> Option<String> {
    rt.elements().into_iter().find(|info| info.focused).and_then(|info| info.key)
}

fn tab_to(rt: &mut Runtime<Page>, target: &str) -> Vec<String> {
    let mut visited = Vec::new();
    for _ in 0..64 {
        if focused(rt).as_deref() == Some(target) {
            return visited;
        }
        key(rt, Key::Tab);
        visited.extend(focused(rt));
    }
    panic!("{target} is not reachable with Tab; visited {visited:?}")
}

fn tabs() -> Vec<Choice> {
    vec![
        Choice::message("workspace/tab-files", "workspace.file-tree.label", true, true),
        Choice::message("workspace/tab-diff", "workspace.diff.label", false, true),
        Choice::message("workspace/tab-terminal", "workspace.terminal.tab", false, false),
        Choice::message("workspace/tab-preview", "workspace.preview.label", false, true),
    ]
}

fn timeline_row(position: usize) -> Node {
    // Static keys are needed for nodes; the two mounted rows are distinguished by position.
    let key = if position == 40 { "conversation/turn-a" } else { "conversation/turn-b" };
    Node::Text { key, text: format!("第 {position} 轮回答") }
}

/// A conversation page: workspace tabs, a windowed timeline with a file button, the composer and
/// the approval bar under it.
fn conversation(risk: RiskClassification, allow_always: bool) -> Node {
    Node::Column {
        key: "conversation/root",
        children: vec![
            Node::Tabs { key: TABS, label_message: Message::NavWorkspace.key(), tabs: tabs() },
            Node::Row {
                key: "conversation/badges",
                children: vec![
                    Node::Badge {
                        key: "conversation/provenance",
                        tone: Tone::Info,
                        label: ChoiceLabel::Message(Message::ToolProvenanceCloud.key()),
                    },
                    Node::Badge {
                        key: "conversation/model",
                        tone: Tone::Neutral,
                        label: ChoiceLabel::Text(String::from("深度求索 Chat")),
                    },
                ],
            },
            Node::VirtualList {
                key: TIMELINE,
                label_message: Message::ConversationTimelineLabel.key(),
                total_count: 500,
                viewport_start: 40,
                items: vec![
                    timeline_row(40),
                    Node::Button {
                        key: "conversation/open-file",
                        message: Message::WorkspacePreviewLabel.key(),
                        command: "workspace.choose",
                        enabled: true,
                    },
                    timeline_row(42),
                ],
            },
            Node::Textbox {
                key: COMPOSER,
                message: Message::ConversationComposerLabel.key(),
                value: String::from("请继续"),
                preedit: None,
            },
            Node::ApprovalBanner {
                key: BAR,
                title: String::from("运行命令：cargo test"),
                scope_detail: String::from("在当前工作区内执行"),
                risk,
                allow_once_cmd: UiCommand::ApprovalAllowOnce.id_str(),
                allow_always_cmd: allow_always.then_some(UiCommand::ApprovalAllowAlways.id_str()),
                deny_cmd: UiCommand::ApprovalDeny.id_str(),
            },
        ],
    }
}

fn settings_section() -> Node {
    Node::Section {
        key: "settings/general",
        title_message: Message::SettingsTabGeneral.key(),
        children: vec![
            Node::TextInput {
                key: "settings/open-files-with",
                label_message: Message::SettingsOpenFilesWith.key(),
                value: String::new(),
                placeholder_message: Message::SettingsOpenFilesWithDefault.key(),
                editable: false,
            },
            Node::TextInput {
                key: "settings/memory-text",
                label_message: Message::SettingsMemoryText.key(),
                value: String::from("偏好简洁的中文回答"),
                placeholder_message: Message::SettingsMemoryTextPlaceholder.key(),
                editable: true,
            },
        ],
    }
}

#[test]
fn composite_trees_validate_and_resolve_in_every_locale() {
    let tree = Node::Column {
        key: "page/all",
        children: vec![conversation(RiskClassification::High, true), settings_section()],
    };
    assert_eq!(tree.validate(), Ok(()));
    for locale in Locale::ALL {
        assert_eq!(I18nCatalog::new(locale).missing_keys(&tree), Vec::<&str>::new(), "{locale:?}");
    }
    // Lookup walks rows, sections and list windows.
    assert_eq!(tree.find("conversation/open-file").map(Node::role), Some(Role::Button));
    assert_eq!(tree.find("settings/memory-text").map(Node::role), Some(Role::Textbox));
    assert_eq!(tree.find(BAR).map(Node::role), Some(Role::Group));
    assert_eq!(tree.find(TIMELINE).map(Node::role), Some(Role::List));
    assert_eq!(tree.find(TABS).map(Node::role), Some(Role::TabList));
    assert_eq!(tree.find("conversation/model").map(Node::role), Some(Role::Status));
    // Untranslated labels inside composites are reported.
    let probe = Node::Section {
        key: "probe/section",
        title_message: "probe.title",
        children: vec![Node::Tabs {
            key: "probe/tabs",
            label_message: "probe.tabs",
            tabs: vec![Choice::message("probe/tab", "probe.tab", true, true)],
        }],
    };
    assert_eq!(I18nCatalog::new(Locale::EnUs).missing_keys(&probe), ["probe.title", "probe.tabs", "probe.tab"]);
}

#[test]
fn composite_validation_rejects_bad_commands_windows_and_duplicate_keys() {
    let bad_command = Node::ApprovalBanner {
        key: "approval/bar",
        title: String::new(),
        scope_detail: String::new(),
        risk: RiskClassification::Low,
        allow_once_cmd: "approval.allow-once",
        allow_always_cmd: Some(""),
        deny_cmd: "approval.deny",
    };
    assert_eq!(bad_command.validate().unwrap_err(), InvalidKey { key: "".into(), error: IdError::Empty });
    let window = |viewport_start, total_count| Node::VirtualList {
        key: "runs/table",
        label_message: "automation.history.label",
        total_count,
        viewport_start,
        items: vec![Node::Text { key: "runs/row", text: String::new() }],
    };
    assert_eq!(window(9, 10).validate(), Ok(()));
    assert_eq!(
        window(10, 10).validate().unwrap_err(),
        InvalidKey { key: "runs/table".into(), error: IdError::Malformed }
    );
    assert_eq!(window(usize::MAX, usize::MAX).validate().unwrap_err().key, "runs/table");
    let duplicate = Node::Row {
        key: "dup/row",
        children: vec![
            Node::Section { key: "dup/section", title_message: "settings.title", children: vec![] },
            Node::Badge { key: "dup/section", tone: Tone::Info, label: ChoiceLabel::Text(String::new()) },
        ],
    };
    assert_eq!(duplicate.validate().unwrap_err(), InvalidKey { key: "dup/section".into(), error: IdError::Malformed });
    let bad_tab = Node::Tabs {
        key: "settings/tabs",
        label_message: "settings.title",
        tabs: vec![Choice::message("nodomain", "settings.tab.general", true, true)],
    };
    assert_eq!(bad_tab.validate().unwrap_err().key, "nodomain");
}

#[test]
fn rows_sections_badges_and_text_inputs_render_with_their_roles() {
    let tree = Node::Column {
        key: "page/all",
        children: vec![conversation(RiskClassification::Low, false), settings_section()],
    };
    let rt = runtime(Page::new(tree));
    // A row lays its children out side by side.
    let first = element(&rt, "conversation/provenance");
    let second = element(&rt, "conversation/model");
    assert_eq!(first.rect[1], second.rect[1]);
    assert!(second.rect[0] >= first.rect[0] + first.rect[2], "{:?} then {:?}", first.rect, second.rect);
    let provenance = a11y(&rt, "conversation/provenance");
    assert_eq!((provenance.role(), provenance.label()), (A11yRole::Status, Some("Code Puppy 云能力")));
    assert_eq!(a11y(&rt, "conversation/model").label(), Some("深度求索 Chat"));
    assert_eq!(first.fill, Palette::LIGHT.tone(Tone::Info).surface.color());
    // A section is a group named by its level-2 heading.
    let section = a11y(&rt, "settings/general");
    assert_eq!((section.role(), section.label()), (A11yRole::Group, Some("常规")));
    let heading = a11y(&rt, &section_title_key("settings/general"));
    // The published model stores levels 0-based: `Some(1)` is `aria-level="2"`.
    assert_eq!((heading.role(), heading.level()), (A11yRole::Heading, Some(1)));
    // A read-only field shows its placeholder; an editable one shows its value and takes edits.
    let readonly = element(&rt, "settings/open-files-with");
    assert_eq!((readonly.role, readonly.label.as_deref()), ("textbox", Some("打开文件使用的编辑器")));
    assert!(a11y(&rt, "settings/open-files-with").is_read_only());
    assert_eq!(element(&rt, "settings/memory-text").role, "textbox");
    assert_eq!(element(&rt, &preview_text_key("settings/open-files-with")).text.as_deref(), Some("系统默认"));
    let editable = a11y(&rt, "settings/memory-text");
    assert!(!editable.is_read_only());
    assert_eq!(editable.value(), Some("偏好简洁的中文回答"));
    assert!(element(&rt, &crate::widgets::caret_key("settings/memory-text")).key.is_some());
}

#[test]
fn a_text_box_is_published_as_a_text_input_that_holds_the_focus_of_its_field() {
    const SEARCH: &str = "conversation/search";
    const OPENS_WITH: &str = "settings/open-files-with";
    let input = |key, value: &str, editable| Node::TextInput {
        key,
        label_message: "settings.open-files-with",
        value: value.to_owned(),
        placeholder_message: "settings.open-files-with.default",
        editable,
    };
    let tree = Node::Column {
        key: "page/fields",
        children: vec![
            Node::Textbox {
                key: COMPOSER,
                message: "conversation.composer.label",
                value: String::from("第一行\n第二行"),
                preedit: Some(String::from("ni")),
            },
            input(SEARCH, "", true),
            input(OPENS_WITH, "", false),
        ],
    };
    let mut rt = runtime(Page::new(tree));
    let label = I18nCatalog::new(Locale::ZhCn).text_or_key("conversation.composer.label").to_owned();
    let composer = a11y(&rt, COMPOSER);
    assert_eq!((composer.role(), composer.label()), (A11yRole::TextInput, Some(label.as_str())));
    assert_eq!(composer.value(), Some("第一行\n第二行"), "the open composition is not yet part of the text");
    for (key, read_only) in [(COMPOSER, false), (SEARCH, false), (OPENS_WITH, true)] {
        let node = a11y(&rt, key);
        assert_eq!((node.role(), node.is_read_only()), (A11yRole::TextInput, read_only), "{key}");
        // Keyboard focus and the reader's focus are on the same field.
        tab_to(&mut rt, key);
        let tree = rt.accessibility_tree();
        let node_of = |id| tree.nodes.iter().find(|(known, _)| *known == id).map(|(_, node)| node).unwrap();
        let focused = node_of(tree.focus);
        let read = focused.active_descendant().map_or(focused, node_of);
        assert_eq!((read.author_id(), read.role()), (Some(key), A11yRole::TextInput), "{key}");
    }
}

#[test]
fn virtual_list_rows_announce_their_place_in_the_whole_list() {
    let rt = runtime(Page::new(conversation(RiskClassification::Mid, true)));
    let list = a11y(&rt, TIMELINE);
    assert_eq!((list.role(), list.label()), (A11yRole::List, Some("对话记录")));
    // The set size sits on the list; rows carry their place, stored 0-based in the published
    // model (`Some(40)` is `aria-posinset="41"` of `aria-setsize="500"`).
    assert_eq!(list.size_of_set(), Some(500));
    for offset in 0..3 {
        let row = a11y(&rt, &list_item_key(TIMELINE, 40 + offset));
        assert_eq!(row.role(), A11yRole::ListItem);
        assert_eq!(row.position_in_set(), Some(40 + offset));
    }
    assert!(rt.elements().iter().all(|info| info.key.as_deref() != Some(&list_item_key(TIMELINE, 39))));
    assert_eq!(element(&rt, "conversation/turn-b").text.as_deref(), Some("第 42 轮回答"));
}

#[test]
fn tabs_move_with_arrows_skip_disabled_tabs_and_pick_by_press() {
    let mut rt = runtime(Page::new(conversation(RiskClassification::Low, true)));
    let list = a11y(&rt, TABS);
    assert_eq!((list.role(), list.label()), (A11yRole::TabList, Some("工作区")));
    let files = a11y(&rt, "workspace/tab-files");
    assert_eq!((files.role(), files.is_selected()), (A11yRole::Tab, Some(true)));
    assert_eq!(a11y(&rt, "workspace/tab-diff").is_selected(), Some(false));
    assert!(a11y(&rt, "workspace/tab-terminal").is_disabled());
    // The tab list is one Tab stop entered on the selected tab.
    tab_to(&mut rt, "workspace/tab-files");
    key(&mut rt, Key::Right);
    assert_eq!(focused(&rt).as_deref(), Some("workspace/tab-diff"));
    assert_eq!(rt.state.intents.last(), Some(&UiIntent::Choose { listbox: TABS, index: 1 }));
    // The disabled terminal tab is skipped; the end wraps to the start.
    key(&mut rt, Key::Right);
    assert_eq!(focused(&rt).as_deref(), Some("workspace/tab-preview"));
    assert_eq!(rt.state.intents.last(), Some(&UiIntent::Choose { listbox: TABS, index: 3 }));
    key(&mut rt, Key::Right);
    assert_eq!(focused(&rt).as_deref(), Some("workspace/tab-files"));
    let before = rt.state.intents.len();
    press_at(&mut rt, "workspace/tab-terminal");
    assert_eq!(rt.state.intents.len(), before, "a disabled tab is never picked");
    press_at(&mut rt, "workspace/tab-preview");
    assert_eq!(rt.state.intents.last(), Some(&UiIntent::Choose { listbox: TABS, index: 3 }));
}

#[test]
fn tabs_key_decodes_the_roving_policy_without_a_runtime() {
    let press = |key| KeyEvent { key, mods: Mods::NONE };
    let tabs = tabs();
    assert_eq!(tabs_key(&press(Key::Right), Some(0), &tabs), Some(TabsIntent::Move(1)));
    assert_eq!(tabs_key(&press(Key::Right), Some(1), &tabs), Some(TabsIntent::Move(3)), "disabled tab skipped");
    assert_eq!(tabs_key(&press(Key::Right), Some(3), &tabs), Some(TabsIntent::Move(0)), "wraps");
    assert_eq!(tabs_key(&press(Key::Left), Some(0), &tabs), Some(TabsIntent::Move(3)));
    assert_eq!(tabs_key(&press(Key::End), Some(0), &tabs), Some(TabsIntent::Move(3)));
    assert_eq!(tabs_key(&press(Key::Home), Some(3), &tabs), Some(TabsIntent::Move(0)));
    assert_eq!(tabs_key(&press(Key::Enter), Some(1), &tabs), Some(TabsIntent::Activate(1)));
    assert_eq!(tabs_key(&press(Key::Escape), Some(1), &tabs), Some(TabsIntent::Dismiss));
    assert_eq!(tabs_key(&KeyEvent { key: Key::Right, mods: Mods::CMD }, Some(0), &tabs), None);
}

#[test]
fn approval_banner_is_non_modal_and_carries_the_risk_badge() {
    let mut rt = runtime(Page::new(conversation(RiskClassification::High, true)));
    let bar = a11y(&rt, BAR);
    assert_eq!((bar.role(), bar.label()), (A11yRole::Group, Some("等待你批准的工具请求")));
    let risk = a11y(&rt, &approval_part_key(BAR, "risk"));
    assert_eq!((risk.role(), risk.label()), (A11yRole::Label, Some("高风险")));
    assert_eq!(element(&rt, &approval_part_key(BAR, "risk")).fill, Palette::LIGHT.tone(Tone::Danger).surface.color());
    assert_eq!(element(&rt, &approval_part_key(BAR, "title")).text.as_deref(), Some("运行命令：cargo test"));
    assert_eq!(element(&rt, &approval_part_key(BAR, "detail")).text.as_deref(), Some("在当前工作区内执行"));
    // Nothing around the bar is inert: the timeline, files and tabs keep working.
    assert!(rt.elements().iter().all(|info| !info.inert), "the bar must not make the page inert");
    press_at(&mut rt, "conversation/open-file");
    assert_eq!(rt.state.intents.last(), Some(&UiIntent::Command("workspace.choose")));
    press_at(&mut rt, "workspace/tab-diff");
    assert_eq!(rt.state.intents.last(), Some(&UiIntent::Choose { listbox: TABS, index: 1 }));
    // Tab moves past the bar's buttons back into the page: focus is never trapped.
    tab_to(&mut rt, &approval_part_key(BAR, "deny"));
    let after: Vec<String> = (0..6)
        .filter_map(|_| {
            key(&mut rt, Key::Tab);
            focused(&rt)
        })
        .collect();
    assert!(after.iter().any(|key| !key.starts_with(BAR)), "Tab left the bar: {after:?}");
    // Each answer button runs its command.
    for (part, command) in
        [("allow-once", "approval.allow-once"), ("allow-always", "approval.allow-always"), ("deny", "approval.deny")]
    {
        let button = a11y(&rt, &approval_part_key(BAR, part));
        assert_eq!(button.role(), A11yRole::Button);
        press_at(&mut rt, &approval_part_key(BAR, part));
        assert_eq!(rt.state.intents.last(), Some(&UiIntent::Command(command)));
    }
}

#[test]
fn approval_banner_without_always_allow_offers_only_once_and_deny() {
    let rt = runtime(Page::new(conversation(RiskClassification::Mid, false)));
    assert!(rt.find(&approval_part_key(BAR, "allow-always")).is_none());
    assert!(rt.find(&approval_part_key(BAR, "allow-once")).is_some());
    assert_eq!(a11y(&rt, &approval_part_key(BAR, "risk")).label(), Some("中风险"));
    for risk in [RiskClassification::Low, RiskClassification::Mid, RiskClassification::High] {
        let rt = runtime(Page::new(conversation(risk, true)));
        let badge = element(&rt, &approval_part_key(BAR, "risk"));
        assert_eq!(badge.fill, Palette::LIGHT.tone(risk_tone(risk)).surface.color(), "{risk:?}");
        assert_eq!(badge.label.as_deref(), Some(I18nCatalog::new(Locale::ZhCn).text(Message::risk(risk))));
    }
}

#[test]
fn escape_returns_focus_to_the_composer_then_collapses_without_answering() {
    assert_eq!(handle_approval_escape(false), ApprovalEscapeOutcome::ReturnFocusToComposer);
    assert_eq!(handle_approval_escape(true), ApprovalEscapeOutcome::Dismiss);
    let mut rt = runtime(Page::new(conversation(RiskClassification::High, true)));
    tab_to(&mut rt, &approval_part_key(BAR, "deny"));
    key(&mut rt, Key::Escape);
    assert_eq!(focused(&rt).as_deref(), Some(COMPOSER));
    assert_eq!(rt.state.escapes, [ApprovalEscapeOutcome::ReturnFocusToComposer]);
    key(&mut rt, Key::Escape);
    assert_eq!(rt.state.escapes.last(), Some(&ApprovalEscapeOutcome::Dismiss));
    assert!(rt.state.intents.is_empty(), "Escape never answers the request: {:?}", rt.state.intents);
}

#[test]
fn composites_follow_the_locale() {
    let mut page = Page::new(Node::Column {
        key: "page/all",
        children: vec![conversation(RiskClassification::Low, true), settings_section()],
    });
    page.locale = Locale::EnUs;
    let rt = runtime(page);
    assert_eq!(a11y(&rt, BAR).label(), Some("Tool request waiting for your approval"));
    assert_eq!(a11y(&rt, &approval_part_key(BAR, "risk")).label(), Some("Low risk"));
    assert_eq!(a11y(&rt, &approval_part_key(BAR, "allow-always")).label(), Some("Always allow"));
    assert_eq!(a11y(&rt, "settings/general").label(), Some("General"));
    assert_eq!(a11y(&rt, TIMELINE).label(), Some("Conversation"));
}

#[test]
fn each_action_list_entry_has_its_own_buttons_and_a_press_names_the_entry_and_the_button() {
    let list = |enabled| Node::ActionList {
        key: "settings/memory-candidates",
        label_message: Message::SettingsMemoryCandidates.key(),
        buttons: vec![
            ActionListButton { part: "confirm", message: Message::SettingsMemoryCandidateConfirm.key() },
            ActionListButton { part: "dismiss", message: Message::SettingsMemoryCandidateDismiss.key() },
        ],
        entries: vec![String::from("用两个空格缩进"), String::from("提交前先跑测试")],
        enabled,
    };
    list(true).validate().unwrap();
    assert!(I18nCatalog::new(Locale::EnUs).missing_keys(&list(true)).is_empty());
    let mut rt = runtime(Page::new(list(true)));
    assert_eq!(a11y(&rt, "settings/memory-candidates").role(), A11yRole::List);
    let second = a11y(&rt, &list_item_key("settings/memory-candidates", 1));
    assert_eq!(second.role(), A11yRole::ListItem);
    assert_eq!(element(&rt, &list_item_key("settings/memory-candidates", 1)).label.as_deref(), Some("提交前先跑测试"));
    press_at(&mut rt, &action_list_key("settings/memory-candidates", 1, "dismiss"));
    press_at(&mut rt, &action_list_key("settings/memory-candidates", 0, "confirm"));
    assert_eq!(
        rt.state.intents,
        [
            UiIntent::Choose { listbox: "settings/memory-candidates", index: 3 },
            UiIntent::Choose { listbox: "settings/memory-candidates", index: 0 },
        ]
    );
    let mut disabled = runtime(Page::new(list(false)));
    assert!(element(&disabled, &action_list_key("settings/memory-candidates", 0, "confirm")).disabled);
    press_at(&mut disabled, &action_list_key("settings/memory-candidates", 0, "confirm"));
    assert!(disabled.state.intents.is_empty(), "a disabled button sends nothing");
}

#[test]
fn a_text_box_in_a_row_takes_the_width_its_neighbours_leave() {
    let button =
        |key, message: Message| Node::Button { key, message: message.key(), command: "sample.go", enabled: true };
    let size = Node::TextInput {
        key: "settings/font-size",
        label_message: Message::SettingsFontSizeLabel.key(),
        value: String::from("14"),
        placeholder_message: Message::SettingsFontSizeRange.key(),
        editable: true,
    };
    let row = Node::Row {
        key: "settings/font-size-row",
        children: vec![
            button("settings/font-size-decrease", Message::SettingsFontSizeDecrease),
            size,
            button("settings/font-size-increase", Message::SettingsFontSizeIncrease),
        ],
    };
    let mut rt = runtime(Page::new(row));
    let [x, _, width, _] = element(&rt, "settings/font-size-increase").rect;
    assert!(x + width <= VIEWPORT.0, "the last button ends at {}", x + width);
    let field = element(&rt, "settings/font-size").rect;
    assert!(field[2] > VIEWPORT.0 / 2.0, "the text box takes what is left: {field:?}");
    press_at(&mut rt, "settings/font-size-increase");
    assert_eq!(rt.state.intents, [UiIntent::Command("sample.go")]);
}

#[test]
fn large_text_moves_to_another_line_instead_of_out_of_the_window() {
    let button =
        |key, message: Message| Node::Button { key, message: message.key(), command: "sample.go", enabled: true };
    // Names the user or a server chose are as long as they are, at the usual font size too.
    let long = "一个名字很长的模型或文件 / a-model-or-file-with-a-rather-long-name ".repeat(4);
    let tree = Node::Column {
        key: "page/all",
        children: vec![
            conversation(RiskClassification::High, true),
            Node::Tabs {
                key: "page/tabs",
                label_message: Message::NavWorkspace.key(),
                tabs: vec![
                    Choice::text("page/tab-long", long.clone(), true, true),
                    Choice::text("page/tab-short", "短", false, true),
                ],
            },
            Node::Row {
                key: "page/badges",
                children: vec![
                    Node::Badge { key: "page/badge-long", tone: Tone::Info, label: ChoiceLabel::Text(long.clone()) },
                    Node::Badge { key: "page/badge", tone: Tone::Info, label: ChoiceLabel::Text(String::from("短")) },
                ],
            },
            Node::Listbox {
                key: "page/list",
                message: Message::ModelsListLabel.key(),
                choices: vec![Choice::text("page/option", long, true, true)],
            },
            Node::Switch {
                key: "page/switch",
                message: Message::SettingsAutoSaveLabel.key(),
                on: true,
                command: "sample.go",
            },
            Node::Row {
                key: "settings/font-size-row",
                children: vec![
                    button("settings/font-size-decrease", Message::SettingsFontSizeDecrease),
                    Node::TextInput {
                        key: "settings/font-size",
                        label_message: Message::SettingsFontSizeLabel.key(),
                        value: String::from("72"),
                        placeholder_message: Message::SettingsFontSizeRange.key(),
                        editable: true,
                    },
                    button("settings/font-size-increase", Message::SettingsFontSizeIncrease),
                ],
            },
            Node::ActionList {
                key: "settings/memory-candidates",
                label_message: Message::SettingsMemoryCandidates.key(),
                buttons: vec![
                    ActionListButton { part: "confirm", message: Message::SettingsMemoryCandidateConfirm.key() },
                    ActionListButton { part: "dismiss", message: Message::SettingsMemoryCandidateDismiss.key() },
                ],
                entries: vec![String::from("提交前先跑测试，再核对每一项改动"), "用两个空格缩进；".repeat(24)],
                enabled: true,
            },
        ],
    };
    for locale in Locale::ALL {
        for font_size in [8, 14, 28, 72] {
            let mut page = Page::new(tree.clone());
            page.locale = locale;
            page.font_size = font_size;
            let rt = runtime(page);
            let mut outside = Vec::new();
            for info in rt.elements() {
                let [x, _, width, _] = info.rect;
                if x < -0.5 || x + width > VIEWPORT.0 + 0.5 {
                    outside.push((info.role, info.key, info.text, x, x + width));
                }
            }
            assert!(outside.is_empty(), "{locale:?} at {font_size}: {outside:?}");
            // The field between the two buttons keeps room for what is typed.
            let field = element(&rt, "settings/font-size").rect;
            let typed = element(&rt, &preview_text_key("settings/font-size")).rect;
            assert!(
                typed[0] + typed[2] <= field[0] + field[2] + 0.5,
                "{locale:?} at {font_size}: {typed:?} in {field:?}"
            );
        }
    }
}

/// Another row under the pointer, because it moves or because the list scrolls, takes the focus nowhere: what
/// the keys reached stays reached, and Return picks that. Only a menu and an open select follow the pointer.
#[test]
fn a_row_that_comes_under_the_pointer_leaves_the_focus_to_the_keys() {
    let choices = (0..6).map(|index| Choice::text("page/option", format!("第 {index} 项"), index == 2, true)).collect();
    let mut rt =
        runtime(Page::new(Node::Listbox { key: "page/list", message: Message::ModelsListLabel.key(), choices }));
    press_at(&mut rt, "page/option#4");
    key(&mut rt, Key::Home);
    assert_eq!(focused(&rt).as_deref(), Some("page/option#0"));
    let (x, y) = rt.find("page/option#3").unwrap();
    rt.pointer_move(x, y);
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(0.0);
    assert_eq!(focused(&rt).as_deref(), Some("page/option#0"), "nobody pressed anything");
    key(&mut rt, Key::Enter);
    assert_eq!(rt.state.intents.last(), Some(&UiIntent::Choose { listbox: "page/list", index: 0 }));
}

/// A page whose tab `selected` is chosen, with that tab's own button and an open or closed list
/// under it, all at the same place.
fn tabbed(selected: usize, open: bool) -> Node {
    let mut tabs = tabs();
    for (index, tab) in tabs.iter_mut().enumerate() {
        tab.selected = index == selected;
    }
    let (key, command) = [("page/files", "files.go"), ("page/diff", "diff.go")][selected];
    let mut children = vec![Node::Tabs { key: TABS, label_message: Message::NavWorkspace.key(), tabs }];
    if open {
        let choices = vec![Choice::text("page/choice", "甲", false, true)];
        children.push(Node::Listbox { key: "page/list", message: Message::ModelsListLabel.key(), choices });
    } else {
        children.push(Node::Button { key, message: Message::WorkspacePreviewLabel.key(), command, enabled: true });
    }
    Node::Column { key: "page/root", children }
}

#[test]
fn a_page_behind_another_tab_or_a_closed_list_takes_no_press_and_no_focus() {
    let show = |rt: &mut Runtime<Page>, node: Node| {
        rt.state.node = node;
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        rt.settle_all();
        rt.frame(0.0);
    };
    let mut rt = runtime(Page::new(tabbed(0, false)));
    let (x, y) = rt.find("page/files").unwrap();

    // A press that began on a control of a page that is gone when it ends runs neither page.
    rt.pointer_down(x, y);
    show(&mut rt, tabbed(1, false));
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.intents.is_empty(), "{:?}", rt.state.intents);

    // The page that shows takes the next press at the same place, and the hidden one nothing.
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.intents, [UiIntent::Command("diff.go")]);
    assert!(rt.find("page/files").is_none());
    assert!(rt.accessibility_tree().nodes.iter().all(|(_, node)| node.author_id() != Some("page/files")));

    // An open list takes presses; closed, it leaves its place to what is under it.
    show(&mut rt, tabbed(1, true));
    press_at(&mut rt, "page/choice");
    assert_eq!(rt.state.intents.last(), Some(&UiIntent::Choose { listbox: "page/list", index: 0 }));
    tab_to(&mut rt, "page/choice");
    show(&mut rt, tabbed(1, false));
    assert_ne!(focused(&rt).as_deref(), Some("page/choice"), "a closed list keeps no focus");
    press_at(&mut rt, "page/diff");
    assert_eq!(rt.state.intents.last(), Some(&UiIntent::Command("diff.go")));
    for _ in 0..8 {
        key(&mut rt, Key::Tab);
        assert_ne!(focused(&rt).as_deref(), Some("page/choice"));
    }
}

#[test]
fn the_region_of_a_native_view_says_where_the_layout_has_it_once_and_again_when_that_moved() {
    const REGION: &str = "preview/native";
    let node = Node::NativeRegion { key: REGION };
    assert_eq!((node.validate(), node.role().aria(), node.key()), (Ok(()), "group", REGION));
    let above = Node::Column { key: "preview/above", children: Vec::new() };
    let mut rt = runtime(Page::new(Node::Column { key: "preview/root", children: vec![above, node] }));
    let place = |rt: &Runtime<Page>| {
        let [x, y, width, height] = element(rt, REGION).rect.map(f32::round);
        UiIntent::Placed { region: REGION, x: x as i32, y: y as i32, width: width as u32, height: height as u32 }
    };
    rt.frame(0.0);
    let first = place(&rt);
    assert_eq!(rt.state.intents, [first]);
    rt.invalidate();
    rt.frame(0.0);
    assert_eq!(rt.state.intents, [first], "the same place is no news");
    rt.set_viewport((640.0, 900.0), 2.0);
    rt.frame(0.0);
    rt.frame(0.0);
    assert_ne!(place(&rt), first);
    assert_eq!(rt.state.intents, [first, place(&rt)]);
}

/// Each region of a window has one container for as long as the window lives, and Rune is given it where
/// the layout has the region.
#[test]
fn a_native_region_keeps_its_place_in_the_window_that_draws_it() {
    const REGION: &str = "preview/native";
    let mut rt = runtime(Page::new(Node::NativeRegion { key: REGION }));
    let slots = rt.state.slots.clone();
    rt.frame(0.0);
    let place = slots.of(REGION).unwrap();
    assert_eq!(rt.state.intents, [place.placed]);
    // Rune has it in pixels, of which a point is two here.
    let hosted: Vec<_> = rt.native_views().iter().map(|view| (view.view_id, view.rect)).collect();
    assert_eq!(hosted, [(place.container.id(), element(&rt, REGION).rect.map(|edge| edge * 2.0))]);
    rt.set_viewport((640.0, 900.0), 2.0);
    rt.frame(0.0);
    rt.frame(0.0);
    let moved = slots.of(REGION).unwrap();
    assert_eq!(moved.container.id(), place.container.id(), "it is the same view");
    assert_ne!(moved.placed, place.placed);
    assert!(slots.of("account/other").is_none());
}

/// A page of the system is as large as what the rest of its window leaves, and has no frame around it.
#[test]
fn a_native_page_fills_what_is_left_of_its_window() {
    const PAGE: &str = "account/native";
    let node = |with_notice: bool| {
        let words = Text::new("account/words", Message::CommonRetry).into();
        let notice = Node::Column { key: "account/notice", children: vec![words] };
        let page = Node::NativePage { key: PAGE };
        let children = if with_notice { vec![notice, page] } else { vec![page] };
        Stack::column("account/root").gap(0).grow().children(children).into()
    };
    let mut rt = runtime(Page::new(node(false)));
    rt.frame(0.0);
    let [left, top, width, height] = element(&rt, PAGE).rect;
    let whole = element(&rt, "account/root").rect;
    assert_eq!([left, top, width, height], whole);
    rt.state = Page::new(node(true));
    rt.invalidate();
    rt.frame(0.0);
    let notice = element(&rt, "account/notice").rect[3];
    let [_, below, _, rest] = element(&rt, PAGE).rect;
    assert!(notice > 0.0);
    assert_eq!((below - top, rest), (notice, height - notice));
}

const RASTER: &str = "preview/page";
const RASTER_ALT: &str = "第 1 页：季度报告";

/// A bitmap of `width` by `height` pixels in two colours, half transparent below.
fn raster(width: u32, height: u32) -> std::sync::Arc<[u8]> {
    let pixels =
        (0..width * height).flat_map(|at| if at < width { [0x4f, 0x46, 0xe5, 0xff] } else { [0xff, 0, 0, 0x80] });
    pixels.collect()
}

fn raster_node(width: u32, height: u32, rgba: std::sync::Arc<[u8]>) -> Node {
    Node::RasterImage { key: RASTER, alt: String::from(RASTER_ALT), width, height, rgba, open: None }
}

#[test]
fn a_raster_image_is_drawn_in_its_shape_and_read_by_its_description() {
    let node = raster_node(200, 100, raster(200, 100));
    assert_eq!((node.validate(), node.role().aria(), node.key()), (Ok(()), "img", RASTER));
    let rt = runtime(Page::new(Node::Column { key: "preview/root", children: vec![node] }));
    let [_, _, width, height] = element(&rt, RASTER).rect;
    assert_eq!((width, height), (200.0, 100.0));
    let published = a11y(&rt, RASTER);
    assert_eq!((published.role(), published.label()), (A11yRole::Image, Some(RASTER_ALT)));

    // One wider than the page shrinks to it and keeps its shape.
    let rt = runtime(Page::new(raster_node(1920, 480, raster(1920, 480))));
    let [_, _, width, height] = element(&rt, RASTER).rect;
    assert!(width <= VIEWPORT.0 && (width - height * 4.0).abs() < 1.0, "{width} x {height}");
}

#[test]
fn a_raster_image_whose_bytes_are_not_its_pixels_is_refused_and_draws_nothing() {
    let refused = Err(InvalidKey { key: RASTER.into(), error: IdError::Malformed });
    let short = raster(4, 4)[..60].into();
    for (width, height, rgba) in
        [(4, 4, short), (4, 5, raster(4, 4)), (0, 0, [].into()), (u32::MAX, u32::MAX, raster(4, 4))]
    {
        let node = raster_node(width, height, rgba);
        assert_eq!(node.validate(), refused, "{width} x {height}");
        // Drawn all the same, it is an empty image with its description, not a crash.
        let rt = runtime(Page::new(node));
        assert_eq!(a11y(&rt, RASTER).label(), Some(RASTER_ALT));
    }
    let bad_key =
        Node::RasterImage { open: None, key: "page", alt: String::new(), width: 1, height: 1, rgba: raster(1, 1) };
    assert_eq!(bad_key.validate().unwrap_err().key, "page");
}

#[test]
fn an_unchanged_raster_is_handed_to_rune_once_and_let_go_with_its_last_owner() {
    let rgba = raster(8, 8);
    let held = std::sync::Arc::downgrade(&rgba);
    let first = raster_pixels(8, 8, &rgba);
    let same = |again: &rune::Pixels| std::sync::Arc::ptr_eq(&first.source, &again.source);
    assert!(same(&raster_pixels(8, 8, &rgba)));
    assert!(!same(&raster_pixels(8, 8, &raster(8, 8))), "other bytes are another image");
    assert!(!same(&raster_pixels(16, 4, &rgba)), "and so is another shape of the same bytes");
    drop((first, rgba));
    forget_unused_rasters();
    assert_eq!(held.strong_count(), 0);
}

#[test]
fn code_and_terminal_text_keep_their_columns_and_body_text_does_not() {
    let wide = |face: Option<CodeFace>, text: &str| {
        let node = match face {
            Some(face) => Node::Code { key: "workspace/line", face, text: text.to_owned() },
            None => Node::Text { key: "workspace/line", text: text.to_owned() },
        };
        assert_eq!((node.validate(), node.role().aria()), (Ok(()), "text"));
        let rt = runtime(Page::new(Node::Row { key: "workspace/root", children: vec![node] }));
        assert_eq!(element(&rt, "workspace/line").text.as_deref(), Some(text));
        element(&rt, "workspace/line").rect[2]
    };
    for face in [CodeFace::Code, CodeFace::Terminal] {
        assert_eq!(wide(Some(face), "iiiiiiii"), wide(Some(face), "mmmmmmmm"), "{face:?}");
    }
    assert!(wide(None, "iiiiiiii") < wide(None, "mmmmmmmm"));
}

#[test]
fn the_fonts_of_the_settings_reach_body_code_and_terminal_text() {
    let font = |sans: &str, mono: &str, terminal: &str| {
        let [sans, mono, terminal] = [sans, mono, terminal].map(str::to_owned);
        AppearanceSettings { font_size: 14, sans, mono, terminal, color_scheme: ThemeChoice::System }
    };
    // `ui-monospace` and `Inter` are there on every computer; which one is drawn shows in the columns. A
    // name may be a list, as in CSS.
    let columns = |node: fn(&str) -> Node, fonts: &AppearanceSettings| {
        let theme = DesktopTheme::resolve(ThemeChoice::Light, false, 14).with_fonts(fonts);
        let [narrow, wide] = ["iiiiiiii", "mmmmmmmm"].map(|text| {
            let node = Node::Row { key: "workspace/root", children: vec![node(text)] };
            let mut rt = Runtime::new((node, theme), styled_view, VIEWPORT, Env::new(false, 1.0));
            rt.frame(0.0);
            let elements = rt.elements();
            elements.iter().find(|info| info.key.as_deref() == Some("workspace/line")).unwrap().rect[2]
        });
        narrow == wide
    };
    let body = |text: &str| Node::Text { key: "workspace/line", text: text.to_owned() };
    let code = |text: &str| Node::Code { key: "workspace/line", face: CodeFace::Code, text: text.to_owned() };
    let terminal = |text: &str| Node::Code { key: "workspace/line", face: CodeFace::Terminal, text: text.to_owned() };
    let kept = |fonts: &AppearanceSettings| [columns(body, fonts), columns(code, fonts), columns(terminal, fonts)];
    assert_eq!(kept(&font("", "", "")), [false, true, true]);
    assert_eq!(kept(&font("ui-monospace, Inter", "", "")), [true, true, true]);
    assert_eq!(kept(&font("", "Inter", "")), [false, false, true]);
    assert_eq!(kept(&font("", "", "Inter")), [false, true, false]);
    // Code in a font that is not installed keeps its columns all the same.
    assert_eq!(kept(&font("没有这个字体", "没有这个字体", "没有这个字体")), [false, true, true]);
}

fn styled_view((node, theme): &(Node, DesktopTheme), _: &mut Cx<(Node, DesktopTheme)>) -> El {
    render_node(
        node,
        RenderContext { catalog: &I18nCatalog::new(Locale::ZhCn), theme },
        |_: &mut (Node, DesktopTheme), _| {},
    )
}

#[test]
fn selected_text_shows_and_is_read_as_selected_until_it_is_not() {
    fn view(selected: &bool, cx: &mut Cx<bool>) -> El {
        let theme = DesktopTheme::for_env(ThemeChoice::Light, cx.env(), 14);
        let catalog = I18nCatalog::new(Locale::ZhCn);
        let field = Node::TextInput {
            key: COMPOSER,
            label_message: "conversation.composer.label",
            value: String::from("你好"),
            placeholder_message: "conversation.composer.placeholder",
            editable: true,
        };
        let context = RenderContext { catalog: &catalog, theme: &theme };
        let parts = WindowParts { selected: selected.then_some(COMPOSER), slots: None };
        render_node_in(&field, context, parts, |_: &mut bool, _| {})
    }
    let mut rt = Runtime::new(true, view, VIEWPORT, Env::new(false, 1.0));
    rt.frame(0.0);
    let input = |rt: &Runtime<bool>| {
        let nodes = rt.accessibility_tree().nodes;
        nodes.into_iter().map(|(_, node)| node).find(|node| node.role() == A11yRole::TextInput).unwrap()
    };
    let range = |node: &A11yNode| {
        node.text_selection().map(|range| (range.anchor.character_index, range.focus.character_index))
    };
    assert_eq!((input(&rt).value().map(str::to_owned), range(&input(&rt))), (Some(String::from("你好")), Some((0, 2))));
    let shown = |rt: &Runtime<bool>| {
        let text = preview_text_key(COMPOSER);
        rt.elements().into_iter().find(|info| info.key.as_deref() == Some(&text)).unwrap().fill
    };
    let highlight = Palette::LIGHT.accent_subtle.color();
    assert_eq!(shown(&rt), highlight);
    rt.update(|selected, _| *selected = false);
    rt.frame(0.0);
    assert_ne!(range(&input(&rt)), Some((0, 2)));
    assert_ne!(shown(&rt), highlight);
}
