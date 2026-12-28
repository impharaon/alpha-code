//! Scenario (AC-12): what the desktop makes of the engine of this repository when that says no. Every answer here is the
//! engine's own, over HTTP. A request of a shape the contract does not have is refused for good: what the user wrote or
//! pressed is there again, nothing of it is half done, and the same press works once the shape is right.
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

use std::path::{Path, PathBuf};

use asking::*;
use candidate::{ENGINE_PATIENCE, Machine};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_desktop::WindowShell;
use codepuppy_desktop::bindings::status::WINDOW_ERROR_KEY;
use codepuppy_ui::Message;
use codepuppy_ui::host::Runtime;
use entrypoints::*;
use feature_conversation::{COMPOSER, RECONCILING, REJECTED, SEND};
use packages::repo;
use serde_json::{Value, json};
use support::*;

/// What the engine of this repository runs before anything of its own. The next request that is like the one the file
/// `plan` names goes to the engine, over HTTP and with what the plan changes about its body, and what the engine says to
/// that is what comes back. The file `heard` has a line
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
  const notes = (status, body) => appendFileSync(heard, JSON.stringify({ line, status, body }) + "\n")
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
    const last = next.at.split("/").slice(1)
    const member = last.pop()
    const within = last.reduce((within, name) => within[name], body)
    if ("set" in next) within[member] = next.set
    else delete within[member]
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

/// The composer has `text` again and says that it was not sent. Nobody is looking for it.
fn is_back(rt: &Runtime<WindowShell>, text: &str) -> bool {
    value(rt, COMPOSER) == text && node(rt, REJECTED).is_some() && node(rt, RECONCILING).is_none()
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
