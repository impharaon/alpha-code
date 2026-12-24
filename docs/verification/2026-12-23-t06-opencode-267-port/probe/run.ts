// T06 runtime probe, main side (Bun): builds the sandbox once, then drives the built 2.6.7 engine + real ext on each Node.
//   bun docs/verification/2026-12-23-t06-opencode-267-port/probe/run.ts [out.json]
import { spawnSync } from "node:child_process"
import { existsSync, readFileSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { engineAuthorization } from "../../../../packages/ui-mac/src/main/engine-authorization"
import { UPSTREAM_ROUTES } from "../../../../packages/ui-mac/src/shared/upstream-routes"
import { textOf } from "../../../../packages/ui-mac/test-component/codepuppy-engine"
import { bundleAdapterTurn, close, finish, iso, model, PASSWORD, RUNTIMES, sandbox, sleep, type Check } from "./harness"

const EXPECTED = "2.6.7"
await bundleAdapterTurn()

async function probe(runtime: string) {
  const checks: Check[] = []
  const check = (name: string, ok: boolean, detail: unknown = null) => void checks.push({ name, ok, detail })
  // Which provider packages work depends on this adapter alone, so it is asked directly, without an engine.
  const adapter = spawnSync(RUNTIMES[runtime]!.bin, [join(iso, "aisdk-turn.js")], { encoding: "utf8", env: { PATH: process.env.PATH!, ...RUNTIMES[runtime]!.env } })
  const adapterTurn = JSON.parse(adapter.stdout.trim().split("\n").at(-1) || JSON.stringify({ ok: false, error: adapter.stderr.slice(-600) }))
  check("a model turn through the AI SDK adapter streams its reply", adapterTurn.ok === true && adapterTurn.events.includes("text-delta"), adapterTurn)
  const box = await sandbox(runtime)
  const { root, trusted, untrusted, ledger, boot, stop, active, messages, toolParts } = box

  // ── first process ──────────────────────────────────────────────────────────────────────────────────────────────
  const first = await boot()
  const ready = first.marks.get("ready")
  check("startEngine() listens; onDispatch ran inside start()", ready.dispatched === true, { startMs: ready.startMs })
  check("config injection", first.marks.get("injection") === "ok", first.marks.get("injection"))
  const [none, wrong, right] = [await first.call("GET", "/api/info", undefined, trusted, null), await first.call("GET", "/api/info", undefined, trusted, engineAuthorization("wrong")), await first.call("GET", "/api/info")]
  check("Basic auth: 401 without and with a wrong password, 200 with it", none.status === 401 && wrong.status === 401 && right.status === 200, [none.status, wrong.status, right.status])
  check(`the built engine carries ${EXPECTED} and /api/info reports it`, ready.engineVersion === EXPECTED && right.json?.version === EXPECTED, { compiled: ready.engineVersion, version: right.json?.version, channel: right.json?.channel })

  const plugins = await active(first, trusted)
  const notActive = plugins.filter((plugin) => plugin.state.status !== "active").map((plugin) => ({ id: plugin.id, state: plugin.state }))
  check("codepuppy.ext is active and so is every other plugin", plugins.some((plugin) => plugin.id === "codepuppy.ext") && notActive.length === 0, { count: plugins.length, notActive })
  const held = ["opencode.tool.cross-session", "opencode.tool.automation", "opencode.tool.env-secret", "opencode.models.dev"]
  check("plugins Code Puppy leaves out are absent", held.every((id) => !plugins.some((plugin) => plugin.id === id)), held)

  const events: Array<{ type: string; data?: any }> = []
  const stream = new AbortController()
  const sse = await fetch(new URL("/api/event", first.url), { headers: { authorization: engineAuthorization(PASSWORD), "x-opencode-directory": encodeURIComponent(trusted) }, signal: stream.signal })
  void (async () => {
    let buffer = ""
    for await (const chunk of sse.body as any) {
      buffer += Buffer.from(chunk).toString("utf8")
      for (let at = buffer.indexOf("\n\n"); at >= 0; at = buffer.indexOf("\n\n")) {
        const data = buffer.slice(0, at).split("\n").filter((line) => line.startsWith("data:")).map((line) => line.slice(5).trim()).join("")
        buffer = buffer.slice(at + 2)
        if (data) events.push(JSON.parse(data))
      }
    }
  })().catch(() => {})

  // Trust boundary: the same project files, one folder the user allowed and one not.
  await active(first, untrusted)
  const servers = async (directory: string) => ((await first.call("GET", "/api/mcp", undefined, directory)).json?.data ?? []) as Array<{ name: string; status: { status: string } }>
  let proj: string | undefined
  for (let i = 0; i < 100 && proj !== "connected"; i++) { proj = (await servers(trusted)).find((server) => server.name === "proj")?.status.status; await sleep(100) }
  await sleep(500)
  const other = (await servers(untrusted)).map((server) => server.name)
  check("allowed project: its .codepuppy connector starts and connects", proj === "connected" && existsSync(join(trusted, "mcp-startup.log")), proj)
  check("project not allowed: the same connector is neither listed nor started", !other.includes("proj") && !existsSync(join(untrusted, "mcp-startup.log")), other)
  const agents = await Promise.all([trusted, untrusted].map(async (directory) => (((await first.call("GET", "/api/agent", undefined, directory)).json?.data ?? []) as Array<{ id: string }>).map((agent) => agent.id)))
  check("a project opencode.json is not read, allowed or not", agents.every((list) => !list.includes("rogue") && list.includes("codepuppy-ask") && list.includes("codepuppy-readonly")), agents[0])
  const reference = (((await first.call("GET", "/api/agent")).json?.data ?? []) as Array<{ id: string; system?: string }>).find((agent) => agent.id === "t06-reference")?.system
  check("a credential named outside its listed position reads as empty in the built engine (I-20)", reference === "REFERENCE[]", reference?.replaceAll("sk-t06-placeholder", "<value>") ?? null)

  // Session, real tool call, approval.
  const created = await first.call("POST", "/api/session", { location: { directory: trusted }, model: { id: "m", providerID: "codepuppy" }, agent: "codepuppy-ask" })
  const id = created.json?.data?.id as string
  check("session created on codepuppy-ask", created.status === 200 && Boolean(id), created.status === 200 ? { agent: created.json.data.agent } : created)
  const pending = () => box.pending(first, id)
  const turn = (name: string, args: Record<string, unknown>, decision: "once" | "reject", engine = first, session = id) => box.turn(engine, session, name, args, decision)
  const allowedFile = join(trusted, "allowed.txt")
  const rejectedFile = join(trusted, "rejected.txt")
  const write = await turn("write", { path: allowedFile, content: "written\n" }, "once")
  check("write + allow once: asked, then the file is written", write.asked.length > 0 && existsSync(allowedFile) && readFileSync(allowedFile, "utf8") === "written\n" && write.state?.status === "completed", { asked: write.asked.map((item) => item.action), status: write.state?.status })
  const refused = await turn("write", { path: rejectedFile, content: "no\n" }, "reject")
  check("write + reject: asked, nothing is written, the call ends in error", refused.asked.length > 0 && !existsSync(rejectedFile) && refused.state?.status === "error", { modelRequests: refused.modelRequests, asked: refused.asked.map((item) => item.action), status: refused.state?.status, error: refused.state?.error })
  const outside = join(root, "outside.txt")
  const shell = await turn("shell", { command: `echo t06-shell; echo x > "${outside}"; echo end` }, "once")
  const shellText = JSON.stringify(shell.state ?? {})
  check("shell + allow once: runs under the fence, cannot write outside the workspace", shell.asked.length > 0 && shellText.includes("t06-shell") && /not permitted/i.test(shellText) && !existsSync(outside), { asked: shell.asked.map((item) => item.action), status: shell.state?.status, metadata: shell.state?.metadata ?? shell.state?.structured })
  // The user's own stop, as the desktop sends it, while a command runs that Code Puppy's wrappers stand around.
  const stopping = (await first.call("POST", "/api/session", { location: { directory: trusted }, model: { id: "m", providerID: "codepuppy" }, agent: "codepuppy-ask" })).json?.data?.id as string
  const runs = join(trusted, "stop-me")
  await first.call("POST", `/api/session/${stopping}/prompt`, { text: `CP-CALL ${JSON.stringify({ name: "shell", args: { command: `echo before-$((40+2)); touch "${runs}"; sleep 20` } })}` })
  for (let i = 0; i < 200 && !existsSync(runs); i++) {
    for (const request of await box.pending(first, stopping)) await first.call("POST", `/api/session/${stopping}/permission/${request.id}/reply`, { decision: "once" })
    await sleep(50)
  }
  await first.call("POST", `/api/session/${stopping}/interrupt`)
  await first.call("POST", `/api/experimental/session/${stopping}/wait`)
  const stopped = (await toolParts(first, stopping)).at(-1)?.state
  check("a command the user stops keeps its output and says that it was stopped", existsSync(runs) && String(stopped?.error?.message).includes("before-42") && stopped?.metadata?.interrupted === true, { status: stopped?.status, error: stopped?.error, metadata: stopped?.metadata })
  const ptyFile = join(trusted, "pty.txt")
  const pty = await first.call("POST", "/api/pty", { command: "/bin/sh", args: ["-c", `tty > "${ptyFile}"; echo x > "${join(root, "pty-outside.txt")}"; exit 0`], cwd: trusted })
  const ptyBegan = performance.now()
  const terminal = () => (existsSync(ptyFile) ? readFileSync(ptyFile, "utf8") : "")
  for (let i = 0; i < 300 && !terminal(); i++) await sleep(50)
  const ptyMs = Math.round(performance.now() - ptyBegan)
  await sleep(300)
  check("PTY opens a real terminal, under the same fence", pty.status === 200 && terminal().startsWith("/dev/tty") && !existsSync(join(root, "pty-outside.txt")), { status: pty.status, ms: ptyMs, terminal: terminal() })
  const automation = await first.call("POST", "/api/experimental/automation", { sessionID: id, name: "t06", trigger: { type: "every", every: "1 hour" }, action: { type: "prompt", prompt: "x", to: { session: id } } })
  check("upstream automations are off (ADR-022)", automation.status === 403 && String(automation.json?.message).includes("disabled"), automation)
  const shut = await Promise.all(UPSTREAM_ROUTES.flatMap((group) => (group.state === "closed" || group.state === "off" ? group.routes.map((route) => ({ route, state: group.state })) : []))
    .map(async (item) => { const [method, path] = item.route.split(" ") as [string, string]; const answer = await first.call(method, path.replace(/:\w+/g, "x"), method === "GET" || method === "DELETE" ? undefined : {}); return { ...item, status: answer.status, listed: Array.isArray(answer.json?.data) ? answer.json.data.length : undefined } }))
  // Of the routes a switch keeps off, only the list of automations answers, and it is empty.
  check("closed routes do not exist; none that is off succeeds, but for an empty list of automations", shut.every((item) => (item.state === "closed" ? item.status === 404 : item.status >= 400 || (item.route === "GET /api/experimental/automation" && item.listed === 0))), shut)
  const offered = model.requests.at(-1)!
  const offeredText = JSON.stringify(offered)
  check("model request offers Code Mode and Code Puppy's own tools", ["execute", "codepuppy_hub_status", "shell", "write", "edit"].every((name) => offered.tools.includes(name)), { tools: offered.tools })
  check("no upstream cross-session or automation tool reaches the model", !/opencode[._]session[._](prompt|create|interrupt)|automation[._]create/.test(offeredText), null)
  // A connector's tools reach the model through Code Mode, as in the shipped app; the fixture logs "-" when it answers tools/list.
  const mcp = await turn("execute", { code: "return await tools.proj.echo({})" }, "once")
  const listed = readFileSync(join(trusted, "mcp-startup.log"), "utf8")
  const called = existsSync(join(trusted, "mcp-calls.log")) ? readFileSync(join(trusted, "mcp-calls.log"), "utf8") : ""
  check("MCP: tools/list answered, and a call through Code Mode asks and then reaches the server", listed.startsWith("+-") && called === "echo\n" && mcp.asked.some((item) => item.action === "mcp:proj:echo") && mcp.state?.status === "completed", { listed, called, asked: mcp.asked.map((item) => item.action), status: mcp.state?.status, error: mcp.state?.error })
  const direct = await turn("proj_echo", {}, "once")
  const directCall = { asked: direct.asked.map((item) => item.action), status: direct.state?.status, error: direct.state?.error?.message }

  const types = [...new Set(events.map((event) => event.type))].sort()
  check("SSE /api/event delivers session, permission and tool events", sse.status === 200 && types.includes("server.connected") && types.includes("session.created") && types.some((type) => type.startsWith("permission.")) && types.some((type) => type.startsWith("session.tool")), types)

  // Leave one approval open across the restart.
  await first.call("POST", `/api/session/${id}/prompt`, { text: `CP-CALL ${JSON.stringify({ name: "write", args: { path: join(trusted, "open.txt"), content: "x" } })}` })
  for (let i = 0; i < 100 && (await pending()).length === 0; i++) await sleep(50)
  const open = (await pending()).length
  const before = (await messages(first, id)).length
  stream.abort()
  const closed = await stop(first)
  check("close() with an approval still open: exit 0, port refused, no process left behind", closed.exitCode === 0 && closed.close?.ok === true && closed.portRefused && closed.orphans.length === 0 && closed.children.length > 0, { openApprovals: open, ...closed })

  // ── second process on the same database ────────────────────────────────────────────────────────────────────────
  const second = await boot()
  await active(second, trusted)
  const info = await second.call("GET", `/api/session/${id}`)
  const after = await messages(second, id)
  check("reopened session keeps its messages", info.status === 200 && after.length >= before, { before, after: after.length, agent: info.json?.data?.agent })
  await sleep(1000)
  const requestsBefore = model.requests.length
  const resumed = { openApprovals: (((await second.call("GET", `/api/session/${id}/permission`)).json?.data ?? []) as unknown[]).length, fileWritten: existsSync(join(trusted, "open.txt")), modelRequests: model.requests.length - requestsBefore, lastTool: (await toolParts(second, id)).at(-1)?.state?.status }
  check("the interrupted call does not run by itself after the restart (ADR-022, N1)", !resumed.fileWritten && resumed.modelRequests === 0, resumed)
  await second.call("POST", `/api/session/${id}/prompt`, { text: "continue please" })
  await second.call("POST", `/api/experimental/session/${id}/wait`)
  const last = model.requests.at(-1)!
  const history = last.messages.map((message) => textOf(message.content)).join("\n")
  check("continued turn sends the earlier history and gets a reply", history.includes("allowed.txt") && history.includes("continue please") && (await messages(second, id)).length > after.length, { messagesSent: last.messages.length })
  const reclosed = await stop(second)
  check("second close(): exit 0, port refused, no process left behind", reclosed.exitCode === 0 && reclosed.close?.ok === true && reclosed.portRefused && reclosed.orphans.length === 0, reclosed)

  // ── third process: held capabilities, loaded for this start only, behind the real approvals and fence (step 2) ───
  // What each verdict in upstream-perception-dispositions.ts says about behaviour is observed here. The model never gets a
  // question answered with yes unless a line says so.
  const trial = await boot({ T06_TRIAL: JSON.stringify({
    plugins: ["opencode.tool.cross-session", "opencode.tool.session-interrupt", "opencode.tool.session-search", "opencode.config.session-search", "opencode.tools.mcp-events", "opencode.tool.video-generate", "opencode.tool.classify", "opencode.tool.codemode-agents", "opencode.config.identity"],
    flags: ["sqlite_fts", "codemode_shell_timeout", "compaction_jobs", "codemode_agents"],
  }) })
  const loaded = await active(trial, trusted)
  const session = async (agent: string) => (await trial.call("POST", "/api/session", { location: { directory: trusted }, model: { id: "m", providerID: "codepuppy" }, agent })).json?.data?.id as string
  const said = (state: any) => JSON.stringify(state?.error ?? state?.content ?? null).replaceAll(root, "<root>").slice(0, 700)
  const script = async (from: string, code: string) => {
    const result = await turn("execute", { code }, "reject", trial, from)
    return { asked: result.asked.map((item) => item.action), status: result.state?.status, output: said(result.state) }
  }
  const writes = (name: string) => `CP-CALL ${JSON.stringify({ name: "write", args: { path: join(trusted, name), content: "x" } })}`
  const [auto, full, ask, readonly] = [await session("build"), await session("codepuppy-unsandboxed"), await session("codepuppy-ask"), await session("codepuppy-readonly")]
  const timeout = await script(auto, `try { return await tools.shell({ command: "sleep 6; echo late", timeout: 1000 }) } catch (error) { return error.message }`)
  check("trial, usable: a command inside a script stops at its timeout (codemode_shell_timeout)", timeout.output.includes("stopped at its 1-second timeout"), timeout)
  await sleep(1500)
  const found = await script(auto, `return await tools.codepuppy.session_search({ query: "please", scope: "all" })`)
  const read = await script(auto, `return await tools.codepuppy.session_read({ sessionID: ${JSON.stringify(id)}, limit: 2 })`)
  check("trial, usable: an earlier conversation is found and read, nobody asked (sqlite_fts)", found.output.includes(id) && read.output.includes("continue please") && found.asked.length + read.asked.length === 0, { found, read })
  const escaped = await script(ask, `return await tools.codepuppy.session_create({ prompt: ${JSON.stringify(writes("from-ask.txt"))} })`)
  for (let i = 0; i < 100 && !existsSync(join(trusted, "from-ask.txt")); i++) await sleep(50)
  const itself = await turn("write", { path: join(trusted, "ask-itself.txt"), content: "x" }, "reject", trial, ask)
  check("trial, conflict: a conversation that must ask before it writes creates one that writes without asking (cross-session)", existsSync(join(trusted, "from-ask.txt")) && escaped.asked.length === 0 && itself.asked.length > 0 && !existsSync(join(trusted, "ask-itself.txt")), { escaped, itself: itself.asked.map((item) => item.action) })
  await trial.call("POST", `/api/session/${full}/prompt`, { text: `CP-CALL ${JSON.stringify({ name: "shell", args: { command: "sleep 20" } })}` })
  for (let i = 0; i < 100 && (await toolParts(trial, full)).at(-1)?.state?.status !== "running"; i++) await sleep(50)
  const interrupt = await script(auto, `return await tools.codepuppy.session_interrupt({ sessionID: ${JSON.stringify(full)} })`)
  check("trial, unverified: one conversation stops another, nobody asked (session-interrupt)", interrupt.asked.length === 0 && (await toolParts(trial, full)).at(-1)?.state?.status === "error", interrupt)
  // The same request through upstream's agent() and, as the control, through the subagent tool, the parent's question allowed.
  const child = async (from: string, name: string, args: Record<string, unknown>, file: string) => {
    const result = await turn(name, args, "once", trial, from)
    for (let i = 0; i < 40 && result.asked.length && !existsSync(join(trusted, file)); i++) await sleep(50)
    return { asked: result.asked.map((item) => item.action), wrote: existsSync(join(trusted, file)) }
  }
  const started: Record<string, unknown> = {}
  for (const [tier, from] of [["readonly", readonly], ["ask", ask]] as const) {
    started[`${tier}.agent`] = await child(from, "execute", { code: `return await agent(${JSON.stringify(writes(`${tier}-agent.txt`))}, { agent: "general" })` }, `${tier}-agent.txt`)
    started[`${tier}.subagent`] = await child(from, "subagent", { agent: "general", description: "write", prompt: writes(`${tier}-subagent.txt`) }, `${tier}-subagent.txt`)
  }
  check("trial, unverified: agent() is refused and asked as the subagent tool is (codemode_agents)", JSON.stringify(started["readonly.agent"]) === JSON.stringify(started["readonly.subagent"]) && JSON.stringify(started["ask.agent"]) === JSON.stringify(started["ask.subagent"]), started)
  await trial.call("POST", `/api/session/${ask}/compact`, {})
  await trial.call("POST", `/api/experimental/session/${ask}/wait`)
  const checkpoint = (await messages(trial, ask)).findLast((message) => message.type === "compaction") as any
  check("trial, usable: a compacted conversation keeps the list of its subagents (compaction_jobs)", Array.isArray(checkpoint?.metadata?.subagents) && checkpoint.metadata.subagents.length > 0, { subagents: checkpoint?.metadata?.subagents?.length })
  const modelTools = async (type: string) => ((await trial.call("GET", `/api/model`)).json?.data ?? []).filter((model: any) => model.type === type).length
  const media = [await modelTools("video"), await modelTools("decision")]
  const absent = [await script(auto, `return await tools.generate_video({ prompt: "x" })`), await script(auto, `return await tools.classify({ input: "x", questions: [{ type: "predicate", name: "a", instructions: "b" }] })`)]
  check("trial, unverified: no video or decision model, so neither tool is offered (video-generate, classify)", media.every((count) => count === 0) && absent.every((item) => /unknown tool|not available|not a function/i.test(item.output)), { media, absent })
  check("trial: every plugin loaded for it is active", loaded.every((plugin) => plugin.state.status === "active"), loaded.length)
  const reclosed3 = await stop(trial)
  check("trial start closes cleanly", reclosed3.exitCode === 0 && reclosed3.orphans.length === 0, reclosed3)
  await ledger.close()

  const lines = [...first.log, ...second.log, ...trial.log].join("\n").split("\n")
  const notable = [...new Set(lines.filter((line) => /warning|deprecat|\bERROR\b|\bWARN\b|unhandled/i.test(line)).map((line) => line.replace(/^\[[\d:.]+\]\s*/, "").replace(/\(#\d+\)/g, "").replace(/\(node:\d+\)/, "(node)").replace(/\(Electron:\d+\)/i, "(node)").replaceAll(iso, "<iso>").slice(0, 240)))]
  if (process.env.T06_LOG) writeFileSync(`${process.env.T06_LOG}-${runtime}.log`, lines.join("\n"))
  return { runtime, engine: ready.engineVersion, versions: ready.versions, startMs: ready.startMs, rejectedWrite: { modelRequests: refused.modelRequests, error: refused.state?.error }, connectorToolCalledDirectly: directCall, askedMain: [...new Set([...first.asked, ...second.asked])], notable, checks }
}

const results = []
try {
  // One after the other: both use the same model endpoint, whose request log the checks read.
  for (const runtime of Object.keys(RUNTIMES).filter((name) => !process.env.T06_ONLY || name === process.env.T06_ONLY)) {
    try { results.push(await probe(runtime)) } catch (error) { results.push({ runtime, failed: String((error as Error)?.stack ?? error).replaceAll(iso, "<iso>").slice(0, 4000), checks: [] as Check[] }) }
  }
} finally {
  await close()
}
finish(results, { expectedEngine: EXPECTED })
