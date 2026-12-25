import { writeLayerFile } from "../../../ext/host/main/layer-file"
import { createHash, randomUUID } from "node:crypto"
import { cp, mkdir, mkdtemp, readFile, realpath, readdir, rm, rename, stat, writeFile } from "node:fs/promises"
import { execFile } from "node:child_process"
import { promisify } from "node:util"
import { isAbsolute, join, relative, sep } from "node:path"
import { homedir } from "node:os"
import type { Location } from "../../../schema/src/location"
import type { LauncherPlatform, ConnectorLaunchFailure, PinnedFileDelivery } from "../../../util/src/codepuppy-connector-launch"
import type { PinnedFiles, PinnedFileId } from "../../../util/src/codepuppy-pinned-files"
import { isDocumentRuntimeVerifyReceipt, sameDocumentVerifyRef, type DocumentRuntimeState, type DocumentRuntimeVerifyTask, type DocumentRuntimeVerifyReceipt } from "../../../util/src/codepuppy-document"
import { prepareDocumentFonts } from "./document-runtime-fonts"
import { readDocumentAssets } from "./document-resources"
import { createDocumentPythonProjections } from "../../../ext/host/main/document-python"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"

const execute = promisify(execFile)
// The mac bundle directory has no .app extension: executing a .app copy registers it and its QuickLook extensions with
// LaunchServices/pluginkit, a bare directory with the same bytes and signature is not registered (design §4.11 decision two).
/** 解压目录里的 soffice(运行环境页的就绪判据也读它)。 */
export const documentRuntimeExecutable = (root: string, platform: LauncherPlatform) => join(root, platform === "darwin-arm64" ? "LibreOffice/Contents/MacOS/soffice" : "program/soffice.com")
const executable = documentRuntimeExecutable
const key = (location: Location.Ref) => JSON.stringify([location.directory, location.workspaceID ?? null])

/**
 * Where the document runtime lives (K2): createDocumentRuntime and the fence plan both read it. `programs` holds every
 * <platform>/<version> LibreOffice and every staging copy (`stagingPrefix`); the fence denies the whole of it (SPEC
 * child-process-write-fence v9 BR-12, design v8 RT1/RT2), so a staging copy must never be made anywhere else.
 */
export function documentRuntimeLocations(userData: string) {
  const root = layoutPaths(userData).documentRuntime
  const programs = join(root, "libreoffice")
  return { root, programs, stagingPrefix: join(programs, ".staging-") }
}

/** Consumers supply #1760's validated manifest and ID-only acquisition/classification authorities. */
export function createDocumentRuntime(input: {
  manifest: PinnedFiles; platform: LauncherPlatform; userData: string; assets: string; resources: string; python: string; sidecarGeneration: number
  ensureFile: (id: PinnedFileId, signal: AbortSignal, progress: (received: number, total: number) => void) => Promise<PinnedFileDelivery>
  classifyFailure: (delivery: PinnedFileDelivery) => ConnectorLaunchFailure
  extract?: typeof extractDocumentRuntime
}) {
  const pin = input.manifest.files.find((file) => file.family === "libreoffice" && file.target === input.platform)
  const selected = pin
  const { root, programs, stagingPrefix } = documentRuntimeLocations(input.userData)
  const projections = selected ? createDocumentPythonProjections({ root, generation: input.sidecarGeneration, pin: selected, assets: input.assets, resources: input.resources, platform: input.platform === "darwin-arm64" ? "darwin" : "win32" }) : undefined
  const destination = selected ? join(programs, input.platform, selected.version) : undefined
  const registrations = new Map<string, { id: string; location: Location.Ref; run: (task: DocumentRuntimeVerifyTask, signal: AbortSignal) => Promise<DocumentRuntimeVerifyReceipt> }>()
  const requests = new Set<string>()
  const listeners = new Set<(state: DocumentRuntimeState, sequence: number) => void>()
  const controller = new AbortController()
  let state: DocumentRuntimeState = selected ? { phase: "preparing", stage: "download" } : { phase: "failed", failure: { kind: "unknown", detail: `no published LibreOffice pin for ${input.platform}` } }
  let sequence = 0
  let preparation: Promise<void> | undefined
  let candidate: string | undefined
  let active: { task: DocumentRuntimeVerifyTask; abort: AbortController; settled: Promise<void>; cancelled: boolean } | undefined
  let disposed = false
  const publish = (next: DocumentRuntimeState) => {
    if (disposed) return
    projections?.publish(next)
    state = next
    sequence++
    for (const listener of listeners) listener(state, sequence)
  }
  const discardCandidate = async () => {
    if (!candidate || candidate === destination) return
    const path = candidate
    candidate = undefined
    await rm(path, { recursive: true, force: true })
  }
  const fail = (error: unknown) => publish({ phase: "failed", failure: { kind: "unknown", detail: error instanceof Error ? error.message : String(error) } })
  const dispatch = () => {
    if (!selected || !destination || disposed || active || !candidate || state.phase !== "preparing" || state.stage !== "verify") return
    const registration = [...registrations.values()].find((entry) => requests.has(key(entry.location)))
    if (!registration) return
    const task: DocumentRuntimeVerifyTask = { kind: "libreoffice", taskId: randomUUID(), registrationId: registration.id, sidecarGeneration: input.sidecarGeneration, location: registration.location, pinId: selected.id, pinSha256: selected.sha256, runtimeRoot: candidate, jobRoot: join(root, "jobs", randomUUID()) }
    const abort = new AbortController()
    const attempt = { task, abort, settled: Promise.resolve(), cancelled: false }
    active = attempt
    attempt.settled = (async () => {
      let cancelTimer: ReturnType<typeof setTimeout> | undefined
      let deadline: ReturnType<typeof setTimeout> | undefined
      let refreshPublished = false
      try {
        await mkdir(task.jobRoot, { recursive: true })
        const manifest = readDocumentAssets(input.assets)
        prepareDocumentFonts({ assets: input.assets, runtimeRoot: task.runtimeRoot, jobRoot: task.jobRoot, platform: input.platform === "darwin-arm64" ? "darwin" : "win32", home: homedir() })
        await writeFile(join(task.jobRoot, "verify.json"), JSON.stringify({ version: selected.version, template: join(input.assets, manifest.templates.docx.path), templateSha256: manifest.templates.docx.sha256 }))
        if (attempt.cancelled || disposed) return
        cancelTimer = setTimeout(() => abort.abort(), 178_000)
        const receipt = await Promise.race([
          registration.run(task, abort.signal),
          new Promise<never>((_, reject) => { deadline = setTimeout(() => { abort.abort(); reject(new Error("LibreOffice verification timeout (180000ms)")) }, 180_000) }),
        ])
        if (attempt.cancelled || disposed || active !== attempt || !registrations.has(key(registration.location))) return
        if (!isDocumentRuntimeVerifyReceipt(receipt) || !sameDocumentVerifyRef(task, receipt)) throw new Error("LibreOffice verification receipt identity mismatch")
        if (receipt.status === "cancelled") {
          if (abort.signal.aborted) throw new Error("LibreOffice verification timeout")
          return
        }
        if (receipt.status === "failed") throw new Error(`${receipt.reason}: ${receipt.detail}; exit=${receipt.exitCode}; stderr=${receipt.stderr}`)
        if (receipt.version !== selected.version) throw new Error("LibreOffice verification version mismatch")
        const canonical = await realpath(task.runtimeRoot)
        if (canonical !== task.runtimeRoot) throw new Error("LibreOffice candidate changed during verification")
        const pdf = await realpath(receipt.pdfPath)
        const inside = relative(await realpath(task.jobRoot), pdf)
        if (isAbsolute(inside) || inside === ".." || inside.startsWith(`..${sep}`)) throw new Error("LibreOffice probe PDF escaped its job")
        const bytes = await readFile(pdf)
        if (!bytes.length || !bytes.subarray(0, 5).equals(Buffer.from("%PDF-")) || createHash("sha256").update(bytes).digest("hex") !== receipt.pdfSha256) throw new Error("LibreOffice probe PDF identity mismatch")
        await stat(executable(canonical, input.platform))
        if (attempt.cancelled || disposed) return
        if (canonical !== destination) {
          writeLayerFile(join(canonical, "document-runtime.json"), JSON.stringify({ pinId: selected.id, pinSha256: selected.sha256, fonts: manifest.fonts, version: receipt.version }))
          if (attempt.cancelled || disposed) return
          await mkdir(join(destination, ".."), { recursive: true })
          await rename(canonical, destination)
        }
        candidate = destination
        if (attempt.cancelled || disposed || !registrations.has(key(registration.location))) return
        publish({ phase: "ready", version: receipt.version, executable: executable(destination, input.platform) })
      } catch (error) {
        if (!attempt.cancelled && !disposed && task.runtimeRoot === destination) {
          await rm(destination, { recursive: true, force: true })
          candidate = undefined
          refreshPublished = true
        } else {
          await discardCandidate()
          if (!attempt.cancelled && !disposed) fail(error)
        }
      } finally {
        clearTimeout(cancelTimer); clearTimeout(deadline)
        if (disposed || (attempt.cancelled && requests.size === 0)) { await discardCandidate(); preparation = undefined }
        if (active === attempt) active = undefined
        if (refreshPublished && !disposed) preparation = prepare()
        if (attempt.cancelled && !disposed) dispatch()
      }
    })()
  }
  const prepare = async () => {
    if (!selected || !destination) return
    try {
      await mkdir(programs, { recursive: true })
      for (const entry of await readdir(programs)) if (entry.startsWith(".staging-")) await rm(join(programs, entry), { recursive: true, force: true })
      const delivery = await input.ensureFile(selected.id, controller.signal, (received, total) => publish({ phase: "preparing", stage: "download", received, total }))
      if (disposed) return
      if (!delivery.result.ok) {
        if (delivery.result.error !== "cancelled") publish({ phase: "failed", failure: input.classifyFailure(delivery) })
        return
      }
      publish({ phase: "preparing", stage: "extract" })
      await mkdir(root, { recursive: true })
      const prior = await readFile(join(destination, "document-runtime.json"), "utf8").then((value) => JSON.parse(value) as { pinId: string; pinSha256: string }).catch(() => undefined)
      if (prior?.pinId === selected.id && prior.pinSha256 === selected.sha256) candidate = await realpath(destination)
      if (!candidate) {
        const staging = await mkdtemp(stagingPrefix)
        candidate = staging
        await (input.extract ?? extractDocumentRuntime)({ archive: delivery.result.path, destination: staging, platform: input.platform, python: input.python, resources: input.resources, signal: controller.signal })
        candidate = await realpath(staging)
      }
      if (disposed) { await discardCandidate(); return }
      publish({ phase: "preparing", stage: "verify" })
      dispatch()
    } catch (error) { await discardCandidate(); if (!disposed) fail(error) }
  }
  return {
    retry() {
      if (disposed || !selected || state.phase !== "failed") return
      preparation = undefined
      publish({ phase: "preparing", stage: "download" })
      preparation = prepare()
    },
    invalidatePythonEnvironment(location: Location.Ref, registrationId: string, reason: "location-disposed" | "sidecar-stopped") { projections?.invalidate(location, registrationId, reason) },
    pythonEnvironment(location: Location.Ref) {
      const registration = registrations.get(key(location))
      if (!registration || disposed || !projections) throw Error("document Python environment requires a live Location registration")
      const environment = projections.environment(location, registration.id, state)
      return environment
    },
    query(location: Location.Ref) {
      requests.add(key(location))
      if (!preparation && !disposed) preparation = prepare()
      dispatch()
      return state
    },
    subscribe(listener: (state: DocumentRuntimeState, sequence: number) => void) { listeners.add(listener); listener(state, sequence); return () => { listeners.delete(listener) } },
    subscribeRuntimeVerify(location: Location.Ref, run: (task: DocumentRuntimeVerifyTask, signal: AbortSignal) => Promise<DocumentRuntimeVerifyReceipt>, registrationId: string = randomUUID()) {
      const identity = key(location)
      if (registrations.has(identity)) throw new Error("duplicate document verification registration")
      registrations.set(identity, { id: registrationId, location, run })
      dispatch()
      return async () => {
        projections?.invalidate(location, registrationId, "location-disposed")
        registrations.delete(identity); requests.delete(identity)
        if (active?.task.registrationId && key(active.task.location) === identity) {
          const attempt = active
          attempt.cancelled = true; attempt.abort.abort()
          await attempt.settled
        }
        dispatch()
      }
    },
    async dispose() {
      projections?.dispose()
      disposed = true; controller.abort()
      registrations.clear(); requests.clear(); listeners.clear()
      if (active) { active.cancelled = true; active.abort.abort(); await active.settled }
      await preparation
      await discardCandidate()
    },
  }
}

export async function extractDocumentRuntime(input: { archive: string; destination: string; platform: LauncherPlatform; python: string; resources: string; signal: AbortSignal }) {
  if (input.platform === "win32-x64") {
    await execute(input.python, ["-I", "-B", join(input.resources, "document-runtime", "extract_msi.py"), input.archive, input.destination], { signal: input.signal })
    return
  }
  const mount = await mkdtemp(join(input.destination, "mount-"))
  let attached = false
  try {
    await execute("/usr/bin/hdiutil", ["attach", "-readonly", "-nobrowse", "-noautoopen", "-mountpoint", mount, input.archive], { signal: input.signal })
    attached = true
    await cp(join(mount, "LibreOffice.app"), join(input.destination, "LibreOffice"), { recursive: true, dereference: false, verbatimSymlinks: true, preserveTimestamps: true })
  } finally {
    if (attached) await execute("/usr/bin/hdiutil", ["detach", mount])
  }
}
