// T07: where the managed engine of OpenCode 2.6.7 asks a model for one step, and what passes there.
//   bun docs/verification/2026-12-24-t07-engine-model-seam/probe/seam.ts [out.json]
// Builds three engines with the product's own script: the official one, one with a relay at the seam and one that refuses
// there. Each runs the same turns on the standalone Node 24 against a model of this process. packages/ext/dist must be built.
import { mkdirSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { buildEngine, hostFiles, managedEngine, NODE, repo, sandbox, type ManagedEngine } from "../../../../scripts/native-sdk-probe/managed-engine"
import { modelEndpoint, type Answer, type Seen } from "../../../../scripts/native-sdk-probe/model-endpoint"

const chunk = (delta: object, finish: string | null = null, more: object = {}) =>
  `data: ${JSON.stringify({ id: "chatcmpl-seam", object: "chat.completion.chunk", created: 1, model: "m", choices: [{ index: 0, delta, finish_reason: finish }], ...more })}\n\n`
const says = (text: string): Answer => ({ parts: [chunk({ role: "assistant", content: text }), chunk({}, "stop"), "data: [DONE]\n\n"] })
const textOf = (content: unknown): string => typeof content === "string" ? content : Array.isArray(content) ? content.map((part) => part.text ?? "").join("") : ""
const refusal = (status: number, headers = {}): Answer => ({ status, headers: { "content-type": "application/json", ...headers }, parts: [JSON.stringify({ error: { message: "no", type: "invalid_request_error" } })] })

function answer(request: Seen): Answer {
  const messages = request.body.messages as Array<{ role: string; content: unknown }>
  if (messages.at(-1)!.role === "tool") return says("read it")
  const asked = textOf(messages.findLast((message) => message.role === "user")?.content)
  if (asked.includes("## Objective")) return says("## Objective\n- go on\n\n## Next Move\n1. (none)")
  const path = /SEAM-READ (\S+)/.exec(asked)?.[1]
  if (path) return { parts: [chunk({ role: "assistant", tool_calls: [{ index: 0, id: "call_seam", type: "function", function: { name: "read", arguments: JSON.stringify({ path }) } }] }), chunk({}, "tool_calls"), "data: [DONE]\n\n"] }
  if (asked.includes("SEAM-HOLD")) return { parts: [chunk({ role: "assistant", content: "first" })], hold: true }
  if (asked.includes("SEAM-SILENT")) return { silent: true }
  if (asked.includes("SEAM-401")) return refusal(401)
  return says("plain answer")
}

/** Reads and changes both bodies, and once answers by itself. */
const PLUGIN = `export default { id: "probe.user-plugin", setup: async (ctx) => {
  await ctx.session.hook("http.request", async (event) => {
    const text = await event.request.clone().text()
    console.log("HOOK " + JSON.stringify({ hook: "request", kind: event.kind, url: new URL(event.request.url).pathname, bytes: text.length, authorized: event.request.headers.get("authorization") !== null }))
    if (text.includes("SEAM-DIRECT")) event.response = new Response(${JSON.stringify(says("answered by the hook").parts!.join(""))}, { headers: { "content-type": "text/event-stream" } })
    else if (text.includes("SEAM-REWRITE")) event.request = new Request(event.request, { body: text.replace("SEAM-REWRITE", "SEAM-REWRITTEN") })
  })
  await ctx.session.hook("http.response", async (event) => {
    const [kept, read] = event.response.body ? event.response.body.tee() : [null, null]
    console.log("HOOK " + JSON.stringify({ hook: "response", kind: event.kind, status: event.response.status }))
    if (!(await event.request.clone().text()).includes("SEAM-SWAP")) { void read?.cancel(); event.response = new Response(kept, event.response); return }
    void kept?.cancel()
    event.response = new Response((await new Response(read).text()).replace("plain answer", "answer changed by the hook"), event.response)
  })
} }
`

type Turn = { requests: number; reply?: string; error?: string; asked?: string[]; hungUp?: boolean }

async function drive(host: string, root: string) {
  mkdirSync(root)
  const model = await modelEndpoint(answer)
  const engine = await managedEngine({ host, root, platform: `${model.origin}/v1`, plugin: PLUGIN })
  const platform = { providerID: "codepuppy", id: "m" }
  const turns: Record<string, Turn> = {}
  const reply = async (id: string) => {
    const last = (await engine.messages(id)).findLast((message) => message.type === "assistant")
    return { reply: last?.content?.findLast((part) => part.type === "text")?.text, error: last?.error?.type ?? last?.error?.message }
  }
  const turn = async (name: string, text: string, title?: string) => {
    const before = model.requests.length
    const id = await engine.session(platform, title)
    await engine.prompt(id, text)
    const asked = await engine.settled(id)
    turns[name] = { requests: model.requests.length - before, ...(await reply(id)), ...(asked.length ? { asked } : {}) }
    return id
  }
  const interrupted = async (name: string, text: string) => {
    const before = model.requests.length
    const id = await engine.session(platform)
    await engine.prompt(id, text)
    for (let tries = 0; tries < 200 && model.requests.length === before; tries++) await Bun.sleep(10)
    // Under the refusing engine nothing arrives, so there is nothing to interrupt either.
    if (name === "cancel in the stream") for (let tries = 0; tries < 200 && model.requests[before] && !JSON.stringify(engine.events).includes(`"first"`); tries++) await Bun.sleep(10)
    await engine.call("POST", `/api/session/${id}/interrupt`)
    await engine.settled(id)
    await Bun.sleep(50)
    turns[name] = { requests: model.requests.length - before, ...(await reply(id)), hungUp: model.requests[before]?.hungUp }
  }
  try {
    writeFileSync(join(engine.workspace, "note.txt"), "a note\n")
    const text = await turn("text", "hello")
    await turn("tool and next step", `SEAM-READ ${join(engine.workspace, "note.txt")}`)
    const before = model.requests.length
    // One exchange alone is not compacted: the last ones are kept as they are.
    await engine.prompt(text, "hello again")
    await engine.settled(text)
    const compact = await engine.call("POST", `/api/session/${text}/compact`, {})
    await engine.settled(text)
    turns.compaction = { requests: model.requests.length - before - (model.requests.length > before ? 1 : 0), error: compact.status < 300 ? undefined : JSON.stringify(compact.json) }
    const compacted = model.requests.length
    const generated = await engine.call("POST", `/api/session/${text}/generate`, { prompt: "say something" })
    turns.generate = { requests: model.requests.length - compacted, reply: JSON.stringify(generated.json).slice(0, 120) }
    await turn("hook answers by itself", "SEAM-DIRECT")
    await turn("hook changes the request body", "SEAM-REWRITE")
    const rewritten = model.requests.at(-1)?.text.includes("SEAM-REWRITTEN") ?? false
    await turn("hook changes the response body", "SEAM-SWAP")
    await turn("refused with 401", "SEAM-401")
    await interrupted("cancel in the stream", "SEAM-HOLD")
    await interrupted("cancel before the headers", "SEAM-SILENT")
    // A session nobody named asks for a title beside its first answer.
    const untitled = model.requests.length
    const id = (await engine.call("POST", "/api/session", { location: { directory: engine.workspace }, model: platform, agent: "codepuppy-ask" })).json.data.id as string
    await engine.prompt(id, "name me")
    await engine.settled(id)
    for (let tries = 0; tries < 50 && model.requests.length - untitled < 2; tries++) await Bun.sleep(20)
    turns["text and title"] = { requests: model.requests.length - untitled, ...(await reply(id)) }
    const lines = (prefix: string) => engine.log.flatMap((line) => line.split("\n")).filter((line) => line.startsWith(prefix)).map((line) => JSON.parse(line.slice(prefix.length)))
    return { runtime: engine.ready, turns, rewritten, requests: model.requests.length, seam: lines("SEAM "), hooks: lines("HOOK ") }
  } finally {
    await stop(engine)
    model.close()
  }
}
const stop = async (engine: ManagedEngine) => { const code = await engine.stop(); if (code !== 0) console.log("the engine ended with", code) }

const box = sandbox()
try {
  const builds = { official: undefined, relay: join(import.meta.dir, "stand-in-relay.ts"), refuse: join(import.meta.dir, "stand-in-refuse.ts") }
  const results: Record<string, Awaited<ReturnType<typeof drive>>> = {}
  await Promise.all(Object.entries(builds).map(async ([name, plugin]) => {
    const built = buildEngine(join(box.path, name, "engine"), plugin)
    if (!built.ok) throw new Error(`${name} does not build:\n${built.output.slice(-3000)}`)
    results[name] = await drive(await hostFiles(join(box.path, name, "engine"), join(box.path, name, "host")), join(box.path, name, "root"))
  }))
  const { official, relay, refuse } = results as Record<"official" | "relay" | "refuse", Awaited<ReturnType<typeof drive>>>
  const { url: _, ...runtime } = official.runtime
  const streamed = relay.seam.filter((line) => line.op === "stream")
  const checks = {
    "the relay changes nothing": JSON.stringify(official.turns) === JSON.stringify(relay.turns),
    // One more passed there than was sent: the one a hook answered.
    "every request of the engine passed the seam": streamed.length === relay.requests + 1 && ["primary", "generate", "title", "compaction"].every((kind) => relay.hooks.some((line) => line.kind === kind)),
    "nothing is sent when the seam refuses": refuse.requests === 0,
    "each step is one request": official.turns.text!.requests === 1 && official.turns["tool and next step"]!.requests === 2,
    "a hook that answers by itself sends nothing": official.turns["hook answers by itself"]!.requests === 0 && official.turns["hook answers by itself"]!.reply === "answered by the hook",
    "a hook changes the request body": official.rewritten,
    "a hook changes the response body": official.turns["hook changes the response body"]!.reply === "answer changed by the hook",
    "a cancelled step hangs up": official.turns["cancel in the stream"]!.hungUp === true && official.turns["cancel before the headers"]!.hungUp === true,
  }
  const evidence = {
    schema: 1, task: "T07", engine: runtime, node: NODE.replace(/^.*\/\.cache/, "~/.cache"), checks,
    turns: { official: official.turns, relay: relay.turns, refuse: refuse.turns },
    requestsThatReachedTheModel: { official: official.requests, relay: relay.requests, refuse: refuse.requests },
    atTheSeam: relay.seam, hooks: official.hooks,
  }
  if (process.argv[2]) writeFileSync(process.argv[2], JSON.stringify(evidence, null, 2).replaceAll(box.path, "<sandbox>").replaceAll(repo, "<repo>") + "\n")
  else console.log(JSON.stringify(evidence, null, 1))
  for (const [name, ok] of Object.entries(checks)) console.log(ok ? "ok  " : "FAIL", name)
  process.exitCode = Object.values(checks).every(Boolean) ? 0 : 1
} finally {
  if (!process.env.KEEP) box.remove()
}
