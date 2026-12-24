import { spawn } from "node:child_process"
import { createRequire } from "node:module"
import { tmpdir } from "node:os"
import { packageManagerScannerCode } from "../../../ext/scripts/package-manager-build"
import { afterAll, afterEach, beforeAll, expect, test } from "bun:test"
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync, existsSync } from "node:fs"
import { join } from "node:path"
import { createHostCodeFixture } from "../../test-component/host-code-fixture"
import { engineAuthorization } from "../../../ext/host/main/engine-authorization"
import type { EnginePurpose, HostCodeBeginRequest, HostCodeSettle } from "../../../ext/host/shared/host-code"

const buildRoot = mkdtempSync(join(tmpdir(), "host-code-node-engines-"))
let driverBundle = "",
  workerFile = "",
  electron = ""
beforeAll(async () => {
  const built = Bun.spawn([process.execPath, "../ext/scripts/build-engine.ts", "--out", "dist-engine"], {
    cwd: join(import.meta.dir, "../.."),
    env: { ...process.env, NODE_ENV: "production" },
    stdout: "pipe",
    stderr: "pipe",
  })
  const [status, stdout, stderr] = await Promise.all([
    built.exited,
    new Response(built.stdout).text(),
    new Response(built.stderr).text(),
  ])
  expect(status, stdout + stderr).toBe(0)
  const require = createRequire(import.meta.url)
  electron = require("electron") as string
  const engine = join(buildRoot, "engine.mjs")
  writeFileSync(
    engine,
    `import __cjs_mod__ from "node:module";
const __filename = import.meta.filename;
const __dirname = import.meta.dirname;
const require = __cjs_mod__.createRequire(import.meta.url);
` + readFileSync(join(import.meta.dir, "../../dist-engine/engine.mjs"), "utf8"),
  )
  cpSync(join(import.meta.dir, "../../dist-engine/assets"), join(buildRoot, "assets"), { recursive: true })
  const driver = join(import.meta.dir, "../../test-fixtures/runtime-plugins/engine-driver.ts")
  const bundled = await Bun.build({
    entrypoints: [driver, join(import.meta.dir, "../../../ext/host/main/execution-file-worker.ts")],
    outdir: buildRoot,
    naming: "[name].mjs",
    target: "node",
    conditions: ["node"],
    format: "esm",
    plugins: [
      {
        name: "production-engine",
        setup(build) {
          build.onResolve({ filter: /engine-embed$/ }, (args) =>
            args.importer === driver ? { path: engine, external: true } : undefined,
          )
          build.onResolve({ filter: /^jsonc-parser$/ }, () => ({
            path: require.resolve("jsonc-parser"),
            external: true,
          }))
          build.onResolve({ filter: /^virtual:codepuppy-shell-scan$/ }, () => ({
            path: "scanner",
            namespace: "scanner",
          }))
          build.onLoad({ filter: /.*/, namespace: "scanner" }, () => ({
            contents: packageManagerScannerCode(),
            loader: "ts",
          }))
        },
      },
    ],
  })
  expect(bundled.success, String(bundled.logs)).toBe(true)
  driverBundle = join(buildRoot, "engine-driver.mjs")
  workerFile = join(buildRoot, "execution-file-worker.mjs")
}, 120_000)
afterAll(() => {
  rmSync(buildRoot, { recursive: true, force: true })
})

const cleanup: Array<() => Promise<void>> = []
afterEach(async () => {
  for (const close of cleanup.splice(0).reverse()) await close()
})
const source = `import { appendFileSync } from 'node:fs';
appendFileSync(process.env.CP_RUNTIME_MARKER, JSON.stringify({pid:process.pid, phase:'import'})+'\\n');
if(process.env.CP_RUNTIME_CASE==='import-exit') process.exit(0);
if(process.env.CP_RUNTIME_CASE==='startup-stall') for(;;){}
if(process.env.CP_RUNTIME_CASE==='import-throw') throw Error('scenario import');
export default { id: process.env.CP_RUNTIME_CASE==='reserved-id' ? 'codepuppy.ext' : 'runtime.probe', setup:async()=>{
appendFileSync(process.env.CP_RUNTIME_MARKER, JSON.stringify({pid:process.pid, phase:'setup'})+'\\n');
if(process.env.CP_RUNTIME_CASE==='setup-throw') throw Error('scenario setup');
}};`

async function waitFor(check: () => boolean, budget = 15_000) {
  const end = Date.now() + budget
  while (!check()) {
    if (Date.now() >= end) throw Error("scenario condition timed out")
    await new Promise((resolve) => setTimeout(resolve, 20))
  }
}
async function fixture() {
  const f = await createHostCodeFixture(source)
  cleanup.push(f.close)
  await f.add()
  f.clock.value = Date.now()
  const pulse = setInterval(() => {
    f.clock.value = Date.now()
    void f.supervisor.tick()
  }, 250)
  cleanup.push(async () => {
    clearInterval(pulse)
  })
  return f
}
async function launchEngine(
  f: Awaited<ReturnType<typeof fixture>>,
  purpose: EnginePurpose,
  generation: number,
  mode = "normal",
) {
  const root = join(f.root, `${purpose}-${generation}`)
  for (const part of [
    root,
    join(root, "home"),
    join(root, "data"),
    join(root, "cache"),
    join(root, "state"),
    join(root, "config"),
  ])
    mkdirSync(part, { recursive: true })
  const snapshot = f.snapshot()
  const target = snapshot.packages[0]!.entries.find((item) => item.hostCode)?.hostCode
  if (!target || target.materialization !== "copy") throw Error("copy binding expected")
  const input = join(root, "input.json"),
    marker = join(f.root, "executed.jsonl")
  writeFileSync(
    input,
    JSON.stringify({ purpose, generation, root, worker: workerFile, snapshot, target: target.loadTarget }),
  )
  let ready: { url: string; pid: number } | undefined
  f.supervisor.start(purpose, generation, () => {
    child.kill("SIGKILL")
  })
  const child = spawn(electron, [driverBundle, input], {
    cwd: root,
    env: {
      ...process.env,
      ELECTRON_RUN_AS_NODE: "1",
      HOME: join(root, "home"),
      XDG_DATA_HOME: join(root, "data"),
      XDG_CACHE_HOME: join(root, "cache"),
      XDG_STATE_HOME: join(root, "state"),
      XDG_CONFIG_HOME: join(root, "config"),
      OPENCODE_DB: join(root, "sessions.db"),
      CP_RUNTIME_MARKER: marker,
      CP_RUNTIME_CASE: mode,
    },
    stdio: ["ignore", "pipe", "pipe", "ipc"],
  })
  const logs: string[] = []
  child.stdout?.on("data", (value) => logs.push(String(value)))
  child.stderr?.on("data", (value) => logs.push(String(value)))
  child.on("message", (message: unknown) => {
    if (!message || typeof message !== "object" || !("type" in message)) return
    if (message.type === "engine.heartbeat") {
      f.clock.value = Date.now()
      f.supervisor.heartbeat(purpose, generation)
    }
    if (message.type === "host-code.begin") {
      const request = message as HostCodeBeginRequest
      void f.supervisor.begin(purpose, generation, request).then((result) => {
        if (child.connected) child.send({ type: "host-code.begin.reply", requestId: request.requestId, result })
      })
    }
    if (message.type === "host-code.settle") {
      const request = message as HostCodeSettle
      void f.supervisor.settle(purpose, generation, request).then(() => {
        if (child.connected) child.send({ type: "host-code.settle.reply", requestId: request.requestId, ok: true })
      })
    }
    if (message.type === "runtime.ready") {
      ready = message as unknown as { url: string; pid: number }
      f.supervisor.ready(purpose, generation)
    }
  })
  const exited = new Promise<number | null>((resolve, reject) => {
    child.once("exit", (code) => resolve(code))
    child.once("error", reject)
  })
  const output = exited.then(() => logs.join("\n"))
  const ended = exited.then(async (code) => {
    f.clock.value = Date.now()
    await f.supervisor.onEngineFailed({
      purpose,
      generation,
      stage: ready ? "post-ready" : "pre-ready",
      cause: "engine-exit",
    })
    return code
  })
  cleanup.push(async () => {
    if (child.exitCode === null) {
      await f.supervisor.plannedStop(purpose, generation)
      child.kill("SIGKILL")
      await ended
    }
    await output
  })
  return {
    child,
    ended,
    output,
    marker,
    async ready() {
      await waitFor(() => !!ready || child.exitCode !== null)
      if (!ready) throw Error(await output)
      return ready
    },
    async stop() {
      await f.supervisor.plannedStop(purpose, generation)
      child.send({ type: "runtime.stop" })
      await ended
    },
  }
}

// Scenario/nightly: real independent OS engines, actual module loader, checkpoint ledger and TCP APIs.
test("interactive and automation engine PIDs and databases are separate and automation never evaluates the enabled runtime", async () => {
  const f = await fixture()
  const interactive = await launchEngine(f, "interactive", 1)
  const automation = await launchEngine(f, "automation", 1)
  const [first, second] = await Promise.all([interactive.ready(), automation.ready()])
  console.log(
    JSON.stringify({
      interactivePID: first.pid,
      automationPID: second.pid,
      node: "Electron Node 24",
      interactiveURL: first.url,
      automationURL: second.url,
    }),
  )
  expect(first.pid).not.toBe(second.pid)
  expect(first.url).not.toBe(second.url)
  await waitFor(() => existsSync(interactive.marker))
  expect(existsSync(interactive.marker), JSON.stringify(f.phases())).toBe(true)
  expect(readFileSync(interactive.marker, "utf8")).toContain(`"pid":${first.pid}`)
  expect(readFileSync(interactive.marker, "utf8")).not.toContain(`"pid":${second.pid}`)
  expect(existsSync(join(f.root, "interactive-1/sessions.db"))).toBe(true)
  expect(existsSync(join(f.root, "automation-1/sessions.db"))).toBe(true)
  await automation.stop()
  expect(
    (await fetch(first.url + "/api/info", { headers: { authorization: engineAuthorization("runtime-engine-test") } }))
      .status,
  ).toBe(200)
  await interactive.stop()
  expect(f.rows()[0]!.tripped_at).toBeNull()
}, 45_000)

test.each(["import-exit", "import-throw", "setup-throw", "reserved-id"])(
  "real %s quarantines before a clean engine can create a new session",
  async (mode) => {
    const f = await fixture()
    const failed = await launchEngine(f, "interactive", 1, mode)
    if (mode === "import-exit") await failed.ended
    else await failed.ready()
    await waitFor(() => f.rows()[0]?.tripped_at !== null)
    expect(f.rows()[0]!.trip_reason).toBe(
      mode === "import-exit" ? "engine-exit" : mode === "reserved-id" ? "reserved-id" : "load-failed",
    )
    if (failed.child.exitCode === null) await failed.stop()
    const clean = await launchEngine(f, "interactive", 2)
    expect((await clean.ready()).pid).not.toBe(failed.child.pid)
    expect(f.decisions).toEqual(["clean-restart"])
    await clean.stop()
  },
  45_000,
)

test("real post-healthy process crash still quarantines after sixty seconds", async () => {
  const f = await fixture()
  const engine = await launchEngine(f, "interactive", 1)
  await engine.ready()
  await waitFor(() => f.phases().some((row) => row.phase === "healthy"), 75_000)
  engine.child.kill("SIGKILL")
  await engine.ended
  expect(f.rows()[0]!.trip_reason).toBe("engine-exit")
}, 90_000)

test("real blocked event loop loses heartbeats and is killed outside the engine", async () => {
  const f = await fixture()
  const engine = await launchEngine(f, "interactive", 1)
  await engine.ready()
  engine.child.send({ type: "runtime.hang" })
  await engine.ended
  expect(f.rows()[0]!.trip_reason).toBe("heartbeat-lost")
}, 45_000)

test("real import event-loop stall is quarantined by the sixty-second startup watchdog", async () => {
  const f = await fixture()
  const engine = await launchEngine(f, "interactive", 1, "startup-stall")
  await engine.ended
  expect(f.rows()[0]!.trip_reason).toBe("startup-stall")
}, 75_000)

test("real duplicate non-reserved ID settles the later package without leaving it importing", async () => {
  const f = await fixture()
  await f.add("duplicate", true, source + "\n// distinct second package bytes\n")
  const engine = await launchEngine(f, "interactive", 1)
  await engine.ready()
  await waitFor(() => f.rows().some((row) => row.trip_reason === "load-failed"))
  expect(f.rows().filter((row) => row.tripped_at !== null)).toHaveLength(1)
  expect(
    f.store.read(
      (db) =>
        db
          .prepare(
            "SELECT a.phase FROM host_code_attempts a JOIN packages p ON p.pkg=a.pkg WHERE p.package_id='opencode:duplicate'",
          )
          .get()?.phase,
    ),
  ).toBe("failed")
  expect(f.phases()).toHaveLength(2)
  await engine.stop()
  expect(f.phases().every((row) => row.phase !== "importing")).toBe(true)
}, 45_000)

test("a real clean engine exit enters existing recovery instead of another automatic restart", async () => {
  const f = await fixture()
  const failed = await launchEngine(f, "interactive", 1, "import-exit")
  await failed.ended
  const clean = await launchEngine(f, "interactive", 2)
  await clean.ready()
  clean.child.send({ type: "runtime.exit" })
  await clean.ended
  expect(f.supervisor.requiresRecovery()).toBe(true)
  expect(f.decisions).toEqual(["clean-restart", "recovery"])
}, 45_000)
