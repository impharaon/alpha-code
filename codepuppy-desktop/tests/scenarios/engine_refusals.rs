//! Scenario (AC-12): what the desktop makes of the engine of this repository when that says no. Every answer here is the
//! engine's own, over HTTP. A request of a shape the contract does not have is refused for good: what the user wrote or
//! pressed is there again, nothing of it is half done, and the same press works once the shape is right. An answer that
//! names its reason decides as well. One that only says that something went wrong decides nothing: what was sent is
//! looked up, and never sent again.
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/asking.rs"]
mod asking;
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

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use asking::*;
use candidate::{ENGINE_PATIENCE, Machine};
use codepuppy_contracts::layout::LayoutKey;
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_desktop::WindowShell;
use codepuppy_desktop::bindings::status::WINDOW_ERROR_KEY;
use codepuppy_ui::Message;
use codepuppy_ui::host::{Key, Mods, Runtime};
use entrypoints::*;
use feature_conversation::{COMPOSER, RECONCILING, REJECTED, SEND};
use packages::repo;
use serde_json::{Value, json};
use support::*;

/// What the engine of this repository runs before anything of its own. The next request that is like the one the file
/// `plan` names waits until another program has done what the plan says. Then it goes to the engine, over HTTP and with
/// what the plan changes about its body, and what the engine says to that is what comes back. The file `heard` has a line
/// for every request the engine answered.
const BETWEEN: &str = r#"
import { appendFileSync, existsSync, readFileSync, unlinkSync } from "node:fs"
import { request as asks, Server } from "node:http"

const PASSED = "x-was-between"
const emit = Server.prototype.emit
Server.prototype.emit = function (event, ...rest) {
  if (event !== "request" || rest[0].headers[PASSED]) return emit.call(this, event, ...rest)
  const [request, answer] = rest
  const line = `${request.method} ${request.url}`
  const notes = (status, body, of = line) => appendFileSync(heard, JSON.stringify({ line: of, status, body }) + "\n")
  const next = existsSync(plan) && JSON.parse(readFileSync(plan, "utf8"))
  if (!next || request.method !== next.method || !request.url.split("?")[0].endsWith(next.route)) {
    answer.on("finish", () => notes(answer.statusCode))
    return emit.call(this, event, ...rest)
  }
  unlinkSync(plan)
  const sends = (method, path, body) =>
    new Promise((resolve, reject) => {
      const bytes = Buffer.from(JSON.stringify(body))
      const { "content-length": _, "transfer-encoding": __, ...headers } = request.headers
      const to = { method, path, headers: { ...headers, [PASSED]: "1", "content-length": bytes.length } }
      asks(`http://${request.headers.host}`, to, (said) => {
        const parts = []
        said.on("data", (part) => parts.push(part)).on("error", reject)
        said.on("end", () => resolve({ status: said.statusCode, headers: said.headers, body: Buffer.concat(parts) }))
      }).on("error", reject).end(bytes)
    })
  const parts = []
  request.on("data", (part) => parts.push(part)).on("end", async () => {
    const body = JSON.parse(Buffer.concat(parts).toString())
    const session = request.url.split("/")[3]
    const named = (text) => text.replaceAll("$path", request.url).replaceAll("$session", session).replaceAll("$id", body.id)
    for (const { method, path, body: other } of next.before ?? []) {
      const { status } = await sends(method, named(path), JSON.parse(named(JSON.stringify(other))))
      notes(status, "of another program", `${method} ${named(path)}`)
    }
    if (next.at) {
      const last = next.at.split("/").slice(1)
      const member = last.pop()
      const within = last.reduce((within, name) => within[name], body)
      if ("set" in next) within[member] = next.set
      else delete within[member]
    }
    const said = await sends(request.method, request.url, body)
    notes(said.status, JSON.parse(said.body.toString() || "null"))
    answer.writeHead(said.status, said.headers).end(said.body)
  })
}
"#;

/// The way between the application and its engine.
struct Between {
    plan: PathBuf,
    heard: PathBuf,
}

/// An answer of the engine.
#[derive(Debug)]
struct Said {
    line: String,
    status: u64,
    /// Of a request that was not as the application sent it.
    body: Value,
}

impl Between {
    /// Of every engine `machine` starts from now on.
    fn of(machine: &Machine) -> Self {
        let entry = &machine.install.entry;
        let [plan, heard, program] = ["plan.json", "heard.jsonl", "between.ts"].map(|name| entry.with_file_name(name));
        write(&program, format!("{BETWEEN}\nconst [plan, heard] = {}\n", json!([plan, heard])).as_bytes());
        let engine = std::fs::read_to_string(entry).unwrap();
        write(entry, format!("import {}\n{engine}", json!(program)).as_bytes());
        Self { plan, heard }
    }

    /// The next `POST` to a route that ends with `route` is as `fault` has it.
    fn breaks(&self, route: &str, fault: &Fault) {
        let mut plan = json!({ "method": "POST", "route": route, "at": fault.at });
        if let Some(value) = &fault.set {
            plan["set"] = value.clone();
        }
        write(&self.plan, plan.to_string().as_bytes());
    }

    /// Right before the next `POST` to a route that ends with `route` another program has the engine do `before`: a
    /// method, a route and a body each, where `$path`, `$session` and `$id` are those of that request.
    fn is_late(&self, route: &str, before: &[(&str, &str, Value)]) {
        let before = before.iter().map(|(method, path, body)| json!({ "method": method, "path": path, "body": body }));
        let plan = json!({ "method": "POST", "route": route, "before": before.collect::<Vec<_>>() });
        write(&self.plan, plan.to_string().as_bytes());
    }

    fn heard(&self) -> Vec<Said> {
        let read = std::fs::read_to_string(&self.heard).unwrap_or_default();
        let said = |line: &str| {
            let said: Value = serde_json::from_str(line).unwrap();
            let line = said["line"].as_str().unwrap().to_owned();
            Said { line, status: said["status"].as_u64().unwrap(), body: said["body"].clone() }
        };
        read.lines().map(said).collect()
    }

    /// How many requests to a route that ends with `route` the engine answered after the first `before`.
    fn sent(&self, before: usize, route: &str) -> usize {
        let heard = self.heard();
        heard[before..].iter().filter(|said| said.line.starts_with("POST ") && said.line.ends_with(route)).count()
    }

    /// How often the engine was asked for the message `id` after that.
    fn looks(&self, before: usize, id: &str) -> usize {
        let of_it = format!("/message/{id}");
        self.heard()[before..]
            .iter()
            .filter(|said| said.line.starts_with("GET ") && said.line.ends_with(&of_it))
            .count()
    }

    /// The first message the engine was asked for by its id once it had refused something.
    fn looked_for(&self, before: usize) -> Option<String> {
        let heard = self.heard().split_off(before);
        let refused = heard.iter().position(|said| !said.body.is_null() && said.status >= 400)?;
        let id = |said: &Said| said.line.strip_prefix("GET ")?.split_once("/message/").map(|(_, id)| id.to_owned());
        heard[refused..].iter().find_map(id)
    }

    /// Whether it refused the request the plan was about.
    fn refused(&self, before: usize) -> bool {
        self.heard()[before..].iter().any(|said| !said.body.is_null() && said.status >= 400)
    }

    /// What the engine said to the one request that was not as it was sent, which has to be behind us.
    fn refusal(&self) -> (u64, Value) {
        assert!(!self.plan.exists(), "the application did not ask");
        let of_it = self.heard().into_iter().rfind(|said| !said.body.is_null()).expect("the engine said nothing to it");
        (of_it.status, of_it.body)
    }
}

// ── shapes the contract does not have ───────────────────────────────────────────────────────

/// What is wrong with a body: the member `at` has the value `set`, or is not there.
#[derive(Clone, Debug)]
struct Fault {
    at: String,
    set: Option<Value>,
}

impl Fault {
    fn missing(at: &str) -> Self {
        Self { at: at.to_owned(), set: None }
    }

    fn is(at: &str, value: Value) -> Self {
        Self { at: at.to_owned(), set: Some(value) }
    }
}

fn contract(path: &str) -> Value {
    serde_json::from_slice(&std::fs::read(repo().join(path)).unwrap()).unwrap()
}

/// A name none of `known` is.
fn unknown_beside<'a>(known: impl IntoIterator<Item = &'a str>) -> Value {
    let known: Vec<&str> = known.into_iter().collect();
    let name = format!("{}-of-another-version", known.first().unwrap());
    assert!(!known.contains(&name.as_str()));
    json!(name)
}

/// A body of `POST route` with its `closed` member at a value the contract does not have, one without the member that has
/// to be there, and one with that of another type. What the contract says of them is read from the description of the
/// routes that is generated from the engine's own definitions (`packages/protocol/script/generate-openapi.ts`).
fn faults_of(route: &str, closed: &str) -> [Fault; 3] {
    let description = contract("packages/protocol/openapi.json");
    let resolved = |schema: &Value| -> Value {
        let named = schema["$ref"].as_str().map(|name| name.replace('#', ""));
        named.map_or_else(|| schema.clone(), |name| description.pointer(&name).unwrap().clone())
    };
    let body = &description["paths"][route]["post"]["requestBody"]["content"]["application/json"]["schema"];
    let body = resolved(body);
    let [needed] = &body["required"].as_array().unwrap()[..] else { panic!("one member has to be there: {body}") };
    let needed = needed.as_str().unwrap();
    let of = |member: &str| -> Vec<Value> {
        let schema = resolved(&body["properties"][member]);
        schema["anyOf"].as_array().map_or_else(|| vec![schema.clone()], |either| either.iter().map(resolved).collect())
    };
    let values: Vec<Value> = of(closed).iter().filter_map(|one| one["enum"].as_array().cloned()).flatten().collect();
    assert!(of(needed).iter().all(|one| one["type"] == "string"), "{body}");
    [
        Fault::is(&format!("/{closed}"), unknown_beside(values.iter().filter_map(Value::as_str))),
        Fault::missing(&format!("/{needed}")),
        Fault::is(&format!("/{needed}"), json!(1)),
    ]
}

/// The same of a rule of the tools. It travels in a call the description says nothing about; what one looks like is in
/// the sample both sides of that are held to.
fn faults_of_a_rule() -> [Fault; 3] {
    let sample = contract("codepuppy-desktop/crates/codepuppy-permissions/testdata/tool-policy.json");
    let rules = sample["rules"].as_array().unwrap();
    let levels = rules.iter().map(|rule| rule["selector"]["level"].as_str().unwrap());
    let level = unknown_beside(levels);
    let of_projects =
        sample["cases"].as_array().unwrap().iter().filter_map(|case| case["project"].as_array()).flatten();
    assert!(of_projects.clone().count() > 0 && of_projects.clone().all(|rule| rule["state"].is_string()));
    [
        Fault::is("/input/record/selector/level", level),
        Fault::missing("/input/record/state"),
        Fault::is("/input/record/state", json!(1)),
    ]
}

const NOT_SENT: &str = "This message wasn’t sent. Your draft is kept; edit it or send it again.";
const NOT_ANSWERED: &str = "The engine didn’t accept your answer. Answer again.";
const ANSWERED_BEFORE: &str = "This request was already answered or withdrawn.";
const RECONCILE: &str = "conversation/reconcile";

/// The composer has `text` again and says that it was not sent. Nobody is looking for it.
fn is_back(rt: &Runtime<WindowShell>, text: &str) -> bool {
    value(rt, COMPOSER) == text && node(rt, REJECTED).is_some() && node(rt, RECONCILING).is_none()
}

/// The page says how it ended: that it was not sent, or that nobody knows.
fn is_told(rt: &Runtime<WindowShell>) -> bool {
    node(rt, REJECTED).is_some() || node(rt, RECONCILING).is_some()
}

/// AC-12 (`bad-input`): a prompt, the answer to a card and a rule of the tools reach the engine with a value it does not
/// know where the kind is said, without a member that has to be there, and with one of another type. It refuses each. The
/// user has the message, the card and the switch as before and reads that it did not work; the engine has nothing of it,
/// no model was asked and no command ran. The next press of the same goes through.
#[test]
fn a_request_of_a_shape_the_contract_does_not_have_is_refused_for_good_and_the_next_one_works() {
    const SHELL: &str = "tool:builtin::shell";
    let machine = machine("refused-shapes");
    let between = Between::of(&machine);
    let mut run = Run::start(&machine);
    run.says("hello", "hello yourself");

    for (at, fault) in faults_of("/api/session/{sessionID}/prompt", "delivery").iter().enumerate() {
        let text = format!("the plan {at}");
        let (before, asked) = (between.heard().len(), machine.gateway.calls());
        between.breaks("/prompt", fault);
        fill(&mut run.chat, COMPOSER, &text);
        press(&mut run.chat, SEND);
        until_within(&mut run.chat, ENGINE_PATIENCE, "the refusal", |rt| is_back(rt, &text) || shows(rt, &text));
        let (status, body) = between.refusal();
        assert_eq!((status, body["_tag"].as_str()), (400, Some("InvalidRequestError")), "{fault:?}: {body}");
        assert!(is_back(&run.chat, &text) && !shows(&run.chat, &text), "{fault:?}");
        assert_eq!((between.sent(before, "/prompt"), machine.gateway.calls()), (1, asked), "{fault:?}");
        assert_eq!(reads(&run.chat, REJECTED).as_deref(), Some(NOT_SENT), "{fault:?}");

        machine.gateway.says_next(&format!("answered {at}"));
        press(&mut run.chat, SEND);
        until_within(&mut run.chat, ENGINE_PATIENCE, "the answer", |rt| shows(rt, &format!("answered {at}")));
        assert_eq!(rows(&run.chat).iter().filter(|row| **row == text).count(), 1);
    }

    choose_tier(&mut run.chat, PermissionTier::Ask);
    let there = |file: &str| Path::new(machine.world.directory().as_str()).join(file).exists();
    let reply = "/api/session/{sessionID}/permission/{requestID}/reply";
    for (at, fault) in faults_of(reply, "decision").iter().enumerate() {
        let (name, file) = (format!("reply {at}"), format!("reply-{at}.txt"));
        let command = format!("echo written > {file}");
        assert_eq!(run.is_asked(&name, &command), command);
        between.breaks("/reply", fault);
        press(&mut run.chat, &card("allow-once"));
        until_within(&mut run.chat, ENGINE_PATIENCE, "the refusal", |_| !between.plan.exists());
        until(&mut run.chat, "the card", |rt| asks_for(rt).is_some());
        let (status, body) = between.refusal();
        assert_eq!((status, body["_tag"].as_str()), (400, Some("InvalidRequestError")), "{fault:?}: {body}");
        assert_eq!((asks_for(&run.chat), there(&file)), (Some(command), false), "{fault:?}");
        until(&mut run.chat, "what it says", |rt| label_of(rt, WINDOW_ERROR_KEY).as_deref() == Some(NOT_ANSWERED));

        run.allows(&name, "allow-once");
        assert!(there(&file), "{fault:?}");
    }

    for (at, fault) in faults_of_a_rule().iter().enumerate() {
        let before = chosen(&machine);
        let was = shown(&run.tools, SHELL);
        let (words, now) =
            [("Ask", Message::SettingsToolsStateAsk), ("Disable", Message::SettingsToolsStateDisabled)][at % 2];
        let key = control(&run.tools, SHELL).0;
        between.breaks("/setRecord", fault);
        pick(&mut run.tools, &key, words);
        until_within(&mut run.tools, ENGINE_PATIENCE, "the refusal", |rt| shown(rt, SHELL).2);
        let (status, body) = between.refusal();
        assert_eq!((status, body["type"].as_str()), (400, Some("invalid-record")), "{fault:?}: {body}");
        assert_eq!((shown(&run.tools, SHELL).0, chosen(&machine)), (was.0, before), "{fault:?}");
        assert_eq!(row(&run.tools, SHELL).unwrap().error, Some(Message::SettingsToolsNotSaved.into()));

        press(&mut run.tools, &format!("settings/tool-row:{SHELL}:retry"));
        until_within(&mut run.tools, ENGINE_PATIENCE, "the rule", |rt| shown(rt, SHELL) == is(now));
        assert_eq!(chosen(&machine).len(), 1);
    }
    run.quits();
}

// ── answers of the engine ───────────────────────────────────────────────────────────────────

/// Another program that writes into the storage of the engine and does not come to an end.
struct Writer(Child);

impl Writer {
    fn begin(database: &Path) -> Self {
        let mut program = Command::new("/usr/bin/sqlite3")
            .arg(database)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        program.stdin.as_mut().unwrap().write_all(b".timeout 20000\nbegin immediate;\nselect 'writes';\n").unwrap();
        let mut said = String::new();
        BufReader::new(program.stdout.as_mut().unwrap()).read_line(&mut said).unwrap();
        assert_eq!(said, "writes\n");
        Self(program)
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

/// AC-12 (`error-mapping`): the engine says no in its own words. A command it cannot run (500, `CommandExecutionError`),
/// a message whose id another chat has (409), a card somebody answered (404) and a chat that was deleted (404) are
/// refusals: nobody looks for what was sent, and the user goes on at once. While another program writes into its storage
/// it only knows that something failed (500, `UnknownError`): that message is looked for by its id, however often, and
/// goes out again when the user says so, as the same message.
#[test]
fn an_answer_of_the_engine_that_names_its_reason_decides_and_any_other_is_looked_up() {
    let machine = machine("refused-answers");
    let folder = machine.world.directory().as_str().to_owned();
    let commands = machine.world.root.compose().layout.path(LayoutKey::EngineGlobal).join("commands");
    write(&commands.join("broken.md"), b"---\nagent: nobody\n---\nNote $ARGUMENTS\n");
    let between = Between::of(&machine);
    let mut run = Run::start(&machine);
    run.says("hello", "hello yourself");
    let asked = machine.gateway.calls();

    // A command of the user names an agent nobody has.
    let before = between.heard().len();
    between.is_late("/command", &[]);
    fill(&mut run.chat, COMPOSER, "/broken it");
    press(&mut run.chat, SEND);
    until_within(&mut run.chat, ENGINE_PATIENCE, "the outcome", |rt| between.refused(before) && is_told(rt));
    let (status, body) = between.refusal();
    assert_eq!((status, body["_tag"].as_str()), (500, Some("CommandExecutionError")), "{body}");
    assert!(is_back(&run.chat, "/broken it"), "{:?}", drawn(&run.chat));
    assert_eq!((between.sent(before, "/command"), machine.gateway.calls()), (1, asked));

    // Another program gave the id of the message to one of another chat.
    let chat = json!({ "id": "ses_elsewhere", "location": { "directory": folder } });
    let taken = json!({ "id": "$id", "text": "from elsewhere", "resume": false });
    let theirs = [("POST", "/api/session", chat), ("POST", "/api/session/ses_elsewhere/prompt", taken)];
    let before = between.heard().len();
    empty(&mut run.chat, COMPOSER);
    between.is_late("/prompt", &theirs);
    fill(&mut run.chat, COMPOSER, "taken");
    press(&mut run.chat, SEND);
    until_within(&mut run.chat, ENGINE_PATIENCE, "the outcome", |rt| between.refused(before) && is_told(rt));
    let (status, body) = between.refusal();
    assert_eq!((status, body["_tag"].as_str()), (409, Some("ConflictError")), "{body}");
    assert!(is_back(&run.chat, "taken"), "{:?}", drawn(&run.chat));
    let id = body["resource"].as_str().unwrap().to_owned();
    assert_eq!((between.looks(before, &id), machine.gateway.calls()), (0, asked));
    // Edited it is another message.
    machine.gateway.says_next("answered taken");
    empty(&mut run.chat, COMPOSER);
    fill(&mut run.chat, COMPOSER, "taken, in other words");
    press(&mut run.chat, SEND);
    until_within(&mut run.chat, ENGINE_PATIENCE, "the answer", |rt| shows(rt, "answered taken"));
    assert_eq!(rows(&run.chat), ["hello", "hello yourself", "taken, in other words", "answered taken"]);
    let after = (between.looks(before, &id), between.sent(before, "/prompt"), machine.gateway.calls());
    assert_eq!(after, (0, 3, asked + 1), "one of the other program and two of the user");

    // Another program writes into the storage of the engine and does not come to an end.
    let (before, asked) = (between.heard().len(), machine.gateway.calls());
    let writer = Writer::begin(&machine.world.root.compose().engine_storage.database);
    between.is_late("/prompt", &[]);
    fill(&mut run.chat, COMPOSER, "unknown");
    press(&mut run.chat, SEND);
    until_within(&mut run.chat, ENGINE_PATIENCE, "the outcome", |rt| between.refused(before) && is_told(rt));
    let (status, body) = between.refusal();
    assert_eq!((status, body["_tag"].as_str()), (500, Some("UnknownError")), "{body}");
    assert!(node(&run.chat, RECONCILING).is_some() && node(&run.chat, REJECTED).is_none(), "{:?}", drawn(&run.chat));
    assert_eq!(value(&run.chat, COMPOSER), "unknown");
    let id = between.looked_for(before).expect("nobody looked for it");
    drop(writer);
    let looks = between.looks(before, &id);
    press(&mut run.chat, RECONCILE);
    until_within(&mut run.chat, ENGINE_PATIENCE, "another look", |rt| {
        between.looks(before, &id) > looks && host_of(rt).pending_background_jobs() == 0
    });
    assert_eq!((between.sent(before, "/prompt"), machine.gateway.calls()), (1, asked), "{:?}", between.heard());
    assert!(node(&run.chat, RECONCILING).is_some() && !shows(&run.chat, "unknown"));
    machine.gateway.says_next("answered unknown");
    fill(&mut run.chat, COMPOSER, "");
    key(&mut run.chat, Key::Enter, Mods::NONE);
    until_within(&mut run.chat, ENGINE_PATIENCE, "the answer", |rt| shows(rt, "answered unknown"));
    assert_eq!(label_of(&run.chat, &format!("conversation/item-{id}:text:0:body")).as_deref(), Some("unknown"));
    assert_eq!((between.sent(before, "/prompt"), machine.gateway.calls()), (2, asked + 1));

    // Another program answers the card first.
    choose_tier(&mut run.chat, PermissionTier::Ask);
    run.is_asked("late", "echo written > late.txt");
    let before = between.heard().len();
    between.is_late("/reply", &[("POST", "$path", json!({ "decision": "reject" }))]);
    press(&mut run.chat, &card("allow-once"));
    until_within(&mut run.chat, ENGINE_PATIENCE, "what it says", |rt| label_of(rt, WINDOW_ERROR_KEY).is_some());
    let (status, body) = between.refusal();
    assert_eq!((status, body["_tag"].as_str()), (404, Some("PermissionNotFoundError")), "{body}");
    assert_eq!(label_of(&run.chat, WINDOW_ERROR_KEY).as_deref(), Some(ANSWERED_BEFORE));
    until_within(&mut run.chat, ENGINE_PATIENCE, "the end", |rt| asks_for(rt).is_none() && Run::is_idle(rt));
    assert_eq!(between.sent(before, "/reply"), 2, "one of each");
    assert!(!Path::new(&folder).join("late.txt").exists());

    // Another program deletes the chat. What was typed in it goes with it, as with every chat that is deleted.
    let (before, asked) = (between.heard().len(), machine.gateway.calls());
    between.is_late("/prompt", &[("DELETE", "/api/session/$session", json!({}))]);
    fill(&mut run.chat, COMPOSER, "deleted");
    press(&mut run.chat, SEND);
    until_within(&mut run.chat, ENGINE_PATIENCE, "a new chat", |rt| {
        let host = host_of(rt);
        between.refused(before)
            && host.chat(id_of(rt)).unwrap().session.is_none()
            && host.pending_background_jobs() == 0
    });
    let (status, body) = between.refusal();
    assert_eq!((status, body["_tag"].as_str()), (404, Some("SessionNotFoundError")), "{body}");
    assert!(node(&run.chat, RECONCILING).is_none(), "{:?}", drawn(&run.chat));
    let after = (between.looked_for(before), between.sent(before, "/prompt"), machine.gateway.calls());
    assert_eq!(after, (None, 1, asked), "{:?}", between.heard());
    run.says("another chat", "answered another chat");
    assert_eq!(rows(&run.chat), ["another chat", "answered another chat"]);
    run.quits();
}
