//! A file in Markdown is set as a page to read: its places and looks are those of the released preview.

use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};

use super::*;
use crate::components::markdown::blocks_made;
use crate::theme::Palette;

const FILE: &str = "test/file";

/// Reads the file as the host does, on another thread than the one that draws.
fn read(words: &str) -> MarkdownFile {
    std::thread::scope(|scope| scope.spawn(|| MarkdownFile::read(words)).join().unwrap())
}

fn file(words: &str) -> Runtime<Window> {
    window(nodes![Markdown::of_file(FILE, read(words))])
}

fn with_role(rt: &Runtime<Window>, role: &str) -> Vec<ElementInfo> {
    rt.elements().into_iter().filter(|info| info.role == role).collect()
}

fn of_words(rt: &Runtime<Window>, words: &str) -> ElementInfo {
    let found = rt.elements().into_iter().find(|info| info.text.as_deref() == Some(words));
    found.unwrap_or_else(|| panic!("no {words}"))
}

fn is_near(one: f32, other: f32) -> bool {
    (one - other).abs() < 0.6
}

/// How much of each of `places` is empty at the left and at the right of its words.
fn rooms_beside(rt: &mut Runtime<Window>, places: &[[f32; 4]]) -> Vec<[f32; 2]> {
    let (gpu, [width, height]) = (Gpu::headless(), [WINDOW.0, WINDOW.1].map(|length| (length * 2.0) as u32));
    let target = Offscreen::new(&gpu.device, width, height);
    Renderer::new(&gpu.device, OFFSCREEN_FORMAT).render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, rt);
    let pixels = target.read(&gpu.device);
    let rooms = places.iter().map(|place| {
        let [left, top, across, down] = place.map(|length| (length * 2.0).round() as usize);
        let at = |x: usize, y: usize| i32::from(pixels[(y * width as usize + x) * 4]);
        let ground = at(left + 4, top + 4);
        let is_inked = |x: usize| (top + 20..top + down - 20).any(|y| (at(x, y) - ground).abs() > 40);
        let mut columns = (left + 2..left + across - 2).filter(|x| is_inked(*x));
        let first = columns.next().expect("words");
        let last = columns.next_back().unwrap_or(first);
        [(first - left) as f32 / 2.0, (left + across - last) as f32 / 2.0]
    });
    rooms.collect()
}

/// Measured in the released client: `docs/verification/2026-12-24-native-pages`, the preview of a file.
#[test]
fn a_file_stands_where_the_released_preview_puts_it() {
    let words = "# 本周周报\n\n这周做了**三件事**：\n\n- 一\n- 二\n- 三\n\n## 下周\n\n| 事情 | 谁 |\n| --- | --- |\n| 写 | 小王 |\n\n> 数字以周五为准。\n\n```ts\nlet a = 1\n```\n\n---\n\n###### 末尾";
    let rt = file(words);
    let top = element(&rt, FILE).rect[1];
    let wanted = [
        [0.0, 27.5],
        [27.5, 24.5],
        [64.0, 81.5],
        [157.5, 26.0],
        [187.5, 73.9],
        [277.4, 40.5],
        [333.9, 75.8],
        [433.7, 1.0],
        [458.7, 22.75],
    ];
    for (index, wanted) in wanted.into_iter().enumerate() {
        let [_, y, _, height] = element(&rt, &format!("{FILE}:block{index}")).rect;
        let place = [y - top, height];
        assert!(
            is_near(place[0], wanted[0]) && is_near(place[1], wanted[1]),
            "block {index}: {place:?}, not {wanted:?}"
        );
    }
    // The words of an item stand in by 22, and a page is no wider than 720 with its edges.
    assert!(is_near(of_words(&rt, "一").rect[0] - element(&rt, FILE).rect[0], 22.0));
    assert!(is_near(element(&rt, FILE).rect[2], 656.0));
}

#[test]
fn items_with_paragraphs_stand_as_close_as_those_without() {
    let heights = ["- 一\n- 二", "- 一\n\n- 二"].map(|words| element(&file(words), &format!("{FILE}:block0")).rect[3]);
    assert!(heights.iter().all(|height| is_near(*height, 53.0)), "{heights:?}");
}

#[test]
fn a_table_is_as_wide_as_the_page_and_its_head_stands_back() {
    let mut rt = file("| 名称 | 说明 | 数 |\n| --- | :-: | --: |\n| 一个长一些的名称 | 甲 | 7 |");
    let heads = with_role(&rt, "columnheader");
    let widths: Vec<_> = heads.iter().map(|info| info.rect[2]).collect();
    // What is left goes to the columns by the width of their words, so they keep their proportion.
    let wanted = [124.0, 48.0, 36.0].map(|width| width * 654.0 / 208.0);
    assert!(widths.iter().zip(wanted).all(|(width, wanted)| is_near(*width, wanted)), "{widths:?}, not {wanted:?}");
    let head = of_words(&rt, "名称");
    assert_eq!(head.text_color, Some(Palette::LIGHT.text_muted.color()));
    assert_eq!(of_words(&rt, "一个长一些的名称").text_color, Some(Palette::LIGHT.text_primary.color()));
    let heads: Vec<_> = heads.iter().map(|info| info.rect).collect();
    let [_, middle, right] = rooms_beside(&mut rt, &heads)[..] else { panic!("{heads:?}") };
    assert!((middle[0] - middle[1]).abs() < 3.0 && middle[0] > 30.0, "{middle:?}");
    assert!(right[0] > 30.0 && (right[1] - 12.0).abs() < 1.5, "{right:?}");
}

#[test]
fn a_quote_is_grey_beside_a_bar_and_what_follows_is_not() {
    let rt = file("> 引用\n\n后面");
    let quote = with_role(&rt, "blockquote").remove(0);
    assert_eq!(quote.border_color, Some(Palette::LIGHT.border_strong.color()));
    assert!(is_near(of_words(&rt, "引用").rect[0] - quote.rect[0], 14.0));
    let inks = ["引用", "后面"].map(|words| of_words(&rt, words).text_color);
    assert_eq!(inks, [&Palette::LIGHT.text_secondary, &Palette::LIGHT.text_primary].map(|ink| Some(ink.color())));
}

#[test]
fn code_has_its_language_and_a_button_over_it() {
    let clipboard = rune::clipboard::memory();
    let mut rt = file("```ts\nlet a = 1\n```\n\n```\nb\n```");
    rt.use_clipboard(&clipboard);
    let frame = element(&rt, &format!("{FILE}:block0")).rect;
    let button = format!("{FILE}:block0:copy");
    for info in [of_words(&rt, "ts"), element(&rt, &button)] {
        let middle = info.rect[1] + info.rect[3] / 2.0 - frame[1];
        assert!(is_near(middle, 18.0) && (info.layer_opacity - 1.0).abs() < 0.01, "in the head, and seen: {info:?}");
    }
    assert!(of_words(&rt, "let a = 1").rect[1] - frame[1] > 34.0);
    of_words(&rt, "代码");
    press_at(&mut rt, &button);
    assert_eq!(clipboard.text().as_deref().map(String::as_str), Some("let a = 1"));
}

#[test]
fn a_note_is_read_without_its_mark_and_html_as_it_is_written() {
    let words = "> [!WARNING] 先看 [这个](https://example.com)\n>\n> 再做\n\n> [!NOTES]\n\n<b>粗</b> 字\n\n<div>\n<a href=\"x\">y</a>\n</div>\n\n[末](https://example.org)";
    let mut rt = file(words);
    let note = with_role(&rt, "note").remove(0);
    assert_eq!(note.border_color, Some(Palette::LIGHT.warning.foreground.color()));
    assert_eq!(of_words(&rt, "先看 这个").rect[1] - note.rect[1], 10.0);
    assert!(is_near(note.rect[3], 2.0 * 10.0 + 2.0 * 20.0 + 12.0), "the last paragraph asks for no room");
    assert_eq!(with_role(&rt, "blockquote").len(), 1, "another mark is none");
    for words in ["[!NOTES]", "<b>粗</b> 字", "HTML", "<div>\n<a href=\"x\">y</a>\n</div>"] {
        of_words(&rt, words);
    }
    for (number, address) in [(0, "https://example.com"), (1, "https://example.org")] {
        press_at(&mut rt, &format!("{FILE}:link{number}"));
        assert_eq!(sent(&mut rt), [choose(FILE, number)]);
        assert_eq!(MarkdownFile::read(words).link(number).as_deref(), Some(address));
    }
}

/// The pictures of a file are not loaded: their words open them.
#[test]
fn a_picture_in_a_file_is_a_link_to_it() {
    let words = "看 ![流程](images/flow.png)、![](b.png) 和 [![徽标](c.png) 主页](https://example.com)";
    let mut rt = file(words);
    of_words(&rt, "看 流程、b.png 和 徽标 主页");
    for (number, address) in [(0, "images/flow.png"), (1, "b.png"), (2, "https://example.com")] {
        press_at(&mut rt, &format!("{FILE}:link{number}"));
        assert_eq!(sent(&mut rt), [choose(FILE, number)]);
        assert_eq!(MarkdownFile::read(words).link(number).as_deref(), Some(address));
    }
}

#[test]
fn a_long_file_is_shown_to_its_end_and_one_with_too_many_blocks_says_that_it_is_cut() {
    let cut = |rt: &Runtime<Window>| with_role(rt, "note").into_iter().any(|info| info.text.is_some());
    let long = format!("{}\n\n[末](https://example.org)", "字 ".repeat(40_000));
    let rt = file(&long);
    assert!(rt.find(&format!("{FILE}:link0")).is_some() && !cut(&rt));
    assert_eq!(MarkdownFile::read(&long).link(0).as_deref(), Some("https://example.org"));
    assert!(cut(&file(&"段\n\n".repeat(2001))));
}

/// A file of some megabytes takes longer to read than a frame may take: that is done before, by whoever has the
/// file, and no further than what is drawn.
#[test]
fn a_page_is_drawn_without_reading_its_file() {
    let text = "# x\n\n".repeat(700_000);
    let made = std::thread::scope(|scope| {
        let reader = scope.spawn(|| {
            drop(MarkdownFile::read(&text));
            blocks_made()
        });
        reader.join().unwrap()
    });
    assert_eq!(made, 2000);
    let before = blocks_made();
    let mut rt = file(&text);
    rt.frame(1.0 / 60.0);
    assert_eq!(blocks_made() - before, 0, "the thread that draws reads nothing");
    assert!(with_role(&rt, "note").into_iter().any(|info| info.text.is_some()), "it says that there is more");
}
