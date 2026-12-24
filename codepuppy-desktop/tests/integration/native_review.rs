//! What the last turn of a chat changed, as the user reads it on the workspace page: file by file, folded
//! and unfolded, from block to block, on one side and on two. The engine compares; here it speaks its own
//! protocol and says what a test had a turn change.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::collections::BTreeMap;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_ui::host::{Env, Runtime};
use codepuppy_ui::{DiffPress, Message, diff_part_key, list_item_key};
use feature_workspace::TURN_KEY;
use serde_json::{Value, json};

use crate::entrypoints::*;
use crate::support::*;

const WIDE: (f32, f32) = (1280.0, 1000.0);
/// The rail beside the chat gets what the chat leaves, which is too little for two sides here.
const NARROW: (f32, f32) = (1100.0, 1000.0);

fn window(world: &World, folder: Option<&str>) -> (DesktopHost, Runtime<WindowShell>) {
    let root = world.directory();
    let folder = folder.map(|name| CanonicalDirectory::new(format!("{}/{name}", root.as_str())).unwrap());
    let host = world.compose().desktop_host(world.config(Some(folder.unwrap_or(root))));
    let rt = opened(host.open_window(Surface::Conversation).headless(WIDE, Env::new(false, 2.0)));
    (host, rt)
}

/// Has the operating system hand over the link to a chat of `folder` of the workspace.
fn open_chat(world: &World, rt: &Runtime<WindowShell>, folder: &str, session: &str) {
    let directory = format!("{}{folder}", world.directory().as_str()).replace('/', "%2F");
    let link = format!("codepuppy://chat?directory={directory}&session={session}");
    host_of(rt).ingest_deep_link(&link).unwrap();
}

/// Shows the changes of the last turn.
fn look(rt: &mut Runtime<WindowShell>) {
    go(rt, Surface::Workspace);
    press(rt, "workspace/tab-turn");
}

/// The text of every row in view, by its place, but for that of the button of a whole file. The head of a
/// file begins with whether it is open. What is only read out is left out.
fn rows(rt: &Runtime<WindowShell>) -> Vec<(usize, String)> {
    let elements = rt.elements();
    let read = rt.accessibility_tree().nodes;
    let is_open: BTreeMap<_, _> =
        read.iter().filter_map(|(_, node)| Some((node.author_id()?, node.is_expanded()?))).collect();
    let place = |key: &str| key.strip_prefix(TURN_KEY)?.strip_prefix('#')?.parse::<usize>().ok();
    let mut rows: Vec<(usize, String)> = elements
        .iter()
        .filter_map(|info| {
            let place = place(info.key.as_deref()?)?;
            let (below, whole) = (format!("{}/", info.path), format!(":{}", DiffPress::Whole.part()));
            let texts = elements.iter().filter(|inner| inner.path.starts_with(&below) && !inner.path.contains(&whole));
            let texts = texts.filter(|inner| inner.label.is_none()).filter_map(|inner| inner.text.as_deref());
            let open = is_open.get(part(place, DiffPress::Open).as_str()).map(|open| if *open { "▾" } else { "▸" });
            let words = open.into_iter().chain(texts.filter(|text| !text.trim().is_empty()));
            Some((place, words.collect::<Vec<_>>().join(" ")))
        })
        .collect();
    rows.sort();
    rows
}

fn texts(rt: &Runtime<WindowShell>) -> Vec<String> {
    rows(rt).into_iter().map(|(_, text)| text).collect()
}

fn part(row: usize, press: DiffPress) -> String {
    diff_part_key(TURN_KEY, row, press)
}

fn file(path: &str, status: &str, (additions, deletions): (u32, u32), patch: &str) -> Value {
    json!({ "file": path, "status": status, "additions": additions, "deletions": deletions, "patch": patch })
}

/// Two places of one file, a new file, one that is gone and a picture, all of a folder of the repository,
/// and a file beside that folder.
fn changed() -> Vec<Value> {
    let same: String = (3..=502).map(|line| format!(" same {line}\n")).collect();
    let main = format!(
        "--- a/site/src/main.rs\n+++ b/site/src/main.rs\n@@ -1,503 +1,504 @@\n one\n-two\n+zwei\n+drei\n{same}-end\n+ende\n"
    );
    vec![
        file("site/src/main.rs", "modified", (3, 2), &main),
        file("site/new.md", "added", (1, 0), "--- /dev/null\n+++ b/site/new.md\n@@ -0,0 +1 @@\n+# 新\n"),
        file("site/old.txt", "deleted", (0, 1), "--- a/site/old.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-old\n"),
        file("site/logo.png", "added", (0, 0), ""),
        file("shared.rs", "modified", (1, 1), "--- a/shared.rs\n+++ b/shared.rs\n@@ -1 +1 @@\n-a\n+b\n"),
    ]
}

const FILES: [&str; 5] =
    ["▸ src/main.rs +3 −2", "▸ new.md Added +1", "▸ old.txt Deleted −1", "▸ logo.png Added +0", "▸ shared.rs +1 −1"];

/// The turn changes files, and the page shows them as the user opens them.
#[test]
fn the_changes_of_a_turn_are_read_file_by_file_from_block_to_block_and_on_two_sides() {
    let world = World::new("review-turn");
    repository(
        &world.folder.path,
        &[("site/src/main.rs", "one\nzwei\n"), ("site/new.md", "# 新\n"), ("shared.rs", "b\n")],
    );
    let (_host, mut rt) = window(&world, Some("site"));
    ready_to_chat(&world, &mut rt, "acct_review");
    look(&mut rt);
    let clean = Some(Message::WorkspaceTurnClean.key());
    assert_eq!(says(&rt, "workspace/turn-state"), clean, "nothing was asked yet");
    go(&mut rt, Surface::Conversation);
    let session = send(&world, &mut rt, "change the site");
    look(&mut rt);
    until(&mut rt, "that nothing changed yet", |rt| says(rt, "workspace/turn-state") == clean);

    // With the end of the turn the page has what it changed, and asks no more then.
    world.engine.state().chats.get_mut(&session).unwrap().changed = changed();
    world.engine.end_turn(&session);
    until(&mut rt, "the files", |rt| !rows(rt).is_empty());
    assert_eq!(text_of(&rt, "workspace/turn-summary").as_deref(), Some("Files: 5 · +5 −4"));
    assert_eq!(texts(&rt), FILES);
    refresh(&mut rt);
    let asked = world.engine.asked(&format!("GET /api/session/{session}/diff"));
    (0..5).for_each(|_| refresh(&mut rt));
    assert_eq!(world.engine.asked(&format!("GET /api/session/{session}/diff")), asked);
    assert_accessible(&rt);

    // One file: its lines with their numbers, and what is the same folded.
    press(&mut rt, &part(0, DiffPress::Open));
    let opened = [
        "▾ src/main.rs +3 −2",
        "Change 1 / 2",
        "Show 1 unchanged lines",
        "2 − two",
        "2 + zwei",
        "3 + drei",
        "Show 500 unchanged lines",
        "503 − end",
        "504 + ende",
    ];
    assert_eq!(texts(&rt)[..9], opened);
    assert_eq!(texts(&rt)[9..], FILES[1..]);
    press(&mut rt, &part(2, DiffPress::Open));
    assert_eq!(texts(&rt)[2..4], ["1 one", "2 − two"]);

    // Only what is in view is drawn of a long run, and the next block is gone to however far it is.
    press(&mut rt, &part(6, DiffPress::Open));
    assert_eq!(texts(&rt)[6], "4 same 3");
    let end = list_item_key(TURN_KEY, 407);
    assert!(element(&rt, &end).is_none() && rows(&rt).len() < 100, "{:?}", rows(&rt).len());
    press(&mut rt, &part(1, DiffPress::NextBlock));
    until(&mut rt, "the last block", |rt| rows(rt).contains(&(407, String::from("503 − end"))));
    assert_eq!(out_of_view(&rt, &[&end]), Vec::<&str>::new());
    assert!(rows(&rt).contains(&(406, String::from("Show 100 unchanged lines"))));
    scroll_to_top(&mut rt);
    assert_eq!(texts(&rt)[1], "Change 2 / 2");
    // At the last one the button brings it into view again.
    press(&mut rt, &part(1, DiffPress::NextBlock));
    until(&mut rt, "the last block again", |rt| rows(rt).contains(&(407, String::from("503 − end"))));
    scroll_to_top(&mut rt);
    press(&mut rt, &part(1, DiffPress::PreviousBlock));
    assert_eq!(texts(&rt)[1], "Change 1 / 2");

    // Closed and opened again the file is as it was at first.
    press(&mut rt, &part(0, DiffPress::Open));
    assert_eq!(texts(&rt), FILES);
    press(&mut rt, &part(0, DiffPress::Open));
    assert_eq!(texts(&rt)[..9], opened);

    // Two sides, as long as there is room for them.
    press(&mut rt, "workspace/turn-split");
    assert_eq!(texts(&rt)[3..5], ["2 two 2 zwei", "3 drei"]);
    rt.set_viewport(NARROW, 2.0);
    refresh(&mut rt);
    refresh(&mut rt);
    assert!(element(&rt, "workspace/turn-split").unwrap().disabled);
    assert_eq!(texts(&rt)[3..5], ["2 − two", "2 + zwei"]);
    rt.set_viewport(WIDE, 2.0);
    refresh(&mut rt);
    refresh(&mut rt);
    assert_eq!(texts(&rt)[3], "2 two 2 zwei");
    press(&mut rt, "workspace/turn-unified");

    // All of them at once: the picture has no lines.
    press(&mut rt, "workspace/turn-all");
    let all = texts(&rt);
    assert_eq!(
        all[9..],
        [
            "▾ new.md Added +1",
            "1 + # 新",
            "▾ old.txt Deleted −1",
            "1 − old",
            "▾ logo.png Added +0",
            "This file has no text changes to show",
            "▾ shared.rs +1 −1",
            "1 − a",
            "1 + b",
        ]
    );
    // What is gone, and what is not in this folder, cannot be looked at as a whole.
    let whole: Vec<usize> = (0..18).filter(|row| element(&rt, &part(*row, DiffPress::Whole)).is_some()).collect();
    assert_eq!(whole, [0, 9, 13]);
    press(&mut rt, &part(9, DiffPress::Whole));
    until(&mut rt, "the file", |rt| text_of(rt, "workspace/preview-text").as_deref() == Some("# 新\n"));
    press(&mut rt, "workspace/turn-all");
    assert_eq!(texts(&rt), FILES);

    // The list of files marks what the turn changed, and leads to its lines.
    press(&mut rt, "workspace/tab-files");
    until(&mut rt, "the files", |rt| offers(rt, "workspace/file", "new.md · Added").is_some());
    choose(&mut rt, "workspace/file", "▸ src");
    until(&mut rt, "the folder", |rt| offers(rt, "workspace/file", "  main.rs · Modified").is_some());
    choose(&mut rt, "workspace/file", "  main.rs · Modified");
    assert_eq!(texts(&rt)[..9], opened);
    press(&mut rt, &part(0, DiffPress::Open));

    // The next turn has changes of its own.
    go(&mut rt, Surface::Conversation);
    send(&world, &mut rt, "now nothing");
    look(&mut rt);
    until(&mut rt, "that nothing changed yet", |rt| says(rt, "workspace/turn-state") == clean);
    drop((_host, rt));

    // The engine keeps them, so they are there after a restart, folded again.
    world.engine.state().chats.get_mut(&session).unwrap().changed = changed();
    let (_host, mut rt) = window(&world, Some("site"));
    open_chat(&world, &rt, "/site", &session);
    look(&mut rt);
    until(&mut rt, "the files", |rt| !rows(rt).is_empty());
    assert_eq!(texts(&rt), FILES);
}

fn scroll_to_top(rt: &mut Runtime<WindowShell>) {
    let head = "workspace/turn-head";
    for _ in 0..400 {
        if element(rt, head).is_some() && out_of_view(rt, &[head]).is_empty() {
            return;
        }
        rt.wheel(WIDE.0 - 100.0, 500.0, 400.0);
        rt.frame(1.0 / 60.0);
        rt.settle_all();
        rt.frame(0.0);
    }
    panic!("the page did not scroll back");
}

/// A folder without version control, an engine that cannot say, and one that is gone.
#[test]
fn what_keeps_the_changes_from_the_page_is_said_and_read_again_works() {
    let world = World::new("review-refused");
    let (_host, mut rt) = window(&world, None);
    ready_to_chat(&world, &mut rt, "acct_review_refused");
    let session = send(&world, &mut rt, "change it");
    look(&mut rt);
    until(&mut rt, "that there is no repository", |rt| {
        says(rt, "workspace/turn-state") == Some(Message::WorkspaceTurnNoRepository.key())
    });
    assert_eq!(says(&rt, "workspace/turn-next"), Some(Message::WorkspaceTurnNoRepositoryNext.key()));

    repository(&world.folder.path, &[("a.rs", "b\n")]);
    world.engine.state().compares_nothing = true;
    world.engine.end_turn(&session);
    let failed =
        |rt: &Runtime<WindowShell>| says(rt, "workspace/turn-state") == Some(Message::WorkspaceTurnFailed.key());
    until(&mut rt, "the failure", failed);
    press(&mut rt, "workspace/turn-read");
    until(&mut rt, "the failure again", failed);
    let mut state = world.engine.state();
    state.compares_nothing = false;
    state.chats.get_mut(&session).unwrap().changed =
        vec![file("a.rs", "modified", (1, 1), "--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-a\n+b\n")];
    drop(state);
    press(&mut rt, "workspace/turn-read");
    until(&mut rt, "the file", |rt| texts(rt) == ["▸ a.rs +1 −1"]);

    // The engine ends: what was read stays.
    world.engine.crash();
    refresh(&mut rt);
    assert_eq!(texts(&rt), ["▸ a.rs +1 −1"]);
    drop((_host, rt));

    // One that does not come up reads nothing. It is started again when the user asks once more.
    world.engine.state().broken = true;
    let (_host, mut rt) = window(&world, None);
    open_chat(&world, &rt, "", &session);
    look(&mut rt);
    until(&mut rt, "the failure", failed);
    world.engine.state().broken = false;
    let starts = world.engine.start_count();
    press(&mut rt, "workspace/turn-read");
    until(&mut rt, "the file", |rt| texts(rt) == ["▸ a.rs +1 −1"]);
    assert!(world.engine.start_count() > starts);
}
