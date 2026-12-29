//! What the last turn of a chat changed, as the user reads it on the workspace page: file by file, folded
//! and unfolded, from block to block, on one side and on two, and what is written about their lines. The
//! engine compares; here it speaks its own protocol and says what a test had a turn change.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/rail.rs"]
mod rail;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::collections::BTreeMap;
use std::fs;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::layout::LayoutKey;
use codepuppy_contracts::session::ChangeSide;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_ui::components::{ChangesHead, all_files_key};
use codepuppy_ui::host::{Env, Key, Mods, Runtime};
use codepuppy_ui::{DiffPress, I18nCatalog, Locale, Message, diff_part_key, list_item_key};
use feature_conversation::COMMENTS;
use feature_workspace::{TURN_COMMENT_KEY, TURN_COMMENTS_KEY, TURN_KEY, TURN_LAYOUT_KEY, WorkspaceTab};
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
    rail::turn_to(rt, WorkspaceTab::Review);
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
    // The notes under a line are keyed as their row, and so is what the list puts them in.
    rows.dedup();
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
    go(&mut rt, Surface::Workspace);
    assert!(element(&rt, WorkspaceTab::Review.key()).is_none(), "a new chat changed nothing");
    go(&mut rt, Surface::Conversation);
    let clean = Some(Message::WorkspaceTurnClean.key());
    let session = send(&world, &mut rt, "change the site");
    look(&mut rt);
    until(&mut rt, "that nothing changed yet", |rt| says(rt, "workspace/turn-state") == clean);

    // With the end of the turn the page has what it changed, and asks no more then.
    world.engine.state().chats.get_mut(&session).unwrap().changed = changed();
    world.engine.end_turn(&session);
    until(&mut rt, "the files", |rt| !rows(rt).is_empty());
    let head = node(&rt, "workspace/turn-head").unwrap();
    let head = <&ChangesHead>::try_from(&head).unwrap();
    assert_eq!((head.files, head.additions, head.deletions), (5, 5, 4));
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
    let sides = |split: usize| list_item_key(TURN_LAYOUT_KEY, split);
    press(&mut rt, &sides(1));
    assert_eq!(texts(&rt)[3..5], ["2 two 2 zwei", "3 drei"]);
    rt.set_viewport(NARROW, 2.0);
    refresh(&mut rt);
    refresh(&mut rt);
    assert!(element(&rt, &sides(1)).unwrap().disabled);
    assert_eq!(texts(&rt)[3..5], ["2 − two", "2 + zwei"]);
    rt.set_viewport(WIDE, 2.0);
    refresh(&mut rt);
    refresh(&mut rt);
    assert_eq!(texts(&rt)[3], "2 two 2 zwei");
    press(&mut rt, &sides(0));

    // All of them at once: the picture has no lines.
    press(&mut rt, &all_files_key("workspace/turn-head"));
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
    until(&mut rt, "the file", |rt| rail::reads(rt).as_deref() == Some("# 新\n"));
    rail::turn_to(&mut rt, WorkspaceTab::Review);
    press(&mut rt, &all_files_key("workspace/turn-head"));
    assert_eq!(texts(&rt), FILES);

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
    wheel_to(rt, "workspace/turn-head", 400.0);
}

/// Turns the wheel over the changes, by `points` at a time, until what is keyed `key` is there and in view.
fn wheel_to(rt: &mut Runtime<WindowShell>, key: &str, points: f32) {
    for _ in 0..400 {
        if element(rt, key).is_some() && out_of_view(rt, &[key]).is_empty() {
            return;
        }
        rt.wheel(WIDE.0 - 100.0, 500.0, points);
        rt.frame(1.0 / 60.0);
        rt.settle_all();
        rt.frame(0.0);
    }
    panic!("the page did not scroll to {key}");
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

    // One that Git cannot read is not a folder without one.
    let failed =
        |rt: &Runtime<WindowShell>| says(rt, "workspace/turn-state") == Some(Message::WorkspaceTurnFailed.key());
    repository(&world.folder.path, &[("a.rs", "b\n")]);
    let head = world.folder.path.join(".git/HEAD");
    let kept = std::fs::read(&head).unwrap();
    std::fs::write(&head, "broken").unwrap();
    world.engine.say(&session, "one moment");
    until(&mut rt, "that the repository cannot be read", failed);
    std::fs::write(&head, kept).unwrap();
    press(&mut rt, "workspace/turn-read");
    let clean = Some(Message::WorkspaceTurnClean.key());
    until(&mut rt, "that nothing changed", |rt| says(rt, "workspace/turn-state") == clean);

    world.engine.state().compares_nothing = true;
    world.engine.end_turn(&session);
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

const SAVE: &str = "workspace/turn-comment-save";

/// The way to a comment on the line in `row`.
fn way(row: usize, side: ChangeSide) -> String {
    part(row, DiffPress::Comment(side))
}

/// The comments over the composer, each as it is called there and with whether it is of an older version.
fn chips(rt: &Runtime<WindowShell>) -> Vec<(String, bool)> {
    let outdated = I18nCatalog::new(Locale::EnUs).text(Message::ConversationCommentOutdated);
    let chip = |at: usize| {
        let key = format!("{COMMENTS}-{at}");
        let is_old = reads(rt, &key)?.contains(outdated);
        Some((label_of(rt, &format!("{key}:open"))?, is_old))
    };
    (0..).map_while(chip).collect()
}

/// The text of the message the engine got last.
fn posted(world: &World) -> String {
    world.engine.state().posted.last().unwrap()["text"].as_str().unwrap().to_owned()
}

/// A chat whose last turn changed files, with the first of them open.
fn reviewed(world: &World, rt: &mut Runtime<WindowShell>, subject: &str) -> String {
    ready_to_chat(world, rt, subject);
    let session = send(world, rt, "change the site");
    world.engine.state().chats.get_mut(&session).unwrap().changed = changed();
    world.engine.end_turn(&session);
    look(rt);
    until(rt, "the files", |rt| !rows(rt).is_empty());
    press(rt, &part(0, DiffPress::Open));
    session
}

/// The user writes on lines of the changes, and the next message takes that along as the released client sends it.
/// A message that may not go leaves it where it is.
#[test]
fn what_is_written_on_a_line_goes_with_the_next_message() {
    let world = World::new("review-comments");
    repository(&world.folder.path, &[("site/src/main.rs", "one\nzwei\n")]);
    let (_host, mut rt) = window(&world, Some("site"));
    reviewed(&world, &mut rt, "acct_review_comments");

    // The way there leads into the field. Return begins a line there, and with the command key it is written.
    assert_eq!(texts(&rt)[4], "2 + zwei");
    press(&mut rt, &way(4, ChangeSide::New));
    until(&mut rt, "the field", |rt| focused(rt).as_deref() == Some(TURN_COMMENT_KEY));
    assert!(element(&rt, SAVE).unwrap().disabled, "there is nothing to say yet");
    type_text(&mut rt, "为什么是 zwei？");
    key(&mut rt, Key::Enter, Mods::NONE);
    type_text(&mut rt, "还要 drei 吗");
    assert_eq!(value(&rt, TURN_COMMENT_KEY), "为什么是 zwei？\n还要 drei 吗");
    key(&mut rt, Key::Enter, Mods::CMD);
    assert_eq!(texts(&rt)[5], "为什么是 zwei？\n还要 drei 吗");
    assert!(element(&rt, TURN_COMMENT_KEY).is_none());
    until(&mut rt, "the way there again", |rt| focused(rt) == Some(way(4, ChangeSide::New)));
    let first = (String::from("main.rs:2 · \"为什么是 zwei？ 还要 drei 吗\""), false);
    assert_eq!(chips(&rt), std::slice::from_ref(&first));
    assert_accessible(&rt);

    // Escape gives one up; what was there before stays as it was.
    press(&mut rt, &way(4, ChangeSide::New));
    fill(&mut rt, TURN_COMMENT_KEY, "nothing");
    key(&mut rt, Key::Escape, Mods::NONE);
    assert_eq!((element(&rt, TURN_COMMENT_KEY).is_none(), chips(&rt).len()), (true, 1));

    // A word that may not be sent keeps the whole message back, and nothing of it is lost.
    press(&mut rt, &way(3, ChangeSide::Old));
    fill(&mut rt, TURN_COMMENT_KEY, "一个合成词");
    press(&mut rt, SAVE);
    let second = |words: &str| (format!("main.rs:2 · \"{words}\""), false);
    assert_eq!(chips(&rt), [first.clone(), second("一个合成词")]);
    let sent = world.engine.prompts();
    press(&mut rt, "conversation/send");
    refresh(&mut rt);
    assert_eq!((world.engine.prompts(), chips(&rt).len()), (sent, 2));
    press(&mut rt, &format!("{TURN_COMMENTS_KEY}-2:edit"));
    empty(&mut rt, TURN_COMMENT_KEY);
    fill(&mut rt, TURN_COMMENT_KEY, "two 还在用");
    press(&mut rt, SAVE);
    assert_eq!(chips(&rt), [first, second("two 还在用")]);

    // The comments alone are a message, and gone once the engine has it.
    press(&mut rt, feature_conversation::COMPOSER);
    key(&mut rt, Key::Enter, Mods::NONE);
    until(&mut rt, "the message", |_| world.engine.prompts() > sent);
    until(&mut rt, "that it has them", |rt| chips(rt).is_empty());
    let excerpt = [
        "  hunk:",
        "  ```diff",
        "  @@ -1,5 +1,6 @@",
        "   one",
        "  -two",
        "  +zwei",
        "  +drei",
        "   same 3",
        "   same 4",
        "   same 5",
        "  ```",
    ]
    .join("\n");
    let block = [
        "<review-comments>\n- src/main.rs:2 (new, add)\n  > zwei",
        &excerpt,
        "  note: 为什么是 zwei？\n    还要 drei 吗\n- src/main.rs:2 (old, del)\n  > two",
        &excerpt,
        "  note: two 还在用\n</review-comments>",
    ];
    assert_eq!(posted(&world), block.join("\n"));
    assert!(!texts(&rt).iter().any(|text| text.contains("zwei？")));

    // In the chat each stands as it was written, not as the model reads it.
    let notes = |rt: &Runtime<WindowShell>| -> Vec<String> {
        let elements = rt.elements();
        let is_note = |key: &str| key.contains(":comment-") && key.ends_with(":note");
        let notes = elements.iter().filter(|info| info.key.as_deref().is_some_and(is_note));
        notes.filter_map(|info| info.text.as_deref().map(str::to_owned)).collect()
    };
    until(&mut rt, "the comments in the chat", |rt| !notes(rt).is_empty());
    assert_eq!(notes(&rt), ["为什么是 zwei？\n还要 drei 吗", "two 还在用"]);
    assert!(!rt.elements().iter().any(|info| info.text.as_deref().is_some_and(|text| text.contains("<review-"))));
}

/// A comment leads back to its line, however far down it is and whatever the rail shows. When its file changed
/// since, it says so, leads to the file, and tells the model.
#[test]
fn a_comment_leads_to_its_line_and_says_when_that_is_not_as_it_was() {
    let world = World::new("review-jump");
    repository(&world.folder.path, &[("site/src/main.rs", "one\nzwei\n")]);
    let (_host, mut rt) = window(&world, Some("site"));
    let session = reviewed(&world, &mut rt, "acct_review_jump");
    press(&mut rt, &part(6, DiffPress::Open));
    press(&mut rt, &part(1, DiffPress::NextBlock));
    until(&mut rt, "the last lines", |rt| rows(rt).contains(&(405, String::from("403 same 402"))));
    press(&mut rt, &way(405, ChangeSide::New));
    until(&mut rt, "the whole field", |rt| out_of_view(rt, &[TURN_COMMENT_KEY, SAVE]).is_empty());
    fill(&mut rt, TURN_COMMENT_KEY, "这里");
    press(&mut rt, SAVE);
    assert_eq!(chips(&rt), [(String::from("main.rs:403 · \"这里\""), false)]);

    // The file is closed, another page is shown, and then the rail is closed.
    scroll_to_top(&mut rt);
    press(&mut rt, &part(0, DiffPress::Open));
    assert_eq!(texts(&rt), FILES);
    rail::turn_to(&mut rt, WorkspaceTab::Files);
    key(&mut rt, Key::Text(String::from("b")), Mods { shift: true, ..Mods::CMD });
    assert!(element(&rt, WorkspaceTab::Files.key()).is_none(), "the rail is closed");
    let chip = format!("{COMMENTS}-0:open");
    press(&mut rt, &chip);
    let line = list_item_key(TURN_KEY, 405);
    until(&mut rt, "the line", |rt| focused(rt).as_deref() == Some(line.as_str()));
    assert!(rows(&rt).contains(&(406, String::from("这里"))));
    let [_, y, ..] = element(&rt, &line).unwrap().rect;
    assert!((250.0..750.0).contains(&y), "in the middle: {y}");
    fill(&mut rt, feature_conversation::COMPOSER, "more");
    press(&mut rt, "conversation/send");
    until(&mut rt, "that it has them", |rt| chips(rt).is_empty() && node(rt, "conversation/stop").is_some());
    assert!(posted(&world).starts_with("more\n<review-comments>\n- src/main.rs:403 (new, context)"));

    // The file changes once more after something was written about it.
    let again = |line: &str| {
        let patch = format!("@@ -1,1 +1,2 @@\n one\n+{line}\n");
        world.engine.state().chats.get_mut(&session).unwrap().changed =
            vec![file("site/src/main.rs", "modified", (1, 0), &patch)];
        world.engine.say(&session, "done");
    };
    again("uno");
    until(&mut rt, "the new changes", |rt| texts(rt) == ["▾ src/main.rs +1", "Show 1 unchanged lines", "2 + uno"]);
    press(&mut rt, &way(2, ChangeSide::New));
    fill(&mut rt, TURN_COMMENT_KEY, "uno?");
    press(&mut rt, SAVE);
    assert_eq!(chips(&rt), [(String::from("main.rs:2 · \"uno?\""), false)]);
    again("due");
    until(&mut rt, "that it is old", |rt| chips(rt) == [(String::from("main.rs:2 · \"uno?\""), true)]);
    assert!(!texts(&rt).iter().any(|text| text == "uno?"), "it is under no line that is not its own");
    press(&mut rt, &chip);
    until(&mut rt, "the file", |rt| focused(rt) == Some(part(0, DiffPress::Open)));
    world.engine.end_turn(&session);
    let before = world.engine.prompts();
    until(&mut rt, "the end of the turn", |rt| node(rt, "conversation/stop").is_none());
    press(&mut rt, "conversation/send");
    until(&mut rt, "the message", |_| world.engine.prompts() > before);
    let begins = "<review-comments>\n- src/main.rs:2 (new, add, outdated)\n  > uno\n";
    assert!(posted(&world).starts_with(begins), "{}", posted(&world));
}

/// What is typed on a line stays there when the user goes on with another one, with what the input method still holds.
#[test]
fn switching_comments_keeps_typed_and_composing_text_on_the_original_line() {
    use codepuppy_ui::host::Ime;
    use feature_workspace::{FeatureAction, TurnAction};

    let patch = "--- a/src/main.rs\n+++ b/src/main.rs\n@@ -1,9 +1,10 @@\n 1\n 2\n 3\n 4\n 5\n 6\n-7_old\n+seven\n 8\n+nine\n 10\n";
    let world = World::new("review-comment-switch");
    repository(&world.folder.path, &[("src/main.rs", "five\nsix\nseven\neight\nnine\nten\n")]);
    let (host, mut rt) = window(&world, None);
    ready_to_chat(&world, &mut rt, "acct_review_switch");
    let session = send(&world, &mut rt, "update main");
    world.engine.state().chats.get_mut(&session).unwrap().changed =
        vec![file("src/main.rs", "modified", (2, 1), patch)];
    world.engine.end_turn(&session);
    look(&mut rt);
    until(&mut rt, "the file", |rt| !rows(rt).is_empty());
    press(&mut rt, &part(0, DiffPress::Open));

    let row_of = |rt: &Runtime<WindowShell>, needle: &str| {
        rows(rt).into_iter().find(|(_, text)| text == needle).unwrap_or_else(|| panic!("{needle}: {:?}", rows(rt))).0
    };
    let r7 = row_of(&rt, "7 + seven");
    press(&mut rt, &way(r7, ChangeSide::New));
    until(&mut rt, "comment editor on line 7", |rt| focused(rt).as_deref() == Some(TURN_COMMENT_KEY));
    type_text(&mut rt, "检查");
    rt.ime(Ime::Preedit(String::from("边界"), None, Vec::new()));
    refresh(&mut rt);

    // Another line is chosen in the middle of a word: all of it stays where it was typed.
    let r9 = row_of(&rt, "9 + nine");
    press(&mut rt, &way(r9, ChangeSide::New));
    until(&mut rt, "comment editor on line 9", |rt| focused(rt).as_deref() == Some(TURN_COMMENT_KEY));
    assert_eq!(
        (chips(&rt), value(&rt, TURN_COMMENT_KEY)),
        (vec![(String::from("main.rs:7 · \"检查边界\""), false)], String::new()),
    );

    // The keyboard stays in the field, as when a screen reader presses the button, and the system says what it
    // composed there before it hears that it ended.
    type_text(&mut rt, "第九行");
    ime(&mut rt, Ime::Preedit(String::from("待定"), None, Vec::new()));
    let win = rt.state.window();
    host.workspace_action(
        win,
        FeatureAction::Review(TurnAction::EditComment(codepuppy_contracts::session::CommentId(1))),
    )
    .unwrap();
    rt.ime(Ime::Commit(String::from("待定")));
    refresh(&mut rt);
    assert_eq!(
        (chips(&rt), value(&rt, TURN_COMMENT_KEY)),
        (
            vec![
                (String::from("main.rs:7 · \"检查边界\""), false),
                (String::from("main.rs:9 · \"第九行待定\""), false),
            ],
            String::from("检查边界"),
        ),
    );
    type_text(&mut rt, "已核");
    ime(&mut rt, Ime::Preedit(String::from("实"), None, Vec::new()));
    press(&mut rt, SAVE);
    assert_eq!(
        chips(&rt),
        vec![
            (String::from("main.rs:7 · \"检查边界已核实\""), false),
            (String::from("main.rs:9 · \"第九行待定\""), false),
        ],
    );
}

/// What is typed on a line stays in its chat when the window opens the changes of another one.
#[test]
fn what_is_typed_on_a_line_outlives_a_look_at_another_chat() {
    let world = World::new("review-comment-left");
    repository(&world.folder.path, &[("site/src/main.rs", "one\nzwei\n")]);
    let (_host, mut rt) = window(&world, Some("site"));
    let first = reviewed(&world, &mut rt, "acct_review_left");
    press(&mut rt, &way(4, ChangeSide::New));
    until(&mut rt, "the field", |rt| focused(rt).as_deref() == Some(TURN_COMMENT_KEY));
    type_text(&mut rt, "还没写完");

    press(&mut rt, codepuppy_desktop::bindings::sidebar::NEW_CHAT_KEY);
    let second = send(&world, &mut rt, "another change");
    world.engine.state().chats.get_mut(&second).unwrap().changed = changed();
    world.engine.end_turn(&second);
    look(&mut rt);
    until(&mut rt, "the other files", |rt| texts(rt) == FILES);
    press(&mut rt, &part(0, DiffPress::Open));
    assert!(chips(&rt).is_empty(), "it is of the first chat");
    open_chat(&world, &rt, "/site", &first);
    until(&mut rt, "the first chat", |rt| chips(rt) == [(String::from("main.rs:2 · \"还没写完\""), false)]);

    // What the user takes away themselves is gone with what they were changing in it.
    look(&mut rt);
    until(&mut rt, "the files", |rt| texts(rt) == FILES);
    press(&mut rt, &part(0, DiffPress::Open));
    press(&mut rt, &format!("{TURN_COMMENTS_KEY}-1:edit"));
    until(&mut rt, "the field again", |rt| focused(rt).as_deref() == Some(TURN_COMMENT_KEY));
    type_text(&mut rt, "！");
    press(&mut rt, &format!("{COMMENTS}-0:remove"));
    assert!(chips(&rt).is_empty() && element(&rt, TURN_COMMENT_KEY).is_none());
}

/// The engine ends before it was asked what the turn changed: what the turn before changed is not said of this one.
#[test]
fn the_changes_of_a_turn_are_read_from_the_next_engine_when_the_first_one_ended_before() {
    let world = World::new("review-engine-ended");
    repository(&world.folder.path, &[("site/src/main.rs", "one\nzwei\n")]);
    let (_host, mut rt) = window(&world, Some("site"));
    let session = reviewed(&world, &mut rt, "acct_review_ended");
    send(&world, &mut rt, "another change");
    let clean = Some(Message::WorkspaceTurnClean.key());
    until(&mut rt, "that nothing changed yet", |rt| says(rt, "workspace/turn-state") == clean);
    let patch = "--- /dev/null\n+++ b/site/b.txt\n@@ -0,0 +1 @@\n+b\n";
    world.engine.state().chats.get_mut(&session).unwrap().changed = vec![file("site/b.txt", "added", (1, 0), patch)];
    world.engine.crash();
    until(&mut rt, "what this turn changed", |rt| texts(rt) == ["▸ b.txt Added +1"]);
}

/// The turn goes on between the picture and the press: the comment is not begun on the line that stands there now.
#[test]
fn a_comment_is_begun_on_the_line_that_was_pressed_or_on_none() {
    let world = World::new("review-comment-pressed");
    repository(&world.folder.path, &[("site/src/main.rs", "one\nzwei\n")]);
    let (host, mut rt) = window(&world, Some("site"));
    ready_to_chat(&world, &mut rt, "acct_review_pressed");
    let session = send(&world, &mut rt, "change the site");
    let changes = |line: &str| {
        let patch = format!("@@ -1,1 +1,2 @@\n one\n+{line}\n");
        world.engine.state().chats.get_mut(&session).unwrap().changed =
            vec![file("site/src/main.rs", "modified", (1, 0), &patch)];
        let read = world.engine.asked(&format!("GET /api/session/{session}/diff"));
        world.engine.say(&session, line);
        read
    };
    changes("eins");
    look(&mut rt);
    until(&mut rt, "the file", |rt| texts(rt) == ["▸ src/main.rs +1"]);
    press(&mut rt, &part(0, DiffPress::Open));
    assert_eq!(texts(&rt)[2], "2 + eins");

    let before = changes("zwei");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while world.engine.asked(&format!("GET /api/session/{session}/diff")) == before {
        assert!(std::time::Instant::now() < deadline, "nobody asked what changed");
        host.poll_background();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    host.flush_background();
    assert_eq!(texts(&rt)[2], "2 + eins", "it is not drawn yet");
    let (x, y) = rt.find(&way(2, ChangeSide::New)).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    refresh(&mut rt);
    assert_eq!((texts(&rt)[2].as_str(), value_of(&rt, TURN_COMMENT_KEY)), ("2 + zwei", None));
    assert_eq!(
        host.job_error(rt.state.window()),
        Some(codepuppy_desktop::HostError::OperationRefused(Message::AppItemChanged)),
    );
    press(&mut rt, &way(2, ChangeSide::New));
    fill(&mut rt, TURN_COMMENT_KEY, "warum?");
    press(&mut rt, SAVE);
    assert_eq!(chips(&rt), [(String::from("main.rs:2 · \"warum?\""), false)]);
}

/// A file of the open folder and one beside it have the same name below it and in the repository: each is opened and
/// written about for itself, and the model hears which one is meant.
#[test]
fn two_files_with_the_same_name_in_the_folder_and_above_it_stay_apart() {
    let world = World::new("review-same-name");
    repository(&world.folder.path, &[("README.md", "top\n"), ("site/README.md", "site\n")]);
    let (_host, mut rt) = window(&world, Some("site"));
    ready_to_chat(&world, &mut rt, "acct_review_same_name");
    let session = send(&world, &mut rt, "write both");
    let new = |path: &str, line: &str| {
        file(path, "added", (1, 0), &format!("--- /dev/null\n+++ b/{path}\n@@ -0,0 +1 @@\n+{line}\n"))
    };
    world.engine.state().chats.get_mut(&session).unwrap().changed =
        vec![new("README.md", "top"), new("site/README.md", "site")];
    world.engine.end_turn(&session);
    look(&mut rt);
    until(&mut rt, "the files", |rt| texts(rt) == ["▸ README.md Added +1"; 2]);
    press(&mut rt, &part(1, DiffPress::Open));
    assert_eq!(texts(&rt), ["▸ README.md Added +1", "▾ README.md Added +1", "1 + site"]);
    press(&mut rt, &part(0, DiffPress::Open));
    assert_eq!(texts(&rt), ["▾ README.md Added +1", "1 + top", "▾ README.md Added +1", "1 + site"]);
    for (row, note) in [(1, "of the top"), (4, "of the site")] {
        press(&mut rt, &way(row, ChangeSide::New));
        fill(&mut rt, TURN_COMMENT_KEY, note);
        press(&mut rt, SAVE);
    }
    let shown = ["▾ README.md Added +1", "1 + top", "of the top", "▾ README.md Added +1", "1 + site", "of the site"];
    assert_eq!(texts(&rt), shown);
    press(&mut rt, "conversation/send");
    until(&mut rt, "the message", |rt| chips(rt).is_empty() && node(rt, "conversation/stop").is_some());
    let said = posted(&world);
    let of = |path: &str, line: &str, note: &str| {
        said.contains(&format!("- {path}:1 (new, add)\n  > {line}\n")) && said.contains(&format!("note: {note}\n"))
    };
    assert!(of("../README.md", "top", "of the top") && of("README.md", "site", "of the site"), "{said}");
}

/// The next turn does not have the line the user writes about: what they write stays on the page with the keyboard,
/// and is saved like any other.
#[test]
fn what_is_typed_stays_on_the_page_when_the_changes_do_not_have_its_line_any_more() {
    let world = World::new("review-comment-line-gone");
    repository(&world.folder.path, &[("site/src/main.rs", "one\nzwei\n")]);
    let (_host, mut rt) = window(&world, Some("site"));
    ready_to_chat(&world, &mut rt, "acct_review_line_gone");
    let session = send(&world, &mut rt, "change the site");
    let changes = |files: Vec<Value>| {
        world.engine.state().chats.get_mut(&session).unwrap().changed = files;
        world.engine.say(&session, "done");
    };
    changes(changed());
    look(&mut rt);
    until(&mut rt, "the files", |rt| texts(rt) == FILES);
    press(&mut rt, &part(0, DiffPress::Open));
    press(&mut rt, &way(4, ChangeSide::New));
    until(&mut rt, "the field", |rt| focused(rt).as_deref() == Some(TURN_COMMENT_KEY));
    type_text(&mut rt, "还没");

    // The turn takes the change of that file back.
    changes(changed()[1..].to_vec());
    until(&mut rt, "the others", |rt| texts(rt) == FILES[1..]);
    let field = |rt: &Runtime<WindowShell>| (value_of(rt, TURN_COMMENT_KEY), focused(rt));
    assert_eq!(field(&rt), (Some(String::from("还没")), Some(TURN_COMMENT_KEY.to_owned())));
    assert!(out_of_view(&rt, &[TURN_COMMENT_KEY, SAVE]).is_empty());
    type_text(&mut rt, "写完");

    // The next one changed nothing so far.
    world.engine.end_turn(&session);
    until(&mut rt, "the end of the turn", |rt| node(rt, "conversation/stop").is_none());
    send(&world, &mut rt, "go on");
    let clean = Some(Message::WorkspaceTurnClean.key());
    until(&mut rt, "that nothing changed yet", |rt| says(rt, "workspace/turn-state") == clean);
    assert_eq!(value_of(&rt, TURN_COMMENT_KEY).as_deref(), Some("还没写完"));
    press(&mut rt, SAVE);
    assert_eq!(chips(&rt), [(String::from("main.rs:2 · \"还没写完\""), true)]);
    assert_eq!(value_of(&rt, TURN_COMMENT_KEY), None);
}

/// The same on a long page that is scrolled to the comment: the field is still before the eyes of who types.
#[test]
fn what_is_typed_stays_in_view_on_a_long_page_when_its_line_goes() {
    let world = World::new("review-comment-long-page");
    let text: String = (1..=200).map(|line| format!("line {line}\n")).collect();
    repository(&world.folder.path, &[("site/src/main.rs", "one\nzwei\n"), ("site/new.md", &text)]);
    let (_host, mut rt) = window(&world, Some("site"));
    ready_to_chat(&world, &mut rt, "acct_review_long_page");
    let session = send(&world, &mut rt, "change the site");
    let added: String = text.lines().map(|line| format!("+{line}\n")).collect();
    let long = format!("--- /dev/null\n+++ b/site/new.md\n@@ -0,0 +1,200 @@\n{added}");
    let files = [file("site/new.md", "added", (200, 0), &long), changed().remove(0)];
    let changes = |files: &[Value]| {
        world.engine.state().chats.get_mut(&session).unwrap().changed = files.to_vec();
        world.engine.say(&session, "done");
    };
    changes(&files);
    look(&mut rt);
    until(&mut rt, "the files", |rt| texts(rt).len() == 2);
    press(&mut rt, &part(1, DiffPress::Open));
    press(&mut rt, &way(5, ChangeSide::New));
    until(&mut rt, "the field", |rt| focused(rt).as_deref() == Some(TURN_COMMENT_KEY));
    type_text(&mut rt, "还没");
    press(&mut rt, &part(0, DiffPress::Open));
    wheel_to(&mut rt, TURN_COMMENT_KEY, -400.0);
    press(&mut rt, TURN_COMMENT_KEY);
    until(&mut rt, "the field again", |rt| focused(rt).as_deref() == Some(TURN_COMMENT_KEY));

    changes(&files[..1]);
    until(&mut rt, "the field before all else", |rt| {
        let before = element(rt, "workspace/turn-head")
            .is_some_and(|head| element(rt, TURN_COMMENT_KEY).is_some_and(|field| field.rect[1] < head.rect[1]));
        before && out_of_view(rt, &[TURN_COMMENT_KEY]).is_empty()
    });
    assert_eq!(
        (value_of(&rt, TURN_COMMENT_KEY).as_deref(), focused(&rt).as_deref()),
        (Some("还没"), Some(TURN_COMMENT_KEY))
    );
}

/// What is typed in the field keyed `key`; `None` when there is none.
fn value_of(rt: &Runtime<WindowShell>, key: &str) -> Option<String> {
    element(rt, key).map(|_| value(rt, key))
}

/// A comment goes with a message while the user changes it: what they type stays to be saved, as a new one.
#[test]
fn what_is_typed_outlives_the_message_that_took_its_comment() {
    let world = World::new("review-comment-sent");
    repository(&world.folder.path, &[("site/src/main.rs", "one\nzwei\n")]);
    let (_host, mut rt) = window(&world, Some("site"));
    let session = reviewed(&world, &mut rt, "acct_review_sent");
    press(&mut rt, &way(4, ChangeSide::New));
    until(&mut rt, "the field", |rt| focused(rt).as_deref() == Some(TURN_COMMENT_KEY));
    type_text(&mut rt, "还没写完");
    press(&mut rt, SAVE);
    press(&mut rt, &format!("{TURN_COMMENTS_KEY}-1:edit"));
    until(&mut rt, "the field again", |rt| focused(rt).as_deref() == Some(TURN_COMMENT_KEY));
    type_text(&mut rt, "，再补一句");
    let sent = world.engine.prompts();
    press(&mut rt, "conversation/send");
    until(&mut rt, "the message", |rt| world.engine.prompts() > sent && chips(rt).is_empty());
    assert!(posted(&world).contains("note: 还没写完\n"));

    // Its turn changes one file less: the page is of that turn once it is gone.
    world.engine.state().chats.get_mut(&session).unwrap().changed = changed()[..4].to_vec();
    world.engine.end_turn(&session);
    until(&mut rt, "the changes of its turn", |rt| {
        let texts = texts(rt);
        texts.iter().any(|text| text == FILES[3]) && !texts.iter().any(|text| text == FILES[4])
    });
    let text = element(&rt, TURN_COMMENT_KEY).map(|_| value(&rt, TURN_COMMENT_KEY));
    assert_eq!(text.as_deref(), Some("还没写完，再补一句"));
    press(&mut rt, SAVE);
    // It is about the line as it was in the turn before.
    assert_eq!(chips(&rt), [(String::from("main.rs:2 · \"还没写完，再补一句\""), true)]);
}

/// A chat with one comment, "old", on a line of its changes. They stay when the next message goes out: whoever presses a
/// line after it presses the same one, whether or not the window has asked for the changes again by then.
fn commented(world: &World, rt: &mut Runtime<WindowShell>, subject: &str) -> String {
    let session = reviewed(world, rt, subject);
    world.engine.state().chats.get_mut(&session).unwrap().keeps_changes = true;
    press(rt, &way(4, ChangeSide::New));
    fill(rt, TURN_COMMENT_KEY, "old");
    press(rt, SAVE);
    assert_eq!(chips(rt), [(String::from("main.rs:2 · \"old\""), false)]);
    session
}

/// Opens the first file of the changes of the chat `rt` shows, and the comment there to be changed.
fn change_comment(rt: &mut Runtime<WindowShell>) {
    look(rt);
    until(rt, "the files", |rt| texts(rt).len() >= FILES.len());
    if texts(rt) == FILES {
        press(rt, &part(0, DiffPress::Open));
    }
    press(rt, &format!("{TURN_COMMENTS_KEY}-1:edit"));
    until(rt, "the field", |rt| focused(rt).as_deref() == Some(TURN_COMMENT_KEY));
}

/// Two windows write in the same chat, each in a draft of its own. What one of them takes away is still there in the
/// other one, with what is being changed in it.
#[test]
fn a_comment_that_one_window_takes_away_is_still_written_in_the_other_one() {
    let world = World::new("review-comment-two-windows");
    repository(&world.folder.path, &[("site/src/main.rs", "one\nzwei\n")]);
    let (host, mut rt) = window(&world, Some("site"));
    let session = commented(&world, &mut rt, "acct_review_two_windows");
    let mut other = opened(host.open_window(Surface::Conversation).headless(WIDE, Env::new(false, 2.0)));
    open_chat(&world, &other, "/site", &session);
    let old = [(String::from("main.rs:2 · \"old\""), false)];
    until(&mut other, "the draft of the chat", |rt| chips(rt) == old);
    fill(&mut other, feature_conversation::COMPOSER, "and more");
    change_comment(&mut other);
    type_text(&mut other, ", rewritten");

    press(&mut rt, &format!("{COMMENTS}-0:remove"));
    assert!(chips(&rt).is_empty());
    refresh(&mut other);
    assert_eq!(
        element(&other, TURN_COMMENT_KEY).map(|_| value(&other, TURN_COMMENT_KEY)).as_deref(),
        Some("old, rewritten")
    );
    press(&mut other, SAVE);
    refresh(&mut rt);
    assert_eq!(
        (chips(&other), chips(&rt)),
        (vec![(String::from("main.rs:2 · \"old, rewritten\""), false)], Vec::new())
    );
}

/// A window is closed while a comment is written: what is typed is with its line in that chat, with what the input method
/// still held, and is not sent.
#[test]
fn what_is_typed_on_a_line_outlives_its_window() {
    use codepuppy_ui::host::Ime;
    let world = World::new("review-comment-closed");
    repository(&world.folder.path, &[("site/src/main.rs", "one\nzwei\n")]);
    let (host, mut rt) = window(&world, Some("site"));
    let session = reviewed(&world, &mut rt, "acct_review_closed");
    press(&mut rt, &way(4, ChangeSide::New));
    until(&mut rt, "the field", |rt| focused(rt).as_deref() == Some(TURN_COMMENT_KEY));
    type_text(&mut rt, "检查");
    ime(&mut rt, Ime::Preedit(String::from("边界"), None, Vec::new()));
    let sent = world.engine.prompts();
    host.close_window(rt.state.window());
    drop(rt);
    let mut rt = opened(host.open_window(Surface::Conversation).headless(WIDE, Env::new(false, 2.0)));
    open_chat(&world, &rt, "/site", &session);
    until(&mut rt, "what was typed", |rt| chips(rt) == [(String::from("main.rs:2 · \"检查边界\""), false)]);
    assert_eq!(world.engine.prompts(), sent, "nobody sent it");
}

/// The application ends while a comment is written: the next start has it.
#[test]
fn what_is_typed_on_a_line_outlives_the_application() {
    use codepuppy_ui::host::Ime;
    let world = World::new("review-comment-ended");
    repository(&world.folder.path, &[("site/src/main.rs", "one\nzwei\n")]);
    let (host, mut rt) = window(&world, Some("site"));
    let session = commented(&world, &mut rt, "acct_review_ended_app");
    change_comment(&mut rt);
    type_text(&mut rt, "，再看");
    ime(&mut rt, Ime::Preedit(String::from("一遍"), None, Vec::new()));
    let sent = world.engine.prompts();
    host.shutdown(PATIENCE);
    drop((host, rt));
    let (_host, mut rt) = window(&world, Some("site"));
    open_chat(&world, &rt, "/site", &session);
    until(&mut rt, "the comment", |rt| chips(rt).len() == 1);
    assert_eq!(chips(&rt)[0].0, "main.rs:2 · \"old，再看一遍\"");
    assert_eq!(world.engine.prompts(), sent, "nobody sent it");
}

/// The application is gone at once while a comment is written: the next start has the field open with what was typed,
/// and the comment is what it was until the user says that it is changed.
#[test]
fn what_is_typed_on_a_line_is_in_its_field_again_after_a_crash() {
    let world = World::new("review-comment-crashed");
    repository(&world.folder.path, &[("site/src/main.rs", "one\nzwei\n")]);
    let (host, mut rt) = window(&world, Some("site"));
    let session = commented(&world, &mut rt, "acct_review_crashed_app");
    change_comment(&mut rt);
    type_text(&mut rt, "，再看");
    let sent = world.engine.prompts();
    let on_disk = world.root.compose().layout.path(LayoutKey::State).join("drafts.json");
    let is_kept = |_: &Runtime<WindowShell>| fs::read_to_string(&on_disk).is_ok_and(|kept| kept.contains("，再看"));
    until(&mut rt, "what is saved every few seconds", is_kept);
    let kept = fs::read(&on_disk).unwrap();
    host.shutdown(PATIENCE);
    drop((host, rt));
    // An end the application had no part in: the disk is as it was before.
    fs::write(&on_disk, kept).unwrap();

    let (_host, mut rt) = window(&world, Some("site"));
    open_chat(&world, &rt, "/site", &session);
    let old = [(String::from("main.rs:2 · \"old\""), false)];
    until(&mut rt, "the comment", |rt| chips(rt) == old);
    look(&mut rt);
    until(&mut rt, "the field", |rt| value_of(rt, TURN_COMMENT_KEY).is_some());
    assert_eq!((value_of(&rt, TURN_COMMENT_KEY).as_deref(), chips(&rt)), (Some("old，再看"), old.to_vec()));
    assert_eq!(world.engine.prompts(), sent, "nobody sent it");
    press(&mut rt, SAVE);
    assert_eq!(chips(&rt), [(String::from("main.rs:2 · \"old，再看\""), false)]);
}

/// A comment goes with a message while its text is open, and the user did not change it: it does not come back, whether
/// they go on with another line, close it or say that it is good as it is.
#[test]
fn a_comment_that_went_out_as_it_was_does_not_come_back_from_the_field_it_was_open_in() {
    for way_out in ["another line", "saved", "closed"] {
        let world = World::new("review-comment-unchanged");
        repository(&world.folder.path, &[("site/src/main.rs", "one\nzwei\n")]);
        let (host, mut rt) = window(&world, Some("site"));
        let session = commented(&world, &mut rt, "acct_review_unchanged");
        change_comment(&mut rt);
        let sent = world.engine.prompts();
        press(&mut rt, "conversation/send");
        until(&mut rt, "the message", |rt| world.engine.prompts() > sent && chips(rt).is_empty());
        assert!(posted(&world).contains("note: old\n"));
        match way_out {
            "another line" => press(&mut rt, &way(3, ChangeSide::Old)),
            "saved" => press(&mut rt, SAVE),
            _ => {
                host.close_window(rt.state.window());
                rt = opened(host.open_window(Surface::Conversation).headless(WIDE, Env::new(false, 2.0)));
                open_chat(&world, &rt, "/site", &session);
                until(&mut rt, "the chat", |rt| drawn(rt).iter().any(|(_, text)| text == "change the site"));
            }
        }
        refresh(&mut rt);
        assert_eq!(chips(&rt), Vec::new(), "{way_out}");
    }
}
