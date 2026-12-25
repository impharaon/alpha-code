// #2000 F9 (owner 2026-12-08:「这个使用到才启动」): a local connector the engine has run before waits for its first use instead of
// starting when its folder loads. Waiting must look the same as running to everything that reads connectors: the tool registry the
// model is offered, the prompt slash commands, and the status the desktop shows — none of them is mocked here. A real engine with the
// real ext, main's one connector convergence (the harness exposes the instance main would use) and a real stdio MCP server that logs
// every launch ("+") and every answered tools/list ("-").
//   · after a rebuild its tools and its prompt command are offered without starting it;
//   · enabling it after it was off at startup tells the desktop (an `mcp.status.changed` event), still without starting it;
//   · turning it off or uninstalling it before it started takes its tools away;
//   · off → on of a waiting connector starts nothing;
//   · 重连 restarts it, whether it is waiting or connected;
//   · when its first start fails, its tools and its prompt command are taken away (Codex R3 #1).
// Every case starts from a connector learned in its own engine (never seen ⇒ it runs once to learn its listing) with its own launch
// environment, so the remembered listing shared by the subprocess's engines is never another case's.
// This file runs in its own `bun test` subprocess from engine-cases.test.ts; HOME / XDG are in a temporary sandbox.
import { afterAll, beforeAll, expect, test } from "bun:test"
import fs from "node:fs"
import path from "node:path"
import { assertEngineSandboxed, engineSandbox } from "../../../ext/test-fixtures/engine-sandbox"
import { codepuppyEngine, MCP_FIXTURE, probe, scriptedModel, type Running } from "../../test-component/codepuppy-engine"
import { setInstallStateByKey } from "./ext-install-planner"
import { uninstallPackageV1 } from "./ext-package-uninstall"
import { createEngineClient } from "../renderer/services/engine-client"
import { createMcpControl } from "../renderer/services/engine-mcp-signin"

const sandbox = engineSandbox()
const model = scriptedModel()

beforeAll(async () => {
  await assertEngineSandboxed(sandbox)
})
afterAll(() => {
  model.stop()
})

async function until(check: () => boolean | Promise<boolean>, failure: string, ms = 30_000) {
  for (const end = Date.now() + ms; !(await check()); await Bun.sleep(50)) if (Date.now() > end) throw new Error(failure)
}

const marks = (log: string, mark: "+" | "-") => (fs.existsSync(log) ? [...fs.readFileSync(log, "utf8")].filter((item) => item === mark).length : 0)

/** The engine's remembered listings (Global.state, imported once an engine has published its paths). */
async function remembered(tool: string) {
  const { Global } = await import("@opencode/util/global")
  const file = path.join(Global.Path.state, "mcp-listings.json")
  try {
    return JSON.stringify(JSON.parse(fs.readFileSync(file, "utf8"))).includes(tool)
  } catch {
    return false
  }
}

const offered = async (tool: string) => ((await probe().ctx.tool.list()) as Array<{ name: string }>).some((item) => item.name.endsWith(tool))

const setState = async (name: string, state: "enabled" | "disabled") =>
  expect(
    await setInstallStateByKey(
      { type: "mcp", name, scope: "global", state },
      { advisoryGate: () => ({ allowed: true }), resolveEntry: async () => null, resolvePackage: async () => { throw Error("not a catalog package") } },
    ),
  ).toEqual({ ok: true })

/** What the desktop reads for its connector list (the renderer's MCP control over the engine's own origin). */
const desktopStatus = async (engine: Running, directory: string, name: string) =>
  (await createMcpControl(createEngineClient({ type: "http", http: { url: new URL(engine.url).origin } }, { fetch: ((input, init) => engine.fetch(new Request(input, init))) as typeof fetch }).api).list(directory))[name]

type Connector = { name: string; tool: string; log: string; server: string; host: ReturnType<typeof codepuppyEngine> }

/** A connector this subprocess's engine has run once, so its listing is remembered; its engine is closed again. */
async function learned(name: string): Promise<Connector> {
  const directory = path.join(sandbox.root, `${name}-connector`)
  fs.mkdirSync(directory, { recursive: true })
  const tool = `${name.replaceAll("-", "_")}_lookup`
  const tools = path.join(directory, "tools.json")
  fs.writeFileSync(tools, JSON.stringify([{ name: tool, description: "look it up", inputSchema: { type: "object", properties: {} } }]))
  const log = path.join(directory, "startup.log")
  // The installed program the connector runs; a case can break it later without changing how it is launched.
  const server = path.join(directory, "server.ts")
  fs.writeFileSync(server, `await import(${JSON.stringify(MCP_FIXTURE)})\n`)
  const host = codepuppyEngine({
    sandbox, name, modelBaseURL: model.baseURL,
    mcp: { [name]: { type: "local", command: [process.execPath, server], environment: { CODEPUPPY_MCP_TOOLS_FILE: tools, CODEPUPPY_MCP_SERVES_EXTRAS: "1", CODEPUPPY_MCP_STARTUP_LOG: log } } },
  })
  const engine = await host.start()
  try {
    await until(() => remembered(tool), `${name}: its first run left no remembered listing`, 30_000)
  } finally {
    await engine.close()
  }
  expect(marks(log, "+")).toBe(1)
  return { name, tool, log, server, host }
}

/** The SSE stream the desktop subscribes to, collected from its first frame on. */
async function events(engine: Running, type: string) {
  const response = await fetch(`${engine.url}/api/event?types=${type}`, { headers: { authorization: engine.authorization, accept: "text/event-stream" } })
  expect(response.status).toBe(200)
  const seen: Array<{ type?: string; data?: { server?: string } }> = []
  const reader = response.body!.getReader()
  const decoder = new TextDecoder()
  let buffer = ""
  const reading = (async () => {
    for (;;) {
      const next = await reader.read().catch(() => undefined)
      if (!next || next.done) return
      buffer += decoder.decode(next.value, { stream: true })
      for (let index = buffer.indexOf("\n\n"); index >= 0; index = buffer.indexOf("\n\n")) {
        const data = buffer.slice(0, index).split("\n").filter((line) => line.startsWith("data:")).map((line) => line.slice(5).trim()).join("")
        buffer = buffer.slice(index + 2)
        if (data) seen.push(JSON.parse(data))
      }
    }
  })()
  await until(() => seen.length > 0, "the event stream never connected", 30_000)
  return { seen, close: async () => { await reader.cancel().catch(() => undefined); await reading } }
}

test("#2000 after a rebuild, a connector waiting for its first use offers its tools to the model and its prompt as a slash command, without starting", async () => {
  const connector = await learned("fu-offer")
  const engine = await connector.host.start()
  try {
    await until(() => offered(connector.tool), "its remembered tools never reached the tool registry the model is offered")
    const commands = async () => ((await engine.send("GET", "/api/command")).json?.data ?? []) as Array<{ name: string }>
    await until(async () => (await commands()).some((command) => command.name === `${connector.name}:summarize`), "its remembered prompt never became a slash command")
    expect(marks(connector.log, "+")).toBe(1)
  } finally {
    await engine.close()
  }
}, 120_000)

test("#2000 enabling a remembered connector that was off at startup tells the desktop its new status, still without starting it", async () => {
  const connector = await learned("fu-status")
  await setState(connector.name, "disabled")
  const engine = await connector.host.start()
  const directory = connector.host.projectDirectory
  try {
    await engine.converge!([connector.name]) // after the startup round
    expect(await desktopStatus(engine, directory, connector.name)).toEqual({ status: "disabled" })
    const stream = await events(engine, "mcp.status.changed")
    try {
      await setState(connector.name, "enabled")
      await engine.converge!([connector.name])
      await until(() => stream.seen.some((event) => event.type === "mcp.status.changed" && event.data?.server === connector.name), "the desktop was never told the connector is on")
    } finally {
      await stream.close()
    }
    expect(await desktopStatus(engine, directory, connector.name)).toEqual({ status: "connected" })
    await until(() => offered(connector.tool), "its remembered tools never reached the tool registry")
    expect(marks(connector.log, "+")).toBe(1)
  } finally {
    await engine.close()
  }
}, 120_000)

test("#2000 turning off or uninstalling a connector before its first use takes its tools away from the model", async () => {
  const connector = await learned("fu-remove")
  const engine = await connector.host.start()
  const directory = connector.host.projectDirectory
  try {
    // A turn reads the whole tool catalog before it runs, so its tools are in the registry here however they were announced;
    // what this case proves is that they leave.
    const session = (await engine.send("POST", "/api/session", { location: { directory }, model: { id: "m", providerID: "codepuppy" } })).json.data.id as string
    await engine.send("POST", `/api/session/${session}/prompt`, { text: "hello" })
    await engine.send("POST", `/api/experimental/session/${session}/wait`)
    await until(() => offered(connector.tool), "its remembered tools never reached the tool registry")

    await setState(connector.name, "disabled")
    await engine.converge!([connector.name])
    await until(async () => !(await offered(connector.tool)), "turning it off left its tools with the model")

    await setState(connector.name, "enabled")
    await engine.converge!([connector.name])
    await until(() => offered(connector.tool), "turning it on again did not offer its tools")
    expect(await uninstallPackageV1(`mcp:${connector.name}`, {})).toMatchObject({ ok: true })
    await engine.converge!([connector.name])
    await until(async () => !(await offered(connector.tool)), "uninstalling it left its tools with the model")
    expect(await desktopStatus(engine, directory, connector.name)).toBeUndefined()
    expect(marks(connector.log, "+")).toBe(1)
  } finally {
    await engine.close()
  }
}, 120_000)

test("#2000 turning a connector waiting for its first use off and on again starts nothing", async () => {
  const connector = await learned("fu-toggle")
  const engine = await connector.host.start()
  const directory = connector.host.projectDirectory
  try {
    await engine.converge!([connector.name]) // after the startup round
    await setState(connector.name, "disabled")
    await engine.converge!([connector.name])
    expect(await desktopStatus(engine, directory, connector.name)).toEqual({ status: "disabled" })
    await setState(connector.name, "enabled")
    await engine.converge!([connector.name])
    await until(() => offered(connector.tool), "turning it on again did not offer its tools")
    expect(await desktopStatus(engine, directory, connector.name)).toEqual({ status: "connected" })
    expect(marks(connector.log, "+")).toBe(1)
  } finally {
    await engine.close()
  }
}, 120_000)

test("#2000 重连 restarts a connector, whether it waits for its first use or is connected", async () => {
  const connector = await learned("fu-restart")
  const engine = await connector.host.start()
  try {
    await engine.converge!([connector.name]) // after the startup round
    expect(marks(connector.log, "+")).toBe(1)
    await engine.converge!([connector.name], undefined, { restart: true })
    await until(() => marks(connector.log, "-") === 2, "重连 did not start the waiting connector")
    await engine.converge!([connector.name], undefined, { restart: true })
    await until(() => marks(connector.log, "-") === 3, "重连 did not restart the connected connector")
    expect(marks(connector.log, "+")).toBe(3)
  } finally {
    await engine.close()
  }
}, 120_000)

// Codex R3 #1: red on d48195b010 — the failed start published only its status, so the registry and the slash commands kept
// offering the remembered lists the connector no longer has.
test("#2000 when the first start of a connector waiting for its first use fails, its tools and its prompt command are taken away", async () => {
  const connector = await learned("fu-broken")
  const engine = await connector.host.start()
  const directory = connector.host.projectDirectory
  const command = `${connector.name}:summarize`
  const commands = async () => (((await engine.send("GET", "/api/command")).json?.data ?? []) as Array<{ name: string }>).map((item) => item.name)
  try {
    await engine.converge!([connector.name]) // after the startup round
    await until(() => offered(connector.tool), "its remembered tools never reached the tool registry")
    await until(async () => (await commands()).includes(command), "its remembered prompt never became a slash command")
    const stream = await events(engine, "mcp.resources.changed")
    try {
      // The program it runs is gone (as when its runtime was removed): it exits before the handshake.
      fs.writeFileSync(connector.server, `process.stderr.write("python3: command not found\\n")\nprocess.exit(3)\n`)
      await engine.converge!([connector.name], undefined, { restart: true })
      await until(async () => (await desktopStatus(engine, directory, connector.name))?.status === "failed", "its first start did not fail")
      await until(async () => !(await offered(connector.tool)), "the failed connector's tools stayed with the model")
      await until(async () => !(await commands()).includes(command), "the failed connector's prompt stayed a slash command")
      await Bun.sleep(300)
      expect(stream.seen.filter((event) => event.type === "mcp.resources.changed" && event.data?.server === connector.name)).toHaveLength(1)
    } finally {
      await stream.close()
    }
    expect(marks(connector.log, "+")).toBe(1)
  } finally {
    await engine.close()
  }
}, 120_000)

// #2000 item 21 (0.3.5 window: six local connectors running with nothing used): a connector never seen running starts once so its
// listing becomes known, and stops as soon as that listing is saved; it then waits for its first use like a learned one, and the
// next boot starts nothing. Red on 6a7c948ce5: it kept running after its listing was saved.
test("#2000 a connector never seen before starts once to learn its listing, stops once that listing is saved, and the next boot starts nothing", async () => {
  const name = "fu-learn-stop"
  const directory = path.join(sandbox.root, `${name}-connector`)
  fs.mkdirSync(directory, { recursive: true })
  const tool = `${name.replaceAll("-", "_")}_lookup`
  const tools = path.join(directory, "tools.json")
  fs.writeFileSync(tools, JSON.stringify([{ name: tool, description: "look it up", inputSchema: { type: "object", properties: {} } }]))
  const log = path.join(directory, "startup.log")
  const pidFile = path.join(directory, "server.pid")
  const host = codepuppyEngine({
    sandbox, name, modelBaseURL: model.baseURL,
    mcp: { [name]: { type: "local", command: [process.execPath, MCP_FIXTURE], environment: { CODEPUPPY_MCP_TOOLS_FILE: tools, CODEPUPPY_MCP_SERVES_EXTRAS: "1", CODEPUPPY_MCP_STARTUP_LOG: log, CODEPUPPY_MCP_PID_FILE: pidFile } } },
  })
  const running = () => {
    try {
      process.kill(Number(fs.readFileSync(pidFile, "utf8")), 0)
      return true
    } catch {
      return false
    }
  }
  const first = await host.start()
  try {
    await until(() => remembered(tool), "its first run left no remembered listing", 30_000)
    expect(marks(log, "+")).toBe(1)
    await until(() => !running(), "it kept running after its listing was saved", 30_000)
    // Still offered, and still reads as ready: stopping it is not something the user sees.
    await until(() => offered(tool), "its tools left the model when it stopped")
    expect(await desktopStatus(first, host.projectDirectory, name)).toEqual({ status: "connected" })
  } finally {
    await first.close()
  }
  const next = await host.start()
  try {
    await next.converge!([name]) // after the startup round
    await until(() => offered(tool), "its remembered tools never reached the tool registry")
    expect(marks(log, "+")).toBe(1)
  } finally {
    await next.close()
  }
}, 120_000)
