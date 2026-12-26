//! Folders and files: the keyboard in them, what a reader finds, and that only rows in view are made.

use super::*;
use crate::theme::Tone;

const FILES: &str = "test/files";

/// `docs` (closed), `src` with `lib.rs` and the folder `views` (open) with `page.rs`, `Cargo.toml`.
fn files() -> Vec<TreeRow> {
    vec![
        TreeRow::new(text("docs")).folder(false),
        TreeRow::new(text("src")).folder(true),
        TreeRow::new(text("views")).folder(true).depth(1),
        TreeRow::new(text("page.rs")).depth(2).change(text("M"), Tone::Warning),
        TreeRow::new(text("lib.rs")).depth(1).meta(text("4 KB")),
        TreeRow::new(text("Cargo.toml")),
    ]
}

fn tree(rows: Vec<TreeRow>, chosen: Option<usize>) -> Tree {
    Tree::new(FILES, text("文件"), rows, chosen)
}

fn at(path: &str) -> String {
    tree_row_key(FILES, path)
}

fn focused_path(rt: &Runtime<Window>) -> Option<String> {
    focused(rt)?.strip_prefix("test/files#").map(str::to_owned)
}

#[test]
fn the_arrows_go_through_the_rows_and_open_and_close_folders() {
    let mut rt = window(nodes![tree(files(), None)]);
    press_key(&mut rt, Key::Tab);
    assert_eq!(focused_path(&rt).as_deref(), Some("docs"));

    // To the right a closed folder opens; the page puts its rows there.
    press_key(&mut rt, Key::Right);
    assert_eq!((sent(&mut rt), focused_path(&rt).as_deref()), (vec![choose(FILES, 0)], Some("docs")));
    press_key(&mut rt, Key::Down);
    press_key(&mut rt, Key::Down);
    press_key(&mut rt, Key::Down);
    assert_eq!(focused_path(&rt).as_deref(), Some("src/views/page.rs"));
    // Where nothing opens the arrow goes on, and where nothing closes to the folder around.
    press_key(&mut rt, Key::Right);
    assert_eq!(focused_path(&rt).as_deref(), Some("src/lib.rs"));
    press_key(&mut rt, Key::Up);
    press_key(&mut rt, Key::Left);
    assert_eq!(focused_path(&rt).as_deref(), Some("src/views"));
    press_key(&mut rt, Key::Right);
    assert_eq!(focused_path(&rt).as_deref(), Some("src/views/page.rs"), "an open folder is gone into");
    press_key(&mut rt, Key::Left);
    assert!(sent(&mut rt).is_empty());
    press_key(&mut rt, Key::Left);
    assert_eq!((sent(&mut rt), focused_path(&rt).as_deref()), (vec![choose(FILES, 2)], Some("src/views")));

    press_key(&mut rt, Key::End);
    press_key(&mut rt, Key::Down);
    assert_eq!(focused_path(&rt).as_deref(), Some("Cargo.toml"), "it does not start again at the top");
    press_key(&mut rt, Key::Enter);
    press_key(&mut rt, space());
    assert_eq!(sent(&mut rt), [choose(FILES, 5), choose(FILES, 5)]);
    press_key(&mut rt, Key::Home);
    assert_eq!(focused_path(&rt).as_deref(), Some("docs"));

    press_at(&mut rt, &at("src/lib.rs"));
    assert_eq!((sent(&mut rt), focused_path(&rt).as_deref()), (vec![choose(FILES, 4)], Some("src/lib.rs")));
}

#[test]
fn tab_stops_once_at_the_row_that_had_the_keyboard_or_is_chosen() {
    let after = || Button::new("test/after", text("之后")).press("sample.go");
    let mut rt = window(nodes![tree(files(), Some(4)), after()]);
    assert_eq!(stops(&mut rt), [at("src/lib.rs"), text("test/after")]);

    focus(&mut rt, &at("src/lib.rs"));
    press_key(&mut rt, Key::Up);
    press_key(&mut rt, Key::Tab);
    assert_eq!(focused(&rt).as_deref(), Some("test/after"));
    rt.key(KeyEvent { key: Key::Tab, mods: Mods { shift: true, ..Mods::NONE } });
    settle(&mut rt);
    assert_eq!(focused_path(&rt).as_deref(), Some("src/views/page.rs"), "back to where it was");
}

#[test]
fn the_keyboard_stays_on_a_file_while_others_come_and_go() {
    let mut rt = window(nodes![tree(files(), None)]);
    focus(&mut rt, &at("src/lib.rs"));
    let mut more = files();
    more.insert(0, TreeRow::new(text("a.txt")));
    more.insert(3, TreeRow::new(text("a.rs")).depth(1));
    show(&mut rt, nodes![tree(more, None)]);
    assert_eq!(focused_path(&rt).as_deref(), Some("src/lib.rs"));
    press_key(&mut rt, Key::Enter);
    assert_eq!(sent(&mut rt), [choose(FILES, 6)], "and it is the file at its new place that is chosen");
    // The file goes; Tab still finds the tree.
    let rows = files().into_iter().filter(|row| row.label != ChoiceLabel::Text(text("lib.rs"))).collect();
    show(&mut rt, nodes![tree(rows, None)]);
    press_key(&mut rt, Key::Tab);
    assert!(focused_path(&rt).is_some(), "{:?}", focused(&rt));
}

#[test]
fn a_row_that_cannot_be_used_is_passed_by() {
    let rows = vec![
        TreeRow::new(text("a.txt")),
        TreeRow::new(text("还有 12 项")).enabled(false),
        TreeRow::new(text("b.txt")),
        TreeRow::new(text("b.txt")),
    ];
    let mut rt = window(nodes![tree(rows, None)]);
    press_key(&mut rt, Key::Tab);
    press_key(&mut rt, Key::Down);
    assert_eq!(focused_path(&rt).as_deref(), Some("b.txt"));
    press_key(&mut rt, Key::Up);
    press_key(&mut rt, Key::Right);
    assert_eq!(focused_path(&rt).as_deref(), Some("b.txt"));
    press_at(&mut rt, &at("还有 12 项"));
    assert!(sent(&mut rt).is_empty());
    // Two rows of one name are two rows.
    assert!(shown(&rt, &at("b.txt#3")).is_some());
}

#[test]
fn a_reader_hears_where_a_row_is_and_what_is_said_about_it() {
    let rt = window(nodes![tree(files(), Some(3))]);
    let list = read(&rt, FILES);
    assert_eq!((list.role(), list.label()), (A11yRole::Tree, Some("文件")));

    // The tree of the system counts levels and places from 0.
    let folder = read(&rt, &at("src/views"));
    assert_eq!((folder.role(), folder.label(), folder.is_expanded()), (A11yRole::TreeItem, Some("views"), Some(true)));
    assert_eq!((folder.level(), folder.position_in_set(), folder.size_of_set()), (Some(1), Some(0), Some(2)));
    assert_eq!(read(&rt, &at("docs")).is_expanded(), Some(false));
    let page = read(&rt, &at("src/views/page.rs"));
    assert_eq!((page.is_expanded(), page.is_selected(), page.description()), (None, Some(true), Some("M")));
    let last = read(&rt, &at("Cargo.toml"));
    assert_eq!((last.position_in_set(), last.size_of_set()), (Some(2), Some(3)));
    assert_eq!(read(&rt, &at("src/lib.rs")).description(), Some("4 KB"));
}

#[test]
fn rows_are_as_high_and_as_far_in_as_in_the_released_client() {
    let rt = window(nodes![tree(files(), None)]);
    let row = |path: &str| element(&rt, &at(path)).rect;
    assert_eq!(row("docs")[3], 26.0);
    assert_eq!(row("src")[1] - row("docs")[1], 26.0);
    let list = window(nodes![tree(files(), None).list()]);
    let [x, y, _, height] = element(&list, &at("docs")).rect;
    let around = element(&list, FILES).rect;
    assert_eq!((x - around[0], y - around[1], height), (8.0, 4.0, 32.0));
}

#[test]
fn of_ten_thousand_files_those_in_view_are_made() {
    let rows = |count: usize| (0..count).map(|at| TreeRow::new(format!("{at:05}.txt"))).collect();
    let page = |count: usize| nodes![Stack::column("test/view").scrolls_at(520).child(tree(rows(count), None))];
    let mut rt = window(page(10_000));
    let made = |rt: &Runtime<Window>| {
        let keys = rt.elements().into_iter().filter_map(|info| info.key);
        keys.filter(|key| key.starts_with("test/files#")).count()
    };
    assert!((20..200).contains(&made(&rt)), "{} rows", made(&rt));
    press_key(&mut rt, Key::Tab);
    press_key(&mut rt, Key::End);
    assert_eq!(focused_path(&rt).as_deref(), Some("09999.txt"));
    assert!(made(&rt) < 200, "{} rows", made(&rt));
    let last = element(&rt, &at("09999.txt")).rect;
    let view = element(&rt, "test/view").rect;
    assert!(last[1] >= view[1] && last[1] + last[3] <= view[1] + view[3] + 0.5, "{last:?} is not in {view:?}");
}
