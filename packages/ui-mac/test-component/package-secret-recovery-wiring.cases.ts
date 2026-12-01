import { configureMainEngineStorage } from "./codepuppy-bootstrap-fixture"
// REQ-128 #712 生产接线闸。
//
// 判据不是「释放函数能用」——那是单元测试。判据是**崩溃恢复的生产接线真的会释放它**:
// `registerExtIpcHandlers` 构造的 recoveryOpts 必须带 releasePrepared,而且引擎真的调到它。
//
// 到达方式不是合成的:用户点安装 → 事务在授权终闸之后 populate 了受限密钥版本 → 进程在提交前
// 死掉。盘上于是留着一个 0600 的密钥目录,而 live config 从未指向它。下一次任何写操作(或下次
// 启动)都要经恢复 gate,那里必须把它收掉 —— 同时**绝不**碰 live config 仍在引用的那个版本。
//
// 反向确认过:把 ext-ipc.ts 的 `releasePrepared:` 一行删掉,孤儿版本目录原样留在盘上,本文件转红。
import { createHash } from "node:crypto"
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { mkdtempSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { afterAll, expect, mock, test } from "bun:test"
import type { PackageAdmissionPreviewV1 } from "../src/shared/package-admission"

type IpcHandler = (event: { sender: { id: number } }, ...args: unknown[]) => unknown

const handlers = new Map<string, IpcHandler>()
const tmp = mkdtempSync(join(tmpdir(), "req128-712-recovery-"))
const userData = join(tmp, "user-data")
configureMainEngineStorage(userData,join(userData,"state/engine/engine-global"))

const sha = (data: Uint8Array | string) => createHash("sha256").update(data).digest("hex")
const canonicalBytes = (value: unknown) => new TextEncoder().encode(`${JSON.stringify(value, null, 2)}\n`)

const liveSecret = "REQ128_712_LIVE_SECRET_c31f8a"
const orphanSecret = "REQ128_712_ORPHAN_SECRET_7e02d4"

const mcpPayload = {
  schema: "codepuppy.host-extension-package.payload.mcp-remote.v1",
  behavior: {
    url: "https://mcp.example.invalid/service",
    headersTemplate: { Authorization: "Bearer {A_KEY}" },
    requiredSecrets: ["A_KEY"],
    auth: "none",
  },
}
const mcpPayloadBytes = canonicalBytes(mcpPayload)
const mcpEnvelope = {
  schema: "codepuppy.host-extension-package.v1",
  prelude: { packageId: "package:recovery-mcp", version: "1.0.0" },
  // #749 合同 v2:信封新增必填 `root`。本夹具是单组件,root 即该组件自身。
  root: "mcp:recovery-mcp",
  presentation: { displayName: "recovery-mcp", description: "REQ-128 #712 recovery wiring fixture" },
  components: [
    {
      id: "mcp:recovery-mcp",
      required: true,
      dependencies: [],
      profileId: "mcp-remote",
      profileVersion: 1,
      capabilities: ["codepuppy.secret-prerequisite.v1"],
      payloadRef: {
        sha256: sha(mcpPayloadBytes),
        bytes: mcpPayloadBytes.byteLength,
        mediaType: "application/vnd.codepuppy.host-extension-package.mcp-remote.v1+json",
        url: "https://assets.test/req128-712/mcp-payload.json",
      },
    },
  ],
  capabilities: ["codepuppy.secret-prerequisite.v1"],
}
const snapshotDigest = "6".repeat(64)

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

// 恢复日志要能被读到 —— 「引擎真的走了释放这一步」的正面证据。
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
    catalog: { version: "2026-08-01", entries: [{}], packages: [mcpEnvelope] },
    version: "2026-08-01",
    fetchedAt: "2026-08-01T00:00:00.000Z",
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
  if (url.endsWith("mcp-payload.json")) return new Response(mcpPayloadBytes, { status: 200 })
  throw new Error(`unexpected fetch: ${url}`)
}) as typeof fetch

const { registerExtIpcHandlers } = await import("../src/main/ext-ipc")
const { packageStoreFixture } = await import("./package-store-fixture")
const ledger = packageStoreFixture(userData)
registerExtIpcHandlers(
  userData,
  "dev",
  async () => ({ url: "http://127.0.0.1:39119", username: "opencode", password: "route-password" }),
  join(tmp, "home"),
  undefined, async () => undefined,
)

afterAll(async () => {
  await ledger.close()
  globalThis.fetch = originalFetch
  rmSync(tmp, { recursive: true, force: true })
})

async function install(attemptId: string, secrets: Record<string, string>) {
  const handler = handlers.get("ext-install-catalog")
  if (!handler) throw new Error("ext-install-catalog handler was not registered")
  const intent = { catalogId: "package:recovery-mcp", scope: { scope: "global" as const }, attemptId }
  const first = await handler({ sender: { id: 1 } }, intent)
  const preview = first as {
    stage: string
    authorization: Array<{ key: string; requested: string[] }>
    packageAuthorization: PackageAdmissionPreviewV1
  }
  if (preview.stage !== "authorize") throw new Error(`expected preview, got ${JSON.stringify(first)}`)
  return handler(
    { sender: { id: 1 } },
    {
      ...intent,
      grants: { secrets },
      authorization: {
        confirmed: Object.fromEntries(preview.authorization.map((item) => [item.key, item.requested])),
        binding: preview.packageAuthorization.binding,
      },
    },
  )
}

const serverDir = () => join(userData, "credentials", "mcp", "recovery-mcp")

test("the production recovery wiring releases a prepared secret directory and spares the live ledger reference", async () => {
  expect(await install("recovery-mcp-1", { "mcp:recovery-mcp#A_KEY": liveSecret })).toMatchObject({ ok: true })
  const liveFile = ledger.store.read(db => String(db.prepare("SELECT credential_path FROM package_secrets").get()!.credential_path))
  const before = JSON.parse(readFileSync(ledger.paths.runtimeSnapshot, "utf8"))
  const txId = "prepared-secret-recovery"
  const dir = join(serverDir(), txId)
  mkdirSync(dir, { recursive: true, mode: 0o700 })
  writeFileSync(join(dir, "A_KEY"), orphanSecret, { mode: 0o400 })
  await ledger.store.mutate("save-config", async () => {}, db => {
    db.prepare("INSERT INTO tx_log (tx_id,op,state,staging_dir,prepared_secret_dirs_json,created_at) VALUES (?,'install','prepared',?,?,'now')").run(txId, join(ledger.paths.staging, txId), JSON.stringify([dir]))
    return { value: undefined, afterCommit: [] }
  })
  expect(ledger.store.recover().aborted).toContain(txId)
  expect(existsSync(dir)).toBe(false)
  expect(readFileSync(liveFile, "utf8")).toBe(liveSecret)
  const after = JSON.parse(readFileSync(ledger.paths.runtimeSnapshot, "utf8"))
  expect(after.revision).toBeGreaterThan(before.revision)
  expect({ ...after, revision: before.revision }).toEqual(before)
  expect(await install("recovery-mcp-2", { "mcp:recovery-mcp#A_KEY": liveSecret })).toMatchObject({ ok: true })
  for (const canary of [liveSecret, orphanSecret]) expect(logLines.join("\n")).not.toContain(canary)
})
