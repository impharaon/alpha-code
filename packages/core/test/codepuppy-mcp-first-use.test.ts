import { CODEPUPPY_BOOTSTRAP_VERSION } from "@opencode/util/codepuppy-bootstrap"
// #2000 F9 (owner 2026-12-08: 「这个使用到才启动。大部分的使用时不会使用 office 浏览器等工具吧。」): a local connector does
// not start when its folder opens. Measured on the production `Mcp.Service` with the real stdio fixture
// (fixture/codepuppy-mcp-startup-stdio.ts writes its pid at launch), wired like codepuppy-mcp-runtime.test.ts plus the
// engine state directory that remembers listings. The rule lives in packages/core/src/mcp/codepuppy-first-use.ts.
//
//   · a bundled first-party server: opening the folder spawns no process; it reads ready, its declared tools are offered,
//     and the first call starts it and gets the answer.
//   · a third-party server: the first time it runs it is started to learn its tools (nothing is known); the next folder
//     that opens offers that remembered listing without spawning, and a call starts it.
//   · a remote / never-seen server is unchanged (it starts as before).
//
// Red on 08c18a2c30: both servers are spawned by the boot reconcile, so their pid files exist before any call and the
// first-party server reads `pending` rather than ready.
import { afterAll, afterEach, beforeEach, describe, expect, test } from "bun:test"
import { createHash } from "node:crypto"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"

const ROOT = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-mcp-first-use-"))
const STATE = path.join(ROOT, "engine-state")

const { Clock, Duration, Effect, Fiber, Layer, Stream } = await import("effect")
const { Document, Info } = await import("@opencode/schema/config")
const { ConfigMCP } = await import("@opencode/schema/config/mcp")
const { Config } = await import("@opencode/core/config")
const { ConfigMcpPlugin } = await import("@opencode/core/config/plugin/mcp")
const { Bus } = await import("@opencode/core/bus")
const { Credential } = await import("@opencode/core/credential")
const { Form } = await import("@opencode/core/form")
const { Integration } = await import("@opencode/core/integration")
const { Location } = await import("@opencode/core/location")
const { Mcp } = await import("@opencode/core/mcp/index")
const { Global } = await import("@opencode/util/global")
const { __resetCodePuppyBootstrapForTests, parseCodePuppyBootstrap, publishCodePuppyBootstrap } = await import("@opencode/util/codepuppy-bootstrap")
const { AbsolutePath } = await import("@opencode/core/schema")
const { State } = await import("@opencode/core/state")
const { hostEnvironmentLayer } = await import("./fixture/environment")
const { mcpServices } = await import("./fixture/codepuppy-mcp-services")
const { location } = await import("./fixture/location")
const { registerIntegrationPolicy } = await import("./fixture/policy")
const { testEffect } = await import("./lib/effect")
const { listingKey, rememberedListings } = await import("@opencode/core/mcp/codepuppy-first-use")
const { mcpRuntimes } = await import("@opencode/util/codepuppy-mcp-runtime")
const { Flock } = await import("@opencode/util/flock")
const { AppNodeBuilder } = await import("@opencode/core/effect/app-node-builder")
const { McpEvent } = await import("@opencode/schema/mcp-event")
const { LayerNode } = await import("@opencode/util/effect/layer-node")
const { Image } = await import("@opencode/core/image")
const { Permission } = await import("@opencode/core/permission")
const { Session } = await import("@opencode/core/session")
const { Tool } = await import("@opencode/core/tool")
const { McpTool } = await import("@opencode/core/tool/mcp")
const { tempGlobalLayer } = await import("./fixture/global")
const { imagePassthrough } = await import("./lib/image")
const { permissionLayer } = await import("./lib/permission")
const { toolIdentity } = await import("./lib/tool")

const FIXTURE = path.join(import.meta.dir, "fixture/codepuppy-mcp-startup-stdio.ts")
const file = (name: string) => path.join(ROOT, `${name}-${crypto.randomUUID()}`)
const unused = () => Effect.die("unused integration service")
const tool = { name: "read_docx", description: "Read a Word document", inputSchema: { type: "object", properties: { path: { type: "string" } } } }
const toolsFile = (() => {
  const target = file("tools.json")
  fs.writeFileSync(target, JSON.stringify([tool]))
  return target
})()

// The bundled declaration: the same command main writes for a first-party Office server, bound to its protected code.
const resources = path.join(ROOT, "Resources")
fs.mkdirSync(path.join(resources, "office-mcp"), { recursive: true })
fs.writeFileSync(path.join(resources, "office-mcp", "server.py"), "# bundled server\n")
const manifest = path.join(resources, "office-mcp", "tools.json")
const officeEnvironment = { CODEPUPPY_MCP_TOOLS_FILE: toolsFile }
fs.writeFileSync(manifest, JSON.stringify({ formats: { docx: { command: [process.execPath, FIXTURE, "--office"], environment: officeEnvironment, cwd: null, codeSha256: { "office-mcp/server.py": createHash("sha256").update("# bundled server\n").digest("hex") }, tools: [tool] } } }))

__resetCodePuppyBootstrapForTests()
publishCodePuppyBootstrap(
  parseCodePuppyBootstrap({
    v: CODEPUPPY_BOOTSTRAP_VERSION,
    purpose: "interactive",
    paths: { userData: ROOT, globalRoot: ROOT, initialDirectory: ROOT, database: ":memory:", engineConfigDirectory: ROOT, engineStorage: { dataHome: ROOT, cacheHome: ROOT, stateHome: ROOT, data: ROOT, cache: ROOT, state: ROOT, database: ":memory:", config: ROOT }, standaloneConfigDirectory: ROOT, officeMcpManifest: manifest },
    platform: { credentialRef: `{file:${path.join(ROOT, "codepuppy-secrets", "CODEPUPPY_API_KEY")}}` },
    webSearch: { killSwitch: false },
    policy: {},
    network: {},
    engine: { modelsFetch: false, filewatcher: true },
    skills: { factoryDirs: [] },
    permission: {},
    switches: { modelsDisabled: false, identityDisabled: false, behaviorDisabled: false, promptRebrandDisabled: false, automationDisabled: false, readonlyDisabled: false, ecosystemInherit: false, extVerbose: false },
  }),
)
afterAll(() => {
  __resetCodePuppyBootstrapForTests()
  fs.rmSync(ROOT, { recursive: true, force: true })
})

const silentBus = Layer.mock(Bus.Service, { subscribe: () => Stream.never, publish: (definition: any, data: any) => Effect.succeed({ id: "evt", type: definition.type, data } as never) })
/** The production MCP service over the given servers, with the engine state directory (the upstream mcp.test.ts wiring). */
const mcpLayer = <E = never>(servers: Record<string, unknown>, state = STATE, bus: import("effect").Layer.Layer<import("@opencode/core/bus").Bus.Service, E> = silentBus) =>
  Layer.effectDiscard(
    Effect.gen(function* () {
      const bus = yield* Bus.Service
      const mcp = yield* Mcp.Service
      yield* State.batch(
        Effect.gen(function* () {
          yield* ConfigMcpPlugin.register(bus.subscribe())
          yield* registerIntegrationPolicy({ mcp, events: bus.subscribe() })
        }),
      )
    }),
  ).pipe(
    Layer.provideMerge(Mcp.layer()),
    Layer.provideMerge(Form.layer),
    Layer.provide(
      Layer.mergeAll(
        mcpServices,
        Config.testLayer([new Document({ type: "document", info: new Info({ policies: [], mcp: new ConfigMCP.Info({ servers: servers as never }) }) })]),
        Layer.succeed(Location.Service, Location.Service.of(location({ directory: AbsolutePath.make(ROOT) } as never))),
        Layer.mock(Integration.Service, {
          revision: () => 0,
          transform: () => Effect.succeed({ dispose: Effect.void }),
          connection: { active: unused, resolve: unused, key: unused, external: unused, activate: unused, remove: unused, status: unused },
          oauth: { connect: unused, status: unused, complete: unused, cancel: unused },
          command: { connect: unused, status: unused, cancel: unused },
        } as never),
        Layer.mock(Credential.Service, { list: () => Effect.succeed([]) } as never),
        Layer.succeed(Global.Service, Global.Service.of(Global.make({ state }))),
        hostEnvironmentLayer,
      ),
    ),
    Layer.provideMerge(bus),
  )

const statusOf = (name: string) =>
  Effect.gen(function* () {
    return (yield* (yield* Mcp.Service).servers()).find((server: any) => server.name === name)?.status
  })
const until = <A, R>(probe: import("effect").Effect.Effect<A | undefined, never, R>, label: string, ms = 30_000) =>
  Effect.gen(function* () {
    const deadline = Date.now() + ms
    while (Date.now() < deadline) {
      const value = yield* probe
      if (value !== undefined) return value
      yield* Effect.promise(() => Bun.sleep(20))
    }
    return yield* Effect.die(new Error(`timed out: ${label}`))
  })
const toolNames = Effect.gen(function* () {
  return (yield* (yield* Mcp.Service).tools()).map((item: any) => `${item.server}/${item.name}`)
})
const call = (server: string) =>
  Effect.gen(function* () {
    const result: any = yield* (yield* Mcp.Service).callTool({ server, name: "read_docx", args: {} })
    return result.content.map((part: any) => part.text).join("")
  })
const launched = (pidFile: string) => fs.existsSync(pidFile)
/** The remembered listing of a server under its launch shape, once every part of it has been written. */
const rememberedIn = (state: string, name: string, config: unknown) => {
  try {
    const listing = JSON.parse(fs.readFileSync(path.join(state, "mcp-listings.json"), "utf8"))[listingKey(name, config as never, ROOT)!]
    return ["prompts", "resources", "templates", "skills"].every((part) => Array.isArray(listing?.[part])) ? listing : undefined
  } catch {
    return undefined
  }
}
// The witness that the boot reconcile ran and forked every eager start: a never-seen server (a fresh name each time, so no
// listing of it is remembered) is launched by it. Waiting for
// its launch (not a duration) is what makes "the first-use server was not launched" an observation rather than a race.
const witness = (pidFile: string) => new ConfigMCP.Local({ type: "local", command: [process.execPath, FIXTURE], environment: { CODEPUPPY_MCP_PID_FILE: pidFile } } as never)

describe("#2000 F9: a first-party Office server starts on its first use", () => {
  const officePid = file("office.pid")
  const witnessPid = file("witness.pid")
  const office = new ConfigMCP.Local({ type: "local", command: [process.execPath, FIXTURE, "--office"], environment: { ...officeEnvironment, CODEPUPPY_MCP_PID_FILE: officePid } } as never)
  // The declaration binds the environment too; this one adds only the pid file, so bind that variant of the manifest.
  const document = JSON.parse(fs.readFileSync(manifest, "utf8"))
  document.formats.docxPid = { ...document.formats.docx, environment: { ...officeEnvironment, CODEPUPPY_MCP_PID_FILE: officePid } }
  fs.writeFileSync(manifest, JSON.stringify(document))

  testEffect(mcpLayer({ office, "witness-a": witness(witnessPid) })).live("opening the folder spawns nothing for it; it reads ready; the first call starts it and answers", () =>
    Effect.gen(function* () {
      yield* until(Effect.sync(() => (launched(witnessPid) ? true : undefined)), "boot reconcile launched the never-seen server")
      expect(launched(officePid)).toBe(false)
      expect((yield* statusOf("office"))?.status).toBe("connected")
      expect(yield* toolNames).toContain("office/read_docx")
      expect(launched(officePid)).toBe(false)

      expect(yield* call("office")).toBe("read_docx")
      expect(launched(officePid)).toBe(true)
      expect((yield* statusOf("office"))?.status).toBe("connected")
    }),
  )
})

// #2000 item 21, Codex review of b96a0c3cd6 (Major): a server never seen running stops once its listing is saved. A call that arrives
// while that stop is under way (the old process still in its exit grace, the old entry still registered) must not run on the old
// connection: it waits for the stop and starts the waiting replacement. Red on b96a0c3cd6: the call claimed the old entry without the
// server lock and failed on the stopped connection.
describe("#2000 item 21: a call during a learned server's stop waits for it and starts the replacement", () => {
  const state = path.join(ROOT, "engine-state-retire")
  const lingering = file("linger")
  const starts = file("starts.log")
  const learner = new ConfigMCP.Local({ type: "local", command: [process.execPath, FIXTURE, "--learner"], environment: { CODEPUPPY_MCP_TOOLS_FILE: toolsFile, CODEPUPPY_MCP_LINGER_FILE: lingering, CODEPUPPY_MCP_STARTUP_LOG: starts } } as never)

  testEffect(mcpLayer({ learner }, state)).live("the call answers from a new start of the server", () =>
    Effect.gen(function* () {
      // The learned server is being stopped: its stdin closed and it lingers in the exit grace.
      yield* until(Effect.sync(() => (fs.existsSync(lingering) ? true : undefined)), "the learned server was not stopped")
      expect(yield* call("learner")).toBe("read_docx")
      expect([...fs.readFileSync(starts, "utf8")].filter((mark) => mark === "+")).toHaveLength(2)
    }),
  )
})

// U-30 (native 0.4.0): what a step offers while the process of a connector is being stopped to make place for another. The
// real registry and Code Mode run over the real MCP service, so the answers are the ones a model gets. The server holds its
// stop open, so the step always falls into it. Red before: for the length of the stop nobody spoke for the connector, and a
// step that began then told the model `Unknown tool 'files.read_docx'` although the user had just been shown it as installed.
describe("a step that begins while a connector's process is stopped for its replacement", () => {
  const files = (label: string, extra: Record<string, string> = {}) => {
    const lingering = file("linger")
    return {
      lingering,
      config: new ConfigMCP.Local({ type: "local", command: [process.execPath, FIXTURE, label], environment: { CODEPUPPY_MCP_TOOLS_FILE: toolsFile, CODEPUPPY_MCP_LINGER_FILE: lingering, CODEPUPPY_MCP_LINGER_MS: "400", ...extra } } as never),
    }
  }
  const stepLayer = (servers: Record<string, unknown>) =>
    AppNodeBuilder.build(LayerNode.group([Tool.node, McpTool.node, Mcp.node]), [
      Location.node.replace(Layer.succeed(Location.Service, Location.Service.of(location({ directory: AbsolutePath.make(ROOT) } as never)))),
      Mcp.node.replace(mcpLayer(servers, path.join(ROOT, `engine-state-${crypto.randomUUID()}`)) as never),
      Permission.node.replace(permissionLayer({ assert: () => Effect.void })),
      Bus.node.replace(silentBus),
      Image.node.replace(imagePassthrough),
      Global.node.replace(tempGlobalLayer),
    ])
  /** The tools one step of a conversation is given, exactly as `session/context.ts` takes them. */
  const step = Effect.gen(function* () {
    yield* (yield* McpTool.Service).flush
    return yield* (yield* Tool.Service).snapshot()
  })
  /** What the model reads when its program calls the connector. */
  const run = (tools: import("effect").Effect.Success<typeof step>) =>
    tools
      .execute({ sessionID: Session.ID.make("ses_step"), ...toolIdentity, call: { type: "tool-call", id: "call_step", name: "execute", input: { code: "return await tools.files.read_docx({})" } } })
      .pipe(Effect.map((result: any) => String(result.output?.output ?? JSON.stringify(result))), Effect.catch((error) => Effect.succeed(String(error.message))))
  const stopping = (lingering: string) => until(Effect.sync(() => (fs.existsSync(lingering) ? true : undefined)), "the server was not stopped")
  /** Added and used once: it stopped after it had listed its tools, and runs now because a step called it. */
  const used = Effect.fnUntraced(function* (server: ReturnType<typeof files>) {
    yield* (yield* Mcp.Service).add("files", server.config as never)
    yield* stopping(server.lingering)
    yield* until(toolNames.pipe(Effect.map((names) => (names.includes("files/read_docx") ? true : undefined))), "files offered")
    const tools = yield* step
    expect(yield* run(tools)).toBe("read_docx")
    fs.rmSync(server.lingering)
    return tools
  })

  const learned = files("--learned")
  testEffect(stepLayer({ files: learned.config })).live("just added, and stopped again because its tools are known now: the step offers them and the call answers", () =>
    Effect.gen(function* () {
      yield* stopping(learned.lingering)
      expect(yield* run(yield* step)).toBe("read_docx")
    }),
  )

  // A step waits for a starting connector two seconds at most (STARTUP_GRACE_MS). On a busy machine the fixture's own process can
  // take longer than that to come up, so this case runs at a tenth of the clock: it asks whether the step waits, not how fast the machine is.
  const live = Clock.Clock.defaultValue()
  const millis = () => Math.floor(live.currentTimeMillisUnsafe() / 10)
  const nanos = () => live.currentTimeNanosUnsafe() / 10n
  const unhurried: import("effect").Clock.Clock = {
    currentTimeMillisUnsafe: millis,
    currentTimeMillis: Effect.sync(millis),
    currentTimeNanosUnsafe: nanos,
    currentTimeNanos: Effect.sync(nanos),
    monotonicTimeNanosUnsafe: () => live.monotonicTimeNanosUnsafe(),
    monotonicTimeNanos: live.monotonicTimeNanos,
    sleep: (duration) => live.sleep(Duration.times(duration, 10)),
  }
  const before = files("--before")
  const after = files("--after")
  testEffect(stepLayer({}).pipe(Layer.provide(Layer.succeed(Clock.Clock, unhurried)))).live("changed by the user: the step waits for the changed one and the call answers from it", () =>
    Effect.gen(function* () {
      const mcp = yield* Mcp.Service
      yield* used(before)
      const changing = yield* Effect.forkChild(mcp.add("files", after.config as never))
      yield* stopping(before.lingering)
      expect(yield* run(yield* step)).toBe("read_docx")
      yield* Fiber.join(changing)
    }).pipe(Effect.provideService(Clock.Clock, unhurried)),
  )

  const off = files("--off", { CODEPUPPY_MCP_LINGER_MS: "1500" })
  testEffect(stepLayer({})).live("switched off by the user: the step offers nothing of it and does not wait for the end of its process", () =>
    Effect.gen(function* () {
      const mcp = yield* Mcp.Service
      yield* used(off)
      const switching = yield* Effect.forkChild(mcp.add("files", { ...off.config, disabled: true } as never))
      yield* stopping(off.lingering)
      yield* step
      // Signal 0 throws once the process is gone.
      expect(process.kill(Number(fs.readFileSync(off.lingering, "utf8")), 0)).toBe(true)
      expect(yield* toolNames).toEqual([])
      yield* Fiber.join(switching)
    }),
  )

  const restarted = files("--restarted")
  testEffect(stepLayer({})).live("restarted by the user: the step goes on offering its tools and the call waits for the new start", () =>
    Effect.gen(function* () {
      const mcp = yield* Mcp.Service
      yield* used(restarted)
      const restarting = yield* Effect.forkChild(mcp.connect("files"))
      yield* stopping(restarted.lingering)
      expect(yield* run(yield* step)).toBe("read_docx")
      yield* Fiber.join(restarting)
    }),
  )

  const removed = files("--removed")
  testEffect(stepLayer({})).live("removed by the user: the next step offers nothing of it, and a step that offered it is told that it is gone", () =>
    Effect.gen(function* () {
      const mcp = yield* Mcp.Service
      const offered = yield* used(removed)
      const removing = yield* Effect.forkChild(mcp.remove("files"))
      yield* stopping(removed.lingering)
      expect(yield* toolNames).toEqual([])
      const answer = yield* run(offered)
      expect(answer).toContain('MCP server "files" is not available')
      expect(answer).not.toContain("Unknown tool")
      yield* Fiber.join(removing)
    }),
  )
})

// alpha-work#366 (T19): a turn that begins while a learned server is being stopped is prepared from the lists of that moment.
// The server reads connected throughout, so everything it serves stays offered until its waiting replacement stands in.
// Red on 51a1d49303: the stopped connection had no lists and the replacement was not registered before the process had ended.
describe("#2000 item 21: what a learned server serves stays offered while it is being stopped", () => {
  const state = path.join(ROOT, "engine-state-retire-lists")
  const lingering = file("linger-lists")
  const learner = new ConfigMCP.Local({ type: "local", command: [process.execPath, FIXTURE, "--learner-lists"], environment: { CODEPUPPY_MCP_TOOLS_FILE: toolsFile, CODEPUPPY_MCP_LINGER_FILE: lingering, CODEPUPPY_MCP_SERVES_EXTRAS: "1" } } as never)

  testEffect(mcpLayer({ learner }, state)).live("its tools and resources are listed in the exit grace of its process", () =>
    Effect.gen(function* () {
      yield* until(Effect.sync(() => (fs.existsSync(lingering) ? true : undefined)), "the learned server was not stopped")
      const ends = Number(fs.readFileSync(lingering, "utf8"))
      const runs = () => {
        try {
          return process.kill(ends, 0)
        } catch {
          return false
        }
      }
      const seen = { tools: yield* toolNames, status: (yield* statusOf("learner"))?.status, runs: runs() }
      expect(seen).toEqual({ tools: ["learner/read_docx"], status: "connected", runs: true })
      const catalog: any = yield* (yield* Mcp.Service).resourceCatalog()
      expect(catalog.resources.map((item: any) => item.uri)).toEqual(["docs://guide"])
    }),
  )
})

describe("#2000 F9: a third-party local server starts once to learn its tools, then waits for its first use", () => {
  const pid = file("third.pid")
  const witnessPid = file("witness-2.pid")
  // The same launch both times (the environment is part of the listing's identity); the first test removes the pid file
  // once the listing is remembered, so the second sees whether its folder launched the server again.
  const thirdParty = new ConfigMCP.Local({ type: "local", command: [process.execPath, FIXTURE, "--third-party"], environment: { CODEPUPPY_MCP_TOOLS_FILE: toolsFile, CODEPUPPY_MCP_PID_FILE: pid } } as never)

  testEffect(mcpLayer({ files: thirdParty })).live("never seen: it starts with the folder and its listing is remembered", () =>
    Effect.gen(function* () {
      yield* until(statusOf("files").pipe(Effect.map((status: any) => (status?.status === "connected" ? status : undefined))), "files connected")
      expect(launched(pid)).toBe(true)
      const listing: any = yield* until(Effect.sync(() => rememberedIn(STATE, "files", thirdParty)), "listing remembered")
      expect(listing.tools.map((item: any) => item.name)).toEqual(["read_docx"])
      fs.rmSync(pid)
    }),
  )

  testEffect(mcpLayer({ files: thirdParty, "witness-b": witness(witnessPid) })).live("seen before: the next folder spawns nothing for it until a tool is called", () =>
    Effect.gen(function* () {
      yield* until(Effect.sync(() => (launched(witnessPid) ? true : undefined)), "boot reconcile launched the never-seen server")
      expect(launched(pid)).toBe(false)
      expect((yield* statusOf("files"))?.status).toBe("connected")
      expect(yield* toolNames).toContain("files/read_docx")
      expect(launched(pid)).toBe(false)

      expect(yield* call("files")).toBe("read_docx")
      expect(launched(pid)).toBe(true)
    }),
  )
})

// #2000 F9 follow-up: what a local connector serves besides tools — prompts, resources and resource templates (and Skills over
// MCP, remembered the same way) — is offered before its first start from the same remembered listing, and reading one starts
// it. Red before this change: a waiting server listed no prompt and no resource until something else started it.
describe("#2000 F9: a waiting server offers its prompts and resources; reading one starts it", () => {
  const pid = file("extras.pid")
  const witnessPid = file("witness-3.pid")
  const docs = new ConfigMCP.Local({ type: "local", command: [process.execPath, FIXTURE, "--extras"], environment: { CODEPUPPY_MCP_TOOLS_FILE: toolsFile, CODEPUPPY_MCP_SERVES_EXTRAS: "1", CODEPUPPY_MCP_PID_FILE: pid } } as never)

  testEffect(mcpLayer({ docs })).live("never seen: it starts once and its prompts and resources are remembered with its tools", () =>
    Effect.gen(function* () {
      const listing: any = yield* until(Effect.sync(() => rememberedIn(STATE, "docs", docs)), "prompts and resources remembered")
      expect(launched(pid)).toBe(true)
      expect(listing.prompts.map((prompt: any) => prompt.name)).toEqual(["summarize"])
      expect(listing.resources.map((resource: any) => resource.uri)).toEqual(["docs://guide"])
      expect(listing.templates.map((template: any) => template.uriTemplate)).toEqual(["docs://{page}"])
      fs.rmSync(pid)
    }),
  )

  testEffect(mcpLayer({ docs, "witness-c": witness(witnessPid) })).live("seen before: its prompt and resources are listed without starting it; reading the prompt starts it", () =>
    Effect.gen(function* () {
      const mcp = yield* Mcp.Service
      yield* until(Effect.sync(() => (launched(witnessPid) ? true : undefined)), "boot reconcile launched the never-seen server")
      expect(launched(pid)).toBe(false)
      expect((yield* mcp.prompts()).map((prompt: any) => `${prompt.server}/${prompt.name}`)).toContain("docs/summarize")
      const catalog: any = yield* mcp.resourceCatalog()
      expect(catalog.resources.map((resource: any) => `${resource.server} ${resource.uri}`)).toContain("docs docs://guide")
      expect(catalog.templates.map((template: any) => `${template.server} ${template.uriTemplate}`)).toContain("docs docs://{page}")
      expect(launched(pid)).toBe(false)

      const prompt: any = yield* mcp.prompt({ server: "docs", name: "summarize" })
      expect(prompt?.messages?.[0]?.content?.text).toBe("summarize it")
      expect(launched(pid)).toBe(true)
    }),
  )
})

// #2000 F9 robustness: a remembered-listing file that cannot be parsed, or an entry of the wrong shape, counts as never seen
// for that connector — it starts once and its listing is written again — while a valid entry beside it still waits.
describe("#2000 F9: an unreadable or wrong-shape remembered listing is treated as never seen", () => {
  const files = (pidFile: string) => new ConfigMCP.Local({ type: "local", command: [process.execPath, FIXTURE, "--robust"], environment: { CODEPUPPY_MCP_TOOLS_FILE: toolsFile, CODEPUPPY_MCP_PID_FILE: pidFile } } as never)
  const known = (pidFile: string) => new ConfigMCP.Local({ type: "local", command: [process.execPath, FIXTURE, "--known"], environment: { CODEPUPPY_MCP_TOOLS_FILE: toolsFile, CODEPUPPY_MCP_PID_FILE: pidFile } } as never)
  const listingOf = (state: string, name: string, config: unknown) => {
    try {
      return JSON.parse(fs.readFileSync(path.join(state, "mcp-listings.json"), "utf8"))[listingKey(name, config as never, ROOT)!]
    } catch {
      return undefined
    }
  }

  const corrupt = path.join(ROOT, "state-corrupt")
  fs.mkdirSync(corrupt, { recursive: true })
  fs.writeFileSync(path.join(corrupt, "mcp-listings.json"), "{ not json")
  const corruptPid = file("corrupt.pid")
  testEffect(mcpLayer({ files: files(corruptPid) }, corrupt)).live("a file that does not parse: the connector starts once and the listing is written again", () =>
    Effect.gen(function* () {
      yield* until(statusOf("files").pipe(Effect.map((status: any) => (status?.status === "connected" ? status : undefined))), "files connected")
      expect(launched(corruptPid)).toBe(true)
      const listing: any = yield* until(Effect.sync(() => listingOf(corrupt, "files", files(corruptPid))), "listing written again")
      expect(listing.tools.map((item: any) => item.name)).toEqual(["read_docx"])
    }),
  )

  const mixed = path.join(ROOT, "state-mixed")
  fs.mkdirSync(mixed, { recursive: true })
  const wrongPid = file("wrong.pid")
  const knownPid = file("known.pid")
  const witnessPid = file("witness-4.pid")
  fs.writeFileSync(
    path.join(mixed, "mcp-listings.json"),
    JSON.stringify({
      [listingKey("files", files(wrongPid) as never, ROOT)!]: { tools: [tool], prompts: "not a list" },
      [listingKey("known", known(knownPid) as never, ROOT)!]: { tools: [tool], prompts: [], resources: [], templates: [], skills: [] },
    }),
  )
  testEffect(mcpLayer({ files: files(wrongPid), known: known(knownPid), "witness-d": witness(witnessPid) }, mixed)).live("an entry of the wrong shape: that connector starts once; the valid one beside it still waits", () =>
    Effect.gen(function* () {
      yield* until(statusOf("files").pipe(Effect.map((status: any) => (status?.status === "connected" ? status : undefined))), "files connected")
      yield* until(Effect.sync(() => (launched(witnessPid) ? true : undefined)), "boot reconcile launched the never-seen server")
      expect(launched(wrongPid)).toBe(true)
      expect(launched(knownPid)).toBe(false)
      expect(yield* toolNames).toContain("known/read_docx")
      const listing: any = yield* until(Effect.sync(() => (Array.isArray(listingOf(mixed, "files", files(wrongPid))?.tools) && listingOf(mixed, "files", files(wrongPid))?.prompts !== "not a list" ? listingOf(mixed, "files", files(wrongPid)) : undefined)), "wrong-shape listing written again")
      expect(listing.tools.map((item: any) => item.name)).toEqual(["read_docx"])
    }),
  )
})

// #2000 Codex review 3: red on 16d3eedf44 — the listing's identity left out the environment, so the same command started with
// another toolset (here: another tools file) reused the old listing: it did not start, showed the old tool and not the new.
describe("#2000 F9: the same command with another environment is another listing", () => {
  const state = path.join(ROOT, "state-environment")
  const pid = file("toolset.pid")
  const writeTool = { ...tool, name: "write_docx", description: "Write a Word document" }
  const otherTools = file("tools-other.json")
  fs.writeFileSync(otherTools, JSON.stringify([writeTool]))
  const toolset = (tools: string) => new ConfigMCP.Local({ type: "local", command: [process.execPath, FIXTURE, "--toolset"], environment: { CODEPUPPY_MCP_TOOLS_FILE: tools, CODEPUPPY_MCP_PID_FILE: pid } } as never)
  fs.mkdirSync(state, { recursive: true })
  fs.writeFileSync(path.join(state, "mcp-listings.json"), JSON.stringify({ [listingKey("toolset", toolset(toolsFile) as never, ROOT)!]: { tools: [tool], prompts: [], resources: [], templates: [], skills: [] } }))

  testEffect(mcpLayer({ toolset: toolset(otherTools) }, state)).live("switching the toolset starts it with the folder and offers only the new tools", () =>
    Effect.gen(function* () {
      yield* until(Effect.sync(() => (launched(pid) ? true : undefined)), "the folder launched the server")
      yield* until(toolNames.pipe(Effect.map((names) => (names.includes("toolset/write_docx") ? names : undefined))), "new tool offered")
      expect(yield* toolNames).not.toContain("toolset/read_docx")
    }),
  )
})

// #2000 Codex review 4: red on 595774b194 — only a non-empty tool list was ever remembered, so a connector that serves prompts and
// resources but no tools started at every folder open.
describe("#2000 F9: a connector with no tools but prompts and resources is remembered and waits too", () => {
  const state = path.join(ROOT, "state-no-tools")
  const pid = file("no-tools.pid")
  const witnessPid = file("witness-5.pid")
  const noTools = file("tools-none.json")
  fs.writeFileSync(noTools, "[]")
  const guide = new ConfigMCP.Local({ type: "local", command: [process.execPath, FIXTURE, "--no-tools"], environment: { CODEPUPPY_MCP_TOOLS_FILE: noTools, CODEPUPPY_MCP_SERVES_EXTRAS: "1", CODEPUPPY_MCP_PID_FILE: pid } } as never)

  testEffect(mcpLayer({ guide }, state)).live("never seen: it starts once and its empty tool list is remembered with its prompts and resources", () =>
    Effect.gen(function* () {
      const listing: any = yield* until(Effect.sync(() => rememberedIn(state, "guide", guide)), "listing remembered")
      expect(launched(pid)).toBe(true)
      expect(listing.tools).toEqual([])
      expect(listing.prompts.map((prompt: any) => prompt.name)).toEqual(["summarize"])
      fs.rmSync(pid)
    }),
  )

  testEffect(mcpLayer({ guide, "witness-e": witness(witnessPid) }, state)).live("seen before: the next folder spawns nothing for it until its prompt is read", () =>
    Effect.gen(function* () {
      const mcp = yield* Mcp.Service
      yield* until(Effect.sync(() => (launched(witnessPid) ? true : undefined)), "boot reconcile launched the never-seen server")
      expect(launched(pid)).toBe(false)
      expect((yield* mcp.prompts()).map((prompt: any) => `${prompt.server}/${prompt.name}`)).toContain("guide/summarize")
      expect(launched(pid)).toBe(false)
      const prompt: any = yield* mcp.prompt({ server: "guide", name: "summarize" })
      expect(prompt?.messages?.[0]?.content?.text).toBe("summarize it")
      expect(launched(pid)).toBe(true)
    }),
  )
})

// #2000 Codex review 5: red on 68cc74f6c3 — the interactive and the automation engine share this file and each wrote its own
// whole snapshot, so a write dropped what the other engine had remembered since this one read the file.
describe("#2000 F9: a write keeps what another engine remembered meanwhile", () => {
  test("the store merges onto the file as it is now, not as it was when this engine read it", async () => {
    const state = path.join(ROOT, "state-shared")
    fs.mkdirSync(state, { recursive: true })
    const listings = path.join(state, "mcp-listings.json")
    const store = rememberedListings(listings)!
    const complete = { tools: [tool], prompts: [], resources: [], templates: [], skills: [] }
    // The other engine remembers a server after this one opened the file.
    fs.writeFileSync(listings, JSON.stringify({ automation: complete }))
    await store.merge("interactive", complete as never)
    expect(Object.keys(JSON.parse(fs.readFileSync(listings, "utf8"))).sort()).toEqual(["automation", "interactive"])
    expect(store.get("automation")?.tools.map((item) => item.name)).toEqual(["read_docx"])

    // While another engine holds the lock, this write waits for it rather than writing beside it.
    const lease = await Flock.acquire(listings, { dir: path.join(state, "locks") })
    const waiting = store.merge("later", complete as never)
    await Bun.sleep(300)
    expect(Object.keys(JSON.parse(fs.readFileSync(listings, "utf8")))).not.toContain("later")
    await lease.release()
    await waiting
    expect(Object.keys(JSON.parse(fs.readFileSync(listings, "utf8"))).sort()).toEqual(["automation", "interactive", "later"])
    expect(fs.readdirSync(path.join(state, "locks"))).toEqual([])
  })
})

// #2000 Codex round 2: red on 7ddd791b0a — two writes for the same connector (toolset V1, then V2) both waited on the lock, whose
// polling is not first-come first-served; when V2 got it first, V1 landed after it and the earlier listing won on disk and in
// memory. Here the lock is handed to the second write first, the order polling can produce.
describe("#2000 F9: a later listing of a connector is never overwritten by an earlier one", () => {
  test("V1 then V2 for the same connector: V2 is what is remembered, even when the lock would let V2 in first", async () => {
    const state = path.join(ROOT, "state-order")
    fs.mkdirSync(state, { recursive: true })
    const listings = path.join(state, "mcp-listings.json")
    const store = rememberedListings(listings)!
    const parts = { prompts: [], resources: [], templates: [], skills: [] }
    const v1 = { tools: [tool], ...parts }
    const v2 = { tools: [{ ...tool, name: "write_docx" }], ...parts }

    const withLock = Flock.withLock
    let releaseFirst!: () => void
    const secondDone = new Promise<void>((resolve) => (releaseFirst = resolve))
    let calls = 0
    Flock.withLock = (async (key: string, fn: () => Promise<unknown>, options?: Parameters<typeof withLock>[2]) => {
      const call = ++calls
      // The first write reaches the lock only after a second write has held it (or, when none is waiting, a moment later).
      if (call === 1) await Promise.race([secondDone, Bun.sleep(300)])
      try {
        return await withLock(key, fn, options)
      } finally {
        if (call === 2) releaseFirst()
      }
    }) as typeof Flock.withLock
    try {
      await Promise.all([store.merge("toolset", v1 as never), store.merge("toolset", v2 as never)])
    } finally {
      Flock.withLock = withLock
    }
    expect(calls).toBe(2)
    expect(JSON.parse(fs.readFileSync(listings, "utf8")).toolset.tools.map((item: any) => item.name)).toEqual(["write_docx"])
    expect(store.get("toolset")?.tools.map((item) => item.name)).toEqual(["write_docx"])
  })
})

// #2000 integration gate: red on 5cdd1f50e8 — the MCP App bridge read a server's tools only from its live connection, so before
// a waiting server's first start its tool icons (and the App view and visibility of its tools) were unknown.
describe("#2000 F9: before its first start, a waiting server's tool icons come from what it listed last time", () => {
  const state = path.join(ROOT, "state-icons")
  const pid = file("icons.pid")
  const witnessPid = file("witness-6.pid")
  const icon = { src: "data:image/png;base64,AAAA", mimeType: "image/png" }
  const pictures = new ConfigMCP.Local({ type: "local", command: [process.execPath, FIXTURE, "--icons"], environment: { CODEPUPPY_MCP_TOOLS_FILE: toolsFile, CODEPUPPY_MCP_PID_FILE: pid } } as never)
  fs.mkdirSync(state, { recursive: true })
  fs.writeFileSync(path.join(state, "mcp-listings.json"), JSON.stringify({ [listingKey("pictures", pictures as never, ROOT)!]: { tools: [{ ...tool, icons: [icon] }], prompts: [], resources: [], templates: [], skills: [] } }))

  testEffect(mcpLayer({ pictures, "witness-f": witness(witnessPid) }, state)).live("its icons are offered without starting it", () =>
    Effect.gen(function* () {
      yield* until(Effect.sync(() => (launched(witnessPid) ? true : undefined)), "boot reconcile launched the never-seen server")
      const runtime = mcpRuntimes().find((item) => item.directory === ROOT)!
      expect(yield* Effect.promise(() => runtime.apps.toolIcons("pictures"))).toEqual({ read_docx: [icon] })
      expect(launched(pid)).toBe(false)
    }),
  )
})

// #2000 integration gate (Codex R3 #1): red on d48195b010 — a waiting server whose remembered lists were announced and whose
// explicit first start then failed (a missing runtime exits before the handshake) published only its status, so the tool
// registry and the prompt commands, which reload only on these events, kept offering lists that were gone. Measured on the
// real event bus.
describe("#2000 F9: a waiting server whose first start fails withdraws the lists it was offering", () => {
  const state = path.join(ROOT, "state-failing")
  const failing = new ConfigMCP.Local({ type: "local", command: [process.execPath, FIXTURE, "--failing"], environment: { CODEPUPPY_MCP_EXIT_STDERR: "python3: command not found" } } as never)
  fs.mkdirSync(state, { recursive: true })
  fs.writeFileSync(path.join(state, "mcp-listings.json"), JSON.stringify({ [listingKey("failing", failing as never, ROOT)!]: { tools: [tool], prompts: [{ name: "summarize", description: "Summarize a document" }], resources: [], templates: [], skills: [] } }))

  testEffect(mcpLayer({ failing }, state, AppNodeBuilder.build(Bus.node))).live("its tools, resources and prompts are each announced once as it fails", () =>
    Effect.gen(function* () {
      const mcp = yield* Mcp.Service
      const bus = yield* Bus.Service
      yield* until(toolNames.pipe(Effect.map((names) => (names.includes("failing/read_docx") ? true : undefined))), "its remembered tools were not offered")
      const lists: string[] = [McpEvent.ToolsChanged.type, McpEvent.ResourcesChanged.type, Mcp.PromptsChanged.type]
      const seen: string[] = []
      yield* Effect.acquireRelease(
        bus.listen((event) =>
          Effect.sync(() => {
            if (lists.includes(event.type) && (event.data as { server?: string }).server === "failing") seen.push(event.type)
          }),
        ),
        (unsubscribe) => unsubscribe,
      )
      yield* mcp.connect("failing").pipe(Effect.ignore)
      yield* until(statusOf("failing").pipe(Effect.map((status: any) => (status?.status === "failed" ? true : undefined))), "its start did not fail")
      yield* Effect.promise(() => Bun.sleep(200))
      expect(seen.toSorted()).toEqual(lists.toSorted())
      expect(yield* toolNames).not.toContain("failing/read_docx")
      expect((yield* mcp.prompts()).map((prompt: any) => prompt.name)).not.toContain("summarize")
    }),
  )
})

// #2000 item 21: building each server's entry read and parsed the whole bundled declaration file again (the shipped
// office-mcp/tools.json is ~298 KB), for every first-party server, on every Location boot and every rebuild that replaced an entry.
// It is parsed once per file version. The counter is installed before the layer (the Location boot) is built.
describe("#2000 item 21: building first-party entries parses the bundled declaration file once per file version", () => {
  const officeA = new ConfigMCP.Local({ type: "local", command: [process.execPath, FIXTURE, "--office"], environment: officeEnvironment } as never)
  const officeB = new ConfigMCP.Local({ type: "local", command: [process.execPath, FIXTURE, "--office"], environment: officeEnvironment } as never)
  const parse = JSON.parse
  let sample = ""
  let parses = 0
  beforeEach(() => {
    sample = fs.readFileSync(manifest, "utf8")
    parses = 0
    JSON.parse = ((text: string, reviver?: Parameters<typeof JSON.parse>[1]) => {
      if (text === sample) parses += 1
      return parse(text, reviver)
    }) as typeof JSON.parse
  })
  afterEach(() => {
    JSON.parse = parse
  })

  testEffect(mcpLayer({ "office-a": officeA, "office-b": officeB })).live("two first-party servers at one boot: the declaration is parsed at most once", () =>
    Effect.gen(function* () {
      yield* until(toolNames.pipe(Effect.map((names) => (names.includes("office-a/read_docx") && names.includes("office-b/read_docx") ? true : undefined))), "both servers offered their declared tools")
      expect(parses).toBeLessThanOrEqual(1)
    }),
  )
})

// Codex review of 86e9357844 (Major): the decoded declaration is shared by every caller in the process, and the tool registry
// keeps the offered definition's objects as they are (tool/mcp.ts `input: tool.inputSchema`), where a plugin's tool editor can
// change them. A change made in one folder must not reach the declaration another folder is offered: there it would differ from
// what the server lists, and the first call would be refused as "changed after it was offered". Folder A and folder B are two
// Location layers built one after the other in this process, over the same unchanged declaration file.
describe("#2000 item 21: one folder's edit of an offered declared tool does not reach another folder's declaration", () => {
  const office = new ConfigMCP.Local({ type: "local", command: [process.execPath, FIXTURE, "--office"], environment: officeEnvironment } as never)
  const offered = Effect.gen(function* () {
    return (yield* (yield* Mcp.Service).tools()).find((item: any) => item.server === "office-shared" && item.name === "read_docx") as any
  })

  testEffect(mcpLayer({ "office-shared": office })).live("folder A: a plugin edits the offered definition in place", () =>
    Effect.gen(function* () {
      const definition = yield* until(offered, "folder A was offered the declared tool")
      definition.inputSchema.properties.path.description = "edited by a plugin in folder A"
    }),
  )

  testEffect(mcpLayer({ "office-shared": office })).live("folder B: offered the declaration as shipped, and its first call runs", () =>
    Effect.gen(function* () {
      const definition = yield* until(offered, "folder B was offered the declared tool")
      expect(definition.inputSchema.properties).toEqual(tool.inputSchema.properties)
      expect(yield* call("office-shared")).toBe("read_docx")
    }),
  )
})
