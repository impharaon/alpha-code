//! Scenario (T05 exit, C5, ADR-036#generation, ADR-059#runtime, ADR-060#boundaries): the two first scenes, each
//! as one case on one revision. What is saved in the settings is what the next chats run on, how the windows
//! look, and what the next process of the application finds. A prompt whose answer never arrived is looked up by
//! its id and not sent again, and the window it came from shows how it really ended.
//!
//! Every start of the application is a process of the operating system of its own: this program, started once
//! more with [`PHASE`] set, over the Production composition in a real headless window. The program a test runner
//! starts is the world around them ([`scene`]): the models, the platform, the key store and the folder. A start
//! knows of the one before it what lies on the disk, and which sessions to expect there.
//!
//! The engine is the one of this repository. In front of its port stands a [door](DOOR), which writes down what the
//! engine is asked and can be told to break the network: nothing in the host is replaced for that.
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/candidate.rs"]
mod candidate;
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

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use candidate::*;
use codepuppy_contracts::entities::SessionId;
use codepuppy_contracts::layout::{BuildChannel, LayoutKey};
use codepuppy_contracts::models::{PreflightBlockReason, SendBlockReason};
use codepuppy_desktop::composition::managed_engine::EngineInstall;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_session::timeline::ExecutionStatus;
use codepuppy_ui::host::{Env, Runtime};
use codepuppy_ui::{ColorMode, action_list_key};
use entrypoints::*;
use feature_conversation::{CHATS, CHATS_BUTTON, COMPOSER, NEW_CHAT};
use production::CountingKeys;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use support::*;

/// Says which start of the application this process is. Unset: the world around them.
const PHASE: &str = "CODEPUPPY_SCENES_CHILD_PHASE";
/// Holds what the starts [share](Shared), as JSON.
const SHARED: &str = "CODEPUPPY_SCENES_CHILD";
/// Begins the line a start says last, and what the next one is told.
const LEFT: &str = "SCENE-LEFT ";
/// The end of an application has to stay within this.
const END: Duration = Duration::from_secs(20);

const FLASH: (&str, &str) = ("DeepSeek V4 Flash", "deepseek-v4-flash");
const PRO: (&str, &str) = ("DeepSeek V4 Pro", "deepseek-v4-pro");
const DARK: &str = "settings/theme-option#2";

// ── the way to the engine ───────────────────────────────────────────────────────────────────

/// The entry of the engine with a door in front of its port. The host reaches the engine through it, on the
/// port it chose. The door writes one line for each request: what was asked and the id in its body.
///
/// While the file `away` is there the network is broken for whoever follows the engine: the answer to a prompt
/// and every event stream end the moment the engine answers that prompt, and no new stream gets through.
const DOOR: &str = r#"
import { appendFileSync, existsSync } from "node:fs"
import { connect, createServer } from "node:net"

const free = await new Promise((resolve) => {
  const probe = createServer().listen(0, "127.0.0.1", () => {
    const { port } = probe.address()
    probe.close(() => resolve(port))
  })
})
const say = (line) => appendFileSync(log, `${JSON.stringify(line)}\n`)
const streams = new Set()

function pass(caller) {
  let asked = Buffer.alloc(0)
  caller.on("error", () => caller.destroy())
  caller.on("data", function read(part) {
    asked = Buffer.concat([asked, part])
    const head = asked.indexOf("\r\n\r\n")
    if (head < 0) return
    const text = asked.subarray(0, head).toString()
    const length = Number(/^content-length: *(\d+)/im.exec(text)?.[1] ?? 0)
    if (asked.length < head + 4 + length) return
    caller.off("data", read)
    const line = text.split(" HTTP/")[0]
    const prompt = /^POST .*\/prompt$/.test(line)
    const follows = /^GET \/api\/event\b/.test(line)
    if (follows && existsSync(away)) {
      say({ line, broken: true })
      return caller.destroy()
    }
    say({ line, id: prompt ? JSON.parse(asked.subarray(head + 4)).id : undefined })
    const engine = connect(free, "127.0.0.1", () => engine.write(asked))
    if (follows) streams.add(caller)
    const end = () => (streams.delete(caller), caller.destroy(), engine.destroy())
    caller.on("close", end)
    engine.on("error", end).on("close", () => (streams.delete(caller), caller.end()))
    engine.once("data", (first) => {
      if (prompt && existsSync(away)) {
        say({ line, lost: first.toString().split("\r\n")[0] })
        for (const stream of streams) stream.destroy()
        return end()
      }
      caller.write(first)
      engine.pipe(caller)
    })
  })
}

const host = process.parentPort
const on = host.on.bind(host)
let door
host.on = (name, heard) =>
  on(name, (event) => {
    if (event.data?.type !== "start") return heard(event)
    door ??= createServer(pass).listen(event.data.port, event.data.hostname)
    heard({ ...event, data: { ...event.data, port: free } })
  })
await import(engine)
"#;

/// What the engine was asked, as its door wrote it down.
struct Door {
    log: PathBuf,
    away: PathBuf,
}

impl Door {
    fn lines(&self) -> Vec<Value> {
        let text = std::fs::read_to_string(&self.log).unwrap_or_default();
        text.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
    }

    /// The ids of the prompts the engine was handed, in order, each as often as it was handed over.
    fn prompts(&self) -> Vec<String> {
        self.lines().iter().filter_map(|line| line["id"].as_str().map(str::to_owned)).collect()
    }

    fn count(&self, asked: &str) -> usize {
        self.lines().iter().filter(|line| line["line"] == asked).count()
    }

    fn breaks(&self) {
        write(&self.away, b"");
    }

    fn mends(&self) {
        std::fs::remove_file(&self.away).unwrap();
    }
}

// ── the starts of the application ───────────────────────────────────────────────────────────

/// What every start of the application finds on this computer.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Shared {
    /// Holds everything below, the user's home and the files of the engine.
    folder: PathBuf,
    platform: String,
    gateway: u16,
    /// Where the gateway is told what the model answers.
    script: String,
    /// What the start before said last.
    left: Value,
}

impl Shared {
    fn door(&self) -> Door {
        Door { log: self.folder.join("asked-of-the-engine"), away: self.folder.join("away") }
    }

    /// The engine of this repository behind its door.
    fn engine(&self) -> EngineInstall {
        let (engine, source) = engine_of(&self.folder);
        assert_eq!(source, "repository", "these scenes are about the engine of the sources");
        let Door { log, away } = self.door();
        let entry = self.folder.join("app/door.ts");
        let names = json!([engine.entry, log, away]);
        write(&entry, format!("const [engine, log, away] = {names}\n{DOOR}").as_bytes());
        EngineInstall { entry, ..engine }
    }

    /// The computer as the application finds it on its start number `phase`, the first being 1.
    fn machine(&self, phase: u32) -> Machine {
        let at = |name: &str| TempRoot::borrowed(self.folder.join(name), BuildChannel::Dev);
        let platform = Platform { url: self.platform.clone(), state: Arc::default() };
        let keys = CountingKeys::kept_in(self.folder.join("key-store"));
        let world = World::among(at("data"), at("project"), keys, platform, ToUpstream::start());
        // An hour lies between two starts.
        world.clock.advance_millis((phase - 1) * 3_600_000);
        let clock = world.clock.clone();
        let gateway = Gateway::of(self.gateway, self.script.clone());
        let mut machine = Machine::behind(gateway, world, &self.folder, clock, u64::from(phase) - 1);
        machine.install = self.engine();
        machine
    }
}

/// The world around the `starts` of the application in the scene `name`, or the start this process is.
fn scene(name: &str, starts: &[fn(Run, &Shared)]) {
    if let Some(phase) = std::env::var_os(PHASE) {
        let phase: u32 = phase.to_str().unwrap().parse().unwrap();
        let shared: Shared = serde_json::from_str(&std::env::var(SHARED).unwrap()).unwrap();
        let machine = shared.machine(phase);
        return starts[usize::try_from(phase).unwrap() - 1](Run::start(&machine), &shared);
    }
    let root = TempRoot::new("scene", BuildChannel::Dev);
    for part in ["data", "project", "home"] {
        std::fs::create_dir_all(root.path.join(part)).unwrap();
    }
    let folder = root.path.canonicalize().unwrap();
    write(&folder.join("project/notes.txt"), b"friday\n");
    let platform = Platform::start();
    let gateway = Gateway::start(&platform);
    let mut shared = Shared {
        platform: platform.url.clone(),
        gateway: gateway.port(),
        script: gateway.lend(),
        left: Value::Null,
        folder,
    };
    let engine = shared.engine();
    let mut processes = vec![std::process::id()];
    for phase in 1..=starts.len() {
        let mut program = Command::new(std::env::current_exe().unwrap());
        program
            .args([name, "--exact", "--nocapture", "--test-threads=1"])
            .env(PHASE, phase.to_string())
            .env(SHARED, serde_json::to_string(&shared).unwrap())
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
        // Nothing of the user this test runs for is within reach of what the application starts.
        for own in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "OPENCODE_TEST_HOME"] {
            program.env(own, shared.folder.join("home").join(own));
        }
        let mut child = program.spawn().unwrap();
        shared.left = Value::Null;
        for line in BufReader::new(child.stdout.take().unwrap()).lines() {
            let line = line.unwrap();
            println!("  start {phase}: {line}");
            if let Some((_, left)) = line.split_once(LEFT) {
                shared.left = serde_json::from_str(left).unwrap();
            }
        }
        assert!(child.wait().unwrap().success(), "start {phase}");
        assert!(!shared.left.is_null() && !is_running(child.id()), "start {phase} came to its end");
        assert_eq!(processes_of(&engine), Vec::<String>::new(), "after start {phase}");
        assert!(!processes.contains(&child.id()));
        processes.push(child.id());
    }
}

fn is_running(process: u32) -> bool {
    Command::new("/bin/kill").args(["-0", &process.to_string()]).output().unwrap().status.success()
}

/// One start of the application, with the window the user works in.
struct Run<'a> {
    machine: &'a Machine,
    host: DesktopHost,
    rt: Runtime<WindowShell>,
}

/// A window on the chat, on a computer that is light.
fn window(host: &DesktopHost) -> Runtime<WindowShell> {
    host.open_window(Surface::Conversation).headless(VIEWPORT, Env::new(false, 2.0))
}

/// The look a window has, which has to be the one it is drawn in: dark on light, or the other way round.
fn looks(rt: &Runtime<WindowShell>) -> ColorMode {
    let ground = element(rt, "app/frame").and_then(|frame| frame.effective_fill).expect("the window has a ground");
    let ink = rt.elements().into_iter().find(|info| info.text.is_some()).and_then(|info| info.text_color).unwrap();
    let [ground, ink] = [ground, ink].map(|color| (color.r + color.g + color.b) / 3.0);
    let drawn = if ink < ground { ColorMode::Light } else { ColorMode::Dark };
    assert!((ink - ground).abs() > 0.3 && (ground > 0.5) == (drawn == ColorMode::Light), "{ink} on {ground}");
    assert_eq!(host_of(rt).presented(id_of(rt)).unwrap().theme.mode, drawn);
    drawn
}

/// The engine ended the turn of the chat in the window, as far as the window knows, and nothing is under way.
fn is_idle(rt: &Runtime<WindowShell>) -> bool {
    let host = host_of(rt);
    let session = host.chat(id_of(rt)).and_then(|chat| chat.session);
    let snapshot = host.session_snapshot();
    let status = session.and_then(|session| Some(snapshot.timeline(&session)?.status().clone()));
    status == Some(ExecutionStatus::Idle) && host.pending_background_jobs() == 0
}

/// The texts of the chat a window shows, from the first to the last.
fn rows(rt: &Runtime<WindowShell>) -> Vec<String> {
    let rows = drawn(rt).into_iter();
    rows.filter(|(key, _)| key.starts_with("conversation/item-") && key.ends_with(":body")).map(|row| row.1).collect()
}

impl<'a> Run<'a> {
    /// The application was started and has a window. Nothing is drawn yet.
    fn start(machine: &'a Machine) -> Self {
        let (host, _) = machine.start();
        let rt = window(&host);
        Self { machine, host, rt }
    }

    fn wait(&mut self, what: &str, done: impl Fn(&Runtime<WindowShell>) -> bool) {
        until_within(&mut self.rt, ENGINE_PATIENCE, what, done);
    }

    fn session(&self) -> SessionId {
        self.host.chat(id_of(&self.rt)).unwrap().session.expect("the chat has its session")
    }

    /// Types `text` and presses send. A window that does not know yet which models there are says so and keeps
    /// the text: it is pressed again when they are known.
    fn send(&mut self, text: &str) {
        fill(&mut self.rt, COMPOSER, text);
        press_only(&mut self.rt, "conversation/send");
        let block = |rt: &Runtime<WindowShell>| host_of(rt).window_models(id_of(rt)).send_block;
        if let Some(reason) = block(&self.rt) {
            assert_eq!(reason, SendBlockReason::Preflight(PreflightBlockReason::NotReady));
            assert_eq!(value(&self.rt, COMPOSER), text);
            println!("the first press of this start sent nothing: {reason:?}");
            self.wait("the models an engine has", |rt| block(rt).is_none());
            press_only(&mut self.rt, "conversation/send");
        }
    }

    /// Sends `text` and waits for the answer `reply` and the end of its turn. The one request the model server
    /// got for it names the chat of this window and a model, which comes back.
    fn say(&mut self, text: &str, reply: &str) -> String {
        let before = self.machine.gateway.turns().len();
        self.machine.gateway.says_next(reply);
        self.send(text);
        self.wait(reply, |rt| shows(rt, reply) && is_idle(rt));
        let turns = self.machine.gateway.turns();
        let [turn] = &turns[before..] else { panic!("{} requests for {text}", turns.len() - before) };
        assert_eq!(turn.session.as_deref(), Some(self.session().as_str()));
        assert_eq!(turn.texts("user").last().map(String::as_str), Some(text));
        turn.body["model"].as_str().unwrap().to_owned()
    }

    /// The first frame was drawn. What the disk holds is restored behind it.
    fn restores(&mut self) {
        let host = self.host.clone();
        self.wait("the restore", |_| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
    }

    /// What a user does before the first prompt: signs in, picks Flash and opens a folder.
    fn begins(&mut self) {
        self.rt.frame(0.0);
        self.restores();
        go(&mut self.rt, Surface::Account);
        sign_in(&self.machine.world, &mut self.rt, "account/sign-in", "acct_scenes");
        go(&mut self.rt, Surface::Models);
        press(&mut self.rt, "models/picker");
        self.wait("the models", |rt| offers(rt, "models/picker-option-platform", FLASH.0).is_some());
        choose(&mut self.rt, "models/picker-option-platform", FLASH.0);
        go(&mut self.rt, Surface::Workspace);
        fill(&mut self.rt, "workspace/folder-input", self.machine.world.directory().as_str());
        press(&mut self.rt, "workspace/choose");
        self.wait("the folder", |rt| offers(rt, "workspace/file", "notes.txt").is_some());
        go(&mut self.rt, Surface::Conversation);
    }

    /// Saves `name` as the model of new chats on the settings page.
    fn saves_model(&mut self, name: &str) {
        go(&mut self.rt, Surface::Settings);
        press(&mut self.rt, "settings/tab-models");
        choose(&mut self.rt, "settings/new-chat-option", name);
    }

    /// Opens `session` from the list of the past chats, where it is number `at` from the latest one.
    fn reopens(&mut self, at: usize, session: &Value, last: &str) {
        press(&mut self.rt, CHATS_BUTTON);
        self.wait("the past chats", |rt| entries(rt, CHATS).len() > at);
        press_only(&mut self.rt, &action_list_key(CHATS, at, "open"));
        assert_eq!(json!(self.session()), *session);
        self.wait("its history", |rt| shows(rt, last) && is_idle(rt));
    }

    /// The end of the application is the end of its engine. `left` is what the next start is told.
    fn ends(self, left: &Value) {
        let diagnostics = self.host.runtime_diagnostics();
        assert_eq!((diagnostics.frame().sync_network(), diagnostics.frame().blocking_io()), (0, 0));
        let report = self.host.shutdown(END);
        assert_eq!((report.stopped, report.owned_children_remaining, report.unconfirmed_work), (1, 0, 0), "{report:?}");
        assert_eq!(self.machine.engine_processes(), Vec::<String>::new());
        self.machine.world.nothing_left_this_computer();
        println!("{LEFT}{left}");
    }
}

// ── A. what is saved is what is used ────────────────────────────────────────────────────────

fn settings_are_saved_and_used(mut run: Run, _: &Shared) {
    run.begins();
    assert_eq!(run.say("on the one I picked", "answer one"), FLASH.1);
    let first = run.session();
    assert_eq!(looks(&run.rt), ColorMode::Light);

    run.saves_model(PRO.0);
    press(&mut run.rt, "settings/tab-appearance");
    press(&mut run.rt, DARK);
    assert_eq!(looks(&run.rt), ColorMode::Dark);
    let settings = run.machine.world.root.compose().layout.path(LayoutKey::Settings).to_path_buf();
    let saved: Value = serde_json::from_slice(&std::fs::read(settings).unwrap()).unwrap();
    assert!(saved["ui"]["models"]["newChat"].as_str().unwrap().ends_with(PRO.1), "{saved}");
    assert_eq!(saved["ui"]["appearance"]["colorScheme"], "dark");

    go(&mut run.rt, Surface::Conversation);
    press(&mut run.rt, NEW_CHAT);
    assert_eq!(run.say("on the saved one", "answer two"), PRO.1);
    let second = run.session();
    assert_ne!(first, second);
    run.ends(&json!({ "first": first, "second": second }));
}

fn settings_are_there_again(mut run: Run, shared: &Shared) {
    let (first, second) = (&shared.left["first"], &shared.left["second"]);
    // The very first frame, before anything else is read, has the look.
    run.rt.frame(0.0);
    assert_eq!(looks(&run.rt), ColorMode::Dark);
    run.restores();
    assert_eq!(looks(&run.rt), ColorMode::Dark);

    assert_eq!(run.say("on the saved one again", "answer three"), PRO.1);
    let third = json!(run.session());
    assert!(third != *first && third != *second);
    // Each past chat goes on with the model it has, whichever is saved for new ones.
    run.reopens(2, first, "answer one");
    assert_eq!(run.say("in the first one", "answer four"), FLASH.1);
    run.saves_model(FLASH.0);
    go(&mut run.rt, Surface::Conversation);
    run.reopens(2, second, "answer two");
    assert_eq!(run.say("in the second one", "answer five"), PRO.1);

    let turns = run.machine.gateway.turns();
    let models: Vec<_> = turns.iter().map(|turn| turn.body["model"].as_str().unwrap()).collect();
    assert_eq!(models, [FLASH.1, PRO.1, PRO.1, FLASH.1, PRO.1]);
    assert_eq!(shared.door().prompts().len(), models.len(), "each prompt went to the engine once");
    run.ends(&json!({ "models": models }));
}

#[test]
fn a_model_and_a_look_saved_in_the_settings_are_used_at_once_and_by_the_next_process() {
    scene(
        "a_model_and_a_look_saved_in_the_settings_are_used_at_once_and_by_the_next_process",
        &[settings_are_saved_and_used, settings_are_there_again],
    );
}

// ── B. what nobody confirmed is looked up ───────────────────────────────────────────────────

/// The prompts of the engine's own record with how their turns ended, in the order it wrote them down.
fn record(machine: &Machine) -> Vec<String> {
    let statement = "select case type when 'user' then id else json_extract(data, '$.outcome') end \
                     from session_message where type in ('user', 'idle') order by seq";
    let database = machine.world.root.compose().engine_storage.database;
    let asked = Command::new("/usr/bin/sqlite3").args(["-cmd", ".timeout 5000"]).arg(database).arg(statement).output();
    let asked = asked.unwrap();
    assert!(asked.status.success(), "{}", String::from_utf8_lossy(&asked.stderr));
    String::from_utf8(asked.stdout).unwrap().lines().map(str::to_owned).collect()
}

const STORY: [&str; 4] = ["tell a long story", "once upon", "and the end of it", "they lived happily"];

fn one_turn_is_stopped_and_one_is_cut_off(mut run: Run, shared: &Shared) {
    let door = shared.door();
    let gateway = &run.machine.gateway;
    run.begins();
    let mut other = opened(window(&run.host));
    fill(&mut other, COMPOSER, "not sent");

    let held = gateway.holds_next();
    run.send(STORY[0]);
    held.say(STORY[1]);
    run.wait("the first piece", |rt| shows(rt, STORY[1]));
    press_only(&mut run.rt, "conversation/stop");
    run.wait("the stop", |rt| node(rt, "conversation/stop").is_none() && is_idle(rt));
    run.wait("the end of the request to the model", |_| held.hung_up());
    assert_eq!(rows(&run.rt), STORY[..2], "what was said stays");
    let session = run.session();
    let of_chat = |method: &str, rest: &str| format!("{method} /api/session/{}/{rest}", session.as_str());
    assert_eq!((door.prompts().len(), door.count(&of_chat("POST", "interrupt")), gateway.turns().len()), (1, 1, 1));

    // The engine takes the prompt and says so, and the network breaks: neither that word nor any event arrives.
    let held = gateway.holds_next();
    door.breaks();
    run.send(STORY[2]);
    let history = of_chat("GET", "message?limit=200&order=desc");
    run.wait("the lookup", |rt| {
        value(rt, COMPOSER).is_empty() && host_of(rt).pending_background_jobs() == 0 && door.count(&history) > 0
    });
    let lines = door.lines();
    let lost = lines.iter().position(|line| line["lost"] == "HTTP/1.1 200 OK").expect("the engine has taken it");
    let sent = door.prompts();
    assert_eq!(sent.len(), 2, "nothing is sent again: {sent:?}");
    // The first thing the engine is asked about the chat after that is whether it has that very id.
    let mut after = lines[lost + 1..].iter().filter_map(|line| line["line"].as_str());
    let first = after.find(|line| line.contains(session.as_str())).unwrap();
    assert_eq!(first, of_chat("GET", &format!("message/{}", sent[1])));
    assert!(element(&run.rt, "conversation/reconcile").is_none(), "nothing is left to be looked up");

    // The turn ends while nobody hears of it. The window does not say that it did.
    held.say("they lived");
    held.say(" happily");
    held.end();
    let machine = run.machine;
    run.wait("the end of the turn in the engine", |_| record(machine).len() == 4);
    run.wait("another try to follow the engine", |_| door.count("GET /api/event") > 1);
    assert!(!shows(&run.rt, STORY[3]) && !is_idle(&run.rt), "{:?}", rows(&run.rt));

    door.mends();
    run.wait("the true end", |rt| shows(rt, STORY[3]) && is_idle(rt));
    assert_eq!(rows(&run.rt), STORY);
    assert!(node(&run.rt, "conversation/stop").is_none() && element(&run.rt, "conversation/reconcile").is_none());
    refresh(&mut other);
    assert_eq!((value(&other, COMPOSER), rows(&other)), (String::from("not sent"), Vec::new()));

    // Every prompt is there once: at the door of the engine, in its record and at the model.
    let prompts = door.prompts();
    let [stopped, cut] = prompts.as_slice() else { panic!("{prompts:?}") };
    assert_eq!(record(machine), [stopped, "interrupted", cut, "succeeded"]);
    let turns = machine.gateway.turns();
    let asked: Vec<_> = turns.iter().map(|turn| turn.texts("user").pop().unwrap()).collect();
    assert_eq!(asked, [STORY[0], STORY[2]]);
    drop(other);
    run.ends(
        &json!({ "session": session, "prompts": prompts, "record": record(machine), "calls": machine.gateway.calls() }),
    );
}

fn the_chat_is_reopened(mut run: Run, shared: &Shared) {
    run.rt.frame(0.0);
    run.restores();
    run.reopens(0, &shared.left["session"], STORY[3]);
    assert_eq!(rows(&run.rt), STORY);
    assert_eq!(json!(shared.door().prompts()), shared.left["prompts"], "reading it sends nothing");
    assert_eq!(json!(record(run.machine)), shared.left["record"]);
    assert_eq!(json!(run.machine.gateway.calls()), shared.left["calls"]);
    let rows = rows(&run.rt);
    run.ends(&json!({ "rows": rows }));
}

#[test]
fn a_prompt_cut_off_from_its_window_is_looked_up_by_its_id_and_ends_there_as_the_engine_has_it() {
    scene(
        "a_prompt_cut_off_from_its_window_is_looked_up_by_its_id_and_ends_there_as_the_engine_has_it",
        &[one_turn_is_stopped_and_one_is_cut_off, the_chat_is_reopened],
    );
}
