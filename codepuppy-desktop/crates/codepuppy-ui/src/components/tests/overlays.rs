//! What opens over the page: lists, menus, popovers, tooltips, dialogs, sheets and toasts.

use super::item::item_key;
use super::*;
use crate::Tone;

fn models() -> Vec<Item> {
    vec![
        Item::new(text("Opus")),
        Item::new(text("Sonnet")).enabled(false),
        Item::new(text("Haiku")).detail(text("20 万")),
    ]
}

fn select(chosen: Option<usize>) -> Select {
    Select::new("test/select", text("模型"), models(), chosen)
}

/// A press outside of everything that is open.
fn press_outside(rt: &mut Runtime<Window>) {
    press_point(rt, WINDOW.0 - 4.0, WINDOW.1 - 4.0);
}

fn is_open(rt: &Runtime<Window>, key: &str) -> bool {
    shown(rt, &popup_key(key)).is_some()
}

#[test]
fn a_select_opens_under_a_press_and_chooses_with_the_pointer() {
    let mut rt = window(nodes![select(Some(0))]);
    let trigger = read(&rt, "test/select");
    assert_eq!((trigger.role(), trigger.label(), trigger.value()), (A11yRole::ComboBox, Some("模型"), Some("Opus")));
    assert_eq!(trigger.is_expanded(), Some(false));
    assert!(!is_open(&rt, "test/select"));

    press_at(&mut rt, "test/select");
    let list = read(&rt, &popup_key("test/select"));
    assert_eq!((list.role(), list.label()), (A11yRole::ListBox, Some("模型")));
    assert_eq!(read(&rt, "test/select").is_expanded(), Some(true), "the control stays readable beside its list");
    assert_eq!(focused(&rt).as_deref(), Some("test/select#0"), "the keyboard starts at what is chosen");
    let [chosen, held, other] = [0, 1, 2].map(|index| read(&rt, &item_key("test/select", index)));
    assert_eq!(
        (chosen.role(), chosen.label(), chosen.is_selected()),
        (A11yRole::ListBoxOption, Some("Opus"), Some(true))
    );
    assert!(held.is_disabled());
    assert_eq!((other.description(), other.is_selected()), (Some("20 万"), Some(false)));

    press_at(&mut rt, "test/select#1");
    assert_eq!((sent(&mut rt), is_open(&rt, "test/select")), (vec![], true), "one that cannot be chosen");
    press_at(&mut rt, "test/select#2");
    assert_eq!((sent(&mut rt), is_open(&rt, "test/select")), (vec![choose("test/select", 2)], false));
}

#[test]
fn a_select_is_worked_with_the_keys_alone() {
    let mut rt = window(nodes![select(Some(0)), Button::new("test/after", text("好")).press("sample.go")]);
    focus(&mut rt, "test/select");
    for open in [Key::Enter, space(), Key::Down, Key::Up] {
        press_key(&mut rt, open.clone());
        assert!(is_open(&rt, "test/select"), "{open:?}");
        press_key(&mut rt, Key::Escape);
        assert!(!is_open(&rt, "test/select"), "Escape after {open:?}");
        assert_eq!(focused(&rt).as_deref(), Some("test/select"), "the keyboard is on the control again");
    }
    press_key(&mut rt, Key::Down);
    press_key(&mut rt, Key::Down);
    assert_eq!(focused(&rt).as_deref(), Some("test/select#2"), "past what cannot be chosen");
    press_key(&mut rt, Key::Enter);
    assert_eq!((sent(&mut rt), is_open(&rt, "test/select")), (vec![choose("test/select", 2)], false));
    assert_eq!(focused(&rt).as_deref(), Some("test/select"));

    press_key(&mut rt, Key::Down);
    press_key(&mut rt, Key::Text(text("h")));
    assert_eq!(focused(&rt).as_deref(), Some("test/select#2"), "typing the start of a name goes to it");
    press_outside(&mut rt);
    assert_eq!((sent(&mut rt), is_open(&rt, "test/select")), (vec![], false), "a press outside closes it");
}

#[test]
fn a_list_is_as_wide_as_its_control_and_not_narrower_than_a_popup_is() {
    let small = Select::new("test/small", text("规则"), [text("问")], 0).label_hidden();
    let mut rt = window(nodes![select(None).label_hidden(), Stack::row("test/row").child(small)]);
    for (key, least) in [("test/select", 0.0), ("test/small", 180.0)] {
        let control = element(&rt, key).rect[2];
        press_at(&mut rt, key);
        let list = element(&rt, &popup_key(key)).rect;
        assert!((list[2] - control.max(least)).abs() < 0.5, "{key}: {list:?} under one {control} wide");
        press_key(&mut rt, Key::Escape);
    }
    assert!(element(&rt, "test/small").rect[2] < 180.0, "the control itself is as wide as its words");
}

#[test]
fn a_select_that_cannot_be_used_does_not_open() {
    let mut rt = window(nodes![
        select(Some(0)).enabled(false),
        Select::new(("test/rules", 3), text("规则"), [text("问"), text("拒绝")], 0).blocked(text("由组织管理")),
        Select::new("test/must", text("环境"), [text("预发")], None).required().error(text("必填")),
    ]);
    let must = read(&rt, "test/must");
    assert!(must.is_required() && must.invalid().is_some() && must.description() == Some("必填"));
    for key in ["test/select", "test/rules#3"] {
        press_at(&mut rt, key);
        assert!(!is_open(&rt, key), "{key}");
        assert!(read(&rt, key).is_disabled(), "{key}");
    }
    assert_eq!(read(&rt, "test/rules#3").description(), Some("由组织管理"));
}

#[test]
fn the_same_list_in_many_rows_tells_which_row() {
    let row = |row| Select::new(("test/rules", row), text("规则"), [text("允许"), text("问"), text("拒绝")], 1);
    let mut rt = window(nodes![row(0), row(1), row(2)]);
    press_at(&mut rt, "test/rules#1");
    press_at(&mut rt, "test/rules#1#2");
    assert_eq!(sent(&mut rt), [choose("test/rules", 5)], "row 1 of three choices each, choice 2");
}

fn entries(menu: Menu) -> Menu {
    menu.item(MenuItem::new(text("重命名")).icon(IconName::Pencil).keys("Mod+R").press("sample.go"))
        .item(MenuItem::new(text("移到项目")).blocked(text("还没有项目")).press("sample.go"))
        .separator()
        .item(MenuItem::new(text("紧凑")).on(true).press(("test/menu", 7)))
        .item(MenuItem::new(text("删除")).danger().press("sample.go"))
}

#[test]
fn a_menu_opens_from_its_button_and_closes_with_what_was_chosen() {
    let menu = entries(Menu::new(IconButton::new("test/more", IconName::More, text("对话操作"))));
    let mut rt = window(nodes![menu.on_open(("test/opened", 0))]);
    assert_eq!(read(&rt, "test/more").is_expanded(), Some(false));
    press_at(&mut rt, "test/more");
    assert_eq!(sent(&mut rt), [choose("test/opened", 0)], "the page hears that it opens");
    let menu = read(&rt, &popup_key("test/more"));
    assert_eq!((menu.role(), menu.label()), (A11yRole::Menu, Some("对话操作")));
    let entry = |index| menu_item_key("test/more", index);
    assert_eq!(focused(&rt), Some(entry(0)));
    assert_eq!((read(&rt, &entry(0)).role(), read(&rt, &entry(0)).label()), (A11yRole::MenuItem, Some("重命名")));
    let held = read(&rt, &entry(1));
    assert_eq!((held.is_disabled(), held.description()), (true, Some("还没有项目")), "why it cannot be chosen");
    assert_eq!(read(&rt, &entry(3)).toggled(), Some(Toggled::True));

    press_key(&mut rt, Key::Down);
    assert_eq!(focused(&rt), Some(entry(0)), "opened with the pointer, the first arrow shows where the keys are");
    press_key(&mut rt, Key::Down);
    assert_eq!(focused(&rt), Some(entry(3)), "past the held entry and the line");
    press_key(&mut rt, Key::Enter);
    assert_eq!((sent(&mut rt), is_open(&rt, "test/more")), (vec![choose("test/menu", 7)], false));
    assert_eq!(focused(&rt).as_deref(), Some("test/more"));

    press_key(&mut rt, Key::Enter);
    sent(&mut rt);
    press_at(&mut rt, &entry(1));
    assert_eq!((sent(&mut rt), is_open(&rt, "test/more")), (vec![], true), "a held entry does nothing");
    press_at(&mut rt, &entry(4));
    assert_eq!((sent(&mut rt), is_open(&rt, "test/more")), (vec![GO], false));
}

#[test]
fn a_right_click_and_the_menu_key_open_the_context_menu() {
    let area = Button::new("test/row", text("对话")).press("sample.go");
    let menu = ContextMenu::new("test/context", text("对话操作"), area)
        .item(MenuItem::new(text("重命名")).press(("test/menu", 1)));
    let mut rt = window(nodes![menu]);
    let (x, y) = rt.find("test/row").expect("the row");
    rt.pointer_move(x, y);
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    settle(&mut rt);
    let [left, top, ..] = element(&rt, &popup_key("test/context")).rect;
    assert!((left - x).abs() < 1.0 && (top - y).abs() < 1.0, "at the pointer {x} {y}, not at {left} {top}");
    press_at(&mut rt, &menu_item_key("test/context", 0));
    assert_eq!((sent(&mut rt), is_open(&rt, "test/context")), (vec![choose("test/menu", 1)], false));

    focus(&mut rt, "test/row");
    press_key(&mut rt, Key::ContextMenu);
    assert!(is_open(&rt, "test/context"), "the menu key on what is in it");
    press_key(&mut rt, Key::Escape);
    assert!(!is_open(&rt, "test/context"));
    assert_eq!(focused(&rt).as_deref(), Some("test/row"));
}

fn popover() -> Popover {
    Popover::new(Button::new("test/info", text("会话信息")))
        .title(text("用量"))
        .children(nodes![Button::new("test/inside", text("查看")).press("sample.go")])
}

#[test]
fn a_popover_shows_its_nodes_beside_the_page() {
    let mut rt = window(nodes![popover(), Button::new("test/after", text("好")).press(("test/after", 0))]);
    assert!(shown(&rt, "test/inside").is_none());
    press_at(&mut rt, "test/info");
    let panel = read(&rt, &popup_key("test/info"));
    assert_eq!((panel.role(), panel.label(), panel.is_modal()), (A11yRole::Dialog, Some("用量"), false));
    press_at(&mut rt, "test/inside");
    assert_eq!((sent(&mut rt), is_open(&rt, "test/info")), (vec![GO], true), "it stays open");
    press_key(&mut rt, Key::Escape);
    assert!(!is_open(&rt, "test/info"));

    focus(&mut rt, "test/info");
    press_key(&mut rt, Key::Enter);
    assert_eq!(focused(&rt).as_deref(), Some("test/inside"), "opened with the keys, they go into it");
    press_key(&mut rt, Key::Escape);
    assert_eq!(focused(&rt).as_deref(), Some("test/info"));
    press_at(&mut rt, "test/info");
    press_outside(&mut rt);
    assert!(!is_open(&rt, "test/info"), "a press outside closes it");

    show(&mut rt, nodes![popover().closes_on_press()]);
    press_at(&mut rt, "test/info");
    press_at(&mut rt, "test/inside");
    assert_eq!((sent(&mut rt), is_open(&rt, "test/info")), (vec![GO], false), "a press in it closes it");

    // One button in it leads away; the others leave it as it is.
    let ways = [("test/away", 0), ("test/on", 1)];
    let button = |(key, index)| IconButton::new(key, IconName::X, text("去")).press((key, index));
    let [away, on] = ways.map(button);
    show(&mut rt, nodes![popover().children(nodes![away.closes("test/info"), on])]);
    press_at(&mut rt, "test/info");
    press_at(&mut rt, "test/on");
    assert_eq!((sent(&mut rt), is_open(&rt, "test/info")), (vec![choose("test/on", 1)], true));
    press_at(&mut rt, "test/away");
    assert_eq!((sent(&mut rt), is_open(&rt, "test/info")), (vec![choose("test/away", 0)], false));
}

#[test]
fn a_page_can_hold_a_popover_open_itself() {
    let held = |is_open| popover().open(is_open, ("test/toggle", 0));
    let mut rt = window(nodes![held(false)]);
    press_at(&mut rt, "test/info");
    assert_eq!((sent(&mut rt), is_open(&rt, "test/info")), (vec![choose("test/toggle", 0)], false));
    show(&mut rt, nodes![held(true)]);
    assert!(is_open(&rt, "test/info"));
    press_key(&mut rt, Key::Escape);
    assert_eq!((sent(&mut rt), is_open(&rt, "test/info")), (vec![choose("test/toggle", 0)], true));
}

#[test]
fn a_popup_whose_control_left_the_page_does_not_come_back_open() {
    let mut rt = window(nodes![select(None), popover()]);
    press_at(&mut rt, "test/select");
    show(&mut rt, nodes![popover()]);
    show(&mut rt, nodes![select(None), popover()]);
    assert!(!is_open(&rt, "test/select"));
}

#[test]
fn a_tooltip_is_read_with_what_it_explains() {
    let badge = Badge::new("test/badge", text("7 天额度"));
    let mut rt = window(nodes![Tooltip::new(badge, text("16:40 重置")), Button::new("test/after", text("好"))]);
    let (x, y) = rt.find("test/badge").expect("the badge");
    rt.pointer_move(x, y);
    for _ in 0..90 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.help_tooltip().map(|(words, _)| words), Some("16:40 重置"));
}

fn dialog() -> Dialog {
    Dialog::new("test/dialog", text("新建项目"))
        .description(text("放在哪个文件夹？"))
        .children(nodes![TextField::new("test/name", text("名称"), text(""))])
        .footer(nodes![
            Button::ghost("test/cancel", text("取消")).press("sample.cancel"),
            Button::primary("test/save", text("保存")).press("sample.go"),
        ])
}

#[test]
fn a_dialog_keeps_the_keyboard_and_gives_it_back() {
    let opener = || Button::new("test/open", text("新建")).press("sample.go");
    let mut rt = window(nodes![opener()]);
    focus(&mut rt, "test/open");
    show(&mut rt, nodes![opener(), dialog().close(("test/close", 0))]);
    let panel = read(&rt, "test/dialog");
    assert_eq!((panel.role(), panel.label()), (A11yRole::Dialog, Some("新建项目")));
    assert_eq!((panel.description(), panel.is_modal()), (Some("放在哪个文件夹？"), true));
    assert_eq!(focused(&rt).as_deref(), Some("test/name"), "at its first field");
    let mut reached = stops(&mut rt);
    reached.sort();
    assert_eq!(reached, ["test/cancel", "test/dialog:close", "test/name", "test/save"], "nothing behind it");

    press_at(&mut rt, "test/open");
    assert_eq!(sent(&mut rt), [choose("test/close", 0)], "a press on the page behind only closes it");
    press_key(&mut rt, Key::Escape);
    press_at(&mut rt, "test/dialog:close");
    assert_eq!(sent(&mut rt), [choose("test/close", 0), choose("test/close", 0)]);
    press_at(&mut rt, "test/save");
    assert_eq!(sent(&mut rt), [GO]);

    show(&mut rt, nodes![opener()]);
    assert_eq!(focused(&rt).as_deref(), Some("test/open"), "where it was before");
}

#[test]
fn a_dialog_with_something_going_on_cannot_be_left() {
    let mut rt = window(nodes![dialog()]);
    press_key(&mut rt, Key::Escape);
    press_outside(&mut rt);
    press_at(&mut rt, "test/dialog:close");
    assert_eq!(sent(&mut rt), []);
    assert!(read(&rt, "test/dialog:close").is_disabled());
}

#[test]
fn a_list_in_a_dialog_opens_over_it_and_closes_alone() {
    let mut rt = window(nodes![dialog().children(nodes![select(Some(0))]).close(("test/close", 0))]);
    press_at(&mut rt, "test/select");
    assert!(is_open(&rt, "test/select"));
    press_at(&mut rt, "test/select#2");
    assert_eq!(sent(&mut rt), [choose("test/select", 2)]);
    press_at(&mut rt, "test/select");
    press_key(&mut rt, Key::Escape);
    assert_eq!((sent(&mut rt), is_open(&rt, "test/select")), (vec![], false), "only the list");
    press_key(&mut rt, Key::Escape);
    assert_eq!(sent(&mut rt), [choose("test/close", 0)], "then the dialog");
}

#[test]
fn a_dialog_higher_than_the_window_scrolls() {
    let many = (0..60).map(|index| Text::new(format!("test/line{index}"), text("一行")).into()).collect();
    let mut rt = window(nodes![dialog().children(many).close("sample.cancel")]);
    let panel = element(&rt, "test/dialog").rect;
    assert!(panel[1] >= 23.5 && panel[1] + panel[3] <= WINDOW.1 - 23.5, "{panel:?}");
    let save = element(&rt, "test/save").rect;
    assert!(save[1] + save[3] <= panel[1] + panel[3], "its buttons stay in sight: {save:?}");
    let line = element(&rt, "test/line0").rect[1];
    rt.wheel(panel[0] + panel[2] / 2.0, panel[1] + panel[3] / 2.0, -200.0);
    settle(&mut rt);
    assert!(element(&rt, "test/line0").rect[1] < line, "the wheel scrolls what is in it");
}

/// However high a picture or low the window is: all of it is seen, in its proportions, and never larger than it is.
#[test]
fn a_large_picture_is_seen_whole() {
    let large = |size: (u32, u32)| {
        let pixels = picture(size.0 / 10, size.1 / 10);
        let large = PictureDialog::new("test/large", text("首页.png"), pixels, size);
        nodes![large.caption("一行说明").close(("test/close", 0))]
    };
    let place = |rt: &Runtime<Window>| {
        let shown = rt.elements().into_iter().find(|info| info.role == "img").expect("the picture");
        assert_eq!(shown.label.as_deref(), Some("首页.png"));
        shown.rect
    };
    let mut rt = window(large((3000, 1500)));
    let panel = read(&rt, "test/large");
    assert_eq!((panel.role(), panel.label()), (A11yRole::Dialog, Some("首页.png")));
    assert_eq!(panel.description(), Some("一行说明"));
    let [left, top, width, height] = place(&rt);
    assert_eq!((width, height), (598.0, 299.0), "as wide as the panel lets it be");
    let [across, down, wide, high] = element(&rt, "test/large").rect;
    assert!(left > across && top > down && left + width < across + wide && top + height < down + high);

    show(&mut rt, large((900, 4500)));
    let [_, top, width, height] = place(&rt);
    let [_, down, _, high] = element(&rt, "test/large").rect;
    assert!((width * 5.0 - height).abs() < 1.0, "{width} by {height}");
    assert!(height > WINDOW.1 * 0.7 && top + height < down + high && down + high <= WINDOW.1, "{height} from {top}");

    show(&mut rt, large((60, 40)));
    let [.., width, height] = place(&rt);
    assert_eq!((width, height), (60.0, 40.0), "a small one is as large as it is");
    press_key(&mut rt, Key::Escape);
    assert_eq!(sent(&mut rt), [choose("test/close", 0)]);
}

/// It opens by itself, over whatever the user was about to do.
#[test]
fn a_guide_says_how_far_each_step_is_and_is_left_by_its_own_ways_alone() {
    let guide = |states: [GuideStepState; 3], said: Option<&str>| {
        let steps = ["登录账号", "选择模型", "打开项目"].into_iter().zip(states);
        let steps = steps.map(|(words, state)| GuideStep::new(text(words), state)).collect();
        nodes![
            Guide::new("test/guide", text("欢迎"), steps)
                .description(text("三步开始"))
                .close(("test/close", 0))
                .children(
                    said.map(|said| InlineNotice::new("test/said", Tone::Danger, text(said)).into())
                        .into_iter()
                        .collect()
                )
                .footer(nodes![
                    Button::primary("test/go", text("登录")).wide().press("sample.go"),
                    Button::ghost("test/skip", text("跳过")).press("sample.cancel"),
                ])
        ]
    };
    let steps = |rt: &Runtime<Window>| {
        [0, 1, 2].map(|index| read(rt, &guide_step_key("test/guide", index)).label().unwrap_or_default().to_owned())
    };
    let first = [GuideStepState::Now, GuideStepState::Later, GuideStepState::Later];
    let mut rt = window(guide(first, Some("在浏览器中登录")));
    let card = read(&rt, "test/guide");
    assert_eq!((card.role(), card.label(), card.description()), (A11yRole::Dialog, Some("欢迎"), Some("三步开始")));
    assert_eq!(steps(&rt), ["登录账号 进行中", "选择模型", "打开项目"]);
    let across = |key: &str| {
        let [left, _, width, _] = element(&rt, key).rect;
        (left + width / 2.0, width)
    };
    let ((go, card_wide), (said, said_wide), (skip, _)) = (across("test/go"), across("test/said"), across("test/skip"));
    assert!((said_wide - card_wide).abs() < 1.0, "{said_wide} of {card_wide}: what is said has the whole card");
    assert!((said - go).abs() < 1.0 && (skip - go).abs() < 1.0, "each in the middle: {said}, {skip} and {go}");
    let [_, top, _, height] = element(&rt, "test/said").rect;
    let last = element(&rt, &guide_step_key("test/guide", 2)).rect;
    assert!(last[1] + last[3] <= top && top + height <= element(&rt, "test/go").rect[1], "between them");

    // The keyboard is on none of its buttons, and a press beside it is not one of them either.
    assert_eq!(focused(&rt), Some(guide_card_key("test/guide")));
    press_key(&mut rt, Key::Enter);
    press_outside(&mut rt);
    assert_eq!(sent(&mut rt), []);
    press_key(&mut rt, Key::Tab);
    assert_eq!(focused(&rt).as_deref(), Some("test/go"));
    press_key(&mut rt, Key::Enter);
    press_at(&mut rt, "test/skip");
    press_key(&mut rt, Key::Escape);
    assert_eq!(
        sent(&mut rt),
        [UiIntent::Command("sample.go"), UiIntent::Command("sample.cancel"), choose("test/close", 0)]
    );

    show(&mut rt, guide([GuideStepState::Done, GuideStepState::Now, GuideStepState::Later], None));
    assert_eq!(steps(&rt), ["登录账号 已完成", "选择模型 进行中", "打开项目"]);

    // What comes to be said meanwhile takes nothing from whoever is at a button.
    let mut rt = window(guide(first, None));
    press_key(&mut rt, Key::Tab);
    assert_eq!(focused(&rt).as_deref(), Some("test/go"));
    show(&mut rt, guide(first, Some("没有打开浏览器")));
    assert_eq!(focused(&rt).as_deref(), Some("test/go"));
    press_key(&mut rt, Key::Enter);
    press_at(&mut rt, "test/go");
    assert_eq!(sent(&mut rt), [UiIntent::Command("sample.go"); 2]);
}

#[test]
fn a_question_starts_at_the_safe_answer() {
    let question = || {
        AlertDialog::new("test/alert", text("删除？"), text("不能恢复。"))
            .confirm(text("删除"), "sample.go")
            .cancel(("test/leave", 0))
            .danger()
    };
    let mut rt = window(nodes![question()]);
    let panel = read(&rt, "test/alert");
    assert_eq!((panel.role(), panel.description()), (A11yRole::AlertDialog, Some("不能恢复。")));
    assert_eq!(focused(&rt).as_deref(), Some("test/alert:cancel"));
    press_key(&mut rt, Key::Enter);
    press_key(&mut rt, Key::Escape);
    press_outside(&mut rt);
    assert_eq!(sent(&mut rt), [choose("test/leave", 0); 3]);
    press_at(&mut rt, "test/alert:confirm");
    assert_eq!(sent(&mut rt), [GO]);

    show(&mut rt, nodes![question().busy(true).error(text("正在使用中"))]);
    press_at(&mut rt, "test/alert:confirm");
    assert_eq!(sent(&mut rt), [], "it is being done");
    let alert = rt.elements().into_iter().find(|info| info.role == "alert").expect("the reason");
    assert_eq!(alert.label.as_deref(), Some("正在使用中"));
}

#[test]
fn a_consent_is_answered_with_its_buttons() {
    let asked = || {
        let items = vec![ConsentItem::new(text("读取下载文件夹")).icon(IconName::Folder).risk(Risk::Mid)];
        ConsentDialog::new("test/consent", text("允许？"), items).allow("sample.go").deny(("test/deny", 0))
    };
    let mut rt = window(nodes![asked()]);
    assert_eq!(focused(&rt).as_deref(), Some("test/consent:deny"));
    press_outside(&mut rt);
    assert_eq!(sent(&mut rt), [], "a press outside is no answer");
    press_key(&mut rt, Key::Escape);
    press_at(&mut rt, "test/consent:allow");
    assert_eq!(sent(&mut rt), [choose("test/deny", 0), GO]);
    let words = rt.elements().into_iter().filter_map(|info| info.text).collect::<Vec<_>>();
    assert!(words.iter().any(|words| words == "读取下载文件夹"), "{words:?}");

    show(&mut rt, nodes![asked().busy(true)]);
    press_key(&mut rt, Key::Escape);
    press_at(&mut rt, "test/consent:deny");
    press_at(&mut rt, "test/consent:allow");
    assert_eq!(sent(&mut rt), [], "the answer is on its way");
}

#[test]
fn a_sheet_stands_at_the_edge_of_the_window() {
    let sheet = |sheet: Sheet| sheet.children(nodes![Text::new("test/text", text("内容"))]).close(("test/close", 0));
    let mut rt = window(nodes![sheet(Sheet::new("test/sheet", text("运行记录")))]);
    let panel = element(&rt, "test/sheet").rect;
    assert_eq!(panel, [WINDOW.0 - 400.0, 0.0, 400.0, WINDOW.1]);
    assert_eq!(read(&rt, "test/sheet").label(), Some("运行记录"));
    press_point(&mut rt, 40.0, 400.0);
    press_key(&mut rt, Key::Escape);
    press_at(&mut rt, "test/sheet:close");
    assert_eq!(sent(&mut rt), [choose("test/close", 0); 3]);
    show(&mut rt, nodes![sheet(Sheet::new("test/sheet", text("运行记录")).at_left())]);
    assert_eq!(element(&rt, "test/sheet").rect[0], 0.0);
}

#[test]
fn the_last_four_toasts_are_shown_and_the_page_stays_usable() {
    let toast = |index: usize| Toast::new(format!("test/toast{index}"), ToastLook::Success, format!("第 {index} 条"));
    let failed = Toast::new("test/failed", ToastLook::Error, text("登录失败")).action(text("重试"), "sample.go");
    assert_eq!((toast(0).seconds(), failed.seconds()), (Some(4), None), "a failure with a way out stays");
    let mut toasts: Vec<Toast> = (0..4).map(toast).collect();
    toasts.push(failed);
    let mut rt = window(nodes![
        Button::new("test/page-button", text("好")).press(("test/page-button", 0)),
        Toasts::new("test/toasts", toasts)
    ]);
    assert!(shown(&rt, "test/toast0").is_none(), "the oldest gives way");
    assert!(shown(&rt, "test/toast1").is_some());
    let last = element(&rt, "test/failed").rect;
    assert_eq!([last[0] + last[2], last[1] + last[3]], [WINDOW.0 - 24.0, WINDOW.1 - 24.0], "in the corner");
    assert_eq!(
        (read(&rt, "test/failed").role(), read(&rt, "test/failed").label()),
        (A11yRole::Status, Some("登录失败"))
    );
    press_at(&mut rt, "test/failed:action");
    press_at(&mut rt, "test/page-button");
    assert_eq!(sent(&mut rt), [GO, choose("test/page-button", 0)]);
}

fn found(active: usize) -> CommandPalette {
    let sends = PaletteSends {
        open: UiIntent::Command("sample.open"),
        steps: [UiIntent::Command("sample.up"), UiIntent::Command("sample.down")],
        over: "test/over",
        retry: UiIntent::Command("sample.retry"),
        close: UiIntent::Command("sample.close"),
    };
    let row = |group, label: &str, place: &str| {
        let item = PaletteItem::new(group, IconName::Message, label);
        PaletteItem { place: Some(text(place)), end: Some(text("昨天")), ..item }
    };
    let rows = vec![row(PaletteGroup::Chats, "周报", "小狗"), row(PaletteGroup::Files, "周报.md", "docs")];
    CommandPalette::new("test/search", "周报", sends).rows(rows).active(active)
}

#[test]
fn the_search_takes_letters_arrows_and_return_in_its_field() {
    let opener = || Button::new("test/open", text("搜索")).press("sample.go");
    let mut rt = window(nodes![opener()]);
    focus(&mut rt, "test/open");
    show(&mut rt, nodes![opener(), found(1)]);
    assert_eq!(focused(&rt).as_deref(), Some("test/search"));
    let row = |index| read(&rt, &palette_row_key("test/search", index));
    assert_eq!([0, 1].map(|index| row(index).is_selected()), [Some(false), Some(true)]);
    assert_eq!(row(0).label(), Some("周报, 小狗, 昨天"));
    let words = |rt: &Runtime<Window>, words: &str| {
        let elements = rt.elements();
        elements.into_iter().any(|info| info.text.as_deref() == Some(words))
    };
    assert!(words(&rt, "对话") && words(&rt, "项目文件"), "each group has its name");
    for key in [Key::Up, Key::Down, Key::Enter, Key::Escape] {
        press_key(&mut rt, key);
    }
    let expected = ["sample.up", "sample.down", "sample.open", "sample.close"].map(UiIntent::Command);
    assert_eq!(sent(&mut rt), expected);
    press_outside(&mut rt);
    assert_eq!(sent(&mut rt), [UiIntent::Command("sample.close")]);
    show(&mut rt, nodes![opener()]);
    assert_eq!(focused(&rt).as_deref(), Some("test/open"), "where it was before");
}

/// The pointer chooses what it moves over; a press opens it.
#[test]
fn the_search_follows_a_pointer_that_moves() {
    let mut rt = window(nodes![found(0)]);
    let (x, y) = rt.find(&palette_row_key("test/search", 1)).expect("the second entry");
    rt.pointer_move(x, y);
    settle(&mut rt);
    assert_eq!(sent(&mut rt), [choose("test/over", 1)]);
    show(&mut rt, nodes![found(1)]);
    rt.pointer_move(x + 1.0, y);
    settle(&mut rt);
    assert_eq!(sent(&mut rt), [], "it is chosen already");
    press_at(&mut rt, &palette_row_key("test/search", 1));
    assert_eq!(sent(&mut rt), [choose("test/search", 1)]);
}

/// A part that could not be searched takes nothing from what the others found.
#[test]
fn a_search_that_is_not_whole_says_so_below_what_it_found() {
    let mut rt = window(nodes![found(0).state(PaletteState::Failed { is_busy: false })]);
    let said = |rt: &Runtime<Window>| {
        let mut elements = rt.elements().into_iter();
        elements.find(|info| info.text.as_deref() == Some("没能搜索项目文件")).map(|info| info.rect[1])
    };
    let (_, last) = rt.find(&palette_row_key("test/search", 1)).expect("the last entry");
    assert!(said(&rt) > Some(last));
    press_at(&mut rt, "test/search:retry");
    assert_eq!(sent(&mut rt), [UiIntent::Command("sample.retry")]);
    for state in [PaletteState::Searching, PaletteState::Nothing] {
        show(&mut rt, nodes![found(0).state(state)]);
        assert_eq!(said(&rt), None);
    }
}

#[test]
fn a_search_without_entries_says_why() {
    let states = [
        (PaletteState::Start, "输入以搜索"),
        (PaletteState::Searching, "正在搜索…"),
        (PaletteState::Nothing, "没有找到匹配的内容"),
        (PaletteState::Failed { is_busy: false }, "没能搜索项目文件"),
    ];
    for (state, words) in states {
        let mut rt = window(nodes![found(0).rows(Vec::new()).state(state)]);
        assert!(rt.elements().into_iter().any(|info| info.text.as_deref() == Some(words)), "{words}");
        if matches!(state, PaletteState::Failed { .. }) {
            press_at(&mut rt, "test/search:retry");
            assert_eq!(sent(&mut rt), [UiIntent::Command("sample.retry")]);
        }
    }
}
