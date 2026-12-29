//! Buttons, switches, choices, badges and what says how far something is.

use std::collections::BTreeSet;

use super::*;

#[test]
fn a_press_return_and_space_send_what_the_control_was_given() {
    let mut rt = window(nodes![
        Button::new("test/button", text("保存")).press("sample.go"),
        IconButton::new("test/icon", IconName::Settings, text("设置")).press("sample.go"),
        Switch::new("test/switch", text("自动保存"), true).press("sample.go"),
        Checkbox::new("test/check", text("记住"), false).press("sample.go"),
    ]);
    let all = ["test/button", "test/icon", "test/switch", "test/check"];
    assert_eq!(stops(&mut rt), all);
    for key in all {
        press_at(&mut rt, key);
        assert_eq!(sent(&mut rt), [GO], "a press on {key}");
        focus(&mut rt, key);
        press_key(&mut rt, Key::Enter);
        press_key(&mut rt, space());
        assert_eq!(sent(&mut rt), [GO, GO], "Return and Space on {key}");
    }
}

#[test]
fn what_cannot_be_pressed_sends_nothing_and_says_why() {
    let held = |key: &'static str| Button::new(key, text("保存")).press("sample.go");
    let mut rt = window(nodes![
        held("test/off").enabled(false),
        held("test/why").blocked(text("先登录")),
        held("test/busy").busy(true),
        IconButton::new("test/icon-off", IconName::Settings, text("设置")).press("sample.go").enabled(false),
        IconButton::new("test/icon-busy", IconName::Settings, text("设置")).press("sample.go").busy(true),
        Switch::new("test/switch-off", text("自动保存"), true).press("sample.go").enabled(false),
        Switch::new("test/switch-busy", text("自动保存"), true).press("sample.go").busy(true),
        Checkbox::new("test/check-off", text("记住"), true).press("sample.go").enabled(false),
        Checkbox::new("test/check-why", text("记住"), true).press("sample.go").blocked(text("由组织管理")),
    ]);
    let reached = stops(&mut rt);
    // A button that cannot be pressed is still found with the keyboard; of the others one that says why.
    let expected = ["off", "why", "busy", "icon-off", "icon-busy", "switch-busy", "check-why"];
    assert_eq!(reached, expected.map(|key| format!("test/{key}")));
    for key in reached {
        focus(&mut rt, &key);
        press_key(&mut rt, Key::Enter);
        press_key(&mut rt, space());
        assert_eq!(sent(&mut rt), [], "the keys on {key}");
    }
    for key in ["off", "why", "busy", "icon-off", "icon-busy", "switch-off", "switch-busy", "check-off", "check-why"] {
        let key = format!("test/{key}");
        press_at(&mut rt, &key);
        assert_eq!(sent(&mut rt), [], "a press on {key}");
    }
    assert!(read(&rt, "test/off").is_disabled());
    assert!(read(&rt, "test/why").is_disabled());
    assert_eq!(read(&rt, "test/why").description(), Some("先登录"), "the reason is read");
    assert!(read(&rt, "test/busy").is_busy());
    assert_eq!(read(&rt, "test/check-why").description(), Some("由组织管理"));
}

#[test]
fn a_control_says_its_role_its_name_and_its_state() {
    let rt = window(nodes![
        Button::new("test/button", Message::CommonRetry),
        IconButton::new("test/pin", IconName::Pin, text("固定")).on(true),
        Switch::bare("test/switch", text("自动保存"), true),
        Checkbox::new("test/mixed", text("全部"), Checked::Mixed),
        Checkbox::new("test/check", text("记住"), true),
        Badge::new("test/badge", text("测试")),
        RiskTag::new("test/risk", Risk::High),
        KeyHints::new("test/keys", "Mod+Shift+K"),
        StatusMark::new("test/status", Status::Running),
        Loader::new("test/loader", text("正在整理…")),
        Divider::new("test/line"),
        Divider::new("test/begins").label(text("新一轮")),
    ]);
    let said = |key| (read(&rt, key).role(), read(&rt, key).label().map(str::to_owned));
    assert_eq!(said("test/button"), (A11yRole::Button, Some(text("重试"))));
    assert_eq!(said("test/pin"), (A11yRole::Button, Some(text("固定"))));
    assert_eq!(read(&rt, "test/pin").toggled(), Some(Toggled::True));
    assert_eq!(said("test/switch"), (A11yRole::Switch, Some(text("自动保存"))));
    assert_eq!(read(&rt, "test/switch").toggled(), Some(Toggled::True));
    assert_eq!(said("test/mixed"), (A11yRole::CheckBox, Some(text("全部"))));
    assert_eq!(read(&rt, "test/mixed").toggled(), Some(Toggled::Mixed));
    assert_eq!(read(&rt, "test/check").toggled(), Some(Toggled::True));
    assert_eq!(said("test/badge").1, Some(text("测试")));
    assert_eq!(said("test/risk").1, Some(text("高风险")));
    assert_eq!(said("test/status"), (A11yRole::Label, Some(text("进行中"))));
    assert_eq!(said("test/loader").1, Some(text("正在整理…")));
    assert_eq!(said("test/begins").1, Some(text("新一轮")));
    let keys = said("test/keys").1.expect("the shortcut has a name");
    assert!(keys.contains('K'), "{keys}");
}

#[test]
fn a_button_keeps_the_heights_of_the_design_system() {
    let of = |key: &'static str, size| Button::new(key, text("保存")).size(size).press("sample.go");
    let rt = window(nodes![
        of("test/xs", Size::Xs),
        of("test/sm", Size::Sm),
        of("test/md", Size::Md),
        of("test/lg", Size::Lg),
        IconButton::new("test/icon", IconName::X, text("关闭")),
        IconButton::new("test/icon-sm", IconName::X, text("关闭")).sm(),
        TextField::new("test/field", text("名称"), text("a")).label_hidden(),
        TextField::new("test/small", text("回答"), text("a")).label_hidden().small(),
        SearchField::new("test/search", text("搜索"), text("")),
        SearchField::new("test/panel-search", text("搜索"), text("")).in_panel(),
    ]);
    let height = |key: &str| element(&rt, key).rect[3].round();
    let heights = ["test/xs", "test/sm", "test/md", "test/lg", "test/icon", "test/icon-sm"].map(height);
    assert_eq!(heights, [24.0, 28.0, 32.0, 36.0, 28.0, 24.0]);
    let fields = ["test/field:frame", "test/small:frame", "test/search:frame", "test/panel-search:frame"].map(height);
    assert_eq!(fields, [32.0, 30.0, 32.0, 32.0]);
}

#[test]
fn a_busy_button_is_as_wide_as_before() {
    let rt = window(nodes![
        Button::new("test/rest", text("保存")).press("sample.go"),
        Button::new("test/busy", text("保存")).press("sample.go").busy(true),
    ]);
    assert_eq!(element(&rt, "test/rest").rect[2], element(&rt, "test/busy").rect[2]);
}

const LIST: &str = "test/list";

fn four() -> Vec<Item> {
    vec![
        Item::new(text("一")),
        Item::new(text("二")).enabled(false),
        Item::new(text("三")).blocked(text("这台电脑不支持")),
        Item::new(text("四")),
    ]
}

/// The arrows on a list of [`four`] with the first chosen, and what a press on each sends.
fn arrows_and_presses(list: Node, sends_on_arrows: bool) {
    let mut rt = window(vec![list]);
    let item = |index: usize| format!("{LIST}#{index}");
    assert_eq!(stops(&mut rt), [item(0)], "one Tab stop, at the chosen one");
    press_key(&mut rt, Key::Right);
    // The one with a reason is reached, so that the reason can be read; it is not chosen.
    assert_eq!(focused(&rt), Some(item(2)));
    assert_eq!(sent(&mut rt), []);
    press_key(&mut rt, Key::Enter);
    press_at(&mut rt, &item(2));
    press_at(&mut rt, &item(1));
    assert_eq!(sent(&mut rt), []);
    assert_eq!(read(&rt, &item(2)).description(), Some("这台电脑不支持"));
    focus(&mut rt, &item(2));
    press_key(&mut rt, Key::Right);
    assert_eq!(focused(&rt), Some(item(3)));
    assert_eq!(sent(&mut rt), if sends_on_arrows { vec![choose(LIST, 3)] } else { Vec::new() });
    press_key(&mut rt, space());
    assert_eq!(sent(&mut rt), [choose(LIST, 3)]);
    press_key(&mut rt, Key::Right);
    assert_eq!(focused(&rt), Some(item(0)), "around the end");
    sent(&mut rt);
    press_at(&mut rt, &item(3));
    assert_eq!(sent(&mut rt), [choose(LIST, 3)]);
}

#[test]
fn tabs_are_one_stop_and_the_arrows_choose() {
    arrows_and_presses(Tabs::new(LIST, text("视图"), four(), 0).into(), true);
    let rt = window(nodes![Tabs::new(LIST, text("视图"), four(), 3)]);
    assert_eq!((read(&rt, LIST).role(), read(&rt, LIST).label()), (A11yRole::TabList, Some("视图")));
    let tab = read(&rt, "test/list#3");
    assert_eq!((tab.role(), tab.label(), tab.is_selected()), (A11yRole::Tab, Some("四"), Some(true)));
    assert_eq!(read(&rt, "test/list#0").is_selected(), Some(false));
}

#[test]
fn a_radio_group_is_one_stop_and_the_arrows_choose() {
    arrows_and_presses(RadioGroup::new(LIST, text("外观"), four()).chosen(0).horizontal().into(), true);
    let rt = window(nodes![RadioGroup::new(LIST, text("外观"), four()).chosen(0)]);
    assert_eq!((read(&rt, LIST).role(), read(&rt, LIST).label()), (A11yRole::RadioGroup, Some("外观")));
    assert_eq!(read(&rt, "test/list#0").role(), A11yRole::RadioButton);
    assert_eq!(read(&rt, "test/list#0").toggled(), Some(Toggled::True));
}

#[test]
fn segments_are_one_stop_and_change_with_a_press_only() {
    arrows_and_presses(Segmented::new(LIST, text("范围"), four(), 0).into(), false);
    let mut rt = window(nodes![Segmented::new(LIST, text("范围"), four(), 0)]);
    press_at(&mut rt, "test/list#0");
    assert_eq!(sent(&mut rt), [], "the chosen one again");
}

#[test]
fn a_tab_is_closed_by_its_own_button_which_tab_passes_by() {
    let items = ["build.rs", "main.rs"].map(|name| Item::new(text(name)).closes("sample.go"));
    let mut rt = window(nodes![Tabs::new(LIST, text("文件"), items, 1)]);
    assert_eq!(stops(&mut rt), ["test/list#1"]);
    let close = close_key(LIST, 0);
    assert_eq!(read(&rt, &close).label(), Some("关闭 build.rs"));
    press_at(&mut rt, &close);
    assert_eq!(sent(&mut rt), [GO], "the tab under the button is not chosen");
    // The line of the chosen one goes on under its button.
    let line = rt.elements().into_iter().find(|info| info.fill == Palette::LIGHT.primary.color()).expect("a line");
    let button = element(&rt, &close_key(LIST, 1)).rect;
    assert_eq!(line.rect[0] + line.rect[2], button[0] + button[2]);
}

#[test]
fn a_meter_says_how_much_is_used_and_turns_to_a_warning_and_an_error() {
    let used = |key: &'static str, used| Meter::new(key, text("7 天额度"), used, 100);
    let rt = window(nodes![used("test/calm", 10), used("test/warn", 85), used("test/full", 97)]);
    let meter = read(&rt, "test/calm");
    assert_eq!((meter.role(), meter.label()), (A11yRole::Meter, Some("7 天额度")));
    assert_eq!((meter.numeric_value(), meter.max_numeric_value()), (Some(10.0), Some(100.0)));
    let fills = |key: &str| {
        let [x, y, width, height] = element(&rt, key).rect;
        let inside = |rect: [f32; 4]| {
            rect[0] >= x
                && rect[1] >= y
                && rect[0] + rect[2] <= x + width + 0.5
                && rect[1] + rect[3] <= y + height + 0.5
        };
        rt.elements().into_iter().filter(|info| inside(info.rect)).map(|info| info.fill).collect::<Vec<_>>()
    };
    assert!(fills("test/warn").contains(&Palette::LIGHT.warning.foreground.color()));
    assert!(fills("test/full").contains(&Palette::LIGHT.danger.foreground.color()));
    assert!(!fills("test/calm").contains(&Palette::LIGHT.warning.foreground.color()));
}

/// How much each part takes is read whole however narrow the page is. As many as have room are side by side.
#[test]
fn what_each_part_takes_is_read_whole_in_a_narrow_window_as_well() {
    let kept = [("会话记录", "1.5 GB"), ("扩展与组件", "212 MB"), ("缓存", "24 MB"), ("备份", "4 MB")];
    let shown = |beside: u16| {
        let meter = StackedMeter::new("test/kept", text("本机存储占用"), 100).in_columns();
        let meter = kept.iter().fold(meter, |meter, (kind, size)| meter.part(text(kind), 25, text(size)));
        let rt = window(nodes![Stack::column("test/room").padding([0, beside, 0, 0]).child(meter)]);
        let all = rt.elements();
        let place = |words: &str| all.iter().find(|info| info.text.as_deref() == Some(words)).expect("the words").rect;
        kept.map(|(kind, size)| [place(kind), place(size)])
    };
    let lines =
        |shown: &[[[f32; 4]; 2]; 4]| shown.map(|[_, [_, top, ..]]| top as i32).into_iter().collect::<BTreeSet<_>>();
    let widths = |shown: &[[[f32; 4]; 2]; 4]| shown.map(|both| both.map(|[_, _, width, _]| width));
    let (wide, narrow, narrowest) = (shown(0), shown(420), shown(600));
    assert_eq!([&wide, &narrow, &narrowest].map(|shown| lines(shown).len()), [1, 2, 4]);
    assert_eq!([widths(&narrow), widths(&narrowest)], [widths(&wide); 2], "nothing is cut off");
    // What is under another begins where that begins.
    assert_eq!([narrow[2][0][0], narrow[3][0][0]], [narrow[0][0][0], narrow[1][0][0]]);
}
