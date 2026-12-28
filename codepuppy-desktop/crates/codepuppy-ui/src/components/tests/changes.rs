//! The changes of a turn: what a reader and the keyboard find in them, what a press sends, which rows are
//! made, and what is copied of the lines.

use std::sync::Arc;

use codepuppy_contracts::session::ChangeSide;
use rune::clipboard;
use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};

use super::*;
use crate::{DiffFile, DiffLine, DiffLineTint, DiffPress, DiffRow, diff_part_key, list_item_key};

const KEY: &str = "test/changes";
const VIEW: &str = "test/view";

fn file(folder: &str, name: &str, counts: (u32, u32), open: bool) -> DiffRow {
    let (additions, deletions) = counts;
    DiffRow::File(DiffFile {
        folder: folder.into(),
        name: name.into(),
        kind: None,
        additions,
        deletions,
        open,
        whole: true,
    })
}

fn line(kind: DiffLineTint, number: u32, text: &str) -> DiffLine {
    DiffLine { kind, number: Some(number), text: text.into() }
}

fn same(number: u32, text: &str) -> DiffRow {
    DiffRow::Line(line(DiffLineTint::Same, number, text))
}

fn removed(number: u32, text: &str) -> DiffRow {
    DiffRow::Line(line(DiffLineTint::Removed, number, text))
}

fn added(number: u32, text: &str) -> DiffRow {
    DiffRow::Line(line(DiffLineTint::Added, number, text))
}

/// A file with two changed blocks, one that is closed, and one that is too large.
fn some() -> Vec<DiffRow> {
    vec![
        file("src/", "main.rs", (3, 2), true),
        DiffRow::Blocks { at: 0, count: 2 },
        DiffRow::Fold { count: 7, opens: true },
        same(8, "fn main() {"),
        removed(9, "    old();"),
        added(9, "\tnew();"),
        same(10, "}"),
        DiffRow::Fold { count: 1, opens: false },
        file("docs/", "plan.md", (0, 2), false),
        file("", "big.json", (9000, 4000), true),
        DiffRow::Note { message: Message::WorkspaceTurnTooLarge.key() },
    ]
}

fn page(rows: impl Into<Arc<[DiffRow]>>, height: u16) -> Vec<Node> {
    let changes =
        Node::Diff { key: KEY, label_message: Message::WorkspaceTurnLabel.key(), rows: rows.into(), notes: None };
    nodes![Stack::column(VIEW).scrolls_at(height).child(changes)]
}

/// The same rows with `notes`, so that every line can be commented on.
fn commented(rows: impl Into<Arc<[DiffRow]>>, notes: Vec<Node>) -> Vec<Node> {
    let label_message = Message::WorkspaceTurnLabel.key();
    let changes = Node::Diff { key: KEY, label_message, rows: rows.into(), notes: Some(notes) };
    nodes![Stack::column(VIEW).scrolls_at(700).child(changes)]
}

fn note(key: &str, words: &str) -> Node {
    let buttons = nodes![
        IconButton::new(format!("{key}:edit"), IconName::Pencil, Message::WorkspaceTurnCommentEdit)
            .sm()
            .press(choose("test/notes", 0))
    ];
    LineComment::written(key.to_owned(), words, buttons).into()
}

fn editor(said: &str) -> Node {
    let field = TextArea::new("test/editor:field", text("评论第 9 行"), said)
        .rows(2)
        .placeholder(Message::WorkspaceTurnCommentPlaceholder);
    let save = Button::new("test/editor:save", Message::WorkspaceTurnCommentSave).sm().press(GO);
    LineComment::editor("test/editor", field, nodes![save]).into()
}

fn row(index: usize) -> String {
    list_item_key(KEY, index)
}

fn part(index: usize, press: DiffPress) -> String {
    diff_part_key(KEY, index, press)
}

fn pressed(row: usize, press: DiffPress) -> UiIntent {
    UiIntent::Diff { diff: KEY, row, press }
}

/// What the page was sent, without where the list is.
fn presses(rt: &mut Runtime<Window>) -> Vec<UiIntent> {
    sent(rt).into_iter().filter(|intent| !matches!(intent, UiIntent::Placed { .. })).collect()
}

/// How many rows of the list are made.
fn made(rt: &Runtime<Window>) -> usize {
    let keys = rt.elements().into_iter().filter_map(|info| info.key);
    keys.filter_map(|key| key.strip_prefix("test/changes#").map(str::to_owned)).filter(|row| !row.contains(':')).count()
}

fn is_near(one: f32, other: f32) -> bool {
    (one - other).abs() < 0.6
}

#[test]
fn a_file_its_blocks_and_its_lines_stand_as_in_the_released_client() {
    let rt = window(page(some(), 700));
    let [x, top, width, _] = element(&rt, KEY).rect;
    let at = |index: usize| {
        let [_, y, _, height] = element(&rt, &row(index)).rect;
        (y - top, height)
    };
    // A line above every file, 34 points of its head; blocks of 34 between two lines.
    assert_eq!(at(0), (0.0, 35.0));
    assert_eq!(at(1), (35.0, 36.0));
    // The lines have one above them, and are 20 high each.
    assert_eq!([at(2), at(3), at(7)], [(72.0, 20.0), (92.0, 20.0), (172.0, 20.0)]);
    assert_eq!(at(8), (192.0, 35.0));
    assert_eq!(at(9).0, 227.0);
    assert_eq!(element(&rt, &row(5)).rect[2], width, "short lines are as wide as their place");

    let whole = element(&rt, &part(0, DiffPress::Whole)).rect;
    assert_eq!((whole[2], whole[3]), (30.0, 34.0), "as high as the head beside it");
    assert!(is_near(whole[0] + 30.0, x + width));
    let next = element(&rt, &part(1, DiffPress::NextBlock)).rect;
    assert_eq!((next[2], next[3], x + width - next[0]), (22.0, 22.0, 33.0));
}

#[test]
fn the_arrow_of_an_open_file_points_down() {
    let mut rt = window(page(some(), 700));
    let places = [0, 8].map(|index| element(&rt, &format!("{}:arrow", row(index))).rect);
    let (gpu, [width, height]) = (Gpu::headless(), [WINDOW.0, WINDOW.1].map(|length| (length * 2.0) as u32));
    let target = Offscreen::new(&gpu.device, width, height);
    Renderer::new(&gpu.device, OFFSCREEN_FORMAT).render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, &mut rt);
    let pixels = target.read(&gpu.device);
    // Where the lowest point of an arrow is, from its left to its right.
    let lowest = places.map(|[x, y, size, _]| {
        let [left, top, size] = [x, y, size].map(|length| (length * 2.0).round() as usize);
        let at = |x: usize, y: usize| i32::from(pixels[(y * width as usize + x) * 4]);
        let ground = at(left, top);
        let inked = |y: usize| (left..left + size).filter(move |x| (at(*x, y) - ground).abs() > 40).collect::<Vec<_>>();
        let row = (top..top + size).rev().map(inked).find(|row| !row.is_empty()).expect("an arrow");
        (row[0] + row[row.len() - 1] - 2 * left) as f32 / (2 * size) as f32
    });
    assert!((lowest[0] - 0.5).abs() < 0.1 && lowest[1] < 0.45, "{lowest:?}");
}

#[test]
fn a_press_says_which_row_and_what_for() {
    let mut rt = window(page(some(), 700));
    presses(&mut rt);
    for (index, press) in [
        (0, DiffPress::Open),
        (0, DiffPress::Whole),
        (1, DiffPress::PreviousBlock),
        (1, DiffPress::NextBlock),
        (2, DiffPress::Open),
        (8, DiffPress::Open),
    ] {
        press_at(&mut rt, &part(index, press));
        assert_eq!(presses(&mut rt), [pressed(index, press)]);
    }
    // The fold that does not open is only told of.
    press_at(&mut rt, &part(7, DiffPress::Open));
    assert_eq!(presses(&mut rt), []);
}

#[test]
fn the_keyboard_goes_from_file_to_file_and_through_long_lines() {
    let mut rows = some();
    rows[3] = same(8, &"x".repeat(300));
    let mut rt = window(page(rows, 700));
    let expected = [
        part(0, DiffPress::Open),
        part(0, DiffPress::Whole),
        part(1, DiffPress::PreviousBlock),
        part(1, DiffPress::NextBlock),
        format!("{KEY}:text2"),
        part(2, DiffPress::Open),
        part(8, DiffPress::Open),
        part(8, DiffPress::Whole),
        part(9, DiffPress::Open),
        part(9, DiffPress::Whole),
    ];
    assert_eq!(stops(&mut rt), expected);

    presses(&mut rt);
    for key in [Key::Enter, space()] {
        focus(&mut rt, &part(8, DiffPress::Open));
        press_key(&mut rt, key);
        assert_eq!(presses(&mut rt), [pressed(8, DiffPress::Open)]);
    }

    let left = element(&rt, &row(3)).rect[0];
    focus(&mut rt, &format!("{KEY}:text2"));
    press_key(&mut rt, Key::Right);
    assert_eq!(element(&rt, &row(3)).rect[0], left - 40.0);
    press_key(&mut rt, Key::Left);
    assert_eq!(element(&rt, &row(3)).rect[0], left);
}

#[test]
fn a_reader_finds_what_every_row_is() {
    let rt = window(page(some(), 700));
    let list = read(&rt, "test/changes:rows");
    assert_eq!((list.role(), list.label()), (A11yRole::List, Some("本回合变更")));
    let head = read(&rt, &part(0, DiffPress::Open));
    assert_eq!((head.role(), head.label()), (A11yRole::Button, Some("src/main.rs 3 处新增、2 处删除")));
    assert_eq!((head.is_expanded(), read(&rt, &part(8, DiffPress::Open)).is_expanded()), (Some(true), Some(false)));
    assert_eq!(read(&rt, &part(0, DiffPress::Whole)).label(), Some("查看整份文件"));
    assert_eq!(read(&rt, &part(2, DiffPress::Open)).label(), Some("展开未更改的 7 行"));
    assert_eq!(read(&rt, &part(1, DiffPress::NextBlock)).label(), Some("下一处改动块"));
    assert!(read(&rt, &part(7, DiffPress::Open)).is_disabled());
    let lines = read(&rt, "test/changes:text2");
    assert_eq!((lines.role(), lines.label()), (A11yRole::Region, Some("src/main.rs")));
}

/// `count` changed lines under one file; the last is 400 letters long.
fn long(count: u32) -> Vec<DiffRow> {
    let lines = (1..count).map(|number| added(number, &format!("let line = {number};")));
    let last = added(count, &"x".repeat(400));
    [file("src/", "long.rs", (count, 0), true)].into_iter().chain(lines).chain([last]).collect()
}

#[test]
fn of_a_long_file_the_rows_in_view_are_made_and_any_can_be_brought_into_view() {
    let mut rt = window(page(long(9000), 520));
    assert!((26..260).contains(&made(&rt)), "{} rows", made(&rt));
    assert_eq!(element(&rt, KEY).rect[3], 35.0 + 2.0 + 9000.0 * 20.0 + 14.0);
    let [left, _, width, _] = element(&rt, &row(1)).rect;
    assert!(width > 2800.0, "as wide as the widest, that is not made: {width}");

    rt.update(|_: &mut Window, tx| tx.scroll_into_view(list_item_key(KEY, 8000)));
    settle(&mut rt);
    let [_, top, _, height] = element(&rt, VIEW).rect;
    let [x, y, ..] = element(&rt, &row(8000)).rect;
    assert!(y >= top && y + 20.0 <= top + height, "{y} in {top}, {height}");
    assert_eq!(x, left, "its beginning is still seen");
    assert!(made(&rt) < 260, "{} rows", made(&rt));
}

#[test]
fn two_sides_are_equally_wide_and_every_run_has_a_line_around_it() {
    let pair = |old: Option<DiffLine>, new: Option<DiffLine>| DiffRow::Pair(old, new);
    let same = |number, text| line(DiffLineTint::Same, number, text);
    let rows = vec![
        file("src/", "main.rs", (2, 1), true),
        DiffRow::Fold { count: 7, opens: true },
        pair(Some(same(8, "one")), Some(same(8, "one"))),
        pair(Some(same(9, "two")), Some(same(9, "two"))),
        pair(Some(line(DiffLineTint::Removed, 10, "old")), Some(line(DiffLineTint::Added, 10, "new"))),
        pair(None, Some(line(DiffLineTint::Added, 11, &"x".repeat(500)))),
        pair(Some(same(11, "end")), Some(same(12, "end"))),
    ];
    let rt = window(page(rows, 700));
    let heights: Vec<f32> = (1..7).map(|index| element(&rt, &row(index)).rect[3]).collect();
    // One line above and below a run: two rows of the same, two of the changed, one of the same.
    for (height, expected) in heights.iter().zip([20.0, 20.2, 20.2, 20.2, 20.2, 21.2]) {
        assert!(is_near(*height, expected), "{heights:?}");
    }
    // A long text is cut, it makes nothing wider. Each side has half of the room, empty or not.
    let [x, _, width, _] = element(&rt, KEY).rect;
    assert_eq!(element(&rt, &row(5)).rect[2], width);
    let halves = |index: usize| {
        let y = element(&rt, &row(index)).rect[1];
        let cells =
            rt.elements().into_iter().map(|info| info.rect).filter(|rect| {
                rect[0] == x + width / 2.0 && rect[2] == width / 2.0 && rect[1] >= y && rect[1] < y + 2.0
            });
        cells.count()
    };
    assert_eq!([halves(2), halves(4), halves(5)], [1, 1, 1]);
    assert_ne!(element(&rt, "test/changes:text1").role, "region", "and nothing scrolls sideways");
}

#[test]
fn a_selection_takes_the_lines_without_numbers_and_signs() {
    let mut rt = window(page(some(), 700));
    let [from, to] = [3, 6].map(|index| element(&rt, &row(index)).rect);
    let text = 10.0 + 34.0 + 14.0;
    rt.pointer_move(from[0] + text + 1.0, from[1] + 10.0);
    rt.pointer_down(from[0] + text + 1.0, from[1] + 10.0);
    rt.pointer_move(from[0] + text + 60.0, to[1]);
    rt.pointer_move(from[0] + text + 300.0, to[1] + 10.0);
    rt.pointer_up(from[0] + text + 300.0, to[1] + 10.0);
    assert_eq!(rt.selected_text().as_deref(), Some("fn main() {\n    old();\n\tnew();\n}"));

    let clipboard = clipboard::memory();
    rt.use_clipboard(&clipboard);
    let copy = KeyEvent { key: Key::Text(String::from("c")), mods: Mods::CMD };
    rt.key(copy);
    settle(&mut rt);
    assert_eq!(clipboard.text().as_deref().map(String::as_str), Some("fn main() {\n    old();\n\tnew();\n}"));
}

#[test]
fn the_page_is_told_how_much_room_the_rows_have() {
    let mut rt = window(page(some(), 700));
    let width = element(&rt, KEY).rect[2].round() as u32;
    let told = |rt: &mut Runtime<Window>| {
        let placed = sent(rt).into_iter().rev().find_map(|intent| match intent {
            UiIntent::Placed { region: KEY, width, .. } => Some(width),
            _ => None,
        });
        placed.expect("it says where it is")
    };
    assert_eq!(told(&mut rt), width);
    let narrow = Stack::column("test/narrow").padding([0, 300, 0, 0]).children(page(some(), 700));
    show(&mut rt, nodes![narrow]);
    assert_eq!(told(&mut rt), width - 300);
}

#[test]
fn other_rows_under_the_same_key_are_drawn_anew() {
    let mut rt = window(page(some(), 700));
    let mut rows = some();
    rows[2] = DiffRow::Fold { count: 7, opens: false };
    rows[4] = removed(9, "    older();");
    show(&mut rt, page(rows, 700));
    assert!(read(&rt, &part(2, DiffPress::Open)).is_disabled());
    let words: Vec<String> = rt.elements().into_iter().filter_map(|info| info.text).collect();
    assert!(words.iter().any(|word| word.contains("older();")), "{words:?}");

    // Closed, a file is one row.
    show(&mut rt, page(vec![file("src/", "main.rs", (3, 2), false)], 700));
    assert_eq!(made(&rt), 1);
}

#[test]
fn the_head_counts_and_offers_the_two_ways_and_the_button_for_all() {
    const HEAD: &str = "test/head";
    let head = |is_split: bool, has_room: bool, is_open: bool| {
        let head = ChangesHead::new(HEAD, 5, 9003, 2);
        nodes![head.sides("test/sides", is_split, has_room).all(GO, is_open)]
    };
    let mut rt = window(head(false, true, false));
    let [x, _, width, height] = element(&rt, HEAD).rect;
    assert_eq!(height, 40.0);
    let all = element(&rt, &all_files_key(HEAD)).rect;
    assert_eq!((all[2], all[3], x + width - all[0]), (24.0, 24.0, 36.0));
    assert_eq!(read(&rt, &all_files_key(HEAD)).label(), Some("全部展开"));

    press_at(&mut rt, &list_item_key("test/sides", 1));
    press_at(&mut rt, &all_files_key(HEAD));
    assert_eq!(sent(&mut rt), [choose("test/sides", 1), GO]);

    show(&mut rt, head(true, false, true));
    assert_eq!(read(&rt, &all_files_key(HEAD)).label(), Some("全部收起"));
    assert!(read(&rt, &list_item_key("test/sides", 1)).is_disabled(), "two sides have no room");
}

#[test]
fn what_is_written_stands_under_its_line_and_the_lines_go_on() {
    let rows = vec![
        file("src/", "main.rs", (2, 0), true),
        added(9, "one();"),
        DiffRow::Notes(vec![1, 0]),
        added(10_000_000, &"x".repeat(300)),
    ];
    let notes = vec![note("test/first", "为什么删掉这一行？\n先问一下。"), editor("")];
    let mut rt = window(commented(rows.clone(), notes));
    let at = |rt: &Runtime<Window>, key: &str| element(rt, key).rect;
    let [x, _, width, _] = at(&rt, KEY);
    let (line, box_, field) = (at(&rt, &row(1)), at(&rt, "test/editor"), at(&rt, "test/first"));
    assert!(is_near(box_[0], x + 58.0) && is_near(box_[2], width - 68.0), "{box_:?}");
    assert!(is_near(box_[1], line[1] + 24.0) && is_near(field[1], box_[1] + box_[3] + 8.0));
    let next = at(&rt, &row(3));
    assert!(is_near(next[1], field[1] + field[3] + 4.0), "no line between a comment and the lines after it");
    // Two lines of 13 points and what is around them; a field of two lines is 72 high, as every one of them is.
    assert!(is_near(field[3], 2.0 * 19.5 + 18.0), "{field:?}");
    let least = element(&rt, "test/editor:field").rect[3];
    assert!(is_near(least, 72.0), "{least}");
    // The numbers of a file have one column, whatever stands between its lines.
    let words = |text: &str| {
        let found = rt.elements().into_iter().find(|info| info.text.as_deref().is_some_and(|it| it.starts_with(text)));
        found.expect("drawn").rect[0]
    };
    assert!(is_near(words("one();"), words("xxx")));

    // What is typed is shown at once, and the comment beside it is still there.
    show(&mut rt, commented(rows, vec![note("test/first", "为什么？"), editor("换个名字")]));
    let words: Vec<String> = rt.elements().into_iter().filter_map(|info| info.text).collect();
    for word in ["换个名字", "为什么？"] {
        assert!(words.iter().any(|shown| shown == word), "{words:?}");
    }
    press_at(&mut rt, "test/first:edit");
    press_at(&mut rt, "test/editor:save");
    let presses = presses(&mut rt);
    assert_eq!(presses, [choose("test/notes", 0), GO]);
}

#[test]
fn the_pointer_and_the_keyboard_bring_out_the_way_to_a_comment() {
    let mut rt = window(commented(some(), Vec::new()));
    let ways = [(3, ChangeSide::New), (4, ChangeSide::Old), (5, ChangeSide::New)];
    let [x, y, ..] = element(&rt, &row(4)).rect;
    let way = element(&rt, &part(4, DiffPress::Comment(ChangeSide::Old))).rect;
    assert_eq!(way, [x - 2.0, y + 1.0, 17.0, 17.0]);
    presses(&mut rt);
    for (index, side) in ways {
        press_at(&mut rt, &part(index, DiffPress::Comment(side)));
        assert_eq!(presses(&mut rt), [pressed(index, DiffPress::Comment(side))]);
        assert_eq!(read(&rt, &part(index, DiffPress::Comment(side))).label(), Some("添加评论"));
    }
    let stops = stops(&mut rt);
    assert!(ways.iter().all(|(index, side)| stops.contains(&part(*index, DiffPress::Comment(*side)))), "{stops:?}");
    // A line has the keyboard when it is asked for there, and no Tab stops at it.
    assert!(!stops.contains(&row(4)));
    focus(&mut rt, &row(4));
    assert_eq!(focused(&rt), Some(row(4)));

    // Lines nobody can write under have none.
    show(&mut rt, page(some(), 700));
    assert!(shown(&rt, &part(4, DiffPress::Comment(ChangeSide::Old))).is_none());
}

#[test]
fn what_is_written_about_two_sides_stands_side_by_side_within_the_run() {
    let same = |number, text| Some(line(DiffLineTint::Same, number, text));
    let rows = vec![
        file("src/", "main.rs", (1, 1), true),
        DiffRow::Pair(Some(line(DiffLineTint::Removed, 10, "old")), Some(line(DiffLineTint::Added, 10, "new"))),
        DiffRow::PairNotes([vec![0], vec![1, 2]]),
        DiffRow::Pair(None, Some(line(DiffLineTint::Added, 11, "more"))),
        DiffRow::PairNotes([vec![], vec![3]]),
        DiffRow::Pair(same(11, "end"), same(12, "end")),
    ];
    let keys = ["test/old", "test/new", "test/newer", "test/more"];
    let rt = window(commented(rows, keys.iter().map(|key| note(key, "看这里")).collect()));
    let at = |key: &str| element(&rt, key).rect;
    let [x, _, width, _] = at(KEY);
    let [old, new, newer, more] = keys.map(at);
    let half = width / 2.0;
    assert!(is_near(old[0], x + 34.0) && is_near(old[2], half - 44.0) && is_near(new[0], x + half + 34.0));
    assert!(old[1] == new[1] && newer[1] > new[1] + new[3]);
    // The run goes on behind what is written in it, and ends after the last of it.
    let (first, second, after) = (at(&row(1)), at(&row(3)), at(&row(5)));
    assert!(is_near(first[3], 20.2) && is_near(second[3], 19.2), "{first:?} {second:?}");
    assert!(is_near(after[1], more[1] + more[3] + 5.0), "the end of the run: {after:?} {more:?}");
    // The empty side of a pair cannot be written about.
    let way = |index, side| shown(&rt, &part(index, DiffPress::Comment(side))).is_some();
    assert_eq!([way(1, ChangeSide::Old), way(1, ChangeSide::New)], [true, true]);
    assert_eq!([way(3, ChangeSide::Old), way(3, ChangeSide::New)], [false, true]);
}
