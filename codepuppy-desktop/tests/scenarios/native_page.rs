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

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use candidate::*;
use codepuppy_automation::{AutomationTask, CatchUpPolicy, OverlapPolicy, ScheduleSpec};
use codepuppy_contracts::entities::{AutomationId, InstallScope};
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::ports::ClockPort;
use codepuppy_desktop::bindings::dialog::{CLEAR_CONFIRM_KEY, CONFIRM_KEY};
use codepuppy_desktop::bindings::gone::GONE_KEY;
use codepuppy_desktop::bindings::palette::PALETTE;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_storage::packages_db::{DesiredState, PackageKey};
use codepuppy_ui::components::palette_row_key;
use codepuppy_ui::host::{ElementInfo, Env, Key, Mods, Runtime, write_png};
use codepuppy_ui::{Command, Locale};
use entrypoints::*;
use feature_automation::FeatureAction as AutomationAction;
use feature_conversation::{COMPOSER, TIER_BUTTON};
use production::CountingKeys;
use serde_json::json;
use support::*;

/// `clear-credentials`, `clear-data` and `tooltip` are not among those of `shot.ts`: the released client asks the
/// first two in a box of the system, which no page has.
const PAGES: [&str; 20] = [
    "home",
    "chat",
    "composer",
    "model-picker",
    "approval",
    "settings",
    "account",
    "extensions",
    "extensions-installed",
    "automations",
    "chat-menu",
    "rename",
    "delete",
    "search",
    "search-found",
    "gone",
    "zoomed",
    "clear-credentials",
    "clear-data",
    "tooltip",
];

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
    // In Shanghai, as the released pages are drawn.
    clock.move_to_offset(8 * 60);
    let machine = Machine::behind(Gateway::start(&world.platform), world, &folder, clock, 0);
    let (host, _) = machine.start_in(Locale::ZhCn);
    let shell = host.open_window_with(Surface::Workspace, Locale::ZhCn, None);
    let mut app = App { rt: opened(shell.headless(SIZE, Env::new(false, SCALE))), machine: &machine };

    app.begins(look == "dark");
    app.shows(page);
    // The pointer stands on nothing, as over the released pages.
    if page != "tooltip" {
        app.rt.pointer_move(SIZE.0 / 2.0, 2.0);
    }
    refresh(&mut app.rt);
    // What the pointer left has faded.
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
            "extensions-installed" => {
                self.installs();
                go(&mut self.rt, Surface::Customization);
                self.until("the packages", |rt| says(rt, "开发工具包") && !says(rt, "正在生效"));
            }
            "automations" => self.automates(),
            "chat-menu" => self.chat_menu(None),
            "rename" => self.chat_menu(Some("重命名")),
            "delete" => self.chat_menu(Some("删除")),
            "gone" => self.goes_back_to_a_deleted_chat(),
            "clear-credentials" | "clear-data" => {
                go(&mut self.rt, Surface::Settings);
                self.press(&format!("settings/{page}"));
                self.until("the question", |rt| element(rt, CLEAR_CONFIRM_KEY).is_some());
                self.until("how much it is", |rt| page == "clear-credentials" || says(rt, "将删除约"));
            }
            "tooltip" => {
                let (x, y) = self.rt.find(Surface::Conversation.tab_key()).unwrap();
                self.rt.pointer_move(x, y);
                for _ in 0..90 {
                    self.rt.frame(1.0 / 60.0);
                }
            }
            "zoomed" => {
                self.chats();
                key(&mut self.rt, Key::Command('='), Mods::CMD);
            }
            _ => {
                self.chats();
                key(&mut self.rt, Key::Command('k'), Mods::CMD);
                if page == "search-found" {
                    type_text(&mut self.rt, "notes");
                    let found = palette_row_key(PALETTE, 0);
                    self.until("the file", |rt| label_of(rt, &found).is_some_and(|name| name.starts_with("notes.txt")));
                }
            }
        }
    }

    /// Opens the menu of the chat in the sidebar, and presses the entry `words` in it.
    fn chat_menu(&mut self, words: Option<&str>) {
        self.chats();
        self.opens_chat_menu(words);
    }

    fn opens_chat_menu(&mut self, words: Option<&str>) {
        let named = |rt: &Runtime<WindowShell>, words: &str| {
            let named = |info: &ElementInfo| info.accessible_name.as_deref() == Some(words);
            rt.elements().into_iter().find(named).and_then(|info| info.key)
        };
        self.until("the chat in the list", |rt| named(rt, "对话操作").is_some());
        let menu = named(&self.rt, "对话操作").unwrap();
        press_only(&mut self.rt, &menu);
        refresh(&mut self.rt);
        if let Some(words) = words {
            let entry = named(&self.rt, words).unwrap();
            press_only(&mut self.rt, &entry);
            refresh(&mut self.rt);
        }
    }

    /// The chat is deleted from another one, and the window goes back to it.
    fn goes_back_to_a_deleted_chat(&mut self) {
        self.chats();
        key(&mut self.rt, Key::Command('n'), Mods::CMD);
        self.opens_chat_menu(Some("删除"));
        self.press(CONFIRM_KEY);
        self.until("the dialog is gone", |rt| element(rt, CONFIRM_KEY).is_none());
        self.host().run_command(id_of(&self.rt), Command::GoBack).unwrap();
        self.until("the page of a chat that is gone", |rt| element(rt, GONE_KEY).is_some());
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

    /// Three packages, one of them switched off.
    fn installs(&mut self) {
        let mut loaded = HashMap::new();
        for (id, name, is_on) in
            [("video", "音视频", true), ("github", "GitHub", true), ("dev-kit", "开发工具包", false)]
        {
            let mut package = packages::definition(id);
            package["id"] = json!(format!("package:{id}"));
            package["presentation"]["locales"]["zh"]["displayName"] = json!(name);
            let mut install = packages::install(&package, false, false);
            if !is_on {
                install.desired_state = DesiredState::Disabled;
            }
            self.host().install_package(&install).unwrap();
            let key = PackageKey { id: install.package_id, scope: InstallScope::Global };
            loaded.insert(key, packages::content(&package));
        }
        self.host().extensions_loaded(loaded);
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
