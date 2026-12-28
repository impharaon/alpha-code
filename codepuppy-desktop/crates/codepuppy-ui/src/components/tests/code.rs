//! A file in the preview: which of its lines are made, what stays while it scrolls, what is copied of it, and
//! the keys that go through it.

use std::sync::Arc;

use rune::clipboard;

use super::*;

const FILE: &str = "test/file";
const VIEW: &str = "test/view";

fn file(code: impl Into<Arc<str>>) -> Vec<Node> {
    let shown = CodeView::new(FILE, text("lib.rs"), code).language(text("rs"));
    nodes![Stack::column(VIEW).scrolls_at(520).child(shown)]
}

/// `count` lines, the last of which is 200 letters long.
fn long(count: usize) -> String {
    let lines = (1..count).map(|line| format!("let line = {line};\n"));
    lines.chain([format!("// {}", "x".repeat(197))]).collect()
}

fn line(number: usize) -> String {
    format!("{FILE}:line{number}")
}

fn number(number: usize) -> String {
    format!("{FILE}:number{number}")
}

fn made(rt: &Runtime<Window>) -> usize {
    let keys = rt.elements().into_iter().filter_map(|info| info.key);
    keys.filter(|key| key.starts_with("test/file:line") && !key.starts_with("test/file:lines")).count()
}

fn is_near(one: f32, other: f32) -> bool {
    (one - other).abs() < 0.6
}

/// Turns the wheel over the file.
fn turn(rt: &mut Runtime<Window>, dx: f32, dy: f32) {
    let [x, y, ..] = element(rt, VIEW).rect;
    rt.frame(1.0); // a pause ends the gesture before
    rt.pointer_move(x + 200.0, y + 200.0);
    rt.wheel_event(rune::WheelEvent::new(dx, dy).at(x + 200.0, y + 200.0));
    settle(rt);
}

#[test]
fn a_line_is_as_high_as_in_the_released_client_and_begins_after_its_number() {
    let rt = window(file("fn main() {\n\tone();\n}"));
    let [x, y, width, _] = element(&rt, VIEW).rect;
    let first = element(&rt, &line(1)).rect;
    assert_eq!((first[1] - y, first[3]), (12.0, 20.0));
    assert_eq!(element(&rt, &line(3)).rect[1] - y, 52.0);
    // Two digits have room, 14 points before them and 10 after, and a line.
    let column = rune::text::advance("0", crate::theme::Typography::for_font_size(14).code(12.0));
    assert!(is_near(first[0] - x, 2.0 * column + 25.0), "{first:?}");
    assert!(is_near(first[0] + first[2], x + width), "a short text is as wide as its place: {first:?}");
    let whole = element(&rt, FILE).rect;
    assert_eq!(whole[3], 12.0 + 3.0 * 20.0 + 24.0);
}

#[test]
fn of_fifty_thousand_lines_those_in_view_are_made() {
    let mut rt = window(file(long(50_000)));
    assert!((26..260).contains(&made(&rt)), "{} lines", made(&rt));
    let height = element(&rt, FILE).rect[3];
    assert_eq!(height, 36.0 + 50_000.0 * 20.0, "and the page is as long as all of them");

    let width = element(&rt, &line(1)).rect[2];
    assert!(width > 1400.0, "as wide as the widest line, that is not made: {width}");
    turn(&mut rt, 0.0, -600_000.0);
    assert!(shown(&rt, &line(30_010)).is_some() && shown(&rt, &line(1)).is_none());
    assert_eq!(element(&rt, &line(30_010)).rect[2], width, "it does not change on the way");
    assert!(made(&rt) < 260, "{} lines", made(&rt));
}

#[test]
fn sideways_the_numbers_stay_and_the_button_too_while_the_text_goes() {
    let mut rt = window(file(long(400)));
    let button = format!("{FILE}:copy");
    let before = [line(1), number(1), button.clone()].map(|key| element(&rt, &key).rect);
    turn(&mut rt, -300.0, 0.0);
    let after = [line(1), number(1), button.clone()].map(|key| element(&rt, &key).rect);
    assert!(is_near(after[0][0], before[0][0] - 300.0), "{after:?}");
    assert_eq!(after[1..], before[1..]);

    // Down the page the button stays at the top of what is seen.
    turn(&mut rt, 0.0, -2000.0);
    let [_, top, width, _] = element(&rt, VIEW).rect;
    let [x, y, own, _] = element(&rt, &button).rect;
    assert!(is_near(y, top + 8.0 + 2.0), "{y} and {top}");
    assert!(is_near(x + own + 2.0 + 18.0, before[1][0] + width), "18 points from the edge");
    press_at(&mut rt, &button);
    assert!(rt.take_copy_request().is_some_and(|request| request.content().text().starts_with("let line = 1;")));
}

#[test]
fn another_text_begins_at_its_left_edge() {
    let mut rt = window(file(long(40)));
    let left = element(&rt, &line(1)).rect[0];
    turn(&mut rt, -300.0, 0.0);
    assert!(element(&rt, &line(1)).rect[0] < left - 200.0);
    show(&mut rt, file(long(41)));
    assert_eq!(element(&rt, &line(1)).rect[0], left);
}

#[test]
fn a_selection_takes_the_lines_without_their_numbers_also_those_that_are_not_made() {
    let mut rt = window(file("let a = 1;\r\n\tb();\r\nlet c;"));
    let [first, last] = [1, 3].map(|number| element(&rt, &line(number)).rect);
    rt.pointer_move(first[0] + 14.0 + 1.0, first[1] + 10.0);
    rt.pointer_down(first[0] + 14.0 + 1.0, first[1] + 10.0);
    rt.pointer_move(first[0] + 60.0, last[1]);
    rt.pointer_move(first[0] + 400.0, last[1] + 10.0);
    rt.pointer_up(first[0] + 400.0, last[1] + 10.0);
    assert_eq!(rt.selected_text().as_deref(), Some("let a = 1;\n\tb();\nlet c;"));

    let mut rt = window(file(long(5000)));
    let first = element(&rt, &line(2)).rect;
    rt.pointer_move(first[0] + 14.5, first[1] + 10.0);
    rt.pointer_down(first[0] + 14.5, first[1] + 10.0);
    rt.pointer_move(first[0] + 40.0, first[1] + 60.0);
    settle(&mut rt);
    rt.wheel_event(rune::WheelEvent::new(0.0, -60_000.0).at(first[0] + 40.0, first[1] + 60.0));
    settle(&mut rt);
    rt.pointer_move(first[0] + 41.0, first[1] + 60.0);
    settle(&mut rt);
    let selected = rt.selected_text().unwrap_or_default();
    let lines: Vec<_> = selected.split('\n').collect();
    assert!(lines.len() > 3000, "{} lines", lines.len());
    assert!(lines[..lines.len() - 1].iter().enumerate().all(|(at, line)| *line == format!("let line = {};", at + 2)));
}

#[test]
fn the_button_copies_the_file_as_it_is() {
    let code = "let a = 1;\r\nlet b;\r\n";
    let clipboard = clipboard::memory();
    let mut rt = window(file(code));
    rt.use_clipboard(&clipboard);
    let button = format!("{FILE}:copy");
    assert_eq!(element(&rt, &button).label.as_deref(), Some("复制"));
    let (x, y) = rt.find(&button).expect("the button");
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    assert_eq!(clipboard.text().as_deref().map(String::as_str), Some(code));
    assert_eq!(element(&rt, &button).label.as_deref(), Some("已复制"));
}

#[test]
fn the_keyboard_goes_through_the_file_and_a_reader_hears_its_name() {
    let mut rt = window(file(long(4000)));
    let regions = |rt: &Runtime<Window>| {
        let nodes = rt.accessibility_tree().nodes;
        let regions = nodes.into_iter().map(|(_, node)| node).filter(|node| node.role() == A11yRole::Region);
        regions.map(|node| node.label().unwrap_or_default().to_owned()).collect::<Vec<_>>()
    };
    assert_eq!(regions(&rt), ["lib.rs"]);

    press_key(&mut rt, Key::Tab);
    press_key(&mut rt, Key::Tab);
    assert!(focused(&rt).is_some_and(|key| key.starts_with("test/file:lines")), "{:?}", focused(&rt));
    let top = |rt: &Runtime<Window>| element(rt, FILE).rect[1];
    let start = top(&rt);
    press_key(&mut rt, Key::PageDown);
    let page = start - top(&rt);
    assert!((400.0..520.0).contains(&page), "{page}");
    press_key(&mut rt, space());
    assert!(is_near(start - top(&rt), 2.0 * page));
    press_key(&mut rt, Key::PageUp);
    assert!(is_near(start - top(&rt), page));
    press_key(&mut rt, Key::End);
    assert!(shown(&rt, &line(4000)).is_some());
    press_key(&mut rt, Key::Home);
    assert_eq!(top(&rt), start);

    let left = element(&rt, &line(1)).rect[0];
    press_key(&mut rt, Key::Right);
    assert!(is_near(element(&rt, &line(1)).rect[0], left - 40.0));
    press_key(&mut rt, Key::Left);
    assert_eq!(element(&rt, &line(1)).rect[0], left);
}
