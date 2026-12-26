import { createConnectorLaunchState } from "./connector-launch-state"
import { afterEach, describe, expect, test, spyOn } from "bun:test"
import { spawnSync } from "node:child_process"
import { createHash } from "node:crypto"
import { copyFileSync, cpSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, existsSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import type { Location } from "../../../schema/src/location"
import type { DocumentRuntimeState, DocumentRuntimeVerifyTask, DocumentRuntimeVerifyReceipt } from "../../../util/src/codepuppy-document"
import type { PinnedFiles } from "../../../util/src/codepuppy-pinned-files"
import { createDocumentRuntime, extractDocumentRuntime } from "./document-runtime"

const roots: string[] = []
const runtimes: ReturnType<typeof createDocumentRuntime>[] = []
afterEach(async () => { for (const runtime of runtimes.splice(0)) await runtime.dispose(); for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true }) })
const pdf = readFileSync(join(import.meta.dir, "../../../ext/test-fixtures/document-runtime/control.pdf"))
const digest = createHash("sha256").update(pdf).digest("hex")
// This is our own manifest contract, not a mocked download or a published release claim.
const pin = { id: "libreoffice/darwin-arm64/test-version", family: "libreoffice", target: "darwin-arm64", version: "test-version", originUrl: "https://github.com/test/test/releases/download/test-version/fixture.dmg", provenanceUrl: "https://example.org/fixture", sha256: "a".repeat(64), bytes: 1 } as const
function fixture() {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "document-runtime-"))); roots.push(root)
  const assets = join(root, "assets")
  cpSync(join(import.meta.dir, "../../../ext/test-fixtures/document-assets"), assets, { recursive: true })
  const location = { directory: root as Location.Ref["directory"] }
  const counts = { acquire: 0, extract: 0, verify: 0 }
  const input = {
    manifest: { schemaVersion: 1, files: [pin] } satisfies PinnedFiles, platform: "darwin-arm64" as const, userData: root, assets, resources: root, python: process.execPath, sidecarGeneration: 3,
    ensureFile: async (_id: string, _signal: AbortSignal, progress: (received: number, total: number) => void) => { counts.acquire++; progress(1, 1); return { result: { ok: true as const, path: join(root, "fixture.dmg"), via: "cache" as const } } },
    classifyFailure: () => ({ kind: "unknown" as const, detail: "preserved delivery facts" }),
    extract: async ({ destination }: { destination: string }) => { counts.extract++; const file = join(destination, "LibreOffice/Contents/MacOS/soffice"); mkdirSync(join(file, ".."), { recursive: true }); writeFileSync(file, "extracted candidate") },
  }
  const completed = async (task: DocumentRuntimeVerifyTask): Promise<DocumentRuntimeVerifyReceipt> => {
    counts.verify++
    const pdfPath = join(task.jobRoot, "control.pdf")
    copyFileSync(join(import.meta.dir, "../../../ext/test-fixtures/document-runtime/control.pdf"), pdfPath)
    return { ...task, status: "completed", version: pin.version, pdfPath, pdfSha256: digest, pageCount: 1 }
  }
  return { input, location, counts, completed }
}
function until(runtime: ReturnType<typeof createDocumentRuntime>, condition: (state: DocumentRuntimeState) => boolean) {
  return new Promise<DocumentRuntimeState>((resolve) => {
    let unsubscribe = () => {}
    unsubscribe = runtime.subscribe((state) => { if (condition(state)) { queueMicrotask(() => unsubscribe()); resolve(state) } })
  })
}
describe("document runtime", () => {
  test("queries return immediately, share acquisition/extraction and wait for a real verification registration", async () => {
    const f = fixture(); const runtime = createDocumentRuntime(f.input); runtimes.push(runtime)
    const verifying = until(runtime, (s) => s.phase === "preparing" && s.stage === "verify")
    expect(runtime.query(f.location).phase).toBe("preparing")
    runtime.query(f.location)
    await verifying
    expect(f.counts).toEqual({ acquire: 1, extract: 1, verify: 0 })
    const ready = until(runtime, (s) => s.phase === "ready" || s.phase === "failed")
    runtime.subscribeRuntimeVerify(f.location, f.completed)
    const state = await ready
    // The published entry sits in a directory without the .app extension (design §4.11 decision two: never a LaunchServices bundle)
    expect(state).toEqual({ phase: "ready", version: pin.version, executable: join(f.location.directory, "runtimes/document-runtime/libreoffice/darwin-arm64", pin.version, "LibreOffice/Contents/MacOS/soffice") })
    if (state.phase !== "ready") throw Error("not ready")
    expect(readFileSync(state.executable, "utf8")).toBe("extracted candidate")
    expect(f.counts.verify).toBe(1)
  })
  test.each(["generation", "pin", "registration", "digest", "outside", "version", "failure"])("rejects %s verification evidence before ready", async (fault) => {
    const f = fixture(); const runtime = createDocumentRuntime(f.input); runtimes.push(runtime)
    const failed = until(runtime, (s) => s.phase === "failed" || s.phase === "ready")
    runtime.subscribeRuntimeVerify(f.location, async (task) => {
      const receipt = await f.completed(task)
      if (receipt.status !== "completed") throw Error("invalid fixture")
      if (fault === "generation") receipt.sidecarGeneration++
      if (fault === "pin") receipt.pinSha256 = "b".repeat(64)
      if (fault === "registration") receipt.registrationId = "different"
      if (fault === "digest") receipt.pdfSha256 = "b".repeat(64)
      if (fault === "outside") receipt.pdfPath = join(f.location.directory, "outside.pdf"), writeFileSync(receipt.pdfPath, pdf)
      if (fault === "version") receipt.version = "different"
      if (fault === "failure") return { ...task, status: "failed", reason: "conversion", detail: "actual conversion diagnostic", stderr: "nonzero", exitCode: 1 }
      return receipt
    })
    runtime.query(f.location)
    const result = await failed
    expect(result.phase).toBe("failed")
    if (result.phase !== "failed") throw Error("not failed")
    expect(result.failure.kind).toBe("unknown")
  })
  test("cancelling a Location invalidates its late success and transfers one attempt to a live requester", async () => {
    const f = fixture(); const runtime = createDocumentRuntime(f.input); runtimes.push(runtime)
    const second = { directory: join(f.location.directory, "second") as Location.Ref["directory"] }
    let start!: () => void
    const started = new Promise<void>((resolve) => { start = resolve })
    const cleanup = runtime.subscribeRuntimeVerify(f.location, async (task, signal) => {
      start()
      await new Promise<void>((resolve) => signal.addEventListener("abort", () => resolve(), { once: true }))
      return f.completed(task) // deliberately late completed, not a cooperative cancellation receipt
    })
    runtime.subscribeRuntimeVerify(second, f.completed)
    const ready = until(runtime, (s) => s.phase === "ready")
    runtime.query(f.location); runtime.query(second)
    await started; await cleanup(); await ready
    expect(f.counts).toEqual({ acquire: 1, extract: 1, verify: 2 })
  })
  test("shared file failure facts reach the existing classifier and never unpack", async () => {
    const f = fixture(); let classified = false
    const runtime = createDocumentRuntime({ ...f.input, ensureFile: async () => ({ result: { ok: false, error: "integrity" }, failure: { kind: "integrity", detail: "SHA mismatch" } }), classifyFailure: (delivery) => { expect(delivery.failure?.detail).toBe("SHA mismatch"); classified = true; return { kind: "unknown", detail: "SHA mismatch" } } }); runtimes.push(runtime)
    const failed = until(runtime, (s) => s.phase === "failed"); runtime.query(f.location); await failed
    expect(classified).toBe(true); expect(f.counts.extract).toBe(0)
  })
})

test("Python projection is live before state notifications and invalidated before registration cleanup", async () => {
  const f = fixture()
  // Actual Plugin.Context.location is Location.Info and includes project; the file contract is only Location.Ref.
  Object.assign(f.location, { project: { id: "global", directory: f.location.directory, canonical: f.location.directory } })
  const runtime = createDocumentRuntime({ ...f.input, resources: join(import.meta.dir, "../../../ext/resources") })
  runtimes.push(runtime)
  const unregister = runtime.subscribeRuntimeVerify(f.location, f.completed, "python-registration")
  const environment = runtime.pythonEnvironment(f.location)
  const first = JSON.parse(readFileSync(environment.CODEPUPPY_DOCUMENT_HOST, "utf8"))
  expect(first).toMatchObject({ status: "active", registrationId: "python-registration", sidecarGeneration: 3, pinSha256: pin.sha256 })
  expect(first.location).toEqual({ directory: f.location.directory })
  expect(readFileSync(first.jobs.fontconfigTemplate, "utf8")).toContain("{{JOB_FONT_CACHE}}")
  const ready = until(runtime, (state) => state.phase === "ready" || state.phase === "failed")
  const stop = runtime.subscribe((state) => {
    expect(JSON.parse(readFileSync(environment.CODEPUPPY_DOCUMENT_HOST, "utf8")).runtime).toEqual(state)
  })
  runtime.query(f.location)
  expect((await ready).phase).toBe("ready")
  stop()
  const final = JSON.parse(readFileSync(environment.CODEPUPPY_DOCUMENT_HOST, "utf8"))
  expect(final.sequence).toBeGreaterThan(first.sequence)
  await unregister()
  expect(JSON.parse(readFileSync(environment.CODEPUPPY_DOCUMENT_HOST, "utf8"))).toMatchObject({ status: "invalidated", reason: "location-disposed", registrationId: "python-registration" })
  expect(() => runtime.pythonEnvironment(f.location)).toThrow("live Location registration")
})

test("a failed preparation retries only through the explicit action, never in ready or preparing", async () => {
  const f = fixture()
  let attempts = 0
  const runtime = createDocumentRuntime({ ...f.input, ensureFile: async (...args) => ++attempts === 1 ? { result: { ok: false, error: "network" }, failure: { kind: "connect", detail: "fixture interrupted" } } : f.input.ensureFile(...args) })
  runtimes.push(runtime)
  expect(typeof runtime.retry).toBe("function")
  runtime.retry()
  expect(attempts).toBe(0)
  runtime.subscribeRuntimeVerify(f.location, f.completed)
  const failed = until(runtime, (state) => state.phase === "failed")
  runtime.query(f.location)
  await failed
  expect(attempts).toBe(1)
  const ready = until(runtime, (state) => state.phase === "ready")
  runtime.retry()
  await ready
  expect(attempts).toBe(2)
  runtime.retry()
  expect(attempts).toBe(2)
})


// SPEC child-process-write-fence v9 BR-12 (design v8 RT1): every staging copy lives inside the program folder the fence
// denies, as `.staging-*`; preparation clears leftovers there and leaves the published <platform>/<version> folders alone.
test.each(["extract-failure", "verification-failure", "cancel"])("unpublished candidates are removed after %s and stale candidates are cleared at preparation", async (fault) => {
  const f = fixture()
  const programs = join(f.input.userData, "runtimes", "document-runtime", "libreoffice")
  mkdirSync(join(programs, ".staging-stale"), { recursive: true })
  mkdirSync(join(programs, "darwin-arm64", "other-version"), { recursive: true })
  writeFileSync(join(programs, "darwin-arm64", "other-version", "keep"), "published")
  const runtime = createDocumentRuntime({ ...f.input, ...(fault === "extract-failure" ? { extract: async () => { throw Error("fixture extraction failed") } } : {}) })
  runtimes.push(runtime)
  let began!: () => void
  const started = new Promise<void>((resolve) => { began = resolve })
  runtime.subscribeRuntimeVerify(f.location, async (task, signal) => {
    began()
    if (fault === "cancel") { await new Promise<void>((resolve) => signal.addEventListener("abort", () => resolve(), { once: true })); return { ...task, status: "cancelled", reason: "sidecar-stopped" } }
    return { ...task, status: "failed", reason: "conversion", detail: "fixture", exitCode: 1, stderr: "fixture" }
  })
  const failed = until(runtime, (state) => state.phase === "failed")
  runtime.query(f.location)
  if (fault === "cancel") { await started; await runtime.dispose() }
  else { await failed; await runtime.dispose() }
  expect(readdirSync(programs).filter((name) => name.startsWith(".staging-"))).toEqual([])
  expect(readFileSync(join(programs, "darwin-arm64", "other-version", "keep"), "utf8")).toBe("published")
})


// design v8 RT1: the staging copy the fenced verification reads is inside the denied program folder, and it is renamed to
// the published location within that folder.
test("runtime marker is complete inside the candidate before the real publication rename", async () => {
  const f = fixture()
  const staging = join(f.input.userData, "runtimes", "document-runtime", "libreoffice", ".staging-")
  let marker: unknown = null
  const verified: string[] = []
  const fs = await import("node:fs/promises")
  const rename = fs.rename
  const observed = spyOn(fs, "rename").mockImplementation(async (from, to) => {
    if (String(from).startsWith(staging) && String(to) === join(f.input.userData, "runtimes", "document-runtime", "libreoffice", "darwin-arm64", pin.version)) marker = existsSync(join(String(from), "document-runtime.json")) ? JSON.parse(readFileSync(join(String(from), "document-runtime.json"), "utf8")) : null
    return rename(from, to)
  })
  try {
    const runtime = createDocumentRuntime(f.input); runtimes.push(runtime)
    runtime.subscribeRuntimeVerify(f.location, (task) => { verified.push(task.runtimeRoot); return f.completed(task) })
    const ready = until(runtime, (state) => state.phase === "ready")
    runtime.query(f.location); await ready
    expect(observed.mock.calls.length).toBeGreaterThan(0)
    expect(verified).toHaveLength(1)
    expect(verified[0]!.startsWith(staging)).toBe(true)
    expect(marker).toMatchObject({ pinId: pin.id, pinSha256: pin.sha256, version: pin.version })
  } finally { observed.mockRestore() }
})

test("restart reuses the published runtime with zero extraction and one fresh verification", async () => {
  const f = fixture()
  const first = createDocumentRuntime(f.input); runtimes.push(first)
  first.subscribeRuntimeVerify(f.location, f.completed)
  const initial = until(first, (state) => state.phase === "ready"); first.query(f.location); await initial
  await first.dispose()
  f.counts.extract = 0; f.counts.verify = 0
  const next = createDocumentRuntime(f.input); runtimes.push(next)
  next.subscribeRuntimeVerify(f.location, f.completed)
  const ready = until(next, (state) => state.phase === "ready"); next.query(f.location); await ready
  expect(f.counts.extract).toBe(0)
  expect(f.counts.verify).toBe(1)
})

test("an unpublished manifest is a failed state instead of a constructor exception", () => {
  const f = fixture()
  const runtime = createDocumentRuntime({ ...f.input, manifest: { schemaVersion: 1, files: [] } }); runtimes.push(runtime)
  expect(runtime.query(f.location)).toMatchObject({ phase: "failed", failure: { kind: "unknown" } })
  expect(f.counts.acquire).toBe(0)
})

test("a published runtime that fails verification is re-extracted once and then verified fresh", async () => {
  const f = fixture()
  const first = createDocumentRuntime(f.input); runtimes.push(first)
  first.subscribeRuntimeVerify(f.location, f.completed)
  const initial = until(first, (state) => state.phase === "ready"); first.query(f.location); await initial; await first.dispose()
  f.counts.extract = 0; f.counts.verify = 0
  const next = createDocumentRuntime(f.input); runtimes.push(next)
  next.subscribeRuntimeVerify(f.location, (task) => {
    if (task.runtimeRoot.endsWith(pin.version)) { f.counts.verify++; return Promise.resolve({ ...task, status: "failed", reason: "conversion", detail: "fixture stale binary", exitCode: 1, stderr: "fixture" }) }
    return f.completed(task)
  })
  const result = until(next, (state) => state.phase === "ready" || state.phase === "failed"); next.query(f.location)
  expect((await result).phase).toBe("ready")
  expect(f.counts.extract).toBe(1)
  expect(f.counts.verify).toBe(2)
})

test("publishing the Python environment for an enabled connector does not begin LibreOffice preparation", async () => {
  const f = fixture()
  const runtime = createDocumentRuntime({ ...f.input, resources: join(import.meta.dir, "../../../ext/resources") }); runtimes.push(runtime)
  runtime.subscribeRuntimeVerify(f.location, f.completed)
  const query = spyOn(runtime, "query")
  try {
    const environment = runtime.pythonEnvironment(f.location)
    expect(JSON.parse(readFileSync(environment.CODEPUPPY_DOCUMENT_HOST, "utf8")).status).toBe("active")
    expect(query.mock.calls).toHaveLength(0)
    expect(f.counts.acquire).toBe(0)
  } finally { query.mockRestore(); await runtime.dispose() }
})

// Integration layer (darwin): the shipped mac extraction against a real disk image made with hdiutil. The bundle lands in a
// LibreOffice directory without the .app extension, so running it registers nothing with LaunchServices/pluginkit (design §4.11).
// UDRW: the product attach verifies checksums, which a compressed image would make take seconds.
test.skipIf(process.platform !== "darwin")("mac extraction copies the mounted bundle into a LibreOffice directory without the .app extension", async () => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "document-runtime-dmg-"))); roots.push(root)
  const bundle = join(root, "volume", "LibreOffice.app", "Contents", "MacOS")
  mkdirSync(bundle, { recursive: true }); writeFileSync(join(bundle, "soffice"), "fixture executable")
  const archive = join(root, "fixture.dmg")
  // 造映像是准备,不是被测的事:系统同时在挂别的映像时会报「资源忙」,再造一次即可;三次都不成就把系统的话写出来。
  const create = () => spawnSync("/usr/bin/hdiutil", ["create", "-ov", "-srcfolder", join(root, "volume"), "-volname", "LibreOffice", "-format", "UDRW", archive], { encoding: "utf8" })
  let made = create()
  for (let again = 0; again < 2 && made.status !== 0; again++) made = create()
  expect({ status: made.status, said: made.status === 0 ? "" : made.stderr }).toEqual({ status: 0, said: "" })
  const destination = join(root, "candidate"); mkdirSync(destination)
  await extractDocumentRuntime({ archive, destination, platform: "darwin-arm64", python: process.execPath, resources: root, signal: new AbortController().signal })
  expect(readFileSync(join(destination, "LibreOffice/Contents/MacOS/soffice"), "utf8")).toBe("fixture executable")
  expect(readdirSync(destination).filter((name) => name.endsWith(".app"))).toEqual([])
})

// Integration layer: the shipped connector action calls the actual runtime, not a retry counter adapter.
test("connector retry action restarts the current real document preparation", async () => {
  const f = fixture()
  let first = true
  const runtime = createDocumentRuntime({ ...f.input, ensureFile: async (...args) => {
    if (first) { first = false; return { result: { ok: false, error: "network" }, failure: { kind: "connect", detail: "interrupted" } } }
    return f.input.ensureFile(...args)
  } })
  runtimes.push(runtime)
  const identity = { directory: f.location.directory, server: "documents", attempt: "document-preparation" }
  const state = createConnectorLaunchState("3", { retry: async () => { throw Error("document action must not restart the connector") }, diagnostic: async () => ({ ok: false, error: "unavailable" }), openNetworkApproval: async () => ({ ok: false, error: "unavailable" }), chooseWorkspace: async () => ({ ok: false, error: "unavailable" }) })
  const unsubscribe = runtime.subscribe((value, sequence) => state.changed({ identity, sidecarGeneration: "3", sequence, state: value.phase === "ready" ? { phase: "connected" } : value.phase === "failed" ? { ...value, diagnostic: "document-preparation" } : { phase: "preparing", stage: "packages", progress: { unit: "activity", detail: value.stage } } }))
  const unbind = state.bindDocumentRuntime(identity, runtime)
  runtime.subscribeRuntimeVerify(f.location, f.completed)
  const failed = until(runtime, (value) => value.phase === "failed")
  runtime.query(f.location)
  await failed
  expect((await state.api.list(identity.directory))[0]?.state.phase).toBe("failed")
  expect(await state.api.retry({ ...identity, attempt: "old" })).toEqual({ ok: false, error: "not-current" })
  const ready = until(runtime, (value) => value.phase === "ready")
  expect(await state.api.retry(identity)).toEqual({ ok: true })
  expect(runtime.query(f.location).phase).not.toBe("failed")
  await ready
  expect(f.counts).toEqual({ acquire: 1, extract: 1, verify: 1 })
  expect((await state.api.list(identity.directory))[0]?.state.phase).toBe("connected")
  await state.api.retry(identity)
  expect(f.counts.acquire).toBe(1)
  unbind(); unsubscribe(); state.dispose()
})
