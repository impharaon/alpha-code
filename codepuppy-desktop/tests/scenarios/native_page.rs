//! Draws one page of the application into a file, to be put beside the same page of the released client:
//!
//! `cargo test -p codepuppy-desktop --test native_page -- <page> <light|dark> <out.png>`
//!
//! `scripts/native-pages/shot.ts` calls it. The Production composition runs over a real engine
//! ([`candidate`]) and a model that costs nothing, and is used as a user would until the page is there. The
//! account, the folder, the chat and the automations are those of the released side
//! (`packages/ui-mac/test-visual/released/world.ts`), and so is the size. It needs no screen, and
//! [`picture`] says what that leaves out.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/candidate.rs"]
mod candidate;
#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/picture.rs"]
mod picture;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/rail.rs"]
mod rail;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::path::Path;
use std::time::Duration;

use candidate::*;
use codepuppy_automation::{AutomationTask, CatchUpPolicy, OverlapPolicy, ScheduleSpec};
use codepuppy_contracts::entities::AutomationId;
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::ports::ClockPort;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_ui::host::{ElementInfo, Env, Runtime, write_png};
use codepuppy_ui::{DiffPress, Locale, diff_part_key};
use entrypoints::*;
use feature_automation::FeatureAction as AutomationAction;
use feature_conversation::{COMPOSER, TIER_BUTTON};
use feature_workspace::{TURN_KEY, WorkspaceTab};
use production::CountingKeys;
use serde_json::json;
use support::*;

const PAGES: [&str; 14] = [
    "home",
    "chat",
    "composer",
    "model-picker",
    "approval",
    "settings",
    "account",
    "extensions",
    "automations",
    "files",
    "changes",
    "terminal",
    "preview",
    "code",
];

/// The pages of the rail, beside a chat whose model changed two files.
const RAIL_PAGES: [&str; 5] = ["files", "changes", "terminal", "preview", "code"];

/// The size of a new window of the released client.
const SIZE: (f32, f32) = (1280.0, 800.0);
const SCALE: f32 = 2.0;

const FLASH: &str = "DeepSeek V4 Flash";
const ASKED: &str = "看看这个文件夹里有什么，再用一句话说明这份周报";
const COMMAND: &str = "ls -la";
const ANSWER: &str = "文件夹里只有一份 **notes.txt**。这份周报说明了三件事：\n\n1. 原生窗口已经画出来\n2. 输入法可以组字\n3. 明暗两种外观都看过\n\n```bash\ncat notes.txt\n```";
const WRITTEN: [&str; 2] = ["把三件事改成一段话，语气平实一点，", "最后补一句下周要做什么。"];
const DAILY: &str = "每天汇总周报";

/// What the model changed in `src/summary.ts`: a line begins with ` `, `-` or `+`. It and the files are those of
/// `packages/ui-mac/test-visual/released/rail.ts`.
const SUMMARY: &str = r#" import { readFileSync } from "node:fs"
 
 const FILES = ["notes.txt", "todo.txt"]
 
 /** 一份文件里的每一行,空行不算。 */
 function linesOf(name: string) {
   return readFileSync(name, "utf8")
     .split("\n")
     .map((line) => line.trim())
     .filter((line) => line !== "")
 }
 
 /** 把几份文件合成一段话。 */
-export function summary() {
-  return FILES.flatMap(linesOf).join(",")
+export function summary(names = FILES) {
+  const said = names.flatMap(linesOf)
+  return `这周做了 ${said.length} 件事:${said.join(";")}。`
 }
 
 if (import.meta.main) {
   console.log(summary())
 }
"#;
const REPORT: &str = r##"# 本周周报

这周做了**三件事**：

- 原生窗口已经画出来
- 输入法可以组字
- 明暗两种外观都看过

## 下周

| 事情 | 谁 | 哪天 |
| --- | --- | --- |
| 右栏照正式版改 | 小王 | 周三 |
| 写验收记录 | 小李 | 周五 |

> 数字以周五下班前为准。

```ts
import { summary } from "./src/summary"
```
"##;
const REPORT_NAME: &str = "周报.md";
const LONG_NAME: &str = "2026-12-第四周-产品与研发联合周报-终稿-已核对-请勿修改.md";

/// The lines of [`SUMMARY`] that were there before (`-`) or are there now (`+`).
fn summary(side: char) -> String {
    let lines = SUMMARY.lines().filter(|line| line.starts_with([' ', side]));
    lines.map(|line| format!("{}\n", &line[1..])).collect()
}

fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let [page, look, out] = &words[..] else { return usage() };
    if !PAGES.contains(&page.as_str()) || !["light", "dark"].contains(&look.as_str()) {
        return usage();
    }

    let home = TempRoot::new("page", BuildChannel::Dev);
    std::fs::create_dir_all(home.path.join("data")).unwrap();
    let folder = home.path.canonicalize().unwrap();
    let is_of_rail = RAIL_PAGES.contains(&page.as_str());
    write(&folder.join("weekly-report/notes.txt"), "原生窗口\n".as_bytes());
    if is_of_rail {
        let files = [("docs/模板.md", "# 模板\n"), ("src/summary.ts", &summary('-')), (LONG_NAME, "# 联合周报\n")];
        repository(&folder.join("weekly-report"), &files);
        let git = |args: &[&str]| {
            let ran = std::process::Command::new("git").args(args).current_dir(folder.join("weekly-report")).status();
            assert!(ran.unwrap().success(), "{args:?}");
        };
        git(&["-c", "user.name=page", "-c", "user.email=page@localhost", "commit", "-qm", "before"]);
        git(&["config", "core.quotepath", "off"]);
        git(&["config", "color.ui", "never"]);
    }
    let at = |name: &str| TempRoot::borrowed(folder.join(name), BuildChannel::Dev);
    let world = World::over(at("data"), at("weekly-report"), CountingKeys::kept_in(folder.join("key-store")));
    publish_catalog(&world.platform);
    let clock = world.clock.clone();
    let machine = Machine::behind(Gateway::start(&world.platform), world, &folder, clock, 0);
    let (host, _) = machine.start_in(Locale::ZhCn);
    let shell = host.open_window_with(Surface::Workspace, Locale::ZhCn, None);
    let mut app = App { rt: opened(shell.headless(SIZE, Env::new(false, SCALE))), machine: &machine };

    app.begins(look == "dark");
    app.shows(page);
    // The pointer is where the last press was, and what turns there has ended.
    app.rt.pointer_move(1.0, 1.0);
    refresh(&mut app.rt);
    app.rt.settle_all();
    app.rt.frame(1.0);
    let (width, height, rgba) = picture::pixels(&mut app.rt, SIZE, SCALE);
    write_png(Path::new(out), width, height, &rgba).unwrap();
    let drawn: Vec<String> = app.rt.elements().iter().filter_map(measured).collect();
    std::fs::write(Path::new(out).with_extension("txt"), drawn.join("\n") + "\n").unwrap();
    machine.world.nothing_left_this_computer();
    host.shutdown(Duration::from_secs(20));
    println!("{out}");
}

/// Where an element is that says something or can be used, its role, its key and what it says.
fn measured(info: &ElementInfo) -> Option<String> {
    let said = [&info.text, &info.label, &info.accessible_name].into_iter().flatten().find(|said| !said.is_empty())?;
    let [x, y, width, height] = info.rect;
    let key = info.key.as_deref().unwrap_or_default();
    Some(format!("{x:.1} {y:.1} {width:.1} {height:.1} | {} | {key} | {said}", info.role))
}

fn usage() {
    eprintln!("usage: native_page <{}> <light|dark> <out.png>", PAGES.join("|"));
    std::process::exit(2);
}

/// Whether `text` is drawn, in one piece or as a part of one.
fn says(rt: &Runtime<WindowShell>, text: &str) -> bool {
    rt.elements().iter().any(|info| info.text.as_deref().is_some_and(|drawn| drawn.contains(text)))
}

struct App<'a> {
    rt: Runtime<WindowShell>,
    machine: &'a Machine,
}

impl App<'_> {
    fn host(&self) -> &DesktopHost {
        host_of(&self.rt)
    }

    /// Presses `key`, which may be further down the page.
    fn press(&mut self, key: &str) {
        scroll_to(&mut self.rt, key);
        press(&mut self.rt, key);
    }

    fn until(&mut self, what: &str, done: impl Fn(&Runtime<WindowShell>) -> bool) {
        until_within(&mut self.rt, ENGINE_PATIENCE, what, done);
    }

    /// The folder, the look, the account and the model of somebody who has used the application before.
    fn begins(&mut self, dark: bool) {
        fill(&mut self.rt, "workspace/folder-input", self.machine.world.directory().as_str());
        self.press("workspace/open-folder");
        self.until("the folder", |rt| rail::lists(rt, "notes.txt"));
        go(&mut self.rt, Surface::Settings);
        self.press("settings/tab-appearance");
        self.press(if dark { "settings/theme-option#2" } else { "settings/theme-option#1" });
        self.press("settings/tab-general");
        go(&mut self.rt, Surface::Account);
        sign_in(&self.machine.world, &mut self.rt, "account/sign-in", "acct_screen");
        go(&mut self.rt, Surface::Models);
        self.press("models/picker");
        self.until("the models", |rt| offers(rt, "models/picker-option-platform", FLASH).is_some());
        let model = offers(&self.rt, "models/picker-option-platform", FLASH).unwrap();
        self.press(&model);
        go(&mut self.rt, Surface::Conversation);
        self.until("the models", |rt| host_of(rt).window_models(id_of(rt)).send_block.is_none());
    }

    fn shows(&mut self, page: &str) {
        match page {
            "home" => {}
            "approval" => {
                self.press(TIER_BUTTON);
                self.press("conversation/tier-ask");
                self.asks();
                self.until("the card", |rt| element(rt, &card("allow-once")).is_some());
            }
            "chat" => self.chats(),
            "composer" => {
                self.chats();
                compose(&mut self.rt, COMPOSER, "ba san jian shi", &WRITTEN.join("\n"));
            }
            "model-picker" => {
                go(&mut self.rt, Surface::Models);
                self.press("models/picker");
                self.until("the models", |rt| offers(rt, "models/picker-option-platform", FLASH).is_some());
            }
            "settings" => go(&mut self.rt, Surface::Settings),
            "account" => go(&mut self.rt, Surface::Account),
            "extensions" => {
                go(&mut self.rt, Surface::Customization);
                self.press("customization/tab-connectors");
                self.press("customization/refresh");
                self.until("the catalog", |rt| !entries(rt, "customization/catalog").is_empty());
            }
            "automations" => self.automates(),
            _ => self.looks_beside(page),
        }
    }

    /// One of [`RAIL_PAGES`].
    fn looks_beside(&mut self, page: &str) {
        let folder = self.machine.world.directory();
        for (id, name, text) in [("call_2", "src/summary.ts", &*summary('+')), ("call_3", REPORT_NAME, REPORT)] {
            let input = json!({ "path": format!("{}/{name}", folder.as_str()), "content": text });
            self.machine.gateway.calls_next(id, "write", &input);
        }
        self.machine.gateway.says_next(ANSWER);
        fill(&mut self.rt, COMPOSER, ASKED);
        self.press("conversation/send");
        self.until("the answer", |rt| says(rt, "输入法可以组字") && element(rt, "conversation/stop").is_none());
        go(&mut self.rt, Surface::Workspace);
        match page {
            "changes" => {
                rail::turn_to(&mut self.rt, WorkspaceTab::Review);
                self.until("the changes", |rt| says(rt, "summary.ts"));
                self.press(&diff_part_key(TURN_KEY, 0, DiffPress::Open));
            }
            "terminal" => {
                terminal(&mut self.rt);
                told(&mut self.rt, "PS1='$ '; echo begun", |line| line == "begun");
                told(&mut self.rt, "clear", |line| line == "$");
                self.until("the empty screen", |rt| screen(rt).trim() == "$");
                told(&mut self.rt, "git status --short", |line| line.contains(REPORT_NAME));
                told(&mut self.rt, "ls", |line| line.starts_with("notes.txt"));
            }
            "preview" => rail::enter(&mut self.rt, REPORT_NAME),
            "code" => {
                rail::enter(&mut self.rt, "src");
                rail::enter(&mut self.rt, "summary.ts");
            }
            _ => rail::finds(&mut self.rt, REPORT_NAME),
        }
        settle_writes(&mut self.rt);
    }

    /// The question of the user, for which the model wants to run a command first.
    fn asks(&mut self) {
        let input = json!({ "command": COMMAND, "description": "列出文件夹里的文件" });
        self.machine.gateway.calls_next("call_1", "shell", &input);
        self.machine.gateway.says_next(ANSWER);
        fill(&mut self.rt, COMPOSER, ASKED);
        self.press("conversation/send");
    }

    fn chats(&mut self) {
        self.asks();
        self.until("the answer", |rt| says(rt, "输入法可以组字") && element(rt, "conversation/stop").is_none());
    }

    /// Two automations, one of them paused, and a run of the other that has ended.
    fn automates(&mut self) {
        let task = |id: &str, name: &str, enabled: bool, schedule: ScheduleSpec| AutomationTask {
            id: AutomationId::new(id).unwrap(),
            name: name.to_owned(),
            prompt: name.to_owned(),
            enabled,
            schedule,
            overlap: OverlapPolicy::Skip,
            catch_up: CatchUpPolicy::SkipMissed,
            anchor: self.machine.world.clock.now_utc(),
            next_due: None,
            queued: None,
        };
        let (hour, minute, tz_offset_minutes) = (9, 0, 480);
        let daily = task("daily", DAILY, true, ScheduleSpec::DailyAt { hour, minute, tz_offset_minutes });
        let id = daily.id.clone();
        let monday = ScheduleSpec::Weekly { weekdays_mask: 1, hour: 10, minute, tz_offset_minutes };
        self.host().upsert_automation(daily).unwrap();
        self.host().upsert_automation(task("weekly", "每周一检查未完成事项", false, monday)).unwrap();
        self.machine.gateway.says_next("已把三件事写进周报");
        let window = id_of(&self.rt);
        self.host().automation_action(window, AutomationAction::RunNow(id)).unwrap();
        keep_going(&self.machine.world, self.host(), "the run", |host| has_ended(host, 0));
        go(&mut self.rt, Surface::Automations);
        let task = offers(&self.rt, "automation/task", DAILY).unwrap();
        self.press(&task);
    }
}
