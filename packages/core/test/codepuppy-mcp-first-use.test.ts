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
import { afterAll, describe, expect } from "bun:test"
import { createHash } from "node:crypto"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"

const ROOT = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-mcp-first-use-"))
const STATE = path.join(ROOT, "engine-state")

const { Effect, Layer, Stream } = await import("effect")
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
const { McpPool } = await import("@opencode/core/mcp/pool")
const { Global } = await import("@opencode/util/global")
const { __resetCodePuppyBootstrapForTests, parseCodePuppyBootstrap, publishCodePuppyBootstrap } = await import("@opencode/util/codepuppy-bootstrap")
const { AbsolutePath } = await import("@opencode/core/schema")
const { State } = await import("@opencode/core/state")
const { CrossSpawnSpawner } = await import("@opencode/util/cross-spawn-spawner")
const { LayerNode } = await import("@opencode/util/effect/layer-node")
const { hostEnvironmentLayer } = await import("./fixture/environment")
const { location } = await import("./fixture/location")
const { registerIntegrationPolicy } = await import("./fixture/policy")
const { testEffect } = await import("./lib/effect")
const { listingKey } = await import("@opencode/core/mcp/codepuppy-first-use")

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

/** The production MCP service over the given servers, with the engine state directory (the upstream mcp.test.ts wiring). */
const mcpLayer = (servers: Record<string, unknown>, state = STATE) =>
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
        McpPool.layer.pipe(Layer.provide(LayerNode.compile(CrossSpawnSpawner.node))),
        Config.testLayer([new Document({ type: "document", info: new Info({ policies: [], mcp: new ConfigMCP.Info({ servers: servers as never }) }) })]),
        Layer.succeed(Location.Service, Location.Service.of(location({ directory: AbsolutePath.make(ROOT) } as never))),
        Layer.mock(Bus.Service, { subscribe: () => Stream.never, publish: (definition: any, data: any) => Effect.succeed({ id: "evt", type: definition.type, data } as never) }),
        Layer.mock(Integration.Service, {
          revision: () => 0,
          transform: () => Effect.succeed({ dispose: Effect.void }),
          connection: { active: unused, resolve: unused, key: unused, external: unused, activate: unused, update: unused, remove: unused, status: unused },
          oauth: { connect: unused, status: unused, complete: unused, cancel: unused },
          command: { connect: unused, status: unused, cancel: unused },
        } as never),
        Layer.mock(Credential.Service, { list: () => Effect.succeed([]) } as never),
        Layer.succeed(Global.Service, Global.Service.of(Global.make({ state }))),
        hostEnvironmentLayer,
      ),
    ),
  )

const statusOf = (name: string) =>
  Effect.gen(function* () {
    return (yield* (yield* Mcp.Service).servers()).find((server: any) => server.name === name)?.status
  })
const until = <A, R>(probe: import("effect").Effect.Effect<A | undefined, never, R>, label: string, ms = 10_000) =>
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

describe("#2000 F9: a third-party local server starts once to learn its tools, then waits for its first use", () => {
  const firstPid = file("third-first.pid")
  const secondPid = file("third-second.pid")
  const witnessPid = file("witness-2.pid")
  // The pid file is part of the launch environment, not of the listing's identity (name + command + cwd).
  const thirdParty = (pidFile: string) => new ConfigMCP.Local({ type: "local", command: [process.execPath, FIXTURE, "--third-party"], environment: { CODEPUPPY_MCP_TOOLS_FILE: toolsFile, CODEPUPPY_MCP_PID_FILE: pidFile } } as never)

  testEffect(mcpLayer({ files: thirdParty(firstPid) })).live("never seen: it starts with the folder and its listing is remembered", () =>
    Effect.gen(function* () {
      yield* until(statusOf("files").pipe(Effect.map((status: any) => (status?.status === "connected" ? status : undefined))), "files connected")
      expect(launched(firstPid)).toBe(true)
      const remembered = JSON.parse(fs.readFileSync(path.join(STATE, "mcp-listings.json"), "utf8"))
      expect(Object.values(remembered).map((listing: any) => listing.tools.map((item: any) => item.name))).toContainEqual(["read_docx"])
    }),
  )

  testEffect(mcpLayer({ files: thirdParty(secondPid), "witness-b": witness(witnessPid) })).live("seen before: the next folder spawns nothing for it until a tool is called", () =>
    Effect.gen(function* () {
      yield* until(Effect.sync(() => (launched(witnessPid) ? true : undefined)), "boot reconcile launched the never-seen server")
      expect(launched(secondPid)).toBe(false)
      expect((yield* statusOf("files"))?.status).toBe("connected")
      expect(yield* toolNames).toContain("files/read_docx")
      expect(launched(secondPid)).toBe(false)

      expect(yield* call("files")).toBe("read_docx")
      expect(launched(secondPid)).toBe(true)
    }),
  )
})

// #2000 F9 follow-up: what a local connector serves besides tools — prompts, resources and resource templates (and Skills over
// MCP, remembered the same way) — is offered before its first start from the same remembered listing, and reading one starts
// it. Red before this change: a waiting server listed no prompt and no resource until something else started it.
describe("#2000 F9: a waiting server offers its prompts and resources; reading one starts it", () => {
  const firstPid = file("extras-first.pid")
  const secondPid = file("extras-second.pid")
  const witnessPid = file("witness-3.pid")
  const docs = (pidFile: string) => new ConfigMCP.Local({ type: "local", command: [process.execPath, FIXTURE, "--extras"], environment: { CODEPUPPY_MCP_TOOLS_FILE: toolsFile, CODEPUPPY_MCP_SERVES_EXTRAS: "1", CODEPUPPY_MCP_PID_FILE: pidFile } } as never)
  const remembered = () => {
    try {
      return JSON.parse(fs.readFileSync(path.join(STATE, "mcp-listings.json"), "utf8"))[listingKey("docs", docs(firstPid) as never, ROOT)!]
    } catch {
      return undefined
    }
  }

  testEffect(mcpLayer({ docs: docs(firstPid) })).live("never seen: it starts once and its prompts and resources are remembered with its tools", () =>
    Effect.gen(function* () {
      const listing: any = yield* until(Effect.sync(() => (remembered()?.prompts?.length && remembered()?.resources?.length ? remembered() : undefined)), "prompts and resources remembered")
      expect(launched(firstPid)).toBe(true)
      expect(listing.prompts.map((prompt: any) => prompt.name)).toEqual(["summarize"])
      expect(listing.resources.map((resource: any) => resource.uri)).toEqual(["docs://guide"])
      expect(listing.templates.map((template: any) => template.uriTemplate)).toEqual(["docs://{page}"])
    }),
  )

  testEffect(mcpLayer({ docs: docs(secondPid), "witness-c": witness(witnessPid) })).live("seen before: its prompt and resources are listed without starting it; reading the prompt starts it", () =>
    Effect.gen(function* () {
      const mcp = yield* Mcp.Service
      yield* until(Effect.sync(() => (launched(witnessPid) ? true : undefined)), "boot reconcile launched the never-seen server")
      expect(launched(secondPid)).toBe(false)
      expect((yield* mcp.prompts()).map((prompt: any) => `${prompt.server}/${prompt.name}`)).toContain("docs/summarize")
      const catalog: any = yield* mcp.resourceCatalog()
      expect(catalog.resources.map((resource: any) => `${resource.server} ${resource.uri}`)).toContain("docs docs://guide")
      expect(catalog.templates.map((template: any) => `${template.server} ${template.uriTemplate}`)).toContain("docs docs://{page}")
      expect(launched(secondPid)).toBe(false)

      const prompt: any = yield* mcp.prompt({ server: "docs", name: "summarize" })
      expect(prompt?.messages?.[0]?.content?.text).toBe("summarize it")
      expect(launched(secondPid)).toBe(true)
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
      [listingKey("known", known(knownPid) as never, ROOT)!]: { tools: [tool] },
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
