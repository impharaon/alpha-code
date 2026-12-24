import { afterAll, expect, test } from "bun:test"
import { mkdtempSync, mkdirSync, rmSync } from "node:fs"
import { join, resolve } from "node:path"
import { spawnSync } from "node:child_process"
import { packageManagerShellSource } from "./package-manager-shell-transform"
import { projectDirectoryAccessSource } from "./file-access-transform"

const cache = resolve(import.meta.dirname, "../node_modules/.cache")
mkdirSync(cache, { recursive: true })
const root = mkdtempSync(join(cache, "prepared-shell-"))
afterAll(() => rmSync(root, { recursive: true, force: true }))
const packages = resolve(import.meta.dirname, "../..")
const core = join(packages, "core/src/shell.ts")
const files = ["core/src/shell", "core/src/plugin/hooks", "core/src/plugin/host", "plugin/src/effect/shell", "plugin/src/promise/shell", "plugin/src/promise/adapter"].map((file) => join(packages, `${file}.ts`))

test("H2 exact Core/Plugin adapters compile together and reject upstream drift", async () => {
  for (const file of files) {
    const delegated = packageManagerShellSource(await Bun.file(file).text(), file)!
    expect(() => new Bun.Transpiler({ loader: "ts" }).transformSync(projectDirectoryAccessSource(delegated, file) ?? delegated)).not.toThrow()
  }
  const actual = await Bun.file(core).text()
  for (const seam of ["        const args = ShellSelect.args(invocation.shell, invocation.command)", "          afterExit: outputDone.await,", "      yield* run.process.signal(\"SIGTERM\").pipe(Effect.ignore)"]) {
    expect(actual).toContain(seam)
    expect(() => packageManagerShellSource(actual.replace(seam, "moved()"), core)).toThrow("seam moved")
  }
})

/** The transformed Shell service of the engine, on Node, with the desktop's spawner: what the packaged sidecar runs. */
const bundle = async (script: string) => {
  const entry = join(root, `driver-${crypto.randomUUID()}.ts`)
  await Bun.write(entry, `
import { Duration, Effect, Layer, Stream } from "effect"
import { ChildProcessSpawner } from "effect/process/ChildProcessSpawner"
import { mkdirSync, mkdtempSync, readFileSync } from "node:fs"
import { join } from "node:path"
import { AppNodeBuilder } from ${JSON.stringify(join(packages, "core/src/effect/app-node-builder.ts"))}
import { LayerNode } from "@opencode/util/effect/layer-node"
import { Global } from "@opencode/util/global"
import { Config } from "@opencode/core/config"
import { Environment } from "@opencode/core/environment/index"
import { Location } from "@opencode/core/location"
import { PersistentPty } from "@opencode/core/persistent-pty"
import { PluginHooks } from "@opencode/core/plugin/hooks"
import { Project } from "@opencode/core/project"
import { Shell } from "@opencode/core/shell"
import { CrossSpawnSpawner } from ${JSON.stringify(join(packages, "ui-mac/engine/package-manager-spawner.ts"))}
const directory = mkdtempSync(join(${JSON.stringify(root)}, "run-"))
const at = (name: string) => join(directory, name)
const events: unknown[] = []
const delegate = (executionSource: string, more: object = {}) => ({
  executionSource,
  privateInput: { fd: 3, data: Buffer.from("private-test-bytes\\n") },
  bindProcess: async ({ pid }: { pid: number }) => { events.push({ bind: pid }) },
  cancel: async (reason: string) => { events.push({ cancel: reason }) },
  finish: async () => { events.push("finish") },
  ...more,
})
const toolCall = { sessionID: "ses_real", assistantMessageID: "msg_real", callID: "call_real" }
const prepare = (answer: (input: { command: string }) => unknown) => Effect.gen(function* () {
  yield* (yield* PluginHooks.Service).register("shell", "codepuppy.prepared" as never, ((event: { input: { command: string }; delegate?: unknown }) => Effect.sync(() => {
    events.push({ prepared: event.input })
    event.delegate = answer(event.input)
  })) as never)
})
const layer = AppNodeBuilder.build(LayerNode.group([Shell.node, PluginHooks.node]), [
  Location.node.replace(Layer.succeed(Location.Service, Location.Service.of({ directory, project: { id: Project.ID.global, directory, canonical: directory } } as never))),
  Global.node.replace(Global.layerWith({ data: at("data"), cache: at("cache"), config: at("config"), state: at("state"), tmp: at("tmp"), bin: at("bin"), log: at("log"), repos: at("repos") })),
  Config.node.replace(Config.testLayer()),
  Environment.node.replace(Layer.effect(Environment.Service, Effect.map(ChildProcessSpawner, (spawner) => Environment.local(spawner))).pipe(Layer.provide(LayerNode.compile(CrossSpawnSpawner.node)))),
  PersistentPty.node.replace(Layer.mock(PersistentPty.Service, { createPipe: () => Effect.fail(new PersistentPty.UnavailableError({ message: "disabled" })), listPipes: () => Effect.succeed([]), handoffPrepared: () => false } as never)),
])
const report = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
  const shell = yield* Shell.Service
${script}
})).pipe(Effect.provide(layer)) as never)
console.log("RESULT " + JSON.stringify({ report, events }))
process.exit(0)
`)
  const built = await Bun.build({
    entrypoints: [entry], target: "node", format: "esm", outdir: join(root, "out"), packages: "bundle", conditions: ["node"],
    external: ["electron", "bun:*", "bun"],
    plugins: [{ name: "prepared-shell", setup(build) {
      // Its Node entry is UMD, whose relative requires do not survive bundling; the engine build takes the module entry too.
      build.onResolve({ filter: /^jsonc-parser$/ }, ({ importer }) => ({ path: Bun.resolveSync("jsonc-parser", importer).replace("/umd/", "/esm/") }))
      build.onLoad({ filter: /\/(core|plugin)\/src\/.*\.ts$/ }, async ({ path }) => {
        const source = await Bun.file(path).text()
        return { loader: "ts", contents: packageManagerShellSource(source, path) ?? source }
      })
    } }],
  })
  if (!built.success) throw new AggregateError(built.logs)
  const result = spawnSync(Bun.which("node")!, [built.outputs[0].path], { cwd: root, encoding: "utf8", timeout: 30_000 })
  expect(result.status, result.stderr).toBe(0)
  return JSON.parse(result.stdout.split("\n").find((line) => line.startsWith("RESULT "))!.slice(7)) as { report: any; events: any[] }
}

test("H2 the engine's Shell prepares before the spawn and transmits a private fd through the real Node spawner", async () => {
  const { report, events } = await bundle(`
  yield* prepare(() => delegate("IFS= read -r proof <&3; exec 3<&-; [ \\"$proof\\" = private-test-bytes ] && printf delegated"))
  const info = yield* shell.create({ command: "printf original", shell: "/bin/sh", toolCall }, () => Effect.sync(() => { events.push("before") }))
  const ended = yield* shell.wait(info.id)
  return { info, ended, output: readFileSync(info.file, "utf8") }`)
  expect(events).toEqual([
    "before",
    { prepared: { fenced: true, shellID: report.info.id, sessionID: "ses_real", messageID: "msg_real", callID: "call_real", command: "printf original", cwd: report.info.cwd, shell: "/bin/sh" } },
    { bind: report.info.pid },
    "finish",
    ...events.slice(4),
  ])
  expect(events.slice(4).every((event) => event === "finish")).toBe(true)
  expect(report.ended).toMatchObject({ status: "exited", exit: 0, command: "printf original" })
  expect(JSON.stringify(report)).not.toContain("private-test-bytes")
  expect(report.output).toBe("delegated")
}, 60_000)

test("H2 a delegated Shell reports its timeout, stop, removal and failed bind; a shell of no tool call is not delegated", async () => {
  const { report, events } = await bundle(`
  const heard = (command: string, event: string) => { events.push(command + ": " + event) }
  yield* prepare(({ command }) => delegate("sleep 60", {
    bindProcess: async () => { heard(command, "bind"); if (command === "unbound") throw new Error("no lease") },
    cancel: async (reason: string) => heard(command, reason),
    finish: async () => heard(command, "finish"),
  }))
  const run = (command: string, options: object = {}) => shell.create({ command, shell: "/bin/sh", toolCall, ...options } as never)
  const timed = yield* shell.wait((yield* run("timed", { timeout: 200 })).id)
  const stopping = yield* run("stopped")
  yield* shell.stop(stopping.id, "killed")
  const stopped = yield* shell.wait(stopping.id)
  yield* shell.remove((yield* run("removed")).id)
  const unbound = yield* run("unbound").pipe(Effect.exit)
  const uncalled = yield* shell.create({ command: "printf direct", shell: "/bin/sh" } as never)
  yield* shell.wait(uncalled.id)
  yield* Effect.sleep(Duration.millis(500))
  return { timed: timed.status, stopped: stopped.status, unbound: unbound._tag, direct: readFileSync(uncalled.file, "utf8") }`)
  expect(report).toEqual({ timed: "timeout", stopped: "killed", unbound: "Failure", direct: "direct" })
  const heard = events.filter((event): event is string => typeof event === "string")
  for (const [command, reasons] of Object.entries({ timed: ["timeout"], stopped: ["cancelled"], removed: ["cancelled"], unbound: [] })) {
    const own = heard.filter((event) => event.startsWith(`${command}: `)).map((event) => event.slice(command.length + 2))
    expect({ command, events: own.filter((event) => event !== "finish") }).toEqual({ command, events: ["bind", ...reasons] })
    expect({ command, last: own.at(-1) }).toEqual({ command, last: "finish" })
  }
  expect(events.filter((event) => event.prepared).map((event) => event.prepared.command)).toEqual(["timed", "stopped", "removed", "unbound"])
}, 60_000)
