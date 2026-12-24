// Production catalog IPC commits canonical packages to the single SQLite ledger.
import { createHash } from "node:crypto"
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { afterAll, expect, mock, test } from "bun:test"
import { rendererCatalogFixture } from "../test-fixtures/catalog-v2/fixture"
const bundledCatalog = await rendererCatalogFixture()
import type { PackageAdmissionPreviewV1 } from "../src/shared/package-admission"

type IpcHandler = (event: { sender: { id: number } }, ...args: unknown[]) => unknown

const handlers = new Map<string, IpcHandler>()
const tmp = mkdtempSync(join(tmpdir(), "req128-705-wiring-"))
const userData = join(tmp, "user-data")


const sha = (data: Uint8Array | string) => createHash("sha256").update(data).digest("hex")
const canonicalBytes = (value: unknown) => new TextEncoder().encode(`${JSON.stringify(value, null, 2)}\n`)

const AGENT_MD = "---\nname: wired-agent\ndescription: REQ-128 705 wiring fixture\nmode: subagent\n---\nprompt body\n"
const secretCanary = "REQ128_705_WIRING_SECRET_4a71c9"
const secretCanaryReinstall = "REQ128_705_REENTRY_CANARY"
const { catalogFixture, producerArchive } = await import("../test-fixtures/catalog-v2/fixture")
const { archiveFixture } = await import("./package-mixed-bundle.fixture")
const agent = structuredClone(catalogFixture().usable.find(item => item.manifest.id === "agent:bug-triage")!.manifest)
agent.id = "package:wired-agent"; agent.name = "wired-agent"
agent.entries[0]!.id = "agent:wired-agent"; agent.entries[0]!.sourceName = "wired-agent"
if (agent.entries[0]!.kind !== "agent") throw Error("agent fixture")
agent.entries[0]!.instruction = [AGENT_MD]
const agentFixture = await archiveFixture(agent, new Map([[agent.entries[0]!.sourcePath, new TextEncoder().encode(AGENT_MD)]]))
const mcp = structuredClone(catalogFixture().usable.find(item => item.manifest.id === "package:github")!.manifest)
mcp.id = "package:wired-mcp"; mcp.name = "wired-mcp"
const entry = mcp.entries[0]!
if (entry.kind !== "mcp" || entry.transport === "stdio") throw Error("remote fixture")
entry.id = "mcp:wired-mcp"; entry.sourceName = "wired-mcp"; entry.url = ["https://mcp.example.invalid/service"]; entry.headers = { Authorization: ["Bearer ", { secret: "A_KEY" }] }
mcp.secrets = [{ id: "A_KEY", componentId: entry.id, label: "A_KEY", targets: [] }]
const mcpFixture = await archiveFixture(mcp, new Map([[entry.sourcePath, canonicalBytes(entry)]]))
mcpFixture.catalog.usable[0]!.payloadUrl += "?mcp"
const fixtureCatalog = { ...catalogFixture(), usable: [...catalogFixture().usable, ...agentFixture.catalog.usable, ...mcpFixture.catalog.usable] }
const snapshotDigest = "4".repeat(64)

// ── 计数器:包住真实现,不改写行为 ────────────────────────────────────────────────────────────


// Install the Electron boundary before builders can import official recipe prerequisites.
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

mock.module("../src/main/logging", () => ({
  getLogger: () => ({ error: () => {}, log: () => {}, warn: () => {} }),
}))

mock.module("../src/main/ext-advisory-gate", () => ({
  listAdvisoryBlockedFacts: () => ({ ids: [], fresh: true }),
  makeAdvisoryGate: () => () => ({ allowed: true }),
}))

mock.module("../src/main/remote-catalog", () => ({
  downloadRemoteAsset: async () => ({ ok: false, reason: "unexpected remote asset download" }),
  readCachedCatalog: () => null,
    readLocalCatalog: async () => {
      const { evaluateCatalogPackagesForHost } = await import("../src/main/package-installability")
      const local = fixtureCatalog
      return { entries: [], channel: "cache", version: local.version, packages: (await evaluateCatalogPackagesForHost(local)).views }
    },
  registerPackageCatalogReadIpcHandlers: (
    register: (channel: string, handler: IpcHandler) => void,
    refresh: () => Promise<unknown>,
  ) => {
    register("ext-remote-catalog", () => refresh())
    register("ext-package-detail", () => null)
  },
  refreshRemoteCatalog: async () => ({
    source: "remote",
    catalog: fixtureCatalog,
    version: "2026-07-31",
    fetchedAt: "2026-07-31T00:00:00.000Z",
    via: "channel-dev",
    channel: "dev",
    snapshotDigest,
  }),
}))

mock.module("../src/main/ext-mcp-activation", () => ({
  verifyInstalledMcp: async (name: string) => ({ reference: name, status: "connected" }),
  probeProjectMcpActivation: async () => "unverifiable" as const,
}))

const originalFetch = globalThis.fetch
globalThis.fetch = (async (input: string | URL | Request, init?: RequestInit) => {
  expect(init?.redirect).toBe("error")
  const url = String(input)
  if (url === agentFixture.catalog.usable[0]!.payloadUrl) return new Response(Buffer.from(agentFixture.archive))
  if (url === mcpFixture.catalog.usable[0]!.payloadUrl) return new Response(Buffer.from(mcpFixture.archive))
  const item = fixtureCatalog.usable.find(item => item.payloadUrl === url)
  if (item?.payloadBytes && item.payloadSha256) return new Response(await producerArchive({ url, bytes: item.payloadBytes, sha256: item.payloadSha256.slice(7) }))
  throw new Error(`unexpected fetch: ${url}`)
}) as typeof fetch

const { initCodePuppyEnvironment, getCodePuppyEnvironment } = await import("../../ext/host/main/codepuppy-environment")
const { registerExtIpcHandlers } = await import("../src/main/ext-ipc")
// 前置事实用**生产读法**表述,与 buildMcpTxItems 的闸判据同一对函数 —— 不在测试里另写一份等价链。
const { readMcpLeafStrict } = await import("../src/main/ext-config")
const { findRecordV2 } = await import("../src/main/packages-store/queries")

const { packageStoreFixture } = await import("./package-store-fixture")
const ledger = packageStoreFixture(userData)
const root = ledger.paths.engine
registerExtIpcHandlers(
  userData,
  "dev",
  async () => ({ url: "http://127.0.0.1:39118", username: "opencode", password: "route-password" }),
  join(tmp, "home"),
  undefined, async () => undefined,
)


afterAll(async () => {
  await ledger.close()
  globalThis.fetch = originalFetch
  rmSync(tmp, { recursive: true, force: true })
})

async function install(catalogId: string, attemptId: string, secrets?: Record<string, string>) {
  const handler = handlers.get("ext-install-catalog")
  if (!handler) throw new Error("ext-install-catalog handler was not registered")
  const intent = { catalogId, scope: { scope: "global" as const }, attemptId }
  const first = await handler({ sender: { id: 1 } }, intent)
  const preview = first as {
    ok: false
    stage: string
    authorization: Array<{ key: string; requested: string[] }>
    packageAuthorization: PackageAdmissionPreviewV1
  }
  if (preview.stage !== "authorize") throw new Error(`expected preview, got ${JSON.stringify(first)}`)
  return handler(
    { sender: { id: 1 } },
    {
      ...intent,
      ...(secrets ? { grants: { secrets } } : {}),
      authorization: {
        confirmed: Object.fromEntries(preview.authorization.map((item) => [item.key, item.requested])),
        binding: preview.packageAuthorization.binding,
      },
    },
  )
}

test("production startup recovers the same SQLite authority without a legacy journal", () => {
  ledger.store.recover()
  expect(existsSync(ledger.paths.packagesDb)).toBe(true)
  expect(existsSync(join(root, "ext-tx"))).toBe(false)
})

test("the real catalog IPC installs an agent into the canonical tree and snapshot", async () => {
  expect(await install("package:wired-agent", "wiring-agent-1")).toMatchObject({ ok: true, kind: "agent", name: "wired-agent" })
  const { installedPackages } = await import("../src/main/packages-store/queries")
  const installed = installedPackages().find(item => item.manifest.id === "package:wired-agent")!
  expect(readFileSync(join(installed.root, installed.manifest.entries[0]!.sourcePath), "utf8")).toBe(AGENT_MD)
  expect(readFileSync(ledger.paths.runtimeSnapshot, "utf8")).toContain("wired-agent")
  expect(existsSync(join(root, "installs.json"))).toBe(false)
})

test("the real catalog IPC installs a secret-bearing MCP without persisting credential values in a projection", async () => {
  expect(await install("package:wired-mcp", "wiring-mcp-1", { "A_KEY": secretCanary })).toMatchObject({ ok: true, kind: "mcp", name: "wired-mcp" })
  const paths = ledger.store.read(db => db.prepare("SELECT credential_path FROM package_secrets").all())
  expect(paths).toHaveLength(1)
  expect(readFileSync(String(paths[0]!.credential_path), "utf8")).toBe(secretCanary)
  expect(readFileSync(ledger.paths.runtimeSnapshot, "utf8")).not.toContain(secretCanary)
})

test("reinstall commits one new generation and collects only the superseded credential directory", async () => {
  const before = ledger.store.read(db => db.prepare("SELECT generation FROM packages WHERE package_id = 'package:wired-mcp'").get()!.generation)
  const previous = ledger.store.read(db => String(db.prepare("SELECT credential_path FROM package_secrets").get()!.credential_path))
  expect(await install("package:wired-mcp", "wiring-mcp-reinstall-1", { "A_KEY": secretCanaryReinstall })).toMatchObject({ ok: true })
  const current = ledger.store.read(db => String(db.prepare("SELECT credential_path FROM package_secrets").get()!.credential_path))
  expect(current).not.toBe(previous)
  expect(existsSync(previous)).toBe(false)
  expect(readFileSync(current, "utf8")).toBe(secretCanaryReinstall)
  expect(ledger.store.read(db => db.prepare("SELECT generation FROM packages WHERE package_id = 'package:wired-mcp'").get()!.generation)).toBe(Number(before) + 1)
})

test("A2 real source-install IPC routes catalog Playwright and a signed package through the single entry", async () => {
  const handler = handlers.get("ext-install-from-source")!
  expect(await handler({ sender: { id: 1 } }, { requestId: "catalog_playwright_a2", source: { kind: "catalog", catalogId: "mcp:playwright" }, effect: { kind: "all-projects" }, via: "hub" })).toMatchObject({ ok: true, packageId: "mcp:playwright", source: { kind: "catalog" }, installed: [{ kind: "mcp", hostName: "playwright" }] })
  expect(findRecordV2(root, "mcp", "playwright")?.desiredState).toBe("enabled")
  expect(readMcpLeafStrict("playwright")).toMatchObject({ ok: true, value: { command: ["npx", "-y", "@playwright/mcp@0.0.77"] } })
  expect(await handler({ sender: { id: 1 } }, { requestId: "catalog_package_a2", source: { kind: "catalog", catalogId: "package:wired-agent" }, effect: { kind: "all-projects" }, via: "chat" })).toMatchObject({ ok: true, packageId: "package:wired-agent" })
})
