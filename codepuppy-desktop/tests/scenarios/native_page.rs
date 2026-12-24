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
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use candidate::*;
use codepuppy_automation::{AutomationTask, CatchUpPolicy, OverlapPolicy, ScheduleSpec};
use codepuppy_contracts::entities::AutomationId;
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::system::SystemFailure;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_ui::Locale;
use codepuppy_ui::host::{ElementInfo, Env, Runtime, write_png};
use codepuppy_ui::system::{LoginItemPort, LoginItemState};
use entrypoints::*;
use feature_automation::{FeatureAction as AutomationAction, TextInput};
use feature_conversation::{COMPOSER, TIER_BUTTON};
use production::CountingKeys;
use serde_json::json;
use support::*;

const PAGES: [&str; 9] =
    ["home", "chat", "composer", "model-picker", "approval", "settings", "account", "extensions", "automations"];

/// The size of a new window of the released client.
const SIZE: (f32, f32) = (1280.0, 800.0);
const SCALE: f32 = 2.0;

const FLASH: &str = "DeepSeek V4 Flash";
const ASKED: &str = "看看这个文件夹里有什么，再用一句话说明这份周报";
const COMMAND: &str = "ls -la";
const ANSWER: &str = "文件夹里只有一份 **notes.txt**。这份周报说明了三件事：\n\n1. 原生窗口已经画出来\n2. 输入法可以组字\n3. 明暗两种外观都看过\n\n```bash\ncat notes.txt\n```";
const WRITTEN: [&str; 2] = ["把三件事改成一段话，语气平实一点，", "最后补一句下周要做什么。"];
const DAILY: &str = "每天汇总周报";

fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let [page, look, out] = &words[..] else { return usage() };
    if !PAGES.contains(&page.as_str()) || !["light", "dark"].contains(&look.as_str()) {
        return usage();
    }

    let home = TempRoot::new("page", BuildChannel::Dev);
    std::fs::create_dir_all(home.path.join("data")).unwrap();
    let folder = home.path.canonicalize().unwrap();
    write(&folder.join("weekly-report/notes.txt"), "原生窗口\n".as_bytes());
    let at = |name: &str| TempRoot::borrowed(folder.join(name), BuildChannel::Dev);
    let world = World::over(at("data"), at("weekly-report"), CountingKeys::kept_in(folder.join("key-store")));
    publish_catalog(&world.platform);
    let clock = world.clock.clone();
    // The released pictures were taken in Shanghai.
    clock.move_to_offset(480);
    let machine = Machine::behind(Gateway::start(&world.platform), world, &folder, clock, 0);
    let (host, _) = machine.start_in(Locale::ZhCn);
    let shell = host.open_window_with(Surface::Workspace, Locale::ZhCn, None);
    let mut app = App { rt: opened(shell.headless(SIZE, Env::new(false, SCALE))), machine: &machine };

    app.begins(look == "dark");
    app.shows(page);
    // Nothing is pointed at.
    app.rt.pointer_move(SIZE.0 / 2.0, SIZE.1 - 2.0);
    refresh(&mut app.rt);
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

/// The entry of the application at login as the system has it at first.
struct NotAtLogin;

impl LoginItemPort for NotAtLogin {
    fn state(&self) -> Result<LoginItemState, SystemFailure> {
        Ok(LoginItemState::Off)
    }

    fn turn(&self, _: bool) -> Result<LoginItemState, SystemFailure> {
        Err(SystemFailure::Unsupported)
    }

    fn open_settings(&self) -> Result<(), SystemFailure> {
        Err(SystemFailure::Unsupported)
    }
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
        self.press("workspace/choose");
        self.until("the folder", |rt| offers(rt, "workspace/file", "notes.txt").is_some());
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
            _ => self.automates(),
        }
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

    /// Two automations, one of them paused, and a run of the other that has ended. The program is one the system
    /// can start at login.
    fn automates(&mut self) {
        self.host().start_at_login_by(Arc::new(NotAtLogin));
        go(&mut self.rt, Surface::Automations);
        fill(&mut self.rt, TextInput::Sentence.key(), "每天 9 点汇总周报");
        self.press("automation/new-create");
        self.until("the automation", |rt| offers(rt, "automation/task", "汇总周报").is_some());
        go(&mut self.rt, Surface::Conversation);
        let made = self.host().automation_snapshot().unwrap().tasks.remove(0);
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
        // It stays in the folder it was made in.
        let daily = task(made.id.as_str(), DAILY, true, made.schedule);
        let id = daily.id.clone();
        let monday = ScheduleSpec::cron("0 10 * * 1").unwrap();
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
