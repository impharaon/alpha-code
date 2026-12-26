// Integration layer: the production document composition on one generation — real runtime, host and main bridge answering the
// real ext host bridge over a paired port — plus its connector-launch row (#1760 Q1). Only the LibreOffice download, unpack and
// fixed verification are controlled at their own boundaries; no Electron, LibreOffice or network.
import { afterEach, expect, test } from "bun:test"
import { createHash } from "node:crypto"
import { chmodSync, copyFileSync, cpSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { createHubBridge, type HubPort } from "../../../ext/src/hub-bridge"
import { createDocumentHostBridge } from "../../../ext/src/document-host-bridge"
import { DOCUMENT_RUNTIME_LAUNCH_SERVER, type DocumentCaller, type DocumentRuntimeVerifyReceipt, type DocumentRuntimeVerifyTask } from "../../../util/src/codepuppy-document"
import type { PinnedFiles } from "../../../util/src/codepuppy-pinned-files"
import { createConnectorLaunchState } from "./connector-launch-state"
import { openDocumentGeneration } from "./document-generation"
import { officePythonPath } from "./document-resources"
import { OFFICE_PACKAGE_ID } from "./document-office-skills"
import { setPackageState } from "./packages-store/packages"
import { packagesStore } from "./packages-store/service"
import { installOfficePackage } from "../../test-component/office-package-fixture"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"

const roots: string[] = []
const generations: ReturnType<typeof openDocumentGeneration>[] = []
const ledgers: { close(): Promise<void> }[] = []
afterEach(async () => {
  for (const generation of generations.splice(0)) await generation.dispose()
  for (const ledger of ledgers.splice(0)) await ledger.close()
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true })
})
// Our own manifest contract with a controlled file boundary, not a published release claim.
const pin = { id: "libreoffice/darwin-arm64/test-version", family: "libreoffice", target: "darwin-arm64", version: "test-version", originUrl: "https://github.com/test/test/releases/download/test-version/fixture.dmg", provenanceUrl: "https://example.org/fixture", sha256: "a".repeat(64), bytes: 1 } as const
const pdf = join(import.meta.dir, "../../../ext/test-fixtures/document-runtime/control.pdf")

test("one generation answers the ext host, shows its preparation as one launch row, and that row's retry restarts the real runtime", async () => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "document-generation-"))); roots.push(root)
  const resourcesRoot = join(root, "resources")
  cpSync(join(import.meta.dir, "../../../ext/test-fixtures/document-assets"), join(resourcesRoot, "document-assets"), { recursive: true })
  mkdirSync(join(resourcesRoot, "document-assets", "node_modules"), { recursive: true })
  mkdirSync(join(resourcesRoot, "office-runtime", "bin"), { recursive: true })
  cpSync(join(import.meta.dir, "fixtures/office-python-darwin-arm64.header.bin"), officePythonPath(join(resourcesRoot, "office-runtime"), "darwin"))
  chmodSync(officePythonPath(join(resourcesRoot, "office-runtime"), "darwin"), 0o755)
  ledgers.push(await installOfficePackage(root))
  cpSync(join(import.meta.dir, "../../../ext/resources/document-runtime"), join(resourcesRoot, "document-runtime"), { recursive: true })
  const workspace = join(root, "workspace"); mkdirSync(workspace)
  const caller = { location: { directory: workspace }, sessionID: "ses_document" } as DocumentCaller
  let downloads = 0
  const launches = createConnectorLaunchState("3", {
    retry: async () => { throw Error("the document row must not restart a connector") },
    diagnostic: async () => ({ ok: false, error: "unavailable" }),
    openNetworkApproval: async () => ({ ok: false, error: "unavailable" }),
    chooseWorkspace: async () => ({ ok: false, error: "unavailable" }),
  })
  const generation = openDocumentGeneration({
    sidecarGeneration: 3, userData: root, resourcesRoot, packaged: true, platform: "darwin-arm64",
    documents: { python: process.execPath, assets: join(resourcesRoot, "document-assets"), templates: join(resourcesRoot, "document-assets", "templates"), documentRuntimeRoot: join(root, "document-runtime"), verify: "unused", render: "unused", recalculate: "unused", libreoffice: [pin] },
    manifest: { schemaVersion: 1, files: [pin] } satisfies PinnedFiles,
    diagnosticsRoot: join(root, "connector-runtime"),
    node: async () => process.execPath,
    // The first attempt meets a refused connection; the shared classifier must call it a download the user can retry.
    ensureFile: async (_id, _signal, progress) => {
      if (++downloads === 1) return { result: { ok: false, error: "network" }, failure: { kind: "connect", detail: "ECONNREFUSED relay" } }
      progress(1, 1)
      return { result: { ok: true, path: join(root, "fixture.dmg"), via: "cache" } }
    },
    extract: async ({ destination }) => { const file = join(destination, "LibreOffice/Contents/MacOS/soffice"); mkdirSync(join(file, ".."), { recursive: true }); writeFileSync(file, "extracted candidate") },
    writes: (path) => path === workspace || path.startsWith(`${workspace}/`),
    launches,
    chromium: async () => { throw Error("not an HTML case") },
  })
  generations.push(generation)
  let listener!: (event: { data: unknown }) => void
  const port: HubPort = { on: (_event, fn) => { listener = fn }, postMessage: (message) => { generation.receive(message, (reply) => listener({ data: reply })) } }
  const ext = createDocumentHostBridge(createHubBridge(port, { log: () => {} }), 3)
  generation.attach((message) => listener({ data: message }))
  // Location setup registers the fixed verification first (registerDocumentTools), as the ext plugin does.
  const verified: DocumentRuntimeVerifyTask[] = []
  const unregister = ext.host.subscribeRuntimeVerify(caller.location, async (task): Promise<DocumentRuntimeVerifyReceipt> => {
    verified.push(task)
    const pdfPath = join(task.jobRoot, "control.pdf")
    copyFileSync(pdf, pdfPath)
    return { ...task, status: "completed", version: pin.version, pdfPath, pdfSha256: createHash("sha256").update(readFileSync(pdf)).digest("hex"), pageCount: 1 }
  })

  await expect(ext.host.environment({ ...caller, location: { directory: root } } as DocumentCaller)).rejects.toThrow("not writable")
  const environment = await ext.host.environment(caller)
  expect(environment.node).toBe(process.execPath)
  expect(environment.workRoot).toBe(join(workspace, ".document-output"))
  // #1895:技能目录是已安装 package:office 里的 office-docs,不是随包资源。
  expect(environment.skills.startsWith(layoutPaths(root).packages)).toBe(true)
  expect(environment.skills.endsWith(join("skills", "office-docs"))).toBe(true)
  expect(readFileSync(join(environment.skills, "SKILL.md"), "utf8")).toContain("name: office-docs")
  expect(readFileSync(join(environment.skills, "scripts", "template.cjs"), "utf8")).toContain("templateBasis")
  const identity = { directory: workspace, server: DOCUMENT_RUNTIME_LAUNCH_SERVER, attempt: "document-runtime:3" }
  const row = async () => (await launches.api.list(workspace)).find((value) => value.identity.server === DOCUMENT_RUNTIME_LAUNCH_SERVER)
  await until(async () => (await row())?.state.phase === "failed")
  expect((await row())?.state).toEqual({ phase: "failed", failure: { kind: "download", detail: "ECONNREFUSED relay" }, diagnostic: "document-runtime:3" })

  expect(await launches.api.retry({ ...identity, attempt: "document-runtime:2" })).toEqual({ ok: false, error: "not-current" })
  expect(await launches.api.retry(identity)).toEqual({ ok: true })
  await until(async () => (await row())?.state.phase === "connected")
  expect(downloads).toBe(2)
  expect(verified).toHaveLength(1)
  await unregister()
})

test("an unpack failure gives the row's assistant entry the real diagnostic of this attempt", async () => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "document-generation-"))); roots.push(root)
  const resourcesRoot = join(root, "resources")
  cpSync(join(import.meta.dir, "../../../ext/test-fixtures/document-assets"), join(resourcesRoot, "document-assets"), { recursive: true })
  mkdirSync(join(resourcesRoot, "document-assets", "node_modules"), { recursive: true })
  mkdirSync(join(resourcesRoot, "office-runtime", "bin"), { recursive: true })
  cpSync(join(import.meta.dir, "fixtures/office-python-darwin-arm64.header.bin"), officePythonPath(join(resourcesRoot, "office-runtime"), "darwin"))
  chmodSync(officePythonPath(join(resourcesRoot, "office-runtime"), "darwin"), 0o755)
  ledgers.push(await installOfficePackage(root))
  cpSync(join(import.meta.dir, "../../../ext/resources/document-runtime"), join(resourcesRoot, "document-runtime"), { recursive: true })
  const workspace = join(root, "workspace"); mkdirSync(workspace)
  const caller = { location: { directory: workspace }, sessionID: "ses_document" } as DocumentCaller
  const launches = createConnectorLaunchState("4", {
    retry: async () => ({ ok: false, error: "unavailable" }),
    diagnostic: async () => ({ ok: false, error: "unavailable" }),
    openNetworkApproval: async () => ({ ok: false, error: "unavailable" }),
    chooseWorkspace: async () => ({ ok: false, error: "unavailable" }),
  })
  const generation = openDocumentGeneration({
    sidecarGeneration: 4, userData: root, resourcesRoot, packaged: true, platform: "darwin-arm64",
    documents: { python: process.execPath, assets: join(resourcesRoot, "document-assets"), templates: join(resourcesRoot, "document-assets", "templates"), documentRuntimeRoot: join(root, "document-runtime"), verify: "unused", render: "unused", recalculate: "unused", libreoffice: [pin] },
    manifest: { schemaVersion: 1, files: [pin] } satisfies PinnedFiles,
    diagnosticsRoot: join(root, "connector-runtime"),
    node: async () => process.execPath,
    ensureFile: async (_id, _signal, progress) => { progress(1, 1); return { result: { ok: true, path: join(root, "fixture.dmg"), via: "cache" } } },
    extract: async () => { throw Error("hdiutil: attach failed - image not recognized") },
    writes: (path) => path === workspace || path.startsWith(`${workspace}/`),
    launches,
    chromium: async () => { throw Error("not an HTML case") },
  })
  generations.push(generation)
  let listener!: (event: { data: unknown }) => void
  const port: HubPort = { on: (_event, fn) => { listener = fn }, postMessage: (message) => { generation.receive(message, (reply) => listener({ data: reply })) } }
  const ext = createDocumentHostBridge(createHubBridge(port, { log: () => {} }), 4)
  generation.attach((message) => listener({ data: message }))
  const unregister = ext.host.subscribeRuntimeVerify(caller.location, async (task): Promise<DocumentRuntimeVerifyReceipt> => ({ ...task, status: "failed", error: "not reached" }) as never)
  await ext.host.environment(caller)
  const identity = { directory: workspace, server: DOCUMENT_RUNTIME_LAUNCH_SERVER, attempt: "document-runtime:4" }
  const row = async () => (await launches.api.list(workspace)).find((value) => value.identity.server === DOCUMENT_RUNTIME_LAUNCH_SERVER)
  await until(async () => (await row())?.state.phase === "failed")
  expect((await row())?.state).toMatchObject({ phase: "failed", failure: { kind: "unknown" }, diagnostic: "document-runtime:4" })
  const diagnostic = await generation.diagnostic(identity)
  if (!diagnostic.ok) throw Error("expected the attempt's diagnostic")
  expect(diagnostic.value).toMatchObject({ identity, stage: "packages", exitCode: null, signal: null })
  expect(diagnostic.value.stderr).toContain("hdiutil: attach failed - image not recognized")
  expect(JSON.parse(readFileSync(diagnostic.value.transcriptFile, "utf8")).stderr).toBe(diagnostic.value.stderr)
  expect(await generation.diagnostic({ ...identity, directory: root })).toEqual({ ok: false, error: "unavailable" })
  expect(await generation.diagnostic({ ...identity, attempt: "document-runtime:3" })).toEqual({ ok: false, error: "unavailable" })
  await unregister()
})

// #1895 单元三 D2:办公技能只在已安装的 package:office 里 —— 没装或停用时,文档环境具名失败,不回落到别的路径。
test("the document environment names a missing or turned-off Office documents plugin instead of falling back", async () => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "document-generation-"))); roots.push(root)
  const resourcesRoot = join(root, "resources")
  cpSync(join(import.meta.dir, "../../../ext/test-fixtures/document-assets"), join(resourcesRoot, "document-assets"), { recursive: true })
  mkdirSync(join(resourcesRoot, "document-assets", "node_modules"), { recursive: true })
  mkdirSync(join(resourcesRoot, "office-runtime", "bin"), { recursive: true })
  cpSync(join(import.meta.dir, "fixtures/office-python-darwin-arm64.header.bin"), officePythonPath(join(resourcesRoot, "office-runtime"), "darwin"))
  chmodSync(officePythonPath(join(resourcesRoot, "office-runtime"), "darwin"), 0o755)
  cpSync(join(import.meta.dir, "../../../ext/resources/document-runtime"), join(resourcesRoot, "document-runtime"), { recursive: true })
  const workspace = join(root, "workspace"); mkdirSync(workspace)
  const caller = { location: { directory: workspace }, sessionID: "ses_document" } as DocumentCaller
  const launches = createConnectorLaunchState("5", {
    retry: async () => ({ ok: false, error: "unavailable" }),
    diagnostic: async () => ({ ok: false, error: "unavailable" }),
    openNetworkApproval: async () => ({ ok: false, error: "unavailable" }),
    chooseWorkspace: async () => ({ ok: false, error: "unavailable" }),
  })
  const generation = openDocumentGeneration({
    sidecarGeneration: 5, userData: root, resourcesRoot, packaged: true, platform: "darwin-arm64",
    documents: { python: process.execPath, assets: join(resourcesRoot, "document-assets"), templates: join(resourcesRoot, "document-assets", "templates"), documentRuntimeRoot: join(root, "document-runtime"), verify: "unused", render: "unused", recalculate: "unused", libreoffice: [pin] },
    manifest: { schemaVersion: 1, files: [pin] } satisfies PinnedFiles,
    diagnosticsRoot: join(root, "connector-runtime"),
    node: async () => process.execPath,
    ensureFile: async () => ({ result: { ok: false, error: "network" }, failure: { kind: "connect", detail: "not reached" } }),
    writes: (path) => path === workspace || path.startsWith(`${workspace}/`),
    launches,
    chromium: async () => { throw Error("not an HTML case") },
  })
  generations.push(generation)
  let listener!: (event: { data: unknown }) => void
  const port: HubPort = { on: (_event, fn) => { listener = fn }, postMessage: (message) => { generation.receive(message, (reply) => listener({ data: reply })) } }
  const ext = createDocumentHostBridge(createHubBridge(port, { log: () => {} }), 5)
  generation.attach((message) => listener({ data: message }))
  const unregister = ext.host.subscribeRuntimeVerify(caller.location, async (task): Promise<DocumentRuntimeVerifyReceipt> => ({ ...task, status: "failed", error: "not reached" }) as never)

  await expect(ext.host.environment(caller)).rejects.toThrow("Office documents plugin is not installed")
  ledgers.push(await installOfficePackage(root))
  expect((await ext.host.environment(caller)).skills.endsWith(join("skills", "office-docs"))).toBe(true)
  await setPackageState(packagesStore(), root, OFFICE_PACKAGE_ID, "global", false)
  await expect(ext.host.environment(caller)).rejects.toThrow("Office documents plugin is turned off")
  await unregister()
})

async function until(check: () => Promise<boolean>) {
  for (let attempt = 0; attempt < 6000; attempt++) {
    if (await check()) return
    await Bun.sleep(5)
  }
  throw Error("document generation did not settle")
}
