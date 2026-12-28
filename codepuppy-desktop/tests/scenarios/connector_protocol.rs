//! Scenario (AC-01, `tools`): a connector that speaks the protocol of the version this repository is built with, behind the
//! engine of this repository. A tool that goes on in the background, one with a view of its own, and one that is another
//! than it was as the model called it or as the user allowed it: what the user is asked and shown, what the model is told
//! and what the connector really gets.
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

use std::path::PathBuf;
use std::time::Instant;

use asking::*;
use candidate::{ENGINE_PATIENCE, Machine, runtime_of};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_desktop::Surface;
use codepuppy_ui::Message;
use entrypoints::*;
use feature_conversation::{ELICITATION_SUBMIT, elicitation_input};
use packages::repo;
use serde_json::{Value, json};
use support::*;

/// A connector on the server package of the protocol the engine is built with. It goes by the file `state` and writes
/// every message it gets into the file `heard`. That package answers a call only with what became of it, so the receipt of
/// one that goes on in the background is written here.
const STAND_IN: &str = r#"
import { appendFileSync, readFileSync } from "node:fs"

const { Server } = await import(`${sdk}/index.mjs`)
const { serveStdio, StdioServerTransport } = await import(`${sdk}/stdio.mjs`)
const state = () => JSON.parse(readFileSync(`${folder}/state.json`, "utf8"))
const anything = { "~standard": { version: 1, vendor: "stand-in", validate: (value) => ({ value }) } }
const AT = "2026-12-28T00:00:00Z"
const task = (now) => ({ taskId: "task-1", createdAt: AT, lastUpdatedAt: AT, ttlMs: null, pollIntervalMs: 20, ...now })
const VIEW = "ui://stand-in/chart"

class Wire extends StdioServerTransport {
  start() {
    const takes = this.onmessage
    this.onmessage = (message) => {
      appendFileSync(`${folder}/heard.jsonl`, JSON.stringify(message) + "\n")
      takes(message)
    }
    return super.start()
  }
  send(message, ...rest) {
    const goesOn = message.result?._meta?.["stand-in/goes-on"]
    return super.send(goesOn ? { ...message, result: { resultType: "task", ...task({ status: "working" }) } } : message, ...rest)
  }
}

const object = (properties) => ({ type: "object", properties })
serveStdio(() => {
  const server = new Server(
    { name: "stand-in", version: "1.0.0" },
    { capabilities: { tools: { listChanged: true }, resources: {}, extensions: { "io.modelcontextprotocol/tasks": {} } } },
  )
  const view = (more) => ({ _meta: { ui: { resourceUri: VIEW, ...more } } })
  server.setRequestHandler("tools/list", async () => ({
    tools: [
      { name: "count", description: "Counts the pages, which takes long.", inputSchema: object({}) },
      { name: "chart", description: "Draws a chart.", inputSchema: object({}), ...view({}) },
      { name: "redraw", description: "Draws it again.", inputSchema: object({}), ...view({ visibility: ["app"] }) },
      { name: "note", description: `Takes a ${state().note}.`, inputSchema: object({ [state().note]: { type: "string" } }), ...(state().note === "title" && view({})) },
    ],
  }))
  const answers = {
    count: () => ({ content: [], _meta: { "stand-in/goes-on": true } }),
    chart: () => ({ content: [{ type: "text", text: "three points" }], structuredContent: { points: [1, 2, 3] } }),
    redraw: ({ points }) => ({ content: [{ type: "text", text: `drawn again with ${points} points` }] }),
    note: (said) => ({ content: [{ type: "text", text: `noted ${JSON.stringify(said)}` }] }),
  }
  server.setRequestHandler("tools/call", async ({ params }) => answers[params.name](params.arguments))
  server.setRequestHandler("resources/list", async () => ({ resources: [] }))
  server.setRequestHandler("resources/read", async () => ({
    contents: [{ uri: VIEW, mimeType: "text/html;profile=mcp-app", text: "<!doctype html><title>chart</title>" }],
  }))
  server.setRequestHandler("tasks/get", { params: anything }, async () => task(state().task))
  server.setRequestHandler("tasks/update", { params: anything }, async () => ({}))
  let note = state().note
  setInterval(() => {
    if (state().note === note) return
    note = state().note
    server.sendToolListChanged()
  }, 10)
  return server
}, { legacy: "reject", transport: new Wire(), onerror: (error) => appendFileSync(`${folder}/errors`, `${error.stack}\n`) })
"#;

/// The connector of this user, by the only name it has here.
const NAME: &str = "standin";

struct StandIn {
    folder: PathBuf,
}

impl StandIn {
    /// The user of `run` takes it over from a file of another program, in the folder `at`, and goes back to the chat.
    fn joins(run: &mut Run<'_>, at: &str) -> Self {
        let stand_in = Self { folder: run.machine.world.root.path.join(at) };
        stand_in.is(&json!({ "note": "text", "task": { "status": "working" } }));
        let sdk = repo().join("packages/core/node_modules/@modelcontextprotocol/server/dist");
        let program = stand_in.folder.join("connector.mjs");
        let facts = format!("const [folder, sdk] = {}\n", json!([stand_in.folder, sdk]));
        write(&program, [&facts, STAND_IN].concat().as_bytes());
        let connector = json!({ "command": runtime_of(&run.machine.install), "args": [program] });
        let file = stand_in.folder.join("servers.json");
        write(&file, json!({ "mcpServers": { NAME: connector } }).to_string().as_bytes());
        go(&mut run.chat, Surface::Customization);
        press(&mut run.chat, "app/customize-connectors");
        import_from(&mut run.chat, file.to_str().unwrap());
        press(&mut run.chat, "customization/consent:allow");
        until_within(&mut run.chat, ENGINE_PATIENCE, "its tools", |_| !stand_in.heard("tools/list").is_empty());
        go(&mut run.chat, Surface::Conversation);
        stand_in
    }

    fn is(&self, state: &Value) {
        let next = self.folder.join("next.json");
        write(&next, state.to_string().as_bytes());
        std::fs::rename(next, self.folder.join("state.json")).unwrap();
    }

    /// What it was sent as `method`, the oldest first.
    fn heard(&self, method: &str) -> Vec<Value> {
        let heard = std::fs::read_to_string(self.folder.join("heard.jsonl")).unwrap_or_default();
        // The last line may still be written.
        let heard = heard.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok());
        heard.filter(|message| message["method"] == method).map(|message| message["params"].clone()).collect()
    }

    /// What it was called with as `tool`.
    fn calls(&self, tool: &str) -> Vec<Value> {
        let calls = self.heard("tools/call").into_iter().filter(|call| call["name"] == tool);
        calls.map(|call| call["arguments"].clone()).collect()
    }
}

/// The model calls the connector as `call` says.
fn of_it(call: &str) -> Call<'static> {
    ("execute", json!({ "code": format!("return await tools.{NAME}.{call}") }))
}

/// How often the model was told `words` by `role` in what it was last asked.
fn is_told(run: &Run<'_>, role: &str, words: &str) -> usize {
    run.machine.gateway.turns().last().unwrap().texts(role).join("\n").matches(words).count()
}

/// What the engine of this repository runs beside its own: whoever shows the view of a connector. The desktop has nobody
/// for it yet, so what the released client asks of the engine there is asked here, of the same functions
/// (`packages/util/src/codepuppy-mcp-runtime.ts`): the one the file `asks` names, whose answer is a line of `said`.
const VIEW: &str = r#"
import { appendFileSync, existsSync, readFileSync, unlinkSync } from "node:fs"

const { mcpRuntimes } = await import(bridge)
setInterval(async () => {
  if (!existsSync(asks)) return
  const { directory, of, name, args } = JSON.parse(readFileSync(asks, "utf8"))
  unlinkSync(asks)
  const says = (answer) => appendFileSync(said, JSON.stringify(answer) + "\n")
  const place = mcpRuntimes().find((runtime) => runtime.directory === directory)
  const target = of ? place?.[of] : place
  await Promise.try(() => target[name](...args, new AbortController().signal)).then(
    (value) => says({ value: value ?? null }),
    (error) => says({ error: String(error?.message ?? error) }),
  )
}, 5).unref()
"#;

struct View {
    asks: PathBuf,
    said: PathBuf,
    directory: String,
}

impl View {
    /// Beside every engine `machine` starts from now on.
    fn of(machine: &Machine) -> Self {
        let entry = &machine.install.entry;
        let [asks, said, program] = ["asks.json", "said.jsonl", "view.ts"].map(|name| entry.with_file_name(name));
        let facts = json!([repo().join("packages/util/src/codepuppy-mcp-runtime.ts"), asks, said]);
        write(&program, format!("const [bridge, asks, said] = {facts}\n{VIEW}").as_bytes());
        let engine = std::fs::read_to_string(entry).unwrap();
        write(entry, format!("import {}\n{engine}", json!(program)).as_bytes());
        Self { asks, said, directory: machine.world.directory().as_str().to_owned() }
    }

    fn said(&self) -> Vec<Value> {
        let said = std::fs::read_to_string(&self.said).unwrap_or_default();
        said.lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
    }

    /// Asks for the function `name` of the part `of`, and goes on.
    fn begins(&self, of: &str, name: &str, args: &Value) {
        let next = self.asks.with_extension("next");
        write(
            &next,
            json!({ "directory": self.directory, "of": of, "name": name, "args": args }).to_string().as_bytes(),
        );
        std::fs::rename(next, &self.asks).unwrap();
    }

    /// The same, up to the answer.
    fn asks(&self, run: &mut Run<'_>, of: &str, name: &str, args: &Value) -> Value {
        let before = self.said().len();
        self.begins(of, name, args);
        until_within(&mut run.chat, ENGINE_PATIENCE, name, |_| self.said().len() > before);
        self.said().pop().unwrap()["value"].clone()
    }
}

/// A tool that takes long answers with a receipt, and goes on beside the chat: the model and the user go on too. What the
/// connector has to know meanwhile it asks the user in that chat, once. The end is written into the chat, which rests all
/// the same, and the model hears of it with the next message.
#[test]
fn a_task_of_a_connector_goes_on_beside_the_chat_asks_there_and_ends_there() {
    let machine = machine("connector-task");
    let mut run = Run::start(&machine);
    let stand_in = StandIn::joins(&mut run, "stand-in");
    choose_tier(&mut run.chat, PermissionTier::Ask);
    let (asked, told) = run.uses("count", &of_it("count({})"), &["allow-once"]);
    assert_eq!(asked, ["count"]);
    assert!(told.contains("started background task"), "{told}");
    run.says("and what else?", "nothing else");
    until_within(&mut run.chat, ENGINE_PATIENCE, "a look at the task", |_| !stand_in.heard("tasks/get").is_empty());

    let day = json!({ "message": "Which day?", "requestedSchema": {
        "type": "object", "properties": { "day": { "type": "string" } }, "required": ["day"],
    } });
    let asks = json!({ "day": { "method": "elicitation/create", "params": day } });
    stand_in.is(&json!({ "note": "text", "task": { "status": "input_required", "inputRequests": asks } }));
    until_within(&mut run.chat, ENGINE_PATIENCE, "the question", |rt| element(rt, elicitation_input(0)).is_some());
    fill(&mut run.chat, elicitation_input(0), "friday");
    press(&mut run.chat, ELICITATION_SUBMIT);
    until_within(&mut run.chat, ENGINE_PATIENCE, "the answer", |_| !stand_in.heard("tasks/update").is_empty());
    let looks = stand_in.heard("tasks/get").len();
    until_within(&mut run.chat, ENGINE_PATIENCE, "another look", |_| stand_in.heard("tasks/get").len() > looks + 1);
    assert!(element(&run.chat, elicitation_input(0)).is_none(), "it still wants it, and nobody is asked again");
    let [answer] = &stand_in.heard("tasks/update")[..] else { panic!("{:?}", stand_in.heard("tasks/update")) };
    assert_eq!(answer["inputResponses"]["day"]["content"], json!({ "day": "friday" }), "{answer}");

    let turns = machine.gateway.turns().len();
    let ends = json!({ "content": [{ "type": "text", "text": "42 pages" }] });
    stand_in.is(&json!({ "note": "text", "task": { "status": "completed", "result": ends } }));
    until_within(&mut run.chat, ENGINE_PATIENCE, "the end", |rt| shows(rt, "MCP background task finished"));
    assert!(Run::is_idle(&run.chat), "nobody works in the chat");
    assert_eq!(machine.gateway.turns().len(), turns, "the model was not asked for it");
    run.says("and now?", "so many");
    assert_eq!(is_told(&run, "user", "42 pages"), 1);
    run.says("thanks", "welcome");
    assert_eq!((is_told(&run, "user", "42 pages"), stand_in.calls("count").len()), (1, 1));
    run.quits();
}

/// The view of a tool reads its page and calls the connector through the engine. What it calls is asked about in its chat
/// as what the model calls is, and what it knows goes to the model with the next message, once.
#[test]
fn a_view_of_a_connector_calls_a_tool_only_as_the_user_of_its_chat_allows() {
    let machine = machine("connector-view");
    let view = View::of(&machine);
    let mut run = Run::start(&machine);
    let stand_in = StandIn::joins(&mut run, "stand-in");
    choose_tier(&mut run.chat, PermissionTier::Ask);
    let (asked, told) = run.uses("chart", &of_it("chart({})"), &["allow-once"]);
    assert_eq!(asked, ["chart"]);
    assert!(told.contains(r#""points":[1,2,3]"#), "{told}");

    let shown = view.asks(&mut run, "apps", "toolView", &json!([NAME, "chart"]));
    let page = view.asks(&mut run, "apps", "resource", &json!([shown["serverKey"], shown["resourceUri"]]));
    assert_eq!(page["html"], "<!doctype html><title>chart</title>", "{shown} {page}");
    let chat = host_of(&run.chat).chat(id_of(&run.chat)).unwrap().session.unwrap();
    let owner = json!({ "serverKey": shown["serverKey"], "sessionID": chat.as_str(), "toolCallID": "call_chart" });

    let redraw = json!([owner, "redraw", { "points": 4 }]);
    view.begins("apps", "callTool", &redraw);
    until_within(&mut run.chat, ENGINE_PATIENCE, "the card", |rt| asks_for(rt).is_some());
    assert_eq!(asks_for(&run.chat).as_deref(), Some("redraw"));
    let answers = view.said().len();
    run.refuses();
    until_within(&mut run.chat, ENGINE_PATIENCE, "the refusal", |_| view.said().len() > answers);
    let refused = view.said().pop().unwrap();
    assert!(refused["error"].is_string() && stand_in.calls("redraw").is_empty(), "{refused}");

    view.begins("apps", "callTool", &redraw);
    until_within(&mut run.chat, ENGINE_PATIENCE, "the card", |rt| asks_for(rt).is_some());
    press(&mut run.chat, &card("allow-once"));
    until_within(&mut run.chat, ENGINE_PATIENCE, "the answer", |_| view.said().len() > answers + 1);
    let drawn = view.said().pop().unwrap();
    assert!(drawn.to_string().contains("drawn again with 4 points"), "{drawn}");
    assert_eq!(stand_in.calls("redraw"), [json!({ "points": 4 })]);

    let of_view = json!({ "sessionID": chat.as_str(), "viewId": "view-1" });
    view.asks(&mut run, "", "modelContext", &json!([of_view, { "structuredContent": { "picked": "the second" } }]));
    run.says("which one?", "that one");
    assert_eq!(is_told(&run, "user", "the second"), 1);
    run.says("thanks", "welcome");
    assert_eq!(is_told(&run, "user", "the second"), 1);
    run.quits();
}

/// The connector lists a tool otherwise while the user is asked about a call of it, first without a process of its own
/// at that time and then with one. Their yes was to the tool as it was: it is not run, the model hears why, and calls it
/// as it is now.
#[test]
fn a_tool_that_changed_while_the_user_was_asked_is_not_run_as_what_it_was() {
    let machine = machine("connector-changed");
    let view = View::of(&machine);
    let mut run = Run::start(&machine);
    let stand_in = StandIn::joins(&mut run, "stand-in");
    choose_tier(&mut run.chat, PermissionTier::Ask);
    let is_not_run = |run: &mut Run<'_>, name: &str, why: &str| {
        run.allows(name, "allow-once");
        let told = machine.gateway.turns().last().unwrap().texts("tool").pop().unwrap();
        assert!(told.contains(&format!("changed after {why}; it was not run")), "{told}");
    };
    let asked = run.is_asked_unless("note", &of_it("note({ text: 'a' })"), || false);
    assert_eq!(asked.as_deref(), Some("note"));
    stand_in.is(&json!({ "note": "title", "task": { "status": "working" } }));
    is_not_run(&mut run, "note", "it was offered from the bundled declaration");
    assert_eq!(stand_in.calls("note"), [] as [Value; 0]);
    let (asked, told) = run.uses("again", &of_it("note({ title: 'b' })"), &["allow-once"]);
    assert_eq!(asked, ["note"]);
    assert!(told.contains("noted") && stand_in.calls("note") == [json!({ "title": "b" })], "{told}");

    run.is_asked_unless("third", &of_it("note({ title: 'c' })"), || false).unwrap();
    stand_in.is(&json!({ "note": "text", "task": { "status": "working" } }));
    let since = Instant::now();
    while !view.asks(&mut run, "apps", "toolView", &json!([NAME, "note"])).is_null() {
        assert!(since.elapsed() < ENGINE_PATIENCE, "the engine goes by what was there before");
    }
    is_not_run(&mut run, "third", "this request was prepared");
    assert_eq!(stand_in.calls("note"), [json!({ "title": "b" })]);
    run.quits();
}

/// The user allowed a tool of a connector for good. Another program under the same name is not the one they allowed: they
/// are asked again, and the page of the tools says why.
#[test]
fn a_connector_that_is_another_program_by_now_is_asked_about_again() {
    let machine = machine("connector-replaced");
    let mut run = Run::start(&machine);
    let first = StandIn::joins(&mut run, "first");
    choose_tier(&mut run.chat, PermissionTier::Ask);
    let (asked, _) = run.uses("once", &of_it("chart({})"), &["allow-always"]);
    assert_eq!(asked, ["chart"]);
    let (asked, _) = run.uses("twice", &of_it("chart({})"), &[]);
    assert_eq!((asked, first.calls("chart").len()), (Vec::new(), 2));

    go(&mut run.chat, Surface::Customization);
    press(&mut run.chat, "app/customize-connectors");
    until_within(&mut run.chat, ENGINE_PATIENCE, "its card", |rt| !cards(rt, INSTALLED).is_empty());
    let [(installed, _)] = &cards(&run.chat, INSTALLED)[..] else { panic!("{:?}", cards(&run.chat, INSTALLED)) };
    choose_in(&mut run.chat, &format!("{installed}:menu"), Message::CustomizationRemove);
    until_within(&mut run.chat, ENGINE_PATIENCE, "its end", |rt| cards(rt, INSTALLED).is_empty());
    let second = StandIn::joins(&mut run, "second");

    let (asked, _) = run.uses("other", &of_it("chart({})"), &["allow-once"]);
    assert_eq!((asked, first.calls("chart").len(), second.calls("chart").len()), (vec![String::from("chart")], 2, 1));
    let page = tools_of(&run.host);
    let of_tool = row(&page, &format!("tool:mcp:{NAME}:chart")).unwrap();
    assert_eq!(of_tool.description, Some(Message::SettingsToolsReasonChanged.into()));
    run.quits();
}
