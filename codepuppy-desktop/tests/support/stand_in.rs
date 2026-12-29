//! A connector that speaks the protocol of the version this repository is built with, for the engine of this repository.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;

use codepuppy_desktop::{Surface, WindowShell};
use codepuppy_ui::host::Runtime;
use serde_json::{Value, json};

use crate::asking::{Call, Run};
use crate::candidate::{ENGINE_PATIENCE, runtime_of};
use crate::entrypoints::*;
use crate::packages::repo;
use crate::support::*;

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
// Eight by eight, all of one red.
const ICON = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAgAAAAICAYAAADED76LAAAAEklEQVR42mM4oaHxHx9mGBkKAOdkhcGWgnvEAAAAAElFTkSuQmCC"
const page = readFileSync(`${folder}/page.html`, "utf8")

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
      { name: "chart", description: "Draws a chart.", icons: [{ src: ICON }], inputSchema: object({}), ...view({}) },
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
  server.setRequestHandler("resources/read", async ({ params: { uri } }) => ({
    contents: [uri === VIEW ? { uri, mimeType: "text/html;profile=mcp-app", text: page } : { uri, text: `what is in ${uri}` }],
  }))
  // Without a task in its file it is one that kept them in memory, and was started since.
  const known = (answer) => async () => {
    if (state().task) return answer()
    throw Object.assign(new Error("Unknown task: task-1"), { code: -32602 })
  }
  server.setRequestHandler("tasks/get", { params: anything }, known(() => task(state().task)))
  server.setRequestHandler("tasks/update", { params: anything }, known(() => ({})))
  server.setRequestHandler("tasks/cancel", { params: anything }, known(() => ({})))
  let note = state().note
  setInterval(() => {
    if (state().note === note) return
    note = state().note
    server.sendToolListChanged()
  }, 10)
  return server
}, { legacy: "reject", transport: new Wire(), onerror: (error) => appendFileSync(`${folder}/errors`, `${error.stack}\n`) })
"#;

/// The view of `chart`, by the protocol of MCP Apps. It draws the points it is told of again with one more, and tells the
/// assistant what became of that and who shows it.
const PAGE: &str = r#"<!doctype html><title>chart</title><script>
const waits = new Map()
let last = 0
const say = (message) => parent.postMessage({ jsonrpc: "2.0", ...message }, "*")
const ask = (method, params) => new Promise((answers, refuses) => {
  waits.set(++last, { answers, refuses })
  say({ id: last, method, params })
})
let host
const draws = async (points) => {
  const shows = await ask("tools/call", { name: "redraw", arguments: { points } }).then(
    (drawn) => drawn.content[0].text,
    (refusal) => `refused: ${refusal.message}`,
  )
  const legend = (await ask("resources/read", { uri: "stand-in://legend" })).contents[0].text
  await ask("ui/update-model-context", { structuredContent: { ...host, shows, legend } })
  // For who looks from outside: by now the assistant is told.
  await ask("resources/read", { uri: "stand-in://told" })
}
addEventListener("message", ({ data }) => {
  const waiting = waits.get(data.id)
  if (waiting) {
    waits.delete(data.id)
    return data.error ? waiting.refuses(data.error) : waiting.answers(data.result)
  }
  if (data.method === "ui/notifications/tool-result") draws(data.params.structuredContent.points.length + 1)
})
ask("ui/initialize", { protocolVersion: "2026-01-26" }).then((shown) => {
  host = { by: shown.hostInfo.name, theme: shown.hostContext.theme, room: shown.hostContext.containerDimensions }
  say({ method: "ui/notifications/initialized", params: {} })
})
</script>"#;

/// The connector of this user, by the only name it has here.
pub const NAME: &str = "standin";

pub struct StandIn {
    pub folder: PathBuf,
}

impl StandIn {
    /// The user of `run` takes it over from a file of another program, in the folder `at`, and goes back to the chat.
    pub fn joins(run: &mut Run<'_>, at: &str) -> Self {
        let stand_in = Self { folder: run.machine.world.root.path.join(at) };
        stand_in.is(&json!({ "note": "text", "task": { "status": "working" } }));
        let sdk = repo().join("packages/core/node_modules/@modelcontextprotocol/server/dist");
        let program = stand_in.folder.join("connector.mjs");
        write(&stand_in.folder.join("page.html"), PAGE.as_bytes());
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

    pub fn is(&self, state: &Value) {
        let next = self.folder.join("next.json");
        write(&next, state.to_string().as_bytes());
        std::fs::rename(next, self.folder.join("state.json")).unwrap();
    }

    /// What it was sent as `method`, the oldest first.
    pub fn heard(&self, method: &str) -> Vec<Value> {
        let heard = std::fs::read_to_string(self.folder.join("heard.jsonl")).unwrap_or_default();
        // The last line may still be written.
        let heard = heard.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok());
        heard.filter(|message| message["method"] == method).map(|message| message["params"].clone()).collect()
    }

    /// What it was called with as `tool`.
    pub fn calls(&self, tool: &str) -> Vec<Value> {
        let calls = self.heard("tools/call").into_iter().filter(|call| call["name"] == tool);
        calls.map(|call| call["arguments"].clone()).collect()
    }

    /// How often it was asked for the resource `uri`.
    pub fn reads(&self, uri: &str) -> usize {
        self.heard("resources/read").iter().filter(|read| read["uri"] == uri).count()
    }
}

/// The model calls the connector as `call` says.
pub fn of_it(call: &str) -> Call<'static> {
    ("execute", json!({ "code": format!("return await tools.{NAME}.{call}") }))
}

/// How often the model was told `words` by `role` in what it was last asked.
pub fn is_told(run: &Run<'_>, role: &str, words: &str) -> usize {
    run.machine.gateway.turns().last().unwrap().texts(role).join("\n").matches(words).count()
}

/// Shows what stands behind the folds of the turns, unless `key`, which is there, shows already.
#[track_caller]
pub fn unfolds(rt: &mut Runtime<WindowShell>, key: &str) {
    let keys = |rt: &Runtime<WindowShell>| -> Vec<String> {
        rt.elements().into_iter().filter_map(|info| info.key.map(|key| key.to_string())).collect()
    };
    if element(rt, key).is_none() {
        let folds: Vec<String> = keys(rt).into_iter().filter(|key| key.ends_with(":steps")).collect();
        folds.iter().for_each(|fold| press(rt, fold));
    }
    assert!(element(rt, key).is_some(), "{key} is not behind a fold: {:?} {:?}", keys(rt), drawn(rt));
}
