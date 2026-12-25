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
use std::time::Duration;

use candidate::*;
use codepuppy_automation::{AutomationTask, CatchUpPolicy, OverlapPolicy, ScheduleSpec};
use codepuppy_contracts::entities::AutomationId;
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::ports::ClockPort;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_storage::packages_db::DesiredState;
use codepuppy_ui::Locale;
use codepuppy_ui::Message;
use codepuppy_ui::components::open_key;
use codepuppy_ui::host::{ElementInfo, Env, Runtime, write_png};
use entrypoints::*;
use feature_automation::FeatureAction as AutomationAction;
use feature_conversation::{COMPOSER, TIER_BUTTON};
use feature_customization::{BUILTIN_SAVE_KEY, BUILTIN_TEXT_KEY, SEARCH_KEY};
use production::CountingKeys;
use serde_json::{Value, json};
use support::*;

const PAGES: [&str; 31] = [
    "home",
    "chat",
    "composer",
    "model-picker",
    "approval",
    "settings",
    "account",
    "extensions",
    "ext-skills",
    "ext-agents",
    "ext-packages",
    "ext-search",
    "ext-no-match",
    "ext-offer",
    "ext-offer-package",
    "ext-cloud",
    "ext-reached",
    "ext-installed",
    "ext-packages-installed",
    "ext-skills-installed",
    "ext-agents-installed",
    "ext-menu",
    "ext-package",
    "ext-package-connector",
    "ext-skill",
    "ext-agent",
    "ext-builtin-menu",
    "ext-builtin-text",
    "ext-builtin-ask",
    "ext-builtin-changed",
    "automations",
];

/// The packages of the catalog that are installed in the pictures that say so, as on the released side
/// (`packages/ui-mac/test-visual/released/extensions.ts`): the version when it is not the newest, and whether it is on.
const HAS: [(&str, Option<&str>, bool); 5] = [
    ("package:dev-kit", None, true),
    ("package:github", None, true),
    ("mcp:git", Some("1.0.0"), true),
    ("package:video", None, false),
    ("package:supabase", None, true),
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
/// The menu of an agent of the engine.
const PLAN: &str = "customization/builtin/agent:plan:menu";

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
    let catalog = publish_catalog(&world.platform);
    let clock = world.clock.clone();
    let machine = Machine::behind(Gateway::start(&world.platform), world, &folder, clock, 0);
    let (host, _) = machine.start_in(Locale::ZhCn);
    let shell = host.open_window_with(Surface::Workspace, Locale::ZhCn, None);
    let mut app = App { rt: opened(shell.headless(SIZE, Env::new(false, SCALE))), machine: &machine, catalog };

    app.begins(look == "dark");
    app.shows(page);
    // The pointer goes where nothing answers to it, and what it left has the time to fade.
    app.rt.pointer_move(SIZE.0 / 2.0, 2.0);
    for _ in 0..30 {
        app.rt.frame(1.0 / 30.0);
    }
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

struct App<'a> {
    rt: Runtime<WindowShell>,
    machine: &'a Machine,
    catalog: Value,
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
            // The released client has two pictures here: with and without its remote catalog.
            "extensions" | "ext-reached" => self.shows_extensions("connectors"),
            "ext-skills" => self.shows_extensions("skills"),
            "ext-agents" => self.shows_extensions("agents"),
            "ext-packages" => self.shows_extensions("packages"),
            "ext-search" | "ext-no-match" => {
                self.shows_extensions("connectors");
                fill(&mut self.rt, SEARCH_KEY, if page == "ext-search" { "git" } else { "没有这样的" });
            }
            "ext-offer" => self.opens("connectors", OFFERS, "音视频理解"),
            "ext-offer-package" => self.opens("packages", OFFERS, "开发工具包"),
            "ext-cloud" => {
                self.shows_extensions("connectors");
                self.press(&open_key(&format!("{OFFERS}package:cloud-tasks/cloud:code-review")));
            }
            "ext-builtin-menu" => {
                self.shows_extensions("agents");
                self.press(PLAN);
            }
            "ext-builtin-text" => {
                self.shows_extensions("skills");
                choose_in(&mut self.rt, "customization/builtin/command:init:menu", Message::CustomizationRewrite);
            }
            "ext-builtin-ask" => {
                self.shows_extensions("agents");
                choose_in(&mut self.rt, "customization/builtin/agent:build:menu", Message::CustomizationBan);
            }
            _ if page.starts_with("ext-") => {
                self.installs();
                match page {
                    "ext-installed" => self.shows_extensions("connectors"),
                    "ext-packages-installed" => self.shows_extensions("packages"),
                    "ext-skills-installed" => self.shows_extensions("skills"),
                    "ext-agents-installed" => self.shows_extensions("agents"),
                    "ext-package" => self.opens("packages", INSTALLED, "开发工具包"),
                    "ext-package-connector" => self.opens("connectors", INSTALLED, "GitHub（官方，完整）"),
                    "ext-skill" => self.opens("skills", INSTALLED, "conventional-commits"),
                    "ext-agent" => self.opens("agents", INSTALLED, "code-reviewer"),
                    "ext-builtin-changed" => self.changes_the_agents(),
                    _ => {
                        self.shows_extensions("connectors");
                        self.press(&format!("{INSTALLED}all/mcp:git:menu"));
                    }
                }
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

    /// The list `channel` of the extensions, with what the catalog has.
    fn shows_extensions(&mut self, channel: &str) {
        go(&mut self.rt, Surface::Customization);
        self.press(&format!("customization/tab-{channel}"));
        self.until("the catalog", |rt| !offered(rt).is_empty());
    }

    /// The page behind the card `name` of the list `channel`, one of the `kind` [`INSTALLED`] or [`OFFERS`].
    fn opens(&mut self, channel: &str, kind: &str, name: &str) {
        self.shows_extensions(channel);
        let (key, _) = cards(&self.rt, kind).into_iter().find(|(_, own)| own == name).unwrap();
        self.press(&open_key(&key));
    }

    /// The agents of the engine after the user hid one, switched one off and rewrote one.
    fn changes_the_agents(&mut self) {
        self.shows_extensions("agents");
        choose_in(&mut self.rt, PLAN, Message::CustomizationHide);
        choose_in(&mut self.rt, "customization/builtin/agent:explore:menu", Message::CustomizationBan);
        choose_in(&mut self.rt, "customization/builtin/agent:general:menu", Message::CustomizationRewrite);
        fill(&mut self.rt, BUILTIN_TEXT_KEY, "先列出步骤，再动手。");
        self.press(BUILTIN_SAVE_KEY);
    }

    /// The packages of [`HAS`], as they are after they were installed from the catalog.
    fn installs(&mut self) {
        for (id, version, is_on) in HAS {
            let published = self.catalog["packages"].as_array().unwrap().iter().find(|package| package["id"] == id);
            let mut manifest = published.unwrap()["manifest"].clone();
            if let Some(version) = version {
                manifest["version"] = json!(version);
            }
            let mut install = packages::install(&manifest, false, false);
            install.install_metadata_json = Some(json!({ "installChannel": { "kind": "catalog" } }).to_string());
            if !is_on {
                install.desired_state = DesiredState::Disabled;
            }
            self.host().install_package(&install).unwrap();
        }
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
