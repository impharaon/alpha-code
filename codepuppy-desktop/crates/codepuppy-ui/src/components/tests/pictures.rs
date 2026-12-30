//! Pictures in an answer: which are loaded and when, where they stand, and what a press on one does. The places are
//! those of the released client in its Chromium.

use std::rc::Rc;
use std::sync::Arc;

use rune::clipboard;
use rune::render::Kind;
use rune::{AppSpec, PopupEntry};

use super::formulas::{Drawer, served_by};
use super::*;
use crate::components::drawings::{DrawingState, Drawings, Drawn, Film, Sight};
use crate::render::{film_pixels, films_are_ready};

const ANSWER: &str = "test/answer";
const SAVED: &str = "test/saved";

const SMALL: &str = "https://a.cn/small.png";
const WIDE: &str = "https://a.cn/wide.png";
const LOST: &str = "https://a.cn/lost.png";

/// A picture that came.
fn picture(width: u32, height: u32) -> DrawingState {
    let rgba: Arc<[u8]> = [40, 80, 200, 255].repeat((width * height) as usize).into();
    let picture = Some(Picture { width, height, rgba });
    let [wide, high] = [width, height].map(|side| side as f32);
    DrawingState::Drawn(Drawn { width: wide, height: high, ascent: high, margin: 0.0, picture, film: None })
}

fn answer(words: &str) -> Vec<Node> {
    nodes![Markdown::new(ANSWER, words).pictures(SAVED)]
}

/// Who has loaded the small and the wide picture, and did not find the lost one.
fn loader() -> Rc<Drawer> {
    let loader = Rc::<Drawer>::default();
    loader.says(SMALL, picture(240, 150));
    loader.says(WIDE, picture(1600, 500));
    loader.says(LOST, DrawingState::Unloaded);
    loader
}

/// `words` in a window for which [`loader`] loads.
fn page(words: &str) -> Runtime<Window> {
    served_by(&loader(), answer(words))
}

fn image(number: usize) -> String {
    format!("{ANSWER}:image{number}")
}

fn block(index: usize) -> String {
    format!("{ANSWER}:block{index}")
}

fn near(one: [f32; 4], other: [f32; 4]) -> bool {
    one.iter().zip(other).all(|(one, other)| (one - other).abs() < 0.8)
}

const COLOURS: [[u8; 3]; 3] = [[255, 0, 0], [0, 255, 0], [0, 0, 255]];

/// A GIF of one pixel that has these colours, a tenth of a second each, over and over.
fn three_colours() -> Arc<[u8]> {
    let mut file = b"GIF89a\x01\0\x01\0\x91\0\0".to_vec();
    file.extend([255, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0]);
    file.extend(b"\x21\xff\x0bNETSCAPE2.0\x03\x01\0\0\0");
    for colour in 0..3 {
        file.extend(b"\x21\xf9\x04\0\x0a\0\0\0\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02");
        file.extend([0x44 | colour << 3, 1, 0]);
    }
    file.push(0x3b);
    file.into()
}

/// The same as a WebP (RFC 9649).
fn three_colours_in_webp() -> Arc<[u8]> {
    let part = |name: &[u8; 4], data: &[u8]| [name.as_slice(), &(data.len() as u32).to_le_bytes(), data].concat();
    // It moves, and is one pixel large.
    let mut parts = part(b"VP8X", &[2, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    parts.extend(part(b"ANIM", &[0; 6]));
    for [red, green, blue] in COLOURS {
        // One pixel without any transform, cache or group. Each of its values is the only one there is, which takes 11
        // bits; the last code, for how far back a copy is, takes four.
        let values = [green, red, blue, 255].into_iter().zip((3..).step_by(11));
        let bits = values.fold(1_u64 << 47, |bits, (value, at)| bits | (0b101 | u64::from(value) << 3) << at);
        let pixel = [&[0x2f, 0, 0, 0, 0][..], &bits.to_le_bytes()[..7]].concat();
        // It covers all, for a tenth of a second.
        let place = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 100, 0, 0, 0];
        parts.extend(part(b"ANMF", &[&place[..], &part(b"VP8L", &pixel)].concat()));
    }
    [b"RIFF", &(parts.len() as u32 + 4).to_le_bytes()[..], b"WEBP", &parts].concat().into()
}

/// The same as a PNG (third edition, 11.3.6).
fn three_colours_in_png() -> Arc<[u8]> {
    fn part(name: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let named = [name.as_slice(), data].concat();
        let bit = |sum: u32, _| if sum & 1 == 1 { sum >> 1 ^ 0xedb8_8320 } else { sum >> 1 };
        let sum = !named.iter().fold(!0, |sum, byte| (0..8).fold(sum ^ u32::from(*byte), bit));
        [&(data.len() as u32).to_be_bytes()[..], &named, &sum.to_be_bytes()].concat()
    }
    let mut file = b"\x89PNG\r\n\x1a\n".to_vec();
    file.extend(part(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0]));
    file.extend(part(b"acTL", &[0, 0, 0, 3, 0, 0, 0, 0]));
    for ([red, green, blue], number) in COLOURS.into_iter().zip([0, 1, 3]) {
        // It covers all, for a tenth of a second.
        file.extend(part(
            b"fcTL",
            &[0, 0, 0, number, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 10, 0, 0],
        ));
        // One row without a filter, as it is, with its sums.
        let row = [0, red, green, blue];
        let (low, high) = row.iter().fold((1_u16, 0), |(low, high), byte| {
            let low = low + u16::from(*byte);
            (low, high + low)
        });
        let pixel = [&[0x78, 1, 1, 4, 0, 0xfb, 0xff], &row[..], &high.to_be_bytes(), &low.to_be_bytes()].concat();
        file.extend(match number {
            0 => part(b"IDAT", &pixel),
            _ => part(b"fdAT", &[&[0, 0, 0, number + 1], &pixel[..]].concat()),
        });
    }
    file.extend(part(b"IEND", &[]));
    file.into()
}

/// The colour of each picture as it is painted now.
fn painted(rt: &Runtime<Window>) -> Vec<[u8; 3]> {
    let pages = &rt.core().images.pages;
    let pictures = rt.instances().iter().filter(|instance| instance.kind() == Some(Kind::Image));
    let first = pictures.map(|instance| {
        let page = &pages[instance.params[0] as usize];
        let at = (instance.uv[1] as u32 * page.width + instance.uv[0] as u32) as usize * 4;
        [0, 1, 2].map(|channel| page.data()[at + channel])
    });
    first.collect()
}

/// The window is one of the application, which is told when nobody sees it.
#[test]
fn a_picture_that_moves_is_played_while_its_window_is_seen_and_holds_still_while_it_is_not() {
    plays(three_colours());
}

#[test]
fn a_webp_and_a_png_that_move_are_played_and_hold_still_like_a_gif() {
    plays(three_colours_in_webp());
    plays(three_colours_in_png());
}

/// Shows `file`, which has [`COLOURS`], in a window that is seen, not seen and seen again.
#[track_caller]
fn plays(file: Arc<[u8]>) {
    const MOVES: &str = "https://a.cn/moves";
    let [red, green, blue] = COLOURS;
    let still = Picture { width: 1, height: 1, rgba: [255, 0, 0, 255].into() };
    let film = Film { file, held: 1024 };
    film_pixels(&film, &still);
    assert!(films_are_ready());
    let loader = Rc::<Drawer>::default();
    let (picture, film) = (Some(still), Some(film));
    loader.says(
        MOVES,
        DrawingState::Drawn(Drawn { width: 40.0, height: 24.0, ascent: 24.0, margin: 0.0, picture, film }),
    );
    let page = Stack::column("test/page").children(answer(&format!("![动图]({MOVES})"))).into();
    let window = Window { page, intents: Vec::new(), slots: NativeSlots::default() };
    let drawings: Rc<dyn Drawings> = loader;
    window.slots.draw_with(drawings);
    let app = crate::dress_app(AppSpec::without_init("Pictures", WINDOW, view).with_state(window));
    let mut rt = app.headless_runtime(WINDOW, Env::new(false, 2.0));
    // No time goes by until the page has found its measures.
    for _ in 0..4 {
        rt.frame(0.0);
    }
    assert_eq!(element(&rt, &image(0)).rect[2..], [40.0, 24.0]);
    assert_eq!(painted(&rt), [red]);
    let commits = rt.stats.commits;
    rt.frame(0.12);
    assert_eq!(painted(&rt), [green]);

    // Nobody sees the window, as when it is hidden or another one is over it.
    rt.set_live_visible(false);
    for seconds in [0.0, 0.05, 0.2, 5.0] {
        rt.frame(seconds);
        assert_eq!((painted(&rt), rt.wake_deadline()), (vec![green], None), "after {seconds} seconds more");
    }
    // It goes on from there, and begins anew after its last picture.
    rt.set_live_visible(true);
    rt.frame(0.0);
    assert_eq!(painted(&rt), [green]);
    for colour in [blue, red, green] {
        rt.frame(0.1);
        assert_eq!(painted(&rt), [colour]);
    }
    assert_eq!(rt.stats.commits, commits, "the page was not made again for any of it");
}

#[test]
fn the_page_loads_the_pictures_of_the_web_and_those_in_the_text_each_once() {
    let words = "![一](https://a.cn/1.png) ![二](http://a.cn/2.png) ![三](images/3.png) ![四](file:///tmp/4.png)\n\n\
                 | ![五](HTTPS://a.cn/5.png) |\n| --- |\n| ![一](https://a.cn/1.png) |\n\n\
                 <img src=\"data:image/png;base64,AA==\"> [![六](//a.cn/6.png)](b.md) `![七](https://a.cn/7.png)`";
    assert_eq!(markdown_pictures(words), ["https://a.cn/1.png", "HTTPS://a.cn/5.png", "data:image/png;base64,AA=="]);
}

#[test]
fn a_picture_stands_in_its_line_as_in_the_released_client() {
    let words = format!("一句话里 ![小图]({SMALL}) 有一张。\n\n![小图]({SMALL})\n\n甲 <img src='{SMALL}' width=120>");
    let rt = page(&words);
    let [left, top, ..] = element(&rt, &block(0)).rect;
    // Its lower edge stands on the line of the letters, and the room of the line under them is left.
    let wanted = [(0, 59.8, 0.0, 240.0, 150.0, 156.8), (1, 0.0, 170.8, 240.0, 150.0, 156.8)];
    for (number, x, y, width, height, line) in wanted {
        let own = element(&rt, &image(number)).rect;
        assert!(near(own, [left + x, top + y, width, height]), "{number}: {own:?} from {left}, {top}");
        let own = element(&rt, &block(number)).rect;
        assert!(near(own, [left, top + y, own[2], line]), "{number}: {own:?} from {left}, {top}");
    }
    let node = read(&rt, &image(0));
    assert_eq!((node.role(), node.label()), (A11yRole::Image, Some("小图")));
    // As large as it was written to be, in its own shape. Who does not see it need not hear of one without words.
    assert_eq!(element(&rt, &image(2)).rect[2..], [120.0, 75.0]);
    assert!(!rt.accessibility_tree().nodes.iter().any(|(_, node)| node.author_id() == Some(&image(2))));
}

#[test]
fn a_picture_comes_when_it_was_loaded_and_leaves_its_words_when_it_was_not() {
    let words = format!("前面\n\n![小图]({SMALL})\n\n坏的 ![找不到]({LOST}) 后面 ![]({LOST})");
    let loader = Rc::<Drawer>::default();
    let mut rt = served_by(&loader, answer(&words));
    // Each block asks for its own as it is seen, and one without any for nothing.
    assert_eq!([1, 2].map(|index| loader.block(index).1), [Sight::OnScreen; 2]);
    assert_eq!([0, 1].map(|index| loader.block(index).0), [vec![], vec![text(SMALL)]]);
    assert!(loader.block(2).0.iter().all(|address| address == LOST));
    // On its way there is nothing of it, and its line has the height of a line.
    assert!(shown(&rt, &image(0)).is_none() && shown(&rt, &image(1)).is_none());
    assert!((element(&rt, &block(1)).rect[3] - 23.8).abs() < 0.1);

    loader.says(SMALL, picture(240, 150));
    loader.says(LOST, DrawingState::Refused("".into()));
    show(&mut rt, answer(&words));
    assert_eq!(element(&rt, &image(0)).rect[2..], [240.0, 150.0]);
    // The mark and three letters, in the line; of one without words nothing.
    let [left, top, ..] = element(&rt, &block(2)).rect;
    let own = element(&rt, &image(1)).rect;
    assert!(near(own, [left + 31.8, top, 58.0, 23.8]), "{own:?} from {left}, {top}");
    assert!((element(&rt, &block(2)).rect[3] - 23.8).abs() < 0.1);
    assert_eq!(read(&rt, &image(1)).label(), Some("找不到"));
    assert!(shown(&rt, &image(2)).is_none());

    // One that comes at a second try is shown at once, and keeps its place while its pixels are away.
    loader.says(LOST, picture(30, 20));
    let away = Drawn { width: 240.0, height: 150.0, ascent: 150.0, margin: 0.0, picture: None, film: None };
    loader.says(SMALL, DrawingState::Drawn(away));
    show(&mut rt, answer(&words));
    assert_eq!([0, 1].map(|number| element(&rt, &image(number)).rect[2]), [240.0, 30.0]);

    // Not loaded at all: another address, and all of them on a page that shows none.
    show(&mut rt, answer("![明文](http://a.cn/a.png) ![相对](images/a.png)"));
    assert_eq!([0, 1].map(|number| element(&rt, &image(number)).rect[2]), [44.0; 2]);
    assert_eq!(loader.block(0).0, Vec::<String>::new());
    show(&mut rt, nodes![Markdown::new(ANSWER, format!("![小图]({SMALL})"))]);
    assert_eq!(element(&rt, &image(0)).rect[2], 44.0);
    assert_eq!(loader.block(0).0, Vec::<String>::new());
    // Nor in a window for which nobody loads.
    let rt = window(answer(&format!("![小图]({SMALL})")));
    assert_eq!(element(&rt, &image(0)).rect[2], 44.0);
}

#[test]
fn the_words_of_a_picture_look_as_those_around_and_go_on_under_its_mark() {
    let mut rt = page(&format!("![Lost words]({LOST}) **![Lost words]({LOST})**"));
    let [plain, bold] = [0, 1].map(|number| element(&rt, &image(number)).rect[2]);
    assert!(bold > plain + 1.0, "{bold} and {plain}");
    // Of letters as wide as the text is high there are 52 after the mark, and 53 in a line.
    for (count, lines) in [(52, 1.0), (105, 2.0), (106, 3.0)] {
        show(&mut rt, answer(&format!("![{}]({LOST})", "字".repeat(count))));
        let height = element(&rt, &image(0)).rect[3];
        assert!((height - lines * 23.8).abs() < 0.1, "{count}: {height}");
    }
}

#[test]
fn the_mark_of_an_item_stands_at_its_first_line_also_beside_a_picture() {
    // How far the marks begin above the line on which the letters and the first picture stand.
    let above = |words: &str| {
        let rt = page(words);
        let [_, top, _, height] = element(&rt, &image(0)).rect;
        let all = rt.elements().into_iter();
        let marks = all.filter(|info| info.role == "list-marker" || info.rect[2..] == [5.0, 5.0]);
        marks.map(|mark| top + height - mark.rect[1]).collect::<Vec<_>>()
    };
    let near = |found: Vec<f32>, wanted: f32| matches!(&found[..], [found] if (found - wanted).abs() < 0.5);
    let [picture, words] = ["", "字 "].map(|before| format!("{before}![小图]({SMALL})"));
    for item in [picture, words] {
        let [number, bullet] = ["1.", "-"].map(|mark| above(&format!("{mark} {item}")));
        assert!(near(number.clone(), 17.0), "{number:?}");
        assert!(near(bullet.clone(), 6.6), "{bullet:?}");
    }
}

#[test]
fn a_picture_is_not_among_the_words_that_are_copied() {
    let mut rt = page(&format!("前 ![找不到]({LOST}) 中 ![小图]({SMALL}) 后"));
    let [left, top, width, height] = element(&rt, &block(0)).rect;
    let line = top + height - 8.0;
    rt.pointer_move(left + 1.0, line);
    rt.pointer_down(left + 1.0, line);
    rt.pointer_move(left + width - 2.0, line);
    rt.pointer_up(left + width - 2.0, line);
    assert_eq!(rt.selected_text().as_deref(), Some("前  中  后"));
}

#[test]
fn a_picture_is_no_wider_than_its_place_but_a_table_makes_room() {
    let words = format!(
        "![宽图]({WIDE})\n\n> - ![宽图]({WIDE})\n\n| 图 | 说明 |\n| --- | --- |\n| ![小图]({SMALL}) | 一张 |\n\n\
         | 图 |\n| --- |\n| 字字 ![小图]({SMALL}) |"
    );
    let mut rt = page(&words);
    let width = element(&rt, &block(0)).rect[2];
    assert_eq!(width, 752.0);
    assert_eq!(element(&rt, &image(0)).rect[2..], [752.0, 235.0]);
    // A quote stands in at both sides, and a list at one.
    let inner = element(&rt, &image(1)).rect;
    assert!((inner[2] - 632.0).abs() < 0.1 && (inner[3] - 197.5).abs() < 0.1, "{inner:?}");
    let cells: Vec<_> = rt.elements().into_iter().filter(|info| info.role == "cell").collect();
    assert_eq!(cells[0].rect[2], 260.0);
    assert_eq!(element(&rt, &image(2)).rect[2..], [240.0, 150.0]);
    // Words before it stay in its line.
    let [left, top, width, _] = cells[2].rect;
    let own = element(&rt, &image(3)).rect;
    assert!(own[0] > left + 30.0 && own[0] + own[2] <= left + width - 9.5, "{own:?} in {:?}", cells[2].rect);
    assert!((own[1] - top - 6.0).abs() < 0.6, "{own:?} in {:?}", cells[2].rect);

    // It gives way with the window.
    rt.set_viewport((500.0, 900.0), 2.0);
    settle(&mut rt);
    assert_eq!(element(&rt, &image(0)).rect[2..], [452.0, 141.25]);
}

#[test]
fn a_picture_in_a_link_is_pressed_as_the_link() {
    let words = format!(
        "[![小图]({SMALL})![小图]({SMALL})](a.md) [字 ![小图]({SMALL})](b.md) ![小图]({SMALL}) [![]({SMALL})](c.md)"
    );
    let mut rt = page(&words);
    let link = |number: usize| format!("{ANSWER}:link{number}");
    // The links of the words of a paragraph come before the pictures in it.
    assert_eq!(stops(&mut rt), [link(1), link(0), link(2)]);
    let named = [link(0), link(2)].map(|key| {
        let node = read(&rt, &key);
        (node.role(), node.label().map(str::to_owned))
    });
    // One that says nothing of itself is called by where it leads.
    assert_eq!(named, [(A11yRole::Link, Some(text("小图"))), (A11yRole::Link, Some(text("c.md")))]);
    for pressed in [link(0), image(1), image(2), image(3), link(2)] {
        press_at(&mut rt, &pressed);
    }
    assert_eq!(sent(&mut rt), [0, 0, 1, 2].map(|number| choose(ANSWER, number)));
    focus(&mut rt, &link(2));
    press_key(&mut rt, Key::Enter);
    assert_eq!(sent(&mut rt), [choose(ANSWER, 2)]);
    assert_eq!(markdown_link(&words, 2).as_deref(), Some("c.md"));
}

#[test]
fn a_right_click_saves_the_file_of_a_picture_or_copies_it() {
    let words = format!("![宽图]({WIDE}) ![小图]({SMALL}) ![找不到]({LOST}) ![别处](http://pictures.test/a.png)");
    let mut rt = page(&words);
    let clipboard = clipboard::memory();
    rt.use_clipboard(&clipboard);
    let menu = |rt: &mut Runtime<Window>, number: usize| -> Vec<String> {
        let (x, y) = rt.find(&image(number)).expect("the picture");
        rt.pointer_move(x, y);
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        settle(rt);
        let entries = rt.popup_menu().map(|menu| menu.entries().to_vec()).unwrap_or_default();
        let titles = entries.iter().filter_map(|entry| match entry {
            PopupEntry::Item(item) => Some(item.title().to_owned()),
            _ => None,
        });
        titles.collect()
    };
    let place =
        |address: &str| markdown_pictures(&words).iter().position(|other| other == address).expect("an address");
    for (number, address, entries) in [(1, SMALL, &["保存到…", "复制图片"][..]), (2, LOST, &["保存到…"])]
    {
        assert_eq!(menu(&mut rt, number), entries);
        rt.resolve_popup(Some("save")).expect("the entry");
        settle(&mut rt);
        assert_eq!(sent(&mut rt), [choose(SAVED, place(address))]);
    }

    menu(&mut rt, 1);
    rt.resolve_popup(Some("copy")).expect("the entry");
    settle(&mut rt);
    let copied = clipboard.content().expect("something copied");
    assert_eq!(copied.image().expect("a picture").size(), (240, 150));
    assert_eq!(sent(&mut rt), []);
    // The menu of words is that of the window.
    assert!(!menu(&mut rt, 3).contains(&"保存到…".to_owned()));
}
