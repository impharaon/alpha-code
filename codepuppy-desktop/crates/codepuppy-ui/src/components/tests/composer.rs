//! The composer: the text with what stands over, in and under it, and the panels and lists it opens.

use super::super::item::item_key;
use super::*;
use crate::theme::Tone;

const TEXT: &str = "test/text";
const TIER: &str = "test/tier";
const TIERS: &str = "test/tiers";
const ASK: &str = "test/ask-all";
const OFFERS: &str = "test/offers";

fn tiers(is_under: bool) -> ComposerPanel {
    let chip = ComposerChip::tier(TIER, TierLook::Auto, text("自动")).name(text("会话权限"));
    let rows = [
        ChoiceEntry::Title(text("会话权限").into(), None),
        ChoiceRow::new(text("只读")).mark(TierLook::ReadOnly).detail(text("不会改动文件")).into(),
        ChoiceRow::new(text("询问")).mark(TierLook::Ask).enabled(false).into(),
        ChoiceRow::new(text("自动")).mark(TierLook::Auto).into(),
        ChoiceRow::new(text("全部批准")).mark(TierLook::Unsandboxed).asks(ASK).into(),
    ];
    let menu = ChoiceMenu::new(TIERS, text("会话权限"), rows, 2).in_panel(TIER);
    ComposerPanel::new(chip, TEXT).least(300).under(is_under).children(nodes![menu])
}

fn models() -> ComposerPanel {
    let search = SearchField::new("test/search", text("搜索模型"), String::new()).in_panel();
    let chip = ComposerChip::new("test/model", text("Opus")).cut().arrow();
    let rows = ["Opus", "Haiku"].map(|name| ChoiceRow::new(text(name)).id(name.to_lowercase()));
    let more = [ChoiceRow::action(text("添加供应商"), GO)];
    ComposerPanel::new(chip, TEXT)
        .side(PanelSide::End)
        .least(360)
        .head(nodes![search])
        .children(nodes![ChoiceMenu::new("test/models", text("模型"), rows, 0)])
        .foot(nodes![ChoiceMenu::new("test/models-more", text("更多"), more, None)])
}

fn composer(is_first: bool) -> ComposerSurface {
    let add = ComposerChip::icon_only("test/add", ComposerIcon::Add, text("添加")).press("sample.add");
    let send = SendButton::new("test/send", text("发送"), SendState::Ready).press(GO);
    let folder = ComposerChip::new("test/folder", text("项目")).icon(ComposerIcon::Folder).in_tray().press(GO);
    ComposerSurface::new(TEXT, text("输入消息"), "")
        .placeholder(text("问点什么"))
        .tools(nodes![add, tiers(is_first)])
        .tools_end(nodes![models(), send])
        .tray(nodes![ComposerTray::new("test/tray", nodes![folder])])
}

/// The page with `composer` low enough for what opens over it.
fn page(composer: ComposerSurface) -> Vec<Node> {
    let room = Stack::column("test/room").padding([200, 0, 200, 0]);
    let ask = AlertDialog::new(ASK, text("开启全部批准？"), text("不再询问。")).confirm(text("开启"), "sample.all");
    nodes![room, composer, ask.cancel("sample.kept").asked()]
}

fn is_open(rt: &Runtime<Window>, key: &str) -> bool {
    shown(rt, &popup_key(key)).is_some()
}

fn edges(rt: &Runtime<Window>, key: &str) -> [f32; 4] {
    let [x, y, width, height] = element(rt, key).rect;
    [x, y, x + width, y + height]
}

fn assert_near(is: f32, should: f32, what: &str) {
    assert!((is - should).abs() < 0.6, "{what}: {is} instead of {should}");
}

#[test]
fn a_panel_stands_over_the_whole_composer_and_on_the_first_page_under_it() {
    let mut rt = window(page(composer(false)));
    let [left, top, ..] = edges(&rt, "test/text:place");
    let send = edges(&rt, "test/send");
    press_at(&mut rt, TIER);
    let tiers = edges(&rt, &popup_key(TIER));
    assert_near(tiers[0], left + 45.0, "its left edge is that of the level");
    assert_near(tiers[3], top - 6.0, "it ends over the composer");
    assert!(tiers[2] - tiers[0] >= 300.0);
    press_key(&mut rt, Key::Escape);

    press_at(&mut rt, "test/model");
    let models = edges(&rt, &popup_key("test/model"));
    assert_near(models[2], send[2], "its right edge is that of the round button");
    assert_near(models[3], top - 6.0, "it ends over the composer");
    assert_near(models[2] - models[0], 360.0, "it is as wide as it is at least");

    let mut rt = window(page(composer(true)));
    press_at(&mut rt, TIER);
    let [.., bottom] = edges(&rt, "test/text:place");
    assert_near(edges(&rt, &popup_key(TIER))[1], bottom + 6.0, "under the tray");
}

#[test]
fn a_panel_is_as_high_as_what_is_in_it_and_scrolls_when_that_is_too_much() {
    let is_as_high = |rt: &Runtime<Window>, key: &str, last: &str, what: &str| {
        assert_near(edges(rt, &popup_key(key))[3] - edges(rt, last)[3], 7.0, what);
    };
    for is_first in [false, true] {
        let mut rt = window(page(composer(is_first)));
        for (key, last) in [(TIER, "test/tiers#3"), ("test/model", "test/models-more#0")] {
            press_at(&mut rt, key);
            is_as_high(&rt, key, last, &format!("{key} of the first page: {is_first}"));
            press_key(&mut rt, Key::Escape);
        }
    }
    let searched = |count: usize| {
        let rows = (0..count).map(|index| ChoiceRow::new(text(&format!("模型 {index}"))));
        let menu = ChoiceMenu::new("test/models", text("模型"), rows, 0);
        let search =
            SearchField::new("test/search", text("搜索模型"), "一个很长的模型名字，搜的时候写了很多字").in_panel();
        page(composer(false).tools_end(nodes![models().head(nodes![search]).children(nodes![menu]).foot(nodes![])]))
    };
    let mut rt = window(searched(2));
    press_at(&mut rt, "test/model");
    is_as_high(&rt, "test/model", "test/models#1", "with much in its search");
    let mut rt = window(searched(60));
    press_at(&mut rt, "test/model");
    let popup = edges(&rt, &popup_key("test/model"));
    assert!(popup[1] >= 0.0 && edges(&rt, "test/search")[1] > popup[1], "its head stays in the window: {popup:?}");
    assert!(edges(&rt, "test/models#59")[3] > popup[3], "its last rows are scrolled to");
}

#[test]
fn a_panel_of_a_given_width_breaks_longer_words_and_can_have_its_first_row_marked() {
    let rows = |note: &str| {
        let rows = ["添加附件", "计划模式"].map(|name| ChoiceRow::action(text(name), GO).note(text(note)));
        ChoiceMenu::new("test/adds", text("添加"), rows, None)
    };
    let add = || ComposerChip::icon_only("test/add", ComposerIcon::Add, text("添加"));
    let panel = |note: &str| ComposerPanel::new(add(), TEXT).wide(340).children(nodes![rows(note)]);
    let opened = |panel: ComposerPanel| {
        let mut rt = window(page(composer(false).tools(nodes![panel])));
        press_at(&mut rt, "test/add");
        rt
    };
    for note in ["短", "选择图片、PDF 或者别的什么文件，和这条消息一起发出去，发完还能在对话里找到它"]
    {
        let rt = opened(panel(note));
        let popup = edges(&rt, &popup_key("test/add"));
        assert_near(popup[2] - popup[0], 340.0, note);
        assert_near(popup[3] - edges(&rt, "test/adds#1")[3], 7.0, note);
    }
    let mut rt = opened(panel("短").marks_first());
    assert_eq!(focused(&rt).as_deref(), Some("test/adds#0"));
    press_key(&mut rt, Key::Enter);
    assert_eq!(sent(&mut rt), vec![GO], "Return takes it at once");
}

#[test]
fn the_arrow_keys_go_round_the_choices_of_a_panel_and_return_chooses() {
    let mut rt = window(page(composer(false)));
    focus(&mut rt, TIER);
    let chip = read(&rt, TIER);
    assert_eq!((chip.role(), chip.label(), chip.is_expanded()), (A11yRole::Button, Some("会话权限"), Some(false)));
    press_key(&mut rt, Key::Enter);
    assert_eq!(read(&rt, TIER).is_expanded(), Some(true));
    assert_eq!(focused(&rt).as_deref(), Some("test/tiers#0"), "the keyboard is in it");
    let [read_only, ask, auto] = [0, 1, 2].map(|index| read(&rt, &item_key(TIERS, index)));
    assert_eq!((read_only.label(), read_only.description()), (Some("只读"), Some("不会改动文件")));
    assert_eq!((read_only.toggled(), auto.toggled()), (Some(Toggled::False), Some(Toggled::True)));
    assert_eq!((read_only.role(), ask.is_disabled()), (A11yRole::MenuItemRadio, true));

    let mut path = Vec::new();
    for key in [Key::Down, Key::Down, Key::Down, Key::Up, Key::Home, Key::End] {
        press_key(&mut rt, key);
        path.extend(focused(&rt));
    }
    let [first, auto, all] = [0, 2, 3].map(|index| item_key(TIERS, index));
    assert_eq!(path, [&auto, &all, &first, &all, &first, &all].map(String::clone), "past what cannot be chosen");

    press_key(&mut rt, Key::Escape);
    assert!(!is_open(&rt, TIER));
    assert_eq!((focused(&rt).as_deref(), sent(&mut rt)), (Some(TIER), vec![]), "back on the chip");
    press_key(&mut rt, Key::Enter);
    press_key(&mut rt, Key::Enter);
    assert_eq!((is_open(&rt, TIER), sent(&mut rt)), (false, vec![choose(TIERS, 0)]));
    assert_eq!(focused(&rt).as_deref(), Some(TIER));
}

#[test]
fn a_choice_that_asks_first_is_sent_only_when_the_question_is_answered() {
    let mut rt = window(page(composer(false)));
    press_at(&mut rt, TIER);
    press_at(&mut rt, "test/tiers#3");
    assert_eq!((is_open(&rt, TIER), sent(&mut rt)), (false, vec![]), "nothing is chosen yet");
    assert_eq!(read(&rt, ASK).role(), A11yRole::AlertDialog);
    let cancel = focused(&rt).expect("the keyboard is in the question");
    assert_eq!(read(&rt, &cancel).label(), Some("取消"), "not on what allows everything");
    press_key(&mut rt, Key::Escape);
    assert!(shown(&rt, ASK).is_none());
    assert_eq!(sent(&mut rt), vec![UiIntent::Command("sample.kept")]);
    assert_eq!(focused(&rt).as_deref(), Some(TIER));

    press_at(&mut rt, TIER);
    press_at(&mut rt, "test/tiers#3");
    press_key(&mut rt, Key::Tab);
    press_key(&mut rt, Key::Enter);
    assert_eq!((shown(&rt, ASK).is_none(), sent(&mut rt)), (true, vec![UiIntent::Command("sample.all")]));
}

#[test]
fn the_models_are_searched_first_and_the_arrow_goes_down_to_them() {
    let mut rt = window(page(composer(false)));
    press_at(&mut rt, "test/model");
    assert_eq!(focused(&rt).as_deref(), Some("test/search"));
    let mut path = Vec::new();
    for key in [Key::Down, Key::Down, Key::Down, Key::Down] {
        press_key(&mut rt, key);
        path.extend(focused(&rt));
    }
    assert_eq!(path, ["test/models#0", "test/models#1", "test/models-more#0", "test/models#0"], "and to the foot");
    press_at(&mut rt, "test/models#1");
    assert_eq!((is_open(&rt, "test/model"), sent(&mut rt)), (false, vec![choose("test/models", 1)]));
    assert_eq!(read(&rt, "test/model").label(), Some("Opus"));

    press_at(&mut rt, "test/model");
    press_point(&mut rt, WINDOW.0 - 4.0, WINDOW.1 - 4.0);
    assert!(!is_open(&rt, "test/model"), "a press outside closes it");
}

#[test]
fn a_page_that_keeps_a_panel_open_is_told_when_it_is_to_close() {
    let panel = |is_open| page(composer(false).tools(nodes![tiers(false).open(is_open, "sample.toggle")]));
    let mut rt = window(panel(false));
    press_at(&mut rt, TIER);
    assert_eq!((is_open(&rt, TIER), sent(&mut rt)), (false, vec![UiIntent::Command("sample.toggle")]));
    show(&mut rt, panel(true));
    assert!(is_open(&rt, TIER));
    press_key(&mut rt, Key::Escape);
    assert_eq!((is_open(&rt, TIER), sent(&mut rt)), (true, vec![UiIntent::Command("sample.toggle")]));
}

fn offer_list(marked: usize, is_empty: bool) -> OfferList {
    let row = |index: usize| {
        let row = OfferRow::new(OfferIcon::Command, format!("/command-{index}"), OfferLook::Typed);
        row.detail("做一件事").enabled(index != 1)
    };
    let groups = vec![
        OfferGroup::new(text("命令"), (0..2).map(row).collect()),
        OfferGroup::new(text("技能"), (2..30).map(row).collect()),
    ];
    let groups = if is_empty { Vec::new() } else { groups };
    OfferList::new(OFFERS, text("命令"), TEXT, groups, marked).hint(text("输入 @ 引用上下文"))
}

fn offers(marked: usize, is_empty: bool) -> Vec<Node> {
    let list = nodes![offer_list(marked, is_empty)];
    page(composer(false).active(Some(offer_row_key(OFFERS, marked))).list(list))
}

#[test]
fn the_list_of_a_typed_sign_is_read_from_the_text_and_follows_its_mark() {
    let mut rt = window(page(composer(false)));
    focus(&mut rt, TEXT);
    show(&mut rt, offers(0, false));
    assert_eq!(focused(&rt).as_deref(), Some(TEXT), "the keyboard stays in the text");
    let list = read(&rt, OFFERS);
    assert_eq!((list.role(), list.label()), (A11yRole::ListBox, Some("命令")));
    let [left, top, right, _] = edges(&rt, "test/text:place");
    let place = edges(&rt, OFFERS);
    assert_near(place[0], left + 10.0, "in from the composer");
    assert_near(place[2], right - 10.0, "in from the composer");
    assert_near(place[3], top - 6.0, "over it");
    let active = |rt: &Runtime<Window>| {
        let tree = rt.accessibility_tree();
        let mut texts = tree.nodes.iter().filter(|(_, node)| node.author_id() == Some(TEXT));
        let active = texts.find_map(|(_, node)| node.active_descendant()).expect("what Return picks");
        tree.nodes.iter().find(|(id, _)| *id == active).and_then(|(_, node)| node.author_id().map(str::to_owned))
    };
    assert_eq!(active(&rt).as_deref(), Some("test/offers#0"));
    assert_eq!(read(&rt, "test/offers#0").is_selected(), Some(true));
    assert!(read(&rt, "test/offers#1").is_disabled());

    let is_in_view = |rt: &Runtime<Window>, index| {
        let [_, top, _, bottom] = edges(rt, &offer_row_key(OFFERS, index));
        top >= place[1] - 0.5 && bottom <= place[3] + 0.5
    };
    assert!(is_in_view(&rt, 0) && !is_in_view(&rt, 28));
    show(&mut rt, offers(28, false));
    assert!(is_in_view(&rt, 28), "the mark comes into view");
    assert_eq!(active(&rt).as_deref(), Some("test/offers#28"));

    press_at(&mut rt, "test/offers#27");
    assert_eq!((sent(&mut rt), focused(&rt).as_deref()), (vec![choose(OFFERS, 27)], Some(TEXT)));
    show(&mut rt, offers(0, true));
    assert!(rt.elements().iter().any(|info| info.text.as_deref() == Some("无匹配")), "it says when nothing fits");
}

#[test]
fn the_round_button_says_what_it_does_and_only_then_does_it() {
    for (state, works, is_busy) in [
        (SendState::Empty, false, false),
        (SendState::Ready, true, false),
        (SendState::Running, true, false),
        (SendState::Stopping, false, true),
    ] {
        let mut rt = window(nodes![SendButton::new("test/send", text("发送"), state).press(GO)]);
        let button = read(&rt, "test/send");
        assert_eq!((button.role(), button.label()), (A11yRole::Button, Some("发送")), "{state:?}");
        assert_eq!((button.is_disabled(), button.is_busy()), (!works, is_busy), "{state:?}");
        press_at(&mut rt, "test/send");
        assert_eq!(sent(&mut rt), if works { vec![GO] } else { vec![] }, "{state:?}");
    }
}

#[test]
fn a_narrow_composer_folds_some_controls_into_one() {
    let composer = || {
        let chip = |key: &'static str| ComposerChip::new(key, text("计划")).press(GO);
        composer(false).tools(nodes![
            ComposerFold::wide("test/wide", TEXT, nodes![chip("test/plan")]),
            ComposerFold::narrow("test/narrow", TEXT, nodes![chip("test/more")]),
        ])
    };
    let mut rt = window(nodes![composer()]);
    let folds = |rt: &Runtime<Window>| ["test/plan", "test/more"].map(|key| shown(rt, key).is_some());
    assert_eq!(folds(&rt), [true, false]);
    rt.set_viewport((520.0, 900.0), 2.0);
    settle(&mut rt);
    settle(&mut rt);
    assert_eq!(folds(&rt), [false, true]);
}

#[test]
fn what_waits_in_line_has_a_menu_of_its_own() {
    let rows = vec![
        QueuedInput::new("第一行\n第二行")
            .steering(true)
            .items(vec![MenuItem::new(text("立即发送")).press("sample.now")]),
        QueuedInput::new("后面的").removes(MenuItem::new(text("移除")).press("sample.drop")),
    ];
    let bar = |rows| QueuedInputsBar::new("test/queue", text("排队的消息"), rows).clear("sample.clear");
    let mut rt = window(nodes![composer(false).queue(nodes![bar(rows.clone())])]);
    assert_eq!(read(&rt, "test/queue").label(), Some("排队的消息"));
    assert_eq!(read(&rt, "test/queue#0").label(), Some("第一行\n第二行"), "a reader hears all of it");
    let line = rt.elements().into_iter().find(|info| info.text.as_deref() == Some("第一行 第二行"));
    assert!(line.is_some(), "one line shows it");
    assert_near(edges(&rt, "test/queue")[3], edges(&rt, "test/text:place")[1] - 10.0, "it stands over the composer");
    press_at(&mut rt, &queued_menu_key("test/queue", 1));
    press_at(&mut rt, &menu_item_key(&queued_menu_key("test/queue", 1), 0));
    press_at(&mut rt, "test/queue:clear");
    assert_eq!(sent(&mut rt), ["sample.drop", "sample.clear"].map(UiIntent::Command));
    show(&mut rt, nodes![composer(false).queue(nodes![bar(rows[..1].to_vec())])]);
    assert!(shown(&rt, "test/queue:clear").is_none(), "one alone is taken back in its own menu");
}

#[test]
fn a_file_is_taken_away_by_its_own_button() {
    let file = |state| {
        let chip = AttachmentChip::new("test/file", "说明.pdf").state(state).size(Some(text("48 KB")));
        let chip = chip.detail(text("本机读取")).remove("test/file-x", text("移除"), GO);
        nodes![composer(false).attachments(text("1 个附件"), nodes![chip])]
    };
    let mut rt = window(file(AttachmentState::Ready));
    let list = read(&rt, "test/text:files");
    assert_eq!((list.role(), list.label()), (A11yRole::List, Some("1 个附件")));
    let chip = read(&rt, "test/file");
    assert_eq!((chip.label(), chip.description()), (Some("说明.pdf"), Some("本机读取 · 48 KB")));
    assert_eq!(read(&rt, "test/file-x").label(), Some("移除 说明.pdf"), "which file it takes away");
    assert!(rt.elements().iter().any(|info| info.text.as_deref() == Some("PDF")));
    show(&mut rt, file(AttachmentState::Busy));
    assert!(read(&rt, "test/file").is_busy());
    focus(&mut rt, "test/file-x");
    press_key(&mut rt, Key::Enter);
    assert_eq!(sent(&mut rt), vec![GO]);
}

/// The picture itself is there to see, and what the model will have of it: as a sign on it and in words under it.
#[test]
fn a_picture_over_the_text_opens_large_and_says_how_it_gets_to_the_model() {
    let attached = |picture: AttachedPicture| {
        let picture = picture.open("test/picture-o", text("看大图：首页.png"), ("test/large", 0));
        let picture = picture.remove("test/picture-x", text("移除"), GO).route(Some(PictureRoute::Told));
        let composer = composer(false).attachments(text("1 个附件"), nodes![picture]);
        nodes![composer.route(PictureRoute::Told, text("1 张图片：发送时转成文字"))]
    };
    let new = || AttachedPicture::new("test/picture", "首页.png");
    let mut rt = window(attached(new()));
    assert!(read(&rt, "test/picture").is_busy(), "it is being read");
    let place = element(&rt, "test/picture-o").rect;
    show(&mut rt, attached(new().picture(picture(112, 70), (1600, 1000))));
    assert!(!read(&rt, "test/picture").is_busy());
    let [.., width, height] = element(&rt, "test/picture-o").rect;
    assert_eq!((width, height), (56.0, 56.0), "as large as every other");
    assert_eq!(element(&rt, "test/picture-o").rect, place, "nothing moves when it is there");
    let button = read(&rt, "test/picture-o");
    assert_eq!((button.role(), button.label()), (A11yRole::Button, Some("看大图：首页.png")));
    assert_eq!(read(&rt, "test/text:route").role(), A11yRole::Status);
    assert!(rt.elements().iter().any(|info| info.text.as_deref() == Some("1 张图片：发送时转成文字")));
    assert_eq!(read(&rt, "test/picture-x").label(), Some("移除 首页.png"));
    press_at(&mut rt, "test/picture-o");
    press_at(&mut rt, "test/picture-x");
    assert_eq!(sent(&mut rt), [choose("test/large", 0), GO]);

    show(&mut rt, nodes![composer(false).route(PictureRoute::Told, text("没有图片"))]);
    assert!(shown(&rt, "test/text:route").is_none(), "the line is about files that are there");
}

#[test]
fn a_line_in_the_composer_says_what_is_in_the_way_and_how_to_go_on() {
    let notice = |look| ComposerNotice::new("test/notice", text("没有发出去")).detail(text("换一个模型")).look(look);
    let with = |notice| nodes![composer(false).notice(nodes![notice])];
    let mut rt = window(with(notice(NoticeLook::Unsent).action("test/change", text("换模型"), GO)));
    assert_eq!(read(&rt, "test/notice").role(), A11yRole::Alert);
    press_at(&mut rt, "test/change");
    assert_eq!(sent(&mut rt), vec![GO]);
    show(&mut rt, with(notice(NoticeLook::Quiet).busy()));
    assert_eq!(read(&rt, "test/notice").role(), A11yRole::Status);
}

/// What stands in the composer beside its controls comes and goes with the work of the app: a button that is held
/// down meanwhile counts, and a panel that is open stays open.
#[test]
fn what_comes_and_goes_in_the_composer_takes_no_press_and_closes_no_panel() {
    let files = || nodes![AttachmentChip::new("test/file", "说明.pdf")];
    let rows = || vec![QueuedInput::new("后面的")];
    let queue = || nodes![QueuedInputsBar::new("test/queue", text("排队的消息"), rows())];
    let around = [
        ("a line under the text", composer(false).notice(nodes![ComposerNotice::new("test/notice", text("正在同步"))])),
        ("a file", composer(false).attachments(text("1 个附件"), files())),
        ("a message that waits", composer(false).queue(queue())),
        ("the list of a typed sign", composer(false).list(nodes![offer_list(0, false)])),
    ];
    for (what, with) in around {
        for (before, after) in [(with.clone(), composer(false)), (composer(false), with)] {
            let mut rt = window(page(before.clone()));
            let (x, y) = rt.find("test/add").unwrap();
            rt.pointer_move(x, y);
            rt.pointer_down(x, y);
            show(&mut rt, page(after.clone()));
            let (x, y) = rt.find("test/add").unwrap();
            rt.pointer_move(x, y);
            rt.pointer_up(x, y);
            settle(&mut rt);
            assert_eq!(sent(&mut rt), [UiIntent::Command("sample.add")], "{what}");

            show(&mut rt, page(before));
            press_at(&mut rt, TIER);
            assert!(is_open(&rt, TIER));
            show(&mut rt, page(after));
            assert!(is_open(&rt, TIER), "{what}");
        }
    }
}

#[test]
fn a_ring_says_in_words_how_full_it_is() {
    let ring = |percent| ComposerChip::ring("test/ring", percent, text("上下文用量 40%")).press(GO);
    let mut rt = window(nodes![ring(40)]);
    let chip = read(&rt, "test/ring");
    assert_eq!((chip.role(), chip.label()), (A11yRole::Button, Some("上下文用量 40%")));
    let [_, _, width, height] = element(&rt, "test/ring").rect;
    assert_eq!((width, height), (38.0, 30.0));
    press_at(&mut rt, "test/ring");
    assert_eq!(sent(&mut rt), vec![GO]);
    show(&mut rt, nodes![ring(200)]);
    assert!(shown(&rt, "test/ring").is_some(), "more than all of it is a whole ring");
}

#[test]
fn a_choice_that_stands_back_is_pressed_for_what_helps_to_get_it() {
    let rows = [
        ChoiceRow::new(text("Opus")),
        ChoiceRow::new(text("Haiku")).muted(true).aside(text("需登录")).press("sample.sign-in"),
    ];
    let mut rt = window(nodes![ChoiceMenu::new("test/models", text("模型"), rows, 0)]);
    assert!(!read(&rt, "test/models#1").is_disabled());
    assert!(element(&rt, "test/models#1").opacity < element(&rt, "test/models#0").opacity);
    press_at(&mut rt, "test/models#1");
    assert_eq!(sent(&mut rt), vec![UiIntent::Command("sample.sign-in")]);
}

/// How things stand is read over the rows, what there is to know of the list under them, and what rows still lack
/// where they would be. Each of them has its own way to go on.
#[test]
fn a_panel_says_what_its_rows_do_not_and_how_to_go_on() {
    let notice = |key: &'static str, tone, words, press: &'static str| {
        PanelNotice::new(key, tone, text(words)).action(format!("{key}-again"), text("重试"), press)
    };
    let search = SearchField::new("test/search", text("搜索模型"), String::new()).in_panel();
    let rows = [
        ChoiceEntry::Empty(text("平台模型清单尚未获取").into(), text("连上网络后会自动获取。").into()),
        ChoiceEntry::Lacking(
            text("自带密钥的模型").into(),
            notice("test/own", Tone::Neutral, "暂时取不到", "sample.own").into(),
        ),
        ChoiceRow::new(text("Opus")).into(),
    ];
    let more = ChoiceMenu::new("test/models-more", text("更多"), [ChoiceRow::action(text("添加供应商"), GO)], None);
    let panel = ComposerPanel::new(ComposerChip::new("test/model", text("Opus")).arrow(), TEXT)
        .side(PanelSide::End)
        .least(360)
        .head(nodes![search, notice("test/purse", Tone::Danger, "账户信息读取失败", "sample.account")])
        .children(nodes![ChoiceMenu::new("test/models", text("模型"), rows, 0)])
        .foot(nodes![more, notice("test/old", Tone::Neutral, "当前使用昨天同步的清单", "sample.lists").foot()])
        .open(true, "sample.close");
    let mut rt = window(page(composer(false).tools_end(nodes![panel])));

    let [purse, old] = ["test/purse", "test/old"].map(|key| read(&rt, key));
    assert_eq!((purse.role(), purse.label()), (A11yRole::Alert, Some("账户信息读取失败")));
    assert_eq!((old.role(), old.label()), (A11yRole::Status, Some("当前使用昨天同步的清单")));
    let place = |words: &str| {
        let shown = rt.elements().into_iter().find(|info| info.text.as_deref() == Some(words));
        shown.unwrap_or_else(|| panic!("{words} is not there")).rect
    };
    let words = [
        "账户信息读取失败",
        "平台模型清单尚未获取",
        "连上网络后会自动获取。",
        "自带密钥的模型",
        "添加供应商",
        "当前使用昨天同步的清单",
    ];
    let tops = words.map(|words| place(words)[1]);
    assert!(tops.is_sorted() && tops[0] > edges(&rt, "test/search")[3], "{tops:?}");
    let (title, said) = (place("自带密钥的模型"), place("暂时取不到"));
    assert!(said[0] > title[0] + title[2] && said[1] < title[1] + title[3], "it stands at the end of the name");

    for key in ["test/purse-again", "test/own-again", "test/old-again"] {
        press_at(&mut rt, key);
    }
    assert_eq!(sent(&mut rt), ["sample.account", "sample.own", "sample.lists"].map(UiIntent::Command));
    // The rows are counted as if nothing stood between them.
    press_at(&mut rt, "test/models#0");
    assert_eq!(sent(&mut rt), [choose("test/models", 0)]);
}

#[test]
fn an_entry_of_a_menu_can_ask_before_it_does_something() {
    let menu = Menu::new(IconButton::new("test/more", IconName::More, text("更多")));
    let menu = menu.item(MenuItem::new(text("全部批准")).asks(ASK));
    let ask = AlertDialog::new(ASK, text("开启全部批准？"), text("不再询问。")).confirm(text("开启"), "sample.all");
    let mut rt = window(nodes![menu, ask.asked()]);
    press_at(&mut rt, "test/more");
    press_at(&mut rt, &menu_item_key("test/more", 0));
    assert_eq!((is_open(&rt, "test/more"), sent(&mut rt)), (false, vec![]), "nothing is done yet");
    press_at(&mut rt, &format!("{ASK}:confirm"));
    assert_eq!((shown(&rt, ASK).is_none(), sent(&mut rt)), (true, vec![UiIntent::Command("sample.all")]));
}
