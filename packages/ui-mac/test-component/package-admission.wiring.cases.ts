import { createHash } from "node:crypto"
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { afterAll, expect, mock, test } from "bun:test"
import type { CodePuppyPackageEnvelopeV1, PackageProfilePayloadV1 } from "../src/shared/host-extension-package-contract/decoder"
import type { PackageAdmissionPreviewV1 } from "../src/shared/package-admission"
import { packageView } from "../src/main/packages-store/queries"

type IpcHandler = (event: { sender: { id: number } }, ...args: unknown[]) => unknown

const handlers = new Map<string, IpcHandler>()
const tmp = mkdtempSync(join(tmpdir(), "package-admission-ipc-"))
const userData = join(tmp, "user-data")
const payload = {
  schema: "codepuppy.host-extension-package.payload.mcp-remote.v1",
  behavior: {
    url: "https://mcp.example.com/",
    headersTemplate: { Authorization: "Bearer {A_KEY}" },
    requiredSecrets: ["A_KEY"],
    auth: "none",
  },
} as unknown as PackageProfilePayloadV1
const payloadBytes = new TextEncoder().encode(`${JSON.stringify(payload, null, 2)}\n`)
// 宿主自持的 v2 信封,沿用 producer 语料的身份。vendored producer 产物本身没有 `root`,
// 在 v2 合同下应当被拒 —— 那道过渡闸在 package-installability{,.wiring}.test.ts,不在这里重述。
const envelope = {
  schema: "codepuppy.host-extension-package.v1",
  prelude: { packageId: "package:generic-remote-mcp", version: "1.0.0" },
  presentation: {
    displayName: "Generic Remote MCP",
    description: "Generic Phase 1 compiler corpus input.",
  },
  root: "mcp:generic-remote",
  components: [
    {
      id: "mcp:generic-remote",
      required: true,
      dependencies: [],
      profileId: "mcp-remote",
      profileVersion: 1,
      capabilities: ["codepuppy.secret-prerequisite.v1"],
      payloadRef: {
        sha256: createHash("sha256").update(payloadBytes).digest("hex"),
        bytes: payloadBytes.byteLength,
        mediaType: "application/vnd.codepuppy.host-extension-package.mcp-remote.v1+json",
        url: "https://alphacodeone.com/catalog/assets/mcp.generic-remote/1.0.0/alpha-package/payload.json",
      },
    },
  ],
  capabilities: ["codepuppy.secret-prerequisite.v1"],
} as unknown as CodePuppyPackageEnvelopeV1
const snapshotDigest = "6".repeat(64)
const secretCanary = "REQ128_IPC_SECRET_64c3b7"
let payloadFetches = 0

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
  getLogger: () => ({
    error: () => {},
    log: () => {},
    warn: () => {},
  }),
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
    catalog: { version: "2026-07-31", entries: [{}], packages: [envelope] },
    version: "2026-07-31",
    fetchedAt: "2026-07-31T00:00:00.000Z",
    via: "channel-dev",
    channel: "dev",
    snapshotDigest,
  }),
}))

mock.module("../src/main/ext-mcp-activation", () => ({
  verifyInstalledMcp: async (name: string) => ({
    reference: name,
    status: "connected",
  }),
  probeProjectMcpActivation: async () => "unverifiable" as const,
}))

const originalFetch = globalThis.fetch
globalThis.fetch = (async (_input: string | URL | Request, init?: RequestInit) => {
  payloadFetches++
  expect(init?.redirect).toBe("error")
  if (payloadFetches === 2) expect(existsSync(join(userData, "credentials", "mcp"))).toBe(false)
  return new Response(payloadBytes, { status: 200 })
}) as typeof fetch

const { initCodePuppyEnvironment, getCodePuppyEnvironment } = await import("../src/main/codepuppy-environment")
const { registerExtIpcHandlers } = await import("../src/main/ext-ipc")

const { packageStoreFixture } = await import("./package-store-fixture")
const ledgerFixture = packageStoreFixture(userData)
registerExtIpcHandlers(
  userData,
  "dev",
  async () => ({
    url: "http://127.0.0.1:39117",
    username: "opencode",
    password: "route-password",
  }),
  join(tmp, "home"),
  undefined, async () => undefined,
)

afterAll(async () => {
  await ledgerFixture.close()
  globalThis.fetch = originalFetch
  rmSync(tmp, { recursive: true, force: true })
})

test("real ext-install-catalog IPC binds preview, revalidates, then commits through the real transaction", async () => {
  const install = handlers.get("ext-install-catalog")
  if (!install) throw new Error("ext-install-catalog handler was not registered")
  const intent = {
    catalogId: envelope.prelude.packageId,
    scope: { scope: "global" },
    attemptId: "ipc-attempt-1",
  }
  const first = await install({ sender: { id: 1 } }, intent)
  if (
    !first ||
    typeof first !== "object" ||
    (first as { ok?: unknown }).ok !== false ||
    (first as { stage?: unknown }).stage !== "authorize"
  )
    throw new Error(`expected package authorization preview, got ${JSON.stringify(first)}`)
  const preview = first as {
    authorization: Array<{ key: string; requested: string[] }>
    packageAuthorization: PackageAdmissionPreviewV1
  }
  expect(Object.keys(preview.packageAuthorization.binding).sort()).toEqual([
    "capabilityDigest",
    "envelopeDigest",
    "graphDigest",
    "itemDigests",
    "snapshotDigest",
  ])
  expect(preview.packageAuthorization.binding.snapshotDigest).toBe(snapshotDigest)
  expect(preview.packageAuthorization.plan).toEqual({
    packageId: envelope.prelude.packageId,
    version: envelope.prelude.version,
    scope: { scope: "global" },
    items: [
      {
        included: true,
        componentId: "mcp:generic-remote",
        role: "root",
        required: true,
        key: "mcp--generic-remote",
        kind: "mcp",
        name: "generic-remote",
        manifestDigest: expect.stringMatching(/^sha256:[0-9a-f]{64}$/),
        payloadDigest: `sha256:${envelope.components[0].payloadRef.sha256}`,
        capabilities: ["codepuppy.secret-prerequisite.v1"],
        prerequisites: [
          {
            prerequisiteId: "mcp:generic-remote#A_KEY",
            label: "A_KEY",
            required: true,
          },
        ],
        operations: ["write-generation", "write-install-record", "write-capability-grant"],
      },
    ],
  })
  expect(JSON.stringify(preview.packageAuthorization.plan)).not.toContain(secretCanary)
  expect(payloadFetches).toBe(1)
  expect(existsSync(join(userData, "credentials", "mcp"))).toBe(false)

  const result = await install(
    { sender: { id: 1 } },
    {
      ...intent,
      grants: { secrets: { "mcp:generic-remote#A_KEY": secretCanary } },
      authorization: {
        confirmed: Object.fromEntries(preview.authorization.map((item) => [item.key, item.requested])),
        binding: preview.packageAuthorization.binding,
      },
    },
  )
  expect(result).toMatchObject({
    ok: true,
    kind: "mcp",
    name: "generic-remote",
    installedDisabled: true,
  })
  expect(JSON.stringify(result)).not.toContain(secretCanary)
  expect(payloadFetches).toBe(2)

  const serverDir = join(userData, "credentials", "mcp", "generic-remote")
  const versions = readdirSync(serverDir)
  expect(versions).toHaveLength(1)
  const secretFile = ledgerFixture.store.read(db => String(db.prepare("SELECT credential_path FROM package_secrets").get()!.credential_path))
  expect(readFileSync(secretFile, "utf8")).toBe(secretCanary)
  expect(statSync(secretFile).mode & 0o777).toBe(0o600)
  const root = ledgerFixture.paths.engine
  expect(readFileSync(ledgerFixture.paths.runtimeSnapshot, "utf8")).toContain(`{file:${secretFile}}`)
  expect(readFileSync(ledgerFixture.paths.runtimeSnapshot, "utf8")).not.toContain(secretCanary)
  expect(existsSync(join(root, "installs.json"))).toBe(false)
  expect(existsSync(join(root, "ext-store"))).toBe(false)
  const view = packageView()
  expect(view.records.find(record => record.kind === "mcp" && record.name === "generic-remote")).toBeDefined()
  expect(view.packageGraphs[0]!.installedGraphDigest).toBe(preview.packageAuthorization.plan.items.find(item => item.included)!.manifestDigest)
  expect(view.claims).toMatchObject([{ kind: "mcp", name: "generic-remote" }])
  expect(ledgerFixture.store.read(db => db.prepare("SELECT op,state FROM tx_log").all())).toEqual([{ op: "install", state: "done" }])
})
