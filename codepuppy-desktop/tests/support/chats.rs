//! What a chat looks like besides an answer that is there: while the model works or writes, with its steps
//! open, after an error, with messages that wait, asked by the model, long, in a narrow window, and with the
//! lists of the composer. The questions, the steps and the answers are those of
//! `packages/ui-mac/test-visual/released/chat.ts`.
#![allow(dead_code)]

use std::path::Path;
use std::time::{Duration, SystemTime};

use codepuppy_desktop::WindowShell;
use codepuppy_ui::host::{Key, Mods, Runtime};
use feature_conversation::{ADD, COMPOSER, SEND, STOP, TIER_BUTTON};
use serde_json::{Value, json};

use crate::candidate::{ENGINE_PATIENCE, Machine};
use crate::entrypoints::{fill, until_within};
use crate::support::{element, key, press, press_only, refresh, type_text, write};

pub const PAGES: [&str; 12] = [
    "chat-working",
    "chat-answering",
    "chat-steps",
    "chat-error",
    "chat-queue",
    "chat-question",
    "chat-long",
    "chat-narrow",
    "composer-tiers",
    "composer-add",
    "composer-commands",
    "composer-files",
];
/// The width of the window in which the controls of the composer have no room for all of them.
const NARROW: f32 = 760.0;

const ASKED: &str = "把周报里的错字改掉，再看看还缺什么";
const FIRST: &str = "我先看看文件夹里有什么。";
const DONE: &str = "改好了，**notes.txt** 里的错字只有一处：\n\n- 「原声窗口」改成了「原生窗口」\n\n周报还缺两样：下周的安排，和每件事是谁做的。要我补上吗？";
const WAITING: [&str; 2] = ["顺便把标题改成「第四周周报」", "改完给我看看全文"];
const LONG: usize = 12;
/// How long something has gone on by the time its picture is taken.
const WHILE: Duration = Duration::from_secs(45);

/// The size of the window `page` is drawn in, when it is not the one of a new window.
pub fn size_of(page: &str) -> Option<(f32, f32)> {
    (page == "chat-narrow").then_some((NARROW, 800.0))
}

/// Goes from the first page of a window to `page`.
pub fn shows(rt: &mut Runtime<WindowShell>, machine: &Machine, page: &str) {
    let folder = Path::new(machine.world.directory().as_str()).to_owned();
    write(&folder.join("notes.txt"), "原声窗口已经画出来\n输入法可以组字\n".as_bytes());
    write(&folder.join("weekly.md"), "# 周报\n".as_bytes());
    let model = &machine.gateway;
    match page {
        "chat-working" | "chat-queue" => {
            works(machine);
            model.calls_next("call_5", "shell", &json!({ "command": "sleep 60", "description": "数一数周报有几个字" }));
            sends(rt, ASKED);
            until(rt, "the last step", |rt| says(rt, "数一数周报有几个字"));
            if page == "chat-queue" {
                for words in WAITING {
                    fill(rt, COMPOSER, words);
                    key(rt, Key::Enter, Mods::NONE);
                    until(rt, words, |rt| says(rt, words) && !holds(rt, words));
                }
            }
            goes_on(rt);
        }
        "chat-answering" => {
            works(machine);
            let answer = model.holds_next();
            answer.say(&DONE.chars().take(48).collect::<String>());
            sends(rt, ASKED);
            until(rt, "the answer", |rt| says(rt, "改成了"));
            goes_on(rt);
        }
        "chat-error" => {
            works(machine);
            sends(rt, ASKED);
            until(rt, "the error", |rt| says(rt, "nobody scripted an answer"));
        }
        "chat-question" => {
            let options = json!([
                { "label": "部门负责人", "description": "先说结果，再说下周" },
                { "label": "项目组", "description": "写清楚每件事是谁做的" },
            ]);
            let asked = "这份周报给谁看？我按他关心的来写。";
            let question = json!({ "header": "周报给谁看", "question": asked, "options": options });
            model.calls_next("call_0", "question", &json!({ "questions": [question] }));
            sends(rt, ASKED);
            until(rt, "the question", |rt| says(rt, "部门负责人"));
        }
        "chat-long" => {
            for at in 1..=LONG {
                let (asked, said) = (format!("第 {at} 件事怎么写？"), format!("第 {at} 件事先写结果"));
                model.says_next(&format!(
                    "{said}，再写怎么做到的。\n\n- 结果用一句话\n- 过程不超过三行\n\n需要的话，我把它接到周报的后面。"
                ));
                sends(rt, &asked);
                until(rt, &said, |rt| says(rt, &said) && element(rt, STOP).is_none());
            }
            rt.wheel(780.0, 300.0, 900.0);
        }
        _ => {
            works(machine);
            model.says_next(DONE);
            sends(rt, ASKED);
            until(rt, "the answer", |rt| says(rt, "要我补上吗") && element(rt, STOP).is_none());
            match page {
                "chat-steps" => {
                    press(rt, &nth(rt, "conversation/turn-", ":steps"));
                    press(rt, &nth(rt, "conversation/item-tool:", ""));
                }
                "composer-tiers" => press(rt, TIER_BUTTON),
                "composer-add" => press(rt, ADD),
                "composer-commands" | "composer-files" => {
                    press(rt, COMPOSER);
                    type_text(rt, if page == "composer-files" { "@" } else { "/" });
                    until(rt, "the list", |rt| element(rt, "conversation/offers#0").is_some());
                }
                _ => {}
            }
        }
    }
}

/// The model looks around, corrects a word and does not find a file.
fn works(machine: &Machine) {
    let steps: [(&str, Value); 5] = [
        ("shell", json!({ "command": "ls", "description": "列出文件夹里的文件" })),
        ("read", json!({ "path": "notes.txt" })),
        ("grep", json!({ "pattern": "原声" })),
        ("edit", json!({ "path": "notes.txt", "oldString": "原声窗口", "newString": "原生窗口" })),
        ("read", json!({ "path": "todo.txt" })),
    ];
    for (at, (tool, input)) in steps.iter().enumerate() {
        let id = format!("call_{at}");
        let said = if at == 0 { FIRST } else { "" };
        machine.gateway.says_and_calls_next(said, &id, tool, input);
    }
}

fn sends(rt: &mut Runtime<WindowShell>, words: &str) {
    fill(rt, COMPOSER, words);
    press_only(rt, SEND);
}

/// Lets a while pass on the clock of the window.
fn goes_on(rt: &mut Runtime<WindowShell>) {
    rt.set_wall_time(SystemTime::now() + WHILE);
    rt.frame(1.0);
}

fn until(rt: &mut Runtime<WindowShell>, what: &str, done: impl Fn(&Runtime<WindowShell>) -> bool) {
    until_within(rt, ENGINE_PATIENCE, what, done);
    refresh(rt);
}

/// Whether `text` is drawn or said by a control.
fn says(rt: &Runtime<WindowShell>, text: &str) -> bool {
    let said = |words: &Option<String>| words.as_deref().is_some_and(|words| words.contains(text));
    rt.elements().iter().any(|info| said(&info.text) || said(&info.label))
}

/// Whether the composer still holds `words`.
fn holds(rt: &Runtime<WindowShell>, words: &str) -> bool {
    crate::entrypoints::value(rt, COMPOSER).contains(words)
}

/// The first key that begins and ends like this.
fn nth(rt: &Runtime<WindowShell>, begins: &str, ends: &str) -> String {
    let keys = rt.elements().into_iter().filter_map(|info| info.key);
    keys.into_iter().find(|key| key.starts_with(begins) && key.ends_with(ends)).unwrap()
}
