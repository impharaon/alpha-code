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
use codepuppy_contracts::layout::{BuildChannel, LayoutKey};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_desktop::{DesktopHost, Surface, WALLET_SIZE, WindowShell};
use codepuppy_ui::Locale;
use codepuppy_ui::components::menu_item_key;
use codepuppy_ui::frame::ACCOUNT_KEY;
use codepuppy_ui::host::{ElementInfo, Env, Runtime, write_png};
use entrypoints::*;
use feature_automation::FeatureAction as AutomationAction;
use feature_conversation::{COMPOSER, TIER_BUTTON};
use production::CountingKeys;
use serde_json::json;
use support::*;

const PAGES: [&str; 26] = [
    "home",
    "chat",
    "composer",
    "model-picker",
    "approval",
    "settings",
    "account",
    "account-signed-out",
    "account-used-up",
    "account-bills",
    "account-loading",
    "account-failed",
    "account-menu",
    "wallet-loading",
    "wallet-failed",
    "wallet-sign-in",
    "models",
    "models-keys",
    "models-refused",
    "models-more",
    "models-add",
    "models-service",
    "models-key",
    "models-failed",
    "extensions",
    "automations",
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
/// What `account-used-up` and `account-bills` paid for: how many days ago, the kind, the action and the amount.
const SPENT: [(i64, &str, Option<&str>, i64); 12] = [
    (0, "usage_settled", Some("model.invoke.chat"), -1250),
    (0, "usage_settled", Some("tool.image_generate"), -320),
    (0, "allowance_consumed", Some("model.invoke.chat"), -8),
    (1, "usage_settled", Some("model.invoke.chat"), -460),
    (1, "usage_settled", Some("tool.web_search"), -30),
    (2, "usage_settled", Some("model.invoke.chat"), -2100),
    (3, "usage_settled", Some("tool.vision"), -540),
    (4, "usage_settled", Some("model.invoke.chat"), -980),
    (4, "refund_applied", None, 200),
    (5, "usage_settled", Some("tool.web_fetch"), -75),
    (6, "usage_settled", Some("model.invoke.chat"), -1310),
    (6, "payment_credited", None, 10_000),
];

/// The model services of `models-keys` and its like, with the key each takes, and the key in `models-refused`
/// that is none of them.
const DEEPSEEK: (&str, &str) = ("api.deepseek.com", "sk-first-0001");
const GATEWAY: (&str, &str) = ("llm.example.com", "sk-own-0002");
/// The pages with a key of the user and an endpoint of theirs.
const KEYED: [&str; 4] = ["models-keys", "models-refused", "models-more", "models-key"];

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
    // The time zone of the released side.
    world.clock.move_to_offset(480);
    has_the_account_of_the_released_side(&world, page);
    has_the_providers_of_the_released_side(&world, page);
    publish_catalog(&world.platform);
    let clock = world.clock.clone();
    let machine = Machine::behind(Gateway::start(&world.platform), world, &folder, clock, 0);
    let (host, _) = machine.start_in(Locale::ZhCn);
    let shell = host.open_window_with(Surface::Workspace, Locale::ZhCn, None);
    let mut app = App { rt: opened(shell.headless(SIZE, Env::new(false, SCALE))), machine: &machine };

    app.begins(look == "dark", page);
    app.shows(page);
    // The pointer goes where nothing answers to it, and what it left has the time to fade.
    app.rt.pointer_move(SIZE.0 / 2.0, 2.0);
    for _ in 0..30 {
        app.rt.frame(1.0 / 30.0);
    }
    if page == "account-loading" {
        app.rt.settle_all();
    } else {
        refresh(&mut app.rt);
    }
    if page.starts_with("wallet-") {
        // It has a window of its own.
        let mut wallet = host.open_wallet().unwrap().headless(Env::new(false, SCALE));
        for _ in 0..30 {
            wallet.frame(1.0 / 30.0);
        }
        wallet.settle_all();
        draw(&mut wallet, WALLET_SIZE, Path::new(out));
    } else {
        draw(&mut app.rt, SIZE, Path::new(out));
    }
    machine.world.nothing_left_this_computer();
    host.shutdown(Duration::from_secs(20));
    println!("{out}");
}

/// Writes what `rt` shows, and beside it where everything of it is.
fn draw<S: 'static>(rt: &mut Runtime<S>, size: (f32, f32), out: &Path) {
    let (width, height, rgba) = picture::pixels(rt, size, SCALE);
    write_png(out, width, height, &rgba).unwrap();
    let drawn: Vec<String> = rt.elements().iter().filter_map(measured).collect();
    std::fs::write(out.with_extension("txt"), drawn.join("\n") + "\n").unwrap();
}

/// What the account service of `world` says of the account `page` is about.
fn has_the_account_of_the_released_side(world: &World, page: &str) {
    let mut state = world.platform.state();
    let is_used_up = ["account-used-up", "account-bills"].contains(&page);
    let (used, resets_in) = if is_used_up { (100, 300) } else { (38, 5000) };
    state.summary["plan"]["name"] = json!("专业版");
    state.summary["plan"]["window7d"] = json!({ "usedCredits": used, "limitCredits": 100, "resetsInMin": resets_in });
    let tokens = if page == "account-menu" { vec![3, 5, 4, 8, 6, 2, 1, 7, 9, 6, 5, 8, 4, 2] } else { Vec::new() };
    let day =
        |(at, tokens): (usize, i64)| json!({ "date": format!("2026-12-{:02}", at + 9), "tokens": tokens * 1_000_000 });
    state.summary["usage"]["todayTokens"] = json!(if tokens.is_empty() { 0 } else { 1_900_000 });
    state.summary["usageSeries"] = tokens.into_iter().enumerate().map(day).collect();
    let paid = [(1, "payment_credited", None, 100_000)];
    let spent: &[(i64, &str, Option<&str>, i64)] = if is_used_up { &SPENT } else { &paid };
    let lines = spent.iter().enumerate().map(|(at, (ago, kind, action, amount))| {
        let mut line = sample(LEDGER_PAGE)["transactions"][0].take();
        line["seq"] = json!(spent.len() - at);
        line["op_id"] = json!(format!("o{at}"));
        line["reservation_id"] = json!(format!("r{at}"));
        line["kind"] = json!(kind);
        line["domain"] = json!(if *kind == "allowance_consumed" { "allowance" } else { "wallet" });
        line["amount"] = json!(amount);
        let minutes = ago * 24 * 60 + if is_used_up { i64::try_from(at).unwrap() } else { 0 };
        line["created_at"] = json!(NOW - minutes * 60_000);
        line["action_id"] = json!(action);
        if action.is_none() {
            line.as_object_mut().unwrap().remove("action_id");
        }
        line
    });
    state.ledger["transactions"] = lines.collect();
}

/// The endpoints on the disk of `world`, still without a key, and what the model services take.
fn has_the_providers_of_the_released_side(world: &World, page: &str) {
    let mut state = world.platform.state();
    if page == "models-failed" {
        state.account_errors.insert("GET /v1/models".to_owned(), 0);
    }
    if !KEYED.contains(&page) {
        return;
    }
    let deepseek = if page == "models-refused" { "sk-another" } else { DEEPSEEK.1 };
    let takes = [(DEEPSEEK.0, deepseek), GATEWAY].map(|(host, key)| (host.to_owned(), vec![key.to_owned()]));
    state.services = takes.into();
    let endpoint = |id: &str, name: &str| {
        let url = format!("https://{}/v1", GATEWAY.0);
        json!({ "id": id, "name": name, "compat": "openai", "baseURL": url, "models": ["gpt-5-mini"] })
    };
    let mut endpoints = vec![endpoint("gateway", "公司内网网关")];
    if page == "models-refused" {
        endpoints.push(endpoint("lab", "实验室"));
    }
    let document = serde_json::to_vec(&json!({ "v": 1, "providers": endpoints })).unwrap();
    write(&world.root.path.join(codepuppy_storage::relative_path(LayoutKey::CustomProviders)), &document);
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
    fn begins(&mut self, dark: bool, page: &str) {
        fill(&mut self.rt, "workspace/folder-input", self.machine.world.directory().as_str());
        self.press("workspace/open-folder");
        self.until("the folder", |rt| offers(rt, "workspace/file", "notes.txt").is_some());
        go(&mut self.rt, Surface::Settings);
        self.press("settings/tab-appearance");
        self.press(if dark { "settings/theme-option#2" } else { "settings/theme-option#1" });
        self.press("settings/tab-general");
        go(&mut self.rt, Surface::Account);
        sign_in(&self.machine.world, &mut self.rt, "account/sign-in", "acct_screen");
        if page == "models-failed" {
            // There is none to choose.
            return;
        }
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
            "account" | "account-used-up" => go(&mut self.rt, Surface::Account),
            "account-bills" => {
                go(&mut self.rt, Surface::Account);
                self.rt.wheel(800.0, 500.0, -4000.0);
                self.rt.frame(1.0 / 60.0);
                self.rt.settle_all();
            }
            "account-menu" => press(&mut self.rt, ACCOUNT_KEY),
            "account-signed-out" | "account-loading" | "account-failed" => self.is_signed_out(page),
            "wallet-loading" | "wallet-failed" | "wallet-sign-in" => {
                let (session, renewal) = ("POST /api/auth/desktop-session", "POST /auth/token");
                let refused: &[(&str, u16)] = match page {
                    "wallet-failed" => &[(session, 500)],
                    "wallet-sign-in" => &[(session, 401), (renewal, 400)],
                    _ => &[],
                };
                let refused = refused.iter().map(|(line, status)| ((*line).to_owned(), *status));
                self.machine.world.platform.state().account_errors.extend(refused);
                go(&mut self.rt, Surface::Account);
                self.press("account/top-up");
                self.until("its answer", |rt| host_of(rt).pending_background_jobs() == 0);
            }
            "extensions" => {
                go(&mut self.rt, Surface::Customization);
                self.press("customization/tab-connectors");
                self.press("customization/refresh");
                self.until("the catalog", |rt| !entries(rt, "customization/catalog").is_empty());
            }
            _ if page.starts_with("models") => self.brings_providers(page),
            _ => self.automates(),
        }
    }

    /// The page of the account without one, or right after a sign-in the account service does not answer.
    fn is_signed_out(&mut self, page: &str) {
        sign_out_by_menu(&mut self.rt);
        self.until("the sign-out", |rt| production::account_of(host_of(rt)).is_none());
        go(&mut self.rt, Surface::Account);
        let world = &self.machine.world;
        match page {
            "account-failed" => {
                let lost = ["GET /v1/account/summary", "GET /v1/billing/transactions"].map(|line| (line.to_owned(), 0));
                world.platform.state().account_errors.extend(lost);
                sign_in(world, &mut self.rt, "account/sign-in", "acct_screen");
            }
            "account-loading" => {
                world.platform.state().account_reads = Some(Arc::new(StepGate::default()));
                press(&mut self.rt, "account/sign-in");
                let state = world.browser.last_state();
                let link = format!("codepuppy://auth/callback?state={state}&code=code-acct_screen");
                self.host().ingest_deep_link(&link).unwrap();
                self.until("the page", |rt| element(rt, "account/spend:loading").is_some());
            }
            _ => {}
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

    /// The page of the models and providers. The keys are typed in, as a user would.
    fn brings_providers(&mut self, page: &str) {
        go(&mut self.rt, Surface::Settings);
        self.press("settings/tab-models");
        if KEYED.contains(&page) {
            self.press("models/providers-add");
            fill(&mut self.rt, "models/custom-key", DEEPSEEK.1);
            self.press("models/provider-save");
            self.until("the key", |rt| element(rt, "models/provider/deepseek:test").is_some());
            self.presses_entry("gateway", 0);
            fill(&mut self.rt, "models/custom-key", GATEWAY.1);
            self.press("models/provider-save");
            self.until("the endpoint", |rt| element(rt, "models/provider/gateway:test").is_some());
        }
        match page {
            "models-keys" | "models-refused" => self.is_answered("models/provider/deepseek:test"),
            "models-more" => self.press("models/provider/gateway:more"),
            "models-add" => self.press("models/providers-add"),
            "models-service" => {
                self.press("models/providers-add");
                pick_option(&mut self.rt, "models/provider-choice", "其它服务（OpenAI / Anthropic 兼容）");
            }
            "models-key" => {
                self.presses_entry("deepseek", 0);
                fill(&mut self.rt, "models/custom-key", DEEPSEEK.1);
                self.is_answered("models/provider-test");
            }
            "models-failed" => {
                let world = &self.machine.world;
                for (asked, wait) in [(1, 3_000), (2, 10_000), (3, 30_000)] {
                    until(&mut self.rt, "the question", |rt| {
                        world.platform.count("GET /v1/models") >= asked && host_of(rt).pending_background_jobs() == 0
                    });
                    world.clock.advance_millis(wait);
                }
                self.until("the failure", |rt| element(rt, "models/platform-retry").is_some());
            }
            _ => {}
        }
    }

    /// Presses the entry `at` of what else can be done with `provider`.
    fn presses_entry(&mut self, provider: &str, at: usize) {
        let more = format!("models/provider/{provider}:more");
        self.press(&more);
        self.press(&menu_item_key(&more, at));
    }

    /// Presses `test`, which a model service answers after twelve milliseconds.
    fn is_answered(&mut self, test: &str) {
        let world = &self.machine.world;
        let held = Arc::new(StepGate::default());
        let asked = world.platform.state().service_asked.len();
        world.platform.state().service_answers = Some(held.clone());
        press_only(&mut self.rt, test);
        until(&mut self.rt, "the question", |_| world.platform.state().service_asked.len() > asked);
        world.clock.advance_millis(12);
        held.release(1);
        world.platform.state().service_answers = None;
        self.until("the answer", |rt| host_of(rt).pending_background_jobs() == 0);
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
