import { expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { createRequire } from "node:module"
import { dirname, join, resolve } from "node:path"
import { tmpdir, homedir } from "node:os"
import { mkdtemp, readFile, realpath, rm, writeFile } from "node:fs/promises"
import { renderProcessFenceProfile, resolveEngineRoots } from "../../../ext/host/main/process-fence-profile"
import { EventEmitter } from "node:events"
import { PassThrough, Writable } from "node:stream"
import { Effect, Layer, ManagedRuntime } from "effect"
import { layer } from "@effect/platform-node/NodeFileSystem"
import { FSUtil } from "@opencode/util/fs-util"
import { createExecutionFileClient } from "../../../ext/host/main/execution-file-client"
import { fileMessageReader, frameFileMessage } from "../../../ext/host/main/execution-file-protocol"

// The client's own framed protocol, with readiness controlled at the child-process boundary.
function controlledWorkers() {
  const outputs = new Map<string, PassThrough>()
  const calls: string[] = []
  const start = (_file: string, profile: string) => {
    const stdout = new PassThrough()
    const receive = fileMessageReader((request) => {
      if (!("port" in request)) return
      calls.push(profile)
      stdout.write(frameFileMessage({ id: request.id, ok: true, value: undefined }))
    })
    const stdin = new Writable({
      write(bytes, _encoding, done) {
        receive(bytes)
        done()
      },
    })
    const child = Object.assign(new EventEmitter(), { stdin, stdout, stderr: new PassThrough() })
    stdin.on("finish", () => child.emit("exit", 0))
    outputs.set(profile, stdout)
    if (profile === "initial") queueMicrotask(() => stdout.write(frameFileMessage({ ready: true })))
    return child as ReturnType<typeof import("node:child_process").spawn>
  }
  return { start, calls, ready: (profile: string) => outputs.get(profile)!.write(frameFileMessage({ ready: true })) }
}

test("a late older worker revision cannot replace a newer ready revision and stale revisions launch nothing", async () => {
  const workers = controlledWorkers()
  const client = await createExecutionFileClient("initial", workers.start, "worker.js")
  try {
    const older = client.revise({ revision: 1, profile: "older" })
    const newer = client.revise({ revision: 2, profile: "newer" })
    workers.ready("newer")
    expect(await newer).toBe(true)
    workers.ready("older")
    expect(await older).toBe(false)
    await Effect.runPromise(client.files.write("/probe", new Uint8Array()))
    expect(workers.calls).toEqual(["newer"])
    expect(await client.revise({ revision: 2, profile: "duplicate" })).toBe(false)
    expect(await client.revise({ revision: 1, profile: "stale" })).toBe(false)
    expect(await client.revise({ revision: 0, profile: "initial" })).toBe(false)
  } finally {
    client.close()
  }
})

test("non-throwing FSUtil helpers return their upstream fallbacks when the file worker is unavailable", async () => {
  const workers = controlledWorkers()
  const client = await createExecutionFileClient("initial", workers.start, "worker.js")
  const runtime = ManagedRuntime.make(FSUtil.layer.pipe(Layer.provide(layer)))
  try {
    const fs = client.fsUtil(await runtime.runPromise(FSUtil.Service))
    client.close()
    for (const method of [fs.isDir, fs.isFile, fs.existsSafe])
      expect(await Effect.runPromise(method("./unavailable"))).toBe(false)
    expect(await Effect.runPromise(fs.resolve("./unavailable"))).toBe("./unavailable")
  } finally {
    client.close()
    await runtime.dispose()
  }
})

test.skipIf(process.platform !== "darwin")(
  "file workers enforce kernel reads and writes, preserve metadata and errno, and drain the previous revision",
  async () => {
    const scratch = await realpath(await mkdtemp(join(tmpdir(), "codepuppy-files-")))
    const outside = await realpath(await mkdtemp("/private/var/tmp/codepuppy-files-"))
    const require = createRequire(import.meta.url)
    const pkg = dirname(require.resolve("electron/package.json"))
    const electron = join(pkg, "dist", (await readFile(join(pkg, "path.txt"), "utf8")).trim())
    const built = await Bun.build({
      entrypoints: [resolve(import.meta.dir, "../../../ext/host/main/execution-file-worker.ts")],
      outdir: scratch,
      target: "node",
      format: "esm",
    })
    expect(built.success).toBe(true)
    const credential = join(scratch, "credential-fixture")
    const protectedFile = join(scratch, "protected-config")
    await writeFile(credential, "synthetic credential fixture")
    await writeFile(protectedFile, "protected")
    const profile = (workspaces: string[]) =>
      renderProcessFenceProfile({
        workspaces,
        codepuppyGlobalRoot: join(scratch, "global"),
        userDataPath: scratch,
        stateHome: scratch,
        roots: resolveEngineRoots({}, homedir()),
        egressProxyPort: 4443,
        homebrewFence: [],
        configFence: [{ kind: "literal", path: protectedFile }],
        credentialStores: [{ kind: "literal", path: credential }],
      })
    try {
      const driver = await Bun.build({
        entrypoints: [resolve(import.meta.dir, "../../test-fixtures/process-fence/file-worker-driver.ts")],
        outdir: scratch,
        target: "node",
        format: "esm",
      })
      expect(driver.success).toBe(true)
      const result = spawnSync(electron, [join(scratch, "file-worker-driver.js")], {
        env: { ...process.env, ELECTRON_RUN_AS_NODE: "1" },
        input: JSON.stringify({
          scratch,
          outside,
          credential,
          protectedFile,
          profile: profile([]),
          revision: profile([outside]),
        }),
        encoding: "utf8",
        timeout: 120_000,
      })
      expect(result.status, result.stderr).toBe(0)
      expect(result.stdout.trim()).toBe("file worker verified")
    } finally {
      await rm(scratch, { recursive: true, force: true })
      await rm(outside, { recursive: true, force: true })
    }
  },
  120_000,
)
