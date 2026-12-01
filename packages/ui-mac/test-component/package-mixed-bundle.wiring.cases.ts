import { createHash } from "node:crypto"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { afterAll, expect, mock, spyOn, test } from "bun:test"
import type { PackageAdmissionPreviewV1 } from "../src/shared/package-admission"


import { LEAF_COMMAND_ID, LEAF_MCP_ID, LEAF_SKILL_ID, MCP_SECRET_PREREQUISITE_ID, MIXED_BUNDLE_PACKAGE_ID, mixedBundleFixture, ROOT_AGENT_ID, type MixedBundleFixture } from "./package-mixed-bundle.fixture"

type IpcHandler = (event: { sender: { id: number } }, ...args: unknown[]) => unknown

const handlers = new Map<string, IpcHandler>()
const tmp = mkdtempSync(join(tmpdir(), "req128-697-mixed-"))
const userData = join(tmp, "user-data")

const secretCanary = "REQ128_697_BUNDLE_SECRET_5b1e07"
const snapshotDigest = "5".repeat(64)

// 当前这一轮用的夹具(每个用例换一份;refreshRemoteCatalog 的 mock 每次读它)。
let fixture: MixedBundleFixture = mixedBundleFixture()
/** 让某个 URL 的取用失败 —— download fault 的到达方式。 */
let failAssetUrlContaining: string | null = null
let payloadFetches = 0
let assetFetches = 0
const fetchedUrls: string[] = []

mock.module("electron", () => ({
  BrowserWindow: class {
    static fromWebContents() {
      return undefined
    }
  },
  dialog: {
    showMessageBox: async () => ({ response: 1, checkboxChecked: false }),
    showOpenDialog: async () => ({ canceled: true, filePaths: [] }),
  },
  ipcMain: {
    handle: (channel: string, handler: IpcHandler) => handlers.set(channel, handler),
  },
}))

mock.module("../src/main/ipc", () => ({
  pickedFiles: {
    read: async () => {
      throw new Error("unexpected picked-file read")
    },
  },
}))

const logLines: string[] = []
mock.module("../src/main/logging", () => ({
  getLogger: () => ({
    error: (m: unknown) => logLines.push(String(m)),
    log: (m: unknown) => logLines.push(String(m)),
    warn: (m: unknown) => logLines.push(String(m)),
  }),
}))

mock.module("../src/main/ext-advisory-gate", () => ({
  listAdvisoryBlockedFacts: () => ({ ids: [], fresh: true }),
  makeAdvisoryGate: () => () => ({ allowed: true }),
}))

// remote-catalog:只替换**网络那一段**(`refreshRemoteCatalog`)。目录读通道的注册与安全视图
// 投影仍走真实现 —— 详情页那一面必须是生产投影出来的,否则「三个面逐字相同」里的第一个面
// 就是本用例自己造的。函数值同样在 mock 之前抓下来(见上面 ext-transaction 的同款陷阱)。
const realRemoteCatalog = await import("../src/main/remote-catalog")
const realRegisterPackageCatalogReadIpcHandlers = realRemoteCatalog.registerPackageCatalogReadIpcHandlers
const realEvaluateRemoteCatalogPackages = realRemoteCatalog.evaluateRemoteCatalogPackages
mock.module("../src/main/remote-catalog", () => ({
  ...realRemoteCatalog,
  downloadRemoteAsset: async () => ({ ok: false, reason: "unexpected remote asset download" }),
  readCachedCatalog: () => null,
  registerPackageCatalogReadIpcHandlers: realRegisterPackageCatalogReadIpcHandlers,
  refreshRemoteCatalog: async () =>
    realEvaluateRemoteCatalogPackages({
      source: "remote",
      catalog: { version: "2026-08-01", entries: [{}], packages: [fixture.envelope] },
      version: "2026-08-01",
      fetchedAt: "2026-08-01T00:00:00.000Z",
      via: "channel-dev",
      channel: "dev",
      snapshotDigest,
    } as never),
}))

/** `#1529`:main 发往 ext 的重载请求(像 server.ts 在 sidecar ready 时那样接上发送口)。 */
const reloadRequests: Array<Record<string, unknown>> = []
mock.module("../src/main/ext-mcp-activation", () => ({
  verifyInstalledMcp: async (name: string) => ({ reference: name, status: "connected" }),
  probeProjectMcpActivation: async () => "unverifiable" as const,
}))

const originalFetch = globalThis.fetch
globalThis.fetch = (async (input: string | URL | Request, init?: RequestInit) => {
  expect(init?.redirect).toBe("error")
  const url = String(input)
  fetchedUrls.push(url)
  if (failAssetUrlContaining && url.includes(failAssetUrlContaining))
    return new Response("nope", { status: 503 })
  // payload 的 url 都带 `/codepuppy-package/payload.json`;markdown 资产不带。
  if (url.endsWith("/codepuppy-package/payload.json")) {
    payloadFetches++
    const component = fixture.envelope.components.find((entry) => entry.payloadRef.url === url)
    if (!component) throw new Error(`unexpected payload fetch: ${url}`)
    return new Response(fixture.payloadByDigest.get(component.payloadRef.sha256)!.slice(), { status: 200 })
  }
  assetFetches++
  // `#828`:技能载荷现在是**一份清单**,取用按 URL 的尾段路由到那一条的字节。
  // 旧写法「不是 AGENT.md 就返回那一份 skill 字节」会让三个 URL 都拿到同一串 —— 那样
  // 「逐文件比对字节」断言的就是夹具自己,而不是宿主把哪一份写到了哪里。
  if (url.includes("AGENT.md")) {
    const agent = fixture.assetByDigest.get(sha(fixture.agentAsset))
    if (!agent) throw new Error(`unexpected asset fetch: ${url}`)
    return new Response(agent.slice(), { status: 200 })
  }
  if (url.includes("COMMAND.md")) {
    const command = fixture.assetByDigest.get(sha(fixture.commandAsset))
    if (!command) throw new Error(`unexpected asset fetch: ${url}`)
    return new Response(command.slice(), { status: 200 })
  }
  const prefix = "https://alphacodeone.com/catalog/assets/skill.generic-bundle-skill/1.0.0/"
  if (url.startsWith(prefix)) {
    const relative = url.slice(prefix.length)
    // 按 **URL 那一侧**路由(逃逸用例里 `urlPath` 与 `path` 刻意不同)。
    const file = fixture.skillFiles.find((candidate) => (candidate.urlPath ?? candidate.path) === relative)
    if (!file) throw new Error(`unexpected asset fetch: ${url}`)
    return new Response(file.data.slice(), { status: 200 })
  }
  throw new Error(`unexpected asset fetch: ${url}`)
}) as typeof fetch

const sha = (bytes: Uint8Array) => createHash("sha256").update(bytes).digest("hex")

const { registerExtIpcHandlers } = await import("../src/main/ext-ipc")
const { packageStoreFixture } = await import("./package-store-fixture")
const { installedPackages, packageView } = await import("../src/main/packages-store/queries")
const ledgerFixture = packageStoreFixture(userData)
const { codepuppySidecar } = registerExtIpcHandlers(
  userData,
  "dev",
  async () => ({ url: "http://127.0.0.1:39121", username: "opencode", password: "route-password" }),
  join(tmp, "home"),
  undefined, async () => undefined,
)
codepuppySidecar.attach((message) => void reloadRequests.push(message as Record<string, unknown>))

afterAll(async () => {
  await ledgerFixture.close()
  globalThis.fetch = originalFetch
  rmSync(tmp, { recursive: true, force: true })
})

const root = () => ledgerFixture.paths.engine
async function resetDisk() {
  await ledgerFixture.store.mutate("uninstall", async () => {}, db => { db.prepare("DELETE FROM packages").run(); return { value: undefined, afterCommit: [{ kind: "runtime-snapshot" }, { kind: "gc" }] } })
  fixture = mixedBundleFixture()
  failAssetUrlContaining = null
  payloadFetches = 0
  assetFetches = 0
  fetchedUrls.length = 0
  reloadRequests.length = 0
  logLines.length = 0
}
async function preview(attemptId: string) {
  const install = handlers.get("ext-install-catalog")
  if (!install) throw new Error("ext-install-catalog handler was not registered")
  const intent = { catalogId: MIXED_BUNDLE_PACKAGE_ID, scope: { scope: "global" as const }, attemptId }
  const first = await install({ sender: { id: 1 } }, intent)
  return { install, intent, first }
}

async function installBundle(attemptId: string, secrets: Record<string, string>) {
  const { install, intent, first } = await preview(attemptId)
  const staged = first as {
    ok: false
    stage?: string
    reason?: string
    authorization?: Array<{ key: string; requested: string[] }>
    packageAuthorization?: PackageAdmissionPreviewV1
  }
  if (staged.stage !== "authorize" || !staged.packageAuthorization)
    return { preview: staged, result: first }
  const result = await install(
    { sender: { id: 1 } },
    {
      ...intent,
      grants: { secrets },
      authorization: {
        confirmed: Object.fromEntries(staged.authorization!.map((item) => [item.key, item.requested])),
        binding: staged.packageAuthorization.binding,
      },
    },
  )
  return { preview: staged, result }
}

const grants = () => ({ [MCP_SECRET_PREREQUISITE_ID]: secretCanary })


function skillFiles() {
  const installed = installedPackages()[0]!
  const entry = installed.manifest.entries.find(entry => entry.kind === "skill")!
  if (entry.kind !== "skill") throw Error("Missing skill")
  return { installed, directory: join(installed.root, entry.directory) }
}

test("the production catalog channel installs a mixed bundle in one ledger transaction", async () => {
  await resetDisk()
  const before = ledgerFixture.store.read(db => db.prepare("SELECT count(*) AS total FROM tx_log").get()!.total)
  const { result } = await installBundle("mixed-complete", grants())
  expect(result).toMatchObject({ ok: true })
  expect(installedPackages().find(item => item.manifest.id === fixture.envelope.prelude.packageId)!.manifest.entries.map(entry => entry.id)).toEqual([ROOT_AGENT_ID, LEAF_SKILL_ID, LEAF_MCP_ID, LEAF_COMMAND_ID])
  const view = packageView()
  expect(view.records.filter(record => record.kind !== "bundle").map(record => record.kind).sort()).toEqual(["agent", "command", "mcp", "skill"])
  expect(view.packageGraphs).toHaveLength(1)
  expect(ledgerFixture.store.read(db => db.prepare("SELECT count(*) AS total FROM tx_log").get()!.total)).toBe(Number(before) + 1)
  const { directory } = skillFiles()
  for (const file of fixture.skillFiles) expect(readFileSync(join(directory, file.path))).toEqual(Buffer.from(file.data))
  expect(readFileSync(ledgerFixture.paths.runtimeSnapshot, "utf8")).not.toContain(secretCanary)
  expect(existsSync(join(root(), "installs.json"))).toBe(false)
})

test("a single-file skill still installs through the same production path", async () => {
  await resetDisk()
  fixture = mixedBundleFixture({ singleFileSkill: true })
  expect((await installBundle("mixed-single", grants())).result).toMatchObject({ ok: true })
  const { directory } = skillFiles()
  expect(readdirSync(directory)).toEqual(["SKILL.md"])
  expect(readFileSync(join(directory, "SKILL.md"))).toEqual(Buffer.from(fixture.skillFiles[0]!.data))
})

test("a payload naming a path outside the skill root is refused with zero installed rows", async () => {
  await resetDisk()
  fixture = mixedBundleFixture({ escapingSkillPath: true })
  const { result } = await installBundle("mixed-escape", grants())
  expect(result).toMatchObject({ ok: false })
  expect(String((result as { reason: string }).reason)).toContain("path")
  expect(installedPackages()).toEqual([])
  expect(existsSync(join(ledgerFixture.paths.packages, "evil.md"))).toBe(false)
})

test("removing the package deletes every skill file and its agent and MCP in one transaction", async () => {
  await resetDisk()
  expect((await installBundle("mixed-remove", grants())).result).toMatchObject({ ok: true })
  const { installed, directory } = skillFiles()
  expect(await handlers.get("ext-uninstall-package")!({ sender: { id: 1 } }, MIXED_BUNDLE_PACKAGE_ID)).toMatchObject({ ok: true })
  expect(installedPackages()).toEqual([])
  expect(existsSync(installed.root)).toBe(false)
  expect(existsSync(directory)).toBe(false)
  expect(ledgerFixture.store.read(db => db.prepare("SELECT count(*) AS total FROM tx_log WHERE op = 'uninstall' AND state = 'done'").get()!.total)).toBeGreaterThan(0)
})

test("download and SQL commit failures leave all installed facts and snapshot old", async () => {
  await resetDisk()
  failAssetUrlContaining = "AGENT.md"
  expect((await installBundle("mixed-download-fault", grants())).result).toMatchObject({ ok: false })
  expect(installedPackages()).toEqual([])
  failAssetUrlContaining = null
  const before = readFileSync(ledgerFixture.paths.runtimeSnapshot)
  const original = ledgerFixture.store.mutate.bind(ledgerFixture.store)
  const failure = spyOn(ledgerFixture.store, "mutate").mockImplementation((op, prepare, commit) => original(op, prepare, (db, staged) => { commit(db, staged); throw Error("injected commit failure") }))
  try { expect((await installBundle("mixed-sql-fault", grants())).result).toMatchObject({ ok: false }) } finally { failure.mockRestore() }
  expect(installedPackages()).toEqual([])
  expect(readFileSync(ledgerFixture.paths.runtimeSnapshot)).toEqual(before)
})

test("startup recovery removes a registered prepared credential directory and leaves committed content live", async () => {
  await resetDisk()
  expect((await installBundle("mixed-recovery-live", grants())).result).toMatchObject({ ok: true })
  const live = installedPackages()[0]!.root
  const txId = "prepared-mixed-recovery"
  const dir = join(ledgerFixture.paths.mcpSecrets, "generic-bundle-remote", txId)
  mkdirSync(dir, { recursive: true, mode: 0o700 })
  writeFileSync(join(dir, "A_KEY"), "aborted-fixture", { mode: 0o400 })
  ledgerFixture.store.read(db => db.prepare("SELECT tx_id FROM tx_log").all())
  await ledgerFixture.store.mutate("save-config", async () => {}, db => {
    db.prepare("INSERT INTO tx_log (tx_id,op,state,staging_dir,prepared_secret_dirs_json,created_at) VALUES (?,'install','prepared',?,?,'now')").run(txId, join(ledgerFixture.paths.staging, txId), JSON.stringify([dir]))
    return { value: undefined, afterCommit: [] }
  })
  const recovered = ledgerFixture.store.recover()
  expect(recovered.aborted).toContain(txId)
  expect(existsSync(dir)).toBe(false)
  expect(existsSync(live)).toBe(true)
})

test("signed package child toggles use the verified source integrity and refuse catalog drift", async () => {
  await resetDisk()
  expect((await installBundle("mixed-verified-toggle", grants())).result).toMatchObject({ ok: true })
  const toggle = (state: "enabled" | "disabled") => handlers.get("ext-set-install-state")!({ sender: { id: 1 } }, { type: "mcp", name: "generic-bundle-remote", scope: "global", state })
  expect(await toggle("enabled")).toMatchObject({ ok: true })
  expect(await toggle("disabled")).toMatchObject({ ok: true })
  const drifted = structuredClone(fixture.envelope)
  drifted.components[0]!.payloadRef.sha256 = "0".repeat(64)
  fixture = { ...fixture, envelope: drifted }
  expect(await toggle("enabled")).toMatchObject({ ok: false, code: "curation-unverifiable" })
  expect(installedPackages()[0]!.entries.find(item => item.entry.id === LEAF_MCP_ID)!.enabled).toBe(false)
})
