import { catalogFixture, catalogWithPackages, packageArchive } from "../test-fixtures/catalog-v2/fixture"
import { createHash } from "node:crypto"
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { afterAll, expect, mock, test } from "bun:test"
import type { PackageAdmissionPreviewV1 } from "../src/shared/package-admission"
import { packageView } from "../src/main/packages-store/queries"

type IpcHandler = (event: { sender: { id: number } }, ...args: unknown[]) => unknown

const handlers = new Map<string, IpcHandler>()
const tmp = mkdtempSync(join(tmpdir(), "package-admission-ipc-"))
const userData = join(tmp, "user-data")
const envelope = catalogFixture().usable.find(item => item.manifest.id === "package:github")!.manifest
const payloadBytes = await packageArchive(envelope.id)
const catalog = { ...catalogWithPackages(envelope), needsNewerApp: ["opencode:future"] }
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
    readLocalCatalog: async () => {
      const { evaluateCatalogPackagesForHost } = await import("../src/main/package-installability")
      const local = catalog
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
    catalog,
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
globalThis.fetch = (async (input: string | URL | Request, init?: RequestInit) => {
  // DESIGN-v033-core-reliability §4.4–§4.5(#1919 R1):装完托管收敛会读一次引擎;本夹具的引擎不可达,该轮如实落「unavailable」,不算载荷下载。
  const url = typeof input === "object" && "url" in input ? input.url : String(input)
  if (url.startsWith("http://127.0.0.1:39117/")) return new Response(null, { status: 503 })
  payloadFetches++
  expect(init?.redirect).toBe("error")
  return new Response(payloadBytes, { status: 200 })
}) as typeof fetch

const { initCodePuppyEnvironment, getCodePuppyEnvironment } = await import("../../ext/host/main/codepuppy-environment")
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


export { handlers, userData, ledgerFixture, snapshotDigest, envelope }
export const fetchCount = () => payloadFetches
