import { CODEPUPPY_BOOTSTRAP_VERSION } from "@opencode/util/codepuppy-bootstrap"
// DESIGN-connector-local-reach §4.4, the engine side (packages/core/src/mcp/{connection,client,index}.ts), measured on the
// production McpConnection / Mcp.Service with the real stdio fixture (fixture/codepuppy-mcp-startup-stdio.ts).
//
//   · One grant site: the host's reach grant reaches the exact argv spawned, for a native command (hub_create's `node
//     server.js`) as for a package runner's prepared launch, and ends with the attempt. Red on origin/alpha: only package
//     preparation signed, so a native command's process saw no grant.
//   · A container entry: main's channel is the transport (SDK over the channel); no docker program, no package preparation,
//     no grant; released with the attempt.
//   · An app bridge that changed restarts its connector in place before the next use: one launch for concurrent uses, no
//     self-lock. A connector that failed before its app opened comes back through tools(). Red on origin/alpha: nothing asks
//     whether the bridge changed, so the connector is never restarted. A server seen for the first time starts once to learn
//     its tools and stops until its first use (#2000 item 21); that learning launch has its own grant, revoked as it stops,
//     and launches are counted from the point it has stopped.
import { afterAll, describe, expect, test } from "bun:test"
import { spawn } from "node:child_process"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { createInterface } from "node:readline"
import type { ConnectorChannel, ConnectorLaunchHost, LauncherEnvironment } from "@opencode/util/codepuppy-connector-launch"
import { publishConnectorLaunchHost } from "@opencode/util/codepuppy-connector-launch"

const ROOT = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-local-reach-")))
const STATE = path.join(ROOT, "engine-state")

const { Effect, Fiber, Layer, Stream } = await import("effect")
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
const { McpConnection } = await import("@opencode/core/mcp/connection")
const { Environment } = await import("@opencode/core/environment/index")
const { Global } = await import("@opencode/util/global")
const { __resetCodePuppyBootstrapForTests, parseCodePuppyBootstrap, publishCodePuppyBootstrap } = await import("@opencode/util/codepuppy-bootstrap")
const { AbsolutePath } = await import("@opencode/core/schema")
const { State } = await import("@opencode/core/state")
const { KeyedMutex } = await import("@opencode/core/effect/keyed-mutex")
const { TestClock } = await import("effect/testing")
const { hostEnvironmentLayer } = await import("./fixture/environment")
const { mcpServices, mcpTarget } = await import("./fixture/codepuppy-mcp-services")
const { location } = await import("./fixture/location")
const { registerIntegrationPolicy } = await import("./fixture/policy")
const { testEffect } = await import("./lib/effect")

const FIXTURE = path.join(import.meta.dir, "fixture/codepuppy-mcp-startup-stdio.ts")
const file = (name: string) => path.join(ROOT, `${name}-${crypto.randomUUID()}`)
const unused = async (): Promise<never> => { throw new Error("unused host port") }
const launchers: LauncherEnvironment = { platform: "darwin-arm64", pinSet: "a".repeat(64), uv: path.join(ROOT, "uv"), uvx: path.join(ROOT, "uvx"), node: path.join(ROOT, "node"), npmCli: path.join(ROOT, "npm.js"), npxCli: path.join(ROOT, "npx.js"), runtimeRoot: path.join(ROOT, "runtime"), pythonFileId: "python/darwin-arm64/3.12.16-20261124", packageManagerEnv: {}, environment: {}, firstPartyCacheRoots: {} }
const local = (environment: Record<string, string> = {}) => new ConfigMCP.Local({ type: "local", command: [process.execPath, FIXTURE], environment } as never)
const launchOf = (launchFile: string) => JSON.parse(fs.readFileSync(launchFile, "utf8")) as { argv: string[]; grant?: string; stateHome?: string }

// The published host (once per process): every local launch is granted; `bridges` says whether a server's bridge is current.
const reaches: { server: string; argv: string[]; grant: string; revoked: boolean }[] = []
const bridges: Record<string, boolean> = {}
const published: ConnectorLaunchHost = {
  ensureFile: unused, prepareFiles: unused, beginEgress: unused, egressEvidence: async () => [], endEgress() {}, changed() {},
  resolveAssets: async () => launchers,
  runtimeDependencies: async () => ({ runtimeDep: [], executables: {}, missing: [] }),
  reach: async (identity, _requested, launch) => {
    const grant = { server: identity.server, argv: [...launch], grant: "grant-" + identity.attempt, revoked: false }
    reaches.push(grant)
    bridges[identity.server] = true // the new launch records the bridge it got, which is the app's current one
    return { environment: { CODEPUPPY_EXEC_GRANT: grant.grant }, revoke: () => { grant.revoked = true } }
  },
  bridgeCurrent: async (server) => bridges[server.server] ?? true,
}
publishConnectorLaunchHost(published)
__resetCodePuppyBootstrapForTests()
publishCodePuppyBootstrap(
  parseCodePuppyBootstrap({
    v: CODEPUPPY_BOOTSTRAP_VERSION,
    purpose: "interactive",
    paths: { userData: ROOT, globalRoot: ROOT, initialDirectory: ROOT, database: ":memory:", engineConfigDirectory: ROOT, engineStorage: { dataHome: ROOT, cacheHome: ROOT, stateHome: ROOT, data: ROOT, cache: ROOT, state: ROOT, database: ":memory:", config: ROOT }, standaloneConfigDirectory: ROOT, officeMcpManifest: path.join(ROOT, "no-office.json") },
    platform: { credentialRef: `{file:${path.join(ROOT, "codepuppy-secrets", "CODEPUPPY_API_KEY")}}` },
    webSearch: { killSwitch: false },
    policy: {},
    network: {},
    engine: { modelsFetch: false, filewatcher: true },
    skills: { factoryDirs: [] },
    permission: {},
    switches: { modelsDisabled: false, identityDisabled: false, behaviorDisabled: false, promptRebrandDisabled: false, automationDisabled: false, readonlyDisabled: false, ecosystemInherit: false, extVerbose: false },
    sidecarGeneration: 7,
    launchers,
  }),
)
afterAll(() => {
  __resetCodePuppyBootstrapForTests()
  fs.rmSync(ROOT, { recursive: true, force: true })
})

const silentBus = Layer.mock(Bus.Service, { subscribe: () => Stream.never, publish: (definition: any, data: any) => Effect.succeed({ id: "evt", type: definition.type, data } as never) })
const noIntegration = () => Effect.die("unused integration service")
const mcpLayer = (servers: Record<string, unknown>) =>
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
          connection: { active: noIntegration, resolve: noIntegration, key: noIntegration, external: noIntegration, activate: noIntegration, remove: noIntegration, status: noIntegration },
          oauth: { connect: noIntegration, status: noIntegration, complete: noIntegration, cancel: noIntegration },
          command: { connect: noIntegration, status: noIntegration, cancel: noIntegration },
        } as never),
        Layer.mock(Credential.Service, { list: () => Effect.succeed([]) } as never),
        Layer.succeed(Global.Service, Global.Service.of(Global.make({ state: STATE }))),
        hostEnvironmentLayer,
      ),
    ),
    Layer.provideMerge(silentBus),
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
const echo = (server: string, text: string) =>
  Effect.gen(function* () {
    const result: any = yield* (yield* Mcp.Service).callTool({ server, name: "echo", args: { text } })
    return result.content.map((part: any) => part.text).join("")
  })
const launchesOf = (server: string) => reaches.filter((grant) => grant.server === server)
/** #2000 item 21: the launch at `index` was a first-seen server's learning launch; it has stopped and its grant is revoked. */
const learningStopped = (server: string, index: number) =>
  until(Effect.sync(() => (launchesOf(server)[index]?.revoked ? launchesOf(server)[index] : undefined)), `${server} learning launch stopped`)

/** One McpConnection over a given host, started and stopped in its own scope. */
type Preparation = NonNullable<import("@opencode/core/mcp/connection").McpConnection.Input["localLaunch"]>["packagePreparation"]
const startOnce = (host: ConnectorLaunchHost, config: InstanceType<typeof ConfigMCP.Local>, packagePreparation?: Preparation) => Effect.runPromise(starting(host, config, packagePreparation))
const starting = (host: ConnectorLaunchHost, config: InstanceType<typeof ConfigMCP.Local>, packagePreparation?: Preparation) =>
  Effect.scoped(Effect.gen(function* () {
    const environment = yield* Environment.Service
    const scope = yield* Effect.scope
    const failures: unknown[] = []
    const codes: (string | undefined)[] = []
    const connection = McpConnection.make({
      spec: { name: "reach", target: mcpTarget(config), directory: ROOT }, endpointLoads: KeyedMutex.makeUnsafe<string>(), environment, scope, fetch: globalThis.fetch,
      authProvider: Effect.succeed(undefined), elicitation: { create: () => Effect.die("unused"), complete: () => Effect.void },
      lock: (effect) => effect, callbacks: (effect) => Effect.runFork(effect), fork: (effect) => Effect.runFork(effect),
      localLaunch: { sidecarGeneration: "7", runtimeRoot: launchers.runtimeRoot, secrets: [], host, ...(packagePreparation ? { packagePreparation } : {}) },
      events: { connecting: Effect.void, connected: Effect.void, failed: (status: unknown, _refusal: unknown, cause?: { code: string }) => Effect.sync(() => void (failures.push(status), codes.push(cause?.code))), settled: Effect.void, closed: () => Effect.void, changed: () => Effect.void },
    })
    yield* connection.start
    const tools = connection.tools?.map((tool) => tool.name)
    const text = connection.client ? (yield* connection.client.callTool({ name: "echo", args: { text: "through" } })).content : undefined
    yield* connection.stop
    return { tools, text, failures, codes }
  })).pipe(Effect.provide(hostEnvironmentLayer))

describe("one grant site: the launch the connection spawns carries the host's reach grant", () => {
  test("a native command (hub_create's node server.js) and a package runner's prepared launch both get it, for their exact argv", async () => {
    const granted: { argv: string[]; requested: string[]; revoked: boolean }[] = []
    const host: ConnectorLaunchHost = {
      ...published,
      reach: async (identity, requested, launch) => {
        const grant = { argv: [...launch], requested: [...requested.command], revoked: false }
        granted.push(grant)
        return { environment: { CODEPUPPY_EXEC_GRANT: "grant-" + identity.attempt, XDG_STATE_HOME: "/main/state" }, revoke: () => { grant.revoked = true } }
      },
    }
    const nativeFile = file("native-launch.json")
    const native = local({ CODEPUPPY_MCP_LAUNCH_FILE: nativeFile })
    expect(await startOnce(host, native)).toMatchObject({ tools: ["echo"], failures: [] })
    expect(granted).toEqual([{ argv: [process.execPath, FIXTURE], requested: [process.execPath, FIXTURE], revoked: true }])
    // The grant rides on top of the configured environment; the bridge connector reads the user's own state directory.
    expect(launchOf(nativeFile)).toMatchObject({ grant: expect.stringMatching(/^grant-/), stateHome: "/main/state" })

    const packageFile = file("package-launch.json")
    const prepared = [process.execPath, FIXTURE, "--prepared"] as [string, ...string[]]
    const result = await startOnce(host, new ConfigMCP.Local({ type: "local", command: ["uvx", "mcp-for-blender@2.5.0"], environment: { CODEPUPPY_MCP_LAUNCH_FILE: packageFile } } as never), () =>
      Effect.succeed({ runner: "uv-tool" as const, key: "prepared", command: prepared, cwd: ROOT, environment: { CODEPUPPY_MCP_LAUNCH_FILE: packageFile, PATH: process.env.PATH ?? "" } }))
    expect(result).toMatchObject({ tools: ["echo"], failures: [] })
    expect(granted.at(-1)).toEqual({ argv: prepared, requested: ["uvx", "mcp-for-blender@2.5.0"], revoked: true })
    expect(launchOf(packageFile)).toMatchObject({ argv: ["--prepared"], grant: expect.stringMatching(/^grant-/), stateHome: "/main/state" })
  })

  test("a container launch: main's channel is the transport, and nothing on this Mac is prepared, granted or spawned for it", async () => {
    // The channel's far end is a real MCP server process, as main proxies a container's attach stream.
    const calls: string[] = []
    let released = 0
    const host: ConnectorLaunchHost = {
      ...published,
      runtimeDependencies: async () => { calls.push("runtime-dependencies"); return { runtimeDep: [], executables: {}, missing: [] } },
      reach: async () => { calls.push("reach"); return undefined },
      container: async (_identity, requested) => {
        if (requested.command[0] !== "docker") return undefined
        const child = spawn(process.execPath, [FIXTURE], { stdio: ["pipe", "pipe", "pipe"], env: { ...process.env } })
        const messages: ((message: string) => void)[] = []
        const ends: ((end: { exitCode?: number; stderrTail: string }) => void)[] = []
        createInterface({ input: child.stdout! }).on("line", (line) => { for (const listener of messages) listener(line) })
        child.on("exit", (code) => { for (const listener of ends) listener({ exitCode: code ?? undefined, stderrTail: "" }) })
        const channel: ConnectorChannel = {
          send: (message) => void child.stdin!.write(message + "\n"),
          close: () => void child.stdin!.end(),
          onMessage: (listener) => void messages.push(listener),
          onEnd: (listener) => void ends.push(listener),
        }
        return { launch: { runner: "container", key: "container", command: ["docker", "example/image@sha256:" + "a".repeat(64)], channel }, release: () => { released++; child.kill() } }
      },
    }
    const result = await startOnce(host, new ConfigMCP.Local({ type: "local", command: ["docker", "example/image@sha256:" + "a".repeat(64)] } as never))
    expect(result).toMatchObject({ tools: ["echo"], text: [{ type: "text", text: "through" }], failures: [] })
    expect(calls).toEqual([])
    expect(released).toBe(1)
    // Main's structured failure fails the start with its own kind (Docker missing is not "unknown").
    const missing = await startOnce({ ...host, container: async () => { throw { kind: "docker", state: "not-installed" } } }, new ConfigMCP.Local({ type: "local", command: ["docker", "example/image@sha256:" + "a".repeat(64)] } as never))
    expect(missing.tools).toBeUndefined()
    expect(JSON.stringify(missing.failures)).toContain("docker")
  })
})

// The far end is main's: a real MCP server process per start, as main proxies what a container writes.
describe("what became of a container is told as of any other connector", () => {
  const image = "example/image@sha256:" + "a".repeat(64)
  const docker = new ConfigMCP.Local({ type: "local", command: ["docker", image] } as never)
  const contained = (environment: Record<string, string>) => {
    const runs = { started: 0, released: 0 }
    const host: ConnectorLaunchHost = {
      ...published,
      container: async () => {
        runs.started++
        const child = spawn(process.execPath, [FIXTURE], { stdio: ["pipe", "pipe", "pipe"], env: { ...process.env, ...environment } })
        const messages: ((message: string) => void)[] = []
        const ends: ((end: { exitCode?: number; stderrTail: string }) => void)[] = []
        let stderrTail = ""
        child.stderr!.on("data", (chunk) => { stderrTail += chunk })
        child.stdin!.on("error", () => {}) // it may have ended
        createInterface({ input: child.stdout! }).on("line", (line) => { for (const listener of messages) listener(line) })
        child.on("close", (code) => { for (const listener of ends) listener({ exitCode: code ?? undefined, stderrTail }) })
        const channel: ConnectorChannel = {
          send: (message) => void child.stdin!.write(message + "\n"),
          close: () => void child.stdin!.end(),
          onMessage: (listener) => void messages.push(listener),
          onEnd: (listener) => void ends.push(listener),
        }
        let released = false
        return { launch: { runner: "container", key: "container", command: ["docker", image], channel }, release: () => { if (!released) runs.released++; released = true; child.kill() } }
      },
    }
    return { host, runs }
  }

  test("one that ends before it answers is told by its exit code, not as a closed connection", async () => {
    const { host, runs } = contained({ CODEPUPPY_MCP_EXIT_STDERR: "the key sk-SECRET is wrong" })
    const result = await startOnce(host, docker)
    expect(result.failures).toEqual([{ status: "failed", error: "MCP server process exited with code 3" }])
    expect(result.codes).toEqual(["spawn_failed"])
    expect(runs).toEqual({ started: 2, released: 2 })
  })

  test("a server that ends at the version probe is started once more without it, as one on this computer is", async () => {
    const { host, runs } = contained({ CODEPUPPY_MCP_EXIT_ON_PROBE: "1" })
    expect(await startOnce(host, docker)).toMatchObject({ tools: ["echo"], text: [{ type: "text", text: "through" }], failures: [] })
    expect(runs).toEqual({ started: 2, released: 2 })
  })

  test("what is missing for a container has a code of its own", async () => {
    for (const [failure, code] of [
      [{ kind: "docker", state: "not-installed" }, "docker_missing"],
      [{ kind: "docker", state: "not-running" }, "docker_stopped"],
      [{ kind: "download", detail: "no route to host" }, "download_failed"],
      [{ kind: "unknown", detail: "container create: 500" }, "spawn_failed"],
    ] as const) {
      const result = await startOnce({ ...published, container: async () => { throw failure } }, docker)
      expect(result.codes).toEqual([code])
    }
  })

  test("a container on its way is announced as such, and is given back at once when nobody waits for it", async () => {
    const phases: string[] = []
    let waiting: AbortSignal | undefined
    const asked = Promise.withResolvers<void>()
    const host: ConnectorLaunchHost = {
      ...published,
      changed: (snapshot) => { phases.push(snapshot.state.phase === "preparing" && "detail" in snapshot.state.progress ? snapshot.state.progress.detail! : snapshot.state.phase) },
      container: (_identity, _requested, by) => {
        waiting = by?.signal
        asked.resolve()
        return new Promise(() => {}) // an image of a gigabyte
      },
    }
    const start = Effect.runFork(starting(host, docker))
    await asked.promise
    expect(phases).toContain("Preparing container")
    expect(waiting?.aborted).toBe(false)
    // The user switches the connector off.
    await Effect.runPromise(Fiber.interrupt(start))
    expect(waiting?.aborted).toBe(true)
  })
})

describe("an app bridge that changed restarts its connector in place", () => {
  const launchFile = file("bridge-launch.json")
  testEffect(mcpLayer({ bridge: local({ CODEPUPPY_MCP_LAUNCH_FILE: launchFile }) })).live("two concurrent uses after the app reopened restart it once and both answer", () =>
    Effect.gen(function* () {
      // First seen, it starts once to learn its tools, under its own grant, and that grant ends when it stops.
      const learning = yield* learningStopped("bridge", 0)
      expect(launchOf(launchFile).grant).toBe(learning.grant)
      const learned = launchesOf("bridge").length
      expect(yield* echo("bridge", "before")).toBe("before") // its first use starts it, with a grant of its own
      expect(launchesOf("bridge")).toHaveLength(learned + 1)
      const used = launchesOf("bridge").at(-1)!
      expect(used.revoked).toBe(false)
      expect(used.grant).not.toBe(learning.grant)
      expect(launchOf(launchFile).grant).toBe(used.grant)
      bridges.bridge = false // the app reopened on another port
      const answers = yield* Effect.all([echo("bridge", "a"), echo("bridge", "b")], { concurrency: 2 }).pipe(Effect.timeout("30 seconds"))
      expect(answers).toEqual(["a", "b"])
      expect(launchesOf("bridge")).toHaveLength(learned + 2) // both uses: exactly one launch
      expect(used.revoked).toBe(true)
      expect(launchOf(launchFile).grant).toBe(launchesOf("bridge").at(-1)!.grant)
    }),
  )

  const appOpen = file("app-open")
  const lateLaunch = file("late-launch.json")
  testEffect(mcpLayer({ late: local({ CODEPUPPY_MCP_EXIT_UNLESS_FILE: appOpen, CODEPUPPY_MCP_LAUNCH_FILE: lateLaunch }) })).live("a connector that failed before its app opened comes back through tools() once it opens", () =>
    Effect.gen(function* () {
      yield* until(statusOf("late").pipe(Effect.map((status: any) => (status?.status === "failed" ? status : undefined))), "late failed")
      const failedLaunches = launchesOf("late").length
      fs.writeFileSync(appOpen, "open")
      // Control arm: the app opening changes nothing by itself while the bridge reads current.
      yield* Effect.promise(() => Bun.sleep(300))
      expect(yield* toolNames).not.toContain("late/echo")
      bridges.late = false // the app's endpoints are no longer what the failed launch recorded
      yield* toolNames
      // It comes back: never seen running, it starts to learn its tools, under its own grant, and stops until its first use.
      const learning = yield* learningStopped("late", failedLaunches)
      expect(launchOf(lateLaunch).grant).toBe(learning.grant)
      const learned = launchesOf("late").length
      yield* until(statusOf("late").pipe(Effect.map((status: any) => (status?.status === "connected" ? status : undefined))), "late connected")
      expect(yield* toolNames).toContain("late/echo")
      expect(yield* echo("late", "works")).toBe("works")
      expect(launchesOf("late")).toHaveLength(learned + 1)
      expect(launchOf(lateLaunch).grant).toBe(launchesOf("late").at(-1)!.grant)
    }),
  )
})

// The host opens Docker for a start somebody waits for, and for no other once the user closed it. Red if a start the
// engine makes by itself is told as one of the user, if the connector leaves the chat with Docker, or if its next use
// does not say that it is one.
describe("Docker that the user closed", () => {
  const image = "example/closed@sha256:" + "b".repeat(64)
  const docker = { isOpen: true, opened: 0, asked: [] as (boolean | undefined)[], running: undefined as ReturnType<typeof spawn> | undefined }
  const [listed, called] = [file("closed-tools.json"), file("closed-calls")]
  const inputSchema = { type: "object" }
  fs.writeFileSync(listed, JSON.stringify(["echo", "slow"].map((name) => ({ name, description: name, inputSchema }))))
  published.container = async (_identity, _requested, by) => {
    docker.asked.push(by?.asked)
    if (!docker.isOpen && !by?.asked) throw { kind: "docker", state: "not-running" }
    if (!docker.isOpen) docker.opened++
    docker.isOpen = true
    const child = spawn(process.execPath, [FIXTURE], { stdio: ["pipe", "pipe", "ignore"], env: { ...process.env, CODEPUPPY_MCP_TOOLS_FILE: listed, CODEPUPPY_MCP_CALL_LOG: called } })
    docker.running = child
    child.stdin!.on("error", () => {}) // it may have ended
    const lines = createInterface({ input: child.stdout! })
    const channel: ConnectorChannel = {
      send: (message) => void child.stdin!.write(message + "\n"),
      close: () => void child.stdin!.end(),
      onMessage: (listener) => void lines.on("line", listener),
      onEnd: (listener) => void child.on("close", (code) => listener({ exitCode: code ?? undefined, stderrTail: "" })),
    }
    return { launch: { runner: "container", key: "container", command: ["docker", image], channel }, release: () => void child.kill() }
  }
  const starts = (count: number) => until(Effect.sync(() => (docker.asked.length >= count ? true : undefined)), `start ${count}`)
  const failed = until(statusOf("closed").pipe(Effect.map((status: any) => (status?.status === "failed" ? status : undefined))), "failed")
  const quits = Effect.sync(() => {
    docker.isOpen = false
    docker.running!.kill("SIGKILL")
  })

  testEffect(mcpLayer({ closed: new ConfigMCP.Local({ type: "local", command: ["docker", image] } as never) })).effect("stays closed until its connector is used or tested", () =>
    Effect.gen(function* () {
      yield* starts(1)
      yield* until(toolNames.pipe(Effect.map((names) => (names.includes("closed/echo") ? true : undefined))), "its tools")
      expect(yield* echo("closed", "first")).toBe("first")
      expect(docker.asked[0]).toBe(false) // it was made to learn its tools
      const used = docker.asked.length

      yield* quits
      yield* failed
      yield* TestClock.adjust("30 seconds")
      yield* starts(used + 1)
      const stopped: any = yield* until(statusOf("closed").pipe(Effect.map((status: any) => (status?.error?.startsWith("[codepuppy:docker_stopped]") ? status : undefined))), "named")
      expect(stopped.status).toBe("failed")
      yield* TestClock.adjust("15 minutes")
      yield* Effect.promise(() => Bun.sleep(300))
      expect({ asked: docker.asked.slice(used), opened: docker.opened }).toEqual({ asked: [false], opened: 0 })

      // The chat still has it, and its next use is what opens Docker.
      expect(yield* toolNames).toContain("closed/echo")
      expect(yield* echo("closed", "again")).toBe("again")
      expect({ asked: docker.asked.slice(used), opened: docker.opened }).toEqual({ asked: [false, true], opened: 1 })

      yield* quits
      yield* failed
      yield* (yield* Mcp.Service).connect("closed") // the user tests it
      expect({ asked: docker.asked.slice(used), opened: docker.opened }).toEqual({ asked: [false, true, true], opened: 2 })
      expect((yield* statusOf("closed"))?.status).toBe("connected")
    }),
  )

  testEffect(mcpLayer({ off: new ConfigMCP.Local({ type: "local", command: ["docker", image] } as never) })).live("switched off in the middle of a call, the call ends with its container and nothing of it is offered", () =>
    Effect.gen(function* () {
      const mcp = yield* Mcp.Service
      yield* until(toolNames.pipe(Effect.map((names) => (names.includes("off/slow") ? true : undefined))), "its tools")
      const underWay = yield* Effect.forkChild(mcp.callTool({ server: "off", name: "slow", args: { ms: 600_000 } }).pipe(Effect.exit))
      yield* until(Effect.sync(() => (fs.existsSync(called) && fs.readFileSync(called, "utf8").includes("slow") ? true : undefined)), "the call")
      const container = docker.running!
      yield* mcp.disconnect("off")
      const ended = yield* Fiber.join(underWay).pipe(Effect.timeout("20 seconds"))
      expect(ended._tag).toBe("Failure")
      yield* until(Effect.sync(() => (container.exitCode !== null || container.signalCode !== null ? true : undefined)), "its container is gone")
      expect(yield* toolNames).not.toContain("off/slow")
      const made = docker.asked.length
      expect((yield* mcp.callTool({ server: "off", name: "echo", args: { text: "x" } }).pipe(Effect.exit))._tag).toBe("Failure")
      expect(docker.asked).toHaveLength(made)
    }),
  )
})
