// Production catalog IPC commits canonical packages to the single SQLite ledger.
import { createHash } from "node:crypto"
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { afterAll, expect, mock, test } from "bun:test"
import bundledCatalog from "../src/renderer/extensions/codepuppy-catalog.json"
import type { PackageAdmissionPreviewV1 } from "../src/shared/package-admission"

type IpcHandler = (event: { sender: { id: number } }, ...args: unknown[]) => unknown

const handlers = new Map<string, IpcHandler>()
const tmp = mkdtempSync(join(tmpdir(), "req128-705-wiring-"))
const userData = join(tmp, "user-data")


const sha = (data: Uint8Array | string) => createHash("sha256").update(data).digest("hex")
const canonicalBytes = (value: unknown) => new TextEncoder().encode(`${JSON.stringify(value, null, 2)}\n`)

const AGENT_MD = "---\nname: wired-agent\ndescription: REQ-128 705 wiring fixture\nmode: subagent\n---\nprompt body\n"
const agentAssetBytes = new TextEncoder().encode(AGENT_MD)
const secretCanary = "REQ128_705_WIRING_SECRET_4a71c9"

const agentPayload = {
  schema: "codepuppy.host-extension-package.payload.agent.v1",
  behavior: {
    targetDir: "codepuppy-agents",
    asset: {
      sha256: sha(agentAssetBytes),
      bytes: agentAssetBytes.byteLength,
      mediaType: "text/markdown",
      url: "https://assets.test/req128-705/agent.md",
    },
  },
}
const mcpPayload = {
  schema: "codepuppy.host-extension-package.payload.mcp-remote.v1",
  behavior: {
    url: "https://mcp.example.invalid/service",
    headersTemplate: { Authorization: "Bearer {A_KEY}" },
    requiredSecrets: ["A_KEY"],
    auth: "none",
  },
}
const secretCanaryReinstall = "REQ128_705_WIRING_SECRET_ROTATED_be03d2"
const agentPayloadBytes = canonicalBytes(agentPayload)
const mcpPayloadBytes = canonicalBytes(mcpPayload)

const envelope = (
  packageId: string,
  componentId: string,
  profileId: string,
  payloadBytes: Uint8Array,
  capabilities: string[],
  payloadUrl: string,
) => ({
  schema: "codepuppy.host-extension-package.v1",
  prelude: { packageId, version: "1.0.0" },
  // #749 合同 v2:信封新增必填 `root`。本夹具是单组件,root 即该组件自身。
  root: componentId,
  presentation: { displayName: componentId, description: "REQ-128 #705 wiring fixture" },
  components: [
    {
      id: componentId,
      required: true,
      dependencies: [],
      profileId,
      profileVersion: 1,
      capabilities,
      payloadRef: {
        sha256: sha(payloadBytes),
        bytes: payloadBytes.byteLength,
        mediaType: `application/vnd.codepuppy.host-extension-package.${profileId}.v1+json`,
        url: payloadUrl,
      },
    },
  ],
  capabilities,
})

const agentEnvelope = envelope(
  "package:wired-agent",
  "agent:wired-agent",
  "agent",
  agentPayloadBytes,
  [],
  "https://assets.test/req128-705/agent-payload.json",
)
const mcpEnvelope = envelope(
  "package:wired-mcp",
  "mcp:wired-mcp",
  "mcp-remote",
  mcpPayloadBytes,
  ["codepuppy.secret-prerequisite.v1"],
  "https://assets.test/req128-705/mcp-payload.json",
)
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
  registerPackageCatalogReadIpcHandlers: (
    register: (channel: string, handler: IpcHandler) => void,
    refresh: () => Promise<unknown>,
  ) => {
    register("ext-remote-catalog", () => refresh())
    register("ext-package-detail", () => null)
  },
  refreshRemoteCatalog: async () => ({
    source: "remote",
    catalog: { version: "2026-07-31", entries: [bundledCatalog.entries.find((entry) => entry.id === "mcp:playwright")!], packages: [agentEnvelope, mcpEnvelope] },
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
  if (url.endsWith("agent-payload.json")) return new Response(agentPayloadBytes, { status: 200 })
  if (url.endsWith("mcp-payload.json")) return new Response(mcpPayloadBytes, { status: 200 })
  if (url.endsWith("agent.md")) return new Response(agentAssetBytes, { status: 200 })
  throw new Error(`unexpected fetch: ${url}`)
}) as typeof fetch

const { initCodePuppyEnvironment, getCodePuppyEnvironment } = await import("../src/main/codepuppy-environment")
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
  expect(await install("package:wired-mcp", "wiring-mcp-1", { "mcp:wired-mcp#A_KEY": secretCanary })).toMatchObject({ ok: true, kind: "mcp", name: "wired-mcp" })
  const paths = ledger.store.read(db => db.prepare("SELECT credential_path FROM package_secrets").all())
  expect(paths).toHaveLength(1)
  expect(readFileSync(String(paths[0]!.credential_path), "utf8")).toBe(secretCanary)
  expect(readFileSync(ledger.paths.runtimeSnapshot, "utf8")).not.toContain(secretCanary)
})

test("reinstall commits one new generation and collects only the superseded credential directory", async () => {
  const before = ledger.store.read(db => db.prepare("SELECT generation FROM packages WHERE package_id = 'package:wired-mcp'").get()!.generation)
  const previous = ledger.store.read(db => String(db.prepare("SELECT credential_path FROM package_secrets").get()!.credential_path))
  expect(await install("package:wired-mcp", "wiring-mcp-reinstall-1", { "mcp:wired-mcp#A_KEY": secretCanaryReinstall })).toMatchObject({ ok: true })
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
