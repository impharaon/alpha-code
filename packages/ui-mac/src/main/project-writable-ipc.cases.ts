import { writeLayerFile } from "../../../ext/host/main/layer-file"
import { normalizeEngineConfigDocument, checkEngineConfigDocument, configureMainEngineStorage } from "../../test-component/codepuppy-bootstrap-fixture"
import sample from "../../test-fixtures/engine-samples/permission-asked.json"
import { toPermissionRequest } from "../shared/engine-types"
import { requestFingerprint } from "../shared/permission-fingerprint"
import { createDirectoryWriteApproval } from "./directory-write-approval"
// Same production handlers, truth tracker and spawnLocalServer listener. Only Electron UI, profile planning
// and worker readiness are substituted; real kernel containment is checked in process-fence-extension.cases.ts.
import { afterEach, beforeEach, expect, mock, test, vi } from "bun:test"
import { EventEmitter } from "node:events"
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, renameSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { mockElectron } from "../../test-component/electron-mock"
import type { FenceRevisionCommand } from "../../../ext/host/shared/execution-wire"
import type { WorkspaceWriteProbeCommand } from "../../../ext/host/main/workspace-write-probe"

mock.module("virtual:opencode-server", () => ({ normalizeEngineConfigDocument, checkEngineConfigDocument }))
// The sampled JSON widens the source tag to string; it is the tool source.
const folderRequest = () => toPermissionRequest({ ...sample.frame.data, source: { ...sample.frame.data.source, type: "tool" }, action: "external_directory", resources: [join(run,"B/*")], save: [join(run,"B/*")], metadata: { directoryAccess: { access: "write", targets: [{ absolute: join(run,"B/a"), directory: join(run,"B") }] } } })
const handlers = new Map<string, (...args: unknown[]) => unknown>()
const events = new EventEmitter()
const logs: string[] = []
const plans: string[][] = []
const root = process.env.CODEPUPPY_WRITABLE_IPC_ROOT!
let run = ""
let selected: string[] = []
let planMode: "ok" | "swap" | "throw" | "reject" = "ok"
let probeOutcome: "writable" | "denied" | "unknown" = "denied"
const changed: unknown[] = []
// Worker boundary model: a ready, acknowledged profile makes its directories writable for new probes.
const applied = new Set<string>()

mockElectron(() => ({
  app: { isPackaged: false, getPath: () => run, getVersion: () => "0.0.0-test", on: events.on.bind(events), off: events.off.bind(events), once: events.once.bind(events) },
  ipcMain: { handle: (channel: string, handler: (...args: unknown[]) => unknown) => handlers.set(channel, handler), on: () => {} },
  utilityProcess: { fork: () => { throw new Error("unexpected fork") } },
  BrowserWindow: class {},
  dialog: { showOpenDialog: async () => ({ canceled: selected.length === 0, filePaths: selected }) },
}))
mock.module("./windows", () => ({ createMainWindow: () => {}, getPinchZoomEnabled: () => false, setPinchZoomEnabled: () => {}, setTitlebar: () => {}, updateTitlebar: () => {}, updateZoom: () => {} }))
mock.module("./store", () => ({ getStore: () => ({ get: () => null, set: () => {}, delete: () => {}, clear: () => {} }) }))
mock.module("./logging", () => ({ getLogger: () => ({ log: (line: unknown) => { logs.push(String(line)) }, warn: () => {}, error: () => {} }), write: () => {}, rotateServerLogs: () => {} }))
mock.module("./codepuppy-keychain-backend", () => ({ keychainBackend: () => ({ isEncryptionAvailable: () => true, encryptString: (value: string) => Buffer.from(value), decryptString: (value: Buffer) => value.toString() }) }))

const { registerIpcHandlers } = await import("./ipc")
const { bootFenceWorkspaceTruth } = await import("./process-fence-workspaces")
const { spawnLocalServer } = await import("./server")
const { creditDanglingSweepForSpawn, resetDanglingSweepLatchForTests } = await import("./dangling-sweep-latch")
const { createFenceRevisionRequester } = await import("./execution-fence-revision")

class Child extends EventEmitter {
  pid = 12345
  stdout = new EventEmitter()
  stderr = new EventEmitter()
  revisions: FenceRevisionCommand[] = []
  probes: WorkspaceWriteProbeCommand[] = []
  revisionMode: "ok" | "failed" | "hold" | "throw" = "ok"
  postMessage(message: { type: string }) {
    if (message.type === "start") queueMicrotask(() => this.emit("message", { type: "ready" }))
    if (message.type === "fence-revision") {
      this.revisions.push(message as FenceRevisionCommand)
      if (this.revisionMode === "throw") throw new Error("test-memory-only must not reach diagnostics")
      if (this.revisionMode !== "hold") queueMicrotask(() => this.reply(this.revisionMode === "ok" ? "granted" : "failed"))
    }
    if (message.type === "write-probe") {
      this.probes.push(message as WorkspaceWriteProbeCommand)
      const id = (message as WorkspaceWriteProbeCommand).id
      const outcome = applied.has((message as WorkspaceWriteProbeCommand).directory) ? "writable" : probeOutcome
      queueMicrotask(() => this.emit("message", { type: "write-probe-result", id, outcome }))
    }
    if (message.type === "stop") this.kill()
  }
  reply(outcome: "granted" | "failed") {
    const next = this.revisions.at(-1)!
    if (outcome === "granted") for (const directory of next.granted) applied.add(directory)
    this.emit("message", { type: outcome === "granted" ? "fence-revision-ack" : "fence-revision-failed", revision: next.revision, ...(outcome === "failed" ? { detail: "worker readiness failed" } : {}) })
  }
  kill() { this.emit("exit", 0) }
}

let child: Child
let listener: Awaited<ReturnType<typeof spawnLocalServer>>["listener"]
let tracker: ReturnType<typeof bootFenceWorkspaceTruth>
const request = (directory = join(run, "B"), server = "sidecar") => ({ server, directory })
const invoke = (channel: string, input?: unknown) => {
  const handler = handlers.get(channel)
  if (!handler) throw new Error(`missing IPC ${channel}`)
  return handler({ sender: { id: 1 } }, input)
}
const probe = (input = request()) => tracker.probeWrite(input, listener)
const register = (input = request()) => tracker.userOpened.register(input)
async function revisionSent(count = 1) {
  for (let i = 0; i < 100 && child.revisions.length < count; i++) await new Promise<void>(resolve => setImmediate(resolve))
  expect(child.revisions).toHaveLength(count)
}

beforeEach(async () => {
  run = mkdtempSync(join(root, "main-writable-"))
  configureMainEngineStorage(join(run,"user-data"),join(run,"user-data/state/engine/engine-global"))
  selected = []
  process.env.CODEPUPPY_GLOBAL_DIR = join(run, "state/env/dev")
  plans.length = logs.length = changed.length = 0
  applied.clear()
  planMode = "ok"
  probeOutcome = "denied"
  for (const directory of ["home", "A", "A/inside", "B", "C", "state"]) mkdirSync(join(run, directory))
  mkdirSync(process.env.CODEPUPPY_GLOBAL_DIR, { recursive: true })
  tracker = bootFenceWorkspaceTruth({
    truthPath: join(run, "truth.json"), store: { tabs: undefined, recent: undefined, info: undefined },
    fs: { ...{ readFileSync, writeFileSync, mkdirSync, renameSync, rmSync }, writeLayerFile }, log: (line) => { logs.push(line) },
    eligibility: { homeDir: join(run, "home"), appStateRoot: join(run, "state"), configFenceRoots: () => [], realpath: realpathSync.native, isDirectory: () => true },
    onWritableChanged: (change) => { changed.push(change) },
  })
  await spawnGeneration()
  registerIpcHandlers({ isAppRenderer: (id: number) => id === 1, directoryWrites: createDirectoryWriteApproval({
    eligibility: { homeDir: join(run, "home"), appStateRoot: join(run, "state"), configFenceRoots: () => [], realpath: realpathSync.native, isDirectory: () => true }, tracker, sidecar: () => listener,
    current: async () => folderRequest(),
  }), fenceWorkspaces: tracker, probeWorkspaceWrite: probe, grantWorkspaceWrite: async (input: Parameters<typeof tracker.grantWrite>[0]) => { await tracker.grantWrite(input, listener) },
    updater: { subscribe: () => () => {} },
  } as unknown as Parameters<typeof registerIpcHandlers>[0])
})

async function spawnGeneration() {
  resetDanglingSweepLatchForTests()
  creditDanglingSweepForSpawn()
  child = new Child()
  const result = await spawnLocalServer("127.0.0.1", 43210, "test-not-a-credential", {
    userDataPath: join(run, "user-data"), egressProxy: async () => ({ port: 59999 }), fenceRun: tracker,
    // A is every generation's only start-time root here (the renderer's block form); B and C lie outside it.
    planFence: () => {
      const profile = (directories: string[]) => `(version 1)\n(allow default)\n(deny file-write*)\n(allow file-write*\n${directories.map(directory => `  (subpath "${directory}") ; W1`).join("\n")}\n)\n`
      return { profile: profile([join(run, "A")]), addonPath: join(run, "test.node"), workspaces: [join(run, "A")],
        revise(granted: ReadonlyMap<string, unknown>) {
          plans.push([...granted.keys()])
          if (planMode === "throw") throw new Error("do not expose native exception text")
          if (planMode === "swap") { renameSync(request().directory, `${request().directory}-original`); symlinkSync(join(run, "C"), request().directory) }
          return { profile: profile([join(run, "A"), ...(planMode === "reject" ? [] : granted.keys())]) }
        },
      }
    },
    fork: (() => child) as never, healthCheck: async () => true,
  })
  listener = result.listener
  await result.health.wait
}

afterEach(async () => { await listener?.stop(); events.removeAllListeners("will-quit"); rmSync(run, { recursive: true, force: true }) })

test("probe never registers; untrusted extra open cannot grant; record IPC registers before its reply", async () => {
  expect(await invoke("workspace-write-probe", { ...request(), open: true })).toMatchObject({ outcome: "denied", grant: "ineligible", reason: "not-opened-by-you" })
  expect(child.revisions).toEqual([])
  expect(tracker.userOpened.has("sidecar", request().directory)).toBe(false)
  expect(invoke("workspace-open-record", request())).toEqual({ recorded: true })
  expect(tracker.userOpened.has("sidecar", request().directory)).toBe(true)
  expect(await invoke("workspace-write-probe", request())).toMatchObject({ grant: "granted" })
})

test("a path changed during replanning prevents revision publication and leaves the ledger retryable", async () => {
  register()
  planMode = "swap"
  expect(await probe()).toMatchObject({ grant: "failed", reason: "grant-failed" })
  expect(plans).toHaveLength(1)
  expect(child.revisions).toHaveLength(0)
  rmSync(request().directory)
  renameSync(`${request().directory}-original`, request().directory)
  planMode = "ok"
  expect(await probe()).toMatchObject({ grant: "granted" })
  expect(child.revisions).toHaveLength(1)
})

test("remote and no-fence do not touch native or local probe; HOME reason remains independent of probe outcome", async () => {
  register()
  expect(await probe(request(undefined, "remote"))).toEqual({ outcome: "unknown", grant: "not-local" })
  expect(await tracker.probeWrite(request(), { ...listener, fenced: false })).toEqual({ outcome: "unknown", grant: "no-fence" })
  expect(child.probes).toHaveLength(0)
  expect(child.revisions).toEqual([])
  probeOutcome = "unknown"
  expect(await probe(request(join(run, "home")))).toMatchObject({ outcome: "unknown", grant: "ineligible", reason: "home-or-app-state" })
})

test("simultaneous same-directory requests coalesce; only success is remembered in this engine generation", async () => {
  register()
  child.revisionMode = "hold"
  const first = probe()
  const second = probe()
  await revisionSent()
  expect(plans).toEqual([[request().directory]])
  expect(listener.generationWrites(request().directory)).toBe(false)
  expect(child.revisions[0]!.type).toBe("fence-revision")
  expect(child.revisions[0]!.profile).toContain(request().directory)
  expect(child.revisions).toHaveLength(1)
  child.reply("granted")
  expect((await first).grant).toBe("granted")
  expect((await second).grant).toBe("granted")
  await probe()
  expect(child.revisions).toHaveLength(1)
})

test("already writable inside a start-time root needs no revision", async () => {
  register(request(join(run, "A", "inside")))
  probeOutcome = "writable"
  expect(await probe(request(join(run, "A", "inside")))).toMatchObject({ outcome: "writable", grant: "granted" })
  expect(plans).toHaveLength(0)
  expect(child.revisions).toHaveLength(0)
})

test("inside a start-time root a denied probe never revises: the answer is grant-failed", async () => {
  register(request(join(run, "A", "inside")))
  probeOutcome = "denied"
  expect(await probe(request(join(run, "A", "inside")))).toEqual({ outcome: "denied", grant: "failed", reason: "grant-failed" })
  expect(plans).toHaveLength(0)
  expect(child.revisions).toHaveLength(0)
})

test("overlapping approved directory revisions serialize and retain the acknowledged outer scope", async () => {
  const inner = join(run, "B", "inner")
  mkdirSync(inner)
  register()
  register(request(inner))
  child.revisionMode = "hold"
  const outer = probe()
  await revisionSent()
  const nested = probe(request(inner))
  await new Promise<void>(resolve => setImmediate(resolve))
  expect(child.revisions).toHaveLength(1)
  expect(listener.generationWrites(request().directory)).toBe(false)
  child.reply("granted")
  expect((await outer).grant).toBe("granted")
  await revisionSent(2)
  expect(child.revisions[1]!.granted).toEqual([request().directory, inner])
  child.reply("granted")
  expect((await nested).grant).toBe("granted")
  expect(listener.generationWrites(inner)).toBe(true)
})

test("scope from a surviving earlier generation is not re-approved when the current profile lacks it", async () => {
  register()
  expect(await probe()).toMatchObject({ outcome: "writable", grant: "granted" })
  expect(tracker.carriedWorkspaces()).toEqual([join(run, "A"), request().directory])
  await listener.stop()
  applied.clear() // a new generation needs its own acknowledged profile; readiness does not carry over
  await spawnGeneration()
  expect(await probe()).toEqual({ outcome: "denied", grant: "failed", reason: "grant-failed" })
  expect(plans).toHaveLength(1)
})

test("a timed-out revision and its late acknowledgement never credit scope; a newer revision retries safely", async () => {
  register()
  child.revisionMode = "hold"
  expect(await probe()).toEqual({ outcome: "denied", grant: "failed", reason: "grant-failed" })
  expect(listener.generationWrites(request().directory)).toBe(false)
  child.reply("granted")
  expect(listener.generationWrites(request().directory)).toBe(false)
  child.revisionMode = "ok"
  expect(await probe()).toEqual({ outcome: "writable", grant: "granted" })
  expect(child.revisions.map(next => next.revision)).toEqual([1, 2])
  expect(listener.generationWrites(request().directory)).toBe(true)
}, 120_000)

test("planner exceptions and profiles missing the approved scope fail closed even when probe is unknown; retry recovers", async () => {
  register()
  probeOutcome = "unknown"
  for (const mode of ["throw", "reject"] as const) {
    planMode = mode
    expect(await probe()).toMatchObject({ outcome: "unknown", grant: "failed", reason: "grant-failed" })
  }
  planMode = "ok"
  probeOutcome = "writable"
  expect(await probe()).toEqual({ outcome: "writable", grant: "granted" })
  expect(changed).toEqual([request(), request()])
  expect(logs.join("\n")).not.toContain("test-memory-only")
  expect(logs.join("\n")).not.toContain("do not expose native exception text")
})

test("failed readiness and post errors do not credit scope; profile revisions retry safely, while child exit fails closed", async () => {
  register()
  child.revisionMode = "failed" // the new worker did not become ready
  expect((await probe()).reason).toBe("grant-failed")
  child.revisionMode = "throw" // postMessage may throw; no scope is credited without a matching ACK
  expect((await probe()).reason).toBe("grant-failed")
  expect(child.revisions).toHaveLength(2)
  child.revisionMode = "ok"
  expect(await probe()).toMatchObject({ outcome: "writable", grant: "granted" })
  expect(child.revisions).toHaveLength(3)
  const other = request(join(run, "C"))
  register(other)
  child.revisionMode = "hold"
  const pending = probe(other)
  await revisionSent(4)
  child.kill()
  expect((await pending).reason).toBe("grant-failed")
  expect((await probe(other)).reason).toBe("grant-failed")
  expect(plans.at(-1)).toContain(other.directory)
  expect(logs.join("\n")).not.toContain("test-memory-only")
})

test("picker including multiple directories registers and receives revision acknowledgements before returning paths", async () => {
  selected = [join(run, "B"), join(run, "C")]
  expect(await invoke("open-directory-picker", { multiple: true })).toEqual(selected)
  for (const directory of selected) expect(tracker.userOpened.has("sidecar", directory)).toBe(true)
  expect(child.revisions).toHaveLength(2)
  expect(child.probes).toHaveLength(0) // O1 waits for worker readiness acknowledgement, not a later filesystem probe.
  expect(await probe()).toMatchObject({ grant: "granted" })
  expect(child.revisions).toHaveLength(2)
})

test("picker upper bound is 1 second; pending grant continues and later work joins it", async () => {
  selected = [join(run, "B")]
  child.revisionMode = "hold"
  // Controlled time (bun fake timers drive the picker's setTimeout): the grant is held and never answered
  // here, so only the bound can return the picker — still waiting at 999 ms, returned at exactly 1000 ms.
  vi.useFakeTimers()
  try {
    let returned: unknown
    let done = false
    const picked = Promise.resolve(invoke("open-directory-picker")).then((value) => { returned = value; done = true })
    const turn = () => new Promise<void>((resolve) => setImmediate(resolve))
    for (let i = 0; i < 1_000_000 && child.revisions.length === 0; i++) await turn()
    for (let i = 0; i < 3; i++) await turn()
    expect(child.revisions).toHaveLength(1)
    vi.advanceTimersByTime(999)
    for (let i = 0; i < 3; i++) await turn()
    expect(done).toBe(false)
    vi.advanceTimersByTime(1)
    for (let i = 0; i < 3; i++) await turn()
    expect(done).toBe(true)
    await picked
    expect(returned).toBe(selected[0])
  } finally {
    vi.useRealTimers()
  }
  const pending = probe()
  expect(child.revisions).toHaveLength(1)
  child.reply("granted")
  expect((await pending).grant).toBe("granted")
})

test("CODEPUPPY_OPEN_DIR follows the same registration/grant path; cancellation adds nothing", async () => {
  const prior = process.env.CODEPUPPY_OPEN_DIR
  try {
    process.env.CODEPUPPY_OPEN_DIR = join(run, "B")
    expect(await invoke("open-directory-picker")).toBe(join(run, "B"))
    expect(child.revisions).toHaveLength(1)
  } finally {
    if (prior === undefined) delete process.env.CODEPUPPY_OPEN_DIR
    else process.env.CODEPUPPY_OPEN_DIR = prior
  }
  expect(await invoke("open-directory-picker")).toBeNull()
  expect(tracker.userOpened.has("sidecar", join(run, "C"))).toBe(false)
})

test("bad IPC shapes fail closed; sidecar-originated record/revision commands have no reverse route", async () => {
  for (const input of [null, "directory", {}, { server: "sidecar" }, { server: 3, directory: "/x" }]) {
    expect(invoke("workspace-open-record", input)).toEqual({ recorded: false })
    expect(await invoke("workspace-write-probe", input)).toMatchObject({ outcome: "unknown", grant: "ineligible" })
  }
  for (const type of ["workspace-open-record", "fence-revision", "fence-revision-ack", "codepuppy.execution.unfence", "open-directory-picker"]) child.emit("message", { type, ...request() })
  expect(child.revisions).toEqual([])
  expect(changed).toEqual([])
  expect(tracker.userOpened.has("sidecar", request().directory)).toBe(false)
})

test("eligibility precedes a missing sidecar: HOME and unregistered directories keep their real reason", async () => {
  expect(await tracker.probeWrite(request(join(run, "home")), null)).toEqual({ outcome: "unknown", grant: "ineligible", reason: "home-or-app-state" })
  expect(await tracker.probeWrite(request(), null)).toEqual({ outcome: "unknown", grant: "ineligible", reason: "not-opened-by-you" })
  expect(child.revisions).toEqual([])
})

test("grant request book timeout is failed; no live sidecar is failed rather than ineligible", async () => {
  const revisions = createFenceRevisionRequester(() => {})
  expect((await revisions.request({ type: "fence-revision", revision: 1, profile: "fixture", granted: [] })).type).toBe("fence-revision-failed")
  register()
  expect(await tracker.probeWrite(request(), null)).toMatchObject({ outcome: "unknown", grant: "failed", reason: "grant-failed" })
}, 120_000)


test("directory approval IPC accepts only the presenting app frame and never turns description or sidecar messages into a grant", async () => {
  const frame = {}, sender = Object.assign(new EventEmitter(), { id: 1, mainFrame: frame })
  const event = { sender, senderFrame: frame }
  const input = { server: "sidecar", sessionID: sample.frame.data.sessionID, requestID: sample.frame.data.id, requestFingerprint: await requestFingerprint(folderRequest()), targets: [{ absolute: join(run, "B/a"), directory: join(run, "B") }] }
  const description = await handlers.get("directory-access-describe")!(event, input) as { snapshotID: string }
  expect(plans).toHaveLength(0)
  expect(tracker.userOpened.has("sidecar", join(run,"B"))).toBe(false)
  const approval = { ...input, targets: undefined, decisionID: "human", decision: "once", snapshotID: description.snapshotID }
  delete approval.targets
  expect(await handlers.get("directory-write-approve")!({ ...event, senderFrame: {} }, approval)).toEqual({ outcome: "conflict" })
  expect(await handlers.get("directory-write-approve")!(event, { ...approval, decision: "reject" })).toEqual({ outcome: "conflict" })
  child.emit("message", { type: "directory-write-approve", ...approval })
  expect(plans).toHaveLength(0)
  expect(await handlers.get("directory-write-approve")!(event, approval)).toEqual({ outcome: "granted" })
  expect(plans).toHaveLength(1)
  expect(applied.has(join(run,"B"))).toBe(true)
})
