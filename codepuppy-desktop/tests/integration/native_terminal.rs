//! The terminal of the workspace page as its user has it: real programs of this system, started by a plain
//! shell inside the fence of Production, on the screen the window draws.
#![cfg(target_os = "macos")]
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

use std::sync::Arc;
use std::time::{Duration, Instant};

use codepuppy_contracts::terminal::TerminalRange;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_ui::components::close_key;
use codepuppy_ui::host::{Env, Ime, Key, Mods, PhysicalInput, Runtime, WheelEvent};
use codepuppy_ui::{Node, terminal_foot_key};
use feature_workspace::TERMINAL_SCREEN_KEY;

use crate::entrypoints::*;
use crate::support::*;

/// A window on the folder of `world`, whose terminals are Production's with a plain shell.
fn page(world: &World) -> (DesktopHost, Runtime<WindowShell>) {
    let mut composed = world.compose();
    let terminals = composed.environment.pty.take().unwrap();
    composed.environment.pty = Some(Arc::new(PlainShells(terminals)));
    let host = composed.desktop_host(world.config(Some(world.directory())));
    let mut rt = opened(host.open_window(Surface::Workspace).headless((1280.0, 1800.0), Env::new(false, 2.0)));
    until(&mut rt, "the folder", |rt| element(rt, "workspace/tab-terminal").is_some());
    (host, rt)
}

/// Starts `command` and waits until `shown` finds it on the screen.
fn run(rt: &mut Runtime<WindowShell>, command: &str, shown: impl Fn(&str) -> bool) {
    type_text(rt, command);
    key(rt, Key::Enter, Mods::NONE);
    until(rt, command, |rt| shown(&screen(rt)));
}

/// The columns and rows the line under the terminal names.
fn size(rt: &Runtime<WindowShell>) -> (u16, u16) {
    let foot = text_of(rt, &terminal_foot_key(TERMINAL_SCREEN_KEY)).unwrap();
    let (columns, rows) = foot.rsplit(" · ").next().unwrap().split_once('×').unwrap();
    (columns.parse().unwrap(), rows.parse().unwrap())
}

/// Where the cells of the terminal are.
fn area(rt: &Runtime<WindowShell>) -> [f32; 4] {
    element(rt, TERMINAL_SCREEN_KEY).unwrap().rect
}

/// What is selected in the terminal.
fn selection(rt: &Runtime<WindowShell>) -> Vec<TerminalRange> {
    match node(rt, TERMINAL_SCREEN_KEY) {
        Some(Node::Terminal { view, .. }) => view.selected.clone(),
        shown => panic!("{shown:?}"),
    }
}

/// An editor, a pager and a process list run in the window, inside the fence: each draws the whole screen,
/// hears what is typed and what the wheel does, follows the size of the window, and leaves the screen the
/// shell had.
#[test]
fn full_screen_programs_run_in_the_window_and_leave_the_shell_as_it_was() {
    let world = World::new("terminal-programs");
    let rows: String = (1..=500).map(|row| format!("row {row} of the file\n")).collect();
    std::fs::write(world.folder.path.join("long.txt"), rows).unwrap();
    let (host, mut rt) = page(&world);
    terminal(&mut rt);
    told(&mut rt, "echo before=$((1+1)).", |line| line == "before=2.");
    // It answers a program that asks where the cursor is.
    let asks = r"printf 'x\033[6n'; read -rsd R at; echo; echo at=${at#*;}.";
    told(&mut rt, asks, |line| line == "at=2.");
    let has_shell = |text: &str| text.contains("before=2.") && text.ends_with('$');

    // The user's settings and history of the editor are neither read nor written: they are not this check's.
    run(&mut rt, "vim -u NONE -i NONE -N note.txt", |text| text.contains("\"note.txt\"") && text.contains("\n~\n"));
    assert!(!screen(&rt).contains("before=2."), "it has a screen of its own");
    type_text(&mut rt, "i");
    rt.ime(Ime::Preedit(String::from("ni hao"), None, Vec::new()));
    until(&mut rt, "the composition", |rt| rt.elements().iter().any(|info| info.text.as_deref() == Some("ni hao")));
    ime(&mut rt, Ime::Commit(String::from("你好 vim")));
    key(&mut rt, Key::Enter, Mods::NONE);
    rt.paste("\tpasted\n  as it is");
    until(&mut rt, "the pasted text", |rt| screen(rt).contains("  as it is"));
    key(&mut rt, Key::Escape, Mods::NONE);

    // It follows the size of the window while it runs.
    let before = size(&rt);
    rt.set_viewport((1150.0, 1800.0), 2.0);
    until(&mut rt, "the new size", |rt| size(rt).0 < before.0);
    let (columns, _) = size(&rt);
    run(&mut rt, ":echo 'wide='.&columns", |text| text.contains(&format!("wide={columns}")));
    run(&mut rt, ":wq", has_shell);
    let written = std::fs::read_to_string(world.folder.path.join("note.txt")).unwrap();
    assert_eq!(written, "你好 vim\n\tpasted\n  as it is\n");

    run(&mut rt, "less long.txt", |text| text.starts_with("row 1 of the file\n"));
    type_text(&mut rt, " ");
    until(&mut rt, "the next page", |rt| !screen(rt).contains("row 1 of the file\n"));
    let first = |rt: &Runtime<WindowShell>| screen(rt).lines().next().unwrap().to_owned();
    let paged = first(&rt);
    let (x, y) = rt.find(TERMINAL_SCREEN_KEY).unwrap();
    rt.wheel_event(WheelEvent::new(0.0, 60.0).at(x, y));
    until(&mut rt, "the wheel", |rt| first(rt) != paged);
    let row = |line: &str| line.split(' ').nth(1).unwrap().parse::<u32>().unwrap();
    assert!((1..=5).contains(&(row(&paged) - row(&first(&rt)))), "a few lines back: {paged} {}", first(&rt));
    key(&mut rt, Key::Down, Mods::NONE);
    type_text(&mut rt, "q");
    until(&mut rt, "the shell", |rt| has_shell(&screen(rt)));

    // A program that paints itself anew without being asked, until it is interrupted.
    let clock = r#"tput smcup; i=0; while i=$((i+1)); do tput home; echo "tick $i "; sleep 0.05; done"#;
    std::fs::write(world.folder.path.join("clock.sh"), format!("trap 'tput rmcup; exit' INT\n{clock}\n")).unwrap();
    let tick = |text: &str| text.lines().next()?.strip_prefix("tick ")?.trim().parse::<u32>().ok();
    run(&mut rt, "sh clock.sh", |text| tick(text).is_some());
    let seen = tick(&screen(&rt)).unwrap();
    until(&mut rt, "later ticks", |rt| tick(&screen(rt)).is_some_and(|now| now > seen + 3));
    key(&mut rt, Key::Text("c".into()), Mods { ctrl: true, ..Mods::NONE });
    until(&mut rt, "the shell", |rt| has_shell(&screen(rt)));

    // macOS lets no program in a sandbox start one that runs as another user, as `top` does. The published
    // client's terminal answers the same.
    run(&mut rt, "top", |text| text.contains("/usr/bin/top: Operation not permitted"));
    told(&mut rt, "echo after=$((2+2)).", |line| line == "after=4.");
    assert_eq!(host.shutdown(PATIENCE).owned_children_remaining, 0);
    world.nothing_left_this_computer();
}

/// A program that writes a lot is drawn as it goes and never piles up; what went out of sight can be gone
/// back to, copied and followed, and typing returns to the end.
#[test]
fn long_output_is_kept_up_with_scrolled_copied_and_followed() {
    let world = World::new("terminal-output");
    let (host, mut rt) = page(&world);
    terminal(&mut rt);
    let started = Instant::now();
    run(
        &mut rt,
        "seq 1 300000; echo see ssh://example.com/a_b; echo see https://example.com/a_b?c=1 done=$((40+2)).",
        |text| text.lines().any(|line| line.ends_with("done=42.")),
    );
    let taken = started.elapsed();
    assert!(taken < Duration::from_secs(8), "300000 lines took {taken:?}");
    assert!(screen(&rt).contains("300000\n"));

    let (x, y) = rt.find(TERMINAL_SCREEN_KEY).unwrap();
    let first = |rt: &Runtime<WindowShell>| screen(rt).lines().next().and_then(|line| line.parse::<u32>().ok());
    let newest = first(&rt).unwrap();
    rt.wheel_event(WheelEvent::new(0.0, 3000.0).at(x, y));
    until(&mut rt, "earlier lines", |rt| first(rt).is_some_and(|line| line + 100 < newest));

    // A word pressed twice is copied, and so is what the pointer goes over.
    let [left, top, width, height] = area(&rt);
    let (columns, rows) = size(&rt);
    let (cell, line) = (width / f32::from(columns), height / f32::from(rows));
    let word = first(&rt).unwrap().to_string();
    for _ in 0..2 {
        rt.pointer_down(left + cell * 1.5, top + line * 0.5);
        rt.pointer_up(left + cell * 1.5, top + line * 0.5);
    }
    until(&mut rt, "the copied word", |rt| rt.copy_request.is_some());
    assert_eq!(rt.copy_request.take().as_deref(), Some(word.as_str()));
    let middle = screen(&rt).lines().nth(10).unwrap().to_owned();
    rt.pointer_down(left + cell * 1.2, top + line * 10.5);
    rt.pointer_move(left + cell * 3.2, top + line * 10.5);
    until(&mut rt, "a selection", |rt| !selection(rt).is_empty());
    rt.pointer_up(left + cell * 3.2, top + line * 10.5);
    until(&mut rt, "the copied part", |rt| rt.copy_request.is_some());
    assert_eq!(rt.copy_request.take().as_deref(), Some(&middle[1..4]));

    type_text(&mut rt, "#");
    until(&mut rt, "the end", |rt| screen(rt).ends_with("$ #") && selection(rt).is_empty());

    // An address opens with a key held, and not without. One that is no page and no letter never does: the system
    // would start whatever program is there for it.
    let shown = screen(&rt);
    let click = |rt: &mut Runtime<WindowShell>, begins: &str, mods: Mods| {
        let row = shown.lines().position(|line| line.starts_with(begins)).unwrap();
        let at = (left + cell * 10.5, top + line * (row as f32 + 0.5));
        rt.physical_input(PhysicalInput::Modifiers(mods));
        rt.pointer_down(at.0, at.1);
        rt.pointer_up(at.0, at.1);
        rt.physical_input(PhysicalInput::Modifiers(Mods::NONE));
        refresh(rt);
        refresh(rt);
    };
    let held = Mods { cmd: true, ..Mods::NONE };
    for (begins, mods) in [("see https", Mods::NONE), ("see ssh", held)] {
        click(&mut rt, begins, mods);
        until(&mut rt, "the click", |rt| host_of(rt).pending_background_jobs() == 0);
        assert_eq!(rt.take_url_requests(), Vec::<String>::new(), "{begins}");
    }
    click(&mut rt, "see https", held);
    until(&mut rt, "the link", |rt| host_of(rt).pending_background_jobs() == 0);
    assert_eq!(rt.take_url_requests(), ["https://example.com/a_b?c=1"]);
    assert_eq!(host.shutdown(PATIENCE).owned_children_remaining, 0);
    world.nothing_left_this_computer();
}

/// A shell that is killed says that it ended and keeps what it wrote. A new one goes on beside it.
#[test]
fn a_killed_shell_says_so_and_the_next_one_works() {
    let world = World::new("terminal-killed");
    let (host, mut rt) = page(&world);
    let process = terminal(&mut rt);
    type_text(&mut rt, "kill -9 $$");
    key(&mut rt, Key::Enter, Mods::NONE);
    until(&mut rt, "the end", |rt| element(rt, "workspace/terminal-ended").is_some());
    assert!(!runs(process) && screen(&rt).contains(&format!("pid={process}.")));
    assert!(text_of(&rt, &terminal_foot_key(TERMINAL_SCREEN_KEY)).unwrap().starts_with("Idle"));
    // It hears nothing any more, and nothing is lost by typing.
    type_text(&mut rt, "lost");
    assert!(!screen(&rt).contains("lost"));

    assert_ne!(terminal(&mut rt), process);
    assert!(element(&rt, "workspace/terminal-ended").is_none());
    press(&mut rt, &close_key(feature_workspace::TERMINALS_KEY, 1));
    until(&mut rt, "the ended one", |rt| element(rt, "workspace/terminal-ended").is_some());
    assert_eq!(host.shutdown(PATIENCE).owned_children_remaining, 0);
    world.nothing_left_this_computer();
}
