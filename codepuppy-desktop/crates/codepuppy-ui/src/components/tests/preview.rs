//! A file in the right rail: how it is framed, what its menu offers, and what is said when there is nothing
//! to show.

use std::sync::Arc;

use rune::KeyPlatform;

use super::*;
use crate::Tone;

const FRAME: &str = "test/frame";

fn near(one: f32, other: f32) -> bool {
    (one - other).abs() < 0.6
}

#[test]
fn the_strip_says_how_the_file_is_and_the_note_what_is_seen_of_it() {
    let inside = || nodes![CodeView::new("test/file", text("plans.ts"), "let a = 1;")];
    let frame = PreviewFrame::new(FRAME, text("plans.ts")).status(Status::Success, text("已校验")).isolated();
    let mut rt = window(nodes![frame.note(text("只显示了文件开头的节选。")).children(inside())]);
    let [_, top, width, _] = element(&rt, FRAME).rect;
    let region = read(&rt, FRAME);
    assert_eq!((region.role(), region.label()), (A11yRole::Region, Some("plans.ts")));
    let said: Vec<String> = rt.elements().into_iter().filter_map(|info| info.text).collect();
    for words in ["隔离", "已校验", "只显示了文件开头的节选。"] {
        assert!(said.iter().any(|said| said == words), "{words} in {said:?}");
    }
    // 28 points of the strip, 8 above and under the note, 12 beside it.
    let note = 32.6;
    let [_, y, own, _] = element(&rt, "test/file").rect;
    assert!(near(y - top, 28.0 + 8.0 + note + 8.0), "{y} from {top}");
    assert_eq!(own, width, "the file goes to the edges");

    // Without anything to say there is no strip.
    show(&mut rt, nodes![PreviewFrame::new(FRAME, text("plans.ts")).children(inside())]);
    assert_eq!(element(&rt, "test/file").rect[1], top);
}

#[test]
fn a_picture_is_seen_as_a_whole_and_opens_with_a_double_press() {
    let picture = |width: u32, height: u32| {
        let rgba: Arc<[u8]> = vec![200; (width * height * 4) as usize].into();
        let picture = PreviewPicture::new("test/picture", text("一张图"), Picture { width, height, rgba });
        nodes![PreviewFrame::new(FRAME, text("logo.png")).children(nodes![picture.open(GO)])]
    };
    let mut rt = window(picture(1600, 400));
    let [x, y, width, height] = element(&rt, FRAME).rect;
    let own = element(&rt, "test/picture").rect;
    let least = (width - 24.0) / 4.0;
    assert_eq!(own, [x + 12.0, y + (height - least) / 2.0, width - 24.0, least], "in its own shape");
    let node = read(&rt, "test/picture");
    assert_eq!((node.role(), node.label()), (A11yRole::Image, Some("一张图")));

    press_at(&mut rt, "test/picture");
    assert_eq!(sent(&mut rt), []);
    press_at(&mut rt, "test/picture");
    assert_eq!(sent(&mut rt), [GO]);

    // A small one is not made larger, and stands in the middle.
    show(&mut rt, picture(100, 50));
    let own = element(&rt, "test/picture").rect;
    assert_eq!((own[0], own[2], own[3]), (x + (width - 100.0) / 2.0, 100.0, 50.0));
}

#[test]
fn a_file_that_is_read_says_how_far_it_is_and_can_be_given_up() {
    let loading = PreviewLoading::new("test/loading").read(text("已读取 1.5 MB")).cancel(GO);
    let mut rt = window(nodes![loading]);
    let node = read(&rt, "test/loading");
    assert_eq!((node.role(), node.is_busy()), (A11yRole::Status, true));
    let said: Vec<String> = rt.elements().into_iter().filter_map(|info| info.text).collect();
    assert!(said.contains(&text("已读取 1.5 MB")) && said.contains(&text("正在读取文件内容…")), "{said:?}");
    assert!(near(element(&rt, &cancel_key("test/loading")).rect[3], 30.6));
    press_at(&mut rt, &cancel_key("test/loading"));
    assert_eq!(sent(&mut rt), [GO]);
}

#[test]
fn a_card_says_why_a_file_is_not_shown_and_what_can_be_done() {
    let card = PreviewCard::new("test/card", text("这个文件太大，无法完整预览"))
        .tone(Tone::Warning)
        .detail(text("可以查看文件开头的节选，或在系统应用中打开完整文件。"))
        .fact(text("plans.ts · 22.9 MB"))
        .actions(vec![
            Button::primary("test/part", text("查看开头节选")).press(GO),
            Button::new("test/open", text("在系统中打开")).press("sample.open"),
            Button::new("test/never", text("打开所在目录")).press("sample.never").enabled(false),
        ]);
    let mut rt = window(nodes![card]);
    assert_eq!(read(&rt, "test/card").label(), Some("这个文件太大，无法完整预览"));
    let [first, second] = ["test/part", "test/open"].map(|key| element(&rt, key).rect);
    assert!(near(first[3], 30.6) && first[1] == second[1] && near(second[0] - first[0] - first[2], 8.0));
    assert_eq!(stops(&mut rt), ["test/part", "test/open", "test/never"]);
    press_at(&mut rt, "test/part");
    focus(&mut rt, "test/open");
    press_key(&mut rt, Key::Enter);
    press_at(&mut rt, "test/never");
    assert_eq!(sent(&mut rt), [GO, UiIntent::Command("sample.open")]);
}

#[test]
fn the_menu_has_what_the_file_offers_in_one_order_and_says_why_not() {
    let press = |name| Some(UiIntent::Command(name));
    let offered = [
        (FileAction::Reveal, press("sample.reveal")),
        (FileAction::ZoomIn, None),
        (FileAction::Previous, None),
        (FileAction::Next, press("sample.next")),
        (FileAction::ZoomOut, press("sample.smaller")),
    ];
    let mut rt = window(nodes![file_menu("test/menu", offered)]);
    assert_eq!(read(&rt, "test/menu").label(), Some("文件操作"));
    press_at(&mut rt, "test/menu");
    let lines: Vec<Option<String>> =
        (0..7).map(|index| shown(&rt, &menu_item_key("test/menu", index)).and_then(|info| info.label)).collect();
    let reveal = if KeyPlatform::current() == KeyPlatform::Mac { "在访达中显示" } else { "打开所在目录" };
    let expected = ["上一个文件", "下一个文件", "", "缩小", "放大", "", reveal];
    for (line, expected) in lines.iter().zip(expected) {
        assert!(line.as_deref().unwrap_or_default().starts_with(expected), "{lines:?}");
    }
    let said: Vec<String> = rt.elements().into_iter().filter_map(|info| info.text).collect();
    assert!(said.contains(&text("没有上一个文件")) && said.contains(&text("已经是最大")), "{said:?}");
    press_at(&mut rt, &menu_item_key("test/menu", 0));
    press_at(&mut rt, &menu_item_key("test/menu", 3));
    assert_eq!(sent(&mut rt), [UiIntent::Command("sample.smaller")]);
}

/// A page that fills a rail of 700 points, inside a place that scrolls.
fn rail(page: Node) -> Runtime<Window> {
    fn view(window: &Window, cx: &mut Cx<Window>) -> El {
        let theme = DesktopTheme::for_env(ThemeChoice::Light, cx.env(), 14);
        let catalog = I18nCatalog::new(Locale::ZhCn);
        let context = RenderContext { catalog: &catalog, theme: &theme };
        let shown = render_node_in(&window.page, context, WindowParts::default(), |window: &mut Window, intent| {
            window.intents.push(intent);
        });
        let page = rune::col().w_full().min_h_frac(1.0).child(shown);
        let rail = rune::col().size(400.0, 700.0).scroll(rune::ScrollSpec::default()).child(page);
        rune::el().child(rail)
    }
    let window = Window { page, intents: Vec::new(), slots: NativeSlots::default() };
    let mut rt = Runtime::new(window, view, WINDOW, Env::new(false, 2.0));
    settle(&mut rt);
    rt
}

#[test]
fn a_page_with_nothing_to_show_says_it_at_the_same_height_on_every_page() {
    let empty = |page: RailPage, title: &str| {
        let empty = RailEmpty::new("test/empty", page, text(title)).description(text("改动会显示在这里。"));
        Node::from(empty.actions(nodes![Button::new("test/new", text("新建终端")).sm().press(GO)]))
    };
    let title = |rt: &Runtime<Window>, title: &str| {
        let info = rt.elements().into_iter().find(|info| info.text.as_deref() == Some(title));
        info.expect("the title").rect[1]
    };
    // The icon begins at 30 % of the rail, the title 12 points under it.
    let mut rt = rail(empty(RailPage::Changes, "本回合没有文件变更"));
    assert!(near(title(&rt, "本回合没有文件变更"), 210.0 + 20.0 + 12.0));
    press_at(&mut rt, "test/new");
    assert_eq!(sent(&mut rt), [GO]);
    let rt = rail(empty(RailPage::Terminal, "还没有终端"));
    assert!(near(title(&rt, "还没有终端"), 242.0));
    assert_eq!(read(&rt, "test/empty").label(), Some("还没有终端"));

    // Where the page has no height of its own there is some room above it.
    let rt = window(nodes![empty(RailPage::Files, "没有文件")]);
    assert!(title(&rt, "没有文件") - element(&rt, "test/empty").rect[1] >= 60.0);
}
