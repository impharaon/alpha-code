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
#[path = "../support/chats.rs"]
mod chats;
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
use std::sync::Arc;
use std::time::Duration;

use candidate::*;
use codepuppy_automation::{AutomationTask, CatchUpPolicy, ScheduleSpec};
use codepuppy_contracts::entities::{AccountId, AutomationId, SessionId};
use codepuppy_contracts::layout::{BuildChannel, LayoutKey};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::session::ChangeSide;
use codepuppy_contracts::system::SystemFailure;
use codepuppy_desktop::bindings::dialog::CONFIRM_KEY;
use codepuppy_desktop::bindings::gone::GONE_KEY;
use codepuppy_desktop::bindings::palette::PALETTE;
use codepuppy_desktop::bindings::problems::PROBLEMS_KEY;
use codepuppy_desktop::bindings::project_trust::{PROJECT_PLUGINS, PROJECT_TRUST};
use codepuppy_desktop::bindings::sidebar::NEW_KEY;
use codepuppy_desktop::{DesktopHost, Surface, WALLET_SIZE, WindowShell};
use codepuppy_permissions::egress_cua::EgressDestination;
use codepuppy_permissions::egress_documents::{
    EgressPassBasis, EgressPassRecord, EgressPassSession, EgressPassTier, EgressSessionRef,
};
use codepuppy_permissions::partitions::policy_account;
use codepuppy_permissions::rules::{AccountPartition, SavedAt};
use codepuppy_storage::PolicyDocument;
use codepuppy_storage::packages_db::DesiredState;
use codepuppy_ui::components::{menu_item_key, open_key, palette_row_key};
use codepuppy_ui::frame::ACCOUNT_KEY;
use codepuppy_ui::host::{ElementInfo, Env, Key, Mods, Runtime, write_png};
use codepuppy_ui::system::{LoginItemPort, LoginItemState};
use codepuppy_ui::{Command, DiffPress, Locale, Message, diff_part_key, list_item_key};
use codepuppy_workspace::ClearLevel;
use entrypoints::*;
use feature_automation::{FeatureAction as AutomationAction, TextInput};
use feature_conversation::{COMPOSER, MODEL_BUTTON, MODELS, TIER_BUTTON, TIERS};
use feature_customization::{BUILTIN_SAVE_KEY, BUILTIN_TEXT_KEY, SEARCH_KEY};
use feature_settings::FeatureAction as SettingsAction;
use feature_workspace::{MARKDOWN_KEY, TURN_COMMENT_KEY, TURN_KEY, WorkspaceTab};
use production::CountingKeys;
use serde_json::{Value, json};
use support::*;

/// `clear-credentials`, `clear-data`, `project-trust`, `project-plugins`, `ext-plugin`, `tooltip` and `account-old`
/// are not among those of `shot.ts`: the released client asks the first three in a box of the system, which no page
/// has, is not drawn with a plugin of a project, and drops what it could not refresh.
const PAGES: [&str; 81] = [
    "home",
    "chat",
    "composer",
    "model-picker",
    "approval",
    "settings",
    "settings-tools",
    "settings-sites",
    "settings-appearance",
    "settings-notifications",
    "settings-keybinds",
    "settings-memory",
    "settings-runtimes",
    "settings-diagnostics",
    "settings-problems",
    "account",
    "account-signed-out",
    "account-used-up",
    "account-bills",
    "account-loading",
    "account-failed",
    "account-old",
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
    "automations-new",
    "automations-content",
    "automations-settings",
    "chat-menu",
    "rename",
    "delete",
    "search",
    "search-found",
    "gone",
    "zoomed",
    "files",
    "changes",
    "comments",
    "terminal",
    "preview",
    "code",
    "block",
    "clear-credentials",
    "clear-data",
    "project-trust",
    "project-plugins",
    "ext-plugin",
    "tooltip",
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

/// What the project of `project-trust` keeps beside its code.
const PROJECT_SETTINGS: &str = r#"{
  "mcp": { "github": { "type": "local", "command": ["npx"] }, "linear": { "type": "remote", "url": "https://l.test" } },
  "agent": { "reviewer": { "permission": { "edit": "deny" }, "model": "test/m" } }
}"#;

/// The pages of the rail, beside a chat whose model changed two files.
const RAIL_PAGES: [&str; 7] = ["files", "changes", "comments", "terminal", "preview", "code", "block"];

/// The size of the window `page` is drawn in: that of a new one of the released client, or one as wide as
/// `SHOT_WIDTH` says.
fn size_of(page: &str) -> (f32, f32) {
    chats::size_of(page).unwrap_or((asked_for("SHOT_WIDTH").unwrap_or(1280.0), 800.0))
}

/// What `scripts/native-pages/shot.ts` was given as `name`.
fn asked_for<T: std::str::FromStr>(name: &str) -> Option<T> {
    std::env::var(name).ok()?.parse().ok()
}

const SCALE: f32 = 2.0;

const FLASH: &str = "DeepSeek V4 Flash";
const CHAT: &str = "看看周报文件夹";
const ASKED: &str = "看看这个文件夹里有什么，再用一句话说明这份周报";
const COMMAND: &str = "ls -la";
const ANSWER: &str = "文件夹里只有一份 **notes.txt**。这份周报说明了三件事：\n\n1. 原生窗口已经画出来\n2. 输入法可以组字\n3. 明暗两种外观都看过\n\n```bash\ncat notes.txt\n```";
const WRITTEN: [&str; 2] = ["把三件事改成一段话，语气平实一点，", "最后补一句下周要做什么。"];
const DAILY: &str = "每天汇总周报";
/// The menu of an agent of the engine.
const PLAN: &str = "customization/builtin/agent:plan:menu";
/// The table of `TABLE` in `packages/ui-mac/test-visual/released/rail.ts`.
const TABLE: &str = r#"{"columns":[{"key":"what","label":"事情"},{"key":"who","label":"谁"},{"key":"days","label":"天数","align":"right"}],"rows":[{"what":"右栏照正式版改","who":"小王","days":3},{"what":"写验收记录","who":"小李","days":1}]}"#;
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
    let is_known = PAGES.contains(&page.as_str()) || chats::PAGES.contains(&page.as_str());
    if !is_known || !["light", "dark"].contains(&look.as_str()) {
        return usage();
    }
    let size = size_of(page);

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
    // The time zone of the released side.
    world.clock.move_to_offset(480);
    has_the_account_of_the_released_side(&world, page);
    has_the_providers_of_the_released_side(&world, page);
    let catalog = publish_catalog(&world.platform);
    let clock = world.clock.clone();
    if page == "settings-sites" {
        allows_what_the_released_side_does(&world);
    }
    let machine = Machine::behind(Gateway::start(&world.platform), world, &folder, clock, 0);
    machine.gateway.names_sessions(CHAT);
    let (host, _) = machine.start_in(Locale::ZhCn);
    let shell = host.open_window_with(Surface::Workspace, Locale::ZhCn, None);
    let mut app = App { rt: opened(shell.headless(size, Env::new(false, SCALE))), machine: &machine, catalog };
    // As the released one was used: its window had the keyboard.
    app.rt.window_focus(true);

    app.begins(look == "dark", page);
    app.shows(page);
    // The pointer goes where nothing answers to it, and what it left has the time to fade.
    if page != "tooltip" {
        app.rt.pointer_move(size.0 / 2.0, 2.0);
    }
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
        draw(&mut app.rt, size, Path::new(out));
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
    let is_used_up = ["account-used-up", "account-bills", "account-old"].contains(&page);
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

/// What the user allowed for good, and where chats went without asking: `allowed` of
/// `packages/ui-mac/test-visual/released/tools.ts`.
fn allows_what_the_released_side_does(world: &World) {
    let user = policy_account(&AccountId::new("acct_screen").unwrap()).unwrap();
    let AccountPartition::Account { account_id: user } = user else { panic!("{user:?}") };
    let rule = |action: &str, resource: &str, at: &str| json!({ "action": action, "resource": resource, "effect": "allow", "at": at });
    let rules = [
        rule("external_directory", "/Users/me/资料/*", "2026-12-18T06:20:00.000Z"),
        rule("shell", "git status *", "2026-12-16T02:05:00.000Z"),
        rule("websearch", "*", "2026-12-15T09:40:00.000Z"),
    ];
    let site = |kind: &str, value: &str, at: &str| json!({ "site": { "kind": kind, "value": value }, "at": at });
    let sites = [
        site("domain", "github.com", "2026-12-17T01:12:30.000Z"),
        site("host", "203.0.113.9", "2026-12-19T08:03:10.000Z"),
    ];
    let session = SessionId::new("ses_before").unwrap();
    let session = EgressSessionRef { generation: 1, session, directory: world.directory() };
    let basis = EgressPassBasis::new(vec![EgressPassSession { session, tier: EgressPassTier::Allow }], 1).unwrap();
    let pypi = EgressDestination::new("pypi.org", 443).unwrap();
    let pass = |number: u64, at: &str| {
        let record = EgressPassRecord::new([1; 16], number, SavedAt::parse(at).unwrap(), &pypi, &basis);
        format!("{}\n", serde_json::to_string(&record).unwrap())
    };
    let policy = world.root.compose().policy;
    let keeps = |what, document: Value| write(policy.path(what), document.to_string().as_bytes());
    keeps(
        PolicyDocument::CapabilityRules,
        json!({ "version": 1, "partitions": { user.as_str(): { "user-global": rules } } }),
    );
    keeps(PolicyDocument::EgressSites, json!({ "v": 1, "sites": sites }));
    let passes = [pass(1, "2026-12-18T03:00:00.000Z"), pass(2, "2026-12-20T05:30:00.000Z")];
    write(policy.path(PolicyDocument::EgressPasses), passes.concat().as_bytes());
}

/// The endpoints on the disk of `world`, still without a key, and what the model services take.
fn has_the_providers_of_the_released_side(world: &World, page: &str) {
    let mut state = world.platform.state();
    let fails = match page {
        "models-failed" => Some(0),
        "settings-problems" => Some(503),
        _ => None,
    };
    state.account_errors.extend(fails.map(|status| ("GET /v1/models".to_owned(), status)));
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
    let pages = [&PAGES[..], &chats::PAGES[..]].concat().join("|");
    eprintln!("usage: native_page <{pages}> <light|dark> <out.png>");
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

    /// Scrolls the page down as far as it goes.
    fn goes_to_the_end(&mut self) {
        self.rt.wheel(800.0, 500.0, -4000.0);
        self.rt.frame(1.0 / 60.0);
        self.rt.settle_all();
    }

    fn until(&mut self, what: &str, done: impl Fn(&Runtime<WindowShell>) -> bool) {
        until_within(&mut self.rt, ENGINE_PATIENCE, what, done);
    }

    /// The folder, the look, the font size, the account and the model of somebody who has used the application
    /// before. For the page with a problem the platform never told its models.
    fn begins(&mut self, dark: bool, page: &str) {
        fill(&mut self.rt, "workspace/folder-input", self.machine.world.directory().as_str());
        self.press("workspace/open-folder");
        self.until("the folder", |rt| rail::lists(rt, "notes.txt"));
        go(&mut self.rt, Surface::Settings);
        self.press("settings/tab-appearance");
        self.press(if dark { "settings/theme#1" } else { "settings/theme#0" });
        self.press("settings/tab-general");
        if let Some(font) = asked_for("SHOT_FONT") {
            self.host().settings_action(id_of(&self.rt), SettingsAction::SetFontSize(font)).unwrap();
            self.host().flush_settings();
            refresh(&mut self.rt);
        }
        go(&mut self.rt, Surface::Account);
        sign_in(&self.machine.world, &mut self.rt, "account/sign-in", "acct_screen");
        if ["models-failed", "settings-problems"].contains(&page) {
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
        // The folder was chosen in the rail, which is closed on the released side.
        press(&mut self.rt, Surface::Workspace.tab_key());
    }

    fn asks_about_the_project(&mut self) {
        let own = Path::new(self.machine.world.directory().as_str()).join(".codepuppy");
        write(&own.join("codepuppy.jsonc"), PROJECT_SETTINGS.as_bytes());
        write(&own.join("plugins/sync.js"), b"export default { id: \"sync\", setup: async () => {} }\n");
        self.chats();
        self.until("the question", |rt| element(rt, PROJECT_TRUST).is_some());
    }

    fn asks_about_its_plugins(&mut self) {
        self.asks_about_the_project();
        self.press("app/project-trust:allow");
        self.until("the question about the code", |rt| element(rt, PROJECT_PLUGINS).is_some());
    }

    fn shows(&mut self, page: &str) {
        match page {
            page if chats::PAGES.contains(&page) => chats::shows(&mut self.rt, self.machine, page),
            "home" => {}
            "approval" => {
                self.press(TIER_BUTTON);
                self.press(&format!("{TIERS}#1"));
                self.asks();
                self.until("the card", |rt| element(rt, &card("allow-once")).is_some());
            }
            "chat" => self.chats(),
            "project-trust" => self.asks_about_the_project(),
            "project-plugins" => self.asks_about_its_plugins(),
            "ext-plugin" => {
                self.asks_about_its_plugins();
                self.press("app/project-plugins:allow");
                self.until("the answer", |rt| element(rt, PROJECT_PLUGINS).is_none());
                go(&mut self.rt, Surface::Customization);
                self.press("app/customize-packages");
                let mine = cards(&self.rt, INSTALLED).into_iter().find(|(_, name)| name == "sync.js");
                self.press(&mine.unwrap().0);
            }
            "composer" => {
                self.chats();
                compose(&mut self.rt, COMPOSER, "ba san jian shi", &WRITTEN.join("\n"));
            }
            "model-picker" => {
                self.press(MODEL_BUTTON);
                self.until("the models", |rt| element(rt, &format!("{MODELS}#0")).is_some());
            }
            "settings" => go(&mut self.rt, Surface::Settings),
            "settings-tools" | "settings-sites" => {
                go(&mut self.rt, Surface::Settings);
                self.press("settings/tab-tools");
                self.until("the tools", |rt| says(rt, "运行命令"));
                if page == "settings-sites" {
                    self.until("the sites", |rt| element(rt, "settings/pass#0").is_some());
                    self.goes_to_the_end();
                }
            }
            "settings-appearance"
            | "settings-notifications"
            | "settings-keybinds"
            | "settings-memory"
            | "settings-runtimes"
            | "settings-diagnostics" => {
                go(&mut self.rt, Surface::Settings);
                self.press(&page.replace("settings-", "settings/tab-"));
            }
            "settings-problems" => {
                gives_up_on_the_models(&self.machine.world, &mut self.rt);
                go(&mut self.rt, Surface::Settings);
                self.press("settings/tab-diagnostics");
                press(&mut self.rt, PROBLEMS_KEY);
            }
            "account" | "account-used-up" => go(&mut self.rt, Surface::Account),
            "account-old" => {
                go(&mut self.rt, Surface::Account);
                let lost = ["GET /v1/account/summary", "GET /v1/billing/transactions"].map(|line| (line.to_owned(), 0));
                self.machine.world.platform.state().account_errors.extend(lost);
                look_at_account_again(&mut self.rt);
            }
            "account-bills" => {
                go(&mut self.rt, Surface::Account);
                self.goes_to_the_end();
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
            "automations" => self.automates(),
            "automations-new" => {
                self.automates();
                self.press(NEW_KEY);
                fill(&mut self.rt, TextInput::Sentence.key(), "每天 9 点汇总周报");
            }
            "automations-content" => {
                self.automates();
                self.press("automation/tab#1");
            }
            "automations-settings" => {
                self.automates();
                self.press("automation/tab#2");
            }
            "chat-menu" => self.chat_menu(None),
            "rename" => self.chat_menu(Some("重命名")),
            "delete" => self.chat_menu(Some("删除")),
            "gone" => self.goes_back_to_a_deleted_chat(),
            "clear-credentials" | "clear-data" => {
                go(&mut self.rt, Surface::Settings);
                let is_all = page == "clear-data";
                ask_to_clear(&mut self.rt, if is_all { ClearLevel::Data } else { ClearLevel::Credentials });
                self.until("how much it is", |rt| !is_all || says(rt, "将删除约"));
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
            "search" | "search-found" => {
                self.chats();
                key(&mut self.rt, Key::Command('k'), Mods::CMD);
                if page == "search-found" {
                    type_text(&mut self.rt, "notes");
                    let found = palette_row_key(PALETTE, 0);
                    self.until("the file", |rt| label_of(rt, &found).is_some_and(|name| name.starts_with("notes.txt")));
                }
            }
            _ if page.starts_with("models") => self.brings_providers(page),
            _ => self.looks_beside(page),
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

    /// One of [`RAIL_PAGES`].
    fn looks_beside(&mut self, page: &str) {
        let folder = self.machine.world.directory();
        for (id, name, text) in [("call_2", "src/summary.ts", &*summary('+')), ("call_3", REPORT_NAME, REPORT)] {
            let input = json!({ "path": format!("{}/{name}", folder.as_str()), "content": text });
            self.machine.gateway.calls_next(id, "write", &input);
        }
        let table = format!("谁在哪天做完：\n\n```datatable\n{TABLE}\n```");
        let (answer, has) =
            if page == "block" { (&*table, "谁在哪天做完：") } else { (ANSWER, "输入法可以组字") };
        self.machine.gateway.says_next(answer);
        fill(&mut self.rt, COMPOSER, ASKED);
        self.press("conversation/send");
        self.until("the answer", |rt| says(rt, has) && element(rt, "conversation/stop").is_none());
        go(&mut self.rt, Surface::Workspace);
        match page {
            "changes" | "comments" => {
                rail::turn_to(&mut self.rt, WorkspaceTab::Review);
                self.until("the changes", |rt| says(rt, "summary.ts"));
                self.press(&diff_part_key(TURN_KEY, 0, DiffPress::Open));
                if page == "comments" {
                    self.comments("summary(names = FILES)", "为什么要留一个默认值？");
                    self.press("workspace/turn-comment-save");
                    self.comments("const said", "换个名字，叫 things");
                }
            }
            "block" => {
                let button = |rt: &Runtime<WindowShell>| {
                    let keys = rt.elements().into_iter().filter_map(|info| info.key);
                    keys.map(|key| key.to_string()).find(|key| key.ends_with(":block1:open"))
                };
                let open = button(&self.rt).unwrap();
                self.press(&open);
                let there = |rt: &Runtime<WindowShell>| node(rt, MARKDOWN_KEY).is_some();
                self.until("the block", there);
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

    /// The page of the models and providers. The keys are typed in, as a user would.
    fn brings_providers(&mut self, page: &str) {
        show_providers(&mut self.rt);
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
                gives_up_on_the_models(&self.machine.world, &mut self.rt);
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

    /// The list `channel` of the extensions, with what the catalog has.
    fn shows_extensions(&mut self, channel: &str) {
        go(&mut self.rt, Surface::Customization);
        self.press(&format!("app/customize-{channel}"));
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

    /// Writes `note` about the line of the changes that has `words`.
    fn comments(&mut self, words: &str, note: &str) {
        let line = |row: &usize| {
            let row = format!("{}/", element(&self.rt, &list_item_key(TURN_KEY, *row))?.path);
            let of_row = |info: &ElementInfo| {
                info.path.starts_with(&row) && info.text.as_deref().is_some_and(|text| text.contains(words))
            };
            self.rt.elements().iter().any(of_row).then_some(())
        };
        let row = (0..40).find(|row| line(row).is_some()).unwrap();
        // It stands out of the rail a little, as in the released client.
        press(&mut self.rt, &diff_part_key(TURN_KEY, row, DiffPress::Comment(ChangeSide::New)));
        fill(&mut self.rt, TURN_COMMENT_KEY, note);
    }

    /// Two automations, one of them paused, and a run of the other that has ended. The program is one the system
    /// can start at login.
    fn automates(&mut self) {
        self.host().start_at_login_by(Arc::new(NotAtLogin));
        go(&mut self.rt, Surface::Automations);
        fill(&mut self.rt, TextInput::Sentence.key(), "每天 9 点汇总周报");
        self.press("automation/new-create");
        self.until("the automation", |rt| automation_row(rt, "汇总周报").is_some());
        go(&mut self.rt, Surface::Conversation);
        let made = self.host().automation_snapshot().unwrap().tasks.remove(0);
        let task = |id: &str, name: &str, enabled: bool, schedule: ScheduleSpec| AutomationTask {
            id: AutomationId::new(id).unwrap(),
            name: name.to_owned(),
            prompt: name.to_owned(),
            enabled,
            schedule,
            catch_up: CatchUpPolicy::SkipMissed,
            anchor: self.machine.world.clock.now_utc(),
            next_due: None,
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
        show_automation(&mut self.rt, DAILY);
    }
}
